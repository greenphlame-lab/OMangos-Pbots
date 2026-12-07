//! Player load path (DB → `Player`), extracted from [`super`](super) (the `entities.rs` monolith
//! split).
//!
//! Reads a character and its dependent rows out of the DB into a live [`Player`](crate::entities::Player):
//! the main character load, plus stored auras, cooldowns, entered-instances, spells, action buttons,
//! skills, inventory items, owned gameobjects, and reputations. Pure persistence. Byte-identical: the
//! items move verbatim from `entities.rs`.

use std::collections::HashMap;

use db::PgPool;
use shared::{HighGuid, ObjectGuid};

use super::reputation::load_reputations;

use super::skills::load_skills;

use super::fields::load_actions;
use super::items::load_items;
use super::spells::load_spells;
use super::{load_cooldowns, load_stored_auras};

use crate::entities::{
    ActionButton, Appearance, LoadError, OwnedItem, PLAYER_FLAGS_RESTING, Player, Position,
    PowerKind, PvpInfo, QuestSlot, REST_STATE_NORMAL, REST_STATE_RESTED, SkillRank, Stats,
    UNIT_FLAG_PLAYER_CONTROLLED, byte, count, count_i64, count16, load_honor_history,
    load_today_victim_kills, persistent_player_flags, power_kind, stat_bonus,
};

/// A saved vital pool as `characters.health` / `characters.power` holds it, or `fresh` for a row
/// written before the column existed. Never clamped here: the maximum known at load is the naked
/// one, and the clamp belongs after gear and auras (`clamp_vitals_to_max`).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` — `_LoadInventory`,
/// `_LoadAuras` and `UpdateAllStats()` run before the saved health and power are set (and clamped).
fn saved_pool(stored: Option<i32>, fresh: u32) -> u32 {
    stored.map_or(fresh, i32::unsigned_abs)
}

/// Returns `None` if no such character belongs to the account.
///
/// # Errors
/// Returns [`LoadError`] if a query fails, a stored value is out of range, or the character's
/// race/class/level has no stats row.
// One row-to-entity load; the length is the field count, not branching complexity.
#[expect(clippy::too_many_lines)]
pub async fn load(
    pool: &PgPool,
    account_id: u32,
    guid: u32,
    rest: &crate::config::RestRates,
    loot_store: &crate::loot::LootStore,
) -> Result<Option<Player>, LoadError> {
    let account_id = i32::try_from(account_id).map_err(|source| LoadError::OutOfRange {
        field: "account_id",
        value: i64::from(account_id),
        source,
    })?;
    let guid_low = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;

    let Some(row) = sqlx::query!(
        "SELECT name, race, class, gender, skin, face, hair_style, hair_color, facial_hair, \
                level, map, zone, position_x, position_y, position_z, orientation, \
                player_flags, at_login_flags, xp, money, explored_zones, \
                rest_bonus, rest_source, rest_trigger, logout_time, bank_bag_slots, action_bar, \
                home_map, home_zone, home_x, home_y, home_z, \
                aboard_transport, aboard_x, aboard_y, aboard_z, aboard_orientation, \
                health, power, corpse_map, corpse_x, corpse_y, corpse_z, taximask, taxi_path, \
                reset_talents_cost, reset_talents_time, cinematic, \
                stored_honor, this_week_cp, this_week_kills, \
                lifetime_honorable_kills, lifetime_dishonorable_kills, highest_honor_rank, \
                last_week_standing, instance, \
                total_played, level_played, watched_faction, death_expire_time, drunk, ammo_id \
         FROM vanilla.character WHERE guid = $1 AND account_id = $2",
        guid_low,
        account_id,
    )
    .fetch_optional(pool)
    .await?
    else {
        return Ok(None);
    };

    let race = byte(row.race, "race")?;
    let class = byte(row.class, "class")?;
    let level = byte(row.level, "level")?;

    let vitals = sqlx::query!(
        "SELECT basehp, basemana FROM vanilla.player_classlevelstats WHERE class = $1 AND level = $2",
        row.class,
        row.level,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(LoadError::MissingStats {
        table: "player_classlevelstats",
        race,
        class,
        level,
    })?;

    let attrs = sqlx::query!(
        "SELECT str, agi, sta, inte, spi FROM vanilla.player_levelstats \
         WHERE race = $1 AND class = $2 AND level = $3",
        row.race,
        row.class,
        row.level,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(LoadError::MissingStats {
        table: "player_levelstats",
        race,
        class,
        level,
    })?;

    let attrs_stamina = count16(attrs.sta, "sta")?;
    let attrs_intellect = count16(attrs.inte, "inte")?;
    // Max vitals = class base + the stat bonus (first 20 points are 1:1, the rest 10 hp / 15 mana
    // each). upstream: Unit::GetHealthBonusFromStamina / GetManaBonusFromIntellect. Rage and energy
    // classes use their fixed caps (rage starts empty, energy full).
    let max_health = count(vitals.basehp, "basehp")? + stat_bonus(attrs_stamina, 10);
    let (power, max_power) = match power_kind(class) {
        PowerKind::Mana => {
            let max = count(vitals.basemana, "basemana")? + stat_bonus(attrs_intellect, 15);
            (max, max)
        }
        PowerKind::Rage => (0, 1000),
        PowerKind::Energy => (100, 100),
    };

    let next_level_xp = sqlx::query_scalar!(
        "SELECT xp_for_next_level FROM vanilla.player_xp_for_level WHERE lvl = $1",
        i64::from(row.level),
    )
    .fetch_optional(pool)
    .await?
    .map_or(0, |xp| count_i64(xp, "xp_for_next_level").unwrap_or(0));

    let mut outfit = load_outfit(pool, guid_low, row.race, row.class, loot_store).await?;

    // Conjured items (`ITEM_FLAG_CONJURED`, 0x2) expire after 15 minutes offline even if the
    // previous session ended via disconnect/crash/server restart instead of a clean logout.
    // upstream: classic/src/game/Entities/Player.cpp `Player::_LoadInventory` (`time_diff > 15 * MINUTE`).
    let offline_secs = if row.logout_time > 0 {
        (jiff::Timestamp::now().as_second() - row.logout_time).max(0)
    } else {
        0
    };
    if offline_secs >= 15 * 60 {
        const ITEM_FLAG_CONJURED: u32 = 0x0000_0002;
        let mut expired_guids = Vec::new();
        outfit.items.retain(|item| {
            if item.flags & ITEM_FLAG_CONJURED != 0 {
                expired_guids.push(item.guid.counter());
                false
            } else {
                true
            }
        });
        for item_guid in expired_guids {
            if let Err(err) = super::super::item_db::delete_item(pool, item_guid).await {
                tracing::warn!(
                    item_guid,
                    ?err,
                    "could not delete expired conjured item on login"
                );
            }
        }
    }

    // The `CASE` is upstream's `else quest_time = 0`: a deadline is only read back for a quest that
    // has one, is not already rewarded, and is actually in the log. The column is written on every
    // save — `m_timer / IN_MILLISECONDS + GetGameTime()`, which for an untimed quest is simply the
    // time of the save — so an ungated read shows the entire quest log as long expired.
    //
    // upstream: `Player::_LoadQuestStatus` —
    // `if (pQuest->HasSpecialFlag(QUEST_SPECIAL_FLAG_TIMED) && !GetQuestRewardStatus(quest_id)
    //     && questStatusData.m_status != QUEST_STATUS_NONE)` ... `else quest_time = 0`.
    //
    // The join is inner because upstream drops a row whose quest no longer has a template outright
    // (`Quest const* pQuest = ...; if (pQuest)`), rather than carrying a status for a quest that no
    // longer exists.
    let quest_rows = sqlx::query!(
        "SELECT cq.quest, cq.status, cq.rewarded, cq.mob_count1, cq.mob_count2, cq.mob_count3, \
                cq.mob_count4, cq.explored, \
                CASE WHEN qt.limittime > 0 AND NOT cq.rewarded AND cq.status <> 0 \
                     THEN cq.fail_at END AS fail_at, \
                qt.specialflags \
         FROM vanilla.character_quest cq \
         JOIN vanilla.quest_template qt ON qt.entry = cq.quest \
         WHERE cq.character_guid = $1",
        guid_low,
    )
    .fetch_all(pool)
    .await?;
    let stored_auras = load_stored_auras(pool, guid_low).await?;
    let stored_cooldowns = load_cooldowns(pool, guid_low).await?;
    // The mails posted to this character while they were offline still owe them the items their
    // `MailTemplate.dbc` letters promise, but that generation does NOT happen here: rolling
    // `mail_loot_template` means judging each row's `condition_id` against the receiver, which needs
    // the player placed on a map. Upstream is the same shape — `_LoadMails` runs after `SetMap`, and
    // hands `prepareTemplateItems` a player who has a world — so this port mints them from the map
    // the character enters (`mail_ops::generate_pending_template_mail`, driven by the fresh-login
    // arm of `MapCommand::Enter`), still long before they can walk to a mailbox.
    //
    // upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` — `SetMap` (:14289) then
    // `_LoadMails` (:14451)
    //
    // Where this character stood when they were ported into a battleground, so the exit portal
    // still returns them there after a relog. upstream: `Player::_LoadBGData` (Player.cpp:14111).
    let bg_entry_point = super::fields::load_bg_entry_point(pool, guid).await?;

    let mut quest_log = Vec::new();
    let mut completed_quests = std::collections::HashSet::new();
    let mut rewarded_repeatable_quests = std::collections::HashSet::new();
    for row in quest_rows {
        let quest = row.quest.unsigned_abs();
        let status = byte(row.status, "quest status")?;
        // A rewarded repeatable keeps its `m_rewarded` bit (a successor's prevquestid reads it)
        // but is not "rewarded" for retake purposes: `GetQuestRewardStatus` answers false for it.
        // upstream: classic/src/game/Entities/Player.cpp [Player::GetQuestRewardStatus]
        if row.rewarded && row.specialflags & 0x1 != 0 {
            rewarded_repeatable_quests.insert(quest);
        } else if row.rewarded {
            completed_quests.insert(quest);
        }
        // Which rows are actually *in the log*, as opposed to merely remembered. A status row is
        // written for far more quests than the player is carrying — an abandoned quest keeps its
        // row at `QUEST_STATUS_NONE`, and a turned-in one keeps its counters — so loading every
        // non-rewarded row fills the twenty log slots with quests the player is not on, and crowds
        // out the ones they are.
        //
        // A rewarded quest is normally out, but a repeatable one goes back in: it can be turned in
        // and taken again, so being rewarded once does not end it.
        //
        // upstream: `Player::_LoadQuestStatus` — `if (slot < MAX_QUEST_LOG_SIZE &&
        //   ((m_status == QUEST_STATUS_INCOMPLETE || m_status == QUEST_STATUS_COMPLETE ||
        //     m_status == QUEST_STATUS_FAILED) && (!m_rewarded || pQuest->IsRepeatable())))`.
        let carried = matches!(
            status,
            crate::quests::status::INCOMPLETE
                | crate::quests::status::COMPLETE
                | crate::quests::status::FAILED
        ) && (!row.rewarded || row.specialflags & 0x1 != 0);
        if carried && quest_log.len() < crate::quests::MAX_QUEST_LOG_SIZE {
            quest_log.push(QuestSlot {
                quest,
                status,
                counts: [
                    byte(row.mob_count1, "mob_count")?,
                    byte(row.mob_count2, "mob_count")?,
                    byte(row.mob_count3, "mob_count")?,
                    byte(row.mob_count4, "mob_count")?,
                ],
                explored: row.explored,
                fail_at: row.fail_at.unwrap_or(0),
            });
        }
    }

    // upstream: Player::_LoadHomeBind — until innkeeper binding exists, home is the start point.
    let home = sqlx::query!(
        r#"SELECT map, zone, position_x::real AS "position_x!", position_y::real AS "position_y!",
                  position_z::real AS "position_z!", orientation::real AS "orientation!"
           FROM vanilla.playercreateinfo WHERE race = $1 AND class = $2"#,
        row.race,
        row.class,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(LoadError::MissingStats {
        table: "playercreateinfo",
        race,
        class,
        level,
    })?;

    // Offline rest accrues at the full rate in a rest place, quartered elsewhere.
    // upstream: Player::LoadFromDB → ComputeRest(time_diff, offline, inRestPlace).
    let rest_bonus = {
        #[expect(clippy::cast_precision_loss, reason = "XP totals are far inside f32")]
        let per_second = next_level_xp as f32 / 1_152_000.0;
        // upstream: `Rate.Rest.Offline.InTavernOrCity` in a rest place, `Rate.Rest.Offline.InWilderness`
        // elsewhere (the base formula already quarters the wilderness rate).
        let offline = if row.logout_time > 0 {
            #[expect(clippy::cast_precision_loss, reason = "seconds since logout")]
            let secs = (jiff::Timestamp::now().as_second() - row.logout_time).max(0) as f32;
            if row.rest_source > 0 {
                secs * per_second * rest.offline_in_tavern_or_city
            } else {
                secs * per_second / 4.0 * rest.offline_in_wilderness
            }
        } else {
            0.0
        };
        (row.rest_bonus + offline).min(per_second * 1_152_000.0 * 1.5 / 2.0)
    };

    // Drunkenness sobers while logged out: a linear decay to nothing over 15 minutes offline.
    // upstream: Player::LoadFromDB — `soberFactor = 1 - time_diff / (15*MINUTE)` (clamped to 0).
    let drunk = {
        let stored = u16::try_from(row.drunk).unwrap_or(0);
        let secs = (jiff::Timestamp::now().as_second() - row.logout_time).max(0);
        if row.logout_time == 0 || secs >= 15 * 60 {
            if row.logout_time == 0 { stored } else { 0 }
        } else {
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "drunk is a u16; the factor is in [0,1] so the product stays in range"
            )]
            let sobered = ((1.0 - secs as f32 / (15.0 * 60.0)) * f32::from(stored)) as u16;
            sobered
        }
    };

    let (reputation_standings, reputation_flags) = load_reputations(pool, guid_low).await?;
    // The today / yesterday / last-week honor fields come from the dated contribution log. Day 0 of the unix
    // epoch is a Thursday, so `day % 7 == 0` is the maintenance-week boundary.
    let honor_history = {
        let today_day = crate::honor::honor_day_today();
        let week_begin = today_day - today_day.rem_euclid(7);
        load_honor_history(pool, guid, today_day, week_begin)
            .await
            .unwrap_or_default()
    };
    // Today's kills per victim, so the repeat-kill honor falloff survives a relog / restart.
    let honor_victim_kills = load_today_victim_kills(pool, guid, honor_history.today_day)
        .await
        .unwrap_or_default();
    Ok(Some(Player {
        instance_save_pending: false,
        guid: ObjectGuid::from_high_counter(HighGuid::Player, guid),
        is_bot: false,
        owned_character: false,
        bot_ai: crate::bot_host::BotAiSlot::default(),
        name: row.name,
        race,
        class,
        gender: byte(row.gender, "gender")?,
        appearance: Appearance {
            skin: byte(row.skin, "skin")?,
            face: byte(row.face, "face")?,
            hair_style: byte(row.hair_style, "hair_style")?,
            hair_color: byte(row.hair_color, "hair_color")?,
            facial_hair: byte(row.facial_hair, "facial_hair")?,
        },
        level,
        position: Position {
            map: count(row.map, "map")?,
            zone: count(row.zone, "zone")?,
            x: row.position_x,
            y: row.position_y,
            z: row.position_z,
            orientation: row.orientation,
        },
        // Stored vitals survive a relog (NULL = pre-migration row, treated as full); a
        // dead character stays dead. upstream: LoadFromDB's health/power columns.
        //
        // Deliberately NOT clamped to the maxima here: at load time they are the naked
        // race/class/level value, with no equipment, enchants or auras folded in yet — clamping
        // against it would silently discard the gear-backed portion of a full-health logout, and
        // the later stat recompute only ever clamps DOWN, so the player would relog at a fraction
        // of their real maximum. `clamp_vitals_to_max` re-applies the clamp once the real maximum
        // exists. upstream: `Player::LoadFromDB` runs `_LoadInventory` / `_LoadAuras` /
        // `UpdateAllStats()` BEFORE `SetHealth(savedhealth > GetMaxHealth() ? GetMaxHealth() : …)`.
        health: saved_pool(row.health, max_health),
        max_health,
        base_health: count(vitals.basehp, "basehp")?,
        // The same holds for power: a caster's intellect gear is most of its mana, and cutting the
        // saved pool to the naked maximum here lost it on every relog.
        power: saved_pool(row.power, power),
        max_power,
        // A relog lands the player out of any form (shapeshift auras are not persisted), so the
        // class power is active. upstream: shapeshift holders re-apply on aura load, not as state.
        off_power: [0, 0],
        base_mana: count(vitals.basemana, "basemana")?,
        stats: Stats {
            strength: count16(attrs.str, "str")?,
            agility: count16(attrs.agi, "agi")?,
            stamina: count16(attrs.sta, "sta")?,
            intellect: count16(attrs.inte, "inte")?,
            spirit: count16(attrs.spi, "spi")?,
        },
        // Flags are bitmasks: reinterpret the stored i32 bits as u32 (a high bit is not negative)
        // and strip session-scoped bits (AFK/DND/group-leader/ephemeral PvP) so a dirty row from a
        // crash or migration never lands a player AFK on login.
        player_flags: persistent_player_flags(u32::from_ne_bytes(row.player_flags.to_ne_bytes()))
            | if row.rest_source > 0 {
                PLAYER_FLAGS_RESTING
            } else {
                0
            },
        unit_flags: UNIT_FLAG_PLAYER_CONTROLLED,
        pvp: PvpInfo::default(),
        at_login_flags: u32::from_ne_bytes(row.at_login_flags.to_ne_bytes()),
        xp: count(row.xp, "xp")?,
        next_level_xp,
        money: count_i64(row.money, "money")?,
        reset_talents_cost: count(row.reset_talents_cost, "reset_talents_cost")?,
        reset_talents_time: row.reset_talents_time,
        // Session state, exactly as upstream's `PLAYER_EXTRA_PVP_DEATH` is: a relog
        // starts PvE. upstream: `m_ExtraFlags` is not saved.
        pvp_death: false,
        cinematic_shown: row.cinematic != 0,
        // Guild membership is resolved from the world registry at login, not the character row.
        guild_id: 0,
        guild_rank: 0,
        account_id: u32::try_from(account_id).unwrap_or(0),
        ignores: Vec::new(),
        // An innkeeper bind overrides the race/class start point.
        home: match (
            row.home_map,
            row.home_zone,
            row.home_x,
            row.home_y,
            row.home_z,
        ) {
            (Some(map), Some(zone), Some(x), Some(y), Some(z)) => Position {
                map: count(map, "home map")?,
                zone: count(zone, "home zone")?,
                x,
                y,
                z,
                orientation: 0.0,
            },
            _ => Position {
                map: count(home.map, "home map")?,
                zone: count(home.zone, "home zone")?,
                x: home.position_x,
                y: home.position_y,
                z: home.position_z,
                orientation: home.orientation,
            },
        },
        stand_state: 0,
        sheath_state: 0,
        shapeshift_form: 0,
        vis_flags: 0,
        rest_bonus,
        rest_source: u8::try_from(row.rest_source).unwrap_or(0),
        rest_trigger: row.rest_trigger.unsigned_abs(),
        // Not persisted: upstream's `m_areaUpdateId` is a runtime field that starts at 0, so the
        // first one-second area check after login always fires and re-derives it from the terrain.
        // upstream: classic/src/game/Entities/Player.cpp `Player::Player`'s `m_areaUpdateId = 0`
        // (:509)
        area_update_id: 0,
        rest_state: if rest_bonus > 10.0 {
            REST_STATE_RESTED
        } else {
            REST_STATE_NORMAL
        },
        bank_bag_slots: u8::try_from(row.bank_bag_slots).unwrap_or(0),
        action_bar: u8::try_from(row.action_bar).unwrap_or(0),
        honor: crate::honor::HonorState {
            stored_rp: row.stored_honor,
            this_week_cp: row.this_week_cp,
            this_week_kills: u32::try_from(row.this_week_kills).unwrap_or(0),
            lifetime_hk: u32::try_from(row.lifetime_honorable_kills).unwrap_or(0),
            lifetime_dk: u32::try_from(row.lifetime_dishonorable_kills).unwrap_or(0),
            today_hk: honor_history.today_hk,
            today_dk: honor_history.today_dk,
            today_cp: honor_history.today_cp,
            today_day: honor_history.today_day,
            yesterday_cp: honor_history.yesterday_cp,
            yesterday_kills: honor_history.yesterday_kills,
            last_week_cp: honor_history.last_week_cp,
            last_week_kills: honor_history.last_week_kills,
            highest_rank: u8::try_from(row.highest_honor_rank).unwrap_or(0),
            last_week_standing: u32::try_from(row.last_week_standing).unwrap_or(0),
        },
        honor_victim_kills,
        reputations: reputation_standings,
        reputation_flags,
        forced_reactions: HashMap::new(),
        gm_level: 0,
        client_build: 0,
        locale: crate::locales::Locale::EnUs,
        dbc_locale: crate::locales::Locale::EnUs,
        gm_speed: 1.0,
        gm_speeds: crate::entities::GmSpeeds::default(),
        gm_chat: false,
        go_next_cursor: None,
        // The deck the character logged out on; the world registry re-places the rider at
        // the route's CURRENT position before routing the login (the boat sailed on).
        // upstream: Player::LoadFromDB's transguid arm.
        aboard: (row.aboard_transport != 0).then_some((
            row.aboard_transport.unsigned_abs(),
            row.aboard_x,
            row.aboard_y,
            row.aboard_z,
            row.aboard_orientation,
        )),
        // An elevator rider is told apart from a deck rider by the login path, which knows the
        // transport routes; the map then resolves the elevator spawn.
        elevator: None,
        // The instance the character logged out in (0 = continent → None). The login path
        // resolves it against live copies and relocates to the entrance if the copy is gone.
        // upstream: Player::LoadFromDB reading `instance` → GetBoundInstanceSaveForSelfOrGroup.
        instance_id: (row.instance != 0).then(|| u32::try_from(row.instance).unwrap_or(0)),
        logout_time: row.logout_time,
        // The pre-queue position a battleground port recorded, read back from
        // `character_battleground_data` (migration 0079). `None` for a character that is not — and
        // was not — in a battleground. upstream: `Player::_LoadBGData` filling `m_bgData.joinPos`.
        bg_entry_point,
        bg_queue_slot: 0,
        bg_client_instance_id: 0,
        bg_formed_at: None,
        entered_instances: HashMap::new(),
        // Seeded by the world registry from `character_instance` / `group_instance` as the login
        // resolves this character's copy; nothing in the character row carries a binding.
        bound_soft_instances: HashMap::new(),
        transfer_origin: None,
        arrival_refused: false,
        // A fresh login is always eligible where it lands: the entrance gate and the relog
        // relocation have already refused or moved anyone who is not.
        // upstream: `Player::Player` — `m_InstanceValid = true; m_HomebindTimer = 0;`
        instance_valid: true,
        homebind_timer_ms: 0,
        corpse: row.corpse_map.map(|map| {
            (
                map.unsigned_abs(),
                row.corpse_x.unwrap_or_default(),
                row.corpse_y.unwrap_or_default(),
                row.corpse_z.unwrap_or_default(),
            )
        }),
        taximask: {
            let mut words = Box::new([0_u32; 8]);
            for (word, chunk) in words.iter_mut().zip(row.taximask.as_chunks::<4>().0) {
                *word = u32::from_le_bytes(*chunk);
            }
            words
        },
        // Kept as the raw `resumenode#pathid…` cell and parsed by `taxi::load_flight` at the point
        // of use. upstream: `Player::LoadFromDB` handing the string to `Tracker::Load`.
        taxi_path: row.taxi_path.clone().into_boxed_str(),
        login_unix: 0,
        carried_buyback: crate::entities::CarriedBuyback::default(),
        total_played: row.total_played.unsigned_abs(),
        level_played: row.level_played.unsigned_abs(),
        last_played_update: 0,
        watched_faction: row.watched_faction,
        // upstream: LoadFromDB's `SetUInt32Value(PLAYER_AMMO_ID, fields[53].GetUInt32())`.
        ammo_id: row.ammo_id.unsigned_abs(),
        death_expire_time: row.death_expire_time,
        drunk,
        explored_zones: {
            let mut words = Box::new([0_u32; 64]);
            for (word, chunk) in words.iter_mut().zip(row.explored_zones.as_chunks::<4>().0) {
                *word = u32::from_le_bytes(*chunk);
            }
            words
        },
        quest_log,
        stored_auras,
        stored_cooldowns,
        completed_quests,
        rewarded_repeatable_quests,
        spells: outfit.spells,
        disabled_spells: outfit.disabled_spells,
        // Reconstructed from the loaded spellbook once the player reaches the map thread (which holds
        // the `Dbc` rank-weight index) — see the `WorldCommand::Login` handler.
        used_talent_count: 0,
        actions: outfit.actions,
        skills: outfit.skills,
        items: outfit.items,
        restored_item_loot: outfit.restored_item_loot,
        environment: crate::environment::PlayerEnvironment::default(),
        charm_faction: None,
    }))
}

/// A character's loaded starting outfit (spellbook, action bar, skills, items).
struct Outfit {
    spells: Vec<u32>,
    disabled_spells: Vec<u32>,
    actions: Vec<ActionButton>,
    skills: Vec<SkillRank>,
    items: Vec<OwnedItem>,
    restored_item_loot: Vec<crate::loot::PersistedItemLoot>,
}

/// Loads a character's full outfit in one place.
async fn load_outfit(
    pool: &PgPool,
    guid: i32,
    race: i16,
    class: i16,
    loot_store: &crate::loot::LootStore,
) -> Result<Outfit, LoadError> {
    let (spells, disabled_spells) = load_spells(pool, guid, race, class).await?;
    let items = load_items(pool, guid, loot_store).await?;
    let restored_item_loot = load_open_container_loot(pool, &items).await?;
    Ok(Outfit {
        spells,
        disabled_spells,
        actions: load_actions(pool, guid).await?,
        skills: load_skills(pool, guid).await?,
        items,
        restored_item_loot,
    })
}

/// Reads back the loot windows of any container items the character left opened but not emptied.
///
/// Upstream keys its login query on `item_loot.owner_guid`; the port keys on the carried items'
/// guids instead, which is the same set (a window's rows cascade away with the container) and keeps
/// a stale row for an item the character no longer holds from resurrecting a window.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `PLAYER_LOGIN_QUERY_LOADITEMLOOT` →
/// `Item::LoadLootFromDB`.
async fn load_open_container_loot(
    pool: &PgPool,
    items: &[OwnedItem],
) -> Result<Vec<crate::loot::PersistedItemLoot>, LoadError> {
    let item_guids: Vec<u32> = items.iter().map(|item| item.guid.counter()).collect();
    let windows = super::super::item_db::load_item_loot(pool, &item_guids).await?;
    let mut restored = Vec::with_capacity(windows.len());
    for item in items {
        let Some(rows) = windows.get(&item.guid.counter()) else {
            continue;
        };
        // The `item_id = 0` row is the coin; everything else is a drop.
        // upstream: `Item::LoadLootFromDB`'s "money value special case".
        let gold = rows
            .iter()
            .find(|row| row.item_id == 0)
            .map_or(0, |row| row.amount);
        let drops: Vec<(u32, u32, u32)> = rows
            .iter()
            .filter(|row| row.item_id != 0)
            .map(|row| {
                (
                    row.item_id,
                    row.amount,
                    u32::try_from(row.random_property).unwrap_or(0),
                )
            })
            .collect();
        if gold == 0 && drops.is_empty() {
            continue;
        }
        restored.push(crate::loot::PersistedItemLoot {
            item_guid: item.guid,
            gold,
            drops,
        });
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::saved_pool;

    /// A mage who logged out at 4000 of a 4000 geared pool, whose naked maximum is 1500, loads
    /// with the 4000 the save holds: the cut to a real maximum happens only once the gear is on.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (`UpdateAllStats()`
    /// before `SetPower(…, savedpower > GetMaxPower ? GetMaxPower : savedpower)`)
    #[test]
    fn a_saved_pool_above_the_naked_maximum_survives_the_load() {
        assert_eq!(saved_pool(Some(4000), 1500), 4000);
        assert_eq!(saved_pool(None, 1500), 1500, "a pre-column row starts full");
    }
}
