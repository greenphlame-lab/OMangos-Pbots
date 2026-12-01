/// Travel planner — selects the best travel destination for a bot.
///
/// `PlayerBots`' `TravelMgr` evaluates all possible destinations (quest objectives,
/// grind spots, world buffs, vendors) and picks the highest-priority one
/// the bot can reach. This module provides the Rust equivalent that works
/// with the blackboard-based travel system and the `TravelTarget` FSM.
use crate::engine::blackboard::{Blackboard, Key, Value};
use crate::travel::destination::{TravelDestination, TravelPurpose};
use crate::travel::graph;

/// Travel radius (yards) for the quest-objective purpose, tighter than the general
/// `LOCAL_TRAVEL_RANGE`.
///
/// A quest objective is only worth walking to if it belongs to the area the bot is already in.
/// Capping the trip keeps a bot working its own zone — which is what reads as "questing" to a
/// player standing next to it — instead of setting off on a cross-zone trek.
pub const QUEST_TRAVEL_RANGE: f32 = 600.0;

/// Write a travel destination into the blackboard so `TravelToBlackboard`
/// can navigate to it.
///
/// Committing a travel leg also DROPS any ambient RPG destination. Those keys
/// ([`Key::RpgWanderDest`], [`Key::RpgVisitDest`], [`Key::RpgChoreDest`]) are sticky and are cleared
/// only by their own leaves, so a leg left half-finished when travel took over would sit on the
/// blackboard and resume the moment travel yielded — two independent destinations issuing `move_to`
/// for the same bot, tugging it back and forth on the spot. Travel outranks the RPG subtree in the
/// world tree, so this is the one place ownership changes hands and the one place that has to say so.
pub fn set_travel_dest(bb: &mut Blackboard, dest: &TravelDestination) {
    bb.set(Key::TravelDest, Value::Vec3(dest.x, dest.y, dest.z));
    bb.set(Key::TravelDestMap, Value::U32(dest.map));
    bb.clear(Key::RpgWanderDest);
    bb.clear(Key::RpgVisitDest);
    bb.clear(Key::RpgChoreDest);
}

/// Clear the current travel destination from the blackboard.
pub fn clear_travel_dest(bb: &mut Blackboard) {
    bb.clear(Key::TravelDest);
    bb.clear(Key::TravelDestMap);
}

/// Check if a travel destination is currently set.
#[must_use]
pub fn has_travel_dest(bb: &Blackboard) -> bool {
    bb.get_vec3(Key::TravelDest).is_some()
}

/// Pick the best destination from a list of candidates, filtering by
/// reachability (same map) and sorting by distance.
#[must_use]
pub fn pick_nearest_reachable(
    current_map: u32,
    from_x: f32,
    from_y: f32,
    candidates: &[TravelDestination],
) -> Option<TravelDestination> {
    candidates
        .iter()
        .filter(|d| graph::is_reachable(current_map, d))
        .min_by(|a, b| {
            let da = a.dist_sq_2d(from_x, from_y);
            let db = b.dist_sq_2d(from_x, from_y);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .copied()
}

/// Evaluate what the bot needs and return a prioritized list of purposes.
///
/// Port of `PlayerBots`' `TravelStrategy::InitNonCombatTriggers` priority table.
/// Returns (purpose, relevance) sorted by relevance descending.
#[expect(clippy::fn_params_excessive_bools)]
#[must_use]
pub fn evaluate_needs(
    durability_pct: f32,
    lowest_item_durability_pct: f32,
    bags_full: bool,
    has_sellable: bool,
    has_incomplete_quests: bool,
    town_errand: bool,
    _level: u8,
) -> Vec<(TravelPurpose, f32)> {
    let mut needs = Vec::with_capacity(8);

    // A maintenance trip is triggered only when it's genuinely needed (gear
    // failing, bags full). But ONCE a town trip is underway (`town_errand`), the
    // bot batches ALL town chores — sell, repair — before heading back out, so a
    // visit feels intentional instead of one-errand-then-leave. The `town_errand`
    // flag is set by the chooser when it picks any town destination and stays set
    // (refreshed) until there are no town chores left.

    // Repair — when gear is broadly nearly broken (average), OR when a single equipped item is
    // near-broken (a dead weapon the average hides), OR opportunistically while already on a town
    // visit if it's taken meaningful wear.
    if durability_pct < 0.25 || lowest_item_durability_pct < 0.10 {
        needs.push((TravelPurpose::REPAIR, 6.95));
    } else if town_errand && durability_pct < 0.85 {
        needs.push((TravelPurpose::REPAIR, 6.846));
    }

    // Vendor — when bags are full (always), OR opportunistically while on a town
    // visit if there's anything worth selling ("might as well sell while here").
    if bags_full {
        needs.push((TravelPurpose::VENDOR, 6.94));
    } else if town_errand && has_sellable {
        needs.push((TravelPurpose::VENDOR, 6.848));
    }

    // DIVERGENCE from PlayerBots' priority table (D25, `docs/design/bot-autonomy-deletion-list.md`
    // §1): a free bot never runs its own quest log, so the quest-giver and quest-taker purposes are
    // gone — a bot is never walked to a giver to collect quests or to a taker to hand them in. Only
    // the objective purpose stays: a bot holding incomplete quests (shared by its master, or left from
    // a `quest`-mode session) is routed to where their required mobs are, which is also where D23's
    // plausible questing fights.
    if has_incomplete_quests {
        needs.push((TravelPurpose::QUEST_ALL_OBJ, 6.84));
    }

    // Grind — the primary discretionary activity: a bot with no real town need travels to the
    // nearest level-appropriate grind spot and fights there.
    needs.push((TravelPurpose::GRIND, 6.30));

    // NOTE: the EXPLORE and GENERIC_RPG *travel* purposes were deliberately dropped here. As
    // long-range travel fallbacks they always resolved a far (≈1000y) destination, so `travel::build`
    // won every masterless tick and shadowed the local `rpg_subtree` (visit a nearby NPC, emote, mill
    // about) that sits just below it in the fall-through. With only GRIND left, a bot that can't find
    // a grind spot to walk to falls through to grind-in-place and then local RPG pottering instead of
    // trekking across the zone — closer to how a CMaNGOS random bot potters near where it is. The
    // anti-deadlock watchdog still relocates a truly stuck bot, so this can't freeze one. upstream:
    // `RpgStrategy`'s short-hop-to-nearby-target loop (not the long `travel` legs).

    // Sort by relevance descending.
    needs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    needs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::travel::destination::{TravelDestination, TravelKind};

    #[test]
    fn set_and_check_travel_dest() {
        let mut bb = Blackboard::default();
        assert!(!has_travel_dest(&bb));

        let dest = TravelDestination::new(
            TravelKind::NamedLocation,
            TravelPurpose::NONE,
            0,
            100.0,
            200.0,
            300.0,
        );
        set_travel_dest(&mut bb, &dest);
        assert!(has_travel_dest(&bb));
        assert_eq!(bb.get_vec3(Key::TravelDest), Some((100.0, 200.0, 300.0)));

        clear_travel_dest(&mut bb);
        assert!(!has_travel_dest(&bb));
    }

    #[test]
    fn pick_nearest_filters_by_map() {
        let candidates = vec![
            TravelDestination::new(
                TravelKind::NamedLocation,
                TravelPurpose::NONE,
                1,
                10.0,
                10.0,
                0.0,
            ), // wrong map
            TravelDestination::new(
                TravelKind::NamedLocation,
                TravelPurpose::NONE,
                0,
                100.0,
                0.0,
                0.0,
            ), // far
            TravelDestination::new(
                TravelKind::NamedLocation,
                TravelPurpose::NONE,
                0,
                10.0,
                0.0,
                0.0,
            ), // near
        ];
        let best = pick_nearest_reachable(0, 0.0, 0.0, &candidates);
        assert!(best.is_some());
        assert!((best.expect("a destination was chosen").x - 10.0).abs() < 0.001);
    }

    #[test]
    fn pick_nearest_returns_none_when_no_reachable() {
        let candidates = vec![TravelDestination::new(
            TravelKind::NamedLocation,
            TravelPurpose::NONE,
            1,
            10.0,
            10.0,
            0.0,
        )];
        assert!(pick_nearest_reachable(0, 0.0, 0.0, &candidates).is_none());
    }

    /// Committing a travel leg must drop any ambient RPG destination.
    ///
    /// `TravelDest` and the `Rpg*Dest` keys are independent sticky destinations, each cleared only
    /// by its own leaf, and each issuing `move_to`. Travel outranks the RPG subtree, so a wander leg
    /// interrupted mid-stride used to sit on the blackboard and resume the instant travel yielded
    /// (it yields every 5s, when the chooser throttle is armed) — travel pulling the bot one way,
    /// the stale wander leg pushing it back the other. That tug-of-war is the "paces back and forth
    /// on the spot" the player sees.
    #[test]
    fn committing_a_travel_leg_drops_the_ambient_rpg_destinations() {
        let mut bb = Blackboard::default();
        bb.set(Key::RpgWanderDest, Value::Vec3(1.0, 2.0, 3.0));
        bb.set(Key::RpgVisitDest, Value::Vec3(4.0, 5.0, 6.0));
        bb.set(Key::RpgChoreDest, Value::Vec3(7.0, 8.0, 9.0));

        let dest = TravelDestination::new(
            TravelKind::Rpg,
            TravelPurpose::GRIND,
            1,
            100.0,
            200.0,
            300.0,
        );
        set_travel_dest(&mut bb, &dest);

        assert_eq!(bb.get_vec3(Key::TravelDest), Some((100.0, 200.0, 300.0)));
        assert_eq!(
            bb.get_vec3(Key::RpgWanderDest),
            None,
            "a half-finished wander leg must not survive to fight the travel leg"
        );
        assert_eq!(bb.get_vec3(Key::RpgVisitDest), None);
        assert_eq!(bb.get_vec3(Key::RpgChoreDest), None);
    }

    #[test]
    fn evaluate_needs_prioritizes_repair() {
        let needs = evaluate_needs(0.1, 1.0, false, false, false, false, 30);
        // Repair should be first (highest relevance when durability is low).
        assert_eq!(needs.first().map(|e| e.0), Some(TravelPurpose::REPAIR));
    }

    #[test]
    fn evaluate_needs_repairs_for_a_single_broken_item_despite_high_average() {
        // Average durability fine (95%), but one item is near-broken (5%): a repair trip must still
        // be raised so the bot doesn't keep fighting with a dead weapon.
        let needs = evaluate_needs(0.95, 0.05, false, false, false, false, 30);
        assert_eq!(needs.first().map(|e| e.0), Some(TravelPurpose::REPAIR));
    }

    #[test]
    fn evaluate_needs_always_includes_grind() {
        let needs = evaluate_needs(1.0, 1.0, false, false, false, false, 60);
        assert!(needs.iter().any(|(p, _)| *p == TravelPurpose::GRIND));
    }

    /// A free bot never runs its own quest log (D25): no need ever routes it to a quest giver or a
    /// quest taker. Incomplete quests it holds (shared by its master) still route it to their
    /// objective, ahead of grinding.
    #[test]
    fn a_free_bot_is_never_routed_to_a_quest_giver_or_taker() {
        let needs = evaluate_needs(1.0, 1.0, false, false, true, false, 30);
        assert!(
            needs.iter().all(
                |(p, _)| !p.intersects(TravelPurpose::QUEST_GIVER | TravelPurpose::QUEST_TAKER)
            ),
            "no need may send a free bot to collect or hand in quests: {needs:?}"
        );
        assert_eq!(
            needs.first().map(|e| e.0),
            Some(TravelPurpose::QUEST_ALL_OBJ),
            "an incomplete quest routes the bot to its objective before grinding"
        );
    }

    /// Quest work outranks grinding, but a real maintenance need still outranks both.
    #[test]
    fn a_pressing_errand_still_outranks_quest_travel() {
        let needs = evaluate_needs(0.1, 1.0, false, false, true, false, 30);
        assert_eq!(
            needs.first().map(|e| e.0),
            Some(TravelPurpose::REPAIR),
            "failing gear is fixed before questing"
        );
    }

    #[test]
    fn grind_is_the_discretionary_fallback_when_there_is_no_quest_work() {
        // A bot with no maintenance need AND no quest work (nothing in the log) must still grind
        // rather than wander: GRIND outranks Explore/RPG so it heads for a level-appropriate spot
        // instead of evacuating to a city.
        let needs = evaluate_needs(1.0, 1.0, false, false, false, false, 1);
        assert_eq!(
            needs.first().map(|e| e.0),
            Some(TravelPurpose::GRIND),
            "with nothing pressing and no quest work, grind should be the chosen purpose"
        );
    }

    /// A bot never trades on the auction house itself (D25 §2a): full bags send it to a vendor,
    /// and no need ever routes it to an auctioneer to list its surplus.
    #[test]
    fn full_bags_route_to_a_vendor_never_to_the_auction_house() {
        let needs = evaluate_needs(1.0, 1.0, true, true, false, true, 30);
        assert_eq!(needs.first().map(|e| e.0), Some(TravelPurpose::VENDOR));
        assert!(
            needs.iter().all(|(p, _)| *p != TravelPurpose::AH),
            "no need may send a bot to list on the AH: {needs:?}"
        );
    }
}
