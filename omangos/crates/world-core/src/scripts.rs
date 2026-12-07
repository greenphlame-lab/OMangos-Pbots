//! Native `ScriptDevAI` bindings: the hook trait the `content` crate implements, the
//! name → constructor registry the binary wires in at startup, and the `script_texts`
//! store behind `DoScriptText`.
//!
//! upstream: classic/src/game/AI/ScriptDevAI (`sc_creature.h` `ScriptedAI`, the
//! `Script::RegisterSelf` name table, `sc_common.h` `DoScriptText`).

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use shared::ObjectGuid;
use sqlx::PgPool;

use crate::entities::Position;

use crate::world::{EscortStart, EventCtx, GoSpawnCtx, ScriptCtx};

/// A scripted point move reached its destination (the `move_type` an
/// [`on_movement_inform`](CreatureScript::on_movement_inform) sees for a
/// [`move_to_point`](ScriptCtx::move_to_point) leg).
/// upstream: `MovementGeneratorType::POINT_MOTION_TYPE`.
pub const POINT_MOTION_TYPE: u32 = 11;

/// The custom AI event a core spell effect sends a native script's
/// [`on_notify`](CreatureScript::on_notify) — the code a script listens for when the ENGINE, not
/// another script, signals it (Emberseer Growing (16049) telling Pyroguard Emberseer he grew a stack).
/// upstream: classic/src/game/AI/BaseAI/AIDefines.h `AIEventType::AI_EVENT_CUSTOM_A`.
pub const AI_EVENT_CUSTOM_A: u32 = 1000;

/// A scripted waypoint walk reached its final point (the `move_type` an
/// [`on_movement_inform`](CreatureScript::on_movement_inform) sees for a
/// [`walk_waypoints`](ScriptCtx::walk_waypoints) leg).
/// upstream: `MovementGeneratorType::WAYPOINT_MOTION_TYPE`.
pub const WAYPOINT_MOTION_TYPE: u32 = 2;

/// An evading creature reached its home (leash) anchor: an internal `move_arrivals` move-type that
/// fires the `REACHED_HOME` AI event when the run-home leg finishes (rather than `on_movement_inform`),
/// so the event lands on arrival instead of the instant the evade began.
/// upstream: `MovementGeneratorType::HOME_MOTION_TYPE` (12) → `HomeMovementGenerator::Finalize`'s
/// `JustReachedHome`.
pub const HOME_MOTION_TYPE: u32 = 12;

/// A `MovementType` 3 flyer reached one of its path nodes (the `move_type` an
/// [`on_movement_inform`](CreatureScript::on_movement_inform) sees for a `PATH_MOTION_TYPE` mover —
/// upstream passes `GetMovementGeneratorType()`, which is 3 for that generator, NOT
/// [`WAYPOINT_MOTION_TYPE`]).
/// upstream: `MovementGeneratorType::PATH_MOTION_TYPE` →
/// `AbstractPathMovementGenerator::MovementInform`.
pub const PATH_MOTION_TYPE: u32 = 3;

/// A gameobject's loot/use lifecycle state, the `_state` an
/// [`on_loot_state_change`](MapScript::on_loot_state_change) hook reports.
/// upstream: `LootState` (GameObjectDefines.h).
pub mod go_loot_state {
    /// Not yet usable (recharging trap, fishing node before it arms, despawned chest).
    /// upstream: `GO_NOT_READY`.
    pub const NOT_READY: u8 = 0;
    /// Ready to be used/looted. upstream: `GO_READY`.
    pub const READY: u8 = 1;
    /// In use (a chest being looted, a triggered trap). upstream: `GO_ACTIVATED`.
    pub const ACTIVATED: u8 = 2;
    /// Just finished (emptied chest, sprung trap) and about to recharge/despawn.
    /// upstream: `GO_JUST_DEACTIVATED`.
    pub const JUST_DEACTIVATED: u8 = 3;
}

/// A point in another spell's resolution pipeline that a scripted aura plugs into — the aura is
/// keyed not by its own spell id but by the *location* it modifies, so the engine can consult every
/// holder's location-auras when it reaches that step. The aura registers itself at a location in its
/// [`AuraScript::scripted_locations`] and the engine maintains a per-unit registry (see
/// `MapState::scripted_location_auras`).
///
/// upstream: `ScriptLocation` (`SCRIPT_LOCATION_*`), the targets of
/// `Unit::RegisterScriptedLocationAura` / `GetScriptedLocationAuras`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScriptLocation {
    /// The aura modifies the spell-crit chance of the *holder's own outgoing* spells — consulted
    /// for the caster at the crit roll (Shatter adding crit% versus a frozen victim). upstream:
    /// `SCRIPT_LOCATION_CRIT_CHANCE`.
    CritChance,
    /// The aura modifies *incoming* heals on the holder — consulted for the heal target at the
    /// healing-bonus step (Blessing of Light's benefit, Healing Way's multiplier). upstream:
    /// `SCRIPT_LOCATION_SPELL_HEALING_TAKEN`.
    SpellHealingTaken,
    /// The aura modifies the *outgoing* spell damage of the holder's own casts — consulted for the
    /// caster at the damage-done bonus step, gated (`isAffectedOnSpell`) to the spells it affects, so
    /// a buff can add a flat +spell-damage benefit (the Increased Spell Damage dummy). The script
    /// reuses [`AuraScript::calc_damage`] (the `OnDamageCalculate` hook), adjusting the advertised
    /// benefit / total multiplier. upstream: `SCRIPT_LOCATION_SPELL_DAMAGE_DONE`.
    SpellDamageDone,
    /// The aura modifies the *outgoing* healing of the holder's own casts — the heal counterpart of
    /// [`SpellDamageDone`](Self::SpellDamageDone), consulted for the caster at the healing-done bonus
    /// step (the Increased Healing Done dummy). Reuses [`AuraScript::calc_damage`]. upstream:
    /// `SCRIPT_LOCATION_SPELL_HEALING_DONE`.
    SpellHealingDone,
}

/// The icon the client draws beside a gossip row.
///
/// upstream: `GossipOptionIcon` (classic/src/game/Entities/GossipDef.h) [`GOSSIP_ICON_*`]
pub mod gossip_icon {
    /// White chat bubble. upstream: `GOSSIP_ICON_CHAT`.
    pub const CHAT: u8 = 0;
    /// Brown bag — a row that opens the vendor window. upstream: `GOSSIP_ICON_VENDOR`.
    pub const VENDOR: u8 = 1;
    /// Flight. upstream: `GOSSIP_ICON_TAXI`.
    pub const TAXI: u8 = 2;
    /// Book — a row that opens the trainer window. upstream: `GOSSIP_ICON_TRAINER`.
    pub const TRAINER: u8 = 3;
    /// Interaction wheel. upstream: `GOSSIP_ICON_INTERACT_1`.
    pub const INTERACT_1: u8 = 4;
    /// Interaction wheel. upstream: `GOSSIP_ICON_INTERACT_2`.
    pub const INTERACT_2: u8 = 5;
    /// Brown bag with a yellow dot. upstream: `GOSSIP_ICON_MONEY_BAG`.
    pub const MONEY_BAG: u8 = 6;
    /// White chat bubble with black dots. upstream: `GOSSIP_ICON_TALK`.
    pub const TALK: u8 = 7;
    /// Tabard. upstream: `GOSSIP_ICON_TABARD`.
    pub const TABARD: u8 = 8;
    /// Two swords. upstream: `GOSSIP_ICON_BATTLE`.
    pub const BATTLE: u8 = 9;
    /// Yellow dot. upstream: `GOSSIP_ICON_DOT`.
    pub const DOT: u8 = 10;
}

/// The `sender` half of a gossip row's routing pair — which menu the row belongs to, echoed back
/// to [`CreatureScript::on_gossip_select`] so a script that reuses action ids across pages can tell
/// them apart.
///
/// upstream: `sc_gossip.h` [`GOSSIP_SENDER_*`]
pub mod gossip_sender {
    /// The script's main menu. upstream: `GOSSIP_SENDER_MAIN`.
    pub const MAIN: u32 = 1;
    /// The innkeeper information sub-menu. upstream: `GOSSIP_SENDER_INN_INFO`.
    pub const INN_INFO: u32 = 2;
    /// A generic information sub-menu. upstream: `GOSSIP_SENDER_INFO`.
    pub const INFO: u32 = 3;
    /// The profession-trainer directions sub-menu. upstream: `GOSSIP_SENDER_SEC_PROFTRAIN`.
    pub const SEC_PROFTRAIN: u32 = 4;
    /// The class-trainer directions sub-menu. upstream: `GOSSIP_SENDER_SEC_CLASSTRAIN`.
    pub const SEC_CLASSTRAIN: u32 = 5;
    /// The battlemaster directions sub-menu. upstream: `GOSSIP_SENDER_SEC_BATTLEINFO`.
    pub const SEC_BATTLEINFO: u32 = 6;
    /// The bank directions sub-menu. upstream: `GOSSIP_SENDER_SEC_BANK`.
    pub const SEC_BANK: u32 = 7;
    /// The inn directions sub-menu. upstream: `GOSSIP_SENDER_SEC_INN`.
    pub const SEC_INN: u32 = 8;
    /// The mailbox directions sub-menu. upstream: `GOSSIP_SENDER_SEC_MAILBOX`.
    pub const SEC_MAILBOX: u32 = 9;
    /// The stable-master directions sub-menu. upstream: `GOSSIP_SENDER_SEC_STABLEMASTER`.
    pub const SEC_STABLEMASTER: u32 = 10;
}

/// The `action` half of a gossip row's routing pair — what the row *does*, echoed back to
/// [`CreatureScript::on_gossip_select`]. The low ids are the fixed services; script dialogue rows
/// number themselves from [`INFO_DEF`](gossip_action::INFO_DEF).
///
/// This is the id the select handler must branch on, never the row's position on the wire: a menu
/// whose rows are individually conditional (Andorov's "lead us to battle" and "let me browse your
/// goods") shifts every later row's index the moment an earlier one is withheld, while its action
/// stays put.
///
/// upstream: `sc_gossip.h` [`GOSSIP_ACTION_*`]
pub mod gossip_action {
    /// Open the vendor window. upstream: `GOSSIP_ACTION_TRADE`.
    pub const TRADE: u32 = 1;
    /// Open the trainer window. upstream: `GOSSIP_ACTION_TRAIN`.
    pub const TRAIN: u32 = 2;
    /// Open the flight map. upstream: `GOSSIP_ACTION_TAXI`.
    pub const TAXI: u32 = 3;
    /// Guild services. upstream: `GOSSIP_ACTION_GUILD`.
    pub const GUILD: u32 = 4;
    /// Battlemaster services. upstream: `GOSSIP_ACTION_BATTLE`.
    pub const BATTLE: u32 = 5;
    /// Open the bank. upstream: `GOSSIP_ACTION_BANK`.
    pub const BANK: u32 = 6;
    /// Bind at the inn. upstream: `GOSSIP_ACTION_INN`.
    pub const INN: u32 = 7;
    /// Spirit-healer resurrection. upstream: `GOSSIP_ACTION_HEAL`.
    pub const HEAL: u32 = 8;
    /// Tabard designer. upstream: `GOSSIP_ACTION_TABARD`.
    pub const TABARD: u32 = 9;
    /// Open the auction house. upstream: `GOSSIP_ACTION_AUCTION`.
    pub const AUCTION: u32 = 10;
    /// Innkeeper information. upstream: `GOSSIP_ACTION_INN_INFO`.
    pub const INN_INFO: u32 = 11;
    /// Unlearn. upstream: `GOSSIP_ACTION_UNLEARN`.
    pub const UNLEARN: u32 = 12;
    /// The base a script's own dialogue rows count up from (`INFO_DEF + 1`, `+ 2`, …).
    /// upstream: `GOSSIP_ACTION_INFO_DEF`.
    pub const INFO_DEF: u32 = 1000;
}

/// One row of a script-built gossip menu whose text is named by a **`gossip_texts` id**, resolved
/// against the viewing player's locale at send time.
///
/// This is the faithful form and the one to reach for: the script names the row, the string is the
/// content database's business, and the wording can never silently drift from `gossip_texts`
/// because there is no second copy of it to drift.
///
/// upstream: `ADD_GOSSIP_ITEM_ID(icon, textId, sender, action)`
/// (`classic/src/game/AI/ScriptDevAI/include/sc_gossip.h:137`) → `GossipMenu::AddMenuItem`
#[derive(Debug, Clone, Copy)]
pub struct GossipRowId {
    /// The [`gossip_icon`] drawn beside the row.
    pub icon: u8,
    /// The negative `gossip_texts.entry` naming the row's text.
    pub text_id: i32,
    /// The [`gossip_sender`] echoed back on select.
    pub sender: u32,
    /// The [`gossip_action`] echoed back on select.
    pub action: u32,
}

impl GossipRowId {
    /// A row, in upstream's argument order. upstream: `ADD_GOSSIP_ITEM_ID(icon, textId, sender, action)`.
    #[must_use]
    pub const fn new(icon: u8, text_id: i32, sender: u32, action: u32) -> Self {
        GossipRowId {
            icon,
            text_id,
            sender,
            action,
        }
    }
}

/// One row of a script-built gossip menu whose text is a literal, for the rows upstream itself
/// hardcodes (`ADD_GOSSIP_ITEM` takes a `char const*`, not an id, so no `gossip_texts` row exists
/// to name). Prefer [`GossipRowId`] wherever upstream uses an id.
///
/// upstream: `ADD_GOSSIP_ITEM(icon, text, sender, action)`
/// (`classic/src/game/AI/ScriptDevAI/include/sc_gossip.h:136`) → `GossipMenu::AddMenuItem`
#[derive(Debug, Clone, Copy)]
pub struct GossipRow<'a> {
    /// The [`gossip_icon`] drawn beside the row.
    pub icon: u8,
    /// The row's text, as upstream hardcodes it.
    pub text: &'a str,
    /// The [`gossip_sender`] echoed back on select.
    pub sender: u32,
    /// The [`gossip_action`] echoed back on select.
    pub action: u32,
}

impl<'a> GossipRow<'a> {
    /// A row, in upstream's argument order. upstream: `ADD_GOSSIP_ITEM(icon, text, sender, action)`.
    #[must_use]
    pub const fn new(icon: u8, text: &'a str, sender: u32, action: u32) -> Self {
        GossipRow {
            icon,
            text,
            sender,
            action,
        }
    }
}

/// One scripted creature's AI hooks. Defaults are no-ops, like the C++ virtuals — a
/// script overrides only what it reacts to.
///
/// upstream: `ScriptedAI` (`ScriptDevAI`) over `UnitAI` (`BaseAI`).
pub trait CreatureScript: Send + Sync {
    /// The creature's AI is being built for this life — the C++ AI **constructor**. Runs once per
    /// spawn, BEFORE the engine seeds the creature's caster-AI sets from its spell list and its
    /// `creature_ai_scripts` rows, and before [`reset`](Self::reset).
    ///
    /// That position is load-bearing, not incidental: `Creature::AIM_Initialize` builds the AI,
    /// *then* calls `SpellListChanged()`, which CLEARS the main-spell set before refilling it from
    /// the spell list. So a main spell registered here is wiped unless the creature's spell list
    /// puts it back — which is exactly what happens to Archmage Arugal's and High Inquisitor
    /// Whitemane's, neither of whom has a spell list in 1.12 data. The stance
    /// ([`ScriptCtx::set_ranged_mode`](crate::world::ScriptCtx::set_ranged_mode)) is not cleared and
    /// does survive. Anything a script wants to keep belongs in
    /// [`just_respawned`](Self::just_respawned) instead.
    ///
    /// upstream: the `ScriptDevAI` AI constructor, run from `FactorySelector::selectAI`.
    fn on_ai_init(&mut self, _ctx: &mut ScriptCtx<'_>) {}
    /// Combat ended or the creature (re)spawned. upstream: `Reset`.
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {}
    /// The creature entered the world alive — a first spawn or a respawn, but NEVER a combat
    /// reset. Fires immediately after the spawn's [`reset`](Self::reset), which is the order
    /// `CreatureAI::JustRespawned`'s `ResetAllTimers(); Reset();` gives an override that calls its
    /// base first. Use it for the once-per-life setup a script must not redo on every wipe — the
    /// guards derive their casting distance from their spell list here. upstream: `JustRespawned`.
    fn just_respawned(&mut self, _ctx: &mut ScriptCtx<'_>) {}
    /// Combat opened against `who`. upstream: `Aggro`.
    fn aggro(&mut self, _ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {}
    /// The creature died to `killer`. upstream: `JustDied`.
    fn just_died(&mut self, _ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {}
    /// A killing blow was prevented (death prevention clamped the creature to 1 HP), letting the
    /// script stage a feign-death / surrender instead of dying. Fires each time death is prevented;
    /// the script guards re-entry via its own phase. upstream: `UnitAI::JustPreventedDeath`.
    fn just_prevented_death(&mut self, _ctx: &mut ScriptCtx<'_>) {}
    /// The creature left combat and is resetting (leashed home / wiped the raid) — the script cleans
    /// up what the fight created, e.g. despawning its summoned adds. Fires before [`reset`](Self::reset)
    /// so cleanup can read fight state. upstream: `EnterEvadeMode`.
    fn on_evade(&mut self, _ctx: &mut ScriptCtx<'_>) {}
    /// The creature is about to evade: return `true` to take the evade over entirely — the engine
    /// then runs none of its own evade (no aura sweep, no run home, no `on_evade` / `reset`), and the
    /// script does what its `EnterEvadeMode` override does instead. The default `false` keeps the
    /// engine's evade. Not consulted for an evade the creature's own hook is running (the script is
    /// checked out). upstream: a `ScriptDevAI` `EnterEvadeMode()` override that does not chain to the
    /// base (the Disciple of Naralex keeping his channel at the banish circle).
    fn evade_override(&mut self, _ctx: &mut ScriptCtx<'_>) -> bool {
        false
    }
    /// An evading creature finished its run back to its leash anchor. Unlike
    /// [`on_evade`](Self::on_evade), this fires on arrival, after addon auras have been restored.
    /// upstream: `JustReachedHome`.
    fn just_reached_home(&mut self, _ctx: &mut ScriptCtx<'_>) {}
    /// The script's own leash: whether this creature, fighting at `(x, y, z)` and spawned at
    /// `respawn`, has been dragged out of its room and must evade. `None` (the default) installs no
    /// check, leaving the creature to its template leash; `Some(_)` REPLACES that template leash, as
    /// upstream's check does. Evaluated on every map, dungeons included, while the creature is in
    /// combat and not charmed. Faerlina resets above z 266; Heigan past x 2825 or 90 yd from his
    /// spawn. upstream: classic/src/game/Combat/CombatManager.h `SetLeashingCheck`, read by
    /// `CombatManager::Update` (`if (m_leashingCheck(creature, x, y, z)) HandleExitCombat(true)`).
    fn leashing_check(&self, _respawn: (f32, f32, f32), _x: f32, _y: f32, _z: f32) -> Option<bool> {
        None
    }
    /// This creature dealt a killing blow to `victim` (player or creature).
    /// upstream: `KilledUnit`.
    fn killed_unit(&mut self, _ctx: &mut ScriptCtx<'_>, _victim: ObjectGuid) {}
    /// This creature is about to take a hit of `amount` (post-absorb, post-split) from `dealer` —
    /// a **veto**: the script may lower `amount` (to zero, or to `health - 1` to deny a killing
    /// blow) or raise it, and what it leaves behind is what lands. Whatever the script shaves off is
    /// folded into the hit's reported absorb, exactly like the reference. Runs before the health is
    /// written, so `ctx.health()` / `ctx.health_pct()` still read the pre-hit pool, and before the
    /// death, threat and tap bookkeeping — a hit zeroed here is as if it never connected.
    ///
    /// The script must not deal damage back to `me` through the normal damage pipeline — set the
    /// linked unit's health directly, or use [`ScriptCtx::instakill`](crate::world::ScriptCtx::instakill)
    /// — or the outer blow will resolve a death twice. Only fires for creatures already running a
    /// script.
    ///
    /// upstream: `UnitAI::DamageTaken(Unit* dealer, uint32& damage, …)`, called from
    /// `Unit::DealDamageMods` after `CalculateAbsorbResistBlock` and before `Unit::DealDamage`.
    fn damage_taken(&mut self, _ctx: &mut ScriptCtx<'_>, _dealer: ObjectGuid, _amount: &mut u32) {}
    /// This creature was healed by `healer` for `amount` — the *requested* heal, overheal included,
    /// fired after the health has already been written. The mirror counterpart of
    /// [`damage_taken`](Self::damage_taken) — the Twin Emperors propagate every heal onto the linked
    /// twin so the shared pool rises together. Same rule: set the linked unit's health directly,
    /// never re-enter the heal pipeline. Only fires for creatures already running a script.
    ///
    /// Deliberately NOT a veto, unlike its damage twin: the reference declares
    /// `HealedBy(Unit*, uint32& healedAmount)` but calls it from `Unit::DealHeal` *after*
    /// `pVictim->ModifyHealth(addhealth)` has landed, and never reads `addhealth` again — so a
    /// script that writes through that reference (the Scourge Invasion shard's
    /// `uiHealedAmount = 0`) changes nothing at this oracle. Passing the amount by value states that
    /// truth instead of offering a lever that does not exist. See
    /// `reports/parity/DELTA_new_content_aqu_hint_scourge.md` F5.
    ///
    /// upstream: `UnitAI::HealedBy`, called from `Unit::DealHeal` (Unit.cpp:7154-7171).
    fn healed(&mut self, _ctx: &mut ScriptCtx<'_>, _healer: ObjectGuid, _amount: u32) {}
    /// A player aimed a text emote (`/wave`, `/salute`, …) at the creature.
    /// upstream: `ReceiveEmote`.
    fn receive_emote(&mut self, _ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, _emote: u32) {}
    /// A spell landed on the creature. upstream: `SpellHit`.
    fn spell_hit(&mut self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _spell: u32) {}
    /// One of this creature's own spells landed on `target` (fires once per struck target, after
    /// the hit roll). Used by AIs that react per-target — e.g. Lethon summoning a Spirit Shade for
    /// each player its Draw Spirit hits. upstream: `UnitAI::SpellHitTarget`.
    fn spell_hit_target(&mut self, _ctx: &mut ScriptCtx<'_>, _target: ObjectGuid, _spell: u32) {}
    /// The creature's data-driven spell list (ADR 0009) just cast `spell` at `target` — the boss
    /// reacts to its own ability firing (Grand Widow Faerlina's enrage line). `target` is
    /// [`ObjectGuid::EMPTY`] for a cast that named no unit (upstream's `nullptr`). upstream:
    /// `UnitAI::OnSpellCast`, called after a successful `UpdateSpellLists` cast.
    fn on_spell_cast(&mut self, _ctx: &mut ScriptCtx<'_>, _spell: u32, _target: ObjectGuid) {}
    /// A unit came into the creature's sight (`who`). upstream: `MoveInLineOfSight`.
    /// Only dispatched while [`reacts_to_sight`](Self::reacts_to_sight) returns `true`.
    fn move_in_line_of_sight(&mut self, _ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {}
    /// Whether this script currently wants `move_in_line_of_sight` dispatched. The default
    /// `false` spares the proximity scan for the scripts (the vast majority) that ignore
    /// sight; a script overrides it — possibly conditionally on its own state — when it
    /// reacts to units coming near. upstream: implicit in the C++ (every AI gets the
    /// grid-relocation call); here it gates an otherwise gratuitous per-tick scan.
    fn reacts_to_sight(&self) -> bool {
        false
    }
    /// Whether this script's `MoveInLineOfSight` is the creature's whole look: an override that
    /// never chains to the base. The engine's own sight then opens no fight for it and answers no
    /// help check, though it may still attack when told to, or when struck. Default: it chains.
    /// upstream: an override with no `ScriptedAI::MoveInLineOfSight` in it (`npc_isillienAI`'s
    /// "attack only on request").
    fn sees_for_itself(&self) -> bool {
        false
    }
    /// Whether the creature refuses to take a victim right now: while this answers `true`, nothing
    /// starts it attacking — not its own aggro on sight, not retaliation when struck, not another
    /// script's `attack`. It can still be attacked and is still in combat; it just keeps no victim
    /// of its own. Blastmaster Emi while she plants her explosive charges. Default: never refuses.
    /// upstream: an AI's `AttackStart` / `MoveInLineOfSight` override returning before the base
    /// call (`npc_blastmaster_emi_shortfuseAI::IsPreparingExplosiveCharge`).
    fn refuses_attack(&self) -> bool {
        false
    }
    /// A hostile stealthed player came within attack range but is not yet fully detected — the
    /// creature senses something (the Barrens lookouts bark a warning). Fires at most once per
    /// look interval per creature. upstream: `UnitAI::OnStealthAlert`
    /// (`DetectOrAttack` → `CanTriggerStealthAlert`).
    fn on_stealth_alert(&mut self, _ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {}
    /// Whether this script wants [`on_stealth_alert`](Self::on_stealth_alert) dispatched. The
    /// default `false` spares the stealth-alert proximity scan for the scripts that ignore it.
    fn wants_stealth_alert(&self) -> bool {
        false
    }
    /// A player accepted `quest` from this creature. upstream: the `pQuestAcceptNPC`
    /// callback (`QuestAccept_*`).
    fn on_quest_accept(&mut self, _ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, _quest: u32) {}
    /// A player turned `quest` in at this creature and was rewarded — distinct from accept,
    /// fired after the reward is granted (Taelan begins his kneel when Scarlet Subterfuge is
    /// handed in). To stop the engine's default DB-driven quest-end script
    /// (`quest_template.CompleteScript` / `dbscripts_on_quest_end`), the handler calls
    /// [`ScriptCtx::suppress_quest_end`] — Darkshore `npc_terenthis` dedup-guards the DB-driven
    /// Selarin/Grimclaw summon that way. upstream: the `pQuestRewardedNPC` callback
    /// (`QuestRewarded_*`); the C++ handler's "I handled it" `bool` is expressed here as a per-call
    /// suppression flag on the context (so the default no-op signature stays non-breaking).
    fn on_quest_rewarded(&mut self, _ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, _quest: u32) {}
    /// Another script signalled this one (`sender` raised `event`). The Rust stand-in for
    /// one AI calling another AI's method directly (the C++ `dynamic_cast` pattern), used
    /// for events whose actors span creatures. upstream: `SendAIEvent`/`ReceiveAIEvent`.
    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, _event: u32) {}
    /// Another script asked this one a yes/no question (`sender` raised `event`) and waits for the
    /// answer — [`on_notify`](Self::on_notify) with a return value. upstream: an AI method another
    /// script calls through `dynamic_cast` and branches on (`npc_twiggy_flatheadAI::CanStartEvent`).
    fn on_query(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, _event: u32) -> bool {
        false
    }
    /// As [`on_notify`](Self::on_notify), but the signalling script names the `player` the event is
    /// about — the cross-creature equivalent of passing a `Player*` straight into the other AI's
    /// method. Used when the receiver must act on an exact player that it cannot otherwise resolve
    /// from its own state: the Gizelton Caravan's Rigger forwards the player who accepted its escort
    /// quest to Cork (the controller) this way, so the run credits that player rather than whoever
    /// Rigger happens to be targeting. upstream: `QuestAccept_npc_rigger_gizelton` calling Cork's
    /// `StartRiggerEscort(player)` with the accepting player.
    fn on_notify_with_player(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        _sender: ObjectGuid,
        _event: u32,
        _player: ObjectGuid,
    ) {
    }
    /// A member of this creature's spawn group died — `killed` may be this creature itself. Every
    /// member on the map hears it. upstream: classic/src/game/AI/BaseAI/UnitAI.h
    /// `UnitAI::CreatureGroupMemberDied`.
    fn creature_group_member_died(&mut self, _ctx: &mut ScriptCtx<'_>, _killed: ObjectGuid) {}
    /// The creature reached a scripted movement destination: `move_type` is
    /// [`POINT_MOTION_TYPE`] for a [`move_to_point`](ScriptCtx::move_to_point) leg or
    /// [`WAYPOINT_MOTION_TYPE`] for the end of a [`walk_waypoints`](ScriptCtx::walk_waypoints)
    /// walk, and `point_id` is the point's id. upstream: `MovementInform`.
    fn on_movement_inform(&mut self, _ctx: &mut ScriptCtx<'_>, _move_type: u32, _point_id: u32) {}
    /// A player opened this creature's gossip window. Return `true` if the script fully
    /// handled it (the engine then skips the default menu); `false` runs the default menu
    /// after any side effects (the kodo grants its talk credit here, then shows its menu).
    /// upstream: the `pGossipHello` callback (`GossipHello_*`).
    fn on_gossip_hello(&mut self, _ctx: &mut ScriptCtx<'_>, _player: ObjectGuid) -> bool {
        false
    }
    /// A creature this script summoned stands on the map. upstream: `JustSummoned`.
    fn on_summoned(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {}
    /// A gameobject a spell this creature cast summoned (`SUMMON_OBJECT_WILD`, `SUMMON_OBJECT_SLOT*`
    /// or `TRANS_DOOR`) stands on the map — or, for a relayed cast, one its original caster's spell
    /// summoned. Ouro remembers his Sandworm Base this way. Scripted `summon_gameobject` calls do
    /// not raise it, as `WorldObject::SummonGameObject` does not.
    /// upstream: `UnitAI::JustSummoned(GameObject*)`, from `Spell::EffectSummonObjectWild` /
    /// `EffectSummonObject` / `EffectTransmitted`.
    fn just_summoned_gameobject(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        _object: ObjectGuid,
        _entry: u32,
    ) {
    }
    /// One of this creature's summons reached a script-driven move point (`point_id`).
    /// upstream: `SummonedMovementInform`.
    fn summoned_movement_inform(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        _summon: ObjectGuid,
        _point_id: u32,
    ) {
    }
    /// A creature this script summoned died. upstream: `SummonedCreatureJustDied`.
    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {}
    /// A creature this script summoned finished its run home after an evade — the summoner's
    /// view of the summon's own [`just_reached_home`](Self::just_reached_home). A patrol summon
    /// that broke off to fight is sent back onto its route here (Remulos's Nighthaven Defenders).
    /// upstream: classic/src/game/MotionGenerators/HomeMovementGenerator.cpp
    /// `HomeMovementGenerator<Creature>::Finalize` → `SummonedJustReachedHome`.
    fn summoned_just_reached_home(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        _summon: ObjectGuid,
        _entry: u32,
    ) {
    }
    /// A creature this script summoned left the world *while still alive* — a timed summon's
    /// lifetime ran out, or it was force-despawned. Distinct from [`on_summon_died`](Self::on_summon_died):
    /// a summon that is killed reports its death there, never here. Lets a wave event treat a summon
    /// that wandered off and despawned as a cleared attacker (Witch Doctor Unbagwa resetting his
    /// event when an ape despawns mid-fight). upstream: `SummonedCreatureDespawn` (guarded on
    /// `Creature::IsAlive`).
    fn on_summon_despawn(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {}
    /// The player picked a row from a menu this script built with
    /// [`send_gossip_menu`](ScriptCtx::send_gossip_menu) or
    /// [`send_gossip_menu_ids`](ScriptCtx::send_gossip_menu_ids): `sender` and `action` are the
    /// routing pair that row was added with, *not* its position on the wire. Branch on `action`
    /// ([`gossip_action`]) — a conditional row that is withheld shifts every later row's index, and
    /// a `gossip_texts` id is chosen by the row, never by where it landed.
    ///
    /// upstream: the `pGossipSelect` callback
    /// (`GossipSelect_*(Player*, Creature*, uint32 sender, uint32 action)`).
    fn on_gossip_select(
        &mut self,
        _ctx: &mut ScriptCtx<'_>,
        _player: ObjectGuid,
        _sender: u32,
        _action: u32,
    ) {
    }
    /// An escort reached waypoint `point_id` (the `script_waypoint.point`). upstream:
    /// `npc_escortAI::WaypointReached`.
    fn waypoint_reached(&mut self, _ctx: &mut ScriptCtx<'_>, _point_id: u32) {}
    /// An escort is about to leave for waypoint `point_id`. upstream:
    /// `npc_escortAI::WaypointStart`.
    fn waypoint_start(&mut self, _ctx: &mut ScriptCtx<'_>, _point_id: u32) {}
    /// One world tick (`diff` ms since the last). upstream: `UpdateAI`.
    fn update(&mut self, _ctx: &mut ScriptCtx<'_>, _diff: u32) {}
}

/// How an aura left its holder, handed to [`AuraScript::on_remove`] so a script can react only to
/// the right departure — Curse of Doom's Doomguard summon fires solely when the cursed unit *dies*
/// carrying the curse, not when it expires or is dispelled.
///
/// upstream: `AuraRemoveMode` (`AURA_REMOVE_BY_DEFAULT` / `AURA_REMOVE_BY_EXPIRE` /
/// `AURA_REMOVE_BY_DEATH` / `AURA_REMOVE_BY_DISPEL` / `AURA_REMOVE_BY_CANCEL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuraRemoveMode {
    /// The aura was taken off deliberately by something other than its own clock —
    /// replaced, interrupted, unequipped, shed on evade, or its last stack dropped. This is the
    /// mode every `Unit::Remove*Aura*` overload takes when the caller names none, and it is NOT
    /// [`Self::Expire`]: a handler that fires "when the buff runs out" must test `Expire` and will
    /// correctly stay silent here.
    /// upstream: `AURA_REMOVE_BY_DEFAULT`.
    Default,
    /// The aura's duration ran out on its own. upstream: `AURA_REMOVE_BY_EXPIRE`.
    Expire,
    /// The holder died still carrying the aura. upstream: `AURA_REMOVE_BY_DEATH`.
    Death,
    /// The aura was dispelled/stolen off the holder. upstream: `AURA_REMOVE_BY_DISPEL`.
    Dispel,
    /// The aura was cancelled: right-clicked off (`CMSG_CANCEL_AURA`), or a crowd control broken
    /// early by a heartbeat resist. upstream: `AURA_REMOVE_BY_CANCEL`.
    Cancel,
}

/// Why a [`SpellScript::check_cast`] refused a cast — the subset of `SpellCastResult` the
/// native spell scripts use. The engine maps these to the wire failure reason.
#[derive(Clone, Copy)]
pub enum CastDenied {
    /// The target is wrong for this spell. upstream: `SPELL_FAILED_BAD_TARGETS`.
    BadTargets,
    /// The caster or target is in the wrong aura state (already doing this, already done).
    /// upstream: `SPELL_FAILED_CASTER_AURASTATE`.
    CasterAuraState,
    /// The aura cannot land because a mutually-exclusive aura already holds the target — Power
    /// Infusion refusing a target who already carries Arcane Power (12042). upstream:
    /// `SPELL_FAILED_AURA_BOUNCED`.
    AuraBounced,
    /// The dispel/devour found nothing it could remove — Devour Magic (19505) refusing to cast when
    /// the target carries no dispellable `DISPEL_MAGIC` aura of the right polarity. upstream:
    /// `SPELL_FAILED_NOTHING_TO_DISPEL`.
    NothingToDispel,
    /// The spell's implicit targeting resolved no usable unit target — Tame Beast (1515) with
    /// nothing under the cursor, or Conflagrate cast with nothing selected. upstream:
    /// `SPELL_FAILED_BAD_IMPLICIT_TARGETS`.
    BadImplicitTargets,
    /// The target out-levels the caster — Tame Beast refusing a beast above the hunter's level at
    /// cast time. upstream: `SPELL_FAILED_HIGHLEVEL`.
    Highlevel,
    /// The TARGET is in the wrong aura state — Conflagrate refusing a target that does not carry
    /// the caster's own Immolate. upstream: `SPELL_FAILED_TARGET_AURASTATE`.
    TargetAurastate,
    /// The caster already carries as many of the conjured item as it may — Create Healthstone with
    /// the stone already in the bags. upstream: `SPELL_FAILED_TOO_MANY_OF_ITEM`.
    TooManyOfItem,
}

/// A native `ScriptDevAI` `SpellScript`, bound by spell id. Stateless like the C++ `const`
/// hooks — the engine holds one shared instance and calls it per cast. The context's `me`
/// is the spell's unit target; the `caster` is passed separately.
///
/// upstream: `SpellScript` (`OnCheckCast` / `OnEffectExecute`), bound via `RegisterSpellScript`.
pub trait SpellScript: Send + Sync {
    /// Refuse the cast. Asked twice for a cast that completes through `Spell::cast`'s own check:
    /// `strict` is `true` when the cast starts (`PreCastCheck`) and `false` when it goes off (an
    /// instant cast straight after its start, a timed one as its bar runs out, a delayed triggered
    /// one as it lands). upstream: `SpellScript::OnCheckCast(Spell*, bool strict)`.
    ///
    /// # Errors
    /// Returns [`CastDenied`] when the script rejects the cast (wrong target, wrong aura state).
    fn check_cast(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _strict: bool,
    ) -> Result<(), CastDenied> {
        Ok(())
    }
    /// Filter one candidate of a multi-target (area/chain) cast: return `false` to drop it before
    /// any hit roll or effect lands. The context's `me` is the candidate target; `caster` is the
    /// spell's caster. Runs once per gathered target. upstream: `SpellScript::OnCheckTarget`
    /// (Thaddius's charge damage sparing same-charge raiders).
    fn check_target(&self, _ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> bool {
        true
    }
    /// Veto one effect of the cast against one struck target: return `false` to skip *this effect
    /// index* on the candidate while every other effect still lands. The context's `me` is the
    /// struck target; `caster` is the spell's caster; `eff_index` is the 0-based effect slot.
    /// Default: `true` (the effect applies). Warrior Intimidating Shout (5246) excludes the primary
    /// target from its area-fear effects (`eff_index != 0`), so the focused target takes only the
    /// single-target disorient. upstream: `Spell::OnCheckTarget(Unit*, SpellEffectIndex)` →
    /// `SpellScript::OnCheckTarget(spell, target, eff)`, consulted per effect in
    /// `Spell::HandleEffects`.
    fn check_effect_target(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _eff_index: usize,
    ) -> bool {
        true
    }
    /// Whether this spell's effect-0 school damage is split evenly across all targets it strikes:
    /// the engine divides the rolled base damage by the number of struck targets before the
    /// spell-power and modifier chain folds in, so the spell deals a fixed *total* spread over the
    /// group. The engine already splits the four ids upstream names (Meteor 24340/26558/28884,
    /// Shard of the Fallen Star 26789); this opts any other script-bound spell in. Default: `false`
    /// (each target takes the full amount). upstream: `Spell::EffectSchoolDamage`'s
    /// `damage /= unitTargetCount` arm for the split-damage spells.
    fn split_damage(&self) -> bool {
        false
    }
    /// The area-target cap this cast runs with in place of the template's `MaxAffectedTargets`, or
    /// `None` to keep the template's own. The engine trims the gathered area set to it at random,
    /// exactly as it trims to the template cap. Heigan's Teleport Trigger (29499) ports at most three
    /// raiders. upstream: `SpellScript::OnInit` → `Spell::SetMaxAffectedTargets`, read by
    /// `Spell::FilterTargetMap` (`SCHEME_RANDOM`).
    fn max_affected_targets(&self) -> Option<u32> {
        None
    }
    /// Run the spell's scripted (dummy/script) effect. upstream: `SpellScript::OnEffectExecute`.
    fn on_effect(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}
    /// Runs as each of the spell's effects executes on a struck target — every effect kind, not
    /// only the dummy/script ones [`on_effect`](Self::on_effect) claims — with the effect's index,
    /// after its trigger-chance roll and before its handler. The context's `me` is the struck
    /// target. Linken's Boomerang flies back to its thrower from its `SCHOOL_DAMAGE` effect 0 this
    /// way. upstream: `Spell::HandleEffect` → `Spell::OnEffectExecute(effIndex)` →
    /// `SpellScript::OnEffectExecute(spell, effIdx)`.
    fn on_effect_execute(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {}
    /// Runs once when the cast goes off (after checks/reagents are paid), for a script that fires a
    /// follow-up child spell off the cast itself — Warrior Execute dumping the caster's rage into a
    /// custom-damage child cast. The context's `me` is the spell's unit target; `caster` is the
    /// caster. upstream: `SpellScript::OnCast`.
    fn on_cast(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}
    /// Runs per struck target at landing, only on a real hit (`SPELL_MISS_NONE`), for an on-hit side
    /// effect — Sap stripping the target's stealth, Execute-damage zeroing the caster's rage. The
    /// context's `me` is the struck target; `caster` is the caster. upstream: `SpellScript::OnHit`
    /// (called with `missInfo == SPELL_MISS_NONE`).
    fn on_hit(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}
    /// The miss half of [`on_hit`](Self::on_hit): runs per target the cast missed, resisted,
    /// reflected or otherwise avoided, `miss` saying how — where the spell raises procs for either
    /// side, as upstream's miss arm does. The context's `me` is the avoiding target; `caster` is the
    /// caster. Delusions of Jin'do summons its Shade whether the curse lands or is resisted.
    /// upstream: `SpellScript::OnHit(spell, missInfo)` from `Spell::DoAllEffectOnTarget`'s
    /// `else if (procAttacker || procVictim)` arm (classic/src/game/Spells/Spell.cpp :1322-1324)
    fn on_miss(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _miss: crate::spells::SpellMiss,
    ) {
    }
    /// Runs once when the cast finishes successfully (all targets resolved) — Improved Sap re-casting
    /// the rogue's highest Stealth rank after the Sap lands. The context's `me` is the primary unit
    /// target; `caster` is the caster. upstream: `SpellScript::OnSuccessfulFinish`.
    fn on_successful_finish(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}
    /// Runs once after this spell's `SPELL_EFFECT_DISPEL` successfully removes at least one aura from
    /// the target. The context's `me` is the dispel target; `caster` is the dispeller — Warlock
    /// Devour Magic heals its caster here off a successful steal. A pure miss (nothing dispelled)
    /// does not fire it. upstream: the on-success-dispel tail of `Spell::EvaluateResultLists` (the
    /// `if (!successList.empty())` Devour Magic heal arm).
    fn on_successful_dispel(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}
    /// Runs once for each creature this spell's `SPELL_EFFECT_SUMMON_*` conjured, after it stands on
    /// the map — the script makes the fresh summon (and/or its caster) cast follow-up spells. The
    /// context's `me` is the spell's unit target (the caster for a self-cast summon); `caster` is the
    /// caster; `summon` is the just-placed creature. Warlock Inferno enslaves and roots its Infernal
    /// here; Curse of Doom's death-summon has the Doomguard cast its own buff. upstream:
    /// `SpellScript::OnSummon`.
    fn on_summon(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _summon: ObjectGuid) {}
    /// Adjusts this spell's rolled base damage and heal for one struck target before the spell-power
    /// and percent-modifier chain folds in — the in-flight `Spell::SetDamage` an `OnEffectExecute`
    /// makes. The context's `me` is the struck target; `caster` is the caster. Both amounts are the
    /// raw rolled value (`Spell::GetDamage`); the script overwrites either. Judgement of Command
    /// halves `school_damage` against a target that is not stunned; Spirit of Redemption sets `heal`
    /// to the caster's max health. upstream: `SpellScript::OnEffectExecute` calling
    /// `Spell::SetDamage` (on the school-damage / heal effect, before the bonus fold).
    fn calc_amount(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _school_damage: &mut u32,
        _heal: &mut u32,
    ) {
    }

    /// The per-effect trigger chance (in percent, 0–100) this cast forces on effect `eff_index`, or
    /// `None` to leave the effect always-on. The engine rolls each effect that returns `Some` and
    /// skips it on a failed roll — the in-cast `Spell::SetEffectChance` an `OnEffectExecute` makes,
    /// folded into a declarative override the engine consults once at cast (the default
    /// `m_effectTriggerChance` is `-1`/always-on). Harvest Silithid Egg gives its hatch a 75% chance
    /// on effect 1 and a 1% chance on effect 2. upstream: `Spell::SetEffectChance` /
    /// `m_effectTriggerChance[effIdx]` consulted in `Spell::HandleEffect`.
    fn effect_chance(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _eff_index: usize,
    ) -> Option<u8> {
        None
    }

    /// Overrides effect `eff_index`'s area radius at cast, given the `base_radius` the engine resolved
    /// from `SpellRadius.dbc`. Return `Some(radius)` to replace it, `None` to leave the resolved value
    /// — the in-cast `radius = …` an `OnRadiusCalculate` makes. `spell_dream_vision` clamps effect 0 to
    /// 2 yd. The context's `me` is the spell's unit target; `caster` is the caster. upstream:
    /// `SpellScript::OnRadiusCalculate` (consulted by `Spell::GetSpellRadius`).
    fn on_radius_calculate(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _eff_index: usize,
        _base_radius: f32,
    ) -> Option<f32> {
        None
    }
}

/// A native `ScriptDevAI` `AuraScript`, bound by spell id. Stateless like the C++ `const`
/// hooks — the engine holds one shared instance and calls it as the aura ticks or procs. The
/// context's `me` is the aura *holder* (the unit carrying the aura).
///
/// The context of a proc as it fires, handed to [`AuraScript::on_proc`] so a scripted aura can
/// refine on the triggering hit — its school, or whether it was a melee auto-attack — the way the
/// reference reads `ProcExecutionData` (`procData.spell->GetSchoolMask()` / `procData.attType`).
/// Viscidus counts only frost spells in one phase and only melee swings in another.
#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a faithful flag bag mirroring the C++ ProcExecutionData fields the proc-veto scripts read"
)]
pub struct ProcInfo {
    /// The spell that triggered the proc, or `0` for a melee auto-attack swing.
    pub trigger_spell: u32,
    /// The school mask of the triggering hit (physical `0x01` for a melee swing).
    pub school_mask: u32,
    /// Whether the trigger was a base/off-hand melee auto-attack swing (not an ability or spell).
    pub is_melee_swing: bool,
    /// Whether this proc event was a heal (rather than a damaging hit). Priest Blackout never procs
    /// off a heal. upstream: `ProcExecutionData::isHeal`.
    pub is_heal: bool,
    /// Whether the triggering hit actually dealt damage (a landed normal/crit hit). Blackout needs a
    /// damaging strike — a no-damage trigger from a non-periodic-damage spell does not proc it.
    /// upstream: `ProcExecutionData::damage != 0`.
    pub dealt_damage: bool,
    /// Whether the triggering spell is channeled. Arcane Concentration never procs from channeled
    /// spells. upstream: `IsChanneledSpell(procData.spell->m_spellInfo)`.
    pub trigger_is_channeled: bool,
    /// Whether the triggering spell carries a `SPELL_AURA_PERIODIC_DAMAGE` aura (a damage-over-time).
    /// Blackout procs from periodic-damage spells even when the proc event itself carried no damage.
    /// upstream: `IsSpellHaveAura(data.spellInfo, SPELL_AURA_PERIODIC_DAMAGE)`.
    pub trigger_has_periodic_damage: bool,
}

/// What an [`AuraScript`] does with one periodic trigger spell.
///
/// Most native scripts replace the trigger entirely and cast their bespoke effect from
/// [`AuraScript::on_periodic_trigger`]. A target-selection script instead leaves the original
/// trigger intact, optionally replacing only its target. upstream: `PeriodicTriggerData` passed
/// to `AuraScript::OnPeriodicTrigger`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeriodicTriggerAction {
    /// Run the regular periodic-trigger cast with its normal implicit target selection.
    Default,
    /// Run the regular periodic-trigger cast, but on this unit instead of its normal target.
    Redirect(ObjectGuid),
    /// Do not run the regular cast; [`AuraScript::on_periodic_trigger`] handles the tick.
    Suppress,
}

/// upstream: `AuraScript` (`OnPeriodicTickEnd` / `OnProc`), bound via `RegisterSpellScript`.
pub trait AuraScript: Send + Sync {
    /// Runs after one periodic tick of this aura has been applied — the holder reacts to the
    /// post-tick state (Mark of Kazzak detonating when the drained mana hits zero). `caster` is the
    /// unit that applied the aura (`aura->GetCaster()`), so a script that triggers a follow-up cast
    /// owns it correctly — Regrowth's Idol-of-the-Claw heal comes from the casting druid, not the
    /// holder. upstream: `AuraScript::OnPeriodicTickEnd`.
    fn on_periodic_tick_end(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}

    /// Runs on the holder's unit heartbeat (every ~5 s while the aura is up), independent of any
    /// periodic tick — for a buff with a per-beat cosmetic side effect. Food and drink fire their
    /// munch/sip [`play_spell_visual`](crate::world::ScriptCtx::play_spell_visual) kit on the holder
    /// (`me`) here. `caster` is the unit that applied the aura. upstream: `AuraScript::OnHeartbeat`
    /// (driven by `Unit::Heartbeat` on the 5 s `GetHeartbeatDuration` timer).
    fn on_heartbeat(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}
    /// Runs when this aura procs — the holder took (or dealt) the proc event from `other`. The
    /// script casts whatever it reflects/triggers itself (Twisted Reflection healing the struck
    /// target). `info` describes the triggering hit so the script can gate on it (Viscidus counting
    /// only frost spells / only melee swings).
    ///
    /// Returns whether the proc chain fully succeeded — upstream's `SPELL_AURA_PROC_OK` (`true`,
    /// the default) versus `SPELL_AURA_PROC_FAILED` (`false`). Only a fully successful proc spends
    /// a proc charge: upstream's walk `&&`s every handler's result into `procSuccess` before the
    /// `DropAuraCharge`, so a script whose *legacy-handler half* fails after its own cast (warrior
    /// Retaliation answering a rear swing) burns nothing. upstream: `AuraScript::OnProc` +
    /// classic/src/game/Spells/UnitAuraProcHandler.cpp `Unit::ProcDamageAndSpellFor`
    /// (:481-508 — the `OnProc`/handler chain and the `procSuccess`-gated charge drop).
    fn on_proc(&self, _ctx: &mut ScriptCtx<'_>, _other: ObjectGuid, _info: ProcInfo) -> bool {
        true
    }
    /// Vetoes a proc before [`on_proc`](Self::on_proc) fires (and before the aura's normal trigger
    /// cast and charge consumption). Return `false` to drop this proc — Stealth suppressing the
    /// break from Earthbind, Setup proccing only when the attacker is the victim's current target,
    /// Arcane Concentration ignoring channeled spells, Blackout skipping heals and no-damage hits.
    /// The context's `me` is the aura holder; `other` is the counterparty. upstream:
    /// `AuraScript::OnCheckProc`.
    fn check_proc(&self, _ctx: &ScriptCtx<'_>, _other: ObjectGuid, _info: ProcInfo) -> bool {
        true
    }
    /// Runs when this aura is applied to the holder (`me`), with `caster` the unit that applied it.
    /// For auras whose application has a scripted side effect — Noxxion splitting into spawns and
    /// turning unselectable as his dummy aura lands, or Mandokir's Threatening Gaze pinging him as it
    /// lands on a player.
    ///
    /// Runs once per `Aura` — per aura-bearing effect slot the holder carries — with `eff_index`
    /// that slot's 0-based index, so a two-aura holder raises it twice and a script that reacts to
    /// one slot filters on `eff_index` (Seal of the Crusader acts on effect 1 only).
    /// upstream: `AuraScript::OnApply` with `apply == true`, read through `aura->GetEffIndex()`.
    fn on_apply(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {}
    /// Runs when this aura falls off the holder (`me`), with `caster` the unit that applied it and
    /// `mode` how it left. The expiry and on-death paths dispatch this; the dispel path is not yet
    /// wired, so [`AuraRemoveMode::Dispel`] is not yet produced. Curse of Doom rolls its Doomguard
    /// summon only on [`AuraRemoveMode::Death`].
    ///
    /// Like [`on_apply`](Self::on_apply), once per `Aura` the holder carried, `eff_index` naming
    /// its slot. upstream: `AuraScript::OnApply` with `apply == false` (reading
    /// `Aura::GetRemoveMode` and `aura->GetEffIndex()`).
    fn on_remove(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
    }
    /// Selects how this aura's periodic trigger is dispatched. The default
    /// ([`PeriodicTriggerAction::Default`]) leaves the spell's own periodic trigger intact so
    /// scripts bound for other hooks (`FoodAnimation` / `DrinkAnimation`'s `on_heartbeat`,
    /// `AshbringerItemAura`'s `on_apply`, …) do not silently swallow the aura's trigger spell
    /// (such as Well Fed). Scripts that replace the trigger spell via
    /// [`on_periodic_trigger`](Self::on_periodic_trigger) return
    /// [`PeriodicTriggerAction::Suppress`]; target-selection scripts such as Molten Core's Fire
    /// Blossom return [`PeriodicTriggerAction::Redirect`] so the engine preserves the original cast
    /// and changes only `PeriodicTriggerData::target`. upstream: `AuraScript::OnPeriodicTrigger`.
    fn periodic_trigger_action(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
    ) -> PeriodicTriggerAction {
        PeriodicTriggerAction::Default
    }

    /// Runs when [`periodic_trigger_action`](Self::periodic_trigger_action) returns
    /// [`PeriodicTriggerAction::Suppress`]. The holder (`me`) performs the bespoke action itself
    /// (Noth's Summon Skeletons aura summons three Plagued Warriors every few seconds).
    fn on_periodic_trigger(&self, _ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {}

    /// Runs when a ground object of this spell (a `SPELL_EFFECT_PERSISTENT_AREA_AURA` dynamic
    /// object) reaches the end of its life — its own expiry, after its last visit; not a cancelled
    /// channel nor its caster leaving the world. `object` is the dynamic object; the context's
    /// `me` is its caster. upstream: `AuraScript::OnPersistentAreaAuraEnd(DynamicObject*)`, from
    /// `DynamicObject::Update`'s `deleteThis` branch.
    fn on_persistent_area_aura_end(&self, _ctx: &mut ScriptCtx<'_>, _object: ObjectGuid) {}

    /// Whether ground object `object` of this spell may put its aura on `target` this update,
    /// asked after the object's relation checks and before its player-only, immunity and line of
    /// sight ones. Return `false` to pass the unit over. The context's `me` is the object's caster.
    /// upstream: `AuraScript::OnPersistentAreaAuraCheckTarget(DynamicObject*, Unit*)`, from
    /// `DynamicObjectUpdater::VisitHelper`.
    fn on_persistent_area_aura_check_target(
        &self,
        _ctx: &mut ScriptCtx<'_>,
        _object: ObjectGuid,
        _target: ObjectGuid,
    ) -> bool {
        true
    }

    /// The [`ScriptLocation`]s this aura plugs into — the engine auto-registers the holder in its
    /// per-unit location registry on [`on_apply`](Self::on_apply) and unregisters it on
    /// [`on_remove`](Self::on_remove), so no script calls a register verb by hand (the C++
    /// `RegisterScriptedLocationAura` in `OnApply` is folded into the dispatch). Default: none.
    ///
    /// upstream: the `RegisterScriptedLocationAura(this, SCRIPT_LOCATION_*, apply)` an aura makes in
    /// its `OnApply`.
    fn scripted_locations(&self) -> &'static [ScriptLocation] {
        &[]
    }

    /// Adjusts the spell-crit `chance` (in percent) of one of the holder's own outgoing casts —
    /// consulted via the [`CritChance`](ScriptLocation::CritChance) location for the `caster` (the
    /// holder) against `target`, for the cast of `spell_id`. Shatter adds 10–50% versus a frozen
    /// target. upstream: `AuraScript::OnCritChanceCalculate`.
    fn calc_crit_chance(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _target: ObjectGuid,
        _spell_id: u32,
        _chance: &mut f32,
    ) {
    }

    /// Adjusts the +healing benefit and the total multiplier folded into an *incoming* heal on the
    /// holder — consulted via the [`SpellHealingTaken`](ScriptLocation::SpellHealingTaken) location
    /// for the heal `target` (the holder), with `caster` the healer and `heal_spell` the heal spell
    /// (already gated by the engine to spells this aura affects). `aura_spell` is this aura's own
    /// spell id (the rank actually on the holder) and `eff_index` the matched effect — so the script
    /// can read its own modifier amount (`aura->GetModifier()->m_amount`). Blessing of Light adds its
    /// flat benefit; Healing Way scales `total_mod`. upstream: `AuraScript::OnDamageCalculate`
    /// (the `Aura*` carries its own id, eff index and amount).
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the C++ OnDamageCalculate signature: caster, target, the aura's own \
                  spell + matched effect, the heal spell, and the two out-params it adjusts"
    )]
    fn calc_damage(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _target: ObjectGuid,
        _aura_spell: u32,
        _heal_spell: u32,
        _eff_index: usize,
        _advertised_benefit: &mut i32,
        _total_mod: &mut f64,
    ) {
    }

    /// Adjusts the rolled value of effect `eff_index` of *this aura's own* spell (`aura_spell`) at
    /// apply time — the wards add their Molten Shields / Frost Warding talent bonus to the absorb
    /// value; the druid form auras fold Predatory Strikes into their attack-power effect. `caster` is
    /// the applier (and, for a self-buff, the holder). `cast_item` is the item the aura was cast from
    /// (`AuraCalcData::castItem`), or `None` — Windfury Totem folds in the cast weapon's enchantment
    /// modifier. `aura_spell` lets the script read its own effect's aura kind (gating Predatory
    /// Strikes on `MOD_ATTACK_POWER`) via
    /// [`ScriptCtx::spell_effect_aura_kind`](crate::world::ScriptCtx::spell_effect_aura_kind).
    /// upstream: `AuraScript::OnAuraValueCalculate` (`AuraCalcData` carries `spellProto`/`effIdx`/
    /// `castItem`).
    fn calc_amount(
        &self,
        _ctx: &ScriptCtx<'_>,
        _caster: ObjectGuid,
        _aura_spell: u32,
        _eff_index: usize,
        _cast_item: Option<ObjectGuid>,
        _amount: &mut i32,
    ) {
    }

    /// Adjusts a periodic tick's amount by the 1-based `tick_index` (1 on the first tick) — Curse of
    /// Agony ramps its damage: half on ticks 1–4, normal on 5–8, +50% on 9–12. Called per due tick
    /// for the holder's own aura. upstream: `AuraScript::OnPeriodicCalculateAmount` (reading
    /// `Aura::GetAuraTicks`).
    fn calc_periodic_amount(&self, _ctx: &ScriptCtx<'_>, _tick_index: u32, _amount: &mut i32) {}

    /// Supplies the display id a `SPELL_AURA_TRANSFORM` (effect 56) aura morphs the holder into,
    /// overriding the static `EffectMiscValue` creature-entry lookup the engine otherwise uses.
    /// Consulted when the transform aura is applied to the holder (`me`); `caster` is the applier.
    /// Returning `Some(display)` morphs straight to that model (player or creature); `None` leaves
    /// the engine's misc-value path. The Orb of Deception maps the holder's *native* race model (read
    /// via [`ScriptCtx::native_display_id`](crate::world::ScriptCtx::native_display_id)) to the
    /// opposite-faction lookalike. upstream: `AuraScript::GetAuraScriptCustomizationValue` consulted
    /// by `Aura::HandleAuraTransform`.
    fn model_customization_value(&self, _ctx: &ScriptCtx<'_>, _caster: ObjectGuid) -> Option<u32> {
        None
    }
}

/// Builds a script instance; registered per `creature_template.ScriptName`.
pub type ScriptConstructor = fn() -> Box<dyn CreatureScript>;

/// A native scripted-event handler (`ProcessEventId_*`), bound by event id. Stateless like
/// the C++ free function; runs against an [`EventCtx`] (the event's source and target).
///
/// upstream: the `pProcessEventId` callbacks registered via `scripted_event_id`.
pub trait EventScript: Send + Sync {
    /// Handle the event. upstream: `ProcessEventId_*`.
    fn process(&self, ctx: &mut EventCtx<'_>);
    /// Whether handling this event fully consumes it, so the engine should *not* also run the
    /// event's default DB scripts (`dbscripts_on_event`) after [`process`](Self::process). The C++
    /// `ProcessEventId_*` returns this as its `bool`; here it is a separate predicate because the
    /// native handler is a shared `&self` object whose suppression is a static property of the
    /// handler, not per-call state. Barrens `event_the_principle_source` (5246) returns `true` to
    /// stop the extra DB-summoned passive mob. The default `false` keeps both the native handler and
    /// the DB scripts running (the order upstream relies on — native first, DB second). upstream: the
    /// `pProcessEventId` return value gating `Map::ScriptsStart(sEventScripts, …)`.
    fn suppresses_default(&self) -> bool {
        false
    }
    /// Handle the event and report whether THIS firing consumed it, so the engine skips the
    /// event's `dbscripts_on_event`. The default runs [`process`](Self::process) and answers the
    /// static [`suppresses_default`](Self::suppresses_default); a handler whose upstream `bool`
    /// depends on its own guards (true when they refuse, false when its arm ran) overrides this
    /// instead. The engine dispatches through this method. upstream: the `ProcessEventId_*` return.
    fn process_event(&self, ctx: &mut EventCtx<'_>) -> bool {
        self.process(ctx);
        self.suppresses_default()
    }
}

/// A native area-trigger handler (`pAreaTrigger`), bound by area-trigger id. Stateless; runs
/// against an [`EventCtx`] whose source is the entering player (the target is unset). Unlike
/// [`MapScript::on_area_trigger`] — which gets only the trigger id and the crosser's
/// [`AreaTriggerPlayer`] state — this carries the player, so a
/// handler can gate on the player's quest state (the Sunken Temple's Shade of Eranikus trigger only
/// summons Malfurion for a player on the Eranikus quest chain).
///
/// upstream: the `pAreaTrigger` callbacks (`AreaTrigger_*`), bound via `areatrigger_scripts`.
pub trait AreaTriggerScript: Send + Sync {
    /// Handle a player crossing the trigger — any player, dead or a GM included: the script applies
    /// its own upstream alive / GM gate. Returns `true` when the script fully handled
    /// the crossing: the handler then stops, before the trigger's quest exploration credit, the
    /// tavern rest, the battleground volumes and the teleport — `at_twiggy_flathead` refuses The
    /// Affray's explore credit this way while the event is busy. `false` lets the handler go on.
    ///
    /// upstream: `AreaTrigger_*`, through `ScriptDevAIMgr::OnAreaTrigger`'s `bool` in
    /// `WorldSession::HandleAreaTriggerOpcode` (`if (sScriptDevAIMgr.OnAreaTrigger(..)) return;`).
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool;
}

/// A native gameobject-use handler (`GOUse_*`), bound by gameobject entry. Stateless; runs
/// against an [`EventCtx`] whose source is the using player and target is the object.
///
/// upstream: the `pGOUse` callbacks.
pub trait GoUseScript: Send + Sync {
    /// Handle the use; return `true` if fully handled. upstream: `GOUse_*`.
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool;
    /// A player accepted `quest` from this gameobject questgiver — the GO counterpart of
    /// [`CreatureScript::on_quest_accept`], fired after the quest enters the log. Anachronos's
    /// "A Pawn on the Eternal Board" trigger (the Crystalline Tear, GO 180633, quest 8519) starts
    /// its event here; `go_beached_quest` (Darkshore) grants its quest items. The `EventCtx` source
    /// is the player, target is the gameobject. upstream: the `pGOQuestAccept` callback
    /// (`QuestAccept_*`).
    fn on_quest_accept(&self, _ctx: &mut EventCtx<'_>, _quest: u32) {}
    /// A player turned `quest` in at this gameobject (the Scarab Gong's "Bang a Gong" ringing).
    /// The `EventCtx` source is the player, target is the gameobject. upstream: the
    /// `pQuestRewardedGO` callback (`QuestRewarded_*`).
    fn on_quest_rewarded(&self, _ctx: &mut EventCtx<'_>, _quest: u32) {}
}

/// A native item-use handler (`pItemUse`), bound by item entry. Stateless; runs when a player uses
/// the item, against an [`EventCtx`] whose source is the using player and whose `target` is the
/// spell target the use was aimed at (or `EMPTY` for a self-use). The handler returns `true` when it
/// fully handled the use — the engine then *suppresses* the item's default on-use spell cast (the
/// Orb of Draconic Energy failing the Dominion Soul cast unless Emberstrife is below 10% and
/// un-charmed). Returning `false` lets the default cast proceed.
///
/// upstream: the `pItemUse` callbacks (`ItemUse_*`), bound via `RegisterItemScript`.
pub trait ItemUseScript: Send + Sync {
    /// Handle the use; return `true` to suppress the default on-use cast. `item` is the used item's
    /// guid. upstream: `ItemUse_*`.
    fn on_use(&self, ctx: &mut EventCtx<'_>, item: ObjectGuid) -> bool;
}

/// A native gameobject AI bound by gameobject entry. Stateless and shared (one instance per entry,
/// like the spell/aura scripts) — per-object timer/phase state lives in a small scratchpad the
/// [`GoSpawnCtx`] exposes ([`GoSpawnCtx::timer`] / [`GoSpawnCtx::set_timer`] /
/// [`GoSpawnCtx::flag`] / [`GoSpawnCtx::set_flag`]), keyed by the object's guid, so a countdown GO
/// (a recharging trap, a pulsing fissure) keeps state across ticks without a per-object script
/// object. Every hook runs against a [`GoSpawnCtx`] (the object, `me`) and may mutate the world
/// through its verbs. Defaults are no-ops, like the C++ virtuals.
///
/// upstream: `GameObjectAI` (`JustSpawned` / `UpdateAI` / `OnEventHappened`), the `GetGameObjectAI`
/// script binding. (The C++ keeps timers as `GameObjectAI` members; the Rust port keeps them in the
/// guid-keyed scratchpad so the script stays a shared, allocation-free `&self` object.)
pub trait GameObjectScript: Send + Sync {
    /// The object has just entered the world (initial load, respawn, or event placement). upstream:
    /// `GameObjectAI::JustSpawned`.
    fn on_spawn(&self, _ctx: &mut GoSpawnCtx<'_>) {}
    /// One world tick (`diff` ms since the last) — the object advances its own timers (via the
    /// ctx scratchpad) and acts when they elapse (a trap's recharge countdown, a fissure pulsing its
    /// spell). upstream: `GameObjectAI::UpdateAI`.
    fn update(&self, _ctx: &mut GoSpawnCtx<'_>, _diff: u32) {}
    /// A game event (`event_id`) started (`activate == true`) or stopped (`activate == false`);
    /// `resume` is true when an already-active event was re-applied on startup rather than freshly
    /// toggled. The GO-AI counterpart of [`MapScript::on_event_happened`]. upstream:
    /// `GameObjectAI::OnEventHappened`.
    fn on_event_happened(
        &self,
        _ctx: &mut GoSpawnCtx<'_>,
        _event_id: u16,
        _activate: bool,
        _resume: bool,
    ) {
    }
    /// A player turned `quest` in at this gameobject questgiver. Unlike
    /// [`GoUseScript::on_quest_rewarded`] (which runs against an [`EventCtx`] sourced at the player),
    /// this fires against the object's own [`GoSpawnCtx`], so the handler can act *as* the object —
    /// summon a wild gameobject at its position, despawn itself, read its placement. Felwood
    /// `go_corrupted_plant` swaps the corrupted prop for its cleansed twin here. upstream: the
    /// `pQuestRewardedGO` dispatch routed to the object's `GameObjectAI`.
    fn on_quest_rewarded(&self, _ctx: &mut GoSpawnCtx<'_>, _quest: u32) {}
    /// The object's loot/use lifecycle changed to `state` (a [`go_loot_state`] value), driven by
    /// `user` (the player/creature that used it, or [`ObjectGuid::EMPTY`] when system-driven). The
    /// per-object counterpart of [`MapScript::on_loot_state_change`]: it fires against the object's
    /// own [`GoSpawnCtx`], so the handler can act *as* the object. A TRAP fires this with
    /// [`JUST_DEACTIVATED`](go_loot_state::JUST_DEACTIVATED) as it springs — the Venture Co. Wagon
    /// Trap waking its nearby crew. upstream: `GameObjectAI::OnLootStateChange`
    /// (`GameObject::SetLootState`).
    fn on_loot_state_change(&self, _ctx: &mut GoSpawnCtx<'_>, _state: u8, _user: ObjectGuid) {}
}

/// The idle [`MapScript`] data-slot state (and the read of an unset slot).
/// upstream: `sc_instance.h` `EncounterState::NOT_STARTED`.
pub const ENCOUNTER_NOT_STARTED: u32 = 0;
/// The event behind a [`MapScript`] slot is underway. upstream: `IN_PROGRESS`.
pub const ENCOUNTER_IN_PROGRESS: u32 = 1;
/// The event was wiped/reset and can be re-attempted. upstream: `FAIL`.
pub const ENCOUNTER_FAIL: u32 = 2;
/// The event behind a [`MapScript`] slot finished. upstream: `DONE`.
pub const ENCOUNTER_DONE: u32 = 3;
/// A script-defined intermediate state (often a raised counter beat). upstream: `SPECIAL`.
pub const ENCOUNTER_SPECIAL: u32 = 4;

/// The despawn window [`MapEffect::RespawnGameObject`] carries when upstream's call passes no
/// `timeToDespawn` of its own. upstream: `classic/src/game/AI/ScriptDevAI/include/sc_instance.h`
/// `ScriptedInstance::DoRespawnGameObject(…, uint32 timeToDespawn = MINUTE)`.
pub const DO_RESPAWN_GAMEOBJECT_DEFAULT_SECS: u32 = 60;

/// A side-effect a [`MapScript`] asks the map to perform after a hook. The script is a pure owned
/// object with no handle to the live map, so instead of reaching in (as the C++ `InstanceData`'s
/// `DoUseDoorOrButton` does) it queues effects that the map drains and applies.
///
/// upstream: the engine calls (`DoUseDoorOrButton`, …) made from inside `InstanceData::SetData`.
// `Eq` is intentionally not derived: `SummonCreatureAt` carries a float `Position`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MapEffect {
    /// Swing the door/button with this gameobject *entry* to its open state. upstream:
    /// `ScriptedInstance::DoUseDoorOrButton`.
    UseDoorOrButton(u32),
    /// Make the first live creature of `entry` speak `script_texts` line `text_id` (a `DoScriptText`
    /// id, usually negative). upstream: `DoScriptText` on a `GetSingleCreatureFromStorage` target.
    MonsterScriptText {
        /// The speaking creature's template entry.
        entry: u32,
        /// The `script_texts` line id (`DoScriptText` argument).
        text_id: i32,
    },
    /// Bring a specific (dead) creature back to life at its spawn point. upstream:
    /// `Creature::Respawn`.
    RespawnCreature(ObjectGuid),
    /// Despawn a specific creature now (it returns on its normal respawn timer). upstream:
    /// `Creature::ForcedDespawn`.
    ForcedDespawnCreature(ObjectGuid),
    /// Despawn a specific creature now with an explicit respawn delay, overriding its DB respawn
    /// time so it returns after `respawn_secs` — a boss the instance kicks off the field on a wipe
    /// so a fresh pull is possible without waiting out the long dungeon respawn (SM Cathedral's
    /// Mograine & Whitemane come back in 30 s, not their 12 h DB clock). The override persists on
    /// the creature until a grid/server reload. upstream: `Creature::SetRespawnDelay(secs, true)`
    /// followed by `Creature::ForcedDespawn`.
    ForcedDespawnCreatureWithRespawn {
        /// The creature to despawn.
        guid: ObjectGuid,
        /// The respawn delay to force, in seconds.
        respawn_secs: u32,
    },
    /// Break a specific creature off combat and send it home — its `EnterEvadeMode`. Distinct from
    /// the despawn verbs: upstream's `ForcedDespawn(delay)` only queues a despawn event and leaves
    /// the creature swinging until it fires, so a script that wants a wave to disengage *and then*
    /// vanish (the freed-Razorgore defenders) has to emit both.
    ///
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp [`CreatureAI::EnterEvadeMode`]
    EvadeCreature(ObjectGuid),
    /// Set or clear a creature's `m_canEnterCombat`: a creature that cannot enter combat is engaged
    /// by no hit, banks no threat and joins nobody's fight. upstream:
    /// classic/src/game/Entities/Unit.h [`Unit::SetCanEnterCombat`] (:2387)
    SetCreatureCanEnterCombat {
        /// The creature whose flag changes.
        guid: ObjectGuid,
        /// The new `m_canEnterCombat`.
        can: bool,
    },
    /// [`EvadeCreature`](Self::EvadeCreature), but only when the creature has a victim — a script
    /// that sends an ogre home only if it is actually fighting. upstream: `if
    /// (creature->GetVictim()) creature->AI()->EnterEvadeMode();`.
    EvadeCreatureIfEngaged(ObjectGuid),
    /// Despawn a specific creature after `delay_ms` — a cinematic actor leaving the scene a beat after
    /// a cue (Rend striding off the Blackrock Spire arena floor before Gyth rides in). A permanent
    /// spawn returns on its respawn clock. upstream: `Creature::ForcedDespawn(delay)`.
    DespawnCreatureAfter {
        /// The creature to despawn.
        guid: ObjectGuid,
        /// The delay before it despawns, in milliseconds.
        delay_ms: u32,
    },
    /// Summon a timed creature of `entry` at the position of gameobject `object`, despawning
    /// `despawn_ms` out of combat. upstream: `SummonCreature` at a spawner's position
    /// (`TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN`).
    SummonCreatureAtObject {
        /// The spawner gameobject to summon at.
        object: ObjectGuid,
        /// The summoned creature's template entry.
        entry: u32,
        /// Out-of-combat despawn delay, in milliseconds.
        despawn_ms: u32,
    },
    /// Summon a timed creature of `entry` at a fixed world `position`, despawning after `despawn_ms`
    /// (regardless of combat). upstream: `SummonCreature` at fixed coordinates
    /// (`TEMPSPAWN_TIMED_DESPAWN`).
    SummonCreatureAt {
        /// The summoned creature's template entry.
        entry: u32,
        /// Where to summon it.
        position: Position,
        /// Timed despawn delay, in milliseconds.
        despawn_ms: u32,
    },
    /// Summon a creature of `entry` at a fixed world `position` (no summoner) that despawns once it
    /// dies or has spent `despawn_ms` out of combat — the Rookery adds and Solakar Flamewreath the
    /// Father Flame sends. upstream: `SummonCreature` at fixed coordinates
    /// (`TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN`).
    SummonCreatureAtOocOrDead {
        /// The summoned creature's template entry.
        entry: u32,
        /// Where to summon it.
        position: Position,
        /// Out-of-combat despawn delay, in milliseconds.
        despawn_ms: u32,
    },
    /// Summon a creature of `entry` at a fixed world `position` (no summoner) that joins the zone's
    /// combat the moment it lands; its corpse is gone `corpse_ms` after it dies, and with `no_loot`
    /// there is nothing to loot on it — the Blackwing Lair egg-room defenders a Monster Generator
    /// spawns. upstream: the generator's summon + `InstanceData::OnCreatureRespawn` →
    /// `SetNoLoot(true)`, `SetCorpseDelay(5)`, `SetInCombatWithZone()`.
    SummonZoneCombatant {
        /// The summoned creature's template entry.
        entry: u32,
        /// Where to summon it.
        position: Position,
        /// How long its corpse lingers after it dies, in milliseconds.
        corpse_ms: u32,
        /// Whether its corpse yields no loot.
        no_loot: bool,
    },
    /// Summon a timed creature of `entry` at a fixed world `position` and start it on its
    /// `creature_movement_template` patrol (`path_id`) on arrival — a summon that paths a scripted
    /// route (the Scholomance entrance-room necrofiend, patrolling its path 0). Like
    /// [`SummonCreatureAt`](Self::SummonCreatureAt) the summon despawns after `despawn_ms`. A
    /// `path_id` with no `(entry, path_id)` template leaves it standing. upstream: `SummonCreature` +
    /// `MotionMaster::MoveWaypoint(path_id)`.
    SummonCreatureOnPath {
        /// The summoned creature's template entry.
        entry: u32,
        /// Where to summon it.
        position: Position,
        /// Timed despawn delay, in milliseconds.
        despawn_ms: u32,
        /// The `creature_movement_template` path id to walk on arrival.
        path_id: u32,
        /// Whether the summon walks its path at run pace. upstream: `SetWalk(false)` before the
        /// `MoveWaypoint`.
        run: bool,
        /// `UNIT_NPC_FLAGS` bits the summon arrives without — an actor whose gossip only opens
        /// once its scripted walk re-adds the flag. upstream: `RemoveFlag(UNIT_NPC_FLAGS, …)` right
        /// after the summon.
        remove_npc_flags: u32,
        /// The creature the summon is made through ([`ObjectGuid::EMPTY`] for none) — its spawner,
        /// what its `GetSpawnerGuid()` answers. upstream: the `WorldObject` whose
        /// `SummonCreature` is called.
        summoner: ObjectGuid,
    },
    /// Summon a dead-despawn creature of `entry` at a fixed world `position` (no summoner) and send
    /// it to `destination` with a point move once the off-task load places it, at the creature's
    /// default gait — Ramstein the Gorger leaving the Slaughterhouse for the square, the Living
    /// Poisons crossing Patchwerk's corridor. upstream: `SummonCreature(…, TEMPSPAWN_DEAD_DESPAWN,
    /// 0)` + `MotionMaster::MovePoint(0, x, y, z)` (+ `ForcedDespawn(despawn_ms)`).
    SummonCreatureMovePoint {
        /// The summoned creature's template entry.
        entry: u32,
        /// Where to summon it (its orientation is its facing).
        position: Position,
        /// The exact point it moves to on arrival.
        destination: (f32, f32, f32),
        /// Forced despawn this many ms after the summon, alive or not (`0` = none: it lingers
        /// until it dies). upstream: `Creature::ForcedDespawn(despawn_ms)` right after the summon.
        despawn_ms: u32,
    },
    /// Summon a creature of `entry` at `position` with a fixed combat reaction state
    /// (`react_state`: 0 passive, 1 defensive, 2 aggressive) and hand its guid back to the map
    /// script via [`MapScript::on_map_summon`] on arrival — for an instance that summons actors
    /// sharing entries with live spawns and must track them to despawn later (the Blackrock Spire
    /// arena spectators: a `REACT_DEFENSIVE` balcony crowd, never engaging, removed when the event
    /// ends). `despawn_ms == 0` is a manual-despawn summon (it lingers until the script despawns it
    /// or it dies). upstream: `SummonCreature(TEMPSPAWN_DEAD_DESPAWN)` + `AI()->SetReactState`.
    SummonReactiveActor {
        /// The summoned creature's template entry.
        entry: u32,
        /// Where to summon it (its orientation is its facing).
        position: Position,
        /// Timed despawn delay in ms (`0` = manual despawn).
        despawn_ms: u32,
        /// The combat reaction state to hold it at (0 passive, 1 defensive, 2 aggressive).
        react_state: u8,
    },
    /// Summon a creature of `entry` at a random navigable point within `spawn_radius` of `spawn`,
    /// then send it to a random navigable point within `move_radius` of `destination` — the
    /// scatter the Murkdeep waves use, dropping each Greymist add near the spawn anchor and running
    /// it out toward the shore so the murlocs fan out instead of stacking. The summon despawns when
    /// killed (a dead-despawn temp summon; no out-of-combat or timed despawn). The move fires once
    /// the off-task template load places the creature, so the script need not know its guid. upstream:
    /// `Creature::SummonCreature(…, TEMPSPAWN_DEAD_DESPAWN)` + `GetRandomPoint` ×2 +
    /// (`SetWalk(false)` when `run`) + `MotionMaster::MovePoint`.
    SummonCreatureScatter {
        /// The summoned creature's template entry.
        entry: u32,
        /// The anchor the spawn point is rolled around.
        spawn: Position,
        /// Radius (yards) of the spawn-point roll.
        spawn_radius: f32,
        /// The anchor the scatter destination is rolled around.
        destination: Position,
        /// Radius (yards) of the destination roll.
        move_radius: f32,
        /// The summon is set running (`SetWalk(false)`) before its move; otherwise it moves at
        /// its default gait.
        run: bool,
    },
    /// Make a stored creature (`caster`) cast `spell` on `target` (a normal, untriggered cast).
    /// The cast is dropped if the caster is no longer a live creature. upstream: an
    /// `InstanceData` method that reaches a stored boss and calls `Creature::CastSpell` (e.g.
    /// `instance_zulgurub::RemoveHakkarPowerStack` → Hakkar casts Hakkar Power Down on himself).
    CreatureCastSpell {
        /// The casting creature's guid (looked up live; must be alive).
        caster: ObjectGuid,
        /// The spell's target guid.
        target: ObjectGuid,
        /// The spell id to cast.
        spell: u32,
    },
    /// Make a stored creature (`caster`) cast `spell` on `target` as a triggered cast — no cast bar,
    /// no cost, none of the cast checks. The cast is dropped if the caster is no longer a live
    /// creature. Blackrock Spire's altar starting Pyroguard Emberseer's growth aura on him.
    /// upstream: an `InstanceData` method calling `Creature::CastSpell(target, spell,
    /// TRIGGERED_OLD_TRIGGERED)` on a stored creature (`DoProcessEmberseerEvent`).
    CreatureCastSpellTriggered {
        /// The casting creature's guid (looked up live; must be alive).
        caster: ObjectGuid,
        /// The spell's target guid.
        target: ObjectGuid,
        /// The spell id to cast.
        spell: u32,
    },
    /// Make the creature that summoned `creature` cast `spell` on itself as a triggered cast — an
    /// instance rewarding a summoned pair's deaths through the trigger that raised them (the
    /// Stratholme Jarien and Sothos Trigger conjuring their winner box). Dropped when `creature` is
    /// not a temporary summon or its spawner is no longer a live creature. upstream:
    /// `if (Unit* spawner = creature->GetSpawner()) spawner->CastSpell(nullptr, spell,
    /// TRIGGERED_OLD_TRIGGERED)` from `InstanceData::OnCreatureDeath`.
    SpawnerCastSpellTriggered {
        /// The summoned creature whose spawner casts (looked up live).
        creature: ObjectGuid,
        /// The spell id to cast.
        spell: u32,
    },
    /// Make a stored creature an active object, keeping the grids within its sight loaded — an
    /// instance's summon that must act with no player near (Mizzle the Crafty's tribute walk,
    /// Nefarian's fly-in). upstream: `SummonCreature(…, asActiveObject = true)` →
    /// `WorldObject::SetActiveObjectState(true)`.
    MakeActiveObject(ObjectGuid),
    /// Make a stored gameobject (`object`) cast `spell` on `target` as a triggered cast — a
    /// gameobject as the spell's caster, the spell's amounts coming from its base points (a
    /// gameobject has no level). It lands at once, unannounced and hidden from the combat log, and
    /// is dropped for a channeled spell. The Blackwing Lair Suppression Devices pulse their
    /// Suppression Aura this way. upstream: `GameObject::CastSpell(nullptr, …,
    /// TRIGGERED_OLD_TRIGGERED)` (`go_ai_suppression`).
    GameObjectCastSpell {
        /// The casting gameobject's guid.
        object: ObjectGuid,
        /// The spell's target guid.
        target: ObjectGuid,
        /// The spell id to cast.
        spell: u32,
    },
    /// Make a stored gameobject (`object`) cast `spell` as a triggered cast with
    /// `temporary_caster` standing in as its unit caster and no explicit victim: the unit's
    /// level, bonuses, friend-or-foe judgement, threat and combat ride the cast, while the object
    /// stays where it is cast FROM (its source-location sweep is centred on the object). Dropped
    /// for a channeled spell. The Dire Maul Dreadsteed ritual objects pulse their auras this way
    /// through the player who lit them. upstream: `GameObject::CastSpell(temporaryCaster, nullptr,
    /// …, TRIGGERED_OLD_TRIGGERED)` → `Spell::SetFakeCaster` (`go_dreadsteed_quest_objects`).
    GameObjectCastSpellAs {
        /// The casting gameobject's guid.
        object: ObjectGuid,
        /// The unit standing in as the cast's caster.
        temporary_caster: ObjectGuid,
        /// The spell id to cast.
        spell: u32,
    },
    /// Make a stored creature self-cast `spell` (triggered) *even while it is a corpse* — a
    /// death-triggered self-cast, the one case the live-caster guard
    /// [`CreatureCastSpell`](Self::CreatureCastSpell) carries (for Hakkar) must not apply. The
    /// Lunar Festival's Omen, having been slain, casts Omen's Moonlight on himself 5 s after death to
    /// summon the Elune's Blessing buff/quest-credit traps for the players who downed him. The cast is
    /// dropped only if the creature has fully left the map. upstream: `world_kalimdor.cpp`'s
    /// `pOmen->CastSpell(pOmen, SPELL_OMEN_MOONLIGHT, TRIGGERED_OLD_TRIGGERED)`, run from the `DONE`
    /// branch after `OnCreatureDeath(NPC_OMEN)` — with no `IsAlive` guard on the dead caster.
    CreatureDeathCast {
        /// The (dead) casting creature's guid; the spell targets the same creature.
        caster: ObjectGuid,
        /// The spell id to self-cast.
        spell: u32,
    },
    /// Force a door/button gameobject (by entry) open or closed and hold it there — no auto-reset,
    /// unlike [`UseDoorOrButton`](Self::UseDoorOrButton). For a barrier an instance toggles by hand
    /// across encounter states (Arlokk's forcefield sealing the chamber while she is engaged).
    /// upstream: `ScriptedInstance::DoUseOpenableObject(entry, apply)`.
    SetDoorOpen {
        /// The door/button gameobject entry.
        entry: u32,
        /// `true` opens it, `false` closes it.
        open: bool,
    },
    /// Blow a door apart and hold it in its wrecked "alternative" state
    /// (`GO_STATE_ACTIVE_ALTERNATIVE`) — the destroyed visual a door takes when something breaches
    /// it, distinct from the plain open of [`SetDoorOpen`](Self::SetDoorOpen). Held with no
    /// auto-reset (the Deadmines Iron Clad Door blasted open by the Defias Cannon). upstream:
    /// `DoUseDoorOrButton(entry, 0, true)` — the `useAlternativeState` flag.
    BlowDoorOpen(u32),
    /// Bring every despawned gameobject spawn of `entry` back now: a spawned-by-default object's
    /// pending respawn is pulled forward (an instance re-arming a single-use object after a wipe —
    /// Arlokk's gong on `FAIL`), and a dormant script-spawned object (negative `spawntimesecs`,
    /// never raised or parked again after looting) is placed for `despawn_secs` (an event reward
    /// chest — the Cache of the Firelord on Majordomo `DONE`, for an `HOUR`). A no-op if nothing
    /// of that entry is despawned, or its game event is not running. upstream:
    /// `ScriptedInstance::DoRespawnGameObject` (`Respawn()` / `SetRespawnTime(timeToDespawn)` +
    /// `Refresh()`).
    RespawnGameObject {
        /// The gameobject entry to respawn.
        entry: u32,
        /// How long a raised dormant script-spawned object stands: the caller's `timeToDespawn`
        /// handed to `SetRespawnTime` — [`DO_RESPAWN_GAMEOBJECT_DEFAULT_SECS`] when upstream's
        /// call passes none, and `0` for no despawn clock at all. A spawned-by-default object
        /// ignores it (it is only pulled forward).
        despawn_secs: u32,
    },
    /// Activate a specific DB creature spawn (by its `creature.guid`) the instance kept dormant at
    /// load ([`MapScript::inactive_spawn_ids`]) — an inactive spawn an event reveals (the Deadmines
    /// Defias reinforcement patrols, sprung when their wing boss dies). A no-op if the spawn is not
    /// dormant (already activated, or never declared inactive). upstream:
    /// `WorldObject::SpawnCreature(dbGuid, instance)` on a `spawnFlags`-disabled spawn.
    ActivateCreatureSpawn {
        /// The DB spawn guid (`creature.guid`) to bring into the world.
        spawn_id: u32,
    },
    /// Send the living creature of DB spawn `spawn_id` to the door of `door_entry`, running or
    /// walking — the Deadmines Iron Clad Door's three guards answering the cannon. A no-op if the
    /// spawn is not up (dead, or of a pool that rolled none) or the door is not on the map.
    /// upstream: `instance->GetCreature(GUID_PREFIX + i)` +
    /// `MotionMaster::MovePoint(0, door, FORCED_MOVEMENT_RUN | FORCED_MOVEMENT_WALK, true)`.
    MoveCreatureSpawnToDoor {
        /// The DB spawn guid (`creature.guid`).
        spawn_id: u32,
        /// The door's `gameobject_template` entry.
        door_entry: u32,
        /// `FORCED_MOVEMENT_RUN` when set, else `FORCED_MOVEMENT_WALK`.
        run: bool,
    },
    /// Send every living creature of `entry` within `radius` of `anchor` running to `dest` — a
    /// spawn-group rush to a point (the Deadmines Defias Pirates charging the breached Iron Clad Door
    /// when the cannon blows it). A no-op if `anchor` has left the map. upstream:
    /// `GetCreatureListWithEntryInGrid(anchor, entry, radius)` + each `MotionMaster::MovePoint(dest)`.
    RushCreaturesToPoint {
        /// The creature template entry to rush.
        entry: u32,
        /// The creature the search is centred on (the Deadmines rush centres on Mr. Smite).
        anchor: ObjectGuid,
        /// The search radius, in yards.
        radius: f32,
        /// The point the rushers run to.
        dest: (f32, f32, f32),
    },
    /// Reward every living player on the map: clear the `remove_aura` aura (`0` = skip), grant a kill
    /// credit for `kill_credit_npc` (`0` = skip — only players with that objective open advance), and
    /// cast `cast_spell` on them (`0` = skip). The instance-side counterpart of an `InstanceData`
    /// looping `instance->GetPlayers()` to reward a timed-event success (Stratholme's Baron run / the
    /// Ysida rescue). upstream: the `SetData` arm iterating the map's players.
    RewardMapPlayers {
        /// An aura to strip from each player (`0` = none).
        remove_aura: u32,
        /// The creature whose kill credit to grant (`0` = none).
        kill_credit_npc: u32,
        /// A spell each player casts on themselves, triggered (`0` = none). upstream:
        /// `CastSpell(player, spell, TRIGGERED_OLD_TRIGGERED)`.
        cast_spell: u32,
    },
    /// Fire `target`'s [`CreatureScript::on_notify`] with `sender`/`event` — the instance signalling
    /// a boss's AI (the guid-typed `SendAIEvent` an `InstanceData` makes; e.g. Ahn'Qiraj's bug trio,
    /// where each bug's death tells the survivors to heal and — on the second — to drop their death
    /// prevention). upstream: `InstanceData` → `Creature::AI()->SendAIEvent`.
    NotifyCreature {
        /// The creature whose `on_notify` to fire.
        target: ObjectGuid,
        /// The event's sender (the `invoker`, e.g. the just-consumed bug). May be `EMPTY`.
        sender: ObjectGuid,
        /// The event code (here also carries the bug-trio death count).
        event: u32,
    },
    /// Walk a stored creature to a point, firing its `on_movement_inform(POINT_MOTION_TYPE,
    /// point_id)` on arrival. upstream: an `InstanceData` method moving a stored boss (e.g.
    /// `instance_zulgurub` sending Bloodlord Mandokir downstairs on `TYPE_OHGAN == SPECIAL`).
    CreatureMoveToPoint {
        /// The creature to move.
        guid: ObjectGuid,
        /// Destination X.
        x: f32,
        /// Destination Y.
        y: f32,
        /// Destination Z.
        z: f32,
        /// The point id reported back to the creature's movement-inform hook on arrival.
        point_id: u32,
    },
    /// A `dbscripts` `SCRIPT_COMMAND_MOVEMENT` (20) row with no flags, run natively by a map
    /// script: switches a stored creature's movement generator to `movement_type` (`2` =
    /// `WAYPOINT_MOTION_TYPE`, its default path for `param` 0), skipped while the creature is in
    /// combat — Gahz'rilla starting his walk out of the pool one second after he surfaces.
    /// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_MOVEMENT` (:2277-2387)
    /// → `MotionMaster::MoveWaypoint`.
    CreatureMovement {
        /// The creature to move.
        guid: ObjectGuid,
        /// The `MovementGeneratorType` to switch to.
        movement_type: u32,
        /// The path id (path types) or wander radius (`RANDOM_MOTION_TYPE`).
        param: u32,
    },
    /// Send a stored creature walking its `waypoint_data` path, firing its
    /// `on_movement_inform(WAYPOINT_MOTION_TYPE, point)` on arrival at the path end — the
    /// `MapScript` analogue of [`CreatureScript::walk_waypoints`]. For a map-script that drives a
    /// scripted creature along its path on a cue (Short John Mithril walking the Gurubashi Arena
    /// on the chest-event start). upstream: `MotionMaster::MoveWaypoint`.
    CreatureMoveWaypoint {
        /// The creature to send along its waypoint path.
        guid: ObjectGuid,
    },
    /// Send every live creature of a DB spawn group into zone combat — the way an event wakes a
    /// pre-placed, idle wave and throws it at the raid (Rajaxx's army marching in wave by wave).
    /// upstream: `instance->GetCreatures(stringId)` → `SetInCombatWithZone()` + `AttackClosestEnemy()`
    /// on each member.
    SetSpawnGroupInCombat {
        /// The `spawn_group` id whose live members to engage.
        group_id: u32,
    },
    /// Turn a stored creature hostile (a temporary faction swap) and throw it at the zone's players
    /// — the instance waking a pre-placed neutral actor for a sequenced fight (the BRD Tomb of the
    /// Seven calling its next dwarf hostile, one per round). A no-op if the creature is dead.
    /// upstream: `Creature::SetFactionTemporary(faction, flags)` + `AI()->AttackStart(…)`.
    EngageCreature {
        /// The creature to turn hostile and engage.
        guid: ObjectGuid,
        /// The hostile faction template to swap it to.
        faction: u32,
        /// The swap's `TEMPFACTION_*` restore / toggle mask.
        flags: u32,
    },
    /// Make a living creature begin attacking a specific `victim` — a targeted `AttackStart`, unlike
    /// [`EngageCreature`](Self::EngageCreature) (which aggroes zone players). For an instance that
    /// looses already-hostile creatures onto a particular boss (the Dire Maul Highborne summoners
    /// assailing Immol'thar). upstream: `Creature::AI()->AttackStart(victim)`.
    CreatureAttackCreature {
        /// The attacking creature's guid (must be alive).
        attacker: ObjectGuid,
        /// The creature to attack (must still be on the map).
        victim: ObjectGuid,
    },
    /// Rewrite a stored creature's faction for good, without engaging it. A no-op if the creature
    /// is dead. upstream: a permanent `Unit::setFaction` from an `InstanceData` arm (the Scarlet
    /// Monastery Ashbringer event's crusaders).
    SetCreatureFaction {
        /// The creature whose faction to swap.
        guid: ObjectGuid,
        /// The faction template to apply.
        faction: u32,
    },
    /// Give a stored creature a temporary faction without engaging it: the instance turning a crowd
    /// hostile so it aggroes on sight (the Grim Guzzler patrons rising against the party when
    /// Plugger dies), or a boss's surviving guards friendly. `flags` is the `TEMPFACTION_*` mask —
    /// the restore events and the unit-flag toggles. upstream: `Creature::SetFactionTemporary`.
    SetCreatureFactionTemporary {
        /// The creature whose faction to swap.
        guid: ObjectGuid,
        /// The faction template to apply.
        faction: u32,
        /// The `TEMPFACTION_*` restore / toggle mask.
        flags: u32,
    },
    /// Set or clear a `UNIT_FIELD_FLAGS` bit on a stored creature — the instance holding a pre-placed
    /// actor inert (`UNIT_FLAG_UNINTERACTIBLE`, so the aggro scan skips it) until an event frees it
    /// (the BRD Relic Vault constructs, locked until the twelve coffer doors are opened). upstream:
    /// `Creature::SetFlag` / `RemoveFlag(UNIT_FIELD_FLAGS, …)`.
    SetCreatureUnitFlag {
        /// The creature whose flag to change.
        guid: ObjectGuid,
        /// The `UNIT_FIELD_FLAGS` bit mask.
        flag: u32,
        /// `true` sets the bit, `false` clears it.
        on: bool,
    },
    /// Set a stored creature's default gait — walking or running — before the instance moves it
    /// (Wolf Master Nandos charging down once his pack is dead). upstream:
    /// classic/src/game/Entities/Creature.cpp `Creature::SetWalk(enable, asDefault = true)`.
    SetCreatureWalk {
        /// The creature whose gait to set.
        guid: ObjectGuid,
        /// `true` walks, `false` runs.
        walk: bool,
    },
    /// Send a stored creature walking its `script_waypoint` path `pathid` with no escorting player —
    /// the instance setting a guard in motion (BRD's Phalanx marching to bar the Grim Guzzler door
    /// when Plugger dies). The creature's `waypoint_reached` hook fires at each point. upstream: an
    /// `InstanceData` reaching a stored creature's `npc_escortAI` and calling
    /// `Start(run, nullptr, nullptr, instantRespawn)`.
    StartEscort {
        /// The creature to send along its path.
        guid: ObjectGuid,
        /// The `script_waypoint` path id (0 = the creature's default path).
        pathid: u32,
        /// The `Start` gait / instant-respawn flags.
        start: EscortStart,
    },
    /// Make one *specific* creature (by guid) speak `script_texts` line `text_id` — the guid-typed
    /// counterpart of [`MonsterScriptText`](Self::MonsterScriptText), for when the speaker is one of
    /// many sharing an entry and only its own guid disambiguates it (the BRD bar patrol's Fireguard
    /// Destroyer, a freshly summoned copy of a 45-strong static entry). upstream: `DoScriptText` on a
    /// stored/summoned `Creature*` rather than a `GetSingleCreatureFromStorage` lookup.
    MonsterScriptTextGuid {
        /// The speaking creature's guid (looked up live; a no-op if it has despawned).
        guid: ObjectGuid,
        /// The `script_texts` line id (`DoScriptText` argument).
        text_id: i32,
    },
    /// Make the first live creature of `entry` speak `broadcast_text` line `text_id` — the
    /// positive-id (`DoBroadcastText`) counterpart of [`MonsterScriptText`](Self::MonsterScriptText),
    /// for instance dialogue whose lines come from the `broadcast_text` table (Naxxramas' Four
    /// Horsemen taunting each other when Gothik falls). upstream: `DoBroadcastText` on a stored
    /// `Creature*`.
    MonsterBroadcastText {
        /// The speaking creature's template entry.
        entry: u32,
        /// The `broadcast_text` line id.
        text_id: u32,
    },
    /// Play a one-shot emote on a stored creature — a cinematic actor gesturing (Archmage Arugal
    /// pointing/laughing through his Shadowfang intro). upstream: `Creature::HandleEmote`.
    CreatureEmoteGuid {
        /// The creature to emote.
        guid: ObjectGuid,
        /// The `EMOTE_ONESHOT_*` id.
        emote: u32,
    },
    /// Turn a stored creature to face another — a cinematic actor addressing a target (Arugal turning
    /// to the dying Vincent). upstream: `Unit::SetFacingToObject`.
    SetCreatureFacingTo {
        /// The creature to turn.
        guid: ObjectGuid,
        /// The creature/object it faces.
        target: ObjectGuid,
    },
    /// Turn a stored creature in place to a fixed world orientation — a cinematic actor pivoting to
    /// a scripted heading (Warchief Rend Blackhand turning to face the Blackrock Spire arena as Lord
    /// Victor Nefarius opens the show). Unlike [`SetCreatureFacingTo`](Self::SetCreatureFacingTo)
    /// there is no target to aim at: the angle comes straight from the script's location table.
    /// upstream: `Unit::SetFacingTo(float)`.
    SetCreatureFacing {
        /// The creature to turn.
        guid: ObjectGuid,
        /// The world orientation to face, in radians.
        orientation: f32,
    },
    /// Show or hide a stored creature client-side — an instance revealing/concealing a cinematic
    /// actor (Shadowfang Keep's Archmage Arugal appearing over Fenrus's altar, then vanishing).
    /// upstream: `Creature::SetVisibility(VISIBILITY_ON/OFF)`.
    SetCreatureVisible {
        /// The creature to show or hide.
        guid: ObjectGuid,
        /// `true` reveals it, `false` hides it.
        visible: bool,
    },
    /// Set a stored creature's stand state (`UNIT_STAND_STATE_*`: 0 stand, 8 kneel, …) — an instance
    /// posing pre-placed actors during a cinematic (Naxxramas' Worshippers rising from and kneeling
    /// back to their worship of Grand Widow Faerlina). upstream: `Creature::SetStandState`.
    SetCreatureStandState {
        /// The creature to pose.
        guid: ObjectGuid,
        /// The `UNIT_STAND_STATE_*` value.
        state: u8,
    },
    /// Set a stored creature's looping emote state (`UNIT_NPC_EMOTESTATE`); `0` stops whatever it
    /// was playing. upstream: `Unit::HandleEmote` with a state emote, or with `EMOTE_ONESHOT_NONE`
    /// (`HandleEmoteState(0)`) — the Grim Guzzler patrons dropping their drinks as they rise.
    SetCreatureEmoteState {
        /// The creature whose emote state to set.
        guid: ObjectGuid,
        /// The `EMOTE_STATE_*` value (`0` = none).
        emote_state: u32,
    },
    /// Set a stored creature wandering randomly within `radius` yards of where it currently stands —
    /// the guid-typed instance counterpart of the AI's own `wander_around`, for an event that loosens
    /// a knot of pre-placed actors to mill about (the Scholomance Dawn Gambit students). Replaces any
    /// waypoint patrol in flight; a no-op if the creature is dead or gone. upstream:
    /// `MotionMaster::MoveRandomAroundPoint(GetPositionX(), …, radius)`.
    CreatureWanderAround {
        /// The creature to set wandering (looked up live for its current position).
        guid: ObjectGuid,
        /// The wander radius in yards.
        radius: f32,
    },
    /// Near-teleport a stored creature to a fixed point (a blink — destroy then recreate at the new
    /// spot). For an instance repositioning a stored actor into an event (Stratholme teleporting
    /// Aurius from the Chapel into the Slaughterhouse to fight the Baron). upstream:
    /// `Creature::NearTeleportTo`.
    TeleportCreature {
        /// The creature to relocate.
        guid: ObjectGuid,
        /// The destination.
        x: f32,
        /// The destination.
        y: f32,
        /// The destination.
        z: f32,
        /// The facing at the destination.
        orientation: f32,
    },
    /// Remove `spell`'s aura from a stored creature — an instance ending a channel/buff it started
    /// (the Faerlina Worshippers dropping their Dark Channeling as they kneel). upstream:
    /// `Creature::RemoveAurasDueToSpell`.
    RemoveCreatureAura {
        /// The creature to clear the aura from.
        guid: ObjectGuid,
        /// The aura's spell id.
        spell: u32,
    },
    /// Swap a stored creature's `creature_template` entry in place (model / faction / stats / name),
    /// keeping its guid — the instance transforming a held actor when an event fires (Dire Maul's
    /// Old Ironbark redeemed into Ironbark the Redeemed once Zevrim Thornhoof dies). upstream:
    /// `Creature::UpdateEntry` on a `GetSingleCreatureFromStorage` target.
    MorphCreature {
        /// The creature to transform (its guid is preserved).
        guid: ObjectGuid,
        /// The new `creature_template` entry to adopt.
        entry: u32,
    },
    /// Write a per-map worldstate variable (the `VariableManager`, not a client HUD field) — the
    /// server-side value spawn-group gates read (the STV Bloodscalp randomization re-rolling
    /// `330001`/`330002` so a different wave is eligible next). upstream:
    /// `InstanceData::GetVariableManager().SetVariable(id, value)`.
    SetWorldStateVariable {
        /// The variable id (a custom worldstate id like `330001`).
        id: i32,
        /// The value to store.
        value: i32,
    },
    /// Set or clear `GAMEOBJECT_FLAGS` bits on every live gameobject of `entry`, announcing the
    /// change to nearby clients — the instance locking or unlocking an interactable outside the
    /// door-state verbs (clearing `GO_FLAG_NO_INTERACT` 0x10 from the BRD Secret Safe on the vault's
    /// `DONE`, holding the Dire Maul West Library door untouchable for a North-first group, patching
    /// `GO_FLAG_LOCKED` 0x02 onto Stratholme's gauntlet gate at create). upstream flips the one
    /// stored guid per entry; an entry with several live spawns (the Sunken Temple flames are four
    /// distinct entries, but a shared-entry set would loop its guid list) is swept whole — the same
    /// collapse as [`RespawnGameObject`](Self::RespawnGameObject). upstream:
    /// `ScriptedInstance::DoToggleGameObjectFlags` (`SetFlag`/`RemoveFlag(GAMEOBJECT_FLAGS, …)`).
    SetGameObjectFlag {
        /// The gameobject entry whose live spawns change.
        entry: u32,
        /// The `GO_FLAG_*` bit mask to set or clear.
        flag: u32,
        /// `true` sets the bits, `false` clears them.
        on: bool,
    },
    /// Despawn every live gameobject of `entry` now — an event sweeping its leftover props off the
    /// floor (Naxxramas' Kel'Thuzad trigger vanishing once his encounter starts, BWL's Drakonid
    /// Bones cleaned up on a phase-two wipe). A normal spawn returns on its respawn clock; a
    /// script-spawned object (negative `spawntimesecs`) parks dormant until the next
    /// [`RespawnGameObject`](Self::RespawnGameObject). upstream: the instance forcing
    /// `GameObject::SetLootState(GO_JUST_DEACTIVATED)` on its stored guid(s).
    DespawnGameObject {
        /// The gameobject entry whose live spawns despawn.
        entry: u32,
    },
    /// Set or clear `UNIT_NPC_FLAGS` bits on a stored creature, announcing them — the instance
    /// gating an actor's questgiver/gossip cursor during an event (Stratholme's Ysida stripped of
    /// `UNIT_NPC_FLAG_QUESTGIVER | UNIT_NPC_FLAG_GOSSIP` while caged, restored when the Baron run
    /// succeeds). upstream: `Creature::SetFlag` / `RemoveFlag(UNIT_NPC_FLAGS, …)` from an
    /// `InstanceData` arm.
    SetCreatureNpcFlags {
        /// The creature whose npc flags change.
        guid: ObjectGuid,
        /// The `UNIT_NPC_FLAG_*` bit mask.
        flags: u32,
        /// `true` sets the bits, `false` clears them.
        on: bool,
    },
}

/// The state of the player crossing an area trigger that a [`MapScript::on_area_trigger`] gates
/// on. upstream: the `Player*` a `pAreaTrigger` script reads (`IsAlive()`, `IsGameMaster()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AreaTriggerPlayer {
    /// `Unit::IsAlive` — a released ghost is not alive.
    pub alive: bool,
    /// `Player::IsGameMaster` — GM mode is on.
    pub game_master: bool,
}

impl AreaTriggerPlayer {
    /// A living player out of GM mode — the crossing every gated script answers.
    pub const LIVING: Self = Self {
        alive: true,
        game_master: false,
    };

    /// The common `pAreaTrigger` gate, `!IsGameMaster() && IsAlive()`.
    #[must_use]
    pub fn living_non_gm(self) -> bool {
        self.alive && !self.game_master
    }
}

/// A native map script: cross-script shared state for one map, addressed by data slot
/// (`uiType`). Continent-wide quest events and instance encounters coordinate through it — one
/// script raises a slot, another polls it; the map drives the spawn hooks and applies the door
/// effects a slot transition queues.
///
/// upstream: `ScriptedMap`/`ScriptedInstance` (`InstanceData`'s `SetData`/`GetData`/
/// `OnCreatureCreate`/`OnObjectCreate`), bound per map via the `GetInstanceData` script callback.
pub trait MapScript: Send {
    /// Stores `value` into slot `kind`, applying any per-slot transition logic (a counter
    /// slot may turn a raised `SPECIAL` into `DONE`) and queuing door effects. upstream:
    /// `InstanceData::SetData`.
    fn set_data(&mut self, kind: u32, value: u32);
    /// Reads slot `kind`. upstream: `InstanceData::GetData`.
    fn get_data(&self, kind: u32) -> u32;
    /// Hands a boss one of the instance's stored actor guids, selected by `_kind` — the guid-typed
    /// counterpart of [`get_data`](Self::get_data), since data slots only carry `u32`. Default:
    /// none. upstream: an `InstanceData` accessor a boss calls (Arlokk's
    /// `SelectRandomPantherTrigger(left/right)`).
    fn select_guid(&self, _kind: u32) -> Option<ObjectGuid> {
        None
    }
    /// Hands a boss *all* of the instance's stored guids of a given `_kind` — the plural counterpart
    /// of [`select_guid`](Self::select_guid), for an actor class the instance keeps a collection of
    /// rather than a single guid (Ossirian's ring of crystal-weakness triggers). Default: empty.
    /// upstream: `InstanceData::GetCreatureGuidVectorFromStorage`.
    fn select_guids(&self, _kind: u32) -> Vec<ObjectGuid> {
        Vec::new()
    }
    /// A creature of `entry` (guid `_guid`) just spawned at `_position` (initial load or event
    /// placement), letting the script tally encounter participants and remember key actor guids
    /// (a boss, a trigger) — splitting them by where they stand when needed (Zul'Gurub's panther
    /// triggers, sorted left/right by their Y). upstream: `InstanceData::OnCreatureCreate`.
    fn on_creature_create(&mut self, _entry: u32, _guid: ObjectGuid, _position: Position) {}
    /// A gameobject of `entry` (guid `_guid`) just spawned, letting the script pre-open a door for
    /// an encounter already completed, or summon from a spawner. upstream:
    /// `InstanceData::OnObjectCreate`.
    fn on_object_create(&mut self, _entry: u32, _guid: ObjectGuid) {}
    /// The richer counterpart of [`on_object_create`](Self::on_object_create), also carrying where
    /// the gameobject stands — for an instance that later measures its actors against the object
    /// (Blackrock Depths' bar patrons reacting only within 18 yards of the keg Rocknot shatters).
    /// Fires immediately after `on_object_create` for the same spawn. Default: nothing. upstream:
    /// `InstanceData::OnObjectCreate` reading the `GameObject*`'s position later through its
    /// stored guid.
    fn on_object_create_at(&mut self, _entry: u32, _guid: ObjectGuid, _position: Position) {}
    /// A player used a gameobject of `_entry` (guid `_guid`), letting the instance remember who lit
    /// one of its interactive objects (the Dire Maul Dreadsteed ritual bell/candle/wheel buffing the
    /// player who activated it). Fires after the object's own use handler. Default: nothing.
    /// upstream: `GameObjectAI::OnUse` reaching into the `InstanceData`.
    fn on_object_use(&mut self, _entry: u32, _guid: ObjectGuid, _user: ObjectGuid) {}
    /// A creature of `entry` (guid `_guid`) died on the map, letting the script react (a trigger
    /// NPC's line, tracking a minion to respawn). upstream: `InstanceData::OnCreatureDeath`.
    fn on_creature_death(&mut self, _entry: u32, _guid: ObjectGuid) {}
    /// A player (`_player`) entered the instance map (placed and ready). `_quest_status` answers the
    /// entering player's status for any quest id (`quests::status` values), so the script can gate an
    /// entry effect on the player's quest progress — the Deadmines Mysterious Chest respawns for a
    /// player whose `QUEST_FORTUNE_AWAITS` is complete-but-unrewarded (a quest left `COMPLETE` in the
    /// log is by definition not yet turned in). Fires once per map entry (login or teleport-in), after
    /// `on_object_create` has placed the instance's objects. Default: nothing. upstream:
    /// `InstanceData::OnPlayerEnter`.
    fn on_player_enter(&mut self, _player: ObjectGuid, _quest_status: &dyn Fn(u32) -> u8) {}
    /// The richer counterpart of [`on_player_enter`](Self::on_player_enter), also carrying where
    /// the player entered (`_position`, read after placement) — for the instance whose entry
    /// reaction depends on *which* entrance was used (Dire Maul deciding North-before-West by
    /// whether the player stands within 20 yd 2D of the North entrance). Fires immediately after
    /// `on_player_enter` for the same entry; a script implements whichever of the two matches its
    /// needs (never both for the same reaction — the same split as
    /// [`on_creature_death`](Self::on_creature_death)/[`on_creature_killed`](Self::on_creature_killed)).
    /// Default: nothing. upstream: `InstanceData::OnPlayerEnter` reading the entering `Player*`'s
    /// position (`instance_dire_maul::OnPlayerEnter`'s `IsWithinDist2d`).
    fn on_player_enter_at(
        &mut self,
        _player: ObjectGuid,
        _position: Position,
        _quest_status: &dyn Fn(u32) -> u8,
    ) {
    }
    /// A player (`_player`) is leaving this map — logout, teleport-out, or a battleground port,
    /// fired while the player is still placed (so a queued effect can still reach them, e.g.
    /// stripping Dire Maul's King of the Gordok aura so the crown does not leak into a fresh
    /// tribute run). Default: nothing. upstream: `InstanceData::OnPlayerLeave` (fired from
    /// `Map::Remove(Player*)`).
    fn on_player_leave(&mut self, _player: ObjectGuid) {}
    /// A creature of `_entry` (guid `_guid`)'s corpse just left the map — its decay timer fired
    /// (natural decay, or the accelerated decay after looting/skinning), ahead of its respawn.
    /// `_position` is where the corpse lay; it is included because the creature is already off the
    /// map when the hook runs, so the script cannot look it up (Blackrock Spire summons Finkle
    /// Einhorn out of The Beast's skinned corpse at that spot). Not fired for a scripted forced
    /// despawn. Default: nothing. upstream: `InstanceData::OnCreatureDespawn` (fired from
    /// `Creature::RemoveCorpse`).
    fn on_creature_corpse_removed(&mut self, _entry: u32, _guid: ObjectGuid, _position: Position) {}
    /// The DB creature spawn-guids (`creature.guid`) the instance keeps dormant at load, to reveal by
    /// hand with [`MapEffect::ActivateCreatureSpawn`] — spawns upstream marks inactive and an event
    /// springs (the Deadmines Defias reinforcement patrols, each wing's pair/triple loosed when its
    /// boss dies). Consulted once as the map's creatures load. Default: none. upstream: the
    /// `spawnFlags`-disabled spawns activated by `WorldObject::SpawnCreature(dbGuid, instance)`.
    fn inactive_spawn_ids(&self) -> &'static [u32] {
        &[]
    }
    /// A creature the instance summoned via [`MapEffect::SummonReactiveActor`] (`entry`/`guid`) just
    /// arrived — the way the script learns the guids of actors it summoned whose entries collide with
    /// live spawns (so `on_creature_create` can't disambiguate them), to despawn them later (the
    /// Blackrock Spire arena spectators removed when the event ends). Default: nothing. upstream: the
    /// `m_lStadiumSpectatorsGUIDList.push_back(pSpectator->GetObjectGuid())` after the summon.
    fn on_map_summon(&mut self, _entry: u32, _guid: ObjectGuid) {}
    /// The richer counterpart of [`on_creature_death`](Self::on_creature_death), for the continent
    /// map scripts whose `OnCreatureDeath` reads more of the dead `Creature*` than its entry/guid:
    /// the `_killer`, whether it was a [temporary summon](Self::on_creature_death) rather than a
    /// world spawn (`_is_temporary_summon`), and where it fell (`_position`). The Darkshore Murkdeep
    /// escalation needs all three — it advances its kill tally **only** for the summoned Greymist
    /// adds (so a world-spawned Coastrunner's death does not), and summons the next wave scattered
    /// around the dead add's resting place. Fires immediately after `on_creature_death` for the same
    /// death, so a script implements whichever of the two matches its needs (never both for the same
    /// reaction). Default: nothing. upstream: the `world_kalimdor` map script's
    /// `OnCreatureDeath(Creature*)` reading `IsTemporarySummon()` / `GetPosition()`.
    fn on_creature_killed(
        &mut self,
        _entry: u32,
        _guid: ObjectGuid,
        _killer: ObjectGuid,
        _is_temporary_summon: bool,
        _position: Position,
    ) {
    }
    /// A creature of `entry` (guid `_guid`) evaded — reset to its spawn after losing its targets (a
    /// wipe). Lets the script unwind what an in-progress sub-event set up, so a fresh attempt is not
    /// blocked (Gandling's portal gate reopening when its Risen Guardians reset, Zul'Gurub's wipe
    /// respawns). Default: nothing. upstream: `InstanceData::OnCreatureEvade`.
    fn on_creature_evade(&mut self, _entry: u32, _guid: ObjectGuid) {}
    /// A creature of `entry` (guid `_guid`) just respawned (stood back up on its timer or was
    /// re-spawned by a script/pool/group), letting the instance re-place it for the current event
    /// state — Stratholme relocates a respawned Barthilas to the throne once his run has started,
    /// and resets the Jarien/Sothos kill flags. Fired at the same point as the creature-linking
    /// RESPAWN event. Default: nothing. upstream: `InstanceData::OnCreatureRespawn`.
    fn on_creature_respawn(&mut self, _entry: u32, _guid: ObjectGuid) {}
    /// A creature of `entry` (guid `_guid`) just entered combat (its first aggro), letting the
    /// instance start an event keyed on a boss being engaged rather than killed (the BRD Iron Hall
    /// rousing its stone guardians the moment Magmus is pulled, the BRS Emberseer door sealing when
    /// an Incarcerator aggroes). Default: nothing. upstream: `InstanceData::OnCreatureEnterCombat`.
    fn on_creature_enter_combat(&mut self, _entry: u32, _guid: ObjectGuid) {}
    /// A player crossed area-trigger volume `_trigger`, letting the instance fire a one-shot intro
    /// yell or start an event. The crossing reaches the script whatever the player's state; each
    /// script applies its own upstream gate to `_player` (most skip a dead player or a GM, the
    /// Ring of Law only a GM). Default: nothing. upstream: a `pAreaTrigger` script that calls into
    /// the `InstanceData` (`AreaTrigger_at_zulgurub` → `DoYellAtTriggerIfCan`).
    fn on_area_trigger(&mut self, _trigger: u32, _player: AreaTriggerPlayer) {}
    /// Whether one of this instance's encounters is being fought right now — the question the
    /// area-trigger lock ladder asks before it lets anyone else in, so a raid mid-boss is not joined
    /// by a latecomer (`AREA_LOCKSTATUS_ZONE_IN_COMBAT`). Only the instances whose upstream script
    /// overrides it answer anything but `false`; a dungeon with no override is never "in combat" for
    /// this purpose however hard its trash is being fought. A read-only query — no map effects.
    /// Default: never in progress.
    /// upstream: classic/src/game/Maps/InstanceData.h [`InstanceData::IsEncounterInProgress`]
    fn is_encounter_in_progress(&self) -> bool {
        false
    }
    /// Whether the instance vetoes the *teleport* area-trigger `_trigger` — a `true` return blocks
    /// the DB `areatrigger_teleport` port for a gate the encounter progress has not opened yet
    /// (Naxxramas' Frostwyrm Lair teleporter 4156 stays shut until Thaddius, Loatheb, Maexxna and
    /// the Four Horsemen are all down). A read-only query — no map effects. Default: never veto.
    /// upstream: a `pAreaTrigger` script returning `true` to suppress the default teleport.
    fn veto_area_trigger_teleport(&self, _trigger: u32) -> bool {
        false
    }
    /// A gameobject of `_entry` (guid `_guid`) changed loot state to `_state` (one of
    /// [`go_loot_state`]), driven by `_user` (the player who looted/used it, or `EMPTY` when the
    /// change is system-driven — a respawn-ready flip, a despawn). Lets the instance react to a
    /// chest being emptied or a door's button arming. Fires after the object's own state handler.
    /// Default: nothing. upstream: `GameObjectAI::OnLootStateChange` (`GameObject::SetLootState`).
    fn on_loot_state_change(
        &mut self,
        _entry: u32,
        _guid: ObjectGuid,
        _state: u8,
        _user: ObjectGuid,
    ) {
    }
    /// The last live member of creature spawn-group `_group_id` just left the map (its wave was wiped
    /// or stood down), with `_worldstate_condition` the group's `worldstate` gate id (`0` if ungated).
    /// Lets a continent/instance map-script re-roll the worldstate that gates which wave spawns next —
    /// the STV Bloodscalp randomization re-picks `330001`/`330002` keyed off the despawned group's
    /// condition. Fires once per group, on the transition to zero live members. Default: nothing.
    /// upstream: `InstanceData::OnCreatureGroupDespawn` (fired from `CreatureGroup::RemoveObject` once
    /// `m_objects.empty()`), keyed off `GetGroupEntry().WorldStateCondition` / `GetGroupId()`.
    fn on_creature_group_despawn(&mut self, _group_id: u32, _worldstate_condition: u32) {}
    /// A game event (`_event_id`) just started (`_activate == true`) or stopped
    /// (`_activate == false`); `_resume` is true when an already-active event was re-applied on
    /// startup rather than freshly toggled. Lets a continent/instance map-script react to seasonal
    /// or scripted events (spawning event actors, opening an arena). Default: nothing. upstream:
    /// `UnitAI::OnEventHappened` / `GameObjectAI::OnEventHappened` (dispatched by `GameEventMgr`).
    fn on_event_happened(&mut self, _event_id: u16, _activate: bool, _resume: bool) {}
    /// Advances the script's own timers by `diff` ms each world tick (for instances that spawn or
    /// act on a clock). Default: nothing. upstream: `InstanceData::Update`.
    fn update(&mut self, _diff: u32) {}
    /// Drains the [`MapEffect`]s queued by the most recent hook call. Default: none.
    fn take_effects(&mut self) -> Vec<MapEffect> {
        Vec::new()
    }

    /// Answers a `CONDITION_INSTANCE_SCRIPT` check: whether the script-defined `condition_id` holds
    /// for this instance's current state (e.g. which Dire Maul tribute bosses are still alive, gating
    /// the Gordok Tribute loot). The default `false` matches the upstream base method, which logs and
    /// rejects any instance that does not answer the id — so a `CONDITION_INSTANCE_SCRIPT` on an
    /// instance whose script is unported (or unscripted) fails closed. upstream:
    /// `InstanceData::CheckConditionCriteriaMeet`.
    fn check_condition_criteria_meet(&self, _condition_id: u32) -> bool {
        false
    }

    /// The encounter-state slots a saved raid persists to `instance.data`, so its downed bosses and
    /// opened doors survive a server restart, or `None` for a map that is never saved (5-man
    /// dungeons, unscripted maps). upstream: `InstanceData::Save` serializing `m_auiEncounter`.
    fn persisted_state(&self) -> Option<Vec<u32>> {
        None
    }

    /// Restores the encounter slots read back from `instance.data` at map (re)creation. An encounter
    /// left mid-fight when the server stopped has already been reset to [`ENCOUNTER_NOT_STARTED`] by
    /// [`decode_instance_data`]; doors re-derive their state from the restored slots as their
    /// gameobjects spawn ([`on_creature_create`](Self::on_object_create)). Default: nothing.
    /// upstream: `InstanceData::Load`.
    fn restore_state(&mut self, _slots: &[u32]) {}
}

/// Serializes encounter-state slots as the space-separated decimal string stored in `instance.data`.
/// upstream: `InstanceData::Save`'s `std::ostringstream` of `m_auiEncounter`.
#[must_use]
pub fn encode_instance_data(slots: &[u32]) -> String {
    let mut out = String::new();
    for (i, slot) in slots.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{slot}");
    }
    out
}

/// Parses `instance.data` back into encounter slots, resetting any slot that was mid-fight
/// ([`ENCOUNTER_IN_PROGRESS`]) to [`ENCOUNTER_NOT_STARTED`] — an interrupted encounter restarts on
/// the next entry. Unparsable tokens become `NOT_STARTED`. upstream: `InstanceData::Load`'s
/// `IN_PROGRESS → NOT_STARTED` clamp.
#[must_use]
pub fn decode_instance_data(data: &str) -> Vec<u32> {
    data.split_whitespace()
        .map(|token| match token.parse::<u32>() {
            Ok(value) if value != ENCOUNTER_IN_PROGRESS => value,
            _ => ENCOUNTER_NOT_STARTED,
        })
        .collect()
}

/// Builds a map script instance; registered per map id.
pub type MapScriptConstructor = fn() -> Box<dyn MapScript>;

/// How one spell id resolves to its [`SpellScript`].
///
/// Upstream has only the first arm: `m_spellScriptMap` holds a borrowed pointer into the
/// name-keyed `m_spellScriptStringMap`, and a `spell_scripts` row is the *only* way an id ever
/// gets one. This port keeps a second, code-keyed arm for the same reason the creature side keeps
/// [`ScriptRegistry::bind_entry`] next to [`ScriptRegistry::bind`]: the classic-db snapshot this
/// server imports predates a large part of upstream's `sql/scriptdev2/spell.sql`, so binding those
/// scripts by name alone would silently unbind live content.
///
/// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [`SpellScriptMgr::m_spellScriptMap`]
enum SpellBinding {
    /// A `spell_scripts` row paired this id to a name registered with
    /// [`ScriptRegistry::bind_spell_name`].
    Named(&'static str),
    /// The port binds this id in code (no usable `spell_scripts` row on this DB generation).
    Native(Box<dyn SpellScript>),
}

/// How one spell id resolves to its [`AuraScript`] — the aura-side twin of [`SpellBinding`].
///
/// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [`SpellScriptMgr::m_auraScriptMap`]
enum AuraBinding {
    /// A `spell_scripts` row paired this id to a name registered with
    /// [`ScriptRegistry::bind_aura_name`].
    Named(&'static str),
    /// The port binds this id in code.
    Native(Box<dyn AuraScript>),
}

/// What one [`ScriptRegistry::pair_spell_script_names`] pass did, for the startup log.
///
/// upstream: the loop body of classic/src/game/Spells/Scripts/SpellScript.cpp
/// [`SpellScriptMgr::LoadScripts`] — upstream keeps no counters, it only logs per bad row.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SpellScriptPairing {
    /// Rows whose name resolved to a spell script, an aura script, or both.
    pub bound: usize,
    /// Rows skipped because `spell_template` has no such spell (the first `outErrorDb`).
    pub missing_spell: usize,
    /// Rows skipped because no script is registered under that name (the second `outErrorDb`).
    /// On this port that reads "content not written yet", so the per-row line is `debug!` and one
    /// aggregate `warn!` names the distinct scripts — see [`ScriptRegistry::pair_spell_script_names`].
    pub missing_script: usize,
    /// Rows whose `ScriptName` is unknown but whose *spell* this port already scripts natively
    /// (`bind_spell`/`bind_aura` by id). The row asks for behaviour that is present, reached by a
    /// different route, so it is neither bound-by-name nor a gap — see
    /// [`ScriptRegistry::pair_spell_script_names`].
    pub already_native: usize,
}

/// The script name table the `content` crate exports and the binary hands to the world.
///
/// upstream: the `ScriptMgr` name → `Script` registry filled by `AddSC_*` calls.
#[derive(Default)]
pub struct ScriptRegistry {
    bindings: HashMap<&'static str, ScriptConstructor>,
    /// Native creature scripts bound by creature entry, for templates classic-db ships with
    /// no `ScriptName` (the binding lives in code, keyed by entry like the GO-use arm).
    entry_bindings: HashMap<u32, ScriptConstructor>,
    /// Proximity "runes" keyed by gameobject entry → `(spell, required_item, radius)`: a
    /// player carrying `required_item` within `radius` is struck by `spell`. The native
    /// stand-in for a spell-focus's linked trap with a custom `pTrapSearching` item filter.
    proximity_traps: HashMap<u32, (u32, u32, f32)>,
    /// Spell scripts registered under their `RegisterSpellScript` name, waiting to be paired to
    /// spell ids by the `spell_scripts` table.
    /// upstream: `SpellScriptMgr::m_spellScriptStringMap`.
    spell_scripts_by_name: HashMap<&'static str, Box<dyn SpellScript>>,
    /// Aura scripts registered under their `RegisterSpellScript` name.
    /// upstream: `SpellScriptMgr::m_auraScriptStringMap`.
    aura_scripts_by_name: HashMap<&'static str, Box<dyn AuraScript>>,
    /// Spell scripts resolved by spell id: either a `spell_scripts` row's name (the upstream
    /// pairing) or a script this port binds to the id in code.
    /// upstream: `SpellScriptMgr::m_spellScriptMap`.
    spell_bindings: HashMap<u32, SpellBinding>,
    /// Aura scripts resolved by spell id. upstream: `SpellScriptMgr::m_auraScriptMap`.
    aura_bindings: HashMap<u32, AuraBinding>,
    /// Native scripted-event handlers by event id (the `scripted_event_id` binding, in code).
    event_bindings: HashMap<u32, Box<dyn EventScript>>,
    /// Native area-trigger handlers by area-trigger id (the `areatrigger_scripts` binding, in code).
    area_trigger_bindings: HashMap<u32, Box<dyn AreaTriggerScript>>,
    /// Native gameobject-use handlers by gameobject entry.
    go_use_bindings: HashMap<u32, Box<dyn GoUseScript>>,
    /// Native item-use handlers by item entry (the `pItemUse` binding, in code).
    item_use_bindings: HashMap<u32, Box<dyn ItemUseScript>>,
    /// Native gameobject AIs by gameobject entry (the `GetGameObjectAI` counterpart); shared and
    /// stateless, per-object timer state lives in the map's guid-keyed scratchpad.
    go_spawn_bindings: HashMap<u32, Box<dyn GameObjectScript>>,
    /// Native map scripts by map id (the `world_template`/`GetInstanceData` pairing,
    /// collapsed into code like the spell bindings).
    map_bindings: HashMap<u32, MapScriptConstructor>,
}

impl ScriptRegistry {
    /// An empty registry (a world without native scripts still runs; unbound names warn).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a constructor under a `creature_template.ScriptName`.
    pub fn bind(&mut self, name: &'static str, constructor: ScriptConstructor) {
        self.bindings.insert(name, constructor);
    }

    /// Instantiates the script bound to `name`.
    #[must_use]
    pub fn create(&self, name: &str) -> Option<Box<dyn CreatureScript>> {
        self.bindings.get(name).map(|constructor| constructor())
    }

    /// Registers a constructor under a creature `entry` (for templates with no `ScriptName`).
    pub fn bind_entry(&mut self, entry: u32, constructor: ScriptConstructor) {
        self.entry_bindings.insert(entry, constructor);
    }

    /// Instantiates the script bound to creature `entry`, if any.
    #[must_use]
    pub fn create_for_entry(&self, entry: u32) -> Option<Box<dyn CreatureScript>> {
        self.entry_bindings
            .get(&entry)
            .map(|constructor| constructor())
    }

    /// Registers a proximity rune: a player carrying `item` within `radius` of gameobject
    /// `entry` is struck by `spell`.
    pub fn bind_proximity_trap(&mut self, entry: u32, spell: u32, item: u32, radius: f32) {
        self.proximity_traps.insert(entry, (spell, item, radius));
    }

    /// The proximity rune bound to gameobject `entry`, as `(spell, required_item, radius)`.
    #[must_use]
    pub fn proximity_trap(&self, entry: u32) -> Option<(u32, u32, f32)> {
        self.proximity_traps.get(&entry).copied()
    }

    /// Whether any script is bound to `name`.
    #[must_use]
    pub fn knows(&self, name: &str) -> bool {
        self.bindings.contains_key(name)
    }

    /// Registers a spell script under its `ScriptName`, for a `spell_scripts` row to pair to a
    /// spell id later. Registering the same name twice keeps the first script, matching upstream's
    /// `std::map::emplace`.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp
    /// [`SpellScriptMgr::SetSpellScript(std::string, SpellScript*)`], called by
    /// `RegisterSpellScript<T>("…")`.
    pub fn bind_spell_name(&mut self, name: &'static str, script: Box<dyn SpellScript>) {
        self.spell_scripts_by_name.entry(name).or_insert(script);
    }

    /// Registers an aura script under its `ScriptName`.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp
    /// [`SpellScriptMgr::SetAuraScript(std::string, AuraScript*)`].
    pub fn bind_aura_name(&mut self, name: &'static str, script: Box<dyn AuraScript>) {
        self.aura_scripts_by_name.entry(name).or_insert(script);
    }

    /// The spell script registered under `name`, if any.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp
    /// [`SpellScriptMgr::GetSpellScript(std::string)`]
    #[must_use]
    pub fn spell_script_by_name(&self, name: &str) -> Option<&dyn SpellScript> {
        self.spell_scripts_by_name.get(name).map(Box::as_ref)
    }

    /// The aura script registered under `name`, if any.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp
    /// [`SpellScriptMgr::GetAuraScript(std::string)`]
    #[must_use]
    pub fn aura_script_by_name(&self, name: &str) -> Option<&dyn AuraScript> {
        self.aura_scripts_by_name.get(name).map(Box::as_ref)
    }

    /// Binds a spell script to `spell` in code, for ids this DB generation has no `spell_scripts`
    /// row for (see [`SpellBinding`]). The creature-side counterpart is [`Self::bind_entry`].
    pub fn bind_spell(&mut self, spell: u32, script: Box<dyn SpellScript>) {
        self.spell_bindings
            .insert(spell, SpellBinding::Native(script));
    }

    /// The spell script bound to `spell`, if any.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp
    /// [`SpellScriptMgr::GetSpellScript(uint32)`]
    #[must_use]
    pub fn spell_script(&self, spell: u32) -> Option<&dyn SpellScript> {
        match self.spell_bindings.get(&spell)? {
            SpellBinding::Named(name) => self.spell_scripts_by_name.get(name).map(Box::as_ref),
            SpellBinding::Native(script) => Some(script.as_ref()),
        }
    }

    /// Binds an aura script to `spell` in code (see [`Self::bind_spell`]).
    pub fn bind_aura(&mut self, spell: u32, script: Box<dyn AuraScript>) {
        self.aura_bindings
            .insert(spell, AuraBinding::Native(script));
    }

    /// The aura script bound to `spell`, if any.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp
    /// [`SpellScriptMgr::GetAuraScript(uint32)`]
    #[must_use]
    pub fn aura_script(&self, spell: u32) -> Option<&dyn AuraScript> {
        match self.aura_bindings.get(&spell)? {
            AuraBinding::Named(name) => self.aura_scripts_by_name.get(name).map(Box::as_ref),
            AuraBinding::Native(script) => Some(script.as_ref()),
        }
    }

    /// Every spell id that resolves to a [`SpellScript`], in no particular order.
    pub fn bound_spell_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.spell_bindings.keys().copied()
    }

    /// Every spell id that resolves to an [`AuraScript`], in no particular order.
    pub fn bound_aura_ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.aura_bindings.keys().copied()
    }

    /// Pairs `spell_scripts` rows (`Id`, `ScriptName`) to the scripts registered by name, which is
    /// the only way a `ScriptName` ever reaches a spell id upstream. Two rows are rejected and
    /// logged rather than bound, exactly as upstream does — a bad row is skipped, never fatal:
    ///
    /// * the spell id is not in `spell_template` (`spell_exists` says no), or
    /// * no spell script *and* no aura script is registered under that name.
    ///
    /// A single name may carry both a spell script and an aura script; one row then binds both,
    /// and `found` is the OR of the two — upstream's exact shape. An id this port already binds in
    /// code keeps that binding (upstream's `std::map::emplace` is likewise first-write-wins).
    ///
    /// `ScriptName` is `character(64)` in this schema, so the stored value is blank-padded; the
    /// trailing padding is stripped before the lookup.
    ///
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [`SpellScriptMgr::LoadScripts`]
    pub fn pair_spell_script_names<'a>(
        &mut self,
        rows: impl IntoIterator<Item = (u32, &'a str)>,
        spell_exists: &dyn Fn(u32) -> bool,
    ) -> SpellScriptPairing {
        let mut pairing = SpellScriptPairing::default();
        // The distinct names behind the `missing_script` rows, for the one aggregate line below.
        let mut unimplemented: BTreeSet<&'a str> = BTreeSet::new();
        for (spell_id, script_name) in rows {
            let script_name = script_name.trim_end();
            if !spell_exists(spell_id) {
                // upstream: `Spell %u has script %s in spell_scripts but spell does not exist.
                // Skipping.` (`sLog.outErrorDb`).
                tracing::error!(
                    spell = spell_id,
                    script = script_name,
                    "spell has script in spell_scripts but spell does not exist; skipping",
                );
                pairing.missing_spell += 1;
                continue;
            }

            let mut found = false;
            if let Some((name, _)) = self.spell_scripts_by_name.get_key_value(script_name) {
                let name = *name;
                self.spell_bindings
                    .entry(spell_id)
                    .or_insert(SpellBinding::Named(name));
                found = true;
            }
            if let Some((name, _)) = self.aura_scripts_by_name.get_key_value(script_name) {
                let name = *name;
                self.aura_bindings
                    .entry(spell_id)
                    .or_insert(AuraBinding::Named(name));
                found = true;
            }

            if found {
                pairing.bound += 1;
                continue;
            }
            // The name is unknown — but the row's *purpose* may already be served. Upstream has
            // exactly one route from a `ScriptName` to a spell (`SetSpellScript(name, …)` paired
            // here), so for it "no script under that name" and "this spell is unscripted" are the
            // same statement. This port has a second route: [`Self::bind_spell`] /
            // [`Self::bind_aura`] attach a script to a spell **id** directly, which is how a
            // per-rank script is written at all (`WarriorExecute` carries its own rank id, so one
            // name-registered instance could not serve five ranks) and how an encounter script
            // reaches a spell its boss owns.
            //
            // Counting those rows as missing content reported behaviour this port HAS as
            // unported — Execute, Life Tap, Arcane Concentration and Seal of the Crusader all sat
            // in that list while working. The row is satisfied; it is simply satisfied in code.
            if self.spell_bindings.contains_key(&spell_id)
                || self.aura_bindings.contains_key(&spell_id)
            {
                tracing::debug!(
                    spell = spell_id,
                    script = script_name,
                    "spell_scripts names an unregistered script, but this port scripts the spell natively",
                );
                pairing.already_native += 1;
                continue;
            }
            {
                // upstream: `Spell %u has script %s in spell_scripts but script does not exist.
                // Skipping.` (`sLog.outErrorDb`).
                //
                // **Per row, this is `debug!` here, not `error!`.** Upstream's `outErrorDb` means
                // "the DB content is wrong" — and for upstream it always is, because every name
                // classic-db ships has a matching `AddSC_*` compiled in, so a row that misses can
                // only be a typo an operator should fix. This port is an in-progress port: a name
                // that resolves to nothing overwhelmingly means *we* have not written that script
                // yet, which is neither a DB fault nor anything an operator can act on. At
                // `error!` it was 226 lines of boot noise that a real startup error had to compete
                // with. The row is still reported — once, in aggregate, below — and the
                // `missing_script` counter still rides out on the caller's summary.
                //
                // The `missing_spell` arm above keeps `error!`, because that one IS what upstream
                // means: a row pointing at a spell id `spell_template` does not have is a broken
                // row whatever the port's completeness, and removing it is operator work.
                tracing::debug!(
                    spell = spell_id,
                    script = script_name,
                    "spell has script in spell_scripts but script does not exist; skipping",
                );
                unimplemented.insert(script_name);
                pairing.missing_script += 1;
            }
        }
        if !unimplemented.is_empty() {
            // One line an operator can read and act on — the action being "none": it names the
            // gap as unported content rather than misconfiguration, and lists the distinct names
            // so a contributor can pick one up. The per-row detail is at `debug!`.
            tracing::warn!(
                rows = pairing.missing_script,
                names = unimplemented.len(),
                scripts = %unimplemented.iter().copied().collect::<Vec<_>>().join(", "),
                "spell_scripts names no script this port implements yet; those spells fall back to \
                 their default behaviour — not a configuration fault, no operator action",
            );
        }
        pairing
    }

    /// Whether any aura script is registered (lets the proc path skip its scan entirely when
    /// none are bound — the common case).
    #[must_use]
    pub fn has_aura_scripts(&self) -> bool {
        !self.aura_bindings.is_empty()
    }

    /// Binds a scripted-event handler to `event` (the `scripted_event_id` counterpart).
    pub fn bind_event(&mut self, event: u32, script: Box<dyn EventScript>) {
        self.event_bindings.insert(event, script);
    }

    /// The event script bound to `event`, if any.
    #[must_use]
    pub fn event_script(&self, event: u32) -> Option<&dyn EventScript> {
        self.event_bindings.get(&event).map(Box::as_ref)
    }

    /// Binds an area-trigger handler to `trigger` (the `areatrigger_scripts` counterpart).
    pub fn bind_area_trigger(&mut self, trigger: u32, script: Box<dyn AreaTriggerScript>) {
        self.area_trigger_bindings.insert(trigger, script);
    }

    /// The area-trigger script bound to `trigger`, if any.
    #[must_use]
    pub fn area_trigger_script(&self, trigger: u32) -> Option<&dyn AreaTriggerScript> {
        self.area_trigger_bindings.get(&trigger).map(Box::as_ref)
    }

    /// Binds a gameobject-use handler to gameobject `entry` (the `GOUse_*` counterpart).
    pub fn bind_go_use(&mut self, entry: u32, script: Box<dyn GoUseScript>) {
        self.go_use_bindings.insert(entry, script);
    }

    /// The gameobject-use script bound to `entry`, if any.
    #[must_use]
    pub fn go_use_script(&self, entry: u32) -> Option<&dyn GoUseScript> {
        self.go_use_bindings.get(&entry).map(Box::as_ref)
    }

    /// Binds an item-use handler to item `entry` (the `pItemUse` counterpart).
    pub fn bind_item_use(&mut self, entry: u32, script: Box<dyn ItemUseScript>) {
        self.item_use_bindings.insert(entry, script);
    }

    /// The item-use script bound to item `entry`, if any.
    #[must_use]
    pub fn item_use_script(&self, entry: u32) -> Option<&dyn ItemUseScript> {
        self.item_use_bindings.get(&entry).map(Box::as_ref)
    }

    /// Whether any item-use script is registered (lets the use path skip its lookup entirely when
    /// none are bound — the common case).
    #[must_use]
    pub fn has_item_use_scripts(&self) -> bool {
        !self.item_use_bindings.is_empty()
    }

    /// Binds a gameobject AI to gameobject `entry` (the `GetGameObjectAI` counterpart).
    pub fn bind_gameobject(&mut self, entry: u32, script: Box<dyn GameObjectScript>) {
        self.go_spawn_bindings.insert(entry, script);
    }

    /// The gameobject AI bound to `entry`, if any.
    #[must_use]
    pub fn gameobject_script(&self, entry: u32) -> Option<&dyn GameObjectScript> {
        self.go_spawn_bindings.get(&entry).map(Box::as_ref)
    }

    /// Whether a gameobject AI is bound to `entry`.
    #[must_use]
    pub fn has_gameobject_script(&self, entry: u32) -> bool {
        self.go_spawn_bindings.contains_key(&entry)
    }

    /// Whether any gameobject AI is registered (lets the spawn path skip its lookup entirely
    /// when none are bound — the common case).
    #[must_use]
    pub fn has_gameobject_scripts(&self) -> bool {
        !self.go_spawn_bindings.is_empty()
    }

    /// Binds a map script to `map` (the `world_template` `GetInstanceData` counterpart).
    pub fn bind_map(&mut self, map: u32, constructor: MapScriptConstructor) {
        self.map_bindings.insert(map, constructor);
    }

    /// Instantiates the map script bound to `map`, if any.
    #[must_use]
    pub fn create_map_script(&self, map: u32) -> Option<Box<dyn MapScript>> {
        self.map_bindings.get(&map).map(|constructor| constructor())
    }
}

/// Reads the `spell_scripts` table: every (`Id`, `ScriptName`) pair, in id order.
///
/// A runtime query rather than a `query!`: `id` is `integer` and `scriptname` is `character(64)`
/// (blank-padded — [`ScriptRegistry::pair_spell_script_names`] strips the padding), verified
/// against `information_schema` and pinned live by
/// `the_spell_scripts_table_decodes_against_the_live_schema`.
///
/// # Errors
/// Returns the query error if the select fails.
///
/// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [`SpellScriptMgr::LoadScripts`]'s
/// `WorldDatabase.Query("SELECT Id, ScriptName FROM spell_scripts")`
pub async fn load_spell_script_names(pool: &PgPool) -> Result<Vec<(u32, String)>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query("SELECT id, scriptname FROM vanilla.spell_scripts ORDER BY id")
        .fetch_all(pool)
        .await?;

    let mut names = Vec::with_capacity(rows.len());
    for row in rows {
        let id: i32 = row.try_get("id")?;
        let script_name: String = row.try_get("scriptname")?;
        names.push((id.unsigned_abs(), script_name));
    }
    Ok(names)
}

/// One `script_texts` line: what `DoScriptText` says and how.
pub struct ScriptText {
    /// The spoken line, with whatever per-locale overrides the row carries. The string a given
    /// player is shown is picked at *send* time against that player's session locale — never here —
    /// because two players standing next to the same creature can be running different clients.
    ///
    /// upstream: `MangosStringLocale::Content`, read through
    /// `MaNGOS::MonsterChatBuilder::operator()`'s `loc_idx`.
    pub content: crate::locales::LocaleText,
    /// 0 say, 1 yell, 2 text emote, 3 boss emote, 4 whisper (upstream `ChatType`).
    pub chat_type: u8,
    /// The spoken language id (0 = universal).
    pub language: u32,
    /// Sound entry id played alongside the line (`0` = silent). upstream: `script_texts.sound`.
    pub sound: u32,
    /// One-shot emote id played on the speaker (`0` = none). upstream: `script_texts.emote`.
    pub emote: u32,
}

/// The lowest `script_texts` entry id that is in range, and the highest.
///
/// Upstream loads the table with `LoadMangosStrings(WorldDatabase, "script_texts",
/// TEXT_SOURCE_TEXT_START, TEXT_SOURCE_TEXT_END, true)` where `TEXT_SOURCE_RANGE` is `-1000000`, so
/// the bounds are `-1000000` and `-1999999`. The loader then normalises that inverted pair into the
/// half-open `[-1999998, -999999)` it range-checks each entry against — i.e.
/// **`-1999998 ..= -1000000`**. A row outside it is reported and skipped, because it belongs to
/// another text source (custom texts own `-2000000 ..`, `gossip_texts` `-3000000 ..`).
///
/// upstream: classic/src/game/AI/ScriptDevAI/system/system.h `TEXT_SOURCE_TEXT_START` /
/// `TEXT_SOURCE_TEXT_END`, applied by classic/src/game/Globals/ObjectMgr.cpp
/// [`ObjectMgr::LoadMangosStrings`]
const SCRIPT_TEXT_ID_RANGE: std::ops::RangeInclusive<i32> = -1_999_998..=-1_000_000;

/// The `script_texts` table, keyed by its negative entry ids.
///
/// upstream: `sScriptMgr` text storage behind `DoScriptText`.
#[derive(Default)]
pub struct ScriptTexts {
    texts: HashMap<i32, ScriptText>,
}

impl ScriptTexts {
    /// Loads every in-range row with its locale columns and its `extra_content` fields. Missing
    /// table content degrades to silent scripts (each miss warns at use).
    ///
    /// Only `content_loc1`..`content_loc6` are read: 1.12's `MAX_LOCALE` is 7, so locales 7 and 8
    /// do not exist for this client and `content_loc7`/`content_loc8` — which the table still has,
    /// because the schema is shared with later expansions — must not be served. Upstream selects
    /// them and then never reads them, because its column loop stops at `MAX_LOCALE`.
    ///
    /// A runtime query reading by column name (verified against `information_schema`): `entry` is
    /// `integer`, every `content_*` column is `text`, and `type`/`language` are `smallint` — the
    /// last two are the reason this is not a `query!`, since a wrong width there is silent.
    ///
    /// # Errors
    /// Returns the query error if the select fails.
    ///
    /// upstream: classic/src/game/AI/ScriptDevAI/system/system.cpp `LoadMangosStrings(WorldDatabase,
    /// "script_texts", TEXT_SOURCE_TEXT_START, TEXT_SOURCE_TEXT_END, true)` →
    /// classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadMangosStrings`]
    pub async fn load(pool: &PgPool) -> Result<ScriptTexts, sqlx::Error> {
        use sqlx::Row as _;

        let rows = sqlx::query(
            "SELECT entry, content_default, \
                    content_loc1, content_loc2, content_loc3, \
                    content_loc4, content_loc5, content_loc6, \
                    type, language, sound, emote \
             FROM vanilla.script_texts",
        )
        .fetch_all(pool)
        .await?;

        let mut texts = HashMap::with_capacity(rows.len());
        let mut out_of_range = 0_usize;
        let mut localised = 0_usize;
        for row in rows {
            let entry: i32 = row.try_get("entry")?;
            // upstream: entry 0 is reserved, and an entry outside the script-text band belongs to a
            // different text source; both are reported and skipped rather than loaded.
            if entry == 0 || !SCRIPT_TEXT_ID_RANGE.contains(&entry) {
                out_of_range += 1;
                continue;
            }
            let default: Option<String> = row.try_get("content_default")?;
            let content = crate::locales::LocaleText::from_locale_columns(
                &row,
                "content",
                default.unwrap_or_default(),
            )?;
            let chat_type: i16 = row.try_get("type")?;
            let language: i16 = row.try_get("language")?;
            let sound: i32 = row.try_get("sound")?;
            let emote: i32 = row.try_get("emote")?;
            localised += content.override_count();
            texts.insert(
                entry,
                ScriptText {
                    content,
                    chat_type: u8::try_from(chat_type).unwrap_or(0),
                    language: u32::from(language.unsigned_abs()),
                    sound: u32::try_from(sound).unwrap_or(0),
                    emote: u32::try_from(emote).unwrap_or(0),
                },
            );
        }

        if out_of_range > 0 {
            tracing::warn!(
                out_of_range,
                "script_texts rows outside the script text id band were skipped"
            );
        }
        // Loud on purpose, for the same reason `gossip_texts` is: a locale layer whose data is
        // absent resolves every lookup to the default column and is indistinguishable, in
        // behaviour, from having no locale layer at all.
        tracing::info!(
            rows = texts.len(),
            locale_overrides = localised,
            "loaded script_texts"
        );
        Ok(ScriptTexts { texts })
    }

    /// Looks a line up by its (negative) entry id.
    #[must_use]
    pub fn get(&self, entry: i32) -> Option<&ScriptText> {
        self.texts.get(&entry)
    }

    /// How many lines are loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// Whether the table came up empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// Builds a store from rows already in memory — the seam the chat tests use, so that a locale
    /// override can be exercised without depending on content the shipped database does not carry
    /// (`script_texts` ships with every `content_locN` column blank).
    #[must_use]
    pub fn from_rows(rows: impl IntoIterator<Item = (i32, ScriptText)>) -> Self {
        ScriptTexts {
            texts: rows.into_iter().collect(),
        }
    }
}

/// The lowest `gossip_texts` entry id that is in range, and the highest.
///
/// Upstream loads the table with `LoadMangosStrings(db, "gossip_texts", TEXT_SOURCE_GOSSIP_START,
/// TEXT_SOURCE_GOSSIP_END)` where `TEXT_SOURCE_RANGE` is `-1000000`, so the bounds are
/// `-3000000` and `-3999999`. The loader then normalises that inverted pair into the half-open
/// `[-3999998, -2999999)` it range-checks each entry against — i.e. **`-3999998 ..= -3000000`**.
/// A row outside it is reported and skipped, because it belongs to another text source
/// (`script_texts` owns `-1000000 ..`, custom texts `-2000000 ..`).
///
/// upstream: classic/src/game/AI/ScriptDevAI/system/system.h `TEXT_SOURCE_GOSSIP_START` /
/// `TEXT_SOURCE_GOSSIP_END`, applied by classic/src/game/Globals/ObjectMgr.cpp
/// [`ObjectMgr::LoadMangosStrings`]
const GOSSIP_TEXT_ID_RANGE: std::ops::RangeInclusive<i32> = -3_999_998..=-3_000_000;

/// What a gossip row shows when its `gossip_texts` id has no row: the literal upstream's string
/// resolver hands back after logging the miss. The row keeps its slot — a menu that silently loses
/// a row is a different menu, and the missing text is a content-database bug to fix there.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp:8559 [`ObjectMgr::GetMangosString`]'s
/// `return "<error>";`
pub const MISSING_GOSSIP_TEXT: &str = "<error>";

/// The `gossip_texts` table: the script-owned gossip **option** rows, keyed by their negative entry
/// ids, each with its per-locale overrides.
///
/// This is the store behind an id-based gossip option. A script holds the *id* — never the finished
/// string — so the text a player is shown is looked up here at send time against that player's
/// locale, and cannot drift from the content database.
///
/// upstream: the `sObjectMgr` string storage that
/// `LoadMangosStrings(WorldDatabase, "gossip_texts", …)` fills
/// (classic/src/game/AI/ScriptDevAI/system/system.cpp), read back by
/// [`ObjectMgr::GetMangosString`] from `GossipMenu::AddMenuItem`.
#[derive(Default)]
pub struct GossipTexts {
    texts: HashMap<i32, crate::locales::LocaleText>,
}

impl GossipTexts {
    /// Loads every in-range row with its locale columns.
    ///
    /// Only `content_loc1`..`content_loc6` are read: 1.12's `MAX_LOCALE` is 7, so locales 7 and 8
    /// do not exist for this client and `content_loc7`/`content_loc8` — which the table still has,
    /// because the schema is shared with later expansions — must not be served. Upstream selects
    /// them and then never reads them, because its column loop stops at `MAX_LOCALE`.
    ///
    /// A runtime query reading by column name: every column read is `text` except `entry`, which is
    /// `integer` (verified against `information_schema`).
    ///
    /// # Errors
    /// Returns the query error if the select fails.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadMangosStrings`]
    pub async fn load(pool: &PgPool) -> Result<GossipTexts, sqlx::Error> {
        use sqlx::Row as _;

        let rows = sqlx::query(
            "SELECT entry, content_default, \
                    content_loc1, content_loc2, content_loc3, \
                    content_loc4, content_loc5, content_loc6 \
             FROM vanilla.gossip_texts",
        )
        .fetch_all(pool)
        .await?;

        let mut texts = HashMap::with_capacity(rows.len());
        let mut out_of_range = 0_usize;
        let mut localised = 0_usize;
        for row in rows {
            let entry: i32 = row.try_get("entry")?;
            // upstream: entry 0 is reserved, and an entry outside the gossip band belongs to a
            // different text source; both are reported and skipped rather than loaded.
            if entry == 0 || !GOSSIP_TEXT_ID_RANGE.contains(&entry) {
                out_of_range += 1;
                continue;
            }
            let default: Option<String> = row.try_get("content_default")?;
            let text = crate::locales::LocaleText::from_locale_columns(
                &row,
                "content",
                default.unwrap_or_default(),
            )?;
            localised += text.override_count();
            texts.insert(entry, text);
        }

        if out_of_range > 0 {
            tracing::warn!(
                out_of_range,
                "gossip_texts rows outside the script gossip id band were skipped"
            );
        }
        // Loud on purpose. A locale layer whose data is absent resolves every lookup to the default
        // column and is indistinguishable, in behaviour, from having no locale layer at all — so the
        // count of overrides actually loaded is the one number that says whether it can ever fire.
        tracing::info!(
            rows = texts.len(),
            locale_overrides = localised,
            "loaded gossip_texts"
        );
        Ok(GossipTexts { texts })
    }

    /// The option text entry `entry` should show a player running `locale`, or `None` when the id
    /// has no row.
    ///
    /// Upstream answers a missing id with the literal `"<error>"` after logging; this returns `None`
    /// so the caller decides, and every current caller logs and drops the option rather than
    /// shipping `<error>` to the client.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GetMangosString`]
    #[must_use]
    pub fn get(&self, entry: i32, locale: crate::locales::Locale) -> Option<&str> {
        self.texts.get(&entry).map(|text| text.get(locale))
    }

    /// How many rows are loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// Whether the table came up empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// Builds a store from rows already in memory — the seam the resolver tests use, so that a
    /// locale override can be exercised without depending on content the shipped database does not
    /// yet carry.
    #[must_use]
    pub fn from_rows(rows: impl IntoIterator<Item = (i32, crate::locales::LocaleText)>) -> Self {
        GossipTexts {
            texts: rows.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_data_round_trips_done_and_special_slots() {
        // Arrange: a mix of completed, special, and not-started encounters.
        let slots = [
            ENCOUNTER_DONE,
            ENCOUNTER_SPECIAL,
            ENCOUNTER_NOT_STARTED,
            ENCOUNTER_DONE,
        ];

        // Act
        let encoded = encode_instance_data(&slots);
        let decoded = decode_instance_data(&encoded);

        // Assert
        assert_eq!(encoded, "3 4 0 3");
        assert_eq!(decoded, slots);
    }

    /// A map script overriding only the position-carrying entry hook — the shape a Dire Maul
    /// port takes; the plain `on_player_enter` (and the other new hooks) stay default no-ops.
    struct EntryRecorder {
        entered_at: Option<(ObjectGuid, Position)>,
        effects: Vec<MapEffect>,
    }

    impl MapScript for EntryRecorder {
        fn set_data(&mut self, _kind: u32, _value: u32) {}
        fn get_data(&self, _kind: u32) -> u32 {
            0
        }
        fn on_player_enter_at(
            &mut self,
            player: ObjectGuid,
            position: Position,
            _quest_status: &dyn Fn(u32) -> u8,
        ) {
            self.entered_at = Some((player, position));
            self.effects.push(MapEffect::SetGameObjectFlag {
                entry: 179_550,
                flag: 0x10, // GO_FLAG_NO_INTERACT
                on: true,
            });
        }
        fn take_effects(&mut self) -> Vec<MapEffect> {
            std::mem::take(&mut self.effects)
        }
    }

    #[test]
    fn entry_position_hook_receives_the_player_and_where_it_entered() {
        // Arrange: a script that only implements the richer hook (legacy hook left defaulted).
        let mut script = EntryRecorder {
            entered_at: None,
            effects: Vec::new(),
        };
        let player = ObjectGuid::from_raw(42);
        let at = Position {
            map: 429,
            zone: 2557,
            x: 260.0,
            y: -20.0,
            z: -2.5,
            orientation: 0.0,
        };

        // Act: the engine's dispatch order — the plain hook (a default no-op here), then the
        // position-carrying sibling, then the effect drain.
        script.on_player_enter(player, &|_| 0);
        script.on_player_enter_at(player, at, &|_| 0);
        let effects = script.take_effects();

        // Assert: the script saw the entry position and its queued toggle survives the drain.
        assert_eq!(script.entered_at, Some((player, at)));
        assert_eq!(
            effects,
            vec![MapEffect::SetGameObjectFlag {
                entry: 179_550,
                flag: 0x10,
                on: true,
            }]
        );
    }

    #[test]
    fn the_new_map_script_hooks_default_to_no_ops() {
        // Arrange: a script with every new hook left at its default.
        struct Bare;
        impl MapScript for Bare {
            fn set_data(&mut self, _kind: u32, _value: u32) {}
            fn get_data(&self, _kind: u32) -> u32 {
                0
            }
        }
        let mut script = Bare;
        let at = Position {
            map: 229,
            zone: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };

        // Act: fire the new hooks against the defaults.
        script.on_player_leave(ObjectGuid::from_raw(7));
        script.on_creature_corpse_removed(10_430, ObjectGuid::from_raw(8), at);
        script.on_player_enter_at(ObjectGuid::from_raw(9), at, &|_| 0);

        // Assert: nothing was queued.
        assert!(script.take_effects().is_empty());
    }

    #[test]
    fn decoding_resets_an_interrupted_encounter_to_not_started() {
        // Arrange: a fight that was mid-pull (IN_PROGRESS) when the server stopped.
        let data = "3 1 0";

        // Act
        let decoded = decode_instance_data(data);

        // Assert: the IN_PROGRESS slot restarts; DONE is preserved.
        assert_eq!(
            decoded,
            [ENCOUNTER_DONE, ENCOUNTER_NOT_STARTED, ENCOUNTER_NOT_STARTED]
        );
    }

    /// A gameobject AI overriding the new update hook (stateless; per-object state would live in the
    /// ctx scratchpad at runtime).
    struct PulsingGameObject;

    impl GameObjectScript for PulsingGameObject {
        fn update(&self, _ctx: &mut GoSpawnCtx<'_>, _diff: u32) {}
    }

    #[test]
    fn gameobject_binding_round_trips() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        assert!(!registry.has_gameobject_scripts());

        // Act
        registry.bind_gameobject(179_512, Box::new(PulsingGameObject));

        // Assert
        assert!(registry.has_gameobject_scripts());
        assert!(registry.has_gameobject_script(179_512));
        assert!(registry.gameobject_script(179_512).is_some());
        assert!(!registry.has_gameobject_script(1));
        assert!(registry.gameobject_script(1).is_none());
    }

    #[test]
    fn go_quest_reward_path_resolves_both_use_and_gameobject_bindings() {
        // Arrange: a single GO entry carrying both kinds of binding, as the corrupted-plant entries
        // do (a questgiver GO that also wants `GameObjectScript::on_quest_rewarded`). This is the
        // lookup `dispatch_go_quest_rewarded` performs before it fans the reward out to both bindings
        // — previously it returned early when no `GoUseScript` was bound, skipping the GO AI.
        let entry = 164_885; // Corrupted Night Dragon
        let mut registry = ScriptRegistry::new();
        registry.bind_go_use(entry, Box::new(AlwaysHandledGo));
        registry.bind_gameobject(entry, Box::new(PulsingGameObject));

        // Act / Assert: both bindings are resolvable for the same entry, so the quest-reward dispatch
        // reaches each.
        assert!(registry.go_use_script(entry).is_some());
        assert!(registry.gameobject_script(entry).is_some());
    }

    struct AlwaysHandledItem;

    impl ItemUseScript for AlwaysHandledItem {
        fn on_use(&self, _ctx: &mut EventCtx<'_>, _item: ObjectGuid) -> bool {
            true
        }
    }

    struct AlwaysHandledGo;

    impl GoUseScript for AlwaysHandledGo {
        fn on_use(&self, _ctx: &mut EventCtx<'_>) -> bool {
            true
        }
    }

    #[test]
    fn go_use_binding_round_trips() {
        // Arrange
        let mut registry = ScriptRegistry::new();

        // Act
        registry.bind_go_use(180_633, Box::new(AlwaysHandledGo));

        // Assert: the entry resolves, an unbound one does not.
        assert!(registry.go_use_script(180_633).is_some());
        assert!(registry.go_use_script(1).is_none());
    }

    /// A spell script that splits its damage (the Meteor shape).
    struct SplittingSpell;

    impl SpellScript for SplittingSpell {
        fn split_damage(&self) -> bool {
            true
        }
    }

    /// A spell script that leaves damage per-target (the default).
    struct WholeSpell;

    impl SpellScript for WholeSpell {}

    #[test]
    fn split_damage_flag_defaults_off_and_opts_in() {
        // Arrange / Act / Assert: the default is whole damage; an opted-in script splits.
        assert!(!WholeSpell.split_damage());
        assert!(SplittingSpell.split_damage());
    }

    #[test]
    fn item_use_binding_round_trips() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        assert!(!registry.has_item_use_scripts());

        // Act
        registry.bind_item_use(11_832, Box::new(AlwaysHandledItem));

        // Assert
        assert!(registry.has_item_use_scripts());
        assert!(registry.item_use_script(11_832).is_some());
        assert!(registry.item_use_script(1).is_none());
    }

    #[test]
    fn done_and_taken_script_locations_are_distinct() {
        // The damage/healing *done* locations must not collide with the *taken* / crit ones, or the
        // scripted-location registry would fold them together at consult time.
        assert_ne!(
            ScriptLocation::SpellDamageDone,
            ScriptLocation::SpellHealingDone
        );
        assert_ne!(
            ScriptLocation::SpellDamageDone,
            ScriptLocation::SpellHealingTaken
        );
        assert_ne!(ScriptLocation::SpellHealingDone, ScriptLocation::CritChance);
    }

    /// A map script that re-rolls a worldstate when a gated group despawns — the STV Bloodscalp shape.
    #[derive(Default)]
    struct StvMapScript {
        effects: Vec<MapEffect>,
    }

    impl MapScript for StvMapScript {
        fn set_data(&mut self, _kind: u32, _value: u32) {}
        fn get_data(&self, _kind: u32) -> u32 {
            0
        }
        fn on_creature_group_despawn(&mut self, _group_id: u32, worldstate_condition: u32) {
            // Key off the despawned group's gate condition, like the upstream switch.
            let id = match worldstate_condition {
                9900 | 9901 => 330_001,
                9902 | 9903 => 330_002,
                _ => return,
            };
            self.effects
                .push(MapEffect::SetWorldStateVariable { id, value: 1 });
        }
        fn take_effects(&mut self) -> Vec<MapEffect> {
            std::mem::take(&mut self.effects)
        }
    }

    #[test]
    fn group_despawn_hook_queues_the_worldstate_reroll_effect() {
        // Arrange: the STV-shaped map script.
        let mut script = StvMapScript::default();

        // Act: the group gated on condition 9902 despawns.
        script.on_creature_group_despawn(42, 9902);
        let effects = script.take_effects();

        // Assert: it queues a write to the matching worldstate variable.
        assert_eq!(
            effects,
            vec![MapEffect::SetWorldStateVariable {
                id: 330_002,
                value: 1
            }]
        );
    }

    #[test]
    fn group_despawn_for_an_unkeyed_condition_queues_nothing() {
        // Arrange / Act: a group with a gate the script does not key off despawns.
        let mut script = StvMapScript::default();
        script.on_creature_group_despawn(7, 0);

        // Assert: no effect is queued.
        assert!(script.take_effects().is_empty());
    }

    const COASTRUNNER: u32 = 2202;
    const GREYMIST_WARRIOR: u32 = 2200;

    /// The Murkdeep escalation shape: it counts a dead add only when it was a temporary summon, and
    /// on the third Coastrunner spawns the next wave scattered around where the add fell.
    #[derive(Default)]
    struct MurkdeepMapScript {
        adds_killed: u8,
        effects: Vec<MapEffect>,
    }

    impl MapScript for MurkdeepMapScript {
        fn set_data(&mut self, _kind: u32, _value: u32) {}
        fn get_data(&self, _kind: u32) -> u32 {
            0
        }
        fn on_creature_killed(
            &mut self,
            entry: u32,
            _guid: ObjectGuid,
            _killer: ObjectGuid,
            is_temporary_summon: bool,
            position: Position,
        ) {
            if entry != COASTRUNNER || !is_temporary_summon {
                return;
            }
            self.adds_killed += 1;
            if self.adds_killed == 3 {
                self.adds_killed = 0;
                self.effects.push(MapEffect::SummonCreatureScatter {
                    entry: GREYMIST_WARRIOR,
                    spawn: position,
                    spawn_radius: 5.0,
                    destination: position,
                    move_radius: 5.0,
                    run: true,
                });
            }
        }
        fn take_effects(&mut self) -> Vec<MapEffect> {
            std::mem::take(&mut self.effects)
        }
    }

    fn at(x: f32, y: f32) -> Position {
        Position {
            map: 1,
            zone: 0,
            x,
            y,
            z: -1.0,
            orientation: 0.0,
        }
    }

    #[test]
    fn killed_hook_advances_only_for_temporary_summons() {
        // Arrange: two summoned Coastrunners already down.
        let mut script = MurkdeepMapScript::default();
        let guid = ObjectGuid::default();
        script.on_creature_killed(COASTRUNNER, guid, guid, true, at(1.0, 1.0));
        script.on_creature_killed(COASTRUNNER, guid, guid, true, at(2.0, 2.0));

        // Act: a *world-spawned* Coastrunner dies (not a summon) — it must not count.
        script.on_creature_killed(COASTRUNNER, guid, guid, false, at(3.0, 3.0));

        // Assert: the wave has not advanced, so nothing is queued.
        assert!(script.take_effects().is_empty());
    }

    #[test]
    fn third_summoned_coastrunner_scatters_the_warriors_at_the_death_spot() {
        // Arrange: two summoned Coastrunners down.
        let mut script = MurkdeepMapScript::default();
        let guid = ObjectGuid::default();
        script.on_creature_killed(COASTRUNNER, guid, guid, true, at(1.0, 1.0));
        script.on_creature_killed(COASTRUNNER, guid, guid, true, at(2.0, 2.0));

        // Act: the third summoned Coastrunner dies at a known spot.
        let death = at(10.0, 20.0);
        script.on_creature_killed(COASTRUNNER, guid, guid, true, death);

        // Assert: a scatter summon is queued, anchored on the death position.
        assert_eq!(
            script.take_effects(),
            vec![MapEffect::SummonCreatureScatter {
                entry: GREYMIST_WARRIOR,
                spawn: death,
                spawn_radius: 5.0,
                destination: death,
                move_radius: 5.0,
                run: true,
            }]
        );
    }

    #[test]
    fn killed_hook_default_impl_is_inert() {
        // Arrange: a map script that overrides nothing of the death hooks.
        let mut script = StvMapScript::default();

        // Act: the rich death hook fires.
        let guid = ObjectGuid::default();
        script.on_creature_killed(COASTRUNNER, guid, guid, true, at(1.0, 1.0));

        // Assert: the default body queues no effect.
        assert!(script.take_effects().is_empty());
    }

    /// The `script_texts` band is the *normalised* one — `[-1999998, -999999)` — not the raw
    /// `TEXT_SOURCE_TEXT_START`/`END` pair, and it must not overlap the neighbouring text sources.
    ///
    /// Mutation: writing [`SCRIPT_TEXT_ID_RANGE`] as `-1_999_999..=-1_000_000` (the raw
    /// `TEXT_SOURCE_TEXT_END` instead of the `++end_value` upstream applies before range-checking)
    /// fails this and only this test. That off-by-one is invisible in the shipped data — the lowest
    /// live entry is `-1999925` — and would only ever bite the day a script text is added at the
    /// very bottom of the band.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadMangosStrings`]'s
    /// `std::swap(start_value, end_value); ++start_value; ++end_value;` followed by
    /// `if (entry < start_value || entry >= end_value)`
    #[test]
    fn the_script_text_band_is_the_normalised_range_and_owns_no_other_sources_ids() {
        // Assert: both ends of the band upstream range-checks against.
        assert!(SCRIPT_TEXT_ID_RANGE.contains(&-1_000_000));
        assert!(SCRIPT_TEXT_ID_RANGE.contains(&-1_999_998));
        // One past each end: `-999999` is the exclusive upper bound, `-1999999` is below the
        // normalised floor.
        assert!(!SCRIPT_TEXT_ID_RANGE.contains(&-999_999));
        assert!(!SCRIPT_TEXT_ID_RANGE.contains(&-1_999_999));
        // The neighbouring text sources: custom texts at `-2000000` and gossip at `-3000000`.
        assert!(!SCRIPT_TEXT_ID_RANGE.contains(&-2_000_000));
        assert!(!SCRIPT_TEXT_ID_RANGE.contains(&-3_000_000));
        // …and the two bands are disjoint, which is the property the id check exists to enforce.
        assert!(!GOSSIP_TEXT_ID_RANGE.contains(SCRIPT_TEXT_ID_RANGE.start()));
        assert!(!GOSSIP_TEXT_ID_RANGE.contains(SCRIPT_TEXT_ID_RANGE.end()));
    }

    /// A stateless probe script. `split_damage` is a pure hook, so a test can read it back through
    /// `&dyn SpellScript` to tell two registrations of the same type apart.
    struct ProbeSpellScript(bool);
    impl SpellScript for ProbeSpellScript {
        fn split_damage(&self) -> bool {
            self.0
        }
    }

    /// The aura-side twin of [`ProbeSpellScript`].
    struct ProbeAuraScript;
    impl AuraScript for ProbeAuraScript {}

    /// The table's whole purpose: a row pairs a registered `ScriptName` to a spell id, which is the
    /// only way a name ever reaches an id upstream.
    /// upstream: classic/src/game/Spells/Scripts/SpellScript.cpp [`SpellScriptMgr::LoadScripts`]
    #[test]
    fn a_spell_scripts_row_pairs_its_name_to_the_spell_id() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        registry.bind_spell_name("spell_probe", Box::new(ProbeSpellScript(false)));

        // Act
        let pairing = registry.pair_spell_script_names([(42, "spell_probe")], &|_| true);

        // Assert
        assert_eq!(pairing.bound, 1);
        assert_eq!(pairing.missing_spell, 0);
        assert_eq!(pairing.missing_script, 0);
        assert!(registry.spell_script(42).is_some());
    }

    /// `ScriptName` is `character(64)`, so every value read back is blank-padded to 64 characters.
    /// Looking it up unpadded would miss every script and turn the whole table into
    /// `script does not exist` noise.
    #[test]
    fn the_blank_padded_script_name_is_trimmed_before_the_lookup() {
        // Arrange — exactly what `character(64)` hands back for a 11-character name.
        let mut registry = ScriptRegistry::new();
        registry.bind_spell_name("spell_probe", Box::new(ProbeSpellScript(false)));
        let padded = format!("{:<64}", "spell_probe");
        assert_eq!(padded.len(), 64);

        // Act
        let pairing = registry.pair_spell_script_names([(42, padded.as_str())], &|_| true);

        // Assert
        assert_eq!(pairing.bound, 1);
        assert!(registry.spell_script(42).is_some());
    }

    /// upstream: the first `sLog.outErrorDb` — `Spell %u has script %s in spell_scripts but spell
    /// does not exist. Skipping.` The row is skipped, and it is not fatal.
    #[test]
    fn a_row_for_a_spell_that_does_not_exist_is_skipped() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        registry.bind_spell_name("spell_probe", Box::new(ProbeSpellScript(false)));

        // Act — `spell_template` has 42 but not 43.
        let pairing = registry
            .pair_spell_script_names([(42, "spell_probe"), (43, "spell_probe")], &|spell| {
                spell == 42
            });

        // Assert
        assert_eq!(pairing.bound, 1);
        assert_eq!(pairing.missing_spell, 1);
        assert_eq!(pairing.missing_script, 0);
        assert!(registry.spell_script(42).is_some());
        assert!(
            registry.spell_script(43).is_none(),
            "a row for a non-existent spell must not bind",
        );
    }

    /// upstream: the second `sLog.outErrorDb` — `Spell %u has script %s in spell_scripts but script
    /// does not exist. Skipping.` Neither map knows the name, so `found` stays false.
    #[test]
    fn a_row_naming_a_script_that_does_not_exist_is_skipped() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        registry.bind_spell_name("spell_probe", Box::new(ProbeSpellScript(false)));

        // Act
        let pairing = registry.pair_spell_script_names([(42, "spell_gone")], &|_| true);

        // Assert
        assert_eq!(pairing.bound, 0);
        assert_eq!(pairing.missing_spell, 0);
        assert_eq!(pairing.missing_script, 1);
        assert!(registry.spell_script(42).is_none());
    }

    /// One name may carry both a spell script and an aura script; upstream binds both from the same
    /// row and ORs the two into `found`. An aura-only name must therefore still count as found.
    #[test]
    fn one_row_binds_both_the_spell_and_the_aura_script_of_its_name() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        registry.bind_spell_name("spell_both", Box::new(ProbeSpellScript(false)));
        registry.bind_aura_name("spell_both", Box::new(ProbeAuraScript));
        registry.bind_aura_name("spell_aura_only", Box::new(ProbeAuraScript));

        // Act
        let pairing = registry
            .pair_spell_script_names([(42, "spell_both"), (43, "spell_aura_only")], &|_| true);

        // Assert
        assert_eq!(pairing.bound, 2);
        assert_eq!(pairing.missing_script, 0);
        assert!(registry.spell_script(42).is_some());
        assert!(registry.aura_script(42).is_some());
        assert!(
            registry.spell_script(43).is_none(),
            "the aura-only name must not invent a spell script",
        );
        assert!(registry.aura_script(43).is_some());
    }

    /// Upstream's `m_spellScriptMap.emplace` keeps the first script an id gets. The port seeds the
    /// same map with its code bindings before the table is read, so a row can add an id but never
    /// take one over — which is what makes reading the table non-regressive for the 137 ids this
    /// DB generation happens to name differently from the port.
    #[test]
    fn a_row_never_replaces_a_script_already_bound_to_that_spell_id() {
        // Arrange
        let mut registry = ScriptRegistry::new();
        registry.bind_spell(42, Box::new(ProbeSpellScript(true)));
        registry.bind_spell_name("spell_probe", Box::new(ProbeSpellScript(false)));

        // Act
        let pairing = registry.pair_spell_script_names([(42, "spell_probe")], &|_| true);

        // Assert — the row still counts as found (upstream's `found` is about the name, not the
        // insert), but 42 keeps the code-bound script, which the `split_damage` marker proves.
        assert_eq!(pairing.bound, 1);
        assert_eq!(
            registry.spell_script(42).map(SpellScript::split_damage),
            Some(true),
            "the code binding must survive a row naming a different script for the same id",
        );
    }

    /// The `spell_scripts` runtime query is valid against the shipped schema.
    ///
    /// A runtime `sqlx::query` is not type-checked at build time — three outages in this project
    /// came from exactly that — so this puts the live database on the other side of it. What it
    /// does and does not prove, measured rather than assumed:
    ///
    /// - **Exercised.** The statement runs and every row decodes, so `id` really is `integer`
    ///   (`i32`) and `scriptname` really is a text-family type (`character(64)`) on every one of
    ///   the rows the server ships.
    /// - **Exercised.** `scriptname` comes back blank-padded to 64 characters, which is the reason
    ///   [`ScriptRegistry::pair_spell_script_names`] trims before looking a name up. A schema that
    ///   ever narrows the column to `varchar` would simply stop padding, and the trim stays
    ///   correct either way.
    /// - **NOT exercised.** Which names bind to which script — that is
    ///   `content`'s `spell_script_bindings` tests, offline.
    ///
    /// Named to be collected by `just check-db`. Read-only: it runs one `SELECT` and nothing else.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spell_scripts_table_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let rows = load_spell_script_names(&pool).await?;
        assert!(
            !rows.is_empty(),
            "vanilla.spell_scripts is empty; the content import did not run",
        );
        for (id, name) in &rows {
            assert!(*id > 0, "spell_scripts.id must be a real spell id");
            assert!(
                !name.trim_end().is_empty(),
                "spell_scripts.scriptname {id} is blank",
            );
        }
        // `character(64)` pads; the trim in the pairing pass is what makes the lookups work.
        assert!(
            rows.iter().any(|(_, name)| name.len() == 64),
            "scriptname should come back blank-padded to its character(64) width",
        );
        Ok(())
    }

    /// The Fire Blossom migration must put the exact registered `AuraScript` name on spell 19636.
    #[tokio::test]
    #[ignore = "requires a running Postgres with vanilla content migrations applied"]
    async fn fire_blossom_has_its_live_spell_script_binding() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let script: Option<String> =
            sqlx::query_scalar("SELECT scriptname FROM vanilla.spell_scripts WHERE id = 19636")
                .fetch_optional(&pool)
                .await?;
        assert_eq!(
            script.as_deref().map(str::trim_end),
            Some("spell_fire_blossom"),
            "migration 0011 must pair Fire Blossom to its registered AuraScript name",
        );
        Ok(())
    }
}
