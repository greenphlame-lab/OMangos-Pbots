//! `HostPlayer` — the `player` resource methods, executed host-side against the shuttled
//! [`MapState`](world_core::world::MapState).
//!
//! Each method resolves the borrow handle to a guid, wraps the shuttled state in a
//! [`ScriptCtx`] (the same context native content uses), and forwards to the faithful
//! plugin-reachable operation. The player is owned by the dispatching map thread for the whole
//! call, so these methods are infallible (the handle is always live); the only `expect` is that
//! invariant.

use shared::ObjectGuid;
use wasmtime::component::Resource;
use world_core::hooks::AddonChatChannel;
use world_core::world::{GossipOption, ScriptCtx};

use crate::PluginCtx;
use crate::bindings::mangos::scripting::game_types::{
    AddonChannel, GossipItem, GossipSource, HostPlayer, Position,
};
use crate::ctx::{ItemHandle, PlayerHandle};

impl PluginCtx {
    /// The guid behind a live `player` borrow handle.
    pub(crate) fn player_guid(&self, this: &Resource<PlayerHandle>) -> ObjectGuid {
        self.table
            .get(this)
            .expect("live player handle during dispatch")
            .guid
    }

    /// The guid behind a live `item` borrow handle, with its owning player.
    pub(crate) fn item_handle(&self, this: &Resource<ItemHandle>) -> (ObjectGuid, ObjectGuid) {
        let handle = self
            .table
            .get(this)
            .expect("live item handle during dispatch");
        (handle.player_guid, handle.item_guid)
    }
}

impl HostPlayer for PluginCtx {
    fn guid(&mut self, this: Resource<PlayerHandle>) -> u64 {
        self.player_guid(&this).raw()
    }

    fn get_location(&mut self, this: Resource<PlayerHandle>) -> Position {
        let guid = self.player_guid(&this);
        let pos = ScriptCtx::new(self.state(), guid).player_location(guid);
        Position {
            map: pos.map,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            o: pos.orientation,
        }
    }

    fn get_level(&mut self, this: Resource<PlayerHandle>) -> u32 {
        let guid = self.player_guid(&this);
        u32::from(ScriptCtx::new(self.state(), guid).player_level(guid))
    }

    fn get_class(&mut self, this: Resource<PlayerHandle>) -> u8 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_class(guid)
    }

    fn get_faction(&mut self, this: Resource<PlayerHandle>) -> u32 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_faction(guid)
    }

    fn get_team(&mut self, this: Resource<PlayerHandle>) -> u8 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_team(guid)
    }

    fn get_race(&mut self, this: Resource<PlayerHandle>) -> u8 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_race(guid)
    }

    fn get_name(&mut self, this: Resource<PlayerHandle>) -> String {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_name(guid)
    }

    fn get_zone_name(&mut self, this: Resource<PlayerHandle>) -> String {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_zone_name(guid)
    }

    fn get_xp(&mut self, this: Resource<PlayerHandle>) -> u32 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_xp(guid)
    }

    fn get_selection(&mut self, this: Resource<PlayerHandle>) -> u64 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid)
            .player_selection(guid)
            .raw()
    }

    fn get_gm_level(&mut self, this: Resource<PlayerHandle>) -> u8 {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_gm_level(guid)
    }

    fn send_addon_message(
        &mut self,
        this: Resource<PlayerHandle>,
        prefix: String,
        body: String,
        channel: AddonChannel,
    ) {
        let guid = self.player_guid(&this);
        let channel = match channel {
            AddonChannel::Whisper => AddonChatChannel::Whisper,
            AddonChannel::Party => AddonChatChannel::Party,
            AddonChannel::Raid => AddonChatChannel::Raid,
            AddonChannel::Guild => AddonChatChannel::Guild,
        };
        ScriptCtx::new(self.state(), guid).send_addon_message(guid, &prefix, &body, channel);
    }

    fn kick(&mut self, this: Resource<PlayerHandle>, reason: String) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).kick_player(guid, &reason);
    }

    fn set_level(&mut self, this: Resource<PlayerHandle>, level: u32) {
        let guid = self.player_guid(&this);
        let level = u8::try_from(level).unwrap_or(u8::MAX);
        ScriptCtx::new(self.state(), guid).set_player_level(guid, level);
    }

    fn set_coinage(&mut self, this: Resource<PlayerHandle>, copper: u64) {
        let guid = self.player_guid(&this);
        let copper = u32::try_from(copper).unwrap_or(u32::MAX);
        ScriptCtx::new(self.state(), guid).set_player_money(guid, copper);
    }

    fn send_broadcast_message(&mut self, this: Resource<PlayerHandle>, msg: String) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).player_system_message(guid, &msg);
    }

    fn teleport(&mut self, this: Resource<PlayerHandle>, pos: Position) {
        let guid = self.player_guid(&this);
        // Routes same-map vs. cross-map (the latter is deferred past this dispatch). `pos.map`
        // carries the destination continent, so a plugin can teleport across the world.
        ScriptCtx::new(self.state(), guid)
            .teleport_player_to(guid, pos.map, pos.x, pos.y, pos.z, pos.o);
    }

    fn get_equipped_item(
        &mut self,
        this: Resource<PlayerHandle>,
        slot: u8,
    ) -> Option<Resource<ItemHandle>> {
        let guid = self.player_guid(&this);
        let item_guid = ScriptCtx::new(self.state(), guid).player_equipped_item(guid, slot)?;
        self.push_item(guid, item_guid)
    }

    fn get_item_by_entry(
        &mut self,
        this: Resource<PlayerHandle>,
        entry: u32,
    ) -> Option<Resource<ItemHandle>> {
        let guid = self.player_guid(&this);
        let item_guid = ScriptCtx::new(self.state(), guid).player_item_by_entry(guid, entry)?;
        self.push_item(guid, item_guid)
    }

    fn add_item(
        &mut self,
        this: Resource<PlayerHandle>,
        entry: u32,
        count: u32,
    ) -> Option<Resource<ItemHandle>> {
        let guid = self.player_guid(&this);
        // Synchronous grant: the item is placed in the inventory before this returns, so the handed-
        // back handle is immediately usable for equip_item/remove_item (the add-then-equip idiom).
        // The deferred give_player_item would leave the handle pointing at an item that only lands a
        // tick later.
        let item_guid = ScriptCtx::new(self.state(), guid)
            .give_player_item_now(guid, entry, count)
            .ok()?;
        self.push_item(guid, item_guid)
    }

    fn equip_item(
        &mut self,
        this: Resource<PlayerHandle>,
        it: Resource<ItemHandle>,
        _slot: u8,
    ) -> bool {
        let player = self.player_guid(&this);
        let (_, item_guid) = self.item_handle(&it);
        ScriptCtx::new(self.state(), player).equip_player_item(player, item_guid)
    }

    fn remove_item(&mut self, this: Resource<PlayerHandle>, it: Resource<ItemHandle>, count: u32) {
        let player = self.player_guid(&this);
        let (_, item_guid) = self.item_handle(&it);
        ScriptCtx::new(self.state(), player).remove_player_item(player, item_guid, count);
    }

    fn add_aura(&mut self, this: Resource<PlayerHandle>, spell: u32) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).add_player_aura(guid, spell);
    }

    fn remove_aura(&mut self, this: Resource<PlayerHandle>, spell: u32) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).remove_player_aura(guid, spell);
    }

    fn cast_spell(&mut self, this: Resource<PlayerHandle>, target: u64, spell: u32) {
        let guid = self.player_guid(&this);
        // `0` = cast on self, matching the SDK doc; any other value is a raw target guid.
        let target = if target == 0 {
            guid
        } else {
            ObjectGuid::from_raw(target)
        };
        ScriptCtx::new(self.state(), guid).player_cast_spell(guid, target, spell);
    }

    fn learn_spells(&mut self, this: Resource<PlayerHandle>, spells: Vec<u32>) {
        let guid = self.player_guid(&this);
        let mut ctx = ScriptCtx::new(self.state(), guid);
        for spell in spells {
            ctx.learn_player_spell(guid, spell);
        }
    }

    fn finish_quests(&mut self, this: Resource<PlayerHandle>, quests: Vec<u32>) {
        let guid = self.player_guid(&this);
        let mut ctx = ScriptCtx::new(self.state(), guid);
        for quest in quests {
            ctx.finish_quest(guid, quest);
        }
    }

    fn set_reputations(&mut self, this: Resource<PlayerHandle>, reps: Vec<(u32, i32)>) {
        let guid = self.player_guid(&this);
        let mut ctx = ScriptCtx::new(self.state(), guid);
        for (faction, standing) in reps {
            ctx.set_player_reputation(guid, faction, standing);
        }
    }

    fn set_skill(&mut self, this: Resource<PlayerHandle>, skill: u16, current: u16, max: u16) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).set_player_skill(guid, skill, current, max);
    }

    fn advance_skills_to_max(&mut self, this: Resource<PlayerHandle>) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).advance_player_skills_to_max(guid);
    }

    fn send_gossip_menu(
        &mut self,
        this: Resource<PlayerHandle>,
        text_id: u32,
        source: GossipSource,
        _menu_id: u32,
        items: Vec<GossipItem>,
    ) {
        let player = self.player_guid(&this);
        // The menu's owner guid (the SMSG sender) is the npc, or the player for a self-menu.
        let owner = match source {
            GossipSource::Creature(g) => ObjectGuid::from_raw(g),
            GossipSource::SelfMenu => player,
        };
        let options = items
            .into_iter()
            .map(|item| GossipOption {
                icon: item.icon,
                text: item.text,
                sender: item.sender,
                action: item.action,
            })
            .collect::<Vec<_>>();
        let plugin_id = self.plugin_id;
        ScriptCtx::new(self.state(), owner)
            .send_plugin_gossip_menu(player, plugin_id, text_id, &options);
    }

    fn close_gossip(&mut self, this: Resource<PlayerHandle>) {
        let guid = self.player_guid(&this);
        ScriptCtx::new(self.state(), guid).close_gossip(guid);
    }

    fn drop(&mut self, this: Resource<PlayerHandle>) -> wasmtime::Result<()> {
        self.table.delete(this)?;
        Ok(())
    }
}

impl PluginCtx {
    /// Registers an owned `item` resource handle for `item_guid` (held by `player`).
    fn push_item(
        &mut self,
        player: ObjectGuid,
        item_guid: ObjectGuid,
    ) -> Option<Resource<ItemHandle>> {
        self.table
            .push(ItemHandle {
                player_guid: player,
                item_guid,
            })
            .ok()
    }
}
