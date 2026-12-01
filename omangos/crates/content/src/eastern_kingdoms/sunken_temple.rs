//! Sunken Temple instance script (map 109): the Atal'ai statue puzzle and the Jammal'an gate.
//!
//! Activating the six Atal'ai statues in the correct order (S, N, SW, SE, NW, NE) summons
//! Atal'alarion in the central pit; activating one out of order trips a trap and makes no progress.
//! Separately, slaying the six Atal'ai guardians (the Jammal'an mini-bosses) drops the Jammal'an
//! force field and wakes Jammal'an the Prophet + Ogom the Wretched, and Jammal'an's death in turn
//! wakes the Shade of Eranikus.
//!
//! The **Avatar of Hakkar flame ritual** is ported too: using the Egg of Hakkar at the altar
//! ([`AvatarOfHakkarEvent`]) summons the Shade of Hakkar and starts the wave summons (Hakkari
//! minions + a Bloodkeeper at the summoning circles, and Nightmare Suppressors at the doors, each
//! yelling its arrival and walking its DB path in toward the Shade); dousing the four Eternal
//! Flames ([`EternalFlame`]) transforms the Shade into the Avatar ([`SummonHakkar`]) — but a
//! doused flame does not count while a Suppressor lives, and failing to kill it in time wipes the
//! ritual. The Shade's Suppression aura is approximated by tracking how many Suppressors are
//! alive (`MapScript` cannot query a creature's auras). Jammal'an's signature Hex rides
//! [`HexOfJammalanAura`] (12479): expiring naturally, it transforms and charms the hexed target.
//!
//! Event visuals ride the dormant script-spawn choreography: the ritual's evil circles (negative
//! `spawntimesecs`, parked dormant at load) are raised on `IN_PROGRESS` and swept on `FAIL`, and
//! the Idol of Hakkar + big green lights rise when Atal'alarion is summoned. The circle sweep for
//! the avatar-summoned moment ([`HakkarSummoned`], spell 12948) is ported, but nothing in the
//! reference code or its paired classic-db ever casts 12948, so on a normal run the circles ride
//! out their 30-minute window, as upstream's do. Each correct statue raises the
//! small green light (148883) beside it for half an hour. The wrong-statue trap has nothing to
//! fire: none of the three Atal'ai trap entries (177484/177485/148837) is spawned on map 109, so
//! upstream's `Use` finds no trap either.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/sunken_temple/`
//! [`instance_sunken_temple`], [`event_antalarion_statue_activation`], [`event_avatar_of_hakkar`],
//! [`go_eternal_flame`], [`HexOfJammalanAura`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    AreaTriggerScript, AuraRemoveMode, AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL,
    ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, EventScript, GoUseScript,
    MapEffect, MapScript, SpellScript,
};
use world_core::world::{EventCtx, ScriptCtx, TempSpawn};

/// `urand(lo, hi)` — an inclusive random in `[lo, hi]`. upstream: `urand`.
fn urand(lo: u32, hi: u32) -> u32 {
    rand::rng().random_range(lo..=hi)
}

/// Encounter slots. upstream: `sunken_temple.h` `TYPE_*`.
pub const TYPE_ATALARION: u32 = 0;
pub const TYPE_PROTECTORS: u32 = 1;
pub const TYPE_JAMMALAN: u32 = 2;
pub const TYPE_MALFURION: u32 = 3;
pub const TYPE_AVATAR: u32 = 4;
/// The number of encounter slots. upstream: `MAX_ENCOUNTER`.
const MAX_ENCOUNTER: usize = 5;

/// A statue activation to process, value = the statue's event id. A `set_data` channel the statue
/// [`AntalarionStatue`] events drive (the Rust stand-in for `ProcessStatueEvent`).
const DATA_PROCESS_STATUE: u32 = 100;
/// Read-back of whether the last [`DATA_PROCESS_STATUE`] was the correct next statue (`1`/`0`) — the
/// statue event reads it to decide whether to light its green light. upstream: `ProcessStatueEvent`'s
/// return value.
const DATA_LAST_STATUE_OK: u32 = 101;

/// The six statue activation event ids, in the required activation order (S, N, SW, SE, NW, NE).
/// upstream: `m_aAtalaiStatueEvents`.
const STATUE_EVENTS: [u32; 6] = [3094, 3095, 3097, 3098, 3099, 3100];

/// Atal'alarion, summoned when the statue puzzle is solved. upstream: `NPC_ATALARION`.
const NPC_ATALARION: u32 = 8580;
/// Jammal'an the Prophet and Ogom the Wretched, woken when the guardians fall. upstream:
/// `NPC_JAMMALAN` / `NPC_OGOM`.
const NPC_JAMMALAN: u32 = 5710;
const NPC_OGOM: u32 = 5711;
/// The Shade of Eranikus, woken when Jammal'an dies. upstream: `NPC_SHADE_OF_ERANIKUS`.
const NPC_SHADE_OF_ERANIKUS: u32 = 5709;
/// The six Atal'ai guardians whose deaths drop the Jammal'an force field. upstream:
/// `NPC_ZOLO`..`NPC_MIJAN`.
const PROTECTORS: [u32; 6] = [5712, 5713, 5714, 5715, 5716, 5717];

/// The Jammal'an force field, dropped when the guardians are dead. upstream: `GO_JAMMALAN_BARRIER`.
const GO_JAMMALAN_BARRIER: u32 = 149_431;
/// The small green light by each statue, lit when its statue is correctly activated. upstream:
/// `GO_ATALAI_LIGHT`.
const GO_ATALAI_LIGHT: u32 = 148_883;
/// The Idol of Hakkar, raised when Atal'alarion is summoned. upstream: `GO_IDOL_OF_HAKKAR`.
const GO_IDOL_OF_HAKKAR: u32 = 148_838;
/// The six big green altar lights, raised alongside the idol. upstream: `GO_ATALAI_LIGHT_BIG`.
const GO_ATALAI_LIGHT_BIG: u32 = 148_937;

/// Jammal'an's intro yell when the guardians fall. upstream: `SAY_JAMMALAN_INTRO`.
const SAY_JAMMALAN_INTRO: i32 = -1_109_005;

/// `UNIT_FLAG_IMMUNE_TO_PLAYER` — Jammal'an/Ogom/Eranikus start immune until their gate opens.
/// upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// The Atal'ai traps a wrong statue springs, searched in this order. upstream:
/// `GO_ATALAI_TRAP_1` / `_2` / `_3`.
const GO_ATALAI_TRAPS: [u32; 3] = [177_484, 177_485, 148_837];
/// How near a statue its green light sits. upstream: `INTERACTION_DISTANCE`.
const LIGHT_SEARCH_RANGE: f32 = 5.0;
/// How long a lit statue light stands. upstream: `DoRespawnGameObject(…, 30 * MINUTE)`.
const LIGHT_UPTIME_SECS: u32 = 30 * 60;
/// How long the instance's other raised objects stand — the Idol of Hakkar, the big altar lights
/// and the evil circles. upstream: `DoRespawnGameObject(…, 30 * MINUTE)` in
/// `DoSpawnAtalarionIfCan` and the `TYPE_AVATAR` `IN_PROGRESS` arm.
const RAISE_WINDOW_SECS: u32 = 30 * 60;

/// Where Atal'alarion rises. upstream: `aSunkenTempleLocation[0]`.
const ATALARION_POSITION: Position = Position {
    map: 109,
    zone: 0,
    x: -466.513,
    y: 95.1982,
    z: -189.646,
    orientation: 0.0349,
};

// ── Avatar of Hakkar flame ritual ────────────────────────────────────────────────────────────────

// Spell 12346 "Awaken the Soulflayer" (the Egg of Hakkar / Yeh'kinya's Scroll at the altar) sends
// event 8502 (bound to [`AvatarOfHakkarEvent`] in `lib.rs`) to start the ritual; the four Eternal Flames (`GO_ETERNAL_FLAME_1..4` = 148418-148421) are bound to
// [`EternalFlame`] by entry there too.
/// The summoning circles the Hakkari minions spawn atop. upstream: `GO_EVIL_CIRCLE`.
const GO_EVIL_CIRCLE: u32 = 148_998;
/// The Hakkar chamber combat doors, shut while the ritual runs. upstream: `GO_HAKKAR_DOOR_1/2`.
const GO_HAKKAR_DOORS: [u32; 2] = [149_432, 149_433];
/// The four Eternal Flames — spawned `GO_FLAG_NO_INTERACT` (template flags 16), made usable while
/// the ritual runs. upstream: `GO_ETERNAL_FLAME_1..4`.
const GO_ETERNAL_FLAMES: [u32; MAX_FLAMES as usize] = [148_418, 148_419, 148_420, 148_421];

/// The Shade of Hakkar (becomes the Avatar once the flames are doused). upstream:
/// `NPC_SHADE_OF_HAKKAR`.
const NPC_SHADE_OF_HAKKAR: u32 = 8440;
/// The Avatar of Hakkar. upstream: `NPC_AVATAR_OF_HAKKAR`.
const NPC_AVATAR_OF_HAKKAR: u32 = 8443;
/// Trash summoned at the circles during the ritual. upstream: `NPC_HAKKARI_MINION`.
const NPC_HAKKARI_MINION: u32 = 8437;
/// Carries the Hakkari blood used to douse a flame. upstream: `NPC_BLOODKEEPER`.
const NPC_BLOODKEEPER: u32 = 8438;
/// Channels Suppression on the Shade — a doused flame does not count while one lives. upstream:
/// `NPC_SUPPRESSOR`.
const NPC_SUPPRESSOR: u32 = 8497;

/// The spell the Shade self-casts on the fourth flame to become the Avatar. upstream:
/// `SPELL_SUMMON_AVATAR`.
const SPELL_SUMMON_AVATAR: u32 = 12_639;

/// The Shade's flame yells + the Avatar's spawn/despawn lines. upstream: `SAY_AVATAR_*`.
const SAY_AVATAR_BRAZIER_1: i32 = -1_109_006;
const SAY_AVATAR_BRAZIER_2: i32 = -1_109_007;
const SAY_AVATAR_BRAZIER_3: i32 = -1_109_008;
const SAY_AVATAR_BRAZIER_4: i32 = -1_109_009;
const SAY_AVATAR_SPAWN: i32 = -1_109_010;
const SAY_AVATAR_DESPAWN: i32 = -1_109_015;
/// A just-summoned Suppressor's arrival yell, one of four at random. upstream:
/// `SAY_SUPPRESSOR_1..4` (the `urand(0, 3)` switch after the door summon).
const SAY_SUPPRESSOR: [i32; 4] = [-1_109_011, -1_109_012, -1_109_013, -1_109_014];

/// Flames to douse before the Avatar is summoned. upstream: `MAX_FLAMES`.
const MAX_FLAMES: u8 = 4;
/// Where the Shade of Hakkar appears. upstream: `aSunkenTempleLocation[1]`.
const SHADE_POSITION: Position = Position {
    map: 109,
    zone: 0,
    x: -466.8673,
    y: 272.312_04,
    z: -90.7441,
    orientation: 3.5255,
};
/// The two doorways a Suppressor can spawn at. upstream: `aHakkariDoorLocations`.
const SUPPRESSOR_DOORS: [Position; 2] = [
    Position {
        map: 109,
        zone: 0,
        x: -420.629,
        y: 276.682,
        z: -90.827,
        orientation: 0.0,
    },
    Position {
        map: 109,
        zone: 0,
        x: -512.015,
        y: 276.134,
        z: -90.827,
        orientation: 0.0,
    },
];
/// First-wave delay and the Suppression grace window. upstream: the `3000`/`20 * IN_MILLISECONDS`.
const AVATAR_FIRST_WAVE_MS: u32 = 3_000;
const SUPPRESSION_GRACE_MS: u32 = 20_000;
/// The later-wave summon cadence. upstream: the `50000` first-wave gap and `urand(3000, 15000)`.
const AVATAR_WAVE_GAP_MS: u32 = 50_000;

/// upstream: `instance_sunken_temple` (`InstanceData` for map 109) — backbone + statue puzzle +
/// Avatar of Hakkar ritual.
// The several bool flags mirror the upstream `InstanceData`'s own (`m_bIsFirstHakkarWave`, etc.).
#[expect(clippy::struct_excessive_bools)]
#[derive(Default)]
pub struct InstanceSunkenTemple {
    /// The five encounter slots. upstream: `m_auiEncounter`.
    encounter: [u32; MAX_ENCOUNTER],
    /// Atal'ai guardians still alive; the force field drops at zero. upstream:
    /// `m_uiProtectorsRemaining`.
    protectors_remaining: u8,
    /// How many statues have been activated in the correct order so far. upstream:
    /// `m_uiStatueCounter`.
    statue_counter: u8,
    /// Whether the most recent statue activation was the correct next one. upstream:
    /// `ProcessStatueEvent`'s return.
    last_statue_ok: bool,
    /// Whether Atal'alarion has been summoned (so a re-solve does not double-summon). upstream:
    /// the `GetSingleCreatureFromStorage(NPC_ATALARION)` guard in `DoSpawnAtalarionIfCan`.
    atalarion_spawned: bool,
    /// Jammal'an's guid, woken (immunity dropped) when the guardians fall. upstream:
    /// `m_npcEntryGuidStore[NPC_JAMMALAN]`.
    jammalan: Option<ObjectGuid>,
    /// Ogom's guid, woken alongside Jammal'an. upstream: `m_npcEntryGuidStore[NPC_OGOM]`.
    ogom: Option<ObjectGuid>,
    /// The Shade of Eranikus's guid, woken when Jammal'an dies. upstream:
    /// `m_npcEntryGuidStore[NPC_SHADE_OF_ERANIKUS]`.
    eranikus: Option<ObjectGuid>,
    /// The Shade of Hakkar's guid, once summoned (it speaks the flame yells and becomes the Avatar).
    /// upstream: `m_npcEntryGuidStore[NPC_SHADE_OF_HAKKAR]`.
    shade: Option<ObjectGuid>,
    /// The summoning circles' guids, to spawn the ritual waves atop. upstream: `m_evilCircleGuidList`.
    evil_circles: Vec<ObjectGuid>,
    /// Flames doused so far; the fourth summons the Avatar. upstream: `m_uiFlameCounter`.
    flame_counter: u8,
    /// Suppressors currently alive — the stand-in for the Shade's Suppression aura (a doused flame
    /// does not count while one lives). upstream: `Shade->HasAura(SPELL_SUPPRESSION)`.
    suppressors_alive: u8,
    /// Whether a Bloodkeeper may roll in next wave (re-armed when a Suppressor dies). upstream:
    /// `m_bCanSummonBloodkeeper`.
    can_summon_bloodkeeper: bool,
    /// Whether the next wave is the opening one (all circles at once). upstream: `m_bIsFirstHakkarWave`.
    first_hakkar_wave: bool,
    /// Countdown to the next minion wave (`0` idle). upstream: `m_uiAvatarSummonTimer`.
    avatar_summon_ms: u32,
    /// Countdown to the next Suppressor (`0` idle). upstream: the suppressor timer.
    suppressor_ms: u32,
    /// The "kill the Suppressor or fail" grace window after a blocked flame (`0` idle). upstream:
    /// `m_suppressionTimer`.
    suppression_ms: u32,
    /// Effects queued for the map to apply. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl InstanceSunkenTemple {
    /// Reads slot `kind`, or `NOT_STARTED` out of range. upstream: `GetData`.
    fn slot(&self, kind: u32) -> u32 {
        self.encounter
            .get(kind as usize)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    /// Stores `value` into slot `kind` (a no-op out of range). upstream: `m_auiEncounter[type] = …`.
    fn store_slot(&mut self, kind: u32, value: u32) {
        if let Some(slot) = self.encounter.get_mut(kind as usize) {
            *slot = value;
        }
    }

    /// Clears `UNIT_FLAG_IMMUNE_TO_PLAYER` on a stored creature, if it is known. upstream:
    /// `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_IMMUNE_TO_PLAYER)`.
    fn make_attackable(&mut self, guid: Option<ObjectGuid>) {
        if let Some(guid) = guid {
            self.pending.push(MapEffect::SetCreatureUnitFlag {
                guid,
                flag: UNIT_FLAG_IMMUNE_TO_PLAYER,
                on: false,
            });
        }
    }

    /// Processes a statue activation; advances the counter only on the correct next statue, and
    /// summons Atal'alarion once all six are done. upstream: `ProcessStatueEvent`.
    fn process_statue(&mut self, event_id: u32) {
        self.last_statue_ok = false;
        for (i, &id) in STATUE_EVENTS.iter().enumerate() {
            if event_id == id && usize::from(self.statue_counter) == i {
                self.statue_counter += 1;
                self.last_statue_ok = true;
                break;
            }
        }
        if self.last_statue_ok && usize::from(self.statue_counter) == STATUE_EVENTS.len() {
            self.set_data(TYPE_ATALARION, ENCOUNTER_SPECIAL);
        }
    }

    /// Summons Atal'alarion once, the central pit boss, and raises the altar staging — the Idol of
    /// Hakkar and the six big green lights, all dormant negative-spawntime spawns. upstream:
    /// `DoSpawnAtalarionIfCan` — `DoRespawnGameObject(GO_IDOL_OF_HAKKAR, 30 * MINUTE)` + the
    /// `m_luiBigLightGUIDs` loop with the same 30-minute window (the entry sweep raises the same
    /// full set).
    fn spawn_atalarion(&mut self) {
        if self.atalarion_spawned {
            return;
        }
        self.atalarion_spawned = true;
        self.pending.push(MapEffect::SummonCreatureAt {
            entry: NPC_ATALARION,
            position: ATALARION_POSITION,
            despawn_ms: 0,
        });
        self.pending.push(MapEffect::RespawnGameObject {
            entry: GO_IDOL_OF_HAKKAR,
            despawn_secs: RAISE_WINDOW_SECS,
        });
        self.pending.push(MapEffect::RespawnGameObject {
            entry: GO_ATALAI_LIGHT_BIG,
            despawn_secs: RAISE_WINDOW_SECS,
        });
    }

    /// Queues a creature summon atop summoning circle `guid`. upstream: `SummonCreature` at a circle.
    fn summon_at_circle(&mut self, circle: ObjectGuid, entry: u32) {
        self.pending.push(MapEffect::SummonCreatureAtObject {
            object: circle,
            entry,
            despawn_ms: 0,
        });
    }

    /// A random summoning circle, if any are spawned.
    fn random_circle(&self) -> Option<ObjectGuid> {
        let idx = urand(
            0,
            u32::try_from(self.evil_circles.len())
                .unwrap_or(0)
                .saturating_sub(1),
        );
        self.evil_circles.get(idx as usize).copied()
    }

    /// Has the Shade speak `text_id` (a no-op if it is gone). upstream: `DoScriptText(id, shade)`.
    fn shade_say(&mut self, text_id: i32) {
        if let Some(shade) = self.shade {
            self.pending.push(MapEffect::MonsterScriptTextGuid {
                guid: shade,
                text_id,
            });
        }
    }

    /// Toggles the Hakkar chamber combat doors. upstream: `DoUseDoorOrButton(GO_HAKKAR_DOOR_1/2)`.
    fn toggle_hakkar_doors(&mut self) {
        for &door in &GO_HAKKAR_DOORS {
            self.pending.push(MapEffect::UseDoorOrButton(door));
        }
    }

    /// Clears `GO_FLAG_NO_INTERACT` from all four Eternal Flames so they can be doused — the
    /// ritual start unlocks them and a wipe resets the ones already doused (each douse re-sets
    /// the flag on its own flame). upstream: `instance_sunken_temple::DoUpdateFlamesFlags(false)`.
    fn make_flames_interactable(&mut self) {
        for &entry in &GO_ETERNAL_FLAMES {
            self.pending.push(MapEffect::SetGameObjectFlag {
                entry,
                flag: GO_FLAG_NO_INTERACT,
                on: false,
            });
        }
    }

    /// Drives the Avatar slot's `IN_PROGRESS`/`SPECIAL`/`FAIL`/`DONE` transitions. upstream: the
    /// `case TYPE_AVATAR` arm of `SetData`.
    fn set_avatar_data(&mut self, value: u32) {
        if value == ENCOUNTER_SPECIAL {
            // A flame was doused. While a Suppressor lives the douse does not count — it instead
            // arms a 20 s "kill it or fail" window (once). upstream: the Suppression-aura branch.
            if self.suppressors_alive > 0 && self.suppression_ms == 0 {
                self.suppression_ms = SUPPRESSION_GRACE_MS;
                return;
            }
            self.flame_counter += 1;
            match self.flame_counter {
                1 => self.shade_say(SAY_AVATAR_BRAZIER_1),
                2 => self.shade_say(SAY_AVATAR_BRAZIER_2),
                3 => self.shade_say(SAY_AVATAR_BRAZIER_3),
                MAX_FLAMES => {
                    // All flames doused: the Shade becomes the Avatar.
                    self.shade_say(SAY_AVATAR_BRAZIER_4);
                    if let Some(shade) = self.shade {
                        // upstream: `shadeofHakkar->CastSpell(shadeofHakkar, SPELL_SUMMON_AVATAR,
                        // TRIGGERED_OLD_TRIGGERED)` (sunken_temple.cpp:218).
                        self.pending.push(MapEffect::CreatureCastSpellTriggered {
                            caster: shade,
                            target: shade,
                            spell: SPELL_SUMMON_AVATAR,
                        });
                    }
                    self.avatar_summon_ms = 0;
                    self.suppressor_ms = 0;
                }
                _ => {}
            }
            // Schedule the next Suppressor while flames remain. upstream: the `urand(15000, 45000)`.
            if self.flame_counter != MAX_FLAMES {
                self.suppressor_ms = urand(15_000, 45_000);
            }
            return;
        }

        // Prevent double processing of IN_PROGRESS/DONE/FAIL.
        if self.slot(TYPE_AVATAR) == value {
            return;
        }
        match value {
            ENCOUNTER_IN_PROGRESS => {
                self.suppressor_ms = 0;
                // The braziers spawn NO_INTERACT; the ritual makes them usable. upstream:
                // the IN_PROGRESS arm's `DoUpdateFlamesFlags(false)`.
                self.make_flames_interactable();
                self.avatar_summon_ms = AVATAR_FIRST_WAVE_MS;
                self.first_hakkar_wave = true;
                self.pending.push(MapEffect::SummonCreatureAt {
                    entry: NPC_SHADE_OF_HAKKAR,
                    position: SHADE_POSITION,
                    despawn_ms: 0,
                });
                // Raise the dormant evil-circle visuals for their 30-minute window; placing them
                // fires `on_object_create`, which collects the wave-summon guids. upstream: the
                // IN_PROGRESS arm's `DoRespawnGameObject(evilCircleGuid, 30 * MINUTE)` loop.
                self.pending.push(MapEffect::RespawnGameObject {
                    entry: GO_EVIL_CIRCLE,
                    despawn_secs: RAISE_WINDOW_SECS,
                });
            }
            ENCOUNTER_FAIL => {
                if let Some(shade) = self.shade.take() {
                    self.pending.push(MapEffect::ForcedDespawnCreature(shade));
                }
                // A wipe hands the doused flames back for the next attempt. upstream: the FAIL
                // arm's "Reset flames - remove no interact flag" `DoUpdateFlamesFlags(false)`.
                self.make_flames_interactable();
                self.flame_counter = 0;
                // Sweep the evil circles back to dormant (a script-spawn parks until the next
                // raise). upstream: the FAIL arm's `SetForcedDespawn()` +
                // `SetLootState(GO_JUST_DEACTIVATED)` loop over `m_evilCircleGuidList`.
                self.pending.push(MapEffect::DespawnGameObject {
                    entry: GO_EVIL_CIRCLE,
                });
                self.suppression_ms = 0;
                self.avatar_summon_ms = 0;
                self.suppressor_ms = 0;
                self.suppressors_alive = 0;
            }
            _ => {}
        }
        // The combat doors toggle on every non-SPECIAL transition — IN_PROGRESS shuts them, FAIL
        // *and DONE* reopen them (upstream runs `DoUseDoorOrButton` after both branches, so a
        // successful Avatar kill releases the party). upstream: the unconditional
        // `DoUseDoorOrButton(GO_HAKKAR_DOOR_1/2)` before `m_auiEncounter[uiType] = uiData`.
        self.toggle_hakkar_doors();
        self.store_slot(TYPE_AVATAR, value);
    }

    /// Runs one tick of the Hakkar summoning waves while the ritual is in progress. upstream: the
    /// `instance_sunken_temple::Update` body.
    fn update_avatar_event(&mut self, diff: u32) {
        if self.slot(TYPE_AVATAR) != ENCOUNTER_IN_PROGRESS {
            return;
        }
        // The Suppression grace window: if a Suppressor still lives when it ends, the event fails.
        if self.suppression_ms != 0 {
            if self.suppression_ms <= diff {
                self.suppression_ms = 0;
                if self.suppressors_alive > 0 {
                    self.shade_say(SAY_AVATAR_DESPAWN);
                    self.set_avatar_data(ENCOUNTER_FAIL);
                    return;
                }
            } else {
                self.suppression_ms -= diff;
            }
        }
        self.tick_minion_waves(diff);
        self.tick_suppressor(diff);
    }

    /// Spawns the Hakkari minion waves at the circles. upstream: the `m_uiAvatarSummonTimer` block.
    fn tick_minion_waves(&mut self, diff: u32) {
        if self.avatar_summon_ms == 0 {
            return;
        }
        if self.avatar_summon_ms > diff {
            self.avatar_summon_ms -= diff;
            return;
        }
        if self.evil_circles.is_empty() {
            return;
        }
        if self.first_hakkar_wave {
            // The opening wave: a minion at every circle plus a Bloodkeeper at a random one.
            let circles = self.evil_circles.clone();
            for circle in circles {
                self.summon_at_circle(circle, NPC_HAKKARI_MINION);
            }
            if let Some(circle) = self.random_circle() {
                self.summon_at_circle(circle, NPC_BLOODKEEPER);
            }
            self.can_summon_bloodkeeper = false;
            self.first_hakkar_wave = false;
            self.avatar_summon_ms = AVATAR_WAVE_GAP_MS;
        } else {
            // A later wave: one to three minions, occasionally a Bloodkeeper.
            let roll = urand(0, 99);
            let mut max_summons = if roll < 75 {
                1
            } else if roll < 95 {
                2
            } else {
                3
            };
            if self.can_summon_bloodkeeper && urand(0, 99) < 30 {
                if let Some(circle) = self.random_circle() {
                    self.summon_at_circle(circle, NPC_BLOODKEEPER);
                }
                self.can_summon_bloodkeeper = false;
                max_summons -= 1;
            }
            for _ in 0..max_summons {
                if let Some(circle) = self.random_circle() {
                    self.summon_at_circle(circle, NPC_HAKKARI_MINION);
                }
            }
            self.avatar_summon_ms = urand(3_000, 15_000);
        }
    }

    /// Spawns a Nightmare Suppressor at a random doorway when its timer fires and starts it on its
    /// `creature_movement_template` path toward the sleeping Shade (path 0/1 = the door index; the
    /// path's end point casts Suppression via its movement dbscript). The arrival yell is spoken
    /// from [`on_creature_create`](MapScript::on_creature_create) once the summon lands. upstream:
    /// the suppressor-timer block — `SummonCreature` at `aHakkariDoorLocations[uiSummonLoc]` +
    /// `MoveWaypoint(uiSummonLoc)` ("movement and script handled in DB").
    fn tick_suppressor(&mut self, diff: u32) {
        if self.suppressor_ms == 0 {
            return;
        }
        if self.suppressor_ms <= diff {
            // Summoned through the Shade; with none standing the due timer is left as it is and
            // fires again next tick. upstream: `if (!pShade) return;` ("Something went very
            // wrong!") ahead of `pShade->SummonCreature(NPC_SUPPRESSOR, …)`.
            let Some(shade) = self.shade else {
                return;
            };
            self.suppressor_ms = 0;
            let door_index = urand(0, 1);
            if let Some(&door) = SUPPRESSOR_DOORS.get(door_index as usize) {
                self.pending.push(MapEffect::SummonCreatureOnPath {
                    entry: NPC_SUPPRESSOR,
                    position: door,
                    despawn_ms: 0,
                    path_id: door_index,
                    run: false,
                    remove_npc_flags: 0,
                    summoner: shade,
                });
                self.suppressors_alive += 1;
            }
        } else {
            self.suppressor_ms -= diff;
        }
    }
}

impl MapScript for InstanceSunkenTemple {
    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        // upstream: OnCreatureCreate — tally the guardians and remember the gated bosses, waking any
        // already-attackable by the time they spawn (a relog past their gate).
        if PROTECTORS.contains(&entry) {
            self.protectors_remaining += 1;
        }
        match entry {
            NPC_JAMMALAN => {
                self.jammalan = Some(guid);
                if self.slot(TYPE_PROTECTORS) == ENCOUNTER_DONE {
                    self.make_attackable(Some(guid));
                }
            }
            NPC_OGOM => {
                self.ogom = Some(guid);
                if self.slot(TYPE_PROTECTORS) == ENCOUNTER_DONE {
                    self.make_attackable(Some(guid));
                }
            }
            NPC_SHADE_OF_ERANIKUS => {
                self.eranikus = Some(guid);
                if self.slot(TYPE_JAMMALAN) == ENCOUNTER_DONE {
                    self.make_attackable(Some(guid));
                }
            }
            NPC_SHADE_OF_HAKKAR => self.shade = Some(guid),
            NPC_SUPPRESSOR => {
                // A just-arrived Suppressor announces itself with one of four random yells (spoken
                // here because the summon's guid only exists once it lands). upstream: the
                // `DoScriptText(sayTextId, suppressor)` right after the door summon.
                if let Some(&text_id) = SAY_SUPPRESSOR.get(urand(0, 3) as usize) {
                    self.pending
                        .push(MapEffect::MonsterScriptTextGuid { guid, text_id });
                }
            }
            _ => {}
        }
    }

    fn on_object_create(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnObjectCreate — remember the summoning circles for the ritual waves. Upstream
        // collects the guids once at grid load; here a dormant circle only fires this hook when the
        // ritual raises it, and a re-raise after a FAIL sweep fires it again with the same stable
        // guid — the contains guard keeps the list one-per-spawn so the first wave stays one minion
        // per circle.
        if entry == GO_EVIL_CIRCLE && !self.evil_circles.contains(&guid) {
            self.evil_circles.push(guid);
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnCreatureDeath.
        match entry {
            NPC_ATALARION => self.set_data(TYPE_ATALARION, ENCOUNTER_DONE),
            NPC_JAMMALAN => self.set_data(TYPE_JAMMALAN, ENCOUNTER_DONE),
            NPC_AVATAR_OF_HAKKAR => self.set_data(TYPE_AVATAR, ENCOUNTER_DONE),
            NPC_SUPPRESSOR => {
                self.can_summon_bloodkeeper = true;
                self.suppressors_alive = self.suppressors_alive.saturating_sub(1);
            }
            _ if PROTECTORS.contains(&entry) => self.set_data(TYPE_PROTECTORS, ENCOUNTER_DONE),
            _ => {}
        }
    }

    fn on_creature_evade(&mut self, entry: u32, guid: ObjectGuid) {
        // upstream: OnCreatureEvade — a Hakkar-event mob evading is a wipe; keep the gated bosses
        // attackable after a wipe (don't re-lock).
        match entry {
            NPC_BLOODKEEPER | NPC_HAKKARI_MINION | NPC_SUPPRESSOR | NPC_AVATAR_OF_HAKKAR => {
                self.set_data(TYPE_AVATAR, ENCOUNTER_FAIL);
            }
            NPC_JAMMALAN | NPC_OGOM | NPC_SHADE_OF_ERANIKUS => self.make_attackable(Some(guid)),
            _ => {}
        }
    }

    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_ATALARION => {
                if value == ENCOUNTER_SPECIAL {
                    self.spawn_atalarion();
                }
                self.store_slot(TYPE_ATALARION, value);
            }
            TYPE_PROTECTORS => {
                // Each guardian's death decrements the count; the last drops the force field and
                // wakes Jammal'an + Ogom.
                if value == ENCOUNTER_DONE && self.protectors_remaining > 0 {
                    self.protectors_remaining -= 1;
                    if self.protectors_remaining == 0 {
                        self.store_slot(TYPE_PROTECTORS, ENCOUNTER_DONE);
                        self.pending
                            .push(MapEffect::UseDoorOrButton(GO_JAMMALAN_BARRIER));
                        self.pending.push(MapEffect::MonsterScriptText {
                            entry: NPC_JAMMALAN,
                            text_id: SAY_JAMMALAN_INTRO,
                        });
                        let (jammalan, ogom) = (self.jammalan, self.ogom);
                        self.make_attackable(jammalan);
                        self.make_attackable(ogom);
                    }
                }
            }
            TYPE_JAMMALAN => {
                if value == ENCOUNTER_DONE {
                    let eranikus = self.eranikus;
                    self.make_attackable(eranikus);
                }
                self.store_slot(TYPE_JAMMALAN, value);
            }
            TYPE_MALFURION => {
                // Only the IN_PROGRESS state is tracked (it gates the Eranikus area trigger).
                if value == ENCOUNTER_IN_PROGRESS {
                    self.store_slot(TYPE_MALFURION, value);
                }
            }
            TYPE_AVATAR => self.set_avatar_data(value),
            DATA_PROCESS_STATUE => self.process_statue(value),
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            0..=4 => self.slot(kind),
            DATA_LAST_STATUE_OK => u32::from(self.last_statue_ok),
            _ => ENCOUNTER_NOT_STARTED,
        }
    }

    fn update(&mut self, diff: u32) {
        self.update_avatar_event(diff);
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// `event_antalarion_statue_activation` for one of the six statues: tells the instance to process
/// this statue's activation, and lights the statue's green light if it was the correct next one.
/// Bound once per statue event id (the [`EventCtx`] carries no event id). upstream:
/// `ProcessEventId_event_antalarion_statue_activation`.
pub struct AntalarionStatue {
    /// The statue event id this binding fires for. upstream: the matched `m_aAtalaiStatueEvents` id.
    pub event_id: u32,
}

impl EventScript for AntalarionStatue {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: return once the puzzle is over (Atalarion summoned/dead).
        if ctx.map_get_data(TYPE_ATALARION) != ENCOUNTER_NOT_STARTED {
            return;
        }
        ctx.map_set_data(DATA_PROCESS_STATUE, self.event_id);
        let statue = ctx.target();
        if ctx.map_get_data(DATA_LAST_STATUE_OK) == 1 {
            // The correct statue: raise the dormant green light beside it (the clicked statue, the
            // event's target) for half an hour. upstream: `GetClosestGameObjectWithEntry(
            // (GameObject*)pTarget, GO_ATALAI_LIGHT, INTERACTION_DISTANCE)` →
            // `DoRespawnGameObject(pLight->GetObjectGuid(), 30 * MINUTE)`.
            ctx.respawn_nearest_gameobject(
                statue,
                GO_ATALAI_LIGHT,
                LIGHT_SEARCH_RANGE,
                LIGHT_UPTIME_SECS,
            );
        } else if let Some(trap) = GO_ATALAI_TRAPS
            .iter()
            .find_map(|&trap| ctx.nearest_gameobject_guid_to(statue, trap, LIGHT_SEARCH_RANGE))
        {
            // A wrong statue springs the first Atal'ai trap found beside it on the player.
            // upstream: the `else` arm — `GetClosestGameObjectWithEntry(pTarget, GO_ATALAI_TRAP_1
            // / _2 / _3, INTERACTION_DISTANCE)` → `pTrap->Use((Unit*)pSource)`.
            ctx.use_gameobject(trap);
        }
    }
}

/// `event_avatar_of_hakkar`: Awaken the Soulflayer (spell 12346's `SEND_EVENT` 8502) starts the
/// summoning ritual. upstream: `ProcessEventId_event_avatar_of_hakkar`.
pub struct AvatarOfHakkarEvent;

impl EventScript for AvatarOfHakkarEvent {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: only (re)start from a fresh or failed state.
        let avatar = ctx.map_get_data(TYPE_AVATAR);
        if avatar == ENCOUNTER_NOT_STARTED || avatar == ENCOUNTER_FAIL {
            ctx.map_set_data(TYPE_AVATAR, ENCOUNTER_IN_PROGRESS);
        }
    }
}

/// `go_eternal_flame`: dousing an Eternal Flame (with Hakkari blood) counts toward the Avatar, but
/// only while the ritual is in progress. Bound by entry to the four flames. upstream:
/// `GOUse_go_eternal_flame`.
pub struct EternalFlame;

impl GoUseScript for EternalFlame {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_AVATAR) != ENCOUNTER_IN_PROGRESS {
            return false;
        }
        // Douse it. The instance counts the flame (and gates it on any live Suppressor).
        ctx.map_set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);
        ctx.set_go_flag(ctx.target(), GO_FLAG_NO_INTERACT, true);
        true
    }
}

/// `GAMEOBJECT_FLAGS` `GO_FLAG_NO_INTERACT` — a doused flame can't be used again. upstream:
/// SharedDefines.h:558 (`0x10`).
const GO_FLAG_NO_INTERACT: u32 = 0x10;

// ── npc_malfurion_stormrage + at_shade_of_eranikus ───────────────────────────────────────────────
// upstream: sunken_templeScripts.cpp `npc_malfurion_stormrage`. Summoned by the Shade of Eranikus
// area trigger, Malfurion fades in, bows, and delivers a short speech before becoming a questgiver.

/// Malfurion's template entry. upstream: `NPC_MALFURION`.
const NPC_MALFURION: u32 = 15_362;
/// Where the Shade of Eranikus trigger summons Malfurion. upstream: `aSunkenTempleLocation[2]`.
const MALFURION_POSITION: (f32, f32, f32, f32) = (-660.5277, -16.7117, -90.8357, 1.6055);
/// The Eranikus quest chain. upstream: `QUEST_THE_CHARGE_OF_DRAGONFLIGHTS` /
/// `QUEST_ERANIKUS_TYRANT_OF_DREAMS`.
const QUEST_THE_CHARGE_OF_DRAGONFLIGHTS: u32 = 8555;
const QUEST_ERANIKUS_TYRANT_OF_DREAMS: u32 = 8733;

/// Malfurion's spawn-in visual. upstream: `SPELL_SPIRIT_SPAWN_IN`.
const SPELL_SPIRIT_SPAWN_IN: u32 = 17_321;
/// Malfurion's intro emote + speech lines (`script_texts`). upstream: `EMOTE_MALFURION1`/`SAY_MALFURION1..4`.
const EMOTE_MALFURION1: i32 = -1_109_000;
const SAY_MALFURION1: i32 = -1_109_001;
const SAY_MALFURION2: i32 = -1_109_002;
const SAY_MALFURION3: i32 = -1_109_003;
const SAY_MALFURION4: i32 = -1_109_004;
/// Emote ids. upstream: SharedDefines.h `EMOTE_ONESHOT_BOW`/`EMOTE_STATE_TALK`/`EMOTE_STATE_NONE`.
const EMOTE_ONESHOT_BOW: u32 = 2;
const EMOTE_STATE_TALK: u32 = 378;
const EMOTE_STATE_NONE: u32 = 30;
/// `UNIT_NPC_FLAG_QUESTGIVER`, hidden during the speech. upstream: Unit.h.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// The number of speech steps + the opening delay. upstream: `MAX_MALFURION_TEMPLE_SPEECHES` / the
/// `3000` `m_uiSayTimer` seed.
const MAX_MALFURION_SPEECH: u8 = 6;
const MALFURION_INTRO_MS: u32 = 3_000;

/// upstream: `npc_malfurionAI` — the Sunken Temple speech (he is only ever summoned here, so the
/// upstream `IsDungeon()` gate is implicitly satisfied and not re-checked).
pub struct MalfurionStormrageAi {
    /// The current speech step (0..6). upstream: `m_uiSpeech`.
    speech: u8,
    /// Time to the next speech line. upstream: `m_uiSayTimer`.
    say_ms: u32,
}

impl Default for MalfurionStormrageAi {
    fn default() -> Self {
        MalfurionStormrageAi {
            speech: 0,
            say_ms: MALFURION_INTRO_MS,
        }
    }
}

impl CreatureScript for MalfurionStormrageAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the ctor — fade in, hush the questgiver flag for the speech, greet the raid.
        *self = MalfurionStormrageAi::default();
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_SPIRIT_SPAWN_IN, TRIGGERED_OLD_TRIGGERED)` —
        // the triggered cast upstream means, which its flag turns into an untriggered
        // `CAST_INTERRUPT_PREVIOUS` one: UPSTREAM_BUGS.md (Script casts hand a `TriggerCastFlags`
        // value to `DoCastSpellIfCan`'s `CastFlags`).
        ctx.cast_triggered_at_self(SPELL_SPIRIT_SPAWN_IN);
        ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
        ctx.script_text(EMOTE_MALFURION1, None);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the timed temple speech.
        if self.speech >= MAX_MALFURION_SPEECH {
            return;
        }
        if self.say_ms > diff {
            self.say_ms -= diff;
            return;
        }
        match self.speech {
            0 => {
                ctx.emote(EMOTE_ONESHOT_BOW);
                self.say_ms = 2_000;
            }
            1 => {
                ctx.script_text(SAY_MALFURION1, None);
                ctx.set_emote_state(EMOTE_STATE_TALK);
                self.say_ms = 12_000;
            }
            2 => {
                ctx.script_text(SAY_MALFURION2, None);
                self.say_ms = 12_000;
            }
            3 => {
                ctx.script_text(SAY_MALFURION3, None);
                self.say_ms = 11_000;
            }
            4 => {
                ctx.script_text(SAY_MALFURION4, None);
                self.say_ms = 4_000;
            }
            _ => {
                // Speech over: restore the questgiver flag and drop the talk emote.
                ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
                ctx.set_emote_state(EMOTE_STATE_NONE);
            }
        }
        self.speech += 1;
    }
}

/// `spell_summon_hakkar` (12639): the Shade self-casts it on the fourth flame, transforming into the
/// Avatar of Hakkar. upstream: `SummonHakkar` `SpellScript`.
pub struct SummonHakkar;

impl SpellScript for SummonHakkar {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // The caster (the Shade) becomes the Avatar. upstream: UpdateEntry(NPC_AVATAR_OF_HAKKAR).
        ctx.morph(NPC_AVATAR_OF_HAKKAR);
        ctx.script_text(SAY_AVATAR_SPAWN, None);
    }
}

/// How far round the caster `spell_hakkar_summoned` sweeps the evil circles. upstream: the
/// `40.0f` of `HakkarSummoned`'s `GetGameObjectListWithEntryInGrid`.
const EVIL_CIRCLE_SWEEP_RANGE: f32 = 40.0;

/// `spell_hakkar_summoned` (12948, "Avatar of Hakkar is summoned"): force-despawns every evil
/// summoning circle within 40 yd of the caster, since no more Hakkari come once the Avatar stands.
///
/// No 1.12 data row casts 12948 (upstream's own sweep is reached only by a direct cast, e.g. a GM
/// `.cast`), so on a normal run the circles still ride out their 30-minute window; the binding is
/// ported so the spell does what upstream's does when it is cast.
///
/// upstream: `sunken_templeScripts.cpp` `HakkarSummoned` `SpellScript` (`SetForcedDespawn()` +
/// `SetLootState(GO_JUST_DEACTIVATED)` on each circle).
pub struct HakkarSummoned;

impl SpellScript for HakkarSummoned {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        ctx.despawn_gameobjects_near_unit(caster, GO_EVIL_CIRCLE, EVIL_CIRCLE_SWEEP_RANGE);
    }
}

/// What the expired hex lands: the Sandfury-troll transform (aura 56, misc 8505) and the
/// walk-to-Jammal'an charm + slow (auras 6 + 33), both cast by Jammal'an on the hexed target.
/// upstream: the hardcoded `12480` / `12483`.
const SPELL_HEX_OF_JAMMALAN_TRANSFORM: u32 = 12_480;
const SPELL_HEX_OF_JAMMALAN_CHARM: u32 = 12_483;

/// Hex of Jammal'an (12479, Jammal'an's signature dummy aura): when it wears off *on its own* the
/// caster lands the 12480 transform + 12483 on the hexed target. A dispel or a death hands over
/// nothing (upstream gates on `AURA_REMOVE_BY_EXPIRE` only).
///
/// upstream: `HexOfJammalanAura` (`spell_hex_of_jammalan`).
pub struct HexOfJammalanAura;

impl AuraScript for HexOfJammalanAura {
    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        caster: ObjectGuid,
        mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        if mode != AuraRemoveMode::Expire {
            return;
        }
        let me = ctx.me();
        ctx.creature_cast_triggered(caster, me, SPELL_HEX_OF_JAMMALAN_TRANSFORM);
        ctx.creature_cast_triggered(caster, me, SPELL_HEX_OF_JAMMALAN_CHARM);
    }
}

/// `at_shade_of_eranikus`: a player on the Eranikus quest chain (rewarded *The Charge of the
/// Dragonflights*, still working on *Eranikus, Tyrant of the Dreams*) crossing the trigger summons
/// Malfurion to deliver his speech — once. upstream: `AreaTrigger_at_shade_of_eranikus`.
pub struct ShadeOfEranikus;

impl AreaTriggerScript for ShadeOfEranikus {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // Gate on the quest chain: prereq turned in, the Eranikus quest still open.
        if !ctx.quest_rewarded(player, QUEST_THE_CHARGE_OF_DRAGONFLIGHTS)
            || ctx.quest_rewarded(player, QUEST_ERANIKUS_TYRANT_OF_DREAMS)
            || ctx.quest_status(player, QUEST_ERANIKUS_TYRANT_OF_DREAMS)
                == world_core::quests::status::COMPLETE
        {
            return false;
        }
        // Summon Malfurion once (the instance gate stops a re-summon).
        if ctx.map_get_data(TYPE_MALFURION) == ENCOUNTER_IN_PROGRESS {
            return false;
        }
        ctx.summon_at(
            NPC_MALFURION,
            MALFURION_POSITION,
            TempSpawn::dead(),
            None,
            None,
        );
        ctx.map_set_data(TYPE_MALFURION, ENCOUNTER_IN_PROGRESS);
        // upstream: every path returns `false`.
        false
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};
    use world_core::entities::Position;
    use world_core::scripts::{ENCOUNTER_DONE, ENCOUNTER_NOT_STARTED, MapEffect, MapScript};

    use world_core::scripts::{ENCOUNTER_FAIL, ENCOUNTER_IN_PROGRESS, ENCOUNTER_SPECIAL};

    use super::{
        DATA_LAST_STATUE_OK, DATA_PROCESS_STATUE, GO_ATALAI_LIGHT_BIG, GO_ETERNAL_FLAMES,
        GO_EVIL_CIRCLE, GO_FLAG_NO_INTERACT, GO_HAKKAR_DOORS, GO_IDOL_OF_HAKKAR,
        GO_JAMMALAN_BARRIER, InstanceSunkenTemple, NPC_ATALARION, NPC_AVATAR_OF_HAKKAR,
        NPC_HAKKARI_MINION, NPC_JAMMALAN, NPC_SHADE_OF_HAKKAR, NPC_SUPPRESSOR, PROTECTORS,
        SAY_SUPPRESSOR, SPELL_SUMMON_AVATAR, STATUE_EVENTS, SUPPRESSOR_DOORS, TYPE_ATALARION,
        TYPE_AVATAR, TYPE_PROTECTORS, UNIT_FLAG_IMMUNE_TO_PLAYER,
    };

    fn origin() -> Position {
        Position {
            map: 109,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        }
    }

    fn unit(entry: u32) -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, entry, entry)
    }

    fn object(entry: u32, counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::GameObject, entry, counter)
    }

    fn count_summons(effects: &[MapEffect], entry: u32) -> usize {
        effects
            .iter()
            .filter(|e| matches!(e, MapEffect::SummonCreatureAt { entry: e, .. } if *e == entry))
            .count()
    }

    #[test]
    fn the_six_statues_in_order_summon_atalarion() {
        // Arrange
        let mut st = InstanceSunkenTemple::default();

        // Act: activate all six statues in the correct order.
        for &event in &STATUE_EVENTS {
            st.set_data(DATA_PROCESS_STATUE, event);
            assert_eq!(
                st.get_data(DATA_LAST_STATUE_OK),
                1,
                "statue {event} accepted"
            );
        }

        // Assert: Atal'alarion is summoned exactly once.
        assert_eq!(count_summons(&st.take_effects(), NPC_ATALARION), 1);
    }

    #[test]
    fn a_wrong_order_statue_makes_no_progress() {
        // Arrange: the first statue is correct.
        let mut st = InstanceSunkenTemple::default();
        st.set_data(DATA_PROCESS_STATUE, STATUE_EVENTS[0]);
        let _ = st.take_effects();

        // Act: activate the wrong next statue (the fourth instead of the second).
        st.set_data(DATA_PROCESS_STATUE, STATUE_EVENTS[3]);

        // Assert: rejected, no summon, the counter held at one (the second statue still advances).
        assert_eq!(st.get_data(DATA_LAST_STATUE_OK), 0);
        assert!(st.take_effects().is_empty());
        st.set_data(DATA_PROCESS_STATUE, STATUE_EVENTS[1]);
        assert_eq!(
            st.get_data(DATA_LAST_STATUE_OK),
            1,
            "the real second statue still works"
        );
    }

    #[test]
    fn the_last_guardian_drops_the_barrier_and_wakes_jammalan() {
        // Arrange: the six guardians spawn, then Jammal'an spawns immune.
        let mut st = InstanceSunkenTemple::default();
        for &entry in &PROTECTORS {
            st.on_creature_create(entry, unit(entry), origin());
        }
        st.on_creature_create(NPC_JAMMALAN, unit(NPC_JAMMALAN), origin());

        // Act: kill the guardians; only the last opens the gate.
        for (i, &entry) in PROTECTORS.iter().enumerate() {
            st.on_creature_death(entry, unit(entry));
            let effects = st.take_effects();
            let opened = effects
                .iter()
                .any(|e| matches!(e, MapEffect::UseDoorOrButton(GO_JAMMALAN_BARRIER)));
            assert_eq!(
                opened,
                i == PROTECTORS.len() - 1,
                "gate opens only on the last"
            );
            if i == PROTECTORS.len() - 1 {
                // Assert: Jammal'an is made attackable.
                assert!(effects.iter().any(|e| matches!(
                    e,
                    MapEffect::SetCreatureUnitFlag {
                        flag: UNIT_FLAG_IMMUNE_TO_PLAYER,
                        on: false,
                        ..
                    }
                )));
            }
        }
        assert_eq!(st.get_data(TYPE_PROTECTORS), ENCOUNTER_DONE);
        assert_eq!(st.get_data(TYPE_ATALARION), ENCOUNTER_NOT_STARTED);
    }

    /// Brings the Avatar ritual to `IN_PROGRESS` with the Shade spawned.
    fn start_avatar_ritual() -> InstanceSunkenTemple {
        let mut st = InstanceSunkenTemple::default();
        st.set_data(TYPE_AVATAR, ENCOUNTER_IN_PROGRESS);
        // The Shade spawns from the IN_PROGRESS summon.
        st.on_creature_create(NPC_SHADE_OF_HAKKAR, unit(NPC_SHADE_OF_HAKKAR), origin());
        let _ = st.take_effects();
        st
    }

    #[test]
    fn ringing_the_gong_summons_the_shade_of_hakkar() {
        // Arrange / Act
        let mut st = InstanceSunkenTemple::default();
        st.set_data(TYPE_AVATAR, ENCOUNTER_IN_PROGRESS);

        // Assert
        assert_eq!(st.get_data(TYPE_AVATAR), ENCOUNTER_IN_PROGRESS);
        assert_eq!(count_summons(&st.take_effects(), NPC_SHADE_OF_HAKKAR), 1);
    }

    #[test]
    fn ringing_the_gong_raises_the_evil_circles() {
        // Arrange
        let mut st = InstanceSunkenTemple::default();

        // Act: the gong starts the ritual.
        st.set_data(TYPE_AVATAR, ENCOUNTER_IN_PROGRESS);

        // Assert: the dormant circle visuals rise for the event window (upstream's
        // DoRespawnGameObject(evilCircleGuid, 30 * MINUTE) loop).
        assert!(
            st.take_effects().contains(&MapEffect::RespawnGameObject {
                entry: GO_EVIL_CIRCLE,
                despawn_secs: 30 * 60,
            }),
            "IN_PROGRESS must raise the evil circles for 30 minutes"
        );
    }

    #[test]
    fn a_wipe_sweeps_the_evil_circles() {
        // Arrange
        let mut st = start_avatar_ritual();

        // Act: the party wipes.
        st.set_data(TYPE_AVATAR, ENCOUNTER_FAIL);

        // Assert: the circles are force-despawned (upstream's SetForcedDespawn +
        // GO_JUST_DEACTIVATED loop).
        assert!(
            st.take_effects().contains(&MapEffect::DespawnGameObject {
                entry: GO_EVIL_CIRCLE
            }),
            "FAIL must sweep the evil circles"
        );
    }

    #[test]
    fn a_re_raised_circle_is_collected_once() {
        // Arrange: the ritual raises a circle, which lands on the map.
        let mut st = start_avatar_ritual();
        let circle = object(GO_EVIL_CIRCLE, 1);
        st.on_object_create(GO_EVIL_CIRCLE, circle);

        // Act: a FAIL sweep parks it and the next gong raises it again — same stable guid.
        st.set_data(TYPE_AVATAR, ENCOUNTER_FAIL);
        st.set_data(TYPE_AVATAR, ENCOUNTER_IN_PROGRESS);
        st.on_object_create(GO_EVIL_CIRCLE, circle);
        let _ = st.take_effects();

        // Assert: the first wave still summons one minion per circle, not one per raise.
        st.update(3_000);
        let minions = st
            .take_effects()
            .iter()
            .filter(|e| {
                matches!(e, MapEffect::SummonCreatureAtObject { entry, .. } if *entry == NPC_HAKKARI_MINION)
            })
            .count();
        assert_eq!(
            minions, 1,
            "one circle must field exactly one first-wave minion"
        );
    }

    #[test]
    fn summoning_atalarion_raises_the_idol_and_the_big_lights() {
        // Arrange
        let mut st = InstanceSunkenTemple::default();

        // Act: solve the statue puzzle.
        for &event in &STATUE_EVENTS {
            st.set_data(DATA_PROCESS_STATUE, event);
        }

        // Assert: the Idol of Hakkar and the big green lights rise with him (upstream
        // DoSpawnAtalarionIfCan's DoRespawnGameObject calls).
        let effects = st.take_effects();
        for entry in [GO_IDOL_OF_HAKKAR, GO_ATALAI_LIGHT_BIG] {
            assert!(
                effects.contains(&MapEffect::RespawnGameObject {
                    entry,
                    despawn_secs: 30 * 60,
                }),
                "the Atalarion summon must raise gameobject {entry} for 30 minutes"
            );
        }
    }

    #[test]
    fn the_ritual_start_and_a_wipe_make_the_eternal_flames_usable() {
        // Arrange: the flames spawn NO_INTERACT (template flags 16); a helper checks all four
        // are handed back.
        fn flames_cleared(effects: &[MapEffect]) -> bool {
            GO_ETERNAL_FLAMES.iter().all(|&entry| {
                effects.contains(&MapEffect::SetGameObjectFlag {
                    entry,
                    flag: GO_FLAG_NO_INTERACT,
                    on: false,
                })
            })
        }
        let mut st = InstanceSunkenTemple::default();

        // Act: the gong starts the ritual.
        st.set_data(TYPE_AVATAR, ENCOUNTER_IN_PROGRESS);

        // Assert: all four flames lose NO_INTERACT (upstream DoUpdateFlamesFlags(false)).
        assert!(
            flames_cleared(&st.take_effects()),
            "IN_PROGRESS must clear NO_INTERACT from the four flames"
        );

        // Act: the party wipes.
        st.set_data(TYPE_AVATAR, ENCOUNTER_FAIL);

        // Assert: the doused flames are reset usable for the next attempt.
        assert!(
            flames_cleared(&st.take_effects()),
            "FAIL must reset the flames for the next attempt"
        );
    }

    #[test]
    fn dousing_four_flames_transforms_the_shade_into_the_avatar() {
        // Arrange
        let mut st = start_avatar_ritual();

        // Act: douse the four flames (no suppressor in the way).
        for _ in 0..4 {
            st.set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);
        }

        // Assert: the fourth flame casts Summon Avatar on the Shade.
        assert!(st.take_effects().iter().any(|e| matches!(
            e,
            MapEffect::CreatureCastSpellTriggered {
                spell: SPELL_SUMMON_AVATAR,
                ..
            }
        )));
    }

    #[test]
    fn a_doused_flame_does_not_count_while_a_suppressor_lives() {
        // Arrange: the ritual is running and a Suppressor is alive.
        let mut st = start_avatar_ritual();
        st.suppressors_alive = 1;

        // Act: dousing a flame arms the grace window instead of advancing.
        st.set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);

        // Assert: no flame counted yet; killing the suppressor then lets the douse count.
        assert_eq!(st.flame_counter, 0);
        st.on_creature_death(NPC_SUPPRESSOR, unit(NPC_SUPPRESSOR));
        st.set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);
        assert_eq!(st.flame_counter, 1);
    }

    #[test]
    fn killing_the_avatar_reopens_the_chamber_doors() {
        // Arrange: the ritual is running (the IN_PROGRESS transition shut the combat doors).
        let mut st = start_avatar_ritual();

        // Act: the Avatar of Hakkar dies.
        st.on_creature_death(NPC_AVATAR_OF_HAKKAR, unit(NPC_AVATAR_OF_HAKKAR));

        // Assert: the DONE transition toggles both doors open again (upstream's unconditional
        // DoUseDoorOrButton after the branch arms).
        let effects = st.take_effects();
        for &door in &GO_HAKKAR_DOORS {
            assert!(
                effects
                    .iter()
                    .any(|e| matches!(e, MapEffect::UseDoorOrButton(entry) if *entry == door)),
                "door {door} must reopen on the Avatar's death"
            );
        }
        assert_eq!(st.get_data(TYPE_AVATAR), ENCOUNTER_DONE);
    }

    #[test]
    fn a_suppressor_walks_in_on_the_path_of_its_spawn_door() {
        // Arrange: a doused flame schedules the next Suppressor 15-45 s out.
        let mut st = start_avatar_ritual();
        st.set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);
        let _ = st.take_effects();

        // Act: run the ritual clock past the widest possible timer.
        st.update(45_000);

        // Assert: the Suppressor summon walks the waypoint path matching its door (path 0/1 leads
        // from that doorway to the sleeping Shade).
        let summon = st.take_effects().into_iter().find_map(|e| match e {
            MapEffect::SummonCreatureOnPath {
                entry: NPC_SUPPRESSOR,
                position,
                path_id,
                ..
            } => Some((position, path_id)),
            _ => None,
        });
        let (position, path_id) = summon.expect("a Suppressor spawns once the timer runs out");
        let door = SUPPRESSOR_DOORS
            .get(path_id as usize)
            .expect("the path id is a door index");
        assert!(
            (position.x - door.x).abs() < 0.01 && (position.y - door.y).abs() < 0.01,
            "path {path_id} must start at its own doorway"
        );
    }

    /// The Suppressor is summoned through the Shade of Hakkar — its spawner is the Shade — and with
    /// no Shade standing the expired timer waits for one rather than summoning from nowhere.
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/sunken_temple/sunken_temple.cpp`
    /// (:477-490) — `if (!pShade) return;` then
    /// `pShade->SummonCreature(NPC_SUPPRESSOR, …)`.
    #[test]
    fn the_suppressor_is_summoned_through_the_shade() {
        let summoners = |effects: Vec<MapEffect>| -> Vec<ObjectGuid> {
            effects
                .into_iter()
                .filter_map(|e| match e {
                    MapEffect::SummonCreatureOnPath {
                        entry: NPC_SUPPRESSOR,
                        summoner,
                        ..
                    } => Some(summoner),
                    _ => None,
                })
                .collect()
        };
        let mut st = start_avatar_ritual();
        st.set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);
        let _ = st.take_effects();
        st.update(45_000);
        assert_eq!(
            summoners(st.take_effects()),
            [unit(NPC_SHADE_OF_HAKKAR)],
            "made through the Shade"
        );

        // No Shade: nothing is summoned, and the due timer fires once one stands again.
        let mut st = start_avatar_ritual();
        st.set_data(TYPE_AVATAR, ENCOUNTER_SPECIAL);
        st.shade = None;
        let _ = st.take_effects();
        st.update(45_000);
        assert!(summoners(st.take_effects()).is_empty());
        st.on_creature_create(NPC_SHADE_OF_HAKKAR, unit(NPC_SHADE_OF_HAKKAR), origin());
        let _ = st.take_effects();
        // The timer was left where it fell due, so the next tick that covers it fires.
        st.update(45_000);
        assert_eq!(summoners(st.take_effects()), [unit(NPC_SHADE_OF_HAKKAR)]);
    }

    #[test]
    fn a_spawned_suppressor_yells_its_arrival() {
        // Arrange
        let mut st = start_avatar_ritual();

        // Act: the summoned Suppressor lands on the map.
        st.on_creature_create(NPC_SUPPRESSOR, unit(NPC_SUPPRESSOR), origin());

        // Assert: it speaks one of the four SAY_SUPPRESSOR lines.
        assert!(
            st.take_effects().iter().any(|e| matches!(
                e,
                MapEffect::MonsterScriptTextGuid { text_id, .. }
                    if SAY_SUPPRESSOR.contains(text_id)
            )),
            "the arriving Suppressor must yell one of its four lines"
        );
    }

    #[test]
    fn hex_of_jammalan_expiry_pipeline_is_bound() {
        // Arrange
        let registry = crate::registry();

        // Act / Assert — Jammal'an's EventAI casts 12479 every fight; without the aura script the
        // dummy hex expires silently and his signature transform + charm never land.
        assert!(
            registry.aura_script(12_479).is_some(),
            "Hex of Jammal'an (12479) must cast 12480 + 12483 when the hex expires"
        );
    }
}

#[cfg(test)]
mod statue_light_tests {
    use world_core::scripts::EventScript;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        AntalarionStatue, GO_ATALAI_LIGHT, GO_ATALAI_TRAPS, InstanceSunkenTemple, STATUE_EVENTS,
    };

    /// The Atal'ai statue `gameobject` the player clicks (any entry will do for the search anchor).
    const GO_ATALAI_STATUE_S: u32 = 148_830;

    /// The correct statue lights the small green light beside it — a dormant spawn raised for half
    /// an hour — and leaves the other statues' lights dark.
    /// upstream: `sunken_templeScripts.cpp` `ProcessEventId_event_antalarion_statue_activation` —
    /// `GetClosestGameObjectWithEntry((GameObject*)pTarget, GO_ATALAI_LIGHT, INTERACTION_DISTANCE)`
    /// → `DoRespawnGameObject(pLight->GetObjectGuid(), 30 * MINUTE)`.
    #[tokio::test]
    async fn the_correct_statue_raises_its_green_light() {
        // Arrange — the first statue, its dormant light beside it, another statue's light afar.
        let mut map = ScriptHarness::new().with_map_script(Box::<InstanceSunkenTemple>::default());
        map.load_grid_at(0.0, 0.0);
        let player = map.spawn_player_at(10.0, 0.0, 0.0);
        let statue = map.spawn_gameobject(GO_ATALAI_STATUE_S, |_| {});
        let near_light = map.spawn_dormant_gameobject(GO_ATALAI_LIGHT, 43_200, |go| {
            go.position.x = 2.0;
        });
        let far_light = map.spawn_dormant_gameobject(GO_ATALAI_LIGHT, 43_200, |go| {
            go.position.x = 40.0;
        });
        let statue_event = AntalarionStatue {
            event_id: STATUE_EVENTS[0],
        };

        // Act
        statue_event.process(&mut map.event_ctx(player, statue));

        // Assert
        assert!(map.gameobject_spawned(near_light));
        assert!(!map.gameobject_spawned(far_light));
    }

    /// A wrong statue springs the Atal'ai trap beside it, and lights nothing.
    /// upstream: the same handler's `else` arm — `pTrap->Use((Unit*)pSource)`.
    #[tokio::test]
    async fn a_wrong_statue_springs_its_trap() {
        // Arrange — the fourth statue clicked first; a trap beside it, a dormant light too. The
        // trap's spell is a plain aura here, so its landing on the player shows the spring.
        const TRAP_SPELL: u32 = 12_345;
        let mut spell = world_core::spells::SpellTemplate::test_zeroed();
        spell.id = TRAP_SPELL;
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.apply_aura = [4, 0, 0];
        let mut map = ScriptHarness::new()
            .with_spells([spell])
            .with_map_script(Box::<InstanceSunkenTemple>::default());
        map.load_grid_at(0.0, 0.0);
        let player = map.spawn_player_at(10.0, 0.0, 0.0);
        let statue = map.spawn_gameobject(GO_ATALAI_STATUE_S, |_| {});
        let trap = map.spawn_gameobject(GO_ATALAI_TRAPS[0], |go| {
            go.position.x = 1.0;
            go.go_type = 6;
            go.data[3] = TRAP_SPELL;
        });
        let light = map.spawn_dormant_gameobject(GO_ATALAI_LIGHT, 43_200, |go| {
            go.position.x = 2.0;
        });
        let statue_event = AntalarionStatue {
            event_id: STATUE_EVENTS[3],
        };
        // Act
        statue_event.process(&mut map.event_ctx(player, statue));

        // Assert
        assert!(
            !map.aura_casters(player, TRAP_SPELL).is_empty(),
            "the trap {trap:?} was sprung on the player"
        );
        assert!(!map.gameobject_spawned(light));
    }
}

#[cfg(test)]
mod hakkar_summoned_tests {
    use world_core::scripts::SpellScript;
    use world_core::world::testkit::ScriptHarness;

    use super::{GO_EVIL_CIRCLE, HakkarSummoned, NPC_AVATAR_OF_HAKKAR};

    /// "Avatar of Hakkar is summoned" (12948) sweeps the evil circles within 40 yd of its caster and
    /// leaves the ones beyond. upstream: `sunken_templeScripts.cpp` `HakkarSummoned`
    /// (`GetGameObjectListWithEntryInGrid(…, caster, GO_EVIL_CIRCLE, 40.0f)` → `SetForcedDespawn()`).
    #[tokio::test]
    async fn the_avatar_summoned_spell_sweeps_the_nearby_evil_circles() {
        // Arrange — the Avatar at the origin, one circle beside it and one 60 yd away.
        let mut map = ScriptHarness::new();
        let avatar = map.spawn_creature(NPC_AVATAR_OF_HAKKAR, |_| {});
        let near = map.spawn_gameobject(GO_EVIL_CIRCLE, |go| go.position.x = 10.0);
        let far = map.spawn_gameobject(GO_EVIL_CIRCLE, |go| go.position.x = 60.0);

        // Act
        HakkarSummoned.on_effect(&mut map.ctx(avatar), avatar);

        // Assert
        assert!(
            !map.gameobject_spawned(near),
            "the circle in range is swept"
        );
        assert!(map.gameobject_spawned(far), "the circle beyond 40 yd stays");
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

    /// Malfurion fades in on the triggered cast upstream means — not the untriggered
    /// `CAST_INTERRUPT_PREVIOUS` cast its `TRIGGERED_OLD_TRIGGERED` turns into. Fixed here:
    /// `UPSTREAM_BUGS.md` (Script casts hand a `TriggerCastFlags` value to `DoCastSpellIfCan`'s
    /// `CastFlags`). upstream: `sunken_templeScripts.cpp` `npc_malfurionAI` ctor
    /// (`DoCastSpellIfCan(m_creature, SPELL_SPIRIT_SPAWN_IN, TRIGGERED_OLD_TRIGGERED)`)
    #[tokio::test]
    async fn malfurion_fades_in_on_a_triggered_cast() {
        let mut fade = SpellTemplate::test_zeroed();
        fade.id = SPELL_SPIRIT_SPAWN_IN;
        fade.effect = [6, 0, 0];
        fade.apply_aura = [4, 0, 0];
        fade.implicit_target_a = [1, 0, 0];
        let mut map = ScriptHarness::new().with_spells([fade]);
        let player = map.spawn_player();
        let malfurion = map.spawn_creature(NPC_MALFURION, |_| {});
        let _ = map.sent_opcodes(player);

        MalfurionStormrageAi::default().reset(&mut map.ctx(malfurion));

        assert_eq!(
            map.aura_casters(malfurion, SPELL_SPIRIT_SPAWN_IN),
            vec![malfurion]
        );
        assert!(
            !map.sent_opcodes(player).contains(&SMSG_SPELL_START),
            "a triggered cast is not announced"
        );
    }
}
