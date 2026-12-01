//! Shadowfang Keep creature scripts (the C++ `shadowfang_keep/` tree).
//!
//! Ports **Archmage Arugal** (`boss_arugal`): the worgen summoner's combat — a full caster who
//! rains Void Bolt, drops Thundershock on melee crowders, lays Arugal's Curse on a random raider,
//! and shadow-ports between the spawn ledge, the upper ledge, and the stairs. Plus the **Void
//! Walkers** (`mob_arugal_voidwalker`) — Dark-Offering shades whose deaths open the Sorcerer door —
//! and both Arugal cinematics: the **Vincent/Arugal intro** (Vincent dies, Arugal fades in, taunts,
//! and teleports out) and the **Fenrus appear-event** (the Archmage claims Fenrus with shadow flame
//! and lightning, then vanishes leaving four Void Walkers). Plus the **trapped prisoners**
//! (`npc_shadowfang_prisoner`) — Sorcerer Ashcrombe and Deathstalker Adamant, each gossip-freed to
//! escort to the courtyard door, unlock it (opening it via the instance), and see themselves off.
//! Plus **Deathstalker Vincent** (`npc_deathstalker_vincent`) — the intro's hostile NPC, unkillable
//! by players (a denied killing blow leaves him friendly and evading with his dying words; the
//! cinematic's dead pose is what truly fells him).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/shadowfang_keep/`
//! [`boss_arugal`], [`mob_arugal_voidwalker`].

use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, GossipRowId,
    MapEffect, MapScript, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{RangeModeType, ScriptCtx, TEMPFACTION_NONE};

use crate::dialogue::{DialogueHelper, DialogueStep};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`.
fn urand(lo: u32, hi: u32) -> u32 {
    use rand::Rng;
    rand::rng().random_range(lo..=hi)
}

const YELL_ARUGAL_AGGRO: i32 = -1_033_017;
const YELL_ARUGAL_KILL: i32 = -1_033_018;
const YELL_ARUGAL_CURSE: i32 = -1_033_019;

const SPELL_VOID_BOLT: u32 = 7_588;
const SPELL_THUNDERSHOCK: u32 = 7_803;
const SPELL_ARUGALS_CURSE: u32 = 7_621;
/// His three shadow-port destinations. upstream: `SPELL_SHADOW_PORT_SPAWN_LEDGE` / `_UPPER_LEDGE` /
/// `_STAIRS` (each carries a `spell_target_position`).
const SPELL_SHADOW_PORTS: [u32; 3] = [7_586, 7_587, 7_136];
/// The upper-ledge perch — he leaves it quickly so the tank cannot break aggro. upstream:
/// `POSITION_UPPER_LEDGE`.
const ARUGAL_POSITION_UPPER: usize = 1;
/// How far he holds from his victim while casting from the spawn ledge or the stairs, and from the
/// upper ledge. upstream: the `SetRangedMode` calls' 50 / 100 yard arguments.
const ARUGAL_HOLD_YARDS: f32 = 50.0;
const ARUGAL_LEDGE_HOLD_YARDS: f32 = 100.0;

/// upstream: `boss_arugalAI`.
pub struct ArugalAi {
    void_bolt_ms: u32,
    thundershock_ms: u32,
    curse_ms: u32,
    teleport_ms: u32,
    /// Which ledge he stands on (0 spawn / 1 upper / 2 stairs). upstream: `m_position`.
    position: usize,
}

impl Default for ArugalAi {
    fn default() -> Self {
        ArugalAi {
            void_bolt_ms: 1_000,
            thundershock_ms: 1_000,
            curse_ms: urand(20_000, 30_000),
            teleport_ms: urand(22_000, 26_000),
            position: 0,
        }
    }
}

impl CreatureScript for ArugalAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // He fights from range and never closes: a full caster holds his casting distance and only
        // steps into melee when a main spell is interrupted or goes on cooldown.
        ctx.set_ranged_mode(true, ARUGAL_HOLD_YARDS, RangeModeType::FullCaster);
        // DEAD IN 1.12 DATA, ported for the shape: Arugal (4275) carries no spell list, and the
        // engine's spell-list harvest runs right after this constructor and CLEARS the main-spell
        // set — so these two never survive, and nothing ever pulls him out of ranged mode again.
        // upstream has the identical dead pair. upstream: `boss_arugalAI`'s ctor `AddMainSpell`s.
        ctx.add_main_spell(SPELL_VOID_BOLT);
        ctx.add_main_spell(SPELL_THUNDERSHOCK);
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = ArugalAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        ctx.script_text(YELL_ARUGAL_AGGRO, None);
        ctx.cast(who, SPELL_VOID_BOLT);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, victim: ObjectGuid) {
        if victim.is_player() {
            ctx.script_text(YELL_ARUGAL_KILL, None);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Void Bolt — his ranged filler on the tank.
        if self.void_bolt_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_VOID_BOLT)
            {
                self.void_bolt_ms = urand(2_900, 4_800);
            }
        } else {
            self.void_bolt_ms -= diff;
        }
        // Thundershock — an AoE, only once someone on his threat list stands in melee; until then
        // it waits ready. upstream: `ARUGAL_THUNDERSHOCK` — `if (SelectAttackingTarget(
        // ATTACKING_TARGET_TOPAGGRO, 0, 0, SELECT_FLAG_IN_MELEE_RANGE)) if (DoCastSpellIfCan(
        // nullptr, SPELL_THUNDERSHOCK) == CAST_OK) ResetCombatAction(...)`.
        if self.thundershock_ms <= diff {
            let foe_in_melee = ctx
                .threat_list_ordered()
                .into_iter()
                .any(|foe| ctx.can_reach_melee(foe));
            if foe_in_melee && ctx.cast(me, SPELL_THUNDERSHOCK) {
                self.thundershock_ms = urand(30_000, 38_000);
            }
        } else {
            self.thundershock_ms -= diff;
        }
        // Arugal's Curse on a random raider.
        if self.curse_ms <= diff {
            if let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_ARUGALS_CURSE)
            {
                ctx.script_text(YELL_ARUGAL_CURSE, None);
                self.curse_ms = urand(20_000, 35_000);
            }
        } else {
            self.curse_ms -= diff;
        }
        // Shadow-port between the three ledges (re-rolling if it would stay put, unless on the upper
        // ledge — he never lingers there). upstream: the ARUGAL_TELEPORT action.
        if self.teleport_ms <= diff {
            let next = urand(0, 2) as usize;
            if next == self.position && self.position != ARUGAL_POSITION_UPPER {
                self.teleport_ms = urand(10_000, 15_000);
            } else if let Some(&spell) = SPELL_SHADOW_PORTS.get(next) {
                // He breaks off whatever he is casting and ports with an untriggered cast; one that
                // is refused leaves the action ready, so it is retried on the next tick. Upstream's
                // triggered retry for `CAST_FAIL_POWER` on the upper ledge cannot fire: the three
                // Shadow Ports (7136 / 7586 / 7587) cost no power. upstream: the ARUGAL_TELEPORT
                // action (`InterruptNonMeleeSpells(false)`, `DoCastSpellIfCan(m_creature,
                // teleportSpellId)`, the rest under `castResult == CAST_OK`).
                ctx.interrupt_non_melee_spells();
                let me = ctx.me();
                if !ctx.cast_with_flags(Some(me), spell, 0) {
                    return;
                }
                self.position = next;
                // Both of these are DEAD, and dead upstream in the same way: `SetRangedMode`
                // returns the instant the on/off state it is handed matches the one already in
                // force, and his constructor turned ranged mode ON. So neither the 100 yard
                // distance nor the upper ledge's melee refusal ever reaches the stance — he keeps
                // fighting at the 50 yards it set. Ported for the shape, so a fix upstream (a
                // `SetRangedMode(false, …)` first, or dropping the early return) carries straight
                // over. upstream: the ARUGAL_TELEPORT action's two `SetRangedMode` calls.
                self.teleport_ms = if next == ARUGAL_POSITION_UPPER {
                    ctx.set_ranged_mode(true, ARUGAL_LEDGE_HOLD_YARDS, RangeModeType::NoMeleeMode);
                    urand(2_000, 2_200)
                } else {
                    ctx.set_ranged_mode(true, ARUGAL_LEDGE_HOLD_YARDS, RangeModeType::FullCaster);
                    urand(48_000, 55_000)
                };
            }
        } else {
            self.teleport_ms -= diff;
        }
    }
}

// ── npc_shadowfang_prisoner (Sorcerer Ashcrombe + Deathstalker Adamant) ──────────────────────────
// upstream: shadowfang_keep.cpp npc_shadowfang_prisoner. The two trapped NPCs each offer a "free me"
// gossip while the courtyard door is still shut; choosing it sends the prisoner on his
// `script_waypoint` escort to the door, where he pauses, unlocks it (Ashcrombe casts Unlock; Adamant
// fumbles the lock by emote), and a short timed speech plays. The speech's first beat signals the
// instance (`TYPE_FREE_NPC` DONE → the courtyard door opens). Ashcrombe then teleports away and
// vanishes at the door; Adamant resumes his escort to the exit and despawns there.

/// Ashcrombe's free-me line, his open-door line at WP11, his post-door line, and his vanish emote.
/// upstream: `SAY_FREE_AS` / `SAY_OPEN_DOOR_AS` / `SAY_POST_DOOR_AS` / `EMOTE_VANISH_AS`.
const SAY_FREE_AS: i32 = -1_033_000;
const SAY_OPEN_DOOR_AS: i32 = -1_033_001;
const SAY_POST_DOOR_AS: i32 = -1_033_002;
const EMOTE_VANISH_AS: i32 = -1_033_014;
/// Adamant's free-me line, his two open-door lines, his post-door lines, and his lock-fumble emote.
/// upstream: `SAY_FREE_AD` / `SAY_OPEN_DOOR_AD` / `SAY_POST1_DOOR_AD` / `SAY_POST2_DOOR_AD` /
/// `EMOTE_UNLOCK_DOOR_AD`.
const SAY_FREE_AD: i32 = -1_033_003;
const SAY_OPEN_DOOR_AD: i32 = -1_033_004;
const SAY_POST1_DOOR_AD: i32 = -1_033_005;
const SAY_POST2_DOOR_AD: i32 = -1_033_006;
const EMOTE_UNLOCK_DOOR_AD: i32 = -1_033_015;
/// Ashcrombe's Unlock (on the door) and his Teleport (the vanish). upstream: `SPELL_UNLOCK` /
/// `SPELL_FIRE`.
const SPELL_UNLOCK: u32 = 6_421;
const SPELL_ASHCROMBE_TELEPORT: u32 = 6_422;
/// The prisoners' gossip greeting `npc_text` ids + the shared free-me option. upstream: `GOSSIP_ASH`
/// / `GOSSIP_ADA` + `GOSSIP_ITEM_DOOR` (-3033000).
const GOSSIP_ASH: u32 = 798;
const GOSSIP_ADA: u32 = 799;
/// The unlock-the-door option, as a `gossip_texts` id resolved per session locale.
const GOSSIP_OPTION_DOOR: i32 = -3_033_000;
/// The escort waypoints that matter: Ashcrombe's open-door line, the door itself (both pause here),
/// and Adamant's exit. upstream: the `WaypointReached` cases.
const WP_ASH_OPEN_DOOR: u32 = 11;
const WP_AT_DOOR: u32 = 12;
/// Ashcrombe waits 5s at the door before his speech, Adamant 6s; speech beats are 2s/2.5s apart.
/// upstream: the `ResetTimer(1, …)` arguments.
const PRISONER_UNLOCK_MS_AS: u32 = 5_000;
const PRISONER_UNLOCK_MS_AD: u32 = 6_000;
const PRISONER_SPEECH_STEP_MS: u32 = 2_000;
const PRISONER_VANISH_MS: u32 = 2_500;

/// `npc_shadowfang_prisoner` — one AI for both Sorcerer Ashcrombe (3850) and Deathstalker Adamant
/// (3849), told apart by entry. Gossip-started escort to the courtyard door, then a small timed
/// speech machine that unlocks the door (signalling the instance) and sees the prisoner off.
///
/// upstream: `npc_shadowfang_prisonerAI`.
#[derive(Default)]
pub struct SfkPrisonerAi {
    /// The speech beat after reaching the door (1-based; 0 = no speech running). upstream:
    /// `m_speechStep`.
    speech_step: u8,
    /// Milliseconds until the next speech beat (0 = inactive). upstream: the custom-action timer.
    speech_timer: u32,
}

impl SfkPrisonerAi {
    /// Advances the post-door speech: open the courtyard (beat 1, signalling the instance), then
    /// Ashcrombe teleports out and vanishes while Adamant resumes to the exit. upstream:
    /// `HandleSpeech`.
    fn handle_speech(&mut self, ctx: &mut ScriptCtx<'_>) {
        let is_adamant = ctx.entry() == NPC_ADA;
        let mut next = 0;
        match self.speech_step {
            1 => {
                ctx.script_text(
                    if is_adamant {
                        SAY_POST1_DOOR_AD
                    } else {
                        SAY_POST_DOOR_AS
                    },
                    None,
                );
                next = PRISONER_SPEECH_STEP_MS;
                // The courtyard door opens. upstream: SetData(TYPE_FREE_NPC, DONE).
                ctx.map_set_data(TYPE_FREE_NPC, ENCOUNTER_DONE);
            }
            2 if is_adamant => {
                // Adamant runs on to the exit; the escort's final waypoint despawns him.
                ctx.set_escort_run(true);
                ctx.set_escort_paused(false);
                ctx.script_text(SAY_POST2_DOOR_AD, None);
            }
            2 => {
                let me = ctx.me();
                ctx.cast(me, SPELL_ASHCROMBE_TELEPORT);
                next = PRISONER_VANISH_MS;
            }
            3 if !is_adamant => {
                ctx.script_text(EMOTE_VANISH_AS, None);
                ctx.despawn();
            }
            _ => {}
        }
        self.speech_step += 1;
        self.speech_timer = next;
    }
}

impl CreatureScript for SfkPrisonerAi {
    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // Offer the free-me option only while the door is still shut (also prevents re-freeing).
        // upstream: the `GetData(TYPE_FREE_NPC) != DONE` gate before `ADD_GOSSIP_ITEM_ID`.
        let items: &[GossipRowId] = if ctx.map_get_data(TYPE_FREE_NPC) == ENCOUNTER_DONE {
            &[]
        } else {
            &[GossipRowId::new(
                gossip_icon::CHAT,
                GOSSIP_OPTION_DOOR,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )]
        };
        let greeting = if ctx.entry() == NPC_ADA {
            GOSSIP_ADA
        } else {
            GOSSIP_ASH
        };
        ctx.send_gossip_menu_ids(player, greeting, items);
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // Choosing it frees the prisoner: he thanks the player and sets off down his escort path.
        // upstream: `GossipSelect_npc_shadowfang_prisoner`'s `SAY_FREE_*` + `escortAI->Start()`.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        ctx.script_text(
            if ctx.entry() == NPC_ADA {
                SAY_FREE_AD
            } else {
                SAY_FREE_AS
            },
            Some(player),
        );
        ctx.start_escort_path(Some(player), 0, 0);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        let is_ashcrombe = ctx.entry() == NPC_ASH;
        match point_id {
            WP_ASH_OPEN_DOOR if is_ashcrombe => ctx.script_text(SAY_OPEN_DOOR_AS, None),
            WP_AT_DOOR => {
                // Both pause at the door (Ashcrombe holds at his last waypoint). Facing the door is
                // a cosmetic turn we omit (no face-object verb). upstream: SetEscortPaused(true) +
                // SetFacingToObject.
                ctx.set_escort_paused(true);
                self.speech_step = 1;
                if is_ashcrombe {
                    let me = ctx.me();
                    ctx.cast(me, SPELL_UNLOCK);
                    self.speech_timer = PRISONER_UNLOCK_MS_AS;
                } else {
                    ctx.script_text(SAY_OPEN_DOOR_AD, None);
                    ctx.script_text(EMOTE_UNLOCK_DOOR_AD, None);
                    self.speech_timer = PRISONER_UNLOCK_MS_AD;
                }
            }
            // Adamant's final waypoint (31) despawns him via the escort engine; Ashcrombe is despawned
            // by his speech machine.
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.speech_timer == 0 {
            return;
        }
        if self.speech_timer <= diff {
            self.handle_speech(ctx);
        } else {
            self.speech_timer -= diff;
        }
    }
}

// ── npc_deathstalker_vincent ─────────────────────────────────────────────────────────────────────
// upstream: shadowfang_keep.cpp npc_deathstalker_vincent. The hostile Deathstalker Vincent the
// Arugal intro plays over. Players cannot kill him — the cinematic's dead pose is what fells him — so
// a near-fatal blow is denied (he holds at 1 HP), turns him friendly, and sends him evading with his
// dying words; a struck Vincent first rises from the cinematic's dead pose.

/// Vincent's dying words, and the friendly faction he assumes when spared. upstream: `SAY_VINCENT_DIE`
/// / `FACTION_FRIENDLY` (35).
const SAY_VINCENT_DIE: i32 = -1_033_016;
const FACTION_VINCENT_FRIENDLY: u32 = 35;
/// `UNIT_STAND_STATE_STAND`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;

/// `npc_deathstalker_vincent` (entry 4444). upstream: `npc_deathstalker_vincentAI`.
#[derive(Default)]
pub struct VincentAi {
    /// Whether he has risen from the cinematic's dead pose (so a struck Vincent stands only once,
    /// rather than re-broadcasting it on every hit). upstream: the `if (getStandState())` guard.
    risen: bool,
}

impl CreatureScript for VincentAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Lie dead once the intro has already played (relog), else stand for it. upstream: Reset.
        let posed = ctx.map_get_data(TYPE_INTRO) == ENCOUNTER_DONE;
        ctx.set_stand_state(if posed {
            STAND_STATE_DEAD
        } else {
            STAND_STATE_STAND
        });
        self.risen = !posed;
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, amount: &mut u32) {
        // A struck Vincent rises from the dead pose. upstream: the DamageTaken stand-up.
        if !self.risen {
            ctx.set_stand_state(STAND_STATE_STAND);
            self.risen = true;
        }
        // A would-be killing blow is denied outright: the hit is clamped to leave him on 1 HP, he
        // turns friendly and flees with his dying words — the cinematic's dead pose is what fells
        // him, not a player. The health read is the pre-hit pool, as upstream's is.
        // upstream: `damage = std::min(damage, m_creature->GetHealth() - 1);` +
        // `SetFactionTemporary(FACTION_FRIENDLY)` + `EnterEvadeMode()` + `SAY_VINCENT_DIE`.
        let health = ctx.health();
        if *amount >= health {
            *amount = (*amount).min(health.saturating_sub(1));
            ctx.set_faction_temporary(FACTION_VINCENT_FRIENDLY, TEMPFACTION_NONE);
            ctx.enter_evade();
            ctx.script_text(SAY_VINCENT_DIE, None);
        }
    }
}

// ── instance_shadowfang_keep (backbone) ──────────────────────────────────────────────────────────
// upstream: instance_shadowfang_keep.cpp. Ports the six encounter slots and the door surface: the
// courtyard door (freeing the trapped NPCs), Wolf Master Nandos's Arugal door, and the Sorcerer door
// that opens once four of Arugal's Void Walkers are slain. The Vincent/Arugal intro cinematic and the
// Fenrus appear-event are both ported (driven by one instance `DialogueHelper`), as are the freed
// prisoners' cheer when Rethilgore dies and Wolf Master Nandos charging in once his ledge guards are
// all slain — the full instance is ported.

/// SFK encounter slots (1-based; stored at index `type - 1`). upstream: `shadowfang_keep.h` `TYPE_*`.
const TYPE_FREE_NPC: u32 = 1;
/// Rethilgore's slot — his death cues the freed prisoners' cheer. upstream: `TYPE_RETHILGORE`.
const TYPE_RETHILGORE: u32 = 2;
const TYPE_NANDOS: u32 = 4;
/// The freed prisoners Ada and Ash, who cheer when Rethilgore falls. upstream: `NPC_ADA` / `NPC_ASH`.
const NPC_ADA: u32 = 3_849;
const NPC_ASH: u32 = 3_850;
/// Their cheers. upstream: `SAY_BOSS_DIE_AD` / `SAY_BOSS_DIE_AS`.
const SAY_BOSS_DIE_AD: i32 = -1_033_007;
const SAY_BOSS_DIE_AS: i32 = -1_033_008;
/// The Void Walker counter slot — four kills open the Sorcerer door. upstream: `TYPE_VOIDWALKER`.
const TYPE_VOIDWALKER: u32 = 6;
/// upstream: `MAX_ENCOUNTER` (slots 1..=6).
const SFK_MAX_ENCOUNTER: usize = 6;
/// Void Walkers that must die to open the Sorcerer door. upstream: the `m_auiEncounter[5] > 3` check.
const VOIDWALKERS_FOR_SORCERER_DOOR: u32 = 3;

/// The courtyard door (freed NPCs), Wolf Master Nandos's door, and the Sorcerer door. upstream:
/// `GO_COURTYARD_DOOR` / `GO_ARUGAL_DOOR` / `GO_SORCERER_DOOR`.
const GO_COURTYARD_DOOR: u32 = 18_895;
const GO_ARUGAL_DOOR: u32 = 18_971;
const GO_SORCERER_DOOR: u32 = 18_972;

// ── The Wolf Master Nandos pack event. ──
/// Wolf Master Nandos — roused once every one of his ledge guards is dead. upstream:
/// `NPC_MASTER_NANDOS`.
const NPC_MASTER_NANDOS: u32 = 3_927;
/// His four static guard entries (Lupine Horror, Wolfguard Worg, Bleak Worg, Slavering Worg) — when
/// all the copies on his ledge fall he charges down to engage. upstream: `NPC_LUPINE_HORROR` /
/// `NPC_WOLFGUARD_WORG` / `NPC_BLEAK_WORG` / `NPC_SLAVERING_WORG`.
const NANDOS_PACK: [u32; 4] = [3_863, 5_058, 3_861, 3_862];
/// His rallying yell once the pack is dead. upstream: `YELL_PACK_DEAD`.
const YELL_PACK_DEAD: i32 = -1_033_020;
/// The point he runs to so he joins the fight from a reachable spot — its `z` doubles as the ledge
/// threshold that tells his static guards apart from trash below. upstream: `nandosMovement`.
const NANDOS_MOVE: Position = Position {
    map: 33,
    zone: 0,
    x: -170.6,
    y: 2182.45,
    z: 151.91,
    orientation: 0.0,
};

// ── The Vincent/Arugal intro cinematic. ──
/// The intro-cinematic slot (played once, on first entry). upstream: `TYPE_INTRO`.
const TYPE_INTRO: u32 = 5;
/// The dying Vincent Godfrey + the intro Arugal (a cinematic-only copy, hidden until he appears).
/// upstream: `NPC_VINCENT` / `NPC_ARUGAL`.
const NPC_VINCENT: u32 = 4_444;
const NPC_ARUGAL: u32 = 10_000;
/// Arugal's spawn-in / teleport-out visuals. upstream: `SPELL_SPAWN` / `SPELL_ARUGAL_TELEPORT`.
const SPELL_ARUGAL_SPAWN: u32 = 7_741;
const SPELL_ARUGAL_TELEPORT: u32 = 7_136;
/// His four intro lines. upstream: `SAY_ARUGAL_INTRO_1..4`.
const SAY_ARUGAL_INTRO_1: i32 = -1_033_009;
const SAY_ARUGAL_INTRO_2: i32 = -1_033_010;
const SAY_ARUGAL_INTRO_3: i32 = -1_033_011;
const SAY_ARUGAL_INTRO_4: i32 = -1_033_012;
/// The intro chain's speakerless side-effect markers. upstream: `VINCENT_DEATH` … `ARUGAL_INTRO_DONE`.
const VINCENT_DEATH: i32 = 1;
const ARUGAL_VISIBLE: i32 = 2;
const ARUGAL_TELEPORT_IN: i32 = 3;
const ARUGAL_TURN_TO_VINCENT: i32 = 4;
const ARUGAL_EMOTE_POINT: i32 = 5;
const ARUGAL_EMOTE_EXCLAMATION: i32 = 6;
const ARUGAL_EMOTE_LAUGH: i32 = 7;
const ARUGAL_TELEPORT_OUT: i32 = 8;
const ARUGAL_INTRO_DONE: i32 = 9;
/// `EMOTE_ONESHOT_*` (point / exclamation / laugh). upstream: SharedDefines.h.
const EMOTE_ONESHOT_EXCLAMATION: u32 = 5;
const EMOTE_ONESHOT_LAUGH: u32 = 11;
const EMOTE_ONESHOT_POINT: u32 = 25;
/// `UNIT_STAND_STATE_DEAD` (Vincent lies dead through the intro). upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;

// ── The Fenrus appear-event (Archmage Arugal's shadow-fire cinematic). ──
/// Fenrus's encounter slot. upstream: `TYPE_FENRUS`.
const TYPE_FENRUS: u32 = 3;
/// Archmage Arugal — summoned over Fenrus's corpse for the shadow-fire cinematic, then despawns.
/// (Shares its entry with the boss Arugal, so the summoned copy is tracked by guid.) upstream:
/// `NPC_ARCHMAGE_ARUGAL`.
const NPC_ARCHMAGE_ARUGAL: u32 = 4_275;
/// The Void Walkers Arugal summons at the climax (they fight, and their deaths open the Sorcerer
/// door). upstream: `NPC_VOIDWALKER`.
const NPC_VOIDWALKER: u32 = 4_627;
/// The lightning-focus gameobject Arugal sets off mid-cinematic. upstream: `GO_ARUGAL_FOCUS`.
const GO_ARUGAL_FOCUS: u32 = 18_973;
/// Arugal's shadow flame + the Void Walkers' friendly heal. upstream: `SPELL_FIRE` /
/// `SPELL_DARK_OFFERING`.
const SPELL_FENRUS_FIRE: u32 = 6_422;
const SPELL_DARK_OFFERING: u32 = 7_154;
/// Arugal's yell as he claims Fenrus. upstream: `YELL_FENRUS`.
const YELL_FENRUS: i32 = -1_033_013;
/// The shadow-fire chain's speakerless side-effect markers. upstream: `ARCHMAGE_FIRE` /
/// `ARCHMAGE_LIGHTNING` / `ARCHMAGE_INVIS` / `ARCHMAGE_VOIDWALKERS`.
const ARCHMAGE_FIRE: i32 = 10;
const ARCHMAGE_LIGHTNING: i32 = 11;
const ARCHMAGE_INVIS: i32 = 12;
const ARCHMAGE_VOIDWALKERS: i32 = 13;
/// Where Fenrus's death summons the cinematic Arugal. upstream: the `SummonCreature` coordinates.
const ARUGAL_SUMMON_POS: Position = Position {
    map: 33,
    zone: 0,
    x: -136.89,
    y: 2169.17,
    z: 136.58,
    orientation: 2.794,
};
/// How close to [`ARUGAL_SUMMON_POS`] a fresh Archmage Arugal must be to be taken as the cinematic
/// summon (vs the static boss copy of the same entry).
const ARUGAL_SUMMON_RADIUS: f32 = 5.0;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER | UNIT_FLAG_IMMUNE_TO_NPC` — the cinematic Archmage cannot be
/// engaged (by the party that just killed Fenrus, nor by NPCs) for his 30 s scene. upstream: Unit.h
/// + `boss_arugalAI`'s below-`HEIGHT_FENRUS_ROOM` ctor arm (`SetImmuneToPlayer(true)` +
///   `SetImmuneToNPC(true)`).
const UNIT_FLAGS_CINEMATIC_IMMUNE: u32 = 0x0000_0100 | 0x0000_0200;
/// The four Void Walker spawn points around the altar. upstream: `VWSpawns`.
const VOIDWALKER_SPAWNS: [(f32, f32, f32, f32); 4] = [
    (-155.352, 2172.78, 128.448, 4.679),
    (-147.059, 2163.193, 128.696, 0.128),
    (-148.869, 2180.859, 128.448, 1.814),
    (-140.203, 2175.263, 128.448, 0.373),
];

/// The two Shadowfang cinematics, as one array the [`DialogueHelper`] jumps into by marker (mirroring
/// upstream's single `aArugalDialogue`): the **Vincent/Arugal intro** (start key [`NPC_VINCENT`]) and
/// the **Fenrus appear-event** (start key [`NPC_ARCHMAGE_ARUGAL`]). The speakerless `VINCENT_*`/
/// `ARUGAL_*`/`ARCHMAGE_*` steps are side-effect markers; the negative ids are spoken lines.
/// upstream: `aArugalDialogue`.
const SFK_DIALOGUE: [DialogueStep; 20] = [
    // ── Vincent/Arugal intro: Vincent dies, Arugal fades in, taunts, and teleports out. ──
    DialogueStep {
        text: NPC_VINCENT.cast_signed(),
        speaker: 0,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: VINCENT_DEATH,
        speaker: 0,
        timer_ms: 8_000,
    },
    DialogueStep {
        text: ARUGAL_VISIBLE,
        speaker: 0,
        timer_ms: 100,
    },
    DialogueStep {
        text: ARUGAL_TELEPORT_IN,
        speaker: 0,
        timer_ms: 3_200,
    },
    DialogueStep {
        text: ARUGAL_TURN_TO_VINCENT,
        speaker: 0,
        timer_ms: 100,
    },
    DialogueStep {
        text: SAY_ARUGAL_INTRO_1,
        speaker: NPC_ARUGAL,
        timer_ms: 3_500,
    },
    DialogueStep {
        text: ARUGAL_EMOTE_POINT,
        speaker: 0,
        timer_ms: 2_000,
    },
    DialogueStep {
        text: SAY_ARUGAL_INTRO_2,
        speaker: NPC_ARUGAL,
        timer_ms: 1_500,
    },
    DialogueStep {
        text: ARUGAL_EMOTE_EXCLAMATION,
        speaker: 0,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: SAY_ARUGAL_INTRO_3,
        speaker: NPC_ARUGAL,
        timer_ms: 3_000,
    },
    DialogueStep {
        text: ARUGAL_EMOTE_LAUGH,
        speaker: 0,
        timer_ms: 2_500,
    },
    DialogueStep {
        text: SAY_ARUGAL_INTRO_4,
        speaker: NPC_ARUGAL,
        timer_ms: 2_500,
    },
    DialogueStep {
        text: ARUGAL_TELEPORT_OUT,
        speaker: 0,
        timer_ms: 2_000,
    },
    DialogueStep {
        text: ARUGAL_INTRO_DONE,
        speaker: 0,
        timer_ms: 0,
    },
    // ── Fenrus appear-event: the Archmage claims Fenrus with shadow fire, then leaves Void Walkers. ──
    DialogueStep {
        text: NPC_ARCHMAGE_ARUGAL.cast_signed(),
        speaker: 0,
        timer_ms: 100,
    },
    DialogueStep {
        text: YELL_FENRUS,
        speaker: NPC_ARCHMAGE_ARUGAL,
        timer_ms: 2_000,
    },
    DialogueStep {
        text: ARCHMAGE_FIRE,
        speaker: 0,
        timer_ms: 5_000,
    },
    DialogueStep {
        text: ARCHMAGE_LIGHTNING,
        speaker: 0,
        timer_ms: 5_000,
    },
    DialogueStep {
        text: ARCHMAGE_INVIS,
        speaker: 0,
        timer_ms: 500,
    },
    DialogueStep {
        text: ARCHMAGE_VOIDWALKERS,
        speaker: 0,
        timer_ms: 0,
    },
];

/// upstream: `instance_shadowfang_keep` (`InstanceData` for map 33). A fresh-per-entry 5-man — no
/// state is persisted.
pub struct InstanceShadowfangKeep {
    /// Per-slot encounter state (index `type - 1`); slot 5 counts slain Void Walkers. upstream:
    /// `m_auiEncounter`.
    encounter: [u32; SFK_MAX_ENCOUNTER],
    /// The intro + Fenrus cinematics. upstream: the instance's `DialogueHelper`.
    dialogue: DialogueHelper,
    /// The intro-cinematic Arugal (NPC 10000, hidden until he fades in). upstream:
    /// `m_npcEntryGuidStore[NPC_ARUGAL]`.
    intro_arugal: Option<ObjectGuid>,
    /// Vincent Godfrey, who dies at the intro's open. upstream: `m_npcEntryGuidStore[NPC_VINCENT]`.
    vincent: Option<ObjectGuid>,
    /// The summoned cinematic Archmage Arugal (distinct from the boss copy). upstream: the
    /// Fenrus-event `SummonCreature` return.
    cinematic_arugal: Option<ObjectGuid>,
    /// Wolf Master Nandos, roused once his pack is dead. upstream:
    /// `GetSingleCreatureFromStorage(NPC_MASTER_NANDOS)`.
    nandos: Option<ObjectGuid>,
    /// His still-living static guard wolves; when this empties he charges in. upstream:
    /// `m_lNandosWolvesGuids`.
    nandos_wolves: Vec<ObjectGuid>,
    /// Door effects queued for the map. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

impl Default for InstanceShadowfangKeep {
    fn default() -> Self {
        InstanceShadowfangKeep {
            encounter: [ENCOUNTER_NOT_STARTED; SFK_MAX_ENCOUNTER],
            dialogue: DialogueHelper::new(&SFK_DIALOGUE),
            intro_arugal: None,
            vincent: None,
            cinematic_arugal: None,
            nandos: None,
            nandos_wolves: Vec::new(),
            pending: Vec::new(),
        }
    }
}

impl InstanceShadowfangKeep {
    fn slot(&self, kind: u32) -> u32 {
        kind.checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.encounter.get(i).copied())
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn store_slot(&mut self, kind: u32, value: u32) {
        if let Some(slot) = kind
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.encounter.get_mut(i))
        {
            *slot = value;
        }
    }

    /// Plays out a fired cinematic step for either chain: the speaker's line (via the stored guid,
    /// since both Arugals share/collide with their template entry) then the side-effect keyed on the
    /// step's marker. upstream: `DoNextDialogueStep` + `JustDidDialogueStep`.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per cinematic marker, mirroring upstream"
    )]
    fn handle_dialogue_step(&mut self, step: DialogueStep) {
        // The spoken lines: the intro Arugal and the Fenrus Archmage each speak via their stored guid.
        if step.speaker == NPC_ARUGAL
            && let Some(arugal) = self.intro_arugal
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: arugal,
                text_id: step.text,
            });
        } else if step.speaker == NPC_ARCHMAGE_ARUGAL
            && let Some(arugal) = self.cinematic_arugal
        {
            // The Archmage's yell also reveals him. upstream: YELL_FENRUS → SetVisibility(ON).
            self.pending.push(MapEffect::SetCreatureVisible {
                guid: arugal,
                visible: true,
            });
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: arugal,
                text_id: step.text,
            });
        }
        // Intro-chain side-effects (target the intro Arugal / Vincent).
        if let Some(arugal) = self.intro_arugal {
            match step.text {
                VINCENT_DEATH => {
                    if let Some(vincent) = self.vincent {
                        self.pending.push(MapEffect::SetCreatureStandState {
                            guid: vincent,
                            state: STAND_STATE_DEAD,
                        });
                    }
                }
                ARUGAL_VISIBLE => self.pending.push(MapEffect::SetCreatureVisible {
                    guid: arugal,
                    visible: true,
                }),
                ARUGAL_TELEPORT_IN => self.pending.push(MapEffect::CreatureCastSpell {
                    caster: arugal,
                    target: arugal,
                    spell: SPELL_ARUGAL_SPAWN,
                }),
                ARUGAL_TURN_TO_VINCENT => {
                    if let Some(vincent) = self.vincent {
                        self.pending.push(MapEffect::SetCreatureFacingTo {
                            guid: arugal,
                            target: vincent,
                        });
                    }
                }
                ARUGAL_EMOTE_POINT => self.pending.push(MapEffect::CreatureEmoteGuid {
                    guid: arugal,
                    emote: EMOTE_ONESHOT_POINT,
                }),
                ARUGAL_EMOTE_EXCLAMATION => self.pending.push(MapEffect::CreatureEmoteGuid {
                    guid: arugal,
                    emote: EMOTE_ONESHOT_EXCLAMATION,
                }),
                ARUGAL_EMOTE_LAUGH => self.pending.push(MapEffect::CreatureEmoteGuid {
                    guid: arugal,
                    emote: EMOTE_ONESHOT_LAUGH,
                }),
                ARUGAL_TELEPORT_OUT => self.pending.push(MapEffect::CreatureCastSpell {
                    caster: arugal,
                    target: arugal,
                    spell: SPELL_ARUGAL_TELEPORT,
                }),
                ARUGAL_INTRO_DONE => {
                    self.store_slot(TYPE_INTRO, ENCOUNTER_DONE);
                    self.pending.push(MapEffect::SetCreatureVisible {
                        guid: arugal,
                        visible: false,
                    });
                    self.pending.push(MapEffect::ForcedDespawnCreature(arugal));
                }
                _ => {}
            }
        }
        // Fenrus-chain side-effects (target the summoned cinematic Archmage).
        if let Some(arugal) = self.cinematic_arugal {
            match step.text {
                ARCHMAGE_FIRE => self.pending.push(MapEffect::CreatureCastSpell {
                    caster: arugal,
                    target: arugal,
                    spell: SPELL_FENRUS_FIRE,
                }),
                ARCHMAGE_LIGHTNING => self
                    .pending
                    .push(MapEffect::UseDoorOrButton(GO_ARUGAL_FOCUS)),
                ARCHMAGE_INVIS => self.pending.push(MapEffect::SetCreatureVisible {
                    guid: arugal,
                    visible: false,
                }),
                ARCHMAGE_VOIDWALKERS => {
                    for &(x, y, z, orientation) in &VOIDWALKER_SPAWNS {
                        self.pending.push(MapEffect::SummonCreatureAt {
                            entry: NPC_VOIDWALKER,
                            position: Position {
                                map: 33,
                                zone: 0,
                                x,
                                y,
                                z,
                                orientation,
                            },
                            despawn_ms: 0,
                        });
                    }
                }
                _ => {}
            }
        }
    }
}

impl MapScript for InstanceShadowfangKeep {
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            // Freeing the trapped NPCs opens the courtyard. upstream: TYPE_FREE_NPC DONE.
            TYPE_FREE_NPC => {
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_COURTYARD_DOOR));
                }
                self.store_slot(kind, value);
            }
            // Rethilgore's death cues the freed prisoners' cheer. upstream: TYPE_RETHILGORE DONE →
            // DoSpeech (Ada + Ash each speak; each `MonsterScriptText` resolves only a live prisoner,
            // so a slain one is silent — upstream gates the pair on both being alive).
            TYPE_RETHILGORE => {
                if value == ENCOUNTER_DONE {
                    self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_ADA,
                        text_id: SAY_BOSS_DIE_AD,
                    });
                    self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_ASH,
                        text_id: SAY_BOSS_DIE_AS,
                    });
                }
                self.store_slot(kind, value);
            }
            // Wolf Master Nandos's death opens the door to Arugal. upstream: TYPE_NANDOS DONE.
            TYPE_NANDOS => {
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_ARUGAL_DOOR));
                }
                self.store_slot(kind, value);
            }
            // Each Void Walker death is counted; the fourth opens the Sorcerer door. upstream: the
            // `m_auiEncounter[5]++ ; if (> 3) DoUseDoorOrButton(GO_SORCERER_DOOR)` counter.
            TYPE_VOIDWALKER => {
                if value == ENCOUNTER_DONE {
                    let count = self.slot(TYPE_VOIDWALKER) + 1;
                    self.store_slot(TYPE_VOIDWALKER, count);
                    if count > VOIDWALKERS_FOR_SORCERER_DOOR {
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_SORCERER_DOOR));
                    }
                }
            }
            // Fenrus's death summons the cinematic Archmage Arugal over his altar; the shadow-fire
            // dialogue starts once that summon arrives (in `on_creature_create`). upstream: the
            // `TYPE_FENRUS` DONE case → `SummonCreature(NPC_ARCHMAGE_ARUGAL) + StartNextDialogueText`.
            TYPE_FENRUS => {
                if value == ENCOUNTER_DONE && self.slot(TYPE_FENRUS) != ENCOUNTER_DONE {
                    self.pending.push(MapEffect::SummonCreatureAt {
                        entry: NPC_ARCHMAGE_ARUGAL,
                        position: ARUGAL_SUMMON_POS,
                        despawn_ms: 30_000,
                    });
                }
                self.store_slot(kind, value);
            }
            // TYPE_INTRO and any other slot just record their state; the intro cinematic itself is
            // driven from `on_creature_create` (Vincent's arrival), not a `set_data` transition.
            _ => self.store_slot(kind, value),
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // The intro Arugal stands hidden until he fades in. upstream: OnCreatureCreate(NPC_ARUGAL) →
        // `SetVisibility(VISIBILITY_OFF)` + store.
        if entry == NPC_ARUGAL {
            self.intro_arugal = Some(guid);
            self.pending.push(MapEffect::SetCreatureVisible {
                guid,
                visible: false,
            });
        }
        // Vincent: if the intro already played (relog), he is already dead; otherwise his arrival
        // opens the intro. upstream: OnCreatureCreate(NPC_VINCENT) → dead-pose or StartNextDialogueText.
        if entry == NPC_VINCENT {
            self.vincent = Some(guid);
            if self.slot(TYPE_INTRO) == ENCOUNTER_DONE {
                self.pending.push(MapEffect::SetCreatureStandState {
                    guid,
                    state: STAND_STATE_DEAD,
                });
            } else if let Some(step) = self.dialogue.start(NPC_VINCENT.cast_signed()) {
                self.handle_dialogue_step(step);
            }
        }
        // Catch the cinematic Archmage as it materialises over Fenrus's altar (distinguished from the
        // boss copy of the same entry by the live event + its summon point) and open his dialogue.
        // He plays the scene hidden until his yell reveals him, and immune to players and NPCs
        // throughout (the party that just killed Fenrus cannot engage the apparition). upstream: the
        // Fenrus-event summon + `StartNextDialogueText(NPC_ARCHMAGE_ARUGAL)`; the immunity/visibility
        // ride `boss_arugalAI`'s below-`HEIGHT_FENRUS_ROOM` ctor arm (`SetImmuneToPlayer(true)` +
        // `SetImmuneToNPC(true)` + `SetVisibility(VISIBILITY_OFF)`).
        if entry == NPC_ARCHMAGE_ARUGAL && self.slot(TYPE_FENRUS) == ENCOUNTER_DONE {
            let dx = position.x - ARUGAL_SUMMON_POS.x;
            let dy = position.y - ARUGAL_SUMMON_POS.y;
            if dx * dx + dy * dy <= ARUGAL_SUMMON_RADIUS.powi(2) {
                self.cinematic_arugal = Some(guid);
                self.pending.push(MapEffect::SetCreatureVisible {
                    guid,
                    visible: false,
                });
                self.pending.push(MapEffect::SetCreatureUnitFlag {
                    guid,
                    flag: UNIT_FLAGS_CINEMATIC_IMMUNE,
                    on: true,
                });
                if let Some(step) = self.dialogue.start(NPC_ARCHMAGE_ARUGAL.cast_signed()) {
                    self.handle_dialogue_step(step);
                }
            }
        }
        // Wolf Master Nandos and his ledge guards: store Nandos, and track the static wolves above
        // his charge point so their wipe can rouse him. upstream: OnCreatureCreate(NPC_MASTER_NANDOS)
        // store + the wolf/worg `GetPositionZ() > nandosMovement.fZ && !IsTemporarySummon()` filter
        // (the `z` gate alone suffices here — SFK summons no wolves of these entries on this ledge).
        if entry == NPC_MASTER_NANDOS {
            self.nandos = Some(guid);
        } else if NANDOS_PACK.contains(&entry) && position.z > NANDOS_MOVE.z {
            self.nandos_wolves.push(guid);
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // Wolf Master Nandos's pack: once every static guard above his ledge is dead he yells and
        // charges down to engage from a reachable spot — unless he is already fighting. His combat
        // state is his slot: his EventAI raises `TYPE_NANDOS` to IN_PROGRESS on aggro and drops it
        // to FAIL on evade (DONE on death). upstream: OnCreatureDeath → empty
        // `m_lNandosWolvesGuids` → `if (nandos->IsInCombat()) return;` → `DoScriptText(
        // YELL_PACK_DEAD)` + `SetWalk(false)` + `MovePoint(0, nandosMovement)`.
        if !NANDOS_PACK.contains(&entry) || self.nandos_wolves.is_empty() {
            return;
        }
        self.nandos_wolves.retain(|tracked| *tracked != guid);
        if self.nandos_wolves.is_empty()
            && self.slot(TYPE_NANDOS) != ENCOUNTER_IN_PROGRESS
            && let Some(nandos) = self.nandos
        {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: nandos,
                text_id: YELL_PACK_DEAD,
            });
            self.pending.push(MapEffect::SetCreatureWalk {
                guid: nandos,
                walk: false,
            });
            self.pending.push(MapEffect::CreatureMoveToPoint {
                guid: nandos,
                x: NANDOS_MOVE.x,
                y: NANDOS_MOVE.y,
                z: NANDOS_MOVE.z,
                point_id: 0,
            });
        }
    }

    fn update(&mut self, diff: u32) {
        // Advance the Fenrus shadow-fire cinematic. upstream: `DialogueUpdate`.
        if let Some(step) = self.dialogue.update(diff) {
            self.handle_dialogue_step(step);
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

// ── mob_arugal_voidwalker (the Void Walkers Arugal leaves behind) ─────────────────────────────────
// upstream: shadowfang_keep.cpp `mob_arugal_voidwalkerAI`. The four shades Arugal summons at the
// Fenrus climax: each heals its most-wounded nearby ally with Dark Offering, falls into a pack
// formation behind a leader while out of combat, and counts toward opening the Sorcerer door on death
// (`TYPE_VOIDWALKER`).

/// How close a Void Walker looks for the ally to heal. upstream: `DoSelectLowestHpFriendly(10.0f, …)`.
const DARK_OFFERING_RANGE: f32 = 10.0;
/// How far a Void Walker scans for pack-mates when (re)forming the leader/follower group. upstream:
/// `GetCreatureListWithEntryInGrid(50.0f)`.
const VOIDWALKER_GROUP_RANGE: f32 = 50.0;
/// The heel distance a follower holds behind the leader. upstream: `MoveFollow(leader, 1.0f, …)`.
const VOIDWALKER_FOLLOW_DIST: f32 = 1.0;
/// How often a Void Walker re-checks its formation while out of combat. upstream:
/// `AddCustomAction(VOIDWALKER_CHECK_GROUP, 1000)`.
const VOIDWALKER_GROUP_CHECK_MS: u32 = 1_000;
/// The quarter-turn follow slots behind the leader, indexed by a follower's rank in the sorted pack
/// (slot 0 is the leader's own and unused by followers). upstream: `MoveFollow(…, M_PI / 2 * position)`
/// for `position` 1..=3.
const VOIDWALKER_FOLLOW_ANGLES: [f32; 4] = [
    0.0,
    std::f32::consts::FRAC_PI_2,
    std::f32::consts::PI,
    std::f32::consts::FRAC_PI_2 * 3.0,
];

/// A Void Walker's place in its pack formation. upstream: the `m_leaderGuid` / `m_position` pair —
/// re-derived here per-creature by a stable lowest-guid election rather than pushed leader→follower,
/// since each AI owns only its own state (no AI reaches into another's). Stored so the follow order
/// is issued only when a walker's place changes, not every check tick.
#[derive(Default, PartialEq)]
enum VoidwalkerFormation {
    /// Not yet placed — the initial state, and what a walker drops to while fighting so the pack
    /// rebuilds cleanly once the fight ends.
    #[default]
    Unset,
    /// This walker leads the pack, walking its own path. upstream: `m_position == 0` (`SetLeader`).
    Leader,
    /// This walker trails `leader` at its fixed slot. upstream: `m_position > 0` following
    /// `m_leaderGuid` (`SetFollower`).
    Following(ObjectGuid),
}

/// upstream: `mob_arugal_voidwalkerAI` (Dark Offering + the leader/follower pack formation + the
/// Sorcerer-door death counter).
pub struct VoidwalkerAi {
    dark_offering_ms: u32,
    /// Countdown to the next out-of-combat formation re-check. upstream: the `VOIDWALKER_CHECK_GROUP`
    /// custom action.
    group_check_ms: u32,
    /// This walker's current place in the pack. upstream: `m_position` / `m_leaderGuid`.
    formation: VoidwalkerFormation,
}

impl Default for VoidwalkerAi {
    fn default() -> Self {
        VoidwalkerAi {
            dark_offering_ms: urand(4_400, 12_500),
            group_check_ms: VOIDWALKER_GROUP_CHECK_MS,
            formation: VoidwalkerFormation::Unset,
        }
    }
}

impl VoidwalkerAi {
    /// (Re)forms the pack: while out of combat the walkers elect the lowest-guid live pack-mate as
    /// leader and the rest fall in behind it at fixed quarter-turn slots, re-issuing the follow order
    /// only when their place changes. Combat dissolves the formation (each shade fights on its own)
    /// and it reforms once the fight ends. upstream: `CheckGroupStatus` + `InitVoidWalkersGroup` +
    /// `SetLeader` / `SetFollower`.
    fn check_group(&mut self, ctx: &mut ScriptCtx<'_>) {
        // No formation upkeep while fighting; drop it so it rebuilds afterwards (combat itself breaks
        // the follow movement). upstream: `if (m_creature->IsInCombat()) return;`.
        if ctx.victim().is_some() {
            self.formation = VoidwalkerFormation::Unset;
            return;
        }
        let me = ctx.me();
        let mut pack = ctx.creatures_near(NPC_VOIDWALKER, VOIDWALKER_GROUP_RANGE);
        pack.push(me);
        pack.sort_unstable();
        // The lowest guid leads; every walker derives the same order, so the slots stay consistent.
        let Some(&leader) = pack.first() else {
            return;
        };
        if leader == me {
            if self.formation != VoidwalkerFormation::Leader {
                self.formation = VoidwalkerFormation::Leader;
                // Walk the leader's default path: its own `creature_movement`, or — for the summoned
                // pack, which has none — its entry's `creature_movement_template` path 0.
                // upstream: `SetLeader` → `MoveWaypoint(0)`.
                ctx.creature_move_waypoint(me, 0);
            }
        } else if self.formation != VoidwalkerFormation::Following(leader) {
            // My slot is my rank in the sorted pack (1..=3 behind the leader at 0). upstream:
            // `SetFollower(leaderGuid, ++position)` → `MoveFollow(leader, 1.0f, M_PI / 2 * position)`.
            let slot = pack.iter().position(|guid| *guid == me).unwrap_or(0);
            let angle = VOIDWALKER_FOLLOW_ANGLES.get(slot).copied().unwrap_or(0.0);
            self.formation = VoidwalkerFormation::Following(leader);
            ctx.follow_at(leader, VOIDWALKER_FOLLOW_DIST, angle);
        }
    }
}

impl CreatureScript for VoidwalkerAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = VoidwalkerAi::default();
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // Each Void Walker's death counts toward the Sorcerer door. upstream: `JustDied` →
        // `SetData(TYPE_VOIDWALKER, DONE)`.
        ctx.map_set_data(TYPE_VOIDWALKER, ENCOUNTER_DONE);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Formation upkeep runs out of combat too, so check it before the in-combat guard below.
        // upstream: the always-on `VOIDWALKER_CHECK_GROUP` custom action (1 s cadence).
        if self.group_check_ms <= diff {
            self.check_group(ctx);
            self.group_check_ms = VOIDWALKER_GROUP_CHECK_MS;
        } else {
            self.group_check_ms -= diff;
        }

        if ctx.victim().is_none() {
            return;
        }
        // Dark Offering heals the most-wounded nearby ally. upstream: the `VOIDWALKER_DARKOFFERING`
        // action selecting the lowest-health friendly.
        if self.dark_offering_ms <= diff {
            if let Some(friend) = ctx.lowest_hp_friendly(DARK_OFFERING_RANGE)
                && ctx.cast(friend, SPELL_DARK_OFFERING)
            {
                self.dark_offering_ms = urand(4_000, 12_000);
            }
        } else {
            self.dark_offering_ms -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, MapEffect, MapScript};

    use shared::ObjectGuid;
    use world_core::entities::Position;

    use super::{
        ARUGAL_SUMMON_POS, GO_ARUGAL_DOOR, GO_ARUGAL_FOCUS, GO_COURTYARD_DOOR, GO_SORCERER_DOOR,
        InstanceShadowfangKeep, NANDOS_MOVE, NANDOS_PACK, NPC_ADA, NPC_ARCHMAGE_ARUGAL, NPC_ARUGAL,
        NPC_ASH, NPC_MASTER_NANDOS, NPC_VINCENT, NPC_VOIDWALKER, SAY_BOSS_DIE_AD, SAY_BOSS_DIE_AS,
        STAND_STATE_DEAD, TYPE_FENRUS, TYPE_FREE_NPC, TYPE_INTRO, TYPE_NANDOS, TYPE_RETHILGORE,
        TYPE_VOIDWALKER, UNIT_FLAGS_CINEMATIC_IMMUNE, YELL_PACK_DEAD,
    };

    fn origin() -> Position {
        Position {
            map: 33,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    #[test]
    fn vincents_arrival_runs_the_arugal_intro_and_kills_him() {
        // Arrange — the intro Arugal (hidden) and Vincent spawn at instance load.
        let mut sfk = InstanceShadowfangKeep::default();
        let arugal = ObjectGuid::from_raw(800);
        let vincent = ObjectGuid::from_raw(801);
        sfk.on_creature_create(NPC_ARUGAL, arugal, origin());
        // Arugal is hidden on spawn.
        assert!(sfk.take_effects().contains(&MapEffect::SetCreatureVisible {
            guid: arugal,
            visible: false,
        }));

        // Vincent's arrival opens the intro (its 3 s lead-in marker is silent).
        sfk.on_creature_create(NPC_VINCENT, vincent, origin());
        assert!(sfk.take_effects().is_empty());

        // 3 s → Vincent dies; 8 s → Arugal reveals himself.
        sfk.update(3_000);
        assert!(
            sfk.take_effects()
                .contains(&MapEffect::SetCreatureStandState {
                    guid: vincent,
                    state: STAND_STATE_DEAD,
                })
        );
        sfk.update(8_000);
        assert!(sfk.take_effects().contains(&MapEffect::SetCreatureVisible {
            guid: arugal,
            visible: true,
        }));

        // On a fresh copy where the intro already ran, a re-spawned Vincent is posed dead at once.
        let mut later = InstanceShadowfangKeep::default();
        later.set_data(TYPE_INTRO, ENCOUNTER_DONE);
        let _ = later.take_effects();
        later.on_creature_create(NPC_VINCENT, vincent, origin());
        assert!(
            later
                .take_effects()
                .contains(&MapEffect::SetCreatureStandState {
                    guid: vincent,
                    state: STAND_STATE_DEAD,
                })
        );
    }

    #[test]
    fn fenrus_death_runs_arugals_shadow_fire_cinematic() {
        // Arrange / Act — Fenrus dies: the cinematic Archmage is summoned.
        let mut sfk = InstanceShadowfangKeep::default();
        sfk.set_data(TYPE_FENRUS, ENCOUNTER_DONE);
        assert!(sfk.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_ARCHMAGE_ARUGAL
        )));

        // The Archmage materialises over the altar (a silent 100 ms lead-in marker): hidden until
        // his yell, and immune to players/NPCs for the whole scene (upstream boss_arugalAI's
        // below-HEIGHT_FENRUS_ROOM ctor arm).
        let arugal = ObjectGuid::from_raw(900);
        sfk.on_creature_create(NPC_ARCHMAGE_ARUGAL, arugal, ARUGAL_SUMMON_POS);
        let materialise = sfk.take_effects();
        assert!(materialise.contains(&MapEffect::SetCreatureVisible {
            guid: arugal,
            visible: false,
        }));
        assert!(materialise.contains(&MapEffect::SetCreatureUnitFlag {
            guid: arugal,
            flag: UNIT_FLAGS_CINEMATIC_IMMUNE,
            on: true,
        }));

        // 100 ms → he becomes visible and yells.
        sfk.update(100);
        let appear = sfk.take_effects();
        assert!(appear.contains(&MapEffect::SetCreatureVisible {
            guid: arugal,
            visible: true,
        }));
        assert!(appear.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptTextGuid { guid, .. } if *guid == arugal
        )));

        // 2s → shadow flame; 5s → the lightning focus; 5s → he vanishes; 500ms → the Void Walkers.
        sfk.update(2_000);
        let _ = sfk.take_effects();
        sfk.update(5_000);
        assert!(
            sfk.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_ARUGAL_FOCUS))
        );
        sfk.update(5_000);
        assert!(sfk.take_effects().contains(&MapEffect::SetCreatureVisible {
            guid: arugal,
            visible: false,
        }));
        sfk.update(500);
        let summons = sfk.take_effects();
        assert_eq!(
            summons
                .iter()
                .filter(|e| matches!(
                    e,
                    MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_VOIDWALKER
                ))
                .count(),
            4
        );
    }

    #[test]
    fn a_static_arugal_far_from_the_altar_is_not_taken_as_the_cinematic() {
        // The boss copy of Arugal shares the entry; only one near the summon point counts.
        let mut sfk = InstanceShadowfangKeep::default();
        sfk.set_data(TYPE_FENRUS, ENCOUNTER_DONE);
        let _ = sfk.take_effects();
        let boss = ObjectGuid::from_raw(901);
        let far = Position {
            x: ARUGAL_SUMMON_POS.x + 50.0,
            ..ARUGAL_SUMMON_POS
        };
        sfk.on_creature_create(NPC_ARCHMAGE_ARUGAL, boss, far);
        assert!(sfk.take_effects().is_empty());
    }

    #[test]
    fn rethilgores_death_cues_the_freed_prisoners_cheer() {
        let mut sfk = InstanceShadowfangKeep::default();
        sfk.set_data(TYPE_RETHILGORE, ENCOUNTER_DONE);
        let cheer = sfk.take_effects();
        assert!(cheer.contains(&MapEffect::MonsterScriptText {
            entry: NPC_ADA,
            text_id: SAY_BOSS_DIE_AD,
        }));
        assert!(cheer.contains(&MapEffect::MonsterScriptText {
            entry: NPC_ASH,
            text_id: SAY_BOSS_DIE_AS,
        }));
    }

    #[test]
    fn freeing_the_npcs_opens_the_courtyard_and_nandos_opens_arugals_door() {
        let mut sfk = InstanceShadowfangKeep::default();
        sfk.set_data(TYPE_FREE_NPC, ENCOUNTER_DONE);
        assert!(
            sfk.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_COURTYARD_DOOR))
        );
        sfk.set_data(TYPE_NANDOS, ENCOUNTER_DONE);
        assert!(
            sfk.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_ARUGAL_DOOR))
        );
    }

    #[test]
    fn clearing_nandos_pack_rouses_him_to_charge_in() {
        // Arrange — Nandos and three guard wolves spawn on his ledge (above the charge point's z).
        let mut sfk = InstanceShadowfangKeep::default();
        let nandos = ObjectGuid::from_raw(1_000);
        sfk.on_creature_create(NPC_MASTER_NANDOS, nandos, origin());
        let ledge = Position {
            z: NANDOS_MOVE.z + 1.0,
            ..origin()
        };
        let wolves = [
            ObjectGuid::from_raw(1_001),
            ObjectGuid::from_raw(1_002),
            ObjectGuid::from_raw(1_003),
        ];
        sfk.on_creature_create(NANDOS_PACK[0], wolves[0], ledge);
        sfk.on_creature_create(NANDOS_PACK[1], wolves[1], ledge);
        sfk.on_creature_create(NANDOS_PACK[2], wolves[2], ledge);
        let _ = sfk.take_effects();

        // Act — killing the first two leaves him idle.
        sfk.on_creature_death(NANDOS_PACK[0], wolves[0]);
        sfk.on_creature_death(NANDOS_PACK[1], wolves[1]);
        assert!(sfk.take_effects().is_empty());

        // Assert — the last death rouses him: he yells and charges to his engage point.
        sfk.on_creature_death(NANDOS_PACK[2], wolves[2]);
        let rouse = sfk.take_effects();
        assert!(rouse.contains(&MapEffect::MonsterScriptTextGuid {
            guid: nandos,
            text_id: YELL_PACK_DEAD,
        }));
        assert!(rouse.iter().any(|effect| matches!(
            effect,
            MapEffect::CreatureMoveToPoint { guid, .. } if *guid == nandos
        )));
    }

    /// Nandos already fighting (his `EventAI` raised `TYPE_NANDOS` to `IN_PROGRESS` on aggro) is not
    /// sent walking off with the pack-dead yell when his last ledge worg dies mid-fight.
    /// upstream: `instance_shadowfang_keep.cpp` `OnCreatureDeath` — `if (nandos->IsInCombat())
    /// return;` before the yell and the `MovePoint`.
    #[test]
    fn an_engaged_nandos_is_not_sent_off_when_his_pack_dies() {
        // Arrange — Nandos and one ledge worg; the pull engages Nandos.
        let mut sfk = InstanceShadowfangKeep::default();
        let nandos = ObjectGuid::from_raw(1_000);
        sfk.on_creature_create(NPC_MASTER_NANDOS, nandos, origin());
        let ledge = Position {
            z: NANDOS_MOVE.z + 1.0,
            ..origin()
        };
        let worg = ObjectGuid::from_raw(1_001);
        sfk.on_creature_create(NANDOS_PACK[0], worg, ledge);
        sfk.set_data(TYPE_NANDOS, ENCOUNTER_IN_PROGRESS);
        let _ = sfk.take_effects();

        // Act — the party kills the worg first.
        sfk.on_creature_death(NANDOS_PACK[0], worg);

        // Assert
        assert!(sfk.take_effects().is_empty());
    }

    #[test]
    fn a_wolf_below_nandos_ledge_is_not_part_of_his_pack() {
        // Arrange — Nandos, and a same-entry wolf spawned below his ledge (ordinary trash).
        let mut sfk = InstanceShadowfangKeep::default();
        let nandos = ObjectGuid::from_raw(1_000);
        sfk.on_creature_create(NPC_MASTER_NANDOS, nandos, origin());
        let below = Position {
            z: NANDOS_MOVE.z - 5.0,
            ..origin()
        };
        let stray = ObjectGuid::from_raw(1_001);
        sfk.on_creature_create(NANDOS_PACK[0], stray, below);
        let _ = sfk.take_effects();

        // Act / Assert — its death does not rouse Nandos (it was never a tracked guard).
        sfk.on_creature_death(NANDOS_PACK[0], stray);
        assert!(sfk.take_effects().is_empty());
    }

    #[test]
    fn the_sorcerer_door_opens_only_on_the_fourth_void_walker() {
        let mut sfk = InstanceShadowfangKeep::default();
        // The first three kills leave the door shut.
        for _ in 0..3 {
            sfk.set_data(TYPE_VOIDWALKER, ENCOUNTER_DONE);
        }
        assert!(
            !sfk.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::UseDoorOrButton(GO_SORCERER_DOOR)))
        );
        // The fourth opens it.
        sfk.set_data(TYPE_VOIDWALKER, ENCOUNTER_DONE);
        assert!(
            sfk.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_SORCERER_DOOR))
        );
    }
}

#[cfg(test)]
mod ai_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{ArugalAi, NPC_VOIDWALKER, SPELL_THUNDERSHOCK, VoidwalkerAi};

    /// Arugal (the boss). upstream: `boss_arugal` script name on 4275.
    const NPC_ARUGAL_BOSS: u32 = 4_275;

    /// The summoned pack's leader walks its entry's template path: a summon has no per-guid
    /// `creature_movement`, and `MoveWaypoint(0)` falls back to `creature_movement_template`.
    /// upstream: `shadowfang_keep.cpp` `mob_arugal_voidwalkerAI::SetLeader` →
    /// `GetMotionMaster()->MoveWaypoint(0)`.
    #[tokio::test]
    async fn the_void_walker_leader_walks_its_template_path() {
        // Arrange — a lone walker, no per-guid path, a template path 0 for its entry.
        let mut map = ScriptHarness::new();
        map.add_movement_path(
            NPC_VOIDWALKER,
            0,
            &[
                (1, 10.0, 0.0, 0.0),
                (2, 20.0, 0.0, 0.0),
                (3, 20.0, 10.0, 0.0),
            ],
        );
        let walker = map.spawn_scripted(NPC_VOIDWALKER, Box::<VoidwalkerAi>::default(), |_| {});

        // Act — the first group check makes it the leader.
        map.update(walker, 1_000);

        // Assert
        assert_eq!(map.motion_kind(walker), Some(GeneratorKind::Waypoint));
    }

    fn arugal_with_foe_at(distance: f32) -> (ScriptHarness, shared::ObjectGuid) {
        let mut thundershock = SpellTemplate::test_zeroed();
        thundershock.id = SPELL_THUNDERSHOCK;
        thundershock.effect = [6, 0, 0];
        thundershock.implicit_target_a = [1, 0, 0];
        thundershock.apply_aura = [4, 0, 0];
        let mut map = ScriptHarness::new().with_spells([thundershock]);
        let player = map.spawn_player_at(distance, 0.0, 0.0);
        let arugal = map.spawn_scripted(NPC_ARUGAL_BOSS, Box::<ArugalAi>::default(), |c| {
            c.faction = 14;
        });
        map.engage(arugal, player);
        map.ctx(arugal).add_threat(player, 100.0);
        (map, arugal)
    }

    /// Thundershock waits for someone in melee: with the party at range he holds it.
    /// upstream: `boss_arugalAI` `ARUGAL_THUNDERSHOCK` —
    /// `SelectAttackingTarget(ATTACKING_TARGET_TOPAGGRO, 0, 0, SELECT_FLAG_IN_MELEE_RANGE)`.
    #[tokio::test]
    async fn arugal_holds_thundershock_with_nobody_in_melee() {
        // Arrange — his only foe stands 40 yd off.
        let (mut map, arugal) = arugal_with_foe_at(40.0);

        // Act
        map.update(arugal, 1_000);

        // Assert
        assert!(map.aura_casters(arugal, SPELL_THUNDERSHOCK).is_empty());
    }

    /// With someone at his feet he lets it go.
    #[tokio::test]
    async fn arugal_thundershocks_a_foe_in_melee() {
        // Arrange — his foe stands beside him.
        let (mut map, arugal) = arugal_with_foe_at(1.0);

        // Act
        map.update(arugal, 1_000);

        // Assert
        assert!(!map.aura_casters(arugal, SPELL_THUNDERSHOCK).is_empty());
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

    /// Arugal breaks off his cast and Shadow Ports with an untriggered cast; a port he cannot cast
    /// leaves him where he stands, retrying.
    /// upstream: `shadowfang_keep.cpp` `boss_arugalAI` `ARUGAL_TELEPORT` (`InterruptNonMeleeSpells(false)`
    /// + `DoCastSpellIfCan(m_creature, teleportSpellId)`, the move under `CAST_OK`)
    #[tokio::test]
    async fn arugal_shadow_ports_untriggered() {
        let mut map = ScriptHarness::new().with_spells(SPELL_SHADOW_PORTS.map(self_aura));
        let player = map.spawn_player();
        let arugal = map.spawn_creature(4_275, |creature| creature.faction = 14);
        map.engage(arugal, player);
        map.begin_casting(arugal, 1, player, 10_000);
        let _ = map.sent_opcodes(player);
        // From the upper ledge he always ports (he never lingers there).
        let mut ai = ArugalAi {
            teleport_ms: 0,
            position: ARUGAL_POSITION_UPPER,
            ..ArugalAi::default()
        };

        ai.update(&mut map.ctx(arugal), 1);

        assert_ne!(
            map.casting(arugal),
            Some(1),
            "the cast in flight was broken off"
        );
        assert!(announced(&mut map, player), "the port is announced");
        assert!(ai.teleport_ms > 0, "the next port is scheduled");
    }
}
