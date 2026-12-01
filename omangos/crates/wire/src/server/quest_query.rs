//! `SMSG_QUEST_QUERY_RESPONSE` — the whole quest template, as the client's quest log reads it.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_QUEST_QUERY_RESPONSE` `0x5D` | 15 words + 4 reward pairs + 6 choice pairs + point + 4 strings + 4 objective quads + 4 strings |
//!
//! ## Why this packet is not `wow_world_messages::vanilla::SMSG_QUEST_QUERY_RESPONSE`
//!
//! That model writes `RepObjectiveFaction` and `RepObjectiveValue` as `u16`. The reference writes
//! `data << uint32(...)` for both. Four bytes short, and everything after them shifts — the client
//! reads the first four characters of the title as the tail of a number, so "Encrypted Scroll"
//! arrives as "ypted Scroll". Field-reported, and the reason this body was hand-serialized long
//! before the rest of the migration reached it.
//!
//! ## The hidden-rewards flag blanks TWENTY fields, not the money alone
//!
//! `QUEST_FLAGS_HIDDEN_REWARDS` takes an entire `else` branch: the money word goes out `0`, and so
//! do all four reward pairs and all six choice pairs — `data << uint32(0) << uint32(0)` twenty
//! times. The fields are still written; only their values change. A builder that omitted them
//! would shorten the body by eighty bytes and desynchronise the point block onward.
//!
//! Note what is NOT blanked: `RewMoneyMaxLevel`, `RewSpell` and `SrcItemId` sit between the money
//! word and the reward run and ride out regardless.
//!
//! ## A gameobject objective is a NEGATIVE id, re-encoded with the high bit
//!
//! `quest_template.ReqCreatureOrGOId` is signed, and a gameobject objective is stored negative.
//! The reference writes `uint32((id * -1) | 0x80000000)` with its own comment — *"client expected
//! gameobject template id in form (id|0x80000000)"*. Dropping that bit names the objective to the
//! client as a CREATURE entry of the same number, which is a real creature somewhere.
//!
//! ## The point is two floats between four words
//!
//! `PointMapId`, then `PointX` and `PointY` as `float`s, then `PointOpt`. The two floats are the
//! only non-integer fields in the packet.
//!
//! ## `RequiredOppositeRepFaction` and `RequiredOppositeRepValue` are literal zeroes
//!
//! Two `uint32(0)`s the reference writes unconditionally — vanilla has no opposite-faction
//! objective — sitting between the rep objective pair and the next-quest word. They are fields,
//! not padding, and omitting them shifts the rest.
//!
//! upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestQueryOpcode`
//! (:257-336).

use crate::ServerOpcode;
use crate::opcodes::SMSG_QUEST_QUERY_RESPONSE;

/// `QUEST_REWARDS_COUNT` — the fixed reward-item run.
/// upstream: classic/src/game/Quests/QuestDef.h.
pub const QUEST_REWARDS_COUNT: usize = 4;
/// `QUEST_REWARD_CHOICES_COUNT` — the fixed choose-one run.
pub const QUEST_REWARD_CHOICES_COUNT: usize = 6;
/// `QUEST_OBJECTIVES_COUNT` — the fixed objective run, and the objective-text run.
pub const QUEST_OBJECTIVES_COUNT: usize = 4;

/// One objective slot: what to kill or collect, and how many.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp (:321-333).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuestObjective {
    /// `ReqCreatureOrGOId`, ALREADY re-encoded: a gameobject objective must arrive here as
    /// `id | 0x80000000`. See the module doc — the sign lives in the database, and the caller owns
    /// the conversion.
    pub creature_or_go: u32,
    /// `ReqCreatureOrGOCount`.
    pub creature_or_go_count: u32,
    /// `ReqItemId`.
    pub item: u32,
    /// `ReqItemCount`.
    pub item_count: u32,
}

/// The quest template's scalar fields, in the order the packet writes them.
///
/// Every field is a plain integer: the signs, the hidden-rewards blanking and the gameobject
/// re-encoding are all resolved by the caller, which is the side that reads the database row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct QuestQuery {
    /// The quest id.
    pub quest_id: u32,
    /// `GetQuestMethod` — 0, 1 or 2; `0` means auto-complete.
    pub method: u32,
    /// `GetQuestLevel`; may be `0`, in which case the client derives one.
    pub level: u32,
    /// `GetZoneOrSort` — a zone id, or a NEGATIVE sort key reinterpreted as `u32`.
    pub zone_or_sort: u32,
    /// `GetType`.
    pub quest_type: u32,
    /// `GetRepObjectiveFaction` — a `u32`, which is the field the typed model gets wrong.
    pub rep_objective_faction: u32,
    /// `GetRepObjectiveValue` — likewise.
    pub rep_objective_value: u32,
    /// `GetNextQuestInChain`.
    pub next_quest_in_chain: u32,
    /// `GetRewOrReqMoney`, already blanked when the quest hides its rewards.
    pub reward_money: u32,
    /// `GetRewMoneyMaxLevel` — NOT blanked by the hidden-rewards flag.
    pub reward_money_max_level: u32,
    /// `GetRewSpell` — NOT blanked.
    pub reward_spell: u32,
    /// `GetSrcItemId` — NOT blanked.
    pub source_item: u32,
    /// `GetQuestFlags`.
    pub flags: u32,
    /// `GetPointMapId`.
    pub point_map: u32,
    /// `GetPointX` — one of the packet's two floats.
    pub point_x: f32,
    /// `GetPointY`.
    pub point_y: f32,
    /// `GetPointOpt`.
    pub point_opt: u32,
}

/// The quest's eight localized strings, already resolved to the session's locale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuestText<'a> {
    /// `GetTitle`.
    pub title: &'a str,
    /// `GetObjectives` — written SECOND, before the details.
    pub objectives: &'a str,
    /// `GetDetails`.
    pub details: &'a str,
    /// `GetEndText`.
    pub end_text: &'a str,
    /// `ObjectiveText[0..4]`, written after the objective quads.
    pub objective_text: [&'a str; QUEST_OBJECTIVES_COUNT],
}

/// `SMSG_QUEST_QUERY_RESPONSE`.
///
/// `rewards` and `choices` are `(item, count)` pairs, already blanked by the caller when the quest
/// carries `QUEST_FLAGS_HIDDEN_REWARDS`; the runs are fixed-length either way. `objectives` are
/// likewise already re-encoded.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestQueryOpcode`
/// (:259-336).
#[must_use]
pub fn quest_query_response(
    quest: &QuestQuery,
    rewards: &[(u32, u32); QUEST_REWARDS_COUNT],
    choices: &[(u32, u32); QUEST_REWARD_CHOICES_COUNT],
    objectives: &[QuestObjective; QUEST_OBJECTIVES_COUNT],
    text: &QuestText<'_>,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(256);
    let word = |value: u32, body: &mut Vec<u8>| body.extend_from_slice(&value.to_le_bytes());

    word(quest.quest_id, &mut body);
    word(quest.method, &mut body);
    word(quest.level, &mut body);
    word(quest.zone_or_sort, &mut body);
    word(quest.quest_type, &mut body);
    word(quest.rep_objective_faction, &mut body);
    word(quest.rep_objective_value, &mut body);
    // `RequiredOpositeRepFaction` / `RequiredOpositeRepValue` — vanilla has no such objective, and
    // the reference writes both zeroes unconditionally.
    word(0, &mut body);
    word(0, &mut body);
    word(quest.next_quest_in_chain, &mut body);
    word(quest.reward_money, &mut body);
    word(quest.reward_money_max_level, &mut body);
    word(quest.reward_spell, &mut body);
    word(quest.source_item, &mut body);
    word(quest.flags, &mut body);

    for &(item, count) in rewards {
        word(item, &mut body);
        word(count, &mut body);
    }
    for &(item, count) in choices {
        word(item, &mut body);
        word(count, &mut body);
    }

    word(quest.point_map, &mut body);
    body.extend_from_slice(&quest.point_x.to_le_bytes());
    body.extend_from_slice(&quest.point_y.to_le_bytes());
    word(quest.point_opt, &mut body);

    let cstring = |text: &str, body: &mut Vec<u8>| {
        body.extend_from_slice(text.as_bytes());
        body.push(0);
    };
    cstring(text.title, &mut body);
    cstring(text.objectives, &mut body);
    cstring(text.details, &mut body);
    cstring(text.end_text, &mut body);

    for objective in objectives {
        word(objective.creature_or_go, &mut body);
        word(objective.creature_or_go_count, &mut body);
        word(objective.item, &mut body);
        word(objective.item_count, &mut body);
    }
    for line in text.objective_text {
        cstring(line, &mut body);
    }

    (SMSG_QUEST_QUERY_RESPONSE, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text() -> QuestText<'static> {
        QuestText {
            title: "Encrypted Scroll",
            objectives: "Slay 10 Kobolds.",
            details: "Long ago...",
            end_text: "",
            objective_text: ["kobolds", "", "", ""],
        }
    }

    /// The fifteen leading words, in the reference's order, with the two literal zeroes in place.
    ///
    /// The rep-objective pair is where the typed model writes `u16` and the reference writes
    /// `u32` — four bytes that shift everything after them, including the title. That is asserted
    /// by OFFSET rather than by value, because the values alone look right either way.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp (:259-287).
    #[test]
    fn the_leading_words_keep_the_reference_order_and_both_literal_zeroes() {
        let quest = QuestQuery {
            quest_id: 60,
            method: 2,
            level: 10,
            zone_or_sort: 40,
            quest_type: 0,
            rep_objective_faction: 76,
            rep_objective_value: 500,
            next_quest_in_chain: 61,
            reward_money: 1200,
            reward_money_max_level: 340,
            reward_spell: 0,
            source_item: 0,
            flags: 8,
            ..QuestQuery::default()
        };
        let (opcode, body) = quest_query_response(
            &quest,
            &[(0, 0); QUEST_REWARDS_COUNT],
            &[(0, 0); QUEST_REWARD_CHOICES_COUNT],
            &[QuestObjective::default(); QUEST_OBJECTIVES_COUNT],
            &text(),
        );

        assert_eq!(u16::from(opcode), 0x005D);
        let mut want = Vec::new();
        for value in [60_u32, 2, 10, 40, 0, 76, 500, 0, 0, 61, 1200, 340, 0, 0, 8] {
            want.extend_from_slice(&value.to_le_bytes());
        }
        assert_eq!(body.get(..15 * 4), Some(&want[..]));
        // The rep pair occupies words 5 and 6 — four bytes each, not two.
        assert_eq!(body.get(20..24), Some(&76_u32.to_le_bytes()[..]));
        assert_eq!(body.get(24..28), Some(&500_u32.to_le_bytes()[..]));
    }

    /// The reward and choice runs are FIXED length: ten pairs, eighty bytes, always written.
    ///
    /// A hidden-rewards quest zeroes them rather than omitting them — the caller does that
    /// blanking, and this test pins that the run's SIZE does not depend on the values.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp (:289-308).
    #[test]
    fn the_reward_runs_are_fixed_length_whatever_they_carry() {
        let filled = quest_query_response(
            &QuestQuery::default(),
            &[(1, 1), (2, 2), (3, 3), (4, 4)],
            &[(5, 5), (6, 6), (7, 7), (8, 8), (9, 9), (10, 10)],
            &[QuestObjective::default(); QUEST_OBJECTIVES_COUNT],
            &text(),
        )
        .1;
        let blanked = quest_query_response(
            &QuestQuery::default(),
            &[(0, 0); QUEST_REWARDS_COUNT],
            &[(0, 0); QUEST_REWARD_CHOICES_COUNT],
            &[QuestObjective::default(); QUEST_OBJECTIVES_COUNT],
            &text(),
        )
        .1;

        assert_eq!(filled.len(), blanked.len(), "blanking must not shorten it");
        // The runs start after the fifteen leading words and span ten pairs.
        assert_eq!(filled.get(60..64), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(filled.get(132..136), Some(&10_u32.to_le_bytes()[..]));
        assert_eq!(blanked.get(60..140), Some(&[0_u8; 80][..]));
    }

    /// The point block is a word, TWO FLOATS, then a word — the only non-integers in the packet.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp (:310-313).
    #[test]
    fn the_point_block_carries_two_floats_between_two_words() {
        let quest = QuestQuery {
            point_map: 1,
            point_x: -4703.5,
            point_y: -1746.25,
            point_opt: 1,
            ..QuestQuery::default()
        };
        let (_, body) = quest_query_response(
            &quest,
            &[(0, 0); QUEST_REWARDS_COUNT],
            &[(0, 0); QUEST_REWARD_CHOICES_COUNT],
            &[QuestObjective::default(); QUEST_OBJECTIVES_COUNT],
            &text(),
        );

        let at = 15 * 4 + 10 * 8; // after the leading words and the two reward runs
        assert_eq!(body.get(at..at + 4), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(at + 4..at + 8),
            Some(&(-4703.5_f32).to_le_bytes()[..])
        );
        assert_eq!(
            body.get(at + 8..at + 12),
            Some(&(-1746.25_f32).to_le_bytes()[..])
        );
        assert_eq!(body.get(at + 12..at + 16), Some(&1_u32.to_le_bytes()[..]));
    }

    /// The four strings come BEFORE the objective quads, and the four objective texts after —
    /// and the second string is the objectives summary, not the details.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp (:315-335).
    #[test]
    fn the_strings_bracket_the_objective_quads() {
        let objectives = [
            QuestObjective {
                // A gameobject objective (entry 1617), already re-encoded by the caller.
                creature_or_go: 0x8000_0000 | 0x0651,
                creature_or_go_count: 1,
                item: 0,
                item_count: 0,
            },
            QuestObjective::default(),
            QuestObjective::default(),
            QuestObjective::default(),
        ];
        let (_, body) = quest_query_response(
            &QuestQuery::default(),
            &[(0, 0); QUEST_REWARDS_COUNT],
            &[(0, 0); QUEST_REWARD_CHOICES_COUNT],
            &objectives,
            &text(),
        );

        let strings_at = 15 * 4 + 10 * 8 + 16;
        let mut want = b"Encrypted Scroll\0".to_vec();
        want.extend_from_slice(b"Slay 10 Kobolds.\0"); // objectives, SECOND
        want.extend_from_slice(b"Long ago...\0"); // details, THIRD
        want.push(0); // empty end text
        assert_eq!(
            body.get(strings_at..strings_at + want.len()),
            Some(&want[..])
        );

        let quads_at = strings_at + want.len();
        assert_eq!(
            body.get(quads_at..quads_at + 4),
            Some(&(0x8000_0000_u32 | 0x0651).to_le_bytes()[..]),
            "the high bit marks a gameobject objective",
        );
        // Four quads, then the four objective texts.
        let texts_at = quads_at + 4 * 16;
        assert_eq!(body.get(texts_at..), Some(&b"kobolds\0\0\0\0"[..]));
    }
}
