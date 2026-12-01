//! Per-map creature/GO scripting state, extracted from [`MapState`](super::MapState).
//!
//! The runtime state the native-script layer keeps per map — live creature-script instances, the
//! gameobject-AI scratchpad, re-entrancy guard, script-tracked summons, scripted-location auras,
//! script-applied main-hand damage modifiers, and the runtime script-built creature formations —
//! grouped into one owned sub-struct. Pure data grouping; the script dispatch and AI ticks stay on
//! `MapState`. Byte-identical — the fields and their docs move verbatim. Field-grouping is
//! layout-only, so the per-tick GO-AI / creature-script scans keep the same access cost.

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;
use tokio::time::Instant;

use super::GoAiState;
use crate::dbscripts;
use crate::scripts::{self, CreatureScript};

/// A map's native-script runtime state.
/// The middle of the widest gap between `held`, a script formation's `(dist, angle)` slots, at the
/// distance of the farthest: where a newcomer stands in a ring of slots with no shape to re-space.
pub(crate) fn widest_ring_gap(held: &[(f32, f32)]) -> (f32, f32) {
    use std::f32::consts::TAU;
    let dist = held.iter().map(|&(dist, _)| dist).fold(0.0, f32::max);
    let mut angles: Vec<f32> = held
        .iter()
        .map(|&(_, angle)| angle.rem_euclid(TAU))
        .collect();
    angles.sort_by(f32::total_cmp);
    let first = angles.first().copied().unwrap_or(0.0);
    let (_, middle) = angles
        .iter()
        .zip(angles.iter().skip(1).copied().chain([first + TAU]))
        .fold((0.0, 0.0), |(widest, middle), (&angle, next)| {
            let gap = next - angle;
            if gap > widest {
                (gap, angle + gap / 2.0)
            } else {
                (widest, middle)
            }
        });
    (dist, middle.rem_euclid(TAU))
}

#[derive(Default)]
pub(crate) struct ScriptState {
    /// Live script instances, one per spawned creature whose template names a script.
    pub(crate) creatures: HashMap<ObjectGuid, Box<dyn CreatureScript>>,
    /// Per-object gameobject-AI scratchpad, present for every live object whose entry binds a
    /// [`GameObjectScript`](crate::scripts::GameObjectScript). Holds the timers/flags a countdown GO
    /// keeps across ticks (the C++ `GameObjectAI` instance members) without a per-object script
    /// object — the shared script reads/writes it through `GoSpawnCtx`. The key set also drives the
    /// per-tick update scan (only these objects tick). upstream: the per-`GameObject` `m_AI` state.
    pub(crate) go_ai: HashMap<ObjectGuid, GoAiState>,
    /// Guards re-entrant hooks: a ctx verb that triggers a hook on the SAME creature
    /// must not lazily build a second instance while the first is checked out.
    pub(crate) in_flight: HashSet<ObjectGuid>,
    /// Per-`(caster, spell_id)` summon tracked by a `SpellScript::on_summon` hook, so a later script
    /// step can find the creature the cast conjured (`spell_instill_lord_valthalaks_spirit` storing
    /// its summoned spirit for the boss event). upstream: `Unit::AddCreature(spellId, creature)` /
    /// `Unit::GetSummonGuid`.
    pub(crate) tracked_summons: HashMap<(ObjectGuid, u32), ObjectGuid>,
    /// Per-unit registry of scripted-location auras: a holder's `(location, aura spell id)` entries,
    /// auto-maintained at the aura `on_apply`/`on_remove` dispatch from each script's
    /// [`scripted_locations`](crate::scripts::AuraScript::scripted_locations). The crit-roll and
    /// healing-bonus steps consult it (Shatter on the caster, Blessing of Light / Healing Way on the
    /// heal target) instead of scanning every holder. upstream: `Unit::m_scriptedLocations` (filled
    /// by `RegisterScriptedLocationAura`, read by `GetScriptedLocationAuras`).
    pub(crate) location_auras: HashMap<ObjectGuid, Vec<(scripts::ScriptLocation, u32)>>,
    /// Script-applied `UNIT_MOD_DAMAGE_MAINHAND TOTAL_PCT` modifiers per unit (each a percent like an
    /// aura-79 amount: −30 → ×0.70), folded into the main-hand swing alongside the physical
    /// `MOD_DAMAGE_PERCENT_DONE` auras. Seal of the Crusader pushes its damage reduction here on
    /// apply and pops it on remove — it cannot ride aura 79 because the reduction is a script-computed
    /// curve over the aura's own amount, not a flat aura value. upstream:
    /// `Unit::HandleStatModifier(UNIT_MOD_DAMAGE_MAINHAND, TOTAL_PCT, …)`.
    ///
    /// The percent is a *float*: Seal of the Crusader's curve `(-100 × amount) / (amount + 100)` is
    /// −28.5714% for a +40% seal, and truncating it to −28 hands the paladin damage upstream does
    /// not give.
    pub(crate) mainhand_damage_pct: HashMap<ObjectGuid, Vec<f32>>,
    /// Script-built creature formations: a leader → its member guids, formed at runtime by a script
    /// (a boss summoning a ring of guards) rather than from a DB spawn group. Members hold a fixed
    /// follow slot behind the leader and share its aggro/evade — the runtime, summon-driven analog of
    /// the DB `creature_group`. Used by EPL `npc_demetria`'s 9-trooper ring. upstream:
    /// `CreatureGroup` built via `CreatureGroupMgr` / `JoinCreatureGroup` at runtime.
    pub(crate) creature_groups: HashMap<ObjectGuid, Vec<ObjectGuid>>,
    /// Reverse index of [`creature_groups`](Self::creature_groups): a member → its
    /// leader, so a member's aggro/evade/death can be fanned to its group in O(1).
    pub(crate) group_leader: HashMap<ObjectGuid, ObjectGuid>,
    /// The slot each unit in a script formation holds, as `(dist, angle)` off its leader.
    pub(crate) group_slots: HashMap<ObjectGuid, (f32, f32)>,
    /// The players charmed into a script formation, per leader. They hold a slot in
    /// [`group_slots`](Self::group_slots) but are no members: the formation's aggro and evade do
    /// not fan out to them. upstream: `SPAWN_GROUP_FORMATION_SLOT_TYPE_PLAYER` slots.
    pub(crate) group_players: HashMap<ObjectGuid, Vec<ObjectGuid>>,
    /// `(receiver, sender, event)` notifies sent to a creature whose script was checked out at the
    /// time — Shazzrah's own Gate of Shazzrah signalling him from inside the `UpdateAI` that cast
    /// it. Upstream re-enters the receiver's AI on the spot; a checked-out script cannot be
    /// re-entered, so the notify waits here and is delivered the moment the receiver's current hook
    /// returns. upstream: `UnitAI::SendAIEvent` → `ReceiveAIEvent`, synchronous.
    pub(crate) deferred_notifies: Vec<(ObjectGuid, ObjectGuid, u32)>,
    /// `(target, caster, spell)` spell hits that landed on a creature whose script was checked out
    /// at the time — a minion's own `UpdateAI` casting Despawner (self), whose fade-out lands back
    /// on it. Upstream calls the target's `SpellHit` on the spot; the hit waits here and is
    /// delivered the moment the target's current hook returns. upstream: `Spell::DoAllEffectOnTarget`
    /// → `UnitAI::SpellHit`, synchronous.
    pub(crate) deferred_spell_hits: Vec<(ObjectGuid, ObjectGuid, u32)>,
    /// `(caster, target, spell)` landings of a creature's own spell that struck while the caster's
    /// script was checked out — a dying Damaged Necrotic Shard's instant death bolt, cast from its
    /// own `JustDied`. Upstream calls the caster's `SpellHitTarget` on the spot; the landing waits
    /// here and is delivered the moment the caster's current hook returns. upstream:
    /// `Spell::DoAllEffectOnTarget` → `UnitAI::SpellHitTarget`, synchronous.
    pub(crate) deferred_spell_hit_targets: Vec<(ObjectGuid, ObjectGuid, u32)>,
    /// `(creature, hook)` death hooks owed to a creature whose script was checked out when they
    /// fired, in the order they fired — a Cultist Engineer's own Quiet Suicide cast from inside its
    /// gossip hook, a Damaged Necrotic Shard dealing itself the killing quarter from inside its own
    /// `SpellHit`. Upstream calls the creature's `JustDied` / `KilledUnit` on the spot; the hook
    /// waits here and is delivered the moment the creature's current hook returns. upstream:
    /// `Unit::Kill` → `UnitAI::KilledUnit` / `Unit::JustKilledCreature` → `UnitAI::JustDied`,
    /// synchronous.
    pub(crate) deferred_death_hooks: Vec<(ObjectGuid, DeathHook)>,
    /// Units inside their killing blow's `KilledUnit` window: the health is already 0, but
    /// upstream has not yet run `SetDeathState(JUST_DIED)`, so `IsAlive()` still answers true — a
    /// slain player still casts Emeriss's Putrid Mushroom from her `KilledUnit`. Opened around the
    /// killer's kill reactions and closed before the victim's death actions.
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (`SetHealth(0)` :1121,
    /// `ai->KilledUnit(victim)` :1127, `SetDeathState(JUST_DIED)` :1168)
    pub(crate) dying: HashSet<ObjectGuid>,
}

/// A death hook owed to a creature whose script was checked out when it fired (see
/// [`ScriptState::deferred_death_hooks`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeathHook {
    /// The creature itself died, at `killer`'s hand. upstream: `UnitAI::JustDied`.
    JustDied { killer: ObjectGuid },
    /// The creature landed the killing blow on `victim`. upstream: `UnitAI::KilledUnit`.
    KilledUnit { victim: ObjectGuid },
}

/// Registers a holder's `(location, spell)` entries from a script's
/// [`scripted_locations`](crate::scripts::AuraScript::scripted_locations) — the engine half of the
/// C++ `RegisterScriptedLocationAura(apply = true)`. A no-op when the script plugs into no location.
pub(crate) fn register_scripted_locations(
    registry: &mut HashMap<ObjectGuid, Vec<(crate::scripts::ScriptLocation, u32)>>,
    holder: ObjectGuid,
    spell: u32,
    locations: &[crate::scripts::ScriptLocation],
) {
    if locations.is_empty() {
        return;
    }
    let entries = registry.entry(holder).or_default();
    for &location in locations {
        entries.push((location, spell));
    }
}

/// Drops every entry a holder's `spell` aura owned from the scripted-location registry — the engine
/// half of the C++ `RegisterScriptedLocationAura(apply = false)`. Cleans up an emptied holder key.
pub(crate) fn unregister_scripted_locations(
    registry: &mut HashMap<ObjectGuid, Vec<(crate::scripts::ScriptLocation, u32)>>,
    holder: ObjectGuid,
    spell: u32,
) {
    if let Some(entries) = registry.get_mut(&holder) {
        entries.retain(|&(_, aura_spell)| aura_spell != spell);
        if entries.is_empty() {
            registry.remove(&holder);
        }
    }
}

/// Which endpoints make a DB-script start a duplicate of a run still scheduled.
///
/// upstream: classic/src/game/Maps/Map.h `Map::ScriptExecutionParam`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScriptExec {
    /// `SCRIPT_EXEC_PARAM_UNIQUE_BY_SOURCE`: unique by the same source.
    Source,
    /// `SCRIPT_EXEC_PARAM_UNIQUE_BY_TARGET`: unique by the same target.
    Target,
    /// `SCRIPT_EXEC_PARAM_UNIQUE_BY_SOURCE_TARGET`: unique by the same source AND target (the
    /// default).
    SourceTarget,
}

/// One queued DB-script step with its firing time and resolved endpoints.
pub(crate) struct PendingScriptStep {
    /// When the step runs.
    pub(crate) fire_at: Instant,
    /// The owning script run (terminate cancels by this).
    pub(crate) instance: u64,
    /// The step itself.
    pub(crate) step: dbscripts::Step,
    /// The script's source object.
    pub(crate) source: ObjectGuid,
    /// The script's target object.
    pub(crate) target: ObjectGuid,
    /// The source's position at the moment the script was *queued*, when it had one.
    ///
    /// Upstream a delayed step can still find a consumed gameobject: `Map::GetGameObject` resolves
    /// a despawned DB spawn (it stays in the object store pending respawn — despawn only clears
    /// `isSpawned()`), so a `SCRIPT_COMMAND_TEMP_SPAWN_CREATURE` scheduled off a consumable chest
    /// still has a `pSource` to take its map from. Here `despawn_gameobject` removes the entity, so
    /// the seed has to be carried on the queued step instead: the Defias Gunpowder chest (17155,
    /// `data3 = 1` consumable) despawns on loot release and its event-619 step is 3 s out, which is
    /// the normal case, not the corner.
    ///
    /// Only used as a *fallback* for the coordinate-bearing commands, and only when the step's own
    /// source was not rebound by buddy resolution.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp [`Map::GetGameObject`]
    pub(crate) source_position: Option<crate::entities::Position>,
    /// Which table and id this step was scheduled from, for `ScriptsStart`'s uniqueness scan;
    /// `None` for a step queued outside [`MapState::start_dbscript`](super::MapState).
    ///
    /// upstream: classic/src/game/Maps/ScriptMgr.h `ScriptAction::IsSameScript` (the table name
    /// and script id it compares)
    pub(crate) script: Option<(dbscripts::ScriptKind, u32)>,
}
