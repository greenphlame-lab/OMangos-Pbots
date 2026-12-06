//! A database-free map that drives native creature scripts through a real [`ScriptCtx`], for the
//! `content` crate's tests.
//!
//! The in-crate [`TestMap`] harness is `pub(crate)` and deliberately an escape hatch onto the whole
//! of `MapState`; this is the small, public slice of it a content script's tests need: spawn a
//! creature bound to a script, walk it through the lifecycle the engine drives (spawn → engage →
//! tick → evade → reach home → die), and read back what the script changed (the instance's data
//! slots, the creature's flags/faction/power, its spell list). Every lifecycle step goes through the
//! same engine entry point production uses, so a test sees the engine's ordering (an evade's script
//! cleanup before its `Reset`, a reach-home after the run back), not a hand-rolled imitation.
//!
//! Only compiled for this crate's tests and under the `testkit` feature, which no shipped binary
//! enables.

use shared::ObjectGuid;

use super::Instant;
use super::harness::TestMap;
use crate::entities::{Creature, Entity};
use crate::scripts::{CreatureScript, MapScript};
use crate::spells::SpellTemplate;

pub use super::summon_state::SummonRequest;

/// An in-memory map for content-script tests. See the module docs.
pub struct ScriptHarness {
    map: TestMap,
}

impl Default for ScriptHarness {
    fn default() -> Self {
        Self::new()
    }
}

impl ScriptHarness {
    /// An empty continent (map 0) with no instance script.
    #[must_use]
    pub fn new() -> Self {
        Self {
            map: TestMap::new(),
        }
    }

    /// Re-homes the map to `map_id` / `instance_id` (an instance copy when the id names one).
    #[must_use]
    pub fn with_map_id(self, map_id: u32, instance_id: u32) -> Self {
        Self {
            map: self.map.with_map_id(map_id, instance_id),
        }
    }

    /// Installs the instance (map) script the creature scripts talk to via `map_set_data`.
    #[must_use]
    pub fn with_map_script(self, script: Box<dyn MapScript>) -> Self {
        Self {
            map: self.map.with_map_script(script),
        }
    }

    /// Seeds `script_texts` rows — each a universal-language say line — so a script's
    /// `DoScriptText` is actually spoken (an unseeded entry is silently skipped, as a missing row is
    /// in production).
    #[must_use]
    pub fn with_script_texts(
        mut self,
        rows: impl IntoIterator<Item = (i32, &'static str)>,
    ) -> Self {
        let rows = rows.into_iter().map(|(entry, line)| {
            (
                entry,
                crate::scripts::ScriptText {
                    content: crate::locales::LocaleText::new(line.to_owned()),
                    chat_type: 0,
                    language: 0,
                    sound: 0,
                    emote: 0,
                },
            )
        });
        self.map.map().sim.script_services.texts =
            std::sync::Arc::new(crate::scripts::ScriptTexts::from_rows(rows));
        self
    }

    /// Seeds `broadcast_text` rows — each a universal-language say line — so a script's
    /// `DoBroadcastText` is actually spoken (an unseeded id is silently skipped, as a missing row is
    /// in production).
    #[must_use]
    pub fn with_broadcast_texts(
        mut self,
        rows: impl IntoIterator<Item = (u32, &'static str)>,
    ) -> Self {
        let rows = rows.into_iter().map(|(id, line)| {
            (
                id,
                crate::ai::AiText {
                    text: crate::locales::LocaleText::new(line.to_owned()),
                    chat_type: 0,
                    language: 0,
                    sound: 0,
                    emote: 0,
                },
            )
        });
        self.map.map().sim.ai_store = std::sync::Arc::new(crate::ai::AiStore::with_texts(rows));
        self
    }

    /// The raw SMSG opcodes sent to `who` since the last read, oldest first — what a script made
    /// the client hear (a `DoScriptText` line arrives as `SMSG_MESSAGECHAT`).
    pub fn sent_opcodes(&mut self, who: ObjectGuid) -> Vec<u16> {
        self.map
            .sent_opcodes(who)
            .into_iter()
            .map(wire::ServerOpcode::get)
            .collect()
    }

    /// The caster guid and `SpellCastTargets` block of every `SMSG_SPELL_GO` of `spell` sent to
    /// `who` since the last read, oldest first: who cast it, its target mask and the unit it names —
    /// whether a script's cast named a unit (`CastSpell(unit, …)`, `TARGET_FLAG_UNIT` = `0x2`) or
    /// none (`CastSpell(nullptr, …)`, a zero mask). Drains ALL of `who`'s queue, as
    /// [`sent_opcodes`](Self::sent_opcodes) does, so read one spell per drain. Only a spell the
    /// clients are sent (one with a visual) shows up.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` (`data << m_targets`)
    pub fn spell_go_targets(
        &mut self,
        who: ObjectGuid,
        spell: u32,
    ) -> Vec<(u64, u16, Option<u64>)> {
        self.map
            .drain_packets(who)
            .into_iter()
            .filter_map(|packet| match packet {
                super::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_SPELL_GO =>
                {
                    match wire::messages::parse_server(opcode.get(), &body) {
                        Ok(wire::messages::ServerPacket::SpellGo(go)) if go.spell_id == spell => {
                            Some((go.caster, go.targets.mask, go.targets.unit_target))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect()
    }

    /// Loads spell templates into the map's spell store (for casts, power costs and auras).
    #[must_use]
    pub fn with_spells(self, spells: impl IntoIterator<Item = SpellTemplate>) -> Self {
        Self {
            map: self.map.with_spells(spells),
        }
    }

    /// Records a `spell_target_position` row — `(map, x, y, z, orientation)` — for `spell`, the
    /// destination a `TARGET_LOCATION_DATABASE` teleport resolves to. Call after the spells are
    /// loaded and before anything shares the store.
    ///
    /// # Panics
    /// When the spell store is already shared (a cast holds it).
    #[must_use]
    pub fn with_spell_target_position(
        mut self,
        spell: u32,
        (map, x, y, z, orientation): (u32, f32, f32, f32, f32),
    ) -> Self {
        std::sync::Arc::get_mut(&mut self.map.map().sim.spell_store)
            .expect("the spell store is not yet shared while the harness is being built")
            .insert_target_position(
                spell,
                crate::spells::SpellTargetPosition {
                    map,
                    x,
                    y,
                    z,
                    orientation,
                },
            );
        self
    }

    /// Loads spell templates together with `spell_script_target` rows — `(spell, kind, target)`, the
    /// kind a `SpellTargetType` (1 creature, 2 corpse, 3 spawn guid, 5 string id) — for a
    /// script-targeted cast.
    #[must_use]
    pub fn with_spells_and_script_targets(
        self,
        spells: impl IntoIterator<Item = SpellTemplate>,
        script_targets: impl IntoIterator<Item = (u32, u8, u32)>,
    ) -> Self {
        let store = crate::spells::SpellStore::from_templates(spells).with_script_targets(
            script_targets
                .into_iter()
                .map(|(spell, kind, target_entry)| {
                    (
                        spell,
                        crate::spells::ScriptTarget {
                            kind,
                            target_entry,
                            inverse_effect_mask: 0,
                        },
                    )
                }),
        );
        let mut map = self.map;
        map.map().sim.spell_store = std::sync::Arc::new(store);
        Self { map }
    }

    /// Installs one script registry binding each `(spell, script)`
    /// [`SpellScript`](crate::scripts::SpellScript) and each `(spell, script)`
    /// [`AuraScript`](crate::scripts::AuraScript) the way the content crate's registry does — for a
    /// test whose spells and auras are both scripted. Replaces any registry installed before.
    #[must_use]
    pub fn with_spell_and_aura_scripts(
        self,
        spell_scripts: impl IntoIterator<Item = (u32, Box<dyn crate::scripts::SpellScript>)>,
        aura_scripts: impl IntoIterator<Item = (u32, Box<dyn crate::scripts::AuraScript>)>,
    ) -> Self {
        let mut registry = crate::scripts::ScriptRegistry::default();
        for (spell, script) in spell_scripts {
            registry.bind_spell(spell, script);
        }
        for (spell, script) in aura_scripts {
            registry.bind_aura(spell, script);
        }
        let mut map = self.map;
        map.map().sim.script_services.registry = std::sync::Arc::new(registry);
        Self { map }
    }

    /// Seeds a `SpellCastTimes.dbc` row: a template naming `casting_time_index` takes `ms` to cast
    /// (an empty store makes every cast instant). upstream: `sSpellCastTimesStore`.
    #[must_use]
    pub fn with_spell_cast_time(self, casting_time_index: u32, ms: i32) -> Self {
        Self {
            map: self
                .map
                .with_dbc(|dbc| dbc.push_spell_cast_time(casting_time_index, ms)),
        }
    }

    /// Seeds `FactionTemplate.dbc` rows — `(template, faction, faction_group, friend_group,
    /// enemy_group)` — so two creatures' templates can stand hostile to each other. Like the other
    /// DBC seeds it starts from an empty table set, so call it before any other DBC seed.
    /// upstream: `sFactionTemplateStore`.
    #[must_use]
    pub fn with_faction_templates(
        self,
        rows: impl IntoIterator<Item = (u32, u32, u32, u32, u32)>,
    ) -> Self {
        Self {
            map: self.map.with_dbc(|dbc| {
                for (template, faction, group, friends, enemies) in rows {
                    dbc.push_faction_template(template, faction, group, friends, enemies);
                }
            }),
        }
    }

    /// Seeds `creature_template.Detection` for the entries that differ from the 18-yard default —
    /// `(entry, yards)` — the way the world load stores only the exceptions. upstream:
    /// `CreatureInfo::Detection`, applied by `Creature::InitEntry` (`SetDetectionRange`).
    #[must_use]
    pub fn with_detection_ranges(mut self, rows: impl IntoIterator<Item = (u32, f32)>) -> Self {
        self.map.map().sim.detection_ranges = std::sync::Arc::new(rows.into_iter().collect());
        self
    }

    /// Seeds a `SpellRadius.dbc` row: an effect naming `radius_index` reaches `radius` yards (an
    /// empty store falls back to the spell's range). upstream: `sSpellRadiusStore`.
    #[must_use]
    pub fn with_spell_radius(self, radius_index: u32, radius: f32) -> Self {
        Self {
            map: self
                .map
                .with_dbc(|dbc| dbc.push_spell_radius(radius_index, radius)),
        }
    }

    /// Seeds a `SpellRange.dbc` row: a spell naming `range_index` is cast from `min` to `max`
    /// yards. Each DBC seed starts from an empty table set, so a test seeds one kind of row.
    /// upstream: `sSpellRangeStore`.
    #[must_use]
    pub fn with_spell_range(self, range_index: u32, min: f32, max: f32) -> Self {
        Self {
            map: self
                .map
                .with_dbc(|dbc| dbc.push_spell_range(range_index, min, max)),
        }
    }

    /// Seeds several `SpellRadius.dbc` rows at once — `(radius_index, radius)` — for a test whose
    /// spells reach over more than one index. Each DBC seed starts from an empty table set, so
    /// chaining [`with_spell_radius`](Self::with_spell_radius) keeps only the last row.
    /// upstream: `sSpellRadiusStore`.
    #[must_use]
    pub fn with_spell_radii(self, rows: impl IntoIterator<Item = (u32, f32)>) -> Self {
        Self {
            map: self.map.with_dbc(|dbc| {
                for (radius_index, radius) in rows {
                    dbc.push_spell_radius(radius_index, radius);
                }
            }),
        }
    }

    /// The guid the next creature summoned on this map will be given — fixed at allocation, before
    /// its off-task template load lands it. upstream: the summon's `ObjectGuid` at `SummonCreature`.
    pub fn next_summon_guid(&mut self, entry: u32) -> ObjectGuid {
        let counter = self.map.map().sim.next_summon_counter;
        ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, counter)
    }

    /// The guid the next gameobject summoned on this map will be given — the same counter creature
    /// summons draw from, fixed at allocation before the object's off-task template load lands it.
    pub fn next_summoned_object_guid(&mut self, entry: u32) -> ObjectGuid {
        let counter = self.map.map().sim.next_summon_counter;
        ObjectGuid::from_high_entry_counter(shared::HighGuid::GameObject, entry, counter)
    }

    /// Lands the gameobject a summon pre-allocated as `guid` (summoned by `summoner`, at the
    /// summoner's position), the way its off-task template load does — so a summoning spell's
    /// caster hears `just_summoned_gameobject` where production runs it.
    /// upstream: `Spell::EffectSummonObjectWild` (`map->Add(pGameObj)`, then `JustSummoned`).
    ///
    /// # Panics
    ///
    /// When `summoner` is not on the map.
    pub fn land_summoned_object(&mut self, guid: ObjectGuid, summoner: ObjectGuid) {
        let map = self.map.map();
        let position = map
            .sim
            .map
            .get(summoner)
            .map(Entity::position)
            .expect("the summoner stands on the map");
        let object = crate::entities::GameObject {
            guid,
            entry: guid.entry(),
            position,
            rotation: [0.0; 4],
            display_id: 0,
            // `GAMEOBJECT_TYPE_GENERIC`.
            go_type: 5,
            faction: 0,
            flags: 0,
            size: 1.0,
            data: [0; 24],
            state: 1,
            anim_progress: 100,
            level: 0,
            hidden: false,
            active: false,
            respawn_secs: 0,
            script_spawn_secs: None,
        };
        let despawn_at = Instant::now() + std::time::Duration::from_secs(300);
        map.finish_temp_object(object, Some(despawn_at), Some(summoner));
    }

    /// Lands the creature a summon pre-allocated as `guid` (summoned by `summoner`), the way its
    /// off-task template load does — so the summoning AI's `on_summoned` runs where production runs
    /// it. upstream: `WorldObject::SummonCreature`'s `JustSummoned`.
    pub fn land_summon(&mut self, guid: ObjectGuid, summoner: ObjectGuid) {
        self.land_summon_with(guid, summoner, |_| {});
    }

    /// [`land_summon`](Self::land_summon) for a summon whose template `build` reshapes (its npc
    /// flags, its health) — what the off-task template load would have read.
    pub fn land_summon_with(
        &mut self,
        guid: ObjectGuid,
        summoner: ObjectGuid,
        build: impl FnOnce(&mut Creature),
    ) {
        let mut creature = Creature::test_dummy();
        creature.entry = guid.entry();
        creature.guid = guid;
        creature.position.map = self.map.map().sim.map_id;
        build(&mut creature);
        let state = super::summon_state::TempSummon {
            summoner,
            expires_at: None,
            kind: super::summon_state::TempSpawnType::DeadDespawn,
            lifetime: std::time::Duration::ZERO,
            arrival_notify: None,
            pulse_spell: None,
            linked_owner_aura: None,
        };
        self.map
            .map()
            .finish_temp_summon(creature, state, None, None);
    }

    /// [`land_summon`](Self::land_summon) for a summon bound to `script`: its spawn-time `Reset` and
    /// whatever the summoner asked of it on landing run exactly where production runs them.
    /// upstream: `WorldObject::SummonCreature` (`AIM_Initialize`, then the caller's follow-up).
    pub fn land_scripted_summon(
        &mut self,
        guid: ObjectGuid,
        summoner: ObjectGuid,
        script: Box<dyn CreatureScript>,
    ) {
        self.map.map().sim.scripts.creatures.insert(guid, script);
        self.land_summon(guid, summoner);
    }

    /// Whether a scripted despawn of `creature` is queued (a `ForcedDespawn(delay)` not yet due).
    /// upstream: `Creature::ForcedDespawn`.
    pub fn despawn_queued(&mut self, creature: ObjectGuid) -> bool {
        self.map
            .map()
            .sim
            .respawn
            .pending_despawns
            .iter()
            .any(|&(_, guid)| guid == creature)
    }

    /// Whether `creature` is milling about a point (a `MoveRandomAroundPoint` wander). upstream:
    /// `MotionMaster::MoveRandomAroundPoint`.
    pub fn is_wandering(&mut self, creature: ObjectGuid) -> bool {
        self.map.map().sim.wander.units.contains_key(&creature)
    }

    /// Whether `who` stands in combat: its `UNIT_FLAG_IN_COMBAT` bit is up — a creature being swung
    /// at is, before it has swung back; a player who has only pressed attack is not.
    /// upstream: classic/src/game/Entities/Unit.h `Unit::IsInCombat`
    /// (`HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_IN_COMBAT)`)
    pub fn in_combat(&mut self, who: ObjectGuid) -> bool {
        let flags = match self.map.map().sim.map.get(who) {
            Some(Entity::Creature(creature)) => creature.unit_flags,
            Some(Entity::Player(player)) => player.unit_flags,
            _ => return false,
        };
        flags & super::UNIT_FLAG_IN_COMBAT != 0
    }

    /// Binds each `(spell, script)` [`AuraScript`](crate::scripts::AuraScript) the way the content
    /// crate's registry does, so the aura's apply / remove hooks run. Replaces any binding before.
    #[must_use]
    pub fn with_aura_scripts(
        self,
        scripts: impl IntoIterator<Item = (u32, Box<dyn crate::scripts::AuraScript>)>,
    ) -> Self {
        Self {
            map: self.map.with_aura_scripts(scripts),
        }
    }

    /// Binds each `(spell, script)` [`SpellScript`](crate::scripts::SpellScript) the way the content
    /// crate's registry does, so a cast of that spell runs its hooks. Replaces any binding before.
    #[must_use]
    pub fn with_spell_scripts(
        self,
        scripts: impl IntoIterator<Item = (u32, Box<dyn crate::scripts::SpellScript>)>,
    ) -> Self {
        Self {
            map: self.map.with_spell_scripts(scripts),
        }
    }

    /// `holder`'s threat on `target` (`None` when `target` is not on its threat list). upstream:
    /// `ThreatManager::getThreat`.
    pub fn threat(&mut self, holder: ObjectGuid, target: ObjectGuid) -> Option<f32> {
        self.map
            .map()
            .sim
            .threat_state
            .table
            .get(&holder)
            .and_then(|list| list.get(&target))
            .copied()
    }

    /// Places a player (a level-1 human warrior at the origin; `build` reshapes it) and returns its
    /// guid.
    pub fn spawn_player(&mut self) -> ObjectGuid {
        self.map.spawn_player(|_| {})
    }

    /// Places a player (a level-1 human warrior) at `(x, y, z)` and returns its guid — for a script
    /// that reads where a raider stands (which side of a gate).
    pub fn spawn_player_at(&mut self, x: f32, y: f32, z: f32) -> ObjectGuid {
        self.map.spawn_player(|player| {
            player.position.x = x;
            player.position.y = y;
            player.position.z = z;
        })
    }

    /// Kills `player` outright (no health left) — a corpse crossing an area trigger.
    pub fn kill_player(&mut self, player: ObjectGuid) {
        if let Some(Entity::Player(player)) = self.map.map().sim.map.get_mut(player) {
            player.health = 0;
        }
    }

    /// Turns GM mode on for `player` (`.gm on`).
    pub fn set_gamemaster(&mut self, player: ObjectGuid) {
        self.map.map().sim.gm.mode.insert(player);
    }

    /// Places an unscripted creature of `entry` (reshaped by `build`) and returns its guid — the
    /// target a spell script acts on.
    pub fn spawn_creature(&mut self, entry: u32, build: impl FnOnce(&mut Creature)) -> ObjectGuid {
        self.map.spawn_creature(|creature| {
            creature.entry = entry;
            build(creature);
        })
    }

    /// Lands `spell`'s auras on `target` as `caster`'s — the aura-application half of a cast, through
    /// the engine's own apply path (stacking, per-caster holders, modifiers). A no-op for a spell the
    /// store does not hold.
    pub fn apply_aura(&mut self, caster: ObjectGuid, target: ObjectGuid, spell: u32) {
        let Some(template) = self.map.map().sim.spell_store.get(spell).cloned() else {
            return;
        };
        super::aura_state::apply_spell_auras(
            self.map.map(),
            caster,
            target,
            &template,
            0,
            crate::spells::ALL_EFFECTS,
        );
    }

    /// The main-hand `TOTAL_PCT` damage modifiers scripts have pushed onto `who`
    /// (`ScriptCtx::apply_mainhand_damage_pct`), in push order.
    pub fn mainhand_damage_pcts(&mut self, who: ObjectGuid) -> Vec<f32> {
        self.map
            .map()
            .sim
            .scripts
            .mainhand_damage_pct
            .get(&who)
            .cloned()
            .unwrap_or_default()
    }

    /// Removes `who`'s `spell` aura through the engine's remove path. upstream:
    /// `Unit::RemoveAurasDueToSpell`.
    pub fn remove_aura(&mut self, who: ObjectGuid, spell: u32) {
        super::aura_state::remove_aura(self.map.map(), who, spell);
    }

    /// The casters whose holder of `spell` `who` carries, in the book's order.
    pub fn aura_casters(&mut self, who: ObjectGuid, spell: u32) -> Vec<ObjectGuid> {
        self.map
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .filter(|aura| aura.spell == spell)
            .map(|aura| aura.caster)
            .collect()
    }

    /// The spell that triggered each of `who`'s `spell` holders — its trigger parent, or the aura a
    /// cast triggered by an aura came from. upstream: `SpellAuraHolder::m_triggeredBy`.
    pub fn aura_triggered_by(&mut self, who: ObjectGuid, spell: u32) -> Vec<Option<u32>> {
        self.map
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .filter(|aura| aura.spell == spell)
            .map(|aura| aura.triggered_by)
            .collect()
    }

    /// The tick period of each periodic effect of `who`'s `spell` holders, in the book's order — what
    /// the aura's affective caster's `SPELLMOD_ACTIVATION_TIME` folded into it shows.
    /// upstream: `Aura::m_periodicTimer`'s period (`Aura::Aura`, SpellAuras.cpp:280-286).
    pub fn aura_periods(&mut self, who: ObjectGuid, spell: u32) -> Vec<std::time::Duration> {
        self.map
            .map()
            .sim
            .aura
            .book
            .of(who)
            .iter()
            .filter(|aura| aura.spell == spell)
            .flat_map(|aura| aura.periodic.iter().map(|entry| entry.3))
            .collect()
    }

    /// A real [`ScriptCtx`](super::ScriptCtx) whose `me` is `me` — what a spell script's hook
    /// receives when the engine dispatches it.
    pub fn ctx(&mut self, me: ObjectGuid) -> super::ScriptCtx<'_> {
        super::ScriptCtx::new(self.map.map(), me)
    }

    /// A real [`EventCtx`](super::EventCtx) for an event `source` raised against `target` — what a
    /// gameobject-use or scripted-event handler receives when the engine dispatches it.
    pub fn event_ctx(&mut self, source: ObjectGuid, target: ObjectGuid) -> super::EventCtx<'_> {
        super::EventCtx {
            task: self.map.map(),
            source,
            target,
        }
    }

    /// The unit charming / possessing `unit`, if any. upstream: `Unit::GetCharmerGuid`.
    pub fn charmer_of(&mut self, unit: ObjectGuid) -> Option<ObjectGuid> {
        self.map
            .map()
            .sim
            .controlled
            .get(unit)
            .filter(|record| record.is_charmed())
            .map(|record| record.owner)
    }

    /// The spells a charmed or possessed `unit` offers its controller, in bar order. upstream:
    /// `CharmInfo`'s action bar.
    pub fn controlled_spells(&mut self, unit: ObjectGuid) -> Vec<u32> {
        self.map
            .map()
            .sim
            .controlled
            .get(unit)
            .map(|record| record.spells.clone())
            .unwrap_or_default()
    }

    /// `who`'s active (top) movement generator, if it has a motion master. upstream:
    /// `MotionMaster::GetCurrentMovementGeneratorType`.
    pub fn motion_kind(
        &mut self,
        who: ObjectGuid,
    ) -> Option<crate::motion::motion_master::GeneratorKind> {
        self.map
            .map()
            .sim
            .motion_state
            .masters
            .get(&who)
            .map(crate::motion::motion_master::MotionMaster::top_kind)
    }

    /// Whether `creature`'s script has its fighting held off — a combat script running, melee off,
    /// or combat movement off. upstream: `SetCombatScriptStatus` / `SetMeleeEnabled` /
    /// `SetCombatMovement`.
    pub fn combat_paused(&mut self, creature: ObjectGuid) -> bool {
        let combat_ai = &self.map.map().sim.combat_ai;
        combat_ai.is_scripted(creature)
            || combat_ai.is_melee_disabled(creature)
            || combat_ai.is_movement_disabled(creature)
    }

    /// Tells the instance script that `creature` was created where it stands — the
    /// `OnCreatureCreate` a world spawn fires once it is placed, so the instance stores the guid a
    /// script later looks up. upstream: `InstanceData::OnCreatureCreate`.
    pub fn announce_creature(&mut self, creature: ObjectGuid) {
        let placed = match self.map.map().sim.map.get(creature) {
            Some(Entity::Creature(placed)) => Some((placed.entry, placed.position)),
            _ => None,
        };
        if let Some((entry, position)) = placed {
            self.map
                .map()
                .map_script_on_creature_create(entry, creature, position);
        }
    }

    /// The point and radius `who` wanders around, if it runs random movement. upstream:
    /// `RandomMovementGenerator`'s origin + `i_radius`.
    pub fn wander_area(&mut self, who: ObjectGuid) -> Option<(f32, f32, f32, f32)> {
        self.map.map().sim.wander.units.get(&who).map(|wander| {
            (
                wander.origin.x,
                wander.origin.y,
                wander.origin.z,
                wander.radius,
            )
        })
    }

    /// Places a creature of `entry` (reshaped by `build`) bound to `script`, then runs the engine's
    /// spawn-time AI initialisation — `on_ai_init`, then the `Reset` of a fresh life — exactly as
    /// a world spawn does. upstream: `Creature::AIM_Initialize` → `JustRespawned` → `Reset`.
    pub fn spawn_scripted(
        &mut self,
        entry: u32,
        script: Box<dyn CreatureScript>,
        build: impl FnOnce(&mut Creature),
    ) -> ObjectGuid {
        let guid = self.map.spawn_creature(|creature| {
            creature.entry = entry;
            build(creature);
        });
        self.map.map().sim.scripts.creatures.insert(guid, script);
        self.map.map().init_creature_ai(guid, entry, Instant::now());
        guid
    }

    /// Binds `script` to the creature `guid` already on the map WITHOUT running its spawn-time
    /// `Reset` — a script picked up mid-event (an escort already under way), its state arranged by
    /// the test. upstream: an AI whose state was reached by play rather than at spawn.
    pub fn attach_script(&mut self, guid: ObjectGuid, script: Box<dyn CreatureScript>) {
        self.map.map().sim.scripts.creatures.insert(guid, script);
    }

    /// Lands a dead-despawn temp summon of `entry` summoned by `summoner`, bound to `script`, the way
    /// the off-task template load does once it finishes — so the summon's spawn-time `Reset` runs
    /// exactly where production runs it. upstream: `WorldObject::SummonCreature`.
    pub fn spawn_summoned(
        &mut self,
        entry: u32,
        summoner: ObjectGuid,
        script: Box<dyn CreatureScript>,
    ) -> ObjectGuid {
        let counter = self.map.map().sim.next_synthetic_guid_counter();
        let guid = ObjectGuid::from_high_entry_counter(shared::HighGuid::Unit, entry, counter);
        let mut creature = Creature::test_dummy();
        creature.entry = entry;
        creature.guid = guid;
        creature.position.map = self.map.map().sim.map_id;
        let state = super::summon_state::TempSummon {
            summoner,
            expires_at: None,
            kind: super::summon_state::TempSpawnType::DeadDespawn,
            lifetime: std::time::Duration::ZERO,
            arrival_notify: None,
            pulse_spell: None,
            linked_owner_aura: None,
        };
        self.map.map().sim.scripts.creatures.insert(guid, script);
        self.map
            .map()
            .finish_temp_summon(creature, state, None, None);
        guid
    }

    /// `attacker` starts fighting `victim` (a creature engaging a player, or the reverse): the
    /// engine's attack start, which fires the creature's `Aggro` and the instance's enter-combat
    /// hook. upstream: `Unit::Attack` → `EngageInCombatWith` → `Aggro`.
    pub fn engage(&mut self, attacker: ObjectGuid, victim: ObjectGuid) {
        self.map
            .map()
            .begin_attack(attacker, victim, Instant::now());
    }

    /// Lands every projectile now in flight, as the travel timetable does once the farthest of
    /// them is due (landings a landing queues are left for the next call). upstream:
    /// `Spell::handle_delayed` running each due `TargetInfo`.
    pub fn land_spells(&mut self) {
        let due = self
            .map
            .map()
            .sim
            .cast
            .landings
            .iter()
            .map(|landing| landing.lands_at)
            .max();
        if let Some(due) = due {
            self.map.map().land_traveling_spells(due);
        }
    }

    /// One pass of the engine's combat beat over every fighting creature: target loss, leashing
    /// (the template cap and a script's own leash check), then the swing. upstream:
    /// `CombatManager::Update` + `Unit::UpdateMeleeAttackingState`.
    pub fn resolve_combat(&mut self) {
        self.map.map().resolve_combat(Instant::now());
    }

    /// One AI tick of `diff_ms` for `creature`'s script, in or out of combat — the engine ticks every
    /// scripted creature. upstream: `UnitAI::UpdateAI(diff)`.
    pub fn update(&mut self, creature: ObjectGuid, diff_ms: u32) {
        self.map
            .map()
            .dispatch_script(creature, |script, ctx| script.update(ctx, diff_ms));
    }

    /// Runs any other script hook on `creature` (a gossip select, a notify) through the engine's own
    /// dispatch, with a real [`ScriptCtx`](super::ScriptCtx).
    pub fn dispatch(
        &mut self,
        creature: ObjectGuid,
        hook: impl FnOnce(&mut dyn CreatureScript, &mut super::ScriptCtx<'_>),
    ) {
        self.map.map().dispatch_script(creature, hook);
    }

    /// Whether `unit` currently refuses all damage (a scripted barrier). upstream: the immunity a
    /// barrier aura such as `SPELL_NEFARIUS_BARRIER` grants.
    pub fn is_damage_immune(&mut self, unit: ObjectGuid) -> bool {
        self.map.map().sim.damage_immune.contains(&unit)
    }

    /// `creature` evades: combat drops, the script's evade cleanup runs, then its `Reset`, and it
    /// starts the run back to where it now stands. upstream: `CreatureAI::EnterEvadeMode`.
    pub fn evade(&mut self, creature: ObjectGuid) {
        let home = self.map.map().sim.map.get(creature).map(Entity::position);
        if let Some(home) = home {
            self.map.map().evade(creature, home);
        }
    }

    /// `creature` arrives home after an evade. upstream: `HomeMovementGenerator::Finalize` →
    /// `JustReachedHome`.
    pub fn reach_home(&mut self, creature: ObjectGuid) {
        self.map.map().fire_reached_home(creature);
    }

    /// `killer` kills `creature`: its health drops to zero, then the death pipeline runs. The
    /// engine's own `kill_creature` is the death *tail* — every production caller has already
    /// zeroed the health with the killing blow — so the harness lands that blow first, or the body
    /// would stay alive at full health. upstream: `Unit::DealDamage` (`SetHealth(0)`) → `JustDied`.
    pub fn kill(&mut self, creature: ObjectGuid, killer: ObjectGuid) {
        if let Some(Entity::Creature(victim)) = self.map.map().sim.map.get_mut(creature) {
            victim.health = 0;
        }
        self.map
            .map()
            .kill_creature(creature, killer, Instant::now());
    }

    /// `unit`'s armor as a physical blow meets it. upstream: `Unit::GetArmor`.
    pub fn armor(&mut self, unit: ObjectGuid) -> u32 {
        self.map.map().victim_armor(unit)
    }

    /// One pass of the map's respawn beat: due despawns fire, and every creature and gameobject
    /// whose respawn clock has run out comes back. upstream: `Map::Update`'s object updates
    /// (`Creature::Update` / `GameObject::Update` past `m_respawnTime`).
    pub fn run_respawns(&mut self) {
        self.map.map().process_respawns(Instant::now());
    }

    /// The instance script's data slot `kind` (0 without an instance script). upstream:
    /// `InstanceData::GetData`.
    pub fn map_data(&mut self, kind: u32) -> u32 {
        self.map
            .map()
            .map_script
            .as_ref()
            .map_or(0, |script| script.get_data(kind))
    }

    /// Installs `templates` as the map's quest templates, for a script that credits a quest.
    #[must_use]
    pub fn with_quests(
        self,
        templates: impl IntoIterator<Item = crate::quests::QuestTemplate>,
    ) -> Self {
        Self {
            map: self
                .map
                .with_quest_store(crate::quests::QuestStore::from_templates(templates)),
        }
    }

    /// Puts `quest` into `player`'s log, incomplete — a quest the player has accepted.
    pub fn take_quest(&mut self, player: ObjectGuid, quest: u32) {
        if let Some(Entity::Player(player)) = self.map.map().sim.map.get_mut(player) {
            player.quest_log.push(crate::entities::QuestSlot {
                quest,
                status: crate::quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        }
    }

    /// `player`'s log status for `quest` (`quests::status::NONE` when not held).
    pub fn quest_status(&mut self, player: ObjectGuid, quest: u32) -> u8 {
        match self.map.map().sim.map.get(player) {
            Some(Entity::Player(player)) => player.quest_status(quest),
            _ => crate::quests::status::NONE,
        }
    }

    /// Whether `player`'s exploration trigger for `quest` has fired.
    pub fn quest_explored(&mut self, player: ObjectGuid, quest: u32) -> bool {
        match self.map.map().sim.map.get(player) {
            Some(Entity::Player(player)) => player
                .quest_log
                .iter()
                .any(|slot| slot.quest == quest && slot.explored),
            _ => false,
        }
    }

    /// Puts `members` into one party, as the group service's roster push does.
    pub fn group(&mut self, members: &[ObjectGuid]) {
        for &member in members {
            let mates = members.iter().copied().filter(|&m| m != member).collect();
            self.map.map().sim.group_rosters.insert(member, mates);
        }
    }

    /// The live creature record, if `guid` is a creature on the map.
    pub fn creature(&mut self, guid: ObjectGuid) -> Option<&Creature> {
        match self.map.map().sim.map.get(guid) {
            Some(Entity::Creature(creature)) => Some(creature),
            _ => None,
        }
    }

    /// Records `pos` as `creature`'s spawn row point — where it respawns and what
    /// `Creature::GetRespawnCoord` reads — as a world spawn's load does.
    pub fn set_spawn_origin(&mut self, creature: ObjectGuid, pos: crate::entities::Position) {
        self.map
            .map()
            .sim
            .spawn_origins
            .insert(creature.counter(), pos);
    }

    /// The live creature record, mutably — for a test arranging state the engine would have reached
    /// another way (a drained mana pool).
    pub fn creature_mut(&mut self, guid: ObjectGuid) -> Option<&mut Creature> {
        match self.map.map().sim.map.get_mut(guid) {
            Some(Entity::Creature(creature)) => Some(creature),
            _ => None,
        }
    }

    /// The spell list the creature's AI is currently casting from (`0` for none). upstream:
    /// `CreatureAI::m_spellListId` / `Creature::GetSpellList`.
    pub fn spell_list(&mut self, creature: ObjectGuid) -> u32 {
        self.creature(creature)
            .map_or(0, |creature| creature.spell_list_id)
    }

    /// Installs `entry`'s `script_waypoint` escort path `pathid` as `(point, x, y, z, wait_ms)`
    /// rows, so a script's `start_escort` has a path to walk. upstream: the `script_waypoint` table.
    pub fn add_escort_path(
        &mut self,
        entry: u32,
        pathid: u32,
        points: &[(u32, f32, f32, f32, u32)],
    ) {
        let path = points
            .iter()
            .map(
                |&(point, x, y, z, wait_ms)| crate::entities::EscortWaypoint {
                    point,
                    x,
                    y,
                    z,
                    wait_ms,
                    script_id: 0,
                },
            )
            .collect();
        self.map
            .map()
            .sim
            .paths
            .escort
            .insert((entry, pathid), path);
    }

    /// Installs `entry`'s `creature_movement_template` path `path_id` as `(point, x, y, z)` rows, so a
    /// script's `MovePath` has a route to fly. upstream: the `creature_movement_template` table.
    pub fn add_movement_path(&mut self, entry: u32, path_id: u32, points: &[(u32, f32, f32, f32)]) {
        let path = points
            .iter()
            .map(|&(point_id, x, y, z)| crate::entities::Waypoint {
                x,
                y,
                z,
                orientation: None,
                point_id,
                script_id: 0,
                wait_ms: 0,
            })
            .collect();
        self.map
            .map()
            .sim
            .paths
            .movement
            .insert((entry, path_id), path);
    }

    /// Places a gameobject spawn of `entry` (reshaped by `build`) and returns its guid — a
    /// `gameobject`-table spawn standing in the world.
    pub fn spawn_gameobject(
        &mut self,
        entry: u32,
        build: impl FnOnce(&mut crate::entities::GameObject),
    ) -> ObjectGuid {
        self.map.spawn_gameobject(|object| {
            object.entry = entry;
            build(object);
        })
    }

    /// Binds `script` as the [`GameObjectScript`](crate::scripts::GameObjectScript) of every
    /// gameobject of `entry`, the way the content crate's registry does. Replaces any registry
    /// installed before.
    #[must_use]
    pub fn with_gameobject_script(
        mut self,
        entry: u32,
        script: Box<dyn crate::scripts::GameObjectScript>,
    ) -> Self {
        let mut registry = crate::scripts::ScriptRegistry::default();
        registry.bind_gameobject(entry, script);
        self.map.map().sim.script_services.registry = std::sync::Arc::new(registry);
        self
    }

    /// Runs `object`'s gameobject-AI spawn hook, as the world's placement of a spawn does once the
    /// object stands in the world. upstream: `GameObject::AIM_Initialize` →
    /// `GameObjectAI::JustSpawned` (the AI constructor).
    pub fn spawn_gameobject_ai(&mut self, object: ObjectGuid) {
        let entry = match self.map.map().sim.map.get(object) {
            Some(Entity::GameObject(go)) => go.entry,
            _ => return,
        };
        self.map.map().dispatch_gameobject_spawn(object, entry);
    }

    /// `object` changes loot state to `state` (a [`go_loot_state`](crate::scripts::go_loot_state)
    /// value) driven by `user`: its instance script and its own gameobject AI hear it, as the
    /// engine's loot/use paths deliver it. upstream: `GameObject::SetLootState(state, user)`.
    pub fn set_gameobject_loot_state(&mut self, object: ObjectGuid, state: u8, user: ObjectGuid) {
        let entry = match self.map.map().sim.map.get(object) {
            Some(Entity::GameObject(go)) => go.entry,
            _ => return,
        };
        self.map
            .map()
            .map_script_on_loot_state_change(entry, object, state, user);
    }

    /// Registers a dormant script-spawned gameobject of `entry` (negative `spawntimesecs` of
    /// `-uptime_secs`): known to the map at its spawn point but not in the world until a script
    /// raises it. upstream: a `gameobject` row with `spawntimesecs < 0`, unspawned at load.
    pub fn spawn_dormant_gameobject(
        &mut self,
        entry: u32,
        uptime_secs: u32,
        build: impl FnOnce(&mut crate::entities::GameObject),
    ) -> ObjectGuid {
        let guid = self.map.spawn_gameobject(|object| {
            object.entry = entry;
            object.script_spawn_secs = Some(uptime_secs);
            build(object);
        });
        if let Some(Entity::GameObject(object)) = self.map.map().sim.map.remove(guid) {
            self.map
                .map()
                .sim
                .respawn
                .dormant_objects
                .insert(guid, object);
        }
        guid
    }

    /// Loads the grid holding `(x, y)`, as a player walking into it would — an object raised there
    /// is then placed at once rather than parked for the grid's load. upstream:
    /// `Map::EnsureGridLoaded`.
    pub fn load_grid_at(&mut self, x: f32, y: f32) {
        let pair = crate::maps::grid::grid_of(x, y);
        self.map.map().ensure_grid_loaded(pair, Instant::now());
    }

    /// The gameobject `guid`'s visible state (`GO_STATE_ACTIVE` 0, `GO_STATE_READY` 1), or `None`
    /// when it is not in the world. upstream: `GameObject::GetGoState`.
    pub fn gameobject_state(&mut self, guid: ObjectGuid) -> Option<u8> {
        match self.map.map().sim.map.get(guid) {
            Some(Entity::GameObject(object)) => Some(object.state),
            _ => None,
        }
    }

    /// Whether the gameobject `guid` stands in the world right now. upstream:
    /// `GameObject::IsSpawned`.
    pub fn gameobject_spawned(&mut self, guid: ObjectGuid) -> bool {
        matches!(
            self.map.map().sim.map.get(guid),
            Some(Entity::GameObject(_))
        )
    }

    /// When a raised script-spawned gameobject `guid` goes back down, if it is on a despawn clock.
    pub fn gameobject_despawn_at(&mut self, guid: ObjectGuid) -> Option<Instant> {
        self.map
            .map()
            .sim
            .respawn
            .pending_go_despawns
            .iter()
            .find(|(_, object)| *object == guid)
            .map(|(at, _)| *at)
    }

    /// Every temp summon the map was asked for so far, oldest first — what a script summoned, with
    /// its despawn regime. The summon itself never lands here (its template load needs the
    /// database), so a test reads the request. upstream: the `SummonCreature` call's arguments.
    pub fn summon_requests(&mut self) -> Vec<SummonRequest> {
        self.map.map().sim.summons.requested.clone()
    }

    /// The `creature_movement_template` path a summon still loading will walk on arrival, if any.
    /// upstream: the `MoveWaypoint(pathId)` issued right after the summon.
    pub fn summon_path(&mut self, summon: ObjectGuid) -> Option<u32> {
        self.map
            .map()
            .sim
            .summons
            .pending_paths
            .get(&summon)
            .copied()
    }

    /// The default waypoint path a summon still loading was created with (its
    /// `SetDefaultPathId`), if any. upstream: `SummonCreature`'s `pathId`.
    pub fn summon_default_path(&mut self, summon: ObjectGuid) -> Option<u32> {
        self.map
            .map()
            .sim
            .summons
            .default_path_ids
            .get(&summon)
            .copied()
    }

    /// The `(target, dist, angle)` `creature` follows at, when its active movement is a follow.
    /// upstream: `FollowMovementGenerator`'s target / `i_offset` / `i_angle`.
    pub fn follow_params(&mut self, creature: ObjectGuid) -> Option<(ObjectGuid, f32, f32)> {
        self.map
            .map()
            .sim
            .motion_state
            .masters
            .get(&creature)
            .and_then(crate::motion::motion_master::MotionMaster::follow_params)
    }

    /// The Scourge Invasion attack countdown in slot `index` (0 = disarmed), in ms. upstream:
    /// `WorldState::GetSITimer`.
    pub fn si_timer(&mut self, index: usize) -> u64 {
        self.map
            .map()
            .sim
            .script_services
            .world_state
            .lock()
            .scourge_invasion
            .timer(index)
    }

    /// Registers a creature spawn group `id` with `flags` over `members` — on-map creatures standing
    /// as its db-guid spawn points, as a world load registers a `spawn_group` and its
    /// `spawn_group_spawn` rows.
    pub fn add_creature_spawn_group(&mut self, id: u32, flags: u32, members: &[ObjectGuid]) {
        let map = self.map.map();
        for &member in members {
            map.sim
                .spawns
                .creature_guids
                .insert(member.counter(), member);
        }
        let counters: Vec<u32> = members.iter().map(|m| m.counter()).collect();
        map.sim
            .spawn_groups
            .push_creature_group(id, flags, &counters);
    }

    /// Installs a shared `waypoint_path` of `path_id` — `(point, x, y, z)` nodes — for both the
    /// scripted waypoint walks and the escorts that name it.
    pub fn add_waypoint_path(&mut self, path_id: u32, points: &[(u32, f32, f32, f32)]) {
        let walk: Vec<crate::entities::Waypoint> = points
            .iter()
            .map(|&(point_id, x, y, z)| crate::entities::Waypoint {
                x,
                y,
                z,
                orientation: None,
                point_id,
                script_id: 0,
                wait_ms: 0,
            })
            .collect();
        let escort: Vec<crate::entities::EscortWaypoint> = points
            .iter()
            .map(|&(point, x, y, z)| crate::entities::EscortWaypoint {
                point,
                x,
                y,
                z,
                wait_ms: 0,
                script_id: 0,
            })
            .collect();
        let paths = &mut self.map.map().sim.paths;
        paths.formation.insert(path_id, walk);
        paths.waypoint_escort.insert(path_id, escort);
    }

    /// `creature`'s waypoint walk, if it is on one: the DB point ids of its path and the point it
    /// last reached. upstream: `WaypointMovementGenerator`'s `i_path` and `m_lastReachedWaypoint`.
    pub fn waypoint_walk(&mut self, creature: ObjectGuid) -> Option<(Vec<u32>, u32)> {
        self.map
            .map()
            .sim
            .escort
            .patrols
            .get(&creature)
            .map(|patrol| {
                (
                    patrol.path.iter().map(|wp| wp.point_id).collect(),
                    patrol.last_reached,
                )
            })
    }

    /// Whether `creature` is walking an escort. upstream: `HasEscortState(STATE_ESCORT_ESCORTING)`.
    pub fn is_escorting(&mut self, creature: ObjectGuid) -> bool {
        self.map.map().sim.escort.active.contains_key(&creature)
    }

    /// Whether `creature` ignores the navmesh. upstream: `Creature::IsIgnoringMMAP`.
    pub fn ignores_mmap(&mut self, creature: ObjectGuid) -> bool {
        self.map.map().sim.ignore_mmap.contains(&creature)
    }

    /// Whether a summon still loading arrives running. upstream: `SummonCreature`'s `setRun`.
    pub fn summon_runs(&mut self, summon: ObjectGuid) -> bool {
        self.map.map().sim.summons.spawn_running.contains(&summon)
    }

    /// Whether `creature`'s default gait is a run (`SetWalk(false)`). upstream:
    /// `Creature::SetWalk(enable, asDefault = true)`.
    pub fn runs_by_default(&mut self, creature: ObjectGuid) -> bool {
        self.map.map().sim.creature_runs_ooc.contains(&creature)
    }

    /// Where `who`'s scripted point move is headed, if it is making one. upstream:
    /// `PointMovementGenerator`'s destination.
    pub fn point_destination(&mut self, who: ObjectGuid) -> Option<(f32, f32, f32)> {
        self.map
            .map()
            .sim
            .motion_state
            .masters
            .get(&who)
            .and_then(crate::motion::motion_master::MotionMaster::point_dest)
            .map(|dest| (dest.x, dest.y, dest.z))
    }

    /// The target `creature` is fixated on, if any. upstream: `ThreatManager::FixateTarget`.
    pub fn fixated_target(&mut self, creature: ObjectGuid) -> Option<ObjectGuid> {
        self.map
            .map()
            .sim
            .threat_state
            .fixated
            .get(&creature)
            .copied()
    }

    /// The corpse delay a script set on `creature`, in seconds. upstream: `Creature::SetCorpseDelay`.
    pub fn corpse_delay_override(&mut self, creature: ObjectGuid) -> Option<u32> {
        self.map
            .map()
            .sim
            .corpse_delay_overrides
            .get(&creature)
            .copied()
    }

    /// When the temp summon `creature` leaves the world, if it is on a clock — for a dead summon,
    /// the end of its corpse's linger. upstream: `TemporarySpawn::Update`'s despawn arms.
    pub fn temp_summon_expires_at(&mut self, creature: ObjectGuid) -> Option<Instant> {
        self.map
            .map()
            .sim
            .summons
            .temp
            .get(&creature)
            .and_then(|summon| summon.expires_at)
    }

    /// Makes each entry a KNOWN item (an all-zero template: unstackable, free), so a test can put
    /// it in a player's bags with [`give_item`](Self::give_item). Call before spawning.
    #[must_use]
    pub fn with_known_items(self, entries: impl IntoIterator<Item = u32>) -> Self {
        Self {
            map: self
                .map
                .with_modeled_items(entries.into_iter().map(|entry| (entry, 0, 0))),
        }
    }

    /// Puts `count` of item `entry` (made known by [`with_known_items`](Self::with_known_items))
    /// into `player`'s bags. upstream: `Player::StoreNewItem`.
    ///
    /// # Panics
    /// When the bags have no room for them, or the item is unknown.
    pub fn give_item(&mut self, player: ObjectGuid, entry: u32, count: u32) {
        self.map
            .map()
            .give_item(player, entry, count)
            .expect("the bags take the items");
    }

    /// The aggro detection radius a script set on `creature`, if any. upstream:
    /// `Creature::SetDetectionRange`.
    pub fn detection_range_override(&mut self, creature: ObjectGuid) -> Option<f32> {
        self.map
            .map()
            .sim
            .detection_range_overrides
            .get(&creature)
            .copied()
    }

    /// The mount display `unit` sits on (0 = not mounted). upstream: `UNIT_FIELD_MOUNTDISPLAYID`.
    pub fn mount_display(&mut self, unit: ObjectGuid) -> u32 {
        self.map.map().current_mount_display(unit)
    }

    /// Whether `creature` is an active object of the map, or a summon still loading that will land
    /// as one. upstream: `WorldObject::isActiveObject` / `SummonCreature`'s `asActiveObject`.
    pub fn is_active_object(&mut self, creature: ObjectGuid) -> bool {
        let sim = &self.map.map().sim;
        sim.active_objects.contains_key(&creature) || sim.summons.spawn_active.contains(&creature)
    }

    /// The unit `attacker` is fighting right now, if any. upstream: `Unit::GetVictim`.
    pub fn victim(&mut self, attacker: ObjectGuid) -> Option<ObjectGuid> {
        self.map
            .map()
            .sim
            .melee
            .state
            .get(&attacker)
            .map(|state| state.target)
    }

    /// The distance `creature`'s combat chase holds from its victim (`0.0` for a melee chase, or
    /// out of combat). upstream: `UnitAI::m_attackDistance` as `MoveChase` reads it.
    pub fn chase_distance(&mut self, creature: ObjectGuid) -> f32 {
        super::ranged_mode::chase_offset(self.map.map(), creature)
    }

    /// `creature`'s react state (`0` passive, `1` defensive, `2` aggressive — the default no script
    /// changed). upstream: `UnitAI::GetReactState`.
    pub fn react_state(&mut self, creature: ObjectGuid) -> u8 {
        self.map
            .map()
            .sim
            .react_states
            .get(&creature)
            .copied()
            .unwrap_or(2)
    }

    /// Whether `creature`'s melee auto-swing is switched off. upstream: `!UnitAI::m_meleeEnabled`.
    pub fn melee_disabled(&mut self, creature: ObjectGuid) -> bool {
        self.map.map().sim.combat_ai.is_melee_disabled(creature)
    }

    /// Whether `creature`'s escort is paused (it stands at its waypoint). upstream:
    /// `HasEscortState(STATE_ESCORT_PAUSED)`.
    pub fn escort_paused(&mut self, creature: ObjectGuid) -> bool {
        self.map
            .map()
            .sim
            .escort
            .active
            .get(&creature)
            .is_some_and(|escort| escort.paused)
    }

    /// Puts `caster` mid-way through a `cast_ms` cast bar of `spell` at `target` — a creature busy
    /// casting when its script next acts. upstream: `Unit::m_currentSpells[CURRENT_GENERIC_SPELL]`
    /// holding a `SPELL_STATE_CASTING` spell.
    pub fn begin_casting(
        &mut self,
        caster: ObjectGuid,
        spell: u32,
        target: ObjectGuid,
        cast_ms: u32,
    ) {
        let complete_at = Instant::now() + std::time::Duration::from_millis(u64::from(cast_ms));
        self.map.map().sim.cast.pending.insert(
            caster,
            super::cast_state::PendingCast {
                spell,
                target,
                cost: 0,
                complete_at,
                item: None,
                item_target: None,
                pushbacks: 0,
                cast_ms,
                dest: None,
                source: None,
                target_mask: 0,
                channel_only: false,
                pet_cast: false,
                do_not_proc: false,
                hide_in_combat_log: false,
                ignore_hit: false,
                ignore_costs: false,
                ignore_cooldowns: false,
                triggered_by: None,
            },
        );
    }

    /// The spell `caster` is casting right now, if any. upstream: `Unit::GetCurrentSpell`.
    pub fn casting(&mut self, caster: ObjectGuid) -> Option<u32> {
        self.map
            .map()
            .sim
            .cast
            .pending
            .get(&caster)
            .map(|pending| pending.spell)
    }
}

#[cfg(test)]
mod tests {
    use super::ScriptHarness;

    /// A creature the harness kills is dead afterwards — out of health and no longer alive to a
    /// script that polls it — exactly as the killing blow leaves it. upstream: `Unit::DealDamage`
    /// (`SetHealth(0)` before `JustDied`).
    #[tokio::test]
    async fn a_killed_creature_is_left_dead() {
        // Arrange
        let mut map = ScriptHarness::new();
        let dummy = map.spawn_creature(1, |creature| {
            creature.health = 100;
            creature.max_health = 100;
        });
        let killer = map.spawn_player();

        // Act
        map.kill(dummy, killer);

        // Assert
        assert_eq!(map.creature(dummy).map(|creature| creature.health), Some(0));
        assert!(!map.ctx(killer).unit_alive(dummy));
    }

    /// `in_combat` answers `Unit::IsInCombat` — the `UNIT_FLAG_IN_COMBAT` bit — not "holds a melee
    /// victim" nor "is somebody's melee target": a player who has merely pressed attack engages
    /// nobody, so neither he nor the creature he aimed at is in combat; an AI's attack start puts
    /// both sides in it, the attacked creature before it has swung back.
    /// upstream: classic/src/game/Entities/Unit.h `Unit::IsInCombat`
    /// (`HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_IN_COMBAT)`); classic/src/game/Entities/Unit.cpp
    /// `Unit::Attack` (:6259) vs `Unit::EngageInCombatWith` (:8017)
    #[tokio::test]
    async fn in_combat_reads_the_in_combat_flag() {
        // Arrange
        let mut map = ScriptHarness::new();
        let mob = map.spawn_creature(1, |creature| creature.faction = 21);
        let guard = map.spawn_creature(2, |creature| creature.faction = 21);
        let player = map.spawn_player();

        // Act: the player's own attack start, which engages nobody.
        map.engage(player, mob);

        // Assert
        assert!(
            !map.in_combat(mob),
            "being a player's melee target is not combat"
        );
        assert!(
            !map.in_combat(player),
            "pressing attack is not combat for the player"
        );

        // Act: an AI's attack start engages both sides.
        map.engage(guard, mob);

        // Assert
        assert!(map.in_combat(guard), "the AI attacker is in combat");
        assert!(
            map.in_combat(mob),
            "the creature it attacked is in combat before it has swung back"
        );
    }
}
