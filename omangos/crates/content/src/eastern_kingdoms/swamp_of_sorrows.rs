//! Swamp of Sorrows escorts: Galen Goodward (the caged adventurer's escape).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/swamp_of_sorrows.cpp`
//! [`npc_galen_goodwardAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TEMPFACTION_TOGGLE_IMMUNE_TO_NPC};

/// Galen's Escape. upstream: `QUEST_GALENS_ESCAPE`.
const QUEST_GALENS_ESCAPE: u32 = 1393;
/// His call for help while he waits in the cage. upstream: `SAY_PERIODIC`.
const SAY_PERIODIC: i32 = -1_000_582;
/// How often he calls out. upstream: `m_periodicSay = 6000`.
const PERIODIC_SAY_MS: u32 = 6000;
/// His thanks as the escort starts. upstream: `SAY_QUEST_ACCEPTED`.
const SAY_QUEST_ACCEPTED: i32 = -1_000_583;
/// The escort faction he walks under. upstream: `FACTION_ESCORT_N_NEUTRAL_ACTIVE`.
const FACTION_ESCORT_N_NEUTRAL_ACTIVE: u32 = 250;
/// His cage, swung open as he sets out. upstream: `GO_GALENS_CAGE`.
const GO_GALENS_CAGE: u32 = 37_118;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_ATTACKED_1: i32 = -1_000_584;
const SAY_ATTACKED_2: i32 = -1_000_585;
const SAY_QUEST_COMPLETE: i32 = -1_000_586;
const EMOTE_WHISPER: i32 = -1_000_587;
const EMOTE_DISAPPEAR: i32 = -1_000_588;
/// How near the cage is searched. upstream: `INTERACTION_DISTANCE`.
const CAGE_REACH: f32 = 5.0;

/// upstream: `npc_galen_goodwardAI` — escort the caged Galen out of the Pool of Tears;
/// his cage opens as he leaves, and he vanishes after the reward.
pub struct GalenGoodwardAi {
    /// The cage, opened on the first leg, to reset behind him. upstream: `m_galensCageGuid`.
    cage: Option<ObjectGuid>,
    /// Counts down to his next call for help. upstream: `m_periodicSay`.
    periodic_say_ms: u32,
}

impl Default for GalenGoodwardAi {
    /// upstream: the constructor's `Reset()` arms the call-for-help clock.
    fn default() -> Self {
        Self {
            cage: None,
            periodic_say_ms: PERIODIC_SAY_MS,
        }
    }
}

impl CreatureScript for GalenGoodwardAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — `m_periodicSay = 6000`.
        self.periodic_say_ms = PERIODIC_SAY_MS;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateEscortAI — every 6 s, while no escort is running, he calls out.
        if self.periodic_say_ms < diff {
            if !ctx.is_escorting() {
                ctx.script_text(SAY_PERIODIC, None);
            }
            self.periodic_say_ms = PERIODIC_SAY_MS;
        } else {
            self.periodic_say_ms -= diff;
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — a panicked line while escorting.
        if ctx.is_escorting() {
            let line = if rand::rng().random_range(0..2) == 0 {
                SAY_ATTACKED_1
            } else {
                SAY_ATTACKED_2
            };
            ctx.script_text(line, Some(who));
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept — the escort starts under the escort faction (losing the NPC
        // immunity), he thanks the player; the cage opens on the first leg.
        if quest == QUEST_GALENS_ESCAPE {
            ctx.start_escort(Some(player), quest);
            ctx.set_faction_temporary(
                FACTION_ESCORT_N_NEUTRAL_ACTIVE,
                TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
            );
            ctx.script_text(SAY_QUEST_ACCEPTED, None);
        }
    }

    fn waypoint_start(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointStart(1) — the cage swings open as he steps out (the remembered cage
        // once he has one, else the nearest).
        if point_id != 1 {
            return;
        }
        let cage = self
            .cage
            .or_else(|| ctx.nearest_gameobject_guid(GO_GALENS_CAGE, CAGE_REACH));
        if let Some(cage) = cage {
            ctx.use_door(cage);
            self.cage = Some(cage);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — reward near the end, then disappear.
        match point_id {
            // upstream: `case 1` — the cage swings shut behind him (`ResetDoorOrButton`).
            1 => {
                if let Some(cage) = self.cage {
                    ctx.reset_door(cage);
                }
            }
            // upstream: `case 20: SetRun(true)`.
            20 => ctx.set_escort_run(true),
            21 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_QUEST_COMPLETE, Some(player));
                    ctx.script_text(EMOTE_WHISPER, Some(player));
                    ctx.complete_quest_event(player, QUEST_GALENS_ESCAPE);
                }
            }
            22 => ctx.script_text(EMOTE_DISAPPEAR, None),
            // upstream: `case 23` — `SetEscortPaused(true); m_creature->ForcedDespawn(1000);`
            23 => {
                ctx.set_escort_paused(true);
                ctx.despawn_after(1000);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{GO_GALENS_CAGE, GalenGoodwardAi, QUEST_GALENS_ESCAPE, SAY_PERIODIC};

    /// Galen Goodward. upstream: creature 5391 (`npc_galen_goodward`).
    const NPC_GALEN: u32 = 5391;
    /// `GO_STATE_ACTIVE` (open) / `GO_STATE_READY` (closed).
    const GO_STATE_ACTIVE: u8 = 0;
    const GO_STATE_READY: u8 = 1;
    /// `SMSG_MESSAGECHAT`.
    const SMSG_MESSAGECHAT: u16 = 0x0096;

    /// The cage opens as he steps out of it and shuts again once he reaches the first waypoint.
    /// upstream: `swamp_of_sorrows.cpp` `WaypointStart(1)` — `cage->UseDoorOrButton()`, and
    /// `WaypointReached` case 1 — `cage->ResetDoorOrButton()`.
    #[tokio::test]
    async fn the_cage_closes_behind_galen_at_the_first_waypoint() {
        // Arrange
        let mut map = ScriptHarness::new();
        let cage = map.spawn_gameobject(GO_GALENS_CAGE, |object| object.state = GO_STATE_READY);
        let galen = map.spawn_scripted(NPC_GALEN, Box::<GalenGoodwardAi>::default(), |_| {});
        map.dispatch(galen, |script, ctx| script.waypoint_start(ctx, 1));
        assert_eq!(
            map.gameobject_state(cage),
            Some(GO_STATE_ACTIVE),
            "the cage opened"
        );

        // Act
        map.dispatch(galen, |script, ctx| script.waypoint_reached(ctx, 1));

        // Assert
        assert_eq!(map.gameobject_state(cage), Some(GO_STATE_READY));
    }

    /// While nobody escorts him he calls for help every six seconds; once the escort runs he stops.
    /// upstream: `UpdateEscortAI` — `if (HasEscortState(STATE_ESCORT_NONE))
    /// DoScriptText(SAY_PERIODIC, m_creature)` on the 6000 ms `m_periodicSay` clock.
    #[tokio::test]
    async fn caged_galen_calls_for_help_every_six_seconds_until_escorted() {
        // Arrange
        let mut map = ScriptHarness::new().with_script_texts([(SAY_PERIODIC, "Help!")]);
        let player = map.spawn_player();
        map.add_escort_path(
            NPC_GALEN,
            0,
            &[(1, 0.0, 0.0, 0.0, 0), (2, 50.0, 0.0, 0.0, 0)],
        );
        let galen = map.spawn_scripted(NPC_GALEN, Box::<GalenGoodwardAi>::default(), |_| {});
        let _ = map.sent_opcodes(player);

        // Act / Assert: not yet...
        map.update(galen, 5_999);
        assert!(!map.sent_opcodes(player).contains(&SMSG_MESSAGECHAT));
        // ...then the call.
        map.update(galen, 2);
        assert!(map.sent_opcodes(player).contains(&SMSG_MESSAGECHAT));

        // Once escorted, silence.
        map.dispatch(galen, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_GALENS_ESCAPE);
        });
        let _ = map.sent_opcodes(player);
        map.update(galen, 6_001);
        assert!(!map.sent_opcodes(player).contains(&SMSG_MESSAGECHAT));
    }
}
