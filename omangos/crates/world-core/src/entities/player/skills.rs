//! Character skill persistence (`character_skill`) — load/save/delete, plus the login-time
//! normalisation the reference applies to every stored row before the character is playable.

use db::PgPool;

use crate::entities::{LoadError, SkillRank, short};

/// The client's skill-slot ceiling. upstream: classic/src/game/Entities/Player.h `PLAYER_MAX_SKILLS`
/// (:76).
const PLAYER_MAX_SKILLS: usize = 127;

/// A language line is pinned at 300/300. upstream: `_LoadSkills`' `SKILL_RANGE_LANGUAGE` arm
/// (`value = max = 300`).
const LANGUAGE_VALUE: u16 = 300;

/// Normalises the skill rows a character was loaded with, exactly as the reference does on login,
/// and reports the skill ids whose rows must be deleted.
///
/// Four steps, and **the order is the whole point**:
/// 1. a row whose `SkillLine` is unknown is dropped from memory (logged; upstream only `continue`s,
///    so the row itself survives in the DB);
/// 2. the row is normalised by its range type — LANGUAGE to 300/300, MONO to the 1/1 grey bar
///    (or straight to `level × 5` when its `SkillRaceClassInfo` row is `SKILL_FLAG_MAXIMIZED`),
///    LEVEL's max to `level × 5`;
/// 3. **then** a row still at value 0 is deleted. Because normalisation ran first, a language or
///    mono line stored at 0 has already been RESCUED and can never reach this branch — only
///    RANK/NONE/LEVEL rows can still be 0. A port that checks for 0 first, which is the obvious
///    reading, deletes rows upstream keeps: measured on the live DB, that is 684 armor-proficiency
///    rows (Plate Mail 293 and Mail 413) out of 20,201 zeroed rows;
/// 4. the `SkillRaceClassInfo` walk pins `SKILL_FLAG_MAXIMIZED` lines to their cap (raising the cap
///    to `level × 5` first when `SKILL_FLAG_DISPLAY_AS_MONO` is also set).
///
/// `level_max` is `GetSkillMaxForLevel()` = `level × 5`, **uncapped** — unlike
/// `UpdateSkillsForLevel`, which additionally clamps with `GetConfigMaxSkillValue()`.
///
/// Returns the surviving ranks (capped at the client's 127 slots) and the skill ids to delete.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSkills` (:19463-19568), including
/// 63ca53387 "Player: Fix load skill mono type not taking maximized into account causing wrong calc
/// and tooltips"
#[must_use]
pub fn normalize_loaded_skills(
    dbc: &dbc::Dbc,
    level: u8,
    race: u8,
    class: u8,
    rows: Vec<SkillRank>,
) -> (Vec<SkillRank>, Vec<u16>) {
    // upstream: `GetSkillMaxForLevel` — level x 5, uncapped (Unit.h:1470).
    let level_max = u16::from(level).saturating_mul(5);
    let mut kept: Vec<SkillRank> = Vec::with_capacity(rows.len());
    let mut doomed: Vec<u16> = Vec::new();
    for row in rows {
        // (1) unknown skill line — the reference logs and skips it, leaving the row in place.
        if !dbc.skill_line_exists(row.skill) {
            tracing::error!(
                skill = row.skill,
                "character has a skill that does not exist"
            );
            continue;
        }
        // (2) fixed skill ranges, BEFORE the zero check.
        let (mut value, mut max) = match dbc.skill_range(row.skill, false) {
            dbc::SkillRange::Language => (LANGUAGE_VALUE, LANGUAGE_VALUE),
            // A MONO line is the 1/1 grey bar UNLESS its `SkillRaceClassInfo` row is
            // `SKILL_FLAG_MAXIMIZED`, in which case it reloads at `GetSkillMaxForLevel()` — the
            // same thing the learn path already does (`UpdateSpellTrainedSkills`' MONO arm,
            // Player.cpp:19492-19500) and the same thing `grant_starting_skills` does at create.
            // Step 4 below only rescues this when `SKILL_FLAG_DISPLAY_AS_MONO` rides along, which
            // on the shipped 1.12 DBC it always does — so this arm is currently inert for vanilla
            // data and exists to keep the port faithful, not to change a live value.
            // upstream: 63ca53387
            dbc::SkillRange::Mono => {
                if dbc.skill_is_maximized(row.skill, race, class) {
                    (level_max, level_max)
                } else {
                    (1, 1)
                }
            }
            dbc::SkillRange::Level => (row.value, level_max),
            dbc::SkillRange::Rank | dbc::SkillRange::None => (row.value, row.max),
        };
        // (3) only now does a zero mean "corrupt row".
        if value == 0 {
            tracing::error!(
                skill = row.skill,
                "character has a skill with value 0 — deleting"
            );
            doomed.push(row.skill);
            continue;
        }
        // (4) SkillRaceClassInfo: MAXIMIZED pins value to max, DISPLAY_AS_MONO raises max first.
        // The step it also resolves is not stored — every wire-update site re-derives it through
        // `Dbc::skill_step_for_max`, exactly as the reference re-derives it from the cap.
        (value, max) = {
            let (value, max, _step) =
                dbc.skill_login_bounds(row.skill, race, class, level_max, value, max);
            (value, max)
        };
        if kept.len() >= PLAYER_MAX_SKILLS {
            tracing::error!(
                max = PLAYER_MAX_SKILLS,
                "character has more skills than the client can hold"
            );
            break;
        }
        kept.push(SkillRank {
            skill: row.skill,
            value,
            max,
            ..row
        });
    }
    (kept, doomed)
}

/// Loads a character's known skills.
pub(crate) async fn load_skills(pool: &PgPool, guid: i32) -> Result<Vec<SkillRank>, LoadError> {
    let rows = sqlx::query!(
        "SELECT skill, value, max FROM vanilla.character_skill WHERE character_guid = $1 ORDER BY skill",
        guid,
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(SkillRank {
                skill: short(row.skill, "skill")?,
                value: short(row.value, "skill value")?,
                max: short(row.max, "skill max")?,
                temp_bonus: 0,
                perm_bonus: 0,
            })
        })
        .collect()
}

/// Persists one skill's new value/max after a combat skill-up.
///
/// # Errors
/// Returns [`LoadError`] if the update fails or a value is out of range.
pub async fn save_skill(
    pool: &PgPool,
    guid: u32,
    skill: u16,
    value: u16,
    max: u16,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "INSERT INTO vanilla.character_skill (character_guid, skill, value, max) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (character_guid, skill) DO UPDATE SET value = $3, max = $4",
        guid,
        i16::try_from(skill).unwrap_or(0),
        i16::try_from(value).unwrap_or(i16::MAX),
        i16::try_from(max).unwrap_or(i16::MAX),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes a skill line from a character (the unlearn-profession button).
/// upstream: the `character_skill` delete behind `Player::SetSkill(id, 0, 0)`.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_skill(pool: &PgPool, guid: u32, skill: u16) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "DELETE FROM vanilla.character_skill WHERE character_guid = $1 AND skill = $2",
        guid,
        i16::try_from(skill).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SkillCategory` values, by number from classic/src/game/Globals/SharedDefines.h (:1438-1448).
    const CATEGORY_WEAPON: u32 = 6;
    const CATEGORY_CLASS: u32 = 7;
    const CATEGORY_ARMOR: u32 = 8;
    const CATEGORY_SECONDARY: u32 = 9;
    const CATEGORY_LANGUAGES: u32 = 10;
    const CATEGORY_PROFESSION: u32 = 11;
    /// upstream: classic/src/game/Server/DBCEnums.h `SKILL_FLAG_MAXIMIZED` (0x010) /
    /// `SKILL_FLAG_DISPLAY_SORTED` (0x080) / `SKILL_FLAG_DISPLAY_AS_MONO` (0x400).
    const MAXIMIZED: i32 = 0x010;
    const DISPLAY_SORTED: i32 = 0x080;
    const DISPLAY_AS_MONO: i32 = 0x400;
    /// The fixture character: a Human (race 1) Warrior (class 1), so its mask bits are both `1 << 0`.
    const RACE: u8 = 1;
    const CLASS: u8 = 1;
    const RACE_MASK: u32 = 1;
    const CLASS_MASK: u32 = 1;

    fn rank(skill: u16, value: u16, max: u16) -> SkillRank {
        SkillRank {
            skill,
            value,
            max,
            temp_bonus: 0,
            perm_bonus: 0,
        }
    }

    /// PIN, and the whole of `#F4`: **normalisation runs BEFORE the zero check, so a mono line
    /// stored at 0 is RESCUED, not deleted.** The obvious reading — test for 0 first — deletes rows
    /// upstream keeps: 684 armor-proficiency rows (Plate Mail 293 and Mail 413) of the 20,201 zeroed
    /// rows measured on the live DB, against 19,517 that genuinely die.
    ///
    /// The expected `1/1` is not invented: every already-trained row for skill 293 on the live DB is
    /// exactly `value = 1, max = 1` (313 rows, no other pair present).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSkills` steps 2 and 3
    /// (:19629-19650)
    #[test]
    fn a_mono_line_stored_at_zero_is_rescued_and_a_profession_is_deleted() {
        // Arrange: Plate Mail (armor → MONO) and Tailoring (profession → RANK), both stored at 0/0.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(293, CATEGORY_ARMOR);
        dbc.push_skill_race_class_info(293, RACE_MASK, CLASS_MASK, DISPLAY_SORTED, 0);
        dbc.push_skill_line(197, CATEGORY_PROFESSION);

        // Act
        let (kept, doomed) = normalize_loaded_skills(
            &dbc,
            30,
            RACE,
            CLASS,
            vec![rank(293, 0, 0), rank(197, 0, 0)],
        );

        // Assert: the armor proficiency survives at the 1/1 grey bar…
        assert_eq!(
            kept.iter()
                .map(|r| (r.skill, r.value, r.max))
                .collect::<Vec<_>>(),
            vec![(293, 1, 1)],
            "a mono line stored at 0 is normalised to 1/1 before the zero check can see it"
        );
        // …and only the profession is deleted.
        assert_eq!(doomed, vec![197], "a RANK line at 0 is the corrupt case");
    }

    /// PIN. A language stored at 0 is rescued the same way, to 300/300 — the other half of step 2.
    /// upstream: `_LoadSkills`' `SKILL_RANGE_LANGUAGE` arm (`value = max = 300`).
    #[test]
    fn a_language_stored_at_zero_is_rescued_to_three_hundred() {
        // Arrange: Language: Common. Stored max is non-zero so this test is independent of the
        // mono arm — breaking `SkillRange::Mono` must not fail it.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(98, CATEGORY_LANGUAGES);

        // Act
        let (kept, doomed) = normalize_loaded_skills(&dbc, 30, RACE, CLASS, vec![rank(98, 0, 75)]);

        // Assert
        assert_eq!(
            kept.iter()
                .map(|r| (r.skill, r.value, r.max))
                .collect::<Vec<_>>(),
            vec![(98, 300, 300)]
        );
        assert!(doomed.is_empty(), "a language is never the corrupt case");
    }

    /// PIN, the ordering test stated the other way round: Riding is `SKILL_FLAG_MAXIMIZED`, yet it
    /// is still DELETED at 0, because it is a RANK line (`IsProfessionOrRidingSkill`) and step 3
    /// runs before the maximize walk of step 4. 1,490 live rows.
    ///
    /// upstream: `GetSkillRangeType`'s `SKILL_CATEGORY_SECONDARY` arm (ObjectMgr.cpp:8624-8657)
    /// ahead of `_LoadSkills` step 4 (:19652-19686)
    #[test]
    fn riding_at_zero_is_deleted_even_though_it_is_maximized() {
        // Arrange
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(762, CATEGORY_SECONDARY);
        dbc.push_skill_race_class_info(762, RACE_MASK, CLASS_MASK, MAXIMIZED, 0);

        // Act
        let (kept, doomed) =
            normalize_loaded_skills(&dbc, 60, RACE, CLASS, vec![rank(762, 0, 150)]);

        // Assert
        assert!(kept.is_empty(), "the maximize walk never gets to run");
        assert_eq!(doomed, vec![762]);
    }

    /// PIN. Step 4's two flags: `SKILL_FLAG_MAXIMIZED` pins value to max, and when
    /// `SKILL_FLAG_DISPLAY_AS_MONO` rides with it the max is FIRST raised to `level × 5`. Arms 26
    /// carries both (`0x410`), and 4,509 live characters hold it at 5/5 — 97 of them at level 60,
    /// where upstream shows 300/300.
    ///
    /// The race/class masks are set explicitly: a `0` mask is a wildcard in this walk, so a default
    /// fixture would pass with the mask filter deleted.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSkills` (:19652-19686)
    #[test]
    fn a_maximized_display_as_mono_line_is_pushed_to_the_level_cap() {
        // Arrange: Arms (class category → MONO), flags MAXIMIZED | DISPLAY_AS_MONO, at level 60.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(26, CATEGORY_CLASS);
        dbc.push_skill_race_class_info(26, RACE_MASK, CLASS_MASK, MAXIMIZED | DISPLAY_AS_MONO, 0);

        // Act
        let (kept, _) = normalize_loaded_skills(&dbc, 60, RACE, CLASS, vec![rank(26, 5, 5)]);

        // Assert: 60 × 5 = 300, and MAXIMIZED then pins the value to it.
        assert_eq!(
            kept.iter()
                .map(|r| (r.skill, r.value, r.max))
                .collect::<Vec<_>>(),
            vec![(26, 300, 300)]
        );
    }

    /// PIN for upstream 63ca53387: a MONO line flagged `SKILL_FLAG_MAXIMIZED` **without**
    /// `SKILL_FLAG_DISPLAY_AS_MONO` reloads at `GetSkillMaxForLevel()`, not at the 1/1 grey bar.
    /// Step 2 has to read the flag itself; the step-4 walk cannot cover this case, because its
    /// `max = level_max` raise is gated on `DISPLAY_AS_MONO` and step 2 has already forced
    /// `max = 1`, so `value = max` would only re-pin the 1.
    ///
    /// HONEST SCOPE: this combination does not occur in the shipped 1.12.1
    /// `SkillRaceClassInfo.dbc`. Every one of its 201 rows that carries `SKILL_FLAG_MAXIMIZED`
    /// also carries `SKILL_FLAG_DISPLAY_AS_MONO`, except Riding (762) — and Riding is
    /// `IsProfessionOrRidingSkill`, i.e. RANK range, so the MONO arm never sees it. The fixture
    /// below is therefore synthetic: it pins the upstream rule, not an observed live row.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSkills`, the `SKILL_RANGE_MONO`
    /// arm (:19492-19500), matching `Player::UpdateSpellTrainedSkills` (:5772-5777)
    #[test]
    fn a_maximized_mono_line_without_the_display_flag_still_reloads_at_the_level_cap() {
        // Arrange: a class-category (→ MONO) line whose race/class row is MAXIMIZED only.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(26, CATEGORY_CLASS);
        dbc.push_skill_race_class_info(26, RACE_MASK, CLASS_MASK, MAXIMIZED, 0);

        // Act: stored at the 1/1 the pre-fix login path used to write back.
        let (kept, doomed) = normalize_loaded_skills(&dbc, 60, RACE, CLASS, vec![rank(26, 1, 1)]);

        // Assert: 60 × 5 = 300, from step 2 — the DISPLAY_AS_MONO-gated step-4 raise never fires.
        assert_eq!(
            kept.iter()
                .map(|r| (r.skill, r.value, r.max))
                .collect::<Vec<_>>(),
            vec![(26, 300, 300)],
            "MAXIMIZED alone must take the mono arm to the level cap, not to 1/1"
        );
        assert!(doomed.is_empty());
    }

    /// PIN. The same row against a character its `class_mask` excludes: the mono normalisation of
    /// step 2 stands and nothing maximizes. This is what proves the mask filter in
    /// `Dbc::skill_login_bounds` is live rather than decorative.
    #[test]
    fn the_race_class_mask_gates_the_maximize_walk() {
        // Arrange: the row covers class 2 (Paladin); the character is class 1.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(26, CATEGORY_CLASS);
        dbc.push_skill_race_class_info(26, RACE_MASK, 1 << 1, MAXIMIZED | DISPLAY_AS_MONO, 0);

        // Act
        let (kept, _) = normalize_loaded_skills(&dbc, 60, RACE, CLASS, vec![rank(26, 5, 5)]);

        // Assert
        assert_eq!(
            kept.iter()
                .map(|r| (r.skill, r.value, r.max))
                .collect::<Vec<_>>(),
            vec![(26, 1, 1)],
            "an uncovered row maximizes nothing; the MONO 1/1 stands"
        );
    }

    /// PIN. A LEVEL-range line takes its cap from the character's level, not from the stored max —
    /// `GetSkillMaxForLevel()` is `level × 5`, and unlike `UpdateSkillsForLevel` it is UNCAPPED here.
    /// upstream: `_LoadSkills`' `SKILL_RANGE_LEVEL` arm + `Unit.h:1470`.
    #[test]
    fn a_level_range_line_takes_its_cap_from_the_level() {
        // Arrange: Swords (weapon → LEVEL), stored 120/45, character level 40.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(43, CATEGORY_WEAPON);

        // Act
        let (kept, _) = normalize_loaded_skills(&dbc, 40, RACE, CLASS, vec![rank(43, 120, 45)]);

        // Assert: value untouched, cap re-derived as 40 × 5.
        assert_eq!(
            kept.iter()
                .map(|r| (r.skill, r.value, r.max))
                .collect::<Vec<_>>(),
            vec![(43, 120, 200)]
        );
    }

    /// PIN. An unknown skill line is dropped from memory but **not deleted** — upstream logs and
    /// `continue`s, it issues no DELETE. Getting this wrong destroys rows on a DBC/DB mismatch.
    /// upstream: `_LoadSkills` step 1 (:19622-19627)
    #[test]
    fn an_unknown_skill_line_is_dropped_without_a_delete() {
        // Arrange: the fixture knows nothing about 9999.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_skill_line(43, CATEGORY_WEAPON);

        // Act
        let (kept, doomed) =
            normalize_loaded_skills(&dbc, 40, RACE, CLASS, vec![rank(9999, 50, 75)]);

        // Assert
        assert!(kept.is_empty());
        assert!(
            doomed.is_empty(),
            "upstream only continues past an unknown line — it never DELETEs it"
        );
    }
}
