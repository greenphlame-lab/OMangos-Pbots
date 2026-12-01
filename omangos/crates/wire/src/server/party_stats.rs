//! The two party-frame packets: the mask-driven incremental update, and the unconditional full
//! snapshot a client gets when it asks about one member.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_PARTY_MEMBER_STATS` `0x7E` | packed guid + `u32` mask + one field per SET bit |
//! | `SMSG_PARTY_MEMBER_STATS_FULL` `0x2F2` | packed guid + `u32` mask + every field, unconditionally |
//!
//! ## Same fields, same order, opposite rules — and the client parses them differently
//!
//! `BuildPartyMemberStatsChangedPacket` writes only the fields the mask names, so its body length
//! varies with the mask. `HandleRequestPartyMemberStatsOpcode` writes ALL of them and puts
//! `GROUP_UPDATE_FULL` in the mask word. A client that asked for the full snapshot and received
//! the incremental opcode is parsing a different packet than the one it requested — this port sent
//! exactly that before the two were separated, which is why they are separate builders here rather
//! than one function with a flag.
//!
//! ## `GROUP_UPDATE_FULL` is not "every bit"
//!
//! It is `0x001F_FFFF` — the twenty-one flags `Group.h` names — and the full snapshot sends it
//! MINUS `GROUP_UPDATE_PET` (`0x001F_F800`) when the member has no charm. The reference then
//! writes the no-charm tail (`uint8(0)`, `uint32(0)`) in its `else` branch **anyway**, even though
//! it has already cleared those bits from the mask. Both halves of that are reproduced below: a
//! reader that trusted the mask over the bytes would desynchronise. A member WITH a charm (a
//! mind-controlled or possessed unit — `UNIT_FIELD_CHARM`, not an ordinary pet) gets the whole
//! pet block in its place.
//!
//! ## The field widths are the reference's truncations, not ours
//!
//! Health, power, level, zone and position all ride as `u16`. Position in particular is the
//! member's map x/y truncated to whole units — the party frame's minimap dot does not need more,
//! and `Player::GetPositionX()` is a `float` the reference narrows at the write.
//!
//! upstream: classic/src/game/Groups/GroupHandler.cpp
//! `WorldSession::BuildPartyMemberStatsChangedPacket` and
//! `WorldSession::HandleRequestPartyMemberStatsOpcode`; the flags are
//! classic/src/game/Groups/Group.h:68-92.

use crate::ServerOpcode;
use crate::opcodes::{SMSG_PARTY_MEMBER_STATS, SMSG_PARTY_MEMBER_STATS_FULL};
use crate::write_packed_guid;

/// `GROUP_UPDATE_FLAG_STATUS` — `uint8`. upstream: classic/src/game/Groups/Group.h:69.
pub const FLAG_STATUS: u32 = 0x0000_0001;
/// `GROUP_UPDATE_FLAG_CUR_HP` — `uint16`. upstream: Group.h:70.
pub const FLAG_CUR_HP: u32 = 0x0000_0002;
/// `GROUP_UPDATE_FLAG_MAX_HP` — `uint16`. upstream: Group.h:71.
pub const FLAG_MAX_HP: u32 = 0x0000_0004;
/// `GROUP_UPDATE_FLAG_POWER_TYPE` — `uint8`. upstream: Group.h:72.
pub const FLAG_POWER_TYPE: u32 = 0x0000_0008;
/// `GROUP_UPDATE_FLAG_CUR_POWER` — `uint16`. upstream: Group.h:73.
pub const FLAG_CUR_POWER: u32 = 0x0000_0010;
/// `GROUP_UPDATE_FLAG_MAX_POWER` — `uint16`. upstream: Group.h:74.
pub const FLAG_MAX_POWER: u32 = 0x0000_0020;
/// `GROUP_UPDATE_FLAG_LEVEL` — `uint16`. upstream: Group.h:75.
pub const FLAG_LEVEL: u32 = 0x0000_0040;
/// `GROUP_UPDATE_FLAG_ZONE` — `uint16`. upstream: Group.h:76.
pub const FLAG_ZONE: u32 = 0x0000_0080;
/// `GROUP_UPDATE_FLAG_POSITION` — `uint16` x2. upstream: Group.h:77.
pub const FLAG_POSITION: u32 = 0x0000_0100;
/// `GROUP_UPDATE_FLAG_AURAS` — `uint32` slot mask, then one `uint16` spell id per set bit of slots
/// `0..32`. upstream: Group.h:78.
pub const FLAG_AURAS: u32 = 0x0000_0200;
/// `GROUP_UPDATE_FLAG_AURAS_NEGATIVE` — `uint16` mask of slots `32..48` (bit `i` is slot `32 + i`),
/// then one `uint16` spell id per set bit. upstream: Group.h:79.
pub const FLAG_AURAS_NEGATIVE: u32 = 0x0000_0400;
/// `GROUP_UPDATE_FLAG_PET_GUID` — `uint64`, not packed. upstream: Group.h:80.
pub const FLAG_PET_GUID: u32 = 0x0000_0800;
/// `GROUP_UPDATE_FLAG_PET_NAME` — NUL-terminated string. upstream: Group.h:81.
pub const FLAG_PET_NAME: u32 = 0x0000_1000;
/// `GROUP_UPDATE_FLAG_PET_MODEL_ID` — `uint16`. upstream: Group.h:82.
pub const FLAG_PET_MODEL_ID: u32 = 0x0000_2000;
/// `GROUP_UPDATE_FLAG_PET_CUR_HP` — `uint16`. upstream: Group.h:83.
pub const FLAG_PET_CUR_HP: u32 = 0x0000_4000;
/// `GROUP_UPDATE_FLAG_PET_MAX_HP` — `uint16`. upstream: Group.h:84.
pub const FLAG_PET_MAX_HP: u32 = 0x0000_8000;
/// `GROUP_UPDATE_FLAG_PET_POWER_TYPE` — `uint8`. upstream: Group.h:85.
pub const FLAG_PET_POWER_TYPE: u32 = 0x0001_0000;
/// `GROUP_UPDATE_FLAG_PET_CUR_POWER` — `uint16`. upstream: Group.h:86.
pub const FLAG_PET_CUR_POWER: u32 = 0x0002_0000;
/// `GROUP_UPDATE_FLAG_PET_MAX_POWER` — `uint16`. upstream: Group.h:87.
pub const FLAG_PET_MAX_POWER: u32 = 0x0004_0000;
/// `GROUP_UPDATE_FLAG_PET_AURAS` — `uint32` mask, one `uint16` per set positive slot.
/// upstream: Group.h:88.
pub const FLAG_PET_AURAS: u32 = 0x0008_0000;
/// `GROUP_UPDATE_FLAG_PET_AURAS_NEGATIVE` — `uint16` mask of slots `32..48`, one `uint16` per set
/// bit. upstream: Group.h:89.
pub const FLAG_PET_AURAS_NEGATIVE: u32 = 0x0010_0000;
/// `GROUP_UPDATE_PET` — every pet flag. upstream: classic/src/game/Groups/Group.h:91.
pub const GROUP_UPDATE_PET: u32 = 0x001F_F800;
/// `GROUP_UPDATE_FULL` — every flag `Group.h` names. NOT `u32::MAX`.
/// upstream: classic/src/game/Groups/Group.h:92.
pub const GROUP_UPDATE_FULL: u32 = 0x001F_FFFF;

/// `MEMBER_STATUS_OFFLINE`. upstream: classic/src/game/Groups/Group.h:47.
pub const MEMBER_STATUS_OFFLINE: u8 = 0x00;

/// `MAX_AURAS` — the `UNIT_FIELD_AURA` slot count. upstream: SpellAuraDefines.h.
pub const MAX_AURAS: usize = 48;
/// `MAX_POSITIVE_AURAS` — slots `0..32` are the positive half. upstream: SpellAuraDefines.h.
pub const MAX_POSITIVE_AURAS: usize = 32;

/// A member's 48 `UNIT_FIELD_AURA` values: the spell id in each slot, `0` for an empty one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuraSlots(pub [u32; MAX_AURAS]);

impl Default for AuraSlots {
    fn default() -> Self {
        Self([0; MAX_AURAS])
    }
}

impl AuraSlots {
    /// The spell id in `slot` truncated to the wire's `uint16`, `0` past the last slot.
    fn wire_id(&self, slot: usize) -> u16 {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "upstream writes `uint16(GetUInt32Value(UNIT_FIELD_AURA + i))`, a truncation"
        )]
        self.0.get(slot).map_or(0, |&spell| spell as u16)
    }

    /// The bit mask of occupied slots (bit `i` = slot `i`).
    #[must_use]
    pub fn occupied(&self) -> u64 {
        self.0
            .iter()
            .enumerate()
            .filter(|&(_, &spell)| spell != 0)
            .fold(0, |mask, (slot, _)| mask | (1 << slot))
    }

    /// The bit mask of slots whose spell differs from `other`'s (bit `i` = slot `i`) — upstream's
    /// aura update mask, which `Unit::UpdateAuraForGroup` sets for every slot that changes.
    #[must_use]
    pub fn changed_from(&self, other: &Self) -> u64 {
        self.0
            .iter()
            .zip(other.0.iter())
            .enumerate()
            .filter(|&(_, (a, b))| a != b)
            .fold(0, |mask, (slot, _)| mask | (1 << slot))
    }

    /// The positive block: `uint32` mask of slots `0..32`, then one `uint16` per set bit.
    fn write_positive(&self, mask: u64, body: &mut Vec<u8>) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "upstream writes `uint32(auramask)`: only the positive half's bits"
        )]
        body.extend_from_slice(&(mask as u32).to_le_bytes());
        for slot in (0..MAX_POSITIVE_AURAS).filter(|&slot| mask & (1 << slot) != 0) {
            body.extend_from_slice(&self.wire_id(slot).to_le_bytes());
        }
    }

    /// The negative block: `uint16` mask of slots `32..48` (shifted down by 32), then one `uint16`
    /// per set bit.
    fn write_negative(&self, mask: u64, body: &mut Vec<u8>) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "upstream writes `uint16(auramask >> 32)`: the sixteen negative slots"
        )]
        body.extend_from_slice(&((mask >> MAX_POSITIVE_AURAS) as u16).to_le_bytes());
        for slot in (MAX_POSITIVE_AURAS..MAX_AURAS).filter(|&slot| mask & (1 << slot) != 0) {
            body.extend_from_slice(&self.wire_id(slot).to_le_bytes());
        }
    }
}

/// One member's party-frame vitals, in the widths the wire carries them.
///
/// Scalars only — no gameplay types — so this stays below `world-core` in the dependency graph.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartyMemberSnapshot {
    /// The member's guid; written PACKED.
    pub guid: u64,
    /// `GetGroupMemberStatus` — the online/dead/ghost/AFK byte.
    pub status: u8,
    /// Current health, truncated to `u16` as the reference truncates it.
    pub health: u16,
    /// Maximum health.
    pub max_health: u16,
    /// `Powers` — the power-type byte.
    pub power_type: u8,
    /// Current power.
    pub power: u16,
    /// Maximum power.
    pub max_power: u16,
    /// Level.
    pub level: u16,
    /// Zone id, `0` when the member is neither in world nor being teleported.
    pub zone: u16,
    /// Position x, truncated to `u16` as the reference truncates it.
    pub x: u16,
    /// Position y.
    pub y: u16,
    /// The member's `UNIT_FIELD_AURA` slots.
    pub auras: AuraSlots,
}

/// A member's charm — the unit in its `UNIT_FIELD_CHARM` — as the full snapshot's pet block
/// carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyCharmSnapshot {
    /// The charmed unit's guid; written as a full `uint64`, not packed.
    pub guid: u64,
    /// Its name, a NUL-terminated string on the wire.
    pub name: String,
    /// `GetDisplayId`, truncated to `u16`.
    pub display_id: u16,
    /// Current health.
    pub health: u16,
    /// Maximum health.
    pub max_health: u16,
    /// `Powers` — its power-type byte.
    pub power_type: u8,
    /// Current power of that type.
    pub power: u16,
    /// Maximum power of that type.
    pub max_power: u16,
    /// Its `UNIT_FIELD_AURA` slots.
    pub auras: AuraSlots,
}

/// `SMSG_PARTY_MEMBER_STATS` — the incremental update: only the fields `mask` names.
///
/// The body length varies with the mask, so a caller that names a bit it did not fill sends a
/// shorter packet than the client will read. The two aura blocks carry the slots named by
/// `aura_update_mask` (bit `i` = slot `i`) — the slots that CHANGED, each with its current spell
/// id, `0` for a slot that emptied — not every occupied slot. The pet fields describe `charm`
/// (the unit in the member's `UNIT_FIELD_CHARM`), its aura blocks the slots named by
/// `charm_aura_update_mask`; a pet bit named with no charm writes that field's zero.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp
/// `WorldSession::BuildPartyMemberStatsChangedPacket`.
#[must_use]
pub fn party_member_stats(
    member: &PartyMemberSnapshot,
    mask: u32,
    aura_update_mask: u64,
    charm: Option<&PartyCharmSnapshot>,
    charm_aura_update_mask: u64,
) -> (ServerOpcode, Vec<u8>) {
    // A power-type change re-sends the current and maximum power with it, for the member and for
    // the pet alike. upstream: the two `mask |=` lines that open the builder.
    let mut mask = mask;
    if mask & FLAG_POWER_TYPE != 0 {
        mask |= FLAG_CUR_POWER | FLAG_MAX_POWER;
    }
    if mask & FLAG_PET_POWER_TYPE != 0 {
        mask |= FLAG_PET_CUR_POWER | FLAG_PET_MAX_POWER;
    }
    let mut body = Vec::with_capacity(24);
    write_packed_guid(member.guid, &mut body);
    body.extend_from_slice(&mask.to_le_bytes());
    if mask & FLAG_STATUS != 0 {
        body.push(member.status);
    }
    if mask & FLAG_CUR_HP != 0 {
        body.extend_from_slice(&member.health.to_le_bytes());
    }
    if mask & FLAG_MAX_HP != 0 {
        body.extend_from_slice(&member.max_health.to_le_bytes());
    }
    if mask & FLAG_POWER_TYPE != 0 {
        body.push(member.power_type);
    }
    if mask & FLAG_CUR_POWER != 0 {
        body.extend_from_slice(&member.power.to_le_bytes());
    }
    if mask & FLAG_MAX_POWER != 0 {
        body.extend_from_slice(&member.max_power.to_le_bytes());
    }
    if mask & FLAG_LEVEL != 0 {
        body.extend_from_slice(&member.level.to_le_bytes());
    }
    if mask & FLAG_ZONE != 0 {
        body.extend_from_slice(&member.zone.to_le_bytes());
    }
    if mask & FLAG_POSITION != 0 {
        body.extend_from_slice(&member.x.to_le_bytes());
        body.extend_from_slice(&member.y.to_le_bytes());
    }
    if mask & FLAG_AURAS != 0 {
        member.auras.write_positive(aura_update_mask, &mut body);
    }
    if mask & FLAG_AURAS_NEGATIVE != 0 {
        member.auras.write_negative(aura_update_mask, &mut body);
    }
    if mask & FLAG_PET_GUID != 0 {
        body.extend_from_slice(&charm.map_or(0, |c| c.guid).to_le_bytes());
    }
    if mask & FLAG_PET_NAME != 0 {
        if let Some(charm) = charm {
            body.extend_from_slice(charm.name.as_bytes());
        }
        body.push(0);
    }
    if mask & FLAG_PET_MODEL_ID != 0 {
        body.extend_from_slice(&charm.map_or(0, |c| c.display_id).to_le_bytes());
    }
    if mask & FLAG_PET_CUR_HP != 0 {
        body.extend_from_slice(&charm.map_or(0, |c| c.health).to_le_bytes());
    }
    if mask & FLAG_PET_MAX_HP != 0 {
        body.extend_from_slice(&charm.map_or(0, |c| c.max_health).to_le_bytes());
    }
    if mask & FLAG_PET_POWER_TYPE != 0 {
        body.push(charm.map_or(0, |c| c.power_type));
    }
    if mask & FLAG_PET_CUR_POWER != 0 {
        body.extend_from_slice(&charm.map_or(0, |c| c.power).to_le_bytes());
    }
    if mask & FLAG_PET_MAX_POWER != 0 {
        body.extend_from_slice(&charm.map_or(0, |c| c.max_power).to_le_bytes());
    }
    // "In all checked pre-2.x data of packets included only positive auras" — the positive block
    // walks slots `0..32` under the full `uint32` mask, as the member's does.
    if mask & FLAG_PET_AURAS != 0 {
        match charm {
            Some(charm) => charm
                .auras
                .write_positive(charm_aura_update_mask, &mut body),
            None => body.extend_from_slice(&0_u32.to_le_bytes()),
        }
    }
    if mask & FLAG_PET_AURAS_NEGATIVE != 0 {
        match charm {
            Some(charm) => charm
                .auras
                .write_negative(charm_aura_update_mask, &mut body),
            None => body.extend_from_slice(&0_u16.to_le_bytes()),
        }
    }
    (SMSG_PARTY_MEMBER_STATS, body)
}

/// `SMSG_PARTY_MEMBER_STATS_FULL` — every field written unconditionally.
///
/// The mask word is `GROUP_UPDATE_FULL`, minus `GROUP_UPDATE_PET` when the member has no charm —
/// and the no-charm tail (`uint8(0)`, `uint32(0)`) is written under that cleared mask, which is
/// the reference's own inconsistency. A member with a `charm` gets the pet block instead: guid,
/// name, display, health, power, then the charm's two aura blocks.
///
/// The aura blocks carry every OCCUPIED slot (a mask built from the slots, then the ids), unlike
/// the incremental packet's changed-slot mask. The charm's positive block covers slots `0..32`
/// only, as the member's does: the reference walks all 48 slots into its `uint32` pet mask (U59),
/// which repeats every negative aura and shifts a `uint32` past its width.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp
/// `WorldSession::HandleRequestPartyMemberStatsOpcode` — the online arm.
#[must_use]
pub fn party_member_stats_full(
    member: &PartyMemberSnapshot,
    charm: Option<&PartyCharmSnapshot>,
) -> (ServerOpcode, Vec<u8>) {
    let mask = if charm.is_some() {
        GROUP_UPDATE_FULL
    } else {
        GROUP_UPDATE_FULL & !GROUP_UPDATE_PET
    };
    let mut body = Vec::with_capacity(48);
    write_packed_guid(member.guid, &mut body);
    body.extend_from_slice(&mask.to_le_bytes());
    body.push(member.status);
    body.extend_from_slice(&member.health.to_le_bytes());
    body.extend_from_slice(&member.max_health.to_le_bytes());
    body.push(member.power_type);
    body.extend_from_slice(&member.power.to_le_bytes());
    body.extend_from_slice(&member.max_power.to_le_bytes());
    body.extend_from_slice(&member.level.to_le_bytes());
    body.extend_from_slice(&member.zone.to_le_bytes());
    body.extend_from_slice(&member.x.to_le_bytes());
    body.extend_from_slice(&member.y.to_le_bytes());
    // Positive aura mask (u32) then negative aura mask (u16), each followed by one u16 per
    // occupied slot — the reference back-patches each mask after writing the ids.
    let occupied = member.auras.occupied();
    member.auras.write_positive(occupied, &mut body);
    member.auras.write_negative(occupied, &mut body);
    if let Some(charm) = charm {
        body.extend_from_slice(&charm.guid.to_le_bytes());
        body.extend_from_slice(charm.name.as_bytes());
        body.push(0);
        body.extend_from_slice(&charm.display_id.to_le_bytes());
        body.extend_from_slice(&charm.health.to_le_bytes());
        body.extend_from_slice(&charm.max_health.to_le_bytes());
        body.push(charm.power_type);
        body.extend_from_slice(&charm.power.to_le_bytes());
        body.extend_from_slice(&charm.max_power.to_le_bytes());
        let occupied = charm.auras.occupied();
        charm.auras.write_positive(occupied, &mut body);
        charm.auras.write_negative(occupied, &mut body);
    } else {
        // The `else` (no charm) tail, written under the cleared pet bits.
        body.push(0);
        body.extend_from_slice(&0_u32.to_le_bytes());
    }
    (SMSG_PARTY_MEMBER_STATS_FULL, body)
}

/// `SMSG_PARTY_MEMBER_STATS_FULL` for a member who is not online: packed guid, the `STATUS` flag
/// alone, and one offline byte.
///
/// This is an ANSWER, not a silence — the request is answered either way.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp
/// `WorldSession::HandleRequestPartyMemberStatsOpcode` — the `if (!player)` arm.
#[must_use]
pub fn party_member_stats_full_offline(member: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(3 + 4 + 1);
    write_packed_guid(member, &mut body);
    body.extend_from_slice(&FLAG_STATUS.to_le_bytes());
    body.push(MEMBER_STATUS_OFFLINE);
    (SMSG_PARTY_MEMBER_STATS_FULL, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> PartyMemberSnapshot {
        PartyMemberSnapshot {
            guid: 0x0000_0000_0032_5F71,
            status: 0x01,
            health: 1200,
            max_health: 1500,
            power_type: 0,
            power: 800,
            max_power: 900,
            level: 60,
            zone: 1519,
            x: 1630,
            y: 240,
            auras: AuraSlots::default(),
        }
    }

    /// The incremental body carries ONLY the named fields, in the reference's field order.
    ///
    /// The length is the whole contract: a bit named but not filled, or filled but not named,
    /// shifts everything after it. Expected bytes written from
    /// `BuildPartyMemberStatsChangedPacket`, not from this builder.
    #[test]
    fn the_incremental_body_carries_only_the_named_fields() {
        let member = snapshot();
        let mask = FLAG_STATUS | FLAG_CUR_HP | FLAG_POSITION;
        let (opcode, body) = party_member_stats(&member, mask, 0, None, 0);

        assert_eq!(u16::from(opcode), 0x007E);
        let mut want = vec![0b0000_0111, 0x71, 0x5F, 0x32]; // packed guid
        want.extend_from_slice(&mask.to_le_bytes());
        want.push(0x01); // STATUS
        want.extend_from_slice(&1200_u16.to_le_bytes()); // CUR_HP
        want.extend_from_slice(&1630_u16.to_le_bytes()); // POSITION x
        want.extend_from_slice(&240_u16.to_le_bytes()); // POSITION y
        assert_eq!(body, want);

        // A mask of nothing is the guid and the zero word — a real, legal packet.
        let (_, empty) = party_member_stats(&member, 0, 0, None, 0);
        assert_eq!(empty.len(), 4 + 4);
    }

    /// `PartyMemberSnapshot { guid: 5, .. }`.
    #[cfg(test)]
    fn read_mask(body: &[u8]) -> u32 {
        let bytes: [u8; 4] = body
            .get(2..6)
            .and_then(|s| s.try_into().ok())
            .expect("a full-snapshot body always carries its mask");
        u32::from_le_bytes(bytes)
    }

    /// `CMSG_REQUEST_PARTY_MEMBER_STATS` is answered with `SMSG_PARTY_MEMBER_STATS_FULL` (0x2F2),
    /// **not** the incremental `SMSG_PARTY_MEMBER_STATS` (0x07E) the port used to send. The two
    /// carry different bodies — 0x07E is mask-driven, 0x2F2 writes every field unconditionally —
    /// so the client was parsing a packet other than the one it asked for.
    ///
    /// The offline arm matters as much as the online one: the port sent nothing at all for an
    /// offline member, where upstream answers with guid + STATUS flag + one zero byte.
    ///
    /// Mutation-checked: gate any field on the mask, drop the no-charm tail, drop either aura mask,
    /// or fail to clear `GROUP_UPDATE_PET` — each fails this test and only this test.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp
    /// `WorldSession::HandleRequestPartyMemberStatsOpcode`
    #[test]
    fn a_party_member_stats_request_is_answered_with_the_full_snapshot() {
        // Numbers by number from Opcodes.h, cross-witnessed in Opcodes.cpp.
        assert_eq!(u16::from(SMSG_PARTY_MEMBER_STATS_FULL), 0x02F2);
        assert_eq!(GROUP_UPDATE_FULL, 0x001F_FFFF);
        assert_eq!(GROUP_UPDATE_PET, 0x001F_F800);

        // Offline: packed guid (guid 5 -> mask 0x01, one byte), STATUS, offline byte.
        assert_eq!(
            party_member_stats_full_offline(5).1,
            vec![0x01, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00]
        );

        let snap = PartyMemberSnapshot {
            guid: 5,
            status: 0x01,
            health: 0x0102,
            max_health: 0x0304,
            power_type: 0x00,
            power: 0x0506,
            max_power: 0x0708,
            level: 60,
            zone: 0x0C1C,
            x: 0x1122,
            y: 0x3344,
            auras: AuraSlots::default(),
        };
        let body = party_member_stats_full(&snap, None).1;

        // The mask must have every PET bit cleared and every other FULL bit set.
        let mask = read_mask(&body);
        assert_eq!(mask, GROUP_UPDATE_FULL & !GROUP_UPDATE_PET);
        assert_eq!(mask & GROUP_UPDATE_PET, 0, "no charm clears every pet flag");

        // Fixed length: 2 packed-guid bytes + 4 mask + 1 status + 2+2 hp + 1 power type
        // + 2+2 power + 2 level + 2 zone + 2+2 position + 4 auramask + 2 negmask
        // + 1 pet-name tail + 4 pet-aura tail.
        assert_eq!(
            body.len(),
            2 + 4 + 1 + 4 + 1 + 4 + 2 + 2 + 4 + 4 + 2 + 1 + 4
        );

        // Every scalar lands unconditionally, in upstream's order.
        assert_eq!(
            body.get(6..).expect("the body is longer than its header"),
            &[
                0x01, // status
                0x02, 0x01, // health
                0x04, 0x03, // max health
                0x00, // power type
                0x06, 0x05, // power
                0x08, 0x07, // max power
                0x3C, 0x00, // level 60
                0x1C, 0x0C, // zone
                0x22, 0x11, // x
                0x44, 0x33, // y
                0x00, 0x00, 0x00, 0x00, // positive aura mask
                0x00, 0x00, // negative aura mask
                0x00, // no-charm pet name
                0x00, 0x00, 0x00, 0x00, // no-charm pet auras
            ][..]
        );

        // With a charm the pet bits stay set.
        let with_pet = party_member_stats_full(&snap, Some(&PartyCharmSnapshot::default())).1;
        let pet_mask = read_mask(&with_pet);
        assert_eq!(pet_mask, GROUP_UPDATE_FULL);
    }

    /// A member holding a charm (a Mind-Controlled mob) gets the pet block in place of the no-charm
    /// tail: the charm's full `uint64` guid, its name, display id, health, power type and power,
    /// then its positive aura block (slots `0..32`) and negative aura block (slots `32..48`).
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp
    /// `WorldSession::HandleRequestPartyMemberStatsOpcode` (:847-885); the positive pet block is
    /// bounded at `MAX_POSITIVE_AURAS` here (U59)
    #[test]
    fn the_full_snapshot_carries_a_charm_as_the_pet_block() {
        let mut member = snapshot();
        member.guid = 5;
        let mut charm = PartyCharmSnapshot {
            guid: 0xF130_0000_0000_0102,
            name: "Ogre".to_owned(),
            display_id: 0x0A0B,
            health: 0x0C0D,
            max_health: 0x0E0F,
            power_type: 1,
            power: 0x1011,
            max_power: 0x1213,
            auras: AuraSlots::default(),
        };
        charm.auras.0[1] = 0x0605;
        charm.auras.0[40] = 0x0807;

        let body = party_member_stats_full(&member, Some(&charm)).1;

        assert_eq!(read_mask(&body), GROUP_UPDATE_FULL);
        let mut tail = Vec::new();
        tail.extend_from_slice(&0xF130_0000_0000_0102_u64.to_le_bytes());
        tail.extend_from_slice(b"Ogre\0");
        tail.extend_from_slice(&[
            0x0B, 0x0A, 0x0D, 0x0C, 0x0F, 0x0E, 0x01, 0x11, 0x10, 0x13, 0x12,
        ]);
        tail.extend_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x05, 0x06]); // slot 1
        tail.extend_from_slice(&[0x00, 0x01, 0x07, 0x08]); // slot 40 = bit 8 of the negative mask
        // 24 header bytes, then the member's two empty aura masks.
        assert_eq!(body.get(24 + 6..), Some(&tail[..]));
    }

    /// The full snapshot carries the member's auras: a `uint32` mask of the occupied positive
    /// slots with one `uint16` id per set bit, then a `uint16` mask of the occupied negative slots
    /// (bit `i` = slot `32 + i`) with one `uint16` id per set bit.
    ///
    /// Member guid 5 with Power Word: Fortitude (1243 = 0x04DB) in slot 0 and a debuff 0x1234 in
    /// slot 33: after zone/x/y, `01 00 00 00 DB 04 | 02 00 34 12`, then the no-charm tail.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp
    /// `WorldSession::HandleRequestPartyMemberStatsOpcode` (:821-845)
    #[test]
    fn the_full_snapshot_carries_the_members_auras() {
        let mut member = snapshot();
        member.guid = 5;
        member.auras.0[0] = 1243;
        member.auras.0[33] = 0x1234;

        let body = party_member_stats_full(&member, None).1;

        // 2 packed guid + 4 mask + 1 + 2 + 2 + 1 + 2 + 2 + 2 + 2 + 2 + 2 = 24 bytes of header.
        assert_eq!(
            body.get(24..),
            Some(
                &[
                    0x01, 0x00, 0x00, 0x00, 0xDB, 0x04, // positive mask, Fortitude
                    0x02, 0x00, 0x34, 0x12, // negative mask (slot 33), the debuff
                    0x00, 0x00, 0x00, 0x00, 0x00, // no-charm tail
                ][..]
            )
        );
    }

    /// The incremental packet's aura blocks name the CHANGED slots, each with its current id —
    /// `0` for a slot that emptied — and upstream always sets both aura flags together.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp
    /// `WorldSession::BuildPartyMemberStatsChangedPacket` (:624-646) + Unit.cpp
    /// `Unit::UpdateAuraForGroup`
    #[test]
    fn the_incremental_aura_blocks_carry_the_changed_slots() {
        let mut before = snapshot();
        before.guid = 5;
        before.auras.0[1] = 1243;
        let mut after = before;
        after.auras.0[1] = 0; // Fortitude fell off slot 1
        after.auras.0[2] = 1459; // Arcane Intellect (0x05B3) landed in slot 2
        after.auras.0[40] = 0x0102; // a debuff in slot 40 (negative bit 8)
        let changed = after.auras.changed_from(&before.auras);
        assert_eq!(changed, (1 << 1) | (1 << 2) | (1 << 40));

        let (_, body) =
            party_member_stats(&after, FLAG_AURAS | FLAG_AURAS_NEGATIVE, changed, None, 0);

        let mut want = vec![0x01, 0x05];
        want.extend_from_slice(&(FLAG_AURAS | FLAG_AURAS_NEGATIVE).to_le_bytes());
        want.extend_from_slice(&[0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0xB3, 0x05]);
        want.extend_from_slice(&[0x00, 0x01, 0x02, 0x01]);
        assert_eq!(body, want);
    }

    /// `GROUP_UPDATE_FULL` is the twenty-one named flags, not every bit.
    ///
    /// upstream: classic/src/game/Groups/Group.h:91-92.
    #[test]
    fn the_full_and_pet_masks_match_the_reference_constants() {
        assert_eq!(GROUP_UPDATE_FULL, 0x001F_FFFF);
        assert_eq!(GROUP_UPDATE_PET, 0x001F_F800);
        assert_ne!(GROUP_UPDATE_FULL, u32::MAX, "not every bit");
        assert_eq!(
            GROUP_UPDATE_FULL & !GROUP_UPDATE_PET,
            0x0000_07FF,
            "the eleven non-pet flags",
        );
    }

    /// An offline member is ANSWERED — three fields, not silence.
    ///
    /// upstream: classic/src/game/Groups/GroupHandler.cpp — the `if (!player)` arm.
    #[test]
    fn an_offline_member_gets_a_three_field_answer() {
        let (opcode, body) = party_member_stats_full_offline(0x0000_0000_0032_5F71);
        assert_eq!(u16::from(opcode), 0x02F2);
        let mut want = vec![0b0000_0111, 0x71, 0x5F, 0x32];
        want.extend_from_slice(&FLAG_STATUS.to_le_bytes());
        want.push(MEMBER_STATUS_OFFLINE);
        assert_eq!(body, want);
    }
}
