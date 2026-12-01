//! Item-inventory and item-formatting helpers, relocated verbatim from [`super`](super).
//!
//! Pure item helpers: enchant/spell equipped-item fit tests, mount-speed and charm-spell lookups,
//! the first-free-slot inventory scan, the bank-slot predicate, the quality colour / money / chat
//! link formatters, and the shared trade-goods table. Byte-identical moves — bodies, doc comments,
//! and `upstream:` provenance tags are carried unchanged.

use db::PgPool;

use super::block_on_in_place;
use super::{BACKPACK_END, BACKPACK_START, BUILTIN_BAG};
use crate::auras;
use crate::entities::{self, OwnedItem};
use crate::inventory;
use crate::spells;

/// Whether an enchant spell whose `EquippedItemClass`/`EquippedItemInventoryTypeMask` are
/// `(eq_class, inv_mask)` can target an item of `(item_class, inv_type)`. `eq_class == -1` means any
/// class; `inv_mask == 0` means any slot. upstream: `Spell::CheckItems`' equipped-item match.
pub(crate) fn enchant_fits_item(
    eq_class: i32,
    inv_mask: u32,
    item_class: u8,
    inv_type: u8,
) -> bool {
    if eq_class != -1 && eq_class != i32::from(item_class) {
        return false;
    }
    inv_mask == 0 || inv_mask & (1u32 << inv_type) != 0
}

/// Whether `item` satisfies `spell`'s equipped-item requirements — `EquippedItemClass` and
/// `EquippedItemInventoryTypeMask`. Drives Rockbiter Weapon's per-weapon cast (the spells are
/// class-2/weapon, no slot mask, so both worn weapons qualify), and — when the spell restricts by
/// weapon subclass (`EquippedItemSubClassMask != 0`) — the item's subclass bit must be set in the
/// mask (the Rockbiter spells carry no subclass restriction, so it is vacuous for them, but other
/// weapon-buff/enchant spells do restrict). upstream: `Item::IsFitToSpellRequirements`.
pub(crate) fn item_fits_spell_requirements(
    item: &entities::OwnedItem,
    spell: &spells::SpellTemplate,
) -> bool {
    enchant_fits_item(
        spell.equipped_item_class,
        spell.equipped_item_inventory_type_mask,
        item.item_class,
        item.inventory_type,
    ) && (spell.equipped_item_subclass_mask == 0
        || spell.equipped_item_subclass_mask & (1_u32 << u32::from(item.item_subclass)) != 0)
}

/// The ground-mount run-speed of a spell (the base points of its
/// `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED` effect), or `None` if the spell is not a mount. A mount is
/// any spell applying `SPELL_AURA_MOUNTED`; Classic has no flight, so only ground speed matters and a
/// mount with no speed effect ranks as `0`. upstream: `MountValue::GetSpeed` (the `MANGOSBOT_ZERO`
/// branch — flight speed and the hard-coded travel-form/ghost-wolf entries are TBC+/class-form casts,
/// out of scope here).
pub(crate) fn mount_ground_speed(spell: &spells::SpellTemplate) -> Option<u32> {
    if !spell.apply_aura.contains(&auras::AURA_MOUNTED) {
        return None;
    }
    let speed = spell
        .apply_aura
        .iter()
        .zip(&spell.base_points)
        .find_map(|(&aura, &bp)| {
            (aura == auras::AURA_MOD_INCREASE_MOUNTED_SPEED).then(|| u32::try_from(bp).unwrap_or(0))
        })
        .unwrap_or(0);
    Some(speed)
}

/// The class spells a mind-controlled player of `class` throws at its target (resolved to the
/// player's highest learned rank at cast time). upstream: `CharmAI.cpp`'s per-class `PlayerAI`
/// constructors (`GetClassAI`). Class ids: 1 Warrior, 2 Paladin, 3 Hunter, 4 Rogue, 5 Priest,
/// 7 Shaman, 8 Mage, 9 Warlock, 11 Druid.
pub(crate) fn charm_class_spell_bases(class: u8) -> &'static [u32] {
    match class {
        1 => &[78, 5246, 1715],    // Heroic Strike, Intimidating Shout, Hamstring
        2 => &[19750, 853, 26573], // Flash of Light, Hammer of Justice, Consecration
        3 => &[2973, 1510, 13813], // Raptor Strike, Volley, Explosive Trap
        4 => &[1752, 2094, 2098],  // Sinister Strike, Blind, Eviscerate
        5 => &[8092, 589, 8122],   // Mind Blast, Shadow Word: Pain, Psychic Scream
        7 => &[8050, 32182, 2825, 403], // Flame Shock, Heroism, Bloodlust, Lightning Bolt
        8 => &[133, 10, 116],      // Fireball, Blizzard, Frostbolt
        9 => &[686, 5740, 5782],   // Shadow Bolt, Rain of Fire, Fear
        11 => &[8921, 5176, 16914], // Moonfire, Wrath, Hurricane
        _ => &[],
    }
}

/// The first free inventory slot across a player's carried `items`: a backpack slot first, then a
/// slot inside an equipped bag. Pure over the item list — with synchronous placement, an item is in
/// `items` before the next grant scans, so a same-tick batch lands in distinct slots without any
/// slot reservation. upstream: `Player::CanStoreItem` scanning the backpack then the equipped bags.
pub(crate) fn first_free_slot_in(items: &[OwnedItem]) -> Option<(u8, u8)> {
    let taken = |bag: u8, slot: u8| {
        items
            .iter()
            .any(|item| item.bag == bag && item.slot == slot)
    };
    if let Some(slot) = (BACKPACK_START..BACKPACK_END).find(|&slot| !taken(BUILTIN_BAG, slot)) {
        return Some((BUILTIN_BAG, slot));
    }
    for bag in items.iter().filter(|item| {
        item.bag == BUILTIN_BAG
            && item.container_slots > 0
            && (inventory::FIRST_BAG_SLOT..=inventory::LAST_BAG_SLOT).contains(&item.slot)
    }) {
        if let Some(slot) = (0..bag.container_slots).find(|&slot| !taken(bag.slot, slot)) {
            return Some((bag.slot, slot));
        }
    }
    None
}

/// The client item-quality colour (`AARRGGBB` hex) for `quality` (0 grey … 6 artifact). upstream:
/// `ItemQualityColors`.
pub(crate) fn quality_color(quality: u8) -> &'static str {
    match quality {
        0 => "ff9d9d9d",
        1 => "ffffffff",
        2 => "ff1eff00",
        3 => "ff0070dd",
        4 => "ffa335ee",
        5 => "ffff8000",
        _ => "ffe6cc80",
    }
}

/// Format `copper` as a `WoW` money string (`"12g 3s 4c"`). Silver shows only under 50g and copper
/// only under 10g, exactly like the client tooltips. upstream: `ChatHelper::formatMoney`.
pub(crate) fn format_money(copper: u32) -> String {
    if copper == 0 {
        return "0".to_owned();
    }
    let gold = copper / 10_000;
    let silver = (copper % 10_000) / 100;
    let rest = copper % 100;
    let mut parts: Vec<String> = Vec::new();
    if gold > 0 {
        parts.push(format!("{gold}g"));
    }
    if silver > 0 && gold < 50 {
        parts.push(format!("{silver}s"));
    }
    if rest > 0 && gold < 10 {
        parts.push(format!("{rest}c"));
    }
    parts.join(" ")
}

/// A clickable item chat link `|cCOLOR|Hitem:ENTRY:0:0:0|h[Name]|h|r`. upstream:
/// `ChatHelper::formatItem`.
pub(crate) fn item_chat_link(entry: u32, name: &str, quality: u8) -> String {
    format!(
        "|c{}|Hitem:{entry}:0:0:0|h[{name}]|h|r",
        quality_color(quality)
    )
}

/// Every trade-goods (`item_template.class = 7`) entry with its name and quality, loaded once and
/// shared across map tasks. The reagent pool the bots advertise grinding, and the lookup table for
/// pricing a trade good a bot is selling. upstream: `ItemUsageValue::GetAllReagentItemIdsForCraftingSkillsVector`.
pub(crate) fn trade_goods(pool: &PgPool) -> &'static [(u32, String, u8)] {
    static CACHE: std::sync::OnceLock<Vec<(u32, String, u8)>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        block_on_in_place(async {
            sqlx::query_as::<_, (i32, String, i16)>(
                "SELECT entry, name, quality FROM vanilla.item_template WHERE class = 7 AND name <> ''",
            )
            .fetch_all(pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading trade goods");
            Vec::new()
        })
        .into_iter()
        .filter_map(|(entry, name, quality)| {
            u32::try_from(entry)
                .ok()
                .map(|entry| (entry, name, u8::try_from(quality).unwrap_or(0)))
        })
        .collect()
    })
}

/// Whether `(bag, slot)` is a bank location: a core bank slot of the built-in container, or any
/// slot of a purchased bank bag. upstream: `Player::IsBankPos`.
pub(crate) fn is_bank_slot(bag: u8, slot: u8) -> bool {
    (bag == inventory::BUILTIN_BAG
        && (inventory::BANK_ITEM_START..inventory::BANK_BAG_END).contains(&slot))
        || (inventory::BANK_BAG_START..inventory::BANK_BAG_END).contains(&bag)
}
