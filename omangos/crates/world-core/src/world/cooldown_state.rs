//! Per-map cooldown state, extracted from [`MapState`](super::MapState).
//!
//! The cooldown timers a map tracks — global cooldown, per-spell cooldowns, shared category
//! cooldowns, and hidden per-aura proc cooldowns — grouped into one owned sub-struct. Pure data
//! grouping; the cast/cooldown handlers stay on `MapState`. Byte-identical — the fields and their
//! docs move verbatim. Field-grouping is layout-only, so the cast-time cooldown checks keep the same
//! access cost (a local world-tick p50/p99 profiling checkpoint is owed on the combat core; it
//! cannot run headless).

use std::collections::HashMap;
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

/// Renders a remaining cooldown the way `.cooldown list` prints it: `"<m>m <s>s <ms>ms"`.
///
/// Each component is taken modulo the next unit up. Upstream stops at the minute, so it drops the
/// hours outright and a 90-minute cooldown reads `"30m 0s 0ms"`; this port leads with an `<h>h`
/// field once a cooldown reaches an hour — `UPSTREAM_BUGS.md` (`.cooldown list` drops the hours of
/// a long cooldown).
///
/// upstream: classic/src/game/Entities/Object.cpp `ConvertMillisecondToStr` (:2813)
pub(crate) fn duration_str(remaining: Duration) -> String {
    let millis = remaining.as_millis();
    let hours = millis / (60 * 60 * 1000);
    let minutes = (millis % (60 * 60 * 1000)) / (60 * 1000);
    let seconds = (millis % (60 * 1000)) / 1000;
    let sub_second = millis % 1000;
    if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s {sub_second}ms")
    } else {
        format!("{minutes}m {seconds}s {sub_second}ms")
    }
}

/// A map's cooldown timers.
#[derive(Default)]
pub(crate) struct CooldownState {
    /// When the last of each unit's running global cooldowns ends, across every
    /// `StartRecoveryCategory` — upstream's `HasGCD(nullptr)` (`!m_GCDCatMap.empty()`) view, which
    /// the cooldown dump and the bot readiness probe read. A cast's own gate reads
    /// [`gcd_categories`](Self::gcd_categories).
    pub(crate) gcd_ready: HashMap<ObjectGuid, Instant>,
    /// The global cooldown per `(unit, StartRecoveryCategory)`, as upstream keys it — what
    /// `HasGCD(spell)` reads for a spell of that category. A live entry is never pushed out by a
    /// later one (`m_GCDCatMap.emplace`).
    /// upstream: classic/src/game/Entities/Object.h `WorldObject::m_GCDCatMap`
    pub(crate) gcd_categories: HashMap<(ObjectGuid, u32), Instant>,
    /// When each unit's category-made global cooldown ends: a cooldown started in a
    /// `SpellCategory.dbc` category flagged `CooldownIsGlobal` is kept here instead of under its
    /// category, and holds every spell of the unit until it lapses. Unrelated to the
    /// `StartRecoveryTime` global cooldown ([`gcd_categories`](Self::gcd_categories)).
    /// upstream: classic/src/game/Entities/Object.h `CooldownContainer::m_globalCooldown`
    pub(crate) global: HashMap<ObjectGuid, Instant>,
    /// Per-spell cooldowns: `(unit, spell)` ready time.
    pub(crate) spell: HashMap<(ObjectGuid, u32), Instant>,
    /// The item entry each live [`spell`](Self::spell) cooldown was recorded by, absent for a cast
    /// with no item: an item cast is held only by a record of its own item.
    /// upstream: classic/src/game/Entities/Object.h `CooldownData::m_itemId`
    pub(crate) spell_item: HashMap<(ObjectGuid, u32), u32>,
    /// The category each live cooldown record carries — the spell's own `Category`, or the
    /// casting item's override — recorded even when that category has no recovery of its own, as
    /// the reference's record keeps it. `SMSG_INITIAL_SPELLS` writes it beside the spell id.
    /// upstream: classic/src/game/Entities/Object.h `CooldownData::m_category`
    pub(crate) spell_category: HashMap<(ObjectGuid, u32), u32>,
    /// Shared category cooldowns: `(unit, category)` ready time.
    pub(crate) category: HashMap<(ObjectGuid, u32), Instant>,
    /// Which spell opened each live category cooldown: `(unit, category) -> spell id`.
    ///
    /// Upstream keeps ONE cooldown record per spell holding both expiry times, plus a category ->
    /// record index; this port splits the two expiries into [`Self::spell`] and [`Self::category`],
    /// which on its own loses the "which spell owns this category" link that
    /// `CooldownContainer::RemoveBySpellId` needs — removing a spell's cooldown erases the category
    /// expiry it owns with it. That link lives here. Ownership is taken by the FIRST spell to open
    /// the category and kept while the cooldown runs ("we must keep original category cd owner for
    /// sake of client sync"); a later spell sharing the category only pushes the expiry out.
    ///
    /// upstream: classic/src/game/Entities/Object.h `CooldownContainer` (`m_categoryMap`)
    pub(crate) category_owner: HashMap<(ObjectGuid, u32), u32>,
    /// Per-aura hidden proc cooldowns (`spell_proc_event.cooldown`).
    pub(crate) proc: HashMap<(ObjectGuid, u32), Instant>,
    /// Short per-bot backoff for the emergency-potion reclassify: when a bot's carried items yield no
    /// usable emergency potion, its ready time is stamped here so the reactive low-HP combat leaf
    /// stops re-running the `item_template` subclass scan every tick. Time-based, so it self-clears
    /// once the window lapses (the scan re-checks after that, picking up a newly looted potion).
    pub(crate) no_emergency_potion: HashMap<ObjectGuid, Instant>,
}

impl CooldownState {
    /// Records `unit`'s global cooldown for `category` until `ready`, unless one is still running
    /// for it. upstream: classic/src/game/Entities/Object.cpp `WorldObject::AddGCD`
    /// (`m_GCDCatMap.emplace(StartRecoveryCategory, …)`)
    pub(crate) fn add_gcd_category(
        &mut self,
        unit: ObjectGuid,
        category: u32,
        ready: Instant,
        now: Instant,
    ) {
        let entry = self.gcd_categories.entry((unit, category)).or_insert(ready);
        if *entry <= now {
            *entry = ready;
        }
    }

    /// Folds a new global cooldown ending at `ready` into `unit`'s any-category deadline: a live one
    /// is only ever pushed out — a category's live entry is never overwritten
    /// (`m_GCDCatMap.emplace`), so the union of them cannot end earlier than it already does.
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::AddGCD` (:2599-2606)
    pub(crate) fn add_gcd_any(&mut self, unit: ObjectGuid, ready: Instant, now: Instant) {
        let entry = self.gcd_ready.entry(unit).or_insert(ready);
        if *entry <= now || *entry < ready {
            *entry = ready;
        }
    }

    /// Whether `unit` has a global cooldown running for `category`. upstream:
    /// classic/src/game/Entities/Object.cpp `WorldObject::HasGCD` (:2608-2616)
    pub(crate) fn has_gcd(&self, unit: ObjectGuid, category: u32, now: Instant) -> bool {
        self.gcd_categories
            .get(&(unit, category))
            .is_some_and(|&ready| ready > now)
    }

    /// Clears `player`'s cooldown on `spell` — both its own recovery and the shared-category
    /// recovery it owns — and returns the [`wire::server::cooldowns::clear_cooldown`] packet for
    /// the caller to send.
    ///
    /// Dropping the category half is not optional: upstream erases the whole cooldown record, and
    /// most of what a reset is asked to ready (Vanish, Sprint, Evasion, Kidney Shot, Gouge, Kick,
    /// Stealth, Distract, Frost Nova) carries a category recovery and NO spell recovery, so a
    /// spell-only clear readies nothing at all.
    ///
    /// upstream: classic/src/game/Entities/Object.h `CooldownContainer::RemoveBySpellId` +
    /// classic/src/game/Entities/Player.cpp `Player::RemoveSpellCooldown`
    pub(crate) fn clear(
        &mut self,
        player: ObjectGuid,
        spell: u32,
    ) -> (wire::ServerOpcode, Vec<u8>) {
        self.spell.remove(&(player, spell));
        let owned: Vec<u32> = self
            .category_owner
            .iter()
            .filter(|&(&(who, _), &owner)| who == player && owner == spell)
            .map(|(&(_, category), _)| category)
            .collect();
        for category in owned {
            self.category.remove(&(player, category));
            self.category_owner.remove(&(player, category));
        }
        wire::server::cooldowns::clear_cooldown(spell, player.raw())
    }

    /// Starts (or refreshes) `unit`'s shared-category cooldown for `category`, ending at `ready`,
    /// as opened by `spell`. The first spell to open a live category keeps ownership; a later one
    /// sharing the category only pushes the expiry out.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `CooldownContainer::AddCooldown`
    pub(crate) fn start_category(
        &mut self,
        unit: ObjectGuid,
        category: u32,
        spell: u32,
        ready: Instant,
        now: Instant,
    ) {
        // A category whose cooldown has already lapsed is unowned — upstream's `Update()` erases
        // the expired record and its category index, so the next caster takes ownership.
        let held = self
            .category
            .get(&(unit, category))
            .is_some_and(|&at| at > now);
        self.category.insert((unit, category), ready);
        if !held {
            self.category_owner.insert((unit, category), spell);
        }
    }

    /// Whether `unit` is still waiting on `spell`'s own recovery or on `category`'s shared
    /// recovery at `now`. upstream: classic/src/game/Entities/Object.cpp
    /// `WorldObject::IsSpellReady` (negated).
    pub(crate) fn on_cooldown(
        &self,
        unit: ObjectGuid,
        spell: u32,
        category: u32,
        now: Instant,
    ) -> bool {
        if self.spell.get(&(unit, spell)).is_some_and(|&at| at > now) {
            return true;
        }
        category != 0
            && self
                .category
                .get(&(unit, category))
                .is_some_and(|&at| at > now)
    }

    /// Whether `unit`'s own cooldown record for `spell` is still running and is the permanent
    /// "wait for the event" lock a [`crate::spells::SPELL_ATTR_COOLDOWN_ON_EVENT`] spell holds
    /// while its aura is up (a [`PERMANENT_COOLDOWN`] entry), not an ordinary expiring cooldown.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellOnPermanentCooldown`
    /// (:2757-2770)
    pub(crate) fn on_permanent_cooldown(&self, unit: ObjectGuid, spell: u32, now: Instant) -> bool {
        self.spell
            .get(&(unit, spell))
            .is_some_and(|&at| at.saturating_duration_since(now) > PERMANENT_COOLDOWN / 2)
    }

    /// `unit`'s running cooldowns as the pet/possess bar's trailing block: one row per cooldown
    /// record, ordered by spell id, carrying the record's remaining spell and category recovery.
    ///
    /// Upstream keeps one record per spell holding both expiries; this port splits them, so a
    /// record is rebuilt from a spell's own entry plus the category it OWNS (see
    /// [`Self::category_owner`]) — a spell sharing a category it does not own carries no category
    /// time, as upstream's record for it carries none. `category_of` gives a spell's category. A
    /// record with neither recovery running is skipped. A [`PERMANENT_COOLDOWN`] block (a
    /// cooldown-on-event spell whose aura is still up) is upstream's `IsPermanent()` record: both
    /// durations zero, `0x0800_0000` OR-ed into the category one.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::CharmCooldownInitialize` (:12522-12556)
    pub(crate) fn charm_cooldowns(
        &self,
        unit: ObjectGuid,
        now: Instant,
        category_of: impl Fn(u32) -> u32,
    ) -> Vec<wire::server::pet::PetSpellCooldown> {
        /// upstream: `catCDDuration |= 0x8000000` for `cdData->IsPermanent()`.
        const PERMANENT_FLAG: u32 = 0x0800_0000;
        let remaining_ms = |at: Instant| {
            u32::try_from(at.saturating_duration_since(now).as_millis()).unwrap_or(u32::MAX)
        };
        let mut records: Vec<u32> = self
            .spell
            .keys()
            .filter(|&&(who, _)| who == unit)
            .map(|&(_, spell)| spell)
            .chain(
                self.category_owner
                    .iter()
                    .filter(|&(&(who, _), _)| who == unit)
                    .map(|(_, &spell)| spell),
            )
            .collect();
        records.sort_unstable();
        records.dedup();
        records
            .into_iter()
            .filter_map(|spell| {
                let category = category_of(spell);
                let spell_at = self.spell.get(&(unit, spell)).copied();
                if spell_at
                    .is_some_and(|at| at.saturating_duration_since(now) > PERMANENT_COOLDOWN / 2)
                {
                    return Some(wire::server::pet::PetSpellCooldown {
                        spell_id: u16::try_from(spell).unwrap_or(u16::MAX),
                        category: u16::try_from(category).unwrap_or(u16::MAX),
                        spell_cd_ms: 0,
                        category_cd_ms: PERMANENT_FLAG,
                    });
                }
                let spell_cd_ms = spell_at.map_or(0, remaining_ms);
                let category_cd_ms = if category != 0
                    && self.category_owner.get(&(unit, category)) == Some(&spell)
                {
                    self.category
                        .get(&(unit, category))
                        .copied()
                        .map_or(0, remaining_ms)
                } else {
                    0
                };
                (spell_cd_ms != 0 || category_cd_ms != 0).then(|| {
                    wire::server::pet::PetSpellCooldown {
                        spell_id: u16::try_from(spell).unwrap_or(u16::MAX),
                        category: u16::try_from(category).unwrap_or(u16::MAX),
                        spell_cd_ms,
                        category_cd_ms,
                    }
                })
            })
            .collect()
    }
}

/// How far out a cooldown-on-event spell's block is set while its aura is up — upstream's
/// `IsPermanent()` cooldown, which has no expiry. This port has only `Instant`s, so "permanent" is
/// a year away, and anything more than half of that out is read back as permanent.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellCooldown`
/// (`AddCooldown(…, permanent = true)` for `SPELL_ATTR_COOLDOWN_ON_EVENT`)
pub(crate) const PERMANENT_COOLDOWN: Duration = Duration::from_hours(24 * 365);

#[cfg(test)]
mod tests {
    use super::*;

    /// A player guid to hang the timers on.
    fn rogue() -> ObjectGuid {
        ObjectGuid::from_high_counter(shared::HighGuid::Player, 1)
    }

    /// `.cooldown list` keeps the hours of a long cooldown. Upstream's `ConvertMillisecondToStr`
    /// takes the minutes modulo an hour and prints no hour field, so 90 minutes read as 30 —
    /// `UPSTREAM_BUGS.md` (`.cooldown list` drops the hours of a long cooldown). Under an hour the
    /// line is upstream's, unchanged.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `ConvertMillisecondToStr` (:2813)
    #[test]
    fn a_cooldown_readout_keeps_its_hours() {
        assert_eq!(
            duration_str(Duration::from_millis(90 * 60 * 1000 + 5_250)),
            "1h 30m 5s 250ms"
        );
        assert_eq!(duration_str(Duration::from_hours(2)), "2h 0m 0s 0ms");
        assert_eq!(
            duration_str(Duration::from_millis(59 * 60 * 1000 + 1)),
            "59m 0s 1ms"
        );
    }

    // Vanish (1856) has NO spell recovery: its 5 minutes are category 39's. Preparation clears it by
    // erasing the whole cooldown record, so a spell-keyed clear has to take the category with it.
    #[test]
    fn clearing_a_spell_drops_the_category_cooldown_it_opened() {
        // Arrange: Vanish opens category 39 for 5 minutes.
        let mut state = CooldownState::default();
        let now = Instant::now();
        state.start_category(rogue(), 39, 1856, now + Duration::from_mins(5), now);

        // Act: Preparation clears Vanish.
        let _body = state.clear(rogue(), 1856);

        // Assert
        assert!(
            !state.on_cooldown(rogue(), 1856, 39, now),
            "Vanish must be ready again"
        );
        assert!(
            !state.category_owner.contains_key(&(rogue(), 39)),
            "the category's owner must be released with it"
        );
    }

    // The pet bar's cooldown block rebuilds upstream's one-record-per-spell view: a spell's own
    // recovery and the category it OWNS share a row, a category-only cooldown (Vanish) still gets
    // its owner's row, a sharer that does not own the category gets no category time, and the
    // rows come out in spell-id order. upstream: Unit.cpp `Unit::CharmCooldownInitialize`.
    #[test]
    fn charm_cooldowns_rebuild_one_row_per_cooldown_record() {
        // Arrange
        let mut state = CooldownState::default();
        let now = Instant::now();
        let category_of = |spell: u32| match spell {
            1856 => 39,
            1776 | 1777 => 33,
            _ => 0,
        };
        state.start_category(rogue(), 39, 1856, now + Duration::from_secs(300), now);
        state
            .spell
            .insert((rogue(), 1777), now + Duration::from_secs(4));
        state.start_category(rogue(), 33, 1776, now + Duration::from_secs(10), now);
        state.start_category(rogue(), 33, 1777, now + Duration::from_secs(10), now);
        // Lapsed, and someone else's: neither is a row.
        state.spell.insert((rogue(), 2983), now);
        state.spell.insert(
            (
                ObjectGuid::from_high_counter(shared::HighGuid::Player, 2),
                1,
            ),
            now + Duration::from_secs(5),
        );

        // Act
        let rows = state.charm_cooldowns(rogue(), now, category_of);

        // Assert
        let rows: Vec<_> = rows
            .iter()
            .map(|r| (r.spell_id, r.category, r.spell_cd_ms, r.category_cd_ms))
            .collect();
        assert_eq!(
            rows,
            [
                (1776, 33, 0, 10_000),
                (1777, 33, 4_000, 0),
                (1856, 39, 0, 300_000),
            ]
        );
    }

    // A cooldown-on-event spell's block (its aura is still up) is upstream's permanent record:
    // both durations zero, the permanent bit in the category word.
    #[test]
    fn a_permanent_block_is_sent_as_upstreams_permanent_record() {
        let mut state = CooldownState::default();
        let now = Instant::now();
        state
            .spell
            .insert((rogue(), 1784), now + PERMANENT_COOLDOWN);

        let rows = state.charm_cooldowns(rogue(), now, |_| 0);

        assert_eq!(rows.len(), 1);
        let row = rows.first().expect("one row");
        assert_eq!(
            (row.spell_id, row.spell_cd_ms, row.category_cd_ms),
            (1784, 0, 0x0800_0000)
        );
    }

    // "We must keep original category cd owner for sake of client sync": a second spell sharing the
    // category refreshes the timer but does not take it over, so clearing IT leaves the wait intact.
    #[test]
    fn a_second_spell_sharing_a_live_category_does_not_take_it_over() {
        // Arrange: Gouge (1776) opens category 33; its rank 2 (1777) refreshes it.
        let mut state = CooldownState::default();
        let now = Instant::now();
        state.start_category(rogue(), 33, 1776, now + Duration::from_secs(10), now);
        state.start_category(rogue(), 33, 1777, now + Duration::from_secs(10), now);

        // Act
        let _body = state.clear(rogue(), 1777);

        // Assert
        assert!(
            state.on_cooldown(rogue(), 1777, 33, now),
            "the owner still holds category 33"
        );
        assert_eq!(state.category_owner.get(&(rogue(), 33)), Some(&1776));
    }

    // Once the category cooldown has lapsed, upstream's `Update()` has dropped the record, so the
    // next spell to use the category owns it.
    #[test]
    fn an_expired_category_is_taken_over_by_the_next_spell() {
        // Arrange: an already-expired category-39 entry from Vanish.
        let mut state = CooldownState::default();
        let now = Instant::now();
        let long_ago = now - Duration::from_mins(10);
        state.start_category(
            rogue(),
            39,
            1856,
            long_ago,
            long_ago - Duration::from_secs(1),
        );

        // Act: the higher Vanish rank opens it afresh.
        state.start_category(rogue(), 39, 1857, now + Duration::from_mins(5), now);

        // Assert
        assert_eq!(state.category_owner.get(&(rogue(), 39)), Some(&1857));
    }

    // A spell recovery with no category at all still clears, and clears nothing else.
    #[test]
    fn clearing_a_plain_recovery_leaves_other_categories_alone() {
        // Arrange: Blind (2094) on a plain recovery, Sprint (2983) holding category 44.
        let mut state = CooldownState::default();
        let now = Instant::now();
        state
            .spell
            .insert((rogue(), 2094), now + Duration::from_mins(5));
        state.start_category(rogue(), 44, 2983, now + Duration::from_mins(5), now);

        // Act
        let _body = state.clear(rogue(), 2094);

        // Assert
        assert!(!state.on_cooldown(rogue(), 2094, 0, now));
        assert!(
            state.on_cooldown(rogue(), 2983, 44, now),
            "Sprint's category must survive an unrelated clear"
        );
    }
}
