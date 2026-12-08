//! Playerbot-host API — the `crate::bot_host::MapAccess` trait implementation for [`MapState`].
//!
//! These ~300 methods are the surface the playerbot host / dispatch drives (they fire off the
//! 20 Hz map tick, on bot action, not on the tick itself). Relocated verbatim out of `world.rs`
//! as a child module of `world`; the trait impl calls `MapState`'s private methods/fields via
//! `self` (a descendant module sees an ancestor's private items), so the move needs no visibility
//! churn and is byte-identical.

use std::sync::Arc;

use super::{
    AGGRO_RADIUS, ChannelRequest, ChatKind, CityElevatorStep, CrossFinal, CrossStep, Entity,
    FACTION_FLAG_AT_WAR, FACTION_FLAG_HIDDEN, FACTION_FLAG_INVISIBLE_FORCED,
    FACTION_FLAG_PEACE_FORCED, FACTION_FLAG_VISIBLE, GroupRequest, GuildRequest, HashMap, HashSet,
    ITEM_DYNFLAG_BINDED, Instant, MapData, MapKind, MapState, MeetingStoneRequest, ObjectGuid,
    Position, PowerKind, Rng, SolicitSource, TempSpawn, Vector3d, aggro_radius_with, aura_state,
    auras, bg, block_on_in_place, bot_item_facts, cast_state, chat_wire, decide_loot_vote,
    distance_3d, duel_ops, entities, gossip_state, horizontal_distance, inventory, is_bank_slot,
    item_chat_link, item_equip_metas, item_quality_levels, loot, loot_item_metas, loot_state, mail,
    mail_ops, motion_state, mount_ground_speed, now_unix, npcflag, pets, power_kind,
    questgiver_ops, quests, resolve_taught_recipes, resurrect_ops, reward_choice_rank, taxi_known,
    taxi_state, trade, trade_ops, tradeskill_recipes, unix_seconds, update,
};

impl crate::bot_host::MapAccess for MapState {
    fn sim_data(&self) -> &MapData {
        &self.sim
    }

    fn los_view(&self) -> nav::LosView<'_> {
        // Borrow the resident nav geometry for the decide workers; a map with no nav data hands out
        // the empty fail-open view (LoS clear, no walkable point) — the same policy the `*_loaded`
        // reads use inline.
        match self.nav.as_ref() {
            Some(nav) => nav.los_view(),
            None => nav::LosView::empty(),
        }
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn now_ms(&self) -> u64 {
        self.sim.now_ms()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_position(&self, guid: u64) -> Option<(f32, f32, f32, f32)> {
        self.sim.unit_position(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn human_player_positions(&self) -> Vec<(f32, f32, f32)> {
        self.sim.human_player_positions()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn human_player_zone_ids(&self) -> Vec<u32> {
        self.sim.human_player_zone_ids()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_is_alive(&self, guid: u64) -> bool {
        self.sim.unit_is_alive(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_state(&self, guid: u64) -> Option<crate::bot_host::UnitState> {
        self.sim.unit_state(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_cast(&self, guid: u64) -> Option<(u32, f32)> {
        self.sim.unit_cast(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_is_channeling(&self, guid: u64) -> bool {
        self.sim.unit_is_channeling(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_target(&self, guid: u64) -> u64 {
        self.sim.unit_target(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_name(&self, guid: u64) -> String {
        self.sim.unit_name(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_in_combat(&self, guid: u64) -> bool {
        self.sim.unit_in_combat(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_combo_points(&self, guid: u64) -> u8 {
        self.sim.unit_combo_points(guid)
    }

    fn unit_say(&mut self, guid: u64, msg: &str) {
        // Route through the normal /say fan-out so nearby players see it.
        self.player_chat(ObjectGuid::from_raw(guid), ChatKind::Say, 0, msg);
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_distance(&self, from: u64, to: u64) -> Option<f32> {
        self.sim.unit_distance(from, to)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_is_moving(&self, guid: u64) -> bool {
        self.sim.unit_is_moving(guid)
    }

    fn move_to(&mut self, guid: u64, x: f32, y: f32, z: f32) {
        if self.bot_step_off_elevator_if_riding(guid, x, y, z) {
            return;
        }
        // Drive the bot through its server-side movement generator: nav-route the walk and advance
        // the bot's position along it over time (see `start_bot_move`). NOT `creature_move_point`,
        // which snaps the position to the destination instantly — that made the bot's own AI read
        // "arrived" every tick and re-pick a destination, so it teleported dest-to-dest (speedhack).
        // No avoid zones: the plain filtered route.
        self.start_bot_move(ObjectGuid::from_raw(guid), Vector3d { x, y, z }, &[]);
    }

    fn bot_move_avoiding_mobs(&mut self, guid: u64, x: f32, y: f32, z: f32, except: u64) -> bool {
        /// How far around the bot to look for mobs to route around. A bot far below a mob's level
        /// sees that mob's aggro reach grow ~1 yd/level (`aggro_radius_with`), so the scan has to
        /// extend past the *largest* reach a candidate could have, not just the base ring. The leg
        /// is re-planned every 20 yards walked (`start_bot_move`), so mobs further along it are
        /// picked up as the bot comes into their range.
        const SCAN_RANGE: f32 = AGGRO_RADIUS * 4.0;
        /// The "mob proximity" ring: this many times the mob's aggro reach, a mild detour.
        /// upstream: `SetAvoidAreaAction`'s `setArea(.., 12, GetAttackDistance(bot) * 2.5)`.
        const PROXIMITY_SCALE: f32 = 2.5;
        /// upstream: `PathFinder::createFilter`'s `setAreaCost(12, 5.0f)` (mob proximity).
        const PROXIMITY_COST: f32 = 5.0;
        /// upstream: `PathFinder::createFilter`'s `setAreaCost(13, 20.0f)` (mob aggro).
        const AGGRO_COST: f32 = 20.0;

        if self.bot_step_off_elevator_if_riding(guid, x, y, z) {
            return true;
        }

        let origin = ObjectGuid::from_raw(guid);
        // Still walking this leg, not yet due for a re-plan: keep it, and skip the scan.
        if self.bot_point_leg_in_flight(origin, x, y, true) {
            return true;
        }
        let Some(from) = self.sim.map.get(origin).map(Entity::position) else {
            return false;
        };
        let bot_level = match self.sim.map.get(origin) {
            Some(Entity::Player(player)) => player.level,
            _ => 0,
        };
        let bot_radius = self.sim.unit_bounding_radius(origin);
        let from_faction = self.unit_faction(origin);
        // `SetAvoidAreaAction`'s candidate filter: nearby hostile mobs that are not service NPCs and
        // not trivially low-level (players/friendlies are left out — only mob packs are routed around).
        let mut zones: Vec<nav::AvoidZone> = Vec::new();
        for entity in self.sim.map.entities_near(&from) {
            let Entity::Creature(creature) = entity else {
                continue;
            };
            if creature.guid.raw() == except
                || creature.health == 0
                || creature.npc_flags != 0
                || creature.level + 3 < bot_level
                || distance_3d(&from, &creature.position) > SCAN_RANGE
            {
                continue;
            }
            let other_faction = self.unit_faction(creature.guid);
            if self.sim.dbc.is_hostile(from_faction, other_faction)
                || self.sim.dbc.is_hostile(other_faction, from_faction)
            {
                // The aggro ring = this mob's real, level-scaled aggro reach (upstream marks `area 13`
                // at `GetAttackDistance`): a low-level bot routing past a much higher mob keeps ~1
                // extra yard per level of difference, and a mob that sees further (a script's
                // override) or not at all is sized for THAT mob. The aggro test measures between the
                // two bodies' edges (`IsWithinDistInMap` adds both bounding radii), so the ring does
                // too — a path skirting the bare reach from the mob's centre is already inside it.
                // upstream: `SetAvoidAreaAction` placing avoid zones at `Unit::GetAttackDistance`.
                let reach = self.bot_avoid_radius(creature.guid, creature.level, bot_level);
                if reach <= 0.0 {
                    continue; // never aggroes on sight: nothing to keep clear of.
                }
                let aggro = reach + self.sim.unit_bounding_radius(creature.guid) + bot_radius;
                let (cx, cy) = (creature.position.x, creature.position.y);
                zones.push(nav::AvoidZone {
                    x: cx,
                    y: cy,
                    radius: reach * PROXIMITY_SCALE,
                    cost: PROXIMITY_COST,
                });
                zones.push(nav::AvoidZone {
                    x: cx,
                    y: cy,
                    radius: aggro,
                    cost: AGGRO_COST,
                });
            }
        }
        // Route around the mobs and walk the resulting path; with nothing to avoid (or no avoidance
        // route) `start_bot_move` falls back to a straight leg, exactly like upstream's
        // `GeneratePathAvoidingHazards` falling back to a normal path. The bot's position advances
        // along the route over time (see `start_bot_move`) — no instant snap.
        self.start_bot_move(origin, Vector3d { x, y, z }, &zones);
        true
    }

    fn follow(&mut self, guid: u64, target: u64, dist: f32, angle: f32) {
        self.start_follow(
            ObjectGuid::from_raw(guid),
            ObjectGuid::from_raw(target),
            dist,
            angle,
        );
    }

    fn chase(&mut self, guid: u64, target: u64) {
        self.start_chase(ObjectGuid::from_raw(guid), ObjectGuid::from_raw(target));
    }

    fn stop_moving(&mut self, guid: u64) {
        let guid = ObjectGuid::from_raw(guid);
        // Halt first, then drop the whole movement arbiter (the follow relationship and any
        // in-flight leg). `stop_creature_movement` finds the in-flight leg on the arbiter: dropped
        // first, it saw nothing moving and sent no halt, so every client — the player's own, when
        // Auto was switched off on their character — kept running the last leg to its end (S,
        // Dec 6: "she kept moving to a point then eventually came to a stop").
        // upstream: `Unit::StopMoving` (`MoveSplineInit::Stop`, then `GetMotionMaster()->Clear()`).
        motion_state::stop_creature_movement(self, guid);
        self.sim.motion_state.masters.remove(&guid);
    }

    fn bot_teleport(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Another map is a FAR teleport — the travel executor's step off a boat onto the far dock, or
        // a dock-to-dock crossing. A near relocation would only relabel the bot's position while it
        // stayed on this map task, and this map's navmesh knows nothing of that map's ground, so it
        // goes through the real transfer (lock ladder included) with the requested height.
        // upstream: `Player::TeleportTo`'s far arm.
        if map != self.sim.map_id {
            self.begin_far_teleport(
                bot,
                Position {
                    map,
                    zone: 0,
                    x,
                    y,
                    z,
                    orientation: 0.0,
                },
                None,
            );
            return true;
        }
        // Ground-snap to the resident navmesh so the blink lands on walkable floor instead of the
        // straight-line interpolation's mid-air / underground `z`. Falls back to the requested `z`
        // when nav is absent or the point isn't on a loaded tile.
        let gz = self
            .nav
            .as_mut()
            .and_then(|nav| {
                nav.ensure_loaded(x, y);
                nav.height_at(x, y, z)
            })
            .unwrap_or(z);
        // Silvermoon: never onto the Ironforge mountain top — the floor under the spot, or the
        // nearest city floor point (`crate::ironforge_roof`).
        let (x, y, gz) = if crate::ironforge_roof::on_roof(map, x, y, gz) {
            let under = self
                .nav
                .as_mut()
                .and_then(|nav| nav.height_at(x, y, crate::ironforge_roof::FLOOR_HINT_Z));
            crate::ironforge_roof::off_roof(map, x, y, gz, under).unwrap_or((x, y, gz))
        } else {
            (x, y, gz)
        };
        // Same-map hop. `teleport_player` cancels any in-flight leg and re-aims a live follow from the
        // new spot.
        self.teleport_player(
            bot,
            Position {
                map,
                zone: 0,
                x,
                y,
                z: gz,
                orientation: 0.0,
            },
        );
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_aura(&self, guid: u64, spell_id: u32) -> Option<crate::bot_host::AuraInfo> {
        self.sim.unit_aura(guid, spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_auras(&self, guid: u64) -> Vec<crate::bot_host::AuraInfo> {
        self.sim.unit_auras(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_aura_state_mask(&self, guid: u64) -> u32 {
        self.sim.unit_aura_state_mask(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_threat_list(&self, guid: u64) -> Vec<(u64, f32)> {
        self.sim.unit_threat_list(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_threat_from(&self, guid: u64, from: u64) -> f32 {
        self.sim.unit_threat_from(guid, from)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_attackers(&self, guid: u64) -> Vec<u64> {
        self.sim.bot_attackers(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_is_fleeing(&self, guid: u64) -> bool {
        self.sim.unit_is_fleeing(guid)
    }

    fn units_near(&self, guid: u64, range: f32, hostile: bool) -> Vec<u64> {
        // Pure-sim scan lives on [`MapData::units_near_los`]; supply the real (nav + cache) LoS
        // predicate. The parallel decide path calls the same core with an optimistic LoS.
        self.sim.units_near_los(guid, range, hostile, &|a, b| {
            self.within_los_loaded(a, b, nav::IGNORE_M2)
        })
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn injured_friendly_npc_nearby(&self, guid: u64, range: f32) -> bool {
        self.sim.injured_friendly_npc_nearby(guid, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn leave_far_away_facts(&self, guid: u64) -> Option<(bool, bool, u8, u32)> {
        self.sim.leave_far_away_facts(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_in_battleground_queue(&self, guid: u64) -> bool {
        self.sim.bot_in_battleground_queue(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn spell_applies_fear(&self, spell_id: u32) -> bool {
        self.sim.spell_applies_fear(spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_rooted_party_member(&self, guid: u64) -> u64 {
        self.sim.bot_rooted_party_member(guid)
    }

    fn bot_enter_area_trigger(&mut self, guid: u64, trigger: u32) -> bool {
        // Only a real teleport portal — this is the sanctioned counterpart to the portal exclusion
        // in `bot_activate_area_trigger_here`. upstream: `AreaTriggerAction`'s deliberate fire.
        if !self.sim.areatrigger_teleports.contains_key(&trigger) {
            return false;
        }
        self.area_trigger(ObjectGuid::from_raw(guid), trigger);
        true
    }

    fn has_line_of_sight(&self, from: u64, to: u64) -> bool {
        // A bot's "can I see / shoot / cast at that" probe: the reference's player-side equivalents
        // (`Spell::CheckCast`, `UnitAI::DetectOrAttack`) all pass `ignoreM2Model = true`.
        self.within_los_loaded(
            ObjectGuid::from_raw(from),
            ObjectGuid::from_raw(to),
            nav::IGNORE_M2,
        )
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn spell_cooldown_ms(&self, caster: u64, spell_id: u32) -> u32 {
        self.sim.spell_cooldown_ms(caster, spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn spell_max_range(&self, spell_id: u32) -> f32 {
        self.sim.spell_max_range(spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn can_cast(&self, caster: u64, spell_id: u32, target: u64) -> bool {
        self.sim.can_cast(caster, spell_id, target, &|from, to| {
            self.within_los_loaded(from, to, nav::IGNORE_M2)
        })
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn spell_gcd_ms(&self, spell_id: u32) -> u32 {
        self.sim.spell_gcd_ms(spell_id)
    }

    fn bot_cast_spell(&mut self, caster: u64, spell_id: u32, target: u64) -> bool {
        // 0 = no explicit target: let the cast self-/area-resolve from the caster.
        let target = (target != 0).then(|| ObjectGuid::from_raw(target));
        let caster_guid = ObjectGuid::from_raw(caster);
        // A facing-required spell (the `spell_facing` set) cast at a unit outside the bot's frontal
        // arc: turn to it first, as a client would, so `CheckRange`'s `UNIT_NOT_INFRONT` does not
        // refuse a cast the brain was right to pick (its `can_cast` passes facing for exactly this
        // reason). upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp
        // `PlayerbotAI::CastSpell` (`if (!IsInFront(bot, faceTo, …)) SetFacingTo(bot, faceTo)`).
        if let Some(victim) = target
            && victim != caster_guid
            && self.sim.spell_store.requires_facing(spell_id)
            && !self
                .sim
                .has_in_arc(caster_guid, victim, std::f32::consts::PI)
            && let (Some(from), Some(to)) = (
                self.sim.map.get(caster_guid).map(Entity::position),
                self.sim.map.get(victim).map(Entity::position),
            )
        {
            self.bot_set_facing(caster, (to.y - from.y).atan2(to.x - from.x));
        }
        cast_state::begin_cast(self, caster_guid, spell_id, target, None, None, None)
    }

    fn bot_cast_spell_pos(&mut self, caster: u64, spell_id: u32, x: f32, y: f32, z: f32) -> bool {
        cast_state::begin_cast(
            self,
            ObjectGuid::from_raw(caster),
            spell_id,
            None,
            None,
            None,
            Some((x, y, z)),
        )
    }

    fn bot_attack(&mut self, caster: u64, target: u64) -> bool {
        let caster = ObjectGuid::from_raw(caster);
        let target = ObjectGuid::from_raw(target);
        // begin_attack's gates, applied here too so a mid-combat target switch honours them. The
        // self-check matters most on THIS path: an already-swinging bot switches target by writing
        // `state.target` directly, so without it a brain that resolved its own guid would turn the bot
        // on itself mid-fight without ever going through `begin_attack`.
        // upstream: `Unit::Attack` — `if (!victim || victim == this) return false;`.
        if caster == target
            || self.sim.map.get(caster).is_none_or(|c| c.health() == 0)
            || self.sim.map.get(target).is_none_or(|t| t.health() == 0)
            || self.sim.gm.mode.contains(&caster)
            || self.sim.gm.mode.contains(&target)
        {
            return false;
        }
        match self.sim.melee.state.get_mut(&caster) {
            // Already swinging — switch target like a re-issued CMSG_ATTACKSWING.
            Some(state) => state.target = target,
            None => self.begin_attack(caster, target, Instant::now()),
        }
        self.sim.melee.state.contains_key(&caster)
    }

    fn bot_select_target(&mut self, guid: u64, target: u64) {
        // The same write a client's CMSG_SET_SELECTION makes (see `MapCommand::SetSelection`), so
        // `unit_target` reads it back and observers see the bot's target frame update.
        let guid = ObjectGuid::from_raw(guid);
        let target = ObjectGuid::from_raw(target);
        if target.is_empty() {
            self.sim.selections.remove(&guid);
        } else {
            self.sim.selections.insert(guid, target);
        }
        self.broadcast_target_field(guid, target);
    }

    fn bot_auto_attack(&mut self, caster: u64, enable: bool) -> bool {
        let caster = ObjectGuid::from_raw(caster);
        if enable {
            // Auto-swing is implicit once engaged; report whether melee is in progress.
            self.sim.melee.state.contains_key(&caster)
        } else {
            self.end_attack(caster);
            true
        }
    }

    fn bot_stop_auto_repeat(&mut self, caster: u64) {
        self.cancel_auto_repeat(ObjectGuid::from_raw(caster));
    }

    fn bot_taunt(&mut self, caster: u64, victim: u64) -> bool {
        self.apply_taunt(ObjectGuid::from_raw(caster), ObjectGuid::from_raw(victim))
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_on_taxi(&self, guid: u64) -> bool {
        self.sim.unit_on_taxi(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_is_mounted(&self, guid: u64) -> bool {
        self.sim.unit_is_mounted(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn map_id(&self) -> u32 {
        self.sim.map_id()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn instance_id(&self) -> u32 {
        self.sim.instance_id()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn is_overworld(&self) -> bool {
        self.sim.is_overworld()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn map_kind_tag(&self) -> crate::bot_host::MapKindTag {
        self.sim.map_kind_tag()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn map_name_lower(&self) -> String {
        self.sim.map_name_lower()
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_area_id(&self, guid: u64) -> u32 {
        self.sim.unit_area_id(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn unit_zone_id(&self, guid: u64) -> u32 {
        self.sim.unit_zone_id(guid)
    }

    /// Delegates to [`MapData`].
    fn unit_area_level(&self, guid: u64) -> i32 {
        self.sim.unit_area_level(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn zone_and_area_names(&self, guid: u64) -> (String, String) {
        self.sim.zone_and_area_names(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn area_name_lower(&self, guid: u64) -> String {
        self.sim.area_name_lower(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_durability_pct(&self, guid: u64) -> u8 {
        self.sim.bot_durability_pct(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_lowest_item_durability_pct(&self, guid: u64) -> u8 {
        self.sim.bot_lowest_item_durability_pct(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_bag_space_pct(&self, guid: u64) -> u8 {
        self.sim.bot_bag_space_pct(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_equip_gear_score(&self, guid: u64) -> u32 {
        self.sim.bot_equip_gear_score(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_equipped_item_in_slot(&self, guid: u64, slot: u8) -> u32 {
        self.sim.bot_equipped_item_in_slot(guid, slot)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_equipped_item_broken(&self, guid: u64, slot: u8) -> bool {
        self.sim.bot_equipped_item_broken(guid, slot)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_item_broken(&self, guid: u64, item_id: u32) -> bool {
        self.sim.bot_item_broken(guid, item_id)
    }

    fn bot_destroy_all_equipped_items(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        let slots: Vec<u8> = player
            .items
            .iter()
            .filter(|item| {
                item.bag == inventory::BUILTIN_BAG && item.slot <= inventory::LAST_EQUIPMENT_SLOT
            })
            .map(|item| item.slot)
            .collect();
        for slot in slots {
            // `amount == 0` destroys the whole item; `destroy_item` un-applies its gear stats
            // (via `refresh_gear`) and persists the delete.
            self.destroy_item(player_guid, inventory::BUILTIN_BAG, slot, 0);
        }
    }

    fn bot_equip_new_item_in_slot(
        &mut self,
        guid: u64,
        slot: u8,
        item_id: u32,
        random_property: u32,
    ) -> bool {
        let player_guid = ObjectGuid::from_raw(guid);
        // The factory owns destroying any existing item in the slot before equipping the new one.
        if self.bot_equipped_item_in_slot(guid, slot) != 0 {
            self.destroy_item(player_guid, inventory::BUILTIN_BAG, slot, 0);
        }
        // Create the item directly into the equipment slot synchronously (the guid is minted in
        // memory; `finish_loot_store` places it and resolves the rolled random property's bonuses).
        let placed = self.persist_new_item(player_guid, item_id, 1, inventory::BUILTIN_BAG, slot);
        let Ok(Some(item_guid)) = placed else {
            return false;
        };
        // An explicit override (`PlayerbotFactory::SetItemRandomProperties`): replace the rolled
        // suffix with the factory's chosen best id and recompute its stat/resistance bonuses.
        if random_property != 0 {
            let (stats, resist) = self.item_extra_bonus(0, random_property);
            if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid)
                && let Some(item) = player.items.iter_mut().find(|item| item.guid == item_guid)
            {
                item.random_prop = random_property;
                item.enchant_stats = stats;
                item.enchant_resistances = resist;
            }
            let pool = self.sim.pool.clone();
            // Key by the owner so this UPDATE orders after the item's owner-keyed insert (above);
            // an item-guid key would shard separately and could run before the row exists.
            crate::persist::submit(u64::from(player_guid.counter()), async move {
                if let Err(err) =
                    entities::save_random_property(&pool, item_guid.counter(), random_property)
                        .await
                {
                    tracing::error!(?item_guid, ?err, "could not persist item random property");
                }
            });
        }
        // Apply the newly-equipped item's stats (base + suffix bonuses) to the bot.
        self.refresh_gear(player_guid, &[slot]);
        true
    }

    fn bot_init_stats_for_level(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        let (race, class, level) = (player.race, player.class, player.level);
        let pool = self.sim.pool.clone();
        // The class/level base stat block lives in the DB; load it synchronously (cold factory path).
        let (stats, base_health, base_mana, _next) =
            match block_on_in_place(entities::level_up_data(&pool, race, class, level)) {
                Ok(data) => data,
                Err(err) => {
                    tracing::error!(?err, guid, level, "could not load bot level stats");
                    return;
                }
            };
        // InitStatsForLevel: install the race/class base stats for the level.
        if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) {
            player.stats = stats;
            player.base_health = base_health;
            player.base_mana = base_mana;
        }
        // UpdateAllStats: recompute the effective stats (base + worn gear) and the max vitals, and
        // broadcast the paperdoll fields.
        aura_state::refresh_aura_modifiers(self, player_guid);
        // InitStatsForLevel(true) leaves the bot at full health/mana.
        if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) {
            player.health = player.max_health;
            if power_kind(player.class) == PowerKind::Mana {
                player.power = player.max_power;
            }
        }
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        // The FILL above stays mana-only — upstream's `InitStatsForLevel(true)` does not top a
        // rogue's energy or a warrior's rage — but the broadcast carries whichever pool the class
        // actually has, so its max reaches the client in the right field.
        let power = Some((power_kind(player.class), player.max_power, player.power));
        let (max_health, health) = (player.max_health, player.health);
        self.broadcast_player_max_vitals(player_guid, max_health, health, power);
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_item_count_in_bags(&self, guid: u64, item_id: u32) -> u32 {
        self.sim.bot_item_count_in_bags(guid, item_id)
    }

    fn bot_sell_item(&mut self, guid: u64, item_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(vendor) = self.bot_nearest_npc_with_flag(bot, npcflag::VENDOR) else {
            return false;
        };
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return false;
        };
        let item_guid = player
            .items
            .iter()
            .find(|item| {
                item.entry == item_id
                    && !(item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT)
            })
            .map(|item| item.guid);
        let Some(item_guid) = item_guid else {
            return false;
        };
        // amount 0 = sell the whole stack, as the sell handler interprets it.
        self.sell_item(bot, vendor, item_guid, 0);
        true
    }

    fn bot_auction_post(&mut self, guid: u64, item_id: u32, start_bid: u32, buyout: u32) -> bool {
        /// A bot's listings run 8 hours, the vanilla client's middle choice. upstream:
        /// `AhAction::GetPostTime` (`8 * HOUR / MINUTE` on `MANGOSBOT_ZERO`).
        const POST_MINUTES: u32 = 8 * 60;
        let bot = ObjectGuid::from_raw(guid);
        let Some(auctioneer) = self.bot_nearest_npc_with_flag(bot, npcflag::AUCTIONEER) else {
            return false;
        };
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return false;
        };
        let Some(item_guid) = player
            .items
            .iter()
            .find(|item| {
                item.entry == item_id
                    && !(item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT)
            })
            .map(|item| item.guid)
        else {
            return false;
        };
        super::auction_state::auction_sell(
            self,
            bot,
            auctioneer,
            item_guid,
            start_bid,
            buyout,
            POST_MINUTES,
        );
        true
    }

    fn bot_auction_buy(&mut self, guid: u64, auction_id: u32, buyout: u32) -> bool {
        if auction_id == 0 || buyout == 0 {
            return false;
        }
        let bot = ObjectGuid::from_raw(guid);
        let Some(auctioneer) = self.bot_nearest_npc_with_flag(bot, npcflag::AUCTIONEER) else {
            return false;
        };
        let money_before = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) if player.money >= buyout => player.money,
            _ => return false,
        };
        super::block_on_in_place(super::auction_state::auction_place_bid(
            self, bot, auctioneer, auction_id, buyout,
        ));
        matches!(
            self.sim.map.get(bot),
            Some(Entity::Player(player)) if player.money < money_before
        )
    }

    fn bot_sell_grey_items(&mut self, guid: u64) -> u32 {
        let bot = ObjectGuid::from_raw(guid);
        let Some(vendor) = self.bot_nearest_npc_with_flag(bot, npcflag::VENDOR) else {
            return 0;
        };
        // Snapshot the grey, sellable item guids first so the sell loop doesn't alias the player
        // borrow (each sell mutates the bags). A grey stack the town-economy policy nominates for the
        // auction house (a whitelisted or trade-good grey) is held back — the classifier returns
        // `Vendor` for exactly the greys we should offload here.
        let grey: Vec<ObjectGuid> = {
            let whitelist = &self.sim.config.bot_economy.auction_post_whitelist;
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return 0;
            };
            player
                .items
                .iter()
                .filter(|item| {
                    if item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT
                    {
                        return false;
                    }
                    let info = self.sim.loot_state.store.item_info(item.entry);
                    if info.map_or(0, |i| i.quality) != 0 {
                        return false;
                    }
                    let facts = bot_item_facts(item, info);
                    crate::bot_economy::classify(&facts, whitelist)
                        == crate::bot_economy::Disposition::Vendor
                })
                .map(|item| item.guid)
                .collect()
        };
        let mut sold = 0;
        for item_guid in grey {
            self.sell_item(bot, vendor, item_guid, 0);
            sold += 1;
        }
        sold
    }

    fn bot_vendor_sell_junk(&mut self, guid: u64) -> u32 {
        let bot = ObjectGuid::from_raw(guid);
        let Some(vendor) = self.bot_nearest_npc_with_flag(bot, npcflag::VENDOR) else {
            return 0;
        };
        // Everything the shared policy routes to a vendor (grey junk + unwanted low green gear),
        // holding back the AH-worthy stacks. Snapshot guids first so the sell loop doesn't alias the
        // player borrow.
        let junk: Vec<ObjectGuid> = {
            let whitelist = &self.sim.config.bot_economy.auction_post_whitelist;
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return 0;
            };
            player
                .items
                .iter()
                .filter(|item| {
                    if item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT
                    {
                        return false;
                    }
                    let facts =
                        bot_item_facts(item, self.sim.loot_state.store.item_info(item.entry));
                    crate::bot_economy::classify(&facts, whitelist)
                        == crate::bot_economy::Disposition::Vendor
                })
                .map(|item| item.guid)
                .collect()
        };
        let mut sold = 0;
        for item_guid in junk {
            self.sell_item(bot, vendor, item_guid, 0);
            sold += 1;
        }
        sold
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_has_grey_items(&self, guid: u64) -> bool {
        self.sim.bot_has_grey_items(guid)
    }

    fn bot_buy_from_vendor(&mut self, guid: u64, item_id: u32, qty: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(vendor) = self.sim.bot_nearest_vendor_selling(bot, item_id) else {
            return false;
        };
        let count = u8::try_from(qty.clamp(1, u32::from(u8::MAX))).unwrap_or(1);
        self.buy_item(bot, vendor, item_id, count, None);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pending_guild_invite(&self, guid: u64) -> Option<u32> {
        self.sim.bot_pending_guild_invite(guid)
    }

    fn bot_accept_guild_invite(&mut self, guid: u64) -> bool {
        self.sim
            .script_services
            .world
            .guild(ObjectGuid::from_raw(guid), GuildRequest::Accept);
        true
    }

    fn bot_guild_invite(&mut self, guid: u64, name: &str) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Re-check the solicitation memory here, not only in the candidate scan: the parallel
        // decide phase reads a snapshot and queues `BotIntent::BotGuildInvite` optimistically, so
        // two bots deciding in the same batch both see an un-asked target and only the first one
        // through here should actually send. This is also the seam the `.bot guild invite` GM
        // command uses, which therefore honours the memory too.
        let Some((target, guild_id)) = self.sim.bot_guild_invite_target(bot, name) else {
            return false;
        };
        let now = self.sim.now_ms();
        let source = SolicitSource::Guild(guild_id);
        if !self
            .sim
            .bot_mirror
            .solicits
            .may_solicit(target, source, now)
        {
            return false;
        }
        let config = Arc::clone(&self.sim.config);
        self.sim
            .bot_mirror
            .solicits
            .note_solicited(target, source, now, &config.bot_social);
        self.sim.script_services.world.guild(
            bot,
            GuildRequest::Invite {
                target_name: name.to_owned(),
            },
        );
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn factory_guild_summary(&self, guild_id: u32) -> Option<(u8, u32, u32, String)> {
        self.sim.factory_guild_summary(guild_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn factory_guild_rank_name(&self, guild_id: u32, rank: u32) -> Option<String> {
        self.sim.factory_guild_rank_name(guild_id, rank)
    }

    fn factory_guild_add_member(&mut self, guid: u64, guild_id: u32, rank: u32) -> bool {
        block_on_in_place(self.sim.script_services.world.factory_guild_add_member(
            ObjectGuid::from_raw(guid),
            guild_id,
            rank,
        ))
    }

    fn bot_cross_continent_travel(
        &mut self,
        guid: u64,
        dest_map: u32,
    ) -> (u8, Option<(f32, f32, f32)>) {
        // The whole (state, dock) decision is a pure read of resident sim state (`cross_continent_prep`
        // + `cross_continent_finalize` on `MapData`), shared verbatim with the parallel decide worker
        // so an off-thread follower gets the SAME answer instead of the intent placeholder. Only the
        // two mutations stay here: nav tile-loading for the reachability pick, and `track_aboard`.
        let bot = ObjectGuid::from_raw(guid);
        let (bp, docks) = match self.sim.cross_continent_prep(guid, dest_map) {
            CrossStep::NoDock => return (0, None),
            CrossStep::Disembark => {
                self.track_aboard(bot, None);
                return (1, None);
            }
            CrossStep::Riding => return (2, None),
            CrossStep::Candidates { bp, docks } => (bp, docks),
        };

        // Prefer the nearest dock `find_path` can actually route to. A bot at Orgrimmar can reach
        // Eastern Kingdoms by the Org<->Undercity zeppelin OR the Grom'gol<->Org zeppelin; their tower
        // stop-nodes are ~equidistant, but the Grom'gol tower's base sits on a DISCONNECTED navmesh
        // island (`find_path` returns None) while the Undercity tower's base is connected. Picking the
        // geometrically nearest dock sends the bot at the unreachable tower — it walks nowhere and
        // idles forever. Fall back to nearest-by-distance only if none are reachable/resident yet.
        let reachable = docks.iter().find(|(_, d)| {
            self.nav.as_mut().is_some_and(|nav| {
                nav.ensure_loaded(d.0, d.1);
                nav.route_filtered(bp, *d, nav::PathFilter::PLAYERBOT)
                    .is_some_and(|route| route.complete)
            })
        });
        let Some(&(entry, dock)) = reachable.or_else(|| docks.first()) else {
            return (0, None);
        };

        match self.sim.cross_continent_finalize(bp, entry, dock) {
            CrossFinal::Board { aboard } => {
                self.track_aboard(bot, Some(aboard));
                (3, None)
            }
            CrossFinal::WalkTo { dock } => (4, Some(dock)),
        }
    }

    fn bot_repair_all_free(&mut self, guid: u64) -> usize {
        self.repair_all_free(ObjectGuid::from_raw(guid))
    }

    fn bot_repair_all(&mut self, guid: u64) -> bool {
        /// Repaired first, one by one, when the money will not cover everything: main hand, ranged,
        /// off hand, chest, legs, head, shoulders, hands, feet. upstream: greenbots
        /// `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonRepairNearby]` (1.6.20)
        const PRIORITY_SLOTS: [u8; 9] = [15, 17, 16, 4, 6, 0, 2, 9, 7];
        let bot = ObjectGuid::from_raw(guid);
        let Some(vendor) = self.bot_nearest_npc_with_flag(bot, npcflag::REPAIR) else {
            return false;
        };
        // Every repairer is a vendor too: sell the greys to it first, so the repair has that money
        // behind it. upstream: `[SilvermoonRepairNearby]` (1.8.24, "vend all greys before they
        // repair")
        let is_vendor = matches!(
            self.sim.map.get(vendor),
            Some(Entity::Creature(creature)) if creature.npc_flags & npcflag::VENDOR != 0
        );
        if is_vendor {
            let _ = self.bot_sell_grey_items(guid);
        }
        let damaged: Vec<ObjectGuid> = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => PRIORITY_SLOTS
                .iter()
                .filter_map(|&slot| {
                    player
                        .items
                        .iter()
                        .find(|item| {
                            item.bag == crate::inventory::BUILTIN_BAG
                                && item.slot == slot
                                && item.max_durability > 0
                                && item.durability < item.max_durability
                        })
                        .map(|item| item.guid)
                })
                .collect(),
            _ => Vec::new(),
        };
        for item in damaged {
            self.repair_items(bot, vendor, item);
        }
        // The zero (empty) item guid repairs every damaged equipped/backpack item.
        self.repair_items(bot, vendor, ObjectGuid::from_raw(0));
        true
    }

    fn bot_train_at(&mut self, guid: u64, trainer: u64, reserve: u32) -> u32 {
        super::trainer_ops::bot_train_at(
            self,
            ObjectGuid::from_raw(guid),
            ObjectGuid::from_raw(trainer),
            reserve,
        )
    }

    fn bot_sell_multiplier(&mut self, guid: u64) -> u32 {
        /// Re-roll the multiplier on a random 2h–48h TTL. upstream defaults: Min/Max
        /// `RandomBotsPriceChangeInterval` = 7200 / 172800 seconds.
        const MIN_TTL: i64 = 7200;
        const MAX_TTL: i64 = 172_800;
        /// The multiplier as a percent, `0.8..2.5`. upstream: `urand(80, 250)`.
        const MIN_PCT: u32 = 80;
        const MAX_PCT: u32 = 250;

        let bot_low = i64::from(ObjectGuid::from_raw(guid).counter());
        let now = now_unix();
        // A still-valid stored multiplier wins, so a bot's asking prices stay stable within the TTL.
        let stored: Option<i64> = block_on_in_place(async {
            sqlx::query_scalar::<_, i64>(
                "SELECT value FROM vanilla.ai_playerbot_random_bots \
                 WHERE owner = 0 AND bot = $1 AND event = 'sellmultiplier' \
                   AND (valid_in = 0 OR last_change_time + valid_in > $2)",
            )
            .bind(bot_low)
            .bind(now)
            .fetch_optional(&self.sim.pool)
            .await
            .unwrap_or(None)
        });
        if let Some(value) = stored {
            return u32::try_from(value)
                .unwrap_or(MIN_PCT)
                .clamp(MIN_PCT, MAX_PCT);
        }

        // None stored or expired: roll a fresh multiplier and persist it with a random TTL.
        let value = rand::rng().random_range(MIN_PCT..=MAX_PCT);
        let ttl = rand::rng().random_range(MIN_TTL..=MAX_TTL);
        let write = block_on_in_place(async {
            sqlx::query(
                "INSERT INTO vanilla.ai_playerbot_random_bots \
                     (owner, bot, event, value, last_change_time, valid_in) \
                 VALUES (0, $1, 'sellmultiplier', $2, $3, $4) \
                 ON CONFLICT (owner, bot, event) DO UPDATE SET \
                     value = EXCLUDED.value, \
                     last_change_time = EXCLUDED.last_change_time, \
                     valid_in = EXCLUDED.valid_in",
            )
            .bind(bot_low)
            .bind(i64::from(value))
            .bind(now)
            .bind(ttl)
            .execute(&self.sim.pool)
            .await
        });
        if let Err(err) = write {
            tracing::error!(?err, bot = guid, "persisting bot sell multiplier");
        }
        super::map_data_reads::sell_multiplier_cache::put(guid, value, now + ttl);
        value
    }

    fn bot_open_loot(&mut self, guid: u64, target: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let target = ObjectGuid::from_raw(target);
        loot_state::loot_corpse(self, bot, target);
        // The window is open iff loot_corpse recorded the bot as looting this target.
        self.sim.loot_state.looting.get(&bot).copied() == Some(target)
    }

    fn bot_take_all_loot(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(&corpse) = self.sim.loot_state.looting.get(&bot) else {
            return false;
        };
        tracing::debug!(
            target: "run_measure",
            map_id = self.sim.map_id,
            corpse = corpse.raw(),
            bot = guid,
            "a bot looted a corpse"
        );
        // Snapshot the slots this bot may actually take (its per-viewer view renders them `NORMAL` —
        // quest items it doesn't need, conditional items it doesn't satisfy, and not-its-turn group
        // items are skipped) so the store loop doesn't alias the loot borrow. upstream: looping
        // HandleAutostoreLootItemOpcode over the visible-and-takeable slots.
        let view = loot_state::loot_view(&self.sim, bot, corpse);
        let slots: Vec<u8> =
            self.sim
                .loot_state
                .loot
                .get(&corpse)
                .map_or_else(Vec::new, |corpse_loot| {
                    corpse_loot
                        .items
                        .iter()
                        .filter(|slot| !slot.looted)
                        .filter(|slot| {
                            view.as_ref().and_then(|view| view.slot_type(slot))
                                == Some(loot::slot_type::NORMAL)
                        })
                        .map(|slot| slot.slot)
                        .collect()
                });
        for slot in slots {
            loot_state::store_loot_item(self, bot, slot);
        }
        loot_state::take_loot_money(self, bot);
        loot_state::release_loot(self, bot, corpse);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_loot_slots(&self, guid: u64) -> Vec<(u8, u32, u32)> {
        self.sim.bot_loot_slots(guid)
    }

    fn bot_take_loot_slot(&mut self, guid: u64, slot: u8) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !self.sim.loot_state.looting.contains_key(&bot) {
            return false;
        }
        loot_state::store_loot_item(self, bot, slot);
        true
    }

    fn bot_finish_looting(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(&corpse) = self.sim.loot_state.looting.get(&bot) else {
            return false;
        };
        loot_state::take_loot_money(self, bot);
        loot_state::release_loot(self, bot, corpse);
        true
    }

    fn bot_emote(&mut self, guid: u64, emote: u32) -> bool {
        let Some(position) = self
            .sim
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)
        else {
            return false;
        };
        let (opcode, body) = wire::server::emote::emote(emote, guid);
        for observer in self.players_near_pos(&position) {
            self.send_raw(observer, opcode, body.clone());
        }
        true
    }

    fn bot_text_emote(&mut self, guid: u64, text_emote: u32) -> bool {
        // `EmotesText.dbc` is the gate the reference uses (`sEmotesTextStore.LookupEntry`), not a
        // hardcoded list: an id the table knows is a valid emote whatever a closed enum happens to
        // name. upstream: `WorldSession::HandleTextEmoteOpcode`.
        if self.sim.dbc.emote_text_anim(text_emote).is_none() {
            return false;
        }
        let bot = ObjectGuid::from_raw(guid);
        if !matches!(self.sim.map.get(bot), Some(Entity::Player(_))) {
            return false;
        }
        // emote arg 0: player_text_emote resolves the real animation from EmotesText.dbc itself.
        self.player_text_emote(bot, text_emote, 0, ObjectGuid::from_raw(0));
        true
    }

    fn bot_whisper(&mut self, guid: u64, target: u64, msg: &str) -> bool {
        if msg.is_empty() {
            return false;
        }
        let target = ObjectGuid::from_raw(target);
        // A player on this map is answered directly (the common reply-to-the-nearby-commander case);
        // one elsewhere — a master who went through a portal the bot could not — through the world
        // registry's online directory.
        if !matches!(self.sim.map.get(target), Some(Entity::Player(_))) {
            if !target.is_player() {
                return false;
            }
            // The cross-map relay is a playerbots-build registry command.
            #[cfg(feature = "playerbots")]
            {
                self.sim.script_services.world.bot_whisper(
                    ObjectGuid::from_raw(guid),
                    target,
                    msg.to_owned(),
                );
                return true;
            }
            #[cfg(not(feature = "playerbots"))]
            return false;
        }
        let (opcode, body) = chat_wire::ChatSpeaker::from_unit(
            wire::server::chat::CHAT_MSG_WHISPER,
            ObjectGuid::from_raw(guid),
        )
        .plain(msg);
        self.send_raw(target, opcode, body);
        true
    }

    /// Sends `msg` to `target` as an addon-channel line the client surfaces as `CHAT_MSG_ADDON`, so a
    /// UI listener (Mangosbot command reply, `RaidControl`, …) consumes it instead of printing it.
    ///
    /// Faithful to the reference addon-reply path: the body is prefixed with `"BOT\t"` and sent as a
    /// `CHAT_MSG_PARTY` line on `LANG_ADDON`, delivered to the single recipient. The client splits an
    /// addon message on the first tab into `arg1` = prefix (`"BOT"`) and `arg2` = payload; without the
    /// prefix `arg2` is empty and the addon parses nothing. A party-typed `LANG_ADDON` line (not a
    /// whisper-typed one) is what the 1.12 client reliably routes to `CHAT_MSG_ADDON`.
    /// upstream: `PlayerbotAI::TellPlayerNoFacing` `CHAT_MSG_ADDON` arm
    /// (`text = "BOT\t" + text; BuildChatPacket(CHAT_MSG_PARTY, …, LANG_ADDON, …); SendPacket(player)`).
    fn bot_whisper_addon(&mut self, guid: u64, target: u64, msg: &str) -> bool {
        if msg.is_empty() {
            return false;
        }
        let target = ObjectGuid::from_raw(target);
        if !matches!(self.sim.map.get(target), Some(Entity::Player(_))) {
            return false;
        }
        let (opcode, body) = chat_wire::ChatSpeaker::from_unit(
            wire::server::chat::CHAT_MSG_PARTY,
            ObjectGuid::from_raw(guid),
        )
        .line(
            wire::server::chat::LANG_ADDON,
            &format!("BOT\t{msg}"),
            chat_wire::CHAT_TAG_NONE,
        );
        self.send_raw(target, opcode, body);
        true
    }

    /// Broadcasts an addon message to the bot's party/raid on `LANG_ADDON`. The wire body is
    /// `"PREFIX\tBODY"`, exactly what the client's `SendAddonMessage()` builds, and it fans through
    /// the group registry to every member (raid distribution when the bot is in a raid). Used for
    /// inter-addon protocols like KLH Threat Meter. The on-group-chat plugin event is deliberately
    /// skipped — this is an addon-protocol frame, not human chat. upstream: `PlayerBots` KTM broadcast.
    fn bot_group_addon(&mut self, guid: u64, prefix: &str, msg: &str) -> bool {
        use crate::chat::LANG_ADDON;
        if prefix.is_empty() {
            return false;
        }
        let bot = ObjectGuid::from_raw(guid);
        let raid = self.group_is_raid(bot);
        let message = format!("{prefix}\t{msg}");
        self.sim.script_services.world.group(
            bot,
            GroupRequest::Chat {
                kind: if raid {
                    super::GroupChatKind::Raid
                } else {
                    super::GroupChatKind::Party
                },
                language: LANG_ADDON,
                message,
            },
        );
        true
    }

    /// Say `msg` in the bot's current-zone General channel. The bot is server-side and never sent a
    /// `CMSG_JOIN_CHANNEL`, so it (idempotently) joins `"General - <zone>"` before speaking; the name
    /// is built from the zone's `AreaTable` name so it matches the string a real client constructs.
    /// Returns whether a line was dispatched (`false` if the zone is unknown). upstream: `PlayerBots`
    /// `BroadcastHelper`'s `SayToGeneral` — the dominant channel for `SuggestWhatToDoAction`.
    fn bot_say_general(&mut self, guid: u64, msg: &str) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(zone) = self.sim.map.get(bot).map(|entity| entity.position().zone) else {
            return false;
        };
        self.leave_stale_zone_channels(bot, zone);
        let zone_name = self.sim.dbc.area_name(zone).unwrap_or_default();
        if zone_name.is_empty() {
            return false;
        }
        self.bot_say_channel(guid, &format!("General - {zone_name}"), msg)
    }

    /// Say `msg` in a named chat channel (`"World"`, `"LookingForGroup"`, …), joining it server-side
    /// first since bots never send `CMSG_JOIN_CHANNEL`. Join is idempotent, so re-joining each
    /// broadcast is harmless. Returns whether a line was dispatched. upstream: `SayToWorld`/`SayToLFG`
    /// (the reference posts to a channel the bot already belongs to; we join on demand).
    fn bot_say_channel(&mut self, guid: u64, channel: &str, msg: &str) -> bool {
        if msg.is_empty() || channel.is_empty() {
            return false;
        }
        let bot = ObjectGuid::from_raw(guid);
        let speaker_rank = match self.sim.map.get(bot) {
            Some(Entity::Player(speaker)) => speaker.honor.rank(),
            _ => crate::honor::HonorRankInfo::default(),
        };
        self.sim.script_services.world.channel(
            bot,
            ChannelRequest::Join {
                name: channel.to_owned(),
                password: String::new(),
            },
        );
        self.sim.script_services.world.channel(
            bot,
            ChannelRequest::Say {
                name: channel.to_owned(),
                language: 0,
                message: msg.to_owned(),
                speaker_rank,
            },
        );
        true
    }

    /// Say `msg` in the bot's current city Trade channel (`"Trade - <zone>"`), joining it server-side
    /// first. Returns whether a line was dispatched. upstream: `SayToTrade`.
    fn bot_say_trade(&mut self, guid: u64, msg: &str) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(zone) = self.sim.map.get(bot).map(|entity| entity.position().zone) else {
            return false;
        };
        self.leave_stale_zone_channels(bot, zone);
        let zone_name = self.sim.dbc.area_name(zone).unwrap_or_default();
        if zone_name.is_empty() {
            return false;
        }
        self.bot_say_channel(guid, &format!("Trade - {zone_name}"), msg)
    }

    /// Whether the bot is in a capital city (its zone's `AreaTable` flags carry `AREA_FLAG_CAPITAL`).
    /// Gates the city-only `SAY_CITY`/`YELL_CITY`/Trade broadcast channels. upstream:
    /// `PlayerbotAI::HasStrategy`-adjacent `current_area->flags & AREA_FLAG_CAPITAL` checks.
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_in_capital(&self, guid: u64) -> bool {
        self.sim.bot_in_capital(guid)
    }

    /// `/yell` `msg` from the bot (local, like [`Self::unit_say`] but the yell opcode/range).
    /// upstream: `BroadcastHelper`'s `TO_YELL` / `SayToYell`.
    fn bot_yell(&mut self, guid: u64, msg: &str) -> bool {
        if msg.is_empty() {
            return false;
        }
        self.player_chat(ObjectGuid::from_raw(guid), ChatKind::Yell, 0, msg);
        true
    }

    /// Say `msg` in the bot's guild chat, or `false` when the bot has no guild. upstream:
    /// `BroadcastHelper`'s `TO_GUILD` / `SayToGuild`.
    fn bot_guild_say(&mut self, guid: u64, msg: &str) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if msg.is_empty() || self.bot_guild_names(guid).is_none() {
            return false;
        }
        self.sim.script_services.world.guild(
            bot,
            GuildRequest::Chat {
                officer: false,
                language: 0,
                message: msg.to_owned(),
            },
        );
        true
    }

    fn bot_greet_nearby_player(&mut self, guid: u64, line: &str) -> bool {
        /// upstream: SharedDefines.h `TEXTEMOTE_HELLO`.
        const TEXTEMOTE_HELLO: u32 = 55;
        let bot = ObjectGuid::from_raw(guid);
        // Greet only a REAL human — never another bot. Bots are `Player` entities too, so greeting
        // "any player near" made every bot in a crowd of bots say "Hello there!" on its 20s timer —
        // the endless greeting spam that betrays a whole zone as fake. With a human-only check a
        // field of bots with no player present stays quiet, and a bot greets an actual arriving
        // human once. upstream: PlayerBots greets players, and bots are not counted as greetable players.
        let near_humans: Vec<ObjectGuid> = self
            .players_near(bot)
            .into_iter()
            .filter(|&g| {
                matches!(
                    self.sim.map.get(g),
                    Some(Entity::Player(p)) if !p.is_bot && !p.gm_chat
                ) && !self.sim.gm.mode.contains(&g)
            })
            .collect();
        if near_humans.is_empty() {
            // No human in range — forget prior greetings so a human who comes back is greeted afresh.
            self.sim.bot_mirror.greeted.remove(&bot);
            return false;
        }
        // Greet at most ONE human that this bot hasn't already greeted while they stayed nearby. A
        // lingering player is greeted once, then the bot goes quiet (it reads as AFK/busy) instead of
        // saying "Hello there!" every 20s. Prune the greeted set to who is still here so a re-arrival
        // greets again.
        let greeted = self.sim.bot_mirror.greeted.entry(bot).or_default();
        greeted.retain(|g| near_humans.contains(g));
        let Some(&fresh) = near_humans.iter().find(|g| !greeted.contains(g)) else {
            return false;
        };
        greeted.insert(fresh);
        // upstream `GreetAction::Execute`: face the newcomer, then `/hello` at them (the emote is
        // aimed at the human, so their client reads "<bot> greets you").
        if let (Some(me), Some(them)) = (
            self.sim.map.get(bot).map(Entity::position),
            self.sim.map.get(fresh).map(Entity::position),
        ) {
            self.bot_set_facing(guid, (them.y - me.y).atan2(them.x - me.x));
        }
        self.player_text_emote(bot, TEXTEMOTE_HELLO, 0, fresh);
        if !line.is_empty() {
            self.player_chat(bot, ChatKind::Say, 0, line);
        }
        true
    }

    fn bot_set_stand_state(&mut self, guid: u64, state: u8) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !matches!(self.sim.map.get(bot), Some(Entity::Player(_))) {
            return false;
        }
        // Not an acknowledgement: the bot has no client that animated it locally, so everyone —
        // the bot's own (absent) client included — is told.
        self.set_stand_state(bot, state, false);
        true
    }

    fn bot_group_accept_invite(&mut self, guid: u64) -> bool {
        // Pure message-passing: the world actor's Accept handler no-ops when this bot holds no
        // pending invite, so this stays cheap even though the brain polls it every tick. The raid-bind
        // reset that upstream's `AcceptInvitationAction` does is split out to
        // `bot_clear_raid_binds_on_group_join`, fired ONCE on an actual join — doing its DB write here
        // every tick stalled the map thread (a blocking DB roundtrip per bot per tick).
        let bot = ObjectGuid::from_raw(guid);
        self.sim
            .script_services
            .world
            .group(bot, GroupRequest::Accept);
        true
    }

    fn bot_clear_raid_binds_on_group_join(&mut self, guid: u64) {
        // Drop saved raid binds that aren't on the bot's current map, so it adopts the new group's
        // lock. upstream: `AcceptInvitationAction` → `ResetRaidsAction`.
        let bot = ObjectGuid::from_raw(guid);
        let (pool, map_id) = (self.sim.pool.clone(), self.sim.map_id);
        if let Err(err) = block_on_in_place(entities::clear_raid_binds_except_map(
            &pool,
            bot.counter(),
            map_id,
        )) {
            tracing::error!(?err, guid, "resetting raid binds on group-join");
        }
    }

    fn bot_group_invite(&mut self, guid: u64, target: u64) -> bool {
        let Some(Entity::Player(target_player)) = self.sim.map.get(ObjectGuid::from_raw(target))
        else {
            return false;
        };
        let target_name = target_player.name.clone();
        self.sim.script_services.world.group(
            ObjectGuid::from_raw(guid),
            GroupRequest::Invite { target_name },
        );
        true
    }

    fn bot_group_leave(&mut self, guid: u64) -> bool {
        self.sim
            .script_services
            .world
            .group(ObjectGuid::from_raw(guid), GroupRequest::Leave);
        true
    }

    fn bot_group_set_leader(&mut self, guid: u64, target: u64) -> bool {
        self.sim.script_services.world.group(
            ObjectGuid::from_raw(guid),
            GroupRequest::SetLeader {
                target: ObjectGuid::from_raw(target),
            },
        );
        true
    }

    fn bot_group_accept_ready_check(&mut self, guid: u64) -> bool {
        // answer Some(1) = ready. upstream: the member-response branch of MSG_RAID_READY_CHECK.
        self.sim.script_services.world.group(
            ObjectGuid::from_raw(guid),
            GroupRequest::ReadyCheck { answer: Some(1) },
        );
        true
    }

    fn bot_group_start_ready_check(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !self.sim.loot_state.group.contains_key(&bot) {
            return false;
        }
        // The world loop refuses it unless the bot leads or assists the group.
        // upstream: HandleRaidReadyCheckOpcode's `IsLeader || IsAssistant` request gate.
        self.sim
            .script_services
            .world
            .group(bot, GroupRequest::ReadyCheck { answer: None });
        true
    }

    fn bot_group_say(&mut self, guid: u64, msg: &str, warning: bool) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(group) = self.sim.loot_state.group.get(&bot) else {
            return false;
        };
        if msg.is_empty() {
            return false;
        }
        // A raid warning is the raid leader's (or an assistant's) — the map knows the leader, so a
        // bot that leads its raid warns and any other raid member speaks in raid chat. A party's
        // raid warning is refused under the default `Chat.RestrictedRaidWarnings`, so a party gets
        // the party line. upstream: `HandleMessagechatOpcode` `CHAT_MSG_RAID_WARNING` (:512-529).
        let kind = match (group.is_raid, warning && group.leader == bot) {
            (true, true) => super::GroupChatKind::RaidWarning,
            (true, false) => super::GroupChatKind::Raid,
            (false, _) => super::GroupChatKind::Party,
        };
        self.sim.script_services.world.group(
            bot,
            GroupRequest::Chat {
                kind,
                language: 0,
                message: msg.to_owned(),
            },
        );
        true
    }

    /// A bot's mark is the server's own `Group::SetTargetIcon` (upstream playerbot calls it
    /// directly), so it is not refused for a bot that neither leads nor assists the group.
    /// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/RtiAction.cpp
    /// `MarkRtiAction::Execute`.
    fn bot_group_set_raid_target(&mut self, guid: u64, target: u64, icon: u8) -> bool {
        self.sim.script_services.world.group(
            ObjectGuid::from_raw(guid),
            GroupRequest::ServerRaidTarget {
                index: icon,
                target: ObjectGuid::from_raw(target),
            },
        );
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_is_alive(&self, guid: u64) -> bool {
        self.sim.bot_pet_is_alive(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_handle(&self, guid: u64) -> u64 {
        self.sim.bot_pet_handle(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_health_pct(&self, guid: u64) -> u8 {
        self.sim.bot_pet_health_pct(guid)
    }

    fn bot_pet_attack(&mut self, guid: u64, target: u64) -> bool {
        let Some(pet) = self
            .sim
            .controlled
            .active_pet_of(ObjectGuid::from_raw(guid))
        else {
            return false;
        };
        let target = ObjectGuid::from_raw(target);
        if self.sim.map.get(target).is_none() {
            return false;
        }
        self.begin_attack(pet, target, Instant::now());
        true
    }

    fn bot_pet_cast_spell(&mut self, guid: u64, spell_id: u32, target: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(pet) = self.sim.controlled.active_pet_of(bot) else {
            return false;
        };
        // The handler runs `HandlePetCastSpellOpcode`'s whole ladder: the pet is alive, the spell
        // exists, its cooldowns/lockout are clear, and the pet knows it and it is not passive. The
        // answer is the decide view's: whether those gates would let the cast through.
        let ready = self.sim.bot_pet_cast_ready(guid, spell_id, Instant::now());
        super::pet_ops::pet_cast_spell(self, bot, pet, spell_id, ObjectGuid::from_raw(target));
        ready
    }

    fn bot_revive_pet(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if self.sim.controlled.active_pet_of(bot).is_none() {
            return false;
        }
        // Revive to full; a live pet is a no-op in the handler.
        self.revive_pet(bot, 100);
        true
    }

    fn bot_summon_to_player(&mut self, guid: u64, requester: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let requester_guid = ObjectGuid::from_raw(requester);
        let config = self.sim.bot_travel.config;
        // A GM's summon (or any summon, with `NonGmFreeSummon`) is a plain teleport; everyone else
        // needs a reason the bot could have got there anyway. upstream: `SummonAction::Execute`
        // (`GetSecurity() > SEC_PLAYER || sPlayerbotAIConfig.nonGmFreeSummon`).
        let free = config.non_gm_free_summon
            || matches!(self.sim.map.get(requester_guid), Some(Entity::Player(p)) if p.gm_level > 0);
        let Some(requester_at) = self.sim.map.get(requester_guid).map(Entity::position) else {
            // The requester is on another map task, so this task cannot read their position — or
            // what stands around them. Route through the world registry, which drives the same
            // cross-map transfer `.appear` uses: the requester's own task supplies their exact
            // position and copy (and, for a non-GM without the free-summon knob, checks for a meeting
            // stone or innkeeper beside them), then the bot's task far-teleports it in (completed for
            // the bot by its session sink re-logging it on the destination map). upstream: PlayerBots
            // `SummonAction` teleports across maps in one process.
            let inn_ok = config.summon_at_innkeepers && self.sim.bot_hearth_ready(bot);
            // A bot on a flight is called down only by a free summon; otherwise it cannot be.
            // upstream: `SummonAction::Execute` (`if (bot->IsTaxiFlying()) return false;` after the
            // free-summon arm) and `SummonAction::Teleport` (`TaxiFlightInterrupt()` first).
            if self.sim.transport.taxi_flights.contains_key(&bot) {
                if !free {
                    return false;
                }
                self.land_taxi(bot);
            }
            if self
                .sim
                .map
                .get(bot)
                .is_some_and(|entity| !entity.is_alive())
            {
                self.revive_player(bot, true);
            }
            self.sim.script_services.world.summon_bot_to_player(
                bot,
                self.sim.map_id,
                self.sim.instance_id,
                requester_guid,
                (!config.non_gm_free_summon).then_some(inn_ok),
            );
            return true;
        };
        if !free {
            let bot_at = self.sim.map.get(bot).map(Entity::position);
            // A requester the bot cannot walk to but can see — over a chasm, up a tower — is a
            // short hop it may take. upstream: `!canPathTo(requester) && GetDistance < sightDistance`.
            let stranded = bot_at.is_some_and(|at| {
                horizontal_distance(&at, &requester_at) < config.sight_distance
                    && !super::bot_can_path(
                        crate::bot_host::MapAccess::los_view(self),
                        &self.sim,
                        bot,
                        (at.x, at.y, at.z),
                        (requester_at.x, requester_at.y, requester_at.z),
                    )
            });
            if !stranded {
                // A bot on a flight cannot be called down. upstream: `if (bot->IsTaxiFlying()) return false;`
                if self.sim.transport.taxi_flights.contains_key(&bot) {
                    return false;
                }
                let inn_ok = config.summon_at_innkeepers && self.sim.bot_hearth_ready(bot);
                let (stone, inn) = self.summon_aids_near(requester_guid, config.sight_distance);
                if !(stone || (inn && inn_ok)) {
                    // Nothing at the requester's end: the bot calls the requester to ITS side when it
                    // stands by a stone (or an inn). upstream: the second `SummonUsingGos(requester,
                    // bot, requester) || SummonUsingNpcs(...)` pair → "Welcome!".
                    let (stone_here, inn_here) = self.summon_aids_near(bot, config.sight_distance);
                    let requester_inn_ok =
                        config.summon_at_innkeepers && self.sim.bot_hearth_ready(requester_guid);
                    if let Some(at) = bot_at
                        && (stone_here || (inn_here && requester_inn_ok))
                    {
                        self.teleport_player(requester_guid, at);
                        crate::bot_host::MapAccess::bot_whisper(self, guid, requester, "Welcome!");
                        return true;
                    }
                    for line in summon_refusal_lines(config.summon_at_innkeepers, inn_ok) {
                        crate::bot_host::MapAccess::bot_whisper(self, guid, requester, line);
                    }
                    return false;
                }
                crate::bot_host::MapAccess::bot_whisper(self, guid, requester, "Hello!");
            }
        }
        // Revive a dead or ghost bot in place (full vitals) BEFORE teleporting, so the master gets a
        // live follower at their side — not a corpse/ghost gliding over (`teleport_player` would
        // otherwise just slide the dead body to the destination). `revive_player` clears the corpse +
        // ghost flag and restores vitals; it is a no-op on a living bot. upstream: PlayerBots
        // `SummonAction::Teleport` resurrects before teleporting.
        if self
            .sim
            .map
            .get(bot)
            .is_some_and(|entity| !entity.is_alive())
        {
            self.revive_player(bot, true);
        }
        // A flight in progress is interrupted before the teleport: the bot lands at its master
        // instead of flying on from there — and a flight resumed at login (the bot logged out in the
        // air) would otherwise carry it off again the moment it arrived. upstream:
        // `SummonAction::Teleport` → `player->TaxiFlightInterrupt()`.
        if self.sim.transport.taxi_flights.contains_key(&bot) {
            self.land_taxi(bot);
        }
        self.teleport_player(bot, requester_at);
        true
    }

    fn bot_feed_pet(&mut self, guid: u64) -> bool {
        /// The hunter's Feed Pet spell, whose `SPELL_EFFECT_FEED_PET` this shortcut stands in for.
        const FEED_PET_SPELL: u32 = 6991;
        let owner = ObjectGuid::from_raw(guid);
        // Only hunter beasts carry a happiness meter; a warlock minion never needs feeding.
        let Some(pet) = self.sim.controlled.active_pet_of(owner) else {
            return false;
        };
        if !self
            .sim
            .controlled
            .get(pet)
            .is_some_and(|c| matches!(c.aspect, pets::Aspect::HunterPet(_)))
        {
            return false;
        }
        // Consume a diet-matching food from the bags when the bot is carrying one — the real feed
        // path, which also grants its happiness benefit. PlayerBots' FeedPetAction is a pure cheat that
        // needs no food, so feeding proceeds even when no diet food is found.
        let food_mask = self.sim.dbc.pet_food_mask(self.bot_pet_family(guid));
        let food_guid = match self.sim.map.get(owner) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .filter(|item| {
                    !(item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT)
                })
                .find(|item| {
                    self.sim
                        .loot_state
                        .store
                        .item_info(item.entry)
                        .is_some_and(|info| {
                            info.food_type != 0
                                && pets::have_in_diet(food_mask, u32::from(info.food_type))
                        })
                })
                .map(|item| item.guid),
            _ => None,
        };
        if let Some(food_guid) = food_guid {
            // The bot shortcut runs the effect without a cast, so it names the spell the client
            // would have cast — Feed Pet — for the combat-log line the effect emits.
            self.feed_pet(owner, Some(food_guid), FEED_PET_SPELL);
        }
        // Top the pet up to Happy regardless — PlayerBots FeedPetAction sets POWER_HAPPINESS to full
        // instantly. When the food alone already maxed it (or it was already Happy) there is
        // nothing more to do; otherwise raise it and announce the new value.
        let topped = self
            .sim
            .controlled
            .get_mut(pet)
            .and_then(|state| match &mut state.aspect {
                pets::Aspect::HunterPet(hunter) if hunter.happiness < pets::MAX_HAPPINESS => {
                    hunter.happiness = pets::MAX_HAPPINESS;
                    Some(pets::MAX_HAPPINESS)
                }
                _ => None,
            });
        if let Some(happiness) = topped {
            self.broadcast_pet_happiness(pet, happiness);
        }
        true
    }

    fn bot_share_quest(&mut self, guid: u64, quest_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let holds = matches!(self.sim.map.get(bot), Some(Entity::Player(player))
            if player.quest_slot(quest_id).is_some());
        if !holds {
            return false;
        }
        self.push_quest_to_party(bot, quest_id);
        true
    }

    fn bot_release_spirit(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Only release a FRESH corpse — dead but not yet a ghost. An already-released ghost
        // (`is_dead()` is true for it) must return false so the death subtree falls through to the
        // corpse run / spirit healer instead of re-repopping to the graveyard every tick.
        if !matches!(self.sim.map.get(bot), Some(Entity::Player(player)) if player.is_dead() && !player.is_ghost())
        {
            return false;
        }
        // `repop` resolves the nearest graveyard (an async DB lookup); run it synchronously in-tick,
        // the same way the factory drives its async writes.
        block_on_in_place(resurrect_ops::repop(self, bot));
        true
    }

    fn bot_ghost_hearth(&mut self, guid: u64) -> bool {
        /// The Hearthstone and the spell it casts.
        const HEARTHSTONE: u32 = 6948;
        const HEARTHSTONE_SPELL: u32 = 8690;
        let bot = ObjectGuid::from_raw(guid);
        let home = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) if player.is_ghost() => player.home,
            _ => return false,
        };
        if self.sim.bot_item_count_in_bags(guid, HEARTHSTONE) == 0
            || !self.spell_off_cooldown(bot, HEARTHSTONE_SPELL)
        {
            return false;
        }
        let Some(spell) = self.sim.spell_store.get(HEARTHSTONE_SPELL).cloned() else {
            return false;
        };
        self.start_cast_cooldowns(bot, HEARTHSTONE_SPELL, &spell, None, Instant::now());
        // Forget the graveyard it was released at, so its spirit-healer revive resolves the
        // graveyard nearest home instead of walking it back to the one among the mobs.
        self.sim.bot_mirror.graveyards.remove(&bot);
        self.bot_teleport(guid, home.map, home.x, home.y, home.z)
    }

    fn bot_reclaim_corpse(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        resurrect_ops::reclaim_corpse(self, bot);
        matches!(self.sim.map.get(bot), Some(Entity::Player(player)) if !player.is_dead())
    }

    fn bot_accept_resurrect(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(caster) = self
            .sim
            .resurrect_requests
            .get(&bot)
            .map(|request| request.caster)
        else {
            return false;
        };
        resurrect_ops::resurrect_response(self, bot, caster, true);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_corpse_position(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.sim.bot_corpse_position(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_graveyard_position(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.sim.bot_graveyard_position(guid)
    }

    fn bot_resurrect_full(&mut self, guid: u64) {
        // Full-vitals revive (vs `gm_revive`'s half) — the factory's `ResurrectPlayer(1.0)`. A no-op
        // on a living bot: `revive_player` only rewrites vitals/flags, harmless when already alive.
        self.revive_player(ObjectGuid::from_raw(guid), true);
    }

    fn bot_combat_stop(&mut self, guid: u64) {
        self.combat_stop(ObjectGuid::from_raw(guid));
    }

    fn bot_set_player_flag(&mut self, guid: u64, flag: u32, set: bool) {
        let bot = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get_mut(bot) else {
            return;
        };
        if set {
            player.player_flags |= flag;
        } else {
            player.player_flags &= !flag;
        }
        let flags = player.player_flags;
        self.broadcast_player_flags(bot, flags);
    }

    fn bot_equip_item(&mut self, guid: u64, item_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some((bag, slot)) = self.bot_bag_item_pos(bot, item_id) else {
            return false;
        };
        self.auto_equip_item(bot, bag, slot);
        true
    }

    fn bot_unequip_item(&mut self, guid: u64, item_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Find the *worn* copy (an equipment slot), not a spare in the bags.
        let equip_slot = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .find(|item| {
                    item.entry == item_id
                        && item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT
                })
                .map(|item| item.slot),
            _ => None,
        };
        let Some(equip_slot) = equip_slot else {
            return false;
        };
        let Some(free) = self.first_free_slot(bot) else {
            return false;
        };
        self.move_item(bot, (inventory::BUILTIN_BAG, equip_slot), free);
        true
    }

    fn bot_destroy_item(&mut self, guid: u64, item_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some((bag, slot)) = self.bot_bag_item_pos(bot, item_id) else {
            return false;
        };
        // amount 0 destroys the whole stack.
        self.destroy_item(bot, bag, slot, 0);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_weapon_enchanted(&self, guid: u64, slot: u8) -> bool {
        self.sim.bot_weapon_enchanted(guid, slot)
    }

    fn bot_bank_deposit_item(&mut self, guid: u64, item_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if self
            .bot_nearest_npc_with_flag(bot, npcflag::BANKER)
            .is_none()
        {
            return false;
        }
        let Some((bag, slot)) = self.bot_bag_item_pos(bot, item_id) else {
            return false;
        };
        self.auto_bank_item(bot, bag, slot);
        true
    }

    fn bot_bank_withdraw_item(&mut self, guid: u64, item_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if self
            .bot_nearest_npc_with_flag(bot, npcflag::BANKER)
            .is_none()
        {
            return false;
        }
        let bank_pos = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .find(|item| item.entry == item_id && is_bank_slot(item.bag, item.slot))
                .map(|item| (item.bag, item.slot)),
            _ => None,
        };
        let Some((bag, slot)) = bank_pos else {
            return false;
        };
        self.auto_store_bank_item(bot, bag, slot);
        true
    }

    fn bot_mail_take_all(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if self.bot_nearest_mailbox(bot).is_none() {
            return false;
        }
        block_on_in_place(self.bot_collect_mail(bot, None))
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_nearest_mailbox_in_range(&self, guid: u64, range: f32) -> u64 {
        self.sim.bot_nearest_mailbox_in_range(guid, range)
    }

    fn bot_mail_return_to_sender(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        block_on_in_place(self.bot_return_player_mail(bot))
    }

    fn bot_mail_take_index(&mut self, guid: u64, mail_index: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if self.bot_nearest_mailbox(bot).is_none() {
            return false;
        }
        block_on_in_place(self.bot_collect_mail(bot, Some(mail_index)))
    }

    fn bot_send_mail_item(&mut self, guid: u64, receiver: u64, item_id: u32, money: u32) -> bool {
        // The mail *write* is now fire-and-forget (see `send_mail`), but `bot_send_mail` still has an
        // unavoidable DB await: resolving the recipient's name (and `send_mail`'s own recipient
        // lookup) is a cross-map read of the characters DB when the recipient is offline. Only the
        // write was de-blocked; this residual `block_on_in_place` covers that name read.
        block_on_in_place(self.bot_send_mail(guid, receiver, item_id, money))
    }

    fn bot_accept_duel(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // A request the bot can still accept: a duel exists and hasn't started. `duel_accepted`
        // re-checks that the bot is the challenged opponent.
        let pending = self
            .duel_of(bot)
            .and_then(|key| self.sim.interactions.duels.get(&key))
            .is_some_and(|duel| !duel.started);
        duel_ops::duel_accepted(self, bot);
        pending
    }

    fn bot_decline_duel(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let had = self.duel_of(bot).is_some();
        duel_ops::duel_cancelled(self, bot);
        had
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_duel_state(&self, guid: u64) -> u8 {
        self.sim.bot_duel_state(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_duel_opponent(&self, guid: u64) -> u64 {
        self.sim.bot_duel_opponent(guid)
    }

    fn bot_accept_trade(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !self.sim.interactions.trades.contains_key(&bot) {
            return false;
        }
        trade_ops::accept_trade(self, bot);
        true
    }

    fn bot_trade_add_item(&mut self, guid: u64, item_id: u32, count: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !self.sim.interactions.trades.contains_key(&bot) {
            return false;
        }
        // PlayerBots trades up to `count` whole stacks of the item — each into its own trade slot — not one
        // stack regardless of the request (the parser passes `0` when no count was typed, ⇒ 1).
        // upstream: `TradeAction::Execute`'s `++traded >= count` loop. Gather the bot's bag stacks of
        // the item (equipped slots excluded) up front so the placement loop can borrow `self` mutably.
        let wanted = count.max(1);
        let positions: Vec<(u8, u8)> = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .filter(|item| {
                    item.entry == item_id
                        && !(item.bag == inventory::BUILTIN_BAG
                            && item.slot <= inventory::LAST_EQUIPMENT_SLOT)
                })
                .map(|item| (item.bag, item.slot))
                .collect(),
            _ => return false,
        };
        let mut added = 0u32;
        for (bag, slot) in positions {
            if added >= wanted {
                break;
            }
            // The next free tradeable slot (0..6); stop once the window is full.
            let Some(free_slot) = self
                .sim
                .interactions
                .trades
                .get(&bot)
                .and_then(|trade_data| {
                    trade_data
                        .items
                        .iter()
                        .take(trade::TRADE_SLOT_TRADED_COUNT)
                        .position(Option::is_none)
                        .and_then(|index| u8::try_from(index).ok())
                })
            else {
                break;
            };
            trade_ops::set_trade_item(self, bot, free_slot, bag, slot);
            // Count the stack only if it actually landed — `set_trade_item` rejects an untradeable
            // (soulbound) item, leaving the slot free for the next stack. upstream: `++traded` only
            // when `TradeItem` succeeds.
            if self
                .sim
                .interactions
                .trades
                .get(&bot)
                .and_then(|trade_data| trade_data.items.get(usize::from(free_slot)))
                .is_some_and(Option::is_some)
            {
                added += 1;
            }
        }
        added > 0
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_in_battleground(&self) -> bool {
        self.sim.bot_in_battleground()
    }

    fn bot_summon_marker_creature(
        &mut self,
        guid: u64,
        entry: u32,
        x: f32,
        y: f32,
        z: f32,
        o: f32,
        despawn_ms: u32,
        _scale: f32,
    ) {
        // The marker inherits its map/zone from the bot's current position. `_scale` is not applied:
        // a summon's model scale is fixed by the creature template, and overriding it would mean
        // threading a scale field through the off-task `load_summon_template` path and its ~11
        // `SummonScaling` call sites — not worth it for a debug marker, which the template already
        // sizes.
        let Some(origin) = self
            .sim
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)
        else {
            return;
        };
        let position = Position {
            map: origin.map,
            zone: origin.zone,
            x,
            y,
            z,
            orientation: o,
        };
        // A debug marker is on a plain wall clock: it is never fought and never killed, so the
        // `.gm npc tempspawn`-flavoured `TEMPSPAWN_TIMED_DESPAWN` is the regime it wants.
        self.temp_summon_creature(
            entry,
            position,
            ObjectGuid::from_raw(guid),
            TempSpawn::timed(despawn_ms),
            None,
            None,
            None,
            None,
            entities::SummonScaling::default(),
        );
    }

    fn bot_jump(&mut self, guid: u64) -> bool {
        /// `MOVEFLAG_JUMPING`. upstream: `MovementFlags`.
        const JUMPING: u32 = 0x0000_2000;
        use wire::opcodes::MSG_MOVE_JUMP;
        /// The reference's jump-up velocity. upstream: the ~7.95 `Player` jump speed.
        const JUMP_Z_SPEED: f32 = 7.955;
        let bot = ObjectGuid::from_raw(guid);
        let Some(pos) = self.sim.map.get(bot).map(Entity::position) else {
            return false;
        };
        // An in-place hop relayed to onlookers — the visible "unstick" a stuck client would make
        // (a server-pathed bot does not physically stick, so this is the matching cosmetic).
        let info = wire::MovementInfo {
            flags: JUMPING,
            position: wire::Vector3d {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            },
            orientation: pos.orientation,
            jump: Some(wire::JumpInfo {
                zspeed: JUMP_Z_SPEED,
                cos_angle: 1.0,
                sin_angle: 0.0,
                xy_speed: 0.0,
            }),
            ..wire::MovementInfo::default()
        };
        let mut movement_bytes = Vec::new();
        info.write(&mut movement_bytes);
        let body = wire::movement_relay_body(bot.raw(), &movement_bytes);
        for observer in self.players_near(bot) {
            self.send_raw(observer, MSG_MOVE_JUMP, body.clone());
        }
        true
    }

    fn bot_mount_special_anim(&mut self, guid: u64) -> bool {
        // upstream HandleMountSpecialAnimOpcode: SMSG_MOUNTSPECIAL_ANIM{guid} to the set, not self
        // (`SendMessageToSet(data, false)`); `players_near` already excludes the bot.
        let bot = ObjectGuid::from_raw(guid);
        let (opcode, body) = wire::server::emote::mount_special_anim(guid);
        for observer in self.players_near(bot) {
            self.send_raw(observer, opcode, body.clone());
        }
        true
    }

    fn bot_pending_summoner(&self, guid: u64) -> Option<(u64, bool)> {
        self.sim.bot_pending_summoner(guid)
    }

    fn bot_accept_summon(&mut self, guid: u64) -> bool {
        // The bot agrees to whatever offer it currently holds, naming that offer's summoner.
        let target = ObjectGuid::from_raw(guid);
        let Some(summoner) = self.sim.summons.pending.get(&target).map(|p| p.summoner) else {
            return false;
        };
        self.respond_to_summon(target, summoner, true)
    }

    fn bot_buy_quest_items(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(vendor) = self.bot_nearest_npc_with_flag(bot, npcflag::VENDOR) else {
            return false;
        };
        // The still-needed quest objective items this vendor stocks, as `(item, quantity)`.
        let to_buy: Vec<(u32, u32)> = {
            let Some(Entity::Creature(creature)) = self.sim.map.get(vendor) else {
                return false;
            };
            let stock: HashSet<u32> = self
                .sim
                .npc_store
                .vendor_items(creature.entry, creature.vendor_template)
                .into_iter()
                .map(|row| row.item)
                .collect();
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return false;
            };
            let mut needs = Vec::new();
            for slot in &player.quest_log {
                let Some(quest) = self.sim.quest_store.get(slot.quest) else {
                    continue;
                };
                for (&item, &count) in quest.req_item.iter().zip(quest.req_item_count.iter()) {
                    if item == 0 || count == 0 || !stock.contains(&item) {
                        continue;
                    }
                    let have = player.count_item(item);
                    if have < count {
                        needs.push((item, count - have));
                    }
                }
            }
            needs
        };
        if to_buy.is_empty() {
            return false;
        }
        let mut bought = false;
        for (item, quantity) in to_buy {
            // The buy path re-finds the same nearest vendor and charges the bot.
            bought |= self.bot_buy_from_vendor(guid, item, quantity);
        }
        bought
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_nearest_bg_objective(&self, guid: u64, range: f32) -> Option<(u64, f32, f32, f32)> {
        self.sim.bot_nearest_bg_objective(guid, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_bg_valid_nodes(&self, guid: u64, role: u8) -> Vec<(u32, f32, f32, f32)> {
        self.sim.bot_bg_valid_nodes(guid, role)
    }

    /// Kept on `MapState` (not moved to `MapData`): `Bg::av_endgame_target` reads AV objective
    /// state through `&MapState`. The parallel decide path defers this read (re-resolved on apply).
    fn bot_av_endgame_target(&self, guid: u64, role: u8) -> Option<(f32, f32, f32)> {
        let bot = ObjectGuid::from_raw(guid);
        let MapKind::Battleground(bg) = &self.sim.kind else {
            return None;
        };
        bg.av_endgame_target(self, bot, role)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_wsg_flag_carrier_target(&self, guid: u64, supporter: bool) -> Option<(f32, f32, f32)> {
        self.sim.bot_wsg_flag_carrier_target(guid, supporter)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_wsg_carry_home(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.sim.bot_wsg_carry_home(guid)
    }

    fn bot_accept_bg_invite(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // The port is gated on the Deserter debuff too, not just the join: upstream reads
        // `CanJoinToBattleground()` again in the port handler and refuses `action == 1`. The
        // session path already applies this to a real client's `CMSG_BATTLEFIELD_PORT`; this is its
        // counterpart for a bot accepting an invitation the debuff arrived after.
        // upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
        // `WorldSession::HandleBattlefieldPortOpcode` — the `canJoinToBg` check on `action == 1`.
        if self.battleground_deserter_blocked(bot) {
            return false;
        }
        // The pending invite's battleground comes from the cross-map queue (a pure registry read).
        let Some(bg_type) =
            block_on_in_place(self.sim.script_services.world.pending_bg_invite(bot))
        else {
            return false;
        };
        self.sim.script_services.world.battleground(
            bot,
            bg::BgRequest::Port {
                bg_type,
                accept: true,
            },
        );
        true
    }

    fn bot_turn_in_quest(&mut self, guid: u64, npc: u64, quest_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let npc = ObjectGuid::from_raw(npc);
        if !matches!(self.sim.map.get(npc), Some(Entity::Creature(_))) {
            return false;
        }
        // Only a completed quest reaches the reward handler; it re-checks the giver relation and
        // inventory capacity. upstream: PlayerBots `TalkToQuestGiverAction::TurnInQuest` — only a
        // `QUEST_STATUS_COMPLETE` quest is fed to `RewardQuest`.
        let completable = matches!(self.sim.map.get(bot), Some(Entity::Player(player))
            if player.quest_status(quest_id) == quests::status::COMPLETE);
        if !completable {
            return false;
        }
        // A bot has no client to answer SMSG_QUESTGIVER_OFFER_REWARD, so it can never send
        // CMSG_QUESTGIVER_CHOOSE_REWARD itself — opening the window would leave the quest stuck at
        // COMPLETE forever. Pick the most useful reward choice and finalize the turn-in directly:
        // `questgiver_choose_reward` removes the required items, grants the reward items/XP/money,
        // and marks the quest rewarded. upstream: `bot->RewardQuest(quest, BestRewards index,
        // questGiver)` in `TalkToQuestGiverAction::TurnInQuest` / `RewardMultipleItem`.
        let reward = match self.sim.quest_store.get(quest_id) {
            Some(template) => self.bot_best_reward_choice(bot, template),
            None => return false,
        };
        // `None`: a bot's turn-in takes no plugin reward modifiers. It runs from a `&mut self`
        // method with no way to fire the hooks, and a ruleset that scales a player's rewards has no
        // business scaling a server-side bot's.
        questgiver_ops::questgiver_choose_reward(self, bot, npc, quest_id, reward, None);
        // Report success only if the quest actually left the COMPLETE state — the handler can still
        // reject it (full bags, spent the required gold), and the BT node must park it instead of
        // looping at the giver forever.
        !matches!(self.sim.map.get(bot), Some(Entity::Player(player))
            if player.quest_status(quest_id) == quests::status::COMPLETE)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_npc_has_available_quest(&self, guid: u64, npc: u64) -> bool {
        self.sim.bot_npc_has_available_quest(guid, npc)
    }

    fn bot_quest_accept_from(&mut self, guid: u64, npc: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let npc_guid = ObjectGuid::from_raw(npc);
        let entry = match self.sim.map.get(npc_guid) {
            Some(Entity::Creature(creature)) => creature.entry,
            _ => return false,
        };
        let Some(quest) = self.bot_takeable_quests_from(bot, entry).first().copied() else {
            return false;
        };
        questgiver_ops::questgiver_accept_quest(self, bot, npc_guid, quest);
        true
    }

    fn bot_accept_all_quests(&mut self, guid: u64, npc: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let npc_guid = ObjectGuid::from_raw(npc);
        let entry = match self.sim.map.get(npc_guid) {
            Some(Entity::Creature(creature)) => creature.entry,
            _ => return false,
        };
        let quests = self.bot_takeable_quests_from(bot, entry);
        if quests.is_empty() {
            return false;
        }
        for quest in quests {
            questgiver_ops::questgiver_accept_quest(self, bot, npc_guid, quest);
        }
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_npc_can_turn_in_quest(&self, guid: u64, npc: u64, quest_id: u32) -> bool {
        self.sim.bot_npc_can_turn_in_quest(guid, npc, quest_id)
    }

    fn bot_talk_to_nearby_quest_npc(&mut self, guid: u64, range: f32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(origin) = self.sim.map.get(bot).map(Entity::position) else {
            return false;
        };
        let npc = self
            .sim
            .map
            .entities_near(&origin)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::Creature(creature) if creature.health > 0 => {
                    let distance = horizontal_distance(&creature.position, &origin);
                    (distance <= range
                        && !self
                            .bot_takeable_quests_from(bot, creature.entry)
                            .is_empty())
                    .then_some((creature.guid, distance))
                }
                _ => None,
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(guid, _)| guid);
        let Some(npc) = npc else {
            return false;
        };
        gossip_state::gossip_hello(self, bot, npc);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_nearest_quest_container(&self, guid: u64, range: f32) -> Option<(u64, f32, f32, f32)> {
        self.sim.bot_nearest_quest_container(guid, range)
    }

    fn bot_quest_abandon(&mut self, guid: u64, quest_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let slot = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => player.quest_slot(quest_id),
            _ => None,
        };
        let Some(slot) = slot else {
            return false;
        };
        self.questlog_remove_quest(bot, u8::try_from(slot).unwrap_or(0));
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_quest_is_grey(&self, guid: u64, quest_id: u32) -> bool {
        self.sim.bot_quest_is_grey(guid, quest_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_is_pvp_flagged(&self, guid: u64) -> bool {
        self.sim.bot_is_pvp_flagged(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_xp(&self, guid: u64) -> u32 {
        self.sim.bot_xp(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_honorable_kills(&self, guid: u64) -> u32 {
        self.sim.bot_honorable_kills(guid)
    }

    fn bot_guild_leave(&mut self, guid: u64) -> bool {
        self.sim
            .script_services
            .world
            .guild(ObjectGuid::from_raw(guid), GuildRequest::Leave);
        true
    }

    fn bot_guild_promote(&mut self, guid: u64, name: &str) -> bool {
        self.sim.script_services.world.guild(
            ObjectGuid::from_raw(guid),
            GuildRequest::Promote {
                name: name.to_owned(),
            },
        );
        true
    }

    fn bot_guild_demote(&mut self, guid: u64, name: &str) -> bool {
        self.sim.script_services.world.guild(
            ObjectGuid::from_raw(guid),
            GuildRequest::Demote {
                name: name.to_owned(),
            },
        );
        true
    }

    fn bot_guild_remove(&mut self, guid: u64, name: &str) -> bool {
        self.sim.script_services.world.guild(
            ObjectGuid::from_raw(guid),
            GuildRequest::Remove {
                name: name.to_owned(),
            },
        );
        true
    }

    fn bot_guild_set_leader(&mut self, guid: u64, name: &str) -> bool {
        self.sim.script_services.world.guild(
            ObjectGuid::from_raw(guid),
            GuildRequest::SetLeader {
                name: name.to_owned(),
            },
        );
        true
    }

    fn bot_interact_npc(&mut self, guid: u64, npc: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let npc = ObjectGuid::from_raw(npc);
        if !matches!(self.sim.map.get(npc), Some(Entity::Creature(_))) {
            return false;
        }
        gossip_state::gossip_hello(self, bot, npc);
        true
    }

    fn bot_gossip_hello_entry(&mut self, guid: u64, entry: u32) -> bool {
        /// upstream: ObjectDefines.h `INTERACTION_DISTANCE`.
        const INTERACTION_DISTANCE: f32 = 5.0;
        let bot = ObjectGuid::from_raw(guid);
        let Some(origin) = self.sim.map.get(bot).map(Entity::position) else {
            return false;
        };
        let npc = self
            .sim
            .map
            .entities_near(&origin)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::Creature(creature) if creature.entry == entry && creature.health > 0 => {
                    let distance = horizontal_distance(&creature.position, &origin);
                    (distance <= INTERACTION_DISTANCE).then_some((creature.guid, distance))
                }
                _ => None,
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(guid, _)| guid);
        let Some(npc) = npc else {
            return false;
        };
        gossip_state::gossip_hello(self, bot, npc);
        true
    }

    fn bot_use_gameobject(&mut self, guid: u64, go: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let go = ObjectGuid::from_raw(go);
        if !matches!(self.sim.map.get(go), Some(Entity::GameObject(_))) {
            return false;
        }
        // A battleground objective behind a lock (an Arathi Basin banner) is taken the way the
        // client takes it: by CASTING the opening spell at it, so the cast bar runs and damage or
        // movement can break it. Opening the lock directly would hand the bot an instant capture.
        // While that cast (or any other) is still running, report it as in progress rather than
        // starting over. upstream: the client sends CMSG_CAST_SPELL for a locked object, and
        // `Spell::EffectOpenLock` does the use on completion.
        if matches!(self.sim.kind, MapKind::Battleground(_))
            && let Some(spell) = self.bot_opening_spell(bot, go)
        {
            if self.sim.cast.pending.contains_key(&bot) || self.sim.cast.channels.contains_key(&bot)
            {
                return true;
            }
            if !self.within_interaction_distance(bot, go) {
                return false;
            }
            return self.bot_cast_spell(guid, spell, go.raw());
        }
        self.client_use_gameobject(bot, go);
        true
    }

    fn bot_use_nearby_quest_object(&mut self, guid: u64, range: f32) -> bool {
        let Some((go, ..)) = self.bot_nearest_quest_container(guid, range) else {
            return false;
        };
        self.client_use_gameobject(ObjectGuid::from_raw(guid), ObjectGuid::from_raw(go));
        true
    }

    fn bot_interrupt_own_cast(&mut self, guid: u64) -> bool {
        self.interrupt_cast(ObjectGuid::from_raw(guid));
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_quest_log_entries(&self, guid: u64) -> Vec<(u32, bool)> {
        self.sim.bot_quest_log_entries(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_max_repair_cost(&self, guid: u64) -> u32 {
        self.sim.bot_max_repair_cost(guid)
    }
    fn bot_repair_bill(&self, guid: u64) -> u32 {
        self.sim.bot_repair_bill(guid)
    }

    fn bot_cheapest_repair(&self, guid: u64) -> u32 {
        self.sim.bot_cheapest_repair(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_sell_multiplier_read(&self, guid: u64) -> u32 {
        self.sim.bot_sell_multiplier_read(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_spell_gives_skill_up(&self, guid: u64, spell_id: u32) -> bool {
        self.sim.bot_spell_gives_skill_up(guid, spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_train_cost(&self, guid: u64, trainer_type: u8) -> u32 {
        self.sim.bot_train_cost(guid, trainer_type)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_smallest_bag_size(&self, guid: u64) -> u32 {
        self.sim.bot_smallest_bag_size(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_incomplete_quest_req_items(&self, guid: u64) -> Vec<(u32, u32)> {
        self.sim.bot_incomplete_quest_req_items(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn is_quest_objective_creature(&self, guid: u64, entry: u32) -> bool {
        self.sim.is_quest_objective_creature(guid, entry)
    }

    /// A clickable quest chat link `|cFFFFFF00|Hquest:ID:LEVEL|h[Title]|h|r` for `quest_id`, or an
    /// empty string when the template is unknown. upstream: `ChatHelper::formatQuest`.
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn quest_link(&self, quest_id: u32) -> String {
        self.sim.quest_link(quest_id)
    }

    /// A chat link for a random crafting-reagent (trade-goods) item, the material a bot suggests
    /// grinding. Empty when no trade goods are loaded. upstream: `SuggestWhatToDoAction::grindMaterials`.
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_random_trade_good_link(&self, seed: u64) -> String {
        self.sim.bot_random_trade_good_link(seed)
    }

    /// Picks a non-soulbound trade good from the bot's bags to advertise for sale, returning
    /// `(item_link_with_count, formatted_price)` priced at the vendor sell value × stack size. `None`
    /// when the bot carries no sellable trade goods. upstream: `SuggestTradeAction::Execute`.
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_sell_suggestion(&self, guid: u64, seed: u64) -> Option<(String, String)> {
        self.sim.bot_sell_suggestion(guid, seed)
    }

    /// A chat link for a random item in the bot's bags (the "toxic link" filler), or empty when the
    /// bags are empty or the template is unknown. upstream: `GetInventoryAndEquippedItems()` +
    /// `formatItem` in the toxic suggestion builders.
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_random_item_link(&self, guid: u64, seed: u64) -> String {
        self.sim.bot_random_item_link(guid, seed)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_is_behind_target(&self, guid: u64, target: u64) -> bool {
        self.sim.bot_is_behind_target(guid, target)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_is_at_flank_of(&self, guid: u64, target: u64) -> bool {
        self.sim.bot_is_at_flank_of(guid, target)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_can_attack(&self, guid: u64, target: u64) -> bool {
        self.sim.bot_can_attack(guid, target)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_is_attackable(&self, guid: u64, target: u64) -> bool {
        self.sim.bot_is_attackable(guid, target)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_unit_is_cc(&self, guid: u64) -> bool {
        self.sim.bot_unit_is_cc(guid)
    }

    fn bot_auto_shoot(&mut self, guid: u64, target: u64) -> bool {
        /// Auto Shot — bow/gun/crossbow ranged auto-repeat. upstream: spell 75.
        const AUTO_SHOT: u32 = 75;
        /// Shoot — wand ranged auto-repeat. upstream: spell 5019.
        const WAND_SHOOT: u32 = 5019;
        /// Throw — the thrown-weapon ranged attack. Unlike Auto Shot and wand Shoot this is *not*
        /// an auto-repeat spell (no `SPELL_ATTR_EX2_AUTOREPEAT_FLAG`; `attributesEx2 == 0` in
        /// 1.12 `spell_template`), so it resolves as a single shot per call — exactly what a pull
        /// needs. upstream: spell 2764, gated on `ITEM_SUBCLASS_WEAPON_THROWN`.
        const THROW: u32 = 2764;
        // Item subclasses for weapon class 2: Bow 2, Gun 3, Thrown 16, Crossbow 18, Wand 19.
        // An empty slot (`u32::MAX`) has no ranged attack at all.
        let spell = match self.bot_equipped_ranged_subclass(guid) {
            2 | 3 | 18 => AUTO_SHOT,
            16 => THROW,
            19 => WAND_SHOOT,
            _ => return false,
        };
        let caster = ObjectGuid::from_raw(guid);
        // Refuse a shot the weapon cannot actually fire. A bow/gun/crossbow with no compatible
        // ammo would otherwise arm the auto-repeat here, report success, and then be silently
        // cancelled by `fire_auto_shot` when it fails to draw a round — leaving a bot that was
        // told to pull standing next to its target doing nothing. The reference refuses the cast
        // up front instead. upstream: `Spell::CheckCast` (`SPELL_FAILED_NO_AMMO`).
        if !self.ranged_ammo_available(caster) {
            return false;
        }
        // Already shooting this spell at this target: report success without re-arming, which would
        // reset `next_shot_at`/`first_cast` every tick and stall the shot indefinitely.
        if self
            .sim
            .melee
            .auto_repeat
            .get(&caster)
            .is_some_and(|state| state.spell == spell && state.target.raw() == target)
        {
            return true;
        }
        self.bot_cast_spell(guid, spell, target)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_reputation_rank(&self, guid: u64, faction: u32) -> u8 {
        self.sim.bot_reputation_rank(guid, faction)
    }

    fn bot_add_aura(&mut self, guid: u64, spell: u32) -> bool {
        aura_state::add_aura(self, ObjectGuid::from_raw(guid), spell);
        true
    }

    fn bot_remove_aura(&mut self, guid: u64, spell: u32) {
        aura_state::remove_aura(self, ObjectGuid::from_raw(guid), spell);
    }

    /// Turn the bot to `angle` where every observer sees it. A bare orientation write turned it
    /// for the server alone (its swing passed the facing arc) while every client kept the old
    /// heading — live (R13) bots fought with their backs to the mob they were hitting. A moving bot
    /// turns with the in-place facing spline (`Unit::SetFacingTo`, which also ends the leg); a
    /// standing one writes its orientation and sends the heartbeat that carries it.
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/ServerFacade.cpp `ServerFacade::SetFacingTo`
    /// — `if (!force && !unit->IsStopped()) unit->SetFacingTo(angle); else { unit->SetOrientation(angle);
    /// unit->SendHeartBeat(); }`
    fn bot_set_facing(&mut self, guid: u64, angle: f32) {
        use wire::opcodes::MSG_MOVE_HEARTBEAT;
        let angle = angle.rem_euclid(std::f32::consts::TAU);
        let bot = ObjectGuid::from_raw(guid);
        let Some(pos) = self.sim.map.get(bot).map(Entity::position) else {
            return;
        };
        if self
            .sim
            .motion_state
            .masters
            .get(&bot)
            .is_some_and(super::MotionMaster::has_spline)
        {
            self.face_unit_to(bot, angle);
            return;
        }
        if (pos.orientation - angle).abs() < f32::EPSILON {
            return;
        }
        self.sim.map.update_position(
            bot,
            Position {
                orientation: angle,
                ..pos
            },
        );
        // `Unit::SendHeartBeat`: `MSG_MOVE_HEARTBEAT` with the unit's movement info, to the set.
        let info = wire::MovementInfo {
            timestamp: self.sim.transport.schedule.elapsed_ms(),
            position: wire::Vector3d {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            },
            orientation: angle,
            ..wire::MovementInfo::default()
        };
        let mut movement_bytes = Vec::new();
        info.write(&mut movement_bytes);
        let body = wire::movement_relay_body(bot.raw(), &movement_bytes);
        for observer in self.players_near(bot) {
            self.send_raw(observer, MSG_MOVE_HEARTBEAT, body.clone());
        }
        // Silvermoon: a real player running Auto (`.bot self`) is NOT in `players_near(bot)`, and
        // the 1.12 client ignores `MSG_MOVE_HEARTBEAT` for the active mover anyway — send an
        // in-place facing spline to the player's own session so the character and follow-camera
        // turn to match.
        if self.sim.sessions.contains_key(&bot) {
            let at = Vector3d {
                x: pos.x,
                y: pos.y,
                z: pos.z,
            };
            let (opcode, body) = update::create_facing_move(bot, at, angle);
            self.send_raw(bot, opcode, body);
        }
    }

    fn bot_unlearn_spell(&mut self, guid: u64, spell: u32) {
        self.unlearn_spell(ObjectGuid::from_raw(guid), spell);
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_npcs_near_with_flag(&self, guid: u64, range: f32, flags: u32) -> Vec<u64> {
        self.sim.bot_npcs_near_with_flag(guid, range, flags)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_item_info(&self, entry: u32) -> Option<(String, u8)> {
        self.sim.bot_item_info(entry)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_resolve_item_by_name(&self, name: &str) -> u32 {
        self.sim.bot_resolve_item_by_name(name)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_items_in_section(&self, guid: u64, section: u8) -> Vec<crate::bot_host::BotItemRow> {
        self.sim.bot_items_in_section(guid, section)
    }

    fn bot_inventory_version(&self, guid: u64) -> (u64, u32) {
        self.sim.bot_inventory_version(guid)
    }

    fn bot_mount_up(&mut self, guid: u64) -> bool {
        // Summon the FASTEST mount the bot can use. Two sources, matching upstream's "mount list":
        // learned mount spells — the factory teaches mount spells directly (InitMounts → learnSpell),
        // so a random bot owns the spell, not a bag item — and mount items carried in bags (an item
        // whose on-use applies SPELL_AURA_MOUNTED). upstream: CheckMountStateAction::Mount sorts the
        // list by speed and takes the fastest; Classic is ground-only.
        enum MountAction {
            CastSpell(u32),
            UseItem(u32),
        }
        if self.unit_is_mounted(guid) {
            return true;
        }
        let bot = ObjectGuid::from_raw(guid);
        // The block scopes the player borrow so the mutable cast/use path is free afterwards.
        let best = {
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return false;
            };
            let mut best: Option<(u32, MountAction)> = None;
            for &spell_id in &player.spells {
                if let Some(speed) = self
                    .sim
                    .spell_store
                    .get(spell_id)
                    .and_then(mount_ground_speed)
                    && best.as_ref().is_none_or(|(s, _)| speed > *s)
                {
                    best = Some((speed, MountAction::CastSpell(spell_id)));
                }
            }
            for item in &player.items {
                if let Some(speed) = self
                    .sim
                    .item_store
                    .get(item.entry)
                    .and_then(|template| template.spells.first())
                    .and_then(|on_use| self.sim.spell_store.get(on_use.spell))
                    .and_then(mount_ground_speed)
                    && best.as_ref().is_none_or(|(s, _)| speed > *s)
                {
                    best = Some((speed, MountAction::UseItem(item.entry)));
                }
            }
            best
        };
        match best {
            Some((_, MountAction::CastSpell(spell_id))) => self.bot_cast_spell(guid, spell_id, 0),
            Some((_, MountAction::UseItem(entry))) => self.bot_use_item(guid, entry, 0),
            None => false,
        }
    }

    fn bot_dismount(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // The mount aura's removal side-effect clears the model and speed.
        let mount_spell = self.sim.aura.book.of(bot).iter().find_map(|aura| {
            self.sim
                .spell_store
                .get(aura.spell)
                .filter(|template| template.apply_aura.contains(&auras::AURA_MOUNTED))
                .map(|_| aura.spell)
        });
        match mount_spell {
            Some(spell) => {
                aura_state::remove_aura(self, bot, spell);
                true
            }
            None => false,
        }
    }

    #[expect(clippy::too_many_lines)]
    fn bot_auto_equip_upgrades(&mut self, guid: u64, scores: Vec<(u32, u64)>) -> u32 {
        /// Lexicographic equip order:
        /// `(armor_tier_rank, primary_power_score, secondary_armor_or_dps, quality, item_level)`.
        type EquipScore = (u8, u64, u64, u8, u32);
        /// `ITEM_CLASS_WEAPON` / `ITEM_CLASS_ARMOR`.
        const ITEM_CLASS_WEAPON: u8 = 2;
        const ITEM_CLASS_ARMOR: u8 = 4;
        /// BiS floor from `playerbot::itempool::bis` (`1 << 40`).
        const BIS_FLOOR: u64 = 1 << 40;
        /// `INVTYPE_WEAPON` (usable in either hand when dual-wielding).
        const INVTYPE_WEAPON: u8 = 13;
        /// Preferred body-armor subclass (`1`=Cloth, `2`=Leather, `3`=Mail, `4`=Plate) for a
        /// class/level, so bots prioritize their own armor class (e.g. Rogue → Leather, never
        /// equipping Cloth over Leather).
        fn armor_tier_rank(player_class: u8, player_level: u8, meta: super::EquipItemMeta) -> u8 {
            if meta.class != ITEM_CLASS_ARMOR {
                return 2;
            }
            // Only enforce armor-material preference on body armor slots (Head, Shoulder, Chest,
            // Waist, Legs, Feet, Wrists, Hands, Robe) — cloaks/shields/accessories stay neutral.
            if !matches!(meta.inventory_type, 1 | 3 | 5 | 6 | 7 | 8 | 9 | 10 | 20) {
                return 2;
            }
            let preferred: u8 = match player_class {
                1 | 2 => {
                    if player_level >= 40 {
                        4
                    } else {
                        3
                    }
                }
                3 | 7 => {
                    if player_level >= 40 {
                        3
                    } else {
                        2
                    }
                }
                4 | 11 => 2,
                _ => 1,
            };
            if meta.subclass == preferred {
                2
            } else {
                u8::from(meta.subclass.saturating_add(1) == preferred)
            }
        }
        /// A carried gear item and its viable equipment slots.
        struct Candidate {
            bag: u8,
            slot: u8,
            entry: u32,
            viable_slots: Vec<u8>,
        }
        let bot = ObjectGuid::from_raw(guid);
        // Phase 1 (immutable borrow): the entry worn in each equipment slot, and the usable carried
        // gear candidates with all viable equip slots for each.
        let (candidates, equipped, player_class, player_level, can_dual_wield) = {
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return 0;
            };
            let equipped: HashMap<u8, (u32, u8)> = player
                .items
                .iter()
                .filter(|item| {
                    item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT
                })
                .map(|item| (item.slot, (item.entry, item.inventory_type)))
                .collect();
            let in_carry_bags = |bag: u8, slot: u8| {
                (bag == inventory::BUILTIN_BAG
                    && (inventory::BACKPACK_START..inventory::BACKPACK_END).contains(&slot))
                    || (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).contains(&bag)
            };
            // Whether this player may wield a weapon in the off-hand at all. A non-dual-wielder's
            // off-hand is NOT a viable weapon target, so we must not pretend a carried 1H weapon
            // fills the empty off-hand.
            let can_dual_wield = inventory::can_dual_wield(player);
            let candidates: Vec<Candidate> = player
                .items
                .iter()
                .filter(|item| in_carry_bags(item.bag, item.slot))
                .filter_map(|item| {
                    if inventory::usable_by(player, item).is_err() {
                        return None;
                    }
                    let inventory::SlotKind::Equip(slots) =
                        inventory::slot_kind(item.inventory_type)
                    else {
                        return None;
                    };
                    // Mirror `Player::ViableEquipSlots` so a non-dual-wielder never scores a 1H
                    // weapon against an empty off-hand (avoiding dagger<->staff thrash).
                    let viable = |s: u8| {
                        s != inventory::SLOT_OFF_HAND
                            || can_dual_wield
                            || !matches!(item.inventory_type, 13 | 22)
                    };
                    let viable_slots: Vec<u8> =
                        slots.iter().copied().filter(|&s| viable(s)).collect();
                    if viable_slots.is_empty() {
                        return None;
                    }
                    Some(Candidate {
                        bag: item.bag,
                        slot: item.slot,
                        entry: item.entry,
                        viable_slots,
                    })
                })
                .collect();
            (
                candidates,
                equipped,
                player.class,
                player.level,
                can_dual_wield,
            )
        };
        if candidates.is_empty() {
            return 0;
        }
        // Phase 2: full equip metadata (class, subclass, quality, ilvl, armor, weapon dmg/delay)
        // for every candidate and worn entry, in one query.
        let mut entries: Vec<i32> = candidates
            .iter()
            .filter_map(|cand| i32::try_from(cand.entry).ok())
            .collect();
        entries.extend(
            equipped
                .values()
                .filter_map(|&(entry, _)| i32::try_from(entry).ok()),
        );
        entries.sort_unstable();
        entries.dedup();
        let metas = item_equip_metas(&self.sim.pool, &entries);
        let stat_weights: HashMap<u32, u64> = scores.into_iter().collect();
        let is_pure_caster = matches!(player_class, 5 | 8 | 9);
        let score = |entry: u32| -> EquipScore {
            let meta = metas.get(&entry).copied().unwrap_or_default();
            let stat_weight = stat_weights.get(&entry).copied().unwrap_or(0);
            if meta.class == ITEM_CLASS_WEAPON {
                let dps_milli = meta.weapon_dps_milli();
                let power = if is_pure_caster || stat_weight >= BIS_FLOOR {
                    stat_weight
                } else {
                    // For melee/physical/hybrid classes, weapon DPS + spec stat weight
                    // (1 stat weight unit ≈ 0.01 DPS) guarantees higher-DPS weapons beat
                    // lower-DPS ones while keeping +Agility/+Strength green upgrades ahead
                    // of equal-DPS white weapons.
                    dps_milli.saturating_add(stat_weight.saturating_mul(10))
                };
                (2, power, dps_milli, meta.quality, meta.item_level)
            } else {
                let tier = armor_tier_rank(player_class, player_level, meta);
                (
                    tier,
                    stat_weight,
                    u64::from(meta.armor),
                    meta.quality,
                    meta.item_level,
                )
            }
        };
        // Phase 3: for each candidate pick its best target slot (an empty viable slot first, else
        // the lowest-scoring occupied viable slot so dual-wield off-hand, ring2, and trinket2 get
        // upgraded cleanly) and keep the single best strict upgrade per target slot.
        let mut best_per_slot: HashMap<u8, (u8, u8, u32, EquipScore)> = HashMap::new();
        for cand in &candidates {
            let target = cand
                .viable_slots
                .iter()
                .copied()
                .find(|s| !equipped.contains_key(s))
                .or_else(|| {
                    cand.viable_slots.iter().copied().min_by_key(|s| {
                        equipped
                            .get(s)
                            .map_or((0, 0, 0, 0, 0), |&(entry, _)| score(entry))
                    })
                });
            let Some(target) = target else {
                continue;
            };
            let candidate = score(cand.entry);
            let worn = equipped
                .get(&target)
                .map_or((0, 0, 0, 0, 0), |&(entry, _)| score(entry));
            if candidate <= worn {
                continue;
            }
            if best_per_slot
                .get(&target)
                .is_none_or(|&(_, _, _, best)| candidate > best)
            {
                best_per_slot.insert(target, (cand.bag, cand.slot, cand.entry, candidate));
            }
        }
        // Phase 4: equip each chosen upgrade directly into its chosen target slot. Announce in
        // `/say` only for non-self bots when a real human player is nearby to see it.
        let count = u32::try_from(best_per_slot.len()).unwrap_or(u32::MAX);
        let is_self_bot = self.sim.sessions.contains_key(&bot);
        let announce = !is_self_bot && self.bot_human_player_nearby(guid, 60.0);
        for (target, (bag, slot, entry, _)) in best_per_slot {
            self.move_item(bot, (bag, slot), (inventory::BUILTIN_BAG, target));
            if announce && let Some((name, quality)) = self.sim.bot_item_info(entry) {
                let link = item_chat_link(entry, &name, quality);
                self.player_chat(bot, ChatKind::Say, 0, &format!("Equipped {link}!"));
            }
        }
        // Keep the higher-scoring 1H weapon in Main Hand when dual-wielding.
        if can_dual_wield && let Some(Entity::Player(player)) = self.sim.map.get(bot) {
            let mh = player
                .items
                .iter()
                .find(|i| i.bag == inventory::BUILTIN_BAG && i.slot == inventory::SLOT_MAIN_HAND);
            let oh = player
                .items
                .iter()
                .find(|i| i.bag == inventory::BUILTIN_BAG && i.slot == inventory::SLOT_OFF_HAND);
            if let (Some(mh), Some(oh)) = (mh, oh)
                && mh.inventory_type == INVTYPE_WEAPON
                && oh.inventory_type == INVTYPE_WEAPON
                && score(oh.entry) > score(mh.entry)
            {
                self.move_item(
                    bot,
                    (inventory::BUILTIN_BAG, inventory::SLOT_OFF_HAND),
                    (inventory::BUILTIN_BAG, inventory::SLOT_MAIN_HAND),
                );
            }
        }
        count
    }

    fn bot_equip_better_bags(&mut self, guid: u64) -> bool {
        /// `ITEM_CLASS_CONTAINER`. upstream: ItemPrototype.h.
        const ITEM_CLASS_CONTAINER: u8 = 1;
        let bot = ObjectGuid::from_raw(guid);
        // How many equipped-bag slots are free, and the spare backpack bags by size (biggest first).
        let (empty_slots, spare_bags) = {
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return false;
            };
            let occupied = player
                .items
                .iter()
                .filter(|item| {
                    item.bag == inventory::BUILTIN_BAG
                        && (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT)
                            .contains(&item.slot)
                })
                .count();
            let empty_slots =
                usize::from(inventory::LAST_BAG_SLOT - inventory::FIRST_BAG_SLOT + 1) - occupied;
            let mut spare: Vec<(u8, u8, u8)> = player
                .items
                .iter()
                .filter(|item| {
                    item.item_class == ITEM_CLASS_CONTAINER
                        && item.container_slots > 0
                        && item.bag == inventory::BUILTIN_BAG
                        && (inventory::BACKPACK_START..inventory::BACKPACK_END).contains(&item.slot)
                })
                .map(|item| (item.bag, item.slot, item.container_slots))
                .collect();
            // Biggest bags first, so the empty slots are filled with the most capacity.
            spare.sort_by_key(|bag| std::cmp::Reverse(bag.2));
            (empty_slots, spare)
        };
        if empty_slots == 0 {
            return false;
        }
        let mut equipped_any = false;
        for (bag, slot, _) in spare_bags.into_iter().take(empty_slots) {
            // The auto-equip path routes a bag to the first free equipped-bag slot.
            self.auto_equip_item(bot, bag, slot);
            equipped_any = true;
        }
        equipped_any
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_find_potion_in_bags(&self, guid: u64, category: u8) -> u32 {
        self.sim.bot_find_potion_in_bags(guid, category)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_buff_items(&self, guid: u64) -> Vec<(u8, u32)> {
        self.sim.bot_buff_items(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_collectables_near(&self, guid: u64, range: f32) -> Vec<(u64, u32, String, f32)> {
        self.sim.bot_collectables_near(guid, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_active_escort_npc(&self, guid: u64) -> u64 {
        self.sim.bot_active_escort_npc(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_resolve_player_by_name(&self, name: &str) -> u64 {
        self.sim.bot_resolve_player_by_name(name)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_unit_with_raid_icon(&self, guid: u64, icon: u8) -> u64 {
        self.sim.bot_unit_with_raid_icon(guid, icon)
    }

    fn bot_use_spirit_healer(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Normal path: a healer is within the strict 5yd interaction range (the ghost walked right up
        // to it via `bot_graveyard_position`'s healer steer). The activate path re-validates (dead + in
        // range) and resurrects with sickness; it persists off-task, hence async.
        if let Some(healer) = self.bot_nearest_npc_with_flag(bot, super::npcflag::SPIRITHEALER) {
            block_on_in_place(resurrect_ops::spirit_healer_activate(self, bot, healer));
            return true;
        }
        // A battleground spirit guide is not a healer: a ghost beside one waits in its
        // resurrection queue for the next Spirit Heal wave, exactly as a player's
        // `CMSG_AREA_SPIRIT_HEALER_QUEUE` does. upstream: `HandleAreaSpiritHealerQueueOpcode` →
        // `GossipHello_npc_spirit_guide` (Waiting to Resurrect).
        if let Some(guide) = self.bot_nearest_npc_with_flag(bot, super::npcflag::SPIRITGUIDE)
            && self
                .with_battleground(|_, world| {
                    super::battlegrounds::bg_spirit_healer_queue(world, bot, guide);
                })
                .is_some()
        {
            return true;
        }
        // A battleground has no Spirit Healer and no instant revive: a ghost not yet beside its
        // side's guide walks on to it and waits for the wave. The fallbacks below revived it where it
        // stood — at once, with Resurrection Sickness, beside whatever guide was nearest, the
        // enemy's included (live, Arathi Basin: "ressing instantly rather than waiting for the 30s
        // res", "ressing at a graveyard they don't own").
        if matches!(self.sim.kind, MapKind::Battleground(_)) {
            return false;
        }
        // The death subtree only routes here once it has decided the bot should spirit-heal, and the
        // wait-for-master courtesy now lives entirely in the BT: `ShouldSpiritHealer` keeps a mastered
        // bot waiting UNTIL a hard give-up (stuck/long-dead) trips, and the death subtree's 30s
        // "wait for rez" window (step 2) runs before any of this. So a mastered ghost that reaches this
        // point has already given up on its master — it must self-rescue too, or it lies dead forever
        // (the bot stranded while grouped with a player who never rez'd it). No master gate here.
        // A spirit healer stands in this graveyard's vicinity (the same 40yd radius `MoveToGraveyard`
        // steers at) but just outside the 5yd gossip gate: nav routinely drops a corpse-walking ghost
        // 6-10yd short of the healer's exact spawn and can't close the last few yards, so the ghost
        // pools at the graveyard forever (observed live: dead bots stacked ~7-8yd from an unusable
        // angel). It is effectively AT its graveyard — resurrect where it stands: the spirit-healer
        // outcome minus the nav-dependent final steps. No teleport needed; it is already there.
        if self.sim.bot_nearby_spirit_healer_pos(bot).is_some() {
            block_on_in_place(resurrect_ops::spirit_resurrect(self, bot));
            return true;
        }
        // No healer anywhere near: died deep in the wilderness, its corpse mob-camped, or no nav path
        // to a graveyard at all. Relocate onto the known graveyard anchor and resurrect there. If even
        // the anchor is unknown (e.g. a ghost loaded dead from the DB, whose in-memory graveyard mirror
        // was never populated this session), resurrect in place — a masterless ghost that decided to
        // spirit-heal never sits dead forever.
        let cur_pos = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => player.position,
            _ => return false,
        };
        // A ghost loaded dead from the DB never released this session, so the mirror is empty:
        // resolve its graveyard now rather than revive it where it stands — beside the mobs that
        // camp its corpse, with Resurrection Sickness (the live capture: a ghost relogged by a
        // world restart revived at a Kobold camp and died again within the minute).
        let anchor = match self.sim.bot_mirror.graveyards.get(&bot).copied() {
            Some(anchor) => Some(anchor),
            None => block_on_in_place(resurrect_ops::closest_graveyard(self, bot, cur_pos))
                .filter(|&(_, _, _, map)| map == cur_pos.map)
                .map(|(x, y, z, _)| (x, y, z)),
        };
        if let Some((gx, gy, gz)) = anchor {
            self.sim.bot_mirror.graveyards.insert(bot, (gx, gy, gz));
            self.teleport_player(
                bot,
                Position {
                    x: gx,
                    y: gy,
                    z: gz,
                    ..cur_pos
                },
            );
        }
        block_on_in_place(resurrect_ops::spirit_resurrect(self, bot));
        true
    }

    fn bot_start_fishing(&mut self, guid: u64) -> bool {
        /// `SPELL_EFFECT_TRANS_DOOR` — the effect a fishing cast carries to summon its bobber.
        const TRANS_DOOR: i32 = 50;
        /// The fishing-bobber gameobject every fishing rank summons.
        const BOBBER_ENTRY: i32 = 35591;
        let bot = ObjectGuid::from_raw(guid);
        // A bobber is already out: keep fishing rather than recast over it.
        if self.sim.fishing.bobbers.contains_key(&bot) {
            return true;
        }
        let fishing_spell = {
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return false;
            };
            player.spells.iter().copied().find(|&spell| {
                self.sim.spell_store.get(spell).is_some_and(|template| {
                    template.effect.contains(&TRANS_DOOR)
                        && template.misc_value.contains(&BOBBER_ENTRY)
                })
            })
        };
        match fishing_spell {
            Some(spell) => self.bot_cast_spell(guid, spell, 0),
            None => false,
        }
    }

    fn bot_update_fishing(&mut self, guid: u64) -> u32 {
        let bot = ObjectGuid::from_raw(guid);
        let Some(bobber) = self.sim.fishing.bobbers.get(&bot).copied() else {
            return 0; // not fishing
        };
        if bobber.splashed {
            // A bite — click the bobber the way the client does, through the *gated* entry rather
            // than straight into the FISHINGNODE handler. A bot is a player: upstream reels a
            // bobber only from `CMSG_GAMEOBJ_USE`, so the reach check and `GameObject::CanUseNow`
            // both apply, and a bot that mounted up, shifted into travel form, got pulled into
            // combat or wandered off from its own bobber must be refused exactly as a human is.
            // (The catch roll + skill-up happen inside the use path.)
            // upstream: classic/src/game/Spells/SpellHandler.cpp
            // `WorldSession::HandleGameObjectUseOpcode` → `GameObject::CanUseNow` → `GameObject::Use`
            self.gameobject_use(bot, bobber.guid);
            // The status is *observed*, not assumed: `use_fishing_node` consumes the bobber, so a
            // bobber still on the map means the click was refused and the bot is still fishing.
            // Reporting `2` for a refused click would make the tree recast over a live bobber.
            if self.sim.fishing.bobbers.contains_key(&bot) {
                1 // refused by the use gate — the bobber is still out
            } else {
                2
            }
        } else {
            1 // bobber out, waiting for a bite
        }
    }

    fn bot_use_meeting_stone(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let level = u32::from(self.unit_level(bot));
        // Only a stone whose band holds the bot's level: a bot queues through the stones
        // `GetDungeonsForPlayer` hands it (`maxlevel`/`minlevel` of 0 are no bound), so a level-10
        // bot next to the level-60 Blackrock stone does not queue for it.
        // upstream: classic/src/game/LFG/LFGQueue.cpp `LFGQueue::GetDungeonsForPlayer` (:557-573)
        // feeding classic/src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp
        // `LfgJoinAction::JoinLFG`.
        let stone = self
            .bot_meeting_stone_in_reach(bot)
            .filter(|&(_, min, max)| (min == 0 || min <= level) && (max == 0 || max >= level));
        match stone {
            Some((stone, ..)) => {
                self.meetingstone_join(bot, stone);
                true
            }
            None => false,
        }
    }

    fn bot_lfg_join(&mut self, guid: u64, area_id: u32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !matches!(self.sim.map.get(bot), Some(Entity::Player(_))) {
            return false;
        }
        // The same request a stone click forwards, without the stone: the bot's role reading
        // follows `LFG.Matchmaking` exactly as a human's does.
        // upstream: `LfgJoinAction::JoinLFG` → `sLFGMgr.AddToQueue(bot, stoneInfo.area)`.
        let talent_tab = self.lfg_talent_tab(bot);
        self.sim.script_services.world.meetingstone(
            bot,
            MeetingStoneRequest::Join {
                area_id,
                talent_tab,
            },
        );
        true
    }

    fn bot_lfg_leave(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !matches!(self.sim.map.get(bot), Some(Entity::Player(_))) {
            return false;
        }
        // upstream: `LfgLeaveAction::Execute` → `RemovePlayerFromQueue(bot, PLAYER_CLIENT_LEAVE)`;
        // a solo bot's leave is the `CMSG_MEETINGSTONE_LEAVE` solo arm.
        self.sim
            .script_services
            .world
            .meetingstone(bot, MeetingStoneRequest::Leave);
        true
    }

    fn bot_join_group_of(&mut self, guid: u64, leader: u64, convert_to_raid: bool) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return false;
        };
        let target_name = player.name.clone();
        // A bot joining a party that needs more room makes it a raid first, as the requester's
        // own `ConvertToRaid` would. upstream: `InviteToGroupAction::Invite`'s
        // `group->ConvertToRaid()` and `LfgAction::Execute`'s full-party conversion.
        if convert_to_raid {
            self.sim
                .script_services
                .world
                .group(ObjectGuid::from_raw(leader), GroupRequest::ConvertToRaid);
        }
        // The requester's own invite, then the bot's accept: both ride the one world channel in
        // order, so the accept finds the offer. The registry validates the invite as it would the
        // requester's packet (leader, room, faction).
        // upstream: `InviteToGroupAction::Invite(requester, bot)` →
        // `inviter->GetSession()->HandleGroupInviteOpcode(p)`, then `AcceptInvitationAction`.
        self.sim.script_services.world.group(
            ObjectGuid::from_raw(leader),
            GroupRequest::Invite { target_name },
        );
        self.sim
            .script_services
            .world
            .group(bot, GroupRequest::Accept);
        true
    }

    fn bot_request_group_need(&mut self, need: crate::bot_host::GroupNeed) -> bool {
        match self.sim.script_services.bot_control.as_ref() {
            Some(control) => {
                control.submit(crate::bot_host::BotControlRequest::Need(need));
                true
            }
            None => false,
        }
    }

    fn bot_meeting_stone_summon(&mut self, guid: u64, summonee: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        let Some((stone, ..)) = self.bot_meeting_stone_in_reach(bot) else {
            return false;
        };
        // The stone reads its summonee off the user's selection — select first, then click.
        // upstream: `GameObject::Use` (`GAMEOBJECT_TYPE_MEETINGSTONE`) — `player->GetSelectionGuid()`.
        crate::bot_host::MapAccess::bot_select_target(self, guid, summonee);
        self.client_use_gameobject(bot, stone);
        true
    }

    fn bot_is_indoor(&mut self, guid: u64) -> bool {
        let Some(pos) = self
            .sim
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)
        else {
            return false;
        };
        // Fail-open like the ride-indoors dismount path: no nav data, or a failed query, reads as
        // outdoors so the bot is never falsely confined.
        self.nav
            .as_mut()
            .and_then(|nav| nav.is_indoors((pos.x, pos.y, pos.z)))
            .unwrap_or(false)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pending_roll_count(&self, guid: u64) -> u32 {
        self.sim.bot_pending_roll_count(guid)
    }

    fn bot_auto_loot_roll(&mut self, guid: u64) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Only a grouped bot with bag space left auto-rolls; a soloing or full-bag bot abstains.
        // upstream: `AutoLootRollAction::isPossible` (`bot->GetGroup() && bag space < 100`).
        if !self.sim.group_rosters.contains_key(&bot) || self.bot_bag_space_pct(guid) >= 100 {
            return false;
        }
        // The rolls awaiting the bot's vote, with the item each is for.
        let pending: Vec<((ObjectGuid, u8), u32)> = self
            .sim
            .loot_state
            .rolls
            .iter()
            .filter(|(_, roll)| {
                roll.votes
                    .iter()
                    .any(|(voter, entry)| *voter == bot && entry.vote.is_none())
            })
            .map(|(&key, roll)| (key, roll.item))
            .collect();
        if pending.is_empty() {
            return false;
        }
        // Snapshot the bot's class/race/level and its trained skill lines (all the vote weighs).
        let (bot_class, bot_race, bot_level, skills) = {
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return false;
            };
            let skills: HashSet<u16> = player.skills.iter().map(|rank| rank.skill).collect();
            (player.class, player.race, player.level, skills)
        };
        let metas = loot_item_metas(
            &self.sim.pool,
            &pending
                .iter()
                .filter_map(|&(_, item)| i32::try_from(item).ok())
                .collect::<Vec<_>>(),
        );
        for ((corpse, window_slot), item) in pending {
            // An item whose template failed to load defaults to a greed (`2`): worth vendor money.
            let vote = metas.get(&item).map_or(2, |meta| {
                decide_loot_vote(bot_class, bot_race, bot_level, &skills, meta)
            });
            loot_state::record_loot_roll(self, bot, corpse, window_slot, vote);
        }
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pending_roll_items(&self, guid: u64) -> Vec<(u64, u8, u32)> {
        self.sim.bot_pending_roll_items(guid)
    }

    fn bot_vote_loot_roll(&mut self, guid: u64, corpse: u64, slot: u8, vote: u8) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        loot_state::record_loot_roll(self, bot, ObjectGuid::from_raw(corpse), slot, vote);
        true
    }

    fn bot_cast_loot_roll(&mut self, guid: u64, vote: u8) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        // Snapshot the roll keys the bot still owes a vote, then record `vote` on each (the
        // record path mutably borrows the roll and may settle/finish it).
        let keys: Vec<(ObjectGuid, u8)> = self
            .sim
            .loot_state
            .rolls
            .iter()
            .filter(|(_, roll)| {
                roll.votes
                    .iter()
                    .any(|(voter, entry)| *voter == bot && entry.vote.is_none())
            })
            .map(|(&key, _)| key)
            .collect();
        let voted = !keys.is_empty();
        for (corpse, window_slot) in keys {
            loot_state::record_loot_roll(self, bot, corpse, window_slot, vote);
        }
        voted
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_gatherables_near(&self, guid: u64, range: f32) -> Vec<u64> {
        self.sim.bot_gatherables_near(guid, range)
    }

    fn bot_gather_node(&mut self, guid: u64, go: u64) -> u32 {
        /// Herbalism / mining lock types (`SkillByLockType`) and their `SkillLine` ids.
        const LOCK_TYPE_HERBALISM: u32 = 2;
        const LOCK_TYPE_MINING: u32 = 3;
        const SKILL_HERBALISM: u32 = 182;
        const SKILL_MINING: u32 = 186;
        /// The base gathering spells granted with the profession; their `SPELL_EFFECT_OPEN_LOCK` runs
        /// the skill gate + one-per-node skill-up on completion. "Herb Gathering" / "Mining".
        const SPELL_HERB_GATHERING: u32 = 2366;
        const SPELL_MINING: u32 = 2575;
        /// Status codes shared with `tick_gather`: can't work it / gathering / gathered.
        const FAIL: u32 = 0;
        const IN_PROGRESS: u32 = 1;
        const GATHERED: u32 = 2;

        let bot = ObjectGuid::from_raw(guid);
        let node = ObjectGuid::from_raw(go);

        // A prior cast (high-res) or open (low-res) has the node's loot window open for this bot — take
        // it. Storing the slots + releasing depletes the node (or refills a vein), exactly as a real
        // looter closing the window would. upstream: HandleAutostoreLootItemOpcode over the slots.
        if self.sim.loot_state.looting.get(&bot) == Some(&node) {
            self.bot_take_all_loot(guid);
            return GATHERED;
        }
        // A gather cast is still running — let its animation and cast bar play out (high-res path).
        if self.sim.cast.pending.contains_key(&bot) || self.sim.cast.channels.contains_key(&bot) {
            return IN_PROGRESS;
        }

        // Resolve the node and the gathering profession that can actually work its lock.
        let Some(Entity::GameObject(object)) = self.sim.map.get(node) else {
            return FAIL;
        };
        if object.go_type != entities::go_type::CHEST {
            return FAIL;
        }
        let lock_id = object.data.first().copied().unwrap_or(0);
        if lock_id == 0 {
            return FAIL;
        }
        let choice = self
            .sim
            .dbc
            .lock_ways(lock_id)
            .iter()
            .find_map(|way| match *way {
                dbc::LockWay::Skill { lock_type, value }
                    if lock_type == LOCK_TYPE_HERBALISM
                        && self.bot_get_skill_value(guid, SKILL_HERBALISM) >= value =>
                {
                    Some((SPELL_HERB_GATHERING, LOCK_TYPE_HERBALISM))
                }
                dbc::LockWay::Skill { lock_type, value }
                    if lock_type == LOCK_TYPE_MINING
                        && self.bot_get_skill_value(guid, SKILL_MINING) >= value =>
                {
                    Some((SPELL_MINING, LOCK_TYPE_MINING))
                }
                _ => None,
            });
        let Some((spell, lock_type)) = choice else {
            return FAIL;
        };

        // HIGH- vs LOW-RESOLUTION. A bot a real player can SEE gathers the pretty way — it CASTS the
        // profession's gathering spell, so the kneel/cast animation and cast bar render for the
        // onlooker, and the spell's `SPELL_EFFECT_OPEN_LOCK` does the skill gate + skill-up + loot on
        // completion. A bot nobody can see skips the whole cast machinery and opens the lock directly
        // (identical skill gate + skill-up + loot, no animation) — cheaper across a big population and
        // invisible anyway.
        if self.human_can_see(bot) {
            // A bot that carries the skill but was seeded skill-only lacks the base gathering spell, so
            // `begin_cast`'s spellbook gate would drop the cast — grant it once (this persists).
            let known = matches!(self.sim.map.get(bot), Some(Entity::Player(p)) if p.spells.contains(&spell));
            if !known {
                self.learn_spell(bot, spell);
            }
            if self.bot_cast_spell(guid, spell, go) {
                // An instant-cast node opened its window inside `bot_cast_spell` — take it now.
                if self.sim.loot_state.looting.get(&bot) == Some(&node) {
                    self.bot_take_all_loot(guid);
                    return GATHERED;
                }
                return IN_PROGRESS;
            }
            // Cast rejected (range/GCD/data) — fall through to the direct open so a watched bot still
            // gathers, just without the animation, rather than giving up on a workable node.
        }
        // Direct open (low-res, or a high-res cast that was rejected). `lock_type` selects the
        // herbalism/mining skill gate; a missed orange-band roll leaves the window unopened, retry next.
        self.open_lock(bot, node, i32::try_from(lock_type).unwrap_or(0));
        if self.sim.loot_state.looting.get(&bot) == Some(&node) {
            self.bot_take_all_loot(guid);
            return GATHERED;
        }
        IN_PROGRESS
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_lootable_corpses_near(&self, guid: u64, range: f32) -> Vec<u64> {
        self.sim.bot_lootable_corpses_near(guid, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_skinnables_near(&self, guid: u64, range: f32) -> Vec<u64> {
        self.sim.bot_skinnables_near(guid, range)
    }

    fn bot_skin_corpse(&mut self, guid: u64, corpse: u64) -> u32 {
        /// upstream: Unit.h `UNIT_FLAG_SKINNABLE`.
        const UNIT_FLAG_SKINNABLE: u32 = 0x0400_0000;
        /// Base "Skinning" — its `SPELL_EFFECT_SKINNING` runs the skill-up + loot on completion.
        const SPELL_SKINNING: u32 = 8613;
        /// Status codes shared with `tick_skin`: can't skin it / skinning / skinned.
        const FAIL: u32 = 0;
        const IN_PROGRESS: u32 = 1;
        const SKINNED: u32 = 2;

        let bot = ObjectGuid::from_raw(guid);
        let target = ObjectGuid::from_raw(corpse);

        // Loot window already open (a completed cast or a prior direct skin) — take it.
        if self.sim.loot_state.looting.get(&bot) == Some(&target) {
            self.bot_take_all_loot(guid);
            return SKINNED;
        }
        // A skinning cast is still running — let its animation play out (high-res path).
        if self.sim.cast.pending.contains_key(&bot) || self.sim.cast.channels.contains_key(&bot) {
            return IN_PROGRESS;
        }
        // Still a valid, skill-clearable skinnable corpse? (Skill was checked when it was offered.)
        let skinnable = matches!(
            self.sim.map.get(target),
            Some(Entity::Creature(c))
                if c.health == 0 && c.unit_flags & UNIT_FLAG_SKINNABLE != 0 && c.skinning_loot_id != 0
        );
        if !skinnable {
            return FAIL;
        }

        // HIGH-res: cast Skinning for the kneel/cast animation; on completion its
        // `SPELL_EFFECT_SKINNING` does the skill-up + loot. A cast rejected for range/GCD/data falls
        // through to the direct skin below, so a watched bot still skins (just without the animation).
        if self.human_can_see(bot) {
            let known = matches!(
                self.sim.map.get(bot),
                Some(Entity::Player(p)) if p.spells.contains(&SPELL_SKINNING)
            );
            if !known {
                self.learn_spell(bot, SPELL_SKINNING);
            }
            if self.bot_cast_spell(guid, SPELL_SKINNING, corpse) {
                if self.sim.loot_state.looting.get(&bot) == Some(&target) {
                    self.bot_take_all_loot(guid);
                    return SKINNED;
                }
                return IN_PROGRESS;
            }
        }
        // Direct skin (low-res, or a high-res cast that was rejected): the skill-up + loot window, then
        // take it. `skin_creature` also strips UNIT_FLAG_SKINNABLE so the corpse is offered only once.
        self.skin_creature(bot, target);
        if self.sim.loot_state.looting.get(&bot) == Some(&target) {
            self.bot_take_all_loot(guid);
            return SKINNED;
        }
        FAIL
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_find_food_drink(&self, guid: u64, category: u32) -> u32 {
        self.sim.bot_find_food_drink(guid, category)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_died_to_player(&self, guid: u64) -> bool {
        self.sim.bot_died_to_player(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_class_trainer_near(&self, guid: u64, range: f32) -> Option<u64> {
        self.sim.bot_class_trainer_near(guid, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_food_drink_count(&self, guid: u64, category: u32) -> u32 {
        self.sim.bot_food_drink_count(guid, category)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_vendor_food_drink(
        &self,
        guid: u64,
        vendor: u64,
        category: u32,
    ) -> Option<(u32, u32, u32)> {
        self.sim.bot_vendor_food_drink(guid, vendor, category)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_mail_summary(&self, guid: u64) -> (u32, u32, u32, u32) {
        self.sim.bot_mail_summary(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_active_totem_mask(&self, guid: u64) -> u8 {
        self.sim.bot_active_totem_mask(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_equipped_weapon_subclass(&self, guid: u64, slot: u8) -> u32 {
        self.sim.bot_equipped_weapon_subclass(guid, slot)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_mail_items(&self, guid: u64) -> Vec<(u32, crate::bot_host::BotItemRow)> {
        self.sim.bot_mail_items(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_spell_name(&self, spell: u32) -> String {
        self.sim.bot_spell_name(spell)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_resolve_spell_by_name(&self, name: &str) -> u32 {
        self.sim.bot_resolve_spell_by_name(name)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_skills(&self, guid: u64) -> Vec<(u32, u32, u32)> {
        self.sim.bot_skills(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_reputations(&self, guid: u64) -> Vec<(u32, i32, u8)> {
        self.sim.bot_reputations(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_happiness(&self, guid: u64) -> u8 {
        self.sim.bot_pet_happiness(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_potion_cooldown_ready(&self, guid: u64) -> bool {
        self.sim.bot_potion_cooldown_ready(guid)
    }

    fn bot_use_emergency_potion(&mut self, guid: u64, want_mana: bool) -> bool {
        /// The shared "Combat Potion" spell category. upstream: `SpellCategory` 4.
        const POTION_CATEGORY: u32 = 4;
        /// `SPELL_EFFECT_HEAL`. upstream: SharedDefines.h.
        const SPELL_EFFECT_HEAL: u32 = 10;
        /// `SPELL_EFFECT_ENERGIZE`. upstream: SharedDefines.h.
        const SPELL_EFFECT_ENERGIZE: u32 = 30;
        /// `POWER_MANA` — the energize power type a mana potion restores. upstream: SharedDefines.h.
        const POWER_MANA: i32 = 0;
        /// How long to skip the `item_template` reclassify after finding no usable emergency potion.
        /// A low-HP bot fires this leaf every tick, so an unconditional scan would hammer the DB.
        const NO_POTION_BACKOFF_MS: u64 = 15_000;

        let caster = ObjectGuid::from_raw(guid);
        let now = Instant::now();
        // Nothing to quaff while the shared potion cooldown is still ticking.
        if self
            .sim
            .cooldown_state
            .category
            .get(&(caster, POTION_CATEGORY))
            .is_some_and(|&ready| now < ready)
        {
            return false;
        }
        // Recently found no usable emergency potion — skip the DB reclassify until the short backoff
        // lapses, so a potionless (or DB-miss) bot in sustained low-HP combat doesn't re-run the
        // subclass scan every tick. Self-clears when the window ends, re-checking for a looted potion.
        if self
            .sim
            .cooldown_state
            .no_emergency_potion
            .get(&caster)
            .is_some_and(|&ready| now < ready)
        {
            return false;
        }
        let Some(Entity::Player(player)) = self.sim.map.get(caster) else {
            return false;
        };
        let entries: Vec<i32> = player
            .items
            .iter()
            .filter_map(|item| i32::try_from(item.entry).ok())
            .collect();
        if entries.is_empty() {
            return false;
        }
        // Restrict to consumable potions (class 0, subclass 1 potion / 3 flask) — the same filter
        // the factory's potion cache uses — so an on-use heal trinket or a bandage is not quaffed.
        let pool = self.sim.pool.clone();
        let potion_entries: Vec<i32> = block_on_in_place(async {
            sqlx::query_scalar::<_, i32>(
                "SELECT entry FROM vanilla.item_template \
                 WHERE entry = ANY($1) AND class = 0 AND subclass IN (1, 3)",
            )
            .bind(&entries)
            .fetch_all(&pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading bot emergency potions");
            Vec::new()
        });
        // Among the carried potions, the first whose on-use spell restores the wanted resource and
        // is itself off cooldown. The on-use spell id, its category override, and the spell's
        // effects all come from in-memory stores — only the subclass filter needed the DB.
        let chosen =
            potion_entries.into_iter().find_map(|entry| {
                let entry = u32::try_from(entry).ok()?;
                let on_use = self.sim.item_store.get(entry)?.spells.first()?;
                let template = self.sim.spell_store.get(on_use.spell)?;
                let restores = template.effect.iter().zip(template.misc_value.iter()).any(
                    |(&effect, &misc)| {
                        let effect = u32::try_from(effect).unwrap_or(0);
                        if want_mana {
                            effect == SPELL_EFFECT_ENERGIZE && misc == POWER_MANA
                        } else {
                            effect == SPELL_EFFECT_HEAL
                        }
                    },
                );
                if !restores {
                    return None;
                }
                let category = if on_use.category != 0 {
                    on_use.category
                } else {
                    template.category
                };
                let on_cooldown = self
                    .sim
                    .cooldown_state
                    .spell
                    .get(&(caster, on_use.spell))
                    .is_some_and(|&ready| now < ready)
                    || (category != 0
                        && self
                            .sim
                            .cooldown_state
                            .category
                            .get(&(caster, category))
                            .is_some_and(|&ready| now < ready));
                (!on_cooldown).then_some(entry)
            });
        let Some(entry) = chosen else {
            // No usable emergency potion this tick (owns none of the right subclass, or none
            // restores the wanted resource). Stamp the backoff so the reactive low-HP leaf stops
            // re-running the reclassify scan every tick until the window lapses. A successful quaff
            // instead sets the shared potion category cooldown, which the early return above skips.
            self.sim.cooldown_state.no_emergency_potion.insert(
                caster,
                now + std::time::Duration::from_millis(NO_POTION_BACKOFF_MS),
            );
            return false;
        };
        self.bot_use_item(guid, entry, guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_unit_casting_interruptible(&self, guid: u64) -> bool {
        self.sim.bot_unit_casting_interruptible(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_unit_casting_positive(&self, guid: u64) -> bool {
        self.sim.bot_unit_casting_positive(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_unit_bounding_radius(&self, guid: u64) -> f32 {
        self.sim.bot_unit_bounding_radius(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_cannibalize_corpse_nearby(&self, guid: u64) -> bool {
        self.sim.bot_cannibalize_corpse_nearby(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_party_member_lacking_item(&self, guid: u64, item_ids: &[u32], range: f32) -> u64 {
        self.sim
            .bot_party_member_lacking_item(guid, item_ids, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_unit_creature_rank(&self, guid: u64) -> u8 {
        self.sim.bot_unit_creature_rank(guid)
    }
    fn bot_unit_pack_mates(&self, guid: u64) -> Vec<u64> {
        self.sim.bot_unit_pack_mates(guid)
    }

    fn bot_rebind_home_at_inn(&mut self, guid: u64) -> bool {
        /// Rebind only when the current home is well away from here (cross-zone or >500y), so the
        /// bot's hearth tracks where it actually operates. upstream: `RpgHomeBindTrigger`.
        const MIN_HOME_DIST: f32 = 500.0;
        let bot = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return false;
        };
        let (pos, home) = (player.position, player.home);
        let far = home.map != pos.map || horizontal_distance(&home, &pos) > MIN_HOME_DIST;
        if !far {
            return false;
        }
        let Some(inn) = self.bot_nearest_npc_with_flag(bot, npcflag::INNKEEPER) else {
            return false;
        };
        // `binder_activate` re-validates the innkeeper flag + instance rules, sets `player.home`,
        // persists it, and sends the bind packets.
        self.binder_activate(bot, inn);
        true
    }

    fn bot_activate_area_trigger_here(&mut self, guid: u64) -> bool {
        /// upstream `WithinAreaTrigger`'s containment slack.
        const DELTA: f32 = 0.5;
        let bot = ObjectGuid::from_raw(guid);
        let pos = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) if !player.is_dead() => player.position,
            _ => return false,
        };
        let here = self
            .sim
            .dbc
            .area_trigger_containing(pos.map, pos.x, pos.y, pos.z, DELTA)
            // Teleport portals are deliberate travel (instance entry / cross-continent), not
            // something a grinding bot should walk into and fire — that is the
            // `ReachAreaTriggerAction` / bot-instancing path (Phase-G/H). Treat a portal as "no
            // trigger here" so a wandering bot is never auto-teleported; it still earns exploration
            // credit and tavern rest from the non-teleport triggers it crosses.
            .filter(|id| !self.sim.areatrigger_teleports.contains_key(id));
        // Fire only on the entering edge: re-activating every tick while the bot lingers inside the
        // volume would re-credit exploration and re-arm resting. upstream: `lastAreaTrigger` is set on
        // entry and only re-fires after the bot leaves and re-enters.
        match here {
            Some(id) if self.sim.bot_mirror.area_trigger.get(&bot) != Some(&id) => {
                self.sim.bot_mirror.area_trigger.insert(bot, id);
                self.area_trigger(bot, id);
                true
            }
            Some(_) => false,
            None => {
                self.sim.bot_mirror.area_trigger.remove(&bot);
                false
            }
        }
    }

    fn bot_reveal_gathering_node(&mut self, guid: u64) -> bool {
        /// Herbalism / mining lock-type indices. upstream: `SkillByLockType`.
        const LOCK_TYPE_HERBALISM: u32 = 2;
        const LOCK_TYPE_MINING: u32 = 3;
        const SKILL_HERBALISM: u16 = 182;
        const SKILL_MINING: u16 = 186;
        /// How far a bot spots a node to call out. upstream: `reactDistance` search radius.
        const SEARCH: f32 = 75.0;
        /// A node this close is one the bot would just gather, not "reveal". upstream: skip
        /// `<= gatheringDistance`.
        const NEAR: f32 = 5.0;
        let bot = ObjectGuid::from_raw(guid);
        // Only a grouped bot calls nodes out — it is a heads-up to party-mates. upstream:
        // `if (!bot->GetGroup()) return false`.
        if self.bot_group_members(guid).is_empty() {
            return false;
        }
        let Some(origin) = self.sim.map.get(bot).map(Entity::position) else {
            return false;
        };
        // Only nodes the bot's own profession can actually work. upstream: the lock herb/mining
        // skill gate (`HasSkill && GetSkillValue >= reqSkillValue`).
        let herb = self.bot_get_skill_value(guid, u32::from(SKILL_HERBALISM));
        let mining = self.bot_get_skill_value(guid, u32::from(SKILL_MINING));
        let node = self
            .sim.map
            .entities_near(&origin)
            .into_iter()
            .filter_map(|entity| {
                let Entity::GameObject(go) = entity else {
                    return None;
                };
                if go.go_type != entities::go_type::CHEST {
                    return None;
                }
                let distance = horizontal_distance(&go.position, &origin);
                if !(NEAR..=SEARCH).contains(&distance) {
                    return None;
                }
                let lock_id = go.data.first().copied().unwrap_or(0);
                let workable = lock_id != 0
                    && self.sim.dbc.lock_ways(lock_id).iter().any(|way| {
                        matches!(way,
                            dbc::LockWay::Skill { lock_type, value }
                                if (*lock_type == LOCK_TYPE_HERBALISM && herb >= (*value).max(2))
                                    || (*lock_type == LOCK_TYPE_MINING && mining >= (*value).max(2)))
                    });
                workable.then_some((go.position, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(pos, _)| pos);
        let Some(pos) = node else {
            return false;
        };
        // Ping the party minimap at the node + a spoken heads-up, exactly as a real player would.
        // Skip the `/say` chatter for a connected player's own `.bot self` character.
        // upstream: `ai->Ping(x, y)` + `bot->Say(...)`.
        self.sim
            .script_services
            .world
            .group(bot, GroupRequest::MinimapPing { x: pos.x, y: pos.y });
        if !self.sim.sessions.contains_key(&bot) {
            self.unit_say(guid, "I see a gathering node nearby. Let's grab it.");
        }
        true
    }

    fn bot_clear_unneeded_at_war(&mut self, guid: u64) -> bool {
        /// `REP_HOSTILE` on the 0-hated…7-exalted scale: below it (Hated) the bot stays at war, so
        /// it can still fight a faction that hates it. upstream: `AtWarTrigger` (`rank < REP_HOSTILE`
        /// is skipped).
        const REP_HOSTILE: u8 = 1;
        let bot = ObjectGuid::from_raw(guid);
        // Snapshot the faction ids first; the uncheck pass mutates the flag store.
        let factions: Vec<u32> = match self.sim.map.get(bot) {
            Some(Entity::Player(player)) => player.reputations.keys().copied().collect(),
            _ => return false,
        };
        // A faction the bot is needlessly flagged at-war with: visible, not hidden/forced, at-war,
        // and not Hated. upstream: `AtWarTrigger::IsActive`'s flag + rank gates.
        let needless: Vec<u32> = factions
            .into_iter()
            .filter(|&faction| {
                let flags = self.faction_live_flags(bot, faction);
                flags & FACTION_FLAG_VISIBLE != 0
                    && flags
                        & (FACTION_FLAG_HIDDEN
                            | FACTION_FLAG_INVISIBLE_FORCED
                            | FACTION_FLAG_PEACE_FORCED)
                        == 0
                    && flags & FACTION_FLAG_AT_WAR != 0
                    && self.reputation_rank(bot, faction) >= REP_HOSTILE
            })
            .collect();
        if needless.is_empty() {
            return false;
        }
        // Untick at-war through the list path (honours the invisible/hidden + peace-forced guards).
        // upstream: `NoWarStrategy` → `FactionAction` (source "at war" → removeWar).
        for faction in needless {
            self.set_at_war_by_list(bot, faction, false);
        }
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_nearest_go_by_entry(&self, guid: u64, entry: u32, range: f32) -> u64 {
        self.sim.bot_nearest_go_by_entry(guid, entry, range)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_gameobject_hazards_by_entry(
        &self,
        guid: u64,
        entry: u32,
        range: f32,
    ) -> Vec<(u64, f32, f32, f32)> {
        self.sim.bot_gameobject_hazards_by_entry(guid, entry, range)
    }

    fn bot_has_taxi_route_to(&self, guid: u64, dest_map: u32, x: f32, y: f32, z: f32) -> bool {
        self.sim.bot_has_taxi_route_to(guid, dest_map, x, y, z)
    }

    fn bot_city_elevator_travel(
        &mut self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
    ) -> (u8, Option<(f32, f32, f32)>) {
        let bot = ObjectGuid::from_raw(guid);
        match self.sim.city_elevator_step(guid, x, y, z) {
            CityElevatorStep::NotNeeded => (0, None),
            CityElevatorStep::Disembark { exit: (ex, ey, ez) } => {
                self.disembark_bot_from_elevator(bot, ex, ey, ez);
                (1, None)
            }
            CityElevatorStep::Board {
                elevator,
                platform: (px, py, pz),
                exit_z,
                exit,
            } => {
                // Over this pass's boarding budget: wait on the landing (`3`, as for a car that has
                // not arrived) and board on a later pass. See `MapState::elevator_boardings_left`.
                if self.elevator_boardings_left == 0 {
                    return (3, None);
                }
                self.elevator_boardings_left = self.elevator_boardings_left.saturating_sub(1);
                self.teleport_player(
                    bot,
                    Position {
                        map: self.sim.map_id,
                        zone: 0,
                        x: px,
                        y: py,
                        z: pz,
                        orientation: 0.0,
                    },
                );
                self.track_aboard(bot, Some((elevator.raw(), 0.0, 0.0, 0.5, 0.0)));
                if let Some(ride) = self.sim.transport.elevator_riders.get_mut(&bot) {
                    ride.bot_exit = Some((exit_z, exit));
                }
                if let Some(Entity::Player(p)) = self.sim.map.get_mut(bot) {
                    p.elevator = Some((elevator, 0.0, 0.0, 0.5, 0.0));
                }
                (2, None)
            }
            CityElevatorStep::Riding => (2, None),
            CityElevatorStep::Waiting => (3, None),
            CityElevatorStep::WalkTo { landing } => (4, Some(landing)),
        }
    }

    fn bot_take_taxi_toward(&mut self, guid: u64, dest_map: u32, x: f32, y: f32, z: f32) -> bool {
        // The boardability decision (flight master in reach + a known route to the dest node) is a
        // pure read of resident sim state, shared verbatim with the parallel decide worker so an
        // off-thread follower gets the SAME answer. Only the `activate_taxi` mutation stays here.
        let bot = ObjectGuid::from_raw(guid);
        let Some((master, route)) = self.sim.taxi_plan(guid, dest_map, x, y, z) else {
            return false;
        };
        // A bot dismounts and drops a form a flight master refuses before it talks to one, as a
        // player does. upstream: playerbot `TaxiAction` (`HandleCancelMountAuraOpcode` +
        // `RemoveShapeshift` ahead of `ActivateTaxiPathTo`).
        self.leave_mount_and_form_for_taxi(bot);
        block_on_in_place(taxi_state::activate_taxi(self, bot, master, route, false));
        true
    }

    /// Sets the target and plans the route inline (map thread) — see
    /// [`MapState::bot_set_travel_target`](crate::world::MapState::bot_set_travel_target).
    fn bot_set_travel_target(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32) {
        MapState::bot_set_travel_target(self, guid, map, x, y, z);
    }

    /// Drops the bot's core travel job inline (map thread).
    fn bot_clear_travel_target(&mut self, guid: u64) {
        MapState::bot_clear_travel_target(self, guid);
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_travel_active(&self, guid: u64) -> bool {
        self.sim.bot_travel_active(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_travel_route_exists(&self, guid: u64, dest_map: u32) -> bool {
        self.sim.bot_travel_route_exists(guid, dest_map)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    #[cfg(feature = "bot-debug")]
    fn unit_move_path(&self, guid: u64) -> Vec<(f32, f32, f32)> {
        self.sim.unit_move_path(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    #[cfg(feature = "bot-debug")]
    fn bot_travel_route(&self, guid: u64) -> Option<crate::bot_host::BotTravelRoute> {
        self.sim.bot_travel_route(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_nearest_taxi_node_pos(&self, guid: u64) -> Option<(f32, f32, f32)> {
        self.sim.bot_nearest_taxi_node_pos(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_item_max_stack(&self, item_id: u32) -> u32 {
        self.sim.bot_item_max_stack(item_id)
    }

    fn bot_add_item_to_bags(&mut self, guid: u64, item_id: u32, count: u32) -> u32 {
        match self.give_item_at(ObjectGuid::from_raw(guid), item_id, count, None) {
            Ok(Some(_)) => count,
            _ => 0,
        }
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_equipped_ranged_subclass(&self, guid: u64) -> u32 {
        self.sim.bot_equipped_ranged_subclass(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_ranged_weapon_broken(&self, guid: u64) -> bool {
        self.sim.bot_ranged_weapon_broken(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_equipped_bag_item_ids(&self, guid: u64) -> Vec<u32> {
        self.sim.bot_equipped_bag_item_ids(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_current_ammo_id(&self, guid: u64) -> u32 {
        self.sim.bot_current_ammo_id(guid)
    }

    fn bot_set_ammo(&mut self, guid: u64, item_id: u32) {
        // The same path `CMSG_SET_AMMO` takes, so a bot's selection lands on the entity's
        // `PLAYER_AMMO_ID` and is persisted like a player's: `0` clears, anything else selects.
        self.set_ammo(ObjectGuid::from_raw(guid), item_id);
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pick_potion(&self, level: u32, effect: u32) -> u32 {
        self.sim.bot_pick_potion(level, effect)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pick_food(&self, level: u32, category: u32) -> u32 {
        self.sim.bot_pick_food(level, category)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pick_ammo(&self, level: u32, ammo_subclass: u32) -> u32 {
        self.sim.bot_pick_ammo(level, ammo_subclass)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pick_trade(&self, level: u32) -> u32 {
        self.sim.bot_pick_trade(level)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_item_prototype_quality(&self, item_id: u32) -> u32 {
        self.sim.bot_item_prototype_quality(item_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_spell_info(&self, spell_id: u32) -> Option<crate::bot_host::SpellInfo> {
        self.sim.bot_spell_info(spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_get_skill_value(&self, guid: u64, skill_id: u32) -> u32 {
        self.sim.bot_get_skill_value(guid, skill_id)
    }

    fn bot_set_skill(&mut self, guid: u64, skill_id: u32, value: u32, max: u32) {
        // Reuses the player set-skill path (character_skill persist + skill field update).
        self.set_skill(
            ObjectGuid::from_raw(guid),
            u16::try_from(skill_id).unwrap_or(0),
            u16::try_from(value).unwrap_or(0),
            u16::try_from(max).unwrap_or(0),
        );
    }

    fn bot_clear_skill(&mut self, guid: u64, skill_id: u32) {
        self.unlearn_skill(ObjectGuid::from_raw(guid), skill_id);
    }

    fn bot_update_skills_for_level(&mut self, guid: u64) {
        self.update_skills_for_level(ObjectGuid::from_raw(guid));
    }

    fn bot_learn_spell(&mut self, guid: u64, spell_id: u32) {
        // Reuses the canonical learn path (idempotent, rank back-fill, supersede, SMSG).
        self.learn_spell(ObjectGuid::from_raw(guid), spell_id);
    }

    fn bot_learn_default_spells(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        let (race, class) = (i16::from(player.race), i16::from(player.class));
        let pool = self.sim.pool.clone();
        // The race/class starter spellbook lives in `playercreateinfo_spell` (the same source
        // character creation seeds from).
        let spells: Vec<i32> = block_on_in_place(async {
            sqlx::query_scalar::<_, i32>(
                "SELECT spell FROM vanilla.playercreateinfo_spell WHERE race = $1 AND class = $2",
            )
            .bind(race)
            .bind(class)
            .fetch_all(&pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "loading bot default spells");
            Vec::new()
        });
        for spell in spells {
            self.learn_spell(player_guid, u32::try_from(spell).unwrap_or(0));
        }
    }

    fn bot_learn_class_level_spells(&mut self, guid: u64, include_quest_rewards: bool) {
        self.learn_class_kit(guid, true, include_quest_rewards);
    }

    fn bot_learn_class_quest_spells(&mut self, guid: u64) {
        self.learn_class_kit(guid, false, true);
    }

    fn bot_learn_tradeskill_recipes(&mut self, guid: u64) {
        // The factory one-shot path: learn every qualifying recipe, discarding the count.
        let _ = self.bot_learn_all_trainer_recipes(guid);
    }

    fn bot_learn_all_trainer_recipes(&mut self, guid: u64) -> u32 {
        // 44, not 56 — 56 is `SPELL_EFFECT_SUMMON_PET`. Declared wrong, this gate tested recipe
        // rows for a summon-pet effect and so never fired.
        // upstream: classic/src/game/Spells/SpellEffectDefines.h `SPELL_EFFECT_SKILL_STEP`.
        const SPELL_EFFECT_SKILL_STEP: i64 = 44;
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return 0;
        };
        let level = i32::from(player.level);
        // upstream: PlayerbotFactory::InitTradeSkills' "learn recipes" loop. The recipe table is
        // static world data, so it's loaded once and cached — the runtime trainer chore can call
        // this on every visit without re-hitting the DB on the map thread.
        let (rows, chain) = tradeskill_recipes(&self.sim.pool);

        let mut learned_count = 0_u32;
        for row in rows {
            let learned = resolve_taught_recipes(row);
            let Some(&primary) = learned.first() else {
                continue;
            };
            if primary == 0 {
                continue;
            }
            // `reqlevel` 0 means "use the spell's own level". upstream: loader fallback to spellLevel.
            let req_level = if row.reqlevel > 0 {
                i32::from(row.reqlevel)
            } else {
                i32::try_from(row.spelllevel).unwrap_or(0)
            };
            let req_skill = u16::try_from(row.reqskill).unwrap_or(0);
            // SKILL_STEP in the second effect grants a profession/secondary skill; the bot must
            // already hold that skill (it was assigned in InitTradeSkills) or we skip the row —
            // this is what keeps a bot from picking up a profession it was never given.
            let skill_step = (row.effect2 == SPELL_EFFECT_SKILL_STEP)
                .then(|| u16::try_from(row.effectmiscvalue2).unwrap_or(0))
                .filter(|skill| *skill != 0);
            let reqs = chain.get(&primary).copied().unwrap_or((0, 0));

            // Read-only gate against live state; the borrow ends before we learn.
            let passes = {
                let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
                    return learned_count;
                };
                let known = |spell: u32| player.spells.contains(&spell);
                let skill_value = |skill: u16| {
                    player
                        .skills
                        .iter()
                        .find(|rank| rank.skill == skill)
                        .map_or(0_u32, |rank| u32::from(rank.value))
                };
                !known(primary)
                    && req_level <= level
                    && (req_skill == 0
                        || skill_value(req_skill) >= u32::try_from(row.reqskillvalue).unwrap_or(0))
                    && [row.reqability1, row.reqability2, row.reqability3]
                        .into_iter()
                        .map(|ability| ability.unwrap_or(0))
                        .all(|ability| ability == 0 || known(u32::try_from(ability).unwrap_or(0)))
                    && (reqs.0 == 0 || known(reqs.0))
                    && (reqs.1 == 0 || known(reqs.1))
                    && skill_step
                        .is_none_or(|skill| player.skills.iter().any(|rank| rank.skill == skill))
            };
            if passes {
                for spell in learned {
                    self.learn_spell(player_guid, spell);
                }
                learned_count = learned_count.saturating_add(1);
            }
        }
        learned_count
    }

    fn bot_reset_spells(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        // Clear the learned spellbook in memory (the factory's spell ops are in-memory; the
        // character save reconciles `character_spell`), then re-learn the race/class defaults.
        // upstream: `Player::resetSpells` (remove all, then learn defaults).
        if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) {
            player.spells.clear();
            player.disabled_spells.clear();
        }
        self.bot_learn_default_spells(guid);
    }

    fn bot_reset_all_quests(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        // Drop every quest from the log and clear completed/rewarded status, then wipe the DB
        // rows so a re-rolled bot starts from a clean quest slate.
        // upstream: `PlayerbotFactory::ResetQuests` (clears slots + quest-status map, DELETEs
        // character_queststatus).
        if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) {
            player.quest_log.clear();
            player.completed_quests.clear();
            player.rewarded_repeatable_quests.clear();
        }
        // The in-memory quest slate is already cleared above; the DB wipe needs no result, so
        // fire-and-forget it (ordered on the bot's guid) instead of parking the tick on the delete.
        let pool = self.sim.pool.clone();
        let counter = player_guid.counter();
        crate::persist::submit(u64::from(counter), async move {
            if let Err(err) = entities::delete_all_quests(&pool, counter).await {
                tracing::error!(?err, guid = counter, "wiping bot quests");
            }
        });
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_has_pet(&self, guid: u64) -> bool {
        self.sim.bot_has_pet(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_entry(&self, guid: u64) -> u32 {
        self.sim.bot_pet_entry(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_level(&self, guid: u64) -> u32 {
        self.sim.bot_pet_level(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_has_spell(&self, guid: u64, spell_id: u32) -> bool {
        self.sim.bot_pet_has_spell(guid, spell_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_family(&self, guid: u64) -> u32 {
        self.sim.bot_pet_family(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pet_autocast_candidates(&self, guid: u64) -> Vec<u32> {
        self.sim.bot_pet_autocast_candidates(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_tameable_creatures(&self, guid: u64) -> Vec<u32> {
        self.sim.bot_tameable_creatures(guid)
    }

    fn bot_pet_learn_spell(&mut self, guid: u64, spell_id: u32) {
        // Reuses the trainer-buy pet-learn path (adds to the book + autocast, refreshes the bar,
        // persists). The factory toggles autocast off afterwards for spells like Cower.
        self.pet_learn_spell(ObjectGuid::from_raw(guid), spell_id);
    }

    fn bot_pet_toggle_autocast(&mut self, guid: u64, spell_id: u32, enable: bool) {
        let owner = ObjectGuid::from_raw(guid);
        let Some(pet) = self.sim.controlled.active_pet_of(owner) else {
            return;
        };
        super::pet_ops::pet_spell_autocast(self, owner, pet, spell_id, enable);
    }

    fn bot_create_hunter_pet(&mut self, guid: u64, entry: u32) -> bool {
        let owner = ObjectGuid::from_raw(guid);
        // Mirror summon_player_pet's lead-in (drop any existing pet, spawn a step ahead-left of the
        // owner) but load the template synchronously in-tick so the factory sees the pet at once.
        self.dismiss_pet(owner);
        let Some(position) = self.pet_spawn_position(owner) else {
            return false;
        };
        let counter = self.sim.next_synthetic_guid_counter();
        let scaling = entities::SummonScaling {
            owner_level: Some(self.unit_level(owner)),
            clamp_to_band: false,
            wild_band_bonus: None,
            health_override: None,
        };
        let pool = self.sim.pool.clone();
        let creature = match block_on_in_place(entities::load_summon_template(
            entities::SummonContext {
                pool: &pool,
                dbc: Some(self.sim.dbc.as_ref()),
                rates: &self.sim.config.rate.creature,
            },
            entry,
            counter,
            position,
            scaling,
        )) {
            Ok(Some(creature)) => creature,
            Ok(None) => {
                tracing::warn!(entry, "hunter pet summon of an unknown template");
                return false;
            }
            Err(err) => {
                tracing::error!(entry, ?err, "loading hunter pet template");
                return false;
            }
        };
        self.sim.tamed_entry.insert(owner, entry);
        self.finish_pet_arrival(creature, owner, true, None);
        if !self.sim.controlled.has_active_pet(owner) {
            return false;
        }
        // Persist the freshly created pet. upstream: SavePetToDB(PET_SAVE_AS_CURRENT) in InitPet.
        if let Some(row) = self.snapshot_pet(owner) {
            self.spawn_pet_save(owner, row);
        }
        true
    }

    fn bot_pet_refresh_stats(&mut self, guid: u64) {
        let owner = ObjectGuid::from_raw(guid);
        let Some(pet) = self.sim.controlled.active_pet_of(owner) else {
            return;
        };
        let owner_level = self.unit_level(owner);
        let hunter = matches!(
            self.sim.controlled.get(pet).map(|c| &c.aspect),
            Some(pets::Aspect::HunterPet(_))
        );
        // Hunter pets read the shared entry-1 curve; a warlock minion scales from its own entry.
        // upstream: Pet::InitStatsForLevel.
        let pet_entry = if hunter {
            1
        } else {
            match self.sim.map.get(pet) {
                Some(Entity::Creature(creature)) => creature.entry,
                _ => return,
            }
        };
        let stats = self.sim.pet_levelstats.get(pet_entry, owner_level);
        if let Some(Entity::Creature(creature)) = self.sim.map.get_mut(pet) {
            creature.level = owner_level;
            if let Some(stats) = stats {
                entities::apply_pet_scaling(creature, hunter, stats);
            }
            // upstream: pet->SetHealth(pet->GetMaxHealth()).
            creature.health = creature.max_health;
        }
        // upstream: SetLevel + SetLoyaltyLevel(BEST_FRIEND) + SetPower(HAPPINESS, max) + REACT_DEFENSIVE.
        if let Some(state) = self.sim.controlled.pet_of_mut(owner) {
            state.react = pets::REACT_DEFENSIVE;
            match &mut state.aspect {
                pets::Aspect::HunterPet(hunter_pet) => {
                    hunter_pet.level = owner_level;
                    hunter_pet.happiness = pets::MAX_HAPPINESS;
                    hunter_pet.loyalty_level = pets::LOYALTY_MAX;
                }
                pets::Aspect::SummonPet(summon) => summon.level = owner_level,
                pets::Aspect::Charmed(_) => {}
            }
        }
    }

    fn bot_pet_force_dismiss(&mut self, guid: u64) {
        let owner = ObjectGuid::from_raw(guid);
        let Some(pet) = self.sim.controlled.active_pet_of(owner) else {
            return;
        };
        // The factory's "force dismiss pet to fix missing flags" workaround kills the pet but keeps
        // it registered, so the following InitPetSpells still sees it. upstream: the
        // `pet->SetDeathState(JUST_DIED)` at the tail of InitPet (not a real unsummon).
        if let Some(Entity::Creature(creature)) = self.sim.map.get_mut(pet) {
            creature.health = 0;
        }
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_money(&self, guid: u64) -> u32 {
        self.sim.bot_money(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_account_id(&self, guid: u64) -> u32 {
        self.sim.bot_account_id(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_has_skill(&self, guid: u64, skill_id: u32) -> bool {
        self.sim.bot_has_skill(guid, skill_id)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_highest_known_rank(&self, guid: u64, spell: u32) -> u32 {
        self.sim.bot_highest_known_rank(guid, spell)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_spell_ids(&self, guid: u64) -> Vec<u32> {
        self.sim.bot_spell_ids(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_empty_bag_slots(&self, guid: u64) -> u32 {
        self.sim.bot_empty_bag_slots(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_quest_eligible(&self, guid: u64, quest_id: u32) -> bool {
        self.sim.bot_quest_eligible(guid, quest_id)
    }

    fn bot_set_money(&mut self, guid: u64, amount: u32) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) else {
            return;
        };
        player.money = amount;
        let counter = player_guid.counter();
        let (opcode, body) = update::coinage_update(player_guid, amount);
        self.send_raw(player_guid, opcode, body);
        let pool = self.sim.pool.clone();
        crate::persist::submit(u64::from(counter), async move {
            if let Err(err) = entities::save_money(&pool, counter, amount).await {
                tracing::error!(counter, ?err, "could not persist bot money");
            }
        });
    }

    fn bot_set_level_reset_xp(&mut self, guid: u64, level: u32) {
        let player_guid = ObjectGuid::from_raw(guid);
        let max_level = self.sim.config.server.max_player_level;
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        let (race, class) = (player.race, player.class);
        let level = u8::try_from(level.min(u32::from(max_level)))
            .unwrap_or(1)
            .clamp(1, max_level);
        let pool = self.sim.pool.clone();
        let (stats, base_health, base_mana, next_level_xp) =
            match block_on_in_place(entities::level_up_data(&pool, race, class, level)) {
                Ok(data) => data,
                Err(err) => {
                    tracing::error!(level, ?err, "loading bot set-level stats");
                    return;
                }
            };
        // Zero XP first so apply_level_up's `xp -= next_level_xp` settles at 0 (it is written for an
        // incremental ding; here we set the level directly). upstream: SetLevel + PLAYER_XP = 0.
        if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) {
            player.xp = 0;
        }
        self.apply_level_up(
            player_guid,
            level,
            stats,
            base_health,
            base_mana,
            next_level_xp,
        );
    }

    fn bot_set_reputation(&mut self, guid: u64, faction: u32, value: i32) -> bool {
        if self.sim.dbc.faction_list_index(faction).is_none() {
            return false;
        }
        let player_guid = ObjectGuid::from_raw(guid);
        let current = match self.sim.map.get(player_guid) {
            Some(Entity::Player(player)) => player.reputations.get(&faction).copied().unwrap_or(0),
            _ => return false,
        };
        self.modify_reputation(
            player_guid,
            faction,
            value - current,
            crate::hooks::ReputationSource::Absolute,
        );
        true
    }

    fn bot_remove_all_auras(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        // Remove each aura through the canonical path so its stat/effect modifiers are reverted,
        // not just the bookkeeping cleared. upstream: `Unit::RemoveAllAuras`.
        let spells: Vec<u32> = self
            .sim
            .aura
            .book
            .of(player_guid)
            .iter()
            .map(|aura| aura.spell)
            .collect();
        for spell in spells {
            aura_state::remove_aura(self, player_guid, spell);
        }
    }

    fn bot_reset_talents(&mut self, guid: u64) {
        // `true` refunds the talent cost, matching the factory's `bot->resetTalents(true)`.
        self.reset_talents(ObjectGuid::from_raw(guid), true);
    }

    fn bot_destroy_inventory(&mut self, guid: u64, include_bank: bool) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        // A bank item is a core bank slot / bank-bag container (built-in bag, slots 39..69) or an
        // item inside a bank bag (its container slot is a bank bag, 63..69).
        let is_bank = |bag: u8, slot: u8| -> bool {
            (bag == inventory::BUILTIN_BAG
                && (inventory::BANK_ITEM_START..inventory::BANK_BAG_END).contains(&slot))
                || (inventory::BANK_BAG_START..inventory::BANK_BAG_END).contains(&bag)
        };
        let mut targets: Vec<(u8, u8)> = player
            .items
            .iter()
            .filter(|item| include_bank || !is_bank(item.bag, item.slot))
            .map(|item| (item.bag, item.slot))
            .collect();
        // Destroy bag contents (bag != built-in) before the containers themselves so nothing is
        // orphaned — destroy_item does not cascade.
        targets.sort_by_key(|&(bag, _)| u8::from(bag == inventory::BUILTIN_BAG));
        for (bag, slot) in targets {
            self.destroy_item(player_guid, bag, slot, 0);
        }
    }

    fn bot_store_new_in_best_slots(&mut self, guid: u64, item_id: u32, count: u32) -> bool {
        const ITEM_CLASS_CONTAINER: i16 = 1;
        let player_guid = ObjectGuid::from_raw(guid);
        let pool = self.sim.pool.clone();
        let class: Option<i16> = block_on_in_place(async {
            sqlx::query_scalar::<_, i16>("SELECT class FROM vanilla.item_template WHERE entry = $1")
                .bind(i32::try_from(item_id).unwrap_or(0))
                .fetch_optional(&pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, item_id, "loading item class for best-slot store");
            None
        });
        // A bag prefers an empty equipped bag slot (it expands carrying capacity); everything else
        // goes into the bags. upstream: Player::StoreNewItemInBestSlots.
        if class == Some(ITEM_CLASS_CONTAINER) {
            let empty_slot = match self.sim.map.get(player_guid) {
                Some(Entity::Player(player)) => {
                    (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).find(|slot| {
                        !player
                            .items
                            .iter()
                            .any(|item| item.bag == inventory::BUILTIN_BAG && item.slot == *slot)
                    })
                }
                _ => return false,
            };
            if let Some(slot) = empty_slot {
                return self.bot_equip_new_item_in_slot(guid, slot, item_id, 0);
            }
        }
        self.bot_add_item_to_bags(guid, item_id, count) > 0
    }

    fn bot_save_to_db(&mut self, guid: u64) {
        // The factory's per-mutation persistence already writes each change as it happens; this is
        // the catch-all flush of the remaining live-only state (rest, aura durations, …).
        // upstream: Player::SaveToDB.
        self.persist_player_state(ObjectGuid::from_raw(guid));
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_overworld_taxi_nodes(&self, team: u8) -> Vec<(u32, u32)> {
        self.sim.bot_overworld_taxi_nodes(team)
    }

    fn bot_set_taxi_node(&mut self, guid: u64, node: u32) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) else {
            return;
        };
        if node == 0 || taxi_known(&player.taximask, node) {
            return;
        }
        // The taximask is a bit per 1-based node id. upstream: PlayerTaxi::SetTaximaskNode.
        if let Some(word) = player
            .taximask
            .get_mut(usize::try_from((node - 1) / 32).unwrap_or(0))
        {
            *word |= 1 << ((node - 1) % 32);
        }
        let mask = *player.taximask;
        let (pool, counter) = (self.sim.pool.clone(), player_guid.counter());
        crate::persist::submit(u64::from(counter), async move {
            if let Err(err) = entities::save_taximask(&pool, counter, &mask).await {
                tracing::error!(counter, ?err, "could not persist bot taximask");
            }
        });
    }

    fn bot_learn_quest_rewarded_spells(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        let store = self.sim.quest_store.clone();
        let rewarded: Vec<u32> = match self.sim.map.get(player_guid) {
            // Every quest with `m_rewarded` set, repeatables included.
            Some(Entity::Player(player)) => player
                .completed_quests
                .iter()
                .chain(&player.rewarded_repeatable_quests)
                .copied()
                .collect(),
            _ => return,
        };
        // Fold every rewarded quest's reward spell into the spellbook (the cast spell wins).
        // upstream: Player::learnQuestRewardedSpells.
        for quest_id in rewarded {
            let spell = store.get(quest_id).map_or(0, |quest| {
                if quest.rew_spell_cast != 0 {
                    quest.rew_spell_cast
                } else {
                    quest.rew_spell
                }
            });
            if spell != 0 {
                self.learn_spell(player_guid, spell);
            }
        }
    }

    fn bot_reward_quest_complete(&mut self, guid: u64, quest_id: u32) {
        let player_guid = ObjectGuid::from_raw(guid);
        let store = self.sim.quest_store.clone();
        let Some(quest) = store.get(quest_id) else {
            return;
        };
        let spell = if quest.rew_spell_cast != 0 {
            quest.rew_spell_cast
        } else {
            quest.rew_spell
        };
        // Mark the quest rewarded and grant its reward spell. The reward items/xp/money are wiped by
        // the ClearInventory + level cap that follow in Randomize, so the durable effect of these
        // special-quest rewards is the rewarded marking and the reward spell.
        // upstream: Player::SetQuestStatus(COMPLETE) + Player::RewardQuest.
        if let Some(Entity::Player(player)) = self.sim.map.get_mut(player_guid) {
            player.completed_quests.insert(quest_id);
        }
        if spell != 0 {
            self.learn_spell(player_guid, spell);
        }
        let (pool, counter) = (self.sim.pool.clone(), player_guid.counter());
        crate::persist::submit(u64::from(counter), async move {
            if let Err(err) = entities::save_quest(
                &pool,
                counter,
                quest_id,
                quests::status::COMPLETE,
                [0; 4],
                true,
                0,
            )
            .await
            {
                tracing::error!(counter, quest_id, ?err, "could not persist rewarded quest");
                return;
            }
            if let Err(err) = entities::reward_quest(&pool, counter, quest_id).await {
                tracing::error!(counter, quest_id, ?err, "could not mark quest rewarded");
            }
        });
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_free_talent_points(&self, guid: u64) -> u32 {
        self.sim.bot_free_talent_points(guid)
    }

    fn bot_reset_talents_if_over_budget(&mut self, guid: u64) {
        self.update_free_talent_points(ObjectGuid::from_raw(guid), true);
    }

    fn bot_update_free_talent_points(&mut self, guid: u64) {
        // `false`, matching upstream's bot factory — it does NOT want the over-budget wipe firing
        // while it is mid-build. upstream: PlayerbotFactory.cpp:4492 `bot->UpdateFreeTalentPoints(false)`
        self.update_free_talent_points(ObjectGuid::from_raw(guid), false);
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_class_talents(&self, guid: u64, spec_no: u8) -> Vec<(u32, [u32; 5])> {
        self.sim.bot_class_talents(guid, spec_no)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_kv_get(&self, guid_low: u32, event: &str) -> u32 {
        self.sim.bot_kv_get(guid_low, event)
    }

    fn bot_kv_set(&mut self, guid_low: u32, event: &str, value: u32, valid_in_s: i32) {
        let pool = self.sim.pool.clone();
        let event = event.to_owned();
        let result = block_on_in_place(async {
            sqlx::query(
                "INSERT INTO vanilla.ai_playerbot_random_bots \
                     (owner, bot, event, value, last_change_time, valid_in) \
                 VALUES (0, $1, $2, $3, $4, $5) \
                 ON CONFLICT (owner, bot, event) DO UPDATE SET \
                     value = EXCLUDED.value, \
                     last_change_time = EXCLUDED.last_change_time, \
                     valid_in = EXCLUDED.valid_in",
            )
            .bind(i64::from(guid_low))
            .bind(&event)
            .bind(i64::from(value))
            .bind(unix_seconds())
            .bind(i64::from(valid_in_s.max(0)))
            .execute(&pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, guid_low, event, "writing random-bot KV");
        }
    }

    fn bot_pick_spec_no(&mut self, guid: u64, incremental: bool) -> u32 {
        let guid_low = ObjectGuid::from_raw(guid).counter();
        let stored = self.bot_kv_get(guid_low, "specNo");
        if incremental && stored != 0 {
            return stored - 1;
        }
        // A never-levelled bot logged in for a group need was given the tab of the role asked for
        // (design D21/D26, `shared::first_build`): its first full pass takes that tab, once.
        let pinned =
            pinned_spec_tab(self.bot_kv_get(guid_low, shared::first_build::FIRST_SPEC_KEY));
        let spec = if let Some(tab) = pinned {
            self.bot_kv_set(guid_low, shared::first_build::FIRST_SPEC_KEY, 0, 0);
            tab
        } else {
            // No per-class `specProbability` config here, so split evenly across the three tabs.
            // upstream: InitTalentsTree's weighted `point < p1 ? 0 : ...` pick. The choice is
            // persisted (`specNo` stored as spec+1) so a later incremental re-roll recalls it.
            rand::rng().random_range(0..3_u32)
        };
        self.bot_kv_set(guid_low, "specNo", spec + 1, 0);
        spec
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_get_spec_tab(&self, guid: u64) -> Option<u32> {
        self.sim.bot_get_spec_tab(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn find_dispellable_target(
        &self,
        guid: u64,
        dispel_mask: u8,
        spell_range: f32,
        min_aura_duration_ms: u32,
    ) -> Option<(u64, u32)> {
        self.sim
            .find_dispellable_target(guid, dispel_mask, spell_range, min_aura_duration_ms)
    }

    fn bot_enchant_all_equipment(&mut self, guid: u64) {
        let player_guid = ObjectGuid::from_raw(guid);
        let (class, known): (u8, HashSet<u32>) = match self.sim.map.get(player_guid) {
            Some(Entity::Player(player)) => (player.class, player.spells.iter().copied().collect()),
            _ => return,
        };
        // The enchant spec template id is `class*10 + best talent tab`. upstream:
        // `PlayerbotFactory::EnchantItem` (`tempId = class*10 + GetPlayerSpecTab`).
        let tab = self
            .sim
            .dbc
            .best_talent_tab(class, |id| known.contains(&id));
        let spec = u32::from(class) * 10 + tab;
        // Load this spec's enchant templates synchronously (cold factory path). upstream:
        // `LoadEnchantContainer` (`ai_playerbot_enchants`), filtered to the bot's class+spec.
        let pool = self.sim.pool.clone();
        let (class_i, spec_i) = (i16::from(class), i16::try_from(spec).unwrap_or(0));
        let rows: Vec<(i16, i32)> = block_on_in_place(async {
            sqlx::query_as::<_, (i16, i32)>(
                "SELECT slotid, spellid FROM vanilla.ai_playerbot_enchants \
                 WHERE class = $1 AND spec = $2",
            )
            .bind(class_i)
            .bind(spec_i)
            .fetch_all(&pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "loading bot enchant templates");
            Vec::new()
        });
        if rows.is_empty() {
            return;
        }
        // Apply to each equipped item the template enchant whose `slotid` matches its equip slot.
        // upstream: `ApplyEnchantTemplate` (`SlotId == slot`) → `EnchantItemT`.
        let equipped: Vec<(u8, ObjectGuid)> = match self.sim.map.get(player_guid) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .filter(|item| {
                    item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT
                })
                .map(|item| (item.slot, item.guid))
                .collect(),
            _ => return,
        };
        for (slot, item_guid) in equipped {
            let spell = rows
                .iter()
                .find(|(slotid, _)| u8::try_from(*slotid).unwrap_or(u8::MAX) == slot)
                .map(|&(_, spellid)| u32::try_from(spellid).unwrap_or(0));
            if let Some(spell) = spell.filter(|&s| s != 0) {
                // Reuses the permanent-enchant path: resolve the spell's EFFECT 53 enchant id, set
                // it on the worn item, recompute stats, persist, and send the update.
                // A bot enchanting its own gear is its own enchanter.
                trade_ops::apply_trade_enchant(
                    self,
                    player_guid,
                    player_guid,
                    spell,
                    Some(item_guid),
                );
            }
        }
    }

    fn bot_use_item(&mut self, caster: u64, item_id: u32, target: u64) -> bool {
        let caster = ObjectGuid::from_raw(caster);
        // Locate the bot's copy of the item by template entry, and its first on-use spell
        // (the item store only holds on-use triggers). Then run the full player use path.
        let Some(Entity::Player(player)) = self.sim.map.get(caster) else {
            return false;
        };
        let Some((bag, slot)) = player
            .items
            .iter()
            .find(|item| item.entry == item_id)
            .map(|item| (item.bag, item.slot))
        else {
            return false;
        };
        let Some(spell_index) = self
            .sim
            .item_store
            .get(item_id)
            .and_then(|uses| uses.spells.first())
            .map(|spell| spell.index)
        else {
            return false;
        };
        let target = (target != 0).then(|| ObjectGuid::from_raw(target));
        self.use_item(caster, bag, slot, spell_index, target);
        true
    }

    fn bot_use_item_on_equipped(&mut self, caster: u64, item_id: u32, hand: u8) -> bool {
        let caster = ObjectGuid::from_raw(caster);
        let weapon_slot = match hand {
            0 => inventory::SLOT_MAIN_HAND,
            1 => inventory::SLOT_OFF_HAND,
            _ => return false,
        };
        let Some(Entity::Player(player)) = self.sim.map.get(caster) else {
            return false;
        };
        // The bag copy of the item, the equipped weapon it is aimed at, and the item's first
        // on-use spell; then the full player use path with the weapon as the item target.
        let Some((bag, slot)) = player
            .items
            .iter()
            .find(|item| {
                // Carried: the backpack, or one of the four equipped bags (never the bank).
                let carried = if item.bag == inventory::BUILTIN_BAG {
                    (inventory::BACKPACK_START..inventory::BACKPACK_END).contains(&item.slot)
                } else {
                    (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).contains(&item.bag)
                };
                item.entry == item_id && carried
            })
            .map(|item| (item.bag, item.slot))
        else {
            return false;
        };
        let Some(weapon) = player
            .items
            .iter()
            .find(|item| item.bag == inventory::BUILTIN_BAG && item.slot == weapon_slot)
            .map(|item| item.guid)
        else {
            return false;
        };
        let Some(spell_index) = self
            .sim
            .item_store
            .get(item_id)
            .and_then(|uses| uses.spells.first())
            .map(|spell| spell.index)
        else {
            return false;
        };
        self.use_item_with_targets(caster, bag, slot, spell_index, None, Some(weapon), false);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_group_context(&self, guid: u64) -> Option<crate::bot_host::BotGroupContext> {
        self.sim.bot_group_context(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_group_members(&self, guid: u64) -> Vec<u64> {
        self.sim.bot_group_members(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_group_size(&self, guid: u64) -> u8 {
        self.sim.bot_group_size(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_is_raid(&self, guid: u64) -> bool {
        self.sim.bot_is_raid(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_is_leader(&self, guid: u64) -> bool {
        self.sim.bot_is_leader(guid)
    }

    #[cfg(feature = "playerbots")]
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_real_player_master(&self, guid: u64) -> Option<u64> {
        self.sim.bot_real_player_master(guid)
    }

    #[cfg(feature = "playerbots")]
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_group_has_real_player(&self, guid: u64) -> bool {
        self.sim.bot_group_has_real_player(guid)
    }

    #[cfg(feature = "playerbots")]
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_master_location(&self, guid: u64) -> Option<(u32, f32, f32, f32)> {
        self.sim.bot_master_location(guid)
    }

    #[cfg(feature = "playerbots")]
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_master_follow_aim(&self, guid: u64) -> Option<(u8, u32, f32, f32, f32)> {
        self.sim.bot_master_follow_aim(guid)
    }

    #[cfg(feature = "playerbots")]
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_notices(&self, guid: u64, after_seq: u64) -> Vec<(u64, u8, u64, String)> {
        self.sim.bot_notices(guid, after_seq)
    }

    #[cfg(feature = "playerbots")]
    fn bot_configure(&mut self, config: crate::bot_host::BotCoreConfig) {
        self.sim.bot_travel.config = config;
    }

    #[cfg(feature = "playerbots")]
    fn refresh_cross_map_masters(&mut self) {
        // Pull every followable player's live (map, copy, x, y, z) — each online human and each bot
        // group leader — from the world actor's directory (an in-memory read, not a DB hit) into the
        // per-map cache. Called ONCE per map per ~second by the bot host's reclassify sweep — shared
        // across every bot on the map, never per-bot — so the cost tracks humans online plus bot-led
        // groups, not bot count. This is the cross-map window the per-map tasks otherwise lack.
        // upstream equivalent: PlayerBots reads `GetGroupMaster()->GetPosition()` directly because all
        // maps share one process; our maps are isolated tasks, so we snapshot it here.
        //
        // Polled, never blocked on: the world actor asks a dungeon copy about its encounter while it
        // lets a player in, and a copy blocked on the actor here deadlocked the two, then every map
        // that asked the actor anything after them (live R13 run14, read off a core: map 0 and the
        // copy parked in `bot_master_infos`, the actor in `live_dungeon_copy`).
        if let Some(pending) = self.sim.bot_mirror.masters_pending.as_mut() {
            match pending.try_recv() {
                Ok(rows) => {
                    self.sim.bot_mirror.masters =
                        rows.into_iter().map(|row| (row.guid, row)).collect();
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {}
            }
        }
        self.sim.bot_mirror.masters_pending =
            self.sim.script_services.world.request_bot_master_infos();
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_subgroup(&self, guid: u64) -> u8 {
        self.sim.bot_subgroup(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_raid_target(&self, guid: u64, icon: u8) -> u64 {
        self.sim.bot_raid_target(guid, icon)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_guild(&self, guid: u64) -> Option<(u32, u32)> {
        self.sim.bot_guild(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_guild_names(&self, guid: u64) -> Option<(String, String)> {
        self.sim.bot_guild_names(guid)
    }

    fn bot_give_shared_item(
        &mut self,
        giver: u64,
        receiver: u64,
        item_id: u32,
        count: u32,
    ) -> bool {
        if count == 0 {
            return false;
        }
        let giver_g = ObjectGuid::from_raw(giver);
        let receiver_g = ObjectGuid::from_raw(receiver);
        // The giver must hold `count`, and the receiver must be a player on this map.
        let giver_has = matches!(
            self.sim.map.get(giver_g),
            Some(Entity::Player(p)) if p.count_item(item_id) >= count
        );
        if !giver_has || !matches!(self.sim.map.get(receiver_g), Some(Entity::Player(_))) {
            return false;
        }
        // Add to the receiver first (bag-space checked); only on success remove from the giver, so a
        // full-bags receiver leaves the giver's items untouched. upstream: GuildShareItemAction.
        if self.give_item(receiver_g, item_id, count).is_err() {
            return false;
        }
        self.take_item(giver_g, item_id, count);
        true
    }

    #[cfg(feature = "playerbots")]
    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_pending_trade_offer(&self, guid: u64) -> Option<(u64, u32, u32, bool)> {
        self.sim.bot_pending_trade_offer(guid)
    }

    #[cfg(feature = "playerbots")]
    fn bot_accept_trade_add_discount(&mut self, guid: u64, trader: u64, delta: i32) -> bool {
        /// Discount TTL — upstream `maxRandomBotInWorldTime`; matches the factory KV horizon.
        const TRADE_DISCOUNT_TTL_S: i32 = 15 * 24 * 3600;
        let bot = ObjectGuid::from_raw(guid);
        // Accept completes the trade (the trader already accepted); afterwards the bot has no pending
        // trade. Only a completed exchange folds into the discount (no exploit on a failed transfer).
        trade_ops::accept_trade(self, bot);
        if self.sim.interactions.trades.contains_key(&bot) {
            return false;
        }
        // AddTradeDiscount: discount = clamp(old + delta, ≥ 0), keyed by the trader's guid-low.
        let bot_low = bot.counter();
        let trader_low = ObjectGuid::from_raw(trader).counter();
        let key = format!("trade_discount_{trader_low}");
        let old = self.bot_kv_get(bot_low, &key);
        let updated = u32::try_from((i64::from(old) + i64::from(delta)).max(0)).unwrap_or(u32::MAX);
        self.bot_kv_set(bot_low, &key, updated, TRADE_DISCOUNT_TTL_S);
        true
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn bot_quest_ids(&self, guid: u64) -> Vec<u32> {
        self.sim.bot_quest_ids(guid)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn behind_position(&self, target: u64, distance: f32) -> Option<(f32, f32, f32, f32)> {
        self.sim.behind_position(target, distance)
    }

    /// Delegates to [`MapData`] — the pure-sim read logic lives on the sim state.
    fn spread_position(
        &self,
        center: u64,
        radius: f32,
        idx: u8,
        total: u8,
    ) -> Option<(f32, f32, f32, f32)> {
        self.sim.spread_position(center, radius, idx, total)
    }

    fn can_reach(&self, guid: u64, x: f32, y: f32, z: f32) -> bool {
        let Some(pos) = self
            .sim
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)
        else {
            return false;
        };
        // `can_reach` is a line-of-sight-to-point check (see the World trait doc); resident-tile
        // nav, fail-open with no mesh — same policy as `has_los`.
        match self.nav.as_ref() {
            Some(nav) => nav.line_of_sight_loaded(
                (pos.x, pos.y, pos.z + 2.0),
                (x, y, z + 2.0),
                nav::IGNORE_M2,
            ),
            None => true,
        }
    }

    fn bot_can_pathfind_to(&mut self, guid: u64, x: f32, y: f32, z: f32) -> bool {
        // A CONNECTIVITY check (unlike `can_reach`'s line-of-sight): is there an actual navmesh
        // corridor from the bot to `(x,y,z)`? Used to reject a travel dest that sits on a genuinely
        // unreachable spot — a mob spawned in a disconnected mesh pocket / on a ledge — so a grind
        // bot never commits to a coord it can never walk to. `find_path` returning `None` for two
        // on-mesh points means they are in different connected components: a fact of the (static)
        // mesh, so a global blacklist can cache it forever.
        let Some(pos) = self
            .sim
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)
        else {
            return false;
        };
        let (from, to) = ((pos.x, pos.y, pos.z), (x, y, z));
        match self.nav.as_mut() {
            // Warm the tiles the attempt needs, then ask the one bot predicate the decide pass asks.
            // upstream: PlayerBots `WorldPosition::canPathTo` (`getPathStepFrom`'s
            // `loadMapAndVMaps` first).
            Some(nav) => {
                nav.warm_path(from, to);
                super::bot_can_path(
                    nav.los_view(),
                    &self.sim,
                    ObjectGuid::from_raw(guid),
                    from,
                    to,
                )
            }
            // No nav data: every step is the pathfinding-disabled shortcut, which the chain does not
            // accept, so the bot can path only to where it stands — the decide pass's answer.
            // upstream: `PathFinder::calculate` (`!m_navMesh` → `PATHFIND_NORMAL |
            // PATHFIND_NOT_USING_PATH`) under PlayerBots `WorldPosition::getPathStepFrom`.
            None => super::bot_can_path(
                nav::LosView::empty(),
                &self.sim,
                ObjectGuid::from_raw(guid),
                from,
                to,
            ),
        }
    }

    fn safe_position(&self, guid: u64, radius: f32) -> Option<(f32, f32, f32, f32)> {
        let pos = self
            .sim
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)?;
        let (x, y, z) = self
            .nav
            .as_ref()?
            .random_point_around_resident((pos.x, pos.y, pos.z), radius)?;
        Some((x, y, z, pos.orientation))
    }

    fn bot_unit_aggro_reach(&self, guid: u64, unit: u64) -> f32 {
        self.sim.bot_unit_aggro_reach(guid, unit)
    }

    fn bot_aggro_units_near(&self, guid: u64, x: f32, y: f32, z: f32, radius: f32) -> Vec<u64> {
        self.sim.bot_aggro_units_near(guid, (x, y, z), radius)
    }

    fn bot_under_water(&self, guid: u64) -> bool {
        self.sim
            .bot_under_water(crate::bot_host::MapAccess::los_view(self), guid)
    }

    fn bot_safe_spot_near(
        &self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        margin: f32,
    ) -> Option<(f32, f32, f32)> {
        let nav = self.nav.as_ref()?;
        self.sim.bot_safe_spot_with(
            guid,
            (x, y, z),
            radius,
            margin,
            nav.los_view(),
            |center, r| nav.random_point_around_resident(center, r),
        )
    }

    fn bot_flee_position(&self, guid: u64, min_dist: f32) -> Option<(f32, f32, f32, f32)> {
        /// How many nav points to sample around the bot before scoring. upstream: `FleeManager`
        /// sweeps an angle/distance grid; here a handful of nav-walkable random points stands in
        /// for that grid while reusing the existing `random_point_around_resident` query.
        const SAMPLES: usize = 12;
        /// How far to look for the hostiles a flee runs away from. upstream: the bot's
        /// "possible targets no los" aggro set.
        const ENEMY_SCAN: f32 = 40.0;

        let bot = ObjectGuid::from_raw(guid);
        let origin = self.sim.map.get(bot).map(Entity::position)?;
        let nav = self.nav.as_ref()?;
        // The hostiles to flee from — the totem/LoS-filtered hostile scan. With none nearby there
        // is nothing to optimise against; return None so the caller falls back to a plain safe
        // point (a blind random nav point is fine when no pack is bearing down).
        let enemies: Vec<(f32, f32)> = self
            .units_near(guid, ENEMY_SCAN, true)
            .into_iter()
            .filter_map(|raw| {
                self.sim
                    .map
                    .get(ObjectGuid::from_raw(raw))
                    .map(Entity::position)
            })
            .map(|pos| (pos.x, pos.y))
            .collect();
        if enemies.is_empty() {
            return None;
        }
        // Sample several walkable nav points and keep the one maximising the summed 2D distance to
        // those hostiles — run away from the pack rather than in a blind random direction.
        // upstream: `FleeManager::calculatePossibleDestinations` scoring + `selectOptimalDestination`
        // (`isBetterThan` compares `sumDistance`).
        (0..SAMPLES)
            .filter_map(|_| {
                nav.random_point_around_resident((origin.x, origin.y, origin.z), min_dist)
            })
            .map(|(x, y, z)| {
                let score: f32 = enemies.iter().map(|&(ex, ey)| (x - ex).hypot(y - ey)).sum();
                (score, x, y, z)
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, x, y, z)| (x, y, z, origin.orientation))
    }
}

impl MapState {
    /// The spell the bot would cast to open `object`'s lock: one it knows whose
    /// `SPELL_EFFECT_OPEN_LOCK` names the lock type [`Self::spell_for_lock`] settled on (that call
    /// already applied the skill/level requirement). `None` for a lockless object or one the bot
    /// cannot open. upstream: the client picks this spell for a locked object; the server's
    /// `Spell::EffectOpenLock` matches it by `EffectMiscValue`.
    fn bot_opening_spell(&self, bot: ObjectGuid, object: ObjectGuid) -> Option<u32> {
        /// upstream: classic/src/game/Spells/SpellDefines.h `SPELL_EFFECT_OPEN_LOCK`.
        const SPELL_EFFECT_OPEN_LOCK: i32 = 33;
        let lock_type = self.spell_for_lock(bot, object)?;
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return None;
        };
        player.spells.iter().copied().find(|&known| {
            self.sim.spell_store.get(known).is_some_and(|spell| {
                spell
                    .effect
                    .iter()
                    .zip(&spell.misc_value)
                    .any(|(&effect, &misc)| {
                        effect == SPELL_EFFECT_OPEN_LOCK && misc.cast_unsigned() == lock_type
                    })
            })
        })
    }

    /// The meeting stone within the bot's interaction reach, with its `(minLevel, maxLevel)` band
    /// (`data0` / `data1`). The reach is the very predicate `meetingstone_join` and the use opcode
    /// apply, so a stone found here is one they accept. upstream: `GetGameObjectIfCanInteractWith`.
    pub(super) fn bot_meeting_stone_in_reach(
        &self,
        bot: ObjectGuid,
    ) -> Option<(ObjectGuid, u32, u32)> {
        let origin = self.sim.map.get(bot).map(Entity::position)?;
        self.sim
            .map
            .entities_near(&origin)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::GameObject(go) if go.go_type == entities::go_type::MEETINGSTONE => {
                    Some((go.guid, go.data[0], go.data[1]))
                }
                _ => None,
            })
            .find(|&(stone, ..)| self.within_interaction_distance(bot, stone))
    }

    /// The abilities a class quest's `RewSpellCast` wrapper teaches `player`, or nothing when the
    /// quest should not teach it: the wrapper has no `SPELL_EFFECT_LEARN_SPELL` effect whose spell
    /// the player lacks (already learned — or not a teaching spell at all), or its first taught
    /// spell is a rank-2+ profession specialization (re-learning those is never automatic). Every
    /// learn effect is returned, as casting the wrapper runs `EffectLearnSpell` once per effect
    /// index (Path of Defense teaches Defensive Stance AND Sunder Armor; Taming the Beast teaches
    /// Tame Beast AND Call Pet).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::learnQuestRewardedSpells(Quest const*)`
    /// (the `found` + `GetSpellRank(learned_0) > 1` gates, then `CastSpell(this, spell_id)`).
    pub(super) fn quest_reward_taught_spells(
        &self,
        player: ObjectGuid,
        reward_cast: u32,
    ) -> Vec<u32> {
        /// `SPELL_EFFECT_LEARN_SPELL`. upstream: SharedDefines.h.
        const LEARN_SPELL: i32 = 36;
        let Some(template) = self.sim.spell_store.get(reward_cast) else {
            return Vec::new();
        };
        let Some(Entity::Player(p)) = self.sim.map.get(player) else {
            return Vec::new();
        };
        let taught: Vec<u32> = template
            .effect
            .iter()
            .zip(&template.effect_trigger_spell)
            .filter_map(|(&effect, &trigger)| (effect == LEARN_SPELL).then_some(trigger))
            .collect();
        if !taught.iter().any(|spell| !p.spells.contains(spell)) {
            return Vec::new();
        }
        let learned_0 = template.effect_trigger_spell[0];
        if self.sim.spell_store.spell_rank(learned_0) > 1 {
            return Vec::new();
        }
        taught.into_iter().filter(|&spell| spell != 0).collect()
    }

    /// The nearest live creature with `flag` set in its `npc_flags`, within interaction range of the
    /// bot — the vendor/repairer a bot walks up to before buying, selling, or repairing.
    ///
    /// The generic interaction relation is applied to the candidate exactly where upstream applies
    /// it: the bot picks a nearby NPC itself and then runs `GetNPCIfCanInteractWith` on that one
    /// guid, giving up when it answers null rather than falling through to the next-nearest.
    ///
    /// upstream: the `GetNPCIfCanInteractWith` interaction-distance + flag check
    /// (`PlayerbotAI`'s own `GetNPCIfCanInteractWith` calls) → classic/src/game/Entities/Relations.cpp
    /// `Unit::CanInteract`
    /// Steps a bot off a city elevator onto `(ex, ey, ez)` (snapped to the landing's navmesh
    /// height) and clears its transport attachment. Shared by `bot_city_elevator_travel` and
    /// `update_elevators`'s auto-disembark safety net.
    pub(super) fn disembark_bot_from_elevator(
        &mut self,
        bot: ObjectGuid,
        ex: f32,
        ey: f32,
        ez: f32,
    ) {
        self.track_aboard(bot, None);
        if let Some(Entity::Player(p)) = self.sim.map.get_mut(bot) {
            p.elevator = None;
        }
        let gz = self
            .nav
            .as_mut()
            .and_then(|nav| {
                nav.ensure_loaded(ex, ey);
                nav.height_at(ex, ey, ez)
            })
            // A floor far from the landing's own height is another level (the ground under
            // a mesa-top landing), not this one.
            .filter(|gz| (gz - ez).abs() <= 8.0)
            .unwrap_or(ez);
        self.teleport_player(
            bot,
            Position {
                map: self.sim.map_id,
                zone: 0,
                x: ex,
                y: ey,
                z: gz,
                orientation: 0.0,
            },
        );
    }

    /// If `guid` is currently riding an elevator/transport and a non-travel behaviour asks it to
    /// walk to `(x, y, z)`, step it through `bot_city_elevator_travel` so it disembarks at the
    /// matching floor instead of failing navmesh pathfinding from mid-air forever. Returns `true`
    /// when the elevator step handled this tick (still riding or just stepped off).
    fn bot_step_off_elevator_if_riding(&mut self, guid: u64, x: f32, y: f32, z: f32) -> bool {
        let bot = ObjectGuid::from_raw(guid);
        if !self.sim.transport.elevator_riders.contains_key(&bot) {
            return false;
        }
        let (state, _) = crate::bot_host::MapAccess::bot_city_elevator_travel(self, guid, x, y, z);
        if state == 0 {
            // Non-city transport (e.g. Deeprun Tram): detach cleanly so the bot can move on.
            self.track_aboard(bot, None);
            if let Some(Entity::Player(p)) = self.sim.map.get_mut(bot) {
                p.elevator = None;
            }
            return false;
        }
        true
    }

    pub(super) fn bot_nearest_npc_with_flag(
        &self,
        bot: ObjectGuid,
        flag: u32,
    ) -> Option<ObjectGuid> {
        self.sim
            .bot_nearest_npc_with_flag(bot, flag)
            .filter(|&npc| self.can_interact(bot, npc))
    }

    /// The `(bag, slot)` of the first stack of item template `item_id` in the bot's bags (not a worn
    /// equipment slot), or `None`. The shared "find this item to act on it" lookup behind the bot's
    /// equip / destroy verbs.
    fn bot_bag_item_pos(&self, bot: ObjectGuid, item_id: u32) -> Option<(u8, u8)> {
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return None;
        };
        player
            .items
            .iter()
            .find(|item| {
                item.entry == item_id
                    && !(item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT)
            })
            .map(|item| (item.bag, item.slot))
    }

    /// The quests creature `npc_entry` offers that the bot can currently take (level / class / race /
    /// prerequisites / log-space all satisfied). The shared lookup behind the bot's quest-accept and
    /// questgiver-detection verbs. upstream: `creature_questrelation` ∩ `Player::CanTakeQuest`.
    fn bot_takeable_quests_from(&self, bot: ObjectGuid, npc_entry: u32) -> Vec<u32> {
        self.sim.bot_takeable_quests_from(bot, npc_entry)
    }

    /// The nearest mailbox gameobject within interaction range of the bot, or `None`. A bot must be
    /// at a mailbox to read its inbox. upstream: the `GAMEOBJECT_TYPE_MAILBOX` interaction check.
    fn bot_nearest_mailbox(&self, bot: ObjectGuid) -> Option<ObjectGuid> {
        let origin = self.sim.map.get(bot).map(Entity::position)?;
        self.sim
            .map
            .entities_near(&origin)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::GameObject(object) if object.go_type == entities::go_type::MAILBOX => {
                    // A mailbox names no special reach, so it is the flat `INTERACTION_DISTANCE` —
                    // the same gate a real player's client enforces before it opens the mail UI.
                    self.within_interaction_distance(bot, object.guid)
                        .then_some((object.guid, horizontal_distance(&object.position, &origin)))
                }
                _ => None,
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(guid, _)| guid)
    }

    /// Take the money + item attachment from every inbox mail (`index` `None`) or from the 1-based
    /// `index`-th mail, reusing the real-player take handlers. Returns whether anything was taken.
    async fn bot_collect_mail(&mut self, bot: ObjectGuid, index: Option<u32>) -> bool {
        let Ok(inbox) = mail::load_inbox(&self.sim.pool, bot.counter()).await else {
            return false;
        };
        let mut took = false;
        for (position, row) in inbox.into_iter().enumerate() {
            if let Some(wanted) = index
                && u32::try_from(position)
                    .unwrap_or(u32::MAX)
                    .saturating_add(1)
                    != wanted
            {
                continue;
            }
            if row.money > 0 {
                mail_ops::mail_take_money(self, bot, row.id).await;
                took = true;
            }
            if row.item_guid.is_some() {
                mail_ops::mail_take_item(self, bot, row.id).await;
                took = true;
            }
        }
        took
    }

    /// Returns every item-bearing player-to-player mail in the bot's inbox to its (real-player)
    /// sender, so a random bot a player has mistakenly mailed items to bounces them straight back
    /// instead of pocketing them. Mail another bot account sent, auction/creature mail, and the bot's
    /// own "Item(s) you asked for" COD sends are left alone; money-only mail is also left untouched
    /// (the reference deletes it, destroying the copper — we keep the player's gold rather than
    /// mirror that). No mailbox is required: this is autonomous housekeeping, not a mailbox
    /// interaction. The bounce reuses the expiry reaper's return machinery (reassign the attachment's
    /// owner, then swap sender/receiver and mark it `RETURNED`). Returns whether anything was bounced.
    /// upstream: playerbot `CheckMailAction::Execute` / `CheckMailAction::ProcessMail`.
    async fn bot_return_player_mail(&mut self, bot: ObjectGuid) -> bool {
        let Ok(inbox) = mail::load_inbox(&self.sim.pool, bot.counter()).await else {
            return false;
        };
        let now = now_unix();
        let mut bounced = false;
        for row in inbox {
            // Only bounce an ordinary mail carrying an item — skip money-only mail, auction/creature
            // mail, and the bot's own COD item-sends. upstream: the `ProcessMail` guards (empty
            // items / "Item(s) you asked for" subject / non-`MAIL_NORMAL` / auction stationery).
            let Some(item_guid) = row.item_guid else {
                continue;
            };
            if row.message_type != mail::message_type::NORMAL
                || u8::try_from(row.stationery).unwrap_or(0) == mail::STATIONERY_AUCTION
                || row.subject.contains("Item(s) you asked for")
            {
                continue;
            }
            // Don't bounce mail another (random-bot) account sent — only a real player's item is
            // returned. upstream: the `IsInRandomAccountList(account)` skip.
            match entities::character_is_bot(&self.sim.pool, row.sender).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(?err, mail = row.id, "could not classify mail sender");
                    continue;
                }
            }
            // Hand the attachment back to the sender, then swap the mail over to them, exactly as the
            // expiry reaper's return-to-sender branch does.
            if let Err(err) =
                entities::reassign_mail_item_owner(&self.sim.pool, item_guid, row.sender).await
            {
                tracing::error!(
                    ?err,
                    mail = row.id,
                    "could not return bot mail item to sender"
                );
                continue;
            }
            if let Err(err) =
                mail::return_to_sender(&self.sim.pool, row.id, row.receiver, row.sender, now).await
            {
                tracing::error!(?err, mail = row.id, "could not return bot mail to sender");
                continue;
            }
            bounced = true;
        }
        bounced
    }

    /// Mails one bag item from the bot to `receiver` (a character guid), at a mailbox the bot is
    /// standing at, cash-on-delivery. The attachment is the bot's instance of `item_id`, rejected up
    /// front when soulbound/bind-on-pickup/quest-bound, a conjured consumable, or unsellable. A
    /// random bot never mails money (`money > 0` with no item is refused) and lists the item COD at
    /// its vendor sell price, so a player can't milk free goods out of it. Returns whether the mail
    /// was dispatched. Every bot the native host runs is a random-factory bot with no real-player
    /// master, so the random-bot policy always applies here. upstream: playerbot
    /// `SendMailAction::Execute`.
    async fn bot_send_mail(&mut self, bot: u64, receiver: u64, item_id: u32, _money: u32) -> bool {
        /// `ITEM_CLASS_CONSUMABLE` — the only class a conjured item can be. upstream: ItemPrototype.h.
        const ITEM_CLASS_CONSUMABLE: u8 = 0;
        /// `ITEM_FLAG_CONJURED` — set on mage-conjured food/water. upstream: ItemPrototype.h.
        const ITEM_FLAG_CONJURED: u32 = 0x0000_0002;
        let bot = ObjectGuid::from_raw(bot);
        // A random bot won't hand over money — only sell goods COD — so a money-only request (no
        // item) is refused outright; the requested `money` is ignored. upstream: the
        // `if (randomBot) { Whisper("I cannot send money"); return false; }` money branch.
        if item_id == 0 {
            return false;
        }
        let Some(mailbox) = self.bot_nearest_mailbox(bot) else {
            return false;
        };
        // Resolve the recipient's name — online on this map if possible, else from the character DB.
        let receiver_guid = ObjectGuid::from_raw(receiver);
        let receiver_name = if let Some(Entity::Player(player)) = self.sim.map.get(receiver_guid) {
            player.name.clone()
        } else {
            match entities::find_character_name_by_guid(&self.sim.pool, receiver_guid.counter())
                .await
            {
                Ok(Some(name)) => name,
                Ok(None) => return false,
                Err(err) => {
                    tracing::error!(?err, "could not resolve mail recipient name");
                    return false;
                }
            }
        };
        // Pick the bot's instance of the requested item and decide its COD. Reject a soulbound/bound,
        // conjured, or unsellable attachment up front so the bool result is honest.
        let Some(owned) = self
            .sim
            .map
            .get(bot)
            .and_then(|entity| match entity {
                Entity::Player(player) => player.items.iter().find(|owned| owned.entry == item_id),
                _ => None,
            })
            .map(|owned| (owned.guid, owned.count, owned.dyn_flags))
        else {
            return false;
        };
        let (item_guid, count, dyn_flags) = owned;
        let info = self.sim.loot_state.store.item_info(item_id);
        let bonding = info.map_or(0, |info| info.bonding);
        if dyn_flags & ITEM_DYNFLAG_BINDED != 0 || bonding == 1 || bonding == 4 {
            return false;
        }
        // A random bot won't mail a conjured consumable — it evaporates when its conjurer logs out,
        // so the COD recipient would pay for nothing. upstream: `item->IsConjuredConsumable()`.
        if self
            .sim
            .loot_state
            .store
            .item_template(item_id)
            .is_some_and(|tpl| {
                tpl.item_class == ITEM_CLASS_CONSUMABLE && tpl.flags & ITEM_FLAG_CONJURED != 0
            })
        {
            return false;
        }
        // COD = the vendor sell price × stack; an unsellable item is refused ("it is not for sale").
        // The per-bot `GetBotSellPrice` markup lives in the playerbot crate and isn't reachable from
        // this command-plane seam, so its vendor-price floor is used. upstream:
        // `draft.SetCOD(count * GetBotSellPrice(...))` and the `if (!price) return false`.
        let cod = info.map_or(0, |info| info.sell_price).saturating_mul(count);
        if cod == 0 {
            return false;
        }
        mail_ops::send_mail(
            self,
            bot,
            mailbox,
            &receiver_name,
            "Item(s) you asked for".to_owned(),
            "Here are the item(s) you asked for.".to_owned(),
            item_guid,
            0,
            cod,
        )
        .await;
        true
    }

    /// The remaining portion of `guid`'s in-flight leg as `(waypoints, speed)`: the waypoints start
    /// at the mover's CURRENT interpolated point and run to the route's end, using the same
    /// arc-length interpolation [`Self::update_motion`] uses to place the live position. `None` when
    /// the unit has no in-flight leg, or it has already elapsed (the create then already shows the
    /// unit at the destination).
    ///
    /// Resyncs a unit that entered an observer's view mid-walk: the create-object block carries no
    /// spline (it crashes the 5875 client — see the field-decision note in `build_create`), so the
    /// observer is instead handed a standalone `SMSG_MONSTER_MOVE` for the leg in progress.
    pub(crate) fn bot_move_remaining_leg(&self, guid: ObjectGuid) -> Option<(Vec<Vector3d>, f32)> {
        let mm = self.sim.motion_state.masters.get(&guid)?;
        // The cursor knows its live position and the controls still ahead.
        let remaining: Vec<Vector3d> = mm
            .remaining_path()?
            .into_iter()
            .map(|p| Vector3d {
                x: p.x,
                y: p.y,
                z: p.z,
            })
            .collect();
        // No stored-position prepend: `build_create` now places a mid-leg bot's CREATE at this SAME
        // live cursor (`MotionMaster::current_location`), so the resync leg already starts exactly
        // where the create put the unit. The old prepend animated a catch-up from the staler STORED
        // position up to the cursor — the visible "blink" on entering view (worst on a `.goname` onto a
        // far mover) — which is both unnecessary and wrong once the create and this resend share the
        // cursor. upstream: `WriteCreate` and the monster-move both emit at `ComputePosition()`.
        Some((remaining, mm.spline_speed()?))
    }

    #[cfg(feature = "playerbots")]
    /// Queues a bot for `bg_type` to help a real player's battleground queue pop. Skips a dead bot;
    /// the cross-map registry re-validates the level bracket and ignores a duplicate queue, so a
    /// manager re-dispatch is harmless. upstream: the bot side of `RandomPlayerbotMgr`'s BG-fill.
    pub(crate) fn bot_join_battleground(&mut self, bot: ObjectGuid, bg_type_id: u32) {
        let Some(bg_type) = bg::BattlegroundType::from_id(bg_type_id) else {
            return;
        };
        let alive = self
            .sim
            .map
            .get(bot)
            .is_some_and(|entity| entity.health() > 0 && matches!(entity, Entity::Player(_)));
        if !alive {
            return;
        }
        // A deserter cannot be queued, even by the manager: the registry's join arm has no sight of
        // auras, so the gate is applied here. Without it the fill wave keeps dispatching bots the
        // battleground would refuse, and the bracket the real player is waiting in never fills.
        // upstream: `Player::CanJoinToBattleground`, which every join reaches.
        if self.battleground_deserter_blocked(bot) {
            return;
        }
        self.sim.script_services.world.battleground(
            bot,
            bg::BgRequest::Join {
                bg_type,
                as_group: false,
                client_instance_id: 0,
            },
        );
    }

    /// Picks the most useful reward-choice index for `bot`, matching the non-zero choice ordering
    /// [`Self::questgiver_choose_reward`] indexes. Prefers a usable equip upgrade, then a usable
    /// equippable that is no upgrade, then any other usable item, else the first choice. upstream:
    /// `PlayerBots` `TalkToQuestGiverAction::BestRewards` — `EQUIP` > `BAD_EQUIP` > any usable >
    /// index 0 (the loot-roll usability test stands in for `ItemUsageValue`).
    pub(crate) fn bot_best_reward_choice(
        &self,
        bot: ObjectGuid,
        template: &quests::QuestTemplate,
    ) -> u32 {
        // The non-zero choices, in the order the reward handler enumerates them.
        let choices: Vec<u32> = template
            .rew_choice_item
            .iter()
            .copied()
            .filter(|&item| item != 0)
            .collect();
        // Fewer than two choices: nothing to weigh — the handler grants index 0 either way.
        if choices.len() < 2 {
            return 0;
        }
        let (bot_class, bot_race, bot_level, skills, worn) = {
            let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
                return 0;
            };
            let skills: HashSet<u16> = player.skills.iter().map(|rank| rank.skill).collect();
            let worn: HashMap<u8, u32> = player
                .items
                .iter()
                .filter(|item| {
                    item.bag == inventory::BUILTIN_BAG
                        && item.slot <= inventory::LAST_EQUIPMENT_SLOT
                })
                .map(|item| (item.slot, item.entry))
                .collect();
            (player.class, player.race, player.level, skills, worn)
        };
        let metas = loot_item_metas(
            &self.sim.pool,
            &choices
                .iter()
                .filter_map(|&entry| i32::try_from(entry).ok())
                .collect::<Vec<_>>(),
        );
        let worn_meta = item_quality_levels(
            &self.sim.pool,
            &worn
                .values()
                .filter_map(|&entry| i32::try_from(entry).ok())
                .collect::<Vec<_>>(),
        );
        // Highest rank wins; on a tie the lowest index wins, the same first-of-set tie-break
        // `BestRewards` yields from its ordered `ItemIds`.
        choices
            .iter()
            .enumerate()
            .map(|(index, &entry)| {
                let rank = metas.get(&entry).map_or(0u8, |meta| {
                    reward_choice_rank(
                        bot_class, bot_race, bot_level, &skills, meta, &worn, &worn_meta,
                    )
                });
                (rank, index)
            })
            .min_by_key(|&(rank, index)| (std::cmp::Reverse(rank), index))
            .map_or(0, |(_, index)| u32::try_from(index).unwrap_or(0))
    }
}

#[cfg(test)]
mod bot_guild_invite_tests {
    use super::*;
    use crate::bot_host::MapAccess;
    use crate::world::WorldCommand;
    use crate::world::harness::TestMap;

    /// The recruiting bot's guild.
    const GUILD: u32 = 17;

    /// A guilded officer bot and the unguilded neighbour it is about to recruit.
    fn recruiter_and_neighbour(fixture: &mut TestMap) -> (ObjectGuid, ObjectGuid) {
        let bot = fixture.spawn_player(|player| {
            player.name = "Recruiter".to_owned();
            player.is_bot = true;
            player.guild_id = GUILD;
        });
        let neighbour = fixture.spawn_player(|player| {
            player.name = "Neighbour".to_owned();
        });
        (bot, neighbour)
    }

    /// The guild requests the map pushed at the world registry since the last drain.
    fn guild_requests(fixture: &mut TestMap) -> Vec<GuildRequest> {
        fixture
            .drain_world_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorldCommand::Guild { request, .. } => Some(request),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn bot_guild_invite_sends_the_request_and_records_the_solicitation() {
        let mut fixture = TestMap::new();
        let (bot, neighbour) = recruiter_and_neighbour(&mut fixture);
        assert!(fixture.map().bot_guild_invite(bot.raw(), "Neighbour"));
        assert!(matches!(
            guild_requests(&mut fixture).as_slice(),
            [GuildRequest::Invite { target_name }] if target_name == "Neighbour"
        ));
        // The send itself is what arms the cooldown, so the next bot in the crowd is already too
        // late even though nobody has clicked anything yet.
        let now = fixture.map().sim.now_ms();
        assert!(!fixture.map().sim.bot_mirror.solicits.may_solicit(
            neighbour,
            SolicitSource::Guild(GUILD),
            now
        ));
    }

    #[tokio::test]
    #[cfg(feature = "playerbots")]
    async fn bot_guild_invite_refuses_a_suppressed_target_and_sends_nothing() {
        let mut fixture = TestMap::new();
        let (bot, neighbour) = recruiter_and_neighbour(&mut fixture);
        fixture.map().note_guild_offer(neighbour, GUILD, true);
        let _ = fixture.drain_world_commands();
        // The decide phase reads a snapshot, so a stale `BotIntent::BotGuildInvite` can still land
        // here after the refusal. This seam — not the scan — is what has to hold.
        assert!(!fixture.map().bot_guild_invite(bot.raw(), "Neighbour"));
        assert!(guild_requests(&mut fixture).is_empty());
    }

    #[tokio::test]
    async fn bot_guild_invite_refuses_a_name_that_is_not_on_this_map() {
        let mut fixture = TestMap::new();
        let (bot, _) = recruiter_and_neighbour(&mut fixture);
        assert!(!fixture.map().bot_guild_invite(bot.raw(), "Elsewhere"));
        assert!(guild_requests(&mut fixture).is_empty());
    }
}

/// `bot_cast_spell` turns the bot to a facing-required target before the cast, as
/// `PlayerbotAI::CastSpell` does — the brain's `can_cast` passes facing for exactly that reason —
/// and the apply phase reports whether each recorded cast started.
#[cfg(test)]
mod bot_cast_facing_tests {
    use std::sync::Arc;

    use crate::bot_host::MapAccess;
    use crate::spells::{SpellStore, SpellTemplate};
    use crate::world::bot_decide::BotIntent;
    use crate::world::bot_status::{BotIntentFeedback, CastOutcome, apply_bot_intent_capturing};
    use crate::world::harness::TestMap;

    const STRIKE: u32 = 90_010;
    const RANGE_30: u32 = 4;

    /// A bot facing west with a mob 10 yards east, holding a facing-required spell.
    fn bot_facing_away() -> (TestMap, u64, u64) {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = STRIKE;
        spell.range_index = RANGE_30;
        let mut store = SpellStore::from_templates([spell]);
        store.insert_infront_spell(STRIKE);
        let mut fixture = TestMap::new().with_dbc(|dbc| dbc.push_spell_range(RANGE_30, 0.0, 30.0));
        fixture.map().sim.spell_store = Arc::new(store);
        let bot = fixture.spawn_player(|player| {
            player.is_bot = true;
            player.position.orientation = std::f32::consts::PI;
            player.spells.push(STRIKE);
        });
        let mob = fixture.spawn_creature(|creature| creature.position.x = 10.0);
        (fixture, bot.raw(), mob.raw())
    }

    #[tokio::test]
    async fn a_bot_turns_to_a_facing_required_target_and_the_cast_starts() {
        let (mut fixture, bot, mob) = bot_facing_away();

        let feedback = apply_bot_intent_capturing(
            fixture.map(),
            BotIntent::BotCastSpell {
                caster: bot,
                spell_id: STRIKE,
                target: mob,
            },
        );

        assert!(
            matches!(
                feedback,
                Some(BotIntentFeedback::Cast(CastOutcome {
                    spell_id: STRIKE,
                    started: true,
                    ..
                }))
            ),
            "the cast must start once the bot has turned: {feedback:?}"
        );
        let facing = fixture
            .map()
            .unit_position(bot)
            .map(|(_, _, _, o)| o)
            .expect("bot");
        assert!(facing.abs() < 1e-3, "the bot faces east now, got {facing}");
    }

    #[tokio::test]
    async fn a_refused_cast_is_reported_back_as_not_started() {
        let (mut fixture, bot, mob) = bot_facing_away();
        // A spell the bot does not know: `begin_cast` drops it.
        let feedback = apply_bot_intent_capturing(
            fixture.map(),
            BotIntent::BotCastSpell {
                caster: bot,
                spell_id: STRIKE + 1,
                target: mob,
            },
        );
        assert!(matches!(
            feedback,
            Some(BotIntentFeedback::Cast(CastOutcome { started: false, .. }))
        ));
    }
}

/// The talent tab a never-levelled bot's first factory pass was pinned to take
/// ([`shared::first_build::FIRST_SPEC_KEY`], stored as tab + 1 like `specNo`), `None` when there is
/// no live pin and the tab is rolled. upstream: `PlayerbotFactory::InitTalentsTree`'s `specNo`,
/// chosen instead of rolled for a bot logged in to play a role.
fn pinned_spec_tab(stored: u32) -> Option<u32> {
    (1..=3).contains(&stored).then(|| stored - 1)
}

#[cfg(test)]
mod pinned_spec_tab_tests {
    use super::pinned_spec_tab;

    /// A pin of protection (tab 2, stored 3) is the tab the factory builds; no pin rolls.
    #[test]
    fn a_pinned_tab_is_taken_and_no_pin_rolls() {
        assert_eq!(pinned_spec_tab(3), Some(2));
        assert_eq!(pinned_spec_tab(1), Some(0));
        assert_eq!(pinned_spec_tab(0), None);
        assert_eq!(pinned_spec_tab(4), None, "not a tab");
    }
}

/// What a bot says when a non-GM's `summon` finds no meeting stone (or innkeeper) at either end: the
/// lines upstream's four failed searches tell the requester, in their order. `inns` is
/// `SummonAtInnkeepersEnabled`; `hearth_ready` whether the bot's hearthstone could have served an
/// innkeeper summon. upstream: `SummonAction::SummonUsingGos` / `SummonUsingNpcs`'s `TellPlayerNoFacing`
/// lines.
fn summon_refusal_lines(inns: bool, hearth_ready: bool) -> Vec<&'static str> {
    let mut lines = vec!["There is no meeting stone near you"];
    if inns {
        lines.push(if hearth_ready {
            "There are no innkeepers near you"
        } else {
            "My hearthstone is not ready"
        });
    }
    lines.push("There is no meeting stone nearby");
    if inns {
        lines.push("There are no innkeepers nearby");
    }
    lines
}

impl MapState {
    /// Whether a meeting stone, and whether a living innkeeper, stand within `range` of `who` — the
    /// summon aids `SummonAction` searches for. upstream: `SummonUsingGos` (`GAMEOBJECT_TYPE_
    /// MEETINGSTONE`) / `SummonUsingNpcs` (`UNIT_NPC_FLAG_INNKEEPER`) over `sightDistance`.
    fn summon_aids_near(&self, who: ObjectGuid, range: f32) -> (bool, bool) {
        let Some(origin) = self.sim.map.get(who).map(Entity::position) else {
            return (false, false);
        };
        let mut aids = (false, false);
        for entity in self.sim.map.entities_near(&origin) {
            if horizontal_distance(&entity.position(), &origin) > range {
                continue;
            }
            match entity {
                Entity::GameObject(go) if go.go_type == entities::go_type::MEETINGSTONE => {
                    aids.0 = true;
                }
                Entity::Creature(creature)
                    if creature.npc_flags & npcflag::INNKEEPER != 0 && creature.health > 0 =>
                {
                    aids.1 = true;
                }
                _ => {}
            }
        }
        aids
    }

    /// The requester's side of a non-GM cross-map bot `summon` ([`MapCommand::SummonFetchAtStone`]):
    /// with a meeting stone (or, `inn_ok`, an innkeeper) beside `requester`, say hello as the bot and
    /// have the bot's map far-teleport it here; otherwise tell the requester, as the bot, that there
    /// is none. The reverse summon (the requester to a stone by the bot) is not tried across maps —
    /// this task cannot see the bot's surroundings.
    #[cfg(feature = "playerbots")]
    pub(crate) fn summon_fetch_at_stone(
        &mut self,
        bot: ObjectGuid,
        bot_map: &super::MapHandle,
        requester: ObjectGuid,
        inn_ok: bool,
    ) {
        let config = self.sim.bot_travel.config;
        let Some(there) = self.sim.map.get(requester).map(Entity::position) else {
            return;
        };
        let (stone, inn) = self.summon_aids_near(requester, config.sight_distance);
        let say = |map: &Self, line: &str| {
            let (opcode, body) =
                chat_wire::ChatSpeaker::from_unit(wire::server::chat::CHAT_MSG_WHISPER, bot)
                    .plain(line);
            map.send_raw(requester, opcode, body);
        };
        if stone || (inn && inn_ok) {
            say(self, "Hello!");
            bot_map.summon_far(bot, there, self.sim.instance_id);
            return;
        }
        for line in summon_refusal_lines(config.summon_at_innkeepers, inn_ok)
            .into_iter()
            .take_while(|line| line.ends_with("near you") || line.starts_with("My hearthstone"))
        {
            say(self, line);
        }
    }
}

/// A non-GM's `summon` needs a meeting stone (or innkeeper) unless `NonGmFreeSummon` is on; a GM's
/// never does. upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/
/// UseMeetingStoneAction.cpp `SummonAction::Execute` (:75-103)
#[cfg(all(test, feature = "playerbots"))]
mod summon_gate_tests {
    use shared::ObjectGuid;

    use crate::bot_host::MapAccess;
    use crate::entities::Entity;
    use crate::world::harness::TestMap;

    /// `(fixture, requester, bot)`: the requester at the origin, the bot 300 y off.
    fn world(gm_level: u8) -> (TestMap, ObjectGuid, ObjectGuid) {
        let mut fixture = TestMap::new();
        let requester = fixture.spawn_player(|p| {
            p.gm_level = gm_level;
            p.position.x = 0.0;
            p.position.y = 0.0;
        });
        let bot = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.position.x = 300.0;
            p.position.y = 0.0;
        });
        (fixture, requester, bot)
    }

    fn bot_x(fixture: &mut TestMap, bot: ObjectGuid) -> f32 {
        fixture
            .map()
            .sim
            .map
            .get(bot)
            .map(Entity::position)
            .map_or(f32::NAN, |p| p.x)
    }

    /// The whisper lines `who` received.
    fn heard(fixture: &mut TestMap, who: ObjectGuid) -> Vec<String> {
        fixture
            .drain_packets(who)
            .iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_MESSAGECHAT =>
                {
                    wire::server::chat::read_chat_line(body)
                        .ok()
                        .map(|line| line.message)
                }
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_players_summon_without_a_meeting_stone_is_refused_with_the_reason() {
        let (mut fixture, requester, bot) = world(0);
        let _ = fixture.drain_packets(requester);
        assert!(
            !fixture
                .map()
                .bot_summon_to_player(bot.raw(), requester.raw())
        );
        assert!(
            (bot_x(&mut fixture, bot) - 300.0).abs() < 1e-3,
            "the bot stays"
        );
        let said = heard(&mut fixture, requester);
        assert!(
            said.iter()
                .any(|line| line == "There is no meeting stone near you"),
            "{said:?}"
        );
    }

    #[tokio::test]
    async fn a_meeting_stone_by_the_player_brings_the_bot() {
        let (mut fixture, requester, bot) = world(0);
        fixture.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::MEETINGSTONE;
            object.position.x = 5.0;
            object.position.y = 0.0;
        });
        let _ = fixture.drain_packets(requester);
        assert!(
            fixture
                .map()
                .bot_summon_to_player(bot.raw(), requester.raw())
        );
        assert!(
            bot_x(&mut fixture, bot).abs() < 1e-3,
            "the bot is at the requester"
        );
        assert!(heard(&mut fixture, requester).contains(&"Hello!".to_owned()));
    }

    #[tokio::test]
    async fn a_gm_or_the_free_summon_knob_needs_no_stone() {
        let (mut fixture, requester, bot) = world(3);
        assert!(
            fixture
                .map()
                .bot_summon_to_player(bot.raw(), requester.raw())
        );
        assert!(
            bot_x(&mut fixture, bot).abs() < 1e-3,
            "a GM summons outright"
        );

        let (mut fixture, requester, bot) = world(0);
        fixture.map().sim.bot_travel.config.non_gm_free_summon = true;
        assert!(
            fixture
                .map()
                .bot_summon_to_player(bot.raw(), requester.raw())
        );
        assert!(
            bot_x(&mut fixture, bot).abs() < 1e-3,
            "NonGmFreeSummon summons outright"
        );
    }

    /// A bot in the air — live (R9 dl6): the tank logged in on a flight it had been on at logout —
    /// lands at its summoner: the flight is interrupted, not resumed from the summoner's side.
    #[tokio::test]
    async fn a_summoned_bot_in_flight_lands_at_its_summoner() {
        let (mut fixture, requester, bot) = world(3);
        let waypoint = |x: f32| dbc::TaxiWaypoint {
            index: 0,
            path: 1,
            map: 0,
            x,
            y: 0.0,
            z: 60.0,
        };
        fixture.map().sim.transport.taxi_flights.insert(
            bot,
            crate::world::taxi_state::TaxiFlight {
                routes: Vec::new(),
                spline: vec![waypoint(300.0), waypoint(2_500.0)],
                arrivals: vec![0, 1_000],
                location_index: 0,
                launched: tokio::time::Instant::now(),
            },
        );
        assert!(
            fixture
                .map()
                .bot_summon_to_player(bot.raw(), requester.raw())
        );
        assert!(
            !fixture.map().sim.transport.taxi_flights.contains_key(&bot),
            "the flight is over"
        );
        assert!(bot_x(&mut fixture, bot).abs() < 1e-3, "at the summoner");
    }
}

impl MapState {
    /// The radius of the ring a bot routing past hostile `creature` keeps clear of: that creature's
    /// level-scaled aggro reach against a bot of `bot_level`, from the creature's OWN detection range
    /// (a script's `SetDetectionRange` override, else its template's `Detection`).
    ///
    /// upstream: `SetAvoidAreaAction` placing avoid zones at `Unit::GetAttackDistance`, whose base is
    /// classic/src/game/Entities/Creature.h `Creature::GetDetectionRange` (`m_detectionRange`).
    fn bot_avoid_radius(&self, creature: ObjectGuid, creature_level: u8, bot_level: u8) -> f32 {
        aggro_radius_with(
            self.sim.creature_detection_range(creature),
            self.sim.config.rate.creature.aggro,
            0,
            bot_level,
            creature_level,
        )
    }
}

#[cfg(test)]
mod bot_avoid_radius_tests {
    use crate::world::harness::TestMap;

    #[tokio::test]
    async fn the_avoid_ring_honours_a_creatures_detection_range_override() {
        let mut fixture = TestMap::new();
        let mob = fixture.spawn_creature(|creature| creature.level = 10);
        let template = fixture.map().bot_avoid_radius(mob, 10, 10);
        assert!(
            (template - 18.0).abs() < 1e-3,
            "template default: {template}"
        );
        // A script widened this one creature's sight (`Creature::SetDetectionRange`).
        fixture
            .map()
            .sim
            .detection_range_overrides
            .insert(mob, 30.0);
        let widened = fixture.map().bot_avoid_radius(mob, 10, 10);
        assert!(
            (widened - 30.0).abs() < 1e-3,
            "the ring follows the override, got {widened}"
        );
    }
}

/// The `n`th candidate of a fixed spiral round `center` within `r` (bearing steps of ~0.7 rad, ten
/// radii out to `r`), advancing `n` — the arrival search's stand-in for a navmesh sample when the
/// destination's tiles are not resident yet. A bot logging in on a freshly opened map (the first
/// human just arrived: every tile still loads on demand) drew no sample at all, so the clear-spot
/// search found nothing and left it where it was — in a mine full of kobolds, dead four seconds
/// after login (`UPSTREAM_BUGS` U183). The caller ground-snaps the point it keeps.
fn arrival_ring_point(center: (f32, f32, f32), r: f32, n: &mut u16) -> (f32, f32, f32) {
    *n = n.wrapping_add(1);
    let a = f32::from(*n) * 0.7;
    let d = (f32::from(*n % 10) + 1.0) * r / 10.0;
    (center.0 + d * a.cos(), center.1 + d * a.sin(), center.2)
}

impl MapState {
    /// Where a bot teleported to `(x, y, z)` on this map lands: the clear walkable point nearest
    /// it, out of every hostile creature's aggro reach plus a margin, within
    /// `ARRIVAL_CLEAR_RADIUS` — the requested point when that is clear or nothing clear is found.
    /// The population model and the random manager draw their destinations from creature spawn
    /// points of the bot's level (the teleport cache), so a bot arrived ON a mob, in its camp, and
    /// was dead within seconds (`UPSTREAM_BUGS` U183).
    #[cfg(feature = "playerbots")]
    pub(super) fn bot_teleport_arrival(
        &self,
        bot: ObjectGuid,
        (x, y, z): (f32, f32, f32),
    ) -> (f32, f32, f32) {
        /// How far (yards) from a teleport destination a clear arrival point is sought.
        const ARRIVAL_CLEAR_RADIUS: f32 = 50.0;
        /// The yards past a mob's aggro reach the arrival keeps.
        const ARRIVAL_MARGIN: f32 = 5.0;
        let nav = self.nav.as_ref();
        let mut ring = 0_u16;
        self.sim
            .bot_safe_spot_preferring(
                bot.raw(),
                (x, y, z),
                ARRIVAL_CLEAR_RADIUS,
                ARRIVAL_MARGIN,
                (x, y, z),
                crate::bot_host::MapAccess::los_view(self),
                |center, r| {
                    nav.and_then(|n| n.random_point_around_resident(center, r))
                        .or_else(|| Some(arrival_ring_point(center, r, &mut ring)))
                },
            )
            .unwrap_or((x, y, z))
    }

    /// Move a bot that just logged in (and is not yet sent to anyone) to the clear walkable point
    /// nearest its login spot when that spot is inside a hostile mob's aggro reach — the same
    /// arrival rule as a bot teleport (`BotDispatchOp::Teleport`). A dead bot, a spot already clear
    /// or no clear point found leaves it where it is (`UPSTREAM_BUGS` U183).
    pub(super) fn bot_login_clear_of_aggro(&mut self, bot: ObjectGuid) {
        /// How far (yards) from the login spot a clear point is sought.
        const LOGIN_CLEAR_RADIUS: f32 = 50.0;
        /// The yards past a mob's aggro reach the arrival keeps.
        const LOGIN_MARGIN: f32 = 5.0;
        let Some(Entity::Player(player)) = self.sim.map.get(bot) else {
            return;
        };
        if player.is_dead() {
            return;
        }
        let at = player.position;
        let nav = self.nav.as_ref();
        let mut ring = 0_u16;
        let Some((x, y, z)) = self.sim.bot_safe_spot_preferring(
            bot.raw(),
            (at.x, at.y, at.z),
            LOGIN_CLEAR_RADIUS,
            LOGIN_MARGIN,
            (at.x, at.y, at.z),
            crate::bot_host::MapAccess::los_view(self),
            |center, r| {
                nav.and_then(|n| n.random_point_around_resident(center, r))
                    .or_else(|| Some(arrival_ring_point(center, r, &mut ring)))
            },
        ) else {
            return;
        };
        if (x - at.x).hypot(y - at.y) < 1.0 {
            return;
        }
        let z = self.object_allowed_position_z(bot, x, y, z);
        let Some(Entity::Player(mut player)) = self.sim.map.remove(bot) else {
            return;
        };
        player.position = Position { x, y, z, ..at };
        self.ensure_grid_loaded_at_enter(x, y, Instant::now());
        self.sim.map.add(Entity::Player(player));
    }
}

#[cfg(test)]
mod bot_safe_spot_tests {
    use crate::world::harness::TestMap;

    /// A player template (an Alliance player, enemies: monsters) and a monster template whose
    /// enemies are players — `(template, faction, group, friends, enemies)`.
    const PLAYER_FT: u32 = 1;
    const MONSTER_FT: u32 = 14;

    /// The population model and the random manager teleport a bot onto a creature spawn point of
    /// its level. The arrival is shifted to the clear point nearest the destination, out of every
    /// hostile's aggro reach; a destination already clear is kept as asked (`UPSTREAM_BUGS` U183).
    #[tokio::test]
    async fn a_teleport_arrival_on_a_mob_moves_out_of_its_reach() {
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(PLAYER_FT, 1, 0b0011, 0b0010, 0b1000);
            dbc.push_faction_template(MONSTER_FT, 14, 0b1000, 0, 0b0001);
        });
        let bot = fixture.spawn_player(|p| {
            p.level = 10;
            p.charm_faction = Some(PLAYER_FT);
        });
        let mob = fixture.spawn_creature(|c| {
            c.level = 10;
            c.faction = MONSTER_FT;
            c.position.x = 100.0;
            c.position.y = 0.0;
        });
        let map = fixture.map();
        let reach = map.sim.bot_unit_aggro_reach(bot.raw(), mob.raw());
        assert!(reach > 18.0, "the mob aggroes on the bot: {reach}");
        // A walkable ring every 5 yards round the destination stands in for the navmesh.
        let mut step = 0_u16;
        let sampler = |center: (f32, f32, f32), r: f32| {
            step += 1;
            let a = f32::from(step) * 0.7;
            let d = (f32::from(step % 10) + 1.0) * r / 10.0;
            Some((center.0 + d * a.cos(), center.1 + d * a.sin(), center.2))
        };
        let landed = map
            .sim
            .bot_safe_spot_preferring(
                bot.raw(),
                (100.0, 0.0, 0.0),
                50.0,
                5.0,
                (100.0, 0.0, 0.0),
                nav::LosView::empty(),
                sampler,
            )
            .expect("a clear point exists round the mob");
        assert!(
            (landed.0 - 100.0).hypot(landed.1) > reach + 5.0,
            "out of the mob's reach: {landed:?}"
        );

        // A destination already clear is kept.
        let clear = map
            .sim
            .bot_safe_spot_preferring(
                bot.raw(),
                (300.0, 0.0, 0.0),
                50.0,
                5.0,
                (300.0, 0.0, 0.0),
                nav::LosView::empty(),
                |_, _| None,
            )
            .expect("the destination itself is clear");
        assert_eq!(clear, (300.0, 0.0, 0.0));
    }

    /// A bot logging in on a map whose navmesh tiles are not resident yet (the first human just
    /// opened it) inside a mob's reach is still moved clear of it: with no nav sample to draw, the
    /// search used to find nothing and leave it standing in the camp (the live capture: a level-9
    /// bot dead in a kobold mine four seconds after login).
    #[tokio::test]
    async fn a_bot_logging_in_on_a_mob_is_moved_clear_even_with_no_navmesh() {
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(PLAYER_FT, 1, 0b0011, 0b0010, 0b1000);
            dbc.push_faction_template(MONSTER_FT, 14, 0b1000, 0, 0b0001);
        });
        let bot = fixture.spawn_player(|p| {
            p.level = 9;
            p.is_bot = true;
            p.charm_faction = Some(PLAYER_FT);
            p.position.x = 100.0;
        });
        let mob = fixture.spawn_creature(|c| {
            c.level = 9;
            c.faction = MONSTER_FT;
            c.position.x = 102.0;
        });
        let map = fixture.map();
        assert!(map.nav.is_none(), "the fixture has no navmesh");
        let reach = map.sim.bot_unit_aggro_reach(bot.raw(), mob.raw());
        assert!(reach > 10.0, "the mob aggroes on the bot: {reach}");

        map.bot_login_clear_of_aggro(bot);

        let at = map
            .sim
            .map
            .get(bot)
            .map(crate::entities::Entity::position)
            .expect("the bot is on the map");
        assert!(
            (at.x - 102.0).hypot(at.y) > reach + 5.0,
            "out of the mob's reach: ({}, {})",
            at.x,
            at.y
        );
    }

    /// The bot's scan of what it could fight holds NEUTRAL mobs too — the yellow wolves and boars a
    /// starting zone's quests ask for — and not friendly ones. upstream: `PossibleTargetsValue`
    /// (every unit not friendly) over `AnyUnfriendlyUnitInObjectRangeCheck`.
    #[tokio::test]
    async fn the_unfriendly_scan_holds_neutral_mobs_but_not_friendly_ones() {
        /// A neutral beast: no friends, no enemies.
        const NEUTRAL_FT: u32 = 32;
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(PLAYER_FT, 1, 0b0011, 0b0010, 0b1000);
            dbc.push_faction_template(MONSTER_FT, 14, 0b1000, 0, 0b0001);
            dbc.push_faction_template(NEUTRAL_FT, 32, 0, 0, 0);
        });
        let bot = fixture.spawn_player(|p| p.charm_faction = Some(PLAYER_FT));
        let wolf = fixture.spawn_creature(|c| {
            c.faction = NEUTRAL_FT;
            c.position.x = 10.0;
        });
        let kobold = fixture.spawn_creature(|c| {
            c.faction = MONSTER_FT;
            c.position.x = 12.0;
        });
        let guard = fixture.spawn_creature(|c| {
            c.faction = PLAYER_FT;
            c.position.x = 14.0;
        });
        let map = fixture.map();
        let unfriendly = map.sim.units_near_los(bot.raw(), 50.0, true, &|_, _| true);
        assert!(unfriendly.contains(&wolf.raw()), "the neutral wolf");
        assert!(unfriendly.contains(&kobold.raw()), "the hostile kobold");
        assert!(!unfriendly.contains(&guard.raw()), "not the friendly guard");
    }

    /// A `HeightMap` over a scratch tile flooded everywhere: ground 20 yards under a surface at 0,
    /// over the whole tile (world x and y in -533..0).
    fn flooded() -> terrain::HeightMap {
        let root =
            std::env::temp_dir().join(format!("omangos-safe-spot-lake-{}", std::process::id()));
        let dir = root.join("maps").join("0");
        std::fs::create_dir_all(&dir).expect("creating the scratch map directory");
        let tile = terrain::HeightTile::from_grids(
            vec![-20.0; 129 * 129],
            vec![-20.0; 128 * 128],
            vec![1; 16 * 16],
            terrain::LiquidGrids {
                kinds: vec![terrain::LIQUID_WATER; 16 * 16],
                show: vec![0xFF; 128 * 128 / 8],
                heights: vec![0.0; 129 * 129],
            },
        )
        .expect("the grids are the documented lengths");
        let mut bytes = Vec::new();
        tile.write(&mut bytes).expect("serialising the tile");
        std::fs::write(dir.join("32_32.map"), &bytes).expect("writing the tile");
        terrain::HeightMap::new(root.join("maps"), 0)
    }

    /// A lake bed is out of every mob's reach, and no place to wait or rest: a bot standing there
    /// drowns (the live deaths — a mage and a priest rested at the bottom of Crystal Lake, never in
    /// combat). The clear-spot search keeps no point under water, and the bot on the bed reads as
    /// under water.
    #[tokio::test]
    async fn the_clear_spot_search_never_keeps_a_point_under_water() {
        let mut fixture = TestMap::new();
        fixture.map().sim.height = flooded();
        let bot = fixture.spawn_player(|p| {
            p.position.x = -200.0;
            p.position.y = -200.0;
            p.position.z = -20.0;
        });
        let map = fixture.map();
        // Load the tile, as the live map has by the time a bot stands on it.
        let _ = map.liquid_status(-200.0, -200.0, -20.0, 2.0);
        assert!(
            map.sim.bot_under_water(nav::LosView::empty(), bot.raw()),
            "the bot on the lake bed is under water"
        );
        let mut n = 0_u16;
        let spot = map.sim.bot_safe_spot_preferring(
            bot.raw(),
            (-200.0, -200.0, -20.0),
            30.0,
            5.0,
            (-200.0, -200.0, -20.0),
            nav::LosView::empty(),
            |center, r| Some(super::arrival_ring_point(center, r, &mut n)),
        );
        assert_eq!(spot, None, "every candidate is on the lake bed");
    }

    /// The camp test a questing bot makes walking up to its spot reads the map round the SPOT, not
    /// the bot's own scan: a hostile 95 yards from the bot (past its sight, or behind a mine's
    /// wall) is found at the spot; a creature that would not aggro is not.
    #[tokio::test]
    async fn the_mobs_round_a_far_spot_are_read_off_the_map() {
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.push_faction_template(PLAYER_FT, 1, 0b0011, 0b0010, 0b1000);
            dbc.push_faction_template(MONSTER_FT, 14, 0b1000, 0, 0b0001);
        });
        let bot = fixture.spawn_player(|p| {
            p.level = 10;
            p.charm_faction = Some(PLAYER_FT);
        });
        let kobold = fixture.spawn_creature(|c| {
            c.level = 10;
            c.faction = MONSTER_FT;
            c.position.x = 95.0;
        });
        let _friend = fixture.spawn_creature(|c| {
            c.level = 10;
            c.faction = PLAYER_FT;
            c.position.x = 100.0;
        });
        let map = fixture.map();
        assert_eq!(
            map.sim
                .bot_aggro_units_near(bot.raw(), (100.0, 0.0, 0.0), 45.0),
            vec![kobold.raw()]
        );
        assert!(
            map.sim
                .bot_aggro_units_near(bot.raw(), (300.0, 0.0, 0.0), 45.0)
                .is_empty(),
            "nothing round an empty spot"
        );
    }
}

/// `bot_use_item_on_equipped` — a rogue's poison aimed at its own weapon (D25 §6).
#[cfg(test)]
mod bot_use_item_on_equipped_tests {
    use std::sync::Arc;

    use crate::bot_host::MapAccess;
    use crate::entities::OwnedItem;
    use crate::inventory;
    use crate::items::{ItemUse, ItemUseSpell, ItemUseStore};
    use crate::world::harness::TestMap;

    /// Instant Poison and its on-use enchant spell.
    const POISON: u32 = 6_947;
    const POISON_SPELL: u32 = 8_679;
    const SWORD: u32 = 2_131;

    /// A bot carrying the poison at `(bag, slot)`, with a main-hand sword when `armed`.
    fn rogue(poison_at: (u8, u8), armed: bool) -> (TestMap, u64) {
        let mut fixture = TestMap::new();
        fixture.map().sim.item_store = Arc::new(ItemUseStore::from_rows(
            [(
                POISON,
                ItemUse {
                    spells: vec![ItemUseSpell {
                        index: 0,
                        spell: POISON_SPELL,
                        charges: -1,
                        cooldown_ms: -1,
                        category: 0,
                        category_cooldown_ms: -1,
                        no_delay: false,
                    }],
                    equip_spells: Vec::new(),
                    combat_spells: Vec::new(),
                },
            )],
            [],
        ));
        let guid = fixture.spawn_player(|player| {
            player.is_bot = true;
            let mut poison = OwnedItem::test_dummy(9_001);
            poison.entry = POISON;
            (poison.bag, poison.slot) = poison_at;
            player.items.push(poison);
            if armed {
                let mut sword = OwnedItem::test_dummy(9_002);
                sword.entry = SWORD;
                sword.slot = inventory::SLOT_MAIN_HAND;
                player.items.push(sword);
            }
        });
        (fixture, guid.raw())
    }

    #[tokio::test]
    async fn a_carried_poison_is_used_on_the_main_hand() {
        let (mut fixture, guid) = rogue((inventory::BUILTIN_BAG, inventory::BACKPACK_START), true);
        assert!(fixture.map().bot_use_item_on_equipped(guid, POISON, 0));
    }

    #[tokio::test]
    async fn no_weapon_in_the_hand_no_use() {
        let (mut fixture, guid) = rogue((inventory::BUILTIN_BAG, inventory::BACKPACK_START), false);
        assert!(!fixture.map().bot_use_item_on_equipped(guid, POISON, 0));
        assert!(!fixture.map().bot_use_item_on_equipped(guid, POISON, 1));
    }

    #[tokio::test]
    async fn a_poison_in_the_bank_is_not_used() {
        let (mut fixture, guid) = rogue((inventory::BUILTIN_BAG, inventory::BANK_ITEM_START), true);
        assert!(!fixture.map().bot_use_item_on_equipped(guid, POISON, 0));
    }
}

/// The town-life seams (design D24): greeting a passer-by, sitting, and where the humans are.
#[cfg(test)]
mod town_life_seam_tests {
    use crate::bot_host::MapAccess;
    use crate::world::Entity;
    use crate::world::bot_decide::{BotIntent, apply_bot_intent};
    use crate::world::harness::TestMap;

    /// A bot and a human five yards apart, with `/hello` (`TEXTEMOTE_HELLO` 55 → the wave
    /// animation 3) in `EmotesText.dbc`.
    fn bot_and_human() -> (TestMap, u64, crate::world::ObjectGuid) {
        use wow_dbc::vanilla_tables::{emotes::EmotesKey, emotes_text};
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.emotes_text.rows.push(emotes_text::EmotesTextRow {
                id: emotes_text::EmotesTextKey::new(55),
                name: "HELLO".to_owned(),
                emote: EmotesKey::new(3),
                emote_text_data: [0; 16],
            });
        });
        let bot = fixture.spawn_player(|player| player.is_bot = true);
        let human = fixture.spawn_player(|player| player.position.x = 5.0);
        (fixture, bot.raw(), human)
    }

    #[tokio::test]
    async fn a_bot_greets_a_new_human_once_with_a_hello_emote_and_its_line() {
        let (mut fixture, bot, human) = bot_and_human();
        let _ = fixture.drain_packets(human);
        apply_bot_intent(
            fixture.map(),
            BotIntent::BotGreetNearbyPlayer {
                guid: bot,
                line: "Well met!".to_owned(),
            },
        );
        let heard = fixture.sent_opcodes(human);
        assert!(heard.contains(&wire::opcodes::SMSG_TEXT_EMOTE), "{heard:?}");
        assert!(
            heard.contains(&wire::opcodes::SMSG_MESSAGECHAT),
            "{heard:?}"
        );

        // The same human, still here: no second greeting.
        assert!(!fixture.map().bot_greet_nearby_player(bot, "Well met!"));
        assert!(
            !fixture
                .sent_opcodes(human)
                .contains(&wire::opcodes::SMSG_TEXT_EMOTE)
        );
    }

    #[tokio::test]
    async fn a_greeting_without_a_line_is_only_the_emote() {
        let (mut fixture, bot, human) = bot_and_human();
        let _ = fixture.drain_packets(human);
        assert!(fixture.map().bot_greet_nearby_player(bot, ""));
        let heard = fixture.sent_opcodes(human);
        assert!(heard.contains(&wire::opcodes::SMSG_TEXT_EMOTE));
        assert!(
            !heard.contains(&wire::opcodes::SMSG_MESSAGECHAT),
            "{heard:?}"
        );
    }

    #[tokio::test]
    async fn a_bot_sits_down_and_stands_up() {
        let (mut fixture, bot, _) = bot_and_human();
        apply_bot_intent(
            fixture.map(),
            BotIntent::BotSetStandState {
                guid: bot,
                state: 1,
            },
        );
        let state = |fixture: &mut TestMap| match fixture
            .map()
            .sim
            .map
            .get(crate::world::ObjectGuid::from_raw(bot))
        {
            Some(Entity::Player(p)) => p.stand_state,
            _ => u8::MAX,
        };
        assert_eq!(state(&mut fixture), 1);
        assert!(fixture.map().bot_set_stand_state(bot, 0));
        assert_eq!(state(&mut fixture), 0);
    }

    /// A seated bot that is sent walking stands up first (the live stall: a warlock that drank at
    /// the entrance followed the group in still seated, and the led pull waited on it forever).
    #[tokio::test]
    async fn a_seated_bot_stands_up_when_it_is_sent_walking() {
        let (mut fixture, bot, _) = bot_and_human();
        assert!(fixture.map().bot_set_stand_state(bot, 1));
        let state = |fixture: &mut TestMap| match fixture
            .map()
            .sim
            .map
            .get(crate::world::ObjectGuid::from_raw(bot))
        {
            Some(Entity::Player(p)) => p.stand_state,
            _ => u8::MAX,
        };
        assert_eq!(state(&mut fixture), 1, "seated");

        crate::bot_host::MapAccess::move_to(fixture.map(), bot, 10.0, 0.0, 0.0);

        assert_eq!(state(&mut fixture), 0, "up and walking");
    }

    /// A seated human is never stood up by the server: only the bots' walks do that.
    #[tokio::test]
    async fn a_seated_human_is_not_stood_up_by_a_server_walk() {
        let (mut fixture, _, human) = bot_and_human();
        fixture.map().set_stand_state(human, 1, false);
        crate::bot_host::MapAccess::move_to(fixture.map(), human.raw(), 10.0, 0.0, 0.0);
        let state = match fixture.map().sim.map.get(human) {
            Some(Entity::Player(p)) => p.stand_state,
            _ => u8::MAX,
        };
        assert_eq!(state, 1);
    }

    #[tokio::test]
    async fn only_the_humans_zones_are_reported() {
        let (mut fixture, _, _) = bot_and_human();
        assert_eq!(
            fixture.map().human_player_zone_ids().len(),
            1,
            "one human, the bot excluded"
        );
    }
}

#[cfg(test)]
mod get_a_group_seam_tests {
    use crate::bot_host::MapAccess;
    use crate::world::harness::TestMap;
    use crate::world::{GroupRequest, MeetingStoneRequest, ObjectGuid, WorldCommand};

    /// A level-`level` bot standing at a meeting stone serving levels 17-26 (the Deadmines).
    fn bot_at_stone(level: u8) -> (TestMap, ObjectGuid) {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|player| {
            player.is_bot = true;
            player.level = level;
        });
        fixture.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::MEETINGSTONE;
            object.data[0] = 17;
            object.data[1] = 26;
            object.data[2] = 1581;
            object.position.x = 1.0;
        });
        (fixture, bot)
    }

    fn stone_joins(fixture: &mut TestMap) -> Vec<(ObjectGuid, u32)> {
        fixture
            .drain_world_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorldCommand::MeetingStone {
                    player,
                    request: MeetingStoneRequest::Join { area_id, .. },
                } => Some((player, area_id)),
                _ => None,
            })
            .collect()
    }

    /// upstream: a bot queues through `LFGQueue::GetDungeonsForPlayer`, which drops a stone whose
    /// band does not hold the bot's level.
    #[tokio::test]
    async fn a_bot_at_a_stone_queues_only_inside_its_level_band() {
        let (mut fixture, bot) = bot_at_stone(20);
        let _ = fixture.drain_world_commands();
        assert!(fixture.map().bot_use_meeting_stone(bot.raw()));
        assert_eq!(stone_joins(&mut fixture), vec![(bot, 1581)]);

        let (mut fixture, bot) = bot_at_stone(40);
        let _ = fixture.drain_world_commands();
        assert!(!fixture.map().bot_use_meeting_stone(bot.raw()));
        assert!(stone_joins(&mut fixture).is_empty());
    }

    /// upstream: `LfgJoinAction::JoinLFG` → `sLFGMgr.AddToQueue(bot, area)` — no stone in reach.
    #[tokio::test]
    async fn a_bot_queues_remotely_for_a_dungeon() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|player| player.is_bot = true);
        let _ = fixture.drain_world_commands();
        assert!(fixture.map().bot_lfg_join(bot.raw(), 1581));
        assert_eq!(stone_joins(&mut fixture), vec![(bot, 1581)]);
    }

    /// The requester invites the bot (as their own packet would), then the bot accepts — in that
    /// order on the one world channel; a raid conversion goes first when asked for.
    #[tokio::test]
    async fn joining_a_requesters_group_is_their_invite_then_the_bots_accept() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|player| {
            player.is_bot = true;
            player.name = "Botty".to_owned();
        });
        let human = fixture.spawn_player(|_| {});
        let _ = fixture.drain_world_commands();
        assert!(
            fixture
                .map()
                .bot_join_group_of(bot.raw(), human.raw(), true)
        );
        let groups: Vec<(ObjectGuid, GroupRequest)> = fixture
            .drain_world_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorldCommand::Group { player, request } => Some((player, request)),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                groups.as_slice(),
                [
                    (p0, GroupRequest::ConvertToRaid),
                    (p1, GroupRequest::Invite { target_name }),
                    (p2, GroupRequest::Accept),
                ] if *p0 == human && *p1 == human && target_name == "Botty" && *p2 == bot
            ),
            "{} group requests",
            groups.len()
        );
    }
}

/// A class quest's reward is a "Teach X" wrapper spell: what the bot learns from it is the ability
/// the wrapper's `SPELL_EFFECT_LEARN_SPELL` effects carry, never the wrapper itself.
/// upstream: `Player::learnQuestRewardedSpells(Quest const*)`.
#[cfg(test)]
mod quest_reward_spell_tests {
    use std::sync::Arc;

    use crate::spells::{SpellStore, SpellTemplate};
    use crate::world::harness::TestMap;

    const LEARN_SPELL: i32 = 36;

    fn teacher(id: u32, taught: &[u32]) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        for ((effect, trigger), &learned) in spell
            .effect
            .iter_mut()
            .zip(spell.effect_trigger_spell.iter_mut())
            .zip(taught)
        {
            *effect = LEARN_SPELL;
            *trigger = learned;
        }
        spell
    }

    fn ability(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell
    }

    fn map_with(spells: Vec<SpellTemplate>, known: &[u32]) -> (TestMap, ObjectGuid) {
        let mut fixture = TestMap::new();
        fixture.map().sim.spell_store = Arc::new(SpellStore::from_templates(spells));
        let known = known.to_vec();
        let bot = fixture.spawn_player(move |player| {
            player.is_bot = true;
            player.spells.extend(known);
        });
        (fixture, bot)
    }

    use super::ObjectGuid;

    #[tokio::test]
    async fn a_warlock_quest_reward_teaches_summon_imp_not_the_teach_wrapper() {
        // Quest 1470 "Piercing the Veil": RewSpellCast 7763 "Teach Summon Imp" → 688.
        let (mut fixture, bot) = map_with(vec![teacher(7763, &[688]), ability(688)], &[]);
        assert_eq!(
            fixture.map().quest_reward_taught_spells(bot, 7763),
            vec![688]
        );
    }

    #[tokio::test]
    async fn every_learn_effect_of_the_wrapper_is_taught() {
        // Quest 1498 "Path of Defense": 8121 teaches Defensive Stance (71) AND Sunder Armor (7386).
        let (mut fixture, bot) = map_with(
            vec![teacher(8121, &[71, 7386]), ability(71), ability(7386)],
            &[],
        );
        assert_eq!(
            fixture.map().quest_reward_taught_spells(bot, 8121),
            vec![71, 7386]
        );
    }

    #[tokio::test]
    async fn a_reward_whose_abilities_are_all_known_teaches_nothing() {
        let (mut fixture, bot) = map_with(vec![teacher(7763, &[688]), ability(688)], &[688]);
        assert!(
            fixture
                .map()
                .quest_reward_taught_spells(bot, 7763)
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_reward_that_is_not_a_teaching_spell_teaches_nothing() {
        // Quest 8250 "Magecraft": a teleport cast, no learn effect.
        let (mut fixture, bot) = map_with(vec![ability(12509)], &[]);
        assert!(
            fixture
                .map()
                .quest_reward_taught_spells(bot, 12509)
                .is_empty()
        );
    }
}

impl MapState {
    /// Teach the bot its class kit: the class-trainer spells its level allows (when `trainer`) and
    /// the class quests' reward spells. Silvermoon bots pay their trainers, so the free level-up and
    /// login passes run with `trainer` off and only the quest kit is handed out.
    /// upstream: `PlayerbotFactory::InitAvailableSpells` (`learnClassLevelSpells`)
    pub(super) fn learn_class_kit(
        &mut self,
        guid: u64,
        trainer: bool,
        include_quest_rewards: bool,
    ) {
        let player_guid = ObjectGuid::from_raw(guid);
        let Some(Entity::Player(player)) = self.sim.map.get(player_guid) else {
            return;
        };
        let (class, race, level) = (player.class, player.race, player.level);
        let (class_i, level_i) = (i16::from(class), i16::from(level));
        let pool = self.sim.pool.clone();
        // Class-trainer spells available at the bot's level (template-keyed preferred, else the
        // trainer's own entry rows). A trainer entry is often a "Learn X" spell whose `LEARN_SPELL`
        // effect (36) grants the real ability — so resolve each to the spell it actually TEACHES
        // (`effecttriggerspellN`), falling back to the entry itself when it isn't a learn-spell.
        // Learning the raw teacher id instead left bots knowing "Learn Bloodrage" but not Bloodrage
        // (its whole trainer kit missing). upstream: `learnClassLevelSpells` learns
        // `TrainerSpell.learnedSpell`, the loader's resolved taught spell — mirrors the tradeskill
        // path's `resolve_taught_recipes`.
        let trainer_sql = "SELECT DISTINCT (CASE \
              WHEN st.effect1 = 36 AND st.effecttriggerspell1 <> 0 THEN st.effecttriggerspell1 \
              WHEN st.effect2 = 36 AND st.effecttriggerspell2 <> 0 THEN st.effecttriggerspell2 \
              WHEN st.effect3 = 36 AND st.effecttriggerspell3 <> 0 THEN st.effecttriggerspell3 \
              ELSE t.spell END)::int AS spell \
            FROM ( \
            SELECT tt.spell, tt.reqlevel FROM vanilla.npc_trainer_template tt \
              JOIN plugins.creature_template_all c ON c.trainertemplateid = tt.entry \
              WHERE c.trainertype = 0 AND c.trainerclass = $1 AND c.trainertemplateid <> 0 \
            UNION ALL \
            SELECT nt.spell, nt.reqlevel FROM vanilla.npc_trainer nt \
              JOIN plugins.creature_template_all c ON c.entry = nt.entry \
              WHERE c.trainertype = 0 AND c.trainerclass = $1 AND c.trainertemplateid = 0 \
            ) t JOIN vanilla.spell_template st ON st.id = t.spell WHERE t.reqlevel <= $2";
        let trainer: Vec<i32> = if trainer {
            block_on_in_place(async {
                sqlx::query_scalar::<_, i32>(trainer_sql)
                    .bind(class_i)
                    .bind(level_i)
                    .fetch_all(&pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid, "loading class trainer spells");
                Vec::new()
            })
        } else {
            Vec::new()
        };
        // Class-quest reward spells the bot qualifies for (the C++ "convenience" set);
        // `include_quest_rewards` admits the level-60+ ones. Only `RewSpellCast` counts here (the
        // spell the quest CASTS on the player), and that spell is a "Teach X" wrapper whose
        // `SPELL_EFFECT_LEARN_SPELL` effects carry the real abilities — so resolve it, never learn
        // the wrapper itself. Learning the wrapper id is how every warlock bot came to know "Teach
        // Summon Imp" (7763) but not Summon Imp (688), and why no bot of any class had its quest
        // kit (Voidwalker, Defensive Stance, Tame Beast, Bear Form, the first totems, Poisons).
        let class_bit = 1_i32 << u32::from(class.saturating_sub(1));
        let race_bit = 1_i32 << u32::from(race.saturating_sub(1));
        let quest_sql = "SELECT rewspellcast FROM vanilla.quest_template \
            WHERE rewspellcast <> 0 \
              AND requiredclasses <> 0 AND (requiredclasses & $1) <> 0 \
              AND (requiredraces = 0 OR (requiredraces & $2) <> 0) \
              AND minlevel <= $3 AND ($4 OR minlevel < 60)";
        let quest: Vec<i32> = block_on_in_place(async {
            sqlx::query_scalar::<_, i32>(quest_sql)
                .bind(class_bit)
                .bind(race_bit)
                .bind(level_i)
                .bind(include_quest_rewards)
                .fetch_all(&pool)
                .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, guid, "loading class quest-reward spells");
            Vec::new()
        });
        for spell in trainer {
            self.learn_spell(player_guid, u32::try_from(spell).unwrap_or(0));
        }
        for reward_cast in quest {
            let taught = self
                .quest_reward_taught_spells(player_guid, u32::try_from(reward_cast).unwrap_or(0));
            for spell in taught {
                self.learn_spell(player_guid, spell);
            }
        }
    }
}

/// Stopping a moving bot tells every client watching it — its own player's included — to halt
/// where it stands, instead of leaving them to run its last leg out.
#[cfg(test)]
mod stop_moving_tests {
    use crate::bot_host::MapAccess;
    use crate::entities::Entity;
    use crate::world::harness::TestMap;

    fn has_leg(fixture: &mut TestMap, who: shared::ObjectGuid) -> bool {
        fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&who)
            .is_some_and(crate::motion::motion_master::MotionMaster::has_spline)
    }

    #[tokio::test]
    async fn stopping_a_moving_bot_sends_the_halt() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|player| player.is_bot = true);
        // No navmesh here: the bot walks the straight line.
        fixture.map().sim.ignore_mmap.insert(bot);
        let at = fixture
            .map()
            .sim
            .map
            .get(bot)
            .map(Entity::position)
            .expect("the bot is on the map");
        let dest = wire::Vector3d {
            x: at.x - 20.0,
            y: at.y,
            z: at.z,
        };
        fixture.map().start_bot_move(bot, dest, &[]);
        assert!(has_leg(&mut fixture, bot), "fixture: the bot is under way");
        let _ = fixture.drain_packets(bot);

        MapAccess::stop_moving(fixture.map(), bot.raw());

        assert!(
            fixture
                .sent_opcodes(bot)
                .contains(&wire::opcodes::SMSG_MONSTER_MOVE),
            "the halt reaches the bot's own client"
        );
        assert!(!has_leg(&mut fixture, bot));
    }
}
