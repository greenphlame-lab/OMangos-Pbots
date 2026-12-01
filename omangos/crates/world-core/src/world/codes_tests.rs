//! Goldens for [`super::codes`] — every value, read off the reference headers a second time.
//!
//! upstream: classic/src/game/Entities/Player.h `DuelCompleteType` (:652-656);
//! classic/src/game/Quests/QuestDef.h `QuestShareMessages` (:58-69)

use super::{DuelEnd, QuestPushResult};

/// `DuelCompleteType`. Note `DUEL_WON` is **1**, not 0 — 0 is the interrupted arm.
#[test]
fn the_duel_end_values() {
    assert_eq!(DuelEnd::INTERRUPTED.get(), 0, "DUEL_INTERRUPTED is 0");
    assert_eq!(DuelEnd::WON.get(), 1, "DUEL_WON is 1");
    assert_eq!(DuelEnd::FLED.get(), 2, "DUEL_FLED is 2");
}

/// `QuestShareMessages`, 0 through 8 in the header's own order.
#[test]
fn the_quest_push_values() {
    for (name, result, want) in [
        ("SHARING_QUEST", QuestPushResult::SHARING_QUEST, 0),
        ("CANT_TAKE_QUEST", QuestPushResult::CANT_TAKE_QUEST, 1),
        ("ACCEPT_QUEST", QuestPushResult::ACCEPT_QUEST, 2),
        ("DECLINE_QUEST", QuestPushResult::DECLINE_QUEST, 3),
        ("TOO_FAR", QuestPushResult::TOO_FAR, 4),
        ("BUSY", QuestPushResult::BUSY, 5),
        ("LOG_FULL", QuestPushResult::LOG_FULL, 6),
        ("HAVE_QUEST", QuestPushResult::HAVE_QUEST, 7),
        ("FINISH_QUEST", QuestPushResult::FINISH_QUEST, 8),
    ] {
        assert_eq!(result.get(), want, "QUEST_PARTY_MSG_{name} is {want}");
    }
}
