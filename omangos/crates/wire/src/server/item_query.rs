//! `SMSG_ITEM_QUERY_SINGLE_RESPONSE` — the item template the client caches in `ItemCache.wdb`.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_ITEM_QUERY_SINGLE_RESPONSE` `0x58` | found: ~120 fields; not found: one `u32` |
//!
//! ## Not found is the entry with its HIGH BIT set
//!
//! `data << uint32(item | 0x80000000)` and nothing else. It is not an empty body and it is not a
//! separate opcode: the client tells the two replies apart by that one bit, so an entry above
//! `0x7FFFFFFF` could not be reported missing at all — which is fine, because no `item_template`
//! entry is anywhere near it.
//!
//! ## Consumables always send subclass ZERO
//!
//! `data << (pProto->Class == ITEM_CLASS_CONSUMABLE ? uint32(0) : pProto->SubClass)`, under the
//! reference's own comment "client known only 0 subclass (and 1-2 obsolute subclasses)". The
//! stored subclass is NOT sent for class 0. This is a wire rule, not a data rule — the server's
//! own copy keeps the real value.
//!
//! ## Three empty names follow the real one
//!
//! `data << name` and then three literal `uint8(0x00)`s, with the comment "blizz not send name
//! there". They are empty C-strings, not absent fields: dropping them takes three bytes out of
//! the middle of the body.
//!
//! ## The reputation RANK is conditional on the FACTION
//!
//! `data << (pProto->RequiredReputationFaction > 0 ? pProto->RequiredReputationRank : 0)`. The
//! field is always written — only its value is gated — so this changes no offset.
//!
//! ## A spell slot naming an unknown spell writes a DIFFERENT six words
//!
//! The loop looks the spell up in `sSpellTemplate` first. A slot whose spell exists writes
//! `(id, trigger, charges)` and then either the item's own cooldown triple or the spell's DBC one,
//! chosen by `SpellCooldown >= 0 || SpellCategoryCooldown >= 0`. A slot whose spell does NOT exist
//! writes `0, 0, 0, -1, 0, -1` — note the two `-1`s, which are not what an all-zero slot sends.
//! Both are six words, so the choice never shifts anything; it only decides what the client
//! caches.
//!
//! upstream: classic/src/game/Entities/ItemHandler.cpp
//! `WorldSession::HandleItemQuerySingleOpcode` (:284-420);
//! classic/src/game/Entities/ItemPrototype.h `struct ItemPrototype` (:440-502).

use crate::ServerOpcode;
use crate::opcodes::SMSG_ITEM_QUERY_SINGLE_RESPONSE;

/// The number of stat slots the response always carries.
/// upstream: `MAX_ITEM_PROTO_STATS`.
pub const ITEM_STATS: usize = 10;

/// The number of damage slots the response always carries.
/// upstream: `MAX_ITEM_PROTO_DAMAGES`.
pub const ITEM_DAMAGES: usize = 5;

/// The number of spell slots the response always carries.
/// upstream: `MAX_ITEM_PROTO_SPELLS`.
pub const ITEM_SPELLS: usize = 5;

/// One `(type, value)` stat pair. The value is SIGNED — `_ItemStat::ItemStatValue` is an `int32`,
/// and a negative stat is a real thing (cursed items).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemStat {
    /// The `ITEM_MOD_*` id. A plain `uint32`: the reference writes it unvalidated, and the client
    /// ignores an id it does not know rather than mis-rendering the tooltip.
    pub stat_type: u32,
    /// The amount, signed.
    pub value: i32,
}

/// One damage slot: a float range and a school.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ItemDamage {
    /// Minimum damage.
    pub minimum: f32,
    /// Maximum damage.
    pub maximum: f32,
    /// The `SpellSchool` id, a plain `uint32`.
    pub school: u32,
}

/// One of the five spell slots, already resolved: see the module doc for the two shapes the
/// reference chooses between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemSpell {
    /// `Spell.dbc` id, or `0` for an empty slot.
    pub spell: u32,
    /// The `ITEM_SPELLTRIGGER_*` id. A plain `uint32` — the reference writes
    /// `pProto->Spells[i].SpellTrigger` with no validation, and 1.12 uses values the typed model
    /// did not carry.
    pub trigger: u32,
    /// Charges. SIGNED: the reference's own comment is "let the database control the sign here.
    /// negative means that the item should be consumed once the charges are consumed".
    pub charges: i32,
    /// Cooldown in milliseconds, or `-1` for an unresolvable slot.
    pub cooldown: i32,
    /// `SpellCategory.dbc` id.
    pub category: u32,
    /// Category cooldown in milliseconds, or `-1` for an unresolvable slot.
    pub category_cooldown: i32,
}

impl ItemSpell {
    /// The slot the reference writes when `sSpellTemplate.LookupEntry` finds nothing: `0, 0, 0,
    /// -1, 0, -1`. NOT an all-zero slot — the two `-1`s are the difference.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:394-400).
    #[must_use]
    pub const fn unresolved() -> Self {
        Self {
            spell: 0,
            trigger: 0,
            charges: 0,
            cooldown: -1,
            category: 0,
            category_cooldown: -1,
        }
    }
}

/// Everything the found reply carries, in no particular order — [`item_query_response`] decides
/// the order, which is the part that matters.
///
/// Every integer is the plain word the reference writes. Fields the DB stores signed and the
/// reference holds unsigned (`allowed_class`, `allowed_race`, `material`) are reinterpreted by the
/// caller rather than clamped: `-1` means "everyone" / "none", and clamping it to `0` would mean
/// "nobody" / "the first material".
#[derive(Debug, Clone, Default)]
pub struct ItemTemplate {
    /// `item_template.entry`.
    pub entry: u32,
    /// `ItemClass.dbc` id.
    pub class: u32,
    /// `ItemSubClass.dbc` id. Forced to `0` for a consumable by [`item_query_response`].
    pub subclass: u32,
    /// The item's name, localized.
    pub name: String,
    /// `ItemDisplayInfo.dbc` id.
    pub display_id: u32,
    /// Quality (0 poor … 6 artifact).
    pub quality: u32,
    /// `ITEM_FLAG_*` bitfield.
    pub flags: u32,
    /// Vendor buy price, in copper.
    pub buy_price: u32,
    /// Vendor sell price, in copper.
    pub sell_price: u32,
    /// `INVTYPE_*`.
    pub inventory_type: u32,
    /// Class mask; `0xFFFF_FFFF` is everyone.
    pub allowed_class: u32,
    /// Race mask; `0xFFFF_FFFF` is everyone.
    pub allowed_race: u32,
    /// Item level.
    pub item_level: u32,
    /// Level required to equip or use.
    pub required_level: u32,
    /// `SkillLine.dbc` id.
    pub required_skill: u32,
    /// Rank in that skill.
    pub required_skill_rank: u32,
    /// `Spell.dbc` id the player must know.
    pub required_spell: u32,
    /// PvP rank required.
    pub required_honor_rank: u32,
    /// City rank required.
    pub required_city_rank: u32,
    /// `Faction.dbc` id whose standing gates the item.
    pub required_faction: u32,
    /// The standing required. Written as `0` unless `required_faction` is non-zero; see the
    /// module doc.
    pub required_faction_rank: u32,
    /// Unique-count cap, `0` for unlimited.
    pub max_count: u32,
    /// Stack size.
    pub stackable: u32,
    /// Slots, for a container.
    pub container_slots: u32,
    /// The ten stat slots.
    pub stats: [ItemStat; ITEM_STATS],
    /// The five damage slots.
    pub damages: [ItemDamage; ITEM_DAMAGES],
    /// Armour value.
    pub armor: u32,
    /// The six resistances, in the reference's order: holy, fire, nature, frost, shadow, arcane.
    pub resistances: [u32; 6],
    /// Weapon speed, in milliseconds.
    pub delay: u32,
    /// `ITEM_SUBCLASS_*` of the ammo this fires.
    pub ammo_type: u32,
    /// The ranged range modifier, a float.
    pub ranged_mod_range: f32,
    /// The five spell slots.
    pub spells: [ItemSpell; ITEM_SPELLS],
    /// `BIND_*`.
    pub bonding: u32,
    /// The flavour text, localized.
    pub description: String,
    /// `page_text` id, for a readable.
    pub page_text: u32,
    /// The language that page is written in.
    pub language: u32,
    /// The page's material (parchment, stone, …).
    pub page_material: u32,
    /// The quest this item starts.
    pub start_quest: u32,
    /// `Lock.dbc` id.
    pub lock_id: u32,
    /// `Material.dbc` id; `0xFFFF_FFFF` for "none".
    pub material: u32,
    /// `SHEATHETYPE_*`.
    pub sheath: u32,
    /// `ItemRandomProperties.dbc` id.
    pub random_property: u32,
    /// Block value, for a shield.
    pub block: u32,
    /// `ItemSet.dbc` id.
    pub item_set: u32,
    /// Maximum durability.
    pub max_durability: u32,
    /// `AreaTable.dbc` id the item is restricted to.
    pub area: u32,
    /// `Map.dbc` id the item is restricted to.
    pub map: u32,
    /// `BAG_FAMILY_*`.
    pub bag_family: u32,
}

/// `SMSG_ITEM_QUERY_SINGLE_RESPONSE` for a template that does not exist.
///
/// The entry with its high bit set, and nothing else; see the module doc.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp (:415-418).
#[must_use]
pub fn item_not_found(entry: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_ITEM_QUERY_SINGLE_RESPONSE,
        (entry | 0x8000_0000).to_le_bytes().to_vec(),
    )
}

/// `SMSG_ITEM_QUERY_SINGLE_RESPONSE` for a template that exists.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp
/// `WorldSession::HandleItemQuerySingleOpcode` (:302-414).
#[must_use]
pub fn item_query_response(item: &ItemTemplate) -> (ServerOpcode, Vec<u8>) {
    /// `ITEM_CLASS_CONSUMABLE`. upstream: classic/src/game/Entities/ItemPrototype.h.
    const ITEM_CLASS_CONSUMABLE: u32 = 0;

    let mut body = Vec::with_capacity(600); // the reference's own "guess size"
    let word = |value: u32, body: &mut Vec<u8>| body.extend_from_slice(&value.to_le_bytes());

    word(item.entry, &mut body);
    word(item.class, &mut body);
    // The client knows only subclass 0 for consumables; see the module doc.
    word(
        if item.class == ITEM_CLASS_CONSUMABLE {
            0
        } else {
            item.subclass
        },
        &mut body,
    );
    body.extend_from_slice(item.name.as_bytes());
    body.push(0);
    // Name2, Name3, Name4 — three empty C-strings, not absent fields.
    body.extend_from_slice(&[0, 0, 0]);
    for value in [
        item.display_id,
        item.quality,
        item.flags,
        item.buy_price,
        item.sell_price,
        item.inventory_type,
        item.allowed_class,
        item.allowed_race,
        item.item_level,
        item.required_level,
        item.required_skill,
        item.required_skill_rank,
        item.required_spell,
        item.required_honor_rank,
        item.required_city_rank,
        item.required_faction,
        // The rank rides out only when a faction is set; the FIELD is always written.
        if item.required_faction > 0 {
            item.required_faction_rank
        } else {
            0
        },
        item.max_count,
        item.stackable,
        item.container_slots,
    ] {
        word(value, &mut body);
    }
    for stat in &item.stats {
        word(stat.stat_type, &mut body);
        body.extend_from_slice(&stat.value.to_le_bytes());
    }
    for damage in &item.damages {
        body.extend_from_slice(&damage.minimum.to_le_bytes());
        body.extend_from_slice(&damage.maximum.to_le_bytes());
        word(damage.school, &mut body);
    }
    word(item.armor, &mut body);
    for resistance in item.resistances {
        word(resistance, &mut body);
    }
    word(item.delay, &mut body);
    word(item.ammo_type, &mut body);
    body.extend_from_slice(&item.ranged_mod_range.to_le_bytes());
    for spell in &item.spells {
        word(spell.spell, &mut body);
        word(spell.trigger, &mut body);
        body.extend_from_slice(&spell.charges.to_le_bytes());
        body.extend_from_slice(&spell.cooldown.to_le_bytes());
        word(spell.category, &mut body);
        body.extend_from_slice(&spell.category_cooldown.to_le_bytes());
    }
    word(item.bonding, &mut body);
    body.extend_from_slice(item.description.as_bytes());
    body.push(0);
    for value in [
        item.page_text,
        item.language,
        item.page_material,
        item.start_quest,
        item.lock_id,
        item.material,
        item.sheath,
        item.random_property,
        item.block,
        item.item_set,
        item.max_durability,
        item.area,
        // "Added in 1.12.x & 2.0.1 client branch" — the reference's own note on this field.
        item.map,
        item.bag_family,
    ] {
        word(value, &mut body);
    }
    (SMSG_ITEM_QUERY_SINGLE_RESPONSE, body)
}

#[cfg(test)]
mod tests {
    use super::{
        ItemDamage, ItemSpell, ItemStat, ItemTemplate, item_not_found, item_query_response,
    };

    /// A not-found reply is the entry with the high bit set — four bytes, not an empty body.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:415-418).
    #[test]
    fn a_missing_item_sets_the_high_bit_on_its_entry() {
        let (opcode, body) = item_not_found(12_345);
        assert_eq!(u16::from(opcode), 0x0058, "Opcodes.h:126");
        assert_eq!(body, 0x8000_3039_u32.to_le_bytes().to_vec());
        assert_eq!(body.len(), 4);
        assert_eq!(0x8000_3039_u32 & 0x7FFF_FFFF, 12_345, "the entry survives");
    }

    /// The three quirks that change what is on the wire: the consumable subclass, the three empty
    /// names, and the reputation rank gated on the faction.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:305-307, :308-310, :327).
    #[test]
    fn the_head_carries_the_references_three_quirks() {
        // Arrange: a consumable whose stored subclass is NOT zero, with a reputation rank set but
        // no faction to hang it on.
        let item = ItemTemplate {
            entry: 4540,
            class: 0, // ITEM_CLASS_CONSUMABLE
            subclass: 3,
            name: "Tough Hunk of Bread".to_owned(),
            required_faction: 0,
            required_faction_rank: 7,
            ..ItemTemplate::default()
        };

        // Act
        let (_, body) = item_query_response(&item);

        // Assert: entry, class, then a ZERO subclass.
        assert_eq!(body.get(..4), Some(&4540_u32.to_le_bytes()[..]));
        assert_eq!(body.get(4..8), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(8..12),
            Some(&0_u32.to_le_bytes()[..]),
            "a consumable's subclass is forced to 0, whatever is stored",
        );
        // The name, then THREE empty strings.
        let name_end = 12 + "Tough Hunk of Bread".len() + 1;
        assert_eq!(
            body.get(12..name_end - 1),
            Some(&b"Tough Hunk of Bread"[..])
        );
        assert_eq!(body.get(name_end..name_end + 3), Some(&[0, 0, 0][..]));

        // …and the rank is zeroed because the faction is: it sits 16 words past the names.
        let rank_at = name_end + 3 + 16 * 4;
        assert_eq!(
            body.get(rank_at..rank_at + 4),
            Some(&0_u32.to_le_bytes()[..]),
            "no faction means no rank, even though 7 was stored",
        );

        // A non-consumable keeps its subclass.
        let weapon = ItemTemplate {
            class: 2,
            subclass: 7,
            ..ItemTemplate::default()
        };
        assert_eq!(
            item_query_response(&weapon).1.get(8..12),
            Some(&7_u32.to_le_bytes()[..]),
        );

        // …and a set faction lets the rank through.
        let tabard = ItemTemplate {
            required_faction: 76,
            required_faction_rank: 7,
            ..ItemTemplate::default()
        };
        let (_, body) = item_query_response(&tabard);
        let rank_at = 12 + 1 + 3 + 16 * 4;
        assert_eq!(
            body.get(rank_at..rank_at + 4),
            Some(&7_u32.to_le_bytes()[..])
        );
    }

    /// An unresolvable spell slot is `0, 0, 0, -1, 0, -1` — NOT six zeros.
    ///
    /// Both shapes are six words, so this never shifts the body; it decides what the client
    /// caches, and a slot of six zeros claims a real cooldown of zero rather than "unknown".
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:394-400).
    #[test]
    fn an_unresolved_spell_slot_carries_two_minus_ones() {
        // Arrange / Act
        let unresolved = ItemSpell::unresolved();
        let item = ItemTemplate {
            spells: [unresolved; 5],
            ..ItemTemplate::default()
        };
        let (_, body) = item_query_response(&item);

        // Assert
        assert_eq!(unresolved.cooldown, -1);
        assert_eq!(unresolved.category_cooldown, -1);
        assert_ne!(unresolved, ItemSpell::default(), "not an all-zero slot");

        // The block starts after the head: 3 words + 4 name bytes + 20 words + 10 stat pairs +
        // 5 damage triples + 8 words (armor, six resistances, delay) + ammo + range.
        let head = 3 * 4 + 4 + 20 * 4 + 10 * 8 + 5 * 12 + 8 * 4 + 4 + 4;
        let mut want = Vec::new();
        for _ in 0..5 {
            want.extend_from_slice(&0_u32.to_le_bytes());
            want.extend_from_slice(&0_u32.to_le_bytes());
            want.extend_from_slice(&0_i32.to_le_bytes());
            want.extend_from_slice(&(-1_i32).to_le_bytes());
            want.extend_from_slice(&0_u32.to_le_bytes());
            want.extend_from_slice(&(-1_i32).to_le_bytes());
        }
        assert_eq!(body.get(head..head + 5 * 24), Some(&want[..]));
    }

    /// The whole body is a fixed length plus its two strings, and the stat values and charges are
    /// SIGNED.
    ///
    /// A negative stat is real (cursed items) and a negative charge count is the reference's own
    /// "consumed once the charges are consumed" convention; clamping either to zero would change
    /// what the client shows.
    ///
    /// upstream: classic/src/game/Entities/ItemPrototype.h `_ItemStat` (:414-418), `_Spell`
    /// (:419-428).
    #[test]
    fn the_body_is_fixed_length_plus_its_two_strings() {
        // Arrange
        let item = ItemTemplate {
            name: "Cursed Vision".to_owned(),
            description: "It watches.".to_owned(),
            stats: [ItemStat {
                stat_type: 5,
                value: -10,
            }; 10],
            damages: [ItemDamage {
                minimum: 1.5,
                maximum: 2.5,
                school: 3,
            }; 5],
            spells: [ItemSpell {
                spell: 100,
                trigger: 1,
                charges: -1,
                cooldown: 0,
                category: 0,
                category_cooldown: 0,
            }; 5],
            ..ItemTemplate::default()
        };

        // Act
        let (_, body) = item_query_response(&item);

        // Assert: 3 + 20 words head, 4 name-terminator bytes, 10 pairs, 5 triples, 8 words,
        // ammo + range, 5 spell records, bonding, the description, 14 trailing words.
        let fixed = 3 * 4 + 4 + 20 * 4 + 10 * 8 + 5 * 12 + 8 * 4 + 4 + 4 + 5 * 24 + 4 + 14 * 4;
        assert_eq!(
            body.len(),
            fixed + "Cursed Vision".len() + "It watches.".len() + 1
        );

        // The signed fields survive as bit patterns.
        let stats_at = 3 * 4 + "Cursed Vision".len() + 1 + 3 + 20 * 4;
        assert_eq!(
            body.get(stats_at + 4..stats_at + 8),
            Some(&(-10_i32).to_le_bytes()[..]),
            "a negative stat value is not clamped",
        );
    }
}
