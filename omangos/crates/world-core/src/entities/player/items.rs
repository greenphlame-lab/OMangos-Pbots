//! Character inventory + owned-gameobject persistence — load a character's items (`character_item`)
//! and the gameobjects they own. Grouped from the by-direction `entities.rs` load/save split.
//! Byte-identical.

use db::PgPool;
use shared::{HighGuid, ObjectGuid};

use crate::entities::go_type;

use crate::entities::{
    GO_STATE_ACTIVE, GO_STATE_READY, GameObject, GearBonus, ItemInstanceData, LoadError, OwnedItem,
    Position, TempEnchant, build_owned_item, byte, count, count_i64,
};

/// Every gameobject template flagged always-active
/// (`gameobject_template.extraflags & GAMEOBJECT_EXTRA_FLAG_ACTIVE`, `0x1000`).
///
/// A flagged object's grid is loaded and pinned at map creation, so the object exists with nobody
/// near it. Only the flagged entries are stored; a missing entry is ordinary. Measured 2026-08-07
/// against the live content DB: **7 of the gameobject templates carry the bit, over 6 live
/// spawns** — the counterpart of the creature side's 48 templates / 102 spawns.
///
/// A runtime `query_as`, not the checked macro: `gameobject_template.extraflags` is a column this
/// port selects nowhere, and the offline `.sqlx` cache is pinned. Proven against the real schema by
/// `the_gameobject_extraflags_query_decodes_against_the_live_schema`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored entry is out of range.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadGameObjects` —
/// `if (sWorld.getConfig(CONFIG_BOOL_AUTOLOAD_ACTIVE) && gInfo && gInfo->ExtraFlags &
/// GAMEOBJECT_EXTRA_FLAG_ACTIVE) m_activeGameObjects.emplace(data.mapid, guid);`
pub async fn load_active_gameobject_entries(
    pool: &PgPool,
) -> Result<std::collections::HashSet<u32>, LoadError> {
    /// upstream: classic/src/game/Entities/GameObject.h `GAMEOBJECT_EXTRA_FLAG_ACTIVE`
    const ACTIVE: i64 = 0x1000;
    let rows = sqlx::query_as::<_, (i32,)>(
        "SELECT t.entry FROM vanilla.gameobject_template t WHERE t.extraflags & $1 <> 0",
    )
    .bind(ACTIVE)
    .fetch_all(pool)
    .await?;
    let mut entries = std::collections::HashSet::with_capacity(rows.len());
    for (entry,) in rows {
        entries.insert(count(entry, "active gameobject entry")?);
    }
    Ok(entries)
}

/// The gameobject template entries whose `ExtraFlags` carry `GAMEOBJECT_EXTRA_FLAG_CUSTOM_ANIM_ON_USE`
/// (0x1): a trap of one plays its custom animation when it is used, and a goober plays its
/// `goober.customAnim` instead of swinging to `GO_STATE_ACTIVE`. Read by its own query for the same
/// reason as [`load_active_gameobject_entries`].
///
/// upstream: classic/src/game/Entities/GameObject.h `GAMEOBJECT_EXTRA_FLAG_CUSTOM_ANIM_ON_USE`,
/// read by `GameObject::Use` (`GAMEOBJECT_TYPE_TRAP` / `GAMEOBJECT_TYPE_GOOBER`)
///
/// # Errors
/// Returns [`LoadError`] if the query fails or an entry cannot convert.
pub async fn load_custom_anim_gameobject_entries(
    pool: &PgPool,
) -> Result<std::collections::HashSet<u32>, LoadError> {
    /// upstream: classic/src/game/Entities/GameObject.h `GAMEOBJECT_EXTRA_FLAG_CUSTOM_ANIM_ON_USE`
    const CUSTOM_ANIM_ON_USE: i64 = 0x1;
    let rows = sqlx::query_as::<_, (i32,)>(
        "SELECT t.entry FROM vanilla.gameobject_template t WHERE t.extraflags & $1 <> 0",
    )
    .bind(CUSTOM_ANIM_ON_USE)
    .fetch_all(pool)
    .await?;
    let mut entries = std::collections::HashSet::with_capacity(rows.len());
    for (entry,) in rows {
        entries.insert(count(entry, "custom-anim gameobject entry")?);
    }
    Ok(entries)
}

/// The TRAP templates whose `trapCustom.triggerOn` (`CustomData1`) is set, by entry: `1` springs on
/// a unit the trap may assist (a Basic Campfire warming its owner's friends), `2` on any unit at
/// all; an unlisted trap springs on a unit it may attack. Read by its own query for the same reason
/// as [`load_active_gameobject_entries`].
///
/// upstream: classic/src/game/Entities/GameObject.h `GameObjectInfo::trapCustom.triggerOn`, read
/// by `GameObject::Update` (`GO_READY` trap arm)
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a value cannot convert.
pub async fn load_trap_trigger_on(
    pool: &PgPool,
) -> Result<std::collections::HashMap<u32, u8>, LoadError> {
    /// upstream: classic/src/game/Globals/SharedDefines.h `GAMEOBJECT_TYPE_TRAP`
    const TYPE_TRAP: i16 = 6;
    let rows = sqlx::query_as::<_, (i32, i64)>(
        "SELECT t.entry, t.customdata1 FROM vanilla.gameobject_template t \
         WHERE t.type = $1 AND t.customdata1 <> 0",
    )
    .bind(TYPE_TRAP)
    .fetch_all(pool)
    .await?;
    let mut entries = std::collections::HashMap::with_capacity(rows.len());
    for (entry, trigger_on) in rows {
        entries.insert(
            count(entry, "trap gameobject entry")?,
            u8::try_from(trigger_on).map_err(|source| LoadError::OutOfRange {
                field: "trap triggerOn",
                value: trigger_on,
                source,
            })?,
        );
    }
    Ok(entries)
}

/// Loads every game object spawned on `map`, joined to its template.
///
/// `active_entries` is [`load_active_gameobject_entries`]' set: a loaded object whose entry is in
/// it comes back with [`GameObject::active`] set.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a stored value cannot convert.
#[expect(clippy::too_many_lines)]
pub async fn load_gameobjects<S: std::hash::BuildHasher + Sync>(
    pool: &PgPool,
    map: u32,
    only_guid: Option<i64>,
    chosen: &[(i64, i32)],
    active_entries: &std::collections::HashSet<u32, S>,
) -> Result<Vec<GameObject>, LoadError> {
    let (chosen_guids, chosen_entries): (Vec<i64>, Vec<i32>) = chosen.iter().copied().unzip();
    let map_id = i32::try_from(map).map_err(|source| LoadError::OutOfRange {
        field: "map",
        value: i64::from(map),
        source,
    })?;
    let rows = sqlx::query!(
        r#"SELECT g.guid, COALESCE(chosen.entry, NULLIF(g.id, 0), se.entry) AS "id!",
                  g.position_x::real AS "position_x!", g.position_y::real AS "position_y!",
                  g.position_z::real AS "position_z!", g.orientation::real AS "orientation!",
                  g.rotation0::real AS "rotation0!", g.rotation1::real AS "rotation1!",
                  g.rotation2::real AS "rotation2!", g.rotation3::real AS "rotation3!",
                  g.spawntimesecsmin,
                  t.type AS go_type, t.displayid, t.faction, t.flags, t.size,
                  t.data0, t.data1, t.data2, t.data3, t.data4, t.data5, t.data6, t.data7,
                  t.data8, t.data9, t.data10, t.data11, t.data12, t.data13, t.data14, t.data15,
                  t.data16, t.data17, t.data18, t.data19, t.data20, t.data21, t.data22, t.data23,
                  a.state AS "addon_state?", a.animprogress AS "addon_animprogress?"
           FROM vanilla.gameobject g
           LEFT JOIN vanilla.gameobject_spawn_entry se ON g.id = 0 AND se.guid = g.guid
           LEFT JOIN vanilla.gameobject_addon a ON a.guid = g.guid
           LEFT JOIN unnest($3::int8[], $4::int4[]) AS chosen(guid, entry)
             ON chosen.guid = g.guid
           JOIN vanilla.gameobject_template t
             ON t.entry = COALESCE(chosen.entry, NULLIF(g.id, 0), se.entry)
           WHERE g.map = $1 AND ($2::int8 IS NULL OR g.guid = $2)
             AND (cardinality($3::int8[]) = 0 OR chosen.guid IS NOT NULL)"#,
        map_id,
        only_guid,
        &chosen_guids,
        &chosen_entries,
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let entry = count(row.id, "gameobject id")?;
            let kind = byte(row.go_type, "gameobject type")?;
            // Type-specific data words are raw (some use -1 sentinels): reinterpret bits.
            let data = [
                u32::from_ne_bytes(i32::try_from(row.data0).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(row.data1.to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data2).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data3).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data4).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data5).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(row.data6.to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data7).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data8).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data9).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data10).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data11).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data12).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data13).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data14).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data15).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data16).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data17).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data18).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data19).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data20).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data21).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data22).unwrap_or(0).to_ne_bytes()),
                u32::from_ne_bytes(i32::try_from(row.data23).unwrap_or(0).to_ne_bytes()),
            ];
            // Doors/buttons may spawn open. upstream: GameObject::Create (door.startOpen).
            let default_state = if matches!(kind, go_type::DOOR | go_type::BUTTON) && data[0] != 0 {
                GO_STATE_ACTIVE
            } else {
                GO_STATE_READY
            };
            // A gameobject_addon row overrides the type default when its state is not -1.
            // upstream: GameObject::Create / LoadGameObjectFromDB — `if (data->goState != -1)`.
            let state = match row.addon_state {
                Some(s) if s != -1 => u8::try_from(s).unwrap_or(default_state),
                _ => default_state,
            };
            // upstream: gameobject_addon.animprogress over the create default (100).
            let anim_progress = row
                .addon_animprogress
                .and_then(|a| u8::try_from(a).ok())
                .unwrap_or(100);
            // upstream: trap.stealthed / trap.invisible (visibility masks; no detection yet).
            let hidden = kind == go_type::TRAP && (data[9] != 0 || data[11] != 0);
            Ok(GameObject {
                // Entry-bearing high guid, like creatures (the client resolves the template
                // from the guid).
                guid: ObjectGuid::from_high_entry_counter(
                    HighGuid::GameObject,
                    entry,
                    count_i64(row.guid, "gameobject guid")?,
                ),
                entry,
                position: Position {
                    map,
                    zone: 0,
                    x: row.position_x,
                    y: row.position_y,
                    z: row.position_z,
                    orientation: row.orientation,
                },
                rotation: [row.rotation0, row.rotation1, row.rotation2, row.rotation3],
                display_id: count(row.displayid, "gameobject displayid")?,
                faction: count(row.faction, "gameobject faction")?,
                flags: count_i64(row.flags, "gameobject flags")?,
                // Same zero-scale rule as creatures: 0 renders invisible.
                size: if row.size > 0.0 { row.size } else { 1.0 },
                go_type: kind,
                data,
                state,
                anim_progress,
                // A world spawn has no level. upstream: `GameObject::Create` leaves `GAMEOBJECT_LEVEL` 0.
                level: 0,
                hidden,
                // upstream: GAMEOBJECT_EXTRA_FLAG_ACTIVE (0x1000) — `ObjectMgr::LoadActiveEntities`
                // force-loads this spawn's grid at map creation.
                active: active_entries.contains(&entry),
                // Negative = no automatic respawn (script-driven); clamp to "long".
                // upstream: GameObjectData (negative spawntimesecs marks one-shot spawns).
                respawn_secs: u32::try_from(i64::from(row.spawntimesecsmin)).unwrap_or(0),
                // A negative spawntime marks a script-spawned object: it starts dormant and stays
                // up for `-spawntimesecs` once a RESPAWN_GAMEOBJECT raises it.
                script_spawn_secs: (row.spawntimesecsmin < 0)
                    .then(|| row.spawntimesecsmin.unsigned_abs()),
            })
        })
        .collect()
}

pub(crate) async fn load_items(
    pool: &PgPool,
    guid: i32,
    loot_store: &crate::loot::LootStore,
) -> Result<Vec<OwnedItem>, LoadError> {
    let rows = sqlx::query!(
        r#"SELECT ci.bag, ci.slot, ii.item_guid, ii.entry, ii.stack_count, ii.durability,
                  ii.temp_enchant_id, ii.temp_enchant_expires_at, ii.perm_enchant_id,
                  ii.randomprop_id, ii.dyn_flags, ii.duration AS "duration?",
                  ii.creator_guid AS "creator_guid?", ii.item_text_id,
                  cg.owner_guid AS "gift_creator?", cg.entry AS "gift_entry?"
           FROM vanilla.character_inventory ci
           JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid
           LEFT JOIN vanilla.character_gifts cg ON cg.item_guid = ii.item_guid
           WHERE ci.owner_guid = $1
           ORDER BY ci.bag, ci.slot"#,
        guid,
    )
    .fetch_all(pool)
    .await?;
    // The persisted per-instance charge counts, read separately: `item_instance.spell_charges` is a
    // column the committed `.sqlx` cache does not know, and widening the checked query above would
    // mean regenerating that cache (forbidden here — see the `sqlx-prepare` Justfile recipe). A guid
    // absent from the map keeps the template's base, which is upstream's own fallback.
    // upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` (`ITEM_FIELD_SPELL_CHARGES`)
    let item_guids: Vec<u32> = rows
        .iter()
        .map(|row| row.item_guid.unsigned_abs())
        .collect();
    let charges = super::super::item_db::load_spell_charges(pool, &item_guids).await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let entry = count(row.entry, "item entry")?;
        let Some(template) = loot_store.item_template(entry) else {
            // An item whose template is no longer in the cache (a removed/unknown entry); skip it
            // rather than fail the whole login. Matches the spirit of the loot path's unknown-entry skip.
            tracing::warn!(entry, "skipping owned item with unknown item_template");
            continue;
        };
        let temp_enchant = row
            .temp_enchant_id
            .zip(row.temp_enchant_expires_at)
            .map(|(id, expires_at)| {
                Ok::<_, LoadError>(TempEnchant {
                    id: count(id, "temp_enchant_id")?,
                    expires_at,
                    // The enchantment modifier is transient (never persisted), exactly like
                    // upstream's `Item::m_enchantmentModifier` — a relog reads 0.
                    modifier: 0,
                })
            })
            .transpose()?;
        items.push(build_owned_item(
            template,
            &ItemInstanceData {
                item_guid: count(row.item_guid, "item_guid")?,
                entry,
                bag: byte(row.bag, "item bag")?,
                slot: byte(row.slot, "item slot")?,
                count: count(row.stack_count, "stack_count")?,
                durability: row.durability.map(i32::unsigned_abs),
                duration_override: row
                    .duration
                    .map(|value| count(value, "duration"))
                    .transpose()?,
                spell_charges: charges.get(&row.item_guid.unsigned_abs()).copied(),
                temp_enchant,
                perm_enchant: count(row.perm_enchant_id, "perm_enchant_id")?,
                random_prop: count(row.randomprop_id, "randomprop_id")?,
                enchant_stats: GearBonus::default(),
                enchant_resistances: [0; 6],
                dyn_flags: u32::try_from(row.dyn_flags).unwrap_or(0),
                gift_creator: row.gift_creator.map_or(ObjectGuid::EMPTY, |counter| {
                    ObjectGuid::from_high_counter(
                        HighGuid::Player,
                        count(counter, "gift_creator").unwrap_or(0),
                    )
                }),
                gift_entry: row
                    .gift_entry
                    .map_or(0, |entry| count(entry, "gift_entry").unwrap_or(0)),
                creator: row.creator_guid.map_or(ObjectGuid::EMPTY, |counter| {
                    ObjectGuid::from_high_counter(
                        HighGuid::Player,
                        count(counter, "creator_guid").unwrap_or(0),
                    )
                }),
                item_text_id: u32::try_from(row.item_text_id).unwrap_or(0),
            },
        ));
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    /// `load_active_gameobject_entries` is a runtime `query_as`, so nothing offline proves it
    /// decodes: a wrong column type or a renamed column compiles green and returns an empty set,
    /// and an empty set is indistinguishable from "no template is flagged active" — the
    /// force-loaded grids would simply stop happening, silently. This runs the real statement
    /// against the real schema and checks the row count against the data itself.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_gameobject_extraflags_query_decodes_against_the_live_schema() -> anyhow::Result<()>
    {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let entries = super::load_active_gameobject_entries(&pool).await?;
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.gameobject_template WHERE extraflags & 4096 <> 0",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            i64::try_from(entries.len()).unwrap_or(i64::MAX),
            rows,
            "every gameobject template flagged GAMEOBJECT_EXTRA_FLAG_ACTIVE must survive the decode"
        );
        Ok(())
    }

    /// `load_trap_trigger_on` is a runtime `query_as` over `customdata1` (a `bigint`) and `type` (a
    /// `smallint`): the real statement against the real schema, with the Basic Campfire's
    /// friendly trigger as the spot check.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_gameobject_trap_trigger_on_query_decodes_against_the_live_schema()
    -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let entries = super::load_trap_trigger_on(&pool).await?;
        let rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.gameobject_template WHERE type = 6 AND customdata1 <> 0",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(i64::try_from(entries.len()).unwrap_or(i64::MAX), rows);
        assert_eq!(
            entries.get(&31_442),
            Some(&1),
            "the Basic Campfire warms friends"
        );
        Ok(())
    }
}
