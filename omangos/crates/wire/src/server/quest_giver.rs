//! The questgiver panels: the floating `!`/`?` status, the greeting menu, the collection panel,
//! the reward offer, and the turn-in result.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_QUESTGIVER_STATUS_QUERY` `0x182` | in | `u64` giver guid |
//! | `SMSG_QUESTGIVER_STATUS` `0x183` | out | `u64` giver guid + `u32` dialog status |
//! | `CMSG_QUESTGIVER_HELLO` `0x184` | in | `u64` giver guid |
//! | `SMSG_QUESTGIVER_QUEST_LIST` `0x185` | out | see [`quest_list`] |
//! | `CMSG_QUESTGIVER_QUERY_QUEST` `0x186` | in | `u64` guid + `u32` quest |
//! | `SMSG_QUESTGIVER_QUEST_DETAILS` `0x188` | out | see [`quest_details`] |
//! | `CMSG_QUESTGIVER_ACCEPT_QUEST` `0x189` | in | `u64` guid + `u32` quest |
//! | `CMSG_QUESTGIVER_COMPLETE_QUEST` `0x18A` | in | `u64` guid + `u32` quest |
//! | `SMSG_QUESTGIVER_REQUEST_ITEMS` `0x18B` | out | see [`request_items`] |
//! | `CMSG_QUESTGIVER_REQUEST_REWARD` `0x18C` | in | `u64` guid + `u32` quest |
//! | `SMSG_QUESTGIVER_OFFER_REWARD` `0x18D` | out | see [`offer_reward`] |
//! | `CMSG_QUESTGIVER_CHOOSE_REWARD` `0x18E` | in | `u64` guid + `u32` quest + `u32` choice |
//! | `SMSG_QUESTGIVER_QUEST_COMPLETE` `0x191` | out | see [`quest_complete`] |
//!
//! ## Four counted lists, and an off-by-one shifts every later row
//!
//! [`quest_list`], [`quest_details`], [`request_items`], [`offer_reward`] and [`quest_complete`]
//! each write a count
//! and then that many rows, and three of them carry a **variable-length cstring inside the row**.
//! Nothing downstream can resynchronise: a row too many or too few does not corrupt one field, it
//! slides the rest of the packet. That is why every list test here pins at least two rows — a
//! single-row body sits at the same offsets under a right and a wrong loop.
//!
//! The counts also differ in width between packets that otherwise look alike: the quest menu's
//! count is a **`u8`** (`data << uint8(mQuestMenu.MenuItemCount())`), while every item list is a
//! `u32`.
//!
//! ## The dialog status and the quest icon are `u32`s, not a closed set
//!
//! `SendQuestGiverStatus` takes a `uint8 questStatus` and writes it as `uint32` with no check, and
//! the value that reaches it can come from a script: `HandleQuestgiverStatusQueryOpcode` calls
//! `sScriptDevAIMgr.GetDialogStatus(...)` first and only falls back to the built-in
//! `getDialogStatus` when the script answered `DIALOG_STATUS_UNDEFINED` (100). A closed enum here
//! turns a script returning anything else into a **dropped packet** — no icon over the NPC's head
//! at all, which looks exactly like a questgiver with nothing to offer. The same `u32` is the
//! per-row `icon` on [`quest_list`].
//!
//! ## `RewSpell` vs `RewSpellCast`, and where benilla disagrees
//!
//! [`offer_reward`] ends `money`, `reward_spell`, `reward_spell_cast` — three `uint32`s, per
//! `SendQuestGiverOfferReward` (:502-505). benilla's parser reads the same three words as `money`,
//! `quest_flags`, `reward_spell`, following vmangos. Nothing desyncs (both are 12 bytes) but the
//! middle word means different things; CMaNGOS wins here per `crates/wire/FORK.md`, where the
//! divergence is recorded.

use std::io;

use crate::opcodes::{
    SMSG_QUESTGIVER_OFFER_REWARD, SMSG_QUESTGIVER_QUEST_COMPLETE, SMSG_QUESTGIVER_QUEST_DETAILS,
    SMSG_QUESTGIVER_QUEST_LIST, SMSG_QUESTGIVER_REQUEST_ITEMS, SMSG_QUESTGIVER_STATUS,
    ServerOpcode,
};
use crate::primitives::{read_u32_le, read_u64_le};

/// One row of the greeting panel's quest menu.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestList`
/// (:323-326).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestMenuRow {
    /// The quest id.
    pub quest_id: u32,
    /// The row's icon — a `DIALOG_STATUS_*` value written as a plain `uint32`.
    pub icon: u32,
    /// The quest's display level. A plain `uint32`: `GetQuestLevel()` is a `uint32` and the
    /// reference never narrows it.
    pub level: u32,
    /// The row label.
    pub title: String,
}

/// One `{item, count, display id}` triple — the row shape shared by the reward choices, the fixed
/// rewards, and the required items.
///
/// The display id is `0` when the server has no template for the item, which the reference writes
/// explicitly rather than skipping the row.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverOfferReward`
/// (:480-486) and `PlayerMenu::SendQuestGiverRequestItems` (:566-572).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestItemRow {
    /// The item entry.
    pub item: u32,
    /// How many.
    pub count: u32,
    /// `ItemDisplayInfo.dbc` id, or `0` when the item has no template.
    pub display_id: u32,
}

/// One `{delay, emote}` pair on the reward panel.
///
/// **Delay first.** `SMSG_QUESTGIVER_QUEST_DETAILS` writes the same two words the other way round
/// (`emote` then `delay`), so a shared helper across the two panels is a bug waiting to happen.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverOfferReward`
/// (:469-470).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestEmote {
    /// Milliseconds before the emote plays.
    pub delay: u32,
    /// The emote id.
    pub emote: u32,
}

/// One `{emote, delay}` pair on the accept dialog.
///
/// **Emote first**, the opposite of [`QuestEmote`] on the reward panel. The two are separate
/// types for exactly that reason: the same two words in the other order is a well-formed packet
/// that plays the wrong animation after the wrong pause, and nothing about the length says so.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestDetails`
/// (:422-423) — `data << uint32(pQuest->DetailsEmote[i]); data << uint32(pQuest->DetailsEmoteDelay[i]);`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestDetailsEmote {
    /// The emote id.
    pub emote: u32,
    /// Milliseconds between emotes.
    pub delay: u32,
}

/// One `{item, count}` pair on the turn-in result. **No display id** — the client already has it
/// from the reward panel.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestReward` (:13868-13871).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestRewardRow {
    /// The item entry, `0` for an empty reward slot (which the reference still writes as a zero
    /// pair rather than skipping).
    pub item: u32,
    /// How many.
    pub count: u32,
}

/// Builds `SMSG_QUESTGIVER_STATUS` — the `!`/`?` over the giver's head.
///
/// `status` is a plain `uint32`. The reference's parameter is a `uint8` that a ScriptDev/Eluna
/// hook may set to any value, and it is written without a range check; modelling it as a closed
/// enum turns an unrecognised value into a dropped packet and therefore no icon at all.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverStatus`
/// (:336-338) — `WorldPacket data(SMSG_QUESTGIVER_STATUS, 12); data << ObjectGuid(npcGUID);
/// data << uint32(questStatus);`
#[must_use]
pub fn questgiver_status(giver: u64, status: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&giver.to_le_bytes());
    body.extend_from_slice(&status.to_le_bytes());
    (SMSG_QUESTGIVER_STATUS, body)
}

/// Builds `SMSG_QUESTGIVER_QUEST_LIST` — the greeting frame with its menu of quests.
///
/// The row count is a **`u8`**, unlike every item list in this family. Rows past 255 cannot be
/// expressed and are dropped rather than silently wrapping the count, which would slide the whole
/// tail; upstream cannot hit that because a questgiver's menu is bounded far below it.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestList`
/// (:303-329) — guid, `Title`, `uint32 eEmote._Delay`, `uint32 eEmote._Emote`, `uint8` count,
/// then per row `uint32 questID`, `uint32 qmi.m_qIcon`, `uint32 GetQuestLevel()`, `title`.
#[must_use]
pub fn quest_list(
    giver: u64,
    greeting: &str,
    emote_delay: u32,
    emote: u32,
    rows: &[QuestMenuRow],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.extend_from_slice(&giver.to_le_bytes());
    push_cstring(&mut body, greeting);
    body.extend_from_slice(&emote_delay.to_le_bytes());
    body.extend_from_slice(&emote.to_le_bytes());
    let count = u8::try_from(rows.len()).unwrap_or(u8::MAX);
    body.push(count);
    for row in rows.iter().take(usize::from(count)) {
        body.extend_from_slice(&row.quest_id.to_le_bytes());
        body.extend_from_slice(&row.icon.to_le_bytes());
        body.extend_from_slice(&row.level.to_le_bytes());
        push_cstring(&mut body, &row.title);
    }
    (SMSG_QUESTGIVER_QUEST_LIST, body)
}

/// The `SMSG_QUESTGIVER_REQUEST_ITEMS` body, field for field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestItems<'a> {
    /// The questgiver's guid.
    pub giver: u64,
    /// The quest id.
    pub quest_id: u32,
    /// The panel title.
    pub title: &'a str,
    /// The "bring me these" text. The reference skips this packet entirely when it is empty and
    /// jumps to the reward panel, so a body built here always has one.
    pub request_items_text: &'a str,
    /// Milliseconds before the emote plays — the COMPLETE pair when `completable`, the INCOMPLETE
    /// pair otherwise. Written as a signed `int32`, which is why this is an `i32`.
    pub emote_delay: i32,
    /// The emote id, from the same pair as `emote_delay`.
    pub emote: u32,
    /// The reference's `CloseOnCancel` word, commented "auto finish".
    pub close_on_cancel: bool,
    /// Money the quest CHARGES, already made positive. The reference clamps it here
    /// (`GetRewOrReqMoney() < 0 ? -GetRewOrReqMoney() : 0`) — a quest that *pays* sends `0` on
    /// this panel, unlike the reward panel, which keeps the sign.
    pub required_money: u32,
    /// The items to hand in.
    pub required_items: &'a [QuestItemRow],
    /// Whether the Continue button lights up. Rides the second of four flag words.
    pub completable: bool,
}

/// Builds `SMSG_QUESTGIVER_REQUEST_ITEMS` — the collection panel.
///
/// The four trailing flag words are constants in the reference (`0x02`, `completable ? 0x03 : 0`,
/// `0x04`, `0x08`) and the client ANDs them to decide whether Continue is live, so the second word
/// is the ONLY place completability reaches the client.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverRequestItems`
/// (:538-583).
#[must_use]
pub fn request_items(panel: &RequestItems<'_>) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.extend_from_slice(&panel.giver.to_le_bytes());
    body.extend_from_slice(&panel.quest_id.to_le_bytes());
    push_cstring(&mut body, panel.title);
    push_cstring(&mut body, panel.request_items_text);
    body.extend_from_slice(&panel.emote_delay.to_le_bytes());
    body.extend_from_slice(&panel.emote.to_le_bytes());
    body.extend_from_slice(&u32::from(panel.close_on_cancel).to_le_bytes());
    body.extend_from_slice(&panel.required_money.to_le_bytes());
    push_item_rows(&mut body, panel.required_items);
    body.extend_from_slice(&0x02_u32.to_le_bytes());
    body.extend_from_slice(&if panel.completable { 0x03_u32 } else { 0x00 }.to_le_bytes());
    body.extend_from_slice(&0x04_u32.to_le_bytes());
    body.extend_from_slice(&0x08_u32.to_le_bytes());
    (SMSG_QUESTGIVER_REQUEST_ITEMS, body)
}

/// The `SMSG_QUESTGIVER_OFFER_REWARD` body, field for field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferReward<'a> {
    /// The questgiver's guid.
    pub giver: u64,
    /// The quest id.
    pub quest_id: u32,
    /// The panel title.
    pub title: &'a str,
    /// The turn-in text.
    pub offer_reward_text: &'a str,
    /// The reference's `EnableNext` word, commented "Auto Finish".
    pub enable_next: bool,
    /// The `{delay, emote}` pairs, already truncated at the first empty slot by the caller — the
    /// reference's `EmoteCount` loop `break`s on a zero emote, so a hole ends the list rather
    /// than riding out as a zero pair.
    pub emotes: &'a [QuestEmote],
    /// The rewards the player picks between.
    pub choice_rewards: &'a [QuestItemRow],
    /// The rewards granted regardless.
    pub item_rewards: &'a [QuestItemRow],
    /// `GetRewOrReqMoney()` reinterpreted as `uint32` — the sign is KEPT here, unlike
    /// [`RequestItems::required_money`], so a quest that charges shows its price.
    pub money: u32,
    /// The spell whose icon the panel shows.
    pub reward_spell: u32,
    /// The spell actually cast at turn-in; wins over `reward_spell` when non-zero.
    pub reward_spell_cast: u32,
}

/// The `SMSG_QUESTGIVER_QUEST_DETAILS` accept dialog.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestDetails`
/// (:344-431).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestDetails<'a> {
    /// The questgiver's guid.
    pub giver: u64,
    /// The quest id.
    pub quest_id: u32,
    /// The panel title.
    pub title: &'a str,
    /// The quest description.
    pub details: &'a str,
    /// The objectives text.
    pub objectives: &'a str,
    /// The reference's `ActivateAccept` word: `1` puts the Accept button up. Every caller upstream
    /// passes `true`; the parameter exists because the packet does.
    pub activate_accept: bool,
    /// `QUEST_FLAGS_HIDDEN_REWARDS`. When set the reference writes three zero words in place of
    /// the two reward lists and the money — which is the same bytes as two empty lists and no
    /// money, but it is a branch in the reference and it is one here too.
    pub hidden_rewards: bool,
    /// The rewards the player picks between.
    pub choice_rewards: &'a [QuestItemRow],
    /// The rewards granted regardless.
    pub item_rewards: &'a [QuestItemRow],
    /// `GetRewOrReqMoney()` reinterpreted as `uint32`, sign kept.
    pub money: u32,
    /// The spell whose icon the panel shows. Written OUTSIDE the hidden-rewards branch, so a
    /// hidden-reward quest still advertises its spell.
    pub reward_spell: u32,
    /// The `{emote, delay}` pairs the giver plays while the dialog is open. Note the ordering
    /// within the pair, and see [`QuestDetailsEmote`].
    pub details_emotes: &'a [QuestDetailsEmote],
}

/// Builds `SMSG_QUESTGIVER_QUEST_DETAILS` — the accept dialog.
///
/// Three things about this body are easy to get wrong and are each pinned by a test below. The
/// reward spell is written **after** the hidden-rewards branch closes, so it is present either
/// way. The emote pairs are `{emote, delay}`, the reverse of [`offer_reward`]'s. And the emote
/// count is the caller's list length — the reference's `GetDetailsEmoteCount()` is
/// *last non-zero index + 1*, not the run before the first zero, so a `[0, 5, 0, 0]` row is TWO
/// pairs and the first of them is a zero emote. That rule belongs to the caller, which owns the
/// four-slot array; this writes what it is given.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestDetails`
/// (:365-426).
#[must_use]
pub fn quest_details(panel: &QuestDetails<'_>) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.extend_from_slice(&panel.giver.to_le_bytes());
    body.extend_from_slice(&panel.quest_id.to_le_bytes());
    push_cstring(&mut body, panel.title);
    push_cstring(&mut body, panel.details);
    push_cstring(&mut body, panel.objectives);
    body.extend_from_slice(&u32::from(panel.activate_accept).to_le_bytes());
    if panel.hidden_rewards {
        // `data << uint32(0); data << uint32(0); data << uint32(0);` — chosen items, items, money.
        body.extend_from_slice(&[0; 12]);
    } else {
        push_item_rows(&mut body, panel.choice_rewards);
        push_item_rows(&mut body, panel.item_rewards);
        body.extend_from_slice(&panel.money.to_le_bytes());
    }
    body.extend_from_slice(&panel.reward_spell.to_le_bytes());
    push_u32_count(&mut body, panel.details_emotes.len());
    for pair in panel.details_emotes {
        body.extend_from_slice(&pair.emote.to_le_bytes());
        body.extend_from_slice(&pair.delay.to_le_bytes());
    }
    (SMSG_QUESTGIVER_QUEST_DETAILS, body)
}

/// Builds `SMSG_QUESTGIVER_OFFER_REWARD` — the reward panel.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverOfferReward`
/// (:451-505).
#[must_use]
pub fn offer_reward(panel: &OfferReward<'_>) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.extend_from_slice(&panel.giver.to_le_bytes());
    body.extend_from_slice(&panel.quest_id.to_le_bytes());
    push_cstring(&mut body, panel.title);
    push_cstring(&mut body, panel.offer_reward_text);
    body.extend_from_slice(&u32::from(panel.enable_next).to_le_bytes());
    push_u32_count(&mut body, panel.emotes.len());
    for pair in panel.emotes {
        body.extend_from_slice(&pair.delay.to_le_bytes());
        body.extend_from_slice(&pair.emote.to_le_bytes());
    }
    push_item_rows(&mut body, panel.choice_rewards);
    push_item_rows(&mut body, panel.item_rewards);
    body.extend_from_slice(&panel.money.to_le_bytes());
    body.extend_from_slice(&panel.reward_spell.to_le_bytes());
    body.extend_from_slice(&panel.reward_spell_cast.to_le_bytes());
    (SMSG_QUESTGIVER_OFFER_REWARD, body)
}

/// Builds `SMSG_QUESTGIVER_QUEST_COMPLETE` — the "quest complete" window with what was granted.
///
/// The second word is the literal `0x03` the reference writes and never explains. `money` is the
/// reward money reinterpreted as `uint32`, sign kept.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestReward` (:13852-13872) —
/// `data << uint32(questid); data << uint32(0x03);` then the XP/money pair, `uint32
/// GetRewItemsCount()`, then per slot `RewItemId[i] << RewItemCount[i]` (or a zero pair).
#[must_use]
pub fn quest_complete(
    quest_id: u32,
    experience: u32,
    money: u32,
    rewards: &[QuestRewardRow],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(20 + rewards.len() * 8);
    body.extend_from_slice(&quest_id.to_le_bytes());
    body.extend_from_slice(&0x03_u32.to_le_bytes());
    body.extend_from_slice(&experience.to_le_bytes());
    body.extend_from_slice(&money.to_le_bytes());
    push_u32_count(&mut body, rewards.len());
    for row in rewards {
        body.extend_from_slice(&row.item.to_le_bytes());
        body.extend_from_slice(&row.count.to_le_bytes());
    }
    (SMSG_QUESTGIVER_QUEST_COMPLETE, body)
}

/// Parses the bare-guid bodies of `CMSG_QUESTGIVER_STATUS_QUERY` and `CMSG_QUESTGIVER_HELLO`.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp
/// `WorldSession::HandleQuestgiverStatusQueryOpcode` (:40-41) and
/// `WorldSession::HandleQuestgiverHelloOpcode` (:92-93) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_quest_giver(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses the `{guid, quest}` bodies of `CMSG_QUESTGIVER_QUERY_QUEST`,
/// `CMSG_QUESTGIVER_ACCEPT_QUEST`, `CMSG_QUESTGIVER_COMPLETE_QUEST` and
/// `CMSG_QUESTGIVER_REQUEST_REWARD`. **Guid first**, then the quest id.
///
/// The quest id is a plain `uint32`: the reference resolves it against the giver's own quest
/// relations after the read and silently drops the request when it does not match, so an id this
/// server has never heard of is a handler decision, not a parse failure.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp
/// `WorldSession::HandleQuestgiverQueryQuestOpcode` (:201-203),
/// `WorldSession::HandleQuestgiverAcceptQuestOpcode` (:117-119),
/// `WorldSession::HandleQuestgiverCompleteQuest` (:494-496) and
/// `WorldSession::HandleQuestgiverRequestRewardOpcode` (:387-389) — `ObjectGuid guid; uint32
/// quest; recv_data >> guid >> quest;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_quest_giver_quest(body: &[u8]) -> io::Result<(u64, u32)> {
    let mut r = body;
    let giver = read_u64_le(&mut r)?;
    let quest = read_u32_le(&mut r)?;
    Ok((giver, quest))
}

/// Parses `CMSG_QUESTGIVER_CHOOSE_REWARD`: guid, quest, and which reward slot was clicked.
///
/// The choice is a plain `uint32`. The reference range-checks it in the handler
/// (`if (reward >= QUEST_REWARD_CHOICES_COUNT) { sLog.outError(… probably packet hacking); return; }`)
/// — a LOG and a dropped request, one field deep, which is a different and much better outcome
/// than failing the frame.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp
/// `WorldSession::HandleQuestgiverChooseRewardOpcode` (:347-349) — `uint32 quest, reward;
/// ObjectGuid guid; recv_data >> guid >> quest >> reward;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes it must carry.
pub fn read_choose_reward(body: &[u8]) -> io::Result<(u64, u32, u32)> {
    let mut r = body;
    let giver = read_u64_le(&mut r)?;
    let quest = read_u32_le(&mut r)?;
    let reward = read_u32_le(&mut r)?;
    Ok((giver, quest, reward))
}

/// Writes a `u32` count followed by that many `{item, count, display id}` triples.
fn push_item_rows(body: &mut Vec<u8>, rows: &[QuestItemRow]) {
    push_u32_count(body, rows.len());
    for row in rows {
        body.extend_from_slice(&row.item.to_le_bytes());
        body.extend_from_slice(&row.count.to_le_bytes());
        body.extend_from_slice(&row.display_id.to_le_bytes());
    }
}

/// Writes a list length as the `u32` the reference writes. Saturating rather than wrapping: a
/// wrapped count would slide every byte after it, which is the one failure mode a counted list
/// must not have.
fn push_u32_count(body: &mut Vec<u8>, len: usize) {
    body.extend_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes());
}

fn push_cstring(body: &mut Vec<u8>, s: &str) {
    body.extend_from_slice(s.as_bytes());
    body.push(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The accept dialog, byte for byte, with rewards shown and one emote. Written out by hand
    /// from the reference's `<<` sequence rather than assembled through the builder.
    #[test]
    fn the_accept_dialog_writes_its_fields_in_the_reference_order() {
        // Arrange
        let mut expected = 0x2A_u64.to_le_bytes().to_vec();
        expected.extend_from_slice(&7_u32.to_le_bytes()); // quest id
        expected.extend_from_slice(b"T\0"); // Title
        expected.extend_from_slice(b"D\0"); // Details
        expected.extend_from_slice(b"O\0"); // Objectives
        expected.extend_from_slice(&1_u32.to_le_bytes()); // ActivateAccept
        expected.extend_from_slice(&1_u32.to_le_bytes()); // rewChoiceItemCount
        expected.extend_from_slice(&11_u32.to_le_bytes()); // RewChoiceItemId[0]
        expected.extend_from_slice(&2_u32.to_le_bytes()); // RewChoiceItemCount[0]
        expected.extend_from_slice(&33_u32.to_le_bytes()); // DisplayInfoID
        expected.extend_from_slice(&0_u32.to_le_bytes()); // rewItemCount
        expected.extend_from_slice(&500_u32.to_le_bytes()); // GetRewOrReqMoney
        expected.extend_from_slice(&99_u32.to_le_bytes()); // GetRewSpell
        expected.extend_from_slice(&1_u32.to_le_bytes()); // detailsEmotesCount
        expected.extend_from_slice(&4_u32.to_le_bytes()); // DetailsEmote[0]
        expected.extend_from_slice(&1000_u32.to_le_bytes()); // DetailsEmoteDelay[0]

        // Act
        let (opcode, body) = quest_details(&QuestDetails {
            giver: 0x2A,
            quest_id: 7,
            title: "T",
            details: "D",
            objectives: "O",
            activate_accept: true,
            hidden_rewards: false,
            choice_rewards: &[QuestItemRow {
                item: 11,
                count: 2,
                display_id: 33,
            }],
            item_rewards: &[],
            money: 500,
            reward_spell: 99,
            details_emotes: &[QuestDetailsEmote {
                emote: 4,
                delay: 1_000,
            }],
        });

        // Assert
        assert_eq!(opcode, SMSG_QUESTGIVER_QUEST_DETAILS);
        assert_eq!(body, expected);
    }

    /// `QUEST_FLAGS_HIDDEN_REWARDS` replaces the two lists and the money with three zero words —
    /// and the reward spell still follows, because the reference writes it after the branch
    /// closes. A builder that folded the spell into the branch would drop it here.
    #[test]
    fn hidden_rewards_zero_three_words_and_keep_the_reward_spell() {
        // Arrange
        let hidden = QuestDetails {
            giver: 1,
            quest_id: 7,
            title: "",
            details: "",
            objectives: "",
            activate_accept: true,
            hidden_rewards: true,
            // Deliberately non-empty: the branch must ignore them, not write them.
            choice_rewards: &[QuestItemRow {
                item: 11,
                count: 2,
                display_id: 33,
            }],
            item_rewards: &[],
            money: 500,
            reward_spell: 99,
            details_emotes: &[],
        };

        // Act
        let (_, body) = quest_details(&hidden);

        // Assert: guid + quest + three terminators + accept, then 3 zero words, then the spell.
        let head = 8 + 4 + 3 + 4;
        assert_eq!(body.get(head..head + 12), Some(&[0_u8; 12][..]));
        assert_eq!(
            body.get(head + 12..head + 16),
            Some(&99_u32.to_le_bytes()[..]),
            "GetRewSpell survives the hidden branch",
        );
        assert_eq!(body.len(), head + 16 + 4, "and then the zero emote count");
    }

    /// The accept dialog's emote pair is `{emote, delay}` and the reward panel's is
    /// `{delay, emote}`. Built from the same two numbers, the two packets must disagree — a shared
    /// helper across the panels would make them agree and neither length would give it away.
    #[test]
    fn the_two_panels_order_their_emote_pairs_oppositely() {
        // Arrange / Act
        let (_, details) = quest_details(&QuestDetails {
            giver: 1,
            quest_id: 1,
            title: "",
            details: "",
            objectives: "",
            activate_accept: true,
            hidden_rewards: true,
            choice_rewards: &[],
            item_rewards: &[],
            money: 0,
            reward_spell: 0,
            details_emotes: &[QuestDetailsEmote {
                emote: 4,
                delay: 1_000,
            }],
        });

        // Assert: emote first here.
        let tail = details.len() - 8;
        assert_eq!(details.get(tail..tail + 4), Some(&4_u32.to_le_bytes()[..]));
        assert_eq!(
            details.get(tail + 4..),
            Some(&1_000_u32.to_le_bytes()[..]),
            "delay second",
        );
        // And delay first on the reward panel, from the same pair of numbers.
        let (_, reward) = offer_reward(&OfferReward {
            giver: 1,
            quest_id: 1,
            title: "",
            offer_reward_text: "",
            enable_next: true,
            emotes: &[QuestEmote {
                delay: 1_000,
                emote: 4,
            }],
            choice_rewards: &[],
            item_rewards: &[],
            money: 0,
            reward_spell: 0,
            reward_spell_cast: 0,
        });
        // guid + quest + two empty cstrings + EnableNext + EmoteCount.
        let reward_pair = 8 + 4 + 1 + 1 + 4 + 4;
        assert_eq!(
            reward.get(reward_pair..reward_pair + 4),
            Some(&1_000_u32.to_le_bytes()[..]),
            "delay first there",
        );
    }

    /// Two emote pairs, so a loop that writes one row too many or too few is caught: a single-row
    /// body sits at the same offsets under either.
    #[test]
    fn two_details_emotes_are_four_words_after_the_count() {
        // Arrange / Act
        let (_, body) = quest_details(&QuestDetails {
            giver: 1,
            quest_id: 1,
            title: "",
            details: "",
            objectives: "",
            activate_accept: false,
            hidden_rewards: true,
            choice_rewards: &[],
            item_rewards: &[],
            money: 0,
            reward_spell: 0,
            details_emotes: &[
                QuestDetailsEmote { emote: 0, delay: 0 },
                QuestDetailsEmote {
                    emote: 5,
                    delay: 250,
                },
            ],
        });

        // Assert: the leading zero pair is written, not skipped — the reference's count is the
        // last non-zero index plus one, so a hole rides out as a zero pair.
        let count_at = body.len() - 4 - 16;
        assert_eq!(
            body.get(count_at..count_at + 4),
            Some(&2_u32.to_le_bytes()[..])
        );
        assert_eq!(body.get(count_at + 4..count_at + 12), Some(&[0_u8; 8][..]));
        assert_eq!(
            body.get(count_at + 12..count_at + 16),
            Some(&5_u32.to_le_bytes()[..]),
        );
    }

    /// Guid then status, 12 bytes, and the status is a full word — the reference reserves exactly
    /// 12 and writes `uint32(questStatus)` from a `uint8` parameter.
    #[test]
    fn the_status_is_a_guid_then_a_full_status_word() {
        // Arrange / Act: DIALOG_STATUS_AVAILABLE (5).
        let (opcode, body) = questgiver_status(0xF130_0000_0001_2345, 5);

        // Assert
        assert_eq!(opcode, SMSG_QUESTGIVER_STATUS);
        assert_eq!(body.len(), 12);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&5_u32.to_le_bytes()[..]));
    }

    /// A status outside the eight the client draws still rides out. The typed model had a closed
    /// `QuestGiverStatus`, and this port's `try_from(...) else { return }` dropped the whole
    /// packet — no icon over the NPC at all, which reads as a questgiver with nothing to offer.
    #[test]
    fn an_unrecognised_dialog_status_is_still_sent() {
        // Arrange / Act: what a script hook could return.
        let (_, body) = questgiver_status(1, 200);

        // Assert
        assert_eq!(body.get(8..12), Some(&200_u32.to_le_bytes()[..]));
    }

    /// The greeting frame, with **two** menu rows. Each row carries a cstring, so a single-row
    /// test cannot tell a right loop from one that writes a fixed number of rows or drops the
    /// title — the second row's offset is what proves the first row's length.
    #[test]
    fn a_quest_menu_writes_a_u8_count_then_each_row_in_order() {
        // Arrange
        let rows = vec![
            QuestMenuRow {
                quest_id: 7,
                icon: 2,
                level: 10,
                title: "Ok".to_owned(),
            },
            QuestMenuRow {
                quest_id: 9,
                icon: 4,
                level: 12,
                title: "Go".to_owned(),
            },
        ];

        // Act
        let (opcode, body) = quest_list(0x2A, "Hi", 1, 3, &rows);

        // Assert: transcribed from the reference's `<<` sequence.
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(b"Hi\0");
        expected.extend_from_slice(&1_u32.to_le_bytes());
        expected.extend_from_slice(&3_u32.to_le_bytes());
        expected.push(2); // the count is a u8 here, not a u32
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&10_u32.to_le_bytes());
        expected.extend_from_slice(b"Ok\0");
        expected.extend_from_slice(&9_u32.to_le_bytes());
        expected.extend_from_slice(&4_u32.to_le_bytes());
        expected.extend_from_slice(&12_u32.to_le_bytes());
        expected.extend_from_slice(b"Go\0");
        assert_eq!(opcode, SMSG_QUESTGIVER_QUEST_LIST);
        assert_eq!(body, expected);
    }

    /// benilla's parser, written independently from vmangos, reads back what this builder wrote —
    /// including the `u8` count and the per-row `u32` icon it calls out as a trap.
    #[test]
    fn a_quest_menu_round_trips_through_benillas_reader() {
        // Arrange
        let rows = vec![
            QuestMenuRow {
                quest_id: 7,
                icon: 2,
                level: 10,
                title: "First".to_owned(),
            },
            QuestMenuRow {
                quest_id: 9,
                icon: 4,
                level: 12,
                title: "Second".to_owned(),
            },
        ];
        let (_, body) = quest_list(0x2A, "Greetings", 1, 3, &rows);

        // Act
        let parsed = crate::messages::parse_server(SMSG_QUESTGIVER_QUEST_LIST.get(), &body)
            .expect("benilla reads the reference layout");
        let crate::messages::ServerPacket::QuestGiverQuestList(read) = parsed else {
            panic!("expected a QuestGiverQuestList");
        };

        // Assert
        assert_eq!(read.npc, 0x2A);
        assert_eq!(read.greeting, "Greetings");
        assert_eq!(read.emote_delay, 1);
        assert_eq!(read.emote, 3);
        assert_eq!(read.quests.len(), 2);
        assert_eq!(read.quests.get(1).map(|q| q.quest_id), Some(9));
        assert_eq!(read.quests.get(1).map(|q| q.level), Some(12));
        assert_eq!(read.quests.get(1).map(|q| q.title.as_str()), Some("Second"));
    }

    /// The collection panel with **two** required items, so the second triple's offset pins the
    /// first one's width, plus the four trailing flag words the client ANDs.
    #[test]
    fn the_collection_panel_matches_the_reference_sequence() {
        // Arrange
        let items = [
            QuestItemRow {
                item: 100,
                count: 2,
                display_id: 500,
            },
            QuestItemRow {
                item: 101,
                count: 3,
                display_id: 0,
            },
        ];
        let panel = RequestItems {
            giver: 0x2A,
            quest_id: 7,
            title: "T",
            request_items_text: "R",
            emote_delay: -1,
            emote: 6,
            close_on_cancel: true,
            required_money: 250,
            required_items: &items,
            completable: true,
        };

        // Act
        let (opcode, body) = request_items(&panel);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.extend_from_slice(b"T\0");
        expected.extend_from_slice(b"R\0");
        expected.extend_from_slice(&(-1_i32).to_le_bytes());
        expected.extend_from_slice(&6_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes()); // CloseOnCancel
        expected.extend_from_slice(&250_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes()); // the item count IS a u32 here
        expected.extend_from_slice(&100_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&500_u32.to_le_bytes());
        expected.extend_from_slice(&101_u32.to_le_bytes());
        expected.extend_from_slice(&3_u32.to_le_bytes());
        expected.extend_from_slice(&0_u32.to_le_bytes());
        for flag in [0x02_u32, 0x03, 0x04, 0x08] {
            expected.extend_from_slice(&flag.to_le_bytes());
        }
        assert_eq!(opcode, SMSG_QUESTGIVER_REQUEST_ITEMS);
        assert_eq!(body, expected);
    }

    /// The second flag word is the only completability signal on this wire, so an incomplete
    /// panel differs from a complete one in exactly four bytes.
    #[test]
    fn an_incomplete_panel_differs_only_in_the_second_flag_word() {
        // Arrange
        let panel = |completable| RequestItems {
            giver: 0x2A,
            quest_id: 7,
            title: "T",
            request_items_text: "R",
            emote_delay: 0,
            emote: 0,
            close_on_cancel: false,
            required_money: 0,
            required_items: &[],
            completable,
        };

        // Act
        let (_, complete) = request_items(&panel(true));
        let (_, incomplete) = request_items(&panel(false));

        // Assert
        assert_eq!(complete.len(), incomplete.len());
        let at = complete.len() - 12;
        assert_eq!(complete.get(at..at + 4), Some(&0x03_u32.to_le_bytes()[..]));
        assert_eq!(incomplete.get(at..at + 4), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(
            complete.get(..at),
            incomplete.get(..at),
            "nothing else moves"
        );
    }

    /// The reward panel, with two emote pairs and two rewards in each of the two item blocks, so
    /// each list's length is pinned by the offset of what follows it. The emote pair is
    /// **delay first** — the reverse of the details dialog.
    #[test]
    fn the_reward_panel_matches_the_reference_sequence() {
        // Arrange
        let choices = [
            QuestItemRow {
                item: 10,
                count: 1,
                display_id: 11,
            },
            QuestItemRow {
                item: 20,
                count: 1,
                display_id: 21,
            },
        ];
        let fixed = [
            QuestItemRow {
                item: 30,
                count: 5,
                display_id: 31,
            },
            QuestItemRow {
                item: 40,
                count: 1,
                display_id: 0,
            },
        ];
        let emotes = [
            QuestEmote {
                delay: 1000,
                emote: 1,
            },
            QuestEmote {
                delay: 2000,
                emote: 2,
            },
        ];
        let panel = OfferReward {
            giver: 0x2A,
            quest_id: 7,
            title: "T",
            offer_reward_text: "O",
            enable_next: true,
            emotes: &emotes,
            choice_rewards: &choices,
            item_rewards: &fixed,
            money: 1234,
            reward_spell: 55,
            reward_spell_cast: 66,
        };

        // Act
        let (opcode, body) = offer_reward(&panel);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.extend_from_slice(b"T\0");
        expected.extend_from_slice(b"O\0");
        expected.extend_from_slice(&1_u32.to_le_bytes()); // EnableNext
        expected.extend_from_slice(&2_u32.to_le_bytes()); // EmoteCount
        expected.extend_from_slice(&1000_u32.to_le_bytes()); // delay FIRST
        expected.extend_from_slice(&1_u32.to_le_bytes());
        expected.extend_from_slice(&2000_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes()); // choice count
        for (item, count, display) in [(10_u32, 1_u32, 11_u32), (20, 1, 21)] {
            expected.extend_from_slice(&item.to_le_bytes());
            expected.extend_from_slice(&count.to_le_bytes());
            expected.extend_from_slice(&display.to_le_bytes());
        }
        expected.extend_from_slice(&2_u32.to_le_bytes()); // fixed reward count
        for (item, count, display) in [(30_u32, 5_u32, 31_u32), (40, 1, 0)] {
            expected.extend_from_slice(&item.to_le_bytes());
            expected.extend_from_slice(&count.to_le_bytes());
            expected.extend_from_slice(&display.to_le_bytes());
        }
        expected.extend_from_slice(&1234_u32.to_le_bytes());
        expected.extend_from_slice(&55_u32.to_le_bytes());
        expected.extend_from_slice(&66_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_QUESTGIVER_OFFER_REWARD);
        assert_eq!(body, expected);
    }

    /// A money-sink quest keeps its sign on the reward panel, where the collection panel clamps
    /// it to zero — the two panels genuinely disagree, and that is the reference's choice.
    #[test]
    fn the_reward_panel_keeps_a_negative_money_word() {
        // Arrange / Act: -100 copper, as `GetRewOrReqMoney()` reinterpreted.
        let panel = OfferReward {
            giver: 0,
            quest_id: 1,
            title: "",
            offer_reward_text: "",
            enable_next: false,
            emotes: &[],
            choice_rewards: &[],
            item_rewards: &[],
            money: (-100_i32).cast_unsigned(),
            reward_spell: 0,
            reward_spell_cast: 0,
        };
        let (_, body) = offer_reward(&panel);

        // Assert: the money word is 12 bytes from the end (money, spell, spell_cast).
        let at = body.len() - 12;
        assert_eq!(
            body.get(at..at + 4),
            Some(&0xFFFF_FF9C_u32.to_le_bytes()[..])
        );
    }

    /// The turn-in result: id, the literal `0x03`, xp, money, then `{item, count}` pairs with NO
    /// display id. Two rows again, so the pair width is pinned.
    #[test]
    fn the_turn_in_result_pairs_carry_no_display_id() {
        // Arrange / Act
        let (opcode, body) = quest_complete(
            7,
            450,
            1234,
            &[
                QuestRewardRow { item: 30, count: 5 },
                QuestRewardRow { item: 0, count: 0 },
            ],
        );

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.extend_from_slice(&3_u32.to_le_bytes());
        expected.extend_from_slice(&450_u32.to_le_bytes());
        expected.extend_from_slice(&1234_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&30_u32.to_le_bytes());
        expected.extend_from_slice(&5_u32.to_le_bytes());
        expected.extend_from_slice(&0_u32.to_le_bytes());
        expected.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_QUESTGIVER_QUEST_COMPLETE);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 20 + 2 * 8, "8 bytes a row, not 12");
    }

    /// The bare-guid requests read the body a client writes, cross-checked against benilla's
    /// builder.
    #[test]
    fn the_bare_guid_requests_read_one_guid() {
        // Arrange
        let body = crate::messages::questgiver_status_query(0xF130_0000_0001_2345);

        // Act / Assert
        assert_eq!(body.len(), 8);
        assert_eq!(
            read_quest_giver(&body).expect("a full guid"),
            0xF130_0000_0001_2345
        );
        assert!(read_quest_giver(&[0; 7]).is_err());
    }

    /// Guid FIRST, then the quest id — 12 bytes. Transposing the two would leave the packet the
    /// same length and every field wrong.
    #[test]
    fn the_guid_and_quest_requests_read_the_guid_first() {
        // Arrange
        let body = crate::messages::questgiver_accept_quest(0xF130_0000_0001_2345, 7);

        // Act / Assert
        assert_eq!(body.len(), 12);
        assert_eq!(
            read_quest_giver_quest(&body).expect("guid + quest"),
            (0xF130_0000_0001_2345, 7)
        );
        assert!(read_quest_giver_quest(&[0; 11]).is_err());
    }

    /// The reward choice adds a third word, and a value the reference will refuse still parses —
    /// `HandleQuestgiverChooseRewardOpcode` logs and returns on `reward >= QUEST_REWARD_CHOICES_COUNT`
    /// rather than failing the frame.
    #[test]
    fn a_reward_choice_reads_three_fields_and_does_not_range_check() {
        // Arrange
        let body = crate::messages::questgiver_choose_reward(0x2A, 7, 99);

        // Act / Assert
        assert_eq!(body.len(), 16);
        assert_eq!(
            read_choose_reward(&body).expect("guid + quest + reward"),
            (0x2A, 7, 99)
        );
        assert!(read_choose_reward(&[0; 15]).is_err());
    }
}
