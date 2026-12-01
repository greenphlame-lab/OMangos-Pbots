//! Burning Steppes: Klinfran the Crazed (the "Stave of the Ancients" hunter challenge) and
//! Grark Lorkrub (the captured ogre marched to his execution for "A Precarious Predicament").
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/burning_steppes.cpp`
//! [`npc_klinfranAI`], [`npc_grark_lorkrubAI`], [`CaptureGrark`].

use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, GossipRow, SpellScript, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// Stave of the Ancients. upstream: `QUEST_STAVE_OF_THE_ANCIENTS`.
const QUEST_STAVE_OF_THE_ANCIENTS: u32 = 7636;
/// The disguise / the demon / its enforcer. upstream: `NPC_NELSON_THE_NICE` / `_KLINFRAN` / `_CLEANER`.
const NPC_FRANKLIN: u32 = 14_529;
const NPC_KLINFRAN: u32 = 14_534;
const NPC_CLEANER: u32 = 14_503;
/// upstream: `SPELL_DEMONIC_FRENZY` / `SPELL_ENTROPIC_STING` + the Scorpid Sting that counters it.
const SPELL_DEMONIC_FRENZY: u32 = 23_257;
const SPELL_ENTROPIC_STING: u32 = 23_260;
const SPELL_SCORPID_STING_R4: u32 = 14_277;
/// The frenzy emote. upstream: `EMOTE_FRENZY`.
const EMOTE_FRENZY: i32 = -1_000_001;
/// `EMOTE_ONESHOT_POINT`, the reveal gesture. upstream: Unit.h emote ids.
const EMOTE_ONESHOT_POINT: u32 = 25;
/// `CLASS_HUNTER`. upstream: SharedDefines.h.
const CLASS_HUNTER: u8 = 3;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: SharedDefines.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// Where Franklin returns to after the event. upstream: the `NearTeleportTo` in `Reset`.
const FRANKLIN_HOME: (f32, f32, f32, f32) = (-8_318.19, -993.662, 176.956, 5.6502);
/// The challenge gossip line. upstream: `GOSSIP_ITEM`.
const GOSSIP_ITEM: &str = "Show me your real face, demon.";
/// Timings. upstream: the transform / despawn / respawn timers.
const TRANSFORM_MS: u32 = 10_000;
const TRANSFORM_EMOTE_MS: u32 = 5000;
const FRENZY_FIRST_MS: u32 = 5000;
const FRENZY_REPEAT_MS: u32 = 15_000;
const KLINFRAN_DESPAWN_MS: u32 = 20 * 60 * 1000;
const RESPAWN_AFTER_DEATH_S: u32 = 2 * 60 * 60;
const RESPAWN_AFTER_DESPAWN_S: u32 = 15 * 60;

/// upstream: `npc_klinfranAI` — bound to both forms (Franklin 14529 and Klinfran 14534), it
/// branches on the live entry. Franklin offers the gossip and transforms; Klinfran enforces the
/// solo-hunter duel (Demonic Frenzy, countered by Scorpid Sting) and punishes violations by
/// summoning The Cleaner.
#[derive(Default)]
pub struct KlinfranAi {
    /// The reveal is mid-transform (Franklin phase). upstream: `m_bTransform`.
    transforming: bool,
    transform_ms: u32,
    transform_emote_ms: u32,
    /// The lone hunter who may fight. upstream: `m_hunterGuid`.
    hunter: Option<ObjectGuid>,
    /// Demonic Frenzy cadence. upstream: `m_uiDemonic_Frenzy_Timer`.
    frenzy_ms: u32,
    /// The 20-minute idle-despawn. upstream: `m_uiDespawn_Timer`.
    despawn_ms: u32,
    /// The despawn window has opened; leave as soon as out of combat.
    despawn_due: bool,
}

impl KlinfranAi {
    /// Initializes the combat form. upstream: the `NPC_KLINFRAN_THE_CRAZED` `Reset` arm.
    fn enter_demon(&mut self) {
        self.transforming = false;
        self.hunter = None;
        self.frenzy_ms = FRENZY_FIRST_MS;
        self.despawn_ms = KLINFRAN_DESPAWN_MS;
        self.despawn_due = false;
    }

    /// Banishes the demon: a slow respawn, optionally calling The Cleaner on the offenders.
    /// upstream: `DemonDespawn`.
    fn demon_despawn(&mut self, ctx: &mut ScriptCtx<'_>, triggered: bool) {
        ctx.set_respawn_delay(RESPAWN_AFTER_DESPAWN_S);
        if triggered {
            let (x, y, z, o) = ctx.position();
            let target = self.hunter.or_else(|| ctx.random_attacker());
            ctx.summon_at(
                NPC_CLEANER,
                (x, y, z, o),
                TempSpawn::timed_ooc_or_dead(KLINFRAN_DESPAWN_MS),
                target,
                None,
            );
        }
        ctx.despawn_after(0);
    }
}

impl CreatureScript for KlinfranAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        if ctx.entry() == NPC_KLINFRAN {
            self.enter_demon();
        } else {
            // Franklin: return home, offer the gossip, arm the reveal timers.
            let (x, y, z, o) = FRANKLIN_HOME;
            ctx.near_teleport(x, y, z, o);
            ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
            self.transforming = false;
            self.transform_ms = TRANSFORM_MS;
            self.transform_emote_ms = TRANSFORM_EMOTE_MS;
            self.despawn_ms = 0;
            self.despawn_due = false;
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        if ctx.entry() == NPC_FRANKLIN && ctx.quest_incomplete(player, QUEST_STAVE_OF_THE_ANCIENTS)
        {
            ctx.send_gossip_menu(
                player,
                0,
                &[GossipRow::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF,
                )],
            );
            return true;
        }
        false
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        _action: u32,
    ) {
        // upstream: `GossipSelect_npc_klinfran` closes on ANY row — unconditionally, unlike its
        // siblings, which close only inside their matched arm — then BeginEvent: stop wandering,
        // drop the gossip flag, reveal.
        ctx.close_gossip(player);
        ctx.move_idle();
        ctx.set_npc_flag(NPC_FLAG_GOSSIP, false);
        self.transforming = true;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        if ctx.entry() != NPC_KLINFRAN {
            return;
        }
        // Only a lone hunter is a worthy challenger; anyone else triggers the punishment.
        let is_hunter = ctx.unit_class(who) == CLASS_HUNTER;
        if is_hunter && self.hunter.is_none_or(|h| h == who) {
            self.hunter = Some(who);
        } else {
            self.demon_despawn(ctx, true);
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — Scorpid Sting strips the frenzy and stings him back.
        if spell == SPELL_SCORPID_STING_R4 {
            ctx.remove_aura(SPELL_DEMONIC_FRENZY);
            // upstream: `DoCastSpellIfCan(m_creature, SPELL_ENTROPIC_STING, CAST_TRIGGERED)`.
            ctx.cast_triggered_at_self(SPELL_ENTROPIC_STING);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — a true defeat keeps the demon away for two hours.
        if ctx.entry() == NPC_KLINFRAN {
            ctx.set_respawn_delay(RESPAWN_AFTER_DEATH_S);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Franklin → Klinfran reveal.
        if self.transforming {
            if self.transform_emote_ms != 0 {
                if self.transform_emote_ms <= diff {
                    ctx.emote(EMOTE_ONESHOT_POINT);
                    self.transform_emote_ms = 0;
                } else {
                    self.transform_emote_ms -= diff;
                }
            }
            if self.transform_ms <= diff {
                ctx.morph(NPC_KLINFRAN);
                self.enter_demon();
            } else {
                self.transform_ms -= diff;
            }
            return;
        }
        if ctx.entry() != NPC_KLINFRAN {
            return;
        }
        // The idle-despawn window: leave once out of combat. upstream: the m_uiDespawn_Timer.
        if self.despawn_ms != 0 {
            if self.despawn_ms <= diff {
                self.despawn_ms = 0;
                self.despawn_due = true;
            } else {
                self.despawn_ms -= diff;
            }
        }
        if self.despawn_due && ctx.victim().is_none() {
            self.demon_despawn(ctx, false);
            return;
        }
        if ctx.victim().is_none() {
            return;
        }
        // More than the lone challenger joined in → call it off. upstream: threat list > 1.
        if ctx.threat_list_size() > 1 {
            self.demon_despawn(ctx, true);
            return;
        }
        if self.frenzy_ms <= diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_DEMONIC_FRENZY) {
                ctx.script_text(EMOTE_FRENZY, None);
                self.frenzy_ms = FRENZY_REPEAT_MS;
            }
        } else {
            self.frenzy_ms -= diff;
        }
    }
}

// ───────────────────────────── npc_grark_lorkrub ─────────────────────────────

/// A Precarious Predicament. upstream: `QUEST_ID_PRECARIOUS_PREDICAMENT`.
const QUEST_PRECARIOUS_PREDICAMENT: u32 = 4121;
/// His executioners. upstream: `NPC_HIGH_EXECUTIONER_NUZARK` / `NPC_SHADOW_OF_LEXLORT`.
const NPC_NUZARK: u32 = 9538;
const NPC_LEXLORT: u32 = 9539;
/// The ambushers. upstream: `NPC_BLACKROCK_*` / `NPC_FLAMESCALE_DRAGONSPAWN` / `NPC_SEARSCALE_DRAKE`.
const NPC_BLACKROCK_AMBUSHER: u32 = 9522;
const NPC_BLACKROCK_RAIDER: u32 = 9605;
const NPC_FLAMESCALE_DRAGONSPAWN: u32 = 7042;
const NPC_SEARSCALE_DRAKE: u32 = 7046;
/// His submissive (friendly) faction once captured. upstream: `FACTION_GRARK_FRIENDLY`.
const FACTION_GRARK_FRIENDLY: u32 = 29;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_START: i32 = -1_000_873;
const SAY_PAY: i32 = -1_000_874;
const SAY_FIRST_AMBUSH_START: i32 = -1_000_875;
const SAY_FIRST_AMBUSH_END: i32 = -1_000_876;
const SAY_SEC_AMBUSH_START: i32 = -1_000_877;
const SAY_SEC_AMBUSH_END: i32 = -1_000_878;
const SAY_THIRD_AMBUSH_START: i32 = -1_000_879;
const SAY_THIRD_AMBUSH_END: i32 = -1_000_880;
const EMOTE_LAUGH: i32 = -1_000_881;
const SAY_LAST_STAND: i32 = -1_000_882;
const SAY_LEXLORT_1: i32 = -1_000_883;
const SAY_LEXLORT_2: i32 = -1_000_884;
const EMOTE_RAISE_AXE: i32 = -1_000_885;
const EMOTE_LOWER_HAND: i32 = -1_000_886;
const SAY_LEXLORT_3: i32 = -1_000_887;
const SAY_LEXLORT_4: i32 = -1_000_888;
const EMOTE_SUBMIT: i32 = -1_000_889;
const SAY_AGGRO: i32 = -1_000_890;
/// `UNIT_STAND_STATE_KNEEL` / `_DEAD`. upstream: Unit.h.
const STAND_STATE_KNEEL: u8 = 8;
const STAND_STATE_DEAD: u8 = 7;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: SharedDefines.h.
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// He submits at this health once shackled. upstream: the `GetHealthPercent() <= 25` check.
const GRARK_SUBMIT_PCT: f32 = 0.25;
/// The kill tallies that end each ambush. upstream: the `m_uiKilledCreatures` switch (4/8/11).
const AMBUSH_TALLIES: [(u8, i32); 3] = [
    (4, SAY_FIRST_AMBUSH_END),
    (8, SAY_SEC_AMBUSH_END),
    (11, SAY_THIRD_AMBUSH_END),
];
/// The `on_notify` code the Capture Grark spell raises. (Local protocol.)
const NOTIFY_GRARK_CAPTURED: u32 = 1;

/// upstream: `CaptureGrark` (spell 14250) — shackles Grark so he can be marched off rather than
/// killed. Signals his AI (the `AI_EVENT_CUSTOM_A` translation).
pub struct CaptureGrark;

impl SpellScript for CaptureGrark {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `ctx.me()` is the struck Grark; raise the capture signal on his own AI.
        let grark = ctx.me();
        ctx.notify(grark, NOTIFY_GRARK_CAPTURED);
    }
}

/// One ambush wave's summons: `(entry, x, y, z, o)`.
struct Ambush {
    spawns: &'static [(u32, f32, f32, f32, f32)],
}

/// The first two ambushes (mobs that pile onto the player on arrival). upstream: the WP 12/24 summons.
const AMBUSH_1: Ambush = Ambush {
    spawns: &[
        (NPC_BLACKROCK_AMBUSHER, -7_844.3, -1_521.6, 139.2, 0.0),
        (NPC_BLACKROCK_AMBUSHER, -7_860.4, -1_507.8, 141.0, 6.0),
        (NPC_BLACKROCK_RAIDER, -7_845.6, -1_508.1, 138.8, 6.1),
        (NPC_BLACKROCK_RAIDER, -7_859.8, -1_521.8, 139.2, 6.2),
    ],
};
const AMBUSH_2: Ambush = Ambush {
    spawns: &[
        (NPC_BLACKROCK_AMBUSHER, -8_035.3, -1_222.2, 135.5, 5.1),
        (NPC_FLAMESCALE_DRAGONSPAWN, -8_037.5, -1_216.9, 135.8, 5.1),
        (NPC_BLACKROCK_AMBUSHER, -8_009.5, -1_222.1, 139.2, 3.9),
        (NPC_FLAMESCALE_DRAGONSPAWN, -8_007.1, -1_219.4, 140.1, 3.9),
    ],
};
/// The Searscale drakes, summoned at WP 28 and set on the player at WP 30. upstream: the WP 28 summons.
const DRAKE_SPAWNS: [(f32, f32, f32, f32); 3] = [
    (-7_897.8, -1_123.1, 233.4, 3.0),
    (-7_898.8, -1_125.1, 193.9, 3.0),
    (-7_895.6, -1_119.5, 194.5, 3.1),
];
/// The executioners summoned for the finale. upstream: the WP 45 summons.
const NUZARK_SPAWN: (f32, f32, f32, f32) = (-7_532.3, -1_029.4, 258.0, 2.7);
const LEXLORT_SPAWN: (f32, f32, f32, f32) = (-7_532.8, -1_032.9, 258.2, 2.5);
const AMBUSH_DESPAWN_MS: u32 = 20_000;
const DRAKE_DESPAWN_MS: u32 = 60_000;
const EXECUTIONER_DESPAWN_MS: u32 = 40_000;

/// One step of the execution finale. upstream: `aOutroDialogue` + `JustDidDialogueStep`.
struct OutroStep {
    speaker: OutroSpeaker,
    text: i32,
    action: OutroAction,
    delay_ms: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutroSpeaker {
    Grark,
    Lexlort,
    Nuzark,
    Silent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutroAction {
    None,
    Kneel,
    FakeDeath,
    RewardSuicide,
}

const fn outro(speaker: OutroSpeaker, text: i32, action: OutroAction, delay_ms: u32) -> OutroStep {
    OutroStep {
        speaker,
        text,
        action,
        delay_ms,
    }
}

/// The finale ladder. upstream: `aOutroDialogue` (with each step's `JustDidDialogueStep` action).
const OUTRO: &[OutroStep] = &[
    outro(OutroSpeaker::Grark, SAY_LAST_STAND, OutroAction::None, 5000),
    outro(
        OutroSpeaker::Lexlort,
        SAY_LEXLORT_1,
        OutroAction::Kneel,
        3000,
    ),
    outro(
        OutroSpeaker::Lexlort,
        SAY_LEXLORT_2,
        OutroAction::None,
        5000,
    ),
    outro(
        OutroSpeaker::Nuzark,
        EMOTE_RAISE_AXE,
        OutroAction::None,
        4000,
    ),
    outro(
        OutroSpeaker::Lexlort,
        EMOTE_LOWER_HAND,
        OutroAction::None,
        3000,
    ),
    outro(
        OutroSpeaker::Lexlort,
        SAY_LEXLORT_3,
        OutroAction::None,
        3000,
    ),
    outro(OutroSpeaker::Silent, 0, OutroAction::FakeDeath, 5000),
    outro(
        OutroSpeaker::Lexlort,
        SAY_LEXLORT_4,
        OutroAction::RewardSuicide,
        0,
    ),
];

/// upstream: `npc_grark_lorkrubAI` — the captured ogre: shackled (Capture Grark) and beaten to
/// submission, he is then escorted through three ambushes to Flame Crest, where the Blackrock
/// executioners put him to death (the quest completes as the axe falls).
#[derive(Default)]
pub struct GrarkLorkrubAi {
    /// Captured (Capture Grark landed). upstream: `m_shackled`.
    shackled: bool,
    /// He has already submitted (don't repeat). upstream: implicit in the faction swap.
    submitted: bool,
    /// Ambush kill tally. upstream: `m_uiKilledCreatures`.
    killed: u8,
    /// The Searscale drakes awaiting the WP-30 cue. upstream: `m_lSearscaleGuidList`.
    drakes: Vec<ObjectGuid>,
    nuzark: Option<ObjectGuid>,
    lexlort: Option<ObjectGuid>,
    /// The finale ladder position (0 = not running).
    outro: usize,
    outro_ms: u32,
}

impl GrarkLorkrubAi {
    fn run_outro(&mut self, ctx: &mut ScriptCtx<'_>) {
        let Some(step) = OUTRO.get(self.outro - 1) else {
            self.outro = 0;
            return;
        };
        match step.speaker {
            OutroSpeaker::Grark => ctx.script_text(step.text, None),
            OutroSpeaker::Lexlort => {
                if let Some(lexlort) = self.lexlort {
                    ctx.creature_text(lexlort, step.text, None);
                }
            }
            OutroSpeaker::Nuzark => {
                if let Some(nuzark) = self.nuzark {
                    ctx.creature_text(nuzark, step.text, None);
                }
            }
            OutroSpeaker::Silent => {}
        }
        match step.action {
            OutroAction::Kneel => ctx.set_stand_state(STAND_STATE_KNEEL),
            OutroAction::FakeDeath => {
                ctx.move_idle();
                ctx.set_stand_state(STAND_STATE_DEAD);
            }
            OutroAction::RewardSuicide => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_PRECARIOUS_PREDICAMENT);
                }
                ctx.despawn_after(0);
            }
            OutroAction::None => {}
        }
        self.outro_ms = step.delay_ms;
        self.outro += 1;
    }

    fn summon_ambush(ctx: &mut ScriptCtx<'_>, ambush: &Ambush) {
        let player = ctx.escort_player();
        for &(entry, x, y, z, o) in ambush.spawns {
            ctx.summon_at(
                entry,
                (x, y, z, o),
                TempSpawn::timed_ooc(AMBUSH_DESPAWN_MS),
                player,
                None,
            );
        }
    }
}

impl CreatureScript for GrarkLorkrubAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        if !ctx.is_escorting() {
            *self = Self::default();
        }
        ctx.set_death_prevention(false);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        if !ctx.is_escorting() {
            ctx.script_text(SAY_AGGRO, None);
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // upstream: ReceiveAIEvent(CUSTOM_A) — Capture Grark shackles him (no longer killable).
        if event == NOTIFY_GRARK_CAPTURED {
            self.shackled = true;
            ctx.set_death_prevention(true);
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest == QUEST_PRECARIOUS_PREDICAMENT {
            ctx.start_escort(Some(player), quest);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        match point_id {
            1 => ctx.script_text(SAY_START, None),
            7 => ctx.script_text(SAY_PAY, None),
            12 => {
                ctx.script_text(SAY_FIRST_AMBUSH_START, None);
                ctx.set_escort_paused(true);
                Self::summon_ambush(ctx, &AMBUSH_1);
            }
            24 => {
                ctx.script_text(SAY_SEC_AMBUSH_START, None);
                ctx.set_escort_paused(true);
                Self::summon_ambush(ctx, &AMBUSH_2);
            }
            28 => {
                for &(x, y, z, o) in &DRAKE_SPAWNS {
                    ctx.summon_at(
                        NPC_SEARSCALE_DRAKE,
                        (x, y, z, o),
                        TempSpawn::timed_ooc(DRAKE_DESPAWN_MS),
                        None,
                        None,
                    );
                }
            }
            30 => {
                ctx.script_text(SAY_THIRD_AMBUSH_START, None);
                ctx.set_escort_paused(true);
                if let Some(player) = ctx.escort_player() {
                    for drake in self.drakes.clone() {
                        ctx.start_attack(drake, player);
                    }
                }
            }
            36 => ctx.script_text(EMOTE_LAUGH, None),
            45 => {
                ctx.set_escort_paused(true);
                self.nuzark = Some(ctx.summon_at(
                    NPC_NUZARK,
                    NUZARK_SPAWN,
                    TempSpawn::timed(EXECUTIONER_DESPAWN_MS),
                    None,
                    None,
                ));
                self.lexlort = Some(ctx.summon_at(
                    NPC_LEXLORT,
                    LEXLORT_SPAWN,
                    TempSpawn::timed(EXECUTIONER_DESPAWN_MS),
                    None,
                    None,
                ));
                self.outro = 1;
                self.outro_ms = 1;
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // Drakes wait for their cue; the executioners are tracked as speakers; the ambush mobs
        // already attack on arrival (summoned with the player as target).
        if entry == NPC_SEARSCALE_DRAKE {
            self.drakes.push(summon);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        self.drakes.retain(|&d| d != summon);
        self.killed += 1;
        for &(tally, text) in &AMBUSH_TALLIES {
            if self.killed == tally {
                ctx.script_text(text, None);
                ctx.set_escort_paused(false);
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The execution finale.
        if self.outro != 0 {
            if self.outro_ms > diff {
                self.outro_ms -= diff;
            } else {
                self.run_outro(ctx);
            }
            return;
        }
        // Shackled and beaten down: he submits and offers the quest. upstream: HandleLowHp.
        if self.shackled && !self.submitted && ctx.health_pct() <= GRARK_SUBMIT_PCT {
            self.submitted = true;
            ctx.script_text(EMOTE_SUBMIT, None);
            ctx.set_faction_temporary(FACTION_GRARK_FRIENDLY, TEMPFACTION_RESTORE_RESPAWN);
            ctx.set_death_prevention(false);
            ctx.stop_combat();
            ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true);
        }
    }
}
