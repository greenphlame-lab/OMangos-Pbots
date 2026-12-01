//! Mulgore scripts: the Plains Vision (the spirit guide for the Tauren "The Voice of the Wind"
//! chain) that leads the player along its set path while meleeing anything that aggroes it.
//!
//! upstream: `vmangos-core/src/scripts/kalimdor/mulgore/mulgore.cpp` `AddSC_mulgore`
//! (cmangos inert/missing).

use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

// ───────────────────────────── npc_plains_vision ─────────────────────────────
//
// "The Voice of the Wind": the Plains Vision (2983) is a guide spirit that, the moment it ticks,
// sets off walking its own path and fights back if attacked along the way.

/// upstream: `plainVisionAI` — the guide spirit walks its set path on its first update and otherwise
/// just defends itself.
///
/// vmangos drives the walk with `npc_escortAI::Start` over a `script_waypoint` path; classic-db ships
/// the route as creature 2983's 31-point `creature_movement_template` (path 0) instead, so the guide
/// walks that template path via [`ScriptCtx::walk_movement_template`] — the same waypoint sequence,
/// sourced from the table the classic DB actually carries.
#[derive(Default)]
pub struct PlainsVisionAi {
    /// Whether the walk has been kicked off. upstream: `isEngaged`.
    engaged: bool,
}

impl CreatureScript for PlainsVisionAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // A fresh spawn re-walks its path on the next tick. upstream: the constructor's
        // `isEngaged = false`.
        self.engaged = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        if !self.engaged {
            // upstream: the first `UpdateEscortAI` tick — `isEngaged = true; Start(...)`.
            self.engaged = true;
            ctx.walk_movement_template();
        }
        // Anything past here is the engine's own threat/melee handling: the guide fights back if it
        // has a victim and is otherwise inert. upstream: the `SelectHostileTarget` / `GetVictim`
        // guard followed by `DoMeleeAttackIfReady` (auto-melee is implicit in the engine).
    }
}

#[cfg(test)]
mod tests {
    use super::PlainsVisionAi;

    #[test]
    fn defaults_to_not_yet_engaged() {
        // Arrange / Act
        let ai = PlainsVisionAi::default();
        // Assert: a fresh guide has not started its walk, so the first tick will kick it off.
        assert!(!ai.engaged);
    }
}
