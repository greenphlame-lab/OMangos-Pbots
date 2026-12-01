//! Razorfen Kraul instance script (map 47): the Ward of Agathelos opens once every Death's Head
//! Ward Keeper guarding it is dead. Each keeper's death `EventAI` fires
//! `SET_INST_DATA(TYPE_AGATHELOS, DONE)`, decrementing the live count here; the last death raises the
//! encounter slot and swings the ward open. Plus **Willix the Importer** ([`WillixAi`]) — the escort
//! for *Willix the Importer* (quest 1144): he narrates the way out and two Raging Agam'ar boar
//! ambushes spring on him along the path, then he rewards the party at the exit.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/razorfen_kraul/`
//! [`instance_razorfen_kraul`], [`npc_willix_the_importer`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_NOT_STARTED, MapEffect, MapScript, POINT_MOTION_TYPE, SpellScript,
};
use world_core::world::{ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// The Agathelos ward encounter slot. upstream: `razorfen_kraul.h` `TYPE_AGATHELOS`.
pub const TYPE_AGATHELOS: u32 = 1;

/// The ward gameobject blocking Agathelos the Raging. upstream: `GO_AGATHELOS_WARD`.
const GO_AGATHELOS_WARD: u32 = 21099;

/// The Death's Head Ward Keeper whose deaths open the ward. upstream: `NPC_WARD_KEEPER`.
const NPC_WARD_KEEPER: u32 = 4625;

/// upstream: `instance_razorfen_kraul` (`InstanceData` for map 47).
#[derive(Default)]
pub struct InstanceRazorfenKraul {
    /// The Agathelos slot state. upstream: `m_auiEncounter[0]`.
    agathelos: u32,
    /// Ward keepers still alive; the ward opens when it reaches zero. upstream:
    /// `m_uiWardKeepersRemaining`.
    ward_keepers_remaining: u32,
    /// Door effects queued for the map to apply. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

impl MapScript for InstanceRazorfenKraul {
    fn set_data(&mut self, kind: u32, value: u32) {
        // upstream: SetData's TYPE_AGATHELOS arm — each ward keeper death decrements the count, and
        // the last one records the slot and swings the ward open.
        if kind == TYPE_AGATHELOS {
            self.ward_keepers_remaining = self.ward_keepers_remaining.saturating_sub(1);
            if self.ward_keepers_remaining == 0 {
                self.agathelos = value;
                self.pending
                    .push(MapEffect::UseDoorOrButton(GO_AGATHELOS_WARD));
            }
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        if kind == TYPE_AGATHELOS {
            self.agathelos
        } else {
            ENCOUNTER_NOT_STARTED
        }
    }

    fn on_creature_create(
        &mut self,
        entry: u32,
        _guid: ObjectGuid,
        _position: world_core::entities::Position,
    ) {
        // upstream: OnCreatureCreate — tally each ward keeper guarding Agathelos.
        if entry == NPC_WARD_KEEPER {
            self.ward_keepers_remaining += 1;
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnObjectCreate — a ward spawning into an already-cleared instance opens at once.
        if entry == GO_AGATHELOS_WARD && self.agathelos == world_core::scripts::ENCOUNTER_DONE {
            self.pending
                .push(MapEffect::UseDoorOrButton(GO_AGATHELOS_WARD));
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

// ── npc_willix_the_importer (the RFK escort) ─────────────────────────────────────────────────────
// upstream: razorfen_kraul.cpp `npc_willix_the_importer`. Accepting *Willix the Importer* (quest
// 1144) starts his `script_waypoint` escort out of the Kraul; he narrates along the way, two pairs
// of Raging Agam'ar boars ambush him mid-path, and he rewards the party at the final waypoint.

/// Quest *Willix the Importer* and the boar that ambushes him. upstream: `QUEST_WILLIX_THE_IMPORTER`
/// / `NPC_RAGING_AGAMAR`. (Willix himself is bound by scriptname `npc_willix_the_importer`.)
const QUEST_WILLIX_THE_IMPORTER: u32 = 1144;
const NPC_RAGING_AGAMAR: u32 = 4514;
/// `UNIT_NPC_FLAG_QUESTGIVER` — given back at the exit, where the escort cleared it.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// Willix's narration + battle cries. upstream: `SAY_WILLIX_*`.
/// His answer to the quest. upstream: `SAY_WILLIX_READY`.
const SAY_WILLIX_READY: i32 = -1_047_000;
/// The escort faction he walks under. upstream: `FACTION_ESCORT_N_NEUTRAL_PASSIVE`.
const FACTION_ESCORT_N_NEUTRAL_PASSIVE: u32 = 113;
const SAY_WILLIX_1: i32 = -1_047_001;
const SAY_WILLIX_2: i32 = -1_047_002;
const SAY_WILLIX_3: i32 = -1_047_003;
const SAY_WILLIX_4: i32 = -1_047_004;
const SAY_WILLIX_5: i32 = -1_047_005;
const SAY_WILLIX_6: i32 = -1_047_006;
const SAY_WILLIX_7: i32 = -1_047_007;
const SAY_WILLIX_END: i32 = -1_047_008;
const SAY_WILLIX_AGGRO_1: i32 = -1_047_009;
const SAY_WILLIX_AGGRO_2: i32 = -1_047_010;
const SAY_WILLIX_AGGRO_3: i32 = -1_047_011;
const SAY_WILLIX_AGGRO_4: i32 = -1_047_012;
/// The boars dropped by the two ambush waypoints; they despawn out of combat after 25 s. upstream:
/// `aBoarSpawn` + the `TEMPSPAWN_TIMED_OOC_DESPAWN` summons.
const RAGING_AGAMAR_DESPAWN_MS: u32 = 25_000;
const BOAR_SPAWNS: [(f32, f32, f32, f32); 4] = [
    (2151.42, 1733.18, 52.10, 0.0),
    (2144.463, 1726.89, 51.93, 0.0),
    (1956.433, 1597.97, 81.75, 0.0),
    (1958.971, 1599.01, 81.44, 0.0),
];

/// The battle cry an aggro roll of `urand(0, 6)` speaks: four of the seven rolls have one.
/// upstream: `npc_willix_the_importerAI::Aggro` (`switch (urand(0, 6))`, cases 0-3).
fn willix_aggro_line(roll: u32) -> Option<i32> {
    match roll {
        0 => Some(SAY_WILLIX_AGGRO_1),
        1 => Some(SAY_WILLIX_AGGRO_2),
        2 => Some(SAY_WILLIX_AGGRO_3),
        3 => Some(SAY_WILLIX_AGGRO_4),
        _ => None,
    }
}

/// Willix the Importer, the RFK escort. upstream: `npc_willix_the_importerAI`.
pub struct WillixAi;

impl WillixAi {
    /// Drops a Raging Agam'ar at `spawn`, set on Willix. upstream: the `SummonCreature` +
    /// `JustSummoned`'s `AttackStart(m_creature)`.
    fn summon_boar(ctx: &mut ScriptCtx<'_>, spawn: (f32, f32, f32, f32)) {
        let me = ctx.me();
        ctx.summon_at(
            NPC_RAGING_AGAMAR,
            spawn,
            TempSpawn::timed_ooc(RAGING_AGAMAR_DESPAWN_MS),
            Some(me),
            None,
        );
    }
}

impl CreatureScript for WillixAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `QuestAccept_npc_willix_the_importer` → `Start(false, pPlayer, pQuest)`.
        // `SAY_WILLIX_READY` and the escort faction until he respawns follow the start.
        if quest == QUEST_WILLIX_THE_IMPORTER {
            ctx.start_escort(Some(player), QUEST_WILLIX_THE_IMPORTER);
            ctx.script_text(SAY_WILLIX_READY, Some(player));
            ctx.set_faction_temporary(
                FACTION_ESCORT_N_NEUTRAL_PASSIVE,
                TEMPFACTION_RESTORE_RESPAWN,
            );
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — one of four battle cries, not always said.
        if let Some(line) = willix_aggro_line(urand(0, 6)) {
            ctx.script_text(line, Some(who));
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: `WaypointReached` — narration plus the two boar ambushes.
        match point_id {
            3 => ctx.script_text(SAY_WILLIX_1, None),
            7 => ctx.script_text(SAY_WILLIX_2, None),
            10 => ctx.script_text(SAY_WILLIX_3, None),
            15 => {
                ctx.script_text(SAY_WILLIX_4, None);
                if let Some(&spawn) = BOAR_SPAWNS.first() {
                    Self::summon_boar(ctx, spawn);
                }
                if let Some(&spawn) = BOAR_SPAWNS.get(1) {
                    Self::summon_boar(ctx, spawn);
                }
            }
            26 => ctx.script_text(SAY_WILLIX_5, None),
            34 => ctx.script_text(SAY_WILLIX_6, None),
            45 => {
                ctx.script_text(SAY_WILLIX_7, None);
                if let Some(&spawn) = BOAR_SPAWNS.get(2) {
                    Self::summon_boar(ctx, spawn);
                }
                if let Some(&spawn) = BOAR_SPAWNS.get(3) {
                    Self::summon_boar(ctx, spawn);
                }
            }
            46 => {
                // He stops at the exit as the quest's turn-in.
                ctx.script_text(SAY_WILLIX_END, None);
                ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_WILLIX_THE_IMPORTER);
                }
                ctx.set_escort_paused(true);
            }
            _ => {}
        }
    }
}

// ── npc_snufflenose_gopher + Snufflenose Command ─────────────────────────────────────────────────
// upstream: razorfen_kraul.cpp `npc_snufflenose_gopher` + the `SnufflenoseCommand` SpellScript. The
// gopher is a guardian pet (summoned by spell 6918) that follows its owner; casting Snufflenose
// Command (8283) on it sends it to dig up the nearest buried Blueleaf Tuber, ungating it for looting.

/// The Blueleaf Tuber the gopher digs up. upstream: `GO_BLUELEAF_TUBBER`.
const GO_BLUELEAF_TUBBER: u32 = 20920;
/// `GO_FLAG_INTERACT_COND` — a buried tuber carries it until the gopher digs it up. upstream:
/// SharedDefines.h.
const GO_FLAG_INTERACT_COND: u32 = 0x0000_0004;
/// How far the gopher will range for a tuber. upstream: the `40.0f` search radius of `DoFindNewTubber`.
const TUBBER_SEARCH_RANGE: f32 = 40.0;
/// The move-point id for the walk to a tuber. upstream: the `MovePoint(1, …)` id.
const POINT_TUBBER: u32 = 1;
/// How long a dug-up tuber stands. upstream: `SetRespawnTime(5 * MINUTE)` in `MovementInform`.
const TUBBER_UPTIME_SECS: u32 = 5 * 60;
/// The dispatch event Snufflenose Command sends the gopher. (Our cross-script relay for the C++
/// `DoFindNewTubber()` call.)
const EVENT_FIND_TUBBER: u32 = 1;

/// upstream: `npc_snufflenose_gopherAI` — the controllable gopher pet.
#[derive(Default)]
pub struct SnufflenoseGopherAi {
    /// The tuber it is walking to, ungated on arrival. upstream: `m_targetTubberGuid`.
    target_tubber: Option<ObjectGuid>,
}

impl CreatureScript for SnufflenoseGopherAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.target_tubber = None;
        // As a guardian pet it trails its owner until commanded. upstream: `ScriptedPetAI`'s follow.
        if let Some(owner) = ctx.owner().filter(|o| o.is_player()) {
            ctx.start_follow_quest(owner, 0, 0);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Snufflenose Command: head for the nearest still-buried tuber, follow suspended. upstream:
        // `DoFindNewTubber` (the nearest unspawned, `INTERACT_COND`-flagged tuber in 40 yd).
        if event != EVENT_FIND_TUBBER {
            return;
        }
        if let Some((guid, x, y, z)) = ctx.nearest_gameobject_with_flag(
            GO_BLUELEAF_TUBBER,
            TUBBER_SEARCH_RANGE,
            GO_FLAG_INTERACT_COND,
        ) {
            self.target_tubber = Some(guid);
            ctx.set_follow_paused(true);
            ctx.move_to_point(x, y, z, POINT_TUBBER);
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // Arrived at the tuber: dig it up — ungate it for looting — and resume following. upstream:
        // `MovementInform` (Refresh + RemoveFlag INTERACT_COND, then movement inactive).
        if move_type != POINT_MOTION_TYPE || point_id != POINT_TUBBER {
            return;
        }
        if let Some(tubber) = self.target_tubber.take() {
            // A buried (dormant, negative-spawntime) tuber first stands for five minutes, then the
            // interact gate lifts. upstream: `SetRespawnTime(5 * MINUTE)` + `Refresh()` +
            // `RemoveFlag(GAMEOBJECT_FLAGS, GO_FLAG_INTERACT_COND)`.
            ctx.raise_gameobject_for(tubber, TUBBER_UPTIME_SECS);
            ctx.set_go_flag(tubber, GO_FLAG_INTERACT_COND, false);
        }
        ctx.set_follow_paused(false);
    }
}

/// `SnufflenoseCommand` (spell 8283): directs the targeted gopher to dig up a tuber. upstream: the
/// `SnufflenoseCommand` `SpellScript::OnEffectExecute` → `DoFindNewTubber`.
pub struct SnufflenoseCommand;

impl SpellScript for SnufflenoseCommand {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `ctx.me()` is the targeted gopher; relay the dig command to its AI.
        let gopher = ctx.me();
        ctx.notify(gopher, EVENT_FIND_TUBBER);
    }
}

/// The follow-up Left for Dead triggers on its victim: auras 60 + 66 (pacify/silence + feign
/// death), so the target drops "left for dead". upstream: the hardcoded `8359` in `LeftForDead`.
const SPELL_LEFT_FOR_DEAD_AURAS: u32 = 8359;

/// `LeftForDead` (spell 8555, the ~200 school damage Agathelos the Raging 4422 casts via his
/// EventAI): every struck victim triggered-self-casts 8359, pacifying it into a feign death.
/// upstream: `razorfen_kraul.cpp` `LeftForDead` (`SpellScript::OnEffectExecute`).
pub struct LeftForDead;

impl SpellScript for LeftForDead {
    fn on_hit(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `ctx.me()` is the struck victim. 8555's only effect is plain school damage, so the
        // follow-up rides the per-target on-hit hook (the engine dispatches `on_effect` only for
        // dummy/script effects). upstream: `target->CastSpell(nullptr, 8359,
        // TRIGGERED_OLD_TRIGGERED)`.
        ctx.cast_triggered_untargeted(SPELL_LEFT_FOR_DEAD_AURAS);
    }
}

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::scripts::{ENCOUNTER_DONE, MapEffect, MapScript};

    use super::{GO_AGATHELOS_WARD, InstanceRazorfenKraul, NPC_WARD_KEEPER, TYPE_AGATHELOS};

    /// A throwaway spawn position (this instance ignores where its keepers stand).
    fn origin() -> world_core::entities::Position {
        world_core::entities::Position {
            map: 0,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// A throwaway gameobject guid for the door-spawn hook (the script reacts on entry, not guid).
    fn ward_guid() -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::GameObject, GO_AGATHELOS_WARD, 1)
    }

    #[test]
    fn last_ward_keeper_death_opens_the_ward() {
        // Arrange: three ward keepers spawned.
        let mut instance = InstanceRazorfenKraul::default();
        for counter in 1..=3 {
            instance.on_creature_create(
                NPC_WARD_KEEPER,
                ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_WARD_KEEPER, counter),
                origin(),
            );
        }

        // Act: the first two deaths queue nothing; the third opens the ward.
        instance.set_data(TYPE_AGATHELOS, ENCOUNTER_DONE);
        instance.set_data(TYPE_AGATHELOS, ENCOUNTER_DONE);
        let before_last = instance.take_effects();
        instance.set_data(TYPE_AGATHELOS, ENCOUNTER_DONE);
        let on_last = instance.take_effects();

        // Assert
        assert!(
            before_last.is_empty(),
            "ward stays shut while keepers remain"
        );
        assert_eq!(on_last, vec![MapEffect::UseDoorOrButton(GO_AGATHELOS_WARD)]);
        assert_eq!(instance.get_data(TYPE_AGATHELOS), ENCOUNTER_DONE);
    }

    #[test]
    fn left_for_dead_is_bound_so_agathelos_drops_his_victims() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert: Agathelos's EventAI casts 8555; without the bound script only the damage
        // lands and the 8359 pacify + feign-death follow-up never fires.
        assert!(
            registry.spell_script(8555).is_some(),
            "spell 8555 (Left for Dead) must carry the LeftForDead spell script",
        );
    }

    #[test]
    fn ward_spawning_into_a_cleared_instance_pre_opens() {
        // Arrange: a single keeper, already dead (encounter done).
        let mut instance = InstanceRazorfenKraul::default();
        instance.on_creature_create(
            NPC_WARD_KEEPER,
            ObjectGuid::from_high_entry_counter(HighGuid::Unit, NPC_WARD_KEEPER, 1),
            origin(),
        );
        instance.set_data(TYPE_AGATHELOS, ENCOUNTER_DONE);
        let _ = instance.take_effects();

        // Act: the ward gameobject spawns afterwards.
        instance.on_object_create(GO_AGATHELOS_WARD, ward_guid());

        // Assert
        assert_eq!(
            instance.take_effects(),
            vec![MapEffect::UseDoorOrButton(GO_AGATHELOS_WARD)]
        );
    }
}

#[cfg(test)]
mod willix_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{QUEST_WILLIX_THE_IMPORTER, WillixAi, willix_aggro_line};

    /// Willix the Importer. upstream: creature 4508 (`npc_willix_the_importer`).
    const NPC_WILLIX: u32 = 4508;
    /// `UNIT_NPC_FLAG_QUESTGIVER`.
    const QUESTGIVER: u32 = 0x0000_0002;

    /// At the exit (waypoint 46) Willix stops and becomes the quest 1144 turn-in again, rather than
    /// walking on to his last point and despawning.
    /// upstream: `razorfen_kraul.cpp` `WaypointReached` case 46 — `SetFlag(UNIT_NPC_FLAGS,
    /// UNIT_NPC_FLAG_QUESTGIVER)` + `SetEscortPaused(true)`.
    #[tokio::test]
    async fn at_the_exit_willix_stops_and_offers_the_turn_in() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        map.add_escort_path(
            NPC_WILLIX,
            0,
            &[(46, 5.0, 0.0, 0.0, 30_000), (47, 10.0, 0.0, 0.0, 0)],
        );
        let willix = map.spawn_scripted(NPC_WILLIX, Box::new(WillixAi), |creature| {
            creature.npc_flags = QUESTGIVER;
        });
        map.dispatch(willix, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_WILLIX_THE_IMPORTER);
        });

        // Act
        map.dispatch(willix, |script, ctx| script.waypoint_reached(ctx, 46));

        // Assert
        let flags = map.creature(willix).map_or(0, |willix| willix.npc_flags);
        assert_ne!(flags & QUESTGIVER, 0, "Willix offers the turn-in again");
        assert!(map.escort_paused(willix), "Willix waits at the exit");
    }

    /// Only four of the seven aggro rolls speak a battle cry. upstream: `Aggro` — `switch (urand(0,
    /// 6))` with cases 0-3 only.
    #[test]
    fn willix_speaks_on_four_of_seven_aggro_rolls() {
        let spoken = (0..=6)
            .filter(|&roll| willix_aggro_line(roll).is_some())
            .count();
        assert_eq!(spoken, 4);
        assert!(willix_aggro_line(6).is_none());
    }
}
