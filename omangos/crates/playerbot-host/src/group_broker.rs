//! The get-a-group broker and the chat trust check (design D26).
//!
//! **Trust.** Every chat line a bot hears is weighed by [`trust_for`] — the ported
//! `PlayerbotSecurity::LevelFor` over what the map (or, for a whisper from elsewhere, the registry)
//! knows of the sender. A line that is not one of the open verbs needs full trust; a stranger who
//! lacks it is told why by whisper (never on say), at most once per repeat delay.
//!
//! **The broker.** `lfg` said aloud and `need tank / healer / dps [for <dungeon>]` (said or
//! whispered) are heard by many bots at once. Rather than every hearer answering, the map's
//! broker gathers the line from all of them and, before the bots next tick, picks one bot per role
//! the speaker's party still lacks — the nearest that fits (its role, within four levels and the band of the dungeon the
//! call is for, not in a battleground, not serving another human) — and hands only it the command, which it then
//! answers as `LfgAction` does. A role nobody here can take asks the population manager to log a
//! fitting bot in nearby ([`playerbot_world::GroupNeedRequest`]).
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotSecurity.cpp
//! (`LevelFor`, `CheckLevelFor`); the broker has no upstream counterpart — upstream's every bot in
//! earshot ran `LfgAction` on a said `lfg` and the group overfilled.

use std::collections::HashMap;

use playerbot::commands::security::{BotGroupFacts, DenyReason, GearFacts, SecurityFacts};
use playerbot::commands::{BotCommand, ChatOrigin, SecurityLevel, security};
use playerbot::lfg::LevelWindow;
use world_core::bot_host::{BotChat, MapAccess};

/// `CHAT_MSG_WHISPER`.
const CHAT_MSG_WHISPER: u32 = 0x06;

/// A sender's trust with one bot: the tier, and the line they are told when refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Trust {
    /// The tier.
    pub level: SecurityLevel,
    /// The refusal line, `None` with full trust.
    pub refusal: Option<String>,
}

/// What `bot` knows of the sender of `chat`, for [`security::level_for`].
fn security_facts(map: &dyn MapAccess, bot: u64, chat: &BotChat<'_>) -> SecurityFacts {
    let sender = chat.sender;
    let bot_state = map.unit_state(bot);
    let sender_state = map.unit_state(sender);
    let (from_account, from_alliance, from_level, from_guild) = match chat.sender_facts {
        Some(facts) => (
            facts.account_id,
            Some(facts.alliance),
            facts.level,
            facts.guild_id,
        ),
        None => (
            map.bot_account_id(sender),
            sender_state.map(|s| s.team == 0),
            sender_state.map_or(0, |s| u32::from(s.level)),
            map.bot_guild(sender).map_or(0, |(guild, _)| guild),
        ),
    };
    let bot_alliance = bot_state.map(|s| s.team == 0);
    let gear =
        (playerbot::config::get().gearscorecheck && sender_state.is_some()).then(|| GearFacts {
            bot: map.bot_equip_gear_score(bot),
            from: map.bot_equip_gear_score(sender),
            max_player_level: map.max_player_level(),
        });
    let board = playerbot::lfg::board::current();
    SecurityFacts {
        from_is_gm: chat.sender_is_gm,
        same_account: from_account != 0 && from_account == map.bot_account_id(bot),
        grouped: map.bot_group_members(bot).contains(&sender),
        opposing: matches!((bot_alliance, from_alliance), (Some(a), Some(b)) if a != b),
        allow_two_side_group: map.allow_two_side_group(),
        bot_level: bot_state.map_or(0, |s| u32::from(s.level)),
        from_level,
        bot_guild: map.bot_guild(bot).map_or(0, |(guild, _)| guild),
        from_guild,
        gear,
        bot_in_bg_queue: map.bot_in_battleground_queue(bot),
        bot_in_lfg_queue: board
            .queued
            .contains_key(&shared::ObjectGuid::from_raw(bot).counter()),
        bot_group: map.bot_group_context(bot).map(|context| BotGroupFacts {
            full: context.members.len() >= if context.is_raid { 40 } else { 5 },
            bot_is_leader: context.leader == bot,
        }),
        level_check: playerbot::config::get().level_check,
    }
}

/// The sender of `chat`'s trust with `bot`. upstream: `PlayerbotSecurity::LevelFor` and the
/// message `CheckLevelFor` would tell them.
pub(crate) fn trust_for(map: &dyn MapAccess, bot: u64, chat: &BotChat<'_>) -> Trust {
    let facts = security_facts(map, bot, chat);
    let (level, reason) = security::level_for(&facts);
    if level == SecurityLevel::AllowAll {
        return Trust {
            level,
            refusal: None,
        };
    }
    // "I am in a group with X" names the leader only when they are here to be asked.
    let master = (reason == DenyReason::NotLeader)
        .then(|| map.bot_group_context(bot))
        .flatten()
        .map(|context| context.leader)
        .filter(|&leader| map.unit_state(leader).is_some())
        .map(|leader| map.unit_name(leader));
    Trust {
        level,
        refusal: Some(security::refusal_line(
            level,
            reason,
            &facts,
            master.as_deref(),
        )),
    }
}

/// Whether a refusal may be spoken at all: only on a whisper, and never to a bot. upstream:
/// `CheckLevelFor`'s `silent` (`type != CHAT_MSG_WHISPER`) and "Do not report security errors to
/// bots".
pub(crate) fn refusal_is_spoken(chat: &BotChat<'_>, sender_is_bot: bool) -> bool {
    chat.chat_type == CHAT_MSG_WHISPER && !sender_is_bot
}

/// One `lfg` / `need <role>` line, as heard by the bots on this map.
#[derive(Debug, Clone)]
pub(crate) struct LfgCall {
    /// The speaker.
    pub sender: u64,
    /// The line, as typed (merges the hearers of one line).
    pub text: String,
    /// The channel it came on.
    pub origin: ChatOrigin,
    /// The command it parsed to (`Lfg` or `NeedRole`).
    pub command: BotCommand,
    /// Every bot that heard it, with the speaker's trust there.
    pub hearers: Vec<(u64, Trust)>,
    /// It was whispered to the (one) hearer.
    pub whispered: bool,
}

/// The broker's state: the lines heard since the bots last ticked, and when each speaker last had
/// a bot logged in for each role.
#[derive(Debug, Default)]
pub(crate) struct GroupBroker {
    calls: Vec<LfgCall>,
    /// Per (speaker, role, open slots of it when asked): the last login asked for.
    spawned_at: HashMap<(u64, u8, u32), u64>,
}

impl GroupBroker {
    /// `bot` heard `command` from `sender` (the line `text`, on `origin`).
    pub(crate) fn hear(
        &mut self,
        bot: u64,
        sender: u64,
        text: &str,
        origin: ChatOrigin,
        command: BotCommand,
        trust: Trust,
    ) {
        let whispered = origin.chat_type == CHAT_MSG_WHISPER;
        if !whispered
            && let Some(call) = self
                .calls
                .iter_mut()
                .find(|c| !c.whispered && c.sender == sender && c.text == text)
        {
            call.hearers.push((bot, trust));
            return;
        }
        self.calls.push(LfgCall {
            sender,
            text: text.to_owned(),
            origin,
            command,
            hearers: vec![(bot, trust)],
            whispered,
        });
    }

    /// A get-a-group line `sender` said that no bot heard: no bot can answer it here, so its
    /// open roles go to the population manager.
    pub(crate) fn unheard(
        &mut self,
        sender: u64,
        text: &str,
        origin: ChatOrigin,
        command: BotCommand,
    ) {
        self.calls.push(LfgCall {
            sender,
            text: text.to_owned(),
            origin,
            command,
            hearers: Vec::new(),
            whispered: false,
        });
    }

    /// The lines heard since the last call.
    pub(crate) fn take_calls(&mut self) -> Vec<LfgCall> {
        std::mem::take(&mut self.calls)
    }

    /// Whether a bot may be logged in for `sender`'s `role` now, recording it: once per cooldown for
    /// the same open slot. `open` is how many of the role the party still lacked when it asked — a
    /// second `need dps` after the first was served asks for another slot and gets its own login
    /// (live R11: the second of two `need dps` found nobody, fell inside the first one's cooldown and
    /// was never answered), while a speaker repeating one call does not log in a bot per line.
    pub(crate) fn may_spawn(
        &mut self,
        sender: u64,
        role: u8,
        open: u32,
        now_ms: u64,
        cooldown_ms: u64,
    ) -> bool {
        let key = (sender, role, open);
        if self
            .spawned_at
            .get(&key)
            .is_some_and(|&at| now_ms.saturating_sub(at) < cooldown_ms)
        {
            return false;
        }
        self.spawned_at.insert(key, now_ms);
        true
    }
}

/// A speaker's party as the broker counts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpeakerParty {
    /// Every member (the speaker alone when ungrouped).
    pub members: Vec<u64>,
    /// The members on this map other than the speaker, by class and the role their spec plays.
    pub counted: Vec<playerbot::lfg::PartyMember>,
    /// The speaker, the same way (`None` when not readable here).
    pub speaker: Option<playerbot::lfg::PartyMember>,
    /// The party is a raid.
    pub is_raid: bool,
}

/// `speaker`'s party: its members and, for those on this map, the role each plays.
/// upstream: `LfgAction::AllowedClassRoleNr(player, …)`'s member walk (`IsSafe` skips a member not
/// in the world here).
pub(crate) fn party_of(map: &dyn MapAccess, speaker: u64) -> SpeakerParty {
    use playerbot::lfg::{PartyMember, lfg_role_of, player_roles};
    let context = map.bot_group_context(speaker);
    let members: Vec<u64> = context
        .as_ref()
        .map_or_else(|| vec![speaker], |c| c.members.clone());
    let read = |member: u64| {
        let unit = map.unit_state(member)?;
        let tab = map.bot_get_spec_tab(member).unwrap_or_else(|| {
            shared::lfg_roles::highest_talent_tab(unit.class, unit.level, [0; 3])
        });
        Some(PartyMember {
            class: unit.class,
            role: lfg_role_of(player_roles(unit.class, tab)),
        })
    };
    let counted = members
        .iter()
        .filter(|&&member| member != speaker)
        .filter_map(|&member| read(member))
        .collect();
    SpeakerParty {
        members,
        counted,
        speaker: read(speaker),
        is_raid: context.is_some_and(|c| c.is_raid),
    }
}

/// The roles a call asks to fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OpenRoles {
    /// Fill these (one bot each); `dungeon` is the one named.
    Fill {
        /// The open roles asked for, tank first.
        roles: Vec<u8>,
        /// The dungeon named after `for`.
        dungeon: Option<String>,
    },
    /// `lfg <n>` with a size `lfg` does not take.
    BadSize,
    /// Nothing asked for is open.
    None,
}

/// The roles `command` asks for that `party` still lacks: `need <role>` that one role, `lfg [n]`
/// every open role of an `n`-player group (a raid's bare `lfg` reads as 40, `UPSTREAM_BUGS.md`
/// U193 — a raid leader's bare `lfg` asks for five). The speaker counts for `lfg` / `join`
/// (upstream reads their spec) but not for `need <role>`: whoever asks for a role is saying it is
/// missing — a talentless warrior, which the spec rules read as a tank, asking `need tank` means
/// it. upstream: `LfgAction::Execute` / `AllowedClassRoleNr`.
pub(crate) fn open_roles(command: &BotCommand, party: &SpeakerParty) -> OpenRoles {
    let (wanted, size, dungeon) = match command {
        BotCommand::NeedRole { role, dungeon } => (Some(*role), 5, dungeon.clone()),
        BotCommand::Join => (None, if party.is_raid { 40 } else { 5 }, None),
        BotCommand::Lfg(typed) => match typed.as_deref().map(str::parse::<u32>) {
            None => (None, if party.is_raid { 40 } else { 5 }, None),
            Some(Ok(size @ (5 | 10 | 20 | 25 | 40))) => (None, size, None),
            Some(_) => return OpenRoles::BadSize,
        },
        _ => return OpenRoles::None,
    };
    let mut counted = party.counted.clone();
    if wanted.is_none() {
        counted.extend(party.speaker);
    }
    let slots = playerbot::lfg::slots_left(size, &counted);
    let roles: Vec<u8> = match wanted {
        Some(role) => (slots.left(role) > 0).then_some(role).into_iter().collect(),
        None => slots.open_roles(),
    };
    if roles.is_empty() {
        OpenRoles::None
    } else {
        OpenRoles::Fill { roles, dungeon }
    }
}

/// A bot the broker may hand a role to.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent gates of one candidate, each a predicate `fits` reads"
)]
pub(crate) struct Candidate {
    /// The bot.
    pub bot: u64,
    /// Its LFG role.
    pub role: u8,
    /// Its level.
    pub level: u32,
    /// It is in a battleground or its queue.
    pub battleground: bool,
    /// It serves a human master already.
    pub serves_human: bool,
    /// It is already in the speaker's party.
    pub in_party: bool,
    /// Squared distance to the speaker.
    pub dist_sq: f32,
    /// It is alive: not a corpse, not a ghost on its way back.
    pub alive: bool,
    /// It carries Resurrection Sickness: a quarter of itself for up to ten minutes.
    pub sick: bool,
}

impl Candidate {
    /// Whether it may take `role` for a call taking `window`'s levels (`lfg`'s gates).
    fn fits(&self, role: u8, window: LevelWindow) -> bool {
        self.role == role
            && self.alive
            && !self.sick
            && window.admits(self.level)
            && !self.battleground
            && !self.serves_human
            && !self.in_party
    }
}

/// One bot per open role — the nearest that fits — and the roles nobody here can take.
pub(crate) fn pick_one_per_role(
    open_roles: &[u8],
    candidates: &[Candidate],
    window: LevelWindow,
) -> (Vec<(u8, u64)>, Vec<u8>) {
    let mut picked: Vec<(u8, u64)> = Vec::new();
    let mut unfilled = Vec::new();
    for &role in open_roles {
        let best = candidates
            .iter()
            .filter(|c| c.fits(role, window))
            .filter(|c| picked.iter().all(|&(_, bot)| bot != c.bot))
            .min_by(|a, b| a.dist_sq.total_cmp(&b.dist_sq));
        match best {
            Some(candidate) => picked.push((role, candidate.bot)),
            None => unfilled.push(role),
        }
    }
    (picked, unfilled)
}

/// [`pick_one_per_role`] over `near` (the bots that heard the speaker), then the roles still
/// open over `far` (every other bot on the map), never one bot twice.
pub(crate) fn pick_with_fallback(
    open_roles: &[u8],
    near: &[Candidate],
    far: &[Candidate],
    window: LevelWindow,
) -> (Vec<(u8, u64)>, Vec<u8>) {
    let (mut picked, unfilled) = pick_one_per_role(open_roles, near, window);
    if unfilled.is_empty() {
        return (picked, unfilled);
    }
    let rest: Vec<Candidate> = far
        .iter()
        .copied()
        .filter(|c| picked.iter().all(|&(_, bot)| bot != c.bot))
        .collect();
    let (more, still) = pick_one_per_role(&unfilled, &rest, window);
    picked.extend(more);
    (picked, still)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::lfg_roles::{ROLE_DAMAGE, ROLE_HEALER, ROLE_TANK};

    fn candidate(bot: u64, role: u8, level: u32, dist_sq: f32) -> Candidate {
        Candidate {
            bot,
            role,
            level,
            battleground: false,
            serves_human: false,
            in_party: false,
            dist_sq,
            alive: true,
            sick: false,
        }
    }

    #[test]
    fn the_broker_picks_the_nearest_fitting_bot_per_open_role_and_only_one() {
        let candidates = [
            candidate(1, ROLE_TANK, 20, 900.0),
            candidate(2, ROLE_TANK, 21, 100.0),
            candidate(3, ROLE_HEALER, 19, 400.0),
            candidate(4, ROLE_DAMAGE, 20, 50.0),
            candidate(5, ROLE_DAMAGE, 20, 10.0),
        ];
        let (picked, unfilled) = pick_one_per_role(
            &[ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE],
            &candidates,
            LevelWindow::of(20),
        );
        assert_eq!(
            picked,
            vec![(ROLE_TANK, 2), (ROLE_HEALER, 3), (ROLE_DAMAGE, 5)]
        );
        assert!(unfilled.is_empty());
    }

    /// A role no hearer fits goes to the nearest fitting bot elsewhere on the map before a login.
    #[test]
    fn a_role_no_hearer_fits_falls_back_to_a_bot_out_of_earshot() {
        let near = [candidate(1, ROLE_DAMAGE, 20, 10.0)];
        let far = [
            candidate(2, ROLE_TANK, 20, 9_000.0),
            candidate(3, ROLE_TANK, 21, 4_000.0),
        ];
        let (picked, unfilled) = pick_with_fallback(
            &[ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE],
            &near,
            &far,
            LevelWindow::of(20),
        );
        assert_eq!(picked, vec![(ROLE_DAMAGE, 1), (ROLE_TANK, 3)]);
        assert_eq!(unfilled, vec![ROLE_HEALER]);
    }

    /// A call for the Deadmines (17-26) passes over a nearer level-16 healer for a level-18 one: the
    /// stone's band narrows the four-level window (R10: the group got an L16 DPS for 17-20 elites).
    #[test]
    fn a_call_for_a_dungeon_picks_inside_its_band() {
        let candidates = [
            candidate(1, ROLE_HEALER, 16, 1.0),
            candidate(2, ROLE_HEALER, 18, 50.0),
        ];
        let window = LevelWindow {
            requester_level: 20,
            band: Some((17, 26)),
            band_top: false,
        };
        let (picked, _) = pick_one_per_role(&[ROLE_HEALER], &candidates, window);
        assert_eq!(picked, vec![(ROLE_HEALER, 2)]);
        let (picked, _) = pick_one_per_role(&[ROLE_HEALER], &candidates, LevelWindow::of(20));
        assert_eq!(picked, vec![(ROLE_HEALER, 1)], "no dungeon: the nearest");
    }

    #[test]
    fn a_role_nobody_fits_is_left_for_a_login() {
        let candidates = [
            candidate(1, ROLE_TANK, 30, 1.0),
            Candidate {
                serves_human: true,
                ..candidate(2, ROLE_HEALER, 20, 1.0)
            },
            Candidate {
                battleground: true,
                ..candidate(3, ROLE_HEALER, 20, 1.0)
            },
        ];
        let (picked, unfilled) =
            pick_one_per_role(&[ROLE_TANK, ROLE_HEALER], &candidates, LevelWindow::of(20));
        assert!(
            picked.is_empty(),
            "too high, serving a human, queued for a BG"
        );
        assert_eq!(unfilled, vec![ROLE_TANK, ROLE_HEALER]);
    }

    /// R13: a dead bot — a corpse, or a ghost running back — never answers a call, however near.
    #[test]
    fn a_dead_bot_never_answers_a_call() {
        let candidates = [
            Candidate {
                alive: false,
                ..candidate(1, ROLE_TANK, 20, 1.0)
            },
            candidate(2, ROLE_TANK, 20, 900.0),
        ];
        let (picked, _) = pick_one_per_role(&[ROLE_TANK], &candidates, LevelWindow::of(20));
        assert_eq!(picked, vec![(ROLE_TANK, 2)]);
        let (picked, unfilled) =
            pick_one_per_role(&[ROLE_TANK], &candidates[..1], LevelWindow::of(20));
        assert!(picked.is_empty());
        assert_eq!(unfilled, vec![ROLE_TANK], "left for a login instead");
    }

    /// R13: a bot carrying Resurrection Sickness never answers a call either — the group would
    /// stand at the entrance for up to ten minutes waiting it out.
    #[test]
    fn a_resurrection_sick_bot_never_answers_a_call() {
        let candidates = [
            Candidate {
                sick: true,
                ..candidate(1, ROLE_DAMAGE, 20, 1.0)
            },
            candidate(2, ROLE_DAMAGE, 20, 900.0),
        ];
        let (picked, _) = pick_one_per_role(&[ROLE_DAMAGE], &candidates, LevelWindow::of(20));
        assert_eq!(picked, vec![(ROLE_DAMAGE, 2)]);
    }

    #[test]
    fn hearers_of_one_said_line_merge_but_a_whisper_stands_alone() {
        let trust = Trust {
            level: SecurityLevel::Invite,
            refusal: None,
        };
        let say = ChatOrigin::new(0x01, 0);
        let whisper = ChatOrigin::new(0x06, 0);
        let need = BotCommand::NeedRole {
            role: ROLE_TANK,
            dungeon: None,
        };
        let mut broker = GroupBroker::default();
        broker.hear(10, 99, "need tank", say, need.clone(), trust.clone());
        broker.hear(11, 99, "need tank", say, need.clone(), trust.clone());
        broker.hear(12, 99, "need tank", whisper, need, trust);
        let calls = broker.take_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls.first().map(|c| c.hearers.len()), Some(2));
        assert!(broker.take_calls().is_empty());
    }

    /// A said `join` fills like a bare `lfg` (one bot per open role, never every hearer); a line
    /// nobody heard still becomes a call, with no hearers, whose roles all go to logins.
    #[test]
    fn a_said_join_fills_like_lfg_and_an_unheard_line_still_calls() {
        let lone_mage = SpeakerParty {
            members: vec![99],
            counted: Vec::new(),
            speaker: Some(playerbot::lfg::PartyMember {
                class: shared::lfg_roles::CLASS_MAGE,
                role: ROLE_DAMAGE,
            }),
            is_raid: false,
        };
        assert_eq!(
            open_roles(&BotCommand::Join, &lone_mage),
            OpenRoles::Fill {
                roles: vec![ROLE_TANK, ROLE_HEALER, ROLE_DAMAGE],
                dungeon: None
            }
        );
        let mut broker = GroupBroker::default();
        broker.unheard(
            99,
            "need tank",
            ChatOrigin::new(0x05, 0),
            BotCommand::NeedRole {
                role: ROLE_TANK,
                dungeon: None,
            },
        );
        let calls = broker.take_calls();
        assert_eq!(calls.len(), 1);
        assert!(calls.first().is_some_and(|c| c.hearers.is_empty()));
        let (picked, unfilled) = pick_one_per_role(&[ROLE_TANK], &[], LevelWindow::of(20));
        assert!(picked.is_empty());
        assert_eq!(unfilled, vec![ROLE_TANK]);
    }

    /// A talentless warrior reads as a tank by spec; `need tank` from them still asks for a tank,
    /// while their bare `lfg` counts them in the tank slot.
    #[test]
    fn need_role_does_not_count_the_speaker_against_it() {
        let warrior = SpeakerParty {
            members: vec![99],
            counted: Vec::new(),
            speaker: Some(playerbot::lfg::PartyMember {
                class: shared::lfg_roles::CLASS_WARRIOR,
                role: ROLE_TANK,
            }),
            is_raid: false,
        };
        let need_tank = BotCommand::NeedRole {
            role: ROLE_TANK,
            dungeon: None,
        };
        assert_eq!(
            open_roles(&need_tank, &warrior),
            OpenRoles::Fill {
                roles: vec![ROLE_TANK],
                dungeon: None
            }
        );
        assert_eq!(
            open_roles(&BotCommand::Lfg(None), &warrior),
            OpenRoles::Fill {
                roles: vec![ROLE_HEALER, ROLE_DAMAGE],
                dungeon: None
            }
        );
    }

    #[test]
    fn a_speaker_gets_one_login_per_role_per_cooldown() {
        let mut broker = GroupBroker::default();
        assert!(broker.may_spawn(99, ROLE_TANK, 1, 0, 60_000));
        assert!(!broker.may_spawn(99, ROLE_TANK, 1, 59_999, 60_000));
        assert!(broker.may_spawn(99, ROLE_HEALER, 1, 59_999, 60_000));
        assert!(broker.may_spawn(99, ROLE_TANK, 1, 60_000, 60_000));
    }

    /// Two `need dps` in a row, the first served by a login: the second asks for the next slot and
    /// gets a login of its own inside the first one's cooldown; repeating it does not.
    #[test]
    fn a_second_slot_of_a_role_gets_its_own_login() {
        let mut broker = GroupBroker::default();
        assert!(broker.may_spawn(99, ROLE_DAMAGE, 3, 0, 60_000));
        assert!(broker.may_spawn(99, ROLE_DAMAGE, 2, 4_000, 60_000));
        assert!(!broker.may_spawn(99, ROLE_DAMAGE, 2, 9_000, 60_000));
    }

    #[test]
    fn the_login_window_is_four_levels_either_way_inside_the_stones_band() {
        let spawn_window = |level: u32, band: Option<(u32, u32)>| {
            LevelWindow {
                requester_level: level,
                band,
                band_top: false,
            }
            .login_window()
        };
        assert_eq!(spawn_window(20, None), Some((16, 24)));
        assert_eq!(spawn_window(20, Some((17, 26))), Some((17, 24)));
        assert_eq!(spawn_window(60, None), Some((60, 60)));
        assert_eq!(spawn_window(10, Some((17, 26))), None);
        assert_eq!(spawn_window(2, None), Some((1, 6)));
    }

    /// `dungeon_band_top`: a call for the Deadmines (17-26) takes only level-26 bots, whatever the
    /// player's own level, and logs one in at 26 when none is here.
    #[test]
    fn a_band_top_call_takes_the_top_of_the_stones_band() {
        let window = LevelWindow {
            requester_level: 20,
            band: Some((17, 26)),
            band_top: true,
        };
        assert_eq!(window.login_window(), Some((26, 26)));
        let candidates = [
            candidate(1, ROLE_TANK, 24, 1.0),
            candidate(2, ROLE_TANK, 26, 50.0),
        ];
        let (picked, _) = pick_one_per_role(&[ROLE_TANK], &candidates, window);
        assert_eq!(picked, vec![(ROLE_TANK, 2)]);
    }
}
