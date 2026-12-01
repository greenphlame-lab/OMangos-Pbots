//! Stage 7: `item_instance` / `character_inventory` -> the target's item tables.
//!
//! Two transforms here are easy to get wrong and silent when wrong:
//!
//! **`character_inventory.bag` changes meaning.** Upstream it holds the *container's item guid*
//! (`0` = carried directly); this port stores the container's *slot* (`255` = the built-in bag,
//! 19..22 equipped bags, 63..68 bank bags), because that is the value
//! `IsEquipmentPos`/`IsInventoryPos`/`IsBankPos` expect. Copying the column across would put an
//! item guid where a slot index belongs and scatter every bagged item.
//!
//! **`enchantments` is a packed blob.** Upstream writes 7 slots x (id, duration, charges) as 21
//! space-separated decimals; the target has typed columns for the two slots it keeps. Slots 2..6
//! are the random-property enchantments, which this schema regenerates from `randomprop_id`.
//!
//! upstream: classic/src/game/Entities/Item.cpp (`Item::LoadFromDB`, `Item::SaveToDB`),
//! classic/src/game/Entities/Player.cpp (`Player::_LoadInventory`)

use std::collections::HashMap;

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use super::idmap::{Allocator, IdMap, Kind};
use super::preflight::Plan;
use super::report::{Report, Topic};
use super::row::{Row, int_list};
use super::scope::{Scope, in_list};

/// The sentinel this port uses for "carried directly, not in a container".
/// upstream-equivalent: `INVENTORY_SLOT_BAG_0`. See `world-core`'s `inventory::BUILTIN_BAG`.
const BUILTIN_BAG: i16 = 255;

/// Upstream's enchantment slot count; each slot is (id, duration, charges).
/// upstream: classic/src/game/Entities/Item.h `MAX_ENCHANTMENT_SLOT`
const ENCHANTMENT_SLOTS: usize = 7;

/// The two enchantment slots the target keeps as columns.
/// upstream: `PERM_ENCHANTMENT_SLOT` = 0, `TEMP_ENCHANTMENT_SLOT` = 1.
const PERM_SLOT: usize = 0;
const TEMP_SLOT: usize = 1;

/// The columns read from `item_instance`, in the order the accessors below expect.
const ITEM_COLUMNS: &str = "guid, owner_guid, itemEntry, creatorGuid, giftCreatorGuid, count, \
     duration, charges, flags, enchantments, randomPropertyId, durability, itemTextId";

/// How many fields [`ITEM_COLUMNS`] selects.
const ITEM_FIELDS: usize = 13;

/// One item's enchantment state, as the target models it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Enchantments {
    /// The permanent enchantment's `SpellItemEnchantment.dbc` id.
    pub perm: i32,
    /// The temporary enchantment's id, if one is applied.
    pub temp: Option<i32>,
    /// How much longer the temporary enchantment lasts, in milliseconds.
    pub temp_remaining_ms: i64,
}

/// Parses upstream's packed `enchantments` blob.
///
/// # Errors
/// Returns an error if the blob is not 21 integers.
pub fn parse_enchantments(blob: &str) -> Result<Enchantments> {
    let values = int_list(blob).context("parsing the packed enchantments blob")?;
    // Upstream writes exactly `MAX_ENCHANTMENT_SLOT * 3` fields. A different width means a
    // different core wrote it, and guessing which slots are which would silently move enchantments.
    if values.len() != ENCHANTMENT_SLOTS * 3 {
        anyhow::bail!(
            "enchantments blob has {} fields, expected {} ({ENCHANTMENT_SLOTS} slots x 3)",
            values.len(),
            ENCHANTMENT_SLOTS * 3
        );
    }
    let field =
        |slot: usize, offset: usize| -> i64 { values.get(slot * 3 + offset).copied().unwrap_or(0) };
    let temp_id = i32::try_from(field(TEMP_SLOT, 0)).unwrap_or(0);
    Ok(Enchantments {
        perm: i32::try_from(field(PERM_SLOT, 0)).unwrap_or(0),
        temp: (temp_id != 0).then_some(temp_id),
        temp_remaining_ms: field(TEMP_SLOT, 1),
    })
}

/// Parses upstream's packed `charges` blob, keeping the slot the target has a column for.
///
/// Upstream stores five per-spell charge counters (`MAX_ITEM_PROTO_SPELLS`); the target keeps one.
/// Returns the surviving value and how many further non-zero counters were dropped.
///
/// # Errors
/// Returns an error if the blob is not made of integers.
pub fn parse_charges(blob: &str) -> Result<(Option<i32>, usize)> {
    let values = int_list(blob).context("parsing the packed charges blob")?;
    let first = values.first().copied().unwrap_or(0);
    let dropped = values.iter().skip(1).filter(|value| **value != 0).count();
    Ok((
        (first != 0).then(|| i32::try_from(first).unwrap_or(0)),
        dropped,
    ))
}

/// Translates upstream's `bag` (a container's item guid, `0` when carried directly) into this
/// port's `bag` (the container's slot, [`BUILTIN_BAG`] when carried directly).
///
/// `containers` maps a container's item guid to the slot it occupies.
///
/// # Errors
/// Returns an error if the row names a container that is not in the character's own slots — that
/// would mean an item inside a bag nobody is carrying, and placing it anywhere would be a guess.
pub fn translate_bag(bag: i64, containers: &HashMap<i64, i16>) -> Result<i16> {
    if bag == 0 {
        return Ok(BUILTIN_BAG);
    }
    containers.get(&bag).copied().with_context(|| {
        format!("inventory row names container item {bag}, which is in no inventory slot")
    })
}

/// Migrates every in-scope character's items.
///
/// # Errors
/// Returns an error if a source read, a transform, or an insert fails.
pub async fn migrate(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    plan: &Plan,
    map: &mut IdMap,
    items: &mut Allocator,
    report: &mut Report,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .context("reading the clock")?
        .as_secs();
    let now = i64::try_from(now).unwrap_or(0);

    let (lines, escrow_owner) = read_source_items(source, &guids)?;

    let mut dropped_entries = 0_usize;
    let mut dropped_charges = 0_usize;
    let mut zeroed_creators = 0_usize;
    let mut gifts: Vec<(i64, i64, i64, i64)> = Vec::new();

    for row in Row::parse_all(&lines, ITEM_FIELDS)? {
        let old_guid = row.int(0)?;
        let entry = row.int(2)?;
        if !plan.keeps_item(entry) {
            dropped_entries += 1;
            continue;
        }
        let new_guid = items.next()?;
        let holder = match row.int(1)? {
            0 => escrow_owner.get(&old_guid).copied().unwrap_or(0),
            recorded => recorded,
        };
        let holder = map.require(Kind::Character, holder)?;
        let enchant = parse_enchantments(row.str(9)?)
            .with_context(|| format!("item {old_guid} (entry {entry})"))?;
        let (charges, extra) = parse_charges(row.str(7)?)?;
        dropped_charges += extra;

        // An item crafted by a character that is not being migrated keeps the item and loses only
        // the "Crafted by" line. Dropping the item because its crafter was a bot would be absurd.
        let creator = row.int(3)?;
        let creator = if creator == 0 {
            None
        } else {
            let mapped = map.get(Kind::Character, creator);
            if mapped.is_none() {
                zeroed_creators += 1;
            }
            mapped
        };

        // `temp_enchant_expires_at` is an absolute unix second; upstream stores the milliseconds
        // remaining at save time. Because the source realm is frozen for the cutover, "now plus
        // what was left" is exactly right when the player next logs in.
        let temp_expires = enchant
            .temp
            .filter(|_| enchant.temp_remaining_ms > 0)
            .map(|_| now + enchant.temp_remaining_ms / 1000);

        sqlx::query(
            "INSERT INTO vanilla.item_instance \
                 (item_guid, owner_guid, entry, stack_count, durability, temp_enchant_id, \
                  temp_enchant_expires_at, perm_enchant_id, randomprop_id, duration, dyn_flags, \
                  creator_guid, item_text_id, spell_charges) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(new_guid)
        .bind(holder)
        .bind(i32::try_from(entry).unwrap_or(0))
        .bind(i32::try_from(row.int(5)?).unwrap_or(1))
        .bind(row.opt_int(11)?.map(|d| i32::try_from(d).unwrap_or(0)))
        .bind(enchant.temp)
        .bind(temp_expires)
        .bind(enchant.perm)
        .bind(i32::try_from(row.int(10)?).unwrap_or(0))
        .bind(
            row.opt_int(6)?
                .filter(|d| *d > 0)
                .map(|d| i32::try_from(d).unwrap_or(0)),
        )
        .bind(i32::try_from(row.int(8)?).unwrap_or(0))
        .bind(creator)
        .bind(i32::try_from(row.int(12)?).unwrap_or(0))
        .bind(charges)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("inserting item_instance for source item {old_guid}"))?;
        map.insert(Kind::Item, old_guid, new_guid)?;

        // `giftCreatorGuid` has no column here; wrapped-gift state lives in its own table.
        let gift_creator = row.int(4)?;
        if gift_creator != 0 {
            gifts.push((old_guid, gift_creator, entry, row.int(8)?));
        }
    }

    wrap_gifts(tx, &gifts, map, report).await?;
    inventory(source, tx, &guids, map, report).await?;
    loot(source, tx, &guids, map).await?;
    summarise(dropped_entries, dropped_charges, zeroed_creators, report);
    tracing::info!(items = map.len(Kind::Item), "migrated items");
    Ok(())
}

/// Re-wraps the gifts whose wrapper survived. `giftCreatorGuid` is a column upstream and a row in
/// `character_gifts` here.
async fn wrap_gifts(
    tx: &mut Transaction<'_, Postgres>,
    gifts: &[(i64, i64, i64, i64)],
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    for (item, gift_creator, entry, flags) in gifts.iter().copied() {
        // Without the wrapper's creator the gift cannot be attributed, so it arrives unwrapped —
        // the item itself is untouched.
        let Some(owner) = map.get(Kind::Character, gift_creator) else {
            report.note(
                Topic::Notes,
                format!("item {item}: gift wrapper's creator was not migrated; unwrapping it"),
            );
            continue;
        };
        sqlx::query(
            "INSERT INTO vanilla.character_gifts (item_guid, owner_guid, entry, flags) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (item_guid) DO NOTHING",
        )
        .bind(map.require(Kind::Item, item)?)
        .bind(owner)
        .bind(i32::try_from(entry).unwrap_or(0))
        .bind(i32::try_from(flags).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting character_gifts")?;
    }
    Ok(())
}

/// Records what this stage could not carry, so the reconciliation deltas have an explanation.
fn summarise(
    dropped_entries: usize,
    dropped_charges: usize,
    zeroed_creators: usize,
    report: &mut Report,
) {
    if dropped_entries > 0 {
        report.note(
            Topic::ContentDrift,
            format!("dropped {dropped_entries} item(s) whose template is absent from the target"),
        );
    }
    if dropped_charges > 0 {
        report.note(
            Topic::Unrepresentable,
            format!(
                "item_instance.charges slots 2-5 — {dropped_charges} non-zero per-spell charge \
                 counter(s) dropped; the target keeps one"
            ),
        );
    }
    if zeroed_creators > 0 {
        report.note(
            Topic::Notes,
            format!(
                "{zeroed_creators} item(s) lost their \"Crafted by\" attribution because the \
                 crafter was not migrated; the items themselves are intact"
            ),
        );
    }
}

/// Reads every item an in-scope character owns, plus the ones escrowed in their mail or auctions.
///
/// Two indexed passes rather than one join: upstream's `mail_items.item_guid` is only the second
/// half of a composite primary key and `auction.itemguid` is unindexed, so a single
/// `LEFT JOIN ... OR ...` over `item_instance` degrades to a full scan of every item on the realm
/// (136k rows on the realm this was written against) and never finishes.
///
/// Returns the raw rows and, for items held in escrow, the owner to attribute them to. Items in the
/// mail or on the auction house are in nobody's bags, and upstream may leave their `owner_guid` at 0
/// while the mail or auction row carries the real owner — but this schema's `item_instance
/// .owner_guid` is a NOT NULL foreign key to `character`, so every item needs a real one. The mail's
/// receiver and the auction's seller are exactly who the world server assigns when the mail or
/// auction resolves.
fn read_source_items(source: &MariaDb, guids: &str) -> Result<(Vec<String>, HashMap<i64, i64>)> {
    let mut lines = source.query_lines(&format!(
        "SELECT {ITEM_COLUMNS} FROM item_instance WHERE owner_guid IN ({guids}) ORDER BY guid"
    ))?;
    let owned: std::collections::HashSet<i64> = Row::parse_all(&lines, ITEM_FIELDS)?
        .iter()
        .map(|row| row.int(0))
        .collect::<Result<_>>()?;

    let mut escrow_owner: HashMap<i64, i64> = HashMap::new();
    for sql in [
        format!(
            "SELECT mi.item_guid, m.receiver FROM mail_items mi JOIN mail m ON m.id = mi.mail_id \
             WHERE m.receiver IN ({guids})"
        ),
        format!("SELECT a.itemguid, a.itemowner FROM auction a WHERE a.itemowner IN ({guids})"),
    ] {
        for row in Row::parse_all(&source.query_lines(&sql)?, 2)? {
            let item = row.int(0)?;
            if !owned.contains(&item) {
                escrow_owner.insert(item, row.int(1)?);
            }
        }
    }
    if !escrow_owner.is_empty() {
        let extra = in_list(&escrow_owner.keys().copied().collect::<Vec<_>>());
        lines.extend(source.query_lines(&format!(
            "SELECT {ITEM_COLUMNS} FROM item_instance WHERE guid IN ({extra}) ORDER BY guid"
        ))?);
    }
    Ok((lines, escrow_owner))
}

/// Places every migrated item, translating the bag column's meaning.
async fn inventory(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, bag, slot, item FROM character_inventory WHERE guid IN ({guids}) \
         ORDER BY guid, bag, slot"
    ))?;
    let rows = Row::parse_all(&lines, 4)?;

    // A container's own row is the one carried directly (`bag = 0`); its `slot` is what the target
    // wants in the `bag` column of everything inside it. Built per character, because item guids
    // are only unique globally by accident of allocation.
    let mut containers: HashMap<i64, HashMap<i64, i16>> = HashMap::new();
    for row in &rows {
        if row.int(1)? == 0 {
            containers
                .entry(row.int(0)?)
                .or_default()
                .insert(row.int(3)?, i16::try_from(row.int(2)?).unwrap_or(0));
        }
    }

    // Silvermoon (our fork): CMaNGOS keys `character_inventory` on the item alone, so two items can
    // share one (bag, slot). The target keys on (owner, bag, slot), and `ON CONFLICT DO NOTHING`
    // would silently drop the second item's placement (reconcile then rolls the run back). Every
    // occupied slot is collected first, then a colliding item moves to a free backpack slot.
    let empty = HashMap::new();
    let mut placements = Vec::with_capacity(rows.len());
    let mut skipped = 0_usize;
    for row in &rows {
        let owner_old = row.int(0)?;
        // An item dropped for content drift has no target row to place.
        let Some(item) = map.get(Kind::Item, row.int(3)?) else {
            skipped += 1;
            continue;
        };
        let bag = translate_bag(row.int(1)?, containers.get(&owner_old).unwrap_or(&empty))?;
        let slot = i16::try_from(row.int(2)?).unwrap_or(0);
        placements.push((owner_old, bag, slot, item));
    }
    let placements = resolve_slot_collisions(placements, report)?;

    for (owner_old, bag, slot, item) in placements {
        sqlx::query(
            "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(map.require(Kind::Character, owner_old)?)
        .bind(bag)
        .bind(slot)
        .bind(item)
        .execute(&mut **tx)
        .await
        .context("inserting character_inventory")?;
    }
    if skipped > 0 {
        report.note(
            Topic::ContentDrift,
            format!("{skipped} inventory placement(s) skipped for items that were not migrated"),
        );
    }
    Ok(())
}

/// The built-in backpack's item slots (`INVENTORY_SLOT_ITEM_START` .. `INVENTORY_SLOT_ITEM_END`).
///
/// upstream: classic/src/game/Entities/Player.h `InventorySlots`
const BACKPACK_ITEM_SLOTS: std::ops::Range<i16> = 23..39;

/// One placement: source owner guid, target bag, target slot, target item guid.
type Placement = (i64, i16, i16, i32);

/// Silvermoon (our fork): moves every placement that collides with an earlier one in the same
/// (owner, bag, slot) to the owner's first backpack slot that no placement uses, and reports it.
///
/// # Errors
/// Returns an error if a colliding item's owner has no free backpack slot left: dropping the item or
/// guessing a bag slot would lose it silently, so the operator has to decide.
fn resolve_slot_collisions(
    placements: Vec<Placement>,
    report: &mut Report,
) -> Result<Vec<Placement>> {
    let mut used: std::collections::HashSet<(i64, i16, i16)> = placements
        .iter()
        .map(|&(owner, bag, slot, _)| (owner, bag, slot))
        .collect();
    let mut taken: std::collections::HashSet<(i64, i16, i16)> = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(placements.len());
    for (owner, bag, slot, item) in placements {
        if taken.insert((owner, bag, slot)) {
            out.push((owner, bag, slot, item));
            continue;
        }
        let free = BACKPACK_ITEM_SLOTS
            .clone()
            .find(|&candidate| !used.contains(&(owner, BUILTIN_BAG, candidate)))
            .with_context(|| {
                format!(
                    "character {owner}: item {item} shares bag {bag} slot {slot} with another item \
                     and the backpack has no free slot to move it to"
                )
            })?;
        used.insert((owner, BUILTIN_BAG, free));
        taken.insert((owner, BUILTIN_BAG, free));
        report.note(
            Topic::Notes,
            format!(
                "character {owner}: item {item} shared bag {bag} slot {slot} with another item in the \
                 source; moved to backpack slot {free}"
            ),
        );
        out.push((owner, BUILTIN_BAG, free, item));
    }
    Ok(out)
}

/// Loot still sitting inside a lootable container the player owns.
async fn loot(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &IdMap,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT guid, owner_guid, itemid, amount, property FROM item_loot \
         WHERE owner_guid IN ({guids})"
    ))?;
    for row in Row::parse_all(&lines, 5)? {
        // The container itself may have been dropped for content drift; its loot goes with it.
        let Some(container) = map.get(Kind::Item, row.int(0)?) else {
            continue;
        };
        sqlx::query(
            "INSERT INTO vanilla.item_loot (item_guid, owner_guid, item_id, amount, random_property) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(container)
        .bind(map.require(Kind::Character, row.int(1)?)?)
        .bind(i32::try_from(row.int(2)?).unwrap_or(0))
        .bind(i32::try_from(row.int(3)?).unwrap_or(0))
        .bind(i32::try_from(row.int(4)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting item_loot")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Silvermoon's `Hiccup` had a Conjured Muffin and a Conjured Water both in backpack slot 23.
    /// The second must move to the first backpack slot nobody uses, and be reported; nothing drops.
    #[test]
    fn two_items_in_one_slot_move_the_second_to_a_free_backpack_slot() {
        let mut report = Report::new("classic_characters", false);
        let placements = vec![
            (2589, BUILTIN_BAG, 23, 100),
            (2589, BUILTIN_BAG, 23, 101),
            (2589, BUILTIN_BAG, 24, 102),
            (7, BUILTIN_BAG, 23, 200),
        ];

        let resolved =
            resolve_slot_collisions(placements, &mut report).expect("a free slot exists");

        assert_eq!(resolved.len(), 4, "no placement may be dropped");
        assert!(resolved.contains(&(2589, BUILTIN_BAG, 23, 100)));
        assert!(
            resolved.contains(&(2589, BUILTIN_BAG, 25, 101)),
            "24 is taken, 25 is the first free"
        );
        assert!(
            resolved.contains(&(7, BUILTIN_BAG, 23, 200)),
            "other owners are unaffected"
        );
        assert_eq!(report.count(Topic::Notes), 1);
    }

    #[test]
    fn a_collision_with_a_full_backpack_is_an_error_not_a_drop() {
        let mut report = Report::new("classic_characters", false);
        let mut placements: Vec<Placement> = BACKPACK_ITEM_SLOTS
            .clone()
            .zip(1..)
            .map(|(slot, item)| (1, BUILTIN_BAG, slot, item))
            .collect();
        placements.push((1, BUILTIN_BAG, 23, 999));

        assert!(resolve_slot_collisions(placements, &mut report).is_err());
    }

    /// The single most consequential transform in this stage. Upstream's `bag` is the container's
    /// ITEM GUID; this port's is the container's SLOT. Copying it straight across would put item
    /// guids (which run into the millions) into a `smallint` slot column.
    #[test]
    fn a_bagged_item_resolves_to_the_containers_slot_not_its_item_guid() {
        // A 16-slot bag with item guid 906637 sitting in equipped bag slot 19.
        let containers = HashMap::from([(906_637, 19_i16)]);

        assert_eq!(
            translate_bag(906_637, &containers).expect("resolvable container"),
            19,
            "the target stores the container's SLOT, never its item guid"
        );
    }

    /// `bag = 0` upstream means "carried directly"; this port's sentinel for that is 255.
    #[test]
    fn a_directly_carried_item_uses_the_builtin_bag_sentinel() {
        assert_eq!(translate_bag(0, &HashMap::new()).expect("builtin"), 255);
    }

    /// An item inside a bag nobody carries cannot be placed anywhere without guessing, and a guess
    /// would silently relocate a player's belongings.
    #[test]
    fn an_unresolvable_container_is_an_error_rather_than_a_guess() {
        let err = translate_bag(12_345, &HashMap::new()).expect_err("must not guess a slot");

        assert!(err.to_string().contains("is in no inventory slot"));
    }

    /// Slot 0 is the permanent enchantment and slot 1 the temporary one; slots 2..6 are random
    /// -property enchantments this schema regenerates from `randomprop_id`.
    #[test]
    fn enchantments_take_the_permanent_slot_from_field_zero() {
        // A weapon with a permanent enchant 943 and nothing else.
        let blob = "943 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";

        let parsed = parse_enchantments(blob).expect("valid blob");

        assert_eq!(parsed.perm, 943);
        assert_eq!(parsed.temp, None);
    }

    /// The temporary enchantment is slot 1 — fields 3, 4, 5 — with the duration in milliseconds.
    #[test]
    fn a_temporary_enchant_reads_its_id_and_remaining_duration_from_slot_one() {
        let blob = "0 0 0 1897 1800000 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";

        let parsed = parse_enchantments(blob).expect("valid blob");

        assert_eq!(parsed.temp, Some(1897));
        assert_eq!(parsed.temp_remaining_ms, 1_800_000);
        assert_eq!(parsed.perm, 0);
    }

    /// Random-property enchantments live in slots 3 and 4 on real rows from this realm. They must
    /// NOT be mistaken for the permanent enchant — that would stamp a suffix bonus onto the item
    /// as though a player had applied it.
    #[test]
    fn random_property_slots_are_not_read_as_the_permanent_enchant() {
        // A real row: index 9 is slot 3, index 12 is slot 4.
        let blob = "0 0 0 0 0 0 0 0 0 406 0 0 407 0 0 0 0 0 0 0 0";

        let parsed = parse_enchantments(blob).expect("valid blob");

        assert_eq!(parsed.perm, 0, "slot 3 is not the permanent enchant slot");
        assert_eq!(parsed.temp, None);
    }

    /// A blob of the wrong width came from a different core; guessing which slot is which would
    /// silently move enchantments between items.
    #[test]
    fn an_enchantment_blob_of_the_wrong_width_is_refused() {
        let err = parse_enchantments("1 2 3").expect_err("a 3-field blob must be refused");

        assert!(err.to_string().contains("expected 21"));
    }

    #[test]
    fn charges_keep_the_first_slot_and_count_what_was_dropped() {
        assert_eq!(parse_charges("5 0 0 0 0").expect("valid"), (Some(5), 0));
        assert_eq!(parse_charges("0 0 0 0 0").expect("valid"), (None, 0));
        assert_eq!(
            parse_charges("3 7 0 0 0").expect("valid"),
            (Some(3), 1),
            "a dropped non-zero counter has to be counted so the report can name it"
        );
    }
}
