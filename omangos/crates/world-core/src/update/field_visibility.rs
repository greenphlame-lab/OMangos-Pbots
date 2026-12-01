//! Which observers may see a unit's or a player's descriptor field: the `UF_FLAG_*` word of every
//! `OBJECT_*`, `UNIT_*` and `PLAYER_*` field, and the visible-flag set an observer is granted.
//!
//! A values update is written once per target upstream, through `_SetUpdateBits`, which keeps only
//! the fields whose flags meet the target's visible set. This port builds one body and fans it out,
//! so the same filter runs at the send instead: [`visible_fields`] drops what the observer may not
//! see.
//!
//! upstream: classic/src/game/Entities/UpdateFields.cpp (`g_updateFieldsData`, the `TYPEMASK_OBJECT`
//! / `TYPEMASK_UNIT` / `TYPEMASK_PLAYER` rows); classic/src/game/Entities/Object.cpp
//! `Object::_SetUpdateBits` (:813-822) and `Object::GetUpdateFieldFlagsForTarget` (:735-779)

/// `UF_FLAG_PUBLIC`: visible to everyone. upstream: UpdateFields.h `UpdatefieldFlags`.
pub const PUBLIC: u16 = 0x001;
/// `UF_FLAG_PRIVATE`: only the object itself.
pub const PRIVATE: u16 = 0x002;
/// `UF_FLAG_OWNER_ONLY`: only the unit's master (`GetMasterGuid()`).
pub const OWNER_ONLY: u16 = 0x004;
/// `UF_FLAG_SPECIAL_INFO`: only the caster of the unit's Beast Lore (`SPELL_AURA_EMPATHY`).
pub const SPECIAL_INFO: u16 = 0x020;
/// `UF_FLAG_GROUP_ONLY`: only the player's group members.
pub const GROUP_ONLY: u16 = 0x040;
/// `UF_FLAG_DYNAMIC`: everyone, with a per-observer value.
pub const DYNAMIC: u16 = 0x100;

/// First index of the twenty `PLAYER_QUEST_LOG_n` triples (`_1` `GROUP_ONLY`, `_2` two `PRIVATE` words).
const PLAYER_QUEST_LOG_1_1: u16 = 0xC6;
/// One past the last quest-log word (`PLAYER_QUEST_LOG_20_2` + 2).
const PLAYER_QUEST_LOG_END: u16 = 0x102;

/// The `UF_FLAG_*` runs of the object, unit and player descriptor outside the quest log, as
/// `(first index, field count, flags)`, ascending and gap-free from 0 to `PLAYER_END` (0x502).
const FIELD_FLAG_RUNS: [(u16, u16, u16); 23] = [
    (0x000, 5, PUBLIC),                              // OBJECT_FIELD_GUID .. SCALE_X
    (0x005, 1, 0),                                   // OBJECT_FIELD_PADDING
    (0x006, 16, PUBLIC),                             // UNIT_FIELD_CHARM .. CHANNEL_OBJECT
    (0x016, 1, DYNAMIC),                             // UNIT_FIELD_HEALTH
    (0x017, 5, PUBLIC),                              // UNIT_FIELD_POWER1..5
    (0x01C, 1, DYNAMIC),                             // UNIT_FIELD_MAXHEALTH
    (0x01D, 99, PUBLIC),                             // MAXPOWER1 .. BASEATTACKTIME
    (0x080, 1, PRIVATE),                             // UNIT_FIELD_RANGEDATTACKTIME
    (0x081, 5, PUBLIC),                              // BOUNDINGRADIUS .. MOUNTDISPLAYID
    (0x086, 4, PRIVATE | OWNER_ONLY | SPECIAL_INFO), // MIN/MAX(OFFHAND)DAMAGE
    (0x08A, 3, PUBLIC),                              // BYTES_1, PETNUMBER, PET_NAME_TIMESTAMP
    (0x08D, 2, OWNER_ONLY),                          // PETEXPERIENCE, PETNEXTLEVELEXP
    (0x08F, 1, DYNAMIC),                             // UNIT_DYNAMIC_FLAGS
    (0x090, 5, PUBLIC),                              // CHANNEL_SPELL .. NPC_EMOTESTATE
    (0x095, 1, OWNER_ONLY),                          // UNIT_TRAINING_POINTS
    (0x096, 5, PRIVATE | OWNER_ONLY),                // UNIT_FIELD_STAT0..4
    (0x09B, 7, PRIVATE | OWNER_ONLY | SPECIAL_INFO), // UNIT_FIELD_RESISTANCES
    (0x0A2, 2, PRIVATE | OWNER_ONLY),                // BASE_MANA, BASE_HEALTH
    (0x0A4, 1, PUBLIC),                              // UNIT_FIELD_BYTES_2
    (0x0A5, 22, PRIVATE | OWNER_ONLY),               // ATTACK_POWER .. POWER_COST_MULTIPLIER
    (0x0BB, 1, 0),                                   // UNIT_FIELD_PADDING
    (0x0BC, 10, PUBLIC),                             // PLAYER_DUEL_ARBITER .. GUILD_TIMESTAMP
    (0x102, 228, PUBLIC),                            // PLAYER_VISIBLE_ITEM_1_CREATOR .. 19_PAD
];

/// `PLAYER_FIELD_INV_SLOT_HEAD`: every player field from here to `PLAYER_END` is `UF_FLAG_PRIVATE`.
const PLAYER_PRIVATE_FROM: u16 = 0x1E6;

/// The `UF_FLAG_*` word of descriptor field `index` on a unit or a player.
///
/// upstream: classic/src/game/Entities/UpdateFields.cpp `g_updateFieldsData`
#[must_use]
pub fn field_flags(index: u16) -> u16 {
    if (PLAYER_QUEST_LOG_1_1..PLAYER_QUEST_LOG_END).contains(&index) {
        return if (index - PLAYER_QUEST_LOG_1_1).is_multiple_of(3) {
            GROUP_ONLY
        } else {
            PRIVATE
        };
    }
    if index >= PLAYER_PRIVATE_FROM {
        return PRIVATE;
    }
    FIELD_FLAG_RUNS
        .iter()
        .find(|&&(first, count, _)| (first..first + count).contains(&index))
        .map_or(0, |&(_, _, flags)| flags)
}

/// What an observer is to the unit whose fields it receives — the inputs of
/// `GetUpdateFieldFlagsForTarget`'s unit/player arm.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the four independent grants of GetUpdateFieldFlagsForTarget, one flag bit each"
)]
pub struct FieldView {
    /// The observer IS the unit (`target == this`): `UF_FLAG_PRIVATE`.
    pub itself: bool,
    /// The observer is the unit's master (`GetMasterGuid() == target`): `UF_FLAG_OWNER_ONLY`.
    pub master: bool,
    /// The unit carries `UNIT_DYNFLAG_SPECIALINFO` and the observer may read it
    /// (`CanSeeSpecialInfoOf`): `UF_FLAG_SPECIAL_INFO`.
    pub special_info: bool,
    /// The observer is in the unit's group (`IsInGroup(target)`): `UF_FLAG_GROUP_ONLY`.
    pub group: bool,
}

impl FieldView {
    /// The visible-flag word this view grants. upstream: `GetUpdateFieldFlagsForTarget`.
    #[must_use]
    pub fn visible_flags(self) -> u16 {
        let mut visible = PUBLIC | DYNAMIC;
        if self.itself {
            visible |= PRIVATE;
        }
        if self.master {
            visible |= OWNER_ONLY;
        }
        if self.special_info {
            visible |= SPECIAL_INFO;
        }
        if self.group {
            visible |= GROUP_ONLY;
        }
        visible
    }
}

/// Whether every field in `fields` is visible to any observer, so a body carrying them can be sent
/// to all as it is.
#[must_use]
pub fn all_public(fields: &[(u16, u32)]) -> bool {
    fields
        .iter()
        .all(|&(index, _)| field_flags(index) & (PUBLIC | DYNAMIC) != 0)
}

/// The fields of `fields` that `view` may see. upstream: `Object::_SetUpdateBits`.
#[must_use]
pub fn visible_fields(fields: &[(u16, u32)], view: FieldView) -> Vec<(u16, u32)> {
    let visible = view.visible_flags();
    fields
        .iter()
        .copied()
        .filter(|&(index, _)| field_flags(index) & visible != 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runs tile 0..`PLAYER_PRIVATE_FROM` with no gap or overlap outside the quest log.
    #[test]
    fn the_runs_tile_the_descriptor() {
        let mut next = 0_u16;
        for (first, count, _) in FIELD_FLAG_RUNS {
            if next == PLAYER_QUEST_LOG_1_1 {
                next = PLAYER_QUEST_LOG_END;
            }
            assert_eq!(first, next, "run at {first:#x}");
            next = first + count;
        }
        assert_eq!(next, PLAYER_PRIVATE_FROM);
    }

    /// Spot checks against UpdateFields.cpp's rows.
    #[test]
    fn flags_match_the_reference_rows() {
        assert_eq!(field_flags(0x16), DYNAMIC, "UNIT_FIELD_HEALTH");
        assert_eq!(field_flags(0x80), PRIVATE, "UNIT_FIELD_RANGEDATTACKTIME");
        assert_eq!(
            field_flags(0x86),
            PRIVATE | OWNER_ONLY | SPECIAL_INFO,
            "UNIT_FIELD_MINDAMAGE"
        );
        assert_eq!(field_flags(0x8D), OWNER_ONLY, "UNIT_FIELD_PETEXPERIENCE");
        assert_eq!(field_flags(0x95), OWNER_ONLY, "UNIT_TRAINING_POINTS");
        assert_eq!(field_flags(0x96), PRIVATE | OWNER_ONLY, "UNIT_FIELD_STAT0");
        assert_eq!(field_flags(0xA4), PUBLIC, "UNIT_FIELD_BYTES_2");
        assert_eq!(field_flags(0xC6), GROUP_ONLY, "PLAYER_QUEST_LOG_1_1");
        assert_eq!(field_flags(0xC7), PRIVATE, "PLAYER_QUEST_LOG_1_2");
        assert_eq!(field_flags(0xFF), GROUP_ONLY, "PLAYER_QUEST_LOG_20_1");
        assert_eq!(field_flags(0x101), PRIVATE, "PLAYER_QUEST_LOG_20_2 + 1");
        assert_eq!(field_flags(0x104), PUBLIC, "PLAYER_VISIBLE_ITEM_1_0");
        assert_eq!(field_flags(0x498), PRIVATE, "PLAYER_FIELD_COINAGE");
    }

    #[test]
    fn a_view_keeps_exactly_its_flags() {
        let fields = [(0x16, 1), (0x80, 2), (0x8D, 3), (0x9B, 4), (0xC6, 5)];
        assert_eq!(
            visible_fields(&fields, FieldView::default()),
            vec![(0x16, 1)]
        );
        let master = FieldView {
            master: true,
            ..FieldView::default()
        };
        assert_eq!(
            visible_fields(&fields, master),
            vec![(0x16, 1), (0x8D, 3), (0x9B, 4)]
        );
        let lore = FieldView {
            special_info: true,
            ..FieldView::default()
        };
        assert_eq!(visible_fields(&fields, lore), vec![(0x16, 1), (0x9B, 4)]);
        let mate = FieldView {
            group: true,
            ..FieldView::default()
        };
        assert_eq!(visible_fields(&fields, mate), vec![(0x16, 1), (0xC6, 5)]);
        assert!(all_public(&[(0x16, 1), (0x04, 1)]));
        assert!(!all_public(&fields));
    }
}
