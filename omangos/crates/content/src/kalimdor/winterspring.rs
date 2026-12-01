//! Winterspring: Guardians of the Altar — Ranshalla is escorted through the Owl Thicket
//! lighting torches, then channels the Altar of Elune to summon the priestesses' shades for
//! a long revelation cinematic.
//!
//! The torches and the altar are lit by the player using the `go_elune_fire` gameobjects,
//! which signal Ranshalla to continue. Adaptations from the C++ (all cosmetic): the
//! priestesses/guardian/voice are summoned at their final positions (no walk choreography);
//! the gem/aura/light gameobject *respawns* (pure visual effects) are skipped; and the
//! altar cinematic plays in place at the altar rather than walking the final waypoints.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/winterspring.cpp`
//! [`npc_ranshallaAI`], `GOUse_go_elune_fire`.
//! upstream: `vmangos-core/src/scripts/kalimdor/winterspring/winterspring.cpp`
//! [`npc_umi_yetiAI`] (cmangos inert/missing).

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, GoUseScript, GossipRow, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// Guardians of the Altar. upstream: `QUEST_GUARDIANS_ALTAR`.
const QUEST_GUARDIANS_ALTAR: u32 = 4901;
/// upstream: the `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_QUEST_START: i32 = -1_000_739;
const SAY_ENTER_OWL_THICKET: i32 = -1_000_707;
const SAY_REACH_TORCH_FIRST: i32 = -1_000_708; // 3 reach-torch lines (-708..-710)
const SAY_AFTER_TORCH_FIRST: i32 = -1_000_711; // 2 after-torch lines (-711..-712)
const SAY_REACH_ALTAR_1: i32 = -1_000_713;
const SAY_REACH_ALTAR_2: i32 = -1_000_714;
const SAY_RANSHALLA_ALTAR_1: i32 = -1_000_715;
const SAY_RANSHALLA_ALTAR_2: i32 = -1_000_716;
const SAY_PRIESTESS_ALTAR_3: i32 = -1_000_717;
const SAY_PRIESTESS_ALTAR_4: i32 = -1_000_718;
const SAY_RANSHALLA_ALTAR_5: i32 = -1_000_719;
const SAY_RANSHALLA_ALTAR_6: i32 = -1_000_720;
const SAY_PRIESTESS_ALTAR_7: i32 = -1_000_721;
const SAY_PRIESTESS_ALTAR_8: i32 = -1_000_722;
const SAY_PRIESTESS_ALTAR_9: i32 = -1_000_723;
const SAY_PRIESTESS_ALTAR_10: i32 = -1_000_724;
const SAY_PRIESTESS_ALTAR_11: i32 = -1_000_725;
const SAY_PRIESTESS_ALTAR_12: i32 = -1_000_726;
const SAY_PRIESTESS_ALTAR_13: i32 = -1_000_727;
const SAY_PRIESTESS_ALTAR_14: i32 = -1_000_728;
const SAY_VOICE_ALTAR_15: i32 = -1_000_729;
const SAY_PRIESTESS_ALTAR_16: i32 = -1_000_730;
const SAY_PRIESTESS_ALTAR_17: i32 = -1_000_731;
const SAY_PRIESTESS_ALTAR_18: i32 = -1_000_732;
const SAY_PRIESTESS_ALTAR_19: i32 = -1_000_733;
const SAY_PRIESTESS_ALTAR_20: i32 = -1_000_734;
const SAY_PRIESTESS_ALTAR_21: i32 = -1_000_735;
const SAY_QUEST_END_1: i32 = -1_000_736;
const SAY_QUEST_END_2: i32 = -1_000_737;
const EMOTE_CHANT_SPELL: i32 = -1_000_738;
/// Ranshalla's torch/altar channel. upstream: `SPELL_LIGHT_TORCH`.
const SPELL_LIGHT_TORCH: u32 = 18_953;
/// upstream: `NPC_PRIESTESS_ELUNE` / `NPC_VOICE_ELUNE` / `NPC_GUARDIAN_ELUNE`.
const NPC_PRIESTESS_ELUNE: u32 = 12_116;
const NPC_VOICE_ELUNE: u32 = 12_152;
const NPC_GUARDIAN_ELUNE: u32 = 12_140;
/// The fire torches and the altar (the `go_elune_fire`-scripted gameobjects). upstream: `GO_*`.
const GO_ELUNE_FIRE: u32 = 177_417;
const GO_ELUNE_ALTAR: u32 = 177_404;
/// `GO_FLAG_NO_INTERACT`. upstream: SharedDefines.h.
const GO_FLAG_NO_INTERACT: u32 = 0x10;
/// `UNIT_STAND_STATE_KNEEL`. upstream: Unit.h.
const STAND_STATE_KNEEL: u8 = 8;
/// `FACTION_ESCORT_A_NEUTRAL_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_A_NEUTRAL_PASSIVE: u32 = 10;
/// How near the torch/altar/priestess positions are searched. upstream: the `10.0f`/`20.0f`.
const ALTAR_REACH: f32 = 10.0;
/// The priestess shade positions. upstream: `aWingThicketLocations` [3]/[4]/[2].
const PRIESTESS_1_POS: (f32, f32, f32, f32) = (5518.38, -4913.47, 845.57, 4.58);
const PRIESTESS_2_POS: (f32, f32, f32, f32) = (5510.36, -4921.17, 846.33, 6.15);
const GUARDIAN_POS: (f32, f32, f32, f32) = (5497.35, -4906.49, 850.83, 2.76);

/// The notify codes the `go_elune_fire` script sends Ranshalla. upstream: `DoContinueEscort`.
const NOTIFY_TORCH_LIT: u32 = 1;
const NOTIFY_ALTAR_LIT: u32 = 2;

/// One cinematic step: who speaks (`Speaker`), the line, and the delay before the next.
struct CineStep {
    speaker: Speaker,
    text: i32,
    delay_ms: u32,
}

/// Who speaks a cinematic line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Speaker {
    Ranshalla,
    Priestess1,
    Priestess2,
    Voice,
}

const fn step(speaker: Speaker, text: i32, delay_ms: u32) -> CineStep {
    CineStep {
        speaker,
        text,
        delay_ms,
    }
}

/// The altar revelation, in order. upstream: `aIntroDialogue` (from the priestess summon
/// onward), flattened to a linear timer ladder. The `SAY_PRIESTESS_ALTAR_13` step also
/// summons the Voice + Guardian; the `_21` step is the last spoken line before the outro.
const CINEMATIC: &[CineStep] = &[
    step(Speaker::Ranshalla, SAY_RANSHALLA_ALTAR_2, 4000),
    step(Speaker::Priestess2, SAY_PRIESTESS_ALTAR_3, 1000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_4, 4000),
    step(Speaker::Ranshalla, SAY_RANSHALLA_ALTAR_5, 4000),
    step(Speaker::Ranshalla, SAY_RANSHALLA_ALTAR_6, 4000),
    step(Speaker::Priestess2, SAY_PRIESTESS_ALTAR_7, 4000),
    step(Speaker::Priestess2, SAY_PRIESTESS_ALTAR_8, 5000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_9, 4000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_10, 5000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_11, 4000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_12, 5000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_13, 8000), // summons Voice + Guardian
    step(Speaker::Voice, SAY_VOICE_ALTAR_15, 5000),
    step(Speaker::Priestess2, SAY_PRIESTESS_ALTAR_14, 4000),
    step(Speaker::Priestess2, SAY_PRIESTESS_ALTAR_16, 6000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_17, 5000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_18, 3000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_19, 4000),
    step(Speaker::Priestess1, SAY_PRIESTESS_ALTAR_20, 10_000),
    step(Speaker::Priestess2, SAY_PRIESTESS_ALTAR_21, 3000),
    step(Speaker::Ranshalla, SAY_QUEST_END_1, 2000),
];
/// The step index that summons the Voice + Guardian (the `SAY_PRIESTESS_ALTAR_13` step).
const CINE_SUMMON_STEP: usize = 11;

/// One of the after-torch resume lines. upstream: `urand(0, 1)` over `SAY_AFTER_TORCH_*`.
fn after_torch_line() -> i32 {
    SAY_AFTER_TORCH_FIRST - rand::rng().random_range(0..2)
}
/// One of the reach-torch lines. upstream: `urand(0, 2)` over `SAY_REACH_TORCH_*`.
fn reach_torch_line() -> i32 {
    SAY_REACH_TORCH_FIRST - rand::rng().random_range(0..3)
}

/// upstream: `npc_ranshallaAI` — the torch escort then the altar cinematic.
#[derive(Default)]
pub struct RanshallaAi {
    /// Counts down to resuming after a torch is lit (0 = not waiting). upstream: `m_uiDelayTimer`.
    resume_ms: u32,
    /// The reach-altar intro ladder position (0 = idle). upstream: the wp39 dialogue.
    altar_intro: u32,
    /// Counts down within the altar intro / cinematic.
    step_ms: u32,
    /// The cinematic position (0 = not running, else index+1 into `CINEMATIC`).
    cine: usize,
    /// The summoned shades, for their lines. upstream: the priestess/voice guids.
    priestess1: Option<ObjectGuid>,
    priestess2: Option<ObjectGuid>,
    voice: Option<ObjectGuid>,
}

impl RanshallaAi {
    /// Channels a torch (or the altar): face it, make it interactable, chant, pause.
    /// upstream: `DoChannelTorchSpell`.
    fn channel(ctx: &mut ScriptCtx<'_>, altar: bool) {
        let go_entry = if altar { GO_ELUNE_ALTAR } else { GO_ELUNE_FIRE };
        if let Some(go) = ctx.nearest_gameobject_guid(go_entry, ALTAR_REACH) {
            ctx.set_go_flag(go, GO_FLAG_NO_INTERACT, false);
        }
        if !altar {
            ctx.script_text(reach_torch_line(), None);
        }
        ctx.script_text(EMOTE_CHANT_SPELL, None);
        let me = ctx.me();
        ctx.cast(me, SPELL_LIGHT_TORCH);
        ctx.set_escort_paused(true);
    }

    /// Speaks a cinematic line as the right shade.
    fn say_cine(&self, ctx: &mut ScriptCtx<'_>, speaker: Speaker, text: i32) {
        let guid = match speaker {
            Speaker::Ranshalla => Some(ctx.me()),
            Speaker::Priestess1 => self.priestess1,
            Speaker::Priestess2 => self.priestess2,
            Speaker::Voice => self.voice,
        };
        if let Some(guid) = guid {
            ctx.creature_text(guid, text, None);
        }
    }
}

impl CreatureScript for RanshallaAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.resume_ms = 0;
        self.altar_intro = 0;
        self.step_ms = 0;
        self.cine = 0;
        self.priestess1 = None;
        self.priestess2 = None;
        self.voice = None;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_ranshalla.
        if quest != QUEST_GUARDIANS_ALTAR {
            return;
        }
        ctx.script_text(SAY_QUEST_START, None);
        // upstream: `Start(false, pPlayer, pQuest, true)` — instant respawn.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::WALK_INSTANT_RESPAWN);
        ctx.set_faction_temporary(
            FACTION_ESCORT_A_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            3 => ctx.script_text(SAY_ENTER_OWL_THICKET, None),
            10 | 15 | 20 | 25 | 36 => Self::channel(ctx, false),
            39 => {
                // Reach the altar: a short intro, then channel the altar.
                ctx.set_escort_paused(true);
                self.altar_intro = 1;
                self.step_ms = 1;
            }
            _ => {}
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // The player lit a torch or the altar. upstream: DoContinueEscort.
        match event {
            NOTIFY_TORCH_LIT => {
                ctx.script_text(after_torch_line(), None);
                self.resume_ms = 2000;
            }
            NOTIFY_ALTAR_LIT => {
                // The altar is lit: summon the priestess shades and begin the cinematic.
                ctx.script_text(SAY_RANSHALLA_ALTAR_1, None);
                self.priestess1 = Some(ctx.summon_at(
                    NPC_PRIESTESS_ELUNE,
                    PRIESTESS_1_POS,
                    TempSpawn::corpse(),
                    None,
                    None,
                ));
                self.priestess2 = Some(ctx.summon_at(
                    NPC_PRIESTESS_ELUNE,
                    PRIESTESS_2_POS,
                    TempSpawn::corpse(),
                    None,
                    None,
                ));
                self.cine = 1;
                self.step_ms = 2000;
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Resume the walk a beat after a torch is lit. upstream: m_uiDelayTimer.
        if self.resume_ms != 0 {
            if self.resume_ms <= diff {
                self.resume_ms = 0;
                ctx.set_escort_paused(false);
            } else {
                self.resume_ms -= diff;
            }
        }
        // The reach-altar intro: two lines, then channel the altar.
        if self.altar_intro != 0 {
            if self.step_ms > diff {
                self.step_ms -= diff;
            } else {
                match self.altar_intro {
                    1 => {
                        ctx.script_text(SAY_REACH_ALTAR_1, None);
                        self.altar_intro = 2;
                        self.step_ms = 2000;
                    }
                    2 => {
                        ctx.script_text(SAY_REACH_ALTAR_2, None);
                        self.altar_intro = 3;
                        self.step_ms = 3000;
                    }
                    _ => {
                        self.altar_intro = 0;
                        Self::channel(ctx, true); // wait for the player to light the altar
                    }
                }
            }
        }
        // The altar revelation cinematic.
        if self.cine != 0 {
            if self.step_ms > diff {
                self.step_ms -= diff;
            } else if let Some(entry) = CINEMATIC.get(self.cine - 1) {
                self.say_cine(ctx, entry.speaker, entry.text);
                if self.cine - 1 == CINE_SUMMON_STEP {
                    // Summon the Voice and Guardian for the second half. upstream:
                    // the SAY_PRIESTESS_ALTAR_13 step.
                    let me_pos = ctx.position();
                    self.voice = Some(ctx.summon_at(
                        NPC_VOICE_ELUNE,
                        (me_pos.0, me_pos.1, me_pos.2, me_pos.3),
                        TempSpawn::timed(30_000),
                        None,
                        None,
                    ));
                    ctx.summon_at(
                        NPC_GUARDIAN_ELUNE,
                        GUARDIAN_POS,
                        TempSpawn::timed_ooc_or_corpse(30_000),
                        None,
                        None,
                    );
                }
                self.step_ms = entry.delay_ms;
                self.cine += 1;
            } else {
                // Outro: kneel at the altar, reward, despawn.
                ctx.script_text(SAY_QUEST_END_2, None);
                ctx.set_stand_state(STAND_STATE_KNEEL);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_GUARDIANS_ALTAR);
                }
                ctx.despawn_after(60_000);
                self.cine = 0;
            }
        }
    }
}

/// `go_elune_fire` (the torches 177417 and the altar 177404): lighting one tells the nearby
/// Ranshalla to continue. upstream: `GOUse_go_elune_fire`.
pub struct GoEluneFire;

impl GoUseScript for GoEluneFire {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let altar = ctx.target().entry() == GO_ELUNE_ALTAR;
        if let Some(ranshalla) = ctx.nearest_creature(NPC_RANSHALLA, ALTAR_REACH) {
            ctx.notify(
                ranshalla,
                if altar {
                    NOTIFY_ALTAR_LIT
                } else {
                    NOTIFY_TORCH_LIT
                },
            );
        }
        false
    }
}

/// Ranshalla, found by the torch/altar gameobjects. upstream: `NPC_RANSHALLA`.
const NPC_RANSHALLA: u32 = 10_300;

// ───────────────────────────── npc_artorius ─────────────────────────────

/// Artorius the Doombringer — the demon revealed by the gossip taunt. upstream:
/// `NPC_ARTORIUS_THE_DOOMBRINGER`.
const NPC_ARTORIUS_THE_DOOMBRINGER: u32 = 14_535;
/// The enforcer summoned against anyone but the lone questing hunter. upstream: `NPC_THE_CLEANER`.
const NPC_THE_CLEANER: u32 = 14_503;

/// Stave of the Ancients. upstream: `QUEST_STAVE_OF_THE_ANCIENTS`.
const QUEST_STAVE_OF_THE_ANCIENTS: u32 = 7636;

/// Demon combat spells. upstream: `SPELL_DEMONIC_FRENZY` / `_DOOM` / `_STINGING_TRAUMA`.
const SPELL_DEMONIC_FRENZY: u32 = 23_257;
const SPELL_DEMONIC_DOOM: u32 = 23_298;
const SPELL_STINGING_TRAUMA: u32 = 23_299;
/// Serpent Sting ranks 8/9 — the only thing that pierces the demon and earns the poison
/// riposte. upstream: the `SpellHit` id check.
const SPELL_SERPENT_STING_R8: u32 = 13_555;
const SPELL_SERPENT_STING_R9: u32 = 25_295;

/// "%s is stricken by a virulent poison." upstream: `EMOTE_POISON`.
const EMOTE_POISON: i32 = -1_001_251;
/// upstream: `EMOTE_ONESHOT_ROAR`.
const EMOTE_ONESHOT_ROAR: u32 = 15;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: Unit.h.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `CLASS_HUNTER`. upstream: SharedDefines.h.
const CLASS_HUNTER: u8 = 3;

/// The Amiable's default gossip text — its `npc_gossip` override (spawn guid 42301).
/// upstream: `Player::GetGossipTextId(pCreature)`.
const GOSSIP_TEXT_ARTORIUS: u32 = 7045;
/// "Show me your real face, demon." upstream: `GOSSIP_ITEM`.
const GOSSIP_ITEM_REVEAL: &str = "Show me your real face, demon.";

/// upstream: `Reset()` snaps the Amiable back to its patrol start.
const ARTORIUS_HOME: (f32, f32, f32, f32) = (7909.71, -4598.67, 710.008, 0.606_013);

/// Which side of the disguise Artorius is currently in. upstream: the `GetEntry()` switch in
/// `Reset` plus the `m_bTransform` flag.
#[derive(Default, PartialEq, Eq)]
enum ArtoriusPhase {
    /// The friendly disguise: patrols, offers the taunt, does nothing in combat.
    #[default]
    Amiable,
    /// The taunt has been spoken; counting down the roar + transform.
    Transforming,
    /// The revealed demon: hunter-gated fight with doom/frenzy casts.
    Doombringer,
}

/// upstream: `npc_artoriusAI` — the Stave of the Ancients demon disguised as the affable
/// Artorius. Taunting him via gossip (or attacking him) reveals the Doombringer, who will only
/// duel the lone questing hunter; any interference summons the Cleaner. He casts Demonic Doom at
/// range and works himself into a Frenzy, and a hunter's Serpent Sting provokes a poison riposte.
#[derive(Default)]
pub struct ArtoriusAi {
    phase: ArtoriusPhase,
    /// Roar emote / transform countdowns. upstream: `m_uiTransformEmote_Timer` / `m_uiTransform_Timer`.
    transform_emote_ms: u32,
    transform_ms: u32,
    /// The hunter permitted to fight the demon. upstream: `m_hunterGuid`.
    hunter: Option<ObjectGuid>,
    /// Demon combat clocks. upstream: `m_uiDemonic_Doom_Timer` / `m_uiDemonic_Frenzy_Timer`.
    demonic_doom_ms: u32,
    demonic_frenzy_ms: u32,
    /// Un-engaged idle despawn. upstream: `m_uiDespawn_Timer` (20 min).
    despawn_ms: u32,
}

impl ArtoriusAi {
    /// upstream: the `NPC_ARTORIUS_THE_AMIABLE` branch of `Reset` — snap home, re-enable the
    /// gossip taunt, arm the transform clocks. (The C++ also re-inits waypoint movement; the
    /// creature's DB waypoints already drive that, so only the snap-home is replicated.)
    fn enter_amiable(&mut self, ctx: &mut ScriptCtx<'_>) {
        let (x, y, z, o) = ARTORIUS_HOME;
        ctx.near_teleport(x, y, z, o);
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
        self.phase = ArtoriusPhase::Amiable;
        self.transform_emote_ms = 5_000;
        self.transform_ms = 10_000;
    }

    /// upstream: the `NPC_ARTORIUS_THE_DOOMBRINGER` branch of `Reset` — clear the hunter, arm the
    /// combat clocks, and start the 20-minute idle despawn (preserved if already running).
    fn enter_doombringer(&mut self) {
        self.phase = ArtoriusPhase::Doombringer;
        self.hunter = None;
        self.demonic_doom_ms = 7_500;
        self.demonic_frenzy_ms = rand::rng().random_range(5_000..=8_000);
        if self.despawn_ms == 0 {
            self.despawn_ms = 20 * 60 * 1000;
        }
    }

    /// upstream: `BeginEvent` — stop wandering, drop the gossip flag, start the transform clock.
    fn begin_event(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) {
        self.hunter = Some(player);
        ctx.move_idle();
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
        self.phase = ArtoriusPhase::Transforming;
    }

    /// upstream: `DemonDespawn` — schedule the 15-minute respawn, optionally hand the demon's
    /// threat list to a freshly summoned Cleaner, then force-despawn.
    fn demon_despawn(ctx: &mut ScriptCtx<'_>, summon_cleaner: bool) {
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
            for target in ctx.threat_list_ordered() {
                if ctx.unit_health(target) > 0 {
                    ctx.start_attack(cleaner, target);
                }
            }
        }
        ctx.despawn();
    }
}

impl CreatureScript for ArtoriusAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Key off the live entry: a respawn reverts the morph to the Amiable, an evade of the
        // revealed demon keeps the Doombringer. upstream: the `switch (GetEntry())` in `Reset`.
        if ctx.entry() == NPC_ARTORIUS_THE_DOOMBRINGER {
            self.enter_doombringer();
        } else {
            self.enter_amiable(ctx);
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: the taunt option shows only while the quest is incomplete.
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
        ctx.send_gossip_menu(player, GOSSIP_TEXT_ARTORIUS, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        _action: u32,
    ) {
        // upstream: `GossipSelect_npc_artorius` closes and reveals on ANY row (it ignores `uiAction`).
        ctx.close_gossip(player);
        self.begin_event(ctx, player);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: only a hunter (and, once claimed, only that hunter) may fight the demon;
        // anyone else summons the Cleaner. Applies in both forms, as in the C++.
        if ctx.unit_class(who) == CLASS_HUNTER && self.hunter.is_none_or(|h| h == who) {
            self.hunter = Some(who);
        } else {
            Self::demon_despawn(ctx, true);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: a clean kill earns a 2-hour respawn.
        ctx.set_respawn_delay(2 * 60 * 60);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: Serpent Sting (rank 8/9) provokes Stinging Trauma + the poison emote.
        if spell == SPELL_SERPENT_STING_R8 || spell == SPELL_SERPENT_STING_R9 {
            // upstream: `DoCastSpellIfCan(m_creature, SPELL_STINGING_TRAUMA, CAST_TRIGGERED)`.
            ctx.cast_triggered_at_self(SPELL_STINGING_TRAUMA);
            ctx.script_text(EMOTE_POISON, None);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Amiable → Doombringer choreography: roar at 5 s, transform at 10 s.
        if self.phase == ArtoriusPhase::Transforming {
            if self.transform_emote_ms != 0 {
                if self.transform_emote_ms <= diff {
                    ctx.emote(EMOTE_ONESHOT_ROAR);
                    self.transform_emote_ms = 0;
                } else {
                    self.transform_emote_ms -= diff;
                }
            }
            if self.transform_ms < diff {
                ctx.morph(NPC_ARTORIUS_THE_DOOMBRINGER);
                self.enter_doombringer();
            } else {
                self.transform_ms -= diff;
            }
            return;
        }

        // The Amiable disguise does nothing else in its update.
        if self.phase != ArtoriusPhase::Doombringer {
            return;
        }

        // upstream: once the 20-minute idle elapses, despawn (no Cleaner) the moment the demon
        // is out of combat. The timer stays pinned while engaged so it retries each tick. A
        // creature with an empty threat list is, for AI purposes, out of combat (`!IsInCombat`).
        if self.despawn_ms != 0 {
            if self.despawn_ms <= diff {
                if ctx.health() > 0 && ctx.threat_list_size() == 0 {
                    Self::demon_despawn(ctx, false);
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
            Self::demon_despawn(ctx, true);
            return;
        }

        if self.demonic_frenzy_ms < diff {
            let me = ctx.me();
            if ctx.cast(me, SPELL_DEMONIC_FRENZY) {
                self.demonic_frenzy_ms = rand::rng().random_range(15_000..=20_000);
            }
        } else {
            self.demonic_frenzy_ms -= diff;
        }

        if self.demonic_doom_ms < diff {
            // upstream: throttled to once per 7.5 s, and only inside a (lag-shortened) 25-yd range.
            self.demonic_doom_ms = 7_500;
            if ctx.within_dist(victim, 25.0) {
                ctx.cast(victim, SPELL_DEMONIC_DOOM);
            }
        } else {
            self.demonic_doom_ms -= diff;
        }
    }
}

// ───────────────────────────── npc_umi_yeti ─────────────────────────────

/// Unsummon Yeti — the spell Umi casts to dismiss the mechanical yeti companion at the end of
/// "Are We There, Yeti?". upstream: `SPELL_UNSUMMON_YETI`.
const SPELL_UNSUMMON_YETI: u32 = 17_163;
/// How long the yeti lingers after it is dismissed. upstream: `ForcedDespawn(1000)`.
const UMI_YETI_DESPAWN_MS: u32 = 1000;

/// upstream: `npc_umi_yetiAI` — Umi's Mechanical Yeti, an escort companion that does nothing on
/// its own and powers down (stops moving, then despawns) the moment Umi's Unsummon Yeti lands on
/// it, ending the quest. upstream: the empty `Reset`/`UpdateAI`/`MoveInLineOfSight` and the
/// `SpellHit` dismiss.
pub struct UmiYetiAi;

impl CreatureScript for UmiYetiAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — Unsummon Yeti stops the companion and despawns it after a beat.
        if spell == SPELL_UNSUMMON_YETI {
            ctx.move_idle();
            ctx.despawn_after(UMI_YETI_DESPAWN_MS);
        }
    }
}
