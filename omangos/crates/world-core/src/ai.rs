//! `EventAI`: the data-driven creature behavior runtime.
//!
//! upstream: classic/src/game/AI/EventAI/CreatureEventAI.{h,cpp}. Events come from
//! `creature_ai_scripts` keyed by creature entry; texts from `broadcast_text`. The map task owns
//! one [`AiState`] per spawned creature with events and drives [`AiTrigger`]s from its tick;
//! this module owns the data and the scheduling rules.
//!
//! Implemented events: in-combat timer (0), out-of-combat timer (1), HP percent (2), mana percent
//! (3), aggro (4), kill (5), death (6), spell-hit (8), range (9), OOC line-of-sight (10), spawned
//! (11), target HP (12), target casting (13), friendly HP (14), friendly-is-CC (15), friendly
//! missing buff (16), summoned-unit (17), target mana (18), reached-home (21), receive-emote (22),
//! own aura (23), target aura (24), summoned-just-died (25), missing aura (27), target missing aura
//! (28), generic timer (29), receive AI event (30), select-attacking-target (32), facing-target
//! (33), spellhit-target (34), target-not-reachable (36). The action vocabulary `run_ai_actions`
//! handles is broader still (text, cast, phase, flee, unit flags, summons, despawn, threat, morph,
//! kill-credit, sheath, movement, facing, …). Rows using types outside that surface are loaded but
//! their unimplemented parts are skipped with a debug log, never half-run.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use db::PgPool;
use rand::Rng;

/// `EVENT_T_*` types this runtime understands. upstream: CreatureEventAI.h.
pub mod event {
    /// Repeating timer while in combat.
    pub const TIMER_IN_COMBAT: u8 = 0;
    /// Repeating timer while out of combat.
    pub const TIMER_OOC: u8 = 1;
    /// Health percentage window.
    pub const HP: u8 = 2;
    /// Combat started.
    pub const AGGRO: u8 = 4;
    /// The creature died.
    pub const DEATH: u8 = 6;
    /// Victim distance window.
    pub const RANGE: u8 = 9;
    /// The creature (re)spawned.
    pub const SPAWNED: u8 = 11;
    /// Killed a player.
    pub const KILL: u8 = 5;
    /// Combat reset (leashed home).
    pub const EVADE: u8 = 7;
    /// Hit by a (matching) spell.
    pub const SPELLHIT: u8 = 8;
    /// A unit walked near while out of combat (greeters/ambushers).
    pub const OOC_LOS: u8 = 10;
    /// The victim's health window.
    pub const TARGET_HP: u8 = 12;
    /// The victim is casting.
    pub const TARGET_CASTING: u8 = 13;
    /// A nearby friend is hurt.
    pub const FRIENDLY_HP: u8 = 14;
    /// The creature lacks an aura.
    pub const MISSING_AURA: u8 = 27;
    /// Another creature threw an AI event in range (`ACTION_T_THROW_AI_EVENT`).
    pub const RECEIVE_AI_EVENT: u8 = 30;
    /// The creature's own mana percentage window (`ManaMax%`, `ManaMin%`).
    pub const MANA: u8 = 3;
    /// The victim's mana percentage window.
    pub const TARGET_MANA: u8 = 18;
    /// Reached its leash-home position after evading.
    pub const REACHED_HOME: u8 = 21;
    /// A player aimed a text emote at the creature (`EmoteId`, `ConditionId`).
    pub const RECEIVE_EMOTE: u8 = 22;
    /// The victim carries an aura (`SpellId`, expected stack count).
    pub const TARGET_AURA: u8 = 24;
    /// The victim lacks an aura (or carries fewer than the expected stacks).
    pub const TARGET_MISSING_AURA: u8 = 28;
    /// A phase-agnostic, combat-agnostic repeating timer (`InitialMin/Max`, `RepeatMin/Max`).
    pub const TIMER_GENERIC: u8 = 29;
    /// A nearby friend lacks a buff (`SpellId`, `Radius`, `RepeatMin/Max`, `inCombat` mode).
    pub const FRIENDLY_MISSING_BUFF: u8 = 16;
    /// The creature stands in the victim's front/back arc (`backOrFront`).
    pub const FACING_TARGET: u8 = 33;
    /// A nearby friend is crowd-controlled and could be dispelled (`Radius`, `RepeatMin/Max`).
    pub const FRIENDLY_IS_CC: u8 = 15;
    /// The creature's own SUMMONED a unit of `creatureId` (hook-driven; `RepeatMin/Max` on
    /// params[1]/[2]).
    pub const SUMMONED_UNIT: u8 = 17;
    /// The creature itself carries an aura (`SpellId`, expected stack count).
    pub const AURA: u8 = 23;
    /// One of the creature's summons of `creatureId` just died (hook-driven; `RepeatMin/Max` on
    /// params[1]/[2]).
    pub const SUMMONED_JUST_DIED: u8 = 25;
    /// A random attacker in a range window (`MinRange`, `MaxRange`) is picked as the event target.
    pub const SELECT_ATTACKING_TARGET: u8 = 32;
    /// The creature's own spell landed on a target (hook-driven; `SpellId`, `SchoolMask`).
    pub const SPELLHIT_TARGET: u8 = 34;
    /// The current victim cannot be reached by combat movement (path blocked).
    pub const TARGET_NOT_REACHABLE: u8 = 36;
}

/// `AiReaction` codes for `SMSG_AI_REACTION`. Only `HOSTILE` is read by the 1.12 client's own
/// packet handler; the rest are named so the gap is visible rather than implied.
/// upstream: classic/src/game/Globals/SharedDefines.h:1630-1637.
pub mod reaction {
    /// `AI_REACTION_ALERT` — pre-aggro.
    pub const ALERT: u32 = 0;
    /// `AI_REACTION_FRIENDLY`.
    pub const FRIENDLY: u32 = 1;
    /// `AI_REACTION_HOSTILE` — sent on every attack; triggers the client's aggro sound.
    pub const HOSTILE: u32 = 2;
    /// `AI_REACTION_AFRAID` — seen for polymorph.
    pub const AFRAID: u32 = 3;
    /// `AI_REACTION_DESTROY` — used on object destroy.
    pub const DESTROY: u32 = 4;
}

/// `ACTION_T_*` types this runtime understands. upstream: CreatureEventAI.h.
pub mod action {
    /// Say/yell/emote one of up to three `broadcast_text` lines.
    pub const TEXT: u8 = 1;
    /// Play a sound to everyone nearby.
    pub const SOUND: u8 = 4;
    /// Play a one-shot emote animation.
    pub const EMOTE: u8 = 5;
    /// One of three emote ids at random (-1 = silent if rolled).
    pub const RANDOM_EMOTE: u8 = 10;
    /// OR the mask into `UNIT_FIELD_FLAGS`.
    pub const SET_UNIT_FLAG: u8 = 18;
    /// Clear the mask from `UNIT_FIELD_FLAGS`.
    pub const REMOVE_UNIT_FLAG: u8 = 19;
    /// Cast a spell.
    pub const CAST: u8 = 11;
    /// Switch the script phase.
    pub const SET_PHASE: u8 = 22;
    /// Panic and run.
    pub const FLEE_FOR_ASSIST: u8 = 25;
    /// Strip a spell's auras from the target.
    pub const REMOVE_AURAS_FROM_SPELL: u8 = 28;
    /// Rally idle friends in a radius against the attacker.
    pub const CALL_FOR_HELP: u8 = 39;
    /// Despawn (after an optional delay) until the spawn timer brings the creature back.
    pub const FORCE_DESPAWN: u8 = 41;
    /// Write `param2` into the map script's data slot `param1` (drives instance doors/encounters).
    pub const SET_INST_DATA: u8 = 34;
    /// The creature cannot drop below 1 health while on.
    pub const SET_DEATH_PREVENTION: u8 = 42;
    /// Notify creatures in radius (`EVENT_T_RECEIVE_AI_EVENT` receivers).
    pub const THROW_AI_EVENT: u8 = 45;
    /// Sit, stand, kneel.
    pub const SET_STAND_STATE: u8 = 47;
    /// Passive/defensive/aggressive reaction (gates proximity aggro).
    pub const SET_REACT_STATE: u8 = 50;
    /// Speak a single `broadcast_text` line (the newer text action).
    pub const TEXT_NEW: u8 = 54;
    /// Hold at a casting distance instead of closing to melee.
    pub const SET_RANGED_MODE: u8 = 57;
    /// Temp-summon a creature at own position (duration in ms; 0 = until out of combat).
    pub const SPAWN: u8 = 12;
    /// Temp-summon a creature at a `creature_ai_summons` position.
    pub const SUMMON_ID: u8 = 32;
    /// Despawn own guardians/summons (param1 entry, 0 = all).
    pub const DESPAWN_GUARDIANS: u8 = 56;
    /// Start a `dbscript_on_relay` script (param1 relayId, param2 target).
    pub const START_RELAY_SCRIPT: u8 = 53;
    /// Force-attack a target (param1 target).
    pub const ATTACK_START: u8 = 55;
    /// Enable/disable the melee auto-swing (param1 state: 0 stop, else continue).
    pub const AUTO_ATTACK: u8 = 20;
    /// Mount a creature entry (param1) or raw model id (param2); 0/0 unmounts.
    pub const MOUNT_TO_ENTRY_OR_MODEL: u8 = 43;
    /// Set walk/run movement mode (param1 `walk_setting::*`).
    pub const SET_WALK: u8 = 58;
    /// Root/unroot via an AI state (param1 apply, param2 combat-only).
    pub const SET_IMMOBILIZED_STATE: u8 = 61;
    /// Enable/disable follow movement (param1 state: 0 off, 1 on).
    pub const SET_FOLLOW_MOVEMENT: u8 = 64;
    /// Swap the creature's active immunity set to one defined in `creature_immunities`.
    pub const SET_IMMUNITY_SET: u8 = 63;
    /// Toggle combat chase movement (param1 state: 0 stop chasing, else resume).
    pub const COMBAT_MOVEMENT: u8 = 21;
    /// Set a temporary faction template (param1 faction, 0 = reset to default).
    pub const SET_FACTION: u8 = 2;
    /// `UpdateEntry` to another `creature_template` (param1 entry).
    pub const UPDATE_TEMPLATE: u8 = 36;
    /// Pull the whole zone into combat and engage the nearest foe.
    pub const ZONE_COMBAT_PULSE: u8 = 38;
    /// Suicide (the creature kills itself).
    pub const DIE: u8 = 37;
    /// Switch to one of three random phases (param1..3).
    pub const RANDOM_PHASE: u8 = 30;
    /// Switch to a random phase in the inclusive range (param1 min, param2 max).
    pub const RANDOM_PHASE_RANGE: u8 = 31;
    /// Credit a quest event to the invoking player (param1 questId).
    pub const QUEST_EVENT: u8 = 15;
    /// Leave combat (param1 combat-only: 1 stops combat keeping the spot, 0 evades home).
    pub const EVADE: u8 = 24;
    /// Set the creature's display model from a `creature_template` entry (param1) or a raw model id
    /// (param2); 0/0 reverts to the native model (`DeMorph`). Model only — entry/name/faction kept.
    pub const MORPH: u8 = 3;
    /// Add or modify a single target's threat (param1 value, param2 target, param3 isDirect).
    pub const THREAT_SINGLE: u8 = 13;
    /// Modify every threat-list entry's threat by a percentage (param1 percent).
    pub const THREAT_ALL_PCT: u8 = 14;
    /// Write a raw `UNIT_FIELD_*` value on a target (param1 field, param2 value, param3 target).
    pub const SET_UNIT_FIELD: u8 = 17;
    /// Credit a kill of `creatureId` (param1) to the loot recipient or the resolved target's player
    /// (param2), spreading over their group.
    pub const KILLED_MONSTER: u8 = 33;
    /// Set the creature's sheath state (param1: 0 unarmed, 1 melee, 2 ranged).
    pub const SET_SHEATH: u8 = 40;
    /// Switch the creature's movement generator (param1 type, param2 wander radius/path id, param3
    /// flags).
    pub const CHANGE_MOVEMENT: u8 = 48;
    /// Turn the creature to face a target (param1 target, param2 reset: 1 = face its spawn/reset
    /// orientation).
    pub const SET_FACING: u8 = 59;
    /// Hold combat at a ranged distance (param1 distance, param2 angle in degrees) instead of melee.
    pub const RANGED_MOVEMENT: u8 = 29;
    /// Pause (param1 != 0) or resume (param1 == 0) the creature's waypoint walk.
    pub const PAUSE_WAYPOINTS: u8 = 51;
}

/// `SpellImmunity` — the kinds of immunity a `creature_immunities` row grants, matching the
/// per-kind `m_spellImmune[]` lists the reference walks. upstream: SharedDefines.h `enum
/// SpellImmunity`.
pub mod immunity {
    /// `IMMUNITY_EFFECT`: immune to a `SpellEffects` effect type (`value` = the effect id).
    pub const EFFECT: u8 = 0;
    /// `IMMUNITY_STATE`: immune to an `AuraType` (`value` = the apply-aura id).
    pub const STATE: u8 = 1;
    /// `IMMUNITY_SCHOOL`: immune to a `SpellSchoolMask` (`value` = the school mask).
    pub const SCHOOL: u8 = 2;
    /// `IMMUNITY_DAMAGE`: immune to damage of a `SpellSchoolMask` (`value` = the school mask).
    pub const DAMAGE: u8 = 3;
    /// `IMMUNITY_DISPEL`: immune to a `DispelType` (`value` = the dispel type).
    pub const DISPEL: u8 = 4;
    /// `IMMUNITY_MECHANIC`: immune to a `Mechanics` mechanic (`value` = the mechanic id).
    pub const MECHANIC: u8 = 5;
    /// `MAX_SPELL_IMMUNITY`: the count of kinds; a row whose `type` is out of range is rejected.
    pub const MAX: u8 = 6;
}

/// One `creature_immunities` row: a single immunity within a set. upstream: the
/// `{ type, value }` pair pushed onto `m_creatureImmunities[entry][setId]`.
#[derive(Debug, Clone, Copy)]
pub struct CreatureImmunity {
    /// [`immunity`] kind (`SpellImmunity`).
    pub kind: u8,
    /// The kind-specific value (effect id / aura type / school mask / dispel type / mechanic).
    pub value: u32,
}

/// `ACTION_T_SET_WALK` / `SCRIPT_COMMAND_SET_RUN` movement-mode selector.
/// upstream: CreatureEventAI.h `enum WalkSetting`.
pub mod walk_setting {
    /// Run when moving out of combat (the default).
    pub const RUN_DEFAULT: i32 = 0;
    /// Walk when moving out of combat.
    pub const WALK_DEFAULT: i32 = 1;
    /// Run while chasing in combat (the default).
    pub const RUN_CHASE: i32 = 2;
    /// Walk while chasing in combat.
    pub const WALK_CHASE: i32 = 3;
}

/// `TARGET_T_*` action targets. upstream: CreatureEventAI.h `Target` (:162-198).
pub mod target {
    /// Self cast.
    pub const SELF: i32 = 0;
    /// The current victim (highest threat).
    pub const HOSTILE: i32 = 1;
    /// The second unit on the threat list.
    pub const HOSTILE_SECOND_AGGRO: i32 = 2;
    /// The last unit on the threat list.
    pub const HOSTILE_LAST_AGGRO: i32 = 3;
    /// Any random unit on the threat list.
    pub const HOSTILE_RANDOM: i32 = 4;
    /// A random attacker on the threat list, excluding the top-threat victim.
    pub const HOSTILE_RANDOM_NOT_TOP: i32 = 5;
    /// The unit that caused this event (the action invoker).
    pub const ACTION_INVOKER: i32 = 6;
    /// The unit responsible for the invoker (its owner, or the invoker itself).
    pub const ACTION_INVOKER_OWNER: i32 = 7;
    /// Any random player on the threat list.
    pub const HOSTILE_RANDOM_PLAYER: i32 = 8;
    /// A random player on the threat list, excluding the top-threat victim.
    pub const HOSTILE_RANDOM_NOT_TOP_PLAYER: i32 = 9;
    /// The unit that sent the AI event a `RECEIVE_AI_EVENT` row answered.
    pub const EVENT_SENDER: i32 = 10;
    /// The creature's spawner/owner (its summoner, if any).
    pub const SPAWNER: i32 = 11;
    /// The unit the event itself resolved (the hurt friend, the friend missing the buff).
    pub const EVENT_SPECIFIC: i32 = 12;
    /// The player who first tapped the creature.
    pub const PLAYER_INVOKER: i32 = 13;
    /// The player who currently holds the kill credit for the creature.
    pub const PLAYER_TAPPED: i32 = 14;
    /// No unit: the spell fills its own targets.
    pub const NONE: i32 = 15;
    /// A random unit on the threat list whose power is mana.
    pub const HOSTILE_RANDOM_MANA: i32 = 16;
    /// Only checks that a threat-list unit stands inside the spell's effect radius.
    pub const NEAREST_AOE_TARGET: i32 = 17;
    /// The farthest unit on the threat list, outside melee range.
    pub const HOSTILE_FARTHEST_AWAY: i32 = 18;
}

/// `CastFlags` an `ACTION_T_CAST` row carries in param3.
/// upstream: classic/src/game/AI/BaseAI/UnitAI.h `CastFlags` (:64-79).
pub mod cast_flag {
    /// Interrupt the cast in progress instead of being refused by it.
    pub const INTERRUPT_PREVIOUS: u32 = 0x01;
    /// Triggered: no cast time, no costs, none of the cast checks.
    pub const TRIGGERED: u32 = 0x02;
    /// Cast even when out of mana or range.
    pub const FORCE_CAST: u32 = 0x04;
    /// The target casts the spell on itself.
    pub const FORCE_TARGET_SELF: u32 = 0x10;
    /// Only cast when the target does not already carry the spell's aura.
    pub const AURA_NOT_PRESENT: u32 = 0x20;
    /// Swap caster and target.
    pub const SWITCH_CASTER_TARGET: u32 = 0x80;
    /// Target selection takes players only.
    pub const PLAYER_ONLY: u32 = 0x200;
    /// Target selection takes casting units only.
    pub const TARGET_CASTING: u32 = 0x800;
}

/// `EFLAG_REPEATABLE`: the event reschedules itself after firing.
const EFLAG_REPEATABLE: u32 = 0x01;
/// `EFLAG_RANDOM_ACTION`: one of the row's actions is picked at random instead of running all
/// three. upstream: CreatureEventAI.h `EFLAG_RANDOM_ACTION` (:207).
pub const EFLAG_RANDOM_ACTION: u32 = 0x20;
/// `EFLAG_DEBUG_ONLY`: the row exists only in a `MANGOS_DEBUG` build; a release core never loads
/// it. upstream: CreatureEventAI.h `EFLAG_DEBUG_ONLY` (:209), `CreatureEventAI::InitAI` (:112-115).
pub const EFLAG_DEBUG_ONLY: u32 = 0x80;
/// `EFLAG_RANGED_MODE_ONLY`: the event only fires while the creature is in ranged mode.
/// upstream: CreatureEventAI.h `EFLAG_RANGED_MODE_ONLY` (:210).
pub const EFLAG_RANGED_MODE_ONLY: u32 = 0x100;
/// `EFLAG_MELEE_MODE_ONLY`: the event only fires while the creature is in melee mode.
/// upstream: CreatureEventAI.h `EFLAG_MELEE_MODE_ONLY` (:211).
pub const EFLAG_MELEE_MODE_ONLY: u32 = 0x200;
/// `EFLAG_COMBAT_ACTION`: the event waits while the creature cannot act, and only counts as done
/// when its first action succeeded. upstream: CreatureEventAI.h `EFLAG_COMBAT_ACTION` (:212).
pub const EFLAG_COMBAT_ACTION: u32 = 0x400;

/// The units an event hands its actions: the `actionInvoker`, the `AIEventSender` of a received
/// AI event, and the `eventTarget` the event's own check resolved. upstream:
/// `CreatureEventAI::ProcessAction(…, actionInvoker, AIEventSender, eventTarget)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AiInvocation {
    /// The unit that caused the event (the killer, the aggressor, the emoting player).
    pub invoker: Option<shared::ObjectGuid>,
    /// The unit that sent the AI event a `RECEIVE_AI_EVENT` row answered.
    pub sender: Option<shared::ObjectGuid>,
    /// The unit the event's check picked (the hurt friend, the friend missing the buff).
    pub event_target: Option<shared::ObjectGuid>,
}

impl AiInvocation {
    /// An invocation carrying only an invoker.
    #[must_use]
    pub const fn invoked_by(invoker: Option<shared::ObjectGuid>) -> Self {
        Self {
            invoker,
            sender: None,
            event_target: None,
        }
    }
}

/// One action slot of an event row.
#[derive(Debug, Clone, Copy, Default)]
pub struct AiAction {
    /// `ACTION_T_*`.
    pub kind: u8,
    /// The action's three parameters.
    pub params: [i32; 3],
}

/// One `creature_ai_scripts` row.
#[derive(Debug, Clone)]
pub struct AiEvent {
    /// `EVENT_T_*`.
    pub event_type: u8,
    /// The event is skipped while the creature's phase bit is in this mask.
    pub inverse_phase_mask: u32,
    /// Percent chance to fire when due.
    pub chance: u8,
    /// `EFLAG_*` bits.
    pub flags: u32,
    /// The event's six parameters. The first four cover timers/percentages/distances; param5
    /// (`params[4]`) and param6 (`params[5]`) carry the trailing union fields — HP/MANA
    /// `allowOutOfCombat`, `OOC_LOS` `playerOnly`/`conditionId`, `FRIENDLY_HP` `isPercent`.
    ///
    /// upstream: the `CreatureEventAI_Event` union members beyond the common repeat timers.
    pub params: [i32; 6],
    /// Up to three actions run in order.
    pub actions: [AiAction; 3],
}

/// A say/yell/emote line. upstream: `broadcast_text`.
#[derive(Debug, Clone)]
pub struct AiText {
    /// The line (male form unless the row has only a female one), with the per-locale overrides
    /// `broadcast_text_locale` carries for it.
    ///
    /// The gender arm is picked here, once, off the **default** column — exactly as upstream's
    /// `DoDisplayText` picks a whole `maleText`/`femaleText` vector before handing it to
    /// `MonsterText` — and the *locale* is picked per receiver at send time, because two players
    /// hearing the same yell can be running different clients.
    ///
    /// upstream: `BroadcastText::maleText` / `femaleText`, read through
    /// `MaNGOS::MonsterChatBuilder::operator()`'s `loc_idx`.
    pub text: crate::locales::LocaleText,
    /// 0 say, 1 yell, 2 emote, 3 boss emote. upstream: `broadcast_text.ChatTypeId`.
    pub chat_type: u8,
    /// Language id (`7` = Common, `33` = Demonic, …).
    pub language: u8,
    /// Sound entry id played alongside the line (`0` = silent).
    /// upstream: `broadcast_text.SoundEntriesId1` / `SoundEntriesId2`.
    pub sound: u32,
    /// One-shot emote id played on the speaker (`0` = none).
    /// upstream: `broadcast_text.EmoteId1`.
    pub emote: u32,
}

/// One `creature_ai_summons` row: where `ACTION_T_SUMMON_ID` places its summon.
#[derive(Debug, Clone, Copy)]
pub struct AiSummon {
    /// Spawn x.
    pub x: f32,
    /// Spawn y.
    pub y: f32,
    /// Spawn z.
    pub z: f32,
    /// Spawn facing.
    pub orientation: f32,
    /// Despawn after this many seconds (`0` = until out of combat).
    pub despawn_secs: u32,
}

/// `EventAI` rows keyed by creature entry, with a fast (non-`SipHash`) hasher: this map is probed once
/// per scripted creature every AI tick, where std `SipHash` on the `u32` key was a top flamegraph
/// consumer (the entity grid switched to `foldhash` for the same reason).
type AiEventMap = HashMap<u32, Vec<AiEvent>, foldhash::fast::RandomState>;

/// Every creature's AI script plus the text lines they speak.
#[derive(Debug, Default)]
pub struct AiStore {
    events: AiEventMap,
    /// Rows keyed by a spawn's DB guid (a negative `creature_id`), run by that one spawn on top
    /// of its entry's rows. upstream: `CreatureEventAIMgr::m_CreatureEventAI_GuidMap`
    /// (`GetCreatureEventGuidAIMap`).
    guid_events: AiEventMap,
    texts: HashMap<u32, AiText>,
    summons: HashMap<u32, AiSummon>,
    /// Data-driven creature spell lists (ADR 0009), loaded alongside the `EventAI` tables since both
    /// are static creature-AI data shared read-only across maps.
    spell_lists: crate::spell_list::SpellListStore,
    /// Per-`(entry, setId)` immunity definitions from `creature_immunities`. A creature applies set
    /// `0` on spawn and `ACTION_T_SET_IMMUNITY_SET` swaps it at runtime. upstream:
    /// `ObjectMgr::m_creatureImmunities` / `GetCreatureImmunitySet`.
    immunities: HashMap<(u32, u32), Vec<CreatureImmunity>>,
    /// Per-entry `creature_template.mechanicimmunemask`: a bitmask of `MECHANIC_*` this creature is
    /// immune to, indexed as `1 << (mechanic - 1)`. Separate from the `creature_immunities` sets —
    /// this one is static template data and is what keeps a boss unstunnable, unfearable and
    /// unsnareable. upstream: `CreatureInfo::MechanicImmuneMask`, read by
    /// `Creature::IsImmuneToSpellEffect`.
    mechanic_immune_mask: HashMap<u32, u64>,
    /// Per-entry `creature_template.charmedspelllist`: the spell list a charm or possess switches
    /// the creature to (452 stock entries carry one). upstream: `CreatureInfo::CharmedSpellList`,
    /// read by `Unit::TakeCharmOf` / `Unit::TakePossessOf`.
    charmed_spell_lists: HashMap<u32, u32>,
}

impl AiStore {
    /// Loads `creature_ai_scripts` and `broadcast_text`.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    /// One `creature_ai_summons` spawn point for `ACTION_T_SUMMON_ID`.
    #[must_use]
    pub fn summon_point(&self, id: u32) -> Option<&AiSummon> {
        self.summons.get(&id)
    }

    /// # Errors
    /// Returns the database error if a query fails.
    #[expect(
        clippy::too_many_lines,
        reason = "one load per AI data table; the length is the table count"
    )]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        let rows = sqlx::query!(
            "SELECT creature_id, event_type, event_inverse_phase_mask, event_chance, \
                    event_flags, event_param1, event_param2, event_param3, event_param4, \
                    event_param5, event_param6, \
                    action1_type, action1_param1, action1_param2, action1_param3, \
                    action2_type, action2_param1, action2_param2, action2_param3, \
                    action3_type, action3_param1, action3_param2, action3_param3 \
             FROM vanilla.creature_ai_scripts",
        )
        .fetch_all(pool)
        .await?;
        let mut keyed = Vec::with_capacity(rows.len());
        for row in rows {
            let entry = AiEvent {
                event_type: u8::try_from(row.event_type).unwrap_or(u8::MAX),
                inverse_phase_mask: row.event_inverse_phase_mask.unsigned_abs(),
                chance: u8::try_from(row.event_chance).unwrap_or(100),
                flags: u32::try_from(row.event_flags.unsigned_abs()).unwrap_or(0),
                params: [
                    row.event_param1,
                    row.event_param2,
                    row.event_param3,
                    row.event_param4,
                    row.event_param5,
                    row.event_param6,
                ],
                actions: [
                    AiAction {
                        kind: u8::try_from(row.action1_type).unwrap_or(0),
                        params: [row.action1_param1, row.action1_param2, row.action1_param3],
                    },
                    AiAction {
                        kind: u8::try_from(row.action2_type).unwrap_or(0),
                        params: [row.action2_param1, row.action2_param2, row.action2_param3],
                    },
                    AiAction {
                        kind: u8::try_from(row.action3_type).unwrap_or(0),
                        params: [row.action3_param1, row.action3_param2, row.action3_param3],
                    },
                ],
            };
            keyed.push((row.creature_id, entry));
        }
        let (events, guid_events) = file_event_rows(keyed);
        let text_rows = sqlx::query(
            "SELECT id, text, text1, chattypeid, languageid, \
                    soundentriesid1, soundentriesid2, emoteid1 \
             FROM vanilla.broadcast_text",
        )
        .fetch_all(pool)
        .await?;
        // Which gender arm each id took. Upstream picks a whole vector (`maleText` or `femaleText`)
        // in `DoDisplayText` before any locale is considered; the locale pass below must therefore
        // read the `*_lang` column belonging to the arm that was picked, or a German client would be
        // served the *other* gender's translation. upstream:
        // classic/src/game/Globals/ObjectMgr.cpp [`DoDisplayText`]
        let mut female_arm: HashSet<u32> = HashSet::new();
        let mut texts: HashMap<u32, AiText> = HashMap::with_capacity(text_rows.len());
        for row in text_rows {
            let raw_id: i32 = row.try_get("id")?;
            let id = raw_id.unsigned_abs();
            let male_text: Option<String> = row.try_get("text")?;
            let female_text: Option<String> = row.try_get("text1")?;
            let default = match male_text {
                Some(text) if !text.is_empty() => text,
                _ => {
                    female_arm.insert(id);
                    female_text.unwrap_or_default()
                }
            };
            let chat_type: i32 = row.try_get("chattypeid")?;
            let language: i32 = row.try_get("languageid")?;
            let sound1: i32 = row.try_get("soundentriesid1")?;
            let sound2: i32 = row.try_get("soundentriesid2")?;
            let emote1: i32 = row.try_get("emoteid1")?;
            let sound = if sound1 > 0 {
                u32::try_from(sound1).unwrap_or(0)
            } else {
                u32::try_from(sound2).unwrap_or(0)
            };
            texts.insert(
                id,
                AiText {
                    text: crate::locales::LocaleText::new(default),
                    chat_type: u8::try_from(chat_type).unwrap_or(0),
                    language: u8::try_from(language).unwrap_or(0),
                    sound,
                    emote: u32::try_from(emote1).unwrap_or(0),
                },
            );
        }
        Self::load_broadcast_text_locales(pool, &mut texts, &female_arm).await?;
        let summon_rows = sqlx::query!(
            "SELECT id, position_x, position_y, position_z, orientation, spawntimesecs \
             FROM vanilla.creature_ai_summons",
        )
        .fetch_all(pool)
        .await?;
        let summons = summon_rows
            .into_iter()
            .map(|row| {
                (
                    u32::try_from(row.id.unsigned_abs()).unwrap_or(0),
                    AiSummon {
                        x: row.position_x,
                        y: row.position_y,
                        z: row.position_z,
                        orientation: row.orientation,
                        despawn_secs: u32::try_from(row.spawntimesecs.unsigned_abs()).unwrap_or(0),
                    },
                )
            })
            .collect();
        let spell_lists = crate::spell_list::SpellListStore::load(pool).await?;
        let immunities = Self::load_immunities(pool).await?;
        let mechanic_immune_mask = Self::load_mechanic_immune_masks(pool).await?;
        let charmed_spell_lists = Self::load_charmed_spell_lists(pool).await?;
        Ok(Self {
            events,
            guid_events,
            texts,
            summons,
            spell_lists,
            immunities,
            mechanic_immune_mask,
            charmed_spell_lists,
        })
    }

    /// Loads `creature_template.charmedspelllist` for every entry that names one, through the
    /// plugin-aware union view. A runtime query read by column name (both columns are `integer`).
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    ///
    /// upstream: the `CharmedSpellList` column of `CreatureInfo`
    async fn load_charmed_spell_lists(pool: &PgPool) -> Result<HashMap<u32, u32>, sqlx::Error> {
        use sqlx::Row as _;
        let rows = sqlx::query(
            "SELECT entry, charmedspelllist FROM plugins.creature_template_all \
             WHERE charmedspelllist <> 0",
        )
        .fetch_all(pool)
        .await?;
        let mut lists = HashMap::with_capacity(rows.len());
        for row in rows {
            let entry: i32 = row.try_get("entry")?;
            let list: i32 = row.try_get("charmedspelllist")?;
            if let (Ok(entry), Ok(list)) = (u32::try_from(entry), u32::try_from(list)) {
                lists.insert(entry, list);
            }
        }
        Ok(lists)
    }

    /// The `pet_autocast_spell_list` row for a pet of creature `entry` (`1` for any hunter pet)
    /// autocasting `spell_id`. upstream: `MapDataContainer::GetPetAutocastSpellList`.
    #[must_use]
    pub fn pet_autocast(
        &self,
        entry: u32,
        spell_id: u32,
    ) -> Option<&crate::spell_list::PetAutocastSpell> {
        self.spell_lists.pet_autocast(entry, spell_id)
    }

    /// A store holding only `rows` of `pet_autocast_spell_list` — the seam the pet autocast tests
    /// drive the data-driven arm through without a database.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_pet_autocast(
        rows: impl IntoIterator<Item = ((u32, u32), crate::spell_list::PetAutocastSpell)>,
    ) -> Self {
        Self {
            spell_lists: crate::spell_list::SpellListStore::from_pet_autocast(rows),
            ..Self::default()
        }
    }

    /// The spell list a charm or possess switches creature `entry` to, if its template names one.
    /// upstream: `GetCreatureInfo()->CharmedSpellList`.
    #[must_use]
    pub fn charmed_spell_list(&self, entry: u32) -> Option<u32> {
        self.charmed_spell_lists.get(&entry).copied()
    }

    /// A store holding only `lists` and the `charmed` entry→list mapping — the seam the charm tests
    /// drive the charmed spell bar through without a database.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_spell_lists(
        lists: impl IntoIterator<Item = (u32, crate::spell_list::SpellList)>,
        charmed: impl IntoIterator<Item = (u32, u32)>,
    ) -> Self {
        Self {
            spell_lists: crate::spell_list::SpellListStore::from_lists(lists),
            charmed_spell_lists: charmed.into_iter().collect(),
            ..Self::default()
        }
    }

    /// A store holding only `entry`'s template `MechanicImmuneMask` — the seam the immunity tests
    /// drive `mechanic_immune` through without a database.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_mechanic_immune_mask(entry: u32, mask: u64) -> Self {
        Self {
            mechanic_immune_mask: HashMap::from([(entry, mask)]),
            ..Self::default()
        }
    }

    /// Folds `broadcast_text_locale` onto the already-loaded lines: one row per (id, locale), naming
    /// its locale by *name* rather than by column, which is why this table is loaded separately from
    /// `broadcast_text` instead of being a `_locN` column sweep.
    ///
    /// Three of the six locale names the table ships — `esMX`, `ptBR`, `ruRU` — are post-classic and
    /// resolve to the default locale, which [`crate::locales::LocaleText::set`] then refuses to
    /// store; that is upstream's behaviour (`GetLocaleByName` falls through to `LOCALE_enUS` and
    /// `GetOrNewStorageLocaleIndexFor(DEFAULT_LOCALE)` answers `-1`, so the `if (idx >= 0)` guard
    /// drops the row) and it is what stops Mexican Spanish being served to an `esES` client.
    ///
    /// A runtime query reading by column name (verified against `information_schema`): `id` is
    /// `integer`, `locale` is `character varying`, and `text_lang`/`text1_lang` are `text`.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadBroadcastTextLocales`]
    async fn load_broadcast_text_locales(
        pool: &PgPool,
        texts: &mut HashMap<u32, AiText>,
        female_arm: &HashSet<u32>,
    ) -> Result<(), sqlx::Error> {
        use sqlx::Row as _;

        let rows = sqlx::query(
            "SELECT id, locale, text_lang, text1_lang FROM vanilla.broadcast_text_locale",
        )
        .fetch_all(pool)
        .await?;

        let mut applied = 0_usize;
        for row in rows {
            let id: i32 = row.try_get("id")?;
            let id = id.unsigned_abs();
            let Some(line) = texts.get_mut(&id) else {
                // A locale row for an id `broadcast_text` does not have: upstream would create the
                // entry, but a line with no default column can never be spoken.
                continue;
            };
            let name: String = row.try_get("locale")?;
            let locale = crate::locales::Locale::by_name(&name);
            let column = if female_arm.contains(&id) {
                "text1_lang"
            } else {
                "text_lang"
            };
            let value: Option<String> = row.try_get(column)?;
            line.text.set(locale, value.unwrap_or_default());
            applied += 1;
        }

        // Loud on purpose: a locale layer whose data is absent resolves every lookup to the default
        // column and is indistinguishable, in behaviour, from having no locale layer at all — so the
        // count of overrides actually stored is the one number that says whether it can ever fire.
        let stored: usize = texts.values().map(|line| line.text.override_count()).sum();
        tracing::info!(
            rows = applied,
            locale_overrides = stored,
            "loaded broadcast_text_locale"
        );
        Ok(())
    }

    /// Loads `creature_immunities` into a `(entry, setId) -> immunities` map. A row whose `type` is
    /// not a valid `SpellImmunity` kind is dropped with a warning, mirroring the reference's
    /// `LoadCreatureImmunities` `type >= MAX_SPELL_IMMUNITY` guard.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    /// Loads `creature_template.mechanicimmunemask` for every entry that declares one (2024 rows in
    /// the stock 1.12 data). upstream: the `MechanicImmuneMask` column of `CreatureInfo`.
    ///
    /// # Errors
    /// Returns the database error if the query fails.
    async fn load_mechanic_immune_masks(pool: &PgPool) -> Result<HashMap<u32, u64>, sqlx::Error> {
        // The plugin-aware union view; the `!` aliases keep the columns non-null through the set
        // operation (Postgres drops NOT NULL across a UNION).
        let rows = sqlx::query!(
            r#"SELECT entry AS "entry!", mechanicimmunemask AS "mechanicimmunemask!"
               FROM plugins.creature_template_all
               WHERE mechanicimmunemask <> 0"#,
        )
        .fetch_all(pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| {
                (
                    row.entry.unsigned_abs(),
                    row.mechanicimmunemask.unsigned_abs(),
                )
            })
            .collect())
    }

    /// Whether `entry` is immune to `mechanic` by its template mask. Mechanic 0 ("none") is never
    /// immune. upstream: `GetCreatureInfo()->MechanicImmuneMask & (1 << (mechanic - 1))`.
    #[must_use]
    pub fn mechanic_immune(&self, entry: u32, mechanic: u32) -> bool {
        if mechanic == 0 {
            return false;
        }
        self.mechanic_immune_mask
            .get(&entry)
            .is_some_and(|mask| mask & (1_u64 << (mechanic - 1)) != 0)
    }

    async fn load_immunities(
        pool: &PgPool,
    ) -> Result<HashMap<(u32, u32), Vec<CreatureImmunity>>, sqlx::Error> {
        let rows =
            sqlx::query!("SELECT entry, setid, type, value FROM vanilla.creature_immunities",)
                .fetch_all(pool)
                .await?;
        let mut immunities: HashMap<(u32, u32), Vec<CreatureImmunity>> = HashMap::new();
        for row in rows {
            let kind = u8::try_from(row.r#type).unwrap_or(immunity::MAX);
            if kind >= immunity::MAX {
                tracing::warn!(
                    entry = row.entry,
                    immunity_type = row.r#type,
                    "creature_immunities: invalid type, skipping",
                );
                continue;
            }
            let entry = u32::try_from(row.entry.unsigned_abs()).unwrap_or(0);
            let set_id = u32::try_from(row.setid.unsigned_abs()).unwrap_or(0);
            immunities
                .entry((entry, set_id))
                .or_default()
                .push(CreatureImmunity {
                    kind,
                    value: u32::try_from(row.value.unsigned_abs()).unwrap_or(0),
                });
        }
        Ok(immunities)
    }

    /// An empty store (when loading failed; creatures fall back to plain melee).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// The AI script for a creature entry.
    #[must_use]
    pub fn events(&self, entry: u32) -> &[AiEvent] {
        self.events.get(&entry).map_or(&[], Vec::as_slice)
    }

    /// The AI script one creature runs: its entry's rows, then the rows keyed to its own DB spawn
    /// guid (`None` for a creature that is not a DB spawn). Only the handful of spawns that carry
    /// guid rows pay for a combined copy.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::InitAI`
    /// (:150-161: the entry map, then `GetCreatureEventGuidAIMap()->find(GetDbGuid())`)
    #[must_use]
    pub fn events_for(&self, entry: u32, db_guid: Option<u32>) -> Cow<'_, [AiEvent]> {
        let by_entry = self.events(entry);
        match db_guid.and_then(|guid| self.guid_events.get(&guid)) {
            Some(by_guid) => Cow::Owned(by_entry.iter().chain(by_guid).cloned().collect()),
            None => Cow::Borrowed(by_entry),
        }
    }

    /// A store filed from raw `(creature_id, row)` pairs exactly as [`load`](Self::load) files
    /// them — the seam the loader tests drive without a database.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn from_rows(rows: Vec<(i32, AiEvent)>) -> Self {
        let (events, guid_events) = file_event_rows(rows);
        Self {
            events,
            guid_events,
            ..Self::default()
        }
    }

    /// A store holding one entry's script — the seam the map tests drive the `EventAI` tick
    /// through without a database behind [`load`](Self::load).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn for_test(entry: u32, events: Vec<AiEvent>) -> Self {
        let mut store = Self::default();
        store.events.insert(entry, events);
        store
    }

    /// A broadcast text line.
    #[must_use]
    pub fn text(&self, id: u32) -> Option<&AiText> {
        self.texts.get(&id)
    }

    /// Builds a store holding only `rows` — the seam the monster-chat tests use, so that a locale
    /// override can be exercised without a database. `broadcast_text_locale` ships 66,624 rows, but
    /// none of them are reachable from a harness that never dials Postgres.
    #[must_use]
    pub fn with_texts(rows: impl IntoIterator<Item = (u32, AiText)>) -> Self {
        Self {
            texts: rows.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The data-driven spell list `id`, if any. upstream:
    /// `MapDataContainer::GetCreatureSpellList`.
    #[must_use]
    pub fn spell_list(&self, id: u32) -> Option<&crate::spell_list::SpellList> {
        self.spell_lists.get(id)
    }

    /// The comment of `creature_spell_targeting` row `id` (empty when it has none).
    /// upstream: `CreatureSpellListTargeting::Comment`.
    #[must_use]
    pub fn spell_targeting_comment(&self, id: u32) -> &str {
        self.spell_lists.targeting_comment(id)
    }

    /// A store holding only spell list `id` — the seam the `.npc spelllist` test drives.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn for_spell_list_test(id: u32, list: crate::spell_list::SpellList) -> Self {
        Self {
            spell_lists: crate::spell_list::SpellListStore::from_lists([(id, list)]),
            ..Self::default()
        }
    }

    /// How many data-driven spell lists were loaded.
    #[must_use]
    pub fn spell_list_count(&self) -> usize {
        self.spell_lists.len()
    }

    /// The immunities for a creature `entry`'s `set_id`, or an empty slice if none are defined.
    /// upstream: `ObjectMgr::GetCreatureImmunitySet`.
    #[must_use]
    pub fn immunity_set(&self, entry: u32, set_id: u32) -> &[CreatureImmunity] {
        self.immunities
            .get(&(entry, set_id))
            .map_or(&[], Vec::as_slice)
    }

    /// The `creature_cooldowns` recast override range for `(entry, spell_id)`, if defined. upstream:
    /// `ObjectMgr::GetCreatureCooldownRange`.
    #[must_use]
    pub fn creature_cooldown(&self, entry: u32, spell_id: u32) -> Option<(u32, u32)> {
        self.spell_lists.cooldown_override(entry, spell_id)
    }

    /// How many `creature_cooldowns` overrides were loaded.
    #[must_use]
    pub fn creature_cooldown_count(&self) -> usize {
        self.spell_lists.cooldown_count()
    }

    /// How many creature entries have scripts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Whether the store is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// One spawned creature's live AI state: its phase and one timer per scripted event.
#[derive(Debug, Default)]
pub struct AiState {
    /// The current script phase (`ACTION_T_SET_PHASE`).
    pub phase: u32,
    /// Per-event scheduling, parallel to the entry's [`AiStore::events`] slice.
    pub timers: Vec<EventTimer>,
}

/// The runtime schedule of one scripted event.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventTimer {
    /// When the event next fires (timers/repeats); `None` = waiting on its trigger.
    pub next_at: Option<Instant>,
    /// One-shot events that already fired.
    pub spent: bool,
}

/// What just happened to a creature, for event matching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiTrigger {
    /// Entered combat (also re-arms the in-combat timers).
    Aggro,
    /// Left combat / reset (re-arms the out-of-combat timers).
    Reset,
    /// Spawned or respawned.
    Spawned,
    /// Died.
    Death,
    /// The periodic tick while the state advances.
    Tick,
}

impl AiState {
    /// Moves every armed schedule `by` further out, for the time the creature's AI did not run:
    /// upstream counts these down in `UpdateAI`, so they stand still while it is not called.
    pub fn postpone(&mut self, by: Duration) {
        for timer in &mut self.timers {
            if let Some(at) = &mut timer.next_at {
                *at += by;
            }
        }
    }

    /// A fresh state sized for `events`, with the out-of-combat and spawn schedules armed.
    #[must_use]
    pub fn new(events: &[AiEvent], now: Instant, rng: &mut impl Rng) -> Self {
        let mut state = Self {
            phase: 0,
            timers: vec![EventTimer::default(); events.len()],
        };
        state.arm(events, AiTrigger::Reset, now, rng);
        state
    }

    /// (Re-)arms the schedules a trigger controls: aggro arms in-combat timers, reset arms
    /// out-of-combat timers and clears one-shot combat state.
    pub fn arm(
        &mut self,
        events: &[AiEvent],
        trigger: AiTrigger,
        now: Instant,
        rng: &mut impl Rng,
    ) {
        for (event, timer) in events.iter().zip(&mut self.timers) {
            match (trigger, event.event_type) {
                // Aggro arms the in-combat timer with its initial window; HP/range checks become
                // eligible immediately. Reset does the mirror image for the OOC timer. TIMER_GENERIC
                // is armed once on spawn with the same `initialMin/Max` window and is neither
                // disarmed on aggro nor on reset (combat-timer semantics). upstream:
                // `CreatureEventAI::JustRespawned` / `Reset` timer arming.
                (AiTrigger::Aggro, event::TIMER_IN_COMBAT)
                | (AiTrigger::Reset, event::TIMER_OOC)
                | (AiTrigger::Spawned, event::TIMER_GENERIC) => {
                    timer.next_at = Some(now + range_ms(event.params[0], event.params[1], rng));
                    timer.spent = false;
                }
                // `EnterCombat` re-arms these four on their own `repeatMin`/`repeatMax` window
                // (Param3/Param4 in all four unions) rather than zeroing or disarming them, so each
                // starts its combat life on its configured cooldown. FRIENDLY_HP, FRIENDLY_IS_CC and
                // the `inCombat = 0` mode of FRIENDLY_MISSING_BUFF are `IsInCombat()`-gated in their
                // bodies, so this arming is the only thing that makes them reachable at all.
                // upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp
                // `CreatureEventAI::EnterCombat` — the shared
                // `if (i.UpdateRepeatTimer(m_creature, event.timer.repeatMin, event.timer.repeatMax))
                // i.enabled = true;` arm.
                (
                    AiTrigger::Aggro,
                    event::FRIENDLY_HP
                    | event::FRIENDLY_IS_CC
                    | event::FRIENDLY_MISSING_BUFF
                    | event::SELECT_ATTACKING_TARGET,
                ) => {
                    timer.next_at = Some(now + range_ms(event.params[2], event.params[3], rng));
                    timer.spent = false;
                }
                (
                    AiTrigger::Aggro,
                    event::HP
                    | event::MANA
                    | event::RANGE
                    | event::TARGET_HP
                    | event::TARGET_MANA
                    | event::TARGET_CASTING
                    | event::TARGET_AURA
                    | event::TARGET_MISSING_AURA
                    | event::FACING_TARGET
                    | event::SPELLHIT
                    | event::KILL
                    // TARGET_NOT_REACHABLE needs a victim + combat movement, so it is eligible only
                    // in combat; its body self-gates, so arming here (and disarming on reset) just
                    // makes it reachable at all. upstream: `EnterCombat` leaves it at the `timer = 0`
                    // `Reset` left, which is this same "due now".
                    | event::TARGET_NOT_REACHABLE,
                )
                | (
                    AiTrigger::Reset,
                    event::FRIENDLY_HP
                    | event::FRIENDLY_MISSING_BUFF
                    | event::OOC_LOS
                    // AURA/MISSING_AURA read the creature's OWN auras and carry no combat gate at
                    // all; `Reset` re-arms them (`timer = 0`) and `EnterCombat` leaves them alone,
                    // so once armed they stay eligible on both sides of the combat edge — that is
                    // the only way creature 7726's aura-driven phase machine can run mid-fight.
                    // upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CheckEvent`
                    // (`EVENT_T_AURA`/`EVENT_T_MISSING_AURA`), `Reset` and `EnterCombat`.
                    | event::MISSING_AURA
                    | event::AURA,
                ) => {
                    timer.next_at = Some(now);
                    timer.spent = false;
                }
                (
                    AiTrigger::Reset,
                    event::TIMER_IN_COMBAT
                    | event::HP
                    | event::MANA
                    | event::RANGE
                    | event::TARGET_HP
                    | event::TARGET_MANA
                    | event::TARGET_CASTING
                    | event::TARGET_AURA
                    | event::TARGET_MISSING_AURA
                    | event::FACING_TARGET
                    | event::SPELLHIT
                    | event::KILL
                    | event::FRIENDLY_IS_CC
                    | event::SELECT_ATTACKING_TARGET
                    | event::TARGET_NOT_REACHABLE,
                )
                | (AiTrigger::Aggro, event::OOC_LOS) => {
                    timer.next_at = None;
                    timer.spent = false;
                }
                // Every other row — the hook-driven ones (`EVADE`, `REACHED_HOME`,
                // `RECEIVE_AI_EVENT`, `SUMMONED_UNIT`, `SPELLHIT_TARGET`, …) — is re-enabled and
                // due at once; only the combat timers, `TIMER_GENERIC` and `AGGRO` are left alone.
                // upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp
                // `CreatureEventAI::Reset` (`default: i.enabled = true; i.timer = 0;`).
                (AiTrigger::Reset, kind)
                    if kind != event::TIMER_GENERIC && kind != event::AGGRO =>
                {
                    timer.next_at = None;
                    timer.spent = false;
                }
                _ => {}
            }
        }
    }

    /// `ResetEvent`: a timer-based event restarts its repeat timer, and a one-shot of a type that
    /// can repeat is disabled until the next `Reset`. `SPAWNED`, `DEATH`, `AGGRO`, `EVADE` and
    /// `REACHED_HOME` are never disabled this way: they happen once per spawn, per fight or per
    /// evade by their nature, so they fire on every occurrence whatever their flags.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::ResetEvent`
    /// (:575-587), `IsRepeatableEvent` (:194-207), `IsTimerBasedEvent` (:209-243)
    pub fn fired(&mut self, index: usize, event: &AiEvent, now: Instant, rng: &mut impl Rng) {
        let Some(timer) = self.timers.get_mut(index) else {
            return;
        };
        timer.next_at = is_timer_based(event.event_type).then(|| {
            // Most events lay out their repeat window in `Param3/Param4`. Two families are the
            // exception: `kill { RepeatMin, RepeatMax, PlayerOnly }` and `target_casting
            // { RepeatMin, RepeatMax }` put it FIRST, and the summoned family
            // `{ CreatureId, RepeatMin, RepeatMax }` puts it in `Param2/Param3`.
            // upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `GetRepeatTimers`.
            let (min, max) = match event.event_type {
                event::SUMMONED_UNIT | event::SUMMONED_JUST_DIED => {
                    (event.params[1], event.params[2])
                }
                event::KILL | event::TARGET_CASTING => (event.params[0], event.params[1]),
                _ => (event.params[2], event.params[3]),
            };
            now + range_ms(min, max, rng)
        });
        if is_repeatable_type(event.event_type) && event.flags & EFLAG_REPEATABLE == 0 {
            timer.spent = true;
        }
    }
}

/// `IsTimerBasedEvent`: the event types whose `ResetEvent` restarts a repeat timer. upstream:
/// classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::IsTimerBasedEvent`
/// (`EVENT_T_ENERGY` = 31 and `EVENT_T_SUMMONED_JUST_DESPAWN` = 26 included).
const fn is_timer_based(event_type: u8) -> bool {
    matches!(
        event_type,
        event::TIMER_IN_COMBAT
            | event::TIMER_OOC
            | event::TIMER_GENERIC
            | event::HP
            | event::MANA
            | event::KILL
            | event::SPELLHIT
            | event::RANGE
            | event::OOC_LOS
            | event::TARGET_HP
            | event::TARGET_CASTING
            | event::FRIENDLY_HP
            | event::FRIENDLY_IS_CC
            | event::FRIENDLY_MISSING_BUFF
            | event::SUMMONED_UNIT
            | event::SUMMONED_JUST_DIED
            | 26
            | event::TARGET_MANA
            | event::AURA
            | event::TARGET_AURA
            | event::MISSING_AURA
            | event::TARGET_MISSING_AURA
            | 31
            | event::SELECT_ATTACKING_TARGET
            | event::FACING_TARGET
            | event::SPELLHIT_TARGET
    )
}

/// `IsRepeatableEvent`: whether a one-shot of this type is disabled after it fires. upstream:
/// classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::IsRepeatableEvent`.
const fn is_repeatable_type(event_type: u8) -> bool {
    !matches!(
        event_type,
        event::SPAWNED | event::DEATH | event::AGGRO | event::EVADE | event::REACHED_HOME
    )
}

/// Files `creature_ai_scripts` rows: a positive `creature_id` is a creature entry, a negative one
/// the DB guid of a single spawn. A row flagged `EFLAG_DEBUG_ONLY` is dropped, as a release core's
/// `InitAI` skips it.
///
/// upstream: classic/src/game/AI/EventAI/CreatureEventAIMgr.cpp
/// `CreatureEventAIMgr::LoadCreatureEventAI_Scripts` (:231-254, `creature_guid = -keyField`;
/// :1074-1077 the guid container), classic/src/game/AI/EventAI/CreatureEventAI.cpp `InitAI`
/// (:112-115, `#ifndef MANGOS_DEBUG … EFLAG_DEBUG_ONLY`)
fn file_event_rows(rows: Vec<(i32, AiEvent)>) -> (AiEventMap, AiEventMap) {
    let mut by_entry = AiEventMap::default();
    let mut by_guid = AiEventMap::default();
    for (key, row) in rows {
        if row.flags & EFLAG_DEBUG_ONLY != 0 {
            continue;
        }
        let map = if key < 0 { &mut by_guid } else { &mut by_entry };
        map.entry(key.unsigned_abs()).or_default().push(row);
    }
    (by_entry, by_guid)
}

/// A random duration in `[min, max]` milliseconds (clamped sane).
fn range_ms(min: i32, max: i32, rng: &mut impl Rng) -> Duration {
    let min = min.max(0).unsigned_abs();
    let max = max.max(0).unsigned_abs().max(min);
    Duration::from_millis(u64::from(rng.random_range(min..=max)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer_event(flags: u32) -> AiEvent {
        AiEvent {
            event_type: event::TIMER_IN_COMBAT,
            inverse_phase_mask: 0,
            chance: 100,
            flags,
            params: [1000, 1000, 2000, 2000, 0, 0],
            actions: [AiAction::default(); 3],
        }
    }

    #[test]
    fn aggro_arms_combat_timers_and_reset_disarms_them() {
        // Arrange
        let events = vec![timer_event(EFLAG_REPEATABLE)];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);

        // Act
        state.arm(&events, AiTrigger::Aggro, now, &mut rng);
        let armed = state.timers.first().and_then(|t| t.next_at);
        state.arm(&events, AiTrigger::Reset, now, &mut rng);

        // Assert
        assert_eq!(armed, Some(now + Duration::from_secs(1)));
        assert_eq!(
            state.timers.first().and_then(|t| t.next_at),
            None,
            "reset disarms combat timers"
        );
    }

    #[test]
    fn generic_timer_arms_on_spawn_and_survives_reset() {
        // Arrange: a TIMER_GENERIC event with a fixed 1 s initial window.
        let mut event = timer_event(EFLAG_REPEATABLE);
        event.event_type = event::TIMER_GENERIC;
        let events = vec![event];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState {
            phase: 0,
            timers: vec![EventTimer::default()],
        };

        // Act: the spawn trigger arms it; a later reset must not disarm it (combat-timer semantics).
        state.arm(&events, AiTrigger::Spawned, now, &mut rng);
        let armed = state.timers.first().and_then(|t| t.next_at);
        state.arm(&events, AiTrigger::Reset, now, &mut rng);

        // Assert
        assert_eq!(
            armed,
            Some(now + Duration::from_secs(1)),
            "spawn arms the initial window"
        );
        assert_eq!(
            state.timers.first().and_then(|t| t.next_at),
            armed,
            "reset leaves a generic timer running"
        );
    }

    #[test]
    fn one_shot_events_spend_and_repeatable_reschedule() {
        // Arrange
        let repeatable = timer_event(EFLAG_REPEATABLE);
        let one_shot = timer_event(0);
        let events = vec![repeatable.clone(), one_shot.clone()];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);

        // Act
        state.fired(0, &repeatable, now, &mut rng);
        state.fired(1, &one_shot, now, &mut rng);

        // Assert
        assert_eq!(
            state.timers.first().and_then(|t| t.next_at),
            Some(now + Duration::from_secs(2))
        );
        assert!(
            state.timers.get(1).is_some_and(|t| t.spent),
            "non-repeatable events fire once"
        );
    }

    /// `IsRepeatableEvent` is false for `EVADE` and `REACHED_HOME`, so `ResetEvent` never disables
    /// either even without `EFLAG_REPEATABLE`: every evade fires them again. Neither is
    /// timer-based, so firing leaves no repeat timer behind.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `IsRepeatableEvent` (:194-207),
    /// `ResetEvent` (:575-587)
    #[test]
    fn evade_and_reached_home_one_shots_are_never_spent() {
        // Arrange: the 118 live EVADE and 24 REACHED_HOME rows all carry flags 0.
        let mut evade = timer_event(0);
        evade.event_type = event::EVADE;
        evade.params = [0; 6];
        let mut home = evade.clone();
        home.event_type = event::REACHED_HOME;
        let events = vec![evade.clone(), home.clone()];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);

        // Act
        state.fired(0, &evade, now, &mut rng);
        state.fired(1, &home, now, &mut rng);

        // Assert
        for timer in &state.timers {
            assert!(!timer.spent, "EVADE / REACHED_HOME stay enabled");
            assert_eq!(timer.next_at, None, "and carry no repeat timer");
        }
    }

    /// `CreatureEventAI::Reset` re-enables every event outside the combat timers and `AGGRO`
    /// (`default: i.enabled = true; i.timer = 0;`), so a one-shot `RECEIVE_AI_EVENT` or
    /// `SUMMONED_UNIT` row is live again after the creature resets.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::Reset`
    /// (:1425-1460)
    #[test]
    fn reset_re_enables_spent_hook_events() {
        // Arrange
        let mut receive = timer_event(0);
        receive.event_type = event::RECEIVE_AI_EVENT;
        receive.params = [5, 0, 0, 0, 0, 0];
        let mut summoned = timer_event(0);
        summoned.event_type = event::SUMMONED_UNIT;
        summoned.params = [1234, 0, 0, 0, 0, 0];
        let events = vec![receive.clone(), summoned.clone()];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);
        state.fired(0, &receive, now, &mut rng);
        state.fired(1, &summoned, now, &mut rng);
        assert!(state.timers.iter().all(|t| t.spent), "one-shots spend");

        // Act
        state.arm(&events, AiTrigger::Reset, now, &mut rng);

        // Assert
        for timer in &state.timers {
            assert!(!timer.spent, "Reset re-enables the one-shot");
            assert!(
                timer.next_at.is_none_or(|at| at <= now),
                "and it is due at once (timer = 0)"
            );
        }
    }

    /// A negative `creature_id` keys a row to one spawn's DB guid, appended after its entry's
    /// rows (General Rajaxx guid 155940, row 1534108); a row flagged `EFLAG_DEBUG_ONLY` never
    /// loads in a release core.
    ///
    /// upstream: CreatureEventAIMgr.cpp (:231-254), CreatureEventAI.cpp `InitAI` (:112-161)
    #[test]
    fn guid_keyed_rows_run_on_their_spawn_and_debug_rows_are_dropped() {
        // Arrange
        let mut entry_row = timer_event(0);
        entry_row.params[0] = 1;
        let mut guid_row = timer_event(0);
        guid_row.params[0] = 2;
        let mut debug_row = timer_event(EFLAG_DEBUG_ONLY);
        debug_row.params[0] = 3;
        let store = AiStore::from_rows(vec![
            (15341, entry_row),
            (-155_940, guid_row),
            (15341, debug_row),
        ]);

        // Act
        let spawn: Vec<i32> = store
            .events_for(15341, Some(155_940))
            .iter()
            .map(|event| event.params[0])
            .collect();
        let other: Vec<i32> = store
            .events_for(15341, Some(155_941))
            .iter()
            .map(|event| event.params[0])
            .collect();

        // Assert
        assert_eq!(spawn, vec![1, 2], "entry rows, then the spawn's own rows");
        assert_eq!(
            other,
            vec![1],
            "another spawn of the entry runs only the entry rows"
        );
        assert!(
            store.events(155_940).is_empty(),
            "a guid row is never filed as an entry"
        );
    }

    #[test]
    fn kill_and_target_casting_repeat_from_the_first_two_params() {
        // Both unions put their repeat window FIRST — `kill { repeatMin, repeatMax, playerOnly }`
        // and `target_casting { repeatMin, repeatMax }` — so the generic Param3/Param4 window reads
        // `playerOnly`/nothing and re-arms the row to ~0 ms.
        // Real live rows: KILL `[5000, 5000, 1, 0]` (5 rows) and TARGET_CASTING `[30000, 30000, 0, 0]`.
        let mut kill = timer_event(EFLAG_REPEATABLE);
        kill.event_type = event::KILL;
        kill.params = [5000, 5000, 1, 0, 0, 0];
        let mut casting = timer_event(EFLAG_REPEATABLE);
        casting.event_type = event::TARGET_CASTING;
        casting.params = [30000, 30000, 0, 0, 0, 0];
        let events = vec![kill.clone(), casting.clone()];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);

        // Act
        state.fired(0, &kill, now, &mut rng);
        state.fired(1, &casting, now, &mut rng);

        // Assert
        assert_eq!(
            state.timers.first().and_then(|t| t.next_at),
            Some(now + Duration::from_secs(5)),
            "KILL repeats on RepeatMin/RepeatMax, not on playerOnly"
        );
        assert_eq!(
            state.timers.get(1).and_then(|t| t.next_at),
            Some(now + Duration::from_secs(30)),
            "TARGET_CASTING repeats on RepeatMin/RepeatMax"
        );
    }

    /// `EnterCombat` re-arms `EVENT_T_FRIENDLY_HP`, `EVENT_T_FRIENDLY_IS_CC`,
    /// `EVENT_T_FRIENDLY_MISSING_BUFF` and `EVENT_T_SELECT_ATTACKING_TARGET` with
    /// `UpdateRepeatTimer(repeatMin, repeatMax)` — Param3/Param4 for all four unions — so each
    /// starts its combat life on its own configured cooldown. It does NOT disarm them (the port
    /// used to, which killed all 185 live `FRIENDLY_HP` rows and all 34 `FRIENDLY_MISSING_BUFF`
    /// rows outright, since both check `IsInCombat()`), and it does not zero them either.
    ///
    /// Params are real live rows: `FRIENDLY_HP` from creature 430, `FRIENDLY_MISSING_BUFF` from
    /// 7608, `SELECT_ATTACKING_TARGET` from 14720 (the only row of its type). The one windowed
    /// `FRIENDLY_IS_CC` row (14825) is `30000..35000`; it is pinned here at a fixed 30 s so the
    /// assertion does not ride the roll.
    ///
    /// upstream: classic/src/game/AI/EventAI/CreatureEventAI.cpp `CreatureEventAI::EnterCombat`
    /// (:1613-1618)
    #[test]
    fn aggro_rearms_the_four_friendly_and_target_select_events_on_their_repeat_window() {
        // Arrange
        let windowed = |event_type: u8, params: [i32; 6]| AiEvent {
            event_type,
            inverse_phase_mask: 0,
            chance: 100,
            flags: EFLAG_REPEATABLE,
            params,
            actions: [AiAction::default(); 3],
        };
        let events = vec![
            windowed(event::FRIENDLY_HP, [550, 30, 35800, 35800, 0, 0]),
            windowed(event::FRIENDLY_IS_CC, [1, 15, 30000, 30000, 0, 0]),
            windowed(
                event::FRIENDLY_MISSING_BUFF,
                [11974, 40, 30000, 30000, 0, 0],
            ),
            windowed(event::SELECT_ATTACKING_TARGET, [8, 25, 25000, 25000, 0, 0]),
        ];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);

        // Act
        state.arm(&events, AiTrigger::Aggro, now, &mut rng);

        // Assert
        let armed: Vec<Option<Instant>> = state.timers.iter().map(|t| t.next_at).collect();
        assert_eq!(
            armed,
            vec![
                Some(now + Duration::from_millis(35800)),
                Some(now + Duration::from_secs(30)),
                Some(now + Duration::from_secs(30)),
                Some(now + Duration::from_secs(25)),
            ],
            "each starts combat on its own repeat window — neither disarmed nor zeroed"
        );
        assert!(
            state.timers.iter().all(|t| !t.spent),
            "re-arming clears any one-shot spend from the previous fight"
        );
    }

    #[test]
    fn own_aura_events_stay_armed_through_combat() {
        // `EVENT_T_AURA`/`EVENT_T_MISSING_AURA` check the creature's own auras with no combat gate,
        // and `EnterCombat` does not touch them — so combat must not disarm them. Creature 7726's
        // phase machine (MISSING_AURA 19030 → phase 1, AURA 19030 → phase 2) runs entirely on this.
        let mut aura = timer_event(EFLAG_REPEATABLE);
        aura.event_type = event::AURA;
        aura.params = [19030, 1, 0, 0, 0, 0];
        let mut missing = timer_event(EFLAG_REPEATABLE);
        missing.event_type = event::MISSING_AURA;
        missing.params = [19030, 1, 0, 0, 0, 0];
        let events = vec![aura, missing];
        let now = Instant::now();
        let mut rng = rand::rng();
        let mut state = AiState::new(&events, now, &mut rng);

        // Act
        state.arm(&events, AiTrigger::Aggro, now, &mut rng);

        // Assert
        assert_eq!(
            state.timers.first().and_then(|t| t.next_at),
            Some(now),
            "AURA stays eligible in combat"
        );
        assert_eq!(
            state.timers.get(1).and_then(|t| t.next_at),
            Some(now),
            "MISSING_AURA stays eligible in combat"
        );
    }

    #[test]
    fn mechanic_immune_mask_decodes_the_real_boss_masks() {
        // The stock 1.12 `creature_template.mechanicimmunemask` values, which the port previously
        // never loaded at all — so bosses could be snared, rooted, stunned and feared.
        const RAGNAROS: u32 = 11502;
        const ONYXIA: u32 = 10184;
        const BOAR: u32 = 2809;
        const MECHANIC_ROOT: u32 = 7;
        const MECHANIC_SNARE: u32 = 11;
        const MECHANIC_STUN: u32 = 12;
        let mut mechanic_immune_mask = HashMap::new();
        mechanic_immune_mask.insert(RAGNAROS, 116_096_950_u64);
        mechanic_immune_mask.insert(ONYXIA, 650_854_234_u64);
        let store = AiStore {
            mechanic_immune_mask,
            ..Default::default()
        };

        // Hamstring's snare and Frost Nova's root are exactly what these masks block.
        assert!(store.mechanic_immune(RAGNAROS, MECHANIC_SNARE), "Hamstring");
        assert!(store.mechanic_immune(RAGNAROS, MECHANIC_STUN));
        assert!(store.mechanic_immune(ONYXIA, MECHANIC_ROOT), "Frost Nova");
        // A creature with no mask is immune to nothing, and mechanic 0 ("none") never matches.
        assert!(!store.mechanic_immune(BOAR, MECHANIC_SNARE));
        assert!(
            !store.mechanic_immune(RAGNAROS, 0),
            "mechanic 0 must not index bit -1"
        );
    }

    #[test]
    fn immunity_set_returns_only_the_matching_entry_and_set() {
        // Arrange
        let mut immunities: HashMap<(u32, u32), Vec<CreatureImmunity>> = HashMap::new();
        immunities.insert(
            (642, 0),
            vec![
                CreatureImmunity {
                    kind: immunity::EFFECT,
                    value: 114,
                },
                CreatureImmunity {
                    kind: immunity::STATE,
                    value: 11,
                },
            ],
        );
        immunities.insert(
            (642, 1),
            vec![CreatureImmunity {
                kind: immunity::DISPEL,
                value: 4,
            }],
        );
        let store = AiStore {
            immunities,
            ..Default::default()
        };

        // Act
        let set0 = store.immunity_set(642, 0);
        let set1 = store.immunity_set(642, 1);
        let missing = store.immunity_set(999, 0);

        // Assert
        assert_eq!(set0.len(), 2, "set 0 carries both immunities");
        assert_eq!(set1.len(), 1, "a different set is independent");
        assert_eq!(set1.first().map(|imm| imm.kind), Some(immunity::DISPEL));
        assert!(missing.is_empty(), "an undefined entry has no immunities");
    }
}
