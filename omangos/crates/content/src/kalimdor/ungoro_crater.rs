//! Un'Goro Crater: A-Me 01 (the gorilla escort), Ringo (the fainting Stranglethorn explorer
//! reunited with Spraggle Frock), and Simone the Inconspicuous (a Stave of the Ancients demon).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/ungoro_crater.cpp`
//! [`npc_ame01AI`], [`npc_ringoAI`], [`npc_simone_the_inconspicuousAI`] /
//! [`npc_simone_seductressAI`] / [`npc_precious_the_devourerAI`].
//! upstream: `vmangos-core/src/scripts/kalimdor/ungoro_crater/ungoro_crater.cpp`
//! [`mob_captured_felwood_oozeAI`] (cmangos inert/missing).

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GossipRow, gossip_action, gossip_icon, gossip_sender};
use world_core::world::{
    ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// `FACTION_ESCORT_A_PASSIVE` / `_H_PASSIVE` / `_N_FRIEND_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_A_PASSIVE: u32 = 774;
const FACTION_ESCORT_H_PASSIVE: u32 = 775;
const FACTION_ESCORT_N_FRIEND_PASSIVE: u32 = 290;
/// `UNIT_STAND_STATE_DEAD` / `_STAND` / `_SLEEP`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_SLEEP: u8 = 3;

// ───────────────────────────── npc_ame01 ─────────────────────────────

/// Chasing A-Me. upstream: `QUEST_CHASING_AME`.
const QUEST_CHASING_AME: u32 = 4245;
/// upstream: the `SAY_AME_*` `script_texts` (aggro lines `_AGGRO1..3`).
const SAY_AME_START: i32 = -1_000_446;
const SAY_AME_PROGRESS: i32 = -1_000_447;
const SAY_AME_END: i32 = -1_000_448;
const SAY_AME_AGGRO_FIRST: i32 = -1_000_449;

/// upstream: `npc_ame01AI` — the gorilla A-Me 01 escorted back to Larion; plays dead until
/// rescued, narrates at waypoints. The faction is the player's-team escort faction.
pub struct Ame01Ai;

impl CreatureScript for Ame01Ai {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's SetStandState(DEAD) — powered down between escorts.
        if !ctx.is_escorting() {
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — one of three lines, never at the player. (The "skip if the
        // player is already fighting this attacker" gate is dropped — the line is harmless.)
        if who.is_player() {
            return;
        }
        let line = SAY_AME_AGGRO_FIRST - rand::rng().random_range(0..3);
        ctx.script_text(line, Some(who));
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_ame01 — stand and take the player's-team escort faction.
        if quest != QUEST_CHASING_AME {
            return;
        }
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.start_escort(Some(player), quest);
        let faction = if ctx.is_alliance_player(player) {
            FACTION_ESCORT_A_PASSIVE
        } else {
            FACTION_ESCORT_H_PASSIVE
        };
        ctx.set_faction_temporary(
            faction,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            1 => ctx.script_text(SAY_AME_START, None),
            20 => ctx.script_text(SAY_AME_PROGRESS, None),
            38 => {
                ctx.script_text(SAY_AME_END, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_CHASING_AME);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_ringo ─────────────────────────────

/// A Little Help from My Friends. upstream: `QUEST_A_LITTLE_HELP`.
const QUEST_A_LITTLE_HELP: u32 = 4491;
/// Spraggle Frock, whom Ringo is led to. upstream: `NPC_SPRAGGLE`.
const NPC_SPRAGGLE: u32 = 9997;
/// The revive item's spell. upstream: `SPELL_REVIVE_RINGO`.
const SPELL_REVIVE_RINGO: u32 = 15_591;
/// upstream: the four faint lines (-1000418..) and four wake lines (-1000422..).
const SAY_FAINT_FIRST: i32 = -1_000_418;
const SAY_WAKE_FIRST: i32 = -1_000_422;
/// upstream: the end-event lines (Ringo/Spraggle alternate; some are emotes).
const SAY_RINGO_END_1: i32 = -1_000_426;
const SAY_SPRAGGLE_END_2: i32 = -1_000_427;
const SAY_RINGO_END_3: i32 = -1_000_428;
const EMOTE_RINGO_END_4: i32 = -1_000_429;
const EMOTE_RINGO_END_5: i32 = -1_000_430;
const SAY_RINGO_END_6: i32 = -1_000_431;
const SAY_SPRAGGLE_END_7: i32 = -1_000_432;
const EMOTE_RINGO_END_8: i32 = -1_000_433;
/// How near Spraggle ends the reunion. upstream: `INTERACTION_DISTANCE`.
const SPRAGGLE_REACH: f32 = 5.0;

/// One of the faint-timer bounds. upstream: `urand(30000, 60000)` then `urand(60000, 120000)`.
fn faint_initial() -> u32 {
    rand::rng().random_range(30_000..=60_000)
}
fn faint_subsequent() -> u32 {
    rand::rng().random_range(60_000..=120_000)
}

/// upstream: `npc_ringoAI` — a `FollowerAI` explorer who faints from heatstroke and must be
/// revived (Spraggle's Spark, spell 15591); led to Spraggle for a scripted reunion that
/// itself includes a dramatic faint.
#[derive(Default)]
pub struct RingoAi {
    /// Counts down to the next faint while following. upstream: `m_uiFaintTimer`.
    faint_ms: u32,
    /// Currently fainted (follow paused). upstream: `STATE_FOLLOW_PAUSED` + sleep state.
    fainted: bool,
    /// Spraggle, found at the reunion. upstream: `pSpraggle`.
    spraggle: Option<ObjectGuid>,
    /// The end-event dialogue position (0 = not running). upstream: `m_uiEndEventProgress`.
    end_phase: u32,
    /// Counts down to the next end-event line. upstream: `m_uiEndEventTimer`.
    end_ms: u32,
}

impl RingoAi {
    /// Faints: sleep pose; out of the end-event also pauses the follow with a faint line.
    /// upstream: `SetFaint`.
    fn faint(&mut self, ctx: &mut ScriptCtx<'_>, in_end_event: bool) {
        if !in_end_event {
            ctx.set_follow_paused(true);
            ctx.script_text(SAY_FAINT_FIRST - rand::rng().random_range(0..4), None);
        }
        ctx.set_stand_state(STAND_STATE_SLEEP);
        self.fainted = true;
    }

    /// Wakes: stand; out of the end-event also speaks a wake line and resumes the follow.
    /// upstream: `ClearFaint`.
    fn clear_faint(&mut self, ctx: &mut ScriptCtx<'_>, in_end_event: bool) {
        ctx.set_stand_state(STAND_STATE_STAND);
        self.fainted = false;
        if !in_end_event {
            ctx.script_text(SAY_WAKE_FIRST - rand::rng().random_range(0..4), None);
            ctx.set_follow_paused(false);
        }
    }
}

impl CreatureScript for RingoAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's SetStandState(DEAD) + Reset.
        if !ctx.is_following() {
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
        self.faint_ms = faint_initial();
        self.fainted = false;
        self.spraggle = None;
        self.end_phase = 0;
        self.end_ms = 1000;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → StartFollow.
        if quest == QUEST_A_LITTLE_HELP {
            ctx.set_stand_state(STAND_STATE_STAND);
            ctx.start_follow_quest(player, FACTION_ESCORT_N_FRIEND_PASSIVE, quest);
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — Spraggle's Spark revives a fainted Ringo.
        if spell == SPELL_REVIVE_RINGO && self.fainted && self.end_phase == 0 {
            self.clear_faint(ctx, false);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        self.spraggle.is_none()
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — reaching Spraggle rewards and begins the reunion.
        if self.spraggle.is_some()
            || ctx.victim().is_some()
            || ctx.unit_entry(who) != NPC_SPRAGGLE
            || !ctx.within_dist(who, SPRAGGLE_REACH)
        {
            return;
        }
        if let Some(player) = ctx.follow_leader()
            && ctx.quest_incomplete(player, QUEST_A_LITTLE_HELP)
        {
            ctx.complete_quest_event(player, QUEST_A_LITTLE_HELP);
        }
        self.spraggle = Some(who);
        self.end_phase = 1;
        self.end_ms = 1000;
        ctx.set_follow_complete(true); // hold for the reunion (don't despawn yet)
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_some() {
            return;
        }
        // The end-event reunion dialogue (with a dramatic mid-event faint).
        if self.end_phase != 0 {
            if self.end_ms > diff {
                self.end_ms -= diff;
                return;
            }
            let Some(spraggle) = self.spraggle.filter(|&s| ctx.unit_exists(s)) else {
                ctx.set_follow_complete(false); // Spraggle gone: just finish
                self.end_phase = 0;
                return;
            };
            match self.end_phase {
                1 => {
                    ctx.script_text(SAY_RINGO_END_1, None);
                    self.end_ms = 3000;
                }
                2 => {
                    ctx.creature_text(spraggle, SAY_SPRAGGLE_END_2, None);
                    self.end_ms = 5000;
                }
                3 => {
                    ctx.script_text(SAY_RINGO_END_3, None);
                    self.end_ms = 1000;
                }
                4 => {
                    ctx.script_text(EMOTE_RINGO_END_4, None);
                    self.faint(ctx, true);
                    self.end_ms = 9000;
                }
                5 => {
                    ctx.script_text(EMOTE_RINGO_END_5, None);
                    self.clear_faint(ctx, true);
                    self.end_ms = 1000;
                }
                6 => {
                    ctx.script_text(SAY_RINGO_END_6, None);
                    self.end_ms = 3000;
                }
                7 => {
                    ctx.creature_text(spraggle, SAY_SPRAGGLE_END_7, None);
                    self.end_ms = 10_000;
                }
                8 => {
                    ctx.script_text(EMOTE_RINGO_END_8, None);
                    self.end_ms = 5000;
                }
                _ => {
                    ctx.set_follow_complete(false); // despawn
                    self.end_phase = 0;
                    return;
                }
            }
            self.end_phase += 1;
            return;
        }
        // Following and upright: count down to the next faint.
        if ctx.is_following() && !self.fainted {
            if self.faint_ms > diff {
                self.faint_ms -= diff;
                return;
            }
            self.faint(ctx, false);
            self.faint_ms = faint_subsequent();
        }
    }
}

// ──────────────────────── npc_simone_the_inconspicuous ────────────────────────

/// Simone the Seductress — the demon revealed by the taunt; the disguise is Simone the
/// Inconspicuous (entry 14527, the default `reset` branch). upstream: `NPC_SIMONE_THE_SEDUCTRESS`.
const NPC_SIMONE_THE_SEDUCTRESS: u32 = 14_533;
/// Precious — the disguise's cat companion. upstream: `NPC_PRECIOUS`.
const NPC_PRECIOUS: u32 = 14_528;
/// Precious the Devourer — the demon's pet. upstream: `NPC_PRECIOUS_THE_DEVOURER`.
const NPC_PRECIOUS_THE_DEVOURER: u32 = 14_538;
/// The enforcer summoned against anyone but the lone questing hunter. upstream: `NPC_THE_CLEANER`.
const NPC_THE_CLEANER: u32 = 14_503;

/// Stave of the Ancients. upstream: `QUEST_STAVE_OF_THE_ANCIENTS`.
const QUEST_STAVE_OF_THE_ANCIENTS: u32 = 7636;

/// Spells. upstream: `SPELL_FOOLS_PLIGHT` (disguise) / `_TEMPTRESS_KISS` / `_CHAIN_LIGHTNING` /
/// `_SILENCE` (the demon).
const SPELL_FOOLS_PLIGHT: u32 = 23_504;
const SPELL_TEMPTRESS_KISS: u32 = 23_205;
const SPELL_CHAIN_LIGHTNING: u32 = 23_206;
const SPELL_SILENCE: u32 = 23_207;
/// Viper Sting (rank 3) — the only thing that earns the Silence riposte. upstream: the `SpellHit`
/// id check.
const SPELL_VIPER_STING_R3: u32 = 14_280;

/// "%s is silenced by the venomous sting." upstream: `EMOTE_SILENCE`.
const EMOTE_SILENCE: i32 = -1_001_250;
/// upstream: `EMOTE_ONESHOT_LAUGH` (gossip select) / `EMOTE_ONESHOT_SHOUT` (transform).
const EMOTE_ONESHOT_LAUGH: u32 = 11;
const EMOTE_ONESHOT_SHOUT: u32 = 22;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: Unit.h.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `CLASS_HUNTER`. upstream: SharedDefines.h.
const CLASS_HUNTER: u8 = 3;

/// "I am not fooled by your disguise, temptress. Your time to die has come." upstream: the
/// `ADD_GOSSIP_ITEM_ID_BCT` broadcast text 9755 (gender-neutral here).
const GOSSIP_ITEM_REVEAL: &str =
    "I am not fooled by your disguise, temptress. Your time to die has come.";

/// Which side of the disguise Simone is currently in. upstream: the separate
/// inconspicuous/seductress AIs, unified here behind a morph (as for Artorius/Solenor).
#[derive(Default, PartialEq, Eq)]
enum SimonePhase {
    /// The friendly disguise: offers the taunt, keeps Precious near, does nothing in combat.
    #[default]
    Inconspicuous,
    /// The taunt has been spoken; counting down the shout + transform.
    Transforming,
    /// The revealed demon: hunter-gated fight with Temptress Kiss + Chain Lightning + a pet.
    Seductress,
}

/// upstream: `npc_simone_the_inconspicuousAI` + `npc_simone_seductressAI` +
/// `npc_precious_the_devourerAI`. Taunting Simone (or attacking her) plays the shout + reveal into
/// Simone the Seductress, who summons Precious the Devourer and only duels the lone questing
/// hunter — anyone else, or a second attacker, summons the Cleaner. She casts Temptress Kiss and
/// Chain Lightning, ripostes Viper Sting with Silence, and idle-despawns after 20 minutes.
///
/// The C++ models the reveal as a summon-and-despawn of three coordinated creatures; this port
/// uses the same in-place morph the other two Stave demons use (so the respawn-revert handles the
/// 15-min / 2-h respawn naturally) and drives Precious as a verb-controlled summon. The disguise's
/// Precious is purely cosmetic; its `MoveFollow` is omitted (it stands at the spawn).
#[derive(Default)]
pub struct SimoneAi {
    phase: SimonePhase,
    /// Shout emote / transform countdowns. upstream: `m_uiTransformEmote_Timer` / `m_uiTransform_Timer`.
    transform_emote_ms: u32,
    transform_ms: u32,
    /// Disguise filler cast. upstream: `m_uiFoolsPlight_Timer`.
    fools_plight_ms: u32,
    /// The hunter permitted to fight the demon. upstream: `m_hunterGuid`.
    hunter: Option<ObjectGuid>,
    /// The demon's pet (and the disguise's cosmetic cat). upstream: `m_preciousGuid`.
    precious: Option<ObjectGuid>,
    /// Demon combat clocks. upstream: `m_uiTemptressKiss_Timer` / `m_uiLightingBolt_Timer` /
    /// `m_uiSplitCheck_Timer` (repurposed to keep the pet engaged).
    temptress_kiss_ms: u32,
    chain_lightning_ms: u32,
    pet_check_ms: u32,
    /// Un-engaged idle despawn. upstream: `m_uiDespawn_Timer` (20 min).
    despawn_ms: u32,
}

impl SimoneAi {
    /// upstream: the inconspicuous `Reset` — re-enable the gossip taunt and keep a cosmetic
    /// Precious nearby. (The 35-min DB respawn is implicit; the morph-revert restores the disguise.)
    fn enter_inconspicuous(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
        self.phase = SimonePhase::Inconspicuous;
        self.transform_emote_ms = 5_000;
        self.transform_ms = 10_000;
        self.fools_plight_ms = rand::rng().random_range(5_000..=10_000);
        self.hunter = None;
        // Keep a single cosmetic Precious near the disguise. upstream: the `GetClosestCreatureWithEntry`
        // / `SummonCreature(NPC_PRECIOUS)` in `Reset`.
        if ctx.nearest_creature(NPC_PRECIOUS, 100.0).is_none() {
            let pos = ctx.position();
            self.precious = Some(ctx.summon_at(NPC_PRECIOUS, pos, TempSpawn::dead(), None, None));
        }
    }

    /// upstream: the seductress `Reset` — clear the hunter, arm the combat clocks, start the
    /// 20-minute idle despawn (once).
    fn enter_seductress(&mut self) {
        self.phase = SimonePhase::Seductress;
        if self.despawn_ms == 0 {
            self.despawn_ms = 20 * 60 * 1000;
        }
        self.hunter = None;
        self.temptress_kiss_ms = rand::rng().random_range(3_000..=6_000);
        self.chain_lightning_ms = rand::rng().random_range(3_000..=6_000);
        self.pet_check_ms = 2_000;
    }

    /// upstream: `BeginEvent` — stop wandering, drop the gossip flag, start the transform clock.
    fn begin_event(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) {
        self.hunter = Some(player);
        ctx.move_idle();
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
        self.phase = SimonePhase::Transforming;
    }

    /// upstream: `DemonDespawn` — schedule the 15-minute respawn, optionally hand the threat list
    /// to a freshly summoned Cleaner, take the pet down, then force-despawn.
    fn demon_despawn(ctx: &mut ScriptCtx<'_>, summon_cleaner: bool, precious: Option<ObjectGuid>) {
        ctx.set_respawn_delay(15 * 60);
        if summon_cleaner {
            let pos = ctx.position();
            let cleaner = ctx.summon_at(
                NPC_THE_CLEANER,
                pos,
                TempSpawn::timed_ooc_or_dead(20 * 60 * 1000),
                None,
                None,
            );
            // The demon's and the pet's threat lists are the same players; one pass covers both.
            for target in ctx.threat_list_ordered() {
                if ctx.unit_health(target) > 0 {
                    ctx.start_attack(cleaner, target);
                }
            }
        }
        if let Some(pet) = precious {
            ctx.despawn_creature_after(pet, 0);
        }
        ctx.despawn();
    }
}

impl CreatureScript for SimoneAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Key off the live entry: a respawn reverts the morph to the disguise, an evade of the
        // revealed demon keeps the Seductress. upstream: the per-entry `Reset` switch.
        if ctx.entry() == NPC_SIMONE_THE_SEDUCTRESS {
            self.enter_seductress();
        } else {
            self.enter_inconspicuous(ctx);
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // The creature's own database options come first, then the taunt row is appended to them —
        // upstream opens with `PrepareGossipMenu(creature, GetDefaultGossipMenuForSource(creature))`
        // and only then calls `ADD_GOSSIP_ITEM_ID_BCT`. Menu 5868 happens to be empty on the shipped
        // data, so today this composes to the taunt row alone and the packet is unchanged; without
        // it, adding one row to that menu would silently drop it for as long as Simone is scripted.
        ctx.prepare_gossip_menu(player);
        // upstream: the taunt option shows only while the quest is incomplete. Simone has no
        // npc_gossip override, so the body uses the default greeting.
        let items: &[GossipRow<'_>] = if ctx.quest_status(player, QUEST_STAVE_OF_THE_ANCIENTS)
            == world_core::quests::status::INCOMPLETE
        {
            &[GossipRow::new(
                gossip_icon::CHAT,
                GOSSIP_ITEM_REVEAL,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF,
            )]
        } else {
            &[]
        };
        ctx.send_gossip_menu(player, world_core::npc::DEFAULT_GOSSIP_MESSAGE, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        _action: u32,
    ) {
        // upstream: `GossipSelect_npc_simone_the_inconspicuous` closes, reveals and laughs on ANY row.
        ctx.close_gossip(player);
        ctx.emote(EMOTE_ONESHOT_LAUGH);
        self.begin_event(ctx, player);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: the pet piles onto the attacker, and only a hunter may fight the demon —
        // anyone else summons the Cleaner.
        if let Some(pet) = self.precious
            && ctx.unit_health(pet) > 0
        {
            ctx.start_attack(pet, who);
        }
        if ctx.unit_class(who) == CLASS_HUNTER && self.hunter.is_none_or(|h| h == who) {
            self.hunter = Some(who);
        } else {
            Self::demon_despawn(ctx, true, self.precious);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: a clean kill earns a 2-hour respawn; the pet leaves with her.
        ctx.set_respawn_delay(2 * 60 * 60);
        if let Some(pet) = self.precious.take() {
            ctx.despawn_creature_after(pet, 0);
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: Viper Sting (rank 3) provokes Silence + the silenced emote.
        if spell == SPELL_VIPER_STING_R3 {
            // upstream: `DoCastSpellIfCan(m_creature, SPELL_SILENCE, CAST_TRIGGERED)`.
            ctx.cast_triggered_at_self(SPELL_SILENCE);
            ctx.script_text(EMOTE_SILENCE, None);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Inconspicuous → Seductress choreography: shout at 5 s, transform at 10 s.
        if self.phase == SimonePhase::Transforming {
            if self.transform_emote_ms != 0 {
                if self.transform_emote_ms <= diff {
                    ctx.emote(EMOTE_ONESHOT_SHOUT);
                    self.transform_emote_ms = 0;
                } else {
                    self.transform_emote_ms -= diff;
                }
            }
            if self.transform_ms < diff {
                // Drop the cosmetic cat, become the demon, and conjure Precious the Devourer.
                let pos = ctx.position();
                if let Some(cat) = self.precious.take() {
                    ctx.despawn_creature_after(cat, 0);
                }
                ctx.morph(NPC_SIMONE_THE_SEDUCTRESS);
                self.precious = Some(ctx.summon_at(
                    NPC_PRECIOUS_THE_DEVOURER,
                    pos,
                    TempSpawn::dead(),
                    None,
                    None,
                ));
                self.enter_seductress();
            } else {
                self.transform_ms -= diff;
            }
            return;
        }

        if self.phase == SimonePhase::Inconspicuous {
            // upstream: the disguise's only combat behavior — Fool's Plight (it rarely fights).
            if let Some(victim) = ctx.victim() {
                if self.fools_plight_ms < diff {
                    if ctx.cast(victim, SPELL_FOOLS_PLIGHT) {
                        self.fools_plight_ms = rand::rng().random_range(5_000..=10_000);
                    }
                } else {
                    self.fools_plight_ms -= diff;
                }
            }
            return;
        }

        // upstream: once the 20-minute idle elapses, despawn (no Cleaner) the moment the demon is
        // out of combat. An empty threat list is, for AI purposes, out of combat (`!IsInCombat`).
        if self.despawn_ms != 0 {
            if self.despawn_ms <= diff {
                if ctx.health() > 0 && ctx.threat_list_size() == 0 {
                    Self::demon_despawn(ctx, false, self.precious);
                    return;
                }
            } else {
                self.despawn_ms -= diff;
            }
        }

        let Some(victim) = ctx.victim() else {
            return;
        };

        // More than the lone hunter on the threat list → interference → summon the Cleaner.
        if ctx.threat_list_size() > 1 {
            Self::demon_despawn(ctx, true, self.precious);
            return;
        }

        // upstream: the split-check kept Precious tethered to Simone; here it keeps the pet on the
        // demon's victim so the pair fights together.
        if self.pet_check_ms < diff {
            self.pet_check_ms = 2_000;
            if let Some(pet) = self.precious
                && ctx.unit_health(pet) > 0
                && ctx.creature_victim(pet).is_none()
            {
                ctx.start_attack(pet, victim);
            }
        } else {
            self.pet_check_ms -= diff;
        }

        if self.temptress_kiss_ms < diff {
            if ctx.cast(victim, SPELL_TEMPTRESS_KISS) {
                self.temptress_kiss_ms = 45_000;
            }
        } else {
            self.temptress_kiss_ms -= diff;
        }

        if self.chain_lightning_ms < diff {
            if ctx.cast(victim, SPELL_CHAIN_LIGHTNING) {
                self.chain_lightning_ms = rand::rng().random_range(8_000..=12_000);
            }
        } else {
            self.chain_lightning_ms -= diff;
        }
    }
}

// ───────────────────────────── mob_captured_felwood_ooze ─────────────────────────────

/// Merging Oozes — the merge the captured ooze casts on its target Primal Ooze on contact.
/// upstream: `SPELL_MERGING_OOZES`.
const SPELL_MERGING_OOZES: u32 = 16_032;
/// The Primal Ooze it seeks out and merges with. upstream: `NPC_PRIMAL_OOZE`.
const NPC_PRIMAL_OOZE: u32 = 6557;
/// How far it looks for a Primal Ooze to follow; lose sight of one and it dissolves. upstream:
/// `FindNearestCreature(NPC_PRIMAL_OOZE, 30.0f)`.
const PRIMAL_SEEK_RANGE: f32 = 30.0;
/// The contact range at which it merges. upstream: the `FindNearestCreature(…, 5.0f)` on arrival.
const PRIMAL_MERGE_RANGE: f32 = 5.0;
/// The first seek beat after it appears, then the re-seek cadence. upstream: `initialTimer = 1000`
/// then `2000`.
const OOZE_SEEK_INITIAL_MS: u32 = 1000;
const OOZE_SEEK_SUBSEQUENT_MS: u32 = 2000;

/// upstream: `mob_captured_felwood_oozeAI` — a tamed felwood ooze that hunts the nearest Primal
/// Ooze, merges into it with Merging Oozes on contact, and dissolves if no Primal Ooze is near.
///
/// Adaptation: upstream watches a `FOLLOW_MOTION_TYPE` movement-inform to detect contact; the port
/// polls the 5 yd merge range on the same seek beat (behaviourally identical — it merges the first
/// beat it stands within range), since the follow-arrival inform is not surfaced here.
#[derive(Default)]
pub struct CapturedFelwoodOozeAi {
    /// Counts down to the next seek/merge check. upstream: `initialTimer`.
    seek_ms: u32,
    /// The merge fires once. upstream: `mergeDone`.
    merged: bool,
}

impl CreatureScript for CapturedFelwoodOozeAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset.
        self.seek_ms = OOZE_SEEK_INITIAL_MS;
        self.merged = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — seek the nearest Primal Ooze; follow it, merge on contact, or
        // dissolve if there is none in range.
        if self.seek_ms > diff {
            self.seek_ms -= diff;
            return;
        }
        self.seek_ms = OOZE_SEEK_SUBSEQUENT_MS;

        let Some(primal) = ctx.nearest_creature(NPC_PRIMAL_OOZE, PRIMAL_SEEK_RANGE) else {
            // upstream: no Primal Ooze within 30 yd — instant despawn.
            ctx.despawn();
            return;
        };
        if !self.merged && ctx.within_dist(primal, PRIMAL_MERGE_RANGE) {
            // upstream: MovementInform(FOLLOW_MOTION_TYPE) within 5 yd — merge once.
            let me = ctx.me();
            ctx.creature_cast(me, primal, SPELL_MERGING_OOZES);
            self.merged = true;
        } else {
            // upstream: MoveFollow(primalOoze, 2.0f, 0).
            ctx.follow(primal);
        }
    }
}
