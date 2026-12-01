//! Creature addon + equipment loading, extracted from [`super`](super) (the `entities.rs` monolith
//! split).
//!
//! The `creature_template_addon` aura list, `creature_equip_template` virtual-item resolution, and the
//! equipment-slot update/default resolution used by `SCRIPT_COMMAND_SET_EQUIPMENT_SLOTS`. Pure
//! persistence. Byte-identical: the items move verbatim from `entities.rs`.

use std::collections::HashMap;

use db::PgPool;

use super::{CreatureAddon, LoadError, VirtualItem, byte, count, count_i64};

/// The reference stores addon auras as a space-separated spell-id list.
/// upstream: `ObjectMgr::ConvertCreatureAddonAuras`.
fn parse_addon_auras(text: &str) -> Vec<u32> {
    text.split_whitespace()
        .filter_map(|token| token.parse().ok())
        .collect()
}

/// Loads the spawn addons touching `map`: per-spawn rows keyed by db counter, per-entry template
/// rows keyed by entry (the per-spawn row wins at resolution).
///
/// upstream: `ObjectMgr::LoadCreatureAddons` over `creature_addon`/`creature_template_addon`.
pub(crate) async fn load_creature_addons(
    pool: &PgPool,
    map_id: i32,
    only_guid: Option<i64>,
) -> Result<(HashMap<u32, CreatureAddon>, HashMap<u32, CreatureAddon>), LoadError> {
    let mut by_guid = HashMap::new();
    for row in sqlx::query!(
        r#"SELECT a.guid, a.mount, a.stand_state, a.sheath_state, a.emote, a.auras
           FROM vanilla.creature_addon a
           JOIN vanilla.creature c ON c.guid = a.guid
           WHERE c.map = $1 AND ($2::int8 IS NULL OR c.guid = $2)"#,
        map_id,
        only_guid,
    )
    .fetch_all(pool)
    .await?
    {
        by_guid.insert(
            count_i64(row.guid, "addon guid")?,
            CreatureAddon {
                mount: count(row.mount, "addon mount")?,
                stand_state: byte(row.stand_state, "addon stand_state")?,
                sheath_state: byte(row.sheath_state, "addon sheath_state")?,
                emote_state: count_i64(row.emote, "addon emote")?,
                auras: parse_addon_auras(&row.auras.unwrap_or_default()),
            },
        );
    }
    let mut by_entry = HashMap::new();
    for row in sqlx::query!(
        "SELECT entry, mount, stand_state, sheath_state, emote, auras
         FROM vanilla.creature_template_addon"
    )
    .fetch_all(pool)
    .await?
    {
        by_entry.insert(
            count(row.entry, "template addon entry")?,
            CreatureAddon {
                mount: count(row.mount, "template addon mount")?,
                stand_state: byte(row.stand_state, "template addon stand_state")?,
                sheath_state: byte(row.sheath_state, "template addon sheath_state")?,
                emote_state: count(row.emote, "template addon emote")?,
                auras: parse_addon_auras(&row.auras.unwrap_or_default()),
            },
        );
    }
    Ok((by_guid, by_entry))
}

/// The `creature_template_addon` row of one entry, if it has one — what a summoned creature's
/// `Creature::Create` loads, since a temporary summon has no per-spawn `creature_addon` row.
/// A runtime query, so it runs on any Postgres executor (a pool, or a transaction in a test).
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::Create` → `LoadCreatureAddon(false)`
/// → `ObjectMgr::GetCreatureTemplateAddon`
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
pub async fn load_template_addon(
    executor: impl sqlx::PgExecutor<'_>,
    entry: u32,
) -> Result<Option<CreatureAddon>, LoadError> {
    let Ok(entry) = i32::try_from(entry) else {
        return Ok(None);
    };
    let row = sqlx::query_as::<_, (i32, i16, i16, i32, Option<String>)>(
        "SELECT mount, stand_state, sheath_state, emote, auras \
         FROM vanilla.creature_template_addon WHERE entry = $1",
    )
    .bind(entry)
    .fetch_optional(executor)
    .await?;
    let Some((mount, stand_state, sheath_state, emote, auras)) = row else {
        return Ok(None);
    };
    Ok(Some(CreatureAddon {
        mount: count(mount, "template addon mount")?,
        stand_state: byte(stand_state, "template addon stand_state")?,
        sheath_state: byte(sheath_state, "template addon sheath_state")?,
        emote_state: count(emote, "template addon emote")?,
        auras: parse_addon_auras(&auras.unwrap_or_default()),
    }))
}

/// Loads the per-template corpse-decay overrides: `creature_template.corpsedecay`, keyed by entry,
/// with the zero rows (the overwhelming majority — 16 of 10384 classic templates set the column)
/// left out, so a missing key means exactly what `CorpseDelay == 0` means upstream: fall through to
/// the encounter/rank arms. Server-wide and immutable, loaded once and shared, and read through the
/// plugin-aware union view so a plugin-registered template's override resolves too.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::InitEntry`
/// (`if (cinfo->CorpseDelay) SetCorpseDelay(cinfo->CorpseDelay);`)
pub(crate) async fn load_creature_corpse_delays(
    pool: &PgPool,
) -> Result<HashMap<u32, u32>, LoadError> {
    let mut delays = HashMap::new();
    for row in sqlx::query!(
        // The view drops NOT NULL, so both columns carry an explicit `!` override — sound because
        // the base tables declare them NOT NULL.
        r#"SELECT t.entry AS "entry!", t.corpsedecay AS "corpsedecay!"
           FROM plugins.creature_template_all t
           WHERE t.corpsedecay <> 0"#
    )
    .fetch_all(pool)
    .await?
    {
        delays.insert(
            count(row.entry, "corpse-delay entry")?,
            count_i64(row.corpsedecay, "corpsedecay")?,
        );
    }
    Ok(delays)
}

/// Loads the per-template `creature_template.inhabittype` bitmask, keyed by entry, with the
/// `INHABIT_ANYWHERE`-equivalent rows that can both walk and swim left OUT — a missing key means
/// "ground and water", which is what every predicate built on this asks about and what 8,899 of the
/// 10,384 classic templates carry.
///
/// The bits are `INHABIT_GROUND = 1`, `INHABIT_WATER = 2`, `INHABIT_AIR = 4` (Creature.h:400-405);
/// `Creature::CanWalk`/`CanSwim`/`CanFly` are the three masked reads (Creature.h:643-646). Live
/// distribution (2026-08-03): 1 → 1,437, 2 → 32, 3 → 8,883, 4 → 16, 5 → 7, 7 → 9.
///
/// A runtime `query_as`, not the checked macro: `inhabittype` is a column this port has never
/// selected, and the checked-in offline `.sqlx` cache cannot be regenerated here.
///
/// upstream: classic/src/game/Entities/Creature.h `CreatureInfo::InhabitType`
pub(crate) async fn load_creature_inhabit_types(
    pool: &PgPool,
) -> Result<HashMap<u32, u8>, LoadError> {
    // `& 3 <> 3`: only the templates that CANNOT do one of walk/swim are worth a row — a
    // ground+water template answers every question the same way the default does.
    let rows = sqlx::query_as::<_, (i32, i16)>(
        "SELECT t.entry, t.inhabittype FROM plugins.creature_template_all t \
         WHERE (t.inhabittype & 3) <> 3",
    )
    .fetch_all(pool)
    .await?;
    let mut types = HashMap::with_capacity(rows.len());
    for (entry, inhabit) in rows {
        types.insert(
            count(entry, "inhabit-type entry")?,
            u8::try_from(inhabit).unwrap_or(INHABIT_GROUND | INHABIT_WATER),
        );
    }
    Ok(types)
}

/// Every template whose walk or run speed multiplier differs from the engine default, keyed by
/// template entry as `(speed_walk, speed_run)`.
///
/// **These are MULTIPLIERS on `baseMoveSpeed`, not speeds.** `baseMoveSpeed[MOVE_RUN]` is `7.0`, so
/// the *default* `speedrun` of `1.14286` is what makes an ordinary creature run at the 8.0 yd/s
/// every player knows — a port that ignores the column does not "use the default speed", it runs
/// every creature 12.5% too slow. Measured 2026-08-04: of 62,234 live spawns, 18,487 carry a run
/// multiplier other than the default and 10,571 a walk multiplier other than 1.0, but ALL 62,234
/// were wrong before this was read, because none carries the identity 1.0.
///
/// A row is stored only when it differs from `(1.0, 1.14286)`, so the map holds the exceptions and a
/// missing entry means "the defaults", exactly as [`load_creature_inhabit_types`] above stores only
/// the templates that cannot walk or swim.
///
/// **Zero means "fall through", not "stand still"** — `Creature::SetBaseRunSpeed` only consults the
/// model's speed when the template value is zero. No live template carries a zero (verified), so the
/// fallthrough is unreachable on this data and is deliberately not modelled; `creature_model_info`'s
/// own `speedwalk`/`speedrun` are identical on all 10,534 rows and so could not change any answer
/// (see `entities__Player_skills#F5`, refuted).
///
/// A runtime `query_as`, not the checked macro: these are columns this port has never selected, and
/// the offline `.sqlx` cache cannot be regenerated here.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetBaseWalkSpeed` (:2911) /
/// `SetBaseRunSpeed` (:2925), consumed by classic/src/game/Entities/Unit.cpp `Unit::UpdateSpeed`'s
/// `if (IsCreature())` arm (:8740-8753)
pub(crate) async fn load_creature_speeds(
    pool: &PgPool,
) -> Result<HashMap<u32, (f32, f32)>, LoadError> {
    let rows = sqlx::query_as::<_, (i32, f32, f32)>(
        "SELECT t.entry, t.speedwalk::real, t.speedrun::real FROM plugins.creature_template_all t \
         WHERE t.speedwalk <> 1 OR t.speedrun <> 1.14286",
    )
    .fetch_all(pool)
    .await?;
    let mut speeds = HashMap::with_capacity(rows.len());
    for (entry, walk, run) in rows {
        speeds.insert(count(entry, "creature-speed entry")?, (walk, run));
    }
    Ok(speeds)
}

/// `creature_template.speedwalk`'s engine default. upstream: `baseMoveSpeed[MOVE_WALK]` is already
/// 2.5 yd/s, so an ordinary creature's walk multiplier is a plain 1.
pub(crate) const DEFAULT_SPEED_WALK: f32 = 1.0;
/// `creature_template.speedrun`'s engine default — the multiplier that turns `baseMoveSpeed`'s
/// 7.0 yd/s into the familiar 8.0. upstream: the `creature_template` DDL default.
pub(crate) const DEFAULT_SPEED_RUN: f32 = 1.142_86;

/// Every template with a `CallForHelp` radius override, keyed by entry.
///
/// `Creature::CallAssistance` starts from `CONFIG_FLOAT_CREATURE_FAMILY_ASSISTANCE_RADIUS` and then
/// `if (GetCreatureInfo()->CallForHelp > 0) radius = GetCreatureInfo()->CallForHelp` — a per-template
/// override the port never read. Only the overrides are stored; a missing entry means the config
/// default. Measured 2026-08-04: 2,484 of 62,234 spawns carry one, though 2,038 of those coincide
/// with the 5.0 default, so **446 spawns actually assist at the wrong radius** today.
///
/// A runtime `query_as`, not the checked macro: this is a column this port has never selected.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::CallAssistance` (:2204-2206)
pub(crate) async fn load_creature_call_for_help(
    pool: &PgPool,
) -> Result<HashMap<u32, f32>, LoadError> {
    let rows = sqlx::query_as::<_, (i32, f32)>(
        "SELECT t.entry, t.callforhelp::real FROM plugins.creature_template_all t \
         WHERE t.callforhelp > 0",
    )
    .fetch_all(pool)
    .await?;
    let mut radii = HashMap::with_capacity(rows.len());
    for (entry, radius) in rows {
        radii.insert(count(entry, "call-for-help entry")?, radius);
    }
    Ok(radii)
}

/// Every template barred from calling for assistance on a pull
/// (`creature_template.extraflags & CREATURE_EXTRA_FLAG_NO_CALL_ASSIST`, `0x800`).
///
/// `Creature::UpdateEntry` turns the bit into `SetCanCallForAssistance(false)`, and both
/// `Creature::CallAssistance` and `Creature::MarkCallAssistanceOnPull` bail on
/// `!CanCallForAssistance()` — so a flagged creature pulls silently, recruiting nobody. Only the
/// flagged entries are stored; a missing entry may call. Measured 2026-08-06 against the live
/// content DB: 5 of 10,384 templates carry the bit, reaching 34 of 62,234 live spawns — small, but
/// deliberately placed (it is how a designer stops one pull cascading a whole camp).
///
/// A runtime `query_as`, not the checked macro: `extraflags` is a column this port has never
/// selected, and the offline `.sqlx` cache is pinned.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:464) →
/// `Creature::CanCallForAssistance`
pub(crate) async fn load_creature_no_call_assist(
    pool: &PgPool,
) -> Result<std::collections::HashSet<u32>, LoadError> {
    /// upstream: classic/src/game/Entities/Creature.h `CREATURE_EXTRA_FLAG_NO_CALL_ASSIST`
    const NO_CALL_ASSIST: i64 = 0x800;
    let rows = sqlx::query_as::<_, (i32,)>(
        "SELECT t.entry FROM plugins.creature_template_all t \
         WHERE t.extraflags & $1 <> 0",
    )
    .bind(NO_CALL_ASSIST)
    .fetch_all(pool)
    .await?;
    let mut entries = std::collections::HashSet::with_capacity(rows.len());
    for (entry,) in rows {
        entries.insert(count(entry, "no-call-assist entry")?);
    }
    Ok(entries)
}

/// Every template whose aggro `detection` radius differs from the engine default, keyed by entry.
///
/// `Unit::GetAttackDistance` starts from `GetDetectionRange()` = `CreatureInfo::Detection`, and this
/// port hardcoded two different bases instead (18 and 20) while reading the column nowhere.
///
/// **A stored `0` means "never aggro on sight", not "use the default"** — `Unit.cpp:12099-12101`
/// returns `0.0f` BEFORE the level term and BEFORE the 5-yard floor, so a zero can never be rescued
/// into 5. That is why this map stores the raw value and the caller must distinguish absent (use the
/// default) from `Some(0.0)`.
///
/// Only the exceptions are stored. Measured 2026-08-04: the default is **18** (10,224 of 10,384
/// templates), **160 templates differ over 2,381 spawns** — the largest slice being `detection = 10`
/// on 55 templates / 1,418 spawns that currently aggro at 18.
///
/// A runtime `query_as`, not the checked macro: this is a column this port has never selected.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetAttackDistance` (:12099) over
/// `Creature::GetDetectionRange` / `CreatureInfo::Detection`
pub(crate) async fn load_creature_detection(pool: &PgPool) -> Result<HashMap<u32, f32>, LoadError> {
    let rows = sqlx::query_as::<_, (i32, f32)>(
        "SELECT t.entry, t.detection::real FROM plugins.creature_template_all t \
         WHERE t.detection <> 18",
    )
    .fetch_all(pool)
    .await?;
    let mut ranges = HashMap::with_capacity(rows.len());
    for (entry, detection) in rows {
        ranges.insert(count(entry, "detection entry")?, detection);
    }
    Ok(ranges)
}

/// Every template that overrides `InteractionPauseTimer`, keyed by entry. A template at the `-1`
/// default is absent, and its creatures take `InteractionPauseTimer` from the config instead.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::InitEntry` — `if
/// (cinfo->InteractionPauseTimer != -1) m_interactionPauseTimer = cinfo->InteractionPauseTimer;`
///
/// # Errors
/// Returns [`LoadError`] if the query fails or an entry does not fit a `u32`.
pub(crate) async fn load_interaction_pause_timers(
    pool: &PgPool,
) -> Result<HashMap<u32, u32>, LoadError> {
    let rows = sqlx::query_as::<_, (i32, i32)>(
        "SELECT t.entry, t.interactionpausetimer FROM plugins.creature_template_all t \
         WHERE t.interactionpausetimer <> -1",
    )
    .fetch_all(pool)
    .await?;
    let mut timers = HashMap::with_capacity(rows.len());
    for (entry, pause) in rows {
        timers.insert(
            count(entry, "interaction pause entry")?,
            u32::try_from(pause).unwrap_or(0),
        );
    }
    Ok(timers)
}

/// Every template with a non-zero `SchoolImmuneMask`, keyed by entry.
///
/// **A `SpellSchoolMask`, not a school index** — `SPELL_SCHOOL_MASK_NORMAL` 1 … `_ARCANE` 64
/// (`SharedDefines.h:178-184`). Proven twice: `Creature::IsImmuneToSpell` tests
/// `SchoolImmuneMask & (1 << spellInfo->School)`, shifting the INDEX into the mask's space, and the
/// live data carries values 124 and 126 which are illegal as indices.
///
/// This is a SEPARATE source from `creature_immunities`, which the port already reads — the two
/// combine as a strict OR with the template arm FIRST. Because the template arm sits ahead of
/// `Unit::IsImmuneToSpell`, it carries **no positive-spell carve-out**: it blocks beneficial spells
/// too. Measured 2026-08-04: **237 templates over 1,263 spawns**.
///
/// A runtime `query_as`, not the checked macro: this is a column this port has never selected, and
/// widening `mechanicimmunemask`'s existing `query!` would need the banned `cargo sqlx prepare`.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::IsImmuneToSpell` (:2026) /
/// `IsImmuneToDamage` (:2035)
pub(crate) async fn load_creature_school_immunity(
    pool: &PgPool,
) -> Result<HashMap<u32, u32>, LoadError> {
    // `schoolimmunemask` is `bigint`, not `integer` — decoding it as `i32` fails the whole query at
    // runtime, and because the caller degrades an error to an empty map the only symptom is that
    // template-level school immunity silently stops existing. `query_as` is not type-checked, so
    // nothing offline catches it; `every_creature_loader_decodes_against_the_live_schema` does.
    let rows = sqlx::query_as::<_, (i32, i64)>(
        "SELECT t.entry, t.schoolimmunemask FROM plugins.creature_template_all t \
         WHERE t.schoolimmunemask <> 0",
    )
    .fetch_all(pool)
    .await?;
    let mut masks = HashMap::with_capacity(rows.len());
    for (entry, mask) in rows {
        masks.insert(
            count(entry, "school-immunity entry")?,
            count_i64(mask, "school-immunity mask")?,
        );
    }
    Ok(masks)
}

/// `CreatureInfo::Detection`'s engine default — the "aggro radius of a mob of the same level is
/// roughly 18 yards" the reference's own comment quotes, and `Unit::GetDetectionRange`'s virtual
/// base (`Unit.h:2431`). NOT the `20.f` in `Creature::Creature` (`Creature.cpp:145`), which is a
/// constructor seed `LoadFromDB` always overwrites (`Creature.cpp:480`).
pub(crate) const DEFAULT_DETECTION_RANGE: f32 = 18.0;

/// `INHABIT_GROUND`. upstream: classic/src/game/Entities/Creature.h:402 `InhabitTypeValues`
pub(crate) const INHABIT_GROUND: u8 = 1;
/// `INHABIT_WATER`. upstream: classic/src/game/Entities/Creature.h:403 `InhabitTypeValues`
pub(crate) const INHABIT_WATER: u8 = 2;
/// `INHABIT_AIR`. upstream: classic/src/game/Entities/Creature.h:404 `InhabitTypeValues`
pub(crate) const INHABIT_AIR: u8 = 4;

/// Loads every equipment template, each weapon slot resolved through `item_template` into the
/// virtual-item words the client renders.
///
/// upstream: `ObjectMgr::LoadEquipmentTemplates` + `Creature::SetVirtualItem`.
pub(crate) async fn load_creature_equipment(
    pool: &PgPool,
) -> Result<HashMap<u32, [Option<VirtualItem>; 3]>, LoadError> {
    let make = |display: Option<i32>,
                class: Option<i16>,
                subclass: Option<i16>,
                material: Option<i16>,
                inventory_type: Option<i16>,
                sheath: Option<i16>|
     -> Option<VirtualItem> {
        Some(VirtualItem {
            display: u32::try_from(display?).ok()?,
            info: [
                u8::try_from(class?).ok()?,
                u8::try_from(subclass?).ok()?,
                u8::try_from(material?).ok()?,
                u8::try_from(inventory_type?).ok()?,
            ],
            sheath: u8::try_from(sheath?).ok()?,
        })
    };
    let mut equipment = HashMap::new();
    for row in sqlx::query!(
        r#"SELECT e.entry,
                  i1.displayid AS "display1?", i1.class AS "class1?", i1.subclass AS "subclass1?",
                  i1.material AS "material1?", i1.inventorytype AS "invtype1?", i1.sheath AS "sheath1?",
                  i2.displayid AS "display2?", i2.class AS "class2?", i2.subclass AS "subclass2?",
                  i2.material AS "material2?", i2.inventorytype AS "invtype2?", i2.sheath AS "sheath2?",
                  i3.displayid AS "display3?", i3.class AS "class3?", i3.subclass AS "subclass3?",
                  i3.material AS "material3?", i3.inventorytype AS "invtype3?", i3.sheath AS "sheath3?"
           FROM vanilla.creature_equip_template e
           LEFT JOIN vanilla.item_template i1 ON i1.entry = e.equipentry1
           LEFT JOIN vanilla.item_template i2 ON i2.entry = e.equipentry2
           LEFT JOIN vanilla.item_template i3 ON i3.entry = e.equipentry3"#
    )
    .fetch_all(pool)
    .await?
    {
        equipment.insert(
            count(row.entry, "equipment entry")?,
            [
                make(
                    row.display1,
                    row.class1,
                    row.subclass1,
                    row.material1,
                    row.invtype1,
                    row.sheath1,
                ),
                make(
                    row.display2,
                    row.class2,
                    row.subclass2,
                    row.material2,
                    row.invtype2,
                    row.sheath2,
                ),
                make(
                    row.display3,
                    row.class3,
                    row.subclass3,
                    row.material3,
                    row.invtype3,
                    row.sheath3,
                ),
            ],
        );
    }
    Ok(equipment)
}

/// Resolves one `item_template` `entry` to its [`VirtualItem`] fields (display word + the
/// class/subclass/material/inventory-type info bytes + sheath kind). `None` if the entry is
/// unknown or the row fails to convert. upstream: the `item_template` lookup inside
/// `Creature::SetVirtualItem`.
async fn load_virtual_item(pool: &PgPool, entry: u32) -> Option<VirtualItem> {
    let id = i32::try_from(entry).ok()?;
    let row = sqlx::query!(
        r#"SELECT displayid, class, subclass, material, inventorytype, sheath
           FROM vanilla.item_template WHERE entry = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()?;
    Some(VirtualItem {
        display: u32::try_from(row.displayid).ok()?,
        info: [
            u8::try_from(row.class).ok()?,
            u8::try_from(row.subclass).ok()?,
            u8::try_from(row.material).ok()?,
            u8::try_from(row.inventorytype).ok()?,
        ],
        sheath: u8::try_from(row.sheath).ok()?,
    })
}

/// One resolved `SCRIPT_COMMAND_SET_EQUIPMENT_SLOTS` slot.
#[derive(Debug, Clone, Copy)]
pub enum EquipmentSlotUpdate {
    /// Leave the slot unchanged (a negative entry). upstream: the `textId[i] < 0` skip.
    Keep,
    /// Set the slot to this virtual item (`None` clears it — entry 0 or an unknown item).
    Set(Option<VirtualItem>),
}

/// Resolves the three `SCRIPT_COMMAND_SET_EQUIPMENT_SLOTS` item entries (main/off/ranged): a
/// negative entry leaves the slot, entry 0 clears it, a positive entry sets it. upstream: the
/// `textId[i] >= 0` guard around `SetVirtualItem`.
pub async fn resolve_equipment_slots(pool: &PgPool, entries: [i32; 3]) -> [EquipmentSlotUpdate; 3] {
    let mut out = [EquipmentSlotUpdate::Keep; 3];
    for (&raw, slot) in entries.iter().zip(out.iter_mut()) {
        if raw < 0 {
            continue; // leave this slot unchanged
        }
        let entry = u32::try_from(raw).unwrap_or(0);
        *slot = EquipmentSlotUpdate::Set(if entry == 0 {
            None
        } else {
            load_virtual_item(pool, entry).await
        });
    }
    out
}

/// Resolves a creature's default equipment (its `equipmenttemplateid`) for the reset-to-default
/// form of `SCRIPT_COMMAND_SET_EQUIPMENT_SLOTS`: all three slots are set to the template's items
/// (a slot with no template item clears). upstream:
/// `Creature::LoadEquipment(GetCreatureInfo()->EquipmentTemplateId, true)`.
pub async fn resolve_default_equipment(
    pool: &PgPool,
    creature_entry: u32,
) -> [EquipmentSlotUpdate; 3] {
    let make = |display: Option<i32>,
                class: Option<i16>,
                subclass: Option<i16>,
                material: Option<i16>,
                inventory_type: Option<i16>,
                sheath: Option<i16>|
     -> Option<VirtualItem> {
        Some(VirtualItem {
            display: u32::try_from(display?).ok()?,
            info: [
                u8::try_from(class?).ok()?,
                u8::try_from(subclass?).ok()?,
                u8::try_from(material?).ok()?,
                u8::try_from(inventory_type?).ok()?,
            ],
            sheath: u8::try_from(sheath?).ok()?,
        })
    };
    let id = i32::try_from(creature_entry).unwrap_or(0);
    let row = sqlx::query!(
        r#"SELECT i1.displayid AS "display1?", i1.class AS "class1?", i1.subclass AS "subclass1?",
                  i1.material AS "material1?", i1.inventorytype AS "invtype1?", i1.sheath AS "sheath1?",
                  i2.displayid AS "display2?", i2.class AS "class2?", i2.subclass AS "subclass2?",
                  i2.material AS "material2?", i2.inventorytype AS "invtype2?", i2.sheath AS "sheath2?",
                  i3.displayid AS "display3?", i3.class AS "class3?", i3.subclass AS "subclass3?",
                  i3.material AS "material3?", i3.inventorytype AS "invtype3?", i3.sheath AS "sheath3?"
           FROM plugins.creature_template_all ct
           LEFT JOIN vanilla.creature_equip_template e ON e.entry = ct.equipmenttemplateid
           LEFT JOIN vanilla.item_template i1 ON i1.entry = e.equipentry1
           LEFT JOIN vanilla.item_template i2 ON i2.entry = e.equipentry2
           LEFT JOIN vanilla.item_template i3 ON i3.entry = e.equipentry3
           WHERE ct.entry = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let Some(r) = row else {
        // No template row at all — clear every slot. upstream: an empty equipment template.
        return [EquipmentSlotUpdate::Set(None); 3];
    };
    [
        EquipmentSlotUpdate::Set(make(
            r.display1,
            r.class1,
            r.subclass1,
            r.material1,
            r.invtype1,
            r.sheath1,
        )),
        EquipmentSlotUpdate::Set(make(
            r.display2,
            r.class2,
            r.subclass2,
            r.material2,
            r.invtype2,
            r.sheath2,
        )),
        EquipmentSlotUpdate::Set(make(
            r.display3,
            r.class3,
            r.subclass3,
            r.material3,
            r.invtype3,
            r.sheath3,
        )),
    ]
}

#[cfg(test)]
mod tests {
    /// Every runtime creature loader in this file decodes against the live schema.
    ///
    /// None of these use the `sqlx::query!` macro, so **none of them are type-checked**. A column
    /// whose Rust decode disagrees with its SQL type compiles, passes clippy, and passes the whole
    /// offline suite — and then fails at world load, where every caller degrades the error to an
    /// empty map. The symptom is not an error a user sees; it is a feature silently ceasing to
    /// exist.
    ///
    /// That is not hypothetical and it is not old: `load_creature_school_immunity` decoded
    /// `schoolimmunemask` (a `bigint`) as `i32`, so template-level school immunity was loaded for
    /// exactly zero creatures. It was found by reading a running server's log, not by any gate —
    /// the offline suite was green the whole time. This test is that gate.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_creature_loader_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Each load is the assertion: it runs the real statement and decodes every real row.
        // Map 0, no guid filter — the shape a continent's first load uses.
        super::load_creature_addons(&pool, 0, None).await?;
        super::load_creature_corpse_delays(&pool).await?;
        super::load_creature_inhabit_types(&pool).await?;
        super::load_creature_speeds(&pool).await?;
        super::load_creature_call_for_help(&pool).await?;
        super::load_creature_no_call_assist(&pool).await?;
        super::load_creature_detection(&pool).await?;
        super::load_creature_equipment(&pool).await?;

        // School immunity gets an extra assertion rather than just a decode: an empty map is
        // exactly what the broken decode produced, and it is indistinguishable from "no creature
        // has a school immunity" unless the count is checked against the data.
        let masks = super::load_creature_school_immunity(&pool).await?;
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM plugins.creature_template_all WHERE schoolimmunemask <> 0",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            i64::try_from(masks.len()).unwrap_or(i64::MAX),
            rows,
            "every template with a non-zero school immunity mask must survive the decode"
        );
        Ok(())
    }

    /// A summoned Scourge Invasion minion carries its despawn-timer aura: with the content fix
    /// applied (inside a rolled-back transaction), the summon's template addon names 28090 for the
    /// common minions and 28292 for the rares, and an entry with no addon row still reads `None`.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::Create` → `LoadCreatureAddon`;
    /// `UPSTREAM_BUGS.md` (Scourge Invasion minions never fade out)
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_summoned_scourge_minion_loads_its_despawn_timer_against_the_live_schema()
    -> anyhow::Result<()> {
        /// Ghoul Berserker (common) / Bone Witch (rare) / Necrotic Shard (no addon row — the Shadow
        /// of Doom no longer serves, migration 0016 giving it one).
        const GHOUL_BERSERKER: u32 = 16_141;
        const BONE_WITCH: u32 = 16_380;
        const NECROTIC_SHARD: u32 = 16_136;
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let mut tx = pool.begin().await?;

        sqlx::raw_sql(include_str!(
            "../../../db/migrations/vanilla/0014_scourge_minion_despawn_timers.sql"
        ))
        .execute(&mut *tx)
        .await?;
        let common = super::load_template_addon(&mut *tx, GHOUL_BERSERKER).await?;
        let rare = super::load_template_addon(&mut *tx, BONE_WITCH).await?;
        let none = super::load_template_addon(&mut *tx, NECROTIC_SHARD).await?;
        tx.rollback().await?;

        assert_eq!(common.map(|addon| addon.auras), Some(vec![28_090]));
        assert_eq!(rare.map(|addon| addon.auras), Some(vec![28_292]));
        assert!(
            none.is_none(),
            "an entry with no template addon row has none"
        );
        Ok(())
    }

    /// A summoned Scourge Invasion shard minion also wears the purple spirit particles, and the
    /// Spectral Soldier its Dual Wield: with both content fixes applied (inside a rolled-back
    /// transaction), every one of the six minions' template addons names 28126 beside its despawn
    /// timer, and 16298's names 674 too.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.h`
    /// `SPELL_SPIRIT_PARTICLES_PURPLE` ("Purple Minions Aura"); `UPSTREAM_BUGS.md` (Scourge Invasion
    /// shard minions lack their purple particles and the Spectral Soldier its second weapon)
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_summoned_scourge_minion_loads_its_spirit_particles_against_the_live_schema()
    -> anyhow::Result<()> {
        /// The despawn timers 0014 adds, the particles and Dual Wield.
        const DESPAWN_TIMER: u32 = 28_090;
        const DESPAWN_TIMER_UNCOMMON: u32 = 28_292;
        const SPIRIT_PARTICLES_PURPLE: u32 = 28_126;
        const DUAL_WIELD: u32 = 674;
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let mut tx = pool.begin().await?;

        for migration in [
            include_str!("../../../db/migrations/vanilla/0014_scourge_minion_despawn_timers.sql"),
            include_str!("../../../db/migrations/vanilla/0015_scourge_minion_spirit_particles.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&mut *tx).await?;
        }
        let mut auras = Vec::new();
        for entry in [16_141, 16_298, 16_299, 14_697, 16_379, 16_380] {
            let addon = super::load_template_addon(&mut *tx, entry).await?;
            auras.push((entry, addon.map(|addon| addon.auras)));
        }
        tx.rollback().await?;

        assert_eq!(
            auras,
            vec![
                (16_141, Some(vec![DESPAWN_TIMER, SPIRIT_PARTICLES_PURPLE])),
                (
                    16_298,
                    Some(vec![DESPAWN_TIMER, SPIRIT_PARTICLES_PURPLE, DUAL_WIELD])
                ),
                (16_299, Some(vec![DESPAWN_TIMER, SPIRIT_PARTICLES_PURPLE])),
                (
                    14_697,
                    Some(vec![DESPAWN_TIMER_UNCOMMON, SPIRIT_PARTICLES_PURPLE])
                ),
                (
                    16_379,
                    Some(vec![DESPAWN_TIMER_UNCOMMON, SPIRIT_PARTICLES_PURPLE])
                ),
                (
                    16_380,
                    Some(vec![DESPAWN_TIMER_UNCOMMON, SPIRIT_PARTICLES_PURPLE])
                ),
            ]
        );
        Ok(())
    }

    /// The Pallid Horrors and the Shadow of Doom wear the purple spirit particles too: with the
    /// content fix applied (inside a rolled-back transaction), each of their template addons names
    /// 28126. classic-db gives them none.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.h`
    /// `SPELL_SPIRIT_PARTICLES_PURPLE`; `UPSTREAM_BUGS.md` (The Pallid Horror and the Shadow of Doom
    /// lack their purple particles)
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_pallid_horror_and_a_shadow_of_doom_load_their_spirit_particles_against_the_live_schema()
    -> anyhow::Result<()> {
        const SPIRIT_PARTICLES_PURPLE: u32 = 28_126;
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let mut tx = pool.begin().await?;

        sqlx::raw_sql(include_str!(
            "../../../db/migrations/vanilla/0016_scourge_pallid_shadow_spirit_particles.sql"
        ))
        .execute(&mut *tx)
        .await?;
        let mut wears = Vec::new();
        // Pallid Horror (both entries) and Shadow of Doom.
        for entry in [16_394, 16_382, 16_143] {
            let addon = super::load_template_addon(&mut *tx, entry).await?;
            wears.push((
                entry,
                addon.is_some_and(|addon| addon.auras.contains(&SPIRIT_PARTICLES_PURPLE)),
            ));
        }
        tx.rollback().await?;

        assert_eq!(wears, vec![(16_394, true), (16_382, true), (16_143, true)]);
        Ok(())
    }
}
