//! Deadmines instance script (map 36): the wing doors open as their bosses die, and the Defias
//! Cannon blows the Iron Clad Door open (with Mr. Smite's two alarm shouts).
//!
//! Ports the door surface of `instance_deadmines` (`SetData` → `DoUseDoorOrButton`, the `Update`
//! iron-door sequence) plus the `go_defias_cannon` use. The Iron Clad Door is blasted into its
//! wrecked alternative state ([`MapEffect::BlowDoorOpen`]), matching the cannon breach.
//!
//! 1. **Three Defias reinforcement patrols** — ported. upstream: `SpawnFirstDeadminesPatrol` /
//!    `SpawnSecondDeadminesPatrol` / `SpawnThirdDeadminesPatrol`, fired from each wing-boss kill in
//!    `SetData(DONE)` and re-checked in `OnPlayerEnter` for an already-cleared wing. They activate
//!    *specific inactive DB creature spawns* (`GUID_PREFIX + 200..=206`); the engine now keeps those
//!    spawns dormant at load ([`MapScript::inactive_spawn_ids`]) and reveals them with
//!    [`MapEffect::ActivateCreatureSpawn`].
//! 2. **The door's guards come to the breach** — ported. upstream moves spawn guids
//!    `GUID_PREFIX + 148..=150` to the blown door, the first two running and the third walking
//!    ([`MapEffect::MoveCreatureSpawnToDoor`]). Their `creature.id` is `0`: each rolls a Defias Pirate
//!    or a Defias Squallshaper from `creature_spawn_entry`, so they are real spawns, not
//!    placeholders. (vmangos instead rushes every Defias Pirate within 400 yards of Mr. Smite, which
//!    here would be most of the cove; the port followed it once, wrongly reading the three spawns as
//!    empty.)
//! 3. **Mysterious Chest respawn** (`GO_MYSTERIOUS_CHEST` 180024) — ported, via the native
//!    [`MapScript::on_player_enter`] hook: an entering player with quest 7938
//!    (`QUEST_FORTUNE_AWAITS`) complete-but-unrewarded respawns the chest
//!    ([`MapEffect::RespawnGameObject`]) for upstream's HOUR window.
//! 4. **Sneed's Shredder reveal** (Sneed 643 emerging from Shredder 642) — not a script. It is
//!    `EventAI`/DB-driven (a creature death-summon) handled by the `EventAI` runtime from
//!    `creature_ai_scripts` rows, so nothing belongs in this module.
//!
//! Also ports **Mr. Smite** ([`MrSmiteAi`]) — the three-weapon-phase fight (sword → dual axes →
//! two-handed hammer, dashing to his arms chest to swap), instance-independent (the chest position
//! is hardcoded) — and the **Unarmed Woodcutter** aura ([`UnarmedWoodcutter`], spell 6467): a
//! Goblin Woodcarver who hurls his axe (Axe Toss 6466) fights bare-handed until the aura expires.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/deadmines/`
//! [`instance_deadmines`], [`go_defias_cannon`], [`boss_mr_smite`].

use shared::ObjectGuid;
use world_core::ai::cast_flag;
use world_core::quests::status::COMPLETE as QUEST_STATUS_COMPLETE;
use world_core::scripts::{
    AuraRemoveMode, AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_NOT_STARTED, GoUseScript,
    MapEffect, MapScript, POINT_MOTION_TYPE,
};
use world_core::world::{EventCtx, ScriptCtx};

/// Encounter slots. upstream: `deadmines.h` `TYPE_*`.
const TYPE_RHAHKZOR: u32 = 0;
const TYPE_SNEED: u32 = 1;
const TYPE_GILNID: u32 = 2;
const TYPE_IRON_CLAD_DOOR: u32 = 3;

/// The wing bosses. upstream: `NPC_RHAHKZOR` / `NPC_SNEED` / `NPC_GILNID`.
const NPC_RHAHKZOR: u32 = 644;
const NPC_SNEED: u32 = 643;
const NPC_GILNID: u32 = 1763;
/// Mr. Smite, who shouts the alarm when the cannon breaches the door. upstream: `NPC_MR_SMITE`.
const NPC_MR_SMITE: u32 = 646;
/// The Iron Clad Door's guards (`GUID_PREFIX + 148..=150`; each spawn rolls a Defias Pirate or a
/// Defias Squallshaper, `creature_spawn_entry`): the first two run to the blown door, the third
/// walks. upstream: `instance_deadmines::Update` (`for (uint32 i = 148u; i <= 149; ++i)` /
/// `GUID_PREFIX + 150`).
const IRON_CLAD_GUARDS: [(u32, bool); 3] = [
    (DM_GUID_PREFIX + 148, true),
    (DM_GUID_PREFIX + 149, true),
    (DM_GUID_PREFIX + 150, false),
];

/// The wing doors + the Iron Clad Door. upstream: `GO_*_DOOR`.
const GO_FACTORY_DOOR: u32 = 13_965;
const GO_MAST_ROOM_DOOR: u32 = 16_400;
const GO_FOUNDRY_DOOR: u32 = 16_399;
const GO_IRON_CLAD_DOOR: u32 = 16_397;
// The Defias Cannon (`GO_DEFIAS_CANNON` = 16398) is bound to `GoDefiasCannon` by entry in `lib.rs`.

/// The Mysterious Chest, respawned for an entering player carrying the unrewarded "Fortune Awaits".
/// upstream: `GO_MYSTERIOUS_CHEST` / `QUEST_FORTUNE_AWAITS`.
const GO_MYSTERIOUS_CHEST: u32 = 180_024;
const QUEST_FORTUNE_AWAITS: u32 = 7_938;
/// How long the raised Mysterious Chest stands. upstream: `DoRespawnGameObject(GO_MYSTERIOUS_CHEST,
/// HOUR)`.
const CHEST_WINDOW_SECS: u32 = 3_600;

/// The base DB spawn-guid of the Deadmines instance spawns. The three Defias reinforcement patrols
/// are the inactive spawns `PREFIX + 200..=206`, sprung when their wing boss dies (and re-checked on
/// player enter for an already-cleared wing). upstream: `deadmines.h` `GUID_PREFIX`.
const DM_GUID_PREFIX: u32 = 3_600_000;
/// Rhahkzor's wing patrol (Defias Overseer + Evoker). upstream: `SpawnFirstDeadminesPatrol`.
const PATROL_RHAHKZOR: [u32; 2] = [DM_GUID_PREFIX + 200, DM_GUID_PREFIX + 201];
/// Sneed's wing patrol (Defias Evoker + Overseer). upstream: `SpawnSecondDeadminesPatrol`.
const PATROL_SNEED: [u32; 2] = [DM_GUID_PREFIX + 202, DM_GUID_PREFIX + 203];
/// Gilnid's wing patrol (Defias Wizard + two Taskmasters). upstream: `SpawnThirdDeadminesPatrol`.
const PATROL_GILNID: [u32; 3] = [
    DM_GUID_PREFIX + 204,
    DM_GUID_PREFIX + 205,
    DM_GUID_PREFIX + 206,
];
/// All seven reinforcement spawns, kept dormant at load until their wing boss falls. upstream: the
/// `PREFIX + 200..=206` spawns `WorldObject::SpawnCreature` activates.
const REINFORCEMENT_SPAWN_IDS: [u32; 7] = [
    DM_GUID_PREFIX + 200,
    DM_GUID_PREFIX + 201,
    DM_GUID_PREFIX + 202,
    DM_GUID_PREFIX + 203,
    DM_GUID_PREFIX + 204,
    DM_GUID_PREFIX + 205,
    DM_GUID_PREFIX + 206,
];

/// Mr. Smite's two alarm lines. upstream: `INST_SAY_ALARM1` / `INST_SAY_ALARM2`.
const INST_SAY_ALARM1: i32 = -1_036_000;
const INST_SAY_ALARM2: i32 = -1_036_001;

/// The delay before the iron door blows after the cannon fires. upstream: the `500` first step.
const IRON_DOOR_FIRST_MS: u32 = 500;
/// The delay between the door blowing (alarm 1) and Mr. Smite's second shout. upstream: the `15000`.
const IRON_DOOR_SECOND_MS: u32 = 15_000;

/// The Iron Clad Door sequence step. upstream: `m_uiDoorStep`.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum IronDoorStep {
    /// No sequence running. upstream: `m_uiIronDoorTimer == 0`.
    #[default]
    Idle,
    /// Waiting to blow the door + shout the first alarm. upstream: `m_uiDoorStep == 0`.
    Blow,
    /// Waiting to shout the second alarm. upstream: `m_uiDoorStep == 1`.
    SecondShout,
}

/// upstream: `instance_deadmines` (`InstanceData` for map 36).
#[derive(Default)]
pub struct InstanceDeadmines {
    rhahkzor: u32,
    sneed: u32,
    gilnid: u32,
    iron_clad_door: u32,
    /// Countdown within the iron-door sequence (ms). upstream: `m_uiIronDoorTimer`.
    iron_door_timer_ms: u32,
    /// Which step of the iron-door sequence is pending. upstream: `m_uiDoorStep`.
    iron_door_step: IronDoorStep,
    /// Door/text effects queued for the map. upstream: the inline engine calls.
    pending: Vec<MapEffect>,
}

impl InstanceDeadmines {
    /// Queues the activation of a wing's dormant Defias reinforcement patrol. Idempotent — a spawn
    /// already in the world (sprung earlier this run) is a no-op. upstream:
    /// `Spawn{First,Second,Third}DeadminesPatrol`.
    fn spring_patrol(&mut self, spawn_ids: &[u32]) {
        for &spawn_id in spawn_ids {
            self.pending
                .push(MapEffect::ActivateCreatureSpawn { spawn_id });
        }
    }
}

impl MapScript for InstanceDeadmines {
    fn set_data(&mut self, kind: u32, value: u32) {
        match kind {
            TYPE_RHAHKZOR => {
                self.rhahkzor = value;
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_FACTORY_DOOR));
                    self.spring_patrol(&PATROL_RHAHKZOR);
                }
            }
            TYPE_SNEED => {
                self.sneed = value;
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_MAST_ROOM_DOOR));
                    self.spring_patrol(&PATROL_SNEED);
                }
            }
            TYPE_GILNID => {
                self.gilnid = value;
                if value == ENCOUNTER_DONE {
                    self.pending
                        .push(MapEffect::UseDoorOrButton(GO_FOUNDRY_DOOR));
                    self.spring_patrol(&PATROL_GILNID);
                }
            }
            TYPE_IRON_CLAD_DOOR => {
                self.iron_clad_door = value;
                // The cannon firing starts the delayed door-blow sequence.
                if value == ENCOUNTER_DONE {
                    self.iron_door_timer_ms = IRON_DOOR_FIRST_MS;
                    self.iron_door_step = IronDoorStep::Blow;
                }
            }
            _ => {}
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        match kind {
            TYPE_RHAHKZOR => self.rhahkzor,
            TYPE_SNEED => self.sneed,
            TYPE_GILNID => self.gilnid,
            TYPE_IRON_CLAD_DOOR => self.iron_clad_door,
            _ => ENCOUNTER_NOT_STARTED,
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // A door spawning into an already-cleared instance opens at once (reload).
        let done = match entry {
            GO_FACTORY_DOOR => self.rhahkzor == ENCOUNTER_DONE,
            GO_MAST_ROOM_DOOR => self.sneed == ENCOUNTER_DONE,
            GO_FOUNDRY_DOOR => self.gilnid == ENCOUNTER_DONE,
            GO_IRON_CLAD_DOOR => self.iron_clad_door == ENCOUNTER_DONE,
            _ => return,
        };
        if done {
            // The Iron Clad Door reloads already blown apart (its wrecked alternative state), not
            // merely open. upstream: OnObjectCreate's `GO_IRON_CLAD_DOOR` reload arm.
            if entry == GO_IRON_CLAD_DOOR {
                self.pending.push(MapEffect::BlowDoorOpen(entry));
            } else {
                self.pending.push(MapEffect::UseDoorOrButton(entry));
            }
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: ObjectGuid) {
        match entry {
            NPC_RHAHKZOR => self.set_data(TYPE_RHAHKZOR, ENCOUNTER_DONE),
            NPC_SNEED => self.set_data(TYPE_SNEED, ENCOUNTER_DONE),
            NPC_GILNID => self.set_data(TYPE_GILNID, ENCOUNTER_DONE),
            _ => {}
        }
    }

    fn inactive_spawn_ids(&self) -> &'static [u32] {
        &REINFORCEMENT_SPAWN_IDS
    }

    fn on_player_enter(&mut self, _player: ObjectGuid, quest_status: &dyn Fn(u32) -> u8) {
        // Respawn the Mysterious Chest for a player carrying "Fortune Awaits" complete-but-unrewarded
        // (a quest left COMPLETE in the log is, by definition, not yet turned in). upstream:
        // `OnPlayerEnter` → `DoRespawnGameObject(GO_MYSTERIOUS_CHEST, HOUR)`.
        if quest_status(QUEST_FORTUNE_AWAITS) == QUEST_STATUS_COMPLETE {
            self.pending.push(MapEffect::RespawnGameObject {
                entry: GO_MYSTERIOUS_CHEST,
                despawn_secs: CHEST_WINDOW_SECS,
            });
        }
        // A player entering a wing already cleared this run finds its reinforcements already loosed.
        // The activate effect is idempotent, so this only matters for a spawn still dormant.
        // upstream: the `m_firstEnter` patrol spawns in `OnPlayerEnter`.
        if self.rhahkzor == ENCOUNTER_DONE {
            self.spring_patrol(&PATROL_RHAHKZOR);
        }
        if self.sneed == ENCOUNTER_DONE {
            self.spring_patrol(&PATROL_SNEED);
        }
        if self.gilnid == ENCOUNTER_DONE {
            self.spring_patrol(&PATROL_GILNID);
        }
    }

    fn update(&mut self, diff: u32) {
        // upstream: Update — the delayed iron-door blow + Mr. Smite's two alarm shouts.
        if self.iron_door_step == IronDoorStep::Idle || self.iron_door_timer_ms == 0 {
            return;
        }
        if self.iron_door_timer_ms > diff {
            self.iron_door_timer_ms -= diff;
            return;
        }
        match self.iron_door_step {
            IronDoorStep::Blow => {
                self.pending
                    .push(MapEffect::BlowDoorOpen(GO_IRON_CLAD_DOOR));
                self.pending.push(MapEffect::MonsterScriptText {
                    entry: NPC_MR_SMITE,
                    text_id: INST_SAY_ALARM1,
                });
                // The door's three guards come to it: two run, one walks. upstream: the step-0
                // `GetCreature(GUID_PREFIX + 148..=150)` + `MovePoint(door, RUN | WALK)`.
                for (spawn_id, run) in IRON_CLAD_GUARDS {
                    self.pending.push(MapEffect::MoveCreatureSpawnToDoor {
                        spawn_id,
                        door_entry: GO_IRON_CLAD_DOOR,
                        run,
                    });
                }
                self.iron_door_step = IronDoorStep::SecondShout;
                self.iron_door_timer_ms = IRON_DOOR_SECOND_MS;
            }
            IronDoorStep::SecondShout => {
                self.pending.push(MapEffect::MonsterScriptText {
                    entry: NPC_MR_SMITE,
                    text_id: INST_SAY_ALARM2,
                });
                self.iron_door_step = IronDoorStep::Idle;
                self.iron_door_timer_ms = 0;
            }
            IronDoorStep::Idle => {}
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// `go_defias_cannon`: firing the Defias Cannon blows the Iron Clad Door (once). upstream:
/// `GOUse_go_defias_cannon`.
pub struct GoDefiasCannon;

impl GoUseScript for GoDefiasCannon {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        if ctx.map_get_data(TYPE_IRON_CLAD_DOOR) != ENCOUNTER_DONE {
            ctx.map_set_data(TYPE_IRON_CLAD_DOOR, ENCOUNTER_DONE);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use world_core::quests::status::{COMPLETE, INCOMPLETE};
    use world_core::scripts::{ENCOUNTER_DONE, MapEffect, MapScript};

    use super::{
        GO_FACTORY_DOOR, GO_IRON_CLAD_DOOR, GO_MYSTERIOUS_CHEST, IRON_DOOR_FIRST_MS,
        IRON_DOOR_SECOND_MS, InstanceDeadmines, NPC_MR_SMITE, NPC_RHAHKZOR, PATROL_RHAHKZOR,
        QUEST_FORTUNE_AWAITS, REINFORCEMENT_SPAWN_IDS, TYPE_IRON_CLAD_DOOR,
    };

    #[test]
    fn a_wing_bosss_death_opens_its_door() {
        let mut dm = InstanceDeadmines::default();
        dm.on_creature_death(NPC_RHAHKZOR, shared::ObjectGuid::EMPTY);
        assert!(
            dm.take_effects()
                .contains(&MapEffect::UseDoorOrButton(GO_FACTORY_DOOR))
        );
    }

    #[test]
    fn a_wing_bosss_death_springs_its_reinforcement_patrol() {
        // Arrange / Act: Rhahkzor falls.
        let mut dm = InstanceDeadmines::default();
        dm.on_creature_death(NPC_RHAHKZOR, shared::ObjectGuid::EMPTY);

        // Assert: both of his wing's dormant spawns are activated (and only his).
        let effects = dm.take_effects();
        for spawn_id in PATROL_RHAHKZOR {
            assert!(
                effects.contains(&MapEffect::ActivateCreatureSpawn { spawn_id }),
                "spawn {spawn_id} activated"
            );
        }
        // All seven reinforcement guids are declared dormant at load.
        assert_eq!(dm.inactive_spawn_ids(), REINFORCEMENT_SPAWN_IDS);
    }

    #[test]
    fn entering_with_the_unrewarded_quest_respawns_the_chest() {
        // Arrange: a player carrying "Fortune Awaits" complete-but-unrewarded.
        let mut dm = InstanceDeadmines::default();

        // Act
        dm.on_player_enter(shared::ObjectGuid::EMPTY, &|quest| {
            if quest == QUEST_FORTUNE_AWAITS {
                COMPLETE
            } else {
                0
            }
        });

        // Assert
        assert!(dm.take_effects().contains(&MapEffect::RespawnGameObject {
            entry: GO_MYSTERIOUS_CHEST,
            despawn_secs: 3_600,
        }));
    }

    #[test]
    fn entering_with_the_quest_still_incomplete_leaves_the_chest_hidden() {
        // Arrange: the quest is in the log but not yet complete.
        let mut dm = InstanceDeadmines::default();

        // Act
        dm.on_player_enter(shared::ObjectGuid::EMPTY, &|quest| {
            if quest == QUEST_FORTUNE_AWAITS {
                INCOMPLETE
            } else {
                0
            }
        });

        // Assert: no chest respawn (and no stray patrol activation with no boss down).
        assert!(dm.take_effects().is_empty());
    }

    #[test]
    fn the_cannon_blows_the_iron_door_then_smite_shouts_twice() {
        // Arrange: the cannon fires (records the door event).
        let mut dm = InstanceDeadmines::default();
        dm.set_data(TYPE_IRON_CLAD_DOOR, ENCOUNTER_DONE);

        // Act: after the first delay the door blows + alarm 1.
        dm.update(IRON_DOOR_FIRST_MS);
        let blow = dm.take_effects();

        // Assert: door blown apart (wrecked alternative state) + Mr. Smite's first alarm.
        assert!(blow.contains(&MapEffect::BlowDoorOpen(GO_IRON_CLAD_DOOR)));
        assert!(blow.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptText {
                entry: NPC_MR_SMITE,
                ..
            }
        )));

        // The blow brings the door's three guards, and only them: 148 and 149 run, 150 walks.
        let guards: Vec<(u32, bool)> = blow
            .iter()
            .filter_map(|e| match e {
                MapEffect::MoveCreatureSpawnToDoor {
                    spawn_id,
                    door_entry: GO_IRON_CLAD_DOOR,
                    run,
                } => Some((*spawn_id, *run)),
                _ => None,
            })
            .collect();
        assert_eq!(
            guards,
            [(3_600_148, true), (3_600_149, true), (3_600_150, false)]
        );
        assert!(
            !blow
                .iter()
                .any(|e| matches!(e, MapEffect::RushCreaturesToPoint { .. })),
            "no rush of every pirate in the cove"
        );

        // After the second delay, the second alarm (and nothing more after that).
        dm.update(IRON_DOOR_SECOND_MS);
        let second = dm.take_effects();
        assert!(second.iter().any(|e| matches!(
            e,
            MapEffect::MonsterScriptText {
                entry: NPC_MR_SMITE,
                ..
            }
        )));
        dm.update(IRON_DOOR_SECOND_MS);
        assert!(dm.take_effects().is_empty());
    }
}

// ── boss_mr_smite ────────────────────────────────────────────────────────────────────────────────
// upstream: boss_mr_smite.cpp. Edwin's first mate fights in three weapon phases: his sword until
// 66%, when a Smite Stomp staggers the party and he bolts to his arms chest to dual-wield axes;
// below 33% another Stomp and a dash back for the two-handed hammer (+ Smite Hammer), adding Smite
// Slam. Nimble Reflexes rides phase 1, Thrash phase 2. The chest position is fixed (the
// `OnObjectCreate` hook surfaces none), so it is hardcoded rather than read from the instance.

const SAY_SMITE_PHASE_2: i32 = -1_036_002;
const SAY_SMITE_PHASE_3: i32 = -1_036_003;

const SPELL_NIMBLE_REFLEXES: u32 = 6_433;
const SPELL_SMITE_SLAM: u32 = 6_435;
const SPELL_SMITE_STOMP: u32 = 6_432;
const SPELL_SMITE_HAMMER: u32 = 6_436;
const SPELL_SMITE_THRASH: u32 = 12_787;

/// His arms chest — he runs here to swap weapons. upstream: `GO_SMITE_CHEST`'s fixed position.
const SMITE_CHEST_POS: (f32, f32, f32) = (2.69, -781.63, 9.77);

/// The starting sword, the dual axes, and the two-handed hammer he swaps through, each a
/// `(display, [class, subclass, material, inventory_type])` pair resolved from `item_template`
/// (items 2179 / 2183 / 10756). upstream: `EQUIP_ID_*` via `SetEquipmentSlots`.
const SMITE_SWORD_DISPLAY: u32 = 7_420;
const SMITE_SWORD_INFO: [u8; 4] = [2, 7, 1, 13];
const SMITE_AXE_DISPLAY: u32 = 7_427;
const SMITE_AXE_INFO: [u8; 4] = [2, 0, 1, 13];
const SMITE_HAMMER_DISPLAY: u32 = 19_766;
const SMITE_HAMMER_INFO: [u8; 4] = [2, 5, 2, 17];

const VIRTUAL_MAIN_HAND: u8 = 0;
const VIRTUAL_OFF_HAND: u8 = 1;
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_KNEEL: u8 = 8;
/// Weapons stowed / melee weapons drawn. upstream: `SHEATH_STATE_UNARMED` / `SHEATH_STATE_MELEE`.
const SHEATH_STATE_UNARMED: u8 = 0;
const SHEATH_STATE_MELEE: u8 = 1;
/// He breaks for the chest below this (sword → axes). upstream: `GetHealthPercent() < 66.0f`.
const SMITE_AXE_PCT: f32 = 0.66;
/// He swaps to the hammer below this. upstream: `< 33.0f`.
const SMITE_HAMMER_PCT: f32 = 0.33;
/// How long he stands after the Stomp before running for the chest. upstream: the
/// `m_uiEquipTimer = 2500` set with `PHASE_EQUIP_START`.
const SMITE_STOMP_PAUSE_MS: u32 = 2_500;

/// Mr. Smite's weapon-phase state. upstream: the `PHASE_*` enum.
#[derive(PartialEq, Eq, Clone, Copy)]
enum SmiteState {
    Sword,
    Axes,
    Hammer,
    /// Stomped and standing his ground before the run to the chest. upstream: `PHASE_EQUIP_START`.
    Stomped,
    RunningToChest,
    Swapping,
    Resuming,
}

/// upstream: `boss_mr_smiteAI`.
pub struct MrSmiteAi {
    state: SmiteState,
    /// Countdown across the kneel → equip → re-engage beats. upstream: `m_uiEquipTimer`.
    equip_ms: u32,
    slam_ms: u32,
}

impl Default for MrSmiteAi {
    fn default() -> Self {
        MrSmiteAi {
            state: SmiteState::Sword,
            equip_ms: 0,
            slam_ms: 9_000,
        }
    }
}

impl MrSmiteAi {
    /// The Stomp landed: he breaks off combat and stands for 2.5 s before running for the chest.
    /// upstream: the `CAST_OK` arm — `m_uiPhase = PHASE_EQUIP_START; m_uiEquipTimer = 2500;
    /// AttackStop(true)`.
    fn break_off(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_combat_script(true);
        ctx.set_combat_movement(false);
        self.equip_ms = SMITE_STOMP_PAUSE_MS;
        self.state = SmiteState::Stomped;
    }

    /// Dashes to the arms chest to change weapons. upstream: `PhaseEquipStart`.
    fn dash_to_chest(&mut self, ctx: &mut ScriptCtx<'_>) {
        let (x, y, z) = SMITE_CHEST_POS;
        ctx.move_to_point(x, y, z, 0);
        self.state = SmiteState::RunningToChest;
    }
}

impl CreatureScript for MrSmiteAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        *self = MrSmiteAi::default();
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_NIBLE_REFLEXES, CAST_TRIGGERED)`.
        ctx.cast_triggered_at_self(SPELL_NIMBLE_REFLEXES);
        // Restore the starting sword (a mid-swap wipe leaves an axe/hammer override). upstream:
        // `SetEquipmentSlots(true)`.
        ctx.set_virtual_item(VIRTUAL_MAIN_HAND, SMITE_SWORD_DISPLAY, SMITE_SWORD_INFO);
        ctx.clear_virtual_item(VIRTUAL_OFF_HAND);
    }

    // upstream: classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/deadmines/boss_mr_smite.cpp [boss_mr_smiteAI::JustReachedHome]
    fn just_reached_home(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Back home after an evade, Nimble Reflexes goes up again unless he still wears it.
        // upstream: `DoCastSpellIfCan(m_creature, SPELL_NIBLE_REFLEXES, CAST_TRIGGERED |
        // CAST_AURA_NOT_PRESENT)`.
        ctx.cast_with_flags(
            Some(ctx.me()),
            SPELL_NIMBLE_REFLEXES,
            cast_flag::TRIGGERED | cast_flag::AURA_NOT_PRESENT,
        );
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, _point_id: u32) {
        // Reached the chest: stow, kneel, drop the old weapon, and pause for the swap. upstream:
        // `MovementInform` → `SetSheath(SHEATH_STATE_UNARMED)` + `SetStandState(KNEEL)` +
        // `SetEquipmentSlots(false, 0, 0)`.
        if move_type == POINT_MOTION_TYPE && self.state == SmiteState::RunningToChest {
            ctx.set_sheath(SHEATH_STATE_UNARMED);
            ctx.set_stand_state(STAND_STATE_KNEEL);
            ctx.clear_virtual_item(VIRTUAL_MAIN_HAND);
            ctx.clear_virtual_item(VIRTUAL_OFF_HAND);
            self.equip_ms = 3_000;
            self.state = SmiteState::Swapping;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        match self.state {
            SmiteState::Stomped => {
                if self.equip_ms <= diff {
                    self.equip_ms = 0;
                    self.dash_to_chest(ctx);
                } else {
                    self.equip_ms -= diff;
                }
            }
            // Dashing to the chest — the move-inform drives the next beat.
            SmiteState::RunningToChest => {}
            SmiteState::Swapping => {
                if self.equip_ms <= diff {
                    let me = ctx.me();
                    if ctx.health_pct() < SMITE_HAMMER_PCT {
                        // It's Hammer, go Hammer!
                        ctx.set_virtual_item(
                            VIRTUAL_MAIN_HAND,
                            SMITE_HAMMER_DISPLAY,
                            SMITE_HAMMER_INFO,
                        );
                        ctx.clear_virtual_item(VIRTUAL_OFF_HAND);
                        ctx.cast(me, SPELL_SMITE_HAMMER);
                    } else {
                        ctx.set_virtual_item(VIRTUAL_MAIN_HAND, SMITE_AXE_DISPLAY, SMITE_AXE_INFO);
                        ctx.set_virtual_item(VIRTUAL_OFF_HAND, SMITE_AXE_DISPLAY, SMITE_AXE_INFO);
                    }
                    ctx.set_stand_state(STAND_STATE_STAND);
                    self.equip_ms = 1_000;
                    self.state = SmiteState::Resuming;
                } else {
                    self.equip_ms -= diff;
                }
            }
            SmiteState::Resuming => {
                if self.equip_ms <= diff {
                    self.equip_ms = 0;
                    ctx.set_combat_script(false);
                    ctx.set_combat_movement(true);
                    // Back to the fight against the top of his threat list — or, with nobody left
                    // on it, home. upstream: `PhaseEquipEnd` —
                    // `SelectAttackingTarget(ATTACKING_TARGET_TOPAGGRO, 0)`, `if (!pVictim) {
                    // EnterEvadeMode(); return; }`, then `AttackStart(pVictim)`.
                    let Some(&top) = ctx.threat_list_ordered().first() else {
                        ctx.enter_evade();
                        // The engine cannot re-enter this script's own hooks from inside its
                        // update, so the evade's closing `Reset()` is made here. upstream:
                        // `CreatureAI::EnterEvadeMode` → `Reset()`.
                        self.reset(ctx);
                        return;
                    };
                    // upstream: `SetSheath(SHEATH_STATE_MELEE)` before the re-engage.
                    ctx.set_sheath(SHEATH_STATE_MELEE);
                    ctx.attack(top);
                    if ctx.health_pct() < SMITE_HAMMER_PCT {
                        self.state = SmiteState::Hammer;
                    } else {
                        // upstream: `DoCastSpellIfCan(m_creature, SPELL_THRASH, CAST_TRIGGERED)`.
                        ctx.cast_triggered_at_self(SPELL_SMITE_THRASH);
                        self.state = SmiteState::Axes;
                    }
                } else {
                    self.equip_ms -= diff;
                }
            }
            SmiteState::Sword => {
                if ctx.victim().is_none() {
                    return;
                }
                let me = ctx.me();
                if ctx.health_pct() < SMITE_AXE_PCT && ctx.cast(me, SPELL_SMITE_STOMP) {
                    let line = if ctx.health_pct() < SMITE_HAMMER_PCT {
                        SAY_SMITE_PHASE_3
                    } else {
                        SAY_SMITE_PHASE_2
                    };
                    ctx.script_text(line, None);
                    ctx.remove_aura(SPELL_NIMBLE_REFLEXES);
                    self.break_off(ctx);
                }
            }
            SmiteState::Axes => {
                if ctx.victim().is_none() {
                    return;
                }
                let me = ctx.me();
                if ctx.health_pct() < SMITE_HAMMER_PCT && ctx.cast(me, SPELL_SMITE_STOMP) {
                    ctx.script_text(SAY_SMITE_PHASE_3, None);
                    ctx.remove_aura(SPELL_SMITE_THRASH);
                    self.break_off(ctx);
                }
            }
            SmiteState::Hammer => {
                if ctx.victim().is_none() {
                    return;
                }
                if self.slam_ms <= diff {
                    if let Some(victim) = ctx.victim()
                        && ctx.cast(victim, SPELL_SMITE_SLAM)
                    {
                        self.slam_ms = 11_000;
                    }
                } else {
                    self.slam_ms -= diff;
                }
            }
        }
    }
}

// ── spell_unarmed_woodcutter (aura 6467) ─────────────────────────────────────────────────────────
// upstream: deadmines.cpp `UnarmedWoodcutter`, bound to spell 6467 "Unarmed" in scriptdev2's
// spell.sql. The Goblin Woodcarvers (641) hurl their axe with Axe Toss (6466, an EventAI cast),
// which leaves the thrower under the Unarmed aura: while it holds he fights bare-handed
// (`LoadEquipment(0)`), and its expiry re-arms him with his own `creature_equip_template` 641
// (`LoadEquipment(641)`).

/// The Goblin Woodcarver's `creature_equip_template` 641: item 1905 "Monster - Axe, Metal Basic"
/// in the main hand and item 5856 "Monster - Throwing Axe" in the ranged slot, each a
/// `(display, [class, subclass, material, inventory_type])` pair resolved from `item_template`.
/// upstream: `LoadEquipment(641, true)`.
const WOODCARVER_AXE_DISPLAY: u32 = 7_428;
const WOODCARVER_AXE_INFO: [u8; 4] = [2, 0, 1, 13];
const WOODCARVER_THROWN_DISPLAY: u32 = 16_751;
const WOODCARVER_THROWN_INFO: [u8; 4] = [2, 16, 1, 25];
/// The virtual ranged-weapon slot (main hand and off hand are 0/1 above). upstream:
/// `VIRTUAL_ITEM_SLOT_2`.
const VIRTUAL_RANGED: u8 = 2;

/// upstream: deadmines.cpp `UnarmedWoodcutter` (`AuraScript` on 6467 — `OnApply`).
pub struct UnarmedWoodcutter;

impl AuraScript for UnarmedWoodcutter {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, eff_index: usize) {
        // upstream: `if (aura->GetEffIndex() != EFFECT_INDEX_0) return;`.
        if eff_index != 0 {
            return;
        }
        // The tossed axe leaves the Woodcarver bare-handed. upstream: `LoadEquipment(0, true)`.
        ctx.clear_virtual_item(VIRTUAL_MAIN_HAND);
        ctx.clear_virtual_item(VIRTUAL_OFF_HAND);
        ctx.clear_virtual_item(VIRTUAL_RANGED);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        eff_index: usize,
    ) {
        // upstream: the same `EFFECT_INDEX_0` gate.
        if eff_index != 0 {
            return;
        }
        // The aura wearing off re-arms him with his own equipment template (whose off-hand slot is
        // empty — `LoadEquipment` overwrites all three slots). upstream: `LoadEquipment(641, true)`.
        ctx.set_virtual_item(
            VIRTUAL_MAIN_HAND,
            WOODCARVER_AXE_DISPLAY,
            WOODCARVER_AXE_INFO,
        );
        ctx.clear_virtual_item(VIRTUAL_OFF_HAND);
        ctx.set_virtual_item(
            VIRTUAL_RANGED,
            WOODCARVER_THROWN_DISPLAY,
            WOODCARVER_THROWN_INFO,
        );
    }
}

#[cfg(test)]
mod smite_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    use super::{
        MrSmiteAi, NPC_MR_SMITE, POINT_MOTION_TYPE, SHEATH_STATE_MELEE, SHEATH_STATE_UNARMED,
        SPELL_NIMBLE_REFLEXES, SPELL_SMITE_STOMP, SPELL_SMITE_THRASH,
    };

    /// A self-targeted instant aura spell, so the script's casts land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell
    }

    fn harness() -> ScriptHarness {
        ScriptHarness::new().with_spells([
            self_aura(SPELL_SMITE_STOMP),
            self_aura(SPELL_NIMBLE_REFLEXES),
            self_aura(SPELL_SMITE_THRASH),
        ])
    }

    /// After the Stomp he stands his ground for 2.5 s — the stunned party gets a beat — before he
    /// runs for the chest. upstream: `boss_mr_smite.cpp` `UpdateAI` `PHASE_1` — on `CAST_OK`,
    /// `m_uiPhase = PHASE_EQUIP_START; m_uiEquipTimer = 2500; AttackStop(true)`, and the victimless
    /// branch counts the timer down before `PhaseEquipStart()`.
    #[tokio::test]
    async fn smite_pauses_two_and_a_half_seconds_after_the_stomp_before_running() {
        // Arrange — Smite at 60% fighting a player.
        let mut map = harness();
        let player = map.spawn_player();
        let smite = map.spawn_scripted(NPC_MR_SMITE, Box::<MrSmiteAi>::default(), |c| {
            c.faction = 14;
            c.health = c.max_health * 3 / 5;
        });
        map.engage(smite, player);

        // Act — the stomp.
        map.update(smite, 1);

        // Assert — no dash yet, and none 2499 ms on.
        assert_ne!(map.motion_kind(smite), Some(GeneratorKind::Point));
        map.update(smite, 2_499);
        assert_ne!(map.motion_kind(smite), Some(GeneratorKind::Point));
        // At 2.5 s he runs for the chest.
        map.update(smite, 1);
        assert_eq!(map.motion_kind(smite), Some(GeneratorKind::Point));
    }

    /// He stows his weapons to kneel at the chest and draws them again as he re-engages.
    /// upstream: `MovementInform` → `SetSheath(SHEATH_STATE_UNARMED)`; `PhaseEquipEnd` →
    /// `SetSheath(SHEATH_STATE_MELEE)`.
    #[tokio::test]
    async fn smite_stows_his_weapons_at_the_chest_and_draws_them_to_re_engage() {
        // Arrange — Smite stomps at 60% and runs for the chest.
        let mut map = harness();
        let player = map.spawn_player();
        let smite = map.spawn_scripted(NPC_MR_SMITE, Box::<MrSmiteAi>::default(), |c| {
            c.faction = 14;
            c.health = c.max_health * 3 / 5;
        });
        map.engage(smite, player);
        map.ctx(smite).add_threat(player, 100.0);
        map.update(smite, 1);
        map.update(smite, 2_500);

        // Act — he reaches the chest.
        map.dispatch(smite, |script, ctx| {
            script.on_movement_inform(ctx, POINT_MOTION_TYPE, 0);
        });

        // Assert — weapons stowed while he kneels.
        assert_eq!(
            map.creature(smite).and_then(|c| c.sheath_state),
            Some(SHEATH_STATE_UNARMED)
        );

        // Act — the swap and the re-engage beat.
        map.update(smite, 3_000);
        map.update(smite, 1_000);

        // Assert — weapons drawn for the fight.
        assert_eq!(
            map.creature(smite).and_then(|c| c.sheath_state),
            Some(SHEATH_STATE_MELEE)
        );
    }

    /// Back on his feet with nobody left on his threat list, he evades instead of re-arming for a
    /// fight that is over. upstream: `PhaseEquipEnd` — `if (!pVictim) { EnterEvadeMode(); return; }`.
    #[tokio::test]
    async fn smite_evades_when_nobody_is_left_after_the_swap() {
        // Arrange — Smite stomps at 60%, runs to the chest and kneels for the swap.
        let mut map = harness();
        let foe = map.spawn_creature(1, |c| c.faction = 35);
        let smite = map.spawn_scripted(NPC_MR_SMITE, Box::<MrSmiteAi>::default(), |c| {
            c.faction = 14;
            c.health = c.max_health * 3 / 5;
        });
        map.engage(smite, foe);
        map.ctx(smite).add_threat(foe, 100.0);
        map.update(smite, 1);
        assert!(map.aura_casters(smite, SPELL_NIMBLE_REFLEXES).is_empty());
        map.update(smite, 2_500);
        map.dispatch(smite, |script, ctx| {
            script.on_movement_inform(ctx, POINT_MOTION_TYPE, 0);
        });
        map.update(smite, 3_000);
        // Nobody is left on his threat list by the time he stands: his last foe has fallen.
        map.kill(foe, smite);

        // Act — the swap's last beat.
        map.update(smite, 1_000);

        // Assert — evaded and reset (Nimble Reflexes back up), not re-armed with Thrash.
        assert!(map.aura_casters(smite, SPELL_SMITE_THRASH).is_empty());
        assert!(!map.aura_casters(smite, SPELL_NIMBLE_REFLEXES).is_empty());
    }

    /// Back home after an evade he puts Nimble Reflexes up again if he is not already wearing it
    /// (the Stomp stripped it, or it was dispelled). upstream: `boss_mr_smite.cpp`
    /// `boss_mr_smiteAI::JustReachedHome` (:92-95, `DoCastSpellIfCan(m_creature,
    /// SPELL_NIBLE_REFLEXES, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`)
    #[tokio::test]
    async fn smite_puts_nimble_reflexes_back_up_when_he_reaches_home() {
        let mut map = harness();
        let smite = map.spawn_scripted(NPC_MR_SMITE, Box::<MrSmiteAi>::default(), |c| {
            c.faction = 14;
        });
        // His Reset put it up; already wearing it, reaching home casts nothing more.
        assert_eq!(map.aura_casters(smite, SPELL_NIMBLE_REFLEXES), vec![smite]);
        map.dispatch(smite, |script, ctx| script.just_reached_home(ctx));
        assert_eq!(
            map.aura_casters(smite, SPELL_NIMBLE_REFLEXES),
            vec![smite],
            "CAST_AURA_NOT_PRESENT: no second application while he wears it"
        );
        // Stripped (the Stomp, a dispel), it goes back up when he reaches home.
        map.remove_aura(smite, SPELL_NIMBLE_REFLEXES);
        assert!(map.aura_casters(smite, SPELL_NIMBLE_REFLEXES).is_empty());

        map.dispatch(smite, |script, ctx| script.just_reached_home(ctx));

        assert_eq!(
            map.aura_casters(smite, SPELL_NIMBLE_REFLEXES),
            vec![smite],
            "Nimble Reflexes is cast again at home"
        );
    }
}
