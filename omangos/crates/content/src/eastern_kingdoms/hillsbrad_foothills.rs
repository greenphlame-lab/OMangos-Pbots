//! Hillsbrad Foothills: Helcular's Grave — turning in the quest at the grave raises Helcular's
//! Remains to be fought.
//!
//! The Dusty Rug's four-step Captured Farmers execution event is a known gap — see the module note
//! on [`go_dusty_rug`](self) below for the engine verbs it is waiting on.
//!
//! upstream: vmangos `src/scripts/eastern_kingdoms/hillsbrad_foothills/hillsbrad_foothills.cpp`
//! [`go_helcular_s_graveAI`], [`QuestRewarded_go_helcular_s_grave`] (cmangos inert/missing).

use world_core::scripts::GoUseScript;
use world_core::world::{EventCtx, TempSpawn};

/// Helcular's risen Remains. upstream: the `SummonCreature(2433, …)` entry.
const NPC_HELCULARS_REMAINS: u32 = 2433;
/// Where the Remains rise. upstream: the fixed `SummonCreature` coordinates.
const HELCULAR_SPAWN: (f32, f32, f32, f32) = (-741.982, -621.186, 18.3853, 2.050_43);
/// The Remains is a dead-despawn temp summon (no timed despawn). upstream:
/// `TEMPSUMMON_DEAD_DESPAWN, 0`.
const HELCULAR_DESPAWN_MS: u32 = 0;
/// Radius within which an existing Remains counts as "already up". upstream: the `m_Map->GetCreature`
/// guid check (here a proximity guard, since the GO-use hook keeps no cross-call guid).
const HELCULAR_DEDUPE_RANGE: f32 = 30.0;

/// upstream: `go_helcular_s_graveAI` — handing in the grave's quest raises Helcular's Remains once.
///
/// Adaptation: the C++ tracks the spawned guid on the GO's AI to avoid duplicates. A `GoUseScript`
/// keeps no cross-call state, so the dedupe is a proximity check for a live Remains instead — the
/// same one-at-a-time guarantee.
pub struct HelcularsGrave;

impl GoUseScript for HelcularsGrave {
    fn on_use(&self, _ctx: &mut EventCtx<'_>) -> bool {
        // upstream: the grave has no GOHello handler — using it does nothing special; the event is
        // driven entirely by the quest turn-in below.
        false
    }

    fn on_quest_rewarded(&self, ctx: &mut EventCtx<'_>, _quest: u32) {
        let already_up = ctx
            .nearest_creature(NPC_HELCULARS_REMAINS, HELCULAR_DEDUPE_RANGE)
            .is_some_and(|remains| ctx.is_alive(remains));
        if !already_up {
            ctx.summon_at(
                NPC_HELCULARS_REMAINS,
                HELCULAR_SPAWN,
                TempSpawn::timed(HELCULAR_DESPAWN_MS),
                None,
                None,
            );
        }
    }
}
