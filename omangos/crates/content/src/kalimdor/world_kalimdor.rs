//! The Kalimdor continent map script: cross-script shared state for map 1's scripted
//! world events. Only the data slots consumed by ported scripts are implemented; the
//! C++ original's other slots (the Theramore guns, the War Effort gong, …) land here as their
//! scripts arrive.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/world_kalimdor.cpp`
//! [`world_map_kalimdor`].
//!
//! # What is ported
//!
//! - **The Lunar Festival "Omen" world boss** (quest 8868, `TYPE_OMEN`): a player firing a
//!   statically-placed Cluster Launcher ([`GoOmenCluster`](super::moonglade::GoOmenCluster)) raises
//!   `TYPE_OMEN` to [`ENCOUNTER_NOT_STARTED`], which this map treats as a rocket-launch tally — every
//!   30th launch (or, by a coin-flip before then, a one-off wave of Minions of Omen) summons Omen at
//!   the Lake Elune'ara shore, walks him to the bank, and arms his reset clock. Killing Omen flips the
//!   slot to [`ENCOUNTER_DONE`]; 5 s later his corpse self-casts Omen's Moonlight (the Elune's
//!   Blessing buff/credit traps), and 5 min later the corpse despawns and the encounter re-arms.
//!   upstream: `SetData(TYPE_OMEN, …)` + `Update`'s `m_uiOmenResetTimer`/`m_uiOmenMoonlightTimer`.
//! - **Freedom for All Creatures** (quest 2969): the sprite-darter cage counter (`TYPE_FREEDOM_CREATURES`).
//! - **Hive'Ashi tower wave cooldown** (quest 1126, `TYPE_HIVE`): the `at_hive_tower` area trigger
//!   summons three drones and flips this slot to in-progress; this map then runs the 5-minute reset
//!   timer that re-arms the trigger. upstream: `SetData(TYPE_HIVE, …)` + `Update`'s `m_uiDronesTimer`.
//!
//! - **The Murkdeep escalation** (quest 4740, "WANTED: Murkdeep!"): the Darkshore shore event. The
//!   `at_murkdeep` area trigger kicks off a wave by raising [`TYPE_MURKDEEP`] (this map then scatters
//!   the first three Greymist Coastrunners), and the map's `on_creature_killed` hook drives the
//!   escalation — three summoned coastrunners → two warriors → Murkdeep + a hunter. The counter only
//!   advances for *temporary summons*, so a world-spawned coastrunner's death never escalates it.
//!   upstream: `world_kalimdor` `OnCreatureDeath` (the `NPC_GREYMIST_*` arms).

use std::collections::HashMap;

use crate::world_scripts::scourge_invasion::NPC_NECROPOLIS_HEALTH;
use rand::Rng;
use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, MapEffect,
    MapScript,
};

/// The Lunar Festival "Omen" world-boss slot (quest 8868). upstream: `world_kalimdor.h` `TYPE_OMEN`.
pub const TYPE_OMEN: u32 = 0;

/// The Hive'Ashi tower (Silithus, quest 1126) slot. upstream: `world_kalimdor.h` `TYPE_HIVE`.
pub const TYPE_HIVE: u32 = 1;

/// The "Freedom for All Creatures" (quest 2969) slot. upstream: `world_kalimdor.h`.
pub const TYPE_FREEDOM_CREATURES: u32 = 3;

/// Freed darters needed before the slot flips to done. upstream: the `>= 6` check.
const FREEDOM_DARTERS_REQUIRED: u32 = 6;

/// How long a Hive'Ashi Drone wave keeps the tower's trigger on cooldown before the slot resets.
/// upstream: `world_kalimdor.cpp` `m_uiDronesTimer = 5 * MINUTE * IN_MILLISECONDS`.
const HIVE_DRONES_TIMER_MS: u32 = 300_000;

/// The "WANTED: Murkdeep!" (quest 4740) wave slot. Not an `m_encounter[]` index upstream — the C++
/// keeps the wave count in a plain `m_uiMurkdeepAdds_KilledAddCount` member — but the area trigger
/// needs a way to ask this map to start a wave, so the `at_murkdeep` → map handoff rides a data slot
/// the same way `at_hive_tower` does. Raising it to [`ENCOUNTER_IN_PROGRESS`] scatters the opening
/// three coastrunners. upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_murkdeep`'s spawn loop.
pub const TYPE_MURKDEEP: u32 = 5;

/// Greymist Coastrunner — the opening wave (three, summoned by the area trigger). upstream:
/// `world_kalimdor.h` `NPC_GREYMIST_COASTRUNNNER`.
const NPC_GREYMIST_COASTRUNNER: u32 = 2202;
/// Greymist Warrior — the second wave (two, on the third coastrunner's death). upstream:
/// `world_kalimdor.h` `NPC_GREYMIST_WARRIOR`.
const NPC_GREYMIST_WARRIOR: u32 = 2205;
/// Greymist Hunter — Murkdeep's escort in the final wave. upstream: `world_kalimdor.h`
/// `NPC_GREYMIST_HUNTER`.
const NPC_GREYMIST_HUNTER: u32 = 2206;
/// Murkdeep — the quest target, summoned with the hunter once both warriors are down. upstream:
/// `world_kalimdor.h` `NPC_MURKDEEP`.
const NPC_MURKDEEP: u32 = 10_323;

/// The Murkdeep wave spawn anchor (`POS_IDX_MURKDEEP_SPAWN`): each wave member is rolled within 5
/// yards of this point. upstream: `world_kalimdor.h` `aSpawnLocations[POS_IDX_MURKDEEP_SPAWN]`.
const MURKDEEP_SPAWN: (f32, f32, f32, f32) = (4981.031, 597.955, -1.361, 4.82);
/// The Murkdeep wave move anchor (`POS_IDX_MURKDEEP_MOVE`): each member runs to a point rolled within
/// 5 yards of this, fanning the murlocs out across the shore instead of stacking them on the spawn.
/// upstream: `world_kalimdor.h` `aSpawnLocations[POS_IDX_MURKDEEP_MOVE]`.
const MURKDEEP_MOVE: (f32, f32, f32, f32) = (4_988.97, 547.002, 5.379, 0.0);
/// The spawn/move scatter radius the C++ rolls each `GetRandomPoint` within. upstream: the `5.0f`
/// passed to both `GetRandomPoint` calls.
const MURKDEEP_SCATTER_RADIUS: f32 = 5.0;

/// Coastrunner deaths that summon the two warriors. upstream: `m_uiMurkdeepAdds_KilledAddCount == 3`.
const COASTRUNNERS_PER_WAVE: u8 = 3;
/// Warrior deaths that summon Murkdeep + a hunter. upstream: `m_uiMurkdeepAdds_KilledAddCount == 2`.
const WARRIORS_PER_WAVE: u8 = 2;

/// Omen — the Lunar Festival world boss, summoned at the Lake Elune'ara shore. upstream:
/// `world_kalimdor.h` `NPC_OMEN`.
const NPC_OMEN: u32 = 15_467;
/// Minion of Omen — the consolation wave that sometimes launches instead of Omen. upstream:
/// `world_kalimdor.h` `NPC_MINION_OMEN`.
const NPC_MINION_OMEN: u32 = 15_466;
/// Omen's Moonlight — the dead Omen's self-cast that summons the Elune's Blessing buff/quest-credit
/// traps for the players who downed him. upstream: `world_kalimdor.h` `SPELL_OMEN_MOONLIGHT`.
const SPELL_OMEN_MOONLIGHT: u32 = 26_392;
/// Cluster-launcher uses before a launch is forced to summon Omen rather than (maybe) his minions.
/// upstream: `world_kalimdor.h` `MAX_ROCKETS`.
const MAX_ROCKETS: u8 = 30;

/// Omen's summon point (`POS_IDX_OMEN_SPAWN`, upstream "guesswork" — rounded to f32 precision).
/// upstream: `world_kalimdor.h` `aSpawnLocations`.
const OMEN_SPAWN: (f32, f32, f32, f32) = (7564.1, -2835.69, 447.37, 3.98);
/// The lake-bank point Omen walks to after being summoned (`POS_IDX_OMEN_MOVE`). upstream:
/// `world_kalimdor.h` `aSpawnLocations`.
const OMEN_MOVE: (f32, f32, f32, f32) = (7528.43, -2889.84, 459.37, 0.0);
/// The point id Omen's walk-to-the-bank reports back on arrival. upstream: `MovePoint(1, …)`.
const OMEN_MOVE_POINT_ID: u32 = 1;
/// The seven Minions of Omen spawn points (`POS_IDX_MINION_OMEN_START..=POS_IDX_MINION_OMEN_STOP`).
/// upstream: `world_kalimdor.h` `aSpawnLocations`.
const MINION_OMEN_SPAWNS: [(f32, f32, f32, f32); 7] = [
    (7669.43, -2869.98, 464.9, 2.6),
    (7621.79, -2861.74, 459.04, 4.15),
    (7597.13, -2885.88, 464.9, 2.88),
    (7594.17, -2856.49, 459.4, 3.17),
    (7477.75, -2849.02, 464.47, 0.14),
    (7507.56, -2818.23, 459.49, 4.63),
    (7558.88, -2856.77, 457.68, 4.31),
];

/// How long a summoned Omen/minion lingers before the engine times the temp summon out — also the
/// window after which an un-engaged Omen's reset clock would fire. upstream: the `15 * MINUTE *
/// IN_MILLISECONDS` despawn/`m_uiOmenResetTimer` passed in the `IN_PROGRESS` arm.
const OMEN_LIFETIME_MS: u32 = 15 * 60 * 1000;
/// How long after Omen dies the encounter holds before the corpse despawns and the slot re-arms —
/// roughly the Moonlight buff's lifetime. upstream: `m_uiOmenResetTimer = 5 * MINUTE * IN_MILLISECONDS`.
const OMEN_DONE_RESET_MS: u32 = 5 * 60 * 1000;
/// The delay after Omen's death before his corpse casts Omen's Moonlight. upstream:
/// `m_uiOmenMoonlightTimer = 5 * IN_MILLISECONDS`.
const OMEN_MOONLIGHT_DELAY_MS: u32 = 5 * 1000;

/// upstream: `world_map_kalimdor` (`InstanceData` for map 1).
#[derive(Default)]
pub struct WorldMapKalimdor {
    /// The per-slot states. upstream: `m_encounter[]`.
    encounters: HashMap<u32, u32>,
    /// Sprite darters freed since the cage was last opened. upstream: `m_freedSpriteDarter`.
    freed_sprite_darters: u32,
    /// Milliseconds remaining before the Hive'Ashi wave's cooldown resets `TYPE_HIVE` (0 = idle).
    /// upstream: `m_uiDronesTimer`.
    drones_timer_ms: u32,
    /// Murkdeep adds killed in the current wave. Counts only temporary summons, and resets to 0 each
    /// time a wave completes. upstream: `m_uiMurkdeepAdds_KilledAddCount`.
    murkdeep_adds_killed: u8,
    /// Cluster-launcher uses tallied since the last Omen reset. upstream: `m_uiRocketsCounter`.
    omen_rockets: u8,
    /// Milliseconds left before the `DONE` encounter despawns Omen's corpse and re-arms (0 = idle).
    /// upstream: `m_uiOmenResetTimer`.
    omen_reset_timer_ms: u32,
    /// Milliseconds left before the dead Omen casts Omen's Moonlight (0 = idle/cast). upstream:
    /// `m_uiOmenMoonlightTimer`.
    omen_moonlight_timer_ms: u32,
    /// Whether the post-death Moonlight credit-cast has already fired this encounter. upstream:
    /// `b_isOmenSpellCreditDone`.
    omen_credit_done: bool,
    /// The live Omen's guid while one is summoned (for the walk-out, the credit-cast, and the reset
    /// despawn). upstream: `GetSingleCreatureFromStorage(NPC_OMEN)` (populated by `OnCreatureCreate`).
    omen_guid: Option<ObjectGuid>,
    /// Every Scourge Invasion necropolis (its `NPC_NECROPOLIS_HEALTH` hub) created on the continent,
    /// for a Necrotic Shard to look for a living one near it. A dead or despawned necropolis stays
    /// listed — the shard's own `IsAlive` test is what skips it — see `UPSTREAM_BUGS.md` (A necropolis
    /// death never leaves the continent's necropolis list). upstream: the
    /// `m_npcEntryGuidCollection[NPC_NECROPOLIS_HEALTH]` push in `OnCreatureCreate`.
    necropoli: Vec<ObjectGuid>,
    /// Effects queued by the most recent hook, drained by [`take_effects`](MapScript::take_effects).
    effects: Vec<MapEffect>,
}

/// Builds a [`Position`] on map 1 from a `(x, y, z, o)` anchor tuple — the spawn/move anchors carry an
/// orientation, but the scatter effect rolls its own points so only the coordinates are load-bearing.
fn anchor(point: (f32, f32, f32, f32)) -> Position {
    Position {
        map: 1,
        zone: 0,
        x: point.0,
        y: point.1,
        z: point.2,
        orientation: point.3,
    }
}

/// The spawn-and-scatter effect a Murkdeep wave member uses: summon `entry` near the spawn anchor and
/// run it out toward the move anchor. upstream: `SummonCreature(entry, GetRandomPoint(SPAWN, 5))` +
/// `SetWalk(false)` + `MovePoint(GetRandomPoint(MOVE, 5))`.
fn scatter(entry: u32) -> MapEffect {
    MapEffect::SummonCreatureScatter {
        entry,
        spawn: anchor(MURKDEEP_SPAWN),
        spawn_radius: MURKDEEP_SCATTER_RADIUS,
        destination: anchor(MURKDEEP_MOVE),
        move_radius: MURKDEEP_SCATTER_RADIUS,
        run: true,
    }
}

impl WorldMapKalimdor {
    /// The Omen world-boss clock. It only ticks once the slot is `DONE` (Omen slain), matching
    /// upstream's `if (GetData(TYPE_OMEN) == DONE)` gate: 5 s after death the corpse self-casts
    /// Omen's Moonlight (the credit/buff traps), and 5 min after death the corpse despawns and the
    /// encounter re-arms to idle. upstream: `Update`'s Omen block.
    fn update_omen(&mut self, diff: u32) {
        if self.get_data(TYPE_OMEN) != ENCOUNTER_DONE {
            return;
        }
        // The corpse-despawn/reset clock. Upstream skips the reset while Omen `IsInCombat`, but the
        // slot only reaches DONE through Omen's death, so the stored creature is always a corpse and
        // the skip is vacuous — the despawn is unconditional here. upstream: the `m_uiOmenResetTimer`
        // reset block (despawn + zero the rocket/credit state).
        if self.omen_reset_timer_ms <= diff {
            if let Some(omen) = self.omen_guid.take() {
                self.effects.push(MapEffect::ForcedDespawnCreature(omen));
            }
            self.encounters.insert(TYPE_OMEN, ENCOUNTER_NOT_STARTED);
            self.omen_reset_timer_ms = 0;
            self.omen_rockets = 0;
            self.omen_moonlight_timer_ms = 0;
            self.omen_credit_done = false;
        } else {
            self.omen_reset_timer_ms -= diff;
        }
        // The Moonlight credit-cast: once, 5 s after death, from Omen's corpse (gone after the reset
        // above, so the guard also stops a re-cast on the reset tick). upstream: the
        // `!b_isOmenSpellCreditDone` / `m_uiOmenMoonlightTimer` block.
        if !self.omen_credit_done {
            if self.omen_moonlight_timer_ms <= diff {
                if let Some(omen) = self.omen_guid {
                    self.effects.push(MapEffect::CreatureDeathCast {
                        caster: omen,
                        spell: SPELL_OMEN_MOONLIGHT,
                    });
                    self.omen_credit_done = true;
                }
                self.omen_moonlight_timer_ms = 0;
            } else {
                self.omen_moonlight_timer_ms -= diff;
            }
        }
    }
}

impl MapScript for WorldMapKalimdor {
    fn set_data(&mut self, kind: u32, value: u32) {
        let mut value = value;
        match kind {
            // upstream: SetData's TYPE_FREEDOM_CREATURES arm — opening a cage resets the
            // counter; each freed darter raises SPECIAL, the sixth completing the event.
            TYPE_FREEDOM_CREATURES => match value {
                ENCOUNTER_IN_PROGRESS => self.freed_sprite_darters = 0,
                ENCOUNTER_SPECIAL => {
                    self.freed_sprite_darters += 1;
                    if self.freed_sprite_darters >= FREEDOM_DARTERS_REQUIRED {
                        value = ENCOUNTER_DONE;
                    }
                }
                _ => {}
            },
            // upstream: SetData's TYPE_HIVE arm — a fresh drone wave arms the 5-minute reset timer.
            TYPE_HIVE if value == ENCOUNTER_IN_PROGRESS => {
                self.drones_timer_ms = HIVE_DRONES_TIMER_MS;
            }
            // The `at_murkdeep` handoff: starting a wave scatters the opening three coastrunners and
            // arms a fresh kill counter. There is no upstream slot for this — the C++ spawns the
            // coastrunners straight from the area trigger — but the scatter primitive lives map-side,
            // so the trigger drives it through a data slot like `at_hive_tower` does. upstream:
            // `AreaTrigger_at_murkdeep`'s `for (i = 0; i < 3) SummonCreature(NPC_GREYMIST_COASTRUNNNER)`.
            TYPE_MURKDEEP if value == ENCOUNTER_IN_PROGRESS => {
                self.murkdeep_adds_killed = 0;
                for _ in 0..COASTRUNNERS_PER_WAVE {
                    self.effects.push(scatter(NPC_GREYMIST_COASTRUNNER));
                }
            }
            // upstream: SetData's TYPE_OMEN arm — the Cluster Launchers' rocket tally drives the whole
            // Omen world-boss lifecycle (count → maybe minions → summon Omen → post-kill credit + reset).
            TYPE_OMEN => match value {
                // A launched rocket cluster: tally it. Below the cap a coin-flip may launch the minion
                // wave (only while the slot is still idle, so it happens at most once per cycle); at the
                // cap, summon Omen. The raw NOT_STARTED is never stored — it is the launch counter, not
                // a slot state. upstream: the `m_uiRocketsCounter++` arm with its trailing `return`.
                ENCOUNTER_NOT_STARTED => {
                    self.omen_rockets = self.omen_rockets.saturating_add(1);
                    if self.omen_rockets < MAX_ROCKETS {
                        // upstream `urand(0, 1) < 1` — a 50% chance, gated on the slot still being idle.
                        if self.get_data(TYPE_OMEN) == ENCOUNTER_NOT_STARTED
                            && rand::rng().random_range(0..2) == 0
                        {
                            self.set_data(TYPE_OMEN, ENCOUNTER_SPECIAL);
                        }
                    } else if !matches!(
                        self.get_data(TYPE_OMEN),
                        ENCOUNTER_IN_PROGRESS | ENCOUNTER_DONE
                    ) {
                        self.set_data(TYPE_OMEN, ENCOUNTER_IN_PROGRESS);
                    }
                    return;
                }
                // The minion consolation wave: seven Minions of Omen around the lake. upstream: the
                // `SPECIAL` arm's `for (POS_IDX_MINION_OMEN_START..=STOP) SummonCreature(NPC_MINION_OMEN)`.
                ENCOUNTER_SPECIAL => {
                    for &spawn in &MINION_OMEN_SPAWNS {
                        self.effects.push(MapEffect::SummonCreatureAt {
                            entry: NPC_MINION_OMEN,
                            position: anchor(spawn),
                            despawn_ms: OMEN_LIFETIME_MS,
                        });
                    }
                }
                // Omen himself: summoned at the shore, then (once he lands) walked to the bank by
                // `on_creature_create`. The reset clock is armed here but only consumed once the slot
                // is DONE, matching upstream. upstream: the `IN_PROGRESS` arm's `SummonCreature(NPC_OMEN)`
                // + `MovePoint(1, …)` + `m_uiOmenResetTimer = 15 min`.
                ENCOUNTER_IN_PROGRESS => {
                    self.effects.push(MapEffect::SummonCreatureAt {
                        entry: NPC_OMEN,
                        position: anchor(OMEN_SPAWN),
                        despawn_ms: OMEN_LIFETIME_MS,
                    });
                    self.omen_reset_timer_ms = OMEN_LIFETIME_MS;
                }
                // Omen is dead: arm the 5 s Moonlight credit-cast and the 5 min corpse-despawn/reset.
                // upstream: the `DONE` arm setting `m_uiOmenMoonlightTimer`/`m_uiOmenResetTimer`.
                ENCOUNTER_DONE => {
                    self.omen_moonlight_timer_ms = OMEN_MOONLIGHT_DELAY_MS;
                    self.omen_reset_timer_ms = OMEN_DONE_RESET_MS;
                }
                _ => {}
            },
            _ => {}
        }
        self.encounters.insert(kind, value);
    }

    fn get_data(&self, kind: u32) -> u32 {
        self.encounters
            .get(&kind)
            .copied()
            .unwrap_or(ENCOUNTER_NOT_STARTED)
    }

    fn update(&mut self, diff: u32) {
        self.update_omen(diff);
        // upstream: `Update`'s `m_uiDronesTimer` arm — when the wave cooldown elapses, reset the
        // tower slot so the area trigger can summon the next wave.
        if self.drones_timer_ms == 0 {
            return;
        }
        if self.drones_timer_ms <= diff {
            self.drones_timer_ms = 0;
            self.encounters.insert(TYPE_HIVE, ENCOUNTER_NOT_STARTED);
        } else {
            self.drones_timer_ms -= diff;
        }
    }

    fn select_guids(&self, kind: u32) -> Vec<ObjectGuid> {
        // upstream: `GetCreatureGuidVectorFromStorage(NPC_NECROPOLIS_HEALTH, …)`.
        if kind == NPC_NECROPOLIS_HEALTH {
            self.necropoli.clone()
        } else {
            Vec::new()
        }
    }

    fn on_creature_create(&mut self, entry: u32, guid: ObjectGuid, _position: Position) {
        // The Scourge Invasion necropoli the Necrotic Shards check their camp against. upstream:
        // `OnCreatureCreate`'s `m_npcEntryGuidCollection[NPC_NECROPOLIS_HEALTH].push_back`.
        if entry == NPC_NECROPOLIS_HEALTH && !self.necropoli.contains(&guid) {
            self.necropoli.push(guid);
        }
        // upstream: OnCreatureCreate stores Omen's guid. The summon path fires this once Omen lands,
        // so it doubles as the cue to walk him from the shore down to the lake bank where players
        // fight him. upstream: `m_npcEntryGuidStore[NPC_OMEN]` + the `IN_PROGRESS` arm's `SetWalk(true)`
        // + `MovePoint(1, POS_IDX_OMEN_MOVE)`.
        if entry == NPC_OMEN {
            self.omen_guid = Some(guid);
            self.effects
                .push(MapEffect::SetCreatureWalk { guid, walk: true });
            self.effects.push(MapEffect::CreatureMoveToPoint {
                guid,
                x: OMEN_MOVE.0,
                y: OMEN_MOVE.1,
                z: OMEN_MOVE.2,
                point_id: OMEN_MOVE_POINT_ID,
            });
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnCreatureDeath(NPC_OMEN) → SetData(TYPE_OMEN, DONE) — Omen's death starts the
        // credit-cast + corpse-despawn/reset clock.
        if entry == NPC_OMEN {
            self.set_data(TYPE_OMEN, ENCOUNTER_DONE);
        }
    }

    fn on_creature_killed(
        &mut self,
        entry: u32,
        _guid: ObjectGuid,
        _killer: ObjectGuid,
        is_temporary_summon: bool,
        _position: Position,
    ) {
        // upstream: OnCreatureDeath only counts the adds it summoned for the quest — a world-spawned
        // Greymist of the same entry must never advance the wave.
        if !is_temporary_summon {
            return;
        }
        match entry {
            // upstream: NPC_GREYMIST_COASTRUNNNER arm — the third coastrunner summons two warriors.
            NPC_GREYMIST_COASTRUNNER => {
                self.murkdeep_adds_killed += 1;
                if self.murkdeep_adds_killed == COASTRUNNERS_PER_WAVE {
                    self.murkdeep_adds_killed = 0;
                    for _ in 0..WARRIORS_PER_WAVE {
                        self.effects.push(scatter(NPC_GREYMIST_WARRIOR));
                    }
                }
            }
            // upstream: NPC_GREYMIST_WARRIOR arm — both warriors down summons Murkdeep + a hunter
            // (the loop's `!i ? NPC_MURKDEEP : NPC_GREYMIST_HUNTER`).
            NPC_GREYMIST_WARRIOR => {
                self.murkdeep_adds_killed += 1;
                if self.murkdeep_adds_killed == WARRIORS_PER_WAVE {
                    self.murkdeep_adds_killed = 0;
                    self.effects.push(scatter(NPC_MURKDEEP));
                    self.effects.push(scatter(NPC_GREYMIST_HUNTER));
                }
            }
            _ => {}
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.effects)
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_IN_PROGRESS, ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, MapScript,
    };

    use super::{HIVE_DRONES_TIMER_MS, TYPE_FREEDOM_CREATURES, TYPE_HIVE, WorldMapKalimdor};

    #[test]
    fn sixth_freed_darter_completes_the_event() {
        // Arrange
        let mut map = WorldMapKalimdor::default();
        map.set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_IN_PROGRESS);

        // Act
        for _ in 0..6 {
            map.set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_SPECIAL);
        }

        // Assert
        assert_eq!(map.get_data(TYPE_FREEDOM_CREATURES), ENCOUNTER_DONE);
    }

    #[test]
    fn reopening_the_cage_resets_the_freed_counter() {
        // Arrange: five freed, one short of done.
        let mut map = WorldMapKalimdor::default();
        map.set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_IN_PROGRESS);
        for _ in 0..5 {
            map.set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_SPECIAL);
        }

        // Act: a new cage opening resets, then one more freed darter.
        map.set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_IN_PROGRESS);
        map.set_data(TYPE_FREEDOM_CREATURES, ENCOUNTER_SPECIAL);

        // Assert: the count restarted — still not done.
        assert_eq!(map.get_data(TYPE_FREEDOM_CREATURES), ENCOUNTER_SPECIAL);
    }

    #[test]
    fn hive_wave_resets_after_the_cooldown_elapses() {
        // Arrange: a drone wave arms the slot in-progress + the 5-minute timer.
        let mut map = WorldMapKalimdor::default();
        map.set_data(TYPE_HIVE, ENCOUNTER_IN_PROGRESS);
        assert_eq!(map.get_data(TYPE_HIVE), ENCOUNTER_IN_PROGRESS);

        // Act: time short of the cooldown leaves it active; crossing it resets the slot.
        map.update(HIVE_DRONES_TIMER_MS - 1);
        assert_eq!(map.get_data(TYPE_HIVE), ENCOUNTER_IN_PROGRESS);
        map.update(1);

        // Assert: the trigger is re-armed.
        assert_eq!(map.get_data(TYPE_HIVE), ENCOUNTER_NOT_STARTED);
    }

    #[test]
    fn hive_timer_idle_when_no_wave_is_active() {
        // Arrange / Act: ticking with no wave armed does nothing.
        let mut map = WorldMapKalimdor::default();
        map.update(HIVE_DRONES_TIMER_MS);

        // Assert: the slot stays at its default.
        assert_eq!(map.get_data(TYPE_HIVE), ENCOUNTER_NOT_STARTED);
    }

    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::MapEffect;

    use super::{
        COASTRUNNERS_PER_WAVE, MURKDEEP_MOVE, MURKDEEP_SCATTER_RADIUS, MURKDEEP_SPAWN,
        NPC_GREYMIST_COASTRUNNER, NPC_GREYMIST_HUNTER, NPC_GREYMIST_WARRIOR, NPC_MURKDEEP,
        TYPE_MURKDEEP, WARRIORS_PER_WAVE,
    };

    /// Every necropolis created on the continent is kept for the Necrotic Shards' camp check — once,
    /// however often it is announced — and nothing else is. upstream: `OnCreatureCreate`'s
    /// `m_npcEntryGuidCollection[NPC_NECROPOLIS_HEALTH].push_back` read by
    /// `GetCreatureGuidVectorFromStorage`.
    #[test]
    fn the_continent_keeps_its_necropoli() {
        use crate::world_scripts::scourge_invasion::NPC_NECROPOLIS_HEALTH;
        use world_core::scripts::MapScript as _;
        let mut map = super::WorldMapKalimdor::default();
        let necropolis =
            ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, NPC_NECROPOLIS_HEALTH, 1);
        let other = ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, 1, 2);
        map.on_creature_create(NPC_NECROPOLIS_HEALTH, necropolis, somewhere());
        map.on_creature_create(NPC_NECROPOLIS_HEALTH, necropolis, somewhere());
        map.on_creature_create(1, other, somewhere());

        assert_eq!(map.select_guids(NPC_NECROPOLIS_HEALTH), vec![necropolis]);
        assert!(map.select_guids(1).is_empty());
    }

    fn somewhere() -> Position {
        Position {
            map: 1,
            zone: 0,
            x: 5000.0,
            y: 600.0,
            z: -1.0,
            orientation: 0.0,
        }
    }

    /// The entries summoned by a drained batch of [`MapEffect::SummonCreatureScatter`] effects.
    fn scattered_entries(effects: &[MapEffect]) -> Vec<u32> {
        effects
            .iter()
            .map(|effect| match effect {
                MapEffect::SummonCreatureScatter { entry, .. } => *entry,
                other => panic!("expected a scatter summon, got {other:?}"),
            })
            .collect()
    }

    fn kill_summon(map: &mut WorldMapKalimdor, entry: u32) {
        let guid = ObjectGuid::default();
        map.on_creature_killed(entry, guid, guid, true, somewhere());
    }

    #[test]
    fn area_trigger_handoff_scatters_three_coastrunners() {
        // Arrange / Act: the `at_murkdeep` trigger raises TYPE_MURKDEEP.
        let mut map = WorldMapKalimdor::default();
        map.set_data(TYPE_MURKDEEP, ENCOUNTER_IN_PROGRESS);

        // Assert: three coastrunners are scattered, anchored on the Murkdeep spawn/move points.
        let effects = map.take_effects();
        assert_eq!(
            scattered_entries(&effects),
            vec![NPC_GREYMIST_COASTRUNNER; COASTRUNNERS_PER_WAVE as usize]
        );
        // Each member is anchored on the Murkdeep spawn/move points, not its own position.
        assert_eq!(
            effects.first(),
            Some(&MapEffect::SummonCreatureScatter {
                entry: NPC_GREYMIST_COASTRUNNER,
                spawn: super::anchor(MURKDEEP_SPAWN),
                spawn_radius: MURKDEEP_SCATTER_RADIUS,
                destination: super::anchor(MURKDEEP_MOVE),
                move_radius: MURKDEEP_SCATTER_RADIUS,
                run: true,
            })
        );
    }

    #[test]
    fn only_summoned_coastrunners_advance_the_wave() {
        // Arrange: two summoned coastrunners down.
        let mut map = WorldMapKalimdor::default();
        kill_summon(&mut map, NPC_GREYMIST_COASTRUNNER);
        kill_summon(&mut map, NPC_GREYMIST_COASTRUNNER);
        assert!(map.take_effects().is_empty());

        // Act: a *world-spawned* coastrunner dies — it must not count.
        let guid = ObjectGuid::default();
        map.on_creature_killed(NPC_GREYMIST_COASTRUNNER, guid, guid, false, somewhere());

        // Assert: the wave has not advanced.
        assert!(map.take_effects().is_empty());
    }

    #[test]
    fn third_coastrunner_summons_two_warriors() {
        // Arrange: two summoned coastrunners down, nothing queued yet.
        let mut map = WorldMapKalimdor::default();
        kill_summon(&mut map, NPC_GREYMIST_COASTRUNNER);
        kill_summon(&mut map, NPC_GREYMIST_COASTRUNNER);
        let _ = map.take_effects();

        // Act: the third coastrunner dies.
        kill_summon(&mut map, NPC_GREYMIST_COASTRUNNER);

        // Assert: two warriors scatter in.
        assert_eq!(
            scattered_entries(&map.take_effects()),
            vec![NPC_GREYMIST_WARRIOR; WARRIORS_PER_WAVE as usize]
        );
    }

    #[test]
    fn both_warriors_summon_murkdeep_and_a_hunter() {
        // Arrange: drive the wave to the warrior stage and clear what it queued.
        let mut map = WorldMapKalimdor::default();
        for _ in 0..COASTRUNNERS_PER_WAVE {
            kill_summon(&mut map, NPC_GREYMIST_COASTRUNNER);
        }
        let _ = map.take_effects();

        // Act: the first warrior down queues nothing; the second summons the boss wave.
        kill_summon(&mut map, NPC_GREYMIST_WARRIOR);
        assert!(map.take_effects().is_empty());
        kill_summon(&mut map, NPC_GREYMIST_WARRIOR);

        // Assert: Murkdeep first, then his hunter (`!i ? NPC_MURKDEEP : NPC_GREYMIST_HUNTER`).
        assert_eq!(
            scattered_entries(&map.take_effects()),
            vec![NPC_MURKDEEP, NPC_GREYMIST_HUNTER]
        );
    }

    use super::{
        MAX_ROCKETS, NPC_MINION_OMEN, NPC_OMEN, OMEN_DONE_RESET_MS, OMEN_LIFETIME_MS,
        OMEN_MOONLIGHT_DELAY_MS, OMEN_MOVE_POINT_ID, SPELL_OMEN_MOONLIGHT, TYPE_OMEN,
    };

    fn omen_guid() -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, NPC_OMEN, 1)
    }

    /// Bring Omen into the encounter the way the summon path does: store his guid via the create hook
    /// (which also queues his walk to the bank) and clear what it queued.
    fn summon_omen(map: &mut WorldMapKalimdor) -> ObjectGuid {
        let guid = omen_guid();
        map.on_creature_create(NPC_OMEN, guid, somewhere());
        let _ = map.take_effects();
        guid
    }

    #[test]
    fn the_thirtieth_rocket_summons_omen() {
        // Arrange / Act: fire the full cap of cluster launches.
        let mut map = WorldMapKalimdor::default();
        for _ in 0..MAX_ROCKETS {
            map.set_data(TYPE_OMEN, ENCOUNTER_NOT_STARTED);
        }

        // Assert: the encounter is in progress and Omen was summoned at his shore point.
        assert_eq!(map.get_data(TYPE_OMEN), ENCOUNTER_IN_PROGRESS);
        let summoned_omen = map.take_effects().iter().any(|effect| {
            matches!(effect, MapEffect::SummonCreatureAt { entry, .. } if *entry == NPC_OMEN)
        });
        assert!(summoned_omen, "the capped launch should summon Omen");
    }

    #[test]
    fn an_under_cap_launch_never_enters_a_boss_state() {
        // Arrange / Act: a single launch, well under the cap. NOT_STARTED is the rocket counter, not
        // a stored state — it tallies and may roll the 50% minion consolation wave (→ SPECIAL), but
        // must never advance to a real Omen boss state. upstream: the under-cap arm only ever reaches
        // NOT_STARTED/SPECIAL, never IN_PROGRESS/DONE.
        let mut map = WorldMapKalimdor::default();
        map.set_data(TYPE_OMEN, ENCOUNTER_NOT_STARTED);

        // Assert: deterministic regardless of the minion coin-flip — no boss state below the cap.
        let state = map.get_data(TYPE_OMEN);
        assert!(
            state != ENCOUNTER_IN_PROGRESS && state != ENCOUNTER_DONE,
            "an under-cap launch must not summon or finish Omen, got {state}",
        );
    }

    #[test]
    fn minion_wave_summons_seven_minions() {
        // Arrange / Act: the minion consolation branch (what the coin-flip recurses into).
        let mut map = WorldMapKalimdor::default();
        map.set_data(TYPE_OMEN, ENCOUNTER_SPECIAL);

        // Assert: seven Minions of Omen, each a fixed-point timed summon.
        let minions = map
            .take_effects()
            .into_iter()
            .filter(|effect| {
                matches!(effect, MapEffect::SummonCreatureAt { entry, despawn_ms, .. }
                    if *entry == NPC_MINION_OMEN && *despawn_ms == OMEN_LIFETIME_MS)
            })
            .count();
        assert_eq!(minions, super::MINION_OMEN_SPAWNS.len());
        assert_eq!(minions, 7);
    }

    #[test]
    fn summoned_omen_walks_to_the_lake_bank() {
        // Arrange / Act: Omen lands.
        let mut map = WorldMapKalimdor::default();
        let guid = omen_guid();
        map.on_creature_create(NPC_OMEN, guid, somewhere());

        // Assert: he is set walking and sent to the bank, reporting back on the move point.
        assert_eq!(
            map.take_effects(),
            vec![
                MapEffect::SetCreatureWalk { guid, walk: true },
                MapEffect::CreatureMoveToPoint {
                    guid,
                    x: super::OMEN_MOVE.0,
                    y: super::OMEN_MOVE.1,
                    z: super::OMEN_MOVE.2,
                    point_id: OMEN_MOVE_POINT_ID,
                }
            ]
        );
    }

    #[test]
    fn slain_omen_casts_moonlight_once_from_his_corpse() {
        // Arrange: Omen present and then slain.
        let mut map = WorldMapKalimdor::default();
        let guid = summon_omen(&mut map);
        map.on_creature_death(NPC_OMEN, guid);
        assert_eq!(map.get_data(TYPE_OMEN), ENCOUNTER_DONE);

        // Act: the 5-second credit delay elapses.
        map.update(OMEN_MOONLIGHT_DELAY_MS);

        // Assert: his corpse self-casts Omen's Moonlight exactly once.
        assert_eq!(
            map.take_effects(),
            vec![MapEffect::CreatureDeathCast {
                caster: guid,
                spell: SPELL_OMEN_MOONLIGHT,
            }]
        );
        // A further tick does not re-cast it.
        map.update(OMEN_MOONLIGHT_DELAY_MS);
        assert!(map.take_effects().is_empty());
    }

    #[test]
    fn done_encounter_despawns_omen_and_rearms_after_the_reset() {
        // Arrange: a slain Omen who has already cast his credit spell.
        let mut map = WorldMapKalimdor::default();
        let guid = summon_omen(&mut map);
        map.on_creature_death(NPC_OMEN, guid);
        map.update(OMEN_MOONLIGHT_DELAY_MS);
        let _ = map.take_effects();

        // Act: the 5-minute reset clock elapses.
        map.update(OMEN_DONE_RESET_MS);

        // Assert: the corpse is despawned and the slot is back to idle for the next festival round.
        assert_eq!(
            map.take_effects(),
            vec![MapEffect::ForcedDespawnCreature(guid)]
        );
        assert_eq!(map.get_data(TYPE_OMEN), ENCOUNTER_NOT_STARTED);
    }
}
