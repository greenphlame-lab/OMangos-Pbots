//! Building the `SMSG_UPDATE_OBJECT` create-block that materialises a player in the client.
//!
//! upstream: classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer`
//!
//! The values block is the typed `UpdateMask::Player(UpdatePlayer)` (the crate owns the field-mask bits
//! and serialization); the movement block carries the player's position and base speeds. Display id and
//! faction come from `ChrRaces` via the [`Dbc`] store.

use crate::motion::move_spline::Facing;

#[cfg(test)]
use crate::entities::{Player, Stats};
#[cfg(test)]
use dbc::Dbc;
#[cfg(test)]
use shared::ObjectGuid;
#[cfg(test)]
use wire::Vector3d;
use wire::server::monster_move;
use wire::server::update_object;

mod player_create;
pub use player_create::{
    combat_percentage_fields, combat_percentages_update, create_player, player_combat_percentages,
    player_melee_attack_power, player_melee_attack_power_with, player_ranged_attack_power,
    player_ranged_attack_power_with, stat_fields, stat_update,
};
pub(crate) use player_create::{item_block, player_combat_percentages_with_agility, prop_enchants};

mod misc_updates;
pub use misc_updates::{
    drunk_bytes, drunk_update, honor_update, player_field_bytes_update, player_flags_update,
    skill_bonus_update, skill_value_update,
};

mod movement;
pub(crate) use movement::spline_duration_ms;
pub use movement::{
    charge_move, charge_path, create_facing_move, create_point_move, create_run_move,
    create_run_move_at, create_run_path, mount_display_update, taxi_flight_move, walk_leg_ms,
};

pub mod field_visibility;

mod object_create;
pub use object_create::{
    CreatureObserver, GO_DYNFLAG_LO_ACTIVATE, GO_DYNFLAG_LO_SPARKLE, changed_descriptor_fields,
    corpse_object, create_creature, create_dynamic_object, create_gameobject, create_transport,
    creature_descriptor, creature_extra_fields, dynobject_type, gameobject_dyn_flags,
    gameobject_rotation_fields,
};

mod combat_wire;
pub use combat_wire::{
    CastTargets, MeleeSwingReport, SMSG_ATTACKERSTATEUPDATE, SMSG_CAST_RESULT,
    SMSG_PERIODICAURALOG, attack_start, attack_stop, cast_result_fail, cast_result_ok,
    combo_update, log_xp_gain, melee_swing, melee_swing_report, periodic_aura_log,
    spell_damage_log, spell_energize_log, spell_go, spell_go_multi, spell_heal_log, spell_log_miss,
    spell_start, spell_start_with_targets,
};

mod field_updates;
pub use field_updates::VisibleGear;
pub use field_updates::{
    ammo_damage_bonus, ammo_update, coinage_update, container_slot_fields, duel_fields_update,
    durability_update, dynamic_flags_update, farsight_update, free_profession_points,
    guild_fields_update, health_update, inv_slot_clear, inv_slots_update, item_push,
    item_push_created, level_up_update, max_primary_professions, max_vitals_update,
    new_bag_item_update, new_item_update, power_update, power_update_of, profession_points_update,
    spell_charges_update, stack_count_update, unit_bytes1_update, unplaced_item_update,
    visible_item_fields, visible_item_update, weapon_stats_update, xp_update,
};

/// The built-in container index (`INVENTORY_SLOT_BAG_0`): equipment, bag slots, and the backpack.
pub(crate) const BUILTIN_BAG: u8 = 255;
/// Equipment slots run 0–18 (head … tabard); only those carry a visible (worn) item.
pub(crate) const LAST_EQUIPMENT_SLOT: u8 = 18;

// Base vanilla movement speeds (yards/second). upstream: classic/src/game/Movement (`baseMoveSpeed`).
pub(crate) const WALK_SPEED: f32 = 2.5;
pub(crate) const RUN_SPEED: f32 = 7.0;
const RUN_BACK_SPEED: f32 = 4.5;
const SWIM_SPEED: f32 = 4.722_222;
const SWIM_BACK_SPEED: f32 = 2.5;
// The 1.12 client/server use the literal `3.141594f` here, one ULP off `std::f32::consts::PI`
// (wire bytes e00f4940 vs db0f4940); match the reference so the create block is byte-identical.
const TURN_RATE: f32 = 3.141_594;

/// The per-launch spline-id source. Every `MoveSplineInit::Launch` (and `Stop`) takes a fresh,
/// strictly-increasing id from a process-wide counter — `static thread_local uint32 splineCounter =
/// 1; args.splineId = splineCounter++`. The port uses a single process-global atomic (stronger than
/// C++'s per-thread counter: ids are unique across the whole server, not just per map thread), so
/// every broadcast leg carries a unique id rather than the old constant `guid.counter()`. The 1.12
/// client overrides its stored spline on each `SMSG_MONSTER_MOVE`, so the value itself is bookkeeping;
/// what matters is that successive legs no longer collide on one id. upstream:
/// `Movement/MoveSplineInit.cpp` (`splineCounter`).
static SPLINE_COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Hand out the next per-launch spline id (post-increment, starting at 1 — matches `splineCounter++`).
/// upstream: `MoveSplineInit::Launch` (`args.splineId = splineCounter++`).
#[must_use]
pub fn next_spline_id() -> u32 {
    SPLINE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Maps a [`Facing`] to the hand-written linear-body facing payload. upstream: the same
/// `Mask_Final_Facing` switch, for the multi-point `WriteLinearPath` head.
pub(crate) fn linear_facing(facing: Facing) -> monster_move::MonsterMoveFacing {
    match facing {
        Facing::Tangent => monster_move::MonsterMoveFacing::None,
        Facing::Angle(angle) => monster_move::MonsterMoveFacing::Angle(angle),
        Facing::Spot(spot) => monster_move::MonsterMoveFacing::Spot(spot.x, spot.y, spot.z),
        Facing::Target(target) => monster_move::MonsterMoveFacing::Target(target.raw()),
    }
}

// Unit geometry and timing defaults. upstream: Player::InitStatsForLevel / ObjectDefines.h.
pub(crate) const DEFAULT_BOUNDING_RADIUS: f32 = 0.389;
pub(crate) const PLAYER_COMBAT_REACH: f32 = 1.5;
pub(crate) const BASE_ATTACK_TIME_MS: u32 = 2000;

/// `CLASS_DRUID` — the only class carrying secondary (shapeshift-form) power pools.
pub(crate) const CLASS_DRUID: u8 = 11;
/// Raw max rage (the client divides by 10 for the displayed 0–100). upstream: the `POWER_RAGE`
/// create power.
pub(crate) const MAX_RAGE: u32 = 1000;
/// Max energy. upstream: the `POWER_ENERGY` create power.
pub(crate) const MAX_ENERGY: u32 = 100;
/// `UNIT_BYTE2_FLAG_AURAS` (`UNIT_FIELD_BYTES_2` misc-flags byte) — a creature/pet shows its auras as
/// positive and lets them be dispelled. upstream: Unit.h.
pub(crate) const UNIT_BYTE2_FLAG_AURAS: u8 = 0x10;
/// `UNIT_FIELD_BYTES_2` **byte 1** for every player: `UNIT_BYTE2_FLAG_SUPPORTABLE` (0x08, "allows
/// for being targeted for healing/bandaging by friendlies") `| UNIT_BYTE2_FLAG_UNK5` (0x20, "show
/// negative auras as positive"). Written unconditionally for every character — on create and on
/// every login — so anything that rewrites the word (the sheath toggle) must carry it along.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::Create`] (:806) /
/// [`Player::LoadFromDB`] (:14256)
pub(crate) const PLAYER_UNIT_BYTES_2_MISC_FLAGS: u8 = 0x08 | 0x20;

/// The wire value for an attack-time field (`UNIT_FIELD_BASEATTACKTIME` / `RANGEDATTACKTIME`).
///
/// These are integer millisecond counts in the client (`Unit::SetAttackTime` →
/// `SetUInt32Value`), and the client divides by 1000 for the displayed swing speed — they are NOT
/// floats. The crate's setter takes `i32`, so reinterpret the `u32` ms count's bits.
pub(crate) fn attack_time_field(ms: u32) -> i32 {
    i32::from_ne_bytes(ms.to_ne_bytes())
}

/// Widens a millisecond count into the `f32` the attack-time wire fields use.
// Attack times are a few thousand ms, far inside f32's exact-integer range.
#[expect(clippy::cast_precision_loss)]
pub(crate) fn to_f32(value: u32) -> f32 {
    value as f32
}

/// Truncates a small non-negative `f32` (an attack-power value) into the wire's `i32`.
// Attack power is a small bounded stat-derived value, so the cast cannot truncate meaningfully.
#[expect(clippy::cast_possible_truncation)]
pub(crate) fn float_to_int(value: f32) -> i32 {
    value.max(0.0) as i32
}

/// An error building a player's create-block.
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// A slot index is past the descriptor array it addresses (an inventory slot, a visible-item
    /// slot). The identity bytes are NOT checked here: race/class/gender are DBC keys, and the
    /// `ChrRaces` lookup below is what decides whether one is real.
    #[error("invalid {field} id {value} for a player object")]
    InvalidEnum {
        /// Which field was invalid.
        field: &'static str,
        /// The offending id.
        value: u8,
    },
    /// `ChrRaces` has no row for the player's race (so no display id / faction).
    #[error("no ChrRaces row for race {0}")]
    UnknownRace(u8),
    /// A vital/attribute value does not fit the wire's `i32` field.
    #[error("player field `{field}` value {value} does not fit a wire field")]
    OutOfRange {
        /// Which field overflowed.
        field: &'static str,
        /// The offending value.
        value: u32,
    },
    /// The typed values block could not be serialized (writing into a `Vec` — never in practice).
    #[error("could not serialize a values block: {0}")]
    Serialize(#[from] std::io::Error),
}

/// A player's six base creation speeds, in wire order. upstream: `Player::InitStatsForLevel`.
/// The live create derives `run` from the unit's current speed rate (speed auras / mounts).
pub(crate) const PLAYER_SPEEDS: update_object::CreateSpeeds = update_object::CreateSpeeds {
    walk: WALK_SPEED,
    run: RUN_SPEED,
    run_back: RUN_BACK_SPEED,
    swim: SWIM_SPEED,
    swim_back: SWIM_BACK_SPEED,
    turn_rate: TURN_RATE,
};

/// The movement block for a living unit (player or creature) at `position`, carrying the base speeds.
/// `controlled` sets the `SELF` flag for the recipient's own character.
/// A creature's in-flight walk leg, included in creates sent mid-movement so a late
/// observer's client resumes the spline instead of seeing the unit frozen at the leg's
/// start until the next leg begins.
///
/// upstream: `Object::BuildMovementUpdate`'s `MOVEFLAG_SPLINE_ENABLED` arm →
/// `PacketBuilder::WriteCreate`.
pub struct InFlightLeg {
    /// Where the leg departs (the unit's parked position).
    pub start: (f32, f32, f32),
    /// The leg's destination waypoint.
    pub dest: (f32, f32, f32),
    /// The whole leg's duration (ms).
    pub duration_ms: u32,
    /// How far into the leg the unit is (ms).
    pub elapsed_ms: u32,
    /// The spline id — the same per-launch id the leg's own `SMSG_MONSTER_MOVE` carried (assigned by
    /// [`next_spline_id`] at launch), so the client's spline bookkeeping lines up.
    pub id: u32,
}

/// A creature create's `moveFlags` word and, when the unit is mid-leg, the in-flight spline block
/// that rides between the six speeds and `UPDATEFLAG_ALL`'s constant.
///
/// A walking spline leg carries `WALK_MODE | SPLINE_ENABLED | FORWARD`, the spline's node list
/// opening at the leg's start, and the elapsed/duration clock — the client resumes mid-leg.
///
/// The nodes are `InitLinear`'s three-point form: the leg's start (`args.path[0]` is the real
/// position), the destination control point, then the virtual point `InitLinear` appends
/// (`points[count] = controls[count - 1]`), its z broken by `+0.02`. The 1.12 client copies the run
/// back as its internal spline array: two bare waypoints underflow its segment-index math and crash
/// it (field crash ERROR #132, a copy loop with count 0xFFFFFFFF), and a zero offset between
/// consecutive nodes corrupts the spline at parse and crashes it ~250 ms into evaluation (the
/// second field crash). Classic's `spline.cpp:52-53` selects `InitCatmullRom` even for linear mode
/// and would produce a different array — see
/// [`spline_create_block_with_points`](wire::server::update_object::spline_create_block_with_points),
/// which records the disagreement. This path is not currently reached: its only caller passes no
/// leg.
///
/// upstream: `MoveSplineInit::Launch` (the moveFlags block) + `PacketBuilder::WriteCreate` +
/// `spline.cpp` `InitLinear`; `Unit::SetHover` for the hover bit.
pub(crate) fn living_movement_flags(
    hover: bool,
    levitating: bool,
    leg: Option<&InFlightLeg>,
) -> (u32, Option<Vec<u8>>) {
    let mut flags = 0;
    if hover {
        flags |= wire::MOVEFLAG_HOVER;
    }
    // upstream: `Unit::SetLevitate` (`m_movementInfo.AddMovementFlag(MOVEFLAG_LEVITATING)`).
    if levitating {
        flags |= wire::MOVEFLAG_LEVITATING;
    }
    let Some(leg) = leg else {
        return (flags, None);
    };
    flags |= wire::MOVEFLAG_FORWARD | wire::MOVEFLAG_WALK_MODE | wire::MOVEFLAG_SPLINE_ENABLED;
    let block = update_object::spline_create_block_with_points(
        0, // spline flags: a walk leg sets none
        leg.elapsed_ms,
        leg.duration_ms,
        leg.id,
        &[
            leg.start,
            leg.dest,
            (leg.dest.0, leg.dest.1, leg.dest.2 + 0.02),
        ],
        leg.dest,
    );
    (flags, Some(block))
}

/// Packs four bytes into the dword `SetByteValue(field, i, b)` addresses byte-wise.
pub(crate) const fn packed_bytes(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    (b0 as u32) | ((b1 as u32) << 8) | ((b2 as u32) << 16) | ((b3 as u32) << 24)
}

/// The `u32` wire word for a vital that must fit the descriptor field's signed range — the same
/// `i32::try_from` gate the typed setters applied, kept so an out-of-range template value is still
/// a [`BuildError`] rather than a silently negative field.
pub(crate) fn checked(value: u32, name: &'static str) -> Result<u32, BuildError> {
    field(value, name).map(|narrowed| u32::from_ne_bytes(narrowed.to_ne_bytes()))
}

/// Narrows a vital/attribute into the `i32` the wire fields use.
pub(crate) fn field(value: u32, name: &'static str) -> Result<i32, BuildError> {
    i32::try_from(value)
        .ok()
        .ok_or(BuildError::OutOfRange { field: name, value })
}

#[cfg(test)]
/// The descriptor fields of a single-object create body, parsed the way the client parses it.
///
/// `[count u32][has_transport u8]` then one block: `[update_type u8][packed guid][type id u8]
/// [movement block][values block]`. The movement block's length is decided by its own leading
/// update-flags byte, so the values block's offset is computable rather than guessable — an
/// earlier attempt scanned for the first offset whose lengths happened to add up and silently
/// decoded a movement block as a mask.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildMovementUpdate` (the flag arms)
pub(crate) fn create_block_values(body: &[u8]) -> Vec<(u16, u32)> {
    create_blocks(body)
        .into_iter()
        .next()
        .map(|block| block.fields)
        .unwrap_or_default()
}

/// Every block's descriptor fields, in the order the body carries them.
///
/// A create body holds `[count u32][has_transport u8]` and then `count` blocks. A player's own
/// create is the LAST block — the carried items are created first, the order
/// `Player::BuildCreateUpdateBlockForPlayer` emits — so a test that wants the player's fields takes
/// the last entry.
#[cfg(test)]
pub(crate) fn create_blocks_values(body: &[u8]) -> Vec<Vec<(u16, u32)>> {
    create_blocks(body)
        .into_iter()
        .map(|block| block.fields)
        .collect()
}

/// One decoded create block: its descriptor fields, and the six creation speeds when it carried a
/// `UPDATEFLAG_LIVING` movement block.
#[cfg(test)]
pub(crate) struct CreateBlock {
    /// The `(field index, value)` pairs the values block set.
    pub(crate) fields: Vec<(u16, u32)>,
    /// `walk, run, run_back, swim, swim_back, turn_rate`, or `None` for a non-living block.
    pub(crate) speeds: Option<[f32; 6]>,
}

/// Walks a create body into its blocks.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildMovementUpdate` (the flag arms)
#[cfg(test)]
pub(crate) fn create_blocks(body: &[u8]) -> Vec<CreateBlock> {
    /// `UPDATEFLAG_TRANSPORT`.
    const TRANSPORT: u8 = 0x02;
    /// `UPDATEFLAG_HAS_ATTACKING_TARGET`.
    const HAS_ATTACKING_TARGET: u8 = 0x04;
    /// `UPDATEFLAG_HIGHGUID`.
    const HIGHGUID: u8 = 0x08;
    /// `UPDATEFLAG_ALL`.
    const ALL: u8 = 0x10;
    /// `UPDATEFLAG_LIVING`.
    const LIVING: u8 = 0x20;
    /// `UPDATEFLAG_HAS_POSITION`.
    const HAS_POSITION: u8 = 0x40;

    let byte_at = |at: usize| body.get(at).copied().expect("the create body is complete");

    let count = u32::from_le_bytes(
        body.get(..4)
            .and_then(|head| <[u8; 4]>::try_from(head).ok())
            .expect("a create body opens with its block count"),
    );
    let mut at = 4 + 1; // block count, has-transport
    let mut blocks = Vec::with_capacity(count as usize);
    for _ in 0..count {
        at += 1; // the update type
        at += 1 + u32::from(byte_at(at)).count_ones() as usize; // the packed guid
        at += 1; // the type id

        let flags = byte_at(at);
        at += 1;
        let mut speeds = None;
        if flags & LIVING != 0 {
            // The `MovementInfo` is variable-length (transport, pitch, fall time and spline
            // elevation are all conditional on its own flags word), so it is measured by reading it
            // back with the same parser that wrote it, then the six creation speeds.
            let mut cursor = body
                .get(at..)
                .expect("the movement block follows the type id");
            let before = cursor.len();
            wire::read_movement_info(&mut cursor).expect("the create's MovementInfo parses");
            at += before - cursor.len();
            let mut read = [0.0_f32; 6]; // walk, run, run-back, swim, swim-back, turn rate
            for slot in &mut read {
                *slot = f32::from_le_bytes(
                    body.get(at..at + 4)
                        .and_then(|word| <[u8; 4]>::try_from(word).ok())
                        .expect("the six creation speeds follow the MovementInfo"),
                );
                at += 4;
            }
            speeds = Some(read);
            // An in-flight spline block would ride here, between the speeds and `ALL`'s constant,
            // when the mover carries `MOVEFLAG_SPLINE_ENABLED`. No create this decodes carries one.
        } else if flags & HAS_POSITION != 0 {
            // `else if`: a unit's flags carry HAS_POSITION too, but the LIVING arm wins.
            at += 16; // x, y, z, orientation
        }
        if flags & HIGHGUID != 0 {
            at += 4;
        }
        if flags & ALL != 0 {
            at += 4; // the constant 1
        }
        if flags & HAS_ATTACKING_TARGET != 0 {
            at += 1 + u32::from(byte_at(at)).count_ones() as usize; // the victim's packed guid
        }
        if flags & TRANSPORT != 0 {
            at += 4; // the path-progress stamp
        }

        let words = usize::from(byte_at(at));
        at += 1;
        let mask: Vec<u32> = body
            .get(at..at + words * 4)
            .expect("the mask words follow the block count")
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        at += words * 4;
        let mut fields = Vec::new();
        for (word_index, word) in mask.iter().enumerate() {
            for bit in 0..32_u16 {
                if word & (1_u32 << bit) == 0 {
                    continue;
                }
                let value = body
                    .get(at..at + 4)
                    .and_then(|slot| <[u8; 4]>::try_from(slot).ok())
                    .expect("one value per set mask bit");
                at += 4;
                let index = u16::try_from(word_index).expect("word index fits a u16") * 32 + bit;
                fields.push((index, u32::from_le_bytes(value)));
            }
        }
        blocks.push(CreateBlock { fields, speeds });
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::entities::{Appearance, Position};

    #[test]
    fn gameobject_create_carries_the_full_rotation_quaternion() {
        use shared::HighGuid;
        // upstream: GameObject::Create writes all four GAMEOBJECT_ROTATION slots into the create
        // block. Regression: the yaw-bearing slots 2/3 must ride the create, not a follow-up
        // values-update — the 1.12 client bakes a GO's transform on create and ignores a later
        // rotation update, so a split renders it at the wrong facing (the Altar of Zanza spawned
        // ~110° off, confirmed live).
        let object = crate::entities::GameObject {
            guid: ObjectGuid::from_high_counter(HighGuid::GameObject, 10089),
            entry: 180_367,
            position: Position {
                map: 0,
                zone: 0,
                x: -11809.9,
                y: 1367.05,
                z: 0.503,
                orientation: -1.937,
            },
            // The Altar of Zanza's pure-yaw quaternion (rotation0/1 = 0, 2/3 bear the facing).
            rotation: [0.0, 0.0, -0.824_126, 0.566_406],
            display_id: 259,
            go_type: crate::entities::go_type::GENERIC,
            faction: 0,
            flags: 0,
            size: 1.0,
            data: [0; 24],
            state: 1,
            anim_progress: 100,
            level: 0,
            hidden: false,
            active: false,
            respawn_secs: 0,
            script_spawn_secs: None,
        };

        let (opcode, body) =
            create_gameobject(&object, 0, 0, true).expect("build the game object create body");
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);

        let contains = |needle: [u8; 4]| body.windows(4).any(|window| window == needle);
        // Both yaw-bearing quaternion slots ride the create body.
        assert!(
            contains((-0.824_126_f32).to_bits().to_le_bytes()),
            "rotation slot 2 must ride the create block"
        );
        assert!(
            contains(0.566_406_f32.to_bits().to_le_bytes()),
            "rotation slot 3 must ride the create block"
        );
        // The movement block carries the facing (HAS_POSITION), positioning the object.
        assert!(
            contains((-1.937_f32).to_le_bytes()),
            "the facing must ride the create movement block"
        );

        // …and the whole gameobject block by LITERAL index. Naming the constants the writer
        // uses would move both sides together, which pins nothing. These are `OBJECT_FIELD_ENTRY`
        // 3, and `OBJECT_END`(6) + the `GAMEOBJECT_*` offsets: ROTATION +0x04, POS_X +0x09,
        // ANIMPROGRESS +0x12.
        // upstream: classic/src/game/Entities/UpdateFields.h:275-285
        let fields = create_block_values(&body);
        let word = |index: u16| {
            fields
                .iter()
                .find(|&&(at, _)| at == index)
                .map(|&(_, value)| value)
        };
        assert_eq!(word(3), Some(180_367), "OBJECT_FIELD_ENTRY");
        assert_eq!(
            word(10 + 2),
            Some((-0.824_126_f32).to_bits()),
            "the stored yaw slots follow GAMEOBJECT_ROTATION (10), not a follow-up packet"
        );
        assert_eq!(word(10 + 3), Some(0.566_406_f32.to_bits()));
        assert_eq!(
            word(10),
            Some(0),
            "rotation slot 0 rides the create even at zero, as the reference writes it"
        );
        assert_eq!(word(24), Some(100), "GAMEOBJECT_ANIMPROGRESS");
        assert_eq!(word(15), Some((-11809.9_f32).to_bits()), "GAMEOBJECT_POS_X");
    }

    #[test]
    fn corpse_create_carries_the_worn_gear_words() {
        use shared::HighGuid;
        // upstream: Player::CreateCorpse writes every CORPSE_FIELD_ITEM word before the corpse is
        // registered, so the reference's create block always carries the worn gear. Regression:
        // the 1.12 client bakes a corpse's appearance on create and ignores a later item-word
        // values-update — the same split that rendered game objects at the wrong facing.
        // Gear words are `display_id | inventory_type << 24` (see PlayerCorpse::equipment).
        let chest_word = 0xDE4 | (0x5 << 24);
        let cloak_word = 0x371A | (0x10 << 24);
        let corpse = crate::entities::PlayerCorpse {
            guid: ObjectGuid::from_high_counter(HighGuid::Corpse, 7),
            owner: ObjectGuid::from_high_counter(HighGuid::Player, 3),
            position: Position {
                map: 0,
                zone: 12,
                x: -8949.95,
                y: -132.49,
                z: 83.53,
                orientation: 1.5,
            },
            display_id: 49,
            race: 1,
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            equipment: vec![(4, chest_word), (14, cloak_word)],
            guild_id: 0,
            flags: crate::entities::corpse_flag::UNK2,
            dynamic_flags: 0,
            rank_snapshot: 0,
        };

        let (opcode, body) = corpse_object(&corpse, true).expect("build the corpse create body");
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);

        // The whole corpse block, by LITERAL index — `contains` alone would pass with every
        // field one slot out, and naming the constants the writer uses would move both sides
        // together. These are `OBJECT_END`(6) + the `CORPSE_FIELD_*` offsets:
        // OWNER +0x00, FACING +0x02, POS_X +0x03, DISPLAY_ID +0x06, ITEM +0x07, FLAGS +0x1D.
        // upstream: classic/src/game/Entities/UpdateFields.h:306-317
        let fields = create_block_values(&body);
        let word = |index: u16| {
            fields
                .iter()
                .find(|&&(at, _)| at == index)
                .map(|&(_, value)| value)
        };
        assert_eq!(
            (word(6), word(7)),
            (Some(3), Some(0x0000_0000)),
            "CORPSE_FIELD_OWNER (6) is a two-dword guid"
        );
        assert_eq!(word(12), Some(49), "CORPSE_FIELD_DISPLAY_ID");
        assert_eq!(word(13 + 4), Some(chest_word), "CORPSE_FIELD_ITEM + 4");
        assert_eq!(word(13 + 14), Some(cloak_word), "CORPSE_FIELD_ITEM + 14");
        assert_eq!(
            word(35),
            Some(crate::entities::corpse_flag::UNK2),
            "CORPSE_FIELD_FLAGS"
        );
        assert_eq!(
            word(9),
            Some((-8949.95_f32).to_bits()),
            "the three position floats start at CORPSE_FIELD_POS_X (9)"
        );

        let contains = |word: u32| body.windows(4).any(|window| window == word.to_le_bytes());
        assert!(
            contains(chest_word),
            "the chest slot's gear word must ride the create block"
        );
        assert!(
            contains(cloak_word),
            "the back slot's gear word must ride the create block"
        );
    }

    #[test]
    fn create_run_path_duration_is_total_length_over_speed() {
        use shared::HighGuid;
        // Arrange: a 3y + 4y L-shaped route (7y total) walked at 7 yd/s.
        let guid = ObjectGuid::from_high_counter(HighGuid::Unit, 42);
        let path = vec![
            Vector3d {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            Vector3d {
                x: 3.0,
                y: 0.0,
                z: 0.0,
            },
            Vector3d {
                x: 3.0,
                y: 4.0,
                z: 0.0,
            },
        ];

        // Act
        let ((opcode, body), duration) = create_run_path(guid, &path, 7.0, Facing::Tangent);
        assert_eq!(opcode, wire::opcodes::SMSG_MONSTER_MOVE);

        // Assert: 7y / 7yd/s = 1.0 s; the raw linear body starts at the origin and carries the
        // destination as a full vector plus the lone interior point as a packed offset (count = 2).
        assert_eq!(duration, 1000);

        // The interior offset is destination - interior = (3,4,0) - (3,0,0) = (0,4,0). appendPackXYZ
        // packs y into bits 11..=21: y = 4 / 0.25 = 16 = 0x10, shifted left 11 → 0x8000 (x and z are
        // zero, contributing nothing to bits 0..=10 and 22..=31).
        let packed: u32 = 0x10_u32 << 11;
        assert_eq!(packed, 0x8000);

        let mut expected = Vec::new();
        wire::write_packed_guid(guid.raw(), &mut expected); // packed mover guid
        for v in [0.0_f32, 0.0, 0.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // start position = origin
        }
        // The spline id is now a per-launch counter value (no longer `guid.counter()`), so it is a
        // volatile field: read what the launch assigned and splice it into the expected bytes, then
        // assert it is a real (>= 1) id. The byte layout around it is still pinned exactly.
        let id_offset = expected.len();
        let spline_id = u32::from_le_bytes(
            body.get(id_offset..id_offset + 4)
                .expect("the body holds the 4 spline-id bytes")
                .try_into()
                .expect("4 id bytes"),
        );
        assert!(spline_id >= 1, "per-launch spline id must be >= 1");
        expected.extend_from_slice(&spline_id.to_le_bytes()); // spline id = per-launch counter
        expected.push(0); // MonsterMoveNormal
        expected.extend_from_slice(&0x100_u32.to_le_bytes()); // forced RUNMODE, no FLYING
        expected.extend_from_slice(&1000_u32.to_le_bytes()); // duration
        expected.extend_from_slice(&2_u32.to_le_bytes()); // count = 1 + one packed offset
        for v in [3.0_f32, 4.0, 0.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // FULL destination vector
        }
        expected.extend_from_slice(&packed.to_le_bytes()); // the single interior offset
        assert_eq!(body, expected);
    }

    #[test]
    fn each_launch_takes_a_fresh_strictly_increasing_spline_id() {
        use shared::HighGuid;
        // upstream: `args.splineId = splineCounter++` — every launch gets a unique, increasing id,
        // unlike the old constant `guid.counter()`. Two successive launches (even for the same unit)
        // must carry different, strictly-increasing ids.
        let guid = ObjectGuid::from_high_counter(HighGuid::Unit, 42);
        let from = Vector3d {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        };
        let to = Vector3d {
            x: 10.0,
            y: 0.0,
            z: 0.0,
        };
        // The spline id is the word after the packed guid and the three start floats.
        let spline_id = |body: &[u8]| -> u32 {
            let at = past_packed_guid(body) + 3 * 4;
            body.get(at..at + 4)
                .and_then(|word| <[u8; 4]>::try_from(word).ok())
                .map(u32::from_le_bytes)
                .expect("the head carries a spline id")
        };
        let first = spline_id(&create_run_move(guid, from, to).0.1);
        let second = spline_id(&create_run_move(guid, from, to).0.1);
        assert!(first >= 1, "ids start at 1");
        assert!(
            second > first,
            "each launch increments the counter: {second} should exceed {first}"
        );
    }

    #[test]
    fn farsight_update_sets_and_clears_the_player_farsight_guid() {
        /// `PLAYER_FARSIGHT` is a guid: two dwords at 712 and 713.
        const FARSIGHT: u16 = 712;
        use shared::HighGuid;
        let player = ObjectGuid::from_high_entry_counter(HighGuid::Player, 0, 7);
        let viewpoint = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 42, 3);

        // `[count u32][has_transport u8][update_type u8][packed guid][values block]`
        let values_body_field = |body: &[u8], index: u16| {
            let packed_mask = u32::from(*body.get(6)?);
            let at = 6 + 1 + packed_mask.count_ones() as usize;
            values_block_fields(body.get(at..)?)
                .into_iter()
                .find(|&(field, _)| field == index)
                .map(|(_, value)| value)
        };
        let guid_at = |body: &[u8]| {
            let low = u64::from(values_body_field(body, FARSIGHT).expect("the low word"));
            let high = u64::from(values_body_field(body, FARSIGHT + 1).expect("the high word"));
            low | (high << 32)
        };

        // Binding writes the viewpoint's guid into PLAYER_FARSIGHT.
        let (opcode, set) = farsight_update(player, viewpoint);
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
        assert_eq!(guid_at(&set), viewpoint.raw());

        // Resetting writes a zero guid (view from self).
        let (_, cleared) = farsight_update(player, ObjectGuid::default());
        assert_eq!(guid_at(&cleared), 0);
    }

    #[test]
    fn drunk_bytes_pack_gender_and_inebriation_into_the_low_word() {
        // Arrange: a female (gender bit 1) player at drunk level 0x1234.
        let gender = 1u8;
        let drunk = 0x1234u16;

        // Act
        let (byte0, byte1) = drunk_bytes(gender, drunk);

        // Assert: low word == gender | (drunk & 0xFFFE) == 0x1235, split little-endian.
        assert_eq!(u16::from(byte0) | (u16::from(byte1) << 8), 0x1235);
    }

    #[test]
    fn drunk_bytes_clears_the_low_bit_so_it_never_steals_the_gender_flag() {
        // An odd drunk value must not flip the gender bit: 0x0101 & 0xFFFE == 0x0100.
        let (byte0, byte1) = drunk_bytes(0, 0x0101);

        assert_eq!(u16::from(byte0) | (u16::from(byte1) << 8), 0x0100);
    }

    #[test]
    fn melee_swing_accumulates_hit_info_flags() {
        use crate::combat::MeleeOutcome;
        use shared::HighGuid;
        let attacker = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let victim = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);

        // Off-hand crit: LEFTSWING (0x4) | CRITICALHIT (0x80) = 0x84 — the off-hand bit is kept.
        let (_, crit) = melee_swing(attacker, victim, 50, 0, MeleeOutcome::Crit, true);
        let hit_info = u32::from_le_bytes(
            crit.get(..4)
                .expect("hit_info")
                .try_into()
                .expect("4-byte hit_info"),
        );
        assert_eq!(hit_info, 0x84);

        // Main-hand block: NORMALSWING2 (0x2) | BLOCK (0x800) = 0x802.
        let (_, block) = melee_swing(attacker, victim, 50, 10, MeleeOutcome::Block, false);
        let hit_info = u32::from_le_bytes(
            block
                .get(..4)
                .expect("hit_info")
                .try_into()
                .expect("4-byte hit_info"),
        );
        assert_eq!(hit_info, 0x802);
    }

    /// The `VictimState` byte sits in the fixed 16-byte tail (`damage_state`, `unknown1`,
    /// `spell_id`, `blocked`) regardless of the variable-length packed GUIDs earlier in the body.
    fn victim_state(body: &[u8]) -> u32 {
        let end = body.len();
        u32::from_le_bytes(
            body.get(end - 16..end - 12)
                .expect("damage_state slice")
                .try_into()
                .expect("4-byte damage_state"),
        )
    }

    #[test]
    fn full_block_reads_as_victimstate_blocks_partial_as_normal() {
        use crate::combat::MeleeOutcome;
        use shared::HighGuid;
        let attacker = ObjectGuid::from_high_counter(HighGuid::Player, 1);
        let victim = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 2);

        // Full block: the shield absorbed the whole swing (no damage through) → VICTIMSTATE_BLOCKS.
        let (_, full) = melee_swing(attacker, victim, 0, 50, MeleeOutcome::Block, false);
        assert_eq!(victim_state(&full), 5, "full block is VICTIMSTATE_BLOCKS");

        // Partial block: damage still landed → VICTIMSTATE_NORMAL, not BLOCKS.
        let (_, partial) = melee_swing(attacker, victim, 40, 10, MeleeOutcome::Block, false);
        assert_eq!(
            victim_state(&partial),
            1,
            "partial block is VICTIMSTATE_NORMAL"
        );

        // A miss is VICTIMSTATE_UNAFFECTED (0), not NORMAL.
        let (_, miss) = melee_swing(attacker, victim, 0, 0, MeleeOutcome::Miss, false);
        assert_eq!(victim_state(&miss), 0, "miss is VICTIMSTATE_UNAFFECTED");

        // A normal hit is VICTIMSTATE_NORMAL (1).
        let (_, hit) = melee_swing(attacker, victim, 50, 0, MeleeOutcome::Hit, false);
        assert_eq!(victim_state(&hit), 1, "normal hit is VICTIMSTATE_NORMAL");
    }

    /// A minimal creature fixture for create-block tests.
    fn sample_creature() -> crate::entities::Creature {
        crate::entities::Creature {
            guid: shared::ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, 7, 1),
            entry: 7,
            name: String::new(),
            position: Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            level: 1,
            health: 1,
            max_health: 1,
            faction: 7,
            family: 0,
            display_id: 1,
            scale: 1.0,
            movement_type: 0,
            wander_distance: 0.0,
            min_damage: 1.0,
            max_damage: 1.0,
            base_attack_power: 0.0,
            min_ranged_damage: 0.0,
            max_ranged_damage: 0.0,
            base_ranged_attack_power: 0.0,
            attack_time_ms: 2000,
            ranged_attack_time_ms: 2000,
            pursuit_ms: 15_000,
            leash: 0,
            respawn_secs: 60,
            rank: 0,
            damage_multiplier: 1.0,
            unit_class: 1,
            power_type: crate::entities::default_power_type(1),
            gender: 0,
            mana: 0,
            max_mana: 0,
            strength: 0,
            intellect: 0.0,
            spirit: 0.0,
            agility: 0.0,
            class_level_damage: false,
            npc_flags: 0,
            script_name: String::new(),
            spell_list_id: 0,
            spawn_string_id: 0,
            spawn_runs: false,
            unit_flags: 0,
            dynamic_flags: 0,
            armor: 0,
            loot_id: 0,
            min_gold: 0,
            max_gold: 0,
            bounding_radius: 0.3,
            combat_reach: 1.5,
            dual_wields: false,
            extra_flags: 0,
            regenerates_health: true,
            regenerates_power: true,
            regenerates_power_in_combat: false,
            invisible: false,
            binds_instance: false,
            civilian: false,
            guard: false,
            active: false,
            racial_leader: false,
            type_flags: 0,
            addon: None,
            stand_state: 0,
            vis_flags: 0,
            sheath_state: None,
            emote_state: None,
            hover: false,
            levitating: false,
            equipment: [None; 3],
            gossip_menu_id: 0,
            override_gossip_menu_id: None,
            trainer_type: 0,
            trainer_class: 0,
            trainer_race: 0,
            trainer_template: 0,
            trainer_spell: 0,
            vendor_template: 0,
            pickpocket_loot_id: 0,
            skinning_loot_id: 0,
            resistances: [0; 6],
            damage_school: 0,
            creature_type: 0,
            experience_multiplier: 1.0,
            grants_no_xp: false,
            static_flags: [0; 4],
            tapper: None,
            damage_by_others: 0,
            entry_defaults: crate::entities::EntryDefaults::default(),
        }
    }

    /// Virtual-weapon words beyond the typed builder: slots 1–2 displays at 38/39, their info
    /// word 0 at 42/44, and every slot's sheath byte in info word 1 (41/43/45).
    /// A hunter pet's create block must publish FOCUS, whatever its template class says.
    ///
    /// `Pet::CreateBaseAtCreature` calls `SetPowerType(POWER_FOCUS)` (`Pet.cpp:1171`, `:1186`) on a
    /// pet whose `creature_template.unitclass` is an ordinary warrior — measured live, 307 of the
    /// 312 `character_pet` rows are class 1 and 5 are class 2, so **not one of them is class-derived
    /// to focus**. A create block that recomputes the power type from the class therefore published
    /// rage for every pet, overwriting the correct byte on every re-sight and never reaching any
    /// observer but the owner. Reading the creature's STORED `power_type` is what upstream's field
    /// write gives for free.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::CreateBaseAtCreature` (:1171, :1186) via
    /// classic/src/game/Entities/Unit.cpp `Unit::SetPowerType`
    #[test]
    fn a_hunter_pets_create_block_publishes_focus_not_its_class_power() {
        /// `UNIT_FIELD_BYTES_0`. upstream: UpdateFields.h.
        const UNIT_BYTES_0: u16 = 36;
        /// `POWER_FOCUS`. upstream: SharedDefines.h:143.
        const POWER_FOCUS: u32 = 2;
        /// `POWER_RAGE`, what a class-1 template derives to.
        const POWER_RAGE: u32 = 1;

        let power_byte = |fields: &[(u16, u32)]| {
            fields
                .iter()
                .find(|&&(index, _)| index == UNIT_BYTES_0)
                .map(|&(_, word)| word >> 24)
        };

        // A warrior-class creature still publishes rage — the default must not have moved.
        let mut wild = sample_creature();
        wild.unit_class = 1;
        wild.power_type = u8::try_from(POWER_RAGE).expect("fits");
        assert_eq!(
            power_byte(&creature_extra_fields(&wild)),
            Some(POWER_RAGE),
            "an ordinary warrior-class creature keeps rage"
        );

        // The same class-1 template, tamed: focus, because the creature carries it.
        let mut pet = sample_creature();
        pet.unit_class = 1;
        pet.power_type = u8::try_from(POWER_FOCUS).expect("fits");
        assert_eq!(
            power_byte(&creature_extra_fields(&pet)),
            Some(POWER_FOCUS),
            "a hunter pet publishes focus even though its template class is warrior"
        );
    }

    /// A creature that spawned on a female model publishes gender 1 in `UNIT_FIELD_BYTES_0`'s
    /// byte 2. upstream: classic/src/game/Entities/Creature.cpp `Creature::InitEntry` —
    /// `SetByteValue(UNIT_FIELD_BYTES_0, UNIT_BYTES_0_OFFSET_GENDER, minfo->gender)`
    #[test]
    fn creature_extra_fields_publish_the_model_gender() {
        let mut creature = sample_creature();
        creature.gender = 1;

        let bytes_0 = creature_extra_fields(&creature)
            .into_iter()
            .find_map(|(field, value)| (field == 36).then_some(value));

        assert_eq!(bytes_0.map(|word| (word >> 16) & 0xFF), Some(1));
    }

    #[test]
    fn creature_extra_fields_index_the_virtual_item_words() {
        use crate::entities::VirtualItem;

        // Arrange: weapons in all three slots.
        let mut creature = sample_creature();
        creature.equipment = [100_u32, 200, 300].map(|display| {
            Some(VirtualItem {
                display,
                info: [2, 7, 1, 21],
                sheath: 3,
            })
        });

        // Act
        let fields = creature_extra_fields(&creature);

        // Assert: UNIT_FIELD_BYTES_0 leads (race 0, class 1 = warrior, gender 0, power Rage = 1),
        // then slot 0's display/info-0 ride the typed builder so only its sheath is raw.
        let info0 = u32::from_le_bytes([2, 7, 1, 21]);
        let bytes_0 = (1_u32 << 8) | (1_u32 << 24);
        assert_eq!(
            fields,
            vec![
                (36, bytes_0),
                (41, 3),
                (38, 200),
                (42, info0),
                (43, 3),
                (39, 300),
                (44, info0),
                (45, 3),
            ]
        );
    }

    /// The cast-result wire per `Spell::SendCastResult`: ok is `[spell][0]`, failure is
    /// `[spell][2][reason]` — the typed crate has the two forms inverted, hence the raw bodies.
    #[test]
    fn cast_results_match_the_reference_wire() {
        use crate::spells::CastFailure;

        // Act
        let (_, ok) = cast_result_ok(1752);
        let (_, fail) = cast_result_fail(1752, CastFailure::NOT_READY, &[]);

        // Assert: 1752 = 0x6D8 little-endian, then the status (and reason 0x3C = NOT_READY).
        assert_eq!(ok, vec![0xD8, 0x06, 0x00, 0x00, 0x00]);
        assert_eq!(fail, vec![0xD8, 0x06, 0x00, 0x00, 0x02, 0x3C]);
    }

    /// The leading "cast item" guid of `SPELL_START`/`SPELL_GO` is the caster (or the cast item)
    /// — never
    /// zero. The client matches its pending cast by this guid; a zero guid leaves the spell bar
    /// locked after the first cast.
    #[test]
    fn spell_confirmations_carry_the_cast_source_guid() {
        use shared::{HighGuid, ObjectGuid};
        // Arrange
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let item = ObjectGuid::from_high_counter(HighGuid::Item, 9);

        // Act
        let plain = spell_go(caster, caster, 1752, None).1;
        let from_item = spell_go(caster, caster, 433, Some(item)).1;
        let start = spell_start(caster, caster, 8690, 10_000, Some(item), None, false).1;

        // Assert: the cast source is the FIRST field, written as a packed guid.
        let leading = |guid: ObjectGuid| {
            let mut packed = Vec::new();
            wire::write_packed_guid(guid.raw(), &mut packed);
            packed
        };
        assert!(
            plain.starts_with(&leading(caster)),
            "non-item casts lead with the caster"
        );
        assert!(
            from_item.starts_with(&leading(item)),
            "item casts lead with the item"
        );
        assert!(
            start.starts_with(&leading(item)),
            "cast bars follow the same rule"
        );
    }

    #[test]
    fn triggered_cast_go_hides_the_combat_log() {
        use shared::{HighGuid, ObjectGuid};
        // Arrange
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let target = ObjectGuid::from_high_counter(HighGuid::Unit, 3);

        // Act
        let triggered = spell_go_multi(caster, target, 25, None, &[target], &[], true, None);
        let normal = spell_go_multi(caster, target, 25, None, &[target], &[], false, None);

        // Assert
        let hidden = wire::server::spell_cast::CAST_FLAG_HIDDEN_COMBATLOG;
        assert_eq!(
            triggered.flags & hidden,
            hidden,
            "a triggered cast rides CAST_FLAG_HIDDEN_COMBATLOG"
        );
        assert_eq!(
            normal.flags & hidden,
            0,
            "a player cast does not hide its combat log"
        );
        // …and the bit reaches the wire, in the flags word behind the two packed guids and the
        // spell id. Both guids here are a mask byte plus one octet.
        let flags_word = |body: &[u8]| {
            u16::from_le_bytes(
                body.get(8..10)
                    .and_then(|w| <[u8; 2]>::try_from(w).ok())
                    .expect("the head carries a flags word"),
            )
        };
        assert_eq!(flags_word(&triggered.body()) & hidden, hidden);
        assert_eq!(flags_word(&normal.body()) & hidden, 0);
    }

    /// `Spell::SendSpellStart` sets `CAST_FLAG_HIDDEN_COMBATLOG` on the same condition
    /// `SendSpellGo` does, so a proc's cast *bar* is as quiet as its go. The bit rides the
    /// existing `u16`, so the frame length is unchanged either way.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellStart` (:3822)
    #[test]
    fn a_hidden_cast_start_carries_the_combat_log_flag() {
        use shared::{HighGuid, ObjectGuid};
        use wire::server::spell_cast::{CAST_FLAG_HIDDEN_COMBATLOG, CAST_FLAG_UNKNOWN2};
        // Arrange
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let target = ObjectGuid::from_high_counter(HighGuid::Unit, 3);

        // Act
        let hidden = spell_start(caster, target, 25, 1_500, None, None, true).1;
        let shown = spell_start(caster, target, 25, 1_500, None, None, false).1;

        // Assert: the flags word sits behind the two packed guids (a mask byte + one octet each)
        // and the `u32` spell id.
        let flags_word = |body: &[u8]| {
            u16::from_le_bytes(
                body.get(8..10)
                    .and_then(|w| <[u8; 2]>::try_from(w).ok())
                    .expect("the head carries a flags word"),
            )
        };
        assert_eq!(
            flags_word(&hidden),
            CAST_FLAG_UNKNOWN2 | CAST_FLAG_HIDDEN_COMBATLOG,
            "a hidden cast's START rides CAST_FLAG_HIDDEN_COMBATLOG"
        );
        assert_eq!(
            flags_word(&shown),
            CAST_FLAG_UNKNOWN2,
            "a player cast's START does not"
        );
        // The flag rides the existing `u16`, so the frame length is unchanged either way.
        assert_eq!(hidden.len(), shown.len());
    }

    #[test]
    fn ranged_cast_go_carries_the_ammo_block() {
        use shared::{HighGuid, ObjectGuid};
        // Arrange
        let caster = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let target = ObjectGuid::from_high_counter(HighGuid::Unit, 3);

        // Act — inventory type 25 (INVTYPE_THROWN), display id 1234 (a thrown weapon's model).
        let go = spell_go_multi(
            caster,
            target,
            75,
            None,
            &[target],
            &[],
            false,
            Some((1234, 25)),
        );

        // Assert: the flag is set, and the pair it announces is the last eight bytes of the body
        // — behind the SpellCastTargets block, which is where `SendSpellGo` writes it.
        let ammo_flag = wire::server::spell_cast::CAST_FLAG_AMMO;
        assert_eq!(
            go.flags & ammo_flag,
            ammo_flag,
            "a ranged cast sets CAST_FLAG_AMMO"
        );
        let body = go.body();
        assert_eq!(
            body.get(body.len() - 8..body.len() - 4),
            Some(&1234_u32.to_le_bytes()[..]),
            "the resolved projectile model rides the flag"
        );
        assert_eq!(
            body.get(body.len() - 4..),
            Some(&25_u32.to_le_bytes()[..]),
            "ammo inventory type rides the flag"
        );
    }

    #[expect(clippy::too_many_lines, reason = "a flat Player fixture literal")]
    fn sample_player() -> Player {
        use shared::{HighGuid, ObjectGuid};
        Player {
            instance_save_pending: false,
            used_talent_count: 0,
            action_bar: 0,
            honor: crate::honor::HonorState::default(),
            honor_victim_kills: crate::honor::TodayVictimKills::default(),
            guid: ObjectGuid::from_high_counter(HighGuid::Player, 4),
            is_bot: false,
            owned_character: false,
            bot_ai: crate::bot_host::BotAiSlot::default(),
            name: "Thrall".to_owned(),
            race: 1,  // Human
            class: 1, // Warrior
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            level: 1,
            position: Position {
                map: 0,
                zone: 12,
                x: -8949.95,
                y: -132.493,
                z: 83.5312,
                orientation: 0.0,
            },
            health: 20,
            max_health: 20,
            base_health: 20,
            power: 0,
            max_power: 0,
            off_power: [0, 0],
            base_mana: 0,
            stats: Stats {
                strength: 1,
                agility: 1,
                stamina: 1,
                intellect: 1,
                spirit: 1,
            },
            player_flags: 0,
            unit_flags: crate::entities::UNIT_FLAG_PLAYER_CONTROLLED,
            pvp: crate::entities::PvpInfo::default(),
            at_login_flags: 0,
            xp: 0,
            money: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            pvp_death: false,
            cinematic_shown: true,
            guild_id: 0,
            guild_rank: 0,
            account_id: 0,
            ignores: Vec::new(),
            home: Position {
                map: 0,
                zone: 12,
                x: -8949.95,
                y: -132.493,
                z: 83.5312,
                orientation: 0.0,
            },
            stand_state: 0,
            shapeshift_form: 0,
            vis_flags: 0,
            explored_zones: Box::new([0; 64]),
            rest_bonus: 0.0,
            rest_source: 0,
            rest_trigger: 0,
            area_update_id: 0,
            rest_state: crate::entities::REST_STATE_NORMAL,
            bank_bag_slots: 0,
            reputations: std::collections::HashMap::new(),
            reputation_flags: std::collections::HashMap::new(),
            forced_reactions: std::collections::HashMap::new(),
            gm_level: 0,
            client_build: 0,
            locale: crate::locales::Locale::EnUs,
            dbc_locale: crate::locales::Locale::EnUs,
            gm_speed: 1.0,
            gm_speeds: crate::entities::GmSpeeds::default(),
            gm_chat: false,
            go_next_cursor: None,
            aboard: None,
            elevator: None,
            instance_id: None,
            logout_time: 0,
            bg_entry_point: None,
            bg_queue_slot: 0,
            bg_client_instance_id: 0,
            bg_formed_at: None,
            entered_instances: std::collections::HashMap::new(),
            bound_soft_instances: std::collections::HashMap::new(),
            transfer_origin: None,
            arrival_refused: false,
            instance_valid: true,
            homebind_timer_ms: 0,
            corpse: None,
            taximask: Box::new([0; 8]),
            taxi_path: String::new().into_boxed_str(),
            login_unix: 0,
            carried_buyback: crate::entities::CarriedBuyback::default(),
            total_played: 0,
            level_played: 0,
            last_played_update: 0,
            watched_faction: -1,
            ammo_id: 0,
            death_expire_time: 0,
            drunk: 0,
            sheath_state: 0,
            quest_log: Vec::new(),
            stored_auras: Vec::new(),
            stored_cooldowns: Vec::new(),
            completed_quests: std::collections::HashSet::new(),
            rewarded_repeatable_quests: std::collections::HashSet::new(),
            next_level_xp: 400,
            spells: Vec::new(),
            disabled_spells: Vec::new(),
            actions: Vec::new(),
            skills: Vec::new(),
            items: Vec::new(),
            restored_item_loot: Vec::new(),
            environment: crate::environment::PlayerEnvironment::default(),
            charm_faction: None,
        }
    }

    #[test]
    fn a_living_player_counts_as_alive() {
        // Arrange
        let mut player = sample_player();
        player.health = 20;
        player.player_flags = 0;

        // Act / Assert
        assert!(crate::entities::Entity::Player(player).is_alive());
    }

    #[test]
    fn a_released_ghost_counts_as_dead() {
        // Arrange — a ghost keeps 1 health but is death-state DEAD (PLAYER_FLAGS_GHOST).
        let mut player = sample_player();
        player.health = 1;
        player.player_flags = crate::entities::PLAYER_FLAGS_GHOST;

        // Act / Assert
        assert!(
            !crate::entities::Entity::Player(player).is_alive(),
            "a 1-HP released ghost must read as not-alive so the bot AI keeps it in the Dead FSM"
        );
    }

    /// The byte after a packed guid: one mask byte plus one byte per bit the mask sets.
    ///
    /// upstream: classic/src/game/Server/WorldPacket.h `appendPackGUID`.
    #[cfg(test)]
    fn past_packed_guid(body: &[u8]) -> usize {
        let mask = body.first().copied().unwrap_or(0);
        1 + mask.count_ones() as usize
    }

    #[test]
    fn builds_a_one_shot_point_move() {
        use shared::{HighGuid, ObjectGuid};

        // Arrange: walk 10 yards along X.
        let guid = ObjectGuid::from_high_counter(HighGuid::Unit, 7);
        let from = Vector3d {
            x: 0.0,
            y: 0.0,
            z: 5.0,
        };
        let to = Vector3d {
            x: 10.0,
            y: 0.0,
            z: 5.0,
        };

        // Act
        let ((_, body), duration) = create_point_move(guid, from, to);

        // Assert: the Runmode bit is always set (the client misbehaves without it; walk-vs-run is
        // the duration, not the flag), a single destination, and travel time = 10yd / 2.5 = 4s
        // plus the reference's 1 ms `minimal_duration` base — `CommonInitializer` seeds
        // `time(minimal_duration)` with `enum { minimal_duration = 1 }` before accumulating the
        // segments. upstream: classic/src/game/movement/MoveSpline.cpp:92-101.
        // packed guid + start (12) + spline id (4) + facing byte (1).
        let flags_at = past_packed_guid(&body) + 12 + 4 + 1;
        let word = |at: usize| {
            body.get(at..at + 4)
                .and_then(|w| <[u8; 4]>::try_from(w).ok())
                .map(u32::from_le_bytes)
                .expect("the head is complete")
        };
        assert_eq!(word(flags_at), 0x100, "every monster move carries Runmode");
        assert_eq!(
            word(flags_at + 4),
            duration,
            "the duration follows the flags"
        );
        assert_eq!(word(flags_at + 8), 1, "one destination point");
        let dest_at = flags_at + 12;
        for (offset, value) in [to.x, to.y, to.z].into_iter().enumerate() {
            let at = dest_at + offset * 4;
            assert_eq!(
                body.get(at..at + 4),
                Some(&value.to_le_bytes()[..]),
                "the destination is a FULL vector, not a packed offset",
            );
        }
        assert_eq!(body.len(), dest_at + 12, "and nothing follows it");
        assert_eq!(duration, 4001, "1 ms base + 10yd at 2.5yd/s");
    }

    #[tokio::test]
    #[ignore = "requires extracted DBCs (set MANGOS_DATA_DIR)"]
    async fn builds_a_parsable_self_create_object() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("DBCs load");
        let player = sample_player();

        // Act
        let health = (player.health, player.max_health);
        let (opcode, body) = create_player(
            &player,
            &dbc,
            true,
            &PLAYER_SPEEDS,
            1.0,
            (DEFAULT_BOUNDING_RADIUS, PLAYER_COMBAT_REACH),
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

        // Assert: the whole batch walks — every block's movement block sizes correctly and its
        // mask accounts for exactly the values that follow — and the LAST block is the player's
        // own, carrying its guid and `TYPEMASK_OBJECT | TYPEMASK_UNIT | TYPEMASK_PLAYER`. Walking
        // the body IS the parse check: a malformed block runs the cursor off the end.
        let blocks = create_blocks_values(&body);
        let player_fields = blocks
            .last()
            .expect("the batch carries the player's own block");
        let word = |index: u16| {
            player_fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };
        let guid = player.guid.raw();
        assert_eq!(
            (word(0), word(1)),
            (
                Some(u32::try_from(guid & u64::from(u32::MAX)).expect("the low dword")),
                Some(u32::try_from(guid >> 32).expect("the high dword")),
            ),
            "OBJECT_FIELD_GUID (fields 0/1) is the player's own guid, low dword first"
        );
        assert_eq!(
            word(2),
            Some(0x01 | 0x08 | 0x10),
            "OBJECT_FIELD_TYPE (field 2) is TYPEMASK_OBJECT | TYPEMASK_UNIT | TYPEMASK_PLAYER"
        );
    }

    /// Pins the transport create byte-for-byte to the reference layout: plain
    /// `UPDATETYPE_CREATE_OBJECT`, packed guid, `TYPEID_GAMEOBJECT`, then the
    /// `TRANSPORT|ALL|HAS_POSITION` movement block — position and facing, `ALL`'s
    /// constant, the path-progress timestamp — followed by the values block.
    /// upstream: `Object::BuildCreateUpdateBlockForPlayer` + `BuildMovementUpdate`.
    #[test]
    fn transport_create_matches_the_reference_byte_layout() {
        // Arrange: the Orgrimmar–Undercity zeppelin's template shape.
        let spec = crate::transports::TransportSpec {
            entry: 164_871,
            name: "Zeppelin - Orgrimmar to Undercity".to_owned(),
            display_id: 3031,
            size: 1.0,
            flags: 40, // GO_FLAG_NODESPAWN | GO_FLAG_TRANSPORT
            faction: 0,
            path: crate::transports::TransportPath {
                keyframes: Vec::new(),
                splines: Vec::new(),
                path_time: 0,
                accel_time: 0.0,
                accel_dist: 0.0,
                speed: 30.0,
                accel: 1.0,
                maps: Vec::new(),
            },
        };

        // Act
        let (opcode, body) = create_transport(&spec, (1000.0, -500.0, 80.0), 1.25, 123_456);
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);

        // Assert: the reference's byte stream through the movement block (the values
        // block that follows is builder-dependent; its first byte is the mask count).
        let mut expected = Vec::new();
        expected.extend_from_slice(&1_u32.to_le_bytes()); // one object block
        expected.push(1); // has_transport
        expected.push(2); // UPDATETYPE_CREATE_OBJECT — MO_TRANSPORT is never promoted
        expected.extend_from_slice(&[0xC7, 0x07, 0x84, 0x02, 0xC0, 0x1F]); // packed guid
        expected.push(5); // TYPEID_GAMEOBJECT
        expected.push(0x40 | 0x10 | 0x02); // HAS_POSITION | ALL | TRANSPORT
        for v in [1000.0_f32, -500.0, 80.0, 1.25] {
            expected.extend_from_slice(&v.to_le_bytes()); // position + facing
        }
        expected.extend_from_slice(&1_u32.to_le_bytes()); // UPDATEFLAG_ALL's constant
        expected.extend_from_slice(&123_456_u32.to_le_bytes()); // path progress
        assert!(
            body.starts_with(&expected),
            "transport create diverges from the reference:\n got  {:02x?}\n want {:02x?}",
            body.get(..expected.len()),
            expected
        );
    }

    /// A dynobject create is `CREATE_OBJECT2`, packed guid, `TYPEID_DYNAMICOBJECT` (6), then a
    /// position-only `ALL|HAS_POSITION` movement block (no living `MovementInfo`, no speeds).
    /// upstream: `Object::BuildCreateUpdateBlockForPlayer` (the dynobject path).
    #[test]
    fn dynamic_object_create_carries_typeid_six_and_a_position_only_block() {
        // Arrange: a farsight focus at a dest, owned by a player caster.
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::DynamicObject, 7);
        let caster = ObjectGuid::from_raw(0x0000_0000_0000_0042);
        let position = Position {
            map: 0,
            zone: 12,
            x: 1000.0,
            y: -500.0,
            z: 80.0,
            orientation: 1.25,
        };

        // Act
        let (opcode, body) = create_dynamic_object(
            guid,
            caster,
            6358, // Eye of Kilrogg's farsight spell
            dynobject_type::FARSIGHT_FOCUS,
            0.0,
            &position,
            true,
        );
        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);

        // Assert: the reference byte stream through the movement block (the values block that
        // follows is builder-dependent; its first byte is the mask count).
        let mut packed = Vec::new();
        wire::write_packed_guid(guid.raw(), &mut packed);
        let mut expected = Vec::new();
        expected.extend_from_slice(&1_u32.to_le_bytes()); // one object block
        expected.push(0); // has_transport
        expected.push(3); // UPDATETYPE_CREATE_OBJECT2 — HIGHGUID_DYNAMICOBJECT is promoted
        expected.extend_from_slice(&packed); // packed guid
        expected.push(6); // TYPEID_DYNAMICOBJECT
        expected.push(0x40 | 0x10); // HAS_POSITION | ALL
        for v in [1000.0_f32, -500.0, 80.0, 1.25] {
            expected.extend_from_slice(&v.to_le_bytes()); // position + facing
        }
        expected.extend_from_slice(&1_u32.to_le_bytes()); // UPDATEFLAG_ALL's constant
        assert!(
            body.starts_with(&expected),
            "dynobject create diverges from the reference:\n got  {:02x?}\n want {:02x?}",
            body.get(..expected.len()),
            expected
        );
    }

    /// The dynobject values block carries the caster guid, the type byte in `DYNAMICOBJECT_BYTES`,
    /// the spell id, and the radius — the fields the client reads to place and size the visual.
    /// upstream: `DynamicObject::Create`'s `SetByteValue`/`SetUInt32Value`/`SetFloatValue` writes.
    #[test]
    fn dynamic_object_create_writes_the_caster_spell_and_radius_fields() {
        use wire::server::update_object::fields as uf;

        // Arrange: a Blizzard ground area spell.
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::DynamicObject, 3);
        let caster = ObjectGuid::from_raw(0xF130_0000_0000_0099);
        let position = Position {
            map: 1,
            zone: 0,
            x: 5.0,
            y: 6.0,
            z: 7.0,
            orientation: 0.0,
        };

        // Act
        let (_, body) = create_dynamic_object(
            guid,
            caster,
            10185, // Blizzard
            dynobject_type::AREA_SPELL,
            8.0,
            &position,
            true,
        );

        // Assert: the dynobject fields land on the reference's indices. The values block sits at
        // the tail of the create body, behind the position-only movement block.
        let fields = create_block_values(&body);
        let word = |index: u16| {
            fields
                .iter()
                .find(|&&(at, _)| at == index)
                .map(|&(_, value)| value)
        };
        assert_eq!(
            (
                word(uf::FIELD_DYNAMICOBJECT_CASTER),
                word(uf::FIELD_DYNAMICOBJECT_CASTER + 1)
            ),
            (Some(0x0000_0099), Some(0xF130_0000)),
            "DYNAMICOBJECT_CASTER is a two-dword guid, low word first"
        );
        assert_eq!(word(uf::FIELD_DYNAMICOBJECT_SPELLID), Some(10185));
        assert_eq!(
            word(uf::FIELD_DYNAMICOBJECT_RADIUS),
            Some(8.0_f32.to_bits())
        );
        assert_eq!(word(uf::FIELD_DYNAMICOBJECT_POS_X), Some(5.0_f32.to_bits()));
    }

    /// Diagnostic, not an assertion: prints a route's chord/arc lengths and the flight
    /// duration the shipped speed produces (run with `--no-capture`). Kept for tuning
    /// field reports like "the taxi feels fast" against hard numbers.
    #[tokio::test]
    #[ignore = "requires extracted DBCs (set MANGOS_DATA_DIR)"]
    #[expect(
        clippy::disallowed_macros,
        reason = "a diagnostic probe's whole point is stdout"
    )]
    async fn taxi_probe() {
        let dir = std::env::var("MANGOS_DATA_DIR").expect("data dir");
        let dbc = dbc::Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("DBCs load");
        for (from, to) in [(10u32, 11u32), (11, 10)] {
            let (path_id, price) = dbc.taxi_path(from, to).expect("path");
            let points: Vec<(f32, f32, f32)> = dbc
                .taxi_path_nodes(path_id)
                .into_iter()
                .map(|(_, x, y, z, ..)| (x, y, z))
                .collect();
            let chord: f32 = points
                .windows(2)
                .map(|pair| match pair {
                    [a, b] => {
                        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
                    }
                    _ => 0.0,
                })
                .sum();
            let controls: Vec<crate::transports::Vec3> = points
                .iter()
                .map(|&(x, y, z)| crate::transports::Vec3 { x, y, z })
                .collect();
            let spline = crate::transports::CatmullRom::new(&controls);
            let arc = spline.length_between(spline.first(), spline.last());
            #[expect(
                clippy::cast_possible_truncation,
                reason = "path lengths are thousands of yards"
            )]
            let arc_seconds = (arc / 32.0) as f32;
            println!(
                "path {path_id} ({from}->{to}): {} nodes, price {price}c, chord {chord:.0}yd, arc {arc:.0}yd ({arc_seconds:.0}s @32)",
                points.len(),
            );
        }
    }

    /// Pins the in-flight spline block inside a creature's create to the reference
    /// layout: spline flags (0 for a walk leg), time passed, duration, id, node count,
    /// the spline's INTERNAL point array (opening at the leg's start — `args.path[0]`
    /// is the real position — and closing with `InitLinear`'s virtual point, the last
    /// control point doubled), then the final destination. The 1.12 client copies the
    /// node run back as its internal spline array; omitting the virtual point crashes
    /// it (ERROR #132).
    /// upstream: `PacketBuilder::WriteCreate` + `SplineBase::InitLinear`.
    #[test]
    fn creature_create_carries_the_reference_spline_block() {
        // Arrange: a creature one third into a 6-second walk leg.
        let creature = sample_creature();
        let leg = InFlightLeg {
            start: (10.0, 20.0, 30.0),
            dest: (40.0, 50.0, 60.0),
            duration_ms: 6000,
            elapsed_ms: 2000,
            id: creature.guid.counter(),
        };

        // Act
        let (_opcode, frame) = create_creature(
            &creature,
            Some(&leg),
            7_000,
            creature.scale,
            (WALK_SPEED, RUN_SPEED),
            CreatureObserver {
                new_object: true,
                ..CreatureObserver::default()
            },
            &[],
        )
        .expect("the create builds");

        // Assert: the WriteCreate byte run appears intact in the body.
        let mut expected = Vec::new();
        expected.extend_from_slice(&0_u32.to_le_bytes()); // spline flags: walk leg
        expected.extend_from_slice(&2000_u32.to_le_bytes()); // time passed
        expected.extend_from_slice(&6000_u32.to_le_bytes()); // duration
        expected.extend_from_slice(&creature.guid.counter().to_le_bytes()); // id
        expected.extend_from_slice(&3_u32.to_le_bytes()); // node count (incl. virtual point)
        for v in [
            10.0_f32, 20.0, 30.0, // the leg's start (`args.path[0]`)
            40.0, 50.0, 60.0, // the destination control point
            40.0, 50.0, 60.02, // InitLinear's virtual point, duplicate broken by +0.02 z
        ] {
            expected.extend_from_slice(&v.to_le_bytes()); // nodes, full vectors
        }
        for v in [40.0_f32, 50.0, 60.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // final destination
        }
        assert!(
            frame
                .windows(expected.len())
                .any(|window| window == expected),
            "the create must contain the reference spline block"
        );
    }

    /// Decodes a values block (a [`values_block_bytes`] body: block-count byte, mask words, then one
    /// word per set mask bit) into its `(field index, word)` pairs, so a create block can be asserted
    /// field by field rather than by byte-window search.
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

    /// The item create-block's `ITEM_FIELD_*` layout, pinned against `UpdateFields.h`: the item
    /// fields are `OBJECT_END`(6)-based, so OWNER=6, CONTAINED=8, `STACK_COUNT`=14, DURATION=15,
    /// `SPELL_CHARGES`=16, FLAGS=21, ENCHANTMENT=22, `PROPERTY_SEED`=43, `RANDOM_PROPERTIES_ID`=44,
    /// DURABILITY=46, MAXDURABILITY=47. `ITEM_FIELD_ENCHANTMENT` is three words per slot
    /// (`MAX_ENCHANTMENT_OFFSET`: id, duration, charges), so `PERM_ENCHANTMENT_SLOT`(0) is 22/23/24,
    /// `TEMP_ENCHANTMENT_SLOT`(1) is 25/26/27, and `PROP_ENCHANTMENT_SLOT_0..2`(3..5) are 31/34/37.
    ///
    /// The perm-enchant slot is the regression this pins: it used to reach the client only through
    /// the transient post-enchant values-update, so a relog dropped the tooltip's enchant line. The
    /// `TEMP_*` and `PROP_*` slots ride the same block — the typed `UpdateItem` builder can name
    /// none of the three, which is why the create is assembled from raw bytes rather than from an
    /// `UpdateMask`.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::Create` / `Item::LoadFromDB`
    /// (`_LoadIntoDataField(…, ITEM_FIELD_ENCHANTMENT, MAX_ENCHANTMENT_SLOT * MAX_ENCHANTMENT_OFFSET)`)
    #[test]
    fn item_create_block_carries_the_enchant_and_property_fields() {
        use crate::entities::OwnedItem;
        use shared::HighGuid;

        // Arrange: an enchanted, randomly-suffixed weapon — a "+Strength" perm enchant plus the
        // "of the Bear" random property id.
        let owner = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut item = OwnedItem::test_dummy(11);
        item.entry = 2488;
        item.count = 1;
        item.max_durability = 55;
        item.durability = 42;
        item.duration = 900;
        item.spell_charges = -1;
        item.perm_enchant = 1900;
        item.random_prop = 863;

        item.temp_enchant = Some(crate::entities::TempEnchant {
            id: 2504,
            expires_at: 0,
            modifier: 0,
        });

        // Act: the create block, as it goes on the wire. Its head is update type (1), the packed
        // guid, the TYPEID byte, then the `ALL`-only movement block (flag byte + 4-byte constant).
        let block = item_block(&item, owner, owner, [1503, 1504, 0]).expect("the create builds");
        let (&update_type, rest) = block.split_first().expect("the update-type byte");
        assert_eq!(update_type, 2, "UPDATETYPE_CREATE_OBJECT");
        let packed = 1 + item
            .guid
            .raw()
            .to_le_bytes()
            .iter()
            .filter(|&&byte| byte != 0)
            .count();
        let values = rest
            .get(packed + 1 + 1 + 4..)
            .expect("the values block follows the movement block");
        let fields = values_block_fields(values);
        let word = |index: u16| {
            fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };

        let owner_low =
            u32::try_from(owner.raw() & u64::from(u32::MAX)).expect("the guid's low word");

        // Assert: the per-instance fields land on their reference indices.
        assert_eq!(word(6), Some(owner_low), "ITEM_FIELD_OWNER low word");
        assert_eq!(word(8), Some(owner_low), "ITEM_FIELD_CONTAINED low word");
        assert_eq!(word(14), Some(1), "ITEM_FIELD_STACK_COUNT");
        assert_eq!(word(15), Some(900), "ITEM_FIELD_DURATION");
        assert_eq!(
            word(16),
            Some(u32::MAX),
            "ITEM_FIELD_SPELL_CHARGES (-1 = expendable)"
        );
        assert_eq!(word(44), Some(863), "ITEM_FIELD_RANDOM_PROPERTIES_ID");
        assert_eq!(word(46), Some(42), "ITEM_FIELD_DURABILITY");
        assert_eq!(word(47), Some(55), "ITEM_FIELD_MAXDURABILITY");
        // The permanent enchant rides the create so the tooltip's enchant line and the weapon glow
        // survive a relog. upstream: `PERM_ENCHANTMENT_SLOT` = ITEM_FIELD_ENCHANTMENT + 0.
        assert_eq!(word(22), Some(1900), "PERM_ENCHANTMENT_SLOT id");
        // The temp slot (25/26/27) and the three PROP slots (31/34/37) ride the same block. The
        // typed `UpdateItem` mask could name none of them, which is why the create is assembled
        // from raw bytes. `expires_at: 0` is already past, so the remaining duration clamps to 0.
        assert_eq!(word(25), Some(2504), "TEMP_ENCHANTMENT_SLOT id");
        assert_eq!(word(26), Some(0), "TEMP_ENCHANTMENT_SLOT remaining ms");
        assert_eq!(word(27), Some(0), "TEMP_ENCHANTMENT_SLOT charges");
        assert_eq!(word(31), Some(1503), "PROP_ENCHANTMENT_SLOT_0 id");
        assert_eq!(word(34), Some(1504), "PROP_ENCHANTMENT_SLOT_1 id");
        assert_eq!(word(37), None, "an unset PROP slot stays out of the mask");
        // `Item::Create` never writes ITEM_FIELD_PROPERTY_SEED, and neither does the port.
        assert_eq!(word(43), None, "ITEM_FIELD_PROPERTY_SEED stays unset");
    }

    /// A creature's create carries `UNIT_FIELD_BYTES_1` (index 138 = `0x84 + OBJECT_END(6)`) with
    /// the stand state in byte 0 and the visibility flags in byte 3 — so a creature re-created
    /// while holding `SPELL_AURA_GHOST` keeps `UNIT_VIS_FLAG_GHOST` (0x01) rather than rendering
    /// solid until the next partial update. Bytes 1 (pet loyalty) and 2 (shapeshift form) stay 0.
    ///
    /// upstream: classic/src/game/Entities/UpdateFields.h `UNIT_FIELD_BYTES_1` (:126) +
    /// classic/src/game/Entities/Unit.h `UNIT_BYTES_1_OFFSET_VIS_FLAGS` (:83) /
    /// `UNIT_VIS_FLAG_GHOST` (:123)
    #[test]
    fn creature_create_carries_the_vis_flags_in_bytes_1_byte_3() {
        /// `UNIT_FIELD_BYTES_1`.
        const UNIT_FIELD_BYTES_1: u16 = 138;

        /// The create block's `(field, word)` pairs for a creature shaped by `build`.
        fn fields_of(build: impl FnOnce(&mut crate::entities::Creature)) -> Vec<(u16, u32)> {
            let mut creature = sample_creature();
            build(&mut creature);
            let (_opcode, body) = create_creature(
                &creature,
                None,
                7_000,
                creature.scale,
                (WALK_SPEED, RUN_SPEED),
                CreatureObserver::default(),
                &[],
            )
            .expect("the create builds");
            create_block_values(&body)
        }
        let word = |fields: &[(u16, u32)], index: u16| {
            fields
                .iter()
                .find(|(field, _value)| *field == index)
                .map(|(_field, value)| *value)
        };

        // A ghosted creature that is otherwise standing: byte 3 alone carries the flag.
        let ghosted = fields_of(|creature| creature.vis_flags = 0x01);
        assert_eq!(
            word(&ghosted, UNIT_FIELD_BYTES_1),
            Some(0x0100_0000),
            "UNIT_VIS_FLAG_GHOST sits in UNIT_FIELD_BYTES_1 byte 3, and 138 is the field index"
        );

        // Lying down AND ghosted: both bytes ride the one word, neither blanking the other.
        let lying = fields_of(|creature| {
            creature.stand_state = 7;
            creature.vis_flags = 0x01;
        });
        assert_eq!(
            word(&lying, UNIT_FIELD_BYTES_1),
            Some(0x0100_0007),
            "byte 0 is the stand state; writing one byte must not blank the other"
        );

        // A plain creature still writes nothing there.
        assert_eq!(
            word(&fields_of(|_| {}), UNIT_FIELD_BYTES_1),
            None,
            "an unremarkable creature leaves UNIT_FIELD_BYTES_1 out of its create"
        );
    }

    /// upd-06: a creature that is already on the map and walks into an observer's view is
    /// created with `UPDATETYPE_CREATE_OBJECT` (2); only inside its `Map::Add` window is it
    /// `CREATE_OBJECT2` (3).
    ///
    /// Derivation (mangos-classic): `Object::BuildCreateUpdateBlockForPlayer` (Object.cpp:159)
    /// starts with `updatetype = UPDATETYPE_CREATE_OBJECT` (UpdateData.h: 2) and promotes to
    /// `UPDATETYPE_CREATE_OBJECT2` (3) only `if (m_itsNewObject)` (:166-180). `m_itsNewObject` is
    /// false from the constructor (Object.cpp:48) and true only around `UpdateObjectVisibility` in
    /// `Map::Add<T>` (Map.cpp:502-504). The body opens u32 count, u8 has-transport, u8 update
    /// type, so byte 5 is the update type.
    #[test]
    fn upd_06_a_visibility_create_of_an_existing_creature_is_create_object() {
        let creature = sample_creature();
        let update_type = |new_object| {
            let (_opcode, body) = create_creature(
                &creature,
                None,
                7_000,
                creature.scale,
                (WALK_SPEED, RUN_SPEED),
                CreatureObserver {
                    new_object,
                    ..CreatureObserver::default()
                },
                &[],
            )
            .expect("the create builds");
            body.get(5).copied()
        };
        assert_eq!(
            update_type(false),
            Some(2),
            "UPDATETYPE_CREATE_OBJECT for a pre-existing unit"
        );
        assert_eq!(
            update_type(true),
            Some(3),
            "UPDATETYPE_CREATE_OBJECT2 inside the Map::Add window"
        );
    }

    /// upd-03: a creature's create shows `UNIT_FIELD_RANGEDATTACKTIME` (128, `PRIVATE`) to no
    /// observer, and the damage range (134, 135) and armor (`UNIT_FIELD_RESISTANCES`, 155,
    /// `PRIVATE | OWNER_ONLY | SPECIAL_INFO`) only to its master or its Beast Lore caster.
    /// upstream: classic/src/game/Entities/Object.cpp `Object::GetUpdateFieldFlagsForTarget`
    /// (:735-779) + `_SetCreateBits` (:824-833) over classic/src/game/Entities/UpdateFields.cpp
    /// (:91, :97-98, :118).
    #[test]
    fn upd_03_creature_create_hides_private_unit_fields_from_observers() {
        let mut creature = sample_creature();
        creature.min_damage = 10.0;
        creature.max_damage = 15.0;
        creature.ranged_attack_time_ms = 2000;
        creature.armor = 500;
        let present = |observer: CreatureObserver| -> Vec<u16> {
            let (_opcode, body) = create_creature(
                &creature,
                None,
                7_000,
                creature.scale,
                (WALK_SPEED, RUN_SPEED),
                observer,
                &[],
            )
            .expect("the create builds");
            create_block_values(&body)
                .into_iter()
                .map(|(field, _)| field)
                .filter(|field| [128, 134, 135, 155].contains(field))
                .collect()
        };
        assert_eq!(present(CreatureObserver::default()), Vec::<u16>::new());
        let master = CreatureObserver {
            owner: true,
            ..CreatureObserver::default()
        };
        assert_eq!(
            present(master),
            vec![134, 135, 155],
            "OWNER_ONLY, not PRIVATE"
        );
        let lore = CreatureObserver {
            special_info: true,
            ..CreatureObserver::default()
        };
        assert_eq!(
            present(lore),
            vec![134, 135, 155],
            "SPECIAL_INFO, not PRIVATE"
        );
    }
}
