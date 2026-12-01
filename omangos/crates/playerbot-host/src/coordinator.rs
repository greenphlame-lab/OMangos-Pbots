//! The per-map bot **coordinator** — the "brain above the brains".
//!
//! [`MapBotHost`](crate::MapBotHost) owns and ticks the bots; this coordinator sits one level up and
//! decides *what the present cohort should be doing*, then **emits assignment events** onto each bot's
//! queue for the per-bot event brain to apply. It is deliberately just another event producer (like
//! the host's `LeveledUp`/`MasterChanged` emitters): it never mutates a bot's fields directly, so
//! every mutation still flows through the normal decide/apply pipeline. See
//! `docs/design/bot-event-driven-brain.md` §3 and `docs/design/bot-role-and-raid-coordination.md`.
//!
//! One coordinator per map, keyed by [`MapKindTag`]: `Continent` is a light director,
//! `Dungeon`/raid is a scripted puppet-master, `Battleground` is an objective commander. Same slot
//! everywhere; only the policy dispatched on the tag differs. This first slice ships the channel plus
//! a trivial role policy (assign each grouped bot its intrinsic spec role); the per-boss tactic FSMs
//! that make the puppet-master real land on top of this substrate later.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use playerbot::bot::coordination::CoordinatorOrders;
use playerbot::bot::events::BotEvent;
use playerbot::bot::state::BotState;
use playerbot_world::{BotRole, RaidSlot};
use world_core::bot_host::{MapAccess, MapKindTag};

use crate::native_world::NativeWorld;

mod dungeon;

use dungeon::{Bands, DungeonTactics, LeadRoute, MapView, Roster, RosterMember};
use playerbot::commands::LeadCommand;

/// The map's coordinator. Holds its own assignment ledger — the coordinator-authoritative record of
/// what it last told each bot — so it re-emits a [`RoleAssigned`](BotEvent::RoleAssigned) /
/// [`SlotAssigned`](BotEvent::SlotAssigned) only on a real change (a new role/slot, or a master
/// change that invalidates the old one) rather than every tick.
#[derive(Default)]
pub struct MapCoordinator {
    /// Per-bot `(group id, leader, role)` last assigned by the continent director. The core group
    /// identity and leader are both carried so a promotion rebinds even when the role is unchanged.
    assigned: HashMap<u64, (u32, u64, BotRole)>,
    /// Per-bot `(group id, leader, slot)` last bound by the raid/dungeon puppet-master — the "hive-mind" plan
    /// (§6): the collision-free raid-order binding it last emitted. Same change-detect discipline as
    /// [`assigned`](Self::assigned); a boss FSM keys its per-slot tactics off the bot's own copy.
    slots: HashMap<u64, (u32, u64, RaidSlot)>,
    /// The dungeon puppet-master's trash tactics (threat gate, …) per coordinated group.
    tactics: DungeonTactics,
    /// Per-bot standing orders last emitted (an `OrdersAssigned` goes out only on a change).
    orders: HashMap<u64, CoordinatorOrders>,
    /// Whether the map's dungeon route has been looked up (once per map task).
    route_loaded: bool,
    /// Each coordinated group's members as of the last plan, by group id — whom a word of the
    /// bot-led run (`lead`, `wait`, …) may come from.
    group_members: HashMap<u32, Vec<u64>>,
}

impl MapCoordinator {
    /// An empty coordinator for a fresh map task.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Direct this tick's `cohort` (the guids the host is about to decide) for a map of `tag`. Reads
    /// each bot's freshly-resolved master (set in the host's prepare phase) and its intrinsic role,
    /// and pushes a [`RoleAssigned`](BotEvent::RoleAssigned) event whenever the assignment should
    /// change — drained by the same tick's `process_events`. Emits events only; never mutates a bot.
    pub fn tick(
        &mut self,
        tag: MapKindTag,
        map: &dyn MapAccess,
        cohort: &[u64],
        bots: &mut HashMap<u64, Box<BotState<NativeWorld>>>,
    ) {
        match tag {
            // Continent director (thin): coarse role only — bots stay mostly autonomous out in the
            // world, so a spec-role assignment is all the direction they get.
            MapKindTag::Continent => self.assign_by_spec(map, cohort, bots),
            // Dungeon/raid puppet-master (scripted): bind each grouped bot to a *concrete* raid slot
            // by raid order (MT / OT1… / healer-n / dps-n), collision-free. The per-boss tactic FSMs
            // execute against these slots later; this is the assignment layer beneath them.
            MapKindTag::Dungeon => {
                if !self.route_loaded {
                    self.route_loaded = true;
                    self.tactics.set_route(LeadRoute::for_map(map.map_id()));
                }
                self.assign_slots_by_raid_order(map, cohort, bots);
                self.direct_dungeon_groups(map, bots);
            }
            // Battleground commander — objective/target-priority assignment, built later. No-op for now
            // so BG bots keep their existing self-driven PvP behaviour untouched.
            MapKindTag::Battleground => {}
        }
    }

    /// Trivial role policy: every bot grouped under a human is assigned its intrinsic spec role as its
    /// slot (TANK / HEAL / DPS). Solo/autonomous bots are left alone (the coordinator directs only
    /// present, grouped bots — "who & where" is the population manager's job, not the coordinator's).
    /// The policy is deliberately minimal: this slice proves the channel, not the tactics.
    fn assign_by_spec(
        &mut self,
        map: &dyn MapAccess,
        cohort: &[u64],
        bots: &mut HashMap<u64, Box<BotState<NativeWorld>>>,
    ) {
        for &guid in cohort {
            let Some(bot) = bots.get_mut(&guid) else {
                continue;
            };
            let Some(context) = map.bot_group_context(guid) else {
                // Solo/autonomous: nothing to direct. Forget any prior assignment so a future regroup
                // re-assigns; the bot's `MasterChanged` handler already cleared its `assigned_role`.
                self.assigned.remove(&guid);
                continue;
            };
            // Trivial policy: the intrinsic spec role IS the slot for now.
            let desired = bot.role;
            let assignment = (context.group_id, context.leader, desired);
            if self.assigned.get(&guid).copied() != Some(assignment) {
                bot.events
                    .lock()
                    .push_back(BotEvent::RoleAssigned { role: desired });
                self.assigned.insert(guid, assignment);
            }
        }
    }

    /// Raid/dungeon policy: bind each grouped bot to a concrete [`RaidSlot`] by **raid order**,
    /// collision-free (§5). Bots are grouped by their resolved master (one raid per master), ordered
    /// within a raid, and run through [`bind_raid_slots`]; a `SlotAssigned` event is pushed only when a
    /// bot's slot actually changes (so a stable roster is silent, and a join/leave re-slots exactly the
    /// bots that moved). Solo/autonomous bots are left alone — their `MasterChanged` handler already
    /// cleared any stale slot — and drop their ledger entry so a later regroup re-binds cleanly.
    ///
    /// Ordering within a raid is by guid: a deterministic, stable "raid order" proxy so the same roster
    /// always yields the same plan (no churn). True group-position order is a later refinement (it does
    /// not change the collision-freeness this guarantees, only *which* tank is MT).
    fn assign_slots_by_raid_order(
        &mut self,
        map: &dyn MapAccess,
        cohort: &[u64],
        bots: &mut HashMap<u64, Box<BotState<NativeWorld>>>,
    ) {
        // Bucket by the core's stable group id, never by a locally-derived master. `BTreeMap`/sort
        // keep the whole pass deterministic regardless of the cohort's iteration order.
        let mut raids: BTreeMap<(u32, u64), Vec<(u64, BotRole)>> = BTreeMap::new();
        for &guid in cohort {
            let Some(bot) = bots.get(&guid) else {
                continue;
            };
            match map.bot_group_context(guid) {
                Some(context) => raids
                    .entry((context.group_id, context.leader))
                    .or_default()
                    .push((guid, bot.role)),
                None => {
                    self.slots.remove(&guid);
                }
            }
        }

        for ((group_id, leader), mut members) in raids {
            members.sort_by_key(|&(guid, _)| guid);
            for (guid, slot) in bind_raid_slots(&members) {
                let assignment = (group_id, leader, slot);
                if self.slots.get(&guid).copied() != Some(assignment) {
                    if let Some(bot) = bots.get(&guid) {
                        bot.events.lock().push_back(BotEvent::SlotAssigned { slot });
                    }
                    self.slots.insert(guid, assignment);
                }
            }
        }
    }
}

impl MapCoordinator {
    /// A member answered the ready check the bot `leader` started (routed here by the server).
    pub fn note_ready_answer(&mut self, leader: u64, member: u64, ready: bool) {
        self.tactics.note_ready_answer(leader, member, ready);
    }

    /// The group of `bot` as of the last plan, when `speaker` is in it too.
    fn shared_group(&self, bot: u64, speaker: u64) -> Option<u32> {
        self.group_members
            .iter()
            .find(|(_, members)| members.contains(&bot) && members.contains(&speaker))
            .map(|(&group, _)| group)
    }

    /// `speaker` said a word of the bot-led run (design §16 D27) to `bot` — whispered, or in
    /// party chat. Taken (`true`) when this map has a route and `speaker` is in `bot`'s group;
    /// otherwise the bot hears it as a plain command. `Accept` / `Decline` are taken only while
    /// the group's offer is out — see [`Self::lead_offer_pending`].
    pub fn hear_lead_word(&mut self, bot: u64, speaker: u64, word: LeadCommand) -> bool {
        if !self.tactics.has_route() {
            return false;
        }
        let Some(group) = self.shared_group(bot, speaker) else {
            return false;
        };
        if matches!(word, LeadCommand::Accept | LeadCommand::Decline)
            && !self.tactics.lead_offered(group)
        {
            return false;
        }
        self.tactics.hear_lead_word(group, speaker, word);
        true
    }

    /// Whether `bot`'s group (with `speaker` in it) waits for the answer to its bot tank's "Want me
    /// to lead?" — so a plain "yes" / "no" from `speaker` is that answer.
    #[must_use]
    pub fn lead_offer_pending(&self, bot: u64, speaker: u64) -> bool {
        self.shared_group(bot, speaker)
            .is_some_and(|group| self.tactics.lead_offered(group))
    }

    /// Every coordinated group with a bot on this map, by group id, as the tactics see it — its
    /// members here (bots with their bound slots) and those outside the map — and the bots in one.
    fn coordinated_rosters(
        &self,
        map: &dyn MapAccess,
        bots: &HashMap<u64, Box<BotState<NativeWorld>>>,
    ) -> (BTreeMap<u32, Roster>, BTreeSet<u64>) {
        let mut rosters: BTreeMap<u32, Roster> = BTreeMap::new();
        let mut grouped: BTreeSet<u64> = BTreeSet::new();
        let mut guids: Vec<u64> = bots.keys().copied().collect();
        guids.sort_unstable();
        for guid in guids {
            let Some(context) = map.bot_group_context(guid) else {
                continue;
            };
            grouped.insert(guid);
            rosters.entry(context.group_id).or_insert_with(|| {
                let (here, absent): (Vec<u64>, Vec<u64>) = context
                    .members
                    .iter()
                    .copied()
                    .partition(|&member| map.unit_position(member).is_some());
                Roster {
                    group_id: context.group_id,
                    leader: context.leader,
                    members: here
                        .into_iter()
                        .map(|member| RosterMember {
                            guid: member,
                            is_bot: bots.contains_key(&member),
                            slot: self.slots.get(&member).map(|&(_, _, slot)| slot),
                        })
                        .collect(),
                    absent,
                }
            });
        }
        (rosters, grouped)
    }

    /// The dungeon puppet-master's trash tactics (design D5 / D14): for every group with a bot on
    /// this map, plan the fight over the whole roster (bots ticking this round or not — the plan
    /// is the group's, not the cohort's) and push each bot its standing orders when they change,
    /// and the leader voice its calls. Events only; the bots' own trees act on them (D1).
    fn direct_dungeon_groups(
        &mut self,
        map: &dyn MapAccess,
        bots: &mut HashMap<u64, Box<BotState<NativeWorld>>>,
    ) {
        let cfg = playerbot::config::get().dungeon.clone();
        let bands = {
            let bot = playerbot::config::get();
            Bands {
                medium_health_pct: bot.medium_health,
                almost_full_health_pct: bot.almost_full_health,
            }
        };
        let view = MapView(map);
        let (rosters, grouped) = self.coordinated_rosters(map, bots);
        self.tactics
            .retain_groups(&rosters.keys().copied().collect());
        self.group_members = rosters
            .values()
            .map(|roster| {
                let members = roster
                    .members
                    .iter()
                    .map(|m| m.guid)
                    .chain(roster.absent.iter().copied())
                    .collect();
                (roster.group_id, members)
            })
            .collect();

        let mut desired: HashMap<u64, CoordinatorOrders> = HashMap::new();
        for roster in rosters.values() {
            let directives = self.tactics.plan(&view, roster, &cfg, bands);
            desired.extend(directives.orders);
            for (tank, target) in directives.pulls {
                if let Some(bot) = bots.get(&tank) {
                    bot.events.lock().push_back(BotEvent::PullOrder { target });
                }
            }
            for (bot, go) in directives.uses {
                if let Some(bot) = bots.get(&bot) {
                    bot.events.lock().push_back(BotEvent::UseObject { go });
                }
            }
            for leader in directives.ready_checks {
                if let Some(bot) = bots.get(&leader) {
                    bot.events.lock().push_back(BotEvent::StartReadyCheck);
                }
            }
            for mark in directives.marks {
                if let Some(bot) = bots.get(&mark.marker) {
                    bot.events.lock().push_back(BotEvent::MarkTarget {
                        target: mark.target,
                        icon: mark.icon,
                    });
                }
            }
            for call in directives.calls {
                if let Some(bot) = bots.get(&call.voice) {
                    bot.events.lock().push_back(BotEvent::Narrate {
                        line: call.line,
                        critical: call.critical,
                    });
                }
            }
        }
        // A bot that left its group (or the map's coordination) drops back to no orders.
        for guid in bots.keys() {
            if !grouped.contains(guid) {
                desired.entry(*guid).or_default();
            }
        }
        for (guid, orders) in desired {
            let last = self.orders.get(&guid).cloned().unwrap_or_default();
            if last != orders {
                if let Some(bot) = bots.get(&guid) {
                    bot.events.lock().push_back(BotEvent::OrdersAssigned {
                        orders: orders.clone(),
                    });
                }
                self.orders.insert(guid, orders);
            }
        }
        self.orders.retain(|guid, _| bots.contains_key(guid));
    }
}

/// Bind one raid's members — already in raid order — to collision-free [`RaidSlot`]s (§5). The first
/// tank-capable member becomes the [`MainTank`](RaidSlot::MainTank); the rest are off-tanks OT1…OTn;
/// healers fill `Healer(1..)`, everyone else `Dps(1..)`. Order-preserving and deterministic, so
/// re-binding an unchanged roster yields an identical plan. `members` is `(guid, role)` in raid order.
///
/// This is the **generic** comp (every surplus tank becomes an off-tank). A boss script's explicit
/// slot requirement — cap the off-tanks and spill the surplus to DPS (§5) — layers on top later; the
/// generic default is what a raid does until a boss tells it otherwise.
fn bind_raid_slots(members: &[(u64, BotRole)]) -> Vec<(u64, RaidSlot)> {
    let (mut off_tanks, mut healers, mut dps) = (0u8, 0u8, 0u8);
    let mut main_tank_taken = false;
    let mut out = Vec::with_capacity(members.len());
    for &(guid, role) in members {
        let slot = if role.is_tank() {
            if main_tank_taken {
                off_tanks += 1;
                RaidSlot::OffTank(off_tanks)
            } else {
                main_tank_taken = true;
                RaidSlot::MainTank
            }
        } else if role.is_heal() {
            healers += 1;
            RaidSlot::Healer(healers)
        } else {
            dps += 1;
            RaidSlot::Dps(dps)
        };
        out.push((guid, slot));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{RaidSlot, bind_raid_slots};
    use playerbot_world::BotRole;

    fn tank(guid: u64) -> (u64, BotRole) {
        (guid, BotRole::TANK)
    }
    fn heal(guid: u64) -> (u64, BotRole) {
        (guid, BotRole::HEAL)
    }
    fn dps(guid: u64) -> (u64, BotRole) {
        (guid, BotRole::DPS)
    }

    #[test]
    fn two_tanks_split_into_main_and_off_tank() {
        // The core collision-free guarantee: two tank-capable bots never both claim "tank".
        let bound = bind_raid_slots(&[tank(10), tank(20)]);
        assert_eq!(
            bound,
            vec![(10, RaidSlot::MainTank), (20, RaidSlot::OffTank(1))]
        );
    }

    #[test]
    fn surplus_tanks_become_incrementing_off_tanks() {
        let bound = bind_raid_slots(&[tank(1), tank(2), tank(3), tank(4)]);
        assert_eq!(
            bound,
            vec![
                (1, RaidSlot::MainTank),
                (2, RaidSlot::OffTank(1)),
                (3, RaidSlot::OffTank(2)),
                (4, RaidSlot::OffTank(3)),
            ]
        );
    }

    #[test]
    fn mixed_comp_fills_each_role_independently() {
        // Tanks, healers and dps each get their own 1-based ordinal, by raid order.
        let bound = bind_raid_slots(&[tank(1), dps(2), heal(3), dps(4), tank(5), heal(6)]);
        assert_eq!(
            bound,
            vec![
                (1, RaidSlot::MainTank),
                (2, RaidSlot::Dps(1)),
                (3, RaidSlot::Healer(1)),
                (4, RaidSlot::Dps(2)),
                (5, RaidSlot::OffTank(1)),
                (6, RaidSlot::Healer(2)),
            ]
        );
    }

    #[test]
    fn a_tankless_raid_has_no_main_tank() {
        // Shortfall: no tank-capable member → no MT, everyone falls to their default slot.
        let bound = bind_raid_slots(&[dps(1), heal(2), dps(3)]);
        assert_eq!(
            bound,
            vec![
                (1, RaidSlot::Dps(1)),
                (2, RaidSlot::Healer(1)),
                (3, RaidSlot::Dps(2)),
            ]
        );
    }

    #[test]
    fn a_lone_tank_is_the_main_tank_not_an_off_tank() {
        assert_eq!(bind_raid_slots(&[tank(7)]), vec![(7, RaidSlot::MainTank)]);
    }

    #[test]
    fn binding_is_deterministic_for_a_stable_roster() {
        // Re-binding the same roster yields an identical plan → the coordinator's change-detect stays
        // silent (no re-narration churn).
        let roster = [tank(3), heal(1), dps(2), tank(4)];
        assert_eq!(bind_raid_slots(&roster), bind_raid_slots(&roster));
    }

    /// D27: the coordinator takes a word of the bot-led run only on a map with a route and only
    /// from someone in the hearer's group; a yes / no only while the offer is out.
    #[test]
    fn lead_words_are_taken_from_the_group_on_a_route_map() {
        use super::dungeon::tests::{BANDS, FakeView, HUMAN, TANK, party};
        use super::{LeadRoute, MapCoordinator};
        use playerbot::commands::LeadCommand;
        const STRANGER: u64 = 99;

        let mut coord = MapCoordinator::new();
        coord.group_members.insert(1, vec![HUMAN, TANK]);
        assert!(
            !coord.hear_lead_word(TANK, HUMAN, LeadCommand::Lead),
            "no route: the bot hears it as a command"
        );

        coord.tactics.set_route(Some(LeadRoute {
            entrance: (0.0, 0.0, 0.0),
            steps: Vec::new(),
        }));
        assert!(!coord.hear_lead_word(TANK, STRANGER, LeadCommand::Wait));
        assert!(!coord.lead_offer_pending(TANK, HUMAN));
        assert!(
            !coord.hear_lead_word(TANK, HUMAN, LeadCommand::Accept),
            "no offer out: a yes is plain chat"
        );

        // The bot tank asks; now the human's yes is taken, a stranger's is not.
        let view = FakeView::default();
        let cfg = playerbot::config::toml::Dungeon::default();
        coord.tactics.plan(&view, &party(), &cfg, BANDS);
        assert!(coord.lead_offer_pending(TANK, HUMAN));
        assert!(!coord.lead_offer_pending(TANK, STRANGER));
        assert!(coord.hear_lead_word(TANK, HUMAN, LeadCommand::Accept));
        assert!(coord.hear_lead_word(TANK, HUMAN, LeadCommand::Wait));
    }
}
