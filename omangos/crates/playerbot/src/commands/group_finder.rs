//! The group verbs anyone may use on a bot — `invite` / `inv`, `join`, `lfg [size]` and the
//! get-a-group phrase `need <role> [for <dungeon>]` (design D26): each weighs the speaker itself.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/InviteToGroupAction.{h,cpp}
//! (`InviteToGroupAction::Execute`, `JoinGroupAction::Execute`, `LfgAction::Execute`).

use super::{PendingCommand, SecurityLevel, reply};
use crate::bot::state::BotState;
use crate::lfg::{
    LfgAnswer, LfgCandidate, LfgRequest, MeetUp, PartyMember, joining_line, lfg_answer,
    lfg_role_of, player_roles, stone_named,
};
use playerbot_world::{PartyView, UnitHandle, World};

/// The LFG role `unit` plays by its spec: its dominant talent tab, or its class's default tab when
/// the tab cannot be read. upstream: `IsTank(player, false)` / `IsHeal(player, false)` →
/// `AiFactory::GetPlayerRoles(player)`.
fn spec_role<W: World + 'static>(bot: &BotState<W>, unit: UnitHandle) -> u8 {
    let class = bot.interface.unit_class(unit);
    let tab = bot.interface.unit_spec_tab(unit).unwrap_or_else(|| {
        shared::lfg_roles::highest_talent_tab(class, bot.interface.unit_level(unit), [0; 3])
    });
    lfg_role_of(player_roles(class, tab))
}

/// The requester's party as `lfg` counts it: every member on this map by the spec they play (the
/// requester alone when ungrouped). upstream: `LfgAction::AllowedClassRoleNr(player, …)` — its
/// `IsSafe(groupMaster, player)` skips a member who is not in the world here.
///
/// For `need <role>` (`count_requester` false) the requester is left out: whoever asks for a role
/// says it is missing, whatever their own spec reads as (a talentless warrior reads as a tank).
fn party_members<W: World + 'static>(
    bot: &BotState<W>,
    requester: UnitHandle,
    party: Option<&PartyView>,
    count_requester: bool,
) -> Vec<PartyMember> {
    let members = party.map_or_else(|| vec![requester], |p| p.members.clone());
    members
        .into_iter()
        .filter(|&member| count_requester || member != requester)
        .filter(|&member| bot.interface.unit_level(member) > 0)
        .map(|member| PartyMember {
            class: bot.interface.unit_class(member),
            role: spec_role(bot, member),
        })
        .collect()
}

/// Whether the bot is in a battleground or waiting for one.
fn in_battleground<W: World + 'static>(bot: &BotState<W>) -> bool {
    bot.interface.is_in_battleground() || bot.interface.bot_in_battleground_queue()
}

/// Whether the bot is grouped.
fn grouped<W: World + 'static>(bot: &BotState<W>) -> bool {
    !bot.interface.bot_group_members().as_slice().is_empty()
}

/// `lfg [size]` — or, with `only_role`, `need <role> [for <dungeon>]`: when the bot's role is one
/// the speaker's party still lacks (and the two are within four levels), the speaker invites it
/// and it says what it joins as. `dungeon` names where the group is going; the bot then meets the
/// group at that dungeon's meeting stone. upstream: `LfgAction::Execute`.
pub(super) fn lfg<W: World + 'static>(
    bot: &mut BotState<W>,
    pc: &PendingCommand,
    size: Option<&str>,
    only_role: Option<u8>,
    dungeon: Option<&str>,
) {
    let Some(requester) = pc.sender else {
        return;
    };
    // upstream: `if (!ai->IsSafe(requester)) return false` — the requester must be in the world
    // where the bot can read them.
    let requester_level = u32::from(bot.interface.unit_level(requester));
    if requester_level == 0 {
        return;
    }
    let party = bot.interface.player_party(requester);
    if party
        .as_ref()
        .is_some_and(|p| p.members.contains(&bot.handle))
    {
        return;
    }
    // The dungeon the call is for: named, or the stone the requester stands at. (The broker that
    // hands the bot this command also reads the requester's area; the bot's world has no area read
    // for another unit.)
    let stones = bot.interface.meeting_stones();
    let at = bot.interface.unit_position(requester);
    let stone = crate::lfg::call_stone(
        &stones,
        dungeon,
        requester_level,
        (at.map_id, at.x, at.y, 0),
    );
    let band_top = crate::config::get().get_a_group.dungeon_band_top;
    let request = LfgRequest {
        band_top: band_top && stone.is_some_and(|s| s.max_level > 0),
        band: stone.map(|s| (s.min_level, s.max_level)),
        requester_level,
        size: size.map(str::to_owned),
        party: party_members(bot, requester, party.as_ref(), only_role.is_none()),
        group_full: party.as_ref().is_some_and(PartyView::is_full),
        group_raid: party.as_ref().is_some_and(|p| p.is_raid),
        grouped: party.is_some(),
    };
    let candidate = LfgCandidate {
        level: u32::from(bot.interface.unit_level(bot.handle)),
        class: bot.class as u8,
        role: lfg_role_of(bot.role),
        battleground: in_battleground(bot),
        grouped: grouped(bot),
        human_master: bot.interface.bot_real_player_master().is_some(),
    };
    match lfg_answer(&request, &candidate, only_role) {
        LfgAnswer::Tell(line) => reply(bot, pc, line),
        LfgAnswer::Skip(reason) => {
            tracing::debug!(bot = bot.handle, requester, reason, "lfg: not joining");
        }
        LfgAnswer::Join {
            role,
            spots_left,
            convert_to_raid,
            leave_first,
        } => {
            if leave_first && !bot.interface.leave_group() {
                return;
            }
            // upstream: `InviteToGroupAction::Invite` turns a party of five into a raid before a
            // bot joins it.
            let convert = convert_to_raid
                || party
                    .as_ref()
                    .is_some_and(|p| !p.is_raid && p.members.len() > 4);
            if !bot.interface.join_group_of(requester, convert) {
                return;
            }
            reply(bot, pc, &joining_line(role, spots_left));
            if let Some(typed) = dungeon {
                let stones = bot.interface.meeting_stones();
                if let Some(stone) = stone_named(&stones, typed, candidate.level) {
                    bot.blackboard.group_finder.meet_up =
                        Some(MeetUp::new(stone.area_id, bot.server_time_ms));
                }
            }
        }
    }
}

/// `join` — the bot joins the speaker's party: never a full one, never one it is in, and never
/// away from a human master it serves; the speaker must be one it accepts invites from.
/// upstream: `JoinGroupAction::Execute` (+ `AcceptInvitationAction`'s
/// `CheckLevelFor(PLAYERBOT_SECURITY_INVITE, false, inviter)`).
pub(super) fn join<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand) {
    let Some(requester) = pc.sender else {
        return;
    };
    if in_battleground(bot) {
        return;
    }
    let party = bot.interface.player_party(requester);
    if let Some(party) = party.as_ref()
        && (party.is_full() || party.members.contains(&bot.handle))
    {
        return;
    }
    if grouped(bot) {
        let master = bot.interface.bot_real_player_master();
        if master.is_some_and(|m| m != requester) || !bot.interface.leave_group() {
            return;
        }
    }
    // The accept weighs the inviter, and says why it refuses. upstream: `AcceptInvitationAction`.
    if pc.security < SecurityLevel::Invite {
        if let Some(line) = pc.refusal.clone() {
            reply(bot, pc, &line);
        }
        return;
    }
    let convert = party
        .as_ref()
        .is_some_and(|p| !p.is_raid && p.members.len() > 4);
    let _ = bot.interface.join_group_of(requester, convert);
}

/// `invite [name]` / `inv` / `invite me` — the bot invites the named player, or the speaker when no
/// name (or an unknown one, like "me") is given. A speaker the bot would not group with is not
/// invited (silently). Naming someone else takes full trust: their own standing with the bot is
/// not read here. upstream: `InviteToGroupAction::Execute` → `Invite(bot, target)` (its
/// `CheckLevelFor(PLAYERBOT_SECURITY_INVITE, true, player)`).
pub(super) fn invite<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, name: &str) {
    let Some(speaker) = pc.sender else {
        return;
    };
    let named = name.trim().trim_start_matches('+');
    let resolved = if named.is_empty() {
        0
    } else {
        bot.interface.resolve_player_by_name(named)
    };
    let target = if resolved == 0 { speaker } else { resolved };
    if target == bot.handle {
        return;
    }
    let trusted = if target == speaker {
        pc.security >= SecurityLevel::Invite
    } else {
        pc.security >= SecurityLevel::AllowAll
    };
    if !bot.interface.unit_is_bot(target) && !trusted {
        return;
    }
    let _ = bot.interface.invite_to_group(target);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{BotTrees, PlayerClass, PlayerSpec};
    use crate::commands::{BotCommand, ChatOrigin, apply_command};
    use crate::engine::bt::Bt;
    use playerbot_world::{BotRole, MeetingStone, MockBot, MockEvent, MockUnit, MockWorld};
    use shared::lfg_roles::{CLASS_MAGE, CLASS_WARRIOR, ROLE_HEALER, ROLE_TANK};

    const HUMAN: u64 = 50;

    fn deadmines() -> MeetingStone {
        MeetingStone {
            area_id: 1581,
            min_level: 17,
            max_level: 26,
            name: "The Deadmines".to_owned(),
            map_id: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            spawned: true,
        }
    }

    /// A free level-`level` protection-warrior bot (a tank) and a level-20 frost mage human nearby.
    fn tank_bot(level: u8) -> BotState<MockWorld> {
        tank_bot_for(level, CLASS_MAGE, Some(2))
    }

    /// The tank bot, with a human of `human_class` and talent tab `human_tab` (`None`: unread).
    fn tank_bot_for(level: u8, human_class: u8, human_tab: Option<u32>) -> BotState<MockWorld> {
        let human = MockUnit {
            level: 20,
            class_id: human_class,
            is_alive: true,
            ..MockUnit::default()
        };
        let mut world = MockWorld::builder()
            .unit(HUMAN, human)
            .build()
            .with_meeting_stones(vec![deadmines()]);
        if let Some(tab) = human_tab {
            world = world.with_spec_tab(HUMAN, tab);
        }
        let mut snap = MockBot::default();
        snap.self_.level = level;
        snap.self_.class_id = CLASS_WARRIOR;
        snap.self_.is_alive = true;
        world.set_world(snap);
        BotState::new(
            1,
            world,
            PlayerClass::Warrior,
            PlayerSpec::WarriorProtection,
            BotRole::TANK,
            BotTrees {
                combat: Bt::Noop,
                world: Bt::Noop,
                dead: Bt::Noop,
                maintenance: Bt::Noop,
            },
        )
    }

    fn from_human(command: BotCommand, security: SecurityLevel) -> PendingCommand {
        PendingCommand::external(HUMAN, security, ChatOrigin::new(0x06, 0), command)
    }

    fn joined(bot: &BotState<MockWorld>) -> bool {
        bot.interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::JoinGroupOf { leader, .. } if *leader == HUMAN))
    }

    #[test]
    fn need_tank_for_a_dungeon_joins_says_the_line_and_starts_the_meet_up() {
        let mut bot = tank_bot(21);
        apply_command(
            &mut bot,
            &from_human(
                BotCommand::NeedRole {
                    role: ROLE_TANK,
                    dungeon: Some("deadmines".to_owned()),
                },
                SecurityLevel::Invite,
            ),
        );
        assert!(joined(&bot), "{:?}", bot.interface.events());
        assert!(bot.interface.events().contains(&MockEvent::Whisper {
            target: HUMAN,
            msg: "Joining as tank.".to_owned()
        }));
        assert_eq!(
            bot.blackboard
                .group_finder
                .meet_up
                .as_ref()
                .map(|m| m.area_id),
            Some(1581)
        );
    }

    /// A talentless warrior reads as a tank by spec; their `need tank` still brings one, while
    /// their bare `lfg` counts themselves in the tank slot (upstream's reading).
    #[test]
    fn need_tank_from_a_talentless_warrior_still_brings_a_tank() {
        let mut bot = tank_bot_for(21, CLASS_WARRIOR, None);
        apply_command(
            &mut bot,
            &from_human(
                BotCommand::NeedRole {
                    role: ROLE_TANK,
                    dungeon: None,
                },
                SecurityLevel::Invite,
            ),
        );
        assert!(joined(&bot), "{:?}", bot.interface.events());

        let mut bot = tank_bot_for(21, CLASS_WARRIOR, None);
        apply_command(
            &mut bot,
            &from_human(BotCommand::Lfg(None), SecurityLevel::Invite),
        );
        assert!(!joined(&bot), "the warrior fills the tank slot for `lfg`");
    }

    #[test]
    fn need_healer_leaves_a_tank_bot_alone() {
        let mut bot = tank_bot(21);
        apply_command(
            &mut bot,
            &from_human(
                BotCommand::NeedRole {
                    role: ROLE_HEALER,
                    dungeon: None,
                },
                SecurityLevel::Invite,
            ),
        );
        assert!(!joined(&bot));
    }

    #[test]
    fn lfg_from_a_requester_five_levels_off_is_ignored() {
        let mut bot = tank_bot(25);
        apply_command(
            &mut bot,
            &from_human(BotCommand::Lfg(None), SecurityLevel::Invite),
        );
        assert!(!joined(&bot), "{:?}", bot.interface.events());
    }

    #[test]
    fn join_tells_a_stranger_the_bot_will_not_accept_why() {
        let mut bot = tank_bot(21);
        let pc = from_human(BotCommand::Join, SecurityLevel::Talk)
            .with_refusal(Some("You are too low level: 15/21".to_owned()));
        apply_command(&mut bot, &pc);
        assert!(!joined(&bot));
        assert!(bot.interface.events().contains(&MockEvent::Whisper {
            target: HUMAN,
            msg: "You are too low level: 15/21".to_owned()
        }));
    }

    #[test]
    fn inv_invites_the_speaker_only_when_trusted_to() {
        let mut bot = tank_bot(21);
        apply_command(
            &mut bot,
            &from_human(
                BotCommand::InvitePlayer(String::new()),
                SecurityLevel::Invite,
            ),
        );
        assert!(
            bot.interface
                .events()
                .contains(&MockEvent::InviteToGroup(HUMAN))
        );

        let mut bot = tank_bot(21);
        apply_command(
            &mut bot,
            &from_human(
                BotCommand::InvitePlayer("me".to_owned()),
                SecurityLevel::Talk,
            ),
        );
        assert!(
            !bot.interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::InviteToGroup(_)))
        );
    }
}
