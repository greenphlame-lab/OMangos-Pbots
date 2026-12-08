//! The native in-map `World` (Phase C): a `'static` handle that reaches a live
//! map's [`MapAccess`] for the scope of one synchronous bot tick.
//!
//! `NativeWorld` is owned by the bot's persistent `BotState<NativeWorld>`
//! (A4's `interface: W`). Between ticks its map pointer is `None`; the host
//! [`bind`](NativeWorld::bind)s it to the live `&mut dyn MapAccess` at the top
//! of each bot tick and [`unbind`](NativeWorld::unbind)s after. The two private
//! accessors below are the crate's *only* `unsafe` — a sanctioned, narrow
//! exception to the workspace `unsafe_code = deny` (see
//! `docs/porting/PLAYERBOTS-phase-c.md`).
//!
//! The read, combat, movement, and factory surfaces are wired to live map state
//! through [`MapAccess`]. The bot's *interaction* surface (vendor, loot, quests,
//! social, group, mount/taxi, runtime pets, death/resurrection, equipment, bank,
//! mail, duel/trade, gathering, gossip/GO, BG objectives, the AH bot) is being
//! restored subsystem-by-subsystem from its trait defaults — see
//! `docs/porting/PLAYERBOTS-world-surface-audit.md` for the remaining set.

use core::cell::Cell;
use core::ptr::NonNull;
use std::path::{Component, Path, PathBuf};

use rand::Rng;

use playerbot_world::{
    AuraList, BotAuraInfo, BotInventoryItem, BotMailSummary, BotPosition, BotQuestInfo,
    BotReputationEntry, BotRole, BotSkillEntry, BotSpellInfo, BotSpellList, BotTalentEntry,
    BotTaxiNode, BotThreatEntry, GatherableList, GuildSummary, InventoryList, ItemId, MoveGoal,
    MovementArbiter, OwnedList, PetReactState, QuestLog, ReputationList, SkillList, SpellId,
    TalentList, TaxiNodeList, ThreatList, UnitHandle, UnitList, World,
};
use shared::ObjectGuid;
use world_core::bot_host::{AuraInfo, BotItemRow, MapAccess};
use world_core::world::{BotIntentFeedback, BotStatusKind, CastOutcome, DeferredBotStatus};

/// Directory for bot-written data files (RTSC raid exports, debug dumps), relative to the server's
/// working directory; created on first write.
const BOT_DATA_DIR: &str = "playerbot-data";

/// The 15-day TTL `RandomPlayerbotMgr::SetValue` applies when its caller passes no explicit `validIn`
/// (the `-1` default) — every factory KV write (`weaponType`, `firstSkill`, `secondSkill`) uses it,
/// so a long-lived bot re-randomizes those choices only after the window lapses. upstream:
/// `SetValue(... validIn == -1 ? 15*24*3600 : validIn ...)`.
const FACTORY_KV_TTL_S: i32 = 15 * 24 * 3600;

/// Resolve a caller-supplied file name to a safe path inside [`BOT_DATA_DIR`]. The name arrives from
/// chat commands, so this rejects anything that is not a single normal path component — no
/// separators, no `..`, no absolute path — closing off path traversal.
fn bot_data_path(name: &str) -> Option<PathBuf> {
    let mut components = Path::new(name).components();
    let Some(Component::Normal(file)) = components.next() else {
        return None;
    };
    if components.next().is_some() {
        return None; // more than one component
    }
    Some(Path::new(BOT_DATA_DIR).join(file))
}

/// Maps the world-core `BotItemRow` list from the item-section seam to the bot-facing
/// `InventoryList`. The list reads are not mailbox items, so `mail_index` is `0`.
fn rows_to_inventory(rows: Vec<BotItemRow>) -> InventoryList {
    rows.into_iter()
        .map(|row| BotInventoryItem {
            item_id: row.item_id,
            count: row.count,
            enchant_id: row.enchant_id,
            random_property: row.random_property,
            suffix_factor: row.suffix_factor,
            quality: row.quality,
            soulbound: row.soulbound,
            mail_index: 0,
            name: row.name,
        })
        .collect::<Vec<_>>()
        .into()
}

/// The `'static` native `World` over a live map (see module docs).
pub struct NativeWorld {
    /// The live map, bound only for the scope of one bot tick; `None` otherwise.
    map_ptr: Option<NonNull<dyn MapAccess>>,
    /// This bot's guid (raw `u64`).
    bot: UnitHandle,
    /// The level the bot just reached, set by the host's per-tick level-up detection and
    /// reported once by `bot_just_leveled`. A `Cell` because it is plain per-tick scratch
    /// (single-threaded, never shared) — not interior mutability to dodge the borrow checker.
    just_leveled: Cell<u8>,
    /// Deferred `0`/`1`/`2` status of the three status-enum commands (gather / skin / fishing),
    /// indexed by [`BotStatusKind::index`]. Written by the apply phase from the real command's result
    /// and read by the *next* decide (via [`Self::gather_node`] etc.), so the read-only decide returns
    /// a real "in progress / done / fail" instead of the `u32` default `0` that made the tree
    /// blacklist a node it was actually working. Each slot is `(target handle, status)`; a status for
    /// a different node than the one being queried reads as the in-progress default.
    deferred_status: [Option<(u64, u32)>; BotStatusKind::COUNT],
    /// Casts the live map refused on apply, as `(spell, target, held until ms)`: each is skipped by
    /// [`World::can_cast`] until its hold runs out, so the rotation falls through to its next
    /// ability instead of re-picking the refused one every tick. Written by the apply phase from
    /// the cast's real result ([`CastOutcome`]); a later start of the same pair clears it.
    cast_refusals: Vec<(u32, UnitHandle, u64)>,
    /// The per-tick movement arbiter: buffers every movement op issued inside a bot tick and
    /// applies only the strongest at the end of it (see [`playerbot_world::movement`]).
    arbiter: MovementArbiter,
    /// A pet reaction stance the bot set while bound to the read-only decide view, waiting for the
    /// host's apply phase to write it on the live map ([`Self::take_pending_pet_react`]). Reads see
    /// it at once, so the decide that set it does not read the old stance back.
    pending_pet_react: Option<PetReactState>,
}

/// How long a refused cast is held off: one standard global cooldown — the time a successful cast
/// would have locked the bot out of every other ability anyway, so the rest of its rotation gets a
/// full turn before the refused spell is tried again.
const CAST_REFUSAL_HOLD_MS: u64 = 1_500;

// SAFETY: `World: Send` requires this, but the raw `map_ptr` makes `NativeWorld` `!Send` by
// default. It is sound: the `NativeWorld` lives in its bot's `BotState`, owned by the per-map
// `BotHost`. `map_ptr` is only `Some` for the scope of one synchronous, await-free bind/unbind pair
// — at every `.await` point (where a tokio task could migrate threads) it is `None` (a plain `u64`
// payload). Within a pair the pointer never crosses threads: on the map thread it targets the live
// map; during the parallel decide phase (`MapBotHost::decide_cohort`) the `&mut BotState` is moved
// onto exactly one scoped worker thread, which binds `map_ptr` to a `DecideAccess` on *its own*
// stack, runs the bot, and unbinds — all before the thread ends. The pointer is therefore never
// shared or read across threads.
#[expect(unsafe_code)] // sanctioned scoped exception — see module docs
unsafe impl Send for NativeWorld {}

impl NativeWorld {
    /// An unbound world for `bot`. Bind it with [`NativeWorld::bind`] before each tick.
    #[must_use]
    pub fn new(bot: UnitHandle) -> Self {
        Self {
            map_ptr: None,
            bot,
            just_leveled: Cell::new(0),
            deferred_status: [None; BotStatusKind::COUNT],
            cast_refusals: Vec::new(),
            arbiter: MovementArbiter::default(),
            pending_pet_react: None,
        }
    }

    /// The pet reaction stance set during the decide pass, for the apply phase to write on the live
    /// map (`MapState::bot_set_pet_react_state`); `None` when there is none. Clears it.
    pub fn take_pending_pet_react(&mut self) -> Option<PetReactState> {
        self.pending_pet_react.take()
    }

    /// Record what the apply phase learned from one of this bot's intents at server time `now_ms`:
    /// a status-enum command's real `0`/`1`/`2`, or whether a recorded cast started. A refused cast
    /// is held off for [`CAST_REFUSAL_HOLD_MS`]; a started one clears any hold on that pair.
    pub fn record_intent_feedback(&mut self, feedback: BotIntentFeedback, now_ms: u64) {
        match feedback {
            BotIntentFeedback::Status(status) => self.set_deferred_status(status),
            BotIntentFeedback::Cast(CastOutcome {
                spell_id,
                target,
                started,
            }) => {
                self.cast_refusals.retain(|&(spell, unit, until)| {
                    until > now_ms && (spell, unit) != (spell_id, target)
                });
                if !started {
                    self.cast_refusals
                        .push((spell_id, target, now_ms + CAST_REFUSAL_HOLD_MS));
                }
            }
        }
    }

    /// Whether `spell` at `target` is inside a refusal hold at `now_ms`.
    fn cast_held(&self, spell: u32, target: UnitHandle, now_ms: u64) -> bool {
        self.cast_refusals
            .iter()
            .any(|&(held, unit, until)| held == spell && unit == target && now_ms < until)
    }

    /// Record that the bot just reached `level` (the host's per-tick level-up detection);
    /// [`World::bot_just_leveled`] reports it once. `&self` because it writes only the
    /// per-tick scratch `Cell`.
    pub fn set_just_leveled(&self, level: u8) {
        self.just_leveled.set(level);
    }

    /// Record the apply phase's captured status of a status-enum command, for the next decide to read.
    pub fn set_deferred_status(&mut self, status: DeferredBotStatus) {
        if let Some(slot) = self.deferred_status.get_mut(status.kind.index()) {
            *slot = Some((status.handle, status.status));
        }
    }

    /// The deferred status of `kind` for target `handle`, or the in-progress default (`1`) when there
    /// is none (or it belongs to a different node). The default keeps the tree waiting one tick for
    /// the real status rather than reading a `0` fail and blacklisting the node.
    fn deferred_status(&self, kind: BotStatusKind, handle: u64) -> u32 {
        /// The tree's "keep going" status shared by gather / skin / fishing — see `bot_status`.
        const IN_PROGRESS: u32 = 1;
        match self.deferred_status.get(kind.index()) {
            Some(&Some((h, status))) if h == handle => status,
            _ => IN_PROGRESS,
        }
    }

    /// Bind to the live map for the scope of one synchronous bot tick.
    #[expect(unsafe_code)] // sanctioned scoped exception — see module docs
    pub fn bind(&mut self, map: &mut dyn MapAccess) {
        // SAFETY: erasing the borrow's lifetime to `'static` so the `'static` `NativeWorld` can
        // hold it. Sound because `unbind` clears the pointer before `tick_bots` returns (and thus
        // before `map` is dropped), so the stored pointer never outlives the borrow it came from.
        let erased: NonNull<dyn MapAccess> = unsafe { core::mem::transmute(NonNull::from(map)) };
        self.map_ptr = Some(erased);
    }

    /// Clear the binding once the tick is done.
    pub fn unbind(&mut self) {
        self.map_ptr = None;
    }

    #[expect(unsafe_code)] // sanctioned scoped exception — see module docs
    fn access(&self) -> &dyn MapAccess {
        // SAFETY: the pointer is set by `bind` from a `&mut dyn MapAccess` that the map task
        // borrows for the whole of `tick_bots`; the bot tick is synchronous, single-threaded, and
        // re-entrancy-free, so the map outlives every `World` call here and is uniquely aliased.
        // World methods are only ever called while bound (between `bind` and `unbind`).
        unsafe {
            self.map_ptr
                .as_ref()
                .expect("NativeWorld accessed while unbound")
                .as_ref()
        }
    }

    #[expect(unsafe_code)] // sanctioned scoped exception — see module docs
    fn access_mut(&mut self) -> &mut dyn MapAccess {
        // SAFETY: as in `access` — the bound pointer is valid and uniquely aliased for the
        // duration of the synchronous tick.
        unsafe {
            self.map_ptr
                .as_mut()
                .expect("NativeWorld accessed while unbound")
                .as_mut()
        }
    }

    /// The first unit in the bot's group (the bot itself, then its co-members) whose
    /// role bitmask has `role_bit` set, per [`World::unit_role`]. `None` if none qualifies.
    fn group_role_holder(&self, role_bit: u8) -> Option<UnitHandle> {
        core::iter::once(self.bot)
            .chain(self.access().bot_group_members(self.bot))
            .find(|&unit| self.unit_role(unit) & role_bit != 0)
    }

    /// Map the seam's [`AuraInfo`] into the bot's `BotAuraInfo`, deriving `is_mine`
    /// from whether this bot cast it.
    fn to_bot_aura(&self, aura: AuraInfo) -> BotAuraInfo {
        BotAuraInfo {
            spell_id: aura.spell_id,
            duration_ms: aura.duration_ms,
            max_duration_ms: aura.max_duration_ms,
            stacks: aura.stacks,
            is_mine: aura.caster == self.bot,
            is_harmful: aura.is_harmful,
            is_passive: aura.is_passive,
        }
    }
}

// Each method reads or drives live map state through `MapAccess`; the interaction surface is being
// filled in subsystem-by-subsystem (see the module docs + the world-surface audit).
impl World for NativeWorld {
    fn movement_arbiter(&mut self) -> Option<&mut MovementArbiter> {
        Some(&mut self.arbiter)
    }

    fn bot_self(&self) -> UnitHandle {
        self.bot
    }

    fn unit_health(&self, unit: UnitHandle) -> u32 {
        self.access().unit_state(unit).map_or(0, |s| s.health)
    }

    fn unit_max_health(&self, unit: UnitHandle) -> u32 {
        self.access().unit_state(unit).map_or(0, |s| s.max_health)
    }

    fn unit_mana(&self, unit: UnitHandle) -> u32 {
        // `unit_mana` aliases the active power (rage/energy ride it via the World defaults).
        self.access().unit_state(unit).map_or(0, |s| s.power)
    }

    fn unit_max_mana(&self, unit: UnitHandle) -> u32 {
        self.access().unit_state(unit).map_or(0, |s| s.max_power)
    }

    fn unit_power_type(&self, unit: UnitHandle) -> u8 {
        self.access().unit_state(unit).map_or(0, |s| s.power_type)
    }

    fn unit_class(&self, unit: UnitHandle) -> u8 {
        self.access().unit_state(unit).map_or(0, |s| s.class)
    }

    fn unit_race(&self, unit: UnitHandle) -> u8 {
        self.access().unit_state(unit).map_or(0, |s| s.race)
    }

    fn unit_level(&self, unit: UnitHandle) -> u8 {
        self.access().unit_state(unit).map_or(0, |s| s.level)
    }

    fn get_unit_level(&self, target: UnitHandle) -> u8 {
        self.access().unit_state(target).map_or(0, |s| s.level)
    }

    fn unit_kind(&self, target: UnitHandle) -> u8 {
        // 0 other, 1 player, 2 pet, 3 critter. Player/pet come from the guid's high bits; critter
        // is the creature-type-8 (`CREATURE_TYPE_CRITTER`) check.
        let guid = ObjectGuid::from_raw(target);
        if guid.is_player() {
            1
        } else if guid.is_pet() {
            2
        } else if self
            .access()
            .unit_state(target)
            .is_some_and(|s| s.creature_type == 8)
        {
            3
        } else {
            0
        }
    }

    fn unit_team(&self, unit: UnitHandle) -> u8 {
        self.access().unit_state(unit).map_or(0, |s| s.team)
    }

    fn unit_role(&self, unit: UnitHandle) -> u8 {
        // Roles a unit's class can fill (TANK 1 | HEAL 2 | DPS 4). Vanilla has no server-side
        // role field and specs aren't server-known, so this is the class-capability heuristic
        // the bot group logic keys off (group_get_tank/healer scan these bits).
        const TANK: u8 = 1;
        const HEAL: u8 = 2;
        const DPS: u8 = 4;
        match self.unit_class(unit) {
            0 => 0,                      // absent / unknown
            1 => TANK | DPS,             // Warrior
            2 | 11 => TANK | HEAL | DPS, // Paladin, Druid
            5 | 7 => HEAL | DPS,         // Priest, Shaman
            _ => DPS,                    // Hunter, Rogue, Mage, Warlock
        }
    }

    fn unit_combo_points(&self, unit: UnitHandle) -> u8 {
        self.access().unit_combo_points(unit)
    }

    fn unit_shapeshift_form(&self, unit: UnitHandle) -> u8 {
        self.access()
            .unit_state(unit)
            .map_or(0, |s| s.shapeshift_form)
    }

    fn unit_position(&self, unit: UnitHandle) -> BotPosition {
        // An absent unit (e.g. a target that despawned mid-tick) falls back to the BOT'S OWN
        // position, not world origin. A movement/facing node that reads a ghost target then computes
        // a zero-distance no-op (stay put) instead of gliding the bot to `(0,0,0)` — the absent-unit
        // origin trap. (`self.bot` is resident during its own tick; if it too is absent, default.)
        let access = self.access();
        let (x, y, z, o) = access
            .unit_position(unit)
            .or_else(|| access.unit_position(self.bot))
            .unwrap_or_default();
        BotPosition {
            x,
            y,
            z,
            o,
            map_id: access.map_id(),
        }
    }

    fn unit_is_alive(&self, unit: UnitHandle) -> bool {
        self.access().unit_is_alive(unit)
    }

    fn nav_can_pathfind_to(&mut self, x: f32, y: f32, z: f32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_can_pathfind_to(bot, x, y, z)
    }

    fn find_travel_dests(
        &self,
        purpose_flags: u32,
        max_range: f32,
        max_results: u32,
    ) -> playerbot_world::TravelDestList {
        self.find_travel_dests_at_level(
            purpose_flags,
            max_range,
            max_results,
            self.get_unit_level(self.bot),
        )
    }

    fn find_travel_dests_at_level(
        &self,
        purpose_flags: u32,
        max_range: f32,
        max_results: u32,
        level: u8,
    ) -> playerbot_world::TravelDestList {
        let pos = self.unit_position(self.bot);
        crate::travel::find_for_class(
            purpose_flags,
            pos.map_id,
            pos.x,
            pos.y,
            max_range,
            max_results,
            level,
            self.unit_team(self.bot),
            self.unit_class(self.bot),
        )
        .into()
    }

    fn unit_is_ghost(&self, unit: UnitHandle) -> bool {
        self.access().unit_state(unit).is_some_and(|s| s.is_ghost)
    }

    fn unit_on_taxi(&self, unit: UnitHandle) -> bool {
        self.access().unit_on_taxi(unit)
    }

    fn unit_in_combat(&self, unit: UnitHandle) -> bool {
        self.access().unit_in_combat(unit)
    }

    fn unit_is_casting(&self, unit: UnitHandle) -> bool {
        self.access().unit_cast(unit).is_some()
    }

    fn unit_is_moving(&self, unit: UnitHandle) -> bool {
        self.access().unit_is_moving(unit)
    }

    fn unit_is_channeling(&self, unit: UnitHandle) -> bool {
        self.access().unit_is_channeling(unit)
    }

    fn unit_casting_spell_id(&self, unit: UnitHandle) -> u32 {
        self.access().unit_cast(unit).map_or(0, |(spell, _)| spell)
    }

    fn unit_casting_progress(&self, unit: UnitHandle) -> f32 {
        self.access()
            .unit_cast(unit)
            .map_or(0.0, |(_, progress)| progress)
    }

    fn unit_current_target(&self, unit: UnitHandle) -> UnitHandle {
        self.access().unit_target(unit)
    }

    fn unit_name(&self, unit: UnitHandle) -> String {
        self.access().unit_name(unit)
    }

    fn unit_aura_state_mask(&self, unit: UnitHandle) -> u32 {
        self.access().unit_aura_state_mask(unit)
    }

    fn unit_npc_entry(&self, unit: UnitHandle) -> u32 {
        self.access().unit_state(unit).map_or(0, |s| s.npc_entry)
    }

    fn unit_is_mounted(&self, unit: UnitHandle) -> bool {
        self.access().unit_is_mounted(unit)
    }

    fn is_mounted(&self) -> bool {
        self.access().unit_is_mounted(self.bot)
    }

    fn has_pet(&self) -> bool {
        self.access().bot_has_pet(self.bot)
    }

    fn pet_is_alive(&self) -> bool {
        self.access().bot_pet_is_alive(self.bot)
    }

    fn pet_handle(&self) -> UnitHandle {
        self.access().bot_pet_handle(self.bot)
    }

    fn unit_pet_handle(&self, owner: UnitHandle) -> UnitHandle {
        // `bot_pet_handle` resolves the active combat pet of any owner guid (it just looks up
        // `controlled.active_pet_of`), so reuse it for an arbitrary party member, not only the bot.
        self.access().bot_pet_handle(owner)
    }

    fn pet_health_pct(&self) -> u8 {
        self.access().bot_pet_health_pct(self.bot)
    }

    fn pet_attack(&mut self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_pet_attack(bot, target)
    }

    fn pet_react_state(&self) -> Option<PetReactState> {
        let live = self.access().bot_pet_react_state(self.bot)?;
        Some(
            self.pending_pet_react
                .unwrap_or(PetReactState::from_raw(live)),
        )
    }

    fn set_pet_react_state(&mut self, state: PetReactState) -> bool {
        let bot = self.bot;
        if let Some(live) = self.access_mut().live_map_state() {
            return live.bot_set_pet_react_state(bot, state.raw());
        }
        // The decide view cannot write: the host applies the stance on the live map in its apply
        // phase. A petless bot has nothing to set.
        if self.access().bot_pet_react_state(bot).is_none() {
            return false;
        }
        self.pending_pet_react = Some(state);
        true
    }

    fn cast_pet_spell(&mut self, spell_id: SpellId, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_pet_cast_spell(bot, spell_id.raw(), target)
    }

    fn revive_pet(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_revive_pet(bot)
    }

    fn bot_use_hearthstone(&mut self) -> bool {
        // The Hearthstone item; its on-use spell teleports the bot to its home bind.
        const HEARTHSTONE: u32 = 6948;
        let bot = self.bot;
        self.access_mut().bot_use_item(bot, HEARTHSTONE, bot)
    }

    fn summon_to_player(&mut self, requester_guid: u64) -> bool {
        let bot = self.bot;
        self.access_mut().bot_summon_to_player(bot, requester_guid)
    }

    fn feed_pet(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_feed_pet(bot)
    }

    fn share_quest(&mut self, quest_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_share_quest(bot, quest_id)
    }

    fn release_spirit(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_release_spirit(bot)
    }

    fn reclaim_corpse(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_reclaim_corpse(bot)
    }

    fn ghost_hearth(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_ghost_hearth(bot)
    }

    fn accept_resurrect(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_resurrect(bot)
    }

    fn get_corpse_position(&self) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_corpse_position(self.bot)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn corpse_location(&self) -> Option<BotPosition> {
        self.access()
            .player_corpse_location(self.bot)
            .map(|(map_id, x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn bot_graveyard_position(&self) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_graveyard_position(self.bot)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn knows_spell(&self, spell_id: SpellId) -> bool {
        self.access()
            .bot_spell_ids(self.bot)
            .contains(&spell_id.raw())
    }

    fn highest_known_rank(&self, spell_id: SpellId) -> SpellId {
        SpellId(
            self.access()
                .bot_highest_known_rank(self.bot, spell_id.raw()),
        )
    }

    fn has_gathering_skill(&self) -> bool {
        // Herbalism / Mining / Skinning skill lines. upstream: the gathering-profession check.
        const HERBALISM: u32 = 182;
        const MINING: u32 = 186;
        const SKINNING: u32 = 393;
        let map = self.access();
        map.bot_has_skill(self.bot, HERBALISM)
            || map.bot_has_skill(self.bot, MINING)
            || map.bot_has_skill(self.bot, SKINNING)
    }

    fn get_spell_craft_item(&self, spell_id: u32) -> u32 {
        // The item a `SPELL_EFFECT_CREATE_ITEM` (24) tradeskill spell produces. upstream:
        // `SpellEntry::EffectItemType` at the create-item effect.
        const EFFECT_CREATE_ITEM: u32 = 24;
        self.access().bot_spell_info(spell_id).map_or(0, |info| {
            info.effect
                .iter()
                .zip(info.effect_item_type.iter())
                .find(|(effect, _)| **effect == EFFECT_CREATE_ITEM)
                .map_or(0, |(_, item)| *item)
        })
    }

    fn get_player_position(&self, player_guid: u64) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .unit_position(player_guid)
            .map(|(x, y, z, o)| BotPosition { x, y, z, o, map_id })
    }

    fn unit_creature_type(&self, unit: UnitHandle) -> u8 {
        self.access()
            .unit_state(unit)
            .map_or(0, |s| s.creature_type)
    }

    fn bot_group_members(&self) -> UnitList {
        self.access().bot_group_members(self.bot).into()
    }

    fn bot_group_size(&self) -> u8 {
        self.access().bot_group_size(self.bot)
    }

    fn bot_instance_id(&self) -> u32 {
        self.access().instance_id()
    }

    fn bot_zone_id(&self) -> u32 {
        self.access().unit_zone_id(self.bot)
    }

    fn bot_area_id(&self) -> u32 {
        self.access().unit_area_id(self.bot)
    }

    fn bot_area_level(&self) -> i32 {
        self.access().unit_area_level(self.bot)
    }

    fn bot_server_time_ms(&self) -> u64 {
        self.access().now_ms()
    }

    fn bot_is_leader(&self) -> bool {
        self.access().bot_is_leader(self.bot)
    }

    fn bot_group_leader(&self) -> Option<UnitHandle> {
        self.access()
            .bot_group_context(self.bot)
            .map(|context| context.leader)
    }

    fn bot_group_master(&self) -> Option<UnitHandle> {
        self.access().bot_group_master(self.bot)
    }

    fn bot_real_player_master(&self) -> Option<UnitHandle> {
        self.access().bot_real_player_master(self.bot)
    }

    fn bot_human_player_nearby(&self, range: f32) -> bool {
        self.access().bot_human_player_nearby(self.bot, range)
    }

    fn human_player_near_point(&self, x: f32, y: f32, range: f32) -> bool {
        let r_sq = range * range;
        self.access()
            .human_player_positions()
            .iter()
            .any(|&(hx, hy, _)| (hx - x).powi(2) + (hy - y).powi(2) <= r_sq)
    }

    fn bot_subgroup(&self) -> u8 {
        self.access().bot_subgroup(self.bot)
    }

    fn bot_is_raid_group(&self) -> bool {
        self.access().bot_is_raid(self.bot)
    }

    fn find_dead_party_member(&self) -> Option<UnitHandle> {
        // A group-mate that is dead AND actually PRESENT on the bot's map (resurrectable here).
        //
        // The presence gate is essential: `unit_is_alive` is `map.get(guid).is_some_and(is_alive)`, so
        // a member ABSENT from this map's mirror (on another map/continent) reads as "not alive". Without
        // the gate, a follower on a different continent than its master sees the master — alive, just
        // off-map — as a "dead party member" and casts Resurrection at him every tick, targetless, into
        // the void. A bot never moves mid-cast, so the loop FREEZES it in place and it never travels to
        // the master. `unit_distance` returns `None` when either unit is off this map, so `Some(_)` means
        // "resolvable on the bot's own map"; only then does the dead-state check apply.
        let bot = self.bot;
        let access = self.access();
        access.bot_group_members(bot).into_iter().find(|&member| {
            access.unit_distance(bot, member).is_some() && !access.unit_is_alive(member)
        })
    }

    fn accept_group_invite(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_accept_invite(bot)
    }

    fn note_group_joined(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_clear_raid_binds_on_group_join(bot);
    }

    fn master_location(&self) -> Option<(u32, BotPosition)> {
        let (map_id, x, y, z) = self.access().bot_master_location(self.bot)?;
        Some((
            map_id,
            BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            },
        ))
    }

    fn bot_notices(&self, after: u64) -> Vec<playerbot_world::BotNotice> {
        use playerbot_world::{BotNotice, BotNoticeKind};
        use world_core::bot_host::{
            BOT_NOTICE_REFUSED, BOT_NOTICE_TOO_FAR, BOT_NOTICE_WAIT_FOR_ME,
        };
        self.access()
            .bot_notices(self.bot, after)
            .into_iter()
            .filter_map(|(seq, kind, to, text)| {
                let kind = match kind {
                    BOT_NOTICE_REFUSED => BotNoticeKind::Refused,
                    BOT_NOTICE_TOO_FAR => BotNoticeKind::TooFar,
                    BOT_NOTICE_WAIT_FOR_ME => BotNoticeKind::WaitForMe,
                    _ => return None,
                };
                Some(BotNotice {
                    seq,
                    kind,
                    to,
                    text,
                })
            })
            .collect()
    }

    fn master_follow_aim(&self) -> Option<playerbot_world::FollowAim> {
        use playerbot_world::FollowAim;
        use world_core::bot_host::{
            FOLLOW_AIM_CORPSE, FOLLOW_AIM_LEADER_DESTINATION, FOLLOW_AIM_TAXI_END,
        };
        let (kind, map_id, x, y, z) = self.access().bot_master_follow_aim(self.bot)?;
        let pos = BotPosition {
            x,
            y,
            z,
            o: 0.0,
            map_id,
        };
        match kind {
            FOLLOW_AIM_CORPSE => Some(FollowAim::Corpse(pos)),
            FOLLOW_AIM_TAXI_END => Some(FollowAim::TaxiEnd(pos)),
            FOLLOW_AIM_LEADER_DESTINATION => Some(FollowAim::LeaderDestination(pos)),
            _ => None,
        }
    }

    fn invite_to_group(&mut self, target_guid: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_invite(bot, target_guid)
    }

    fn leave_group(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_leave(bot)
    }

    fn give_leader(&mut self, target_guid: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_set_leader(bot, target_guid)
    }

    fn accept_ready_check(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_accept_ready_check(bot)
    }

    fn group_set_target_icon(&mut self, target: UnitHandle, icon: u8) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_group_set_raid_target(bot, target, icon)
    }

    fn group_say(&mut self, msg: &str, warning: bool) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_say(bot, msg, warning)
    }

    fn start_ready_check(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_start_ready_check(bot)
    }

    fn bot_in_guild(&self) -> bool {
        self.access().bot_guild(self.bot).is_some()
    }

    fn bot_pending_guild_invite(&self) -> Option<u32> {
        self.access().bot_pending_guild_invite(self.bot)
    }

    fn bot_accept_guild_invite(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_guild_invite(bot)
    }

    fn bot_guild_invite(&mut self, name: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_invite(bot, name)
    }

    fn bot_guild_promote(&mut self, name: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_promote(bot, name)
    }

    fn bot_guild_demote(&mut self, name: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_demote(bot, name)
    }

    fn bot_guild_remove(&mut self, name: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_remove(bot, name)
    }

    fn bot_guild_set_leader(&mut self, name: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_set_leader(bot, name)
    }

    fn bot_is_guild_leader(&self) -> bool {
        // rank 0 = GR_GUILDMASTER.
        self.access()
            .bot_guild(self.bot)
            .is_some_and(|(_, rank)| rank == 0)
    }

    fn bot_guild_id(&self) -> u32 {
        self.access()
            .bot_guild(self.bot)
            .map_or(0, |(guild_id, _)| guild_id)
    }

    fn bot_durability_pct(&self) -> u8 {
        self.access().bot_durability_pct(self.bot)
    }

    fn bot_lowest_item_durability_pct(&self) -> u8 {
        self.access().bot_lowest_item_durability_pct(self.bot)
    }

    fn bot_bag_space_pct(&self) -> u8 {
        self.access().bot_bag_space_pct(self.bot)
    }

    fn bot_equip_gear_score(&self) -> u32 {
        self.access().bot_equip_gear_score(self.bot)
    }

    fn bot_is_overworld(&self) -> bool {
        self.access().is_overworld()
    }

    fn bot_raid_target_icon(&self, icon: u8) -> UnitHandle {
        self.access().bot_raid_target(self.bot, icon)
    }

    fn bot_map_name_lower(&self) -> String {
        self.access().map_name_lower()
    }

    fn bot_area_name_lower(&self) -> String {
        self.access().area_name_lower(self.bot)
    }

    fn bot_zone_and_area_names(&self) -> (String, String) {
        self.access().zone_and_area_names(self.bot)
    }

    fn bot_guild_name(&self) -> String {
        self.access()
            .bot_guild_names(self.bot)
            .map(|(name, _)| name)
            .unwrap_or_default()
    }

    fn bot_guild_rank_name(&self) -> String {
        self.access()
            .bot_guild_names(self.bot)
            .map(|(_, rank_name)| rank_name)
            .unwrap_or_default()
    }

    fn bot_give_shared_item(&mut self, receiver: UnitHandle, item_id: u32, amount: u32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_give_shared_item(bot, receiver, item_id, amount)
    }

    fn bot_pending_trade_offer(&self) -> Option<playerbot_world::BotTradeOffer> {
        self.access().bot_pending_trade_offer(self.bot).map(
            |(trader, trader_money, bot_money, has_items)| playerbot_world::BotTradeOffer {
                trader,
                trader_money,
                bot_money,
                has_items,
            },
        )
    }

    fn bot_accept_trade_add_discount(&mut self, trader: u64, delta: i32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_accept_trade_add_discount(bot, trader, delta)
    }

    fn bot_current_quest_ids(&self) -> OwnedList<u32> {
        self.access().bot_quest_ids(self.bot).into()
    }

    fn bot_incomplete_quest_req_items(&self) -> OwnedList<(u32, u32)> {
        self.access()
            .bot_incomplete_quest_req_items(self.bot)
            .into()
    }

    fn is_quest_objective_creature(&self, entry: u32) -> bool {
        self.access().is_quest_objective_creature(self.bot, entry)
    }

    fn find_dispellable_target(&self, dispel_mask: u8) -> Option<(UnitHandle, SpellId)> {
        let cfg = playerbot::config::get();
        self.access()
            .find_dispellable_target(
                self.bot,
                dispel_mask,
                cfg.spell_distance,
                cfg.dispel_aura_duration,
            )
            .map(|(member, spell)| (member, SpellId(spell)))
    }

    fn bot_max_repair_cost(&self) -> u32 {
        self.access().bot_max_repair_cost(self.bot)
    }

    fn bot_repair_bill(&self) -> u32 {
        self.access().bot_repair_bill(self.bot)
    }

    fn bot_cheapest_repair(&self) -> u32 {
        self.access().bot_cheapest_repair(self.bot)
    }

    fn bot_spell_gives_skill_up(&self, spell_id: u32) -> bool {
        self.access().bot_spell_gives_skill_up(self.bot, spell_id)
    }

    fn bot_train_cost(&self, trainer_type: u8) -> u32 {
        self.access().bot_train_cost(self.bot, trainer_type)
    }

    fn learn_trainer_recipes(&mut self) -> u32 {
        let bot = self.bot;
        self.access_mut().bot_learn_all_trainer_recipes(bot)
    }

    fn bot_smallest_bag_size(&self) -> u32 {
        self.access().bot_smallest_bag_size(self.bot)
    }

    fn bot_sell_multiplier(&self) -> u32 {
        self.access().bot_sell_multiplier_read(self.bot)
    }

    fn bot_just_leveled(&self) -> u8 {
        // Reports the level-up once: take() returns the stored level and resets to 0.
        self.just_leveled.take()
    }

    fn has_aura(&self, unit: UnitHandle, spell_id: SpellId) -> bool {
        self.access().unit_aura(unit, spell_id.raw()).is_some()
    }

    fn get_aura(&self, unit: UnitHandle, spell_id: SpellId) -> Option<BotAuraInfo> {
        self.access()
            .unit_aura(unit, spell_id.raw())
            .map(|aura| self.to_bot_aura(aura))
    }

    fn get_auras(&self, unit: UnitHandle) -> AuraList {
        self.access()
            .unit_auras(unit)
            .into_iter()
            .map(|aura| self.to_bot_aura(aura))
            .collect::<Vec<_>>()
            .into()
    }

    fn get_threat_list(&self, target_unit: UnitHandle) -> ThreatList {
        self.access()
            .unit_threat_list(target_unit)
            .into_iter()
            .map(|(unit, threat)| BotThreatEntry {
                unit,
                threat,
                // The list is already filtered to living units present on the map;
                // per-entry taunt state isn't tracked separately on the map.
                is_online: true,
                is_taunted: false,
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn get_unit_threat(&self, target_unit: UnitHandle, from_unit: UnitHandle) -> f32 {
        self.access().unit_threat_from(target_unit, from_unit)
    }

    fn unit_is_fleeing(&self, unit: UnitHandle) -> bool {
        self.access().unit_is_fleeing(unit)
    }

    fn unit_distance(&self, target: UnitHandle) -> f32 {
        // Absent target reads as unreachably far, not "on top of me" (0.0).
        self.access()
            .unit_distance(self.bot, target)
            .unwrap_or(f32::MAX)
    }

    fn can_cast(&self, spell_id: SpellId, target: UnitHandle) -> bool {
        // The snapshot's `CanCastSpell` (caster readiness + target, LoS, range, power, reagents),
        // and not while the live map's last answer to this exact cast was a refusal.
        !self.cast_held(spell_id.raw(), target, self.access().now_ms())
            && self.access().can_cast(self.bot, spell_id.raw(), target)
    }

    fn cast_recently_refused(&self, spell_id: SpellId) -> bool {
        let now = self.access().now_ms();
        self.cast_refusals
            .iter()
            .any(|&(held, _, until)| held == spell_id.raw() && now < until)
    }

    fn spell_gcd_ms(&self, spell_id: SpellId) -> u32 {
        self.access().spell_gcd_ms(spell_id.raw())
    }

    fn spell_cooldown_ms(&self, spell_id: SpellId) -> u32 {
        self.access().spell_cooldown_ms(self.bot, spell_id.raw())
    }

    fn spell_max_range(&self, spell_id: SpellId) -> f32 {
        self.access().spell_max_range(spell_id.raw())
    }

    fn has_los(&self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access().has_line_of_sight(bot, target)
    }

    fn get_nearby_enemies(&self, range: f32) -> UnitList {
        self.access().units_near(self.bot, range, true).into()
    }

    fn get_attackers(&self) -> UnitList {
        // The units attacking THIS bot — a reverse combat scan. (Not `unit_threat_list(self.bot)`,
        // which reads the bot's own threat-holder list: a player is never a threat holder, so that
        // is always empty and the bot would never react to being attacked.)
        self.access().bot_attackers(self.bot).into()
    }

    fn interrupt_own_cast(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_interrupt_own_cast(bot)
    }

    fn bot_is_behind(&self, target: UnitHandle) -> bool {
        self.access().bot_is_behind_target(self.bot, target)
    }

    fn bot_is_at_flank(&self, target: UnitHandle) -> bool {
        self.access().bot_is_at_flank_of(self.bot, target)
    }

    fn can_attack(&self, target: UnitHandle) -> bool {
        self.access().bot_can_attack(self.bot, target)
    }

    fn is_attackable(&self, target: UnitHandle) -> bool {
        self.access().bot_is_attackable(self.bot, target)
    }

    fn is_unit_cc(&self, target: UnitHandle) -> bool {
        self.access().bot_unit_is_cc(target)
    }

    fn is_casting_interruptible(&self, target: UnitHandle) -> bool {
        self.access().bot_unit_casting_interruptible(target)
    }

    fn is_casting_positive(&self, target: UnitHandle) -> bool {
        self.access().bot_unit_casting_positive(target)
    }

    fn unit_bounding_radius(&self, target: UnitHandle) -> f32 {
        self.access().bot_unit_bounding_radius(target)
    }

    fn cannibalize_corpse_nearby(&self) -> bool {
        self.access().bot_cannibalize_corpse_nearby(self.bot)
    }

    fn party_member_lacking_item(&self, item_ids: &[u32], range: f32) -> UnitHandle {
        self.access()
            .bot_party_member_lacking_item(self.bot, item_ids, range)
    }

    fn unit_creature_rank(&self, target: UnitHandle) -> u8 {
        self.access().bot_unit_creature_rank(target)
    }

    fn unit_pack_mates(&self, target: UnitHandle) -> playerbot_world::UnitList {
        self.access().bot_unit_pack_mates(target).into()
    }

    fn unit_aggro_reach(&self, unit: UnitHandle) -> f32 {
        self.access().bot_unit_aggro_reach(self.bot, unit)
    }

    fn self_under_water(&self) -> bool {
        self.access().bot_under_water(self.bot)
    }

    fn aggro_units_near(&self, x: f32, y: f32, z: f32, radius: f32) -> UnitList {
        self.access()
            .bot_aggro_units_near(self.bot, x, y, z, radius)
            .into()
    }

    fn safe_spot_near(
        &self,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        margin: f32,
    ) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_safe_spot_near(self.bot, x, y, z, radius, margin)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn rebind_home_at_inn(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_rebind_home_at_inn(bot)
    }

    fn activate_area_trigger_here(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_activate_area_trigger_here(bot)
    }

    fn reveal_gathering_node(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_reveal_gathering_node(bot)
    }

    fn clear_unneeded_at_war(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_clear_unneeded_at_war(bot)
    }

    fn find_food_drink_in_bags(&self, category: u32) -> ItemId {
        ItemId(self.access().bot_find_food_drink(self.bot, category))
    }

    fn bot_died_to_player(&self) -> bool {
        self.access().bot_died_to_player(self.bot)
    }

    fn food_drink_count(&self, category: u32) -> u32 {
        self.access().bot_food_drink_count(self.bot, category)
    }

    fn vendor_food_drink(&self, vendor: UnitHandle, category: u32) -> Option<(u32, u32, u32)> {
        self.access()
            .bot_vendor_food_drink(self.bot, vendor, category)
    }

    fn class_trainer_near(&self, range: f32) -> Option<UnitHandle> {
        self.access().bot_class_trainer_near(self.bot, range)
    }

    fn train_at(&mut self, trainer: UnitHandle, reserve: u32) -> u32 {
        let bot = self.bot;
        self.access_mut().bot_train_at(bot, trainer, reserve)
    }

    fn find_potion_in_bags(&self, category: u8) -> ItemId {
        ItemId(self.access().bot_find_potion_in_bags(self.bot, category))
    }

    fn bot_buff_items(&self) -> Vec<(u8, u32)> {
        self.access().bot_buff_items(self.bot)
    }

    fn bot_collectables_near(&self, range: f32) -> Vec<(u64, u32, String, f32)> {
        self.access().bot_collectables_near(self.bot, range)
    }

    fn get_nearby_lootable(&self, range: f32) -> UnitList {
        self.access()
            .bot_lootable_corpses_near(self.bot, range)
            .into()
    }

    fn get_nearby_gatherables(&self, range: f32) -> GatherableList {
        self.access().bot_gatherables_near(self.bot, range).into()
    }

    fn get_nearby_skinnables(&self, range: f32) -> GatherableList {
        self.access().bot_skinnables_near(self.bot, range).into()
    }

    fn is_indoor(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_is_indoor(bot)
    }

    fn active_escort_npc(&self) -> UnitHandle {
        self.access().bot_active_escort_npc(self.bot)
    }

    fn resolve_player_by_name(&self, name: &str) -> UnitHandle {
        self.access().bot_resolve_player_by_name(name)
    }

    fn get_unit_with_raid_icon(&self, icon: u8) -> Option<UnitHandle> {
        match self.access().bot_unit_with_raid_icon(self.bot, icon) {
            0 => None,
            guid => Some(guid),
        }
    }

    fn use_spirit_healer(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_use_spirit_healer(bot)
    }

    fn use_meeting_stone(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_use_meeting_stone(bot)
    }

    fn start_fishing(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_start_fishing(bot)
    }

    fn update_fishing(&mut self) -> u32 {
        // Deferred like `gather_node` (no target handle — one fishing action per bot).
        let bot = self.bot;
        self.access_mut().bot_update_fishing(bot);
        self.deferred_status(BotStatusKind::Fishing, 0)
    }

    fn has_taxi_route_to(&self, dest_map: u32, x: f32, y: f32, z: f32) -> bool {
        self.access()
            .bot_has_taxi_route_to(self.bot, dest_map, x, y, z)
    }

    fn city_elevator_travel(&mut self, x: f32, y: f32, z: f32) -> (u8, Option<BotPosition>) {
        let bot = self.bot;
        let map_id = self.access().map_id();
        let (state, landing) = self.access_mut().bot_city_elevator_travel(bot, x, y, z);
        (
            state,
            landing.map(|(lx, ly, lz)| BotPosition {
                x: lx,
                y: ly,
                z: lz,
                o: 0.0,
                map_id,
            }),
        )
    }

    fn take_taxi_toward(&mut self, dest_map: u32, x: f32, y: f32, z: f32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_take_taxi_toward(bot, dest_map, x, y, z)
    }

    fn set_travel_target(&mut self, map: u32, x: f32, y: f32, z: f32) {
        if self.movement_intercept(MoveGoal::Travel { map, x, y, z }) {
            return;
        }
        let bot = self.bot;
        self.access_mut().bot_set_travel_target(bot, map, x, y, z);
    }

    fn clear_travel_target(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_clear_travel_target(bot);
    }

    fn travel_target_active(&self) -> bool {
        self.access().bot_travel_active(self.bot)
    }

    fn travel_route_exists(&self, map: u32) -> bool {
        self.access().bot_travel_route_exists(self.bot, map)
    }

    #[cfg(feature = "bot-debug")]
    fn travel_route(&self) -> Option<playerbot_world::BotTravelRoute> {
        // Inspection-overlay read (design D32): the core job flattened through the seam.
        self.access()
            .bot_travel_route(self.bot)
            .map(|route| playerbot_world::BotTravelRoute {
                dest_map: route.dest_map,
                dest: route.dest,
                waypoints: route.waypoints,
                leg: route.leg,
            })
    }

    #[cfg(feature = "bot-debug")]
    fn unit_move_path(&self, unit: UnitHandle) -> Vec<(f32, f32, f32)> {
        self.access().unit_move_path(unit)
    }

    fn accept_bg_invite(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_bg_invite(bot)
    }

    fn get_bg_objective(&self) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_nearest_bg_objective(self.bot, f32::MAX)
            .map(|(_, x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn bot_wsg_carry_home(&self) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_wsg_carry_home(self.bot)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn bot_bg_valid_nodes(&self, role: u8) -> Vec<(u32, BotPosition)> {
        let map_id = self.access().map_id();
        self.access()
            .bot_bg_valid_nodes(self.bot, role)
            .into_iter()
            .map(|(index, x, y, z)| {
                (
                    index,
                    BotPosition {
                        x,
                        y,
                        z,
                        o: 0.0,
                        map_id,
                    },
                )
            })
            .collect()
    }

    fn bot_wsg_flag_carrier_target(&self, supporter: bool) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_wsg_flag_carrier_target(self.bot, supporter)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn bot_av_endgame_target(&self, role: u8) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_av_endgame_target(self.bot, role)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn capture_bg_objective(&mut self) -> bool {
        let bot = self.bot;
        // Within interaction reach of an objective gameobject.
        let objective = self.access().bot_nearest_bg_objective(bot, 10.0);
        match objective {
            Some((go, ..)) => self.access_mut().bot_use_gameobject(bot, go),
            None => false,
        }
    }

    fn buy_quest_items(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_buy_quest_items(bot)
    }

    fn accept_summon(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_summon(bot)
    }

    fn pending_summoner(&self) -> Option<(UnitHandle, bool)> {
        self.access().bot_pending_summoner(self.bot)
    }

    fn meeting_stones(&self) -> std::sync::Arc<[playerbot_world::MeetingStone]> {
        crate::meeting_stones::all()
    }

    fn lfg_board(&self) -> std::sync::Arc<playerbot_world::LfgBoard> {
        playerbot::lfg::board::current()
    }

    fn lfg_join(&mut self, area_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_lfg_join(bot, area_id)
    }

    fn lfg_leave(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_lfg_leave(bot)
    }

    fn join_group_of(&mut self, leader: UnitHandle, convert_to_raid: bool) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_join_group_of(bot, leader, convert_to_raid)
    }

    fn request_group_need(&mut self, need: playerbot_world::GroupNeedRequest) -> bool {
        // The bot arrives near where the human stands now, on the human's side.
        let Some((x, y, z, _)) = self.access().unit_position(need.human) else {
            return false;
        };
        let map_id = self.access().map_id();
        let alliance = self.unit_team(need.human) == 0;
        self.access_mut()
            .bot_request_group_need(world_core::bot_host::GroupNeed {
                human: need.human,
                role: need.role,
                min_level: need.min_level,
                max_level: need.max_level,
                alliance,
                near: (map_id, x, y, z),
                area_id: need.area_id,
            })
    }

    fn meeting_stone_summon(&mut self, summonee: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_meeting_stone_summon(bot, summonee)
    }

    fn player_party(&self, player: UnitHandle) -> Option<playerbot_world::PartyView> {
        self.access()
            .bot_group_context(player)
            .map(|context| playerbot_world::PartyView {
                leader: context.leader,
                members: context.members,
                is_raid: context.is_raid,
            })
    }

    fn unit_spec_tab(&self, unit: UnitHandle) -> Option<u32> {
        self.access().bot_get_spec_tab(unit)
    }

    fn unit_is_bot(&self, unit: UnitHandle) -> bool {
        self.access().unit_is_bot(unit)
    }

    fn bot_jump(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_jump(bot)
    }

    fn bot_mount_special_anim(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_mount_special_anim(bot)
    }

    fn bot_summon_marker_creature(
        &mut self,
        entry: u32,
        x: f32,
        y: f32,
        z: f32,
        o: f32,
        despawn_ms: u32,
        scale: f32,
    ) {
        let bot = self.bot;
        self.access_mut()
            .bot_summon_marker_creature(bot, entry, x, y, z, o, despawn_ms, scale);
    }

    fn auto_equip_upgrades(&mut self) -> u32 {
        let bot = self.bot;
        // Spec-aware equip scoring. world-core owns the equip decision but
        // cannot depend on the itempool scorer that lives in this crate (crate
        // boundary), so the host derives the bot's stable spec once and scores
        // every carried + equipped gear entry BiS-first / stat-weight-second,
        // then hands the (entry, score) table to the equip op via the intent.
        // An entry the host does not score (stat-less item, or itempool not yet
        // built) gets 0 and world-core falls back to its (quality, item level)
        // tiebreaker — the pre-spec behaviour, so no-stat items never regress.
        // upstream: replaces the (quality, itemlevel)-only ordering with
        // `RandomItemMgr::CalculateStatWeight` spec scoring at the equip site.
        let guid_low = ObjectGuid::from_raw(bot).counter();
        let spec_id = playerbot::itempool::bis::resolve_spec_id(guid_low);
        let mut entries: Vec<u32> = self
            .access()
            .bot_items_in_section(bot, 0)
            .into_iter()
            .chain(self.access().bot_items_in_section(bot, 1))
            .map(|row| row.item_id)
            .collect();
        entries.sort_unstable();
        entries.dedup();
        let scores: Vec<(u32, u64)> = entries
            .into_iter()
            .map(|entry| {
                (
                    entry,
                    playerbot::itempool::bis::equip_score(guid_low, entry, spec_id),
                )
            })
            .collect();
        self.access_mut().bot_auto_equip_upgrades(bot, scores)
    }

    fn bot_inventory_version(&self) -> (u64, u32) {
        self.access().bot_inventory_version(self.bot)
    }

    fn equip_better_bags(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_equip_better_bags(bot)
    }

    fn bot_write_log_file(&self, name: &str, body: &str) -> bool {
        let Some(path) = bot_data_path(name) else {
            return false;
        };
        std::fs::create_dir_all(BOT_DATA_DIR).is_ok() && std::fs::write(path, body).is_ok()
    }

    fn bot_read_log_file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(bot_data_path(name)?).ok()
    }

    fn random_u32(&self, min: u32, max: u32) -> u32 {
        // The host global RNG — a `&self` external-I/O method (A4b: only map/character mutation is
        // `&mut self`). The trait default returns 0, which silently de-randomizes the whole factory
        // (talents/skills/professions) and ~36 AI roll sites; this override is what actually makes a
        // "random" bot random. Inclusive `[min, max]`, guarding an inverted range so `random_range`
        // cannot panic. upstream: CMaNGOS `urand(min, max)`.
        rand::rng().random_range(min..=max.max(min))
    }

    fn mount_up(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_mount_up(bot)
    }

    fn dismount(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_dismount(bot)
    }

    fn get_pending_roll_count(&self) -> u32 {
        self.access().bot_pending_roll_count(self.bot)
    }

    fn cast_loot_roll(&mut self, vote: u8) -> bool {
        let bot = self.bot;
        self.access_mut().bot_cast_loot_roll(bot, vote)
    }

    fn bot_pending_roll_items(&self) -> OwnedList<playerbot_world::BotPendingRoll> {
        self.access()
            .bot_pending_roll_items(self.bot)
            .into_iter()
            .map(
                |(corpse_guid, slot, item_id)| playerbot_world::BotPendingRoll {
                    corpse_guid,
                    slot,
                    item_id,
                },
            )
            .collect::<Vec<_>>()
            .into()
    }

    fn vote_loot_roll(&mut self, corpse_guid: u64, slot: u8, vote: u8) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_vote_loot_roll(bot, corpse_guid, slot, vote)
    }

    fn auto_loot_roll(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_auto_loot_roll(bot)
    }

    fn auto_shoot(&mut self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_auto_shoot(bot, target)
    }

    fn potion_cooldown_ready(&self) -> bool {
        self.access().bot_potion_cooldown_ready(self.bot)
    }

    fn get_durability_pct(&self) -> f32 {
        f32::from(self.access().bot_durability_pct(self.bot)) / 100.0
    }

    fn reputation_rank(&self, faction_id: u32) -> u8 {
        self.access().bot_reputation_rank(self.bot, faction_id)
    }

    fn pet_happiness(&self) -> u8 {
        self.access().bot_pet_happiness(self.bot)
    }

    fn add_aura(&mut self, spell_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_add_aura(bot, spell_id)
    }

    fn remove_aura(&mut self, spell_id: SpellId) {
        let bot = self.bot;
        self.access_mut().bot_remove_aura(bot, spell_id.raw());
    }

    fn bot_instance_exit(&self) -> Option<(u32, f32, f32, f32)> {
        self.access().bot_instance_exit(self.bot)
    }

    fn set_facing(&mut self, angle: f32) {
        let bot = self.bot;
        self.access_mut().bot_set_facing(bot, angle);
    }

    fn bot_remove_spell(&mut self, spell_id: u32) {
        let bot = self.bot;
        self.access_mut().bot_unlearn_spell(bot, spell_id);
    }

    fn get_nearby_npcs(&self, range: f32, npc_flags: u32) -> UnitList {
        self.access()
            .bot_npcs_near_with_flag(self.bot, range, npc_flags)
            .into()
    }

    fn get_nearby_gossip_npcs(&self, range: f32) -> UnitList {
        // `UNIT_NPC_FLAG_GOSSIP` = 0x1.
        self.access()
            .bot_npcs_near_with_flag(self.bot, range, 0x0001)
            .into()
    }

    fn get_item_info(&self, item_id: u32) -> Option<(String, u8)> {
        self.access().bot_item_info(item_id)
    }

    fn get_spell_name(&self, spell_id: SpellId) -> String {
        self.access().bot_spell_name(spell_id.raw())
    }

    fn bot_equipped_weapon_subclass(&self, slot: u8) -> u32 {
        self.access().bot_equipped_weapon_subclass(self.bot, slot)
    }

    fn bot_active_totem_mask(&self) -> u8 {
        self.access().bot_active_totem_mask(self.bot)
    }

    fn bot_mail_summary(&self) -> BotMailSummary {
        let (total_mails, mails_with_money, mails_with_items, total_money) =
            self.access().bot_mail_summary(self.bot);
        BotMailSummary {
            total_mails,
            mails_with_money,
            mails_with_items,
            total_money,
        }
    }

    fn resolve_spell_by_name(&self, name: &str) -> u32 {
        self.access().bot_resolve_spell_by_name(name)
    }

    fn resolve_item_by_name(&self, name: &str) -> u32 {
        self.access().bot_resolve_item_by_name(name)
    }

    fn bot_get_inventory(&self) -> InventoryList {
        rows_to_inventory(self.access().bot_items_in_section(self.bot, 0))
    }

    fn bot_get_equipped(&self) -> InventoryList {
        rows_to_inventory(self.access().bot_items_in_section(self.bot, 1))
    }

    fn bot_get_bank_items(&self) -> InventoryList {
        rows_to_inventory(self.access().bot_items_in_section(self.bot, 2))
    }

    fn bot_get_mail_items(&self) -> InventoryList {
        self.access()
            .bot_mail_items(self.bot)
            .into_iter()
            .map(|(mail_index, row)| BotInventoryItem {
                item_id: row.item_id,
                count: row.count,
                enchant_id: row.enchant_id,
                random_property: row.random_property,
                suffix_factor: row.suffix_factor,
                quality: row.quality,
                soulbound: row.soulbound,
                mail_index,
                name: row.name,
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn bot_get_learned_skills(&self) -> SkillList {
        self.access()
            .bot_skills(self.bot)
            .into_iter()
            .map(|(skill_id, value, max)| BotSkillEntry {
                skill_id,
                value,
                max,
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn bot_get_reputation_list(&self) -> ReputationList {
        self.access()
            .bot_reputations(self.bot)
            .into_iter()
            .map(|(faction_id, value, standing)| BotReputationEntry {
                faction_id,
                value,
                standing,
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn gameobject_distance(&self, handle: u64) -> f32 {
        let bot_pos = self.access().unit_position(self.bot);
        let go_pos = self.access().unit_position(handle);
        match (bot_pos, go_pos) {
            (Some((bx, by, bz, _)), Some((gx, gy, gz, _))) => {
                let (dx, dy, dz) = (gx - bx, gy - by, gz - bz);
                dx.mul_add(dx, dy.mul_add(dy, dz * dz)).sqrt()
            }
            _ => f32::MAX,
        }
    }

    fn use_emergency_potion(&mut self, want_mana: bool) -> bool {
        let bot = self.bot;
        self.access_mut().bot_use_emergency_potion(bot, want_mana)
    }

    fn get_quest_log(&self) -> QuestLog {
        self.access()
            .bot_quest_log_entries(self.bot)
            .into_iter()
            .map(|(quest_id, complete)| BotQuestInfo { quest_id, complete })
            .collect::<Vec<_>>()
            .into()
    }

    fn quest_link(&self, quest_id: u32) -> String {
        self.access().quest_link(quest_id)
    }

    fn random_trade_good_link(&self, seed: u64) -> String {
        self.access().bot_random_trade_good_link(seed)
    }

    fn sell_suggestion(&self, seed: u64) -> Option<(String, String)> {
        let bot = self.bot;
        self.access().bot_sell_suggestion(bot, seed)
    }

    fn random_item_link(&self, seed: u64) -> String {
        let bot = self.bot;
        self.access().bot_random_item_link(bot, seed)
    }

    fn get_nearby_units(&self, range: f32, hostile: bool) -> UnitList {
        let bot = self.bot;
        self.access().units_near(bot, range, hostile).into()
    }

    fn bot_injured_friendly_npc_nearby(&self, range: f32) -> bool {
        self.access().injured_friendly_npc_nearby(self.bot, range)
    }

    fn bot_leave_far_away_facts(&self) -> Option<playerbot_world::BotLeaveFarAwayFacts> {
        let (all_members_safe, leader_is_afk, leader_level, leader_guild_id) =
            self.access().leave_far_away_facts(self.bot)?;
        Some(playerbot_world::BotLeaveFarAwayFacts {
            all_members_safe,
            leader_is_afk,
            leader_level,
            leader_guild_id,
        })
    }

    fn bot_enter_area_trigger(&mut self, trigger: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_enter_area_trigger(bot, trigger)
    }

    fn get_behind_position(&self, target: UnitHandle, distance: f32) -> BotPosition {
        match self.access().behind_position(target, distance) {
            Some((x, y, z, o)) => BotPosition {
                x,
                y,
                z,
                o,
                map_id: self.access().map_id(),
            },
            None => BotPosition::default(),
        }
    }

    fn get_safe_position(&self, search_radius: f32) -> Option<BotPosition> {
        let bot = self.bot;
        let map_id = self.access().map_id();
        self.access()
            .safe_position(bot, search_radius)
            .map(|(x, y, z, o)| BotPosition { x, y, z, o, map_id })
    }

    fn get_flee_position(&self, min_dist: f32) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_flee_position(self.bot, min_dist)
            .map(|(x, y, z, o)| BotPosition { x, y, z, o, map_id })
    }

    fn get_random_point_nearby(&self, range: f32) -> Option<BotPosition> {
        // A walkable point within range of the bot (the nav-backed safe-position query). upstream:
        // the bot's random-wander point pick.
        let map_id = self.access().map_id();
        self.access()
            .safe_position(self.bot, range)
            .map(|(x, y, z, o)| BotPosition { x, y, z, o, map_id })
    }

    fn nearest_taxi_node_pos(&self) -> Option<BotPosition> {
        let map_id = self.access().map_id();
        self.access()
            .bot_nearest_taxi_node_pos(self.bot)
            .map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            })
    }

    fn nearest_fishing_spot(&self, max_range: f32) -> Option<BotPosition> {
        // The nearest hand-placed FISH_LOCATION point on the bot's map within range (the fishing
        // spell only accepts a cast aimed at open water). upstream: the fishing strategy's
        // `name LIKE 'FISH_LOCATION%'` spot lookup.
        let map_id = self.access().map_id();
        let (x, y, z, _) = self.access().unit_position(self.bot)?;
        let [fx, fy, fz] = crate::fishing::nearest(map_id, x, y, z, max_range)?;
        Some(BotPosition {
            x: fx,
            y: fy,
            z: fz,
            o: 0.0,
            map_id,
        })
    }

    fn get_spread_position(
        &self,
        center: UnitHandle,
        radius: f32,
        idx: u8,
        total: u8,
    ) -> BotPosition {
        match self.access().spread_position(center, radius, idx, total) {
            Some((x, y, z, o)) => BotPosition {
                x,
                y,
                z,
                o,
                map_id: self.access().map_id(),
            },
            None => BotPosition::default(),
        }
    }

    fn can_reach(&self, x: f32, y: f32, z: f32) -> bool {
        self.access().can_reach(self.bot, x, y, z)
    }

    fn cast_spell(&mut self, spell_id: SpellId, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_cast_spell(bot, spell_id.raw(), target)
    }

    fn cast_spell_pos(&mut self, spell_id: SpellId, x: f32, y: f32, z: f32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_cast_spell_pos(bot, spell_id.raw(), x, y, z)
    }

    fn move_to(&mut self, x: f32, y: f32, z: f32) -> bool {
        if self.movement_intercept(MoveGoal::MoveTo { x, y, z }) {
            return true;
        }
        let bot = self.bot;
        self.access_mut().move_to(bot, x, y, z);
        true
    }

    fn move_to_avoiding_mobs(&mut self, x: f32, y: f32, z: f32, except: UnitHandle) -> bool {
        if self.movement_intercept(MoveGoal::MoveAvoiding { x, y, z, except }) {
            return true;
        }
        let bot = self.bot;
        self.access_mut()
            .bot_move_avoiding_mobs(bot, x, y, z, except)
    }

    fn follow(&mut self, target: UnitHandle, dist: f32, angle: f32) -> bool {
        if self.movement_intercept(MoveGoal::Follow {
            target,
            dist,
            angle,
        }) {
            return true;
        }
        let bot = self.bot;
        self.access_mut().follow(bot, target, dist, angle);
        true
    }

    /// Combat pursuit, through the shared [`playerbot_world::chase::plan_chase`] decision so the
    /// live server and the mock pick the same mover:
    ///
    /// - a front melee chase (`angle == 0`, `dist <= MELEE_CHASE_MAX_DIST`, the `CLOSE` path)
    ///   installs a real `MoveChase` generator, so the bot tracks a moving victim at melee contact
    ///   and repositions on the 250 ms recheck, matching a creature's combat mover;
    /// - a behind/flank chase (`angle != 0`) keeps the offset follow — the chase generator has no
    ///   angle offset, so routing it there would drop the "get behind" the rogue rotation needs;
    /// - a front ranged chase (`CloseToTarget(18/30)`, the 20-yard pull approach) walks to the stop
    ///   point `dist - CONTACT_DISTANCE` out on the bot's bearing, and inside that ring issues
    ///   nothing. It used to fall into the contact `MoveChase` with `dist` dropped, which ran casters
    ///   and hunters onto the mob they meant to shoot.
    ///
    /// upstream: `MotionMaster::MoveChase` for a player-controlled melee mover; `ReachTargetAction`
    /// → `MovementAction::ChaseTo`'s `MovePath` for the ranged approach.
    fn chase(&mut self, target: UnitHandle, dist: f32, angle: f32) -> bool {
        if self.movement_intercept(MoveGoal::Chase {
            target,
            dist,
            angle,
        }) {
            return true;
        }
        let bot = self.bot;
        let me = self.unit_position(bot);
        let them = self.unit_position(target);
        let cur = self.unit_distance(target);
        match playerbot_world::chase::plan_chase(&me, &them, cur, dist, angle) {
            playerbot_world::chase::ChasePlan::Contact => {
                self.access_mut().chase(bot, target);
                true
            }
            playerbot_world::chase::ChasePlan::Offset { dist, angle } => {
                self.access_mut().follow(bot, target, dist, angle);
                true
            }
            playerbot_world::chase::ChasePlan::Standoff { x, y, z } => {
                self.access_mut().move_to(bot, x, y, z);
                true
            }
            playerbot_world::chase::ChasePlan::InRange => false,
        }
    }

    fn stop_moving(&mut self) -> bool {
        if self.movement_intercept(MoveGoal::Stop) {
            return true;
        }
        let bot = self.bot;
        self.access_mut().stop_moving(bot);
        true
    }

    fn teleport_to(&mut self, map_id: u32, x: f32, y: f32, z: f32, _o: f32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_teleport(bot, map_id, x, y, z)
    }

    fn attack(&mut self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_attack(bot, target)
    }

    fn select_target(&mut self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_select_target(bot, target);
        true
    }

    fn auto_attack(&mut self, enable: bool) -> bool {
        let bot = self.bot;
        self.access_mut().bot_auto_attack(bot, enable)
    }

    fn stop_auto_shoot(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_stop_auto_repeat(bot);
    }

    fn say(&mut self, msg: &str, _lang: u32) -> bool {
        let bot = self.bot;
        self.access_mut().unit_say(bot, msg);
        true
    }

    fn say_general(&mut self, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_say_general(bot, msg)
    }

    fn say_channel(&mut self, channel: &str, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_say_channel(bot, channel, msg)
    }

    fn yell(&mut self, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_yell(bot, msg)
    }

    fn say_guild(&mut self, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_say(bot, msg)
    }

    fn say_trade(&mut self, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_say_trade(bot, msg)
    }

    fn is_in_capital(&self) -> bool {
        let bot = self.bot;
        self.access().bot_in_capital(bot)
    }

    fn emote(&mut self, emote_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_emote(bot, emote_id)
    }

    fn do_text_emote(&mut self, emote_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_text_emote(bot, emote_id)
    }

    fn whisper(&mut self, target_guid: u64, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_whisper(bot, target_guid, msg)
    }

    fn tell_player(&mut self, target_guid: u64, msg: &str) -> bool {
        // Deliver as a whisper: it reaches the player whether or not they share the bot's group
        // (the group-chat-vs-whisper nicety is cosmetic). upstream: PlayerBots' per-recipient channel pick.
        let bot = self.bot;
        self.access_mut().bot_whisper(bot, target_guid, msg)
    }

    fn tell_addon(&mut self, target_guid: u64, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_whisper_addon(bot, target_guid, msg)
    }

    fn send_group_addon(&mut self, prefix: &str, msg: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_group_addon(bot, prefix, msg)
    }

    fn bot_greet_nearby_player(&mut self, line: &str) -> bool {
        let bot = self.bot;
        self.access_mut().bot_greet_nearby_player(bot, line)
    }

    fn set_stand_state(&mut self, state: u8) -> bool {
        let bot = self.bot;
        self.access_mut().bot_set_stand_state(bot, state)
    }

    fn use_item(&mut self, item_id: ItemId, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_use_item(bot, item_id.raw(), target)
    }

    fn taunt(&mut self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_taunt(bot, target)
    }

    fn group_get_tank(&self) -> Option<UnitHandle> {
        self.group_role_holder(0b001)
    }

    fn group_get_healer(&self) -> Option<UnitHandle> {
        self.group_role_holder(0b010)
    }

    fn group_get_role(&self, member: UnitHandle) -> BotRole {
        BotRole(self.unit_role(member))
    }

    // ── Factory (Phase E): the gear/stats/spells randomizer drives these. ──

    fn factory_bot_guid_low(&self) -> u32 {
        // The character (DB) guid: a player's `ObjectGuid` low part is its counter.
        ObjectGuid::from_raw(self.bot).counter()
    }

    fn factory_bot_equipped_item_in_slot(&self, slot: u8) -> u32 {
        self.access().bot_equipped_item_in_slot(self.bot, slot)
    }

    fn factory_bot_equipped_item_broken(&self, slot: u8) -> bool {
        self.access().bot_equipped_item_broken(self.bot, slot)
    }

    fn bot_item_broken(&self, item_id: u32) -> bool {
        self.access().bot_item_broken(self.bot, item_id)
    }

    fn factory_repair_all_free(&mut self) -> usize {
        let bot = self.bot;
        self.access_mut().bot_repair_all_free(bot)
    }

    fn factory_destroy_all_equipped_items(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_destroy_all_equipped_items(bot);
    }

    fn factory_equip_new_item_in_slot(
        &mut self,
        slot: u8,
        item_id: u32,
        random_enchant_id: u32,
        _apply_enchants: bool,
    ) -> bool {
        // `_apply_enchants`: the enchant application is the separate `factory_enchant_all_equipment`
        // pass (Phase E3), not inlined here.
        let bot = self.bot;
        self.access_mut()
            .bot_equip_new_item_in_slot(bot, slot, item_id, random_enchant_id)
    }

    fn factory_init_stats_for_level_and_update(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_init_stats_for_level(bot);
    }

    fn item_count_in_bags(&self, item_id: ItemId) -> u32 {
        self.access()
            .bot_item_count_in_bags(self.bot, item_id.raw())
    }

    fn bot_item_count(&self, item_id: ItemId) -> u32 {
        self.access()
            .bot_item_count_in_bags(self.bot, item_id.raw())
    }

    fn equip_item(&mut self, item_id: ItemId) -> bool {
        let bot = self.bot;
        self.access_mut().bot_equip_item(bot, item_id.raw())
    }

    fn unequip_item(&mut self, item_id: ItemId) -> bool {
        let bot = self.bot;
        self.access_mut().bot_unequip_item(bot, item_id.raw())
    }

    fn destroy_item(&mut self, item_id: ItemId) -> bool {
        let bot = self.bot;
        self.access_mut().bot_destroy_item(bot, item_id.raw())
    }

    fn bot_weapon_enchanted(&self, slot: u8) -> bool {
        self.access().bot_weapon_enchanted(self.bot, slot)
    }

    fn use_item_on_weapon(&mut self, item_id: ItemId, hand: u8) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_use_item_on_equipped(bot, item_id.raw(), hand)
    }

    fn bank_deposit_item(&mut self, item_id: ItemId) -> bool {
        let bot = self.bot;
        self.access_mut().bot_bank_deposit_item(bot, item_id.raw())
    }

    fn bank_withdraw_item(&mut self, item_id: ItemId) -> bool {
        let bot = self.bot;
        self.access_mut().bot_bank_withdraw_item(bot, item_id.raw())
    }

    fn bot_mail_take_all(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_mail_take_all(bot)
    }

    fn nearest_mailbox(&self, range: f32) -> Option<u64> {
        match self.access().bot_nearest_mailbox_in_range(self.bot, range) {
            0 => None,
            go => Some(go),
        }
    }

    fn bot_mail_return_to_sender(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_mail_return_to_sender(bot)
    }

    fn bot_mail_take_index(&mut self, mail_index: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_mail_take_index(bot, mail_index)
    }

    fn send_mail_item(&mut self, receiver_guid: u64, item_id: u32, money: u32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_send_mail_item(bot, receiver_guid, item_id, money)
    }

    fn accept_duel(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_duel(bot)
    }

    fn decline_duel(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_decline_duel(bot)
    }

    fn duel_state(&self) -> u8 {
        self.access().bot_duel_state(self.bot)
    }

    fn bot_duel_opponent(&self) -> UnitHandle {
        self.access().bot_duel_opponent(self.bot)
    }

    fn accept_trade(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_trade(bot)
    }

    fn trade_add_item(&mut self, item_id: ItemId, count: u32) -> bool {
        // Up to `count` whole stacks move into the trade window (count 0 ⇒ one stack).
        let bot = self.bot;
        self.access_mut()
            .bot_trade_add_item(bot, item_id.raw(), count)
    }

    fn gossip_hello(&mut self, npc_entry: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_gossip_hello_entry(bot, npc_entry)
    }

    fn interact_npc(&mut self, npc: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_interact_npc(bot, npc)
    }

    fn use_gameobject(&mut self, handle: u64) -> bool {
        let bot = self.bot;
        self.access_mut().bot_use_gameobject(bot, handle)
    }

    fn gather_node(&mut self, handle: u64) -> u32 {
        // Faithful gather: high-res casts the profession's gathering spell (animation + skill-up +
        // loot via SPELL_EFFECT_OPEN_LOCK); low-res opens the lock directly. Returns 0/1/2 (see trait).
        // The status is RNG-driven side effects, so the read-only decide phase records the intent (the
        // real gather runs on apply) and returns the deferred status the last apply captured.
        let bot = self.bot;
        self.access_mut().bot_gather_node(bot, handle);
        self.deferred_status(BotStatusKind::Gather, handle)
    }

    fn skin_corpse(&mut self, handle: u64) -> u32 {
        // Faithful skin: high-res casts Skinning (animation + skill-up + loot via
        // SPELL_EFFECT_SKINNING); low-res skins directly. Returns 0/1/2 (see trait). Deferred like
        // `gather_node`.
        let bot = self.bot;
        self.access_mut().bot_skin_corpse(bot, handle);
        self.deferred_status(BotStatusKind::Skin, handle)
    }

    fn loot_gameobject(&mut self, go_guid: u64) -> bool {
        // Looting a gameobject container is using it (its use path opens / grants its loot).
        let bot = self.bot;
        self.access_mut().bot_use_gameobject(bot, go_guid)
    }

    fn use_nearby_quest_object(&mut self, range: f32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_use_nearby_quest_object(bot, range)
    }

    fn gameobject_position(&self, handle: u64) -> BotPosition {
        let map_id = self.access().map_id();
        self.access()
            .unit_position(handle)
            .map_or(BotPosition::default(), |(x, y, z, o)| BotPosition {
                x,
                y,
                z,
                o,
                map_id,
            })
    }

    fn nearby_gameobject_by_entry(&self, entry: u32, range: f32) -> Option<u64> {
        match self
            .access()
            .bot_nearest_go_by_entry(self.bot, entry, range)
        {
            0 => None,
            go => Some(go),
        }
    }

    fn gameobject_hazards_by_entry(&self, entry: u32, range: f32) -> Vec<(u64, BotPosition)> {
        let map_id = self.access().map_id();
        self.access()
            .bot_gameobject_hazards_by_entry(self.bot, entry, range)
            .into_iter()
            .map(|(guid, x, y, z)| {
                (
                    guid,
                    BotPosition {
                        x,
                        y,
                        z,
                        o: 0.0,
                        map_id,
                    },
                )
            })
            .collect()
    }

    fn is_in_battleground(&self) -> bool {
        self.access().bot_in_battleground()
    }

    fn bot_in_battleground_queue(&self) -> bool {
        self.access().bot_in_battleground_queue(self.bot)
    }

    fn spell_applies_fear(&self, spell_id: u32) -> bool {
        self.access().spell_applies_fear(spell_id)
    }

    fn bot_rooted_party_member(&self) -> UnitHandle {
        self.access().bot_rooted_party_member(self.bot)
    }

    fn turn_in_quest(&mut self, npc: UnitHandle, quest_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_turn_in_quest(bot, npc, quest_id)
    }

    fn npc_has_available_quest(&self, npc: UnitHandle) -> bool {
        self.access().bot_npc_has_available_quest(self.bot, npc)
    }

    fn bot_quest_accept_from(&mut self, npc: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_quest_accept_from(bot, npc)
    }

    fn accept_all_quests(&mut self, npc: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_accept_all_quests(bot, npc)
    }

    fn npc_can_turn_in_quest(&self, npc: UnitHandle, quest_id: u32) -> bool {
        self.access()
            .bot_npc_can_turn_in_quest(self.bot, npc, quest_id)
    }

    fn talk_to_nearby_quest_npc(&mut self, range: f32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_talk_to_nearby_quest_npc(bot, range)
    }

    fn nearest_quest_container(&self, range: f32) -> Option<(u64, f32, f32, f32)> {
        self.access().bot_nearest_quest_container(self.bot, range)
    }

    fn bot_quest_abandon(&mut self, quest_id: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_quest_abandon(bot, quest_id)
    }

    fn bot_quest_is_grey(&self, quest_id: u32) -> bool {
        self.access().bot_quest_is_grey(self.bot, quest_id)
    }

    fn is_pvp_flagged(&self) -> bool {
        self.access().bot_is_pvp_flagged(self.bot)
    }

    fn bot_xp(&self) -> u32 {
        self.access().bot_xp(self.bot)
    }

    fn bot_honorable_kills(&self) -> u32 {
        self.access().bot_honorable_kills(self.bot)
    }

    fn bot_guild_leave(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_guild_leave(bot)
    }

    fn sell_item(&mut self, item_id: ItemId) -> bool {
        let bot = self.bot;
        self.access_mut().bot_sell_item(bot, item_id.raw())
    }

    fn sell_grey_items(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_sell_grey_items(bot) > 0
    }

    fn vendor_sell_junk(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_vendor_sell_junk(bot) > 0
    }

    fn has_sellable_items(&self) -> bool {
        self.access().bot_has_grey_items(self.bot)
    }

    fn auction_post(&mut self, item_id: u32, start_bid: u32, buyout: u32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_auction_post(bot, item_id, start_bid, buyout)
    }

    fn ah_listings_of(&self, item_id: u32, house: u8) -> usize {
        crate::market::current().listings_of(item_id, house)
    }

    fn ah_house_listings(&self, house: u8, max_price: u32) -> Vec<playerbot_world::BotAhListing> {
        let me = ObjectGuid::from_raw(self.bot).counter();
        crate::market::current()
            .house_listings(house, me, max_price)
            .into_iter()
            .map(|entry| playerbot_world::BotAhListing {
                auction_id: entry.auction_id,
                item_id: entry.item_id,
                count: entry.count,
                buyout: entry.buyout,
                owner: entry.owner,
            })
            .collect()
    }

    fn auction_buy(&mut self, auction_id: u32, buyout: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_auction_buy(bot, auction_id, buyout)
    }

    fn buy_from_vendor(&mut self, item_id: u32, qty: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_buy_from_vendor(bot, item_id, qty)
    }

    fn repair_all(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_repair_all(bot)
    }

    fn open_loot(&mut self, target: UnitHandle) -> bool {
        let bot = self.bot;
        self.access_mut().bot_open_loot(bot, target)
    }

    fn take_all_loot(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_take_all_loot(bot)
    }

    fn bot_loot_slots(&self) -> OwnedList<playerbot_world::BotLootSlot> {
        self.access()
            .bot_loot_slots(self.bot)
            .into_iter()
            .map(|(slot, item_id, count)| playerbot_world::BotLootSlot {
                slot,
                item_id,
                count,
            })
            .collect::<Vec<_>>()
            .into()
    }

    fn bot_take_loot_slot(&mut self, slot: u8) -> bool {
        let bot = self.bot;
        self.access_mut().bot_take_loot_slot(bot, slot)
    }

    fn bot_finish_looting(&mut self) -> bool {
        let bot = self.bot;
        self.access_mut().bot_finish_looting(bot)
    }

    fn item_max_stack_size(&self, item_id: ItemId) -> u32 {
        self.access().bot_item_max_stack(item_id.raw())
    }

    fn inventory_add_item(&mut self, item_id: ItemId, count: u32) -> u32 {
        let bot = self.bot;
        self.access_mut()
            .bot_add_item_to_bags(bot, item_id.raw(), count)
    }

    fn bot_equipped_ranged_subclass(&self) -> u32 {
        self.access().bot_equipped_ranged_subclass(self.bot)
    }

    fn bot_ranged_weapon_broken(&self) -> bool {
        self.access().bot_ranged_weapon_broken(self.bot)
    }

    fn bot_equipped_bag_item_ids(&self) -> OwnedList<u32> {
        self.access().bot_equipped_bag_item_ids(self.bot).into()
    }

    fn bot_current_ammo_id(&self) -> u32 {
        self.access().bot_current_ammo_id(self.bot)
    }

    fn bot_set_ammo(&mut self, item_id: u32) {
        let bot = self.bot;
        self.access_mut().bot_set_ammo(bot, item_id);
    }

    fn factory_pick_potion_for_level(&self, level: u32, effect: u32) -> ItemId {
        ItemId(self.access().bot_pick_potion(level, effect))
    }

    fn factory_pick_food_for_level(&self, level: u32, category: u32) -> ItemId {
        ItemId(self.access().bot_pick_food(level, category))
    }

    fn factory_pick_ammo_for_level(&self, level: u32, ammo_subclass: u32) -> u32 {
        self.access().bot_pick_ammo(level, ammo_subclass)
    }

    fn factory_pick_trade_for_level(&self, level: u32) -> u32 {
        self.access().bot_pick_trade(level)
    }

    fn item_prototype_quality(&self, item_id: u32) -> u32 {
        self.access().bot_item_prototype_quality(item_id)
    }

    fn bot_get_skill_value(&self, skill_id: u32) -> u32 {
        self.access().bot_get_skill_value(self.bot, skill_id)
    }

    fn bot_set_skill(&mut self, skill_id: u32, value: u32, max: u32) {
        let bot = self.bot;
        self.access_mut().bot_set_skill(bot, skill_id, value, max);
    }

    fn bot_clear_skill(&mut self, skill_id: u32) {
        let bot = self.bot;
        self.access_mut().bot_clear_skill(bot, skill_id);
    }

    fn bot_update_skills_for_level(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_update_skills_for_level(bot);
    }

    fn bot_learn_spell(&mut self, spell_id: u32) {
        let bot = self.bot;
        self.access_mut().bot_learn_spell(bot, spell_id);
    }

    fn bot_learn_default_spells(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_learn_default_spells(bot);
    }

    fn bot_learn_class_level_spells(&mut self, include_quest_rewards: bool) {
        let bot = self.bot;
        self.access_mut()
            .bot_learn_class_level_spells(bot, include_quest_rewards);
    }

    fn bot_learn_class_quest_spells(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_learn_class_quest_spells(bot);
    }

    fn bot_reset_spells(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_reset_spells(bot);
    }

    fn bot_reset_all_quests(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_reset_all_quests(bot);
    }

    fn factory_learn_tradeskill_recipes(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_learn_tradeskill_recipes(bot);
    }

    fn bot_free_talent_points(&self) -> u32 {
        self.access().bot_free_talent_points(self.bot)
    }

    fn bot_update_free_talent_points(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_update_free_talent_points(bot);
    }

    fn bot_reset_talents_if_over_budget(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_reset_talents_if_over_budget(bot);
    }

    fn self_is_owned_character(&self) -> bool {
        self.access().bot_is_owned_character(self.bot)
    }

    fn vendor_item_price(&self, vendor: UnitHandle, item_id: u32) -> Option<u32> {
        self.access().bot_vendor_item_price(vendor, item_id)
    }

    fn bag_slots(&self) -> (u8, u8, u8) {
        self.access().bot_bag_slots(self.bot)
    }

    fn get_class_talents(&self, spec_no: u8) -> TalentList {
        self.access()
            .bot_class_talents(self.bot, spec_no)
            .into_iter()
            .map(|(row, rank_ids)| BotTalentEntry { row, rank_ids })
            .collect::<Vec<_>>()
            .into()
    }

    fn bot_pick_spec_no(&mut self, incremental: bool) -> u32 {
        let bot = self.bot;
        self.access_mut().bot_pick_spec_no(bot, incremental)
    }

    fn bot_get_spec_tab(&self) -> Option<u32> {
        self.access().bot_get_spec_tab(self.bot)
    }

    fn factory_bot_guild_id(&self) -> u32 {
        self.access()
            .bot_guild(self.bot)
            .map_or(0, |(guild_id, _)| guild_id)
    }

    fn factory_query_guild_summary(&self, guild_id: u32) -> Option<GuildSummary> {
        self.access().factory_guild_summary(guild_id).map(
            |(leader_team, member_size, max_members_hint, name)| GuildSummary {
                leader_team,
                member_size,
                max_members_hint,
                name,
            },
        )
    }

    fn factory_get_guild_rank_name(&self, guild_id: u32, rank: u32) -> Option<String> {
        self.access().factory_guild_rank_name(guild_id, rank)
    }

    fn factory_guild_add_member(&mut self, guild_id: u32, rank: u32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .factory_guild_add_member(bot, guild_id, rank)
    }

    fn cross_continent_travel(&mut self, dest_map: u32) -> (u8, Option<BotPosition>) {
        let bot = self.bot;
        let map_id = self.access().map_id();
        let (state, dock) = self.access_mut().bot_cross_continent_travel(bot, dest_map);
        (
            state,
            dock.map(|(x, y, z)| BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            }),
        )
    }

    fn factory_kv_get_u32(&self, key: &str) -> u32 {
        let guid_low = ObjectGuid::from_raw(self.bot).counter();
        self.access().bot_kv_get(guid_low, key)
    }

    fn factory_kv_set_u32(&mut self, key: &str, value: u32) {
        let guid_low = ObjectGuid::from_raw(self.bot).counter();
        self.access_mut()
            .bot_kv_set(guid_low, key, value, FACTORY_KV_TTL_S);
    }

    fn get_random_bot_spell_ids(&self) -> BotSpellList {
        // `AiPlayerbot.RandomBotSpellIds` is a config list (InitSpecialSpells); with no playerbot
        // config section the unconfigured default — an empty list — stands.
        OwnedList::empty()
    }

    fn factory_bot_has_pet(&self) -> bool {
        self.access().bot_has_pet(self.bot)
    }

    fn factory_pet_entry(&self) -> u32 {
        self.access().bot_pet_entry(self.bot)
    }

    fn factory_pet_family(&self) -> u32 {
        self.access().bot_pet_family(self.bot)
    }

    fn factory_pet_level(&self) -> u32 {
        self.access().bot_pet_level(self.bot)
    }

    fn factory_pet_has_spell(&self, spell_id: u32) -> bool {
        self.access().bot_pet_has_spell(self.bot, spell_id)
    }

    fn factory_pet_autocast_candidate_spells(&self) -> BotSpellList {
        self.access().bot_pet_autocast_candidates(self.bot).into()
    }

    fn factory_tameable_creatures_for_bot_level(&self) -> BotSpellList {
        self.access().bot_tameable_creatures(self.bot).into()
    }

    fn factory_pet_learn_spell(&mut self, spell_id: u32) {
        let bot = self.bot;
        self.access_mut().bot_pet_learn_spell(bot, spell_id);
    }

    fn factory_pet_toggle_autocast(&mut self, spell_id: u32, enable: bool) {
        let bot = self.bot;
        self.access_mut()
            .bot_pet_toggle_autocast(bot, spell_id, enable);
    }

    fn factory_create_hunter_pet(&mut self, creature_entry: u32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_create_hunter_pet(bot, creature_entry)
    }

    fn factory_pet_refresh_stats(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_pet_refresh_stats(bot);
    }

    fn factory_pet_force_dismiss(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_pet_force_dismiss(bot);
    }

    fn bot_get_money(&self) -> u32 {
        self.access().bot_money(self.bot)
    }

    fn bot_get_account_id(&self) -> u32 {
        self.access().bot_account_id(self.bot)
    }

    fn bot_has_skill(&self, skill_id: u32) -> bool {
        self.access().bot_has_skill(self.bot, skill_id)
    }

    fn get_bot_spells(&self) -> BotSpellList {
        self.access().bot_spell_ids(self.bot).into()
    }

    fn bot_has_spell(&self, spell_id: u32) -> bool {
        self.access().bot_spell_ids(self.bot).contains(&spell_id)
    }

    fn bot_empty_bag_slot_count(&self) -> u32 {
        self.access().bot_empty_bag_slots(self.bot)
    }

    fn quest_is_eligible_for_bot(&self, quest_id: u32) -> bool {
        self.access().bot_quest_eligible(self.bot, quest_id)
    }

    fn bot_set_money(&mut self, amount: u32) {
        let bot = self.bot;
        self.access_mut().bot_set_money(bot, amount);
    }

    fn bot_set_level_and_reset_xp(&mut self, level: u32) {
        let bot = self.bot;
        self.access_mut().bot_set_level_reset_xp(bot, level);
    }

    fn bot_set_reputation(&mut self, faction_id: u32, value: i32) -> bool {
        let bot = self.bot;
        self.access_mut().bot_set_reputation(bot, faction_id, value)
    }

    fn bot_remove_all_auras(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_remove_all_auras(bot);
    }

    fn bot_reset_talents(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_reset_talents(bot);
    }

    fn inventory_destroy_all(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_destroy_inventory(bot, true);
    }

    fn inventory_destroy_equipped_and_bags(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_destroy_inventory(bot, false);
    }

    fn bot_store_new_in_best_slots(&mut self, item_id: ItemId, count: u32) -> bool {
        let bot = self.bot;
        self.access_mut()
            .bot_store_new_in_best_slots(bot, item_id.0, count)
    }

    fn bot_save_to_db_if_not_busy(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_save_to_db(bot);
    }

    fn factory_is_random_bot(&self) -> bool {
        // Every bot the factory builds in this system is a random bot.
        true
    }

    fn bot_cheat_mask(&self) -> u32 {
        // upstream `PlayerbotAI::HasCheat`: the per-bot cheatMask (none here — the native model has
        // no chat `SetCheat`) OR the config mask for the bot's kind. Every server-side bot is a
        // random bot, so this resolves to `RndBotCheats` (default `taxi,item,breath`) — the inert
        // default of `0` left the factory `Refresh` item-cheat gate permanently shut, so bots never
        // topped up consumables.
        let cfg = playerbot::config::get();
        if self.factory_is_random_bot() {
            cfg.rnd_bot_cheat_mask
        } else {
            cfg.bot_cheat_mask
        }
    }

    fn factory_has_real_player_master(&self) -> bool {
        // Whether this bot currently serves a HUMAN master: its group leader resolves to a real
        // (non-bot) player — same-map, or cross-map via the human cache. This was hardcoded `false`,
        // which made the leave-far-away group upkeep (`world_leave.rs`) treat EVERY bot as masterless
        // and auto-leave a human's party whenever the leader went AFK or the bot made no XP/honor
        // progress for 15 minutes — the "I tabbed out and came back to all bots having left" bug. It
        // also gates the factory's `is_random_bot` perks, so a claimed bot is no longer re-rolled /
        // handed random-bot gold like a pool bot. A freshly-built, ungrouped bot still resolves to
        // `None` here (false), so first-login factory behaviour is unchanged.
        self.access().bot_real_player_master(self.bot).is_some()
    }

    fn factory_group_has_real_player(&self) -> bool {
        // "Is this a human's party?" — true when any group member (leader or otherwise) is a real
        // player, resolved on-map or via the online-humans mirror. Distinct from
        // `factory_has_real_player_master` (which needs the master resolvable this instant): this
        // stays true through a momentary master blip, so the leave-far-away gate can refuse to let a
        // human-grouped bot wander off the party. A bot-only party returns false.
        self.access().bot_group_has_real_player(self.bot)
    }

    fn factory_is_in_real_guild(&self) -> bool {
        // A freshly built random bot is never in a player-created guild. (Random-bot guilds are
        // assigned later by the population manager and are not "real" guilds for the factory's gate.)
        false
    }

    fn factory_master_equip_gear_score(&self) -> Option<u32> {
        // No master → no master gear score to match.
        None
    }

    fn factory_tell_master(&mut self, _msg: &str) {
        // No master to address.
    }

    fn factory_config_disable_random_levels(&self) -> bool {
        playerbot::config::get().disable_random_levels
    }

    fn factory_config_random_bot_show_helmet(&self) -> bool {
        // Real `AiPlayerbot.RandomBotShowHelmet` (default false → bots hide their helm, as vanilla
        // random bots do). The trait default returned `true`, which inverted that.
        playerbot::config::get().random_bot_show_helmet
    }

    fn factory_config_random_bot_show_cloak(&self) -> bool {
        playerbot::config::get().random_bot_show_cloak
    }

    fn bot_resurrect_full(&mut self) {
        // The factory's first finalisation step: bring a re-rolled (possibly dead) bot back at full
        // vitals. The trait default was a no-op, so a dead bot stayed a ghost through the re-roll.
        let bot = self.bot;
        self.access_mut().bot_resurrect_full(bot);
    }

    fn bot_combat_stop(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_combat_stop(bot);
    }

    fn bot_set_player_flag(&mut self, flag: u32, set: bool) {
        let bot = self.bot;
        self.access_mut().bot_set_player_flag(bot, flag, set);
    }

    fn get_overworld_taxi_nodes(&self, team: u8) -> TaxiNodeList {
        self.access()
            .bot_overworld_taxi_nodes(team)
            .into_iter()
            .map(|(index, map_id)| BotTaxiNode { index, map_id })
            .collect::<Vec<_>>()
            .into()
    }

    fn bot_set_taxi_node(&mut self, node_index: u32) {
        let bot = self.bot;
        self.access_mut().bot_set_taxi_node(bot, node_index);
    }

    fn bot_learn_quest_rewarded_spells(&mut self) {
        let bot = self.bot;
        self.access_mut().bot_learn_quest_rewarded_spells(bot);
    }

    fn bot_reward_quest_complete(&mut self, quest_id: u32) {
        let bot = self.bot;
        self.access_mut().bot_reward_quest_complete(bot, quest_id);
    }

    fn get_spell_info(&self, spell_id: u32) -> Option<BotSpellInfo> {
        self.access()
            .bot_spell_info(spell_id)
            .map(|s| BotSpellInfo {
                id: s.id,
                is_valid: s.is_valid,
                is_passive: s.is_passive,
                attributes: s.attributes,
                attributes_ex: s.attributes_ex,
                attributes_ex2: s.attributes_ex2,
                stances: s.stances,
                stances_not: s.stances_not,
                spell_level: s.spell_level,
                base_level: s.base_level,
                max_level: s.max_level,
                spell_family_name: s.spell_family_name,
                effect: s.effect,
                effect_item_type: s.effect_item_type,
                effect_misc_value: s.effect_misc_value,
                effect_apply_aura_name: s.effect_apply_aura_name,
                totem: s.totem,
                reagent: s.reagent,
                reagent_count: s.reagent_count,
                equipped_item_class: s.equipped_item_class,
                equipped_item_subclass_mask: s.equipped_item_subclass_mask,
                equipped_item_inventory_type_mask: s.equipped_item_inventory_type_mask,
            })
    }

    fn factory_config_min_enchanting_bot_level(&self) -> u32 {
        // upstream: `PlayerbotAIConfig.minEnchantingBotLevel` (code default 60). No tunable playerbot
        // config section exists yet, so the default stands — bots reach this at level 60.
        60
    }

    fn factory_init_all_gems(&mut self) {
        // Classic has no gem sockets — `PlayerbotFactory::AddGems`/`InitGems` are `#ifndef
        // MANGOSBOT_ZERO` (excluded in vanilla). Intentionally nothing to do.
    }

    fn factory_load_enchant_container(&mut self) {
        // The enchant container is loaded on demand inside `factory_enchant_all_equipment` (the
        // atomic host pass), mirroring `EnchantEquipment`'s lazy `LoadEnchantContainer`. Nothing to
        // pre-load here.
    }

    fn factory_enchant_all_equipment(&mut self) {
        // `EnchantEquipment` only enchants at or above the configured min level.
        if u32::from(self.unit_level(self.bot)) < self.factory_config_min_enchanting_bot_level() {
            return;
        }
        let bot = self.bot;
        self.access_mut().bot_enchant_all_equipment(bot);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BotIntentFeedback, BotStatusKind, CastOutcome, DeferredBotStatus, NativeWorld,
        bot_data_path,
    };

    /// The deferred-status store must (a) default to in-progress (`1`) so a first, un-applied decide
    /// does not read a `0` fail and blacklist the node, (b) return the apply-captured status for the
    /// same node, and (c) fall back to the default for a *different* node so a stale status is never
    /// misread. This is the whole point of the mechanism (see `bot_status`).
    #[test]
    fn deferred_status_defaults_to_in_progress_and_is_node_scoped() {
        const NODE: u64 = 1001;
        const OTHER: u64 = 2002;
        let mut world = NativeWorld::new(42);

        // (a) No apply yet → in-progress default, not the `0` that would blacklist.
        assert_eq!(world.deferred_status(BotStatusKind::Gather, NODE), 1);

        // (b) Apply captured "gathered" for NODE → the next decide reads it.
        world.set_deferred_status(DeferredBotStatus {
            kind: BotStatusKind::Gather,
            handle: NODE,
            status: 2,
        });
        assert_eq!(world.deferred_status(BotStatusKind::Gather, NODE), 2);

        // (c) A different node reuses the default, not NODE's stale status.
        assert_eq!(world.deferred_status(BotStatusKind::Gather, OTHER), 1);

        // Kinds are independent slots (skin unaffected by the gather write).
        assert_eq!(world.deferred_status(BotStatusKind::Skin, NODE), 1);

        // Fishing is keyed by handle `0` (one action per bot).
        world.set_deferred_status(DeferredBotStatus {
            kind: BotStatusKind::Fishing,
            handle: 0,
            status: 0,
        });
        assert_eq!(world.deferred_status(BotStatusKind::Fishing, 0), 0);
    }

    /// The apply phase's answer to a recorded cast: a refusal holds that exact `(spell, target)`
    /// off for one GCD so the rotation falls through to its next ability; it expires on its own,
    /// and a later start of the same cast clears it at once. Other targets are not held.
    #[test]
    fn a_refused_cast_is_held_off_until_it_expires_or_starts() {
        const NUKE: u32 = 133;
        const MOB: u64 = 7;
        const OTHER: u64 = 8;
        let mut world = NativeWorld::new(42);
        let refused = |started| {
            BotIntentFeedback::Cast(CastOutcome {
                spell_id: NUKE,
                target: MOB,
                started,
            })
        };

        world.record_intent_feedback(refused(false), 1_000);
        assert!(world.cast_held(NUKE, MOB, 1_000));
        assert!(world.cast_held(NUKE, MOB, 2_499));
        assert!(!world.cast_held(NUKE, OTHER, 1_000), "only that target");
        assert!(!world.cast_held(NUKE, MOB, 2_500), "one GCD, then retried");

        world.record_intent_feedback(refused(true), 1_200);
        assert!(
            !world.cast_held(NUKE, MOB, 1_200),
            "a started cast clears the hold"
        );
    }

    #[test]
    fn accepts_a_bare_file_name() {
        // Arrange / Act
        let path = bot_data_path("raid.csv");

        // Assert
        assert_eq!(
            path,
            Some(super::Path::new("playerbot-data").join("raid.csv"))
        );
    }

    #[test]
    fn rejects_path_traversal_and_separators() {
        // Act / Assert: anything that escapes the single-component bot-data dir is refused.
        assert_eq!(bot_data_path("../secret"), None);
        assert_eq!(bot_data_path("sub/dir.csv"), None);
        assert_eq!(bot_data_path("/etc/passwd"), None);
        assert_eq!(bot_data_path(".."), None);
        assert_eq!(bot_data_path(""), None);
    }
}
