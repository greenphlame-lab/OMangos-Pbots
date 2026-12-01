//! Chat-command trust: how far a player may drive a bot, and the line a refused player is told.
//!
//! A GM, the bot's own account and anyone grouped with the bot may do everything (`ALLOW_ALL`).
//! A stranger is weighed: an enemy is refused outright, a player too far below the bot's level, in
//! worse gear (when that check is on) or asking a bot that is waiting in a battleground or dungeon
//! queue may only talk; an ungrouped bot, or one leading a group with room, can be invited; a bot
//! in someone else's group, or in a full one, only takes guild business. The tier and its reason
//! drive the refusal line, which is whispered (never said aloud) and not repeated to the same
//! player within the repeat delay.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotSecurity.{h,cpp}
//! (`PlayerbotSecurity::LevelFor`, `PlayerbotSecurity::CheckLevelFor`) and
//! classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp `PlayerbotAI::IsAllowedCommand` /
//! `PlayerbotAI::HandleCommand` (the two `CheckLevelFor` gates).

use std::collections::HashMap;

use super::SecurityLevel;

/// Why a player was given less than full trust. upstream: `DenyReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DenyReason {
    /// No reason recorded. upstream: `PLAYERBOT_DENY_NONE`.
    None,
    /// The player is too far below the bot's level. upstream: `PLAYERBOT_DENY_LOW_LEVEL`.
    LowLevel,
    /// The player's gear score is too far below the bot's. upstream: `PLAYERBOT_DENY_GEARSCORE`.
    GearScore,
    /// The player is on the other side. upstream: `PLAYERBOT_DENY_OPPOSING`.
    Opposing,
    /// The bot is free: invite it first. upstream: `PLAYERBOT_DENY_INVITE`.
    Invite,
    /// The bot is in a full group. upstream: `PLAYERBOT_DENY_FULL_GROUP`.
    FullGroup,
    /// The bot is in someone else's group. upstream: `PLAYERBOT_DENY_NOT_LEADER`.
    NotLeader,
    /// The bot leads a group with room. upstream: `PLAYERBOT_DENY_IS_LEADER`.
    IsLeader,
    /// The bot waits in a battleground queue. upstream: `PLAYERBOT_DENY_BG`.
    Battleground,
    /// The bot waits in the dungeon (meeting-stone) queue. upstream: `PLAYERBOT_DENY_LFG`.
    Lfg,
}

/// The bot's own group, as the trust check sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotGroupFacts {
    /// The group has no free slot. upstream: `Group::IsFull`.
    pub full: bool,
    /// The bot leads it. upstream: `group->GetLeaderGuid() == bot->GetObjectGuid()`.
    pub bot_is_leader: bool,
}

/// The two gear scores and the realm's level cap, for the optional gear check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GearFacts {
    /// The bot's equipped gear score. upstream: `GetEquipGearScore(bot, false, false)`.
    pub bot: u32,
    /// The player's equipped gear score.
    pub from: u32,
    /// `CONFIG_UINT32_MAX_PLAYER_LEVEL`.
    pub max_player_level: u32,
}

/// Everything [`level_for`] weighs about a player and a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per `LevelFor` read, mirroring the upstream checks one to one"
)]
pub struct SecurityFacts {
    /// The player's account is a GM tier. upstream: `GetSecurity() >= SEC_GAMEMASTER`.
    pub from_is_gm: bool,
    /// The player owns the bot's account (an alt). upstream: `GetAccountId() == account`.
    pub same_account: bool,
    /// The bot is in the player's group. upstream: the `from->GetGroup()` member walk.
    pub grouped: bool,
    /// The player is on the other side. upstream: `PlayerbotAI::IsOpposing`.
    pub opposing: bool,
    /// `AllowTwoSide.Interaction.Group`: cross-faction grouping is allowed.
    pub allow_two_side_group: bool,
    /// The bot's level.
    pub bot_level: u32,
    /// The player's level.
    pub from_level: u32,
    /// The bot's guild id (`0` = none).
    pub bot_guild: u32,
    /// The player's guild id (`0` = none).
    pub from_guild: u32,
    /// The gear scores, `None` when the gear check is off (`AiPlayerbot.GearScoreCheck = 0`, the
    /// default) or the player's gear is not readable here.
    pub gear: Option<GearFacts>,
    /// The bot waits in a battleground queue. upstream: `Player::InBattleGroundQueue`.
    pub bot_in_bg_queue: bool,
    /// The bot waits in the meeting-stone queue. upstream: `LFGQueue::IsPlayerInQueue`.
    pub bot_in_lfg_queue: bool,
    /// The bot's group, `None` when it has none.
    pub bot_group: Option<BotGroupFacts>,
    /// How many levels the bot may be above the player before it only talks
    /// (`AiPlayerbot.LevelCheck`). upstream: `sPlayerbotAIConfig.levelCheck`.
    pub level_check: i32,
}

impl SecurityFacts {
    /// Shares a guild with the player — the exemption on the level / queue refusals.
    /// upstream: `!bot->GetGuildId() || bot->GetGuildId() != from->GetGuildId()`.
    fn same_guild(&self) -> bool {
        self.bot_guild != 0 && self.bot_guild == self.from_guild
    }
}

/// The trust tier the player gets with the bot, and why it is not more.
/// upstream: `PlayerbotSecurity::LevelFor` (`ignoreGroup = false`).
#[must_use]
pub fn level_for(facts: &SecurityFacts) -> (SecurityLevel, DenyReason) {
    // A GM, or the bot's own account.
    if facts.from_is_gm || facts.same_account {
        return (SecurityLevel::AllowAll, DenyReason::None);
    }
    // The player's own group holds the bot.
    if facts.grouped {
        return (SecurityLevel::AllowAll, DenyReason::None);
    }
    if facts.opposing {
        if facts.allow_two_side_group {
            return (SecurityLevel::AllowAll, DenyReason::None);
        }
        return (SecurityLevel::DenyAll, DenyReason::Opposing);
    }
    let level_gap = i64::from(facts.bot_level) - i64::from(facts.from_level);
    if level_gap > i64::from(facts.level_check) && !facts.same_guild() {
        return (SecurityLevel::Talk, DenyReason::LowLevel);
    }
    if let Some(gear) = facts.gear
        && gear_too_low(gear, facts.bot_level, facts.from_level).is_some()
    {
        return (SecurityLevel::Talk, DenyReason::GearScore);
    }
    if facts.bot_in_bg_queue && !facts.same_guild() {
        return (SecurityLevel::Talk, DenyReason::Battleground);
    }
    if facts.bot_in_lfg_queue && !facts.same_guild() {
        return (SecurityLevel::Talk, DenyReason::Lfg);
    }
    match facts.bot_group {
        None => (SecurityLevel::Invite, DenyReason::Invite),
        Some(group) if group.full => (SecurityLevel::Guild, DenyReason::FullGroup),
        Some(group) if !group.bot_is_leader => (SecurityLevel::Guild, DenyReason::NotLeader),
        Some(_) => (SecurityLevel::Invite, DenyReason::IsLeader),
    }
}

/// `Some((diff_pct, required_pct))` when the player's gear score is too far below the bot's:
/// only past level 15, and only when the gap, as a percentage of the bot's score, reaches
/// `12 × level cap / player level` percent. upstream: `LevelFor`'s `gearscorecheck` arm.
fn gear_too_low(gear: GearFacts, bot_level: u32, from_level: u32) -> Option<(u32, u32)> {
    if gear.bot == 0 || bot_level <= 15 || gear.bot <= gear.from || from_level == 0 {
        return None;
    }
    let diff = 100 * (gear.bot - gear.from) / gear.bot;
    let required = 12 * gear.max_player_level / from_level;
    (diff >= required).then_some((diff, required))
}

/// The line a player refused at `level` for `reason` is whispered. `group_master` names the
/// leader of the bot's group when the player may safely be pointed at them.
/// upstream: `PlayerbotSecurity::CheckLevelFor`'s message switch.
#[must_use]
pub fn refusal_line(
    level: SecurityLevel,
    reason: DenyReason,
    facts: &SecurityFacts,
    group_master: Option<&str>,
) -> String {
    match level {
        SecurityLevel::DenyAll => "I'm kind of busy now".to_owned(),
        SecurityLevel::Talk | SecurityLevel::Guild => match reason {
            DenyReason::None => "I'll do it later".to_owned(),
            DenyReason::LowLevel => format!(
                "You are too low level: |cffff0000{}|cffffffff/|cff00ff00{}",
                facts.from_level, facts.bot_level
            ),
            DenyReason::GearScore => {
                let (diff, required) = facts
                    .gear
                    .and_then(|gear| gear_too_low(gear, facts.bot_level, facts.from_level))
                    .unwrap_or((0, 0));
                let (from_gs, bot_gs) = facts.gear.map_or((0, 0), |gear| (gear.from, gear.bot));
                format!(
                    "Your gearscore is too low: |cffff0000{from_gs}|cffffffff/|cff00ff00{bot_gs} \
                     |cffff0000{diff}%|cffffffff/|cff00ff00{required}%"
                )
            }
            DenyReason::Opposing => "You are the enemy".to_owned(),
            DenyReason::Invite => "Invite me to your group first".to_owned(),
            DenyReason::FullGroup => "I am in a full group. Will do it later".to_owned(),
            DenyReason::IsLeader => {
                "I am currently leading a group. I can invite you if you want.".to_owned()
            }
            DenyReason::NotLeader => match group_master {
                Some(name) => {
                    format!("I am in a group with {name}. You can ask him for invite.")
                }
                None => "I am in a group with someone else".to_owned(),
            },
            DenyReason::Battleground => "I am in a queue for BG. Will do it later".to_owned(),
            DenyReason::Lfg => "I am in a queue for dungeon. Will do it later".to_owned(),
        },
        SecurityLevel::Invite => "Invite me to your group first".to_owned(),
        SecurityLevel::AllowAll => "I can't do that".to_owned(),
    }
}

/// Whether `text` is one of the verbs anyone may use on a bot, whatever their trust — the group
/// verbs each action weighs for itself (`invite`, `join`, `lfg`) and the `who` / `where` queries —
/// plus this port's get-a-group phrases (`inv`, `need tank / healer / dps …`, design D26). The
/// rest of upstream's list (`leave`, `wts`, `sendmail`, `guild invite`, `guild leave`) rides the
/// ordinary trust check here: `LeaveGroupAction`'s own guard (a stranger may not pull a human's
/// bot out of its group) and the others' checks are not part of this port, and an open `leave`
/// without that guard would let anyone empty a human's party.
/// upstream: `PlayerbotAI::IsAllowedCommand` (a prefix match on the raw text).
#[must_use]
pub fn is_unsecured_command(text: &str) -> bool {
    const PREFIXES: &[&str] = &["who", "where", "invite", "join", "lfg", "need "];
    let lower = text.trim().to_lowercase();
    lower == "inv" || PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
}

/// The bot's memory of what it last told each player, so a repeated request is not answered with
/// the same refusal more than once per repeat delay. upstream: `PlayerbotSecurity::whispers` +
/// `sPlayerbotAIConfig.repeatDelay`.
#[derive(Debug, Default)]
pub struct RefusalMemory {
    told: HashMap<(u64, String), u64>,
}

impl RefusalMemory {
    /// Whether `line` may be told to `player` at `now_ms` (and, if so, remembers it).
    pub fn may_tell(&mut self, player: u64, line: &str, now_ms: u64, repeat_delay_ms: u64) -> bool {
        let key = (player, line.to_owned());
        if let Some(&at) = self.told.get(&key)
            && now_ms.saturating_sub(at) < repeat_delay_ms
        {
            return false;
        }
        self.told.insert(key, now_ms);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A free level-20 bot and an ungrouped level-20 stranger on its side, no queues, no gear check.
    fn stranger() -> SecurityFacts {
        SecurityFacts {
            from_is_gm: false,
            same_account: false,
            grouped: false,
            opposing: false,
            allow_two_side_group: false,
            bot_level: 20,
            from_level: 20,
            bot_guild: 0,
            from_guild: 0,
            gear: None,
            bot_in_bg_queue: false,
            bot_in_lfg_queue: false,
            bot_group: None,
            level_check: 4,
        }
    }

    #[test]
    fn a_gm_an_alt_and_a_groupmate_may_do_everything() {
        for facts in [
            SecurityFacts {
                from_is_gm: true,
                opposing: true,
                ..stranger()
            },
            SecurityFacts {
                same_account: true,
                ..stranger()
            },
            SecurityFacts {
                grouped: true,
                bot_level: 60,
                ..stranger()
            },
        ] {
            assert_eq!(
                level_for(&facts),
                (SecurityLevel::AllowAll, DenyReason::None)
            );
        }
    }

    #[test]
    fn an_enemy_is_refused_unless_two_side_groups_are_on() {
        let enemy = SecurityFacts {
            opposing: true,
            ..stranger()
        };
        assert_eq!(
            level_for(&enemy),
            (SecurityLevel::DenyAll, DenyReason::Opposing)
        );
        let allowed = SecurityFacts {
            allow_two_side_group: true,
            ..enemy
        };
        assert_eq!(level_for(&allowed).0, SecurityLevel::AllowAll);
        assert_eq!(
            refusal_line(SecurityLevel::DenyAll, DenyReason::Opposing, &enemy, None),
            "I'm kind of busy now"
        );
    }

    #[test]
    fn a_player_too_far_below_the_bot_may_only_talk_unless_guilded_with_it() {
        let low = SecurityFacts {
            from_level: 15,
            ..stranger()
        };
        assert_eq!(level_for(&low), (SecurityLevel::Talk, DenyReason::LowLevel));
        assert_eq!(
            refusal_line(SecurityLevel::Talk, DenyReason::LowLevel, &low, None),
            "You are too low level: |cffff000015|cffffffff/|cff00ff0020"
        );
        // Exactly `level_check` below still passes; a guildmate is exempt.
        let edge = SecurityFacts {
            from_level: 16,
            ..stranger()
        };
        assert_eq!(level_for(&edge).1, DenyReason::Invite);
        let guildmate = SecurityFacts {
            bot_guild: 7,
            from_guild: 7,
            ..low
        };
        assert_eq!(level_for(&guildmate).1, DenyReason::Invite);
    }

    #[test]
    fn worse_gear_only_counts_when_the_check_is_on_and_past_level_15() {
        // 100 vs 80: a 20% gap; the bar is 12 × 60 / 30 = 24%, so a level-30 player passes...
        let gear = GearFacts {
            bot: 100,
            from: 80,
            max_player_level: 60,
        };
        let passes = SecurityFacts {
            gear: Some(gear),
            bot_level: 30,
            from_level: 30,
            ..stranger()
        };
        assert_eq!(level_for(&passes).1, DenyReason::Invite);
        // ...a level-40 player (bar 18%) does not.
        let fails = SecurityFacts {
            bot_level: 40,
            from_level: 40,
            ..passes
        };
        assert_eq!(
            level_for(&fails),
            (SecurityLevel::Talk, DenyReason::GearScore)
        );
        assert_eq!(
            refusal_line(SecurityLevel::Talk, DenyReason::GearScore, &fails, None),
            "Your gearscore is too low: |cffff000080|cffffffff/|cff00ff00100 \
             |cffff000020%|cffffffff/|cff00ff0018%"
        );
    }

    #[test]
    fn a_queued_bot_puts_a_stranger_off() {
        let bg = SecurityFacts {
            bot_in_bg_queue: true,
            ..stranger()
        };
        assert_eq!(
            level_for(&bg),
            (SecurityLevel::Talk, DenyReason::Battleground)
        );
        let lfg = SecurityFacts {
            bot_in_lfg_queue: true,
            ..stranger()
        };
        assert_eq!(level_for(&lfg), (SecurityLevel::Talk, DenyReason::Lfg));
        assert_eq!(
            refusal_line(SecurityLevel::Talk, DenyReason::Lfg, &lfg, None),
            "I am in a queue for dungeon. Will do it later"
        );
    }

    #[test]
    fn a_grouped_bot_answers_by_its_place_in_the_group() {
        let free = stranger();
        assert_eq!(
            level_for(&free),
            (SecurityLevel::Invite, DenyReason::Invite)
        );
        let full = SecurityFacts {
            bot_group: Some(BotGroupFacts {
                full: true,
                bot_is_leader: true,
            }),
            ..stranger()
        };
        assert_eq!(
            level_for(&full),
            (SecurityLevel::Guild, DenyReason::FullGroup)
        );
        let member = SecurityFacts {
            bot_group: Some(BotGroupFacts {
                full: false,
                bot_is_leader: false,
            }),
            ..stranger()
        };
        assert_eq!(
            level_for(&member),
            (SecurityLevel::Guild, DenyReason::NotLeader)
        );
        assert_eq!(
            refusal_line(
                SecurityLevel::Guild,
                DenyReason::NotLeader,
                &member,
                Some("Arthas")
            ),
            "I am in a group with Arthas. You can ask him for invite."
        );
        let leader = SecurityFacts {
            bot_group: Some(BotGroupFacts {
                full: false,
                bot_is_leader: true,
            }),
            ..stranger()
        };
        assert_eq!(
            level_for(&leader),
            (SecurityLevel::Invite, DenyReason::IsLeader)
        );
        assert_eq!(
            refusal_line(SecurityLevel::Invite, DenyReason::Invite, &free, None),
            "Invite me to your group first"
        );
    }

    #[test]
    fn the_group_verbs_and_phrases_are_open_to_anyone() {
        for text in [
            "invite",
            "invite me",
            "inv",
            "join",
            "lfg",
            "lfg 10",
            "who",
            "where",
            "need tank",
            "Need healer for Deadmines",
        ] {
            assert!(is_unsecured_command(text), "{text} should be open");
        }
        for text in ["inventory", "attack", "follow", "hello", "needy", "leave"] {
            assert!(!is_unsecured_command(text), "{text} needs trust");
        }
    }

    #[test]
    fn a_refusal_is_not_repeated_within_the_delay() {
        let mut memory = RefusalMemory::default();
        assert!(memory.may_tell(1, "Invite me to your group first", 0, 5_000));
        assert!(!memory.may_tell(1, "Invite me to your group first", 4_999, 5_000));
        assert!(memory.may_tell(2, "Invite me to your group first", 4_999, 5_000));
        assert!(memory.may_tell(1, "Invite me to your group first", 5_000, 5_000));
    }
}
