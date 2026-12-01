//! Hinterlands content: the OOX-09/HL (third Homing Robot) and Rinji (trapped troll) escorts,
//! Lard's Picnic Basket ambush, the Wildhammer Keep PvP-message event, and the Gammerita
//! turtle-camera target guard.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/hinterlands.cpp`
//! [`npc_00x09hlAI`], [`npc_rinjiAI`], [`event_wildhammer_message`], [`spell_gammerita_turtle_camera`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CastDenied, CreatureScript, EventScript, GoUseScript, SpellScript};
use world_core::world::{
    EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// `UNIT_STAND_STATE_DEAD` / `_STAND`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;

// ───────────────────────────── npc_00x09hl ─────────────────────────────

/// Rescue OOX-09/HL! upstream: `QUEST_RESQUE_OOX_09`.
const QUEST_RESCUE_OOX_09: u32 = 836;
/// The shared Homing Robot lines (same ids as OOX-22/FE and OOX-17/TN). upstream: `SAY_OOX_*`.
const SAY_OOX_START: i32 = -1_000_287;
/// The escort faction the robot walks under. upstream: `FACTION_ESCORT_N_FRIEND_ACTIVE`.
const FACTION_ESCORT_N_FRIEND_ACTIVE: u32 = 495;
const SAY_OOX_AGGRO1: i32 = -1_000_288;
const SAY_OOX_AGGRO2: i32 = -1_000_289;
const SAY_OOX_AMBUSH: i32 = -1_000_290;
const SAY_OOX_END: i32 = -1_000_292;
/// upstream: `NPC_MARAUDING_OWL` / `NPC_VILE_AMBUSHER`.
const NPC_MARAUDING_OWL: u32 = 7808;
const NPC_VILE_AMBUSHER: u32 = 7809;
/// upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 25000`.
const OOX_AMBUSH_DESPAWN_MS: u32 = 25_000;
/// The two ambush centres (three spawn within 7 yd of each). upstream: the `GetRandomPoint`s.
const OWL_AMBUSH: (f32, f32, f32) = (147.927_44, -3_851.513_4, 130.893);
const VILE_AMBUSH: (f32, f32, f32) = (-141.151_58, -4_291.214, 120.130);

/// upstream: `npc_00x09hlAI` — the third downed Homing Robot; plays dead until rescued, two
/// ambush waves (owlbeasts at wp28, Vilebranch at wp45), reward at 65, summons despawn on death.
#[derive(Default)]
pub struct Oox09hlAi {
    /// Cap each wave at three. upstream: `m_uiSummonCount`.
    summon_count: u8,
}

impl Oox09hlAi {
    /// Three ambushers within 7 yd of a centre. upstream: `DoSpawn* + GetRandomPoint`.
    fn ambush(ctx: &mut ScriptCtx<'_>, entry: u32, centre: (f32, f32, f32)) {
        let me = ctx.me();
        let mut rng = rand::rng();
        for _ in 0..3 {
            let angle = rng.random_range(0.0..std::f32::consts::TAU);
            let radius: f32 = rng.random_range(0.0..7.0);
            let at = (
                centre.0 + radius * angle.cos(),
                centre.1 + radius * angle.sin(),
                centre.2,
                0.0,
            );
            ctx.summon_at(
                entry,
                at,
                TempSpawn::corpse_timed(OOX_AMBUSH_DESPAWN_MS),
                Some(me),
                None,
            );
        }
    }
}

impl CreatureScript for Oox09hlAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — powered down between escorts.
        if !ctx.is_escorting() {
            self.summon_count = 0;
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — silent at its own ambushers, else a quip.
        let entry = ctx.unit_entry(who);
        if entry == NPC_MARAUDING_OWL || entry == NPC_VILE_AMBUSHER {
            return;
        }
        let line = if rand::rng().random_range(0..2) == 0 {
            SAY_OOX_AGGRO1
        } else {
            SAY_OOX_AGGRO2
        };
        ctx.script_text(line, None);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept — power up, take the escort faction (losing the NPC immunity),
        // and lead off.
        if quest != QUEST_RESCUE_OOX_09 {
            return;
        }
        ctx.script_text(SAY_OOX_START, None);
        ctx.set_stand_state(0);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_FRIEND_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
        ctx.start_escort(Some(player), quest);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — the ambush warnings and the hand-off.
        match point_id {
            27 | 44 => ctx.script_text(SAY_OOX_AMBUSH, None),
            65 => {
                ctx.script_text(SAY_OOX_END, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_RESCUE_OOX_09);
                }
            }
            _ => {}
        }
    }

    fn waypoint_start(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointStart — the waves spawn as it sets out from the warning point.
        match point_id {
            28 if self.summon_count < 3 => {
                Self::ambush(ctx, NPC_MARAUDING_OWL, OWL_AMBUSH);
                self.summon_count = 3;
            }
            45 if self.summon_count < 6 => {
                Self::ambush(ctx, NPC_VILE_AMBUSHER, VILE_AMBUSH);
                self.summon_count = 6;
            }
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — the ambushers vanish with it.
        ctx.despawn_summons();
    }
}

// ───────────────────────────── npc_rinji ─────────────────────────────

/// Rinji Is Trapped! upstream: `QUEST_RINJI_TRAPPED`.
const QUEST_RINJI_TRAPPED: u32 = 2742;
/// His cage, opened on accept. upstream: `GO_RINJI_CAGE`.
const GO_RINJI_CAGE: u32 = 142_036;
/// The Vilebranch ambushers. upstream: `NPC_RANGER` / `NPC_OUTRUNNER`.
const NPC_RANGER: u32 = 2694;
const NPC_OUTRUNNER: u32 = 2691;
/// upstream: the `SAY_RINJI_*` `script_texts`.
const SAY_RINJI_FREE: i32 = -1_000_403;
const SAY_RINJI_BY_OUTRUNNER: i32 = -1_000_404;
const SAY_RINJI_HELP_1: i32 = -1_000_405;
const SAY_RINJI_HELP_2: i32 = -1_000_406;
const SAY_RINJI_COMPLETE: i32 = -1_000_407;
const SAY_RINJI_PROGRESS_1: i32 = -1_000_408;
const SAY_RINJI_PROGRESS_2: i32 = -1_000_409;
/// upstream: `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN, 60000`.
const RINJI_AMBUSH_DESPAWN_MS: u32 = 60_000;
/// The two ambush spawn points. upstream: `m_afAmbushSpawn`.
const RINJI_AMBUSHES: [(f32, f32, f32); 2] = [
    (191.296_2, -2_839.329_3, 107.388),
    (70.972_466, -2_848.674_8, 109.459),
];
/// Where each ambush runs to. upstream: `m_afAmbushMoveTo`.
const RINJI_AMBUSH_MOVE_TO: [(f32, f32, f32); 2] = [
    (166.630_38, -2_824.780_3, 108.153),
    (70.886_59, -2_874.335_4, 116.675),
];
/// How near the cage is searched. upstream: `INTERACTION_DISTANCE`.
const CAGE_REACH: f32 = 5.0;

/// upstream: `npc_rinjiAI` — free the caged troll and escort him out through two ambushes
/// (a Ranger + two Outrunners each); a two-line post-event plays after the reward.
#[derive(Default)]
pub struct RinjiAi {
    /// An Outrunner has called him out once. upstream: `m_bIsByOutrunner`.
    by_outrunner: bool,
    /// The post-event monologue position (0 = idle). upstream: `m_uiPostEventCount`.
    post_count: u32,
    /// Counts down to the next post-event line. upstream: `m_uiPostEventTimer`.
    post_ms: u32,
    /// Which ambush (0 or 1) the summons in flight belong to — only a respawn puts it back to the
    /// first. upstream: `m_iSpawnId`.
    ambush_id: usize,
}

impl RinjiAi {
    /// A Ranger + two Outrunners at the ambush point, each sent on to the ambush's move-to point as
    /// it lands ([`on_summoned`](CreatureScript::on_summoned)). upstream: `DoSpawnAmbush`.
    fn ambush(&mut self, ctx: &mut ScriptCtx<'_>, first: bool) {
        if !first {
            self.ambush_id = 1;
        }
        let Some(&point) = RINJI_AMBUSHES.get(self.ambush_id) else {
            return;
        };
        let at = (point.0, point.1, point.2, 0.0);
        for entry in [NPC_RANGER, NPC_OUTRUNNER, NPC_OUTRUNNER] {
            ctx.summon_at(
                entry,
                at,
                TempSpawn::timed_ooc_or_corpse(RINJI_AMBUSH_DESPAWN_MS),
                None,
                None,
            );
        }
    }
}

impl CreatureScript for RinjiAi {
    fn just_respawned(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: JustRespawned — `m_iSpawnId = 0`.
        self.ambush_id = 0;
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Rinji breaks into a run, and the ambusher heads for the ambush point. upstream:
        // JustSummoned — `m_creature->SetWalk(false)` + `pSummoned->MovePoint(0,
        // m_afAmbushMoveTo[m_iSpawnId])`.
        ctx.set_walk(false);
        if let Some(&(x, y, z)) = RINJI_AMBUSH_MOVE_TO.get(self.ambush_id) {
            ctx.move_creature_to(summon, x, y, z);
        }
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.by_outrunner = false;
        self.post_count = 0;
        self.post_ms = 3000;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — an Outrunner taunt (once), then a 1-in-4 cry for help.
        if ctx.unit_entry(who) == NPC_OUTRUNNER && !self.by_outrunner {
            ctx.creature_text(who, SAY_RINJI_BY_OUTRUNNER, None);
            self.by_outrunner = true;
        }
        if rand::rng().random_range(0..4) != 0 {
            return;
        }
        let line = if rand::rng().random_range(0..2) == 0 {
            SAY_RINJI_HELP_1
        } else {
            SAY_RINJI_HELP_2
        };
        ctx.script_text(line, None);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_rinji — open the cage, then escort.
        if quest != QUEST_RINJI_TRAPPED {
            return;
        }
        if let Some(cage) = ctx.nearest_gameobject_guid(GO_RINJI_CAGE, CAGE_REACH) {
            ctx.use_door(cage);
        }
        ctx.start_escort(Some(player), quest);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            2 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_RINJI_FREE, Some(player));
                }
            }
            8 => self.ambush(ctx, true),
            14 => self.ambush(ctx, false),
            18 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_RINJI_COMPLETE, Some(player));
                    ctx.complete_quest_event(player, QUEST_RINJI_TRAPPED);
                }
                ctx.set_escort_run(true);
                self.post_count = 1;
                self.post_ms = 3000;
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: the post-reward two-line send-off.
        if self.post_count == 0 || ctx.victim().is_some() {
            return;
        }
        if self.post_ms > diff {
            self.post_ms -= diff;
            return;
        }
        self.post_ms = 3000;
        let player = ctx.escort_player();
        if self.post_count == 1 {
            if let Some(player) = player {
                ctx.script_text(SAY_RINJI_PROGRESS_1, Some(player));
            }
            self.post_count = 2;
        } else {
            if let Some(player) = player {
                ctx.script_text(SAY_RINJI_PROGRESS_2, Some(player));
            }
            self.post_count = 0;
        }
    }
}

// ─────────────────────────── go_lards_picnic_basket ───────────────────────────

/// The Vilebranch trolls that spring from the basket onto the meddler. upstream:
/// `NPC_KIDNAPPEUR_VILEBRANCH`.
const NPC_VILEBRANCH_KIDNAPPER: u32 = 14_748;
/// How many ambushers the basket spawns. upstream: the `for (int i = 0; i < 3; ++i)` loop.
const VILEBRANCH_COUNT: usize = 3;
/// They are timed-dead-despawn summons lasting 30 s. upstream:
/// `TEMPSUMMON_TIMED_OR_DEAD_DESPAWN, 30000`.
const VILEBRANCH_DESPAWN_MS: u32 = 30_000;
/// They drop right on the user. upstream: the summon at `pPlayer->GetPosition()` (≈ 0 yd).
const VILEBRANCH_SPAWN_RANGE: f32 = 0.0;

/// upstream: vmangos `go_lards_picnic_basketAI` / `GOHello_go_lards_picnic_basket`
/// (`src/scripts/eastern_kingdoms/hinterlands/hinterlands.cpp`; cmangos inert/missing) — opening
/// Lard's Picnic Basket (a goober) springs three Vilebranch Kidnappers onto the looter.
///
/// Adaptation: the C++ marks the basket in-use for 300 s to throttle re-triggering. The engine's
/// goober pipeline already despawns the object on use and respawns it on its normal timer, so the
/// manual cooldown is redundant here — the basket is simply unavailable until it respawns.
pub struct LardsPicnicBasket;

impl GoUseScript for LardsPicnicBasket {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        for _ in 0..VILEBRANCH_COUNT {
            ctx.summon_near_source(
                NPC_VILEBRANCH_KIDNAPPER,
                VILEBRANCH_SPAWN_RANGE,
                TempSpawn::timed_ooc(VILEBRANCH_DESPAWN_MS),
            );
        }
        // upstream returns false: the goober still runs its normal use (the despawn/respawn that
        // throttles it).
        false
    }
}

// ─────────────────────────── event_wildhammer_message ───────────────────────────

/// Falstad Wildhammer, the keep's leader. upstream: `NPC_FALSTAD_WILDHAMMER`
/// (`world_eastern_kingdoms.h`). (The brief's "11992" is not a real creature; the upstream entry —
/// confirmed in the world DB — is 5635.)
const NPC_FALSTAD_WILDHAMMER: u32 = 5635;
/// His "invaders!" rallying yell. upstream: `YELL_FALSTAD_INVADERS` (`DoScriptText(-27, …)`).
const YELL_FALSTAD_INVADERS: i32 = -27;
/// How far to look for Falstad from the reading player. The C++ pulls him from the continent-wide
/// `world_eastern_kingdoms` storage; with no such per-continent store reachable here, his fixed
/// Wildhammer Keep spawn is found by entry near the player who tripped the message.
const FALSTAD_SEARCH_RANGE: f32 = 200.0;

/// `event_wildhammer_message` (scripted event 8608): reading the Wildhammer message at the keep
/// flags the player for PvP, strips any PvP-cancel buff, and sets Falstad Wildhammer yelling about
/// invaders. upstream: `ProcessEventId_WildhammerMessage` — the source is the reading player.
///
/// Adaptation: upstream finds Falstad via the continent map-script's single-creature storage; the
/// port locates him by entry near the player (he is a fixed keep spawn, the player is at the keep).
/// The yell text (-27) is absent from this world DB's string tables, so the line degrades to a
/// logged miss — the PvP flag and aura strip (the gameplay-affecting parts) always run.
pub struct EventWildhammerMessage;

impl EventScript for EventWildhammerMessage {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        let player = ctx.source();
        if !player.is_player() {
            return;
        }
        ctx.flag_pvp(player);
        ctx.remove_pvp_active_cancel_auras(player);
        if let Some(falstad) = ctx.nearest_creature(NPC_FALSTAD_WILDHAMMER, FALSTAD_SEARCH_RANGE) {
            ctx.creature_text(falstad, YELL_FALSTAD_INVADERS, Some(player));
        }
    }
}

// ─────────────────────────── spell_gammerita_turtle_camera ───────────────────────────

/// Gammerita, the only valid target of the turtle camera. upstream: the `7977` entry guard.
const NPC_GAMMERITA: u32 = 7977;

/// `spell_gammerita_turtle_camera` (spell 11610): the camera may only be aimed at Gammerita (7977);
/// any other (or no) target fails the cast. upstream: `GammeritaTurtleCamera::OnCheckCast`.
pub struct GammeritaTurtleCamera;

impl SpellScript for GammeritaTurtleCamera {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // `ctx.me()` is the spell's unit target (default guid ⇒ entry 0 when there is none), so the
        // single check covers both upstream branches (`!target` and `entry != 7977`).
        if ctx.unit_entry(ctx.me()) == NPC_GAMMERITA {
            Ok(())
        } else {
            Err(CastDenied::BadTargets)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FACTION_ESCORT_N_FRIEND_ACTIVE, Oox09hlAi, QUEST_RESCUE_OOX_09};

    /// `UNIT_FLAG_IMMUNE_TO_NPC`.
    const IMMUNE_TO_NPC: u32 = 0x0000_0200;

    /// Accepting the rescue puts OOX-09/HL on the escort faction and lifts its `IMMUNE_TO_NPC` bit,
    /// so the ambushers can fight it; a respawn gives both back.
    /// upstream: hinterlands.cpp `QuestAccept_npc_00x09hl` — `SetFactionTemporary(
    /// FACTION_ESCORT_N_FRIEND_ACTIVE, TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC)`
    #[tokio::test]
    async fn the_rescued_robot_takes_the_escort_faction_and_loses_its_npc_immunity() {
        // Arrange
        let mut map = world_core::world::testkit::ScriptHarness::new();
        let player = map.spawn_player();
        let robot = map.spawn_scripted(7806, Box::<Oox09hlAi>::default(), |creature| {
            creature.faction = 35;
            creature.unit_flags = IMMUNE_TO_NPC;
            creature.capture_entry_defaults();
        });

        // Act
        map.dispatch(robot, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_RESCUE_OOX_09);
        });

        // Assert
        let (faction, unit_flags) = map
            .creature(robot)
            .map(|robot| (robot.faction, robot.unit_flags))
            .expect("the robot is on the map");
        assert_eq!(faction, FACTION_ESCORT_N_FRIEND_ACTIVE);
        assert_eq!(unit_flags & IMMUNE_TO_NPC, 0);
    }
}

#[cfg(test)]
mod rinji_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::testkit::ScriptHarness;

    use super::{NPC_RANGER, RinjiAi};

    /// Rinji.
    const NPC_RINJI: u32 = 7_780;

    /// An ambush makes Rinji break into a run and sends each ambusher to its move-to point rather
    /// than straight at him. upstream: `hinterlands.cpp` `npc_rinjiAI::DoSpawnAmbush` +
    /// `JustSummoned` — `m_creature->SetWalk(false)` + `pSummoned->MovePoint(0,
    /// m_afAmbushMoveTo[m_iSpawnId])`.
    #[tokio::test]
    async fn an_ambush_runs_in_and_sets_rinji_running() {
        // Arrange
        let mut map = ScriptHarness::new();
        let rinji = map.spawn_scripted(NPC_RINJI, Box::<RinjiAi>::default(), |_| {});

        // Act
        map.dispatch(rinji, |script, ctx| script.waypoint_reached(ctx, 8));
        let requests = map.summon_requests();
        let ranger = map.spawn_creature(NPC_RANGER, |_| {});
        map.dispatch(rinji, |script, ctx| {
            script.on_summoned(ctx, ranger, NPC_RANGER);
        });

        // Assert
        assert_eq!(requests.len(), 3);
        assert!(requests.iter().all(|r| r.attack.is_none()), "{requests:?}");
        assert_eq!(map.motion_kind(ranger), Some(GeneratorKind::Point));
        assert!(map.runs_by_default(rinji));
    }
}
