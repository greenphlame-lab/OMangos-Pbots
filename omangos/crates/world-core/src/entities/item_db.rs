//! Item persistence, extracted from [`super`](super) (the `entities.rs` monolith split).
//!
//! The item-instance database layer: durability/duration/enchant/random-property/stack-count saves,
//! gift wrap/unwrap, dynamic-flag + instance deletes, and the placement move/transfer between owners.
//! Pure persistence — item value-types live in `entities.rs`. Byte-identical: the items move verbatim
//! from `entities.rs`.

use db::PgPool;
use shared::{HighGuid, ObjectGuid};

use super::{
    GearBonus, ItemInstanceData, LoadError, OwnedItem, TempEnchant, build_owned_item, count,
};

/// Persists an item's current durability.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_durability(
    pool: &PgPool,
    item_guid: u32,
    durability: u32,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET durability = $1 WHERE item_guid = $2",
        i32::try_from(durability).unwrap_or(0),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a time-limited item's remaining lifetime (seconds) so a relog continues the countdown.
/// upstream: `Item::SetState(ITEM_CHANGED)` carrying `ITEM_FIELD_DURATION`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_item_duration(
    pool: &PgPool,
    item_guid: u32,
    duration: u32,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET duration = $1 WHERE item_guid = $2",
        i32::try_from(duration).unwrap_or(0),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a charged item's remaining `ITEM_FIELD_SPELL_CHARGES`, so a half-spent 20-use bandage
/// stack (or any multi-charge consumable) comes back from a relog at the count it was left at
/// rather than at the template's base. Upstream writes the same value in `Item::SaveToDB`'s
/// `charges` column and reads it back in `Item::LoadFromDB`.
///
/// This is a **runtime** `sqlx::query`, not the checked macro: widening a macro query would mean
/// regenerating the committed `.sqlx` cache, which this workspace forbids (see the `sqlx-prepare`
/// recipe). The decode is proven instead by
/// `the_spell_charges_queries_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::SaveToDB` (`item_instance.charges` <-
/// `GetSpellCharges`)
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_spell_charges(
    executor: impl sqlx::PgExecutor<'_>,
    item_guid: u32,
    charges: i32,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query("UPDATE vanilla.item_instance SET spell_charges = $1 WHERE item_guid = $2")
        .bind(charges)
        .bind(item_guid)
        .execute(executor)
        .await?;
    Ok(())
}

/// Reads the persisted per-instance charge counts for `item_guids`, keyed by item guid. A guid with
/// no row, or whose `spell_charges` is `NULL`, is absent from the map — the caller then falls back
/// to the template's base, which is what upstream does when the stored `charges` string does not
/// parse into a full slot set.
///
/// Also a **runtime** query for the same reason as [`save_spell_charges`]; both are covered by
/// `the_spell_charges_queries_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` (`ITEM_FIELD_SPELL_CHARGES`)
///
/// # Errors
/// Returns [`LoadError`] if the select fails.
pub async fn load_spell_charges(
    executor: impl sqlx::PgExecutor<'_>,
    item_guids: &[u32],
) -> Result<std::collections::HashMap<u32, i32>, LoadError> {
    use sqlx::Row as _;

    if item_guids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let guids: Vec<i32> = item_guids
        .iter()
        .map(|&guid| i32::try_from(guid).unwrap_or(0))
        .collect();
    let rows = sqlx::query(
        "SELECT item_guid, spell_charges FROM vanilla.item_instance \
         WHERE item_guid = ANY($1) AND spell_charges IS NOT NULL",
    )
    .bind(&guids)
    .fetch_all(executor)
    .await?;
    let mut charges = std::collections::HashMap::with_capacity(rows.len());
    for row in rows {
        let item_guid: i32 = row.try_get("item_guid")?;
        let value: i32 = row.try_get("spell_charges")?;
        charges.insert(item_guid.unsigned_abs(), value);
    }
    Ok(charges)
}

/// Persists a gift wrap: rewrites the item instance to the wrapper-paper `new_entry` with the
/// `ITEM_DYNFLAG_WRAPPED` dyn-flag, and records the original `entry`/`flags` (+ the wrapping
/// `owner`) in `character_gifts` so the recipient can unwrap it. One transaction.
/// upstream: `HandleWrapItemOpcode` (the `character_gifts` insert + the item entry/flags rewrite).
///
/// # Errors
/// Returns [`LoadError`] if a query fails.
pub async fn wrap_item_db(
    pool: &PgPool,
    item_guid: u32,
    new_entry: u32,
    owner: u32,
    original_entry: u32,
    original_flags: u32,
) -> Result<(), LoadError> {
    /// `ITEM_DYNFLAG_WRAPPED`.
    const ITEM_DYNFLAG_WRAPPED: i32 = 0x0000_0008;
    let item_guid = i32::try_from(item_guid).unwrap_or(0);
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET entry = $1, dyn_flags = $2 WHERE item_guid = $3",
        i32::try_from(new_entry).unwrap_or(0),
        ITEM_DYNFLAG_WRAPPED,
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO vanilla.character_gifts (item_guid, owner_guid, entry, flags) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (item_guid) DO UPDATE SET owner_guid = $2, entry = $3, flags = $4",
        item_guid,
        i32::try_from(owner).unwrap_or(0),
        i32::try_from(original_entry).unwrap_or(0),
        i32::try_from(original_flags).unwrap_or(0),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Persists a gift unwrap: restores the item instance's `entry`/`dyn_flags` from the stored
/// `character_gifts` row, then removes that row. One transaction; restoring from the row keeps the
/// DB authoritative even if the caller's in-memory copy drifted.
/// upstream: `HandleOpenItemOpcode`'s wrapped branch (restore entry/flags + delete the gift row).
///
/// # Errors
/// Returns [`LoadError`] if a query fails.
pub async fn unwrap_item_db(pool: &PgPool, item_guid: u32) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).unwrap_or(0);
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE vanilla.item_instance ii SET entry = cg.entry, dyn_flags = cg.flags \
         FROM vanilla.character_gifts cg \
         WHERE cg.item_guid = ii.item_guid AND ii.item_guid = $1",
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM vanilla.character_gifts WHERE item_guid = $1",
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Persists an item instance's `ITEM_FIELD_FLAGS` (`item_instance.dyn_flags`) — used when a flag
/// changes in isolation, e.g. soulbinding a bind-on-use item at first use.
/// upstream: `Item::SaveToDB` writing the `ITEM_FIELD_FLAGS` column.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn set_item_dyn_flags(
    pool: &PgPool,
    item_guid: u32,
    dyn_flags: u32,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.item_instance SET dyn_flags = $1 WHERE item_guid = $2",
        i32::from_ne_bytes(dyn_flags.to_ne_bytes()),
        i32::try_from(item_guid).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Destroys an orphaned wrapped item that has no `character_gifts` record (the C++ deletes it
/// rather than leave an un-unwrappable item). upstream: `HandleOpenItemOpcode`'s else branch.
///
/// # Errors
/// Returns [`LoadError`] if a query fails.
pub async fn delete_item_instance(pool: &PgPool, item_guid: u32) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).unwrap_or(0);
    // The character_inventory + character_gifts rows cascade on the item_instance delete.
    sqlx::query!(
        "DELETE FROM vanilla.item_instance WHERE item_guid = $1",
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists (or clears, with `None`) an item's temporary enchantment.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_temp_enchant(
    pool: &PgPool,
    item_guid: u32,
    enchant: Option<TempEnchant>,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.item_instance \
         SET temp_enchant_id = $1, temp_enchant_expires_at = $2 WHERE item_guid = $3",
        enchant.map(|e| i32::try_from(e.id).unwrap_or(0)),
        enchant.map(|e| e.expires_at),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists an item's permanent enchant id (`0` clears it).
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_perm_enchant(
    pool: &PgPool,
    item_guid: u32,
    enchant_id: u32,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET perm_enchant_id = $1 WHERE item_guid = $2",
        i32::try_from(enchant_id).unwrap_or(0),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists an item instance's rolled (or factory-overridden) random property id (`randomprop_id`).
///
/// # Errors
/// Returns [`LoadError`] if the `item_guid` is out of range or the update fails.
pub async fn save_random_property(
    pool: &PgPool,
    item_guid: u32,
    random_prop: u32,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET randomprop_id = $1 WHERE item_guid = $2",
        i32::try_from(random_prop).unwrap_or(0),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a stack-count change on an existing item instance.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_stack_count(pool: &PgPool, item_guid: u32, count: u32) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET stack_count = $1 WHERE item_guid = $2",
        i32::try_from(count).unwrap_or(1),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Rewrites the placements of the moved items in one transaction. Deletes each moved item's old row
/// (by `item_guid`) first, then upserts it at its new `(owner, bag, slot)`.
///
/// The upsert (`ON CONFLICT … DO UPDATE`) makes this fire-and-forget, eventually-consistent write
/// idempotent and collision-proof: if the destination slot still holds a STALE row for some item that
/// left it without its own delete persisting (a memory↔DB desync — e.g. an equip whose displaced item
/// wasn't recorded in the same batch), a plain INSERT hits the `(owner, bag, slot)` primary key and
/// the whole move is lost. Overwriting the slot with the item the authoritative in-memory inventory
/// says is there both persists this move AND clears the stale row — the correct reconciliation, since
/// the in-memory inventory is the source of truth and any genuinely-elsewhere item re-persists on its
/// own next move / the periodic full save.
///
/// The placement is additionally guarded on the item's `item_instance` row existing (`SELECT … WHERE
/// EXISTS`): a move can name a phantom item that was never persisted, and inserting it would violate
/// the `item_guid` foreign key and abort the whole batch — losing the valid half of a swap too. Such
/// a phantom is skipped and logged rather than crashed on. See the inline comment on the insert.
///
/// # Errors
/// Returns [`LoadError`] if the transaction fails.
pub async fn move_placements(
    pool: &PgPool,
    owner: u32,
    moves: &[(u32, u8, u8)],
) -> Result<(), LoadError> {
    let owner = i32::try_from(owner).map_err(|source| LoadError::OutOfRange {
        field: "owner",
        value: i64::from(owner),
        source,
    })?;
    let mut tx = pool.begin().await?;
    for &(item_guid, _, _) in moves {
        sqlx::query!(
            "DELETE FROM vanilla.character_inventory WHERE item_guid = $1",
            i32::try_from(item_guid).unwrap_or(0),
        )
        .execute(&mut *tx)
        .await?;
    }
    for &(item_guid, bag, slot) in moves {
        let item_guid = i32::try_from(item_guid).unwrap_or(0);
        // Guard the placement on the item's `item_instance` row actually existing. A move can name a
        // PHANTOM item — one that lives in the authoritative in-memory inventory but was never
        // persisted (or whose instance was deleted before this fire-and-forget write drained). A
        // plain INSERT of it violates the `character_inventory.item_guid` foreign key and aborts the
        // whole transaction, taking the *valid* half of a swap (the displaced item's placement) down
        // with it. The `SELECT … WHERE EXISTS` inserts nothing for a phantom instead, so the rest of
        // the batch still lands; the `ON CONFLICT` still reconciles a stale destination slot for a
        // real item (see the doc comment above). A skipped phantom is logged with its guid so the
        // code path that minted an unpersisted item can be traced — the in-memory inventory is
        // authoritative, so the slot self-heals on the item's next persisted move or a relog.
        let placed = sqlx::query!(
            "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
             SELECT $1, $2, $3, $4 \
             WHERE EXISTS (SELECT 1 FROM vanilla.item_instance WHERE item_guid = $4) \
             ON CONFLICT (owner_guid, bag, slot) DO UPDATE SET item_guid = EXCLUDED.item_guid",
            owner,
            i16::from(bag),
            i16::from(slot),
            item_guid,
        )
        .execute(&mut *tx)
        .await?;
        if placed.rows_affected() == 0 {
            tracing::warn!(
                owner,
                item_guid,
                bag,
                slot,
                "skipped inventory move for an item with no item_instance row (phantom in-memory item)"
            );
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Transfers an item instance to a new owner (a completed trade): both the `item_instance`
/// ownership and the `character_inventory` placement move in one transaction. upstream: the
/// `MoveItemFromInventory`/`MoveItemToInventory` pair persisted by `SaveInventoryAndGoldToDB`.
///
/// # Errors
/// Returns [`LoadError`] if the transaction fails.
pub async fn transfer_item(
    pool: &PgPool,
    item_guid: u32,
    new_owner: u32,
    bag: u8,
    slot: u8,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    let new_owner = i32::try_from(new_owner).map_err(|source| LoadError::OutOfRange {
        field: "new_owner",
        value: i64::from(new_owner),
        source,
    })?;
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET owner_guid = $1 WHERE item_guid = $2",
        new_owner,
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM vanilla.character_inventory WHERE item_guid = $1",
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
         VALUES ($1, $2, $3, $4)",
        new_owner,
        i16::from(bag),
        i16::from(slot),
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Every `item_template` entry belonging to item set `set_id`, for `.additemset`. upstream: the
/// `item_template.itemset` scan in `HandleAddItemSetCommand`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn items_in_set(pool: &PgPool, set_id: u32) -> Result<Vec<u32>, LoadError> {
    let rows = sqlx::query!(
        r#"SELECT entry AS "entry!" FROM vanilla.item_template WHERE itemset = $1"#,
        i32::try_from(set_id).unwrap_or(0),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| u32::try_from(row.entry).unwrap_or(0))
        .collect())
}

/// Removes an item's bag placement but keeps the instance — sold items waiting in the buyback
/// ring own no slot.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn remove_item_placement(pool: &PgPool, item_guid: u32) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "DELETE FROM vanilla.character_inventory WHERE item_guid = $1",
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Re-inserts a bag placement for an existing item instance (a bought-back item).
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn place_item(
    pool: &PgPool,
    owner: u32,
    item_guid: u32,
    bag: u8,
    slot: u8,
) -> Result<(), LoadError> {
    let owner = i32::try_from(owner).map_err(|source| LoadError::OutOfRange {
        field: "owner",
        value: i64::from(owner),
        source,
    })?;
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
         VALUES ($1, $2, $3, $4)",
        owner,
        i16::from(bag),
        i16::from(slot),
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Writes a freshly created item's `item_instance` row and its inventory placement.
///
/// The item's identity (guid, entry, stack, placement, rolled `random_prop`) was minted in memory
/// and built into `item` by [`make_new_item`] before this runs; this is the fire-and-forget
/// persistence half of item creation, so the rolled random property is written directly on the
/// INSERT (no follow-up UPDATE).
///
/// The placement is an upsert (`ON CONFLICT … DO UPDATE`), like [`move_placements`], so a STALE row
/// still sitting in the destination `(owner, bag, slot)` — a memory↔DB desync where an item left the
/// slot without its own delete persisting — cannot abort the transaction. A plain INSERT would hit
/// the `(owner, bag, slot)` primary key, roll the whole transaction back, and lose the freshly
/// minted `item_instance` row *silently*; the item stays live in the authoritative in-memory
/// inventory, and the next move that references it then violates the `item_guid` foreign key. The
/// fresh `item_guid` is newly allocated and unique, so only the `(owner, bag, slot)` key can collide;
/// overwriting the stale slot with the item the in-memory inventory says is there is the correct
/// reconciliation (any genuinely-elsewhere displaced item re-persists on its own next move / save).
///
/// # Errors
/// Returns [`LoadError`] if either insert fails.
pub async fn insert_new_item(pool: &PgPool, owner: u32, item: &OwnedItem) -> Result<(), LoadError> {
    let owner_low = i32::try_from(owner).map_err(|source| LoadError::OutOfRange {
        field: "owner",
        value: i64::from(owner),
        source,
    })?;
    let entry_signed = i32::try_from(item.entry).map_err(|source| LoadError::OutOfRange {
        field: "entry",
        value: i64::from(item.entry),
        source,
    })?;
    let item_guid = item.guid.counter();
    let item_guid_signed = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "INSERT INTO vanilla.item_instance \
             (item_guid, owner_guid, entry, stack_count, randomprop_id, creator_guid, item_text_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        item_guid_signed,
        owner_low,
        entry_signed,
        i32::try_from(item.count).unwrap_or(1),
        i32::try_from(item.random_prop).unwrap_or(0),
        (item.creator != ObjectGuid::EMPTY)
            .then(|| i32::try_from(item.creator.counter()).unwrap_or(0)),
        i32::try_from(item.item_text_id).unwrap_or(0),
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (owner_guid, bag, slot) DO UPDATE SET item_guid = EXCLUDED.item_guid",
        owner_low,
        i16::from(item.bag),
        i16::from(item.slot),
        item_guid_signed,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Persists a mail attachment: an `item_instance` row already owned by the receiver, with **no**
/// `character_inventory` placement. The item exists only inside the mail until [`attach_mail_item`]
/// gives it a slot, which is exactly the state a mailed item is in — upstream calls a bare
/// `item->SaveToDB()` on an `Item*` that was never stored in a bag, and the receiver's ownership is
/// what keeps it from being reaped with the sender. [`insert_new_item`] is the wrong tool here: it
/// also writes a placement row, overwriting whatever already sits in that slot.
///
/// The one insert every attachment goes through, whether the item was rolled from
/// `mail_loot_template` for a template mail, typed on a GM's `.send items` command line, or cloned
/// per recipient by a `.send mass items`. There used to be a second, byte-identical function for the
/// GM path (`insert_mail_item_instance`); it differed only in argument order and in swallowing
/// out-of-range values as zeros instead of reporting them, and was folded into this one.
///
/// This is a **runtime** `sqlx::query`, not the compile-time-checked macro: a new macro query would
/// have to be baked into the committed `.sqlx` cache, and regenerating it is forbidden in this
/// workspace. The statement is proven against the real schema by
/// `the_mail_attachment_insert_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::prepareItems`
/// (`Item::CreateItem(...)` + `item->SaveToDB()`), and the same `CreateItem` + `SaveToDB` pair in
/// classic/src/game/Chat/Level3.cpp `HandleSendItemsHelper`
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn insert_mail_item(
    executor: impl sqlx::PgExecutor<'_>,
    owner: u32,
    item_guid: u32,
    entry: u32,
    count: u32,
    random_prop: u32,
) -> Result<(), LoadError> {
    let owner_low = i32::try_from(owner).map_err(|source| LoadError::OutOfRange {
        field: "owner",
        value: i64::from(owner),
        source,
    })?;
    let item_guid_signed = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    let entry_signed = i32::try_from(entry).map_err(|source| LoadError::OutOfRange {
        field: "entry",
        value: i64::from(entry),
        source,
    })?;
    sqlx::query(
        "INSERT INTO vanilla.item_instance \
             (item_guid, owner_guid, entry, stack_count, randomprop_id) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(item_guid_signed)
    .bind(owner_low)
    .bind(entry_signed)
    .bind(i32::try_from(count).unwrap_or(1))
    .bind(i32::try_from(random_prop).unwrap_or(0))
    .execute(executor)
    .await?;
    Ok(())
}

/// The `(entry, stack_count)` of a mail attachment, read before anything is committed.
///
/// `attach_mail_item` INSERTs the `character_inventory` row, so the carry-limit check that gates the
/// take has to run ahead of it and needs the entry/count first. A runtime query (read by column
/// name) rather than a checked one, so it adds nothing to the pinned offline `.sqlx` cache.
///
/// # Errors
/// Returns [`LoadError`] if the query fails; `Ok(None)` when the item instance is gone.
pub async fn mail_attachment_entry(
    pool: &PgPool,
    item_guid: u32,
) -> Result<Option<(u32, u32)>, LoadError> {
    use sqlx::Row as _;
    let row =
        sqlx::query("SELECT entry, stack_count FROM vanilla.item_instance WHERE item_guid = $1")
            .bind(i32::try_from(item_guid).unwrap_or(0))
            .fetch_optional(pool)
            .await?;
    Ok(row.map(|row| {
        let entry = u32::try_from(row.try_get::<i32, _>("entry").unwrap_or(0)).unwrap_or(0);
        let count = u32::try_from(row.try_get::<i32, _>("stack_count").unwrap_or(1)).unwrap_or(1);
        (entry, count.max(1))
    }))
}

/// Attaches a mailed item to a receiver's inventory: writes its `character_inventory` row at
/// `(bag, slot)` and rebuilds the full [`OwnedItem`], preserving the existing instance's guid,
/// stack, durability, permanent enchant, and random property (unlike [`make_new_item`], which
/// mints a fresh instance). upstream: the `MoveItemToInventory` of `HandleMailTakeItem`.
///
/// # Errors
/// Returns [`LoadError`] if the item instance or its template is missing, or a query fails.
pub async fn attach_mail_item(
    pool: &PgPool,
    item_guid: u32,
    owner: u32,
    bag: u8,
    slot: u8,
    loot_store: &crate::loot::LootStore,
) -> Result<OwnedItem, LoadError> {
    let owner_low = i32::try_from(owner).unwrap_or(0);
    let item_guid_signed = i32::try_from(item_guid).unwrap_or(0);
    let instance = sqlx::query!(
        "SELECT ii.entry, ii.stack_count, ii.durability, ii.perm_enchant_id, \
                ii.randomprop_id, ii.dyn_flags, cg.owner_guid AS \"gift_creator?\", \
                cg.entry AS \"gift_entry?\" \
         FROM vanilla.item_instance ii \
         LEFT JOIN vanilla.character_gifts cg ON cg.item_guid = ii.item_guid \
         WHERE ii.item_guid = $1",
        item_guid_signed,
    )
    .fetch_optional(pool)
    .await?
    .ok_or(LoadError::MissingItem { entry: 0 })?;
    // A mailed charged item (the classic "send the guild a stack of bandages") keeps the charges it
    // was mailed with; read separately for the same reason as the login path.
    // upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` (`ITEM_FIELD_SPELL_CHARGES`)
    let spell_charges = load_spell_charges(pool, &[item_guid])
        .await?
        .get(&item_guid)
        .copied();
    let entry = u32::try_from(instance.entry).unwrap_or(0);
    let template = loot_store
        .item_template(entry)
        .ok_or(LoadError::MissingItem { entry })?;
    sqlx::query!(
        "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
         VALUES ($1, $2, $3, $4)",
        owner_low,
        i16::from(bag),
        i16::from(slot),
        item_guid_signed,
    )
    .execute(pool)
    .await?;
    Ok(build_owned_item(
        template,
        &ItemInstanceData {
            item_guid,
            entry,
            bag,
            slot,
            count: u32::try_from(instance.stack_count).unwrap_or(1),
            durability: instance.durability.map(i32::unsigned_abs),
            // The mail-take path uses the template's duration default (it does not read the
            // instance's persisted duration), matching the pre-cache behavior.
            duration_override: None,
            spell_charges,
            temp_enchant: None,
            perm_enchant: u32::try_from(instance.perm_enchant_id).unwrap_or(0),
            random_prop: u32::try_from(instance.randomprop_id).unwrap_or(0),
            enchant_stats: GearBonus::default(),
            enchant_resistances: [0; 6],
            // A mailed item keeps its persisted wrapped state (you can mail a wrapped gift).
            dyn_flags: u32::try_from(instance.dyn_flags).unwrap_or(0),
            gift_creator: instance.gift_creator.map_or(ObjectGuid::EMPTY, |counter| {
                ObjectGuid::from_high_counter(
                    HighGuid::Player,
                    count(counter, "gift_creator").unwrap_or(0),
                )
            }),
            gift_entry: instance
                .gift_entry
                .map_or(0, |entry| count(entry, "gift_entry").unwrap_or(0)),
            // A mailed attachment is an ordinary item, never a body letter.
            creator: ObjectGuid::EMPTY,
            item_text_id: 0,
        },
    ))
}

/// Deletes a consumed item instance (its placement row cascades).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_item(pool: &PgPool, item_guid: u32) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).map_err(|source| LoadError::OutOfRange {
        field: "item_guid",
        value: i64::from(item_guid),
        source,
    })?;
    sqlx::query!(
        "DELETE FROM vanilla.item_instance WHERE item_guid = $1",
        item_guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// One surviving slot of a container item's opened loot window, as persisted in `item_loot`.
///
/// `item_id == 0` is the money row — upstream's own encoding ("save money as 0 itemid data"), where
/// `amount` is the coin in copper. upstream: `Item::LoadLootFromDB`'s "money value special case".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemLootRow {
    /// The dropped item's `item_template` entry, or `0` for the money row.
    pub item_id: u32,
    /// The stack size, or the coin amount on the money row.
    pub amount: u32,
    /// The rolled `ItemRandomProperties` id (`0` = none); always `0` on the money row.
    pub random_property: i32,
}

/// Replaces everything persisted for one container item's loot window.
///
/// Called whenever the window changes — opened, an item taken, the coin taken — so the row set is
/// always the *remaining* contents. An empty `rows` clears the item's persistence, which is what a
/// window emptied down to nothing leaves behind.
///
/// A **runtime** `sqlx::query` (not the checked macro) for the same reason as
/// [`save_spell_charges`]: the committed `.sqlx` cache cannot be regenerated in this workspace.
/// Covered by `the_item_loot_queries_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::SaveToDB` — the `ITEM_LOOT_CHANGED` delete
/// followed by the money + `GetLootItemsListFor` inserts.
///
/// # Errors
/// Returns [`LoadError`] if a statement fails.
pub async fn save_item_loot(
    pool: &PgPool,
    item_guid: u32,
    owner_guid: u32,
    rows: &[ItemLootRow],
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).unwrap_or(0);
    let owner_guid = i32::try_from(owner_guid).unwrap_or(0);
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM vanilla.item_loot WHERE item_guid = $1")
        .bind(item_guid)
        .execute(&mut *tx)
        .await?;
    for row in rows {
        sqlx::query(
            "INSERT INTO vanilla.item_loot (item_guid, owner_guid, item_id, amount, \
             random_property) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(item_guid)
        .bind(owner_guid)
        .bind(i32::try_from(row.item_id).unwrap_or(0))
        .bind(i32::try_from(row.amount).unwrap_or(0))
        .bind(row.random_property)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Drops everything persisted for one container item's loot window.
///
/// The `item_instance` delete cascades, so this is only needed for a container that survives its
/// window (a lockbox emptied of items but kept, a window force-closed with nothing left).
///
/// upstream: `Item::SaveToDB`'s `DELETE FROM item_loot WHERE guid = ?` on `ITEM_LOOT_REMOVED`.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_item_loot(pool: &PgPool, item_guid: u32) -> Result<(), LoadError> {
    sqlx::query("DELETE FROM vanilla.item_loot WHERE item_guid = $1")
        .bind(i32::try_from(item_guid).unwrap_or(0))
        .execute(pool)
        .await?;
    Ok(())
}

/// Reads back every persisted loot window among `item_guids`, keyed by container item guid.
///
/// Rows are returned in insertion order (`ctid`), which is the order they were written in, so a
/// restored window numbers its slots the way the pre-logout one did.
///
/// upstream: `PLAYER_LOGIN_QUERY_LOADITEMLOOT` (`SELECT guid,itemid,amount,property FROM item_loot
/// WHERE owner_guid = ?`) feeding `Item::LoadLootFromDB`.
///
/// # Errors
/// Returns [`LoadError`] if the select fails.
pub async fn load_item_loot(
    pool: &PgPool,
    item_guids: &[u32],
) -> Result<std::collections::HashMap<u32, Vec<ItemLootRow>>, LoadError> {
    use sqlx::Row as _;

    if item_guids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let guids: Vec<i32> = item_guids
        .iter()
        .map(|&guid| i32::try_from(guid).unwrap_or(0))
        .collect();
    let rows = sqlx::query(
        "SELECT item_guid, item_id, amount, random_property FROM vanilla.item_loot \
         WHERE item_guid = ANY($1) ORDER BY item_guid, ctid",
    )
    .bind(&guids)
    .fetch_all(pool)
    .await?;
    let mut windows: std::collections::HashMap<u32, Vec<ItemLootRow>> =
        std::collections::HashMap::new();
    for row in rows {
        let item_guid: i32 = row.try_get("item_guid")?;
        let item_id: i32 = row.try_get("item_id")?;
        let amount: i32 = row.try_get("amount")?;
        let random_property: i32 = row.try_get("random_property")?;
        windows
            .entry(item_guid.unsigned_abs())
            .or_default()
            .push(ItemLootRow {
                item_id: item_id.unsigned_abs(),
                amount: amount.unsigned_abs(),
                random_property,
            });
    }
    Ok(windows)
}

#[cfg(test)]
mod tests {
    use super::{
        ItemLootRow, delete_item_loot, insert_mail_item, load_item_loot, load_spell_charges,
        save_item_loot, save_spell_charges,
    };

    /// [`insert_mail_item`] is a runtime `sqlx::query`, not the checked macro (a new macro query
    /// would have to be baked into the frozen `.sqlx` cache), so nothing offline proves that its
    /// five columns exist, that `stack_count`/`randomprop_id` really take `i32`, or that the row is
    /// legal without a `character_inventory` placement. A mistyped bind fails at runtime inside a
    /// fire-and-forget persist task — the mail row would then be written with an `item_guid`
    /// pointing at nothing, or the whole quest reward mail dropped, and nobody would see an error
    /// until a player reported an empty letter.
    ///
    /// This runs the real statement against the real schema and reads the row back, then checks the
    /// **defining property of a mail attachment**: it is owned by the receiver yet has no inventory
    /// placement. Everything happens inside a transaction that is **rolled back**.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_mail_attachment_insert_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // A real character to own the attachment, and a real item entry to instantiate: the insert
        // has foreign keys, so invented ids would fail for the wrong reason.
        let owner: i32 = sqlx::query_scalar("SELECT guid FROM vanilla.character LIMIT 1")
            .fetch_one(&pool)
            .await?;
        let entry: i32 = sqlx::query_scalar(
            "SELECT item FROM vanilla.mail_loot_template ORDER BY entry LIMIT 1",
        )
        .fetch_one(&pool)
        .await?;
        // An item guid far above anything allocated, so it cannot collide with a live row.
        let item_guid: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(item_guid), 0) + 1000000 \
                                                 FROM vanilla.item_instance",
        )
        .fetch_one(&pool)
        .await?;

        let mut tx = pool.begin().await?;
        // Act: the production insert, on the real table.
        insert_mail_item(
            &mut *tx,
            owner.unsigned_abs(),
            item_guid.unsigned_abs(),
            entry.unsigned_abs(),
            1,
            0,
        )
        .await?;

        // Assert: the instance exists, owned by the receiver, at the entry and stack asked for.
        let (stored_owner, stored_entry, stored_stack): (i32, i32, i32) = sqlx::query_as(
            "SELECT owner_guid, entry, stack_count FROM vanilla.item_instance WHERE item_guid = $1",
        )
        .bind(item_guid)
        .fetch_one(&mut *tx)
        .await?;
        assert_eq!(stored_owner, owner, "owned by the mail's receiver");
        assert_eq!(stored_entry, entry);
        assert_eq!(stored_stack, 1);
        // And it is NOT in anybody's bags — that is what makes it a mail attachment rather than an
        // item the receiver already has.
        let placements: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM vanilla.character_inventory WHERE item_guid = $1",
        )
        .bind(item_guid)
        .fetch_one(&mut *tx)
        .await?;
        assert_eq!(placements, 0, "a mailed item has no inventory placement");
        tx.rollback().await?;

        // The live table is untouched.
        let leftover: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.item_instance WHERE item_guid = $1")
                .bind(item_guid)
                .fetch_one(&pool)
                .await?;
        assert_eq!(leftover, 0, "the rollback removed the test instance");
        Ok(())
    }

    /// [`save_spell_charges`] and [`load_spell_charges`] are runtime `sqlx::query` calls, not the
    /// compile-time-checked macro (widening a macro would mean regenerating the committed `.sqlx`
    /// cache, which this workspace forbids), so nothing offline proves that
    /// `item_instance.spell_charges` really is an `integer` or that `item_guid` decodes as `i32`.
    /// A `bigint` decoded as `i32` returns no rows and no error — every charged consumable would
    /// silently keep reverting to its template base, which is the exact bug this column fixes.
    ///
    /// This runs the real statements against the real schema and round-trips a real row: write a
    /// charge count with the production save path, read it back with the production load path. The
    /// whole thing happens inside a transaction that is **rolled back**, so the live inventory is
    /// left untouched.
    ///
    /// Requires migration `0082_item_spell_charges.sql` to have been applied to the target database
    /// (the world server applies `CHARACTER_MIGRATIONS` on startup).
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spell_charges_queries_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // The column must exist and be a plain `integer`: a widening to `bigint` would make every
        // `try_get::<i32, _>` fail at runtime, in a fire-and-forget save nobody watches.
        let declared: Option<String> = sqlx::query_scalar(
            "SELECT data_type FROM information_schema.columns \
             WHERE table_schema = 'vanilla' AND table_name = 'item_instance' \
               AND column_name = 'spell_charges'",
        )
        .fetch_optional(&pool)
        .await?;
        assert_eq!(
            declared.as_deref(),
            Some("integer"),
            "vanilla.item_instance.spell_charges must exist as an integer — apply migration \
             0082_item_spell_charges.sql",
        );

        // A real item instance to round-trip through. Any row will do; it is restored by rollback.
        let subject: i32 =
            sqlx::query_scalar("SELECT item_guid FROM vanilla.item_instance LIMIT 1")
                .fetch_one(&pool)
                .await?;
        let subject_guid = subject.unsigned_abs();

        let mut tx = pool.begin().await?;
        // Act: the production save, then the production load, on the real column.
        save_spell_charges(&mut *tx, subject_guid, -7).await?;
        let read_back = load_spell_charges(&mut *tx, &[subject_guid]).await?;

        // Assert: the value survives the round-trip keyed by the item's own guid.
        assert_eq!(
            read_back.get(&subject_guid).copied(),
            Some(-7),
            "the charge count must decode back out of the real column, keyed by item_guid"
        );
        // A guid with no persisted charges is absent, not zero — that is the template fallback.
        assert!(
            !load_spell_charges(&mut *tx, &[u32::MAX])
                .await?
                .contains_key(&u32::MAX),
            "an item with no persisted charges must be absent from the map"
        );
        tx.rollback().await?;

        // The live row is untouched.
        let after: Option<i32> = sqlx::query_scalar(
            "SELECT spell_charges FROM vanilla.item_instance WHERE item_guid = $1",
        )
        .bind(subject)
        .fetch_one(&pool)
        .await?;
        assert_ne!(
            after,
            Some(-7),
            "the rollback must leave the live row alone"
        );
        Ok(())
    }

    /// [`save_item_loot`], [`load_item_loot`] and [`delete_item_loot`] are runtime `sqlx::query`
    /// calls, not the compile-time-checked macro (widening a macro would mean regenerating the
    /// committed `.sqlx` cache, which this workspace forbids), so nothing offline proves that
    /// `vanilla.item_loot` exists, that its five columns are all plain `integer`, or that the
    /// `item_guid = ANY($1)` bind decodes. A width mismatch returns no rows and no error — every
    /// opened-but-unemptied lockbox would silently come back sealed, which is the exact bug this
    /// table fixes.
    ///
    /// Runs the real statements against the real schema and round-trips a real container: write a
    /// window with the production save path, read it back with the production load path, then clear
    /// it with the production delete. `item_loot` holds no pre-existing rows for the subject item,
    /// so the delete restores the database exactly.
    ///
    /// Requires migration `0084_item_loot.sql` to have been applied to the target database (the
    /// world server applies `CHARACTER_MIGRATIONS` on startup).
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_item_loot_queries_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        // The table is new, so bring the target database up to date through the real migrator
        // rather than assuming a hand-applied schema.
        db::CHARACTER_MIGRATIONS.run(&pool).await?;

        // Every column must be a plain `integer`: a widening to `bigint` would make each
        // `try_get::<i32, _>` fail at runtime, in a fire-and-forget save nobody watches.
        let columns: Vec<(String, String)> = sqlx::query_as(
            "SELECT column_name, data_type FROM information_schema.columns \
             WHERE table_schema = 'vanilla' AND table_name = 'item_loot' \
             ORDER BY column_name",
        )
        .fetch_all(&pool)
        .await?;
        let mut named: Vec<(&str, &str)> = columns
            .iter()
            .map(|(name, kind)| (name.as_str(), kind.as_str()))
            .collect();
        named.sort_unstable();
        assert_eq!(
            named,
            vec![
                ("amount", "integer"),
                ("item_guid", "integer"),
                ("item_id", "integer"),
                ("owner_guid", "integer"),
                ("random_property", "integer"),
            ],
            "vanilla.item_loot must exist with five integer columns — apply migration \
             0084_item_loot.sql",
        );

        // A real container to hang the window off; the FK demands an existing item instance.
        let (subject, owner): (i32, i32) = sqlx::query_as(
            "SELECT ii.item_guid, ci.owner_guid FROM vanilla.item_instance ii \
             JOIN vanilla.character_inventory ci ON ci.item_guid = ii.item_guid LIMIT 1",
        )
        .fetch_one(&pool)
        .await?;
        let subject_guid = subject.unsigned_abs();
        let owner_guid = owner.unsigned_abs();

        // Act: the production save, then the production load, on the real table.
        let written = [
            ItemLootRow {
                item_id: 0,
                amount: 4321,
                random_property: 0,
            },
            ItemLootRow {
                item_id: 2589,
                amount: 7,
                random_property: -13,
            },
        ];
        save_item_loot(&pool, subject_guid, owner_guid, &written).await?;
        let read_back = load_item_loot(&pool, &[subject_guid]).await?;

        // Assert: both rows survive the round-trip in order, keyed by the container's own guid —
        // including the money row's zero item id and the signed random-property id.
        assert_eq!(
            read_back.get(&subject_guid).map(Vec::as_slice),
            Some(written.as_slice()),
            "the window must decode back out of the real table, in insertion order"
        );
        // A container with no persisted window is absent, not empty.
        assert!(
            !load_item_loot(&pool, &[u32::MAX])
                .await?
                .contains_key(&u32::MAX),
            "an item with no persisted loot must be absent from the map"
        );

        // Clean up with the production delete, and prove it cleared.
        delete_item_loot(&pool, subject_guid).await?;
        assert!(
            !load_item_loot(&pool, &[subject_guid])
                .await?
                .contains_key(&subject_guid),
            "the delete must clear the container's window"
        );
        Ok(())
    }
}
