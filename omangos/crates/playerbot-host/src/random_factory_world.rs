//! The native [`RandomFactoryWorld`] — the host side of the random-bot population *factory* (Phase
//! G3).
//!
//! [`random::host::install`](playerbot::random::host::install) is given one of these on the
//! bot-manager thread; the ported factory orchestration
//! ([`create_random_bots`](playerbot::random::factory::create_random_bots) /
//! `create_random_guilds`) drives every CMaNGOS-side operation through it. Responsibilities:
//!
//! * **Account scan / create / delete** — `realm.account` (creation reuses
//!   [`auth::create_account`] with [`AccountKind::Bot`]; deletion cascades the account's characters).
//! * **Character count / query / create / delete** — `vanilla.character` (creation reuses
//!   [`character::create`], the same path `CMSG_CHAR_CREATE` takes, so a bot character is built
//!   exactly like a player's; deletion cascades its owned rows).
//! * **Name pools** — `ai_playerbot_names` (+ the existing-character-name fallback) and
//!   `ai_playerbot_guild_names`.
//! * **Friends / prune** — `character_social` and the `ai_playerbot_random_bots` orphan prune.
//! * **Guild enumeration / lifecycle** — read from `vanilla.guild`/`guild_member`; create and
//!   disband route through the [`WorldHandle`] bridge to the authoritative cross-map
//!   `GuildRegistry` (unreachable from this thread), which persists.
//!
//! The synchronous trait drives the async pool / world handle through a Tokio handle, so it must be
//! called off a Tokio worker (the dedicated bot-manager thread), like [`crate::EventStore`] and
//! [`crate::NativeItemWorld`].
//!
//! Guild create/disband and the cosmetic `set_guild_emblem`/`set_guild_info` all route through the
//! [`WorldHandle`] bridge to the authoritative registry; `query_char_appearance` rolls a real look
//! from `CharSections.dbc`. The arena-team methods keep the trait defaults (the path is a Classic
//! stub).
//!
//! upstream: classic/src/modules/Bots `RandomPlayerbotFactory`.

use std::sync::Arc;

use auth::AccountKind;
use character::{Appearance, NewCharacter};
use dbc::Dbc;
use playerbot::random::races::{GENDER_FEMALE, RACE_NIGHTELF, RACE_TAUREN, RACE_UNDEAD};
use playerbot_world::{
    BotDeleteEvent, CharAppearance, CharacterAccount, CreateParams, NamePoolRow, PlayerSnapshot,
    RandomFactoryWorld,
};
use rand::Rng;
use shared::{HighGuid, ObjectGuid};
use sqlx::PgPool;
use world_core::WorldHandle;

/// The native random-bot factory world (see module docs).
pub struct NativeRandomFactoryWorld {
    pool: PgPool,
    dbc: Arc<Dbc>,
    world: WorldHandle,
    rt: tokio::runtime::Handle,
    /// Level a freshly-created bot character starts at (`server.start_player_level`); the manager
    /// re-rolls its level later. upstream: `StartPlayerLevel`.
    start_level: u8,
    /// Copper a freshly-created bot character starts with (`server.start_player_money`).
    start_money: u32,
}

impl NativeRandomFactoryWorld {
    /// Build the factory world over the DB pool, the DBC stores, the world registry handle, a
    /// runtime handle (to drive the async pool/world from the synchronous trait), and the server's
    /// starting level/money for new bot characters.
    #[must_use]
    pub fn new(
        pool: PgPool,
        dbc: Arc<Dbc>,
        world: WorldHandle,
        rt: tokio::runtime::Handle,
        start_level: u8,
        start_money: u32,
    ) -> Self {
        Self {
            pool,
            dbc,
            world,
            rt,
            start_level,
            start_money,
        }
    }

    /// A player [`ObjectGuid`] from a character low guid.
    fn player_guid(low: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, low)
    }

    /// The raw `bigint` bit pattern of a player guid, for the `bigint` guid columns (a high bit is
    /// not negative).
    fn player_guid_bigint(low: u32) -> i64 {
        i64::from_ne_bytes(Self::player_guid(low).raw().to_ne_bytes())
    }
}

impl RandomFactoryWorld for NativeRandomFactoryWorld {
    fn urand_range(&self, min: u32, max: u32) -> u32 {
        if max <= min {
            return min;
        }
        rand::rng().random_range(min..=max)
    }

    fn query_bot_delete_event(&self) -> BotDeleteEvent {
        // A row at all = scheduled; value > 1 = "delete every bot regardless of friend / guild".
        let row: Option<i64> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i64>(
                "SELECT value FROM vanilla.ai_playerbot_random_bots \
                     WHERE owner = 0 AND bot = 0 AND event = 'bot_delete'",
            )
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "reading bot_delete event");
            None
        });
        BotDeleteEvent {
            scheduled: row.is_some(),
            delete_friends: row.unwrap_or(0) > 1,
        }
    }

    fn query_account_id_by_name(&self, name: &str) -> u32 {
        let id: Option<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i32>("SELECT id FROM realm.account WHERE username = $1")
                .bind(name)
                .fetch_optional(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, name, "looking up account by name");
            None
        });
        id.and_then(|id| u32::try_from(id).ok()).unwrap_or(0)
    }

    fn query_account_ids_like_prefix(&self, prefix: &str) -> Vec<u32> {
        // Only bot accounts are eligible for the random-bot delete pass — a kind filter keeps a
        // prefix collision from ever touching a real player account. upstream: the `account LIKE
        // 'prefix%'` scan, narrowed to bot accounts.
        let pattern = format!("{prefix}%");
        let ids: Vec<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i32>(
                "SELECT id FROM realm.account WHERE kind = 'bot' AND username LIKE $1",
            )
            .bind(&pattern)
            .fetch_all(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, prefix, "scanning accounts by prefix");
            Vec::new()
        });
        ids.into_iter()
            .filter_map(|id| u32::try_from(id).ok())
            .collect()
    }

    fn create_account(&self, name: &str, password: &str, _max_expansion: u8) {
        // An empty password means "use the account name as the password" (the legacy default).
        let password = if password.is_empty() { name } else { password };
        let result = crate::rt_bridge::block_anywhere(
            &self.rt,
            auth::create_account(&self.pool, name, password, AccountKind::Bot),
        );
        match result {
            Ok(id) => tracing::debug!(name, id, "created random-bot account"),
            Err(err) => tracing::error!(?err, name, "creating random-bot account"),
        }
    }

    fn delete_account(&self, account_id: u32) {
        let Ok(id) = i32::try_from(account_id) else {
            return;
        };
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            // Deleting the characters first cascades their owned rows (inventory, spells, …); then
            // the account row goes. upstream: `AccountMgr::DeleteAccount`.
            sqlx::query("DELETE FROM vanilla.character WHERE account_id = $1")
                .bind(id)
                .execute(&self.pool)
                .await?;
            sqlx::query("DELETE FROM realm.account WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await
        });
        if let Err(err) = result {
            tracing::error!(?err, account_id, "deleting random-bot account");
        }
    }

    fn get_character_count(&self, account_id: u32) -> u32 {
        let Ok(id) = i32::try_from(account_id) else {
            return 0;
        };
        let count: i64 = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM vanilla.character WHERE account_id = $1",
            )
            .bind(id)
            .fetch_one(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, account_id, "counting characters");
            0
        });
        u32::try_from(count).unwrap_or(0)
    }

    fn query_characters_by_account(&self, account_id: u32) -> Vec<u32> {
        let Ok(id) = i32::try_from(account_id) else {
            return Vec::new();
        };
        let guids: Vec<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i32>("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(id)
                .fetch_all(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, account_id, "listing characters by account");
            Vec::new()
        });
        guids
            .into_iter()
            .filter_map(|g| u32::try_from(g).ok())
            .collect()
    }

    fn query_friend_guids(&self) -> Vec<u32> {
        // Friend contacts are stored as raw player ObjectGuids; the factory wants the low guid.
        let raws: Vec<i64> = crate::rt_bridge::block_anywhere(&self.rt, async {
                sqlx::query_scalar::<_, i64>(
                    "SELECT DISTINCT contact_guid FROM vanilla.character_social WHERE is_ignore = false",
                )
                .fetch_all(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "reading friend guids");
                Vec::new()
            });
        raws.into_iter()
            .map(|raw| ObjectGuid::from_raw(u64::from_ne_bytes(raw.to_ne_bytes())).counter())
            .collect()
    }

    fn on_player_login_error(&self, guid_low: u32) {
        // Drop any pending manager state for a character about to be deleted (the analog of the C++
        // `OnPlayerLoginError` removing it from the login queue / player map). upstream:
        // `RandomPlayerbotMgr::OnPlayerLoginError`.
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query("DELETE FROM vanilla.ai_playerbot_random_bots WHERE bot = $1")
                .bind(i64::from(guid_low))
                .execute(&self.pool)
                .await
        });
        if let Err(err) = result {
            tracing::error!(?err, guid_low, "dropping pending bot state");
        }
    }

    fn delete_character_from_db(&self, guid_low: u32, account_id: u32) {
        // Routed through the world registry, the same bridge guild create/disband takes: a bot
        // character owns a guild membership, a party slot, a place on other bots' friends lists,
        // charters, pets and mail, and only the registry task can unwind those. A bare
        // `DELETE FROM vanilla.character` would strand every one of them.
        // upstream: `Player::DeleteFromDB`.
        let removed = crate::rt_bridge::block_anywhere(
            &self.rt,
            self.world.delete_character(
                guid_low,
                world_core::world::CharacterDeletion::Remove {
                    account_id: Some(account_id),
                },
            ),
        );
        if !removed {
            tracing::warn!(guid_low, account_id, "bot character was already gone");
        }
    }

    fn prune_random_bots_table(&self) {
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query(
                "DELETE FROM vanilla.ai_playerbot_random_bots \
                 WHERE bot <> 0 AND bot NOT IN (SELECT guid FROM vanilla.character)",
            )
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, "pruning orphaned random-bot rows");
        }
    }

    fn query_name_pool(&self) -> Vec<NamePoolRow> {
        let rows: Vec<(String, i16, bool)> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (String, i16, bool)>(
                "SELECT n.name, n.type, \
                            EXISTS(SELECT 1 FROM vanilla.character c \
                                   WHERE lower(c.name) = lower(n.name)) AS is_taken \
                     FROM vanilla.ai_playerbot_names n",
            )
            .fetch_all(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading the bot name pool");
            Vec::new()
        });
        rows.into_iter()
            .map(|(name, gender, is_taken)| NamePoolRow {
                gender_index: u8::try_from(gender).unwrap_or(0),
                name,
                is_taken,
            })
            .collect()
    }

    fn query_existing_character_names(&self) -> Vec<NamePoolRow> {
        let names: Vec<String> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, String>("SELECT name FROM vanilla.character")
                .fetch_all(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading existing character names");
            Vec::new()
        });
        names
            .into_iter()
            .map(|name| NamePoolRow {
                gender_index: 0,
                name,
                is_taken: true,
            })
            .collect()
    }

    fn query_random_bot_name(&self, race_and_gender: u8) -> Option<String> {
        crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, String>(
                "SELECT n.name FROM vanilla.ai_playerbot_names n \
                     WHERE n.type = $1 \
                       AND NOT EXISTS(SELECT 1 FROM vanilla.character c \
                                     WHERE lower(c.name) = lower(n.name)) \
                     ORDER BY random() LIMIT 1",
            )
            .bind(i16::from(race_and_gender))
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, race_and_gender, "drawing a random bot name");
            None
        })
    }

    fn query_char_appearance(&self, race: u8, gender: u8) -> Option<CharAppearance> {
        // Roll a random appearance from the race/gender's CharSections rows, mirroring the C++
        // factory's appearance picker. A race/gender with no skins / faces / hairs (an invalid combo
        // or NPC-only race) yields `None`, so the orchestrator skips it.
        let options = self.dbc.char_section_options(race, gender);
        if options.skin_colors.is_empty() || options.faces.is_empty() || options.hairs.is_empty() {
            return None;
        }
        let mut rng = rand::rng();
        let &(face_id, face_color) = pick(&mut rng, &options.faces)?;
        let &(hair_style, hair_color) = pick(&mut rng, &options.hairs)?;
        // Tauren and most female races never get facial hair (the legacy exclusion); otherwise roll a
        // facial-hair colour when any exists. The factory re-applies the same exclusion, so this is
        // belt-and-braces faithful to the C++ bridge.
        let exclude = race == RACE_TAUREN
            || (gender == GENDER_FEMALE && race != RACE_NIGHTELF && race != RACE_UNDEAD);
        let facial_hair = if exclude {
            0
        } else {
            pick(&mut rng, &options.facial_hair_colors)
                .copied()
                .unwrap_or(0)
        };
        // The skin slot carries the chosen face's colour index (matching `Player::Create`'s legacy
        // skin/face mapping). upstream: the `out->skin_color = face.second` assignment.
        Some(CharAppearance {
            skin_color: face_color,
            face_id,
            face_color,
            hair_style,
            hair_color,
            facial_hair,
        })
    }

    fn create_random_bot_character(&self, params: &CreateParams) -> bool {
        crate::rt_bridge::block_anywhere(&self.rt, async {
            let start =
                match character::starting_position(&self.pool, params.race, params.cls).await {
                    Ok(Some(start)) => start,
                    Ok(None) => return false, // invalid race/class combination
                    Err(err) => {
                        tracing::error!(
                            ?err,
                            race = params.race,
                            class = params.cls,
                            "bot start pos"
                        );
                        return false;
                    }
                };
            let outfit = self
                .dbc
                .starting_outfit(params.race, params.cls, params.gender);
            let new = NewCharacter {
                account_id: params.account_id,
                name: &params.name,
                race: params.race,
                class: params.cls,
                gender: params.gender,
                appearance: Appearance {
                    skin: params.skin_color,
                    face: params.face_id,
                    hair_style: params.hair_style,
                    hair_color: params.hair_color,
                    facial_hair: params.facial_hair,
                },
                start,
            };
            match character::create(
                &self.pool,
                &new,
                &outfit,
                &self.dbc,
                self.start_level,
                self.start_money,
                true, // bots never play the intro cinematic
            )
            .await
            {
                Ok(character::CreateOutcome::Created(_)) => true,
                Ok(character::CreateOutcome::NameTaken) => false,
                Err(err) => {
                    tracing::error!(?err, name = params.name, "creating bot character");
                    false
                }
            }
        })
    }

    fn save_and_logout_all_online(&self) {
        // Bot characters are written to the DB by `character::create`'s own transaction, so there is
        // no in-memory bot session to flush here (unlike the C++ factory, which builds the player in
        // memory then SaveToDB + LogoutPlayer). Flush any *online* bots so their live state is
        // durable before the manager continues. upstream: the SaveToDB/LogoutPlayer loop.
        let _ = crate::rt_bridge::block_anywhere(&self.rt, self.world.save_all());
    }

    fn query_character_accounts(&self) -> Vec<CharacterAccount> {
        let rows: Vec<(i32, i32)> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, (i32, i32)>("SELECT account_id, guid FROM vanilla.character")
                .fetch_all(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "scanning character accounts");
            Vec::new()
        });
        rows.into_iter()
            .filter_map(|(account_id, guid)| {
                Some(CharacterAccount {
                    account_id: u32::try_from(account_id).ok()?,
                    guid_low: u32::try_from(guid).ok()?,
                })
            })
            .collect()
    }

    fn get_guild_id_by_leader(&self, leader_guid_low: u32) -> u32 {
        let id: Option<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i32>("SELECT id FROM vanilla.guild WHERE leader_guid = $1")
                .bind(Self::player_guid_bigint(leader_guid_low))
                .fetch_optional(&self.pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, leader_guid_low, "looking up guild by leader");
            None
        });
        id.and_then(|id| u32::try_from(id).ok()).unwrap_or(0)
    }

    fn get_guild_leader_account_id(&self, guild_id: u32) -> u32 {
        let Ok(id) = i32::try_from(guild_id) else {
            return 0;
        };
        // The guild master is rank 0 (GR_GUILDMASTER).
        let account: Option<i32> = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, i32>(
                "SELECT account_id FROM vanilla.guild_member \
                     WHERE guild_id = $1 AND rank_id = 0",
            )
            .bind(id)
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guild_id, "looking up guild leader account");
            None
        });
        account.and_then(|a| u32::try_from(a).ok()).unwrap_or(0)
    }

    fn disband_guild(&self, guild_id: u32) {
        crate::rt_bridge::block_anywhere(&self.rt, self.world.disband_random_bot_guild(guild_id));
    }

    fn get_player_snapshot(&self, guid_low: u32) -> Option<PlayerSnapshot> {
        // The factory's guild path inspects freshly-created, offline bot leaders, so the snapshot is
        // read from the DB (name/level/race + any guild membership). team is derived from race (0
        // Alliance, 1 Horde) — only the Classic-stub arena path compares it.
        let row: Option<(String, i16, i16, i32)> =
            crate::rt_bridge::block_anywhere(&self.rt, async {
                sqlx::query_as::<_, (String, i16, i16, i32)>(
                    "SELECT c.name, c.level, c.race, COALESCE(gm.guild_id, 0) \
                     FROM vanilla.character c \
                     LEFT JOIN vanilla.guild_member gm ON gm.player_guid = $1 \
                     WHERE c.guid = $2",
                )
                .bind(Self::player_guid_bigint(guid_low))
                .bind(i32::try_from(guid_low).unwrap_or(0))
                .fetch_optional(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid_low, "reading player snapshot");
                None
            });
        row.map(|(name, level, race, guild_id)| {
            let race = u8::try_from(race).unwrap_or(0);
            PlayerSnapshot {
                level: u8::try_from(level).unwrap_or(0),
                guild_id: u32::try_from(guild_id).unwrap_or(0),
                team: u32::from(!character::is_alliance_race(race)),
                name,
            }
        })
    }

    fn query_random_guild_name(&self) -> Option<String> {
        crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_scalar::<_, String>(
                "SELECT name FROM vanilla.ai_playerbot_guild_names \
                     WHERE name NOT IN (SELECT name FROM vanilla.guild) \
                     ORDER BY random() LIMIT 1",
            )
            .fetch_optional(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "drawing a random guild name");
            None
        })
    }

    fn create_random_guild(&self, leader_guid_low: u32, name: &str) -> u32 {
        crate::rt_bridge::block_anywhere(
            &self.rt,
            self.world
                .create_random_bot_guild(Self::player_guid(leader_guid_low), name.to_owned()),
        )
    }

    fn set_guild_emblem(
        &self,
        guild_id: u32,
        style: u32,
        color: u32,
        border_style: u32,
        border_color: u32,
        background_color: u32,
    ) {
        // Routes to the authoritative GuildRegistry (fire-and-forget; cosmetic). upstream:
        // `Guild::SetEmblem`.
        self.world.set_random_bot_guild_emblem(
            guild_id,
            style,
            color,
            border_style,
            border_color,
            background_color,
        );
    }

    fn set_guild_info(&self, guild_id: u32, info: &str) {
        // Routes to the GuildRegistry (fire-and-forget; cosmetic). upstream: `Guild::SetGINFO`.
        self.world
            .set_random_bot_guild_info(guild_id, info.to_owned());
    }

    fn log_debug(&self, msg: &str) {
        tracing::debug!(target: "playerbot::random_factory", message = %msg);
    }
}

/// A uniformly-random element of `slice`, or `None` if it is empty. Mirrors the C++ appearance
/// picker's `vec[urand(0, vec.size() - 1)]`.
fn pick<'a, T>(rng: &mut impl Rng, slice: &'a [T]) -> Option<&'a T> {
    if slice.is_empty() {
        None
    } else {
        slice.get(rng.random_range(0..slice.len()))
    }
}
