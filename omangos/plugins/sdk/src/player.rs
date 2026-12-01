//! The `Player` proxy — `&mut Player` semantics across the wasm boundary, scoped to the event.
//!
//! `Player<'e>` is a `Copy` handle bound to the event's lifetime `'e`: helpers can take it by
//! value, but it cannot be stored past the callback (the borrow tracking the host enforces at
//! runtime becomes a compile-time lifetime error for Rust guests). Every method runs host-side
//! against real world state.
//!
//! This is the non-item surface (reads, simple writes, batch grants). The item methods
//! (`get_equipped_item`/`add_item`/…) and `send_gossip_menu` land with the `Item` proxy and the
//! gossip-menu builder.

use crate::enums::{Class, Race, Slot, Team};
use crate::item::Item;
use crate::mangos::scripting::game_types::{
    self, AddonChannel, GossipItem, GossipSource, Position,
};

/// A player, valid only for the duration of the event callback.
///
/// A `Copy` proxy over the host's borrow handle: mutation happens host-side through the handle,
/// so this *feels* like `&mut Player` and is *checked* like one, but it is not a literal
/// reference (those don't cross a wasm boundary).
#[derive(Clone, Copy)]
pub struct Player<'e> {
    inner: &'e game_types::Player,
}

impl<'e> Player<'e> {
    /// Wraps an event's borrow handle. Called by the generated event shim, not by authors.
    #[doc(hidden)]
    #[must_use]
    pub fn new(inner: &'e game_types::Player) -> Self {
        Self { inner }
    }

    /// The player's globally-unique id.
    #[must_use]
    pub fn guid(&self) -> u64 {
        self.inner.guid()
    }

    /// The player's current position.
    #[must_use]
    pub fn location(&self) -> Position {
        self.inner.get_location()
    }

    /// The player's level.
    #[must_use]
    pub fn level(&self) -> u32 {
        self.inner.get_level()
    }

    /// Sets the player's level.
    pub fn set_level(&self, level: u32) {
        self.inner.set_level(level);
    }

    /// The raw class id (see [`Player::class`] for the typed form).
    #[must_use]
    pub fn class_id(&self) -> u8 {
        self.inner.get_class()
    }

    /// The player's class, or `None` for an unrecognized id.
    #[must_use]
    pub fn class(&self) -> Option<Class> {
        Class::from_id(self.inner.get_class())
    }

    /// The player's faction-template id.
    #[must_use]
    pub fn faction(&self) -> u32 {
        self.inner.get_faction()
    }

    /// The player's team (Alliance or Horde), derived from race as the core does. This is the
    /// reliable replacement for keying off raw faction ids.
    #[must_use]
    pub fn team(&self) -> Team {
        match self.inner.get_team() {
            1 => Team::Horde,
            _ => Team::Alliance,
        }
    }

    /// The raw race id (see [`Player::race`] for the typed form).
    #[must_use]
    pub fn race_id(&self) -> u8 {
        self.inner.get_race()
    }

    /// The player's race, or `None` for an id outside the known set.
    #[must_use]
    pub fn race(&self) -> Option<Race> {
        Race::from_id(self.inner.get_race())
    }

    /// The player's character name.
    #[must_use]
    pub fn name(&self) -> String {
        self.inner.get_name()
    }

    /// The name of the zone the player is standing in, or an empty string if the area is unknown.
    #[must_use]
    pub fn zone_name(&self) -> String {
        self.inner.get_zone_name()
    }

    /// The player's accumulated experience toward the next level.
    ///
    /// `0` means the character has never earned anything, which is the only honest point at which to
    /// offer an irreversible choice about how it will be played — at any level.
    #[must_use]
    pub fn xp(&self) -> u32 {
        self.inner.get_xp()
    }

    /// The raw guid of whatever this player has selected, or `0` for nothing.
    ///
    /// Any object, not just a player. Resolve it with [`crate::host_ext::player_by_guid`] to find out
    /// whether it was a player and to act on them — the shape a GM command needs.
    #[must_use]
    pub fn selection(&self) -> u64 {
        self.inner.get_selection()
    }

    /// The account's security tier: 0 = player, 1 = moderator, 2 = game master, 3 = administrator.
    ///
    /// A plugin's `#[command]` verbs are routed *before* the core command table and are therefore not
    /// tier-gated, so a verb that must be privileged has to check this itself.
    #[must_use]
    pub fn gm_level(&self) -> u8 {
        self.inner.get_gm_level()
    }

    /// Sets the player's money, in copper.
    pub fn set_coinage(&self, copper: u64) {
        self.inner.set_coinage(copper);
    }

    /// Sends a system chat message to the player.
    pub fn send_message(&self, msg: &str) {
        self.inner.send_broadcast_message(msg);
    }

    /// Sends an addon frame to this player's client: the wire body is `"PREFIX\tBODY"`, exactly what
    /// the client's own `SendAddonMessage` builds, so a listening addon receives it as
    /// `CHAT_MSG_ADDON`. A client with no such addon ignores the line.
    ///
    /// [`AddonChannel::Party`] is the reliable choice — it is what the 1.12 client routes to
    /// `CHAT_MSG_ADDON`.
    pub fn send_addon_message(&self, prefix: &str, body: &str, channel: AddonChannel) {
        self.inner.send_addon_message(prefix, body, channel);
    }

    /// Disconnects the player, sending `reason` as a system message first. Both ride the same session
    /// channel in order, so the player is told why before the socket closes.
    pub fn kick(&self, reason: &str) {
        self.inner.kick(reason);
    }

    /// Teleports the player. Deferred host-side: applied after the callback returns.
    pub fn teleport(&self, pos: Position) {
        self.inner.teleport(pos);
    }

    /// Teaches the player a batch of spells in one host-atomic call.
    pub fn learn_spells(&self, spells: &[u32]) {
        self.inner.learn_spells(spells);
    }

    /// Applies the auras of `spell` to the player directly — no cast, cost, GCD, or range check
    /// (Eluna's `Player:AddAura`). For self-buffs like world buffs.
    pub fn add_aura(&self, spell: u32) {
        self.inner.add_aura(spell);
    }

    /// Removes `spell`'s aura from the player (Eluna's `Player:RemoveAura`); a no-op if absent.
    /// Use with [`Player::add_aura`] for mutually-exclusive self-buffs — apply one, strip its
    /// siblings.
    pub fn remove_aura(&self, spell: u32) {
        self.inner.remove_aura(spell);
    }

    /// Has the player cast `spell` on themselves through the normal cast pipeline, so the visual
    /// and any cast-side effects play. Use [`Player::add_aura`] to just apply an aura.
    pub fn cast_spell(&self, spell: u32) {
        self.inner.cast_spell(0, spell);
    }

    /// Completes a batch of quests in one host-atomic call.
    pub fn finish_quests(&self, quests: &[u32]) {
        self.inner.finish_quests(quests);
    }

    /// Sets a batch of reputations, each `(faction, standing)`, in one host-atomic call.
    pub fn set_reputations(&self, reps: &[(u32, i32)]) {
        self.inner.set_reputations(reps);
    }

    /// Sets a skill's current and max values.
    pub fn set_skill(&self, skill: u16, current: u16, max: u16) {
        self.inner.set_skill(skill, current, max);
    }

    /// Advances every known skill to its maximum.
    pub fn advance_skills_to_max(&self) {
        self.inner.advance_skills_to_max();
    }

    /// The item equipped in `slot`, if any. The returned handle is owned and event-scoped.
    #[must_use]
    pub fn equipped_item(&self, slot: Slot) -> Option<Item<'e>> {
        self.inner.get_equipped_item(slot.index()).map(Item::new)
    }

    /// The first carried item with template `entry`, if any. Owned, event-scoped.
    #[must_use]
    pub fn item_by_entry(&self, entry: u32) -> Option<Item<'e>> {
        self.inner.get_item_by_entry(entry).map(Item::new)
    }

    /// Creates `count` of item `entry` in the player's inventory, returning the new stack. Owned,
    /// event-scoped.
    #[must_use]
    pub fn add_item(&self, entry: u32, count: u32) -> Option<Item<'e>> {
        self.inner.add_item(entry, count).map(Item::new)
    }

    /// Equips `item` into `slot`, returning whether it succeeded.
    pub fn equip_item(&self, item: &Item<'e>, slot: Slot) -> bool {
        self.inner.equip_item(item.handle(), slot.index())
    }

    /// Removes `count` from the `item` stack.
    pub fn remove_item(&self, item: &Item<'e>, count: u32) {
        self.inner.remove_item(item.handle(), count);
    }

    /// Closes the player's open gossip window.
    ///
    /// Sending a menu *replaces* what is on screen; nothing else takes it away. So a handler that
    /// ends an interaction — a choice committed, a teleport taken — must close it explicitly, or the
    /// window stays up and the click reads as having done nothing. Only the last step of a flow
    /// should call this: a handler that opens a follow-up menu is already replacing the window.
    pub fn close_gossip(&self) {
        self.inner.close_gossip();
    }

    /// Sends a gossip menu in one batched call. Prefer the [`GossipMenu`](crate::gossip::GossipMenu)
    /// builder, which calls this for you.
    pub fn send_gossip_menu(
        &self,
        text_id: u32,
        source: GossipSource,
        menu_id: u32,
        items: &[GossipItem],
    ) {
        self.inner.send_gossip_menu(text_id, source, menu_id, items);
    }
}
