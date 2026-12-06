use parking_lot::Mutex;
/// `BotState` — the per-bot AI state object.
///
/// This is the opaque `void*` returned by `playerbot_create` and stored by
/// the C++ `PlayerbotRust` class. It owns everything the AI needs.
use std::collections::VecDeque;

use playerbot_world::{BotRole, RaidSlot, UnitHandle, World};

use crate::{
    bot::class_prefs::ClassPrefs,
    bot::events::BotEvent,
    bot::settings::{BehaviorMode, BotSettings},
    commands::PendingCommand,
    encounters::EncounterFsm,
    engine::{
        blackboard::Blackboard,
        bt::Bt,
        group_registry::{self, GroupHandle},
        hazards::HazardStore,
        macro_fsm::{ActiveFsm, WorldSub},
        threat_log::ThreatLog,
        throttles::Throttles,
        timers::BotTimers,
    },
    travel::target::TravelTarget,
};

/// Which `WoW` class this bot is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PlayerClass {
    Warrior = 1,
    Paladin = 2,
    Hunter = 3,
    Rogue = 4,
    Priest = 5,
    DeathKnight = 6,
    Shaman = 7,
    Mage = 8,
    Warlock = 9,
    Druid = 11,
}

impl PlayerClass {
    /// Decode a raw class id from `MockUnit::class_id`. Returns
    /// `None` for any unknown id so callers can cleanly skip
    /// class-specific branches rather than defaulting to Warrior.
    #[must_use]
    pub fn from_class_id(class_id: u8) -> Option<Self> {
        use PlayerClass::{
            DeathKnight, Druid, Hunter, Mage, Paladin, Priest, Rogue, Shaman, Warlock, Warrior,
        };
        Some(match class_id {
            1 => Warrior,
            2 => Paladin,
            3 => Hunter,
            4 => Rogue,
            5 => Priest,
            6 => DeathKnight,
            7 => Shaman,
            8 => Mage,
            9 => Warlock,
            11 => Druid,
            _ => return None,
        })
    }
}

/// Which specialization / role this bot plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerSpec {
    // Warrior
    WarriorArms,
    WarriorFury,
    WarriorProtection,
    // Paladin
    PaladinHoly,
    PaladinProtection,
    PaladinRetribution,
    // Priest
    PriestHoly,
    PriestDiscipline,
    PriestShadow,
    // Druid
    DruidBalance,
    DruidFeral,
    DruidRestoration,
    // Hunter
    HunterBeastMastery,
    HunterMarksmanship,
    HunterSurvival,
    // Mage
    MageArcane,
    MageFire,
    MageFrost,
    // Rogue
    RogueAssassination,
    RogueCombat,
    RogueSubtlety,
    // Shaman
    ShamanElemental,
    ShamanEnhancement,
    ShamanRestoration,
    // Warlock
    WarlockAffliction,
    WarlockDemonology,
    WarlockDestruction,
    // Death Knight
    DeathKnightBlood,
    DeathKnightFrost,
    DeathKnightUnholy,
}

impl PlayerSpec {
    /// The default `BotRole` for this spec (TANK / HEAL / DPS).
    #[must_use]
    pub fn default_role(self) -> BotRole {
        use PlayerSpec::{
            DeathKnightBlood, DruidRestoration, PaladinHoly, PaladinProtection, PriestDiscipline,
            PriestHoly, ShamanRestoration, WarriorProtection,
        };
        match self {
            WarriorProtection | PaladinProtection | DeathKnightBlood => BotRole::TANK,
            PriestHoly | PriestDiscipline | PaladinHoly | ShamanRestoration | DruidRestoration => {
                BotRole::HEAL
            }
            _ => BotRole::DPS,
        }
    }
}

/// Per-FSM behavior trees. The tick loop selects which tree to run
/// based on the current `ActiveFsm` state.
pub struct BotTrees<W: World + 'static> {
    /// Combat rotation + reactive subtrees (flee, interrupt, etc.).
    pub combat: Bt<W>,
    /// Out-of-combat behavior (follow, grind, quest, etc.).
    pub world: Bt<W>,
    /// Death handling (corpse run, accept res, spirit healer).
    pub dead: Bt<W>,
    /// Low-priority maintenance (buffing, looting, mounting, vendor, repair).
    /// Runs after the primary tree in all FSM states except Dead.
    pub maintenance: Bt<W>,
}

/// The complete per-bot AI state.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent per-bot flags (spec pin, combat edge, tank-set refresh, trace, roster \
              wait), not a state machine"
)]
pub struct BotState<W: World + 'static> {
    /// `CMaNGOS` `ObjectGuid` value for this bot's Player.
    pub handle: u64,

    /// Interface to the game (production: `VtableWorld`, tests: `MockInterface`).
    pub interface: W,

    /// Server clock captured at the start of the current tick (milliseconds).
    /// Bot/group state itself is read live through `interface`.
    pub server_time_ms: u64,

    /// Hostile nearby units. Refreshed every 500ms.
    pub attackers: Vec<UnitHandle>,

    /// All nearby units (hostile + friendly). Refreshed every 1000ms.
    pub nearby_units: Vec<UnitHandle>,

    /// Per-spell cooldown tracking and GCD.
    pub timers: BotTimers,

    /// Per-call-site last-fire timestamps for `Bt::Throttle` nodes.
    /// Lives on the bot so the behavior tree itself stays stateless and
    /// shareable (see `engine::throttles`).
    pub throttles: Throttles,

    /// Rolling threat-rate samples for the `threat` strategy's high-threat
    /// projection (see `engine::threat_log`). Lives on the bot for the same
    /// reason as `throttles`.
    pub threat_log: ThreatLog,

    /// Remembered dungeon hazards (lava bombs, void zones) to move away from / path around, with
    /// per-hazard expiry. Lives on the bot for the same reason as `throttles` (see `engine::hazards`).
    pub hazards: HazardStore,

    /// Push events from C++ (spell casts, aura changes, deaths, damage).
    /// Processed before the BT runs each tick.
    ///
    /// Protected by a `Mutex` because push-event FFI functions
    /// (`playerbot_packet_in`, `playerbot_aura_changed`, …) can be called
    /// from the session thread while `playerbot_update` drains the queue on
    /// the map-worker thread.
    pub events: Mutex<VecDeque<BotEvent>>,

    /// Per-bot typed key-value store.
    pub blackboard: Blackboard,

    /// Shared group/encounter assignments. `None` if the bot is solo.
    ///
    /// This is a RAII handle — dropping it (by assigning `None`, or because
    /// the `BotState` itself is dropped) automatically deregisters the bot's
    /// reference from the process-wide group registry. When the last
    /// handle for a group is dropped, the registry entry is removed on the
    /// spot; no lazy housekeeping pass is required.
    pub group_state: Option<GroupHandle>,

    /// Raw `ObjectGuid` of the player that currently commands this bot.
    ///
    /// Mirrors `PlayerBots`' `PlayerbotAI::m_master`. Set each tick by the host
    /// (`MapBotHost::tick_bots`) via [`BotState::set_master`]: a self-botting
    /// real player is its own master, and a random bot's master is its group
    /// leader when that leader is a real player. `None` means "solo /
    /// unclaimed" — the bot stays autonomous and its default behaviour mode is
    /// treated as `Rpg` rather than `Follow`.
    pub master_guid: Option<u64>,

    /// Current top-level FSM state (World / Combat / Dead).
    /// Computed at the start of each tick before the BT runs.
    pub active_fsm: ActiveFsm,

    /// Previous tick's top-level FSM state (for transition detection).
    pub prev_active_fsm: ActiveFsm,

    /// Previous tick's World sub-state (for transition detection).
    pub prev_world_sub: WorldSub,

    /// Active raid/dungeon encounter FSM. None outside of known instances.
    /// Created by `encounters::coordinator::encounter_for_zone` when the bot
    /// enters a known zone; updated each tick before the BT runs.
    pub encounter: Option<Box<dyn EncounterFsm<W>>>,

    /// BDI cognitive state: beliefs (perception), personality weights, and
    /// the current/forced intention (player commands / RTSC).
    pub bdi: crate::bdi::BdiState,

    /// Current AI Level-of-Detail tier. Determines processing depth
    /// based on proximity to human players.
    pub lod: crate::bot::lod::AiLod,

    /// The bot's current out-of-combat PURPOSE (autonomous bots only) — quest hub / gather /
    /// travel / town. Updated by [`crate::bot::purpose::update`]; drives which travel destination and
    /// world-tree behaviour it pursues between fights. Surfaced in the inspection snapshot.
    pub purpose: crate::bot::purpose::Purpose,
    /// Server-time (ms) the current [`purpose`](Self::purpose) was adopted — the commitment clock
    /// that keeps a bot from re-deciding its purpose every tick (see `bot::purpose`).
    pub purpose_since_ms: u64,
    /// Server-time (ms) the bot last DID something in the world — refreshed by any meaningful
    /// activity (a fight, looting, gathering, eating, an errand, walking to a destination; see
    /// [`crate::bot::purpose::meaningful_activity`]). When it has been idle far longer than any real
    /// activity takes, `bot::purpose` sends it to town (or somewhere new). `0` until the first tick
    /// stamps it (treated as "just acted" so a freshly-spawned bot isn't yanked to town).
    pub last_action_ms: u64,
    /// Free-bot wild-life memory (kill stint, first-purpose pick) — see [`crate::bot::purpose`].
    pub wild: crate::bot::purpose::WildLife,

    /// Per-FSM behavior trees. Built once at bot init (and on respec).
    /// The tick loop selects which tree to run based on `active_fsm`.
    pub trees: BotTrees<W>,

    /// Bot's class and spec.
    pub class: PlayerClass,
    pub spec: PlayerSpec,
    /// Set once a human has chosen this bot's spec explicitly (the `spec` command / the addon's
    /// spec selector). While set, the host's periodic class/spec resync keeps the chosen spec
    /// instead of re-deriving one from the bot's talent investment.
    ///
    /// Without this the resync poll silently undid the choice within `SPEC_RESYNC_MS`: picking
    /// "holy" changed the AI but not the underlying talents, so the next poll read the talent tab,
    /// derived the old spec, and rebuilt the bot back — taking `strategies`, `init_strategies` and
    /// `class_prefs` with it. That is why bot settings "wouldn't stick".
    pub spec_pinned: bool,
    /// The bot's **intrinsic** role, derived from its spec at build time (`PlayerSpec::default_role`)
    /// and never reassigned. The reactive combat BT reads this for solo/emergent behaviour.
    pub role: BotRole,
    /// The **coordinator-assigned** slot, distinct from the intrinsic [`role`](Self::role): set by the
    /// per-map `MapKind` coordinator via a [`RoleAssigned`](crate::bot::events::BotEvent::RoleAssigned)
    /// event, cleared on [`MasterChanged`](crate::bot::events::BotEvent::MasterChanged). `None` until a
    /// coordinator assigns one (solo/autonomous bots stay `None`). A `BotRole` bitmask today; it grows
    /// into a richer slot type (OT1 / healer-slot-3 / defend-node) as the scripted raid system lands.
    pub assigned_role: Option<BotRole>,

    /// The **coordinator-assigned raid slot** — the collision-free refinement of
    /// [`assigned_role`](Self::assigned_role) the raid/dungeon puppet-master binds by raid order
    /// ([`RaidSlot::MainTank`] / [`OffTank`](RaidSlot::OffTank)`(n)` / …). Set by a
    /// [`SlotAssigned`](crate::bot::events::BotEvent::SlotAssigned) event (which also derives
    /// `assigned_role` from the slot's role), cleared on
    /// [`MasterChanged`](crate::bot::events::BotEvent::MasterChanged). `None` until a raid coordinator
    /// binds one; the light continent director leaves it `None` and only sets `assigned_role`. A boss
    /// FSM keys its per-slot tactics off this. See `docs/design/bot-role-and-raid-coordination.md` §7.
    pub assigned_slot: Option<RaidSlot>,

    /// Last tick's combat flag, for edge-detecting engage/disengage in `process_events` — the
    /// producer of the [`GearSetSwap`](crate::bot::events::BotEvent::GearSetSwap) active-duty gear
    /// swap (a coordinator-assigned tank wears its defensive set only while actually fighting).
    /// Change-detect state, like [`last_inventory_version`](Self::last_inventory_version).
    pub was_in_combat: bool,

    /// Per-bot runtime settings (modified by chat commands).
    pub settings: BotSettings,

    /// Commanded mode saved while the bot is force-switched to [`BehaviorMode::Bg`]
    /// inside a battleground. Restored when the bot leaves the BG. `None` when not
    /// currently inside a BG (or when the bot was already in `Bg` mode by command).
    pub mode_before_bg: Option<BehaviorMode>,

    /// Pending commands from chat, processed at tick start.
    ///
    /// Protected by a `Mutex` for the same reason as `events` —
    /// `playerbot_chat_command` and `playerbot_rtsc_spell` can be called
    /// from a different thread than `playerbot_update`.
    pub pending_commands: Mutex<VecDeque<PendingCommand>>,

    /// Travel target — per-bot destination lifecycle (`PlayerBots` `TravelTarget`).
    pub travel_target: TravelTarget,

    /// Silvermoon: death-loop / struggling bookkeeping (see [`crate::bot::recovery`]).
    pub recovery: crate::bot::recovery::RecoveryState,

    // ── Throttle timestamps ──────────────────────────────────────────────
    pub last_attackers_refresh_ms: u64,
    pub last_nearby_refresh_ms: u64,

    /// Last-seen value of the bot's map-side inventory change-counter (see
    /// [`crate::bot::events::BotEvent::ItemReceived`]). Each tick `process_events` reads the current
    /// counter; a change since this value means the bot received an item and one
    /// [`BotEvent::ItemReceived`](crate::bot::events::BotEvent::ItemReceived) is queued, driving the
    /// event-driven equip pass. Starts at `0`, matching the map's `(0, 0)` for a bot that has never
    /// received anything, so login is not mistaken for a receipt.
    pub last_inventory_version: u64,
    /// The sequence number of the last core notice turned into a
    /// [`BotEvent::CoreNotice`](crate::bot::events::BotEvent::CoreNotice). Each tick
    /// `process_events` reads the notices past it. Rides along on a map hand-off with the rest of the
    /// AI; the core numbers notices by wall clock, so a new map's are never mistaken for read ones.
    pub last_notice_seq: u64,
    /// The last tick ran a strict-upgrade equip pass: once it has applied, a bot with a stored
    /// tank set saves what it now wears as that set, so the next active-duty swap keeps the
    /// upgrade instead of putting the old item back on (design D9).
    pub tank_set_refresh_due: bool,
    /// Whether the one-shot startup bag-upgrade equip sweep has run yet, so bots that already hold
    /// unequipped upgrades in their bags equip them on first out-of-combat tick.
    pub startup_equip_checked: bool,
    /// `(pet_entry, pet_level)` last synced by [`crate::factory::pet::init_pet_spells_in`] for
    /// Hunter and Warlock bots. Triggers once on login, whenever the pet levels up, or whenever a
    /// different demon / newly tamed beast is active so pet spell ranks stay level-appropriate.
    pub last_pet_spell_sync: Option<(u32, u32)>,

    // ── Behavior-tree trace capture (`bot-debug` builds only) ───────────
    /// When true, the tick captures the BT active-path + `ctx.monitor()` diagnostic lines for the
    /// next inspection snapshot's `BT_TRACE` view. Flipped per-bot by an active inspection
    /// subscription (`BotHost::set_trace_enabled`); default `false`. upstream-replaces: the
    /// `.bot monitor` chat-driven `monitor_active`.
    #[cfg(feature = "bot-debug")]
    pub trace_enabled: bool,
    /// Previous traced tick's BT active-path string (for change detection + the addon BT-path push
    /// and the `debug bt` reply). Only a traced tick records it.
    #[cfg(feature = "bot-debug")]
    pub last_bt_path: String,

    /// The plain-language "why" line's between-ticks state (design D32): the arbiter's committed
    /// goal, the last traced decision, name caches. Rendered by `bot::why` for the in-game `why`
    /// whisper and the inspection snapshot.
    #[cfg(feature = "bot-debug")]
    pub why: crate::bot::why::WhyState,

    /// Read-only inspection cache: the cheap core fields (name/vitals/target) captured each tick
    /// while the map is bound, so a between-ticks snapshot can read them without a live map.
    #[cfg(feature = "bot-debug")]
    pub inspect: crate::bot::inspect::InspectCache,

    // ── Addon subscriptions ─────────────────────────────────────────────
    /// Per-subscriber addon state push subscriptions.
    pub addon_subs: crate::commands::protocol::AddonSubscriptions,
    /// Last time addon state pushes were sent (throttle to ~2s).
    pub last_addon_push_ms: u64,

    // ── KLHThreatMeter broadcast ───────────────────────────────────────
    /// Last threat value sent via KLHTM addon protocol.
    pub last_ktm_threat_sent: i64,
    /// Server time (ms) when the last KLHTM threat update was sent.
    pub last_ktm_threat_time_ms: u64,

    // ── Raid event fanout ──────────────────────────────────────────────
    /// High-water sequence of [`crate::engine::group_state::RaidEvent`]s
    /// this bot has already drained from the shared encounter ring buffer.
    /// Updated each tick by the consumer in [`crate::bdi::beliefs`] /
    /// [`crate::bot::tick`]; bots that join mid-fight start at 0 and pick
    /// up whatever is still within the TTL window. See Gap #7.
    pub last_seen_raid_event_seq: u64,

    /// Set by the host while a bot that just arrived on a map with a master is still waiting for
    /// the map's group roster to catch up (the roster fan-out reaches the new map a beat after the
    /// bot does). While set, "no group context yet" is NOT "solo": the group handle, the master and
    /// the strategy kit are kept rather than torn down, so the arrival does not fire the orphan
    /// hearth or pick an autonomous purpose for one tick.
    pub roster_pending: bool,
}

crate::engine::world_view::impl_world_view!(BotState<W>, interface, handle);

impl<W: World + 'static> BotState<W> {
    #[must_use]
    pub fn new(
        handle: u64,
        interface: W,
        class: PlayerClass,
        spec: PlayerSpec,
        role: BotRole,
        trees: BotTrees<W>,
    ) -> Self {
        let settings = BotSettings {
            class_prefs: ClassPrefs::default_for(class, spec),
            ..BotSettings::default()
        };
        Self {
            handle,
            interface,
            // A freshly-built bot's spec came from its talents, not from a human, so the resync is
            // free to keep converging it until someone picks one explicitly.
            spec_pinned: false,
            server_time_ms: 0,
            attackers: Vec::new(),
            nearby_units: Vec::new(),
            timers: BotTimers::new(),
            throttles: Throttles::new(),
            threat_log: ThreatLog::new(),
            hazards: HazardStore::new(),
            events: Mutex::new(VecDeque::new()),
            blackboard: Blackboard::default(),
            group_state: None,
            master_guid: None,
            active_fsm: ActiveFsm::World,
            prev_active_fsm: ActiveFsm::World,
            prev_world_sub: WorldSub::default(),
            mode_before_bg: None,
            encounter: None,
            bdi: crate::bdi::BdiState::new(class, role),
            lod: crate::bot::lod::AiLod::Full,
            purpose: crate::bot::purpose::Purpose::default(),
            purpose_since_ms: 0,
            last_action_ms: 0,
            wild: crate::bot::purpose::WildLife::default(),
            trees,
            class,
            spec,
            role,
            assigned_role: None,
            assigned_slot: None,
            was_in_combat: false,
            settings,
            pending_commands: Mutex::new(VecDeque::new()),
            travel_target: TravelTarget::default(),
            recovery: crate::bot::recovery::RecoveryState::default(),
            last_attackers_refresh_ms: 0,
            last_nearby_refresh_ms: 0,
            last_inventory_version: 0,
            last_notice_seq: 0,
            tank_set_refresh_due: false,
            startup_equip_checked: false,
            last_pet_spell_sync: None,
            #[cfg(feature = "bot-debug")]
            trace_enabled: false,
            #[cfg(feature = "bot-debug")]
            last_bt_path: String::new(),
            #[cfg(feature = "bot-debug")]
            why: crate::bot::why::WhyState::default(),
            #[cfg(feature = "bot-debug")]
            inspect: crate::bot::inspect::InspectCache::default(),
            addon_subs: crate::commands::protocol::AddonSubscriptions::default(),
            last_addon_push_ms: 0,
            last_ktm_threat_sent: 0,
            last_ktm_threat_time_ms: 0,
            last_seen_raid_event_seq: 0,
            roster_pending: false,
        }
    }

    /// Reconcile `self.group_state` with the current snapshot.
    ///
    /// Called once at the top of every tick. Reads the snapshot's
    /// `group_members` array, computes the stable group key
    /// (`group_registry::group_key`), and makes sure we hold a `GroupHandle`
    /// for that key. Dropping the previous handle (via reassignment or via
    /// `None`) is what releases the registry entry — no explicit cleanup.
    pub fn refresh_group_membership(&mut self) {
        // Just arrived on this map and its roster has not caught up yet: keep the group we had.
        if self.roster_pending && self.group_members().is_empty() {
            return;
        }
        let before = self.group_state.as_ref().map(GroupHandle::key);
        self.reconcile_group_handle();
        // Joined, left, or the roster changed (a human joined a bot party …): rebuild the default
        // strategy kit for the new group context. upstream: `AcceptInvitationAction` →
        // `ResetStrategies`, and `UpdateAI`'s master checks on leaving.
        if self.group_state.as_ref().map(GroupHandle::key) != before {
            crate::bot::init::rebuild_strategies(self);
        }
    }

    /// Point `group_state` at the registry entry for the current roster (see
    /// [`Self::refresh_group_membership`]).
    fn reconcile_group_handle(&mut self) {
        let members = self.group_members();
        match group_registry::group_key(&members) {
            None => {
                // Solo or left the group — drop the handle so the registry
                // entry can be reclaimed by `GroupHandle::drop`.
                self.group_state = None;
            }
            Some(key) => {
                // Keep the existing handle if it already points at this
                // group; otherwise swap. Assignment drops the old handle
                // first, which is exactly how we deregister from the old
                // group before joining the new one.
                let same = self.group_state.as_ref().is_some_and(|h| h.key() == key);
                if !same {
                    self.group_state = Some(group_registry::acquire(key));
                    // Joined a new (or different) group this tick — adopt its raid lock once. The DB
                    // write lives behind this transition edge, NOT the per-tick accept poll, so the
                    // map thread isn't stalled by a blocking roundtrip every tick. upstream:
                    // `AcceptInvitationAction` → `ResetRaidsAction`.
                    self.interface.note_group_joined();
                }
            }
        }
    }

    /// Set (or clear) this bot's master. `None` means solo / unclaimed.
    ///
    /// Called once per tick by the host (`MapBotHost::tick_bots`) after the
    /// group roster is bound. Kept as a typed method (rather than a raw field
    /// write in the host) so any future invariant that needs to fire on master
    /// change has one place to live. upstream: `PlayerbotAI::SetMaster`.
    pub fn set_master(&mut self, guid: Option<u64>) {
        self.master_guid = guid;
    }

    /// Clear all cached per-bot strategy state.
    ///
    /// Called by the C++ shim whenever the master changes or the core
    /// decides a full reinit is needed (`PlayerBots` parity: `ResetStrategies`).
    /// Living next to the field declarations means adding a new cache
    /// field to `BotState` makes the necessary reset clear at the point
    /// where the field is introduced, instead of hiding it in a scattered
    /// `extern "C"` wrapper.
    /// Re-arm the AI after the bot crossed to another map, keeping its CONFIGURATION — mode,
    /// strategies and kit, formation, spec pin, guard post, class prefs, personality, the master —
    /// and dropping everything transient that pointed into the map it left: targets and the
    /// engagement trackers, the in-flight command intention, perception lists, remembered hazards,
    /// the encounter, positional blackboard entries, the travel-target FSM and the committed
    /// movement goal. upstream: `PlayerbotAI::HandleTeleportAck` keeps the AI object and calls
    /// `Reset()` (clears current / old / pull / attack / rpg / loot targets, the combat start time and
    /// the selection; the non-`full` reset keeps the travel target, which here is the core
    /// executor's job and survives on its own).
    pub fn reset_after_map_change(&mut self) {
        use crate::engine::blackboard::Key;
        /// Blackboard entries that are not tied to the map the bot left: death / progress
        /// bookkeeping, errand cooldowns, quest turn-in cooldowns, the formation
        /// jitter and the BG role roll. Everything else is target- or position-shaped and goes.
        const DURABLE: &[Key] = &[
            Key::DeathTimestampMs,
            Key::DeathCount,
            Key::LastSeenXp,
            Key::LastHonorKills,
            Key::LastXpChangeMs,
            Key::LastHonorChangeMs,
            Key::LastVendorVisitMs,
            Key::LastRepairMs,
            Key::RepairVisitMs,
            Key::RepairVisitMoney,
            Key::LastConsumeMs,
            Key::ServiceFutileUntilMs,
            Key::TurnInCdQ0,
            Key::TurnInCdMs0,
            Key::TurnInCdQ1,
            Key::TurnInCdMs1,
            Key::TurnInCdQ2,
            Key::TurnInCdMs2,
            Key::TurnInCdIdx,
            Key::AssignedRoleOverride,
            Key::ChaosOffset,
            Key::ChaosLastChangeSecs,
            Key::BgRole,
        ];
        let kept: Vec<(Key, crate::engine::blackboard::Value)> = DURABLE
            .iter()
            .map(|&key| (key, self.blackboard.get(key)))
            .collect();
        // The meet-up may cross a sea to reach the stone: it outlives the map it started on.
        let group_finder = std::mem::take(&mut self.blackboard.group_finder);
        self.blackboard = Blackboard::default();
        for (key, value) in kept {
            self.blackboard.set(key, value);
        }
        self.blackboard.group_finder = group_finder;
        self.settings.focus_target = None;
        // The orders belonged to the map the bot left; the new map's coordinator issues its own.
        self.settings.coordinator = crate::bot::coordination::CoordinatorOrders::default();
        self.bdi.forced_intention = None;
        self.bdi.intention_changed = true;
        self.attackers.clear();
        self.nearby_units.clear();
        self.last_attackers_refresh_ms = 0;
        self.last_nearby_refresh_ms = 0;
        self.hazards = HazardStore::new();
        self.threat_log = ThreatLog::new();
        self.encounter = None;
        self.travel_target.clear();
        if let Some(arbiter) = self.interface.movement_arbiter() {
            arbiter.reset();
        }
    }

    pub fn reset_strategies(&mut self) {
        self.pending_commands.lock().clear();
        self.events.lock().clear();
        self.blackboard = Blackboard::default();
        self.throttles = Throttles::new();
        self.threat_log = ThreatLog::new();
        self.hazards = HazardStore::new();
        self.timers = BotTimers::new();
        self.encounter = None;
        self.travel_target.clear();
    }
}
