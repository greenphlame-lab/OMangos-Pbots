//! Read-only inspection API (the `inspect` feature) — the `WorldInspectService`-facing census
//! and entity/bot snapshot methods, extracted from [`MapState`](super::MapState).
//!
//! These serve the loopback `WorldInspectService` gRPC (backing the omangos-mcp and bot-inspector)
//! on RPC demand, off the 20 Hz tick. The whole cluster is `#[cfg(feature = "inspect")]`, so the
//! module is gated at its `mod` declaration; the bot-brain half (list / snapshot / subscribe / push)
//! is further `#[cfg(feature = "bot-debug")]`. Inherent `impl MapState` methods span files freely;
//! this is a byte-identical block move (no `self` rename). See docs/inspection.md.

use super::MapState;
#[cfg(feature = "bot-debug")]
use super::{BotSubscriber, mpsc};
use super::{Entity, ObjectGuid, distance_3d};

#[cfg(feature = "inspect")]
impl MapState {
    /// Counts the resident entities by kind: `(players, creatures, gameobjects)`.
    fn entity_census(&self) -> (u32, u32, u32) {
        let mut players = 0u32;
        let mut creatures = 0u32;
        let mut gameobjects = 0u32;
        for entity in self.sim.map.iter() {
            match entity {
                Entity::Player(_) => players += 1,
                Entity::Creature(_) => creatures += 1,
                Entity::GameObject(_) => gameobjects += 1,
            }
        }
        (players, creatures, gameobjects)
    }

    /// How many bots this map's host owns (`0` when no bot host is installed) — the census bot
    /// count. Reads no brain state, so it is on `inspect`, not `bot-debug`.
    fn inspect_bot_count(&self) -> u32 {
        self.bot_host.as_ref().map_or(0, |host| {
            u32::try_from(host.bot_count()).unwrap_or(u32::MAX)
        })
    }

    /// This map's owned-bot directory rows (empty when no bot host is installed). `bot-debug` only.
    #[cfg(feature = "bot-debug")]
    pub(crate) fn inspect_list_bots(&self) -> Vec<crate::inspect::BotSummary> {
        self.bot_host
            .as_ref()
            .map(|host| host.list_bots())
            .unwrap_or_default()
    }

    /// A sectioned brain snapshot for bot `guid`, or `None` when this map's host does not own it.
    /// `bot-debug` only.
    #[cfg(feature = "bot-debug")]
    pub(crate) fn inspect_snapshot_bot(
        &self,
        guid: u64,
        sections: crate::inspect::BotSections,
    ) -> Option<crate::inspect::BotBrainSnapshot> {
        self.bot_host.as_ref()?.snapshot_bot(guid, sections)
    }

    /// This map's one-line inspection summary (census + bot count + name/kind from `Map.dbc`).
    pub(crate) fn inspect_map_summary(&self) -> crate::inspect::MapSummary {
        let (player_count, creature_count, _gameobjects) = self.entity_census();
        let bot_count = self.inspect_bot_count();
        crate::inspect::MapSummary {
            map_id: self.sim.map_id,
            instance_id: self.sim.instance_id,
            is_overworld: self.sim.dbc.map_instance_type(self.sim.map_id).unwrap_or(0) == 0,
            name: self
                .sim
                .dbc
                .map_internal_name(self.sim.map_id)
                .map(str::to_lowercase)
                .unwrap_or_default(),
            player_count,
            creature_count,
            bot_count,
        }
    }

    /// This map's detailed inspection census: entities by kind, tick latency and the command-queue
    /// backlog (`queue_depth`, supplied by the caller from the map task's pending-command count).
    pub(crate) fn inspect_map_detail(
        &self,
        tick_metrics: &crate::tick_metrics::TickMetrics,
        queue_depth: u32,
    ) -> crate::inspect::MapDetail {
        let (player_count, creature_count, gameobject_count) = self.entity_census();
        let bot_count = self.inspect_bot_count();
        let (tick_p50_ms, tick_p99_ms, tick_max_ms) = tick_metrics.world_percentiles_ms();
        crate::inspect::MapDetail {
            map_id: self.sim.map_id,
            instance_id: self.sim.instance_id,
            player_count,
            creature_count,
            gameobject_count,
            dynobject_count: u32::try_from(self.sim.dynobj.objects.count()).unwrap_or(u32::MAX),
            corpse_count: u32::try_from(self.sim.corpse.corpses.len()).unwrap_or(u32::MAX),
            bot_count,
            tick_p50_ms,
            tick_p99_ms,
            tick_max_ms,
            queue_depth,
            dormant_creatures: u32::try_from(self.sim.respawn.dormant_creatures.len())
                .unwrap_or(u32::MAX),
            dormant_objects: u32::try_from(self.sim.respawn.dormant_objects.len())
                .unwrap_or(u32::MAX),
            creature_variants: u32::try_from(
                self.sim
                    .spawns
                    .creature_variants
                    .values()
                    .map(Vec::len)
                    .sum::<usize>(),
            )
            .unwrap_or(u32::MAX),
            gameobject_variants: u32::try_from(
                self.sim
                    .spawns
                    .gameobject_variants
                    .values()
                    .map(Vec::len)
                    .sum::<usize>(),
            )
            .unwrap_or(u32::MAX),
            loot_entries: u32::try_from(self.sim.loot_state.loot.len()).unwrap_or(u32::MAX),
        }
    }

    /// The entity-kind discriminant for [`crate::inspect::EntityView::kind`]: `0` player, `1`
    /// creature, `2` gameobject (the live map carries no dynobject/corpse entities in its grid).
    fn entity_kind(entity: &Entity) -> u8 {
        match entity {
            Entity::Player(_) => 0,
            Entity::Creature(_) => 1,
            Entity::GameObject(_) => 2,
        }
    }

    /// A full read-only view of entity `guid`, or `None` when it is not on this map. Assembled from
    /// the same live tables the bot-host `MapAccess` reads (vitals, combat target, cast, auras, threat).
    pub(crate) fn inspect_entity_view(&self, guid: u64) -> Option<crate::inspect::EntityView> {
        // Bring the `MapAccess` unit projections into scope for the unambiguous reads below; the
        // current target is read straight from the combat table to sidestep the inherent
        // `unit_target(ObjectGuid)` of the same name.
        use crate::bot_host::MapAccess as _;
        let object = ObjectGuid::from_raw(guid);
        let entity = self.sim.map.get(object)?;
        let kind = Self::entity_kind(entity);
        let position = entity.position();
        // Class/level/power-type come from the unit projection (a `None` for a gameobject reads as
        // the zeroed non-unit defaults).
        let (class, level, power_type) = self.unit_state(guid).map_or((0, 0, 0), |state| {
            (state.class, state.level, state.power_type)
        });
        let (cast_spell_id, cast_progress) = self.unit_cast(guid).unwrap_or((0, 0.0));
        let auras = self
            .unit_auras(guid)
            .into_iter()
            .map(|aura| crate::inspect::AuraView {
                spell_id: aura.spell_id,
                duration_ms: aura.duration_ms,
                stacks: aura.stacks,
                caster: aura.caster,
                is_harmful: aura.is_harmful,
                is_passive: aura.is_passive,
            })
            .collect();
        let threat = self
            .unit_threat_list(guid)
            .into_iter()
            .map(|(attacker, threat)| crate::inspect::ThreatEntry { attacker, threat })
            .collect();
        Some(crate::inspect::EntityView {
            guid,
            name: self.unit_name(guid),
            kind,
            class,
            level,
            health: entity.health(),
            max_health: entity.max_health(),
            power: entity.power(),
            max_power: entity.max_power(),
            power_type,
            alive: entity.is_alive(),
            in_combat: self.unit_in_combat(guid),
            x: position.x,
            y: position.y,
            z: position.z,
            orientation: position.orientation,
            map_id: self.sim.map_id,
            target: self
                .sim
                .melee
                .state
                .get(&object)
                .map_or(0, |state| state.target.raw()),
            cast_spell_id,
            cast_progress,
            channeling: self.unit_is_channeling(guid),
            auras,
            threat,
        })
    }

    /// The entities within `radius` of unit `guid` (the broad-phase grid scan around its position,
    /// then a precise distance filter), nearest first. `None` when `guid` is not on this map, so the
    /// registry's fan-out can identify the owning map. Hostility is judged against `guid`'s faction.
    pub(crate) fn inspect_entities_near(
        &self,
        guid: u64,
        radius: f32,
    ) -> Option<Vec<crate::inspect::NearbyEntity>> {
        // `unit_name` is a `MapAccess` projection; `unit_faction` is the inherent faction read.
        use crate::bot_host::MapAccess as _;
        let object = ObjectGuid::from_raw(guid);
        let origin = self.sim.map.get(object)?.position();
        let from_faction = self.unit_faction(object);
        let mut near: Vec<crate::inspect::NearbyEntity> = self
            .sim
            .map
            .entities_near(&origin)
            .into_iter()
            .filter(|entity| entity.guid() != object)
            .filter_map(|entity| {
                let distance = distance_3d(&origin, &entity.position());
                if distance > radius {
                    return None;
                }
                let other = entity.guid();
                let max_health = entity.max_health();
                let health_pct = if max_health == 0 {
                    0
                } else {
                    u8::try_from(u64::from(entity.health()) * 100 / u64::from(max_health))
                        .unwrap_or(100)
                };
                // Gameobjects have no faction relationship to a unit; units are hostile if either
                // side's faction is hostile to the other (mirrors the bot avoid-scan test).
                let hostile = !matches!(entity, Entity::GameObject(_)) && {
                    let other_faction = self.unit_faction(other);
                    self.sim.dbc.is_hostile(from_faction, other_faction)
                        || self.sim.dbc.is_hostile(other_faction, from_faction)
                };
                Some(crate::inspect::NearbyEntity {
                    guid: other.raw(),
                    name: self.unit_name(other.raw()),
                    kind: Self::entity_kind(entity),
                    distance,
                    health_pct,
                    alive: entity.is_alive(),
                    hostile,
                })
            })
            .collect();
        near.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        Some(near)
    }

    /// Register an inspection-stream `tx` for bot `guid`, but only if this map's host owns the bot
    /// (otherwise the sender is dropped, so the registry's fan-out leaves the caller's receiver to
    /// close once every map has declined). Enables the bot's trace capture when `BT_TRACE` is asked
    /// for, so the very next tick records it. `bot-debug` only.
    #[cfg(feature = "bot-debug")]
    pub(crate) fn subscribe_bot(
        &mut self,
        guid: u64,
        sections: crate::inspect::BotSections,
        tx: mpsc::Sender<crate::inspect::BotBrainSnapshot>,
    ) {
        let owned = self.bot_host.as_ref().is_some_and(|host| {
            host.snapshot_bot(guid, crate::inspect::BotSections::NONE)
                .is_some()
        });
        if !owned {
            return;
        }
        self.sim
            .bot_subscribers
            .entry(guid)
            .or_default()
            .push(BotSubscriber { sections, tx });
        if sections.contains(crate::inspect::BotSections::BT_TRACE)
            && let Some(mut host) = self.bot_host.take()
        {
            host.set_trace_enabled(guid, true);
            self.bot_host = Some(host);
        }
    }

    /// After a bot tick, push a fresh snapshot to every subscriber and reconcile trace capture. The
    /// `host` is passed in (it is out of `self` during the tick), so it can be read for snapshots and
    /// flipped for trace without aliasing the subscriber table. Frames are `try_send`'d: a lagging
    /// consumer drops the frame, a closed sender (dropped receiver) unsubscribes. Empty table ⇒ no-op.
    /// `bot-debug` only.
    #[cfg(feature = "bot-debug")]
    pub(crate) fn push_bot_snapshots(&mut self, host: &mut dyn crate::bot_host::BotHost) {
        if self.sim.bot_subscribers.is_empty() {
            return;
        }
        let mut dropped: Vec<u64> = Vec::new();
        for (&guid, subs) in &mut self.sim.bot_subscribers {
            subs.retain(|sub| {
                let Some(snapshot) = host.snapshot_bot(guid, sub.sections) else {
                    // The bot left this map's host between ticks — drop the subscriber.
                    return false;
                };
                // `try_send` never blocks: Full drops this frame (keep the subscriber), Closed means
                // the receiver was dropped (unsubscribe).
                !matches!(
                    sub.tx.try_send(snapshot),
                    Err(mpsc::error::TrySendError::Closed(_))
                )
            });
            if subs.is_empty() {
                dropped.push(guid);
            }
        }
        for guid in &dropped {
            self.sim.bot_subscribers.remove(guid);
        }
        // Reconcile per-bot trace capture: on while any surviving subscriber wants BT_TRACE, off for
        // a bot whose subscribers have all gone. Idempotent, so re-asserting each tick is cheap.
        for (&guid, subs) in &self.sim.bot_subscribers {
            let wants_trace = subs
                .iter()
                .any(|sub| sub.sections.contains(crate::inspect::BotSections::BT_TRACE));
            host.set_trace_enabled(guid, wants_trace);
        }
        for guid in dropped {
            host.set_trace_enabled(guid, false);
        }
    }
}

#[cfg(all(test, feature = "inspect"))]
mod tests {
    use std::time::Instant;

    use crate::spells::SpellTemplate;
    use crate::world::harness::TestMap;

    #[tokio::test]
    async fn an_entity_view_marks_a_slotless_aura_so_a_viewer_can_stop_calling_it_a_debuff() {
        // Arrange: a talent-style passive on a player. It occupies no aura slot, so it has neither
        // a buff nor a debuff row — the inspection surface must carry that fact through, otherwise
        // the MCP and the egui inspector can only guess from `is_harmful`.
        const SPELL_ATTR_PASSIVE: u32 = 0x0000_0040;
        const EFFECT_APPLY_AURA: i32 = 6;
        const AURA_ADD_PCT_MODIFIER: u32 = 108;
        let mut talent = SpellTemplate::test_zeroed();
        // 16035 "Concussion", a shaman talent rank — a plain passive spell-mod holder, the same
        // shape as every talent a live bot inspection returned flagged `is_harmful`.
        talent.id = 16035;
        talent.attributes = SPELL_ATTR_PASSIVE;
        talent.effect = [EFFECT_APPLY_AURA, 0, 0];
        talent.apply_aura = [AURA_ADD_PCT_MODIFIER, 0, 0];
        talent.implicit_target_a = [1, 0, 0];
        let mut fixture = TestMap::new().with_spells([talent.clone()]);
        let player = fixture.spawn_player(|_| {});
        fixture.map().sim.aura.book.apply_passive(
            player,
            &talent,
            [(0, 0); 3],
            Instant::now(),
            None,
            None,
        );

        // Act.
        let view = fixture
            .map()
            .inspect_entity_view(player.raw())
            .expect("the player is resident");

        // Assert.
        let aura = view.auras.first().expect("the passive is on the player");
        assert!(aura.is_passive, "a passive holds no visible aura slot");
        assert!(!aura.is_harmful, "a talent passive is not a debuff");
    }
}
