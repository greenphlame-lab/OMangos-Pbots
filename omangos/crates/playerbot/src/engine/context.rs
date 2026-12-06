/// `TickContext` — everything a BT node needs for one tick.
///
/// Built once at the start of each `playerbot_update` call and passed
/// down through the entire tree. Immutable game state is borrowed;
/// mutable bot state (timers, blackboard, target) is mutably borrowed.
use std::cell::Cell;

use playerbot_world::{BotRole, UnitHandle, World};

use crate::{
    bot::settings::BotSettings,
    bot::state::PlayerClass,
    encounters::EncounterFsm,
    engine::{
        blackboard::Blackboard, group_registry::GroupHandle, group_state::GroupState,
        hazards::HazardStore, macro_fsm::ActiveFsm, threat_log::ThreatLog, throttles::Throttles,
        timers::BotTimers,
    },
};

pub struct TickContext<'a, W: World + 'static> {
    // ── Game state ─────────────────────────────────────────────────────
    // Unit/bot state is read live through `interface` (the `World` seam) via
    // the `self_*` / `bot_*` accessors below — there is no cached snapshot.
    pub nearby: &'a [UnitHandle], // all nearby units, hostile + friendly (refreshed every 1000ms)
    pub attackers: &'a [UnitHandle], // hostile nearby units (refreshed every 500ms)
    pub group_state: Option<&'a GroupState>,

    /// Handle to the shared group state. Provides write access for claims.
    /// Separate from `group_state` (which holds a read guard snapshot).
    /// BT nodes that need to write claims call `group_handle.state().try_write()`.
    pub group_handle: Option<&'a GroupHandle>,

    // ── Mutable bot state ───────────────────────────────────────────────
    pub interface: &'a mut W,
    pub blackboard: &'a mut Blackboard,
    pub timers: &'a mut BotTimers,
    /// Per-bot throttle state for `Bt::Throttle` nodes.
    pub throttles: &'a mut Throttles,
    /// Per-bot rolling threat-rate samples for the `threat` strategy.
    pub threat_log: &'a mut ThreatLog,
    /// Per-bot remembered dungeon hazards (lava bombs, void zones) to move away from / path around.
    pub hazards: &'a mut HazardStore,

    // ── Tick metadata ───────────────────────────────────────────────────
    pub server_time_ms: u64,
    pub elapsed_ms: u32,
    pub minimal: bool, // true = throttled tick, skip expensive queries

    // ── Bot identity ────────────────────────────────────────────────────
    /// This bot's own `UnitHandle` (`ObjectGuid` value). Use as a target for
    /// self-buffs, self-casts, or any operation that needs "cast on myself".
    pub bot_handle: UnitHandle,

    /// Raw `ObjectGuid` of the player that commands this bot (master).
    /// `None` means the bot is solo / unclaimed — Follow falls back to RPG
    /// behaviour, and stranger whispers get the `INVITE` security tier so
    /// that `RaidControl` commands can still claim the bot.
    pub master_guid: Option<UnitHandle>,

    // ── FSM state ──────────────────────────────────────────────────────
    /// Current top-level FSM state (World / Combat / Dead).
    pub active_fsm: ActiveFsm,

    // ── Encounter ──────────────────────────────────────────────────────
    /// Active encounter FSM, if inside a known raid/dungeon.
    pub encounter: Option<&'a dyn EncounterFsm<W>>,

    // ── Class/role ─────────────────────────────────────────────────────
    pub class: PlayerClass,
    pub role: BotRole,

    // ── Settings ──────────────────────────────────────────────────────
    /// Per-bot runtime settings (read-only during tick).
    pub settings: &'a BotSettings,

    // ── Debug monitor (`bot-debug` builds only) ──────────────────────
    /// When `Some`, the BT tick records the full path from root to the
    /// winning leaf. Each compositor pushes its variant+index, the leaf
    /// pushes its Debug name. After the tick, join with ` > `.
    #[cfg(feature = "bot-debug")]
    pub monitor_trace: Option<std::cell::RefCell<Vec<String>>>,

    /// The per-tick decision trace (design D32): `Some` only while the bot is traced. Every
    /// behaviour-tree node the tick visits records itself here with its result and, via
    /// [`Self::why`], its reason. See `crate::engine::decision`.
    #[cfg(feature = "bot-debug")]
    pub decisions: Option<crate::engine::decision::DecisionTrace>,

    /// Target override set by `attack()` during this tick. `current_target()`
    /// checks this first so that nodes downstream of the targeting subtree
    /// (positioning, class rotation) see the freshly-acquired target instead
    /// of the stale snapshot value.
    pub pending_target: Cell<Option<UnitHandle>>,

    /// A target the coordinator holds this healer off this tick (`Bt::CoordinatorHold`): it reads
    /// as no target to the rest of the tick, so the rotation heals and casts nothing at it.
    pub held_off: Cell<Option<UnitHandle>>,
}

crate::engine::world_view::impl_world_view!(TickContext<'_, W>, interface, bot_handle);

impl<W: World + 'static> TickContext<'_, W> {
    /// Record that `spell` was just cast: arms the local GCD cache for the GCD that spell itself
    /// starts — none for an off-GCD spell (no `StartRecoveryTime`, or an on-next-swing ability).
    /// upstream: `Player::AddGCD`.
    pub fn note_spell_cast(&mut self, spell: playerbot_world::SpellId) {
        let gcd_ms = self.interface.spell_gcd_ms(spell);
        self.timers
            .on_spell_cast(spell, gcd_ms, self.server_time_ms);
    }

    /// Whether the local GCD cache holds. A GCD armed by a cast the live map then REFUSED never
    /// really started, so it is released here instead of locking every lower-priority ability out
    /// for its full length.
    pub fn gcd_active(&mut self) -> bool {
        if let Some(spell) = self.timers.gcd_spell(self.server_time_ms)
            && self.interface.cast_recently_refused(spell)
        {
            self.timers.release_gcd();
        }
        self.timers.gcd_active(self.server_time_ms)
    }

    /// Convenience: self current target handle (None if no target).
    /// Checks `pending_target` first (set by `attack()` this tick) so
    /// downstream nodes see the freshly-acquired target immediately.
    pub fn current_target(&self) -> Option<UnitHandle> {
        let h = match self.pending_target.get() {
            Some(h) => h,
            None => self.self_current_target(),
        };
        (h != 0 && self.held_off.get() != Some(h)).then_some(h)
    }

    /// Attack `target` — the targeting leaves' "make this my target": exactly [`Self::engage`], a
    /// melee swing for a melee bot (or a ranged one within 5 yards) and a selection for a caster at
    /// range, updating `pending_target` so downstream nodes see the new target this tick.
    ///
    /// It used to be a bare melee swing for every bot. The targeting leaves (attack-back, least-HP,
    /// raid marks, protect, assist …) all go through it, so a caster that picked the mob hitting it
    /// started a server melee chase toward it — the "caster runs in and every cast is cancelled"
    /// loop — and never selected it, reading `tgt=0 "In combat, choosing a target"` for the whole
    /// fight (watch4). upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/
    /// AttackAction.cpp `AttackAction::Attack` (`bot->Attack(target, !ai->IsRanged(bot) || dist < 5)`
    /// after `bot->SetSelectionGuid(guid)`).
    pub fn attack(&mut self, target: UnitHandle) -> bool {
        self.engage(target)
    }

    /// Engage `target` the way upstream's `AttackAction::Attack` does: a melee swing
    /// (`interface.attack`) for a melee bot, or for a ranged/caster bot already within 5 yards;
    /// otherwise only a SELECTION (`interface.select_target`), so a caster grinding at range enters
    /// its combat tree and casts instead of being chased into melee by a swing — which its ranged
    /// engage then cancelled, dropping it back to the World tree to swing again (the grind
    /// World ↔ Combat flip). Updates `pending_target` like [`Self::attack`].
    /// upstream: AttackAction.cpp `bot->Attack(target, !ai->IsRanged(bot) || dist2d < 5.0f)`.
    pub fn engage(&mut self, target: UnitHandle) -> bool {
        /// upstream's literal "close enough to melee anyway" gap for a ranged attacker.
        const RANGED_MELEE_GAP: f32 = 5.0;
        if self.coordinator_holds(target) {
            return self.hold_on(target);
        }
        if self.start_shot_pull(target) {
            return true;
        }
        let melee =
            !self.is_ranged_or_healer() || self.interface.unit_distance(target) < RANGED_MELEE_GAP;
        let engaged = if melee {
            self.interface.attack(target)
        } else {
            self.interface.select_target(target)
        };
        if engaged {
            self.pending_target.set(Some(target));
            // A target picked outside the fight (questing, grinding) is the bot's own pull: the
            // policy keeps it as the focus until it is killed, stalls or goes out of sight
            // (`bot::policy::own_attack_target`), which is what opens the combat tree on it.
            // upstream: `ChooseTargetActions.cpp` `AttackAnythingAction::Execute`
            // (`context->GetValue<ObjectGuid>("attack target")->Set(...)`).
            if self.active_fsm != ActiveFsm::Combat {
                self.blackboard.set(
                    crate::engine::blackboard::Key::EngageTargetHandle,
                    crate::engine::blackboard::Value::U64(target),
                );
            }
        }
        engaged
    }

    /// A wild solo melee bot opening a fight of its own on a mob out of reach: shoot or throw at it
    /// and let it come (the `Bt::Pull` record, the same pull a `pull` order makes), instead of
    /// running in. Once a mob: the next engage on it, or one whose shot never landed, is a plain
    /// melee swing. Returns whether the pull was set up (the mob is selected, `pending_target` and
    /// the own-target key set as for any engage).
    ///
    /// S (Dec 6): "bots should prioritize ranged pulls using ammo" — a warrior or rogue that ran in
    /// on a mob met its neighbours on the way, and fought three at once.
    fn start_shot_pull(&mut self, target: UnitHandle) -> bool {
        use crate::engine::blackboard::{Key, Value};
        /// Inside this the mob is as good as in melee (and inside a gun's minimum range).
        const SHOT_PULL_MIN_YARDS: f32 = 12.0;
        if self.active_fsm == ActiveFsm::Combat
            || self.blackboard.pull.is_some()
            || !self.attackers.is_empty()
            || self.blackboard.get_u64(Key::SelfPullTarget) == Some(target)
            || self.interface.unit_in_combat(target)
            || self.interface.unit_distance(target) <= SHOT_PULL_MIN_YARDS
            || !crate::world::wild::is_wild_solo(
                &*self.interface,
                self.master_guid,
                self.bot_handle,
            )
            || !self.can_shoot_pull()
        {
            return false;
        }
        let here = self.interface.unit_position(self.bot_handle);
        self.blackboard.pull = Some(crate::combat::pull::PullState::new(
            target,
            false,
            (here.x, here.y, here.z),
            self.server_time_ms,
        ));
        self.blackboard.set(Key::SelfPullTarget, Value::U64(target));
        self.blackboard
            .set(Key::EngageTargetHandle, Value::U64(target));
        self.interface.select_target(target);
        self.pending_target.set(Some(target));
        true
    }

    /// Whether the dungeon coordinator's orders keep this bot off `target` right now (the threat
    /// gate, …) — see [`crate::bot::coordination::attack_block`].
    /// Covers both the hard block and the self-throttle: a bot at its threat cap under the tank
    /// must not keep swinging either ([`crate::bot::coordination::threat_capped`]).
    pub fn coordinator_holds(&self, target: UnitHandle) -> bool {
        use crate::bot::coordination::{attack_block, threat_capped};
        let iface = &*self.interface;
        attack_block(self.settings, self.bot_handle, iface, target).is_some()
            || threat_capped(self.settings, self.bot_handle, iface, target)
    }

    /// Choose `target` without swinging at it: the coordinator holds the bot off it, but the pick
    /// stands (selected, and `pending_target` for the rest of the tick) so the hold leaf sees what
    /// the bot is waiting on and the attack follows the moment the order lifts. design: D5.
    fn hold_on(&mut self, target: UnitHandle) -> bool {
        self.interface.select_target(target);
        self.pending_target.set(Some(target));
        true
    }

    /// True if an encounter FSM is active (boss engaged).
    pub fn encounter_active(&self) -> bool {
        self.encounter
            .is_some_and(super::super::encounters::EncounterFsm::<W>::is_active)
    }

    /// NPC entry of the current boss (0 if no encounter).
    pub fn boss_entry(&self) -> u32 {
        self.encounter
            .map_or(0, super::super::encounters::EncounterFsm::<W>::boss_entry)
    }

    /// Current encounter phase ID (0 if no encounter).
    pub fn encounter_phase(&self) -> u32 {
        self.encounter
            .map_or(0, super::super::encounters::EncounterFsm::<W>::phase_id)
    }

    /// Check if a heal target is already claimed by another bot in the group.
    /// Returns `true` if claimed by someone else (we should skip this target).
    /// Returns `false` if unclaimed, claimed by us, or no group.
    pub fn is_heal_claimed_by_other(&self, target: UnitHandle) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(gs) = self.group_state else {
            return false;
        };
        gs.encounter.claims.is_claimed_by_other(
            self.bot_handle,
            &ClaimData::HealTarget(target),
            self.server_time_ms,
        )
    }

    /// Try to claim a heal target via the shared group state.
    /// Returns `true` if the claim was placed (or refreshed).
    /// Returns `false` if another bot already claimed it, or no group handle.
    pub fn try_claim_heal(&self, target: UnitHandle, ttl_ms: u64) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(handle) = self.group_handle else {
            return true;
        }; // solo = always ok
        let Some(mut gs) = handle.state().try_write() else {
            return true;
        }; // can't lock = optimistic
        gs.encounter.claims.try_claim(
            self.bot_handle,
            ClaimData::HealTarget(target),
            ttl_ms,
            self.server_time_ms,
        )
    }

    /// Check if a CC target is already claimed by another bot.
    pub fn is_cc_claimed_by_other(&self, target: UnitHandle) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(gs) = self.group_state else {
            return false;
        };
        gs.encounter.claims.is_claimed_by_other(
            self.bot_handle,
            &ClaimData::CcTarget(target),
            self.server_time_ms,
        )
    }

    /// Whether `unit` is fighting this bot's party: it is in combat and its victim is the bot, a
    /// group member, or one of their pets. A mob that is only walking by, or that is fighting a
    /// stranger, is not — the party leaves it alone. upstream: the `PlayerBots` `"attackers"` value
    /// (`AttackersValue`), which lists only units in combat with the bot's group.
    pub fn engaged_with_party(&self, unit: UnitHandle) -> bool {
        if !self.interface.unit_in_combat(unit) {
            return false;
        }
        let victim = self.interface.unit_current_target(unit);
        if victim == 0 {
            return false;
        }
        if victim == self.bot_handle || self.interface.unit_pet_handle(self.bot_handle) == victim {
            return true;
        }
        self.interface
            .bot_group_members()
            .as_slice()
            .iter()
            .any(|&member| member == victim || self.interface.unit_pet_handle(member) == victim)
    }

    /// Get the group's main tank. Checks `GroupCoordination.tank_order` first,
    /// then falls back to the FFI `group_get_tank()` (C++ server-side role).
    pub fn group_tank(&self) -> Option<UnitHandle> {
        if let Some(gs) = self.group_state
            && let Some(mt) = gs.coordination.main_tank()
        {
            return Some(mt);
        }
        self.interface.group_get_tank()
    }

    /// Get the group's active tank (for tank-swap awareness).
    /// Falls back to `group_tank()` if no active tank is set.
    pub fn active_tank(&self) -> Option<UnitHandle> {
        if let Some(gs) = self.group_state
            && let Some(at) = gs.coordination.active_tank()
        {
            return Some(at);
        }
        self.group_tank()
    }

    /// Try to claim a CC target.
    pub fn try_claim_cc(&self, target: UnitHandle, ttl_ms: u64) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(handle) = self.group_handle else {
            return true;
        };
        let Some(mut gs) = handle.state().try_write() else {
            return true;
        };
        gs.encounter.claims.try_claim(
            self.bot_handle,
            ClaimData::CcTarget(target),
            ttl_ms,
            self.server_time_ms,
        )
    }

    /// Check if a `DouseRune(entry)` claim is held by another bot.
    /// Solo bots see no claims and always return `false`.
    pub fn is_douse_claimed_by_other(&self, entry: u32) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(gs) = self.group_state else {
            return false;
        };
        gs.encounter.claims.is_claimed_by_other(
            self.bot_handle,
            &ClaimData::DouseRune(entry),
            self.server_time_ms,
        )
    }

    /// Try to claim a `DouseRune(entry)` slot. Returns `true` for solo
    /// bots (no group handle) so encounter logic still runs untouched.
    pub fn try_claim_douse(&self, entry: u32, ttl_ms: u64) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(handle) = self.group_handle else {
            return true;
        };
        let Some(mut gs) = handle.state().try_write() else {
            return true;
        };
        gs.encounter.claims.try_claim(
            self.bot_handle,
            ClaimData::DouseRune(entry),
            ttl_ms,
            self.server_time_ms,
        )
    }

    /// Release a `DouseRune(entry)` claim held by this bot. Cheap when
    /// the bot doesn't own it (no-op).
    pub fn release_douse(&self, entry: u32) {
        use crate::engine::claim::ClaimData;
        let Some(handle) = self.group_handle else {
            return;
        };
        let Some(mut gs) = handle.state().try_write() else {
            return;
        };
        gs.encounter
            .claims
            .release(self.bot_handle, &ClaimData::DouseRune(entry));
    }

    /// Check if an `AddPickup(target)` claim is held by another bot.
    pub fn is_add_pickup_claimed_by_other(&self, target: UnitHandle) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(gs) = self.group_state else {
            return false;
        };
        gs.encounter.claims.is_claimed_by_other(
            self.bot_handle,
            &ClaimData::AddPickup(target),
            self.server_time_ms,
        )
    }

    /// Try to claim an `AddPickup(target)` slot. Returns `true` for solo
    /// bots so off-tank pickup logic still runs untouched.
    pub fn try_claim_add_pickup(&self, target: UnitHandle, ttl_ms: u64) -> bool {
        use crate::engine::claim::ClaimData;
        let Some(handle) = self.group_handle else {
            return true;
        };
        let Some(mut gs) = handle.state().try_write() else {
            return true;
        };
        gs.encounter.claims.try_claim(
            self.bot_handle,
            ClaimData::AddPickup(target),
            ttl_ms,
            self.server_time_ms,
        )
    }

    /// Push a diagnostic line to the monitor log (no-op when monitor is off).
    /// These lines are flushed to the log file at the end of each tick. Without `bot-debug` this is
    /// an empty function: `line` is never formatted.
    #[cfg(not(feature = "bot-debug"))]
    #[inline]
    pub fn monitor(&mut self, line: impl std::fmt::Display) {
        let _ = line;
    }

    /// Push a diagnostic line to the monitor log (no-op when monitor is off).
    /// These lines are flushed to the log file at the end of each tick.
    #[cfg(feature = "bot-debug")]
    #[inline]
    pub fn monitor(&mut self, line: impl std::fmt::Display) {
        if self.monitor_trace.is_some() {
            let line = format!("{line}");
            // A diagnostic line is also the deciding node's reason unless it stated one itself
            // ([`Self::why`] wins) — so every leaf that already narrates its choice explains it in
            // the decision trace too (design D32).
            if let Some(trace) = self.decisions.as_mut() {
                trace.note_default(&line);
            }
            self.blackboard.push_monitor_line(line);
        }
    }

    /// Say WHY the node now deciding did what it did (design D32), for the decision trace: `"no
    /// corpse in 15y"`, `"threat gate shut on 0x…"`. Pass `format_args!(..)` — untraced, `reason`
    /// is never formatted and this is one branch. The last statement of a node wins. Without
    /// `bot-debug` this is an empty function.
    #[inline]
    pub fn why(&mut self, reason: impl std::fmt::Display) {
        #[cfg(feature = "bot-debug")]
        if let Some(trace) = self.decisions.as_mut() {
            trace.note(reason.to_string());
        }
        #[cfg(not(feature = "bot-debug"))]
        let _ = reason;
    }

    /// [`Self::why`] then `Failure` — the common "this gate is shut, because …" return.
    #[inline]
    pub fn fail_why(
        &mut self,
        reason: impl std::fmt::Display,
    ) -> crate::engine::bt_nodes::BtResult {
        self.why(reason);
        crate::engine::bt_nodes::BtResult::Failure
    }

    /// Whether the decision trace is being recorded this tick. Always `false` (a constant the
    /// optimiser folds away, with the reason formatting it guards) without `bot-debug`.
    #[inline]
    pub const fn tracing_decisions(&self) -> bool {
        #[cfg(feature = "bot-debug")]
        {
            self.decisions.is_some()
        }
        #[cfg(not(feature = "bot-debug"))]
        {
            false
        }
    }

    /// Get a human-readable spell name for monitor logging.
    /// Returns "SpellName(id)" or "#id" if the name isn't available.
    pub fn spell_name(&self, spell: playerbot_world::SpellId) -> String {
        let name = self.interface.get_spell_name(spell);
        if name.is_empty() || name.starts_with('#') {
            format!("#{}", spell.raw())
        } else {
            format!("{name}({})", spell.raw())
        }
    }

    /// Send a debug message to the bot's master in party chat.
    /// Only active when the monitor is enabled (development mode); `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    pub fn debug_say(&mut self, msg: &str) {
        if self.monitor_trace.is_some() {
            self.interface.say(msg, 0);
        }
    }

    /// True if this bot has the TANK role.
    pub fn is_tank(&self) -> bool {
        self.role.is_tank()
    }

    /// True if this bot is a ranged DPS or healer (should stay at range). A hunter whose bow, gun
    /// or crossbow has no ammo left fights in melee: every shot is refused without ammo, and held
    /// at range it stood "fighting" mobs at full health for minutes while they killed it (Dec 6:
    /// 96 of 130 random-bot hunters carried no ammo; 16 of the 29 bots locked in a fight that a
    /// minute later still had their target at 100% were hunters).
    pub fn is_ranged_or_healer(&self) -> bool {
        if self.role.is_heal() {
            return true;
        }
        if !self.role.is_dps() {
            return false;
        }
        match self.class {
            // A hunter with nothing to shoot — no ammo, or a broken bow or gun (S's Nongu, Dec 6:
            // every shot "not castable" in Scarlet Monastery with the Explosive Shotgun at 0) —
            // fights in melee rather than standing at range doing nothing.
            PlayerClass::Hunter => {
                !self.hunter_out_of_ammo() && !self.interface.bot_ranged_weapon_broken()
            }
            PlayerClass::Mage | PlayerClass::Warlock | PlayerClass::Priest => true,
            _ => false,
        }
    }

    /// Whether this melee bot (a warrior or a rogue, say) can open a fight from range with its ranged
    /// weapon: its class pull action is a shot or a throw, it can make it, and a bow, gun or crossbow
    /// has ammo to fire (a thrown weapon is its own ammo). A hunter or a caster already fights from
    /// range ([`Self::is_ranged_or_healer`]) and is not asked.
    ///
    /// S (Dec 6): "bots should prioritize ranged pulls using ammo" instead of running into a pack.
    pub fn can_shoot_pull(&self) -> bool {
        use crate::combat::pull::{can_do_pull_action, pull_action};
        if self.is_ranged_or_healer() {
            return false;
        }
        let action = pull_action(&*self.interface, self.class, &self.settings.strategies);
        action.needs_ranged_weapon
            && can_do_pull_action(&*self.interface, &action)
            && self.ranged_ammo_ready()
    }

    /// Whether the bot's ranged weapon has something to fire: no ammo needed (a hunter's thrown
    /// weapon, a wand), a thrown weapon (spent from its own stack), or loaded arrows / bullets that
    /// are still in the bags.
    pub fn ranged_ammo_ready(&self) -> bool {
        let ranged = self.interface.bot_equipped_ranged_subclass();
        if ranged == u32::MAX || self.interface.bot_ranged_weapon_broken() {
            return false;
        }
        match crate::factory::ammo::ammo_for_weapon(ranged, self.self_class_id()) {
            Some(ammo) if crate::factory::ammo::loads_into_ammo_slot(ammo) => {
                !self.hunter_out_of_ammo()
            }
            _ => true,
        }
    }

    /// Whether this bot holds a bow, gun or crossbow and has none of the ammo it fires left.
    pub fn hunter_out_of_ammo(&self) -> bool {
        let ranged = self.interface.bot_equipped_ranged_subclass();
        if ranged == u32::MAX
            || crate::factory::ammo::ammo_for_weapon(ranged, self.self_class_id()).is_none()
        {
            return false;
        }
        let ammo = self.interface.bot_current_ammo_id();
        ammo == 0
            || self
                .interface
                .item_count_in_bags(playerbot_world::ItemId(ammo))
                == 0
    }
}

// Allow bt_nodes tests to call make_test_ctx() and get a TickContext
#[cfg(test)]
impl crate::engine::context::tests::TestCtxOwned {
    pub fn as_ctx(&mut self) -> TickContext<'_, playerbot_world::MockWorld> {
        self.ctx()
    }
}

// ── Test helpers ──────────────────────────────────────────────────────────
#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::bot::settings::BotSettings;
    use crate::bot::state::PlayerClass;
    use crate::engine::{
        blackboard::Blackboard, hazards::HazardStore, threat_log::ThreatLog, throttles::Throttles,
        timers::BotTimers,
    };
    use playerbot_world::{BotRole, MockBot, MockWorld};

    // Default settings for tests (leaked to get a &'static reference).
    // This is fine in tests — the leak is tiny and process-scoped.
    fn default_test_settings() -> &'static BotSettings {
        use std::sync::LazyLock;
        static SETTINGS: LazyLock<BotSettings> = LazyLock::new(BotSettings::default);
        &SETTINGS
    }

    /// Build a minimal `TickContext` for use in unit tests.
    #[expect(
        clippy::too_many_arguments,
        reason = "test helper that wires every per-bot substate (timers/throttles/threat-log/hazards) explicitly"
    )]
    pub fn make_test_ctx_with<'a, W: World + 'static>(
        nearby: &'a [UnitHandle],
        attackers: &'a [UnitHandle],
        interface: &'a mut W,
        blackboard: &'a mut Blackboard,
        timers: &'a mut BotTimers,
        throttles: &'a mut Throttles,
        threat_log: &'a mut ThreatLog,
        hazards: &'a mut HazardStore,
    ) -> TickContext<'a, W> {
        let bot_handle = interface.bot_self();
        TickContext {
            nearby,
            attackers,
            group_state: None,
            group_handle: None,
            interface,
            blackboard,
            timers,
            throttles,
            threat_log,
            hazards,
            server_time_ms: 10_000,
            elapsed_ms: 100,
            minimal: false,
            bot_handle,
            master_guid: None,
            active_fsm: ActiveFsm::World,
            encounter: None,
            class: PlayerClass::Warrior,
            role: BotRole::DPS,
            settings: default_test_settings(),
            #[cfg(feature = "bot-debug")]
            monitor_trace: None,
            #[cfg(feature = "bot-debug")]
            decisions: None,
            pending_target: Cell::new(None),
            held_off: Cell::new(None),
        }
    }

    pub struct TestCtxOwned {
        /// The bot's own unit state. Tests read/write its fields directly
        /// (the former `snap.self_`); `ctx()` pushes it into `interface` so the
        /// built `TickContext`'s live `self_*` reads see it.
        pub snap: MockBot,
        pub nearby: Vec<UnitHandle>,
        pub attackers: Vec<UnitHandle>,
        pub interface: MockWorld,
        pub blackboard: Blackboard,
        pub timers: BotTimers,
        pub throttles: Throttles,
        pub threat_log: ThreatLog,
        pub hazards: HazardStore,
        pub time_ms: u64,
        pub settings: BotSettings,
    }

    impl TestCtxOwned {
        #[must_use]
        pub fn new() -> Self {
            Self {
                snap: MockBot::default(),
                nearby: vec![],
                attackers: vec![],
                interface: MockWorld::default(),
                blackboard: Blackboard::default(),
                timers: BotTimers::new(),
                throttles: Throttles::new(),
                threat_log: ThreatLog::new(),
                hazards: HazardStore::new(),
                time_ms: 10_000,
                settings: BotSettings::default(),
            }
        }

        pub fn ctx(&mut self) -> TickContext<'_, MockWorld> {
            self.interface.set_world(self.snap.clone());
            let bot_handle = self.interface.bot_self();
            TickContext {
                nearby: &self.nearby,
                attackers: &self.attackers,
                group_state: None,
                group_handle: None,
                interface: &mut self.interface,
                blackboard: &mut self.blackboard,
                timers: &mut self.timers,
                throttles: &mut self.throttles,
                threat_log: &mut self.threat_log,
                hazards: &mut self.hazards,
                server_time_ms: self.time_ms,
                elapsed_ms: 100,
                minimal: false,
                bot_handle,
                master_guid: None,
                active_fsm: ActiveFsm::World,
                encounter: None,
                class: PlayerClass::Warrior,
                role: BotRole::DPS,
                settings: &self.settings,
                #[cfg(feature = "bot-debug")]
                monitor_trace: None,
                #[cfg(feature = "bot-debug")]
                decisions: None,
                pending_target: Cell::new(None),
                held_off: Cell::new(None),
            }
        }
    }

    /// Convenience for tests that just need any valid context.
    #[must_use]
    pub fn make_test_ctx() -> TestCtxOwned {
        TestCtxOwned::new()
    }

    // Re-export so bt_nodes tests can use make_test_ctx() directly
    impl Default for TestCtxOwned {
        fn default() -> Self {
            Self::new()
        }
    }

    /// Test-only hook: push a `TestCtxOwned`'s `snap` fixture into whichever
    /// mock `World` backs a ctx, so bot/self/group/zone config set on
    /// `owned.snap` is visible through the live `bot_*`/`unit_*` accessors.
    pub trait ApplyTestWorld {
        fn apply_test_world(&mut self, world: &MockBot);
    }

    impl ApplyTestWorld for MockWorld {
        fn apply_test_world(&mut self, world: &MockBot) {
            self.set_world(world.clone());
        }
    }

    /// Build a `TickContext` from a `TestCtxOwned` + custom interface + encounter.
    pub fn make_encounter_ctx<'a, W: World + ApplyTestWorld>(
        owned: &'a mut TestCtxOwned,
        iface: &'a mut W,
        encounter: &'a dyn crate::encounters::EncounterFsm<W>,
        class: PlayerClass,
        role: BotRole,
    ) -> TickContext<'a, W> {
        iface.apply_test_world(&owned.snap);
        let mut ctx = make_test_ctx_with(
            &owned.nearby,
            &owned.attackers,
            iface,
            &mut owned.blackboard,
            &mut owned.timers,
            &mut owned.throttles,
            &mut owned.threat_log,
            &mut owned.hazards,
        );
        ctx.encounter = Some(encounter);
        ctx.class = class;
        ctx.role = role;
        ctx
    }
}
