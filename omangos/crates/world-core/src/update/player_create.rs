//! Player create-object builder + combat/stat field computation, extracted from [`super`](super)
//! (the `update.rs` monolith split).
//!
//! The full `CREATE_OBJECT2` for a player (the ~500-line values block over player/item/container
//! fields) plus the melee/ranged attack-power and combat-percentage computations and the stat/combat
//! partial-update builders. Byte-identical: the items move verbatim from `update.rs`.

use crate::entities::identity::class;
use dbc::Dbc;
use shared::ObjectGuid;
use wire::server::update_object;
use wire::server::update_object::fields as uf;

use crate::entities::{OwnedItem, Player, PowerKind, power_id, power_kind};

use super::field_updates::{guid_fields, inv_slot_fields, visible_item_fields};
use super::misc_updates::skill_slot_fields;
use super::{
    BASE_ATTACK_TIME_MS, BUILTIN_BAG, BuildError, CLASS_DRUID, LAST_EQUIPMENT_SLOT, MAX_ENERGY,
    MAX_RAGE, PLAYER_UNIT_BYTES_2_MISC_FLAGS, checked, drunk_bytes, float_to_int,
    free_profession_points, packed_bytes, to_f32,
};

/// Melee attack power from explicit (possibly aura-modified) stats.
#[must_use]
pub fn player_melee_attack_power_with(
    class: u8,
    level: u8,
    strength: u32,
    agility: u32,
    shapeshift_form: u8,
) -> f32 {
    melee_attack_power(
        class,
        level,
        &crate::entities::Stats {
            strength,
            agility,
            stamina: 0,
            intellect: 0,
            spirit: 0,
        },
        shapeshift_form,
    )
}

/// A partial update rewriting a player's five stats (with their positive/negative modifier
/// breakdown), armor, and the attack-power fields (`attack_power`: the melee and ranged
/// base/mods/multiplier trios, already encoded).
///
/// `pos_stats`/`neg_stats` are the gear+enchant+buff portion above/below the naked race/class stat,
/// so the paperdoll can show the "base (+N)" item/buff contribution in green; the client derives the
/// white base as `STAT - POSSTAT - NEGSTAT`.
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
pub fn stat_update(
    guid: ObjectGuid,
    stats: [u32; 5],
    pos_stats: [u32; 5],
    neg_stats: [u32; 5],
    armor: u32,
    attack_power: &[(u16, u32)],
    resistances: [u32; 6],
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    let fields = stat_fields(
        stats,
        pos_stats,
        neg_stats,
        armor,
        attack_power,
        resistances,
    )?;
    Ok(update_object::values_update(guid.raw(), &fields))
}

/// The `(field, value)` pairs [`stat_update`] writes, for a caller that folds them into a create
/// block instead of sending them as a values update.
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
pub fn stat_fields(
    stats: [u32; 5],
    pos_stats: [u32; 5],
    neg_stats: [u32; 5],
    armor: u32,
    attack_power: &[(u16, u32)],
    resistances: [u32; 6],
) -> Result<Vec<(u16, u32)>, BuildError> {
    /// The five primary attributes, in `UNIT_FIELD_STAT0` order.
    const STAT_NAMES: [&str; 5] = ["strength", "agility", "stamina", "intellect", "spirit"];
    /// The six magic schools, in `UNIT_FIELD_RESISTANCES` order after armor at index 0.
    const RESIST_NAMES: [&str; 6] = [
        "holy_res",
        "fire_res",
        "nature_res",
        "frost_res",
        "shadow_res",
        "arcane_res",
    ];
    let mut fields = Vec::with_capacity(24);
    for (slot, (((&stat, &pos), &neg), name)) in stats
        .iter()
        .zip(pos_stats.iter())
        .zip(neg_stats.iter())
        .zip(STAT_NAMES)
        .enumerate()
    {
        let index = u16::try_from(slot).unwrap_or(0);
        fields.push((uf::FIELD_UNIT_STAT0 + index, checked(stat, name)?));
        fields.push((uf::FIELD_PLAYER_POSSTAT0 + index, checked(pos, name)?));
        fields.push((uf::FIELD_PLAYER_NEGSTAT0 + index, checked(neg, name)?));
    }
    // `UNIT_FIELD_RESISTANCES[0]` is armor — `Unit::SetArmor` writes the base slot.
    fields.push((uf::FIELD_UNIT_RESISTANCES, checked(armor, "armor")?));
    for (school, (&value, name)) in resistances.iter().zip(RESIST_NAMES).enumerate() {
        let index = u16::try_from(school).unwrap_or(0) + 1;
        fields.push((uf::FIELD_UNIT_RESISTANCES + index, checked(value, name)?));
    }
    fields.extend_from_slice(attack_power);
    Ok(fields)
}

/// The off-hand weapon: an off-hand-slot item that deals damage (a dual-wielded weapon, not a shield
/// or held-in-off-hand item, which have no damage).
fn offhand_weapon(player: &Player) -> Option<&OwnedItem> {
    player
        .active_equipped_items()
        .find(|item| item.slot == crate::inventory::SLOT_OFF_HAND && item.max_damage > 0.0)
}

/// Owner-only descriptor slots the typed `UpdatePlayer` builder cannot set by name, patched into the
/// create block. The off-hand swing time (`UNIT_FIELD_BASEATTACKTIME + 1`) is the base 2000 ms, or
/// the off-hand weapon's delay when dual-wielding — unset it reads 0 and the off-hand DPS is `#INF`.
/// The six magic-school damage multipliers (`PLAYER_FIELD_MOD_DAMAGE_DONE_PCT` schools 1-6) are `1.0`
/// like the physical school — unset they read 0 and a caster's spell-damage tooltip is `#INF`.
/// upstream: `Player::InitStatsForLevel`.
fn owner_raw_fields(player: &Player) -> Vec<(u16, u32)> {
    /// `UNIT_FIELD_BASEATTACKTIME + 1` — the off-hand swing time (integer ms).
    const OFFHAND_ATTACK_TIME: u16 = 127;
    /// `PLAYER_FIELD_MOD_DAMAGE_DONE_PCT` school 1 (holy); 1-6 = holy…arcane. School 0 (physical)
    /// has a named setter (`set_player_field_mod_damage_done_pct`).
    const MOD_DAMAGE_DONE_PCT_SCHOOL1: u16 = 1216;
    let offhand_ms = offhand_weapon(player).map_or(BASE_ATTACK_TIME_MS, |weapon| weapon.delay_ms);
    let mut fields = Vec::with_capacity(7);
    fields.push((OFFHAND_ATTACK_TIME, offhand_ms));
    for school in 0..6_u16 {
        fields.push((MOD_DAMAGE_DONE_PCT_SCHOOL1 + school, 1.0_f32.to_bits()));
    }
    fields
}

/// The displayed combat percentages for `player`: crit (melee/ranged), dodge, parry, and block, from
/// its class/level, gear-effective agility, and current skills. It has no aura book, so the
/// percent-aura terms are left out; the map refreshes the fields with them whenever an aura with
/// modifiers lands or fades (`MapState::player_paperdoll`). upstream: the inputs to the
/// `Player::Update*Percentage` family.
#[must_use]
pub fn player_combat_percentages(player: &Player) -> crate::combat::CombatPercentages {
    player_combat_percentages_with_agility(
        player,
        player.equipped_stats().agility,
        crate::combat::PaperdollAuras::default(),
    )
}

/// The displayed combat percentages using an already aura-modified agility value and the
/// percent-aura terms the map's aura book supplies ([`crate::combat::PaperdollAuras`]).
/// upstream: classic/src/game/Entities/StatSystem.cpp `Player::UpdateDodgePercentage` /
/// `Player::UpdateAllCritPercentages` reading `GetStat(STAT_AGILITY)`.
#[must_use]
pub(crate) fn player_combat_percentages_with_agility(
    player: &Player,
    agility: u32,
    auras: crate::combat::PaperdollAuras,
) -> crate::combat::CombatPercentages {
    /// `SKILL_DEFENSE`. upstream: SharedDefines.h.
    const SKILL_DEFENSE: u16 = 95;
    /// `SKILL_UNARMED` — the fallback weapon skill when nothing is in the main hand.
    const SKILL_UNARMED: u16 = 162;
    /// The "Block" passive (a shield-class starting spell) that enables blocking.
    const SPELL_BLOCK: u32 = 107;
    /// The three `SPELL_EFFECT_PARRY` (22) rows in 1.12 — the passives whose cast calls
    /// `SetCanParry(true)`, verified by id against `vanilla.spell_template`.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectParry`.
    const PARRY_SPELLS: [u32; 3] = [3124, 3127, 18848];
    // Combat skill ratings are skill *checks*, so any transient skill buff folds in. upstream:
    // Player::GetSkillValue (used by Player::GetWeaponSkillValue / GetDefenseSkillValue).
    let skill_value = |id: u16| {
        player
            .skills
            .iter()
            .find(|rank| rank.skill == id)
            .map_or(0, |rank| u32::from(rank.effective_value()))
    };
    let main = player.main_hand();
    let main_weapon_skill = main.map_or_else(
        || skill_value(SKILL_UNARMED),
        |weapon| {
            skill_value(crate::combat::weapon_skill_id(
                weapon.item_class,
                weapon.item_subclass,
            ))
        },
    );
    let ranged_weapon_skill = player.ranged_weapon().map_or(0, |weapon| {
        skill_value(crate::combat::weapon_skill_id(
            weapon.item_class,
            weapon.item_subclass,
        ))
    });
    // Parry needs the learned Parry passive and a weapon — the same `CanParry()` rule the live
    // combat path uses (`MapState::can_parry`), not a class list: `Player::Player` sets
    // `m_canParry = false` and only a `SPELL_EFFECT_PARRY` (22) cast turns it on, so a class that
    // has the ability trained but has not learned it yet — and a 1.12 shaman, which never learns
    // parry at all — must show 0 on the paperdoll, exactly as it takes no parry band in combat.
    // upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectParry` →
    // `Unit::SetCanParry`, read by `Player::UpdateParryPercentage`.
    let can_parry = PARRY_SPELLS
        .iter()
        .any(|spell| player.spells.contains(spell))
        && main.is_some();
    // Block needs the Block passive and a shield (an off-hand item with a block value). upstream:
    // SetCanBlock + the shield check in CanBlock.
    let can_block = player.spells.contains(&SPELL_BLOCK)
        && player
            .active_equipped_items()
            .any(|item| item.slot == crate::inventory::SLOT_OFF_HAND && item.block > 0);
    crate::combat::paperdoll_percentages(
        player.class,
        player.level,
        to_f32(agility),
        skill_value(SKILL_DEFENSE),
        main_weapon_skill,
        ranged_weapon_skill,
        can_parry,
        can_block,
        auras,
    )
}

/// A private partial update of the five displayed combat percentages (crit/dodge/parry/block),
/// recomputed after a stat or gear change. upstream: the `SetStatFloatValue(PLAYER_*_PERCENTAGE, …)`
/// calls in `Player::Update*Percentage`.
#[must_use]
pub fn combat_percentages_update(
    owner: ObjectGuid,
    percentages: &crate::combat::CombatPercentages,
) -> (wire::ServerOpcode, Vec<u8>) {
    update_object::values_update(owner.raw(), &combat_percentage_fields(percentages))
}

/// The five `(field, value)` pairs [`combat_percentages_update`] writes.
#[must_use]
pub fn combat_percentage_fields(percentages: &crate::combat::CombatPercentages) -> [(u16, u32); 5] {
    [
        (
            uf::FIELD_PLAYER_CRIT_PERCENTAGE,
            percentages.melee_crit.to_bits(),
        ),
        (
            uf::FIELD_PLAYER_RANGED_CRIT_PERCENTAGE,
            percentages.ranged_crit.to_bits(),
        ),
        (
            uf::FIELD_PLAYER_DODGE_PERCENTAGE,
            percentages.dodge.to_bits(),
        ),
        (
            uf::FIELD_PLAYER_PARRY_PERCENTAGE,
            percentages.parry.to_bits(),
        ),
        (
            uf::FIELD_PLAYER_BLOCK_PERCENTAGE,
            percentages.block.to_bits(),
        ),
    ]
}

/// A player's base melee attack power (the create-block value), for the server-side damage roll.
#[must_use]
pub fn player_melee_attack_power(player: &Player) -> f32 {
    melee_attack_power(
        player.class,
        player.level,
        &player.equipped_stats(),
        player.shapeshift_form,
    )
}

/// Base melee attack power per class, including Cat Form's agility bonus.
/// upstream: `Player::UpdateAttackPowerAndDamage` (melee branch).
// Stats are two-digit values at any level, far inside f32 precision.
#[expect(clippy::cast_precision_loss)]
fn melee_attack_power(
    class: u8,
    level: u8,
    stats: &crate::entities::Stats,
    shapeshift_form: u8,
) -> f32 {
    let level = f32::from(level);
    let strength = stats.strength as f32;
    let agility = stats.agility as f32;
    match class {
        class::DRUID => {
            let base = level * 3.0 + strength * 2.0 - 20.0;
            if shapeshift_form == crate::spells::FORM_CAT {
                base + agility
            } else {
                base
            }
        }
        class::WARRIOR | class::PALADIN => level * 3.0 + strength * 2.0 - 20.0,
        class::ROGUE | class::HUNTER => level * 2.0 + strength + agility - 20.0,
        class::SHAMAN => level * 2.0 + strength * 2.0 - 20.0,
        // `CLASS_MAGE`, `CLASS_PRIEST`, `CLASS_WARLOCK` — and any id the 1.12 table does not
        // name, which upstream's `switch` also falls through to its default for.
        _ => strength - 10.0,
    }
}

/// A player's base ranged attack power (for the paperdoll field and the Auto Shot damage roll).
#[must_use]
pub fn player_ranged_attack_power(player: &Player) -> f32 {
    ranged_attack_power(
        player.class,
        player.level,
        player.equipped_stats().agility,
        player.shapeshift_form,
    )
}

/// Ranged attack power from an explicit (aura-modified) agility — the runtime counterpart of
/// [`player_ranged_attack_power`], which reads gear-only agility. upstream: the ranged branch of
/// `Player::UpdateAttackPowerAndDamage`.
#[must_use]
pub fn player_ranged_attack_power_with(
    class: u8,
    level: u8,
    agility: u32,
    shapeshift_form: u8,
) -> f32 {
    ranged_attack_power(class, level, agility, shapeshift_form)
}

/// Base ranged attack power per class. Hunters scale agility double; rogues and warriors add it
/// flat with a level term; every other class (and a non-form druid) gets `agility − 10`. Cat, Bear,
/// and Dire Bear forms force a druid's ranged attack power to zero.
/// upstream: `Player::UpdateAttackPowerAndDamage` (the `ranged` branch).
// Stats are two-digit values at any level, far inside f32 precision.
#[expect(clippy::cast_precision_loss)]
fn ranged_attack_power(class: u8, level: u8, agility: u32, shapeshift_form: u8) -> f32 {
    let level = f32::from(level);
    let agility = agility as f32;
    match class {
        class::DRUID
            if matches!(
                shapeshift_form,
                crate::spells::FORM_CAT | crate::spells::FORM_BEAR | crate::spells::FORM_DIREBEAR
            ) =>
        {
            0.0
        }
        class::HUNTER => level * 2.0 + agility * 2.0 - 10.0,
        class::ROGUE | class::WARRIOR => level + agility - 10.0,
        _ => agility - 10.0,
    }
}

/// Builds the `SMSG_UPDATE_OBJECT` that creates `player` in its own client (the post-add self object).
///
/// `controlled` marks the player as the recipient's own character (sets the `SELF` movement flag); pass
/// `false` when building the object for *other* players who see this one.
///
/// Returns the raw `SMSG_UPDATE_OBJECT` body, assembled in `crates/wire`: a passenger's
/// movement block must carry the deck reference with a RAW u64 transport guid
/// (`MovementInfo::Write`), which the typed crate encodes wrongly. Values blocks still come
/// from the typed builders (their encoding is correct).
///
/// # Errors
/// Returns [`BuildError`] if the player's race/class/gender is invalid, its race is missing from
/// `ChrRaces`, or a vital does not fit a wire field.
// One field-for-field port of the reference create-block; splitting would obscure the correspondence.
#[expect(clippy::too_many_lines, clippy::too_many_arguments)]
pub fn create_player(
    player: &Player,
    dbc: &Dbc,
    controlled: bool,
    speeds: &update_object::CreateSpeeds,
    scale: f32,
    // The unit's `(bounding_radius, combat_reach)` — its model's `creature_model_info` row at its
    // current size, threaded in for the same reason `scale` is: the pair is model-derived, and the
    // model is a race/gender/aura question the caller already answers. A Tauren's radius is 0.9747
    // where a human female's is 0.208, so the single constant this replaced mis-sized every hitbox
    // that was not a night elf male's. upstream: `Unit::UpdateModelData`.
    geometry: (f32, f32),
    // The unit's live mount display id (`0` when unmounted). Threaded in by the caller from the active
    // `AURA_MOUNTED` aura — the mount, like `scale`/`speeds`, is aura-derived and not stored on the
    // entity, so an observer gaining sight after the mount was applied would otherwise get a create
    // with the UNMOUNTED model but the mounted run speed (a humanoid gliding at ~14 yd/s — the
    // "speedhack" look). upstream: `Object::BuildValuesUpdate` emitting `UNIT_FIELD_MOUNTDISPLAYID`.
    mount_display: u32,
    // `(health, max_health)` to send — the caller substitutes a fog-of-war percentage for observers
    // not permitted the absolute values. upstream: `Object::BuildValuesUpdate`'s health rewrite.
    health: (u32, u32),
    // The in-flight-spline block for a bot the server is walking mid-leg, so an observer gaining sight
    // now resumes the spline instead of seeing it frozen at the leg's start. `None` for a stationary
    // player (and always for a real player — its client drives its own movement). Built by the caller
    // from the mover's live spline via `update_object::spline_create_block`. upstream: the `WriteCreate` arm of
    // `Object::BuildMovementUpdate`.
    spline_block: Option<&[u8]>,
    // For a bot the server is walking mid-leg, the observer's CREATE must place it at its LIVE spline
    // position — the same point the follow-up monster-move resumes from — not its possibly-staler
    // stored position, or the client animates a catch-up "blink" from stored up to the live cursor on
    // entering view (worst on a `.goname` onto a far mover). `(x, y, z, orientation)`; `None` for a
    // stationary unit (use its stored position). upstream: `WriteCreate` emitting the movement block
    // at `movespline.ComputePosition()`.
    mover_pos: Option<(f32, f32, f32, f32)>,
    // The unit's tracked `MovementInfo::fallTime` in milliseconds — how long it has already been
    // falling when this create is built. `BuildMovementUpdate` writes the live `m_movementInfo`, so
    // an observer gaining sight of a mid-fall player is told how far into the fall it is; a
    // hardcoded 0 restarts the fall animation on the observer's client. `0` for a unit that has
    // never sent a movement packet (every login self-create — upstream's `m_movementInfo` is
    // freshly constructed then — and every server-side bot). upstream:
    // classic/src/game/Entities/Object.cpp `Object::BuildMovementUpdate` (`*data <<
    // unit->m_movementInfo`).
    fall_time_ms: u32,
    // How many primary-profession slots this character has in total — `MaxPrimaryTradeSkill`, or 10
    // for an account at or above `TradeSkill.GMIgnore.MaxPrimarySkillsCount`. Threaded in rather
    // than read here because both are config keys and this builder is config-free; the caller has
    // `crate::update::max_primary_professions` for it. upstream:
    // `Player::InitPrimaryProfessions` setting `PLAYER_CHARACTER_POINTS2` at login.
    max_primary_professions: u32,
    // The player's melee victim while it is melee-attacking (`GetVictim()` with
    // `UNIT_STAT_MELEE_ATTACKING`), or `None`. upstream: classic/src/game/Entities/Object.cpp
    // `Object::BuildCreateUpdateBlockForPlayer` (:183-187, `UPDATEFLAG_HAS_ATTACKING_TARGET`).
    victim: Option<ObjectGuid>,
    // Whether the observer is in this player's group (raid included): it is then granted the
    // `UF_FLAG_GROUP_ONLY` quest-id words. Ignored for the player's own create, which carries the
    // whole log. upstream: classic/src/game/Entities/Object.cpp
    // `Object::GetUpdateFieldFlagsForTarget` (:760-761, `IsInGroup(target, false, false)`).
    grouped_observer: bool,
    // The owner-only fields the unit's auras re-derive — the five stats and their modifier split,
    // armor and resistances, the attack-power trios, the crit/dodge/parry/block percentages — as
    // the live unit holds them, written over the aura-free values this builder computes from the
    // `Player` alone. Ignored for an observer's create (none of them is public). Empty when the
    // caller has nothing live to add. upstream: the create block serialises the live
    // `m_uint32Values`, which `_LoadAuras` has already moved before `Map::Add` builds it.
    live_private: &[(u16, u32)],
) -> Result<Vec<(wire::ServerOpcode, Vec<u8>)>, BuildError> {
    // The identity gate is the DBC row, not a list compiled into the server: `ChrRaces` decides
    // what a race is, and its lookup keys on the race/gender pair, so a bad either one lands here.
    // (The three bytes used to be validated against closed `Race`/`Class`/`Gender` enums as well,
    // which could only ever reject values this lookup already rejects — or refuse ones the DBC
    // knows.) upstream: `Player::LoadFromDB` → `InitDisplayIds`'s `ChrRaces` lookup.
    let (display_id, faction) = dbc
        .race_display_and_faction(player.race, player.gender)
        .ok_or(BuildError::UnknownRace(player.race))?;

    let mut fields = public_create_fields(
        player,
        (player.race, player.class, player.gender),
        (display_id, faction),
        scale,
        geometry,
        mount_display,
        health,
    )?;
    if controlled {
        fields.extend(private_create_fields(player)?);
        // The release timer runs only off an instanceable map. upstream: KillPlayer's
        // `ApplyModByteFlag(…, PLAYER_FIELD_BYTE_RELEASE_TIMER, !Instanceable())`.
        let auto_release_map = dbc.map_instance_type(player.position.map).unwrap_or(0) == 0;
        fields.extend(honor_create_fields(player, auto_release_map));
    }
    fields.extend(state_create_fields(player)?);
    if controlled {
        fields.extend(paperdoll_create_fields(player));
    }
    fields.extend(visible_gear_create_fields(player));
    if controlled {
        fields.extend(owned_slot_create_fields(
            player,
            dbc,
            max_primary_professions,
        )?);
    }

    // The movement block: world position, plus the deck reference when aboard — upstream
    // BuildMovementUpdate force-adds MOVEFLAG_ONTRANSPORT for passengers, and the transport
    // guid goes on the wire RAW (`MovementInfo::Write`).
    let aboard = player
        .aboard
        .map(|(entry, x, y, z, orientation)| wire::TransportPose {
            guid: ObjectGuid::from_high_counter(shared::HighGuid::MoTransport, entry).raw(),
            pos: wire::Vector3d { x, y, z },
            orientation,
        })
        // An elevator rider's movement info names the elevator.
        .or_else(|| {
            player
                .elevator
                .map(|(guid, x, y, z, orientation)| wire::TransportPose {
                    guid: guid.raw(),
                    pos: wire::Vector3d { x, y, z },
                    orientation,
                })
        });
    // A mid-leg bot carries MOVEFLAG_SPLINE_ENABLED | MOVEFLAG_FORWARD so the client expects the
    // spline block after the speeds and animates forward. upstream: `MoveSplineInit::Launch` force-ORs
    // both, and `BuildMovementUpdate` writes `WriteCreate` iff SPLINE_ENABLED is set.
    let mut raw_flags = if aboard.is_some() {
        wire::MOVEFLAG_ONTRANSPORT
    } else {
        0
    };
    if spline_block.is_some() {
        raw_flags |= wire::MOVEFLAG_SPLINE_ENABLED | wire::MOVEFLAG_FORWARD;
    }
    // Place the create at the mover's LIVE spline position when the server is walking it mid-leg (see
    // `mover_pos`), else its stored position — so the create matches where the follow-up monster-move
    // resumes and the client shows no catch-up blink.
    let (mx, my, mz, mo) = mover_pos.unwrap_or((
        player.position.x,
        player.position.y,
        player.position.z,
        player.position.orientation,
    ));
    let info = wire::MovementInfo {
        flags: raw_flags,
        transport: aboard,
        position: wire::Vector3d {
            x: mx,
            y: my,
            z: mz,
        },
        orientation: mo,
        fall_time: fall_time_ms,
        ..wire::MovementInfo::default()
    };
    let movement = update_object::living_create_movement(
        controlled,
        raw_flags,
        &info,
        speeds,
        spline_block,
        victim.map(ObjectGuid::raw),
    );

    // For the owning client the carried items are created first, then the player — the order
    // Player::BuildCreateUpdateBlockForPlayer emits (items before the unit block). Other observers only
    // get the player object (worn visuals come from the visible-item fields above).
    let mut blocks = Vec::with_capacity(1 + player.items.len());
    if controlled {
        for item in &player.items {
            // An item inside an equipped bag is contained by that bag (the built-in-bag item whose
            // slot equals this item's bag id); everything else is contained by the player.
            let contained = if item.bag == BUILTIN_BAG {
                player.guid
            } else {
                player
                    .items
                    .iter()
                    .find(|bag| bag.bag == BUILTIN_BAG && bag.slot == item.bag)
                    .map_or(player.guid, |bag| bag.guid)
            };
            blocks.push(item_block(
                item,
                player.guid,
                contained,
                prop_enchants(dbc, item.random_prop),
            )?);
        }
        // Owner-only descriptor slots (off-hand swing time, magic-school damage multipliers), plus
        // the quest-log slots (PLAYER_QUEST_LOG_x_x). Folding the quest log into the *create*
        // block — rather than sending it in a follow-up values-update after the player has
        // spawned — stops the 1.12 client from firing QUEST_ACCEPTED for every logged quest on
        // login (the "Quest accepted: X" chat spam): a 0->questid transition in a post-spawn
        // update reads to the client as a freshly accepted quest, but the same fields present in
        // the initial create populate the log silently. upstream:
        // Object::BuildCreateUpdateBlockForPlayer serialises the whole player (QUEST_LOG included)
        // in one create block.
        fields.extend(owner_raw_fields(player));
        fields.extend(crate::quests::full_log_fields(&player.quest_log));
        for &(index, value) in live_private {
            match fields.iter_mut().find(|(at, _)| *at == index) {
                Some(slot) => slot.1 = value,
                None => fields.push((index, value)),
            }
        }
    } else if grouped_observer {
        fields.extend(crate::quests::group_only_create_fields(&player.quest_log));
    }
    // A player is never inside a `Map::Add` window: `Map::Add(Player*)` does not raise
    // `m_itsNewObject`, so even the login self-create is a plain CREATE_OBJECT.
    // upstream: classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer`
    // (:159, :166-180); classic/src/game/Maps/Map.cpp `Map::Add(Player*)` (:444-466).
    blocks.push(update_object::create_object_block(
        update_object::CreateKind::Object,
        player.guid.raw(),
        update_object::object_type::PLAYER,
        &movement,
        &update_object::fields_block(&fields),
    ));
    // A passenger's batch involves a transport: the has-transport byte rides with it
    // (SendInitSelf's `hasTransport`). A self-create carrying a full inventory and bank can pass
    // the client's packet cap, so the batch is split across as many packets as it needs.
    // upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::AddUpdateBlock` (:45-61).
    Ok(update_object::update_object_packets(
        player.aboard.is_some() || player.elevator.is_some(),
        &blocks,
    ))
}

/// `TYPEMASK_OBJECT | TYPEMASK_UNIT | TYPEMASK_PLAYER`. upstream: ObjectGuid.h `TypeMask`.
const TYPE_MASK_PLAYER: u32 = 0x01 | 0x08 | 0x10;

/// The `PUBLIC` half of a player's create block — everything any nearby observer is allowed to
/// identity, model, level and faction, the appearance byte words, combat geometry and the guild
/// nameplate fields.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` under
/// `_SetCreateBits`'s PUBLIC visibility flag
///
/// # Errors
/// Returns [`BuildError`] if a vital does not fit a wire field.
fn public_create_fields(
    player: &Player,
    // `(race, class, gender)` as their wire bytes, already validated by the caller.
    identity: (u8, u8, u8),
    // `(display_id, faction)` from `ChrRaces`.
    model: (u32, u32),
    scale: f32,
    geometry: (f32, f32),
    mount_display: u32,
    health: (u32, u32),
) -> Result<Vec<(u16, u32)>, BuildError> {
    let (race, class, gender) = identity;
    let (display_id, faction) = model;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the five vanilla power ids are 0..=4"
    )]
    let power = power_id(power_kind(player.class)) as u8;
    let [guid_low, guid_high] = guid_fields(uf::FIELD_OBJECT_GUID, player.guid.raw());
    let (drunk_low, drunk_high) = drunk_bytes(player.gender, player.drunk);
    let mut fields = vec![
        guid_low,
        guid_high,
        (uf::FIELD_OBJECT_TYPE, TYPE_MASK_PLAYER),
        // Base player scale is 1.0; a live MOD_SCALE aura (Enlarge/Shrink) folds in here so a
        // newly-arriving observer sees the resized player. upstream: OBJECT_FIELD_SCALE_X carries
        // the aura-applied size in the create block.
        (uf::FIELD_OBJECT_SCALE_X, scale.to_bits()),
        (
            uf::FIELD_UNIT_BYTES_0,
            packed_bytes(race, class, gender, power),
        ),
        (uf::FIELD_UNIT_HEALTH, checked(health.0, "health")?),
        (uf::FIELD_UNIT_MAXHEALTH, checked(health.1, "max_health")?),
        (
            uf::FIELD_UNIT_LEVEL,
            checked(u32::from(player.level), "level")?,
        ),
        (uf::FIELD_UNIT_FACTIONTEMPLATE, checked(faction, "faction")?),
        (uf::FIELD_UNIT_DISPLAYID, checked(display_id, "display_id")?),
        (
            uf::FIELD_UNIT_NATIVEDISPLAYID,
            checked(display_id, "display_id")?,
        ),
        // Flag columns are bitmasks: reinterpret, never clamp.
        (uf::FIELD_PLAYER_FLAGS, player.player_flags),
        (uf::FIELD_UNIT_FLAGS, player.unit_flags),
        // Appearance + rest/gender bytes. upstream: Player::Create (PLAYER_BYTES/_2/_3).
        (
            uf::FIELD_PLAYER_BYTES,
            packed_bytes(
                player.appearance.skin,
                player.appearance.face,
                player.appearance.hair_style,
                player.appearance.hair_color,
            ),
        ),
        (
            uf::FIELD_PLAYER_BYTES_2,
            packed_bytes(
                player.appearance.facial_hair,
                0,
                player.bank_bag_slots,
                // upstream: SetRestBonus maintains the byte; the live value is on the player.
                player.rest_state,
            ),
        ),
        // Low word = gender + inebriation (drunk blur/slur); byte 3 is the PvP honor rank.
        (
            uf::FIELD_PLAYER_BYTES_3,
            packed_bytes(drunk_low, drunk_high, 0, player.honor.rank().rank),
        ),
        // Combat geometry/timing — public. upstream: Player::InitStatsForLevel (attack times are
        // floats). UNIT_FIELD_BASEATTACKTIME is public; RANGEDATTACKTIME is private (below).
        (uf::FIELD_UNIT_BOUNDINGRADIUS, geometry.0.to_bits()),
        (uf::FIELD_UNIT_COMBATREACH, geometry.1.to_bits()),
        (uf::FIELD_UNIT_BASEATTACKTIME, BASE_ATTACK_TIME_MS),
        (uf::FIELD_UNIT_MOD_CAST_SPEED, 1.0_f32.to_bits()),
        // Guild id/rank are public (the nameplate carries them).
        (uf::FIELD_PLAYER_GUILDID, player.guild_id),
        (uf::FIELD_PLAYER_GUILDRANK, player.guild_rank),
    ];
    // A live mount folds its display id in here so an observer who gains sight AFTER the mount was
    // applied sees the mounted model, not an unmounted humanoid moving at the mounted run speed.
    // Left unset (client default 0 = unmounted) when the unit isn't mounted. upstream:
    // `UNIT_FIELD_MOUNTDISPLAYID` in the create.
    if mount_display != 0 {
        fields.push((uf::FIELD_UNIT_MOUNTDISPLAYID, mount_display));
    }
    Ok(fields)
}

/// The `PRIVATE` / `OWNER_ONLY` half of a player's create block: the owning client only.
///
/// A foreign observer's create-block must omit these — upstream `Object::_SetCreateBits` sets a
/// field's mask bit only when `UpdateFields[idx].flags & visibleFlag`, and for a foreign target
/// `visibleFlag` is just `PUBLIC|DYNAMIC` (`UpdateFields.cpp` marks every field here
/// `UF_FLAG_PRIVATE`/`+OWNER_ONLY`). Without this gate every nearby player learned A's exact gold,
/// XP, honor totals, primary stats, resistances/armor and attack power (privacy + wire-size
/// regression). The `UF_FLAG_SPECIAL_INFO` exception (a hunter's Beast Lore/Empathy seeing stats)
/// is not modelled — no current content exercises it.
///
/// upstream: `Object::_SetCreateBits` / `GetUpdateFieldFlagsForTarget`
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
fn private_create_fields(player: &Player) -> Result<Vec<(u16, u32)>, BuildError> {
    /// The five primary attributes, in `UNIT_FIELD_STAT0` order.
    const STAT_NAMES: [&str; 5] = ["strength", "agility", "stamina", "intellect", "spirit"];
    let eff = player.equipped_stats();
    let gear_armor: u32 = player.active_equipped_items().map(|item| item.armor).sum();
    let pcts = player_combat_percentages(player);
    let base = [
        eff.strength,
        eff.agility,
        eff.stamina,
        eff.intellect,
        eff.spirit,
    ];
    let naked = [
        player.stats.strength,
        player.stats.agility,
        player.stats.stamina,
        player.stats.intellect,
        player.stats.spirit,
    ];
    let mut fields = Vec::with_capacity(48);
    for (slot, ((&worn, &bare), name)) in base.iter().zip(naked.iter()).zip(STAT_NAMES).enumerate()
    {
        let index = u16::try_from(slot).unwrap_or(0);
        // Primary attributes (base + gear/enchant).
        fields.push((uf::FIELD_UNIT_STAT0 + index, checked(worn, name)?));
        // The positive/negative stat modifiers the paperdoll breaks out on hover ("base (+N)" in
        // green): worn gear and permanent enchants raise each stat above the naked race/class
        // value, and the client derives the white base as `STAT - POSSTAT - NEGSTAT`. Without
        // these the whole stat shows as base with no item contribution. upstream:
        // PLAYER_FIELD_POSSTAT/NEGSTAT set by Player::UpdateStats.
        fields.push((
            uf::FIELD_PLAYER_POSSTAT0 + index,
            checked(worn.saturating_sub(bare), name)?,
        ));
        fields.push((
            uf::FIELD_PLAYER_NEGSTAT0 + index,
            checked(bare.saturating_sub(worn), name)?,
        ));
    }
    fields.extend([
        // Physical damage-done multiplier — the paperdoll divides the displayed weapon damage by
        // it (`minDamage / percent`), so an unset `0` makes the Damage/DPS tooltip read `1.#INF`.
        // It is `1.0` (100%) absent a damage-percent aura. The six magic schools share the field
        // row but only the spell-damage tooltips read them. upstream: Player::InitStatsForLevel
        // sets PLAYER_FIELD_MOD_DAMAGE_DONE_PCT = 1.0 per school.
        (uf::FIELD_PLAYER_MOD_DAMAGE_DONE_PCT, 1.0_f32.to_bits()),
        // The character-sheet combat percentages (melee/ranged crit, dodge, parry, block); unset
        // they read 0%. upstream: Player::UpdateDodge/Parry/Block/CritPercentage.
        (uf::FIELD_PLAYER_CRIT_PERCENTAGE, pcts.melee_crit.to_bits()),
        (
            uf::FIELD_PLAYER_RANGED_CRIT_PERCENTAGE,
            pcts.ranged_crit.to_bits(),
        ),
        (uf::FIELD_PLAYER_DODGE_PERCENTAGE, pcts.dodge.to_bits()),
        (uf::FIELD_PLAYER_PARRY_PERCENTAGE, pcts.parry.to_bits()),
        (uf::FIELD_PLAYER_BLOCK_PERCENTAGE, pcts.block.to_bits()),
        // The whole UNIT_FIELD_RESISTANCES row (index 0 = armor included) is private.
        (
            uf::FIELD_UNIT_RESISTANCES,
            checked(eff.agility * 2 + gear_armor, "armor")?,
        ),
        (uf::FIELD_UNIT_RANGEDATTACKTIME, BASE_ATTACK_TIME_MS),
        (
            uf::FIELD_UNIT_BASE_HEALTH,
            checked(player.base_health, "base_health")?,
        ),
        // Experience progress.
        (uf::FIELD_PLAYER_XP, checked(player.xp, "xp")?),
        (
            uf::FIELD_PLAYER_NEXT_LEVEL_XP,
            checked(player.next_level_xp, "next_level_xp")?,
        ),
        (
            uf::FIELD_PLAYER_FIELD_COINAGE,
            checked(player.money, "money")?,
        ),
        (
            uf::FIELD_PLAYER_WATCHED_FACTION_INDEX,
            player.watched_faction.cast_unsigned(),
        ),
        // The ammo stack loaded in the ranged weapon (PLAYER_AMMO_ID, field 1223). Without it a
        // relogging hunter's quiver reads empty client-side even though the server restored the
        // selection. upstream: LoadFromDB's `SetUInt32Value(PLAYER_AMMO_ID, …)` (Player.cpp:14280),
        // emitted by Object::BuildValuesUpdate.
        (
            uf::FIELD_PLAYER_AMMO_ID,
            checked(player.ammo_id, "ammo_id")?,
        ),
        (uf::FIELD_PLAYER_REST_STATE_EXPERIENCE, {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the rest pool is capped at 1.5 levels of XP"
            )]
            let rest = player.rest_bonus as u32;
            rest
        }),
    ]);
    fields.extend(resistance_create_fields(player)?);
    // Mana users carry their private base-mana field.
    if matches!(power_kind(player.class), PowerKind::Mana) {
        fields.push((
            uf::FIELD_UNIT_BASE_MANA,
            checked(player.max_power, "base_mana")?,
        ));
    }
    Ok(fields)
}

/// The six magic-school slots of `UNIT_FIELD_RESISTANCES`. Index 0 (armor) is written by
/// [`private_create_fields`], which owns the agility term that feeds it.
///
/// The whole row is private/owner-only. upstream: `Player::UpdateResistances`.
///
/// # Errors
/// Returns [`BuildError`] if a resistance does not fit a wire field.
fn resistance_create_fields(player: &Player) -> Result<Vec<(u16, u32)>, BuildError> {
    /// The six magic schools, in `UNIT_FIELD_RESISTANCES` order after armor at index 0.
    const RESIST_NAMES: [&str; 6] = [
        "holy_res",
        "fire_res",
        "nature_res",
        "frost_res",
        "shadow_res",
        "arcane_res",
    ];
    let resist = player.equipped_resistances();
    let mut fields = Vec::with_capacity(RESIST_NAMES.len());
    for (school, (&value, name)) in resist.iter().zip(RESIST_NAMES).enumerate() {
        let index = u16::try_from(school).unwrap_or(0) + 1;
        fields.push((uf::FIELD_UNIT_RESISTANCES + index, checked(value, name)?));
    }
    Ok(fields)
}

/// A player's PvP honor totals, for its own create block. The rank itself already rode
/// `PLAYER_BYTES_3` in [`public_create_fields`], which is public; these are private.
///
/// `PLAYER_FIELD_SESSION_KILLS` is the ONLY half-packed slot: upstream's
/// `SetUInt16Value(PLAYER_FIELD_SESSION_KILLS, 0, today_honorableKills)` writes at `offset * 16`,
/// so the honorable count is the LOW half and the dishonorable one the high. Every other total is a
/// plain `SetUInt32Value` dword. Packing the weekly totals as halves the other way round sent every
/// one of them wrong — a five-kill week reached the client as 327680.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHonor` (:6553-6567);
/// `Object::SetUInt16Value` (Object.cpp:903)
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "honor totals are non-negative and small"
)]
fn honor_create_fields(player: &Player, auto_release_map: bool) -> Vec<(u16, u32)> {
    let honor = &player.honor;
    vec![
        (
            uf::FIELD_PLAYER_FIELD_SESSION_KILLS,
            u32::from(honor.today_hk) | (u32::from(honor.today_dk) << 16),
        ),
        (
            uf::FIELD_PLAYER_FIELD_THIS_WEEK_KILLS,
            honor.this_week_kills,
        ),
        (
            uf::FIELD_PLAYER_FIELD_THIS_WEEK_CONTRIBUTION,
            honor.this_week_cp.max(0.0) as u32,
        ),
        (
            uf::FIELD_PLAYER_FIELD_YESTERDAY_KILLS,
            honor.yesterday_kills,
        ),
        (
            uf::FIELD_PLAYER_FIELD_YESTERDAY_CONTRIBUTION,
            honor.yesterday_cp.max(0.0) as u32,
        ),
        (
            uf::FIELD_PLAYER_FIELD_LAST_WEEK_KILLS,
            honor.last_week_kills,
        ),
        (
            uf::FIELD_PLAYER_FIELD_LAST_WEEK_CONTRIBUTION,
            honor.last_week_cp.max(0.0) as u32,
        ),
        (
            uf::FIELD_PLAYER_FIELD_LIFETIME_HONORABLE_KILLS,
            honor.lifetime_hk.min(i32::MAX.cast_unsigned()),
        ),
        (
            uf::FIELD_PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS,
            honor.lifetime_dk.min(i32::MAX.cast_unsigned()),
        ),
        (
            uf::FIELD_PLAYER_FIELD_BYTES2,
            packed_bytes(honor.rank_bar(), 0, 0, 0),
        ),
        // PLAYER_FIELD_BYTES: byte 0 the release-spirit timer (set if logging in as an unreleased
        // corpse), byte 1 combo points (0 — not persisted across logout), byte 2 the
        // multiple-action-bar toggles, byte 3 the highest honor rank. upstream: UpdateHonor's
        // SetByteValue(PLAYER_FIELD_BYTES, 3, GetHonorHighestRankInfo().rank) + the death/combo
        // bytes.
        (
            uf::FIELD_PLAYER_FIELD_BYTES,
            packed_bytes(
                if player.health == 0 && !player.is_ghost() && auto_release_map {
                    0x08 // PLAYER_FIELD_BYTE_RELEASE_TIMER
                } else {
                    0
                },
                0,
                player.action_bar,
                honor.highest_rank_info().rank,
            ),
        ),
    ]
}

/// The byte words and power pools every observer of a player reads.
///
/// # Errors
/// Returns [`BuildError`] if a pool does not fit a wire field.
fn state_create_fields(player: &Player) -> Result<Vec<(u16, u32)>, BuildError> {
    // `UNIT_FIELD_BYTES_2`: byte 0 the sheath state, byte 1 the misc flags. EVERY player carries
    // `UNIT_BYTE2_FLAG_SUPPORTABLE | UNIT_BYTE2_FLAG_UNK5` in byte 1 — upstream writes it in both
    // `Player::Create` (fresh character) and `Player::LoadFromDB` (every login), never
    // conditionally. Without it observers do not see the flag that "allows for being targeted for
    // healing/bandaging by friendlies" (`Unit.h:145`). Bytes 2 (pet flags) and 3 are
    // creature/pet-only.
    //
    // upstream: classic/src/game/Entities/Player.cpp [`Player::Create`] (:806) /
    // [`Player::LoadFromDB`] (:14256)
    let mut fields = vec![(
        uf::FIELD_UNIT_BYTES_2,
        packed_bytes(player.sheath_state, PLAYER_UNIT_BYTES_2_MISC_FLAGS, 0, 0),
    )];
    // Stand state, shapeshift form, and visibility flags (the stealth creep bit) share one word.
    if player.stand_state != 0 || player.shapeshift_form != 0 || player.vis_flags != 0 {
        fields.push((
            uf::FIELD_UNIT_BYTES_1,
            packed_bytes(
                player.stand_state,
                0,
                player.shapeshift_form,
                player.vis_flags,
            ),
        ));
    }
    // The class's active power resource: current and max in its own field slot.
    // upstream: Player::SetPowerType + UpdateMaxPower (rage capped at 1000 raw, energy at 100).
    let slot = u16::try_from(power_id(power_kind(player.class))).unwrap_or(0);
    fields.push((
        uf::FIELD_UNIT_POWER1 + slot,
        checked(player.power, "power")?,
    ));
    fields.push((
        uf::FIELD_UNIT_MAXPOWER1 + slot,
        checked(player.max_power, "max power")?,
    ));
    // A druid carries mana plus the form-only rage and energy pools, which the oracle pre-sizes at
    // create so a shapeshift has the max ready (other classes have a single power; the rest stay
    // 0). upstream: Player::InitStatsForLevel's SetMaxPower over every power (rage 1000 raw,
    // energy 100).
    if player.class == CLASS_DRUID {
        fields.push((
            uf::FIELD_UNIT_MAXPOWER1 + 1,
            checked(MAX_RAGE, "druid max rage")?,
        ));
        fields.push((
            uf::FIELD_UNIT_MAXPOWER1 + 3,
            checked(MAX_ENERGY, "druid max energy")?,
        ));
    }
    Ok(fields)
}

/// Melee attack power and the displayed damage ranges: AP/14 × speed + weapon (or bare-hand 1–2).
///
/// AP rides the equipped (gear-inclusive) Strength/Agility, not the bare class base, so worn gear
/// raises the create-block attack power exactly as the paperdoll recompute does. All of these are
/// private/owner-only (the paperdoll is the owner's).
///
/// upstream: `Player::UpdateAttackPowerAndDamage` + `CalculateMinMaxDamage`
fn paperdoll_create_fields(player: &Player) -> Vec<(u16, u32)> {
    let attack_power = melee_attack_power(
        player.class,
        player.level,
        &player.equipped_stats(),
        player.shapeshift_form,
    );
    // A cat / bear / dire bear shows the feral damage range at the form's speed, not the held
    // weapon's. upstream: `Player::CalculateMinMaxDamage`'s `IsAttackSpeedOverridenShapeShift` arm.
    let (weapon_min, weapon_max, speed) =
        if let Some(form_ms) = crate::entities::form_attack_time_ms(player.shapeshift_form) {
            let speed = to_f32(form_ms) / 1000.0;
            let (min, max) = crate::entities::feral_weapon_damage(player.level, speed);
            (min, max, speed)
        } else {
            player
                .main_hand()
                .map_or((1.0, 2.0, to_f32(BASE_ATTACK_TIME_MS) / 1000.0), |weapon| {
                    (
                        weapon.min_damage,
                        weapon.max_damage,
                        to_f32(weapon.delay_ms) / 1000.0,
                    )
                })
        };
    let ap_bonus = attack_power / 14.0 * speed;
    let mut fields = vec![
        (
            uf::FIELD_UNIT_ATTACK_POWER,
            float_to_int(attack_power).cast_unsigned(),
        ),
        (uf::FIELD_UNIT_MINDAMAGE, (weapon_min + ap_bonus).to_bits()),
        (uf::FIELD_UNIT_MAXDAMAGE, (weapon_max + ap_bonus).to_bits()),
    ];
    // The ranged paperdoll: RANGED attack power and the ranged-weapon damage range, including the
    // loaded ammo's own damage (`GetAmmoDPS` is 0 with none, so an unloaded weapon shows the
    // bare-weapon range). upstream: Player::UpdateAttackPowerAndDamage (ranged) +
    // CalculateMinMaxDamage(RANGED_ATTACK) + _ApplyAmmoBonuses.
    if let Some(ranged) = player.ranged_weapon().filter(|item| item.max_damage > 0.0) {
        let ranged_ap = ranged_attack_power(
            player.class,
            player.level,
            player.equipped_stats().agility,
            player.shapeshift_form,
        );
        let ranged_speed = to_f32(ranged.delay_ms) / 1000.0;
        let ranged_bonus = ranged_ap / 14.0 * ranged_speed;
        let (ammo_min, ammo_max) = super::ammo_damage_bonus(player);
        fields.extend([
            (
                uf::FIELD_UNIT_RANGED_ATTACK_POWER,
                float_to_int(ranged_ap).cast_unsigned(),
            ),
            (uf::FIELD_UNIT_RANGEDATTACKTIME, ranged.delay_ms),
            (
                uf::FIELD_UNIT_MINRANGEDDAMAGE,
                (ranged.min_damage + ranged_bonus + ammo_min * ranged_speed).to_bits(),
            ),
            (
                uf::FIELD_UNIT_MAXRANGEDDAMAGE,
                (ranged.max_damage + ranged_bonus + ammo_max * ranged_speed).to_bits(),
            ),
        ]);
    }
    // The off-hand paperdoll damage range when dual-wielding (its swing time rides the raw
    // `owner_raw_fields` patch). Off-hand swings take the 0.5 penalty.
    // upstream: Player::CalculateMinMaxDamage(OFF_ATTACK).
    if let Some(offhand) = offhand_weapon(player) {
        let offhand_bonus = attack_power / 14.0 * (to_f32(offhand.delay_ms) / 1000.0);
        #[expect(
            clippy::manual_midpoint,
            reason = "the off-hand penalty halves the damage; it is not an average of two values"
        )]
        fields.extend([
            (
                uf::FIELD_UNIT_MINOFFHANDDAMAGE,
                ((offhand.min_damage + offhand_bonus) * 0.5).to_bits(),
            ),
            (
                uf::FIELD_UNIT_MAXOFFHANDDAMAGE,
                ((offhand.max_damage + offhand_bonus) * 0.5).to_bits(),
            ),
        ]);
    }
    fields
}

/// Worn equipment (`PLAYER_VISIBLE_ITEM_*`): public fields every observer reads to render the
/// model's gear — the creator guid, the entry, both inspected enchant slots, the random property
/// and the suffix factor, all built by the one [`visible_item_fields`] mapping the partial updates
/// share.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SetVisibleItemSlot`
fn visible_gear_create_fields(player: &Player) -> Vec<(u16, u32)> {
    let mut fields = Vec::new();
    for item in &player.items {
        if item.bag != BUILTIN_BAG || item.slot > LAST_EQUIPMENT_SLOT {
            continue;
        }
        let Some(slot_fields) = visible_item_fields(Some(item)).slot_fields(item.slot) else {
            continue;
        };
        fields.extend(slot_fields);
    }
    fields
}

/// The owning client's own slots: the inventory-slot guids (the paper doll and bags resolve each
/// slot's guid against the item objects sent alongside), the known skills (the skills tab), and the
/// primary-profession slots left.
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
fn owned_slot_create_fields(
    player: &Player,
    dbc: &Dbc,
    max_primary_professions: u32,
) -> Result<Vec<(u16, u32)>, BuildError> {
    let mut fields = vec![(
        uf::FIELD_PLAYER_CHARACTER_POINTS2,
        checked(
            free_profession_points(player, dbc, max_primary_professions),
            "profession points",
        )?,
    )];
    for item in &player.items {
        if item.bag == BUILTIN_BAG {
            fields.extend(inv_slot_fields(item.slot, item.guid.raw())?);
        }
    }
    for (slot, rank) in player.skills.iter().enumerate() {
        // The skill id goes on the wire raw. The typed builder gated this on a closed `Skill`
        // enum, so a skill id the dependency did not name was silently dropped from the create and
        // never appeared in the client's skill tab.
        let Some(skill_fields) = skill_slot_fields(
            slot,
            rank.skill,
            // The client reads profession ranks (and gates the trade-skill window) from the step
            // half of the word; ranked skills re-derive it from their cap. upstream:
            // Player::_LoadSkills' MAKE_PAIR32(skill, step).
            dbc.skill_step_for_max(rank.skill, rank.max, player.race, player.class),
            rank.value,
            rank.max,
            // Transient skill buffs (SPELL_AURA_MOD_SKILL) the client adds onto the base value in
            // its skill tab. The packed word is signed, so a debuff's negative bonus is
            // bit-reinterpreted (not clamped).
            rank.perm_bonus.cast_unsigned(),
            rank.temp_bonus.cast_unsigned(),
        ) else {
            continue;
        };
        fields.extend(skill_fields);
    }
    Ok(fields)
}

/// An item's `UPDATETYPE_CREATE_OBJECT` block, as raw wire bytes.
///
/// This is the **only** item-create builder: the typed `Object::CreateObject` route it replaced
/// could not express `ITEM_FIELD_ENCHANTMENT`'s temp slot (fields 25/26/27) or the three
/// `PROP_ENCHANTMENT_SLOT_*` ids (31/34/37) — the typed `UpdateItem` builder has one enchant setter
/// and no raw-index escape — so an item created mid-session (looted, bought, taken from mail,
/// pulled out of buyback) reached the client without the sharpening stone / poison / shaman buff
/// on it, and without a random suffix's per-slot enchants, until the next relog rebuilt it through
/// the login path. Both halves now go through this one builder, so the two paths cannot disagree.
///
/// upstream: `Item::Create` + `Object::BuildCreateUpdateBlockForPlayer` — items are sent as
/// `UPDATETYPE_CREATE_OBJECT` (not `CREATE_OBJECT2`; only player/unit/GO-class guids upgrade) with
/// `UPDATEFLAG_ALL` and no movement. Only the non-zero fields enter the mask, as on the reference
/// (a fresh object's zero-valued sets are no-ops there).
pub(crate) fn item_block(
    item: &OwnedItem,
    owner: ObjectGuid,
    contained: ObjectGuid,
    prop_enchants: [u32; 3],
) -> Result<Vec<u8>, BuildError> {
    let (object_type, mut fields) = item_fields(item, owner, contained)?;
    fields.extend(item_raw_fields(item, prop_enchants));
    Ok(update_object::create_object_block(
        update_object::CreateKind::Object,
        item.guid.raw(),
        object_type,
        &update_object::all_only_movement(),
        &update_object::fields_block(&fields),
    ))
}

/// Item descriptor slots the typed `UpdateItem` builder cannot name: the temporary enchant
/// (`ITEM_FIELD_ENCHANTMENT` slot 1 — id, remaining duration ms, charges) and the three
/// `PROP_ENCHANTMENT_SLOT_0..2` ids a rolled random property applies (`prop_enchants`, resolved from
/// `ItemRandomProperties.dbc` by the caller). Without the temp slot a relog drops a weapon's
/// sharpening stone / poison / shaman buff from the item, so its tooltip line and glow vanish until
/// re-applied; without the PROP slots an "of the Bear" suffix's per-slot enchants are absent from the
/// object even though its `ITEM_FIELD_RANDOM_PROPERTIES_ID` is set.
///
/// `SetItemRandomProperties` writes the PROP slots with duration 0 and charges 0, so only the ids
/// enter the mask — a zero-valued set is a no-op on a fresh object upstream.
///
/// upstream: `Item::Create` writes every set enchant slot (`SetEnchantment`);
/// classic/src/game/Entities/Item.cpp `Item::SetItemRandomProperties`
fn item_raw_fields(item: &OwnedItem, prop_enchants: [u32; 3]) -> Vec<(u16, u32)> {
    /// `ITEM_FIELD_ENCHANTMENT` is 3 fields per slot from base 22; `TEMP_ENCHANTMENT_SLOT` is slot 1.
    const TEMP_ENCHANT_ID: u16 = 25;
    const TEMP_ENCHANT_DURATION: u16 = 26;
    const TEMP_ENCHANT_CHARGES: u16 = 27;
    /// The id field of `PROP_ENCHANTMENT_SLOT_0..2` (`Item.h` slots 3..5): 22 + slot * 3.
    const PROP_ENCHANT_IDS: [u16; 3] = [31, 34, 37];
    let mut fields = Vec::with_capacity(6);
    for (&index, &enchant) in PROP_ENCHANT_IDS.iter().zip(prop_enchants.iter()) {
        if enchant != 0 {
            fields.push((index, enchant));
        }
    }
    let Some(temp) = &item.temp_enchant else {
        return fields;
    };
    // The client counts the temp enchant down from the remaining duration in ms. The create block is
    // built at the current instant, so the remaining is `expires_at - now` (a wall-clock read here is
    // intentional — threading a timestamp would ripple through create_player into world.rs).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let remaining_ms =
        u32::try_from((temp.expires_at - now).max(0).saturating_mul(1000)).unwrap_or(u32::MAX);
    fields.extend([
        (TEMP_ENCHANT_ID, temp.id),
        (TEMP_ENCHANT_DURATION, remaining_ms),
        (TEMP_ENCHANT_CHARGES, 0),
    ]);
    fields
}

/// The three `PROP_ENCHANTMENT_SLOT_0..2` enchant ids a rolled random property applies, resolved
/// from `ItemRandomProperties.dbc`. The DBC row carries five enchant columns but classic writes only
/// the first three (`for i = PROP_ENCHANTMENT_SLOT_0; i < PROP_ENCHANTMENT_SLOT_0 + 3`), and
/// `!randomPropId` (a plain item) writes none — an unknown/zero property resolves to all zeroes,
/// which is the same no-op.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::SetItemRandomProperties`
pub(crate) fn prop_enchants(dbc: &Dbc, random_prop: u32) -> [u32; 3] {
    let [slot_0, slot_1, slot_2, _reserved_3, _reserved_4] =
        dbc.random_property_enchants(random_prop);
    [slot_0, slot_1, slot_2]
}

/// The object type and descriptor fields of an item (or bag → container) create. See
/// [`item_block`] for the field provenance.
///
/// Only the non-zero fields enter the mask, as on the reference: a fresh object's zero-valued sets
/// are no-ops there.
///
/// # Errors
/// Returns [`BuildError`] if a value does not fit a wire field.
fn item_fields(
    item: &OwnedItem,
    owner: ObjectGuid,
    contained: ObjectGuid,
) -> Result<(u8, Vec<(u16, u32)>), BuildError> {
    /// `TYPEMASK_OBJECT | TYPEMASK_ITEM`. upstream: ObjectGuid.h `TypeMask`.
    const TYPE_MASK_ITEM: u32 = 0x01 | 0x02;
    /// `TYPEMASK_OBJECT | TYPEMASK_ITEM | TYPEMASK_CONTAINER`.
    const TYPE_MASK_CONTAINER: u32 = TYPE_MASK_ITEM | 0x04;
    // Bags are containers: the same item fields plus `CONTAINER_FIELD_NUM_SLOTS`, under the
    // container object type (the bag UI reads its slot count from the object).
    let is_container = item.container_slots > 0;
    let (object_type, type_mask) = if is_container {
        (update_object::object_type::CONTAINER, TYPE_MASK_CONTAINER)
    } else {
        (update_object::object_type::ITEM, TYPE_MASK_ITEM)
    };
    let [guid_low, guid_high] = guid_fields(uf::FIELD_OBJECT_GUID, item.guid.raw());
    let [owner_low, owner_high] = guid_fields(uf::FIELD_ITEM_OWNER, owner.raw());
    let [contained_low, contained_high] = guid_fields(uf::FIELD_ITEM_CONTAINED, contained.raw());
    let mut fields = vec![
        guid_low,
        guid_high,
        (uf::FIELD_OBJECT_TYPE, type_mask),
        (uf::FIELD_OBJECT_ENTRY, checked(item.entry, "item entry")?),
        (uf::FIELD_OBJECT_SCALE_X, 1.0_f32.to_bits()),
        owner_low,
        owner_high,
        contained_low,
        contained_high,
        (
            uf::FIELD_ITEM_STACK_COUNT,
            checked(item.count, "item count")?,
        ),
    ];
    if is_container {
        fields.push((
            uf::FIELD_CONTAINER_NUM_SLOTS,
            u32::from(item.container_slots),
        ));
    } else {
        // The permanent enchant must ride the create block so the item's tooltip enchant line and
        // the weapon glow survive a relog (was omitted → the enchant only reached the client via
        // the transient post-enchant update). Field 22 = ITEM_FIELD_ENCHANTMENT +
        // PERM_ENCHANTMENT_SLOT(0). upstream: Item::Create writes every set enchant slot into the
        // create block.
        if item.perm_enchant != 0 {
            fields.push((uf::FIELD_ITEM_ENCHANTMENT, item.perm_enchant));
        }
        // The rolled random property drives the client's "of the …" suffix and the bonus it shows.
        if item.random_prop != 0 {
            fields.push((uf::FIELD_ITEM_RANDOM_PROPERTIES_ID, item.random_prop));
        }
        // The client gates "Use" on `ITEM_FIELD_SPELL_CHARGES` (-1 = consumable); a zero field
        // reads as "0 charges remaining" and blocks use. upstream: `Item::Create`.
        if item.spell_charges != 0 {
            fields.push((
                uf::FIELD_ITEM_SPELL_CHARGES,
                item.spell_charges.cast_unsigned(),
            ));
        }
        if item.duration > 0 {
            fields.push((
                uf::FIELD_ITEM_DURATION,
                checked(item.duration, "item duration")?,
            ));
        }
        // The dynamic flags (ITEM_DYNFLAG_WRAPPED) + the gift creator must ride the create block so
        // a wrapped gift renders as openable and shows "Gift from …" after a relog or when taken
        // from mail. upstream: Item::Create writes ITEM_FIELD_FLAGS + ITEM_FIELD_GIFTCREATOR.
        if item.dyn_flags != 0 {
            fields.push((uf::FIELD_ITEM_FLAGS, item.dyn_flags));
        }
        if item.gift_creator != ObjectGuid::EMPTY {
            fields.extend(guid_fields(
                uf::FIELD_ITEM_GIFTCREATOR,
                item.gift_creator.raw(),
            ));
        }
        // A letter copied out of mail carries its sender as creator and the mail id as its
        // body-text id, so the client shows the sender and the item-text query keeps serving its
        // text after a relog. upstream: Item::Create writes ITEM_FIELD_CREATOR +
        // ITEM_FIELD_ITEM_TEXT_ID.
        if item.creator != ObjectGuid::EMPTY {
            fields.extend(guid_fields(uf::FIELD_ITEM_CREATOR, item.creator.raw()));
        }
        if item.item_text_id != 0 {
            fields.push((uf::FIELD_ITEM_ITEM_TEXT_ID, item.item_text_id));
        }
    }
    if item.max_durability > 0 {
        fields.push((
            uf::FIELD_ITEM_DURABILITY,
            checked(item.durability, "item durability")?,
        ));
        fields.push((
            uf::FIELD_ITEM_MAXDURABILITY,
            checked(item.max_durability, "item max durability")?,
        ));
    }
    Ok((object_type, fields))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranged_attack_power_scales_agility_per_class() {
        // Hunter: level*2 + agility*2 - 10. At level 10, 50 agility → 20 + 100 - 10 = 110.
        assert!((ranged_attack_power(class::HUNTER, 10, 50, 0) - 110.0).abs() < f32::EPSILON);
        // Rogue and warrior: level + agility - 10. Level 10, 50 agi → 50.
        assert!((ranged_attack_power(class::ROGUE, 10, 50, 0) - 50.0).abs() < f32::EPSILON);
        assert!((ranged_attack_power(class::WARRIOR, 10, 50, 0) - 50.0).abs() < f32::EPSILON);
        // Everyone else: agility - 10, no level term. A mage at level 10 with 50 agi → 40.
        assert!((ranged_attack_power(class::MAGE, 10, 50, 0) - 40.0).abs() < f32::EPSILON);
        // A hunter's ranged AP outscales its agility twice as fast as a rogue's.
        let hunter_gain = ranged_attack_power(class::HUNTER, 1, 100, 0)
            - ranged_attack_power(class::HUNTER, 1, 0, 0);
        let rogue_gain = ranged_attack_power(class::ROGUE, 1, 100, 0)
            - ranged_attack_power(class::ROGUE, 1, 0, 0);
        assert!((hunter_gain - 2.0 * rogue_gain).abs() < f32::EPSILON);
    }

    #[test]
    fn cat_form_adds_agility_to_melee_ap_and_zeroes_ranged_ap() {
        let stats = crate::entities::Stats {
            strength: 50,
            agility: 80,
            stamina: 0,
            intellect: 0,
            spirit: 0,
        };

        let humanoid = melee_attack_power(class::DRUID, 40, &stats, 0);
        let cat = melee_attack_power(class::DRUID, 40, &stats, crate::spells::FORM_CAT);

        assert!((cat - humanoid - 80.0).abs() < f32::EPSILON);
        assert!(
            ranged_attack_power(class::DRUID, 40, 80, crate::spells::FORM_CAT).abs() < f32::EPSILON
        );
    }

    /// A relogging hunter's loaded ammo must ride its own create block, or the client shows an
    /// empty ammo slot and the ranged paperdoll loses the ammo DPS until the player re-selects a
    /// stack. `PLAYER_AMMO_ID` is field **1223**, confirmed four ways: `UpdateFields.h:245`'s
    /// `0x40B + UNIT_END` with `UNIT_END = 0xb6 + OBJECT_END(0x06)` = 188 → 1035 + 188;
    /// `UpdateFields.cpp:299`'s `0x4C7`; and `wow_world_messages`' own
    /// `set_player_ammo_id`/`player_ammo_id` pair, which write and read index 1223.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`'s
    /// `SetUInt32Value(PLAYER_AMMO_ID, fields[53].GetUInt32())` (:14280), which is what
    /// `Object::BuildValuesUpdate` then emits in the create block.
    #[tokio::test]
    #[ignore = "requires extracted DBCs (set MANGOS_DATA_DIR)"]
    async fn player_create_block_carries_the_loaded_ammo_id() {
        // Arrange: a dwarf hunter holding a stack of Rough Arrow (2512 — verified against the live
        // `vanilla.item_template`: class 6 Projectile / subclass 2 Arrow / inventorytype 24
        // INVTYPE_AMMO) as its selected ammo.
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("DBCs load");
        let mut player = Player::test_dummy();
        player.race = 3;
        player.class = 3;
        player.ammo_id = 2512;

        // Act
        let health = (player.health, player.max_health);
        let (opcode, body) = create_player(
            &player,
            &dbc,
            true,
            &crate::update::PLAYER_SPEEDS,
            1.0,
            (
                crate::update::DEFAULT_BOUNDING_RADIUS,
                crate::update::PLAYER_COMBAT_REACH,
            ),
            0,
            health,
            None,
            None,
            0,
            // The retail two primary-profession slots.
            2,
            None,
            false,
            &[],
        )
        .expect("the create-block builds")
        .remove(0);
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
        // The player's own block is the LAST: its carried items are created first, the order
        // `Player::BuildCreateUpdateBlockForPlayer` emits.
        let player_fields = crate::update::create_blocks_values(&body)
            .pop()
            .expect("a create body carries at least the player block");
        let word = |index: u16| {
            player_fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };

        // Assert: the player's own create carries PLAYER_AMMO_ID = 2512. The index is written
        // out rather than named, so moving the constant fails here.
        assert_eq!(
            word(1223),
            Some(2512),
            "PLAYER_AMMO_ID (field 1223) must carry the loaded ammo entry"
        );
    }

    /// Every player carries `UNIT_BYTE2_FLAG_SUPPORTABLE | UNIT_BYTE2_FLAG_UNK5` (0x08 | 0x20 =
    /// 0x28) in `UNIT_FIELD_BYTES_2` byte 1 — upstream writes it unconditionally in both
    /// `Player::Create` and `Player::LoadFromDB`, so it is on the field for every character, fresh
    /// or loaded. `SUPPORTABLE` is what lets a friendly target the player for healing/bandaging.
    ///
    /// `UNIT_FIELD_BYTES_2` is index **164**: `0x9e` (`UpdateFields.h`) + `OBJECT_END` 6.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::Create` (:806) /
    /// `Player::LoadFromDB` (:14256)
    #[tokio::test]
    async fn every_player_create_block_carries_the_supportable_misc_flags() {
        /// `UNIT_BYTE2_FLAG_SUPPORTABLE | UNIT_BYTE2_FLAG_UNK5` (`Unit.h:145,147`).
        const MISC_FLAGS: u8 = 0x08 | 0x20;

        // Arrange — a human warrior with weapons drawn (sheath state 1, byte 0).
        let mut dbc = Dbc::empty();
        dbc.push_race(1, 49, 50, 1);
        let mut player = Player::test_dummy();
        player.race = 1;
        player.class = 1;
        player.sheath_state = 1;

        // Act
        let health = (player.health, player.max_health);
        let (opcode, body) = create_player(
            &player,
            &dbc,
            true,
            &crate::update::PLAYER_SPEEDS,
            1.0,
            (
                crate::update::DEFAULT_BOUNDING_RADIUS,
                crate::update::PLAYER_COMBAT_REACH,
            ),
            0,
            health,
            None,
            None,
            0,
            // The retail two primary-profession slots.
            2,
            None,
            false,
            &[],
        )
        .expect("the create-block builds")
        .remove(0);
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
        // The player's own block is the LAST: its carried items are created first, the order
        // `Player::BuildCreateUpdateBlockForPlayer` emits.
        let player_fields = crate::update::create_blocks_values(&body)
            .pop()
            .expect("a create body carries at least the player block");
        let word = |index: u16| {
            player_fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };

        // Assert — byte 1 is 0x28 and byte 0 still carries the live sheath state. The index is
        // written out rather than named, so moving the constant fails here.
        assert_eq!(
            word(164),
            Some(u32::from(MISC_FLAGS) << 8 | 1),
            "UNIT_FIELD_BYTES_2 (index 164) must carry the sheath state in byte 0 and \
             SUPPORTABLE|UNK5 in byte 1 for EVERY player"
        );
    }

    /// The skill-bonus word a create carries: TEMPORARY bonus low, PERMANENT high.
    ///
    /// A REGRESSION PIN, and the create-path twin of
    /// `update::misc_updates::the_skill_bonus_word_is_temporary_low_permanent_high`. The typed
    /// `SkillInfo` packs its pair `(temporary << 16) | permanent`, but `MAKE_SKILL_BONUS(t, p)` is
    /// `MAKE_PAIR32(t, p)` = `t | (p << 16)`; upstream's own comments say "permanent bonus stored
    /// in high part" / "temporary/item bonus stored in low part". Filling the struct's fields by
    /// name sent both halves to the wrong place, so a +5 item bonus read back as +327680.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ModifySkillBonus` (:5566-5568);
    /// `MAKE_PAIR32` (shared/Common.h:105)
    /// upd-06: a player's create, its own login self-create included, is
    /// `UPDATETYPE_CREATE_OBJECT` (2). `Map::Add(Player*)` never raises `m_itsNewObject`, the only
    /// gate of the `CREATE_OBJECT2` promotion. The body opens u32 count, u8 has-transport, u8
    /// update type. upstream: classic/src/game/Maps/Map.cpp `Map::Add(Player*)` (:444-466);
    /// classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer` (:159-180).
    #[test]
    fn upd_06_a_player_create_is_create_object() {
        let mut dbc = Dbc::empty();
        dbc.push_race(1, 49, 50, 1);
        let mut player = Player::test_dummy();
        player.race = 1;
        player.class = 1;
        for controlled in [true, false] {
            let health = (player.health, player.max_health);
            let (_, body) = create_player(
                &player,
                &dbc,
                controlled,
                &crate::update::PLAYER_SPEEDS,
                1.0,
                (
                    crate::update::DEFAULT_BOUNDING_RADIUS,
                    crate::update::PLAYER_COMBAT_REACH,
                ),
                0,
                health,
                None,
                None,
                0,
                2,
                None,
                false,
                &[],
            )
            .expect("the create-block builds")
            .remove(0);
            assert_eq!(body.get(5), Some(&2), "controlled = {controlled}");
        }
    }

    #[test]
    fn the_create_block_puts_the_temporary_skill_bonus_in_the_low_half() {
        // Arrange — one skill carrying distinguishable permanent and temporary bonuses.
        let mut dbc = Dbc::empty();
        dbc.push_race(1, 49, 50, 1);
        let mut player = Player::test_dummy();
        player.race = 1;
        player.class = 1;
        player.skills = vec![crate::entities::SkillRank {
            skill: 95,
            value: 300,
            max: 300,
            perm_bonus: 5,
            temp_bonus: 2,
        }];

        // Act
        let health = (player.health, player.max_health);
        let (_, body) = create_player(
            &player,
            &dbc,
            true,
            &crate::update::PLAYER_SPEEDS,
            1.0,
            (
                crate::update::DEFAULT_BOUNDING_RADIUS,
                crate::update::PLAYER_COMBAT_REACH,
            ),
            0,
            health,
            None,
            None,
            0,
            2,
            None,
            false,
            &[],
        )
        .expect("the create-block builds")
        .remove(0);

        // Assert — slot 0's bonus word is `PLAYER_SKILL_INFO_1_1` (718) + 2.
        let fields = crate::update::create_block_values(&body);
        let value = |index: u16| {
            fields
                .iter()
                .find(|&&(at, _)| at == index)
                .map(|&(_, word)| word)
        };
        assert_eq!(
            value(720),
            Some(0x0005_0002),
            "temporary bonus low, permanent bonus high"
        );
    }

    /// The honor block a create carries, by descriptor index.
    ///
    /// A REGRESSION PIN, and the create-path twin of
    /// `update::misc_updates::session_kills_puts_the_honorable_count_in_the_low_half`. The typed
    /// `set_*_kills(a, b)` setters pack `(a << 16) | b`, so the FIRST argument is the HIGH half;
    /// `Object::SetUInt16Value(field, offset, v)` writes at `offset * 16`, so upstream's
    /// `SetUInt16Value(PLAYER_FIELD_SESSION_KILLS, 0, today_honorableKills)` puts the honorable
    /// count in the LOW half. The port passed `(hk, dk)` and swapped all four fields on the wire;
    /// the three weekly totals, which upstream writes as plain `SetUInt32Value` dwords, came out
    /// byte-swapped — a five-kill week reached the client as 327680.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHonor` (:6553-6567);
    /// `Object::SetUInt16Value` (Object.cpp:903)
    #[test]
    fn the_create_block_carries_the_honor_halves_the_way_upstream_writes_them() {
        // Arrange — a distinguishable count in every honor slot.
        let mut dbc = Dbc::empty();
        dbc.push_race(1, 49, 50, 1);
        let mut player = Player::test_dummy();
        player.race = 1;
        player.class = 1;
        player.honor.today_hk = 3;
        player.honor.today_dk = 1;
        player.honor.this_week_kills = 5;
        player.honor.yesterday_kills = 0x0001_0002;
        player.honor.last_week_kills = 9;

        // Act
        let health = (player.health, player.max_health);
        let (_, body) = create_player(
            &player,
            &dbc,
            true,
            &crate::update::PLAYER_SPEEDS,
            1.0,
            (
                crate::update::DEFAULT_BOUNDING_RADIUS,
                crate::update::PLAYER_COMBAT_REACH,
            ),
            0,
            health,
            None,
            None,
            0,
            2,
            None,
            false,
            &[],
        )
        .expect("the create-block builds")
        .remove(0);

        // Assert
        let fields = crate::update::create_block_values(&body);
        let value = |index: u16| {
            fields
                .iter()
                .find(|&&(at, _)| at == index)
                .map(|&(_, word)| word)
        };
        assert_eq!(
            value(1250),
            Some(0x0001_0003),
            "session kills: honorable is the LOW half, dishonorable the high"
        );
        assert_eq!(value(1253), Some(5), "this week is a plain dword");
        assert_eq!(value(1251), Some(0x0001_0002), "yesterday is a plain dword");
        assert_eq!(value(1252), Some(9), "last week is a plain dword");
    }

    /// Decodes a values block (a [`values_block_bytes`] body: block-count byte, mask words, then one
    /// word per set mask bit) into its `(field index, word)` pairs. A local copy of the decoder the
    /// `update` and `update::field_updates` test modules use — both are private to their own
    /// `mod tests`.
    fn values_block_fields(block: &[u8]) -> Vec<(u16, u32)> {
        let (&count, rest) = block.split_first().expect("the block-count byte");
        let (mask, values) = rest.split_at(usize::from(count) * 4);
        let mut values = values.as_chunks::<4>().0.iter();
        let mut fields = Vec::new();
        for (word_index, mask_word) in mask.as_chunks::<4>().0.iter().enumerate() {
            let mask_word = u32::from_le_bytes(*mask_word);
            let base = u16::try_from(word_index).expect("mask word index fits a u16") * 32;
            for bit in 0..32_u16 {
                if mask_word & (1_u32 << bit) == 0 {
                    continue;
                }
                let value = values.next().expect("one value word per set mask bit");
                fields.push((base + bit, u32::from_le_bytes(*value)));
            }
        }
        fields
    }

    /// Strips an item create block's header — the create-kind byte, the packed guid, the object-type
    /// byte and the five-byte `UPDATEFLAG_ALL`-only movement block — leaving the values block.
    fn item_block_values(block: &[u8], item_guid: ObjectGuid) -> Vec<(u16, u32)> {
        let mut packed = Vec::new();
        wire::write_packed_guid(item_guid.raw(), &mut packed);
        let header = 1 + packed.len() + 1 + update_object::all_only_movement().len();
        values_block_fields(
            block
                .get(header..)
                .expect("the values block follows the header"),
        )
    }

    /// A rolled random property's three `PROP_ENCHANTMENT_SLOT_0..2` enchant ids must ride the item
    /// create block, so an "of the Bear" suffix's per-slot enchants are on the object the client
    /// creates at login — not only its `ITEM_FIELD_RANDOM_PROPERTIES_ID`.
    ///
    /// Field layout pinned against `UpdateFields.h`: `ITEM_FIELD_ENCHANTMENT` = `OBJECT_END`(6) +
    /// 0x10 = 22, three words per slot (`MAX_ENCHANTMENT_OFFSET`: id, duration, charges), so
    /// `PROP_ENCHANTMENT_SLOT_0..2` (`Item.h` 3..5) are 31/34/37. Only the ids are written —
    /// `SetItemRandomProperties` passes duration 0 and charges 0, which stay out of the mask exactly
    /// as a fresh object's zero-valued sets do upstream.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::SetItemRandomProperties`
    #[test]
    fn item_create_block_carries_the_random_property_enchant_slots() {
        use crate::entities::OwnedItem;
        use shared::HighGuid;

        // Arrange: a randomly-suffixed weapon whose property resolves to two enchant ids (the third
        // DBC column is empty, as most `ItemRandomProperties` rows are).
        let owner = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut item = OwnedItem::test_dummy(11);
        item.entry = 2488;
        item.count = 1;
        item.random_prop = 863;

        // Act
        let block =
            item_block(&item, owner, owner, [1503, 1504, 0]).expect("the item create builds");
        let fields = item_block_values(&block, item.guid);
        let word = |index: u16| {
            fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };

        // Assert
        assert_eq!(word(44), Some(863), "ITEM_FIELD_RANDOM_PROPERTIES_ID");
        assert_eq!(word(31), Some(1503), "PROP_ENCHANTMENT_SLOT_0 id");
        assert_eq!(word(34), Some(1504), "PROP_ENCHANTMENT_SLOT_1 id");
        assert_eq!(
            word(37),
            None,
            "an empty PROP_ENCHANTMENT_SLOT_2 stays unset"
        );
        assert_eq!(
            word(32),
            None,
            "PROP_ENCHANTMENT_SLOT_0 duration stays unset"
        );
        assert_eq!(
            word(33),
            None,
            "PROP_ENCHANTMENT_SLOT_0 charges stays unset"
        );
    }
}
