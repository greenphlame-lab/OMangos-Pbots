//! Scarlet Monastery instance script (map 189). The instance-side door + trigger behaviour:
//!
//! - the **Whitemane door** swings open when the Mograine & Whitemane fight starts; on a wipe
//!   (FAIL) the instance itself runs the upstream despawn matrix — forcing the still-living
//!   boss(es) off the map and, in the cases that re-arm the chamber, reopening the door and
//!   resetting the slot;
//! - the **Chapel door** opens for the Corrupted Ashbringer event (and pre-opens if a player zones
//!   into an instance where it is already underway);
//! - **Vorrel** speaks the moment Interrogator Vishas dies.
//!
//! The **Corrupted Ashbringer** cathedral event is ported end to end: a living, non-GM player
//! carrying the blade (item 22691) across the Cathedral entrance (areatrigger 4089,
//! [`CathedralEntrance`]) raises the instance's `TYPE_ASHBRINGER_EVENT` slot — the chapel door
//! swings, an out-of-combat Whitemane despawns, the tracked cathedral scarlets (and Mograine) turn
//! friendly (faction 35, respawns included), and Mograine yells his welcome. The blade's periodic
//! AB Effect 000 (28441) landing on the now-friendly Mograine then plays his confession scene
//! (stand, face the wielder, the "you hold my father's blade" line, kneel, and the Highlord
//! Mograine ghost summon — `dbscripts_on_relay` 9001, replayed natively in [`MograineAi`] because
//! the relay verb cannot carry the wielder as its target) and marks the event DONE.
//!
//! Also ports the standalone wing bosses **Arcanist Doan** ([`ArcanistDoanAi`], Library) and
//! **Herod** ([`HerodAi`], Armory — with the death wave of twenty Scarlet Trainees, each charging
//! the corridor on its `script_waypoint` path via [`ScarletTraineeAi`]).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/scarlet_monastery/`
//! [`instance_scarlet_monastery`], [`boss_arcanist_doan`], [`boss_herod`].

use std::collections::HashSet;

use rand::Rng;
use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS,
    ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, MapEffect, MapScript, POINT_MOTION_TYPE,
};
use world_core::world::{EscortStart, EventCtx, RangeModeType, ScriptCtx, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// The Mograine & Whitemane (Cathedral) encounter slot. upstream: `TYPE_MOGRAINE_AND_WHITE_EVENT`.
pub const TYPE_MOGRAINE_AND_WHITE_EVENT: u32 = 1;
/// The Corrupted Ashbringer cathedral-event slot. upstream: `TYPE_ASHBRINGER_EVENT`.
pub const TYPE_ASHBRINGER_EVENT: u32 = 2;

/// The door to the Cathedral boss chamber (Mograine & Whitemane). upstream: `GO_WHITEMANE_DOOR`.
const GO_WHITEMANE_DOOR: u32 = 104_600;
/// The chapel door opened by the Ashbringer event. upstream: `GO_CHAPEL_DOOR`.
const GO_CHAPEL_DOOR: u32 = 104_591;

/// Interrogator Vishas, whose death prompts Vorrel. upstream: `NPC_INTERROGATOR_VISHAS`.
const NPC_INTERROGATOR_VISHAS: u32 = 3983;
/// Vorrel Sengutz, the prisoner who reacts to Vishas's death. upstream: `NPC_VORREL`.
const NPC_VORREL: u32 = 3981;
/// Vorrel's line on Vishas's death ("The bastard got what he deserved."). upstream:
/// `SAY_TRIGGER_VORREL`.
const SAY_TRIGGER_VORREL: i32 = -1_189_015;

/// Scarlet Commander Mograine — the Cathedral fake-death/resurrection boss. upstream: `NPC_MOGRAINE`.
const NPC_MOGRAINE: u32 = 3976;
/// High Inquisitor Whitemane — resurrects Mograine. upstream: `NPC_WHITEMANE`.
const NPC_WHITEMANE: u32 = 3977;

/// The forced respawn a wipe puts on the surviving Cathedral boss(es) so the raid can re-pull,
/// instead of their 12h DB clock. upstream: `SetRespawnDelay(30, true)`.
const WIPE_RESPAWN_SECS: u32 = 30;

/// Corrupted Ashbringer — carrying it across the Cathedral entrance starts the event. upstream:
/// `ITEM_CORRUPTED_ASHRBRINGER` (sic).
const ITEM_CORRUPTED_ASHBRINGER: u32 = 22_691;
/// Mograine's welcome as the wielder crosses the entrance ("Bow down! Kneel before the
/// Ashbringer!…"). upstream: `SAY_ASHBRINGER_ENTRANCE`.
const SAY_ASHBRINGER_ENTRANCE: i32 = -1_189_036;
/// The friendly faction the cathedral scarlets swap to for the wielder. upstream: the
/// `setFaction(35)` calls.
const FACTION_FRIENDLY: u32 = 35;
/// The cathedral scarlets tracked for the Ashbringer friendly swap — Sorcerer, Myrmidon, Defender,
/// Chaplain, Wizard, Centurion, Champion, Abbot, Monk, Fairbanks (Mograine joins the set through
/// his own `on_creature_create` arm). upstream: the `OnCreatureCreate` entries feeding
/// `m_sAshbringerFriendlyGuids` (`NPC_SORCERER`…`NPC_FAIRBANKS`).
const ASHBRINGER_FRIENDLY_ENTRIES: [u32; 10] = [
    4_294, 4_295, 4_298, 4_299, 4_300, 4_301, 4_302, 4_303, 4_540, 4_542,
];

/// upstream: `instance_scarlet_monastery` (`InstanceData` for map 189).
#[derive(Default)]
pub struct InstanceScarletMonastery {
    /// Mograine & Whitemane slot state. upstream: `m_auiEncounter[0]`.
    mograine_whitemane: u32,
    /// Ashbringer-event slot state. upstream: `m_auiEncounter[1]`.
    ashbringer: u32,
    /// The two Cathedral bosses, for the resurrection cross-actor lookups. upstream:
    /// `m_npcEntryGuidStore[NPC_MOGRAINE / NPC_WHITEMANE]`.
    mograine: Option<ObjectGuid>,
    whitemane: Option<ObjectGuid>,
    /// The cathedral scarlets (plus Mograine) to turn friendly for the Ashbringer event. upstream:
    /// `m_sAshbringerFriendlyGuids`.
    ashbringer_friendly: HashSet<ObjectGuid>,
    /// Which tracked actors are currently fighting — the pure script's stand-in for the C++'s live
    /// `IsInCombat()` reads, maintained from the enter-combat/evade/death hooks (an embattled
    /// scarlet keeps its faction; an embattled Whitemane is not despawned). upstream: the
    /// `!IsInCombat()` gates in `SetData`/`OnCreatureRespawn`.
    in_combat: HashSet<ObjectGuid>,
    /// Whether Whitemane lies dead — her Ashbringer despawn is alive-gated (a corpse is left
    /// alone), and the FAIL despawn matrix branches on her liveness. upstream: the
    /// `pWhitemane->IsAlive()` gates.
    whitemane_dead: bool,
    /// Whether Mograine lies dead — the FAIL despawn matrix branches on his liveness (his combat
    /// feign is not a real death, matching the C++ `IsAlive()` staying `true` under death
    /// prevention). upstream: the `pMograine->IsAlive()` gates.
    mograine_dead: bool,
    /// Door/text effects queued for the map to apply. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl MapScript for InstanceScarletMonastery {
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_MOGRAINE_AND_WHITE_EVENT => {
                match value {
                    // upstream: the fight starting opens the Whitemane door.
                    ENCOUNTER_IN_PROGRESS => {
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR));
                        self.mograine_whitemane = value;
                    }
                    // upstream: instance_scarlet_monastery.cpp
                    // [SetData TYPE_MOGRAINE_AND_WHITE_EVENT FAIL] — the wipe despawn matrix. Both
                    // bosses must be present; if either was never spawned the C++ early-returns
                    // *before* writing `m_auiEncounter[0]`, so the slot is left untouched.
                    ENCOUNTER_FAIL => {
                        let (Some(whitemane), Some(mograine)) = (self.whitemane, self.mograine)
                        else {
                            return;
                        };
                        // The two chamber-re-arming cases force a 30s respawn upstream
                        // (`SetRespawnDelay(30, true)`) so the raid can re-pull without waiting out
                        // the 12h dungeon clock — a plain `ForcedDespawnCreature` would floor at
                        // that clock and soft-lock the room. The Whitemane-dead case sets no delay
                        // and so returns Mograine on his normal respawn clock.
                        match (self.mograine_dead, self.whitemane_dead) {
                            // Both alive: despawn both (30s), reopen the door, reset the slot.
                            (false, false) => {
                                self.pending
                                    .push(MapEffect::ForcedDespawnCreatureWithRespawn {
                                        guid: whitemane,
                                        respawn_secs: WIPE_RESPAWN_SECS,
                                    });
                                self.pending
                                    .push(MapEffect::ForcedDespawnCreatureWithRespawn {
                                        guid: mograine,
                                        respawn_secs: WIPE_RESPAWN_SECS,
                                    });
                                self.pending
                                    .push(MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR));
                                self.mograine_whitemane = ENCOUNTER_NOT_STARTED;
                            }
                            // Mograine dead, Whitemane alive: despawn Whitemane (30s), reopen the
                            // door, the slot stays FAIL.
                            (true, false) => {
                                self.pending
                                    .push(MapEffect::ForcedDespawnCreatureWithRespawn {
                                        guid: whitemane,
                                        respawn_secs: WIPE_RESPAWN_SECS,
                                    });
                                self.pending
                                    .push(MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR));
                                self.mograine_whitemane = ENCOUNTER_FAIL;
                            }
                            // Whitemane dead, Mograine alive: despawn Mograine, NO door, the slot
                            // stays FAIL.
                            (false, true) => {
                                self.pending
                                    .push(MapEffect::ForcedDespawnCreature(mograine));
                                self.mograine_whitemane = ENCOUNTER_FAIL;
                            }
                            // Both dead: nothing to despawn, no door — the slot falls through to
                            // FAIL (C++ reaches the trailing `m_auiEncounter[0] = uiData`).
                            (true, true) => {
                                self.mograine_whitemane = ENCOUNTER_FAIL;
                            }
                        }
                    }
                    _ => self.mograine_whitemane = value,
                }
            }
            TYPE_ASHBRINGER_EVENT => {
                // upstream: the Ashbringer event opens the chapel door, despawns an alive,
                // out-of-combat Whitemane, and turns every tracked cathedral scarlet (Mograine
                // included) friendly — skipping any that are already fighting. The dead are left
                // alone (`SetCreatureFaction` is alive-gated map-side, matching `IsAlive()`).
                if value == ENCOUNTER_IN_PROGRESS {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_CHAPEL_DOOR));
                    if let Some(whitemane) = self.whitemane
                        && !self.whitemane_dead
                        && !self.in_combat.contains(&whitemane)
                    {
                        self.pending
                            .push(MapEffect::ForcedDespawnCreature(whitemane));
                    }
                    for &guid in &self.ashbringer_friendly {
                        if !self.in_combat.contains(&guid) {
                            self.pending.push(MapEffect::SetCreatureFaction {
                                guid,
                                faction: FACTION_FRIENDLY,
                            });
                        }
                    }
                    // Mograine's welcome. upstream: the `DoOrSimulateScriptTextForThisInstance`
                    // in `DoHandleAreaTrigger` — IN_PROGRESS is only ever raised by the
                    // cathedral-entrance trigger, so the yell rides the slot change (the
                    // simulate-if-dead half is not modelled: a dead Mograine stays silent).
                    self.pending.push(MapEffect::MonsterScriptText {
                        entry: NPC_MOGRAINE,
                        text_id: SAY_ASHBRINGER_ENTRANCE,
                    });
                }
                self.ashbringer = value;
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            TYPE_MOGRAINE_AND_WHITE_EVENT => self.mograine_whitemane,
            TYPE_ASHBRINGER_EVENT => self.ashbringer,
            _ => ENCOUNTER_NOT_STARTED,
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        // upstream: OnCreatureCreate — remember the two Cathedral bosses for their resurrection
        // cross-actor lookups, and collect the Ashbringer-friendly scarlets. This hook fires for
        // respawns too, standing in for `OnCreatureRespawn`: a tracked scarlet returning
        // mid-Ashbringer-event spawns friendly (it is alive and out of combat by construction,
        // matching the C++'s `IsAlive() && !IsInCombat() && GetFaction() != 35` gate).
        self.in_combat.remove(&guid);
        match entry {
            NPC_MOGRAINE => {
                self.mograine = Some(guid);
                self.mograine_dead = false;
                self.ashbringer_friendly.insert(guid);
            }
            NPC_WHITEMANE => {
                self.whitemane = Some(guid);
                self.whitemane_dead = false;
            }
            _ if ASHBRINGER_FRIENDLY_ENTRIES.contains(&entry) => {
                self.ashbringer_friendly.insert(guid);
            }
            _ => return,
        }
        if self.ashbringer == ENCOUNTER_IN_PROGRESS && self.ashbringer_friendly.contains(&guid) {
            self.pending.push(MapEffect::SetCreatureFaction {
                guid,
                faction: FACTION_FRIENDLY,
            });
        }
    }

    fn on_creature_enter_combat(&mut self, _entry: u32, guid: ObjectGuid) {
        // The in-combat bookkeeping behind the Ashbringer gates (only the actors those gates
        // read are tracked). upstream: the live `IsInCombat()` reads.
        if self.ashbringer_friendly.contains(&guid) || self.whitemane == Some(guid) {
            self.in_combat.insert(guid);
        }
    }

    fn on_creature_evade(&mut self, _entry: u32, guid: ObjectGuid) {
        self.in_combat.remove(&guid);
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        match kind {
            NPC_MOGRAINE => self.mograine,
            NPC_WHITEMANE => self.whitemane,
            _ => None,
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnObjectSpawn — the chapel door spawning into an in-progress Ashbringer event
        // (a player zoning in mid-event) opens at once.
        if entry == GO_CHAPEL_DOOR && self.ashbringer == ENCOUNTER_IN_PROGRESS {
            self.pending
                .push(MapEffect::UseDoorOrButton(GO_CHAPEL_DOOR));
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureDeath — Vishas's interrogation victim Vorrel reacts to his death.
        if entry == NPC_INTERROGATOR_VISHAS {
            self.pending.push(MapEffect::MonsterScriptText {
                entry: NPC_VORREL,
                text_id: SAY_TRIGGER_VORREL,
            });
        }
        // Ashbringer bookkeeping: the dead are out of combat, and a dead Whitemane must not be
        // despawn-swept by the event (her corpse stays). The FAIL despawn matrix reads both bosses'
        // liveness. upstream: the `IsAlive()` gates.
        self.in_combat.remove(&guid);
        match entry {
            NPC_WHITEMANE => self.whitemane_dead = true,
            NPC_MOGRAINE => self.mograine_dead = true,
            _ => {}
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// The Cathedral entrance (areatrigger 4089): a living, non-GM player carrying the Corrupted
/// Ashbringer starts the cathedral event — the instance's `TYPE_ASHBRINGER_EVENT` slot goes
/// `IN_PROGRESS` (chapel door, Whitemane despawn, friendly swap, Mograine's yell), one-shot per
/// instance. The GM, alive and item-count gates are checked here, like the C++.
///
/// upstream: `instance_scarlet_monastery.cpp` `AreaTrigger_at_cathedral_entrance` +
/// `instance_scarlet_monastery::DoHandleAreaTrigger`.
pub struct CathedralEntrance;

impl AreaTriggerScript for CathedralEntrance {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: `IsGameMaster() || !IsAlive() || !HasItemCount(ITEM_CORRUPTED_ASHRBRINGER, 1)`.
        if ctx.is_gamemaster(player)
            || !ctx.is_alive(player)
            || !ctx.has_item_count(player, ITEM_CORRUPTED_ASHBRINGER, 1)
        {
            return false;
        }
        // upstream: `DoHandleAreaTrigger` — only from a pristine slot, and answering whether it
        // started the event.
        if ctx.map_get_data(TYPE_ASHBRINGER_EVENT) != ENCOUNTER_NOT_STARTED {
            return false;
        }
        ctx.map_set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_IN_PROGRESS);
        true
    }
}

/// upstream: the `SAY_*` / `SPELL_*` of `boss_arcanist_doan` (the Library wing boss).
const SAY_DOAN_AGGRO: i32 = -1_189_019;
const SAY_DOAN_SPECIAL: i32 = -1_189_020;
const SPELL_POLYMORPH: u32 = 13_323;
const SPELL_SILENCE: u32 = 8_988;
const SPELL_ARCANE_EXPLOSION: u32 = 9_433;
const SPELL_DETONATION: u32 = 9_435;
const SPELL_ARCANE_BUBBLE: u32 = 9_438;
/// Doan shields himself once he drops to this health fraction (`health_pct` is 0.0–1.0). upstream:
/// the `GetHealthPercent() <= 50.0f` check.
const DOAN_SHIELD_PCT: f32 = 0.50;

/// upstream: `boss_arcanist_doanAI` — the Scarlet Monastery Library boss: Polymorph, Silence, and
/// Arcane Explosion, then at half health an Arcane Bubble he hides under for a beat before the
/// room-clearing Detonation. Standalone (no instance coupling).
pub struct ArcanistDoanAi {
    polymorph_ms: u32,
    silence_ms: u32,
    arcane_explosion_ms: u32,
    /// Countdown to the Detonation while bubbled (`0` = not pending). upstream: `m_uiDetonationTimer`.
    detonation_ms: u32,
    /// Whether the half-health Arcane Bubble has been raised. upstream: `bShielded`.
    shielded: bool,
}

impl Default for ArcanistDoanAi {
    fn default() -> Self {
        ArcanistDoanAi {
            polymorph_ms: 15_000,
            silence_ms: 7_500,
            arcane_explosion_ms: urand(1_000, 3_000),
            detonation_ms: 0,
            shielded: false,
        }
    }
}

impl CreatureScript for ArcanistDoanAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = ArcanistDoanAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_DOAN_AGGRO, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // A pending Detonation fires from under the bubble.
        if self.detonation_ms > 0 {
            if self.detonation_ms <= diff {
                if ctx.cast(me, SPELL_DETONATION) {
                    ctx.script_text(SAY_DOAN_SPECIAL, None);
                    self.detonation_ms = 0;
                }
            } else {
                self.detonation_ms -= diff;
            }
        }
        // While bubbled, Doan does nothing else.
        if ctx.has_aura(SPELL_ARCANE_BUBBLE) {
            return;
        }
        // At half health, raise the Arcane Bubble and arm the Detonation.
        if !self.shielded
            && ctx.health_pct() <= DOAN_SHIELD_PCT
            && ctx.cast(me, SPELL_ARCANE_BUBBLE)
        {
            self.detonation_ms = 1_000;
            self.shielded = true;
        }
        // Polymorph a random non-tank foe. upstream:
        // `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1)`.
        if self.polymorph_ms <= diff {
            if let Some(target) = ctx.random_attacker_skip_top()
                && ctx.cast(target, SPELL_POLYMORPH)
            {
                self.polymorph_ms = 20_000;
            }
        } else {
            self.polymorph_ms -= diff;
        }
        // Silence (an AoE caster lockout).
        if self.silence_ms <= diff {
            if ctx.cast(me, SPELL_SILENCE) {
                self.silence_ms = urand(15_000, 22_000);
            }
        } else {
            self.silence_ms -= diff;
        }
        // Arcane Explosion.
        if self.arcane_explosion_ms <= diff {
            if ctx.cast(me, SPELL_ARCANE_EXPLOSION) {
                self.arcane_explosion_ms = urand(2_500, 8_500);
            }
        } else {
            self.arcane_explosion_ms -= diff;
        }
    }
}

/// upstream: the `SAY_*` / `SPELL_*` / `NPC_*` of `boss_herod` (the Armory wing boss).
const SAY_HEROD_AGGRO: i32 = -1_189_000;
const SAY_HEROD_WHIRLWIND: i32 = -1_189_001;
const SAY_HEROD_ENRAGE: i32 = -1_189_002;
const SAY_HEROD_KILL: i32 = -1_189_003;
/// The first trainee's charge cry ("The master has fallen! Avenge him, my brethren!"). upstream:
/// `SAY_TRAINEE_SPAWN`.
const SAY_TRAINEE_SPAWN: i32 = -1_189_035;
const EMOTE_GENERIC_ENRAGED: i32 = -1_000_003;
const SPELL_RUSHING_CHARGE: u32 = 8_260;
const SPELL_CLEAVE: u32 = 15_496;
const SPELL_WHIRLWIND: u32 = 8_989;
const SPELL_FRENZY: u32 = 8_269;
/// The Scarlet Trainee swarm Herod releases on death. upstream: `NPC_SCARLET_TRAINEE`.
const NPC_SCARLET_TRAINEE: u32 = 6_575;
/// How many trainees pour out when Herod dies. upstream: the `for (i = 0; i < 20; ++i)` loop.
const TRAINEE_COUNT: u8 = 20;
/// Where the trainees spawn (x, y, z, o). upstream: the `SummonCreature` coordinates.
const TRAINEE_SPAWN: (f32, f32, f32, f32) = (1939.18, -431.58, 17.09, 6.22);
/// The trainees linger ten minutes (out-of-combat / on death). upstream: the `600000`.
const TRAINEE_DESPAWN_MS: u32 = 600_000;
/// Herod enrages below this health fraction (`health_pct` is 0.0–1.0). upstream: the
/// `GetHealthPercent() <= 30.0f` check.
const HEROD_ENRAGE_PCT: f32 = 0.30;

/// upstream: `boss_herodAI` — the Scarlet Monastery Armory boss: Rushing Charge on the pull,
/// Cleave and Whirlwind, a Frenzy at 30% health, and on death the famous wave of twenty Scarlet
/// Trainees (the first to arrive shouting the charge). Standalone.
pub struct HerodAi {
    cleave_ms: u32,
    whirlwind_ms: u32,
    /// Whether the half-health Frenzy has fired. upstream: `m_bEnrage`.
    enraged: bool,
    /// Whether the first trainee has spoken its spawn line. upstream: `m_bTraineeSay`.
    trainee_said: bool,
}

impl Default for HerodAi {
    fn default() -> Self {
        HerodAi {
            cleave_ms: 7_500,
            whirlwind_ms: 14_500,
            enraged: false,
            trainee_said: false,
        }
    }
}

impl CreatureScript for HerodAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = HerodAi::default();
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        ctx.script_text(SAY_HEROD_AGGRO, None);
        let me = ctx.me();
        ctx.cast(me, SPELL_RUSHING_CHARGE);
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_HEROD_KILL, None);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // The first Scarlet Trainee to stand on the map cries the charge. upstream:
        // `SummonedCreature` — `DoScriptText(SAY_TRAINEE_SPAWN, pSummoned)` once.
        if entry == NPC_SCARLET_TRAINEE && !self.trainee_said {
            ctx.creature_text(summon, SAY_TRAINEE_SPAWN, None);
            self.trainee_said = true;
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // The Armory doors burst open: twenty Scarlet Trainees flood out. upstream: the JustDied
        // summon loop.
        for _ in 0..TRAINEE_COUNT {
            ctx.summon_at(
                NPC_SCARLET_TRAINEE,
                TRAINEE_SPAWN,
                TempSpawn::timed_ooc_or_dead(TRAINEE_DESPAWN_MS),
                None,
                None,
            );
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Frenzy at 30% health (once).
        if !self.enraged && ctx.health_pct() <= HEROD_ENRAGE_PCT && ctx.cast(me, SPELL_FRENZY) {
            ctx.script_text(EMOTE_GENERIC_ENRAGED, None);
            ctx.script_text(SAY_HEROD_ENRAGE, None);
            self.enraged = true;
        }
        // Cleave on the tank.
        if self.cleave_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_CLEAVE)
            {
                self.cleave_ms = urand(7_500, 17_500);
            }
        } else {
            self.cleave_ms -= diff;
        }
        // Whirlwind.
        if self.whirlwind_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_WHIRLWIND)
            {
                ctx.script_text(SAY_HEROD_WHIRLWIND, None);
                self.whirlwind_ms = urand(15_000, 25_000);
            }
        } else {
            self.whirlwind_ms -= diff;
        }
    }
}

/// upstream: `mob_scarlet_traineeAI` (`boss_herod.cpp`) — each trainee Herod's death summons waits
/// `urand(1000, 6000)` ms, then charges the Armory corridor along its `script_waypoint` path
/// (entry 6575, 12 points), fighting whatever it meets on the way (`npc_escortAI` handles the
/// combat pauses). The timer rolls once at construction — like the C++ constructor — and the empty
/// upstream `Reset()` is the default no-op here, so an evade mid-run does not re-roll it.
pub struct ScarletTraineeAi {
    /// Countdown to the waypoint start (`0` once started). upstream: `m_uiStartTimer`.
    start_ms: u32,
}

impl Default for ScarletTraineeAi {
    fn default() -> Self {
        ScarletTraineeAi {
            start_ms: urand(1_000, 6_000),
        }
    }
}

impl CreatureScript for ScarletTraineeAi {
    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateEscortAI's start-timer block — `Start(true)` on elapse: the trainee
        // runs.
        if self.start_ms > 0 {
            if self.start_ms <= diff {
                ctx.start_escort_with(None, 0, 0, EscortStart::RUN);
                self.start_ms = 0;
            } else {
                self.start_ms -= diff;
            }
        }
    }
}

// ── boss_scarlet_commander_mograine + boss_high_inquisitor_whitemane ─────────────────────────────
// upstream: boss_mograine_and_whitemane.cpp. The Cathedral's resurrection duo. Players burn Mograine
// (death prevention holds him at 1 HP); his "death" feigns him (untargetable, lying dead) and rouses
// Whitemane, who runs to his body and fights on. When *she* drops to 50% she Deep Sleeps the room,
// runs to Mograine and casts Scarlet Resurrection — reviving him at full health (Lay on Hands) — and
// both then fight to the end with death prevention off. The two find each other through the
// instance's `select_guid`, and drive each other through `notify` + a direct cross-actor cast.
// Mograine also anchors the Corrupted Ashbringer confession (the `SPELL_AB_EFFECT_000` arm of his
// `spell_hit`, closing the cathedral event the entrance trigger started).

const SAY_MO_AGGRO: i32 = -1_189_005;
const SAY_MO_KILL: i32 = -1_189_006;
const SAY_MO_RESURRECTED: i32 = -1_189_007;
const SAY_WH_INTRO: i32 = -1_189_008;
const SAY_WH_KILL: i32 = -1_189_009;
const SAY_WH_RESURRECT: i32 = -1_189_010;

// Mograine's spells.
const SPELL_CRUSADER_STRIKE: u32 = 14_518;
const SPELL_HAMMER_OF_JUSTICE: u32 = 5_589;
const SPELL_LAY_ON_HANDS: u32 = 9_257;
const SPELL_RETRIBUTION_AURA: u32 = 8_990;
const SPELL_DIVINE_SHIELD: u32 = 642;

// ── The Corrupted Ashbringer confession (relay 9001) ──────────────────────────────────────────────
/// AB Effect 000 — the 5s periodic the Corrupted Ashbringer's aura (28282) triggers on nearby
/// scarlets; landing on Mograine mid-event starts his confession. upstream: `SPELL_AB_EFFECT_000`.
const SPELL_AB_EFFECT_000: u32 = 28_441;
/// Mograine's confession line, addressed to the wielder ("You hold my father's blade, $N…") —
/// `broadcast_text` 12390, the TALK step of relay 9001.
const ASHBRINGER_CONFESSION_TEXT: u32 = 12_390;
/// Highlord Mograine — the ghost of Mograine's father, summoned for the scene. upstream:
/// `dbscripts_on_relay` 9001's `SCRIPT_COMMAND_TEMP_SUMMON_CREATURE` row.
const NPC_HIGHLORD_MOGRAINE: u32 = 16_440;
/// Where the Highlord's ghost appears (x, y, z, o) and how long he lingers out of combat —
/// the relay summon row's coordinates and 60s despawn.
const HIGHLORD_MOGRAINE_SPAWN: (f32, f32, f32, f32) = (1_065.13, 1_399.35, 30.763_7, 6.282_96);
const HIGHLORD_MOGRAINE_DESPAWN_MS: u32 = 60_000;
// Whitemane's spells.
const SPELL_DEEP_SLEEP: u32 = 9_256;
const SPELL_SCARLET_RESURRECTION: u32 = 9_232;
const SPELL_DOMINATE_MIND: u32 = 14_515;
const SPELL_HOLY_SMITE: u32 = 9_481;
const SPELL_HEAL: u32 = 12_039;
const SPELL_POWER_WORD_SHIELD: u32 = 22_187;

/// Fake-death flags — Mograine drops NPC aggro and becomes untargetable. upstream:
/// `UNIT_FLAG_IMMUNE_TO_NPC` / `UNIT_FLAG_UNINTERACTIBLE`.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_KNEEL: u8 = 8;
const STAND_STATE_DEAD: u8 = 7;
const REACT_PASSIVE: u8 = 0;
const REACT_AGGRESSIVE: u8 = 2;
const EMOTE_ONESHOT_ROAR: u32 = 15;
const EMOTE_ONESHOT_SALUTE: u32 = 66;

/// Mograine notifies Whitemane that he has fallen, rousing her. upstream: the
/// `JustPreventedDeath` drive of `pWhitemane`.
const EVENT_MOGRAINE_FELL: u32 = 1;

/// Where Whitemane runs to once Mograine falls (his chamber spot). upstream: the `MovePoint(1, …)`
/// in `JustPreventedDeath`.
const WHITEMANE_INTRO_POS: (f32, f32, f32) = (1_163.113_4, 1_398.856_8, 32.527_786);
/// Mograine drops below this fraction to pop Divine Shield (once per life); Whitemane below it to
/// resurrect him. upstream: the `GetHealthPercent() <= 50.0f` checks.
const SM_HALF_HEALTH: f32 = 0.50;

/// A sentinel for an inactive one-shot timer. upstream: a `DisableTimer`d custom action.
const TIMER_OFF: u32 = u32::MAX;

/// The Cathedral scarlets Mograine's aggro rallies: Scarlet Abbot, Centurion, Champion, Chaplain,
/// Monk and Wizard. upstream: `MograineCallForHelp`'s `entries`.
const MOGRAINE_RALLIED_SCARLETS: [u32; 6] = [4303, 4301, 4302, 4299, 4540, 4300];
/// How far his call reaches. upstream: the `80.f` of `GetCreatureListWithEntryInGrid`.
const MOGRAINE_CALL_FOR_HELP_RANGE: f32 = 80.0;

/// upstream: `boss_scarlet_commander_mograineAI`.
pub struct MograineAi {
    crusader_strike_ms: u32,
    hammer_ms: u32,
    divine_shield_ms: u32,
    /// The resurrection sequence (run even while feigning, when there is no victim).
    lay_on_hands_ms: u32,
    revived_ms: u32,
    roar_ms: u32,
    /// One-shot Divine Shield, re-armed on revival. upstream: the `DisableCombatAction` /
    /// `SetActionReadyStatus` pair.
    divine_shield_used: bool,
    /// Whether he has feigned death, and whether Whitemane has revived him. upstream: `m_bHasDied`
    /// / `m_bHeal`.
    has_died: bool,
    healed: bool,
    /// The Corrupted Ashbringer confession beats — `dbscripts_on_relay` 9001's timed steps,
    /// replayed natively: `start_relay` pins the relay's target to the source creature, but two of
    /// 9001's steps are target-dependent (the `SET_FACING` step and the `$N`/`$g` in broadcast text
    /// 12390 address the *wielder*), so driving the DB rows through the verb would have Mograine
    /// face and name himself. Same rows, same delays, wielder as the target. upstream:
    /// `ScriptsStart(SCRIPT_TYPE_RELAY, ASHBRINGER_RELAY_SCRIPT_ID, m_creature, pWho)`.
    ab_say_ms: u32,
    ab_kneel_ms: u32,
    ab_summon_ms: u32,
    /// The Ashbringer wielder the confession addresses. upstream: the relay's `pWho` target.
    ab_wielder: Option<ObjectGuid>,
}

impl Default for MograineAi {
    fn default() -> Self {
        MograineAi {
            crusader_strike_ms: 8_400,
            hammer_ms: 9_600,
            divine_shield_ms: 40_000,
            lay_on_hands_ms: TIMER_OFF,
            revived_ms: TIMER_OFF,
            roar_ms: TIMER_OFF,
            divine_shield_used: false,
            has_died: false,
            healed: false,
            ab_say_ms: TIMER_OFF,
            ab_kneel_ms: TIMER_OFF,
            ab_summon_ms: TIMER_OFF,
            ab_wielder: None,
        }
    }
}

impl MograineAi {
    /// Advances the Ashbringer confession beats (relay 9001, wielder-targeted — see the `ab_say_ms`
    /// field doc): the line at 2s, the kneel at 3s, the Highlord Mograine ghost at 5s. They run out
    /// of combat — the cathedral is friendly by the time the periodic can land.
    fn tick_ashbringer_confession(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.ab_say_ms != TIMER_OFF {
            if self.ab_say_ms <= diff {
                self.ab_say_ms = TIMER_OFF;
                ctx.broadcast_text(ASHBRINGER_CONFESSION_TEXT, self.ab_wielder);
            } else {
                self.ab_say_ms -= diff;
            }
        }
        if self.ab_kneel_ms != TIMER_OFF {
            if self.ab_kneel_ms <= diff {
                self.ab_kneel_ms = TIMER_OFF;
                ctx.set_stand_state(STAND_STATE_KNEEL);
            } else {
                self.ab_kneel_ms -= diff;
            }
        }
        if self.ab_summon_ms != TIMER_OFF {
            if self.ab_summon_ms <= diff {
                self.ab_summon_ms = TIMER_OFF;
                ctx.summon_at(
                    NPC_HIGHLORD_MOGRAINE,
                    HIGHLORD_MOGRAINE_SPAWN,
                    TempSpawn::timed_ooc(HIGHLORD_MOGRAINE_DESPAWN_MS),
                    None,
                    None,
                );
            } else {
                self.ab_summon_ms -= diff;
            }
        }
    }
}

impl CreatureScript for MograineAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MograineAi::default();
        // Clear any feign state from a wipe during the fake-death phase.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_death_prevention(true);
        ctx.set_combat_script(false);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        let me = ctx.me();
        ctx.script_text(SAY_MO_AGGRO, None);
        ctx.cast(me, SPELL_RETRIBUTION_AURA);
        // Rouse the Cathedral scarlets to his side — the six listed entries only, never Whitemane
        // or Fairbanks. upstream: `MograineCallForHelp`.
        for entry in MOGRAINE_RALLIED_SCARLETS {
            for scarlet in ctx.creatures_near(entry, MOGRAINE_CALL_FOR_HELP_RANGE) {
                ctx.set_creature_in_combat_with_zone(scarlet);
            }
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_MO_KILL, None);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        let data = ctx.map_get_data(TYPE_MOGRAINE_AND_WHITE_EVENT);
        if data != ENCOUNTER_NOT_STARTED && data != ENCOUNTER_FAIL {
            ctx.map_set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_FAIL);
        }
    }

    fn just_prevented_death(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Feign death and rouse Whitemane (only if she is present to revive him).
        let Some(whitemane) = ctx.map_select_guid(NPC_WHITEMANE) else {
            return;
        };
        ctx.map_set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_IN_PROGRESS);
        ctx.notify(whitemane, EVENT_MOGRAINE_FELL);
        ctx.set_combat_script(true);
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_stand_state(STAND_STATE_DEAD);
        self.has_died = true;
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // Whitemane's resurrection lands: rise after a short beat.
        if spell == SPELL_SCARLET_RESURRECTION {
            ctx.map_set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_SPECIAL);
            self.lay_on_hands_ms = 3_000;
        }
        // The Corrupted Ashbringer's periodic lands mid-event: play the confession (relay 9001's
        // beats — see `ab_say_ms`) and close the event. upstream: the `SPELL_AB_EFFECT_000` arm of
        // `SpellHit` — `ScriptsStart(RELAY, 9001, …)` + `SetData(TYPE_ASHBRINGER_EVENT, DONE)`.
        else if spell == SPELL_AB_EFFECT_000
            && ctx.map_get_data(TYPE_ASHBRINGER_EVENT) == ENCOUNTER_IN_PROGRESS
        {
            // The relay's delay-0 steps: face the wielder, stand.
            if let Some((cx, cy, _, _)) = ctx.unit_position(caster) {
                let (mx, my, _, _) = ctx.position();
                ctx.set_facing((cy - my).atan2(cx - mx));
            }
            ctx.set_stand_state(STAND_STATE_STAND);
            self.ab_wielder = Some(caster);
            self.ab_say_ms = 2_000;
            self.ab_kneel_ms = 3_000;
            self.ab_summon_ms = 5_000;
            ctx.map_set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_DONE);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The resurrection sequence ticks even while he lies feigning (no victim).
        if self.roar_ms != TIMER_OFF {
            if self.roar_ms <= diff {
                ctx.emote(EMOTE_ONESHOT_ROAR);
                self.roar_ms = TIMER_OFF;
            } else {
                self.roar_ms -= diff;
            }
        }
        if self.lay_on_hands_ms != TIMER_OFF {
            if self.lay_on_hands_ms <= diff {
                self.lay_on_hands_ms = TIMER_OFF;
                if self.has_died
                    && !self.healed
                    && ctx.map_get_data(TYPE_MOGRAINE_AND_WHITE_EVENT) == ENCOUNTER_SPECIAL
                {
                    let me = ctx.me();
                    ctx.set_stand_state(STAND_STATE_STAND);
                    ctx.script_text(SAY_MO_RESURRECTED, None);
                    ctx.set_death_prevention(false);
                    ctx.cast(me, SPELL_LAY_ON_HANDS);
                    self.roar_ms = 500;
                    self.revived_ms = 2_000;
                    self.healed = true;
                }
            } else {
                self.lay_on_hands_ms -= diff;
            }
        }
        if self.revived_ms != TIMER_OFF {
            if self.revived_ms <= diff {
                self.revived_ms = TIMER_OFF;
                let me = ctx.me();
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
                ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
                ctx.set_combat_script(false);
                ctx.set_combat_movement(true);
                ctx.cast(me, SPELL_RETRIBUTION_AURA);
                self.divine_shield_used = false;
                self.divine_shield_ms = 40_000;
                self.crusader_strike_ms = urand(6_000, 15_000);
                self.hammer_ms = urand(7_000, 18_500);
            } else {
                self.revived_ms -= diff;
            }
        }
        self.tick_ashbringer_confession(ctx, diff);

        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Divine Shield once below 50% (re-armed each life).
        if !self.divine_shield_used {
            if self.divine_shield_ms <= diff {
                if ctx.health_pct() <= SM_HALF_HEALTH && ctx.cast(me, SPELL_DIVINE_SHIELD) {
                    self.divine_shield_used = true;
                }
            } else {
                self.divine_shield_ms -= diff;
            }
        }
        if self.crusader_strike_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_CRUSADER_STRIKE)
            {
                self.crusader_strike_ms = urand(6_000, 15_000);
            }
        } else {
            self.crusader_strike_ms -= diff;
        }
        if self.hammer_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_HAMMER_OF_JUSTICE)
            {
                self.hammer_ms = urand(7_000, 18_500);
            }
        } else {
            self.hammer_ms -= diff;
        }
    }
}

/// How far out Whitemane casts from before melee drags her in.
/// upstream: `SetRangedMode(true, 25.f, TYPE_PROXIMITY)`.
const WHITEMANE_CAST_YARDS: f32 = 25.0;

/// The delay before her next Holy Smite: a chain-cast cadence while she is still at range, and a
/// much slower one once she is swinging in melee.
/// upstream: `boss_high_inquisitor_whitemaneAI::GetSubsequentActionTimer(WHITEMANE_ACTION_HOLY_SMITE)`.
fn whitemane_holy_smite_delay(in_ranged_mode: bool) -> u32 {
    if in_ranged_mode {
        urand(2_000, 3_000)
    } else {
        urand(3_500, 8_000)
    }
}

/// upstream: `boss_high_inquisitor_whitemaneAI`.
pub struct WhitemaneAi {
    holy_smite_ms: u32,
    heal_ms: u32,
    pw_shield_ms: u32,
    dominate_ms: u32,
    /// The resurrection sequence timers. upstream: the custom actions.
    resurrection_ms: u32,
    enter_combat_ms: u32,
    salute_ms: u32,
    /// One-shot Deep Sleep → resurrection trigger at 50%. upstream: the timerless `DEEP_SLEEP`.
    deep_sleep_used: bool,
    /// Whether she is actively running her rotation (false while passive in phase 1 and while she
    /// runs to Mograine to resurrect him). upstream: the `SetCombatScriptStatus` gate.
    rotation_active: bool,
}

impl Default for WhitemaneAi {
    fn default() -> Self {
        WhitemaneAi {
            holy_smite_ms: TIMER_OFF,
            heal_ms: TIMER_OFF,
            pw_shield_ms: TIMER_OFF,
            dominate_ms: TIMER_OFF,
            resurrection_ms: TIMER_OFF,
            enter_combat_ms: TIMER_OFF,
            salute_ms: TIMER_OFF,
            deep_sleep_used: false,
            rotation_active: false,
        }
    }
}

impl CreatureScript for WhitemaneAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // DEAD IN 1.12 DATA, ported for the shape: Whitemane (3977) carries no spell list, and the
        // engine's spell-list harvest runs right after this constructor and CLEARS the main-spell
        // set. With no main spell she is never eligible to distance and — because the climb back
        // out of melee is gated on that same eligibility — she drops into melee once and stays
        // there for the rest of the fight. upstream has the identical dead call.
        // upstream: `boss_high_inquisitor_whitemaneAI`'s ctor `AddMainSpell(SPELL_HOLYSMITE)`.
        ctx.add_main_spell(SPELL_HOLY_SMITE);
        // She fights as a proximity caster: 25 yards out, into melee when the raid reaches her.
        // upstream: `SetRangedMode(true, 25.f, TYPE_PROXIMITY)`.
        ctx.set_ranged_mode(true, WHITEMANE_CAST_YARDS, RangeModeType::Proximity);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = WhitemaneAi::default();
        // Dormant until Mograine falls — she cannot die in the meantime.
        ctx.set_react_state(REACT_PASSIVE);
        ctx.set_melee_enabled(false);
        ctx.set_combat_script(false);
        ctx.set_death_prevention(true);
    }

    fn on_evade(&mut self, ctx: &mut ScriptCtx<'_>) {
        let data = ctx.map_get_data(TYPE_MOGRAINE_AND_WHITE_EVENT);
        if data != ENCOUNTER_NOT_STARTED && data != ENCOUNTER_FAIL {
            ctx.map_set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_FAIL);
        }
    }

    fn killed_unit(&mut self, ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {
        ctx.script_text(SAY_WH_KILL, None);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // Mograine has fallen — run to his body, lamenting, then join the fight.
        if event == EVENT_MOGRAINE_FELL {
            ctx.set_combat_script(true);
            ctx.script_text(SAY_WH_INTRO, None);
            let (x, y, z) = WHITEMANE_INTRO_POS;
            ctx.move_to_point(x, y, z, 1);
        }
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        if move_type != POINT_MOTION_TYPE {
            return;
        }
        match point_id {
            // Arrived at Mograine's body — engage the raid.
            1 => {
                ctx.set_combat_script(false);
                ctx.set_in_combat_with_zone();
                ctx.set_react_state(REACT_AGGRESSIVE);
                ctx.set_melee_enabled(true);
                self.rotation_active = true;
                self.holy_smite_ms = 100;
                self.heal_ms = 10_000;
                self.pw_shield_ms = 15_000;
            }
            // Reached Mograine to resurrect him — face him and begin the channel.
            2 => {
                if let Some(mograine) = ctx.map_select_guid(NPC_MOGRAINE)
                    && let Some((mx, my, _, _)) = ctx.unit_position(mograine)
                {
                    let (wx, wy, _, _) = ctx.position();
                    ctx.set_facing((my - wy).atan2(mx - wx));
                }
                self.resurrection_ms = 3_000;
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // Resurrection sequence (runs while she stands over Mograine, rotation suppressed).
        if self.salute_ms != TIMER_OFF {
            if self.salute_ms <= diff {
                ctx.emote(EMOTE_ONESHOT_SALUTE);
                self.salute_ms = TIMER_OFF;
            } else {
                self.salute_ms -= diff;
            }
        }
        if self.resurrection_ms != TIMER_OFF {
            if self.resurrection_ms <= diff {
                self.resurrection_ms = TIMER_OFF;
                if let Some(mograine) = ctx.map_select_guid(NPC_MOGRAINE) {
                    ctx.cast(mograine, SPELL_SCARLET_RESURRECTION);
                }
                ctx.script_text(SAY_WH_RESURRECT, None);
                self.salute_ms = 3_400;
                self.enter_combat_ms = 5_700;
            } else {
                self.resurrection_ms -= diff;
            }
        }
        if self.enter_combat_ms != TIMER_OFF {
            if self.enter_combat_ms <= diff {
                self.enter_combat_ms = TIMER_OFF;
                ctx.set_combat_script(false);
                ctx.set_combat_movement(true);
                ctx.set_melee_enabled(true);
                ctx.set_death_prevention(false);
                self.rotation_active = true;
                self.heal_ms = 13_000;
                self.pw_shield_ms = urand(22_000, 45_000);
                self.holy_smite_ms = whitemane_holy_smite_delay(ctx.is_ranged_unit());
                self.dominate_ms = urand(5_000, 10_000);
            } else {
                self.enter_combat_ms -= diff;
            }
        }

        if !self.rotation_active || ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // At 50%, Deep Sleep the room — cutting whatever she is casting — and run to Mograine to
        // resurrect him (one-shot). upstream: `DoCastSpellIfCan(nullptr, SPELL_DEEPSLEEP,
        // CAST_INTERRUPT_PREVIOUS)`.
        if !self.deep_sleep_used && ctx.health_pct() <= SM_HALF_HEALTH {
            ctx.cast_with_flags(None, SPELL_DEEP_SLEEP, cast_flag::INTERRUPT_PREVIOUS);
            ctx.set_combat_movement(false);
            ctx.set_melee_enabled(false);
            ctx.set_combat_script(true);
            self.rotation_active = false;
            self.deep_sleep_used = true;
            if let Some(mograine) = ctx.map_select_guid(NPC_MOGRAINE)
                && let Some((mx, my, mz, _)) = ctx.unit_position(mograine)
            {
                ctx.move_to_point(mx, my, mz, 2);
            }
            return;
        }
        // Heal the lowest-health friendly (Mograine, herself, or the scarlets).
        if self.heal_ms <= diff {
            if let Some(target) = ctx.lowest_hp_friendly(50.0)
                && ctx.cast(target, SPELL_HEAL)
            {
                self.heal_ms = 13_000;
            }
        } else {
            self.heal_ms -= diff;
        }
        // Power Word: Shield on herself.
        if self.pw_shield_ms <= diff {
            if ctx.cast(me, SPELL_POWER_WORD_SHIELD) {
                self.pw_shield_ms = urand(22_000, 45_000);
            }
        } else {
            self.pw_shield_ms -= diff;
        }
        // Holy Smite on the tank — chain-cast while she still stands at her casting distance,
        // half as often once melee has pulled her in. upstream: `GetSubsequentActionTimer`'s
        // `GetCurrentRangedMode() ? urand(2000, 3000) : urand(3500, 8000)`.
        if self.holy_smite_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_HOLY_SMITE)
            {
                self.holy_smite_ms = whitemane_holy_smite_delay(ctx.is_ranged_unit());
            }
        } else {
            self.holy_smite_ms -= diff;
        }
        // Dominate Mind — a 1-in-51 roll every tick once the action is ready, re-armed for 20-30 s
        // only by a cast that goes off. Upstream's check is inverted (it re-arms when the cast
        // FAILS) — UPSTREAM_BUGS.md (Whitemane's Dominate Mind re-arms only when it fails).
        // upstream: `WHITEMANE_ACTION_DOMINATE_MIND` under `UnitAI::ExecuteActions`.
        if self.dominate_ms != TIMER_OFF {
            self.dominate_ms = self.dominate_ms.saturating_sub(diff);
            if self.dominate_ms == 0
                && urand(0, 50) == 0
                && let Some(target) = ctx.random_player_attacker()
                && ctx.cast(target, SPELL_DOMINATE_MIND)
            {
                self.dominate_ms = urand(20_000, 30_000);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::scripts::{
        ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, MapEffect, MapScript,
    };

    use super::{
        FACTION_FRIENDLY, GO_CHAPEL_DOOR, GO_WHITEMANE_DOOR, InstanceScarletMonastery,
        NPC_INTERROGATOR_VISHAS, NPC_MOGRAINE, NPC_VORREL, NPC_WHITEMANE, SAY_ASHBRINGER_ENTRANCE,
        SAY_TRIGGER_VORREL, ScarletTraineeAi, TYPE_ASHBRINGER_EVENT, TYPE_MOGRAINE_AND_WHITE_EVENT,
        whitemane_holy_smite_delay,
    };

    #[test]
    fn whitemane_chain_casts_holy_smite_only_while_she_is_still_at_range() {
        // upstream: `GetSubsequentActionTimer(WHITEMANE_ACTION_HOLY_SMITE)` —
        // `GetCurrentRangedMode() ? urand(2000, 3000) : urand(3500, 8000)`. The two windows do not
        // overlap, so which one a sample came from is unambiguous.
        for _ in 0..64 {
            let ranged = whitemane_holy_smite_delay(true);
            assert!(
                (2_000..=3_000).contains(&ranged),
                "at range she chain-casts, got {ranged}"
            );
            let melee = whitemane_holy_smite_delay(false);
            assert!(
                (3_500..=8_000).contains(&melee),
                "in melee she casts far less often, got {melee}"
            );
        }
    }

    /// A throwaway guid for hooks that react on entry, not guid.
    fn some_guid(entry: u32) -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, 1)
    }

    /// A throwaway spawn position (this instance ignores where its actors stand).
    fn origin() -> world_core::entities::Position {
        world_core::entities::Position {
            map: 189,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    /// Scarlet Monk — one of the tracked Ashbringer-friendly entries. upstream: `NPC_MONK`.
    const NPC_SCARLET_MONK: u32 = 4_540;

    /// Spawns both Cathedral bosses, alive, and returns their guids. upstream: the
    /// `OnCreatureCreate` storage of Mograine and Whitemane.
    fn cathedral_with_both_bosses() -> (InstanceScarletMonastery, ObjectGuid, ObjectGuid) {
        let mut instance = InstanceScarletMonastery::default();
        let mograine = some_guid(NPC_MOGRAINE);
        let whitemane = some_guid(NPC_WHITEMANE);
        instance.on_creature_create(NPC_MOGRAINE, mograine, origin());
        instance.on_creature_create(NPC_WHITEMANE, whitemane, origin());
        let _ = instance.take_effects();
        (instance, mograine, whitemane)
    }

    #[test]
    fn a_wipe_with_both_bosses_alive_despawns_both_reopens_the_door_and_resets() {
        // Arrange: the fight is underway with both bosses alive.
        let (mut instance, mograine, whitemane) = cathedral_with_both_bosses();
        instance.set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_IN_PROGRESS);
        let on_pull = instance.take_effects();

        // Act: the raid wipes.
        instance.set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_FAIL);
        let on_wipe = instance.take_effects();

        // Assert: the door swings on the pull; the wipe despawns both (with the 30s re-pull
        // respawn), reopens the door, resets.
        assert_eq!(on_pull, vec![MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR)]);
        assert!(
            on_wipe.contains(&MapEffect::ForcedDespawnCreatureWithRespawn {
                guid: whitemane,
                respawn_secs: 30
            })
        );
        assert!(
            on_wipe.contains(&MapEffect::ForcedDespawnCreatureWithRespawn {
                guid: mograine,
                respawn_secs: 30
            })
        );
        assert!(on_wipe.contains(&MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR)));
        assert_eq!(
            instance.get_data(TYPE_MOGRAINE_AND_WHITE_EVENT),
            ENCOUNTER_NOT_STARTED
        );
    }

    #[test]
    fn a_wipe_with_mograine_dead_despawns_whitemane_reopens_the_door_and_stays_failed() {
        // Arrange: Mograine has died; Whitemane fights on.
        let (mut instance, mograine, whitemane) = cathedral_with_both_bosses();
        instance.on_creature_death(NPC_MOGRAINE, mograine);
        let _ = instance.take_effects();

        // Act
        instance.set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_FAIL);
        let on_wipe = instance.take_effects();

        // Assert: only Whitemane despawns (with the 30s re-pull respawn), the door reopens, and
        // the slot stays FAIL.
        assert!(
            on_wipe.contains(&MapEffect::ForcedDespawnCreatureWithRespawn {
                guid: whitemane,
                respawn_secs: 30
            })
        );
        assert!(!on_wipe.iter().any(|e| matches!(
            e,
            MapEffect::ForcedDespawnCreature(g)
                | MapEffect::ForcedDespawnCreatureWithRespawn { guid: g, .. }
            if *g == mograine
        )));
        assert!(on_wipe.contains(&MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR)));
        assert_eq!(
            instance.get_data(TYPE_MOGRAINE_AND_WHITE_EVENT),
            ENCOUNTER_FAIL
        );
    }

    #[test]
    fn a_wipe_with_whitemane_dead_despawns_mograine_without_the_door_and_stays_failed() {
        // Arrange: Whitemane has died; Mograine fights on.
        let (mut instance, mograine, whitemane) = cathedral_with_both_bosses();
        instance.on_creature_death(NPC_WHITEMANE, whitemane);
        let _ = instance.take_effects();

        // Act
        instance.set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_FAIL);
        let on_wipe = instance.take_effects();

        // Assert: only Mograine despawns, the door does NOT reopen, and the slot stays FAIL.
        assert!(on_wipe.contains(&MapEffect::ForcedDespawnCreature(mograine)));
        assert!(!on_wipe.contains(&MapEffect::ForcedDespawnCreature(whitemane)));
        assert!(!on_wipe.contains(&MapEffect::UseDoorOrButton(GO_WHITEMANE_DOOR)));
        assert_eq!(
            instance.get_data(TYPE_MOGRAINE_AND_WHITE_EVENT),
            ENCOUNTER_FAIL
        );
    }

    #[test]
    fn a_wipe_before_either_boss_spawned_leaves_the_slot_untouched() {
        // Arrange: no boss has been created yet (C++ early-returns before writing the slot).
        let mut instance = InstanceScarletMonastery::default();
        instance.set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_IN_PROGRESS);
        let _ = instance.take_effects();

        // Act
        instance.set_data(TYPE_MOGRAINE_AND_WHITE_EVENT, ENCOUNTER_FAIL);
        let on_wipe = instance.take_effects();

        // Assert: nothing is queued and the slot keeps its IN_PROGRESS value.
        assert!(on_wipe.is_empty());
        assert_eq!(
            instance.get_data(TYPE_MOGRAINE_AND_WHITE_EVENT),
            ENCOUNTER_IN_PROGRESS
        );
    }

    #[test]
    fn chapel_door_pre_opens_when_zoning_into_an_active_ashbringer_event() {
        // Arrange: the Ashbringer event is already underway.
        let mut instance = InstanceScarletMonastery::default();
        instance.set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_IN_PROGRESS);
        let _ = instance.take_effects();

        // Act: a late-arriving player's chapel door spawns.
        instance.on_object_create(GO_CHAPEL_DOOR, some_guid(GO_CHAPEL_DOOR));

        // Assert
        assert_eq!(
            instance.take_effects(),
            vec![MapEffect::UseDoorOrButton(GO_CHAPEL_DOOR)]
        );
    }

    #[test]
    fn ashbringer_event_turns_the_cathedral_friendly_and_despawns_whitemane() {
        // Arrange: a tracked scarlet, Mograine, and Whitemane stand in the cathedral.
        let mut instance = InstanceScarletMonastery::default();
        let monk = some_guid(NPC_SCARLET_MONK);
        let mograine = some_guid(NPC_MOGRAINE);
        let whitemane = some_guid(NPC_WHITEMANE);
        instance.on_creature_create(NPC_SCARLET_MONK, monk, origin());
        instance.on_creature_create(NPC_MOGRAINE, mograine, origin());
        instance.on_creature_create(NPC_WHITEMANE, whitemane, origin());
        let _ = instance.take_effects();

        // Act: the wielder crosses the entrance (the trigger raises the slot).
        instance.set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_IN_PROGRESS);
        let effects = instance.take_effects();

        // Assert: chapel door, Whitemane despawn, both scarlets friendly, Mograine's yell.
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_CHAPEL_DOOR)));
        assert!(effects.contains(&MapEffect::ForcedDespawnCreature(whitemane)));
        for guid in [monk, mograine] {
            assert!(
                effects.contains(&MapEffect::SetCreatureFaction {
                    guid,
                    faction: FACTION_FRIENDLY,
                }),
                "tracked scarlet {guid:?} should be swapped to faction 35"
            );
        }
        assert!(effects.contains(&MapEffect::MonsterScriptText {
            entry: NPC_MOGRAINE,
            text_id: SAY_ASHBRINGER_ENTRANCE,
        }));
    }

    #[test]
    fn embattled_actors_are_skipped_by_the_ashbringer_sweep() {
        // Arrange: the monk and Whitemane are both mid-fight when the event starts.
        let mut instance = InstanceScarletMonastery::default();
        let monk = some_guid(NPC_SCARLET_MONK);
        let whitemane = some_guid(NPC_WHITEMANE);
        instance.on_creature_create(NPC_SCARLET_MONK, monk, origin());
        instance.on_creature_create(NPC_WHITEMANE, whitemane, origin());
        instance.on_creature_enter_combat(NPC_SCARLET_MONK, monk);
        instance.on_creature_enter_combat(NPC_WHITEMANE, whitemane);
        let _ = instance.take_effects();

        // Act
        instance.set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_IN_PROGRESS);
        let effects = instance.take_effects();

        // Assert: neither the faction swap nor the despawn touches a fighting actor.
        assert!(!effects.contains(&MapEffect::SetCreatureFaction {
            guid: monk,
            faction: FACTION_FRIENDLY,
        }));
        assert!(!effects.contains(&MapEffect::ForcedDespawnCreature(whitemane)));
    }

    #[test]
    fn a_dead_whitemane_is_not_despawned_by_the_ashbringer_event() {
        // Arrange
        let mut instance = InstanceScarletMonastery::default();
        let whitemane = some_guid(NPC_WHITEMANE);
        instance.on_creature_create(NPC_WHITEMANE, whitemane, origin());
        instance.on_creature_death(NPC_WHITEMANE, whitemane);
        let _ = instance.take_effects();

        // Act
        instance.set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_IN_PROGRESS);
        let effects = instance.take_effects();

        // Assert: her corpse is left where it fell.
        assert!(!effects.contains(&MapEffect::ForcedDespawnCreature(whitemane)));
    }

    #[test]
    fn a_scarlet_respawning_mid_ashbringer_event_spawns_friendly() {
        // Arrange: the event is already underway.
        let mut instance = InstanceScarletMonastery::default();
        instance.set_data(TYPE_ASHBRINGER_EVENT, ENCOUNTER_IN_PROGRESS);
        let _ = instance.take_effects();

        // Act: a tracked scarlet (re)spawns.
        let monk = some_guid(NPC_SCARLET_MONK);
        instance.on_creature_create(NPC_SCARLET_MONK, monk, origin());

        // Assert: it is re-factioned on arrival (upstream: OnCreatureRespawn).
        assert!(
            instance
                .take_effects()
                .contains(&MapEffect::SetCreatureFaction {
                    guid: monk,
                    faction: FACTION_FRIENDLY,
                })
        );
    }

    #[test]
    fn a_fresh_trainee_rolls_its_charge_delay_in_the_upstream_window() {
        // Arrange + Act
        let trainee = ScarletTraineeAi::default();

        // Assert: `urand(1000, 6000)` — the stagger before it starts its corridor run.
        assert!(
            (1_000..=6_000).contains(&trainee.start_ms),
            "start delay {} outside urand(1000, 6000)",
            trainee.start_ms
        );
    }

    #[test]
    fn vishas_death_makes_vorrel_speak() {
        // Arrange
        let mut instance = InstanceScarletMonastery::default();

        // Act
        instance.on_creature_death(NPC_INTERROGATOR_VISHAS, some_guid(NPC_INTERROGATOR_VISHAS));

        // Assert
        assert_eq!(
            instance.take_effects(),
            vec![MapEffect::MonsterScriptText {
                entry: NPC_VORREL,
                text_id: SAY_TRIGGER_VORREL,
            }]
        );
    }
}

#[cfg(test)]
mod cathedral_tests {
    use world_core::scripts::{CreatureScript as _, POINT_MOTION_TYPE};
    use world_core::world::testkit::ScriptHarness;

    use super::{
        MograineAi, NPC_MOGRAINE, NPC_WHITEMANE, SPELL_DEEP_SLEEP, SPELL_HOLY_SMITE, TIMER_OFF,
        WhitemaneAi,
    };

    /// The Scarlet Abbot — one of the six Cathedral entries Mograine rallies.
    const NPC_SCARLET_ABBOT: u32 = 4303;
    /// High Inquisitor Fairbanks — faction 67, in range, but not on Mograine's list.
    const NPC_FAIRBANKS: u32 = 4542;
    /// The Cathedral's shared faction.
    const FACTION_SCARLET: u32 = 67;

    /// Mograine's aggro rallies only the six listed Cathedral entries within 80 yd; Whitemane and
    /// Fairbanks, the same faction and in range, stay out of the fight.
    /// upstream: `boss_mograine_and_whitemane.cpp` `MograineCallForHelp` — entries {4303, 4301,
    /// 4302, 4299, 4540, 4300}, each `SetInCombatWithZone()` + `AttackClosestEnemy()`.
    #[tokio::test]
    async fn mograines_call_for_help_rallies_only_the_listed_scarlets() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let scarlet = |creature: &mut world_core::entities::Creature| {
            creature.faction = FACTION_SCARLET;
            creature.position.x = 10.0;
        };
        let mograine = map.spawn_creature(NPC_MOGRAINE, scarlet);
        let abbot = map.spawn_creature(NPC_SCARLET_ABBOT, scarlet);
        let whitemane = map.spawn_creature(NPC_WHITEMANE, scarlet);
        let fairbanks = map.spawn_creature(NPC_FAIRBANKS, scarlet);

        // Act
        MograineAi::default().aggro(&mut map.ctx(mograine), player);

        // Assert
        assert_eq!(
            map.victim(abbot),
            Some(player),
            "the abbot answers the call"
        );
        assert_eq!(map.victim(whitemane), None, "Whitemane waits for his fall");
        assert_eq!(map.victim(fairbanks), None, "Fairbanks is not on the list");
    }

    /// A Whitemane fighting at `health_pct` of her pool, rotation on, with her Deep Sleep still
    /// unspent and the given Dominate Mind clock.
    fn whitemane_in_combat(
        map: &mut ScriptHarness,
        health_pct: u32,
        dominate_ms: u32,
    ) -> (shared::ObjectGuid, shared::ObjectGuid, WhitemaneAi) {
        let player = map.spawn_player();
        let whitemane = map.spawn_creature(NPC_WHITEMANE, |creature| {
            creature.max_health = 1_000;
            creature.health = health_pct * 10;
        });
        map.engage(whitemane, player);
        let ai = WhitemaneAi {
            rotation_active: true,
            dominate_ms,
            holy_smite_ms: TIMER_OFF,
            heal_ms: TIMER_OFF,
            pw_shield_ms: TIMER_OFF,
            ..WhitemaneAi::default()
        };
        (whitemane, player, ai)
    }

    /// Her 50% Deep Sleep interrupts the Holy Smite she is casting rather than being refused by it.
    /// upstream: `WHITEMANE_ACTION_DEEP_SLEEP` — `DoCastSpellIfCan(nullptr, SPELL_DEEPSLEEP,
    /// CAST_INTERRUPT_PREVIOUS)`.
    #[tokio::test]
    async fn whitemanes_deep_sleep_interrupts_her_smite() {
        // Arrange — at half health, 1.2 s into a 2.5 s Holy Smite.
        let mut deep_sleep = world_core::spells::SpellTemplate::test_zeroed();
        deep_sleep.id = SPELL_DEEP_SLEEP;
        let mut map = ScriptHarness::new().with_spells([deep_sleep]);
        let (whitemane, player, mut ai) = whitemane_in_combat(&mut map, 49, TIMER_OFF);
        map.begin_casting(whitemane, SPELL_HOLY_SMITE, player, 1_300);

        // Act
        ai.update(&mut map.ctx(whitemane), 100);

        // Assert
        assert_ne!(
            map.casting(whitemane),
            Some(SPELL_HOLY_SMITE),
            "Deep Sleep cuts the Smite"
        );
    }

    /// A Dominate Mind attempt that does not go off leaves the action ready, so she re-rolls on the
    /// next tick instead of waiting another 20-30 s. upstream: `UnitAI::ExecuteActions` runs a
    /// ready combat action every tick until its `ResetCombatAction`; the `DOMINATE_MIND` arm resets
    /// only after its cast goes off (with the inverted check fixed — `UPSTREAM_BUGS.md` (Whitemane's
    /// Dominate Mind re-arms only when it fails)).
    #[tokio::test]
    async fn a_dominate_attempt_that_does_not_land_stays_ready() {
        // Arrange — the clock about to run out; the spell is not in the store, so no cast lands.
        let mut map = ScriptHarness::new();
        let (whitemane, _, mut ai) = whitemane_in_combat(&mut map, 90, 50);

        // Act
        ai.update(&mut map.ctx(whitemane), 100);

        // Assert
        assert_eq!(
            ai.dominate_ms, 0,
            "Dominate Mind stays ready for the next tick"
        );
    }

    /// Reaching Mograine's body to start the fight does not arm Dominate Mind: only the
    /// post-resurrection combat does. upstream: the action is added disabled and armed only in
    /// `HandleResurrectionCombat`; `EnterCombat` resets heal, shield and smite alone.
    #[tokio::test]
    async fn reaching_mograine_does_not_arm_dominate_mind() {
        // Arrange
        let mut map = ScriptHarness::new();
        let whitemane = map.spawn_creature(NPC_WHITEMANE, |_| {});
        let mut ai = WhitemaneAi::default();

        // Act
        ai.on_movement_inform(&mut map.ctx(whitemane), POINT_MOTION_TYPE, 1);

        // Assert
        assert_eq!(ai.dominate_ms, TIMER_OFF);
    }

    /// The post-resurrection combat arms Dominate Mind on its 5-10 s subsequent timer. upstream:
    /// `HandleResurrectionCombat` — `ResetCombatAction(WHITEMANE_ACTION_DOMINATE_MIND,
    /// urand(5000, 10000))`.
    #[tokio::test]
    async fn the_resurrection_combat_arms_dominate_mind() {
        // Arrange
        let mut map = ScriptHarness::new();
        let whitemane = map.spawn_creature(NPC_WHITEMANE, |_| {});
        let mut ai = WhitemaneAi {
            enter_combat_ms: 1,
            ..WhitemaneAi::default()
        };

        // Act
        ai.update(&mut map.ctx(whitemane), 1);

        // Assert
        assert!((5_000..=10_000).contains(&ai.dominate_ms));
    }
}
