//! The `BotHost` seam: the hook by which server-side playerbots are ticked
//! inside their owning map task, plus the [`MapAccess`] surface their native
//! `World` impl reads and writes through.
//!
//! `world-core` stays bot-agnostic — it only *declares* these traits and
//! implements [`MapAccess`] for its map task. The native implementation
//! (running the behaviour-tree AI against live map state) lives in the
//! `playerbot-host` crate, behind the `playerbots` feature, which wraps the
//! `&mut dyn MapAccess` handed to [`BotHost::tick_bots`] (see
//! `docs/porting/PLAYERBOTS-phase-c.md`).
//!
//! Injection mirrors the `content` script-registry pattern: world-core defines
//! the seam, the host crate implements it, and the binary wires the two via a
//! [`BotHostFactory`] passed to `world::spawn`. Guids cross this boundary as
//! raw `u64` so world-core needs no dependency on the bot crates; the host
//! converts to/from its own handle type.

/// A coarse, one-lookup snapshot of a unit's vitals and identity — the
/// entity-backed reads the bot's `World` exposes (`unit_health`, `unit_level`,
/// active power, class/race/team, …). Combat state that doesn't live on the
/// entity (current target, in-combat, combo points, casting, auras, threat) is
/// read through its own seam methods, not here.
#[derive(Debug, Clone, Copy)]
pub struct UnitState {
    /// Current health.
    pub health: u32,
    /// Maximum health.
    pub max_health: u32,
    /// Current active power. The `World`'s `unit_mana`/`unit_rage`/`unit_energy`
    /// all alias the active power, selected by [`power_type`](Self::power_type).
    pub power: u32,
    /// Maximum active power.
    pub max_power: u32,
    /// Wire power type: `0` mana, `1` rage, `3` energy.
    pub power_type: u8,
    /// Class id (`Player.class` / `Creature.unit_class`).
    pub class: u8,
    /// Race id; `0` for creatures (race is a player concept).
    pub race: u8,
    /// Level.
    pub level: u8,
    /// Player team: `0` Alliance, `1` Horde. Creatures report `0` (team is a
    /// player concept — `Unit::GetTeam` is defined only for players).
    pub team: u8,
    /// Active shapeshift form id (`0` = none / not in a form).
    pub shapeshift_form: u8,
    /// Whether the unit is a released ghost (players only).
    pub is_ghost: bool,
    /// Creature template entry (`0` for players).
    pub npc_entry: u32,
    /// Creature type id (beast/humanoid/…); `0` for players.
    pub creature_type: u8,
}

/// A bot's live core travel route, read through the seam for the inspection overlay (design D32 —
/// own tooling, not a port): where the job is headed, the anchor point of every planned leg that lies
/// on the bot's current map (walk end, flight-master boarding spot, portal trigger, dock, hearth bind),
/// and the cursor into the legs. A projection of `bot_travel::ActiveJob`, flattened to primitives.
/// `bot-debug` builds only.
#[cfg(feature = "bot-debug")]
#[derive(Debug, Clone, PartialEq)]
pub struct BotTravelRoute {
    /// The destination map.
    pub dest_map: u32,
    /// The destination world position.
    pub dest: (f32, f32, f32),
    /// The anchor of each planned leg, in leg order.
    pub waypoints: Vec<(f32, f32, f32)>,
    /// Index of the leg being executed (into `waypoints`).
    pub leg: usize,
}

/// One active aura on a unit, read through the seam. The native `World` maps
/// this into the bot's `BotAuraInfo`, deriving `is_mine` from [`caster`](Self::caster).
#[derive(Debug, Clone, Copy)]
pub struct AuraInfo {
    /// The spell that applied the aura.
    pub spell_id: u32,
    /// Milliseconds until it wears off; `0` for a permanent aura.
    pub duration_ms: u32,
    /// Best-known full duration. The map tracks only the expiry, not the original
    /// duration, so this currently equals [`duration_ms`](Self::duration_ms).
    pub max_duration_ms: u32,
    /// Stack count (≥ 1).
    pub stacks: u8,
    /// Raw guid of the caster (the native `World` compares it against the bot for `is_mine`).
    pub caster: u64,
    /// Whether the source spell is hostile (a debuff). Orthogonal to
    /// [`is_passive`](Self::is_passive): a hidden holder still has a real polarity, and both occur.
    pub is_harmful: bool,
    /// Whether the aura holds no visible aura slot at all — a passive, or an aura that arrived with
    /// its half of the visible range full. Such an aura has neither a buff nor a debuff row on the
    /// client, so an observer must not render it as either.
    pub is_passive: bool,
}

/// One of the bot's items as a flat row for the inventory/equipped/bank list reads (the world-core
/// mirror of `playerbot_world::BotInventoryItem` minus the mail index; `NativeWorld` maps across the
/// seam). The in-memory item fields plus the `name`/`quality` joined from `item_template`.
#[derive(Debug, Clone)]
pub struct BotItemRow {
    /// The item-template entry.
    pub item_id: u32,
    /// Stack size.
    pub count: u32,
    /// Applied permanent enchant id (`0` for none).
    pub enchant_id: u32,
    /// Random-property id (`0` for none).
    pub random_property: i32,
    /// Random-suffix factor (not modelled; `0`).
    pub suffix_factor: u32,
    /// `item_template.quality` on the 0..6 scale.
    pub quality: u8,
    /// `1` when the instance is soulbound, else `0`.
    pub soulbound: u8,
    /// The item's display name.
    pub name: String,
}

/// A spell's gameplay-relevant `SpellEntry` fields for the bot factory (the world-core mirror of
/// `playerbot_world::BotSpellInfo`; `NativeWorld` maps across the seam). upstream: `SpellEntry`.
#[derive(Clone, Debug)]
pub struct SpellInfo {
    /// The spell id.
    pub id: u32,
    /// Whether the spell exists (always `true` for a returned value).
    pub is_valid: bool,
    /// `SPELL_ATTR_PASSIVE` (0x40) is set.
    pub is_passive: bool,
    /// `SpellEntry::Attributes`.
    pub attributes: u32,
    /// `SpellEntry::AttributesEx`.
    pub attributes_ex: u32,
    /// `SpellEntry::AttributesEx2`. Carried for its
    /// `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED` bit (`0x0008_0000`), which is what keeps the
    /// 244 live rows that name a form in [`stances`](Self::stances) — Renew, Thorns, Power Word:
    /// Fortitude, every priest and druid buff a shifted caster may still cast — castable out of
    /// form. A form filter that reads `stances` without it refuses all of them.
    pub attributes_ex2: u32,
    /// `SpellEntry::Stances` — the forms the spell may be cast in, as a bitmask over
    /// `ShapeshiftForm` where form `n` is bit `n - 1`; `0` means "no form requirement". 522 live
    /// rows carry one (Maul 6807 = 144 = bear | dire bear, Overpower 7384 = `0x1_0000` = battle
    /// stance, Ambush 8676 = `0x2000_0000` = the stealth form).
    pub stances: u32,
    /// `SpellEntry::StancesNot` — the forms the spell may *not* be cast in, same encoding. 219 live
    /// rows carry one (Cat Form 768 = `0x4000_0000`, so a cat cannot re-cast it). Tested *before*
    /// [`stances`](Self::stances), so a form named by both is refused.
    pub stances_not: u32,
    /// `SpellEntry::spellLevel`.
    pub spell_level: u32,
    /// `SpellEntry::baseLevel`.
    pub base_level: u32,
    /// `SpellEntry::maxLevel`.
    pub max_level: u32,
    /// `SpellEntry::SpellFamilyName`.
    pub spell_family_name: u32,
    /// `SpellEntry::Effect[3]`.
    pub effect: [u32; 3],
    /// `SpellEntry::EffectItemType[3]`.
    pub effect_item_type: [u32; 3],
    /// `SpellEntry::EffectMiscValue[3]`.
    pub effect_misc_value: [i32; 3],
    /// `SpellEntry::EffectApplyAuraName[3]`.
    pub effect_apply_aura_name: [u32; 3],
    /// `SpellEntry::Totem[2]`.
    pub totem: [u32; 2],
    /// `SpellEntry::Reagent[8]`.
    pub reagent: [i32; 8],
    /// `SpellEntry::ReagentCount[8]`.
    pub reagent_count: [u32; 8],
    /// `SpellEntry::EquippedItemClass`.
    pub equipped_item_class: i32,
    /// `SpellEntry::EquippedItemSubClassMask`.
    pub equipped_item_subclass_mask: i32,
    /// `SpellEntry::EquippedItemInventoryTypeMask`.
    pub equipped_item_inventory_type_mask: i32,
}

/// Which kind of map a task runs, as the flat discriminant of the crate-private
/// [`MapKind`](crate::world) enum — the one bit of that enum the bot host is allowed to see.
///
/// The host lives in a different crate and cannot pattern-match `MapKind` (it and its payloads are
/// `world-core`-private), so [`MapAccess::map_kind_tag`] projects the variant down to this tag. It
/// is the dispatch key for the per-map bot coordinator: `Continent` → light director,
/// `Dungeon` (dungeon **or** raid instance) → puppet-master, `Battleground` → commander. Same
/// coordinator slot everywhere; only the policy keyed off this tag differs. See
/// `docs/design/bot-event-driven-brain.md` §3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapKindTag {
    /// A continent / open-world map (`MapKind::Continent`).
    Continent,
    /// A dungeon or raid instance (`MapKind::Dungeon`).
    Dungeon,
    /// A battleground instance (`MapKind::Battleground`).
    Battleground,
}

/// Authoritative group facts mirrored from the world registry to a map task.
///
/// The core registry owns membership and leader election.  Map-local systems consume this snapshot
/// rather than reconstructing a party from their own "other members" roster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotGroupContext {
    /// Stable core group identifier.
    pub group_id: u32,
    /// Current core-selected group leader.
    pub leader: u64,
    /// Complete, canonically ordered roster, including the querying bot.
    pub members: Vec<u64>,
    /// Whether the group is a raid.
    pub is_raid: bool,
    /// The querying member's subgroup.
    pub subgroup: u8,
}

/// The coarse, bot-relevant view of a map's live state that the native `World`
/// impl reads and writes through during an in-map bot tick.
///
/// Implemented by the map task (`world.rs`) over its existing internal
/// apply-methods, so bot writes go through the same path as everything else on
/// the map. Deliberately minimal for Phase C (enough for a trivial strategy and
/// one observable action); it grows by subsystem in Phase D.
///
/// Every `MapAccess` also reports whether it IS the live map ([`LiveMapAccess`](crate::world::LiveMapAccess)),
/// so the bot host can apply, in its apply phase, the few writes that have no recorded-intent form.
pub trait MapAccess: crate::world::LiveMapAccess {
    /// Whether `guid` is a server-side bot player on this map. upstream: `Player::GetPlayerbotAI`.
    fn unit_is_bot(&self, guid: u64) -> bool {
        self.sim_data().unit_is_bot(guid)
    }

    /// Whether bot `guid` is playing a player's own character (always-online) rather than a random
    /// bot. Its talents are its owner's to choose.
    fn bot_is_owned_character(&self, guid: u64) -> bool {
        self.sim_data().bot_is_owned_character(guid)
    }

    /// The buy price of `item` at `vendor` when the vendor sells it in its unlimited,
    /// unconditional rows; `None` otherwise. upstream: greenbots `SilvermoonVendorSelling`
    /// (`GetVendorItems()->FindItem`) and `ItemPrototype::BuyPrice`.
    fn bot_vendor_item_price(&self, vendor: u64, item: u32) -> Option<u32> {
        self.sim_data().bot_vendor_item_price(vendor, item)
    }

    /// Bot `guid`'s bag slots: `(empty equipped-bag slots, smallest equipped plain bag's size (0 =
    /// none), spare bags lying in the backpack)`. upstream: greenbots `SilvermoonBagWanted`.
    fn bot_bag_slots(&self, guid: u64) -> (u8, u8, u8) {
        self.sim_data().bot_bag_slots(guid)
    }

    /// `guid`'s master in its group: a human leader, else (a bot leading) the human of `guid`'s
    /// party, else the leader (`guid` itself when it leads); `None` ungrouped.
    /// upstream: `PlayerbotAI::UpdateAI`'s master pick over `GetGroupMaster()`.
    #[cfg(feature = "playerbots")]
    fn bot_group_master(&self, guid: u64) -> Option<u64> {
        self.sim_data().bot_group_master(guid)
    }

    /// `AllowTwoSide.Interaction.Group` — cross-faction grouping, which lets an enemy drive a bot.
    /// upstream: `sWorld.getConfig(CONFIG_BOOL_ALLOW_TWO_SIDE_INTERACTION_GROUP)`.
    fn allow_two_side_group(&self) -> bool {
        self.sim_data().allow_two_side_group()
    }

    /// The realm's level cap (`MaxPlayerLevel`). upstream: `CONFIG_UINT32_MAX_PLAYER_LEVEL`.
    fn max_player_level(&self) -> u32 {
        self.sim_data().max_player_level()
    }

    /// The querying bot's authoritative group context, if it is currently grouped.
    fn bot_group_context(&self, _guid: u64) -> Option<BotGroupContext> {
        None
    }

    /// The live creature spawned on this map from `creature.guid` `spawn` (dead or alive), or `None`
    /// when no such spawn is loaded here. A dungeon route names its packs by spawn (design §16 D28).
    fn creature_for_spawn(&self, spawn: u32) -> Option<u64> {
        self.sim_data().creature_for_spawn(spawn)
    }

    /// The exit portal of this instance nearest `guid`: `(trigger, x, y, z)`, or `None`. A bot left
    /// in a dungeon with nobody to run it walks out through it.
    fn bot_instance_exit(&self, guid: u64) -> Option<(u32, f32, f32, f32)> {
        self.sim_data().instance_exit_near(guid)
    }

    /// The live game object spawned on this map from `gameobject.guid` `spawn`, or `None` when it
    /// is not here. A dungeon route names its doors and levers by spawn (design §16 D28).
    fn gameobject_for_spawn(&self, spawn: u32) -> Option<u64> {
        self.sim_data().gameobject_for_spawn(spawn)
    }

    /// Game object `go`'s `GAMEOBJECT_STATE` (`0` open, `1` closed, `2` destroyed) and position,
    /// or `None` when it is not a game object here — whether a route's door stands open.
    fn gameobject_state(&self, go: u64) -> Option<(u8, (f32, f32, f32))> {
        self.sim_data().gameobject_state(go)
    }

    /// Whether player `guid` sits (eating, drinking, or just seated) — a bot-led pull waits for it
    /// to stand (design §16 D27). upstream: `Unit::IsSitState`.
    fn unit_is_sitting(&self, guid: u64) -> bool {
        self.sim_data().unit_is_sitting(guid)
    }

    /// Where player `guid`'s corpse lies (`map, x, y, z`) on whichever map that is — the ghost of a
    /// member released out of an instance has its body inside. upstream: `Player::GetCorpse`.
    fn player_corpse_location(&self, guid: u64) -> Option<(u32, f32, f32, f32)> {
        self.sim_data().player_corpse_location(guid)
    }
    /// The borrowed pure-simulation state ([`MapData`](crate::world::MapData)) behind this map. The
    /// bot host reads it to build a `Sync` decide view it can lend to a parallel worker pool while
    /// the map thread holds still (the off-thread cognition path); the live `MapState` returns
    /// `&self.sim`, the decide shim returns the view it already holds.
    fn sim_data(&self) -> &crate::world::MapData;

    /// A `Sync`, read-only line-of-sight / walkable-point view over the map's resident nav tiles. The
    /// bot host lends it to the parallel decide workers alongside [`sim_data`](Self::sim_data) so the
    /// nav reads (`LoS`, flee/safe-point) run for real off the map thread, since `MapData` carries no
    /// nav. The live `MapState` builds it from `self.nav` (an empty fail-open view when the map has no
    /// nav); the decide shim returns the view it already holds.
    fn los_view(&self) -> nav::LosView<'_>;

    /// The map's current tick clock, in milliseconds.
    fn now_ms(&self) -> u64;

    /// World position of `guid` on this map as `(x, y, z, orientation)`, or
    /// `None` if the guid is not a unit currently on the map.
    fn unit_position(&self, guid: u64) -> Option<(f32, f32, f32, f32)>;

    /// `(x, y, z)` of every human player currently on this map (sessioned characters only — managed
    /// bots are sessionless, so they never appear here). Used by the bot host to wake bots that sit
    /// inside a human's area of interest. Empty when no human is on the map. The default returns empty
    /// so mock/test worlds opt out; the live map overrides it.
    fn human_player_positions(&self) -> Vec<(f32, f32, f32)> {
        Vec::new()
    }

    /// The zone id of every human player on this map (sessioned only), one entry per human. Gates
    /// bot channel chatter to the zones a human can hear it in. Empty by default (mock/test worlds).
    fn human_player_zone_ids(&self) -> Vec<u32> {
        Vec::new()
    }

    /// Whether a real (sessioned, non-bot) human player is within `range` yards of `guid` (3D).
    /// Backed by [`human_player_positions`](Self::human_player_positions), so it is `false` whenever
    /// no human is on the map — the common offline case short-circuits before touching `guid`. Used
    /// by the AI LOD to scale processing depth by *actual* human proximity rather than group
    /// membership (a bot-only party must not read as "human nearby").
    fn bot_human_player_nearby(&self, guid: u64, range: f32) -> bool {
        let humans = self.human_player_positions();
        if humans.is_empty() {
            return false;
        }
        let Some((bx, by, bz, _)) = self.unit_position(guid) else {
            return false;
        };
        let r2 = range * range;
        humans.iter().any(|&(hx, hy, hz)| {
            let (dx, dy, dz) = (bx - hx, by - hy, bz - hz);
            dx * dx + dy * dy + dz * dz <= r2
        })
    }

    /// Whether `guid` is a live unit on this map.
    fn unit_is_alive(&self, guid: u64) -> bool;

    /// A one-lookup [`UnitState`] snapshot of `guid`'s vitals and identity, or
    /// `None` if the guid is not a unit (player or creature) on this map.
    fn unit_state(&self, guid: u64) -> Option<UnitState>;

    // --- Combat state (Phase D) ---

    /// The spell id and `0.0..=1.0` progress of `guid`'s in-flight (non-channel)
    /// cast, or `None` if it is not casting.
    fn unit_cast(&self, guid: u64) -> Option<(u32, f32)>;

    /// Whether `guid` is channeling a spell.
    fn unit_is_channeling(&self, guid: u64) -> bool;

    /// `guid`'s current melee/attack target, or `0` if it has none.
    fn unit_target(&self, guid: u64) -> u64;

    /// `guid`'s display name (player name or creature template name); empty if not found.
    fn unit_name(&self, guid: u64) -> String;

    /// Whether `guid` is in combat.
    fn unit_in_combat(&self, guid: u64) -> bool;

    /// `guid`'s combo points on its current combo target (`0` if none).
    fn unit_combo_points(&self, guid: u64) -> u8;

    // --- Auras (Phase D) ---

    /// `guid`'s aura for `spell_id`, if present.
    fn unit_aura(&self, guid: u64, spell_id: u32) -> Option<AuraInfo>;

    /// All of `guid`'s active auras.
    fn unit_auras(&self, guid: u64) -> Vec<AuraInfo>;

    /// Find a party member of `guid` (self included) carrying a debuff this bot could dispel,
    /// as `(member_guid, debuff_spell_id)`. `dispel_mask` is `1 << DISPEL_*` per bit (`0` = any
    /// dispellable type). `spell_range` bounds how far a member may be; a debuff with under
    /// `min_aura_duration_ms` left is skipped (about to fade). upstream:
    /// `PartyMemberToDispel` + `PlayerbotAI::HasAuraToDispel`/`canDispel`.
    fn find_dispellable_target(
        &self,
        guid: u64,
        dispel_mask: u8,
        spell_range: f32,
        min_aura_duration_ms: u32,
    ) -> Option<(u64, u32)>;

    /// `guid`'s `UNIT_FIELD_AURASTATE` bitmask (reactive-ability gates).
    fn unit_aura_state_mask(&self, guid: u64) -> u32;

    // --- Threat (Phase D) ---

    /// `guid`'s threat table as `(attacker, threat)` pairs, living attackers only,
    /// ordered highest threat first (the head is the current tank).
    fn unit_threat_list(&self, guid: u64) -> Vec<(u64, f32)>;

    /// `from`'s threat against `guid` (`0.0` if absent from the table).
    fn unit_threat_from(&self, guid: u64, from: u64) -> f32;

    /// The living units currently attacking `guid` — the reverse of the victim-keyed threat map
    /// (which never lists a player bot as a holder, so a bot can't read its own attackers from
    /// `unit_threat_list`). A unit attacks `guid` when it targets `guid` in combat or holds `guid`
    /// on its threat list. upstream: `AttackersValue` (`getAttackers()` + `GetVictim()==bot` /
    /// `getThreat(bot) > 0`).
    fn bot_attackers(&self, guid: u64) -> Vec<u64>;

    /// Whether `guid` is currently fleeing (a creature running for assistance /
    /// on a low-health flee). upstream: `GetMotionMaster()->GetCurrentMovementGeneratorType()`
    /// being `FLEEING_MOTION_TYPE` / `TIMED_FLEEING_MOTION_TYPE`, used by the
    /// `threat` strategy to skip throttling on a target that's running away.
    fn unit_is_fleeing(&self, guid: u64) -> bool;

    // --- Misc unit state (Phase D) ---

    /// Whether `guid` is on a taxi flight.
    fn unit_on_taxi(&self, guid: u64) -> bool;

    /// Whether `guid` is mounted — a mount aura, or riding a taxi.
    fn unit_is_mounted(&self, guid: u64) -> bool;

    // --- Location (Phase D) ---

    /// The map id this bot's map task serves.
    fn map_id(&self) -> u32;

    /// The instance id of this map task (`0` for the open-world/continent map).
    fn instance_id(&self) -> u32;

    /// Whether this is an open-world (non-instanced) map.
    fn is_overworld(&self) -> bool;

    /// This map's [`MapKindTag`] — the flat discriminant of the crate-private `MapKind`. The bot
    /// coordinator dispatches its policy on it (continent director / instance puppet-master / BG
    /// commander). This is the one clean bridge across the `MapKind` privacy boundary; the host must
    /// not re-derive kind from `is_overworld`/`instance_id`, which cannot tell a dungeon from a BG.
    fn map_kind_tag(&self) -> MapKindTag;

    /// This map's internal name, lowercased (e.g. `"azeroth"`); empty if unknown.
    fn map_name_lower(&self) -> String;

    /// The terrain area id under `guid` (`0` if off-map or the tile isn't resident).
    fn unit_area_id(&self, guid: u64) -> u32;

    /// The parent zone id under `guid` (the area resolved up to its zone; `0` if unknown).
    fn unit_zone_id(&self, guid: u64) -> u32;

    /// The `AreaTable` level of the area under `guid`, else of its zone; `0` if neither has one.
    fn unit_area_level(&self, guid: u64) -> i32;

    /// The `AreaTable` name under `guid`, lowercased; empty if unknown.
    fn area_name_lower(&self, guid: u64) -> String;

    /// The `AreaTable` name of `guid`'s zone and of the area it stands in, as the client shows them
    /// (`("Elwynn Forest", "Goldshire")`); empty when unknown. Fills the bot text placeholders
    /// `%zone_name` / `%area_name`. upstream: `GetLocalizedAreaName(current_zone / current_area)`.
    fn zone_and_area_names(&self, guid: u64) -> (String, String) {
        let _ = guid;
        (String::new(), String::new())
    }

    // --- Inventory / equip (Phase D) ---

    /// `guid`'s equipped-gear durability as a percentage `0..=100` (100 when nothing
    /// equipped has durability).
    fn bot_durability_pct(&self, guid: u64) -> u8;

    /// The durability percentage `0..=100` of `guid`'s *worst* equipped item (100 when nothing
    /// durability-bearing is equipped) — the per-item repair trigger, catching a single near-broken
    /// weapon the high average hides.
    fn bot_lowest_item_durability_pct(&self, guid: u64) -> u8;

    /// `guid`'s bag fullness as a percentage `0..=100` (occupied inventory slots over
    /// total capacity — backpack plus equipped bags).
    fn bot_bag_space_pct(&self, guid: u64) -> u8;

    /// `guid`'s gear score: the summed item level of its equipped items.
    fn bot_equip_gear_score(&self, guid: u64) -> u32;

    /// The template entry of the item equipped in equipment `slot` (`0..=18`), or `0` when the slot
    /// is empty. upstream: `Player::GetItemByPos(INVENTORY_SLOT_BAG_0, slot)`.
    fn bot_equipped_item_in_slot(&self, guid: u64, slot: u8) -> u32;

    /// Whether the item the bot has equipped in `slot` is broken (zero durability with a real max).
    /// upstream: the `oldItemIsBroken` test in `QueryItemUsageForEquip`.
    fn bot_equipped_item_broken(&self, guid: u64, slot: u8) -> bool;

    /// Whether the bot's best-durability held instance of `item_id` is broken (zero durability with a
    /// real max). upstream: the `itemIsBroken` test in `QueryItemUsageForEquip` (over `CurrentItem`).
    fn bot_item_broken(&self, guid: u64, item_id: u32) -> bool;

    /// Destroy every item the bot has equipped (equipment slots `0..=18`), un-applying each item's
    /// stats and persisting the removal — the strip step before a full gear re-roll. upstream:
    /// `PlayerbotFactory::InitEquipment`'s pre-equip `DestroyItem` sweep.
    fn bot_destroy_all_equipped_items(&mut self, guid: u64);

    /// Create `item_id` directly into equipment `slot` (destroying any item already there), apply its
    /// stats, and persist it; `random_property` (`0` = none) overrides the rolled suffix. Returns
    /// whether the equip succeeded. upstream: `PlayerbotFactory::EquipNewItem` +
    /// `SetItemRandomProperties`.
    fn bot_equip_new_item_in_slot(
        &mut self,
        guid: u64,
        slot: u8,
        item_id: u32,
        random_property: u32,
    ) -> bool;

    /// Install the bot's race/class base stats for its level and recompute all derived stats and max
    /// vitals (leaving it at full health/mana) — so freshly-equipped gear contributes. upstream:
    /// `Player::InitStatsForLevel(true)` + `Player::UpdateAllStats`.
    fn bot_init_stats_for_level(&mut self, guid: u64);

    /// Apply the bot's class/spec enchant template to every equipped item: for each worn slot, the
    /// `ai_playerbot_enchants` row matching `class` + `class*10 + best-tab` + slot supplies an Enchant
    /// spell whose permanent enchant is applied. upstream: `PlayerbotFactory::EnchantEquipment`.
    fn bot_enchant_all_equipment(&mut self, guid: u64);

    /// How many of item template `item_id` the bot carries in its bags (backpack + equipped bags,
    /// not worn-gear slots). upstream: `Player::GetItemCount(id, false)`.
    fn bot_item_count_in_bags(&self, guid: u64, item_id: u32) -> u32;

    // --- Vendor (Phase D action surface) ---

    /// Sell one stack of item template `item_id` from the bot's bags to a vendor within interaction
    /// range. Returns whether an item was sold. upstream: `HandleSellItemOpcode`.
    fn bot_sell_item(&mut self, guid: u64, item_id: u32) -> bool;

    /// List one stack of item template `item_id` from the bot's bags at an auctioneer within
    /// interaction range, for an 8-hour auction at `start_bid` / `buyout` (the deposit is charged as
    /// for a player). Returns whether the listing was submitted. upstream: playerbot
    /// `AhAction::PostItem` → `WorldSession::HandleAuctionSellItem`.
    fn bot_auction_post(&mut self, guid: u64, item_id: u32, start_bid: u32, buyout: u32) -> bool;

    /// Buy out `auction_id` for `buyout` copper at an auctioneer within interaction range, paying
    /// from the bot's purse and receiving the item by mail (and paying the seller minus the AH
    /// cut). Returns whether the purchase succeeded. upstream: `HandleAuctionPlaceBid`.
    fn bot_auction_buy(&mut self, guid: u64, auction_id: u32, buyout: u32) -> bool;

    /// Sell every grey-quality (poor) item from the bot's bags to a nearby vendor, **holding back any
    /// stack the town-economy policy wants auctioned** (a whitelisted or trade-good grey). Returns the
    /// count sold. upstream: the bot "sell trash" routine over `HandleSellItemOpcode`.
    fn bot_sell_grey_items(&mut self, guid: u64) -> u32;

    /// Sell every vendor-bound stack (grey junk plus unwanted low green gear) from the bot's bags to a
    /// nearby vendor, per the shared town-economy policy — the wider "offload loot" pass a bot runs on
    /// a town trip, which holds back everything the auction pass will list. Returns the count sold.
    fn bot_vendor_sell_junk(&mut self, guid: u64) -> u32;

    /// Whether the bot has any grey-quality, sellable item in its bags (the gate for visiting a
    /// vendor to offload trash).
    fn bot_has_grey_items(&self, guid: u64) -> bool;

    /// Buy `qty` of item template `item_id` from a vendor within interaction range. Returns whether
    /// the purchase was issued. upstream: `HandleBuyItemOpcode`.
    fn bot_buy_from_vendor(&mut self, guid: u64, item_id: u32, qty: u32) -> bool;

    /// Repair all the bot's damaged items at a repair vendor within interaction range. Returns
    /// whether a repair vendor was found. upstream: `HandleRepairItemOpcode` (repair-all).
    fn bot_repair_all(&mut self, guid: u64) -> bool;

    /// Buy every green spell the class or profession trainer `trainer` teaches that the bot can pay for while
    /// keeping `reserve` copper, paying the trainer for each. Returns the copper spent (the decide
    /// view queues it and answers `0`). upstream: greenbots
    /// `playerbot/strategy/actions/TrainerAction.cpp` `[TrainerAction::Iterate]`
    fn bot_train_at(&mut self, guid: u64, trainer: u64, reserve: u32) -> u32;

    /// Repair everything "Repair All" covers on the bot for free, no vendor needed — the random-bot
    /// refresh's repair (live map only; the decide view answers `0`). Returns how many items it
    /// mended. upstream: `RandomPlayerbotMgr::Refresh` → `Player::DurabilityRepairAll(false, …)`.
    fn bot_repair_all_free(&mut self, _guid: u64) -> usize {
        0
    }

    // --- Auction house (AH economy) ---

    /// The bot's persisted AH sell-price multiplier as a percentage (`80..=250`, i.e. `0.8..2.5`),
    /// stored per bot in the random-bot event KV with a random 2h–48h TTL so a bot's asking prices
    /// stay stable for a while, then re-roll. Reads the still-valid stored value, or rolls and
    /// persists a fresh one. upstream: `RandomPlayerbotMgr::GetSellMultiplier` (the `sellmultiplier`
    /// event value).
    fn bot_sell_multiplier(&mut self, guid: u64) -> u32;

    // --- Loot (Phase D action surface) ---

    /// Open the loot window on creature corpse `target` for the bot (interaction-range + alive gates
    /// apply). Returns whether the window opened. upstream: `HandleLootOpcode`.
    fn bot_open_loot(&mut self, guid: u64, target: u64) -> bool;

    /// Take everything from the bot's currently-open loot window — every takeable item slot, then the
    /// money — and close it. Returns whether a window was open. upstream: the
    /// `HandleAutostoreLootItemOpcode` + `HandleLootMoneyOpcode` + `HandleLootReleaseOpcode` sequence.
    fn bot_take_all_loot(&mut self, guid: u64) -> bool;

    /// The `(slot, item_id, count)` of each takeable item in the bot's currently-open loot window
    /// (for selective looting). Empty when no window is open. upstream: the loot-item enumeration in
    /// `StoreLootAction::Execute`.
    fn bot_loot_slots(&self, guid: u64) -> Vec<(u8, u32, u32)>;

    /// Take one item `slot` from the bot's currently-open loot window. Returns whether it was taken.
    /// upstream: `HandleAutostoreLootItemOpcode` for a single slot.
    fn bot_take_loot_slot(&mut self, guid: u64, slot: u8) -> bool;

    /// Take the money from the bot's currently-open loot window and close it. Returns whether a
    /// window was open. The selective companion to [`Self::bot_take_all_loot`]. upstream:
    /// `HandleLootMoneyOpcode` + `HandleLootReleaseOpcode`.
    fn bot_finish_looting(&mut self, guid: u64) -> bool;

    // --- Social / chat (Phase D action surface) ---

    /// Play a one-shot emote animation (`Emote` id) for the bot, seen by nearby players. Returns
    /// whether the id was valid. upstream: `Unit::HandleEmote` (`SMSG_EMOTE`).
    fn bot_emote(&mut self, guid: u64, emote: u32) -> bool;

    /// Perform a `/`-text-emote (`TextEmote` id, e.g. wave) for the bot — the chat line plus its
    /// `EmotesText.dbc` animation. Returns whether the id was valid. upstream: `HandleTextEmoteOpcode`.
    fn bot_text_emote(&mut self, guid: u64, text_emote: u32) -> bool;

    /// Whisper `msg` from the bot to player `target` when it is on the same map (per-command replies
    /// to the commander). Returns whether it was delivered. upstream: `Player::Whisper`.
    fn bot_whisper(&mut self, guid: u64, target: u64, msg: &str) -> bool;

    /// Whisper `msg` to `target` on the addon language (`LANG_ADDON`), so a client addon consumes it
    /// as `CHAT_MSG_ADDON` rather than printing it. Returns whether it was delivered.
    fn bot_whisper_addon(&mut self, guid: u64, target: u64, msg: &str) -> bool;

    /// Broadcast `"PREFIX\tBODY"` to the bot's party/raid on `LANG_ADDON` for inter-addon protocols
    /// (e.g. KLH Threat Meter). Returns whether it was sent.
    fn bot_group_addon(&mut self, guid: u64, prefix: &str, msg: &str) -> bool;

    /// Say `msg` in the bot's current-zone General channel, joining it server-side first. Returns
    /// whether a line was dispatched (`false` when the zone is unknown). upstream: `SayToGeneral`.
    fn bot_say_general(&mut self, guid: u64, msg: &str) -> bool;

    /// Say `msg` in a named channel (`"World"`, `"LookingForGroup"`, …), joining it server-side
    /// first. Returns whether a line was dispatched. upstream: `SayToWorld` / `SayToLFG`.
    fn bot_say_channel(&mut self, guid: u64, channel: &str, msg: &str) -> bool;

    /// `/yell` `msg` from the bot (local). Returns whether it was said. upstream: `SayToYell`.
    fn bot_yell(&mut self, guid: u64, msg: &str) -> bool;

    /// Say `msg` in the bot's guild chat, or `false` when it has no guild. upstream: `SayToGuild`.
    fn bot_guild_say(&mut self, guid: u64, msg: &str) -> bool;

    /// Say `msg` in the bot's current city Trade channel (`"Trade - <zone>"`), joining it first.
    /// upstream: `SayToTrade`.
    fn bot_say_trade(&mut self, guid: u64, msg: &str) -> bool;

    /// Whether the bot is in a capital city (gates `SAY_CITY`/`YELL_CITY`/Trade). upstream:
    /// `current_area->flags & AREA_FLAG_CAPITAL`.
    fn bot_in_capital(&self, guid: u64) -> bool;

    /// Greet one real human near the bot that it has not greeted while they stayed nearby: face
    /// them, play `/hello` at them, and `/say` `line` (nothing when empty). Returns whether a human
    /// was greeted. upstream: `GreetAction::Execute` (face, `TEXTEMOTE_HELLO` with the human
    /// selected, remember them as "already seen").
    fn bot_greet_nearby_player(&mut self, guid: u64, line: &str) -> bool;

    /// Set the bot's stand state (`0` stand, `1` sit, `3` sleep, `8` kneel) — what the client's
    /// sit / stand sends for a player. Returns whether the bot is a player on this map. upstream:
    /// `Unit::SetStandState`.
    fn bot_set_stand_state(&mut self, guid: u64, state: u8) -> bool;

    // --- Group (Phase D action surface; routed to the cross-map GroupRegistry) ---
    //
    // Party/raid state lives in the world loop's `GroupRegistry`, not on the map, so these forward a
    // `GroupRequest` through the map task's `WorldHandle` (the same path a player's group packet
    // takes). Fire-and-forget: they return whether the request was sent; the resulting state change
    // arrives asynchronously and the bot re-reads it next tick via the group accessors.

    /// Accept the bot's pending group invite. upstream: `CMSG_GROUP_ACCEPT`. Cheap, fire-and-forget:
    /// the world actor no-ops when there is no pending invite, so this is safe to call every tick.
    fn bot_group_accept_invite(&mut self, guid: u64) -> bool;

    /// Adopt a freshly-joined group's raid lock: drop the bot's own saved raid binds that are not on
    /// its current map. Does a DB write, so it is called ONCE on an actual join (detected via the
    /// group roster changing) — never speculatively per tick. upstream: `ResetRaidsAction`.
    fn bot_clear_raid_binds_on_group_join(&mut self, guid: u64);

    /// Invite same-map player `target` to the bot's group (resolves their name). Returns whether the
    /// target was found. upstream: `CMSG_GROUP_INVITE`.
    fn bot_group_invite(&mut self, guid: u64, target: u64) -> bool;

    /// Leave the bot's current group. upstream: `CMSG_GROUP_DISBAND`.
    fn bot_group_leave(&mut self, guid: u64) -> bool;

    /// Hand group leadership to member `target`. upstream: `CMSG_GROUP_SET_LEADER`.
    fn bot_group_set_leader(&mut self, guid: u64, target: u64) -> bool;

    /// Answer a pending ready-check as ready. upstream: `MSG_RAID_READY_CHECK` (member response).
    fn bot_group_accept_ready_check(&mut self, guid: u64) -> bool;

    /// Start a ready check for the bot's group (refused server-side unless the bot leads or assists
    /// it). upstream: `MSG_RAID_READY_CHECK` (the leader's request branch).
    fn bot_group_start_ready_check(&mut self, guid: u64) -> bool;

    /// Say `msg` to the bot's group: party chat, raid chat in a raid, and a raid warning when
    /// `warning` is asked and the bot leads the raid (a party's raid warning is refused under the
    /// default `Chat.RestrictedRaidWarnings`, so a party gets the ordinary party line). `false` when
    /// the bot is ungrouped. upstream: `CHAT_MSG_PARTY` / `CHAT_MSG_RAID` / `CHAT_MSG_RAID_WARNING`.
    fn bot_group_say(&mut self, guid: u64, msg: &str, warning: bool) -> bool;

    /// Set raid target marker `icon` (0–7) on `target` (`0` clears). upstream: `MSG_RAID_TARGET_UPDATE`.
    fn bot_group_set_raid_target(&mut self, guid: u64, target: u64, icon: u8) -> bool;

    // --- Movement / taxi (Phase D action surface) ---

    /// The `(x, y, z)` of the flight-master taxi node on the bot's map nearest the bot, for the bot's
    /// team, or `None` when the map has no node. The bot walks here to catch a flight. upstream: the
    /// `TaxiNodes.dbc` nearest-node scan.
    fn bot_nearest_taxi_node_pos(&self, guid: u64) -> Option<(f32, f32, f32)>;

    // --- Pets: runtime control (Phase D action surface; factory pet setup is the bot_pet_* group) ---

    /// Whether the bot's active pet is alive. upstream: `Pet::isAlive`.
    fn bot_pet_is_alive(&self, guid: u64) -> bool;

    /// The reaction stance of the bot's active pet (`0` passive / `1` defensive / `2` aggressive),
    /// or `None` with no pet — read off the borrowed sim state, so it answers the same in the decide
    /// view and on the live map. Its write is the live map's `MapState::bot_set_pet_react_state`.
    /// upstream: `CreatureAI::GetReactState`, as `PullStartAction` reads it.
    fn bot_pet_react_state(&self, guid: u64) -> Option<u8> {
        self.sim_data().bot_pet_react_state(guid)
    }

    /// The bot's active combat pet as a targetable guid (`0` when it has none), so heal/buff target
    /// selection can treat the pet like any other friendly unit. Never a vanity/mini-pet. upstream:
    /// `PetTargetValue`.
    fn bot_pet_handle(&self, guid: u64) -> u64;

    /// The bot's active pet's health as a percentage `0..=100` (`0` with no pet). upstream:
    /// `Pet::GetHealthPercent`.
    fn bot_pet_health_pct(&self, guid: u64) -> u8;

    /// Command the bot's active pet to attack `target`; returns whether it engaged. upstream: the
    /// pet `COMMAND_ATTACK` action.
    fn bot_pet_attack(&mut self, guid: u64, target: u64) -> bool;

    /// Have the bot's active pet cast `spell_id` at `target`. Returns whether the bot has a pet.
    /// upstream: `CMSG_PET_CAST_SPELL`.
    fn bot_pet_cast_spell(&mut self, guid: u64, spell_id: u32, target: u64) -> bool;

    /// Revive the bot's dead pet to full health. Returns whether the bot has a pet. upstream:
    /// the Revive Pet spell.
    fn bot_revive_pet(&mut self, guid: u64) -> bool;

    /// Summon the bot to player `requester` (teleport to their position), reviving it in place
    /// first if dead. A same-map requester is an inline blink; a requester on another map task is
    /// reached through the registry's cross-map `.appear` transfer. Always returns `true` (the bot
    /// obeys; a stale/offline requester simply resolves to nothing). upstream: `PlayerBots` `SummonAction`.
    fn bot_summon_to_player(&mut self, guid: u64, requester: u64) -> bool;

    /// Feed the bot's pet a bag food item that matches its diet (the pet family's food mask). Returns
    /// whether a suitable food was fed. upstream: `SPELL_EFFECT_FEED_PET`.
    fn bot_feed_pet(&mut self, guid: u64) -> bool;

    /// Share quest `quest_id` with the bot's nearby party. Returns whether the bot held it. upstream:
    /// `CMSG_PUSHQUESTTOPARTY`.
    fn bot_share_quest(&mut self, guid: u64, quest_id: u32) -> bool;

    // --- Death / resurrection (Phase D action surface) ---

    /// Release the dead bot's spirit (become a ghost, corpse stays). Returns whether it was eligible
    /// (dead). upstream: `CMSG_REPOP_REQUEST`.
    fn bot_release_spirit(&mut self, guid: u64) -> bool;

    /// Reclaim the bot's corpse (revive at it, no sickness) when in range and past the reclaim delay.
    /// Returns whether the bot ended up alive. upstream: `CMSG_RECLAIM_CORPSE`.
    fn bot_reclaim_corpse(&mut self, guid: u64) -> bool;

    /// A ghost caught in a death loop takes its hearth home: when it carries a Hearthstone that is
    /// ready, the stone's cooldown starts and the ghost is moved to its home bind, where it revives at
    /// the nearest spirit healer as any ghost does. Returns whether it went. upstream: greenbots
    /// `playerbot/silvermoon/Recovery.cpp` `[SilvermoonMarkStruggling]` (the struggling hearth), for a
    /// bot that never lives long enough to cast it
    fn bot_ghost_hearth(&mut self, guid: u64) -> bool;

    /// Accept the bot's pending resurrection offer (from a player's rez spell). Returns whether one
    /// was pending. upstream: `CMSG_RESURRECT_RESPONSE` (accept).
    fn bot_accept_resurrect(&mut self, guid: u64) -> bool;

    /// The `(x, y, z)` of the bot's corpse, or `None` if it has none. upstream: the corpse position.
    fn bot_corpse_position(&self, guid: u64) -> Option<(f32, f32, f32)>;

    /// The `(x, y, z)` of the graveyard the bot's ghost was released to (`None` if not dead /
    /// unresolved). Cached at release so the corpse-run-vs-graveyard decision needs no per-tick DB
    /// query. upstream: `BestGraveyardValue`.
    fn bot_graveyard_position(&self, guid: u64) -> Option<(f32, f32, f32)>;

    /// Resurrect the bot at full health/power, clearing its corpse and ghost flag (a no-op if it is
    /// already alive). The bot factory's first finalisation step. upstream: `PlayerbotFactory`'s
    /// `bot->ResurrectPlayer(1.0f)`.
    fn bot_resurrect_full(&mut self, guid: u64);

    /// Drop the bot out of combat: clear its attackers and stop its melee. upstream: the factory's
    /// `bot->CombatStop(true)` finalisation.
    fn bot_combat_stop(&mut self, guid: u64);

    /// Set (`set = true`) or clear a `PLAYER_FLAGS` bit on the bot and broadcast the change — e.g. the
    /// hide-helm / hide-cloak cosmetic bits the factory applies. upstream: `Player::SetFlag` /
    /// `RemoveFlag(PLAYER_FLAGS, …)`.
    fn bot_set_player_flag(&mut self, guid: u64, flag: u32, set: bool);

    // --- Equipment: runtime (Phase D action surface; factory equip is `bot_equip_new_item_in_slot`) ---

    /// Auto-equip the first bag item of template `item_id` into its slot. Returns whether one was
    /// found. upstream: `HandleAutoEquipItemOpcode`.
    fn bot_equip_item(&mut self, guid: u64, item_id: u32) -> bool;

    /// Unequip the worn item of template `item_id` into a free bag slot. Returns whether it was worn
    /// and a free slot existed. upstream: the swap-to-bag move.
    fn bot_unequip_item(&mut self, guid: u64, item_id: u32) -> bool;

    /// Destroy the first bag stack of template `item_id`. Returns whether one was found. upstream:
    /// `HandleDestroyItemOpcode`.
    fn bot_destroy_item(&mut self, guid: u64, item_id: u32) -> bool;

    /// Whether the bot's worn weapon in `slot` (0 main, 1 off, 2 ranged) carries a temporary enchant.
    /// upstream: `Item::GetEnchantmentId(TEMP_ENCHANTMENT_SLOT)`.
    fn bot_weapon_enchanted(&self, guid: u64, slot: u8) -> bool;

    // --- Bank (Phase D action surface) ---

    /// Deposit the first bag stack of template `item_id` into the bank (a banker must be in range).
    /// Returns whether one was deposited. upstream: `HandleAutoBankItemOpcode`.
    fn bot_bank_deposit_item(&mut self, guid: u64, item_id: u32) -> bool;

    /// Withdraw the first banked stack of template `item_id` into the bags (a banker must be in
    /// range). Returns whether one was withdrawn. upstream: `HandleAutoStoreBankItemOpcode`.
    fn bot_bank_withdraw_item(&mut self, guid: u64, item_id: u32) -> bool;

    // --- Mail (Phase D action surface) ---

    /// Take the item + money attachment from every mail in the bot's inbox (a mailbox must be in
    /// range). Returns whether anything was taken. upstream: the `HandleMailTakeItem` /
    /// `HandleMailTakeMoney` sweep.
    fn bot_mail_take_all(&mut self, guid: u64) -> bool;

    /// The nearest mailbox gameobject (raw guid) within `range` of the bot, or `0` if none. Unlike
    /// the interaction-range mailbox lookup behind [`bot_mail_take_all`], this reaches across a whole
    /// city so the mailbox chore can walk the bot to it before collecting mail.
    fn bot_nearest_mailbox_in_range(&self, guid: u64, range: f32) -> u64;

    /// Return every item-bearing player-to-player mail in the bot's inbox to its real-player sender
    /// (mail from another bot account, auction/creature mail, and the bot's own COD sends are left
    /// alone). No mailbox is required — it is the autonomous "you mailed me an item by mistake"
    /// courtesy a random bot performs instead of pocketing player mail. Returns whether anything was
    /// bounced. upstream: playerbot `CheckMailAction`.
    fn bot_mail_return_to_sender(&mut self, guid: u64) -> bool;

    /// Take the item + money from the 1-based `mail_index`-th mail (a mailbox must be in range).
    /// Returns whether anything was taken. upstream: `HandleMailTakeItem` / `HandleMailTakeMoney`.
    fn bot_mail_take_index(&mut self, guid: u64, mail_index: u32) -> bool;

    /// Mail the bot's instance of `item_id` to character `receiver`, at a mailbox in range,
    /// cash-on-delivery at the item's vendor sell price. A soulbound/bound, conjured-consumable, or
    /// unsellable attachment is refused, and a money-only request (`item_id == 0`) is refused
    /// outright — a random bot never hands over money. Returns whether it was sent. upstream:
    /// playerbot `SendMailAction`.
    fn bot_send_mail_item(&mut self, guid: u64, receiver: u64, item_id: u32, money: u32) -> bool;

    // --- Duel / trade (Phase D action surface) ---

    /// Accept the bot's pending duel request. Returns whether one was pending. upstream:
    /// `CMSG_DUEL_ACCEPTED`.
    fn bot_accept_duel(&mut self, guid: u64) -> bool;

    /// Decline / cancel the bot's duel. Returns whether one existed. upstream: `CMSG_DUEL_CANCELLED`.
    fn bot_decline_duel(&mut self, guid: u64) -> bool;

    /// The bot's duel state: `0` none, `1` a request before the fight, `2` a fight in progress.
    fn bot_duel_state(&self, guid: u64) -> u8;

    /// The opponent in the bot's live duel (`0` when not in an in-progress duel). PvP target
    /// selection prioritises the duel opponent (it stays same-faction, so it is NOT in the hostile
    /// scan). upstream `EnemyPlayerValue::Calculate`: returns `bot->duel->opponent` first.
    fn bot_duel_opponent(&self, guid: u64) -> u64;

    /// Accept the bot's open trade. Returns whether a trade window was open. upstream:
    /// `CMSG_ACCEPT_TRADE`.
    fn bot_accept_trade(&mut self, guid: u64) -> bool;

    /// Put up to `count` whole bag stacks of template `item_id` into the next free trade slots (the
    /// trade must be open); `count` of `0` adds one stack. Returns whether at least one was added.
    /// upstream: `TradeAction`'s `CMSG_SET_TRADE_ITEM` loop.
    fn bot_trade_add_item(&mut self, guid: u64, item_id: u32, count: u32) -> bool;

    // --- Gossip / gameobject (Phase D action surface) ---

    /// Open gossip with creature `npc`. Returns whether it was a creature. upstream:
    /// `CMSG_GOSSIP_HELLO`.
    fn bot_interact_npc(&mut self, guid: u64, npc: u64) -> bool;

    /// Open gossip with the nearest creature of template `entry` in interaction range. Returns
    /// whether one was found. upstream: `CMSG_GOSSIP_HELLO`.
    fn bot_gossip_hello_entry(&mut self, guid: u64, entry: u32) -> bool;

    /// Use gameobject `go` (chest, node, door, quest object). Returns whether it was a gameobject.
    /// upstream: `CMSG_GAMEOBJ_USE`.
    fn bot_use_gameobject(&mut self, guid: u64, go: u64) -> bool;

    /// Drive one tick of gathering herb/mining node `go`: `0` the bot can't work it, `1` gathering is
    /// in progress (an animated cast is running — high-resolution, when a human is watching), `2` the
    /// node was gathered (loot taken, skill checked, node depleted / vein refilled). When no human can
    /// see the bot this resolves instantly with no cast (low-resolution). See [`Self::bot_skin_corpse`]
    /// for the corpse-skinning analogue.
    fn bot_gather_node(&mut self, guid: u64, go: u64) -> u32;

    /// The raw guid of the nearest gameobject of template `entry` within `range` of the bot, or `0`.
    fn bot_nearest_go_by_entry(&self, guid: u64, entry: u32, range: f32) -> u64;

    /// The `(guid, x, y, z)` of every gameobject of template `entry` within `range` of the bot — the
    /// live hazards of that type the bot can see, which the hazard-registration leaf caches into its
    /// hazard memory. upstream: `CloseToGameObjectHazardTrigger::GetPossibleHazards`.
    fn bot_gameobject_hazards_by_entry(
        &self,
        guid: u64,
        entry: u32,
        range: f32,
    ) -> Vec<(u64, f32, f32, f32)>;

    /// Use the nearest quest-starting gameobject within `range`. Returns whether one was used.
    /// upstream: the bot "use a quest object" routine.
    fn bot_use_nearby_quest_object(&mut self, guid: u64, range: f32) -> bool;

    /// Interrupt the bot's own in-progress (non-melee) cast. Returns `true`. upstream:
    /// `Spell::cancel` / `InterruptNonMeleeSpells`.
    fn bot_interrupt_own_cast(&mut self, guid: u64) -> bool;

    /// The bot's quest log as `(quest_id, complete)` pairs. upstream: `Player::m_QuestStatus`.
    fn bot_quest_log_entries(&self, guid: u64) -> Vec<(u32, bool)>;

    /// The `(required item id, required count)` pairs of every *incomplete* quest in the bot's log —
    /// the item objectives it still needs to collect. upstream: the `Quest::ReqItemId/ReqItemCount`
    /// walk in `ItemUsageValue::IsNeededForQuest`.
    fn bot_incomplete_quest_req_items(&self, guid: u64) -> Vec<(u32, u32)>;

    /// Whether creature template `entry` is still a needed kill objective of one of the bot's
    /// incomplete quests — a positive `ReqCreatureOrGOId` whose credited count is below the required
    /// count. Drives quest-mob target preference. upstream: the `ReqCreatureOrGOCount &&
    /// hasCount < reqCount` gate in `QuestValues` (`NeedQuestObjective`).
    fn is_quest_objective_creature(&self, guid: u64, entry: u32) -> bool;

    /// The bot's worst-case gear repair bill — the full repair cost of every equipped item plus any
    /// already-damaged bag item. The money it should reserve for repairs. upstream:
    /// `MaxGearRepairCostValue::Calculate`.
    fn bot_max_repair_cost(&self, guid: u64) -> u32;

    /// What "Repair All" would cost the bot right now: the repair of every damaged item it covers
    /// (equipment, bags, backpack and bag contents), before any reputation discount. 0 when nothing
    /// is damaged.
    fn bot_repair_bill(&self, guid: u64) -> u32;

    /// The cheapest single repair among the damaged items "Repair All" covers (0 when nothing is
    /// damaged): the least a repairer visit needs to mend anything.
    fn bot_cheapest_repair(&self, guid: u64) -> u32;

    /// Whether casting craft spell `spell_id` would still raise the bot's skill (the recipe is below
    /// grey and the skill is not maxed). upstream: `ShouldCraftSpellValue::SpellGivesSkillUp`.
    fn bot_spell_gives_skill_up(&self, guid: u64, spell_id: u32) -> bool;

    /// Total gold to train every spell currently available to the bot from trainers of `trainer_type`
    /// (`0` class / `1` mounts / `2` tradeskills) — the sum of green-trainable spell costs, deduped
    /// across trainers (level/skill met, not already known). upstream: `TrainCostValue`.
    fn bot_train_cost(&self, guid: u64, trainer_type: u8) -> u32;

    /// The slot count of the bot's smallest equipped bag, or `0` when it has a free bag slot (so any
    /// bag is an upgrade). upstream: `ItemUsageValue::GetSmallestBagSize`.
    fn bot_smallest_bag_size(&self, guid: u64) -> u32;

    /// The bot's current sell-price multiplier as a percentage (`80..=250`), or `100` when it has
    /// not yet rolled one — a read-only view of the value [`Self::bot_sell_multiplier`] rolls.
    fn bot_sell_multiplier_read(&self, guid: u64) -> u32;

    /// A clickable quest chat link for `quest_id`, or empty when the template is unknown. upstream:
    /// `ChatHelper::formatQuest`.
    fn quest_link(&self, quest_id: u32) -> String;

    /// A chat link for a random trade-goods item (the material a bot suggests grinding), or empty
    /// when none are loaded. upstream: `SuggestWhatToDoAction::grindMaterials`.
    fn bot_random_trade_good_link(&self, seed: u64) -> String;

    /// `(item_link, formatted_price)` for a non-soulbound trade good in the bot's bags to advertise
    /// for sale, or `None` when it carries none. upstream: `SuggestTradeAction::Execute`.
    fn bot_sell_suggestion(&self, guid: u64, seed: u64) -> Option<(String, String)>;

    /// A chat link for a random item in the bot's bags, or empty when it has none. upstream: the
    /// `%random_inventory_item_link` filler in the toxic suggestion builders.
    fn bot_random_item_link(&self, guid: u64, seed: u64) -> String;

    /// Whether the bot is behind `target` — outside the target's frontal 180° arc. upstream:
    /// `Unit::isInBack` (the rogue/melee positioning check).
    fn bot_is_behind_target(&self, guid: u64, target: u64) -> bool;

    /// Whether the bot is at `target`'s flank — the side wedge, within 135° of the target's facing
    /// but outside its frontal 90° cone (tail-swipe avoidance). upstream: `Unit::HasInArc` bands.
    fn bot_is_at_flank_of(&self, guid: u64, target: u64) -> bool;

    /// Whether the bot is *allowed* to attack `target`: the target is alive and not friendly to the
    /// bot (a neutral mob qualifies). upstream: `Unit::CanAttack`.
    fn bot_can_attack(&self, guid: u64, target: u64) -> bool;

    /// Whether `target` is a valid *hostile* attack target for the bot: alive and hostile to the bot
    /// in either reaction direction. upstream: `Unit::IsHostileTo` (+ alive).
    fn bot_is_attackable(&self, guid: u64, target: u64) -> bool;

    /// Whether the unit is crowd-controlled — holds an aura whose spell mechanic neutralises it
    /// (stun/fear/confuse/charm/sleep/polymorph/banish/…). upstream: `Unit::IsCrowdControlled`
    /// (the CC-mechanic mask).
    fn bot_unit_is_cc(&self, guid: u64) -> bool;

    /// Whether the unit is mid-cast on a spell a Kick/Pummel can interrupt — a cast or channel whose
    /// `PreventionType` is `SILENCE`. upstream: `Spell::CanBeInterrupted` (`PreventionType` check).
    fn bot_unit_casting_interruptible(&self, guid: u64) -> bool;

    /// Whether the unit is mid-cast (cast bar or channel) on a *positive* spell — a heal/buff, the
    /// kind an enemy healer casts. Lets a bot single out and interrupt an enemy healer.
    /// upstream: the `IsPositiveSpell(GetCurrentSpell(...))` check in `EnemyHealerTargetValue`.
    fn bot_unit_casting_positive(&self, guid: u64) -> bool;

    /// A unit's model bounding radius (a creature's `bounding_radius`, the default world-object size
    /// otherwise). Lets a melee bot tell when it is standing inside a large mob's model and back out.
    /// upstream: `WorldObject::GetObjectBoundingRadius` (used by `InsideTargetValue`).
    fn bot_unit_bounding_radius(&self, guid: u64) -> f32;

    /// Whether a humanoid/undead corpse lies within 5y of the bot — the prerequisite for a Forsaken
    /// to Cannibalize. upstream: the `nearest corpses` + 5y / creature-type check in
    /// `CannibalizeTrigger`.
    fn bot_cannibalize_corpse_nearby(&self, guid: u64) -> bool;

    /// The first living party member of `guid` within `range` whose bags hold none of `item_ids`
    /// (`0` if none) — e.g. a member without any conjured food/water for the mage to hand one to.
    /// upstream: `PartyMemberWithoutItemValue` (the "party member without food/water" target).
    fn bot_party_member_lacking_item(&self, guid: u64, item_ids: &[u32], range: f32) -> u64;

    /// A unit's creature elite rank (`0` normal, `1` elite, `2` rare-elite, `3` world boss,
    /// `4` rare; `0` for players/unknown). Lets a bot avoid grinding mobs above its weight.
    /// upstream: `CreatureInfo::Rank`.
    fn bot_unit_creature_rank(&self, guid: u64) -> u8;

    /// The live creatures that would join a fight with creature `guid` the moment it is pulled: its
    /// `creature_linking` aggro mates (a slave that aggroes with its master, a master that aggroes
    /// with its slave, and that master's other aggro slaves) and the other members of its spawn
    /// group when the group aggroes together. Empty for a player, an unknown unit or a lone spawn.
    /// A solo bot skips a pull that would bring a pack (design D23). upstream:
    /// `CreatureLinkingHolder::DoCreatureLinkingEvent` (`LINKING_EVENT_AGGRO`) +
    /// `CreatureGroup::TriggerLinkingEvent` (`CREATURE_GROUP_EVENT_AGGRO`).
    fn bot_unit_pack_mates(&self, _guid: u64) -> Vec<u64> {
        Vec::new()
    }

    /// How close (yards, centre to centre) the bot `guid` may come to `unit` before `unit` aggroes
    /// on sight: the creature's level-scaled aggro distance against the bot plus both bounding
    /// radii. `0` for anything that would not aggro on sight (no live creature, a service NPC, not
    /// hostile, detection 0). A solo wild bot keeps out of these rings while it waits, rests or
    /// revives (design D23). upstream: `Unit::GetAttackDistance` as `WorldPosition::getUnitsAggro`
    /// reads it.
    fn bot_unit_aggro_reach(&self, guid: u64, unit: u64) -> f32;

    /// The live creatures standing within `radius` (ground yards) of `(x, y, z)` that would aggro
    /// the bot on sight (`bot_unit_aggro_reach > 0`), read off the map — no line-of-sight filter and
    /// no bot-centred range, so a camp's far side or a mine's inside counts. upstream:
    /// `WorldPosition::getUnitsAggro`.
    fn bot_aggro_units_near(&self, guid: u64, x: f32, y: f32, z: f32, radius: f32) -> Vec<u64>;

    /// Whether the bot stands fully submerged in water or ocean — its breath running out, drowning
    /// once it is. upstream: `TerrainInfo::IsUnderWater`.
    fn bot_under_water(&self, guid: u64) -> bool;

    /// A walkable point within `radius` of `(x, y, z)`, nearest the bot, that no hostile creature's
    /// aggro reach plus `margin` covers — the bot's own spot when that is already clear; `None` when
    /// no sampled point is clear. upstream: `FleeManager` as `FindCorpseAction` uses it to revive
    /// "some where safe".
    fn bot_safe_spot_near(
        &self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        margin: f32,
    ) -> Option<(f32, f32, f32)>;

    /// If the bot stands next to an innkeeper and its current home bind is far away (another zone,
    /// or over 500y off), rebind the hearthstone here so it recalls near where it operates; returns
    /// whether it rebound. upstream: `RpgHomeBindTrigger` → `SetHomeAction`/`RpgHomeBindAction`.
    fn bot_rebind_home_at_inn(&mut self, guid: u64) -> bool;

    /// If the bot is standing in a (non-teleport) DBC area-trigger volume it just entered, fire that
    /// trigger — earning exploration credit and tavern rest as a real player crossing it would.
    /// Returns whether a trigger fired this call. Teleport portals are skipped (deliberate travel /
    /// bot-instancing, Phase-G/H). upstream: `AreaTriggerAction` (the server-side stand-in for the
    /// client's `CMSG_AREATRIGGER`).
    fn bot_activate_area_trigger_here(&mut self, guid: u64) -> bool;

    /// If the grouped bot spots a nearby gathering node its own profession can work (herbalism /
    /// mining, within sight but not yet adjacent), ping the party minimap at it and say a heads-up.
    /// Returns whether it called one out. A no-op when soloing or with no workable node in sight.
    /// upstream: `RevealGatheringItemAction`.
    fn bot_reveal_gathering_node(&mut self, guid: u64) -> bool;

    /// Untick the at-war flag on factions the bot is needlessly flagged at-war with (visible,
    /// not hidden/forced, at-war, and not Hated), so neutral/unfriendly factions' guards stop
    /// treating it as an enemy. Returns whether it cleared any. upstream: `AtWarTrigger` →
    /// `NoWarStrategy` → `FactionAction`.
    fn bot_clear_unneeded_at_war(&mut self, guid: u64) -> bool;

    /// Starts (or keeps) the bot's ranged auto-repeat against `target` — Auto Shot for a
    /// bow/gun/crossbow, wand Shoot for a wand. Idempotent: a no-op returning `true` when already
    /// shooting that target, so a per-tick caller never resets the shot timer. Returns `false` with
    /// no equipped ranged weapon (a thrown weapon has no auto-repeat). upstream:
    /// `Spell::SetCurrentCastedSpell(CURRENT_AUTOREPEAT_SPELL)`.
    fn bot_auto_shoot(&mut self, guid: u64, target: u64) -> bool;

    /// Whether the bot's shared potion cooldown (spell category 4) has expired. upstream:
    /// `Player::HasSpellCategoryCooldown` for the combat-potion category.
    fn bot_potion_cooldown_ready(&self, guid: u64) -> bool;

    /// Quaffs the strongest off-cooldown healing potion (`want_mana == false`) or mana potion
    /// (`want_mana == true`) the bot is carrying, returning whether one was drunk. Respects the
    /// shared potion cooldown. upstream: the bots' emergency-potion action.
    fn bot_use_emergency_potion(&mut self, guid: u64, want_mana: bool) -> bool;

    /// The bot's reputation rank with `faction` on the 0-hated…7-exalted scale. upstream:
    /// `Player::GetReputationRank`.
    fn bot_reputation_rank(&self, guid: u64, faction: u32) -> u8;

    /// The bot's active pet's happiness band as `1` unhappy / `2` content / `3` happy. A pet with
    /// no happiness meter (a warlock minion) or no pet reads as `3`. upstream: `Pet::GetHappiness`.
    fn bot_pet_happiness(&self, guid: u64) -> u8;

    /// Directly applies `spell`'s aura to the bot (the world-buff injection path, not a cast).
    /// Returns `true`. upstream: `Unit::AddAura`.
    fn bot_add_aura(&mut self, guid: u64, spell: u32) -> bool;

    /// Removes `spell`'s aura from the bot (e.g. cancelling Feign Death). upstream:
    /// `Unit::RemoveAurasDueToSpell`.
    fn bot_remove_aura(&mut self, guid: u64, spell: u32);

    /// Turns the bot to face `angle` (radians), updating its server-side orientation so its own
    /// facing-gated casts/swings pass. Like the creature path, no live turn spline is sent — an
    /// already-watching client keeps the last facing until the next object create. upstream:
    /// `Unit::SetFacingTo`.
    fn bot_set_facing(&mut self, guid: u64, angle: f32);

    /// Unlearns `spell` from the bot (the RTSC reset path). upstream: `Player::removeSpell`.
    fn bot_unlearn_spell(&mut self, guid: u64, spell: u32);

    /// Live creatures within `range` of the bot whose npc-flags intersect `flags`, nearest first.
    /// upstream: the bots' `FindNearbyNpcs` / `GetCreatureListWithEntryInGrid` flag scan.
    fn bot_npcs_near_with_flag(&self, guid: u64, range: f32, flags: u32) -> Vec<u64>;

    /// The bot's learned skills as `(skill_id, value, max)` triples. upstream: `Player`'s skill
    /// fields.
    fn bot_skills(&self, guid: u64) -> Vec<(u32, u32, u32)>;

    /// The bot's reputations as `(faction_id, raw_value, rank)` triples, the rank on the 0..7
    /// scale. upstream: `Player::m_factions` + `GetReputationRank`.
    fn bot_reputations(&self, guid: u64) -> Vec<(u32, i32, u8)>;

    /// An item template's `(name, quality)` by entry, or `None` when the entry is unknown.
    /// upstream: `ObjectMgr::GetItemPrototype`.
    fn bot_item_info(&self, entry: u32) -> Option<(String, u8)>;

    /// The item-template entry whose name matches `name` (case-insensitive, exact), `0` if none.
    /// upstream: the bots' `FindItemByName` name lookup.
    fn bot_resolve_item_by_name(&self, name: &str) -> u32;

    /// The bot's items in a section — `0` carried inventory / `1` equipped / `2` bank — as flat
    /// rows, with `name`/`quality` joined from `item_template`. upstream: `Player`'s item slots.
    fn bot_items_in_section(&self, guid: u64, section: u8) -> Vec<BotItemRow>;

    /// The bot's inventory change-counter `(version, last-received-entry)`, `(0, 0)` when it has
    /// never received an item. The host reads it each tick and turns a change in `version` into a
    /// one-shot item-received event — the event-driven equip trigger that replaced the bag-scan
    /// poll. See `docs/design/bot-event-driven-brain.md` §8 Round 1.
    fn bot_inventory_version(&self, guid: u64) -> (u64, u32);

    /// A spell's name by id, or the empty string when the id is unknown. upstream:
    /// `SpellMgr::GetSpellName`.
    fn bot_spell_name(&self, spell: u32) -> String;

    /// The spell id whose name matches `name` (case-insensitive, exact), `0` if none. upstream:
    /// the bots' spell name lookup.
    fn bot_resolve_spell_by_name(&self, name: &str) -> u32;

    /// The items attached to the bot's mail, each paired with its 1-based inbox position (the index
    /// the take-by-index command uses). upstream: `Mail::items`.
    fn bot_mail_items(&self, guid: u64) -> Vec<(u32, BotItemRow)>;

    /// The `ITEM_SUBCLASS_WEAPON_*` of the weapon in `slot` — `0` mainhand / `1` offhand /
    /// `2` ranged — or `u32::MAX` when the slot is empty or holds a non-weapon. upstream:
    /// `Player::GetWeaponForAttack` + `ItemPrototype.SubClass`.
    fn bot_equipped_weapon_subclass(&self, guid: u64, slot: u8) -> u32;

    /// Bitmask of the bot's live totem slots — bit 0 fire, 1 earth, 2 water, 3 air, matching the
    /// `TOTEM_SLOT_*` ordering. upstream: `Player::GetTotem` per slot.
    fn bot_active_totem_mask(&self, guid: u64) -> u8;

    /// A summary of the bot's mailbox as `(total_mails, mails_with_money, mails_with_items,
    /// total_money)`. upstream: the bots' inbox scan.
    fn bot_mail_summary(&self, guid: u64) -> (u32, u32, u32, u32);

    /// The entry of the highest-tier food (`category == 11`) or drink (`category == 59`) in the
    /// bot's bags — the on-use consumable whose spell category matches — or `0` when none.
    /// upstream: the bots' `FindFoodDrink` bag scan.
    fn bot_find_food_drink(&self, guid: u64, category: u32) -> u32;

    /// The nearest living trainer of the bot's class within `range`, if any. upstream: greenbots
    /// `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonTrainNearby]`
    fn bot_class_trainer_near(&self, guid: u64, range: f32) -> Option<u64>;

    /// Whether the bot's last death was to a player. upstream: greenbots
    /// `playerbot/silvermoon/SilvermoonMgr.cpp` (the `killer_is_player` death row)
    fn bot_died_to_player(&self, guid: u64) -> bool;

    /// How many food (`category == 11`) or drink (`category == 59`) items the bot carries.
    /// upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonSupplies]`
    fn bot_food_drink_count(&self, guid: u64, category: u32) -> u32;

    /// The food or drink `vendor` sells that suits the bot, as `(item, buy_count, buy_price)`, or
    /// `None`. upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonBuySupplies]`
    fn bot_vendor_food_drink(
        &self,
        guid: u64,
        vendor: u64,
        category: u32,
    ) -> Option<(u32, u32, u32)>;

    /// Dead creatures within `range` of the bot that still carry loot, nearest first. upstream: the
    /// bots' lootable-corpse scan (`UNIT_DYNFLAG_LOOTABLE`).
    fn bot_lootable_corpses_near(&self, guid: u64, range: f32) -> Vec<u64>;

    /// Herbalism/mining gather nodes within `range` of the bot, nearest first — `CHEST` objects
    /// whose lock is opened by a herbalism or mining skill check. upstream: the bots'
    /// gather-node scan.
    fn bot_gatherables_near(&self, guid: u64, range: f32) -> Vec<u64>;

    /// Skinnable corpses within `range` of the bot, nearest first — dead creatures flagged
    /// `UNIT_FLAG_SKINNABLE` with skinning loot whose required (level-based) skill the bot's
    /// skinning / herbalism / mining value already clears. upstream: `Creature::GetRequiredLootSkill`.
    fn bot_skinnables_near(&self, guid: u64, range: f32) -> Vec<u64>;

    /// Drive one tick of skinning corpse `corpse`: `0` can't skin it, `1` in progress (an animated
    /// cast is running — high-resolution), `2` skinned (loot taken, skill checked, hide taken). Low-
    /// resolution (no human watching) resolves instantly with no cast. Analogue of
    /// [`Self::bot_gather_node`] for corpse skinning (which is grind-driven — the bot skins its kills).
    fn bot_skin_corpse(&mut self, guid: u64, corpse: u64) -> u32;

    /// Mounts the bot by using a mount item from its bags (the on-use applies `SPELL_AURA_MOUNTED`,
    /// whose side-effect sets the model + speed). Returns `true` if already mounted or a mount was
    /// used, `false` when the bot carries no mount or the use is refused. upstream: `Player::Mount`.
    fn bot_mount_up(&mut self, guid: u64) -> bool;

    /// Dismounts the bot by removing its `SPELL_AURA_MOUNTED` aura (whose removal clears the model +
    /// speed). Returns whether the bot was mounted. upstream: `Player::Unmount`.
    fn bot_dismount(&mut self, guid: u64) -> bool;

    /// Whether the bot stands inside an indoor WMO group (the nav indoor query at its position).
    /// `&mut self` because the query lazily loads the terrain tile. upstream: `TerrainInfo::IsOutdoors`.
    fn bot_is_indoor(&mut self, guid: u64) -> bool;

    /// The escort creature currently escorting the bot (the one whose `m_playerGuid` is the bot),
    /// or `0` when none. upstream: `npc_escortAI::GetPlayerForEscort` (reversed).
    fn bot_active_escort_npc(&self, guid: u64) -> u64;

    /// The raw guid of the online player named `name` (case-insensitive), resolved against the
    /// cross-map whisper directory, or `0` if none is online. upstream:
    /// `ObjectAccessor::FindPlayerByName`.
    fn bot_resolve_player_by_name(&self, name: &str) -> u64;

    /// The raw guid bearing raid-target icon `icon` (0..=7) in the bot's group, or `0` if unset.
    /// upstream: `Group::GetTargetIcon`.
    fn bot_unit_with_raid_icon(&self, guid: u64, icon: u8) -> u64;

    /// Resurrects the dead bot at a spirit healer it stands next to (with resurrection sickness),
    /// returning whether one was in range. upstream: `WorldSession::HandleSpiritHealerActivateOpcode`.
    fn bot_use_spirit_healer(&mut self, guid: u64) -> bool;

    /// Queues the bot for LFG at a meeting stone it stands next to, returning whether one was in
    /// range and the bot's level inside the stone's band. upstream:
    /// `WorldSession::HandleMeetingStoneJoinOpcode` (the band is the
    /// `LFGQueue::GetDungeonsForPlayer` filter the bot's join reads its stones through).
    fn bot_use_meeting_stone(&mut self, guid: u64) -> bool;

    /// Queues the bot for the meeting-stone dungeon `area_id` from wherever it stands — the bots'
    /// remote join, no walk to the stone. Returns whether the request went out (the bot is on this
    /// map). upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp
    /// `LfgJoinAction::JoinLFG` → `sLFGMgr.AddToQueue(bot, stoneInfo.area)`.
    fn bot_lfg_join(&mut self, guid: u64, area_id: u32) -> bool;

    /// Takes the bot out of the meeting-stone queue. upstream: `LfgLeaveAction::Execute` →
    /// `LFGQueue::RemovePlayerFromQueue(bot, PLAYER_CLIENT_LEAVE)`.
    fn bot_lfg_leave(&mut self, guid: u64) -> bool;

    /// Has `leader` invite the bot into `leader`'s party (forming one when `leader` has none; turning
    /// it into a raid first when `convert_to_raid`) and the bot accept it — the requester-side invite of a bot answering `lfg` / `join`. Returns whether
    /// the bot is on this map. upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/
    /// InviteToGroupAction.cpp `InviteToGroupAction::Invite(requester, bot)`
    /// (`inviter->GetSession()->HandleGroupInviteOpcode`) + `AcceptInvitationAction`.
    fn bot_join_group_of(&mut self, guid: u64, leader: u64, convert_to_raid: bool) -> bool;

    /// Asks the population manager to log in a bot that fills `need` for a human whose group no
    /// online bot could fill (design D26 "spawn on demand"). Returns whether the request went out
    /// (playerbots are wired).
    fn bot_request_group_need(&mut self, need: GroupNeed) -> bool;

    /// Selects `summonee` and uses the meeting stone the bot stands at, starting the stone's summon
    /// (an untriggered cast of 23598 aimed at the bot, whose summonee is read off the bot's
    /// selection when the portal opens). Returns whether a stone was in reach; whether the cast
    /// took is read back next tick off the bot's casting state. upstream:
    /// classic/src/game/Entities/GameObject.cpp `GameObject::Use` (`GAMEOBJECT_TYPE_MEETINGSTONE`).
    fn bot_meeting_stone_summon(&mut self, guid: u64, summonee: u64) -> bool;

    /// Casts the bot's known fishing spell to put a bobber out (no-op `true` if one is already out),
    /// or `false` when the bot knows no fishing cast. upstream: the Fishing spell cast.
    fn bot_start_fishing(&mut self, guid: u64) -> bool;

    /// Drives the bot's fishing: `2` reeled a bite this tick (the caller recasts), `1` a bobber is
    /// out waiting, `0` not fishing. upstream: the `GAMEOBJECT_TYPE_FISHINGNODE` use.
    fn bot_update_fishing(&mut self, guid: u64) -> u32;

    /// Returns `true` when the bot has a discovered flight-path route from its nearest taxi node
    /// to a different taxi node closer to `(dest_map, x, y, z)`.
    fn bot_has_taxi_route_to(&self, guid: u64, dest_map: u32, x: f32, y: f32, z: f32) -> bool;

    /// Drive a bot across a capital-city elevator (Undercity Undervators / Thunder Bluff Mesa
    /// Elevators) toward `(x, y, z)` on this map. Returns `(state, landing)`: `0` = not needed,
    /// `1` = disembarked on target floor, `2` = riding elevator, `3` = waiting at landing for lift,
    /// `4` = walk to `Some(landing)` first.
    fn bot_city_elevator_travel(
        &mut self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
    ) -> (u8, Option<(f32, f32, f32)>);

    /// Boards the bot on a taxi flight toward `(dest_map, x, y, z)`: needs a flight master in reach,
    /// and routes the cheapest chain of nodes the bot has discovered. Returns whether a flight
    /// started. upstream: `Player::ActivateTaxiPathTo`.
    fn bot_take_taxi_toward(&mut self, guid: u64, dest_map: u32, x: f32, y: f32, z: f32) -> bool;

    /// Request the CORE travel executor to route the bot to `(map, x, y, z)`. Movement to a point /
    /// to a master is core, not a behaviour-tree decision: this only *sets the destination*; the
    /// executor plans the route once and drives it leg-by-leg each map tick (walk / taxi / boat). A
    /// repeat call with the same target keeps the running plan (it never re-decides mid-crossing).
    /// Only the `follow`/`come` leaves (human-mastered followers) call this.
    fn bot_set_travel_target(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32);

    /// Drop the bot's active core travel job — the `follow`/`come` leaf clears it once the master is
    /// close enough to resume plain formation follow. A no-op when there is no job.
    fn bot_clear_travel_target(&mut self, guid: u64);

    /// Whether the bot currently has an active core travel job. Lets the `follow` leaf clear a stale
    /// job only when one exists, instead of issuing a clear every tick.
    fn bot_travel_active(&self, guid: u64) -> bool;

    /// Whether the core travel executor could actually route this bot to `dest_map` — its own map, or
    /// a map a transport crossing reaches. An instance is NOT routable (a dungeon copy has no boat);
    /// following a master in there is the entrance area-trigger's job. The `follow` leaf checks this
    /// before setting a target so it never asks for a route to coordinates on an unreachable map.
    fn bot_travel_route_exists(&self, guid: u64, dest_map: u32) -> bool;

    /// The remaining waypoints of `guid`'s in-flight movement spline, starting at its live spline
    /// position — what the unit is walking right now. Empty when no leg is in flight (or the leg is
    /// cyclic, which has no remainder). Read-only, for the inspection overlay (design D32).
    /// `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    fn unit_move_path(&self, _guid: u64) -> Vec<(f32, f32, f32)> {
        Vec::new()
    }

    /// The bot's active core travel route (see [`BotTravelRoute`]), or `None` when it has no travel
    /// job. Read-only, for the inspection overlay (design D32). `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    fn bot_travel_route(&self, _guid: u64) -> Option<BotTravelRoute> {
        None
    }

    /// Accepts the bot's pending battleground invitation (ports it into the instance), returning
    /// whether one was waiting. upstream: `WorldSession::HandleBattlefieldPortOpcode`.
    fn bot_accept_bg_invite(&mut self, guid: u64) -> bool;

    /// The nearest battleground objective gameobject (WSG flag / AB or AV node banner) within
    /// `range`, as `(go_guid, x, y, z)`, or `None`. upstream: the bots' nearest-objective scan.
    fn bot_nearest_bg_objective(&self, guid: u64, range: f32) -> Option<(u64, f32, f32, f32)>;

    /// When bot `guid` is carrying the enemy base flag in Warsong Gulch, its own team's flag-stand
    /// position `(x, y, z)` — where it must bring the flag to score (the capture area-trigger sits
    /// there, fired by the bot's own `ActivateAreaTrigger` upkeep). `None` when not in WSG or not
    /// carrying. upstream: `FlagCarrierValue` + the `WS_FLAG_POS_*` home a carrier runs to.
    fn bot_wsg_carry_home(&self, guid: u64) -> Option<(f32, f32, f32)>;

    /// The AB/AV nodes `guid`'s team and `role` should contest or defend, as `(node index, x, y, z)`
    /// banner positions: a defender (`role < 5`) goes for neutral / friendly / under-assault nodes, an
    /// attacker for neutral / under-assault / enemy-held nodes. Empty outside a node BG. The caller
    /// applies the sticky-objective pick. upstream: the AB/AV arms of `BGTactics::selectObjective`.
    fn bot_bg_valid_nodes(&self, guid: u64, role: u8) -> Vec<(u32, f32, f32, f32)>;

    /// In Warsong Gulch, the position of the flag carrier `guid` should move to: a `supporter` escorts
    /// its own team's carrier (or hunts the enemy carrier if our flag is taken); others hunt the enemy
    /// carrier. `None` when not in WSG, the bot is itself carrying, or there's no carrier to escort or
    /// hunt. upstream: the WSG `selectObjective` supporter/non-supporter flag-carrier branches.
    fn bot_wsg_flag_carrier_target(&self, guid: u64, supporter: bool) -> Option<(f32, f32, f32)>;

    /// `guid`'s highest-priority Alterac Valley endgame objective position (`role` = bg role): rush
    /// the enemy general once its defensive towers/keep are no longer enemy-controlled, rally on /
    /// attack the enemy captain (non-supporters), or contest a nearby Snowfall graveyard
    /// (supporters). `None` off AV or with no endgame objective, so the caller falls through to the
    /// node rotation. upstream: `BGTactics::SelectAvObjective{Alliance,Horde}`.
    fn bot_av_endgame_target(&self, guid: u64, role: u8) -> Option<(f32, f32, f32)>;

    /// Buys, from a nearby vendor, the still-needed objective items of the bot's active quests that
    /// the vendor stocks. Returns whether anything was bought. upstream: the bots' quest-item buy.
    fn bot_buy_quest_items(&mut self, guid: u64) -> bool;

    /// Accepts the bot's outstanding summon offer (a warlock ritual port), teleporting it to the
    /// summon point. Returns whether one was accepted. upstream: `Player::SummonIfPossible`.
    fn bot_accept_summon(&mut self, guid: u64) -> bool;

    /// The summoner of the bot's outstanding summon offer and whether they are a GM, or `None` with
    /// no offer pending — so the bot accepts only a summon it should (its master, its group leader
    /// or a GM). upstream: the summoner guid of `SMSG_SUMMON_REQUEST`.
    fn bot_pending_summoner(&self, guid: u64) -> Option<(u64, bool)>;

    /// Relays an in-place jump for the bot to nearby observers. upstream: the `MSG_MOVE_JUMP` relay.
    fn bot_jump(&mut self, guid: u64) -> bool;

    /// Relays the bot's mount special animation to nearby observers (`SMSG_MOUNTSPECIAL_ANIM`).
    /// upstream: `WorldSession::HandleMountSpecialAnimOpcode`.
    fn bot_mount_special_anim(&mut self, guid: u64) -> bool;

    /// Summons a temporary marker creature `entry` at `(x, y, z, o)` on the bot's map for
    /// `despawn_ms`. `scale` is not applied (template-fixed). upstream: `Map::SummonCreature`.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the World marker-summon signature"
    )]
    fn bot_summon_marker_creature(
        &mut self,
        guid: u64,
        entry: u32,
        x: f32,
        y: f32,
        z: f32,
        o: f32,
        despawn_ms: u32,
        scale: f32,
    );

    /// Equips every carried item that beats the bot's worn item in its slot, restricted to items
    /// the bot may actually use (class/race/level/proficiency). Ordering is the lexicographic tuple
    /// `(stat_weight, quality, item level)` — empty slots score `(0, 0, 0)`. `scores` is the
    /// host-computed spec-aware stat weight per item entry (BiS-first, see
    /// `playerbot::itempool::bis`); an entry absent from `scores` gets weight `0` and orders purely
    /// by `(quality, item level)`, the pre-spec behaviour. Strict `>` per slot keeps gear monotonic
    /// upgrade-only (never downgrades). Returns the number equipped. upstream: the bots' incremental
    /// auto-equip, with `RandomItemMgr::CalculateStatWeight` scoring supplied by the host.
    fn bot_auto_equip_upgrades(&mut self, guid: u64, scores: Vec<(u32, u64)>) -> u32;

    /// Equips the bot's largest spare backpack bags into its empty equipped-bag slots, biggest
    /// first. Returns whether any bag was equipped. upstream: the bots' bag-upgrade routine.
    fn bot_equip_better_bags(&mut self, guid: u64) -> bool;

    /// The entry of a carried non-restorative potion/elixir matching `category` — `0` buff
    /// (stat/damage) or `1` utility (swiftness/free-action/invulnerability) — classified by the
    /// on-use aura, or `0` when none. Heal/mana potions are excluded. upstream: the bots'
    /// `FindPotion`.
    fn bot_find_potion_in_bags(&self, guid: u64, category: u8) -> u32;

    /// The buff consumables the bot carries and could use now, as `(kind, entry)` sorted by kind:
    /// `0` elixir, `1` flask, `2` scroll, `3` food, `4` weapon enchant. upstream: `BuffAction`.
    fn bot_buff_items(&self, guid: u64) -> Vec<(u8, u32)>;

    /// The lootable objects within `range` the bot could open now, nearest first, as `(guid,
    /// entry, name, distance)`. upstream: `SurveyAction`.
    fn bot_collectables_near(&self, guid: u64, range: f32) -> Vec<(u64, u32, String, f32)>;

    /// How many group loot rolls are awaiting the bot's vote. upstream: `Group::CountRollVote`.
    fn bot_pending_roll_count(&self, guid: u64) -> u32;

    /// Every group loot roll awaiting the bot's vote, as `(corpse guid, slot, item id)` — so the AI
    /// can classify each item and vote per roll. upstream: the `LootRollMap` × `GetRollItem` walk in
    /// `RollAction::Execute`.
    fn bot_pending_roll_items(&self, guid: u64) -> Vec<(u64, u8, u32)>;

    /// Cast `vote` (1 need / 2 greed / 0 pass) on the single loot roll `(corpse, slot)`. upstream:
    /// `RollAction::RollOnItemInSlot`.
    fn bot_vote_loot_roll(&mut self, guid: u64, corpse: u64, slot: u8, vote: u8) -> bool;

    /// Casts `vote` (1 need / 2 greed / 0 pass) on every loot roll awaiting the bot's vote,
    /// returning whether any were pending. upstream: `Group::CountTheRoll` via `PlayerVote`.
    fn bot_cast_loot_roll(&mut self, guid: u64, vote: u8) -> bool;

    /// Auto-votes on every loot roll awaiting the bot: need a usable gear upgrade, greed anything
    /// uncommon-or-better, pass the rest. Returns whether any were pending. upstream: the bots'
    /// loot-roll value decision.
    fn bot_auto_loot_roll(&mut self, guid: u64) -> bool;

    // --- Quests (Phase D action surface; factory quest setup is the bot_*_quest* group) ---

    /// Turn in completed quest `quest_id` at creature `npc`. Returns whether the bot held it as
    /// complete (turnable). upstream: `CMSG_QUESTGIVER_COMPLETE_QUEST`.
    fn bot_turn_in_quest(&mut self, guid: u64, npc: u64, quest_id: u32) -> bool;

    /// Whether creature `npc` offers a quest the bot can currently take. upstream: the questgiver
    /// `creature_questrelation` (start) scan filtered by `Player::CanTakeQuest`.
    fn bot_npc_has_available_quest(&self, guid: u64, npc: u64) -> bool;

    /// Accept the first quest creature `npc` offers that the bot can take. Returns whether one was
    /// accepted. upstream: `CMSG_QUESTGIVER_ACCEPT_QUEST`.
    fn bot_quest_accept_from(&mut self, guid: u64, npc: u64) -> bool;

    /// Accept every quest creature `npc` offers that the bot can take. Returns whether any was.
    fn bot_accept_all_quests(&mut self, guid: u64, npc: u64) -> bool;

    /// Whether creature `npc` accepts turn-in of `quest_id` and the bot has it complete. upstream:
    /// the `creature_involvedrelation` (end) check + the quest's complete status.
    fn bot_npc_can_turn_in_quest(&self, guid: u64, npc: u64, quest_id: u32) -> bool;

    /// Open gossip with the nearest creature within `range` that has a takeable quest. Returns
    /// whether one was found. upstream: the bot "find a questgiver" routine.
    fn bot_talk_to_nearby_quest_npc(&mut self, guid: u64, range: f32) -> bool;

    /// The nearest quest-starting gameobject (a quest container/object) within `range` as
    /// `(guid, x, y, z)`, or `None`. upstream: the `gameobject_questrelation` start scan.
    fn bot_nearest_quest_container(&self, guid: u64, range: f32) -> Option<(u64, f32, f32, f32)>;

    /// Abandon quest `quest_id` from the bot's log. Returns whether it was held. upstream:
    /// `CMSG_QUESTLOG_REMOVE_QUEST`.
    fn bot_quest_abandon(&mut self, guid: u64, quest_id: u32) -> bool;

    /// Whether quest `quest_id` is grey (trivially low-level) for the bot. upstream: the quest
    /// grey-level (trivial) threshold.
    fn bot_quest_is_grey(&self, guid: u64, quest_id: u32) -> bool;

    /// Whether the bot is PvP-flagged (in a PvP-enforced area, the flag timer is running, or PvP was
    /// toggled on). upstream: `Player::IsPvP`.
    fn bot_is_pvp_flagged(&self, guid: u64) -> bool;

    /// The bot's current experience points (`PLAYER_XP`). Drives the death-count progress reset.
    /// upstream: `Player::GetUInt32Value(PLAYER_XP)`.
    fn bot_xp(&self, guid: u64) -> u32;

    /// The bot's lifetime honorable-kill count. Drives the death-count honor decrement. upstream:
    /// `Player::GetHonorMgr().GetLifetimeKills` (the vanilla lifetime honorable-kills field).
    fn bot_honorable_kills(&self, guid: u64) -> u32;

    /// Leave the bot's guild, routed through the cross-map `GuildRegistry`. Returns whether the
    /// request was sent. upstream: `CMSG_GUILD_LEAVE`.
    fn bot_guild_leave(&mut self, guid: u64) -> bool;

    /// The member count of the guild the bot has a pending invite to, or `None` when it has no
    /// pending invite. Drives the bot's accept/decline decision. upstream: the `GetGuildIdInvited`
    /// + `Guild::GetMemberSize` reads in `GuildAcceptAction`.
    fn bot_pending_guild_invite(&self, guid: u64) -> Option<u32>;

    /// Accept the bot's pending guild invite, routed through the cross-map `GuildRegistry`. Returns
    /// whether the request was sent. upstream: `GuildAcceptAction` (`CMSG_GUILD_ACCEPT`).
    fn bot_accept_guild_invite(&mut self, guid: u64) -> bool;

    /// Invite player `name` to the bot's guild, routed through the cross-map `GuildRegistry` (which
    /// re-validates rights + the target's eligibility). Returns whether the request was sent.
    ///
    /// `false` means "suppressed, try the next candidate": `name` is not on this map, or the target
    /// is still owed quiet from an earlier offer or a decline. The caller must move on rather than
    /// treat the first candidate as terminal — which is upstream's control flow, and the reason the
    /// scan filter alone is not enough (the parallel decide phase reads a snapshot, so two bots can
    /// both pick the same un-asked target in one batch).
    ///
    /// upstream: `GuildInviteAction` (`CMSG_GUILD_INVITE`).
    fn bot_guild_invite(&mut self, guid: u64, name: &str) -> bool;

    /// Promote guild member `name`, routed through the cross-map `GuildRegistry` (which re-validates
    /// the bot's rights and the rank ordering). Returns whether the request was sent. upstream:
    /// `CMSG_GUILD_PROMOTE`.
    fn bot_guild_promote(&mut self, guid: u64, name: &str) -> bool;

    /// Demote guild member `name`, routed through the cross-map `GuildRegistry` (which re-validates
    /// the bot's rights and the rank ordering). Returns whether the request was sent. upstream:
    /// `CMSG_GUILD_DEMOTE`.
    fn bot_guild_demote(&mut self, guid: u64, name: &str) -> bool;

    /// Kick guild member `name`, routed through the cross-map `GuildRegistry` (which re-validates
    /// the bot's `REMOVE` right, that the target is a member, and that it is neither the bot nor the
    /// guild master). Returns whether the request was sent. upstream: `CMSG_GUILD_REMOVE`
    /// (`Guild::DelMember`).
    fn bot_guild_remove(&mut self, guid: u64, name: &str) -> bool;

    /// Transfer guild leadership to member `name`, routed through the cross-map `GuildRegistry`
    /// (which re-validates that the bot is the current leader and that the target is a member, then
    /// swaps their ranks). Returns whether the request was sent. upstream: `CMSG_GUILD_LEADER`
    /// (`Guild::SetLeader`).
    fn bot_guild_set_leader(&mut self, guid: u64, name: &str) -> bool;

    // --- Battleground (Phase D action surface) ---

    /// Whether the bot is in a battleground (its map is a BG map). upstream: `Player::InBattleGround`.
    fn bot_in_battleground(&self) -> bool;

    /// The max stack size of `item_id` from its template (`1` if unknown). upstream:
    /// `ItemPrototype::GetMaxStackSize`.
    fn bot_item_max_stack(&self, item_id: u32) -> u32;

    /// Add `count` of `item_id` to the bot's bags synchronously, returning the count placed (`0` on
    /// failure / full bags). upstream: `Player::StoreNewItemInInventorySlot`.
    fn bot_add_item_to_bags(&mut self, guid: u64, item_id: u32, count: u32) -> u32;

    /// The weapon subclass of the bot's equipped ranged item (slot 17), or `u32::MAX` when none is
    /// equipped. upstream: the `INVTYPE_RANGED` slot item's `ItemPrototype::SubClass`.
    fn bot_equipped_ranged_subclass(&self, guid: u64) -> u32;

    /// Whether the bot's equipped ranged weapon is broken (durability 0): it cannot fire.
    /// upstream: `Item::IsBroken`.
    fn bot_ranged_weapon_broken(&self, guid: u64) -> bool;

    /// The item ids in the bot's four equipped bag slots (empty slots skipped). The item brain
    /// filters these to quivers/ammo pouches for the hunter-quiver upgrade check. upstream:
    /// `Player::GetItemByPos(INVENTORY_SLOT_BAG_0, bag)` over the bag slots / `GetEquippedQuivers`.
    fn bot_equipped_bag_item_ids(&self, guid: u64) -> Vec<u32>;

    /// The bot's currently-selected ammo item id (`0` = none). upstream: `PLAYER_AMMO_ID`.
    fn bot_current_ammo_id(&self, guid: u64) -> u32;

    /// Set the bot's selected ammo item id (`0` clears it). upstream: `Player::SetAmmo`.
    fn bot_set_ammo(&mut self, guid: u64, item_id: u32);

    /// A random level-appropriate potion/flask whose on-use spell has `effect` (`10` heal /
    /// `30` energize), or `0` if none. upstream: `RandomItemMgr::GetRandomPotion` /
    /// `BuildPotionCache`.
    fn bot_pick_potion(&self, level: u32, effect: u32) -> u32;

    /// A random level-appropriate food/drink consumable whose first spell `category` matches
    /// (`11` food / `59` drink), or `0` if none. upstream: `RandomItemMgr::GetRandomFood` /
    /// `BuildFoodCache`.
    fn bot_pick_food(&self, level: u32, category: u32) -> u32;

    /// The highest-required-level normal-quality ammo at or below the bot's level bucket for the
    /// factory's `ammo_subclass` marker (`2` arrow / `3` bullet → projectile; `4` → thrown weapon);
    /// `0` if none. upstream: `RandomItemMgr::GetAmmo` / `BuildAmmoCache`.
    fn bot_pick_ammo(&self, level: u32, ammo_subclass: u32) -> u32;

    /// A random level-appropriate no-bind trade good (`itemlevel >= build level`), or `0` if none.
    /// upstream: `RandomItemMgr::GetRandomTrade` / `BuildTradeCache`.
    fn bot_pick_trade(&self, level: u32) -> u32;

    /// The quality of item template `item_id` (`0` grey … `5` legendary; `0` if unknown). upstream:
    /// `ItemPrototype::Quality`.
    fn bot_item_prototype_quality(&self, item_id: u32) -> u32;

    /// A spell's `SpellEntry` fields for the bot factory (`None` if the spell is unknown). upstream:
    /// `sSpellTemplate.LookupEntry`.
    fn bot_spell_info(&self, spell_id: u32) -> Option<SpellInfo>;

    /// The bot's current value in skill `skill_id` (`0` if not known). upstream:
    /// `Player::GetSkillValue`.
    fn bot_get_skill_value(&self, guid: u64, skill_id: u32) -> u32;

    /// Set (or learn) skill `skill_id` to `value`/`max` on the bot. upstream: `Player::SetSkill`.
    fn bot_set_skill(&mut self, guid: u64, skill_id: u32, value: u32, max: u32);

    /// Remove skill `skill_id` from the bot. upstream: `Player::SetSkill(id, 0, 0)`.
    fn bot_clear_skill(&mut self, guid: u64, skill_id: u32);

    /// Raise the bot's level-capped skills (weapon/defense) to its level. upstream:
    /// `Player::UpdateSkillsForLevel`.
    fn bot_update_skills_for_level(&mut self, guid: u64);

    /// Teach the bot `spell_id` (idempotent; back-fills lower ranks). upstream: `Player::learnSpell`.
    fn bot_learn_spell(&mut self, guid: u64, spell_id: u32);

    /// Teach the bot its race/class starter spells (`playercreateinfo_spell`). upstream:
    /// `Player::learnDefaultSpells`.
    fn bot_learn_default_spells(&mut self, guid: u64);

    /// Teach the bot only its class quests' reward spells (Defensive Stance, the first totems, the
    /// hunter's pet kit, ...), not the trainer spells it must pay for. upstream: the quest half of
    /// `PlayerbotFactory::InitAvailableSpells`
    fn bot_learn_class_quest_spells(&mut self, guid: u64);

    /// Teach the bot every class-trainer spell available at its level, plus the class-quest reward
    /// spells it qualifies for (`include_quest_rewards` folds in the level-60+ ones). upstream:
    /// `Player::learnClassLevelSpells`.
    fn bot_learn_class_level_spells(&mut self, guid: u64, include_quest_rewards: bool);

    /// Reset the bot's spellbook: drop every learned spell, then re-learn the race/class defaults.
    /// upstream: `Player::resetSpells`.
    fn bot_reset_spells(&mut self, guid: u64);

    /// Clear every quest from the bot's log, drop completed/rewarded status, and delete the DB rows.
    /// upstream: `PlayerbotFactory::ResetQuests`.
    fn bot_reset_all_quests(&mut self, guid: u64);

    /// Walk every tradeskill trainer and teach the bot each recipe it currently qualifies for
    /// (skill rank, level, prerequisites, not already known). upstream: the "learn recipes" loop
    /// in `PlayerbotFactory::InitTradeSkills`.
    fn bot_learn_tradeskill_recipes(&mut self, guid: u64);

    /// Cheat-learn every tradeskill recipe the bot currently qualifies for, for free — the runtime
    /// trainer-chore counterpart of [`bot_learn_tradeskill_recipes`], returning how many recipes were
    /// newly learned so the caller can tell whether the visit did anything. Shares the same cached
    /// recipe table (no per-visit DB load).
    fn bot_learn_all_trainer_recipes(&mut self, guid: u64) -> u32;

    /// Whether the bot currently has an active pet. upstream: `Player::GetPet() != nullptr`.
    fn bot_has_pet(&self, guid: u64) -> bool;

    /// The active pet's creature-template entry, or 0 when the bot has no pet.
    /// upstream: `Pet::GetEntry`.
    fn bot_pet_entry(&self, guid: u64) -> u32;

    /// The active pet's level, or 0 when the bot has no pet. upstream: `Pet::GetLevel`.
    fn bot_pet_level(&self, guid: u64) -> u32;

    /// Whether the active pet already knows `spell_id`. upstream: `Pet::HasSpell`.
    fn bot_pet_has_spell(&self, guid: u64, spell_id: u32) -> bool;

    /// The active pet's creature family (1=Wolf, 2=Cat, …), or 0. upstream:
    /// `CreatureInfo::Family` for the pet's entry.
    fn bot_pet_family(&self, guid: u64) -> u32;

    /// The active pet's non-passive known spells — the autocast-on candidate set. upstream: the
    /// `IsPassiveSpell` filter over `pet->m_spells` at the tail of `InitPet`.
    fn bot_pet_autocast_candidates(&self, guid: u64) -> Vec<u32>;

    /// Tameable beast entries whose minimum level is at or below the bot's. upstream:
    /// `CreatureInfo::isTameable()` plus the `MinLevel <= GetLevel()` gate in `InitPet`.
    fn bot_tameable_creatures(&self, guid: u64) -> Vec<u32>;

    /// Teach the bot's active pet `spell_id`. upstream: `Pet::learnSpell`.
    fn bot_pet_learn_spell(&mut self, guid: u64, spell_id: u32);

    /// Flip the autocast flag on one of the active pet's spells. upstream: `Pet::ToggleAutocast`.
    fn bot_pet_toggle_autocast(&mut self, guid: u64, spell_id: u32, enable: bool);

    /// Create a tamed hunter pet from `entry` for the bot (loaded synchronously in-tick), persist it,
    /// and return whether it now has an active pet. upstream: the `Pet::Create` … `SavePetToDB`
    /// sequence inside `PlayerbotFactory::InitPet`.
    fn bot_create_hunter_pet(&mut self, guid: u64, entry: u32) -> bool;

    /// Re-level the active pet to the bot, refill its health/happiness, and set it defensive.
    /// upstream: the refresh block at the tail of `PlayerbotFactory::InitPet`.
    fn bot_pet_refresh_stats(&mut self, guid: u64);

    /// Kill the active pet while keeping it registered — the "force dismiss to fix missing flags"
    /// workaround. upstream: `pet->SetDeathState(JUST_DIED)` at the end of `InitPet`.
    fn bot_pet_force_dismiss(&mut self, guid: u64);

    /// The bot's copper balance. upstream: `Player::GetMoney`.
    fn bot_money(&self, guid: u64) -> u32;

    /// The account id that owns the bot character. upstream: `WorldSession::GetAccountId`.
    fn bot_account_id(&self, guid: u64) -> u32;

    /// Whether the bot has the given skill line. upstream: `Player::HasSkill`.
    fn bot_has_skill(&self, guid: u64, skill_id: u32) -> bool;

    /// The bot's known, active (non-superseded) spell ids.
    fn bot_spell_ids(&self, guid: u64) -> Vec<u32>;

    /// Down-rank `spell` to the highest rank of its chain the bot actually knows (or `spell` itself
    /// when known / when no rank is known). Lets a leveling bot cast rotation abilities its class
    /// script requests at max rank.
    fn bot_highest_known_rank(&self, guid: u64, spell: u32) -> u32;

    /// Number of empty equipped bag slots (0..=4). upstream: the free-bag-slot scan.
    fn bot_empty_bag_slots(&self, guid: u64) -> u32;

    /// Whether the bot satisfies a quest's class, race, and minimum-level requirements. upstream:
    /// `SatisfyQuestClass && GetMinLevel() <= level && SatisfyQuestRace` in `InitQuests`.
    fn bot_quest_eligible(&self, guid: u64, quest_id: u32) -> bool;

    /// Set the bot's copper balance. upstream: `Player::SetMoney`.
    fn bot_set_money(&mut self, guid: u64, amount: u32);

    /// Set the bot to `level` with the matching stats and reset XP to 0. upstream:
    /// `Player::GiveLevel` + `SetUInt32Value(PLAYER_XP, 0)`.
    fn bot_set_level_reset_xp(&mut self, guid: u64, level: u32);

    /// Set the bot's standing with `faction` to `value`. Returns whether the faction is
    /// client-tracked. upstream: `ReputationMgr::SetReputation`.
    fn bot_set_reputation(&mut self, guid: u64, faction: u32, value: i32) -> bool;

    /// Strip every aura on the bot, reverting their effects. upstream: `Unit::RemoveAllAuras`.
    fn bot_remove_all_auras(&mut self, guid: u64);

    /// Wipe the bot's learned talents (refunding the cost). upstream: `Player::resetTalents(true)`.
    fn bot_reset_talents(&mut self, guid: u64);

    /// Destroy the bot's items: everything when `include_bank`, otherwise everything except the
    /// bank. upstream: the factory's inventory wipe before a gear re-roll.
    fn bot_destroy_inventory(&mut self, guid: u64, include_bank: bool);

    /// Store a new item in the bot's best slot: a bag goes into an empty bag slot, anything else
    /// into the bags. Returns whether it was placed. upstream: `Player::StoreNewItemInBestSlots`.
    fn bot_store_new_in_best_slots(&mut self, guid: u64, item_id: u32, count: u32) -> bool;

    /// Flush the bot's remaining live-only state to the DB. upstream: `Player::SaveToDB`.
    fn bot_save_to_db(&mut self, guid: u64);

    /// Taxi nodes (as `(node id, map id)`) that have a flight master for the bot's team
    /// (0=Alliance, 1=Horde). upstream: the `TaxiNodes.dbc` scan in `InitTaxiNodes`.
    fn bot_overworld_taxi_nodes(&self, team: u8) -> Vec<(u32, u32)>;

    /// Mark a taxi node discovered on the bot's taximask. upstream: `PlayerTaxi::SetTaximaskNode`.
    fn bot_set_taxi_node(&mut self, guid: u64, node: u32);

    /// Learn the reward spell of every quest the bot has already turned in. upstream:
    /// `Player::learnQuestRewardedSpells`.
    fn bot_learn_quest_rewarded_spells(&mut self, guid: u64);

    /// Mark a quest rewarded and grant its reward spell. upstream:
    /// `Player::SetQuestStatus(COMPLETE)` + `Player::RewardQuest`.
    fn bot_reward_quest_complete(&mut self, guid: u64, quest_id: u32);

    /// The bot's unspent talent points. upstream: `Player::GetFreeTalentPoints`.
    fn bot_free_talent_points(&self, guid: u64) -> u32;

    /// Recompute the bot's free talent points from its level and spent points, updating the field.
    /// upstream: `Player::UpdateFreeTalentPoints` / `InitTalentForLevel`.
    fn bot_update_free_talent_points(&mut self, guid: u64);

    /// Wipe the bot's talents when it holds more than its level allows, so they can be spent again
    /// within budget. upstream: `Player::UpdateFreeTalentPoints(true)` (`resetTalents(true)` when
    /// `m_usedTalentCount > talentPointsForLevel`)
    fn bot_reset_talents_if_over_budget(&mut self, guid: u64);

    /// Every talent in the bot's class `spec_no` tab as `(row, [rank spell ids; 5])`. upstream:
    /// `PlayerbotFactory::InitTalents` (`Talent.dbc` filtered to the class spec tab).
    fn bot_class_talents(&self, guid: u64, spec_no: u8) -> Vec<(u32, [u32; 5])>;

    /// Read the random-bot key-value store (`ai_playerbot_random_bots`, owner 0) for `guid_low`'s
    /// `event` (`0` if unset or its TTL has elapsed). upstream: `RandomPlayerbotMgr::GetValue`.
    fn bot_kv_get(&self, guid_low: u32, event: &str) -> u32;

    /// Write `value` to the random-bot KV for `guid_low`'s `event` (`valid_in_s` = TTL seconds,
    /// `0` = forever). upstream: `RandomPlayerbotMgr::SetValue`.
    fn bot_kv_set(&mut self, guid_low: u32, event: &str, value: u32, valid_in_s: i32);

    /// Pick (or recall, when `incremental`) the bot's talent spec tab (`0..=2`), persisting a fresh
    /// pick in the random-bot KV. upstream: `PlayerbotFactory::InitTalentsTree`'s `specNo` logic.
    fn bot_pick_spec_no(&mut self, guid: u64, incremental: bool) -> u32;

    /// The bot's dominant talent tab (`0/1/2`) by invested talent points, with the upstream
    /// level-<10 / untalented per-class default fallback. Mirrors `AiFactory::GetPlayerSpecTab`;
    /// drives the AI's class/spec selection in the host.
    /// The bot's dominant talent tab, or `None` when the bot is not readable on this map right now
    /// (mid map-transfer). `None` means "don't know" — never treat it as tab 0, which is a real spec.
    fn bot_get_spec_tab(&self, guid: u64) -> Option<u32>;

    /// Factory: a guild's same-team-filter facts `(leader_team, member_size, max_members_hint,
    /// name)` for `PlayerbotFactory::InitGuild`, or `None` when the guild is unknown. Routed to the
    /// cross-map `GuildRegistry`. upstream: `GetPlayerTeamByGUID(leader)` + `GetMemberSize` +
    /// `atoi(GetGINFO())` + `GetName`.
    fn factory_guild_summary(&self, guild_id: u32) -> Option<(u8, u32, u32, String)>;

    /// Factory: a guild rank's display name (`Guild::GetRankName`), `None` when the guild is unknown.
    fn factory_guild_rank_name(&self, guild_id: u32, rank: u32) -> Option<String>;

    /// Factory: add bot `guid` to guild `guild_id` at `rank` (a random bot joining an existing guild
    /// at factory time); returns whether the join landed. upstream: `Guild::AddMember`.
    fn factory_guild_add_member(&mut self, guid: u64, guild_id: u32, rank: u32) -> bool;

    /// Cross-continent travel for bot `guid` toward `dest_map` via boats/zeppelins. Returns
    /// `(state, dock)`: `0` no route, `1` disembarked (arrived), `2` riding, `3` just boarded,
    /// `4` walk to the `dock` `(x, y, z)` on the current map and wait. Drives the bot's `aboard`
    /// state directly (the transport tick then carries it across). upstream: the bots' boat-boarding
    /// move logic.
    fn bot_cross_continent_travel(
        &mut self,
        guid: u64,
        dest_map: u32,
    ) -> (u8, Option<(f32, f32, f32)>);

    /// Have `caster` use the item with template `item_id` from its bags on `target`
    /// (`0` = no target): fires the item's on-use spell. Returns whether it was issued.
    fn bot_use_item(&mut self, caster: u64, item_id: u32, target: u64) -> bool;

    /// Have `caster` use the item with template `item_id` from its bags on its own equipped weapon in
    /// `hand` (`0` = main hand, `1` = off hand) — a rogue applying a poison, a sharpening stone.
    /// Returns whether it was issued. upstream: `PlayerbotAI::ImbueItem(item, slot)` (a
    /// `CMSG_USE_ITEM` whose target block names the equipped item).
    fn bot_use_item_on_equipped(&mut self, caster: u64, item_id: u32, hand: u8) -> bool;

    // --- Spatial positioning (Phase D) ---

    /// A point `distance` yards behind `target` (opposite its facing), oriented to face it,
    /// as `(x, y, z, orientation)`; `None` if `target` is absent.
    fn behind_position(&self, target: u64, distance: f32) -> Option<(f32, f32, f32, f32)>;

    /// One of `total` evenly-spread points on a circle of `radius` around `center` (slot
    /// `idx`), oriented to face the center; `None` if `center` is absent.
    fn spread_position(
        &self,
        center: u64,
        radius: f32,
        idx: u8,
        total: u8,
    ) -> Option<(f32, f32, f32, f32)>;

    /// Whether `guid` has line of sight to `(x, y, z)` (read-only nav query; fails open with
    /// no resident mesh).
    fn can_reach(&self, guid: u64, x: f32, y: f32, z: f32) -> bool;

    /// Whether a navmesh CORRIDOR (not just line of sight) exists from `guid` to `(x, y, z)` — the
    /// playerbots' `WorldPosition::canPathTo`. Loads the tiles the route needs, so it takes `&mut`.
    /// On a map with no nav data only the bot's own spot is reachable. Used to reject travel dests
    /// on disconnected mesh pockets.
    fn bot_can_pathfind_to(&mut self, guid: u64, x: f32, y: f32, z: f32) -> bool;

    /// A walkable point within `radius` of `guid` on resident mesh, as `(x, y, z, orientation)`;
    /// `None` when there's no resident mesh or no walkable point.
    fn safe_position(&self, guid: u64, radius: f32) -> Option<(f32, f32, f32, f32)>;

    /// An enemy-aware flee destination within `min_dist` of `guid`, as `(x, y, z, orientation)`:
    /// the sampled nav point maximising summed distance to nearby hostiles, so a fleeing bot runs
    /// away from the pack. `None` when there's no resident mesh, no nearby hostile, or no scored
    /// point — the caller then falls back to [`safe_position`](Self::safe_position).
    fn bot_flee_position(&self, guid: u64, min_dist: f32) -> Option<(f32, f32, f32, f32)>;

    // --- Social: group (Phase D) ---

    /// `guid`'s group/raid co-members (self and empty slots excluded).
    fn bot_group_members(&self, guid: u64) -> Vec<u64>;

    /// `guid`'s total group size including itself (`0` if not grouped).
    fn bot_group_size(&self, guid: u64) -> u8;

    /// Whether `guid`'s group is a raid.
    fn bot_is_raid(&self, guid: u64) -> bool;

    /// Whether `guid` is its group's leader.
    fn bot_is_leader(&self, guid: u64) -> bool;

    #[cfg(feature = "playerbots")]
    /// `guid`'s master: its group leader's guid when that leader is a real (human) player and is not
    /// `guid` itself, else `None`. Resolved same-map from the live entity, and cross-map from the
    /// [`refresh_cross_map_masters`](Self::refresh_cross_map_masters) cache, so a follower keeps its
    /// master after the master changes continent. upstream: `PlayerbotAI::GetGroupMaster` /
    /// `HasRealPlayerMaster`.
    fn bot_real_player_master(&self, guid: u64) -> Option<u64>;

    #[cfg(feature = "playerbots")]
    /// Whether `guid`'s group contains any real player (human), across the leader and every other
    /// member. Unlike [`bot_real_player_master`](Self::bot_real_player_master) this does not require
    /// the human to be resolvable *this instant* — it answers "is this a human's party?" for the
    /// leave-far-away gate, which must never fire for a human-grouped bot.
    fn bot_group_has_real_player(&self, guid: u64) -> bool;

    #[cfg(feature = "playerbots")]
    /// `guid`'s group leader's current `(map_id, x, y, z)` — human or bot — resolved same-map from the
    /// live entity and cross-map from the leader cache. `None` when the bot leads / is ungrouped, the
    /// leader is offline, or the leader is mid-transfer out of (or into) this very copy: an unknown
    /// position, which a follower waits on rather than guessing. Lets a follower travel to a leader
    /// on another map. upstream: `GetGroupMaster()->GetPosition()` behind `PlayerbotAI::IsSafe`.
    fn bot_master_location(&self, guid: u64) -> Option<(u32, f32, f32, f32)>;

    #[cfg(feature = "playerbots")]
    /// Where `guid` should head instead of its (same-map) group leader's own spot: `(kind, map, x, y,
    /// z)` with `kind` a `FOLLOW_AIM_*` code — the dead leader's corpse, the flying leader's landing
    /// point, or a travelling bot leader's destination. `None` follows the leader itself. upstream:
    /// `MovementAction::Follow`'s corpse / `IsTaxiFlying` / `"last long move"` arms.
    fn bot_master_follow_aim(&self, guid: u64) -> Option<(u8, u32, f32, f32, f32)>;

    #[cfg(feature = "playerbots")]
    /// The notices the map holds for `guid`'s brain past sequence number `after_seq`, oldest first:
    /// `(seq, kind, to, text)` with `kind` a `BOT_NOTICE_*` code and `to` who the bot would tell. A
    /// read-only poll; the brain remembers the last `seq` it saw. See [`BOT_NOTICE_REFUSED`].
    fn bot_notices(&self, guid: u64, after_seq: u64) -> Vec<(u64, u8, u64, String)>;

    #[cfg(feature = "playerbots")]
    /// Hand the map the playerbot settings its bot machinery needs but cannot read itself (the AI
    /// config lives in the AI crate). Called by the host's ~1 s sweep; cheap and idempotent.
    fn bot_configure(&mut self, config: BotCoreConfig);

    /// Refresh the per-map cache of every followable player's `(map, copy, x, y, z)` — each online
    /// human and each bot group leader — from the world-actor directory. Call ONCE per map per
    /// ~second (the host's reclassify sweep), never per bot — it is the cross-map window
    /// [`bot_master_location`](Self::bot_master_location) /
    /// [`bot_real_player_master`](Self::bot_real_player_master) read for an off-map master.
    #[cfg(feature = "playerbots")]
    fn refresh_cross_map_masters(&mut self);

    /// The guid marked with raid-target `icon` (0-7) in `guid`'s group, or `0` if unset
    /// (or `guid` is ungrouped / `icon` out of range).
    fn bot_raid_target(&self, guid: u64, icon: u8) -> u64;

    /// `guid`'s raid subgroup index (`0` for a party member or when ungrouped).
    fn bot_subgroup(&self, guid: u64) -> u8;

    /// `guid`'s `(guild_id, rank)` if it is in a guild (rank `0` = guild master); `None`
    /// when guildless.
    fn bot_guild(&self, guid: u64) -> Option<(u32, u32)>;

    /// `guid`'s `(guild_name, rank_name)` (pushed from the guild registry); `None` when
    /// guildless.
    fn bot_guild_names(&self, guid: u64) -> Option<(String, String)>;

    /// Hand `count` of `item_id` from `giver` to `receiver` (both on this map), bag space permitting.
    /// Returns whether the transfer happened. upstream: `GuildShareItemAction::Execute`.
    fn bot_give_shared_item(&mut self, giver: u64, receiver: u64, item_id: u32, count: u32)
    -> bool;

    /// A pending incoming trade `guid` should react to: `(trader, trader_money, bot_money, has_items)`,
    /// present only when a real (non-bot) player opened the trade and pressed Accept. `has_items` is
    /// true if either side put an item in a traded slot. upstream: the `TRADE_STATUS_TRADE_ACCEPT`
    /// branch of `TradeStatusAction::Execute`.
    #[cfg(feature = "playerbots")]
    fn bot_pending_trade_offer(&self, guid: u64) -> Option<(u64, u32, u32, bool)>;

    /// Accept `guid`'s pending trade with `trader` (completing it, the trader already accepted) and,
    /// on completion, fold `delta` (= playerMoney − botMoney) into the persistent trade-familiarity
    /// discount `trade_discount_<traderLow>` in the random-bot KV (clamped ≥ 0). Returns whether the
    /// trade completed. upstream: the money branch of `TradeStatusAction::Execute` +
    /// `RandomPlayerbotMgr::AddTradeDiscount`.
    #[cfg(feature = "playerbots")]
    fn bot_accept_trade_add_discount(&mut self, guid: u64, trader: u64, delta: i32) -> bool;

    // --- Quests (Phase D) ---

    /// The quest ids in `guid`'s quest log (active and complete-but-not-turned-in).
    fn bot_quest_ids(&self, guid: u64) -> Vec<u32>;

    // --- Spatial (Phase D) ---

    /// Living units within `range` yards of `guid` (excluding `guid`), filtered to
    /// the ones it could attack — every unit not friendly to it, neutral included, in line of
    /// sight — when `hostile`, or friendly to it when `!hostile`.
    fn units_near(&self, guid: u64, range: f32, hostile: bool) -> Vec<u64>;

    /// Whether a friendly, non-player unit that is alive and below full health
    /// exists within `range` yards of `guid`. upstream: `RpgHealTrigger::IsActive`
    /// (the rpg target is friendly, `!IsPlayer`, `!IsDead`, `GetHealthPercent < 100`).
    fn injured_friendly_npc_nearby(&self, guid: u64, range: f32) -> bool;

    /// Map-side inputs to `LeaveFarAwayAction::isUseful` for the bot `guid`:
    /// `(all_members_safe, leader_is_afk, leader_level, leader_guild_id)`. `None` when the bot isn't
    /// in a group / the group has no leader. "Safe" = the member is on the bot's map+instance and not
    /// mid-teleport; a member on another map is absent here and counts as unsafe. upstream:
    /// `LeaveFarAwayAction::isUseful` (member-safety + leader level/guild) + `LeaderIsAfkTrigger`.
    fn leave_far_away_facts(&self, guid: u64) -> Option<(bool, bool, u8, u32)>;

    /// Whether the bot `guid` is waiting in any battleground queue — the cross-map `BgQueue`
    /// membership check the `LeaveFarAway` gate needs (a queued bot stays put for the pop).
    /// upstream: `Player::InBattleGroundQueue`.
    fn bot_in_battleground_queue(&self, guid: u64) -> bool;

    /// Whether `spell_id` applies the fear aura (`SPELL_AURA_MOD_FEAR`) — the spell-data predicate the
    /// dwarf-priest's reactive Fear Ward needs to spot an enemy mid-fear-cast. A pure template lookup,
    /// no bot. upstream: the `EffectApplyAuraName == SPELL_AURA_MOD_FEAR` scan in
    /// `TargetOfCastedAuraTypeTrigger`.
    fn spell_applies_fear(&self, spell_id: u32) -> bool;

    /// A group member of bot `guid` (the bot included) that is rooted or snared
    /// (`SPELL_AURA_MOD_ROOT` / `SPELL_AURA_MOD_DECREASE_SPEED`) and not stealthed, as a raw guid, or
    /// `0` if none — the target for the paladin's Blessing of Freedom. upstream:
    /// `PartyMemberToRemoveRoots::Calculate`.
    fn bot_rooted_party_member(&self, guid: u64) -> u64;

    /// Have bot `guid` deliberately fire teleport portal `trigger` it has reached — the sanctioned
    /// un-gating of the portal exclusion in [`Self::bot_activate_area_trigger_here`] (a wandering bot
    /// never auto-fires a portal; a master-following one walking to it does). Returns whether
    /// `trigger` was a known teleport portal. upstream: `AreaTriggerAction` / `HandleAreaTriggerOpcode`.
    fn bot_enter_area_trigger(&mut self, guid: u64, trigger: u32) -> bool;

    /// Whether `from` has line of sight to `to` (read-only nav query; fails open
    /// when the area's nav tile isn't resident or no mesh is loaded).
    fn has_line_of_sight(&self, from: u64, to: u64) -> bool;

    // --- Combat: cast gating & actions (Phase D) ---

    /// Remaining cooldown on `caster`'s `spell_id` in milliseconds (`0` if ready).
    fn spell_cooldown_ms(&self, caster: u64, spell_id: u32) -> u32;

    /// Maximum range in yards a cast of `spell_id` reaches (`SpellRange.dbc` max), or `0.0` for an
    /// unknown spell. The caller uses this to reject an out-of-range target before committing; the
    /// cast re-checks the full range. upstream: `SpellMgr::GetSpellMaxRange`.
    fn spell_max_range(&self, spell_id: u32) -> f32;

    /// Whether `caster` could begin casting `spell_id` at `target` (`0` = no unit target) now:
    /// the caster-side readiness gates (spell known, alive, not passive, form, not already
    /// casting, GCD and per-spell/category cooldowns) plus the target-side ones a bot cannot fix by
    /// acting on the spot — a live non-friendly unit for an offensive spell, line of sight, range,
    /// power cost, reagents and tools. Facing is not a refusal (the cast turns the bot). The cast
    /// itself still enforces the full `CheckCast`. upstream: `PlayerbotAI::CanCastSpell`.
    fn can_cast(&self, caster: u64, spell_id: u32, target: u64) -> bool;

    /// The global cooldown `spell_id` starts when cast, in ms — `0` for an off-GCD spell (no
    /// `StartRecoveryTime`, or an on-next-swing ability). The talent / haste adjustments the cast
    /// applies are not modelled; the bot only needs to know whether, and roughly how long, its
    /// local GCD cache should hold. upstream: `Player::AddGCD`'s `StartRecoveryTime` read.
    fn spell_gcd_ms(&self, spell_id: u32) -> u32;

    /// Have `caster` begin casting `spell_id` at `target` (`0` = no explicit target,
    /// for self/area-from-caster spells). Drives the full player cast pipeline;
    /// returns whether the cast started.
    fn bot_cast_spell(&mut self, caster: u64, spell_id: u32, target: u64) -> bool;

    /// Have `caster` begin a ground-targeted cast of `spell_id` at `(x, y, z)` — the area
    /// gathers around the point. Returns whether the cast started.
    fn bot_cast_spell_pos(&mut self, caster: u64, spell_id: u32, x: f32, y: f32, z: f32) -> bool;

    /// Start (or, if already swinging, switch to) `caster`'s melee attack on `target`.
    /// Returns whether `caster` ended up engaged.
    fn bot_attack(&mut self, caster: u64, target: u64) -> bool;

    /// Make `target` the bot's selected target WITHOUT starting a melee swing — the ranged half of
    /// upstream's `Unit::Attack(victim, meleeAttack = false)`, which a caster / hunter bot uses to
    /// engage at range (a melee `bot_attack` would chase it into the mob and cancel its casts).
    /// `0` clears the selection. upstream: `AttackAction::Attack` →
    /// `bot->Attack(target, !ai->IsRanged(bot) || dist < 5)`.
    fn bot_select_target(&mut self, guid: u64, target: u64);

    /// Toggle `caster`'s melee auto-attack: `enable` confirms it stays engaged on its
    /// current target (auto-swing is implicit once in combat); `!enable` stops attacking.
    fn bot_auto_attack(&mut self, caster: u64, enable: bool) -> bool;

    /// Stop `caster`'s auto-repeat ranged attack (Auto Shot / wand Shoot), if one is running.
    /// upstream: `Unit::InterruptSpell(CURRENT_AUTOREPEAT_SPELL)`.
    fn bot_stop_auto_repeat(&mut self, caster: u64);

    /// Force `victim`'s aggro onto `caster` (set its threat to the current top of the
    /// victim's list and override the victim's target). No-ops for a non-creature victim.
    fn bot_taunt(&mut self, caster: u64, victim: u64) -> bool;

    /// Have `guid` `/say` `msg` to nearby players — the Phase-C observable
    /// action, routed through the map's normal chat fan-out.
    fn unit_say(&mut self, guid: u64, msg: &str);

    // --- Movement (Phase D) ---

    /// Distance in yards between two units on this map, or `None` if either is
    /// not currently present.
    fn unit_distance(&self, from: u64, to: u64) -> Option<f32>;

    /// Whether `guid` is in motion — a server spline in flight or an active follow.
    fn unit_is_moving(&self, guid: u64) -> bool;

    /// Send `guid` to `(x, y, z)` on a server-driven point spline (the same path
    /// scripted creature moves take), so observers see it travel.
    fn move_to(&mut self, guid: u64, x: f32, y: f32, z: f32);

    /// Like [`move_to`](Self::move_to), but for the `avoid mobs` strategy: routes `guid` around
    /// nearby hostile mob packs by computing an avoidance nav path and stepping toward its next
    /// waypoint (falling back to a straight move when there's nothing to avoid or no route). `except`
    /// is a mob handle (or `0` for none) to leave out of the avoid set, so the bot can walk up to a
    /// grind target it intends to pull while still dodging every other pack. Returns whether it
    /// moved. upstream: `SetAvoidAreaAction` + `GeneratePathAvoidingHazards`.
    fn bot_move_avoiding_mobs(&mut self, guid: u64, x: f32, y: f32, z: f32, except: u64) -> bool;

    /// Have `guid` follow `target` at `dist`/`angle`, driven by the map's follow
    /// tick (the generic follow pets and quest escorts use).
    fn follow(&mut self, guid: u64, target: u64, dist: f32, angle: f32);

    /// Have `guid` chase `target` in melee combat — a real `MoveChase` (current-position pursuit at
    /// melee contact, relaunch-on-band-exit, backpedal/fan-out), NOT the formation follow. The combat
    /// BT re-issues this every tick; it is idempotent (retargets the live chase in place). The victim
    /// geometry is read from the chaser's live melee state by the movement loop.
    fn chase(&mut self, guid: u64, target: u64);

    /// Halt `guid`: cancel any in-flight spline and active follow, and broadcast
    /// a stop to observers.
    fn stop_moving(&mut self, guid: u64);

    /// Blink `guid` to `(map, x, y, z)` on its current map, ground-snapping `z` to the navmesh. The
    /// PlayerBots-faithful long-haul travel primitive: `MovementAction::MoveTo` teleports a bounded chunk
    /// toward a far destination (`bot->TeleportTo`) when a normal walk/flight can't reach it and no
    /// player is watching, spacing the hops by run-time so the trip still takes as long as running
    /// would. Returns whether the blink was issued. upstream: `PlayerBots` `MovementAction::MoveTo`.
    fn bot_teleport(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32) -> bool;
}

/// A manager-driven action on one already-online bot, routed from the bot-manager thread to the
/// bot's owning map task (`WorldHandle::dispatch_bot` → `MapCommand::DispatchBot`). Each variant
/// maps to a `RandomMgrWorld::dispatch_*` the population loop fires. upstream: the per-bot actions
/// `RandomPlayerbotMgr` runs on the world thread (`Randomize`/`Refresh`/`Revive`/`RandomTeleport`).
#[derive(Clone, Copy, Debug)]
pub enum BotDispatchOp {
    /// Re-run the gear/stats/spells factory. `incremental` false = a full `RandomizeFirst` reroll;
    /// true = an `UpdateGearSpells`-style in-place gear upgrade (`factory::randomize(incremental)`).
    RunFactory {
        /// `false` = full `RandomizeFirst` reroll; `true` = an in-place `UpdateGearSpells` upgrade.
        incremental: bool,
        /// The level the factory should build the bot at. `Some(level)` applies that level (the
        /// `RandomizeFirst` lottery result — this is what levels a fresh bot up); `None` keeps the
        /// bot's current level (an in-place upgrade). upstream: the `PlayerbotFactory(bot, level)`
        /// ctor takes a caller-supplied level.
        target_level: Option<u32>,
    },
    /// Re-stock consumables/ammo without touching gear or level (`factory::refresh`).
    Refresh,
    /// Resurrect the bot if it is dead (`Revive`).
    Revive,
    /// Teleport the bot to a manager-chosen destination (a teleport-cache row).
    Teleport {
        /// Destination map id (a cross-map hop routes through `TeleportFar`).
        map_id: u32,
        /// Destination x.
        x: f32,
        /// Destination y.
        y: f32,
        /// Destination z.
        z: f32,
        /// Destination facing.
        orientation: f32,
    },
    /// Queue the bot for a specific battleground (`battleground_template.id`) to fill out a queue a
    /// real player is waiting in. The map task re-checks eligibility; the registry dedups a
    /// duplicate queue. upstream: the BG-fill side of `RandomPlayerbotMgr`'s `NeedBots`.
    QueueBattleground {
        /// The `battleground_template.id` (1 = Alterac Valley, 2 = Warsong Gulch, 3 = Arathi Basin).
        bg_type: u32,
    },
    /// A bot the population manager logged in for a [`GroupNeed`] answers it: it runs the `lfg`
    /// command on `human`'s behalf (the role / level / group-size gates of `LfgAction`, then the
    /// requester-side invite), exactly as if `human` had whispered it. Design D26 "spawn on demand".
    AnswerGroupNeed(AnsweredNeed),
    /// Run one operator `.bot <op> <name>` factory operation on the bot. upstream: the gear/equip/
    /// upgrade/train/food/.../pet arms of `PlayerbotHolder::ProcessBotCommand`.
    Factory(FactoryOp),
    /// Idempotently attach/detach self-bot AI on a real player's character, for the manager
    /// re-attaching a persisted `.bot self login` on login. upstream: the `selfbot`-value re-attach.
    SetSelfBot {
        /// `true` to attach AI, `false` to detach.
        on: bool,
    },
}

/// What a bot logged in for a [`GroupNeed`] answers ([`BotHost::answer_group_need`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnsweredNeed {
    /// The human whose group the bot was logged in for (raw guid).
    pub human: u64,
    /// The LFG role bit asked for.
    pub role: u8,
    /// The dungeon named (`meetingstone.areaID`), `0` for none.
    pub area_id: u32,
    /// The bot fills a meeting-stone queue the human waits in: it queues for `area_id` rather
    /// than joining the human's party.
    pub via_queue: bool,
}

/// A role a human's group is short of and no online bot could fill: the population manager logs
/// in an offline bot of that role, inside the level window, near `near` and out of sight, which
/// then answers it ([`BotDispatchOp::AnswerGroupNeed`]). Design D26 "spawn on demand".
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroupNeed {
    /// The human asking (raw guid).
    pub human: u64,
    /// The LFG role bit wanted (`lfg::ROLE_TANK` / `ROLE_HEALER` / `ROLE_DAMAGE`).
    pub role: u8,
    /// Lowest level that fits.
    pub min_level: u32,
    /// Highest level that fits.
    pub max_level: u32,
    /// The human's side (`true` Alliance).
    pub alliance: bool,
    /// Where the bot should arrive near: `(map, x, y, z)` — the human's position.
    pub near: (u32, f32, f32, f32),
    /// The dungeon the human named (`meetingstone.areaID`), `0` for none — the bot meets the
    /// group at its stone.
    pub area_id: u32,
}

/// One operator `.bot <op>` factory action on a named bot, selecting which `PlayerbotFactory`
/// method to run against the bot's live character. The host (which owns the `factory::*` policy)
/// maps each variant to its function; the parameters mirror the upstream `ProcessBotCommand` arms.
/// upstream: the `admin`-gated factory sub-commands of `PlayerbotHolder::ProcessBotCommand`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactoryOp {
    /// `gear`/`equip` (+ `=green|blue|purple|epic`): re-roll equipped gear; `quality` (0 = uncapped)
    /// pins the tier. upstream: `EquipGear`.
    EquipGear {
        /// `ITEM_QUALITY_*` cap, or 0 for no cap.
        quality: u32,
    },
    /// `gear=partial`/`equip=partial`: re-roll only the weakest slots. upstream: `EquipGearPartialUpgrade`.
    EquipPartial,
    /// `upgrade`/`equip=upgrade`/`equip=sync`: in-place gear upgrade. upstream: `UpgradeGear(sync)`.
    UpgradeGear {
        /// `equip=sync` — scale the upgrade to the commander's level.
        sync: bool,
    },
    /// `train`/`learn`: learn class spells for the bot's level. upstream: `learnClassLevelSpells`.
    Train,
    /// `food`/`drink`: restock food/water. upstream: `AddFood`.
    Food,
    /// `potions`/`pots`: restock potions. upstream: `AddPotions`.
    Potions,
    /// `consumes`/`consumables`: restock misc consumables. upstream: `AddConsumes`.
    Consumes,
    /// `regs`/`reagents`: restock spell reagents. upstream: `AddReagents`.
    Reagents,
    /// `prepare`/`prep`/`refresh`: top up ammo + all consumables. upstream: `Refresh`.
    Prepare,
    /// `init` (+ `=white|green|blue|epic|legendary`, `=sync`): full re-roll at the bot's level.
    /// upstream: `Randomize(false, sync)` with the chosen quality cap.
    Init {
        /// `ITEM_QUALITY_*` cap, or 0 for no cap.
        quality: u32,
        /// `init=sync` — scale to the commander's level.
        sync: bool,
    },
    /// `enchants`: apply per-slot enchants to equipped gear. upstream: `EnchantEquipment`.
    Enchants,
    /// `ammo`: give ranged-weapon ammunition. upstream: `InitAmmo`.
    Ammo,
    /// `pet`: (re)create the bot's pet and its spells. upstream: `InitPet` + `InitPetSpells`.
    Pet,
    /// `levelup`/`level`: incremental re-roll at the bot's current level. upstream: `Randomize(true, false)`.
    LevelUp,
}

/// [`MapAccess::bot_master_follow_aim`] kind: the leader is dead — head for its corpse.
pub const FOLLOW_AIM_CORPSE: u8 = 1;
/// [`MapAccess::bot_master_follow_aim`] kind: the leader is on a flight — head for where it lands.
pub const FOLLOW_AIM_TAXI_END: u8 = 2;
/// [`MapAccess::bot_master_follow_aim`] kind: the leader is a bot travelling — head where it goes.
pub const FOLLOW_AIM_LEADER_DESTINATION: u8 = 3;

/// The playerbot settings the map's bot machinery reads, handed down by the host
/// ([`MapAccess::bot_configure`]). Defaults are upstream's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BotCoreConfig {
    /// `AiPlayerbot.TransportTeleportType`: 0 = walk on transports (not available upstream either,
    /// so it rides like 1), 1 = board and ride, 2 = teleport from dock to dock, bypassing the ride.
    pub transport_teleport_type: u32,
    /// `AiPlayerbot.SightDistance` (yards): how close a follower must be to the portal its master
    /// takes to follow straight through it, and the reach of a summon's meeting-stone search.
    pub sight_distance: f32,
    /// `AiPlayerbot.NonGmFreeSummon`: a non-GM's `summon` teleports the bot outright, with no
    /// meeting stone or innkeeper needed.
    pub non_gm_free_summon: bool,
    /// `AiPlayerbot.SummonAtInnkeepersEnabled`: an innkeeper (plus the bot's ready hearthstone)
    /// serves a non-GM `summon` like a meeting stone.
    pub summon_at_innkeepers: bool,
    /// `AiPlayerbot.TargetPosRecalcDistance` (yards): how close (2D) a bot's chained path must end
    /// to a target for the bot to be able to path there (`WorldPosition::isPathTo`), and the least
    /// headway one more pathfinding attempt must make (`getPathFromPath`).
    pub target_pos_recalc_distance: f32,
}

impl Default for BotCoreConfig {
    fn default() -> Self {
        Self {
            transport_teleport_type: 2,
            sight_distance: 75.0,
            non_gm_free_summon: false,
            summon_at_innkeepers: true,
            target_pos_recalc_distance: 0.1,
        }
    }
}

/// [`MapAccess::bot_notices`] kind: a door refused the bot on its way to its master (the text says
/// why). Worth telling the master at any verbosity — it is why the bot is not coming.
pub const BOT_NOTICE_REFUSED: u8 = 1;
/// [`MapAccess::bot_notices`] kind: the master stepped through a portal too far from the bot for it
/// to follow straight in. Worth telling at any verbosity.
pub const BOT_NOTICE_TOO_FAR: u8 = 2;
/// [`MapAccess::bot_notices`] kind: the master stepped through a portal in sight — the bot is on its
/// way ("Wait for me"). Cosmetic narration, spoken only at high verbosity.
pub const BOT_NOTICE_WAIT_FOR_ME: u8 = 3;

/// A bot's AI state handed from the map it left to the map it enters, opaque to the core.
///
/// A far teleport moves the bot's `Player` through `leave` → `Outgoing::TransferToMap` → the
/// destination's `enter`; the AI rides along on that same hand-off ([`Player::bot_ai`]) instead of
/// being rebuilt from scratch on arrival, which threw away the bot's mode, strategies, formation,
/// spec pin and guard post on every zone-in. It is a type-erased box so `world-core` never depends
/// on the AI crate; the host that put it in is the only one that can [`downcast`](Self::downcast)
/// it back. upstream: `PlayerbotAI` is owned by the `Player`, so `Player::TeleportTo` →
/// `HandleTeleportAck` keeps the very same AI object (and only calls `Reset()`).
///
/// The `Mutex` is not shared state — the value is moved, never aliased. It is only what lets a
/// `Send`-but-not-`Sync` AI ride inside the `Player`, which the map's `Sync` sim snapshot holds; it is
/// never locked while another thread could look (the carry is put in and taken out by the one map
/// task that owns the `Player` at that moment).
///
/// [`Player::bot_ai`]: crate::entities::Player::bot_ai
pub struct BotAiCarry(parking_lot::Mutex<Box<dyn std::any::Any + Send>>);

impl BotAiCarry {
    /// Wrap a host's per-bot AI state for the hand-off.
    #[must_use]
    pub fn new<T: std::any::Any + Send>(state: T) -> Self {
        Self(parking_lot::Mutex::new(Box::new(state)))
    }

    /// Unwrap the carried state as `T`, or `None` if it is some other host's type.
    #[must_use]
    pub fn downcast<T: std::any::Any>(self) -> Option<T> {
        self.0.into_inner().downcast::<T>().ok().map(|boxed| *boxed)
    }
}

/// The [`BotAiCarry`] slot on a [`Player`](crate::entities::Player): `Some` only while a bot's
/// `Player` is in flight between two maps. MOVE-ONLY by design — a `Player` clone is a snapshot
/// (persistence, a broadcast copy), and a snapshot must never duplicate a live AI, so cloning the
/// slot yields an empty one.
#[derive(Default)]
pub struct BotAiSlot(Option<BotAiCarry>);

impl BotAiSlot {
    /// A slot holding `carry`.
    #[must_use]
    pub const fn holding(carry: Option<BotAiCarry>) -> Self {
        Self(carry)
    }

    /// Take the carried AI out, leaving the slot empty.
    pub const fn take(&mut self) -> Option<BotAiCarry> {
        self.0.take()
    }
}

impl Clone for BotAiSlot {
    fn clone(&self) -> Self {
        Self(None)
    }
}

impl std::fmt::Debug for BotAiSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() {
            "BotAiSlot(carried)"
        } else {
            "BotAiSlot(empty)"
        })
    }
}

/// Status snapshot for the `SilvermoonBrain` client addon's `"SMBRAIN"` status bar message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfBotBrainStatus {
    /// Short activity category (e.g. `"Fighting"`, `"Questing"`, `"Gathering"`).
    pub goal: String,
    /// Current target name, if any.
    pub target: String,
    /// Optional secondary reason line.
    pub reason: String,
    /// Primary human-readable status line shown in the panel.
    pub line: String,
    /// Active quest ID being worked on, picked up, or turned in (resolved to title on the map).
    pub quest_id: Option<u32>,
    /// Quest action: `0` = none, `1` = picking up, `2` = turning in, `3` = working objective.
    pub quest_action: u8,
}

/// One user-configured combat rotation entry saved via `.bot pol rot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomRotationEntry {
    /// Highest known spell id for `name` (0 if unknown).
    pub spell_id: u32,
    /// Display spell name as saved by `SilvermoonBrain`.
    pub name: String,
    /// `SilvermoonBrain` condition bitfield.
    pub cond: u32,
}

/// A per-map owner of server-side playerbots.
///
/// One `BotHost` is attached to a map task (created via [`BotHostFactory`]) and
/// ticked on the bot-AI interval (~200 ms) from the map's update loop, inline
/// with the map task's `&mut` state. With no host installed the hook is absent.
pub trait BotHost: Send {
    /// Advance every bot this host owns by one bot-AI tick, reading and writing
    /// the live map through `map`. `now_ms` is the map's tick clock.
    fn tick_bots(&mut self, map: &mut dyn MapAccess, now_ms: u64);

    /// A bot `Player` (`guid`) entered this map — start ticking it. `carried` is the AI state the
    /// map it came from handed over with the `Player` (a far teleport), `None` on a fresh login.
    fn bot_entered(&mut self, guid: u64, carried: Option<BotAiCarry>);

    /// A bot `Player` (`guid`) left this map — stop ticking it. Returns its AI state so a far
    /// teleport can carry it to the destination map (see [`BotAiCarry`]); `None` when this host
    /// does not own `guid` (a real player).
    fn bot_left(&mut self, guid: u64) -> Option<BotAiCarry>;

    /// Re-run the gear/stats/spells factory on one owned bot, against the live `map`.
    /// `incremental` selects a full reroll (false) or an in-place gear upgrade (true).
    /// `target_level` is the level to build the bot at: `Some` applies the `RandomizeFirst`
    /// lottery result (levels the bot up); `None` keeps the bot's current level.
    /// upstream: `PlayerbotFactory(bot, level)::Randomize(incremental)` driven by `RandomPlayerbotMgr`.
    fn run_factory(
        &mut self,
        map: &mut dyn MapAccess,
        guid: u64,
        incremental: bool,
        target_level: Option<u32>,
    );

    /// Re-run the consumable/ammo refresh on one owned bot, against the live `map`.
    /// upstream: `PlayerbotFactory::Refresh`.
    fn run_refresh(&mut self, map: &mut dyn MapAccess, guid: u64);

    /// Run one operator `.bot <op>` factory action on an owned bot, against the live `map`.
    /// upstream: the `admin`-gated factory sub-commands of `PlayerbotHolder::ProcessBotCommand`.
    fn run_factory_op(&mut self, map: &mut dyn MapAccess, guid: u64, op: FactoryOp);

    /// `.bot self`: toggle bot AI on a *real* player's own character (`guid`). Enabling registers
    /// the player with this host so it is ticked like a bot — but with the gear/spell factory and
    /// the greeting suppressed, so a live player's character is never re-rolled. Disabling (when
    /// already self-botting) unregisters it, returning control. The host owns the config gate
    /// (`self_bot_level`), so it reports the outcome rather than the caller deciding.
    /// upstream: the `self` arm of `PlayerbotMgr::HandlePlayerbotCommand`.
    fn toggle_self_bot(&mut self, guid: u64) -> SelfBotOutcome;

    /// Idempotently attach (`on`) or detach (`!on`) bot AI on a real player's own character, for the
    /// manager re-attaching a *persisted* self-bot (`.bot self login`) when its owner logs in.
    /// Returns whether the state changed. Honours the same `self_bot_level` gate as the toggle.
    /// upstream: the `selfbot`-value re-attach in `RandomPlayerbotMgr::OnPlayerLogin`.
    fn set_self_bot(&mut self, guid: u64, on: bool) -> bool;

    /// Whether `guid` currently has self-bot (Auto) AI attached on this map.
    fn is_self_bot(&self, _guid: u64) -> bool {
        false
    }

    /// Current human-readable status for an active self-bot (for `SilvermoonBrain`'s `"SMBRAIN"`
    /// status bar). Returns `None` when `guid` does not have self-bot AI attached.
    fn self_bot_brain_status(&self, _guid: u64) -> Option<SelfBotBrainStatus> {
        None
    }

    /// Replace (or append to) a player's custom combat rotation priority list (`.bot pol rot`).
    fn set_custom_rotation(
        &mut self,
        _guid: u64,
        _entries: Vec<CustomRotationEntry>,
        _append: bool,
    ) {
    }

    /// Read a player's custom combat rotation priority list (for `"SMPOL"` `rb=`).
    fn custom_rotation(&self, _guid: u64) -> Vec<CustomRotationEntry> {
        Vec::new()
    }

    /// Deliver a chat-channel command (a whisper or party/raid line) from a real player to an owned
    /// bot. The host parses the text and, if it is a recognized command the sender is trusted to
    /// issue, enqueues it for the bot's next AI tick. A no-op when `bot` is not owned, the text is
    /// not a command, or the sender lacks the trust the command needs (so strangers cannot drive a
    /// bot). `map` is bound to read the bot's group for the trust check. upstream:
    /// `PlayerbotAI::HandleCommand` + `PlayerbotSecurity::LevelFor`.
    fn deliver_chat(&mut self, map: &mut dyn MapAccess, bot: u64, chat: BotChat<'_>);

    /// A human said or yelled `text` and no bot was in earshot: the host may still act on a
    /// get-a-group phrase (design D26: with no bot here to answer, the population manager is asked
    /// for one). Ordinary lines are ignored — no bot heard them.
    fn unheard_say(
        &mut self,
        _map: &mut dyn MapAccess,
        _speaker: u64,
        _chat_type: u32,
        _text: &str,
    ) {
    }

    /// The owned bot `bot` was logged in to fill a role `human`'s group lacks: run its `lfg` answer
    /// for `human` (design D26 "spawn on demand", [`BotDispatchOp::AnswerGroupNeed`]). A no-op when
    /// `bot` is not owned.
    fn answer_group_need(&mut self, _map: &mut dyn MapAccess, _bot: u64, _need: AnsweredNeed) {}

    /// A group member's ready-check answer for a group the owned bot `leader` leads (the server
    /// routes it here since the bot has no session). The bot coordinator paces pulls on it.
    fn ready_check_answer(&mut self, _leader: u64, _member: u64, _ready: bool) {}

    /// `chat.sender` invited the owned bot `bot` into their guild (the server routes the invite
    /// here since the bot has no session; `chat` carries no text, only who asked). Returns whether
    /// the bot accepts, or `None` when `bot` is not owned, in which case the invite is left alone.
    /// `map` is bound to read the bot's own state for the trust check. upstream:
    /// `GuildAcceptAction::Execute`.
    fn guild_invite_prompt(
        &mut self,
        _map: &mut dyn MapAccess,
        _bot: u64,
        _chat: BotChat<'_>,
    ) -> Option<bool> {
        None
    }

    /// `requester` started a ready check in a group the owned bot `bot` belongs to (the server
    /// routes the prompt here since the bot has no session); the bot answers it on its next tick.
    fn ready_check_prompt(&mut self, _bot: u64, _requester: u64) {}

    /// How many bots this host owns — the bot count of the inspection map census (`ListMaps` /
    /// `GetMapDetail`, and the metrics sampler built on them). Read-only; safe between ticks. Gated on
    /// `inspect`, not `bot-debug`: it reads no brain state.
    #[cfg(feature = "inspect")]
    fn bot_count(&self) -> usize;

    /// List every bot this host owns as a cheap [`BotSummary`](crate::inspect::BotSummary) row — the
    /// `ListBots` directory. Read-only; safe to call between ticks (no live map needed). Gated on the
    /// `bot-debug` feature: the row carries the "why" line, which is debug capture.
    #[cfg(feature = "bot-debug")]
    fn list_bots(&self) -> Vec<crate::inspect::BotSummary>;

    /// Build a sectioned, point-in-time [`BotBrainSnapshot`](crate::inspect::BotBrainSnapshot) for the
    /// owned bot `guid`, honouring `sections` (each `Option` field is `Some` iff its bit is set).
    /// Returns `None` when `guid` is not owned by this host. Read-only and map-free — it projects the
    /// bot's cached/owned state (vitals are captured during the tick; the live map is not bound here).
    /// `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    fn snapshot_bot(
        &self,
        guid: u64,
        sections: crate::inspect::BotSections,
    ) -> Option<crate::inspect::BotBrainSnapshot>;

    /// Enable (`on`) or disable per-bot behavior-tree trace capture for the next tick — the repurposed
    /// disk-monitor machinery that now feeds [`BtTraceView`](crate::inspect::BtTraceView). A streaming
    /// subscriber for the `BT_TRACE` section flips this on; dropping the subscription flips it off. A
    /// no-op when `guid` is not owned. upstream-replaces: the `.bot monitor` chat toggle.
    /// `bot-debug` builds only.
    #[cfg(feature = "bot-debug")]
    fn set_trace_enabled(&mut self, guid: u64, on: bool);
}

/// One chat-channel command addressed to a bot, handed to [`BotHost::deliver_chat`]. Carries the
/// raw sender guid and the channel it arrived on (so the bot can reply in kind) plus whether the
/// sender is a GM (an operator override on the trust check). upstream: the `Event` a bot's
/// `PlayerbotAI::HandleCommand` receives.
#[derive(Clone, Copy, Debug)]
pub struct BotChat<'a> {
    /// Raw guid of the player who sent the command.
    pub sender: u64,
    /// Whether the sender holds a GM tier — a GM may command any bot. upstream: the
    /// `GetSecurity() >= SEC_GAMEMASTER` arm of `PlayerbotSecurity::LevelFor`.
    pub sender_is_gm: bool,
    /// The `ChatMsg` channel the command arrived on (`CHAT_MSG_WHISPER` 0x06, `CHAT_MSG_PARTY`
    /// 0x02, `CHAT_MSG_RAID` 0x03), so the bot's reply goes back the same way.
    pub chat_type: u32,
    /// The `Language` the command arrived on. `0xFFFFFFFF` (`LANG_ADDON`) marks an addon-channel
    /// command (`SendAddonMessage("BOT", …)` on party/raid), so the reply must route back on the
    /// addon channel; a real whisper carries a spoken language (0/`LANG_UNIVERSAL` here).
    pub lang: u32,
    /// The command text (everything the player typed/whispered).
    pub text: &'a str,
    /// What the registry knows of a sender who may be on another map (a whisper), for the trust
    /// check; `None` when the sender is on the bot's map (say / yell) or grouped with it (party).
    pub sender_facts: Option<ChatSenderFacts>,
}

/// A chat sender as the bot's trust check reads them when they may be on another map: the
/// account, side, level and guild the registry holds for every online player. upstream: the
/// `Player*` `PlayerbotSecurity::LevelFor` reads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChatSenderFacts {
    /// The sender's account id.
    pub account_id: u32,
    /// `true` Alliance.
    pub alliance: bool,
    /// The sender's level.
    pub level: u32,
    /// The sender's guild id (`0` = none).
    pub guild_id: u32,
    /// The sender is a server-side bot.
    pub is_bot: bool,
}

/// The result of a `.bot self` toggle, mapped to the commander's reply by the dispatcher.
/// upstream: the message strings of the `self` arm in `PlayerbotMgr::HandlePlayerbotCommand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfBotOutcome {
    /// AI was attached to the player's own character. upstream: "Enable player ai".
    Enabled,
    /// AI was detached, returning manual control. upstream: "Disable player ai".
    Disabled,
    /// `self_bot_level` is `DISABLED (0)` — the feature is off. upstream: "Self-bot is disabled".
    FeatureDisabled,
}

/// Builds a per-map [`BotHost`]. Injected once into `world::spawn`; each map
/// task calls [`create`](BotHostFactory::create) to own its bots' tick state
/// thread-locally (no cross-map locking).
pub trait BotHostFactory: Send + Sync {
    /// Create the host for the `(map_id, instance_id)` map task.
    fn create(&self, map_id: u32, instance_id: u32) -> Box<dyn BotHost>;
}

/// One operator-issued `.bot` request, routed from a GM's map task to the bot population manager
/// thread (the only owner of the bot roster / login worker / factory). Mirrors [`BotHostFactory`]:
/// world-core only declares this seam, the binary implements it over the manager's control channel.
/// Guids cross as raw `u64` so world-core needs no dependency on the bot crates.
///
/// The control plane is asynchronous: the GM command is acked synchronously on the issuing map
/// task, then the manager performs the work and reports the outcome back to `commander` (the
/// resolved bot name / login result / roster list) via
/// [`WorldHandle::player_system_message`](crate::WorldHandle::player_system_message).
///
/// upstream: the `.bot add|remove|init|list` chat command (`PlayerbotMgr::HandlePlayerbotMgrCommand`).
#[derive(Clone, Debug)]
pub enum BotControlRequest {
    /// `.bot add <name>` — log the named bot into the world on demand.
    Add {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
        /// The bot character's name (resolved to a guid on the manager thread).
        name: String,
    },
    /// `.bot remove <name>` — log the named online bot out.
    Remove {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
        /// The bot character's name.
        name: String,
    },
    /// `.bot init <name>` — trigger a full gear/spell factory re-roll on the named online bot.
    Init {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
        /// The bot character's name.
        name: String,
    },
    /// `.bot list` — list the currently-online bots back to the commander.
    List {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
    },
    /// `.bot <op> <name>` — run one operator factory action on the named online bot.
    Factory {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
        /// The bot character's name (resolved to a guid on the manager thread).
        name: String,
        /// Which factory action to run.
        op: FactoryOp,
    },
    /// `.bot always <name>` — toggle "offline player ai" persistence on the named character.
    Always {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
        /// The character's name (resolved to a guid on the manager thread).
        name: String,
    },
    /// Persist (or clear) the `selfbot` flag for a character after an in-map `.bot self login` toggle,
    /// so the manager re-attaches the self-bot on the player's next login. Fire-and-forget (no reply):
    /// the operator already saw the synchronous in-map toggle result.
    PersistSelfBot {
        /// Raw guid of the self-botting character.
        guid: u64,
        /// `true` to store "self-bot on login", `false` to clear it.
        on: bool,
    },
    /// A human's group needs a role no online bot could fill: log in a fitting bot near them
    /// (design D26 "spawn on demand"). Fire-and-forget.
    Need(GroupNeed),
    /// `.bot ahbot <stats|update|expire|<itemId>>` — drive the server-side AuctionHouseBot. Carries
    /// the raw subcommand tail; the manager thread owns the AHbot cadence and market-memory store, so
    /// it runs the command and relays the output lines back to `commander`. upstream:
    /// `AhBot::HandleCommand`.
    Ahbot {
        /// Raw guid of the commanding player, for the reply.
        commander: u64,
        /// The ahbot subcommand tail (`stats` / `update` / `expire` / `<itemId>`; empty = usage).
        sub: String,
    },
}

/// The control seam for operator-issued `.bot` commands. Injected once into `world::spawn` next to
/// [`BotHostFactory`]; the GM command dispatcher submits a [`BotControlRequest`] and the binary's
/// implementation forwards it (fire-and-forget) onto the bot manager thread's control channel.
/// `None` on the world means playerbots are not wired (feature off), and the dispatcher replies that
/// they are disabled.
pub trait BotControl: Send + Sync {
    /// Forward one `.bot` request to the manager thread. Non-blocking and infallible from the
    /// caller's view: a closed channel (manager gone) is silently dropped, since the only effect of
    /// a lost request is a missing async reply.
    fn submit(&self, req: BotControlRequest);
}
