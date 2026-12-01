//! `SMSG_UPDATE_OBJECT` — the message that materialises and mutates every object in the client.
//!
//! One opcode, one framing (`update_object`), and the four kinds of block it frames: a create
//! (movement block + descriptor fields), a plain values update, and the movement blocks a create
//! chooses between — LIVING for units, ALL-only for items, `HAS_POSITION` for game
//! objects and corpses.
//!
//! The descriptor fields are `(field index, raw little-endian u32)` pairs, which is what the C++
//! `UpdateMask` is: integer fields pass the value, float fields pass the `f32` bit pattern. Naming
//! them is `world-core`'s job — a wire field is the integer the reference writes.
//!
//! These builders always belonged to `wire`; until now they lived in the crate root, outside the
//! `server/` tree, which is why 0x00A9 could not leave `legacy` however much of the body this port
//! owned.
//!
//! upstream: `classic/src/game/Entities/Object.cpp` (`Object::BuildCreateUpdateBlockForPlayer`,
//! `Object::BuildValuesUpdateBlockForPlayer`, `Object::BuildMovementUpdate`),
//! `classic/src/game/Entities/UpdateData.cpp` (`UpdateData::BuildPacket`),
//! `classic/src/game/Movement/packet_builder.cpp` (`PacketBuilder::WriteCreate`).

use std::collections::BTreeMap;

pub mod fields;

use crate::MovementInfo;

use crate::{
    ServerOpcode,
    opcodes::{SMSG_COMPRESSED_UPDATE_OBJECT, SMSG_UPDATE_OBJECT},
    write_packed_guid,
};

/// `MAX_NETCLIENT_PACKET_SIZE`: the 1.12 client's hard cap on one packet ("Client hardcap",
/// otherwise it crashes). upstream: classic/src/shared/Common.h (:109).
pub const MAX_NETCLIENT_PACKET_SIZE: usize = 32767 - 1;

/// Splits `blocks` into as many `SMSG_UPDATE_OBJECT` packets as the client cap needs, each block
/// whole: a block that would bring a packet to [`MAX_NETCLIENT_PACKET_SIZE`] (reckoning 128 bytes
/// of slack for the header) opens the next one.
///
/// upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::AddUpdateBlock` (:45-61) and
/// `UpdateData::SendData` (one `BuildPacket` per collected buffer)
#[must_use]
pub fn update_object_packets(
    has_transport: bool,
    blocks: &[Vec<u8>],
) -> Vec<(ServerOpcode, Vec<u8>)> {
    /// The header slack `AddUpdateBlock` reckons with (`128 + 9 * outOfRange`, and this port sends
    /// no out-of-range block).
    const SLACK: usize = 128;
    let mut packets: Vec<Vec<Vec<u8>>> = vec![Vec::new()];
    let mut size = 0;
    for block in blocks {
        // A lone block over the cap still travels alone: no empty packet is opened ahead of it.
        let current_empty = packets.last().is_none_or(Vec::is_empty);
        if !current_empty && SLACK + size + block.len() >= MAX_NETCLIENT_PACKET_SIZE {
            packets.push(Vec::new());
            size = 0;
        }
        size += block.len();
        if let Some(current) = packets.last_mut() {
            current.push(block.clone());
        }
    }
    packets
        .iter()
        .map(|blocks| update_object(has_transport, blocks))
        .collect()
}

/// The deflate level the reference compresses update packets at: `Compression = 1`
/// (`Z_BEST_SPEED`) in `mangosd.conf.dist`. upstream: classic/src/game/World/World.cpp
/// `CONFIG_UINT32_COMPRESSION`.
const UPDATE_COMPRESSION_LEVEL: u32 = 1;

/// The packet an `SMSG_UPDATE_OBJECT` body goes on the wire as: a body over 100 bytes is deflated
/// into `SMSG_COMPRESSED_UPDATE_OBJECT` (its inflated size as a `u32`, then the zlib stream).
/// `None` when the packet goes out as it is — any other opcode, or a small update.
///
/// upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::BuildPacket` (:140-159) over
/// `UpdateData::Compress`
#[must_use]
pub fn compressed_update_object(
    opcode: ServerOpcode,
    body: &[u8],
) -> Option<(ServerOpcode, Vec<u8>)> {
    use std::io::Write as _;
    if opcode != SMSG_UPDATE_OBJECT || body.len() <= 100 {
        return None;
    }
    let inflated = u32::try_from(body.len()).ok()?;
    let mut encoder = flate2::write::ZlibEncoder::new(
        inflated.to_le_bytes().to_vec(),
        flate2::Compression::new(UPDATE_COMPRESSION_LEVEL),
    );
    // A `Vec` sink cannot fail; a compressor error leaves the packet plain, as the reference's
    // `destsize == 0` path returns it unsent.
    encoder.write_all(body).ok()?;
    let compressed = encoder.finish().ok()?;
    Some((SMSG_COMPRESSED_UPDATE_OBJECT, compressed))
}

/// The framed `SMSG_UPDATE_OBJECT`: the opcode and the body [`update_object_body`] assembles.
///
/// The opcode rides with the layout so a caller cannot pair the two wrongly — the mistake that
/// kept this family invisible to the migration ledger.
#[must_use]
pub fn update_object(has_transport: bool, blocks: &[Vec<u8>]) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_UPDATE_OBJECT,
        update_object_body(has_transport, blocks),
    )
}

/// The whole one-object values-update body: block count, the has-transport byte, the
/// `UPDATETYPE_VALUES` block for `guid`, and its descriptor fields.
///
/// The partial-update counterpart of a create — the shape almost every field change on a live
/// object takes. `fields` carries `OBJECT_FIELD_TYPE` (index 2) like any other field; deciding
/// what an object's type mask is belongs to the caller, not to the wire.
///
/// upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::BuildPacket` +
/// classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdateBlockForPlayer`
#[must_use]
pub fn values_update(guid: u64, fields: &[(u16, u32)]) -> (ServerOpcode, Vec<u8>) {
    let block = if fields.is_empty() {
        Vec::new()
    } else {
        serialize_values_block(&fields.iter().copied().collect(), guid_mask_words(guid))
    };
    update_object(false, &[values_block(guid, &block)])
}

/// One values block of an `SMSG_UPDATE_OBJECT` body, as [`values_blocks_of`] reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValuesBlock {
    /// The object the block updates.
    pub guid: u64,
    /// The mask width the block was written with, in 32-bit words.
    pub mask_words: usize,
    /// The `(field index, raw value)` pairs, ascending.
    pub fields: Vec<(u16, u32)>,
}

/// Reads an `SMSG_UPDATE_OBJECT` body back into its values blocks — `None` when the body holds
/// anything but values blocks (a create, a movement block, an out-of-range list) or is malformed,
/// so a caller can rewrite a pure values update per observer and pass everything else untouched.
#[must_use]
pub fn values_blocks_of(body: &[u8]) -> Option<Vec<ValuesBlock>> {
    let mut at = 0usize;
    let mut take = |len: usize| -> Option<&[u8]> {
        let slice = body.get(at..at.checked_add(len)?)?;
        at += len;
        Some(slice)
    };
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?);
    let _has_transport = take(1)?;
    let mut blocks = Vec::new();
    for _ in 0..count {
        if *take(1)?.first()? != UPDATETYPE_VALUES {
            return None;
        }
        let guid_mask = *take(1)?.first()?;
        let mut guid_bytes = [0_u8; 8];
        for (position, byte) in guid_bytes.iter_mut().enumerate() {
            if guid_mask & (1 << position) != 0 {
                *byte = *take(1)?.first()?;
            }
        }
        let guid = u64::from_le_bytes(guid_bytes);
        let mask_words = usize::from(*take(1)?.first()?);
        let mut mask = Vec::with_capacity(mask_words);
        for _ in 0..mask_words {
            mask.push(u32::from_le_bytes(take(4)?.try_into().ok()?));
        }
        let mut fields = Vec::new();
        for (word_index, word) in (0_u16..).zip(&mask) {
            for bit in 0..32_u16 {
                if word & (1 << bit) != 0 {
                    let value = u32::from_le_bytes(take(4)?.try_into().ok()?);
                    fields.push((word_index * 32 + bit, value));
                }
            }
        }
        blocks.push(ValuesBlock {
            guid,
            mask_words,
            fields,
        });
    }
    (at == body.len()).then_some(blocks)
}

/// Writes [`ValuesBlock`]s back into an `SMSG_UPDATE_OBJECT` body, each at its own mask width.
/// The inverse of [`values_blocks_of`]; a block with no fields left is dropped, and `None` comes
/// back when none is left at all.
///
/// upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::BuildPacket` +
/// Object.cpp `Object::BuildValuesUpdateBlockForPlayer`
#[must_use]
pub fn values_blocks_body(blocks: &[ValuesBlock]) -> Option<Vec<u8>> {
    let framed: Vec<Vec<u8>> = blocks
        .iter()
        .filter(|block| !block.fields.is_empty())
        .map(|block| {
            values_block(
                block.guid,
                &serialize_values_block(&block.fields.iter().copied().collect(), block.mask_words),
            )
        })
        .collect();
    (!framed.is_empty()).then(|| update_object_body(false, &framed))
}

/// [`values_update`] for a bag, whose mask is `CONTAINER_END` wide: a bag shares `HIGHGUID_ITEM`
/// with plain items, so its guid alone names the narrower item mask.
///
/// upstream: classic/src/game/Entities/Bag.cpp `Bag::Bag` (`m_valuesCount = CONTAINER_END`) +
/// Object.cpp `Object::BuildValuesUpdateBlockForPlayer`
#[must_use]
pub fn container_values_update(guid: u64, fields: &[(u16, u32)]) -> (ServerOpcode, Vec<u8>) {
    let block = if fields.is_empty() {
        Vec::new()
    } else {
        serialize_values_block(
            &fields.iter().copied().collect(),
            mask_words(values_count::CONTAINER),
        )
    };
    update_object(false, &[values_block(guid, &block)])
}

/// Serializes `(field index, raw u32)` pairs into a values block: `[word_count: u8][word_count ×
/// u32 mask LE][one u32 per set bit, ascending index]`.
///
/// Duplicate indices keep the LAST value, which is what makes a caller's "defaults then overrides"
/// accumulation work. Returns an empty block for no fields — a values update with nothing in it is
/// a packet the reference never writes, so callers check before framing one.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdateBlockForPlayer`
/// (`updateMask.GetBlockCount()`, the mask words, then the set fields in index order).
#[must_use]
pub fn fields_block(fields: &[(u16, u32)]) -> Vec<u8> {
    if fields.is_empty() {
        return Vec::new();
    }
    serialize_values_block(&fields.iter().copied().collect(), 0)
}

/// `OBJECT_FIELD_TYPE`: the object-class mask every create carries. upstream: UpdateFields.h.
const OBJECT_FIELD_TYPE: u16 = 2;

/// An object class's `m_valuesCount` (its `*_END`). upstream: classic/src/game/Entities/
/// UpdateFields.h.
mod values_count {
    pub(super) const ITEM: usize = 0x30;
    pub(super) const CONTAINER: usize = 0x7A;
    pub(super) const UNIT: usize = 0xBC;
    pub(super) const PLAYER: usize = 0x502;
    pub(super) const GAMEOBJECT: usize = 0x1A;
    pub(super) const DYNAMICOBJECT: usize = 0x10;
    pub(super) const CORPSE: usize = 0x26;
}

/// The mask words `UpdateMask::SetCount(m_valuesCount)` gives an object: `(count + 31) / 32`.
const fn mask_words(values_count: usize) -> usize {
    values_count.div_ceil(32)
}

/// The full mask width of the object class an `OBJECT_FIELD_TYPE` word names (its most derived
/// `TYPEMASK_*` bit), or 0 for a word naming none.
///
/// upstream: classic/src/game/Entities/UpdateMask.h `UpdateMask::SetCount` (:57-66) over each
/// class's `m_valuesCount`
const fn type_mask_words(type_mask: u32) -> usize {
    const ITEM: u32 = 0x02;
    const CONTAINER: u32 = 0x04;
    const UNIT: u32 = 0x08;
    const PLAYER: u32 = 0x10;
    const GAMEOBJECT: u32 = 0x20;
    const DYNAMICOBJECT: u32 = 0x40;
    const CORPSE: u32 = 0x80;
    let count = if type_mask & PLAYER != 0 {
        values_count::PLAYER
    } else if type_mask & UNIT != 0 {
        values_count::UNIT
    } else if type_mask & CONTAINER != 0 {
        values_count::CONTAINER
    } else if type_mask & ITEM != 0 {
        values_count::ITEM
    } else if type_mask & GAMEOBJECT != 0 {
        values_count::GAMEOBJECT
    } else if type_mask & DYNAMICOBJECT != 0 {
        values_count::DYNAMICOBJECT
    } else if type_mask & CORPSE != 0 {
        values_count::CORPSE
    } else {
        0
    };
    mask_words(count)
}

/// The full mask width of the object class a guid's high part names. An item guid cannot tell an
/// item from a container (both are `HIGHGUID_ITEM`), so it answers the item width; a container's
/// own `OBJECT_FIELD_TYPE` or its slot fields widen it.
///
/// upstream: classic/src/game/Entities/ObjectGuid.h `HighGuid` (:61-70)
const fn guid_mask_words(guid: u64) -> usize {
    let count = match guid >> 48 {
        0x0000 if guid != 0 => values_count::PLAYER,
        0x4000 => values_count::ITEM,
        0xF110 | 0xF120 | 0x1FC0 => values_count::GAMEOBJECT,
        0xF130 | 0xF140 => values_count::UNIT,
        0xF100 => values_count::DYNAMICOBJECT,
        0xF101 => values_count::CORPSE,
        _ => 0,
    };
    mask_words(count)
}

/// `TYPEID_*` object type ids in create blocks. upstream: ObjectGuid.h `TypeID`.
pub mod object_type {
    /// `TYPEID_ITEM`.
    pub const ITEM: u8 = 1;
    /// `TYPEID_CONTAINER`.
    pub const CONTAINER: u8 = 2;
    /// `TYPEID_UNIT`.
    pub const UNIT: u8 = 3;
    /// `TYPEID_PLAYER`.
    pub const PLAYER: u8 = 4;
    /// `TYPEID_GAMEOBJECT`.
    pub const GAMEOBJECT: u8 = 5;
    /// `TYPEID_DYNAMICOBJECT`.
    pub const DYNAMICOBJECT: u8 = 6;
    /// `TYPEID_CORPSE`.
    pub const CORPSE: u8 = 7;
}
/// `BuildMovementUpdate` update flags. upstream: UpdateData.h `ObjectUpdateFlags`.
const UPDATEFLAG_SELF: u8 = 0x01;
const UPDATEFLAG_HAS_ATTACKING_TARGET: u8 = 0x04;
const UPDATEFLAG_ALL: u8 = 0x10;
const UPDATEFLAG_LIVING: u8 = 0x20;
const UPDATEFLAG_HAS_POSITION: u8 = 0x40;
/// `UPDATETYPE_CREATE_OBJECT` / `UPDATETYPE_CREATE_OBJECT2`. upstream: UpdateData.h.
#[derive(Debug, Clone, Copy)]
pub enum CreateKind {
    /// `UPDATETYPE_CREATE_OBJECT`: every create outside an object's `Map::Add` window.
    Object,
    /// `UPDATETYPE_CREATE_OBJECT2`: a unit, gameobject, dynamic object or corpse inside its
    /// `Map::Add` window (`m_itsNewObject`).
    Object2,
}
impl CreateKind {
    const fn wire(self) -> u8 {
        match self {
            Self::Object => 2,
            Self::Object2 => 3,
        }
    }
}
/// A unit's six creation speeds, in wire order.
/// upstream: `Object::BuildMovementUpdate` (`MOVE_WALK` … `MOVE_TURN_RATE`).
#[derive(Debug, Clone, Copy)]
pub struct CreateSpeeds {
    /// `MOVE_WALK`.
    pub walk: f32,
    /// `MOVE_RUN`.
    pub run: f32,
    /// `MOVE_RUN_BACK`.
    pub run_back: f32,
    /// `MOVE_SWIM`.
    pub swim: f32,
    /// `MOVE_SWIM_BACK`.
    pub swim_back: f32,
    /// `MOVE_TURN_RATE`.
    pub turn_rate: f32,
}
/// The `LIVING | ALL` movement block of a unit's create: update flags, the full
/// `MovementInfo` in reference layout (the `ONTRANSPORT` block as a RAW u64 guid — the typed
/// crate packs it, corrupting every byte after), the six speeds, then `ALL`'s constant.
///
/// `victim` is the unit's melee target while it is melee-attacking: it raises
/// `UPDATEFLAG_HAS_ATTACKING_TARGET` and its packed guid follows `ALL`'s constant.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildCreateUpdateBlockForPlayer`
/// (:183-187, the flag) + `Object::BuildMovementUpdate` (`UPDATEFLAG_LIVING` arm; :359-365, the
/// victim's packed guid).
#[must_use]
pub fn living_create_movement(
    self_target: bool,
    raw_flags: u32,
    info: &MovementInfo,
    speeds: &CreateSpeeds,
    spline: Option<&[u8]>,
    victim: Option<u64>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    // upstream: Unit.cpp:336 `m_updateFlag = (UPDATEFLAG_ALL | UPDATEFLAG_LIVING |
    // UPDATEFLAG_HAS_POSITION)` — the LIVING arm is tested first, so HAS_POSITION adds no body bytes.
    let mut update_flags = UPDATEFLAG_LIVING | UPDATEFLAG_ALL | UPDATEFLAG_HAS_POSITION;
    if self_target {
        update_flags |= UPDATEFLAG_SELF;
    }
    if victim.is_some() {
        update_flags |= UPDATEFLAG_HAS_ATTACKING_TARGET;
    }
    out.push(update_flags);
    MovementInfo {
        flags: raw_flags,
        ..*info
    }
    .write(&mut out);
    for speed in [
        speeds.walk,
        speeds.run,
        speeds.run_back,
        speeds.swim,
        speeds.swim_back,
        speeds.turn_rate,
    ] {
        out.extend_from_slice(&speed.to_le_bytes());
    }
    // The in-flight spline block rides here, between the speeds and `UPDATEFLAG_ALL`'s constant, when
    // the mover carries `MOVEFLAG_SPLINE_ENABLED` (which the caller must set in `raw_flags` alongside
    // passing the block). upstream: `Object::BuildMovementUpdate` — `WriteCreate` after the speeds.
    if let Some(block) = spline {
        out.extend_from_slice(block);
    }
    out.extend_from_slice(&1_u32.to_le_bytes()); // UPDATEFLAG_ALL's constant
    if let Some(victim) = victim {
        crate::write_packed_guid(victim, &mut out);
    }
    out
}
/// An item/container create's movement block: only the `ALL` flag and its constant.
#[must_use]
pub fn all_only_movement() -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(UPDATEFLAG_ALL);
    out.extend_from_slice(&1_u32.to_le_bytes());
    out
}
/// A game object's create movement block: the `ALL | HAS_POSITION` flags, the object's world
/// position and facing, then `ALL`'s constant. A game object is not a living unit, so it carries a
/// position-only block (no `MovementInfo`, no speeds).
///
/// upstream: `Object::BuildMovementUpdate` (the `UPDATEFLAG_HAS_POSITION` arm taken by GAMEOBJECT).
#[must_use]
pub fn has_position_movement(x: f32, y: f32, z: f32, orientation: f32) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + 16 + 4);
    out.push(UPDATEFLAG_ALL | UPDATEFLAG_HAS_POSITION);
    out.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(&y.to_le_bytes());
    out.extend_from_slice(&z.to_le_bytes());
    out.extend_from_slice(&orientation.to_le_bytes());
    out.extend_from_slice(&1_u32.to_le_bytes()); // UPDATEFLAG_ALL's constant
    out
}
/// A big transport's create movement block: `TRANSPORT | ALL | HAS_POSITION`, the stationary
/// position and facing, `ALL`'s constant, then the path-progress stamp the client animates from.
///
/// The progress word comes LAST, after `ALL`'s constant — `BuildMovementUpdate` writes the
/// `HAS_POSITION` floats first, then `HIGHGUID`, then `ALL`, then `HAS_ATTACKING_TARGET`, and only
/// then the `TRANSPORT` stamp. Putting it beside the position (where the flag is tested first)
/// shifts every later byte.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildMovementUpdate` (:332-374);
/// `UPDATEFLAG_TRANSPORT` = 0x02 (UpdateData.h:43)
#[must_use]
pub fn transport_movement(x: f32, y: f32, z: f32, orientation: f32, progress_ms: u32) -> Vec<u8> {
    const UPDATEFLAG_TRANSPORT: u8 = 0x02;
    let mut out = Vec::with_capacity(1 + 16 + 4 + 4);
    out.push(UPDATEFLAG_TRANSPORT | UPDATEFLAG_ALL | UPDATEFLAG_HAS_POSITION);
    for value in [x, y, z, orientation] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&1_u32.to_le_bytes()); // UPDATEFLAG_ALL's constant
    out.extend_from_slice(&progress_ms.to_le_bytes());
    out
}

/// One object's create block inside `SMSG_UPDATE_OBJECT`: update type, packed guid, object
/// type id, the movement block, then the values block.
///
/// upstream: `Object::BuildCreateUpdateBlockForPlayer`.
#[must_use]
pub fn create_object_block(
    kind: CreateKind,
    guid: u64,
    object_type: u8,
    movement: &[u8],
    values: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(11 + movement.len() + values.len());
    out.push(kind.wire());
    write_packed_guid(guid, &mut out);
    out.push(object_type);
    out.extend_from_slice(movement);
    out.extend_from_slice(values);
    out
}
/// `UPDATETYPE_VALUES`. upstream: classic/src/game/Entities/UpdateData.h:30.
const UPDATETYPE_VALUES: u8 = 0;
/// One object's **values** block inside `SMSG_UPDATE_OBJECT`: update type, packed guid, then the
/// values block — the partial-update counterpart of [`create_object_block`]. It exists so a batch
/// that already has to be hand-assembled (because one of its blocks carries raw field indices the
/// typed `UpdateMask` builders cannot name) can carry its plain values blocks too, instead of being
/// split across a raw send and a typed one.
///
/// upstream: classic/src/game/Entities/Object.cpp:236
/// `Object::BuildValuesUpdateBlockForPlayer` (`buf << uint8(UPDATETYPE_VALUES); buf << GetPackGUID();`)
#[must_use]
pub fn values_block(guid: u64, values: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + values.len());
    out.push(UPDATETYPE_VALUES);
    write_packed_guid(guid, &mut out);
    out.extend_from_slice(values);
    out
}
/// Frames object blocks into an `SMSG_UPDATE_OBJECT` body: block count, the has-transport
/// byte (set when the batch involves a transport — the client defers placement until its
/// transports exist), then the blocks.
///
/// upstream: `UpdateData::BuildPacket`.
#[must_use]
pub fn update_object_body(has_transport: bool, blocks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + blocks.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(
        &u32::try_from(blocks.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    out.push(u8::from(has_transport));
    for block in blocks {
        out.extend_from_slice(block);
    }
    out
}
/// `MoveSplineFlag::Runmode` — a run (non-walk) spline. upstream: `MoveSplineFlag.h`.
pub const SPLINEFLAG_RUNMODE: u32 = 0x0000_0100;
/// The spline's INTERNAL point array as the 1.12 client reconstructs it, mirroring
/// `SplineBase::InitCatmullRom` (used even for linear ground splines — "client's internal structure
/// limitation"). For `controls = [C0, C1, .., Cn-1]` (n ≥ 2) the array is `n + 2` points:
/// `[2·C0 − C1, C0, C1, .., Cn-1, Cn-1]` — a virtual pre-point (backward extrapolation
/// `C0.lerp(C1, -1)`), the controls, then the last control duplicated as the virtual post-point.
/// `WriteCreate` puts this WHOLE array on the wire and the client copies it back verbatim, so the
/// structure must match byte-for-byte or the client's spline evaluation underflows and crashes.
///
/// # Panics
/// Panics if `controls` has fewer than two points (a spline needs a start and a destination).
#[must_use]
pub fn catmull_rom_create_points(controls: &[(f32, f32, f32)]) -> Vec<(f32, f32, f32)> {
    let (&c0, rest) = controls
        .split_first()
        .expect("a create spline needs at least two controls");
    let &c1 = rest
        .first()
        .expect("a create spline needs at least two controls");
    let &last = controls.last().expect("non-empty: split_first succeeded");
    let pre = (2.0 * c0.0 - c1.0, 2.0 * c0.1 - c1.1, 2.0 * c0.2 - c1.2);
    let mut points = Vec::with_capacity(controls.len() + 2);
    points.push(pre);
    points.extend_from_slice(controls);
    points.push(last);
    points
}
/// The in-flight-spline block embedded in a LIVING create when `MOVEFLAG_SPLINE_ENABLED` is set — so
/// a newly-sighted observer resumes the unit mid-leg instead of seeing it frozen at the leg's start
/// until the next `SMSG_MONSTER_MOVE`. Appended right after the six speeds (see
/// [`living_create_movement`]).
///
/// Byte layout mirrors `Movement::PacketBuilder::WriteCreate` EXACTLY:
///   `splineFlags:u32`, `[facing]`, `timePassed:u32`, `duration:u32`, `id:u32`,
///   `count:u32`, `points[count]:Vector3`, `finalDestination:Vector3`.
/// `points` is [`catmull_rom_create_points`] of `controls`; `count == controls.len() + 2`. Only the
/// no-final-facing (tangent) case is emitted — bot walk legs face their travel direction, so no
/// `Final_Point`/`Final_Target`/`Final_Angle` bit is set and no facing payload follows the flags.
/// `duration_ms` is the WHOLE leg's travel time and `time_passed_ms` how far into it the unit is
/// (0 for a leg rebuilt from the remaining path). upstream: `packet_builder.cpp` `WriteCreate` +
/// `spline.cpp` `InitCatmullRom` + `MoveSpline` (`Duration`/`timePassed`/`GetId`/`FinalDestination`).
#[must_use]
pub fn spline_create_block(
    spline_flags: u32,
    time_passed_ms: u32,
    duration_ms: u32,
    spline_id: u32,
    controls: &[(f32, f32, f32)],
    final_dest: (f32, f32, f32),
) -> Vec<u8> {
    spline_create_block_with_points(
        spline_flags,
        time_passed_ms,
        duration_ms,
        spline_id,
        &catmull_rom_create_points(controls),
        final_dest,
    )
}
/// [`spline_create_block`] with the node array passed in rather than reconstructed from a control
/// list — the layout is identical, only the points differ.
///
/// It exists because this port emits two different node arrays. Player creates send
/// [`catmull_rom_create_points`], which is what `SplineBase::init_spline` selects: classic's
/// `spline.cpp:52-53` comments the linear initializer out with *"we should use catmullrom
/// initializer even for linear mode! (client's internal structure limitation)"*. Creature creates
/// send `InitLinear`'s three-node form instead — `[start, dest, dest + 0.02z]`, the trailing
/// duplicate broken by a small z offset — which came from field crash reports (a client dies on a
/// zero offset between consecutive nodes) and predates that read of the reference. Neither shape is
/// client-verified, and the creature spline is not currently sent at all (its caller passes no
/// leg), so the disagreement is recorded here rather than resolved by guess.
#[must_use]
pub fn spline_create_block_with_points(
    spline_flags: u32,
    time_passed_ms: u32,
    duration_ms: u32,
    spline_id: u32,
    points: &[(f32, f32, f32)],
    final_dest: (f32, f32, f32),
) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + points.len() * 12 + 12);
    out.extend_from_slice(&spline_flags.to_le_bytes());
    // No final-facing bit set → no facing payload follows (tangent walk).
    out.extend_from_slice(&time_passed_ms.to_le_bytes());
    out.extend_from_slice(&duration_ms.to_le_bytes());
    out.extend_from_slice(&spline_id.to_le_bytes());
    out.extend_from_slice(
        &u32::try_from(points.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for &(x, y, z) in points {
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
        out.extend_from_slice(&z.to_le_bytes());
    }
    for v in [final_dest.0, final_dest.1, final_dest.2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}
/// Adds (or overwrites) raw descriptor fields in a serialized values block — for `UNIT_FIELD` /
/// `PLAYER_FIELD` slots the typed `wow_world_messages` builder does not expose by name (the off-hand
/// attack-time slot, or the magic-school `MOD_DAMAGE_DONE_PCT` array). `extra` is `(field index, raw
/// little-endian u32)` pairs — integer fields pass the value, float fields pass the `f32` bit pattern.
///
/// The block layout is the one `UpdateMask` serializes: `[word_count: u8][word_count × u32 mask
/// LE][one u32 per set bit, ascending index]`. Re-serializes the merged field set.
#[must_use]
pub fn patch_values_block(block: &[u8], extra: &[(u16, u32)]) -> Vec<u8> {
    let word_count = usize::from(block.first().copied().unwrap_or(0));
    let mask_bytes = block.get(1..1 + word_count * 4).unwrap_or_default();
    let value_bytes = block.get(1 + word_count * 4..).unwrap_or_default();
    let mut values = value_bytes.as_chunks::<4>().0.iter();
    let mut fields: BTreeMap<u16, u32> = BTreeMap::new();
    for (word_idx, word) in mask_bytes.as_chunks::<4>().0.iter().enumerate() {
        let word = u32::from_le_bytes(*word);
        for bit in 0..32_u16 {
            if word & (1 << bit) != 0
                && let Some(value) = values.next()
            {
                let index = u16::try_from(word_idx * 32)
                    .unwrap_or(u16::MAX)
                    .saturating_add(bit);
                fields.insert(index, u32::from_le_bytes(*value));
            }
        }
    }
    for &(index, value) in extra {
        fields.insert(index, value);
    }
    serialize_values_block(&fields, word_count)
}
/// Serializes a `(field index → raw u32)` map back into the values-block layout `patch_values_block`
/// reads: the mask, then the values in ascending index order.
///
/// The mask spans the object's whole class, as `UpdateMask::SetCount(m_valuesCount)` sizes it for
/// every create and values update: the class comes from the block's own `OBJECT_FIELD_TYPE` word
/// when it carries one, else from `min_words` (the caller's guid), and never narrower than the
/// highest field set.
///
/// upstream: classic/src/game/Entities/UpdateMask.h `UpdateMask::SetCount` (:57-66);
/// classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` (:409-410,
/// `<< uint8(GetBlockCount())` then `GetLength()` mask bytes)
fn serialize_values_block(fields: &BTreeMap<u16, u32>, min_words: usize) -> Vec<u8> {
    let max_index = fields.keys().next_back().copied().unwrap_or(0);
    let class_words = fields
        .get(&OBJECT_FIELD_TYPE)
        .map_or(min_words, |&type_mask| {
            type_mask_words(type_mask).max(min_words)
        });
    let word_count = (usize::from(max_index) / 32 + 1).max(class_words);
    let mut mask = vec![0_u32; word_count];
    for &index in fields.keys() {
        if let Some(word) = mask.get_mut(usize::from(index) / 32) {
            *word |= 1 << (u32::from(index) % 32);
        }
    }
    let mut out = Vec::with_capacity(1 + word_count * 4 + fields.len() * 4);
    out.push(u8::try_from(word_count).unwrap_or(u8::MAX));
    for word in &mask {
        out.extend_from_slice(&word.to_le_bytes());
    }
    for value in fields.values() {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MOVEFLAG_ONTRANSPORT, Vector3d};

    /// The framing names its own opcode, so no caller can pair the body with the wrong number.
    #[test]
    fn values_blocks_round_trip_and_refuse_a_create() {
        let unit = 0xF130_0000_0700_04D2_u64;
        let (_, body) = values_update(unit, &[(22, 64), (150, 9)]);
        let blocks = values_blocks_of(&body).expect("a pure values body");
        assert_eq!(
            blocks,
            vec![ValuesBlock {
                guid: unit,
                mask_words: 6,
                fields: vec![(22, 64), (150, 9)],
            }]
        );
        assert_eq!(values_blocks_body(&blocks), Some(body));
        let (_, out_of_range) = update_object(false, &[vec![4, 0, 0, 0, 0]]);
        assert_eq!(values_blocks_of(&out_of_range), None, "not a values block");
        let emptied = ValuesBlock {
            guid: unit,
            mask_words: 6,
            fields: Vec::new(),
        };
        assert_eq!(values_blocks_body(&[emptied]), None, "nothing left to send");
    }

    #[test]
    fn the_framed_message_carries_smsg_update_object() {
        let (opcode, body) = update_object(false, &[vec![9, 9, 9]]);
        assert_eq!(opcode, SMSG_UPDATE_OBJECT);
        assert_eq!(opcode.get(), 0x00A9);
        assert_eq!(body, vec![1, 0, 0, 0, 0, 9, 9, 9]);
    }

    /// `[word_count u8][mask words][values ascending]` — written out by hand from
    /// `BuildValuesUpdateBlockForPlayer`, not round-tripped through `patch_values_block`.
    #[test]
    fn fields_block_writes_the_mask_then_the_values_in_index_order() {
        // Fields 2 and 22 share word 0; field 34 opens word 1. Deliberately out of order on the
        // way in — the reference walks the mask, so the wire order is the INDEX order.
        let block = fields_block(&[(34, 0xDEAD_BEEF), (2, 9), (22, 64)]);

        let mut want = Vec::new();
        // OBJECT_FIELD_TYPE = 9 names a unit, whose mask is UNIT_END (0xBC) wide: six words.
        want.push(6_u8);
        want.extend((1_u32 << 2 | 1_u32 << 22).to_le_bytes()); // word 0: fields 2 and 22
        want.extend((1_u32 << 2).to_le_bytes()); // word 1: field 34 (34 - 32)
        want.extend([0_u8; 16]); // words 2..=5: nothing set
        want.extend(9_u32.to_le_bytes());
        want.extend(64_u32.to_le_bytes());
        want.extend(0xDEAD_BEEF_u32.to_le_bytes());
        assert_eq!(block, want);
    }

    /// A repeated index is one field, carrying the LAST value — the "defaults, then overrides"
    /// accumulation every caller builds its field list with.
    #[test]
    fn a_repeated_field_index_keeps_the_last_value() {
        let block = fields_block(&[(22, 1), (22, 7)]);
        let mut want = vec![1_u8];
        want.extend((1_u32 << 22).to_le_bytes());
        want.extend(7_u32.to_le_bytes());
        assert_eq!(block, want);
    }

    /// A transport's movement block, written out from `BuildMovementUpdate`: the flag byte, the
    /// four stationary floats, `ALL`'s constant, and the progress stamp LAST.
    #[test]
    fn a_transport_movement_block_puts_the_progress_stamp_last() {
        let block = transport_movement(1.0, 2.0, 3.0, 0.5, 0xDEAD_BEEF);

        let mut want = vec![0x02 | 0x10 | 0x40];
        for value in [1.0_f32, 2.0, 3.0, 0.5] {
            want.extend(value.to_le_bytes());
        }
        want.extend(1_u32.to_le_bytes());
        want.extend(0xDEAD_BEEF_u32.to_le_bytes());
        assert_eq!(block, want);
        assert_eq!(block.len(), 25);
    }

    /// No fields is no block. The reference never writes an empty values update, so the emptiness
    /// has to be visible to the caller rather than framed into a one-word mask of zeroes.
    #[test]
    fn no_fields_is_an_empty_block() {
        assert!(fields_block(&[]).is_empty());
    }

    #[test]
    fn catmull_rom_create_points_wraps_controls_with_virtual_endpoints() {
        // Two controls: [2*C0 - C1, C0, C1, C1] (size 4).
        let pts = catmull_rom_create_points(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0)]);
        assert_eq!(
            pts,
            vec![
                (-10.0, 0.0, 0.0), // virtual pre-point = 2*C0 - C1
                (0.0, 0.0, 0.0),   // C0
                (10.0, 0.0, 0.0),  // C1
                (10.0, 0.0, 0.0),  // virtual post-point = last control
            ]
        );

        // Three controls preserve the interior corner: size 5, virtual endpoints wrap it.
        let pts3 = catmull_rom_create_points(&[(0.0, 0.0, 0.0), (5.0, 5.0, 0.0), (10.0, 0.0, 0.0)]);
        assert_eq!(
            pts3,
            vec![
                (-5.0, -5.0, 0.0), // 2*(0,0,0) - (5,5,0)
                (0.0, 0.0, 0.0),   // C0
                (5.0, 5.0, 0.0),   // interior corner survives
                (10.0, 0.0, 0.0),  // C2
                (10.0, 0.0, 0.0),  // last control duplicated
            ]
        );
    }

    #[test]
    fn spline_create_block_matches_write_create_layout() {
        // WriteCreate order: splineFlags, timePassed, duration, id, count, points[count], finalDest.
        // (No facing payload — tangent walk sets no Final_* bit.)
        let body = spline_create_block(
            SPLINEFLAG_RUNMODE,
            0,
            1000,
            42,
            &[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0)],
            (10.0, 0.0, 0.0),
        );

        // Build the expected bytes independently, field by field, in the reference order.
        let mut want = Vec::new();
        want.extend_from_slice(&0x0000_0100u32.to_le_bytes()); // splineFlags (Runmode)
        want.extend_from_slice(&0u32.to_le_bytes()); // timePassed
        want.extend_from_slice(&1000u32.to_le_bytes()); // duration
        want.extend_from_slice(&42u32.to_le_bytes()); // id
        want.extend_from_slice(&4u32.to_le_bytes()); // count = controls + 2
        for v in [
            -10.0f32, 0.0, 0.0, // virtual pre
            0.0, 0.0, 0.0, // C0
            10.0, 0.0, 0.0, // C1
            10.0, 0.0, 0.0, // virtual post
        ] {
            want.extend_from_slice(&v.to_le_bytes());
        }
        for v in [10.0f32, 0.0, 0.0] {
            want.extend_from_slice(&v.to_le_bytes()); // finalDestination
        }

        assert_eq!(body, want, "byte-for-byte match with WriteCreate");
        // 5 u32 header fields + 4 nodes*12 + finalDest 12 = 20 + 48 + 12.
        assert_eq!(body.len(), 80);
    }

    #[test]
    fn patch_values_block_round_trips_and_adds_fields() {
        // Arrange: a canonical block with two existing fields.
        let original =
            serialize_values_block(&BTreeMap::from([(5_u16, 0xAA_u32), (100_u16, 0xBB_u32)]), 0);

        // Act + Assert: patching nothing is the identity (the input was already canonical).
        assert_eq!(patch_values_block(&original, &[]), original);

        // Act: patch in a low integer slot and a high float slot.
        let patched = patch_values_block(&original, &[(127, 0xCC), (1216, 0x3F80_0000)]);

        // Assert: the merged set re-serializes to the expected canonical block.
        let expected = serialize_values_block(
            &BTreeMap::from([
                (5_u16, 0xAA_u32),
                (100, 0xBB),
                (127, 0xCC),
                (1216, 0x3F80_0000),
            ]),
            0,
        );
        assert_eq!(patched, expected);
    }

    /// A rider's create block, byte-for-byte: `CREATE_OBJECT`, packed player guid,
    /// `TYPEID_PLAYER`, the `LIVING|ALL|SELF` movement block whose `MovementInfo` carries the
    /// deck reference as a RAW u64 guid, six speeds, `ALL`'s constant, then the values block.
    /// upstream: `Object::BuildCreateUpdateBlockForPlayer` + `BuildMovementUpdate` +
    /// `MovementInfo::Write`.
    #[test]
    fn rider_create_block_matches_the_reference_layout() {
        // Arrange: a player aboard the Orgrimmar–Undercity zeppelin.
        let player: u64 = 0x0123;
        let zeppelin: u64 = 0x1FC0_0000_0002_8407;
        let info = MovementInfo {
            flags: MOVEFLAG_ONTRANSPORT,
            transport: Some(crate::TransportPose {
                guid: zeppelin,
                pos: Vector3d {
                    x: 1.0,
                    y: 1.5,
                    z: 2.0,
                },
                orientation: 0.5,
            }),
            position: Vector3d {
                x: 2050.0,
                y: 242.0,
                z: 99.0,
            },
            orientation: 0.25,
            ..MovementInfo::default()
        };
        let speeds = CreateSpeeds {
            walk: 2.5,
            run: 7.0,
            run_back: 4.5,
            swim: 4.722_222,
            swim_back: 2.5,
            // The 1.12 reference uses the literal `3.141594f`, one ULP off `PI` (e00f4940 vs
            // db0f4940); match it so the create block is byte-identical.
            turn_rate: 3.141_594,
        };
        let values = [0x01_u8, 0x07, 0, 0, 0, 0x23, 0x01, 0, 0]; // a stand-in values block

        // Act
        let movement =
            living_create_movement(true, MOVEFLAG_ONTRANSPORT, &info, &speeds, None, None);
        let block = create_object_block(
            CreateKind::Object,
            player,
            object_type::PLAYER,
            &movement,
            &values,
        );
        let body = update_object_body(true, &[block]);

        // Assert: the reference's byte stream, hand-written.
        let mut expected = Vec::new();
        expected.extend_from_slice(&1_u32.to_le_bytes()); // one block
        expected.push(1); // has_transport
        expected.push(2); // UPDATETYPE_CREATE_OBJECT: `Map::Add(Player*)` never promotes
        expected.extend_from_slice(&[0x03, 0x23, 0x01]); // packed 0x0123
        expected.push(4); // TYPEID_PLAYER
        expected.push(0x40 | 0x20 | 0x10 | 0x01); // HAS_POSITION | LIVING | ALL | SELF
        expected.extend_from_slice(&MOVEFLAG_ONTRANSPORT.to_le_bytes()); // move flags
        expected.extend_from_slice(&0_u32.to_le_bytes()); // client time
        for v in [2050.0_f32, 242.0, 99.0, 0.25] {
            expected.extend_from_slice(&v.to_le_bytes()); // world position + facing
        }
        expected.extend_from_slice(&zeppelin.to_le_bytes()); // RAW deck guid
        for v in [1.0_f32, 1.5, 2.0, 0.5] {
            expected.extend_from_slice(&v.to_le_bytes()); // deck offset + facing
        }
        expected.extend_from_slice(&0_f32.to_le_bytes()); // fall time
        for v in [2.5_f32, 7.0, 4.5, 4.722_222, 2.5, 3.141_594] {
            expected.extend_from_slice(&v.to_le_bytes()); // the six speeds
        }
        expected.extend_from_slice(&1_u32.to_le_bytes()); // UPDATEFLAG_ALL's constant
        expected.extend_from_slice(&values);
        assert_eq!(body, expected);
    }

    /// upd-05: a unit's create flag byte carries `UPDATEFLAG_HAS_POSITION`.
    ///
    /// Derivation (mangos-classic): Unit.cpp:336 `m_updateFlag = (UPDATEFLAG_ALL |
    /// UPDATEFLAG_LIVING | UPDATEFLAG_HAS_POSITION)` = 0x10 | 0x20 | 0x40 = 0x70 (UpdateData.h:46-48).
    /// Object.cpp `BuildCreateUpdateBlockForPlayer` copies it and ORs `UPDATEFLAG_SELF` (0x01) only
    /// for `target == this`; `BuildMovementUpdate` writes it as the block's first `uint8`. So a
    /// creature's movement block opens `70`, the owning player's self-create opens `71`.
    #[test]
    fn upd_05_unit_create_flag_byte_carries_has_position() {
        let speeds = CreateSpeeds {
            walk: 2.5,
            run: 7.0,
            run_back: 4.5,
            swim: 4.722_222,
            swim_back: 2.5,
            turn_rate: 3.141_594,
        };
        let info = MovementInfo::default();
        let creature = living_create_movement(false, 0, &info, &speeds, None, None);
        let own = living_create_movement(true, 0, &info, &speeds, None, None);
        assert_eq!(
            creature.first(),
            Some(&0x70),
            "creature: ALL|LIVING|HAS_POSITION"
        );
        assert_eq!(
            own.first(),
            Some(&0x71),
            "self: ALL|LIVING|HAS_POSITION|SELF"
        );
    }

    /// upd-04: a melee-attacking unit's create raises `UPDATEFLAG_HAS_ATTACKING_TARGET` (0x04) and
    /// writes its victim's packed guid right after `ALL`'s constant.
    /// upstream: classic/src/game/Entities/Object.cpp `BuildCreateUpdateBlockForPlayer` (:183-187)
    /// + `BuildMovementUpdate` (:356-365); UpdateData.h `UPDATEFLAG_HAS_ATTACKING_TARGET = 0x04`.
    #[test]
    fn upd_04_an_attacking_units_create_names_its_victim() {
        let speeds = CreateSpeeds {
            walk: 2.5,
            run: 7.0,
            run_back: 4.5,
            swim: 4.722_222,
            swim_back: 2.5,
            turn_rate: 3.141_594,
        };
        let info = MovementInfo::default();
        let idle = living_create_movement(false, 0, &info, &speeds, None, None);
        let fighting = living_create_movement(false, 0, &info, &speeds, None, Some(0x0123));
        assert_eq!(
            fighting.first(),
            Some(&0x74),
            "ALL|LIVING|HAS_POSITION|ATTACKING"
        );
        let mut expected = idle.clone();
        if let Some(flags) = expected.first_mut() {
            *flags = 0x74;
        }
        expected.extend_from_slice(&[0x03, 0x23, 0x01]); // packed 0x0123 after ALL's constant
        assert_eq!(fighting, expected);
    }

    /// upd-07: a values update's mask spans the object's whole class, as
    /// `UpdateMask::SetCount(m_valuesCount)` sizes it: a creature's health update writes six mask
    /// words (`UNIT_END` 0xBC), a player's 41 (`PLAYER_END` 0x502), a gameobject's one
    /// (`GAMEOBJECT_END` 0x1A), an item's two (`ITEM_END` 0x30), a corpse's two (`CORPSE_END`
    /// 0x26). upstream: classic/src/game/Entities/UpdateMask.h (:57-66);
    /// classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` (:409-410).
    #[test]
    fn upd_07_values_mask_spans_the_objects_full_width() {
        let creature: u64 = 0xF130_0000_0007_04D2;
        let (_, body) = values_update(creature, &[(22, 100)]);
        let mut want = vec![1, 0, 0, 0, 0, UPDATETYPE_VALUES];
        write_packed_guid(creature, &mut want);
        want.push(6);
        want.extend((1_u32 << 22).to_le_bytes());
        want.extend([0_u8; 20]);
        want.extend(100_u32.to_le_bytes());
        assert_eq!(body, want);

        let words = |guid: u64| {
            let (_, body) = values_update(guid, &[(4, 1)]);
            let mut head = vec![0_u8; 6];
            write_packed_guid(guid, &mut head);
            body.get(head.len()).copied()
        };
        assert_eq!(words(0x0000_0000_0000_0007), Some(41), "player");
        assert_eq!(words(0xF110_0000_0000_0007), Some(1), "gameobject");
        assert_eq!(words(0x4000_0000_0000_0007), Some(2), "item");
        assert_eq!(words(0xF101_0000_0000_0007), Some(2), "corpse");
        assert_eq!(words(0xF100_0000_0000_0007), Some(1), "dynamic object");
        // A container is told from an item by its own OBJECT_FIELD_TYPE (TYPEMASK_CONTAINER).
        assert_eq!(
            fields_block(&[(2, 0x07)]).first(),
            Some(&4),
            "container: CONTAINER_END 0x7A"
        );
    }

    /// upd-09: an update body over 100 bytes goes out as `SMSG_COMPRESSED_UPDATE_OBJECT` — its
    /// inflated size, then a zlib stream that inflates back to the plain body — and one of 100
    /// bytes or less as itself. upstream: classic/src/game/Entities/UpdateData.cpp
    /// `UpdateData::BuildPacket` (:140-159).
    #[test]
    fn upd_09_a_large_update_is_compressed() {
        use std::io::Read as _;
        let small = vec![0_u8; 100];
        assert!(compressed_update_object(SMSG_UPDATE_OBJECT, &small).is_none());
        let large: Vec<u8> = (0..205_u32).map(|i| (i % 7) as u8).collect();
        let (opcode, body) =
            compressed_update_object(SMSG_UPDATE_OBJECT, &large).expect("compressed");
        assert_eq!(opcode, SMSG_COMPRESSED_UPDATE_OBJECT);
        assert_eq!(body.get(..4), Some(&205_u32.to_le_bytes()[..]));
        let mut inflated = Vec::new();
        flate2::read::ZlibDecoder::new(body.get(4..).expect("the stream"))
            .read_to_end(&mut inflated)
            .expect("a zlib stream");
        assert_eq!(inflated, large);
        // Only update objects are compressed.
        assert!(compressed_update_object(crate::opcodes::SMSG_MONSTER_MOVE, &large).is_none());
    }

    /// upd-09: blocks that would take a packet to the client's 32766-byte cap open a new
    /// `SMSG_UPDATE_OBJECT`, each carrying its own block count and has-transport byte.
    /// upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::AddUpdateBlock` (:45-61).
    #[test]
    fn upd_09_an_update_past_the_client_cap_is_split() {
        let block = vec![7_u8; 10_000];
        let packets =
            update_object_packets(true, &[block.clone(), block.clone(), block.clone(), block]);
        let counts: Vec<(u32, u8, usize)> = packets
            .iter()
            .map(|(opcode, body)| {
                assert_eq!(*opcode, SMSG_UPDATE_OBJECT);
                let count = body
                    .get(..4)
                    .and_then(|head| <[u8; 4]>::try_from(head).ok())
                    .map(u32::from_le_bytes)
                    .expect("count");
                (
                    count,
                    body.get(4).copied().expect("has-transport"),
                    body.len(),
                )
            })
            .collect();
        // 128 + 3 x 10000 < 32766, but a fourth block would reach it.
        assert_eq!(counts, vec![(3, 1, 30_005), (1, 1, 10_005)]);
    }
}
