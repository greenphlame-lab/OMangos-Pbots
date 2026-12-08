//! World/map spawn + waypoint loading, extracted from [`super`](super) (the `entities.rs` monolith
//! split).
//!
//! Loads a map's populated world from the DB: `creature_spawn_data_template` overrides, the creature
//! spawn set (built into live [`Creature`](super::Creature)s), event-time creature variants, and the
//! waypoint / movement-template / escort / formation path tables. Pure persistence. Byte-identical:
//! the items move verbatim from `entities.rs`.

use std::collections::HashMap;

use db::PgPool;
use dbc::Dbc;
use shared::{HighGuid, ObjectGuid};
use sqlx::Row as _;

use super::{
    ClassLevelStatStore, Creature, CreatureAddon, CreatureModelInfo, LoadError, Position,
    VirtualItem, byte, choose_display_id, count, count_i64, load_class_level_stats,
    load_creature_addons, load_creature_equipment, load_creature_model_infos, melee_damage_school,
    paired_model, resolve_creature_model, resolve_creature_scale, resolve_creature_stats,
    resolve_creature_vitals, select_creature_level, static_flags_array,
};
// Sibling module of `entities`, reachable without widening the parent's re-export list.
use super::creature_stats::{
    regenerates_health, resolve_creature_attributes, uses_class_level_damage,
};

/// A `creature_spawn_data_template` row: per-spawn overrides applied on top of the
/// `creature_template` when a `creature` spawn references this entry through `creature_spawn_data`.
///
/// The sentinel-typed fields follow the upstream "leave the template value alone" conventions
/// exactly: `npc_flags`/`unit_flags`/`equipment_id` default to `-1` (skip), and
/// `faction`/`model_id`/`cur_health`/`cur_mana` default to `0` (skip). `relay_id` and `name` are
/// loaded for fidelity but are *not* create-time overrides upstream; `string_id` tags the spawned
/// [`Creature`] ([`Creature::spawn_string_id`]) for the string-id lookups.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadCreatureSpawnDataTemplates`
/// (`CreatureSpawnTemplate`).
#[derive(Debug, Clone)]
pub struct CreatureSpawnTemplate {
    /// `npcflags` override, or `-1` to keep the template's. upstream: `CreatureSpawnTemplate::npcFlags`.
    pub npc_flags: i32,
    /// `unitflags` override, or `-1` to keep the template's. upstream: `CreatureSpawnTemplate::unitFlags`.
    pub unit_flags: i64,
    /// Faction override, or `0` to keep the template's. upstream: `CreatureSpawnTemplate::faction`.
    pub faction: u32,
    /// Display-model override, or `0` to roll the template's. upstream: `CreatureSpawnTemplate::modelId`.
    pub model_id: u32,
    /// Equipment-template override: `-1` keeps the template's default, `0` strips equipment, a
    /// positive id loads that `creature_equip_template`. upstream: `CreatureSpawnTemplate::equipmentId`.
    pub equipment_id: i32,
    /// Spawn health override, or `0` to use max health. upstream: `CreatureSpawnTemplate::curHealth`.
    pub cur_health: u32,
    /// Spawn mana override, or `0` to use max mana. upstream: `CreatureSpawnTemplate::curMana`.
    pub cur_mana: u32,
    /// `SPAWN_FLAG_*` bits: `0x01` runs on spawn, `0x02` hovers, `0x04` disables gravity.
    /// upstream: `CreatureSpawnTemplate::spawnFlags`.
    pub spawn_flags: u32,
    /// Relay script fired when the creature spawns into the world (`0` = none). Loaded for
    /// fidelity; firing happens at spawn-into-world, not at load. upstream: `CreatureSpawnTemplate::relayId`.
    pub relay_id: u32,
    /// Script-match string id (`0` = none), stamped onto the spawn as its
    /// [`Creature::spawn_string_id`] for the string-id lookups. upstream:
    /// `CreatureSpawnTemplate::stringId`.
    pub string_id: u32,
    /// DB-editor descriptor for the row (e.g. "GENERIC - `NpcFlags` = 0"). Not a name override —
    /// upstream `Creature::CreateFromProto` always sets the template name. upstream: the `Name` column.
    pub name: String,
}

/// Loads every `creature_spawn_data_template` row, keyed by entry, for a bulk creature load. A
/// `creature` spawn that references an entry through `creature_spawn_data` applies these overrides
/// via [`apply_spawn_template`] at spawn-build time.
///
/// upstream: `ObjectMgr::LoadCreatureSpawnDataTemplates`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
async fn load_creature_spawn_templates(
    pool: &PgPool,
) -> Result<HashMap<u32, CreatureSpawnTemplate>, LoadError> {
    let mut templates = HashMap::new();
    for row in sqlx::query!(
        r#"SELECT entry, npcflags, unitflags, faction, modelid, equipmentid,
                  curhealth, curmana, spawnflags, relayid, stringid, name
           FROM vanilla.creature_spawn_data_template"#
    )
    .fetch_all(pool)
    .await?
    {
        let entry = count_i64(row.entry, "spawn template entry")?;
        templates.insert(
            entry,
            CreatureSpawnTemplate {
                // npcFlags/unitFlags carry -1 as their "keep the template" sentinel, so they stay
                // signed rather than going through the non-negative `count*` narrowing.
                npc_flags: row.npcflags,
                unit_flags: row.unitflags,
                faction: count_i64(row.faction, "spawn template faction")?,
                model_id: count(row.modelid, "spawn template modelid")?,
                equipment_id: row.equipmentid,
                cur_health: count_i64(row.curhealth, "spawn template curhealth")?,
                cur_mana: count_i64(row.curmana, "spawn template curmana")?,
                spawn_flags: count_i64(row.spawnflags, "spawn template spawnflags")?,
                relay_id: count_i64(row.relayid, "spawn template relayid")?,
                string_id: count_i64(row.stringid, "spawn template stringid")?,
                name: row.name.trim_end().to_owned(),
            },
        );
    }
    Ok(templates)
}

/// Applies a [`CreatureSpawnTemplate`]'s per-spawn overrides onto an already-built [`Creature`],
/// mirroring `Creature::CreateFromProto` / `ChooseDisplayId` / `SelectLevel`: each field is
/// overridden only when its sentinel says so (`npcFlags`/`unitFlags` ≠ -1, `faction`/`modelId`/
/// `curHealth`/`curMana` ≠ 0, `equipmentId` ≠ -1).
///
/// `relayId`/`stringId`/`name` are intentionally **not** applied here: upstream the relay only
/// fires when the creature spawns *into the world* (`Map::ScriptsStart(SCRIPT_TYPE_RELAY, …)`,
/// not at data load), `stringId` is a map-script lookup tag rather than a creature field, and the
/// template `name` is a DB-editor descriptor that `CreateFromProto` never copies onto the unit.
///
/// `equipment_templates` is the same map [`build_spawn_creature`] uses, so an overriding
/// `equipmentId` resolves through the identical `creature_equip_template` path; an unknown id
/// clears the slots, matching `LoadEquipment`'s missing-template behaviour.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::CreateFromProto` (the
/// `data->spawnTemplate->…` override block) + `ChooseDisplayId`.
fn apply_spawn_template(
    creature: &mut Creature,
    template: &CreatureSpawnTemplate,
    equipment_templates: &HashMap<u32, [Option<VirtualItem>; 3]>,
    model_infos: &HashMap<u32, CreatureModelInfo>,
) {
    if template.npc_flags != -1 {
        creature.npc_flags = u32::from_ne_bytes(template.npc_flags.to_ne_bytes());
    }
    if template.unit_flags != -1 {
        // Flag columns are bitmasks: reinterpret the low 32 bits, never clamp.
        creature.unit_flags = u32::from_ne_bytes(
            i32::try_from(template.unit_flags)
                .unwrap_or(0)
                .to_ne_bytes(),
        );
    }
    if template.faction != 0 {
        creature.faction = template.faction;
    }
    if template.model_id != 0 {
        // The override model still rolls its paired-gender variant and takes that model's
        // bounding radius / combat reach. upstream: ChooseDisplayId returns the override, which
        // then flows through GetCreatureModelRandomGender like any chosen display.
        let base = model_infos.get(&template.model_id).copied();
        let (display_id, bounding_radius, combat_reach, gender) = resolve_creature_model(
            template.model_id,
            base,
            paired_model(model_infos, base),
            &mut rand::rng(),
        );
        creature.display_id = display_id;
        creature.bounding_radius = bounding_radius;
        creature.combat_reach = combat_reach;
        creature.gender = gender;
    }
    if template.equipment_id != -1 {
        // 0 means "no equipment" (clear the slots); a positive id loads that equip template.
        creature.equipment = u32::try_from(template.equipment_id)
            .ok()
            .filter(|&id| id != 0)
            .and_then(|id| equipment_templates.get(&id))
            .copied()
            .unwrap_or_default();
    }
    if template.cur_health > 0 {
        // SelectLevel already set max health from the level; SetHealth only moves current health
        // and clamps to the max. upstream: `SetHealth(curHealth)`.
        creature.health = template.cur_health.min(creature.max_health);
    }
    // curMana overrides current mana for a mana-using creature (clamped to the level-derived max);
    // a 0-max-mana creature stays manaless. upstream: `SetPower(POWER_MANA, curMana)`.
    if template.cur_mana > 0 && creature.max_mana > 0 {
        creature.mana = template.cur_mana.min(creature.max_mana);
    }
    // The spawn's script-match tag. upstream: `SetStringId(data->spawnTemplate->stringId, true)`.
    creature.spawn_string_id = template.string_id;
    // The spawn flags: run as the default walk mode (re-applied every life, see
    // [`Creature::spawn_runs`]), hover, and fly without gravity.
    // upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:446-452)
    creature.spawn_runs = template.spawn_flags & SPAWN_FLAG_RUN_ON_SPAWN != 0;
    if template.spawn_flags & SPAWN_FLAG_HOVER != 0 {
        creature.hover = true;
    }
    if template.spawn_flags & SPAWN_FLAG_DISABLE_GRAVITY != 0 {
        creature.levitating = true;
    }
}

/// `SPAWN_FLAG_RUN_ON_SPAWN`. upstream: Creature.h `CreatureSpawnTemplate::IsRunning`.
const SPAWN_FLAG_RUN_ON_SPAWN: u32 = 0x01;
/// `SPAWN_FLAG_HOVER`. upstream: Creature.h `CreatureSpawnTemplate::IsHovering`.
const SPAWN_FLAG_HOVER: u32 = 0x02;
/// `SPAWN_FLAG_DISABLE_GRAVITY`. upstream: Creature.h `CreatureSpawnTemplate::IsGravityDisabled`.
const SPAWN_FLAG_DISABLE_GRAVITY: u32 = 0x04;

/// One row of the creature spawn loader — a `creature` spawn joined to its `creature_template`.
/// The vanilla content schema and the plugin schema both `query_as!` into this shape (so a plugin
/// spawn loads exactly like a content spawn), then [`build_spawn_creature`] folds it to a
/// [`Creature`]. Field names mirror the query's output columns 1:1.
struct SpawnRow {
    guid: i64,
    id: i32,
    name: String,
    position_x: f32,
    position_y: f32,
    position_z: f32,
    orientation: f32,
    spawndist: f32,
    movementtype: i16,
    spawntimesecsmin: i64,
    minlevel: i16,
    maxlevel: i16,
    minlevelhealth: i64,
    minlevelmana: i64,
    faction: i32,
    family: i16,
    displayid1: i32,
    displayid2: i32,
    displayid3: i32,
    displayid4: i32,
    displayidprobability1: i32,
    displayidprobability2: i32,
    displayidprobability3: i32,
    displayidprobability4: i32,
    scale: f32,
    healthmultiplier: f32,
    powermultiplier: f32,
    minmeleedmg: f32,
    maxmeleedmg: f32,
    minrangeddmg: f32,
    maxrangeddmg: f32,
    meleebaseattacktime: i64,
    rangedbaseattacktime: i64,
    unitclass: i16,
    npcflags: i64,
    scriptname: String,
    spelllist: i32,
    unitflags: i64,
    dynamicflags: i64,
    armor: i32,
    rank: i16,
    pursuit: i64,
    leash: i64,
    resistanceholy: i16,
    resistancefire: i16,
    resistancenature: i16,
    resistancefrost: i16,
    resistanceshadow: i16,
    resistancearcane: i16,
    damageschool: i16,
    lootid: i32,
    minlootgold: i32,
    maxlootgold: i32,
    equipmenttemplateid: i32,
    extraflags: i64,
    civilian: i16,
    racialleader: i16,
    regeneratestats: i16,
    creaturetypeflags: i64,
    creaturetype: i16,
    experiencemultiplier: f32,
    staticflags1: i64,
    staticflags2: i64,
    staticflags3: i64,
    staticflags4: i64,
    gossipmenuid: i32,
    trainertype: i16,
    trainerclass: i16,
    trainerrace: i16,
    trainertemplateid: i32,
    trainerspell: i32,
    vendortemplateid: i32,
    pickpocketlootid: i32,
    skinninglootid: i32,
    damagemultiplier: f32,
    damagevariance: f32,
    armormultiplier: f32,
    strengthmultiplier: f32,
    /// `creature_spawn_data.id` — the `creature_spawn_data_template` entry whose per-spawn
    /// overrides apply, or `0` (the generic null template) when the spawn has no `creature_spawn_data`
    /// row. upstream: the `creature_spawn_data.id` join in `ObjectMgr::LoadCreatures`.
    spawn_template_entry: i64,
}

/// Folds one [`SpawnRow`] into a live [`Creature`]: rolls the display model, selects the spawn
/// level, resolves stats/vitals from the class-level table (with the legacy-template fallback),
/// applies per-rank rate scaling, and attaches the spawn's addon + equipment. The addon/equipment
/// maps are looked up by guid/entry, so a plugin spawn (whose ids never appear in the content maps)
/// naturally gets no addon and default equipment.
///
/// upstream: `Creature::Create` / `SelectLevel` / `ChooseDisplayId` / `UpdateMaxHealth`.
///
/// # Errors
/// Returns [`LoadError`] if a stored value is out of range.
/// The map-wide context [`build_spawn_creature`] threads onto every spawn row: the addon/equipment
/// lookups, the class-level stat table, the model-info table, the per-rank rates, and the map id.
struct SpawnContext<'ctx> {
    map: u32,
    addons_by_guid: &'ctx HashMap<u32, CreatureAddon>,
    addons_by_entry: &'ctx HashMap<u32, CreatureAddon>,
    equipment_templates: &'ctx HashMap<u32, [Option<VirtualItem>; 3]>,
    class_stats_map: &'ctx ClassLevelStatStore,
    model_infos: &'ctx HashMap<u32, CreatureModelInfo>,
    spawn_templates: &'ctx HashMap<u32, CreatureSpawnTemplate>,
    rates: &'ctx crate::config::CreatureRates,
    /// `CreatureDisplayInfo.dbc` scales, to size a creature whose template scale is 0.
    dbc: Option<&'ctx Dbc>,
}

#[expect(
    clippy::too_many_lines,
    reason = "one row-to-creature mapping; length is column count"
)]
fn build_spawn_creature(row: &SpawnRow, ctx: &SpawnContext<'_>) -> Result<Creature, LoadError> {
    let entry = count(row.id, "creature id")?;
    let counter = count_i64(row.guid, "creature guid")?;
    // Roll the display model from the template's four weighted slots, then 50% gender-swap
    // it and take its bounding radius / combat reach. upstream: Creature::ChooseDisplayId +
    // ObjectMgr::GetCreatureModelRandomGender.
    let rolled = choose_display_id(
        [
            (
                count(row.displayid1, "displayid1")?,
                count(row.displayidprobability1, "displayidprobability1")?,
            ),
            (
                count(row.displayid2, "displayid2")?,
                count(row.displayidprobability2, "displayidprobability2")?,
            ),
            (
                count(row.displayid3, "displayid3")?,
                count(row.displayidprobability3, "displayidprobability3")?,
            ),
            (
                count(row.displayid4, "displayid4")?,
                count(row.displayidprobability4, "displayidprobability4")?,
            ),
        ],
        &mut rand::rng(),
    );
    let base = ctx.model_infos.get(&rolled).copied();
    let (display_id, bounding_radius, combat_reach, gender) = resolve_creature_model(
        rolled,
        base,
        paired_model(ctx.model_infos, base),
        &mut rand::rng(),
    );
    // Roll the spawn level in [minlevel, maxlevel]; every level-keyed stat keys off it.
    // upstream: Creature::SelectLevel — `urand(minlevel, maxlevel)`.
    let level = select_creature_level(row.minlevel, row.maxlevel, &mut rand::rng());
    // The per-spawn addon row wins over the per-entry one.
    // upstream: Creature::GetCreatureAddon.
    let addon = ctx
        .addons_by_guid
        .get(&counter)
        .or_else(|| ctx.addons_by_entry.get(&entry))
        .cloned();
    let equipment = count(row.equipmenttemplateid, "equipmenttemplateid")
        .ok()
        .and_then(|id| ctx.equipment_templates.get(&id))
        .copied()
        .unwrap_or_default();
    let attack_time = count_i64(row.meleebaseattacktime, "meleebaseattacktime")?;
    let class_stats = ctx.class_stats_map.get(&(level, row.unitclass)).copied();
    let (intellect, spirit, agility) = resolve_creature_attributes(class_stats);
    let class_level_damage =
        uses_class_level_damage(class_stats, row.damagemultiplier, row.armormultiplier);
    let (min_damage, max_damage, strength) = resolve_creature_stats(
        class_stats,
        row.minmeleedmg,
        row.maxmeleedmg,
        row.damagemultiplier,
        row.damagevariance,
        row.armormultiplier,
        row.strengthmultiplier,
    );
    // Health/mana/armor: class-level path with the legacy-template fallback. Zero-health
    // templates (visual swarms) still stand at 1 hp.
    // upstream: Creature::SelectLevel / UpdateMaxHealth.
    let (health, mana, armor) = resolve_creature_vitals(
        class_stats,
        count_i64(row.minlevelhealth, "minlevelhealth")?,
        count_i64(row.minlevelmana, "minlevelmana")?,
        count(row.armor, "armor")?,
        row.healthmultiplier,
        row.powermultiplier,
        row.armormultiplier,
    );
    // upstream: `Rate.Creature.<rank>.{HP,Damage}` scale a creature's vitals/melee by rank, inside
    // `Creature::SelectLevel` — so every construction path gets them, not just this one.
    let rank = byte(row.rank, "rank")?;
    let (health, min_damage, max_damage) = super::creature_stats::apply_creature_rank_rates(
        ctx.rates, rank, false, health, min_damage, max_damage,
    );
    let base_attack_power = super::creature_stats::resolve_creature_base_attack_power(
        class_stats,
        row.damagemultiplier,
        row.armormultiplier,
        ctx.rates,
        rank,
        false,
    );
    let (min_ranged_damage, max_ranged_damage, base_ranged_attack_power) =
        super::creature_stats::resolve_creature_ranged(
            class_stats,
            row.minrangeddmg,
            row.maxrangeddmg,
            row.damagemultiplier,
            row.damagevariance,
            row.armormultiplier,
            ctx.rates,
            rank,
            false,
        );
    let mut creature = Creature {
        // A creature's guid encodes its template entry (the client reads the entry from the
        // guid to know which `creature_template` to query — without it, units show "Unknown").
        guid: ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, counter),
        entry,
        // `name` is a fixed-width char(n) column; trim the padding.
        name: row.name.trim_end().to_owned(),
        position: Position {
            map: ctx.map,
            zone: 0,
            x: row.position_x,
            y: row.position_y,
            z: row.position_z,
            orientation: row.orientation,
        },
        level: byte(level, "level")?,
        health,
        max_health: health,
        faction: count(row.faction, "faction")?,
        family: count(i32::from(row.family), "family")?,
        display_id,
        // A zero stored scale means "use the model's CreatureDisplayInfo.dbc scale".
        scale: resolve_creature_scale(row.scale, display_id, ctx.dbc),
        movement_type: byte(row.movementtype, "movementtype")?,
        wander_distance: row.spawndist,
        min_damage,
        max_damage,
        base_attack_power,
        min_ranged_damage,
        max_ranged_damage,
        base_ranged_attack_power,
        attack_time_ms: attack_time,
        ranged_attack_time_ms: count_i64(row.rangedbaseattacktime, "rangedbaseattacktime")?,
        pursuit_ms: count_i64(row.pursuit, "pursuit")?,
        leash: count_i64(row.leash, "leash")?,
        respawn_secs: count_i64(row.spawntimesecsmin, "spawntimesecsmin")?,
        rank,
        damage_multiplier: row.damagemultiplier,
        unit_class: byte(row.unitclass, "unitclass")?,
        // The class default; a hunter pet is switched to focus at tame time, as upstream's
        // `Pet::CreateBaseAtCreature` does. upstream: `Creature::CreateFromProto`'s `SetPowerType`.
        power_type: super::default_power_type(byte(row.unitclass, "unitclass")?),
        mana,
        max_mana: mana,
        strength,
        intellect,
        spirit,
        agility,
        class_level_damage,
        npc_flags: count_i64(row.npcflags, "npcflags")?,
        script_name: row.scriptname.trim_end().to_owned(),
        spell_list_id: count(row.spelllist, "spelllist")?,
        spawn_string_id: 0,
        spawn_runs: false,
        // Flag columns are bitmasks: reinterpret, never clamp.
        unit_flags: u32::from_ne_bytes(i32::try_from(row.unitflags).unwrap_or(0).to_ne_bytes()),
        dynamic_flags: count_i64(row.dynamicflags, "dynamicflags")?,
        armor,
        loot_id: count(row.lootid, "lootid")?,
        min_gold: count(row.minlootgold, "minlootgold")?,
        max_gold: count(row.maxlootgold, "maxlootgold")?,
        bounding_radius,
        combat_reach,
        gender,
        // upstream: CREATURE_EXTRA_FLAG_DUAL_WIELD_FORCED.
        dual_wields: row.extraflags & 0x0080_0000 != 0,
        extra_flags: u32::try_from(row.extraflags).unwrap_or(0),
        regenerates_health: regenerates_health(row.regeneratestats, row.creaturetypeflags),
        regenerates_power: row.regeneratestats & 0x8 != 0,
        regenerates_power_in_combat: row.regeneratestats & 0x4 != 0,
        invisible: row.extraflags & 0x0080 != 0,
        binds_instance: row.extraflags & 0x1 != 0,
        civilian: row.civilian != 0,
        guard: row.extraflags & 0x0400 != 0,
        // upstream: CREATURE_EXTRA_FLAG_ACTIVE (0x1000) — ObjectMgr::LoadActiveEntities force-loads
        // this spawn's grid at map creation.
        active: row.extraflags & 0x1000 != 0,
        racial_leader: row.racialleader != 0,
        type_flags: u32::try_from(row.creaturetypeflags).unwrap_or(0),
        gossip_menu_id: row.gossipmenuid.unsigned_abs(),
        override_gossip_menu_id: None,
        trainer_type: u8::try_from(row.trainertype).unwrap_or(0),
        trainer_class: u8::try_from(row.trainerclass).unwrap_or(0),
        trainer_race: u8::try_from(row.trainerrace).unwrap_or(0),
        trainer_template: row.trainertemplateid.unsigned_abs(),
        trainer_spell: row.trainerspell.unsigned_abs(),
        vendor_template: row.vendortemplateid.unsigned_abs(),
        pickpocket_loot_id: row.pickpocketlootid.unsigned_abs(),
        skinning_loot_id: row.skinninglootid.unsigned_abs(),
        resistances: [
            row.resistanceholy.into(),
            row.resistancefire.into(),
            row.resistancenature.into(),
            row.resistancefrost.into(),
            row.resistanceshadow.into(),
            row.resistancearcane.into(),
        ],
        // upstream: Creature::Create's SetMeleeDamageSchool(SpellSchools(cinfo->DamageSchool)).
        damage_school: melee_damage_school(row.damageschool),
        creature_type: byte(row.creaturetype, "creaturetype")?,
        experience_multiplier: row.experiencemultiplier,
        grants_no_xp: row.staticflags1 & 0x2 != 0,
        static_flags: static_flags_array(
            row.staticflags1,
            row.staticflags2,
            row.staticflags3,
            row.staticflags4,
        ),
        tapper: None,
        damage_by_others: 0,
        entry_defaults: crate::entities::EntryDefaults::default(),
        addon,
        stand_state: 0,
        vis_flags: 0,
        sheath_state: None,
        emote_state: None,
        hover: false,
        levitating: false,
        equipment,
    };
    // Apply the per-spawn `creature_spawn_data_template` overrides, if this spawn references one
    // (entry 0 is the generic null template, which overrides nothing). upstream:
    // `Creature::CreateFromProto` reading `data->spawnTemplate`.
    if let Some(template) = count_i64(row.spawn_template_entry, "spawn template entry")
        .ok()
        .filter(|&entry| entry != 0)
        .and_then(|entry| ctx.spawn_templates.get(&entry))
    {
        apply_spawn_template(
            &mut creature,
            template,
            ctx.equipment_templates,
            ctx.model_infos,
        );
    }
    creature.capture_entry_defaults();
    Ok(creature)
}

/// Loads all creature spawns on `map` as live [`Creature`] entities, resolving display id, level,
/// faction, health, addons, and equipment from the template tables. Plugin-authored spawns (the
/// dedicated `plugins` schema) load alongside the vanilla content via a second query into the same
/// [`SpawnRow`] shape, so a content re-import never disturbs mod spawns.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
#[expect(
    clippy::too_many_lines,
    reason = "two near-identical loader queries (vanilla + plugins)"
)]
pub async fn load_creatures(
    pool: &PgPool,
    map: u32,
    only_guid: Option<i64>,
    chosen: &[(i64, i32)],
    rates: &crate::config::CreatureRates,
    team: Option<crate::bg_wsg::Team>,
    dbc: Option<&Dbc>,
) -> Result<Vec<Creature>, LoadError> {
    let (chosen_guids, chosen_entries): (Vec<i64>, Vec<i32>) = chosen.iter().copied().unzip();
    // A `creature_conditional_spawn` row (`creature.id = 0`) resolves to the controlling team's
    // entry; `TEAM_NONE` (no team decided yet) leaves both flags false → the conditional column is
    // NULL and the row is skipped, mirroring `GetCreatureConditionalSpawnEntry` returning 0.
    // upstream: `ObjectMgr::LoadCreatures` (entry == 0 → conditional spawn) + that resolver.
    let team_alliance = team == Some(crate::bg_wsg::Team::Alliance);
    let team_horde = team == Some(crate::bg_wsg::Team::Horde);
    let map_id = i32::try_from(map).map_err(|source| LoadError::OutOfRange {
        field: "map",
        value: i64::from(map),
        source,
    })?;
    let (addons_by_guid, addons_by_entry) = load_creature_addons(pool, map_id, only_guid).await?;
    let equipment_templates = load_creature_equipment(pool).await?;
    // The creature spawn table stores coordinates as NUMERIC; cast to real for the wire's f32.
    let mut rows = sqlx::query_as!(
        SpawnRow,
        // The template joins `plugins.creature_template_all` (vanilla ⋃ plugin templates) so a
        // GM-spawned (`.npc add`) vanilla.creature row that references a plugin-registered entry
        // resolves. The view drops every column's NOT NULL, so each `t.<col>` carries an explicit
        // `!` override — sound here because every `SpawnRow` field is non-`Option` and both base
        // tables share the same NOT NULL constraints.
        r#"SELECT c.guid, COALESCE(chosen.entry, NULLIF(c.id, 0), ccs.entry, se.entry) AS "id!", t.name AS "name!",
                  c.position_x::real AS "position_x!", c.position_y::real AS "position_y!",
                  c.position_z::real AS "position_z!", c.orientation::real AS "orientation!",
                  c.spawndist::real AS "spawndist!", c.movementtype, c.spawntimesecsmin,
                  t.minlevel AS "minlevel!", t.maxlevel AS "maxlevel!", t.minlevelhealth AS "minlevelhealth!", t.minlevelmana AS "minlevelmana!", t.faction AS "faction!", t.family AS "family!",
                  t.displayid1 AS "displayid1!", t.displayid2 AS "displayid2!", t.displayid3 AS "displayid3!", t.displayid4 AS "displayid4!",
                  t.displayidprobability1 AS "displayidprobability1!", t.displayidprobability2 AS "displayidprobability2!", t.displayidprobability3 AS "displayidprobability3!", t.displayidprobability4 AS "displayidprobability4!",
                  t.scale AS "scale!",
                  t.healthmultiplier::real AS "healthmultiplier!",
                  t.powermultiplier::real AS "powermultiplier!",
                  t.minmeleedmg::real AS "minmeleedmg!", t.maxmeleedmg::real AS "maxmeleedmg!",
                  t.minrangeddmg::real AS "minrangeddmg!", t.maxrangeddmg::real AS "maxrangeddmg!",
                  t.meleebaseattacktime AS "meleebaseattacktime!", t.rangedbaseattacktime AS "rangedbaseattacktime!", t.unitclass AS "unitclass!", t.npcflags AS "npcflags!", t.scriptname AS "scriptname!",
                  t.spelllist AS "spelllist!",
                  t.unitflags AS "unitflags!", t.dynamicflags AS "dynamicflags!", t.armor AS "armor!", t.rank AS "rank!", t.pursuit AS "pursuit!", t.leash AS "leash!",
                  t.resistanceholy AS "resistanceholy!", t.resistancefire AS "resistancefire!", t.resistancenature AS "resistancenature!",
                  t.resistancefrost AS "resistancefrost!", t.resistanceshadow AS "resistanceshadow!", t.resistancearcane AS "resistancearcane!",
                  t.damageschool AS "damageschool!",
                  t.lootid AS "lootid!", t.minlootgold AS "minlootgold!", t.maxlootgold AS "maxlootgold!", t.equipmenttemplateid AS "equipmenttemplateid!", t.extraflags AS "extraflags!", t.civilian AS "civilian!", t.racialleader AS "racialleader!",
                  t.regeneratestats AS "regeneratestats!", t.creaturetypeflags AS "creaturetypeflags!",
                  t.creaturetype AS "creaturetype!", t.experiencemultiplier::real AS "experiencemultiplier!",
                  t.staticflags1 AS "staticflags1!", t.staticflags2 AS "staticflags2!", t.staticflags3 AS "staticflags3!", t.staticflags4 AS "staticflags4!",
                  t.gossipmenuid AS "gossipmenuid!", t.trainertype AS "trainertype!", t.trainerclass AS "trainerclass!", t.trainerrace AS "trainerrace!", t.trainertemplateid AS "trainertemplateid!", t.trainerspell AS "trainerspell!",
                  t.vendortemplateid AS "vendortemplateid!", t.pickpocketlootid AS "pickpocketlootid!", t.skinninglootid AS "skinninglootid!",
                  t.damagemultiplier::real AS "damagemultiplier!",
                  t.damagevariance::real AS "damagevariance!",
                  t.armormultiplier::real AS "armormultiplier!",
                  t.strengthmultiplier::real AS "strengthmultiplier!",
                  COALESCE(sd.id, 0) AS "spawn_template_entry!"
           FROM vanilla.creature c
           LEFT JOIN vanilla.creature_spawn_entry se ON c.id = 0 AND se.guid = c.guid
           LEFT JOIN vanilla.creature_spawn_data sd ON sd.guid = c.guid
           LEFT JOIN LATERAL (
             SELECT NULLIF(CASE WHEN $5 THEN cs.entryalliance
                                WHEN $6 THEN cs.entryhorde
                                ELSE 0 END, 0) AS entry
             FROM vanilla.creature_conditional_spawn cs
             WHERE c.id = 0 AND cs.guid = c.guid
           ) ccs ON true
           LEFT JOIN unnest($3::int8[], $4::int4[]) AS chosen(guid, entry)
             ON chosen.guid = c.guid
           JOIN plugins.creature_template_all t
             ON t.entry = COALESCE(chosen.entry, NULLIF(c.id, 0), ccs.entry, se.entry)
           WHERE c.map = $1 AND ($2::int8 IS NULL OR c.guid = $2)
             AND (cardinality($3::int8[]) = 0 OR chosen.guid IS NOT NULL)"#,
        map_id,
        only_guid,
        &chosen_guids,
        &chosen_entries,
        team_alliance,
        team_horde,
    )
    .fetch_all(pool)
    .await?;
    // Plugin-authored spawns live in the dedicated `plugins` schema and load alongside the vanilla
    // content (so a content re-import never disturbs mods). They are plain spawns — no random-entry
    // (`creature_spawn_entry`) and no spawn-group `chosen` pairs — so they join straight on `c.id`,
    // and are skipped entirely in chosen-pairs mode (a spawn-group load of specific content guids).
    if chosen.is_empty() {
        let plugin_rows = sqlx::query_as!(
            SpawnRow,
            r#"SELECT c.guid, c.id AS "id!", t.name,
                      c.position_x::real AS "position_x!", c.position_y::real AS "position_y!",
                      c.position_z::real AS "position_z!", c.orientation::real AS "orientation!",
                      c.spawndist::real AS "spawndist!", c.movementtype, c.spawntimesecsmin,
                      t.minlevel, t.maxlevel, t.minlevelhealth, t.minlevelmana, t.faction, t.family,
                      t.displayid1, t.displayid2, t.displayid3, t.displayid4,
                      t.displayidprobability1, t.displayidprobability2, t.displayidprobability3, t.displayidprobability4,
                      t.scale,
                      t.healthmultiplier::real AS "healthmultiplier!",
                      t.powermultiplier::real AS "powermultiplier!",
                      t.minmeleedmg::real AS "minmeleedmg!", t.maxmeleedmg::real AS "maxmeleedmg!",
                  t.minrangeddmg::real AS "minrangeddmg!", t.maxrangeddmg::real AS "maxrangeddmg!",
                      t.meleebaseattacktime, t.rangedbaseattacktime, t.unitclass, t.npcflags, t.scriptname,
                      t.spelllist,
                      t.unitflags, t.dynamicflags, t.armor, t.rank, t.pursuit, t.leash,
                      t.resistanceholy, t.resistancefire, t.resistancenature,
                      t.resistancefrost, t.resistanceshadow, t.resistancearcane,
                      t.damageschool,
                      t.lootid, t.minlootgold, t.maxlootgold, t.equipmenttemplateid, t.extraflags, t.civilian, t.racialleader,
                      t.regeneratestats, t.creaturetypeflags,
                      t.creaturetype, t.experiencemultiplier::real AS "experiencemultiplier!",
                      t.staticflags1, t.staticflags2, t.staticflags3, t.staticflags4,
                      t.gossipmenuid, t.trainertype, t.trainerclass, t.trainerrace, t.trainertemplateid, t.trainerspell,
                      t.vendortemplateid, t.pickpocketlootid, t.skinninglootid,
                      t.damagemultiplier::real AS "damagemultiplier!",
                      t.damagevariance::real AS "damagevariance!",
                      t.armormultiplier::real AS "armormultiplier!",
                      t.strengthmultiplier::real AS "strengthmultiplier!",
                      0::int8 AS "spawn_template_entry!"
               FROM plugins.creature c
               JOIN plugins.creature_template t ON t.entry = c.id
               WHERE c.map = $1 AND ($2::int8 IS NULL OR c.guid = $2)"#,
            map_id,
            only_guid,
        )
        .fetch_all(pool)
        .await?;
        rows.extend(plugin_rows);
    }
    let class_stats_map = load_class_level_stats(pool).await?;
    let model_infos = load_creature_model_infos(pool).await?;
    let spawn_templates = load_creature_spawn_templates(pool).await?;
    let ctx = SpawnContext {
        map,
        addons_by_guid: &addons_by_guid,
        addons_by_entry: &addons_by_entry,
        equipment_templates: &equipment_templates,
        class_stats_map: &class_stats_map,
        model_infos: &model_infos,
        spawn_templates: &spawn_templates,
        rates,
        dbc,
    };

    rows.iter()
        .map(|row| build_spawn_creature(row, &ctx))
        .collect()
}

/// Loads the event-time entry-swap variants for `map`: for every `game_event_creature_data` row
/// with a replacement entry, the spawn rebuilt from that entry's template (same spawn point),
/// keyed by `(spawn counter, event)`. Swapped in and out as the event flips.
///
/// upstream: `Creature::UpdateEntry` with `GameEventCreatureData` (the swap takes the new
/// entry's template stats, addon, and default equipment).
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value is out of range.
#[expect(
    clippy::too_many_lines,
    reason = "one row-to-creature mapping; length is column count"
)]
pub async fn load_event_creature_variants(
    pool: &PgPool,
    map: u32,
    dbc: Option<&Dbc>,
    rates: &crate::config::CreatureRates,
) -> Result<HashMap<(u32, u16), Creature>, LoadError> {
    let map_id = i32::try_from(map).map_err(|source| LoadError::OutOfRange {
        field: "map",
        value: i64::from(map),
        source,
    })?;
    let (_, addons_by_entry) = load_creature_addons(pool, map_id, None).await?;
    let equipment_templates = load_creature_equipment(pool).await?;
    let rows = sqlx::query!(
        // Vanilla-only on purpose: the swap-to entry comes from `game_event_creature_data`, vanilla
        // content with no plugin mirror, so `d.entry_id` can never name a plugin-registered
        // template. The union view would cost ~50 `!` overrides here and buy nothing.
        // ast-grep-ignore: creature-template-reads-the-union-view
        r#"SELECT c.guid, d.event, d.entry_id AS "id!", t.name,
                  c.position_x::real AS "position_x!", c.position_y::real AS "position_y!",
                  c.position_z::real AS "position_z!", c.orientation::real AS "orientation!",
                  c.spawndist::real AS "spawndist!", c.movementtype, c.spawntimesecsmin,
                  t.minlevel, t.maxlevel, t.minlevelhealth, t.minlevelmana, t.faction, t.family,
                  t.displayid1, t.displayid2, t.displayid3, t.displayid4,
                  t.displayidprobability1, t.displayidprobability2, t.displayidprobability3, t.displayidprobability4,
                  t.scale,
                  t.healthmultiplier::real AS "healthmultiplier!",
                  t.powermultiplier::real AS "powermultiplier!",
                  t.minmeleedmg::real AS "minmeleedmg!", t.maxmeleedmg::real AS "maxmeleedmg!",
                  t.minrangeddmg::real AS "minrangeddmg!", t.maxrangeddmg::real AS "maxrangeddmg!",
                  t.meleebaseattacktime, t.rangedbaseattacktime, t.unitclass, t.npcflags, t.scriptname,
                  t.spelllist,
                  t.unitflags, t.dynamicflags, t.armor, t.rank, t.pursuit, t.leash,
                  t.resistanceholy, t.resistancefire, t.resistancenature,
                  t.resistancefrost, t.resistanceshadow, t.resistancearcane,
                  t.damageschool,
                  t.lootid, t.minlootgold, t.maxlootgold, t.equipmenttemplateid, t.extraflags, t.civilian, t.racialleader,
                  t.regeneratestats, t.creaturetypeflags,
                  t.creaturetype, t.experiencemultiplier::real AS "experiencemultiplier!",
                  t.staticflags1, t.staticflags2, t.staticflags3, t.staticflags4,
                  t.gossipmenuid, t.trainertype, t.trainerclass, t.trainerrace, t.trainertemplateid, t.trainerspell,
                  t.vendortemplateid, t.pickpocketlootid, t.skinninglootid,
                  t.damagemultiplier::real AS "damagemultiplier!",
                  t.damagevariance::real AS "damagevariance!",
                  t.armormultiplier::real AS "armormultiplier!",
                  t.strengthmultiplier::real AS "strengthmultiplier!"
           FROM vanilla.creature c
           JOIN vanilla.game_event_creature_data d ON d.guid = c.guid AND d.entry_id <> 0
           JOIN vanilla.creature_template t ON t.entry = d.entry_id
           WHERE c.map = $1"#,
        map_id,
    )
    .fetch_all(pool)
    .await?;
    let class_stats_map = load_class_level_stats(pool).await?;
    let model_infos = load_creature_model_infos(pool).await?;

    rows.into_iter()
        .map(|row| {
            let entry = count(row.id, "event variant entry")?;
            let counter = count_i64(row.guid, "creature guid")?;
            // Roll the display model from the template's four weighted slots, then 50% gender-swap
            // it and take its bounding radius / combat reach. upstream: Creature::ChooseDisplayId +
            // ObjectMgr::GetCreatureModelRandomGender.
            let rolled = choose_display_id(
                [
                    (
                        count(row.displayid1, "displayid1")?,
                        count(row.displayidprobability1, "displayidprobability1")?,
                    ),
                    (
                        count(row.displayid2, "displayid2")?,
                        count(row.displayidprobability2, "displayidprobability2")?,
                    ),
                    (
                        count(row.displayid3, "displayid3")?,
                        count(row.displayidprobability3, "displayidprobability3")?,
                    ),
                    (
                        count(row.displayid4, "displayid4")?,
                        count(row.displayidprobability4, "displayidprobability4")?,
                    ),
                ],
                &mut rand::rng(),
            );
            let base = model_infos.get(&rolled).copied();
            let (display_id, bounding_radius, combat_reach, gender) = resolve_creature_model(
                rolled,
                base,
                paired_model(&model_infos, base),
                &mut rand::rng(),
            );
            // Roll the spawn level in [minlevel, maxlevel]; every level-keyed stat keys off it.
            // upstream: Creature::SelectLevel — `urand(minlevel, maxlevel)`.
            let level = select_creature_level(row.minlevel, row.maxlevel, &mut rand::rng());
            let event = u16::try_from(row.event).map_err(|source| LoadError::OutOfRange {
                field: "event id",
                value: i64::from(row.event),
                source,
            })?;
            let addon = addons_by_entry.get(&entry).cloned();
            let equipment = count(row.equipmenttemplateid, "equipmenttemplateid")
                .ok()
                .and_then(|id| equipment_templates.get(&id))
                .copied()
                .unwrap_or_default();
            let attack_time = count_i64(row.meleebaseattacktime, "meleebaseattacktime")?;
            let class_stats = class_stats_map.get(&(level, row.unitclass)).copied();
            let (intellect, spirit, agility) = resolve_creature_attributes(class_stats);
            let class_level_damage =
                uses_class_level_damage(class_stats, row.damagemultiplier, row.armormultiplier);
            let (min_damage, max_damage, strength) = resolve_creature_stats(
                class_stats,
                row.minmeleedmg,
                row.maxmeleedmg,
                row.damagemultiplier,
                row.damagevariance,
                row.armormultiplier,
                row.strengthmultiplier,
            );
            // Health/mana/armor: class-level path with the legacy-template fallback. Zero-health
            // templates (visual swarms) still stand at 1 hp.
            // upstream: Creature::SelectLevel / UpdateMaxHealth.
            let (health, mana, armor) = resolve_creature_vitals(
                class_stats,
                count_i64(row.minlevelhealth, "minlevelhealth")?,
                count_i64(row.minlevelmana, "minlevelmana")?,
                count(row.armor, "armor")?,
                row.healthmultiplier,
                row.powermultiplier,
                row.armormultiplier,
            );
            // The same `SelectLevel` rank scaling the ordinary spawn loader applies. An event
            // entry-swap builds a whole creature from a different template, so skipping it here
            // gave 156 live variants — 53 of them elite or better — unscaled stats.
            let (health, min_damage, max_damage) = super::creature_stats::apply_creature_rank_rates(
                rates,
                byte(row.rank, "rank")?,
                false,
                health,
                min_damage,
                max_damage,
            );
            let base_attack_power = super::creature_stats::resolve_creature_base_attack_power(
                class_stats,
                row.damagemultiplier,
                row.armormultiplier,
                rates,
                byte(row.rank, "rank")?,
                false,
            );
            let (min_ranged_damage, max_ranged_damage, base_ranged_attack_power) =
                super::creature_stats::resolve_creature_ranged(
                    class_stats,
                    row.minrangeddmg,
                    row.maxrangeddmg,
                    row.damagemultiplier,
                    row.damagevariance,
                    row.armormultiplier,
                    rates,
                    byte(row.rank, "rank")?,
                    false,
                );
            Ok((
                (counter, event),
                Creature::with_captured_defaults(Creature {
                    guid: ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, counter),
                    entry,
                    name: row.name.trim_end().to_owned(),
                    position: Position {
                        map,
                        zone: 0,
                        x: row.position_x,
                        y: row.position_y,
                        z: row.position_z,
                        orientation: row.orientation,
                    },
                    level: byte(level, "level")?,
                    health,
                    max_health: health,
                    faction: count(row.faction, "faction")?,
                    family: count(i32::from(row.family), "family")?,
                    display_id,
                    // Same zero-scale rule as the spawn loader.
                    scale: resolve_creature_scale(row.scale, display_id, dbc),
                    movement_type: byte(row.movementtype, "movementtype")?,
                    wander_distance: row.spawndist,
                    min_damage,
                    max_damage,
                    base_attack_power,
                    min_ranged_damage,
                    max_ranged_damage,
                    base_ranged_attack_power,
                    attack_time_ms: attack_time,
                    ranged_attack_time_ms: count_i64(
                        row.rangedbaseattacktime,
                        "rangedbaseattacktime",
                    )?,
                    pursuit_ms: count_i64(row.pursuit, "pursuit")?,
                    leash: count_i64(row.leash, "leash")?,
                    respawn_secs: count_i64(row.spawntimesecsmin, "spawntimesecsmin")?,
                    rank: byte(row.rank, "rank")?,
                    damage_multiplier: row.damagemultiplier,
                    unit_class: byte(row.unitclass, "unitclass")?,
                    power_type: super::default_power_type(byte(row.unitclass, "unitclass")?),
                    mana,
                    max_mana: mana,
                    strength,
                    intellect,
                    spirit,
                    agility,
                    class_level_damage,
                    npc_flags: count_i64(row.npcflags, "npcflags")?,
                    script_name: row.scriptname.trim_end().to_owned(),
                    spell_list_id: count(row.spelllist, "spelllist")?,
                    spawn_string_id: 0,
                    spawn_runs: false,
                    unit_flags: u32::from_ne_bytes(
                        i32::try_from(row.unitflags).unwrap_or(0).to_ne_bytes(),
                    ),
                    dynamic_flags: count_i64(row.dynamicflags, "dynamicflags")?,
                    armor,
                    loot_id: count(row.lootid, "lootid")?,
                    min_gold: count(row.minlootgold, "minlootgold")?,
                    max_gold: count(row.maxlootgold, "maxlootgold")?,
                    bounding_radius,
                    combat_reach,
                    gender,
                    // upstream: CREATURE_EXTRA_FLAG_DUAL_WIELD_FORCED.
                    dual_wields: row.extraflags & 0x0080_0000 != 0,
                    extra_flags: u32::try_from(row.extraflags).unwrap_or(0),
                    regenerates_health: regenerates_health(
                        row.regeneratestats,
                        row.creaturetypeflags,
                    ),
                    regenerates_power: row.regeneratestats & 0x8 != 0,
                    regenerates_power_in_combat: row.regeneratestats & 0x4 != 0,
                    invisible: row.extraflags & 0x0080 != 0,
                    binds_instance: row.extraflags & 0x1 != 0,
                    civilian: row.civilian != 0,
                    guard: row.extraflags & 0x0400 != 0,
                    // upstream: CREATURE_EXTRA_FLAG_ACTIVE (0x1000).
                    active: row.extraflags & 0x1000 != 0,
                    racial_leader: row.racialleader != 0,
                    type_flags: u32::try_from(row.creaturetypeflags).unwrap_or(0),
                    gossip_menu_id: row.gossipmenuid.unsigned_abs(),
                    override_gossip_menu_id: None,
                    trainer_type: u8::try_from(row.trainertype).unwrap_or(0),
                    trainer_class: u8::try_from(row.trainerclass).unwrap_or(0),
                    trainer_race: u8::try_from(row.trainerrace).unwrap_or(0),
                    trainer_template: row.trainertemplateid.unsigned_abs(),
                    trainer_spell: row.trainerspell.unsigned_abs(),
                    vendor_template: row.vendortemplateid.unsigned_abs(),
                    pickpocket_loot_id: row.pickpocketlootid.unsigned_abs(),
                    skinning_loot_id: row.skinninglootid.unsigned_abs(),
                    resistances: [
                        row.resistanceholy.into(),
                        row.resistancefire.into(),
                        row.resistancenature.into(),
                        row.resistancefrost.into(),
                        row.resistanceshadow.into(),
                        row.resistancearcane.into(),
                    ],
                    // upstream: the entry-swap re-runs Creature::Create's SetMeleeDamageSchool.
                    damage_school: melee_damage_school(row.damageschool),
                    creature_type: byte(row.creaturetype, "creaturetype")?,
                    experience_multiplier: row.experiencemultiplier,
                    grants_no_xp: row.staticflags1 & 0x2 != 0,
                    static_flags: static_flags_array(
                        row.staticflags1,
                        row.staticflags2,
                        row.staticflags3,
                        row.staticflags4,
                    ),
                    tapper: None,
                    damage_by_others: 0,
                    entry_defaults: crate::entities::EntryDefaults::default(),
                    addon,
                    stand_state: 0,
                    vis_flags: 0,
                    sheath_state: None,
                    emote_state: None,
                    hover: false,
                    levitating: false,
                    equipment,
                }),
            ))
        })
        .collect()
}

/// Upstream's "no orientation" sentinel for the three waypoint tables: a stored `100.0` means the
/// node carries no facing.
///
/// The `== 100.0` float compare is upstream's own (`ori == 100.f`) and is correct here because the
/// value round-trips bit-for-bit from a `real` column that literally stores `100` — do not "fix" it
/// to an epsilon compare, which would swallow a genuine facing of 100 radians.
///
/// Non-finite values collapse to `None`, which is a deliberate, argued divergence: upstream logs
/// and normalises coordinates but leaves a `Some(NaN)` orientation in place. A `NaN` facing would
/// poison the wire's `MonsterMoveFacingAngle`, and `IsValidMapCoord`'s `std::optional<float>`
/// overload exists to express exactly this.
///
/// upstream: classic/src/game/MotionGenerators/WaypointManager.cpp:239
/// (`ori == 100.f ? std::nullopt : std::make_optional(ori)`) +
/// classic/src/game/Maps/GridDefines.h:197 `IsValidMapCoord` (the optional overload)
#[expect(
    clippy::float_cmp,
    reason = "upstream's `ori == 100.f` sentinel is an exact stored value, not a computed one"
)]
#[must_use]
pub fn waypoint_orientation(ori: f32) -> Option<f32> {
    if ori == 100.0 || !ori.is_finite() {
        None
    } else {
        Some(ori)
    }
}

/// One patrol path point: position plus the per-point wait and DB-script hook.
///
/// upstream: `WaypointNode` (`creature_movement`/`waypoint_path` rows).
#[derive(Debug, Clone, Copy)]
pub struct Waypoint {
    /// Point position.
    pub x: f32,
    /// Point position.
    pub y: f32,
    /// Point position.
    pub z: f32,
    /// The facing to hold on arrival at this node, or `None` when the row carries upstream's
    /// `100.0` "no orientation" sentinel — the creature then keeps its travel heading.
    ///
    /// **A stored `0.0` is a REAL east-facing, not an absent one**: 21,932 of 53,469
    /// `creature_movement` rows carry a real 0 against 22,020 carrying the sentinel, so a plain
    /// `f32` cannot distinguish them and `Option` is not decoration here.
    ///
    /// Applied only at a node the creature actually STOPS at — see [`crate::motion`]'s waypoint
    /// generator for that gate, which is upstream's and is easy to miss.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointManager.h:40 `WaypointNode::orientation`
    /// (`std::optional<float>`), set at WaypointManager.cpp:239 / :364 / :473.
    pub orientation: Option<f32>,
    /// The path node's `point` id — the `MovementInform(WAYPOINT_MOTION_TYPE, id)` argument a
    /// `CreatureScript` keys its mid-path reactions on (Stitches yells/ambushes by waypoint). The
    /// DB numbers these 1-based per path.
    /// upstream: `WaypointNode::index` reported by `WaypointMovementGenerator::OnArrived`.
    pub point_id: u32,
    /// `dbscripts_on_creature_movement` id fired on arrival (0 = none).
    pub script_id: u32,
    /// Pause at this node before the next leg, in ms. upstream: `creature_movement.WaitTime`
    /// (`WaypointNode::delay` → `Stop(delay)` in `WaypointMovementGenerator::OnArrived`).
    pub wait_ms: u32,
}

/// Loads the waypoint paths for the creatures on `map`, keyed by creature spawn guid, in `point` order.
///
/// Only creatures with a `creature_movement` path appear (the patrollers).
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a guid is out of range.
pub async fn load_waypoints(
    pool: &PgPool,
    map: u32,
) -> Result<HashMap<u32, Vec<Waypoint>>, LoadError> {
    let map_id = i32::try_from(map).map_err(|source| LoadError::OutOfRange {
        field: "map",
        value: i64::from(map),
        source,
    })?;
    // Runtime query (not the cached `query!` set) so widening the SELECT with `orientation` needs
    // no `.sqlx` churn — `cargo sqlx prepare` is banned for this campaign, having once pruned 97
    // tracked entries. Columns are read BY NAME through `try_get`, never positionally: the three
    // coordinates are same-typed neighbours and a positional tuple would bind `y` into `x` with no
    // compile error and no DB error. Same shape as `creature_stats::load_class_level_stats`.
    let rows = sqlx::query(
        "SELECT cm.id, cm.point, cm.scriptid, cm.waittime, cm.orientation::real AS orientation, \
                cm.positionx::real AS x, cm.positiony::real AS y, cm.positionz::real AS z \
         FROM vanilla.creature_movement cm \
         JOIN vanilla.creature c ON c.guid = cm.id \
         WHERE c.map = $1 \
         ORDER BY cm.id, cm.point",
    )
    .bind(map_id)
    .fetch_all(pool)
    .await?;

    let mut paths: HashMap<u32, Vec<Waypoint>> = HashMap::new();
    for row in rows {
        let guid = count_i64(row.try_get::<i64, _>("id")?, "creature_movement id")?;
        let point_id = count_i64(
            i64::from(row.try_get::<i32, _>("point")?),
            "creature_movement point",
        )?;
        paths.entry(guid).or_default().push(Waypoint {
            x: row.try_get("x")?,
            y: row.try_get("y")?,
            z: row.try_get("z")?,
            orientation: waypoint_orientation(row.try_get("orientation")?),
            point_id,
            script_id: row.try_get::<i32, _>("scriptid")?.unsigned_abs(),
            // `waittime` is `bigint` in every one of these tables, so an `i32` decode does not
            // fail on a big value — it fails on EVERY row, taking the whole load with it.
            wait_ms: u32::try_from(row.try_get::<i64, _>("waittime")?.unsigned_abs())
                .unwrap_or(u32::MAX),
        });
    }
    Ok(paths)
}

/// Loads the waypoint paths (`creature_movement_template`), keyed by `(entry, pathid)`, in `point`
/// order. Path id `0` is the default template path an entry walks (the fallback for a creature with
/// no per-guid `creature_movement` row, and the path
/// [`ScriptCtx::walk_movement_template`](crate::world::ScriptCtx::walk_movement_template) starts);
/// higher path ids are scripted alternates a summon can be placed onto (the Emerald dragons' roam
/// patrol on path 1, a Zul'Gurub Bat Rider's bombing run). Mulgore `npc_plains_vision` (2983) walks
/// its 31-point path 0. upstream: `ObjectMgr::LoadCreatureMovement` (`creature_movement_template`,
/// keyed `(Entry, PathId)`).
///
/// # Errors
/// Returns [`LoadError`] if the query fails or an entry/path id is out of range.
pub async fn load_movement_templates(
    pool: &PgPool,
) -> Result<HashMap<(u32, u32), Vec<Waypoint>>, LoadError> {
    // Runtime query, read by column NAME — see [`load_waypoints`] for why.
    let rows = sqlx::query(
        "SELECT entry, pathid, point, scriptid, waittime, orientation::real AS orientation, \
                positionx::real AS x, positiony::real AS y, positionz::real AS z \
         FROM vanilla.creature_movement_template \
         ORDER BY entry, pathid, point",
    )
    .fetch_all(pool)
    .await?;

    let mut paths: HashMap<(u32, u32), Vec<Waypoint>> = HashMap::new();
    for row in rows {
        let entry = count_i64(
            i64::from(row.try_get::<i32, _>("entry")?),
            "creature_movement_template entry",
        )?;
        let path_id = count_i64(
            row.try_get::<i64, _>("pathid")?,
            "creature_movement_template pathid",
        )?;
        let point_id = count_i64(
            i64::from(row.try_get::<i32, _>("point")?),
            "creature_movement_template point",
        )?;
        paths.entry((entry, path_id)).or_default().push(Waypoint {
            x: row.try_get("x")?,
            y: row.try_get("y")?,
            z: row.try_get("z")?,
            orientation: waypoint_orientation(row.try_get("orientation")?),
            point_id,
            script_id: row.try_get::<i32, _>("scriptid")?.unsigned_abs(),
            // `waittime` is `bigint` in every one of these tables, so an `i32` decode does not
            // fail on a big value — it fails on EVERY row, taking the whole load with it.
            wait_ms: u32::try_from(row.try_get::<i64, _>("waittime")?.unsigned_abs())
                .unwrap_or(u32::MAX),
        });
    }
    Ok(paths)
}

/// One `script_waypoint` point on a native escort path.
#[derive(Clone, Copy)]
pub struct EscortWaypoint {
    /// The point's id (the `WaypointReached` argument). upstream: `script_waypoint.point`.
    pub point: u32,
    /// Point position.
    pub x: f32,
    /// Point position.
    pub y: f32,
    /// Point position.
    pub z: f32,
    /// Pause at this point before continuing, in milliseconds. upstream: `waittime`.
    pub wait_ms: u32,
    /// The `dbscripts_on_creature_movement` id run on arrival at this point (`0` = none).
    /// upstream: `scriptid` → `WaypointNode::script_id`, started by
    /// `WaypointMovementGenerator<Creature>::OnArrived`.
    pub script_id: u32,
}

/// Loads the native escort paths (`script_waypoint`), keyed by creature entry and path id,
/// in `point` order. `npc_escortAI` creatures move along these; most entries have a single
/// path 0, but some (the captured sprite darter) pick among several at start.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or an entry/point is out of range.
pub async fn load_escort_waypoints(
    pool: &PgPool,
) -> Result<HashMap<(u32, u32), Vec<EscortWaypoint>>, LoadError> {
    // Runtime query, read by column NAME — see [`load_waypoints`] for why.
    let rows = sqlx::query(
        "SELECT entry, pathid, point, waittime, scriptid, \
                positionx::real AS x, positiony::real AS y, positionz::real AS z \
         FROM vanilla.script_waypoint \
         ORDER BY entry, pathid, point",
    )
    .fetch_all(pool)
    .await?;

    let mut paths: HashMap<(u32, u32), Vec<EscortWaypoint>> = HashMap::new();
    for row in rows {
        let entry = count_i64(
            i64::from(row.try_get::<i32, _>("entry")?),
            "script_waypoint entry",
        )?;
        let pathid = count_i64(row.try_get::<i64, _>("pathid")?, "script_waypoint pathid")?;
        let point = count_i64(
            i64::from(row.try_get::<i32, _>("point")?),
            "script_waypoint point",
        )?;
        paths
            .entry((entry, pathid))
            .or_default()
            .push(EscortWaypoint {
                point,
                x: row.try_get("x")?,
                y: row.try_get("y")?,
                z: row.try_get("z")?,
                wait_ms: u32::try_from(row.try_get::<i64, _>("waittime")?.unsigned_abs())
                    .unwrap_or(u32::MAX),
                script_id: row.try_get::<i32, _>("scriptid")?.unsigned_abs(),
            });
    }
    Ok(paths)
}

/// Loads the shared formation patrol paths (`waypoint_path`), keyed by path id, in `point`
/// order. Spawn-group formations reference these by `spawn_group_formation.pathid`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_formation_paths(pool: &PgPool) -> Result<HashMap<u32, Vec<Waypoint>>, LoadError> {
    // Runtime query, read by column NAME — see [`load_waypoints`] for why.
    let rows = sqlx::query(
        "SELECT pathid, point, scriptid, waittime, orientation::real AS orientation, \
                positionx::real AS x, positiony::real AS y, positionz::real AS z \
         FROM vanilla.waypoint_path \
         ORDER BY pathid, point",
    )
    .fetch_all(pool)
    .await?;

    let mut paths: HashMap<u32, Vec<Waypoint>> = HashMap::new();
    for row in rows {
        let path = count_i64(row.try_get::<i64, _>("pathid")?, "waypoint_path pathid")?;
        let point_id = count_i64(
            i64::from(row.try_get::<i32, _>("point")?),
            "waypoint_path point",
        )?;
        paths.entry(path).or_default().push(Waypoint {
            x: row.try_get("x")?,
            y: row.try_get("y")?,
            z: row.try_get("z")?,
            orientation: waypoint_orientation(row.try_get("orientation")?),
            point_id,
            script_id: row.try_get::<i32, _>("scriptid")?.unsigned_abs(),
            // `waittime` is `bigint` in every one of these tables, so an `i32` decode does not
            // fail on a big value — it fails on EVERY row, taking the whole load with it.
            wait_ms: u32::try_from(row.try_get::<i64, _>("waittime")?.unsigned_abs())
                .unwrap_or(u32::MAX),
        });
    }
    Ok(paths)
}

/// Loads the shared `waypoint_path` paths as escort paths, keyed by path id, in `point` order —
/// the source `npc_escortAI::Start(pathId)` walks when the path is a global one rather than a
/// per-entry `script_waypoint`. The `point` carries through so a script's `WaypointReached(point)`
/// fires on the same node ids it does upstream (the Disciple of Naralex's 12/30/70 ritual stops).
///
/// upstream: `WaypointManager::GetPathFromOrigin` reading the `waypoint_path` store, the path
/// source `npc_escortAI` uses when started with a non-zero external path id.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a path/point is out of range.
pub async fn load_waypoint_path_escorts(
    pool: &PgPool,
) -> Result<HashMap<u32, Vec<EscortWaypoint>>, LoadError> {
    // Runtime query, read by column NAME — see [`load_waypoints`] for why.
    let rows = sqlx::query(
        "SELECT pathid, point, waittime, scriptid, \
                positionx::real AS x, positiony::real AS y, positionz::real AS z \
         FROM vanilla.waypoint_path \
         ORDER BY pathid, point",
    )
    .fetch_all(pool)
    .await?;

    let mut paths: HashMap<u32, Vec<EscortWaypoint>> = HashMap::new();
    for row in rows {
        let pathid = count_i64(row.try_get::<i64, _>("pathid")?, "waypoint_path pathid")?;
        let point = count_i64(
            i64::from(row.try_get::<i32, _>("point")?),
            "waypoint_path point",
        )?;
        paths.entry(pathid).or_default().push(EscortWaypoint {
            point,
            x: row.try_get("x")?,
            y: row.try_get("y")?,
            z: row.try_get("z")?,
            wait_ms: u32::try_from(row.try_get::<i64, _>("waittime")?.unsigned_abs())
                .unwrap_or(u32::MAX),
            script_id: row.try_get::<i32, _>("scriptid")?.unsigned_abs(),
        });
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The neutral spawn template: every field at its "keep the template value" sentinel, so
    /// applying it must leave a creature untouched. upstream: the generic entry-0 template.
    fn null_spawn_template() -> CreatureSpawnTemplate {
        CreatureSpawnTemplate {
            npc_flags: -1,
            unit_flags: -1,
            faction: 0,
            model_id: 0,
            equipment_id: -1,
            cur_health: 0,
            cur_mana: 0,
            spawn_flags: 0,
            relay_id: 0,
            string_id: 0,
            name: String::new(),
        }
    }

    /// A static spawn whose spawn-data row carries `SPAWN_FLAG_RUN_ON_SPAWN | SPAWN_FLAG_HOVER`
    /// (15 static spawns in the content DB) hovers and runs; `DISABLE_GRAVITY` levitates. The
    /// loader dropped the column, so neither was ever applied to a static spawn.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:446-452)
    #[test]
    fn a_spawn_templates_spawn_flags_set_run_hover_and_levitate() {
        let mut creature = Creature::test_dummy();
        let template = CreatureSpawnTemplate {
            spawn_flags: 0x01 | 0x02,
            ..null_spawn_template()
        };
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());
        assert!(creature.spawn_runs, "RUN_ON_SPAWN");
        assert!(creature.hover, "HOVER");
        assert!(!creature.levitating);

        let mut flyer = Creature::test_dummy();
        let template = CreatureSpawnTemplate {
            spawn_flags: 0x04,
            ..null_spawn_template()
        };
        apply_spawn_template(&mut flyer, &template, &HashMap::new(), &HashMap::new());
        assert!(flyer.levitating, "DISABLE_GRAVITY");
        assert!(!flyer.spawn_runs && !flyer.hover);
    }

    #[test]
    fn apply_spawn_template_with_all_sentinels_leaves_creature_unchanged() {
        // Arrange: a creature and a template whose every field says "keep the template value".
        let mut creature = Creature::test_dummy();
        let template = null_spawn_template();

        // Act
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());

        // Assert: none of the overridable fields moved.
        assert_eq!(creature.npc_flags, 0);
        assert_eq!(creature.unit_flags, 0);
        assert_eq!(creature.faction, 7);
        assert_eq!(creature.display_id, 100);
        assert_eq!(creature.health, 100);
    }

    /// A spawn template's faction and unit flags are what the creature's entry defaults capture, so
    /// both a respawn (`reset_entry`) and the end of a temporary faction (`ClearTemporaryFaction`,
    /// which restores `entry_defaults`) put the SPAWN's faction back, not the bare template's
    /// (`docs/porting/UPSTREAM_BUGS.md` U62).
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:540-543, the
    /// spawn-template faction) against `Creature::ClearTemporaryFaction` (:2681)
    #[test]
    fn a_spawn_templates_faction_is_the_faction_its_creature_returns_to() {
        // Arrange: template faction 7 (`test_dummy`), spawn override 35, then a script's write.
        let mut creature = Creature::test_dummy();
        let template = CreatureSpawnTemplate {
            unit_flags: 0x0000_0100,
            faction: 35,
            ..null_spawn_template()
        };
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());
        creature.capture_entry_defaults();
        creature.faction = 14;
        creature.unit_flags = 0;

        // Act
        creature.reset_entry();

        // Assert
        assert_eq!(creature.entry_defaults.faction, 35);
        assert_eq!(creature.entry_defaults.unit_flags, 0x0000_0100);
        assert_eq!((creature.faction, creature.unit_flags), (35, 0x0000_0100));
    }

    #[test]
    fn apply_spawn_template_overrides_npcflags_unitflags_and_faction() {
        // Arrange: a template that sets all three (non-sentinel) flag/faction fields.
        let mut creature = Creature::test_dummy();
        let template = CreatureSpawnTemplate {
            npc_flags: 3,
            unit_flags: 0x0000_0002,
            faction: 35,
            ..null_spawn_template()
        };

        // Act
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());

        // Assert
        assert_eq!(creature.npc_flags, 3);
        assert_eq!(creature.unit_flags, 0x0000_0002);
        assert_eq!(creature.faction, 35);
    }

    #[test]
    fn apply_spawn_template_clamps_curhealth_to_max_and_overrides_mana() {
        // Arrange: a caster creature (max mana > 0) with a curHealth above its max and a curMana set.
        let mut creature = Creature::test_dummy();
        creature.mana = 50;
        creature.max_mana = 50;
        let template = CreatureSpawnTemplate {
            cur_health: 1000,
            cur_mana: 30,
            ..null_spawn_template()
        };

        // Act
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());

        // Assert: health clamps to max (SetHealth never raises the cap), mana takes the override.
        assert_eq!(creature.health, 100);
        assert_eq!(creature.mana, 30);
    }

    #[test]
    fn apply_spawn_template_curmana_does_not_revive_a_manaless_creature() {
        // Arrange: a non-caster (0 mana) — curMana must not turn it into a caster.
        let mut creature = Creature::test_dummy();
        let template = CreatureSpawnTemplate {
            cur_mana: 30,
            ..null_spawn_template()
        };

        // Act
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());

        // Assert
        assert_eq!(creature.mana, 0);
    }

    #[test]
    fn apply_spawn_template_equipment_zero_strips_and_unknown_id_clears() {
        // Arrange: a creature wearing a weapon; a template that strips equipment with id 0.
        let mut creature = Creature::test_dummy();
        creature.equipment = [
            Some(VirtualItem {
                display: 1,
                info: [2, 3, 4, 5],
                sheath: 1,
            }),
            None,
            None,
        ];
        let template = CreatureSpawnTemplate {
            equipment_id: 0,
            ..null_spawn_template()
        };

        // Act
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &HashMap::new());

        // Assert: id 0 means "no equipment".
        assert!(creature.equipment.iter().all(Option::is_none));
    }

    #[test]
    fn apply_spawn_template_model_override_re_resolves_dimensions() {
        // Arrange: a template forcing model 555, which carries its own bounding/reach.
        let mut creature = Creature::test_dummy();
        let mut model_infos = HashMap::new();
        model_infos.insert(
            555,
            CreatureModelInfo {
                other_gender: 0,
                bounding_radius: 2.0,
                combat_reach: 3.0,
                gender: 1,
            },
        );
        let template = CreatureSpawnTemplate {
            model_id: 555,
            ..null_spawn_template()
        };

        // Act
        apply_spawn_template(&mut creature, &template, &HashMap::new(), &model_infos);

        // Assert: the display and its model dimensions all come from the override.
        assert_eq!(creature.display_id, 555);
        assert!((creature.bounding_radius - 2.0).abs() < f32::EPSILON);
        assert!((creature.combat_reach - 3.0).abs() < f32::EPSILON);
    }

    /// **The guard for the whole runtime-query class**, and the reason it exists is a real outage:
    /// `waittime` is `bigint` in all four waypoint tables, three loaders decoded it as `i32`, and
    /// because a runtime `sqlx::query` is NOT type-checked, `cargo check`, clippy and 4,165 unit
    /// tests were all green while `load_waypoints` failed on its first row and `?` took the entire
    /// load with it. `paths.waypoint` was empty on every map and **no creature in the world walked
    /// a `creature_movement` path** for a day.
    ///
    /// A column-type mismatch cannot be caught by any offline gate — it needs a database. So this
    /// runs every content loader that uses by-name `try_get` against the dev DB and asserts each
    /// one both SUCCEEDS and returns rows. The non-empty half matters as much as the `Ok`: a
    /// loader pointed at the wrong table would return `Ok(empty)` and look fine.
    ///
    /// Ignored by default (no database in an offline check); `just check-db` runs it.
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose); run via `just check-db`"]
    async fn every_by_name_loader_decodes_against_the_live_schema() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect("postgres://mangos:mangos@127.0.0.1:5432/mangos")
            .await
            .expect("the dev database is up (`just db-up`)");
        sqlx::query("SET search_path TO vanilla")
            .execute(&pool)
            .await
            .expect("the vanilla schema exists");

        // Map 0 (Eastern Kingdoms) carries the bulk of `creature_movement`.
        let waypoints = load_waypoints(&pool, 0)
            .await
            .expect("creature_movement decodes");
        assert!(
            !waypoints.is_empty(),
            "map 0 has creature_movement paths; an empty result means the loader is reading the \
             wrong thing rather than failing loudly"
        );
        let templates = load_movement_templates(&pool)
            .await
            .expect("creature_movement_template decodes");
        assert!(!templates.is_empty(), "creature_movement_template has rows");
        let escorts = load_escort_waypoints(&pool)
            .await
            .expect("script_waypoint decodes");
        assert!(!escorts.is_empty(), "script_waypoint has rows");
        let paths = load_waypoint_path_escorts(&pool)
            .await
            .expect("waypoint_path decodes");
        assert!(!paths.is_empty(), "waypoint_path has rows");
        let formations = load_formation_paths(&pool)
            .await
            .expect("formation paths decode");
        assert!(!formations.is_empty(), "formation paths have rows");

        // The specific column that took the subsystem down: a real wait must survive the decode,
        // not silently become 0. Node 1 of Ironforge Guard 134 waits 15 s.
        let guard = waypoints.get(&134).expect("Ironforge Guard 134 has a path");
        assert!(
            guard.iter().any(|node| node.wait_ms == 15_000),
            "a bigint waittime round-trips: {:?}",
            guard.iter().map(|n| n.wait_ms).collect::<Vec<_>>()
        );
    }
}
