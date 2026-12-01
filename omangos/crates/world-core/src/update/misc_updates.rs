//! Skill / flags / honor / drunk update packets, extracted from [`super`](super) (the
//! `update.rs` monolith split).
//!
//! Assorted partial-update builders: skill value/bonus, player flags, honor fields, player-field
//! bytes, and drunk state. Each is a values update naming its descriptor fields by index — the
//! numbers live once, in [`wire::server::update_object::fields`].

use shared::ObjectGuid;
use wire::server::update_object::fields as uf;
use wire::server::update_object::values_update;

/// The 128 skill slots of `PLAYER_SKILL_INFO_1_1`, three dwords apiece: `(skill id | step << 16)`,
/// `(value | max << 16)`, then `(permanent | temporary << 16)` bonuses.
///
/// upstream: classic/src/game/Entities/UpdateFields.h `PLAYER_SKILL_INFO_1_1` (Size:384);
/// classic/src/game/Entities/Player.cpp `Player::SetSkill` / `Player::ModifySkillBonus`
const PLAYER_SKILL_SLOTS: usize = 128;
/// The dwords one skill slot occupies.
const SKILL_SLOT_DWORDS: u16 = 3;

/// Packs two `u16` halves into the dword the client reads as `SetUInt16Value(field, 0, low)` /
/// `(field, 1, high)`.
const fn halves(low: u16, high: u16) -> u32 {
    (low as u32) | ((high as u32) << 16)
}

/// Packs four bytes into the dword `SetByteValue(field, i, b)` addresses byte-wise.
const fn bytes(b0: u8, b1: u8, b2: u8, b3: u8) -> u32 {
    (b0 as u32) | ((b1 as u32) << 8) | ((b2 as u32) << 16) | ((b3 as u32) << 24)
}

/// The three dwords of skill slot `slot`, or `None` if the slot is past the client's array.
pub(crate) fn skill_slot_fields(
    slot: usize,
    skill: u16,
    step: u16,
    value: u16,
    max: u16,
    perm_bonus: u16,
    temp_bonus: u16,
) -> Option<[(u16, u32); 3]> {
    if slot >= PLAYER_SKILL_SLOTS {
        return None;
    }
    let base = uf::FIELD_PLAYER_SKILL_INFO_1_1 + SKILL_SLOT_DWORDS * u16::try_from(slot).ok()?;
    Some([
        // `MAKE_PAIR32(l, h)` is `uint16(l) | (h << 16)` — the FIRST argument is the low half.
        // `MAKE_PAIR32(id, step)`, `MAKE_SKILL_VALUE(v, m)`, `MAKE_SKILL_BONUS(t, p)`: skill id,
        // current value and TEMPORARY bonus are low; step, max and PERMANENT bonus are high.
        // Upstream says so twice in its own comments — "permanent bonus stored in high part",
        // "temporary/item bonus stored in low part".
        (base, halves(skill, step)),
        (base + 1, halves(value, max)),
        (base + 2, halves(temp_bonus, perm_bonus)),
    ])
}

/// A partial `PLAYER_SKILL_INFO` update for one skill slot's new value/max.
///
/// `slot` is the skill's position in the player's known-skill list (the create-block ordering).
/// Returns `None` if the slot exceeds the client's skill array.
#[must_use]
pub fn skill_value_update(
    guid: ObjectGuid,
    slot: usize,
    skill: u16,
    value: u16,
    max: u16,
    step: u16,
) -> Option<(wire::ServerOpcode, Vec<u8>)> {
    let fields = skill_slot_fields(slot, skill, step, value, max, 0, 0)?;
    Some(values_update(guid.raw(), &fields))
}

/// A partial `PLAYER_SKILL_INFO` update for one skill slot's transient bonus word (the temporary
/// and permanent skill-buff bonuses), leaving the trained value/max unchanged. Sent when a
/// `SPELL_AURA_MOD_SKILL` aura applies or fades. upstream: the `PLAYER_SKILL_BONUS_INDEX` write in
/// `Player::ModifySkillBonus`.
#[must_use]
pub fn skill_bonus_update(
    guid: ObjectGuid,
    slot: usize,
    rank: &crate::entities::SkillRank,
    step: u16,
) -> Option<(wire::ServerOpcode, Vec<u8>)> {
    let fields = skill_slot_fields(
        slot,
        rank.skill,
        step,
        rank.value,
        rank.max,
        rank.perm_bonus.cast_unsigned(),
        rank.temp_bonus.cast_unsigned(),
    )?;
    Some(values_update(guid.raw(), &fields))
}

/// A partial update flipping the player's flags (ghost on/off, …).
#[must_use]
pub fn player_flags_update(guid: ObjectGuid, flags: u32) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(guid.raw(), &[(uf::FIELD_PLAYER_FLAGS, flags)])
}

/// A partial update carrying the PvP honor UI fields (kills, contribution, rank, the rank bar).
/// `gender` is preserved in `PLAYER_BYTES_3` byte 0 alongside the rank in byte 3. upstream:
/// `Player::UpdateHonor`'s `SetUInt*Value` block.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "honor totals are non-negative and small"
)]
pub fn honor_update(
    guid: ObjectGuid,
    honor: &crate::honor::HonorState,
    gender: u8,
    drunk: u16,
) -> (wire::ServerOpcode, Vec<u8>) {
    let rank = honor.rank();
    let (drunk_low, drunk_high) = drunk_bytes(gender, drunk);
    values_update(
        guid.raw(),
        &[
            // The ONLY half-packed slot in the block: `SetUInt16Value(…, 0, hk)` writes the LOW
            // half and `(…, 1, dk)` the high (`offset * 16`). Every other total is a plain
            // `SetUInt32Value`.
            (
                uf::FIELD_PLAYER_FIELD_SESSION_KILLS,
                halves(honor.today_hk, honor.today_dk),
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
                uf::FIELD_PLAYER_FIELD_LIFETIME_HONORABLE_KILLS,
                honor.lifetime_hk.min(i32::MAX.cast_unsigned()),
            ),
            (
                uf::FIELD_PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS,
                honor.lifetime_dk.min(i32::MAX.cast_unsigned()),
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
                uf::FIELD_PLAYER_BYTES_3,
                bytes(drunk_low, drunk_high, 0, rank.rank),
            ),
            (
                uf::FIELD_PLAYER_FIELD_BYTES2,
                bytes(honor.rank_bar(), 0, 0, 0),
            ),
        ],
    )
}

/// A partial update writing the whole `PLAYER_FIELD_BYTES` word from live state: byte 0 flags
/// (the release-spirit timer bit on death), byte 1 combo points, byte 2 the multiple-action-bar
/// toggles, byte 3 the highest honor rank. The field is one descriptor slot the client overwrites
/// wholesale, so every sender must carry all bytes or it clobbers the others (the oracle edits a
/// server-held copy via `SetByteValue`). upstream: the `SetByteValue(PLAYER_FIELD_BYTES, …)` calls.
#[must_use]
pub fn player_field_bytes_update(
    guid: ObjectGuid,
    flags: u8,
    combo: u8,
    action_bar: u8,
    highest_rank: u8,
) -> (wire::ServerOpcode, Vec<u8>) {
    values_update(
        guid.raw(),
        &[(
            uf::FIELD_PLAYER_FIELD_BYTES,
            bytes(flags, combo, action_bar, highest_rank),
        )],
    )
}

/// Packs gender and inebriation into the low two bytes of `PLAYER_BYTES_3`, matching
/// `SetUInt16Value(PLAYER_BYTES_3, 0, gender | (drunk & 0xFFFE))`: byte 0 keeps the gender bit plus
/// the even part of the drunk word's low byte, byte 1 carries its high byte. The client renders the
/// blur/slur from this word. upstream: `Player::SetDrunkValue`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "deliberately taking the low/high bytes of the packed word"
)]
pub fn drunk_bytes(gender: u8, drunk: u16) -> (u8, u8) {
    let word = u16::from(gender) | (drunk & 0xFFFE);
    (word as u8, (word >> 8) as u8)
}

/// A partial update carrying the inebriation visual (`PLAYER_BYTES_3` low word). The honor rank in
/// byte 3 is preserved (the client reads it from the same field), so the caller passes the current
/// rank. upstream: the `SetUInt16Value(PLAYER_BYTES_3, 0, …)` broadcast in `Player::SetDrunkValue`.
#[must_use]
pub fn drunk_update(
    guid: ObjectGuid,
    gender: u8,
    drunk: u16,
    rank: u8,
) -> (wire::ServerOpcode, Vec<u8>) {
    let (byte0, byte1) = drunk_bytes(gender, drunk);
    values_update(
        guid.raw(),
        &[(uf::FIELD_PLAYER_BYTES_3, bytes(byte0, byte1, 0, rank))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::HighGuid;

    /// The value a values-update body assigns descriptor field `index`, decoded independently of
    /// the writer: `[count u32][has_transport u8][update_type u8][packed guid][block_count u8]
    /// [mask words][values]`, the Nth value belonging to the Nth set mask bit, low to high.
    fn field_value(body: &[u8], index: u16) -> Option<u32> {
        let packed_mask = u32::from(*body.get(6)?);
        let mut at = 6 + 1 + packed_mask.count_ones() as usize;
        let blocks = usize::from(*body.get(at)?);
        at += 1;
        let mask: Vec<u32> = (0..blocks)
            .map(|i| word_at(body, at + i * 4).unwrap_or(0))
            .collect();
        at += blocks * 4;
        let mut position = 0;
        for bit in 0..(blocks * 32) {
            if mask.get(bit / 32).copied().unwrap_or(0) & (1_u32 << (bit % 32)) == 0_u32 {
                continue;
            }
            if u16::try_from(bit).ok() == Some(index) {
                return word_at(body, at + position * 4);
            }
            position += 1;
        }
        None
    }

    fn word_at(body: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(body.get(at..at + 4)?.try_into().ok()?))
    }

    /// A skill slot is three consecutive dwords from `PLAYER_SKILL_INFO_1_1` (718), and slot `n`
    /// starts at `718 + 3n` — the arithmetic `Player::SetSkill` indexes with.
    #[test]
    fn a_skill_slot_writes_three_dwords_at_its_own_offset() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let (opcode, body) = skill_value_update(guid, 4, 186, 225, 300, 1).expect("slot 4 fits");

        assert_eq!(opcode, wire::opcodes::SMSG_UPDATE_OBJECT);
        // 718 + 3*4 = 730. Skill 186 (Mining) at step 1, 225/300.
        assert_eq!(field_value(&body, 730), Some(0x0001_00BA));
        assert_eq!(field_value(&body, 731), Some(0x012C_00E1));
        assert_eq!(
            field_value(&body, 732),
            Some(0),
            "no bonuses on a value set"
        );
    }

    /// The bonus word puts the TEMPORARY bonus in the low half and the PERMANENT one in the high.
    ///
    /// A REGRESSION PIN. `MAKE_SKILL_BONUS(t, p)` is `MAKE_PAIR32(t, p)` = `t | (p << 16)`, and
    /// upstream says which is which in its own comments — "permanent bonus stored in high part",
    /// "temporary/item bonus stored in low part". The typed `SkillInfo` this replaces packed its
    /// pair `(temporary << 16) | permanent`, so filling its fields by name sent both halves to the
    /// wrong place: a +5 item bonus on Defense read back as +327680.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ModifySkillBonus` (:5566-5568);
    /// `MAKE_PAIR32` (shared/Common.h:105)
    #[test]
    fn the_skill_bonus_word_is_temporary_low_permanent_high() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let rank = crate::entities::SkillRank {
            skill: 95,
            value: 300,
            max: 300,
            perm_bonus: 5,
            temp_bonus: 2,
        };
        let (_, body) = skill_bonus_update(guid, 0, &rank, 0).expect("slot 0 fits");

        // 718 + 3*0 + 2 = 720.
        assert_eq!(
            field_value(&body, 720),
            Some(0x0005_0002),
            "temporary bonus low, permanent bonus high"
        );
        // The value word is untouched by a bonus change: 300/300.
        assert_eq!(field_value(&body, 719), Some(0x012C_012C));
    }

    /// The client's array is 128 slots (`Size:384` / 3). Slot 128 is off the end and must produce
    /// no packet rather than a write into `PLAYER_FIELD_COINAGE`'s neighbourhood.
    #[test]
    fn a_skill_slot_past_the_array_builds_nothing() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        assert!(skill_value_update(guid, 128, 186, 225, 300, 1).is_none());
        assert!(skill_value_update(guid, 127, 186, 225, 300, 1).is_some());
    }

    /// `PLAYER_BYTES_3` is one dword the client reads byte-wise: gender+drunk in the low half,
    /// the honor rank in byte 3. Written out here rather than through `drunk_bytes`.
    #[test]
    fn the_drunk_word_packs_gender_drunk_and_rank_into_one_dword() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        // gender 1 (female) | (0x0BB8 & 0xFFFE) = 1 | 0x0BB8 = 0x0BB9.
        let (_, body) = drunk_update(guid, 1, 0x0BB8, 6);
        assert_eq!(field_value(&body, 195), Some(0x0600_0BB9));
    }

    /// The honor block, by index, from 1250. The half order of `PLAYER_FIELD_SESSION_KILLS` is
    /// the point: `SetUInt16Value(field, offset, v)` writes at `offset * 16`, so offset 0 —
    /// `today_honorableKills` — is the LOW half.
    ///
    /// This is a REGRESSION PIN. The typed builder it replaces took `(a, b)` and packed them
    /// `(a << 16) | b`, so the port's `set_player_field_session_kills(today_hk, today_dk)` put the
    /// honorable count in the HIGH half — swapped on the wire, in a field the honor pane reads.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHonor` (:6553-6567);
    /// `Object::SetUInt16Value` (Object.cpp:903)
    #[test]
    fn session_kills_puts_the_honorable_count_in_the_low_half() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let honor = crate::honor::HonorState {
            today_hk: 3,
            today_dk: 1,
            lifetime_hk: 900,
            ..crate::honor::HonorState::default()
        };
        let (_, body) = honor_update(guid, &honor, 0, 0);

        assert_eq!(
            field_value(&body, 1250),
            Some(0x0001_0003),
            "honorable kills are the low half, dishonorable the high"
        );
        assert_eq!(field_value(&body, 1255), Some(900), "lifetime honorable");
        assert_eq!(field_value(&body, 1260), Some(u32::from(honor.rank_bar())));
    }

    /// The three weekly kill totals are `SetUInt32Value` — one plain dword each, NOT a half pair.
    ///
    /// A second REGRESSION PIN. The port split each total into `(low, high)` and handed it to a
    /// builder that packs `(a << 16) | b`, reassembling it byte-swapped: a five-kill week reached
    /// the client as 327680.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHonor` (:6557-6563)
    #[test]
    fn the_weekly_kill_totals_are_plain_dwords() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let honor = crate::honor::HonorState {
            this_week_kills: 5,
            yesterday_kills: 0x0001_0002,
            last_week_kills: 9,
            ..crate::honor::HonorState::default()
        };
        let (_, body) = honor_update(guid, &honor, 0, 0);

        assert_eq!(field_value(&body, 1253), Some(5), "this week");
        assert_eq!(field_value(&body, 1251), Some(0x0001_0002), "yesterday");
        assert_eq!(field_value(&body, 1252), Some(9), "last week");
    }

    /// The body opens with the object count and the has-transport byte — one object, no transport.
    #[test]
    fn a_values_update_frames_one_object_and_no_transport() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let (_, body) = player_flags_update(guid, 0x10);
        assert_eq!(word_at(&body, 0), Some(1), "one object block");
        assert_eq!(body.get(4), Some(&0), "has_transport");
        assert_eq!(body.get(5), Some(&0), "UPDATETYPE_VALUES");
        assert_eq!(field_value(&body, uf::FIELD_PLAYER_FLAGS), Some(0x10));
    }

    /// Every builder here frames an `SMSG_UPDATE_OBJECT`; none may pair a different number.
    #[test]
    fn every_builder_names_smsg_update_object() {
        let guid = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let honor = crate::honor::HonorState::default();
        for (opcode, _) in [
            player_flags_update(guid, 0),
            drunk_update(guid, 0, 0, 0),
            player_field_bytes_update(guid, 0, 0, 0, 0),
            honor_update(guid, &honor, 0, 0),
            skill_value_update(guid, 0, 186, 1, 1, 0).expect("slot 0 fits"),
        ] {
            assert_eq!(opcode.get(), 0x00A9);
        }
    }
}
