//! Stage 6: `characters` -> `vanilla.character`, plus every per-character table.
//!
//! This is where the schema remodel bites hardest. Beyond renames:
//!
//! - `playerBytes` / `playerBytes2` are packed appearance fields upstream and separate columns here.
//! - `power1..power5` collapses to one `power`; only the class's active pool survives.
//! - `taximask` and `exploredZones` are space-separated decimal text upstream and little-endian
//!   `bytea` here.
//! - `character_homebind` is a table upstream and five nullable columns here.
//! - `stable_slots` moved to `vanilla.character_stable`.
//! - `character_tutorial` is per-character upstream and per-**account** here.
//! - `watchedFaction` is `0xFFFFFFFF` for "none" upstream and `-1` here — a straight copy would
//!   overflow the target's signed column, or worse, land as a real faction id.
//!
//! upstream: classic/src/game/Entities/Player.cpp (`Player::LoadFromDB`, `Player::SaveToDB`)

use std::collections::HashSet;

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use super::Allocators;
use super::idmap::{IdMap, Kind};
use super::preflight::Plan;
use super::report::{Report, Topic};
use super::row::{Row, packed_le_bytes};
use super::scope::{Scope, in_list};

/// The columns read from `characters`, in the order the accessors below expect.
const CHARACTER_COLUMNS: &str = "guid, account, name, race, class, gender, level, xp, money, \
     playerBytes, playerBytes2, playerFlags, position_x, position_y, position_z, map, orientation, \
     taximask, cinematic, totaltime, leveltime, logout_time, rest_bonus, resettalents_cost, \
     resettalents_time, trans_x, trans_y, trans_z, trans_o, transguid, stable_slots, at_login, \
     zone, death_expire_time, taxi_path, honor_highest_rank, honor_standing, stored_honor_rating, \
     stored_dishonorable_kills, stored_honorable_kills, watchedFaction, drunk, health, power1, \
     power2, power3, power4, power5, exploredZones, ammoId, actionBars, deleteInfos_Account, \
     COALESCE(deleteInfos_Name, ''), deleteDate";

/// How many fields [`CHARACTER_COLUMNS`] selects.
const CHARACTER_FIELDS: usize = 54;

/// Extracts byte `index` of a packed `uint32` field, as `GetByteValue` does upstream.
fn byte_of(packed: i64, index: u32) -> i16 {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let packed = packed as u32;
    i16::from(((packed >> (index * 8)) & 0xFF) as u8)
}

/// Picks the one power pool the target keeps, by class.
///
/// The target has a single `power` column; upstream persists all five (mana, rage, focus, energy,
/// happiness). Vanilla hunters use **mana**, and druids are mana at base regardless of form, so
/// only warriors and rogues read from a different slot.
///
/// upstream: classic/src/game/Entities/Unit.h `Powers` (`POWER_MANA` = 0 .. `POWER_HAPPINESS` = 4)
fn active_power(class: i64, powers: [i64; 5]) -> i64 {
    let index = match class {
        1 => 1, // Warrior -> rage
        4 => 3, // Rogue   -> energy
        _ => 0, // everyone else, hunters and druids included -> mana
    };
    powers.get(index).copied().unwrap_or(0)
}

/// Converts upstream's unsigned "watched faction" to the target's signed column.
///
/// Upstream writes `0xFFFFFFFF` for "no faction watched"; the target column is a signed `integer`
/// defaulting to `-1`. Copying the raw value would either overflow or, if it fit, name a faction.
fn watched_faction(raw: i64) -> i32 {
    i32::try_from(raw).unwrap_or(-1)
}

/// Strips session-scoped `PLAYER_FLAGS` bits (`GROUP_LEADER`, `AFK`, `DND`, `FFA_PVP`,
/// `CONTESTED_PVP`) from a migrated `characters.playerFlags` word so a dirty source row never
/// lands a character AFK or stale-flagged on login.
fn migrated_player_flags(raw: i64) -> i32 {
    const TRANSIENT_MASK: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004 | 0x0000_0080 | 0x0000_0100;
    let bits = u32::try_from(raw).unwrap_or(0) & !TRANSIENT_MASK;
    i32::from_ne_bytes(bits.to_ne_bytes())
}

/// Migrates every in-scope character and its dependent rows.
///
/// # Errors
/// Returns an error if a source read, a transform, or an insert fails.
pub async fn migrate(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    plan: &Plan,
    map: &mut IdMap,
    ids: &mut Allocators,
    report: &mut Report,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());
    let homebinds = read_homebinds(source, &guids)?;

    let lines = source.query_lines(&format!(
        "SELECT {CHARACTER_COLUMNS} FROM characters WHERE guid IN ({guids}) ORDER BY guid"
    ))?;
    let mut bot_characters: Vec<i32> = Vec::new();
    for row in Row::parse_all(&lines, CHARACTER_FIELDS)? {
        let old_guid = row.int(0)?;
        let source_account = row.int(1)?;
        let account = map.require(Kind::Account, source_account)?;
        let home = homebinds
            .iter()
            .find(|(guid, _)| *guid == old_guid)
            .map(|(_, h)| h);
        let new_guid = insert_character(tx, &row, account, home, report).await?;
        map.insert(Kind::Character, old_guid, new_guid)?;
        if scope
            .accounts
            .iter()
            .any(|a| a.id == source_account && a.is_bot)
        {
            bot_characters.push(new_guid);
        }

        let stable_slots = row.int(30)?;
        if stable_slots > 0 {
            sqlx::query(
                "INSERT INTO vanilla.character_stable (owner_guid, slots) VALUES ($1, $2) \
                 ON CONFLICT (owner_guid) DO UPDATE SET slots = EXCLUDED.slots",
            )
            .bind(i64::from(new_guid))
            .bind(i16::try_from(stable_slots).unwrap_or(0))
            .execute(&mut **tx)
            .await
            .context("inserting character_stable")?;
        }
    }

    mark_bots_randomized(tx, &bot_characters).await?;
    dependents(source, tx, scope, plan, map, ids, report).await?;
    tracing::info!(characters = scope.characters.len(), "migrated characters");
    Ok(())
}

/// One character's homebind, which the target folds into the character row.
struct Homebind {
    map: i64,
    zone: i64,
    x: f32,
    y: f32,
    z: f32,
}

fn read_homebinds(source: &MariaDb, guids: &str) -> Result<Vec<(i64, Homebind)>> {
    let lines = source.query_lines(&format!(
        "SELECT guid, map, zone, position_x, position_y, position_z \
         FROM character_homebind WHERE guid IN ({guids})"
    ))?;
    Row::parse_all(&lines, 6)?
        .iter()
        .map(|row| {
            Ok((
                row.int(0)?,
                Homebind {
                    map: row.int(1)?,
                    zone: row.int(2)?,
                    x: row.float(3)?,
                    y: row.float(4)?,
                    z: row.float(5)?,
                },
            ))
        })
        .collect()
}

/// Silvermoon (our fork): records every migrated bot character as already randomized.
///
/// The random-bot manager runs one "first randomize" for any bot with no `randomize` event, and
/// that re-rolls its level and gear (a sandbox boot took Kaaha from 1 to 60). A migrated bot is an
/// established character that keeps its level, gear and money, so it gets the same never-expiring
/// row (`value = 1`, `valid_in = 0`) the manager writes after its own first pass.
async fn mark_bots_randomized(tx: &mut Transaction<'_, Postgres>, bots: &[i32]) -> Result<()> {
    if bots.is_empty() {
        return Ok(());
    }
    let guids: Vec<i64> = bots.iter().map(|&g| i64::from(g)).collect();
    sqlx::query(
        "INSERT INTO vanilla.ai_playerbot_random_bots \
             (owner, bot, event, value, last_change_time, valid_in) \
         SELECT 0, guid, 'randomize', 1, EXTRACT(EPOCH FROM now())::bigint, 0 FROM UNNEST($1::bigint[]) AS t(guid) \
         ON CONFLICT (owner, bot, event) DO UPDATE SET \
             value = 1, last_change_time = EXCLUDED.last_change_time, valid_in = 0",
    )
    .bind(&guids)
    .execute(&mut **tx)
    .await
    .context("marking migrated bots as already randomized")?;
    tracing::info!(bots = bots.len(), "marked migrated bots as randomized");
    Ok(())
}

#[expect(clippy::too_many_lines)] // one wide INSERT; splitting it would only hide the mapping
async fn insert_character(
    tx: &mut Transaction<'_, Postgres>,
    row: &Row,
    account: i32,
    home: Option<&Homebind>,
    report: &mut Report,
) -> Result<i32> {
    let name = row.str(2)?.to_owned();
    let class = row.int(4)?;
    let bytes = row.int(9)?;
    let bytes2 = row.int(10)?;
    let powers = [
        row.int(43)?,
        row.int(44)?,
        row.int(45)?,
        row.int(46)?,
        row.int(47)?,
    ];

    let small = |value: i64| i16::try_from(value).unwrap_or(0);
    let narrow = |value: i64| i32::try_from(value).unwrap_or(0);

    let guid: i32 = sqlx::query_scalar(
        "INSERT INTO vanilla.character \
             (account_id, name, race, class, gender, skin, face, hair_style, hair_color, \
              facial_hair, level, map, zone, position_x, position_y, position_z, orientation, \
              player_flags, at_login_flags, xp, money, explored_zones, rest_bonus, logout_time, \
              home_map, home_zone, home_x, home_y, home_z, bank_bag_slots, aboard_transport, \
              aboard_x, aboard_y, aboard_z, aboard_orientation, health, power, taximask, \
              taxi_path, reset_talents_cost, reset_talents_time, cinematic, stored_honor, \
              lifetime_honorable_kills, lifetime_dishonorable_kills, total_played, level_played, \
              watched_faction, death_expire_time, drunk, highest_honor_rank, action_bar, \
              last_week_standing, ammo_id, delete_date, delete_infos_name, delete_infos_account) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                 $18, $19, $20, $21, $22, $23, $24, $25, $26, $27, $28, $29, $30, $31, $32, \
                 $33, $34, $35, $36, $37, $38, $39, $40, $41, $42, $43, $44, $45, $46, $47, \
                 $48, $49, $50, $51, $52, $53, $54, $55, $56, $57) \
         RETURNING guid",
    )
    .bind(account)
    .bind(&name)
    .bind(small(row.int(3)?))
    .bind(small(class))
    .bind(small(row.int(5)?))
    .bind(byte_of(bytes, 0))
    .bind(byte_of(bytes, 1))
    .bind(byte_of(bytes, 2))
    .bind(byte_of(bytes, 3))
    .bind(byte_of(bytes2, 0))
    .bind(small(row.int(6)?))
    .bind(narrow(row.int(15)?))
    .bind(narrow(row.int(32)?))
    .bind(row.float(12)?)
    .bind(row.float(13)?)
    .bind(row.float(14)?)
    .bind(row.float(16)?)
    .bind(migrated_player_flags(row.int(11)?))
    .bind(narrow(row.int(31)?))
    .bind(narrow(row.int(7)?))
    .bind(row.int(8)?)
    .bind(packed_le_bytes(row.str(48)?, 64, "exploredZones")?)
    .bind(row.float(22)?)
    .bind(row.int(21)?)
    .bind(home.map(|h| narrow(h.map)))
    .bind(home.map(|h| narrow(h.zone)))
    .bind(home.map(|h| h.x))
    .bind(home.map(|h| h.y))
    .bind(home.map(|h| h.z))
    .bind(byte_of(bytes2, 2))
    .bind(narrow(row.int(29)?))
    .bind(row.float(25)?)
    .bind(row.float(26)?)
    .bind(row.float(27)?)
    .bind(row.float(28)?)
    .bind(narrow(row.int(42)?))
    .bind(narrow(active_power(class, powers)))
    .bind(packed_le_bytes(row.str(17)?, 8, "taximask")?)
    .bind(row.str(34)?)
    .bind(narrow(row.int(23)?))
    .bind(row.int(24)?)
    .bind(small(row.int(18)?))
    .bind(row.float(37)?)
    .bind(narrow(row.int(39)?))
    .bind(narrow(row.int(38)?))
    .bind(narrow(row.int(19)?))
    .bind(narrow(row.int(20)?))
    .bind(watched_faction(row.int(40)?))
    .bind(row.int(33)?)
    .bind(narrow(row.int(41)?))
    .bind(small(row.int(35)?))
    .bind(small(row.int(50)?))
    .bind(narrow(row.int(36)?))
    .bind(narrow(row.int(49)?))
    .bind(row.opt_int(53)?.filter(|date| *date > 0))
    .bind(row.opt_str(52)?.filter(|name| !name.is_empty()))
    .bind(row.opt_int(51)?.map(narrow))
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("inserting character {name:?}"))?;

    // `honor_standing` and `last_week_standing` are not the same quantity. Carry the number rather
    // than invent a conversion, and say so once per character so the difference is on the record.
    if row.int(36)? != 0 {
        report.note(
            Topic::Notes,
            format!(
                "{name}: honor_standing {} carried into last_week_standing — upstream stores the \
                 CURRENT standing, this schema stores last week's position",
                row.int(36)?
            ),
        );
    }
    Ok(guid)
}

/// Everything hanging off a character, in one pass per table.
async fn dependents(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    plan: &Plan,
    map: &mut IdMap,
    ids: &mut Allocators,
    report: &mut Report,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());
    let accounts = in_list(&scope.account_ids());

    pets(source, tx, &guids, map, ids, report).await?;
    spells(source, tx, &guids, plan, map, report).await?;
    skills(source, tx, &guids, map).await?;
    actions(source, tx, &guids, map).await?;
    quests(source, tx, &guids, plan, map, report).await?;
    reputations(source, tx, &guids, map).await?;
    auras(source, tx, &guids, map, report).await?;
    socials(source, tx, &guids, map, report).await?;
    cooldowns(source, tx, &guids, map, report).await?;
    honor_cp(source, tx, &guids, map, report).await?;
    account_data(source, tx, &guids, &accounts, map, report).await?;
    tutorials(source, tx, &accounts, map, report).await?;
    Ok(())
}

/// Hunter pets and warlock minions, with the spells they were trained.
///
/// `pet_aura` has no counterpart here — pet auras are not persisted by this port — so a pet arrives
/// without whatever buffs were on it at logout. `pet_spell.active` is likewise dropped: the target
/// records only that the spell was trained beyond the free `petcreateinfo_spell` set.
///
/// upstream: classic/src/game/Entities/Pet.cpp (`Pet::LoadFromDB`, `Pet::SavePetToDB`)
async fn pets(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &mut IdMap,
    ids: &mut Allocators,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT id, entry, owner, modelid, CreatedBySpell, PetType, level, exp, Reactstate, \
                loyaltypoints, loyalty, xpForNextLoyalty, trainpoint, name, renamed, slot, \
                curhealth, curmana, curhappiness, savetime, resettalents_cost, resettalents_time, \
                COALESCE(abdata, ''), COALESCE(teachspelldata, '') \
         FROM character_pet WHERE owner IN ({guids}) ORDER BY id"
    ))?;
    let mut migrated = 0_usize;
    for row in Row::parse_all(&lines, 24)? {
        let old_id = row.int(0)?;
        let pet_number = ids.pet.next()?;
        sqlx::query(
            "INSERT INTO vanilla.character_pet \
                 (pet_number, owner_guid, entry, model_id, created_by_spell, pet_type, level, \
                  experience, react_state, loyalty_points, loyalty_level, xp_for_next_loyalty, \
                  training_points, name, renamed, slot, cur_health, cur_mana, cur_happiness, \
                  save_time, reset_talents_cost, reset_talents_time, action_bar, teach_spells) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                     $18, $19, $20, $21, $22, $23, $24)",
        )
        .bind(pet_number)
        .bind(i64::from(map.require(Kind::Character, row.int(2)?)?))
        .bind(i32::try_from(row.int(1)?).unwrap_or(0))
        .bind(i32::try_from(row.int(3)?).unwrap_or(0))
        .bind(i32::try_from(row.int(4)?).unwrap_or(0))
        .bind(i16::try_from(row.int(5)?).unwrap_or(0))
        .bind(i32::try_from(row.int(6)?).unwrap_or(1))
        .bind(i32::try_from(row.int(7)?).unwrap_or(0))
        .bind(i16::try_from(row.int(8)?).unwrap_or(1))
        .bind(i32::try_from(row.int(9)?).unwrap_or(0))
        .bind(i16::try_from(row.int(10)?).unwrap_or(1))
        .bind(i32::try_from(row.int(11)?).unwrap_or(0))
        .bind(i32::try_from(row.int(12)?).unwrap_or(0))
        .bind(row.str(13)?)
        .bind(row.int(14)? != 0)
        .bind(i16::try_from(row.int(15)?).unwrap_or(0))
        .bind(i32::try_from(row.int(16)?).unwrap_or(0))
        .bind(i32::try_from(row.int(17)?).unwrap_or(0))
        .bind(i32::try_from(row.int(18)?).unwrap_or(0))
        .bind(row.int(19)?)
        .bind(i32::try_from(row.int(20)?).unwrap_or(0))
        .bind(row.int(21)?)
        .bind(row.str(22)?)
        .bind(row.str(23)?)
        .execute(&mut **tx)
        .await
        .context("inserting character_pet")?;
        map.insert(Kind::Pet, old_id, pet_number)?;
        migrated += 1;

        let spells = source.query_lines(&format!(
            "SELECT spell FROM pet_spell WHERE guid = {old_id}"
        ))?;
        for spell in Row::parse_all(&spells, 1)? {
            sqlx::query(
                "INSERT INTO vanilla.pet_spell (pet_number, spell) VALUES ($1, $2) \
                 ON CONFLICT (pet_number, spell) DO NOTHING",
            )
            .bind(pet_number)
            .bind(i32::try_from(spell.int(0)?).unwrap_or(0))
            .execute(&mut **tx)
            .await
            .context("inserting pet_spell")?;
        }
    }
    if migrated > 0 {
        report.note(
            Topic::Unrepresentable,
            format!(
                "pet_aura — {migrated} pet(s) came across without the auras they carried at \
                 logout; this port does not persist pet auras"
            ),
        );
    }
    Ok(())
}

async fn spells(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    plan: &Plan,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, spell, active, disabled FROM character_spell WHERE guid IN ({guids})"
    ))?;
    let mut dropped = 0_usize;
    for row in Row::parse_all(&lines, 4)? {
        let spell = row.int(1)?;
        if plan.dropped_spells.contains(&spell) {
            dropped += 1;
            continue;
        }
        // The target has no `disabled` column. Upstream a disabled spell is known but unusable
        // (a talent the character no longer qualifies for), which is exactly what `active = false`
        // expresses here — so fold the two rather than drop the row and lose the spell entirely.
        let active = row.int(2)? != 0 && row.int(3)? == 0;
        sqlx::query(
            "INSERT INTO vanilla.character_spell (character_guid, spell, active) \
             VALUES ($1, $2, $3) ON CONFLICT (character_guid, spell) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i32::try_from(spell).unwrap_or(0))
        .bind(active)
        .execute(&mut **tx)
        .await
        .context("inserting character_spell")?;
    }
    // CMaNGOS grants `playercreateinfo_spell` (including the universal Opening / Closing lock
    // spells 3365/6247/6477/6478/21651/21652/22810, Attack 6603, Duel 7266, Remove Insignia 22027,
    // and race/class passives) on every login via `Player::learnDefaultSpells()` without always
    // persisting them to `character_spell`. Backfill any missing starter rows so migrated
    // characters can immediately open quest chests and objects like Karnitol's Chest.
    sqlx::query(
        "INSERT INTO vanilla.character_spell (character_guid, spell, active) \
         SELECT c.guid, p.spell, true \
         FROM vanilla.character c \
         JOIN vanilla.playercreateinfo_spell p ON p.race = c.race AND p.class = c.class \
         ON CONFLICT (character_guid, spell) DO NOTHING",
    )
    .execute(&mut **tx)
    .await
    .context("backfilling playercreateinfo_spell into character_spell")?;
    if dropped > 0 {
        report.note(
            Topic::ContentDrift,
            format!("dropped {dropped} character_spell row(s) for spells absent from the target"),
        );
    }
    Ok(())
}

async fn skills(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, skill, value, max FROM character_skills WHERE guid IN ({guids})"
    ))?;
    for row in Row::parse_all(&lines, 4)? {
        sqlx::query(
            "INSERT INTO vanilla.character_skill (character_guid, skill, value, max) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (character_guid, skill) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i16::try_from(row.int(1)?).unwrap_or(0))
        .bind(i16::try_from(row.int(2)?).unwrap_or(0))
        .bind(i16::try_from(row.int(3)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting character_skill")?;
    }
    Ok(())
}

async fn actions(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, button, action, type FROM character_action WHERE guid IN ({guids})"
    ))?;
    for row in Row::parse_all(&lines, 4)? {
        sqlx::query(
            "INSERT INTO vanilla.character_action (character_guid, button, action, type) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (character_guid, button) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i16::try_from(row.int(1)?).unwrap_or(0))
        .bind(i32::try_from(row.int(2)?).unwrap_or(0))
        .bind(i16::try_from(row.int(3)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting character_action")?;
    }
    Ok(())
}

async fn quests(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    plan: &Plan,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, quest, status, rewarded, explored, timer, mobcount1, mobcount2, mobcount3, \
                mobcount4 FROM character_queststatus WHERE guid IN ({guids})"
    ))?;
    // Which quests actually have a deadline. `_SaveQuestStatus` writes `timer` for *every* quest as
    // `m_timer / IN_MILLISECONDS + GetGameTime()`, so an untimed quest — whose `m_timer` is 0 —
    // stores the moment it was last saved, not zero. Upstream gets away with it because
    // `_LoadQuestStatus` only reads the column back for a timed quest and zeroes it otherwise; a
    // migration that trusts the column carries a long-expired deadline onto every quest in the log.
    // upstream: `ObjectMgr::LoadQuests` (`if (qinfo->LimitTime) SetSpecialFlag(QUEST_SPECIAL_FLAG_TIMED)`).
    let timed: HashSet<i64> = sqlx::query_scalar::<_, i32>(
        "SELECT entry FROM vanilla.quest_template WHERE limittime > 0",
    )
    .fetch_all(&mut **tx)
    .await
    .context("reading the timed quests from the target")?
    .into_iter()
    .map(i64::from)
    .collect();

    let mut dropped = 0_usize;
    let mut untimed = 0_usize;
    for row in Row::parse_all(&lines, 10)? {
        let quest = row.int(1)?;
        if plan.dropped_quests.contains(&quest) {
            dropped += 1;
            continue;
        }
        let status = row.int(2)?;
        let rewarded = row.int(3)? != 0;
        // upstream: `_LoadQuestStatus` —
        // `if (pQuest->HasSpecialFlag(QUEST_SPECIAL_FLAG_TIMED) && !GetQuestRewardStatus(quest_id)
        //     && questStatusData.m_status != QUEST_STATUS_NONE)` ... `else quest_time = 0`.
        let carries_deadline = timed.contains(&quest) && !rewarded && status != 0;
        let fail_at = row
            .opt_int(5)?
            .filter(|timer| *timer > 0)
            .filter(|_| carries_deadline);
        if !carries_deadline && row.opt_int(5)?.is_some_and(|timer| timer > 0) {
            untimed += 1;
        }
        sqlx::query(
            "INSERT INTO vanilla.character_quest \
                 (character_guid, quest, status, rewarded, explored, fail_at, \
                  mob_count1, mob_count2, mob_count3, mob_count4) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT (character_guid, quest) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i32::try_from(quest).unwrap_or(0))
        .bind(i16::try_from(status).unwrap_or(0))
        .bind(rewarded)
        .bind(row.int(4)? != 0)
        .bind(fail_at)
        .bind(i16::try_from(row.int(6)?).unwrap_or(0))
        .bind(i16::try_from(row.int(7)?).unwrap_or(0))
        .bind(i16::try_from(row.int(8)?).unwrap_or(0))
        .bind(i16::try_from(row.int(9)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting character_quest")?;
    }
    if dropped > 0 {
        report.note(
            Topic::ContentDrift,
            format!("dropped {dropped} quest-status row(s) for quests absent from the target"),
        );
    }
    if untimed > 0 {
        report.note(
            Topic::Notes,
            format!(
                "Discarded {untimed} `character_queststatus.timer` value(s) that are not deadlines. \
                 Upstream stamps that column on every save, so an untimed quest holds the time it \
                 was last saved; carrying it over would show the whole quest log as expired."
            ),
        );
    }
    // `itemcount1..4` has no target column: this schema counts quest items by looking in the bags,
    // so the cached counter is redundant rather than lost.
    report.note(
        Topic::Unrepresentable,
        "character_queststatus.itemcount1..4 — the target derives quest item counts from the bags",
    );
    Ok(())
}

async fn reputations(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, faction, standing, flags FROM character_reputation WHERE guid IN ({guids})"
    ))?;
    for row in Row::parse_all(&lines, 4)? {
        sqlx::query(
            "INSERT INTO vanilla.character_reputation (character_guid, faction, standing, flags) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (character_guid, faction) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i32::try_from(row.int(1)?).unwrap_or(0))
        .bind(i32::try_from(row.int(2)?).unwrap_or(0))
        .bind(i16::try_from(row.int(3)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting character_reputation")?;
    }
    Ok(())
}

async fn auras(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, caster_guid, item_guid, spell, basepoints0, basepoints1, basepoints2, \
                remaintime, stackcount, remaincharges FROM character_aura WHERE guid IN ({guids})"
    ))?;
    let mut collapsed = 0_usize;
    let mut item_keyed = 0_usize;
    for row in Row::parse_all(&lines, 10)? {
        if row.int(2)? != 0 {
            item_keyed += 1;
        }
        // Upstream keys auras by (guid, caster, item, spell, effIndexMask); the target keys them by
        // (guid, spell, caster). Rows that differ only in the dropped parts collapse into one.
        // `basepoints0..2` are each effect's current `m_amount`: the rolled value, and also the live
        // amount the holder reloads with (`amount1..3`), beside its `stackcount` and
        // `remaincharges` — the state `_LoadAuras` hands to `SetLoadedState`.
        let amount = |column| -> Result<i32> { Ok(i32::try_from(row.int(column)?).unwrap_or(0)) };
        let (amount1, amount2, amount3) = (amount(4)?, amount(5)?, amount(6)?);
        let inserted = sqlx::query(
            "INSERT INTO vanilla.character_aura \
                 (character_guid, spell, caster_guid, rolled1, rolled2, rolled3, remaining_ms, \
                  stacks, charges, amount1, amount2, amount3) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $4, $5, $6) \
             ON CONFLICT (character_guid, spell, caster_guid) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i32::try_from(row.int(3)?).unwrap_or(0))
        .bind(row.int(1)?)
        .bind(amount1)
        .bind(amount2)
        .bind(amount3)
        .bind(i32::try_from(row.int(7)?).unwrap_or(0))
        .bind(i32::try_from(row.int(8)?).unwrap_or(1))
        .bind(i32::try_from(row.int(9)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting character_aura")?;
        if inserted.rows_affected() == 0 {
            collapsed += 1;
        }
    }
    if collapsed > 0 {
        report.note(
            Topic::Notes,
            format!(
                "{collapsed} aura row(s) collapsed: upstream keys auras by \
                 (caster, item, spell, effIndexMask), the target by (spell, caster)"
            ),
        );
    }
    if item_keyed > 0 {
        report.note(
            Topic::Unrepresentable,
            format!(
                "character_aura.item_guid — {item_keyed} aura(s) were keyed to the item that cast \
                 them; the target has no column for it, so they keep the spell but lose the link"
            ),
        );
    }
    report.note(
        Topic::Unrepresentable,
        "character_aura.periodictime0..2, maxduration, effIndexMask — no target columns",
    );
    Ok(())
}

async fn socials(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, friend, flags FROM character_social WHERE guid IN ({guids})"
    ))?;
    let mut dangling = 0_usize;
    for row in Row::parse_all(&lines, 3)? {
        let owner = map.require(Kind::Character, row.int(0)?)?;
        // A friend or ignore entry pointing at a bot has no migrated counterpart. Dropping the
        // entry is the only option — a dangling guid would render as a permanently offline stranger.
        let Some(contact) = map.get(Kind::Character, row.int(1)?) else {
            dangling += 1;
            continue;
        };
        let flags = row.int(2)?;
        // upstream: classic/src/game/Social/SocialMgr.h `SOCIAL_FLAG_FRIEND` = 1, `_IGNORED` = 2.
        // A contact can be both, and the target's PK includes `is_ignore`, so both rows can exist.
        for (bit, is_ignore) in [(1, false), (2, true)] {
            if flags & bit == 0 {
                continue;
            }
            sqlx::query(
                "INSERT INTO vanilla.character_social (char_guid, contact_guid, is_ignore) \
                 VALUES ($1, $2, $3) ON CONFLICT (char_guid, contact_guid, is_ignore) DO NOTHING",
            )
            .bind(i64::from(owner))
            .bind(i64::from(contact))
            .bind(is_ignore)
            .execute(&mut **tx)
            .await
            .context("inserting character_social")?;
        }
    }
    if dangling > 0 {
        report.note(
            Topic::Notes,
            format!(
                "dropped {dangling} friend/ignore entry(ies) pointing at non-migrated characters"
            ),
        );
    }
    Ok(())
}

async fn cooldowns(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, SpellId, SpellExpireTime, Category, CategoryExpireTime, ItemId \
         FROM character_spell_cooldown WHERE guid IN ({guids})"
    ))?;
    let mut item_keyed = 0_usize;
    for row in Row::parse_all(&lines, 6)? {
        if row.int(5)? != 0 {
            item_keyed += 1;
        }
        // The target holds one expiry per (spell, category); the cooldown is over when the later of
        // the two has passed.
        let expire = row.int(2)?.max(row.int(4)?);
        sqlx::query(
            "INSERT INTO vanilla.character_spell_cooldown \
                 (character_guid, spell, category, expire_unix) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (character_guid, spell, category) DO NOTHING",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i32::try_from(row.int(1)?).unwrap_or(0))
        .bind(i32::try_from(row.int(3)?).unwrap_or(0))
        .bind(expire)
        .execute(&mut **tx)
        .await
        .context("inserting character_spell_cooldown")?;
    }
    if item_keyed > 0 {
        report.note(
            Topic::Unrepresentable,
            format!(
                "character_spell_cooldown.ItemId — {item_keyed} cooldown(s) were tied to the item \
                 that triggered them; the target keys cooldowns by spell and category only"
            ),
        );
    }
    Ok(())
}

/// Unix day numbers stay below this until the year 2243, so a larger `date` is not one.
const MAX_PLAUSIBLE_UNIX_DAY: i64 = 100_000;

/// Silvermoon (our fork): how many days to subtract from a source honor `date` to get a unix day.
///
/// Upstream assumes the column already holds unix days, but Silvermoon's rows hold a day count on
/// another base (`8257858`.. where the target expects about `20776`..), so every migrated kill
/// would fall outside any honor week. When the source dates are not plausible unix days, the
/// newest one is anchored to the day of the newest character logout (the realm's last day of
/// play), which keeps each kill's distance from today and so its honor week.
fn honor_day_shift(max_date: i64, max_logout_unix: i64) -> i64 {
    if max_date < MAX_PLAUSIBLE_UNIX_DAY || max_logout_unix <= 0 {
        return 0;
    }
    max_date - max_logout_unix / 86_400
}

async fn honor_cp(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, victim_type, victim, honor, date, type FROM character_honor_cp \
         WHERE guid IN ({guids})"
    ))?;
    let rows = Row::parse_all(&lines, 6)?;
    let max_date = rows
        .iter()
        .map(|row| row.int(4))
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .max()
        .unwrap_or(0);
    let shift = if max_date >= MAX_PLAUSIBLE_UNIX_DAY {
        let logout = source.query_lines("SELECT COALESCE(MAX(logout_time), 0) FROM characters")?;
        let max_logout = logout
            .first()
            .and_then(|line| line.trim().parse::<i64>().ok())
            .unwrap_or(0);
        honor_day_shift(max_date, max_logout)
    } else {
        0
    };
    if shift != 0 {
        report.note(
            Topic::Notes,
            format!(
                "character_honor_cp: source dates are not unix days (newest {max_date}); shifted by \
                 {shift} so the newest lands on the day of the last logout"
            ),
        );
    }
    for row in rows {
        // Upstream's `date` is already days-since-epoch (`GetGameTime() / DAY`), which is exactly
        // what the target calls `cp_day`. `type` is the honor kind; a kill has a victim.
        sqlx::query(
            "INSERT INTO vanilla.character_honor_cp \
                 (character_guid, victim_id, victim_type, honor, cp_day, is_kill, kill_type) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(map.require(Kind::Character, row.int(0)?)?)
        .bind(i32::try_from(row.int(2)?).unwrap_or(0))
        .bind(i16::try_from(row.int(1)?).unwrap_or(0))
        .bind(row.float(3)?)
        .bind(i32::try_from(row.int(4)? - shift).unwrap_or(0))
        .bind(row.int(2)? != 0)
        .bind(i16::try_from(row.int(5)?).unwrap_or(1))
        .execute(&mut **tx)
        .await
        .context("inserting character_honor_cp")?;
    }
    Ok(())
}

/// Client-side UI blobs. The target stores them **decompressed**; upstream stores them zlib-
/// compressed with the uncompressed length in the first four bytes.
async fn account_data(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    accounts: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    for (table, key, target, column) in [
        (
            "character_account_data",
            guids,
            "vanilla.character_account_data",
            "character_guid",
        ),
        (
            "account_data",
            accounts,
            "vanilla.account_data",
            "account_id",
        ),
    ] {
        let lines = source.query_lines(&format!(
            "SELECT {}, type, time, LENGTH(data), HEX(data) FROM {table} WHERE {} IN ({key})",
            if column == "character_guid" {
                "guid"
            } else {
                "account"
            },
            if column == "character_guid" {
                "guid"
            } else {
                "account"
            },
        ))?;
        for row in Row::parse_all(&lines, 5)? {
            let owner = if column == "character_guid" {
                map.require(Kind::Character, row.int(0)?)?
            } else {
                map.require(Kind::Account, row.int(0)?)?
            };
            let raw = decode_hex(row.str(4)?)?;
            let Some((size, data)) = inflate_account_data(&raw) else {
                report.note(
                    Topic::Notes,
                    format!("{table}: skipped an unreadable UI data blob for owner {owner}"),
                );
                continue;
            };
            // `AssertSqlSafe`: `target` and `column` are compile-time constants from this loop.
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO {target} ({column}, data_type, decompressed_size, data, change_time) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT ({column}, data_type) DO NOTHING"
            )))
            .bind(owner)
            .bind(i16::try_from(row.int(1)?).unwrap_or(0))
            .bind(i32::try_from(size).unwrap_or(0))
            .bind(data)
            .bind(row.int(2)?)
            .execute(&mut **tx)
            .await
            .with_context(|| format!("inserting {target}"))?;
        }
    }
    Ok(())
}

/// Decodes `HEX()` output from `MySQL`.
///
/// The blobs are binary, and `mariadb --batch` would mangle them in a text column; hex is the only
/// lossless way through the client.
fn decode_hex(hex: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    for index in (0..hex.len().saturating_sub(1)).step_by(2) {
        let pair = hex
            .get(index..index + 2)
            .context("hex blob split off a character boundary")?;
        bytes.push(u8::from_str_radix(pair, 16).context("non-hex byte in a UI data blob")?);
    }
    Ok(bytes)
}

/// Splits upstream's account-data blob into (uncompressed length, decompressed bytes).
///
/// upstream: classic/src/game/WorldSession.cpp (`WorldSession::LoadAccountData`) — a four-byte
/// little-endian uncompressed length followed by a zlib stream. An empty blob is legitimate.
fn inflate_account_data(raw: &[u8]) -> Option<(u32, Vec<u8>)> {
    if raw.is_empty() {
        return Some((0, Vec::new()));
    }
    let (header, payload) = raw.split_at_checked(4)?;
    let size = u32::from_le_bytes(header.try_into().ok()?);
    if size == 0 {
        return Some((0, Vec::new()));
    }
    let mut out = Vec::with_capacity(size as usize);
    std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(payload), &mut out).ok()?;
    // The header is a claim, not a fact: a truncated or corrupt stream can decode to fewer bytes
    // without erroring. Storing the short result under the declared length would leave the client
    // reading a blob that lies about its own size, so treat the mismatch as unreadable.
    (out.len() == size as usize).then_some((size, out))
}

/// Tutorial flags are per-character upstream and per-**account** here.
async fn tutorials(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    accounts: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT account, tut0, tut1, tut2, tut3, tut4, tut5, tut6, tut7 \
         FROM character_tutorial WHERE account IN ({accounts})"
    ))?;
    let mut collapsed = 0_usize;
    for row in Row::parse_all(&lines, 9)? {
        let mut flags = Vec::with_capacity(32);
        for index in 1..=8 {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let word = row.int(index)? as u32;
            flags.extend_from_slice(&word.to_le_bytes());
        }
        let inserted = sqlx::query(
            "INSERT INTO vanilla.account_tutorial (account_id, flags) VALUES ($1, $2) \
             ON CONFLICT (account_id) DO NOTHING",
        )
        .bind(map.require(Kind::Account, row.int(0)?)?)
        .bind(flags)
        .execute(&mut **tx)
        .await
        .context("inserting account_tutorial")?;
        if inserted.rows_affected() == 0 {
            collapsed += 1;
        }
    }
    if collapsed > 0 {
        report.note(
            Topic::Notes,
            format!(
                "{collapsed} tutorial row(s) discarded: upstream stores tutorial flags per \
                 character, the target per account, so the first character's flags win"
            ),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn honor_dates_already_in_unix_days_are_kept() {
        assert_eq!(super::honor_day_shift(20_787, 1_796_000_000), 0);
    }

    #[test]
    fn silvermoon_honor_dates_are_anchored_to_the_last_logout() {
        // Silvermoon stopped Nov 30, 2026 (unix day 20_787); its newest honor date was 8_257_869.
        let last_logout = 20_787 * 86_400 + 3_600;
        let shift = super::honor_day_shift(8_257_869, last_logout);
        assert_eq!(8_257_869 - shift, 20_787);
        assert_eq!(8_257_858 - shift, 20_776);
    }

    use super::*;

    /// `playerBytes` is four packed appearance bytes upstream and four columns here; getting the
    /// order wrong silently changes what every migrated character looks like.
    #[test]
    fn player_bytes_unpack_in_upstream_order() {
        // skin=0x11, face=0x22, hairStyle=0x33, hairColor=0x44
        let packed = 0x4433_2211;

        assert_eq!(byte_of(packed, 0), 0x11, "byte 0 is skin");
        assert_eq!(byte_of(packed, 1), 0x22, "byte 1 is face");
        assert_eq!(byte_of(packed, 2), 0x33, "byte 2 is hairStyle");
        assert_eq!(byte_of(packed, 3), 0x44, "byte 3 is hairColor");
    }

    /// `playerBytes2` byte 2 is the bank bag slot count upstream
    /// (`Player::GetBankBagSlotCount`), and byte 0 is facial hair.
    #[test]
    fn player_bytes2_yields_facial_hair_and_bank_bag_slots() {
        let packed = 0x0200_0405;

        assert_eq!(byte_of(packed, 0), 0x05, "byte 0 is facial hair");
        assert_eq!(
            byte_of(packed, 2),
            0x00,
            "byte 2 is the bank bag slot count"
        );
    }

    /// Vanilla hunters use mana, not focus — focus is the pet's pool. Reading `power3` for a hunter
    /// would restore every hunter with the wrong resource.
    #[test]
    fn the_class_power_pool_matches_vanilla_not_later_expansions() {
        let powers = [100, 200, 300, 400, 500]; // mana, rage, focus, energy, happiness

        assert_eq!(active_power(1, powers), 200, "warrior reads rage");
        assert_eq!(active_power(4, powers), 400, "rogue reads energy");
        assert_eq!(active_power(3, powers), 100, "hunter reads MANA in vanilla");
        assert_eq!(active_power(11, powers), 100, "druid is mana at base");
        assert_eq!(active_power(5, powers), 100, "priest reads mana");
    }

    /// Upstream writes `0xFFFFFFFF` for "no faction watched". Copied raw it would overflow the
    /// target's signed column; the target's own sentinel is `-1`.
    #[test]
    fn the_no_watched_faction_sentinel_converts_rather_than_overflowing() {
        assert_eq!(watched_faction(4_294_967_295), -1);
        assert_eq!(watched_faction(0), 0);
        assert_eq!(watched_faction(72), 72);
    }

    #[test]
    fn an_empty_account_data_blob_is_legitimate_and_not_an_error() {
        assert_eq!(inflate_account_data(&[]), Some((0, Vec::new())));
    }

    /// The blob is a four-byte little-endian length followed by a zlib stream; a truncated one must
    /// be reported and skipped, not panic or silently store garbage the client would choke on.
    #[test]
    fn a_truncated_account_data_blob_is_rejected() {
        assert_eq!(inflate_account_data(&[1, 2]), None);
        assert_eq!(inflate_account_data(&[10, 0, 0, 0, 0xFF]), None);
    }

    #[test]
    fn hex_blobs_decode_to_bytes() {
        assert_eq!(decode_hex("48656C6C6F").expect("valid hex"), b"Hello");
        assert_eq!(decode_hex("").expect("empty hex"), Vec::<u8>::new());
    }

    #[test]
    fn migrated_player_flags_strips_transient_bits() {
        // 34 = RESTING (0x20) | AFK (0x02) -> keeps RESTING, clears AFK.
        assert_eq!(migrated_player_flags(34), 32);
        // Keeps GHOST (0x10) | RESTING (0x20) | HIDE_HELM (0x400) | HIDE_CLOAK (0x800),
        // strips GROUP_LEADER (0x01) | AFK (0x02) | DND (0x04) | FFA_PVP (0x80) | CONTESTED_PVP (0x100).
        let persistent = 0x10 | 0x20 | 0x400 | 0x800;
        let transient = 0x01 | 0x02 | 0x04 | 0x80 | 0x100;
        assert_eq!(migrated_player_flags(persistent | transient), 0xC30);
    }
}
