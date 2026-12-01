//! `.lookup account …` and `.lookup player …` — the GM account searches.
//!
//! Both read the realm's account table, which no map owns, so the map hands the query to a spawned
//! task and finishes the reply when the rows come back ([`MapCommand::GmAccountLookupResult`]):
//! the lines are rendered there, in the requester's locale, from `mangos_string`.
//!
//! The account's logon history (`account_logons`) is carried by `realm.account.last_ip` /
//! `last_login` in this port (docs/porting/MAPPING.md, "`realmd.account_logons`"), so the IP
//! search matches the latest logon address, the order is the latest logon, and an account that
//! never logged on is left out exactly as upstream's inner join on `account_logons` leaves it out.
//!
//! upstream: classic/src/game/Chat/Level2.cpp `HandleLookupAccount{Email,Ip,Name,All}Command`,
//! `ShowAccountListHelper`, `HandleLookupPlayer{Ip,Account,Email}Command`,
//! `LookupPlayerSearchCommand` (:4254-4472) and classic/src/game/Chat/Level3.cpp
//! `ShowPlayerListHelper` (:6187)

use std::collections::HashMap;

use shared::ObjectGuid;
use sqlx::Row as _;
use wow_dbc::Indexable as _;

use super::{MapCommand, MapState, PgPool, gm_state};
use crate::commands::{AccountLookup, PlayerLookup};
use crate::entities::Entity;
use crate::lang;
use crate::printf::FmtArg;

/// One account a `.lookup account` lists. upstream: the `a.id, username, ip, gmlevel, expansion`
/// row `ShowAccountListHelper` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountRow {
    /// `account.id`.
    pub(crate) id: u32,
    /// `account.username`.
    pub(crate) username: String,
    /// The latest logon address (`account_logons.ip`).
    pub(crate) ip: String,
    /// `account.security_level` (upstream `gmlevel`).
    pub(crate) gm_level: u32,
    /// `account.expansion`.
    pub(crate) expansion: u32,
}

/// One character a `.lookup player` lists. upstream: the `guid, name, race, class, level` row
/// `ShowPlayerListHelper` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CharacterRow {
    /// The character's low guid.
    pub(crate) guid: u32,
    /// The character's name.
    pub(crate) name: String,
    /// `ChrRaces.dbc` id.
    pub(crate) race: u8,
    /// `ChrClasses.dbc` id.
    pub(crate) class: u8,
    /// The character's level.
    pub(crate) level: u32,
}

/// What came back from the database for one search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LookupRows {
    /// `.lookup account`: the matched accounts (already capped by the limit), each with the name
    /// of its in-world character, if any.
    Accounts(Vec<(AccountRow, Option<String>)>),
    /// `.lookup player`: the matched accounts in order — `(username, id, characters)` — and the
    /// character cap.
    Players {
        /// Every matched account with its characters.
        accounts: Vec<(String, u32, Vec<CharacterRow>)>,
        /// At most this many characters in all.
        limit: u32,
    },
}

/// Runs a `.lookup account` search.
///
/// upstream: `HandleLookupAccount*Command` — `SELECT distinct a.id, username, ip, gmlevel, expansion
/// FROM account a join account_logons b … ORDER BY loginTime DESC LIMIT %u`
pub(crate) async fn fetch_accounts(
    pool: &PgPool,
    by: AccountLookup,
    pattern: &str,
    limit: u32,
) -> Vec<AccountRow> {
    // The match is the reference's `LIKE '%pattern%'`, case-insensitive as its MySQL collation is;
    // `all` matches everything (`$1` is then the empty fragment).
    let sql = match by {
        AccountLookup::Email => {
            "SELECT id, username, COALESCE(host(last_ip), '') AS ip, security_level, expansion \
             FROM realm.account \
             WHERE last_login IS NOT NULL AND email ILIKE '%' || $1 || '%' \
             ORDER BY last_login DESC LIMIT $2"
        }
        AccountLookup::Ip => {
            "SELECT id, username, COALESCE(host(last_ip), '') AS ip, security_level, expansion \
             FROM realm.account \
             WHERE last_login IS NOT NULL AND host(last_ip) ILIKE '%' || $1 || '%' \
             ORDER BY last_login DESC LIMIT $2"
        }
        AccountLookup::Name => {
            "SELECT id, username, COALESCE(host(last_ip), '') AS ip, security_level, expansion \
             FROM realm.account \
             WHERE last_login IS NOT NULL AND username ILIKE '%' || $1 || '%' \
             ORDER BY last_login DESC LIMIT $2"
        }
        AccountLookup::All => {
            "SELECT id, username, COALESCE(host(last_ip), '') AS ip, security_level, expansion \
             FROM realm.account \
             WHERE last_login IS NOT NULL AND $1 = $1 \
             ORDER BY last_login DESC LIMIT $2"
        }
    };
    match sqlx::query(sql)
        .bind(pattern)
        .bind(i64::from(limit))
        .fetch_all(pool)
        .await
    {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| {
                Some(AccountRow {
                    id: u32::try_from(row.try_get::<i32, _>("id").ok()?).ok()?,
                    username: row.try_get("username").ok()?,
                    ip: row.try_get("ip").ok()?,
                    gm_level: u32::try_from(row.try_get::<i16, _>("security_level").ok()?)
                        .unwrap_or(0),
                    expansion: u32::try_from(row.try_get::<i16, _>("expansion").ok()?).unwrap_or(0),
                })
            })
            .collect(),
        Err(err) => {
            tracing::error!(?err, "could not run .lookup account");
            Vec::new()
        }
    }
}

/// Runs a `.lookup player` search: the matched accounts, then each one's characters.
///
/// upstream: `HandleLookupPlayer*Command` → `LookupPlayerSearchCommand`'s per-account
/// `SELECT guid, name, race, class, level FROM characters WHERE account = %u`
pub(crate) async fn fetch_players(
    pool: &PgPool,
    by: PlayerLookup,
    pattern: &str,
) -> Vec<(String, u32, Vec<CharacterRow>)> {
    let sql = match by {
        PlayerLookup::Account => {
            "SELECT id, username FROM realm.account WHERE username ILIKE '%' || $1 || '%'"
        }
        PlayerLookup::Email => {
            "SELECT id, username FROM realm.account WHERE email ILIKE '%' || $1 || '%'"
        }
        // The ip arm reads through the logon history (inner join), newest logon first.
        PlayerLookup::Ip => {
            "SELECT id, username FROM realm.account \
             WHERE last_login IS NOT NULL AND host(last_ip) ILIKE '%' || $1 || '%' \
             ORDER BY last_login DESC"
        }
    };
    let accounts = match sqlx::query(sql).bind(pattern).fetch_all(pool).await {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| {
                let id = u32::try_from(row.try_get::<i32, _>("id").ok()?).ok()?;
                Some((id, row.try_get::<String, _>("username").ok()?))
            })
            .collect::<Vec<_>>(),
        Err(err) => {
            tracing::error!(?err, "could not run .lookup player");
            return Vec::new();
        }
    };
    let mut out = Vec::with_capacity(accounts.len());
    for (id, username) in accounts {
        let characters = sqlx::query(
            "SELECT guid, name, race, class, level FROM vanilla.character WHERE account_id = $1",
        )
        .bind(i32::try_from(id).unwrap_or(i32::MAX))
        .fetch_all(pool)
        .await;
        let characters = match characters {
            Ok(rows) => rows
                .iter()
                .filter_map(|row| {
                    Some(CharacterRow {
                        guid: u32::try_from(row.try_get::<i32, _>("guid").ok()?).ok()?,
                        name: row.try_get("name").ok()?,
                        race: u8::try_from(row.try_get::<i16, _>("race").ok()?).ok()?,
                        class: u8::try_from(row.try_get::<i16, _>("class").ok()?).ok()?,
                        level: u32::try_from(row.try_get::<i16, _>("level").ok()?).ok()?,
                    })
                })
                .collect(),
            Err(err) => {
                tracing::error!(?err, account = id, "could not list an account's characters");
                Vec::new()
            }
        };
        out.push((username, id, characters));
    }
    out
}

impl MapState {
    /// Starts a `.lookup account` search for `requester`; the reply follows when the rows land.
    pub(super) fn gm_lookup_accounts(
        &mut self,
        requester: ObjectGuid,
        by: AccountLookup,
        pattern: String,
        limit: u32,
    ) {
        let (pool, world, tx) = (
            self.sim.pool.clone(),
            self.sim.script_services.world.clone(),
            self.sim.self_tx.clone(),
        );
        tokio::spawn(async move {
            let accounts = fetch_accounts(&pool, by, &pattern, limit).await;
            // `sWorld.FindSession(account)->GetPlayer()` — the account's character in the world.
            let in_world: HashMap<u32, String> = world
                .online_list()
                .await
                .into_iter()
                .map(|player| (player.account_id, player.name))
                .collect();
            let rows = accounts
                .into_iter()
                .map(|account| {
                    let online = in_world.get(&account.id).cloned();
                    (account, online)
                })
                .collect();
            let _ = tx.send(MapCommand::GmAccountLookupResult {
                requester,
                rows: LookupRows::Accounts(rows),
            });
        });
    }

    /// Starts a `.lookup player` search for `requester`; the reply follows when the rows land.
    pub(super) fn gm_lookup_players(
        &mut self,
        requester: ObjectGuid,
        by: PlayerLookup,
        pattern: String,
        limit: u32,
    ) {
        let (pool, tx) = (self.sim.pool.clone(), self.sim.self_tx.clone());
        tokio::spawn(async move {
            let accounts = fetch_players(&pool, by, &pattern).await;
            let _ = tx.send(MapCommand::GmAccountLookupResult {
                requester,
                rows: LookupRows::Players { accounts, limit },
            });
        });
    }

    /// Renders a finished account search to `requester`, in their locale.
    pub(super) fn gm_account_lookup_reply(&mut self, requester: ObjectGuid, rows: &LookupRows) {
        for line in account_lookup_lines(self, requester, rows) {
            gm_state::gm_reply(self, requester, line);
        }
    }
}

/// The chat lines a finished search answers with.
///
/// `.lookup account`: one `LANG_ACCOUNT_LIST_LINE_CHAT` per account (`[OFFLINE]` for an account
/// with nobody in the world), or `LANG_ACCOUNT_LIST_EMPTY` for none. The console form's rule bars
/// and header are `if (!m_session)`-only upstream, and every requester here has a session.
///
/// `.lookup player`: per account that has characters, `LANG_LOOKUP_PLAYER_ACCOUNT` and then one
/// `LANG_CHARACTERS_LIST_LINE_CHAT` per character (race and class named in the requester's
/// locale), stopping at the character cap; `LANG_NO_PLAYERS_FOUND` when not one character was
/// listed.
///
/// upstream: `ShowAccountListHelper` / `LookupPlayerSearchCommand` / `ShowPlayerListHelper`
pub(crate) fn account_lookup_lines(
    world: &MapState,
    requester: ObjectGuid,
    rows: &LookupRows,
) -> Vec<String> {
    let text = |entry: i32, args: &[FmtArg<'_>]| gm_state::gm_string(world, requester, entry, args);
    match rows {
        LookupRows::Accounts(accounts) => {
            if accounts.is_empty() {
                return vec![text(lang::ACCOUNT_LIST_EMPTY, &[])];
            }
            accounts
                .iter()
                .map(|(account, online)| {
                    text(
                        lang::ACCOUNT_LIST_LINE_CHAT,
                        &[
                            FmtArg::from(account.id),
                            FmtArg::from(account.username.as_str()),
                            FmtArg::from(online.as_deref().unwrap_or("[OFFLINE]")),
                            FmtArg::from(account.ip.as_str()),
                            FmtArg::from(account.gm_level),
                            FmtArg::from(account.expansion),
                        ],
                    )
                })
                .collect()
        }
        LookupRows::Players { accounts, limit } => {
            let locale = match world.sim.map.get(requester) {
                Some(Entity::Player(player)) => player.locale,
                _ => crate::locales::DEFAULT_LOCALE,
            };
            let dbc_name = |names: Option<&wow_dbc::LocalizedString>| {
                names.map_or_else(
                    || "<?>".to_owned(),
                    |names| dbc::locale_string(names, locale.index()).to_owned(),
                )
            };
            let mut remaining = *limit;
            let mut lines = Vec::new();
            for (username, id, characters) in accounts {
                if remaining == 0 {
                    break;
                }
                if characters.is_empty() {
                    continue;
                }
                lines.push(text(
                    lang::LOOKUP_PLAYER_ACCOUNT,
                    &[FmtArg::from(username.as_str()), FmtArg::from(*id)],
                ));
                for character in characters {
                    if remaining == 0 {
                        break;
                    }
                    remaining -= 1;
                    let race = dbc_name(
                        world
                            .sim
                            .dbc
                            .races
                            .get(wow_dbc::vanilla_tables::chr_races::ChrRacesKey::new(
                                u32::from(character.race),
                            ))
                            .map(|row| &row.name),
                    );
                    let class = dbc_name(
                        world
                            .sim
                            .dbc
                            .classes
                            .get(wow_dbc::vanilla_tables::chr_classes::ChrClassesKey::new(
                                u32::from(character.class),
                            ))
                            .map(|row| &row.name),
                    );
                    lines.push(text(
                        lang::CHARACTERS_LIST_LINE_CHAT,
                        &[
                            FmtArg::from(character.guid),
                            FmtArg::from(character.name.as_str()),
                            FmtArg::from(character.name.as_str()),
                            FmtArg::from(race.as_str()),
                            FmtArg::from(class.as_str()),
                            FmtArg::from(character.level),
                        ],
                    ));
                }
            }
            if remaining == *limit {
                // Not one character listed. upstream: `if (*playersLimit == limit_original)`.
                return vec![text(lang::NO_PLAYERS_FOUND, &[])];
            }
            lines
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AccountRow, CharacterRow, LookupRows, account_lookup_lines};
    use crate::world::harness::TestMap;

    fn account(id: u32, username: &str) -> AccountRow {
        AccountRow {
            id,
            username: username.to_owned(),
            ip: "10.0.0.7".to_owned(),
            gm_level: 0,
            expansion: 0,
        }
    }

    fn character(guid: u32, name: &str) -> CharacterRow {
        CharacterRow {
            guid,
            name: name.to_owned(),
            race: 1,
            class: 1,
            level: 60,
        }
    }

    /// `.lookup account` lists each account with its in-world character or `[OFFLINE]`, and an
    /// empty search answers `LANG_ACCOUNT_LIST_EMPTY`.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::ShowAccountListHelper` (:4335)
    #[tokio::test]
    async fn an_account_search_names_the_in_world_character_or_offline() {
        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|_| {});
        let rows = LookupRows::Accounts(vec![
            (account(7, "ANN"), Some("Annie".to_owned())),
            (account(9, "BOB"), None),
        ]);

        // Act
        let lines = account_lookup_lines(fixture.map(), gm, &rows);
        let empty = account_lookup_lines(fixture.map(), gm, &LookupRows::Accounts(Vec::new()));

        // Assert
        assert_eq!(
            lines,
            vec![
                "7 - ANN (Online:Annie IP:10.0.0.7 GM:0 Expansion:0)".to_owned(),
                "9 - BOB (Online:[OFFLINE] IP:10.0.0.7 GM:0 Expansion:0)".to_owned(),
            ]
        );
        assert_eq!(empty, vec!["No online players.".to_owned()]);
    }

    /// `.lookup player` heads each account that has characters and lists them, stops at the
    /// character cap, skips an account with none, and answers `LANG_NO_PLAYERS_FOUND` when not one
    /// character was listed.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::LookupPlayerSearchCommand`
    /// (:4436-4472) → classic/src/game/Chat/Level3.cpp `ShowPlayerListHelper` (:6187)
    #[tokio::test]
    async fn a_player_search_lists_characters_up_to_the_cap() {
        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|_| {});
        let rows = LookupRows::Players {
            accounts: vec![
                ("EMPTY".to_owned(), 3, Vec::new()),
                (
                    "ANN".to_owned(),
                    7,
                    vec![character(11, "Annie"), character(12, "Anna")],
                ),
                ("BOB".to_owned(), 9, vec![character(13, "Bobby")]),
            ],
            limit: 2,
        };

        // Act
        let lines = account_lookup_lines(fixture.map(), gm, &rows);
        let none = account_lookup_lines(
            fixture.map(),
            gm,
            &LookupRows::Players {
                accounts: vec![("EMPTY".to_owned(), 3, Vec::new())],
                limit: 100,
            },
        );

        // Assert
        assert_eq!(lines.len(), 3, "the header and two characters: {lines:?}");
        assert_eq!(
            lines.first().map(String::as_str),
            Some("Characters at account ANN (Id: 7)")
        );
        assert!(
            lines
                .get(1)
                .is_some_and(|line| line.starts_with("11 - |cffffffff|Hplayer:Annie|h[Annie]|h|r")),
            "the character line links the name: {lines:?}"
        );
        assert!(
            lines.iter().all(|line| !line.contains("Bobby")),
            "the cap stops the listing"
        );
        assert_eq!(none, vec!["No players found!".to_owned()]);
    }
}
