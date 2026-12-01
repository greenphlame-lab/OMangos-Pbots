//! Wailing Caverns instance script (map 43): the backbone that gates the Naralex awakening.
//!
//! The four Fang serpent lords — Lady Anacondra, Lord Cobrahn, Lord Pythas, Lord Serpentis —
//! report their deaths into the encounter slots (their `EventAI` death rows fire
//! `SET_INST_DATA`). Once all four are down, the instance flips the Disciple's slot to `SPECIAL`
//! and — the first time — has the Disciple of Naralex call the raid to the ritual (`SAY_INTRO`),
//! which is what the Disciple's own escort AI (`npc_disciple_of_naralex`) waits on to begin leading
//! the party to Naralex.
//!
//! The Mysterious Wailing Caverns Chest — a dormant negative-`spawntimesecs` spawn — is raised for
//! an hour on entry for a player still holding quest 7944 complete-but-unrewarded.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/wailing_caverns/wailing_caverns.cpp`
//! [`instance_wailing_caverns`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, GossipRowId, MapEffect, MapScript, gossip_action, gossip_icon,
    gossip_sender,
};
use world_core::world::{ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// The encounter slots. upstream: `TYPE_ANACONDRA..TYPE_MUTANUS`.
pub const TYPE_ANACONDRA: u32 = 0;
pub const TYPE_COBRAHN: u32 = 1;
pub const TYPE_PYTHAS: u32 = 2;
pub const TYPE_SERPENTIS: u32 = 3;
pub const TYPE_DISCIPLE: u32 = 4;
// Slot 5 (`TYPE_MUTANUS`) is set by Mutanus's death; the backbone only stores it (the escort
// consumer reads it), so it is referenced by index rather than a named const here.
/// The number of encounter slots. upstream: `MAX_ENCOUNTER`.
const MAX_ENCOUNTER: usize = 6;

/// The Disciple of Naralex, who calls the raid in once the four lords are dead. upstream:
/// `NPC_DISCIPLE`.
const NPC_DISCIPLE: u32 = 3678;
/// Naralex himself, stored so the Disciple's ritual can drive his lines/emotes. Doubles as the
/// `select_guid` kind that hands the Disciple his guid. upstream: `NPC_NARALEX`.
const NPC_NARALEX: u32 = 3679;
/// The Disciple's intro call, from `broadcast_text`. upstream: `SAY_INTRO`.
const SAY_INTRO: u32 = 2101;

/// The script-private relay slot the Disciple's ritual raises to run the post-event despawn
/// sweep — not an encounter slot; our stand-in for the direct C++ `m_instance->DespawnAll()` call.
const DATA_DESPAWN_ALL: u32 = 6;

/// Fortune Awaits (7944) — the Discovering Treasure chest hunt whose reward chest is a dormant
/// negative-spawntime spawn, raised only for a carrier of the completed-unrewarded quest.
/// upstream: `QUEST_FORTUNE_AWAITS` / `GO_MYSTERIOUS_CHEST`.
const QUEST_FORTUNE_AWAITS: u32 = 7_944;
const GO_MYSTERIOUS_CHEST: u32 = 180_055;
/// How long the raised Mysterious Chest stands. upstream: `DoRespawnGameObject(GO_MYSTERIOUS_CHEST,
/// HOUR)`.
const CHEST_WINDOW_SECS: u32 = 3_600;

/// upstream: `instance_wailing_caverns` (`InstanceData` for map 43).
#[derive(Default)]
pub struct InstanceWailingCaverns {
    /// The six encounter slots. upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// Naralex's guid, so the Disciple's ritual can speak/emote as him. upstream:
    /// `m_npcEntryGuidStore[NPC_NARALEX]`.
    naralex: Option<ObjectGuid>,
    /// Every creature spawned on the map (world spawns and event summons alike), for the
    /// post-event [`despawn_all`](Self::despawn_all) sweep. upstream: `m_spawns`.
    spawns: Vec<ObjectGuid>,
    /// Effects queued for the map to apply. upstream: the inline `DoBroadcastText` call.
    pending: Vec<MapEffect>,
}

impl MapScript for InstanceWailingCaverns {
    fn on_player_enter(&mut self, _player: ObjectGuid, quest_status: &dyn Fn(u32) -> u8) {
        // A player entering with Fortune Awaits complete-but-unrewarded (COMPLETE in the log is by
        // definition not yet turned in) raises the Mysterious Chest for its window. upstream:
        // `OnPlayerEnter` — `DoRespawnGameObject(GO_MYSTERIOUS_CHEST, HOUR)`.
        if quest_status(QUEST_FORTUNE_AWAITS) == world_core::quests::status::COMPLETE {
            self.pending.push(MapEffect::RespawnGameObject {
                entry: GO_MYSTERIOUS_CHEST,
                despawn_secs: CHEST_WINDOW_SECS,
            });
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        // upstream: OnCreatureCreate — remember Naralex for the awakening ritual.
        if entry == NPC_NARALEX {
            self.naralex = Some(guid);
        }
        // ...and track every spawn for the post-event sweep. Pets are the player-controlled
        // exclusion; the dedup covers respawns re-entering this hook (upstream's `OnCreatureCreate`
        // fires once per `Creature` object, ours per placement). upstream:
        // `if (!pCreature->IsClientControlled()) m_spawns.push_back(pCreature->GetObjectGuid())`.
        if !guid.is_pet() && !self.spawns.contains(&guid) {
            self.spawns.push(guid);
        }
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // The Disciple asks the instance for Naralex by his entry. upstream:
        // `GetSingleCreatureFromStorage(NPC_NARALEX)`.
        if kind == NPC_NARALEX {
            self.naralex
        } else {
            None
        }
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        // The ritual's case-13 relay: sweep the instance, no slot involved.
        if kind == DATA_DESPAWN_ALL {
            self.despawn_all();
            return;
        }
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }

        // upstream: once the four serpent lords are down, arm the Disciple's escort (SPECIAL) and —
        // only the first time — have him call the raid in.
        let four_lords_down = self.slot(TYPE_ANACONDRA) == ENCOUNTER_DONE
            && self.slot(TYPE_COBRAHN) == ENCOUNTER_DONE
            && self.slot(TYPE_PYTHAS) == ENCOUNTER_DONE
            && self.slot(TYPE_SERPENTIS) == ENCOUNTER_DONE;
        let disciple = self.slot(TYPE_DISCIPLE);
        if four_lords_down && (disciple == ENCOUNTER_NOT_STARTED || disciple == ENCOUNTER_FAIL) {
            if disciple == ENCOUNTER_NOT_STARTED {
                self.pending.push(MapEffect::MonsterBroadcastText {
                    entry: NPC_DISCIPLE,
                    text_id: SAY_INTRO,
                });
            }
            if let Some(slot) = self.encounter.get_mut(TYPE_DISCIPLE as usize) {
                *slot = ENCOUNTER_SPECIAL;
            }
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

impl InstanceWailingCaverns {
    /// Reads slot `kind`, or `NOT_STARTED` for an out-of-range slot. upstream: `GetData`.
    fn slot(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    /// Force-despawns every tracked spawn a beat after Naralex flies off (case 13 of the ritual).
    /// A guid whose creature already died/despawned is a no-op. The upstream sweep also pushes each
    /// spawn's next respawn out a full day (`SetRespawnDelay(1 * DAY)`); the map-effect surface has
    /// no respawn-delay knob, so a permanent spawn returns on its normal respawn clock instead.
    /// upstream: `instance_wailing_caverns::DespawnAll`.
    fn despawn_all(&mut self) {
        for &guid in &self.spawns {
            self.pending.push(MapEffect::DespawnCreatureAfter {
                guid,
                delay_ms: 1_000,
            });
        }
    }
}

// ── npc_disciple_of_naralex (the Naralex awakening escort) ───────────────────────────────────────
// upstream: wailing_cavernsScripts.cpp `npc_disciple_of_naralex`. Once the four serpent lords are
// dead (instance slot SPECIAL), the Disciple offers to lead the party to Naralex; he walks his
// `waypoint_path` (PATH_ID_NARALEX), pausing at three stops to summon ambushes and run the
// awakening ritual, healing himself and Sleeping attackers along the way.

/// The shared `waypoint_path` the escort walks. upstream: `PATH_ID_NARALEX`.
const PATH_ID_NARALEX: u32 = 3678;
/// The temporary escort faction (so the Disciple fights the ambush snakes). upstream:
/// `FACTION_ESCORT_N_NEUTRAL_ACTIVE`.
const FACTION_ESCORT_N_NEUTRAL_ACTIVE: u32 = 250;
/// The `npc_text` pages the gossip shows: the ready prompt vs the not-yet line. upstream:
/// `TEXT_ID_BEGIN` / `TEXT_ID_DISCIPLE`.
const TEXT_ID_BEGIN: u32 = 699;
const TEXT_ID_DISCIPLE: u32 = 698;
/// The begin-the-escort option, as a `gossip_texts` id resolved per session locale.
/// upstream: `GOSSIP_ITEM_BEGIN` (-3043000).
const GOSSIP_BEGIN: i32 = -3_043_000;

/// The Disciple's spells. upstream: `SPELL_MARK`/`SLEEP`/`POTION`/`CLEANSING`/`AWAKENING`/`SHAPESHIFT`.
const SPELL_MARK: u32 = 5232;
const SPELL_SLEEP: u32 = 1090;
const SPELL_POTION: u32 = 8141;
const SPELL_CLEANSING: u32 = 6270;
const SPELL_AWAKENING: u32 = 6271;
const SPELL_SHAPESHIFT: u32 = 8153;

/// Mutanus, whose appearance shifts the Disciple's combat yell. upstream: `NPC_MUTANUS`.
const NPC_MUTANUS: u32 = 3654;
/// The summoned ambushers. upstream: `NPC_DEVIATE_RAPTOR`/`VIPER`/`ADDER`/`MOCCASIN`/`NIGHTMARE_ECTOPLASM`.
const NPC_DEVIATE_RAPTOR: u32 = 3636;
const NPC_DEVIATE_VIPER: u32 = 5755;
const NPC_DEVIATE_ADDER: u32 = 5048;
const NPC_DEVIATE_MOCCASIN: u32 = 5762;
const NPC_NIGHTMARE_ECTOPLASM: u32 = 5763;

/// Disciple narration (`broadcast_text`). upstream: `SAY_*`.
const SAY_FIRST_CORNER: u32 = 1256;
const SAY_CIRCLE_BANISH: u32 = 1258;
/// The escort stop at the banish circle, where the Disciple channels Cleansing. upstream: the
/// `m_uiPoint == 30` case of `UpdateEscortAI` / `EnterEvadeMode`.
const CIRCLE_POINT: u32 = 30;
const SAY_PURIFIED: u32 = 1259;
const SAY_BEGIN_RITUAL: u32 = 1264;
const SAY_MUTANUS: u32 = 1276;
const SAY_NARALEX_AWAKE: u32 = 1271;
const SAY_AWAKE: u32 = 2101;
const SAY_NARALEX_THANKYOU: u32 = 1272;
const SAY_FAREWELL: u32 = 2103;
const SAY_AGGRO_1: u32 = 1273;
const SAY_AGGRO_2: u32 = 1277;
const SAY_AGGRO_3: u32 = 1274;
/// Naralex's ritual emotes (`broadcast_text`). upstream: `EMOTE_RITUAL_BEGIN`/etc.
const EMOTE_RITUAL_BEGIN: u32 = 1265;
const EMOTE_NARALEX_AWAKE: u32 = 1268;
const EMOTE_BREAK_THROUGH: u32 = 1269;
const EMOTE_VISION: u32 = 1270;
/// One-shot animation emotes. upstream: SharedDefines.h `EMOTE_ONESHOT_*`.
const EMOTE_ONESHOT_TALK: u32 = 1;
const EMOTE_ONESHOT_BOW: u32 = 2;
const EMOTE_ONESHOT_BEG: u32 = 20;
const EMOTE_ONESHOT_POINT: u32 = 25;

/// The two Deviate Raptors at the first corner. upstream: `raptorLocations`.
const RAPTOR_SPAWNS: [(f32, f32, f32); 2] = [
    (-67.447_79, 214.5348, -93.420_37),
    (-67.852_76, 203.7873, -93.573_28),
];
/// The three banish-circle ambush points (with facing). upstream: `circleLocations`.
const CIRCLE_SPAWNS: [(f32, f32, f32, f32); 3] = [
    (-50.1237, 274.7166, -92.7608, 3.0368),
    (-60.2538, 273.0981, -92.7608, 0.4014),
    (-57.5452, 280.2068, -92.7608, 5.0789),
];
/// The three Deviate Moccasins (first ritual wave). upstream: `moccasinLocations`.
const MOCCASIN_SPAWNS: [(f32, f32, f32); 3] = [
    (171.395_45, 213.766_05, -105.507_46),
    (156.722_29, 189.918_29, -107.489_95),
    (121.399_77, 166.317_46, -105.540_61),
];
/// The seven Nightmare Ectoplasms (second ritual wave). upstream: `ectoplasmLocations`.
const ECTOPLASM_SPAWNS: [(f32, f32, f32); 7] = [
    (162.067_05, 218.714_94, -105.3624),
    (115.554_89, 168.228_47, -105.686_55),
    (82.065_025, 280.377_23, -103.296_71),
    (144.843_05, 278.079_28, -104.574_45),
    (155.844_59, 186.688_17, -107.084_12),
    (145.353_56, 219.346, -102.985_72),
    (164.627_35, 274.123_35, -107.2978),
];
/// Where Mutanus the Devourer crashes the ritual. upstream: `mutanosLocations`.
const MUTANUS_POS: (f32, f32, f32) = (150.942_76, 262.797_15, -103.903_48);
/// The path Mutanus walks in on. upstream: `mutanosLocations[3]` (`1`).
const MUTANUS_PATH_ID: u32 = 1;

/// Combatants summoned this run despawn on death (`TEMPSPAWN_DEAD_DESPAWN`); the vipers despawn
/// out of combat after 20 s. upstream: the `SummonCreature` despawn modes.
const VIPER_DESPAWN_MS: u32 = 20_000;
/// `Reset`'s combat-timer seeds. upstream: `m_uiSleepTimer`/`m_uiPotionTimer`.
const SLEEP_SEED_MS: u32 = 5_000;
const POTION_SEED_MS: u32 = 5_000;
/// Heal threshold / cooldowns. upstream: `GetHealthPercent() < 80.0f`, the 45 s/30 s re-arms.
const POTION_HEAL_BELOW: f32 = 0.80;
const POTION_COOLDOWN_MS: u32 = 45_000;
const SLEEP_COOLDOWN_MS: u32 = 30_000;

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// The `asActiveObject`, `setRun` and `pathId` arguments of one ritual `SummonCreature`.
#[derive(Clone, Copy)]
struct SummonFlags {
    active: bool,
    run: bool,
    path_id: u32,
}

/// upstream: `npc_disciple_of_naralexAI` (an `npc_escortAI`).
pub struct DiscipleOfNaralexAi {
    /// Time to the next ritual step; 0 halts the machine (waiting on a wave to die). upstream:
    /// `m_uiEventTimer`.
    event_timer_ms: u32,
    /// Which escort stop is being run (0 / 12 / 30 / 70). upstream: `m_uiPoint`.
    point: u32,
    /// The step within the current stop. upstream: `m_uiSubeventPhase`.
    subevent_phase: u8,
    /// Living summoned ambushers; a wave is clear at 0. upstream: `m_uiSummonedAlive`.
    summoned_alive: u8,
    /// Whether the combat yell has fired (reset on evade). upstream: `m_bIsFirstHit`.
    first_hit: bool,
    /// Self-heal cooldown. upstream: `m_uiPotionTimer`.
    potion_ms: u32,
    /// Sleep cooldown. upstream: `m_uiSleepTimer`.
    sleep_ms: u32,
}

impl Default for DiscipleOfNaralexAi {
    fn default() -> Self {
        DiscipleOfNaralexAi {
            event_timer_ms: 0,
            point: 0,
            subevent_phase: 0,
            summoned_alive: 0,
            first_hit: false,
            potion_ms: POTION_SEED_MS,
            sleep_ms: SLEEP_SEED_MS,
        }
    }
}

impl DiscipleOfNaralexAi {
    /// Summons `entry` at `point` — an active object when `active`, running when `run`, and
    /// walking its own `creature_movement_template` path `path_id` (0 = its default) once it lands.
    /// It is not set on the Disciple: the wave walks in and fights whoever it meets. upstream:
    /// `SummonCreature(entry, x, y, z, o, spawn, despawn, asActiveObject, setRun, pathId)` +
    /// the `JustSummoned` count.
    fn summon(
        ctx: &mut ScriptCtx<'_>,
        entry: u32,
        point: (f32, f32, f32, f32),
        spawn: TempSpawn,
        flags: SummonFlags,
    ) {
        let summon = ctx.summon_at(entry, point, spawn, None, None);
        if flags.active {
            ctx.make_active_object(summon);
        }
        if flags.run {
            ctx.set_creature_walk(summon, false);
        }
        if flags.path_id != 0 {
            ctx.set_summon_default_path(summon, flags.path_id);
        }
    }

    /// Runs the current ritual step, mirroring upstream's `m_uiPoint`/`m_uiSubeventPhase` switch.
    /// Each step arms its own next timer (0 = stall until the wave it summoned dies, resumed from
    /// [`on_summon_died`](CreatureScript::on_summon_died)). upstream: `UpdateEscortAI`'s machine.
    fn run_phase(&mut self, ctx: &mut ScriptCtx<'_>) {
        match self.point {
            // First corner — two Deviate Raptors, resume once they are dead.
            12 => {
                if self.subevent_phase == 0 {
                    for (path_id, &(x, y, z)) in (1..).zip(&RAPTOR_SPAWNS) {
                        // upstream: `SummonCreature(…, 20000, true, true, pathId)` — active,
                        // running, on path 1 / 2.
                        Self::summon(
                            ctx,
                            NPC_DEVIATE_RAPTOR,
                            (x, y, z, 0.0),
                            TempSpawn::dead(),
                            SummonFlags {
                                active: true,
                                run: true,
                                path_id,
                            },
                        );
                    }
                    self.event_timer_ms = 0;
                    self.subevent_phase += 1;
                } else {
                    ctx.set_escort_paused(false);
                    self.event_timer_ms = 0;
                }
            }
            // Banish circle — cleanse, summon three vipers/adders, then purify and move on.
            30 => match self.subevent_phase {
                0 => {
                    ctx.broadcast_text(SAY_CIRCLE_BANISH, None);
                    let me = ctx.me();
                    ctx.cast(me, SPELL_CLEANSING);
                    self.event_timer_ms = 20_000;
                    self.subevent_phase += 1;
                }
                1 => {
                    for &(x, y, z, o) in &CIRCLE_SPAWNS {
                        let entry = if urand(0, 1) == 1 {
                            NPC_DEVIATE_ADDER
                        } else {
                            NPC_DEVIATE_VIPER
                        };
                        // upstream: `SummonCreature(…, TEMPSPAWN_TIMED_OOC_DESPAWN, 20000, true)`.
                        Self::summon(
                            ctx,
                            entry,
                            (x, y, z, o),
                            TempSpawn::timed_ooc(VIPER_DESPAWN_MS),
                            SummonFlags {
                                active: true,
                                run: false,
                                path_id: 0,
                            },
                        );
                    }
                    self.event_timer_ms = 0;
                    self.subevent_phase += 1;
                }
                2 => {
                    self.subevent_phase += 1;
                    self.event_timer_ms = 10_000;
                }
                _ => {
                    ctx.emote(EMOTE_ONESHOT_TALK);
                    ctx.broadcast_text(SAY_PURIFIED, None);
                    self.event_timer_ms = 0;
                    // upstream increments the point (not the sub-phase) so the special evade case
                    // no longer applies past the circle.
                    self.point += 1;
                    ctx.set_escort_paused(false);
                }
            },
            // Naralex's chamber — the awakening ritual, Mutanus, and the farewell.
            70 => self.run_ritual(ctx),
            _ => {}
        }
    }

    /// The chamber ritual (`m_uiPoint == 70`). Split out to keep [`run_phase`](Self::run_phase)
    /// readable; the sub-phase numbers match upstream's `case 70` switch.
    #[expect(clippy::too_many_lines)]
    fn run_ritual(&mut self, ctx: &mut ScriptCtx<'_>) {
        let naralex = ctx.map_select_guid(NPC_NARALEX);
        match self.subevent_phase {
            0 => {
                ctx.broadcast_text(SAY_BEGIN_RITUAL, None);
                ctx.emote(EMOTE_ONESHOT_BEG);
                ctx.set_combat_script(true);
                ctx.set_combat_movement(false);
                self.event_timer_ms = 5_000;
                self.subevent_phase += 1;
            }
            1 => {
                let me = ctx.me();
                ctx.cast(me, SPELL_AWAKENING);
                ctx.broadcast_text(EMOTE_RITUAL_BEGIN, None);
                self.event_timer_ms = 3_000;
                self.subevent_phase += 1;
            }
            2 => {
                for (path_id, &(x, y, z)) in (1..).zip(&MOCCASIN_SPAWNS) {
                    // upstream: `SummonCreature(…, 20000, false, false, pathId)` — not active,
                    // walking, on paths 1-3.
                    Self::summon(
                        ctx,
                        NPC_DEVIATE_MOCCASIN,
                        (x, y, z, 0.0),
                        TempSpawn::dead(),
                        SummonFlags {
                            active: false,
                            run: false,
                            path_id,
                        },
                    );
                }
                self.event_timer_ms = 5_000;
                self.subevent_phase += 1;
            }
            3 => {
                if let Some(naralex) = naralex {
                    ctx.broadcast_text_by(naralex, EMOTE_NARALEX_AWAKE, None);
                }
                self.event_timer_ms = 0;
                self.subevent_phase += 1;
            }
            4 => {
                for (path_id, &(x, y, z)) in (1..).zip(&ECTOPLASM_SPAWNS) {
                    // upstream: `SummonCreature(…, 20000, true, false, pathId)` — active, walking,
                    // on paths 1-7.
                    Self::summon(
                        ctx,
                        NPC_NIGHTMARE_ECTOPLASM,
                        (x, y, z, 0.0),
                        TempSpawn::dead(),
                        SummonFlags {
                            active: true,
                            run: false,
                            path_id,
                        },
                    );
                }
                self.event_timer_ms = 20_000;
                self.subevent_phase += 1;
            }
            5 => {
                if let Some(naralex) = naralex {
                    ctx.broadcast_text_by(naralex, EMOTE_BREAK_THROUGH, None);
                }
                self.event_timer_ms = 0;
                self.subevent_phase += 1;
            }
            6 => {
                if let Some(naralex) = naralex {
                    ctx.broadcast_text_by(naralex, EMOTE_VISION, None);
                }
                // upstream: `SummonCreature(NPC_MUTANUS, …, 20000, true, false, pathId)` — active.
                Self::summon(
                    ctx,
                    NPC_MUTANUS,
                    (MUTANUS_POS.0, MUTANUS_POS.1, MUTANUS_POS.2, 0.0),
                    TempSpawn::dead(),
                    SummonFlags {
                        active: true,
                        run: false,
                        path_id: MUTANUS_PATH_ID,
                    },
                );
                self.event_timer_ms = 0;
                self.subevent_phase += 1;
            }
            7 => {
                if let Some(naralex) = naralex {
                    ctx.set_creature_stand_state(naralex, 0);
                    ctx.broadcast_text_by(naralex, SAY_NARALEX_AWAKE, None);
                }
                ctx.map_set_data(TYPE_DISCIPLE, ENCOUNTER_DONE);
                self.event_timer_ms = 5_000;
                self.subevent_phase += 1;
            }
            8 => {
                // upstream also interrupts/removes the Awakening channel here (cosmetic visual).
                ctx.emote(EMOTE_ONESHOT_POINT);
                ctx.broadcast_text(SAY_AWAKE, None);
                self.event_timer_ms = 1_000;
                self.subevent_phase += 1;
            }
            9 => {
                if let Some(naralex) = naralex {
                    ctx.creature_emote(naralex, EMOTE_ONESHOT_BOW);
                    ctx.broadcast_text_by(naralex, SAY_NARALEX_THANKYOU, None);
                }
                self.event_timer_ms = 7_000;
                self.subevent_phase += 1;
            }
            10 => {
                if let Some(naralex) = naralex {
                    ctx.creature_emote(naralex, EMOTE_ONESHOT_TALK);
                    ctx.broadcast_text_by(naralex, SAY_FAREWELL, None);
                }
                self.event_timer_ms = 3_000;
                self.subevent_phase += 1;
            }
            11 => {
                if let Some(naralex) = naralex {
                    ctx.creature_cast(naralex, naralex, SPELL_SHAPESHIFT);
                }
                let me = ctx.me();
                ctx.cast(me, SPELL_SHAPESHIFT);
                self.event_timer_ms = 8_000;
                self.subevent_phase += 1;
            }
            12 => {
                // Resume out of the room, hovering and running, with Naralex hovering after him at
                // a run, then advance to the despawn step. Upstream omits the increment here, so its
                // step 12 re-runs every 30 s and step 13 never does; fixed here, see
                // UPSTREAM_BUGS.md (The Naralex outro never reaches its despawn step).
                // upstream: `SetEscortPaused(false)` + `SetLevitate(true)` + `SetHover(true)` +
                // `SetRun()`, then `pNaralex->SetLevitate(true)` + `SetHover(true)` +
                // `SetWalk(false)` + `MoveFollow(m_creature, 5.0f, 0)`.
                ctx.set_escort_paused(false);
                let me = ctx.me();
                ctx.set_levitate(true);
                ctx.set_summon_hover(me, true);
                ctx.set_escort_run(true);
                if let Some(naralex) = naralex {
                    ctx.set_creature_levitate(naralex, true);
                    ctx.set_summon_hover(naralex, true);
                    ctx.set_creature_walk(naralex, false);
                    ctx.creature_follow_at(naralex, me, 5.0, 0.0);
                }
                self.event_timer_ms = 30_000;
                self.subevent_phase += 1;
            }
            _ => {
                // Despawn the Disciple and Naralex, then sweep every remaining tracked spawn off
                // the map. upstream: case 13 — `ForcedDespawn(1000)` ×2 + `m_instance->DespawnAll()`.
                if let Some(naralex) = naralex {
                    ctx.despawn_creature_after(naralex, 1_000);
                }
                ctx.despawn_after(1_000);
                ctx.map_set_data(DATA_DESPAWN_ALL, 0);
            }
        }
    }
}

impl CreatureScript for DiscipleOfNaralexAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — combat timers always reset; the event counters survive mid-escort.
        self.sleep_ms = SLEEP_SEED_MS;
        self.potion_ms = POTION_SEED_MS;
        self.first_hit = false;
        if !ctx.is_escorting() {
            self.event_timer_ms = 0;
            self.point = 0;
            self.subevent_phase = 0;
            self.summoned_alive = 0;
            // A respawn fails an armed or running event so the instance can re-arm it (its
            // `set_data` flips FAIL straight back to SPECIAL while the four lords stay DONE) — the
            // gossip "begin" option returns once the Disciple stands again after a death or an
            // abandoned escort. The engine funnels respawn and out-of-escort evade through this
            // same reset; an out-of-escort evade writing FAIL is state-equivalent upstream.
            // Upstream's `JustRespawned` also runs at the very first spawn (`AIM_Initialize`) and
            // writes FAIL from map load, which leaves `SetData`'s NOT_STARTED-gated SAY_INTRO dead
            // code. That is an upstream bug, fixed here: an event never started stays NOT_STARTED,
            // so the four lords' deaths still play the one-time call. See `UPSTREAM_BUGS.md` (The
            // Disciple of Naralex never calls the party to the ritual).
            // upstream: `npc_disciple_of_naralexAI::JustRespawned`.
            if !matches!(
                ctx.map_get_data(TYPE_DISCIPLE),
                ENCOUNTER_DONE | ENCOUNTER_NOT_STARTED
            ) {
                ctx.map_set_data(TYPE_DISCIPLE, ENCOUNTER_FAIL);
            }
        }
    }

    fn evade_override(&mut self, ctx: &mut ScriptCtx<'_>) -> bool {
        // At the banish circle he keeps his cleansing channel going and holds his ground: only a
        // combat stop, a reset, and back to walking. Elsewhere the escort's own evade runs.
        // upstream: `EnterEvadeMode` — the `m_uiPoint == 30` arm (`SetLootRecipient(nullptr)`,
        // `CombatStop(false)`, `MovementExpired(true)`, `Reset()`, `SetWalk(true)`).
        if self.point != CIRCLE_POINT {
            return false;
        }
        ctx.stop_combat();
        self.reset(ctx);
        ctx.set_walk(true);
        true
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: the `if (creature->isQuestGiver()) PrepareQuestMenu(...)` this hello opens with.
        if ctx.is_questgiver() {
            ctx.prepare_quest_menu(player);
        }
        // upstream: GossipHello — buff the player, then show the begin prompt once the lords are down.
        ctx.cast(player, SPELL_MARK);
        if ctx.map_get_data(TYPE_DISCIPLE) == ENCOUNTER_SPECIAL {
            ctx.send_gossip_menu_ids(
                player,
                TEXT_ID_BEGIN,
                &[GossipRowId::new(
                    gossip_icon::CHAT,
                    GOSSIP_BEGIN,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
        } else {
            ctx.send_gossip_menu(player, TEXT_ID_DISCIPLE, &[]);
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
        // upstream: GossipSelect_npc_disciple_of_naralex — start the escort, turn escort-neutral,
        // and mark it in progress.
        if action == gossip_action::INFO_DEF + 1 {
            ctx.start_escort_path(Some(player), 0, PATH_ID_NARALEX);
            let me = ctx.me();
            ctx.set_creature_faction_temporary(
                me,
                FACTION_ESCORT_N_NEUTRAL_ACTIVE,
                TEMPFACTION_RESTORE_RESPAWN,
            );
            ctx.map_set_data(TYPE_DISCIPLE, ENCOUNTER_IN_PROGRESS);
            ctx.close_gossip(player);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: AttackedBy — the first hit triggers one combat yell.
        if self.first_hit {
            return;
        }
        self.first_hit = true;
        let line = if ctx.unit_entry(who) == NPC_MUTANUS {
            SAY_MUTANUS
        } else if self.point >= 30 {
            SAY_AGGRO_3
        } else if urand(0, 99) < 90 {
            SAY_AGGRO_1
        } else {
            SAY_AGGRO_2
        };
        ctx.broadcast_text(line, Some(who));
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — park at the three event stops.
        match point_id {
            12 => {
                ctx.broadcast_text(SAY_FIRST_CORNER, None);
                self.subevent_phase = 0;
                self.event_timer_ms = 2_000;
                self.point = 12;
                ctx.set_escort_paused(true);
            }
            30 => {
                self.subevent_phase = 0;
                self.event_timer_ms = 1_000;
                self.point = 30;
                ctx.set_escort_paused(true);
            }
            70 => {
                self.event_timer_ms = 1_000;
                self.subevent_phase = 0;
                self.point = 70;
                ctx.set_escort_paused(true);
            }
            _ => {}
        }
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: JustSummoned — count the ambusher.
        self.summoned_alive += 1;
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: SummonedCreatureJustDied — a cleared wave resumes a stalled step.
        if self.summoned_alive == 0 {
            return;
        }
        self.summoned_alive -= 1;
        if self.summoned_alive == 0 && self.event_timer_ms == 0 {
            self.event_timer_ms = 2_000;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The ritual machine. upstream: the `m_uiEventTimer` block.
        if self.event_timer_ms != 0 {
            if self.event_timer_ms <= diff {
                self.run_phase(ctx);
            } else {
                self.event_timer_ms -= diff;
            }
        }
        // Self-heal under 80%. upstream: the potion block.
        if self.potion_ms < diff {
            if ctx.health_pct() < POTION_HEAL_BELOW {
                let me = ctx.me();
                if ctx.cast(me, SPELL_POTION) {
                    self.potion_ms = POTION_COOLDOWN_MS;
                }
            } else {
                self.potion_ms = POTION_SEED_MS;
            }
        } else {
            self.potion_ms -= diff;
        }
        // Sleep a random attacker. upstream: the sleep block (gated on having a victim).
        if ctx.victim().is_none() {
            return;
        }
        if self.sleep_ms < diff {
            if let Some(target) = ctx.random_attacker()
                && ctx.cast(target, SPELL_SLEEP)
            {
                self.sleep_ms = SLEEP_COOLDOWN_MS;
            }
        } else {
            self.sleep_ms -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, MapEffect,
        MapScript,
    };

    use super::{
        DATA_DESPAWN_ALL, InstanceWailingCaverns, NPC_DISCIPLE, SAY_INTRO, TYPE_ANACONDRA,
        TYPE_COBRAHN, TYPE_DISCIPLE, TYPE_PYTHAS, TYPE_SERPENTIS,
    };

    /// A throwaway spawn position (the spawn tracking ignores where creatures stand).
    fn origin() -> Position {
        Position {
            map: 43,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// Kills the four serpent lords in order, returning the instance.
    fn kill_four_lords() -> InstanceWailingCaverns {
        let mut instance = InstanceWailingCaverns::default();
        instance.set_data(TYPE_ANACONDRA, ENCOUNTER_DONE);
        instance.set_data(TYPE_COBRAHN, ENCOUNTER_DONE);
        instance.set_data(TYPE_PYTHAS, ENCOUNTER_DONE);
        instance.set_data(TYPE_SERPENTIS, ENCOUNTER_DONE);
        instance
    }

    #[test]
    fn the_fourth_lords_death_calls_the_disciple_and_arms_the_escort() {
        // Arrange / Act
        let mut instance = kill_four_lords();

        // Assert: the Disciple calls the raid in and his escort slot is armed.
        assert_eq!(
            instance.take_effects(),
            vec![MapEffect::MonsterBroadcastText {
                entry: NPC_DISCIPLE,
                text_id: SAY_INTRO,
            }]
        );
        assert_eq!(instance.get_data(TYPE_DISCIPLE), ENCOUNTER_SPECIAL);
    }

    #[test]
    fn three_dead_lords_do_not_arm_the_escort() {
        // Arrange / Act: only three of the four lords are down.
        let mut instance = InstanceWailingCaverns::default();
        instance.set_data(TYPE_ANACONDRA, ENCOUNTER_DONE);
        instance.set_data(TYPE_COBRAHN, ENCOUNTER_DONE);
        instance.set_data(TYPE_PYTHAS, ENCOUNTER_DONE);

        // Assert
        assert!(
            instance.take_effects().is_empty(),
            "the call waits on Serpentis"
        );
        assert_eq!(instance.get_data(TYPE_DISCIPLE), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn a_failed_escort_rearms_silently_on_a_retry() {
        // Arrange: the escort armed once (consuming the intro), then failed.
        let mut instance = kill_four_lords();
        let _ = instance.take_effects();
        instance.set_data(TYPE_DISCIPLE, ENCOUNTER_FAIL);

        // Act: re-reporting a lord's death (the four are still down) re-arms the escort.
        instance.set_data(TYPE_SERPENTIS, ENCOUNTER_DONE);

        // Assert: armed again, but the intro is not repeated.
        assert_eq!(instance.get_data(TYPE_DISCIPLE), ENCOUNTER_SPECIAL);
        assert!(
            instance.take_effects().is_empty(),
            "the intro call only plays the first time"
        );
    }

    #[test]
    fn a_failed_slot_arms_the_escort_silently() {
        // Arrange: the slot holds FAIL when the last lord falls. The instance replays the intro
        // only from NOT_STARTED. (Upstream reaches this at map load, when the Disciple's first
        // `JustRespawned` writes FAIL; that is fixed in his AI, see
        // `the_disciples_first_spawn_leaves_the_event_not_started`.)
        let mut instance = InstanceWailingCaverns::default();
        instance.set_data(TYPE_DISCIPLE, ENCOUNTER_FAIL);

        // Act: the four lords die.
        instance.set_data(TYPE_ANACONDRA, ENCOUNTER_DONE);
        instance.set_data(TYPE_COBRAHN, ENCOUNTER_DONE);
        instance.set_data(TYPE_PYTHAS, ENCOUNTER_DONE);
        instance.set_data(TYPE_SERPENTIS, ENCOUNTER_DONE);

        // Assert: the escort arms, with no intro broadcast queued.
        assert_eq!(instance.get_data(TYPE_DISCIPLE), ENCOUNTER_SPECIAL);
        assert!(
            instance.take_effects().is_empty(),
            "a FAIL slot does not replay SAY_INTRO"
        );
    }

    #[test]
    fn despawn_all_sweeps_every_tracked_spawn() {
        // Arrange: two world creatures (one seen twice — a respawn must not double-track) and a
        // player pet (the client-controlled exclusion).
        let mut instance = InstanceWailingCaverns::default();
        let lord = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 3671, 1);
        let adder = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 5048, 2);
        let pet = ObjectGuid::from_high_entry_counter(HighGuid::Pet, 1863, 3);
        instance.on_creature_create(3671, lord, origin());
        instance.on_creature_create(5048, adder, origin());
        instance.on_creature_create(5048, adder, origin());
        instance.on_creature_create(1863, pet, origin());

        // Act: the ritual's case-13 relay fires the sweep.
        instance.set_data(DATA_DESPAWN_ALL, 0);

        // Assert: one delayed despawn per tracked spawn, pets excluded.
        assert_eq!(
            instance.take_effects(),
            vec![
                MapEffect::DespawnCreatureAfter {
                    guid: lord,
                    delay_ms: 1_000,
                },
                MapEffect::DespawnCreatureAfter {
                    guid: adder,
                    delay_ms: 1_000,
                },
            ]
        );
    }
}

#[cfg(test)]
mod disciple_summon_tests {
    use world_core::scripts::{ENCOUNTER_FAIL, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL};
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        DiscipleOfNaralexAi, InstanceWailingCaverns, NPC_DEVIATE_ADDER, NPC_DEVIATE_MOCCASIN,
        NPC_DEVIATE_RAPTOR, NPC_DEVIATE_VIPER, NPC_DISCIPLE, NPC_MUTANUS, NPC_NIGHTMARE_ECTOPLASM,
        TYPE_DISCIPLE,
    };

    /// The despawn regimes the Disciple's ritual step at escort stop `point`, sub-step `phase`
    /// summoned `entries` under.
    fn summoned_at(point: u32, phase: u8, entries: &[u32]) -> Vec<TempSpawn> {
        let mut map = ScriptHarness::new();
        let mut ai = DiscipleOfNaralexAi {
            point,
            subevent_phase: phase,
            ..DiscipleOfNaralexAi::default()
        };
        let disciple = map.spawn_creature(NPC_DISCIPLE, |_| {});
        ai.run_phase(&mut map.ctx(disciple));
        map.summon_requests()
            .into_iter()
            .filter(|summon| entries.contains(&summon.entry))
            .map(|summon| summon.spawn)
            .collect()
    }

    /// The ritual's flight out of the room (step 12 at the last stop) advances to the despawn step,
    /// so the outro ends with the Disciple, Naralex and the instance's spawns despawning. Upstream's
    /// step 12 has no `++m_uiSubeventPhase`, so it re-runs every 30 s and step 13 (the despawns and
    /// `DespawnAll`) never runs. Fixed here, see `UPSTREAM_BUGS.md` (The Naralex outro never reaches
    /// its despawn step).
    /// upstream: `wailing_cavernsScripts.cpp` `UpdateEscortAI` (point 70, cases 12 and 13)
    #[tokio::test]
    async fn the_flight_out_advances_to_the_despawn_step() {
        // Arrange: at the last stop, about to run step 12.
        let mut map = ScriptHarness::new();
        let mut ai = DiscipleOfNaralexAi {
            point: 70,
            subevent_phase: 12,
            ..DiscipleOfNaralexAi::default()
        };
        let disciple = map.spawn_creature(NPC_DISCIPLE, |_| {});

        // Act
        ai.run_phase(&mut map.ctx(disciple));

        // Assert
        assert_eq!(
            ai.subevent_phase, 13,
            "step 12 hands over to the despawn step"
        );
    }

    /// The first corner's Deviate Raptors stand until killed: the escort waits on their deaths, so a
    /// raptor that leaves combat must not vanish uncounted.
    /// upstream: `wailing_cavernsScripts.cpp` `UpdateEscortAI` — `SummonCreature(…,
    /// TEMPSPAWN_DEAD_DESPAWN, …)`.
    #[tokio::test]
    async fn the_first_corner_raptors_stand_until_killed() {
        let raptors = summoned_at(12, 0, &[NPC_DEVIATE_RAPTOR]);
        assert_eq!(raptors, vec![TempSpawn::dead(); raptors.len().max(1)]);
    }

    /// Whether each creature of `entries` the ritual step at `point`/`phase` summoned is an active
    /// object.
    fn summoned_active(point: u32, phase: u8, entries: &[u32]) -> Vec<bool> {
        let mut map = ScriptHarness::new();
        let mut ai = DiscipleOfNaralexAi {
            point,
            subevent_phase: phase,
            ..DiscipleOfNaralexAi::default()
        };
        let disciple = map.spawn_creature(NPC_DISCIPLE, |_| {});
        ai.run_phase(&mut map.ctx(disciple));
        let guids: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|summon| entries.contains(&summon.entry))
            .map(|summon| summon.guid)
            .collect();
        guids
            .into_iter()
            .map(|guid| map.is_active_object(guid))
            .collect()
    }

    /// The raptors, the circle's serpents and Mutanus are summoned as active objects; the ritual's
    /// first Moccasins are not. upstream: `wailing_cavernsScripts.cpp` `UpdateEscortAI` — the
    /// `asActiveObject` argument of each `SummonCreature`.
    #[tokio::test]
    async fn the_ritual_summons_are_active_where_upstream_makes_them_so() {
        let raptors = summoned_active(12, 0, &[NPC_DEVIATE_RAPTOR]);
        assert!(!raptors.is_empty() && raptors.iter().all(|&a| a));
        let serpents = summoned_active(30, 1, &[NPC_DEVIATE_ADDER, NPC_DEVIATE_VIPER]);
        assert!(!serpents.is_empty() && serpents.iter().all(|&a| a));
        let moccasins = summoned_active(70, 2, &[NPC_DEVIATE_MOCCASIN]);
        assert!(!moccasins.is_empty() && moccasins.iter().all(|&a| !a));
        assert_eq!(summoned_active(70, 6, &[NPC_MUTANUS]), vec![true]);
    }

    /// `(attack, runs, default path)` for each creature of `entries` the ritual step at
    /// `point`/`phase` summoned.
    fn summoned_movement(
        point: u32,
        phase: u8,
        entries: &[u32],
    ) -> Vec<(Option<shared::ObjectGuid>, bool, Option<u32>)> {
        let mut map = ScriptHarness::new();
        let mut ai = DiscipleOfNaralexAi {
            point,
            subevent_phase: phase,
            ..DiscipleOfNaralexAi::default()
        };
        let disciple = map.spawn_creature(NPC_DISCIPLE, |_| {});
        ai.run_phase(&mut map.ctx(disciple));
        let requests: Vec<_> = map
            .summon_requests()
            .into_iter()
            .filter(|summon| entries.contains(&summon.entry))
            .collect();
        requests
            .into_iter()
            .map(|r| {
                (
                    r.attack,
                    map.summon_runs(r.guid),
                    map.summon_default_path(r.guid),
                )
            })
            .collect()
    }

    /// The ritual's waves are not set on the Disciple: each walks its own default path in (the
    /// raptors running), and the circle's serpents just appear. upstream:
    /// `wailing_cavernsScripts.cpp` `UpdateEscortAI` — `SummonCreature(entry, …, asActiveObject,
    /// setRun, pathId)` with no `AttackStart`.
    #[tokio::test]
    async fn the_ritual_waves_walk_their_own_paths_in() {
        assert_eq!(
            summoned_movement(12, 0, &[NPC_DEVIATE_RAPTOR]),
            vec![(None, true, Some(1)), (None, true, Some(2))]
        );
        let serpents = summoned_movement(30, 1, &[NPC_DEVIATE_ADDER, NPC_DEVIATE_VIPER]);
        assert!(!serpents.is_empty() && serpents.iter().all(|&m| m == (None, false, None)));
        assert_eq!(
            summoned_movement(70, 2, &[NPC_DEVIATE_MOCCASIN]),
            vec![
                (None, false, Some(1)),
                (None, false, Some(2)),
                (None, false, Some(3))
            ]
        );
        let ectoplasms = summoned_movement(70, 4, &[NPC_NIGHTMARE_ECTOPLASM]);
        assert_eq!(
            ectoplasms.iter().map(|m| m.2).collect::<Vec<_>>(),
            (1..=7).map(Some).collect::<Vec<_>>()
        );
        assert!(ectoplasms.iter().all(|m| m.0.is_none() && !m.1));
        assert_eq!(
            summoned_movement(70, 6, &[NPC_MUTANUS]),
            vec![(None, false, Some(1))]
        );
    }

    /// At the banish circle the Disciple's evade keeps him where he stands, channelling: no run
    /// home, only a combat stop, a reset, and a walk. Anywhere else the normal evade runs.
    /// upstream: `wailing_cavernsScripts.cpp` `npc_disciple_of_naralexAI::EnterEvadeMode` — the
    /// `m_uiPoint == 30` arm (`CombatStop(false)`, `MovementExpired(true)`, `Reset()`,
    /// `SetWalk(true)`).
    #[tokio::test]
    async fn at_the_circle_the_disciple_evades_in_place() {
        // Arrange — the Disciple at the circle, running, fighting a serpent.
        let mut map = ScriptHarness::new();
        let foe = map.spawn_creature(NPC_DEVIATE_VIPER, |c| c.faction = 14);
        let disciple = map.spawn_creature(NPC_DISCIPLE, |_| {});
        map.attach_script(
            disciple,
            Box::new(DiscipleOfNaralexAi {
                point: 30,
                ..DiscipleOfNaralexAi::default()
            }),
        );
        map.ctx(disciple).set_walk(false);
        map.engage(disciple, foe);

        // Act
        map.evade(disciple);

        // Assert — out of combat, walking, and not running home.
        assert_eq!(map.victim(disciple), None);
        assert!(!map.runs_by_default(disciple));
        assert_ne!(
            map.motion_kind(disciple),
            Some(world_core::motion::motion_master::GeneratorKind::Home)
        );
    }

    /// The Disciple's fly-out levitates him as well as hovering him. upstream:
    /// `wailing_cavernsScripts.cpp` `UpdateEscortAI` case 70 sub-phase 12 —
    /// `m_creature->SetLevitate(true)` + `SetHover(true)` (and the same for Naralex).
    #[tokio::test]
    async fn the_disciple_levitates_for_the_fly_out() {
        // Arrange
        let mut map = ScriptHarness::new();
        let mut ai = DiscipleOfNaralexAi {
            point: 70,
            subevent_phase: 12,
            ..DiscipleOfNaralexAi::default()
        };
        let disciple = map.spawn_creature(NPC_DISCIPLE, |_| {});

        // Act
        ai.run_phase(&mut map.ctx(disciple));

        // Assert
        let creature = map.creature(disciple).expect("the Disciple stands");
        assert!(creature.levitating && creature.hover);
    }

    /// Mutanus the Devourer stands until killed. upstream: `SummonCreature(NPC_MUTANUS, …,
    /// TEMPSPAWN_DEAD_DESPAWN, …)`.
    #[tokio::test]
    async fn mutanus_stands_until_killed() {
        let mutanus = summoned_at(70, 6, &[NPC_MUTANUS]);
        assert_eq!(mutanus, vec![TempSpawn::dead()]);
    }

    /// The Disciple's first spawn leaves an untouched event alone, so the four lords' deaths still
    /// play his one-time call to the ritual. Upstream's `JustRespawned` runs at the first spawn too
    /// and writes FAIL from map load, which makes that call dead code — an upstream bug fixed here
    /// (`UPSTREAM_BUGS.md` (The Disciple of Naralex never calls the party to the ritual)).
    #[tokio::test]
    async fn the_disciples_first_spawn_leaves_the_event_not_started() {
        // Arrange / Act — the Disciple spawns into a fresh instance (his reset runs).
        let mut map =
            ScriptHarness::new().with_map_script(Box::<InstanceWailingCaverns>::default());
        map.spawn_scripted(NPC_DISCIPLE, Box::<DiscipleOfNaralexAi>::default(), |_| {});

        // Assert
        assert_eq!(map.map_data(TYPE_DISCIPLE), ENCOUNTER_NOT_STARTED);
    }

    /// A respawn after the escort was armed still fails it, so the gossip re-arms it (silently).
    /// upstream: `npc_disciple_of_naralexAI::JustRespawned` — `SetData(TYPE_DISCIPLE, FAIL)` when
    /// not DONE.
    #[tokio::test]
    async fn a_respawn_after_the_escort_armed_fails_it() {
        // Arrange — the escort is armed.
        let mut map =
            ScriptHarness::new().with_map_script(Box::<InstanceWailingCaverns>::default());
        let disciple =
            map.spawn_scripted(NPC_DISCIPLE, Box::<DiscipleOfNaralexAi>::default(), |_| {});
        map.ctx(disciple)
            .map_set_data(TYPE_DISCIPLE, ENCOUNTER_SPECIAL);

        // Act — he resets out of an escort (a respawn).
        map.dispatch(disciple, |script, ctx| script.reset(ctx));

        // Assert
        assert_eq!(map.map_data(TYPE_DISCIPLE), ENCOUNTER_FAIL);
    }

    /// The banish circle's vipers and adders despawn 20 s out of combat. upstream:
    /// `SummonCreature(urand(0, 1) ? NPC_DEVIATE_ADDER : NPC_DEVIATE_VIPER, …,
    /// TEMPSPAWN_TIMED_OOC_DESPAWN, 20000)`.
    #[tokio::test]
    async fn the_circle_vipers_despawn_twenty_seconds_out_of_combat() {
        let vipers = summoned_at(30, 1, &[NPC_DEVIATE_VIPER, NPC_DEVIATE_ADDER]);
        assert!(!vipers.is_empty());
        assert!(
            vipers
                .iter()
                .all(|&spawn| spawn == TempSpawn::timed_ooc(20_000))
        );
    }
}
