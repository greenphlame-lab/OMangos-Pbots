//! Per-map summon state, extracted from [`MapState`](super::MapState).
//!
//! The live temporary summons, uncontrolled guardians, and the several off-task "pending" tables that
//! carry a summon's spell/path/arrival context until the creature is actually placed on the map,
//! grouped into one owned sub-struct. Pure data grouping; the summon handlers and the temp-summon
//! tick stay on `MapState`. Byte-identical — the fields and their docs move verbatim. Field-grouping
//! is layout-only, so the temp-summon tick keeps the same access cost.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::Position;

/// The first synthetic spawn counter a map hands out, and the ceiling it wraps at.
///
/// A creature/gameobject guid packs `high(16) | entry(24) | counter(24)`, so a counter is only ever
/// **24 bits wide**: upstream's `ObjectGuidGenerator<HIGHGUID_UNIT>::Generate` refuses to hand out
/// anything past `ObjectGuid::GetMaxCounter(HIGHGUID_UNIT)` (`0x00FF_FFFF`) precisely because the
/// next bit up belongs to the *entry* field. Counting synthetic spawns from `0xF000_0000` — as this
/// port did — puts `0xF0` straight into the low byte of the entry field of every guid it mints: a
/// summoned Polly Jr. (creature 7168 = `0x1C00`) came out as guid entry `0x1CF0` = 7408, and two
/// distinct objects (the summon, and a db spawn of entry `E | 0xF0` at counter `n & 0xFF_FFFF`)
/// could share one guid outright.
///
/// The base sits above every db spawn guid this content ships (the highest `creature.guid` in
/// classic-db is 5,331,301 = `0x51_5A65`) and inside the field, exactly as upstream's generator is
/// seeded past the loaded maximum.
///
/// upstream: classic/src/game/Entities/ObjectGuid.h `ObjectGuidGenerator<HighGuid>::Generate`
/// (the `m_nextGuid >= ObjectGuid::GetMaxCounter(high)` overflow guard) + classic/src/game/Maps/
/// Map.cpp `Map::GenerateLocalLowGuid`
pub(crate) const SYNTHETIC_GUID_BASE: u32 = 0x00C0_0000;
/// The largest counter an entry-bearing guid can carry. upstream: `ObjectGuid::GetMaxCounter`.
pub(crate) const SYNTHETIC_GUID_MAX: u32 = 0x00FF_FFFF;

/// A map's summon state: live summons/guardians plus the off-task placement-pending tables.
#[derive(Default)]
pub(crate) struct SummonState {
    /// Live temporary summons and their lifecycles.
    pub(crate) temp: HashMap<ObjectGuid, TempSummon>,
    /// Each offensive totem's last pulse victim, preferred while it stays valid.
    /// upstream: classic/src/game/AI/BaseAI/TotemAI.h `TotemAI::i_victimGuid`.
    pub(crate) totem_victim: HashMap<ObjectGuid, ObjectGuid>,
    /// The totems that are Jewellery statues — summoned by a spell with `SpellIconID` 2056. A
    /// statue casts its spell at its owner on arrival, never pulses, keeps its own done bonuses
    /// and its own heal log, and is unsummoned when the channel it feeds ends. Set by the summon,
    /// cleared when the totem leaves the world.
    /// upstream: classic/src/game/Entities/Totem.h `TOTEM_STATUE` (`Totem::m_type`, set by
    /// `Totem::SetTypeBySummonSpell`).
    pub(crate) statues: HashSet<ObjectGuid>,
    /// Totem guid → the spell id that raised it, set when the totem is summoned (the guid is fixed
    /// up front) and consumed when it lands so the summoning spell's `SpellScript::on_summon` can
    /// fire — totems load off-task, so the spell context cannot be carried inline. upstream: the
    /// totem's `UNIT_CREATED_BY_SPELL`.
    pub(crate) pending_spell: HashMap<ObjectGuid, u32>,
    /// The wild summons, whose owner no other register holds, that a spell raised: their
    /// `UNIT_CREATED_BY_SPELL` is set, unlike a script's own `SummonCreature`.
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature` (:2134-2135)
    pub(crate) spell_created: HashSet<ObjectGuid>,
    /// A creature summon still loading off-task → the spell whose `SpellScript::on_summon` fires
    /// once it stands on the map (consumed there). Guardians (`EffectSummonGuardian`, which also
    /// serves `SPELL_EFFECT_SUMMON`) and demons (`EffectSummonDemon`) record it at summon time:
    /// the hook acts on the summon itself (its level, react state, movement), which does not exist
    /// until the load lands. upstream: `Spell::OnSummon(summon)` at the end of each handler.
    pub(crate) pending_on_summon: HashMap<ObjectGuid, u32>,
    /// A wild summon still loading off-task → the original caster of the spell that raised it, when
    /// that is not the unit that cast it. On landing it is THAT unit's AI, not the casting one's,
    /// that hears `JustSummoned` (consumed there). upstream: `Spell::EffectSummonWild`'s
    /// `if (m_originalCaster && m_originalCaster != m_trueCaster) m_originalCaster->AI()->JustSummoned`.
    pub(crate) original_summoner: HashMap<ObjectGuid, ObjectGuid>,
    /// A spell-summoned gameobject still loading off-task → the unit whose AI hears
    /// `JustSummoned(GameObject*)` when it lands (consumed there): the spell's original caster when
    /// that is not the unit that cast it, else the caster.
    /// upstream: `Spell::EffectSummonObjectWild` / `EffectSummonObject` / `EffectTransmitted`
    /// (`m_originalCaster->AI()->JustSummoned(pGameObj)` else `m_caster->AI()->...`).
    pub(crate) object_summon_hearer: HashMap<ObjectGuid, ObjectGuid>,
    /// A gameobject still loading off-task → the unit it will belong to (`None` for an ownerless
    /// one); drained when it lands or fails. A `Unit::RemoveGameObject(spellId, true)` asked in the
    /// meantime finds it here. upstream: none — the effect's `map->Add(pGameObj)` puts the object
    /// on the map at once.
    pub(crate) loading_objects: HashMap<ObjectGuid, Option<ObjectGuid>>,
    /// Gameobjects still loading off-task that their owner has already removed with
    /// `Unit::RemoveGameObject(spellId, true)` → that owner, and whether the object sat in one of
    /// its slots (whose cell the removal freed at once). On landing each is judged as the removal
    /// would have judged it on the map — a slot object always, any other by its type — and dropped
    /// instead of placed when the owner held it.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::RemoveGameObject(uint32, bool)`
    /// (:5797-5820)
    pub(crate) removed_while_loading: HashMap<ObjectGuid, (ObjectGuid, bool)>,
    /// A spell-summoned gameobject still loading off-task → the level it takes on landing
    /// (`GAMEOBJECT_LEVEL`, its caster's level; consumed there).
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObject` (:4774) /
    /// `Spell::EffectTransmitted` (:5402) — `SetUInt32Value(GAMEOBJECT_LEVEL, m_caster->GetLevel())`.
    pub(crate) object_level: HashMap<ObjectGuid, u32>,
    /// A spell-summoned gameobject still loading off-task → the faction template it takes on
    /// landing (`GAMEOBJECT_FACTION`, its caster's faction; consumed there).
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel` (:4264 —
    /// `SetUInt32Value(GAMEOBJECT_FACTION, m_caster->GetFaction())`).
    pub(crate) object_faction: HashMap<ObjectGuid, u32>,
    /// A slot-summoned gameobject still loading off-task → the caster whose surroundings see its
    /// spawn animation once it stands on the map (consumed there).
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObject` (:4783-4785 —
    /// `SMSG_GAMEOBJECT_SPAWN_ANIM_OBSOLETE` through `m_caster->SendMessageToSet(data, true)`).
    pub(crate) object_spawn_anim: HashMap<ObjectGuid, ObjectGuid>,
    /// Each unit's uncontrolled guardian summons (multiple allowed; despawn with the owner).
    /// upstream: `Unit::m_guardianPets`.
    pub(crate) guardians: HashMap<ObjectGuid, Vec<ObjectGuid>>,
    /// Each unit's non-combat companion ("mini pet"), at most one — the port's stand-in for the
    /// `MINI_PET` pet *type* that separates a companion from a guardian. Both live in `guardians`
    /// (they are the same owner-linked summon in this model), and the creature type cannot tell
    /// them apart: not one of classic's 92 companion entries is `CREATURE_TYPE_CRITTER`, so the
    /// `is_critter()` test this replaces never matched a companion and `GetMiniPet` always answered
    /// nothing. Set at the `EffectSummonCritter` site, cleared when the companion leaves the world.
    ///
    /// upstream: `Unit::m_miniPetGuid` (`Unit::SetMiniPet` / `GetMiniPet`), fed by
    /// `Spell::EffectSummonCritter`'s `new Pet(MINI_PET)`.
    pub(crate) companions: HashMap<ObjectGuid, ObjectGuid>,
    /// The guardians that are `Pet(GUARDIAN_PET)` objects upstream — the `EffectSummonGuardian` /
    /// `EffectSummon` summons — as opposed to a `EffectSummonDemon` Infernal or Doomguard, which is
    /// a plain `TemporarySpawn` also tracked in [`guardians`](Self::guardians). Only a `Pet` runs
    /// `Pet::RegenerateAll`'s 4 s beat. upstream: classic/src/game/Spells/SpellEffects.cpp
    /// `Spell::EffectSummonGuardian` (`new Pet(GUARDIAN_PET)`).
    pub(crate) guardian_pets: std::collections::HashSet<ObjectGuid>,
    /// Players with an outstanding summon offer (`SPELL_EFFECT_SUMMON_PLAYER`), keyed by the target.
    pub(crate) pending: HashMap<ObjectGuid, PendingSummon>,
    /// Scripted moves of a *summoned* creature in flight: `summon → (summoner, point_id,
    /// arrival)`. On arrival the *summoner's* script gets `summoned_movement_inform` — the
    /// translation of `SummonedMovementInform`, used when an AI walks its summons into place.
    pub(crate) arrivals: HashMap<ObjectGuid, (ObjectGuid, u32, Instant)>,
    /// Movement-template patrol paths for summons not yet on the map: `summon → pathid`. A
    /// path-summon (the Emerald dragon roam point, a Zul'Gurub Bat Rider's bombing run) records the
    /// `creature_movement_template` pathid against the summon's pre-allocated guid;
    /// `finish_temp_summon` drains it and starts the creature on its `(entry, pathid)` patrol once
    /// the off-task load places it. upstream: the `MoveWaypoint(pathId)` / `MovePath(pathId)` issued
    /// right after the summon.
    pub(crate) pending_paths: HashMap<ObjectGuid, u32>,
    /// The DEFAULT waypoint path id a summon not yet on the map was created with: `summon →
    /// pathid`. Unlike [`pending_paths`](Self::pending_paths) this starts nothing by itself — it
    /// only names which `creature_movement_template` path the creature's own waypoint/path
    /// `MovementType` walks once `place_creature` installs its default generator.
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SummonCreature` —
    /// `GetMotionMaster()->SetDefaultPathId(settings.pathId)`, read by `MotionMaster::Initialize`.
    pub(crate) default_path_ids: HashMap<ObjectGuid, u32>,
    /// `creature_spawn_data_template` overrides for summons not yet on the map: `summon →
    /// (spawnDataEntry, dbscript target)`. `finish_temp_summon` applies the row before the creature
    /// is placed and starts its relay script (against the dbscript target) after.
    /// upstream: `WorldObject::SummonCreature`'s `settings.spawnDataEntry` block and
    /// `ScriptsStart(SCRIPT_TYPE_RELAY, relayId, creature, settings.dbscriptTarget)`.
    pub(crate) spawn_data: HashMap<ObjectGuid, (u32, ObjectGuid)>,
    /// Dbscript summons not yet on the map that were placed at a close point in front of their
    /// spawner (`TEMP_SPAWN_CREATURE` at x = y = z = 0): `summon → (spawner, spawner position,
    /// angle)`. The first placement could not know the summon's own bounding radius, so
    /// `finish_temp_summon` places it again with it. upstream: `CreatureCreatePos::SelectFinalPoint`
    /// inside `Creature::Create`, which reads `cr->GetObjectBoundingRadius()`.
    pub(crate) close_points: HashMap<ObjectGuid, (ObjectGuid, crate::entities::Position, f32)>,
    /// Summons not yet on the map that are created RUNNING (a dbscript `TEMP_SPAWN_CREATURE` with
    /// `dataint = 1`, or a spawn-data row with `SPAWN_FLAG_RUN_ON_SPAWN`). `place_creature` drains it
    /// so the run mode is in force for the default movement it installs and survives the fresh AI's
    /// walk reset. upstream: `WorldObject::SummonCreature` — `SetWalk(!settings.setRun)` and
    /// `if (templateData->IsRunning()) creature->SetWalk(false)`, both before `Summon`.
    pub(crate) spawn_running: HashSet<ObjectGuid>,
    /// Summons not yet on the map that are created as active objects (a dbscript
    /// `TEMP_SPAWN_CREATURE` with `SCRIPT_FLAG_COMMAND_ADDITIONAL`, or a script summoning with
    /// `asActiveObject`). `place_creature` drains it. upstream: `WorldObject::SummonCreature` —
    /// `creature->SetActiveObjectState(settings.activeObject)`.
    pub(crate) spawn_active: HashSet<ObjectGuid>,
    /// `UNIT_NPC_FLAGS` bits summons not yet on the map arrive without: `summon → mask`.
    /// `finish_temp_summon` clears them before the creature is placed, so no observer ever sees
    /// them. upstream: a script's `RemoveFlag(UNIT_NPC_FLAGS, …)` right after `SummonCreature`
    /// (Mizzle the Crafty's gossip, `instance_dire_maul.cpp`).
    pub(crate) removed_npc_flags: HashMap<ObjectGuid, u32>,
    /// A guardian's / companion's follow distance for summons not yet on the map: `summon → yards`.
    /// `GuardianAI`'s constructor picks the band from the creature's `UNIT_CREATED_BY_SPELL`, which
    /// the off-task creature load cannot see, so the effect handler records it against the
    /// pre-allocated guid and `finish_temp_summon` drains it to install the follow generator.
    /// upstream: `GuardianAI::GuardianAI` (`m_followDist`) read by `GuardianAI::JustRespawned`'s
    /// `RequestFollow(owner)`.
    pub(crate) pending_follow_dist: HashMap<ObjectGuid, f32>,
    /// A scripted move a summon not yet on the map makes the moment it lands: `summon → move`.
    /// `finish_temp_summon` drains it AFTER the summon's pending path starts, so a point move lands
    /// on top of the patrol and the patrol resumes on arrival — the order of upstream's
    /// `MoveWaypoint()` then `MovePoint()` right after a `SummonCreature`. A follow whose leader has
    /// not landed yet waits here until it does. upstream: a script's `GetMotionMaster()->MovePoint`
    /// / `MoveFollow` on the creature `SummonCreature` just returned.
    pub(crate) landing_moves: HashMap<ObjectGuid, LandingMove>,
    /// Summons not yet on the map that throw themselves at the zone's players the moment they land.
    /// `finish_temp_summon` drains it. upstream: `SetInCombatWithZone()` from the instance's
    /// `OnCreatureRespawn` (run by `AIM_Initialize` for every new creature, summons included).
    pub(crate) pending_zone_combat: HashSet<ObjectGuid>,
    /// What a script asked of a summon not yet on the map, in request order: `summon → actions`.
    /// `finish_temp_summon` drains it once the summon stands on the map (its AI initialised, its
    /// summoner told), so the actions apply even when the asker is gone by then — a slain Necrotic
    /// Shard handing its camp type to the Damaged Necrotic Shard it cracks into, then despawning at
    /// once; Private Hendel's outro actors flashing their teleport visual and walking in. upstream:
    /// a script's `CastSpell` / `MovePoint` / `MoveWaypoint` / `SetFlag` on the creature
    /// `SummonCreature` just returned.
    pub(crate) landing_actions: HashMap<ObjectGuid, Vec<LandingAction>>,
    /// The summons whose off-task load has not landed them yet, with the point each was asked to
    /// stand on: `summon → position`. A script acting on such a guid queues its action in
    /// [`landing_actions`](Self::landing_actions) instead of losing it, and a unit turning to face
    /// it faces the point it will stand on. upstream: none — `SummonCreature` returns a creature
    /// already on the map.
    pub(crate) loading: HashMap<ObjectGuid, Position>,
    /// Summons whose corpse yields no loot: it is looted the moment it falls. Forgotten with the
    /// summon. upstream: `Creature::SetNoLoot(true)` read by `PrepareBodyLootState`'s `IsNoLoot()`.
    pub(crate) no_loot: HashSet<ObjectGuid>,
    /// Every temp summon this map asked for, in order — test-only. A summon loads off-task (the
    /// template comes from the database), which a database-free test harness never completes, so
    /// a content-script test reads what the script ASKED for here: the entry, the point, the
    /// despawn regime and the opening victim. Not compiled into a shipped binary.
    #[cfg(any(test, feature = "testkit"))]
    pub(crate) requested: Vec<SummonRequest>,
    /// Every pet summon this map asked for, as `(owner, entry, scaling)` — test-only, for the same
    /// reason as [`requested`](Self::requested): the pet template loads off-task.
    #[cfg(any(test, feature = "testkit"))]
    pub(crate) pet_requested: Vec<(ObjectGuid, u32, crate::entities::SummonScaling)>,
}

/// One temp-summon request, as [`SummonState::requested`] records it — test-only.
#[cfg(any(test, feature = "testkit"))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SummonRequest {
    /// The pre-allocated guid of the summon.
    pub guid: ObjectGuid,
    /// The summoned creature's template entry.
    pub entry: u32,
    /// The unit that summoned it — upstream's spawner, who hears its arrival and departure.
    pub summoner: ObjectGuid,
    /// Where it was asked to stand.
    pub position: Position,
    /// The despawn regime it was summoned under.
    pub spawn: TempSpawn,
    /// The unit it charges on arrival, if any.
    pub attack: Option<ObjectGuid>,
    /// How its level and health were asked to be chosen.
    pub scaling: crate::entities::SummonScaling,
}

impl SummonState {
    /// Records a pending summon offer to `target` and returns the `SMSG_SUMMON_REQUEST` body
    /// (`u64 summoner`, `u32 zone`, `u32 delay ms`) for the caller to send; the offer auto-declines
    /// after two minutes. upstream: the offer half of `Player::SendSummonRequest`.
    pub(crate) fn offer(
        &mut self,
        target: ObjectGuid,
        summoner: ObjectGuid,
        summoner_pos: Position,
        summoner_area: u32,
        summoner_instance: u32,
    ) -> (wire::ServerOpcode, Vec<u8>) {
        /// `MAX_PLAYER_SUMMON_DELAY` — the offer auto-declines after two minutes.
        const SUMMON_DELAY_MS: u32 = 120_000;
        self.pending.insert(
            target,
            PendingSummon {
                position: summoner_pos,
                instance_id: summoner_instance,
                summoner,
                expire_at: Instant::now() + Duration::from_millis(u64::from(SUMMON_DELAY_MS)),
            },
        );
        // Show the accept dialog to a real client; a server-side bot reads `pending`.
        wire::server::world_events::summon_request(summoner.raw(), summoner_area, SUMMON_DELAY_MS)
    }
}

/// One scripted move queued for a summon that is still loading — see
/// [`SummonState::landing_moves`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum LandingMove {
    /// Run to `target`'s contact point (the spot at melee contact on the line from `target` toward
    /// the summon). upstream: `target->GetContactPoint(summon, x, y, z)` +
    /// `summon->GetMotionMaster()->MovePoint(point_id, x, y, z)`.
    ContactPoint {
        /// The unit whose contact point the summon runs to.
        target: ObjectGuid,
    },
    /// Trail `leader` at `dist` yards and `angle` radians. upstream: `MotionMaster::MoveFollow`.
    Follow {
        /// The unit to trail.
        leader: ObjectGuid,
        /// The follow distance, in yards.
        dist: f32,
        /// The follow angle, in radians.
        angle: f32,
    },
}

/// One action a script asked of a summon that is still loading — see
/// [`SummonState::landing_actions`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum LandingAction {
    /// Cast `spell` at itself, naming itself. upstream: `summon->CastSpell(summon, spell,
    /// TRIGGERED_OLD_TRIGGERED)` (`triggered`) or `TRIGGERED_NONE`.
    SelfCast {
        /// The spell to cast.
        spell: u32,
        /// Whether the cast is triggered (no cast bar, costs or cast checks).
        triggered: bool,
        /// The unit the cast is made on behalf of (`originalCaster`), if any: Lethon's Spirit
        /// Shade wearing its visual for the player it was drawn from.
        original_caster: Option<ObjectGuid>,
    },
    /// Walk to a point. upstream: `summon->GetMotionMaster()->MovePoint(0, x, y, z)`.
    MovePoint {
        /// The destination.
        x: f32,
        /// The destination.
        y: f32,
        /// The destination.
        z: f32,
    },
    /// Walk the waypoint path `path_id`. upstream: `summon->GetMotionMaster()->MoveWaypoint(id)`.
    MoveWaypoint {
        /// The `creature_movement` / `creature_movement_template` path id.
        path_id: u32,
    },
    /// Set (`on`) or clear one `UNIT_NPC_FLAGS` bit. upstream: `summon->SetFlag` /
    /// `RemoveFlag(UNIT_NPC_FLAGS, flag)`.
    NpcFlag {
        /// The bit.
        flag: u32,
        /// Set (`true`) or clear it.
        on: bool,
    },
}

/// An in-progress summoning ritual centred on a ritual `GameObject` (Warlock Ritual of Summoning).
/// Participants accumulate as party members click the portal; at the required count the summon
/// spell fires on the target. upstream: `GameObject`'s `m_UniqueUsers` + `TriggerSummoningRitual`.
pub(crate) struct Ritual {
    /// The summoner (channels the ritual); also the first participant.
    pub(crate) owner: ObjectGuid,
    /// Who/what the completed ritual summons (`m_actionTarget`) — the owner's selected party member.
    pub(crate) target: ObjectGuid,
    /// Unique participants so far (includes the owner).
    pub(crate) participants: std::collections::HashSet<ObjectGuid>,
}

/// A pending player-summon awaiting the target's acceptance. Set by `SPELL_EFFECT_SUMMON_PLAYER`
/// (the warlock Ritual of Summoning's final cast), it expires after a short window. upstream:
/// `Player::SetSummonPoint` / `m_summon_*`.
pub(crate) struct PendingSummon {
    /// Where the target ports to on accept (the summoner's position when the spell fired).
    pub(crate) position: Position,
    /// The instance of the summoner's copy (their map task), stamped onto the target's transfer
    /// login so a cross-map accept resolves the summoner's copy, not a phantom one. Mirrors the
    /// destination instance `.summon` carries. upstream: `Player::m_summon_instanceId`.
    pub(crate) instance_id: u32,
    /// The summoner, for the `SMSG_SUMMON_REQUEST` dialog.
    pub(crate) summoner: ObjectGuid,
    /// When the offer auto-declines. upstream: `MAX_PLAYER_SUMMON_DELAY` (2 min).
    pub(crate) expire_at: Instant,
}

/// Links a temporary summon's lifetime to an aura on its owner: the summon despawns when the owner
/// loses the aura, and (optionally) removing the summon removes the aura from the owner. The summon
/// is matched to the owner's aura by spell id (the summoning spell, `UNIT_CREATED_BY_SPELL`).
///
/// upstream: `TempSpawnLinkedAura` (`TEMPSPAWN_LINKED_AURA_OWNER_CHECK` /
/// `TEMPSPAWN_LINKED_AURA_REMOVE_OWNER`) + `TemporarySpawn::CheckAuraOnOwner` / `RemoveAuraFromOwner`.
#[derive(Debug, Clone, Copy)]
pub struct OwnerAuraLink {
    /// The aura spell on the owner this summon's life is tied to (also `UNIT_CREATED_BY_SPELL`).
    pub spell: u32,
    /// Check each tick that the owner still has the aura; despawn the summon when it is gone.
    /// upstream: `TEMPSPAWN_LINKED_AURA_OWNER_CHECK`.
    pub despawn_on_owner_aura_loss: bool,
    /// When the summon is removed (death/timer/despawn), strip the linked aura from the owner.
    /// upstream: `TEMPSPAWN_LINKED_AURA_REMOVE_OWNER`.
    pub remove_owner_aura_on_despawn: bool,
}

/// A script-summoned attacker waiting out an immune-to-player grace window before it engages — the
/// Rust stand-in for the `AddLambdaEventAtOffset` an AI queues to clear the summon's immune flag and
/// `AttackStart` after a delay. Driven by [`MapState::tick_delayed_aggro`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct DelayedAggro {
    /// The summon to free and engage (its guid is fixed at summon time).
    pub(crate) summon: ObjectGuid,
    /// The unit it charges once the grace window ends.
    pub(crate) victim: ObjectGuid,
    /// When the grace window expires (immune flag cleared + attack started).
    pub(crate) aggro_at: Instant,
}

/// Which of upstream's ten despawn regimes a temporary summon follows. The whole observable
/// difference between the variants is *when* `UnSummon()` runs: on a timer, on leaving combat, on
/// death, or never (the script owns it). Upstream picks one **per summon site** — the parameter has
/// no default (`WorldObject::SummonCreature`'s `spwtype`) — which is why every caller here names it.
///
/// upstream: classic/src/game/Entities/Object.h `TempSpawnType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TempSpawnType {
    /// `TEMPSPAWN_MANUAL_DESPAWN` (0) — never despawns itself; the script calls `UnSummon`.
    ManualDespawn,
    /// `TEMPSPAWN_DEAD_DESPAWN` (1) — stands until killed, then goes with its corpse.
    DeadDespawn,
    /// `TEMPSPAWN_CORPSE_DESPAWN` (2) — vanishes the instant it dies (no corpse, no loot).
    CorpseDespawn,
    /// `TEMPSPAWN_CORPSE_TIMED_DESPAWN` (3) — no timer while alive; on death the corpse lingers
    /// `lifetime` ms (`TemporarySpawn::SetDeathState` restarts the clock at `JUST_DIED`).
    CorpseTimedDespawn,
    /// `TEMPSPAWN_TIMED_DESPAWN` (4) — despawns `lifetime` ms after the summon, dead or alive.
    TimedDespawn,
    /// `TEMPSPAWN_TIMED_OOC_DESPAWN` (5) — the countdown only advances out of combat; on death it
    /// waits out the corpse instead.
    TimedOocDespawn,
    /// `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN` (6) — the timer runs dead or alive (but is suspended while
    /// the summon is charmed), and death-plus-corpse-decay also ends it.
    TimedOrDeadDespawn,
    /// `TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN` (7) — the timer runs while alive, and death ends it at
    /// once (no corpse).
    TimedOrCorpseDespawn,
    /// `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` (8) — the out-of-combat countdown of (5), additionally
    /// suspended while charmed.
    TimedOocOrDeadDespawn,
    /// `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN` (9) — the out-of-combat countdown of (5), but death
    /// ends it at once (no corpse).
    TimedOocOrCorpseDespawn,
}

impl TempSpawnType {
    /// Whether the alive-state countdown is restarted every tick spent in combat, so the summon
    /// only ever expires `lifetime` ms *after* the fight ends.
    ///
    /// upstream: the `else m_expirationTimestamp = now + m_lifetime` arm of `TemporarySpawn::Update`
    /// (`TEMPSPAWN_TIMED_OOC_DESPAWN` / `..._OOC_OR_DEAD_DESPAWN` / `..._OOC_OR_CORPSE_DESPAWN`).
    #[must_use]
    pub fn restarts_lifetime_in_combat(self) -> bool {
        matches!(
            self,
            Self::TimedOocDespawn | Self::TimedOocOrDeadDespawn | Self::TimedOocOrCorpseDespawn
        )
    }

    /// Whether being charmed holds the countdown off.
    ///
    /// upstream: the `!GetCharmerGuid()` guard on `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN` (which skips the
    /// expiry check) and on `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` (which restarts the lifetime).
    #[must_use]
    pub fn suspends_lifetime_while_charmed(self) -> bool {
        matches!(self, Self::TimedOrDeadDespawn | Self::TimedOocOrDeadDespawn)
    }

    /// Whether death unsummons the creature outright rather than leaving a decaying corpse.
    ///
    /// `Unit::IsDead()` is `m_deathState == DEAD || m_deathState == CORPSE`
    /// (`classic/src/game/Entities/Unit.h:1836`) and `Creature::SetDeathState(JUST_DIED)` falls
    /// through to `Unit::SetDeathState(CORPSE)` in the same call (`Creature.cpp:1941`), so the three
    /// `IsDead()` arms fire on the very first tick after the kill: **no corpse and no loot window**.
    ///
    /// upstream: the `if (IsDead()) { UnSummon(); return; }` arms of `TemporarySpawn::Update`.
    #[must_use]
    pub fn unsummons_on_death(self) -> bool {
        matches!(
            self,
            Self::CorpseDespawn | Self::TimedOrCorpseDespawn | Self::TimedOocOrCorpseDespawn
        )
    }

    /// Whether the summon carries a despawn deadline while it is still alive. The three
    /// death-driven regimes (manual, dead-despawn, corpse-despawn) and the corpse-timed one arm
    /// nothing until something kills them.
    ///
    /// upstream: which arms of `TemporarySpawn::Update` consult `IsExpired()` on a live creature.
    #[must_use]
    pub fn timed_while_alive(self) -> bool {
        !matches!(
            self,
            Self::ManualDespawn
                | Self::DeadDespawn
                | Self::CorpseDespawn
                | Self::CorpseTimedDespawn
        )
    }
}

/// A summon's despawn regime and its lifetime together — upstream's adjacent
/// `(TempSpawnType spwtype, uint32 despwtime)` pair, which every `SummonCreature` site passes as a
/// unit. The constructors are named for the variants so a call site reads as its upstream
/// counterpart does.
///
/// upstream: classic/src/game/Entities/Object.h `WorldObject::SummonCreature`
/// (`spwtype` + `despwtime`) / `TempSpawnSettings::spawnType` + `despawnTime`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TempSpawn {
    /// The despawn regime.
    pub kind: TempSpawnType,
    /// `despwtime` — how long the regime's countdown runs, in milliseconds.
    pub lifetime_ms: u32,
}

impl TempSpawn {
    /// `TEMPSPAWN_MANUAL_DESPAWN` — the script owns the despawn entirely.
    #[must_use]
    pub const fn manual() -> Self {
        Self {
            kind: TempSpawnType::ManualDespawn,
            lifetime_ms: 0,
        }
    }

    /// `TEMPSPAWN_DEAD_DESPAWN` — stands until killed.
    #[must_use]
    pub const fn dead() -> Self {
        Self {
            kind: TempSpawnType::DeadDespawn,
            lifetime_ms: 0,
        }
    }

    /// `TEMPSPAWN_CORPSE_DESPAWN` — vanishes the instant it dies.
    #[must_use]
    pub const fn corpse() -> Self {
        Self {
            kind: TempSpawnType::CorpseDespawn,
            lifetime_ms: 0,
        }
    }

    /// `TEMPSPAWN_CORPSE_TIMED_DESPAWN` — the corpse lingers `lifetime_ms` after death.
    #[must_use]
    pub const fn corpse_timed(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::CorpseTimedDespawn,
            lifetime_ms,
        }
    }

    /// `TEMPSPAWN_TIMED_DESPAWN` — despawns `lifetime_ms` after the summon.
    #[must_use]
    pub const fn timed(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::TimedDespawn,
            lifetime_ms,
        }
    }

    /// `TEMPSPAWN_TIMED_OOC_DESPAWN` — despawns `lifetime_ms` after combat ends.
    #[must_use]
    pub const fn timed_ooc(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::TimedOocDespawn,
            lifetime_ms,
        }
    }

    /// `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN` — despawns on the timer or with its corpse.
    #[must_use]
    pub const fn timed_or_dead(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::TimedOrDeadDespawn,
            lifetime_ms,
        }
    }

    /// `TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN` — despawns on the timer, or the instant it dies.
    #[must_use]
    pub const fn timed_or_corpse(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::TimedOrCorpseDespawn,
            lifetime_ms,
        }
    }

    /// `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` — the out-of-combat timer, or with its corpse.
    #[must_use]
    pub const fn timed_ooc_or_dead(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::TimedOocOrDeadDespawn,
            lifetime_ms,
        }
    }

    /// `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN` — the out-of-combat timer, or the instant it dies.
    #[must_use]
    pub const fn timed_ooc_or_corpse(lifetime_ms: u32) -> Self {
        Self {
            kind: TempSpawnType::TimedOocOrCorpseDespawn,
            lifetime_ms,
        }
    }

    /// The lifetime as a [`Duration`].
    #[must_use]
    pub(crate) fn lifetime(self) -> Duration {
        Duration::from_millis(u64::from(self.lifetime_ms))
    }
}

/// One temporary summon's lifecycle on the map.
#[derive(Debug, Clone, Copy)]
pub struct TempSummon {
    /// Who summoned it (guardian despawns key off this).
    pub summoner: ObjectGuid,
    /// When the timer despawns it (`None` = no deadline armed — the regime is waiting on a death or
    /// on the script).
    pub expires_at: Option<Instant>,
    /// Which despawn regime this summon follows. upstream: `TemporarySpawn::m_type`.
    pub kind: TempSpawnType,
    /// The lifetime the regime's countdown restarts from. upstream: `TemporarySpawn::m_lifetime`.
    pub lifetime: Duration,
    /// A script to notify (with this code) once the summon stands on the map — the
    /// summon-then-react idiom for actors that need the arrival (a script text at the
    /// summon, an ordered counter-attack). upstream: the synchronous code right after
    /// `SummonCreature` (our summons arrive a beat later).
    pub arrival_notify: Option<(ObjectGuid, u32)>,
    /// A totem pulse: the spell the totem re-attempts every tick. There is deliberately no
    /// companion beat timer — `TotemAI::UpdateAI` has none, and the pulse's own cast bar plus its
    /// GCD are what space the attacks.
    pub pulse_spell: Option<u32>,
    /// An owner-aura link governing this summon's lifetime, if any. upstream:
    /// `TemporarySpawn::m_linkedToOwnerAura`.
    pub linked_owner_aura: Option<OwnerAuraLink>,
}

impl super::MapData {
    /// Hands out the next synthetic spawn counter for a guid this map mints itself — a temporary
    /// summon, a duel arbiter, a dropped battleground flag.
    ///
    /// The counter is kept inside the 24-bit field an entry-bearing guid reserves for it (see
    /// [`SYNTHETIC_GUID_BASE`]); running off the end restarts at the base rather than corrupting the
    /// entry beside it. Upstream halts the world on that overflow (`World::StopNow`), which is not
    /// an option for a headless map task, so this is a **named divergence**: the wrap is logged and
    /// the map keeps running, re-using counters whose objects are long gone.
    ///
    /// upstream: classic/src/game/Entities/ObjectGuid.h `ObjectGuidGenerator<HighGuid>::Generate`
    pub(crate) fn next_synthetic_guid_counter(&mut self) -> u32 {
        let counter = self.next_summon_counter;
        self.next_summon_counter = if counter >= SYNTHETIC_GUID_MAX {
            tracing::warn!(
                map_id = self.map_id,
                base = SYNTHETIC_GUID_BASE,
                "synthetic guid counter wrapped — re-using low counters"
            );
            SYNTHETIC_GUID_BASE
        } else {
            counter + 1
        };
        counter
    }
}

/// The despawn deadline a freshly summoned (and therefore alive) temporary summon carries.
/// `SetSummonProperties` stamps `m_expirationTimestamp = now + lifetime` for every type, but only
/// the regimes that actually consult `IsExpired()` on a live creature can act on it — the other four
/// wait for a death, so they carry no deadline here (`None`) and
/// [`MapState::tick_temp_summons`](super::MapState::tick_temp_summons) never reaps them.
///
/// A `lifetime` of zero is upstream's "expire immediately": a `TEMPSPAWN_TIMED_OOC_DESPAWN, 0`
/// summon is already expired, so it goes the first tick it spends out of combat.
///
/// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::SetSummonProperties`
/// (`:217-225`) read through the `IsExpired()` arms of `TemporarySpawn::Update`
pub(crate) fn temp_summon_expiry(now: Instant, spawn: TempSpawn) -> Option<Instant> {
    spawn
        .kind
        .timed_while_alive()
        .then(|| now + spawn.lifetime())
}

/// What one beat of the temp-summon lifecycle owes a summon.
///
/// upstream: the three outcomes of `TemporarySpawn::Update`'s type switch — fall through, restart
/// `m_expirationTimestamp`, or `UnSummon()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SummonTick {
    /// Nothing to do this beat.
    Hold,
    /// Push the deadline back to `now + lifetime` (the in-combat / charmed countdown reset).
    RestartLifetime,
    /// `UnSummon()`.
    Despawn,
}

/// One beat of `TemporarySpawn::Update`'s despawn matrix, as a pure function of the summon's regime
/// and its observable state.
///
/// The port's mapping of upstream's death states: a summon that is still on the map with no health
/// is upstream's `CORPSE` (so `IsAlive()` is false and `IsDead()`/`IsCorpse()` are true), and
/// upstream's `DEAD` — the state `IsDespawned()` tests, reached only once `RemoveCorpse()` has run —
/// is the removal itself. So the corpse-decay deadline the death path arms *is* `IsDespawned()`, and
/// every arm that unsummons on `IsDespawned()` reads here as "the armed deadline came due".
///
/// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::Update` (`:28-190`)
pub(crate) fn temp_summon_tick(
    kind: TempSpawnType,
    expires_at: Option<Instant>,
    now: Instant,
    alive: bool,
    in_combat: bool,
    charmed: bool,
) -> SummonTick {
    let due = expires_at.is_some_and(|at| now >= at);
    let expire = if due {
        SummonTick::Despawn
    } else {
        SummonTick::Hold
    };
    match kind {
        // `if (!IsInCombat()) { if (IsExpired()) UnSummon(); } else m_expirationTimestamp = …`,
        // guarded by `IsAlive()` for (5) and reached only while alive for (9) — a dead summon of
        // either type is already waiting on the deadline the death path armed.
        TempSpawnType::TimedOocDespawn | TempSpawnType::TimedOocOrCorpseDespawn => {
            if alive && in_combat {
                SummonTick::RestartLifetime
            } else {
                expire
            }
        }
        // `if (!IsInCombat() && IsAlive() && !GetCharmerGuid()) { … } else m_expirationTimestamp = …`
        TempSpawnType::TimedOocOrDeadDespawn => {
            if alive && (in_combat || charmed) {
                SummonTick::RestartLifetime
            } else {
                expire
            }
        }
        // `if (!GetCharmerGuid()) { if (IsExpired()) UnSummon(); }` — a charmed summon's countdown
        // is skipped outright rather than restarted.
        TempSpawnType::TimedOrDeadDespawn => {
            if charmed {
                SummonTick::Hold
            } else {
                expire
            }
        }
        // The remaining regimes have a single unconditional `IsExpired()`/`IsDespawned()` test.
        TempSpawnType::ManualDespawn
        | TempSpawnType::DeadDespawn
        | TempSpawnType::CorpseDespawn
        | TempSpawnType::CorpseTimedDespawn
        | TempSpawnType::TimedDespawn
        | TempSpawnType::TimedOrCorpseDespawn => expire,
    }
}

/// The despawn deadline a temporary summon takes on the moment it dies.
///
/// `corpse_linger` is the body's own resolved corpse-decay delay — the port's stand-in for the
/// `CORPSE` → `RemoveCorpse()` → `DEAD` transition every `IsDespawned()` arm waits on.
///
/// - The three `IsDead()` regimes (2 / 7 / 9) unsummon on the very next beat: **no corpse, no loot
///   window**, because `Creature::SetDeathState(JUST_DIED)` has already put the creature in `CORPSE`
///   and `Unit::IsDead()` is `DEAD || CORPSE`.
/// - `TEMPSPAWN_CORPSE_TIMED_DESPAWN` restarts its own clock at `JUST_DIED`
///   (`TemporarySpawn::SetDeathState`), so its corpse lingers `lifetime` — but never past the decay,
///   since its `IsDespawned()` arm still fires.
/// - The two regimes whose timer keeps running while dead (4 / 6) take whichever comes first.
/// - Everything else waits the corpse out.
///
/// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::SetDeathState`
/// (`:279-284`) + the death arms of `TemporarySpawn::Update`
pub(crate) fn temp_summon_death_expiry(
    kind: TempSpawnType,
    lifetime: Duration,
    expires_at: Option<Instant>,
    now: Instant,
    corpse_linger: Duration,
) -> Instant {
    let decayed = now + corpse_linger;
    match kind {
        TempSpawnType::CorpseDespawn
        | TempSpawnType::TimedOrCorpseDespawn
        | TempSpawnType::TimedOocOrCorpseDespawn => now,
        TempSpawnType::CorpseTimedDespawn => decayed.min(now + lifetime),
        TempSpawnType::TimedDespawn | TempSpawnType::TimedOrDeadDespawn => {
            expires_at.map_or(decayed, |at| decayed.min(at))
        }
        TempSpawnType::ManualDespawn
        | TempSpawnType::DeadDespawn
        | TempSpawnType::TimedOocDespawn
        | TempSpawnType::TimedOocOrDeadDespawn => decayed,
    }
}

/// The spawn regime a dbscript `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE` row picks, from its `datalong2`
/// despawn delay alone.
///
/// A row with NO delay is a plain **dead**-despawn summon that stands until something kills it.
/// Calling it OOC-timed hands it a zero-length lifetime, and [`temp_summon_expiry`] then returns
/// `Some(now)` — due immediately — so `MapState::tick_temp_summons` reaps it on the first tick it
/// spends out of combat and the summon is never seen. 184 of classic's 758 command-10 rows carry
/// `datalong2 = 0`, 146 of them in `dbscripts_on_relay`.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `ScriptAction::HandleScriptStep`
/// `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE` (:2041,
/// `despawnDelay ? TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN : TEMPSPAWN_DEAD_DESPAWN`)
pub(crate) fn dbscript_spawn(despawn_delay_ms: u32) -> TempSpawn {
    if despawn_delay_ms == 0 {
        TempSpawn::dead()
    } else {
        TempSpawn::timed_ooc_or_dead(despawn_delay_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SummonTick, TempSpawn, TempSpawnType, temp_summon_death_expiry, temp_summon_expiry,
        temp_summon_tick,
    };
    use std::time::Duration;
    use tokio::time::Instant;

    /// A zero lifetime is NOT "no despawn" — it is a deadline of `now`, due on the instant.
    ///
    /// `temp_summon_expiry` arms a deadline for every regime `timed_while_alive` admits, so
    /// `timed_ooc(0)` resolves to `Some(now)` and the OOC arm of `temp_summon_tick` despawns the
    /// summon on its first out-of-combat beat — it is never seen. Two callers have now been bitten
    /// by this: `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE` (which is why `dbscript_spawn` maps a zero
    /// delay to `dead()`), and Majordomo Executus' eight Flamewaker guards, which spawned and
    /// vanished (in-game report 85) until they were moved to `manual()`.
    ///
    /// The regimes that genuinely mean "stands until something kills it" are the ones
    /// `timed_while_alive` excludes; `manual()` is the one upstream asks for via
    /// `TEMPSPAWN_MANUAL_DESPAWN`.
    #[test]
    fn a_zero_lifetime_is_due_immediately_but_manual_never_expires() {
        let now = Instant::now();

        // The trap: a zero-length OOC lifetime is already due...
        let ooc = TempSpawn::timed_ooc(0);
        assert_eq!(
            temp_summon_expiry(now, ooc),
            Some(now),
            "a zero lifetime arms a deadline of now, not 'no deadline'"
        );
        // ...and the out-of-combat beat reaps it.
        assert_eq!(
            temp_summon_tick(ooc.kind, Some(now), now, true, false, false),
            SummonTick::Despawn,
            "an out-of-combat zero-lifetime summon is despawned on its first beat"
        );

        // The regime upstream actually asks for arms no deadline at all.
        let manual = TempSpawn::manual();
        assert_eq!(
            temp_summon_expiry(now, manual),
            None,
            "TEMPSPAWN_MANUAL_DESPAWN never times out while alive"
        );
        assert_eq!(
            temp_summon_tick(manual.kind, None, now, true, false, false),
            SummonTick::Hold,
            "a manual summon stands until the script removes it"
        );
    }

    /// Every one of the ten regimes, so a new variant cannot quietly skip a case.
    const ALL: [TempSpawnType; 10] = [
        TempSpawnType::ManualDespawn,
        TempSpawnType::DeadDespawn,
        TempSpawnType::CorpseDespawn,
        TempSpawnType::CorpseTimedDespawn,
        TempSpawnType::TimedDespawn,
        TempSpawnType::TimedOocDespawn,
        TempSpawnType::TimedOrDeadDespawn,
        TempSpawnType::TimedOrCorpseDespawn,
        TempSpawnType::TimedOocOrDeadDespawn,
        TempSpawnType::TimedOocOrCorpseDespawn,
    ];

    /// Only the six regimes whose `TemporarySpawn::Update` arm consults `IsExpired()` on a *living*
    /// creature carry a deadline at summon time. The other four (manual / dead / corpse /
    /// corpse-timed) are waiting for a death, so handing them one would reap them on the spot.
    ///
    /// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::Update` (:28-190)
    #[test]
    fn only_the_regimes_that_expire_while_alive_arm_a_deadline() {
        let now = Instant::now();
        let lifetime = Duration::from_secs(30);
        for kind in ALL {
            let armed = temp_summon_expiry(
                now,
                TempSpawn {
                    kind,
                    lifetime_ms: 30_000,
                },
            );
            match kind {
                TempSpawnType::ManualDespawn
                | TempSpawnType::DeadDespawn
                | TempSpawnType::CorpseDespawn
                | TempSpawnType::CorpseTimedDespawn => {
                    assert_eq!(armed, None, "{kind:?} waits for a death, not a clock");
                }
                _ => assert_eq!(
                    armed,
                    Some(now + lifetime),
                    "{kind:?} counts down while alive"
                ),
            }
        }
    }

    /// `Unit::IsDead()` is `DEAD || CORPSE` and `Creature::SetDeathState(JUST_DIED)` reaches `CORPSE`
    /// in the same call, so the three `IsDead()` regimes unsummon on the very next beat — the summon
    /// leaves **no corpse and no loot window**. Everything else waits out the body's decay, except
    /// the corpse-timed regime (which restarts its own clock at `JUST_DIED`) and the two whose timer
    /// keeps running while dead (which take whichever comes first).
    ///
    /// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::SetDeathState`
    /// (:279-284) + the `IsDead()` / `IsDespawned()` arms of `TemporarySpawn::Update`
    #[test]
    fn the_corpse_regimes_unsummon_on_death_and_the_rest_wait_out_the_body() {
        let now = Instant::now();
        let linger = Duration::from_mins(5);
        let lifetime = Duration::from_secs(40);
        // A deadline still 10 s out, i.e. sooner than the corpse would decay.
        let standing = Some(now + Duration::from_secs(10));
        let at = |kind| temp_summon_death_expiry(kind, lifetime, standing, now, linger);

        for kind in [
            TempSpawnType::CorpseDespawn,
            TempSpawnType::TimedOrCorpseDespawn,
            TempSpawnType::TimedOocOrCorpseDespawn,
        ] {
            assert_eq!(at(kind), now, "{kind:?} unsummons the beat after the kill");
        }
        for kind in [
            TempSpawnType::ManualDespawn,
            TempSpawnType::DeadDespawn,
            TempSpawnType::TimedOocDespawn,
            TempSpawnType::TimedOocOrDeadDespawn,
        ] {
            assert_eq!(
                at(kind),
                now + linger,
                "{kind:?} waits out the whole corpse decay"
            );
        }
        assert_eq!(
            at(TempSpawnType::CorpseTimedDespawn),
            now + lifetime,
            "the corpse-timed regime restarts its own clock at JUST_DIED"
        );
        assert_eq!(
            temp_summon_death_expiry(
                TempSpawnType::CorpseTimedDespawn,
                Duration::from_mins(15),
                standing,
                now,
                linger,
            ),
            now + linger,
            "…but never past the decay its IsDespawned arm also watches"
        );
        for kind in [
            TempSpawnType::TimedDespawn,
            TempSpawnType::TimedOrDeadDespawn,
        ] {
            assert_eq!(
                at(kind),
                now + Duration::from_secs(10),
                "{kind:?} keeps counting while dead, so the standing deadline wins"
            );
        }
    }

    /// The out-of-combat regimes restart `m_expirationTimestamp` every tick spent in combat, so the
    /// countdown only ever runs once the fight is over — and only while the summon is *alive*, since
    /// `IsAlive()` guards the arm (and a dead summon is already sitting on the deadline its death
    /// armed).
    ///
    /// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::Update`
    /// (`TEMPSPAWN_TIMED_OOC_DESPAWN` / `..._OOC_OR_DEAD` / `..._OOC_OR_CORPSE`)
    #[test]
    fn the_ooc_regimes_restart_their_countdown_only_while_alive_and_fighting() {
        let now = Instant::now();
        let due = Some(now - Duration::from_secs(1));
        let ooc = [
            TempSpawnType::TimedOocDespawn,
            TempSpawnType::TimedOocOrDeadDespawn,
            TempSpawnType::TimedOocOrCorpseDespawn,
        ];
        for kind in ooc {
            assert_eq!(
                temp_summon_tick(kind, due, now, true, true, false),
                SummonTick::RestartLifetime,
                "{kind:?} pushes its deadline back while fighting"
            );
            assert_eq!(
                temp_summon_tick(kind, due, now, true, false, false),
                SummonTick::Despawn,
                "{kind:?} expires once the fight is over"
            );
            assert_eq!(
                temp_summon_tick(kind, due, now, false, true, false),
                SummonTick::Despawn,
                "{kind:?} stops restarting once it is a corpse"
            );
        }
        // The non-OOC timed regimes ignore combat entirely.
        for kind in [
            TempSpawnType::TimedDespawn,
            TempSpawnType::TimedOrDeadDespawn,
            TempSpawnType::TimedOrCorpseDespawn,
        ] {
            assert_eq!(
                temp_summon_tick(kind, due, now, true, true, false),
                SummonTick::Despawn,
                "{kind:?} counts down in combat as well as out"
            );
        }
        // A deadline that has not come due holds, whatever the regime.
        let later = Some(now + Duration::from_secs(5));
        for kind in ALL {
            assert_ne!(
                temp_summon_tick(kind, later, now, true, false, false),
                SummonTick::Despawn,
                "{kind:?} must not reap a summon whose deadline is still ahead"
            );
        }
    }

    /// A charmed summon's countdown is held off — restarted for `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN`
    /// (whose `else` arm rewrites the timestamp) and skipped outright for
    /// `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN` (whose `if (!GetCharmerGuid())` guards the whole check).
    /// No other regime looks at the charmer.
    ///
    /// upstream: classic/src/game/Entities/TemporarySpawn.cpp `TemporarySpawn::Update`
    /// (the `!GetCharmerGuid()` guards)
    #[test]
    fn a_charmed_summon_does_not_run_out_its_lifetime() {
        let now = Instant::now();
        let due = Some(now - Duration::from_secs(1));
        assert_eq!(
            temp_summon_tick(
                TempSpawnType::TimedOocOrDeadDespawn,
                due,
                now,
                true,
                false,
                true
            ),
            SummonTick::RestartLifetime,
            "being charmed restarts the OOC countdown"
        );
        assert_eq!(
            temp_summon_tick(
                TempSpawnType::TimedOrDeadDespawn,
                due,
                now,
                true,
                false,
                true
            ),
            SummonTick::Hold,
            "being charmed skips the expiry check entirely"
        );
        assert_eq!(
            temp_summon_tick(
                TempSpawnType::TimedOrDeadDespawn,
                due,
                now,
                true,
                false,
                false
            ),
            SummonTick::Despawn,
            "…and an uncharmed one still expires"
        );
        // The charmer is invisible to every other regime.
        for kind in [TempSpawnType::TimedDespawn, TempSpawnType::TimedOocDespawn] {
            assert_eq!(
                temp_summon_tick(kind, due, now, true, false, true),
                temp_summon_tick(kind, due, now, true, false, false),
                "{kind:?} does not consult the charmer"
            );
        }
    }
}

/// The synthetic guid allocator every self-minted spawn draws from: a temporary summon, a duel
/// arbiter, a dropped battleground flag, a persistent-area dynamic object.
///
/// upstream: classic/src/game/Entities/ObjectGuid.h `ObjectGuidGenerator<HighGuid>::Generate`
#[cfg(test)]
mod synthetic_guid_tests {
    use shared::{HighGuid, ObjectGuid};

    use super::{SYNTHETIC_GUID_BASE, SYNTHETIC_GUID_MAX};
    use crate::world::harness::TestMap;

    /// Polly Jr. (`0x1C00`): a template entry whose low byte is zero, so any counter bit above the
    /// 24-bit field lands squarely in the entry beside it. In-game report 81 caught this in the
    /// wild — the corpse's guid decoded to entry 7408 (`0x1CF0`) while the creature was 7168.
    const SUMMON_ENTRY: u32 = 7168;

    /// A synthetic counter must round-trip through an entry-bearing guid: the guid it builds has to
    /// report back the entry it was given and the counter it was given, or the id is not the
    /// object's. Counting from `0xF000_0000` OR'd `0xF0` into every entry's low byte, and let a
    /// summon alias a db spawn (whose `guid.counter()` is its `creature.guid` column).
    ///
    /// Mutation-checked: restoring `SYNTHETIC_GUID_BASE` to `0xF000_0000` fails this test alone.
    #[tokio::test]
    async fn a_minted_summon_guid_reports_back_the_entry_it_was_built_from() {
        // Arrange
        let mut map = TestMap::new();

        // Act: the first few counters a fresh map hands out.
        let minted: Vec<(u32, ObjectGuid)> = (0..4)
            .map(|_| {
                let counter = map.map().sim.next_synthetic_guid_counter();
                (
                    counter,
                    ObjectGuid::from_high_entry_counter(HighGuid::Unit, SUMMON_ENTRY, counter),
                )
            })
            .collect();

        // Assert
        for (counter, guid) in minted {
            assert!(
                counter <= SYNTHETIC_GUID_MAX,
                "a counter must fit the 24 bits an entry-bearing guid reserves: {counter:#x}"
            );
            assert_eq!(
                guid.entry(),
                SUMMON_ENTRY,
                "the guid's entry field must survive the counter beside it"
            );
            assert_eq!(guid.counter(), counter, "and so must the counter itself");
        }
    }

    /// The base sits above every db spawn guid the shipped content carries (the highest
    /// `creature.guid` in classic-db is 5,331,301), which is what keeps a synthetic counter from
    /// ever being mistaken for a db spawn's — `GameObject::HasStaticDBSpawnData` looks a guid up by
    /// its counter alone before comparing the whole value.
    ///
    /// Mutation-checked: restoring `SYNTHETIC_GUID_BASE` to `0xF000_0000` fails this test alone
    /// (the masked counter drops to the low thousands, straight into db-spawn territory).
    #[test]
    fn the_synthetic_base_clears_every_shipped_db_spawn_guid() {
        /// The largest `creature.guid` in the classic-db content this server imports.
        const HIGHEST_DB_SPAWN_GUID: u32 = 5_331_301;
        const {
            assert!(
                SYNTHETIC_GUID_BASE > HIGHEST_DB_SPAWN_GUID,
                "a synthetic counter must never land inside the db spawn range"
            );
        }
        const {
            assert!(
                SYNTHETIC_GUID_BASE < SYNTHETIC_GUID_MAX,
                "and must still leave counters to hand out"
            );
        }
    }

    /// Running off the end of the field restarts at the base instead of spilling into the entry.
    /// Upstream halts the world here (`World::StopNow`); a headless map task logs and wraps.
    #[tokio::test]
    async fn the_counter_wraps_back_to_the_base_instead_of_overflowing_the_field() {
        // Arrange: one counter left before the ceiling.
        let mut map = TestMap::new();
        map.map().sim.next_summon_counter = SYNTHETIC_GUID_MAX;

        // Act
        let last = map.map().sim.next_synthetic_guid_counter();
        let wrapped = map.map().sim.next_synthetic_guid_counter();

        // Assert
        assert_eq!(last, SYNTHETIC_GUID_MAX);
        assert_eq!(wrapped, SYNTHETIC_GUID_BASE);
        assert_eq!(
            ObjectGuid::from_high_entry_counter(HighGuid::Unit, SUMMON_ENTRY, last).entry(),
            SUMMON_ENTRY,
            "even the last counter in the field leaves the entry alone"
        );
    }
}

/// The order a dying temporary summon's death reaches the scripts that care: the summon's own
/// `JustDied` first, then its summoner's `SummonedCreatureJustDied`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::JustKilledCreature` (`victim->AI()->
/// JustDied(killer)` ahead of `pSummoner->AI()->SummonedCreatureJustDied(victim)`)
#[cfg(test)]
mod summon_death_order_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use parking_lot::Mutex;
    use shared::{HighGuid, ObjectGuid};
    use tokio::time::Instant;

    use super::{TempSpawnType, TempSummon};
    use crate::entities::{Creature, Entity};
    use crate::scripts::CreatureScript;
    use crate::world::ScriptCtx;
    use crate::world::harness::TestMap;

    /// Writes each death hook it hears into a shared log, tagged with who heard it.
    struct DeathProbe(&'static str, Arc<Mutex<Vec<String>>>);

    impl DeathProbe {
        fn note(&self, what: &str) {
            self.1.lock().push(format!("{}: {what}", self.0));
        }
    }

    impl CreatureScript for DeathProbe {
        fn just_died(&mut self, _ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
            self.note("just died");
        }

        fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
            self.note("its summon died");
        }
    }

    #[tokio::test]
    async fn a_dying_summon_hears_its_own_death_before_its_summoner_does() {
        // Arrange
        let mut map = TestMap::new();
        let log = Arc::new(Mutex::new(Vec::new()));
        let summoner = map.spawn_creature(|c| {
            c.max_health = 100;
            c.health = 100;
        });
        map.map()
            .sim
            .scripts
            .creatures
            .insert(summoner, Box::new(DeathProbe("summoner", Arc::clone(&log))));
        let counter = map.map().sim.next_synthetic_guid_counter();
        let summon = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7_101, counter);
        let mut body = Creature::test_dummy();
        body.entry = summon.entry();
        body.guid = summon;
        body.position.map = map.map().sim.map_id;
        map.map()
            .sim
            .scripts
            .creatures
            .insert(summon, Box::new(DeathProbe("summon", Arc::clone(&log))));
        let state = TempSummon {
            summoner,
            expires_at: None,
            kind: TempSpawnType::DeadDespawn,
            lifetime: Duration::ZERO,
            arrival_notify: None,
            pulse_spell: None,
            linked_owner_aura: None,
        };
        map.map().finish_temp_summon(body, state, None, None);
        if let Some(Entity::Creature(c)) = map.map().sim.map.get_mut(summon) {
            c.health = 0;
        }

        // Act
        map.map().kill_creature(summon, summoner, Instant::now());

        // Assert
        let heard = log.lock().clone();
        assert_eq!(
            heard,
            vec![
                "summon: just died".to_owned(),
                "summoner: its summon died".to_owned()
            ]
        );
    }
}
