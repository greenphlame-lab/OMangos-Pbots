//! Factory `InitTalents` — mirrors `PlayerbotFactory::InitTalents(specNo)`.
//!
//! The C++ source walks `sTalentStore`, keeps rows whose `TalentTab` matches
//! `spec_no` and whose `ClassMask` covers the bot's class, groups them by
//! `Row`, then for each row tries up to 3 random picks: each pick is a
//! `TalentEntry` whose ranks are learned in order until the bot has spent 5
//! points (or run out of free talent points). After every `learnSpell` the
//! C++ code calls `Player::UpdateFreeTalentPoints(false)` to recompute the
//! remaining budget.
//!
//! The DBC walk and the two counter helpers (`GetFreeTalentPoints`,
//! `UpdateFreeTalentPoints(false)`) live in `BotBridge.cpp`; this module
//! owns the grouping, random selection, and per-row spend loop.

use super::FactoryTransaction;
use playerbot_world::{BotTalentEntry, World};
use std::collections::BTreeMap;

/// Points spent per row budget (matches the C++ source's inner guard
/// `freePoints - GetFreeTalentPoints() < 5`).
const POINTS_PER_ROW: u32 = 5;
/// Per-row retry budget before moving on (matches C++ `attemptCount < 3`).
const ATTEMPTS_PER_ROW: u32 = 3;

/// Fill the bot's `spec_no` talent tab with randomly-selected talents until
/// free talent points are exhausted.
pub fn init_talents(tx: &mut FactoryTransaction<'_>, spec_no: u32) {
    init_talents_in(tx.world_mut(), spec_no);
}

/// Mirror of `PlayerbotFactory::InitTalentsTree`: pick (or recall) the spec
/// the bot should invest into, spend its points there, and if any points
/// remain, dump them into the complementary tab. The spec-picking state
/// management (sRandomPlayerbotMgr get/set + config roll) is bundled into
/// the single `bot_pick_spec_no` FFI call.
pub fn init_talents_tree(tx: &mut FactoryTransaction<'_>, incremental: bool) {
    init_talents_tree_in(tx.world_mut(), incremental);
}

/// Core of [`init_talents`] operating directly on the `World` seam, so both
/// the one-shot factory (via [`FactoryTransaction`]) and the live BT tick
/// (`tick_apply_talent_build`) share one faithful allocation path.
pub fn init_talents_in(world: &mut dyn World, spec_no: u32) {
    let budget = world.bot_free_talent_points();
    spend_talents(world, spec_no, budget);
}

/// Spend at most `budget` talent points in the `spec_no` tab and return what is left.
///
/// The budget is counted here, one point per rank learned, instead of re-reading the world's free
/// points after each learn. On the live map the two agree, but a bot's level-up runs in the parallel
/// decide phase, where a learn is only queued and the free points read from the tick's snapshot
/// never go down: every rank of every talent in every row was learned, so a level-10 rogue came out
/// with 31 max-rank talents across all three trees (Silvermoon, Dec 1). A rank the bot already holds
/// (it or a higher one) costs nothing and is skipped.
/// upstream: `PlayerbotFactory::InitTalents` (the `freePoints - GetFreeTalentPoints() < 5` loop)
fn spend_talents(world: &mut dyn World, spec_no: u32, mut budget: u32) -> u32 {
    // `spec_no` is bounded to 0..=2 by the caller, but the C++ source and the
    // FFI both take it as u32 / u8. Clamp defensively.
    let spec = u8::try_from(spec_no.min(u32::from(u8::MAX))).unwrap_or(u8::MAX);

    let talents = world.get_class_talents(spec);
    if talents.is_empty() {
        return budget;
    }

    // Group by row so we can drain rows independently.
    let mut rows: BTreeMap<u32, Vec<BotTalentEntry>> = BTreeMap::new();
    for &t in &talents {
        rows.entry(t.row).or_default().push(t);
    }

    for (_row, mut pool) in rows {
        if budget == 0 {
            break;
        }
        let start = budget;
        let mut attempts: u32 = 0;
        while !pool.is_empty()
            && start.saturating_sub(budget) < POINTS_PER_ROW
            && attempts < ATTEMPTS_PER_ROW
            && budget > 0
        {
            attempts += 1;
            let idx =
                world.random_u32(0, u32::try_from(pool.len() - 1).unwrap_or(u32::MAX)) as usize;
            let talent = pool.swap_remove(idx);

            // Ranks already held (this one or a higher one) are paid for: start above the highest.
            let held = talent
                .rank_ids
                .iter()
                .rposition(|&id| id != 0 && world.bot_has_spell(id))
                .map_or(0, |top| top + 1);
            for &spell_id in talent.rank_ids.iter().skip(held) {
                if spell_id == 0 {
                    continue;
                }
                if budget == 0 {
                    break;
                }
                world.bot_learn_spell(spell_id);
                world.bot_update_free_talent_points();
                budget -= 1;
            }
        }
    }
    budget
}

/// Core of [`init_talents_tree`] operating directly on the `World` seam.
pub fn init_talents_tree_in(world: &mut dyn World, incremental: bool) {
    let spec_no = world.bot_pick_spec_no(incremental);
    let budget = world.bot_free_talent_points();
    let left = spend_talents(world, spec_no, budget);

    if left > 0 {
        // Dump any leftover points into the complementary tab. The C++
        // source computes `2 - specNo`; `saturating_sub` keeps us safe if
        // the picker ever returns a value > 2.
        let other = 2u32.saturating_sub(spec_no);
        spend_talents(world, other, left);
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::with_tx;
    use playerbot_world::{BotTalentEntry, MockEvent, MockWorld, World};

    fn talent(row: u32, ranks: [u32; 5]) -> BotTalentEntry {
        BotTalentEntry {
            row,
            rank_ids: ranks,
        }
    }

    fn learned(w: &MockWorld) -> Vec<u32> {
        w.events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::LearnSpell(id) => Some(*id),
                _ => None,
            })
            .collect()
    }

    fn pick_calls(w: &MockWorld) -> Vec<bool> {
        w.events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::PickSpecNo { incremental } => Some(*incremental),
                _ => None,
            })
            .collect()
    }

    /// The decide phase's snapshot never shows the free points going down; the budget passed in is
    /// what bounds the spend (a level-10 rogue once came out with 31 max-rank talents).
    #[test]
    fn the_budget_bounds_the_spend_whatever_the_world_reports() {
        let ranks = [300u32, 301, 302, 303, 304];
        let mut w = MockWorld::builder()
            .class_talents(0, vec![talent(0, ranks), talent(1, [310, 311, 312, 0, 0])])
            .free_talent_points(30)
            .build();
        let left = spend_talents(&mut w, 0, 1);
        assert_eq!(left, 0);
        assert_eq!(learned(&w).len(), 1, "one point buys one rank");
    }

    #[test]
    fn no_talents_is_noop() {
        let mut w = MockWorld::builder().free_talent_points(5).build();
        with_tx(&mut w, |tx| init_talents(tx, 0));
        assert!(learned(&w).is_empty());
        assert_eq!(w.bot_free_talent_points(), 5);
    }

    #[test]
    fn spends_all_points_in_one_row() {
        // Single row with a 5-rank talent; free points = 5 → every rank learned.
        let ranks = [100u32, 101, 102, 103, 104];
        let mut w = MockWorld::builder()
            .class_talents(0, vec![talent(0, ranks)])
            .free_talent_points(5)
            .build();
        with_tx(&mut w, |tx| init_talents(tx, 0));
        assert_eq!(learned(&w).as_slice(), &ranks);
        assert_eq!(w.bot_free_talent_points(), 0);
    }

    #[test]
    fn stops_learning_when_budget_zero() {
        // Two rows with 5-rank talents, but only 3 points available.
        let row0 = [200u32, 201, 202, 203, 204];
        let row1 = [300u32, 301, 302, 303, 304];
        let mut w = MockWorld::builder()
            .class_talents(0, vec![talent(0, row0), talent(1, row1)])
            .free_talent_points(3)
            .build();
        with_tx(&mut w, |tx| init_talents(tx, 0));
        let l = learned(&w);
        assert_eq!(l.len(), 3);
        // All learned ranks must come from the first row (budget exhausted
        // before we reach row 1).
        for id in &l {
            assert!(row0.contains(id), "spent {id} outside row 0");
        }
        assert_eq!(w.bot_free_talent_points(), 0);
    }

    #[test]
    fn skips_zero_rank_ids() {
        // Talent with only 2 ranks (the rest are 0) — should stop at 2.
        let ranks = [400u32, 401, 0, 0, 0];
        let mut w = MockWorld::builder()
            .class_talents(0, vec![talent(0, ranks)])
            .free_talent_points(5)
            .build();
        with_tx(&mut w, |tx| init_talents(tx, 0));
        assert_eq!(learned(&w).as_slice(), &[400u32, 401]);
        assert_eq!(w.bot_free_talent_points(), 3);
    }

    #[test]
    fn visits_multiple_rows_when_budget_allows() {
        // Two rows, 10 points → both should see spending.
        let row0 = [500u32, 501, 502, 503, 504];
        let row1 = [600u32, 601, 602, 603, 604];
        let mut w = MockWorld::builder()
            .class_talents(0, vec![talent(0, row0), talent(1, row1)])
            .free_talent_points(10)
            .build();
        with_tx(&mut w, |tx| init_talents(tx, 0));
        let l = learned(&w);
        assert_eq!(l.len(), 10);
        assert!(l.iter().any(|id| row0.contains(id)));
        assert!(l.iter().any(|id| row1.contains(id)));
        assert_eq!(w.bot_free_talent_points(), 0);
    }

    #[test]
    fn tree_spends_in_picked_spec_only_when_budget_fits() {
        // Picker returns spec 1. Budget = 5, row in picked spec soaks it all,
        // so no fallback into the complementary tab happens.
        let row0 = [700u32, 701, 702, 703, 704];
        let mut w = MockWorld::builder()
            .class_talents(1, vec![talent(0, row0)])
            .free_talent_points(5)
            .spec_tab(1)
            .build();
        with_tx(&mut w, |tx| init_talents_tree(tx, false));
        assert_eq!(learned(&w).len(), 5);
        assert_eq!(pick_calls(&w).as_slice(), &[false]);
        assert_eq!(w.bot_free_talent_points(), 0);
    }

    #[test]
    fn tree_propagates_incremental_flag() {
        let mut w = MockWorld::builder().spec_tab(2).build();
        with_tx(&mut w, |tx| init_talents_tree(tx, true));
        assert_eq!(pick_calls(&w).as_slice(), &[true]);
    }
}
