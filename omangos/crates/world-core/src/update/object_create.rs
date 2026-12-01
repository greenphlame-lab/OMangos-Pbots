//! Non-player create-object packet builders, extracted from [`super`](super) (the `update.rs`
//! monolith split).
//!
//! `CREATE_OBJECT2` builders for the non-player entity types: gameobjects (+ rotation fields),
//! dynamic objects (+ the `dynobject_type` opcodes), transports, corpses (+ equipment fields), and
//! creatures (+ the extra combat/vitals field set). Byte-identical: the items move verbatim from
//! `update.rs`.

use shared::ObjectGuid;
use wire::server::update_object;
use wire::server::update_object::fields as uf;

use crate::entities::{Creature, Position};

use super::{
    BuildError, InFlightLeg, RUN_BACK_SPEED, SWIM_BACK_SPEED, SWIM_SPEED, TURN_RATE,
    UNIT_BYTE2_FLAG_AURAS, checked, living_movement_flags, packed_bytes,
};

/// `TYPEMASK_OBJECT | TYPEMASK_UNIT`. upstream: ObjectGuid.h `TypeMask`.
const TYPE_MASK_UNIT: u32 = 0x01 | 0x08;
/// `TYPEMASK_OBJECT | TYPEMASK_CORPSE`. upstream: ObjectGuid.h `TypeMask`.
const TYPE_MASK_CORPSE: u32 = 0x01 | 0x80;
/// `TYPEMASK_OBJECT | TYPEMASK_GAMEOBJECT`. upstream: ObjectGuid.h `TypeMask`.
const TYPE_MASK_GAMEOBJECT: u32 = 0x01 | 0x20;
/// `TYPEMASK_OBJECT | TYPEMASK_DYNAMICOBJECT`. upstream: ObjectGuid.h `TypeMask`.
const TYPE_MASK_DYNAMICOBJECT: u32 = 0x01 | 0x40;

/// The four `OBJECT_FIELD_*` words every create block opens with: the object's own guid (two
/// dwords), its type mask, its template entry and its scale.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::_Create` (`SetGuidValue(OBJECT_FIELD_GUID,
/// …)`, `SetUInt32Value(OBJECT_FIELD_TYPE, …)`, `SetFloatValue(OBJECT_FIELD_SCALE_X, …)`)
fn object_head(guid: ObjectGuid, type_mask: u32, entry: u32, scale: f32) -> Vec<(u16, u32)> {
    let [guid_low, guid_high] = guid_fields(uf::FIELD_OBJECT_GUID, guid.raw());
    vec![
        guid_low,
        guid_high,
        (uf::FIELD_OBJECT_TYPE, type_mask),
        (uf::FIELD_OBJECT_ENTRY, entry),
        (uf::FIELD_OBJECT_SCALE_X, scale.to_bits()),
    ]
}

/// A guid as the two dwords a descriptor slot pair holds, low then high.
fn guid_fields(base: u16, guid: u64) -> [(u16, u32); 2] {
    let [low, high] = [guid & u64::from(u32::MAX), guid >> 32];
    [
        (base, u32::try_from(low).unwrap_or(0)),
        (base + 1, u32::try_from(high).unwrap_or(0)),
    ]
}

/// `GO_DYNFLAG_LO_ACTIVATE` — the object answers a click (the client draws its interact cursor).
/// upstream: classic/src/game/Globals/SharedDefines.h `GameObjectDynamicLowFlags`.
pub const GO_DYNFLAG_LO_ACTIVATE: u32 = 0x01;
/// `GO_DYNFLAG_LO_SPARKLE` — the object glitters with the quest-yellow highlight.
/// upstream: classic/src/game/Globals/SharedDefines.h `GameObjectDynamicLowFlags`.
pub const GO_DYNFLAG_LO_SPARKLE: u32 = 0x08;

/// The `GAMEOBJECT_DYN_FLAGS` word ONE observer is told about a game object.
///
/// This is a **per-observer** value, not a property of the object: it is written fresh into every
/// create and every values-update the object sends, from that target's own quest state
/// (`activate_to_quest` is `GameObject::ActivateToQuest(target) || target->IsGameMaster()`). A
/// player with nothing to do here is told `0` and sees no highlight at all; the sparkle is the
/// server saying "this one is yours to click", which is why a chest that glitters for the player
/// carrying the quest stays dull for the one beside them.
///
/// `loot_ready` is the object's `GO_READY || GO_ACTIVATED` state, consulted only on the
/// QUESTGIVER/CHEST arm — a chest that has been emptied and is waiting to restock loses the
/// highlight even for a player who still needs it.
///
/// upstream: classic/src/game/Entities/Object.cpp [`Object::BuildValuesUpdate`] (:665-699, the
/// `GAMEOBJECT_DYN_FLAGS` arm of the gameobject case)
#[must_use]
pub fn gameobject_dyn_flags(go_type: u8, activate_to_quest: bool, loot_ready: bool) -> u32 {
    use crate::entities::go_type as kind;
    if !activate_to_quest {
        // "disable quest object" — the reference writes a plain zero.
        return 0;
    }
    match go_type {
        kind::QUESTGIVER | kind::CHEST => {
            if loot_ready {
                GO_DYNFLAG_LO_ACTIVATE | GO_DYNFLAG_LO_SPARKLE
            } else {
                0
            }
        }
        kind::GENERIC | kind::SPELL_FOCUS | kind::GOOBER => GO_DYNFLAG_LO_ACTIVATE,
        // "unknown, not happen" — every other type is left dark.
        _ => 0,
    }
}

/// Builds the raw `SMSG_UPDATE_OBJECT` body that creates a game object on ONE client.
///
/// `dyn_flags` is that observer's `GAMEOBJECT_DYN_FLAGS` word from [`gameobject_dyn_flags`] — the
/// create block is per-observer because the quest highlight is, so the same object must be built
/// once per recipient rather than broadcast from one buffer.
///
/// upstream: `GameObject::Create` — position/rotation both as fields and movement block, display,
/// flags, state ready, type, faction, animation progress 100 — written out by
/// `Object::BuildValuesUpdate`, which is where the dyn-flags word is (re)computed for the target.
/// All four `GAMEOBJECT_ROTATION` quaternion slots ride the create block: the 1.12 client bakes the
/// object's transform on the create and ignores a later rotation values-update, so
/// [`gameobject_rotation_fields`] patches the index-past-the-typed-builder slots 1-3 directly into
/// the create rather than a follow-up packet.
///
/// A `GAMEOBJECT_TYPE_TRANSPORT` (elevator, tram) adds `UPDATEFLAG_TRANSPORT` to its movement block
/// and closes it with a `u32` path-progress stamp, from which the client phases the lift's
/// animation; `clock_ms` is that stamp, the server's millisecond clock. An elevator's path progress
/// upstream is that clock wrapped by its animation's length, and the client wraps by the same
/// length, so the unwrapped clock puts it at the same point of its loop.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Create` (:223-227,
/// `m_updateFlag |= UPDATEFLAG_TRANSPORT` for type 11) + classic/src/game/Entities/Object.cpp
/// `Object::BuildMovementUpdate` (:367-374) + classic/src/game/Entities/Transports.cpp
/// `ElevatorTransport::Update` (:459)
///
/// # Errors
/// Returns [`BuildError`] if a template value does not fit a wire field.
pub fn create_gameobject(
    object: &crate::entities::GameObject,
    dyn_flags: u32,
    clock_ms: u32,
    new_object: bool,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    use crate::entities::go_type;
    let mut fields = object_head(object.guid, TYPE_MASK_GAMEOBJECT, object.entry, object.size);
    fields.extend([
        (uf::FIELD_GAMEOBJECT_DISPLAYID, object.display_id),
        // Flag columns are bitmasks: reinterpret, never clamp.
        (uf::FIELD_GAMEOBJECT_FLAGS, object.flags),
        (uf::FIELD_GAMEOBJECT_ROTATION, object.rotation[0].to_bits()),
        (uf::FIELD_GAMEOBJECT_STATE, u32::from(object.state)),
        (uf::FIELD_GAMEOBJECT_POS_X, object.position.x.to_bits()),
        (uf::FIELD_GAMEOBJECT_POS_Y, object.position.y.to_bits()),
        (uf::FIELD_GAMEOBJECT_POS_Z, object.position.z.to_bits()),
        (
            uf::FIELD_GAMEOBJECT_FACING,
            object.position.orientation.to_bits(),
        ),
        (uf::FIELD_GAMEOBJECT_FACTION, object.faction),
        (uf::FIELD_GAMEOBJECT_TYPE_ID, u32::from(object.go_type)),
        (
            uf::FIELD_GAMEOBJECT_ANIMPROGRESS,
            u32::from(object.anim_progress),
        ),
    ]);
    // The dyn-flags word rides EVERY non-transport gameobject create, zero included — the reference
    // forces the field into the update mask (`updateMask->SetBit(GAMEOBJECT_DYN_FLAGS)`) before it
    // writes the target's value. A transport is excluded from that whole branch
    // (`!((GameObject*)this)->IsTransport()`), so its create carries no dyn-flags field at all.
    // upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` (the
    // `UPDATETYPE_CREATE_OBJECT` gameobject branch).
    if !matches!(object.go_type, go_type::TRANSPORT | go_type::MO_TRANSPORT) {
        fields.push((uf::FIELD_GAMEOBJECT_DYN_FLAGS, dyn_flags));
    }
    // A path-following transport (elevator/tram) carries its stop pause (`data0`) in
    // GAMEOBJECT_LEVEL so the client times the pauses in its animated route. The oracle sets it only
    // for GAMEOBJECT_TYPE_TRANSPORT; other GOs leave it 0. upstream: GameObject::Create's
    // TYPE_TRANSPORT branch (`SetUInt32Value(GAMEOBJECT_LEVEL, transport.pause)`).
    // Every other object carries its own level there: a spell-summoned one its caster's
    // (`Spell::EffectSummonObject` :4774, `Spell::EffectTransmitted` :5402), a world spawn none —
    // a zero field stays out of the create mask, as the reference's `_SetCreateBits` leaves it.
    if object.go_type == go_type::TRANSPORT {
        fields.push((uf::FIELD_GAMEOBJECT_LEVEL, object.data[0]));
    } else if object.level != 0 {
        fields.push((uf::FIELD_GAMEOBJECT_LEVEL, object.level));
    }
    // The rotation quaternion slots 1-3 (slot 0 is above). They MUST ride the create: the 1.12
    // client bakes a game object's transform when it first receives the create block and ignores a
    // subsequent GAMEOBJECT_ROTATION values-update, so splitting the yaw-bearing slots into a
    // follow-up packet renders the object at the wrong facing (confirmed live: the Altar of Zanza
    // spawned ~110° off). upstream: GameObject::Create sets all four slots before the create.
    fields.extend(gameobject_rotation_fields(object));
    let block = update_object::fields_block(&fields);
    let movement = if object.go_type == go_type::TRANSPORT {
        update_object::transport_movement(
            object.position.x,
            object.position.y,
            object.position.z,
            object.position.orientation,
            clock_ms,
        )
    } else {
        update_object::has_position_movement(
            object.position.x,
            object.position.y,
            object.position.z,
            object.position.orientation,
        )
    };
    let create = update_object::create_object_block(
        create_kind(new_object),
        object.guid.raw(),
        update_object::object_type::GAMEOBJECT,
        &movement,
        &block,
    );
    Ok(update_object::update_object(false, &[create]))
}

/// The `DYNAMICOBJECT_BYTES` type byte values (`DynamicObjectType`): the ground-area-spell visual
/// behind a persistent area aura, and the far-sight focus the client centres its camera on.
/// upstream: classic/src/game/Entities/DynamicObject.h `DynamicObjectType`.
pub mod dynobject_type {
    /// `DYNAMIC_OBJECT_AREA_SPELL` — the pulsing ground circle of a persistent area aura (Blizzard,
    /// Rain of Fire, Hurricane, Volley, Flare).
    pub const AREA_SPELL: u8 = 0x1;
    /// `DYNAMIC_OBJECT_FARSIGHT_FOCUS` — the invisible viewpoint a far-sight spell (`Eye of Kilrogg`,
    /// scrying) binds the caster's camera to.
    pub const FARSIGHT_FOCUS: u8 = 0x2;
}

/// Builds the `SMSG_UPDATE_OBJECT` that creates a `DynamicObject` (`TYPEID_DYNAMICOBJECT`) in a
/// nearby player's client: the ground visual of a persistent area aura, or a far-sight viewpoint.
///
/// A dynobject is `TYPEMASK_OBJECT | TYPEMASK_DYNAMICOBJECT` with a position-only movement block (no
/// `MovementInfo`, no speeds — it never moves). The `OBJECT_FIELD_ENTRY` is the spell id, the scale is
/// `DEFAULT_OBJECT_SCALE`, and the `DYNAMICOBJECT_*` fields carry the caster, the type byte, the spell
/// id, the radius, and the world position the visual is anchored at.
///
/// upstream: classic/src/game/Entities/DynamicObject.cpp `DynamicObject::Create` +
/// `Object::BuildCreateUpdateBlockForPlayer` (the dynobject path).
///
/// # Errors
/// Returns [`BuildError`] if the spell id does not fit the `OBJECT_FIELD_ENTRY` wire field.
#[must_use]
pub fn create_dynamic_object(
    guid: ObjectGuid,
    caster: ObjectGuid,
    spell_id: u32,
    type_byte: u8,
    radius: f32,
    position: &Position,
    new_object: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    /// upstream: `DEFAULT_OBJECT_SCALE`.
    const DEFAULT_OBJECT_SCALE: f32 = 1.0;
    let mut fields = object_head(
        guid,
        TYPE_MASK_DYNAMICOBJECT,
        spell_id,
        DEFAULT_OBJECT_SCALE,
    );
    fields.extend(guid_fields(uf::FIELD_DYNAMICOBJECT_CASTER, caster.raw()));
    fields.extend([
        // upstream: `SetByteValue(DYNAMICOBJECT_BYTES, 0, type)` — only byte 0 carries the type.
        (uf::FIELD_DYNAMICOBJECT_BYTES, u32::from(type_byte)),
        (uf::FIELD_DYNAMICOBJECT_SPELLID, spell_id),
        (uf::FIELD_DYNAMICOBJECT_RADIUS, radius.to_bits()),
        (uf::FIELD_DYNAMICOBJECT_POS_X, position.x.to_bits()),
        (uf::FIELD_DYNAMICOBJECT_POS_Y, position.y.to_bits()),
        (uf::FIELD_DYNAMICOBJECT_POS_Z, position.z.to_bits()),
        (
            uf::FIELD_DYNAMICOBJECT_FACING,
            position.orientation.to_bits(),
        ),
    ]);
    let movement = update_object::has_position_movement(
        position.x,
        position.y,
        position.z,
        position.orientation,
    );
    // `HIGHGUID_DYNAMICOBJECT` is in the reference's CREATE_OBJECT2 upgrade switch
    // (`Object::BuildCreateUpdateBlockForPlayer`), taken inside the `Map::Add` window.
    let create = update_object::create_object_block(
        create_kind(new_object),
        guid.raw(),
        update_object::object_type::DYNAMICOBJECT,
        &movement,
        &update_object::fields_block(&fields),
    );
    update_object::update_object(false, &[create])
}

/// The create block for a big transport (`GAMEOBJECT_TYPE_MO_TRANSPORT`). The client
/// animates the route itself from the same taxi path; the `TRANSPORT` update flag's
/// path-progress timestamp is what keeps its animation in step with the server's clock.
///
/// Sent as plain `UPDATETYPE_CREATE_OBJECT`: `HIGHGUID_MO_TRANSPORT` is deliberately
/// absent from the reference's `CREATE_OBJECT2` promotion switch, and the client's
/// transport registration — what lets a standing player ATTACH to the deck and start
/// flagging movement with `MOVEFLAG_ONTRANSPORT` — keys on it. A `CREATE_OBJECT2`
/// zeppelin renders and animates, but nobody can board it (field-debugged: riders never
/// sent a single flagged packet).
///
/// upstream: `Transport::Create` (`UPDATEFLAG_TRANSPORT | UPDATEFLAG_ALL |
/// UPDATEFLAG_HAS_POSITION`, `GO_STATE_READY`, `GAMEOBJECT_FACTION`) +
/// `Object::BuildCreateUpdateBlockForPlayer` (the update-type switch).
///
/// # Errors
/// Returns [`BuildError`] if a template value exceeds its wire field.
#[must_use]
pub fn create_transport(
    spec: &crate::transports::TransportSpec,
    position: (f32, f32, f32),
    orientation: f32,
    progress_ms: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    /// upstream: `GO_STATE_READY`.
    const GO_STATE_READY: u32 = 1;
    /// `GAMEOBJECT_TYPE_MO_TRANSPORT`.
    const MO_TRANSPORT: u32 = 15;
    const ANIM_PROGRESS_DEFAULT: u32 = 100;
    let guid = ObjectGuid::from_high_counter(shared::HighGuid::MoTransport, spec.entry);
    let (x, y, z) = position;
    let mut fields = object_head(guid, TYPE_MASK_GAMEOBJECT, spec.entry, spec.size);
    fields.extend([
        (uf::FIELD_GAMEOBJECT_DISPLAYID, spec.display_id),
        (uf::FIELD_GAMEOBJECT_FLAGS, spec.flags),
        (uf::FIELD_GAMEOBJECT_STATE, GO_STATE_READY),
        (uf::FIELD_GAMEOBJECT_POS_X, x.to_bits()),
        (uf::FIELD_GAMEOBJECT_POS_Y, y.to_bits()),
        (uf::FIELD_GAMEOBJECT_POS_Z, z.to_bits()),
        (uf::FIELD_GAMEOBJECT_FACING, orientation.to_bits()),
        (uf::FIELD_GAMEOBJECT_TYPE_ID, MO_TRANSPORT),
        (uf::FIELD_GAMEOBJECT_ANIMPROGRESS, ANIM_PROGRESS_DEFAULT),
    ]);
    if spec.faction != 0 {
        fields.push((uf::FIELD_GAMEOBJECT_FACTION, spec.faction));
    }
    let movement = update_object::transport_movement(x, y, z, orientation, progress_ms);
    let create = update_object::create_object_block(
        update_object::CreateKind::Object,
        guid.raw(),
        update_object::object_type::GAMEOBJECT,
        &movement,
        &update_object::fields_block(&fields),
    );
    update_object::update_object(true, &[create])
}

/// The raw `(field, value)` pairs for a game object's rotation quaternion slots 1–3
/// (`GAMEOBJECT_ROTATION` base 10; the typed builder reaches only slot 0).
///
/// upstream: `GameObject::UpdateRotationFields` — slots 2/3 default to `sin/cos(orientation / 2)`.
#[must_use]
pub fn gameobject_rotation_fields(object: &crate::entities::GameObject) -> Vec<(u16, u32)> {
    let (mut r2, mut r3) = (object.rotation[2], object.rotation[3]);
    if r2 == 0.0 && r3 == 0.0 {
        r2 = (object.position.orientation / 2.0).sin();
        r3 = (object.position.orientation / 2.0).cos();
    }
    [(1u16, object.rotation[1]), (2, r2), (3, r3)]
        .into_iter()
        .filter(|&(_, v)| v != 0.0)
        .map(|(slot, v)| (uf::FIELD_GAMEOBJECT_ROTATION + slot, v.to_bits()))
        .collect()
}

/// Builds the raw `SMSG_UPDATE_OBJECT` body that creates a player's corpse (the body the ghost
/// runs back to) on a client.
///
/// upstream: `Corpse::Create` + `Player::CreateCorpse` — owner, position fields, native display,
/// appearance bytes, and flags `CORPSE_FLAG_UNK2`. The 19 indexed `CORPSE_FIELD_ITEM` words (worn
/// gear) are beyond the typed builder, so [`corpse_equipment_fields`] patches them straight into
/// the create's values block. They MUST ride the create: the 1.12 client bakes what a corpse wears
/// when it first receives the create block and ignores a later `CORPSE_FIELD_ITEM` values-update
/// (the same split that rendered game objects at the wrong facing before the rotation quaternion
/// rode the create). upstream: `Player::CreateCorpse` writes every item word before the corpse is
/// registered, so the reference's create always carries the gear.
///
/// # Errors
/// Returns [`BuildError`] if the display id does not fit the wire's `i32` field.
pub fn corpse_object(
    corpse: &crate::entities::PlayerCorpse,
    new_object: bool,
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    /// upstream: `DEFAULT_OBJECT_SCALE`.
    const DEFAULT_OBJECT_SCALE: f32 = 1.0;
    // A corpse's `OBJECT_FIELD_ENTRY` stays 0: it has no template row.
    let mut fields = object_head(corpse.guid, TYPE_MASK_CORPSE, 0, DEFAULT_OBJECT_SCALE);
    fields.extend(guid_fields(uf::FIELD_CORPSE_OWNER, corpse.owner.raw()));
    fields.extend([
        (
            uf::FIELD_CORPSE_FACING,
            corpse.position.orientation.to_bits(),
        ),
        (uf::FIELD_CORPSE_POS_X, corpse.position.x.to_bits()),
        (uf::FIELD_CORPSE_POS_X + 1, corpse.position.y.to_bits()),
        (uf::FIELD_CORPSE_POS_X + 2, corpse.position.z.to_bits()),
        (uf::FIELD_CORPSE_DISPLAY_ID, corpse.display_id),
        (uf::FIELD_CORPSE_GUILD, corpse.guild_id),
        (
            uf::FIELD_CORPSE_BYTES_1,
            packed_bytes(0, corpse.race, corpse.gender, corpse.appearance.skin),
        ),
        (
            uf::FIELD_CORPSE_BYTES_2,
            packed_bytes(
                corpse.appearance.face,
                corpse.appearance.hair_style,
                corpse.appearance.hair_color,
                corpse.appearance.facial_hair,
            ),
        ),
        // The body's static flags (CORPSE_FLAG_UNK2, plus CORPSE_FLAG_BONES once converted) and the
        // dynamic lootable bit (set on strippable battleground bones).
        // upstream: the two corpse flag fields.
        (uf::FIELD_CORPSE_FLAGS, corpse.flags),
        (uf::FIELD_CORPSE_DYNAMIC_FLAGS, corpse.dynamic_flags),
    ]);
    fields.extend(corpse_equipment_fields(corpse));
    let block = update_object::fields_block(&fields);
    let movement = update_object::has_position_movement(
        corpse.position.x,
        corpse.position.y,
        corpse.position.z,
        corpse.position.orientation,
    );
    // Corpse-class guids are in the reference's CREATE_OBJECT2 upgrade list
    // (`Object::BuildCreateUpdateBlockForPlayer`), unlike items, taken inside the `Map::Add`
    // window.
    let create = update_object::create_object_block(
        create_kind(new_object),
        corpse.guid.raw(),
        update_object::object_type::CORPSE,
        &movement,
        &block,
    );
    Ok(update_object::update_object(false, &[create]))
}

/// The raw `(field, value)` pairs for a corpse's worn gear (`CORPSE_FIELD_ITEM` base 13), which the
/// typed builder cannot index.
fn corpse_equipment_fields(corpse: &crate::entities::PlayerCorpse) -> Vec<(u16, u32)> {
    corpse
        .equipment
        .iter()
        .map(|&(slot, word)| (uf::FIELD_CORPSE_ITEM + u16::from(slot), word))
        .collect()
}

/// The update type of a create: `UPDATETYPE_CREATE_OBJECT2` only while the object is inside its
/// `Map::Add` window (`m_itsNewObject`); a pre-existing object walking into an observer's view is a
/// plain `UPDATETYPE_CREATE_OBJECT`. Every caller here builds a unit, gameobject, dynamic object or
/// corpse, all of which are in the reference's promotion switch.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer`
/// (:159, :166-180); classic/src/game/Maps/Map.cpp `Map::Add<T>` (:502-504)
fn create_kind(new_object: bool) -> update_object::CreateKind {
    if new_object {
        update_object::CreateKind::Object2
    } else {
        update_object::CreateKind::Object
    }
}

/// The observer a creature's create is built for, as `Object::BuildCreateUpdateBlockForPlayer`
/// sees it: whether the creature is inside its `Map::Add` window, and which of the
/// observer-gated field groups `GetUpdateFieldFlagsForTarget` grants this observer.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::GetUpdateFieldFlagsForTarget`
/// (:735-779)
#[derive(Debug, Clone, Copy, Default)]
pub struct CreatureObserver {
    /// The creature is inside its `Map::Add` window (`m_itsNewObject`): `CREATE_OBJECT2`.
    pub new_object: bool,
    /// The observer is the creature's master (`GetMasterGuid() == target`): `UF_FLAG_OWNER_ONLY`.
    pub owner: bool,
    /// The creature carries `UNIT_DYNFLAG_SPECIALINFO` and the observer cast the Beast Lore
    /// (`SPELL_AURA_EMPATHY`) on it (`Player::CanSeeSpecialInfoOf`): `UF_FLAG_SPECIAL_INFO`.
    pub special_info: bool,
    /// The creature's melee victim while it is melee-attacking (`GetVictim()` with
    /// `UNIT_STAT_MELEE_ATTACKING`): `UPDATEFLAG_HAS_ATTACKING_TARGET` and its packed guid.
    pub victim: Option<ObjectGuid>,
    /// The transport the creature stands on and its offset there (a pet aboard with its owner):
    /// `MOVEFLAG_ONTRANSPORT` and the transport block of its movement info.
    /// upstream: `Object::BuildMovementUpdate` writing `m_movementInfo` (`t_guid`, `t_pos`).
    pub aboard: Option<wire::TransportPose>,
}

/// Builds the raw `SMSG_UPDATE_OBJECT` body that creates `creature` in a nearby player's client.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer` (unit path)
///
/// # Errors
/// Returns [`BuildError`] if a vital does not fit a wire field.
pub fn create_creature(
    creature: &Creature,
    leg: Option<&InFlightLeg>,
    timestamp_ms: u32,
    scale: f32,
    speeds: (f32, f32),
    observer: CreatureObserver,
    private: &[(u16, u32)],
) -> Result<(wire::ServerOpcode, Vec<u8>), BuildError> {
    // A creature is not the recipient, so no `SELF` flag.
    let (mut raw_flags, spline) = living_movement_flags(creature.hover, creature.levitating, leg);
    if observer.aboard.is_some() {
        raw_flags |= wire::MOVEFLAG_ONTRANSPORT;
    }
    let info = wire::MovementInfo {
        flags: raw_flags,
        transport: observer.aboard,
        timestamp: timestamp_ms,
        position: wire::Vector3d {
            x: creature.position.x,
            y: creature.position.y,
            z: creature.position.z,
        },
        orientation: creature.position.orientation,
        ..wire::MovementInfo::default()
    };
    let (walking_speed, running_speed) = speeds;
    let movement = update_object::living_create_movement(
        false,
        raw_flags,
        &info,
        &update_object::CreateSpeeds {
            walk: walking_speed,
            run: running_speed,
            run_back: RUN_BACK_SPEED,
            swim: SWIM_SPEED,
            swim_back: SWIM_BACK_SPEED,
            turn_rate: TURN_RATE,
        },
        spline.as_deref(),
        observer.victim.map(ObjectGuid::raw),
    );
    let block = update_object::create_object_block(
        create_kind(observer.new_object),
        creature.guid.raw(),
        update_object::object_type::UNIT,
        &movement,
        &update_object::fields_block(&creature_create_fields(creature, scale, observer, private)?),
    );
    Ok(update_object::update_object(false, &[block]))
}

/// The descriptor fields of a creature's create block: the object head, its vitals and combat
/// geometry, and the flag/stat/cosmetic slots that are only written when non-zero (as on a freshly
/// created reference object).
///
/// `UNIT_FIELD_BYTES_0` (race 0 / unit class / gender / power type) is NOT here — it rides the raw
/// lane in [`creature_extra_fields`], which every create is followed by.
///
/// The observer-gated fields follow `_SetCreateBits`: `UNIT_FIELD_RANGEDATTACKTIME` is
/// `UF_FLAG_PRIVATE` (only the unit itself, never a creature's observer), and the damage range and
/// `UNIT_FIELD_RESISTANCES` (armor) are `PRIVATE | OWNER_ONLY | SPECIAL_INFO`, so only the
/// creature's master or its Beast Lore caster sees them.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` (the unit path),
/// `Object::_SetCreateBits` (:824-833) over classic/src/game/Entities/UpdateFields.cpp (:91,
/// :97-98, :118)
///
/// # Errors
/// Returns [`BuildError`] if a vital does not fit a wire field.
fn creature_create_fields(
    creature: &Creature,
    scale: f32,
    observer: CreatureObserver,
    private: &[(u16, u32)],
) -> Result<Vec<(u16, u32)>, BuildError> {
    let sees_combat_stats = observer.owner || observer.special_info;
    // `creature.scale` is the template base; `scale` folds in any live MOD_SCALE aura so a late
    // observer sees the grown/shrunk creature. upstream: OBJECT_FIELD_SCALE_X.
    let mut fields = object_head(creature.guid, TYPE_MASK_UNIT, creature.entry, scale);
    fields.extend([
        (uf::FIELD_UNIT_HEALTH, checked(creature.health, "health")?),
        (
            uf::FIELD_UNIT_MAXHEALTH,
            checked(creature.max_health, "max_health")?,
        ),
        (
            uf::FIELD_UNIT_LEVEL,
            checked(u32::from(creature.level), "level")?,
        ),
        (
            uf::FIELD_UNIT_FACTIONTEMPLATE,
            checked(creature.faction, "faction")?,
        ),
        (
            uf::FIELD_UNIT_DISPLAYID,
            checked(creature.display_id, "display_id")?,
        ),
        (
            uf::FIELD_UNIT_NATIVEDISPLAYID,
            checked(creature.display_id, "display_id")?,
        ),
        // Combat geometry/timing. upstream: Creature::InitEntry (attack times are integer ms).
        (
            uf::FIELD_UNIT_BOUNDINGRADIUS,
            creature.bounding_radius.to_bits(),
        ),
        (uf::FIELD_UNIT_COMBATREACH, creature.combat_reach.to_bits()),
        (uf::FIELD_UNIT_BASEATTACKTIME, creature.attack_time_ms),
        (uf::FIELD_UNIT_MOD_CAST_SPEED, 1.0_f32.to_bits()),
    ]);
    if sees_combat_stats {
        fields.extend([
            (uf::FIELD_UNIT_MINDAMAGE, creature.min_damage.to_bits()),
            (uf::FIELD_UNIT_MAXDAMAGE, creature.max_damage.to_bits()),
        ]);
    }
    // Only non-zero flag/stat fields enter the mask, as on a freshly created reference object.
    // Flag columns are bitmasks: reinterpret, never clamp.
    if creature.unit_flags != 0 {
        fields.push((uf::FIELD_UNIT_FLAGS, creature.unit_flags));
    }
    if creature.npc_flags != 0 {
        fields.push((
            uf::FIELD_UNIT_NPC_FLAGS,
            checked(creature.npc_flags, "npc_flags")?,
        ));
    }
    if creature.dynamic_flags != 0 {
        fields.push((
            uf::FIELD_UNIT_DYNAMIC_FLAGS,
            checked(creature.dynamic_flags, "dynamic_flags")?,
        ));
    }
    if sees_combat_stats && creature.armor != 0 {
        // `UNIT_FIELD_RESISTANCES[0]` is armor — `Unit::SetArmor` writes the base slot.
        fields.push((
            uf::FIELD_UNIT_RESISTANCES,
            checked(creature.armor, "armor")?,
        ));
    }
    if creature.max_mana != 0 {
        fields.push((uf::FIELD_UNIT_POWER1, checked(creature.mana, "mana")?));
        fields.push((
            uf::FIELD_UNIT_MAXPOWER1,
            checked(creature.max_mana, "max mana")?,
        ));
    }
    fields.extend(creature_cosmetic_fields(creature)?);
    // The observer-gated stat block the caller computed for this observer (the master's stats,
    // attack power and pet bar; a Beast Lore caster's resistances). Only non-zero values enter a
    // create. upstream: `_SetCreateBits` (`GetUInt32Value(index) != 0`).
    fields.extend(private.iter().copied().filter(|&(_, value)| value != 0));
    Ok(fields)
}

/// Every descriptor field a creature's create shows `observer`: the create block's own fields and
/// the raw lane [`creature_extra_fields`] that follows it, keyed by index.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::_SetCreateBits` (:824-833)
///
/// # Errors
/// Returns [`BuildError`] if a vital does not fit a wire field.
pub fn creature_descriptor(
    creature: &Creature,
    scale: f32,
    observer: CreatureObserver,
    private: &[(u16, u32)],
) -> Result<std::collections::BTreeMap<u16, u32>, BuildError> {
    let mut fields: std::collections::BTreeMap<u16, u32> =
        creature_create_fields(creature, scale, observer, private)?
            .into_iter()
            .collect();
    fields.extend(creature_extra_fields(creature));
    Ok(fields)
}

/// The values update that takes an observer from descriptor `old` to `new`: every field whose value
/// differs, a field `new` no longer carries reading 0 — a create omits zero fields, so absent IS 0.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::_SetUpdateBits` (`m_changedValues`)
#[must_use]
pub fn changed_descriptor_fields(
    old: &std::collections::BTreeMap<u16, u32>,
    new: &std::collections::BTreeMap<u16, u32>,
) -> Vec<(u16, u32)> {
    let indices: std::collections::BTreeSet<u16> = old.keys().chain(new.keys()).copied().collect();
    indices
        .into_iter()
        .filter_map(|index| {
            let before = old.get(&index).copied().unwrap_or(0);
            let after = new.get(&index).copied().unwrap_or(0);
            (before != after).then_some((index, after))
        })
        .collect()
}

/// A creature's cosmetic descriptor slots: the addon's mount and looping emote, the stand state and
/// visibility flags packed into `UNIT_FIELD_BYTES_1`, the sheath and misc-flags byte pair in
/// `UNIT_FIELD_BYTES_2`, and the main-hand virtual weapon.
///
/// Everything here is written only when non-zero, except `UNIT_FIELD_BYTES_2` — the reference
/// always sets `UNIT_BYTE2_FLAG_AURAS`, so that word always rides.
///
/// upstream: `Creature::LoadCreatureAddon`; `Creature::Create` → `SetSheath(SHEATH_STATE_MELEE)`
///
/// # Errors
/// Returns [`BuildError`] if an addon value does not fit a wire field.
fn creature_cosmetic_fields(creature: &Creature) -> Result<Vec<(u16, u32)>, BuildError> {
    /// Creatures spawn with their weapons sheathed on the back/hip.
    /// upstream: `Creature::Create` → `SetSheath(SHEATH_STATE_MELEE)`.
    const SHEATH_STATE_MELEE: u8 = 1;
    let mut fields = Vec::new();
    // Addon cosmetics: mounts, sleeping/sitting stand states, looping emotes, sheath.
    // upstream: Creature::LoadCreatureAddon; the no-addon sheath default is melee
    // (Creature::Create → SetSheath(SHEATH_STATE_MELEE)).
    let addon = creature.addon.as_ref();
    if let Some(addon) = addon
        && addon.mount != 0
    {
        fields.push((
            uf::FIELD_UNIT_MOUNTDISPLAYID,
            checked(addon.mount, "addon mount")?,
        ));
    }
    // A script's emote state wins over the addon's, like the sheath: it is what the creature is
    // playing right now. upstream: the live `UNIT_NPC_EMOTESTATE` field.
    let emote_state = creature
        .emote_state
        .unwrap_or_else(|| addon.map_or(0, |addon| addon.emote_state));
    if emote_state != 0 {
        fields.push((
            uf::FIELD_UNIT_NPC_EMOTESTATE,
            checked(emote_state, "emote state")?,
        ));
    }
    // The creature's live stand state (a script may lay it down, e.g. a triage patient)
    // wins over the addon's; the create must carry it or a just-spawned laid-down creature
    // renders standing until the next update. upstream: `UNIT_FIELD_BYTES_1` byte 0.
    let stand_state = match creature.stand_state {
        0 => addon.map_or(0, |addon| addon.stand_state),
        live => live,
    };
    // Byte 3 is the visibility flags (`UNIT_VIS_FLAG_*`), which `Aura::HandleAuraGhost` sets on any
    // unit; a creature re-created while holding it must keep the shading. Bytes 1 and 2 (pet
    // loyalty, shapeshift form) stay 0 — this port's creatures carry neither.
    if stand_state != 0 || creature.vis_flags != 0 {
        fields.push((
            uf::FIELD_UNIT_BYTES_1,
            packed_bytes(stand_state, 0, 0, creature.vis_flags),
        ));
    }
    // UNIT_FIELD_BYTES_2: byte 0 the sheath state, byte 1 the misc-flags with UNIT_BYTE2_FLAG_AURAS
    // so the creature's auras show as positive and are dispellable (always set, like the oracle).
    // upstream: Creature.cpp SetByteValue(UNIT_FIELD_BYTES_2, MISC_FLAGS, UNIT_BYTE2_FLAG_AURAS) +
    // SetSheath.
    // A script-set sheath (SCRIPT_COMMAND_SET_SHEATHE) wins over the addon's, like stand state.
    let sheath = creature
        .sheath_state
        .unwrap_or_else(|| addon.map_or(SHEATH_STATE_MELEE, |addon| addon.sheath_state));
    fields.push((
        uf::FIELD_UNIT_BYTES_2,
        packed_bytes(sheath, UNIT_BYTE2_FLAG_AURAS, 0, 0),
    ));
    // Main-hand virtual weapon slot 0; `creature_extra_fields` carries the off-hand and ranged
    // slots and every slot's sheath word on the raw lane.
    if let Some(item) = &creature.equipment[0] {
        fields.push((
            uf::FIELD_UNIT_VIRTUAL_ITEM_SLOT_DISPLAY,
            checked(item.display, "virtual item display")?,
        ));
        fields.push((
            uf::FIELD_UNIT_VIRTUAL_ITEM_INFO,
            u32::from_le_bytes(item.info),
        ));
    }
    Ok(fields)
}

/// The raw `(field, value)` pairs for a creature's virtual weapons beyond the typed builder's
/// reach: display words for slots 1–2 (off hand, ranged), the info word 0 of those slots, and
/// every slot's info word 1 (the sheath byte).
///
/// upstream: `Creature::SetVirtualItem` — `UNIT_VIRTUAL_ITEM_SLOT_DISPLAY` base 37,
/// `UNIT_VIRTUAL_ITEM_INFO` base 40 (two words per slot).
#[must_use]
pub fn creature_extra_fields(creature: &Creature) -> Vec<(u16, u32)> {
    /// `UNIT_FIELD_BYTES_0` — race (byte 0), unit class (byte 1), gender (byte 2), power type (byte
    /// 3). The power-type byte drives the target frame's power-bar kind.
    const UNIT_BYTES_0: u16 = 36;
    const VIRTUAL_ITEM_SLOT_DISPLAY: u16 = 37;
    const VIRTUAL_ITEM_INFO: u16 = 40;
    let mut fields = Vec::new();
    // Race 0 (creatures have no race); class from the template; power type from the creature's
    // STORED `power_type`, not re-derived from the class. Deriving it here published rage for every
    // hunter pet: `Pet::CreateBaseAtCreature` calls `SetPowerType(POWER_FOCUS)` (`Pet.cpp:1171`) on
    // a pet whose template class is an ordinary warrior, and a create block that recomputes from the
    // class cannot know that — so the correct byte written at tame time was overwritten on every
    // re-sight, and no observer but the owner ever saw it.
    // Gender (byte 2) is the spawned model's `creature_model_info.gender`.
    // upstream: Creature.cpp's SetByteValue(UNIT_FIELD_BYTES_0, …) + Unit::SetPowerType.
    let bytes_0 = (u32::from(creature.unit_class) << 8)
        | (u32::from(creature.gender) << 16)
        | (u32::from(creature.power_type) << 24);
    fields.push((UNIT_BYTES_0, bytes_0));
    for (slot, item) in (0u16..).zip(&creature.equipment) {
        let Some(item) = item else {
            continue;
        };
        if slot > 0 {
            if item.display != 0 {
                fields.push((VIRTUAL_ITEM_SLOT_DISPLAY + slot, item.display));
            }
            let info = u32::from_le_bytes(item.info);
            if info != 0 {
                fields.push((VIRTUAL_ITEM_INFO + slot * 2, info));
            }
        }
        if item.sheath != 0 {
            fields.push((VIRTUAL_ITEM_INFO + slot * 2 + 1, u32::from(item.sheath)));
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::go_type;

    /// A creature's create carries the looping emote it is PLAYING: a script's emote state wins over
    /// the addon's, and a script that cleared it (`Some(0)`) sends none — so a player who comes into
    /// range after the script ran sees what the players already there see.
    ///
    /// upstream: the live `UNIT_NPC_EMOTESTATE` update field, written by `Unit::HandleEmote` and
    /// `Creature::LoadCreatureAddon` and read back by `Object::BuildCreateUpdateBlockForPlayer`
    #[test]
    fn a_creatures_create_carries_its_live_emote_state() {
        let emote_field = |live: Option<u32>| {
            let mut creature = Creature::test_dummy();
            creature.addon = Some(crate::entities::CreatureAddon {
                emote_state: 10,
                ..crate::entities::CreatureAddon::default()
            });
            creature.emote_state = live;
            creature_create_fields(&creature, 1.0, CreatureObserver::default(), &[])
                .expect("the dummy's vitals fit")
                .into_iter()
                .find(|&(field, _)| field == uf::FIELD_UNIT_NPC_EMOTESTATE)
                .map(|(_, value)| value)
        };
        assert_eq!(emote_field(None), Some(10), "no script: the addon's emote");
        assert_eq!(emote_field(Some(233)), Some(233), "the script's emote wins");
        assert_eq!(emote_field(Some(0)), None, "a cleared emote is not sent");
    }

    /// The polarity of the two arms, which the port had **inverted**: upstream sparkles the
    /// `QUESTGIVER`/`CHEST` pair and gives `GENERIC`/`SPELL_FOCUS`/`GOOBER` a bare `ACTIVATE`. The
    /// port had it the other way round, so every one of the 10,443 `GENERIC`, 3,025 `SPELL_FOCUS`
    /// and 796 `GOOBER` spawns glittered while the 322 questgiver objects never did.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` (:665-699)
    #[test]
    fn only_questgivers_and_chests_sparkle() {
        for kind in [go_type::QUESTGIVER, go_type::CHEST] {
            assert_eq!(
                gameobject_dyn_flags(kind, true, true),
                GO_DYNFLAG_LO_ACTIVATE | GO_DYNFLAG_LO_SPARKLE,
                "go type {kind} sparkles"
            );
        }
        for kind in [go_type::GENERIC, go_type::SPELL_FOCUS, go_type::GOOBER] {
            assert_eq!(
                gameobject_dyn_flags(kind, true, true),
                GO_DYNFLAG_LO_ACTIVATE,
                "go type {kind} activates without sparkling"
            );
        }
        // "unknown, not happen" — every other type stays dark even when it would activate.
        assert_eq!(gameobject_dyn_flags(go_type::DOOR, true, true), 0);
    }

    /// The `IsActivateToQuest` gate is the whole point: with nothing for the observer to do the
    /// reference writes a plain zero, not a dimmer flag word.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` —
    /// `else *data << uint32(0); // disable quest object`
    #[test]
    fn an_observer_with_nothing_to_do_is_told_zero() {
        for kind in [
            go_type::QUESTGIVER,
            go_type::CHEST,
            go_type::GENERIC,
            go_type::SPELL_FOCUS,
            go_type::GOOBER,
        ] {
            assert_eq!(
                gameobject_dyn_flags(kind, false, true),
                0,
                "go type {kind} must be dark for an ineligible observer"
            );
        }
    }

    /// The `GO_READY || GO_ACTIVATED` guard rides only the QUESTGIVER/CHEST arm — a spent chest is
    /// dark, while a goober's activate bit is unaffected by loot state.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` — the loot-state
    /// `if` sits inside the `QUESTGIVER`/`CHEST` case only
    #[test]
    fn the_loot_state_guard_applies_to_chests_and_questgivers_alone() {
        assert_eq!(gameobject_dyn_flags(go_type::CHEST, true, false), 0);
        assert_eq!(gameobject_dyn_flags(go_type::QUESTGIVER, true, false), 0);
        assert_eq!(
            gameobject_dyn_flags(go_type::GOOBER, true, false),
            GO_DYNFLAG_LO_ACTIVATE,
            "a goober's activate bit does not read the loot state"
        );
    }

    /// A transport's create carries no dyn-flags field at all — the reference's gameobject branch
    /// is gated on `!IsTransport()`, so the field never enters the update mask for one.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` +
    /// classic/src/game/Entities/GameObject.cpp `GameObject::IsTransport`
    #[test]
    fn a_transport_create_carries_no_dyn_flags_field() {
        use shared::HighGuid;
        // A word no other field of this object can produce, so finding it in the body means the
        // dyn-flags field was written and nothing else.
        const MARKER: u32 = 0x7EDC_BA98;
        let object = |kind: u8| crate::entities::GameObject {
            guid: ObjectGuid::from_high_counter(HighGuid::GameObject, 1),
            entry: 176_080,
            position: Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            rotation: [0.0; 4],
            display_id: 1,
            go_type: kind,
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
        let carries_marker = |kind: u8| {
            let (opcode, body) =
                create_gameobject(&object(kind), MARKER, 0, true).expect("build the create");
            assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
            body.windows(4).any(|window| window == MARKER.to_le_bytes())
        };
        assert!(
            carries_marker(go_type::CHEST),
            "an ordinary gameobject create carries the observer's dyn-flags word"
        );
        assert!(
            !carries_marker(go_type::TRANSPORT),
            "a transport create must carry no GAMEOBJECT_DYN_FLAGS field at all"
        );
        assert!(
            !carries_marker(go_type::MO_TRANSPORT),
            "neither must a big moving transport's"
        );
    }

    /// A spell-summoned object's create carries the level its caster gave it in `GAMEOBJECT_LEVEL`
    /// (a level-60 hunter's trap is a level-60 object); a world spawn, levelled 0, leaves the field
    /// out of the create mask. The port never wrote the field for anything but a transport.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObject` (:4774 —
    /// `pGameObj->SetUInt32Value(GAMEOBJECT_LEVEL, m_caster->GetLevel())`)
    #[test]
    fn a_summoned_objects_create_carries_its_level() {
        use shared::HighGuid;
        let guid = ObjectGuid::from_high_counter(HighGuid::GameObject, 1);
        let object = |level: u32| crate::entities::GameObject {
            guid,
            entry: 2_561,
            position: Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            rotation: [0.0; 4],
            display_id: 1,
            go_type: go_type::TRAP,
            faction: 0,
            flags: 0,
            size: 1.0,
            data: [0; 24],
            state: 1,
            anim_progress: 100,
            level,
            hidden: false,
            active: false,
            respawn_secs: 0,
            script_spawn_secs: None,
        };
        let level_on_the_wire = |level: u32| {
            let (_, body) =
                create_gameobject(&object(level), 0, 0, true).expect("build the create");
            let wire::messages::ServerPacket::UpdateObject { objects } =
                wire::messages::parse_server(0x00A9, &body).expect("the create parses")
            else {
                panic!("an update object");
            };
            let Some(wire::messages::Object::Create { mask, .. }) = objects.first() else {
                panic!("a create block");
            };
            mask.gameobject_level()
        };
        assert_eq!(
            level_on_the_wire(60),
            60,
            "the caster's level rides the create"
        );
        assert_eq!(level_on_the_wire(0), 0, "a world spawn has none");
    }

    /// A `GAMEOBJECT_TYPE_TRANSPORT` (11: elevators, trams) create carries `UPDATEFLAG_TRANSPORT`:
    /// flag byte 0x52, the stationary pose, `ALL`'s constant, then the u32 clock stamp — 25 bytes.
    /// Every other gameobject keeps the 21-byte 0x50 block.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Create` (:72 `ALL |
    /// HAS_POSITION`, :223-227 `|= UPDATEFLAG_TRANSPORT` for type 11) +
    /// classic/src/game/Entities/Object.cpp `Object::BuildMovementUpdate` (:333-374)
    #[test]
    fn an_elevator_create_carries_the_transport_flag_and_clock_stamp() {
        use shared::HighGuid;
        const CLOCK: u32 = 0x1234_5678;
        let guid = ObjectGuid::from_high_counter(HighGuid::GameObject, 1);
        let object = |kind: u8| crate::entities::GameObject {
            guid,
            entry: 20_655,
            position: Position {
                map: 0,
                zone: 0,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                orientation: 0.5,
            },
            rotation: [0.0; 4],
            display_id: 1,
            go_type: kind,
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
        // [u32 count][u8 has_transport][u8 updatetype][packed guid][u8 TYPEID_GAMEOBJECT]
        let mut packed = Vec::new();
        wire::write_packed_guid(guid.raw(), &mut packed);
        let start = 4 + 1 + 1 + packed.len() + 1;
        let movement = |kind: u8| {
            let (_, body) =
                create_gameobject(&object(kind), 0, CLOCK, true).expect("build the create");
            body.get(start..).expect("a movement block").to_vec()
        };
        let pose = |flags: u8| {
            let mut want = vec![flags];
            for v in [1.0_f32, 2.0, 3.0, 0.5] {
                want.extend(v.to_le_bytes());
            }
            want.extend(1_u32.to_le_bytes());
            want
        };

        let mut elevator = pose(0x52);
        elevator.extend(CLOCK.to_le_bytes());
        assert_eq!(
            movement(go_type::TRANSPORT).get(..25),
            Some(elevator.as_slice()),
            "TRANSPORT|ALL|HAS_POSITION, the pose, ALL's constant, the clock stamp"
        );
        assert_eq!(
            movement(go_type::DOOR).get(..21),
            Some(pose(0x50).as_slice()),
            "a door keeps ALL|HAS_POSITION and no stamp"
        );
        let (_, body) = create_gameobject(&object(go_type::TRANSPORT), 0, CLOCK, true)
            .expect("build the create");
        let wire::messages::ServerPacket::UpdateObject { objects } =
            wire::messages::parse_server(0x00A9, &body).expect("the create parses")
        else {
            panic!("an update object");
        };
        let Some(wire::messages::Object::Create { movement, .. }) = objects.first() else {
            panic!("a create block");
        };
        assert_eq!(
            movement.transport_progress,
            Some(CLOCK),
            "the client reads the stamp"
        );
    }
}
