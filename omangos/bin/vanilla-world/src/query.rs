//! Object query responses: the client asks the server to resolve names and template data for the
//! guids/entries it sees, and shows placeholders ("…", "Unknown", invisible gear) until it gets a reply.
//!
//! upstream: classic/src/game/Entities/QueryHandler.cpp (`HandleNameQueryOpcode`,
//! `HandleCreatureQueryOpcode`), classic/src/game/Entities/ItemHandler.cpp
//! (`HandleItemQuerySingleOpcode`).

use std::collections::HashMap;

use anyhow::{Context, Result};
use shared::ObjectGuid;
use sqlx::PgPool;
use world_core::locales::Locale;

/// One past the last `ItemSpelltriggerType` the client understands. The reference forwards the
/// stored trigger verbatim for everything below this and treats anything at or above it as a
/// database error, blanking the SPELL as well as the trigger.
///
/// upstream: classic/src/game/Entities/ItemPrototype.h:52 `MAX_ITEM_SPELLTRIGGER`
const MAX_ITEM_SPELLTRIGGER: u32 = 6;

/// One past the last `InventoryType`. A stored value at or above it is a database error the
/// reference logs and rewrites to `INVTYPE_NON_EQUIP`.
///
/// upstream: classic/src/game/Entities/ItemPrototype.h:140 `MAX_INVTYPE`
const MAX_INVTYPE: u32 = 29;

/// Builds the `SMSG_NAME_QUERY_RESPONSE` packet for a player guid, or `None` if no such character
/// exists (upstream's DB callback returns without a reply when the row is missing).
///
/// # Errors
/// Returns an error if the query fails.
pub async fn name_response(
    pool: &PgPool,
    guid: ObjectGuid,
) -> Result<Option<(wire::ServerOpcode, Vec<u8>)>> {
    let counter = i32::try_from(guid.counter()).context("queried guid out of range")?;
    let Some(row) = sqlx::query!(
        "SELECT name, race, class, gender FROM vanilla.character WHERE guid = $1",
        counter,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried character")?
    else {
        return Ok(None);
    };

    Ok(Some(name_query_packet(
        guid, &row.name, row.race, row.class, row.gender,
    )))
}

/// The `mangos_string` 47 text the reference substitutes for a blank character name.
///
/// upstream: classic/src/game/Tools/Language.h `LANG_NON_EXIST_CHARACTER` (= 47), whose
/// `content_default` in `sql/base/mangos.sql` is this string.
const NON_EXIST_CHARACTER: &str = "<non-existing character>";

/// The low byte of a `smallint` column, widened back to the `uint32` the wire carries. Upstream
/// reads these three columns with `Field::GetUInt8()` into `uint32` response fields and forwards
/// whatever they hold, so an out-of-range stored value is truncated, never rejected.
fn low_byte(value: i16) -> u32 {
    let [low, _] = value.to_le_bytes();
    u32::from(low)
}

/// Builds the reply body for a `vanilla.character` row that exists. A row always produces a reply —
/// only a *missing* row leaves the client unanswered — and a blank stored name is answered with
/// [`NON_EXIST_CHARACTER`] plus race/gender/class `0`, the values `CharacterNameQueryResponse`'s
/// member defaults still hold when the callback's `if (!response.name.empty())` guard skips them.
///
/// The layout is [`wire::server::name_query::name_query_response`]; what happens here is the
/// substitution the reference's DB callback performs — a blank stored name becomes the
/// placeholder AND leaves race/gender/class at the struct's `0` defaults, because
/// `if (!response.name.empty())` never runs.
///
/// The realm is always empty: this port is one realm, and the client fills in its own name.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::SendNameQueryResponse` (:36)
/// and `WorldSession::SendNameQueryResponseFromDBCallBack` (:64); the `0` defaults come from
/// classic/src/game/Server/WorldSession.h `CharacterNameQueryResponse` (:144).
fn name_query_packet(
    guid: ObjectGuid,
    name: &str,
    race: i16,
    class: i16,
    gender: i16,
) -> (wire::ServerOpcode, Vec<u8>) {
    let named = !name.is_empty();
    let (race, gender, class) = if named {
        (low_byte(race), low_byte(gender), low_byte(class))
    } else {
        (0, 0, 0)
    };
    wire::server::name_query::name_query_response(
        guid.raw(),
        if named { name } else { NON_EXIST_CHARACTER },
        "",
        race,
        gender,
        class,
    )
}

/// Builds the raw `SMSG_CREATURE_QUERY_RESPONSE` body for `CMSG_CREATURE_QUERY`. An unknown entry
/// answers with `entry | 0x80000000` alone, matching `HandleCreatureQueryOpcode`'s `else` branch.
///
/// The database read and locale resolution; the wire encoding itself (and the reasoning for why
/// it takes a plain `u32` family/type rather than the typed crate's `CreatureFamily` enum) lives
/// in [`wire::server::creature_query`].
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleCreatureQueryOpcode`
/// (:143-193).
///
/// # Errors
/// Returns the database error if the template read fails.
pub async fn creature_response(
    pool: &PgPool,
    entry: u32,
    locale: Locale,
) -> Result<(wire::ServerOpcode, Vec<u8>)> {
    let entry_id = i32::try_from(entry).context("queried creature entry out of range")?;
    // The plugin-aware union view (vanilla ⋃ plugin templates), so the client's name/model query for
    // a plugin-registered entry resolves — answering "not found" here leaves the unit nameless and
    // modelless, i.e. the NPC does not exist as far as the client is concerned. The view drops every
    // column's NOT NULL, so each carries an explicit `!` override — sound because both base tables
    // share the same NOT NULL constraints (`plugins.creature_template` is `LIKE
    // vanilla.creature_template INCLUDING ALL`).
    let row = sqlx::query!(
        r#"SELECT name AS "name!", subname, creaturetype AS "creaturetype!", family AS "family!",
                  rank AS "rank!", creaturetypeflags AS "creaturetypeflags!",
                  displayid1 AS "displayid1!", petspelldataid AS "petspelldataid!",
                  civilian AS "civilian!"
           FROM plugins.creature_template_all WHERE entry = $1"#,
        entry_id,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried creature template")?;

    let Some(row) = row else {
        return Ok(wire::server::creature_query::creature_query_response(
            entry, None,
        ));
    };

    let translations = locale_strings(
        pool,
        "locales_creature",
        "entry",
        entry_id,
        locale,
        &["name", "subname"],
    )
    .await?;

    // `name`/`subname` are fixed-width `char(n)` columns, so trim the padding the client would show.
    let name = localized(&translations, 0, row.name.trim_end().to_owned());
    let sub_name = localized(
        &translations,
        1,
        row.subname.unwrap_or_default().trim_end().to_owned(),
    );

    let fields = wire::server::creature_query::CreatureQueryFields {
        name,
        sub_name,
        type_flags: nonneg(row.creaturetypeflags),
        creature_type: nonneg(row.creaturetype),
        family: nonneg(row.family),
        rank: nonneg(row.rank),
        spell_data_id: nonneg(row.petspelldataid),
        display_id: nonneg(row.displayid1),
        civilian: u16::try_from(nonneg(row.civilian)).unwrap_or(0),
    };
    Ok(wire::server::creature_query::creature_query_response(
        entry,
        Some(&fields),
    ))
}

/// Clamps a stored signed id to a non-negative `u32` (ids are never meaningfully negative).
fn nonneg(value: impl Into<i64>) -> u32 {
    u32::try_from(value.into()).unwrap_or(0)
}

/// Reads one `locales_*` row's translations for `locale`, one string per entry in `fields`.
///
/// Every `locales_*` table is the same shape: a key column plus one `{field}_locN` column per
/// locale, per translatable field. This selects exactly the column each field needs for *this*
/// locale and returns the values positionally, so a caller reads them in the order it asked for.
///
/// Returns all-empty for the default locale **without querying**: `locales_*` carries no column for
/// `enUS` at all (the base table's own column is the default), so an enUS session has nothing to
/// look up. That mirrors upstream, whose storage index for the default locale is `-1` — an index it
/// cannot address, so the default string always answers.
///
/// An absent row, a `NULL` column, or an empty string all leave the caller on its base string. That
/// is upstream's rule verbatim: `if (loc_idx >= 0 && vec.size() > loc_idx && !vec[loc_idx].empty())`.
///
/// `table` and `fields` are compile-time constants at every call site, never client input.
///
/// # Errors
/// Returns the database error if the read fails.
///
/// upstream: the `ObjectMgr::Get*LocaleStrings` family (e.g.
/// classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GetCreatureLocaleStrings`]), fed by the
/// `ObjectMgr::Load*Locales` loaders
async fn locale_strings(
    pool: &PgPool,
    table: &str,
    key_column: &str,
    key: i32,
    locale: Locale,
    fields: &[&str],
) -> Result<Vec<String>> {
    use sqlx::Row as _;

    if locale == world_core::locales::DEFAULT_LOCALE || fields.is_empty() {
        return Ok(vec![String::new(); fields.len()]);
    }
    // 1.12's MAX_LOCALE is 7, so `locale.index()` is 1..=6 here and never names `_loc7`/`_loc8` —
    // columns the schema carries for later expansions and this client must never be served.
    let columns = fields
        .iter()
        .map(|field| format!("{field}_loc{}", locale.index()))
        .collect::<Vec<_>>()
        .join(", ");
    // `AssertSqlSafe`: the only interpolated parts are `table`, `key_column` and `fields`, which are
    // `&'static str` literals at every call site in this file, plus `locale.index()` — a `usize`
    // from a closed enum of seven variants. No caller-supplied or client-supplied text reaches the
    // statement; the looked-up key is a bind parameter.
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {columns} FROM vanilla.{table} WHERE {key_column} = $1"
    )))
    .bind(key)
    .fetch_optional(pool)
    .await
    .with_context(|| format!("reading {table}"))?;

    let Some(row) = row else {
        return Ok(vec![String::new(); fields.len()]);
    };
    let mut out = Vec::with_capacity(fields.len());
    for field in fields {
        let column = format!("{field}_loc{}", locale.index());
        // Every localised column in every `locales_*` table is `text` or `character varying`, both
        // of which decode to `String`, and all are nullable.
        let value: Option<String> = row
            .try_get(column.as_str())
            .with_context(|| format!("reading {table}.{column}"))?;
        out.push(value.unwrap_or_default());
    }
    Ok(out)
}

/// Picks the localised string when the row has a non-empty one, and the base column otherwise.
///
/// upstream: the `!vec[loc_idx].empty()` guard every `Get*LocaleStrings` applies before overwriting
/// the default it was handed.
fn localized(translations: &[String], index: usize, base: String) -> String {
    match translations.get(index) {
        Some(text) if !text.is_empty() => text.clone(),
        _ => base,
    }
}

/// Reinterprets a stored `uint32` cooldown as the `i32` the wire struct models — the same four bytes
/// the reference writes with `data << uint32(...)`.
fn signed(value: impl Into<i64>) -> i32 {
    i32::from_ne_bytes(nonneg(value).to_ne_bytes())
}

/// The `spell_template` cooldown fields an item query falls back to: `RecoveryTime`, `Category` and
/// `CategoryRecoveryTime`.
#[derive(Debug, Clone, Copy)]
struct SpellRecovery {
    recovery_time: i64,
    category: i64,
    category_recovery_time: i64,
}

/// The recovery fields of each spell in `ids` that `spell_template` knows. An id with no row is
/// absent from the map — including id `0`, which every unused item spell slot carries and which the
/// reference's `LookupEntry` likewise resolves to null.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp
/// `sSpellTemplate.LookupEntry<SpellEntry>(Spell.SpellId)`
///
/// # Errors
/// Returns the database error if the read fails.
async fn spell_recoveries(pool: &PgPool, ids: &[i32]) -> Result<HashMap<i32, SpellRecovery>> {
    let wanted: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
    let rows: Vec<(i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT id, recoverytime, category, categoryrecoverytime \
         FROM vanilla.spell_template WHERE id = ANY($1)",
    )
    .bind(wanted)
    .fetch_all(pool)
    .await
    .context("reading item spell recovery times")?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, recovery_time, category, category_recovery_time)| {
            Some((
                i32::try_from(id).ok()?,
                SpellRecovery {
                    recovery_time,
                    category,
                    category_recovery_time,
                },
            ))
        })
        .collect())
}

/// The stored `inventorytype`, or `INVTYPE_NON_EQUIP` when it names no slot the client knows.
///
/// This was the one field in the entire body that could fail the request, and `item_response`'s
/// error propagates out of the in-world loop — so a single malformed `item_template` row would have
/// dropped the querying player's session rather than costing them one tooltip. The reference has
/// nothing to fail here: it rewrites the value at load time and carries on.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp:2604 `ObjectMgr::LoadItemPrototypes`
/// (`if (proto->InventoryType >= MAX_INVTYPE) { outErrorDb(...); InventoryType = INVTYPE_NON_EQUIP; }`)
fn item_inventory_type(entry: u32, stored: i16) -> u32 {
    /// `INVTYPE_NON_EQUIP`. upstream: classic/src/game/Entities/ItemPrototype.h (:109).
    const INVTYPE_NON_EQUIP: u32 = 0;
    let value = nonneg(stored);
    // The bound is the reference's own `>= MAX_INVTYPE`, not the set of values some enum happens
    // to name: the clamp is real upstream behaviour, so it stays, but it is a range check.
    if value >= MAX_INVTYPE {
        // The reference logs this once at startup over its single in-memory store; the port reads
        // `item_template` per query, so the warning rides the query instead.
        tracing::warn!(
            entry,
            inventory_type = stored,
            max = MAX_INVTYPE,
            "item inventory type out of range; sending INVTYPE_NON_EQUIP"
        );
        return INVTYPE_NON_EQUIP;
    }
    value
}

/// One `SMSG_ITEM_QUERY_SINGLE_RESPONSE` spell slot, built from the stored
/// `(spellid, spelltrigger, spellcharges, spellcooldown, spellcategory, spellcategorycooldown)` and
/// the spell's own recovery fields (`None` when `spell_template` has no such spell).
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleItemQuerySingleOpcode`
/// (the `pProto->Spells` loop). Three branches, in the reference's own order: the item template wins
/// whenever it sets *either* cooldown (`SpellCooldown >= 0 || SpellCategoryCooldown >= 0`);
/// otherwise the spell's own recovery fields are sent; and a slot whose spell does not resolve is
/// blanked to `0, 0, 0, uint32(-1), 0, uint32(-1)` — which is the branch every unused slot takes,
/// since `LookupEntry(0)` is null.
///
/// Returns the typed record and, separately, the trigger's TRUE wire value: the dependency's
/// `SpellTriggerType` models only `ON_USE`/`ON_EQUIP`/`CHANCE_ON_HIT`, where the reference has a
/// `uint32` it forwards untouched — so `SOULSTONE` (4) and `ON_NO_DELAY_USE` (5) have no variant to
/// live in and the typed field carries a placeholder that
/// [`serialize_item_response`] overwrites with this value.
fn item_spell_record(
    stored: (i32, i16, i16, i32, i32, i32),
    spell_recovery: Option<SpellRecovery>,
) -> wire::server::item_query::ItemSpell {
    use wire::server::item_query::ItemSpell;

    let (spell, trigger, charges, cooldown, category, category_cooldown) = stored;
    // `0, 0, 0, -1, 0, -1` — the reference's own shape for a slot whose spell it cannot look up,
    // and NOT six zeros.
    let blank = ItemSpell::unresolved();
    let Some(recovery) = spell_recovery else {
        return blank;
    };
    // upstream: `ObjectMgr::LoadItemPrototypes` (ObjectMgr.cpp:2724) rejects a trigger the client
    // has no meaning for as bad data, and blanks the SPELL as well as the trigger so the slot goes
    // inert. The reference sanitizes its one in-memory store once at startup; the port reads
    // `item_template` per query and so checks it here, which is why the log is a warning rather
    // than the reference's `outErrorDb`.
    let wire_trigger = nonneg(trigger);
    if wire_trigger >= MAX_ITEM_SPELLTRIGGER {
        tracing::warn!(
            spell,
            trigger,
            "item spell trigger out of range; blanking the slot"
        );
        return blank;
    }
    let db_data = cooldown >= 0 || category_cooldown >= 0;
    ItemSpell {
        spell: nonneg(spell),
        // The trigger is the plain `uint32` the reference writes. It used to be a placeholder
        // patched over after serialization, because the typed model had three variants where 1.12
        // has more.
        trigger: wire_trigger,
        // The database controls this sign: negative means the item is consumed with its charges.
        charges: i32::from(charges),
        cooldown: if db_data {
            cooldown
        } else {
            signed(recovery.recovery_time)
        },
        category: if db_data {
            nonneg(category)
        } else {
            nonneg(recovery.category)
        },
        category_cooldown: if db_data {
            category_cooldown
        } else {
            signed(recovery.category_recovery_time)
        },
    }
}

/// Builds the `SMSG_ITEM_QUERY_SINGLE_RESPONSE` for an `item_template` entry. The client caches the
/// reply (ItemCache.wdb) and uses it to render gear models, icons, and tooltips.
///
/// upstream: `WorldSession::HandleItemQuerySingleOpcode` — field-for-field, including its quirks:
/// consumables always send subclass 0, names 2–4 are empty, the required-reputation rank is only sent
/// when a reputation faction is set, and an unknown entry replies with the high bit set on the id.
///
/// # Errors
/// Returns an error if the query fails.
// One field-for-field packet mapping; splitting it would obscure the 1:1 correspondence with upstream.
#[expect(clippy::too_many_lines)]
pub async fn item_response(pool: &PgPool, entry: u32, locale: Locale) -> Result<Vec<u8>> {
    let entry_id = i32::try_from(entry).context("queried item entry out of range")?;
    let row = sqlx::query!(
        r#"SELECT class, subclass, name, displayid, quality, flags, buyprice, sellprice,
                  inventorytype, allowableclass, allowablerace, itemlevel, requiredlevel,
                  requiredskill, requiredskillrank, requiredspell, requiredhonorrank,
                  requiredcityrank, requiredreputationfaction, requiredreputationrank,
                  maxcount, stackable, containerslots,
                  stat_type1, stat_value1, stat_type2, stat_value2, stat_type3, stat_value3,
                  stat_type4, stat_value4, stat_type5, stat_value5, stat_type6, stat_value6,
                  stat_type7, stat_value7, stat_type8, stat_value8, stat_type9, stat_value9,
                  stat_type10, stat_value10,
                  dmg_min1::real AS "dmg_min1!", dmg_max1::real AS "dmg_max1!", dmg_type1,
                  dmg_min2::real AS "dmg_min2!", dmg_max2::real AS "dmg_max2!", dmg_type2,
                  dmg_min3::real AS "dmg_min3!", dmg_max3::real AS "dmg_max3!", dmg_type3,
                  dmg_min4::real AS "dmg_min4!", dmg_max4::real AS "dmg_max4!", dmg_type4,
                  dmg_min5::real AS "dmg_min5!", dmg_max5::real AS "dmg_max5!", dmg_type5,
                  armor, holy_res, fire_res, nature_res, frost_res, shadow_res, arcane_res,
                  delay, ammo_type, rangedmodrange::real AS "rangedmodrange!",
                  spellid_1, spelltrigger_1, spellcharges_1, spellcooldown_1, spellcategory_1,
                  spellcategorycooldown_1,
                  spellid_2, spelltrigger_2, spellcharges_2, spellcooldown_2, spellcategory_2,
                  spellcategorycooldown_2,
                  spellid_3, spelltrigger_3, spellcharges_3, spellcooldown_3, spellcategory_3,
                  spellcategorycooldown_3,
                  spellid_4, spelltrigger_4, spellcharges_4, spellcooldown_4, spellcategory_4,
                  spellcategorycooldown_4,
                  spellid_5, spelltrigger_5, spellcharges_5, spellcooldown_5, spellcategory_5,
                  spellcategorycooldown_5,
                  bonding, description, pagetext, languageid, pagematerial, startquest, lockid,
                  material, sheath, randomproperty, block, itemset, maxdurability, area, map,
                  bagfamily
           FROM vanilla.item_template WHERE entry = $1"#,
        entry_id,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried item template")?;

    let Some(row) = row else {
        // upstream replies with the entry's high bit set when the template is unknown.
        return Ok(wire::server::item_query::item_not_found(entry).1);
    };

    // The consumable rule lives in the builder now — it is a wire rule, and this is the only
    // caller that would have to remember it. The stored subclass goes out as it stands.
    let stats = [
        (row.stat_type1, row.stat_value1),
        (row.stat_type2, row.stat_value2),
        (row.stat_type3, row.stat_value3),
        (row.stat_type4, row.stat_value4),
        (row.stat_type5, row.stat_value5),
        (row.stat_type6, row.stat_value6),
        (row.stat_type7, row.stat_value7),
        (row.stat_type8, row.stat_value8),
        (row.stat_type9, row.stat_value9),
        (row.stat_type10, row.stat_value10),
    ]
    // The stat TYPE is the plain `uint32` the reference writes. It was
    // `ItemStatType::try_from(..).unwrap_or_default()`, which turned an unmodelled type into
    // **Mana** — a silent relabel, since both are well-formed words.
    .map(|(kind, value)| wire::server::item_query::ItemStat {
        stat_type: nonneg(kind),
        value: i32::from(value),
    });

    let damages = [
        (row.dmg_min1, row.dmg_max1, row.dmg_type1),
        (row.dmg_min2, row.dmg_max2, row.dmg_type2),
        (row.dmg_min3, row.dmg_max3, row.dmg_type3),
        (row.dmg_min4, row.dmg_max4, row.dmg_type4),
        (row.dmg_min5, row.dmg_max5, row.dmg_type5),
    ]
    .map(|(min, max, school)| wire::server::item_query::ItemDamage {
        minimum: min,
        maximum: max,
        school: nonneg(school),
    });

    let stored_spells: [(i32, i16, i16, i32, i32, i32); 5] = [
        (
            row.spellid_1,
            row.spelltrigger_1,
            row.spellcharges_1,
            row.spellcooldown_1,
            row.spellcategory_1,
            row.spellcategorycooldown_1,
        ),
        (
            row.spellid_2,
            row.spelltrigger_2,
            row.spellcharges_2,
            row.spellcooldown_2,
            row.spellcategory_2,
            row.spellcategorycooldown_2,
        ),
        (
            row.spellid_3,
            row.spelltrigger_3,
            row.spellcharges_3,
            row.spellcooldown_3,
            row.spellcategory_3,
            row.spellcategorycooldown_3,
        ),
        (
            row.spellid_4,
            row.spelltrigger_4,
            row.spellcharges_4,
            row.spellcooldown_4,
            row.spellcategory_4,
            row.spellcategorycooldown_4,
        ),
        (
            row.spellid_5,
            row.spelltrigger_5,
            row.spellcharges_5,
            row.spellcooldown_5,
            row.spellcategory_5,
            row.spellcategorycooldown_5,
        ),
    ];
    let recoveries = spell_recoveries(pool, &stored_spells.map(|slot| slot.0)).await?;
    let spells =
        stored_spells.map(|slot| item_spell_record(slot, recoveries.get(&slot.0).copied()));

    let translations = locale_strings(
        pool,
        "locales_item",
        "entry",
        entry_id,
        locale,
        &["name", "description"],
    )
    .await?;

    // Every id here is the plain `uint32` the reference writes. Six of them used to be closed
    // enums with a fallback, and two of those fallbacks were silent relabels rather than refusals:
    // an unmodelled `stat_type` became Mana and an unmodelled `required_skill` became NO skill
    // requirement. `Bonding`, `Language`, `PageTextMaterial`, `SheatheType`, `Area`, `Map`,
    // `BagFamily`, `ItemQuality` and `InventoryType` were the same shape.
    //
    // The three masks the DB stores signed (`allowableclass`, `allowablerace`, `material`) are
    // REINTERPRETED, not clamped: upstream holds all three in `uint32` fields, and `-1` means
    // "everyone" / "none" where `0` would mean "nobody" / "the first material".
    let template = wire::server::item_query::ItemTemplate {
        entry,
        class: nonneg(row.class),
        subclass: nonneg(row.subclass),
        name: localized(&translations, 0, row.name.trim_end().to_owned()),
        display_id: nonneg(row.displayid),
        quality: nonneg(row.quality),
        flags: nonneg(row.flags),
        buy_price: nonneg(row.buyprice),
        sell_price: nonneg(row.sellprice),
        inventory_type: item_inventory_type(entry, row.inventorytype),
        allowed_class: u32::from_ne_bytes(row.allowableclass.to_ne_bytes()),
        allowed_race: u32::from_ne_bytes(row.allowablerace.to_ne_bytes()),
        item_level: nonneg(row.itemlevel),
        required_level: nonneg(row.requiredlevel),
        required_skill: nonneg(row.requiredskill),
        required_skill_rank: nonneg(row.requiredskillrank),
        required_spell: nonneg(row.requiredspell),
        required_honor_rank: nonneg(row.requiredhonorrank),
        required_city_rank: nonneg(row.requiredcityrank),
        required_faction: nonneg(row.requiredreputationfaction),
        required_faction_rank: nonneg(row.requiredreputationrank),
        max_count: nonneg(row.maxcount),
        stackable: nonneg(row.stackable),
        container_slots: nonneg(row.containerslots),
        stats,
        damages,
        armor: nonneg(row.armor),
        resistances: [
            nonneg(row.holy_res),
            nonneg(row.fire_res),
            nonneg(row.nature_res),
            nonneg(row.frost_res),
            nonneg(row.shadow_res),
            nonneg(row.arcane_res),
        ],
        delay: nonneg(row.delay),
        ammo_type: nonneg(row.ammo_type),
        ranged_mod_range: row.rangedmodrange,
        spells,
        bonding: nonneg(row.bonding),
        description: localized(&translations, 1, row.description.trim_end().to_owned()),
        page_text: nonneg(row.pagetext),
        language: nonneg(row.languageid),
        page_material: nonneg(row.pagematerial),
        start_quest: nonneg(row.startquest),
        lock_id: nonneg(row.lockid),
        material: u32::from_ne_bytes(i32::from(row.material).to_ne_bytes()),
        sheath: nonneg(row.sheath),
        random_property: nonneg(row.randomproperty),
        block: nonneg(row.block),
        item_set: nonneg(row.itemset),
        max_durability: nonneg(row.maxdurability),
        area: nonneg(row.area),
        map: nonneg(row.map),
        bag_family: nonneg(row.bagfamily),
    };
    Ok(wire::server::item_query::item_query_response(&template).1)
}

/// Builds `SMSG_QUEST_QUERY_RESPONSE` for `CMSG_QUEST_QUERY` (the client's quest-data cache).
/// `rate_drop_money` is the realm's `Rate.Drop.Money`, which scales the money word's reward.
///
/// upstream: `WorldSession::HandleQuestQueryOpcode` / `SendQuestQueryResponse`.
///
/// # Errors
/// Returns the database error if the template read fails.
// Field-for-field port of the reference's response; the length is the column count.
#[expect(clippy::too_many_lines)]
pub async fn quest_response(
    pool: &PgPool,
    quest_id: u32,
    locale: Locale,
    rate_drop_money: f32,
) -> Result<Option<(wire::ServerOpcode, Vec<u8>)>> {
    /// upstream: QuestDef.h `QUEST_FLAGS_HIDDEN_REWARDS`.
    const QUEST_FLAGS_HIDDEN_REWARDS: i32 = 0x0200;
    let id = i32::try_from(quest_id).context("queried quest id out of range")?;
    let Some(row) = sqlx::query!(
        "SELECT entry, method, questlevel, zoneorsort, type, \
                repobjectivefaction, repobjectivevalue, nextquestinchain, \
                reworreqmoney, rewmoneymaxlevel, rewspell, srcitemid, questflags, \
                rewitemid1, rewitemid2, rewitemid3, rewitemid4, \
                rewitemcount1, rewitemcount2, rewitemcount3, rewitemcount4, \
                rewchoiceitemid1, rewchoiceitemid2, rewchoiceitemid3, rewchoiceitemid4, \
                rewchoiceitemid5, rewchoiceitemid6, \
                rewchoiceitemcount1, rewchoiceitemcount2, rewchoiceitemcount3, \
                rewchoiceitemcount4, rewchoiceitemcount5, rewchoiceitemcount6, \
                pointmapid, pointx, pointy, pointopt, \
                title, objectives, details, endtext, \
                objectivetext1, objectivetext2, objectivetext3, objectivetext4, \
                reqitemid1, reqitemid2, reqitemid3, reqitemid4, \
                reqitemcount1, reqitemcount2, reqitemcount3, reqitemcount4, \
                reqcreatureorgoid1, reqcreatureorgoid2, reqcreatureorgoid3, reqcreatureorgoid4, \
                reqcreatureorgocount1, reqcreatureorgocount2, reqcreatureorgocount3, \
                reqcreatureorgocount4 \
         FROM vanilla.quest_template WHERE entry = $1",
        id,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried quest template")?
    else {
        return Ok(None);
    };

    let hidden = row.questflags & QUEST_FLAGS_HIDDEN_REWARDS != 0;
    // A hidden-rewards quest blanks the money word and all ten reward pairs — but NOT
    // `RewMoneyMaxLevel`, `RewSpell` or `SrcItemId`, which sit between them and ride out anyway.
    // upstream: `HandleQuestQueryOpcode`'s `if (pQuest->HasQuestFlag(QUEST_FLAGS_HIDDEN_REWARDS))`.
    let blanked = |value: u32| if hidden { 0 } else { value };
    let pair =
        |item: i32, count: i32| (blanked(item.unsigned_abs()), blanked(count.unsigned_abs()));
    // `quest_template.ReqCreatureOrGOId` is SIGNED and a gameobject objective is stored negative;
    // the wire carries `(-id) | 0x80000000`. Dropping that bit names the objective to the client
    // as a CREATURE entry of the same number. upstream: `HandleQuestQueryOpcode` (:322-325).
    let objective_id = |id: i32| {
        if id < 0 {
            id.unsigned_abs() | 0x8000_0000
        } else {
            id.unsigned_abs()
        }
    };

    let quest = wire::server::quest_query::QuestQuery {
        quest_id,
        method: u32::from(row.method.unsigned_abs()),
        // `uint32 QuestLevel` loaded with `GetUInt32()`: a -1 rides out as 0xFFFFFFFF, not 0.
        // upstream: classic/src/game/Quests/QuestDef.cpp:30, QuestHandler.cpp:262
        level: i32::from(row.questlevel).cast_unsigned(),
        // `zoneorsort` is negative for a sort key; the reference reinterprets rather than clamps.
        zone_or_sort: u32::from_ne_bytes(i32::from(row.zoneorsort).to_ne_bytes()),
        quest_type: row.r#type.unsigned_abs(),
        rep_objective_faction: row.repobjectivefaction.unsigned_abs(),
        rep_objective_value: row.repobjectivevalue.unsigned_abs(),
        next_quest_in_chain: row.nextquestinchain.unsigned_abs(),
        // `uint32(GetRewOrReqMoney())`: a scaled reward, or a charge reinterpreted as its two's
        // complement — which the client splits back into "required money".
        // upstream: classic/src/game/Quests/QuestHandler.cpp:274-277
        reward_money: blanked(
            world_core::quests::rew_or_req_money(row.reworreqmoney, rate_drop_money)
                .cast_unsigned(),
        ),
        // `GetRewMoneyMaxLevel()`, gated on QUEST_FLAGS_NO_MONEY_FROM_XP.
        // upstream: classic/src/game/Quests/QuestHandler.cpp:279
        reward_money_max_level: world_core::quests::rew_money_max_level(
            u32::try_from(row.rewmoneymaxlevel.max(0)).unwrap_or(0),
            row.questflags.unsigned_abs(),
        ),
        reward_spell: row.rewspell.unsigned_abs(),
        source_item: row.srcitemid.unsigned_abs(),
        flags: row.questflags.unsigned_abs(),
        point_map: row.pointmapid.unsigned_abs(),
        point_x: row.pointx,
        point_y: row.pointy,
        point_opt: row.pointopt.unsigned_abs(),
    };
    let rewards = [
        pair(row.rewitemid1, row.rewitemcount1),
        pair(row.rewitemid2, row.rewitemcount2),
        pair(row.rewitemid3, row.rewitemcount3),
        pair(row.rewitemid4, row.rewitemcount4),
    ];
    let choices = [
        pair(row.rewchoiceitemid1, row.rewchoiceitemcount1),
        pair(row.rewchoiceitemid2, row.rewchoiceitemcount2),
        pair(row.rewchoiceitemid3, row.rewchoiceitemcount3),
        pair(row.rewchoiceitemid4, row.rewchoiceitemcount4),
        pair(row.rewchoiceitemid5, row.rewchoiceitemcount5),
        pair(row.rewchoiceitemid6, row.rewchoiceitemcount6),
    ];
    let objective =
        |id: i32, kill: i32, item: i32, count: i32| wire::server::quest_query::QuestObjective {
            creature_or_go: objective_id(id),
            creature_or_go_count: kill.unsigned_abs(),
            item: item.unsigned_abs(),
            item_count: count.unsigned_abs(),
        };
    let objectives = [
        objective(
            row.reqcreatureorgoid1,
            row.reqcreatureorgocount1,
            row.reqitemid1,
            row.reqitemcount1,
        ),
        objective(
            row.reqcreatureorgoid2,
            row.reqcreatureorgocount2,
            row.reqitemid2,
            row.reqitemcount2,
        ),
        objective(
            row.reqcreatureorgoid3,
            row.reqcreatureorgocount3,
            row.reqitemid3,
            row.reqitemcount3,
        ),
        objective(
            row.reqcreatureorgoid4,
            row.reqcreatureorgocount4,
            row.reqitemid4,
            row.reqitemcount4,
        ),
    ];

    // The eight translatable strings, in the order this response writes them. `offerrewardtext`
    // and `requestitemstext` are localised by upstream too, but they ride the questgiver dialogue
    // packets rather than this one, so they are not read here.
    let translations = locale_strings(
        pool,
        "locales_quest",
        "entry",
        id,
        locale,
        &[
            "title",
            "objectives",
            "details",
            "endtext",
            "objectivetext1",
            "objectivetext2",
            "objectivetext3",
            "objectivetext4",
        ],
    )
    .await?;
    let title = localized(&translations, 0, row.title.unwrap_or_default());
    let objectives_text = localized(&translations, 1, row.objectives.unwrap_or_default());
    let details = localized(&translations, 2, row.details.unwrap_or_default());
    let end_text = localized(&translations, 3, row.endtext.unwrap_or_default());
    let objective_lines = [
        localized(&translations, 4, row.objectivetext1.unwrap_or_default()),
        localized(&translations, 5, row.objectivetext2.unwrap_or_default()),
        localized(&translations, 6, row.objectivetext3.unwrap_or_default()),
        localized(&translations, 7, row.objectivetext4.unwrap_or_default()),
    ];
    let text = wire::server::quest_query::QuestText {
        title: &title,
        objectives: &objectives_text,
        details: &details,
        end_text: &end_text,
        objective_text: [
            &objective_lines[0],
            &objective_lines[1],
            &objective_lines[2],
            &objective_lines[3],
        ],
    };

    Ok(Some(wire::server::quest_query::quest_query_response(
        &quest,
        &rewards,
        &choices,
        &objectives,
        &text,
    )))
}

/// The `(male, female)` translations `locale` has for each of `ids`, from `broadcast_text_locale`.
///
/// Returns an empty map for the default locale without querying: `broadcast_text_locale` carries
/// only non-default languages, so an enUS session has nothing to look up. A row missing from the
/// result, or one whose column is `NULL`/empty, simply leaves the caller on the default text — the
/// same fallback upstream applies when `maleText[locIdx]` is empty.
///
/// Column types (verified against `information_schema`): `id integer`, `locale character varying`,
/// `text_lang text NULL`, `text1_lang text NULL`.
///
/// # Errors
/// Returns the database error if the read fails.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadBroadcastTextLocales`]
/// (`SELECT Id, Locale, Text_lang, Text1_lang FROM broadcast_text_locale`), read back by
/// [`BroadcastText::GetText`]
async fn broadcast_text_locales(
    pool: &PgPool,
    ids: &[i32],
    locale: Locale,
) -> Result<std::collections::HashMap<i32, (String, String)>> {
    use sqlx::Row as _;

    if locale == world_core::locales::DEFAULT_LOCALE || ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT id, text_lang, text1_lang \
         FROM vanilla.broadcast_text_locale \
         WHERE id = ANY($1) AND locale = $2",
    )
    .bind(ids)
    .bind(locale.name())
    .fetch_all(pool)
    .await
    .context("reading broadcast_text_locale")?;

    let mut by_id = std::collections::HashMap::with_capacity(rows.len());
    for row in rows {
        let id: i32 = row
            .try_get("id")
            .context("reading broadcast text locale id")?;
        let male: Option<String> = row
            .try_get("text_lang")
            .context("reading localised broadcast text")?;
        let female: Option<String> = row
            .try_get("text1_lang")
            .context("reading localised broadcast text1")?;
        by_id.insert(id, (male.unwrap_or_default(), female.unwrap_or_default()));
    }
    Ok(by_id)
}

/// Builds a single-page `SMSG_NPC_TEXT_UPDATE` carrying `line` at probability 1.0 (remaining 7
/// pages empty at probability 0.0) for synthetic fallback gossip greetings.
fn single_page_npc_text(text_id: u32, line: &str) -> (wire::ServerOpcode, Vec<u8>) {
    let pages = std::array::from_fn(|idx| {
        if idx == 0 {
            wire::server::gossip::NpcTextBlock {
                probability: 1.0,
                text0: line.to_owned(),
                text1: line.to_owned(),
                language: 0,
                emotes: [(0, 0); 3],
            }
        } else {
            wire::server::gossip::NpcTextBlock {
                probability: 0.0,
                text0: String::new(),
                text1: String::new(),
                language: 0,
                emotes: [(0, 0); 3],
            }
        }
    });
    wire::server::gossip::npc_text_update(text_id, &pages)
}

/// Builds `SMSG_NPC_TEXT_UPDATE` for `CMSG_NPC_TEXT_QUERY`. The client requests the gossip
/// window's title text and will not render the window until this answers.
///
/// upstream: `WorldSession::HandleNpcTextQueryOpcode` — eight pages of probability, two texts
/// (each falling back to the other when empty), language, and three timed emotes; unknown ids
/// (including `DEFAULT_GOSSIP_MESSAGE` 0xFFFFFF) answer with "Greetings $N".
///
/// `locale` is the querying **session's** locale, not a server setting: upstream reads it as
/// `GetSessionDbLocaleIndex()` inside this very handler and passes it to
/// `BroadcastText::GetText(loc_idx, gender)`. Two clients in different languages asking for the same
/// `text_id` therefore get different packets.
///
/// # Errors
/// Returns the database error if the text read fails.
// Field-for-field port over the eight fixed pages; the length is the column count.
#[expect(clippy::too_many_lines)]
pub async fn npc_text_response(
    pool: &PgPool,
    text_id: u32,
    locale: Locale,
) -> Result<(wire::ServerOpcode, Vec<u8>)> {
    // Synthetic per-creature greeting (`0x00F0_0000 | entry`): look up the NPC's real Blizzard
    // `questgiver_greeting` or `trainer_greeting` text when it has no `gossip_menu` row.
    if text_id & world_core::npc::SYNTH_CREATURE_GREETING_MATCH
        == world_core::npc::SYNTH_CREATURE_GREETING_PREFIX
    {
        let entry =
            i32::try_from(text_id & world_core::npc::SYNTH_CREATURE_ENTRY_MASK).unwrap_or(0);
        let text: Option<String> = sqlx::query_scalar(
            "SELECT text FROM vanilla.questgiver_greeting WHERE type = 0 AND entry = $1 AND text IS NOT NULL AND text <> '' \
             UNION ALL \
             SELECT text FROM vanilla.trainer_greeting WHERE entry = $1 AND text IS NOT NULL AND text <> '' \
             LIMIT 1",
        )
        .bind(entry)
        .fetch_optional(pool)
        .await
        .unwrap_or(None);
        if let Some(line) = text {
            return Ok(single_page_npc_text(text_id, &line));
        }
    }
    // Synthetic role-specific RP greeting when an NPC has neither a gossip_menu nor a
    // questgiver/trainer greeting row (e.g. Auctioneers, Bankers, Vendors).
    if let Some(line) = world_core::npc::synth_role_greeting_text(text_id) {
        return Ok(single_page_npc_text(text_id, line));
    }

    let id = i32::try_from(text_id).unwrap_or(0);

    // `npc_text_broadcast_text`, when present for this id, overrides the entire record: every
    // option's probability comes from this row, and each option whose `BroadcastTextId` resolves
    // sources its two texts (male/female), language, and emotes from `broadcast_text`.
    // upstream: ObjectMgr::LoadGossipText (broadcast branch) + QueryHandler npc_text response.
    if let Some(bcast) = sqlx::query!(
        "SELECT prob0, prob1, prob2, prob3, prob4, prob5, prob6, prob7, \
                broadcasttextid0, broadcasttextid1, broadcasttextid2, broadcasttextid3, \
                broadcasttextid4, broadcasttextid5, broadcasttextid6, broadcasttextid7 \
         FROM vanilla.npc_text_broadcast_text WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
    .context("reading npc_text_broadcast_text")?
    {
        let pairs = [
            (bcast.prob0, bcast.broadcasttextid0),
            (bcast.prob1, bcast.broadcasttextid1),
            (bcast.prob2, bcast.broadcasttextid2),
            (bcast.prob3, bcast.broadcasttextid3),
            (bcast.prob4, bcast.broadcasttextid4),
            (bcast.prob5, bcast.broadcasttextid5),
            (bcast.prob6, bcast.broadcasttextid6),
            (bcast.prob7, bcast.broadcasttextid7),
        ];
        let wanted: Vec<i32> = pairs
            .iter()
            .map(|&(_, bid)| bid)
            .filter(|&bid| bid != 0)
            .collect();
        let texts = sqlx::query!(
            "SELECT id, text, text1, languageid, emoteid1, emoteid2, emoteid3, \
                    emotedelay1, emotedelay2, emotedelay3 \
             FROM vanilla.broadcast_text WHERE id = ANY($1)",
            &wanted,
        )
        .fetch_all(pool)
        .await
        .context("reading broadcast_text for npc_text")?;
        let by_id: std::collections::HashMap<i32, _> =
            texts.into_iter().map(|t| (t.id, t)).collect();
        // The session's translations for exactly these rows. Skipped entirely for the default
        // locale, which has no override columns by construction — `broadcast_text_locale` holds only
        // non-default languages, and `content_default`/`Text` is what enUS reads.
        //
        // Note the locale is matched by *name*: `broadcast_text_locale` also ships `esMX`, `ptBR`
        // and `ruRU` rows, and none of those is a 1.12 locale, so no session can ever name one and
        // they are never selected. upstream drops them at load for the same reason
        // (`GetLocaleByName` maps an unknown name to the default, whose storage index is -1).
        let overrides = broadcast_text_locales(pool, &wanted, locale).await?;
        let pages = pairs.map(|(prob, bid)| {
            // An unresolved option is an empty page that still carries its probability.
            // upstream: the `else` arm that blanks Text/Language/Emotes.
            let Some(bt) = by_id.get(&bid) else {
                return wire::server::gossip::NpcTextBlock {
                    probability: prob,
                    text0: String::new(),
                    text1: String::new(),
                    language: 0,
                    emotes: [(0, 0); 3],
                };
            };
            // upstream: `BroadcastText::GetText(loc_idx, gender)` — the localised string when the
            // row has a non-empty one for this locale, and the default column otherwise.
            let (loc_male, loc_female) = overrides
                .get(&bid)
                .cloned()
                .unwrap_or((String::new(), String::new()));
            let male = if loc_male.is_empty() {
                bt.text.clone().unwrap_or_default()
            } else {
                loc_male
            };
            let female = if loc_female.is_empty() {
                bt.text1.clone().unwrap_or_default()
            } else {
                loc_female
            };
            // Mutual empty-text fallback, as in the response loop.
            let (first, second) = match (male.is_empty(), female.is_empty()) {
                (true, _) => (female.clone(), female),
                (_, true) => (male.clone(), male),
                _ => (male, female),
            };
            wire::server::gossip::NpcTextBlock {
                probability: prob,
                text0: first,
                text1: second,
                language: u32::try_from(bt.languageid).unwrap_or(0),
                emotes: [
                    (bt.emotedelay1.unsigned_abs(), bt.emoteid1.unsigned_abs()),
                    (bt.emotedelay2.unsigned_abs(), bt.emoteid2.unsigned_abs()),
                    (bt.emotedelay3.unsigned_abs(), bt.emoteid3.unsigned_abs()),
                ],
            }
        });
        return Ok(wire::server::gossip::npc_text_update(text_id, &pages));
    }

    let row = sqlx::query!(
        "SELECT text0_0, text0_1, lang0, prob0, em0_0, em0_1, em0_2, em0_3, em0_4, em0_5, \
                text1_0, text1_1, lang1, prob1, em1_0, em1_1, em1_2, em1_3, em1_4, em1_5, \
                text2_0, text2_1, lang2, prob2, em2_0, em2_1, em2_2, em2_3, em2_4, em2_5, \
                text3_0, text3_1, lang3, prob3, em3_0, em3_1, em3_2, em3_3, em3_4, em3_5, \
                text4_0, text4_1, lang4, prob4, em4_0, em4_1, em4_2, em4_3, em4_4, em4_5, \
                text5_0, text5_1, lang5, prob5, em5_0, em5_1, em5_2, em5_3, em5_4, em5_5, \
                text6_0, text6_1, lang6, prob6, em6_0, em6_1, em6_2, em6_3, em6_4, em6_5, \
                text7_0, text7_1, lang7, prob7, em7_0, em7_1, em7_2, em7_3, em7_4, em7_5 \
         FROM vanilla.npc_text WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried npc text")?;

    let Some(row) = row else {
        let page = || wire::server::gossip::NpcTextBlock {
            probability: 0.0,
            text0: "Greetings $N".to_owned(),
            text1: "Greetings $N".to_owned(),
            language: 0,
            emotes: [(0, 0); 3],
        };
        return Ok(wire::server::gossip::npc_text_update(
            text_id,
            &std::array::from_fn(|_| page()),
        ));
    };

    // The eight pages' male/female texts for this session, in page order — upstream's
    // `GetNpcTextLocaleStringsAll(textID, loc_idx, &Text_0, &Text_1)`, which fills *both* arrays for
    // all eight options in one call. It is applied only on this branch: the `broadcast_text` branch
    // above sets `locales = false` and localises through `BroadcastText::GetText` instead, exactly
    // as upstream does.
    // upstream: classic/src/game/Entities/QueryHandler.cpp:342 (`if (locales)`)
    let npc_text_fields: [String; 16] = std::array::from_fn(|slot| {
        // Column order is text0_0, text0_1, text1_0, text1_1, … matching the page/gender pairs below.
        format!("text{}_{}", slot / 2, slot % 2)
    });
    let npc_text_columns: Vec<&str> = npc_text_fields.iter().map(String::as_str).collect();
    let translations = locale_strings(
        pool,
        "locales_npc_text",
        "entry",
        id,
        locale,
        &npc_text_columns,
    )
    .await?;

    // The two texts fall back to each other when one is empty. upstream: the response loop.
    let mut slot = 0_usize;
    let mut page = |text_0: Option<String>,
                    text_1: Option<String>,
                    lang: i16,
                    prob: f32,
                    emotes: [(i32, i32); 3]| {
        let text_0 = localized(&translations, slot, text_0.unwrap_or_default());
        let text_1 = localized(&translations, slot + 1, text_1.unwrap_or_default());
        slot += 2;
        let (first, second) = match (text_0.is_empty(), text_1.is_empty()) {
            (true, _) => (text_1.clone(), text_1),
            (_, true) => (text_0.clone(), text_0),
            _ => (text_0, text_1),
        };
        wire::server::gossip::NpcTextBlock {
            probability: prob,
            text0: first,
            text1: second,
            language: u32::try_from(lang).unwrap_or(0),
            emotes: emotes.map(|(delay, emote)| (delay.unsigned_abs(), emote.unsigned_abs())),
        }
    };
    Ok(wire::server::gossip::npc_text_update(
        text_id,
        &[
            page(
                row.text0_0,
                row.text0_1,
                row.lang0,
                row.prob0,
                [
                    (row.em0_0, row.em0_1),
                    (row.em0_2, row.em0_3),
                    (row.em0_4, row.em0_5),
                ],
            ),
            page(
                row.text1_0,
                row.text1_1,
                row.lang1,
                row.prob1,
                [
                    (row.em1_0, row.em1_1),
                    (row.em1_2, row.em1_3),
                    (row.em1_4, row.em1_5),
                ],
            ),
            page(
                row.text2_0,
                row.text2_1,
                row.lang2,
                row.prob2,
                [
                    (row.em2_0, row.em2_1),
                    (row.em2_2, row.em2_3),
                    (row.em2_4, row.em2_5),
                ],
            ),
            page(
                row.text3_0,
                row.text3_1,
                row.lang3,
                row.prob3,
                [
                    (row.em3_0, row.em3_1),
                    (row.em3_2, row.em3_3),
                    (row.em3_4, row.em3_5),
                ],
            ),
            page(
                row.text4_0,
                row.text4_1,
                row.lang4,
                row.prob4,
                [
                    (row.em4_0, row.em4_1),
                    (row.em4_2, row.em4_3),
                    (row.em4_4, row.em4_5),
                ],
            ),
            page(
                row.text5_0,
                row.text5_1,
                row.lang5,
                row.prob5,
                [
                    (row.em5_0, row.em5_1),
                    (row.em5_2, row.em5_3),
                    (row.em5_4, row.em5_5),
                ],
            ),
            page(
                row.text6_0,
                row.text6_1,
                row.lang6,
                row.prob6,
                [
                    (row.em6_0, row.em6_1),
                    (row.em6_2, row.em6_3),
                    (row.em6_4, row.em6_5),
                ],
            ),
            page(
                row.text7_0,
                row.text7_1,
                row.lang7,
                row.prob7,
                [
                    (row.em7_0, row.em7_1),
                    (row.em7_2, row.em7_3),
                    (row.em7_4, row.em7_5),
                ],
            ),
        ],
    ))
}

/// Builds the `SMSG_GAMEOBJECT_QUERY_RESPONSE` packet for `CMSG_GAMEOBJECT_QUERY`.
///
/// The layout is [`wire::server::gameobject::gameobject_query_response`]; what happens here is the
/// template read, the locale resolution, and the narrowing of the DB's signed columns.
///
/// The icon name goes out EMPTY: `GameObjectInfo::IconName` has no column in classic-db, so there
/// is nothing to send. A gameobject that would show a custom cursor verb ("Attack") shows the
/// default instead — a data gap, not a layout one.
///
/// # Errors
/// Returns the database error if the template read fails.
pub async fn gameobject_response(
    pool: &PgPool,
    entry: u32,
    locale: Locale,
) -> Result<(wire::ServerOpcode, Vec<u8>)> {
    let entry_id = i32::try_from(entry).context("queried gameobject entry out of range")?;
    let row = sqlx::query!(
        "SELECT type AS go_type, displayid, name, \
                data0, data1, data2, data3, data4, data5, data6, data7, data8, data9, data10, \
                data11, data12, data13, data14, data15, data16, data17, data18, data19, data20, \
                data21, data22, data23 \
         FROM vanilla.gameobject_template WHERE entry = $1",
        entry_id,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried gameobject template")?;

    let Some(row) = row else {
        return Ok(wire::server::gameobject::gameobject_query_unknown(entry));
    };
    let data: [i64; 24] = [
        row.data0,
        i64::from(row.data1),
        row.data2,
        row.data3,
        row.data4,
        row.data5,
        i64::from(row.data6),
        row.data7,
        row.data8,
        row.data9,
        row.data10,
        row.data11,
        row.data12,
        row.data13,
        row.data14,
        row.data15,
        row.data16,
        row.data17,
        row.data18,
        row.data19,
        row.data20,
        row.data21,
        row.data22,
        row.data23,
    ];
    let translations = locale_strings(
        pool,
        "locales_gameobject",
        "entry",
        entry_id,
        locale,
        &["name"],
    )
    .await?;
    let name = localized(&translations, 0, row.name.trim_end().to_owned());
    let mut words = [0_u32; wire::server::gameobject::GAMEOBJECT_DATA_WORDS];
    for (slot, value) in words.iter_mut().zip(data) {
        *slot = u32::try_from(value.unsigned_abs().min(u64::from(u32::MAX))).unwrap_or(u32::MAX);
    }
    Ok(wire::server::gameobject::gameobject_query_response(
        entry,
        u32::try_from(row.go_type).unwrap_or(0),
        u32::try_from(row.displayid).unwrap_or(0),
        &name,
        "", // IconName has no classic-db column; see this function's doc
        &words,
    ))
}

/// Builds the `SMSG_PAGE_TEXT_QUERY_RESPONSE` packets for `CMSG_PAGE_TEXT_QUERY`: one per page,
/// walking the `next_page` chain so a book/scroll/letter renders its whole body. Each body is
/// `u32 pageID`, `CString text`, `u32 next_page`. A missing page sends the "Item page missing."
/// placeholder with `next = 0` and ends the chain. A self-referential/cyclic chain is bounded.
///
/// upstream: `WorldSession::HandlePageTextQueryOpcode` (the `while (pageID)` loop).
///
///
/// # Errors
/// Returns the database error if a page read fails.
pub async fn page_text_responses(
    pool: &PgPool,
    page_id: u32,
    locale: Locale,
) -> Result<Vec<(wire::ServerOpcode, Vec<u8>)>> {
    /// A safety bound on the page chain length against malformed `next_page` cycles.
    const MAX_PAGES: usize = 100;
    let mut bodies = Vec::new();
    let mut page = page_id;
    while page != 0 && bodies.len() < MAX_PAGES {
        let entry = i32::try_from(page).context("queried page id out of range")?;
        let row = sqlx::query!(
            "SELECT text, next_page FROM vanilla.page_text WHERE entry = $1",
            entry,
        )
        .fetch_optional(pool)
        .await
        .context("reading queried page text")?;
        match row {
            None => {
                // A page the database does not hold is still ANSWERED, with the reference's own
                // literal and a zero successor. upstream: QueryHandler.cpp:391-393.
                bodies.push(wire::server::name_query::page_text_query_response(
                    page,
                    wire::server::name_query::PAGE_MISSING_TEXT,
                    0,
                ));
                break;
            }
            Some(row) => {
                let next = u32::try_from(row.next_page).unwrap_or(0);
                let translations =
                    locale_strings(pool, "locales_page_text", "entry", entry, locale, &["text"])
                        .await?;
                let text = localized(&translations, 0, row.text);
                bodies.push(wire::server::name_query::page_text_query_response(
                    page, &text, next,
                ));
                page = next;
            }
        }
    }
    Ok(bodies)
}

/// Builds the `SMSG_ITEM_NAME_QUERY_RESPONSE` packet (`u32 item`, `CString name`, `u32 inventoryType`)
/// for `CMSG_ITEM_NAME_QUERY` — the name lookup a client uses when it lacks an item's cached name
/// (mail attachments, auction rows). An unknown item gets no reply. upstream:
/// `WorldSession::HandleItemNameQueryOpcode`.
///
/// # Errors
/// Returns the database error if the lookup fails.
pub async fn item_name_response(
    pool: &PgPool,
    item: u32,
    locale: Locale,
) -> Result<Option<(wire::ServerOpcode, Vec<u8>)>> {
    let entry = i32::try_from(item).context("queried item entry out of range")?;
    let row = sqlx::query!(
        "SELECT name, inventorytype FROM vanilla.item_template WHERE entry = $1",
        entry,
    )
    .fetch_optional(pool)
    .await
    .context("reading queried item name")?;
    let Some(row) = row else {
        return Ok(None);
    };
    let translations =
        locale_strings(pool, "locales_item", "entry", entry, locale, &["name"]).await?;
    let name = localized(&translations, 0, row.name.trim_end().to_owned());
    Ok(Some(wire::server::name_query::item_name_query_response(
        item,
        &name,
        nonneg(row.inventorytype),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fields `creature_response`'s tests below check, parsed straight off the raw
    /// `SMSG_CREATURE_QUERY_RESPONSE` body (entry, name, 3 empty bytes, subname, then the
    /// fixed-width tail this helper does not need).
    struct ParsedCreatureQueryResponse {
        entry: u32,
        name1: String,
        sub_name: String,
        display_id: u32,
    }

    impl ParsedCreatureQueryResponse {
        fn parse(body: &[u8]) -> Self {
            let mut cursor = body;
            let entry = wire::primitives::read_u32_le(&mut cursor).expect("entry");
            let name1 = wire::primitives::read_cstring(&mut cursor).expect("name1");
            let mut pad = [0u8; 3];
            std::io::Read::read_exact(&mut cursor, &mut pad).expect("name2..4 padding");
            let sub_name = wire::primitives::read_cstring(&mut cursor).expect("sub_name");
            let _type_flags = wire::primitives::read_u32_le(&mut cursor).expect("type_flags");
            let _creature_type = wire::primitives::read_u32_le(&mut cursor).expect("creature_type");
            let _family = wire::primitives::read_u32_le(&mut cursor).expect("family");
            let _rank = wire::primitives::read_u32_le(&mut cursor).expect("rank");
            let _unknown0 = wire::primitives::read_u32_le(&mut cursor).expect("unknown0");
            let _spell_data_id = wire::primitives::read_u32_le(&mut cursor).expect("spell_data_id");
            let display_id = wire::primitives::read_u32_le(&mut cursor).expect("display_id");
            Self {
                entry,
                name1,
                sub_name,
                display_id,
            }
        }
    }

    /// A non-empty translation wins; an absent, blank, or short row leaves the base string.
    ///
    /// This is the rule every `locales_*` read in this file goes through, and the one place a
    /// locale layer silently dies: `localized` ignoring its `translations` argument would serve
    /// enUS to every session while every query still looked correct.
    ///
    /// Mutation: making `localized` return `base` unconditionally fails this and only this test.
    ///
    /// upstream: the `!vec[loc_idx].empty()` guard in the `ObjectMgr::Get*LocaleStrings` family.
    #[test]
    fn a_translation_wins_only_when_it_is_non_empty() {
        let translations = ["Fleischfresser".to_owned(), String::new()];

        // A row with a translation for this field: the translation is served.
        assert_eq!(
            localized(&translations, 0, "Flesh Eater".to_owned()),
            "Fleischfresser"
        );
        // A blank column (the overwhelmingly common case): the base column still answers, rather
        // than the client being sent an empty name.
        assert_eq!(
            localized(&translations, 1, "Flesh Eater".to_owned()),
            "Flesh Eater"
        );
        // No row at all for this entry — index past the end.
        assert_eq!(
            localized(&translations, 7, "Flesh Eater".to_owned()),
            "Flesh Eater"
        );
        assert_eq!(localized(&[], 0, "Flesh Eater".to_owned()), "Flesh Eater");
    }

    /// Every reader's own `locale_strings` call site names columns that exist — checked by driving
    /// the real response functions at a **non-default** locale, which is the only way the SQL is
    /// built at all (an enUS session short-circuits before it queries).
    ///
    /// This exists because the sibling column test transcribes its own list and therefore cannot
    /// see a typo in a reader: that mutation was measured surviving the entire suite. This one
    /// fails on it, because a bad column name is a database error at the call site.
    ///
    /// Mutation: renaming any field in any `locale_strings` call site in this file fails this test.
    ///
    /// upstream: the `GetSessionDbLocaleIndex()` consumers in QueryHandler.cpp / ItemHandler.cpp
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_reader_selects_columns_that_exist() -> Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // A locale with no rows behind it still builds and executes every SELECT, which is the
        // whole point: the statement has to be valid before a row could ever be found.
        let locale = Locale::DeDe;
        // Ids that really exist, because a reader that finds no base row returns before it builds
        // the locale SELECT — and then this test would prove nothing. Verified against the live
        // content DB: page_text starts at 15, quest_template at 2, gameobject_template at 4.
        creature_response(&pool, 3, locale).await?;
        item_response(&pool, 25, locale).await?;
        item_name_response(&pool, 25, locale).await?;
        quest_response(&pool, 2, locale, 1.0).await?;
        gameobject_response(&pool, 4, locale).await?;
        let pages = page_text_responses(&pool, 15, locale).await?;
        assert!(
            !pages.is_empty(),
            "page 15 must exist or this proves nothing"
        );
        npc_text_response(&pool, 1, locale).await?;
        Ok(())
    }

    /// A cursor over a query-response body that reads upstream's `data << …` write order, so a test
    /// can check where a field LANDS rather than what the typed struct was handed.
    struct Reader<'a> {
        body: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        /// Reads the next `uint32`. `what` names the field in the failure.
        fn u32(&mut self, what: &str) -> Result<u32> {
            let end = self.at + 4;
            let bytes: [u8; 4] = self
                .body
                .get(self.at..end)
                .and_then(|slice| slice.try_into().ok())
                .with_context(|| format!("body ends inside {what} at {}", self.at))?;
            self.at = end;
            Ok(u32::from_le_bytes(bytes))
        }

        /// Steps over `count` consecutive `uint32`s whose values this test does not assert on.
        fn skip(&mut self, count: usize, what: &str) -> Result<()> {
            for _ in 0..count {
                self.u32(what)?;
            }
            Ok(())
        }

        /// Reads the next NUL-terminated string and steps past its terminator.
        fn cstring(&mut self, what: &str) -> Result<String> {
            let rest = self
                .body
                .get(self.at..)
                .with_context(|| format!("body ends before {what}"))?;
            let len = rest
                .iter()
                .position(|&byte| byte == 0)
                .with_context(|| format!("{what} is not NUL-terminated"))?;
            let text = rest
                .get(..len)
                .map(String::from_utf8_lossy)
                .unwrap_or_default()
                .into_owned();
            self.at += len + 1;
            Ok(text)
        }
    }

    /// Walks a real `SMSG_ITEM_QUERY_SINGLE_RESPONSE` body field by field, in upstream's own write
    /// order, and checks that the tail lands where the 1.12 client reads it.
    ///
    /// Everything after `description` is a run of bare `uint32`s with no length prefix and no
    /// discriminator, so a single field encoded at the wrong WIDTH — not the wrong value — shifts
    /// the whole tail and is invisible to any test that only inspects the typed struct. The typed
    /// dependency already gets `class_and_sub_class` wrong badly enough that `serialize_item_response`
    /// patches those eight bytes back by hand, which is the standing reason to distrust the rest.
    ///
    /// `PageText` is the field this was written for (support #111: a readable quest item that does
    /// nothing on right-click). The client decides an item is readable from this `uint32` alone; if
    /// it reads 0 the item is inert and no `CMSG_READ_ITEM` is ever sent, so a server-side read
    /// handler cannot be exercised at all. Verdant Sigil (9580) is the ticket's item: `PageText`
    /// 2459, `PageMaterial` 1 (parchment), `LanguageID` 0, class 12 (quest) / subclass 0.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleItemQuerySingleOpcode`
    /// (:311-411, the `data << pProto->…` run)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_item_query_tail_lands_where_the_client_reads_it() -> Result<()> {
        /// Verdant Sigil — a readable quest item.
        const VERDANT_SIGIL: u32 = 9580;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let body = item_response(&pool, VERDANT_SIGIL, Locale::EnUs).await?;

        let mut read = Reader { body: &body, at: 0 };
        assert_eq!(read.u32("entry")?, VERDANT_SIGIL);
        assert_eq!(read.u32("class")?, 12, "class: quest item");
        assert_eq!(read.u32("subclass")?, 0);
        assert_eq!(read.cstring("name1")?, "Verdant Sigil");
        for name in ["name2", "name3", "name4"] {
            assert_eq!(read.cstring(name)?, "", "{name} is always empty in 1.12");
        }
        // DisplayInfoID, Quality, Flags, BuyPrice, SellPrice, InventoryType, AllowableClass,
        // AllowableRace, ItemLevel, RequiredLevel, RequiredSkill, RequiredSkillRank, RequiredSpell,
        // RequiredHonorRank, RequiredCityRank, RequiredReputationFaction, RequiredReputationRank,
        // MaxCount, Stackable, ContainerSlots.
        read.skip(20, "the header run")?;
        // 10 × (ItemStatType, ItemStatValue), then 5 × (DamageMin, DamageMax, DamageType).
        read.skip(20, "item stats")?;
        read.skip(15, "damage types")?;
        // Armor + the six resistances, then Delay, AmmoType, RangedModRange.
        read.skip(7, "armor and resistances")?;
        read.skip(3, "delay/ammo/ranged-mod-range")?;
        // 5 × (SpellId, SpellTrigger, SpellCharges, SpellCooldown, SpellCategory,
        // SpellCategoryCooldown).
        read.skip(30, "item spells")?;
        read.skip(1, "bonding")?;
        read.cstring("description")?;

        // The tail the client reads for readability. A width error anywhere above lands here.
        assert_eq!(
            read.u32("page_text")?,
            2459,
            "PageText must survive the encoder — a 0 here is an item the client will not let you read"
        );
        assert_eq!(read.u32("language")?, 0, "LanguageID");
        assert_eq!(read.u32("page_material")?, 1, "PageMaterial: parchment");
        assert_eq!(read.u32("start_quest")?, 0, "StartQuest");
        assert_eq!(read.u32("lock_id")?, 0, "LockID");
        read.skip(1, "material")?;
        assert_eq!(read.u32("sheath")?, 0, "Sheath");
        // RandomProperty, Block, ItemSet, MaxDurability, Area.
        read.skip(5, "random property .. area")?;
        assert_eq!(read.u32("map")?, 0, "Map");
        assert_eq!(read.u32("bag_family")?, 0, "BagFamily");
        assert_eq!(
            read.at,
            body.len(),
            "the walk must consume the body exactly — a leftover tail is a width error"
        );
        Ok(())
    }

    /// The default locale never queries a `locales_*` table, and never can: those tables carry no
    /// `enUS` column, so a lookup could only ever return blanks.
    ///
    /// Mutation: removing the `locale == DEFAULT_LOCALE` short-circuit from `locale_strings` makes
    /// it build `SELECT name_loc0, subname_loc0 …`, a column that does not exist — this test then
    /// fails on the database error instead of returning blanks. It needs no rows in the table, so
    /// it runs against the dev Postgres regardless of whether any translation has ever been
    /// imported. Measured: that mutation fails **five** tests, not one — every DB-backed test in
    /// this module that serves an enUS session goes through the short-circuit.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_default_locale_short_circuits_every_locales_lookup() -> Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act
        let default = locale_strings(
            &pool,
            "locales_creature",
            "entry",
            3,
            Locale::EnUs,
            &["name", "subname"],
        )
        .await?;
        // …while a real locale does issue the query, and finds no row for this entry.
        let german = locale_strings(
            &pool,
            "locales_creature",
            "entry",
            3,
            Locale::DeDe,
            &["name", "subname"],
        )
        .await?;

        // Assert: both shapes are one string per requested field, so `localized` indexes safely.
        assert_eq!(default, vec![String::new(), String::new()]);
        assert_eq!(german, vec![String::new(), String::new()]);
        Ok(())
    }

    /// Every `locales_*` table this file reads really has the `{field}_loc1..6` columns the readers
    /// name, for every field they ask for. A typo'd column name is invisible until a non-enUS
    /// client connects — which, with the tables empty, might be never.
    ///
    /// **What this does NOT cover.** The table/field list below is a second transcription, not a
    /// reading of the call sites — so a typo in a *reader* (say `"subname"` → `"sub_name"` inside
    /// `creature_response`) leaves this test green. Measured: that mutation survives the whole
    /// suite here. [`every_reader_selects_columns_that_exist`] is the test that covers the call
    /// sites, by driving the real response functions at a non-default locale; this one covers the
    /// column space more broadly (all six locales, every field) than any reader exercises.
    ///
    /// [`every_reader_selects_columns_that_exist`]: self::tests::every_reader_selects_columns_that_exist
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_locales_column_this_file_reads_exists() -> Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Every (table, key column, fields) triple used by a reader in this file.
        let readers: [(&str, &str, &[&str]); 6] = [
            ("locales_creature", "entry", &["name", "subname"]),
            ("locales_item", "entry", &["name", "description"]),
            ("locales_gameobject", "entry", &["name"]),
            ("locales_page_text", "entry", &["text"]),
            (
                "locales_quest",
                "entry",
                &[
                    "title",
                    "objectives",
                    "details",
                    "endtext",
                    "objectivetext1",
                    "objectivetext2",
                    "objectivetext3",
                    "objectivetext4",
                ],
            ),
            (
                "locales_npc_text",
                "entry",
                &[
                    "text0_0", "text0_1", "text1_0", "text1_1", "text2_0", "text2_1", "text3_0",
                    "text3_1", "text4_0", "text4_1", "text5_0", "text5_1", "text6_0", "text6_1",
                    "text7_0", "text7_1",
                ],
            ),
        ];

        for (table, key, fields) in readers {
            // Every locale 1.12 has, so a column that exists for loc1 but not loc6 is caught too.
            for locale in world_core::locales::ALL_LOCALES {
                let got = locale_strings(&pool, table, key, 1, locale, fields).await?;
                assert_eq!(
                    got.len(),
                    fields.len(),
                    "{table} at {locale} returned the wrong field count"
                );
            }
        }
        Ok(())
    }

    /// `creature_response` resolves a known template's name. Run with the dev Postgres:
    /// `cargo nextest run -p vanilla-world --run-ignored all`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn resolves_a_known_creature_name() -> Result<()> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: entry 3 is "Flesh Eater" in the imported content.
        let (_, body) = creature_response(&pool, 3, Locale::EnUs).await?;

        // Assert
        let found = ParsedCreatureQueryResponse::parse(&body);
        assert_eq!(found.entry, 3);
        assert_eq!(found.name1, "Flesh Eater");
        Ok(())
    }

    /// `creature_response` resolves a template a plugin registered, not just vanilla content. This
    /// is the packet that decides whether a spawned NPC exists for the player at all: answering
    /// `found: None` leaves the unit with no name, no subname and no model, which is exactly how
    /// every plugin NPC presented before `creature_response` moved onto the union view. Run with the
    /// dev Postgres: `cargo nextest run -p vanilla-world --run-ignored all`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with the vanilla + plugins schemas (docker-compose)"]
    async fn resolves_a_plugin_registered_creature() -> Result<()> {
        // Arrange: a template in the dedicated `plugins` schema, entry in the host-reserved range
        // (`plugins.id_cursor` seeds `creature_entry` at 8,000,000).
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let entry = 8_000_099_i32;
        let cleanup = "DELETE FROM plugins.creature_template WHERE entry = 8000099";
        sqlx::query(cleanup).execute(&pool).await?;
        sqlx::query(
            "INSERT INTO plugins.creature_template
                 (entry, name, subname, minlevel, maxlevel, unitclass, displayid1,
                  displayidprobability1)
             VALUES ($1, 'Plugin Query NPC', 'Bringer of Boosts', 63, 63, 1, 10008, 100)",
        )
        .bind(entry)
        .execute(&pool)
        .await?;

        // Act: the client's name/model query. Vanilla has no such row; the union view supplies it.
        let (_, body) = creature_response(&pool, 8_000_099, Locale::EnUs).await?;

        // Assert
        let found = ParsedCreatureQueryResponse::parse(&body);
        assert_eq!(found.entry, 8_000_099);
        assert_eq!(found.name1, "Plugin Query NPC");
        assert_eq!(found.sub_name, "Bringer of Boosts");
        assert_eq!(found.display_id, 10008);

        // Cleanup
        sqlx::query(cleanup).execute(&pool).await?;
        Ok(())
    }

    /// `item_response` resolves the Human Warrior starting sword with its display id (what the client
    /// needs to render worn gear).
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn resolves_a_known_item_template() -> Result<()> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: entry 25 is "Worn Shortsword" (one-handed sword, display 1542).
        let body = item_response(&pool, 25, Locale::EnUs).await?;

        // Assert: the body leads with the entry id (no high bit) then the class/subclass u64.
        // One-handed sword = class 2, subclass 7 → (subclass << 32) | class.
        let mut prefix = 25_u32.to_le_bytes().to_vec();
        prefix.extend_from_slice(&0x0000_0007_0000_0002_u64.to_le_bytes());
        assert!(body.starts_with(&prefix), "id + class/subclass prefix");
        assert!(
            body.windows(b"Worn Shortsword".len())
                .any(|w| w == b"Worn Shortsword"),
            "the item name is in the body"
        );
        Ok(())
    }

    /// An unknown entry replies with the high bit set and no body (upstream behaviour).
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn an_unknown_item_sets_the_high_bit() -> Result<()> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act
        let body = item_response(&pool, 0xF_423F, Locale::EnUs).await?; // 999999, no such entry

        // Assert: just the entry id with the high bit set, no body.
        assert_eq!(body, 0x800F_423F_u32.to_le_bytes(), "high-bit id, no body");
        Ok(())
    }

    /// Golden wire test for the item-query spell block, decoded straight back off the bytes we
    /// would put on the socket. Entry 997 "Fire Sword of Crippling" exercises two of the
    /// reference's three branches in one packet: slot 1 stores `-1` for both cooldowns and so must
    /// carry spell 89's own 30 s `RecoveryTime`, and slot 2 is empty and so must be blanked to
    /// `0/0/0/-1/0/-1` rather than echoing its stored zeroes.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_item_query_spell_block_carries_the_spell_templates_cooldowns() -> Result<()> {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: walk the body in the reference's own write order. It used to be framed and handed
        // to the dependency's parser, which made the dependency the oracle for a packet this port
        // writes itself — and which could not have read a trigger value its enum lacks at all.
        let body = item_response(&pool, 997, Locale::EnUs).await?;
        let mut read = Reader { body: &body, at: 0 };
        assert_eq!(read.u32("entry")?, 997);
        read.skip(2, "class and subclass")?;
        read.cstring("name1")?;
        for name in ["name2", "name3", "name4"] {
            read.cstring(name)?;
        }
        read.skip(20, "the header run")?;
        read.skip(20, "item stats")?;
        read.skip(15, "damage types")?;
        read.skip(7, "armor and resistances")?;
        read.skip(3, "delay/ammo/ranged-mod-range")?;

        // Assert: slot 1 stores -1 for both cooldowns and so carries spell 89's own 30 s
        // RecoveryTime; slot 2 is empty and so must be blanked to 0/0/0/-1/0/-1 rather than
        // echoing its stored zeroes.
        assert_eq!(read.u32("slot 1 spell")?, 89);
        assert_eq!(
            read.u32("slot 1 trigger")?,
            2,
            "ITEM_SPELLTRIGGER_CHANCE_ON_HIT"
        );
        read.skip(1, "slot 1 charges")?;
        assert_eq!(
            read.u32("slot 1 cooldown")?,
            30_000,
            "spell 89's RecoveryTime"
        );
        assert_eq!(read.u32("slot 1 category")?, 0);
        assert_eq!(read.u32("slot 1 category cooldown")?, 0);

        assert_eq!(read.u32("slot 2 spell")?, 0);
        assert_eq!(read.u32("slot 2 trigger")?, 0);
        assert_eq!(read.u32("slot 2 charges")?, 0);
        assert_eq!(
            read.u32("slot 2 cooldown")?,
            u32::MAX,
            "an unresolved slot writes -1, not 0",
        );
        assert_eq!(read.u32("slot 2 category")?, 0);
        assert_eq!(read.u32("slot 2 category cooldown")?, u32::MAX);
        Ok(())
    }

    /// Golden bytes for a normal `SMSG_NAME_QUERY_RESPONSE`: guid, name, empty realm, then
    /// race/gender/class as three `uint32`s in that order. (No DB needed.)
    #[test]
    fn the_name_query_body_matches_the_reference_layout() {
        // Arrange / Act: a Night Elf (4) female (1) Druid (11) called "Faeryn", guid 7.
        let (_, body) = name_query_packet(ObjectGuid::from_raw(7), "Faeryn", 4, 11, 1);

        // Assert: byte-for-byte against `SendNameQueryResponse`'s write order.
        let mut expected = Vec::new();
        expected.extend_from_slice(&7u64.to_le_bytes());
        expected.extend_from_slice(b"Faeryn\0");
        expected.push(0); // realm name: empty
        expected.extend_from_slice(&4u32.to_le_bytes()); // race
        expected.extend_from_slice(&1u32.to_le_bytes()); // gender
        expected.extend_from_slice(&11u32.to_le_bytes()); // class
        assert_eq!(body, expected);
    }

    /// A stored row with a blank name still gets an answer, carrying the reference's placeholder
    /// name and — the point of the raw lane — race/gender/class `0`. (No DB needed.)
    #[test]
    fn a_blank_character_name_answers_with_the_non_existing_placeholder() {
        // Arrange: the DB callback only bails when the row itself is missing.
        let guid = ObjectGuid::from_raw(7);

        // Act: a Human (1) Warrior (1) male (0) whose stored name is empty.
        let (_, body) = name_query_packet(guid, "", 1, 1, 0);

        // Assert: the placeholder name, then 0/0/0 — `if (!response.name.empty())` never runs, so
        // `CharacterNameQueryResponse`'s member defaults go out.
        let mut expected = Vec::new();
        expected.extend_from_slice(&7u64.to_le_bytes());
        expected.extend_from_slice(b"<non-existing character>\0");
        expected.push(0);
        expected.extend_from_slice(&[0u8; 12]);
        assert_eq!(body, expected);
    }

    /// A row whose race/class/gender do not fit the wire enums is answered with the stored bytes,
    /// exactly as the reference's `uint32` fields forward them. (No DB needed.)
    #[test]
    fn a_corrupt_character_row_still_gets_an_answer() {
        // Arrange / Act: class 99 is not a vanilla class.
        let (_, body) = name_query_packet(ObjectGuid::from_raw(9), "Nameless", 1, 99, 0);

        // Assert: the name survives (the client's "…" placeholder never resolves if we stay
        // silent), and the out-of-range class rides the wire untouched.
        assert_eq!(body.get(..8), Some(&9u64.to_le_bytes()[..]));
        assert_eq!(body.get(8..17), Some(&b"Nameless\0"[..]));
        assert_eq!(
            body.get(18..),
            Some(&[1, 0, 0, 0, 0, 0, 0, 0, 99, 0, 0, 0][..])
        );
    }

    /// The three branches of the reference's item-spell loop. (No DB needed.)
    #[test]
    fn item_spell_slots_follow_the_reference_cooldown_branches() {
        let recovery = SpellRecovery {
            recovery_time: 4000,
            category: 11,
            category_recovery_time: 3000,
        };

        // (a) the item template sets a cooldown → its own values win.
        let db_driven = item_spell_record((17, 0, -1, 1_800_000, 29, 60_000), Some(recovery));
        assert_eq!(db_driven.spell, 17);
        assert_eq!(db_driven.cooldown, 1_800_000);
        assert_eq!(db_driven.category, 29);
        assert_eq!(db_driven.category_cooldown, 60_000);

        // (b) both stored cooldowns unset → the spell's own recovery fields are sent.
        let spell_driven = item_spell_record((17, 0, -1, -1, 0, -1), Some(recovery));
        assert_eq!(spell_driven.spell, 17);
        assert_eq!(spell_driven.cooldown, 4000);
        assert_eq!(spell_driven.category, 11);
        assert_eq!(spell_driven.category_cooldown, 3000);

        // (c) the spell does not resolve (an unused slot's id 0 included) → the record is blanked.
        let blanked = item_spell_record((0, 2, 5, 0, 7, 0), None);
        assert_eq!(blanked.spell, 0);
        assert_eq!(blanked.trigger, 0);
        assert_eq!(blanked.charges, 0);
        assert_eq!(blanked.cooldown, -1);
        assert_eq!(blanked.category, 0);
        assert_eq!(blanked.category_cooldown, -1);
    }

    /// `SOULSTONE` (4) and `ON_NO_DELAY_USE` (5) are REAL 1.12 triggers with no variant in the
    /// dependency's three-value `SpellTriggerType`, so `try_from(...).unwrap_or(OnUse)` used to turn
    /// a soulstone into a plain on-use item on the wire. The reference forwards the stored `uint32`
    /// untouched for everything below `MAX_ITEM_SPELLTRIGGER` and only rewrites at or above it —
    /// where it blanks the SPELL as well, so the slot goes inert rather than firing under the wrong
    /// trigger. Both halves are pinned here; the current content DB tops out at trigger 2, so
    /// nothing but this test would notice a regression. (No DB needed.)
    ///
    /// upstream: classic/src/game/Entities/ItemPrototype.h:37 `ItemSpelltriggerType`;
    /// classic/src/game/Globals/ObjectMgr.cpp:2724 `ObjectMgr::LoadItemPrototypes`
    #[test]
    fn item_spell_triggers_survive_the_typed_crates_missing_variants() {
        let recovery = SpellRecovery {
            recovery_time: 4000,
            category: 11,
            category_recovery_time: 3000,
        };

        for trigger in 0..MAX_ITEM_SPELLTRIGGER {
            let stored = i16::try_from(trigger).expect("a trigger fits an i16");
            let record = item_spell_record((17, stored, 0, -1, 0, -1), Some(recovery));
            assert_eq!(
                record.trigger, trigger,
                "trigger {trigger} reaches the wire verbatim"
            );
            assert_eq!(record.spell, 17, "a valid trigger keeps its spell");
        }

        // At MAX_ITEM_SPELLTRIGGER and above the reference calls it bad data and zeroes BOTH.
        let record = item_spell_record((17, 6, 0, -1, 0, -1), Some(recovery));
        assert_eq!(
            record.trigger, 0,
            "an out-of-range trigger is rewritten to ON_USE"
        );
        assert_eq!(record.spell, 0, "…and the spell is blanked with it");
    }

    /// A stored `inventorytype` the client has no slot for must cost the player one tooltip field,
    /// not their session: it used to be the only `?` in the body builder, and `item_response`'s
    /// error propagates out of the in-world loop. The reference rewrites it to `INVTYPE_NON_EQUIP`
    /// at load time and never fails. (No DB needed.)
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp:2604 `ObjectMgr::LoadItemPrototypes`
    #[test]
    fn an_out_of_range_inventory_type_falls_back_to_non_equip() {
        assert_eq!(MAX_INVTYPE, 29, "ItemPrototype.h:140");
        // The whole valid range survives, INVTYPE_RELIC (28) included.
        for stored in 0..MAX_INVTYPE {
            let slot = i16::try_from(stored).expect("an inventory type fits an i16");
            assert_eq!(
                item_inventory_type(1, slot),
                stored,
                "inventory type {stored}"
            );
        }
        assert_eq!(
            item_inventory_type(1, 29),
            0,
            "MAX_INVTYPE itself is out of range"
        );
        assert_eq!(item_inventory_type(1, 200), 0);
        assert_eq!(
            item_inventory_type(1, -3),
            0,
            "a negative column reads as 0 first"
        );
    }

    /// The not-found body is just the entry id with the high bit set. (No DB needed.)
    ///
    /// The bytes are pinned in `wire::server::item_query`; this asserts that `item_response`'s
    /// missing-row arm reaches that builder rather than falling through to a found reply.
    #[test]
    fn not_found_body_is_the_id_with_the_high_bit() {
        let entry = 999_u32;
        let (_, body) = wire::server::item_query::item_not_found(entry);
        assert_eq!(body, (entry | 0x8000_0000).to_le_bytes());
    }

    /// The `n`-th little-endian `u32` of a `SMSG_QUEST_QUERY_RESPONSE` body. The first fifteen
    /// words are fixed-width (QuestHandler.cpp:260-281): 0 id, 1 method, 2 level, 3 zone/sort,
    /// 4 type, 5 rep faction, 6 rep value, 7-8 opposite rep, 9 next quest, 10 money,
    /// 11 money-max-level, 12 reward spell, 13 source item, 14 flags.
    fn quest_word(body: &[u8], n: usize) -> [u8; 4] {
        body.get(n * 4..n * 4 + 4)
            .and_then(|s| s.try_into().ok())
            .expect("body long enough")
    }

    /// The live content DB.
    async fn content_pool() -> sqlx::PgPool {
        db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await
        .expect("live content DB")
    }

    /// The money word is `uint32(GetRewOrReqMoney())`: Grime-Encrusted Ring (2945) charges 300
    /// copper (`reworreqmoney = -300`), which goes out as `uint32(-300)` = `D4 FE FF FF`, not
    /// clamped to zero; and a reward — The Collector (92), 1000 copper — is scaled by
    /// `Rate.Drop.Money`, so a rate of 2 sends 2000 (`D0 07 00 00`).
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp:274-277,
    /// classic/src/game/Quests/QuestDef.cpp `Quest::GetRewOrReqMoney` (:211-217)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_quest_query_money_word_is_the_scaled_reward_or_the_charge() {
        let pool = content_pool().await;
        let (_, charge) = quest_response(&pool, 2945, Locale::EnUs, 2.0)
            .await
            .expect("query runs")
            .expect("quest 2945 exists");
        assert_eq!(quest_word(&charge, 10), [0xD4, 0xFE, 0xFF, 0xFF]);
        let (_, reward) = quest_response(&pool, 92, Locale::EnUs, 2.0)
            .await
            .expect("query runs")
            .expect("quest 92 exists");
        assert_eq!(quest_word(&reward, 10), 2000_u32.to_le_bytes());
    }

    /// The quest-level word is `uint32(GetQuestLevel())`, and `QuestLevel` is a `uint32` loaded
    /// with `GetUInt32()` (`static_cast<uint32>(atoll("-1"))`), so quest 9321 (Major Healing
    /// Potion, `questlevel = -1`) sends `FF FF FF FF`, not a clamped `00 00 00 00`.
    ///
    /// upstream: classic/src/game/Quests/QuestDef.cpp:30, classic/src/game/Quests/QuestHandler.cpp:262
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_quest_query_level_word_reinterprets_a_negative_level() {
        let pool = content_pool().await;
        let (_, body) = quest_response(&pool, 9321, Locale::EnUs, 1.0)
            .await
            .expect("query runs")
            .expect("quest 9321 exists");
        assert_eq!(quest_word(&body, 2), [0xFF, 0xFF, 0xFF, 0xFF]);
    }

    /// The max-level money word is `GetRewMoneyMaxLevel()`, which is zero for a quest carrying
    /// `QUEST_FLAGS_NO_MONEY_FROM_XP` (0x100): quest 822 (`questflags = 264`,
    /// `rewmoneymaxlevel = 585`) sends `00 00 00 00`, not `49 02 00 00`.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp:279,
    /// classic/src/game/Quests/QuestDef.cpp `Quest::GetRewMoneyMaxLevel` (:227-233)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_quest_query_max_level_money_honours_no_money_from_xp() {
        let pool = content_pool().await;
        let (_, body) = quest_response(&pool, 822, Locale::EnUs, 1.0)
            .await
            .expect("query runs")
            .expect("quest 822 exists");
        assert_eq!(quest_word(&body, 11), [0, 0, 0, 0]);
    }
}
