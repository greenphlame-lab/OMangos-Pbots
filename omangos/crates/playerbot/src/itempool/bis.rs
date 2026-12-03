//! Best-in-slot (BiS) equip scoring hook.
//!
//! The event-driven bot brain equips a received item iff it strictly beats the
//! worn item for its slot (`docs/design/bot-event-driven-brain.md` §5). The
//! score is **BiS-first, stat-weight-second**:
//!
//! ```text
//! score(item) =
//!     item ∈ BiS[spec] ?  BIS_FLOOR + phase * PHASE_WEIGHT   // newer phase > older phase
//!                      :  live_stat_weight(item, spec)        // always < BIS_FLOOR
//! ```
//!
//! Because [`BIS_FLOOR`] sits far above any raw stat weight (a `u32`), any BiS
//! piece outranks every non-BiS one, and a later-phase BiS outranks an
//! earlier-phase BiS for the same slot — so gear stays monotonic upgrade-only
//! and never downgrades across content phases (`bot-gear-thrashing` law).
//!
//! **BiS *data* is net-new content populated later.** [`BIS_TABLE`] is a real
//! lookup that is currently empty, so [`bis_score`] returns `None` for every
//! item today and every equip decision falls through to spec-aware stat
//! weights. Wiring the lookup now keeps the equip path ready: the day rows land
//! (here or from a DB load) the BiS-first ordering activates with no further
//! code change.

use crate::itempool::host;

/// Floor score for any BiS item. Chosen far above the maximum possible raw
/// stat weight (a `u32`, `< 2^32`) so a BiS piece always outranks any non-BiS,
/// stat-weighted item. `2^40`.
const BIS_FLOOR: u64 = 1 << 40;

/// Per-phase score increment. A BiS item from a later content phase scores
/// above one from an earlier phase for the same slot, so the bot upgrades
/// forward through phases and never downgrades. `2^20` — comfortably below the
/// gap to the next non-BiS band, and large enough to separate every phase.
const PHASE_WEIGHT: u64 = 1 << 20;

// Invariants the BiS-first ordering relies on, checked at compile time: the floor must dominate the
// largest possible raw stat weight (a `u32`), and each phase step must stay within the floor's
// headroom so a BiS item never collides with the non-BiS band.
const _: () = assert!(BIS_FLOOR > u32::MAX as u64);
const _: () = assert!(PHASE_WEIGHT < BIS_FLOOR);

/// One BiS assignment: a `(spec_id, item entry)` that is best-in-slot at
/// content `phase`.
struct BisRow {
    spec_id: u32,
    entry: u32,
    phase: u32,
}

/// The BiS table, keyed by `(spec_id, entry)`. **Empty today** — populated from
/// content data later. This is a real (currently empty) lookup, not a stub: the
/// scan below runs every call and simply finds nothing, so [`bis_score`]
/// returns `None` and the equip path uses stat weights. Adding rows (or
/// swapping this for a DB-backed load) activates BiS-first ordering unchanged.
static BIS_TABLE: &[BisRow] = &[];

/// The BiS phase of `entry` under `spec_id`, or `None` when it is not a
/// best-in-slot item for that spec.
fn bis_phase(spec_id: u32, entry: u32) -> Option<u32> {
    BIS_TABLE
        .iter()
        .find(|row| row.spec_id == spec_id && row.entry == entry)
        .map(|row| row.phase)
}

/// The BiS score of `entry` under `spec_id`, or `None` when `entry` is not
/// best-in-slot for that spec (caller falls back to the stat weight). A later
/// content phase scores strictly higher, so BiS gear upgrades forward and never
/// downgrades. Returns `None` for every item until [`BIS_TABLE`] is populated.
#[must_use]
pub fn bis_score(spec_id: u32, entry: u32) -> Option<u64> {
    let phase = bis_phase(spec_id, entry)?;
    Some(BIS_FLOOR + u64::from(phase) * PHASE_WEIGHT)
}

/// The spec-aware equip score for `entry` on the bot `guid_low` under `spec_id`:
/// BiS-first ([`bis_score`]), stat-weight-second
/// ([`live_stat_weight`](host::live_stat_weight)). Returns `0` when the bot
/// cannot use the item or the itempool is not initialised — the caller treats
/// `0` as "no stat signal" and orders such items purely by quality/item-level,
/// preserving the pre-spec behaviour for stat-less items.
///
/// `spec_id == 0` lets the stat-weight path auto-derive the bot's spec; prefer
/// passing a spec resolved once via [`resolve_spec_id`] when scoring many items.
#[must_use]
pub fn equip_score(guid_low: u32, entry: u32, spec_id: u32) -> u64 {
    bis_score(spec_id, entry)
        .unwrap_or_else(|| u64::from(host::owned_stat_weight(guid_low, entry, spec_id)))
}

/// Resolve the bot's stable, talent-derived spec id once, to pass into
/// [`equip_score`] / [`bis_score`] for a batch of items. Returns `0` when the
/// itempool is not initialised or the bot's active tree has no registered
/// weight scale (in which case `equip_score` auto-derives per item).
#[must_use]
pub fn resolve_spec_id(guid_low: u32) -> u32 {
    host::player_spec_id(guid_low)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bis_score_empty_table_is_none() {
        // No BiS rows yet → every item falls through to stat weights.
        assert_eq!(bis_score(1, 12345), None);
        assert_eq!(bis_score(0, 0), None);
    }

    #[test]
    fn equip_score_falls_through_to_stat_weight_without_install() {
        // Itempool not installed here → live_stat_weight is 0 → equip_score 0.
        host::shutdown();
        assert_eq!(equip_score(42, 12345, 1), 0);
        assert_eq!(resolve_spec_id(42), 0);
    }
}
