//! Dire Maul instance script (map 429) — the backbone.
//!
//! Ports the door surface of `instance_dire_maul`: Tendris Warpwood's door (West), Alzzin's crumbled
//! wall + corrupt vine (East, on the 50% `SPECIAL` and on his death), and the East pylon → Immol'thar
//! force-field mechanic — each Crystal Generator is shut off when its warding guards (Arcane
//! Aberrations / Mana Remnants, grouped by the generator they stand near) are all slain, and shutting
//! off all five drops the force field around Immol'thar. The slain North-wing ogre guards (and the
//! wing bosses) record their encounter slots, which `check_condition_criteria_meet` reads to answer
//! the **Gordok Tribute** loot condition (its tier = how many of the six tribute bosses survived).
//! Each map entry re-gates the **West Library door** by entrance (`OnPlayerEnter`): North-first
//! groups find the shortcut barred outright until Tendris Warpwood dies, everyone else finds it
//! Crescent-Key locked; and a player leaving the map sheds the King of the Gordok crown
//! (`OnPlayerLeave`), so a tribute coronation cannot leak into a fresh run.
//!
//! **Old Ironbark's redemption** is ported: Zevrim Thornhoof's death morphs the captive Old Ironbark
//! into Ironbark the Redeemed (`MorphCreature`) with his thanks, and the Redeemed's own death records
//! `TYPE_IRONBARK`. (The Conservatory door's live opening is DB gossip on the Redeemed; the instance
//! only re-opens it at object-create when already done — a persistence case the fresh-per-entry DM
//! never reaches.)
//!
//! The **Dreadsteed warlock ritual** is ported across the file: the `event_spells_warlock_dreadsteed`
//! trigger ([`DreadsteedRitualEvent`]) — event 8420 summons the wave mob + J'eevee and opens the
//! encounter, event 8428 closes it once the wave AI reaches `SPECIAL`; the wave AI itself
//! ([`WarlockMountRitualAi`], `npc_warlock_mount_ritual`); and the **pulsing ritual objects** — the
//! instance remembers the bell/candle/wheel ([`RitualObject`]s) and, while the encounter is underway,
//! pulses each lit object's survival aura on the player who lit it from `MapScript::update`, snuffs
//! one out on a clock (the raid must keep relighting them), and fails the ritual if all three ever
//! go dark at once — despawning the wave mob (the upstream `DreadsteedQuestObjects` AI tick + the
//! wave mob's deactivate timer + the instance's all-dark check, consolidated onto the instance since
//! our gameobjects have no per-object AI). The only remaining tail is cosmetic: the per-wave
//! ritual-symbol glow + the circle/portal refresh. Dire Maul is a fresh-per-entry instance — no
//! state is persisted.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/`
//! [`instance_dire_maul`].

use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED,
    ENCOUNTER_SPECIAL, EventScript, GameObjectScript, MapEffect, MapScript, SpellScript,
};
use world_core::world::{
    EventCtx, GoSpawnCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER, TempSpawn,
};

/// Dire Maul encounter slots (0-based — the index *is* the type). upstream: `dire_maul.h` `TYPE_*`.
const TYPE_ALZZIN: u32 = 0;
const TYPE_ZEVRIM: u32 = 1;
const TYPE_IRONBARK: u32 = 2;
const TYPE_WARPWOOD: u32 = 3;
const TYPE_IMMOLTHAR: u32 = 4;
/// The five East pylons (Crystal Generators). upstream: `TYPE_PYLON_1` … `TYPE_PYLON_5`.
const TYPE_PYLON_1: u32 = 6;
const TYPE_PYLON_5: u32 = 10;
const TYPE_KING_GORDOK: u32 = 11;
const TYPE_MOLDAR: u32 = 12;
const TYPE_FENGUS: u32 = 13;
const TYPE_SLIPKIK: u32 = 14;
const TYPE_KROMCRUSH: u32 = 15;
const TYPE_CHORUSH: u32 = 16;
const TYPE_STOMPER_KREEG: u32 = 17;
const TYPE_DREADSTEED: u32 = 18;
/// upstream: `MAX_ENCOUNTER` (slots 0..=18).
const DM_MAX_ENCOUNTER: usize = 19;

/// The wing bosses + ogre guards whose deaths complete their slots. upstream: the `OnCreatureDeath`
/// switch.
const NPC_ZEVRIM_THORNHOOF: u32 = 11_490;
const NPC_IRONBARK_REDEEMED: u32 = 14_241;
/// Old Ironbark, the captive treant freed (redeemed) when Zevrim dies. upstream: `NPC_OLD_IRONBARK`.
const NPC_OLD_IRONBARK: u32 = 11_491;
/// Ironbark's line as he is redeemed. upstream: `SAY_IRONBARK_REDEEM`.
const SAY_IRONBARK_REDEEM: i32 = -1_429_002;
const NPC_TENDRIS_WARPWOOD: u32 = 11_489;
const NPC_IMMOLTHAR: u32 = 11_496;
/// The Highborne Summoners who turn on the freed Immol'thar once the force field drops, one of them
/// crying out as they charge. upstream: `NPC_HIGHBORNE_SUMMONER` / `SAY_KILL_IMMOLTHAR`.
const NPC_HIGHBORNE_SUMMONER: u32 = 11_466;
const SAY_KILL_IMMOLTHAR: i32 = -1_429_001;
const NPC_LORD_HELNURATH: u32 = 14_506;
const NPC_KING_GORDOK: u32 = 11_501;
const NPC_GUARD_MOLDAR: u32 = 14_326;
const NPC_GUARD_FENGUS: u32 = 14_321;
const NPC_GUARD_SLIPKIK: u32 = 14_323;
/// Slip'kik's "Doh!" as the Fixed Trap freezes him — `script_texts.-1429004`, chat type 0 (SAY),
/// language 0. upstream: `SAY_SLIPKIK_TRAP`.
const SAY_SLIPKIK_TRAP: i32 = -1_429_004;
/// How close Slip'kik must come for the trap to catch him. upstream: the `0.5f` of
/// `GetClosestCreatureWithEntry(m_go, NPC_GUARD_SLIPKIK, 0.5f)`.
const FIXED_TRAP_CATCH_RANGE: f32 = 0.5;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER` — what `SetImmuneToPlayer(true)` sets on the frozen guard, making
/// him an invalid target for hostile player actions. upstream: `Unit.h:476`.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// Slip'kik's own `creature_template.faction` — checked against the live DB, not assumed.
/// upstream: `FACTION_OGRE`.
const FACTION_OGRE: u32 = 45;
const NPC_CAPTAIN_KROMCRUSH: u32 = 14_325;
const NPC_CHO_RUSH_THE_OBSERVER: u32 = 14_324;
const NPC_STOMPER_KREEG: u32 = 14_322;
/// Prince Tortheldrin, who betrays the party once Immol'thar — whom he had imprisoned — is slain.
/// upstream: `NPC_PRINCE_TORTHELDRIN`.
const NPC_PRINCE_TORTHELDRIN: u32 = 11_486;
/// His line as Immol'thar falls, and the hostile faction he assumes. upstream: `SAY_FREE_IMMOLTHAR`
/// / `FACTION_HOSTILE`.
const SAY_FREE_IMMOLTHAR: i32 = -1_429_000;
const FACTION_PRINCE_HOSTILE: u32 = 14;
/// The prince's hostility lasts until he respawns, and lifts his `IMMUNE_TO_PLAYER` bit meanwhile.
/// upstream: `TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER`.
const PRINCE_HOSTILE_FLAGS: u32 = TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER;
/// Mizzle the Crafty, the tribute goblin Cho'rush calls in when King Gordok falls; Cho'rush's line;
/// and the friendly faction the surviving ogres assume. upstream: `NPC_MIZZLE_THE_CRAFTY` /
/// `SAY_CHORUSH_KING_DEAD` / `FACTION_FRIENDLY`.
const NPC_MIZZLE_THE_CRAFTY: u32 = 14_353;
const SAY_CHORUSH_KING_DEAD: i32 = -1_429_003;
const FACTION_OGRE_FRIENDLY: u32 = 35;
/// The gossip bit Mizzle arrives without: his point-7 movement dbscript (1435307) re-adds it once
/// he reaches the throne. upstream: `UNIT_NPC_FLAG_GOSSIP`.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// King of the Gordok — the crown aura (force-reaction ogre-friendliness) the tribute run puts on
/// a player, stripped whenever that player leaves the map. upstream: `SPELL_KING_OF_GORDOK`.
const SPELL_KING_OF_GORDOK: u32 = 22_799;
/// Where Mizzle is summoned. upstream: `afMizzleSpawnLoc`.
const MIZZLE_SPAWN: Position = Position {
    map: 429,
    zone: 0,
    x: 683.296,
    y: 484.384,
    z: 29.544,
    orientation: 0.0174,
};

/// Alzzin's crumbled wall + the corrupt vine (East). upstream: `GO_CRUMBLE_WALL` / `GO_CORRUPT_VINE`.
const GO_CRUMBLE_WALL: u32 = 177_220;
const GO_CORRUPT_VINE: u32 = 179_502;
/// The Felvine Shard loot objects behind Alzzin's wall, respawned when he dies so the party can
/// loot them. upstream: `GO_FELVINE_SHARD`.
const GO_FELVINE_SHARD: u32 = 179_559;
/// How long the raised Felvine Shards stand: an `HOUR`, the window every other script-raised loot
/// chest gets (the Cache of the Firelord, the Mysterious Chests, the Arena Spoils), where upstream's
/// bare `DoRespawnGameObject(*itr)` takes the one-`MINUTE` default. See `UPSTREAM_BUGS.md`
/// (Alzzin's Felvine Shards stand for one minute).
const FELVINE_SHARD_STAND_SECS: u32 = 3_600;
/// Tendris Warpwood's door (West). upstream: `GO_WARPWOOD_DOOR`.
const GO_WARPWOOD_DOOR: u32 = 177_221;
/// The West Library door — the Crescent Key shortcut between DM West and North, barred outright
/// (`NO_INTERACT`) for a group that enters by the North entrance before Tendris Warpwood is dead,
/// merely locked (Crescent Key) otherwise. upstream: `GO_WEST_LIBRARY_DOOR`.
const GO_WEST_LIBRARY_DOOR: u32 = 179_550;
/// `GAMEOBJECT_FLAGS` bits the library-door gating flips: "require key/spell/event" and "players
/// cannot interact". upstream: SharedDefines.h `GO_FLAG_LOCKED` / `GO_FLAG_NO_INTERACT`.
const GO_FLAG_LOCKED: u32 = 0x02;
const GO_FLAG_NO_INTERACT: u32 = 0x10;
/// The DM North entrance spot and the 2D radius an entering player must stand within to count as
/// coming in from the North. upstream: `OnPlayerEnter`'s `IsWithinDist2d(260.0f, -20.0f, 20.0f)`.
const NORTH_ENTRANCE: (f32, f32) = (260.0, -20.0);
const NORTH_ENTRANCE_RANGE: f32 = 20.0;
/// The force field around Immol'thar, dropped when all five pylons fall. upstream: `GO_FORCEFIELD`.
const GO_FORCEFIELD: u32 = 179_503;
/// The aura guarding Prince Tortheldrin's chest, removed when he betrays the party. upstream:
/// `GO_PRINCES_CHEST_AURA`.
const GO_PRINCES_CHEST_AURA: u32 = 179_563;
/// The five Crystal Generators, aligned with `TYPE_PYLON_1..=TYPE_PYLON_5`. upstream:
/// `GO_CRYSTAL_GENERATOR_1` … `_5`.
const GO_CRYSTAL_GENERATORS: [u32; 5] = [177_259, 177_257, 177_258, 179_504, 179_505];

/// The pylon guards — Arcane Aberrations / Mana Remnants warding the generators. upstream:
/// `NPC_ARCANE_ABERRATION` / `NPC_MANA_REMNANT`.
const NPC_ARCANE_ABERRATION: u32 = 11_480;
const NPC_MANA_REMNANT: u32 = 11_483;
/// The five Crystal Generators' world positions (x, y), aligned with `TYPE_PYLON_1..=TYPE_PYLON_5`.
/// upstream reads the live GO positions in `SortPylonGuards`; the generators are fixed spawns, so the
/// `OnObjectCreate`-less Rust hook uses their DB coordinates to group the guards.
const GENERATOR_POSITIONS: [(f32, f32); 5] = [
    (12.94, 277.93),
    (-92.35, 442.67),
    (121.22, 429.09),
    (78.14, 737.40),
    (-155.43, 734.17),
];
/// A guard wards the generator within this 2D range. upstream: `IsWithinDist2d(…, 20.0f)`.
const GUARD_SORT_RANGE: f32 = 20.0;

/// The Dreadsteed warlock ritual's event ids, fired by the quest's `SEND_EVENT` spells. upstream:
/// `EVENT_ID_SUMMON_JEEVEE` / `EVENT_ID_SUMMON_DREADSTEED`.
const EVENT_ID_SUMMON_JEEVEE: u32 = 8420;
const EVENT_ID_SUMMON_DREADSTEED: u32 = 8428;
/// The ritual mob (the "dummy infernal" that drives the wave AI) and J'eevee, the imp summoned to
/// walk the circle. upstream: `NPC_WARLOCK_DUMMY_INFERNAL` / `NPC_JEEVEE`.
const NPC_WARLOCK_DUMMY_INFERNAL: u32 = 14_501;
const NPC_JEEVEE: u32 = 14_500;
/// J'eevee's ritual walk (`creature_movement_template` 14500 path 1). upstream: `MoveWaypoint(1)`.
const JEEVEE_RITUAL_PATH: u32 = 1;
/// Where both are summoned (the ritual pedestal). upstream: the `SummonCreature` coordinates in
/// `ProcessEventId_event_spells_warlock_dreadsteed`.
const RITUAL_SUMMON_SPOT: (f32, f32, f32, f32) = (-37.9392, 812.805, -29.4525, 4.81711);

/// The base `dbscripts_on_relay` id of the demon waves; wave `n` (1..=9) runs relay `BASE + n`,
/// each a pack of Xorothian Imps + a Dread Guard summoned around the room. upstream:
/// `SUMMON_WAVES_RELAY_SCRIPT_START_ID`.
const SUMMON_WAVES_RELAY_SCRIPT_START_ID: u32 = 1_450_100;
/// The teleport-out visual cast on each demon at the end, and the line it speaks. upstream:
/// `SPELL_TELEPORT` / `SAY_UNSUMMON_DEMON`.
const SPELL_TELEPORT: u32 = 29_216;
const SAY_UNSUMMON_DEMON: i32 = -1_429_005;
/// The ritual timeline (ms). The mob waits, plays a start beat, then runs eight 45s waves, a short
/// final wave, and a cleanup phase. upstream: `m_uiPhaseTimer` (48000 / 1000 / 45000 / 17500).
const RITUAL_INITIAL_DELAY_MS: u32 = 48_000;
const RITUAL_START_BEAT_MS: u32 = 1_000;
const RITUAL_WAVE_INTERVAL_MS: u32 = 45_000;
const RITUAL_FINAL_WAVE_MS: u32 = 17_500;

/// The three pulsing ritual objects the raid keeps lit through the waves, and the candle's true
/// caster (an invisible trap GO). upstream: `GO_BELL_OF_DETHMOORA` / `GO_DOOMSDAY_CANDLE` /
/// `GO_WHEEL_OF_BLACK_MARCH` / `GO_RITUAL_CANDLE_AURA`.
const GO_BELL_OF_DETHMOORA: u32 = 179_674;
const GO_DOOMSDAY_CANDLE: u32 = 179_673;
const GO_WHEEL_OF_BLACK_MARCH: u32 = 179_672;
const GO_RITUAL_CANDLE_AURA: u32 = 179_688;
/// Each object's survival aura, pulsed on the player who lit it. upstream: `SPELL_RITUAL_BELL_AURA`
/// / `SPELL_RITUAL_CANDLE_AURA` / `SPELL_BLACK_MARCH_BLESSING`.
const SPELL_RITUAL_BELL_AURA: u32 = 23_117;
const SPELL_RITUAL_CANDLE_AURA: u32 = 23_226;
const SPELL_BLACK_MARCH_BLESSING: u32 = 23_120;
/// The pulse period, ms. upstream: the `m_uiPulseTimer = 6000` reset.
const RITUAL_PULSE_MS: u32 = 6_000;
/// How often the ritual snuffs out one lit object, forcing the raid to relight it. Upstream rolls
/// `urand(30000, 45000)` on the wave mob; we use a fixed mid-range period on the instance (the
/// specific value, and *which* lit object is chosen, are immaterial to the fail condition — all
/// three must stay lit). upstream: `m_uiDeactivateTimer`.
const RITUAL_DEACTIVATE_MS: u32 = 37_500;

/// One of the three pulsing Dreadsteed ritual objects (bell/candle/wheel). While the ritual is
/// underway and the object is lit, it casts its survival aura on the player who lit it every
/// `RITUAL_PULSE_MS`. upstream: the per-object `DreadsteedQuestObjects` state.
#[derive(Default, Clone, Copy)]
struct RitualObject {
    /// The object's spawn guid (the spell's caster), once it has spawned.
    guid: Option<ObjectGuid>,
    /// Whether it is currently lit (pulsing). upstream: the `GO_ACTIVATED` loot state.
    active: bool,
    /// The last player to light it — the pulse target. upstream: `m_lastUserGuid`.
    last_user: Option<ObjectGuid>,
    /// Milliseconds until the next pulse. upstream: `m_uiPulseTimer`.
    pulse_timer: u32,
}

impl RitualObject {
    /// Lights the object for `user`, so the next tick begins pulsing. upstream: `OnUse` storing the
    /// user and setting `m_uiPulseTimer = 1`.
    fn light(&mut self, user: ObjectGuid) {
        self.active = true;
        self.last_user = Some(user);
        self.pulse_timer = 1;
    }

    /// Snuffs the object out (it stops pulsing until relit), keeping its guid. upstream:
    /// `ResetDoorOrButton` taking the loot state out of `GO_ACTIVATED`.
    fn extinguish(&mut self) {
        self.active = false;
        self.last_user = None;
        self.pulse_timer = 0;
    }

    /// Advances the pulse clock by `diff` ms; returns the player to pulse when one is due.
    /// upstream: the `m_uiPulseTimer` countdown in `UpdateAI`.
    fn tick(&mut self, diff: u32) -> Option<ObjectGuid> {
        let user = self.last_user.filter(|_| self.active)?;
        if self.pulse_timer <= diff {
            self.pulse_timer = RITUAL_PULSE_MS;
            Some(user)
        } else {
            self.pulse_timer -= diff;
            None
        }
    }
}

/// upstream: `instance_dire_maul` (`InstanceData` for map 429). Fresh-per-entry — no persistence.
#[derive(Default)]
pub struct InstanceDireMaul {
    /// Per-slot encounter state (index = type). upstream: `m_auiEncounter`.
    encounter: [u32; DM_MAX_ENCOUNTER],
    /// Alzzin's wall is crumbled at most once (his 50% `SPECIAL` or his death). upstream:
    /// `m_bWallDestroyed`.
    wall_destroyed: bool,
    /// Whether the group is running North before West — the latest player entered by the North
    /// entrance while Tendris Warpwood still lives, which bars the West Library shortcut door
    /// outright instead of merely locking it. upstream: `m_bDoNorthBeforeWest`.
    north_before_west: bool,
    /// Pylon guards not yet sorted to a generator, with their spawn `(x, y)`. upstream:
    /// `m_lGeneratorGuardGUIDs`.
    unsorted_guards: Vec<(ObjectGuid, f32, f32)>,
    /// Each generator's warding guards (index = pylon). The generator falls when its set empties.
    /// upstream: `m_sSortedGeneratorGuards`.
    guard_groups: [Vec<ObjectGuid>; 5],
    /// The Highborne Summoners stored to throw at the freed Immol'thar when the force field drops.
    /// upstream: `m_luiHighborneSummonerGUIDs`.
    highborne_summoners: Vec<ObjectGuid>,
    /// Immol'thar, the captive the summoners charge once the force field falls. upstream:
    /// `m_npcEntryGuidStore[NPC_IMMOLTHAR]`.
    immolthar: Option<ObjectGuid>,
    /// Old Ironbark, stored so Zevrim's death can redeem (morph) him. upstream:
    /// `m_npcEntryGuidStore[NPC_OLD_IRONBARK]`.
    old_ironbark: Option<ObjectGuid>,
    /// Prince Tortheldrin, stored so Immol'thar's death turns him hostile. upstream:
    /// `m_npcEntryGuidStore[NPC_PRINCE_TORTHELDRIN]`.
    prince: Option<ObjectGuid>,
    /// Captain Kromcrush + Cho'rush, the two ogres who surrender when King Gordok falls (if still
    /// alive). upstream: `m_npcEntryGuidStore[NPC_CAPTAIN_KROMCRUSH/NPC_CHO_RUSH_THE_OBSERVER]`.
    kromcrush: Option<ObjectGuid>,
    chorush: Option<ObjectGuid>,
    /// Guard Slip'kik, stored so the King of the Gordok coronation can thaw him if the party froze
    /// him in the Fixed Trap instead of killing him. upstream:
    /// `m_npcEntryGuidStore[NPC_GUARD_SLIPKIK]`, read back by `GetSingleCreatureFromStorage`.
    slipkik: Option<ObjectGuid>,
    /// The three Dreadsteed ritual objects the raid keeps lit through the demon waves. upstream:
    /// the `GO_BELL/CANDLE/WHEEL` `m_goEntryGuidStore` entries + their `DreadsteedQuestObjects` AI.
    bell: RitualObject,
    candle: RitualObject,
    wheel: RitualObject,
    /// The candle's true caster — an invisible trap GO that holds Ritual Candle Aura. upstream:
    /// `GO_RITUAL_CANDLE_AURA` (`candleAura`).
    candle_aura: Option<ObjectGuid>,
    /// The ritual mob (the wave driver), despawned if the ritual fails. upstream:
    /// `m_npcEntryGuidStore[NPC_WARLOCK_DUMMY_INFERNAL]`.
    ritual_mob: Option<ObjectGuid>,
    /// Set once the raid first lights an object — it arms the snuff-out clock and the
    /// all-three-dark fail check (before that, the dark objects are just the intro, not a wipe).
    /// upstream: the `GetData == IN_PROGRESS && !J'eevee-alive` gate on the fail check.
    ritual_engaged: bool,
    /// Milliseconds until the ritual snuffs out a lit object. upstream: `m_uiDeactivateTimer`.
    deactivate_timer: u32,
    /// Door effects queued for the map. upstream: the inline `DoUseDoorOrButton` calls.
    pending: Vec<MapEffect>,
}

impl InstanceDireMaul {
    fn slot(&self, kind: u32) -> u32 {
        usize::try_from(kind)
            .ok()
            .and_then(|i| self.encounter.get(i).copied())
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn store_slot(&mut self, kind: u32, value: u32) {
        if let Some(slot) = usize::try_from(kind)
            .ok()
            .and_then(|i| self.encounter.get_mut(i))
        {
            *slot = value;
        }
    }

    /// Crumbles Alzzin's wall once. upstream: the `m_bWallDestroyed` guard.
    fn crumble_wall(&mut self) {
        if !self.wall_destroyed {
            self.wall_destroyed = true;
            self.pending
                .push(MapEffect::UseDoorOrButton(GO_CRUMBLE_WALL));
        }
    }

    /// Whether all five pylons are down. upstream: `CheckAllGeneratorsDestroyed`.
    fn all_pylons_destroyed(&self) -> bool {
        (TYPE_PYLON_1..=TYPE_PYLON_5).all(|pylon| self.slot(pylon) == ENCOUNTER_DONE)
    }

    /// Drops the force field and, while Immol'thar still lives, has the Highborne Summoners turn on
    /// him — one of them crying out as they charge. upstream: `ProcessForceFieldOpening`.
    fn process_force_field_opening(&mut self) {
        self.pending.push(MapEffect::UseDoorOrButton(GO_FORCEFIELD));

        // Immol'thar's slot reads DONE only once he is slain; while it does not, he is still the
        // imprisoned captive the summoners now assail.
        if self.slot(TYPE_IMMOLTHAR) == ENCOUNTER_DONE {
            return;
        }
        let summoners = std::mem::take(&mut self.highborne_summoners);
        if let Some(&first) = summoners.first() {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: first,
                text_id: SAY_KILL_IMMOLTHAR,
            });
        }
        // Each stored summoner charges the freed Immol'thar. upstream: the
        // `pSummoner->AI()->AttackStart(pImmolThar)` loop in `ProcessForceFieldOpening`.
        if let Some(victim) = self.immolthar {
            for attacker in summoners {
                self.pending
                    .push(MapEffect::CreatureAttackCreature { attacker, victim });
            }
        }
    }

    /// Applies the West Library door's current gating: barred outright (`GO_FLAG_NO_INTERACT`)
    /// while the group runs North-before-West, merely locked (`GO_FLAG_LOCKED`, Crescent Key)
    /// otherwise — always exactly one of the two bits set, the other cleared. upstream: the
    /// `DoToggleGameObjectFlags` pair in `OnPlayerEnter` and the `SetFlag`/`RemoveFlag` pair in
    /// `OnObjectCreate`'s `GO_WEST_LIBRARY_DOOR` arm (the same flips, phrased twice).
    fn gate_west_library_door(&mut self) {
        self.pending.push(MapEffect::SetGameObjectFlag {
            entry: GO_WEST_LIBRARY_DOOR,
            flag: GO_FLAG_NO_INTERACT,
            on: self.north_before_west,
        });
        self.pending.push(MapEffect::SetGameObjectFlag {
            entry: GO_WEST_LIBRARY_DOOR,
            flag: GO_FLAG_LOCKED,
            on: !self.north_before_west,
        });
    }

    /// Sorts the not-yet-grouped guards to the first unfinished generator they ward (within range).
    /// upstream: `SortPylonGuards` (lazily, on the first guard death).
    fn sort_pylon_guards(&mut self) {
        if self.unsorted_guards.is_empty() {
            return;
        }
        for (guid, x, y) in std::mem::take(&mut self.unsorted_guards) {
            let target = (0..5).find(|&i| {
                self.slot(TYPE_PYLON_1 + i) != ENCOUNTER_DONE
                    && GENERATOR_POSITIONS
                        .get(i as usize)
                        .is_some_and(|&(gx, gy)| {
                            (x - gx).powi(2) + (y - gy).powi(2) <= GUARD_SORT_RANGE.powi(2)
                        })
            });
            match target.and_then(|i| self.guard_groups.get_mut(i as usize)) {
                Some(group) => group.push(guid),
                None => self.unsorted_guards.push((guid, x, y)),
            }
        }
    }

    /// A grouped guard fell; the generator it warded falls when its set empties. upstream:
    /// `PylonGuardJustDied`.
    fn pylon_guard_died(&mut self, guid: ObjectGuid) {
        for i in 0..5u32 {
            if self.slot(TYPE_PYLON_1 + i) == ENCOUNTER_DONE {
                continue;
            }
            let emptied = match self.guard_groups.get_mut(i as usize) {
                Some(group) => group.iter().position(|&g| g == guid).map(|pos| {
                    group.swap_remove(pos);
                    group.is_empty()
                }),
                None => None,
            };
            if let Some(empty) = emptied {
                if empty {
                    self.set_data(TYPE_PYLON_1 + i, ENCOUNTER_DONE);
                }
                break;
            }
        }
    }
}

impl MapScript for InstanceDireMaul {
    #[expect(clippy::too_many_lines, reason = "one arm per encounter slot")]
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            // East: Zevrim's death redeems the captive Old Ironbark — he morphs into Ironbark the
            // Redeemed (who then opens the Conservatory door for the party via his own gossip).
            // upstream: the `case TYPE_ZEVRIM` arm (`UpdateEntry` + `DoScriptText` on stored Ironbark).
            TYPE_ZEVRIM => {
                if value == ENCOUNTER_DONE
                    && let Some(ironbark) = self.old_ironbark
                {
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: ironbark,
                        text_id: SAY_IRONBARK_REDEEM,
                    });
                    self.pending.push(MapEffect::MorphCreature {
                        guid: ironbark,
                        entry: NPC_IRONBARK_REDEEMED,
                    });
                }
                self.store_slot(kind, value);
            }
            // East: Alzzin crumbles the wall at 50% (SPECIAL) and again drops the vine on death.
            TYPE_ALZZIN => {
                if value == ENCOUNTER_DONE {
                    self.crumble_wall();
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_CORRUPT_VINE));
                    // Respawn the Felvine Shard loot objects behind the wall. upstream: the
                    // `DoRespawnGameObject(*itr)` loop over `m_lFelvineShardGUIDs` (one shard per
                    // entry, raised together by entry). Upstream passes no time and so takes the
                    // default MINUTE; they stand for an HOUR here, as every other script-raised
                    // loot chest does. See UPSTREAM_BUGS.md (Alzzin's Felvine Shards stand for one
                    // minute).
                    self.pending.push(MapEffect::RespawnGameObject {
                        entry: GO_FELVINE_SHARD,
                        despawn_secs: FELVINE_SHARD_STAND_SECS,
                    });
                } else if value == ENCOUNTER_SPECIAL {
                    self.crumble_wall();
                }
                self.store_slot(kind, value);
            }
            // West: Immol'thar's death springs the Prince's betrayal — Tortheldrin, the friendly
            // gaoler who had him imprisoned, turns hostile and his loot chest's protective aura is
            // removed. upstream: the `case TYPE_IMMOLTHAR` arm (`SetFactionTemporary` HOSTILE +
            // `GO_PRINCES_CHEST_AURA->Use`).
            TYPE_IMMOLTHAR => {
                if value == ENCOUNTER_DONE
                    && let Some(prince) = self.prince
                {
                    self.pending.push(MapEffect::MonsterScriptTextGuid {
                        guid: prince,
                        text_id: SAY_FREE_IMMOLTHAR,
                    });
                    self.pending.push(MapEffect::SetCreatureFactionTemporary {
                        guid: prince,
                        faction: FACTION_PRINCE_HOSTILE,
                        flags: PRINCE_HOSTILE_FLAGS,
                    });
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_PRINCES_CHEST_AURA));
                }
                self.store_slot(kind, value);
            }
            // North: King Gordok's death ends the Gordok tribute run — Captain Kromcrush and Cho'rush
            // surrender (turn friendly) if still alive, and Cho'rush hails the party and calls in
            // Mizzle the Crafty, the tribute goblin, started straight onto his
            // `creature_movement_template` path 0 (upstream's explicit `MoveWaypoint()` after the
            // summon), running and stripped of his gossip (`SetWalk(false)`, `RemoveFlag(
            // UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`): his throne walk's movement dbscripts carry
            // the whole tribute payoff —
            // point 1 his greeting (1435301), point 7 re-adding his gossip flag (1435307), and
            // point 8 respawning the Gordok Tribute chest (1435308, the chest's only spawner in the
            // DB). upstream: the `case TYPE_KING_GORDOK` arm (the `SetFactionTemporary` FRIENDLY +
            // `SummonCreature` → `MoveWaypoint()`). The "if alive" checks read each ogre's own slot
            // (DONE = killed); only Cho'rush's yell and faction sit behind his — Mizzle comes
            // whenever Cho'rush is in storage, so a kill-all-six run still gets its tribute chest.
            //
            // NOT A CODE GAP — the **Gordok ogre-suit** is fully data-driven and already works (like
            // Sneed's Shredder). The disguise — wearing the crafted suit to walk past the North-wing
            // ogres — rides the engine's `SPELL_AURA_FORCE_REACTION` system (the item's aura sets the
            // player's `forced_reactions`, which `creature_hostile_to_player` honours). The recipe
            // gossip is pure DB data the engine already runs: Knot Thimblejack's `gossip_menu_option`
            // rows for the two "teach me" options carry conditions 926/927 — `(skill 197/165 ≥ 275)
            // AND (quest 5518 rewarded) AND (lacks recipe 22813/22815)` — which `build_gossip`
            // evaluates, and `action_script_id` 566701/566702 (`dbscripts_on_gossip`, command 15
            // CAST_SPELL of 22814/22816) which `start_dbscript(ScriptKind::Gossip)` fires on select to
            // teach the recipe. Nothing belongs in this module. (Verified against the live DB; not
            // playtested end-to-end, which would need a character already holding quest 5518 + 275
            // skill.)
            TYPE_KING_GORDOK => {
                if value == ENCOUNTER_DONE {
                    if self.slot(TYPE_KROMCRUSH) != ENCOUNTER_DONE
                        && let Some(kromcrush) = self.kromcrush
                    {
                        self.pending.push(MapEffect::SetCreatureFactionTemporary {
                            guid: kromcrush,
                            faction: FACTION_OGRE_FRIENDLY,
                            flags: TEMPFACTION_RESTORE_RESPAWN,
                        });
                        // "only evade if required": Kromcrush goes home only when he is fighting.
                        self.pending
                            .push(MapEffect::EvadeCreatureIfEngaged(kromcrush));
                    }
                    if let Some(chorush) = self.chorush {
                        if self.slot(TYPE_CHORUSH) != ENCOUNTER_DONE {
                            self.pending.push(MapEffect::MonsterScriptTextGuid {
                                guid: chorush,
                                text_id: SAY_CHORUSH_KING_DEAD,
                            });
                            self.pending.push(MapEffect::SetCreatureFactionTemporary {
                                guid: chorush,
                                faction: FACTION_OGRE_FRIENDLY,
                                flags: TEMPFACTION_RESTORE_RESPAWN,
                            });
                            // Cho'rush evades whether or not he is fighting.
                            self.pending.push(MapEffect::EvadeCreature(chorush));
                        }
                        self.pending.push(MapEffect::SummonCreatureOnPath {
                            entry: NPC_MIZZLE_THE_CRAFTY,
                            position: MIZZLE_SPAWN,
                            despawn_ms: 0,
                            path_id: 0,
                            run: true,
                            remove_npc_flags: UNIT_NPC_FLAG_GOSSIP,
                            // `pOgre->SummonCreature(...)`: Cho'rush is Mizzle's spawner.
                            summoner: chorush,
                        });
                    }
                }
                self.store_slot(kind, value);
            }
            // West: Tendris Warpwood's death opens his door.
            TYPE_WARPWOOD => {
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_WARPWOOD_DOOR));
                }
                self.store_slot(kind, value);
            }
            // East pylons: clearing a pylon shuts off its Crystal Generator; the fifth drops the
            // force field around Immol'thar and looses the Highborne Summoners on him. upstream: the
            // `TYPE_PYLON_*` arm + `ProcessForceFieldOpening`.
            TYPE_PYLON_1..=TYPE_PYLON_5 => {
                self.store_slot(kind, value);
                if value == ENCOUNTER_DONE {
                    if let Some(&generator) =
                        GO_CRYSTAL_GENERATORS.get((kind - TYPE_PYLON_1) as usize)
                    {
                        self.pending.push(MapEffect::UseDoorOrButton(generator));
                    }
                    if self.all_pylons_destroyed() {
                        self.process_force_field_opening();
                    }
                }
            }
            // The Dreadsteed ritual: opening it (IN_PROGRESS, by event 8420) arms fresh, dark
            // braziers; failing it (all three dark, or a wipe) snuffs them out and despawns the wave
            // mob. upstream: the `case TYPE_DREADSTEED` arm (its `FAIL` cleanup loop).
            TYPE_DREADSTEED => {
                if value == ENCOUNTER_IN_PROGRESS || value == ENCOUNTER_FAIL {
                    self.bell.extinguish();
                    self.candle.extinguish();
                    self.wheel.extinguish();
                    self.ritual_engaged = false;
                    self.deactivate_timer = RITUAL_DEACTIVATE_MS;
                }
                if value == ENCOUNTER_FAIL
                    && let Some(mob) = self.ritual_mob.take()
                {
                    self.pending.push(MapEffect::ForcedDespawnCreature(mob));
                }
                self.store_slot(kind, value);
            }
            // Every other slot just records its state.
            _ => self.store_slot(kind, value),
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.slot(kind)
    }

    fn select_guid(&self, kind: u32) -> Option<ObjectGuid> {
        // [`GuardSlipkikTrigger`]'s `map_select_guid(NPC_GUARD_SLIPKIK)` reaches the frozen guard.
        // upstream: `GetSingleCreatureFromStorage(NPC_GUARD_SLIPKIK)`.
        match kind {
            NPC_GUARD_SLIPKIK => self.slipkik,
            _ => None,
        }
    }

    fn check_condition_criteria_meet(&self, condition_id: u32) -> bool {
        // The Gordok Tribute chest's loot tier is gated on how many of the six North-wing tribute
        // bosses are still alive when King Gordok is turned in: the instance-script condition id
        // (0 = none alive … 6 = all six) must equal that count. upstream: `CheckConditionCriteriaMeet`'s
        // `INSTANCE_CONDITION_ID_NORMAL_MODE..HARD_MODE_6` cases.
        let alive = [
            TYPE_MOLDAR,
            TYPE_FENGUS,
            TYPE_SLIPKIK,
            TYPE_KROMCRUSH,
            TYPE_CHORUSH,
            TYPE_STOMPER_KREEG,
        ]
        .into_iter()
        .filter(|&boss| self.slot(boss) != ENCOUNTER_DONE)
        .count();
        u32::try_from(alive).is_ok_and(|alive| condition_id == alive)
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, position: Position) {
        // Remember each pylon guard (with its spawn position) so it can be grouped to a generator on
        // the first guard death. upstream: OnCreatureCreate → `m_lGeneratorGuardGUIDs`.
        if entry == NPC_ARCANE_ABERRATION || entry == NPC_MANA_REMNANT {
            self.unsorted_guards.push((guid, position.x, position.y));
        }
        // Remember each Highborne Summoner so the force field's fall can throw them at Immol'thar.
        // upstream: OnCreatureCreate → `m_luiHighborneSummonerGUIDs`.
        if entry == NPC_HIGHBORNE_SUMMONER {
            self.highborne_summoners.push(guid);
        }
        if entry == NPC_IMMOLTHAR {
            self.immolthar = Some(guid);
        }
        // Mizzle the Crafty exists only as King Gordok's tribute summon, made an active object so
        // his walk to the throne runs with no player in sight. upstream: the `TYPE_KING_GORDOK`
        // arm's `SummonCreature(NPC_MIZZLE_THE_CRAFTY, …, TEMPSPAWN_DEAD_DESPAWN, 0, true)`.
        if entry == NPC_MIZZLE_THE_CRAFTY {
            self.pending.push(MapEffect::MakeActiveObject(guid));
        }
        // Remember Old Ironbark so Zevrim's death can redeem him. upstream: OnCreatureCreate →
        // `m_npcEntryGuidStore[NPC_OLD_IRONBARK]`.
        if entry == NPC_OLD_IRONBARK {
            self.old_ironbark = Some(guid);
        }
        // Remember Prince Tortheldrin so Immol'thar's death can turn him hostile. upstream:
        // OnCreatureCreate → `m_npcEntryGuidStore[NPC_PRINCE_TORTHELDRIN]`.
        // A prince (re)spawning after Immol'thar fell is hostile from the start. upstream:
        // OnCreatureCreate — `if (m_auiEncounter[TYPE_IMMOLTHAR] == DONE)
        // SetFactionTemporary(FACTION_HOSTILE, …)`.
        if entry == NPC_PRINCE_TORTHELDRIN {
            self.prince = Some(guid);
            if self.slot(TYPE_IMMOLTHAR) == ENCOUNTER_DONE {
                self.pending.push(MapEffect::SetCreatureFactionTemporary {
                    guid,
                    faction: FACTION_PRINCE_HOSTILE,
                    flags: PRINCE_HOSTILE_FLAGS,
                });
            }
        }
        // Remember the two ogres who surrender when King Gordok dies. upstream: OnCreatureCreate →
        // `m_npcEntryGuidStore[NPC_CAPTAIN_KROMCRUSH/NPC_CHO_RUSH_THE_OBSERVER]`.
        match entry {
            NPC_CAPTAIN_KROMCRUSH => self.kromcrush = Some(guid),
            NPC_CHO_RUSH_THE_OBSERVER => self.chorush = Some(guid),
            // Remember Slip'kik so the coronation's trigger spell can thaw a trapped one.
            // upstream: OnCreatureCreate → `m_npcEntryGuidStore[NPC_GUARD_SLIPKIK]`.
            NPC_GUARD_SLIPKIK => self.slipkik = Some(guid),
            // The Dreadsteed wave mob, so a failed ritual can despawn it. upstream:
            // `m_npcEntryGuidStore[NPC_WARLOCK_DUMMY_INFERNAL]`.
            NPC_WARLOCK_DUMMY_INFERNAL => self.ritual_mob = Some(guid),
            _ => {}
        }
    }

    fn on_creature_death(&mut self, entry: u32, guid: ObjectGuid) {
        // A pylon guard's death: group the guards (lazily) and fell the generator whose set empties.
        // upstream: OnCreatureDeath → `SortPylonGuards()` then `PylonGuardJustDied()`.
        if entry == NPC_ARCANE_ABERRATION || entry == NPC_MANA_REMNANT {
            self.sort_pylon_guards();
            self.pylon_guard_died(guid);
            return;
        }
        // upstream: OnCreatureDeath records each wing boss / ogre guard's slot.
        let kind = match entry {
            NPC_ZEVRIM_THORNHOOF => TYPE_ZEVRIM,
            NPC_IRONBARK_REDEEMED => TYPE_IRONBARK,
            NPC_TENDRIS_WARPWOOD => TYPE_WARPWOOD,
            NPC_IMMOLTHAR => TYPE_IMMOLTHAR,
            NPC_LORD_HELNURATH => TYPE_DREADSTEED,
            NPC_KING_GORDOK => TYPE_KING_GORDOK,
            NPC_GUARD_MOLDAR => TYPE_MOLDAR,
            NPC_GUARD_FENGUS => TYPE_FENGUS,
            NPC_GUARD_SLIPKIK => TYPE_SLIPKIK,
            NPC_CAPTAIN_KROMCRUSH => TYPE_KROMCRUSH,
            NPC_CHO_RUSH_THE_OBSERVER => TYPE_CHORUSH,
            NPC_STOMPER_KREEG => TYPE_STOMPER_KREEG,
            _ => return,
        };
        self.set_data(kind, ENCOUNTER_DONE);
    }

    fn on_object_create(&mut self, entry: u32, guid: ObjectGuid) {
        // Remember the Dreadsteed ritual objects so the ritual can pulse their auras (and the candle's
        // invisible aura-caster trap). upstream: OnObjectCreate → `m_goEntryGuidStore`.
        match entry {
            // A freshly spawned West Library door gets the current gating applied. upstream:
            // OnObjectCreate's `GO_WEST_LIBRARY_DOOR` `SetFlag`/`RemoveFlag` pair.
            GO_WEST_LIBRARY_DOOR => self.gate_west_library_door(),
            GO_BELL_OF_DETHMOORA => self.bell.guid = Some(guid),
            GO_DOOMSDAY_CANDLE => self.candle.guid = Some(guid),
            GO_WHEEL_OF_BLACK_MARCH => self.wheel.guid = Some(guid),
            GO_RITUAL_CANDLE_AURA => self.candle_aura = Some(guid),
            _ => {}
        }
    }

    fn on_object_use(&mut self, entry: u32, _guid: ObjectGuid, user: ObjectGuid) {
        // Lighting a ritual object starts it pulsing its survival aura on this player, and arms the
        // snuff-out/fail logic the first time. upstream: `DreadsteedQuestObjects::OnUse`.
        let object = match entry {
            GO_BELL_OF_DETHMOORA => &mut self.bell,
            GO_DOOMSDAY_CANDLE => &mut self.candle,
            GO_WHEEL_OF_BLACK_MARCH => &mut self.wheel,
            _ => return,
        };
        object.light(user);
        self.ritual_engaged = true;
    }

    fn on_player_enter_at(
        &mut self,
        _player: ObjectGuid,
        position: Position,
        _quest_status: &dyn Fn(u32) -> u8,
    ) {
        // Figure out where the player entered, to gate the West Library door accordingly: within
        // 20 yd 2D of the North entrance while Tendris Warpwood still lives means the group runs
        // North before West, and the shortcut is barred outright rather than merely locked.
        // upstream: `instance_dire_maul::OnPlayerEnter`.
        let (nx, ny) = NORTH_ENTRANCE;
        let near_north =
            (position.x - nx).powi(2) + (position.y - ny).powi(2) <= NORTH_ENTRANCE_RANGE.powi(2);
        self.north_before_west = near_north && self.slot(TYPE_WARPWOOD) != ENCOUNTER_DONE;
        self.gate_west_library_door();
    }

    fn on_player_leave(&mut self, player: ObjectGuid) {
        // Strip the King of the Gordok crown from a departing player, so the ogre-friendliness
        // (and Mizzle's crowning gate) cannot leak into a fresh tribute run. Queued
        // unconditionally — the effect is a no-op without the aura, matching upstream's `HasAura`
        // guard. upstream: `instance_dire_maul::OnPlayerLeave`
        // (`RemoveAurasDueToSpell(SPELL_KING_OF_GORDOK)`).
        self.pending.push(MapEffect::RemoveCreatureAura {
            guid: player,
            spell: SPELL_KING_OF_GORDOK,
        });
    }

    fn update(&mut self, diff: u32) {
        // The ritual objects only pulse while the Dreadsteed event is underway. upstream: the
        // `DreadsteedQuestObjects` tick (the objects despawn outside IN_PROGRESS).
        if self.slot(TYPE_DREADSTEED) != ENCOUNTER_IN_PROGRESS {
            return;
        }
        // Each object casts through the player who lit it, as its temporary caster with no victim
        // (`m_go->CastSpell(target, nullptr, spellId, TRIGGERED_OLD_TRIGGERED)`), so the pulse is
        // that player's. The candle pulses from its invisible aura trap alone, so with no trap it
        // casts nothing. upstream: `go_dreadsteed_quest_objects::UpdateAI` (:269-276) — which also
        // gates the bell and the wheel on the trap; they pulse here whatever the trap does:
        // UPSTREAM_BUGS.md (The Dire Maul bell and wheel pulse only while the candle's aura trap
        // exists).
        let candle_caster = self.candle_aura;
        if let (Some(target), Some(object)) = (self.bell.tick(diff), self.bell.guid) {
            self.pending.push(MapEffect::GameObjectCastSpellAs {
                object,
                temporary_caster: target,
                spell: SPELL_RITUAL_BELL_AURA,
            });
        }
        if let (Some(target), Some(object)) = (self.wheel.tick(diff), self.wheel.guid) {
            self.pending.push(MapEffect::GameObjectCastSpellAs {
                object,
                temporary_caster: target,
                spell: SPELL_BLACK_MARCH_BLESSING,
            });
        }
        if let (Some(target), Some(object)) = (self.candle.tick(diff), candle_caster) {
            self.pending.push(MapEffect::GameObjectCastSpellAs {
                object,
                temporary_caster: target,
                spell: SPELL_RITUAL_CANDLE_AURA,
            });
        }
        // Once the raid has engaged the braziers, the ritual snuffs one out on a clock; the raid
        // must relight it. If all three ever go dark at once, the ritual fails. upstream: the wave
        // mob's `m_uiDeactivateTimer` + `instance_dire_maul::Update`'s all-dark check.
        if !self.ritual_engaged {
            return;
        }
        if self.deactivate_timer <= diff {
            self.deactivate_timer = RITUAL_DEACTIVATE_MS;
            for object in [&mut self.bell, &mut self.wheel, &mut self.candle] {
                if object.active {
                    object.extinguish();
                    break;
                }
            }
        } else {
            self.deactivate_timer -= diff;
        }
        if !self.bell.active && !self.wheel.active && !self.candle.active {
            self.set_data(TYPE_DREADSTEED, ENCOUNTER_FAIL);
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// The Dreadsteed ritual's two `SEND_EVENT` triggers (`event_spells_warlock_dreadsteed`), bound per
/// event id so the (event-id-less) [`EventCtx`] knows which one fired.
///
/// `EVENT_ID_SUMMON_JEEVEE` opens the ritual: while the encounter is fresh (`NOT_STARTED`) or was
/// failed, it summons the ritual mob — `NPC_WARLOCK_DUMMY_INFERNAL`, whose wave AI drives the
/// summoning — and J'eevee onto her path 1 (whose movement scripts raise and light the Bell, Wheel
/// and Candle, speak her lines and finally despawn her), then marks `TYPE_DREADSTEED`
/// `IN_PROGRESS` and lets the event's DB script run.
///
/// `EVENT_ID_SUMMON_DREADSTEED` closes it: once the wave AI has reached `SPECIAL`, it marks the
/// encounter `DONE` and lets the DB script spawn the Dreadsteed itself.
///
/// Any other firing — a refused jar, Glyphs used before the waves are through, a non-player
/// source — consumes the event, so its DB script does not run either.
///
/// upstream: `ProcessEventId_event_spells_warlock_dreadsteed` (its `bool` return).
pub struct DreadsteedRitualEvent {
    /// Which of the two ritual events this binding fires for.
    pub event_id: u32,
}

impl EventScript for DreadsteedRitualEvent {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        let _ = self.process_event(ctx);
    }

    fn process_event(&self, ctx: &mut EventCtx<'_>) -> bool {
        // upstream: `if (bIsStart && pSource->GetTypeId() == TYPEID_PLAYER)`.
        if !ctx.source().is_player() {
            return true;
        }
        let state = ctx.map_get_data(TYPE_DREADSTEED);
        match self.event_id {
            EVENT_ID_SUMMON_JEEVEE if state == ENCOUNTER_NOT_STARTED || state == ENCOUNTER_FAIL => {
                ctx.summon_at(
                    NPC_WARLOCK_DUMMY_INFERNAL,
                    RITUAL_SUMMON_SPOT,
                    TempSpawn::dead(),
                    None,
                    None,
                );
                // "J'eevee starts on path 1 here. Path 0 is for Scholomance event." Summoned
                // running, as an active object. upstream: `SummonCreature(NPC_JEEVEE, …,
                // TEMPSPAWN_DEAD_DESPAWN, 0, true, true)` + `MoveWaypoint(1)`.
                let jeevee = ctx.summon_on_path(
                    NPC_JEEVEE,
                    RITUAL_SUMMON_SPOT,
                    TempSpawn::dead(),
                    JEEVEE_RITUAL_PATH,
                    true,
                );
                ctx.make_active_object(jeevee);
                ctx.map_set_data(TYPE_DREADSTEED, ENCOUNTER_IN_PROGRESS);
                // "allow the rest to be handled by dbscript"
                false
            }
            EVENT_ID_SUMMON_DREADSTEED if state == ENCOUNTER_SPECIAL => {
                ctx.map_set_data(TYPE_DREADSTEED, ENCOUNTER_DONE);
                // "rest is done by DBscript"
                false
            }
            _ => true,
        }
    }
}

/// `npc_warlock_mount_ritual` — the ritual mob (entry 14501) summoned by event 8420, driving the
/// Dreadsteed summoning as a fixed timeline (it never moves or fights). After an initial delay it
/// plays a start beat, then runs ten demon waves — each a `dbscripts_on_relay` script (one per
/// `SUMMON_WAVES_RELAY_SCRIPT_START_ID + n`) that summons a pack of Xorothian Imps and a Dread Guard
/// around the room, the mob being their summoner — and finally teleports the survivors out and marks
/// `TYPE_DREADSTEED` `SPECIAL`, letting event 8428 finish the quest.
///
/// (Still to come, on the `go_dreadsteed_quest_objects` GameObject-AI slice: the per-wave
/// ritual-symbol glow, the circle/portal refresh on ritual start, and the pulsing bell/candle/wheel
/// objects the mob periodically deactivates — the encounter's fail condition.)
///
/// upstream: `npc_warlock_mount_ritualAI` (a `Scripted_NoMovementAI`).
#[derive(Default)]
pub struct WarlockMountRitualAi {
    /// The ritual phase: 0 = initial delay, 1 = start beat, 2..=10 = waves, 11 = cleanup.
    /// upstream: `m_uiPhase`.
    phase: u8,
    /// Milliseconds until the phase advances. upstream: `m_uiPhaseTimer`.
    phase_timer: u32,
    /// Every demon the wave relays summoned (this mob is their summoner), teleported out at the
    /// end. upstream: `m_luiSummonedMobGUIDs`.
    summoned: Vec<ObjectGuid>,
}

impl WarlockMountRitualAi {
    /// Teleports the surviving demons out (with their parting line) and despawns the rest.
    /// upstream: the `case 11` cleanup loop (`SPELL_TELEPORT` + `SAY_UNSUMMON_DEMON` + `ForcedDespawn`).
    fn unsummon_demons(&mut self, ctx: &mut ScriptCtx<'_>) {
        for &demon in &self.summoned {
            if ctx.unit_alive(demon) {
                // upstream: `pSummoned->CastSpell(pSummoned, SPELL_TELEPORT,
                // TRIGGERED_OLD_TRIGGERED)` (dire_maul.cpp:174).
                ctx.creature_cast_triggered_at_self(demon, SPELL_TELEPORT);
                ctx.creature_text(demon, SAY_UNSUMMON_DEMON, None);
            }
        }
        ctx.despawn_summons();
        self.summoned.clear();
    }
}

impl CreatureScript for WarlockMountRitualAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.phase = 0;
        self.phase_timer = RITUAL_INITIAL_DELAY_MS;
        self.summoned.clear();
    }

    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // The wave relays summon with this mob as the summoner, so each demon reports here.
        self.summoned.push(summon);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.phase_timer > diff {
            self.phase_timer -= diff;
            return;
        }
        // The timer has elapsed: act on the current phase, then advance. Phase 0 (the initial
        // delay) and any phase past cleanup fall to the wildcard — they leave the timer at its
        // sub-`diff` value so the next phase fires next tick, exactly as upstream.
        match self.phase {
            1 => {
                // upstream: ProcessDreadsteedRitualStart — the circle/portal refresh rides the GO slice.
                self.phase_timer = RITUAL_START_BEAT_MS;
            }
            2..=9 => {
                self.phase_timer = RITUAL_WAVE_INTERVAL_MS;
                ctx.start_relay(SUMMON_WAVES_RELAY_SCRIPT_START_ID + u32::from(self.phase) - 1);
            }
            10 => {
                self.phase_timer = RITUAL_FINAL_WAVE_MS;
                ctx.start_relay(SUMMON_WAVES_RELAY_SCRIPT_START_ID + 9);
            }
            11 => {
                self.unsummon_demons(ctx);
                ctx.map_set_data(TYPE_DREADSTEED, ENCOUNTER_SPECIAL);
                ctx.despawn();
            }
            _ => {}
        }
        self.phase += 1;
    }
}

/// The repaired **Fixed Trap** (179512) at the head of the North wing: while it is spawned it polls
/// for Guard Slip'kik within half a yard and, when he steps on it, springs on him — the trap uses
/// ITSELF on him (casting its `data3` 5249 Ice Lock), he says "Doh!", evades home, becomes immune to
/// players and takes the hostile faction until he respawns, and the trap is spent.
///
/// The trap spawns dormant (`spawntimesecs -7200`) and is raised by quest 1193 "A Broken Trap"; its
/// `data2` diameter is 0, so the generic proximity-trap engine never fires it and this AI is the
/// only thing that can. Slip'kik's spawn sits 18.3 yards away, so the party has to lure him on.
///
/// Freezing him instead of killing him is what preserves a Gordok Tribute tier: the tribute loot
/// condition counts how many of the six North-wing bosses are still ALIVE. His thaw rides
/// [`GuardSlipkikTrigger`].
///
/// Upstream declines the extra "`UnitFlags` 16" its own comment mentions (purpose unknown); so does
/// this.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/instance_dire_maul.cpp`
/// [`go_ai_fixed_trap`] (`:637-660`)
pub struct GoFixedTrap;

impl GameObjectScript for GoFixedTrap {
    fn update(&self, ctx: &mut GoSpawnCtx<'_>, _diff: u32) {
        // Sniffs show the trap reacts to Guard Slip'kik and nobody else.
        let Some(slipkik) = ctx.nearest_creature(NPC_GUARD_SLIPKIK, FIXED_TRAP_CATCH_RANGE) else {
            return;
        };
        ctx.use_by(slipkik);
        ctx.creature_script_text(slipkik, SAY_SLIPKIK_TRAP, None);
        ctx.evade_creature_home(slipkik);
        ctx.set_creature_unit_flag(slipkik, UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        // `TEMPFACTION_RESTORE_RESPAWN` is precisely our respawn semantics: a respawn re-reads the
        // creature template, which carries his real faction (45).
        ctx.set_creature_faction_temporary(
            slipkik,
            FACTION_PRINCE_HOSTILE,
            TEMPFACTION_RESTORE_RESPAWN,
        );
        ctx.despawn_self();
    }
}

/// **Guard Slip'kik Trigger** (31770) — the server-side spell King of the Gordok (22799) fires from
/// its effect 2 when a player is crowned. It thaws a Slip'kik the Fixed Trap froze, putting him back
/// on the ogre faction (45, his own `creature_template` value) so the coronation's ogre-friendliness
/// covers him like every other surviving guard. A no-op when he was never trapped — he is already
/// faction 45.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/instance_dire_maul.cpp`
/// [`GuardSlipkikTrigger`] (`:672-682`)
pub struct GuardSlipkikTrigger;

impl SpellScript for GuardSlipkikTrigger {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        if let Some(slipkik) = ctx.map_select_guid(NPC_GUARD_SLIPKIK) {
            ctx.set_creature_faction(slipkik, FACTION_OGRE);
        }
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, MapEffect, MapScript,
    };

    use world_core::entities::Position;
    use world_core::world::TEMPFACTION_RESTORE_RESPAWN;

    use super::{
        FACTION_OGRE, FACTION_OGRE_FRIENDLY, FACTION_PRINCE_HOSTILE, FIXED_TRAP_CATCH_RANGE,
        GENERATOR_POSITIONS, GO_BELL_OF_DETHMOORA, GO_DOOMSDAY_CANDLE, GO_FELVINE_SHARD,
        GO_FLAG_LOCKED, GO_FLAG_NO_INTERACT, GO_FORCEFIELD, GO_PRINCES_CHEST_AURA,
        GO_RITUAL_CANDLE_AURA, GO_WARPWOOD_DOOR, GO_WEST_LIBRARY_DOOR, GO_WHEEL_OF_BLACK_MARCH,
        InstanceDireMaul, NORTH_ENTRANCE, NPC_ARCANE_ABERRATION, NPC_CAPTAIN_KROMCRUSH,
        NPC_CHO_RUSH_THE_OBSERVER, NPC_GUARD_SLIPKIK, NPC_HIGHBORNE_SUMMONER, NPC_IMMOLTHAR,
        NPC_IRONBARK_REDEEMED, NPC_KING_GORDOK, NPC_MIZZLE_THE_CRAFTY, NPC_OLD_IRONBARK,
        NPC_PRINCE_TORTHELDRIN, NPC_TENDRIS_WARPWOOD, NPC_WARLOCK_DUMMY_INFERNAL,
        NPC_ZEVRIM_THORNHOOF, RITUAL_DEACTIVATE_MS, SAY_KILL_IMMOLTHAR, SAY_SLIPKIK_TRAP,
        SPELL_KING_OF_GORDOK, SPELL_RITUAL_BELL_AURA, SPELL_RITUAL_CANDLE_AURA, TYPE_ALZZIN,
        TYPE_CHORUSH, TYPE_DREADSTEED, TYPE_FENGUS, TYPE_IRONBARK, TYPE_KROMCRUSH, TYPE_MOLDAR,
        TYPE_PYLON_1, TYPE_PYLON_5, TYPE_SLIPKIK, TYPE_STOMPER_KREEG, UNIT_FLAG_IMMUNE_TO_PLAYER,
        UNIT_NPC_FLAG_GOSSIP,
    };

    /// The two library-door gating effects queued last, as `(no_interact_on, locked_on)`.
    fn library_door_gating(effects: &[MapEffect]) -> (Option<bool>, Option<bool>) {
        let bit = |flag_bit: u32| {
            effects.iter().rev().find_map(|e| match *e {
                MapEffect::SetGameObjectFlag { entry, flag, on }
                    if entry == GO_WEST_LIBRARY_DOOR && flag == flag_bit =>
                {
                    Some(on)
                }
                _ => None,
            })
        };
        (bit(GO_FLAG_NO_INTERACT), bit(GO_FLAG_LOCKED))
    }

    fn at(x: f32, y: f32) -> Position {
        Position {
            map: 429,
            zone: 0,
            x,
            y,
            z: 0.0,
            orientation: 0.0,
        }
    }

    #[test]
    fn king_gordoks_death_makes_the_surviving_ogres_surrender_and_calls_mizzle() {
        // Arrange: Captain Kromcrush and Cho'rush are still alive (a tribute run).
        let mut dm = InstanceDireMaul::default();
        let kromcrush = shared::ObjectGuid::from_raw(50);
        let chorush = shared::ObjectGuid::from_raw(51);
        dm.on_creature_create(NPC_CAPTAIN_KROMCRUSH, kromcrush, at(0.0, 0.0));
        dm.on_creature_create(NPC_CHO_RUSH_THE_OBSERVER, chorush, at(0.0, 0.0));

        // Act: King Gordok dies.
        dm.on_creature_death(NPC_KING_GORDOK, shared::ObjectGuid::EMPTY);

        // Assert: both ogres turn friendly, Cho'rush hails the party, and Mizzle is summoned.
        let effects = dm.take_effects();
        let friendly = |guid| {
            effects.iter().any(|e| {
                matches!(
                    e,
                    MapEffect::SetCreatureFactionTemporary { guid: g, faction, flags }
                        if *g == guid
                            && *faction == FACTION_OGRE_FRIENDLY
                            && *flags == TEMPFACTION_RESTORE_RESPAWN
                )
            })
        };
        assert!(friendly(kromcrush));
        assert!(friendly(chorush));
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptTextGuid { guid, .. } if *guid == chorush
        )));
        // Mizzle must be summoned ON his template path 0 — its point-8 movement dbscript is the
        // Gordok Tribute chest's only spawner; a pathless summon breaks the tribute run. He runs
        // it, and without his gossip until point 7 gives it back.
        // upstream: instance_dire_maul.cpp `case TYPE_KING_GORDOK` —
        // `RemoveFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP)`, `SetWalk(false)`, `MoveWaypoint()`.
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::SummonCreatureOnPath {
                entry,
                path_id: 0,
                run: true,
                remove_npc_flags: UNIT_NPC_FLAG_GOSSIP,
                summoner,
                ..
            } if *entry == NPC_MIZZLE_THE_CRAFTY && *summoner == chorush
        )));
        // Kromcrush goes home only if he is fighting; Cho'rush always does.
        // upstream: `if (pOgre->GetVictim()) pOgre->AI()->EnterEvadeMode();` for Kromcrush, an
        // unconditional `pOgre->AI()->EnterEvadeMode()` for Cho'rush (:330-344).
        assert!(effects.contains(&MapEffect::EvadeCreatureIfEngaged(kromcrush)));
        assert!(effects.contains(&MapEffect::EvadeCreature(chorush)));
    }

    #[test]
    fn king_gordoks_death_calls_mizzle_even_when_chorush_was_killed() {
        // upstream: instance_dire_maul.cpp `case TYPE_KING_GORDOK` — only the yell/faction/evade sit
        // behind `pOgre->IsAlive()`; Mizzle is summoned whenever Cho'rush is in storage.
        let mut dm = InstanceDireMaul::default();
        let chorush = shared::ObjectGuid::from_raw(51);
        dm.on_creature_create(NPC_CHO_RUSH_THE_OBSERVER, chorush, at(0.0, 0.0));
        dm.on_creature_death(NPC_CHO_RUSH_THE_OBSERVER, chorush);
        let _ = dm.take_effects();

        dm.on_creature_death(NPC_KING_GORDOK, shared::ObjectGuid::EMPTY);

        let effects = dm.take_effects();
        assert!(
            effects.iter().any(|e| matches!(
                e,
                MapEffect::SummonCreatureOnPath { entry, path_id, .. }
                    if *entry == NPC_MIZZLE_THE_CRAFTY && *path_id == 0
            )),
            "Mizzle must be summoned after a kill-all tribute run: {effects:?}"
        );
        assert!(!effects.iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureFactionTemporary { guid, .. } if *guid == chorush
        )));
    }

    #[test]
    fn immolthars_death_springs_prince_tortheldrins_betrayal() {
        // Arrange: Prince Tortheldrin stands by as a friendly gaoler.
        let mut dm = InstanceDireMaul::default();
        let prince = shared::ObjectGuid::from_raw(99);
        dm.on_creature_create(NPC_PRINCE_TORTHELDRIN, prince, at(0.0, 0.0));

        // Act: Immol'thar — whom the Prince had imprisoned — is slain.
        dm.on_creature_death(NPC_IMMOLTHAR, shared::ObjectGuid::EMPTY);

        // Assert: the Prince taunts the party, turns hostile, and his chest's aura is removed.
        let effects = dm.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureFactionTemporary { guid, faction, flags }
                if *guid == prince
                    && *faction == FACTION_PRINCE_HOSTILE
                    && *flags == super::PRINCE_HOSTILE_FLAGS
        )));
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptTextGuid { guid, .. } if *guid == prince
        )));
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_PRINCES_CHEST_AURA)));

        // Act: the prince respawns with Immol'thar still dead.
        let respawned = shared::ObjectGuid::from_raw(100);
        dm.on_creature_create(NPC_PRINCE_TORTHELDRIN, respawned, at(0.0, 0.0));

        // Assert: he comes back hostile. upstream: OnCreatureCreate's `TYPE_IMMOLTHAR == DONE` arm.
        assert!(dm.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::SetCreatureFactionTemporary { guid, faction, flags }
                if *guid == respawned
                    && *faction == FACTION_PRINCE_HOSTILE
                    && *flags == super::PRINCE_HOSTILE_FLAGS
        )));
    }

    #[test]
    fn zevrims_death_redeems_old_ironbark() {
        // Arrange: Old Ironbark is held captive in the Conservatory.
        let mut dm = InstanceDireMaul::default();
        let ironbark = shared::ObjectGuid::from_raw(42);
        dm.on_creature_create(NPC_OLD_IRONBARK, ironbark, at(0.0, 0.0));

        // Act: Zevrim Thornhoof dies.
        dm.on_creature_death(NPC_ZEVRIM_THORNHOOF, shared::ObjectGuid::EMPTY);

        // Assert: Ironbark thanks the party and morphs into the Redeemed form.
        let effects = dm.take_effects();
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::MorphCreature { guid, entry } if *guid == ironbark && *entry == NPC_IRONBARK_REDEEMED
        )));
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptTextGuid { guid, .. } if *guid == ironbark
        )));

        // The Redeemed's own death records the Ironbark slot.
        dm.on_creature_death(NPC_IRONBARK_REDEEMED, ironbark);
        assert_eq!(dm.get_data(TYPE_IRONBARK), ENCOUNTER_DONE);
    }

    #[test]
    fn tendris_death_opens_the_warpwood_door() {
        let mut dm = InstanceDireMaul::default();
        dm.on_creature_death(NPC_TENDRIS_WARPWOOD, shared::ObjectGuid::EMPTY);
        assert!(
            dm.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_WARPWOOD_DOOR))
        );
    }

    #[test]
    fn entering_by_the_north_entrance_bars_the_west_library_door() {
        // Arrange: a fresh instance — Tendris Warpwood still lives.
        let mut dm = InstanceDireMaul::default();

        // Act: a player enters within 20 yd 2D of the North entrance.
        let (nx, ny) = NORTH_ENTRANCE;
        dm.on_player_enter_at(
            shared::ObjectGuid::from_raw(1),
            at(nx + 3.0, ny - 4.0),
            &|_| 0,
        );

        // Assert: the shortcut is barred outright — NO_INTERACT set, LOCKED cleared.
        assert_eq!(
            library_door_gating(&dm.take_effects()),
            (Some(true), Some(false))
        );
    }

    #[test]
    fn entering_elsewhere_leaves_the_west_library_door_merely_locked() {
        // Arrange: a fresh instance.
        let mut dm = InstanceDireMaul::default();

        // Act: a player enters far from the North entrance (a West-first group).
        dm.on_player_enter_at(shared::ObjectGuid::from_raw(2), at(-200.0, 500.0), &|_| 0);

        // Assert: the door is merely Crescent-Key locked — LOCKED set, NO_INTERACT cleared.
        assert_eq!(
            library_door_gating(&dm.take_effects()),
            (Some(false), Some(true))
        );
    }

    #[test]
    fn the_north_entrance_stops_barring_the_door_once_warpwood_is_dead() {
        // Arrange: Tendris Warpwood has been slain.
        let mut dm = InstanceDireMaul::default();
        dm.on_creature_death(NPC_TENDRIS_WARPWOOD, shared::ObjectGuid::EMPTY);
        let _ = dm.take_effects();

        // Act: a player enters by the North entrance.
        let (nx, ny) = NORTH_ENTRANCE;
        dm.on_player_enter_at(shared::ObjectGuid::from_raw(3), at(nx, ny), &|_| 0);

        // Assert: with Warpwood done the door is only locked, never barred.
        assert_eq!(
            library_door_gating(&dm.take_effects()),
            (Some(false), Some(true))
        );
    }

    #[test]
    fn a_freshly_spawned_west_library_door_gets_the_current_gating() {
        // Arrange: a North-first group has set the barred gating.
        let mut dm = InstanceDireMaul::default();
        let (nx, ny) = NORTH_ENTRANCE;
        dm.on_player_enter_at(shared::ObjectGuid::from_raw(4), at(nx, ny), &|_| 0);
        let _ = dm.take_effects();

        // Act: the West Library door spawns.
        dm.on_object_create(GO_WEST_LIBRARY_DOOR, shared::ObjectGuid::from_raw(5));

        // Assert: the barred gating is re-applied to the fresh spawn.
        assert_eq!(
            library_door_gating(&dm.take_effects()),
            (Some(true), Some(false))
        );
    }

    #[test]
    fn a_leaving_player_sheds_the_king_of_the_gordok_crown() {
        // Arrange: any player on the map (the strip is unconditional, like upstream's remove).
        let mut dm = InstanceDireMaul::default();
        let player = shared::ObjectGuid::from_raw(6);

        // Act: the player leaves the map.
        dm.on_player_leave(player);

        // Assert: the crown aura is removed from the departing player.
        assert!(dm.take_effects().contains(&MapEffect::RemoveCreatureAura {
            guid: player,
            spell: SPELL_KING_OF_GORDOK,
        }));
    }

    #[test]
    fn the_gordok_tribute_condition_tracks_the_alive_boss_count() {
        // Arrange: a fresh instance — all six North-wing tribute bosses still alive.
        let mut dm = InstanceDireMaul::default();

        // Act + Assert: only the "six alive" condition (6) holds.
        assert!(dm.check_condition_criteria_meet(6));
        assert!(!dm.check_condition_criteria_meet(0));
        assert!(!dm.check_condition_criteria_meet(3));

        // Killing three of them leaves three alive — now only condition 3 holds.
        dm.set_data(TYPE_MOLDAR, ENCOUNTER_DONE);
        dm.set_data(TYPE_FENGUS, ENCOUNTER_DONE);
        dm.set_data(TYPE_SLIPKIK, ENCOUNTER_DONE);
        assert!(dm.check_condition_criteria_meet(3));
        assert!(!dm.check_condition_criteria_meet(6));

        // Killing all six (normal-mode tribute) leaves none — only condition 0 holds.
        dm.set_data(TYPE_KROMCRUSH, ENCOUNTER_DONE);
        dm.set_data(TYPE_CHORUSH, ENCOUNTER_DONE);
        dm.set_data(TYPE_STOMPER_KREEG, ENCOUNTER_DONE);
        assert!(dm.check_condition_criteria_meet(0));
        assert!(!dm.check_condition_criteria_meet(3));
    }

    #[test]
    fn a_lit_ritual_object_pulses_its_aura_on_the_player_who_lit_it() {
        // Arrange: the bell has spawned and the Dreadsteed ritual is underway.
        let mut dm = InstanceDireMaul::default();
        let bell = shared::ObjectGuid::from_raw(70);
        let player = shared::ObjectGuid::from_raw(71);
        dm.on_object_create(GO_BELL_OF_DETHMOORA, bell);
        dm.set_data(TYPE_DREADSTEED, ENCOUNTER_IN_PROGRESS);
        let _ = dm.take_effects();

        // Act: a player lights the bell, then a world tick elapses.
        dm.on_object_use(GO_BELL_OF_DETHMOORA, bell, player);
        dm.update(500);

        // Assert: the bell casts its survival aura on that player.
        assert!(
            dm.take_effects()
                .contains(&MapEffect::GameObjectCastSpellAs {
                    object: bell,
                    temporary_caster: player,
                    spell: SPELL_RITUAL_BELL_AURA,
                })
        );
    }

    #[test]
    fn the_candle_pulses_from_its_invisible_aura_trap() {
        // Arrange: the candle and its aura-trap have spawned and the ritual is underway.
        let mut dm = InstanceDireMaul::default();
        let candle = shared::ObjectGuid::from_raw(80);
        let candle_aura = shared::ObjectGuid::from_raw(81);
        let player = shared::ObjectGuid::from_raw(82);
        dm.on_object_create(GO_DOOMSDAY_CANDLE, candle);
        dm.on_object_create(GO_RITUAL_CANDLE_AURA, candle_aura);
        dm.set_data(TYPE_DREADSTEED, ENCOUNTER_IN_PROGRESS);
        let _ = dm.take_effects();

        // Act: a player lights the candle, then a world tick elapses.
        dm.on_object_use(GO_DOOMSDAY_CANDLE, candle, player);
        dm.update(500);

        // Assert: the cast comes from the aura trap, not the candle itself.
        assert!(
            dm.take_effects()
                .contains(&MapEffect::GameObjectCastSpellAs {
                    object: candle_aura,
                    temporary_caster: player,
                    spell: SPELL_RITUAL_CANDLE_AURA,
                })
        );
    }

    /// The candle's aura comes from its invisible aura trap and nothing else: with no trap stored,
    /// a lit candle casts nothing — the port fell back to casting from the candle itself. The bell
    /// still pulses, though upstream gates it on the trap too: `UPSTREAM_BUGS.md` (The Dire Maul
    /// bell and wheel pulse only while the candle's aura trap exists).
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/dire_maul.cpp`
    /// `DreadsteedQuestObjects::UpdateAI` (:269-276, `if (GameObject* candleAura = ...)`)
    #[test]
    fn the_candle_casts_nothing_without_its_aura_trap() {
        // Arrange: the candle and the bell have spawned, their aura trap has not.
        let mut dm = InstanceDireMaul::default();
        let candle = shared::ObjectGuid::from_raw(90);
        let bell = shared::ObjectGuid::from_raw(91);
        let player = shared::ObjectGuid::from_raw(92);
        dm.on_object_create(GO_DOOMSDAY_CANDLE, candle);
        dm.on_object_create(GO_BELL_OF_DETHMOORA, bell);
        dm.set_data(TYPE_DREADSTEED, ENCOUNTER_IN_PROGRESS);
        let _ = dm.take_effects();

        // Act: a player lights both, then a world tick elapses.
        dm.on_object_use(GO_DOOMSDAY_CANDLE, candle, player);
        dm.on_object_use(GO_BELL_OF_DETHMOORA, bell, player);
        dm.update(500);

        // Assert: the bell pulses, the candle does not.
        let effects = dm.take_effects();
        assert!(
            !effects.iter().any(|effect| matches!(
                effect,
                MapEffect::GameObjectCastSpellAs {
                    spell: SPELL_RITUAL_CANDLE_AURA,
                    ..
                }
            )),
            "no candle aura without its trap: {effects:?}"
        );
        assert!(effects.contains(&MapEffect::GameObjectCastSpellAs {
            object: bell,
            temporary_caster: player,
            spell: SPELL_RITUAL_BELL_AURA,
        }));
    }

    #[test]
    fn the_ritual_fails_when_the_last_lit_brazier_is_snuffed_out() {
        // Arrange: the ritual is underway with only the bell ever lit, and the wave mob is tracked.
        let mut dm = InstanceDireMaul::default();
        let bell = shared::ObjectGuid::from_raw(100);
        let mob = shared::ObjectGuid::from_raw(101);
        let player = shared::ObjectGuid::from_raw(102);
        dm.on_object_create(GO_BELL_OF_DETHMOORA, bell);
        dm.on_creature_create(NPC_WARLOCK_DUMMY_INFERNAL, mob, at(0.0, 0.0));
        dm.set_data(TYPE_DREADSTEED, ENCOUNTER_IN_PROGRESS);
        dm.on_object_use(GO_BELL_OF_DETHMOORA, bell, player);
        let _ = dm.take_effects();

        // Act: enough time passes for the ritual to snuff the bell out — now all braziers are dark.
        dm.update(RITUAL_DEACTIVATE_MS + 500);

        // Assert: the ritual fails and the wave mob is despawned.
        assert_eq!(dm.get_data(TYPE_DREADSTEED), ENCOUNTER_FAIL);
        assert!(
            dm.take_effects()
                .contains(&MapEffect::ForcedDespawnCreature(mob))
        );
    }

    #[test]
    fn the_ritual_holds_while_at_least_one_brazier_stays_lit() {
        // Arrange: both the bell and the wheel are lit.
        let mut dm = InstanceDireMaul::default();
        let bell = shared::ObjectGuid::from_raw(110);
        let wheel = shared::ObjectGuid::from_raw(111);
        let player = shared::ObjectGuid::from_raw(112);
        dm.on_object_create(GO_BELL_OF_DETHMOORA, bell);
        dm.on_object_create(GO_WHEEL_OF_BLACK_MARCH, wheel);
        dm.set_data(TYPE_DREADSTEED, ENCOUNTER_IN_PROGRESS);
        dm.on_object_use(GO_BELL_OF_DETHMOORA, bell, player);
        dm.on_object_use(GO_WHEEL_OF_BLACK_MARCH, wheel, player);
        let _ = dm.take_effects();

        // Act: the snuff-out clock trips and darkens one brazier — but the other is still lit.
        dm.update(RITUAL_DEACTIVATE_MS + 500);

        // Assert: the ritual is still underway.
        assert_eq!(dm.get_data(TYPE_DREADSTEED), ENCOUNTER_IN_PROGRESS);
    }

    #[test]
    fn ritual_objects_do_not_pulse_before_the_ritual_starts() {
        // Arrange: the bell has spawned and is lit, but the encounter has not begun.
        let mut dm = InstanceDireMaul::default();
        let bell = shared::ObjectGuid::from_raw(90);
        let player = shared::ObjectGuid::from_raw(91);
        dm.on_object_create(GO_BELL_OF_DETHMOORA, bell);
        dm.on_object_use(GO_BELL_OF_DETHMOORA, bell, player);

        // Act: a world tick elapses while TYPE_DREADSTEED is still NOT_STARTED.
        dm.update(500);

        // Assert: nothing is cast.
        assert!(dm.take_effects().is_empty());
    }

    #[test]
    fn the_force_field_drops_only_after_all_five_pylons() {
        let mut dm = InstanceDireMaul::default();
        // The first four pylons leave the force field up.
        for pylon in TYPE_PYLON_1..TYPE_PYLON_5 {
            dm.set_data(pylon, ENCOUNTER_DONE);
        }
        assert!(
            !dm.take_effects()
                .iter()
                .any(|e| matches!(e, MapEffect::UseDoorOrButton(GO_FORCEFIELD)))
        );
        // The fifth drops it.
        dm.set_data(TYPE_PYLON_5, ENCOUNTER_DONE);
        assert!(
            dm.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_FORCEFIELD))
        );
    }

    #[test]
    fn alzzins_death_respawns_the_felvine_shard() {
        // Arrange + Act: Alzzin the Wildshaper falls.
        let mut dm = InstanceDireMaul::default();
        dm.set_data(TYPE_ALZZIN, ENCOUNTER_DONE);

        // Assert: the Felvine Shard loot objects behind his wall are respawned for an HOUR, as the
        // other script-raised loot chests are — not upstream's bare `DoRespawnGameObject(*itr)`
        // default MINUTE. See UPSTREAM_BUGS.md (Alzzin's Felvine Shards stand for one minute).
        assert!(dm.take_effects().contains(&MapEffect::RespawnGameObject {
            entry: GO_FELVINE_SHARD,
            despawn_secs: 3_600,
        }));
    }

    #[test]
    fn the_falling_force_field_looses_the_highborne_summoners_on_immolthar() {
        // Arrange: a Highborne Summoner stands by the imprisoned (still-living) Immol'thar.
        let mut dm = InstanceDireMaul::default();
        let summoner = shared::ObjectGuid::from_raw(60);
        let immolthar = shared::ObjectGuid::from_raw(62);
        dm.on_creature_create(NPC_HIGHBORNE_SUMMONER, summoner, at(0.0, 0.0));
        dm.on_creature_create(NPC_IMMOLTHAR, immolthar, at(0.0, 0.0));

        // Act: the last pylon falls, dropping the force field.
        for pylon in TYPE_PYLON_1..=TYPE_PYLON_5 {
            dm.set_data(pylon, ENCOUNTER_DONE);
        }

        // Assert: the field drops, the summoner cries out, and charges Immol'thar.
        let effects = dm.take_effects();
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_FORCEFIELD)));
        assert!(effects.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptTextGuid { guid, text_id }
                if *guid == summoner && *text_id == SAY_KILL_IMMOLTHAR
        )));
        assert!(effects.contains(&MapEffect::CreatureAttackCreature {
            attacker: summoner,
            victim: immolthar,
        }));
    }

    #[test]
    fn a_slain_immolthar_is_not_assailed_when_the_field_drops() {
        // Arrange: Immol'thar is already dead before the pylons are cleared.
        let mut dm = InstanceDireMaul::default();
        let summoner = shared::ObjectGuid::from_raw(61);
        dm.on_creature_create(NPC_HIGHBORNE_SUMMONER, summoner, at(0.0, 0.0));
        dm.on_creature_death(NPC_IMMOLTHAR, shared::ObjectGuid::EMPTY);
        let _ = dm.take_effects();

        // Act: the last pylon falls.
        for pylon in TYPE_PYLON_1..=TYPE_PYLON_5 {
            dm.set_data(pylon, ENCOUNTER_DONE);
        }

        // Assert: the field still drops, but there is no one left to assail — no cry goes up.
        let effects = dm.take_effects();
        assert!(effects.contains(&MapEffect::UseDoorOrButton(GO_FORCEFIELD)));
        assert!(
            !effects
                .iter()
                .any(|e| matches!(e, MapEffect::MonsterScriptTextGuid { .. }))
        );
    }

    #[test]
    fn slaying_a_generators_guards_clears_its_pylon() {
        // Arrange: two guards standing at the first generator.
        let mut dm = InstanceDireMaul::default();
        let (gx, gy) = GENERATOR_POSITIONS[0];
        let g1 = shared::ObjectGuid::from_raw(1);
        let g2 = shared::ObjectGuid::from_raw(2);
        dm.on_creature_create(NPC_ARCANE_ABERRATION, g1, at(gx + 2.0, gy));
        dm.on_creature_create(NPC_ARCANE_ABERRATION, g2, at(gx, gy + 3.0));

        // Act: the first guard dies — the pylon holds; the second clears it.
        dm.on_creature_death(NPC_ARCANE_ABERRATION, g1);
        assert_ne!(dm.get_data(TYPE_PYLON_1), ENCOUNTER_DONE);
        dm.on_creature_death(NPC_ARCANE_ABERRATION, g2);
        assert_eq!(dm.get_data(TYPE_PYLON_1), ENCOUNTER_DONE);
    }

    /// The Fixed Trap chain has to be bound at BOTH ends or the mechanic is inert: without the GO AI
    /// the trap never catches Slip'kik (its `data2` diameter is 0, so the generic proximity engine
    /// cannot fire it either), and without the trigger spell script a frozen Slip'kik stays on the
    /// hostile faction through the coronation.
    ///
    /// upstream: `instance_dire_maul.cpp` `go_ai_fixed_trap` + `GuardSlipkikTrigger`
    #[test]
    fn the_fixed_trap_chain_is_bound_at_both_ends() {
        /// The repaired Fixed Trap: `gameobject_template` 179512, type 6, `data3` = 5249 Ice Lock,
        /// `data2` diameter 0. Spawns dormant (`spawntimesecs -7200`), raised by quest 1193.
        const GO_FIXED_TRAP: u32 = 179_512;
        /// Guard Slip'kik Trigger, fired by King of the Gordok (22799) effect 2.
        const SPELL_GUARD_SLIPKIK_TRIGGER: u32 = 31_770;

        // Arrange
        let registry = crate::registry();

        // Act / Assert
        assert!(
            registry.gameobject_script(GO_FIXED_TRAP).is_some(),
            "the Fixed Trap (179512) must carry the AI that catches Guard Slip'kik"
        );
        assert!(
            registry.spell_script(SPELL_GUARD_SLIPKIK_TRIGGER).is_some(),
            "Guard Slip'kik Trigger (31770) must thaw the frozen guard on a coronation"
        );
    }

    /// Every id and constant the Fixed Trap chain turns on, pinned BY NUMBER against the live
    /// `vanilla` content DB and the upstream headers — the one class of mistake the behavioural
    /// tests cannot catch, because a wrong-but-consistent id simply never matches anything.
    ///
    /// upstream: `dire_maul.h` `NPC_GUARD_SLIPKIK`/`SAY_SLIPKIK_TRAP`/`FACTION_OGRE` +
    /// classic/src/game/Entities/Unit.h `UNIT_FLAG_IMMUNE_TO_PLAYER` (`:476`)
    #[test]
    fn the_fixed_trap_chain_constants_match_the_oracle() {
        assert_eq!(NPC_GUARD_SLIPKIK, 14_323);
        assert_eq!(SAY_SLIPKIK_TRAP, -1_429_004);
        // `creature_template.faction` for 14323, read off the live DB — this is what the thaw must
        // restore, and it is NOT the coronation's friendly faction 35.
        assert_eq!(FACTION_OGRE, 45);
        assert_ne!(FACTION_OGRE, FACTION_OGRE_FRIENDLY);
        // `SetFactionTemporary(FACTION_HOSTILE=14, …)` — the same 14 the Prince takes.
        assert_eq!(FACTION_PRINCE_HOSTILE, 14);
        assert_eq!(UNIT_FLAG_IMMUNE_TO_PLAYER, 0x0000_0100);
        // `GetClosestCreatureWithEntry(m_go, NPC_GUARD_SLIPKIK, 0.5f)` — half a yard, not the
        // 18.3 yards the trap sits from his spawn point.
        assert!((FIXED_TRAP_CATCH_RANGE - 0.5).abs() < f32::EPSILON);
    }

    /// The instance must hand Slip'kik's guid back through `select_guid`, the stand-in for
    /// `GetSingleCreatureFromStorage` — that lookup is the only way the coronation's trigger spell
    /// can find him, so without it the thaw silently does nothing.
    ///
    /// upstream: `instance_dire_maul.cpp` `OnCreatureCreate`'s `m_npcEntryGuidStore` +
    /// `GuardSlipkikTrigger`'s `GetSingleCreatureFromStorage(NPC_GUARD_SLIPKIK)`
    #[test]
    fn the_instance_hands_back_slipkiks_guid_for_the_thaw() {
        // Arrange
        let mut dm = InstanceDireMaul::default();
        let slipkik = shared::ObjectGuid::from_raw(4_290_914);

        // Act / Assert — before he spawns there is nobody to thaw.
        assert_eq!(dm.select_guid(NPC_GUARD_SLIPKIK), None);
        dm.on_creature_create(NPC_GUARD_SLIPKIK, slipkik, at(550.38, 533.725));
        assert_eq!(dm.select_guid(NPC_GUARD_SLIPKIK), Some(slipkik));
        // …and no other actor answers to his entry.
        assert_eq!(dm.select_guid(NPC_KING_GORDOK), None);
    }
}

#[cfg(test)]
mod dreadsteed_event_tests {
    use shared::ObjectGuid;
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_SPECIAL, EventScript as _, MapScript as _,
    };
    use world_core::world::TempSpawn;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        DreadsteedRitualEvent, EVENT_ID_SUMMON_DREADSTEED, EVENT_ID_SUMMON_JEEVEE,
        InstanceDireMaul, NPC_JEEVEE, TYPE_DREADSTEED,
    };

    /// A Dire Maul map whose Dreadsteed slot holds `state` (none set for `None`).
    fn dire_maul(state: Option<u32>) -> ScriptHarness {
        let mut instance = InstanceDireMaul::default();
        if let Some(state) = state {
            instance.set_data(TYPE_DREADSTEED, state);
        }
        let _ = instance.take_effects();
        ScriptHarness::new()
            .with_map_id(429, 1)
            .with_map_script(Box::new(instance))
    }

    /// Using the Xorothian Glyphs before the ten waves are through is refused, and the refusal
    /// also stops the event's DB script — the portal and the Dreadsteed are not summoned.
    /// upstream: `dire_maul.cpp` `ProcessEventId_event_spells_warlock_dreadsteed` — the 8428 arm
    /// returns `false` (run the DB script) only from `TYPE_DREADSTEED == SPECIAL`; every other path
    /// reaches the final `return true`.
    #[tokio::test]
    async fn the_glyphs_before_the_ritual_suppress_the_dreadsteed_db_script() {
        // Arrange — the ritual is under way, the waves not yet through.
        let mut map = dire_maul(Some(ENCOUNTER_IN_PROGRESS));
        let warlock = map.spawn_player();
        let event = DreadsteedRitualEvent {
            event_id: EVENT_ID_SUMMON_DREADSTEED,
        };

        // Act
        let suppressed = event.process_event(&mut map.event_ctx(warlock, ObjectGuid::EMPTY));

        // Assert
        assert!(suppressed, "the Dreadsteed DB script must not run");
        assert_eq!(map.map_data(TYPE_DREADSTEED), ENCOUNTER_IN_PROGRESS);
    }

    /// After the ten waves (`SPECIAL`) the Glyphs complete the ritual and let the DB script summon
    /// the Dreadsteed. upstream: the `SPECIAL` arm — `SetData(TYPE_DREADSTEED, DONE); return false;`.
    #[tokio::test]
    async fn the_glyphs_after_the_waves_let_the_db_script_summon_the_dreadsteed() {
        // Arrange
        let mut map = dire_maul(Some(ENCOUNTER_SPECIAL));
        let warlock = map.spawn_player();
        let event = DreadsteedRitualEvent {
            event_id: EVENT_ID_SUMMON_DREADSTEED,
        };

        // Act
        let suppressed = event.process_event(&mut map.event_ctx(warlock, ObjectGuid::EMPTY));

        // Assert
        assert!(!suppressed, "the DB script summons the Dreadsteed");
        assert_eq!(map.map_data(TYPE_DREADSTEED), ENCOUNTER_DONE);
    }

    /// J'eevee's Jar summons J'eevee onto her path 1, running — the walk whose movement scripts
    /// raise and light the Bell, Wheel and Candle the party needs through the waves.
    /// upstream: `SummonCreature(NPC_JEEVEE, …, TEMPSPAWN_DEAD_DESPAWN, 0, true, true)` +
    /// `pImp->GetMotionMaster()->MoveWaypoint(1)`.
    #[tokio::test]
    async fn jeevee_is_summoned_onto_her_path_one() {
        // Arrange
        let mut map = dire_maul(None);
        let warlock = map.spawn_player();
        let event = DreadsteedRitualEvent {
            event_id: EVENT_ID_SUMMON_JEEVEE,
        };

        // Act
        let suppressed = event.process_event(&mut map.event_ctx(warlock, ObjectGuid::EMPTY));

        // Assert
        assert!(!suppressed, "the jar's DB script still runs");
        let jeevee = map
            .summon_requests()
            .into_iter()
            .find(|summon| summon.entry == NPC_JEEVEE)
            .expect("J'eevee is summoned");
        assert_eq!(jeevee.spawn, TempSpawn::dead());
        assert_eq!(map.summon_path(jeevee.guid), Some(1));
        assert!(map.summon_runs(jeevee.guid));
    }

    /// A refused jar (the ritual already running) suppresses the DB script too, so J'eevee's lines
    /// do not replay. upstream: the 8420 arm returns `false` only from `NOT_STARTED` / `FAIL`.
    #[tokio::test]
    async fn a_refused_jar_suppresses_its_db_script() {
        let mut map = dire_maul(Some(ENCOUNTER_IN_PROGRESS));
        let warlock = map.spawn_player();
        let event = DreadsteedRitualEvent {
            event_id: EVENT_ID_SUMMON_JEEVEE,
        };
        assert!(event.process_event(&mut map.event_ctx(warlock, ObjectGuid::EMPTY)));
        assert!(map.summon_requests().is_empty());
    }
}

#[cfg(test)]
mod active_tests {
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::{MapEffect, MapScript};

    use super::{InstanceDireMaul, NPC_MIZZLE_THE_CRAFTY};

    /// Mizzle the Crafty lands as an active object. upstream: `instance_dire_maul.cpp`
    /// `TYPE_KING_GORDOK` — `SummonCreature(NPC_MIZZLE_THE_CRAFTY, …, TEMPSPAWN_DEAD_DESPAWN, 0,
    /// true)`.
    #[test]
    fn mizzle_lands_as_an_active_object() {
        // Arrange
        let mut dm = InstanceDireMaul::default();
        let mizzle = ObjectGuid::from_raw(77);

        // Act
        dm.on_creature_create(
            NPC_MIZZLE_THE_CRAFTY,
            mizzle,
            Position {
                map: 429,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
        );

        // Assert
        assert!(
            dm.take_effects()
                .contains(&MapEffect::MakeActiveObject(mizzle))
        );
    }
}

#[cfg(test)]
mod cast_flag_tests {
    use shared::ObjectGuid;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{SPELL_TELEPORT, WarlockMountRitualAi};

    /// `SMSG_SPELL_START` / `SMSG_SPELL_GO`.
    const SMSG_SPELL_START: u16 = 0x0131;
    const SMSG_SPELL_GO: u16 = 0x0132;

    /// A visual-less self aura, so a triggered cast of it sends no packet at all while an
    /// untriggered one is announced.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw any cast announced.
    fn saw_a_cast(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer)
            .into_iter()
            .any(|op| op == SMSG_SPELL_START || op == SMSG_SPELL_GO)
    }

    /// The ritual's surviving demons teleport out with a TRIGGERED self-cast.
    ///
    /// upstream: `dire_maul.cpp` `npc_warlock_mount_ritualAI::UpdateAI` (:169-176,
    /// `pSummoned->CastSpell(pSummoned, SPELL_TELEPORT, TRIGGERED_OLD_TRIGGERED)`)
    #[tokio::test]
    async fn the_rituals_demons_teleport_out_with_a_triggered_cast() {
        let mut map = ScriptHarness::new().with_spells([self_aura(SPELL_TELEPORT)]);
        let player = map.spawn_player();
        let relay = map.spawn_creature(14_501, |_| {});
        let demon = map.spawn_creature(14_482, |_| {});
        let _ = map.sent_opcodes(player);
        let mut ritual = WarlockMountRitualAi {
            summoned: vec![demon],
            ..WarlockMountRitualAi::default()
        };

        ritual.unsummon_demons(&mut map.ctx(relay));

        assert_eq!(
            map.aura_casters(demon, SPELL_TELEPORT),
            vec![demon],
            "the demon teleports"
        );
        assert!(!saw_a_cast(&mut map, player), "by a triggered cast");
    }
}
