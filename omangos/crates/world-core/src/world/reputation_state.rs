//! Reputation reward tables + gain math, extracted from [`MapState`](super::MapState).
//!
//! The three read-only, DB-loaded reputation stores (on-kill rewards, spillover templates, per-source
//! reward rates) and the pure reputation-gain formulas that consume them. These are the reputation
//! *subsystem*: static data + math with no map/session coupling, so unlike the battleground/continent
//! slices nothing is behaviour that reaches into the map. The map-coupled reputation *operations*
//! (`modify_reputation`, spillover application, packet refresh) stay on `MapState` in `world.rs` and
//! call into these — they cross the map/player and network subsystems, so per the decomposition's
//! method-placement rule they remain on the facade. A later slice groups the three `Arc<…Store>`
//! fields into one owned sub-struct; this slice relocates the types + math. Byte-identical (the pure
//! formulas + their unit tests move verbatim).

use std::collections::HashMap;
use std::sync::Arc;

use sqlx::PgPool;

use crate::combat;

/// A map's read-only reputation reward tables, shared across every map. Grouped so the reputation
/// subsystem is one owned field on [`MapState`](super::MapState) rather than three flat `Arc`s. The
/// stores are static DB data behind `Arc`s (the existing sharing, unchanged); this only regroups the
/// fields. upstream: the three `ObjectMgr` reputation reward maps.
pub(crate) struct ReputationStores {
    /// `creature_onkill_reputation`.
    pub(crate) onkill: Arc<OnKillReputationStore>,
    /// `reputation_spillover_template`.
    pub(crate) spillover: Arc<ReputationSpilloverStore>,
    /// `reputation_reward_rate`.
    pub(crate) reward_rate: Arc<ReputationRewardRateStore>,
}

impl ReputationStores {
    pub(crate) fn new(
        onkill: Arc<OnKillReputationStore>,
        spillover: Arc<ReputationSpilloverStore>,
        reward_rate: Arc<ReputationRewardRateStore>,
    ) -> Self {
        Self {
            onkill,
            spillover,
            reward_rate,
        }
    }
}

/// On-kill reputation gain at default config (no reputation-gain auras, `Rate.Reputation.Gain` = 1.0,
/// per-faction `creature_rate` = 1.0). upstream: `Player::CalculateReputationGain`
/// (`REPUTATION_SOURCE_KILL`) — the low-level taper applies only when the kill is trivial.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "reputation values are small and the percent is in [0.2, 1.0]"
)]
pub(crate) fn kill_reputation_gain(
    rep: i32,
    mob_level: u8,
    player_level: u8,
    gain_rate: f32,
    low_level_rate: f32,
    rep_mod: f32,
    source_rate: f32,
) -> i32 {
    if rep == 0 {
        return 0;
    }
    // A per-faction creature_rate of 0.0 totally disables on-kill reputation toward this faction.
    // upstream: `if (repRate <= 0.0f) return 0;` in `Player::CalculateReputationGain`.
    if source_rate <= 0.0 {
        return 0;
    }
    let mut percent = 1.0_f32;
    if mob_level > 0 && combat::is_trivial_level(player_level, mob_level) {
        let green = combat::green_range(player_level);
        // The trivial gate guarantees player_level − green − mob_level > 0.
        let drop = f32::from(player_level) - f32::from(green) - f32::from(mob_level);
        // upstream: `Rate.Reputation.LowLevel.Kill` is the floor of the trivial-kill taper.
        percent = (1.0 - 0.2 * drop).max(low_level_rate);
    }
    if percent <= 0.0 {
        return 0;
    }
    // The per-faction `creature_rate` scales the gain on top of the global `Rate.Reputation.Gain`
    // and the reputation-gain aura bonus. upstream: `percent *= repRate`.
    percent *= source_rate;
    (rep as f32 * percent * gain_rate * reputation_aura_factor(rep, rep_mod)) as i32
}

/// The reputation-gain aura multiplier: a `rep_mod` of "percentage points" boosts a positive gain
/// and softens a negative loss. upstream: `Player::CalculateReputationGain` —
/// `percent += rep > 0 ? repMod : -repMod`, applied to a base of 100.
fn reputation_aura_factor(rep: i32, rep_mod: f32) -> f32 {
    1.0 + (if rep > 0 { rep_mod } else { -rep_mod }) / 100.0
}

/// One creature entry's on-kill reputation reward. upstream: `ReputationOnKillEntry`.
#[derive(Clone, Copy)]
pub(crate) struct OnKillReputation {
    pub(crate) faction1: u32,
    pub(crate) value1: i32,
    /// No gain to faction1 once the player's rank already exceeds this cap (0–7 rank scale).
    pub(crate) max_rank1: u8,
    /// Also award half the gain to faction1's parent ("team") faction.
    pub(crate) team_award1: bool,
    pub(crate) faction2: u32,
    pub(crate) value2: i32,
    pub(crate) max_rank2: u8,
    pub(crate) team_award2: bool,
    /// Alliance players earn faction1, Horde players faction2 (vs both earning both).
    pub(crate) team_dependent: bool,
}

/// `creature_onkill_reputation`: the reputation a player earns for killing each creature entry.
/// upstream: `ObjectMgr::mRepOnKill` (`GetReputationOnKillEntry`).
#[derive(Default)]
pub(crate) struct OnKillReputationStore(HashMap<u32, OnKillReputation>);

impl OnKillReputationStore {
    pub(crate) async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT creature_id, rewonkillrepfaction1, rewonkillrepfaction2, maxstanding1, \
             maxstanding2, isteamaward1, isteamaward2, rewonkillrepvalue1, rewonkillrepvalue2, \
             teamdependent FROM vanilla.creature_onkill_reputation"
        )
        .fetch_all(pool)
        .await?;
        let mut map = HashMap::with_capacity(rows.len());
        for row in rows {
            map.insert(
                u32::try_from(row.creature_id).unwrap_or(0),
                OnKillReputation {
                    faction1: u32::try_from(row.rewonkillrepfaction1).unwrap_or(0),
                    value1: row.rewonkillrepvalue1,
                    max_rank1: u8::try_from(row.maxstanding1).unwrap_or(0),
                    team_award1: row.isteamaward1 != 0,
                    faction2: u32::try_from(row.rewonkillrepfaction2).unwrap_or(0),
                    value2: row.rewonkillrepvalue2,
                    max_rank2: u8::try_from(row.maxstanding2).unwrap_or(0),
                    team_award2: row.isteamaward2 != 0,
                    team_dependent: row.teamdependent != 0,
                },
            );
        }
        Ok(Self(map))
    }

    pub(crate) fn get(&self, entry: u32) -> Option<OnKillReputation> {
        self.0.get(&entry).copied()
    }

    /// A store holding exactly `entries` — the seam for an on-kill reward test, which the default
    /// empty store answers with "this creature grants nothing".
    #[cfg(test)]
    pub(crate) fn with_entries(entries: impl IntoIterator<Item = (u32, OnKillReputation)>) -> Self {
        Self(entries.into_iter().collect())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// One related faction a reputation change spills onto: it earns `delta * rate` whenever the
/// player's rank in it is at or below `max_rank`. A `faction` of `0` is an empty slot.
/// upstream: one entry of `RepSpilloverTemplate`.
#[derive(Clone, Copy)]
pub(crate) struct SpilloverTarget {
    pub(crate) faction: u32,
    pub(crate) rate: f32,
    pub(crate) max_rank: u8,
}

/// `reputation_spillover_template`: how a reputation gain spreads to a faction's relatives (e.g.
/// the four Steamwheedle cartels). Up to four targets per source faction.
/// upstream: `ObjectMgr::m_RepSpilloverTemplateMap` (`GetRepSpilloverTemplate`).
#[derive(Default)]
pub(crate) struct ReputationSpilloverStore(HashMap<u32, [SpilloverTarget; 4]>);

impl ReputationSpilloverStore {
    pub(crate) async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let rows = sqlx::query!(
            "SELECT faction, faction1, rate_1, rank_1, faction2, rate_2, rank_2, \
             faction3, rate_3, rank_3, faction4, rate_4, rank_4 \
             FROM vanilla.reputation_spillover_template"
        )
        .fetch_all(pool)
        .await?;
        let mut map = HashMap::with_capacity(rows.len());
        for row in rows {
            let target = |faction: i32, rate: f32, rank: i16| SpilloverTarget {
                faction: u32::try_from(faction).unwrap_or(0),
                rate,
                max_rank: u8::try_from(rank).unwrap_or(0),
            };
            map.insert(
                u32::try_from(row.faction).unwrap_or(0),
                [
                    target(row.faction1, row.rate_1, row.rank_1),
                    target(row.faction2, row.rate_2, row.rank_2),
                    target(row.faction3, row.rate_3, row.rank_3),
                    target(row.faction4, row.rate_4, row.rank_4),
                ],
            );
        }
        Ok(Self(map))
    }

    pub(crate) fn get(&self, faction: u32) -> Option<&[SpilloverTarget; 4]> {
        self.0.get(&faction)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// A faction's per-source reputation-gain multipliers. Each rate scales the gain *on top of* the
/// global `Rate.Reputation.Gain` for its source; a stored rate of `0.0` totally disables gain of
/// that source toward this faction. upstream: `RepRewardRate`.
#[derive(Clone, Copy)]
#[expect(
    clippy::struct_field_names,
    reason = "the `_rate` suffix mirrors the upstream RepRewardRate fields and the DB columns"
)]
pub(crate) struct RepRewardRate {
    pub(crate) quest_rate: f32,
    pub(crate) creature_rate: f32,
    pub(crate) spell_rate: f32,
}

impl Default for RepRewardRate {
    /// A faction with no `reputation_reward_rate` row gains at the unmodified global rate.
    fn default() -> Self {
        Self {
            quest_rate: 1.0,
            creature_rate: 1.0,
            spell_rate: 1.0,
        }
    }
}

/// `reputation_reward_rate`: per-faction multipliers that scale reputation gain by its source
/// (quest turn-in, creature kill, or `SPELL_EFFECT_REPUTATION`), applied in addition to the global
/// `Rate.Reputation.Gain`. A faction absent from the table gains at the default `1.0` for every
/// source. upstream: `ObjectMgr::m_RepRewardRateMap` (`LoadReputationRewardRate` / `GetRepRewardRate`).
#[derive(Default)]
pub(crate) struct ReputationRewardRateStore(HashMap<u32, RepRewardRate>);

impl ReputationRewardRateStore {
    pub(crate) async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        // upstream: classic/src/game/Globals/ObjectMgr.cpp [LoadReputationRewardRate]
        let rows = sqlx::query!(
            "SELECT faction, quest_rate, creature_rate, spell_rate \
             FROM vanilla.reputation_reward_rate"
        )
        .fetch_all(pool)
        .await?;
        let mut map = HashMap::with_capacity(rows.len());
        for row in rows {
            // upstream skips a row whose any rate is negative; treat such a row as absent so the
            // faction falls back to the default 1.0 rather than a nonsensical multiplier.
            if row.quest_rate < 0.0 || row.creature_rate < 0.0 || row.spell_rate < 0.0 {
                tracing::warn!(
                    faction = row.faction,
                    "reputation_reward_rate has a negative rate; ignoring the row"
                );
                continue;
            }
            map.insert(
                u32::try_from(row.faction).unwrap_or(0),
                RepRewardRate {
                    quest_rate: row.quest_rate,
                    creature_rate: row.creature_rate,
                    spell_rate: row.spell_rate,
                },
            );
        }
        Ok(Self(map))
    }

    /// This faction's rates, or the all-`1.0` default when it has no row. upstream: a `nullptr`
    /// `GetRepRewardRate` leaves `CalculateReputationGain`'s `percent` unscaled.
    pub(crate) fn get(&self, faction: u32) -> RepRewardRate {
        self.0.get(&faction).copied().unwrap_or_default()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// Quest reputation reward after the level-difference decline: above `questLevel + 5` it loses 20%
/// per level down to a 0.2 floor; a quest level of 0 (scaled quests) does not decline. The
/// per-faction `reputation_reward_rate` quest multiplier scales the result; the friendly-faction
/// spillover mask is handled at the call site. upstream: `Player::CalculateReputationGain`
/// (`REPUTATION_SOURCE_QUEST`).
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "reputation values are small and the percent is in [0.2, 1.0]"
)]
pub(crate) fn quest_reputation_gain(
    rep: i32,
    quest_level: u8,
    player_level: u8,
    gain_rate: f32,
    low_level_rate: f32,
    rep_mod: f32,
    source_rate: f32,
) -> i32 {
    if rep == 0 {
        return 0;
    }
    // A per-faction quest_rate of 0.0 totally disables quest reputation toward this faction.
    // upstream: `if (repRate <= 0.0f) return 0;` in `Player::CalculateReputationGain`.
    if source_rate <= 0.0 {
        return 0;
    }
    let mut percent = 1.0_f32;
    if quest_level != 0 {
        let threshold = u32::from(quest_level) + 5;
        if u32::from(player_level) > threshold {
            // upstream: `Rate.Reputation.LowLevel.Quest` floors the over-level taper.
            percent =
                (1.0 - 0.2 * (f32::from(player_level) - threshold as f32)).max(low_level_rate);
        }
    }
    // The per-faction `quest_rate` scales the gain on top of the global `Rate.Reputation.Gain` and
    // the reputation-gain aura bonus. upstream: `percent *= repRate`.
    percent *= source_rate;
    (rep as f32 * percent * gain_rate * reputation_aura_factor(rep, rep_mod)) as i32
}

/// `SPELL_EFFECT_REPUTATION` standing after the per-faction `spell_rate`. A spell grant has no level
/// taper (`creatureOrQuestLevel` is 0) and no faction-specific kill bonus, but — like every source —
/// it DOES carry the `SPELL_AURA_MOD_REPUTATION_GAIN` aura bonus (Human Diplomacy +10%, holiday
/// buffs) and the global `Rate.Reputation.Gain`. A `spell_rate` of `0.0` disables the gain entirely.
/// upstream: `Player::CalculateReputationGain` (`REPUTATION_SOURCE_SPELL`): `repMod` is applied for
/// all sources, and the final `RATE_REPUTATION_GAIN * rep * percent / 100`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "reputation standing deltas are small and the rate is a near-unit multiplier"
)]
pub(crate) fn spell_reputation_gain(
    rep: i32,
    gain_rate: f32,
    source_rate: f32,
    rep_mod: f32,
) -> i32 {
    if source_rate <= 0.0 {
        return 0;
    }
    (rep as f32 * source_rate * gain_rate * reputation_aura_factor(rep, rep_mod)) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quest_reputation_declines_for_overlevel_turnins() {
        // At or below questLevel+5 (threshold 35) the full value is granted.
        assert_eq!(quest_reputation_gain(250, 30, 35, 1.0, 0.2, 0.0, 1.0), 250);
        // Far above: 1 − 0.2·(60−35) floors at 0.2 → 50.
        assert_eq!(quest_reputation_gain(250, 30, 60, 1.0, 0.2, 0.0, 1.0), 50);
        // A scaled quest (level 0) never declines.
        assert_eq!(quest_reputation_gain(250, 0, 60, 1.0, 0.2, 0.0, 1.0), 250);
        // A +10% reputation-gain aura (Diplomacy) lifts the full grant to 275.
        assert_eq!(quest_reputation_gain(250, 30, 35, 1.0, 0.2, 10.0, 1.0), 275);
    }

    #[test]
    fn kill_reputation_only_tapers_for_trivial_kills() {
        // A same- or higher-level kill pays full value (the taper gate is the trivial check).
        assert_eq!(kill_reputation_gain(10, 60, 60, 1.0, 0.2, 0.0, 1.0), 10);
        // A trivial kill tapers: at level 60 vs a level-5 mob, green range 12 →
        // 1 − 0.2·(60 − 12 − 5) = 1 − 8.6, floored at 0.2 → 10·0.2 = 2.
        assert_eq!(kill_reputation_gain(10, 5, 60, 1.0, 0.2, 0.0, 1.0), 2);
        // A non-trivial low kill (60 vs 50, diff 10 ≤ cutoff 12) pays full.
        assert_eq!(kill_reputation_gain(10, 50, 60, 1.0, 0.2, 0.0, 1.0), 10);
        // Zero base value yields zero.
        assert_eq!(kill_reputation_gain(0, 5, 60, 1.0, 0.2, 0.0, 1.0), 0);
        // A +50% faction-rep aura on a full-value kill of 10 → 15.
        assert_eq!(kill_reputation_gain(10, 60, 60, 1.0, 0.2, 50.0, 1.0), 15);
    }

    #[test]
    fn reputation_reward_rate_defaults_to_one_for_an_absent_faction() {
        // Arrange — an empty store (no rows loaded).
        let store = ReputationRewardRateStore::default();

        // Act
        let rate = store.get(1234);

        // Assert — every source scales by 1.0 when the faction has no row.
        assert!((rate.quest_rate - 1.0).abs() < f32::EPSILON);
        assert!((rate.creature_rate - 1.0).abs() < f32::EPSILON);
        assert!((rate.spell_rate - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn reputation_reward_rate_returns_the_stored_row() {
        // Arrange
        let mut map = HashMap::new();
        map.insert(
            529,
            RepRewardRate {
                quest_rate: 2.0,
                creature_rate: 0.5,
                spell_rate: 0.0,
            },
        );
        let store = ReputationRewardRateStore(map);

        // Act
        let rate = store.get(529);

        // Assert
        assert!((rate.quest_rate - 2.0).abs() < f32::EPSILON);
        assert!((rate.creature_rate - 0.5).abs() < f32::EPSILON);
        assert!(rate.spell_rate.abs() < f32::EPSILON);
    }

    #[test]
    fn per_faction_rate_scales_the_gain_on_top_of_the_global_rate() {
        // A creature_rate of 0.5 halves a full-value kill (10 → 5), on top of gain_rate 1.0.
        assert_eq!(kill_reputation_gain(10, 60, 60, 1.0, 0.2, 0.0, 0.5), 5);
        // A quest_rate of 2.0 doubles a full-value turn-in (250 → 500).
        assert_eq!(quest_reputation_gain(250, 30, 35, 1.0, 0.2, 0.0, 2.0), 500);
        // A spell_rate of 0.5 halves the granted standing (gain_rate 1.0, no rep aura).
        assert_eq!(spell_reputation_gain(100, 1.0, 0.5, 0.0), 50);
        // A +10% MOD_REPUTATION_GAIN aura (Human Diplomacy) lifts a full-rate spell grant 100 → 110,
        // exactly as it does for kills/quests. upstream: CalculateReputationGain `repMod`.
        assert_eq!(spell_reputation_gain(100, 1.0, 1.0, 10.0), 110);
    }

    #[test]
    fn a_zero_per_faction_rate_disables_the_gain() {
        // upstream: `if (repRate <= 0.0f) return 0;` — a custom 0.0 rate blocks the source entirely.
        assert_eq!(kill_reputation_gain(10, 60, 60, 1.0, 0.2, 0.0, 0.0), 0);
        assert_eq!(quest_reputation_gain(250, 30, 35, 1.0, 0.2, 0.0, 0.0), 0);
        assert_eq!(spell_reputation_gain(100, 1.0, 0.0, 0.0), 0);
    }
}
