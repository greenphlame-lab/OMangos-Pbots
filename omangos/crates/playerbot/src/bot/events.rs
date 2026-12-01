/// Push events from C++ — aura changes, spell casts, unit deaths, damage taken.
///
/// These are queued by the `playerbot_*` push-event exports and processed at
/// the start of the next tick before the BT runs.
use playerbot_world::{BotRole, ItemId, RaidSlot, SpellId, UnitHandle};

/// A stable, named equipment loadout the bot swaps to when its **active duty** changes (see
/// `docs/design/bot-role-and-raid-coordination.md` §9). A dual-role bot (e.g. an off-tank warrior)
/// is built with two sets and wears its defensive [`Tank`](GearSet::Tank) set only while actively
/// tanking, its [`Dps`](GearSet::Dps) set otherwise — like a player's equipment manager, NOT the
/// unwanted periodic re-roll thrash (the sets are stable; only the *active* one changes). Each
/// variant names the outfit it equips in the per-bot outfit store (`commands::outfit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GearSet {
    /// The defensive tank set — worn while actively tanking. Stored under the `"tank"` outfit.
    Tank,
    /// The DPS set (the default when not tanking). Stored under the `"dps"` outfit.
    Dps,
}

impl GearSet {
    /// The outfit name this set is stored under in the per-bot outfit KV store.
    #[must_use]
    pub fn outfit_name(self) -> &'static str {
        match self {
            GearSet::Tank => "tank",
            GearSet::Dps => "dps",
        }
    }
}

#[derive(Debug, Clone)]
pub enum BotEvent {
    /// This bot received an item — loot / quest reward / vendor buy / loot-roll / trade / mail, and
    /// containers too (a bag is just a container item). The event-driven replacement for the deleted
    /// 5 s `AutoEquipUpgrades` poll: its handler runs a single strict-upgrade equip pass, so gear
    /// changes react to *receiving* an item instead of a timer re-scanning bags forever (which
    /// ping-ponged a bot's weapon). Synthesised host-side from a change in the bot's monotonic
    /// inventory version (see `docs/design/bot-event-driven-brain.md` §8 Round 1). `item` is the
    /// most-recent entry the version bump recorded (informational for now; Round 2's `BiS` scoring
    /// uses it, and a later bag-equip round can branch on it being a container).
    ItemReceived {
        item: ItemId,
    },
    /// This bot reached a new level. The event-driven replacement for the 60 s `LearnTrainerSpells` /
    /// `ApplyTalentBuild` polls: the handler trains the level's class spells and spends the freed
    /// talent points along the fixed spec build once, on the ding — never touching gear (law §7.3).
    /// Synthesised host-side by the level-up detection in `prepare_bot` (see
    /// `docs/design/bot-event-driven-brain.md` §8 Round 2). `level` is the newly-reached level.
    LeveledUp {
        level: u8,
    },
    /// This bot's master (the human it serves) changed — adopted a human on group-join, or lost one
    /// on kick/leave/leader-handoff. The first **coordinator-produced** class of event: the host
    /// change-detects the per-tick master resolution (`prepare_bot`) and emits this only on the edge,
    /// not every tick. Its handler does the one-shot re-orientation — clearing any stale
    /// coordinator-assigned role so a fresh assignment lands — while autonomy itself keeps following
    /// `master_guid` (`None` = solo/autonomous). This is the group-lifecycle foundation the scripted
    /// raid/BG coordination hangs off. See `docs/design/bot-event-driven-brain.md` §3.
    /// `master` is the new master's guid, or `None` when the bot went solo.
    MasterChanged {
        master: Option<u64>,
    },
    /// The per-map coordinator assigned this bot a role/slot. Emitted by the `MapKind` coordinator
    /// (the "brain above the brains") onto the bot's queue, only when the assignment changes — the
    /// coordinator never mutates the bot directly, it produces this event and the handler applies it
    /// (sets `assigned_role` + narrates once), so the mutation flows through the normal event brain.
    /// `role` is the assigned [`BotRole`] slot (TANK / HEAL / DPS for now; grows into richer slots —
    /// OT1, healer-slot-3, defend-node — later). See `docs/design/bot-role-and-raid-coordination.md`.
    RoleAssigned {
        role: BotRole,
    },
    /// The per-map **raid/dungeon** coordinator bound this bot to a concrete [`RaidSlot`] — a
    /// collision-free slot within its role (`MainTank`, `OffTank(1)`, `Healer(2)`, …), computed by
    /// raid order across the whole roster (§5). Richer than [`RoleAssigned`](BotEvent::RoleAssigned):
    /// where the continent director assigns the coarse role, the raid puppet-master assigns the exact
    /// slot so N tanks split cleanly into MT + OT1…OTn. The handler sets `assigned_role` from the
    /// slot's role (so the gear swap and reactive BT keep working), records `assigned_slot`, and
    /// narrates the slot once. Emitted only on a change. See
    /// `docs/design/bot-role-and-raid-coordination.md` §5–§6 / D2.
    SlotAssigned {
        slot: RaidSlot,
    },
    /// The dungeon coordinator replaced this bot's standing orders (threat gates, …). Emitted only
    /// when they change; the handler stores them in `BotSettings::coordinator` for the bot's own
    /// tree to read — the coordinator never touches the bot (design D1).
    OrdersAssigned {
        orders: crate::bot::coordination::CoordinatorOrders,
    },
    /// Place raid-target `icon` (1..=8, star..skull) on `target` — the coordinator's kill-order
    /// mark (design D14), placed by this bot (the tank, or the leader voice when a human tanks).
    MarkTarget {
        target: UnitHandle,
        icon: u8,
    },
    /// The dungeon coordinator clears this bot — the bot main tank leading the group — to pull
    /// `target` now: the group is out of combat, rested, gathered and ready (design D14).
    PullOrder {
        target: UnitHandle,
    },
    /// The dungeon coordinator has this bot — the leader of a bot-led run, standing at it — use
    /// game object `go`: a route step's door or the Deadmines' cannon (design §16 D28).
    UseObject {
        go: UnitHandle,
    },
    /// The dungeon coordinator asks this bot — the group's bot leader — to start a ready check
    /// before the first pull or after a wipe (design D12 / D14).
    StartReadyCheck,
    /// `requester` (the group leader or an assistant) started a ready check; the
    /// `answer_ready_check` behaviour answers it. Delivered host-side from the server's prompt the
    /// bot has no session to receive. upstream: the "ready check" packet trigger.
    ReadyCheckRequested {
        requester: u64,
    },
    /// Speak a coordinator call as the group's leader voice (design D12): "Start DPS!", a back-off
    /// warning, a mark or crowd-control call. `critical` calls go out as a raid warning where the
    /// bot may send one and are spoken at every verbosity; the rest only at `normal` and above.
    Narrate {
        line: String,
        critical: bool,
    },
    /// This bot's **active duty** changed and it should swap to the matching gear set — the second
    /// equip trigger beside [`ItemReceived`](BotEvent::ItemReceived). Synthesised host-side from a
    /// combat-state edge (`process_events`): a bot the coordinator assigned the TANK slot swaps to
    /// its [`GearSet::Tank`] set as it engages (starts tanking) and back to [`GearSet::Dps`] as it
    /// disengages, so a dual-role tank fights in its defensive kit and idles/quests in its DPS kit.
    /// The handler equips the named outfit (reusing the equip path) — a deliberate, stable set swap,
    /// not the periodic re-roll thrash. See `docs/design/bot-role-and-raid-coordination.md` §9 / D9.
    GearSetSwap {
        set: GearSet,
    },
    /// This bot's ranged ammo ran low and should be topped up. Synthesised host-side on the
    /// **combat-exit edge** (`process_events`) — the moment a bot that has been spending arrows
    /// stops fighting and can restock before the next pull — so it is one-shot per fight, never a
    /// per-tick bag poll.
    ///
    /// Without this a bot only ever restocked on a factory pass (init/randomize) or by happening to
    /// stand next to a vendor, so one that shot its quiver empty in the field stayed empty: its
    /// Auto Shot silently refused to fire and a `pull` order left it standing next to the target
    /// doing nothing. `quantity` units of ammo `item` bring it back to the factory's stock level.
    RangedAmmoLow {
        item: ItemId,
        quantity: u32,
        /// Whether `item` may be pointed at by `PLAYER_AMMO_ID`. False for a *thrown* weapon, which
        /// is `INVTYPE_THROWN` and which `Player::CanUseAmmo` refuses — a thrown-weapon bot is
        /// stocked with stacks to throw but never loads them as ammo. See
        /// [`crate::factory::ammo::loads_into_ammo_slot`].
        load_as_ammo: bool,
    },
    /// The core has something to tell this bot's master about its travel — a door that refused it,
    /// a master it saw step through a portal. Synthesised host-side from the core's notice poll
    /// (`World::bot_notices`, change-detected by sequence number like the inventory version). The
    /// handler whispers `text` to `to` — always for information the master needs (why the bot is not
    /// coming), and only at high `narration_verbosity` for cosmetic narration ("Wait for me").
    CoreNotice {
        kind: playerbot_world::BotNoticeKind,
        to: u64,
        text: String,
    },
    /// A unit visible to this bot cast (or failed to cast) a spell.
    UnitSpellCast {
        caster: UnitHandle,
        spell_id: SpellId,
        target: UnitHandle,
        success: bool,
    },
    /// An aura was applied to or removed from a unit visible to this bot.
    AuraChanged {
        unit: UnitHandle,
        spell_id: SpellId,
        applied: bool,
        stacks: u8,
    },
    /// A unit visible to this bot died.
    UnitDied {
        victim: UnitHandle,
        killer: UnitHandle,
    },
    /// This bot took damage.
    DamageTaken {
        damage: u32,
        spell_id: SpellId, // SpellId::NONE = melee
        dealer: UnitHandle,
    },
    /// A raw network packet (opcode + raw bytes), for packet-based triggers.
    PacketIn {
        opcode: u16,
        data: Vec<u8>,
    },
    PacketOut {
        opcode: u16,
        data: Vec<u8>,
    },
}
