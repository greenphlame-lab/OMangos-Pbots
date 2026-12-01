//! Quests: the static template store, eligibility rules, reward experience, and the quest-log
//! wire fields.
//!
//! upstream: classic/src/game/Quests/QuestDef.{h,cpp} and the `Player::*Quest*` family in
//! Entities/Player.cpp. Templates come from `vanilla.quest_template`; who starts/ends each quest
//! from `creature_questrelation`/`creature_involvedrelation` and their gameobject twins — all
//! static content loaded once and shared read-only across map tasks.

use std::collections::HashMap;

use db::PgPool;

/// The quest log holds at most this many quests. upstream: Player.h `MAX_QUEST_LOG_SIZE`.
pub const MAX_QUEST_LOG_SIZE: usize = 20;
/// Objective slots per quest (required creatures/gameobjects and items).
pub const QUEST_OBJECTIVES_COUNT: usize = 4;
/// `PLAYER_QUEST_LOG_1_1` (`UNIT_END` 188 + 0x0A); each slot is 3 fields: id, counts+state, timer.
pub const QUEST_LOG_BASE: u16 = 198;
/// Fields per quest-log slot. upstream: Player.h `MAX_QUEST_OFFSET`.
pub const QUEST_LOG_STRIDE: u16 = 3;

/// `quest_template.type` value marking a quest as a raid quest — one of the two markers
/// [`QuestTemplate::is_allowed_in_raid_cfg`] reads; the other is [`QUEST_FLAGS_RAID`].
/// upstream: classic/src/game/Quests/QuestDef.h `QUEST_TYPE_RAID`
pub const QUEST_TYPE_RAID: u32 = 62;

/// `questflags` bit marking a quest whose kill and cast credit still advance in a raid group — the
/// battleground quests of Alterac Valley and Arathi Basin among them. Upstream's header annotates it
/// "Not used currently" and `Quest::IsAllowedInRaid` never reads it; vMaNGOS does. See
/// `UPSTREAM_BUGS.md` (Battleground quests carrying `QUEST_FLAGS_RAID` get no credit in a raid).
/// upstream: classic/src/game/Quests/QuestDef.h `QUEST_FLAGS_RAID`
pub const QUEST_FLAGS_RAID: u32 = 0x0000_0040;

/// `questflags` bit suppressing the max-level money substitute paid in place of quest XP.
/// upstream: classic/src/game/Quests/QuestDef.h `QUEST_FLAGS_NO_MONEY_FROM_XP`
pub const QUEST_FLAGS_NO_MONEY_FROM_XP: u32 = 0x0000_0100;

/// The money word of a quest whose `RewOrReqMoney` column is `raw`: a reward (positive) scaled by
/// `Rate.Drop.Money`, truncating; a charge (negative) — and zero — passed through untouched, so
/// raising the money rate never raises what a quest costs. Every packet that shows a quest's money
/// writes this, reinterpreted as `uint32`, so a charge goes out as its two's complement.
///
/// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::GetRewOrReqMoney` (:211-217)
#[must_use]
pub fn rew_or_req_money(raw: i32, rate_drop_money: f32) -> i32 {
    if raw <= 0 {
        return raw;
    }
    // `loot::scale_money` is the same truncating `int32(x * rate)` the oracle writes here.
    i32::try_from(crate::loot::scale_money(
        raw.unsigned_abs(),
        rate_drop_money,
    ))
    .unwrap_or(i32::MAX)
}

/// The max-level money substitute of a quest whose `RewMoneyMaxLevel` column is `raw` and whose
/// flags are `flags`: zero when the quest carries [`QUEST_FLAGS_NO_MONEY_FROM_XP`].
///
/// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::GetRewMoneyMaxLevel` (:227-233)
#[must_use]
pub fn rew_money_max_level(raw: u32, flags: u32) -> u32 {
    if flags & QUEST_FLAGS_NO_MONEY_FROM_XP != 0 {
        return 0;
    }
    raw
}

/// `questflags` bit marking a **flag quest** — see [`QuestTemplate::is_flag_quest`].
/// upstream: classic/src/game/Quests/QuestDef.h `QUEST_FLAGS_AUTO_REWARDED`
pub const QUEST_FLAGS_AUTO_REWARDED: u32 = 0x0000_0400;

/// `questflags` bit marking a quest that fails when its owner dies. The header comments it "Quest
/// is failed on dying", but the fail is driven from spirit *release*, not from `SetDeathState` — a
/// player who is resurrected before releasing keeps the quest. Six 1.12 quests carry it: 647
/// `MacKreel`'s Moonshine, 1090 Gerenzo's Orders, 1651 The Tome of Valor, 1699 The Rethban
/// Gauntlet, 1719 The Affray, 7622 The Balance of Light and Shadow.
/// upstream: classic/src/game/Quests/QuestDef.h `QUEST_FLAGS_STAY_ALIVE`
pub const QUEST_FLAGS_STAY_ALIVE: u32 = 0x0000_0001;

/// `QuestStatus`. upstream: QuestDef.h.
pub mod status {
    /// Not on the quest.
    pub const NONE: u8 = 0;
    /// All objectives met; ready to turn in.
    pub const COMPLETE: u8 = 1;
    /// On the quest with objectives outstanding.
    pub const INCOMPLETE: u8 = 3;
    /// Failed (timer/required money); kept for completeness.
    pub const FAILED: u8 = 5;
}

/// `QuestGiverStatus` for the floating icon. upstream: QuestDef.h `DIALOG_STATUS_*`.
pub mod dialog {
    /// Nothing to show.
    pub const NONE: u8 = 0;
    /// Has quests the player cannot take yet (grey).
    pub const UNAVAILABLE: u8 = 1;
    /// Gossip only.
    pub const CHAT: u8 = 2;
    /// An active quest is not finished (grey question mark).
    pub const INCOMPLETE: u8 = 3;
    /// Repeatable turn-in (blue).
    pub const REWARD_REP: u8 = 4;
    /// Has quests to offer (yellow exclamation mark).
    pub const AVAILABLE: u8 = 5;
    /// Yellow turn-in marker.
    pub const REWARD2: u8 = 7;
}

/// One `quest_template` row, trimmed to the fields the protocol and rules read.
#[derive(Debug, Clone, Default)]
pub struct QuestTemplate {
    /// Quest id.
    pub entry: u32,
    /// `0` marks an auto-complete quest (no objectives dialog). upstream: `Quest::IsAutoComplete`.
    pub method: u32,
    /// The level the rewards are tuned for, as stored: `-1` (quest 9321) marks a quest at the
    /// player's own level. The wire carries it reinterpreted as a `uint32`; the level maths read
    /// it through [`level`](Self::level).
    /// upstream: classic/src/game/Quests/QuestDef.h `Quest::QuestLevel`
    pub quest_level: i32,
    /// Minimum level to take the quest.
    pub min_level: u8,
    /// Maximum level to take the quest, compared flat (`level > max_level` refuses). The column
    /// defaults to 255, which is what makes it inert — `0` is a real cap that admits nobody, not
    /// "unset". upstream: `SatisfyQuestLevel`.
    pub max_level: u8,
    /// Required skill line and minimum value to take the quest (`0` = none). upstream:
    /// `SatisfyQuestSkill`.
    pub required_skill: u16,
    /// Minimum value of `required_skill`.
    pub required_skill_value: u16,
    /// Reputation bound: standing with this faction must be ≥ `required_min_rep_value`
    /// (`0` = unused). upstream: `SatisfyQuestReputation`.
    pub required_min_rep_faction: u32,
    /// Minimum standing for `required_min_rep_faction`.
    pub required_min_rep_value: i32,
    /// Reputation bound: standing with this faction must be ≤ `required_max_rep_value`
    /// (`0` = unused). upstream: `SatisfyQuestReputation`.
    pub required_max_rep_faction: u32,
    /// Maximum standing for `required_max_rep_faction`.
    pub required_max_rep_value: i32,
    /// Reputation completion objective: standing with the faction must reach the value to complete
    /// (`0` faction = none). upstream: `CanCompleteQuest`'s rep-objective gate.
    pub rep_objective_faction: u32,
    /// Standing required by `rep_objective_faction`.
    pub rep_objective_value: i32,
    /// Exclusive group: a positive id means only one quest in the group may be taken/completed.
    /// upstream: `SatisfyQuestExclusiveGroup`.
    pub exclusive_group: i32,
    /// `quest_template.rewfactionflags` — a per-reward-index bitmask; bit `i` set means the
    /// `i`-th reputation reward does NOT spill onto related factions. upstream:
    /// `Quest::GetRewFactionFlags` consumed by `Player::RewardReputation` (classic-db renamed the
    /// column from `ReputationSpilloverMask` in `4833_cls_rework.sql`).
    pub rew_faction_flags: u32,
    /// Race mask (`0` = everyone).
    pub required_races: u32,
    /// Class mask (`0` = everyone).
    pub required_classes: u32,
    /// Quest that must be rewarded first (positive id), if any.
    pub prev_quest: i32,
    /// Follow-up in the chain (informational on the wire).
    pub next_quest_in_chain: u32,
    /// `quest_template.nextquestid` — the quest this one unlocks. A predecessor with this set makes
    /// the named successor's prerequisite list include this quest (signed by `nextquestid`'s sign):
    /// the successor cannot be taken until this predecessor is rewarded (positive) or active
    /// (negative). upstream: `ObjectMgr::LoadQuests` reverse-links it into the successor's
    /// `prevQuests`, checked by `Player::SatisfyQuestPreviousQuest`.
    pub next_quest_id: i32,
    /// `quest_template.breadcrumbforquestid` — the quest this one is a breadcrumb towards (`0` =
    /// not a breadcrumb). A breadcrumb is takeable only while its target is, and holding one bars
    /// the target. Zeroed at load when it names no quest or closes a breadcrumb loop.
    /// upstream: `Quest::BreadcrumbForQuestId`.
    pub breadcrumb_for_quest: u32,
    /// `quest_template.requiredcondition` — a `conditions`-table gate the looter must satisfy before
    /// the quest is offered (`0` = none). upstream: `Player::SatisfyQuestCondition`.
    pub required_condition: u32,
    /// Item granted on accept.
    pub src_item: u32,
    /// How many of `src_item`.
    pub src_item_count: u32,
    /// Quest title.
    pub title: String,
    /// Description shown on accept.
    pub details: String,
    /// Objectives summary.
    pub objectives: String,
    /// Turn-in text.
    pub offer_reward_text: String,
    /// "Bring me…" text while incomplete.
    pub request_items_text: String,
    /// End text.
    pub end_text: String,
    /// Per-objective texts.
    pub objective_texts: [String; QUEST_OBJECTIVES_COUNT],
    /// Required item ids.
    pub req_item: [u32; QUEST_OBJECTIVES_COUNT],
    /// Required item counts.
    pub req_item_count: [u32; QUEST_OBJECTIVES_COUNT],
    /// Quest "source" item ids (`ReqSourceId`): items the quest expects the player to hold — usually
    /// provided at accept, but some are looted (e.g. a mob-dropped quest item). Unlike `req_item`
    /// these are *not* a turn-in objective (`CanCompleteQuest` ignores them), but they DO gate their
    /// `needs_quest` loot: a drop is visible only to a player whose active quest lists it here or in
    /// `req_item`. upstream: `Quest::ReqSourceId` / `Player::HasQuestForItem`.
    pub req_source: [u32; QUEST_OBJECTIVES_COUNT],
    /// Required counts for each [`req_source`] item.
    pub req_source_count: [u32; QUEST_OBJECTIVES_COUNT],
    /// Required kills (positive = creature entry) or uses (negative = gameobject entry).
    pub req_creature_or_go: [i32; QUEST_OBJECTIVES_COUNT],
    /// Required kill/use counts.
    pub req_creature_count: [u32; QUEST_OBJECTIVES_COUNT],
    /// Spell that must be cast on the matching `req_creature_or_go` target (`ReqSpellCast`); 0 means
    /// a plain kill/use objective. A kill never credits a cast objective and vice versa.
    pub req_spell: [u32; QUEST_OBJECTIVES_COUNT],
    /// Choice rewards (pick one).
    pub rew_choice_item: [u32; 6],
    /// Choice reward counts.
    pub rew_choice_count: [u32; 6],
    /// Fixed item rewards.
    pub rew_item: [u32; QUEST_OBJECTIVES_COUNT],
    /// Fixed reward counts.
    pub rew_item_count: [u32; QUEST_OBJECTIVES_COUNT],
    /// Money reward (negative = money required to complete).
    pub rew_or_req_money: i32,
    /// The max-level money substitute; also the base of the XP formula.
    pub rew_money_max_level: u32,
    /// `quest_template.rewmailtemplateid` — the `MailTemplate.dbc` mail the questgiver posts on
    /// turn-in (`0` = none). Its `mail_loot_template` rows become the mail's attachment.
    /// upstream: `Quest::GetRewMailTemplateId`.
    pub rew_mail_template_id: u32,
    /// `quest_template.rewmaildelaysecs` — how long after turn-in that reward mail is delivered.
    /// upstream: `Quest::GetRewMailDelaySecs`.
    pub rew_mail_delay_secs: u32,
    /// Spell cast on the player as a reward.
    pub rew_spell: u32,
    /// Spell actually cast at turn-in (wins over `rew_spell`).
    pub rew_spell_cast: u32,
    /// `QUEST_SPECIAL_FLAG_*` bits (1 repeatable, 2 exploration/event-completed).
    pub special_flags: u32,
    /// Failure timer in seconds (`0` = untimed).
    pub limit_time: u32,
    /// `dbscripts_on_quest_start` id fired at accept (`0` = none).
    pub start_script: u32,
    /// `dbscripts_on_quest_end` id fired at reward (`0` = none).
    pub complete_script: u32,
    /// Reputation rewards: faction ids (0 = unused slot).
    pub rew_rep_faction: [u32; 5],
    /// Reputation rewards: standing deltas per slot.
    pub rew_rep_value: [i32; 5],
    /// `QUEST_FLAGS_*`.
    pub flags: u32,
    /// `ZoneOrSort` (wire field).
    pub zone_or_sort: i32,
    /// Quest type (wire field).
    pub quest_type: u32,
    /// `DetailsEmote[4]` — the emotes the questgiver plays while the *details* dialog is open.
    /// upstream: `Quest::DetailsEmote`.
    pub details_emote: [u32; 4],
    /// `DetailsEmoteDelay[4]` — milliseconds before the emote in the matching slot.
    /// upstream: `Quest::DetailsEmoteDelay`.
    pub details_emote_delay: [u32; 4],
    /// `OfferRewardEmote[4]` — the emotes the questgiver plays on the *reward* panel.
    /// upstream: `Quest::OfferRewardEmote`.
    pub offer_reward_emote: [u32; 4],
    /// `OfferRewardEmoteDelay[4]` — milliseconds before the emote in the matching slot.
    /// upstream: `Quest::OfferRewardEmoteDelay`.
    pub offer_reward_emote_delay: [u32; 4],
    /// The request-items panel's emote pair while the quest can NOT be handed in yet:
    /// `(IncompleteEmote, IncompleteEmoteDelay)`. The delay is the reference's `int32`.
    /// upstream: `Quest::IncompleteEmote` / `Quest::IncompleteEmoteDelay` (QuestDef.cpp:125-126).
    pub incomplete_emote: (u32, i32),
    /// The request-items panel's emote pair once the quest can be handed in:
    /// `(CompleteEmote, CompleteEmoteDelay)`.
    /// upstream: `Quest::CompleteEmote` / `Quest::CompleteEmoteDelay` (QuestDef.cpp:127-128).
    pub complete_emote: (u32, i32),
}

impl QuestTemplate {
    /// How many details emotes `SMSG_QUESTGIVER_QUEST_DETAILS` writes: **the last non-zero slot's
    /// index plus one**, NOT the run before the first zero. A row with `DetailsEmote = [0, 5, 0, 0]`
    /// therefore reports 2 and the packet carries the leading zero emote too — the reference scans
    /// all four slots and keeps the highest set index.
    ///
    /// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::Quest`
    /// (`if (DetailsEmote[i] != 0) m_detailsemotecount = i + 1;`)
    #[must_use]
    pub fn details_emote_count(&self) -> usize {
        self.details_emote
            .iter()
            .rposition(|&emote| emote != 0)
            .map_or(0, |last| last + 1)
    }

    /// How many offer-reward emotes `SMSG_QUESTGIVER_OFFER_REWARD` writes: the run of non-zero
    /// slots BEFORE the first zero. Deliberately a *different* rule from
    /// [`details_emote_count`](Self::details_emote_count) — the reference spells the two counts
    /// differently, and a `[0, 5, 0, 0]` row sends nothing here while sending two emotes there.
    ///
    /// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverOfferReward`
    /// (`for (unsigned int i : pQuest->OfferRewardEmote) { if (i <= 0) break; ++EmoteCount; }`)
    #[must_use]
    pub fn offer_reward_emote_count(&self) -> usize {
        self.offer_reward_emote
            .iter()
            .take_while(|&&emote| emote != 0)
            .count()
    }

    /// Whether the quest can be taken again after turn-in.
    /// upstream: `Quest::IsRepeatable` (`QUEST_SPECIAL_FLAG_REPEATABLE`).
    #[must_use]
    pub fn is_repeatable(&self) -> bool {
        self.special_flags & 0x1 != 0
    }

    /// Whether kill/cast credit for this quest advances while the player is in a raid group: a
    /// quest whose `quest_template.type` is [`QUEST_TYPE_RAID`] or whose `questflags` carry
    /// [`QUEST_FLAGS_RAID`] qualifies; every other quest is allowed only when the
    /// `Quests.IgnoreRaid` config (`ignore_raid`) is on. Upstream reads the type alone, which
    /// shuts the Alterac Valley and Arathi Basin quests out of their own battleground raid; the
    /// flag is read as vMaNGOS reads it. See `UPSTREAM_BUGS.md` (Battleground quests carrying
    /// `QUEST_FLAGS_RAID` get no credit in a raid).
    ///
    /// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::IsAllowedInRaid`
    #[must_use]
    pub fn is_allowed_in_raid_cfg(&self, ignore_raid: bool) -> bool {
        if self.quest_type == QUEST_TYPE_RAID || self.flags & QUEST_FLAGS_RAID != 0 {
            return true;
        }
        ignore_raid
    }

    /// The max-level money substitute actually paid at turn-in, in copper before
    /// `Rate.Drop.Money` — zero when the quest carries [`QUEST_FLAGS_NO_MONEY_FROM_XP`].
    ///
    /// Reward paths must read this, never the raw [`rew_money_max_level`](Self::rew_money_max_level)
    /// field, which stays ungated because `Quest::XPValue` reads it that way.
    ///
    /// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::GetRewMoneyMaxLevel`
    #[must_use]
    pub fn max_level_money(&self) -> u32 {
        rew_money_max_level(self.rew_money_max_level, self.flags)
    }

    /// The money word this quest rewards (positive) or charges (negative), a reward scaled by
    /// `rate_drop_money`. Reward paths read this, never the raw
    /// [`rew_or_req_money`](Self::rew_or_req_money) field. See [`rew_or_req_money`].
    ///
    /// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::GetRewOrReqMoney`
    #[must_use]
    pub fn rew_or_req_money_scaled(&self, rate_drop_money: f32) -> i32 {
        rew_or_req_money(self.rew_or_req_money, rate_drop_money)
    }

    /// Whether a party member may push this quest to the rest of the group.
    /// upstream: `Player::CanShareQuest` (`QUEST_FLAGS_SHARABLE = 0x8`).
    #[must_use]
    pub fn is_sharable(&self) -> bool {
        self.flags & 0x8 != 0
    }

    /// Whether the quest fails when its timer runs out.
    /// upstream: `QUEST_SPECIAL_FLAG_TIMED` is derived from a non-zero `LimitTime`.
    #[must_use]
    pub fn is_timed(&self) -> bool {
        self.limit_time > 0
    }

    /// Whether the quest completes on accept (no objectives dialog).
    ///
    /// upstream: `Quest::IsAutoComplete` — method `0`.
    #[must_use]
    pub fn is_auto_complete(&self) -> bool {
        self.method == 0
    }

    /// Whether this is a **flag quest**: one nobody ever holds, accepts or turns in, whose only
    /// purpose is to be *recorded as done* so something else can gate on it.
    ///
    /// `QUEST_FLAGS_AUTO_REWARDED` (`0x400`) is upstream's marker for those, and it changes how the
    /// quest completes: `Player::CanCompleteQuest` takes a dedicated early branch for it that skips
    /// every objective and status check — there are no objectives, and the player has no status
    /// entry at all — and asks only whether they are *allowed* it.
    ///
    /// The 1.12 dataset carries exactly one: 9378, "DND FLAG The Dread Citadel - Naxxramas", which
    /// the Naxxramas entrance trigger requires.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanCompleteQuest`
    /// (`if (qInfo->HasQuestFlag(QUEST_FLAGS_AUTO_REWARDED))`, :12306-12310)
    #[must_use]
    pub fn is_flag_quest(&self) -> bool {
        self.flags & QUEST_FLAGS_AUTO_REWARDED != 0
    }

    /// Whether any objective must be fulfilled before turn-in.
    #[must_use]
    pub fn has_objectives(&self) -> bool {
        self.req_item.iter().any(|&id| id != 0)
            || self.req_creature_or_go.iter().any(|&id| id != 0)
            || self.rew_or_req_money < 0
    }

    /// The quest's level for the level maths (XP band, trivial-level grey, reputation taper, the
    /// hide threshold): a negative (or out-of-range) `questlevel` reads as `0`, the "no own level" value those
    /// readers already resolve to the player's level or skip. Upstream reads the same column as a
    /// `uint32`, so its `-1` is `4294967295` there; only the wire keeps that reinterpretation.
    /// upstream: classic/src/game/Entities/Player.h `Player::GetQuestLevelForPlayer`
    #[must_use]
    pub fn level(&self) -> u8 {
        u8::try_from(self.quest_level).unwrap_or(0)
    }

    /// The experience awarded at turn-in for a player of `player_level`.
    ///
    /// upstream: `Quest::XPValue` — `RewMoneyMaxLevel`-based, tapering once the player outlevels
    /// the quest by six or more.
    // The formula's quantities are far inside f32 precision.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    #[must_use]
    pub fn xp_value(&self, player_level: u8) -> u32 {
        if self.rew_money_max_level == 0 {
            return 0;
        }
        let base = self.rew_money_max_level as f32;
        let q_level = u32::from(self.level());
        let full_xp = match q_level {
            // upstream: Quest::XPValue leaves fullxp 0 for questlevel 0 (no band matched).
            0 => return 0,
            1..=60 => base / 0.6,
            61 => base / 1.2,
            62 => base / 2.4,
            63 => base / 3.6,
            64 => base / 4.8,
            _ => base / 6.0,
        };
        let p_level = u32::from(player_level);
        let factor = if p_level <= q_level + 5 {
            1.0
        } else {
            match p_level - q_level {
                6 => 0.8,
                7 => 0.6,
                8 => 0.4,
                9 => 0.2,
                _ => 0.1,
            }
        };
        (full_xp * factor).ceil() as u32
    }
}

/// Whether `quest` is close enough to `level` to be *marked on its giver at all* — the level half of
/// `CanSeeStartQuest`, which is looser than [`can_take`]'s: a quest the player is under-level for
/// still shows the grey `!` while it is within `high_level_hide_diff` levels, and vanishes past that.
///
/// This is deliberately not `can_take`'s test. `SatisfyQuestLevel` refuses a quest below its
/// `min_level`; this decides whether the player is even told the quest exists. A negative
/// `Quests.HighLevelHideDiff` disables the hiding upstream; the port's key is unsigned, so the same
/// "never hide" is spelled by a value at or above the level cap.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanSeeStartQuest`
/// (`GetLevel() + highLevelDiff >= pQuest->GetMinLevel() && GetLevel() <= pQuest->GetMaxLevel()`)
#[must_use]
pub fn within_high_level_hide(level: u8, quest: &QuestTemplate, high_level_hide_diff: u32) -> bool {
    u32::from(level) + high_level_hide_diff >= u32::from(quest.min_level)
        && level <= quest.max_level
}

/// Whether the player may take `quest` (status, history, race/class/level, prerequisite,
/// log space). `faction_base_standing` resolves a faction's race/class DBC base standing so the
/// reputation bounds compare the *total* standing (base + earned), matching the sibling
/// rep-objective gate. upstream: `Player::CanTakeQuest`.
#[must_use]
pub fn can_take(
    player: &crate::entities::Player,
    quest: &QuestTemplate,
    faction_base_standing: impl Fn(u32) -> i32,
) -> bool {
    !log_is_full(player) && can_take_ignoring_log_space(player, quest, faction_base_standing)
}

/// Whether the quest log has no free slot left.
///
/// Split out of [`can_take`] because upstream keeps it separate and the difference is visible on
/// the wire: every other take-quest refusal comes back as `SMSG_QUESTGIVER_QUEST_INVALID` with a
/// reason, while a full log gets its own `SMSG_QUESTLOG_FULL`. Folded into one boolean, the caller
/// cannot tell the client which happened.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestLog` (:12891-12904)
#[must_use]
pub fn log_is_full(player: &crate::entities::Player) -> bool {
    player.quest_log.len() >= MAX_QUEST_LOG_SIZE
}

/// [`can_take`] minus the log-space test — every predicate upstream evaluates inside
/// `Player::CanTakeQuest`, which runs to completion BEFORE `CanAddQuest`/`SatisfyQuestLog` is
/// consulted. That order is why a player with a full log and a wrong-race quest is told about the
/// race, not the log.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanTakeQuest` (:12265-12274)
#[must_use]
pub fn can_take_ignoring_log_space(
    player: &crate::entities::Player,
    quest: &QuestTemplate,
    faction_base_standing: impl Fn(u32) -> i32,
) -> bool {
    if player.quest_slot(quest.entry).is_some() {
        return false;
    }
    // Turned-in quests cannot be retaken — unless the quest is repeatable.
    if !quest.is_repeatable() && player.completed_quests.contains(&quest.entry) {
        return false;
    }
    if quest.required_races != 0 && quest.required_races & (1 << (player.race - 1)) == 0 {
        return false;
    }
    if quest.required_classes != 0 && quest.required_classes & (1 << (player.class - 1)) == 0 {
        return false;
    }
    if player.level < quest.min_level {
        return false;
    }
    // Upper level cap. The reference compares `level > GetMaxLevel()` flat, with no "0 means
    // unset" escape — the column's 255 default is what makes it inert, not a zero guard.
    // upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestLevel`
    if player.level > quest.max_level {
        return false;
    }
    // Required skill rank. upstream: SatisfyQuestSkill.
    if quest.required_skill != 0 {
        let value = player
            .skills
            .iter()
            .find(|rank| rank.skill == quest.required_skill)
            .map_or(0, |rank| rank.value);
        if value < quest.required_skill_value {
            return false;
        }
    }
    // Reputation bounds. The standing checked is the DBC race/class base plus the earned delta —
    // a faction with a non-zero base (e.g. a player's own racial factions) would be mis-judged by
    // the earned remainder alone. upstream: SatisfyQuestReputation (reads `GetReputation`).
    let standing = |faction: u32| {
        faction_base_standing(faction) + player.reputations.get(&faction).copied().unwrap_or(0)
    };
    if quest.required_min_rep_faction != 0
        && standing(quest.required_min_rep_faction) < quest.required_min_rep_value
    {
        return false;
    }
    // The upper bound is EXCLUSIVE: the reference rejects on `GetReputation(fIdMax) >=
    // GetRequiredMaxRepValue()`, so standing exactly equal to the cap already disqualifies.
    if quest.required_max_rep_faction != 0
        && standing(quest.required_max_rep_faction) >= quest.required_max_rep_value
    {
        return false;
    }
    // Only one timed quest at a time: a timed quest is refused while the log holds an active timed
    // quest (any slot carrying a deadline). upstream: `SatisfyQuestTimed` (`m_timedquests` non-empty).
    if quest.is_timed() && player.quest_log.iter().any(|slot| slot.fail_at != 0) {
        return false;
    }
    // The previous-quest prerequisite (`prev_quest` plus the reverse `nextquestid` links) and the
    // `requiredcondition` gate live on the store/world, applied alongside `can_take` at each
    // quest-offer site. upstream: SatisfyQuestPreviousQuest / SatisfyQuestCondition.
    true
}

/// Every quest template plus who starts and ends each quest.
#[derive(Debug, Default)]
pub struct QuestStore {
    templates: HashMap<u32, QuestTemplate>,
    creature_starts: HashMap<u32, Vec<u32>>,
    creature_ends: HashMap<u32, Vec<u32>>,
    go_starts: HashMap<u32, Vec<u32>>,
    go_ends: HashMap<u32, Vec<u32>>,
    /// Reverse index — every gameobject entry some quest names as a `ReqCreatureOrGOId` objective
    /// ("use/gather N of these"). Built by [`index_go_objectives`](Self::index_go_objectives).
    ///
    /// Upstream has no counterpart: `ObjectMgr::LoadGameobjectForQuests` builds
    /// `mGameObjectForQuestSet` from the template columns alone and never consults the objectives,
    /// which is the hole `docs/porting/UPSTREAM_BUGS.md` U47 records.
    go_objectives: std::collections::HashSet<u32>,
    /// Exploration credit: area trigger id → quest (`areatrigger_involvedrelation`).
    trigger_quests: HashMap<u32, u32>,
    /// Resting areas: the tavern area triggers (`areatrigger_tavern`).
    tavern_triggers: std::collections::HashSet<u32>,
    /// Discovery XP per area level (`exploration_basexp`).
    exploration_base_xp: HashMap<i32, u32>,
    /// Reverse index — positive `exclusivegroup` → the quests sharing it. Lets the take-one gate
    /// check same-group siblings instead of scanning every template. Built by [`index_relations`].
    exclusive_groups: HashMap<i32, Vec<u32>>,
    /// Reverse index — quest entry → the quests whose `nextquestinchain` points at it (chain
    /// predecessors), for the "an active predecessor blocks the later chain quest" gate.
    chain_predecessors: HashMap<u32, Vec<u32>>,
    /// Reverse index — quest entry → the signed prerequisite links of every quest whose
    /// `nextquestid` unlocks it (positive = must be rewarded, negative = must be active).
    next_quest_predecessors: HashMap<u32, Vec<i32>>,
    /// Reverse index — quest entry → every breadcrumb quest leading to it, directly or through a
    /// chain of breadcrumbs. upstream: `Quest::DependentBreadcrumbQuests`.
    dependent_breadcrumbs: HashMap<u32, Vec<u32>>,
}

impl QuestStore {
    /// Loads `quest_template` and the four relation tables.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    // One row-to-template mapping; the length is the column count, not branching complexity.
    #[expect(clippy::too_many_lines)]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            r#"SELECT entry, method, questlevel, minlevel, maxlevel,
                      requiredskill, requiredskillvalue,
                      requiredminrepfaction, requiredminrepvalue,
                      requiredmaxrepfaction, requiredmaxrepvalue,
                      repobjectivefaction, repobjectivevalue, exclusivegroup,
                      rewfactionflags,
                      requiredraces, requiredclasses,
                      prevquestid, nextquestinchain, nextquestid, requiredcondition,
                      srcitemid, srcitemcount,
                      title, details, objectives, offerrewardtext, requestitemstext, endtext,
                      objectivetext1, objectivetext2, objectivetext3, objectivetext4,
                      reqitemid1, reqitemid2, reqitemid3, reqitemid4,
                      reqitemcount1, reqitemcount2, reqitemcount3, reqitemcount4,
                      reqsourceid1, reqsourceid2, reqsourceid3, reqsourceid4,
                      reqsourcecount1, reqsourcecount2, reqsourcecount3, reqsourcecount4,
                      reqcreatureorgoid1, reqcreatureorgoid2, reqcreatureorgoid3,
                      reqcreatureorgoid4,
                      reqcreatureorgocount1, reqcreatureorgocount2, reqcreatureorgocount3,
                      reqcreatureorgocount4,
                      reqspellcast1, reqspellcast2, reqspellcast3, reqspellcast4,
                      rewchoiceitemid1, rewchoiceitemid2, rewchoiceitemid3, rewchoiceitemid4,
                      rewchoiceitemid5, rewchoiceitemid6,
                      rewchoiceitemcount1, rewchoiceitemcount2, rewchoiceitemcount3,
                      rewchoiceitemcount4, rewchoiceitemcount5, rewchoiceitemcount6,
                      rewitemid1, rewitemid2, rewitemid3, rewitemid4,
                      rewitemcount1, rewitemcount2, rewitemcount3, rewitemcount4,
                      reworreqmoney, rewmoneymaxlevel, rewspell, rewspellcast, questflags,
                      startscript, completescript,
                      specialflags, limittime, zoneorsort, type,
                      rewrepfaction1, rewrepfaction2, rewrepfaction3, rewrepfaction4,
                      rewrepfaction5,
                      rewrepvalue1, rewrepvalue2, rewrepvalue3, rewrepvalue4, rewrepvalue5,
                      detailsemote1, detailsemote2, detailsemote3, detailsemote4,
                      detailsemotedelay1, detailsemotedelay2, detailsemotedelay3,
                      detailsemotedelay4,
                      offerrewardemote1, offerrewardemote2, offerrewardemote3, offerrewardemote4,
                      offerrewardemotedelay1, offerrewardemotedelay2, offerrewardemotedelay3,
                      offerrewardemotedelay4
               FROM vanilla.quest_template"#
        )
        .fetch_all(pool)
        .await?;
        let reward_mails = load_reward_mails(pool).await?;
        let breadcrumbs = load_breadcrumbs(pool).await?;
        let request_items_emotes = load_request_items_emotes(pool).await?;
        let templates = rows
            .into_iter()
            .map(|row| {
                let template = QuestTemplate {
                    entry: row.entry.unsigned_abs(),
                    method: u32::from(row.method.unsigned_abs()),
                    quest_level: i32::from(row.questlevel),
                    min_level: u8::try_from(row.minlevel).unwrap_or(0),
                    // A value the `u8` cannot hold (negative, or above 255) is upstream's `uint32`
                    // "no cap" case, so it saturates to 255 — falling back to 0 would now refuse
                    // every player, since `SatisfyQuestLevel` has no zero escape.
                    max_level: u8::try_from(row.maxlevel).unwrap_or(u8::MAX),
                    required_skill: u16::try_from(row.requiredskill).unwrap_or(0),
                    required_skill_value: u16::try_from(row.requiredskillvalue).unwrap_or(0),
                    required_min_rep_faction: row.requiredminrepfaction.unsigned_abs(),
                    required_min_rep_value: row.requiredminrepvalue,
                    required_max_rep_faction: row.requiredmaxrepfaction.unsigned_abs(),
                    required_max_rep_value: row.requiredmaxrepvalue,
                    rep_objective_faction: row.repobjectivefaction.unsigned_abs(),
                    rep_objective_value: row.repobjectivevalue,
                    exclusive_group: row.exclusivegroup,
                    rew_faction_flags: u32::try_from(row.rewfactionflags).unwrap_or(0),
                    required_races: row.requiredraces.unsigned_abs(),
                    required_classes: row.requiredclasses.unsigned_abs(),
                    prev_quest: row.prevquestid,
                    next_quest_in_chain: row.nextquestinchain.unsigned_abs(),
                    next_quest_id: row.nextquestid,
                    breadcrumb_for_quest: breadcrumbs
                        .get(&row.entry.unsigned_abs())
                        .copied()
                        .unwrap_or(0),
                    required_condition: u32::try_from(row.requiredcondition).unwrap_or(0),
                    src_item: row.srcitemid.unsigned_abs(),
                    src_item_count: u32::from(row.srcitemcount.unsigned_abs()),
                    title: row.title.unwrap_or_default(),
                    details: row.details.unwrap_or_default(),
                    objectives: row.objectives.unwrap_or_default(),
                    offer_reward_text: row.offerrewardtext.unwrap_or_default(),
                    request_items_text: row.requestitemstext.unwrap_or_default(),
                    end_text: row.endtext.unwrap_or_default(),
                    objective_texts: [
                        row.objectivetext1.unwrap_or_default(),
                        row.objectivetext2.unwrap_or_default(),
                        row.objectivetext3.unwrap_or_default(),
                        row.objectivetext4.unwrap_or_default(),
                    ],
                    req_item: [
                        row.reqitemid1.unsigned_abs(),
                        row.reqitemid2.unsigned_abs(),
                        row.reqitemid3.unsigned_abs(),
                        row.reqitemid4.unsigned_abs(),
                    ],
                    req_item_count: [
                        row.reqitemcount1.unsigned_abs(),
                        row.reqitemcount2.unsigned_abs(),
                        row.reqitemcount3.unsigned_abs(),
                        row.reqitemcount4.unsigned_abs(),
                    ],
                    req_source: [
                        row.reqsourceid1.unsigned_abs(),
                        row.reqsourceid2.unsigned_abs(),
                        row.reqsourceid3.unsigned_abs(),
                        row.reqsourceid4.unsigned_abs(),
                    ],
                    req_source_count: [
                        row.reqsourcecount1.unsigned_abs(),
                        row.reqsourcecount2.unsigned_abs(),
                        row.reqsourcecount3.unsigned_abs(),
                        row.reqsourcecount4.unsigned_abs(),
                    ],
                    req_creature_or_go: [
                        row.reqcreatureorgoid1,
                        row.reqcreatureorgoid2,
                        row.reqcreatureorgoid3,
                        row.reqcreatureorgoid4,
                    ],
                    req_creature_count: [
                        row.reqcreatureorgocount1.unsigned_abs(),
                        row.reqcreatureorgocount2.unsigned_abs(),
                        row.reqcreatureorgocount3.unsigned_abs(),
                        row.reqcreatureorgocount4.unsigned_abs(),
                    ],
                    req_spell: [
                        row.reqspellcast1.unsigned_abs(),
                        row.reqspellcast2.unsigned_abs(),
                        row.reqspellcast3.unsigned_abs(),
                        row.reqspellcast4.unsigned_abs(),
                    ],
                    rew_choice_item: [
                        row.rewchoiceitemid1.unsigned_abs(),
                        row.rewchoiceitemid2.unsigned_abs(),
                        row.rewchoiceitemid3.unsigned_abs(),
                        row.rewchoiceitemid4.unsigned_abs(),
                        row.rewchoiceitemid5.unsigned_abs(),
                        row.rewchoiceitemid6.unsigned_abs(),
                    ],
                    rew_choice_count: [
                        row.rewchoiceitemcount1.unsigned_abs(),
                        row.rewchoiceitemcount2.unsigned_abs(),
                        row.rewchoiceitemcount3.unsigned_abs(),
                        row.rewchoiceitemcount4.unsigned_abs(),
                        row.rewchoiceitemcount5.unsigned_abs(),
                        row.rewchoiceitemcount6.unsigned_abs(),
                    ],
                    rew_item: [
                        row.rewitemid1.unsigned_abs(),
                        row.rewitemid2.unsigned_abs(),
                        row.rewitemid3.unsigned_abs(),
                        row.rewitemid4.unsigned_abs(),
                    ],
                    rew_item_count: [
                        row.rewitemcount1.unsigned_abs(),
                        row.rewitemcount2.unsigned_abs(),
                        row.rewitemcount3.unsigned_abs(),
                        row.rewitemcount4.unsigned_abs(),
                    ],
                    rew_or_req_money: row.reworreqmoney,
                    rew_money_max_level: u32::try_from(row.rewmoneymaxlevel.unsigned_abs())
                        .unwrap_or(0),
                    rew_mail_template_id: reward_mails
                        .get(&row.entry.unsigned_abs())
                        .map_or(0, |&(template, _)| template),
                    rew_mail_delay_secs: reward_mails
                        .get(&row.entry.unsigned_abs())
                        .map_or(0, |&(_, delay)| delay),
                    rew_spell: row.rewspell.unsigned_abs(),
                    rew_spell_cast: row.rewspellcast.unsigned_abs(),
                    special_flags: u32::from(row.specialflags.unsigned_abs()),
                    limit_time: u32::try_from(row.limittime).unwrap_or(0),
                    start_script: row.startscript.unsigned_abs(),
                    complete_script: row.completescript.unsigned_abs(),
                    rew_rep_faction: [
                        row.rewrepfaction1.unsigned_abs(),
                        row.rewrepfaction2.unsigned_abs(),
                        row.rewrepfaction3.unsigned_abs(),
                        row.rewrepfaction4.unsigned_abs(),
                        row.rewrepfaction5.unsigned_abs(),
                    ],
                    rew_rep_value: [
                        row.rewrepvalue1,
                        row.rewrepvalue2,
                        row.rewrepvalue3,
                        row.rewrepvalue4,
                        row.rewrepvalue5,
                    ],
                    flags: row.questflags.unsigned_abs(),
                    zone_or_sort: i32::from(row.zoneorsort),
                    quest_type: row.r#type.unsigned_abs(),
                    // The emote columns are `int`/`bigint`; the reference reads them as `uint32`
                    // (`GetUInt32`) and `int32` (`GetInt32`) respectively but only ever compares
                    // them against 0 and writes them as `uint32`.
                    details_emote: [
                        row.detailsemote1.unsigned_abs(),
                        row.detailsemote2.unsigned_abs(),
                        row.detailsemote3.unsigned_abs(),
                        row.detailsemote4.unsigned_abs(),
                    ],
                    details_emote_delay: [
                        u32::try_from(row.detailsemotedelay1.unsigned_abs()).unwrap_or(0),
                        u32::try_from(row.detailsemotedelay2.unsigned_abs()).unwrap_or(0),
                        u32::try_from(row.detailsemotedelay3.unsigned_abs()).unwrap_or(0),
                        u32::try_from(row.detailsemotedelay4.unsigned_abs()).unwrap_or(0),
                    ],
                    offer_reward_emote: [
                        row.offerrewardemote1.unsigned_abs(),
                        row.offerrewardemote2.unsigned_abs(),
                        row.offerrewardemote3.unsigned_abs(),
                        row.offerrewardemote4.unsigned_abs(),
                    ],
                    offer_reward_emote_delay: [
                        u32::try_from(row.offerrewardemotedelay1.unsigned_abs()).unwrap_or(0),
                        u32::try_from(row.offerrewardemotedelay2.unsigned_abs()).unwrap_or(0),
                        u32::try_from(row.offerrewardemotedelay3.unsigned_abs()).unwrap_or(0),
                        u32::try_from(row.offerrewardemotedelay4.unsigned_abs()).unwrap_or(0),
                    ],
                    incomplete_emote: request_items_emotes
                        .get(&row.entry.unsigned_abs())
                        .map_or((0, 0), |emotes| emotes.incomplete),
                    complete_emote: request_items_emotes
                        .get(&row.entry.unsigned_abs())
                        .map_or((0, 0), |emotes| emotes.complete),
                };
                (template.entry, template)
            })
            .collect();

        let mut store = Self {
            templates,
            ..Self::default()
        };
        let creature_starts = sqlx::query!("SELECT id, quest FROM vanilla.creature_questrelation")
            .fetch_all(pool)
            .await?;
        for row in creature_starts {
            store
                .creature_starts
                .entry(row.id.unsigned_abs())
                .or_default()
                .push(row.quest.unsigned_abs());
        }
        let creature_ends = sqlx::query!("SELECT id, quest FROM vanilla.creature_involvedrelation")
            .fetch_all(pool)
            .await?;
        for row in creature_ends {
            store
                .creature_ends
                .entry(row.id.unsigned_abs())
                .or_default()
                .push(row.quest.unsigned_abs());
        }
        let go_starts = sqlx::query!("SELECT id, quest FROM vanilla.gameobject_questrelation")
            .fetch_all(pool)
            .await?;
        for row in go_starts {
            store
                .go_starts
                .entry(row.id.unsigned_abs())
                .or_default()
                .push(row.quest.unsigned_abs());
        }
        let go_ends = sqlx::query!("SELECT id, quest FROM vanilla.gameobject_involvedrelation")
            .fetch_all(pool)
            .await?;
        for row in go_ends {
            store
                .go_ends
                .entry(row.id.unsigned_abs())
                .or_default()
                .push(row.quest.unsigned_abs());
        }
        let trigger_quests =
            sqlx::query!("SELECT id, quest FROM vanilla.areatrigger_involvedrelation")
                .fetch_all(pool)
                .await?;
        for row in trigger_quests {
            store
                .trigger_quests
                .insert(row.id.unsigned_abs(), row.quest.unsigned_abs());
        }
        let taverns = sqlx::query!("SELECT id FROM vanilla.areatrigger_tavern")
            .fetch_all(pool)
            .await?;
        store.tavern_triggers = taverns
            .into_iter()
            .map(|row| row.id.unsigned_abs())
            .collect();
        let base_xp = sqlx::query!("SELECT level, basexp FROM vanilla.exploration_basexp")
            .fetch_all(pool)
            .await?;
        store.exploration_base_xp = base_xp
            .into_iter()
            .map(|row| (i32::from(row.level), row.basexp.unsigned_abs()))
            .collect();
        store.index_relations();
        Ok(store)
    }

    /// Builds the reverse-lookup indexes the availability gates use, from the loaded templates.
    /// Idempotent (clears then rebuilds), so it can run after any bulk template load. Without these
    /// each gate scanned all ~7,500 templates per questgiver status refresh; upstream precomputes the
    /// same reverse links once at load.
    // upstream: classic/src/game/Object/ObjectMgr.cpp [ObjectMgr::LoadQuests] (prevQuests + mExclusiveQuestGroups)
    fn index_relations(&mut self) {
        self.index_go_objectives();
        self.index_breadcrumbs();
        self.exclusive_groups.clear();
        self.chain_predecessors.clear();
        self.next_quest_predecessors.clear();
        for tmpl in self.templates.values() {
            // Both signs: a positive group is "one of" (`exclusive_group_blocked`), a negative one
            // "each of" (`previous_quest_blocked`). upstream: `m_ExclusiveQuestGroups` holds every
            // non-zero `ExclusiveGroup`.
            if tmpl.exclusive_group != 0 {
                self.exclusive_groups
                    .entry(tmpl.exclusive_group)
                    .or_default()
                    .push(tmpl.entry);
            }
            if tmpl.next_quest_in_chain != 0 {
                self.chain_predecessors
                    .entry(tmpl.next_quest_in_chain)
                    .or_default()
                    .push(tmpl.entry);
            }
            if tmpl.next_quest_id != 0 {
                // Sign carries the gate kind: a positive `nextquestid` unlocks after reward, a
                // negative one after the predecessor is taken. Precompute the signed entry so the
                // gate reads it directly (matching the old inline `if next_quest_id < 0` branch).
                let entry = i32::try_from(tmpl.entry).unwrap_or(0);
                let signed = if tmpl.next_quest_id < 0 {
                    -entry
                } else {
                    entry
                };
                self.next_quest_predecessors
                    .entry(tmpl.next_quest_id.unsigned_abs())
                    .or_default()
                    .push(signed);
            }
        }
    }

    /// Validates every `breadcrumb_for_quest` and builds [`Self::dependent_breadcrumbs`]: a target
    /// that names no quest is cleared, a breadcrumb chain that loops back on itself is cut where the
    /// loop is detected, and every quest along a breadcrumb's chain learns that breadcrumb leads to
    /// it.
    ///
    /// Idempotent (clears then rebuilds).
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadQuests` — the
    /// `BreadcrumbForQuestId` "but there is no such quest" check and the "Prevent any breadcrumb
    /// loops, and inform target quests of their breadcrumbs" pass
    fn index_breadcrumbs(&mut self) {
        self.dependent_breadcrumbs.clear();
        let missing: Vec<u32> = self
            .templates
            .values()
            .filter(|quest| {
                quest.breadcrumb_for_quest != 0
                    && !self.templates.contains_key(&quest.breadcrumb_for_quest)
            })
            .map(|quest| quest.entry)
            .collect();
        for entry in missing {
            if let Some(quest) = self.templates.get_mut(&entry) {
                tracing::error!(
                    quest = entry,
                    target = quest.breadcrumb_for_quest,
                    "quest has BreadcrumbForQuestId, but there is no such quest"
                );
                quest.breadcrumb_for_quest = 0;
            }
        }
        let mut breadcrumbs: Vec<u32> = self
            .templates
            .values()
            .filter(|quest| quest.breadcrumb_for_quest != 0)
            .map(|quest| quest.entry)
            .collect();
        breadcrumbs.sort_unstable();
        for breadcrumb in breadcrumbs {
            let mut visited = std::collections::HashSet::new();
            let mut current = breadcrumb;
            while let Some(target) = self
                .templates
                .get(&current)
                .map(|quest| quest.breadcrumb_for_quest)
                .filter(|&target| target != 0)
            {
                // "If the insertion fails, then we already processed this breadcrumb quest in this
                // iteration. This means that two breadcrumb quests have each other set as targets"
                if !visited.insert(current) {
                    tracing::error!(
                        quest = breadcrumb,
                        target,
                        "breadcrumb quests are in a loop"
                    );
                    if let Some(quest) = self.templates.get_mut(&current) {
                        quest.breadcrumb_for_quest = 0;
                    }
                    break;
                }
                self.dependent_breadcrumbs
                    .entry(target)
                    .or_default()
                    .push(breadcrumb);
                current = target;
            }
        }
    }

    /// The breadcrumb quests leading to `quest`, directly or through other breadcrumbs.
    /// upstream: `Quest::DependentBreadcrumbQuests`.
    #[must_use]
    pub fn dependent_breadcrumbs(&self, quest: u32) -> &[u32] {
        self.dependent_breadcrumbs
            .get(&quest)
            .map_or(&[], Vec::as_slice)
    }

    /// Whether holding one of `quest`'s breadcrumbs bars it: a breadcrumb in the log (incomplete,
    /// complete or failed) and not yet rewarded keeps its target from being taken.
    /// upstream: classic/src/game/Entities/Player.cpp
    /// `Player::SatisfyQuestDependentBreadcrumbQuests`
    #[must_use]
    pub fn dependent_breadcrumb_blocked(
        &self,
        player: &crate::entities::Player,
        quest: &QuestTemplate,
    ) -> bool {
        // A rewarded non-repeatable quest leaves the log, so a breadcrumb still holding one of
        // these statuses is one `GetQuestRewardStatus` reports as not rewarded.
        self.dependent_breadcrumbs(quest.entry)
            .iter()
            .any(|&breadcrumb| {
                matches!(
                    player.quest_status(breadcrumb),
                    status::INCOMPLETE | status::COMPLETE | status::FAILED
                )
            })
    }

    /// Collects every gameobject entry named by a `ReqCreatureOrGOId` objective. A NEGATIVE id is
    /// the gameobject form — a positive one is a creature — which is the same sign convention
    /// `Player::HasQuestForGO` reads.
    ///
    /// Idempotent (clears then rebuilds), so it can run after any bulk template load.
    fn index_go_objectives(&mut self) {
        self.go_objectives.clear();
        for template in self.templates.values() {
            for &required in &template.req_creature_or_go {
                if required < 0 {
                    self.go_objectives.insert(required.unsigned_abs());
                }
            }
        }
    }

    /// Whether any quest names this gameobject entry as a "use/gather N of these" objective.
    ///
    /// This is what makes such an object eligible for the quest highlight even though its own
    /// template carries no quest id — `GameObject::ActivateToQuest` admits it through
    /// `HasQuestForGO` before it ever consults `IsGameObjectForQuests`.
    #[must_use]
    pub fn is_go_objective(&self, entry: u32) -> bool {
        self.go_objectives.contains(&entry)
    }

    /// The quest an area trigger completes the exploration objective of.
    #[must_use]
    pub fn trigger_quest(&self, trigger: u32) -> Option<u32> {
        self.trigger_quests.get(&trigger).copied()
    }

    /// Whether an area trigger marks a resting tavern.
    #[must_use]
    pub fn is_tavern_trigger(&self, trigger: u32) -> bool {
        self.tavern_triggers.contains(&trigger)
    }

    /// The discovery XP tuned for an area level (`exploration_basexp`).
    #[must_use]
    pub fn exploration_base_xp(&self, area_level: i32) -> u32 {
        self.exploration_base_xp
            .get(&area_level)
            .copied()
            .unwrap_or(0)
    }

    /// An empty store (when loading failed; questgivers offer nothing).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// Test seam: a store holding exactly `templates`, keyed by [`QuestTemplate::entry`] — enough
    /// for the paths that only need `get(quest)` to answer. The relation tables stay empty. Also
    /// behind the `testkit` feature, for the `content` crate's script tests.
    #[cfg(any(test, feature = "testkit"))]
    pub(crate) fn from_templates(templates: impl IntoIterator<Item = QuestTemplate>) -> Self {
        let mut store = Self {
            templates: templates
                .into_iter()
                .map(|template| (template.entry, template))
                .collect(),
            ..Self::default()
        };
        // Derived purely from the templates just moved in, so it belongs to *this* seam rather than
        // to `index_relations` (whose other indexes are availability gates a bare-template test may
        // deliberately want empty).
        store.index_go_objectives();
        // Likewise derived from the templates alone: a template naming a breadcrumb target is the
        // whole relation, so a seam carrying one must carry its reverse link too.
        store.index_breadcrumbs();
        store
    }

    /// Test seam: [`from_templates`](Self::from_templates) plus the two gameobject relation halves
    /// (`gameobject_questrelation` / `gameobject_involvedrelation`), so a harness game object
    /// actually starts and ends those quests.
    ///
    /// Both halves are needed for the quest-highlight gate: a questgiver object with no relation at
    /// all is not in the "activates for quests" set, so a store of bare templates answers "no
    /// highlight" for every object and cannot tell a working gate from a dead one.
    #[cfg(test)]
    pub(crate) fn with_gameobject_relations(
        templates: impl IntoIterator<Item = QuestTemplate>,
        starts: impl IntoIterator<Item = (u32, Vec<u32>)>,
        ends: impl IntoIterator<Item = (u32, Vec<u32>)>,
    ) -> Self {
        Self {
            go_starts: starts.into_iter().collect(),
            go_ends: ends.into_iter().collect(),
            ..Self::from_templates(templates)
        }
    }

    /// Test seam: [`from_templates`](Self::from_templates) plus the `creature_questrelation` half,
    /// so a harness creature actually OFFERS those quests. Without the relation a store full of
    /// templates still answers "this creature gives nothing", which is a real production state and
    /// therefore indistinguishable from a broken lookup.
    #[cfg(test)]
    pub(crate) fn with_creature_starts(
        templates: impl IntoIterator<Item = QuestTemplate>,
        starts: impl IntoIterator<Item = (u32, Vec<u32>)>,
    ) -> Self {
        Self {
            creature_starts: starts.into_iter().collect(),
            ..Self::from_templates(templates)
        }
    }

    /// Test seam: [`from_templates`](Self::from_templates) plus `areatrigger_involvedrelation` rows
    /// `(trigger, quest)`, so crossing a harness trigger explores its quest.
    #[cfg(test)]
    pub(crate) fn with_trigger_quests(
        templates: impl IntoIterator<Item = QuestTemplate>,
        triggers: impl IntoIterator<Item = (u32, u32)>,
    ) -> Self {
        Self {
            trigger_quests: triggers.into_iter().collect(),
            ..Self::from_templates(templates)
        }
    }

    /// The template for a quest id.
    #[must_use]
    pub fn get(&self, quest: u32) -> Option<&QuestTemplate> {
        self.templates.get(&quest)
    }

    /// Whether a positive exclusive-group sibling of `quest` is already in the log or completed,
    /// which blocks taking `quest` (only one quest in a positive group may be taken).
    /// upstream: `Player::SatisfyQuestExclusiveGroup`.
    #[must_use]
    pub fn exclusive_group_blocked(
        &self,
        player: &crate::entities::Player,
        quest: &QuestTemplate,
    ) -> bool {
        if quest.exclusive_group <= 0 {
            return false; // negative groups mean "all of", not a take-one exclusion
        }
        let Some(siblings) = self.exclusive_groups.get(&quest.exclusive_group) else {
            return false;
        };
        siblings.iter().any(|&other| {
            other != quest.entry
                && (player.completed_quests.contains(&other) || player.quest_slot(other).is_some())
        })
    }

    /// Whether the chain ordering blocks taking `quest`: either the next quest in its chain is
    /// already in the log (you've moved past it), or a quest whose chain flows into `quest` is
    /// still active (finish that one first). A rewarded-and-removed quest no longer counts, matching
    /// upstream's in-log status check. upstream: `Player::SatisfyQuestNextChain` +
    /// `Player::SatisfyQuestPrevChain`.
    #[must_use]
    pub fn chain_blocked(&self, player: &crate::entities::Player, quest: &QuestTemplate) -> bool {
        if quest.next_quest_in_chain != 0 && player.quest_slot(quest.next_quest_in_chain).is_some()
        {
            return true;
        }
        self.chain_predecessors
            .get(&quest.entry)
            .is_some_and(|preds| {
                preds
                    .iter()
                    .any(|&other| player.quest_slot(other).is_some())
            })
    }

    /// Whether `quest`'s previous-quest prerequisite is unmet. A quest's prerequisites are its own
    /// `prev_quest` plus every quest that points at it through `nextquestid` (signed by the
    /// pointer's sign), walked in that order. The first prerequisite that is met decides: a positive
    /// one that has been rewarded, or a negative one currently in the log. With no prerequisites the
    /// quest is always takeable, and with none met it is blocked.
    ///
    /// A met prerequisite in a one-of (`exclusivegroup >= 0`) group opens the quest outright. One in
    /// an EACH-of (negative) group opens it only when every other quest of that group is rewarded
    /// too (active, for a negative prerequisite) — unless the quest's own `prev_quest` names a
    /// different branch than the group's `nextquestid`, which escapes the group.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestPreviousQuest` + the
    /// `prevQuests` build in classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadQuests`.
    #[must_use]
    pub fn previous_quest_blocked(
        &self,
        player: &crate::entities::Player,
        quest: &QuestTemplate,
    ) -> bool {
        // `m_rewarded`, read directly rather than through `GetQuestRewardStatus`: a repeatable
        // prerequisite counts once it has been turned in, even though it can be taken again.
        // upstream: `if (*iter > 0 && i_prevstatus->second.m_rewarded)`
        let rewarded = |id: u32| {
            player.completed_quests.contains(&id) || player.rewarded_repeatable_quests.contains(&id)
        };
        // upstream: `IsCurrentQuest(prevId)`.
        let active = |id: u32| player.quest_slot(id).is_some();

        // The quest's own previous-quest link first, then the reverse `nextquestid` links — the
        // order `LoadQuests` pushes `prevQuests` in. A link naming no quest, or naming a breadcrumb
        // ("should not be unlocked by breadcrumb quest"), is never pushed.
        let own = self
            .templates
            .get(&quest.prev_quest.unsigned_abs())
            .filter(|prev| quest.prev_quest != 0 && prev.breadcrumb_for_quest == 0)
            .map(|_| quest.prev_quest);
        let reverse = self
            .next_quest_predecessors
            .get(&quest.entry)
            .into_iter()
            .flatten()
            .copied();
        let prerequisites: Vec<i32> = own.into_iter().chain(reverse).collect();
        // "No previous quest (might be first quest in a series)".
        if prerequisites.is_empty() {
            return false;
        }
        for prev in prerequisites {
            let prev_id = prev.unsigned_abs();
            let Some(prev_info) = self.templates.get(&prev_id) else {
                continue;
            };
            // A rewarded positive prerequisite needs the rest of an each-of group rewarded; an
            // active negative one needs the rest of the group active. The branch escape compares
            // against the quest's own `PrevQuestId` (signed for a positive prerequisite, its
            // absolute value for a negative one).
            let (met, sibling_met, own_prev): (bool, &dyn Fn(u32) -> bool, i32) = if prev > 0 {
                (rewarded(prev_id), &rewarded, quest.prev_quest)
            } else {
                (active(prev_id), &active, quest.prev_quest.abs())
            };
            if !met {
                continue;
            }
            // "skip one-from-all exclusive group"
            if prev_info.exclusive_group >= 0 {
                return false;
            }
            // "given a group with 2+ quests, and one of those has a branch that is not restricted
            // by the group, return true"
            if quest.prev_quest != 0 && prev_info.next_quest_id != own_prev {
                return false;
            }
            // "can be start if only all quests in prev quest exclusive group completed and
            // rewarded" (or, for a negative prerequisite, all active).
            return self
                .exclusive_groups
                .get(&prev_info.exclusive_group)
                .into_iter()
                .flatten()
                .any(|&other| other != prev_id && !sibling_met(other));
        }
        // "Has only positive prev. quests in non-rewarded state and negative prev. quests in
        // non-active state".
        true
    }

    /// Quests a creature entry starts.
    #[must_use]
    pub fn creature_starts(&self, entry: u32) -> &[u32] {
        self.creature_starts.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// Quests a creature entry ends.
    #[must_use]
    pub fn creature_ends(&self, entry: u32) -> &[u32] {
        self.creature_ends.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// Quests a gameobject entry starts.
    #[must_use]
    pub fn go_starts(&self, entry: u32) -> &[u32] {
        self.go_starts.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// Quests a gameobject entry ends.
    #[must_use]
    pub fn go_ends(&self, entry: u32) -> &[u32] {
        self.go_ends.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// How many quest templates loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Whether the store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }
}

/// Reads the two reward-mail columns of `quest_template`, keyed by quest id: the
/// `MailTemplate.dbc` id and the delivery delay in seconds. Quests with no reward mail
/// (`rewmailtemplateid = 0`) are left out, so the map is the 74 rows that matter rather than 4,245.
///
/// A **runtime** `sqlx::query`, not part of the big checked `quest_template` macro above: widening
/// that macro would change its hash and mean regenerating the committed `.sqlx` cache, which this
/// workspace forbids. `rewmaildelaysecs` is a **`bigint`** while every neighbouring reward column is
/// `integer`, which is precisely the decode a runtime query gets silently wrong — hence
/// `the_quest_reward_mail_columns_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::Quest`
/// (`RewMailTemplateId = questRecord[100]`, `RewMailDelaySecs = questRecord[101]`)
async fn load_reward_mails(pool: &PgPool) -> Result<HashMap<u32, (u32, u32)>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query(
        "SELECT entry, rewmailtemplateid, rewmaildelaysecs FROM vanilla.quest_template \
         WHERE rewmailtemplateid <> 0",
    )
    .fetch_all(pool)
    .await?;
    let mut mails = HashMap::with_capacity(rows.len());
    for row in rows {
        let entry: i32 = row.try_get("entry")?;
        let template: i32 = row.try_get("rewmailtemplateid")?;
        let delay: i64 = row.try_get("rewmaildelaysecs")?;
        mails.insert(
            entry.unsigned_abs(),
            (
                template.unsigned_abs(),
                u32::try_from(delay.max(0)).unwrap_or(u32::MAX),
            ),
        );
    }
    Ok(mails)
}

/// Reads `quest_template.breadcrumbforquestid`, keyed by quest id, for the 124 quests that are
/// breadcrumbs (`breadcrumbforquestid <> 0`).
///
/// A **runtime** `sqlx::query`, like [`load_reward_mails`], so the big checked `quest_template`
/// macro (and its committed `.sqlx` entry) is left alone; covered by
/// `the_quest_breadcrumb_column_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::Quest` (`BreadcrumbForQuestId`)
async fn load_breadcrumbs(pool: &PgPool) -> Result<HashMap<u32, u32>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query(
        "SELECT entry, breadcrumbforquestid FROM vanilla.quest_template \
         WHERE breadcrumbforquestid <> 0",
    )
    .fetch_all(pool)
    .await?;
    let mut breadcrumbs = HashMap::with_capacity(rows.len());
    for row in rows {
        let entry: i32 = row.try_get("entry")?;
        let target: i32 = row.try_get("breadcrumbforquestid")?;
        breadcrumbs.insert(entry.unsigned_abs(), target.unsigned_abs());
    }
    Ok(breadcrumbs)
}

/// One quest's two request-items emote pairs, as [`load_request_items_emotes`] reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RequestItemsEmotes {
    /// `(IncompleteEmote, IncompleteEmoteDelay)`.
    incomplete: (u32, i32),
    /// `(CompleteEmote, CompleteEmoteDelay)`.
    complete: (u32, i32),
}

/// Reads the request-items panel's two emote pairs of `quest_template`, keyed by quest id, for the
/// quests that set any of the four columns.
///
/// A **runtime** `sqlx::query`, like [`load_reward_mails`], so the big checked `quest_template`
/// macro (and its committed `.sqlx` entry) is left alone. The two delay columns are **`bigint`**
/// while the emote ids beside them are `integer`; covered by
/// `the_request_items_emote_columns_decode_against_the_live_schema`. The reference loads the ids
/// with `GetUInt32` and the delays with `GetInt32`, so a delay past `i32` wraps as it does there.
///
/// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::Quest` (`IncompleteEmote` …
/// `CompleteEmoteDelay`, :125-128)
async fn load_request_items_emotes(
    pool: &PgPool,
) -> Result<HashMap<u32, RequestItemsEmotes>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query(
        "SELECT entry, incompleteemote, incompleteemotedelay, completeemote, completeemotedelay \
         FROM vanilla.quest_template \
         WHERE incompleteemote <> 0 OR incompleteemotedelay <> 0 \
            OR completeemote <> 0 OR completeemotedelay <> 0",
    )
    .fetch_all(pool)
    .await?;
    let mut emotes = HashMap::with_capacity(rows.len());
    for row in rows {
        let entry: i32 = row.try_get("entry")?;
        let incomplete: i32 = row.try_get("incompleteemote")?;
        let incomplete_delay: i64 = row.try_get("incompleteemotedelay")?;
        let complete: i32 = row.try_get("completeemote")?;
        let complete_delay: i64 = row.try_get("completeemotedelay")?;
        // `GetInt32()` on a bigint column: the low 32 bits, two's complement.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "GetInt32 keeps the low 32 bits of the column, as this cast does"
        )]
        let (incomplete_delay, complete_delay) = (incomplete_delay as i32, complete_delay as i32);
        emotes.insert(
            entry.unsigned_abs(),
            RequestItemsEmotes {
                incomplete: (incomplete.cast_unsigned(), incomplete_delay),
                complete: (complete.cast_unsigned(), complete_delay),
            },
        );
    }
    Ok(emotes)
}

/// The raw `(field, value)` pairs showing one quest-log slot (id + packed counts/state word).
///
/// upstream: `Player::SetQuestSlot`/`SetQuestSlotCounter`/`SetQuestSlotState` — counters are four
/// 6-bit packs, the state byte sits at bits 24–31 (`0x01` complete, `0x02` failed).
#[must_use]
pub fn log_slot_fields(
    slot: usize,
    quest: u32,
    counts: [u8; 4],
    state: u8,
    timer: u32,
) -> Vec<(u16, u32)> {
    let base = QUEST_LOG_BASE + u16::try_from(slot).unwrap_or(0) * QUEST_LOG_STRIDE;
    let mut packed: u32 = u32::from(state) << 24;
    for (index, &count) in counts.iter().enumerate() {
        packed |= u32::from(count.min(0x3F)) << (index * 6);
    }
    vec![(base, quest), (base + 1, packed), (base + 2, timer)]
}

/// The log slot's timer field: the unix-seconds deadline of a timed quest, `0` otherwise.
/// upstream: `Player::SetQuestSlotTimer`.
#[must_use]
pub fn timer_field(fail_at: i64) -> u32 {
    u32::try_from(fail_at).unwrap_or(0)
}

pub use wire::opcodes::SMSG_QUESTGIVER_QUEST_DETAILS;

/// Builds `SMSG_QUESTGIVER_QUEST_DETAILS` — the quest accept dialog.
///
/// The layout is [`wire::server::quest_giver::quest_details`]; this chooses what goes in it.
/// `display_of` resolves an item entry to its display id (`0` when the server has no template,
/// which the reference writes explicitly rather than skipping the row).
///
/// The two reward lists keep the **non-zero** slots. The reference instead counts the non-zero
/// slots (`m_rewitemscount`) and then writes the FIRST that many, so a row with a hole —
/// `RewItemId = [0, 1234, 0, 0]` — makes upstream write a count of 1 and item `0`, naming nothing.
/// Measured against the live 1.12.1 world database: **no** `quest_template` row has a hole in
/// either `rewitemid1..4` or `rewchoiceitemid1..6`, so the two rules produce identical bytes on
/// stock data, and this one is the sane reading of the hole rather than a divergence in play.
///
/// The details emotes follow the reference's rule exactly, holes included: the count is the last
/// non-zero slot's index plus one ([`QuestTemplate::details_emote_count`]), so `[0, 5, 0, 0]` is
/// two pairs and the first carries a zero emote.
///
/// The money word is `uint32(GetRewOrReqMoney())`: a reward scaled by `rate_drop_money` (the
/// realm's `Rate.Drop.Money`), a charge reinterpreted — the same value the turn-in pays.
///
/// upstream: classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestDetails`
/// (:344-431), and classic/src/game/Quests/QuestDef.cpp `Quest::Quest` (:146-168) for the reward
/// counts.
#[must_use]
pub fn quest_details(
    giver: u64,
    quest: &QuestTemplate,
    rate_drop_money: f32,
    display_of: impl Fn(u32) -> u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    /// upstream: QuestDef.h `QUEST_FLAGS_HIDDEN_REWARDS`.
    const QUEST_FLAGS_HIDDEN_REWARDS: u32 = 0x0200;
    let rows = |items: &[u32], counts: &[u32]| -> Vec<wire::server::quest_giver::QuestItemRow> {
        items
            .iter()
            .zip(counts)
            .filter(|&(&item, _)| item != 0)
            .map(|(&item, &count)| wire::server::quest_giver::QuestItemRow {
                item,
                count,
                display_id: display_of(item),
            })
            .collect()
    };
    let hidden_rewards = quest.flags & QUEST_FLAGS_HIDDEN_REWARDS != 0;
    let (choice_rewards, item_rewards) = if hidden_rewards {
        (Vec::new(), Vec::new())
    } else {
        (
            rows(&quest.rew_choice_item, &quest.rew_choice_count),
            rows(&quest.rew_item, &quest.rew_item_count),
        )
    };
    let details_emotes: Vec<wire::server::quest_giver::QuestDetailsEmote> = (0..quest
        .details_emote_count())
        .map(|slot| wire::server::quest_giver::QuestDetailsEmote {
            emote: quest.details_emote.get(slot).copied().unwrap_or(0),
            delay: quest.details_emote_delay.get(slot).copied().unwrap_or(0),
        })
        .collect();
    wire::server::quest_giver::quest_details(&wire::server::quest_giver::QuestDetails {
        giver,
        quest_id: quest.entry,
        title: &quest.title,
        details: &quest.details,
        objectives: &quest.objectives,
        // Every `SendQuestGiverQuestDetails` call site upstream passes `true`.
        activate_accept: true,
        hidden_rewards,
        choice_rewards: &choice_rewards,
        item_rewards: &item_rewards,
        // upstream: GossipDef.cpp:411 `data << uint32(pQuest->GetRewOrReqMoney())`
        money: quest
            .rew_or_req_money_scaled(rate_drop_money)
            .cast_unsigned(),
        reward_spell: quest.rew_spell,
        details_emotes: &details_emotes,
    })
}

/// The raw fields for the whole 20-slot quest log (login refresh; unoccupied slots zero).
#[must_use]
pub fn full_log_fields(log: &[crate::entities::QuestSlot]) -> Vec<(u16, u32)> {
    let mut fields = Vec::with_capacity(MAX_QUEST_LOG_SIZE * 3);
    for slot in 0..MAX_QUEST_LOG_SIZE {
        match log.get(slot) {
            Some(entry) => fields.extend(log_slot_fields(
                slot,
                entry.quest,
                entry.counts,
                state_of(entry.status),
                timer_field(entry.fail_at),
            )),
            None => fields.extend(log_slot_fields(slot, 0, [0; 4], 0, 0)),
        }
    }
    fields
}

/// Whether `index` is one of the twenty `PLAYER_QUEST_LOG_n_1` quest-id words, the only player
/// fields flagged `UF_FLAG_GROUP_ONLY` (the `_2` counter and `_3` timer words are `PRIVATE`).
///
/// upstream: classic/src/game/Entities/UpdateFields.cpp (:144-182)
#[must_use]
pub fn is_group_only_log_field(index: u16) -> bool {
    let end = QUEST_LOG_BASE + QUEST_LOG_STRIDE * u16::try_from(MAX_QUEST_LOG_SIZE).unwrap_or(0);
    (QUEST_LOG_BASE..end).contains(&index)
        && (index - QUEST_LOG_BASE).is_multiple_of(QUEST_LOG_STRIDE)
}

/// The `UF_FLAG_GROUP_ONLY` half of a quest-log values update: what a party member who sees the
/// player is sent of it.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::_SetUpdateBits` (:813-822) with
/// `GetUpdateFieldFlagsForTarget` granting `UF_FLAG_GROUP_ONLY` (:760-761)
#[must_use]
pub fn group_only_log_fields(fields: &[(u16, u32)]) -> Vec<(u16, u32)> {
    fields
        .iter()
        .copied()
        .filter(|&(index, _)| is_group_only_log_field(index))
        .collect()
}

/// The `UF_FLAG_GROUP_ONLY` fields a party member's create of the player (or a group join's push)
/// carries: each occupied slot's quest id, as `_SetCreateBits` and
/// `MarkUpdateFieldsWithFlagForUpdate` set only non-zero fields.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::_SetCreateBits` (:824-833),
/// `Object::MarkUpdateFieldsWithFlagForUpdate` (:801-811)
#[must_use]
pub fn group_only_create_fields(log: &[crate::entities::QuestSlot]) -> Vec<(u16, u32)> {
    log.iter()
        .take(MAX_QUEST_LOG_SIZE)
        .zip(0_u16..)
        .filter(|(entry, _)| entry.quest != 0)
        .map(|(entry, slot)| (QUEST_LOG_BASE + slot * QUEST_LOG_STRIDE, entry.quest))
        .collect()
}

/// The quest-log state byte for a status. upstream: Player.h `QUEST_STATE_COMPLETE`/`_FAIL`.
#[must_use]
pub fn state_of(status: u8) -> u8 {
    match status {
        s if s == status::COMPLETE => 0x01,
        s if s == status::FAILED => 0x02,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `GetRewOrReqMoney`: a reward is scaled (truncating), a charge and zero pass untouched.
    /// `GetRewMoneyMaxLevel`: zero under `QUEST_FLAGS_NO_MONEY_FROM_XP`, the column otherwise.
    /// upstream: classic/src/game/Quests/QuestDef.cpp:211-217, :227-233
    #[test]
    fn quest_money_words_follow_the_reference_accessors() {
        assert_eq!(rew_or_req_money(1000, 2.0), 2000);
        assert_eq!(rew_or_req_money(1000, 1.5), 1500);
        assert_eq!(rew_or_req_money(3, 0.5), 1);
        assert_eq!(rew_or_req_money(-300, 2.0), -300);
        assert_eq!(rew_or_req_money(0, 2.0), 0);
        assert_eq!(
            rew_money_max_level(585, QUEST_FLAGS_NO_MONEY_FROM_XP | 0x8),
            0
        );
        assert_eq!(rew_money_max_level(585, 0x8), 585);
    }

    /// A quest far above the player is not marked on its giver at all. `Quests.HighLevelHideDiff`
    /// (7) is the window: at level 10 a `min_level` 17 quest still shows the grey `!`, an 18 shows
    /// nothing. The gate is deliberately looser than `can_take`'s `min_level` test — being
    /// under-level is what makes the mark grey, being *far* under-level is what removes it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::CanSeeStartQuest`
    #[test]
    fn a_quest_further_above_the_player_than_the_hide_diff_is_not_marked() {
        // Arrange
        let quest = |min_level, max_level| QuestTemplate {
            entry: 1,
            min_level,
            max_level,
            ..QuestTemplate::default()
        };

        // Act + Assert: the boundary is inclusive on the near side.
        assert!(
            within_high_level_hide(10, &quest(17, 255), 7),
            "exactly HighLevelHideDiff levels above is still shown"
        );
        assert!(
            !within_high_level_hide(10, &quest(18, 255), 7),
            "one past it is hidden entirely"
        );
        assert!(
            within_high_level_hide(10, &quest(60, 255), 60),
            "a large enough diff never hides anything"
        );
        // The other half of the same test: a quest whose own cap the player has passed.
        assert!(
            !within_high_level_hide(30, &quest(1, 29), 7),
            "past the quest's MaxLevel it is hidden however low its MinLevel"
        );
    }

    /// `SendQuestGiverQuestDetails` writes `GetDetailsEmoteCount()` `(emote, delay)` pairs — emote
    /// FIRST, the opposite order from the offer-reward panel — and that count is the LAST non-zero
    /// slot plus one, so a hole in the middle is sent as a zero emote rather than truncating.
    ///
    /// upstream: classic/src/game/Entities/GossipDef.cpp
    /// `PlayerMenu::SendQuestGiverQuestDetails`; classic/src/game/Quests/QuestDef.cpp `Quest::Quest`
    #[test]
    fn the_details_dialog_carries_the_quests_details_emotes() {
        // Arrange: slot 2 is empty but slot 3 is set — the count must still be 3.
        let quest = QuestTemplate {
            entry: 42,
            details_emote: [1, 0, 3, 0],
            details_emote_delay: [10, 20, 30, 40],
            ..QuestTemplate::default()
        };

        // Act
        let (_, body) = quest_details(0, &quest, 1.0, |_| 0);

        // Assert: `count` then `(emote, delay)` triples close the packet.
        let mut want = Vec::new();
        want.extend_from_slice(&3_u32.to_le_bytes());
        for (emote, delay) in [(1_u32, 10_u32), (0, 20), (3, 30)] {
            want.extend_from_slice(&emote.to_le_bytes());
            want.extend_from_slice(&delay.to_le_bytes());
        }
        assert_eq!(
            body.get(body.len() - want.len()..),
            Some(&want[..]),
            "the details emotes close SMSG_QUESTGIVER_QUEST_DETAILS, emote before delay"
        );
        assert_eq!(quest.details_emote_count(), 3);
    }

    /// The two emote counts follow DIFFERENT rules upstream, and the same row reads differently
    /// through each: the details count keeps the last non-zero slot, the offer-reward count stops
    /// at the first zero.
    ///
    /// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::Quest`;
    /// classic/src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverOfferReward`
    #[test]
    fn the_two_emote_counts_are_not_the_same_rule() {
        let hole = QuestTemplate {
            details_emote: [0, 5, 0, 0],
            offer_reward_emote: [0, 5, 0, 0],
            ..QuestTemplate::default()
        };
        assert_eq!(hole.details_emote_count(), 2, "last set index + 1");
        assert_eq!(
            hole.offer_reward_emote_count(),
            0,
            "stops at the first zero"
        );

        let full = QuestTemplate {
            details_emote: [1, 2, 3, 4],
            offer_reward_emote: [1, 2, 3, 4],
            ..QuestTemplate::default()
        };
        assert_eq!(full.details_emote_count(), 4);
        assert_eq!(full.offer_reward_emote_count(), 4);
    }

    #[test]
    fn quest_xp_follows_the_reference_taper() {
        // Arrange: a level-3 quest worth 250 at max level.
        let quest = QuestTemplate {
            quest_level: 3,
            rew_money_max_level: 250,
            ..QuestTemplate::default()
        };

        // Act / Assert: full XP through quest level + 5, then the 0.8/0.6/… taper.
        assert_eq!(quest.xp_value(3), 417, "250 / 0.6 rounded up");
        assert_eq!(quest.xp_value(8), 417, "still full at +5");
        assert_eq!(quest.xp_value(9), 334, "80% at +6");
        assert_eq!(quest.xp_value(13), 42, "10% far above");
    }

    /// The raid gate admits a quest by its `type` column OR its `QUEST_FLAGS_RAID` bit. Upstream
    /// reads only the type, which denies kill credit inside a battleground raid to the 26
    /// Alterac Valley and Arathi Basin quests that carry the bit alone; vMaNGOS reads both. See
    /// `UPSTREAM_BUGS.md` (Battleground quests carrying `QUEST_FLAGS_RAID` get no credit in a raid).
    /// upstream: classic/src/game/Quests/QuestDef.cpp `Quest::IsAllowedInRaid`
    #[test]
    fn raid_gate_admits_the_raid_type_or_the_questflags_bit() {
        // Arrange: 304 type-62 rows vs 389 flag-0x40 rows in the vanilla data, 182 in common.
        let normal = QuestTemplate::default();
        let raid = QuestTemplate {
            quest_type: QUEST_TYPE_RAID,
            ..QuestTemplate::default()
        };
        let flag_only = QuestTemplate {
            flags: QUEST_FLAGS_RAID,
            ..QuestTemplate::default()
        };

        // Act / Assert
        assert!(
            !normal.is_allowed_in_raid_cfg(false),
            "neither raid type, raid flag nor config"
        );
        assert!(
            raid.is_allowed_in_raid_cfg(false),
            "Type == QUEST_TYPE_RAID"
        );
        assert!(
            flag_only.is_allowed_in_raid_cfg(false),
            "questflags 0x40 admits a battleground quest in its raid"
        );
        // `Quests.IgnoreRaid = 1` lifts the gate for every quest.
        assert!(
            normal.is_allowed_in_raid_cfg(true),
            "Quests.IgnoreRaid admits a non-raid quest"
        );
    }

    #[test]
    fn no_money_from_xp_zeroes_the_max_level_money_but_not_the_xp_taper() {
        // Arrange: a level-3 quest worth 250 at max level, with and without the flag. 176 of the
        // 4,245 vanilla templates carry QUEST_FLAGS_NO_MONEY_FROM_XP and 139 of those have a
        // non-zero RewMoneyMaxLevel, so the gate is anything but inert.
        let paying = QuestTemplate {
            quest_level: 3,
            rew_money_max_level: 250,
            ..QuestTemplate::default()
        };
        let flagged = QuestTemplate {
            flags: QUEST_FLAGS_NO_MONEY_FROM_XP,
            ..paying.clone()
        };

        // Act / Assert: the accessor zeroes; the raw field (and hence the XP taper, which upstream
        // reads unguarded) is untouched.
        assert_eq!(paying.max_level_money(), 250, "no flag, full substitute");
        assert_eq!(
            flagged.max_level_money(),
            0,
            "QUEST_FLAGS_NO_MONEY_FROM_XP suppresses the substitute"
        );
        assert_eq!(
            flagged.xp_value(3),
            417,
            "Quest::XPValue reads RewMoneyMaxLevel raw, not the accessor"
        );
    }

    #[test]
    fn sharable_flag_gates_pushing_to_party() {
        let plain = QuestTemplate::default();
        let sharable = QuestTemplate {
            flags: 0x8,
            ..QuestTemplate::default()
        };
        assert!(!plain.is_sharable(), "no sharable flag");
        assert!(sharable.is_sharable(), "QUEST_FLAGS_SHARABLE set");
    }

    fn chain_pair() -> (QuestStore, QuestTemplate, QuestTemplate) {
        let earlier = QuestTemplate {
            entry: 1,
            next_quest_in_chain: 2,
            ..QuestTemplate::default()
        };
        let later = QuestTemplate {
            entry: 2,
            ..QuestTemplate::default()
        };
        let mut store = QuestStore::default();
        store.templates.insert(1, earlier.clone());
        store.templates.insert(2, later.clone());
        store.index_relations();
        (store, earlier, later)
    }

    fn in_log(quest: u32) -> crate::entities::QuestSlot {
        crate::entities::QuestSlot {
            quest,
            status: status::INCOMPLETE,
            counts: [0; 4],
            explored: false,
            fail_at: 0,
        }
    }

    #[test]
    fn taking_the_next_chain_quest_blocks_the_earlier_one() {
        // Arrange: the chain's later quest is already in the log.
        let (store, earlier, _later) = chain_pair();
        let mut player = crate::entities::Player::test_dummy();
        player.quest_log.push(in_log(2));

        // Act / Assert
        assert!(store.chain_blocked(&player, &earlier));
    }

    #[test]
    fn an_active_predecessor_blocks_the_later_chain_quest() {
        // Arrange: the quest that chains into `later` is still active.
        let (store, _earlier, later) = chain_pair();
        let mut player = crate::entities::Player::test_dummy();
        player.quest_log.push(in_log(1));

        // Act / Assert
        assert!(store.chain_blocked(&player, &later));
    }

    #[test]
    fn an_empty_log_leaves_the_chain_clear() {
        // Arrange
        let (store, earlier, later) = chain_pair();
        let player = crate::entities::Player::test_dummy();

        // Act / Assert
        assert!(!store.chain_blocked(&player, &earlier));
        assert!(!store.chain_blocked(&player, &later));
    }

    #[test]
    fn nextquestid_predecessor_gates_the_successor() {
        // Arrange: quest 1 unlocks quest 2 via `nextquestid` (the successor has no own prevquestid).
        let predecessor = QuestTemplate {
            entry: 1,
            next_quest_id: 2,
            ..QuestTemplate::default()
        };
        let successor = QuestTemplate {
            entry: 2,
            ..QuestTemplate::default()
        };
        let mut store = QuestStore::default();
        store.templates.insert(1, predecessor);
        store.templates.insert(2, successor.clone());
        store.index_relations();
        let mut player = crate::entities::Player::test_dummy();

        // Act / Assert: blocked until the predecessor is rewarded.
        assert!(
            store.previous_quest_blocked(&player, &successor),
            "successor is gated behind the nextquestid predecessor"
        );
        player.completed_quests.insert(1);
        assert!(
            !store.previous_quest_blocked(&player, &successor),
            "rewarding the predecessor opens the successor"
        );
    }

    /// A quest unlocked by every member of a NEGATIVE (each-of) exclusive group opens only once
    /// all of them are rewarded. Ashenvale's The Hunt Completed (247) is reached by `nextquestid`
    /// from Sharptalon's Claw (2), Ursangous's Paw (23) and Shadumbra's Head (24), all in group -2.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestPreviousQuest` (the
    /// each-from-all branch)
    #[test]
    fn an_each_of_group_successor_waits_for_every_member() {
        // Arrange
        let mut store = QuestStore::default();
        for entry in [2, 23, 24] {
            store.templates.insert(
                entry,
                QuestTemplate {
                    entry,
                    exclusive_group: -2,
                    next_quest_id: 247,
                    ..QuestTemplate::default()
                },
            );
        }
        let successor = QuestTemplate {
            entry: 247,
            ..QuestTemplate::default()
        };
        store.templates.insert(247, successor.clone());
        store.index_relations();
        let mut player = crate::entities::Player::test_dummy();

        // Act + Assert
        player.completed_quests.insert(2);
        assert!(
            store.previous_quest_blocked(&player, &successor),
            "one of the three is not enough"
        );
        player.completed_quests.insert(23);
        assert!(store.previous_quest_blocked(&player, &successor));
        player.completed_quests.insert(24);
        assert!(
            !store.previous_quest_blocked(&player, &successor),
            "all three rewarded opens The Hunt Completed"
        );
    }

    /// The negative-prerequisite twin: a successor gated on an each-of group being ACTIVE needs
    /// every member in the log at once.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestPreviousQuest`
    /// (`*iter < 0 && IsCurrentQuest(prevId)` + the group walk)
    #[test]
    fn an_active_each_of_group_successor_needs_every_member_in_the_log() {
        // Arrange — 30 and 31 (group -7) each point at 40 with a negative `nextquestid`.
        let mut store = QuestStore::default();
        for entry in [30, 31] {
            store.templates.insert(
                entry,
                QuestTemplate {
                    entry,
                    exclusive_group: -7,
                    next_quest_id: -40,
                    ..QuestTemplate::default()
                },
            );
        }
        let successor = QuestTemplate {
            entry: 40,
            ..QuestTemplate::default()
        };
        store.templates.insert(40, successor.clone());
        store.index_relations();
        let mut player = crate::entities::Player::test_dummy();

        // Act + Assert
        player.quest_log.push(in_log(30));
        assert!(store.previous_quest_blocked(&player, &successor));
        player.quest_log.push(in_log(31));
        assert!(!store.previous_quest_blocked(&player, &successor));
    }

    #[test]
    fn a_same_group_sibling_being_taken_or_done_blocks_the_exclusive_quest() {
        // Arrange: two quests share a positive exclusive group (take-one).
        let a = QuestTemplate {
            entry: 10,
            exclusive_group: 55,
            ..QuestTemplate::default()
        };
        let b = QuestTemplate {
            entry: 11,
            exclusive_group: 55,
            ..QuestTemplate::default()
        };
        let mut store = QuestStore::default();
        store.templates.insert(10, a.clone());
        store.templates.insert(11, b.clone());
        store.index_relations();

        // Clear with an empty log.
        let mut player = crate::entities::Player::test_dummy();
        assert!(!store.exclusive_group_blocked(&player, &a));

        // Completing the sibling blocks `a`; a quest is never blocked by itself.
        player.completed_quests.insert(11);
        assert!(store.exclusive_group_blocked(&player, &a));
        assert!(!store.exclusive_group_blocked(&player, &b));

        // Holding the sibling active blocks it too.
        let mut player = crate::entities::Player::test_dummy();
        player.quest_log.push(in_log(11));
        assert!(store.exclusive_group_blocked(&player, &a));
    }

    #[test]
    fn the_max_reputation_bound_rejects_a_player_sitting_exactly_on_it() {
        // Arrange: `SatisfyQuestReputation` rejects on `GetReputation(fIdMax) >= MaxRepValue` —
        // the bound is exclusive, so standing *equal* to it already disqualifies. 41 vanilla
        // templates carry a `requiredmaxrepfaction`.
        let quest = QuestTemplate {
            entry: 7881,
            required_max_rep_faction: 909,
            required_max_rep_value: 500,
            max_level: u8::MAX,
            ..QuestTemplate::default()
        };
        let mut player = crate::entities::Player::test_dummy();

        // Act / Assert: below the bound takes; exactly on it and above it do not.
        player.reputations.insert(909, 499);
        assert!(can_take(&player, &quest, |_| 0), "499 < 500 takes");
        player.reputations.insert(909, 500);
        assert!(
            !can_take(&player, &quest, |_| 0),
            "standing == MaxRepValue is already too high (>= not >)"
        );
        player.reputations.insert(909, 501);
        assert!(!can_take(&player, &quest, |_| 0), "above the bound");
    }

    #[test]
    fn a_zero_max_level_is_a_real_cap_not_an_absent_one() {
        // Arrange: `SatisfyQuestLevel` compares `level > GetMaxLevel()` with no "0 means unset"
        // escape — a template whose `maxlevel` is 0 is takeable only at level 0, i.e. by nobody.
        // (No vanilla row has maxlevel = 0; the column defaults to 255. This pins the predicate.)
        let capped = QuestTemplate {
            entry: 1,
            max_level: 0,
            ..QuestTemplate::default()
        };
        let uncapped = QuestTemplate {
            entry: 2,
            max_level: 255,
            ..QuestTemplate::default()
        };
        let mut player = crate::entities::Player::test_dummy();
        player.level = 1;

        // Act / Assert
        assert!(
            !can_take(&player, &capped, |_| 0),
            "maxlevel 0 caps everyone out"
        );
        assert!(
            can_take(&player, &uncapped, |_| 0),
            "maxlevel 255 is no cap"
        );
    }

    #[test]
    fn a_second_timed_quest_cannot_be_taken_while_one_is_running() {
        // Arrange: a timed quest, and a player already holding an active timed quest (deadline set).
        // `max_level` must be set explicitly: `QuestTemplate::default()` leaves it 0, and
        // `SatisfyQuestLevel` treats 0 as a real cap (the DB column's default is 255, not 0).
        let timed = QuestTemplate {
            entry: 5,
            limit_time: 600,
            max_level: u8::MAX,
            ..QuestTemplate::default()
        };
        let mut player = crate::entities::Player::test_dummy();
        let mut running = in_log(9);
        running.fail_at = 1_234;
        player.quest_log.push(running);

        // Act / Assert
        assert!(
            !can_take(&player, &timed, |_| 0),
            "one timed quest at a time"
        );

        // A non-timed quest is unaffected.
        let untimed = QuestTemplate {
            entry: 6,
            max_level: u8::MAX,
            ..QuestTemplate::default()
        };
        assert!(
            can_take(&player, &untimed, |_| 0),
            "untimed quests ignore the timer gate"
        );
    }

    #[test]
    fn a_quest_with_no_prerequisites_is_never_previous_blocked() {
        let store = QuestStore::default();
        let quest = QuestTemplate {
            entry: 7,
            ..QuestTemplate::default()
        };
        let player = crate::entities::Player::test_dummy();
        assert!(!store.previous_quest_blocked(&player, &quest));
    }

    #[test]
    fn log_slot_fields_pack_counts_and_state() {
        // Act
        let fields = log_slot_fields(1, 1234, [2, 1, 0, 0], 0x01, 0);

        // Assert: slot 1 starts at base + 3; counts are 6-bit packs; state is byte 3.
        assert_eq!(
            fields,
            vec![(201, 1234), (202, (0x01 << 24) | (1 << 6) | 2), (203, 0)]
        );
    }

    /// [`load_reward_mails`] is a runtime `sqlx::query`, not part of the big checked
    /// `quest_template` macro (widening it would mean regenerating the frozen `.sqlx` cache), so
    /// nothing offline proves the two columns exist or what they decode as. `rewmaildelaysecs` is a
    /// **`bigint`** while `rewmailtemplateid` beside it is an `integer` — reading it as `i32` is
    /// exactly the mistake that has cost this project three production outages, and here it would
    /// abort the whole quest-template load at startup.
    ///
    /// This runs the real statement against the real schema and pins both the count and one known
    /// row (quest 3644 mails template 103 after a day).
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_quest_reward_mail_columns_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // The delay column really is the odd one out; if it is ever narrowed to `integer` this
        // assertion is the warning to change the decode with it.
        let declared: Option<String> = sqlx::query_scalar(
            "SELECT data_type FROM information_schema.columns \
             WHERE table_schema = 'vanilla' AND table_name = 'quest_template' \
               AND column_name = 'rewmaildelaysecs'",
        )
        .fetch_optional(&pool)
        .await?;
        assert_eq!(
            declared.as_deref(),
            Some("bigint"),
            "rewmaildelaysecs must decode as i64, not i32",
        );

        // Act: the production loader.
        let mails = load_reward_mails(&pool).await?;

        // Assert: every quest that promises a reward mail is in the map.
        let expected: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM vanilla.quest_template WHERE rewmailtemplateid <> 0",
        )
        .fetch_one(&pool)
        .await?;
        assert!(expected > 0, "the live data must have reward-mail quests");
        assert_eq!(i64::try_from(mails.len()).unwrap_or(-1), expected);
        // Quest 3644 "Membership Card Renewal": the first reward-mail quest by id.
        assert_eq!(
            mails.get(&3644).copied(),
            Some((103, 86_400)),
            "quest 3644 mails template 103 one day after turn-in"
        );
        Ok(())
    }

    /// [`load_request_items_emotes`] is a runtime `sqlx::query`, so nothing offline proves the four
    /// columns exist or that the two delays decode as the `bigint`s they are. Pins Goretusk Liver
    /// Pie (22): `IncompleteEmote = 4`, `CompleteEmote = 5`, both delays 0.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_request_items_emote_columns_decode_against_the_live_schema() -> anyhow::Result<()>
    {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let emotes = load_request_items_emotes(&pool).await?;

        let expected: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM vanilla.quest_template \
             WHERE incompleteemote <> 0 OR incompleteemotedelay <> 0 \
                OR completeemote <> 0 OR completeemotedelay <> 0",
        )
        .fetch_one(&pool)
        .await?;
        assert!(expected > 0, "the live data must have request-items emotes");
        assert_eq!(i64::try_from(emotes.len()).unwrap_or(-1), expected);
        assert_eq!(
            emotes.get(&22).copied(),
            Some(RequestItemsEmotes {
                incomplete: (4, 0),
                complete: (5, 0),
            }),
            "quest 22 plays emote 4 while incomplete and 5 once completable"
        );
        Ok(())
    }

    /// [`load_breadcrumbs`] is a runtime `sqlx::query`, so nothing offline proves the column exists
    /// or decodes as `i32`. Pins the row count and Westbrook Garrison Needs Help! (239) → 11.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_quest_breadcrumb_column_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: the production loader.
        let breadcrumbs = load_breadcrumbs(&pool).await?;

        // Assert
        let expected: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM vanilla.quest_template WHERE breadcrumbforquestid <> 0",
        )
        .fetch_one(&pool)
        .await?;
        assert!(expected > 0, "the live data must have breadcrumb quests");
        assert_eq!(i64::try_from(breadcrumbs.len()).unwrap_or(-1), expected);
        assert_eq!(breadcrumbs.get(&239).copied(), Some(11));
        Ok(())
    }

    /// A breadcrumb to a breadcrumb registers with both targets, and a breadcrumb loop is cut.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadQuests` (the "Prevent any
    /// breadcrumb loops, and inform target quests of their breadcrumbs" pass)
    #[test]
    fn breadcrumb_chains_reach_every_target_and_loops_are_cut() {
        // Arrange — 1 → 2 → 3 is a chain; 10 ↔ 11 is a loop; 20 names a quest that does not exist.
        let quest = |entry: u32, breadcrumb_for_quest: u32| QuestTemplate {
            entry,
            breadcrumb_for_quest,
            ..QuestTemplate::default()
        };
        let store = QuestStore::from_templates([
            quest(1, 2),
            quest(2, 3),
            quest(3, 0),
            quest(10, 11),
            quest(11, 10),
            quest(20, 999),
        ]);

        // Assert
        assert_eq!(store.dependent_breadcrumbs(2), &[1]);
        let mut into_three = store.dependent_breadcrumbs(3).to_vec();
        into_three.sort_unstable();
        assert_eq!(into_three, vec![1, 2], "1 reaches 3 through 2");
        let looped = [10, 11]
            .iter()
            .filter(|&&entry| {
                store
                    .get(entry)
                    .is_some_and(|q| q.breadcrumb_for_quest != 0)
            })
            .count();
        assert_eq!(looped, 1, "the loop is cut at one link");
        assert_eq!(
            store.get(20).map(|q| q.breadcrumb_for_quest),
            Some(0),
            "a breadcrumb to no quest is cleared"
        );
    }
}
