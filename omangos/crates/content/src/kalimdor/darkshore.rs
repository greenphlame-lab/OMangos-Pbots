//! Darkshore scripts: `npc_rabid_bear` (the Plagued Lands rabid thistle bear) and the
//! `npc_corrupted_furbolg` family (the Blackwood Warrior/Totemic furbolgs and their food
//! purification quest).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/darkshore.cpp`
//! [`npc_rabid_bearAI`], [`npc_corrupted_furbolgAI`], `event_purify_food`, `go_furbolg_food`.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, EventScript, GoUseScript, GossipRowId, POINT_MOTION_TYPE, SpellScript,
    gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_COMBAT_STOP, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// upstream: `QUEST_PLAGUED_LANDS`.
const QUEST_PLAGUED_LANDS: u32 = 2118;
/// The calmed bear the snare morphs into. upstream: `NPC_CAPTURED_RABID_THISTLE_BEAR`.
const NPC_CAPTURED_RABID_THISTLE_BEAR: u32 = 11_836;
/// The snare a player casts to capture the bear. upstream: `SPELL_BEAR_CAPTURED`.
const SPELL_BEAR_CAPTURED: u32 = 9_439;
/// The quest-outro NPC the captured bear is led to. upstream: `NPC_THARNARIUN_TREETENDER`.
const NPC_THARNARIUN_TREETENDER: u32 = 3_701;
/// The bear's in-combat ability. upstream: `SPELL_RABIES`.
const SPELL_RABIES: u32 = 3_150;
/// `2 * INTERACTION_DISTANCE` — how near Tharnariun ends the escort. upstream: the
/// `IsWithinDist(2 * INTERACTION_DISTANCE)` check (`INTERACTION_DISTANCE` = 5.0).
const THARNARIUN_REACH: f32 = 2.0 * 5.0;
/// Despawn delay after a capture. upstream: `3 * MINUTE * IN_MILLISECONDS`.
const DESPAWN_AFTER_MS: u32 = 3 * 60 * 1000;

/// One of the Rabies cooldown bounds. upstream: `urand(12000, 18000)`.
fn rabies_cooldown() -> u32 {
    rand::rng().random_range(12_000..=18_000)
}

/// upstream: `npc_rabid_bearAI`.
#[derive(Default)]
pub struct RabidBearAi {
    /// Counts down to the next Rabies cast while in combat.
    rabies_ms: u32,
    /// Set once captured, so a second snare does nothing. upstream: the `m_uiCheckTimer`
    /// gate (cleared on capture, after which `SpellHit` no longer reacts).
    captured: bool,
}

impl CreatureScript for RabidBearAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — re-arm Rabies on a fresh timer.
        self.rabies_ms = rabies_cooldown();
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — only a player's Bear Capture, once.
        if self.captured || spell != SPELL_BEAR_CAPTURED || !caster.is_player() {
            return;
        }
        self.captured = true;
        // Calm into the captured bear (model/name/faction swap).
        ctx.morph(NPC_CAPTURED_RABID_THISTLE_BEAR);
        if ctx.quest_incomplete(caster, QUEST_PLAGUED_LANDS) {
            // Credit + trail the rescuer. upstream: KilledMonsterCredit + MoveFollow.
            ctx.kill_credit(caster, NPC_CAPTURED_RABID_THISTLE_BEAR);
            ctx.follow(caster);
            ctx.despawn_after(DESPAWN_AFTER_MS);
        } else {
            // Snared without the quest active: nothing to reward, just leave.
            ctx.despawn_after(1000);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        // Only the captured bear watches for Tharnariun; the wild bear aggros through
        // the normal engine path. upstream: the `m_uiCheckTimer` gate (0 only post-capture).
        self.captured
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — the led bear vanishes once it reaches Tharnariun.
        if ctx.unit_entry(who) == NPC_THARNARIUN_TREETENDER
            && ctx.within_dist(who, THARNARIUN_REACH)
        {
            ctx.despawn_after(1000);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — Rabies on the top-threat target while fighting one.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.rabies_ms < diff {
            if ctx.cast(victim, SPELL_RABIES) {
                self.rabies_ms = rabies_cooldown();
            }
        } else {
            self.rabies_ms -= diff;
        }
    }
}

// ───────────────────────────── npc_corrupted_furbolg ─────────────────────────────

/// The two Blackwood furbolgs sharing this AI. upstream: `NPC_BLACKWOOD_WARRIOR/TOTEMIC`.
const NPC_BLACKWOOD_WARRIOR: u32 = 2168;
const NPC_BLACKWOOD_TOTEMIC: u32 = 2169;
/// The food "Purify and Place Food" (16072) drops; furbolgs gather to it. upstream: `GO_PURIFIED_FOOD`.
const GO_PURIFIED_FOOD: u32 = 175_336;
/// The friendly faction a purified furbolg takes. upstream: `FACTION_BLACKWOOD` (guessed in C++).
const FACTION_BLACKWOOD: u32 = 35;

/// upstream: `EMOTE_LURED` / `EMOTE_PURIFIED` / `EMOTE_GENERIC_FLEE`.
const EMOTE_LURED: i32 = -1_010_027;
const EMOTE_PURIFIED: i32 = -1_010_028;
const EMOTE_GENERIC_FLEE: i32 = -1_000_007;

/// upstream: `SPELL_BATTLE_STANCE` / `SPELL_THUNDERCLAP` / `SPELL_HEALING_WARD`.
const SPELL_BATTLE_STANCE: u32 = 7165;
const SPELL_THUNDERCLAP: u32 = 8078;
const SPELL_HEALING_WARD: u32 = 5605;

/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// Reaction states. upstream: `REACT_PASSIVE` / `REACT_AGGRESSIVE`.
const REACT_PASSIVE: u8 = 0;
const REACT_AGGRESSIVE: u8 = 2;

/// How near the food a furbolg must be to begin purifying (`sqrt(3600)`). upstream: the
/// `m_bowlCoords.GetDistance(...) <= 3600.f` squared check.
const FOOD_LURE_RANGE: f32 = 60.0;
/// The walk-to-food point id. upstream: `MovePoint(1, ...)`.
const POINT_FOOD: u32 = 1;
/// How far short of the food a furbolg stops. upstream: `CONTACT_DISTANCE * 2.f`.
const FOOD_STAND_OFF: f32 = 2.0;
/// Radius a purified furbolg mills within. upstream: `MoveRandomAroundPoint(..., 40.f)`.
const PURIFIED_WANDER_RADIUS: f32 = 40.0;
/// Flee threshold. upstream: `GetHealthPercent() <= 15.f`.
const FLEE_HEALTH_PCT: f32 = 0.15;
/// How long a furbolg searches for the spawned warriors / the gather radius. upstream: the
/// `40.f` in `GetCreatureListWithEntryInGrid` and `SummonCreature` despawn (120s).
const FURBOLG_GATHER_RANGE: f32 = 40.0;
const WARRIOR_SPAWN_RANGE: f32 = 30.0;
const FOOD_STORE_WARRIOR_RANGE: f32 = 20.0;
const SUMMON_DESPAWN_MS: u32 = 120_000;

/// `SeekPurification` notify codes — the leader speaks the emotes. upstream: the `isFirst` arg.
const PURIFY_AS_LEADER: u32 = 1;
const PURIFY_AS_FOLLOWER: u32 = 0;

/// Kneel-at-food delay before purifying. upstream: `ResetTimer(EVENT_BECOME_PURIFIED, 5s)`.
const BECOME_PURIFIED_DELAY_MS: u32 = 5_000;
/// How long a furbolg stays purified before reverting. upstream: `ResetTimer(EVENT_FURBOLG_RESET, 90s)`.
const FURBOLG_RESET_MS: u32 = 90_000;

/// The combat ability's first cast after aggro. upstream: the `AddCombatAction` initial range.
fn ability_initial(entry: u32) -> u32 {
    if entry == NPC_BLACKWOOD_TOTEMIC {
        rand::rng().random_range(6_000..=12_000)
    } else {
        rand::rng().random_range(16_000..=21_000)
    }
}

/// The combat ability's cadence after the first cast. upstream: `GetSubsequentActionTimer`.
fn ability_subsequent(entry: u32) -> u32 {
    if entry == NPC_BLACKWOOD_TOTEMIC {
        rand::rng().random_range(30_000..=36_000)
    } else {
        rand::rng().random_range(16_000..=21_000)
    }
}

/// A follower's stagger before it seeks the food. upstream: `urand(0, 5 * IN_MILLISECONDS)`.
fn follower_purify_delay() -> u32 {
    rand::rng().random_range(0..=5_000)
}

/// upstream: `npc_corrupted_furbolgAI` (shared by the Warrior and Totemic). The combat half
/// (Thunder Clap / Healing Ward / Battle Stance / flee) plus the food-purification sequence
/// that `event_purify_food` drives: lured to the food → walk → kneel → friendly → mill → revert.
#[derive(Default)]
pub struct CorruptedFurbolgAi {
    /// The leader speaks the emotes. upstream: `m_isFirst`.
    is_first: bool,
    /// Flees only once. upstream: `m_hasFled`.
    has_fled: bool,
    /// The food's position once found (the lure target). upstream: `m_bowlCoords`.
    bowl: Option<(f32, f32, f32)>,
    /// Combat ability countdown (Thunder Clap or Healing Ward by entry); 0 = unarmed.
    ability_ms: u32,
    /// Countdown to seeking the food. upstream: `EVENT_START_PURIFICATION`.
    start_purify_ms: u32,
    /// Countdown to becoming purified once at the food. upstream: `EVENT_BECOME_PURIFIED`.
    become_purified_ms: u32,
    /// Countdown to reverting to wild. upstream: `EVENT_FURBOLG_RESET`.
    reset_ms: u32,
}

impl CorruptedFurbolgAi {
    /// Begins purifying: become passive and immune, stop fighting, and walk to the food.
    /// upstream: the `EVENT_START_PURIFICATION` custom action.
    fn start_purification(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some((x, y, z)) = ctx.nearest_gameobject(GO_PURIFIED_FOOD, FOOD_LURE_RANGE) else {
            return; // no food in range — upstream's distance gate fails, nothing happens
        };
        if self.is_first {
            ctx.script_text(EMOTE_LURED, None);
        }
        // upstream: `SetCombatScriptStatus(true)` + `SetReactState(REACT_PASSIVE)` +
        // `SetFlag(UNIT_FLAG_IMMUNE_TO_PLAYER)` + `CombatStop()`.
        ctx.set_combat_script(true);
        ctx.set_react_state(REACT_PASSIVE);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.stop_combat();
        self.bowl = Some((x, y, z));
        // Run up to the bowl's near side, `CONTACT_DISTANCE * 2` short of it. upstream:
        // `GetNearPointAt(bowl, …, CONTACT_DISTANCE * 2.f, GetAngle(bowl) + M_PI)` +
        // `SetWalk(false)` + `MovePoint(1, …)`.
        let (mx, my, _, _) = ctx.position();
        let (dx, dy) = (mx - x, my - y);
        let len = dx.hypot(dy);
        let (px, py) = if len > f32::EPSILON {
            (x + FOOD_STAND_OFF * dx / len, y + FOOD_STAND_OFF * dy / len)
        } else {
            (x + FOOD_STAND_OFF, y)
        };
        ctx.set_walk(false);
        ctx.move_to_point(px, py, z, POINT_FOOD);
    }

    /// Becomes purified: friendly, milling around the food, until the revert timer.
    /// upstream: the `EVENT_BECOME_PURIFIED` custom action.
    fn become_purified(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.is_first {
            ctx.script_text(EMOTE_PURIFIED, None);
        }
        ctx.set_faction_temporary(FACTION_BLACKWOOD, TEMPFACTION_RESTORE_COMBAT_STOP);
        if let Some((x, y, z)) = self.bowl {
            ctx.wander_around(x, y, z, PURIFIED_WANDER_RADIUS);
        }
        // upstream: `SetWalk(true)` after the `MoveRandomAroundPoint`.
        ctx.set_walk(true);
        self.reset_ms = FURBOLG_RESET_MS;
    }

    /// Reverts a purified furbolg to its wild, hostile self. upstream: the `EVENT_FURBOLG_RESET`
    /// custom action (`EnterEvadeMode` + `MoveTargetedHome`), collapsed into a fresh reset.
    fn revert_to_wild(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The evade's combat stop ends the purified faction. upstream: `EnterEvadeMode` →
        // `CombatStop` → `ClearTemporaryFaction` (`TEMPFACTION_RESTORE_COMBAT_STOP`).
        ctx.clear_faction_temporary();
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        ctx.move_idle();
        self.reset(ctx);
    }
}

impl CreatureScript for CorruptedFurbolgAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        if ctx.entry() == NPC_BLACKWOOD_WARRIOR {
            let me = ctx.me();
            ctx.cast(me, SPELL_BATTLE_STANCE);
        }
        self.is_first = false;
        self.has_fled = false;
        self.bowl = None;
        self.start_purify_ms = 0;
        self.become_purified_ms = 0;
        self.reset_ms = 0;
        // upstream: Reset — `SetCombatScriptStatus(false)` + `SetReactState(REACT_AGGRESSIVE)` +
        // `RemoveFlag(UNIT_FLAG_IMMUNE_TO_PLAYER)`.
        ctx.set_combat_script(false);
        ctx.set_react_state(REACT_AGGRESSIVE);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        self.ability_ms = ability_initial(ctx.entry());
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // upstream: SeekPurification(isFirst, ...). The leader seeks at once; followers stagger.
        match event {
            PURIFY_AS_LEADER => {
                self.is_first = true;
                self.start_purify_ms = 1;
            }
            PURIFY_AS_FOLLOWER => {
                self.is_first = false;
                self.start_purify_ms = follower_purify_delay().max(1);
            }
            _ => {}
        }
    }

    fn on_movement_inform(&mut self, _ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // Reached the food: kneel, then purify. upstream: MovementInform → EVENT_BECOME_PURIFIED.
        if move_type == POINT_MOTION_TYPE && point_id == POINT_FOOD {
            self.become_purified_ms = BECOME_PURIFIED_DELAY_MS;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Combat actions run only while fighting. upstream: CombatAI's combat-gated actions.
        if ctx.victim().is_some() {
            // Flee once, low on health. upstream: ACTION_FLEE (timerless combat action).
            if !self.has_fled && ctx.health_pct() <= FLEE_HEALTH_PCT {
                ctx.script_text(EMOTE_GENERIC_FLEE, None);
                self.has_fled = ctx.flee();
            }
            // Thunder Clap (warrior) or Healing Ward (totemic). upstream: ACTION_THUNDERCLAP/WARD.
            if self.ability_ms <= diff {
                let entry = ctx.entry();
                let spell = if entry == NPC_BLACKWOOD_TOTEMIC {
                    SPELL_HEALING_WARD
                } else {
                    SPELL_THUNDERCLAP
                };
                let me = ctx.me();
                if ctx.cast(me, spell) {
                    self.ability_ms = ability_subsequent(entry);
                }
            } else {
                self.ability_ms -= diff;
            }
        }

        // The purification sequence runs regardless of combat. upstream: the custom actions.
        if self.start_purify_ms != 0 {
            if self.start_purify_ms <= diff {
                self.start_purify_ms = 0;
                self.start_purification(ctx);
            } else {
                self.start_purify_ms -= diff;
            }
        }
        if self.become_purified_ms != 0 {
            if self.become_purified_ms <= diff {
                self.become_purified_ms = 0;
                self.become_purified(ctx);
            } else {
                self.become_purified_ms -= diff;
            }
        }
        if self.reset_ms != 0 {
            if self.reset_ms <= diff {
                self.reset_ms = 0;
                self.revert_to_wild(ctx);
            } else {
                self.reset_ms -= diff;
            }
        }
    }
}

/// `event_purify_food` (event 3938): the player's "Purify and Place Food" lures nearby
/// corrupted furbolgs — plus two freshly summoned warriors — to gather and be purified.
///
/// upstream: `ProcessEventId_event_purify_food`. The bowl is the placed food GO (summoned by
/// the same spell at the player's front), so the furbolgs find it themselves; the event need
/// only rouse them. The event source is the player (our `SEND_EVENT` carries no GO target).
pub struct EventPurifyFood;

impl EventScript for EventPurifyFood {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        let mut furbolgs = ctx.creatures_near_source(
            &[NPC_BLACKWOOD_WARRIOR, NPC_BLACKWOOD_TOTEMIC],
            FURBOLG_GATHER_RANGE,
        );
        // Two extra warriors join the gathering. upstream: the loop summoning NPC_BLACKWOOD_WARRIOR.
        for _ in 0..2 {
            furbolgs.push(ctx.summon_near_source(
                NPC_BLACKWOOD_WARRIOR,
                WARRIOR_SPAWN_RANGE,
                TempSpawn::timed_ooc_or_dead(SUMMON_DESPAWN_MS),
            ));
        }
        // The last in the list leads (speaks the emotes). upstream: furbolg == furbolgs.back().
        let leader = furbolgs.last().copied();
        for furbolg in &furbolgs {
            // Skip any already fighting, dead, or no longer hostile (already purified).
            if ctx.in_combat(*furbolg)
                || !ctx.is_alive(*furbolg)
                || !ctx.can_attack_source(*furbolg)
            {
                continue;
            }
            let role = if Some(*furbolg) == leader {
                PURIFY_AS_LEADER
            } else {
                PURIFY_AS_FOLLOWER
            };
            ctx.notify(*furbolg, role);
        }
    }
}

/// `go_furbolg_food` (the Blackwood food stores): rouses the nearest Blackwood Warrior to
/// attack the looter, spawning one if none is near. upstream: `GOUse_go_furbolg_food`.
pub struct GoFurbolgFood;

impl GoUseScript for GoFurbolgFood {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        if let Some(warrior) = ctx.nearest_creature(NPC_BLACKWOOD_WARRIOR, FOOD_STORE_WARRIOR_RANGE)
        {
            if !ctx.in_combat(warrior) && ctx.is_alive(warrior) && ctx.can_attack_source(warrior) {
                ctx.start_attack(warrior, player);
            }
        } else {
            let warrior = ctx.summon_near_source(
                NPC_BLACKWOOD_WARRIOR,
                FOOD_STORE_WARRIOR_RANGE,
                TempSpawn::timed_ooc_or_dead(SUMMON_DESPAWN_MS),
            );
            ctx.start_attack(warrior, player);
        }
        true
    }
}

// ───────────────────────────── npc_therylune ─────────────────────────────

/// Therylune's Escape. upstream: `QUEST_ID_THERYLUNE_ESCAPE`.
const QUEST_THERYLUNE_ESCAPE: u32 = 945;
/// "Ok, let's go!" / "I can make it the rest of the way, $N." upstream: `SAY_THERYLUNE_START/FINISH`.
const SAY_THERYLUNE_START: i32 = -1_000_905;
const SAY_THERYLUNE_FINISH: i32 = -1_000_906;
/// The neutral escort faction Therylune takes while led. upstream: `FACTION_ESCORT_A_NEUTRAL_ACTIVE`.
const FACTION_ESCORT_A_NEUTRAL_ACTIVE: u32 = 231;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// She reaches the camp (the quest's explored credit). upstream: `WaypointReached` case 18.
const THERYLUNE_POINT_REWARD: u32 = 18;
/// She bids farewell and dashes off. upstream: `WaypointReached` case 20.
const THERYLUNE_POINT_FAREWELL: u32 = 20;

/// upstream: `npc_theryluneAI` — a peaceful `npc_escortAI` led to the Cliffspring River camp.
pub struct TheryluneAi;

impl CreatureScript for TheryluneAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // She is always immune to other NPCs. upstream: JustRespawned sets the flag every spawn.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_therylune — start the escort, take the escort faction, speak.
        if quest != QUEST_THERYLUNE_ESCAPE {
            return;
        }
        ctx.start_escort(Some(player), QUEST_THERYLUNE_ESCAPE);
        ctx.set_faction_temporary(
            FACTION_ESCORT_A_NEUTRAL_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
        ctx.script_text(SAY_THERYLUNE_START, Some(player));
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — reward at the camp, farewell near the end.
        match point_id {
            THERYLUNE_POINT_REWARD => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_THERYLUNE_ESCAPE);
                }
            }
            THERYLUNE_POINT_FAREWELL => {
                if let Some(player) = ctx.escort_player() {
                    ctx.script_text(SAY_THERYLUNE_FINISH, Some(player));
                }
                // upstream: `SetRun()`.
                ctx.set_escort_run(true);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NPC_BLACKWOOD_TOTEMIC, NPC_BLACKWOOD_WARRIOR, ability_initial, ability_subsequent,
        follower_purify_delay, rabies_cooldown,
    };

    #[test]
    fn rabies_cooldown_stays_within_the_reference_window() {
        // Arrange / Act / Assert: upstream urand(12000, 18000), inclusive.
        for _ in 0..10_000 {
            let cd = rabies_cooldown();
            assert!(
                (12_000..=18_000).contains(&cd),
                "cooldown {cd} outside [12000, 18000]"
            );
        }
    }

    #[test]
    fn warrior_ability_timers_match_the_reference() {
        // Thunder Clap: initial and subsequent are both urand(16, 21)s.
        for _ in 0..10_000 {
            assert!((16_000..=21_000).contains(&ability_initial(NPC_BLACKWOOD_WARRIOR)));
            assert!((16_000..=21_000).contains(&ability_subsequent(NPC_BLACKWOOD_WARRIOR)));
        }
    }

    #[test]
    fn totemic_ability_timers_match_the_reference() {
        // Healing Ward: initial urand(6, 12)s, subsequent urand(30, 36)s.
        for _ in 0..10_000 {
            assert!((6_000..=12_000).contains(&ability_initial(NPC_BLACKWOOD_TOTEMIC)));
            assert!((30_000..=36_000).contains(&ability_subsequent(NPC_BLACKWOOD_TOTEMIC)));
        }
    }

    #[test]
    fn follower_purify_delay_stays_within_the_reference_window() {
        // upstream urand(0, 5 * IN_MILLISECONDS).
        for _ in 0..10_000 {
            assert!((0..=5_000).contains(&follower_purify_delay()));
        }
    }
}

// ───────────────────────────── npc_kerlonian ─────────────────────────────

/// The Sleeper Has Awakened. upstream: `QUEST_SLEEPER_AWAKENED`.
const QUEST_SLEEPER_AWAKENED: u32 = 5321;
/// The sentinel he is delivered to. upstream: `NPC_LILADRIS`.
const NPC_LILADRIS: u32 = 11_219;
/// upstream: `SPELL_BEAR_FORM` / `SPELL_SLEEP_VISUAL`.
const SPELL_BEAR_FORM: u32 = 18_309;
const SPELL_SLEEP_VISUAL: u32 = 25_148;
/// upstream: the `SAY_KER_*` / `EMOTE_KER_*` ids.
const SAY_KER_START: i32 = -1_000_434;
const EMOTE_KER_AWAKEN: i32 = -1_000_445;
const SAY_KER_END: i32 = -1_000_444;
/// Three sleep emotes (-1000435..) and four sleep lines (-1000438..), picked at random.
const EMOTE_KER_SLEEP_FIRST: i32 = -1_000_435;
const SAY_KER_SLEEP_FIRST: i32 = -1_000_438;
/// upstream: the `PlayDistanceSound(6701)` on aggro.
const KER_AGGRO_SOUND: u32 = 6701;
/// `INTERACTION_DISTANCE * 5`. upstream: the Liladris hand-off range.
const LILADRIS_REACH: f32 = 5.0 * 5.0;
/// `FACTION_ESCORT_N_FRIEND_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_N_FRIEND_PASSIVE: u32 = 290;
/// `UNIT_STAND_STATE_SLEEP` / `_STAND`. upstream: Unit.h.
const STAND_STATE_SLEEP: u8 = 3;
const STAND_STATE_STAND: u8 = 0;
/// The Awaken spell's signal into the AI. upstream: `AI_EVENT_CUSTOM_A`.
const NOTIFY_AWAKEN: u32 = 1;

/// upstream: `m_uiFallAsleepTimer = urand(10000, 45000)` / re-arm `urand(25000, 90000)`.
fn fall_asleep_initial() -> u32 {
    rand::rng().random_range(10_000..=45_000)
}
fn fall_asleep_subsequent() -> u32 {
    rand::rng().random_range(25_000..=90_000)
}

/// upstream: `npc_kerlonianAI` — a `FollowerAI` druid who dozes off on the way to Liladris
/// and must be re-awakened with the Blessed Vial (17536).
#[derive(Default)]
pub struct KerlonianAi {
    /// Counts down to the next nap while following. upstream: `m_uiFallAsleepTimer`.
    fall_asleep_ms: u32,
    /// Asleep right now (the follow is paused). upstream: `STATE_FOLLOW_PAUSED`.
    sleeping: bool,
    /// Delivered to Liladris. upstream: `STATE_FOLLOW_COMPLETE`.
    done: bool,
}

impl CreatureScript for KerlonianAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — re-arm the nap; nap as a bear while not escorting.
        self.fall_asleep_ms = fall_asleep_initial();
        self.sleeping = false;
        self.done = false;
        if !ctx.is_following() {
            let me = ctx.me();
            ctx.cast(me, SPELL_BEAR_FORM);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — a growl, no line.
        ctx.play_sound(KER_AGGRO_SOUND);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_kerlonian — shed the bear, stand, follow.
        if quest != QUEST_SLEEPER_AWAKENED {
            return;
        }
        ctx.remove_aura(SPELL_BEAR_FORM);
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
        ctx.script_text(SAY_KER_START, Some(player));
        ctx.start_follow_quest(player, FACTION_ESCORT_N_FRIEND_PASSIVE, quest);
    }

    fn reacts_to_sight(&self) -> bool {
        // Only the live delivery watches for Liladris.
        !self.done
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — reaching Liladris ends the delivery.
        if self.done
            || !ctx.is_following()
            || ctx.victim().is_some()
            || ctx.unit_entry(who) != NPC_LILADRIS
            || !ctx.within_dist(who, LILADRIS_REACH)
        {
            return;
        }
        if let Some(player) = ctx.follow_leader() {
            if ctx.quest_incomplete(player, QUEST_SLEEPER_AWAKENED) {
                ctx.complete_quest_event(player, QUEST_SLEEPER_AWAKENED);
            }
            ctx.script_text(SAY_KER_END, None);
        }
        ctx.set_follow_complete(false);
        self.done = true;
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The Blessed Vial's awaken landed. upstream: ReceiveAIEvent CUSTOM_A → ClearSleeping.
        if event == NOTIFY_AWAKEN && self.sleeping {
            ctx.remove_aura(SPELL_SLEEP_VISUAL);
            ctx.set_stand_state(STAND_STATE_STAND);
            ctx.script_text(EMOTE_KER_AWAKEN, None);
            ctx.set_follow_paused(false);
            self.sleeping = false;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateFollowerAI — out of combat, the nap clock ticks.
        if ctx.victim().is_some() || !ctx.is_following() || self.sleeping || self.done {
            return;
        }
        if self.fall_asleep_ms < diff {
            // upstream: SetSleeping — pause, mumble, curl up.
            self.fall_asleep_ms = fall_asleep_subsequent();
            self.sleeping = true;
            ctx.set_follow_paused(true);
            ctx.script_text(EMOTE_KER_SLEEP_FIRST - rand::rng().random_range(0..3), None);
            ctx.script_text(SAY_KER_SLEEP_FIRST - rand::rng().random_range(0..4), None);
            let me = ctx.me();
            if ctx.cast(me, SPELL_SLEEP_VISUAL) {
                ctx.set_stand_state(STAND_STATE_SLEEP);
            }
        } else {
            self.fall_asleep_ms -= diff;
        }
    }
}

/// 17536 Awaken Kerlonian (the Blessed Vial): wakes the sleeper.
/// upstream: `AwakenKerlonian` (`SendAIEvent(AI_EVENT_CUSTOM_A, …)`).
pub struct AwakenKerlonian;

impl SpellScript for AwakenKerlonian {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        let me = ctx.me();
        ctx.notify(me, NOTIFY_AWAKEN);
    }
}

// ───────────────────────────── npc_prospector_remtravel ─────────────────────────────

/// The Absent Minded Prospector (part 2). upstream: `QUEST_ABSENT_MINDED_PT2`.
const QUEST_ABSENT_MINDED_PT2: u32 = 731;
/// His six aggro lines (`broadcast_text` ids; the first is untargeted). upstream: `SAY_REM_AGGRO_*`.
const REM_AGGRO_FIRST: u32 = 938;
/// `FACTION_ESCORT_A_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_A_PASSIVE: u32 = 774;
/// upstream: `WaypointReached` cases 38 (reward) and 39 (stop in place).
const REM_POINT_REWARD: u32 = 38;
const REM_POINT_END: u32 = 39;

/// upstream: `npc_prospector_remtravelAI` — an `npc_escortAI` dig-site escort. The
/// `ReceiveAIEvent` arm (ambushers ordered onto him by their `EventAI`) is not ported: the
/// engine's `EventAI` has no `ACTION_T_SEND_AI_EVENT`, so the signal never fires — the
/// ambushers aggro through proximity instead.
pub struct ProspectorRemtravelAi;

impl CreatureScript for ProspectorRemtravelAi {
    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — one of six lines, all but the first aimed at the attacker.
        let roll = rand::rng().random_range(0..6_u32);
        let target = (roll != 0).then_some(who);
        ctx.broadcast_text(REM_AGGRO_FIRST + roll, target);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept — passive escort faction, walk the dig path.
        if quest != QUEST_ABSENT_MINDED_PT2 {
            return;
        }
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(FACTION_ESCORT_A_PASSIVE, TEMPFACTION_RESTORE_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — reward at the site, then stop in place (no despawn).
        match point_id {
            REM_POINT_REWARD => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_ABSENT_MINDED_PT2);
                }
            }
            REM_POINT_END => ctx.end_escort(),
            _ => {}
        }
    }
}

// ───────────────────────────── npc_threshwackonator ─────────────────────────────

/// The Gyromast's Revenge quest. upstream: `QUEST_GYROMAST_REV`.
const QUEST_GYROMAST_REV: u32 = 2078;
/// The owner it is returned to — and turns on. upstream: `NPC_GELKAK`.
const NPC_GELKAK: u32 = 6667;
/// upstream: `FACTION_HOSTILE`.
const FACTION_HOSTILE: u32 = 14;
/// upstream: `EMOTE_START` (the machine sputters) / `SAY_AT_CLOSE` (GELKAK speaks).
const EMOTE_THRESH_START: i32 = -1_000_325;
const SAY_THRESH_AT_CLOSE: i32 = -1_000_326;
/// upstream: `TEXT_ID_THRESH_DEFAULT` / `TEXT_ID_KEY_READY` (`npc_text` pages).
const TEXT_ID_THRESH_DEFAULT: u32 = 718;
const TEXT_ID_KEY_READY: u32 = 758;
/// upstream: `GOSSIP_ITEM_TURN_KEY` (`gossip_texts` -3000111), resolved per session locale.
const GOSSIP_ITEM_TURN_KEY: i32 = -3_000_111;
/// How near Gelkak flips the machine hostile. upstream: the `10.0f` check.
const GELKAK_REACH: f32 = 10.0;
/// upstream: `npc_threshwackonatorAI` — a `FollowerAI` machine the player keys up and
/// walks to Gelkak, where it turns on its leader.
#[derive(Default)]
pub struct ThreshwackonatorAi {
    /// Reached Gelkak and went hostile. upstream: `STATE_FOLLOW_COMPLETE`.
    done: bool,
}

impl CreatureScript for ThreshwackonatorAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.done = false;
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello — the key row only while the quest is open.
        if ctx.quest_incomplete(player, QUEST_GYROMAST_REV) {
            ctx.send_gossip_menu_ids(
                player,
                TEXT_ID_KEY_READY,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_TURN_KEY,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
        } else {
            ctx.send_gossip_menu(player, TEXT_ID_THRESH_DEFAULT, &[]);
        }
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: GossipSelect_npc_threshwackonator — the key turns; the machine follows its
        // holder. The close is upstream's own `CLOSE_GOSSIP_MENU()`, first inside the matched arm
        // and NOT on a row that does not match: the engine no longer closes for anyone.
        if action == gossip_action::INFO_DEF + 1 {
            ctx.close_gossip(player);
            ctx.script_text(EMOTE_THRESH_START, None);
            ctx.start_follow_quest(player, 0, 0);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        !self.done
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — at Gelkak, the machine turns on its leader.
        if self.done
            || !ctx.is_following()
            || ctx.victim().is_some()
            || ctx.unit_entry(who) != NPC_GELKAK
            || !ctx.within_dist(who, GELKAK_REACH)
        {
            return;
        }
        ctx.creature_text(who, SAY_THRESH_AT_CLOSE, None);
        // upstream: DoAtEnd — hostile temp faction (the follow's despawn restores it),
        // attack the holder, complete the follow (despawns once the fight ends).
        ctx.set_faction_temporary(FACTION_HOSTILE, TEMPFACTION_RESTORE_RESPAWN);
        if let Some(player) = ctx.follow_leader() {
            ctx.attack(player);
        }
        ctx.set_follow_complete(false);
        self.done = true;
    }
}

// ───────────────────────────── npc_volcor ─────────────────────────────

/// upstream: `QUEST_ESCAPE_THROUGH_FORCE` / `QUEST_ESCAPE_THROUGH_STEALTH`.
const QUEST_ESCAPE_THROUGH_FORCE: u32 = 994;
const QUEST_ESCAPE_THROUGH_STEALTH: u32 = 995;
/// His aggro lines (`broadcast_text`; rolls 4–5 stay silent). upstream: `SAY_AGGRO_*`.
const VOLCOR_AGGRO_FIRST: u32 = 1250;
/// upstream: `WaypointReached` cases 3 (stealth end) and 15 (force end). The classic-db
/// `script_waypoint` collapses upstream's two paths (3692 stealth / 3693 force) into one
/// pathid-0 path; the reward points are the upstream ones.
const VOLCOR_POINT_STEALTH_END: u32 = 3;
const VOLCOR_POINT_FORCE_END: u32 = 15;
/// `UNIT_STAND_STATE_SIT`. upstream: Unit.h.
const STAND_STATE_SIT: u8 = 1;

/// upstream: `npc_volcorAI` — one escort, two quests: Escape Through Stealth ends at the
/// cave mouth (he vanishes), Escape Through Force fights to the road (he stays).
#[derive(Default)]
pub struct VolcorAi {
    /// Which escape is running (0 = none). upstream: `m_uiQuestId`.
    quest: u32,
}

impl CreatureScript for VolcorAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — between escapes he sits by the fire.
        if !ctx.is_escorting() {
            self.quest = 0;
            ctx.set_stand_state(STAND_STATE_SIT);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — "shouldn't always use text on agro": rolls 4–5 say nothing.
        let roll = rand::rng().random_range(0..6_u32);
        if roll < 4 {
            ctx.broadcast_text(VOLCOR_AGGRO_FIRST + roll, None);
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → StartEscort — the stealth escape runs, the forceful one walks.
        if quest != QUEST_ESCAPE_THROUGH_FORCE && quest != QUEST_ESCAPE_THROUGH_STEALTH {
            return;
        }
        self.quest = quest;
        ctx.set_stand_state(STAND_STATE_STAND);
        let start = if quest == QUEST_ESCAPE_THROUGH_STEALTH {
            EscortStart::RUN
        } else {
            EscortStart::WALK
        };
        ctx.start_escort_with(Some(player), quest, 0, start);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — each escape has its own exit point.
        if point_id == VOLCOR_POINT_STEALTH_END && self.quest == QUEST_ESCAPE_THROUGH_STEALTH {
            if let Some(player) = ctx.escort_player() {
                ctx.complete_quest_event(player, QUEST_ESCAPE_THROUGH_STEALTH);
            }
            ctx.end_escort();
            ctx.despawn_after(1000);
        } else if point_id == VOLCOR_POINT_FORCE_END && self.quest == QUEST_ESCAPE_THROUGH_FORCE {
            if let Some(player) = ctx.escort_player() {
                ctx.complete_quest_event(player, QUEST_ESCAPE_THROUGH_FORCE);
            }
            ctx.end_escort();
        }
    }
}

// ───────────────────────────── npc_terenthis ─────────────────────────────
//
// Terenthis (3693) gives the "Threat?" chain. Turning in one of his quests spawns an escort NPC
// (Sentinel Selarin for the two Escape quests, Grimclaw for "How Big a Threat? Part 2") through the
// DB quest-end script — but only if that NPC is not already standing nearby, so a repeat turn-in (or
// a second player) does not stack duplicates.

/// Sentinel Selarin, the escort spawned for the two Escape quests. upstream: `NPC_SENTINEL_SELARIN`.
const NPC_SENTINEL_SELARIN: u32 = 3694;
/// Grimclaw, the escort spawned for "How Big a Threat? Part 2". upstream: `NPC_GRIMCLAW`.
const NPC_GRIMCLAW: u32 = 3695;
/// "How Big a Threat? Part 2". upstream: `QUEST_HOW_BIG_A_THREAT_2`.
const QUEST_HOW_BIG_A_THREAT_2: u32 = 985;
/// How close an escort must already be for the turn-in to skip re-spawning it. upstream: the `40`
/// yard `FindNearestCreature` radius.
const TERENTHIS_DEDUP_RANGE: f32 = 40.0;

/// The escort NPC the DB quest-end script summons for one of Terenthis's quests, or `None` for an
/// unrelated quest. upstream: the quest-id branches of `QuestComplete_npc_terenthis`.
fn terenthis_escort_for(quest: u32) -> Option<u32> {
    match quest {
        QUEST_ESCAPE_THROUGH_FORCE | QUEST_ESCAPE_THROUGH_STEALTH => Some(NPC_SENTINEL_SELARIN),
        QUEST_HOW_BIG_A_THREAT_2 => Some(NPC_GRIMCLAW),
        _ => None,
    }
}

/// `npc_terenthis`: dedup-guards the DB quest-end spawns for his chain — if the escort the
/// completescript would summon is already nearby, the native handler suppresses that DB script so it
/// does not double-spawn. The actual summon stays data-driven (the `dbscripts_on_quest_end` row), so
/// this only adds the "already present?" gate. upstream:
/// `vmangos-core/src/scripts/kalimdor/darkshore/darkshore.cpp` [`QuestComplete_npc_terenthis`]
/// (cmangos inert/missing).
pub struct TerenthisAi;

impl CreatureScript for TerenthisAi {
    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        let Some(escort) = terenthis_escort_for(quest) else {
            return;
        };
        // upstream: `FindNearestCreature(escort, 40)` → return `true` (suppress the DB script) when
        // the escort already stands nearby; otherwise let the completescript spawn it as normal.
        if ctx
            .nearest_creature(escort, TERENTHIS_DEDUP_RANGE)
            .is_some()
        {
            ctx.suppress_quest_end();
        }
    }
}

#[cfg(test)]
mod terenthis_tests {
    use super::{
        NPC_GRIMCLAW, NPC_SENTINEL_SELARIN, QUEST_ESCAPE_THROUGH_FORCE,
        QUEST_ESCAPE_THROUGH_STEALTH, QUEST_HOW_BIG_A_THREAT_2, terenthis_escort_for,
    };

    #[test]
    fn both_escape_quests_dedup_against_sentinel_selarin() {
        // upstream: the two Escape quests gate on NPC_SENTINEL_SELARIN.
        assert_eq!(
            terenthis_escort_for(QUEST_ESCAPE_THROUGH_FORCE),
            Some(NPC_SENTINEL_SELARIN)
        );
        assert_eq!(
            terenthis_escort_for(QUEST_ESCAPE_THROUGH_STEALTH),
            Some(NPC_SENTINEL_SELARIN)
        );
    }

    #[test]
    fn the_threat_quest_dedups_against_grimclaw() {
        // upstream: QUEST_HOW_BIG_A_THREAT_2 gates on NPC_GRIMCLAW.
        assert_eq!(
            terenthis_escort_for(QUEST_HOW_BIG_A_THREAT_2),
            Some(NPC_GRIMCLAW)
        );
    }

    #[test]
    fn an_unrelated_quest_has_no_dedup_escort() {
        // An unrelated turn-in never suppresses the DB script.
        assert_eq!(terenthis_escort_for(1), None);
    }
}

// ───────────────────────────── go_beached_quest ─────────────────────────────
//
// The beached carcasses (Beached Sea Turtle / Beached Sea Creature) along the Darkshore coast.
// Accepting the salvage quest at one hands the player the matching salvage item directly — the
// quest itself never grants it, so the GO accept must. The item is keyed by quest id (one carcass
// model can start several race/faction variants of the same salvage), exactly as upstream does.

/// The salvage items, by carcass type. upstream: the three `id =` branches in
/// `QuestAcceptGO_beached_sea`.
const ITEM_SEA_TURTLE_REMAINS: u32 = 12_289;
const ITEM_STRANGELY_MARKED_BOX: u32 = 12_292;
const ITEM_SEA_CREATURE_BONES: u32 = 12_242;

/// Maps a beached-salvage quest id to the item the carcass yields, or `None` for an unrelated
/// quest. upstream: the `if/else if` quest-id chain in `QuestAcceptGO_beached_sea` (the unused
/// 4724/4726/4729 in the 4722–4733 span are different quests and grant nothing).
fn beached_salvage_item(quest: u32) -> Option<u32> {
    match quest {
        // Beached Sea Turtle → Sea Turtle Remains.
        4722 | 4727 | 4732 => Some(ITEM_SEA_TURTLE_REMAINS),
        // The other Beached Sea Turtle variants → Strangely Marked Box.
        4725 | 4731 => Some(ITEM_STRANGELY_MARKED_BOX),
        // Beached Sea Creature → Sea Creature Bones.
        4723 | 4728 | 4730 | 4733 => Some(ITEM_SEA_CREATURE_BONES),
        _ => None,
    }
}

/// `go_beached_quest`: accepting a coastal-salvage quest at a beached carcass hands over the
/// matching salvage item (the quest never grants it itself). Bound (in `lib.rs`) to every carcass
/// GO that starts one of these quests. upstream:
/// `vmangos-core/src/scripts/kalimdor/darkshore/darkshore.cpp` [`QuestAcceptGO_beached_sea`]
/// (`go_beached_quest`) (cmangos inert/missing).
pub struct GoBeachedQuest;

impl GoUseScript for GoBeachedQuest {
    fn on_use(&self, _ctx: &mut EventCtx<'_>) -> bool {
        // The carcass is a quest-starter, handled through the quest menu — a plain use does nothing.
        false
    }

    fn on_quest_accept(&self, ctx: &mut EventCtx<'_>, quest: u32) {
        let Some(item) = beached_salvage_item(quest) else {
            return;
        };
        let player = ctx.source();
        // upstream stores one only if it fits, silently dropping it on a full bag (it deliberately
        // does *not* check the held count). `give_item` mirrors that `CanStoreNewItem`/`StoreNewItem`
        // path; an inventory-full `Err` is the same "no item" outcome, so it needs no feedback.
        let _ = ctx.give_item(player, item, 1);
    }
}

#[cfg(test)]
mod beached_quest_tests {
    use super::{
        ITEM_SEA_CREATURE_BONES, ITEM_SEA_TURTLE_REMAINS, ITEM_STRANGELY_MARKED_BOX,
        beached_salvage_item,
    };

    #[test]
    fn each_salvage_quest_maps_to_its_reference_item() {
        // upstream: the quest-id → item-id branches of QuestAcceptGO_beached_sea.
        for q in [4722, 4727, 4732] {
            assert_eq!(beached_salvage_item(q), Some(ITEM_SEA_TURTLE_REMAINS));
        }
        for q in [4725, 4731] {
            assert_eq!(beached_salvage_item(q), Some(ITEM_STRANGELY_MARKED_BOX));
        }
        for q in [4723, 4728, 4730, 4733] {
            assert_eq!(beached_salvage_item(q), Some(ITEM_SEA_CREATURE_BONES));
        }
    }

    #[test]
    fn unrelated_quests_in_the_span_grant_nothing() {
        // 4724/4726/4729 are different quests that happen to share the numeric span.
        for q in [4724, 4726, 4729] {
            assert_eq!(beached_salvage_item(q), None);
        }
    }
}

#[cfg(test)]
mod furbolg_walk_tests {
    use world_core::world::testkit::ScriptHarness;

    use super::{CorruptedFurbolgAi, GO_PURIFIED_FOOD, NPC_BLACKWOOD_WARRIOR};

    /// A lured furbolg runs to the near side of the food, two yards short of it, and once purified
    /// walks as it mills about. upstream: `darkshore.cpp` `npc_corrupted_furbolgAI` —
    /// `EVENT_START_PURIFICATION` (`GetNearPointAt(…, CONTACT_DISTANCE * 2.f, angle + M_PI)` +
    /// `SetWalk(false)` + `MovePoint`) and `EVENT_BECOME_PURIFIED` (`SetWalk(true)`).
    #[tokio::test]
    async fn a_lured_furbolg_runs_to_the_food_then_walks_once_purified() {
        // Arrange — the food ten yards east of the furbolg.
        let mut map = ScriptHarness::new();
        map.load_grid_at(0.0, 0.0);
        map.spawn_gameobject(GO_PURIFIED_FOOD, |go| go.position.x = 10.0);
        let furbolg = map.spawn_scripted(
            NPC_BLACKWOOD_WARRIOR,
            Box::<CorruptedFurbolgAi>::default(),
            |_| {},
        );
        let mut ai = CorruptedFurbolgAi::default();

        // Act — the purification starts.
        ai.start_purification(&mut map.ctx(furbolg));

        // Assert — running, to two yards short of the food.
        assert!(map.runs_by_default(furbolg));
        let (x, _, _) = map
            .point_destination(furbolg)
            .expect("the furbolg runs to the food");
        assert!((x - 8.0).abs() < 0.01, "two yards short, got x = {x}");

        // Act / Assert — purified, it walks.
        ai.become_purified(&mut map.ctx(furbolg));
        assert!(!map.runs_by_default(furbolg));
    }
}
