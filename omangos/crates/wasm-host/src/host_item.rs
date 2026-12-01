//! `HostItem` — the `item` resource methods. Items can be deleted mid-callback, so every accessor
//! is fallible: a gone item is `Err(Stale)`, never a trap.

use wasmtime::component::Resource;
use world_core::world::ScriptCtx;

use crate::PluginCtx;
use crate::bindings::mangos::scripting::game_types::{HostItem, Stale};
use crate::ctx::ItemHandle;

impl HostItem for PluginCtx {
    fn entry(&mut self, this: Resource<ItemHandle>) -> Result<u32, Stale> {
        let (player, item_guid) = self.item_handle(&this);
        ScriptCtx::new(self.state(), player)
            .item_entry(player, item_guid)
            .ok_or(Stale::Gone)
    }

    fn count(&mut self, this: Resource<ItemHandle>) -> Result<u32, Stale> {
        let (player, item_guid) = self.item_handle(&this);
        ScriptCtx::new(self.state(), player)
            .item_stack_count(player, item_guid)
            .ok_or(Stale::Gone)
    }

    fn item_level(&mut self, this: Resource<ItemHandle>) -> Result<u32, Stale> {
        let (player, item_guid) = self.item_handle(&this);
        ScriptCtx::new(self.state(), player)
            .item_level(player, item_guid)
            .ok_or(Stale::Gone)
    }

    fn sub_class(&mut self, this: Resource<ItemHandle>) -> Result<u32, Stale> {
        let (player, item_guid) = self.item_handle(&this);
        ScriptCtx::new(self.state(), player)
            .item_subclass(player, item_guid)
            .ok_or(Stale::Gone)
    }

    fn set_permanent_enchant(
        &mut self,
        this: Resource<ItemHandle>,
        enchant_id: u32,
    ) -> Result<(), Stale> {
        let (player, item_guid) = self.item_handle(&this);
        let mut ctx = ScriptCtx::new(self.state(), player);
        // Confirm the item still exists before enchanting; a gone item is `Stale`, not a silent no-op.
        ctx.item_entry(player, item_guid).ok_or(Stale::Gone)?;
        ctx.set_item_permanent_enchant(player, item_guid, enchant_id);
        Ok(())
    }

    fn drop(&mut self, this: Resource<ItemHandle>) -> wasmtime::Result<()> {
        self.table.delete(this)?;
        Ok(())
    }
}
