//! A test harness that builds a real [`MapState`] in-process, with no database and no data files.
//!
//! Everything gameplay-observable in this crate hangs off `MapState`, but until now no unit test
//! could construct one, so whole subsystems (duels, battlegrounds, session teardown, the packet
//! fan-out) were only reachable through the live server. [`TestMap`] closes that: it builds the same
//! struct literal the map task builds ([`run_map`](super::run_map), world.rs:15325), holds it by
//! value on the test thread exactly as the map task does — single-threaded `&mut`, no locks, ADR
//! 0001 — and hands back the three observable streams a map writes to: each player's outbound packet
//! channel, the map's own command queue, and the world registry's command queue.
//!
//! # Why this needs no Postgres
//!
//! `MapState` construction is a *pure synchronous struct literal*: the `pool` field is a plain move,
//! and not one line of it touches the database. Every DB read a real map does happens **after**
//! construction, in the separate `async fn` loaders (`load_creatures`, `load_pools`, … world.rs:15496
//! onward) that this harness simply does not call — and each of those already degrades to "empty"
//! when its query fails, so skipping them lands on a state the production server can also reach.
//! Every runtime *write* goes through [`crate::persist::submit`], a non-blocking channel send whose
//! spawned future owns its own `pool.clone()` and logs its own errors; nothing on a gameplay path
//! awaits the database.
//!
//! So the pool here is `PgPoolOptions::connect_lazy`, which never connects and can only fail on URL
//! parsing. Its **1 ms acquire timeout is a diagnostic, not a workaround**: if a path under test
//! unexpectedly reaches for a connection, the test fails loudly in a millisecond instead of hanging
//! for the default 30 s. Do not "fix" this into requiring a live database — that would trade a fast,
//! hermetic, always-runnable suite for one that only runs when Docker is up.
//!
//! Tests must be `#[tokio::test]`: the sqlx pool spawns its maintenance task, and `persist::submit`
//! calls `tokio::spawn` inside its `OnceLock` initialiser.
//!
//! # What is deliberately absent
//!
//! `nav` is `None` by default (a supported production state — nav queries fail open, ADR 0005;
//! [`with_los_occluders`](TestMap::with_los_occluders) gives the map real geometry when a test must
//! observe something being *hidden* rather than fail-open visible), `map_script` is `None` by
//! default, and `bot_host` is `None`, which is what keeps the `block_on_in_place` bot read paths in
//! [`map_data_reads`](super::map_data_reads) / [`bot_ops`](super::bot_ops) out of reach. A test that
//! needs the bot host needs a different fixture, not a wider harness.
//!
//! [`with_map_script`](TestMap::with_map_script) is the one exception, and it earns its place: the
//! host↔script contract (which dispatches reach the script, and what the host does with the state
//! the script changed) is itself a source of defects, and none of it is reachable without a script
//! bound. Content scripts stay tested against their own in-crate fixtures; this seam is for the
//! *host* half.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use shared::{HighGuid, ObjectGuid};

use super::{
    AssistanceState, AuraState, BgMode, BgState, BotMirror, BuybackState, CastState, CombatAiState,
    CooldownState, CorpseState, DynObjectState, EscortState, EventCreatureState, FishingState,
    GameEventState, GmState, GoUseState, GossipMenus, GroupSpawnCandidates, GuildCache, HeightMap,
    InstanceState, Instant, InteractionState, LinkingState, LootState, Map, MapCommand, MapData,
    MapKind, MapState, MeleeState, MotionState, Outgoing, PathTemplates, RespawnState,
    ScriptServices, ScriptState, SkipLog, SpawnGroupStore, SpawnPoolState, SpawnRegistry,
    SummonState, ThreatState, TransportState, WanderState, WorldCommand, WorldHandle,
};
use crate::camera;
use crate::cinematics;
use crate::conditions::{ConditionEngine, ConditionStore, VariableManager};
use crate::config::ServerConfig;
use crate::dbscripts::ScriptStore;
use crate::encounters::EncounterStore;
use crate::entities::{Creature, Entity, PetLevelStatsStore, Player};
use crate::game_events::GameEventStore;
use crate::items::ItemUseStore;
use crate::loot::LootStore;
use crate::npc::NpcStore;
use crate::outdoor_pvp::OutdoorPvpState;
use crate::pets;
use crate::quests::QuestStore;
use crate::scripts::{ScriptRegistry, ScriptTexts};
use crate::spells::{SpellStore, SpellTemplate};
use crate::transports::TransportSchedule;
use crate::weather::WeatherChancesStore;
use crate::world::reputation_state::{
    OnKillReputationStore, ReputationRewardRateStore, ReputationSpilloverStore, ReputationStores,
};
use crate::world::saved_variables::SavedVariables;
use crate::world::weather_state::WeatherState;
use crate::world::{bot_travel, world_state};
use crate::{ai::AiStore, tick_metrics::WorldDiffMeter};
use dbc::Dbc;
use tokio::sync::mpsc;

/// The connection URL the harness pool is built from. It is never dialled — `connect_lazy` only
/// parses it — but a syntactically valid URL keeps the failure mode to "this string is malformed",
/// which is a compile-once-and-forget concern rather than an environment one.
const HARNESS_DATABASE_URL: &str = "postgres://harness:harness@127.0.0.1:1/harness";

/// How long the harness pool waits for a connection before giving up. Deliberately tiny: no path
/// under test should reach the database at all, so this turns an accidental one into an immediate,
/// obvious failure instead of a 30-second stall.
const HARNESS_ACQUIRE_TIMEOUT: Duration = Duration::from_millis(1);

/// A live [`MapState`] plus the streams it writes to.
///
/// Build one with [`TestMap::new`], shape it with the `with_*` builders (all of which must run
/// before anything is spawned), populate it with [`spawn_player`](Self::spawn_player) /
/// [`spawn_creature`](Self::spawn_creature), drive the code under test through
/// [`map`](Self::map), and assert on what came out of [`drain_packets`](Self::drain_packets),
/// [`drain_self_commands`](Self::drain_self_commands), or
/// [`drain_world_commands`](Self::drain_world_commands).
pub(crate) struct TestMap {
    /// The map under test, owned by value on the test thread just as the map task owns it.
    map: MapState,
    /// Each spawned player's outbound packet channel — the receiving half of the `SessionSender`
    /// registered in `sim.sessions`, which is where every `MapState::send`/`send_raw`/`broadcast_*`
    /// ultimately lands.
    packets: HashMap<ObjectGuid, crate::session_channel::SessionReceiver>,
    /// The map's own command queue (`sim.self_tx`'s receiver): work the map defers to itself.
    self_rx: mpsc::UnboundedReceiver<MapCommand>,
    /// The world registry's command queue (the `WorldHandle` inside `sim.script_services`): the
    /// cross-map fan-outs a map requests.
    world_rx: mpsc::UnboundedReceiver<WorldCommand>,
    /// Monotonic counter handing each spawned entity a distinct guid.
    next_counter: u32,
}

/// The harness's baseline config: [`ServerConfig::default`] with the *chance-based* switches turned
/// off, so a test measures the behaviour it names instead of a die roll.
///
/// Today that is `Corpse.EmptyLootShow`, whose one-in-three "show an empty window anyway" roll
/// otherwise leaves every empty-corpse test failing a third of the time. A test that wants the
/// switch turns it back on through [`TestMap::with_config`].
fn harness_config() -> ServerConfig {
    let mut config = ServerConfig::default();
    config.corpse.empty_loot_show = false;
    config
}

impl TestMap {
    /// A continent map (`map_id` 0, `instance_id` 0) with every static store empty and no entities.
    ///
    /// Infallible by design — a fixture that returns `Result` makes every test open with `?`
    /// ceremony that hides the Arrange/Act/Assert shape. The only fallible step is parsing
    /// [`HARNESS_DATABASE_URL`], a compile-time constant.
    ///
    /// The field order below mirrors the production literal in
    /// [`run_map`](super::run_map) (world.rs:15325) one-for-one, so a new `MapData` field breaks this
    /// harness at compile time rather than silently defaulting.
    // One field per `MapData` field, deliberately: the mirror is the whole point, and splitting it
    // would break the compile-time coupling. `run_map` carries the same allow for the same literal.
    #[expect(clippy::too_many_lines)]
    pub(crate) fn new() -> Self {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(HARNESS_ACQUIRE_TIMEOUT)
            .connect_lazy(HARNESS_DATABASE_URL)
            .expect("the harness database URL is a valid constant");
        let (self_tx, self_rx) = mpsc::unbounded_channel();
        let (world_tx, world_rx) = mpsc::unbounded_channel();
        let config = Arc::new(harness_config());
        let map_id = 0;
        let instance_id = 0;
        let visibility_cell_radius =
            crate::maps::cell_radius_for_distance(config.visibility.distance_continents);
        let script_services = ScriptServices {
            realm_id: 0,
            registry: Arc::new(ScriptRegistry::default()),
            texts: Arc::new(ScriptTexts::default()),
            gossip_texts: Arc::new(crate::scripts::GossipTexts::default()),
            // Unlike the other stores, this one is NOT empty: an empty `mangos_string` turns every
            // system message into `<error>`, which would make every message assertion in the suite
            // vacuous. `mangos_strings::HARNESS_ROWS` is pinned against the live table by
            // `mangos_string_fixture_matches_the_database`.
            mangos_strings: Arc::new(crate::mangos_strings::harness_strings()),
            world: WorldHandle {
                tx: world_tx,
                diff: Arc::new(WorldDiffMeter::default()),
            },
            world_state: Arc::new(parking_lot::Mutex::new(world_state::WorldState::default())),
            saved_variables: Arc::new(parking_lot::Mutex::new(SavedVariables::default())),
            bot_host_factory: None,
            bot_control: None,
        };
        let map = MapState {
            sim: MapData {
                map_id,
                instance_id,
                bg_testing: false,
                dbc: Arc::new(Dbc::empty()),
                spell_store: Arc::new(SpellStore::empty()),
                weather: WeatherState::new(Arc::new(WeatherChancesStore::empty())),
                pvp_kills: HashMap::new(),
                #[cfg(feature = "metrics")]
                kill_counters: HashMap::new(),
                item_store: Arc::new(ItemUseStore::default()),
                quest_store: Arc::new(QuestStore::default()),
                ai_store: Arc::new(AiStore::default()),
                events: GameEventState::new(Arc::new(GameEventStore::empty())),
                condition_store: Arc::new(ConditionStore::default()),
                condition_engine: Arc::new(ConditionEngine::default()),
                variables: VariableManager::new(),
                encounter_store: Arc::new(EncounterStore::default()),
                instance_team: None,
                mount_allowed: true,
                npc_store: Arc::new(NpcStore::default()),
                script_store: Arc::new(ScriptStore::default()),
                reputation: ReputationStores::new(
                    Arc::new(OnKillReputationStore::default()),
                    Arc::new(ReputationSpilloverStore::default()),
                    Arc::new(ReputationRewardRateStore::default()),
                ),
                pet_levelstats: Arc::new(PetLevelStatsStore::default()),
                transport: TransportState::new(Arc::new(TransportSchedule {
                    specs: Vec::new(),
                    epoch: std::time::Instant::now(),
                    taxi_shortcuts: crate::taxi::TaxiShortcutStore::default(),
                })),
                bot_travel: bot_travel::BotTravelState::default(),
                config,
                kind: MapKind::Continent(OutdoorPvpState::default()),
                outdoor_pvp_shared: crate::outdoor_pvp::OutdoorPvpSnapshot::default(),
                battlemaster_bgs: HashMap::new(),
                bg_level_ranges: HashMap::new(),
                script_services,
                scripts: ScriptState::default(),
                temp_faction_restore: HashMap::new(),
                alive_invisible: HashSet::new(),
                cannot_be_detected_until: HashMap::new(),
                spell_list_runners: HashMap::new(),
                creature_immunity_set: HashMap::new(),
                quest_end_suppressed: false,
                grant_chat_suppressed: false,
                grant_shown_to_group: false,
                cast: CastState::default(),
                creature_killers: HashMap::new(),
                creature_spell_hits: HashMap::new(),
                current_explicit_target: None,
                current_split_count: 1,
                bot_mirror: BotMirror::default(),
                self_tx,
                pool,
                map: Map::with_visibility(map_id, visibility_cell_radius),
                height: HeightMap::new(harness_maps_dir(), map_id),
                maps_root: harness_maps_dir(),
                sessions: HashMap::new(),
                player_saves: HashMap::new(),
                visible: HashMap::new(),
                wander: WanderState::default(),
                confused_origins: HashMap::new(),
                melee: MeleeState::default(),
                respawn: RespawnState::default(),
                ticks: 0,
                selected_ammo: HashMap::new(),
                cooldown_state: CooldownState::default(),
                combo: HashMap::new(),
                last_mana_use: HashMap::new(),
                spawn_groups: SpawnGroupStore::empty(),
                vendor_stock: HashMap::new(),
                go_use: GoUseState::default(),
                summons: SummonState::default(),
                temp_objects: HashMap::new(),
                totem_slots: HashMap::new(),
                totem_owner: HashMap::new(),
                cameras: camera::Cameras::default(),
                fly_by_cameras: Arc::new(cinematics::FlyByCameraStore::default()),
                cinematics: HashMap::new(),
                next_summon_counter: crate::world::summon_state::SYNTHETIC_GUID_BASE,
                dynobj: DynObjectState::default(),
                pending_script_steps: Vec::new(),
                next_script_instance: 0,
                script_start_depth: 0,
                skip_log: SkipLog::default(),
                pending_custom_base_points: HashMap::new(),
                controlled: pets::Registry::default(),
                saved_pets: pets::SavedPets::default(),
                temporary_unsummoned_pet: HashMap::new(),
                pet_corpse_expires: HashMap::new(),
                pet_attacked_by: Vec::new(),
                bg_pet_spell: HashMap::new(),
                spirit_heal_pets: HashSet::new(),
                resurrect_requests: HashMap::new(),
                guardian_owner: HashMap::new(),
                private_fields_shown: HashMap::new(),
                object_slots: HashMap::new(),
                go_summoner: HashMap::new(),
                go_spell: HashMap::new(),
                tamed_entry: HashMap::new(),
                pet_auras: HashMap::new(),
                fishing: FishingState::default(),
                group_candidates: GroupSpawnCandidates::default(),
                aura: AuraState::default(),
                corpse: CorpseState::default(),
                player_skin_ref_loot_id: 0,
                item_expiry: HashMap::new(),
                rituals: HashMap::new(),
                loot_state: LootState::new(Arc::new(LootStore::default())),
                threat_state: ThreatState::default(),
                morph_origins: HashMap::new(),
                custom_mount_display: HashMap::new(),
                death_prevented: HashSet::new(),
                death_prevented_fired: HashSet::new(),
                creature_run_speed: HashMap::default(),
                creature_mount_info: HashMap::default(),
                pet_combat: HashSet::new(),
                ai: HashMap::default(),
                school_lockout: HashMap::default(),
                paths: PathTemplates::default(),
                escort: EscortState::default(),
                gm: GmState::default(),
                damage_immune: HashSet::new(),
                charmed_spell_bar: HashMap::default(),
                damage_split_guard: HashSet::new(),
                damage_mods_applied: HashSet::new(),
                #[cfg(feature = "plugins")]
                pending_plugin_events: Vec::new(),
                #[cfg(feature = "plugins")]
                pending_rewards: Vec::new(),
                // A harness map loads no plugins, so nothing subscribes and every reward site takes
                // its inline path — which is exactly what a unit test wants to exercise.
                #[cfg(feature = "plugins")]
                plugin_reward_hooks: crate::plugins::RewardHooks::default(),
                #[cfg(feature = "plugins")]
                plugin_creature_entries: std::collections::HashSet::new(),
                motion_state: MotionState::default(),
                pending_reactive_summons: HashMap::new(),
                delayed_aggro: Vec::new(),
                spawns: SpawnRegistry::default(),
                // A harness map has no static spawn set to defer, but it still owns a grid registry:
                // the tick sweep and `enter` both reach for it. Five minutes is the `GridCleanUpDelay`
                // default; nothing in this crate unloads a grid, so the value is only ever stored.
                grids: crate::maps::grid::GridRegistry::new(Duration::from_mins(5), true),
                spawn_origins: HashMap::new(),
                areatrigger_teleports: Arc::new(HashMap::new()),
                instance_templates: Arc::new(HashMap::new()),
                tz: jiff::tz::TimeZone::system(),
                pools: SpawnPoolState::default(),
                links: LinkingState::default(),
                door_resets: Vec::new(),
                goober_resets: Vec::new(),
                last_party_stats: HashMap::new(),
                last_lfg_talent_tab: HashMap::new(),
                group_rosters: HashMap::new(),
                group_contexts: HashMap::new(),
                guild_cache: GuildCache::default(),
                raid_markers: HashMap::new(),
                interactions: InteractionState::default(),
                go_in_use: HashSet::new(),
                trap_ready: HashMap::new(),
                custom_anim_on_use: HashSet::new(),
                trap_trigger_on: HashMap::new(),
                disarmed_traps: Vec::new(),
                react_states: HashMap::default(),
                combat_ai: CombatAiState::default(),
                ranged: super::ranged_mode::RangedModeRegistry::default(),
                creature_runs_ooc: HashSet::new(),
                active_objects: HashMap::new(),
                home_activated: HashSet::new(),
                corpse_delay_overrides: HashMap::new(),
                ignore_mmap: HashSet::new(),
                distracted: HashMap::new(),
                stealth_alerted: HashMap::new(),
                ai_rooted: HashSet::new(),
                cannot_enter_combat: HashSet::new(),
                no_call_assist_guids: HashSet::new(),
                visibility_overrides: HashMap::new(),
                pending_sits: HashMap::new(),
                selections: HashMap::new(),
                quest_dividers: HashMap::new(),
                self_res_spells: HashMap::new(),
                player_moving: HashMap::new(),
                player_walking: HashMap::new(),
                pending_zone_updates: HashMap::new(),
                initial_zone_updated: HashSet::new(),
                bug_report_cooldowns: HashMap::new(),
                player_combat_until: HashMap::new(),
                player_combat_tick: HashMap::new(),
                player_forced_combat: HashSet::new(),
                logging_out: HashSet::new(),
                gossip: GossipMenus::default(),
                explore_checked: HashMap::new(),
                buyback: BuybackState::default(),
                pending_teleports: HashSet::new(),
                teleport_zone_changed: HashSet::new(),
                pending_dings: HashSet::new(),
                far_teleports: HashSet::new(),
                fall_apex: HashMap::new(),
                unpersisted_unit_fields: HashSet::new(),
                movement_info: HashMap::new(),
                event_creatures: EventCreatureState::default(),
                equipment_templates: Arc::new(HashMap::new()),
                corpse_delays: Arc::new(HashMap::new()),
                inhabit_types: Arc::new(HashMap::new()),
                creature_speeds: Arc::new(HashMap::new()),
                call_for_help_radii: Arc::new(HashMap::new()),
                no_call_assist_entries: Arc::new(HashSet::new()),
                assistance: AssistanceState::default(),
                detection_ranges: Arc::new(HashMap::new()),
                detection_range_overrides: HashMap::new(),
                interaction_pause_timers: Arc::new(HashMap::new()),
                school_immunities: Arc::new(HashMap::new()),
                // The continent default. A test exercising the instance/battleground widening
                // must set this explicitly — leaving it at 100.0 is what would make such a test
                // vacuous, since that is also the value the bug returned.
                visibility_distance: 100.0,
                visual_waypoints: HashMap::new(),
                bot_clock_epoch: Instant::now(),
                #[cfg(feature = "bot-debug")]
                bot_subscribers: HashMap::new(),
            },
            nav: None,
            los_cache: std::cell::RefCell::new(HashMap::default()),
            map_script: None,
            persisted_instance_data: None,
            bot_host: None,
            // Tests drive bots outside the map loop's bot pass, so nothing resets the budget: leave
            // it unbounded.
            elevator_boardings_left: u32::MAX,
        };
        Self {
            map,
            packets: HashMap::new(),
            self_rx,
            world_rx,
            next_counter: 1,
        }
    }

    /// Replaces the spell store with one seeded from `templates`. Call before spawning.
    #[must_use]
    pub(crate) fn with_spells(
        mut self,
        templates: impl IntoIterator<Item = SpellTemplate>,
    ) -> Self {
        self.map.sim.spell_store = Arc::new(SpellStore::from_templates(templates));
        self
    }

    /// Replaces the spell store with one seeded from `templates` plus
    /// `creature_template_classlevelstats` `BaseDamage` rows, each a `(level, unit class, base
    /// damage)` triple — what a creature's level-scaled spell divides. Call before spawning.
    #[must_use]
    pub(crate) fn with_spells_and_creature_spell_power(
        mut self,
        templates: impl IntoIterator<Item = SpellTemplate>,
        powers: impl IntoIterator<Item = (u32, u8, f32)>,
    ) -> Self {
        let mut store = SpellStore::from_templates(templates);
        for (level, unit_class, base_damage) in powers {
            store.insert_creature_spell_power(level, unit_class, base_damage);
        }
        self.map.sim.spell_store = Arc::new(store);
        self
    }

    /// Replaces the spell store with one seeded from `templates` plus `spell_pet_auras` rows,
    /// each a `(carrier spell, pet entry, aura spell)` triple. Both halves have to go in together:
    /// a pet-aura row is only accepted for a carrier whose template the store already holds (the
    /// loader derives `removeOnChangePet` and the dummy value from it). Call before spawning.
    #[must_use]
    pub(crate) fn with_spells_and_pet_auras(
        mut self,
        templates: impl IntoIterator<Item = SpellTemplate>,
        pet_auras: impl IntoIterator<Item = (u32, u32, u32)>,
    ) -> Self {
        let mut store = SpellStore::from_templates(templates);
        for (carrier, pet_entry, aura) in pet_auras {
            assert!(
                store.insert_pet_aura(carrier, pet_entry, aura),
                "pet-aura carrier {carrier} needs a template with a dummy aura or dummy effect"
            );
        }
        self.map.sim.spell_store = Arc::new(store);
        self
    }

    /// Replaces the spell store with one seeded from `templates` plus `spell_proc_item_enchant`
    /// rows, each a `(proc spell, procs per minute)` pair. Call before spawning.
    ///
    /// A store with no rates sends every weapon-enchant chance down the ladder's lower rungs, so
    /// the PPM rung — the one that reads the weapon's base delay rather than its hasted attack
    /// time — is unreachable without this seam.
    #[must_use]
    pub(crate) fn with_spells_and_item_enchant_ppm(
        mut self,
        templates: impl IntoIterator<Item = SpellTemplate>,
        rates: impl IntoIterator<Item = (u32, f32)>,
    ) -> Self {
        let mut store = SpellStore::from_templates(templates);
        for (spell, ppm) in rates {
            store.insert_item_enchant_ppm(spell, ppm);
        }
        self.map.sim.spell_store = Arc::new(store);
        self
    }

    /// Replaces the spell store with one seeded from `templates` plus `spell_cone` rows, each a
    /// `(first-rank spell, cone degrees)` pair, and `spell_area` rows. Call before spawning.
    ///
    /// A store with neither has every cone at the 60° default and every spell allowed everywhere,
    /// so the tabled arc and the location gate are both unreachable without this seam.
    #[must_use]
    pub(crate) fn with_spells_cones_and_areas(
        mut self,
        templates: impl IntoIterator<Item = SpellTemplate>,
        cones: impl IntoIterator<Item = (u32, i32)>,
        areas: impl IntoIterator<Item = crate::spells::SpellArea>,
    ) -> Self {
        let mut store = SpellStore::from_templates(templates);
        for (spell, degrees) in cones {
            store.insert_cone_degrees(spell, degrees);
        }
        for area in areas {
            store.insert_spell_area(area);
        }
        self.map.sim.spell_store = Arc::new(store);
        self
    }

    /// Binds native `AuraScript`s by spell id. Call before spawning.
    ///
    /// The default registry holds none, so `registry.aura_script(id)` answers `None` for every
    /// spell and the whole script-dispatch limb is unreachable — a removal path that never calls
    /// the hook is indistinguishable from one that does. Any test about WHETHER (and with which
    /// [`AuraRemoveMode`](crate::scripts::AuraRemoveMode)) a script hears its aura leave needs this
    /// seam.
    #[must_use]
    pub(crate) fn with_aura_scripts(
        mut self,
        scripts: impl IntoIterator<Item = (u32, Box<dyn crate::scripts::AuraScript>)>,
    ) -> Self {
        let mut registry = ScriptRegistry::default();
        for (spell, script) in scripts {
            registry.bind_aura(spell, script);
        }
        self.map.sim.script_services.registry = Arc::new(registry);
        self
    }

    /// Installs a script registry binding each `(spell, script)` [`SpellScript`] — the way the
    /// content crate binds a spell's script by id. Replaces any registry installed before.
    ///
    /// [`SpellScript`]: crate::scripts::SpellScript
    #[must_use]
    pub(crate) fn with_spell_scripts(
        mut self,
        scripts: impl IntoIterator<Item = (u32, Box<dyn crate::scripts::SpellScript>)>,
    ) -> Self {
        let mut registry = ScriptRegistry::default();
        for (spell, script) in scripts {
            registry.bind_spell(spell, script);
        }
        self.map.sim.script_services.registry = Arc::new(registry);
        self
    }

    /// Seeds the `gossip_texts` store with `(entry, text)` rows. Call before spawning.
    ///
    /// The default store is empty, so every id-based gossip option resolves to `None` and is
    /// dropped from the menu — a real production state (a database missing the rows) and therefore
    /// indistinguishable from a resolver that never runs. Any test about an id-based gossip option,
    /// and above all any test about the *locale* it resolves in, needs this seam: the shipped
    /// `gossip_texts` carries no locale overrides at all, so a test that leaned on the real table
    /// could never tell a working translation from an ignored one.
    #[must_use]
    pub(crate) fn with_gossip_texts(
        mut self,
        rows: impl IntoIterator<Item = (i32, crate::locales::LocaleText)>,
    ) -> Self {
        self.map.sim.script_services.gossip_texts =
            Arc::new(crate::scripts::GossipTexts::from_rows(rows));
        self
    }

    /// Seeds the NPC store's `gossip_menu_option` lists, keyed by menu id. Call before spawning.
    ///
    /// The default [`NpcStore`] holds no menu rows, so every gossip window comes out empty — a real
    /// production state, and therefore indistinguishable from a menu builder that drops every row.
    /// It is also the only way to put a *translated* option row in front of the builder: the
    /// shipped `locales_gossip_menu_option` has no rows at all, so a test that leaned on the live
    /// table could not tell a resolved locale from an ignored one.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_gossip_menu_options(
        mut self,
        menus: impl IntoIterator<Item = (u32, Vec<crate::npc::GossipOption>)>,
    ) -> Self {
        self.map.sim.npc_store = Arc::new(NpcStore::with_menu_options(menus));
        self
    }

    /// Seeds the NPC store's creature-entry → display-id table. Call before spawning.
    ///
    /// The default [`NpcStore`] answers `0` for every entry, which is indistinguishable from the
    /// "`creature_template` row not found" path — so any branch that first has to *resolve a model*
    /// (a mount aura, above all) is unreachable without this, and a test written against it passes
    /// green whether the code is fixed or not.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_creature_displays(
        mut self,
        displays: impl IntoIterator<Item = (u32, u32)>,
    ) -> Self {
        self.map.sim.npc_store = Arc::new(NpcStore::with_creature_displays(displays));
        self
    }

    /// Seeds the NPC store's display-id → `(bounding_radius, combat_reach)` table
    /// (`creature_model_info`). Call before spawning, and after
    /// [`with_creature_displays`](Self::with_creature_displays) if both are used — that one
    /// replaces the store, while this edits it in place.
    ///
    /// The default [`NpcStore`] knows no models, and an unknown model falls back to the
    /// world-object defaults — the very constants the hitbox port replaced — so without this seam a
    /// test cannot tell a Tauren's real 0.9747 radius from the old blanket 0.389.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_model_geometry(
        mut self,
        models: impl IntoIterator<Item = (u32, (f32, f32))>,
    ) -> Self {
        Arc::get_mut(&mut self.map.sim.npc_store)
            .expect("the harness NPC store is unshared during setup")
            .set_model_geometry(models);
        self
    }

    /// Seeds the NPC store's per-spawn window texts, `npc_text` first options and gameobject
    /// questgiver greetings — what heads a multi-quest giver's quest list. Same ordering rule as
    /// [`with_model_geometry`](Self::with_model_geometry).
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_quest_list_texts(
        mut self,
        spawn_texts: impl IntoIterator<Item = (u32, u32)>,
        titles: impl IntoIterator<Item = (u32, crate::npc::GossipTitle)>,
        go_greetings: impl IntoIterator<Item = (u32, crate::npc::Greeting)>,
    ) -> Self {
        Arc::get_mut(&mut self.map.sim.npc_store)
            .expect("the harness NPC store is unshared during setup")
            .set_quest_list_texts(spawn_texts, titles, go_greetings);
        self
    }

    /// Seeds the NPC store's `creature_template_spells` list for `entry` — the spells a summoned
    /// totem casts. Same ordering rule as [`with_model_geometry`](Self::with_model_geometry).
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_totem_spells(mut self, entry: u32, spells: &[u32]) -> Self {
        Arc::get_mut(&mut self.map.sim.npc_store)
            .expect("the harness NPC store is unshared during setup")
            .set_totem_spells(entry, spells);
        self
    }

    /// Seeds the NPC store's creature-entry → `creature_template.scale` table, the size a transform
    /// aura naming that entry imposes. Same ordering rule as
    /// [`with_model_geometry`](Self::with_model_geometry).
    ///
    /// The default [`NpcStore`] reports every morph as native size, so the branch where a morph
    /// resizes its wearer cannot be reached from a test without this.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_transform_scales(
        mut self,
        scales: impl IntoIterator<Item = (u32, f32)>,
    ) -> Self {
        Arc::get_mut(&mut self.map.sim.npc_store)
            .expect("the harness NPC store is unshared during setup")
            .set_transform_scales(scales);
        self
    }

    /// Seeds the NPC store's per-creature `npc_vendor` lists (`rows`, keyed by creature entry) and
    /// its shared `npc_vendor_template` lists (`templates`, keyed by template id). Call before
    /// spawning.
    ///
    /// The default [`NpcStore`] holds no vendor rows at all, so every creature "sells nothing" —
    /// a real production state, and therefore indistinguishable from a lookup that is broken. Any
    /// test about the vendor window, buying, or the `.npc additem`/`.npc delitem` editors needs
    /// this seam.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_vendor_items(
        mut self,
        rows: impl IntoIterator<Item = (u32, Vec<crate::npc::VendorItemRow>)>,
        templates: impl IntoIterator<Item = (u32, Vec<crate::npc::VendorItemRow>)>,
    ) -> Self {
        self.map.sim.npc_store = Arc::new(NpcStore::with_vendors(rows, templates));
        self
    }

    /// Seeds the quest store with `templates` and the `creature_questrelation` rows that make
    /// `starts` creature entries offer them. Call before spawning.
    ///
    /// Both halves are needed: a template nobody gives is never listed, so a test with templates
    /// alone cannot tell a menu that carries quests from one that drops them.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_creature_quests(
        mut self,
        templates: impl IntoIterator<Item = crate::quests::QuestTemplate>,
        starts: impl IntoIterator<Item = (u32, Vec<u32>)>,
    ) -> Self {
        self.map.sim.quest_store = Arc::new(QuestStore::with_creature_starts(templates, starts));
        self
    }

    /// Installs a whole [`QuestStore`], for a test whose subject is the quest templates themselves
    /// rather than who hands them out. Call before spawning.
    #[must_use]
    pub(crate) fn with_quest_store(mut self, store: QuestStore) -> Self {
        self.map.sim.quest_store = Arc::new(store);
        self
    }

    /// Seeds the npc store's `npc_trainer` half with `(entry, rows)` lists, so those creatures have
    /// training to offer. Call before spawning.
    ///
    /// The default empty store makes `Creature::IsTrainerOf` fail for every creature, so the trainer
    /// window is unreachable without this seam — and a test that cannot reach the success path
    /// cannot tell a working trainer from a broken one.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_trainer_spells(
        mut self,
        rows: impl IntoIterator<Item = (u32, Vec<crate::npc::TrainerSpellRow>)>,
    ) -> Self {
        self.map.sim.npc_store = Arc::new(NpcStore::with_trainer_spells(rows));
        self
    }

    /// Seeds the loot store's `item_template` half with `(entry, name)` pairs, so those entries are
    /// KNOWN items with a printable name. Call before spawning.
    ///
    /// See [`LootStore::with_named_items`] for why the default empty store makes a success-path
    /// assertion unreachable.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_named_items<'a>(
        mut self,
        items: impl IntoIterator<Item = (u32, &'a str)>,
    ) -> Self {
        self.map.sim.loot_state = LootState::new(Arc::new(LootStore::with_named_items(items)));
        self
    }

    /// Seeds the loot store with `(entry, display_id, inventory_type)` items — entries that are
    /// KNOWN and carry a MODEL. Call before spawning.
    ///
    /// See [`LootStore::with_modeled_items`] for why the zero display id the sibling seams seed
    /// cannot stand in for a projectile-block assertion.
    #[must_use]
    #[cfg(any(test, feature = "testkit"))]
    pub(crate) fn with_modeled_items(
        mut self,
        items: impl IntoIterator<Item = (u32, u32, u8)>,
    ) -> Self {
        self.map.sim.loot_state = LootState::new(Arc::new(LootStore::with_modeled_items(items)));
        self
    }

    /// Seeds the loot store with `(entry, spell_charges_base)` items — entries that are KNOWN and
    /// carry charges. Call before spawning.
    ///
    /// See [`LootStore::with_charged_items`] for why
    /// [`with_named_items`](Self::with_named_items)' zero base cannot stand in.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_charged_items(
        mut self,
        items: impl IntoIterator<Item = (u32, i32)>,
    ) -> Self {
        self.map.sim.loot_state = LootState::new(Arc::new(LootStore::with_charged_items(items)));
        self
    }

    /// Seeds the loot store with `(entry, stack_size)` items — entries that are KNOWN and STACK.
    /// Call before spawning.
    ///
    /// See [`LootStore::with_stackable_items`] for why the unstackable sibling seams cannot reach a
    /// stack-merge branch.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_stackable_items(
        mut self,
        items: impl IntoIterator<Item = (u32, u32)>,
    ) -> Self {
        self.map.sim.loot_state = LootState::new(Arc::new(LootStore::with_stackable_items(items)));
        self
    }

    /// Seeds `pet_levelstats` rows and the player XP-per-level curve. Call before spawning.
    ///
    /// The default [`PetLevelStatsStore`] is empty, so every `get` answers `None` and every XP
    /// lookup answers `0` — indistinguishable from "no row for this pet/level", which is the branch
    /// production takes only when the content DB is broken. Any test about pet *stat scaling*, pet
    /// levelling, or the loyalty XP gate needs this seam or it asserts against the degraded path.
    /// `xp_for_level` is indexed by level, the shape `PetLevelStatsStore::load` builds.
    #[must_use]
    pub(crate) fn with_pet_levelstats(
        mut self,
        stats: impl IntoIterator<Item = ((u32, u8), crate::entities::PetLevelStats)>,
        xp_for_level: Vec<u32>,
    ) -> Self {
        self.map.sim.pet_levelstats = Arc::new(PetLevelStatsStore::from_parts(
            stats.into_iter().collect(),
            xp_for_level,
        ));
        self
    }

    /// Seeds the NPC store's `pet_name_generation` word lists (`(entry, half, word)`). Call before
    /// spawning.
    ///
    /// The default [`NpcStore`] holds none, which is indistinguishable from a realm whose
    /// `pet_name_generation` import failed — the generator then falls back to the creature template
    /// name and a test about generated names passes green whether the code works or not.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn with_pet_name_parts(
        mut self,
        words: impl IntoIterator<Item = (u32, u8, &'static str)>,
    ) -> Self {
        self.map.sim.npc_store = Arc::new(NpcStore::default().with_pet_name_parts(words));
        self
    }

    /// Seeds the DBC tables through `build`, starting from [`Dbc::empty`]. Call before spawning.
    #[must_use]
    pub(crate) fn with_dbc(mut self, build: impl FnOnce(&mut Dbc)) -> Self {
        let mut dbc = Dbc::empty();
        build(&mut dbc);
        self.map.sim.dbc = Arc::new(dbc);
        self
    }

    /// Seeds the cinematic camera paths through `build`, starting from an empty store. Call before
    /// spawning.
    ///
    /// The default store is empty — the shape of a data root with no `cameras/` directory — and a
    /// cinematic whose camera has no path never summons a remote-sight object at all, so anything
    /// asserting on the follow needs this seam.
    #[must_use]
    pub(crate) fn with_fly_by_cameras(
        mut self,
        build: impl FnOnce(&mut cinematics::FlyByCameraStore),
    ) -> Self {
        let mut store = cinematics::FlyByCameraStore::default();
        build(&mut store);
        self.map.sim.fly_by_cameras = Arc::new(store);
        self
    }

    /// Gives the map real line-of-sight geometry: the listed world-space triangles become the only
    /// occluders on it. Call before spawning.
    ///
    /// The default `nav: None` is a supported production state, but every line-of-sight query on it
    /// **fails open** (ADR 0005) — so a test written against a `LoS` conjunct without this passes
    /// whether the conjunct exists or not. Anything asserting that geometry *hides* something needs
    /// this seam. Note the unit queries lift both endpoints by 2 yards (eye height), so a wall must
    /// span that.
    #[must_use]
    pub(crate) fn with_los_occluders(mut self, triangles: &[[(f32, f32, f32); 3]]) -> Self {
        self.map.nav = Some(nav::NavMap::from_occluders("harness", triangles));
        self
    }

    /// Gives the map a real TERRAIN navmesh, generated from `tiles` exactly as the offline build
    /// generates one, so a route query answers over a walkable surface instead of failing open: a
    /// floor, a ledge with no way up, a steep ramp. Line of sight still fails open (there is no
    /// collision geometry). Call before spawning.
    ///
    /// # Panics
    /// Panics when a tile yields no walkable polygon — a broken fixture — or its artifact cannot
    /// be written.
    #[must_use]
    pub(crate) fn with_terrain_navmesh(mut self, tiles: &[nav_geom::CollisionTile]) -> Self {
        static FIXTURE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "omangos-harness-terrain-{}-{}",
            std::process::id(),
            FIXTURE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let nav = nav::NavMap::from_terrain(&dir, "harness", tiles)
            .expect("the fixture terrain has a walkable surface");
        // The meshes are mapped: the files can go.
        std::fs::remove_dir_all(&dir).ok();
        self.map.nav = Some(nav);
        self
    }

    /// [`with_los_occluders`](Self::with_los_occluders) with the geometry tagged as **M2 doodads**:
    /// it occludes only for the queries that leave the reference's `ignoreM2Model` at its `false`
    /// default, and is transparent to the ones that set it. The seam for asserting that a call site
    /// passes the same value its upstream counterpart does.
    #[must_use]
    pub(crate) fn with_doodad_occluders(mut self, triangles: &[[(f32, f32, f32); 3]]) -> Self {
        self.map.nav = Some(nav::NavMap::from_doodads("harness", triangles));
        self
    }

    /// [`with_los_occluders`](Self::with_los_occluders) with the geometry tagged as an **indoor**
    /// WMO group, so anyone standing above it is under a roof. The seam for the `ONLY_OUTDOORS`
    /// cast refusal and the indoor aura strip: with `nav: None`, or with ordinary outdoor
    /// geometry, `is_indoors` answers "no" and neither rule can be observed.
    #[must_use]
    pub(crate) fn with_indoor_occluders(mut self, triangles: &[[(f32, f32, f32); 3]]) -> Self {
        self.map.nav = Some(nav::NavMap::from_indoor_occluders("harness", triangles));
        self
    }

    /// Gives the map a **dynamic** collision model for `display_id`, built from the model-space
    /// `triangles`, so a spawned gameobject of that display occludes line of sight.
    ///
    /// The counterpart of [`with_los_occluders`](Self::with_los_occluders) for the reference's
    /// `Map::m_dyn_tree`: the static geometry is what the map files ship, this is what the server
    /// spawns (a door, a summoned ice block). Placement itself still runs through the normal path —
    /// spawn the object, then let `sync_gameobject_collision_models` place it — so a test exercises
    /// the real registration, not a bypass. Call before spawning.
    #[must_use]
    pub(crate) fn with_gameobject_model(
        mut self,
        display_id: u32,
        triangles: &[[(f32, f32, f32); 3]],
    ) -> Self {
        let nav = self
            .map
            .nav
            .get_or_insert_with(|| nav::NavMap::from_occluders("harness", &[]));
        nav.install_gameobject_model(display_id, triangles);
        self
    }

    /// Gives the map a **model navmesh** for `display_id` — a transport deck — generated from the
    /// model-space `triangles` exactly as the offline build generates a transport's, so a passenger
    /// of a transport with that display paths across the deck. The seam for upstream's
    /// `MMapManager::GetModelNavMeshQuery`; without it every deck leg is the straight shortcut.
    ///
    /// # Panics
    /// Panics when the triangles yield no walkable polygon — a broken fixture.
    #[must_use]
    pub(crate) fn with_gameobject_navmesh(
        mut self,
        display_id: u32,
        triangles: &[[(f32, f32, f32); 3]],
    ) -> Self {
        let nav = self
            .map
            .nav
            .get_or_insert_with(|| nav::NavMap::from_occluders("harness", &[]));
        nav.install_gameobject_navmesh(display_id, triangles)
            .expect("the fixture deck has a walkable surface");
        self
    }

    /// Adjusts the server config through `build`, starting from [`ServerConfig::default`]. Call
    /// before spawning: the visibility radius derived from it is baked into the entity grid.
    #[must_use]
    pub(crate) fn with_config(mut self, build: impl FnOnce(&mut ServerConfig)) -> Self {
        let mut config = harness_config();
        build(&mut config);
        let radius = crate::maps::cell_radius_for_distance(config.visibility.distance_continents);
        self.map.sim.config = Arc::new(config);
        self.map.sim.map = Map::with_visibility(self.map.sim.map_id, radius);
        self
    }

    /// Installs the shared `instance_template` table (`map` → template).
    ///
    /// A seam, not a stub: the harness starts with an empty table, so every consumer — the corpse
    /// query's instance→entrance remap above all — silently takes its "no template" arm, which is
    /// indistinguishable from the remap not being implemented at all. Callers supply the ghost
    /// entrance already carrying its terrain `z`, the way
    /// [`resolve_ghost_entrance_heights`](crate::entities::resolve_ghost_entrance_heights) leaves it
    /// at startup.
    #[must_use]
    pub(crate) fn with_instance_templates(
        mut self,
        templates: HashMap<u32, crate::entities::InstanceTemplate>,
    ) -> Self {
        self.map.sim.instance_templates = Arc::new(templates);
        self
    }

    /// Binds a map script, the way `run_map` binds the one registered for this map id.
    ///
    /// Only the *host* side of the contract is meant to be driven through here — which callbacks
    /// reach the script, and what the host does afterwards with state the script changed. A content
    /// script's own behaviour belongs in a fixture next to that script, where it needs no map at all.
    #[must_use]
    pub(crate) fn with_map_script(mut self, script: Box<dyn crate::scripts::MapScript>) -> Self {
        self.map.map_script = Some(script);
        self.map.persisted_instance_data = self.map.instance_data_snapshot();
        self
    }

    /// Installs the `areatrigger_teleport` table this map's entrance gate resolves against.
    ///
    /// A seam, not a stub: the harness starts with an empty table, so `CMSG_AREATRIGGER` always
    /// takes the "unknown trigger" arm and the whole lock-status gate (level / item / quest / raid
    /// group / per-hour instance throttle) is unreachable from a test — indistinguishable from the
    /// gate not existing.
    #[must_use]
    pub(crate) fn with_areatrigger_teleports(
        mut self,
        triggers: HashMap<u32, crate::entities::AreaTriggerTeleport>,
    ) -> Self {
        self.map.sim.areatrigger_teleports = Arc::new(triggers);
        self
    }

    /// Re-homes the map onto `map_id`/`instance_id`, re-deriving [`MapKind`] exactly as
    /// [`run_map`](super::run_map) does (a battleground map id, then any instance, then continent).
    /// Call before spawning — it rebuilds the (empty) entity grid and terrain handle.
    #[must_use]
    pub(crate) fn with_map_id(mut self, map_id: u32, instance_id: u32) -> Self {
        let config = Arc::clone(&self.map.sim.config);
        let visibility_distance = if instance_id == 0 {
            config.visibility.distance_continents
        } else if crate::bg::BattlegroundType::from_map_id(map_id).is_some() {
            config.visibility.distance_bg_arenas
        } else {
            config.visibility.distance_instances
        };
        self.map.sim.map_id = map_id;
        self.map.sim.instance_id = instance_id;
        self.map.sim.kind = match BgMode::for_map(map_id, instance_id) {
            Some(mode) => MapKind::Battleground(BgState::new(mode)),
            None if instance_id != 0 => MapKind::Dungeon(InstanceState::default()),
            None => MapKind::Continent(OutdoorPvpState::default()),
        };
        self.map.sim.map = Map::with_visibility(
            map_id,
            crate::maps::cell_radius_for_distance(visibility_distance),
        );
        self.map.sim.height = HeightMap::new(harness_maps_dir(), map_id);
        self
    }

    /// Places a player on the map with its own session channel, returning its guid.
    ///
    /// The player starts from [`Player::test_dummy`] with a fresh guid and this map's id already
    /// applied; `build` then shapes it (including overriding the guid, if a test needs a fixed one).
    pub(crate) fn spawn_player(&mut self, build: impl FnOnce(&mut Player)) -> ObjectGuid {
        let mut player = Player::test_dummy();
        player.guid = ObjectGuid::from_high_counter(HighGuid::Player, self.take_counter());
        player.position.map = self.map.sim.map_id;
        let dummy = (player.base_health, player.max_health, player.base_mana);
        build(&mut player);
        // Any aura landing or lifting re-derives the pools from the BASE values (plus stat and gear
        // bonuses, which a harness without class-level rows leaves at zero). A fixture that set only
        // the maximum would see it snap back to the dummy's base — health to 20, mana to 0 — on the
        // first aura, and need a manual refill. So a maximum set without its base becomes the base
        // too: the re-derivation then reproduces it. A fixture that sets a base keeps its own.
        if player.base_health == dummy.0 && player.max_health != dummy.1 {
            player.base_health = player.max_health;
        }
        if player.base_mana == dummy.2
            && player.max_power != 0
            && crate::entities::power_kind(player.class) == crate::entities::PowerKind::Mana
        {
            player.base_mana = player.max_power;
        }
        let guid = player.guid;
        let (tx, rx) = crate::session_channel::session_channel(0, "client");
        self.map.sim.sessions.insert(guid, tx);
        self.packets.insert(guid, rx);
        self.map.sim.map.add(Entity::Player(player));
        guid
    }

    /// Places a creature on the map, returning its guid. Creatures have no session, so nothing they
    /// are sent is observable directly — assert on the packets of a player who can see them.
    pub(crate) fn spawn_creature(&mut self, build: impl FnOnce(&mut Creature)) -> ObjectGuid {
        let mut creature = Creature::test_dummy();
        let counter = self.take_counter();
        let placeholder =
            ObjectGuid::from_high_entry_counter(HighGuid::Unit, creature.entry, counter);
        creature.guid = placeholder;
        creature.position.map = self.map.sim.map_id;
        let dummy_defaults = creature.entry_defaults;
        build(&mut creature);
        // What `build` set is the fixture's template: a respawn puts it back. A `build` that set
        // its own defaults keeps them.
        if creature.entry_defaults == dummy_defaults {
            creature.capture_entry_defaults();
        }
        // Rebuild the guid from the entry `build` actually chose. A 1.12 creature guid ENCODES its
        // template entry, so production can never have the two disagree — but building the guid
        // before `build` ran meant every fixture creature carried the default entry in its guid
        // whatever `build` set on the struct. Anything keyed by `guid.entry()` (template school
        // immunity, the vendor and trainer stores, `creature_immunities`) then looked up the wrong
        // template and silently found nothing, so a test could assert the absence of a behaviour it
        // had never actually enabled.
        //
        // A `build` that sets its own guid outright still wins — that is deliberate, and detected by
        // comparing against the placeholder rather than by assuming.
        if creature.guid == placeholder {
            creature.guid =
                ObjectGuid::from_high_entry_counter(HighGuid::Unit, creature.entry, counter);
        }
        let guid = creature.guid;
        self.map.sim.map.add(Entity::Creature(creature));
        guid
    }

    /// Places a gameobject on the map, returning its guid. `build` shapes the default (entry 1,
    /// `GAMEOBJECT_TYPE_CHEST`, at the map origin) before it is added.
    pub(crate) fn spawn_gameobject(
        &mut self,
        build: impl FnOnce(&mut crate::entities::GameObject),
    ) -> ObjectGuid {
        let counter = self.take_counter();
        let mut object = crate::entities::GameObject {
            guid: ObjectGuid::from_high_entry_counter(HighGuid::GameObject, 1, counter),
            entry: 1,
            position: crate::entities::Position {
                map: self.map.sim.map_id,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            rotation: [0.0; 4],
            display_id: 0,
            // `GAMEOBJECT_TYPE_CHEST` — the type the delayed-script findings turn on.
            go_type: 3,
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
        build(&mut object);
        // Keep the guid's entry part in step with whatever `build` set.
        object.guid =
            ObjectGuid::from_high_entry_counter(HighGuid::GameObject, object.entry, counter);
        let guid = object.guid;
        // The create-time `GO_ACTIVATED` a start-open door/button is born with. The rest of
        // `place_gameobject` (the GO-AI spawn dispatch, the instance script's `OnObjectCreate`) is
        // deliberately not run here — a harness object stands in for a spawn row, not for a scripted
        // map — but this half is object state, not a hook, and a door without it is a door in a
        // state the server never actually creates.
        // upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Create`
        let latch = crate::world::go_use_state::door_spawn_latch(
            object.go_type,
            object.data[0],
            object.data[2],
        );
        self.map.sim.map.add(Entity::GameObject(object));
        self.map.latch_start_open_door(guid, latch);
        // A harness object stands in for a `gameobject`-table spawn, so it is registered like one:
        // that registry membership is what `GameObject::HasStaticDBSpawnData` answers, and an
        // unregistered object is a *wild summon* — destroyed rather than respawned when it leaves
        // the world. Use [`summon_gameobject`](Self::summon_gameobject) for that case.
        // upstream: classic/src/game/Entities/GameObject.cpp `GameObject::HasStaticDBSpawnData`
        self.map.sim.spawns.gameobject_guids.insert(counter, guid);
        guid
    }

    /// Places a **wild-summoned** game object: one with no `gameobject` row behind it, as a spell,
    /// script, AI or GM temp object is. Identical to [`spawn_gameobject`](Self::spawn_gameobject)
    /// except that the spawn registry never learns about it, which is exactly what makes
    /// `GameObject::HasStaticDBSpawnData` false for it.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::HasStaticDBSpawnData`
    pub(crate) fn summon_gameobject(
        &mut self,
        build: impl FnOnce(&mut crate::entities::GameObject),
    ) -> ObjectGuid {
        let guid = self.spawn_gameobject(build);
        self.map.sim.spawns.gameobject_guids.remove(&guid.counter());
        guid
    }

    /// Everything sent to `who` since the last drain, oldest first. Empty for an unknown guid.
    pub(crate) fn drain_packets(&mut self, who: ObjectGuid) -> Vec<Outgoing> {
        let mut out = Vec::new();
        if let Some(rx) = self.packets.get_mut(&who) {
            while let Ok(packet) = rx.try_recv() {
                out.push(packet);
            }
        }
        out
    }

    /// The SMSG opcodes sent to `who` since the last drain, oldest first.
    ///
    /// Read off the wire rather than off the enum: a typed message is serialized with its real
    /// header and the opcode taken from bytes 2..4 (little-endian, as the 1.12 server header lays it
    /// out), and a `Raw` packet reports the opcode it carries. Non-packet [`Outgoing`] variants
    /// (`TransferToMap`, `Disconnect`, `SetMute`) have no opcode and are skipped — match on
    /// [`drain_packets`](Self::drain_packets) for those.
    pub(crate) fn sent_opcodes(&mut self, who: ObjectGuid) -> Vec<wire::ServerOpcode> {
        self.drain_packets(who)
            .iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, .. } => Some(*opcode),
                Outgoing::TransferToMap { .. }
                | Outgoing::Disconnect
                | Outgoing::SetMute { .. } => None,
            })
            .collect()
    }

    /// Everything the map queued for itself since the last drain, oldest first. `pub(super)`, not
    /// `pub(crate)`: [`MapCommand`] is private to [`world`](super), so this is as wide as its own
    /// return type allows.
    pub(super) fn drain_self_commands(&mut self) -> Vec<MapCommand> {
        let mut out = Vec::new();
        while let Ok(command) = self.self_rx.try_recv() {
            out.push(command);
        }
        out
    }

    /// Everything the map asked the world registry to do since the last drain, oldest first.
    /// `pub(super)` for the same reason as [`drain_self_commands`](Self::drain_self_commands):
    /// [`WorldCommand`] is private to [`world`](super).
    pub(super) fn drain_world_commands(&mut self) -> Vec<WorldCommand> {
        let mut out = Vec::new();
        while let Ok(command) = self.world_rx.try_recv() {
            out.push(command);
        }
        out
    }

    /// Plays the registry for every dungeon door the map has asked about: each pending
    /// [`WorldCommand::AreaTriggerLock`] is answered `Ok` — the live destination copy has room, no
    /// encounter running and no conflicting bind — and the door opens on the map at once. Every
    /// other world command is left queued for the test to drain.
    pub(super) fn admit_dungeon_doors(&mut self) {
        for command in self.drain_world_commands() {
            match command {
                WorldCommand::AreaTriggerLock { player, at, .. } => {
                    self.map.finish_areatrigger_dungeon_entry(
                        player.guid,
                        &at,
                        super::area_lock::AreaLockStatus::Ok,
                    );
                }
                other => {
                    let _ = self.map.sim.script_services.world.tx.send(other);
                }
            }
        }
    }

    /// The map under test. Deliberately an escape hatch rather than a facade: `MapState` is tens of
    /// thousands of lines of surface, and wrapping it would only add a second thing to keep in sync.
    pub(crate) fn map(&mut self) -> &mut MapState {
        &mut self.map
    }

    /// The next entity counter, so no two spawned entities share a guid.
    fn take_counter(&mut self) -> u32 {
        let counter = self.next_counter;
        self.next_counter += 1;
        counter
    }
}

/// The `maps/` root the harness's [`HeightMap`] reads from. Terrain tiles load lazily and a missing
/// tile is simply `None` (`crates/terrain/src/lib.rs`), so a path that cannot exist yields the same
/// "no extracted terrain" behaviour a data-less server has, with no I/O beyond a failed open.
fn harness_maps_dir() -> std::path::PathBuf {
    std::path::PathBuf::from("/nonexistent/omangos-test-harness/maps")
}

#[cfg(test)]
mod tests {
    use super::TestMap;
    use crate::world::{MapCommand, MapKind, WorldCommand};

    #[tokio::test]
    async fn a_fresh_harness_map_is_an_empty_continent() {
        let map = TestMap::new();

        assert_eq!(map.map.sim.map_id, 0);
        assert_eq!(map.map.sim.instance_id, 0);
        assert!(matches!(map.map.sim.kind, MapKind::Continent(_)));
        assert!(map.map.sim.map.is_empty());
        assert!(map.map.nav.is_none());
        assert!(map.map.bot_host.is_none());
        // The production seed values that a blanket `Default` would have silently flattened.
        assert_eq!(
            map.map.sim.next_summon_counter,
            crate::world::summon_state::SYNTHETIC_GUID_BASE
        );
        assert_eq!(map.map.sim.current_split_count, 1);
    }

    #[tokio::test]
    async fn the_builders_reshape_the_map_before_anything_spawns() {
        let mut map = TestMap::new()
            .with_config(|config| config.server.max_player_level = 42)
            .with_dbc(|dbc| dbc.maps.rows.clear())
            .with_spells(std::iter::empty())
            .with_map_id(389, 7);

        assert_eq!(map.map.sim.config.server.max_player_level, 42);
        assert_eq!(map.map.sim.map_id, 389);
        assert_eq!(map.map.sim.instance_id, 7);
        assert!(matches!(map.map.sim.kind, MapKind::Dungeon(_)));
        // `with_map_id` re-homes the grid too, or entities would index against the old map.
        assert_eq!(map.map().sim.map.id(), 389);
    }

    #[tokio::test]
    async fn each_spawned_player_gets_its_own_observable_packet_stream() {
        let mut map = TestMap::new();
        let first = map.spawn_player(|player| player.name = "First".to_owned());
        let second = map.spawn_player(|player| player.name = "Second".to_owned());
        assert_ne!(first, second);

        // Any packet will do; `pong` is the smallest one `wire::server` builds.
        let (opcode, body) = wire::server::session::pong(7);
        map.map().send_raw(first, opcode, body);

        assert_eq!(map.sent_opcodes(first), vec![opcode]);
        assert!(map.drain_packets(second).is_empty());
        // Drained streams do not repeat themselves.
        assert!(map.drain_packets(first).is_empty());
    }

    #[tokio::test]
    async fn a_spawned_creature_joins_the_entity_grid() {
        let mut map = TestMap::new();
        let creature = map.spawn_creature(|unit| unit.name = "Target Dummy".to_owned());

        assert!(map.map().sim.map.get(creature).is_some());
        assert_eq!(map.map().sim.map.len(), 1);
    }

    #[tokio::test]
    async fn the_map_and_world_command_queues_are_both_observable() {
        let mut map = TestMap::new();
        let player = map.spawn_player(|_| {});

        // The map's own deferred-work queue: the harness holds the receiver paired with `self_tx`.
        let _ = map
            .map()
            .sim
            .self_tx
            .send(MapCommand::AttackStop { attacker: player });
        // A cross-map fan-out the map asks the world registry for.
        map.map()
            .sim
            .script_services
            .world
            .announce("harness".to_owned());

        assert!(matches!(
            map.drain_self_commands().as_slice(),
            [MapCommand::AttackStop { attacker }] if *attacker == player
        ));
        assert!(matches!(
            map.drain_world_commands().as_slice(),
            [WorldCommand::Announce { text }] if text == "harness"
        ));
    }
}

/// Synthetic terrain for [`TestMap::with_terrain_navmesh`]: one ADT, `(32, 32)`, whose high corner
/// is the world origin (server x, y in (-533.33, 0]).
///
/// Two separate pieces of ground:
///
/// - the PLAIN: a flat floor over x -120..-6, y -40..-6 at z 0, with a 3-yard [`LEDGE`] block
///   standing on it — its top is walkable, but nothing leads up;
/// - the HILL: a lower floor (x -120..-90), a 55° ramp (x -90..-86) and an upper floor (x -86..-60)
///   over y -80..-50 — the ramp, steep enough to be `NAV_AREA_GROUND_STEEP`, is the only way up.
#[cfg(test)]
pub(crate) mod terrain {
    use glam::Vec3;
    use nav_geom::{CollisionTile, TriTag};

    /// The ADT the terrain is generated on.
    pub(crate) const ADT: (i32, i32) = (32, 32);
    /// A point in the middle of the plain.
    pub(crate) const PLAIN: (f32, f32, f32) = (-70.0, -23.0, 0.0);
    /// Another plain point, reachable from [`PLAIN`].
    pub(crate) const PLAIN_FAR: (f32, f32, f32) = (-100.0, -23.0, 0.0);
    /// Two yards beyond the plain's east edge: off the mesh, within the 5-yard box of it.
    pub(crate) const BESIDE_PLAIN: (f32, f32, f32) = (-4.0, -23.0, 0.0);
    /// The top of the ledge block on the plain.
    pub(crate) const LEDGE: (f32, f32, f32) = (-23.0, -23.0, 3.0);
    /// The foot of the hill's lower floor.
    pub(crate) const HILL_FOOT: (f32, f32, f32) = (-110.0, -65.0, 0.0);

    /// The 55° ramp's rise over its 4-yard run.
    fn ramp_rise() -> f32 {
        4.0 * 55.0_f32.to_radians().tan()
    }

    /// The hill's upper floor, up the steep ramp from [`HILL_FOOT`].
    pub(crate) fn hill_top() -> (f32, f32, f32) {
        (-70.0, -65.0, ramp_rise())
    }

    fn quad(
        tile: &mut CollisionTile,
        (x0, y0, x1, y1): (f32, f32, f32, f32),
        z: impl Fn(f32) -> f32,
    ) {
        let v = |x: f32, y: f32| Vec3::new(x, y, z(x));
        tile.push_triangle(v(x0, y0), v(x1, y0), v(x1, y1), TriTag::TERRAIN);
        tile.push_triangle(v(x0, y0), v(x1, y1), v(x0, y1), TriTag::TERRAIN);
    }

    /// A flat floor over the rectangle at height `z`, in 4-yard quads.
    fn floor(tile: &mut CollisionTile, (x0, y0, x1, y1): (f32, f32, f32, f32), z: f32) {
        let mut x = x0;
        while x < x1 {
            let mut y = y0;
            while y < y1 {
                quad(tile, (x, y, (x + 4.0).min(x1), (y + 4.0).min(y1)), |_| z);
                y += 4.0;
            }
            x += 4.0;
        }
    }

    /// The four sides and the top of a block of height `h` standing on the floor.
    fn block(tile: &mut CollisionTile, (x0, y0, x1, y1): (f32, f32, f32, f32), h: f32) {
        let mut side = |a: Vec3, b: Vec3| {
            let (c, d) = (Vec3::new(b.x, b.y, h), Vec3::new(a.x, a.y, h));
            tile.push_triangle(a, b, c, TriTag::TERRAIN);
            tile.push_triangle(a, c, d, TriTag::TERRAIN);
        };
        side(Vec3::new(x0, y0, 0.0), Vec3::new(x1, y0, 0.0));
        side(Vec3::new(x1, y0, 0.0), Vec3::new(x1, y1, 0.0));
        side(Vec3::new(x1, y1, 0.0), Vec3::new(x0, y1, 0.0));
        side(Vec3::new(x0, y1, 0.0), Vec3::new(x0, y0, 0.0));
        floor(tile, (x0, y0, x1, y1), h);
    }

    /// The top of [`plain_with_pillar`]'s pillar.
    pub(crate) const PILLAR_TOP: (f32, f32, f32) = (-60.0, -23.0, 3.0);

    /// The plain's floor with a 2-yard-square, 3-yard-tall pillar standing on it — placed-model
    /// (WMO) geometry, so it is in the tile's collision BVH (the vmap), and too small a top to
    /// carry a navmesh polygon. Nothing else on the tile is a model.
    pub(crate) fn plain_with_pillar() -> CollisionTile {
        let mut tile = CollisionTile::empty(ADT);
        floor(&mut tile, (-120.0, -40.0, -6.0, -6.0), 0.0);
        let (cx, cy, top) = PILLAR_TOP;
        let (x0, y0, x1, y1) = (cx - 1.0, cy - 1.0, cx + 1.0, cy + 1.0);
        let corners = [
            Vec3::new(x0, y0, 0.0),
            Vec3::new(x1, y0, 0.0),
            Vec3::new(x1, y1, 0.0),
            Vec3::new(x0, y1, 0.0),
        ];
        let lift = |v: Vec3| Vec3::new(v.x, v.y, top);
        for (&a, &b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            tile.push_triangle(a, b, lift(b), TriTag::WMO);
            tile.push_triangle(a, lift(b), lift(a), TriTag::WMO);
        }
        let [sw, se, ne, nw] = corners.map(lift);
        tile.push_triangle(sw, se, ne, TriTag::WMO);
        tile.push_triangle(sw, ne, nw, TriTag::WMO);
        tile
    }

    /// The near shore of [`trench`]: a point on its west floor.
    pub(crate) const TRENCH_WEST: (f32, f32, f32) = (-70.0, -23.0, 0.0);
    /// A point on [`trench`]'s east floor, 20 yards beyond the trench.
    pub(crate) const TRENCH_EAST: (f32, f32, f32) = (-30.0, -23.0, 0.0);

    /// Two floors at height 0 split north-south by a 3-yard trench with no floor at all
    /// (x -50 to -47): neither floor's polygons reach the other's.
    pub(crate) fn trench() -> CollisionTile {
        let mut tile = CollisionTile::empty(ADT);
        floor(&mut tile, (-120.0, -40.0, -50.0, -6.0), 0.0);
        floor(&mut tile, (-47.0, -40.0, -6.0, -6.0), 0.0);
        tile
    }

    /// The plain (with its ledge) and the hill.
    pub(crate) fn plain_and_hill() -> CollisionTile {
        let mut tile = CollisionTile::empty(ADT);
        floor(&mut tile, (-120.0, -40.0, -6.0, -6.0), 0.0);
        block(&mut tile, (-30.0, -30.0, -16.0, -16.0), 3.0);
        let rise = ramp_rise();
        floor(&mut tile, (-120.0, -80.0, -90.0, -50.0), 0.0);
        let mut y = -80.0;
        while y < -50.0 {
            quad(&mut tile, (-90.0, y, -86.0, y + 4.0), |x| {
                (x + 90.0) / 4.0 * rise
            });
            y += 4.0;
        }
        floor(&mut tile, (-86.0, -80.0, -60.0, -50.0), rise);
        tile
    }
}
