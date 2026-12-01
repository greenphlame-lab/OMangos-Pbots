//! Vendor NPC, ported from the Eluna `vendor_npc.lua` (vanilla data).
//!
//! The creature entry is allocated by the installer at install time, not fixed here — `plugins list`
//! and the `plugins.owned_resource` ledger are the only places that can name the real one.
//!
//! A gossip NPC — also reachable as the `.vendor` chat command — that hands out consumables and
//! reagents as items and world buffs as auras, for free. Two top sections (Consumables, World
//! Buffs) drill into categories, each listing its rows; selecting a row grants it and keeps the
//! list open, mirroring the Lua. The TBC/WotLK-only Glyphs and Gems sections are omitted on this
//! vanilla server.

use mangos_plugin_sdk::prelude::*;

mod data;

use data::{BACK, CONSUME_CATEGORIES, CONSUMES, Category, Give, WORLD_BUFFS};

/// The gossip menu id, matching the Lua `MenuId` (also the NPC entry).
const MENU_ID: u32 = 200_002;

/// Setting: offer the Consumables / Reagents section at all.
const OFFER_CONSUMABLES: &str = "sections.consumables";
/// Setting: offer the World Buffs section at all.
const OFFER_WORLD_BUFFS: &str = "sections.world_buffs";
/// Setting: category names to leave out, whatever section they belong to.
const HIDDEN_CATEGORIES: &str = "hidden_categories";

#[derive(Default)]
struct Vendor;

#[plugin(creature_gossip = owned("vendor"), player_gossip = 200_002)]
impl Script for Vendor {
    fn on_install(&mut self, ctx: &mut InstallCtx, _from: Option<String>) -> Result<(), String> {
        // Define the vendor NPC under the logical name the gossip route binds to; the installer
        // allocates its creature entry and tracks it for uninstall. Reachable without spawning via
        // the `.vendor` command + self-menu; log the entry so an admin can also place it in-world.
        let template = CreatureTemplate {
            name: "Provisioner".to_owned(),
            subname: Some("Consumables & World Buffs".to_owned()),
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
            .define_creature_template("vendor", &template)
            .map_err(|err| format!("define vendor creature template: {err:?}"))?;
        log::info(&format!(
            "Vendor NPC 'Provisioner' is creature entry {entry} — place it with: .npc add {entry}"
        ));

        // What this vendor hands out is a realm's decision, not this plugin's. Declared here with the
        // current behaviour as the default, so installing changes nothing until an operator says so.
        ctx.declare_setting(
            OFFER_CONSUMABLES,
            Setting::flag(true),
            "Offer the Consumables / Reagents section",
        )
        .map_err(|err| format!("declare {OFFER_CONSUMABLES}: {err:?}"))?;
        ctx.declare_setting(
            OFFER_WORLD_BUFFS,
            Setting::flag(true),
            "Offer the World Buffs section",
        )
        .map_err(|err| format!("declare {OFFER_WORLD_BUFFS}: {err:?}"))?;
        ctx.declare_setting(
            HIDDEN_CATEGORIES,
            Setting::list(&[]),
            "Category names to hide, comma-separated (Engineering, Elixirs, Flasks, Alcohol, \
             Potions, Food, Weapon Buff, Misc, Class Items, Darkmoon Fair, Dire Maul, Other)",
        )
        .map_err(|err| format!("declare {HIDDEN_CATEGORIES}: {err:?}"))?;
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
        // The section flags are re-checked here, not only when the menu is drawn: a modified client can
        // send a sender/action for a section it was never shown, and a "hidden" section that still
        // hands out items would be a decoration rather than a setting. The same holds for a hidden
        // category — `visible_categories` filters the list the grant is looked up in, so an unlisted
        // category cannot be granted from either.
        if action == BACK {
            open_top(player, source);
        } else if (CONSUMES..CONSUMES + 100).contains(&sender) {
            if !setting::flag(OFFER_CONSUMABLES) {
                return;
            }
            open_section(
                player,
                source,
                CONSUMES,
                &consume_categories(player.class()),
                sender,
                action,
            );
        } else if (WORLD_BUFFS..WORLD_BUFFS + 100).contains(&sender) {
            if !setting::flag(OFFER_WORLD_BUFFS) {
                return;
            }
            let cats = visible_categories(data::world_buff_categories(player.team()).to_vec());
            open_section(player, source, WORLD_BUFFS, &cats, sender, action);
        }
    }

    #[command("vendor")]
    fn vendor_cmd(&mut self, ctx: &mut EventCtx, _args: &str) -> bool {
        open_top(ctx.player(), GossipSource::SelfMenu);
        false
    }
}

/// The top menu: whichever sections the operator left enabled.
///
/// A vendor with both sections off shows an empty menu rather than nothing at all, so an operator who
/// switched everything off sees that the NPC is still there and configured, not broken.
fn open_top(player: Player<'_>, source: GossipSource) {
    let mut menu = GossipMenu::new(MENU_ID);
    if setting::flag(OFFER_CONSUMABLES) {
        menu = menu.item(Icon::Vendor, "Consumables / Reagents", CONSUMES, 0);
    }
    if setting::flag(OFFER_WORLD_BUFFS) {
        menu = menu.item(Icon::Vendor, "World Buffs", WORLD_BUFFS, 0);
    }
    menu.send(player, source);
}

/// Drops the categories the operator hid, by name.
///
/// Filtering the *list* rather than the menu is deliberate: `open_section` looks a grant up in the same
/// list it renders from, so one filter closes both the display and the grant. A category hidden from
/// the menu but still grantable by sender/action would be a decoration.
fn visible_categories(categories: Vec<Category>) -> Vec<Category> {
    categories
        .into_iter()
        .filter(|category| !setting::list_contains(HIDDEN_CATEGORIES, category.name))
        .collect()
}

/// The consumable categories for `class`: the shared list plus the class-specific one, if any, minus
/// whatever the operator hid.
fn consume_categories(class: Option<Class>) -> Vec<Category> {
    let mut cats: Vec<Category> = CONSUME_CATEGORIES.to_vec();
    if let Some(class) = class
        && let Some(class_cat) = data::class_category(class)
    {
        cats.push(class_cat);
    }
    visible_categories(cats)
}

/// Renders one section. When `sender` is the section header, list its categories; otherwise
/// `sender` is a category — grant the picked row (`action`, an item/spell id) and re-list the
/// category so the player can keep taking from it.
fn open_section(
    player: Player<'_>,
    source: GossipSource,
    section: u32,
    categories: &[Category],
    sender: u32,
    action: u32,
) {
    let mut menu = GossipMenu::new(MENU_ID);
    if sender == section {
        for category in categories {
            menu = menu.item(Icon::Vendor, category.name, category.sender, 0);
        }
        menu = menu.item(Icon::Chat, "[Back]", 0, BACK);
    } else if let Some(category) = categories.iter().find(|c| c.sender == sender) {
        if action > 0
            && let Some(entry) = category.entries.iter().find(|row| row.id == action)
        {
            // Darkmoon Faire fortunes are mutually exclusive: clear the whole category's auras
            // before applying the chosen one, so the player keeps exactly one. Dire Maul and Other
            // stack freely. upstream: the fortune-teller NPC replaces the player's prior fortune.
            if category.sender == data::DARKMOON_CATEGORY {
                for sibling in category.entries {
                    player.remove_aura(sibling.id);
                }
            }
            grant(&player, entry);
        }
        for entry in category.entries {
            menu = menu.item(Icon::Vendor, entry.name, category.sender, entry.id);
        }
        menu = menu.item(Icon::Chat, "[Back]", section, 0);
    } else {
        return;
    }
    menu.send(player, source);
}

/// Hands the player a catalogue row: an item to the bags or an aura applied directly.
fn grant(player: &Player<'_>, entry: &data::Entry) {
    match entry.give {
        Give::Item { count } => {
            let _ = player.add_item(entry.id, count);
            player.send_message(&format!("You receive {}.", entry.name));
        }
        Give::Aura => player.add_aura(entry.id),
    }
}
