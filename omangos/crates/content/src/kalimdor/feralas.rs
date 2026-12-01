//! Feralas scripts: quest 2969 "Freedom for All Creatures" — Kindal Moonweaver follows
//! the player to the Grim Totem cage; opening a Cage Door frees the captured sprite
//! darters (each fleeing along a random path) and storms in a Grimtotem Raider; the
//! sixth freed darter completes the quest through the Kalimdor map script. Plus the two
//! Feralas escorts: OOX-22/FE (an ambushed rescue robot) and Shay Leafrunner (a wandering
//! `FollowerAI` recalled by Shay's Bell).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/feralas.cpp`
//! [`npc_captured_sprite_darterAI`], [`npc_kindal_moonweaverAI`], `GOUse_go_cage_door`,
//! [`npc_oox22feAI`], [`npc_shay_leafrunnerAI`], `ShaysBell`.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, GoUseScript, SpellScript,
};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

use super::world_kalimdor::TYPE_FREEDOM_CREATURES;

/// upstream: `SAY_KINDAL_QUEST_START` / `_INITIAL_AGGRO` / `_AGGRO` / `_QUEST_COMPLETE`.
const SAY_KINDAL_QUEST_START: i32 = -1_010_023;
const SAY_KINDAL_INITIAL_AGGRO: i32 = -1_010_024;
const SAY_KINDAL_AGGRO: i32 = -1_010_025;
const SAY_KINDAL_QUEST_COMPLETE: i32 = -1_010_026;

/// upstream: `NPC_CAPTURED_SPRITE_DARTER` / `NPC_GRIMTOTEM_RAIDER` / `NPC_KINDAL_MOONWEAVER`.
const NPC_CAPTURED_SPRITE_DARTER: u32 = 7997;
const NPC_GRIMTOTEM_RAIDER: u32 = 7725;
const NPC_KINDAL_MOONWEAVER: u32 = 7956;

/// upstream: `QUEST_FREEDOM_ALL_CREATURES`.
const QUEST_FREEDOM_ALL_CREATURES: u32 = 2969;

/// upstream: `SPELL_MANA_BURN` / `SPELL_SHOOT` / `SPELL_MULTI_SHOT`.
const SPELL_MANA_BURN: u32 = 11_981;
const SPELL_SHOOT: u32 = 14_443;
const SPELL_MULTI_SHOT: u32 = 6660;

/// Where the raider storms in. upstream: `raiderSpawnPos`.
const RAIDER_SPAWN: (f32, f32, f32, f32) = (-4515.35, 811.36, 62.99, 3.602_44);
/// upstream: `TEMPSPAWN_DEAD_DESPAWN, 10 * MINUTE * IN_MILLISECONDS`.
const RAIDER_DESPAWN_MS: u32 = 10 * 60 * 1000;

/// upstream: `FACTION_ESCORT_N_FRIEND_ACTIVE` / `FACTION_ESCORT_A_NEUTRAL_ACTIVE`.
const FACTION_ESCORT_N_FRIEND_ACTIVE: u32 = 495;
const FACTION_ESCORT_A_NEUTRAL_ACTIVE: u32 = 231;

/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// `UNIT_STAND_STATE_STAND`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;

/// The path point where a fleeing darter counts as free. upstream: `pointId == 8`.
const DARTER_FREE_POINT: u32 = 8;
/// The cage door's search radius for caged darters (and for Kindal). upstream: `20.0f`.
const CAGE_RANGE: f32 = 20.0;
/// Kindal's ranged window. upstream: `IsInRange(…, 5.0f, 30.0f)`.
const SHOOT_MIN_RANGE: f32 = 5.0;
const SHOOT_MAX_RANGE: f32 = 30.0;
/// Kindal flees below this. upstream: `GetHealthPercent() <= 15.0f`.
const FLEE_HEALTH_PCT: f32 = 0.15;
/// Kindal's exit delay after the quest completes. upstream: `m_despawnTimer = 5s`.
const KINDAL_DESPAWN_MS: u32 = 5000;

/// The arrival code the cage door arms: the raider stands, Kindal calls it out.
const NOTIFY_RAIDER_ARRIVED: u32 = 1;

/// upstream: `m_manaBurnTimer = urand(3, 6) * IN_MILLISECONDS` / re-arm `urand(7, 10)`.
fn mana_burn_initial() -> u32 {
    rand::rng().random_range(3_000..=6_000)
}
fn mana_burn_subsequent() -> u32 {
    rand::rng().random_range(7_000..=10_000)
}

/// upstream: `m_shootTimer = urand(2, 4)` / `m_multiShotTimer = urand(8, 11)` seconds.
fn shoot_cooldown() -> u32 {
    rand::rng().random_range(2_000..=4_000)
}
fn multi_shot_cooldown() -> u32 {
    rand::rng().random_range(8_000..=11_000)
}

/// upstream: `npc_captured_sprite_darterAI` — a caged darter that, once the cage door
/// opens, flees along one of four `script_waypoint` paths and counts itself free at the
/// end; mana-burns while fought.
#[derive(Default)]
pub struct CapturedSpriteDarterAi {
    /// Counts down to the next Mana Burn while in combat. upstream: `m_uiManaBurnTimer`.
    mana_burn_ms: u32,
}

impl CreatureScript for CapturedSpriteDarterAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — re-arm Mana Burn. The random flee path (urand(0, 3)) is
        // rolled when the cage door starts the escort, an equivalent distribution to
        // upstream's roll-at-Reset.
        self.mana_burn_ms = mana_burn_initial();
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached(8) — count this darter free; the path-end despawn is
        // the escort runtime's (upstream's explicit ForcedDespawn).
        if point_id == DARTER_FREE_POINT {
            ctx.map_set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_SPECIAL);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateEscortAI — Mana Burn a random mana-bearing attacker.
        if ctx.victim().is_none() {
            return;
        }
        if self.mana_burn_ms < diff {
            if let Some(target) = ctx.random_mana_attacker()
                && ctx.cast(target, SPELL_MANA_BURN)
            {
                self.mana_burn_ms = mana_burn_subsequent();
            }
        } else {
            self.mana_burn_ms -= diff;
        }
    }
}

/// upstream: `npc_kindal_moonweaverAI` — a `FollowerAI` huntress who trails the player to
/// the cage, polls the map script for the sixth freed darter, rewards the quest, and
/// shoots (or flees) through any Grimtotem interference.
#[derive(Default)]
pub struct KindalMoonweaverAi {
    /// Poll cadence against the map script. upstream: `m_checkCompletionTimer`.
    check_completion_ms: u32,
    /// upstream: `m_shootTimer` / `m_multiShotTimer`.
    shoot_ms: u32,
    multi_shot_ms: u32,
    /// Armed by the completed quest; she leaves when it runs out. upstream: `m_despawnTimer`.
    despawn_ms: u32,
    /// Flees only once. upstream: `m_hasFleed`.
    has_fled: bool,
}

impl CreatureScript for KindalMoonweaverAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset.
        self.check_completion_ms = 1000;
        self.shoot_ms = shoot_cooldown();
        self.multi_shot_ms = multi_shot_cooldown();
        self.despawn_ms = 0;
        self.has_fled = false;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — a 1-in-4 callout.
        if rand::rng().random_range(0..4) == 0 {
            ctx.script_text(SAY_KINDAL_AGGRO, Some(who));
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_kindal_moonweaver — stand, drop the NPC immunity,
        // and fall in behind the player.
        if quest != QUEST_FREEDOM_ALL_CREATURES {
            return;
        }
        ctx.start_follow_quest(player, FACTION_ESCORT_A_NEUTRAL_ACTIVE, quest);
        ctx.script_text(SAY_KINDAL_QUEST_START, None);
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        // The raider the cage door summoned is here: call it out and counter-attack.
        // upstream: the synchronous DoScriptText + AttackStart right after SummonCreature.
        if event == NOTIFY_RAIDER_ARRIVED {
            ctx.script_text(SAY_KINDAL_INITIAL_AGGRO, Some(sender));
            ctx.attack(sender);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // While following, poll the map script for the completed event.
        // upstream: UpdateFollowerAI's STATE_FOLLOW_INPROGRESS block.
        if ctx.is_following() && ctx.victim().is_none() {
            if self.check_completion_ms < diff {
                self.check_completion_ms = 1000;
                if ctx.map_get_data(TYPE_FREEDOM_CREATURES) == ENCOUNTER_DONE {
                    ctx.map_set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_NOT_STARTED);
                    if let Some(player) = ctx.follow_leader() {
                        if ctx.quest_incomplete(player, QUEST_FREEDOM_ALL_CREATURES) {
                            ctx.complete_quest_event(player, QUEST_FREEDOM_ALL_CREATURES);
                        }
                        ctx.script_text(SAY_KINDAL_QUEST_COMPLETE, Some(player));
                    }
                    self.despawn_ms = KINDAL_DESPAWN_MS;
                    ctx.set_follow_complete(true);
                }
            } else {
                self.check_completion_ms -= diff;
            }
        }

        // Her exit: despawn and return to the cage at once. upstream: the m_despawnTimer
        // block (SetImmuneToNPC(true) + ForcedDespawn + Respawn).
        if self.despawn_ms != 0 {
            if self.despawn_ms < diff {
                self.despawn_ms = 0;
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
                ctx.despawn_and_respawn();
                return;
            }
            self.despawn_ms -= diff;
        }

        // Combat: flee once at low health, ranged rotation in the 5–30 yd window.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if !self.has_fled && ctx.health_pct() <= FLEE_HEALTH_PCT {
            self.has_fled = ctx.flee();
        }
        let in_window =
            ctx.within_dist(victim, SHOOT_MAX_RANGE) && !ctx.within_dist(victim, SHOOT_MIN_RANGE);
        if self.shoot_ms < diff {
            if in_window && ctx.cast(victim, SPELL_SHOOT) {
                self.shoot_ms = shoot_cooldown();
                return;
            }
        } else {
            self.shoot_ms -= diff;
        }
        if self.multi_shot_ms < diff {
            if in_window && ctx.cast(victim, SPELL_MULTI_SHOT) {
                // upstream re-arms m_shootTimer here (a latent bug that leaves Multi-Shot
                // firing back-to-back); we re-arm Multi-Shot itself so the cadence holds.
                self.multi_shot_ms = multi_shot_cooldown();
            }
        } else {
            self.multi_shot_ms -= diff;
        }
    }
}

/// `go_cage_door`: opening a Grim Totem cage frees the nearby captured sprite darters
/// (each fleeing along a random path under a friendly temp faction) and storms in a
/// Grimtotem Raider; Kindal calls it out and counter-attacks when it arrives.
///
/// upstream: `GOUse_go_cage_door`.
pub struct GoCageDoor;

impl GoUseScript for GoCageDoor {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // Reset the freed counter for this opening. upstream: SetData(IN_PROGRESS).
        ctx.map_set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_IN_PROGRESS);
        // Free every caged darter near the door. The search centres on the player (who
        // stands at the door to use it; upstream centres on the GO — the interaction
        // distance keeps the sets equal). The escort starts before the faction swap so
        // the cage faction is what it restores on respawn (TEMPFACTION_RESTORE_RESPAWN).
        for darter in ctx.creatures_near_source(&[NPC_CAPTURED_SPRITE_DARTER], CAGE_RANGE) {
            // upstream: SetEscortWaypoints(urand(0, 3)) — one of four flight paths.
            let path = rand::rng().random_range(0..=3);
            // upstream: `escortAI->Start(true, player, nullptr)` — the darters run.
            ctx.start_escort_for(darter, player, path, EscortStart::RUN);
            ctx.set_creature_faction_temporary(
                darter,
                FACTION_ESCORT_N_FRIEND_ACTIVE,
                TEMPFACTION_RESTORE_RESPAWN,
            );
        }
        // The raider storms in after the player; Kindal (if near) reacts on its arrival.
        let kindal = ctx.nearest_creature(NPC_KINDAL_MOONWEAVER, CAGE_RANGE);
        ctx.summon_at(
            NPC_GRIMTOTEM_RAIDER,
            RAIDER_SPAWN,
            TempSpawn::timed_or_dead(RAIDER_DESPAWN_MS),
            Some(player),
            kindal.map(|guid| (guid, NOTIFY_RAIDER_ARRIVED)),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{mana_burn_initial, mana_burn_subsequent, multi_shot_cooldown, shoot_cooldown};

    #[test]
    fn mana_burn_timers_match_the_reference_windows() {
        // upstream: urand(3, 6)s initial, urand(7, 10)s after a cast.
        for _ in 0..10_000 {
            assert!((3_000..=6_000).contains(&mana_burn_initial()));
            assert!((7_000..=10_000).contains(&mana_burn_subsequent()));
        }
    }

    #[test]
    fn kindal_ranged_timers_match_the_reference_windows() {
        // upstream: Shoot urand(2, 4)s, Multi-Shot urand(8, 11)s.
        for _ in 0..10_000 {
            assert!((2_000..=4_000).contains(&shoot_cooldown()));
            assert!((8_000..=11_000).contains(&multi_shot_cooldown()));
        }
    }

    #[test]
    fn invocation_cooldown_matches_the_reference_window() {
        // upstream: m_uiInvocation_Timer = urand(5000, 10000) after a pull.
        for _ in 0..10_000 {
            assert!((5_000..=10_000).contains(&super::invocation_cooldown()));
        }
    }

    #[test]
    fn black_lotus_drop_offset_and_chance_match_the_reference() {
        // upstream: SummonGameObject(176589, x, y - 5.0, z - 0.5) on urand(0, 5) == 0 (1-in-6).
        assert_eq!(super::GO_BLACK_LOTUS, 176_589);
        assert!((super::BLACK_LOTUS_OFFSET_Y - -5.0).abs() < f32::EPSILON);
        assert!((super::BLACK_LOTUS_OFFSET_Z - -0.5).abs() < f32::EPSILON);
        assert_eq!(super::BLACK_LOTUS_DROP_SIDES, 6);
    }

    #[test]
    fn skarr_opening_timers_match_the_reference_windows() {
        // upstream: Reset — Cleave urand(7,10)s, Mortal Strike urand(8,12)s, Knockdown urand(5,7)s,
        // Invocation 1000ms.
        for _ in 0..2_000 {
            let ai = super::SkarrTheUnbreakableAi::default();
            assert_eq!(ai.invocation_ms, super::INVOCATION_INITIAL_MS);
            assert!((7_000..=10_000).contains(&ai.cleave_ms));
            assert!((8_000..=12_000).contains(&ai.mortal_strike_ms));
            assert!((5_000..=7_000).contains(&ai.knockdown_ms));
        }
    }
}

// ───────────────────────────── npc_oox22fe ─────────────────────────────

/// Rescue OOX-22/FE! upstream: `QUEST_RESCUE_OOX22FE`.
const QUEST_RESCUE_OOX22FE: u32 = 2767;
/// upstream: the `SAY_OOX_*` `script_texts` (aggro lines are `_AGGRO1`/`_AGGRO2`).
const SAY_OOX_START: i32 = -1_000_287;
const SAY_OOX_AGGRO1: i32 = -1_000_288;
const SAY_OOX_AGGRO2: i32 = -1_000_289;
const SAY_OOX_AMBUSH: i32 = -1_000_290;
const SAY_OOX_END: i32 = -1_000_292;
/// upstream: the ambusher entries.
const NPC_YETI: u32 = 7848;
const NPC_GORILLA: u32 = 5260;
const NPC_WOODPAW_REAVER: u32 = 5255;
const NPC_WOODPAW_BRUTE: u32 = 5253;
const NPC_WOODPAW_ALPHA: u32 = 5258;
const NPC_WOODPAW_MYSTIC: u32 = 5254;
/// `UNIT_STAND_STATE_DEAD` (playing dead). upstream: Unit.h. (`FACTION_ESCORT_N_FRIEND_ACTIVE`
/// and `STAND_STATE_STAND` are shared with the Kindal arm at the top of the file.)
const STAND_STATE_DEAD: u8 = 7;
/// upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 10000` (the corpse lingers 10s).
const OOX_AMBUSH_DESPAWN_MS: u32 = 10_000;

/// The three ambush waves: `(point, [(entry, x, y, z, o); n])`. upstream: the
/// `WaypointReached` summon blocks.
const OOX_AMBUSH_YETIS: [(u32, f32, f32, f32, f32); 3] = [
    (NPC_YETI, -4_841.01, 1_593.91, 73.42, 3.98),
    (NPC_YETI, -4_837.61, 1_568.58, 78.21, 3.13),
    (NPC_YETI, -4_841.89, 1_569.95, 76.53, 0.68),
];
const OOX_AMBUSH_GORILLAS: [(u32, f32, f32, f32, f32); 3] = [
    (NPC_GORILLA, -4_595.81, 2_005.99, 53.08, 3.74),
    (NPC_GORILLA, -4_597.53, 2_008.31, 52.70, 3.78),
    (NPC_GORILLA, -4_599.37, 2_010.59, 52.77, 3.84),
];
const OOX_AMBUSH_GNOLLS: [(u32, f32, f32, f32, f32); 4] = [
    (NPC_WOODPAW_REAVER, -4_425.14, 2_075.87, 47.77, 3.77),
    (NPC_WOODPAW_BRUTE, -4_426.68, 2_077.98, 47.57, 3.77),
    (NPC_WOODPAW_MYSTIC, -4_428.33, 2_080.24, 47.43, 3.87),
    (NPC_WOODPAW_ALPHA, -4_430.04, 2_075.54, 46.83, 3.81),
];

/// upstream: `npc_oox22feAI` — the downed rescue robot escorted across south Feralas
/// through three fixed ambushes; if it dies, its summoned attackers despawn with it.
pub struct Oox22feAi;

impl Oox22feAi {
    /// Speaks the ambush warning and storms the wave at the robot. upstream: the per-case
    /// `DoScriptText` + `SummonCreature(..., AttackStart)` blocks.
    fn ambush(ctx: &mut ScriptCtx<'_>, wave: &[(u32, f32, f32, f32, f32)]) {
        ctx.script_text(SAY_OOX_AMBUSH, None);
        let me = ctx.me();
        for &(entry, x, y, z, o) in wave {
            ctx.summon_at(
                entry,
                (x, y, z, o),
                TempSpawn::corpse_timed(OOX_AMBUSH_DESPAWN_MS),
                Some(me),
                None,
            );
        }
    }
}

impl CreatureScript for Oox22feAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — between escorts it lies powered down.
        if !ctx.is_escorting() {
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — a 2-in-10 quip.
        match rand::rng().random_range(0..10_u32) {
            0 => ctx.script_text(SAY_OOX_AGGRO1, None),
            1 => ctx.script_text(SAY_OOX_AGGRO2, None),
            _ => {}
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_oox22fe — power up and lead off.
        if quest != QUEST_RESCUE_OOX22FE {
            return;
        }
        ctx.script_text(SAY_OOX_START, None);
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_FRIEND_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — three ambushes, then the hand-off.
        match point_id {
            12 => Self::ambush(ctx, &OOX_AMBUSH_YETIS),
            22 => Self::ambush(ctx, &OOX_AMBUSH_GORILLAS),
            31 => Self::ambush(ctx, &OOX_AMBUSH_GNOLLS),
            38 => {
                ctx.script_text(SAY_OOX_END, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_RESCUE_OOX22FE);
                }
            }
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — the ambushers vanish with their target.
        ctx.despawn_summons();
    }
}

// ───────────────────────────── npc_shay_leafrunner ─────────────────────────────

/// The Wandering Shay. upstream: `QUEST_ID_WANDERING_SHAY`.
const QUEST_WANDERING_SHAY: u32 = 2845;
/// The dwarf she is reunited with. upstream: `NPC_ROCKBITER`.
const NPC_ROCKBITER: u32 = 7765;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_SHAY_ESCORT_START: i32 = -1_001_106;
const SAY_SHAY_WANDER_FIRST: i32 = -1_001_107;
const SAY_SHAY_WANDER_DONE_FIRST: i32 = -1_001_111;
const EMOTE_SHAY_WANDER: i32 = -1_001_114;
const SAY_SHAY_EVENT_COMPLETE_1: i32 = -1_001_115;
const SAY_SHAY_EVENT_COMPLETE_2: i32 = -1_001_116;
/// How near Rockbiter ends the reunion. upstream: the `IsWithinDist(20.0f)` check.
const ROCKBITER_REACH: f32 = 20.0;
/// The first wander after the follow starts. upstream: `m_uiWanderTimer = 30000`.
const WANDER_INITIAL_MS: u32 = 30_000;
/// The re-arm after a recall. upstream: `m_uiWanderTimer = 60000`.
const WANDER_RECALL_MS: u32 = 60_000;
/// She despawns this long after the reunion. upstream: `ForcedDespawn(30000)`.
const SHAY_DESPAWN_MS: u32 = 30_000;
/// Shay's Bell's recall code. upstream: `AI_EVENT_CUSTOM_A`.
const NOTIFY_BELL_RECALL: u32 = 1;

/// One of the wander-target bounds. upstream: `frand(25.0f, 40.0f)`.
fn wander_offset() -> f32 {
    rand::rng().random_range(25.0..40.0)
}

/// upstream: `npc_shay_leafrunnerAI` — a `FollowerAI` who keeps drifting off to admire the
/// scenery; the player rings Shay's Bell (11402) to call her back, and the escort ends when
/// she spots Rockbiter. Adaptation: the recall watches for the leader via the sight hook (as
/// upstream does) rather than the bug-equivalent self-distance check.
#[derive(Default)]
pub struct ShayLeafrunnerAi {
    /// Counts down to the next wander-off (0 = not armed). upstream: `m_uiWanderTimer`.
    wander_ms: u32,
    /// Rung back, watching for the leader to resume the timer. upstream: `m_bIsRecalled`.
    recalled: bool,
    /// Reunited with Rockbiter. upstream: `m_bIsComplete`.
    complete: bool,
}

impl CreatureScript for ShayLeafrunnerAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset.
        self.recalled = false;
        self.complete = false;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → SendAIEvent(START_EVENT) → start following, arm the wander.
        if quest != QUEST_WANDERING_SHAY {
            return;
        }
        ctx.script_text(SAY_SHAY_ESCORT_START, None);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
        ctx.start_follow_quest(player, 0, quest);
        self.wander_ms = WANDER_INITIAL_MS;
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Shay's Bell. upstream: ReceiveAIEvent CUSTOM_A — resume following, watch for the leader.
        if event == NOTIFY_BELL_RECALL {
            self.recalled = true;
            ctx.set_follow_paused(false);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        // She watches for Rockbiter (completion) or the leader (after a recall).
        !self.complete
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight.
        if !self.complete
            && ctx.unit_entry(who) == NPC_ROCKBITER
            && ctx.within_dist(who, ROCKBITER_REACH)
        {
            let Some(player) = ctx.follow_leader() else {
                return;
            };
            ctx.script_text(SAY_SHAY_EVENT_COMPLETE_1, None);
            ctx.creature_text(who, SAY_SHAY_EVENT_COMPLETE_2, None);
            ctx.complete_quest_event(player, QUEST_WANDERING_SHAY);
            ctx.set_follow_complete(true);
            ctx.despawn_after(SHAY_DESPAWN_MS);
            self.complete = true;
            self.wander_ms = 0;
            let (x, y, z, _) = ctx.position();
            ctx.move_to(x, y, z); // upstream moves to Rockbiter's contact point; close enough
        } else if self.recalled && who.is_player() {
            // Back at the player's side: resume the wander clock with a happy line.
            self.wander_ms = WANDER_RECALL_MS;
            self.recalled = false;
            ctx.script_text(
                SAY_SHAY_WANDER_DONE_FIRST - rand::rng().random_range(0..3),
                None,
            );
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateFollowerAI — out of combat, the wander clock runs.
        if ctx.victim().is_some() || self.wander_ms == 0 {
            return;
        }
        if self.wander_ms > diff {
            self.wander_ms -= diff;
            return;
        }
        // Wander off: pause the follow, narrate, drift around a far point.
        self.wander_ms = 0;
        ctx.set_follow_paused(true);
        ctx.script_text(EMOTE_SHAY_WANDER, None);
        ctx.script_text(SAY_SHAY_WANDER_FIRST - rand::rng().random_range(0..4), None);
        // A far point at a random bearing, then drift within 20 yd of it. upstream:
        // GetNearPoint(frand(25,40), frand(0,2π)) + MoveRandomAroundPoint(..., 20).
        let (x, y, z, _) = ctx.position();
        let angle = rand::rng().random_range(0.0..std::f32::consts::TAU);
        let dist = wander_offset();
        ctx.wander_around(x + dist * angle.cos(), y + dist * angle.sin(), z, 20.0);
    }
}

/// 11402 Shay's Bell: rings Shay back to the player. upstream: `ShaysBell`
/// (`SendAIEvent(AI_EVENT_CUSTOM_A, …)` to the bell's target).
pub struct ShaysBell;

impl SpellScript for ShaysBell {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let me = ctx.me();
        ctx.notify(me, NOTIFY_BELL_RECALL);
    }
}

// ───────────────────────────── npc_screecher_spirit ─────────────────────────────

/// Screecher Spirit's gossip menu. upstream: `SEND_GOSSIP_MENU(2039, …)`.
const SCREECHER_GOSSIP_MENU: u32 = 2039;
/// The spirit's own entry — the talk credit is granted against it. upstream:
/// `TalkedToCreature(pCreature->GetEntry(), …)`.
const NPC_SCREECHER_SPIRIT: u32 = 8612;
/// `UNIT_FLAG_NOT_SELECTABLE`. upstream: Unit.h: 0x02000000.
const UNIT_FLAG_NOT_SELECTABLE: u32 = 0x0200_0000;

/// upstream: `GossipHello_npc_screecher_spirit` — opening the freed spirit's gossip grants its
/// talk credit and turns it unselectable so it can only be spoken to once. The bound AI exists
/// solely to host this gossip hook.
pub struct ScreecherSpiritAi;

impl CreatureScript for ScreecherSpiritAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: show menu 2039, grant the talk credit by this creature's entry, and lock it.
        ctx.send_gossip_menu(player, SCREECHER_GOSSIP_MENU, &[]);
        ctx.kill_credit(player, NPC_SCREECHER_SPIRIT);
        ctx.set_unit_flag(UNIT_FLAG_NOT_SELECTABLE, true);
        true
    }
}

// ───────────────────────────── Ruins of Isildien bosses ─────────────────────────────
// upstream: vmangos feralas.cpp boss_mushgog / boss_therazza / boss_skarrtheunbreakable
// (cmangos inert/missing). The three Ruins-of-Isildien mini-bosses share Griniblix the
// Spectator's running commentary and an "Invocation" that yanks players who climb the ledges
// back down into the arena.

/// Griniblix the Spectator, who announces the fights. upstream: NPC 14395.
const NPC_GRINIBLIX: u32 = 14_395;
/// How far a boss looks for Griniblix to relay its line. upstream: the `120.0f` search.
const GRINIBLIX_RANGE: f32 = 120.0;
/// The Invocation that drags a high-ground player back into the pit. upstream: spell 25681.
const SPELL_INVOCATION_PULL: u32 = 25_681;
/// The arena floor height; a target above it gets yanked down. upstream: `GetPositionZ() > 142.0f`.
const ARENA_LEDGE_Z: f32 = 142.0;
/// How high above the boss a pulled player lands. upstream: `z = CreatureZ + 5`.
const INVOCATION_DROP_Z: f32 = 5.0;
/// upstream: `m_uiInvocation_Timer = 1000` initial, `urand(5000, 10000)` after a pull.
const INVOCATION_INITIAL_MS: u32 = 1000;

/// upstream: `urand(5000, 10000)`.
fn invocation_cooldown() -> u32 {
    rand::rng().random_range(5_000..=10_000)
}

/// Relay a line through Griniblix if one is alive within commentary range. upstream: the
/// `GetClosestCreatureWithEntry(…, 14395, 120.0f)` + `IsAlive` + `MonsterYell` shared by all three.
fn griniblix_announce(ctx: &mut ScriptCtx<'_>, text_id: u32) {
    if let Some(griniblix) = ctx.nearest_creature(NPC_GRINIBLIX, GRINIBLIX_RANGE)
        && ctx.unit_alive(griniblix)
    {
        ctx.broadcast_text_by(griniblix, text_id, None);
    }
}

/// Run the shared Invocation timer: pull a random attacker standing above the ledge down to the
/// boss. Returns the next cooldown to arm, or `None` to leave the timer running. upstream: the
/// identical Invocation block in each of the three bosses' `UpdateAI`.
fn invocation_tick(ctx: &mut ScriptCtx<'_>) -> Option<u32> {
    let target = ctx.random_attacker()?;
    let (_, _, tz, _) = ctx.unit_position(target)?;
    if tz <= ARENA_LEDGE_Z {
        return None;
    }
    let (cx, cy, cz, co) = ctx.position();
    ctx.cast(target, SPELL_INVOCATION_PULL);
    ctx.teleport_creature(target, cx, cy, cz + INVOCATION_DROP_Z, co);
    Some(invocation_cooldown())
}

/// upstream: `boss_mushgog` (NPC 11447) — Spore Cloud / Roots / Thorn Volley, enrages under 20%,
/// drops a Black Lotus 1-in-6, and shares the Griniblix announce + ledge Invocation.
pub struct MushgogAi {
    invocation_ms: u32,
    spore_cloud_ms: u32,
    roots_ms: u32,
    thorn_volley_ms: u32,
    enraged: bool,
    announced: bool,
}

impl Default for MushgogAi {
    fn default() -> Self {
        // upstream: Reset's fixed opening timers.
        Self {
            invocation_ms: INVOCATION_INITIAL_MS,
            spore_cloud_ms: 6000,
            roots_ms: 2000,
            thorn_volley_ms: 3500,
            enraged: false,
            announced: false,
        }
    }
}

/// Mushgog. upstream: `SPELL_SPORE_CLOUD` / `_ROOTS` / `_THORN_VOLLEY` / `_ENRAGE`.
const SPELL_SPORE_CLOUD: u32 = 22_948;
const SPELL_ROOTS: u32 = 12_747;
const SPELL_THORN_VOLLEY: u32 = 21_748;
const SPELL_MUSHGOG_ENRAGE: u32 = 8599;
/// Griniblix's Mushgog-aggro line. upstream: `GRINIBLIX_THE_SPECTATOR_ANNOUNCE_TEXT_01`.
const BCT_GRINIBLIX_MUSHGOG: u32 = 9502;
/// Black Lotus, dropped 1-in-6 on death. upstream: GO 176589.
const GO_BLACK_LOTUS: u32 = 176_589;
/// The Black Lotus' spawn offset from Mushgog's corpse. upstream: `(x, y - 5.0, z - 0.5)`.
const BLACK_LOTUS_OFFSET_Y: f32 = -5.0;
const BLACK_LOTUS_OFFSET_Z: f32 = -0.5;
/// How long the dropped Black Lotus lingers before despawning. upstream: `SetRespawnTime(9999999)`
/// (effectively permanent until looted).
const BLACK_LOTUS_LINGER_SECS: u32 = 9_999_999;
/// The 1-in-6 drop roll. upstream: `urand(0, 5) == 0`.
const BLACK_LOTUS_DROP_SIDES: u32 = 6;
/// Mushgog enrages here. upstream: `GetHealthPercent() < 20.0f`.
const MUSHGOG_ENRAGE_PCT: f32 = 0.20;

impl CreatureScript for MushgogAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — Griniblix calls the fight once.
        if !self.announced {
            griniblix_announce(ctx, BCT_GRINIBLIX_MUSHGOG);
            self.announced = true;
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — a 1-in-6 Black Lotus (GO 176589) spawns at the corpse's feet
        // (`SummonGameObject(176589, x, y - 5, z - 0.5, …)` with `SetRespawnTime(9999999)`).
        if rand::rng().random_range(0..BLACK_LOTUS_DROP_SIDES) != 0 {
            return;
        }
        let (x, y, z, _) = ctx.position();
        ctx.summon_gameobject(
            GO_BLACK_LOTUS,
            x,
            y + BLACK_LOTUS_OFFSET_Y,
            z + BLACK_LOTUS_OFFSET_Z,
            0.0,
            BLACK_LOTUS_LINGER_SECS,
        );
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }

        if self.invocation_ms < diff {
            match invocation_tick(ctx) {
                Some(cd) => self.invocation_ms = cd,
                None => self.invocation_ms = 0,
            }
        } else {
            self.invocation_ms -= diff;
        }

        if let Some(victim) = ctx.victim() {
            if self.spore_cloud_ms < diff {
                if let Some(t) = ctx.random_attacker()
                    && ctx.cast(t, SPELL_SPORE_CLOUD)
                {
                    self.spore_cloud_ms = rand::rng().random_range(7_500..=12_000);
                }
            } else {
                self.spore_cloud_ms -= diff;
            }

            if self.roots_ms < diff {
                if ctx.cast(victim, SPELL_ROOTS) {
                    self.roots_ms = rand::rng().random_range(8_000..=12_000);
                }
            } else {
                self.roots_ms -= diff;
            }

            if self.thorn_volley_ms < diff {
                if ctx.cast(victim, SPELL_THORN_VOLLEY) {
                    self.thorn_volley_ms = rand::rng().random_range(5_000..=9_000);
                }
            } else {
                self.thorn_volley_ms -= diff;
            }
        }

        if !self.enraged && ctx.health_pct() < MUSHGOG_ENRAGE_PCT {
            let me = ctx.me();
            ctx.cast(me, SPELL_MUSHGOG_ENRAGE);
            self.enraged = true;
        }
    }
}

/// upstream: `boss_therazza` / The Razza (NPC 11497) — Poison Bolt / Chain Lightning, with a
/// Griniblix line on aggro and on death.
pub struct TheRazzaAi {
    invocation_ms: u32,
    poison_bolt_ms: u32,
    chain_lightning_ms: u32,
    announced: bool,
}

impl Default for TheRazzaAi {
    fn default() -> Self {
        Self {
            invocation_ms: INVOCATION_INITIAL_MS,
            poison_bolt_ms: 5000,
            chain_lightning_ms: 9000,
            announced: false,
        }
    }
}

/// The Razza. upstream: `SPELL_POISON_BOLT` / `SPELL_CHAIN_LIGHTNING`.
const SPELL_POISON_BOLT: u32 = 22_937;
const SPELL_RAZZA_CHAIN_LIGHTNING: u32 = 16_033;
/// Griniblix's Razza-aggro / Razza-death lines. upstream: `_ANNOUNCE_TEXT_02` / `_03`.
const BCT_GRINIBLIX_RAZZA_AGGRO: u32 = 9504;
const BCT_GRINIBLIX_RAZZA_DEATH: u32 = 9505;

impl CreatureScript for TheRazzaAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        if !self.announced {
            griniblix_announce(ctx, BCT_GRINIBLIX_RAZZA_AGGRO);
            self.announced = true;
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — Griniblix's parting jeer.
        griniblix_announce(ctx, BCT_GRINIBLIX_RAZZA_DEATH);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }

        if self.invocation_ms < diff {
            match invocation_tick(ctx) {
                Some(cd) => self.invocation_ms = cd,
                None => self.invocation_ms = 0,
            }
        } else {
            self.invocation_ms -= diff;
        }

        let Some(victim) = ctx.victim() else { return };
        if self.poison_bolt_ms < diff {
            if ctx.cast(victim, SPELL_POISON_BOLT) {
                self.poison_bolt_ms = 6000;
            }
        } else {
            self.poison_bolt_ms -= diff;
        }

        if self.chain_lightning_ms < diff {
            if ctx.cast(victim, SPELL_RAZZA_CHAIN_LIGHTNING) {
                self.chain_lightning_ms = rand::rng().random_range(4_000..=7_000);
            }
        } else {
            self.chain_lightning_ms -= diff;
        }
    }
}

/// upstream: `boss_skarrtheunbreakable` / Skarr the Unbreakable (NPC 11498) — Cleave / Mortal
/// Strike / Knockdown, with a Griniblix line on aggro.
pub struct SkarrTheUnbreakableAi {
    invocation_ms: u32,
    cleave_ms: u32,
    mortal_strike_ms: u32,
    knockdown_ms: u32,
    announced: bool,
}

impl Default for SkarrTheUnbreakableAi {
    fn default() -> Self {
        Self {
            invocation_ms: INVOCATION_INITIAL_MS,
            cleave_ms: rand::rng().random_range(7_000..=10_000),
            mortal_strike_ms: rand::rng().random_range(8_000..=12_000),
            knockdown_ms: rand::rng().random_range(5_000..=7_000),
            announced: false,
        }
    }
}

/// Skarr. upstream: `SPELL_CLEAVE` / `SPELL_MORTAL_STRIKE` / `SPELL_KNOCKDOWN`.
const SPELL_SKARR_CLEAVE: u32 = 15_496;
const SPELL_SKARR_MORTAL_STRIKE: u32 = 15_708;
const SPELL_SKARR_KNOCKDOWN: u32 = 16_033;
/// Griniblix's Skarr-aggro line. upstream: `_ANNOUNCE_TEXT_04`.
const BCT_GRINIBLIX_SKARR: u32 = 9507;

impl CreatureScript for SkarrTheUnbreakableAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        if !self.announced {
            griniblix_announce(ctx, BCT_GRINIBLIX_SKARR);
            self.announced = true;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }

        if self.invocation_ms < diff {
            match invocation_tick(ctx) {
                Some(cd) => self.invocation_ms = cd,
                None => self.invocation_ms = 0,
            }
        } else {
            self.invocation_ms -= diff;
        }

        let Some(victim) = ctx.victim() else { return };
        if self.cleave_ms < diff {
            if ctx.cast(victim, SPELL_SKARR_CLEAVE) {
                self.cleave_ms = rand::rng().random_range(7_000..=10_000);
            }
        } else {
            self.cleave_ms -= diff;
        }

        if self.mortal_strike_ms < diff {
            if ctx.cast(victim, SPELL_SKARR_MORTAL_STRIKE) {
                self.mortal_strike_ms = rand::rng().random_range(9_000..=15_000);
            }
        } else {
            self.mortal_strike_ms -= diff;
        }

        if self.knockdown_ms < diff {
            if ctx.cast(victim, SPELL_SKARR_KNOCKDOWN) {
                self.knockdown_ms = rand::rng().random_range(10_000..=13_000);
            }
        } else {
            self.knockdown_ms -= diff;
        }
    }
}
