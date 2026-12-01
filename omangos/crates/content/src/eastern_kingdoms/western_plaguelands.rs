//! Western Plaguelands: the Scourge cauldrons (proximity boss summoners) and the great
//! Taelan Fordring death event — "Scarlet Subterfuge" (5862) into "In Dreams" (5944).
//!
//! Turning in Scarlet Subterfuge makes Taelan kneel as the duped Scarlet Cavaliers round on
//! him; he cuts them down and reveals himself. Accepting In Dreams escorts him out of
//! Hearthglen, where Grand Inquisitor Isillien ambushes and kills him — until his father
//! Tirion Fordring arrives, slays Isillien, and mourns over the body. Three interacting AIs:
//! Taelan drives the dialogue and choreography (the `aScarletDialogue` table flattened to one
//! ladder); Isillien and Tirion are his summons with their own combat kits, steered through
//! `notify`/`on_notify` cross-AI signals.
//!
//! Adaptations (cosmetic): Taelan's mount is not modelled (he still speaks the mount line);
//! the actors are posed in place rather than walked back to spawn on reset; and Taelan's
//! "death" is the faithful fake — a `DEAD` pose, never a real kill.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/western_plaguelands.cpp`
//! [`npc_the_scourge_cauldronAI`], [`npc_taelan_fordringAI`], [`npc_isillienAI`],
//! [`npc_tirion_fordringAI`], [`TaelanDeath`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, POINT_MOTION_TYPE, SpellScript};
use world_core::world::{EscortStart, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// `UNIT_STAND_STATE_*`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_KNEEL: u8 = 8;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: SharedDefines.h.
const NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// `UNIT_FLAG_UNINTERACTIBLE`. upstream: Unit.h.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;

// ───────────────────────────── npc_the_scourge_cauldron ─────────────────────────────

/// The boss summons despawn out of combat after 10 min. upstream: `600000`.
const CAULDRON_BOSS_DESPAWN_MS: u32 = 600_000;
/// The minimum respawn after a summon, so the cauldron doesn't double-summon. upstream: the
/// `SetRespawnDelay(600)` floor.
const CAULDRON_RESPAWN_S: u32 = 600;

/// upstream: `npc_the_scourge_cauldronAI` — one cauldron per blighted farm (areas 199–202).
/// When a player carrying that farm's "Cauldron" quest comes near, it boils over a Cauldron
/// Lord and burns out (a 10-min respawn). The area keys which lord and which quest pair.
#[derive(Default)]
pub struct ScourgeCauldronAi;

impl CreatureScript for ScourgeCauldronAi {
    /// upstream: `npc_the_scourge_cauldronAI::MoveInLineOfSight`, which never chains to the base.
    fn sees_for_itself(&self) -> bool {
        true
    }

    fn reacts_to_sight(&self) -> bool {
        true
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — (area → boss, quest A, quest B). A non-player `who`
        // simply fails both incomplete checks (quest status is NONE off a creature).
        let (boss, quest_a, quest_b) = match ctx.area() {
            199 => (11_075, 5216, 5229), // Felstone Field   → Cauldron Lord Bilemaw
            200 => (11_077, 5219, 5231), // Dalson's Tears   → Cauldron Lord Malvinious
            201 => (11_078, 5225, 5235), // Gahrron's Withering → Cauldron Lord Soulwrath
            202 => (11_076, 5222, 5233), // The Writhing Haunt → Cauldron Lord Razarch
            _ => return,
        };
        if ctx.quest_incomplete(who, quest_a) || ctx.quest_incomplete(who, quest_b) {
            // The lord rises where the cauldron stands (upstream's 0,0,0 = the summoner's spot).
            let (x, y, z, o) = ctx.position();
            ctx.summon_at(
                boss,
                (x, y, z, o),
                TempSpawn::timed_ooc_or_dead(CAULDRON_BOSS_DESPAWN_MS),
                None,
                None,
            );
            ctx.set_respawn_delay(CAULDRON_RESPAWN_S);
            ctx.despawn();
        }
    }
}

// ───────────────────────────── the Taelan death event ─────────────────────────────

/// upstream: the `NPC_*` ids (Taelan himself is the script's own creature, always `ctx.me()`).
const NPC_SCARLET_CAVALIER: u32 = 1836;
const NPC_ISILLIEN: u32 = 1840;
const NPC_TIRION_FORDRING: u32 = 12_126;
const NPC_CRIMSON_ELITE: u32 = 12_128;

/// upstream: `QUEST_ID_SCARLET_SUBTERFUGE` / `QUEST_ID_IN_DREAMS`.
const QUEST_SCARLET_SUBTERFUGE: u32 = 5862;
const QUEST_IN_DREAMS: u32 = 5944;

/// Taelan's escort faction once the event is live. upstream: `FACTION_ESCORT_N_FRIEND_PASSIVE`.
const FACTION_ESCORT_FRIEND_PASSIVE: u32 = 290;

/// upstream: the escort `SAY_*` / `EMOTE_*` `script_texts`.
const SAY_ESCORT_START: i32 = -1_001_078;
const SAY_EXIT_KEEP: i32 = -1_001_079;
const EMOTE_MOUNT: i32 = -1_001_080;
const SAY_REACH_TOWER: i32 = -1_001_081;
const SAY_SCARLET_COMPLETE_1: i32 = -1_001_076;
const SAY_SCARLET_COMPLETE_2: i32 = -1_001_077;
const SAY_ISILLIEN_1: i32 = -1_001_082;
const SAY_ISILLIEN_2: i32 = -1_001_083;
const SAY_ISILLIEN_3: i32 = -1_001_084;
const SAY_ISILLIEN_4: i32 = -1_001_085;
const SAY_ISILLIEN_5: i32 = -1_001_086;
const SAY_ISILLIEN_6: i32 = -1_001_087;
const EMOTE_ISILLIEN_ATTACK: i32 = -1_001_088;
const SAY_ISILLIEN_ATTACK: i32 = -1_001_089;
const SAY_KILL_TAELAN_1: i32 = -1_001_090;
const EMOTE_ISILLIEN_LAUGH: i32 = -1_001_091;
const SAY_KILL_TAELAN_2: i32 = -1_001_092;
const EMOTE_ATTACK_PLAYER: i32 = -1_001_093;
const SAY_TIRION_1: i32 = -1_001_094;
const SAY_TIRION_2: i32 = -1_001_095;
const SAY_TIRION_3: i32 = -1_001_096;
const SAY_TIRION_4: i32 = -1_001_097;
const SAY_TIRION_5: i32 = -1_001_098;
const SAY_EPILOG_1: i32 = -1_001_099;
const EMOTE_KNEEL: i32 = -1_001_100;
const SAY_EPILOG_2: i32 = -1_001_101;
const EMOTE_HOLD_TAELAN: i32 = -1_001_102;
const SAY_EPILOG_3: i32 = -1_001_103;
const SAY_EPILOG_4: i32 = -1_001_104;
const SAY_EPILOG_5: i32 = -1_001_105;
/// The four Cavalier yells as they round on Taelan. upstream: `aCavalierYells`.
const CAVALIER_YELLS: [i32; 4] = [-1_001_072, -1_001_073, -1_001_074, -1_001_075];

/// Taelan's paladin kit. upstream: the `SPELL_*` ids.
const SPELL_DEVOTION_AURA: u32 = 17_232;
const SPELL_CRUSADER_STRIKE: u32 = 14_518;
const SPELL_HOLY_STRIKE: u32 = 17_143;
const SPELL_HOLY_CLEAVE: u32 = 18_819;
const SPELL_HOLY_LIGHT: u32 = 15_493;
const SPELL_LAY_ON_HANDS: u32 = 17_233;
const SPELL_TAELAN_SUFFERING: u32 = 18_810;
/// Isillien's shadow-priest kit. upstream: the isillien `SPELL_*` ids.
const SPELL_DOMINATE_MIND: u32 = 14_515;
const SPELL_FLASH_HEAL: u32 = 10_917;
const SPELL_GREATER_HEAL: u32 = 10_965;
const SPELL_MANA_BURN: u32 = 15_800;
const SPELL_MIND_BLAST: u32 = 17_194;
const SPELL_MIND_FLAY: u32 = 17_165;
const SPELL_TAELAN_DEATH: u32 = 18_969;

/// Where Taelan summons Isillien, then Tirion; and the three Crimson Elite spawn spots.
/// upstream: the `SummonCreature` coordinates.
const ISILLIEN_SPAWN: (f32, f32, f32, f32) = (2693.12, -1943.04, 72.04, 2.11);
const TIRION_SPAWN: (f32, f32, f32, f32) = (2620.273, -1920.917, 74.25, 0.0);
const ELITE_SPAWNS: [(f32, f32, f32, f32); 3] = [
    (2711.32, -1882.67, 67.89, 3.2),
    (2710.93, -1878.9, 67.97, 3.2),
    (2710.53, -1875.28, 67.9, 3.2),
];

/// How close an actor stops when walking up to Taelan. upstream: `GetContactPoint`.
const CONTACT_GAP: f32 = 2.0;
/// The escort waypoints Taelan pauses at. upstream: `WaypointReached` cases 26/56.
const WP_EXIT_KEEP: u32 = 26;
const WP_REACH_TOWER: u32 = 56;
/// Tirion's self-move point ids reported back to Taelan. upstream: the `MovePoint(100/200)`.
const POINT_TIRION_TO_TAELAN: u32 = 100;
const POINT_TIRION_EPILOG: u32 = 200;

/// Cross-AI signals (the `SendAIEvent` codes). upstream: the `AI_EVENT_*` events.
const NOTIFY_START: u32 = 1;
const NOTIFY_KILL_TAELAN: u32 = 2;
const NOTIFY_SUMMON_TIRION: u32 = 3;
const NOTIFY_TIRION_ARRIVE: u32 = 4;
const NOTIFY_TIRION_EPILOG: u32 = 5;

/// A point `gap` yards out from `anchor` toward `mover` — the contact point an actor walks to
/// when closing on Taelan. upstream: `GetContactPoint`.
fn contact_point(
    anchor: (f32, f32, f32, f32),
    mover: (f32, f32, f32, f32),
    gap: f32,
) -> (f32, f32, f32) {
    let (dx, dy) = (mover.0 - anchor.0, mover.1 - anchor.1);
    let dist = dx.hypot(dy).max(0.001);
    (
        anchor.0 + dx / dist * gap,
        anchor.1 + dy / dist * gap,
        anchor.2,
    )
}

/// Who speaks a Masquerade line (resolved at play time). upstream: `GetSpeakerByEntry`.
#[derive(Clone, Copy)]
enum Speaker {
    Taelan,
    Isillien,
    Tirion,
}

/// The scripted side effect of a dialogue beat. upstream: the `JustDidDialogueStep` cases.
#[derive(Clone, Copy)]
enum Act {
    None,
    /// Taelan kneels; the duped Cavaliers round on him and yell. upstream: `NPC_SCARLET_CAVALIER`.
    TaelanKneelCavaliers,
    /// The Cavaliers close in. upstream: `QUEST_ID_SCARLET_SUBTERFUGE`.
    CavaliersApproach,
    /// Taelan stands and knocks them down. upstream: `SAY_SCARLET_COMPLETE_1`.
    TaelanStandSuffering,
    /// Taelan turns passive; the Cavaliers attack. upstream: `QUEST_ID_IN_DREAMS`.
    CavaliersAttack,
    /// Taelan offers In Dreams. upstream: `SAY_SCARLET_COMPLETE_2`.
    TaelanQuestgiver,
    /// Taelan mounts (cosmetic) and the escort resumes. upstream: `MODEL_TAELAN_MOUNT`.
    TaelanMountResume,
    /// Taelan faces the player and summons Isillien. upstream: `SAY_REACH_TOWER`.
    SummonIsillien,
    TaelanFaceIsillien,
    TaelanUnmount,
    /// The ambush opens — elites charge, Isillien and Taelan trade blows. upstream:
    /// `SPELL_CRUSADER_STRIKE`.
    StartTowerFight,
    /// Isillien strikes Taelan down. upstream: `SAY_KILL_TAELAN_1`.
    IsillienKillTaelan,
    /// Isillien turns on the players. upstream: `EMOTE_ATTACK_PLAYER`.
    IsillienAttackPlayer,
    /// Tirion rises and faces Isillien; the duel stops. upstream: `SAY_TIRION_1`.
    TirionStandFaceIsillien,
    /// Tirion and Isillien fight to the death. upstream: `SAY_TIRION_5`.
    TirionFightIsillien,
    TirionFaceIsillien,
    TirionFaceTaelan,
    TirionKneel,
    TirionStand,
    /// Reward In Dreams; Tirion and Taelan leave the field. upstream: `SAY_EPILOG_5`.
    EpilogReward,
}

/// One dialogue beat. `say` is auto-spoken; `act` runs the side effect; `delay` is the wait
/// to the next (0 = the ladder parks until an escort waypoint, combat end, or a cross-AI
/// signal resumes it). upstream: `DialogueEntry`.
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

/// The event, `aScarletDialogue` flattened to an indexed ladder. The `LADDER_*` resume points
/// are where the quest turn-in, the cavalier-fight end, the escort waypoints, the 50%-health
/// trigger, and the cross-AI signals jump in. upstream: `aScarletDialogue`.
const DIALOGUE: &[Beat] = &[
    // — Scarlet Subterfuge ending (resumes on the quest turn-in) —
    mark(Act::TaelanKneelCavaliers, 3000),
    mark(Act::CavaliersApproach, 7000),
    say(
        Speaker::Taelan,
        SAY_SCARLET_COMPLETE_1,
        Act::TaelanStandSuffering,
        2000,
    ),
    mark(Act::CavaliersAttack, 0),
    // — resumes when the cavalier fight ends —
    mark(Act::None, 3000), // LADDER_AFTER_SCARLET = 4
    say(
        Speaker::Taelan,
        SAY_SCARLET_COMPLETE_2,
        Act::TaelanQuestgiver,
        0,
    ),
    // — In Dreams escort (resumes at wp26) —
    say(Speaker::Taelan, SAY_EXIT_KEEP, Act::None, 6000), // LADDER_EXIT_KEEP = 6
    say(Speaker::Taelan, EMOTE_MOUNT, Act::None, 4000),
    mark(Act::TaelanMountResume, 0),
    // — resumes at wp56 —
    say(Speaker::Taelan, SAY_REACH_TOWER, Act::SummonIsillien, 2000), // LADDER_REACH_TOWER = 9
    say(Speaker::Isillien, SAY_ISILLIEN_1, Act::None, 5000),
    say(
        Speaker::Taelan,
        SAY_ISILLIEN_2,
        Act::TaelanFaceIsillien,
        4000,
    ),
    say(Speaker::Taelan, SAY_ISILLIEN_3, Act::TaelanUnmount, 10_000),
    say(Speaker::Isillien, SAY_ISILLIEN_4, Act::None, 7000),
    say(Speaker::Isillien, SAY_ISILLIEN_5, Act::None, 5000),
    say(Speaker::Isillien, SAY_ISILLIEN_6, Act::None, 6000),
    say(Speaker::Isillien, EMOTE_ISILLIEN_ATTACK, Act::None, 3000),
    say(Speaker::Isillien, SAY_ISILLIEN_ATTACK, Act::None, 3000),
    mark(Act::StartTowerFight, 0),
    // — resumes when Taelan drops below 50% —
    say(
        Speaker::Isillien,
        SAY_KILL_TAELAN_1,
        Act::IsillienKillTaelan,
        1000,
    ), // LADDER_KILL_TAELAN = 19
    say(Speaker::Isillien, EMOTE_ISILLIEN_LAUGH, Act::None, 4000),
    say(Speaker::Isillien, SAY_KILL_TAELAN_2, Act::None, 10_000),
    say(
        Speaker::Isillien,
        EMOTE_ATTACK_PLAYER,
        Act::IsillienAttackPlayer,
        0,
    ),
    // — resumes when Isillien calls Tirion (2 min, or below 20%) —
    mark(Act::None, 5000), // LADDER_SUMMON_TIRION = 23
    // — re-syncs when Tirion reaches Taelan —
    mark(Act::None, 10_000), // LADDER_TIRION_ARRIVE = 24
    say(
        Speaker::Tirion,
        SAY_TIRION_1,
        Act::TirionStandFaceIsillien,
        4000,
    ),
    say(Speaker::Isillien, SAY_TIRION_2, Act::None, 6000),
    say(Speaker::Tirion, SAY_TIRION_3, Act::None, 4000),
    say(Speaker::Tirion, SAY_TIRION_4, Act::None, 3000),
    say(Speaker::Isillien, SAY_TIRION_5, Act::TirionFightIsillien, 0),
    // — resumes when Tirion reaches the body (Isillien dead) —
    say(Speaker::Tirion, SAY_EPILOG_1, Act::TirionFaceIsillien, 3000), // LADDER_EPILOG = 30
    mark(Act::TirionFaceTaelan, 3000),
    say(Speaker::Tirion, EMOTE_KNEEL, Act::None, 4000),
    say(Speaker::Tirion, SAY_EPILOG_2, Act::None, 5000),
    say(Speaker::Tirion, EMOTE_HOLD_TAELAN, Act::TirionKneel, 5000),
    say(Speaker::Tirion, SAY_EPILOG_3, Act::None, 6000),
    say(Speaker::Tirion, SAY_EPILOG_4, Act::TirionStand, 7000),
    say(Speaker::Tirion, SAY_EPILOG_5, Act::EpilogReward, 0),
];

const LADDER_SCARLET_START: usize = 0;
const LADDER_AFTER_SCARLET: usize = 4;
const LADDER_EXIT_KEEP: usize = 6;
const LADDER_REACH_TOWER: usize = 9;
const LADDER_KILL_TAELAN: usize = 19;
const LADDER_SUMMON_TIRION: usize = 23;
const LADDER_TIRION_ARRIVE: usize = 24;
const LADDER_EPILOG: usize = 30;

/// upstream: `npc_taelan_fordringAI` — the lord of Mardenholde, the event's director. He
/// drives the whole dialogue ladder, summons Isillien and Tirion, and fights as a paladin
/// until Isillien fells him below half health (a fake death — he stays a body to mourn over).
#[derive(Default)]
pub struct TaelanFordringAi {
    /// The next ladder beat (`None` = parked/idle). upstream: `DialogueHelper`.
    ladder_next: Option<usize>,
    step_ms: u32,
    /// The Scarlet cavalier fight is underway; its end resumes the ladder. upstream:
    /// `m_scarletComplete`.
    scarlet_complete: bool,
    /// The tower duel with Isillien has begun (gates the 50%-health death). upstream:
    /// `m_fightStarted`.
    fight_started: bool,
    /// Taelan has been struck down (fake death — combat off, dialogue still runs). upstream:
    /// `m_taelanDead`.
    taelan_dead: bool,
    /// The summoned Isillien and Tirion, and the duped Cavaliers. upstream: the stored guids.
    isillien: Option<ObjectGuid>,
    tirion: Option<ObjectGuid>,
    cavaliers: Vec<ObjectGuid>,
    /// upstream: the paladin combat timers.
    holy_cleave_ms: u32,
    holy_strike_ms: u32,
    crusader_ms: u32,
    holy_light_ms: u32,
}

impl TaelanFordringAi {
    fn start_ladder(&mut self, idx: usize) {
        self.ladder_next = Some(idx);
        self.step_ms = 1;
    }

    fn resolve(&self, ctx: &ScriptCtx<'_>, speaker: Speaker) -> Option<ObjectGuid> {
        match speaker {
            Speaker::Taelan => Some(ctx.me()),
            Speaker::Isillien => self.isillien,
            Speaker::Tirion => self.tirion,
        }
    }

    fn process_beat(&mut self, ctx: &mut ScriptCtx<'_>, idx: usize) {
        let Some(beat) = DIALOGUE.get(idx).copied() else {
            self.ladder_next = None;
            return;
        };
        if let Some((speaker, text)) = beat.say
            && let Some(guid) = self.resolve(ctx, speaker)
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

    #[expect(
        clippy::too_many_lines,
        reason = "one arm per dialogue beat, mirroring the C++ switch"
    )]
    fn do_act(&mut self, ctx: &mut ScriptCtx<'_>, act: Act) {
        let me = ctx.me();
        match act {
            // TaelanUnmount is a cosmetic no-op (the mount is not modelled).
            Act::None | Act::TaelanUnmount => {}
            Act::TaelanKneelCavaliers => {
                ctx.set_stand_state(STAND_STATE_KNEEL);
                ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, false);
                self.cavaliers = ctx.creatures_near(NPC_SCARLET_CAVALIER, 10.0);
                for (index, &cavalier) in self.cavaliers.iter().enumerate() {
                    ctx.set_creature_facing_to(cavalier, me);
                    if let Some(&yell) = CAVALIER_YELLS.get(index) {
                        ctx.creature_text(cavalier, yell, None);
                    }
                }
            }
            Act::CavaliersApproach => {
                let taelan_pos = ctx.position();
                for &cavalier in &self.cavaliers.clone() {
                    if let Some(pos) = ctx.unit_position(cavalier) {
                        let (x, y, z) = contact_point(taelan_pos, pos, CONTACT_GAP);
                        ctx.move_creature_to(cavalier, x, y, z);
                    }
                }
            }
            Act::TaelanStandSuffering => {
                ctx.set_stand_state(STAND_STATE_STAND);
                ctx.cast(me, SPELL_TAELAN_SUFFERING);
            }
            Act::CavaliersAttack => {
                ctx.set_faction_temporary(
                    FACTION_ESCORT_FRIEND_PASSIVE,
                    TEMPFACTION_RESTORE_RESPAWN,
                );
                for &cavalier in &self.cavaliers.clone() {
                    ctx.start_attack(cavalier, me);
                }
                self.scarlet_complete = true;
            }
            Act::TaelanQuestgiver => ctx.set_npc_flag(NPC_FLAG_QUESTGIVER, true),
            Act::TaelanMountResume => ctx.set_escort_paused(false),
            Act::SummonIsillien => {
                if let Some(player) = ctx.escort_player() {
                    ctx.set_creature_facing_to(me, player);
                }
                ctx.summon_at(
                    NPC_ISILLIEN,
                    ISILLIEN_SPAWN,
                    TempSpawn::timed_ooc_or_dead(900_000),
                    None,
                    None,
                );
            }
            Act::TaelanFaceIsillien => {
                if let Some(isillien) = self.isillien {
                    ctx.set_creature_facing_to(me, isillien);
                }
            }
            Act::StartTowerFight => {
                let taelan_pos = ctx.position();
                for &spawn in &ELITE_SPAWNS {
                    let elite = ctx.summon_at(
                        NPC_CRIMSON_ELITE,
                        spawn,
                        TempSpawn::timed_ooc_or_dead(900_000),
                        None,
                        None,
                    );
                    let (x, y, z) = contact_point(taelan_pos, spawn, CONTACT_GAP);
                    // upstream: `elite->SetWalk(false)` + `MovePoint(0, contact point)`.
                    ctx.set_creature_walk(elite, false);
                    ctx.move_creature_to(elite, x, y, z);
                }
                if let Some(isillien) = self.isillien {
                    ctx.start_attack(isillien, me);
                    ctx.attack(isillien);
                }
                self.fight_started = true;
            }
            Act::IsillienKillTaelan => {
                if let Some(isillien) = self.isillien {
                    ctx.notify(isillien, NOTIFY_KILL_TAELAN);
                }
            }
            Act::IsillienAttackPlayer => {
                if let (Some(isillien), Some(player)) = (self.isillien, ctx.escort_player()) {
                    ctx.start_attack(isillien, player);
                }
            }
            Act::TirionStandFaceIsillien => {
                if let (Some(tirion), Some(isillien)) = (self.tirion, self.isillien) {
                    ctx.set_creature_stand_state(tirion, STAND_STATE_STAND);
                    ctx.set_creature_facing_to(tirion, isillien);
                    ctx.stop_creature_combat(isillien);
                }
            }
            Act::TirionFightIsillien => {
                if let (Some(tirion), Some(isillien)) = (self.tirion, self.isillien) {
                    ctx.start_attack(tirion, isillien);
                    ctx.start_attack(isillien, tirion);
                }
            }
            Act::TirionFaceIsillien => {
                if let (Some(tirion), Some(isillien)) = (self.tirion, self.isillien) {
                    ctx.set_creature_facing_to(tirion, isillien);
                }
            }
            Act::TirionFaceTaelan => {
                if let Some(tirion) = self.tirion {
                    ctx.set_creature_facing_to(tirion, me);
                }
            }
            Act::TirionKneel => {
                if let Some(tirion) = self.tirion {
                    ctx.set_creature_stand_state(tirion, STAND_STATE_KNEEL);
                }
            }
            Act::TirionStand => {
                if let Some(tirion) = self.tirion {
                    ctx.set_creature_stand_state(tirion, STAND_STATE_STAND);
                }
            }
            Act::EpilogReward => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_IN_DREAMS);
                }
                if let Some(tirion) = self.tirion {
                    ctx.despawn_creature_after(tirion, 180_000);
                    ctx.set_creature_npc_flag(tirion, NPC_FLAG_QUESTGIVER, true);
                }
                ctx.despawn_after(180_000);
            }
        }
    }
}

impl CreatureScript for TaelanFordringAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.holy_cleave_ms = urand(11_000, 15_000);
        self.holy_strike_ms = urand(6000, 8000);
        self.crusader_ms = urand(1000, 5000);
        self.holy_light_ms = 0;
        // The cavalier fight ending resumes the reveal dialogue (upstream JustReachedHome).
        if self.scarlet_complete && !self.taelan_dead {
            self.scarlet_complete = false;
            self.start_ladder(LADDER_AFTER_SCARLET);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        let me = ctx.me();
        ctx.cast(me, SPELL_DEVOTION_AURA);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → AI_EVENT_START_ESCORT → Start the In Dreams escort.
        if quest == QUEST_IN_DREAMS {
            ctx.start_escort(Some(player), QUEST_IN_DREAMS);
            ctx.script_text(SAY_ESCORT_START, None);
            ctx.set_faction_temporary(FACTION_ESCORT_FRIEND_PASSIVE, TEMPFACTION_RESTORE_RESPAWN);
        }
    }

    fn on_quest_rewarded(&mut self, _ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // upstream: QuestRewarded → AI_EVENT_CUSTOM_A → the Scarlet reveal dialogue.
        if quest == QUEST_SCARLET_SUBTERFUGE {
            self.start_ladder(LADDER_SCARLET_START);
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — send the new actor on its way.
        match entry {
            NPC_ISILLIEN => {
                self.isillien = Some(summon);
                ctx.notify(summon, NOTIFY_START);
                // Two Crimson Elites flank Isillien (unscripted adds). upstream: GetNearPoint.
                if let Some((x, y, z, o)) = ctx.unit_position(summon) {
                    ctx.summon_at(
                        NPC_CRIMSON_ELITE,
                        (x + 3.0, y, z, o),
                        TempSpawn::timed_ooc_or_dead(900_000),
                        None,
                        None,
                    );
                    ctx.summon_at(
                        NPC_CRIMSON_ELITE,
                        (x - 3.0, y, z, o),
                        TempSpawn::timed_ooc_or_dead(900_000),
                        None,
                        None,
                    );
                }
            }
            NPC_TIRION_FORDRING => {
                self.tirion = Some(summon);
                ctx.notify(summon, NOTIFY_START);
            }
            _ => {}
        }
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        match event {
            // upstream: AI_EVENT_CUSTOM_B from Isillien — bring on Tirion.
            NOTIFY_SUMMON_TIRION => {
                self.start_ladder(LADDER_SUMMON_TIRION);
                let tirion = ctx.summon_at(
                    NPC_TIRION_FORDRING,
                    TIRION_SPAWN,
                    TempSpawn::timed_ooc_or_dead(900_000),
                    None,
                    None,
                );
                // upstream: `tirion->SetWalk(false)` right after the summon.
                ctx.set_creature_walk(tirion, false);
            }
            // upstream: SummonedMovementInform(100) — Tirion reaches the body.
            NOTIFY_TIRION_ARRIVE => {
                self.start_ladder(LADDER_TIRION_ARRIVE);
                if let Some(tirion) = self.tirion {
                    let me = ctx.me();
                    ctx.set_creature_facing_to(tirion, me);
                    ctx.set_creature_stand_state(tirion, STAND_STATE_KNEEL);
                }
            }
            // upstream: SummonedMovementInform(200) — Tirion returns after slaying Isillien.
            NOTIFY_TIRION_EPILOG => self.start_ladder(LADDER_EPILOG),
            _ => {}
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            WP_EXIT_KEEP => {
                ctx.set_escort_paused(true);
                self.start_ladder(LADDER_EXIT_KEEP);
            }
            WP_REACH_TOWER => {
                ctx.set_escort_paused(true);
                ctx.move_idle();
                self.start_ladder(LADDER_REACH_TOWER);
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The dialogue ladder runs whether or not Taelan still lives.
        if let Some(idx) = self.ladder_next {
            if self.step_ms > diff {
                self.step_ms -= diff;
            } else {
                self.process_beat(ctx, idx);
            }
        }
        if self.taelan_dead {
            return;
        }
        let Some(victim) = ctx.victim() else {
            return;
        };
        // Isillien fells him at half health. upstream: the m_fightStarted < 50% trigger.
        if self.fight_started && ctx.health_pct() < 0.50 {
            self.start_ladder(LADDER_KILL_TAELAN);
            self.taelan_dead = true;
            return;
        }
        if self.holy_cleave_ms <= diff {
            if ctx.cast(victim, SPELL_HOLY_CLEAVE) {
                self.holy_cleave_ms = urand(11_000, 13_000);
            }
        } else {
            self.holy_cleave_ms -= diff;
        }
        if self.holy_strike_ms <= diff {
            if ctx.cast(victim, SPELL_HOLY_STRIKE) {
                self.holy_strike_ms = urand(9000, 14_000);
            }
        } else {
            self.holy_strike_ms -= diff;
        }
        if self.crusader_ms <= diff {
            if ctx.cast(victim, SPELL_CRUSADER_STRIKE) {
                self.crusader_ms = urand(7000, 12_000);
            }
        } else {
            self.crusader_ms -= diff;
        }
        if ctx.health_pct() < 0.75 {
            if self.holy_light_ms <= diff {
                if let Some(target) = ctx.lowest_hp_friendly(50.0)
                    && ctx.cast(target, SPELL_HOLY_LIGHT)
                {
                    self.holy_light_ms = urand(10_000, 15_000);
                }
            } else {
                self.holy_light_ms -= diff;
            }
        }
        if !self.fight_started && ctx.health_pct() < 0.15 {
            let me = ctx.me();
            ctx.cast(me, SPELL_LAY_ON_HANDS);
        }
    }
}

// ───────────────────────────── npc_isillien ─────────────────────────────

/// upstream: `npc_isillienAI` — the Grand Inquisitor. Summoned outside the tower, he taunts
/// Taelan through the dialogue, executes him with `SPELL_TAELAN_DEATH`, then turns on the
/// players until Tirion arrives (two minutes, or when Isillien is beaten below 20%).
#[derive(Default)]
pub struct IsillienAi {
    taelan: Option<ObjectGuid>,
    /// Taelan is dead; Isillien keeps his ground on evade. upstream: `m_taelanDead`.
    taelan_dead: bool,
    /// Tirion has been called. upstream: `m_tirionSpawned`.
    tirion_called: bool,
    /// Counts down to summoning Tirion (0 = off). upstream: `m_summonTirionTimer`.
    summon_tirion_ms: u32,
    /// upstream: the shadow-priest combat timers.
    mana_burn_ms: u32,
    flash_heal_ms: u32,
    greater_heal_ms: u32,
    dominate_ms: u32,
    mind_blast_ms: u32,
    mind_flay_ms: u32,
}

impl CreatureScript for IsillienAi {
    /// "attack only on request". upstream: `npc_isillienAI::MoveInLineOfSight`.
    fn sees_for_itself(&self) -> bool {
        true
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.mana_burn_ms = urand(7000, 12_000);
        self.flash_heal_ms = urand(10_000, 15_000);
        self.dominate_ms = urand(10_000, 14_000);
        self.mind_blast_ms = urand(0, 1000);
        self.mind_flay_ms = urand(3000, 7000);
        self.greater_heal_ms = 0;
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        match event {
            // Move outside the tower. upstream: AI_EVENT_START_ESCORT → Start(false).
            NOTIFY_START => ctx.start_escort(None, 0),
            // Execute Taelan. upstream: AI_EVENT_CUSTOM_A.
            NOTIFY_KILL_TAELAN => {
                ctx.cast(sender, SPELL_TAELAN_DEATH);
                ctx.stop_combat();
                self.taelan = Some(sender);
                self.taelan_dead = true;
                self.summon_tirion_ms = 120_000;
            }
            _ => {}
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached(3) — stop outside the tower.
        if point_id == 3 {
            ctx.set_escort_paused(true);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Call Tirion after two minutes, or once beaten low. upstream: the epilogue trigger.
        if !self.tirion_called
            && ((self.summon_tirion_ms != 0 && self.summon_tirion_ms <= diff)
                || ctx.health_pct() < 0.20)
        {
            if let Some(taelan) = self.taelan {
                ctx.notify(taelan, NOTIFY_SUMMON_TIRION);
            }
            self.tirion_called = true;
        } else if self.summon_tirion_ms > diff {
            self.summon_tirion_ms -= diff;
        } else {
            self.summon_tirion_ms = 0;
        }

        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.mind_blast_ms <= diff {
            if ctx.cast(victim, SPELL_MIND_BLAST) {
                self.mind_blast_ms = urand(3000, 5000);
            }
        } else {
            self.mind_blast_ms -= diff;
        }
        if self.mind_flay_ms <= diff {
            if ctx.cast(victim, SPELL_MIND_FLAY) {
                self.mind_flay_ms = urand(9000, 15_000);
            }
        } else {
            self.mind_flay_ms -= diff;
        }
        if self.mana_burn_ms <= diff {
            if ctx.cast(victim, SPELL_MANA_BURN) {
                self.mana_burn_ms = urand(8000, 12_000);
            }
        } else {
            self.mana_burn_ms -= diff;
        }
        if self.dominate_ms <= diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_DOMINATE_MIND)
            {
                self.dominate_ms = urand(25_000, 30_000);
            }
        } else {
            self.dominate_ms -= diff;
        }
        if self.flash_heal_ms <= diff {
            if let Some(target) = ctx.lowest_hp_friendly(50.0)
                && ctx.cast(target, SPELL_FLASH_HEAL)
            {
                self.flash_heal_ms = urand(10_000, 15_000);
            }
        } else {
            self.flash_heal_ms -= diff;
        }
        if ctx.health_pct() < 0.50 {
            if self.greater_heal_ms <= diff {
                let me = ctx.me();
                if ctx.cast(me, SPELL_GREATER_HEAL) {
                    self.greater_heal_ms = urand(15_000, 20_000);
                }
            } else {
                self.greater_heal_ms -= diff;
            }
        }
    }
}

// ───────────────────────────── npc_tirion_fordring ─────────────────────────────

/// upstream: `npc_tirion_fordringAI` — Taelan's father. Summoned far off, he rides in, kneels
/// by his fallen son, then rises to cut Isillien down before mourning over the body.
#[derive(Default)]
pub struct TirionFordringAi {
    taelan: Option<ObjectGuid>,
    /// Tirion has engaged Isillien; the duel's end sends him back to the body. upstream: the
    /// unconditional `EnterEvadeMode` → `MovePoint(200)`.
    engaged: bool,
    holy_cleave_ms: u32,
    holy_strike_ms: u32,
    crusader_ms: u32,
}

impl TirionFordringAi {
    /// Walks Tirion to a contact point by Taelan, reporting `point_id` on arrival. upstream:
    /// `GetContactPoint` + `MovePoint`.
    fn move_to_taelan(&self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        if let Some(taelan) = self.taelan
            && let Some(taelan_pos) = ctx.unit_position(taelan)
        {
            let (x, y, z) = contact_point(taelan_pos, ctx.position(), CONTACT_GAP);
            ctx.move_to_point(x, y, z, point_id);
        }
    }
}

impl CreatureScript for TirionFordringAi {
    /// "attack only on request". upstream: `npc_tirion_fordringAI::MoveInLineOfSight`.
    fn sees_for_itself(&self) -> bool {
        true
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.holy_cleave_ms = urand(11_000, 15_000);
        self.holy_strike_ms = urand(6000, 8000);
        self.crusader_ms = urand(1000, 5000);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        let me = ctx.me();
        ctx.cast(me, SPELL_DEVOTION_AURA);
        self.engaged = true;
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        // upstream: AI_EVENT_START_ESCORT → Start(true), remember Taelan.
        if event == NOTIFY_START {
            self.taelan = Some(sender);
            ctx.start_escort_with(None, 0, 0, EscortStart::RUN);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached(3) — dismount and walk to the body.
        if point_id == 3 {
            ctx.set_escort_paused(true);
            ctx.move_idle();
            self.move_to_taelan(ctx, POINT_TIRION_TO_TAELAN);
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // Report Tirion's scripted arrivals back to Taelan's director. upstream: Taelan's
        // SummonedMovementInform(100/200).
        if move_type != POINT_MOTION_TYPE {
            return;
        }
        if let Some(taelan) = self.taelan {
            match point_id {
                POINT_TIRION_TO_TAELAN => ctx.notify(taelan, NOTIFY_TIRION_ARRIVE),
                POINT_TIRION_EPILOG => ctx.notify(taelan, NOTIFY_TIRION_EPILOG),
                _ => {}
            }
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // On the duel's end, walk back to the body (upstream's EnterEvadeMode → MovePoint(200)).
        if self.engaged && ctx.victim().is_none() {
            self.engaged = false;
            self.move_to_taelan(ctx, POINT_TIRION_EPILOG);
            return;
        }
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.holy_cleave_ms <= diff {
            if ctx.cast(victim, SPELL_HOLY_CLEAVE) {
                self.holy_cleave_ms = urand(12_000, 15_000);
            }
        } else {
            self.holy_cleave_ms -= diff;
        }
        if self.holy_strike_ms <= diff {
            if ctx.cast(victim, SPELL_HOLY_STRIKE) {
                self.holy_strike_ms = urand(8000, 11_000);
            }
        } else {
            self.holy_strike_ms -= diff;
        }
        if self.crusader_ms <= diff {
            if ctx.cast(victim, SPELL_CRUSADER_STRIKE) {
                self.crusader_ms = urand(7000, 9000);
            }
        } else {
            self.crusader_ms -= diff;
        }
    }
}

// ───────────────────────────── TaelanDeath (spell 18969) ─────────────────────────────

/// upstream: `TaelanDeath` — Isillien's execution spell. Poses the target (Taelan) as a body
/// and turns the caster (Isillien) to face him. The ctx's `me` is the spell's unit target.
pub struct TaelanDeath;

impl SpellScript for TaelanDeath {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        let taelan = ctx.me();
        // The fake death: Taelan stays on the field as a body, never truly dying.
        ctx.stop_combat();
        ctx.move_idle();
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_stand_state(STAND_STATE_DEAD);
        ctx.set_creature_facing_to(caster, taelan);
    }
}

// ─────────────────────────── npc_HighProtectorLorik ───────────────────────────

/// Retribution Aura — the holy retaliation buff Lorik keeps up at all times. upstream: spell `8990`.
const SPELL_RETRIBUTION_AURA: u32 = 8990;
/// Arcane Blast — his ranged nuke on the victim. upstream: spell `10833`.
const SPELL_ARCANE_BLAST: u32 = 10_833;
/// Divine Shield — the panic-button immunity below 15% health. upstream: spell `13874`.
const SPELL_DIVINE_SHIELD: u32 = 13_874;
/// Shield Slam — the spell-interrupt smash he lands on a victim caught mid-cast. upstream: spell
/// `15655`.
const SPELL_SHIELD_SLAM: u32 = 15_655;
// Holy Light (15493) is his self-heal — reuses the module-level `SPELL_HOLY_LIGHT` (Tirion's).

/// He casts Divine Shield only at or below this health fraction (`health_pct` is 0.0–1.0).
/// upstream: `GetHealthPercent() <= 15.0f`.
const DIVINE_SHIELD_HEALTH_PCT: f32 = 0.15;
/// Holy Light triggers at or below this health fraction (`health_pct` is 0.0–1.0). upstream:
/// `GetHealthPercent() <= 60.0f`.
const HOLY_LIGHT_HEALTH_PCT: f32 = 0.60;

/// Whether Lorik is hurt enough to hit the Divine Shield panic button. upstream: vmangos
/// `src/scripts/eastern_kingdoms/western_plaguelands/western_plaguelands.cpp`
/// `npc_highprotectorlorikAI::UpdateAI`'s `m_creature->GetHealthPercent() <= 15.0f`.
fn lorik_shields(health_pct: f32) -> bool {
    health_pct <= DIVINE_SHIELD_HEALTH_PCT
}

/// Whether Lorik is hurt enough to spend a Holy Light on himself (the mana floor is checked
/// separately). upstream: vmangos
/// `src/scripts/eastern_kingdoms/western_plaguelands/western_plaguelands.cpp`
/// `npc_highprotectorlorikAI::UpdateAI`'s `m_creature->GetHealthPercent() <= 60.0f`.
fn lorik_heals(health_pct: f32) -> bool {
    health_pct <= HOLY_LIGHT_HEALTH_PCT
}
/// …and only while he still has the mana to spare. upstream: `GetPower(POWER_MANA) > 700`.
const HOLY_LIGHT_MIN_MANA: u32 = 700;

/// upstream: vmangos `npc_highprotectorlorikAI`
/// (`src/scripts/eastern_kingdoms/western_plaguelands/western_plaguelands.cpp`; cmangos
/// inert/missing) — a Tarren Mill paladin defender. He keeps Retribution Aura up, panics into
/// Divine Shield at low health, nukes with Arcane Blast, self-heals with Holy Light, and shuts down
/// a casting victim with Shield Slam.
#[expect(
    clippy::struct_field_names,
    reason = "every ability tracks its own *_timer cooldown"
)]
pub struct HighProtectorLorikAi {
    /// Time left on the Arcane Blast cooldown. upstream: `m_uiArcaneBlastTimer`.
    arcane_blast_timer: u32,
    /// Time left before the next Divine Shield re-check. upstream: `m_uiDivineShieldTimer`.
    divine_shield_timer: u32,
    /// Time left before the next Holy Light re-check. upstream: `m_uiHolyLightTimer`.
    holy_light_timer: u32,
    /// Time left before the next Shield Slam re-check. upstream: `m_uiShieldSlamTimer`.
    shield_slam_timer: u32,
}

impl Default for HighProtectorLorikAi {
    fn default() -> Self {
        Self {
            arcane_blast_timer: 7_000,
            divine_shield_timer: 2_000,
            holy_light_timer: 2_000,
            shield_slam_timer: 2_000,
        }
    }
}

impl CreatureScript for HighProtectorLorikAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: Retribution Aura is re-applied whenever it lapses, in or out of combat.
        if !ctx.has_aura(SPELL_RETRIBUTION_AURA) {
            // upstream: `m_creature->CastSpell(m_creature, SPELL_RETRIBUTIONAURA, true)`.
            ctx.cast_triggered_at_self(SPELL_RETRIBUTION_AURA);
        }

        let Some(victim) = ctx.victim() else {
            return;
        };

        // upstream: the C++ tracks a manual global cooldown so two abilities never fire the same
        // tick. `ScriptCtx::cast` already refuses to start while a cast is in flight, so a single
        // `cast` per tick reproduces the one-ability-per-GCD pacing without the bookkeeping.
        let health_pct = ctx.health_pct();

        if self.divine_shield_timer < diff {
            if lorik_shields(health_pct) && ctx.cast(ctx.me(), SPELL_DIVINE_SHIELD) {
                self.divine_shield_timer = 45_000;
                return;
            }
        } else {
            self.divine_shield_timer -= diff;
        }

        if self.arcane_blast_timer < diff {
            if ctx.cast(victim, SPELL_ARCANE_BLAST) {
                self.arcane_blast_timer = urand(10_000, 12_000);
                return;
            }
        } else {
            self.arcane_blast_timer -= diff;
        }

        if self.holy_light_timer < diff {
            if lorik_heals(health_pct)
                && ctx.power() > HOLY_LIGHT_MIN_MANA
                && ctx.cast(ctx.me(), SPELL_HOLY_LIGHT)
            {
                self.holy_light_timer = urand(2_000, 6_000);
                return;
            }
        } else {
            self.holy_light_timer -= diff;
        }

        // upstream: Shield Slam fires only while the victim is mid-cast on a non-melee spell, to
        // interrupt it (`m_creature->GetVictim()->IsNonMeleeSpellCasted(false)`).
        if self.shield_slam_timer < diff {
            if ctx.unit_is_casting(victim) && ctx.cast(victim, SPELL_SHIELD_SLAM) {
                self.shield_slam_timer = 9_000;
            }
        } else {
            self.shield_slam_timer -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{lorik_heals, lorik_shields};

    /// High Protector Lorik (1846) is a fixed level-45 pool — `creature_template.minlevelhealth`
    /// checked by number in `vanilla`.
    const LORIK_HEALTH: u32 = 7545;

    #[expect(
        clippy::cast_precision_loss,
        reason = "mirrors `ScriptCtx::health_pct`'s health / max_health"
    )]
    fn pct(health: u32) -> f32 {
        health as f32 / LORIK_HEALTH as f32
    }

    /// Divine Shield is a 45 s panic button, not an opener: at full health he must not bubble.
    ///
    /// upstream: vmangos
    /// `src/scripts/eastern_kingdoms/western_plaguelands/western_plaguelands.cpp`
    /// `npc_highprotectorlorikAI::UpdateAI`
    #[test]
    fn lorik_bubbles_only_in_his_last_sixth() {
        assert!(
            !lorik_shields(pct(LORIK_HEALTH)),
            "an untouched Lorik must not open with Divine Shield"
        );
        assert!(!lorik_shields(pct(LORIK_HEALTH / 2)));
        // 15% of 7545 is 1131.75: at 1132 he holds it, at 1131 he pops it.
        assert!(!lorik_shields(pct(1_132)));
        assert!(lorik_shields(pct(1_131)));
    }

    /// Holy Light is a wounded-only heal — spamming it from full health would burn his mana pool
    /// before the fight ever got dangerous.
    ///
    /// upstream: vmangos
    /// `src/scripts/eastern_kingdoms/western_plaguelands/western_plaguelands.cpp`
    /// `npc_highprotectorlorikAI::UpdateAI`
    #[test]
    fn lorik_heals_only_once_he_is_wounded() {
        assert!(
            !lorik_heals(pct(LORIK_HEALTH)),
            "a full-health Lorik must not cast Holy Light on himself"
        );
        // 60% of 7545 is 4527: at 4528 he holds it, at 4527 he heals.
        assert!(!lorik_heals(pct(4_528)));
        assert!(lorik_heals(pct(4_527)));
        assert!(lorik_heals(pct(1)));
    }
}

#[cfg(test)]
mod sight_tests {
    use super::{IsillienAi, ScourgeCauldronAi, TirionFordringAi};
    use world_core::scripts::CreatureScript;

    /// These three replace `MoveInLineOfSight` outright: Isillien and Tirion "attack only on
    /// request", and the cauldron is a quest trigger. Living Poison and the Spirit Shade go further
    /// and empty `AttackStart`.
    ///
    /// upstream: `npc_isillienAI`, `npc_tirion_fordringAI` and `npc_the_scourge_cauldronAI` in
    /// `western_plaguelands.cpp`
    #[test]
    fn the_overrides_that_never_chain_do_their_own_looking() {
        assert!(IsillienAi::default().sees_for_itself());
        assert!(TirionFordringAi::default().sees_for_itself());
        assert!(ScourgeCauldronAi.sees_for_itself());
    }
}
