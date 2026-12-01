//! `npc_aged_dying_ancient_kodo` + the `spell_kodo_kombobulator` spell script: Desolace's
//! Kodo Roundup (quest 5561). A player's Kodo Kombobulator calms a wild kodo — it becomes a
//! tamed kodo, buffs the player, and follows them to Smeed Scrabblescrew, who greets it; the
//! player then talks to the kodo for credit. A kodo left at Smeed too long reverts to wild.
//!
//! Also: `go_hand_of_iruxos_crystal` (quest 5381) — using the crystal summons a hostile Demon
//! Spirit alongside the gameobject's normal goober quest-credit.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/desolace.cpp` /
//! `vmangos-core/src/scripts/kalimdor/desolace/desolace.cpp`
//! [`npc_aged_dying_ancient_kodoAI`] + [`KodoKombobulator`] + [`GOHello_go_hand_of_iruxos_crystal`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CastDenied, CreatureScript, GoUseScript, SpellScript};
use world_core::world::{
    EventCtx, ScriptCtx, TEMPFACTION_NONE, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// Smeed's three greetings as a kodo arrives. upstream: `SAY_SMEED_HOME_1..3`.
const SAY_SMEED_HOME_1: i32 = -1_000_348;
const SAY_SMEED_HOME_2: i32 = -1_000_349;
const SAY_SMEED_HOME_3: i32 = -1_000_350;

/// upstream: `NPC_SMEED` — the quest NPC the kodo is led to.
const NPC_SMEED: u32 = 11_596;
/// The three wild kodos this script drives. upstream: `NPC_AGED/DYING/ANCIENT_KODO`.
const WILD_KODOS: [u32; 3] = [4700, 4701, 4702];
/// What a calmed kodo becomes — and the quest's kill-credit entry. upstream: `NPC_TAMED_KODO`.
const NPC_TAMED_KODO: u32 = 11_627;

/// Marks the player mid-roundup. upstream: `SPELL_KODO_KOMBO_PLAYER_BUFF`.
const SPELL_KODO_KOMBO_PLAYER_BUFF: u32 = 18_172;
/// Marks a calmed kodo (and gates the talk credit). upstream: `SPELL_KODO_KOMBO_DESPAWN_BUFF`.
const SPELL_KODO_KOMBO_DESPAWN_BUFF: u32 = 18_377;

/// `UNIT_NPC_FLAG_GOSSIP`. upstream: Unit.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;

/// How near Smeed greets an arriving kodo. upstream: the `IsWithinDistInMap(pWho, 10.0f)`.
const SMEED_GREET_RANGE: f32 = 10.0;
/// How long a greeted-but-untalked kodo lingers before reverting to wild. upstream: `60000`.
const DESPAWN_TIMER_MS: u32 = 60_000;
/// Despawn delay after the player talks to (claims) the kodo. upstream: `ForcedDespawn(10000)`.
const CLAIM_DESPAWN_MS: u32 = 10_000;

/// upstream: `npc_aged_dying_ancient_kodoAI`.
#[derive(Default)]
pub struct KodoAi {
    /// Counts down once the kodo reaches Smeed; on expiry (out of combat) it reverts to wild.
    /// 0 = not running. upstream: `m_uiDespawnTimer`.
    despawn_ms: u32,
}

impl CreatureScript for KodoAi {
    /// upstream: `npc_aged_dying_ancient_kodoAI::MoveInLineOfSight`, which never chains to the base.
    fn sees_for_itself(&self) -> bool {
        true
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.despawn_ms = 0;
    }

    fn reacts_to_sight(&self) -> bool {
        // The kodo watches for Smeed (a tamed one is led to him). upstream: every AI gets
        // MoveInLineOfSight; here it opts in.
        true
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — Smeed greets the arriving kodo, once.
        if ctx.unit_entry(who) != NPC_SMEED
            || ctx.npc_flags() & NPC_FLAG_GOSSIP != 0
            || !ctx.within_dist(who, SMEED_GREET_RANGE)
        {
            return;
        }
        // upstream: switch (urand(0, 2)).
        let line = match rand::rng().random_range(0..3) {
            0 => SAY_SMEED_HOME_1,
            1 => SAY_SMEED_HOME_2,
            _ => SAY_SMEED_HOME_3,
        };
        ctx.script_text(line, Some(who));
        // upstream: the kodo casts the gossip dummy on itself purely to notify its own
        // SpellHit (the spell has no real effect). Our re-entrancy guard blocks a
        // cast→spell_hit round-trip on a checked-out script, so apply that SpellHit inline:
        // stop, open the gossip, and arm the linger timer.
        ctx.move_idle();
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
        self.despawn_ms = DESPAWN_TIMER_MS;
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello — a properly tamed kodo (player buffed, kodo despawn-buffed)
        // grants the talk credit, then shows its (default) menu.
        if ctx.unit_has_aura(player, SPELL_KODO_KOMBO_PLAYER_BUFF)
            && ctx.has_aura(SPELL_KODO_KOMBO_DESPAWN_BUFF)
        {
            // upstream: `pPlayer->TalkedToCreature(pCreature->GetEntry(), …)` for the tamed entry
            // (the live entry after the morph). NOT the kill-credit arm: talk credit carries no
            // raid gate, so a raid group rounding up kodos is still credited.
            ctx.talked_to_creature(player, ctx.entry());
            ctx.remove_unit_aura(player, SPELL_KODO_KOMBO_PLAYER_BUFF);
            ctx.despawn_after(CLAIM_DESPAWN_MS);
        }
        false // let the default gossip menu open as upstream does
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the linger timer (melee is the engine's job). The reference
        // underflows the timer while it is 0; we simply leave it idle until SpellHit arms it.
        if self.despawn_ms == 0 {
            return;
        }
        if self.despawn_ms <= diff {
            // Out of combat: revert to a wild kodo at its spawn (the morph-revert on respawn).
            // In combat: hold and retry next tick. upstream: !GetVictim() && IsAlive().
            if ctx.victim().is_none() {
                self.despawn_ms = 0;
                ctx.despawn();
            }
        } else {
            self.despawn_ms -= diff;
        }
    }
}

/// The Kodo Kombobulator item spell (18153): a dummy whose scripted effect calms the kodo.
/// upstream: `KodoKombobulator` (`RegisterSpellScript<KodoKombobulator>("spell_kodo_kombobulator")`).
pub struct KodoKombobulator;

impl SpellScript for KodoKombobulator {
    fn check_cast(
        &self,
        ctx: &ScriptCtx<'_>,
        caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        // upstream: OnCheckCast — only a wild kodo, only if not already roundup-in-progress.
        if !WILD_KODOS.contains(&ctx.entry()) {
            return Err(CastDenied::BadTargets);
        }
        if ctx.unit_has_aura(caster, SPELL_KODO_KOMBO_PLAYER_BUFF)
            || ctx.has_aura(SPELL_KODO_KOMBO_DESPAWN_BUFF)
        {
            return Err(CastDenied::CasterAuraState);
        }
        Ok(())
    }

    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: OnEffectExecute — buff the player, become the tamed kodo, mark it, and
        // follow the caster. `ctx.me()` is the target kodo.
        ctx.cast_triggered(caster, SPELL_KODO_KOMBO_PLAYER_BUFF);
        ctx.morph(NPC_TAMED_KODO);
        // upstream: `target->CastSpell(nullptr, SPELL_KODO_KOMBO_DESPAWN_BUFF, TRIGGERED_NONE)`.
        let kodo = ctx.me();
        ctx.creature_cast_untargeted(kodo, SPELL_KODO_KOMBO_DESPAWN_BUFF);
        ctx.move_idle(); // upstream: cancel any waypoint movement before following
        ctx.follow(caster);
    }
}

// ───────────────────────────── npc_dalinda_malem ─────────────────────────────

/// Return to Vahlarriel. upstream: `QUEST_RETURN_TO_VAHLARRIEL`.
const QUEST_RETURN_TO_VAHLARRIEL: u32 = 1440;
/// `FACTION_ESCORT_A_NEUTRAL_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_A_NEUTRAL_PASSIVE: u32 = 10;
/// `UNIT_STAND_STATE_KNEEL` / `_STAND`. upstream: Unit.h.
const STAND_STATE_KNEEL: u8 = 8;
const STAND_STATE_STAND: u8 = 0;
/// She rewards at the Thunder Axe gate. upstream: `WaypointReached` case 18.
const DALINDA_POINT_REWARD: u32 = 18;

/// upstream: `npc_dalinda_malemAI` — a kneeling captive escorted out of Thunder Axe
/// Fortress; rewards near the gate and despawns at the path's end.
pub struct DalindaMalemAi;

impl CreatureScript for DalindaMalemAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's kneel (re-asserted on every reset/respawn).
        if !ctx.is_escorting() {
            ctx.set_stand_state(STAND_STATE_KNEEL);
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept (faction per their TODO) + JustStartedEscort's stand.
        if quest != QUEST_RETURN_TO_VAHLARRIEL {
            return;
        }
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_A_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached case 18.
        if point_id == DALINDA_POINT_REWARD
            && let Some(player) = ctx.escort_player()
        {
            ctx.complete_quest_event(player, QUEST_RETURN_TO_VAHLARRIEL);
        }
    }
}

// ───────────────────────────── npc_melizza_brimbuzzle ─────────────────────────────

/// Get Me Out of Here! upstream: `QUEST_GET_ME_OUT_OF_HERE`.
const QUEST_GET_ME_OUT_OF_HERE: u32 = 6132;
/// upstream: `GO_MELIZZAS_CAGE`.
const GO_MELIZZAS_CAGE: u32 = 177_706;
/// upstream: the `SAY_*` `script_texts`.
const SAY_MELIZZA_START: i32 = -1_000_784;
const SAY_MELIZZA_FINISH: i32 = -1_000_785;
const SAY_MELIZZA_1: i32 = -1_000_786;
const SAY_MELIZZA_2: i32 = -1_000_787;
const SAY_MELIZZA_3: i32 = -1_000_788;
const SAY_HORNIZZ_1: i32 = -1_010_030;
const SAY_HORNIZZ_2: i32 = -1_010_031;
/// upstream: the Maraudine entries + Hornizz.
const NPC_MARAUDINE_MARAUDER: u32 = 4659;
const NPC_MARAUDINE_BONEPAW: u32 = 4660;
const NPC_MARAUDINE_WRANGLER: u32 = 4655;
const NPC_HORNIZZ: u32 = 6019;
/// upstream: `FACTION_ESCORT_N_NEUTRAL_PASSIVE`.
const FACTION_ESCORT_N_NEUTRAL_PASSIVE: u32 = 113;
/// upstream: `aMarauderSpawn` / `wranglerSpawn`.
const MARAUDER_SPAWNS: [(f32, f32, f32); 2] = [
    (-1_291.492, 2_644.65, 111.556),
    (-1_306.73, 2_675.163, 111.561),
];
const WRANGLER_SPAWN: (f32, f32, f32) = (-1_393.194, 2_429.465, 88.689);
/// How far Hornizz can stand from her chat spot. upstream: instance creature storage.
const HORNIZZ_REACH: f32 = 60.0;

/// The dialogue ladder steps (state, next delay). upstream: `aIntroDialogue`.
const MELIZZA_STEP_REWARD: u32 = 1;
const MELIZZA_STEP_SAY_1: u32 = 2;
const MELIZZA_STEP_SAY_2: u32 = 3;
const MELIZZA_STEP_SAY_3: u32 = 4;
const MELIZZA_STEP_HORNIZZ_1: u32 = 5;
const MELIZZA_STEP_HORNIZZ_2: u32 = 6;

/// upstream: `npc_melizza_brimbuzzleAI` — a caged goblin: her cage swings open, two
/// Maraudine ambushes hit the road, the reward lands mid-path, and she chats with
/// Hornizz before leaving. Adaptation: the post-chat walk resumes AFTER Hornizz's last
/// line (upstream walks during it; our ladder lives on her script and must outlive it).
#[derive(Default)]
pub struct MelizzaBrimbuzzleAi {
    /// The dialogue ladder position (0 = idle). upstream: `DialogueHelper`.
    step: u32,
    /// Counts down to the next ladder step.
    step_ms: u32,
}

impl CreatureScript for MelizzaBrimbuzzleAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {}

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept + JustStartedEscort (the cage swings open).
        if quest != QUEST_GET_ME_OUT_OF_HERE {
            return;
        }
        ctx.start_escort(Some(player), quest);
        if let Some(cage) = ctx.nearest_gameobject_guid(GO_MELIZZAS_CAGE, 5.0) {
            ctx.use_door(cage);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            1 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_MELIZZA_START, Some(player));
                }
                ctx.set_faction_temporary(
                    FACTION_ESCORT_N_NEUTRAL_PASSIVE,
                    TEMPFACTION_RESTORE_RESPAWN,
                );
            }
            4 => {
                // Two marauders at each ambush point.
                let me = ctx.me();
                let mut rng = rand::rng();
                for (spawn_x, spawn_y, spawn_z) in MARAUDER_SPAWNS {
                    for _ in 0..2 {
                        let angle = rng.random_range(0.0..std::f32::consts::TAU);
                        let radius: f32 = rng.random_range(0.0..7.0);
                        let at = (
                            spawn_x + radius * angle.cos(),
                            spawn_y + radius * angle.sin(),
                            spawn_z,
                            0.0,
                        );
                        ctx.summon_at(
                            NPC_MARAUDINE_MARAUDER,
                            at,
                            TempSpawn::dead(),
                            Some(me),
                            None,
                        );
                    }
                }
            }
            9 => {
                // Three bonepaw + wrangler pairs.
                let me = ctx.me();
                let mut rng = rand::rng();
                let (spawn_x, spawn_y, spawn_z) = WRANGLER_SPAWN;
                for entry in [NPC_MARAUDINE_BONEPAW, NPC_MARAUDINE_WRANGLER] {
                    for _ in 0..3 {
                        let angle = rng.random_range(0.0..std::f32::consts::TAU);
                        let radius: f32 = rng.random_range(0.0..10.0);
                        let at = (
                            spawn_x + radius * angle.cos(),
                            spawn_y + radius * angle.sin(),
                            spawn_z,
                            0.0,
                        );
                        ctx.summon_at(entry, at, TempSpawn::dead(), Some(me), None);
                    }
                }
            }
            12 => {
                // Hold for the reward beat. upstream: StartNextDialogueText(QUEST_COMPLETE).
                ctx.set_escort_paused(true);
                self.step = MELIZZA_STEP_REWARD;
                self.step_ms = 1000;
            }
            19 => {
                // Hold for the Hornizz chat. upstream: StartNextDialogueText(EVENT_COMPLETE).
                ctx.set_escort_paused(true);
                ctx.set_facing(4.71);
                self.step = MELIZZA_STEP_SAY_1;
                self.step_ms = 2000;
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The dialogue ladder. upstream: DialogueUpdate.
        if self.step == 0 {
            return;
        }
        if self.step_ms > diff {
            self.step_ms -= diff;
            return;
        }
        match self.step {
            MELIZZA_STEP_REWARD => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_MELIZZA_FINISH, Some(player));
                    ctx.complete_quest_event(player, QUEST_GET_ME_OUT_OF_HERE);
                }
                // upstream: `m_creature->ClearTemporaryFaction()` before `SetRun(true)` — her
                // escort faction ends with the reward, not at the end of the path.
                ctx.clear_faction_temporary();
                ctx.set_escort_run(true);
                ctx.set_escort_paused(false);
                self.step = 0;
            }
            MELIZZA_STEP_SAY_1 => {
                ctx.script_text(SAY_MELIZZA_1, None);
                self.step = MELIZZA_STEP_SAY_2;
                self.step_ms = 4000;
            }
            MELIZZA_STEP_SAY_2 => {
                ctx.script_text(SAY_MELIZZA_2, None);
                self.step = MELIZZA_STEP_SAY_3;
                self.step_ms = 5000;
            }
            MELIZZA_STEP_SAY_3 => {
                ctx.script_text(SAY_MELIZZA_3, None);
                self.step = MELIZZA_STEP_HORNIZZ_1;
                self.step_ms = 6000;
            }
            MELIZZA_STEP_HORNIZZ_1 => {
                if let Some(hornizz) = ctx.nearest_creature(NPC_HORNIZZ, HORNIZZ_REACH) {
                    ctx.creature_text(hornizz, SAY_HORNIZZ_1, None);
                }
                self.step = MELIZZA_STEP_HORNIZZ_2;
                self.step_ms = 10_000;
            }
            MELIZZA_STEP_HORNIZZ_2 => {
                if let Some(hornizz) = ctx.nearest_creature(NPC_HORNIZZ, HORNIZZ_REACH) {
                    ctx.creature_text(hornizz, SAY_HORNIZZ_2, None);
                }
                ctx.set_escort_paused(false);
                self.step = 0;
            }
            _ => self.step = 0,
        }
    }
}

// ───────────────────────────── npc_magrami_spectre ─────────────────────────────

/// upstream: `SPELL_CURSE_OF_MAGRAMI` — the shadow-bolt curse it lands on its victim.
const SPELL_CURSE_OF_MAGRAMI: u32 = 18_159;
/// upstream: `SPELL_GHOST_SPAWN_IN` — the materialise visual.
const SPELL_GHOST_SPAWN_IN: u32 = 17_321;
/// upstream: `SPELL_BLUE_AURA` — the friendly (pre-magnet) glow, dropped when it turns hostile.
const SPELL_BLUE_AURA: u32 = 17_327;
/// upstream: `SPELL_GREEN_AURA` — the hostile glow swapped in at the magnet point.
const SPELL_GREEN_AURA: u32 = 18_951;
/// upstream: `SPELL_CHILLING_TOUCH` — its passive chill aura.
const SPELL_CHILLING_TOUCH: u32 = 18_146;

/// The hostile faction it takes once drawn to the Ghost Magnet. upstream: `FACTION_HOSTILE`.
const FACTION_HOSTILE: u32 = 16;

/// Spawn-in flavour: drawn to the magnet, then angered. upstream: `SAY_EMOTE_1` / `SAY_EMOTE_2`.
const SAY_EMOTE_1: i32 = -1_001_226;
const SAY_EMOTE_2: i32 = -1_001_227;

/// The point id the magnet's mover assigns; reaching it makes the spectre hostile. upstream:
/// the `uiData == 1` arm of `MovementInform`.
const MAGNET_POINT: u32 = 1;
/// How far it wanders once it turns. upstream: `MoveRandomAroundPoint(..., 5.f)`.
const HOSTILE_WANDER_RADIUS: f32 = 5.0;
/// Delay before its first curse on a victim. upstream: `m_uiCurseTimer = 4000`.
const CURSE_DELAY_MS: u32 = 4000;

/// upstream: `npc_magrami_spectre` — a ghost summoned by the Ghost Magnet (quest *Tarren Mill
/// Resupplies* line). It materialises friendly, is drawn to the magnet's point, then turns
/// hostile, wanders, and curses then melees whoever it fights.
#[derive(Default)]
pub struct MagramiSpectreAi {
    /// One-shot guard for the spawn visuals + emote. `reset` is the only spawn signal here, so a
    /// flag keeps the `JustRespawned` beat off later combat-end resets. upstream: `JustRespawned`.
    materialised: bool,
    /// Counts down to the one-shot curse on its victim (0 = already cast). upstream:
    /// `m_uiCurseTimer`.
    curse_ms: u32,
}

impl CreatureScript for MagramiSpectreAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.curse_ms = CURSE_DELAY_MS;
        // upstream: JustRespawned casts the materialise + aura visuals and picks a flavour emote.
        // There is no respawn-only hook, so play it once on the first settle and never again.
        if !self.materialised {
            self.materialised = true;
            let me = ctx.me();
            ctx.cast(me, SPELL_GHOST_SPAWN_IN);
            ctx.cast(me, SPELL_BLUE_AURA);
            ctx.cast(me, SPELL_CHILLING_TOUCH);
            // upstream: switch (urand(0, 1)).
            let line = if rand::rng().random_ratio(1, 2) {
                SAY_EMOTE_1
            } else {
                SAY_EMOTE_2
            };
            ctx.script_text(line, Some(me));
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // upstream: MovementInform — at the magnet point it sheds its friendly glow, takes the
        // hostile aura + faction, and starts wandering. upstream: the `uiData == 1` arm.
        if move_type != world_core::scripts::POINT_MOTION_TYPE || point_id != MAGNET_POINT {
            return;
        }
        let me = ctx.me();
        let (x, y, z, _) = ctx.position();
        ctx.wander_around(x, y, z, HOSTILE_WANDER_RADIUS);
        ctx.remove_aura(SPELL_BLUE_AURA);
        ctx.cast(me, SPELL_GREEN_AURA);
        ctx.set_faction_temporary(FACTION_HOSTILE, TEMPFACTION_NONE);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — once it has a victim, the one-shot curse fires after its delay;
        // melee is the engine's job. upstream: SelectHostileTarget + the curse timer.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.curse_ms == 0 {
            return;
        }
        if self.curse_ms <= diff {
            self.curse_ms = 0;
            ctx.cast(victim, SPELL_CURSE_OF_MAGRAMI);
        } else {
            self.curse_ms -= diff;
        }
    }
}

// ───────────────────────── Gizelton Caravan ─────────────────────────

/// The Gizelton Caravan — Cork Gizelton (11625), Rigger Gizelton (11626) and their two kodos, one
/// creature spawn group (`spawn_group` 19019) circling Desolace on `waypoint_path` 19019. Both
/// escort quests run on Cork: "Bodyguard for Hire" (5821, given by Cork) along `waypoint_path`
/// 11625, and "Gizelton Caravan" (5943, given by Rigger, who hands the accepting player to Cork)
/// along `waypoint_path` 11626. The ambushes, lines, faction swaps and the caravan's run gait are
/// all DB scripts on those paths' nodes (`dbscripts_on_creature_movement` 1162501-1162604) and on
/// the quests' starts; this AI only pays the credit at the end of each escort path, sends Cork
/// back onto the circuit, and fails the run when a member of the caravan dies.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/desolace.cpp`
/// [`npc_cork_gizeltonAI`], [`QuestAccept_npc_cork_gizelton`], [`npc_rigger_gizeltonAI`],
/// [`QuestAccept_npc_rigger_gizelton`]
mod gizelton {
    use super::{CreatureScript, ObjectGuid, ScriptCtx};
    use world_core::world::EscortStart;

    /// upstream: `NPC_CORK_GIZELTON`.
    pub(super) const NPC_CORK_GIZELTON: u32 = 11_625;
    /// Cork's escort quest. upstream: `QUEST_BODYGUARD_TO_HIRE`.
    pub(super) const QUEST_BODYGUARD_TO_HIRE: u32 = 5821;
    /// Rigger's escort quest, run by Cork. upstream: `QUEST_GIZELTON_CARAVAN`.
    pub(super) const QUEST_GIZELTON_CARAVAN: u32 = 5943;
    /// The caravan's circuit. upstream: `WAYPOINT_PATH_ID`.
    pub(super) const WAYPOINT_PATH_ID: u32 = 19_019;
    /// The north escort's path. upstream: `PATH_ID_CORK_GIZELTON`.
    pub(super) const PATH_ID_CORK_GIZELTON: u32 = 11_625;
    /// The south escort's path. upstream: `PATH_ID_RIGGER_GIZELTON`.
    pub(super) const PATH_ID_RIGGER_GIZELTON: u32 = 11_626;
    /// Where the circuit resumes after the north escort. upstream:
    /// `WAYPOINT_PATH_POINT_AFTER_ESCORT_1`.
    pub(super) const WAYPOINT_PATH_POINT_AFTER_ESCORT_1: u32 = 33;
    /// Where the circuit resumes after the south escort. upstream:
    /// `WAYPOINT_PATH_POINT_AFTER_ESCORT_2`.
    pub(super) const WAYPOINT_PATH_POINT_AFTER_ESCORT_2: u32 = 100;
    /// The north escort's last node. upstream: `WaypointReached` `case 19`.
    pub(super) const POINT_NORTH_END: u32 = 19;
    /// The south escort's last node. upstream: `WaypointReached` `case 21`.
    pub(super) const POINT_SOUTH_END: u32 = 21;
    /// The forced clean-up after a member dies, even mid-fight. upstream:
    /// `GIZELTON_TIMER_AFTER_FAIL`.
    pub(super) const GIZELTON_TIMER_AFTER_FAIL: i32 = 60_000;
    /// How far Rigger looks for Cork. upstream: `GetClosestCreatureWithEntry(creature,
    /// NPC_CORK_GIZELTON, 100.0f)`.
    const CORK_SEARCH_RANGE: f32 = 100.0;
    /// Rigger handing Cork the player who took the south escort. upstream: the direct
    /// `corkAI->StartRiggerEscort(player)` call.
    pub(super) const EVENT_START_RIGGER_ESCORT: u32 = 1;

    /// upstream: `npc_cork_gizeltonAI` — the caravan's escort controller, on Cork.
    pub struct CorkGizeltonAi {
        /// upstream: `FailTimer`.
        fail_timer: i32,
        /// A caravan member died. upstream: `StatusFailed`.
        status_failed: bool,
        /// The failed run has been cleaned up. upstream: `ScriptDone`.
        script_done: bool,
        /// The escort under way is Rigger's south one. upstream: `SouthQuest`.
        south_quest: bool,
    }

    impl Default for CorkGizeltonAi {
        fn default() -> Self {
            Self {
                fail_timer: GIZELTON_TIMER_AFTER_FAIL,
                status_failed: false,
                script_done: false,
                south_quest: false,
            }
        }
    }

    impl CorkGizeltonAi {
        /// Fails both escort quests for the escorting player's group and takes the caravan out of
        /// the world. Nothing happens once the escort has ended (no player left to fail).
        /// upstream: `npc_cork_gizeltonAI::MakeQuestFailAndClean`.
        fn make_quest_fail_and_clean(ctx: &mut ScriptCtx<'_>) {
            let Some(player) = ctx.escort_player() else {
                return;
            };
            ctx.fail_quest_for_group(player, QUEST_BODYGUARD_TO_HIRE);
            ctx.fail_quest_for_group(player, QUEST_GIZELTON_CARAVAN);
            ctx.despawn_creature_group();
        }

        /// Pays an escort's credit and puts Cork back on the circuit at `resume_point`, running.
        /// upstream: the shared tail of `WaypointReached` cases 19 / 21.
        fn finish_escort(ctx: &mut ScriptCtx<'_>, quest: u32, resume_point: u32) {
            if let Some(player) = ctx.escort_player()
                && ctx.quest_incomplete(player, quest)
            {
                ctx.complete_quest_event(player, quest);
            }
            // `SetWalk(false)` lands before the walk's first leg is sent.
            ctx.set_walk(false);
            ctx.move_waypoint_path_from(WAYPOINT_PATH_ID, resume_point);
            ctx.end_escort();
        }

        /// upstream: `npc_cork_gizeltonAI::StartRiggerEscort` — `Start(false, player,
        /// m_questForEscort, false, false, PATH_ID_RIGGER_GIZELTON)`. `m_questForEscort` is the
        /// quest of an escort already running, else none: `End()` clears it, so a south escort
        /// started from rest carries no quest and no player tether.
        fn start_rigger_escort(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) {
            self.south_quest = true;
            ctx.start_escort_with(Some(player), 0, PATH_ID_RIGGER_GIZELTON, EscortStart::WALK);
        }
    }

    impl CreatureScript for CorkGizeltonAi {
        fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
            // upstream: QuestAccept_npc_cork_gizelton — `Start(false, player, quest, false, false,
            // PATH_ID_CORK_GIZELTON)`.
            if quest == QUEST_BODYGUARD_TO_HIRE {
                ctx.start_escort_with(
                    Some(player),
                    quest,
                    PATH_ID_CORK_GIZELTON,
                    EscortStart::WALK,
                );
            }
        }

        fn on_notify_with_player(
            &mut self,
            ctx: &mut ScriptCtx<'_>,
            _sender: ObjectGuid,
            event: u32,
            player: ObjectGuid,
        ) {
            if event == EVENT_START_RIGGER_ESCORT {
                self.start_rigger_escort(ctx, player);
            }
        }

        fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
            if !ctx.is_escorting() {
                return;
            }
            match point_id {
                POINT_NORTH_END if !self.south_quest => Self::finish_escort(
                    ctx,
                    QUEST_BODYGUARD_TO_HIRE,
                    WAYPOINT_PATH_POINT_AFTER_ESCORT_1,
                ),
                // The second escort quest is also handled by Cork though it is given by Rigger.
                POINT_SOUTH_END if self.south_quest => {
                    Self::finish_escort(
                        ctx,
                        QUEST_GIZELTON_CARAVAN,
                        WAYPOINT_PATH_POINT_AFTER_ESCORT_2,
                    );
                    self.south_quest = false;
                }
                _ => {}
            }
        }

        fn creature_group_member_died(&mut self, _ctx: &mut ScriptCtx<'_>, _killed: ObjectGuid) {
            // upstream: CreatureGroupMemberDied.
            self.status_failed = true;
        }

        fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
            // upstream: UpdateEscortAI.
            if self.script_done || !self.status_failed {
                return;
            }
            self.fail_timer = self
                .fail_timer
                .saturating_sub(i32::try_from(diff).unwrap_or(i32::MAX));
            if self.fail_timer > 0 && !ctx.creature_group_out_of_combat() {
                return;
            }
            Self::make_quest_fail_and_clean(ctx);
            self.script_done = true;
        }
    }

    /// upstream: `npc_rigger_gizeltonAI` (a bare `ScriptedAI`) + `QuestAccept_npc_rigger_gizelton`
    /// — Rigger tells the nearest Cork who took the south escort.
    #[derive(Default)]
    pub struct RiggerGizeltonAi;

    impl CreatureScript for RiggerGizeltonAi {
        fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
            if quest != QUEST_GIZELTON_CARAVAN {
                return;
            }
            if let Some(cork) = ctx.nearest_creature(NPC_CORK_GIZELTON, CORK_SEARCH_RANGE) {
                ctx.notify_with_player(cork, EVENT_START_RIGGER_ESCORT, player);
            }
        }
    }
}

pub use gizelton::{CorkGizeltonAi, RiggerGizeltonAi};

// ───────────────────────── go_hand_of_iruxos_crystal ─────────────────────────

/// The Demon Spirit the crystal conjures. upstream: `DEMON_SPIRIT`.
const NPC_DEMON_SPIRIT: u32 = 11_876;
/// upstream: the fixed summon point in `GOHello_go_hand_of_iruxos_crystal`.
const DEMON_SPIRIT_SPAWN: (f32, f32, f32, f32) = (-346.84, 1765.13, 138.39, 5.91);
/// upstream: `TEMPSUMMON_TIMED_DESPAWN_OUT_OF_COMBAT, 15000`.
const DEMON_SPIRIT_DESPAWN_MS: u32 = 15_000;

/// `go_hand_of_iruxos_crystal` (GO 176581, a GOOBER for quest 5381 "Hand of Iruxos"): using the
/// crystal conjures a Demon Spirit that attacks the user. The gameobject's own goober quest-credit
/// is left to the engine (it runs regardless of the script's return), so this only adds the summon.
///
/// upstream: `GOHello_go_hand_of_iruxos_crystal`.
pub struct GoHandOfIruxosCrystal;

impl GoUseScript for GoHandOfIruxosCrystal {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let user = ctx.source();
        ctx.summon_at(
            NPC_DEMON_SPIRIT,
            DEMON_SPIRIT_SPAWN,
            TempSpawn::timed_or_dead(DEMON_SPIRIT_DESPAWN_MS),
            Some(user),
            None,
        );
        // The goober quest-credit fires in the engine's GOOBER path even when a use-script consumes
        // the use, so return `true` to skip the (absent) default goober spell cast. upstream: the
        // GOHello returns true after summoning.
        true
    }
}

#[cfg(test)]
mod melizza_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{FACTION_ESCORT_N_NEUTRAL_PASSIVE, MelizzaBrimbuzzleAi, QUEST_GET_ME_OUT_OF_HERE};

    /// Melizza Brimbuzzle. upstream: creature 12277 (`npc_melizza_brimbuzzle`).
    const NPC_MELIZZA: u32 = 12_277;
    /// Her template faction in this fixture.
    const TEMPLATE_FACTION: u32 = 35;

    /// When the reward lands she drops the escort faction before running off: the template faction
    /// is back for the rest of the path.
    /// upstream: `desolace.cpp` `npc_melizza_brimbuzzleAI::JustDidDialogueStep`
    /// (`QUEST_GET_ME_OUT_OF_HERE`) — `m_creature->ClearTemporaryFaction(); SetRun(true);`
    #[tokio::test]
    async fn the_reward_beat_ends_melizzas_escort_faction() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        map.add_escort_path(
            NPC_MELIZZA,
            0,
            &[
                (1, 0.0, 0.0, 0.0, 0),
                (12, 0.0, 0.0, 0.0, 0),
                (13, 50.0, 0.0, 0.0, 0),
            ],
        );
        let melizza = map.spawn_scripted(
            NPC_MELIZZA,
            Box::<MelizzaBrimbuzzleAi>::default(),
            |creature| {
                creature.faction = TEMPLATE_FACTION;
                creature.capture_entry_defaults();
            },
        );
        map.dispatch(melizza, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_GET_ME_OUT_OF_HERE);
        });
        map.dispatch(melizza, |script, ctx| script.waypoint_reached(ctx, 1));
        assert_eq!(
            map.creature(melizza).map(|c| c.faction),
            Some(FACTION_ESCORT_N_NEUTRAL_PASSIVE),
            "precondition: the escort faction is on"
        );

        // Act
        map.dispatch(melizza, |script, ctx| script.waypoint_reached(ctx, 12));
        map.update(melizza, 1_000);

        // Assert
        assert_eq!(
            map.creature(melizza).map(|c| c.faction),
            Some(TEMPLATE_FACTION)
        );
    }
}

#[cfg(test)]
mod gizelton_tests {
    use shared::ObjectGuid;
    use world_core::quests::{QuestTemplate, status};
    use world_core::world::testkit::ScriptHarness;

    use super::gizelton::{
        GIZELTON_TIMER_AFTER_FAIL, NPC_CORK_GIZELTON, PATH_ID_CORK_GIZELTON,
        PATH_ID_RIGGER_GIZELTON, POINT_NORTH_END, POINT_SOUTH_END, QUEST_BODYGUARD_TO_HIRE,
        QUEST_GIZELTON_CARAVAN, WAYPOINT_PATH_ID, WAYPOINT_PATH_POINT_AFTER_ESCORT_1,
        WAYPOINT_PATH_POINT_AFTER_ESCORT_2,
    };
    use super::{CorkGizeltonAi, RiggerGizeltonAi};

    /// Rigger Gizelton. upstream: `NPC_RIGGER_GIZELTON`.
    const NPC_RIGGER_GIZELTON: u32 = 11_626;
    /// The caravan's kodos — the two 11564 members of `spawn_group` 19019.
    const NPC_CARAVAN_KODO: u32 = 11_564;
    /// `spawn_group` 19019 "Desolace - Gizelton Caravan".
    const SPAWN_GROUP_CARAVAN: u32 = 19_019;
    /// A hostile ambusher. upstream: `NPC_KOLKAR_AMBUSHER` of the 1162501 node script.
    const NPC_KOLKAR_AMBUSHER: u32 = 12_977;

    /// The caravan's world: both escort paths, the 152-node circuit, both quests, a player holding
    /// both, and Cork, Rigger and a kodo standing as the caravan's spawn group.
    struct Caravan {
        map: ScriptHarness,
        player: ObjectGuid,
        cork: ObjectGuid,
        rigger: ObjectGuid,
        kodo: ObjectGuid,
    }

    fn caravan() -> Caravan {
        let mut map = ScriptHarness::new().with_quests([
            QuestTemplate {
                entry: QUEST_BODYGUARD_TO_HIRE,
                ..QuestTemplate::default()
            },
            QuestTemplate {
                entry: QUEST_GIZELTON_CARAVAN,
                ..QuestTemplate::default()
            },
        ]);
        let north: Vec<(u32, f32, f32, f32)> =
            (1..=POINT_NORTH_END).map(|p| (p, 0.0, 0.0, 0.0)).collect();
        let south: Vec<(u32, f32, f32, f32)> =
            (1..=POINT_SOUTH_END).map(|p| (p, 0.0, 0.0, 0.0)).collect();
        let circuit: Vec<(u32, f32, f32, f32)> = (1..=152)
            .map(|p| (p, f32::from(u16::try_from(p).unwrap_or(0)), 0.0, 0.0))
            .collect();
        map.add_waypoint_path(PATH_ID_CORK_GIZELTON, &north);
        map.add_waypoint_path(PATH_ID_RIGGER_GIZELTON, &south);
        map.add_waypoint_path(WAYPOINT_PATH_ID, &circuit);
        let player = map.spawn_player();
        map.take_quest(player, QUEST_BODYGUARD_TO_HIRE);
        map.take_quest(player, QUEST_GIZELTON_CARAVAN);
        let cork = map.spawn_scripted(NPC_CORK_GIZELTON, Box::<CorkGizeltonAi>::default(), |_| {});
        let rigger = map.spawn_scripted(
            NPC_RIGGER_GIZELTON,
            Box::<RiggerGizeltonAi>::default(),
            |c| {
                c.position.x = 3.0;
            },
        );
        let kodo = map.spawn_creature(NPC_CARAVAN_KODO, |c| c.position.x = 6.0);
        map.add_creature_spawn_group(SPAWN_GROUP_CARAVAN, 0, &[cork, rigger, kodo]);
        Caravan {
            map,
            player,
            cork,
            rigger,
            kodo,
        }
    }

    /// Bodyguard for Hire ends at node 19 of path 11625: the escorting player's group is credited,
    /// the escort ends, and Cork RUNS back onto circuit 19019 heading for its node 33.
    ///
    /// upstream: desolace.cpp `npc_cork_gizeltonAI::WaypointReached` `case 19` (:509-523)
    #[tokio::test]
    async fn the_north_escort_pays_out_and_rejoins_the_circuit_at_node_33() {
        // Arrange
        let Caravan {
            mut map,
            player,
            cork,
            ..
        } = caravan();
        map.dispatch(cork, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_BODYGUARD_TO_HIRE);
        });
        assert!(
            map.is_escorting(cork),
            "precondition: the escort is under way"
        );

        // Act
        map.dispatch(cork, |script, ctx| {
            script.waypoint_reached(ctx, POINT_NORTH_END);
        });

        // Assert
        assert_ne!(
            map.quest_status(player, QUEST_BODYGUARD_TO_HIRE),
            status::INCOMPLETE,
            "the escort credits its player"
        );
        assert!(!map.is_escorting(cork), "`End()`: the escort is over");
        let (points, last_reached) = map
            .waypoint_walk(cork)
            .expect("Cork walks the caravan circuit");
        assert_eq!(points.len(), 152, "the circuit is waypoint_path 19019");
        assert_eq!(
            last_reached,
            WAYPOINT_PATH_POINT_AFTER_ESCORT_1 - 1,
            "`SetNextWaypoint(33)`: the next node is 33"
        );
        assert!(map.runs_by_default(cork), "`SetWalk(false)`");
    }

    /// Rigger's quest-accept hands the player to Cork, who walks the SOUTH path 11626: node 19 of
    /// it is just a node, node 21 credits Gizelton Caravan and resumes the circuit at node 100.
    ///
    /// upstream: desolace.cpp `QuestAccept_npc_rigger_gizelton` → `StartRiggerEscort`, and
    /// `WaypointReached` `case 21` (:525-541)
    #[tokio::test]
    async fn riggers_quest_runs_the_south_escort_on_cork() {
        // Arrange
        let Caravan {
            mut map,
            player,
            cork,
            rigger,
            ..
        } = caravan();

        // Act
        map.dispatch(rigger, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_GIZELTON_CARAVAN);
        });
        map.dispatch(cork, |script, ctx| {
            script.waypoint_reached(ctx, POINT_NORTH_END);
        });
        let escorting_after_19 = map.is_escorting(cork);
        map.dispatch(cork, |script, ctx| {
            script.waypoint_reached(ctx, POINT_SOUTH_END);
        });

        // Assert
        assert!(escorting_after_19, "node 19 does not end the south escort");
        assert_ne!(
            map.quest_status(player, QUEST_GIZELTON_CARAVAN),
            status::INCOMPLETE,
            "the south run credits its player"
        );
        assert_eq!(
            map.quest_status(player, QUEST_BODYGUARD_TO_HIRE),
            status::INCOMPLETE,
            "the north quest is not paid by the south run"
        );
        let (_, last_reached) = map.waypoint_walk(cork).expect("back on the circuit");
        assert_eq!(last_reached, WAYPOINT_PATH_POINT_AFTER_ESCORT_2 - 1);
    }

    /// A caravan member's death arms the fail; once the whole group is out of combat the escorting
    /// player's group fails BOTH quests and the caravan despawns.
    ///
    /// upstream: desolace.cpp `npc_cork_gizeltonAI::CreatureGroupMemberDied` +
    /// `UpdateEscortAI` → `MakeQuestFailAndClean` (:450-497)
    #[tokio::test]
    async fn a_dead_caravan_member_fails_the_run_once_the_fight_is_over() {
        // Arrange
        let Caravan {
            mut map,
            player,
            cork,
            rigger,
            kodo,
        } = caravan();
        map.dispatch(cork, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_BODYGUARD_TO_HIRE);
        });

        // Act
        map.kill(kodo, player);
        map.update(cork, 1_000);

        // Assert
        assert_eq!(
            map.quest_status(player, QUEST_BODYGUARD_TO_HIRE),
            status::FAILED
        );
        assert_eq!(
            map.quest_status(player, QUEST_GIZELTON_CARAVAN),
            status::FAILED
        );
        assert!(map.creature(cork).is_none(), "Cork despawns with the group");
        assert!(
            map.creature(rigger).is_none(),
            "Rigger despawns with the group"
        );
    }

    /// While a living member still fights, the fail waits — up to `GIZELTON_TIMER_AFTER_FAIL`,
    /// after which it fires anyway.
    ///
    /// upstream: desolace.cpp `UpdateEscortAI` — `if (FailTimer > 0 &&
    /// !GetCreatureGroup()->IsOutOfCombat()) return;`
    #[tokio::test]
    async fn the_fail_waits_out_a_fight_for_at_most_a_minute() {
        // Arrange
        let Caravan {
            mut map,
            player,
            cork,
            rigger,
            kodo,
        } = caravan();
        map.dispatch(cork, |script, ctx| {
            script.on_quest_accept(ctx, player, QUEST_BODYGUARD_TO_HIRE);
        });
        let ambusher = map.spawn_creature(NPC_KOLKAR_AMBUSHER, |c| c.position.x = 4.0);
        map.engage(rigger, ambusher);
        map.kill(kodo, player);
        let tick = u32::try_from(GIZELTON_TIMER_AFTER_FAIL / 2).unwrap_or(0);

        // Act
        map.update(cork, tick);
        let held = map.quest_status(player, QUEST_BODYGUARD_TO_HIRE);
        map.update(cork, tick);

        // Assert
        assert_eq!(held, status::INCOMPLETE, "Rigger is still fighting");
        assert_eq!(
            map.quest_status(player, QUEST_BODYGUARD_TO_HIRE),
            status::FAILED,
            "the minute is up"
        );
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it has something to land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw a cast start since the last read (draining its queue).
    fn announced(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
    }

    /// A tamed kodo's despawn buff is an untriggered cast.
    /// upstream: `desolace.cpp` `KodoKombobulator` (`target->CastSpell(nullptr,
    /// SPELL_KODO_KOMBO_DESPAWN_BUFF, TRIGGERED_NONE)`)
    #[tokio::test]
    async fn the_kodo_kombo_despawn_buff_is_untriggered() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_KODO_KOMBO_DESPAWN_BUFF)]);
        let player = map.spawn_player();
        let kodo = map.spawn_creature(4_700, |_| {});
        let _ = map.sent_opcodes(player);

        KodoKombobulator.on_effect(&mut map.ctx(kodo), player);

        assert!(announced(&mut map, player));
    }
}
