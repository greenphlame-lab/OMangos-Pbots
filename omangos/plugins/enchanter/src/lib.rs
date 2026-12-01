//! Enchanter NPC, ported from the Eluna `enchanter_npc.lua`.
//!
//! The creature entry is allocated by the installer at install time, not fixed here — `plugins list`
//! and the `plugins.owned_resource` ledger are the only places that can name the real one.
//!
//! A gossip NPC — also reachable as the `.enchanter` chat command — that applies permanent enchants
//! to the player's equipped gear, one menu per slot. The Lua's enchant ids were WotLK; this uses a
//! curated list of real vanilla `SpellItemEnchantment` ids (see [`data`]). Two-handed and shield
//! menus validate the equipped weapon's subclass before applying, as the Lua did.

use mangos_plugin_sdk::prelude::*;

mod data;

use data::{Require, SLOT_MENUS, SlotMenu};

/// The gossip menu id (also the NPC entry), matching the Lua `npcid`.
const MENU_ID: u32 = 200_003;
/// Gossip `sender` for the "[Back]" row: 0 is not a valid 1-based slot index, so it means "top".
const BACK: u32 = 0;

#[derive(Default)]
struct Enchanter;

#[plugin(creature_gossip = owned("enchanter"), player_gossip = 200_003)]
impl Script for Enchanter {
    fn on_install(&mut self, ctx: &mut InstallCtx, _from: Option<String>) -> Result<(), String> {
        let template = CreatureTemplate {
            name: "Enchantress".to_owned(),
            subname: Some("Permanent Enchantments".to_owned()),
            min_level: 60,
            max_level: 60,
            display_id: 10008,
            faction: 35,  // friendly to everyone
            npc_flags: 1, // gossip
            unit_flags: 0,
            scale: 1.0,
            equipment_template_id: None,
            overrides: Vec::new(),
        };
        let entry = ctx
            .define_creature_template("enchanter", &template)
            .map_err(|err| format!("define enchanter creature template: {err:?}"))?;
        log::info(&format!(
            "Enchanter NPC 'Enchantress' is creature entry {entry} — place it with: .npc add {entry}"
        ));
        Ok(())
    }

    fn on_gossip_hello(&mut self, ctx: &mut GossipCtx) {
        open_top(ctx.player(), ctx.source());
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut GossipCtx,
        sender: u32,
        action: u32,
        _code: Option<String>,
    ) {
        let player = ctx.player();
        let source = ctx.source();
        if sender == BACK {
            open_top(player, source);
            return;
        }
        let Some(menu) = SLOT_MENUS.get((sender - 1) as usize) else {
            return;
        };
        // action 0 = the slot header was clicked (just list it); otherwise it's an enchant id.
        if action != 0 {
            apply(&player, menu, action);
        }
        open_slot(player, source, sender, menu);
    }

    #[command("enchanter")]
    fn enchanter_cmd(&mut self, ctx: &mut EventCtx, _args: &str) -> bool {
        open_top(ctx.player(), GossipSource::SelfMenu);
        false
    }
}

/// The top menu: one row per equipment slot.
fn open_top(player: Player<'_>, source: GossipSource) {
    let mut menu = GossipMenu::new(MENU_ID);
    for (index, slot_menu) in SLOT_MENUS.iter().enumerate() {
        // 1-based sender so 0 can mean "[Back] to top".
        let sender = u32::try_from(index + 1).unwrap_or(0);
        menu = menu.item(Icon::Trainer, slot_menu.label, sender, 0);
    }
    menu.send(player, source);
}

/// One slot's enchant list, with a "[Back]" to the top.
fn open_slot(player: Player<'_>, source: GossipSource, sender: u32, slot_menu: &SlotMenu) {
    let mut menu = GossipMenu::new(MENU_ID);
    for ench in slot_menu.enchants {
        menu = menu.item(Icon::Trainer, ench.name, sender, ench.id);
    }
    menu = menu.item(Icon::Chat, "[Back]", BACK, 0);
    menu.send(player, source);
}

/// Applies `enchant_id` to the item equipped in `slot_menu`'s slot, after the slot's constraint
/// check. Reports the failure cases (empty slot / wrong weapon type) like the Lua did.
fn apply(player: &Player<'_>, slot_menu: &SlotMenu, enchant_id: u32) {
    let Some(item) = player.equipped_item(slot_menu.slot) else {
        player.send_message("You have no item equipped in that slot to enchant.");
        return;
    };
    let subclass = item.sub_class().unwrap_or(u32::MAX);
    match slot_menu.require {
        Require::TwoHand if !data::TWO_HAND_SUBCLASSES.contains(&subclass) => {
            player.send_message("You do not have a two-handed weapon equipped.");
            return;
        }
        Require::Shield if subclass != data::SHIELD_SUBCLASS => {
            player.send_message("You do not have a shield equipped.");
            return;
        }
        _ => {}
    }
    if item.set_permanent_enchant(enchant_id).is_ok() {
        player.send_message("Your item has been enchanted.");
    }
}
