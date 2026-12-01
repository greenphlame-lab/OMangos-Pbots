//! `Player::GetNPCIfCanInteractWith` — the one gate every "talk to an NPC" opcode passes before it
//! does any work: the gossip hello and select, the vendor list / buy / sell / buyback / repair, the
//! banker, the innkeeper and the stable master.
//!
//! It layers four things over the Tier-1 relation [`MapState::can_interact`]:
//!
//! 1. the player's own state — not on a taxi, not stunned / feigning / confused / fleeing /
//!    possessed (`UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL`);
//! 2. the handler's NPC-flag mask, and for a stable master the hunter class;
//! 3. `Unit::CanInteractNow` — neither side charmed, the player alive (or a ghost), not in a form
//!    that forbids NPC talk, and the NPC alive and not fighting;
//! 4. the alive-invisible gate (a spirit healer only answers the dead) and the 5-yard
//!    `INTERACTION_DISTANCE`, widened by both units' combat reach and measured in three dimensions.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::GetNPCIfCanInteractWith` (:2414-2453)
//! → classic/src/game/Entities/Relations.cpp `Unit::CanInteractNow` (:617-660)

use shared::ObjectGuid;

use super::MapState;
use super::geometry::distance_3d_sq;
use super::npcflag;
use crate::entities::Entity;
use crate::pets;

/// upstream: classic/src/game/Entities/ObjectDefines.h `INTERACTION_DISTANCE`.
pub(crate) const INTERACTION_DISTANCE: f32 = 5.0;

/// `CLASS_HUNTER`. upstream: classic/src/game/Globals/SharedDefines.h `Classes`.
const CLASS_HUNTER: u8 = 3;

/// `SHAPESHIFT_FLAG_STANCE` — a form that is not a shapeshift at all (the warrior stances).
/// upstream: classic/src/game/Globals/SharedDefines.h:1712.
const SHAPESHIFT_FLAG_STANCE: i32 = 0x0000_0001;

/// `SHAPESHIFT_FLAG_CAN_NPC_INTERACT`. upstream: classic/src/game/Globals/SharedDefines.h:1715.
const SHAPESHIFT_FLAG_CAN_NPC_INTERACT: i32 = 0x0000_0008;

/// `CREATURE_TYPE_FLAG_INTERACT_WHILE_DEAD` (`creature_template.creaturetypeflags`).
/// upstream: classic/src/game/Entities/CreatureDefines.h `CreatureTypeFlags` (:291)
const CREATURE_TYPE_FLAG_INTERACT_WHILE_DEAD: u32 = 0x0000_0080;

/// `CreatureStaticFlags2::INTERACT_WHILE_DEAD` (`creature_template.staticflags2`), which the
/// loader folds into the type flags. upstream: classic/src/game/Entities/CreatureDefines.h
/// `CreatureStaticFlags2` (:78) via classic/src/game/Globals/ObjectMgr.cpp
/// `ObjectMgr::GetTypeFlagsFromStaticFlags`
const STATIC_FLAG2_INTERACT_WHILE_DEAD: u32 = 0x0000_0800;

/// Whether a dead `creature` still answers interaction (`INTERACT_WHILE_DEAD`, from either column).
fn interacts_while_dead(creature: &crate::entities::Creature) -> bool {
    creature.type_flags & CREATURE_TYPE_FLAG_INTERACT_WHILE_DEAD != 0
        || creature.static_flags[1] & STATIC_FLAG2_INTERACT_WHILE_DEAD != 0
}

impl MapState {
    /// Stops `creature` walking its waypoints for its interaction pause: the creature's own
    /// `creature_template.interactionpausetimer` when it sets one, otherwise the configured
    /// `InteractionPauseTimer`; `0` never pauses. Every NPC window an interaction opens runs it.
    ///
    /// upstream: classic/src/game/Entities/Creature.h `Creature::GetInteractionPauseTimer` →
    /// `MotionMaster::PauseWaypoints`, as `HandleGossipHelloOpcode` and `SendListInventory` call it
    pub(crate) fn pause_for_interaction(&mut self, creature: ObjectGuid) {
        let pause = self
            .sim
            .interaction_pause_timers
            .get(&creature.entry())
            .copied()
            .unwrap_or(self.sim.config.interval.interaction_pause_timer);
        if pause > 0 {
            let until =
                tokio::time::Instant::now() + std::time::Duration::from_millis(u64::from(pause));
            self.sim.escort.paused_until.insert(creature, until);
        }
    }

    /// Whether `player` may use `npc`'s services through a handler whose flag mask is
    /// `npc_flag_mask` (`0` = `UNIT_NPC_FLAG_NONE`, the gossip handlers). See the module doc.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetNPCIfCanInteractWith`
    pub(crate) fn npc_if_can_interact(
        &self,
        player: ObjectGuid,
        npc: ObjectGuid,
        npc_flag_mask: u32,
    ) -> bool {
        let Some(Entity::Player(me)) = self.sim.map.get(player) else {
            return false;
        };
        // "some basic checks": `IsTaxiFlying()`.
        if self.on_taxi_flight(player) {
            return false;
        }
        // "not in interactive state": `UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL` — stunned, feigning
        // death, confused, fleeing (the crowd-control auras) and possessed (a charm). The logout
        // timer bit is never set in classic and `RETREATING` is a creature state.
        if self.sim.aura.crowd_controlled(player)
            || self.sim.threat_state.feigning.contains(&player)
            || self.is_charmed(player)
        {
            return false;
        }
        // "exist": `GetAnyTypeCreature` — pets included.
        let Some(Entity::Creature(creature)) = self.sim.map.get(npc) else {
            return false;
        };
        // "appropriate npc type".
        if npc_flag_mask != 0 && creature.npc_flags & npc_flag_mask == 0 {
            return false;
        }
        if npc_flag_mask == npcflag::STABLEMASTER && me.class != CLASS_HUNTER {
            return false;
        }
        if !self.can_interact_now(player, npc) {
            return false;
        }
        if !me.is_dead() && self.invisible_for_alive(npc) {
            return false;
        }
        // "not too far": `unit->IsWithinDistInMap(this, INTERACTION_DISTANCE)`.
        let (me_at, npc_at) = (me.position, creature.position);
        if me_at.map != npc_at.map {
            return false;
        }
        let max = INTERACTION_DISTANCE + self.combat_reach(npc) + self.combat_reach(player);
        distance_3d_sq(&me_at, &npc_at) < max * max
    }

    /// `Player::GetGameObjectIfCanInteractWith(guid)` with no type filter: the player's own state
    /// (taxi, `UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL`), then the object's per-type reach
    /// ([`Self::within_interaction_distance`]).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetGameObjectIfCanInteractWith`
    /// (:2455-2481)
    pub(crate) fn go_if_can_interact(&self, player: ObjectGuid, object: ObjectGuid) -> bool {
        if !matches!(self.sim.map.get(player), Some(Entity::Player(_))) {
            return false;
        }
        if self.on_taxi_flight(player)
            || self.sim.aura.crowd_controlled(player)
            || self.sim.threat_state.feigning.contains(&player)
            || self.is_charmed(player)
        {
            return false;
        }
        self.within_interaction_distance(player, object)
    }

    /// `Unit::CanInteractNow` for a player addressing a creature: the immediate-response layer
    /// over [`Self::can_interact`].
    ///
    /// A dead NPC is refused unless it is a creature flagged `INTERACT_WHILE_DEAD`. Upstream's arm
    /// tests the CALLER's type id instead of the target's (U60), which refuses a player every dead
    /// creature whatever its flag says; the flag is read here as the arm's own comment describes.
    ///
    /// upstream: classic/src/game/Entities/Relations.cpp `Unit::CanInteractNow` (:617-660)
    fn can_interact_now(&self, player: ObjectGuid, npc: ObjectGuid) -> bool {
        let Some(Entity::Player(me)) = self.sim.map.get(player) else {
            return false;
        };
        if self.on_taxi_flight(player) || self.is_charmed(player) {
            return false;
        }
        // Dead, unless a released ghost.
        if me.is_dead() && !me.is_ghost() {
            return false;
        }
        // Shapeshifted into a form that does not allow NPC talk. A form without a
        // `SpellShapeshiftForm.dbc` row, or a stance, is not a shapeshift (`IsShapeShifted`).
        if let Some(flags) = self.sim.dbc.shapeshift_form_flags(me.shapeshift_form)
            && flags & SHAPESHIFT_FLAG_STANCE == 0
            && flags & SHAPESHIFT_FLAG_CAN_NPC_INTERACT == 0
        {
            return false;
        }
        let Some(target) = self.sim.map.get(npc) else {
            return false;
        };
        // "We can't interact with dead units, unless it's a creature with special flag".
        if target.health() == 0 && !matches!(target, Entity::Creature(c) if interacts_while_dead(c))
        {
            return false;
        }
        if self.is_charmed(npc) {
            return false;
        }
        // "units who are currently fighting": `UNIT_FLAG_PET_IN_COMBAT` (an owned unit in combat)
        // or a current victim.
        let has_victim = self.sim.melee.state.contains_key(&npc);
        let owned_in_combat =
            self.sim.controlled.get(npc).is_some() && self.sim.unit_in_combat(npc.raw());
        if has_victim || owned_in_combat {
            return false;
        }
        self.can_interact(player, npc)
    }

    /// Whether `unit` has a charmer (`GetCharmerGuid()`): it is held by a charm or possess, not
    /// merely owned as a pet.
    fn is_charmed(&self, unit: ObjectGuid) -> bool {
        matches!(
            self.sim.controlled.get(unit).map(|record| &record.aspect),
            Some(pets::Aspect::Charmed(_))
        )
    }
}
