//! Social (friends/ignore) and /who + whois query orchestration free functions, relocated
//! verbatim from [`super`](super).
//!
//! The `WorldHandle`/`run_world`-layer social handlers: friend/ignore add/remove, friend-status
//! fan-out, initial social packet, away-message state, the `/who` responder, and social
//! persistence. Byte-identical moves — bodies, doc comments, and `upstream:` provenance tags are
//! carried unchanged.

use std::collections::HashMap;

use db::PgPool;
use shared::{HighGuid, ObjectGuid};
use tokio::sync::mpsc;
use wire::server::social::{FriendEntry, OnlineStatus, friend_list, friend_result, ignore_list};

use super::{OnlinePlayer, Outgoing, WorldCommand};
use crate::config::ServerConfig;
use crate::guilds;

/// Sends a hand-serialized social packet to one online player.
fn send_raw_to(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    (opcode, body): (wire::ServerOpcode, Vec<u8>),
) {
    if let Some(entry) = online.get(&player) {
        let _ = entry.session.send(Outgoing::Packet { opcode, body });
    }
}

/// One friends/ignore-list client request. The world registry resolves names against the online
/// directory and updates the caller's contact list. upstream: the `SocialHandler` opcodes.
pub enum SocialRequest {
    /// `CMSG_FRIEND_LIST` — send the caller their friends with current online status.
    FriendList,
    /// `CMSG_ADD_FRIEND` — befriend the named (online, same-faction) character.
    AddFriend {
        /// The target character's name.
        name: String,
    },
    /// `CMSG_DEL_FRIEND` — remove the friend with this guid.
    DelFriend {
        /// The friend's guid.
        guid: ObjectGuid,
    },
    /// `CMSG_ADD_IGNORE` — ignore the named character.
    AddIgnore {
        /// The target character's name.
        name: String,
    },
    /// `CMSG_DEL_IGNORE` — stop ignoring the contact with this guid.
    DelIgnore {
        /// The contact's guid.
        guid: ObjectGuid,
    },
}

/// The optional narrowing filters of a `/who` query, beyond the level range and player name.
/// Empty/zero fields mean "no constraint". upstream: the `CMSG_WHO` filter fields.
#[derive(Default)]
pub struct WhoFilters {
    /// Guild-name substring the match's guild must contain.
    pub guild_name: String,
    /// Allowed-race bitmask (`1 << race`, the raw id); `0` admits nobody — the client sends a
    /// fully-set mask for an unfiltered query.
    pub race_mask: u32,
    /// Allowed-class bitmask (`1 << class`, the raw id); `0` admits nobody.
    pub class_mask: u32,
    /// Zone ids to restrict to (up to 10); empty = any zone.
    pub zones: Vec<u32>,
    /// Free-text strings, any one of which showing up in the match's player name, guild name or
    /// ZONE name admits the row (up to 4).
    pub search_strings: Vec<String>,
    /// Parallel to [`search_strings`](Self::search_strings): the area ids whose `AreaTable.dbc`
    /// name contains that string, filled by [`WhoFilters::resolve_search_areas`]. A string with no
    /// entry here (or an empty one) simply never matches on zone name.
    pub search_areas: Vec<Vec<u32>>,
}

impl WhoFilters {
    /// Resolves each free-text string to the areas whose name contains it, so
    /// [`respond_who`] can apply the zone-name arm of upstream's `s_show` OR.
    ///
    /// Upstream reads the candidate's zone name inline —
    /// `Utf8FitTo(GetAreaEntryByAreaID(pzoneid)->area_name, str[i])` — but the world task's
    /// online directory carries only the zone *id* and has no `Dbc` handle, so the packet edge
    /// (which does) inverts the test once per query instead of once per candidate. Membership of
    /// the candidate's zone in `search_areas[i]` is exactly `Utf8FitTo(area_name(zone), str[i])`:
    /// both sides lower-case, both are a plain substring test, and an area missing from the DBC
    /// resolves to an empty name upstream, which no non-empty needle matches either.
    ///
    /// `locale` is the querying session's **DBC** locale, and it is not decoration: the zone name a
    /// player types into `/who` is the one their own client displayed, so a German session searching
    /// "Sturmwind" must match area 1519 whose slot-0 name is "Stormwind City". Upstream indexes the
    /// same array with `GetSessionDbcLocale()`. Reading `.en_gb` unconditionally — slot 0 — was a
    /// held-over default; it is identical on a single-locale data root (which is every data root
    /// until the extractor's locale sub-directories are deployed) and wrong on any other.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode` — the
    /// `aname = areaEntry->area_name[GetSessionDbcLocale()]` at :226, fed to `Utf8FitTo` at :237
    pub fn resolve_search_areas(&mut self, dbc: &dbc::Dbc, locale: crate::locales::Locale) {
        self.search_areas = self
            .search_strings
            .iter()
            .map(|needle| {
                let needle = needle.to_lowercase();
                if needle.is_empty() {
                    return Vec::new();
                }
                dbc.area_tables
                    .rows
                    .iter()
                    .filter(|row| {
                        dbc::locale_string(&row.area_name, locale.index())
                            .to_lowercase()
                            .contains(&needle)
                    })
                    .map(|row| row.id.id)
                    .collect()
            })
            .collect();
    }
}

/// A snapshot of one online *real* (non-bot) player for the playerbot login manager's
/// near-real-player login bias: world position (full precision), group and guild ids. upstream: the
/// fields the C++ `PlayerLoginInfo(Player*)` constructor copies for `IsNearPlayer`/`IsInPlayerGroup`/
/// `IsInPlayerGuild`.
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, Copy)]
pub struct RealPlayerInfoRow {
    /// The player's low guid.
    pub guid: u32,
    /// The map the player is on.
    pub map_id: u32,
    /// World x coordinate.
    pub x: f32,
    /// World y coordinate.
    pub y: f32,
    /// World z coordinate.
    pub z: f32,
    /// The player's group id (`0` = ungrouped).
    pub group_id: u32,
    /// The player's guild id (`0` = guildless).
    pub guild_id: u32,
}

/// One online player in the playerbot population model's per-tick snapshot (design D19-D22): who
/// and where, which side and level, and — for a bot — whether population logic may touch it at all.
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopulationPlayerRow {
    /// The player's low guid.
    pub guid: u32,
    /// The map the player is on.
    pub map_id: u32,
    /// Which copy of it (`0` = the continent).
    pub instance_id: u32,
    /// World x coordinate.
    pub x: f32,
    /// World y coordinate.
    pub y: f32,
    /// World z coordinate.
    pub z: f32,
    /// Race id.
    pub race: u8,
    /// Level.
    pub level: u16,
    /// The player's group id (`0` = ungrouped).
    pub group_id: u32,
    /// The player's guild id (`0` = guildless).
    pub guild_id: u32,
    /// A bot in a group that holds an online human (the human's own bot).
    pub grouped_with_human: bool,
    /// Inside a battleground that is still being fought.
    pub in_battleground: bool,
}

/// The [`PopulationPlayerRow`]s of every online human and bot, in one registry read.
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PopulationSnapshotRows {
    /// Online real players.
    pub humans: Vec<PopulationPlayerRow>,
    /// Online server-side bots.
    pub bots: Vec<PopulationPlayerRow>,
}

/// Where one online player a server-side bot may follow is right now: every real (non-bot) player,
/// plus every bot that leads a group (a bot-led party's followers follow their bot leader). This is
/// the cross-map window a per-map task has into a group leader on another map or copy — the bot
/// host refreshes it once per map per second.
///
/// upstream: `PlayerbotAI::GetGroupMaster` resolves the leader through `sObjectMgr.GetPlayer`, which
/// in one process reaches a player on any map, human or bot; `PlayerbotAI::IsSafe` then compares
/// `GetMapId` AND `GetInstanceId`, which is why the copy is carried.
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotMasterInfoRow {
    /// The player's low guid.
    pub guid: u32,
    /// The map the player is on.
    pub map_id: u32,
    /// The copy of `map_id` the player is in (`0` = the continent).
    pub instance_id: u32,
    /// World x coordinate.
    pub x: f32,
    /// World y coordinate.
    pub y: f32,
    /// World z coordinate.
    pub z: f32,
    /// Whether this is a server-side bot (a group leader) rather than a real player.
    pub is_bot: bool,
}

/// An online `CMSG_WHOIS` target resolved from the whisper directory: the character's canonical name
/// (as stored, preserving case) and the account that owns it. The handler then reads that account's
/// username/email/last-ip from `realm.account`. upstream: `sObjectMgr.GetPlayer(name)` →
/// `GetSession()->GetAccountId()` in `HandleWhoisOpcode`.
#[derive(Debug, Clone)]
pub struct WhoisTarget {
    /// The character's canonical name.
    pub character_name: String,
    /// The owning account id, for the `realm.account` lookup.
    pub account_id: u32,
}

/// A snapshot of one online character, for the server-admin online list.
#[derive(Debug, Clone)]
pub struct OnlinePlayerInfo {
    /// Character name.
    pub name: String,
    /// Character level.
    pub level: u16,
    /// Current zone id.
    pub zone: u16,
    /// Race id.
    pub race: u8,
    /// Class id.
    pub class: u8,
    /// GM/security tier (0 = plain player).
    pub gm_level: u8,
    /// Owning account id.
    pub account_id: u32,
    /// The map the character is on.
    pub map_id: u32,
    /// Whether this is a server-side playerbot (vs. a real client).
    pub is_bot: bool,
}

/// The client's contact-list caps. Shared by the add path and the load path, which must agree:
/// two literal `50`s in one file is the "two paths compute the same quantity" shape that has
/// produced real defects here.
/// upstream: classic/src/game/Social/SocialMgr.h `SOCIALMGR_FRIEND_LIMIT` (:107) /
/// `SOCIALMGR_IGNORE_LIMIT` (:108)
const FRIEND_LIMIT: usize = 50;
const IGNORE_LIMIT: usize = 25;

/// Splits stored social rows into friends and ignores, dropping the ones past the client caps.
///
/// Upstream drops the overflow **on load**, silently — `LoadFromDB` just `continue`s
/// (`SocialMgr.cpp:312-315`), where the add path instead returns a result code the handler turns
/// into `FRIEND_LIST_FULL`. The two are deliberately not unified for that reason.
///
/// Order is the query's: the FIRST rows survive, which is what upstream's counters give.
///
/// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::LoadFromDB` (:305-322)
fn partition_social_capped(
    rows: impl IntoIterator<Item = (ObjectGuid, bool)>,
) -> (Vec<ObjectGuid>, Vec<ObjectGuid>) {
    let mut friends = Vec::new();
    let mut ignores = Vec::new();
    for (guid, is_ignore) in rows {
        if is_ignore {
            if ignores.len() < IGNORE_LIMIT {
                ignores.push(guid);
            }
        } else if friends.len() < FRIEND_LIMIT {
            friends.push(guid);
        }
    }
    (friends, ignores)
}

/// Loads a character's friends and ignored contacts. upstream: `PlayerSocial::LoadFromDB`.
pub(crate) async fn load_social(
    pool: &PgPool,
    char_guid: ObjectGuid,
) -> (Vec<ObjectGuid>, Vec<ObjectGuid>) {
    let id = i64::from_ne_bytes(char_guid.raw().to_ne_bytes());
    let rows = match sqlx::query!(
        "SELECT contact_guid, is_ignore FROM vanilla.character_social WHERE char_guid = $1",
        id
    )
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!(?err, "could not load character social list");
            return (Vec::new(), Vec::new());
        }
    };
    partition_social_capped(rows.into_iter().map(|row| {
        (
            ObjectGuid::from_raw(u64::from_ne_bytes(row.contact_guid.to_ne_bytes())),
            row.is_ignore,
        )
    }))
}

/// Persists or removes one social-list entry. upstream: `PlayerSocial::AddToSocialList` /
/// `RemoveFromSocialList`.
pub(crate) fn save_social(
    pool: PgPool,
    char_guid: ObjectGuid,
    contact: ObjectGuid,
    ignore: bool,
    add: bool,
) {
    let owner = i64::from_ne_bytes(char_guid.raw().to_ne_bytes());
    let contact = i64::from_ne_bytes(contact.raw().to_ne_bytes());
    // Ordered on the owning character so an add then a remove of the same contact can't reorder.
    crate::persist::submit(u64::from(char_guid.counter()), async move {
        let result = if add {
            sqlx::query!(
                "INSERT INTO vanilla.character_social (char_guid, contact_guid, is_ignore) \
                 VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
                owner,
                contact,
                ignore,
            )
            .execute(&pool)
            .await
        } else {
            sqlx::query!(
                "DELETE FROM vanilla.character_social \
                 WHERE char_guid = $1 AND contact_guid = $2 AND is_ignore = $3",
                owner,
                contact,
                ignore,
            )
            .execute(&pool)
            .await
        };
        if let Err(err) = result {
            tracing::error!(?err, "could not persist social-list change");
        }
    });
}

/// One away state: AFK or DND, with its auto-reply line.
pub(crate) struct AwayMessage {
    pub(crate) dnd: bool,
    pub(crate) message: String,
}

/// Whether a `/who` race or class bitmask admits `id`. The bit is the **raw** id (`1 << race`,
/// `1 << class`), so a zero mask admits nobody — the 1.12 client sends a fully-set mask when the
/// query is unfiltered. An id past the 32-bit word (impossible for the 1..8 races / 1..11 classes)
/// admits nothing rather than panicking on the shift.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
fn mask_admits(mask: u32, id: u8) -> bool {
    1_u32
        .checked_shl(u32::from(id))
        .is_some_and(|bit| mask & bit != 0)
}

/// Whether the free-text `/who` strings admit a row with this (lower-cased) player and guild name,
/// standing in `zone`. Upstream ORs three arms per string — guild name, player name and the zone's
/// `AreaTable` name — and shows the row on the first non-empty string that hits any of them; empty
/// strings never reject, so a query with no strings admits everyone. `areas` supplies the
/// pre-resolved zone-name arm (see [`WhoFilters::resolve_search_areas`]).
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
fn search_admits(
    search: &[(String, &[u32])],
    player_name: &str,
    guild_name: &str,
    zone: u32,
) -> bool {
    let mut show = true;
    for (needle, areas) in search.iter().filter(|(needle, _)| !needle.is_empty()) {
        if player_name.contains(needle.as_str())
            || guild_name.contains(needle.as_str())
            || areas.contains(&zone)
        {
            return true;
        }
        show = false;
    }
    show
}

/// Answers a `/who` query: the same-faction online players whose level is in range and whose name
/// contains the search string, capped at the client's display limit. upstream:
/// `WorldSession::HandleWhoOpcode`.
#[expect(
    clippy::too_many_arguments,
    reason = "the /who query has many independent filter fields; bundling them buys nothing here"
)]
pub(crate) fn respond_who(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    guild_registry: &guilds::GuildRegistry,
    player: ObjectGuid,
    min_level: u32,
    max_level: u32,
    name: &str,
    filters: &WhoFilters,
    config: &ServerConfig,
) {
    /// The most rows the client shows. upstream: the `49` `/who` cap.
    const WHO_LIMIT: u32 = 49;
    /// `MAX_LEVEL`. upstream: `DBCEnums.h:29`.
    const MAX_LEVEL: u32 = 100;
    /// `STRONG_MAX_LEVEL` — what `MAX_LEVEL` (a stock client's own hard cap) is bumped to, so a
    /// GM character above 100 still shows up in an unfiltered search. upstream: `DBCEnums.h:33`.
    const STRONG_MAX_LEVEL: u32 = 255;
    // upstream: `if (level_max >= MAX_LEVEL) level_max = STRONG_MAX_LEVEL;` — the client's own UI
    // caps the field at 100, so a search left at its default upper bound must not exclude
    // higher-level GM characters.
    let max_level = if max_level >= MAX_LEVEL {
        STRONG_MAX_LEVEL
    } else {
        max_level
    };
    let Some(asker) = online.get(&player) else {
        return;
    };
    let needle = name.to_lowercase();
    let guild_needle = filters.guild_name.to_lowercase();
    // Each needle paired with the areas whose name contains it — the packet edge resolved those
    // (the online directory carries the zone id, not its name). upstream: the `aname` lookup
    // inside HandleWhoOpcode's candidate loop.
    let search: Vec<(String, &[u32])> = filters
        .search_strings
        .iter()
        .enumerate()
        .map(|(i, s)| {
            (
                s.to_lowercase(),
                filters
                    .search_areas
                    .get(i)
                    .map_or(&[][..], |areas| areas.as_slice()),
            )
        })
        .collect();
    // A plain player sees only their own faction unless `AllowTwoSide.WhoList` is set; a GM always
    // sees both. upstream: HandleWhoOpcode — `security == SEC_PLAYER` then
    // `pl->GetTeam() != team && !allowTwoSideWhoList`.
    let cross_faction_visible = config.allow_two_side.who_list || asker.is_gm();
    let mut rows: Vec<wire::server::social::WhoRow> = Vec::new();
    let mut matchcount: u32 = 0;
    for (&guid, entry) in online {
        if entry.alliance != asker.alliance && !cross_faction_visible {
            continue;
        }
        // A plain-player asker does not see GMs whose tier exceeds `GM.InWhoList.Level`; a GM asker
        // sees everyone. upstream: the `security == SEC_PLAYER` then `GetSecurity() > gmLevelInWhoList`
        // gate in HandleWhoOpcode.
        if !asker.is_gm() && u32::from(entry.gm_level) > config.gm.in_who_list_level {
            continue;
        }
        // An invisible GM is listed only to a GM of at least their rank. upstream:
        // `if (!pl->IsVisibleGloballyFor(_player)) continue;`.
        if !visible_globally_for(guid, entry, player, asker) {
            continue;
        }
        // The reference compares the full `uint32 lvl` against `level_min`/`level_max` with no
        // narrowing at all — see `wire::server::social`'s module doc for what the typed crate's
        // `Level::new(x as u8)` cast on the request side used to cost.
        let level = u32::from(entry.party_stats.level);
        if level < min_level || level > max_level {
            continue;
        }
        if !needle.is_empty() && !entry.name.to_lowercase().contains(&needle) {
            continue;
        }
        // Race/class bitmask gates. The bit is the raw id, NOT `id - 1`, and there is no "0 means
        // any" shortcut — the client sends a full mask for an unfiltered query, so a zero mask
        // legitimately matches nobody. upstream: HandleWhoOpcode — `classmask & (1 << class_)`
        // then `racemask & (1 << race)`.
        if !mask_admits(filters.class_mask, entry.class) {
            continue;
        }
        if !mask_admits(filters.race_mask, entry.race) {
            continue;
        }
        // Zone restriction (up to 10 ids; empty = any zone).
        if !filters.zones.is_empty() && !filters.zones.contains(&u32::from(entry.party_stats.zone))
        {
            continue;
        }
        let guild = guild_registry
            .guild_of(guid)
            .map_or_else(String::new, |g| g.name.clone());
        // Guild-name substring filter (on the displayed guild).
        if !guild_needle.is_empty() && !guild.to_lowercase().contains(&guild_needle) {
            continue;
        }
        // The free-text strings are OR'd, not AND'd: the loop shows the row on the FIRST string
        // that hits, and only a non-empty string that misses can clear the flag. Each string is
        // tested against the guild name, the player name AND the candidate's zone name.
        // upstream: the `s_show` loop in HandleWhoOpcode.
        if !search_admits(
            &search,
            &entry.name.to_lowercase(),
            &guild.to_lowercase(),
            u32::from(entry.party_stats.zone),
        ) {
            continue;
        }
        // Every match is counted; only the first 49 are sent. The scan does NOT stop at the cap —
        // the client's "N players total" line reads the match count, not the row count.
        // upstream: `if (++matchcount > 49) continue;`.
        matchcount = matchcount.saturating_add(1);
        if matchcount > WHO_LIMIT {
            continue;
        }
        rows.push(wire::server::social::WhoRow {
            name: entry.name.clone(),
            guild,
            level,
            class: u32::from(entry.class),
            race: u32::from(entry.race),
            zone: u32::from(entry.party_stats.zone),
        });
    }
    // `MaxWhoListReturns` (default 49) clamps the *reported* match count; `0` disables the clamp.
    // upstream: the `CONFIG_UINT32_MAX_WHOLIST_RETURNS` clamp after the loop.
    if config.server.max_who_list_returns != 0 && matchcount > config.server.max_who_list_returns {
        matchcount = config.server.max_who_list_returns;
    }
    let (opcode, body) = wire::server::social::who_result(matchcount, &rows);
    let _ = asker.session.send(Outgoing::Packet { opcode, body });
}

/// Drives a friends/ignore-list request: resolves names against the online directory, updates the
/// caller's contact list, persists the change, and replies. upstream: the `SocialHandler` opcodes.
pub(crate) fn handle_social_request(
    online: &mut HashMap<ObjectGuid, OnlinePlayer>,
    pool: &PgPool,
    world_tx: &mpsc::UnboundedSender<WorldCommand>,
    player: ObjectGuid,
    request: SocialRequest,
    config: &ServerConfig,
) {
    match request {
        SocialRequest::FriendList => {
            let Some(me) = online.get(&player) else {
                return;
            };
            let friends: Vec<FriendEntry> = me
                .friends
                .iter()
                .map(|&guid| FriendEntry {
                    guid: guid.raw(),
                    online: friend_status(online, player, guid, config),
                })
                .collect();
            send_raw_to(online, player, friend_list(&friends));
        }
        SocialRequest::AddFriend { name } => {
            social_add(online, pool, world_tx, player, &name, false, config);
        }
        SocialRequest::AddIgnore { name } => {
            social_add(online, pool, world_tx, player, &name, true, config);
        }
        SocialRequest::DelFriend { guid } => {
            social_remove(online, pool, player, guid, false);
        }
        SocialRequest::DelIgnore { guid } => {
            social_remove(online, pool, player, guid, true);
        }
    }
}

/// Adds a contact (friend or ignore) by name, with the upstream result codes. An online name is
/// resolved from the directory immediately; an offline name falls back to an async `vanilla.character`
/// lookup that routes back through [`WorldCommand::SocialAddResolved`] (mirroring the C++ async
/// `characters` query). upstream: `WorldSession::HandleAddFriendOpcode` / `HandleAddIgnoreOpcode`.
pub(crate) fn social_add(
    online: &mut HashMap<ObjectGuid, OnlinePlayer>,
    pool: &PgPool,
    world_tx: &mpsc::UnboundedSender<WorldCommand>,
    player: ObjectGuid,
    name: &str,
    ignore: bool,
    config: &ServerConfig,
) {
    if online.get(&player).is_none() {
        return;
    }
    if let Some((&target, entry)) = online
        .iter()
        .find(|(_, p)| p.name.eq_ignore_ascii_case(name))
    {
        // Online: resolved immediately; a freshly-added online friend reports AddedOnline.
        social_add_known(
            online,
            pool,
            player,
            target,
            entry.alliance,
            true,
            ignore,
            config,
        );
        return;
    }
    // Offline: look the name up in the characters DB and re-enter through SocialAddResolved.
    let (pool, world_tx, name) = (pool.clone(), world_tx.clone(), name.to_owned());
    tokio::spawn(async move {
        let resolved = match sqlx::query!(
            "SELECT guid, race FROM vanilla.character WHERE lower(name) = lower($1) LIMIT 1",
            name
        )
        .fetch_optional(&pool)
        .await
        {
            Ok(Some(row)) => u32::try_from(row.guid).ok().map(|counter| {
                let target = ObjectGuid::from_high_counter(HighGuid::Player, counter);
                // upstream: Player::TeamForRace — alliance races 1/3/4/7.
                let alliance = matches!(row.race, 1 | 3 | 4 | 7);
                (target, alliance)
            }),
            Ok(None) => None,
            Err(err) => {
                tracing::error!(?err, "social offline name lookup failed");
                None
            }
        };
        let _ = world_tx.send(WorldCommand::SocialAddResolved {
            player,
            resolved,
            ignore,
        });
    });
}

/// Completes an add once the target guid is known (online resolution or the offline DB callback):
/// the self / cross-faction / already / cap / push checks and the result packet.
/// upstream: the body of `HandleAddFriendOpcode` after name resolution.
#[expect(
    clippy::too_many_arguments,
    reason = "the resolved contact (guid/alliance/online), the friend-vs-ignore flag, and the social/online state it mutates"
)]
pub(crate) fn social_add_known(
    online: &mut HashMap<ObjectGuid, OnlinePlayer>,
    pool: &PgPool,
    player: ObjectGuid,
    target: ObjectGuid,
    target_alliance: bool,
    target_online: bool,
    ignore: bool,
    config: &ServerConfig,
) {
    let Some(me) = online.get(&player) else {
        return;
    };
    let alliance = me.alliance;
    let is_gm = me.is_gm();
    let entry_alliance = target_alliance;
    // Befriending the opposite faction is rejected unless `AllowTwoSide.AddFriend` is set or the
    // caller is a GM (ignores are always allowed cross-faction). upstream: `HandleAddFriendOpcode` —
    // `player->GetTeam() != team && !ALLOW_TWO_SIDE_ADD_FRIEND && GetSecurity() < SEC_MODERATOR`.
    let cross_faction_blocked = !config.allow_two_side.add_friend && !is_gm;
    let (result, dirty) = if target == player {
        (
            if ignore {
                friend_result::IGNORE_SELF
            } else {
                friend_result::SELF
            },
            false,
        )
    } else if !ignore && entry_alliance != alliance && cross_faction_blocked {
        (friend_result::ENEMY, false)
    } else {
        let me = online.get_mut(&player).expect("caller is online");
        let list = if ignore {
            &mut me.ignores
        } else {
            &mut me.friends
        };
        let limit = if ignore { IGNORE_LIMIT } else { FRIEND_LIMIT };
        if list.contains(&target) {
            (
                if ignore {
                    friend_result::IGNORE_ALREADY
                } else {
                    friend_result::ALREADY
                },
                false,
            )
        } else if list.len() >= limit {
            // upstream: AddToSocialList returns false at the cap → FRIEND_LIST_FULL/IGNORE_FULL.
            (
                if ignore {
                    friend_result::IGNORE_FULL
                } else {
                    friend_result::LIST_FULL
                },
                false,
            )
        } else {
            list.push(target);
            let result = if ignore {
                friend_result::IGNORE_ADDED
            } else if target_online
                && online
                    .get(&target)
                    .zip(online.get(&player))
                    .is_some_and(|(them, me)| visible_globally_for(target, them, player, me))
            {
                // upstream: `pFriend && pFriend->IsInWorld() && pFriend->IsVisibleGloballyFor(player)`.
                friend_result::ADDED_ONLINE
            } else {
                friend_result::ADDED_OFFLINE
            };
            (result, true)
        }
    };
    if dirty {
        save_social(pool.clone(), player, target, ignore, true);
    }
    // AddedOnline always carries a status block, filled through `GetFriendInfo`'s gate: a friend
    // who is globally visible but outside the who-list rules reads as an all-zero offline block.
    let block = (result == friend_result::ADDED_ONLINE).then(|| {
        friend_status(online, player, target, config).unwrap_or(OnlineStatus {
            status: wire::server::social::friend_status::OFFLINE,
            area: 0,
            level: 0,
            class: 0,
        })
    });
    let (opcode, body) = wire::server::social::friend_status_packet(result, target.raw(), block);
    let packet = Outgoing::Packet { opcode, body };
    if let Some(me) = online.get(&player) {
        let _ = me.session.send(packet);
    }
}

/// Removes a contact (friend or ignore) by guid. upstream: `HandleDelFriendOpcode` /
/// `HandleDelIgnoreOpcode`.
pub(crate) fn social_remove(
    online: &mut HashMap<ObjectGuid, OnlinePlayer>,
    pool: &PgPool,
    player: ObjectGuid,
    target: ObjectGuid,
    ignore: bool,
) {
    let Some(me) = online.get_mut(&player) else {
        return;
    };
    let list = if ignore {
        &mut me.ignores
    } else {
        &mut me.friends
    };
    let before = list.len();
    list.retain(|&g| g != target);
    if list.len() != before {
        save_social(pool.clone(), player, target, ignore, false);
    }
    let result = if ignore {
        friend_result::IGNORE_REMOVED
    } else {
        friend_result::REMOVED
    };
    send_raw_to(
        online,
        player,
        wire::server::social::friend_status_packet(result, target.raw(), None),
    );
}

/// The friend-list status block for a contact: `Some` (status + area/class/level) when present,
/// `None` for offline. upstream: `SocialMgr::GetFriendInfo` — the AFK/DND flags ride the online
/// status.
///
/// `area`/`class` ride as the plain `uint32`s the reference writes
/// (`data << uint32(pFriend->GetZoneId())` / `getClass()`), not the closed `Area`/`Class` enums
/// the typed crate used to route them through — the same "measured: the DBC-backed enum covers
/// every id" reasoning already on record for `Map`/`Area` in `wire::server::binder`, applied here.
pub(crate) fn friend_status(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    viewer: ObjectGuid,
    contact: ObjectGuid,
    config: &ServerConfig,
) -> Option<OnlineStatus> {
    let me = online.get(&viewer)?;
    let p = online.get(&contact)?;
    if !presence_visible(viewer, me, contact, p, config) {
        return None;
    }
    Some(online_block(p))
}

/// Whether `this` shows up in `viewer`'s global player lists (friends, `/who`): always to
/// themselves and whenever they are visible; an invisible GM only to a GM of at least their rank.
/// upstream: classic/src/game/Entities/Player.cpp `Player::IsVisibleGloballyFor`.
pub(crate) fn visible_globally_for(
    this_guid: ObjectGuid,
    this: &OnlinePlayer,
    viewer_guid: ObjectGuid,
    viewer: &OnlinePlayer,
) -> bool {
    if this_guid == viewer_guid || !this.gm_invisible {
        return true;
    }
    viewer.is_gm() && this.gm_level <= viewer.gm_level
}

/// Whether `viewer` may see `contact`'s presence on their friends list: a GM sees everyone, a
/// player only their own faction (unless `AllowTwoSide.WhoList`) up to `GM.InWhoList.Level`, and
/// either way only a globally visible contact. The same rule decides who hears a login/logout.
/// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::GetFriendInfo` /
/// `SocialMgr::BroadcastToFriendListers`.
fn presence_visible(
    viewer_guid: ObjectGuid,
    viewer: &OnlinePlayer,
    contact_guid: ObjectGuid,
    contact: &OnlinePlayer,
    config: &ServerConfig,
) -> bool {
    (viewer.is_gm()
        || ((contact.alliance == viewer.alliance || config.allow_two_side.who_list)
            && u32::from(contact.gm_level) <= config.gm.in_who_list_level))
        && visible_globally_for(contact_guid, contact, viewer_guid, viewer)
}

/// The online status block of `p`: status (AFK/DND ride it), zone, level and class.
fn online_block(p: &OnlinePlayer) -> OnlineStatus {
    let area = u32::from(p.party_stats.zone);
    let class = u32::from(p.class);
    let level = u32::from(p.party_stats.level);
    let status = match &p.away {
        Some(away) if away.dnd => wire::server::social::friend_status::DND,
        Some(_) => wire::server::social::friend_status::AFK,
        None => wire::server::social::friend_status::ONLINE,
    };
    OnlineStatus {
        status,
        area,
        level,
        class,
    }
}

/// Sends the entering player their full friend and ignore lists. The client populates its social
/// pane (and, for the ignore list, its client-side whisper/say ignore filter — vanilla enforces
/// ignore on the client off this packet, so it must arrive at login).
///
/// upstream: `Player::SendInitialPacketsAfterAddToMap` → `SendFriendList()` + `SendIgnoreList()`.
pub(crate) fn send_initial_social(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    player: ObjectGuid,
    config: &ServerConfig,
) {
    let Some(me) = online.get(&player) else {
        return;
    };
    let friends: Vec<FriendEntry> = me
        .friends
        .iter()
        .map(|&guid| FriendEntry {
            guid: guid.raw(),
            online: friend_status(online, player, guid, config),
        })
        .collect();
    let ignored: Vec<u64> = me.ignores.iter().map(|&guid| guid.raw()).collect();
    send_raw_to(online, player, friend_list(&friends));
    send_raw_to(online, player, ignore_list(&ignored));
}

/// Tells everyone who has `who` on their friends list, and may see them there, that `who` just came
/// online or went offline. Call it while `who` is still in the directory.
///
/// A `FRIEND_ONLINE` carries `who`'s real status block. Upstream fills it from
/// `GetFriendInfo(player, player's own guid)`, which finds nothing and sends the default OFFLINE
/// zeros; see `UPSTREAM_BUGS.md` (the login `FRIEND_ONLINE` broadcast tells every lister the friend
/// is offline, in no zone, at level 0).
///
/// upstream: `SocialMgr::SendFriendStatus(…, broadcast = true)` →
/// `SocialMgr::BroadcastToFriendListers`.
pub(crate) fn fan_friend_presence(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    who: ObjectGuid,
    result: u8,
    config: &ServerConfig,
) {
    let Some(info) = online.get(&who) else {
        return;
    };
    for (&lister, entry) in online {
        if entry.friends.contains(&who) && presence_visible(lister, entry, who, info, config) {
            let _ = entry
                .session
                .send(friend_status_packet(result, who, Some(info)));
        }
    }
}

/// Tells everyone who has `who` on their friends list a status that is not presence (the
/// deleted-character `FRIEND_REMOVED`), with no visibility gate.
/// upstream: the per-friend `SendFriendStatus(…, broadcast = false)` loops.
pub(crate) fn fan_friend_status(
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    who: ObjectGuid,
    result: u8,
) {
    let info = online.get(&who);
    for entry in online.values() {
        if entry.friends.contains(&who) {
            let _ = entry.session.send(friend_status_packet(result, who, info));
        }
    }
}

/// Builds an `SMSG_FRIEND_STATUS` update as an [`Outgoing::Packet`], building `info`'s online
/// status block with the same helper the friend-list path uses, so the two never disagree on the
/// status byte again. The caller has already applied the visibility gate.
///
/// upstream: `SocialMgr::SendFriendStatus`.
pub(crate) fn friend_status_packet(
    result: u8,
    friend: ObjectGuid,
    info: Option<&OnlinePlayer>,
) -> Outgoing {
    let (opcode, body) =
        wire::server::social::friend_status_packet(result, friend.raw(), info.map(online_block));
    Outgoing::Packet { opcode, body }
}

/// The default auto-reply when a player goes `AFK`/`DND` without typing a message.
///
/// upstream: `LANG_PLAYER_DND_DEFAULT` (709) / `LANG_PLAYER_AFK_DEFAULT` (710), the canonical
/// English `mangos_string` rows.
pub(crate) fn default_away_message(dnd: bool) -> &'static str {
    if dnd {
        "Do not Disturb"
    } else {
        "Away from Keyboard"
    }
}

/// The next `player_flags` after a `CMSG_MESSAGECHAT` Afk/Dnd line, given the current flags, the
/// requested mode (`dnd`), and whether the message was empty.
///
/// upstream: `WorldSession::HandleMessagechatOpcode` (`CHAT_MSG_AFK`/`CHAT_MSG_DND`) — already
/// flagged + empty clears; already flagged + non-empty keeps the flag (only the registry's
/// auto-reply changes); not flagged always sets and clears the opposite mode.
pub(crate) fn next_away_flags(flags: u32, dnd: bool, message_empty: bool) -> u32 {
    use crate::entities::{PLAYER_FLAGS_AFK, PLAYER_FLAGS_DND};
    let (bit, other) = if dnd {
        (PLAYER_FLAGS_DND, PLAYER_FLAGS_AFK)
    } else {
        (PLAYER_FLAGS_AFK, PLAYER_FLAGS_DND)
    };
    if flags & bit != 0 {
        // Already flagged: empty clears the flag, non-empty leaves it (and the rest) untouched.
        if message_empty { flags & !bit } else { flags }
    } else {
        // Fresh AFK/DND: set this flag, clear the opposite one.
        (flags | bit) & !other
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AwayMessage, FRIEND_LIMIT, IGNORE_LIMIT, OnlinePlayer, Outgoing, WhoFilters,
        fan_friend_presence, friend_status, friend_status_packet, partition_social_capped,
        respond_who,
    };
    use crate::config::ServerConfig;
    use crate::groups::PartyStats;
    use crate::guilds::GuildRegistry;
    use shared::{HighGuid, ObjectGuid};
    use std::collections::HashMap;
    use wire::server::social::friend_result;

    /// One row of a decoded `SMSG_WHO` body: name, guild, level, class, race, zone.
    struct WhoRow {
        name: String,
        class: u32,
        race: u32,
    }

    /// Builds an online directory entry for a `/who` test.
    fn online_player(
        name: &str,
        race: u8,
        class: u8,
        zone: u16,
        session: crate::session_channel::SessionSender,
    ) -> OnlinePlayer {
        OnlinePlayer {
            name: name.to_owned(),
            alliance: true,
            session,
            away: None,
            gm_level: 0,
            gm_mode: false,
            taxi_cheat: false,
            gm_invisible: false,
            unkillable: false,
            auction_access_mode: 0,
            recall_point: None,
            gm_chat: false,
            accept_whispers: true,
            accept_tickets: false,
            whisper_restriction: false,
            party_stats: PartyStats {
                level: 60,
                zone,
                ..PartyStats::default()
            },
            race,
            class,
            lfg_talent_tab: 0,
            account_id: 1,
            friends: Vec::new(),
            ignores: Vec::new(),
            map_id: 0,
            instance_id: 0,
            is_bot: false,
            pos_x: 0.0,
            pos_y: 0.0,
            pos_z: 0.0,
            guild_id: 0,
            locale: crate::locales::DEFAULT_LOCALE,
        }
    }

    /// The two leading counts of an `SMSG_WHO` body: `(displaycount, matchcount)`.
    fn decode_counts(body: &[u8]) -> (u32, u32) {
        let word = |at: usize| -> u32 {
            let bytes: [u8; 4] = body
                .get(at..at + 4)
                .and_then(|slice| slice.try_into().ok())
                .unwrap_or([0; 4]);
            u32::from_le_bytes(bytes)
        };
        (word(0), word(4))
    }

    /// Decodes the hand-serialized `SMSG_WHO` body `respond_who` sends.
    fn decode_who(body: &[u8]) -> Vec<WhoRow> {
        let mut cursor = 8; // displaycount + matchcount
        let mut rows = Vec::new();
        let read_cstr = |body: &[u8], cursor: &mut usize| -> String {
            let start = *cursor;
            while body.get(*cursor).is_some_and(|&b| b != 0) {
                *cursor += 1;
            }
            let text =
                String::from_utf8_lossy(body.get(start..*cursor).unwrap_or_default()).into_owned();
            *cursor += 1;
            text
        };
        let read_u32 = |body: &[u8], cursor: &mut usize| -> u32 {
            let bytes: [u8; 4] = body
                .get(*cursor..*cursor + 4)
                .and_then(|slice| slice.try_into().ok())
                .unwrap_or([0; 4]);
            *cursor += 4;
            u32::from_le_bytes(bytes)
        };
        while cursor < body.len() {
            let name = read_cstr(body, &mut cursor);
            let _guild = read_cstr(body, &mut cursor);
            let _level = read_u32(body, &mut cursor);
            let class = read_u32(body, &mut cursor);
            let race = read_u32(body, &mut cursor);
            let _zone = read_u32(body, &mut cursor);
            rows.push(WhoRow { name, class, race });
        }
        rows
    }

    /// Runs a `/who` with `filters` over a Human/Warrior asker plus a Dwarf/Paladin in zone 1519,
    /// and returns the decoded rows the asker received.
    fn who_rows(filters: &WhoFilters) -> Vec<WhoRow> {
        let (asker_tx, mut asker_rx) = crate::session_channel::session_channel(0, "client");
        let (other_tx, _other_rx) = crate::session_channel::session_channel(0, "client");
        let asker_guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let other_guid = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let mut online = HashMap::new();
        online.insert(asker_guid, online_player("Asker", 1, 1, 1519, asker_tx));
        online.insert(
            other_guid,
            online_player("Bronzebeard", 3, 2, 1537, other_tx),
        );
        respond_who(
            &online,
            &GuildRegistry::default(),
            asker_guid,
            1,
            60,
            "",
            filters,
            &ServerConfig::default(),
        );
        let sent = asker_rx.try_recv().expect("the asker gets an SMSG_WHO");
        match sent {
            super::Outgoing::Packet { body, .. } => decode_who(&body),
            _ => panic!("SMSG_WHO is hand-serialized as a raw packet"),
        }
    }

    /// The body's two leading words are `displaycount` (rows sent, capped at 49) then `matchcount`
    /// (every match, itself clamped by `MaxWhoListReturns`). The scan must NOT stop at the 49th row
    /// or the client's "N players total" line under-reports.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    #[test]
    fn the_who_body_reports_every_match_not_just_the_displayed_rows() {
        let (asker_tx, mut asker_rx) = crate::session_channel::session_channel(0, "client");
        let asker_guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let mut online = HashMap::new();
        online.insert(asker_guid, online_player("Asker", 1, 1, 1519, asker_tx));
        // 119 more Human warriors: 120 matches in total, 49 of which are displayed.
        for counter in 2..=120_u32 {
            // The filler sessions are never read from; `respond_who` only sends to the asker.
            let (tx, _rx) = crate::session_channel::session_channel(0, "client");
            online.insert(
                ObjectGuid::from_high_counter(HighGuid::Player, counter),
                online_player(&format!("Filler{counter}"), 1, 1, 1519, tx),
            );
        }
        let mut config = ServerConfig::default();
        // 0 disables upstream's MaxWhoListReturns clamp, so the raw match count is reported.
        config.server.max_who_list_returns = 0;
        respond_who(
            &online,
            &GuildRegistry::default(),
            asker_guid,
            1,
            60,
            "",
            &WhoFilters {
                race_mask: u32::MAX,
                class_mask: u32::MAX,
                ..WhoFilters::default()
            },
            &config,
        );
        let sent = asker_rx.try_recv().expect("the asker gets an SMSG_WHO");
        let super::Outgoing::Packet { body, .. } = sent else {
            panic!("SMSG_WHO is hand-serialized as a raw packet");
        };
        assert_eq!(
            decode_counts(&body),
            (49, 120),
            "49 rows displayed, 120 matched"
        );
        assert_eq!(decode_who(&body).len(), 49, "only 49 rows ride the packet");
    }

    /// `/who` lists only players globally visible to the asker: an invisible GM is left out even
    /// when `GM.InWhoList.Level` admits their rank, and listed once visible again.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    /// (:171-173, `if (!pl->IsVisibleGloballyFor(_player)) continue;`)
    #[test]
    fn an_invisible_gm_is_not_on_the_who_list() {
        let (asker_tx, mut asker_rx) = crate::session_channel::session_channel(0, "client");
        let (gm_tx, _gm_rx) = crate::session_channel::session_channel(0, "client");
        let asker_guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let gm_guid = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let mut online = HashMap::new();
        online.insert(asker_guid, online_player("Asker", 1, 1, 1519, asker_tx));
        let mut gm = online_player("Overseer", 1, 1, 1519, gm_tx);
        gm.gm_level = 1;
        gm.gm_invisible = true;
        online.insert(gm_guid, gm);
        let mut config = ServerConfig::default();
        config.gm.in_who_list_level = 1;
        let filters = WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            ..WhoFilters::default()
        };
        let mut names = |online: &HashMap<ObjectGuid, OnlinePlayer>| -> Vec<String> {
            respond_who(
                online,
                &GuildRegistry::default(),
                asker_guid,
                1,
                60,
                "",
                &filters,
                &config,
            );
            match asker_rx.try_recv().expect("the asker gets an SMSG_WHO") {
                super::Outgoing::Packet { body, .. } => {
                    let mut names: Vec<String> =
                        decode_who(&body).into_iter().map(|row| row.name).collect();
                    names.sort();
                    names
                }
                _ => panic!("SMSG_WHO is hand-serialized as a raw packet"),
            }
        };

        let hidden = names(&online);
        if let Some(entry) = online.get_mut(&gm_guid) {
            entry.gm_invisible = false;
        }
        let shown = names(&online);

        assert_eq!(hidden, vec!["Asker".to_owned()]);
        assert_eq!(shown, vec!["Asker".to_owned(), "Overseer".to_owned()]);
    }

    /// With the shipped `MaxWhoListReturns = 49`, the reported match count is clamped to it.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    #[test]
    fn the_max_who_list_returns_config_clamps_the_reported_match_count() {
        let (asker_tx, mut asker_rx) = crate::session_channel::session_channel(0, "client");
        let asker_guid = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let mut online = HashMap::new();
        online.insert(asker_guid, online_player("Asker", 1, 1, 1519, asker_tx));
        for counter in 2..=60_u32 {
            let (tx, _rx) = crate::session_channel::session_channel(0, "client");
            online.insert(
                ObjectGuid::from_high_counter(HighGuid::Player, counter),
                online_player(&format!("Filler{counter}"), 1, 1, 1519, tx),
            );
        }
        respond_who(
            &online,
            &GuildRegistry::default(),
            asker_guid,
            1,
            60,
            "",
            &WhoFilters {
                race_mask: u32::MAX,
                class_mask: u32::MAX,
                ..WhoFilters::default()
            },
            &ServerConfig::default(),
        );
        let sent = asker_rx.try_recv().expect("the asker gets an SMSG_WHO");
        let super::Outgoing::Packet { body, .. } = sent else {
            panic!("SMSG_WHO is hand-serialized as a raw packet");
        };
        assert_eq!(decode_counts(&body), (49, 49), "60 matches clamped to 49");
    }

    /// The client sends the race/class filter as `1 << race` / `1 << class` — NOT `1 << (id - 1)`.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    #[test]
    fn the_who_race_and_class_masks_are_indexed_by_the_raw_id() {
        // Dwarf is race 3 → bit 3; Paladin is class 2 → bit 2.
        let dwarves = who_rows(&WhoFilters {
            race_mask: 1 << 3,
            class_mask: u32::MAX,
            ..WhoFilters::default()
        });
        assert_eq!(dwarves.len(), 1, "only the dwarf answers a dwarf-only /who");
        assert_eq!(dwarves.first().map(|row| row.race), Some(3));

        let paladins = who_rows(&WhoFilters {
            race_mask: u32::MAX,
            class_mask: 1 << 2,
            ..WhoFilters::default()
        });
        assert_eq!(
            paladins.len(),
            1,
            "only the paladin answers a paladin-only /who"
        );
        assert_eq!(paladins.first().map(|row| row.class), Some(2));
    }

    /// An all-zero mask matches nobody upstream: the loop is a plain `mask & (1 << id)` with no
    /// "0 means any" shortcut (the client always sends a full mask for an unfiltered query).
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    #[test]
    fn an_empty_who_race_mask_matches_nobody() {
        let rows = who_rows(&WhoFilters {
            race_mask: 0,
            class_mask: u32::MAX,
            ..WhoFilters::default()
        });
        assert!(rows.is_empty(), "a zero race mask admits no one");
    }

    /// The free-text strings are OR'd, not AND'd: the first one that hits the player or guild name
    /// shows the row.
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    #[test]
    fn the_who_search_strings_are_or_matched() {
        let rows = who_rows(&WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            search_strings: vec!["bronze".to_owned(), "nosuchthing".to_owned()],
            ..WhoFilters::default()
        });
        assert_eq!(rows.len(), 1, "one matching string is enough");
        assert_eq!(
            rows.first().map(|row| row.name.as_str()),
            Some("Bronzebeard")
        );
    }

    /// An `AreaTable.dbc` row carrying just an id and an English name — everything else zeroed;
    /// the `/who` zone-name arm reads nothing else.
    #[expect(
        clippy::default_trait_access,
        reason = "the row's key/flag types are wow_dbc-internal; `AreaFlags` lives in wow_world_base, \
                  which this crate reaches only through wow_dbc and so cannot name"
    )]
    fn area_row(id: u32, name: &str) -> wow_dbc::vanilla_tables::area_table::AreaTableRow {
        wow_dbc::vanilla_tables::area_table::AreaTableRow {
            id: wow_dbc::vanilla_tables::area_table::AreaTableKey::new(id),
            map: Default::default(),
            parent_area_table: Default::default(),
            area_bit: 0,
            flags: Default::default(),
            sound_preferences: Default::default(),
            sound_preferences_underwater: Default::default(),
            sound_ambience: Default::default(),
            zone_music: Default::default(),
            zone_music_intro: Default::default(),
            exploration_level: 0,
            area_name: wow_dbc::LocalizedString {
                en_gb: name.to_owned(),
                ..Default::default()
            },
            faction_group: Default::default(),
            liquid_type: Default::default(),
            min_elevation: 0,
            ambient_multiplier: 0.0,
            light: Default::default(),
        }
    }

    /// A `Dbc` holding only the two zones the `/who` tests stand their characters in.
    fn who_dbc() -> dbc::Dbc {
        let mut dbc = dbc::Dbc::empty();
        dbc.area_tables.rows.push(area_row(1519, "Stormwind City"));
        dbc.area_tables.rows.push(area_row(1537, "Ironforge"));
        dbc
    }

    /// `/who <zone>` matches the zone name the searcher's own client displayed.
    ///
    /// The `AreaTable.dbc` name column is nine fields — eight locale slots and a flags mask — and
    /// which slot is read is the session's DBC locale, not slot 0. A German session types
    /// "Sturmwind" because that is what its client shows; matching that against slot 0
    /// ("Stormwind City") would answer nobody.
    ///
    /// The German slot is filled synthetically here, and it has to be: every extracted data root on
    /// this project is single-locale, so slots 1-7 are empty everywhere and a resolver that ignored
    /// its locale argument would pass any test built from real data.
    ///
    /// Mutation: `resolve_search_areas` reading `row.area_name.en_gb` instead of
    /// `dbc::locale_string(.., locale.index())` fails this and only this test.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode` (:226)
    #[test]
    fn the_who_zone_arm_reads_the_searchers_dbc_locale() {
        // Arrange: Stormwind with a German name in slot 3 (deDE) and its English name in slot 0.
        let mut dbc = dbc::Dbc::empty();
        let mut stormwind = area_row(1519, "Stormwind City");
        stormwind.area_name.de_de = "Sturmwind".to_owned();
        dbc.area_tables.rows.push(stormwind);

        let german_needle = || WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            search_strings: vec!["sturmwind".to_owned()],
            ..WhoFilters::default()
        };

        // Act / Assert: the German session resolves it, the English one does not.
        let mut deutsch = german_needle();
        deutsch.resolve_search_areas(&dbc, crate::locales::Locale::DeDe);
        assert_eq!(
            deutsch.search_areas,
            vec![vec![1519]],
            "a deDE session searching what its client showed finds the zone"
        );

        let mut english = german_needle();
        english.resolve_search_areas(&dbc, crate::locales::DEFAULT_LOCALE);
        assert_eq!(
            english.search_areas,
            vec![Vec::<u32>::new()],
            "an enUS session must not match a name it was never shown"
        );

        // And the English needle is the mirror image, so neither direction is a free pass.
        let mut english_needle = WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            search_strings: vec!["stormwind".to_owned()],
            ..WhoFilters::default()
        };
        english_needle.resolve_search_areas(&dbc, crate::locales::DEFAULT_LOCALE);
        assert_eq!(english_needle.search_areas, vec![vec![1519]]);
    }

    /// The third arm of upstream's `s_show` OR is the candidate's ZONE NAME:
    /// `Utf8FitTo(GetAreaEntryByAreaID(pzoneid)->area_name, str[i])`. `/who ironforge` therefore
    /// answers everyone standing in Ironforge, not just characters called "Ironforge".
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode`
    #[test]
    fn a_who_search_string_matches_the_candidates_zone_name() {
        let mut filters = WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            search_strings: vec!["ironforge".to_owned()],
            ..WhoFilters::default()
        };
        filters.resolve_search_areas(&who_dbc(), crate::locales::DEFAULT_LOCALE);

        let rows = who_rows(&filters);

        assert_eq!(rows.len(), 1, "the dwarf in Ironforge (zone 1537) answers");
        assert_eq!(
            rows.first().map(|row| row.name.as_str()),
            Some("Bronzebeard")
        );
    }

    /// The resolution is case-insensitive and a substring match on both sides (upstream lowers the
    /// needle with `wstrToLower` and `Utf8FitTo` lowers the area name), and a needle that matches no
    /// area name resolves to an empty set — leaving the row to the player/guild-name arms.
    /// upstream: classic/src/shared/Util/Util.cpp `Utf8FitTo`
    #[test]
    fn the_who_zone_name_arm_is_a_case_insensitive_substring() {
        let mut wind = WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            search_strings: vec!["WIND CIT".to_owned()],
            ..WhoFilters::default()
        };
        wind.resolve_search_areas(&who_dbc(), crate::locales::DEFAULT_LOCALE);
        assert_eq!(
            wind.search_areas,
            vec![vec![1519]],
            "a mixed-case substring of Stormwind City resolves to it"
        );

        let mut nowhere = WhoFilters {
            race_mask: u32::MAX,
            class_mask: u32::MAX,
            search_strings: vec!["nosuchzone".to_owned()],
            ..WhoFilters::default()
        };
        nowhere.resolve_search_areas(&who_dbc(), crate::locales::DEFAULT_LOCALE);
        assert_eq!(nowhere.search_areas, vec![Vec::<u32>::new()]);
        assert!(
            who_rows(&nowhere).is_empty(),
            "a needle matching no zone and no name shows nobody"
        );
    }

    /// The `SMSG_FRIEND_STATUS` online block's status byte, checked against the enum by number.
    ///
    /// `FriendStatus` (`SocialMgr.h:31-37`) is `OFFLINE = 0, ONLINE = 1, AFK = 2, UNK3 = 3,
    /// DND = 4`. The DND arm wrote **3**, i.e. `FRIEND_STATUS_UNK3`, so every DND contact was
    /// reported as an unknown state. The port contradicted itself on exactly this byte: the sibling
    /// `SMSG_FRIEND_LIST` path builds the same status through gtker's `Friend_FriendStatus`, whose
    /// `as_int()` is Offline 0 / Online 1 / Afk 2 / Unknown3 3 / Dnd 4 — so a DND friend read 4 in
    /// the friend list and 3 in the status update.
    ///
    /// upstream: classic/src/game/Social/SocialMgr.h `enum FriendStatus` (:31-37) over
    /// classic/src/game/Social/SocialMgr.cpp `SocialMgr::SendFriendStatus` (:234-255)
    #[test]
    fn the_friend_status_block_reports_dnd_as_four_not_unk3() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 5);
        // The status byte sits right after `u8 result` + `u64 guid`.
        let status_byte = |away: Option<AwayMessage>| -> Option<u8> {
            let (session, _rx) = crate::session_channel::session_channel(0, "client");
            let mut who = online_player("Friend", 1, 1, 12, session);
            who.away = away;
            match friend_status_packet(friend_result::ONLINE, guid, Some(&who)) {
                Outgoing::Packet { opcode, body } => {
                    assert_eq!(opcode, 0x0068, "SMSG_FRIEND_STATUS");
                    body.get(9).copied()
                }
                other => panic!("the online block needs the raw lane, got {other:?}"),
            }
        };

        assert_eq!(
            status_byte(Some(AwayMessage {
                dnd: true,
                message: String::new(),
            })),
            Some(4),
            "FRIEND_STATUS_DND is 4; 3 is FRIEND_STATUS_UNK3"
        );
        // The two arms that were already right must stay right.
        assert_eq!(
            status_byte(Some(AwayMessage {
                dnd: false,
                message: String::new(),
            })),
            Some(2),
            "FRIEND_STATUS_AFK"
        );
        assert_eq!(status_byte(None), Some(1), "FRIEND_STATUS_ONLINE");
    }

    /// The contact caps apply on LOAD, not only on add.
    ///
    /// Upstream's `LoadFromDB` drops overflow rows silently — a bare `continue` — where the add path
    /// returns a result code the handler turns into `FRIEND_LIST_FULL`. The two behave differently on
    /// purpose, which is why they are not one helper. Order is the query's: the FIRST rows survive.
    ///
    /// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::LoadFromDB` (:305-322), caps
    /// `SocialMgr.h:107-108`
    #[test]
    fn the_social_caps_apply_on_load_and_keep_the_first_rows() {
        let rows: Vec<(ObjectGuid, bool)> = (0..60)
            .map(|i| (ObjectGuid::from_raw(i + 1), false))
            .chain((0..40).map(|i| (ObjectGuid::from_raw(i + 1000), true)))
            .collect();

        let (friends, ignores) = partition_social_capped(rows);

        assert_eq!(friends.len(), FRIEND_LIMIT, "50 friends, not 60");
        assert_eq!(ignores.len(), IGNORE_LIMIT, "25 ignores, not 40");
        // The first rows survive, matching upstream's counter walk.
        assert_eq!(friends.first().copied(), Some(ObjectGuid::from_raw(1)));
        assert_eq!(ignores.first().copied(), Some(ObjectGuid::from_raw(1000)));
        // And an under-cap set is untouched — the cap must not truncate a normal list.
        let (few, none) = partition_social_capped(vec![(ObjectGuid::from_raw(7), false)]);
        assert_eq!(few.len(), 1);
        assert!(none.is_empty());
    }

    /// A viewer and one contact in a fresh directory, both Alliance players.
    fn viewer_and_contact() -> (
        HashMap<ObjectGuid, OnlinePlayer>,
        ObjectGuid,
        ObjectGuid,
        crate::session_channel::SessionReceiver,
    ) {
        let viewer = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let contact = ObjectGuid::from_high_counter(HighGuid::Player, 2);
        let (viewer_tx, viewer_rx) = crate::session_channel::session_channel(0, "client");
        let (contact_tx, _contact_rx) = crate::session_channel::session_channel(0, "client");
        let mut online = HashMap::new();
        let mut me = online_player("Viewer", 1, 1, 12, viewer_tx);
        me.friends.push(contact);
        online.insert(viewer, me);
        online.insert(contact, online_player("Contact", 1, 1, 12, contact_tx));
        (online, viewer, contact, viewer_rx)
    }

    /// A friend shows online only where `/who` would show them — a plain player does not see a GM
    /// above `GM.InWhoList.Level`, nor (without `AllowTwoSide.WhoList`) the other faction, nor a GM
    /// who is invisible; a GM viewer sees past the first two and past an invisible GM of no higher
    /// rank.
    ///
    /// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::GetFriendInfo` (the security /
    /// team / `GM.InWhoList.Level` gate and `IsVisibleGloballyFor`), Entities/Player.cpp
    /// `Player::IsVisibleGloballyFor`.
    #[test]
    fn a_friends_online_status_honours_the_who_list_and_visibility_gates() {
        let config = ServerConfig::default();
        let (mut online, viewer, contact, _rx) = viewer_and_contact();
        assert!(friend_status(&online, viewer, contact, &config).is_some());

        let set = |online: &mut HashMap<ObjectGuid, OnlinePlayer>,
                   guid,
                   f: &dyn Fn(&mut OnlinePlayer)| {
            if let Some(entry) = online.get_mut(&guid) {
                f(entry);
            }
        };

        // A GM above the who-list level is hidden from a player, shown to a GM.
        set(&mut online, contact, &|c| c.gm_level = 4);
        assert!(friend_status(&online, viewer, contact, &config).is_none());
        set(&mut online, viewer, &|v| v.gm_level = 1);
        assert!(friend_status(&online, viewer, contact, &config).is_some());

        // The other faction is hidden from a player unless the who list is two-sided.
        set(&mut online, viewer, &|v| v.gm_level = 0);
        set(&mut online, contact, &|c| {
            c.gm_level = 0;
            c.alliance = false;
        });
        assert!(friend_status(&online, viewer, contact, &config).is_none());
        let mut two_side = ServerConfig::default();
        two_side.allow_two_side.who_list = true;
        assert!(friend_status(&online, viewer, contact, &two_side).is_some());

        // An invisible GM is hidden from a player and from a lower GM, shown to an equal one.
        set(&mut online, contact, &|c| {
            c.alliance = true;
            c.gm_level = 2;
            c.gm_invisible = true;
        });
        assert!(friend_status(&online, viewer, contact, &config).is_none());
        set(&mut online, viewer, &|v| v.gm_level = 1);
        assert!(friend_status(&online, viewer, contact, &config).is_none());
        set(&mut online, viewer, &|v| v.gm_level = 2);
        assert!(friend_status(&online, viewer, contact, &config).is_some());
    }

    /// The login/logout broadcast reaches only the friend-listers who may see the player.
    ///
    /// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::BroadcastToFriendListers`.
    #[test]
    fn the_presence_broadcast_skips_listers_who_may_not_see_the_player() {
        let config = ServerConfig::default();
        let (mut online, _, contact, mut viewer_rx) = viewer_and_contact();
        if let Some(c) = online.get_mut(&contact) {
            c.gm_level = 3;
            c.gm_invisible = true;
        }

        fan_friend_presence(&online, contact, friend_result::ONLINE, &config);
        assert!(
            viewer_rx.try_recv().is_err(),
            "an invisible GM signs on unannounced"
        );

        if let Some(c) = online.get_mut(&contact) {
            c.gm_invisible = false;
        }
        fan_friend_presence(&online, contact, friend_result::ONLINE, &config);
        assert!(viewer_rx.try_recv().is_ok(), "a visible one is announced");
    }

    /// The login `FRIEND_ONLINE` carries the friend's real status block (online, zone, level,
    /// class), not the all-zero OFFLINE block upstream fills by looking the player up in their own
    /// friends list. See `UPSTREAM_BUGS.md` (the login `FRIEND_ONLINE` broadcast tells every lister
    /// the friend is offline, in no zone, at level 0).
    ///
    /// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::SendFriendStatus` (:234-261)
    #[test]
    fn the_login_friend_online_carries_the_friends_real_status() {
        let config = ServerConfig::default();
        let (online, _, contact, mut viewer_rx) = viewer_and_contact();

        fan_friend_presence(&online, contact, friend_result::ONLINE, &config);

        let Ok(super::Outgoing::Packet { body, .. }) = viewer_rx.try_recv() else {
            panic!("the lister is told");
        };
        let block = online.get(&contact).map(super::online_block);
        assert_eq!(
            body,
            wire::server::social::friend_status_packet(friend_result::ONLINE, contact.raw(), block)
                .1
        );
        assert_eq!(body.get(9), Some(&1), "FRIEND_STATUS_ONLINE");
        assert_eq!(
            body.get(14..18),
            Some(&60_u32.to_le_bytes()[..]),
            "the friend's level"
        );
    }
}
