//! `mobs_spitelashes`: the Spitelash naga ability rotations and the Fragmented Magic
//! quest's polymorph backfire (a sheep that despawns into a Polymorph Clone).
//!
//! Also ports **Maws** ([`MawsAi`]) — the elemental leviathan summoned from the depths by the
//! Arcanite Buoy ([`ArcaniteBuoy`], the `event_arcanite_buoy` `SEND_EVENT`): Thrash, an enraging
//! Frenzy, Rampage, and Dark Water below 20%, despawning after its long timeout.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/azshara.cpp`
//! [`mobs_spitelashesAI`], [`boss_mawsAI`], [`event_arcanite_buoy`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::quests;
use world_core::scripts::{CreatureScript, EventScript, GameObjectScript, POINT_MOTION_TYPE};
use world_core::world::{EventCtx, GoSpawnCtx, ScriptCtx, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// Summons npc 16479 (Polymorph Clone). upstream: `SPELL_POLYMORPH_BACKFIRE`.
const SPELL_POLYMORPH_BACKFIRE: u32 = 28_406;
/// upstream: `QUEST_FRAGMENTED_MAGIC`.
const QUEST_FRAGMENTED_MAGIC: u32 = 9_364;
/// The mage Polymorph ranks that trigger the backfire. upstream: `SpellHit`'s id list.
const POLYMORPH_RANKS: [u32; 4] = [118, 12_824, 12_825, 12_826];

/// Who an ability fires at. upstream: azshara.cpp `TARGET_TYPE_*`.
enum TargetKind {
    /// A random unit on the threat list.
    Random,
    /// The current melee victim.
    Victim,
    /// The caster itself.
    SelfCast,
    /// The most-hurt friend within 10 yards. upstream: `DoSelectLowestHpFriendly(10.0f)`.
    Friendly,
}

/// One row of the shared ability table: which entry casts what, at whom, on what clock.
/// upstream: `SpitelashAbilityStruct`.
struct Ability {
    entry: u32,
    spell: u32,
    target: TargetKind,
    initial_ms: u32,
    cooldown_ms: u32,
}

/// upstream: azshara.cpp `m_aSpitelashAbility` (warrior 6190 Disarm, screamer 6193
/// Screech, serpent guard 6194 Frost Shock, siren 6195 Renew/Shoot/Frost Shot/Frost
/// Nova, myrmidon 6196 Strike).
const ABILITIES: [Ability; 8] = [
    Ability {
        entry: 6_190,
        spell: 6_713,
        target: TargetKind::Victim,
        initial_ms: 4_000,
        cooldown_ms: 10_000,
    },
    Ability {
        entry: 6_193,
        spell: 3_589,
        target: TargetKind::SelfCast,
        initial_ms: 7_000,
        cooldown_ms: 15_000,
    },
    Ability {
        entry: 6_194,
        spell: 12_548,
        target: TargetKind::Victim,
        initial_ms: 7_000,
        cooldown_ms: 13_000,
    },
    Ability {
        entry: 6_195,
        spell: 11_640,
        target: TargetKind::Friendly,
        initial_ms: 4_000,
        cooldown_ms: 7_000,
    },
    Ability {
        entry: 6_195,
        spell: 6_660,
        target: TargetKind::Random,
        initial_ms: 3_000,
        cooldown_ms: 9_000,
    },
    Ability {
        entry: 6_195,
        spell: 12_551,
        target: TargetKind::Random,
        initial_ms: 7_000,
        cooldown_ms: 10_000,
    },
    Ability {
        entry: 6_195,
        spell: 11_831,
        target: TargetKind::SelfCast,
        initial_ms: 10_000,
        cooldown_ms: 15_000,
    },
    Ability {
        entry: 6_196,
        spell: 11_976,
        target: TargetKind::Victim,
        initial_ms: 3_000,
        cooldown_ms: 7_000,
    },
];

/// upstream: `mobs_spitelashesAI`.
#[derive(Default)]
pub struct SpitelashAi {
    /// `(ABILITIES index, remaining ms)` for this entry's rows. `None` until the first
    /// hook supplies the entry (the C++ seeds these in the constructor).
    timers: Option<Vec<(usize, u32)>>,
    /// Counts down to the polymorph backfire once a quest mage polymorphs the naga.
    morph_ms: u32,
}

/// The entry's ability rows at their initial timers.
/// upstream: the `mobs_spitelashesAI` constructor's seeding pass.
fn seed_timers(entry: u32) -> Vec<(usize, u32)> {
    ABILITIES
        .iter()
        .enumerate()
        .filter(|(_, ability)| ability.entry == entry)
        .map(|(index, ability)| (index, ability.initial_ms))
        .collect()
}

impl CreatureScript for SpitelashAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — back to the initial timers, backfire disarmed.
        self.morph_ms = 0;
        self.timers = Some(seed_timers(ctx.entry()));
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — one backfire per life; only a Polymorph from a player on
        // Fragmented Magic arms it (quest status is NONE for non-player casters).
        if self.morph_ms == 0
            && POLYMORPH_RANKS.contains(&spell)
            && ctx.quest_status(caster, QUEST_FRAGMENTED_MAGIC) == quests::status::INCOMPLETE
        {
            self.morph_ms = 5_000;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — everything below runs only with a live victim.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.morph_ms != 0 {
            if self.morph_ms <= diff {
                // The sheep pops into the quest's Polymorph Clone and despawns.
                self.morph_ms = 0;
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_POLYMORPH_BACKFIRE, CAST_TRIGGERED)`.
                ctx.cast_triggered_at_self(SPELL_POLYMORPH_BACKFIRE);
                ctx.despawn();
                return;
            }
            self.morph_ms -= diff;
        }
        let timers = self.timers.get_or_insert_with(|| seed_timers(ctx.entry()));
        for (index, remaining) in timers.iter_mut() {
            if *remaining < diff {
                // A due ability holds at zero until its cast actually starts (no target,
                // or another cast in flight, retries next tick). upstream: the timer is
                // only re-armed on CAST_OK.
                let Some(ability) = ABILITIES.get(*index) else {
                    continue;
                };
                let target = match ability.target {
                    TargetKind::Random => ctx.random_attacker(),
                    TargetKind::Victim => Some(victim),
                    TargetKind::SelfCast => Some(ctx.me()),
                    TargetKind::Friendly => ctx.lowest_hp_friendly(10.0),
                };
                if let Some(target) = target
                    && ctx.cast(target, ability.spell)
                {
                    *remaining = ability.cooldown_ms;
                    break; // upstream: one special ability per update
                }
            } else {
                *remaining -= diff;
            }
        }
    }
}

// ── boss_maws + the Arcanite Buoy summon ─────────────────────────────────────────────────────────
// upstream: azshara.cpp `boss_mawsAI` + `ProcessEventId_arcanite_buoy`. Using the Arcanite Buoy out in
// the bay sends event 9542, which summons Maws from the deep (he has no static spawn); he fights with
// Thrash, an enraging Frenzy, Rampage, and — once below 20% — Dark Water, despawning after ~150 min.

/// Maws — the summoned leviathan. upstream: `NPC_MAWS`.
const NPC_MAWS: u32 = 15_571;
/// The theatric lightning visual struck while Maws is present, cleared on his death. upstream:
/// `GO_THEATRIC_LIGHTNING`.
const GO_THEATRIC_LIGHTNING: u32 = 183_356;
/// Where the Arcanite Buoy summons Maws (orientation from upstream's `SummonCreature`). upstream:
/// `aMawsSpawn`.
const MAWS_SPAWN: (f32, f32, f32, f32) = (3561.73, -6647.2, -7.5, 1.6);

const SPELL_THRASH: u32 = 8_876;
const SPELL_FRENZY: u32 = 19_812;
const SPELL_DARK_WATER: u32 = 25_743;
const SPELL_RAMPAGE: u32 = 25_744;
/// The generic frenzy emote. upstream: `EMOTE_GENERIC_FRENZY_KILL`.
const EMOTE_GENERIC_FRENZY: i32 = -1_000_001;
/// Maws's return-to-the-deep emote, on death or timeout. upstream: `EMOTE_MAWS_KILL`.
const EMOTE_MAWS_KILL: i32 = -1_010_000;
/// Below this health fraction (`health_pct` is 0.0–1.0) he enrages — faster Frenzy/Rampage and adds
/// Dark Water. upstream: `GetHealthPercent() < 20`.
const MAWS_ENRAGE_PCT: f32 = 0.20;

/// Whether Maws is in his enraged state: Frenzy every 15 s instead of 25 s, Rampage every 12 s
/// instead of 20-120 s, and Dark Water on top. upstream:
/// classic/src/game/AI/ScriptDevAI/scripts/kalimdor/azshara.cpp `boss_mawsAI::UpdateAI`'s
/// `m_creature->GetHealthPercent() < 20.0f`.
fn maws_enraged(health_pct: f32) -> bool {
    health_pct < MAWS_ENRAGE_PCT
}

/// upstream: `boss_mawsAI`.
#[expect(clippy::struct_field_names)]
pub struct MawsAi {
    frenzy_ms: u32,
    dark_water_ms: u32,
    rampage_ms: u32,
    /// He returns to the deep on his own after this long. upstream: `uiDespawnTimer` (150 min).
    despawn_ms: u32,
}

impl Default for MawsAi {
    fn default() -> Self {
        MawsAi {
            frenzy_ms: 25_000,
            dark_water_ms: 15_000,
            rampage_ms: urand(20_000, 120_000),
            despawn_ms: 150 * 60 * 1_000,
        }
    }
}

impl MawsAi {
    /// Clears the theatric lightning visual and bellows the return emote — on death or timeout.
    /// upstream: the shared body of `JustDied` / the despawn arm of `UpdateAI`.
    fn return_to_the_deep(ctx: &mut ScriptCtx<'_>) {
        ctx.despawn_nearest_gameobject(GO_THEATRIC_LIGHTNING, 200.0);
        ctx.script_text(EMOTE_MAWS_KILL, None);
    }
}

impl CreatureScript for MawsAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MawsAi::default();
        // upstream: `DoCastSpellIfCan(nullptr, SPELL_THRASH, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            None,
            SPELL_THRASH,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        Self::return_to_the_deep(ctx);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The self-despawn runs even out of combat. upstream: the despawn arm precedes the
        // SelectHostileTarget gate in UpdateAI.
        if self.despawn_ms <= diff {
            Self::return_to_the_deep(ctx);
            ctx.despawn();
            return;
        }
        self.despawn_ms -= diff;

        let Some(victim) = ctx.victim() else {
            return;
        };
        let me = ctx.me();
        let enraged = maws_enraged(ctx.health_pct());

        if self.frenzy_ms <= diff {
            if ctx.cast(me, SPELL_FRENZY) {
                ctx.script_text(EMOTE_GENERIC_FRENZY, None);
                self.frenzy_ms = if enraged { 15_000 } else { 25_000 };
            }
        } else {
            self.frenzy_ms -= diff;
        }

        if self.rampage_ms <= diff {
            if ctx.cast(victim, SPELL_RAMPAGE) {
                self.rampage_ms = if enraged {
                    12_000
                } else {
                    urand(20_000, 120_000)
                };
            }
        } else {
            self.rampage_ms -= diff;
        }

        if enraged {
            if self.dark_water_ms <= diff {
                if ctx.cast(me, SPELL_DARK_WATER) {
                    self.dark_water_ms = 15_000;
                }
            } else {
                self.dark_water_ms -= diff;
            }
        }
    }
}

/// How near the buoy's user the Theatric Lightning is looked for, and how long it storms once
/// raised. upstream: `GetClosestGameObjectWithEntry(pSource, GO_THEATRIC_LIGHTNING, 20.0f)` +
/// `SetRespawnTime(9000)`.
const THEATRIC_LIGHTNING_RANGE: f32 = 20.0;
const THEATRIC_LIGHTNING_UPTIME_SECS: u32 = 9_000;

/// `event_arcanite_buoy` (event 9542): using the Arcanite Buoy summons Maws from the deep — once,
/// while none is already near — running his waypoint path, and raises the Theatric Lightning over
/// the water for the fight. upstream: `ProcessEventId_arcanite_buoy` (`SummonCreature` +
/// `maws->SetWalk(false)` + `MoveWaypoint()`, then the lightning's `SetRespawnTime` + `Refresh`).
pub struct ArcaniteBuoy;

impl EventScript for ArcaniteBuoy {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        if ctx.nearest_creature(NPC_MAWS, 200.0).is_some() {
            return;
        }
        ctx.summon_on_path(NPC_MAWS, MAWS_SPAWN, TempSpawn::manual(), 0, true);
        // Respawn the visual lightning, unless it already stands. upstream: `if (!lightning->
        // IsSpawned()) { lightning->SetRespawnTime(9000); lightning->Refresh(); }`.
        let user = ctx.source();
        ctx.respawn_nearest_gameobject(
            user,
            GO_THEATRIC_LIGHTNING,
            THEATRIC_LIGHTNING_RANGE,
            THEATRIC_LIGHTNING_UPTIME_SECS,
        );
    }
}

// upstream: azshara.cpp `npc_felhound_trackerAI` — the Azsharite crystal-finder pet (creature 8668,
// summoned from the Fel Orb, item 10831 → spell 12851). On its owner's `/roar` it sniffs out the
// nearest still-uncollected Azsharite crystal and runs to it, leading the player there.

/// The quest the felhound's owner must be on for it to react. upstream: `QUEST_AZSHARITE`.
const QUEST_AZSHARITE: u32 = 3_602;
/// The Azsharite crystal gameobject entries, searched in this order. upstream: `aGOList`
/// (`GO_AZSHARITE_1..4`).
const GO_AZSHARITE: [u32; 4] = [152_620, 152_621, 152_622, 152_631];
/// `GO_FLAG_INTERACT_COND` — a crystal carries it until it has been collected; the felhound only
/// leads to crystals still bearing it. upstream: SharedDefines.h.
const GO_FLAG_INTERACT_COND: u32 = 0x0000_0004;
/// How far the felhound will range for a crystal. upstream: the `40.0f` search radius of
/// `DoFindNewCrystal`.
const CRYSTAL_SEARCH_RANGE: f32 = 40.0;
/// How far short of the crystal the felhound stops. upstream: `GetContactPoint(…, 3.0f)`.
const CRYSTAL_CONTACT_DISTANCE: f32 = 3.0;
/// The disappointed growl when no crystal is in range. upstream: `SOUND_GROWL`.
const SOUND_GROWL: u32 = 1_249;
/// The move-point id for the run to a crystal. upstream: the `MovePoint(1, …)` id.
const POINT_CRYSTAL: u32 = 1;
/// How long the felhound lingers at a crystal before resuming its heel. upstream: the `20000`
/// `m_uiWaitTimer` set in `MovementInform`.
const SNIFF_LINGER_MS: u32 = 20_000;

/// Where the felhound is in its sniff cycle. upstream: the `m_bIsMovementActive` / `m_uiWaitTimer`
/// pair, expressed as the three states they actually encode.
enum FelhoundState {
    /// Trailing its owner (the default `ScriptedPetAI` heel).
    Heeling,
    /// Running to a crystal; the heel is suspended until it arrives. upstream: `m_bIsMovementActive`.
    Tracking,
    /// Arrived; lingering for the remaining milliseconds before it resumes the heel. upstream: the
    /// counted-down `m_uiWaitTimer`.
    Sniffing(u32),
}

/// upstream: `npc_felhound_trackerAI`.
pub struct FelhoundTrackerAi {
    state: FelhoundState,
}

impl Default for FelhoundTrackerAi {
    fn default() -> Self {
        Self {
            state: FelhoundState::Heeling,
        }
    }
}

/// Counts a sniff linger down by one tick. `None` means the wait elapsed (resume the heel),
/// `Some(rest)` the milliseconds still to wait. upstream: `UpdateAI`'s `m_uiWaitTimer` arithmetic.
fn advance_sniff(remaining_ms: u32, diff: u32) -> Option<u32> {
    match remaining_ms.saturating_sub(diff) {
        0 => None,
        rest => Some(rest),
    }
}

impl CreatureScript for FelhoundTrackerAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: a `ScriptedPetAI` heels its owner by default; re-arm that and clear the cycle.
        self.state = FelhoundState::Heeling;
        if let Some(owner) = ctx.owner().filter(|o| o.is_player()) {
            ctx.start_follow_quest(owner, 0, 0);
        }
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        // upstream: ReceiveEmote — only a `/roar` from an owner mid-quest sends it crystal-hunting.
        if emote != TEXTEMOTE_ROAR || !ctx.quest_incomplete(player, QUEST_AZSHARITE) {
            return;
        }

        // upstream: DoFindNewCrystal — fix on the first entry with any crystal in range (the
        // C++ breaks on the first populated entry), then run to the nearest of *that* entry still
        // carrying INTERACT_COND; growl if it is already collected or nothing is near.
        let populated = GO_AZSHARITE.iter().copied().find(|&entry| {
            ctx.nearest_gameobject(entry, CRYSTAL_SEARCH_RANGE)
                .is_some()
        });

        match populated.and_then(|entry| {
            ctx.nearest_gameobject_with_flag(entry, CRYSTAL_SEARCH_RANGE, GO_FLAG_INTERACT_COND)
        }) {
            Some((crystal, _, _, _)) => {
                // upstream: `pNearestCrystal->GetContactPoint(m_creature, fX, fY, fZ, 3.0f)` +
                // `SetWalk(false)` + `MovePoint(1, fX, fY, fZ)`.
                ctx.set_follow_paused(true);
                ctx.set_walk(false);
                ctx.move_to_contact_point(crystal, CRYSTAL_CONTACT_DISTANCE, POINT_CRYSTAL);
                self.state = FelhoundState::Tracking;
            }
            None => ctx.play_sound(SOUND_GROWL),
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // upstream: MovementInform — reached the crystal: stop and linger before heeling again.
        if move_type != POINT_MOTION_TYPE || point_id != POINT_CRYSTAL {
            return;
        }
        ctx.move_idle();
        self.state = FelhoundState::Sniffing(SNIFF_LINGER_MS);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — while running or lingering the base heel is held off; once the
        // linger elapses the heel resumes.
        if let FelhoundState::Sniffing(remaining) = self.state {
            if let Some(rest) = advance_sniff(remaining, diff) {
                self.state = FelhoundState::Sniffing(rest);
            } else {
                ctx.set_follow_paused(false);
                self.state = FelhoundState::Heeling;
            }
        }
    }
}

/// `TEXTEMOTE_ROAR` — the `/roar` text emote. upstream: SharedDefines.h.
const TEXTEMOTE_ROAR: u32 = 75;

/// The lowest/highest re-arm of the theatric-lightning flash, in milliseconds (`urand(2, 5)` s).
/// upstream: `go_ai_lightning`'s `m_uilightningTimer = urand(2, 5) * IN_MILLISECONDS`.
const LIGHTNING_MIN_MS: u32 = 2_000;
const LIGHTNING_MAX_MS: u32 = 5_000;
/// The custom animation id (the C++ passes the object's own guid with the default `animId = 0`).
/// upstream: `m_go->SendGameObjectCustomAnim(m_go->GetObjectGuid())`.
const LIGHTNING_ANIM: u32 = 0;

/// upstream: `go_ai_lightning` — the Theatric Lightning gameobject ([`GO_THEATRIC_LIGHTNING`])
/// flashes a custom animation on a random 2–5 s loop for as long as it is spawned (it is summoned
/// while Maws is present and despawned on his death). Stateless; the re-arm clock lives in the
/// per-object timer slot 0.
pub struct GoLightning;

impl GameObjectScript for GoLightning {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // upstream: the constructor seeds `m_uilightningTimer = urand(2, 5) s`.
        ctx.set_timer(0, urand(LIGHTNING_MIN_MS, LIGHTNING_MAX_MS));
    }

    fn update(&self, ctx: &mut GoSpawnCtx<'_>, diff: u32) {
        // upstream: UpdateAI — flash the anim and re-roll the 2–5 s timer each time it elapses.
        let timer = ctx.timer(0);
        if timer <= diff {
            ctx.send_custom_anim(LIGHTNING_ANIM);
            ctx.set_timer(0, urand(LIGHTNING_MIN_MS, LIGHTNING_MAX_MS));
        } else {
            ctx.set_timer(0, timer - diff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SNIFF_LINGER_MS, advance_sniff, maws_enraged, seed_timers};

    /// Maws (15571) is a fixed level-60 elite pool — `creature_template.minlevelhealth` checked by
    /// number in `vanilla`.
    const MAWS_HEALTH: u32 = 1_165_850;

    /// The leviathan only escalates in his last fifth: at full health he is on the slow Frenzy and
    /// Rampage timers and does not cast Dark Water at all.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/azshara.cpp`
    /// `boss_mawsAI::UpdateAI`
    #[test]
    fn maws_enrages_only_in_his_last_fifth() {
        #[expect(
            clippy::cast_precision_loss,
            reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
        )]
        fn pct(health: u32) -> f32 {
            health as f32 / MAWS_HEALTH as f32
        }

        assert!(
            !maws_enraged(pct(MAWS_HEALTH)),
            "a freshly summoned Maws must not open the fight enraged"
        );
        assert!(
            !maws_enraged(pct(MAWS_HEALTH / 2)),
            "half health is not the enrage window"
        );
        // A fifth of 1_165_850 is 233_170: on it he is not yet enraged (strict `<`), below it he is.
        assert!(!maws_enraged(pct(233_170)));
        assert!(maws_enraged(pct(233_169)));
    }

    #[test]
    fn the_siren_seeds_all_four_of_its_abilities() {
        // Arrange: entry 6195 owns four rows of the shared table.
        let entry = 6_195;

        // Act
        let timers = seed_timers(entry);

        // Assert: indices 3..=6 (Renew, Shoot, Frost Shot, Frost Nova) at their
        // initial timers.
        assert_eq!(
            timers,
            vec![(3, 4_000), (4, 3_000), (5, 7_000), (6, 10_000)],
            "siren rows should match m_aSpitelashAbility"
        );
    }

    #[test]
    fn single_ability_entries_seed_one_row() {
        // Arrange: the warrior owns exactly one row (Disarm).
        let entry = 6_190;

        // Act
        let timers = seed_timers(entry);

        // Assert
        assert_eq!(timers, vec![(0, 4_000)], "warrior should seed Disarm only");
    }

    #[test]
    fn felhound_keeps_sniffing_until_the_linger_elapses() {
        // Arrange: a full 20s linger, ticked by a routine 100 ms frame.
        let remaining = SNIFF_LINGER_MS;

        // Act
        let next = advance_sniff(remaining, 100);

        // Assert
        assert_eq!(
            next,
            Some(19_900),
            "a sub-linger tick should only count down"
        );
    }

    #[test]
    fn felhound_resumes_heeling_when_the_linger_runs_out() {
        // Arrange: less time left than this frame covers.
        let remaining = 80;

        // Act
        let next = advance_sniff(remaining, 100);

        // Assert
        assert_eq!(next, None, "an over-running tick should end the linger");
    }
}

#[cfg(test)]
mod buoy_tests {
    use world_core::scripts::EventScript;
    use world_core::world::testkit::ScriptHarness;

    use super::{ArcaniteBuoy, GO_THEATRIC_LIGHTNING};

    /// Summoning Maws raises the dormant Theatric Lightning beside the buoy's user for its storm.
    /// upstream: `azshara.cpp` `ProcessEventId_arcanite_buoy` — `GetClosestGameObjectWithEntry(
    /// pSource, GO_THEATRIC_LIGHTNING, 20.0f)` → `if (!lightning->IsSpawned()) {
    /// SetRespawnTime(9000); Refresh(); }`.
    #[tokio::test]
    async fn the_buoy_raises_the_theatric_lightning() {
        // Arrange — the player at the buoy, the dormant lightning 10 yd off.
        let mut map = ScriptHarness::new();
        map.load_grid_at(0.0, 0.0);
        let player = map.spawn_player();
        let lightning = map.spawn_dormant_gameobject(GO_THEATRIC_LIGHTNING, 9_000, |go| {
            go.position.x = 10.0;
        });

        // Act
        ArcaniteBuoy.process(&mut map.event_ctx(player, player));

        // Assert
        assert!(map.gameobject_spawned(lightning));
    }
}
