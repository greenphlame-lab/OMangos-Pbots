//! Stormwind City: the two SI:7 brawls — "Beat Bartleby" (a bar fight) and "The Missing
//! Diplomat" part 8 (Dashel Stonefist and his Old Town thugs) — plus the Great Masquerade
//! (quests 6402 "Stormwind Rendezvous" → 6403 "The Great Masquerade"): Squire Rowe signals
//! Marshal Windsor, who marches to Stormwind Keep, exposes Lady Prestor as the dragon Onyxia,
//! and dies for his trouble. The single largest scripted event in classic.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stormwind_city.cpp`
//! [`npc_bartlebyAI`], [`npc_dashel_stonefistAI`], [`npc_squire_roweAI`],
//! [`npc_reginald_windsorAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GossipRowId, gossip_action, gossip_icon, gossip_sender};
use world_core::world::{
    EscortStart, ScriptCtx, TEMPFACTION_RESTORE_COMBAT_STOP, TEMPFACTION_RESTORE_REACH_HOME,
    TEMPFACTION_RESTORE_RESPAWN, TempSpawn,
};

/// The hostile brawl faction both fights use. upstream: `FACTION_ENEMY`.
const FACTION_ENEMY: u32 = 168;
/// Friendly-to-all, taken on yield. upstream: `FACTION_FRIENDLY_TO_ALL`.
const FACTION_FRIENDLY: u32 = 35;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: SharedDefines.h.
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;

// ───────────────────────────── npc_bartleby ─────────────────────────────

/// Beat Bartleby. upstream: `QUEST_BEAT`.
const QUEST_BEAT: u32 = 1640;

/// Whether a hit of `damage` ends the bar fight: it would overshoot his pool, or leave him under
/// 15% of it. Both reads are the PRE-hit pool, as upstream's are — `Unit::DealDamageMods` runs
/// ahead of `Unit::DealDamage` — and the threshold is upstream's *integer* percentage, so a blow
/// leaving him at exactly 15% does not end it. (`max_health` is floored at 1: upstream divides by
/// `GetMaxHealth()` unguarded, which is never 0 for a spawned creature.)
///
/// upstream: `npc_bartlebyAI::DamageTaken`'s `damage > m_creature->GetHealth() ||
/// ((m_creature->GetHealth() - damage) * 100 / m_creature->GetMaxHealth() < 15)`.
fn bartleby_yields(damage: u32, health: u32, max_health: u32) -> bool {
    damage > health || u64::from(health - damage) * 100 / u64::from(max_health.max(1)) < 15
}

/// upstream: `npc_bartlebyAI` — the bar patron who throws hands when you accept the quest and
/// concedes (with quest credit) once beaten near death. The blow that would take him under 15% is
/// clamped to leave him on 1 HP, so the brawl always ends in a yield, never a kill.
pub struct BartlebyAi;

impl CreatureScript for BartlebyAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest == QUEST_BEAT {
            // His yield's evade (a combat stop) or his respawn ends it.
            ctx.set_faction_temporary(
                FACTION_ENEMY,
                TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_RESTORE_COMBAT_STOP,
            );
            ctx.attack(player);
        }
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, dealer: ObjectGuid, amount: &mut u32) {
        let health = ctx.health();
        let me = ctx.me();
        if !bartleby_yields(*amount, health, ctx.creature_max_health(me)) {
            return;
        }
        // The blow is clamped to leave him standing on 1 HP — he concedes, he does not die.
        // upstream: `damage = std::min(damage, m_creature->GetHealth() - 1);`
        *amount = (*amount).min(health.saturating_sub(1));
        // Credit goes to whoever landed the blow, not to whoever took the quest — and unguarded by
        // quest status, exactly as upstream (a dealer without quest 1640 in their log gets nothing
        // out of it). upstream: `((Player*)dealer)->AreaExploredOrEventHappens(QUEST_BEAT);`.
        if dealer.is_player() {
            ctx.quest_explored(dealer, QUEST_BEAT);
        }
        ctx.enter_evade();
    }
}

// ───────────────────────────── npc_dashel_stonefist ─────────────────────────────

/// The Missing Diplomat, part 8. upstream: `QUEST_MISSING_DIPLO_PT8`.
const QUEST_MISSING_DIPLO_PT8: u32 = 1447;
/// His thugs. upstream: `NPC_OLD_TOWN_THUG`.
const NPC_OLD_TOWN_THUG: u32 = 4969;
/// Dashel's neutral brawl faction. upstream: `FACTION_NEUTRAL`.
const FACTION_NEUTRAL: u32 = 189;
/// upstream: the `broadcast_text` ids.
const SAY_PROGRESS_1_DAS: u32 = 1961;
const SAY_PROGRESS_2_DAS: u32 = 1712;
const SAY_PROGRESS_3_DAS: u32 = 1713;
const SAY_PROGRESS_4_THU: u32 = 1716;
const SAY_PROGRESS_5_THU: u32 = 1715;
/// He yields at 20% health. upstream: the `GetHealthPercent() <= 20` action.
const DASHEL_YIELD_PCT: f32 = 0.20;
/// Two seconds after the quest is accepted Dashel joins in. upstream: the `DASHEL_START_EVENT`.
const DASHEL_START_DELAY_MS: u32 = 2000;
/// The thugs despawn two minutes out. upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 120000`.
const THUG_DESPAWN_MS: u32 = 120_000;
/// Where the thugs spawn / run to fight / withdraw to. upstream: the three `aThug*Position` sets.
const THUG_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-8_687.311, 446.753, 100.056, 5.126),
    (-8_669.205, 448.44, 99.749, 3.754),
];
const THUG_WAYPOINTS: [(f32, f32, f32); 2] =
    [(-8_684.558, 442.735, 99.48), (-8_675.7, 443.879, 99.642)];
const THUG_RESETS: [(f32, f32, f32); 2] =
    [(-8_686.397, 447.596, 99.994), (-8_669.339, 448.363, 99.74)];
/// `summoned_movement_inform` point ids. upstream: the `MovePoint` ids 1 (attack) and 10 (leave).
const POINT_ATTACK: u32 = 1;
const POINT_WITHDRAW: u32 = 10;

/// upstream: `npc_dashel_stonefistAI` — the Old Town tough: accepting the quest turns him
/// neutral and summons two thugs who run in and pile on. Beat Dashel to 20% and he yields;
/// surviving thugs trade a couple of lines, withdraw, and the quest completes. Death is
/// prevented so the fight always ends in a yield.
#[derive(Default)]
pub struct DashelStonefistAi {
    player: Option<ObjectGuid>,
    /// The summoned thugs (in summon order). upstream: `m_thugs[2]`.
    thugs: Vec<ObjectGuid>,
    thugs_alive: u8,
    /// The quest brawl is live. upstream: `m_questFightStarted`.
    quest_fight: bool,
    /// Counts down to Dashel joining the fight. upstream: `DASHEL_START_EVENT`.
    start_delay_ms: u32,
    /// The post-yield send-off ladder (0 = not running). upstream: `m_phaseThugEventStage`.
    rp: u32,
    rp_ms: u32,
}

impl DashelStonefistAi {
    /// The withdrawing thugs' farewell, then the quest credit. upstream: `HandleEndEvent`.
    fn run_rp(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.rp {
            1 => {
                // Dashel calls them off (spoken whether or not thugs survived).
                ctx.broadcast_text(SAY_PROGRESS_3_DAS, None);
                if self.thugs_alive > 0 {
                    self.rp = 2;
                    self.rp_ms = 3000;
                } else {
                    self.reward(ctx);
                }
            }
            2 => {
                if let Some(&thug) = self.thugs.first() {
                    ctx.broadcast_text_by(thug, SAY_PROGRESS_4_THU, None);
                }
                self.rp = 3;
                self.rp_ms = 1500;
            }
            3 => {
                if let Some(&thug) = self.thugs.get(1) {
                    ctx.broadcast_text_by(thug, SAY_PROGRESS_5_THU, None);
                }
                self.rp = 4;
                self.rp_ms = 1000;
            }
            4 => {
                // The thugs withdraw to their corners (point 10 → despawn on arrival).
                for (index, &thug) in self.thugs.clone().iter().enumerate() {
                    if let Some(&(x, y, z)) = THUG_RESETS.get(index.min(1)) {
                        ctx.move_summon_to(thug, x, y, z, POINT_WITHDRAW);
                    }
                }
                self.rp = 5;
                self.rp_ms = 2500;
            }
            _ => self.reward(ctx),
        }
    }

    fn reward(&mut self, ctx: &mut ScriptCtx<'_>) {
        if let Some(player) = self.player {
            // Solo credit: upstream is `AreaExploredOrEventHappens`, not the group fan-out.
            ctx.quest_explored(player, QUEST_MISSING_DIPLO_PT8);
        }
        self.rp = 0;
        self.quest_fight = false;
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
    }
}

impl CreatureScript for DashelStonefistAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Only a clean (non-event) reset wipes state; mid-event combat ends are the yield path.
        if self.quest_fight || self.rp != 0 {
            return;
        }
        *self = Self::default();
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest != QUEST_MISSING_DIPLO_PT8 {
            return;
        }
        self.player = Some(player);
        self.quest_fight = true;
        self.start_delay_ms = DASHEL_START_DELAY_MS;
        ctx.broadcast_text(SAY_PROGRESS_1_DAS, Some(player));
        ctx.set_faction_temporary(FACTION_NEUTRAL, TEMPFACTION_RESTORE_RESPAWN);
        ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
        for &(x, y, z, o) in &THUG_SPAWNS {
            ctx.summon_at(
                NPC_OLD_TOWN_THUG,
                (x, y, z, o),
                TempSpawn::timed_ooc_or_dead(THUG_DESPAWN_MS),
                None,
                None,
            );
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Each thug runs to its fighting spot; the attack opens on arrival.
        if entry == NPC_OLD_TOWN_THUG {
            let index = self.thugs.len().min(1);
            self.thugs.push(summon);
            self.thugs_alive += 1;
            if let Some(&(x, y, z)) = THUG_WAYPOINTS.get(index) {
                ctx.move_summon_to(summon, x, y, z, POINT_ATTACK);
            }
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        match point {
            POINT_ATTACK => {
                if let Some(player) = self.player {
                    ctx.start_attack(summon, player);
                }
            }
            POINT_WITHDRAW => ctx.remove_summon(summon),
            _ => {}
        }
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry == NPC_OLD_TOWN_THUG {
            self.thugs_alive = self.thugs_alive.saturating_sub(1);
            self.thugs.retain(|&t| t != summon);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The send-off ladder runs after the yield, out of combat.
        if self.rp != 0 {
            if ctx.victim().is_some() {
                return;
            }
            if self.rp_ms > diff {
                self.rp_ms -= diff;
            } else {
                self.run_rp(ctx);
            }
            return;
        }
        // Dashel joins the fight two seconds in.
        if self.start_delay_ms != 0 {
            if self.start_delay_ms > diff {
                self.start_delay_ms -= diff;
                return;
            }
            self.start_delay_ms = 0;
            if let Some(player) = self.player {
                ctx.set_death_prevention(true);
                ctx.attack(player);
            }
        }
        // Yield at 20% during the quest brawl.
        if self.quest_fight && ctx.victim().is_some() && ctx.health_pct() <= DASHEL_YIELD_PCT {
            ctx.broadcast_text(SAY_PROGRESS_2_DAS, None);
            ctx.set_death_prevention(false);
            ctx.set_faction_temporary(FACTION_FRIENDLY, TEMPFACTION_RESTORE_RESPAWN);
            ctx.stop_combat();
            for &thug in &self.thugs.clone() {
                ctx.set_creature_faction_temporary(
                    thug,
                    FACTION_FRIENDLY,
                    TEMPFACTION_RESTORE_RESPAWN,
                );
            }
            self.quest_fight = false;
            self.rp = 1;
            self.rp_ms = 2000;
        }
    }
}

// ─────────────────────────── Great Masquerade shared ───────────────────────────

/// `UNIT_NPC_FLAG_GOSSIP`. upstream: SharedDefines.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `UNIT_STAND_STATE_STAND` / `_DEAD` / `_KNEEL`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_KNEEL: u8 = 8;
/// `EMOTE_ONESHOT_*`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_KNEEL: u32 = 16;
const EMOTE_ONESHOT_POINT: u32 = 25;
const EMOTE_ONESHOT_SALUTE: u32 = 66;
const EMOTE_ONESHOT_LIFTOFF: u32 = 254;
/// `UNIT_FLAG_UNINTERACTIBLE`. upstream: Unit.h.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;

/// The event's fixed cast members (permanent Stormwind spawns the script poses).
/// upstream: `world_eastern_kingdoms.h` `NPC_*`.
const NPC_WINDSOR: u32 = 12_580;
const NPC_JONATHAN: u32 = 466;
const NPC_WRYNN: u32 = 1_747;
const NPC_BOLVAR: u32 = 1_748;
const NPC_PRESTOR: u32 = 1_749;

// ───────────────────────────── npc_squire_rowe ─────────────────────────────

/// Stormwind Rendezvous. upstream: `QUEST_STORMWIND_RENDEZVOUS`.
const QUEST_STORMWIND_RENDEZVOUS: u32 = 6402;
/// The Great Masquerade. upstream: `QUEST_THE_GREAT_MASQUERADE`.
const QUEST_THE_GREAT_MASQUERADE: u32 = 6403;
/// upstream: the `SAY_*` `script_texts`.
const SAY_SIGNAL_SENT: i32 = -1_000_822;
const SAY_DISMOUNT: i32 = -1_000_823;
const SAY_WELCOME: i32 = -1_000_824;
/// The "signal Windsor" gossip line, as a `gossip_texts` id resolved per session locale.
/// upstream: `GOSSIP_ITEM_WINDSOR` (-3000106).
const GOSSIP_ITEM_WINDSOR: i32 = -3_000_106;
/// upstream: `GOSSIP_TEXT_ID_DEFAULT` / `_PROGRESS` / `_START`.
const GOSSIP_TEXT_DEFAULT: u32 = 9063;
const GOSSIP_TEXT_PROGRESS: u32 = 9064;
const GOSSIP_TEXT_START: u32 = 9065;
/// Where Rowe summons Windsor (mounted) and where Windsor rides before dismounting.
/// upstream: `aWindsorSpawnLoc` / `aWindsorMoveLoc`.
const ROWE_WINDSOR_SPAWN: (f32, f32, f32, f32) = (-9_145.68, 373.79, 90.64, 0.0);
const ROWE_WINDSOR_MOVE: (f32, f32, f32) = (-9_050.39, 443.55, 93.05);
/// The blue firework Rowe sends up as the signal. upstream: `SPELL_BLUE_FIREWORK`.
const SPELL_BLUE_FIREWORK: u32 = 11_540;
/// Windsor sends his horse off once he is down from it. upstream: `SPELL_DISMISS_HORSE`.
const SPELL_DISMISS_HORSE: u32 = 20_000;
/// Windsor's facing once dismounted. upstream: `SetFacingTo(1.5636f)`.
const WINDSOR_DISMOUNT_FACING: f32 = 1.5636;
/// The point id Rowe walks the summoned Windsor to (its arrival opens the dialogue).
const WINDSOR_ARRIVE_POINT: u32 = 1;

/// upstream: `npc_squire_roweAI` — the SI:7 squire. On the signal gossip he marches (escort
/// path 17804), kneels, fires a blue firework, and summons Marshal Windsor, who rides in,
/// dismounts, and greets the player — handing over `QUEST_THE_GREAT_MASQUERADE`. The intro
/// `DialogueHelper` (`aIntroDialogue`) is flattened into the linear `play_beat` ladder.
#[derive(Default)]
pub struct SquireRoweAi {
    /// The summoned Marshal Windsor (the intro speaker). upstream: `m_windsorGuid`.
    windsor: Option<ObjectGuid>,
    /// The intro ladder has opened (guards the arrival re-trigger). upstream: the
    /// `STATE_ESCORT_PAUSED` check before `StartNextDialogueText`.
    dialogue_started: bool,
    /// The next intro beat to play (`None` = idle/done). upstream: `DialogueHelper`'s position.
    next_beat: Option<u8>,
    /// Counts down to the next intro beat. upstream: the `DialogueHelper` timer.
    dialogue_ms: u32,
}

impl SquireRoweAi {
    /// Whether the rendezvous is live (Windsor still on the field).
    /// upstream: `IsStormwindQuestActive`.
    fn event_active(&self) -> bool {
        self.windsor.is_some()
    }

    /// Arms the wait to intro beat `next`.
    fn arm(&mut self, next: u8, ms: u32) {
        self.next_beat = Some(next);
        self.dialogue_ms = ms;
    }

    /// Plays flattened `aIntroDialogue` beat `idx` (Windsor is the only speaker/actor).
    /// upstream: `JustDidDialogueStep` + the helper's auto-`DoScriptText`.
    fn play_beat(&mut self, ctx: &mut ScriptCtx<'_>, idx: u8) {
        let Some(windsor) = self.windsor else {
            self.next_beat = None;
            return;
        };
        match idx {
            // {NPC_WINDSOR, 0, 3000} — let Windsor ride in.
            0 => self.arm(1, 3000),
            // {NPC_WINDSOR_MOUNT, 0, 1000} — off the horse, face forward and send it off.
            // upstream: `windsor->Unmount()` + `SetFacingTo(1.5636f)` +
            // `CastSpell(windsor, SPELL_DISMISS_HORSE, TRIGGERED_NONE)`.
            1 => {
                ctx.set_creature_mount(windsor, 0);
                ctx.set_creature_facing(windsor, WINDSOR_DISMOUNT_FACING);
                ctx.creature_cast(windsor, windsor, SPELL_DISMISS_HORSE);
                self.arm(2, 1000);
            }
            // {SAY_DISMOUNT, NPC_WINDSOR, 2000}
            2 => {
                ctx.creature_text(windsor, SAY_DISMOUNT, None);
                self.arm(3, 2000);
            }
            // {QUEST_STORMWIND_RENDEZVOUS, 0, 2000} — face the player.
            3 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.set_creature_facing_to(windsor, player);
                }
                self.arm(4, 2000);
            }
            // {QUEST_THE_GREAT_MASQUERADE, 0, 0} — greet, become a questgiver, resume the walk.
            _ => {
                if let Some(player) = ctx.escort_player() {
                    ctx.creature_text(windsor, SAY_WELCOME, Some(player));
                }
                ctx.set_creature_npc_flag(windsor, NPC_FLAG_QUESTGIVER, true);
                ctx.set_escort_paused(false);
                self.next_beat = None;
            }
        }
    }
}

impl CreatureScript for SquireRoweAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello_npc_squire_rowe — offer the signal only in the 6402→6403 window.
        let rendezvous = ctx.quest_status(player, QUEST_STORMWIND_RENDEZVOUS);
        let between = (rendezvous == world_core::quests::status::COMPLETE
            && !ctx.quest_rewarded(player, QUEST_STORMWIND_RENDEZVOUS))
            || (ctx.quest_rewarded(player, QUEST_STORMWIND_RENDEZVOUS)
                && ctx.quest_status(player, QUEST_THE_GREAT_MASQUERADE)
                    != world_core::quests::status::COMPLETE);
        if between {
            if self.event_active() {
                ctx.send_gossip_menu(player, GOSSIP_TEXT_PROGRESS, &[]);
            } else {
                ctx.send_gossip_menu_ids(
                    player,
                    GOSSIP_TEXT_START,
                    &[GossipRowId::new(
                        gossip_icon::CHAT,
                        GOSSIP_ITEM_WINDSOR,
                        gossip_sender::MAIN,
                        gossip_action::INFO_DEF + 1,
                    )],
                );
            }
        } else {
            ctx.send_gossip_menu(player, GOSSIP_TEXT_DEFAULT, &[]);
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
        // upstream: GossipSelect_npc_squire_rowe — only the signal item is ever shown. The close is
        // upstream's own `CLOSE_GOSSIP_MENU()`, inside the matched arm and after the escort starts;
        // the engine no longer closes for anyone.
        if action != gossip_action::INFO_DEF + 1 || self.event_active() {
            return;
        }
        self.dialogue_started = false;
        self.next_beat = None;
        // upstream: `roweAi->Start(true, player, nullptr, true, false)` — runs, instant respawn.
        ctx.start_escort_with(Some(player), 0, 0, EscortStart::RUN_INSTANT_RESPAWN);
        ctx.close_gossip(player);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            3 => ctx.set_stand_state(STAND_STATE_KNEEL),
            4 => {
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_BLUE_FIREWORK, CAST_TRIGGERED)`.
                ctx.cast_triggered_at_self(SPELL_BLUE_FIREWORK);
                ctx.set_stand_state(STAND_STATE_STAND);
                // Summon Windsor and ride him to the meeting spot (its arrival opens the intro).
                let windsor = ctx.summon_at(
                    NPC_WINDSOR,
                    ROWE_WINDSOR_SPAWN,
                    TempSpawn::corpse(),
                    None,
                    None,
                );
                // upstream: `windsor->SetWalk(false)` (on the summon and again in `JustSummoned`)
                // + `MovePoint(1, aWindsorMoveLoc)`.
                ctx.set_creature_walk(windsor, false);
                ctx.move_summon_to(
                    windsor,
                    ROWE_WINDSOR_MOVE.0,
                    ROWE_WINDSOR_MOVE.1,
                    ROWE_WINDSOR_MOVE.2,
                    WINDSOR_ARRIVE_POINT,
                );
                self.windsor = Some(windsor);
            }
            7 => {
                ctx.script_text(SAY_SIGNAL_SENT, None);
                ctx.set_escort_paused(true);
            }
            _ => {}
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // Windsor reached the meeting spot — open the intro dialogue (once).
        if point == WINDSOR_ARRIVE_POINT && self.windsor == Some(summon) && !self.dialogue_started {
            self.dialogue_started = true;
            self.play_beat(ctx, 0);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Drop the event once Windsor leaves (he despawns at the end of the Masquerade). The
        // upstream clears this in SummonedCreatureDespawn; we poll, lacking that hook.
        if let Some(windsor) = self.windsor
            && !ctx.unit_exists(windsor)
        {
            self.windsor = None;
            self.dialogue_started = false;
            self.next_beat = None;
        }
        // The intro dialogue ladder.
        if let Some(idx) = self.next_beat {
            if self.dialogue_ms > diff {
                self.dialogue_ms -= diff;
            } else {
                self.play_beat(ctx, idx);
            }
        }
    }
}

// ───────────────────────────── npc_reginald_windsor ─────────────────────────────

/// upstream: the `SAY_*` / `EMOTE_*` `script_texts` (the negative ids auto-spoken by the
/// dialogue helper; the emote-typed rows render as `%s …` text emotes).
const SAY_WINDSOR_QUEST_ACCEPT: i32 = -1_000_825;
const SAY_WINDSOR_GET_READY: i32 = -1_000_826;
const SAY_PRESTOR_SIEZE: i32 = -1_000_827;
const SAY_JON_DIALOGUE_1: i32 = -1_000_828;
const SAY_WINDSOR_DIALOGUE_2: i32 = -1_000_829;
const SAY_WINDSOR_DIALOGUE_3: i32 = -1_000_830;
const EMOTE_CONTEMPLATION: i32 = -1_000_831;
const SAY_JON_DIALOGUE_4: i32 = -1_000_832;
const SAY_JON_DIALOGUE_5: i32 = -1_000_833;
const SAY_WINDSOR_DIALOGUE_6: i32 = -1_000_834;
const SAY_WINDSOR_DIALOGUE_7: i32 = -1_000_835;
const SAY_JON_DIALOGUE_8: i32 = -1_000_836;
const SAY_JON_DIALOGUE_9: i32 = -1_000_837;
const SAY_JON_DIALOGUE_10: i32 = -1_000_838;
const SAY_JON_DIALOGUE_11: i32 = -1_000_839;
const SAY_WINDSOR_DIALOGUE_12: i32 = -1_000_840;
const SAY_WINDSOR_DIALOGUE_13: i32 = -1_000_841;
const SAY_WINDSOR_BEFORE_KEEP: i32 = -1_000_849;
const SAY_WINDSOR_TO_KEEP: i32 = -1_000_850;
const SAY_WINDSOR_KEEP_1: i32 = -1_000_851;
const SAY_BOLVAR_KEEP_2: i32 = -1_000_852;
const SAY_WINDSOR_KEEP_3: i32 = -1_000_853;
const EMOTE_PRESTOR_LAUGH: i32 = -1_000_854;
const SAY_PRESTOR_KEEP_4: i32 = -1_000_855;
const SAY_PRESTOR_KEEP_5: i32 = -1_000_856;
const SAY_WINDSOR_KEEP_6: i32 = -1_000_857;
const EMOTE_WINDSOR_TABLETS: i32 = -1_000_858;
const SAY_WINDSOR_KEEP_7: i32 = -1_000_859;
const SAY_WINDSOR_KEEP_8: i32 = -1_000_860;
const EMOTE_WINDSOR_READ: i32 = -1_000_861;
const EMOTE_BOLVAR_GASP: i32 = -1_000_862;
const SAY_PRESTOR_KEEP_9: i32 = -1_000_863;
const SAY_BOLVAR_KEEP_10: i32 = -1_000_864;
const SAY_PRESTOR_KEEP_11: i32 = -1_000_865;
const SAY_WINDSOR_KEEP_12: i32 = -1_000_866;
const SAY_PRESTOR_KEEP_13: i32 = -1_000_867;
const SAY_PRESTOR_KEEP_14: i32 = -1_000_868;
const SAY_BOLVAR_KEEP_15: i32 = -1_000_869;
const SAY_WINDSOR_KEEP_16: i32 = -1_000_870;
const EMOTE_WINDSOR_DIE: i32 = -1_000_871;
const EMOTE_GUARD_TRANSFORM: i32 = -1_000_872;

/// The "end the masquerade" gossip line, as a `gossip_texts` id resolved per session locale.
/// upstream: `GOSSIP_ITEM_REGINALD` (-3000107).
const GOSSIP_ITEM_REGINALD: i32 = -3_000_107;
/// upstream: `GOSSIP_TEXT_ID_MASQUERADE`.
const GOSSIP_TEXT_MASQUERADE: u32 = 5633;

/// upstream: the `SPELL_*` ids. Onyxia's transform/death/despawn and Windsor's read are
/// cosmetic visuals here (the death is faked separately); the combat spells are real.
const SPELL_ONYXIA_TRANSFORM: u32 = 20_409;
const SPELL_WINDSOR_READ: u32 = 20_358;
const SPELL_WINDSOR_DEATH: u32 = 20_465;
const SPELL_ONYXIA_DESPAWN: u32 = 20_466;
const SPELL_WINDSOR_INSPIRATION: u32 = 20_273;
const SPELL_HAMMER_OF_JUSTICE: u32 = 10_308;
const SPELL_SHIELD_WALL: u32 = 871;
const SPELL_STRONG_CLEAVE: u32 = 8_255;

/// The Royal Guards Windsor summons at the gates. upstream: `NPC_GUARD_ROYAL`.
const NPC_GUARD_ROYAL: u32 = 1_756;
/// What the Keep's Royal Guards become when Onyxia turns them. upstream: `NPC_GUARD_ONYXIA`.
const NPC_GUARD_ONYXIA: u32 = 12_739;
/// How many guards march to the gates. upstream: `MAX_ROYAL_GUARDS`.
const MAX_ROYAL_GUARDS: usize = 6;
/// Bolvar's combat faction while he fights Onyxia's brood. upstream: `SetFactionTemporary(11)`.
const FACTION_BOLVAR_FIGHT: u32 = 11;
/// How far a fixed cast member is searched from Windsor (the `GetSingleCreatureFromStorage`
/// stand-in). The keep speakers stand beside Windsor when he reaches the throne.
const SPEAKER_RANGE: f32 = 100.0;
/// How far the Keep's Royal Guards are gathered for Onyxia's transform. upstream: the `25.0f`
/// grid search around Wrynn (taken from Windsor, who stands beside Wrynn at the throne).
const KEEP_GUARD_RANGE: f32 = 40.0;
/// The guards' despawn budget (3 min covers the gate choreography). upstream: `180000`.
const GUARD_DESPAWN_MS: u32 = 180_000;

/// Where the six Royal Guards spawn at the gates (x, y, z, facing). upstream: `aGuardLocations`.
const GUARD_LOCATIONS: [(f32, f32, f32, f32); MAX_ROYAL_GUARDS] = [
    (-8_968.51, 512.556, 96.352, 3.849), // right - left
    (-8_969.78, 515.012, 96.593, 3.955), // right - middle
    (-8_972.41, 518.228, 96.594, 4.281), // right - right
    (-8_965.17, 508.565, 96.352, 3.825), // left - right
    (-8_962.96, 506.583, 96.593, 3.802), // left - middle
    (-8_961.08, 503.828, 96.593, 3.465), // left - left
];

/// The scripted move targets (x, y, z). upstream: `aMoveLocations`.
const MOVE_LOCATIONS: [(f32, f32, f32); 9] = [
    (-8_967.96, 510.008, 96.351),   // 0 Jonathan to the gate centre
    (-8_959.44, 505.424, 96.595),   // 1 guard left-middle kneel
    (-8_957.67, 507.056, 96.595),   // 2 guard left-right kneel
    (-8_970.68, 519.252, 96.595),   // 3 guard right-middle kneel
    (-8_969.1, 520.395, 96.595),    // 4 guard right-left kneel
    (-8_974.59, 516.213, 96.59),    // 5 Jonathan kneel
    (-8_505.77, 338.312, 120.886),  // 6 Wrynn to safety
    (-8_448.69, 337.074, 121.33),   // 7 Bolvar to Onyxia
    (-8_448.279, 338.398, 121.329), // 8 Bolvar kneel
];

/// The facings the kneeling gate guards take. upstream: the `SetFacingTo` in
/// `SummonedMovementInform`.
const GUARD_FACE_LEFT: f32 = 2.234;
const GUARD_FACE_RIGHT: f32 = 5.375;

/// Who speaks a Masquerade line (resolved to a guid at play time). A `None` `say` makes the
/// beat a pure action marker (the positive-id `DialogueEntry` rows). upstream: the dialogue
/// `sayerEntry`.
#[derive(Clone, Copy)]
enum Speaker {
    Windsor,
    Jonathan,
    Prestor,
    Bolvar,
}

/// The scripted side effect of a Masquerade beat. upstream: the `JustDidDialogueStep` cases.
#[derive(Clone, Copy)]
enum Act {
    None,
    /// Windsor faces a fixed angle. upstream: `m_creature->SetFacingTo`.
    WindsorFace(f32),
    /// Begin the gates escort. upstream: `Start(false, player)`.
    StartEscort,
    /// Jonathan faces right; the right-flank guards kneel/move. upstream: `SAY_JON_DIALOGUE_8`.
    GuardsRightSet,
    /// Jonathan faces left; the left-flank guards kneel/move. upstream: `SAY_JON_DIALOGUE_9`.
    GuardsLeftSet,
    JonathanFaceWindsor,
    JonathanSalute,
    JonathanMoveKneel,
    JonathanFaceKneel,
    WindsorFaceJonathan,
    WindsorPoint,
    /// Stop the guard inspiration aura and resume the walk. upstream: `NPC_WINDSOR`.
    RemoveInspirationResume,
    /// Open the Keep gossip. upstream: `SAY_WINDSOR_BEFORE_KEEP`.
    KeepReady,
    ResumeEscort,
    /// Drop the Keep NPCs' questgiver/gossip during the event. upstream: `NPC_WRYNN`.
    RemoveKeepFlags,
    /// Wrynn flees; gather the Keep's Royal Guards. upstream: `SAY_BOLVAR_KEEP_2`.
    WrynnFleeCollect,
    WindsorCastRead,
    /// Onyxia is revealed. upstream: `EMOTE_BOLVAR_GASP`.
    OnyxiaTransform,
    /// Bolvar advances on Onyxia. upstream: `SAY_PRESTOR_KEEP_9` / `NPC_GUARD_ONYXIA`.
    BolvarMoveHelp,
    /// Bolvar turns and takes a fighting faction. upstream: `SAY_BOLVAR_KEEP_10`.
    BolvarFaceLaughFaction,
    /// Turn the gathered guards into Onyxia's brood. upstream: `SAY_PRESTOR_KEEP_11`.
    TransformGuards,
    OnyxiaKillWindsor,
    WindsorKneel,
    WindsorFakeDeath,
    OnyxiaLiftoff,
    BolvarMoveKneel,
    /// Bolvar kneels; Windsor's last words; reward the quest. upstream: `SAY_BOLVAR_KEEP_15`.
    BolvarKneelReward,
    /// Reset the Keep and despawn Windsor. upstream: `NPC_GUARD_PATROLLER`.
    ResetAll,
}

/// One Masquerade dialogue beat. `say` is auto-spoken (the negative-id rows); `act` runs its
/// side effect; `delay` is the wait to the next beat (0 = the ladder parks until an escort
/// waypoint, the gossip, or the guard-death poll resumes it). upstream: `DialogueEntry`.
#[derive(Clone, Copy)]
struct Beat {
    say: Option<(Speaker, i32)>,
    act: Act,
    delay: u32,
}

const fn say(speaker: Speaker, text: i32, act: Act, delay: u32) -> Beat {
    Beat {
        say: Some((speaker, text)),
        act,
        delay,
    }
}

const fn mark(act: Act, delay: u32) -> Beat {
    Beat {
        say: None,
        act,
        delay,
    }
}

/// The full Masquerade, `aMasqueradeDialogue` flattened to an indexed ladder. The resume
/// points (`LADDER_*`) are the entries the escort waypoints, the gossip, and the guard-death
/// poll jump to. upstream: `aMasqueradeDialogue`.
const MASQUERADE: &[Beat] = &[
    say(Speaker::Windsor, SAY_WINDSOR_QUEST_ACCEPT, Act::None, 7000),
    say(
        Speaker::Windsor,
        SAY_WINDSOR_GET_READY,
        Act::WindsorFace(0.6),
        6000,
    ),
    say(Speaker::Prestor, SAY_PRESTOR_SIEZE, Act::StartEscort, 0),
    // — gates event (resumes at wp2) —
    say(Speaker::Jonathan, SAY_JON_DIALOGUE_1, Act::None, 5000), // LADDER_JON_1 = 3
    say(Speaker::Windsor, SAY_WINDSOR_DIALOGUE_2, Act::None, 6000),
    say(Speaker::Windsor, SAY_WINDSOR_DIALOGUE_3, Act::None, 5000),
    say(Speaker::Jonathan, EMOTE_CONTEMPLATION, Act::None, 3000),
    say(Speaker::Jonathan, SAY_JON_DIALOGUE_4, Act::None, 6000),
    say(Speaker::Jonathan, SAY_JON_DIALOGUE_5, Act::None, 7000),
    say(Speaker::Windsor, SAY_WINDSOR_DIALOGUE_6, Act::None, 8000),
    say(Speaker::Windsor, SAY_WINDSOR_DIALOGUE_7, Act::None, 6000),
    say(
        Speaker::Jonathan,
        SAY_JON_DIALOGUE_8,
        Act::GuardsRightSet,
        7000,
    ),
    say(
        Speaker::Jonathan,
        SAY_JON_DIALOGUE_9,
        Act::GuardsLeftSet,
        6000,
    ),
    say(
        Speaker::Jonathan,
        SAY_JON_DIALOGUE_10,
        Act::JonathanFaceWindsor,
        5000,
    ),
    mark(Act::JonathanSalute, 4000),
    say(Speaker::Jonathan, SAY_JON_DIALOGUE_11, Act::None, 3000),
    mark(Act::JonathanMoveKneel, 6000),
    mark(Act::JonathanFaceKneel, 3000),
    say(
        Speaker::Windsor,
        SAY_WINDSOR_DIALOGUE_12,
        Act::WindsorFaceJonathan,
        5000,
    ),
    say(
        Speaker::Windsor,
        SAY_WINDSOR_DIALOGUE_13,
        Act::WindsorFace(0.08),
        3000,
    ),
    mark(Act::WindsorPoint, 3000),
    mark(Act::RemoveInspirationResume, 0),
    // — resumes at wp23 —
    mark(Act::None, 3000), // LADDER_GUARD_ROYAL = 22
    say(Speaker::Windsor, SAY_WINDSOR_BEFORE_KEEP, Act::KeepReady, 0),
    // — resumes from the Keep gossip —
    say(Speaker::Windsor, SAY_WINDSOR_TO_KEEP, Act::None, 4000), // LADDER_TO_KEEP = 24
    mark(Act::ResumeEscort, 0),
    // — Keep event (resumes at wp26) —
    mark(Act::RemoveKeepFlags, 3000), // LADDER_WRYNN = 26
    say(Speaker::Windsor, SAY_WINDSOR_KEEP_1, Act::None, 3000),
    say(
        Speaker::Bolvar,
        SAY_BOLVAR_KEEP_2,
        Act::WrynnFleeCollect,
        2000,
    ),
    say(Speaker::Windsor, SAY_WINDSOR_KEEP_3, Act::None, 4000),
    say(Speaker::Prestor, EMOTE_PRESTOR_LAUGH, Act::None, 4000),
    say(Speaker::Prestor, SAY_PRESTOR_KEEP_4, Act::None, 9000),
    say(Speaker::Prestor, SAY_PRESTOR_KEEP_5, Act::None, 7000),
    say(Speaker::Windsor, SAY_WINDSOR_KEEP_6, Act::None, 6000),
    say(Speaker::Windsor, EMOTE_WINDSOR_TABLETS, Act::None, 6000),
    say(Speaker::Windsor, SAY_WINDSOR_KEEP_7, Act::None, 4000),
    say(Speaker::Windsor, SAY_WINDSOR_KEEP_8, Act::None, 5000),
    say(Speaker::Windsor, EMOTE_WINDSOR_READ, Act::None, 3000),
    mark(Act::WindsorCastRead, 10000),
    say(
        Speaker::Bolvar,
        EMOTE_BOLVAR_GASP,
        Act::OnyxiaTransform,
        3000,
    ),
    say(
        Speaker::Prestor,
        SAY_PRESTOR_KEEP_9,
        Act::BolvarMoveHelp,
        4000,
    ),
    say(
        Speaker::Bolvar,
        SAY_BOLVAR_KEEP_10,
        Act::BolvarFaceLaughFaction,
        3000,
    ),
    say(
        Speaker::Prestor,
        SAY_PRESTOR_KEEP_11,
        Act::TransformGuards,
        2000,
    ),
    mark(Act::OnyxiaKillWindsor, 1500),
    mark(Act::WindsorKneel, 400),
    say(
        Speaker::Windsor,
        SAY_WINDSOR_KEEP_12,
        Act::WindsorFakeDeath,
        4000,
    ),
    say(Speaker::Prestor, SAY_PRESTOR_KEEP_14, Act::OnyxiaLiftoff, 0),
    // — resumes when Onyxia's guards are all dead —
    mark(Act::BolvarMoveHelp, 14_000), // LADDER_GUARD_ONYXIA = 47
    mark(Act::BolvarMoveKneel, 2000),
    say(
        Speaker::Bolvar,
        SAY_BOLVAR_KEEP_15,
        Act::BolvarKneelReward,
        6000,
    ),
    mark(Act::ResetAll, 0),
];

/// The ladder index the gates escort resumes the dialogue at after waypoint 2.
const LADDER_JON_1: usize = 3;
/// After waypoint 23 (the city guards line).
const LADDER_GUARD_ROYAL: usize = 22;
/// From the Keep gossip ("…end this masquerade!").
const LADDER_TO_KEEP: usize = 24;
/// After waypoint 26 (Windsor reaches the throne).
const LADDER_WRYNN: usize = 26;
/// When every transformed guard is dead.
const LADDER_GUARD_ONYXIA: usize = 47;

/// upstream: `npc_reginald_windsorAI` — the Marshal himself. Accepting the Masquerade starts
/// the gates choreography (6 summoned Royal Guards, Jonathan's salute), then the march to the
/// Keep where he reads the writ exposing Lady Prestor as Onyxia, who kills him as Bolvar
/// rallies. The two `DialogueHelper` tables are one flattened `MASQUERADE` ladder; the Keep
/// speakers (Jonathan/Wrynn/Bolvar/Prestor) are the fixed Stormwind spawns, resolved by
/// proximity.
#[derive(Default)]
pub struct ReginaldWindsorAi {
    /// The quest taker, credited at the finale. upstream: `m_playerGuid`.
    player: Option<ObjectGuid>,
    /// The next ladder beat to play (`None` = parked/idle). upstream: `DialogueHelper`.
    ladder_next: Option<usize>,
    /// Counts down to the next ladder beat. upstream: the helper timer.
    step_ms: u32,
    /// The Keep gossip is offered. upstream: `m_isKeepReady`.
    keep_ready: bool,
    /// The six gate Royal Guards Windsor summons. upstream: `m_guardsGuid`.
    guards: [Option<ObjectGuid>; MAX_ROYAL_GUARDS],
    /// The Keep's Royal Guards, turned into Onyxia's brood. upstream: `m_lRoyalGuardsGuidList`.
    keep_guards: Vec<ObjectGuid>,
    /// Polls the brood for death to resume the finale (0 = off). upstream: `m_guardCheckTimer`.
    guard_check_ms: u32,
    /// upstream: `m_hammerTimer` / `m_cleaveTimer`.
    hammer_ms: u32,
    cleave_ms: u32,
}

impl ReginaldWindsorAi {
    /// Resumes (or starts) the ladder at `idx` on the next tick. upstream:
    /// `StartNextDialogueText`.
    fn start_ladder(&mut self, idx: usize) {
        self.ladder_next = Some(idx);
        self.step_ms = 1;
    }

    /// Plays ladder beat `idx`: auto-say (if any), the side effect, then arm the next beat.
    /// upstream: `DoNextDialogueStep`.
    fn process_beat(&mut self, ctx: &mut ScriptCtx<'_>, idx: usize) {
        let Some(beat) = MASQUERADE.get(idx).copied() else {
            self.ladder_next = None;
            return;
        };
        if let Some((speaker, text)) = beat.say
            && let Some(guid) = resolve_speaker(ctx, speaker)
        {
            ctx.creature_text(guid, text, None);
        }
        self.do_act(ctx, beat.act);
        if beat.delay == 0 {
            self.ladder_next = None;
        } else {
            self.ladder_next = Some(idx + 1);
            self.step_ms = beat.delay;
        }
    }

    /// Runs a beat's scripted side effect. upstream: the `JustDidDialogueStep` switch.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per dialogue beat, mirroring the C++ switch"
    )]
    fn do_act(&mut self, ctx: &mut ScriptCtx<'_>, act: Act) {
        match act {
            Act::None => {}
            Act::WindsorFace(o) => ctx.set_facing(o),
            Act::StartEscort => {
                if let Some(player) = self.player {
                    ctx.start_escort(Some(player), 0);
                }
            }
            Act::GuardsRightSet => {
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.set_creature_facing(jon, GUARD_FACE_RIGHT);
                }
                if let Some(g) = self.guards[5] {
                    ctx.set_creature_facing(g, GUARD_FACE_LEFT);
                    ctx.set_creature_stand_state(g, STAND_STATE_KNEEL);
                }
                if let Some(g) = self.guards[4] {
                    let (x, y, z) = MOVE_LOCATIONS[1];
                    ctx.move_summon_to(g, x, y, z, 1);
                }
                if let Some(g) = self.guards[3] {
                    let (x, y, z) = MOVE_LOCATIONS[2];
                    ctx.move_summon_to(g, x, y, z, 2);
                }
            }
            Act::GuardsLeftSet => {
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.set_creature_facing(jon, GUARD_FACE_LEFT);
                }
                if let Some(g) = self.guards[2] {
                    ctx.set_creature_facing(g, GUARD_FACE_RIGHT);
                    ctx.set_creature_stand_state(g, STAND_STATE_KNEEL);
                }
                if let Some(g) = self.guards[1] {
                    let (x, y, z) = MOVE_LOCATIONS[3];
                    ctx.move_summon_to(g, x, y, z, 3);
                }
                if let Some(g) = self.guards[0] {
                    let (x, y, z) = MOVE_LOCATIONS[4];
                    ctx.move_summon_to(g, x, y, z, 4);
                }
            }
            Act::JonathanFaceWindsor => {
                let me = ctx.me();
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.set_creature_facing_to(jon, me);
                }
            }
            Act::JonathanSalute => {
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.creature_emote(jon, EMOTE_ONESHOT_SALUTE);
                }
            }
            Act::JonathanMoveKneel => {
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    let (x, y, z) = MOVE_LOCATIONS[5];
                    // upstream: `jonathan->SetWalk(true)` + `MovePoint(0, aMoveLocations[5])`.
                    ctx.set_creature_walk(jon, true);
                    ctx.move_creature_to(jon, x, y, z);
                }
            }
            Act::JonathanFaceKneel => {
                let me = ctx.me();
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.set_creature_facing_to(jon, me);
                    ctx.set_creature_stand_state(jon, STAND_STATE_KNEEL);
                }
            }
            Act::WindsorFaceJonathan => {
                let me = ctx.me();
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.set_creature_facing_to(me, jon);
                }
            }
            Act::WindsorPoint => ctx.emote(EMOTE_ONESHOT_POINT),
            Act::RemoveInspirationResume => {
                ctx.remove_aura(SPELL_WINDSOR_INSPIRATION);
                ctx.set_escort_paused(false);
            }
            Act::KeepReady => {
                self.keep_ready = true;
                ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
            }
            Act::ResumeEscort => ctx.set_escort_paused(false),
            Act::RemoveKeepFlags => {
                if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                    ctx.set_creature_npc_flag(
                        prestor,
                        NPC_FLAG_GOSSIP | NPC_FLAG_QUESTGIVER,
                        false,
                    );
                }
                if let Some(wrynn) = ctx.nearest_creature(NPC_WRYNN, SPEAKER_RANGE) {
                    ctx.set_creature_npc_flag(wrynn, NPC_FLAG_QUESTGIVER, false);
                }
                if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                    ctx.set_creature_npc_flag(bolvar, NPC_FLAG_QUESTGIVER, false);
                }
            }
            Act::WrynnFleeCollect => {
                if let Some(wrynn) = ctx.nearest_creature(NPC_WRYNN, SPEAKER_RANGE) {
                    // upstream: `wrynn->SetWalk(false)` + `ForcedDespawn(15000)` + `MovePoint`.
                    ctx.set_creature_walk(wrynn, false);
                    ctx.despawn_creature_after(wrynn, 15_000);
                    let (x, y, z) = MOVE_LOCATIONS[6];
                    ctx.move_creature_to(wrynn, x, y, z);
                }
                self.keep_guards = ctx.creatures_near(NPC_GUARD_ROYAL, KEEP_GUARD_RANGE);
            }
            Act::WindsorCastRead => {
                let me = ctx.me();
                ctx.cast(me, SPELL_WINDSOR_READ);
            }
            Act::OnyxiaTransform => {
                if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                    ctx.creature_cast(prestor, prestor, SPELL_ONYXIA_TRANSFORM);
                    if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                        ctx.set_creature_facing_to(bolvar, prestor);
                    }
                }
            }
            Act::BolvarMoveHelp => {
                if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                    let (x, y, z) = MOVE_LOCATIONS[7];
                    // upstream: `bolvar->SetWalk(false)` + `MovePoint(0, aMoveLocations[7])`.
                    ctx.set_creature_walk(bolvar, false);
                    ctx.move_creature_to(bolvar, x, y, z);
                }
            }
            Act::BolvarFaceLaughFaction => {
                if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                    if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                        ctx.set_creature_facing_to(bolvar, prestor);
                        ctx.creature_text(prestor, EMOTE_PRESTOR_LAUGH, None);
                    }
                    ctx.set_creature_faction_temporary(
                        bolvar,
                        FACTION_BOLVAR_FIGHT,
                        TEMPFACTION_RESTORE_REACH_HOME,
                    );
                }
            }
            Act::TransformGuards => {
                let bolvar = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE);
                for guard in self.keep_guards.clone() {
                    if !ctx.unit_alive(guard) {
                        continue;
                    }
                    ctx.morph_creature(guard, NPC_GUARD_ONYXIA);
                    ctx.creature_text(guard, EMOTE_GUARD_TRANSFORM, None);
                    if let Some(bolvar) = bolvar {
                        ctx.start_attack(guard, bolvar);
                    }
                }
                self.guard_check_ms = 1000;
            }
            Act::OnyxiaKillWindsor => {
                let me = ctx.me();
                if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                    ctx.creature_cast(prestor, me, SPELL_WINDSOR_DEATH);
                }
            }
            Act::WindsorKneel => ctx.emote(EMOTE_ONESHOT_KNEEL),
            Act::WindsorFakeDeath => {
                if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                    ctx.creature_text(prestor, SAY_PRESTOR_KEEP_13, None);
                }
                // Fake death: stay on the field as a corpse, never truly dying. upstream:
                // the manual SetHealth(0)/SetStandState(DEAD)/UNINTERACTIBLE sequence.
                ctx.stop_combat();
                ctx.move_idle();
                ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
                ctx.set_stand_state(STAND_STATE_DEAD);
            }
            Act::OnyxiaLiftoff => {
                if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                    ctx.creature_emote(prestor, EMOTE_ONESHOT_LIFTOFF);
                    ctx.creature_cast(prestor, prestor, SPELL_ONYXIA_DESPAWN);
                    ctx.despawn_creature_after(prestor, 1000);
                }
            }
            Act::BolvarMoveKneel => {
                if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                    let (x, y, z) = MOVE_LOCATIONS[8];
                    // upstream: `bolvar->SetWalk(true)` + `MovePoint(0, aMoveLocations[8])`.
                    ctx.set_creature_walk(bolvar, true);
                    ctx.move_creature_to(bolvar, x, y, z);
                }
            }
            Act::BolvarKneelReward => {
                if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                    ctx.set_creature_stand_state(bolvar, STAND_STATE_KNEEL);
                }
                ctx.script_text(SAY_WINDSOR_KEEP_16, None);
                ctx.script_text(EMOTE_WINDSOR_DIE, None);
                if let Some(player) = self.player {
                    ctx.complete_quest_event(player, QUEST_THE_GREAT_MASQUERADE);
                }
            }
            Act::ResetAll => {
                // upstream: `bolvar->SetFlag(QUESTGIVER)` + `SetStandState(STAND)` +
                // `GetMotionMaster()->Clear()` + `MoveTargetedHome()` + `ClearTemporaryFaction()`.
                if let Some(bolvar) = ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE) {
                    ctx.set_creature_npc_flag(bolvar, NPC_FLAG_QUESTGIVER, true);
                    ctx.set_creature_stand_state(bolvar, STAND_STATE_STAND);
                    ctx.creature_move_targeted_home(bolvar);
                    ctx.clear_creature_temporary_faction(bolvar);
                }
                // upstream: `wrynn->SetFlag(QUESTGIVER)` + `Respawn()` + `SetWalk(true)` +
                // `MoveTargetedHome()`.
                if let Some(wrynn) = ctx.nearest_creature(NPC_WRYNN, SPEAKER_RANGE) {
                    ctx.set_creature_npc_flag(wrynn, NPC_FLAG_QUESTGIVER, true);
                    ctx.respawn_creature(wrynn);
                    ctx.set_creature_walk(wrynn, true);
                    ctx.creature_move_targeted_home(wrynn);
                }
                if let Some(prestor) = ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE) {
                    ctx.set_creature_npc_flag(prestor, NPC_FLAG_GOSSIP | NPC_FLAG_QUESTGIVER, true);
                }
                ctx.set_escort_paused(false);
                ctx.despawn_after(1);
            }
        }
    }
}

impl CreatureScript for ReginaldWindsorAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // Only the combat timers reset on evade; the event state survives (upstream
        // npc_escortAI::Reset does not touch the dialogue/escort).
        self.hammer_ms = urand(0, 1000);
        self.cleave_ms = urand(1000, 3000);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        let me = ctx.me();
        ctx.cast(me, SPELL_SHIELD_WALL);
    }

    fn on_quest_accept(&mut self, _ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_reginald_windsor → DoStartEscort.
        if quest == QUEST_THE_GREAT_MASQUERADE {
            self.player = Some(player);
            self.start_ladder(0);
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello_npc_reginald_windsor — the "end this masquerade" prompt.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        if self.keep_ready
            && ctx.quest_status(player, QUEST_THE_GREAT_MASQUERADE)
                != world_core::quests::status::COMPLETE
            && ctx.quest_rewarded(player, QUEST_STORMWIND_RENDEZVOUS)
        {
            ctx.send_gossip_menu_ids(
                player,
                GOSSIP_TEXT_MASQUERADE,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_REGINALD,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
            true
        } else {
            false
        }
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: GossipSelect_npc_reginald_windsor → DoStartKeepEvent, then its own
        // `CLOSE_GOSSIP_MENU()` inside the matched arm; the engine no longer closes for anyone.
        if action != gossip_action::INFO_DEF + 1 || !self.keep_ready {
            return;
        }
        self.start_ladder(LADDER_TO_KEEP);
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
        ctx.close_gossip(player);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            1 => {
                // Summon the six Royal Guards and march Jonathan to the gate centre.
                for (slot, &location) in self.guards.iter_mut().zip(GUARD_LOCATIONS.iter()) {
                    *slot = Some(ctx.summon_at(
                        NPC_GUARD_ROYAL,
                        location,
                        TempSpawn::timed(GUARD_DESPAWN_MS),
                        None,
                        None,
                    ));
                }
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    let (x, y, z) = MOVE_LOCATIONS[0];
                    // upstream: `jonathan->SetWalk(false)` + `Unmount()` +
                    // `MovePoint(0, aMoveLocations[0])`.
                    ctx.set_creature_walk(jon, false);
                    ctx.set_creature_mount(jon, 0);
                    ctx.move_creature_to(jon, x, y, z);
                }
            }
            2 => {
                self.start_ladder(LADDER_JON_1);
                ctx.set_escort_paused(true);
            }
            4 => {
                // Periodically triggers 20275, which the Stormwind guards answer with a salute.
                // upstream: `DoCastSpellIfCan(m_creature, SPELL_WINDSOR_INSPIRATION, CAST_TRIGGERED)`.
                ctx.cast_triggered_at_self(SPELL_WINDSOR_INSPIRATION);
            }
            12 => {
                // Jonathan walks back to his post. upstream: `SetWalk(true)` +
                // `SetStandState(STAND)` + `MoveTargetedHome()`.
                if let Some(jon) = ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE) {
                    ctx.set_creature_walk(jon, true);
                    ctx.set_creature_stand_state(jon, STAND_STATE_STAND);
                    ctx.creature_move_targeted_home(jon);
                }
            }
            23 => {
                ctx.set_escort_paused(true);
                self.start_ladder(LADDER_GUARD_ROYAL);
            }
            26 => {
                ctx.set_escort_paused(true);
                self.start_ladder(LADDER_WRYNN);
            }
            _ => {}
        }
    }

    fn summoned_movement_inform(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        summon: ObjectGuid,
        point: u32,
    ) {
        // A gate guard reached its kneel spot. upstream: SummonedMovementInform.
        match point {
            1 | 2 => {
                ctx.set_creature_facing(summon, GUARD_FACE_LEFT);
                ctx.set_creature_stand_state(summon, STAND_STATE_KNEEL);
            }
            3 | 4 => {
                ctx.set_creature_facing(summon, GUARD_FACE_RIGHT);
                ctx.set_creature_stand_state(summon, STAND_STATE_KNEEL);
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The dialogue ladder.
        if let Some(idx) = self.ladder_next {
            if self.step_ms > diff {
                self.step_ms -= diff;
            } else {
                self.process_beat(ctx, idx);
            }
        }
        // Poll Onyxia's brood; the finale resumes once they are all dead. upstream:
        // the m_guardCheckTimer loop.
        if self.guard_check_ms != 0 {
            if self.guard_check_ms <= diff {
                let dead = self
                    .keep_guards
                    .iter()
                    .filter(|&&guard| !ctx.unit_alive(guard))
                    .count();
                if !self.keep_guards.is_empty() && dead == self.keep_guards.len() {
                    self.guard_check_ms = 0;
                    self.start_ladder(LADDER_GUARD_ONYXIA);
                } else {
                    self.guard_check_ms = 1000;
                }
            } else {
                self.guard_check_ms -= diff;
            }
        }
        // Combat: Hammer of Justice and a strong cleave while he has a victim. upstream:
        // the UpdateEscortAI tail.
        if let Some(victim) = ctx.victim() {
            if self.hammer_ms <= diff {
                if ctx.cast(victim, SPELL_HAMMER_OF_JUSTICE) {
                    self.hammer_ms = 60_000;
                }
            } else {
                self.hammer_ms -= diff;
            }
            if self.cleave_ms <= diff {
                if ctx.cast(victim, SPELL_STRONG_CLEAVE) {
                    self.cleave_ms = urand(1000, 5000);
                }
            } else {
                self.cleave_ms -= diff;
            }
        }
    }
}

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// The fixed Keep/gates speaker for `speaker`, by proximity to Windsor. upstream:
/// `GetSingleCreatureFromStorage`.
fn resolve_speaker(ctx: &ScriptCtx<'_>, speaker: Speaker) -> Option<ObjectGuid> {
    match speaker {
        Speaker::Windsor => Some(ctx.me()),
        Speaker::Jonathan => ctx.nearest_creature(NPC_JONATHAN, SPEAKER_RANGE),
        Speaker::Prestor => ctx.nearest_creature(NPC_PRESTOR, SPEAKER_RANGE),
        Speaker::Bolvar => ctx.nearest_creature(NPC_BOLVAR, SPEAKER_RANGE),
    }
}

// ───────────────────────────── dragonslayer-buff captains ─────────────────────────────

/// The dragon-head trophy gameobjects over Stormwind's gates. upstream: the stormwind enum.
const GO_HEAD_OF_NEFARIAN_SW: u32 = 179_882;
const GO_HEAD_OF_ONYXIA_SW: u32 = 179_558;
/// The head-present gossip menus (the dragonslayer buff). upstream: `GOSSIP_HEAD_MAT`/`_AFRA`.
const GOSSIP_HEAD_MAT: u32 = 5754;
const GOSSIP_HEAD_AFRA: u32 = 6027;
/// upstream: `GetClosestGameObjectWithEntry(..., 100.f)`.
const HEAD_RANGE: f32 = 100.0;

/// upstream: `GossipHello_npc_major_mattingly` — shows the dragonslayer-buff menu while Onyxia's
/// head hangs over the gates; otherwise the engine shows his default menu.
pub struct MajorMattinglyAi;

impl CreatureScript for MajorMattinglyAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        if ctx
            .nearest_gameobject_guid(GO_HEAD_OF_ONYXIA_SW, HEAD_RANGE)
            .is_some()
        {
            ctx.prepare_db_gossip(player, GOSSIP_HEAD_MAT);
            return true;
        }
        false
    }
}

/// upstream: `GossipHello_npc_field_marshal_afrasiabi` — the Nefarian-head counterpart of
/// [`MajorMattinglyAi`].
pub struct FieldMarshalAfrasiabiAi;

impl CreatureScript for FieldMarshalAfrasiabiAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        if ctx
            .nearest_gameobject_guid(GO_HEAD_OF_NEFARIAN_SW, HEAD_RANGE)
            .is_some()
        {
            ctx.prepare_db_gossip(player, GOSSIP_HEAD_AFRA);
            return true;
        }
        false
    }
}

// ───────────────────────────── npc_lady_katrana_prestor ─────────────────────────────

/// The True Masters — speak to Lady Prestor. upstream: `QUEST_THE_TRUE_MASTERS`.
const QUEST_THE_TRUE_MASTERS: u32 = 4185;
/// The four gossip menu texts of the conversation. upstream: the `SEND_GOSSIP_MENU` ids.
const KAT_MENU_HELLO: u32 = 2693;
const KAT_MENU_2: u32 = 2694;
const KAT_MENU_3: u32 = 2695;
const KAT_MENU_4: u32 = 2696;
/// The four conversation options, as `gossip_texts` ids resolved per session locale.
/// upstream: `GOSSIP_ITEM_KAT_1..4` (`stormwind_city.cpp:456-459`), added at `:468`, `:480`, `:484`
/// and `:488`.
///
/// CONTENT-DATABASE ROW, not a port divergence. classic-db does not ship these four — cmangos keeps
/// them in its *server* repo (`mangos-classic/sql/scriptdev2/scriptdev2.sql:2539-2542`), which this
/// port does not import — so they arrive through `content-fixes/0005_lady_prestor_gossip_texts.sql`
/// and resolve normally once that fix is imported. Until then they render the literal `"<error>"`,
/// which is exactly what upstream renders on the same data
/// (`ObjectMgr::GetMangosString`'s not-found return), so the port is faithful either way.
///
/// Do NOT "fix" this back to English literals: the port held them once, and a literal cannot be
/// compared against the database it duplicates. The wording is sourced, not guessed — the content
/// fix copies it from `broadcast_text` 4991 / 4993 / 4995 / 4997 (the ids vmangos's DB-driven
/// `gossip_menu_option` rows name for this conversation), which classic-db already carries from
/// retail along with their deDE/esES/frFR translations. Two of cmangos's four are truncated there
/// (`-3000122` is "Begging your pardon" and `-3000123` "Thank you for your time"); the
/// `broadcast_text` rows carry the full lines, and those are what ship.
const KAT_ITEM_1: i32 = -3_000_120;
const KAT_ITEM_2: i32 = -3_000_121;
const KAT_ITEM_3: i32 = -3_000_122;
const KAT_ITEM_4: i32 = -3_000_123;

/// upstream: `GossipHello_npc_lady_katrana_prestor` / `GossipSelect_*` — a four-step conversation
/// that completes "The True Masters" (4185). Each page is named by the action of the row that opens
/// it, so the conversation carries no per-player cursor.
#[derive(Default)]
pub struct LadyKatranaPrestorAi;

impl CreatureScript for LadyKatranaPrestorAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: the `if (creature->isQuestGiver()) PrepareQuestMenu(...)` this hello opens with.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        // upstream: the conversation option appears only while the quest is incomplete; the greeting
        // page is sent either way.
        let items: &[GossipRowId] = if ctx.quest_status(player, QUEST_THE_TRUE_MASTERS)
            == world_core::quests::status::INCOMPLETE
        {
            &[GossipRowId::new(
                gossip_icon::CHAT,
                KAT_ITEM_1,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu_ids(player, KAT_MENU_HELLO, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: `GossipSelect_npc_lady_katrana_prestor` — note the conversation starts at
        // `GOSSIP_ACTION_INFO_DEF` itself, not `+ 1`.
        if action == gossip_action::INFO_DEF {
            ctx.send_gossip_menu_ids(
                player,
                KAT_MENU_2,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    KAT_ITEM_2,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 1 {
            ctx.send_gossip_menu_ids(
                player,
                KAT_MENU_3,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    KAT_ITEM_3,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 2,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 2 {
            ctx.send_gossip_menu_ids(
                player,
                KAT_MENU_4,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    KAT_ITEM_4,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 3,
                )],
            );
        } else if action == gossip_action::INFO_DEF + 3 {
            ctx.close_gossip(player);
            // Solo credit: upstream is `AreaExploredOrEventHappens(4185)`.
            ctx.quest_explored(player, QUEST_THE_TRUE_MASTERS);
        }
    }
}

#[cfg(test)]
mod tests {
    /// The bar fight ends inside the hit, on the PRE-hit pool, by upstream's *integer* percentage
    /// — not by a float poll on the next tick.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stormwind_city.cpp`
    /// `npc_bartlebyAI::DamageTaken`
    #[test]
    fn bartleby_yields_on_the_upstream_integer_threshold() {
        /// Bartleby (6090) is a level-10 fixed pool — `creature_template.minlevelhealth` checked by
        /// number in `vanilla`.
        const BARTLEBY_HEALTH: u32 = 198;

        // `damage > GetHealth()` — an overshooting blow ends it...
        assert!(super::bartleby_yields(
            BARTLEBY_HEALTH + 1,
            BARTLEBY_HEALTH,
            BARTLEBY_HEALTH
        ));
        // ...and so does one for exactly his remaining health (the second arm sees 0 left).
        assert!(super::bartleby_yields(
            BARTLEBY_HEALTH,
            BARTLEBY_HEALTH,
            BARTLEBY_HEALTH
        ));
        // `(GetHealth() - damage) * 100 / GetMaxHealth() < 15` truncates, so on a 198 pool the
        // fight goes on while 30 HP would be left (3000/198 = 15, not below 15)...
        assert!(!super::bartleby_yields(
            168,
            BARTLEBY_HEALTH,
            BARTLEBY_HEALTH
        ));
        // ...and ends on the blow that would leave 29 (2900/198 = 14).
        assert!(super::bartleby_yields(
            169,
            BARTLEBY_HEALTH,
            BARTLEBY_HEALTH
        ));
        // An unstruck patron is nowhere near yielding.
        assert!(!super::bartleby_yields(0, BARTLEBY_HEALTH, BARTLEBY_HEALTH));
    }
}

#[cfg(test)]
mod masquerade_actor_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        Act, NPC_BOLVAR, NPC_JONATHAN, NPC_WINDSOR, NPC_WRYNN, ReginaldWindsorAi, SquireRoweAi,
    };

    /// Reginald Windsor (the Masquerade escort).
    const NPC_REGINALD_WINDSOR: u32 = 12_580;
    /// Any horse display, standing in for the addon mounts.
    const HORSE: u32 = 2_410;

    /// At the gates Jonathan dismounts as he moves up, and once the parade is past he walks back to
    /// his post. upstream: `stormwind_city.cpp` `npc_reginald_windsorAI::WaypointReached` — case 1
    /// (`jonathan->SetWalk(false)` + `Unmount()` + `MovePoint`) and case 12 (`SetWalk(true)` +
    /// `SetStandState(STAND)` + `MoveTargetedHome()`).
    #[tokio::test]
    async fn jonathan_dismounts_at_the_gates_and_walks_home_after() {
        // Arrange
        let mut map = ScriptHarness::new();
        let windsor = map.spawn_scripted(
            NPC_REGINALD_WINDSOR,
            Box::<ReginaldWindsorAi>::default(),
            |_| {},
        );
        let jonathan = map.spawn_creature(NPC_JONATHAN, |_| {});
        map.ctx(windsor).set_creature_mount(jonathan, HORSE);

        // Act / Assert — the gates.
        map.dispatch(windsor, |script, ctx| script.waypoint_reached(ctx, 1));
        assert_eq!(map.mount_display(jonathan), 0);
        // Act / Assert — the parade is past.
        map.dispatch(windsor, |script, ctx| script.waypoint_reached(ctx, 12));
        assert_eq!(map.motion_kind(jonathan), Some(GeneratorKind::Home));
    }

    /// The finale's reset sends Bolvar and the risen Wrynn back to their posts.
    /// upstream: the `NPC_GUARD_PATROLLER` dialogue step — Bolvar's `Clear()` +
    /// `MoveTargetedHome()`, Wrynn's `Respawn()` + `SetWalk(true)` + `MoveTargetedHome()`.
    #[tokio::test]
    async fn the_finale_sends_bolvar_and_wrynn_home() {
        // Arrange
        let mut map = ScriptHarness::new();
        let windsor = map.spawn_creature(NPC_REGINALD_WINDSOR, |_| {});
        let bolvar = map.spawn_creature(NPC_BOLVAR, |_| {});
        let wrynn = map.spawn_creature(NPC_WRYNN, |_| {});
        let mut ai = ReginaldWindsorAi::default();

        // Act
        ai.do_act(&mut map.ctx(windsor), Act::ResetAll);

        // Assert
        assert_eq!(map.motion_kind(bolvar), Some(GeneratorKind::Home));
        assert_eq!(map.motion_kind(wrynn), Some(GeneratorKind::Home));
    }

    /// Windsor gets off his horse when he arrives. upstream: `npc_squire_roweAI::JustDidDialogueStep`
    /// (`NPC_WINDSOR_MOUNT`) — `windsor->Unmount()` + `SetFacingTo(1.5636f)` +
    /// `CastSpell(SPELL_DISMISS_HORSE)`.
    #[tokio::test]
    async fn windsor_dismounts_on_arrival() {
        // Arrange
        let mut map = ScriptHarness::new();
        let rowe = map.spawn_creature(17_804, |_| {});
        let windsor = map.spawn_creature(NPC_WINDSOR, |_| {});
        map.ctx(rowe).set_creature_mount(windsor, HORSE);
        let mut ai = SquireRoweAi {
            windsor: Some(windsor),
            ..SquireRoweAi::default()
        };

        // Act — the dismount beat.
        ai.play_beat(&mut map.ctx(rowe), 1);

        // Assert
        assert_eq!(map.mount_display(windsor), 0);
    }
}
