//! Typed, in-memory DBC stores for the client tables the server needs.
//!
//! upstream: classic/src/game/Server/DBCStores.cpp (`DBCStores`, `LoadDBCStores`)
//!
//! The 1.12.1 client ships its static game data as DBC files inside the client MPQs; `bin/extractor`
//! pulls them out to a directory, and this crate loads the ones the server consumes into typed tables
//! via the pure-Rust [`wow_dbc`] reader. Only the tables a current milestone needs are loaded — the
//! remaining ~150 client tables are intentionally absent until a consumer appears.

#![warn(missing_docs)]

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use wow_dbc::vanilla_tables::area_table::AreaTable;
use wow_dbc::vanilla_tables::area_trigger::AreaTrigger;
use wow_dbc::vanilla_tables::auction_house::{AuctionHouse, AuctionHouseKey};
use wow_dbc::vanilla_tables::bank_bag_slot_prices::BankBagSlotPrices;
use wow_dbc::vanilla_tables::char_sections::CharSections;
use wow_dbc::vanilla_tables::char_start_outfit::CharStartOutfit;
use wow_dbc::vanilla_tables::character_facial_hair_styles::CharacterFacialHairStyles;
use wow_dbc::vanilla_tables::chat_channels::ChatChannels;
use wow_dbc::vanilla_tables::chr_classes::ChrClasses;
use wow_dbc::vanilla_tables::chr_races::{ChrRaces, ChrRacesKey};
use wow_dbc::vanilla_tables::cinematic_camera::{CinematicCamera, CinematicCameraKey};
use wow_dbc::vanilla_tables::cinematic_sequences::{CinematicSequences, CinematicSequencesKey};
use wow_dbc::vanilla_tables::creature_display_info::CreatureDisplayInfo;
use wow_dbc::vanilla_tables::creature_family::CreatureFamily;
use wow_dbc::vanilla_tables::creature_model_data::CreatureModelData;
use wow_dbc::vanilla_tables::durability_costs::DurabilityCosts;
use wow_dbc::vanilla_tables::durability_quality::DurabilityQuality;
use wow_dbc::vanilla_tables::emotes::Emotes;
use wow_dbc::vanilla_tables::emotes_text::EmotesText;
use wow_dbc::vanilla_tables::faction::Faction;
use wow_dbc::vanilla_tables::faction_template::{FactionTemplate, FactionTemplateKey};
use wow_dbc::vanilla_tables::item_random_properties::ItemRandomProperties;
use wow_dbc::vanilla_tables::item_set::ItemSet;
use wow_dbc::vanilla_tables::liquid_type::{LiquidType, LiquidTypeKey};
use wow_dbc::vanilla_tables::lock::{Lock, LockKey};
use wow_dbc::vanilla_tables::mail_template::MailTemplate;
use wow_dbc::vanilla_tables::map::Map;
use wow_dbc::vanilla_tables::skill_line::{SkillLine, SkillLineKey};
use wow_dbc::vanilla_tables::skill_line_ability::SkillLineAbility;
use wow_dbc::vanilla_tables::skill_race_class_info::SkillRaceClassInfo;
use wow_dbc::vanilla_tables::skill_tiers::SkillTiers;
use wow_dbc::vanilla_tables::spell_cast_times::{SpellCastTimes, SpellCastTimesKey};
use wow_dbc::vanilla_tables::spell_category::{SpellCategory, SpellCategoryKey};
use wow_dbc::vanilla_tables::spell_duration::{SpellDuration, SpellDurationKey};
use wow_dbc::vanilla_tables::spell_item_enchantment::SpellItemEnchantment;
use wow_dbc::vanilla_tables::spell_radius::{SpellRadius, SpellRadiusKey};
use wow_dbc::vanilla_tables::spell_range::{SpellRange, SpellRangeKey};
use wow_dbc::vanilla_tables::spell_shapeshift_form::{SpellShapeshiftForm, SpellShapeshiftFormKey};
use wow_dbc::vanilla_tables::talent::{Talent, TalentKey};
use wow_dbc::vanilla_tables::talent_tab::{TalentTab, TalentTabKey};
use wow_dbc::vanilla_tables::taxi_nodes::TaxiNodes;
use wow_dbc::vanilla_tables::taxi_path::TaxiPath;
use wow_dbc::vanilla_tables::taxi_path_node::TaxiPathNode;
use wow_dbc::vanilla_tables::transport_animation::TransportAnimation;
use wow_dbc::vanilla_tables::wmo_area_table::WMOAreaTable;
use wow_dbc::vanilla_tables::world_map_area::WorldMapArea;

// Re-export the traits a consumer needs to use the loaded tables (`DbcTable::rows`, `Indexable::get`),
// so they reach the DBC machinery through this facade rather than depending on `wow_dbc` directly.
pub use wow_dbc::{DbcTable, Indexable, LocalizedString};

/// How many locale slots a 1.12 DBC localized string field carries.
///
/// A `string_ref_loc` column in a vanilla DBC is **not one offset — it is nine consecutive fields**:
/// eight string offsets into the file's string block, then a `flags` bitmask saying which of the
/// eight are populated. Upstream spells that out with eight `'s'` characters in its format string
/// followed by an ignored `'x'` (`MapEntryfmt = "nxixssssssssxxxxxxxix…"`, where fields 4-11 are
/// `MapEntry::name[8]` and field 12 is "string flags"), and the C++ struct is a plain `char* name[8]`
/// indexed straight by `LocaleConstant`.
///
/// The mapping from slot to locale is positional and the same eight slots in every table:
///
/// | slot | `LocaleConstant`  | `wow_dbc` field |
/// |------|-------------------|-----------------|
/// | 0    | `LOCALE_enUS` (also enGB) | `en_gb`  |
/// | 1    | `LOCALE_koKR`     | `ko_kr`         |
/// | 2    | `LOCALE_frFR`     | `fr_fr`         |
/// | 3    | `LOCALE_deDE`     | `de_de`         |
/// | 4    | `LOCALE_zhCN`     | `en_cn`         |
/// | 5    | `LOCALE_zhTW`     | `en_tw`         |
/// | 6    | `LOCALE_esES`     | `es_es`         |
/// | 7    | *(none — `MAX_LOCALE` is 7)* | `es_mx` |
///
/// Slot 7 exists in the binary layout but has no `LocaleConstant`: 1.12's `MAX_LOCALE` is 7, so the
/// server never indexes it. (`wow_dbc` names slots 4/5 `en_cn`/`en_tw` where upstream names them
/// zhCN/zhTW; the positions are identical, only the labels differ.)
///
/// upstream: classic/src/shared/Database/DBCFileLoader.h `FT_STRING`,
/// classic/src/game/Server/DBCfmt.h `MapEntryfmt`, classic/src/game/Server/DBCStructure.h
/// `MapEntry::name` (:578-579)
pub const DBC_LOCALE_SLOTS: usize = 8;

/// The `slot`-th locale string of a localized DBC field — upstream's `entry->name[locale]`.
///
/// The read is a plain indexed one, with no fallback to slot 0, because upstream has none: a DBC
/// whose `frFR` slot is empty prints an empty name to a French session. What keeps that from
/// happening is the *availability mask* — `World::DetectDBCLang` only admits a locale whose strings
/// are actually present, and `World::GetAvailableDbcLocale` folds every other session onto the
/// default. Adding a fallback here would paper over a mis-detected mask instead of fixing it.
///
/// A `slot` at or beyond [`DBC_LOCALE_SLOTS`] answers `""` — upstream cannot express one
/// (`LocaleConstant` is bounded by `MAX_LOCALE` = 7), so there is no behaviour to match.
///
/// upstream: classic/src/game/Server/DBCStructure.h `MapEntry::name` — indexed by
/// `WorldSession::GetSessionDbcLocale()`
#[must_use]
pub fn locale_string(text: &LocalizedString, slot: usize) -> &str {
    match slot {
        0 => &text.en_gb,
        1 => &text.ko_kr,
        2 => &text.fr_fr,
        3 => &text.de_de,
        4 => &text.en_cn,
        5 => &text.en_tw,
        6 => &text.es_es,
        7 => &text.es_mx,
        _ => "",
    }
}

/// The `slot`-th locale string, mutably — the write half of [`locale_string`], used by the
/// locale-directory merge and by tests building synthetic rows.
fn locale_string_mut(text: &mut LocalizedString, slot: usize) -> Option<&mut String> {
    match slot {
        0 => Some(&mut text.en_gb),
        1 => Some(&mut text.ko_kr),
        2 => Some(&mut text.fr_fr),
        3 => Some(&mut text.de_de),
        4 => Some(&mut text.en_cn),
        5 => Some(&mut text.en_tw),
        6 => Some(&mut text.es_es),
        7 => Some(&mut text.es_mx),
        _ => None,
    }
}

/// The locale sub-directory names a DBC data root may carry, in the order upstream probes them.
///
/// This is upstream's `fullLocaleNameList` verbatim, **including the `enGB` alias**: a European
/// English client's data lands in `dbc/enGB/`, and both names feed the same slot 0.
///
/// upstream: classic/src/game/Globals/Locales.cpp `fullLocaleNameList`
const LOCALE_DIRECTORIES: [&str; 8] = [
    "enUS", "enGB", "koKR", "frFR", "deDE", "zhCN", "zhTW", "esES",
];

/// Fills every **empty** locale slot of `into` from `from`, leaving populated slots alone.
///
/// "Only the empty ones" is upstream's rule, not a choice: `AutoProduceStrings` guards each slot with
/// `if (!*slot || !**slot)`, so the base `dbc/<Table>.dbc` wins and each locale directory loaded
/// afterwards can only fill in what is still blank. That is what makes the merge order-independent
/// for disjoint locales and non-destructive for overlapping ones.
///
/// upstream: classic/src/shared/Database/DBCFileLoader.cpp `DBCFileLoader::AutoProduceStrings`
/// (:288-299), reached through classic/src/shared/Database/DBCStore.h
/// `DBCStorage::LoadStringsFrom`
fn fill_empty_locale_slots(into: &mut LocalizedString, from: &LocalizedString) {
    for slot in 0..DBC_LOCALE_SLOTS {
        if locale_string(into, slot).is_empty() {
            let text = locale_string(from, slot).to_owned();
            if let Some(target) = locale_string_mut(into, slot) {
                *target = text;
            }
        }
    }
}

/// Merges the named localized fields of a locale table into the already-loaded base table.
///
/// Rows are paired **positionally**, which is what upstream does: `AutoProduceStrings` walks the
/// locale file's records in file order and writes into the base `dataTable` at the same stride, with
/// no id matching at all. `zip` additionally makes a row-count mismatch harmless rather than an
/// overrun.
macro_rules! fill_empty_locale_slots_in {
    ($base:expr, $locale:expr, $($field:ident),+ $(,)?) => {
        for (into, from) in $base.rows.iter_mut().zip($locale.rows.iter()) {
            $( fill_empty_locale_slots(&mut into.$field, &from.$field); )+
        }
    };
}

/// The mask bit for a 1-based race or class id (`race_mask`/`class_mask` columns).
fn mask_bit(index: u8) -> u32 {
    1_u32 << index.saturating_sub(1).min(31)
}

// `wow_dbc` 0.3.0's vanilla `SkillLineAbility` drops column 7 (`MinSkillLineRank`), shifting
// every later field one name to the left — the same class of bug as its unusable vanilla
// `Spell` layout. These accessors read the TRUE 1.12.1 columns through the shifted names,
// verified against the raw dbc bytes (e.g. spell 201's `learnOnGetSkill == 2` lands in
// `trivial_skill_line_rank_high`; Linen Bandage's gray/yellow 60/30 land one field late).

/// The row's true `AcquireMethod` (`learnOnGetSkill`).
fn ability_acquire_method(
    row: &wow_dbc::vanilla_tables::skill_line_ability::SkillLineAbilityRow,
) -> i32 {
    row.trivial_skill_line_rank_high
}

/// The row's true `TrivialSkillLineRankHigh` (the gray boundary / `max_value`).
fn ability_gray(row: &wow_dbc::vanilla_tables::skill_line_ability::SkillLineAbilityRow) -> u32 {
    row.trivial_skill_line_rank_low.unsigned_abs()
}

/// The row's true `MinSkillLineRank` (the skill value the ability needs).
fn ability_min_skill_rank(
    row: &wow_dbc::vanilla_tables::skill_line_ability::SkillLineAbilityRow,
) -> u32 {
    row.superseded_by.id
}

/// The row's true `SupercededBySpell` (`forward_spellid`) — the higher rank that replaces this
/// spell in the spellbook. The shift lands it in `wow_dbc`'s `acquire_method` slot (one column before
/// the true `AcquireMethod`).
fn ability_superseded_by_spell(
    row: &wow_dbc::vanilla_tables::skill_line_ability::SkillLineAbilityRow,
) -> u32 {
    u32::try_from(row.acquire_method).unwrap_or(0)
}

/// Builds the spell-id → superseding-spell index from `SkillLineAbility.dbc` once at load: for each
/// spell, the first non-zero `SupercededBySpell` in row order. This reproduces exactly what the old
/// per-learn scan computed (`filter(spell).map(forward).find(|n| n != 0)`) — first-wins insertion
/// keeps the first non-zero forward link. Unlike [`Dbc::ability_rank_links`] it applies none of the
/// chain pass's forward filters: upstream reads the raw column here.
/// upstream: `SpellMgr::GetSpellBookSuccessorSpellId`.
fn build_spellbook_successors(abilities: &SkillLineAbility) -> std::collections::HashMap<u32, u32> {
    let mut map = std::collections::HashMap::new();
    for row in abilities.rows() {
        let forward = ability_superseded_by_spell(row);
        if forward != 0 {
            map.entry(row.spell.id).or_insert(forward);
        }
    }
    map
}

/// Builds the talent-rank-spell → `(talent id, point weight)` index: each non-zero rank spell maps to
/// the talent that owns it and to `rank_index + 1` (the cumulative talent points spent to reach that
/// rank).
///
/// The OWNING TALENT is what makes the spent-point total safe to compute from a spellbook that holds
/// more than one rank of a talent: the points a talent costs are its highest known rank's weight,
/// **once**, never the sum of the ladder. Upstream keeps that invariant structurally instead —
/// `Player::addSpell` removes every lower rank as the next is learned — so the weight alone was
/// enough for it.
///
/// upstream: the `sTalentStore` rank layout `Player::addSpell` walks to bump `m_usedTalentCount`
/// (`GetTalentSpellPos` → `GetTalentSpellCost`)
fn build_talent_rank_positions(talents: &Talent) -> std::collections::HashMap<u32, (u32, u32)> {
    // Vanilla talents cap at 5 ranks; only the first five `spell_rank` slots are ever counted (the
    // wider DBC array pads with zeros). Matching that bound keeps this identical to `talent_info`'s
    // five-rank view and the sweep it fed. upstream: `TalentEntry::RankID[MAX_TALENT_RANK]`.
    const MAX_TALENT_RANK: usize = 5;
    let mut map = std::collections::HashMap::new();
    for row in talents.rows() {
        for (index, &spell) in row.spell_rank.iter().take(MAX_TALENT_RANK).enumerate() {
            if spell != 0 {
                map.entry(spell)
                    .or_insert_with(|| (row.id.id, u32::try_from(index).unwrap_or(0) + 1));
            }
        }
    }
    map
}

/// Indexes `WMOAreaTable.dbc` by the `(rootId, adtId, groupId)` triple the vmap area probe yields.
///
/// A triple can carry several rows (the client repeats a building's group under different name
/// sets and sound configurations), so the value is a list — kept in DBC row order because the
/// reference's selection loop keeps the *last* row that resolves onto the queried map.
///
/// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` (`sWMOAreaInfoByTripple` fill)
fn build_wmo_area_index(
    table: &WMOAreaTable,
) -> std::collections::HashMap<(u32, i32, i32), Vec<u32>> {
    let mut map: std::collections::HashMap<(u32, i32, i32), Vec<u32>> =
        std::collections::HashMap::new();
    for row in table.rows() {
        #[expect(
            clippy::cast_possible_wrap,
            reason = "the reference reads name_set_id back as an int32 (`WMOAreaTableEntry::adtId`)"
        )]
        let key = (row.wmo_id, row.name_set_id as i32, row.wmo_group_id);
        map.entry(key).or_default().push(row.area_table.id);
    }
    map
}

/// One transport gameobject's `TransportAnimation.dbc` path: the local-space node at each
/// time stamp (ms into the loop) and the loop length, the largest stamp.
///
/// upstream: classic/src/game/Maps/TransportMgr.h `TransportAnimation` (`Path`, `TotalTime`)
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransportAnimationPath {
    /// `TimeSeg` → the node's `(X, Y, Z)`, in the transport's own frame.
    pub nodes: std::collections::BTreeMap<u32, (f32, f32, f32)>,
    /// `TotalTime`: the largest `TimeSeg` of the path.
    pub total_time: u32,
}

impl TransportAnimationPath {
    /// Adds one node; a repeated stamp keeps the last row, as the map assignment does.
    ///
    /// upstream: classic/src/game/Maps/TransportMgr.cpp `TransportMgr::AddPathNodeToTransport`
    pub fn add_node(&mut self, time: u32, node: (f32, f32, f32)) {
        if self.total_time < time {
            self.total_time = time;
        }
        self.nodes.insert(time, node);
    }

    /// The node at or after `time` (`Path.lower_bound(time)`), if any.
    ///
    /// upstream: classic/src/game/Maps/TransportMgr.cpp `TransportAnimation::GetNextAnimNode`
    #[must_use]
    pub fn next_node(&self, time: u32) -> Option<(u32, (f32, f32, f32))> {
        self.nodes
            .range(time..)
            .next()
            .map(|(&stamp, &node)| (stamp, node))
    }

    /// The node before `time`'s lower bound — `None` when that bound is the first node or past
    /// the last one.
    ///
    /// upstream: classic/src/game/Maps/TransportMgr.cpp `TransportAnimation::GetPrevAnimNode`
    #[must_use]
    pub fn prev_node(&self, time: u32) -> Option<(u32, (f32, f32, f32))> {
        self.next_node(time)?;
        self.nodes
            .range(..time)
            .next_back()
            .map(|(&stamp, &node)| (stamp, node))
    }
}

/// Groups `TransportAnimation.dbc` by transport entry.
///
/// upstream: classic/src/game/Maps/TransportMgr.cpp `TransportMgr::LoadTransportAnimationAndRotation`
fn build_transport_animations(
    table: &TransportAnimation,
) -> std::collections::HashMap<u32, TransportAnimationPath> {
    let mut paths: std::collections::HashMap<u32, TransportAnimationPath> =
        std::collections::HashMap::new();
    for row in table.rows() {
        // `TimeSeg` is a uint32 column upstream.
        paths.entry(row.transport).or_default().add_node(
            row.time_index.cast_unsigned(),
            (row.location_x, row.location_y, row.location_z),
        );
    }
    paths
}

/// The row's true `TrivialSkillLineRankLow` (the yellow boundary / `min_value`).
fn ability_yellow(row: &wow_dbc::vanilla_tables::skill_line_ability::SkillLineAbilityRow) -> u32 {
    row.character_points
        .first()
        .copied()
        .unwrap_or(0)
        .unsigned_abs()
}

/// An error loading a DBC store from disk.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A table file could not be opened (usually missing — run `bin/extractor dbc` first).
    #[error("opening DBC file {path}")]
    Open {
        /// The file that could not be opened.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A table file was opened but could not be parsed (truncated, wrong format, or wrong build).
    #[error("parsing DBC file {path}")]
    Parse {
        /// The file that could not be parsed.
        path: PathBuf,
        /// The underlying parse error.
        #[source]
        source: wow_dbc::DbcError,
    },
}

/// One waypoint of a taxi flight path, in flight order.
///
/// [`index`](Self::index) is the waypoint's position **within its own path**, which is the unit the
/// junction trimmer's takeoff/landing lengths and the persisted flight resume marker are both
/// expressed in — not a position in any particular spline.
///
/// upstream: classic/src/game/Server/DBCStructure.h `TaxiPathNodeEntry`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TaxiWaypoint {
    /// The waypoint's index within its path (`TaxiPathNodeEntry::index`).
    pub index: u32,
    /// The `TaxiPath.dbc` id this waypoint belongs to.
    pub path: u32,
    /// The map this waypoint sits on — a chain crossing continents changes it mid-path.
    pub map: u32,
    /// World x.
    pub x: f32,
    /// World y.
    pub y: f32,
    /// World z.
    pub z: f32,
}

/// The client DBC tables the server keeps resident in memory.
///
/// Loaded once at startup from a directory of extracted `.dbc` files. Look up rows by primary key via
/// each table's [`wow_dbc::Indexable`] impl, or iterate [`wow_dbc::DbcTable::rows`].
#[derive(Debug)]
pub struct Dbc {
    /// `Map.dbc` — playable maps (continents and instances).
    pub maps: Map,
    /// `ChrRaces.dbc` — character races.
    pub races: ChrRaces,
    /// `ChrClasses.dbc` — character classes.
    pub classes: ChrClasses,
    /// `CreatureFamily.dbc` — pet families and the food types each will eat (`petFoodMask`).
    pub creature_families: CreatureFamily,
    /// `CreatureDisplayInfo.dbc` — per-display-id model scale, used to size a creature whose
    /// `creature_template.scale` is 0 (the model's intrinsic size; many models render below 1.0).
    pub creature_display_info: CreatureDisplayInfo,
    /// `CreatureModelData.dbc` — the second half of a model's native size. A display row points at
    /// one of these, and the two scales multiply: Tauren male takes its 1.35 from the display row
    /// while Tauren female takes its 1.25 from here, so neither factor alone sizes a player.
    pub creature_model_data: CreatureModelData,
    /// `FactionTemplate.dbc` — faction relationships, used to decide combat hostility.
    pub faction_templates: FactionTemplate,
    /// `Faction.dbc` — reputation factions and their per-race/class base standings.
    pub factions: Faction,
    /// `CharStartOutfit.dbc` — the starting equipment for each race/class/gender.
    pub start_outfits: CharStartOutfit,
    /// `CharSections.dbc` — per-race/gender appearance sections (skin/face/hair/facial-hair),
    /// the source of the random-bot factory's appearance picker.
    pub char_sections: CharSections,
    /// `CharacterFacialHairStyles.dbc` — the facial-hair styles each race/gender may wear, which
    /// a character create's appearance is checked against. upstream: `sCharFacialHairMap`.
    pub character_facial_hair_styles: CharacterFacialHairStyles,
    /// `SkillLine.dbc` — skill lines and their categories (weapon, class, language, …).
    pub skill_lines: SkillLine,
    /// `SkillRaceClassInfo.dbc` — per-race/class skill flags (e.g. always-maximized skills).
    pub skill_race_class_infos: SkillRaceClassInfo,
    /// `SkillLineAbility.dbc` — which skill line each spell belongs to, with race/class masks.
    pub skill_line_abilities: SkillLineAbility,
    /// Derived index (not a table) — spell id → the spell that supersedes it in the spellbook (the
    /// first non-zero `SupercededBySpell` in row order). Built once at load so [`spellbook_successor`]
    /// is an O(1) lookup instead of a full `SkillLineAbility.dbc` scan per learned spell.
    spellbook_successors: std::collections::HashMap<u32, u32>,
    /// Derived index (not a table) — talent-rank spell id → `(owning talent id, point weight)`, the
    /// weight being `rank_index + 1` (the cumulative points spent to reach that rank). Built once at
    /// load so `Player::used_talent_count` can be maintained incrementally on learn/unlearn instead of
    /// re-swept over `sTalentStore` per query, and so a talent can be charged once for its highest
    /// known rank rather than once per rank still in the book.
    /// See [`talent_rank_weight`](Self::talent_rank_weight) / [`talent_rank_position`](Self::talent_rank_position).
    talent_rank_positions: std::collections::HashMap<u32, (u32, u32)>,
    /// `ItemSet.dbc` — equipment set names and their item/bonus lists (`.lookup itemset`).
    pub item_sets: ItemSet,
    /// `DurabilityCosts.dbc` — repair cost multipliers by item level and class/subclass.
    pub durability_costs: DurabilityCosts,
    /// `DurabilityQuality.dbc` — repair cost modifiers by item quality.
    pub durability_qualities: DurabilityQuality,
    /// `AreaTrigger.dbc` — the client-fired trigger volumes (quest exploration, taverns,
    /// instance portals).
    pub area_triggers: AreaTrigger,
    /// `AreaTable.dbc` — zones and sub-areas (exploration bits, levels).
    pub area_tables: AreaTable,
    /// `WMOAreaTable.dbc` — the area a *building interior* belongs to, keyed by the
    /// `(rootId, adtId, groupId)` triple the vmap area probe yields. 75 vanilla areas — Ironforge,
    /// Undercity, Deadmines, every inn — exist only here and never in the flat ADT area grid.
    pub wmo_area_tables: WMOAreaTable,
    /// `WMOAreaTable.dbc` rows indexed by `(rootId, adtId, groupId)`, in DBC row order.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `sWMOAreaInfoByTripple`
    wmo_area_by_triple: std::collections::HashMap<(u32, i32, i32), Vec<u32>>,
    /// Derived index (not a table) — `TransportAnimation.dbc` grouped by the transport
    /// gameobject entry it animates: each elevator's time-keyed node path and loop length.
    ///
    /// upstream: classic/src/game/Maps/TransportMgr.cpp `TransportMgr::LoadTransportAnimationAndRotation`
    transport_animations: std::collections::HashMap<u32, TransportAnimationPath>,
    /// `LiquidType.dbc` — the five vanilla liquids (water, ocean, magma, slime, Naxxramas slime).
    /// Its `Type` column is the *bit index* `getLiquidStatus` shifts into a liquid's flag byte, and
    /// it is the only place the `MLIQ` entry a WMO group carries can be turned into one.
    pub liquid_types: LiquidType,
    /// `WorldMapArea.dbc` — each zone's world-coordinate bounding box (the map UI extents), used to
    /// derive a zone's centre position from its name.
    pub world_map_areas: WorldMapArea,
    /// `ChatChannels.dbc` — the built-in chat channel patterns and flags.
    pub chat_channels: ChatChannels,
    /// `EmotesText.dbc` — maps a `/`-text-emote id to the animation it plays.
    pub emotes_text: EmotesText,
    /// `Emotes.dbc` — each emote's `EmoteType` (`m_EmoteSpecProc`): a one-shot command or a
    /// looping state. upstream: `sEmotesStore`.
    pub emotes: Emotes,
    /// `SpellCastTimes.dbc` — cast-time entries referenced by `Spell.dbc`.
    pub spell_cast_times: SpellCastTimes,
    /// `SpellCategory.dbc` — the flags of each spell cooldown category, read for
    /// `SpellCategoryFlags::CooldownIsGlobal`. upstream: `sSpellCategory`.
    pub spell_categories: SpellCategory,
    /// `SpellShapeshiftForm.dbc` — one row per shapeshift form, carrying the client-side flags
    /// that decide what the form lets its wearer do. upstream: `sSpellShapeshiftFormStore`.
    pub spell_shapeshift_forms: SpellShapeshiftForm,
    /// `SpellRange.dbc` — range entries referenced by `Spell.dbc`.
    pub spell_ranges: SpellRange,
    /// `SpellDuration.dbc` — aura duration entries referenced by `Spell.dbc`.
    pub spell_durations: SpellDuration,
    /// `SpellRadius.dbc` — area-effect radius entries referenced by `Spell.dbc`.
    pub spell_radii: SpellRadius,
    /// `SpellItemEnchantment.dbc` — item enchantment effects (temporary weapon buffs).
    pub spell_item_enchantments: SpellItemEnchantment,
    /// `ItemRandomProperties.dbc` — the "of the …" suffixes and the enchant ids they apply.
    pub item_random_properties: ItemRandomProperties,
    /// `SkillTiers.dbc` — per-step value/cap ladders for ranked skills (professions).
    pub skill_tiers: SkillTiers,
    /// `Lock.dbc` — what opens chests/nodes: key items or skill checks.
    pub locks: Lock,
    /// `Talent.dbc` — talent grid positions, rank spells, and prerequisites.
    pub talents: Talent,
    /// `TalentTab.dbc` — the three per-class talent trees (class mask, tab order).
    pub talent_tabs: TalentTab,
    /// `BankBagSlotPrices.dbc` — the copper cost of each purchasable bank bag slot.
    pub bank_bag_slot_prices: BankBagSlotPrices,
    /// `TaxiPathNode.dbc` — flight and transport route waypoints.
    pub taxi_path_nodes: TaxiPathNode,
    /// `TaxiNodes.dbc` — flight master nodes (position + per-team taxi mounts).
    pub taxi_nodes: TaxiNodes,
    /// `TaxiPath.dbc` — node-to-node routes with their copper price.
    pub taxi_paths: TaxiPath,
    /// `CinematicSequences.dbc` — each cinematic's camera set. Only the first camera slot is ever
    /// populated in 1.12, and it is the one the server flies its remote-sight object along.
    pub cinematic_sequences: CinematicSequences,
    /// `CinematicCamera.dbc` — one row per fly-by camera: the world origin/facing its model's
    /// spline is relative to, and the name of that model (`Cameras\FlyByHuman.mdx`, extracted as
    /// `<data_dir>/cameras/FlyByHuman.m2` by `extractor cameras`).
    pub cinematic_cameras: CinematicCamera,
    /// `MailTemplate.dbc` — the template mails the server can send. The server reads only the id
    /// set: it is what owns a `mail_loot_template` entry, so a loot template under an id this
    /// table does not have is dead content.
    /// upstream: classic/src/game/Server/DBCStores.cpp `sMailTemplateStore`.
    pub mail_templates: MailTemplate,
    /// `AuctionHouse.dbc` — the seven auction houses and their deposit and cut percentages.
    /// upstream: classic/src/game/Server/DBCStores.cpp `sAuctionHouseStore`.
    pub auction_houses: AuctionHouse,
}

/// Where one `AreaTrigger.dbc` volume sits in the world — the fields a GM readout prints, without
/// the radius/box extents (those are consumed by [`Dbc::area_triggers_containing`], never shown).
/// upstream: the `id`/`mapid`/`x`/`y`/`z` half of `AreaTriggerEntry`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaTriggerVolume {
    /// `AreaTrigger.dbc` id.
    pub id: u32,
    /// The map the volume sits on.
    pub map: u32,
    /// Volume centre.
    pub x: f32,
    /// Volume centre.
    pub y: f32,
    /// Volume centre.
    pub z: f32,
}

/// One race/class-fitting `SkillLineAbility.dbc` row of a skill line, as
/// `Player::UpdateSkillTrainedSpells` walks it.
///
/// upstream: classic/src/game/Server/DBCStructure.h `SkillLineAbilityEntry` (`spellId`,
/// `req_skill_value`, `learnOnGetSkill`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillAbility {
    /// The spell the row ties to the skill line.
    pub spell: u32,
    /// The skill value the spell needs (`req_skill_value`, the true `MinSkillLineRank` column).
    pub required: u32,
    /// Whether the spell is taught on getting the skill (`learnOnGetSkill` non-zero). A row
    /// without it is trainer-taught.
    pub learn_on_get_skill: bool,
}

/// A talent's validation-relevant fields. upstream: `TalentEntry`.
#[derive(Debug, Clone, Copy)]
pub struct TalentInfo {
    /// The owning tree (`TalentTab.dbc` id).
    pub tab: u32,
    /// Grid row (each row gates on 5 spent points in the tree per row above it).
    pub row: u32,
    /// The rank spells (vanilla talents cap at 5 ranks; unused ranks are 0).
    pub ranks: [u32; 5],
    /// A talent that must be at max rank first (0 = none).
    pub depends_on: u32,
    /// The minimum rank index of `depends_on` (0-based).
    pub depends_on_rank: u32,
    /// A spell that must be known first (0 = none).
    pub required_spell: u32,
}

/// One way to open a lock. upstream: SharedDefines.h `LockKeyType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockWay {
    /// Carry this key item.
    Key(u32),
    /// Pass a skill check: the lock-type index (herbalism 2, mining 3, …) and required value.
    Skill {
        /// `LockType` index; resolve the skill with [`skill_for_lock_type`].
        lock_type: u32,
        /// The required skill value.
        value: u32,
    },
}

/// The skill line a lock-type index checks. upstream: SharedDefines.h `SkillByLockType`.
#[must_use]
pub fn skill_for_lock_type(lock_type: u32) -> Option<u16> {
    match lock_type {
        1 => Some(633),  // lockpicking
        2 => Some(182),  // herbalism
        3 => Some(186),  // mining
        19 => Some(356), // fishing
        _ => None,
    }
}

/// How a skill's value/max range behaves, deciding what a freshly learned skill starts at.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `SkillRangeType`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillRange {
    /// Languages: always 300/300.
    Language,
    /// Scales with level: starts 1/(level × 5).
    Level,
    /// Fixed 1/1 bar (or maxed, if the skill is flagged always-maximized).
    Mono,
    /// Professions and riding: rank-based steps.
    Rank,
    /// Not a trackable skill value (racial traits, generic lines).
    None,
}

/// The appearance sections a race/gender can use, collected from `CharSections.dbc`. Each face and
/// hair entry is `(variation_index, colour_index)`; skins and facial-hair carry only a colour index.
/// upstream: the `skinColors`/`faces`/`hairs`/`facialHairTypes` vectors the C++ appearance picker
/// builds from `sCharSectionMap`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CharSectionOptions {
    /// Candidate skin colour indices.
    pub skin_colors: Vec<u8>,
    /// Candidate faces as `(face id, colour index)`.
    pub faces: Vec<(u8, u8)>,
    /// Candidate facial-hair colour indices.
    pub facial_hair_colors: Vec<u8>,
    /// Candidate hairstyles as `(hair style, colour index)`.
    pub hairs: Vec<(u8, u8)>,
}

impl Dbc {
    /// Loads the tables from a directory of extracted `.dbc` files (the output of `bin/extractor dbc`).
    ///
    /// # Errors
    /// Returns [`Error`] if a table file is missing, unreadable, or malformed.
    pub fn load(dir: impl AsRef<Path>) -> Result<Self, Error> {
        let dir = dir.as_ref();
        // Load the ability table up front so its derived spellbook-successor index can be built once
        // here rather than rescanned on every learn.
        let skill_line_abilities: SkillLineAbility = load_table(dir)?;
        let spellbook_successors = build_spellbook_successors(&skill_line_abilities);
        // Load talents up front too, so the derived rank-weight index is built once here rather than
        // re-swept on every talent-point query.
        let talents: Talent = load_table(dir)?;
        let talent_rank_positions = build_talent_rank_positions(&talents);
        // Indexed once here, exactly as upstream builds `sWMOAreaInfoByTripple` right after loading
        // the table: the area probe runs on every position query and cannot scan 21k rows.
        let wmo_area_tables: WMOAreaTable = load_table(dir)?;
        let wmo_area_by_triple = build_wmo_area_index(&wmo_area_tables);
        let transport_animation: TransportAnimation = load_table(dir)?;
        let transport_animations = build_transport_animations(&transport_animation);
        let mut dbc = Self {
            maps: load_table(dir)?,
            races: load_table(dir)?,
            classes: load_table(dir)?,
            creature_families: load_table(dir)?,
            creature_display_info: load_table(dir)?,
            creature_model_data: load_table(dir)?,
            faction_templates: load_table(dir)?,
            factions: load_table(dir)?,
            start_outfits: load_table(dir)?,
            char_sections: load_table(dir)?,
            character_facial_hair_styles: load_table(dir)?,
            skill_lines: load_table(dir)?,
            skill_race_class_infos: load_table(dir)?,
            skill_line_abilities,
            spellbook_successors,
            talent_rank_positions,
            item_sets: load_table(dir)?,
            durability_costs: load_table(dir)?,
            durability_qualities: load_table(dir)?,
            area_triggers: load_table(dir)?,
            area_tables: load_table(dir)?,
            wmo_area_tables,
            wmo_area_by_triple,
            transport_animations,
            liquid_types: load_table(dir)?,
            world_map_areas: load_table(dir)?,
            chat_channels: load_table(dir)?,
            emotes_text: load_table(dir)?,
            emotes: load_table(dir)?,
            spell_cast_times: load_table(dir)?,
            spell_categories: load_table(dir)?,
            spell_shapeshift_forms: load_table(dir)?,
            spell_ranges: load_table(dir)?,
            spell_durations: load_table(dir)?,
            spell_radii: load_table(dir)?,
            spell_item_enchantments: load_table(dir)?,
            item_random_properties: load_table(dir)?,
            skill_tiers: load_table(dir)?,
            locks: load_table(dir)?,
            talents,
            talent_tabs: load_table(dir)?,
            bank_bag_slot_prices: load_table(dir)?,
            taxi_path_nodes: load_table(dir)?,
            taxi_nodes: load_table(dir)?,
            taxi_paths: load_table(dir)?,
            cinematic_sequences: load_table(dir)?,
            cinematic_cameras: load_table(dir)?,
            mail_templates: load_table(dir)?,
            auction_houses: load_table(dir)?,
        };
        dbc.load_locale_strings(dir);
        Ok(dbc)
    }

    /// Fills the per-locale string slots of every localized table from the `dbc/<locale>/`
    /// sub-directories, if the data root has any.
    ///
    /// # Why this is a second pass and not part of the load
    ///
    /// A vanilla client keeps its localized DBC strings out of the shared `dbc.MPQ`: that archive
    /// carries the English text in slot 0 and leaves slots 1-7 blank, and the translations live in
    /// `Data/<locale>/locale-<locale>.MPQ`. So the eight-slot array is never populated by one file —
    /// it is assembled by loading the base table and then overlaying one table per installed locale.
    /// Upstream does exactly this in `LoadDBC`: `storage.Load(dbc/<Table>.dbc)` followed by a
    /// `storage.LoadStringsFrom(dbc/<locale>/<Table>.dbc)` per name in `fullLocaleNameList`.
    ///
    /// A locale directory that is missing, or that lacks one of the tables, is **dropped entirely**
    /// from that point on — upstream clears its availability bit on the first failed
    /// `LoadStringsFrom` "for speedup next checks", so a half-populated locale never half-loads.
    /// Failures are silent by design: the overwhelmingly common data root is single-locale, and an
    /// absent `dbc/frFR/` is the normal case, not a fault.
    ///
    /// `bin/extractor dbc` emits these sub-directories; a data root extracted before it did so has
    /// none, loads exactly as it did, and answers every DBC string in slot 0.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBC` (:202-214)
    fn load_locale_strings(&mut self, dir: &Path) {
        for name in LOCALE_DIRECTORIES {
            let locale_dir = dir.join(name);
            if !locale_dir.is_dir() {
                continue;
            }
            match self.merge_locale_directory(&locale_dir) {
                Ok(()) => tracing::info!(locale = name, "merged DBC locale strings"),
                // upstream: `availableDbcLocales &= ~(1 << i)` — the first missing table retires the
                // whole locale, and the tables merged before it keep whatever they got (upstream's
                // string pools are likewise not rolled back).
                Err(err) => tracing::warn!(
                    locale = name,
                    ?err,
                    "incomplete DBC locale directory; skipping the rest of it"
                ),
            }
        }
    }

    /// Overlays one locale directory onto the loaded tables, table by table.
    ///
    /// Every table listed here is one whose 1.12 layout has at least one `string_ref_loc` column;
    /// tables with only plain `string_ref` columns (`Map::internal_name`, `ChrRaces::client_prefix`)
    /// are absent because those are not localized in the file format at all.
    fn merge_locale_directory(&mut self, dir: &Path) -> Result<(), Error> {
        let maps: Map = load_table(dir)?;
        fill_empty_locale_slots_in!(
            self.maps,
            maps,
            map_name,
            map_description_horde,
            map_description_alliance,
        );
        let races: ChrRaces = load_table(dir)?;
        fill_empty_locale_slots_in!(self.races, races, name);
        let classes: ChrClasses = load_table(dir)?;
        fill_empty_locale_slots_in!(self.classes, classes, name);
        let creature_families: CreatureFamily = load_table(dir)?;
        fill_empty_locale_slots_in!(self.creature_families, creature_families, name);
        let factions: Faction = load_table(dir)?;
        fill_empty_locale_slots_in!(self.factions, factions, name, description);
        let skill_lines: SkillLine = load_table(dir)?;
        fill_empty_locale_slots_in!(self.skill_lines, skill_lines, display_name, description);
        let item_sets: ItemSet = load_table(dir)?;
        fill_empty_locale_slots_in!(self.item_sets, item_sets, name);
        let area_tables: AreaTable = load_table(dir)?;
        fill_empty_locale_slots_in!(self.area_tables, area_tables, area_name);
        let chat_channels: ChatChannels = load_table(dir)?;
        fill_empty_locale_slots_in!(self.chat_channels, chat_channels, name, shortcut);
        let spell_shapeshift_forms: SpellShapeshiftForm = load_table(dir)?;
        fill_empty_locale_slots_in!(self.spell_shapeshift_forms, spell_shapeshift_forms, name);
        let spell_ranges: SpellRange = load_table(dir)?;
        fill_empty_locale_slots_in!(
            self.spell_ranges,
            spell_ranges,
            display_name,
            display_name_short,
        );
        let spell_item_enchantments: SpellItemEnchantment = load_table(dir)?;
        fill_empty_locale_slots_in!(self.spell_item_enchantments, spell_item_enchantments, name);
        let item_random_properties: ItemRandomProperties = load_table(dir)?;
        fill_empty_locale_slots_in!(self.item_random_properties, item_random_properties, suffix);
        let talent_tabs: TalentTab = load_table(dir)?;
        fill_empty_locale_slots_in!(self.talent_tabs, talent_tabs, name);
        let taxi_nodes: TaxiNodes = load_table(dir)?;
        fill_empty_locale_slots_in!(self.taxi_nodes, taxi_nodes, name);
        Ok(())
    }

    /// A store with every table present but empty — no `.dbc` directory required.
    ///
    /// This is the "client data not extracted" shape of [`Dbc`], not a test-only stub: every lookup
    /// on this crate already degrades gracefully on a missing row (`display_scale` → `1.0`,
    /// `map_internal_name` → `None`, `area_allows_dueling` → the permissive default, …), so an empty
    /// store behaves exactly as a store whose rows simply do not cover the query. It exists so a
    /// consumer that needs an `Arc<Dbc>` to build state — the world-core map harness
    /// (`crates/world-core/src/world/harness.rs`) — can do so without 34 files on disk.
    ///
    /// The two derived indices (`spellbook_successors`, `talent_rank_positions`) are built from empty
    /// tables, so they are empty too: consistent with the rows, not a lie about them.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            maps: Map { rows: Vec::new() },
            races: ChrRaces { rows: Vec::new() },
            classes: ChrClasses { rows: Vec::new() },
            creature_families: CreatureFamily { rows: Vec::new() },
            creature_display_info: CreatureDisplayInfo { rows: Vec::new() },
            creature_model_data: CreatureModelData { rows: Vec::new() },
            faction_templates: FactionTemplate { rows: Vec::new() },
            factions: Faction { rows: Vec::new() },
            start_outfits: CharStartOutfit { rows: Vec::new() },
            char_sections: CharSections { rows: Vec::new() },
            character_facial_hair_styles: CharacterFacialHairStyles { rows: Vec::new() },
            skill_lines: SkillLine { rows: Vec::new() },
            skill_race_class_infos: SkillRaceClassInfo { rows: Vec::new() },
            skill_line_abilities: SkillLineAbility { rows: Vec::new() },
            spellbook_successors: std::collections::HashMap::new(),
            talent_rank_positions: std::collections::HashMap::new(),
            item_sets: ItemSet { rows: Vec::new() },
            durability_costs: DurabilityCosts { rows: Vec::new() },
            durability_qualities: DurabilityQuality { rows: Vec::new() },
            area_triggers: AreaTrigger { rows: Vec::new() },
            area_tables: AreaTable { rows: Vec::new() },
            wmo_area_tables: WMOAreaTable { rows: Vec::new() },
            wmo_area_by_triple: std::collections::HashMap::new(),
            transport_animations: std::collections::HashMap::new(),
            liquid_types: LiquidType { rows: Vec::new() },
            world_map_areas: WorldMapArea { rows: Vec::new() },
            chat_channels: ChatChannels { rows: Vec::new() },
            emotes_text: EmotesText { rows: Vec::new() },
            emotes: Emotes { rows: Vec::new() },
            spell_cast_times: SpellCastTimes { rows: Vec::new() },
            spell_categories: SpellCategory { rows: Vec::new() },
            spell_shapeshift_forms: SpellShapeshiftForm { rows: Vec::new() },
            spell_ranges: SpellRange { rows: Vec::new() },
            spell_durations: SpellDuration { rows: Vec::new() },
            spell_radii: SpellRadius { rows: Vec::new() },
            spell_item_enchantments: SpellItemEnchantment { rows: Vec::new() },
            item_random_properties: ItemRandomProperties { rows: Vec::new() },
            skill_tiers: SkillTiers { rows: Vec::new() },
            locks: Lock { rows: Vec::new() },
            talents: Talent { rows: Vec::new() },
            talent_tabs: TalentTab { rows: Vec::new() },
            bank_bag_slot_prices: BankBagSlotPrices { rows: Vec::new() },
            taxi_path_nodes: TaxiPathNode { rows: Vec::new() },
            taxi_nodes: TaxiNodes { rows: Vec::new() },
            taxi_paths: TaxiPath { rows: Vec::new() },
            cinematic_sequences: CinematicSequences { rows: Vec::new() },
            cinematic_cameras: CinematicCamera { rows: Vec::new() },
            mail_templates: MailTemplate { rows: Vec::new() },
            auction_houses: AuctionHouse { rows: Vec::new() },
        }
    }

    /// The `TransportAnimation.dbc` path of transport gameobject `entry` (an elevator), if any.
    ///
    /// upstream: classic/src/game/Maps/TransportMgr.h `TransportMgr::GetTransportAnimInfo`
    #[must_use]
    pub fn transport_animation(&self, entry: u32) -> Option<&TransportAnimationPath> {
        self.transport_animations.get(&entry)
    }

    /// Adds one `TransportAnimation.dbc` node for transport gameobject `entry` — the seam a test
    /// builds an elevator path through on an [`empty`](Self::empty) store.
    pub fn push_transport_animation_node(&mut self, entry: u32, time: u32, node: (f32, f32, f32)) {
        self.transport_animations
            .entry(entry)
            .or_default()
            .add_node(time, node);
    }

    /// Adds one `ChrRaces.dbc` row carrying only the three fields this crate reads back — the
    /// male/female display ids and the faction template. Every other column is left at its
    /// zero/empty value.
    ///
    /// A seam, not a stub: [`race_display_and_faction`] answers `None` on an [`empty`] store, which
    /// is indistinguishable from "unknown race", and a player create block *fails to build* on that
    /// answer. Anything that has to assemble a player create off an empty store therefore needs a
    /// race row; the alternative is routing around the create block entirely and testing something
    /// else. upstream: `ChrRacesEntry` (`sChrRacesStore`).
    ///
    /// [`race_display_and_faction`]: Self::race_display_and_faction
    /// [`empty`]: Self::empty
    #[expect(
        clippy::default_trait_access,
        reason = "`CharacterRaceFlags`/`Language` live in `wow_world_base`, which is not a \
                  dependency of this crate — the types cannot be named here"
    )]
    pub fn push_race(&mut self, race: u8, male_display: u32, female_display: u32, faction: u32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::chr_races::ChrRacesRow;
        use wow_dbc::vanilla_tables::creature_display_info::CreatureDisplayInfoKey;
        use wow_dbc::vanilla_tables::creature_type::CreatureTypeKey;
        use wow_dbc::vanilla_tables::sound_entries::SoundEntriesKey;
        use wow_dbc::vanilla_tables::spell::SpellKey;
        use wow_dbc::vanilla_tables::{
            cinematic_sequences::CinematicSequencesKey, faction_template::FactionTemplateKey,
        };

        self.races.rows.push(ChrRacesRow {
            id: ChrRacesKey::new(u32::from(race)),
            // `CharacterRaceFlags` and `Language` live in `wow_world_base`, which this crate does
            // not depend on directly; both carry a `Default` (no flags / `Universal`), which is
            // what an unread column is worth here anyway.
            flags: Default::default(),
            faction: FactionTemplateKey::new(faction),
            exploration_sound: SoundEntriesKey::new(0),
            male_display: CreatureDisplayInfoKey::new(male_display),
            female_display: CreatureDisplayInfoKey::new(female_display),
            client_prefix: String::new(),
            speed_modifier: 1.0,
            base_lang: Default::default(),
            creature_type: CreatureTypeKey::new(0),
            login_effect: SpellKey::new(0),
            unknown1: 0,
            res_sickness_spell: SpellKey::new(0),
            splash_sound_entry: SoundEntriesKey::new(0),
            unknown2: 0,
            client_file_path: String::new(),
            cinematic_sequence: CinematicSequencesKey::new(0),
            name: LocalizedString::default(),
            facial_hair_customisation: [String::new(), String::new()],
            hair_customisation: String::new(),
        });
    }

    /// Whether `ChrRaces.dbc` and `ChrClasses.dbc` both know these ids.
    /// upstream: the `sChrClassesStore.LookupEntry(class_)` / `sChrRacesStore.LookupEntry(race_)`
    /// pair of `WorldSession::HandleCharCreateOpcode`.
    #[must_use]
    pub fn knows_race_and_class(&self, race: u8, class: u8) -> bool {
        use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
        self.classes
            .get(ChrClassesKey::new(u32::from(class)))
            .is_some()
            && self.races.get(ChrRacesKey::new(u32::from(race))).is_some()
    }

    /// Adds a `ChrClasses.dbc` row for `class`, so a test can make a class id known.
    ///
    /// A seam, not a stub: an [`empty`] store knows no class, and character creation refuses an
    /// unknown one. upstream: `ChrClassesEntry` (`sChrClassesStore`).
    ///
    /// [`empty`]: Self::empty
    #[expect(
        clippy::default_trait_access,
        reason = "`Power` lives in `wow_world_base`, which is not a dependency of this crate — the \
                  type cannot be named here"
    )]
    pub fn push_class(&mut self, class: u8) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::chr_classes::{ChrClassesKey, ChrClassesRow};
        self.classes.rows.push(ChrClassesRow {
            id: ChrClassesKey::new(u32::from(class)),
            player_class: u32::from(class),
            damage_bonus_stat: 0,
            power_type: Default::default(),
            pet_name_token: String::new(),
            name: LocalizedString::default(),
            filename: String::new(),
            class_mask: 1 << (i32::from(class) - 1).clamp(0, 30),
            hybrid_class: false,
        });
    }

    /// Adds the `CreatureDisplayInfo.dbc` + `CreatureModelData.dbc` pair that [`native_scale`] reads
    /// back, so a test can size a race the way the shipped DBCs do (Tauren male 59 is
    /// `(1.35, 1.0)`, Tauren female 60 is `(1.0, 1.25)`, gnomes are `(1.15, 1.0)`, everyone else
    /// `(1.0, 1.0)`). The display row is keyed by `display_id` and points at a model row of the
    /// same id — real DBCs indirect through a separate model id, but nothing reads the model id
    /// itself, only the scale behind it.
    ///
    /// [`native_scale`]: Self::native_scale
    #[expect(
        clippy::default_trait_access,
        reason = "`SizeClass` lives in `wow_world_base`, which is not a dependency of this crate — \
                  the type cannot be named here"
    )]
    pub fn push_display_model(&mut self, display_id: u32, display_scale: f32, model_scale: f32) {
        use wow_dbc::vanilla_tables::creature_display_info::{
            CreatureDisplayInfoKey, CreatureDisplayInfoRow,
        };
        use wow_dbc::vanilla_tables::creature_display_info_extra::CreatureDisplayInfoExtraKey;
        use wow_dbc::vanilla_tables::creature_model_data::{
            CreatureModelDataKey, CreatureModelDataRow,
        };
        use wow_dbc::vanilla_tables::creature_sound_data::CreatureSoundDataKey;
        use wow_dbc::vanilla_tables::footprint_textures::FootprintTexturesKey;
        use wow_dbc::vanilla_tables::npc_sounds::NPCSoundsKey;
        use wow_dbc::vanilla_tables::unit_blood::UnitBloodKey;

        self.creature_display_info
            .rows
            .push(CreatureDisplayInfoRow {
                id: CreatureDisplayInfoKey::new(display_id),
                model: CreatureModelDataKey::new(display_id),
                sound: CreatureSoundDataKey::new(0),
                extended_display_info: CreatureDisplayInfoExtraKey::new(0),
                creature_model_scale: display_scale,
                creature_model_alpha: 255,
                texture_variation: [String::new(), String::new(), String::new()],
                size: Default::default(),
                blood: UnitBloodKey::new(0),
                npc_sound: NPCSoundsKey::new(0),
            });
        self.creature_model_data.rows.push(CreatureModelDataRow {
            id: CreatureModelDataKey::new(display_id),
            flags: 0,
            model_path: String::new(),
            size: Default::default(),
            model_scale,
            blood: UnitBloodKey::new(0),
            footprint_texture: FootprintTexturesKey::new(0),
            footprint_texture_length: 0.0,
            footprint_texture_width: 0.0,
            footprint_texture_scale: 0.0,
            foley_material: 0,
            footstep_shake_size: 0,
            death_thud_shake_size: 0,
            collision_width: 0.0,
            collision_height: 0.0,
            mount_height: 0.0,
        });
    }

    /// Adds one `FactionTemplate.dbc` row carrying the reputation faction and the three group masks
    /// [`is_hostile`]/[`is_friendly`] read back. The explicit four-slot enemy/friend id lists are
    /// left empty, so the row exercises the group-mask arm of `IsHostileTo`/`IsFriendlyTo` — the arm
    /// every real faction pairing takes.
    ///
    /// A seam, not a stub: an [`empty`] store has no templates at all, and both predicates answer
    /// "unknown template = neither hostile nor friendly", so every faction relation reads NEUTRAL
    /// and no test can tell a reaction gate from its absence.
    ///
    /// [`is_hostile`]: Self::is_hostile
    /// [`is_friendly`]: Self::is_friendly
    /// [`empty`]: Self::empty
    #[expect(
        clippy::default_trait_access,
        reason = "`PvpFlags` lives in `wow_world_base`, which is not a dependency of this crate — \
                  the type cannot be named here"
    )]
    pub fn push_faction_template(
        &mut self,
        template: u32,
        faction: u32,
        faction_group: u32,
        friend_group: u32,
        enemy_group: u32,
    ) {
        use wow_dbc::vanilla_tables::faction::FactionKey;
        use wow_dbc::vanilla_tables::faction_group::FactionGroupKey;
        use wow_dbc::vanilla_tables::faction_template::{FactionTemplateKey, FactionTemplateRow};

        self.faction_templates.rows.push(FactionTemplateRow {
            id: FactionTemplateKey::new(template),
            faction: FactionKey::new(faction),
            // `PvpFlags` lives in `wow_world_base`; its `Default` (no flags) is what an unread
            // column is worth here.
            flags: Default::default(),
            faction_group: FactionGroupKey::new(faction_group),
            friend_group: FactionGroupKey::new(friend_group),
            enemy_group: FactionGroupKey::new(enemy_group),
            enemies: [0; 4],
            friends: [0; 4],
        });
    }

    /// Sets `FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS` (`0x1000`) on an already-pushed
    /// faction template, making it a *contested-guard* faction — the 8 templates
    /// (121/475/637/854/1254/1615/1625/1635) whose guards attack any PvP-contested player.
    ///
    /// A seam, not a stub: [`push_faction_template`] writes the flag column as `Default` (no flags),
    /// so on an [`empty`] store [`is_contested_guard_faction`] answers `false` for every template
    /// and no test can tell the contested-guard arm of the reaction from its absence.
    ///
    /// [`push_faction_template`]: Self::push_faction_template
    /// [`is_contested_guard_faction`]: Self::is_contested_guard_faction
    /// [`empty`]: Self::empty
    pub fn mark_contested_guard_faction(&mut self, template: u32) {
        for row in &mut self.faction_templates.rows {
            if row.id.id == template {
                // `PvpFlags::set_attack_pvping_players` is the `0x1000` setter; the type itself
                // lives in `wow_world_base`, which this crate does not depend on, so it is reached
                // by method resolution on the field rather than named.
                let _ = row.flags.set_attack_pvping_players();
            }
        }
    }

    /// Adds one `Faction.dbc` row carrying only the reputation-list index this crate reads back
    /// ([`faction_list_index`]) — i.e. a faction that `FactionEntry::HasReputation()` is true for.
    /// The four race/class/base/flag quadruplets are left at their unset defaults, so the row's base
    /// standing is `0` (neutral) for every race and class.
    ///
    /// A seam, not a stub: an [`empty`] store has no factions at all, so [`faction_list_index`]
    /// answers `None` and every reputation-gated arm of the reaction (the at-war test, the
    /// standing-rank test, the contested-guard test) is skipped — indistinguishable from those arms
    /// being absent.
    ///
    /// [`faction_list_index`]: Self::faction_list_index
    /// [`empty`]: Self::empty
    #[expect(
        clippy::default_trait_access,
        reason = "`AllowedRace`/`ReputationFlags` live in `wow_world_base`, which is not a \
                  dependency of this crate — the types cannot be named here"
    )]
    pub fn push_faction(&mut self, faction: u32, reputation_index: u32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::faction::{FactionKey, FactionRow};

        self.factions.rows.push(FactionRow {
            id: FactionKey::new(faction),
            reputation_index,
            reputation_race_mask: [Default::default(); 4],
            reputation_class_mask: [0; 4],
            reputation_base: [0; 4],
            reputation_flags: [Default::default(); 4],
            parent_faction: FactionKey::new(0),
            name: LocalizedString::default(),
            description: LocalizedString::default(),
        });
    }

    /// Adds one `AuctionHouse.dbc` row: its id, its player faction and its deposit and cut
    /// percentages. The name is left empty.
    ///
    /// A seam, not a stub: an [`empty`] store has no houses, so [`auction_house_rates`] answers
    /// `None` for every id. upstream: `AuctionHouseEntry` (`sAuctionHouseStore`).
    ///
    /// [`auction_house_rates`]: Self::auction_house_rates
    /// [`empty`]: Self::empty
    pub fn push_auction_house(&mut self, house_id: u32, faction: u32, deposit: i32, cut: i32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::auction_house::AuctionHouseRow;
        use wow_dbc::vanilla_tables::faction::FactionKey;
        self.auction_houses.rows.push(AuctionHouseRow {
            id: AuctionHouseKey::new(house_id),
            faction: FactionKey::new(faction),
            deposit_rate: deposit,
            consignment_rate: cut,
            name: LocalizedString::default(),
        });
    }

    /// Adds one `AreaTable.dbc` row carrying only the two columns the area lookups read back — the
    /// area id and the map it sits on. Every other column is left at its zero/empty value.
    ///
    /// A seam, not a stub: an [`empty`] store has no areas at all, so [`area_map`] answers `None`
    /// and [`wmo_area`]'s map filter rejects every candidate — indistinguishable from the WMO arm
    /// not existing. upstream: `AreaTableEntry` (`sAreaStore`).
    ///
    /// [`area_map`]: Self::area_map
    /// [`wmo_area`]: Self::wmo_area
    /// [`empty`]: Self::empty
    #[expect(
        clippy::default_trait_access,
        reason = "`AreaFlags` lives in `wow_world_base`, which is not a dependency of this crate — \
                  the type cannot be named here"
    )]
    pub fn push_area(&mut self, area: u32, map: u32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::area_table::{AreaTableKey, AreaTableRow};
        use wow_dbc::vanilla_tables::faction_group::FactionGroupKey;
        use wow_dbc::vanilla_tables::light::LightKey;
        use wow_dbc::vanilla_tables::liquid_type::LiquidTypeKey;
        use wow_dbc::vanilla_tables::map::MapKey;
        use wow_dbc::vanilla_tables::sound_ambience::SoundAmbienceKey;
        use wow_dbc::vanilla_tables::sound_provider_preferences::SoundProviderPreferencesKey;
        use wow_dbc::vanilla_tables::zone_intro_music_table::ZoneIntroMusicTableKey;
        use wow_dbc::vanilla_tables::zone_music::ZoneMusicKey;

        self.area_tables.rows.push(AreaTableRow {
            id: AreaTableKey::new(area),
            map: MapKey::new(map),
            parent_area_table: AreaTableKey::new(0),
            area_bit: 0,
            flags: Default::default(),
            sound_preferences: SoundProviderPreferencesKey::new(0),
            sound_preferences_underwater: SoundProviderPreferencesKey::new(0),
            sound_ambience: SoundAmbienceKey::new(0),
            zone_music: ZoneMusicKey::new(0),
            zone_music_intro: ZoneIntroMusicTableKey::new(0),
            exploration_level: 0,
            area_name: LocalizedString::default(),
            faction_group: FactionGroupKey::new(0),
            liquid_type: LiquidTypeKey::new(0),
            min_elevation: 0,
            ambient_multiplier: 0.0,
            light: LightKey::new(0),
        });
    }

    /// Sets `AreaTable.dbc` `flags` on a row [`push_area`](Self::push_area) added (a no-op for an
    /// unknown area). A seam, not a stub: `push_area` lays rows down flagless, and a test of a
    /// capital-city gate (`AREA_FLAG_CAPITAL`) needs one that is a capital. upstream:
    /// `AreaTableEntry::flags`.
    pub fn set_area_flags(&mut self, area: u32, flags: u16) {
        for row in &mut self.area_tables.rows {
            if row.id.id == area {
                row.flags = wow_world_base::vanilla::AreaFlags::new(flags);
            }
        }
    }

    /// Adds one spherical `AreaTrigger.dbc` row: `id` on `map`, centred on `(x, y, z)` with
    /// `radius` yards (the box columns zeroed).
    ///
    /// A seam, not a stub: an [`empty`] store has no triggers, so every `CMSG_AREATRIGGER` is the
    /// "unknown by DBC" refusal and a test of the range gate cannot tell a too-far trigger from a
    /// missing one. upstream: `AreaTriggerEntry` (`sAreaTriggerStore`).
    ///
    /// [`empty`]: Self::empty
    pub fn push_area_trigger(&mut self, id: u32, map: u32, at: (f32, f32, f32), radius: f32) {
        use wow_dbc::vanilla_tables::area_trigger::{AreaTriggerKey, AreaTriggerRow};
        use wow_dbc::vanilla_tables::map::MapKey;

        self.area_triggers.rows.push(AreaTriggerRow {
            id: AreaTriggerKey::new(id),
            map: MapKey::new(map),
            location_x: at.0,
            location_y: at.1,
            location_z: at.2,
            radius,
            box_length: 0.0,
            box_width: 0.0,
            box_height: 0.0,
            box_yaw: 0.0,
        });
    }

    /// Adds one `WMOAreaTable.dbc` row — a `(rootId, adtId, groupId)` triple and the area it names —
    /// and rebuilds the triple index [`wmo_area`] reads.
    ///
    /// A seam, not a stub: an [`empty`] store has no WMO rows, so a building interior resolves to
    /// nothing and the area lookup silently falls through to the flat ADT grid — exactly the
    /// pre-port behaviour a test of the WMO arm must be able to tell itself apart from.
    /// upstream: `WMOAreaTableEntry` (`sWMOAreaTableStore` + `sWMOAreaInfoByTripple`).
    ///
    /// [`wmo_area`]: Self::wmo_area
    /// [`empty`]: Self::empty
    pub fn push_wmo_area(&mut self, root_id: u32, adt_id: u32, group_id: i32, area: u32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        use wow_dbc::vanilla_tables::sound_ambience::SoundAmbienceKey;
        use wow_dbc::vanilla_tables::sound_provider_preferences::SoundProviderPreferencesKey;
        use wow_dbc::vanilla_tables::wmo_area_table::{WMOAreaTableKey, WMOAreaTableRow};
        use wow_dbc::vanilla_tables::zone_intro_music_table::ZoneIntroMusicTableKey;
        use wow_dbc::vanilla_tables::zone_music::ZoneMusicKey;

        let id = u32::try_from(self.wmo_area_tables.rows.len()).unwrap_or(0) + 1;
        self.wmo_area_tables.rows.push(WMOAreaTableRow {
            id: WMOAreaTableKey::new(id),
            wmo_id: root_id,
            name_set_id: adt_id,
            wmo_group_id: group_id,
            sound_provider_preferences: SoundProviderPreferencesKey::new(0),
            sound_provider_preferences_underwater: SoundProviderPreferencesKey::new(0),
            sound_ambience: SoundAmbienceKey::new(0),
            zone_music: ZoneMusicKey::new(0),
            zone_intro_music: ZoneIntroMusicTableKey::new(0),
            flags: 0,
            area_table: AreaTableKey::new(area),
            name: LocalizedString::default(),
        });
        // The lookup reads the index, never the rows, so the two must move together.
        self.wmo_area_by_triple = build_wmo_area_index(&self.wmo_area_tables);
    }

    /// Adds one `LiquidType.dbc` row: the entry id a WMO's `MLIQ` chunk (or the `.map` liquid grid)
    /// names, and the `Type` bit index [`liquid_flag_index`](Self::liquid_flag_index) answers with.
    ///
    /// A seam, not a stub: without a row, a liquid entry resolves to no flag at all and the caller
    /// treats the volume as absent — the same answer upstream's failed `LookupEntry` produces. The
    /// vanilla client ships exactly five rows, so a test that needs lava needs one of them.
    ///
    /// upstream: `LiquidTypeEntry` (`sLiquidTypeStore`).
    pub fn push_liquid_type(&mut self, entry: u32, flag_index: u8) {
        self.push_liquid_type_with_spell(entry, flag_index, 0);
    }

    /// [`push_liquid_type`](Self::push_liquid_type) with the row's `SpellId` — the aura a player in
    /// that liquid carries (Naxxramas slime, entry 21, names 28801). upstream: `LiquidTypeEntry::SpellId`.
    pub fn push_liquid_type_with_spell(&mut self, entry: u32, flag_index: u8, spell: u32) {
        use wow_dbc::vanilla_tables::liquid_type::LiquidTypeRow;
        use wow_dbc::vanilla_tables::spell::SpellKey;
        use wow_world_base::vanilla::OceanType;

        let Ok(ty) = OceanType::try_from(flag_index) else {
            tracing::warn!(
                entry,
                flag_index,
                "no LiquidType.dbc Type has this bit index"
            );
            return;
        };
        self.liquid_types.rows.push(LiquidTypeRow {
            id: LiquidTypeKey::new(entry),
            name: String::new(),
            ty,
            spell: SpellKey::new(spell),
        });
    }

    /// Adds one `Map.dbc` row carrying only the two columns callers read back — the `InstanceType`
    /// (`0` continent, `1` dungeon, `2` raid, `3` battleground) and the battleground flag. Every
    /// other column is left at its zero/empty value.
    ///
    /// A seam, not a stub: an [`empty`] store has no maps at all, so [`map_instance_type`] answers
    /// `None` and every instanceable-map gate (the per-hour new-instance throttle, the dungeon
    /// leash, the battleground arms) silently reads "continent" — indistinguishable from the gate
    /// being absent. upstream: `MapEntry` (`sMapStore`).
    ///
    /// # Panics
    /// If `instance_type` is not a valid `Map.dbc` `InstanceType` (`0..=3`).
    ///
    /// [`map_instance_type`]: Self::map_instance_type
    /// [`empty`]: Self::empty
    pub fn push_map(&mut self, map: u32, instance_type: u8, battleground: bool) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        use wow_dbc::vanilla_tables::loading_screens::LoadingScreensKey;
        use wow_dbc::vanilla_tables::map::{MapKey, MapRow};

        self.maps.rows.push(MapRow {
            id: MapKey::new(map),
            internal_name: String::new(),
            // Built by number, not by name: the `InstanceType` enum lives in `wow_world_base`,
            // which this crate reaches only through `wow_dbc`.
            instance_type: TryFrom::try_from(instance_type)
                .expect("instance_type is a valid Map.dbc InstanceType (0..=3)"),
            battleground,
            map_name: LocalizedString::default(),
            min_level: 0,
            max_level: 0,
            max_players: 0,
            unknown: [0; 3],
            area_table: AreaTableKey::new(0),
            map_description_horde: LocalizedString::default(),
            map_description_alliance: LocalizedString::default(),
            loading_screen: LoadingScreensKey::new(0),
            raid_offset: 0,
            unknown_2: [0; 2],
        });
    }

    /// Adds one `CinematicSequences.dbc` row naming `camera` in its first (and only populated)
    /// camera slot.
    ///
    /// A seam, not a stub: [`sequence_camera`] answers `None` on an [`empty`] store, which is
    /// "the client does not know this cinematic" — and the server-side camera follow is armed only
    /// for sequences it does know, so without a row nothing downstream of the trigger can be
    /// observed at all. upstream: `CinematicSequencesEntry` (`sCinematicSequencesStore`).
    ///
    /// [`sequence_camera`]: Self::sequence_camera
    /// [`empty`]: Self::empty
    pub fn push_cinematic_sequence(&mut self, sequence: u32, camera: u32) {
        use wow_dbc::vanilla_tables::cinematic_sequences::CinematicSequencesRow;
        use wow_dbc::vanilla_tables::sound_entries::SoundEntriesKey;

        self.cinematic_sequences.rows.push(CinematicSequencesRow {
            id: CinematicSequencesKey::new(sequence),
            sound_entry: SoundEntriesKey::new(0),
            cinematic_camera_1: [camera, 0, 0, 0, 0, 0, 0, 0],
        });
    }

    /// Adds one `CinematicCamera.dbc` row: the world origin and origin facing a camera model's
    /// spline is authored around, and the model file that spline lives in.
    ///
    /// A seam, not a stub: [`cinematic_camera`] answers `None` on an [`empty`] store, and the M2
    /// camera loader iterates these rows — with none, it loads nothing and there is no path to fly
    /// along. upstream: `CinematicCameraEntry` (`sCinematicCameraStore`).
    ///
    /// [`cinematic_camera`]: Self::cinematic_camera
    /// [`empty`]: Self::empty
    pub fn push_cinematic_camera(
        &mut self,
        camera: u32,
        model: &str,
        origin: (f32, f32, f32),
        facing: f32,
    ) {
        use wow_dbc::vanilla_tables::cinematic_camera::CinematicCameraRow;
        use wow_dbc::vanilla_tables::sound_entries::SoundEntriesKey;

        self.cinematic_cameras.rows.push(CinematicCameraRow {
            id: CinematicCameraKey::new(camera),
            model: model.to_owned(),
            sound_entry: SoundEntriesKey::new(0),
            location_x: origin.0,
            location_y: origin.1,
            location_z: origin.2,
            rotation: facing,
        });
    }

    /// Adds one `TaxiNodes.dbc` row: a flight master stop with a position and a per-team mount.
    ///
    /// A seam, not a stub: an [`empty`] store has no flight network at all, so every routing,
    /// trimming and boarding gate answers "no such node" and a test written against them never
    /// reaches the behaviour it means to pin. upstream: `TaxiNodesEntry` (`sTaxiNodesStore`).
    ///
    /// [`empty`]: Self::empty
    pub fn push_taxi_node(
        &mut self,
        node: u32,
        map: u32,
        position: (f32, f32, f32),
        mounts: [u32; 2],
    ) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::map::MapKey;
        use wow_dbc::vanilla_tables::taxi_nodes::{TaxiNodesKey, TaxiNodesRow};

        self.taxi_nodes.rows.push(TaxiNodesRow {
            id: TaxiNodesKey::new(node),
            map: MapKey::new(map),
            location_x: position.0,
            location_y: position.1,
            location_z: position.2,
            name: LocalizedString::default(),
            mount_creature_display_info: mounts,
        });
    }

    /// Adds one `TaxiPath.dbc` row: a flight route between two nodes and its fare.
    /// upstream: `TaxiPathEntry` (`sTaxiPathStore`).
    pub fn push_taxi_path(&mut self, path: u32, from: u32, to: u32, cost: i32) {
        use wow_dbc::vanilla_tables::taxi_nodes::TaxiNodesKey;
        use wow_dbc::vanilla_tables::taxi_path::{TaxiPathKey, TaxiPathRow};

        self.taxi_paths.rows.push(TaxiPathRow {
            id: TaxiPathKey::new(path),
            source_taxi_node: TaxiNodesKey::new(from),
            destination_taxi_node: TaxiNodesKey::new(to),
            cost,
        });
    }

    /// Adds one `TaxiPathNode.dbc` waypoint to a flight path, at `index` within that path.
    /// upstream: `TaxiPathNodeEntry` (`sTaxiPathNodesByPath`).
    pub fn push_taxi_path_node(
        &mut self,
        path: u32,
        index: u32,
        map: u32,
        position: (f32, f32, f32),
    ) {
        use wow_dbc::vanilla_tables::map::MapKey;
        use wow_dbc::vanilla_tables::taxi_path::TaxiPathKey;
        use wow_dbc::vanilla_tables::taxi_path_node::{TaxiPathNodeKey, TaxiPathNodeRow};

        let id = u32::try_from(self.taxi_path_nodes.rows.len()).unwrap_or(0) + 1;
        self.taxi_path_nodes.rows.push(TaxiPathNodeRow {
            id: TaxiPathNodeKey::new(id),
            taxi_path: TaxiPathKey::new(path),
            node_index: i32::try_from(index).unwrap_or(0),
            map: MapKey::new(map),
            location_x: position.0,
            location_y: position.1,
            location_z: position.2,
            flags: 0,
            delay: 0,
        });
    }

    /// Whether a shapeshift form forbids its wearer using their equipped weapon — the flag that
    /// keeps a cat/bear druid grinding out Feral Combat instead of the mace they happen to be
    /// holding. `0` (no form) is never a form, so it answers `false`; so does a form with no row.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::IsNoWeaponShapeShift` —
    /// `entry->flags1 & SHAPESHIFT_FLAG_DONT_USE_WEAPON`.
    #[must_use]
    pub fn form_forbids_weapon(&self, form: u8) -> bool {
        /// `SHAPESHIFT_FLAG_DONT_USE_WEAPON`. upstream: SharedDefines.h:1716.
        const DONT_USE_WEAPON: i32 = 0x0000_0010;
        if form == 0 {
            return false;
        }
        self.spell_shapeshift_forms
            .rows
            .iter()
            .find(|row| row.id == SpellShapeshiftFormKey::new(u32::from(form)))
            .is_some_and(|row| row.flags & DONT_USE_WEAPON != 0)
    }

    /// A shapeshift form's `flags1` word (`SHAPESHIFT_FLAG_*`), or `None` when the form has no
    /// `SpellShapeshiftForm.dbc` row. `0` (no form) has no row either, so it answers `None` —
    /// callers that gate on being shapeshifted check the form first.
    ///
    /// A missing row is *not* the same as "no flags": upstream's
    /// `if (SpellShapeshiftFormEntry const* entry = LookupEntry(form)) … else return false;`
    /// treats an unknown form as the most restrictive case, so the distinction has to survive.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::CanUseNow` /
    /// classic/src/game/Entities/Unit.cpp `Unit::IsShapeShifted` — `sSpellShapeshiftFormStore`.
    #[must_use]
    pub fn shapeshift_form_flags(&self, form: u8) -> Option<i32> {
        if form == 0 {
            return None;
        }
        self.spell_shapeshift_forms
            .rows
            .iter()
            .find(|row| row.id == SpellShapeshiftFormKey::new(u32::from(form)))
            .map(|row| row.flags)
    }

    /// Adds one `SpellShapeshiftForm.dbc` row so [`form_forbids_weapon`] can answer for it.
    ///
    /// A seam, not a stub: [`Dbc::empty`] holds no forms at all, so every form answers `false` and a
    /// test written against the weapon-forbidding gate passes without ever reaching it.
    ///
    /// [`form_forbids_weapon`]: Self::form_forbids_weapon
    pub fn push_spell_shapeshift_form(&mut self, form: u8, flags: i32) {
        use wow_dbc::vanilla_tables::spell_icon::SpellIconKey;
        use wow_dbc::vanilla_tables::spell_shapeshift_form::SpellShapeshiftFormRow;

        self.spell_shapeshift_forms
            .rows
            .push(SpellShapeshiftFormRow {
                id: SpellShapeshiftFormKey::new(u32::from(form)),
                bonus_action_bar: 0,
                name: wow_dbc::LocalizedString::default(),
                flags,
                creature_type: 0,
                spell_icon: SpellIconKey::new(0),
            });
    }

    /// Adds one `SpellCastTimes.dbc` row so [`spell_cast_ms_at`] answers `base` for
    /// `casting_time_index`, whatever the caster's level.
    ///
    /// A seam, not a stub: [`spell_cast_ms_at`] answers `0` on an [`empty`] store, which every caster
    /// path reads as "instant" — so a cast bar, and everything gated on one being in flight
    /// (`Unit::IsNonMeleeSpellCasted`), is unreachable and a test written against it passes
    /// without exercising the branch. upstream: `SpellCastTimesEntry` (`sSpellCastTimesStore`).
    ///
    /// [`spell_cast_ms_at`]: Self::spell_cast_ms_at
    /// [`empty`]: Self::empty
    pub fn push_spell_cast_time(&mut self, casting_time_index: u32, base: i32) {
        use wow_dbc::vanilla_tables::spell_cast_times::SpellCastTimesRow;

        self.spell_cast_times.rows.push(SpellCastTimesRow {
            id: SpellCastTimesKey::new(casting_time_index),
            base,
            per_level_increase: 0,
            minimum: base,
        });
    }

    /// Whether spell cooldown category `category` is flagged
    /// `SpellCategoryFlags::CooldownIsGlobal`: a cooldown started in it holds every spell of its
    /// caster, not only the category's. A category with no row is not.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `CooldownContainer::AddCooldown`
    /// (:3108-3114) over classic/src/game/Spells/SpellDefines.h `SpellCategoryFlags` (:480)
    #[must_use]
    pub fn spell_category_cooldown_is_global(&self, category: u32) -> bool {
        /// `SpellCategoryFlags::CooldownIsGlobal`.
        const COOLDOWN_IS_GLOBAL: i32 = 0x2;
        self.spell_categories
            .rows
            .iter()
            .find(|row| row.id == SpellCategoryKey::new(category))
            .is_some_and(|row| row.flags & COOLDOWN_IS_GLOBAL != 0)
    }

    /// Adds one `SpellCategory.dbc` row. Test seam: [`Dbc::empty`] holds no category, so no
    /// category's cooldown is global. upstream: `SpellCategoryEntry` (`sSpellCategory`).
    pub fn push_spell_category(&mut self, category: u32, flags: i32) {
        use wow_dbc::vanilla_tables::spell_category::SpellCategoryRow;

        self.spell_categories.rows.push(SpellCategoryRow {
            id: SpellCategoryKey::new(category),
            flags,
        });
    }

    /// Adds one `SpellCastTimes.dbc` row with its per-level growth and floor, for
    /// [`spell_cast_ms_at`](Self::spell_cast_ms_at). The same seam as
    /// [`push_spell_cast_time`](Self::push_spell_cast_time), for the rows whose cast time scales.
    pub fn push_scaled_spell_cast_time(
        &mut self,
        casting_time_index: u32,
        base: i32,
        per_level_increase: i32,
        minimum: i32,
    ) {
        use wow_dbc::vanilla_tables::spell_cast_times::SpellCastTimesRow;

        self.spell_cast_times.rows.push(SpellCastTimesRow {
            id: SpellCastTimesKey::new(casting_time_index),
            base,
            per_level_increase,
            minimum,
        });
    }

    /// Adds one `SpellRadius.dbc` row carrying the only field this crate reads back
    /// ([`spell_radius`]). Test seam: [`Dbc::empty`] answers `0.0` for every index, which sends an
    /// area spell down its radius-less fallback and makes a radius assertion pass for the wrong
    /// reason.
    pub fn push_spell_radius(&mut self, radius_index: u32, radius: f32) {
        use wow_dbc::vanilla_tables::spell_radius::SpellRadiusRow;

        self.spell_radii.rows.push(SpellRadiusRow {
            id: SpellRadiusKey::new(radius_index),
            radius,
            radius_per_level: 0.0,
            radius_max: radius,
        });
    }

    /// Adds one `SpellRange.dbc` row carrying only the two distances this crate reads back
    /// ([`spell_range_min`], [`spell_range_max`]).
    ///
    /// A seam, not a stub: [`spell_range_max`] answers `0.0` on an [`empty`] store, so every
    /// range-scoped search collapses to "same spot" — a fixture whose units all sit at the origin
    /// then passes whatever radius the code under test picked, including none.
    /// upstream: `SpellRangeEntry` (`sSpellRangeStore`).
    ///
    /// [`spell_range_min`]: Self::spell_range_min
    /// [`spell_range_max`]: Self::spell_range_max
    /// [`empty`]: Self::empty
    pub fn push_spell_range(&mut self, range_index: u32, range_min: f32, range_max: f32) {
        self.push_spell_range_flagged(range_index, range_min, range_max, 0);
    }

    /// [`push_spell_range`] with the row's `Flags` word too, for the one behaviour that reads it
    /// ([`spell_range_is_melee`]). Only index 2 carries a non-zero `Flags` in the 1.12 table, so
    /// the flagless [`push_spell_range`] stays the right fixture for every other range.
    ///
    /// upstream: `SpellRangeEntry::Flags` (`sSpellRangeStore`).
    ///
    /// [`push_spell_range`]: Self::push_spell_range
    /// [`spell_range_is_melee`]: Self::spell_range_is_melee
    pub fn push_spell_range_flagged(
        &mut self,
        range_index: u32,
        range_min: f32,
        range_max: f32,
        flags: i32,
    ) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::spell_range::SpellRangeRow;

        self.spell_ranges.rows.push(SpellRangeRow {
            id: SpellRangeKey::new(range_index),
            range_min,
            range_max,
            flags,
            display_name: LocalizedString::default(),
            display_name_short: LocalizedString::default(),
        });
    }

    /// Adds one `TalentTab.dbc` row carrying only the class mask this crate reads back
    /// ([`talent_tab_class_mask`]).
    ///
    /// A seam, not a stub: an [`empty`] store answers `0` for every tab, which is indistinguishable
    /// from "no class may spend points here" — so every class-gated talent walk (the
    /// `IsSpellLearnToSpell` parent scan, the spent-point sweeps) silently skips every talent and a
    /// test written against it passes without exercising the branch.
    ///
    /// [`talent_tab_class_mask`]: Self::talent_tab_class_mask
    /// [`empty`]: Self::empty
    pub fn push_talent_tab(&mut self, tab: u32, class_mask: u32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
        use wow_dbc::vanilla_tables::chr_races::ChrRacesKey as RaceMaskKey;
        use wow_dbc::vanilla_tables::spell_icon::SpellIconKey;
        use wow_dbc::vanilla_tables::talent_tab::{TalentTabKey, TalentTabRow};

        self.talent_tabs.rows.push(TalentTabRow {
            id: TalentTabKey::new(tab),
            name: LocalizedString::default(),
            spell_icon: SpellIconKey::new(0),
            race_mask: RaceMaskKey::new(0),
            class_mask: ChrClassesKey::new(class_mask),
            order_index: 0,
            background_file: String::new(),
        });
    }

    /// Adds a `SkillLine.dbc` row to an [`empty`] table, so a test can exercise the login skill
    /// normalisation without an extracted client.
    ///
    /// `category` is the `SkillCategory` the whole range classification turns on
    /// (6 weapon, 7 class, 8 armor, 9 secondary, 10 languages, 11 profession — see
    /// [`skill_range`]). **A `Dbc` with no skill lines answers [`SkillRange::None`] and
    /// [`skill_line_exists`] `false` for every id**, which is indistinguishable from a genuinely
    /// unknown skill: a normalisation test written against [`empty`] would take the
    /// unknown-line branch for every row and pass without exercising anything.
    ///
    /// [`empty`]: Self::empty
    /// [`skill_range`]: Self::skill_range
    /// [`skill_line_exists`]: Self::skill_line_exists
    pub fn push_skill_line(&mut self, skill: u16, category: u32) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::skill_costs_data::SkillCostsDataKey;
        use wow_dbc::vanilla_tables::skill_line::{SkillLineKey, SkillLineRow};
        use wow_dbc::vanilla_tables::skill_line_category::SkillLineCategoryKey;
        use wow_dbc::vanilla_tables::spell_icon::SpellIconKey;

        self.skill_lines.rows.push(SkillLineRow {
            id: SkillLineKey::new(u32::from(skill)),
            category: SkillLineCategoryKey::new(category),
            skill_costs: SkillCostsDataKey::new(0),
            display_name: LocalizedString::default(),
            description: LocalizedString::default(),
            spell_icon: SpellIconKey::new(0),
        });
    }

    /// Adds a `SkillLineAbility.dbc` row tying `spell` to `skill`, every other column zero — the
    /// link `Player::GetSpellRank` follows to rank a profession spell by the player's skill.
    ///
    /// A seam, not a stub: an [`empty`] store ties no spell to any skill, so every spell ranks at 0.
    /// upstream: `SkillLineAbilityEntry` (`sSkillLineAbilityStore`).
    ///
    /// [`empty`]: Self::empty
    pub fn push_skill_line_ability(&mut self, spell: u32, skill: u16) {
        use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
        use wow_dbc::vanilla_tables::skill_line::SkillLineKey;
        use wow_dbc::vanilla_tables::skill_line_ability::{
            SkillLineAbilityKey, SkillLineAbilityRow,
        };
        use wow_dbc::vanilla_tables::spell::SpellKey;
        let id = u32::try_from(self.skill_line_abilities.rows.len()).unwrap_or(u32::MAX) + 1;
        self.skill_line_abilities.rows.push(SkillLineAbilityRow {
            id: SkillLineAbilityKey::new(id),
            skill_line: SkillLineKey::new(u32::from(skill)),
            spell: SpellKey::new(spell),
            race_mask: ChrRacesKey::new(0),
            class_mask: ChrClassesKey::new(0),
            exclude_race: ChrRacesKey::new(0),
            exclude_class: ChrClassesKey::new(0),
            superseded_by: SpellKey::new(0),
            acquire_method: 0,
            trivial_skill_line_rank_high: 0,
            trivial_skill_line_rank_low: 0,
            character_points: [0; 2],
            num_skills_up: 0,
            unknown_padding: 0,
        });
    }

    /// Adds a `SkillLineAbility.dbc` row tying `spell` to `skill` with its true
    /// `AcquireMethod` (`learnOnGetSkill`; `0` = trainer-taught, `1`/`2` = taught on getting the
    /// skill) and `MinSkillLineRank` (`req_skill_value`) columns set, race and class masks zero
    /// (every race and class) — the rows [`skill_abilities`] and [`skill_trained_spells`] read.
    ///
    /// The plain [`push_skill_line_ability`] leaves `AcquireMethod` at zero, so a fixture built
    /// with it has no auto-taught spell at all and a skill-training test passes vacuously.
    /// Written through the `wow_dbc` names the shifted 1.12.1 columns land in (see
    /// `ability_acquire_method` / `ability_min_skill_rank`).
    ///
    /// [`skill_abilities`]: Self::skill_abilities
    /// [`skill_trained_spells`]: Self::skill_trained_spells
    /// [`push_skill_line_ability`]: Self::push_skill_line_ability
    pub fn push_skill_line_ability_acquired(
        &mut self,
        spell: u32,
        skill: u16,
        acquire_method: i32,
        required: u32,
    ) {
        use wow_dbc::vanilla_tables::spell::SpellKey;
        self.push_skill_line_ability(spell, skill);
        if let Some(row) = self.skill_line_abilities.rows.last_mut() {
            row.trivial_skill_line_rank_high = acquire_method;
            row.superseded_by = SpellKey::new(required);
        }
    }

    /// Adds a `Lock.dbc` row whose first slot is a **skill** way requiring `value` of `lock_type`
    /// (`1` = Lockpicking, `2` = Herbalism, `3` = Mining, `19` = Fishing), the shape
    /// [`lock_ways`] returns as [`LockWay::Skill`].
    ///
    /// A lock id absent from this table has **no ways at all**, and every skill gate reads an empty
    /// way list as "nothing to check here" and admits the caster — so a fixture that forgets to
    /// seed the lock passes whether the gate exists or not. Seed the lock the object points at.
    ///
    /// [`lock_ways`]: Self::lock_ways
    pub fn push_lock(&mut self, lock_id: u32, lock_type: u32, value: i32) {
        use wow_dbc::vanilla_tables::lock::LockRow;
        use wow_world_base::vanilla::LockType;

        let mut ty = [LockType::None; 8];
        let mut property = [0_u32; 8];
        let mut required_skill = [0_i32; 8];
        // `LOCK_KEY_SKILL`, which `lock_ways` reads as `LockType::as_int() == 2`.
        ty[0] = LockType::LocktypeReference;
        property[0] = lock_type;
        required_skill[0] = value;

        self.locks.rows.push(LockRow {
            id: LockKey::new(lock_id),
            ty,
            property,
            required_skill,
            action: [0; 8],
        });
    }

    /// Adds a `Lock.dbc` row whose only way is the **key item** `item` (`LOCK_KEY_ITEM`), the shape
    /// [`lock_ways`] returns as [`LockWay::Key`].
    ///
    /// [`lock_ways`]: Self::lock_ways
    pub fn push_key_lock(&mut self, lock_id: u32, item: u32) {
        use wow_dbc::vanilla_tables::lock::LockRow;
        use wow_world_base::vanilla::LockType;

        let mut ty = [LockType::None; 8];
        let mut property = [0_u32; 8];
        ty[0] = LockType::ItemRequired;
        property[0] = item;

        self.locks.rows.push(LockRow {
            id: LockKey::new(lock_id),
            ty,
            property,
            required_skill: [0; 8],
            action: [0; 8],
        });
    }

    /// Adds a `SkillRaceClassInfo.dbc` row, the table [`skill_login_bounds`] and
    /// [`skill_is_maximized`] walk.
    ///
    /// **Both masks must be given explicitly.** A `0` mask means *wildcard, matches everybody* in
    /// every one of these walks, so a fixture that leaves them at their default passes even with the
    /// race/class filter deleted — the maximization is applied to a character the row does not
    /// cover. `flags` likewise: `0x010` is `SKILL_FLAG_MAXIMIZED` and `0x400` is
    /// `SKILL_FLAG_DISPLAY_AS_MONO`, and a fixture with `flags: 0` cannot exercise either arm.
    ///
    /// [`skill_login_bounds`]: Self::skill_login_bounds
    /// [`skill_is_maximized`]: Self::skill_is_maximized
    pub fn push_skill_race_class_info(
        &mut self,
        skill: u16,
        race_mask: u32,
        class_mask: u32,
        flags: i32,
        skill_tier: u32,
    ) {
        use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
        use wow_dbc::vanilla_tables::chr_races::ChrRacesKey;
        use wow_dbc::vanilla_tables::skill_costs_data::SkillCostsDataKey;
        use wow_dbc::vanilla_tables::skill_line::SkillLineKey;
        use wow_dbc::vanilla_tables::skill_race_class_info::{
            SkillRaceClassInfoKey, SkillRaceClassInfoRow,
        };
        use wow_dbc::vanilla_tables::skill_tiers::SkillTiersKey;

        let id = u32::try_from(self.skill_race_class_infos.rows.len() + 1).unwrap_or(1);
        self.skill_race_class_infos
            .rows
            .push(SkillRaceClassInfoRow {
                id: SkillRaceClassInfoKey::new(id),
                skill_line: SkillLineKey::new(u32::from(skill)),
                race_mask: ChrRacesKey::new(race_mask),
                class_mask: ChrClassesKey::new(class_mask),
                flags,
                min_level: 0,
                skill_tier: SkillTiersKey::new(skill_tier),
                skill_cost: SkillCostsDataKey::new(0),
            });
    }

    /// The model scale a creature with `display_id` renders at — `CreatureDisplayInfo.dbc`'s
    /// `creature_model_scale`. Used to resolve a `creature_template.scale` of 0 to the model's
    /// intrinsic size: many models (spiders especially) carry a sub-1.0 scale here, so defaulting a
    /// zero template scale to 1.0 renders them oversized. Returns `1.0` for an unknown display id or
    /// a non-positive stored scale (never an invisible zero). upstream:
    /// `ObjectMgr::LoadCreatureTemplates` setting `cInfo->Scale = displayScaleEntry->scale` when
    /// `cInfo->Scale <= 0`.
    #[must_use]
    pub fn display_scale(&self, display_id: u32) -> f32 {
        use wow_dbc::Indexable;
        self.creature_display_info
            .get(display_id)
            .map(|row| row.creature_model_scale)
            .filter(|&scale| scale > 0.0)
            .unwrap_or(1.0)
    }

    /// Whether `CreatureDisplayInfo.dbc` has a row for `display_id`.
    /// upstream: `sCreatureDisplayInfoStore.LookupEntry(displayid)`
    #[must_use]
    pub fn has_creature_display(&self, display_id: u32) -> bool {
        use wow_dbc::Indexable;
        self.creature_display_info.get(display_id).is_some()
    }

    /// The size a unit wearing `display_id` renders at natively: the display row's
    /// `creature_model_scale` times the `model_scale` of the `CreatureModelData` row it points at.
    /// Both factors are load-bearing for players — Tauren male gets its 1.35 from the display row,
    /// Tauren female its 1.25 from the model row, and gnomes of either gender 1.15 from the display
    /// row — so a player sized on only one of them is still wrong. Every other 1.12 player model is
    /// 1.0 on both. A missing or non-positive factor falls back to `1.0`, never an invisible zero.
    /// upstream: `Player::GetNativeScale` / `Player::InitDisplayIds` computing
    /// `displayInfo->scale * modelData->Scale` (`classic/src/game/Entities/Player.cpp`).
    #[must_use]
    pub fn native_scale(&self, display_id: u32) -> f32 {
        use wow_dbc::Indexable;
        let Some(display) = self.creature_display_info.get(display_id) else {
            return 1.0;
        };
        let model_scale = self
            .creature_model_data
            .get(display.model)
            .map(|row| row.model_scale)
            .filter(|&scale| scale > 0.0)
            .unwrap_or(1.0);
        let display_scale = if display.creature_model_scale > 0.0 {
            display.creature_model_scale
        } else {
            1.0
        };
        display_scale * model_scale
    }

    /// The `CollisionWidth` of the `CreatureModelData` row `display_id`'s display points at, or `0`
    /// for an unknown display or model (the caller's cue to fall back to the default width).
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCollisionWidth` (:11981-11986,
    /// `modelData->CollisionWidth` of `GetNativeDisplayId()`'s model)
    #[must_use]
    pub fn model_collision_width(&self, display_id: u32) -> f32 {
        use wow_dbc::Indexable;
        self.creature_display_info
            .get(display_id)
            .and_then(|display| self.creature_model_data.get(display.model))
            .map_or(0.0, |model| model.collision_width)
    }

    /// The `CollisionHeight` of the `CreatureModelData` row `display_id`'s display points at, or `0`
    /// for an unknown display or model (the caller's cue to fall back to the default height).
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCollisionHeight` (:11951-11957,
    /// `modelData->CollisionHeight` of `GetNativeDisplayId()`'s model)
    #[must_use]
    pub fn model_collision_height(&self, display_id: u32) -> f32 {
        use wow_dbc::Indexable;
        self.creature_display_info
            .get(display_id)
            .and_then(|display| self.creature_model_data.get(display.model))
            .map_or(0.0, |model| model.collision_height)
    }

    /// The emote animation a `/`-text-emote plays — `EmotesText.dbc[text_emote].emote`
    /// (the cmangos `EmotesTextEntry::textid`). Returns `None` for an unknown text-emote id.
    /// The caller suppresses the four non-animating state emotes
    /// (`EMOTE_STATE_SLEEP`/`SIT`/`KNEEL`, `EMOTE_ONESHOT_NONE`), like `HandleTextEmoteOpcode`.
    ///
    /// upstream: `sEmotesTextStore.LookupEntry(text_emote)->textid`.
    #[must_use]
    pub fn emote_text_anim(&self, text_emote: u32) -> Option<u32> {
        use wow_dbc::Indexable;
        self.emotes_text.get(text_emote).map(|row| row.emote.id)
    }

    /// An emote's `EmoteType` (`Emotes.dbc` `m_EmoteSpecProc`): `0` a one-shot command, `1`/`2` a
    /// looping state. `None` for an id the table does not know.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `EmotesEntry::EmoteType`
    #[must_use]
    pub fn emote_type(&self, emote: u32) -> Option<u8> {
        use wow_dbc::Indexable;
        self.emotes.get(emote).map(|row| row.spec_proc.as_int())
    }

    /// Adds one `Emotes.dbc` row with the given `EmoteType` (`0` command, `1` loop, `2` loop with
    /// sound) — the seam for [`emote_type`](Self::emote_type), which answers `None` on an empty
    /// store.
    ///
    /// # Panics
    /// When `emote_type` is not one of the three `EmoteSpecProc` values.
    pub fn push_emote(&mut self, emote: u32, emote_type: u8) {
        use wow_dbc::vanilla_tables::animation_data::AnimationDataKey;
        use wow_dbc::vanilla_tables::emotes::{EmotesKey, EmotesRow};
        use wow_dbc::vanilla_tables::sound_entries::SoundEntriesKey;
        use wow_world_base::vanilla::{EmoteFlags, EmoteSpecProc};

        self.emotes.rows.push(EmotesRow {
            id: EmotesKey::new(emote),
            emote_slash_command: String::new(),
            animation_data: AnimationDataKey::new(0),
            flags: EmoteFlags::new(0),
            spec_proc: EmoteSpecProc::from_int(emote_type).expect("an EmoteSpecProc value"),
            emote_spec_proc_param: 0,
            event_sound_entry: SoundEntriesKey::new(0),
        });
    }

    /// The waypoints of one taxi path, ordered by node index — flight routes and the
    /// `MO_TRANSPORT` boat/zeppelin loops reference these by `gameobject_template.data0`.
    ///
    /// Returns `(map, x, y, z, action_flags, delay_seconds)` per node.
    ///
    /// upstream: `sTaxiPathNodesByPath`.
    #[must_use]
    pub fn taxi_path_nodes(&self, path: u32) -> Vec<(u32, f32, f32, f32, u32, u32)> {
        let mut nodes: Vec<_> = self
            .taxi_path_nodes
            .rows()
            .iter()
            .filter(|row| row.taxi_path.id == path)
            .collect();
        nodes.sort_by_key(|row| row.node_index);
        nodes
            .into_iter()
            .map(|row| {
                (
                    row.map.id,
                    row.location_x,
                    row.location_y,
                    row.location_z,
                    row.flags.unsigned_abs(),
                    row.delay.unsigned_abs(),
                )
            })
            .collect()
    }

    /// The waypoints of one taxi path in flight order, carrying the per-path waypoint index the
    /// flight-chain trimmer and the resume marker are expressed in. The richer sibling of
    /// [`Self::taxi_path_nodes`], which the transport loader uses for its own tuple shape.
    ///
    /// upstream: `sTaxiPathNodesByPath[path]`.
    #[must_use]
    pub fn taxi_waypoints(&self, path: u32) -> Vec<TaxiWaypoint> {
        let mut rows: Vec<_> = self
            .taxi_path_nodes
            .rows()
            .iter()
            .filter(|row| row.taxi_path.id == path)
            .collect();
        rows.sort_by_key(|row| row.node_index);
        rows.into_iter()
            .map(|row| TaxiWaypoint {
                index: row.node_index.unsigned_abs(),
                path,
                map: row.map.id,
                x: row.location_x,
                y: row.location_y,
                z: row.location_z,
            })
            .collect()
    }

    /// A flight path's endpoints and fare: `(source node, destination node, copper cost)`.
    /// upstream: `sTaxiPathStore.LookupEntry(pathID)` (`TaxiPathEntry::from`/`to`/`price`).
    #[must_use]
    pub fn taxi_path_entry(&self, path: u32) -> Option<(u32, u32, u32)> {
        self.taxi_paths
            .rows()
            .iter()
            .find(|row| row.id.id == path)
            .map(|row| {
                (
                    row.source_taxi_node.id,
                    row.destination_taxi_node.id,
                    row.cost.unsigned_abs(),
                )
            })
    }

    /// The taxi node nearest to a position on `map` that the player's team can use
    /// (a node belongs to the network only if it has a mount for the team). Node ids are
    /// 1-based; the taximask bit for node `i` is bit `i - 1`.
    ///
    /// upstream: `ObjectMgr::GetNearestTaxiNode`.
    #[must_use]
    pub fn nearest_taxi_node(
        &self,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
        alliance: bool,
    ) -> Option<u32> {
        let team = usize::from(alliance); // MountCreatureID[1] = alliance, [0] = horde
        self.taxi_nodes
            .rows()
            .iter()
            .filter(|node| {
                node.map.id == map
                    && node
                        .mount_creature_display_info
                        .get(team)
                        .is_some_and(|&mount| mount != 0)
            })
            .min_by(|a, b| {
                let da = (a.location_x - x).powi(2)
                    + (a.location_y - y).powi(2)
                    + (a.location_z - z).powi(2);
                let db = (b.location_x - x).powi(2)
                    + (b.location_y - y).powi(2)
                    + (b.location_z - z).powi(2);
                da.total_cmp(&db)
            })
            .map(|node| node.id.id)
    }

    /// Every taxi node that has a flight-master mount for `alliance`'s team, as `(node id, map id)`.
    /// upstream: the `TaxiNodes.dbc` scan in `PlayerbotFactory::InitTaxiNodes` (team is decided by a
    /// non-zero `MountCreatureID` slot).
    #[must_use]
    pub fn team_taxi_nodes(&self, alliance: bool) -> Vec<(u32, u32)> {
        let team = usize::from(alliance);
        self.taxi_nodes
            .rows()
            .iter()
            .filter(|row| {
                row.mount_creature_display_info
                    .get(team)
                    .copied()
                    .unwrap_or(0)
                    != 0
            })
            .map(|row| (row.id.id, row.map.id))
            .collect()
    }

    /// A taxi node's map and position. upstream: `sTaxiNodesStore`.
    #[must_use]
    pub fn taxi_node_position(&self, node: u32) -> Option<(u32, f32, f32, f32)> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::taxi_nodes::TaxiNodesKey;
        let row = self.taxi_nodes.get(TaxiNodesKey::new(node))?;
        Some((row.map.id, row.location_x, row.location_y, row.location_z))
    }

    /// The taxi mount CREATURE id at `node` for the team (its display id comes from
    /// `creature_template`). Falls back to the other team's entry when the requested team's slot is
    /// empty, so a one-team node still mounts a cross-faction rider.
    /// upstream: `ObjectMgr::GetTaxiMountDisplayId` (`MountCreatureID` team pick + zero-fallback).
    #[must_use]
    pub fn taxi_mount_creature(&self, node: u32, alliance: bool) -> Option<u32> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::taxi_nodes::TaxiNodesKey;
        let row = self.taxi_nodes.get(TaxiNodesKey::new(node))?;
        let team = usize::from(alliance);
        let pick = |idx: usize| {
            row.mount_creature_display_info
                .get(idx)
                .copied()
                .filter(|&m| m != 0)
        };
        pick(team).or_else(|| pick(1 - team))
    }

    /// The route from one taxi node to another: `(path id, copper cost)`.
    /// upstream: `ObjectMgr::GetTaxiPath` (`sTaxiPathSetBySource`).
    #[must_use]
    pub fn taxi_path(&self, from: u32, to: u32) -> Option<(u32, u32)> {
        self.taxi_paths
            .rows()
            .iter()
            .find(|row| row.source_taxi_node.id == from && row.destination_taxi_node.id == to)
            .map(|row| (row.id.id, row.cost.unsigned_abs()))
    }

    /// Every direct taxi edge as `(from_node, to_node, copper cost)` — the adjacency of the flight
    /// network, for route-finding. upstream: `sTaxiPathSetBySource`.
    #[must_use]
    pub fn taxi_edges(&self) -> Vec<(u32, u32, u32)> {
        self.taxi_paths
            .rows()
            .iter()
            .map(|row| {
                (
                    row.source_taxi_node.id,
                    row.destination_taxi_node.id,
                    row.cost.unsigned_abs(),
                )
            })
            .collect()
    }

    /// The taximask of every node that is part of the *walk-up* flight network: every
    /// `TaxiNodes.dbc` row whose outgoing paths are not all spell-only (a node reachable purely by
    /// `SPELL_EFFECT_SEND_TAXI` is not offerable at a flight master), plus every node with no
    /// outgoing path at all. This is what a taxi cheater's `SMSG_SHOWTAXINODES` carries instead of
    /// the character's own discovered mask — the cheat shows all nodes without learning any.
    ///
    /// `is_spell_path` answers "is this `TaxiPath.dbc` id the target of a `SPELL_EFFECT_SEND_TAXI`
    /// effect?" — the spell templates live outside this crate (they come from the database, not a
    /// DBC), so the predicate is supplied by the caller exactly as `best_talent_tab` takes
    /// `has_spell`.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` — the `sTaxiNodesMask`
    /// initialisation block ("include existing nodes that have at least single not spell base
    /// (scripted) path").
    #[must_use]
    pub fn taxi_network_mask(&self, is_spell_path: impl Fn(u32) -> bool) -> [u32; 8] {
        let mut mask = [0_u32; 8];
        for node in self.taxi_nodes.rows() {
            let id = node.id.id;
            if id == 0 {
                continue;
            }
            let mut outgoing = self
                .taxi_paths
                .rows()
                .iter()
                .filter(|row| row.source_taxi_node.id == id)
                .peekable();
            // A node that has outgoing paths only counts when at least one of them is a plain
            // flight rather than a scripted spell ride.
            if outgoing.peek().is_some() && !outgoing.any(|row| !is_spell_path(row.id.id)) {
                continue;
            }
            let bit = id - 1;
            if let Some(word) = mask.get_mut(usize::try_from(bit / 32).unwrap_or(usize::MAX)) {
                *word |= 1 << (bit % 32);
            }
        }
        mask
    }

    /// The race's starting taximask word (capital + hub bits, node-1-indexed).
    ///
    /// upstream: `ChrRacesEntry::startingTaxiMask` (column 14 — the typed crate labels it
    /// `unknown2`).
    #[must_use]
    pub fn starting_taxi_mask(&self, race: u8) -> u32 {
        self.races
            .get(ChrRacesKey::new(u32::from(race)))
            .map_or(0, |row| row.unknown2.unsigned_abs())
    }

    /// `(depositPercent, cutPercent)` of auction house `house_id`, or `None` for an id the table
    /// does not have. upstream: `AuctionHouseEntry::depositPercent`/`cutPercent`, read by
    /// `AuctionHouseMgr::GetAuctionDeposit` and `AuctionEntry::GetAuctionCut`.
    #[must_use]
    pub fn auction_house_rates(&self, house_id: u32) -> Option<(u32, u32)> {
        use wow_dbc::Indexable;
        self.auction_houses
            .get(AuctionHouseKey::new(house_id))
            .map(|row| {
                (
                    row.deposit_rate.unsigned_abs(),
                    row.consignment_rate.unsigned_abs(),
                )
            })
    }

    /// The copper price of buying bank bag slot number `slot` (1-based), or `None` past the
    /// last purchasable slot. upstream: `sBankBagSlotPricesStore` in `HandleBuyBankSlotOpcode`.
    #[must_use]
    pub fn bank_bag_slot_price(&self, slot: u32) -> Option<u32> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::bank_bag_slot_prices::BankBagSlotPricesKey;
        self.bank_bag_slot_prices
            .get(BankBagSlotPricesKey::new(slot))
            .map(|row| row.cost.unsigned_abs())
    }

    /// Adds one `BankBagSlotPrices.dbc` row: bank bag slot `slot` (1-based) costs `cost` copper.
    ///
    /// A seam, not a stub: an [`empty`] store prices no slot, so every purchase is the
    /// `FAILED_TOO_MANY` refusal and a test cannot reach the purchase itself.
    /// upstream: `BankBagSlotPricesEntry` (`sBankBagSlotPricesStore`).
    ///
    /// [`empty`]: Self::empty
    pub fn push_bank_bag_slot_price(&mut self, slot: u32, cost: i32) {
        use wow_dbc::vanilla_tables::bank_bag_slot_prices::{
            BankBagSlotPricesKey, BankBagSlotPricesRow,
        };
        self.bank_bag_slot_prices.rows.push(BankBagSlotPricesRow {
            id: BankBagSlotPricesKey::new(slot),
            cost,
        });
    }

    /// The food-type bitmask a pet `family` eats (`CreatureFamily.petFoodMask`), `0` when unknown.
    /// A food item is in the pet's diet when `1 << (item.FoodType - 1)` is set in this mask.
    ///
    /// **Column caveat.** `wow_dbc`'s `CreatureFamilyRow` names the 1.12 columns wrong: it reads
    /// field 5 as `pet_food_mask`, 6 as `pet_talent_type` and 7 as `category`. The reference's
    /// layout is `"nfifiiiissssssssxx"` with `uint32 skillLine[2]` at 5-6 and `petFoodMask` at 7,
    /// so the real mask is the field `wow_dbc` calls `category`; its `pet_food_mask` is
    /// `skillLine[0]`. Read against the shipped 1.12 `CreatureFamily.dbc`, field 5 gives Wolf 208
    /// and Bear 210 (their pet skill lines) where field 7 gives Wolf `1` (Meat) and Bear `63`
    /// (everything but raw) — the diets the game actually has. Taking the mis-named field made
    /// every pet refuse its real diet and accept the wrong one.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `CreatureFamilyEntry` (:249-259)
    /// + classic/src/game/Server/DBCfmt.h `CreatureFamilyfmt` (:36)
    #[must_use]
    pub fn pet_food_mask(&self, family: u32) -> u32 {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::creature_family::CreatureFamilyKey;
        self.creature_families
            .get(CreatureFamilyKey::new(family))
            .map_or(0, |row| row.category.unsigned_abs())
    }

    /// A pet family's display name (`CreatureFamily.Name[locale]`) in the realm's DBC locale —
    /// "Wolf", "Bear", "Imp". `None` for family `0` (a creature that belongs to no pet family),
    /// for an unknown family, and for a family whose name is blank in that locale, all three of
    /// which upstream answers with a null pointer.
    ///
    /// Unlike the three integer fields above, `wow_dbc`'s `name` really is the reference's
    /// `char* Name[8]`: the mis-named ints occupy fields 5-7 and the localized string block starts
    /// at field 8 in both layouts.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `GetPetName`
    #[must_use]
    pub fn pet_family_name(&self, family: u32, locale_slot: usize) -> Option<&str> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::creature_family::CreatureFamilyKey;
        // upstream: `if (!petfamily) return nullptr;`
        if family == 0 {
            return None;
        }
        let row = self.creature_families.get(CreatureFamilyKey::new(family))?;
        let name = locale_string(&row.name, locale_slot);
        (!name.is_empty()).then_some(name)
    }

    /// A spell's minimum range in yards (`SpellRange.dbc`), 0 when absent.
    #[must_use]
    pub fn spell_range_min(&self, range_index: u32) -> f32 {
        self.spell_ranges
            .get(SpellRangeKey::new(range_index))
            .map_or(0.0, |row| row.range_min)
    }

    /// The zone an area belongs to: the area's parent, or the area itself when it already
    /// is a zone. upstream: `WorldObject::GetZoneAndAreaId`.
    #[must_use]
    pub fn area_zone(&self, area: u32) -> u32 {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .map_or(area, |row| {
                if row.parent_area_table.id != 0 {
                    row.parent_area_table.id
                } else {
                    area
                }
            })
    }

    /// The `AreaTable.dbc` area a WMO group belongs to, given the `(rootId, adtId, groupId)` triple
    /// the vmap area probe yields and the map the query is on. `None` when no `WMOAreaTable.dbc` row
    /// keys that triple, or when none of the rows that do names an area sitting on `map_id` — in
    /// which case the caller falls back to the flat ADT area grid.
    ///
    /// Two details of the reference's loop are load-bearing and reproduced exactly:
    ///
    /// * the map filter (`areaEntry->mapid == GetMapId()`) — the same building geometry is reused
    ///   across maps, so an unfiltered lookup would answer with another map's area;
    /// * **last** match wins, not first. The loop assigns `atEntry` on every match rather than
    ///   breaking, so where a triple carries several rows valid for this map the final one is used.
    ///
    /// There is deliberately **no** `(rootId, adtId, -1)` fallback here. Upstream has one only in
    /// `GetAreaName` (for the display string); `GetAreaFlag` — the position→area path this serves —
    /// does not, and adding it would attach a building's root area to interiors the client leaves on
    /// the terrain's area.
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetAreaFlag` (the WMO arm)
    #[must_use]
    pub fn wmo_area(&self, root_id: u32, adt_id: i32, group_id: i32, map_id: u32) -> Option<u32> {
        let rows = self.wmo_area_by_triple.get(&(root_id, adt_id, group_id))?;
        // `rfind`, not `find`: upstream's loop assigns on every match instead of breaking, so where a
        // triple carries several rows valid for this map the LAST one is the answer.
        rows.iter()
            .copied()
            .rfind(|&area| area != 0 && self.area_map(area) == Some(map_id))
    }

    /// The WMO group id upstream reports out of a position probe alongside the area: `group_id`
    /// itself when a `WMOAreaTable.dbc` row keys the triple *and* qualifies, and `0` otherwise.
    ///
    /// A row qualifies on either of upstream's two conditions, both of which set `foundWmoEntry`:
    /// it names an area sitting on `map_id` (the same test [`Self::wmo_area`] makes), **or** its
    /// `areaId` is `0` — an unnamed interior group, which still identifies the building's group and
    /// so still reports its id. Because the rows are keyed by the triple, the reported id is always
    /// the queried `group_id`; only whether it is reported at all is in question.
    ///
    /// This is what upstream's `Spawns.ZoneArea` pass writes into `creature_zone.WmoGroupId` /
    /// `gameobject_zone.WmoGroupId`.
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetAreaFlag`'s
    /// `if (foundWmoEntry && wmoGroupId) *wmoGroupId = foundWmoEntry->groupId;`, over the loop that
    /// sets `foundWmoEntry` on an on-map area match or on `!wmoEntry->areaId`
    #[must_use]
    pub fn wmo_group_id(&self, root_id: u32, adt_id: i32, group_id: i32, map_id: u32) -> i32 {
        let Some(rows) = self.wmo_area_by_triple.get(&(root_id, adt_id, group_id)) else {
            return 0;
        };
        let found = rows
            .iter()
            .any(|&area| area == 0 || self.area_map(area) == Some(map_id));
        if found { group_id } else { 0 }
    }

    /// The `LiquidType.dbc` `Type` column of a liquid entry — the **bit index**
    /// `getLiquidStatus` shifts into a liquid's flag byte (`data->type_flags = 1 << liq->Type`).
    /// `None` when no row has that id, which is upstream's `LookupEntry` failing.
    ///
    /// Vanilla ships five rows and only three distinct values: magma `0`, slime `2`, and water `3`
    /// — which both water (entry 1) and ocean (entry 2) carry, so an ocean's *flag* is the water
    /// bit and only the separate deep-water flag distinguishes it.
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::getLiquidStatus` /
    /// `GridMap::getLiquidStatus` (`sLiquidTypeStore.LookupEntry(entry)->Type`)
    #[must_use]
    pub fn liquid_flag_index(&self, entry: u32) -> Option<u8> {
        self.liquid_types
            .get(LiquidTypeKey::new(entry))
            .map(|row| row.ty.as_int())
    }

    /// The `LiquidType.dbc` `SpellId` of a liquid entry — the aura a player in or under that liquid
    /// carries — or `None` when the row is absent or names no spell. Vanilla's only one is
    /// Naxxramas slime (entry 21 → 28801).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateTerainEnvironmentFlags`
    /// (`liquid->SpellId`)
    #[must_use]
    pub fn liquid_spell(&self, entry: u32) -> Option<u32> {
        self.liquid_types
            .get(LiquidTypeKey::new(entry))
            .map(|row| row.spell.id)
            .filter(|&spell| spell != 0)
    }

    /// The `Map.dbc` id an `AreaTable.dbc` area sits on, or `None` when the area is absent.
    /// upstream: `GetAreaEntryByAreaID(area)->mapid`.
    #[must_use]
    pub fn area_map(&self, area: u32) -> Option<u32> {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .map(|row| row.map.id)
    }

    /// The zone-level `AreaTable.dbc` area that covers `map`, or `None` when the map has none.
    ///
    /// This is the reverse of [`area_map`](Self::area_map), and exists for one case: a WMO-only
    /// instance has no ADT area grid, so the position probe (`area_at`) answers `None` there and the
    /// caller is left with no area or zone at all. Every one of the 190 graveyard links in this
    /// content DB is an AREA link — there is not a single map link — so an instance death with no
    /// area resolves no graveyard and falls through to the faction default, dumping the ghost at
    /// Northshire or Razor Hill instead of the dungeon's entrance (in-game report 95).
    ///
    /// A zone-level row is preferred (`parent_area_table == 0`, i.e. the map's own zone such as
    /// Molten Core's 2717), because that is the level graveyard links are keyed at; a map whose rows
    /// are all sub-areas falls back to the first row on the map so the lookup still has something to
    /// key on.
    ///
    /// upstream: has no direct counterpart — the reference reads the area straight out of the WMO
    /// area table it extracts for instance maps, which this port does not have. See the port note on
    /// `area_at_parts`.
    #[must_use]
    pub fn map_area(&self, map: u32) -> Option<u32> {
        let on_map = || {
            self.area_tables
                .rows
                .iter()
                .filter(move |row| row.map.id == map)
        };
        on_map()
            .find(|row| row.parent_area_table.id == 0)
            .or_else(|| on_map().next())
            .map(|row| row.id.id)
    }

    /// Converts a zone's client-map percentage coordinates (`0..100` each) into world coordinates,
    /// using that zone's `WorldMapArea.dbc` bounding box. `None` when the zone has no row or the
    /// box is degenerate — upstream's "not listed then map coordinates (instance)" arm.
    ///
    /// The client stores the map box with X in top/bottom and Y in left/right, and swaps the pair
    /// relative to world axes, so the inputs are swapped before scaling — exactly as the reference
    /// does. Note upstream indexes `sWorldMapAreaStore` by `area_id` (the `n` column of
    /// `WorldMapAreaEntryfmt`), so the lookup is by area, not by the DBC row id.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `Zone2MapCoordinates`
    #[must_use]
    pub fn zone_to_map_coordinates(&self, zone: u32, x: f32, y: f32) -> Option<(f32, f32)> {
        let row = self
            .world_map_areas
            .rows()
            .iter()
            .find(|row| row.area_table.id == zone)?;
        let (x1, x2) = (row.location_top, row.location_bottom);
        let (y1, y2) = (row.location_left, row.location_right);
        // Upstream's exact `maEntry->x2 == maEntry->x1` degeneracy test: these are DBC-loaded
        // f32s compared against each other, not a computed quantity, so bit equality is the
        // intended predicate.
        #[expect(
            clippy::float_cmp,
            reason = "upstream compares the raw DBC bounds exactly"
        )]
        if x2 == x1 || y2 == y1 {
            return None;
        }
        // `std::swap(x, y)` — the client's map coords are swapped relative to world coords.
        let (x, y) = (y, x);
        Some((x * ((x2 - x1) / 100.0) + x1, y * ((y2 - y1) / 100.0) + y1))
    }

    /// The `AreaTable.dbc` English name for `area` (e.g. `"Elwynn Forest"`), or `None`
    /// if the area is absent from the DBC.
    #[must_use]
    pub fn area_name(&self, area: u32) -> Option<&str> {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .map(|row| row.area_name.en_gb.as_str())
    }

    /// Every named explorable zone as `(name, map id, centre world-x, centre world-y)`, derived from
    /// `WorldMapArea.dbc`'s per-zone world-coordinate bounds (centre = box midpoint; the `WoW` map
    /// box stores Y in left/right and X in top/bottom). Continent-overview rows (no backing
    /// `AreaTable` area) are skipped. Used to resolve an "explore <zone>" travel target by name.
    #[must_use]
    pub fn explore_zones(&self) -> Vec<(String, u32, f32, f32)> {
        self.world_map_areas
            .rows()
            .iter()
            .filter(|row| !row.area_name.is_empty())
            .filter_map(|row| {
                let map = self.area_tables.get(row.area_table)?.map.id;
                let centre_x = f32::midpoint(row.location_top, row.location_bottom);
                let centre_y = f32::midpoint(row.location_left, row.location_right);
                Some((row.area_name.clone(), map, centre_x, centre_y))
            })
            .collect()
    }

    /// Whether an area carries `AREA_FLAG_ARENA` (`AreaTable.dbc` flags) — the free-for-all PvP
    /// areas (Gurubashi Arena). upstream: `area->flags & AREA_FLAG_ARENA` in `Player::UpdateArea`.
    #[must_use]
    pub fn area_is_arena(&self, area: u32) -> bool {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        /// `AREA_FLAG_ARENA`. upstream: `DBCEnums.h`.
        const AREA_FLAG_ARENA: u16 = 0x0080;
        self.area_tables
            .get(AreaTableKey::new(area))
            .is_some_and(|row| row.flags.as_int() & AREA_FLAG_ARENA != 0)
    }

    /// Whether `area` is a real `AreaTable.dbc` row. The load-time validity test for any table that
    /// names an area id. upstream: `GetAreaEntryByAreaID(area) != nullptr`.
    #[must_use]
    pub fn area_exists(&self, area: u32) -> bool {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables.get(AreaTableKey::new(area)).is_some()
    }

    /// The `AreaTable.dbc` flag bits of an area (`0` when the area is unknown). upstream:
    /// `GetAreaEntryByAreaID(area)->flags` (`CONDITION_AREA_FLAG`).
    #[must_use]
    pub fn area_flags(&self, area: u32) -> u16 {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .map_or(0, |row| row.flags.as_int())
    }

    /// An area effect's radius in yards (`Spell.dbc` `EffectRadiusIndex`), 0 when absent.
    #[must_use]
    pub fn spell_radius(&self, index: u32) -> f32 {
        self.spell_radii
            .get(SpellRadiusKey::new(index))
            .map_or(0.0, |row| row.radius)
    }

    /// A talent's grid position, rank spells, and prerequisites. upstream: `sTalentStore`.
    #[must_use]
    pub fn talent_info(&self, talent_id: u32) -> Option<TalentInfo> {
        let row = self.talents.get(TalentKey::new(talent_id))?;
        let mut ranks = [0_u32; 5];
        for (slot, &value) in ranks.iter_mut().zip(&row.spell_rank) {
            *slot = value;
        }
        Some(TalentInfo {
            tab: row.tab.id,
            row: row.tier.unsigned_abs(),
            ranks,
            depends_on: row.prereq_talents.first().copied().unwrap_or(0),
            depends_on_rank: row
                .prereq_ranks
                .first()
                .copied()
                .unwrap_or(0)
                .unsigned_abs(),
            required_spell: row.required_spell.id,
        })
    }

    /// The talent-point weight of `spell` if it is a talent rank: `rank_index + 1` (the cumulative
    /// points spent to reach that rank), else `None`. O(1); backs the incrementally-maintained
    /// `Player::used_talent_count`. upstream: the per-rank cost `Player::addSpell` adds to
    /// `m_usedTalentCount`.
    #[must_use]
    pub fn talent_rank_weight(&self, spell: u32) -> Option<u32> {
        self.talent_rank_positions.get(&spell).map(|&(_, w)| w)
    }

    /// Appends one `Talent.dbc` row — its id, owning tab, and up to five rank spells — and rebuilds
    /// the rank index derived from the table.
    ///
    /// A seam, not a stub, and the counterpart of [`push_talent_tab`]: an [`empty`] store has no
    /// talents, so `talent_rank_position` answers `None` for every spell and the whole spent-point
    /// path — the counter, the over-budget wipe — is unreachable. A test written against an empty
    /// store passes without ever entering the branch. The derived index is rebuilt here because
    /// writing [`talents`](Self::talents) directly would leave the table and the index disagreeing.
    ///
    /// [`push_talent_tab`]: Self::push_talent_tab
    /// [`empty`]: Self::empty
    pub fn push_talent(&mut self, id: u32, tab: u32, ranks: [u32; 5]) {
        use wow_dbc::vanilla_tables::spell::SpellKey;
        use wow_dbc::vanilla_tables::talent::{TalentKey, TalentRow};
        use wow_dbc::vanilla_tables::talent_tab::TalentTabKey;

        let mut spell_rank = [0_u32; 9];
        for (slot, &rank) in spell_rank.iter_mut().zip(&ranks) {
            *slot = rank;
        }
        self.talents.rows.push(TalentRow {
            id: TalentKey::new(id),
            tab: TalentTabKey::new(tab),
            tier: 0,
            column_index: 0,
            spell_rank,
            prereq_talents: [0; 3],
            prereq_ranks: [0; 3],
            flags: 0,
            required_spell: SpellKey::new(0),
        });
        self.talent_rank_positions = build_talent_rank_positions(&self.talents);
    }

    /// `(owning talent id, point weight)` for a talent-rank spell, else `None`.
    ///
    /// The talent id is what lets the spent-point counter charge a talent ONCE — for its highest
    /// known rank — instead of summing every rank of the ladder that is still in the spellbook.
    /// O(1). upstream: `GetTalentSpellPos` (`TalentSpellPos { talent_id, rank }`) +
    /// `GetTalentSpellCost` (`rank + 1`).
    #[must_use]
    pub fn talent_rank_position(&self, spell: u32) -> Option<(u32, u32)> {
        self.talent_rank_positions.get(&spell).copied()
    }

    /// Every talent with its id, for spent-point sweeps over a tree.
    pub fn talents(&self) -> impl Iterator<Item = (u32, TalentInfo)> + '_ {
        self.talents
            .rows()
            .iter()
            .filter_map(|row| Some((row.id.id, self.talent_info(row.id.id)?)))
    }

    /// The class mask allowed to spend points in a talent tab.
    /// upstream: `TalentTabEntry::ClassMask`.
    #[must_use]
    pub fn talent_tab_class_mask(&self, tab: u32) -> u32 {
        self.talent_tabs
            .get(TalentTabKey::new(tab))
            .map_or(0, |row| row.class_mask.id)
    }

    /// Whether `CMSG_OPEN_ITEM` refuses a still-locked item whose lock is `lock_id`: the lock is
    /// unknown, or its first or second slot carries a skill requirement ("required picklocking" —
    /// the box is opened by the lockpicking spell, not by a right-click).
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `HandleOpenItemOpcode` (:197-215 —
    /// `if (!lockInfo)` / `if (lockInfo->Skill[1] || lockInfo->Skill[0])`)
    #[must_use]
    pub fn item_lock_refuses_open(&self, lock_id: u32) -> bool {
        self.locks
            .get(LockKey::new(lock_id))
            .is_none_or(|row| row.required_skill[0] != 0 || row.required_skill[1] != 0)
    }

    /// Whether `Lock.dbc` has a row for `lock_id`. upstream: `sLockStore.LookupEntry(lockId)`
    #[must_use]
    pub fn lock_exists(&self, lock_id: u32) -> bool {
        self.locks.get(LockKey::new(lock_id)).is_some()
    }

    /// The ways a lock opens: each row is a key item or a skill check.
    /// upstream: SharedDefines.h `LockKeyType` over the Lock.dbc slots.
    #[must_use]
    pub fn lock_ways(&self, lock_id: u32) -> Vec<LockWay> {
        /// `LOCK_KEY_ITEM` / `LOCK_KEY_SKILL`.
        const KEY_ITEM: u8 = 1;
        const KEY_SKILL: u8 = 2;
        let Some(row) = self.locks.get(LockKey::new(lock_id)) else {
            return Vec::new();
        };
        row.ty
            .iter()
            .zip(&row.property)
            .zip(&row.required_skill)
            .filter_map(|((kind, &property), &required)| match kind.as_int() {
                KEY_ITEM => Some(LockWay::Key(property)),
                KEY_SKILL => Some(LockWay::Skill {
                    lock_type: property,
                    value: required.unsigned_abs(),
                }),
                _ => None,
            })
            .collect()
    }

    /// An enchantment's flat weapon-damage rider (`ITEM_ENCHANTMENT_TYPE_DAMAGE` effects —
    /// Rockbiter); `0` for enchants without one.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ApplyEnchantment` (the
    /// `ITEM_ENCHANTMENT_TYPE_DAMAGE` arm).
    #[must_use]
    pub fn enchant_damage(&self, enchant_id: u32) -> f32 {
        use wow_dbc::vanilla_tables::spell_item_enchantment::SpellItemEnchantmentKey;
        /// upstream: Server/DBCEnums.h `ITEM_ENCHANTMENT_TYPE_DAMAGE`.
        const TYPE_DAMAGE: i32 = 2;
        let Some(row) = self
            .spell_item_enchantments
            .get(SpellItemEnchantmentKey::new(enchant_id))
        else {
            return 0.0;
        };
        row.enchantment_type
            .iter()
            .zip(&row.effect_points_min)
            .filter(|&(&kind, _)| kind == TYPE_DAMAGE)
            // Enchant damage riders are tiny (single digits); u16 bounds them losslessly.
            .map(|(_, &points)| f32::from(u16::try_from(points.max(0)).unwrap_or(u16::MAX)))
            .sum()
    }

    /// The up-to-five enchant ids a rolled random property applies (the "of the Bear" bonuses);
    /// zeroes for an unknown id. upstream: `ItemRandomPropertiesEntry::enchant_id`.
    #[must_use]
    pub fn random_property_enchants(&self, property_id: u32) -> [u32; 5] {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::item_random_properties::ItemRandomPropertiesKey;
        self.item_random_properties
            .get(ItemRandomPropertiesKey::new(property_id))
            .map_or([0; 5], |row| row.spell_item_enchantment)
    }

    /// An enchantment's three effect triples `(enchantment_type, effect_arg, amount)`, for the
    /// caller to interpret (stat / resistance / damage / equip-spell). An unknown enchant yields all
    /// zeroes. upstream: the `SpellItemEnchantmentEntry` fields read by `Player::ApplyEnchantment`.
    #[must_use]
    pub fn enchant_effects(&self, enchant_id: u32) -> [(i32, i32, i32); 3] {
        use wow_dbc::vanilla_tables::spell_item_enchantment::SpellItemEnchantmentKey;
        let Some(row) = self
            .spell_item_enchantments
            .get(SpellItemEnchantmentKey::new(enchant_id))
        else {
            return [(0, 0, 0); 3];
        };
        let mut effects = row
            .enchantment_type
            .iter()
            .zip(&row.effect_arg)
            .zip(&row.effect_points_min)
            .map(|((&kind, &arg), &amount)| (kind, arg, amount));
        [
            effects.next().unwrap_or_default(),
            effects.next().unwrap_or_default(),
            effects.next().unwrap_or_default(),
        ]
    }

    /// An enchantment's `m_flags` word, or `None` if no such enchant exists (`ENCHANTMENT_SOULBOUND`
    /// is bit `0x01`). upstream: `SpellItemEnchantmentEntry::flags`, read with the null check by
    /// `Spell::CheckItems`' trade-slot enchant arms.
    #[must_use]
    pub fn enchant_flags(&self, enchant_id: u32) -> Option<i32> {
        use wow_dbc::vanilla_tables::spell_item_enchantment::SpellItemEnchantmentKey;
        self.spell_item_enchantments
            .get(SpellItemEnchantmentKey::new(enchant_id))
            .map(|row| row.flags)
    }

    /// Adds a `SpellItemEnchantment.dbc` row with no effects and the given `flags` — the seam for
    /// every check that only asks whether an enchant exists and how it is flagged.
    pub fn push_spell_item_enchantment(&mut self, enchant_id: u32, flags: i32) {
        use wow_dbc::vanilla_tables::item_visuals::ItemVisualsKey;
        use wow_dbc::vanilla_tables::spell_item_enchantment::{
            SpellItemEnchantmentKey, SpellItemEnchantmentRow,
        };
        self.spell_item_enchantments
            .rows
            .push(SpellItemEnchantmentRow {
                id: SpellItemEnchantmentKey::new(enchant_id),
                enchantment_type: [0; 3],
                effect_points_min: [0; 3],
                effect_points_max: [0; 3],
                effect_arg: [0; 3],
                name: LocalizedString::default(),
                item_visual: ItemVisualsKey::new(0),
                flags,
            });
    }

    /// Adds the two rows [`Self::repair_cost`] reads: a `DurabilityCosts.dbc` row for `item_level`
    /// charging `multiplier` per lost point on every weapon and armour subclass, and the
    /// `DurabilityQuality.dbc` row for `quality` scaling it by `quality_mod` — the seam a repair
    /// test needs to reach the paid path at all.
    pub fn push_repair_cost(
        &mut self,
        item_level: u32,
        multiplier: i32,
        quality: u8,
        quality_mod: f32,
    ) {
        use wow_dbc::vanilla_tables::durability_costs::{DurabilityCostsKey, DurabilityCostsRow};
        use wow_dbc::vanilla_tables::durability_quality::{
            DurabilityQualityKey, DurabilityQualityRow,
        };
        self.durability_costs.rows.push(DurabilityCostsRow {
            id: DurabilityCostsKey::new(item_level),
            weapon_subclass_cost: [multiplier; 21],
            armour_subclass_cost: [multiplier; 8],
        });
        self.durability_qualities.rows.push(DurabilityQualityRow {
            id: DurabilityQualityKey::new((u32::from(quality) + 1) * 2),
            data: quality_mod,
        });
    }

    /// An enchantment's display name (`en_gb`), or `None` if no such enchant exists. Doubles as the
    /// existence check the playerbot item pool needs (its `lookup_enchant_info` returns `None` for an
    /// unknown id). upstream: `sSpellItemEnchantmentStore.LookupEntry`'s null check.
    #[must_use]
    pub fn enchant_name(&self, enchant_id: u32) -> Option<String> {
        use wow_dbc::vanilla_tables::spell_item_enchantment::SpellItemEnchantmentKey;
        self.spell_item_enchantments
            .get(SpellItemEnchantmentKey::new(enchant_id))
            .map(|row| row.name.en_gb.clone())
    }

    /// The up-to-five enchant ids a rolled random property applies, or `None` if no such property
    /// exists (distinct from [`random_property_enchants`](Self::random_property_enchants), which
    /// flattens the unknown case to zeroes). upstream: `sItemRandomPropertiesStore.LookupEntry`.
    #[must_use]
    pub fn random_property_enchants_checked(&self, property_id: u32) -> Option<[u32; 5]> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::item_random_properties::ItemRandomPropertiesKey;
        self.item_random_properties
            .get(ItemRandomPropertiesKey::new(property_id))
            .map(|row| row.spell_item_enchantment)
    }

    /// The `SpellFamilyName` a class's spells belong to, from `ChrClasses.spellfamily`
    /// (`0`/`SPELLFAMILY_GENERIC` for an unknown class). `wow_dbc` 0.3.0 does not expose the
    /// `spellfamily` column, so the fixed vanilla class→family mapping is inlined here (the values
    /// are constant across builds). upstream: `ChrClassesEntry::spellfamily`, read by
    /// `Player::IsSpellFitByClassAndRace` / `HandleLearnAllMySpellsCommand`.
    #[must_use]
    pub fn class_spell_family(&self, class_id: u8) -> u32 {
        // Warrior 4, Paladin 10, Hunter 9, Rogue 8, Priest 6, Shaman 11, Mage 3, Warlock 5,
        // Druid 7 — the `SPELLFAMILY_*` values (class 6 = Death Knight, absent in vanilla).
        match class_id {
            1 => 4,
            2 => 10,
            3 => 9,
            4 => 8,
            5 => 6,
            7 => 11,
            8 => 3,
            9 => 5,
            11 => 7,
            _ => 0,
        }
    }

    /// Every talent in a class's `spec_no` tab (`0..=2`) as `(row/tier, [rank spell ids; 5])`, for
    /// the playerbot factory to spend points down. Filtered to the `TalentTab` whose `order_index`
    /// is `spec_no` and whose class mask includes `class_id`. upstream: `PlayerbotFactory::InitTalents`
    /// (`Talent.dbc` × `TalentTab.dbc`).
    #[must_use]
    pub fn class_talents(&self, class_id: u8, spec_no: u8) -> Vec<(u32, [u32; 5])> {
        use wow_dbc::Indexable;
        let class_mask = 1_u32 << u32::from(class_id.saturating_sub(1));
        let spec = u32::from(spec_no);
        let mut out = Vec::new();
        for talent in self.talents.rows() {
            let Some(tab) = self.talent_tabs.get(talent.tab) else {
                continue;
            };
            if tab.order_index != spec || (tab.class_mask.id & class_mask) == 0 {
                continue;
            }
            let row = u32::try_from(talent.tier).unwrap_or(0);
            let mut ranks = [0_u32; 5];
            for (slot, rank) in ranks.iter_mut().zip(talent.spell_rank.iter()) {
                *slot = *rank;
            }
            out.push((row, ranks));
        }
        out
    }

    /// The reputation faction a `FactionTemplate.dbc` entry belongs to (`0` for an unknown template
    /// or one with no faction). upstream: `FactionTemplateEntry::faction`
    /// (`sFactionTemplateStore.LookupEntry(id)->faction`).
    #[must_use]
    pub fn faction_template_faction(&self, template_id: u32) -> u32 {
        self.faction_templates
            .get(FactionTemplateKey::new(template_id))
            .map_or(0, |row| row.faction.id)
    }

    /// The talent tab (`0..=2`) a class has invested the most points in, where a talent's invested
    /// points are `(highest known rank + 1)` and `has_spell` reports whether the character knows a
    /// given rank spell. Ties keep the lower tab; no points → tab 0. upstream: the playerbot
    /// `ComputeBestTalentTab` (`Talent.dbc` × `TalentTab.dbc` filtered by the class mask).
    #[must_use]
    pub fn best_talent_tab(&self, class_id: u8, has_spell: impl Fn(u32) -> bool) -> u32 {
        let counts = self.talent_tab_counts(class_id, has_spell);
        let mut max_count = 0_u32;
        let mut best_tab = 0_u32;
        // Strict `>` keeps the lowest tab on a tie, matching the upstream argmax loop.
        for (tab, &count) in counts.iter().enumerate() {
            if count > max_count {
                max_count = count;
                best_tab = u32::try_from(tab).unwrap_or(0);
            }
        }
        best_tab
    }

    /// Talent points the bot has invested in each of the three class talent tabs,
    /// indexed by `TalentTab.order_index` (0/1/2). `has_spell` reports whether the
    /// bot knows a given rank spell. upstream: `AiFactory::GetPlayerSpecTabs`.
    #[must_use]
    pub fn talent_tab_counts(&self, class_id: u8, has_spell: impl Fn(u32) -> bool) -> [u32; 3] {
        /// Vanilla talents top out at five ranks, though `Talent.dbc` carries nine rank columns.
        const MAX_TALENT_RANK: usize = 5;
        let class_mask = 1_u32 << u32::from(class_id.saturating_sub(1));
        let mut counts = [0_u32; 3];
        for talent in self.talents.rows() {
            let Some(tab_info) = self.talent_tabs.get(talent.tab) else {
                continue;
            };
            if (tab_info.class_mask.id & class_mask) == 0 {
                continue;
            }
            let Ok(idx) = usize::try_from(tab_info.order_index) else {
                continue;
            };
            let Some(slot) = counts.get_mut(idx) else {
                continue;
            };
            for rank in (0..MAX_TALENT_RANK).rev() {
                let Some(&rank_spell) = talent.spell_rank.get(rank) else {
                    continue;
                };
                if rank_spell != 0 && has_spell(rank_spell) {
                    *slot += u32::try_from(rank).unwrap_or(0) + 1;
                    break;
                }
            }
        }
        counts
    }

    /// The `(starting value, cap)` a ranked skill holds at `step` (1 = Apprentice …) for this
    /// race/class, from its `SkillRaceClassInfo` tier ladder; `None` when the skill has no tier
    /// (the caller falls back to the range-type rules). An always-maximized line starts capped.
    ///
    /// upstream: `Player::SetSkillStep` (the `SkillTiersEntry` lookup).
    #[must_use]
    pub fn skill_step_bounds(
        &self,
        skill: u16,
        step: u16,
        race: u8,
        class: u8,
    ) -> Option<(u16, u16)> {
        /// upstream: Server/DBCEnums.h `SKILL_FLAG_MAXIMIZED`.
        const MAXIMIZED: i32 = 0x10;
        let index = usize::from(step.checked_sub(1)?);
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        let info = self
            .skill_race_class_infos
            .rows()
            .iter()
            .filter(|row| row.skill_line.id == u32::from(skill))
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
            .find(|row| row.skill_tier.id != 0)?;
        let tier = self.skill_tiers.get(info.skill_tier)?;
        // The dbc's first block is the per-step starting value (often 0 — sanitized to 1, as
        // the reference notes), the second the per-step cap.
        let start = u16::try_from(*tier.cost.get(index)?).unwrap_or(0).max(1);
        let max = u16::try_from(*tier.value.get(index)?).unwrap_or(0);
        if max == 0 {
            return None;
        }
        let start = if info.flags & MAXIMIZED != 0 {
            max
        } else {
            start
        };
        Some((start, max))
    }

    /// Whether `skill` may be unlearned by a character of `race`/`class` — i.e. its
    /// `SkillRaceClassInfo` row carries `SKILL_FLAG_CAN_UNLEARN` (professions and secondary skills;
    /// never a class/weapon skill). upstream: `SkillRaceClassInfoEntry::flags & SKILL_FLAG_CAN_UNLEARN`
    /// as tested in `HandleUnlearnSkillOpcode`.
    #[must_use]
    pub fn skill_can_unlearn(&self, skill: u16, race: u8, class: u8) -> bool {
        /// upstream: Server/DBCEnums.h `SKILL_FLAG_CAN_UNLEARN`.
        const CAN_UNLEARN: i32 = 0x020;
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        self.skill_race_class_infos
            .rows()
            .iter()
            .filter(|row| row.skill_line.id == u32::from(skill))
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
            .any(|row| row.flags & CAN_UNLEARN != 0)
    }

    /// The skills granted automatically when this spell is learned (weapon proficiencies and
    /// the like): `SkillLineAbility` rows acquired on getting the race/class skill, plus the
    /// poison/lockpicking legacy rows the reference special-cases.
    ///
    /// upstream: `Player::UpdateSpellTrainedSkills` (the `SkillLineAbility` walk).
    #[must_use]
    pub fn auto_granted_skills(&self, spell: u32, race: u8, class: u8) -> Vec<u16> {
        /// upstream: `ABILITY_LEARNED_ON_GET_RACE_OR_CLASS_SKILL`.
        const ON_GET_RACE_OR_CLASS_SKILL: i32 = 2;
        const SKILL_POISONS: u32 = 40;
        const SKILL_LOCKPICKING: u32 = 633;
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        self.skill_line_abilities
            .rows()
            .iter()
            .filter(|row| row.spell.id == spell)
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
            .filter(|row| match row.skill_line.id {
                SKILL_POISONS | SKILL_LOCKPICKING => ability_gray(row) == 0,
                _ => ability_acquire_method(row) == ON_GET_RACE_OR_CLASS_SKILL,
            })
            .filter_map(|row| u16::try_from(row.skill_line.id).ok())
            .collect()
    }

    /// The spells a skill line auto-teaches as its value rises: `(spell, required value)` for
    /// every race/class-fitting row acquired on getting the skill (profession starter recipes
    /// like Linen Bandage, and race/class line abilities). Rows with no acquire method are
    /// trainer-taught and never returned.
    ///
    /// upstream: `Player::UpdateSkillTrainedSpells` over `GetSkillLineAbilityMapBoundsBySkillId`.
    #[must_use]
    pub fn skill_trained_spells(&self, skill: u16, race: u8, class: u8) -> Vec<(u32, u32)> {
        self.skill_abilities(skill, race, class)
            .into_iter()
            .filter(|ability| ability.learn_on_get_skill)
            .map(|ability| (ability.spell, ability.required))
            .collect()
    }

    /// Every `SkillLineAbility` row of `skill` that fits the race and class, in table order —
    /// the auto-taught ones and the trainer-taught ones alike, which
    /// `Player::UpdateSkillTrainedSpells` tells apart itself (the trainer-taught arm repairs a
    /// missing original profession spell).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateSkillTrainedSpells` over
    /// `SpellMgr::GetSkillLineAbilityMapBoundsBySkillId` (the race/class mask checks)
    #[must_use]
    pub fn skill_abilities(&self, skill: u16, race: u8, class: u8) -> Vec<SkillAbility> {
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        self.skill_line_abilities
            .rows()
            .iter()
            .filter(|row| row.skill_line.id == u32::from(skill))
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
            .map(|row| SkillAbility {
                spell: row.spell.id,
                required: ability_min_skill_rank(row),
                learn_on_get_skill: ability_acquire_method(row) != 0,
            })
            .collect()
    }

    /// The `SkillLineAbility` requirements of a spell as `(skill_id, race_mask, class_mask,
    /// min_skill_rank)` per row — for the learnability check (`CONDITION_LEARNABLE_ABILITY`). Rows
    /// are returned unfiltered (the caller applies the race/class/skill gates in the reference's
    /// order). upstream: `sSpellMgr.GetSkillLineAbilityMapBoundsBySpellId`.
    #[must_use]
    pub fn spell_skill_requirements(&self, spell: u32) -> Vec<(u16, u32, u32, u32)> {
        self.skill_line_abilities
            .rows()
            .iter()
            .filter(|row| row.spell.id == spell)
            .filter_map(|row| {
                u16::try_from(row.skill_line.id).ok().map(|skill| {
                    (
                        skill,
                        row.race_mask.id,
                        row.class_mask.id,
                        ability_min_skill_rank(row),
                    )
                })
            })
            .collect()
    }

    /// Every `(prev_spell, spell)` rank link encoded in `SkillLineAbility.SupercededBySpell`:
    /// `spell` is the higher rank that supersedes `prev_spell` in the spellbook. This is the DBC
    /// source of *all* ranked-ability chains — combat abilities (Sinister Strike, Backstab, …) as
    /// well as profession/secondary-skill ranks — which upstream folds into its spell-chain map
    /// before reading the `spell_chain` table.
    ///
    /// Apprentice Herb Gathering (2366) carries no forward in the 1.12 client, so it is forced to
    /// Journeyman (2368); and a forward spell that is not itself listed in `SkillLineAbility` (a
    /// retired zzOLD rank) links nothing. Whether both spells exist in `spell_template` is the
    /// spell store's half of the filter (`SpellStore::augment_ability_chains`).
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (the ability
    /// pass, :1339-1353)
    pub fn ability_rank_links(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        /// Herb Gathering, Apprentice / Journeyman.
        const HERB_GATHERING_APPRENTICE: u32 = 2366;
        const HERB_GATHERING_JOURNEYMAN: u32 = 2368;
        let listed: std::collections::HashSet<u32> = self
            .skill_line_abilities
            .rows()
            .iter()
            .map(|row| row.spell.id)
            .collect();
        self.skill_line_abilities
            .rows()
            .iter()
            .filter_map(move |row| {
                let spell = row.spell.id;
                let forward = if spell == HERB_GATHERING_APPRENTICE {
                    HERB_GATHERING_JOURNEYMAN
                } else {
                    ability_superseded_by_spell(row)
                };
                (forward != 0 && listed.contains(&forward)).then_some((spell, forward))
            })
    }

    /// Every `(prev_rank, rank)` link encoded in `Talent.dbc`'s `RankID` array: the DBC source of
    /// talent rank chains (Improved Mend Pet 19572 → 19573), which upstream folds into its
    /// spell-chain map alongside the ability links — talent ranks appear in neither
    /// `SkillLineAbility.SupercededBySpell` nor the `spell_chain` table. A single-rank talent
    /// contributes nothing, matching upstream's `if (!talentInfo->RankID[1]) continue;`. Vanilla
    /// talents cap at 5 ranks, the same bound `talent_info` reads.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (the
    /// "load known data for talents" pass, :1289-1314)
    pub fn talent_rank_links(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        /// `MAX_TALENT_RANK`. upstream: classic/src/game/Server/DBCStructure.h.
        const MAX_TALENT_RANK: usize = 5;
        self.talents
            .rows()
            .iter()
            .filter(|row| row.spell_rank.get(1).copied().unwrap_or(0) != 0)
            .flat_map(|row| {
                let ranks = row.spell_rank;
                (1..MAX_TALENT_RANK).filter_map(move |index| {
                    let (Some(&prev), Some(&spell)) = (ranks.get(index - 1), ranks.get(index))
                    else {
                        return None;
                    };
                    (prev != 0 && spell != 0).then_some((prev, spell))
                })
            })
    }

    /// Every `(creature_family, spell_id)` pair reachable through a pet family's two skill lines:
    /// a `SkillLineAbility.dbc` row whose `skillId` is either `CreatureFamily.skillLine[0]` or
    /// `[1]`. This is the *candidate* set — upstream additionally requires the spell to be a
    /// hidden passive ability, which is a `spell_template` attribute test the DBC cannot make, so
    /// the caller filters (see `SpellStore::index_pet_family_spells`).
    ///
    /// **Column caveat.** `wow_dbc`'s `CreatureFamilyRow` mis-names the 1.12 columns — the two
    /// skill lines are the fields it calls `pet_food_mask` (`skillLine[0]`) and `pet_talent_type`
    /// (`skillLine[1]`); see [`Self::pet_food_mask`] for the full layout note.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` (the
    /// `sPetFamilySpellsStore` fill, :351-380)
    #[must_use]
    pub fn pet_family_ability_candidates(&self) -> Vec<(u32, u32)> {
        // `skillId` -> the families that teach it. Upstream re-walks every creature family per
        // ability row; the index is the same relation, computed once.
        let mut by_skill: std::collections::HashMap<u32, Vec<u32>> =
            std::collections::HashMap::new();
        for family in self.creature_families.rows() {
            // Upstream's walk is `for (i = 1; i < GetNumRows(); ++i)`, so family 0 is never a
            // teacher even if the table carried one.
            if family.id.id == 0 {
                continue;
            }
            for skill in [family.pet_food_mask, family.pet_talent_type] {
                by_skill
                    .entry(skill.unsigned_abs())
                    .or_default()
                    .push(family.id.id);
            }
        }
        let mut pairs = Vec::new();
        for row in self.skill_line_abilities.rows() {
            let Some(families) = by_skill.get(&row.skill_line.id) else {
                continue;
            };
            for &family in families {
                pairs.push((family, row.spell.id));
            }
        }
        pairs
    }

    /// The spell that supersedes `spell` in the spellbook — the higher rank that replaces it (e.g.
    /// Sinister Strike rank 2 over rank 1, or Expert Cooking over Journeyman). `0` when nothing
    /// supersedes it. This is the `SkillLineAbility.SupercededBySpell` linkage; see
    /// [`Self::ability_rank_links`] for the full reverse map.
    /// upstream: `SpellMgr::GetSpellBookSuccessorSpellId`.
    #[must_use]
    pub fn spellbook_successor(&self, spell: u32) -> u32 {
        self.spellbook_successors.get(&spell).copied().unwrap_or(0)
    }

    /// Records one `SkillLineAbility.SupercededBySpell` link directly. The index is derived at load
    /// (see [`Self::spellbook_successor`]), so a consumer that assembles a store from
    /// [`Self::empty`] rather than from the client tables — the world-core map harness — needs this
    /// to seed it; pushing a `SkillLineAbility` row after the fact would not rebuild the map.
    pub fn insert_spellbook_successor(&mut self, spell: u32, successor: u32) {
        self.spellbook_successors.insert(spell, successor);
    }

    /// Every `(skill_id, spell_id)` pair whose skill line is a crafting profession — primary
    /// (`SKILL_CATEGORY_PROFESSION`) or secondary (`SKILL_CATEGORY_SECONDARY`). The bot's item
    /// valuation joins these against each spell's reagents to learn which items each profession
    /// consumes. upstream: `ItemUsageValue::PopulateProfessionReagentIds` (the `SkillLine` category
    /// filter + the `SkillLineAbility` walk).
    #[must_use]
    pub fn crafting_skill_spells(&self) -> Vec<(u32, u32)> {
        const SKILL_CATEGORY_SECONDARY: u32 = 9;
        const SKILL_CATEGORY_PROFESSION: u32 = 11;
        let crafting: std::collections::HashSet<u32> = self
            .skill_lines
            .rows()
            .iter()
            .filter(|line| {
                matches!(
                    line.category.id,
                    SKILL_CATEGORY_PROFESSION | SKILL_CATEGORY_SECONDARY
                )
            })
            .map(|line| line.id.id)
            .collect();
        self.skill_line_abilities
            .rows()
            .iter()
            .filter(|row| crafting.contains(&row.skill_line.id))
            .map(|row| (row.skill_line.id, row.spell.id))
            .collect()
    }

    /// The profession or secondary skill whose name contains `needle` (case-insensitive), as
    /// `(skill_id, display_name)`, for `.learn all_recipes <profession>`. Only
    /// `SKILL_CATEGORY_PROFESSION` / `SKILL_CATEGORY_SECONDARY` lines are considered. upstream: the
    /// `SkillLine` name scan in `HandleLearnAllRecipesCommand`.
    #[must_use]
    pub fn profession_skill_by_name(&self, needle: &str) -> Option<(u16, String)> {
        const SKILL_CATEGORY_SECONDARY: u32 = 9;
        const SKILL_CATEGORY_PROFESSION: u32 = 11;
        let needle = needle.to_lowercase();
        self.skill_lines
            .rows()
            .iter()
            .filter(|line| {
                matches!(
                    line.category.id,
                    SKILL_CATEGORY_PROFESSION | SKILL_CATEGORY_SECONDARY
                )
            })
            .find(|line| line.display_name.en_gb.to_lowercase().contains(&needle))
            .map(|line| {
                (
                    u16::try_from(line.id.id).unwrap_or(0),
                    line.display_name.en_gb.clone(),
                )
            })
    }

    /// Every spell id referenced by a `SkillLineAbility` row (deduped). Unlike
    /// [`Self::crafting_skill_spells`] this is not filtered to crafting professions — the bot's
    /// craftable-item → reagents map walks all of them, picking up class-trained `CREATE_ITEM`
    /// spells (mage conjures, warlock healthstones, …) alongside profession recipes. upstream: the
    /// `sSkillLineAbilityStore` walk in `ItemUsageValue::PopulateReagentItemIdsForCraftableItemIds`.
    #[must_use]
    pub fn skill_line_ability_spells(&self) -> Vec<u32> {
        let mut spells: Vec<u32> = self
            .skill_line_abilities
            .rows()
            .iter()
            .map(|row| row.spell.id)
            .filter(|&id| id != 0)
            .collect();
        spells.sort_unstable();
        spells.dedup();
        spells
    }

    /// The skill a craft spell trains and its `(yellow, gray)` difficulty boundaries, from the
    /// spell's first `SkillLineAbility` row. upstream: `Player::UpdateCraftSkill`.
    #[must_use]
    pub fn craft_skill_for_spell(&self, spell: u32) -> Option<(u16, u32, u32)> {
        self.skill_line_abilities
            .rows()
            .iter()
            .find(|row| row.spell.id == spell && row.skill_line.id != 0)
            .map(|row| {
                (
                    u16::try_from(row.skill_line.id).unwrap_or(0),
                    ability_yellow(row),
                    ability_gray(row),
                )
            })
    }

    /// The tier step a ranked skill's cap corresponds to (75 → 1 Apprentice, 150 → 2 …), `0`
    /// for unranked skills. The step is not persisted; the reference re-derives it from the
    /// cap the same way. upstream: `Player::_LoadSkills` ("Deduct current skill step from
    /// skill max value using data from dbc").
    #[must_use]
    pub fn skill_step_for_max(&self, skill: u16, max: u16, race: u8, class: u8) -> u16 {
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        let Some(tier) = self
            .skill_race_class_infos
            .rows()
            .iter()
            .filter(|row| row.skill_line.id == u32::from(skill))
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
            .find(|row| row.skill_tier.id != 0)
            .and_then(|row| self.skill_tiers.get(row.skill_tier))
        else {
            return 0;
        };
        tier.value
            .iter()
            .position(|&cap| cap == i32::from(max))
            .map_or(0, |index| u16::try_from(index + 1).unwrap_or(0))
    }

    /// Whether `SkillLine.dbc` knows this id at all.
    ///
    /// `_LoadSkills` logs and drops a stored row whose skill line does not exist, and
    /// [`skill_range`](Self::skill_range) cannot answer that question because it reports
    /// [`SkillRange::None`] for both an unknown line and a real generic/attribute one.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSkills`
    /// (`sSkillLineStore.LookupEntry(skill)`, :19622)
    #[must_use]
    pub fn skill_line_exists(&self, skill: u16) -> bool {
        self.skill_lines
            .get(SkillLineKey::new(u32::from(skill)))
            .is_some()
    }

    /// The `SkillRaceClassInfo` walk that closes `_LoadSkills`, over the rows matching this
    /// race/class: `SKILL_FLAG_MAXIMIZED` pins `value` to `max` — first raising `max` to `level_max`
    /// when `SKILL_FLAG_DISPLAY_AS_MONO` is also set — and each row's `SkillTiers` block resolves the
    /// step whose cap equals the final `max`. Returns the `(value, max, step)` the loop lands on.
    ///
    /// The walk stops once a step resolves, which is upstream's `!step` loop condition, not a
    /// `find`: a maximizing row that resolves no step is applied and the walk continues.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadSkills` (:19652-19686)
    #[must_use]
    pub fn skill_login_bounds(
        &self,
        skill: u16,
        race: u8,
        class: u8,
        level_max: u16,
        value: u16,
        max: u16,
    ) -> (u16, u16, u16) {
        /// upstream: classic/src/game/Server/DBCEnums.h `SKILL_FLAG_MAXIMIZED`.
        const MAXIMIZED: i32 = 0x010;
        /// upstream: classic/src/game/Server/DBCEnums.h `SKILL_FLAG_DISPLAY_AS_MONO`.
        const DISPLAY_AS_MONO: i32 = 0x400;
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        let (mut value, mut max, mut step) = (value, max, 0_u16);
        for row in self
            .skill_race_class_infos
            .rows()
            .iter()
            .filter(|row| row.skill_line.id == u32::from(skill))
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
        {
            if step != 0 {
                break;
            }
            if row.flags & MAXIMIZED != 0 {
                if row.flags & DISPLAY_AS_MONO != 0 {
                    max = level_max;
                }
                value = max;
            }
            if let Some(tier) = self.skill_tiers.get(row.skill_tier) {
                for (index, &cap) in tier.value.iter().enumerate() {
                    // upstream's inner condition is `!step && steps->maxSkillValue[i]`, so a zero
                    // cap ends the tier block just as a resolved step does.
                    if cap == 0 || step != 0 {
                        break;
                    }
                    if cap == i32::from(max) {
                        step = u16::try_from(index + 1).unwrap_or(0);
                    }
                }
            }
        }
        (value, max, step)
    }

    /// Whether the skill's race/class row pins it at its cap (`SKILL_FLAG_MAXIMIZED`).
    /// upstream: `Player::GetSkillInfo` flag check in `UpdateSpellTrainedSkills`.
    #[must_use]
    pub fn skill_always_maxed(&self, skill: u16, race: u8, class: u8) -> bool {
        const MAXIMIZED: i32 = 0x10;
        let (race_bit, class_bit) = (mask_bit(race), mask_bit(class));
        self.skill_race_class_infos
            .rows()
            .iter()
            .filter(|row| row.skill_line.id == u32::from(skill))
            .filter(|row| row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
            .filter(|row| row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
            .any(|row| row.flags & MAXIMIZED != 0)
    }

    /// Whether the skill is a primary profession (two-per-character limit).
    /// upstream: `SkillLineEntry::categoryId == SKILL_CATEGORY_PROFESSION`.
    #[must_use]
    pub fn is_primary_profession(&self, skill: u16) -> bool {
        const SKILL_CATEGORY_PROFESSION: u32 = 11;
        self.skill_lines
            .get(SkillLineKey::new(u32::from(skill)))
            .is_some_and(|line| line.category.id == SKILL_CATEGORY_PROFESSION)
    }

    /// The `CHANNEL_FLAG_*` byte for a built-in chat channel matched by name against
    /// `ChatChannels.dbc` patterns (a "%s" zone placeholder is stripped and the remainder matched
    /// as a substring); `None` = a custom channel. The match is case-sensitive and runs over every
    /// locale column, exactly as upstream's — the client sends the name spelled the way its own
    /// `ChatChannels.dbc` spells it.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `GetChatChannelsEntryFor` + the
    /// `Channel::Channel` flag mapping
    #[must_use]
    pub fn chat_channel_flags(&self, name: &str) -> Option<u8> {
        const GENERAL: u8 = 0x10;
        const TRADE: u8 = 0x04;
        const NOT_LFG: u8 = 0x08;
        const CITY: u8 = 0x20;
        const LFG: u8 = 0x40;
        let row = self.chat_channel_row(name)?;
        let dbc_flags = row.flags.as_int();
        let mut flags = GENERAL;
        if dbc_flags & 0x08 != 0 {
            flags |= TRADE;
        }
        if dbc_flags & 0x20 != 0 {
            flags |= CITY;
        }
        if dbc_flags & 0x40000 != 0 {
            flags |= LFG;
        } else {
            flags |= NOT_LFG;
        }
        Some(flags)
    }

    /// The `ChatChannels.dbc` id of the built-in channel `name` names (`22` `LocalDefense`, `23`
    /// `WorldDefense`, ...), matched exactly as [`Self::chat_channel_flags`] matches; `None` = a
    /// custom channel. upstream: classic/src/game/Chat/Channel.h `Channel::GetChannelId`
    /// (`m_entry ? m_entry->ChannelID : 0`), `m_entry` resolved by `GetChatChannelsEntryFor`.
    #[must_use]
    pub fn chat_channel_id(&self, name: &str) -> Option<u32> {
        self.chat_channel_row(name).map(|row| row.id.id)
    }

    /// The `ChatChannels.dbc` row whose name pattern (any locale column) matches `name`.
    /// upstream: classic/src/game/Server/DBCStores.cpp `GetChatChannelsEntryFor`.
    fn chat_channel_row(
        &self,
        name: &str,
    ) -> Option<&wow_dbc::vanilla_tables::chat_channels::ChatChannelsRow> {
        use wow_dbc::DbcTable;
        self.chat_channels.rows().iter().find(|row| {
            [
                &row.name.en_gb,
                &row.name.ko_kr,
                &row.name.fr_fr,
                &row.name.de_de,
                &row.name.en_cn,
                &row.name.en_tw,
                &row.name.es_es,
                &row.name.es_mx,
            ]
            .into_iter()
            .any(|pattern| !pattern.is_empty() && chat_channel_pattern_matches(pattern, name))
        })
    }

    /// Adds one `ChatChannels.dbc` row: built-in channel `id`, no default-channel flags, named by
    /// the (enGB) `pattern` (`"LocalDefense - %s"` for a zone channel). A seam, not a stub:
    /// [`Self::chat_channel_id`] answers `None` on an [`empty`](Self::empty) store.
    /// upstream: `ChatChannelsEntry` (`sChatChannelsStore`).
    #[expect(
        clippy::default_trait_access,
        reason = "`DefaultChannelFlags` lives in `wow_world_base`, which is not a dependency of \
                  this crate — the type cannot be named here"
    )]
    pub fn push_chat_channel(&mut self, id: u32, pattern: &str) {
        use wow_dbc::LocalizedString;
        use wow_dbc::vanilla_tables::chat_channels::{ChatChannelsKey, ChatChannelsRow};
        use wow_dbc::vanilla_tables::faction_group::FactionGroupKey;
        let mut name = LocalizedString::default();
        pattern.clone_into(&mut name.en_gb);
        self.chat_channels.rows.push(ChatChannelsRow {
            id: ChatChannelsKey::new(id),
            flags: Default::default(),
            faction_group: FactionGroupKey::new(0),
            name,
            shortcut: LocalizedString::default(),
        });
    }

    /// A faction's reputation-list index (`Faction.dbc` `reputation_index`); `None` for
    /// factions the client does not track.
    #[must_use]
    pub fn faction_list_index(&self, faction: u32) -> Option<u32> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::faction::FactionKey;
        let row = self.factions.get(FactionKey::new(faction))?;
        // -1 (untracked) reads as u32::MAX through the unsigned dbc field.
        (row.reputation_index < 64).then_some(row.reputation_index)
    }

    /// The faction whose client reputation-list index is `index` — the reverse of
    /// [`Self::faction_list_index`], used to resolve a `CMSG_SET_FACTION_ATWAR`/`_INACTIVE`
    /// reputation-list id back to its faction. upstream: the `reputationListID` → faction lookup.
    #[must_use]
    pub fn faction_for_reputation_index(&self, index: u32) -> Option<u32> {
        use wow_dbc::DbcTable;
        self.factions
            .rows()
            .iter()
            .find(|row| row.reputation_index == index)
            .map(|row| row.id.id)
    }

    /// A faction's parent ("team") faction — the group a team-award reputation gain spreads its
    /// half-share into. `None` when the faction has no parent (`parent_faction == 0`).
    ///
    /// upstream: `FactionEntry::team` (`m_parentFactionID`, `Faction.dbc` field 18).
    #[must_use]
    pub fn faction_parent(&self, faction: u32) -> Option<u32> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::faction::FactionKey;
        let row = self.factions.get(FactionKey::new(faction))?;
        (row.parent_faction.id != 0).then_some(row.parent_faction.id)
    }

    /// The race/class base standing toward a faction (the client adds this to the earned
    /// values the server sends).
    ///
    /// upstream: `ReputationMgr::GetBaseReputation`.
    #[must_use]
    pub fn faction_base_standing(&self, faction: u32, race: u8, class: u8) -> i32 {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::faction::FactionKey;
        let race_bit = 1_u32 << (u32::from(race).saturating_sub(1));
        let class_bit = 1_u32 << (u32::from(class).saturating_sub(1));
        let Some(row) = self.factions.get(FactionKey::new(faction)) else {
            return 0;
        };
        row.reputation_race_mask
            .iter()
            .zip(&row.reputation_class_mask)
            .zip(&row.reputation_base)
            .find(|((race_mask, class_mask), _)| {
                (race_mask.as_int() == 0 || race_mask.as_int() & race_bit != 0)
                    && (**class_mask == 0 || **class_mask & class_bit != 0)
            })
            .map_or(0, |(_, &base)| i32::from_ne_bytes(base.to_ne_bytes()))
    }

    /// Whether an area is a capital city (resting like an inn).
    /// upstream: `AREA_FLAG_CAPITAL` checks in `Player::UpdateArea`.
    #[must_use]
    pub fn area_is_city(&self, area: u32) -> bool {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .is_some_and(|row| row.flags.as_int() & 0x100 != 0)
    }

    /// Whether duels are allowed in an area (`AREA_FLAG_DUEL`); an unknown area allows them, like
    /// the open world. upstream: the `EffectDuel` `AREA_FLAG_DUEL` check.
    #[must_use]
    pub fn area_allows_dueling(&self, area: u32) -> bool {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .is_none_or(|row| row.flags.as_int() & 0x40 != 0)
    }

    /// An area's controlling team for open-world PvP (`0` contested/none, `2` Alliance, `4` Horde),
    /// from the `FactionGroupMask` column. upstream: `AreaTableEntry::team` (`AREATEAM_*`).
    #[must_use]
    pub fn area_team(&self, area: u32) -> u32 {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        self.area_tables
            .get(AreaTableKey::new(area))
            .map_or(0, |row| row.faction_group.id)
    }

    /// An area's exploration data: its `area_bit` (the index into `PLAYER_EXPLORED_ZONES`)
    /// and the level its discovery XP is tuned for (`0` = no exploration XP).
    #[must_use]
    pub fn area_explore_info(&self, area: u32) -> Option<(u32, i32)> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        let row = self.area_tables.get(AreaTableKey::new(area))?;
        let bit = u32::try_from(row.area_bit).ok()?;
        Some((bit, row.exploration_level))
    }

    /// Whether `(x, y, z)` on `map` lies inside area trigger `id` (with `delta` yards of
    /// slack) — the server-side check that the client-reported trigger is plausible.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `IsPointInAreaTriggerZone`
    #[must_use]
    pub fn point_in_area_trigger(
        &self,
        id: u32,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
        delta: f32,
    ) -> Option<bool> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::area_trigger::AreaTriggerKey;
        let entry = self.area_triggers.get(AreaTriggerKey::new(id))?;
        if entry.map.id != map {
            return Some(false);
        }
        Some(area_trigger_contains(entry, x, y, z, delta))
    }

    /// The id of the first DBC area trigger on `map` whose volume contains `(x, y, z)` (with `delta`
    /// yards of slack), or `None` when the point is in no trigger. Server-side equivalent of the
    /// client's own area-trigger detection — used to fire `CMSG_AREATRIGGER` behaviour for
    /// server-driven units (playerbots) that have no client to report the crossing. upstream:
    /// the client's `IsPointInAreaTriggerZone` sweep that emits `CMSG_AREATRIGGER`.
    #[must_use]
    pub fn area_trigger_containing(
        &self,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
        delta: f32,
    ) -> Option<u32> {
        self.area_triggers
            .rows
            .iter()
            .find(|row| row.map.id == map && area_trigger_contains(row, x, y, z, delta))
            .map(|row| row.id.id)
    }

    /// The map one `AreaTrigger.dbc` volume sits on, or `None` when the id has no row. Note this is
    /// where the trigger *stands*, not where an `areatrigger_teleport` row sends the player.
    ///
    /// upstream: `sAreaTriggerStore.LookupEntry(id)->mapid`
    #[must_use]
    pub fn area_trigger_map(&self, id: u32) -> Option<u32> {
        use wow_dbc::vanilla_tables::area_trigger::AreaTriggerKey;
        self.area_triggers
            .get(AreaTriggerKey::new(id))
            .map(|row| row.map.id)
    }

    /// Every DBC area trigger whose volume sits on `map`, in `AreaTrigger.dbc` row order — the
    /// sweep a GM readout walks to find the nearest trigger, the ones within a radius, or all of
    /// them in an area. 432 rows in 1.12, at most 133 of them on any one map.
    ///
    /// upstream: the `for (id = 0; id < sAreaTriggerStore.GetNumRows(); ++id)` sweeps in
    /// `HandleTriggerCommand`/`HandleTriggerNearCommand`/`HandleListAreaTriggerCommand`, each
    /// `continue`ing on `atEntry->mapid != mapid`.
    pub fn area_triggers_on_map(&self, map: u32) -> impl Iterator<Item = AreaTriggerVolume> + '_ {
        self.area_triggers
            .rows
            .iter()
            .filter(move |row| row.map.id == map)
            .map(|row| AreaTriggerVolume {
                id: row.id.id,
                map: row.map.id,
                x: row.location_x,
                y: row.location_y,
                z: row.location_z,
            })
    }

    /// The ids of EVERY area trigger on `map` whose volume contains `(x, y, z)` with `delta` yards
    /// of slack — the plural of [`Self::area_trigger_containing`], because volumes overlap and a
    /// readout must show all of them.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `HandleTriggerActiveCommand`
    pub fn area_triggers_containing(
        &self,
        map: u32,
        x: f32,
        y: f32,
        z: f32,
        delta: f32,
    ) -> impl Iterator<Item = u32> + '_ {
        self.area_triggers
            .rows
            .iter()
            .filter(move |row| row.map.id == map && area_trigger_contains(row, x, y, z, delta))
            .map(|row| row.id.id)
    }

    /// The world position `(map, x, y, z)` of area trigger `id` — where the trigger volume sits in
    /// the world — or `None` when no such trigger exists. A server-driven unit with no client (a
    /// playerbot) walks to this point to deliberately cross an instance/cross-continent portal.
    /// upstream: the `AreaTriggerEntry` `mapid`/`x`/`y`/`z` `ReachAreaTriggerAction` moves toward.
    #[must_use]
    pub fn area_trigger_source(&self, id: u32) -> Option<(u32, f32, f32, f32)> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::area_trigger::AreaTriggerKey;
        let entry = self.area_triggers.get(AreaTriggerKey::new(id))?;
        Some((
            entry.map.id,
            entry.location_x,
            entry.location_y,
            entry.location_z,
        ))
    }

    /// The repair cost in copper for `lost` durability points on an item of this level,
    /// class/subclass, and quality; `None` when the tables miss the item (the reference logs and
    /// charges nothing). A non-zero loss never costs less than one copper.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::DurabilityRepair`
    #[must_use]
    pub fn repair_cost(
        &self,
        lost: u32,
        item_level: u32,
        item_class: u8,
        item_subclass: u8,
        quality: u8,
    ) -> Option<u32> {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::durability_costs::DurabilityCostsKey;
        use wow_dbc::vanilla_tables::durability_quality::DurabilityQualityKey;
        if lost == 0 {
            return Some(0);
        }
        let costs = self
            .durability_costs
            .get(DurabilityCostsKey::new(item_level))?;
        // upstream: ItemSubClassToDurabilityMultiplierId — weapons index the weapon block,
        // armour the armour block, anything else multiplies by the weapon block's slot 0.
        let multiplier = match item_class {
            2 => costs.weapon_subclass_cost.get(usize::from(item_subclass)),
            4 => costs.armour_subclass_cost.get(usize::from(item_subclass)),
            _ => costs.weapon_subclass_cost.first(),
        }
        .copied()?;
        let quality_mod = self
            .durability_qualities
            .get(DurabilityQualityKey::new((u32::from(quality) + 1) * 2))?
            .data;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "reference does the same double-to-uint32 conversion"
        )]
        let cost = (f64::from(lost) * f64::from(multiplier) * f64::from(quality_mod)) as u32;
        Some(cost.max(1))
    }

    /// Whether `spell` is available to this race/class, and the trainer-list level requirement
    /// (`0` = the spell's own level applies). `None` means the spell does not fit — wrong race
    /// or class, or its skill is flagged untrainable.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::IsSpellFitByClassAndRace`
    #[must_use]
    pub fn spell_fit_by_class_and_race(&self, spell: u32, race: u8, class: u8) -> Option<u32> {
        /// `SKILL_FLAG_NOT_TRAINABLE`. upstream: DBCEnums.h.
        const NOT_TRAINABLE: i32 = 0x100;
        use wow_dbc::DbcTable;
        let race_mask = 1_u32 << (race - 1);
        let class_mask = 1_u32 << (class - 1);
        let mut any_ability = false;
        for ability in self
            .skill_line_abilities
            .rows()
            .iter()
            .filter(|row| row.spell.id == spell)
        {
            any_ability = true;
            let ability_races = ability.race_mask.id;
            let ability_classes = ability.class_mask.id;
            if ability_races != 0 && ability_races & race_mask == 0 {
                continue;
            }
            if ability_classes != 0 && ability_classes & class_mask == 0 {
                continue;
            }
            for info in self
                .skill_race_class_infos
                .rows()
                .iter()
                .filter(|row| row.skill_line == ability.skill_line)
            {
                let info_races = info.race_mask.id;
                let info_classes = info.class_mask.id;
                if info_races & race_mask != 0 && info_classes & class_mask != 0 {
                    if info.flags & NOT_TRAINABLE != 0 {
                        return None;
                    }
                    if info.min_level > 0 {
                        return Some(u32::try_from(info.min_level).unwrap_or(0));
                    }
                }
            }
            // The first race/class-fitting ability row decides.
            return Some(0);
        }
        // Spells without skill-line rows fit everyone.
        (!any_ability).then_some(0)
    }

    /// How `skill`'s value range behaves; `racial` marks a skill granted by a racial create-info row.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `GetSkillRangeType`
    #[must_use]
    pub fn skill_range(&self, skill: u16, racial: bool) -> SkillRange {
        const SKILL_POISONS: u32 = 40;
        const SKILL_FIRST_AID: u32 = 129;
        const SKILL_COOKING: u32 = 185;
        const SKILL_FISHING: u32 = 356;
        const SKILL_FIST_WEAPONS: u32 = 473;
        const SKILL_LOCKPICKING: u32 = 633;
        const SKILL_RIDING: u32 = 762;

        let Some(line) = self.skill_lines.get(SkillLineKey::new(u32::from(skill))) else {
            return SkillRange::None;
        };
        let id = line.id.id;
        // Skill categories, upstream SharedDefines.h `SkillCategory`.
        match line.category.id {
            10 => SkillRange::Language,
            // Weapon skills level up; fist weapons are the odd monolithic one out.
            6 if id != SKILL_FIST_WEAPONS => SkillRange::Level,
            6 => SkillRange::Mono,
            // Armor/class lines are monolithic, except the two trainable rogue lines.
            7 | 8 if id != SKILL_POISONS && id != SKILL_LOCKPICKING => SkillRange::Mono,
            7 | 8 => SkillRange::Level,
            // Secondary/primary professions rank up; racial grants are not tracked at all.
            9 | 11 => {
                let profession = line.category.id == 11
                    || matches!(
                        id,
                        SKILL_FIRST_AID | SKILL_COOKING | SKILL_FISHING | SKILL_RIDING
                    );
                if profession {
                    SkillRange::Rank
                } else if racial {
                    SkillRange::None
                } else {
                    SkillRange::Mono
                }
            }
            _ => SkillRange::None,
        }
    }

    /// Whether `skill` is flagged always-maximized for this race/class (`SKILL_FLAG_MAXIMIZED`).
    ///
    /// upstream: classic/src/game/Entities/Player.cpp (`GetSkillInfo` + `SKILL_FLAG_MAXIMIZED`)
    #[must_use]
    pub fn skill_is_maximized(&self, skill: u16, race: u8, class: u8) -> bool {
        const SKILL_FLAG_MAXIMIZED: i32 = 0x10;
        let race_bit = 1u32 << (u32::from(race).saturating_sub(1));
        let class_bit = 1u32 << (u32::from(class).saturating_sub(1));
        self.skill_race_class_infos.rows().iter().any(|row| {
            row.skill_line.id == u32::from(skill)
                && (row.race_mask.id == 0 || row.race_mask.id & race_bit != 0)
                && (row.class_mask.id == 0 || row.class_mask.id & class_bit != 0)
                && row.flags & SKILL_FLAG_MAXIMIZED != 0
        })
    }

    /// Whether `SpellCastTimes.dbc` has a row at `casting_time_index`. A spell with no row (the
    /// passives) has no cast time at all, and none of `GetSpellCastTime`'s adjustments apply to it.
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:136-140)
    #[must_use]
    pub fn has_spell_cast_time(&self, casting_time_index: u32) -> bool {
        self.spell_cast_times
            .get(SpellCastTimesKey::new(casting_time_index))
            .is_some()
    }

    /// A cast time in milliseconds by `SpellCastTimes.dbc` index for a caster whose
    /// `GetSpellRank / 5` is `rank_level`, on a spell whose `baseLevel` is `base_level`: the row's
    /// base plus its per-level growth over the levels past the spell's base, floored at the row's
    /// minimum, and `0` for an instant cast or a missing row.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `GetSpellCastTime` (:142-143 —
    /// `CastTime + CastTimePerLevel * (spellRank / 5 - baseLevel)`, then
    /// `max(castTime, MinCastTime)`)
    #[must_use]
    pub fn spell_cast_ms_at(
        &self,
        casting_time_index: u32,
        rank_level: i32,
        base_level: i32,
    ) -> u32 {
        self.spell_cast_times
            .get(SpellCastTimesKey::new(casting_time_index))
            .map_or(0, |row| {
                let scaled = row
                    .base
                    .saturating_add(
                        row.per_level_increase
                            .saturating_mul(rank_level.saturating_sub(base_level)),
                    )
                    .max(row.minimum);
                u32::try_from(scaled).unwrap_or(0)
            })
    }

    /// An aura duration in milliseconds by `SpellDuration.dbc` index.
    ///
    /// Negative bases other than `-1` are level-scaled entries the reference flattens to their
    /// absolute value (e.g. resurrection sickness 427: base `-600000`). `-1` is the *infinite*
    /// sentinel and is reported here as `0` because this returns a `u32` millis value.
    ///
    /// **`0` does NOT mean "permanent".** Three distinct cases collapse onto it: the infinite `-1`
    /// row (index 21), a row that genuinely stores duration `0` (index 187, Kidney Shot — its whole
    /// duration comes from the combo-point scale up to `max_duration`), and a `duration_index` with
    /// no row at all (index `0`, used by 11,007 spells). Only the first is permanent, and the only
    /// predicate that says so is [`spell_duration_is_infinite`]; upstream sets `m_permanent` on
    /// `m_maxDuration == -1 || (m_isPassive && DurationIndex == 0)` (`SpellAuras.cpp:5179-5182`)
    /// and then *expires* any non-passive, non-permanent holder whose duration is `0`
    /// (`Unit.cpp:4135`). A caller that treats `spell_duration_ms(..) == 0` as "never expires" is
    /// wrong for the latter two cases.
    ///
    /// upstream: `GetSpellDuration`'s `(Duration[0] == -1) ? -1 : abs(Duration[0])`.
    ///
    /// [`spell_duration_is_infinite`]: Self::spell_duration_is_infinite
    #[must_use]
    pub fn spell_duration_ms(&self, duration_index: u32) -> u32 {
        self.spell_durations
            .get(SpellDurationKey::new(duration_index))
            .map_or(0, |row| match row.duration {
                -1 => 0,
                duration => duration.unsigned_abs(),
            })
    }

    /// The maximum aura duration in milliseconds by `SpellDuration.dbc` index — the ceiling a
    /// combo-point finisher scales up to. A row whose `max_duration` equals its base does not scale.
    /// Negative values are flattened like [`spell_duration_ms`], keeping the pair comparable.
    /// upstream: `GetSpellMaxDuration` (`(Duration[2] == -1) ? -1 : abs(Duration[2])`).
    ///
    /// [`spell_duration_ms`]: Self::spell_duration_ms
    #[must_use]
    pub fn spell_duration_max_ms(&self, duration_index: u32) -> u32 {
        self.spell_durations
            .get(SpellDurationKey::new(duration_index))
            .map_or(0, |row| match row.max_duration {
                -1 => 0,
                duration => duration.unsigned_abs(),
            })
    }

    /// Whether the duration at `duration_index` is the infinite (`-1`) sentinel — an aura that never
    /// expires. Distinct from a genuine `0` (no duration), since [`spell_duration_ms`] collapses both
    /// to `0`. Callers use this to skip duration scaling on a permanent aura. upstream: the
    /// `Duration == -1` guard in `SpellMgr::CalculateSpellDuration`.
    ///
    /// [`spell_duration_ms`]: Self::spell_duration_ms
    #[must_use]
    pub fn spell_duration_is_infinite(&self, duration_index: u32) -> bool {
        self.spell_durations
            .get(SpellDurationKey::new(duration_index))
            .is_some_and(|row| row.duration == -1)
    }

    /// A maximum range in yards by `SpellRange.dbc` index; `0` means self/melee handling applies.
    #[must_use]
    pub fn spell_range_max(&self, range_index: u32) -> f32 {
        self.spell_ranges
            .get(SpellRangeKey::new(range_index))
            .map_or(0.0, |row| row.range_max)
    }

    /// Whether a `SpellRange.dbc` row is flagged `SPELL_RANGE_FLAG_MELEE` — "this range is combat
    /// reach, not a distance". Exactly one row in the 1.12 table carries it: index 2, "Combat
    /// Range" (0..5 yd), which 1,075 spells reference. Its sibling `SPELL_RANGE_FLAG_RANGED`
    /// (`0x2`) is set on no 1.12 row at all, so nothing reads it here.
    ///
    /// upstream: classic/src/game/Globals/SharedDefines.h `SPELL_RANGE_FLAG_MELEE` (:535) over
    /// `SpellRangeEntry::Flags`
    #[must_use]
    pub fn spell_range_is_melee(&self, range_index: u32) -> bool {
        /// upstream: classic/src/game/Globals/SharedDefines.h `SPELL_RANGE_FLAG_MELEE` (:535).
        const SPELL_RANGE_FLAG_MELEE: i32 = 0x1;
        self.spell_ranges
            .get(SpellRangeKey::new(range_index))
            .is_some_and(|row| row.flags & SPELL_RANGE_FLAG_MELEE != 0)
    }

    /// Whether `SpellRange.dbc` has a row at `range_index` at all — `sSpellRangeStore.LookupEntry`
    /// returning non-null, which is the `if (spellRange)` guard wrapping the whole of
    /// `Spell::GetMinMaxRange`'s band computation.
    ///
    /// Distinct from `spell_range_max(idx) > 0.0`: index 1 ("Self Only") and index 2 ("Combat
    /// Range", whose 5.0 the melee arm never reads) both exist while contributing nothing, and a
    /// caster with no row at all gets a max range of exactly zero rather than its combat reaches.
    /// **Every one of the 22,374 rows in 1.12 `spell_template` names one of the table's 28
    /// indices**, so this answers `true` for every real spell; it is the empty-store test fixture
    /// that takes the other arm.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::GetMinMaxRange` (:6166)
    #[must_use]
    pub fn spell_range_exists(&self, range_index: u32) -> bool {
        self.spell_ranges
            .get(SpellRangeKey::new(range_index))
            .is_some()
    }

    /// A single faction's default client state flags (`FACTION_FLAG_*`) for a race/class — the
    /// baseline the player's At-War/Inactive toggles start from. upstream: `GetDefaultStateFlags`.
    #[must_use]
    pub fn faction_default_flags(&self, faction: u32, race: u8, class: u8) -> u8 {
        let Some(index) = self.faction_list_index(faction) else {
            return 0;
        };
        self.initial_reputations(race, class)
            .get(index as usize)
            .map_or(0, |&(flags, _)| flags)
    }

    /// The 64 initial reputation slots for a race/class, as `(flags, standing)` indexed by each
    /// faction's reputation list id — the body of `SMSG_INITIALIZE_FACTIONS`.
    ///
    /// upstream: classic/src/game/Reputation/ReputationMgr.cpp (`SendInitialReputations`,
    /// `GetBaseReputation`, `GetDefaultStateFlags` — the per-faction race/class mask arrays pick the
    /// matching base value and flags via `FactionEntry::GetIndexFitTo`).
    #[must_use]
    pub fn initial_reputations(&self, race: u8, class: u8) -> [(u8, u32); 64] {
        let race_bit = 1u32 << (u32::from(race).saturating_sub(1));
        let class_bit = 1u32 << (u32::from(class).saturating_sub(1));
        let mut slots = [(0u8, 0u32); 64];
        for row in self.factions.rows() {
            let Ok(index) = usize::try_from(row.reputation_index) else {
                continue; // -1: not a reputation-tracked faction
            };
            let Some(slot) = slots.get_mut(index) else {
                continue;
            };
            // The first of the four mask quadruplets that fits this race/class supplies base + flags.
            let fit = row
                .reputation_race_mask
                .iter()
                .zip(&row.reputation_class_mask)
                .zip(row.reputation_flags.iter().zip(&row.reputation_base))
                .find(|((race_mask, class_mask), _)| {
                    (race_mask.as_int() == 0 || race_mask.as_int() & race_bit != 0)
                        && (**class_mask == 0 || **class_mask & class_bit != 0)
                });
            if let Some((_, (flags, base))) = fit {
                *slot = (flags.as_int(), *base);
            }
        }
        slots
    }

    /// The starting item entries for a race/class/gender, from `CharStartOutfit` (the classic source of
    /// truth for starting gear). Empty slots (`-1`) are filtered out.
    #[must_use]
    pub fn starting_outfit(&self, race: u8, class: u8, gender: u8) -> Vec<u32> {
        self.start_outfits
            .rows()
            .iter()
            .find(|row| {
                row.race.id == u32::from(race)
                    && row.class.id == u32::from(class)
                    && row.gender.as_int() == gender
            })
            .map(|row| {
                row.item_id
                    .iter()
                    .filter_map(|&id| u32::try_from(id).ok().filter(|&id| id != 0))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The appearance sections available to a race/gender, from `CharSections.dbc` — the candidate
    /// skins, faces, hairstyles, and facial-hair styles the random-bot factory rolls an appearance
    /// from. `gender` is `0` male, `1` female.
    ///
    /// upstream: the `sCharSectionMap` scan in `RandomPlayerbotFactory`'s appearance picker.
    #[must_use]
    pub fn char_section_options(&self, race: u8, gender: u8) -> CharSectionOptions {
        let mut options = CharSectionOptions::default();
        for row in self.char_sections.rows() {
            if row.race.id != u32::from(race) || row.gender.as_int() != gender {
                continue;
            }
            // `variation_index`/`colour_index` are the client's 0-based appearance slots, always
            // small; narrow to the wire's `u8` (a corrupt out-of-range row is skipped, not clamped).
            let (Ok(variation), Ok(colour)) = (
                u8::try_from(row.variation_index),
                u8::try_from(row.colour_index),
            ) else {
                continue;
            };
            // `SelectionType`: 0 skin, 1 face, 2 facial hair, 3 hair, 4 underwear (unused here).
            match row.ty.as_int() {
                0 => options.skin_colors.push(colour),
                1 => options.faces.push((variation, colour)),
                2 => options.facial_hair_colors.push(colour),
                3 => options.hairs.push((variation, colour)),
                _ => {}
            }
        }
        options
    }

    /// Whether a `CharSections.dbc` row exists — and is not NPC-only — for `race`/`gender`'s
    /// `section` (0 skin, 1 face, 2 facial hair, 3 hair) at `variation`/`colour`.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `GetCharSectionEntry` (the
    /// `!HasFlag(SECTION_FLAG_UNAVAILABLE)` match)
    fn has_char_section(
        &self,
        race: u8,
        gender: u8,
        section: u8,
        variation: u8,
        colour: u8,
    ) -> bool {
        self.char_sections.rows().iter().any(|row| {
            row.race.id == u32::from(race)
                && row.gender.as_int() == gender
                && row.ty.as_int() == section
                && row.variation_index == i32::from(variation)
                && row.colour_index == i32::from(colour)
                && !row.npc_only
        })
    }

    /// Whether a requested appearance is one the race/gender can actually wear: the skin, the face
    /// (in the skin's colour), the hairstyle (in the hair colour) and — except for the Tauren and
    /// for females other than Night Elves and the Undead, who have no such sections — the facial
    /// hair (in the hair colour) must each name a `CharSections.dbc` row, and the facial-hair style
    /// a `CharacterFacialHairStyles.dbc` one.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ValidateAppearance` (:714-745)
    #[must_use]
    #[expect(
        clippy::too_many_arguments,
        reason = "upstream's ValidateAppearance signature: the five appearance bytes plus race and \
                  gender"
    )]
    pub fn validate_appearance(
        &self,
        race: u8,
        gender: u8,
        skin: u8,
        face: u8,
        hair_style: u8,
        hair_color: u8,
        facial_hair: u8,
    ) -> bool {
        /// `SECTION_TYPE_*`. upstream: classic/src/game/Server/DBCStructure.h `CharSectionType`.
        const SKIN: u8 = 0;
        const FACE: u8 = 1;
        const FACIAL_HAIR: u8 = 2;
        const HAIR: u8 = 3;
        /// `RACE_NIGHTELF`, `RACE_UNDEAD`, `RACE_TAUREN`, `GENDER_FEMALE`.
        const NIGHT_ELF: u8 = 4;
        const UNDEAD: u8 = 5;
        const TAUREN: u8 = 6;
        const FEMALE: u8 = 1;
        // "For Skin type is always 0"; "Skin Color defined as Face color, too".
        if !self.has_char_section(race, gender, SKIN, 0, skin)
            || !self.has_char_section(race, gender, FACE, face, skin)
            || !self.has_char_section(race, gender, HAIR, hair_style, hair_color)
        {
            return false;
        }
        // "These combinations don't have an entry of Type SECTION_TYPE_FACIAL_HAIR".
        let exclude_check =
            race == TAUREN || (gender == FEMALE && race != NIGHT_ELF && race != UNDEAD);
        if !exclude_check
            && !self.has_char_section(race, gender, FACIAL_HAIR, facial_hair, hair_color)
        {
            return false;
        }
        self.character_facial_hair_styles.rows().iter().any(|row| {
            row.race.id == u32::from(race)
                && row.gender.as_int() == gender
                && row.variation_id == u32::from(facial_hair)
        })
    }

    /// Adds one `CharSections.dbc` row (no texture names). `section` is the `SECTION_TYPE_*`
    /// (0 skin, 1 face, 2 facial hair, 3 hair, 4 underwear).
    ///
    /// A seam, not a stub: an [`empty`] store has no sections, so every appearance fails
    /// [`validate_appearance`] and a test cannot tell a valid look from an invalid one.
    /// upstream: `CharSectionsEntry` (`sCharSectionsStore`).
    ///
    /// # Panics
    /// If `gender` is not `0`/`1` or `section` not a `SelectionType`.
    ///
    /// [`empty`]: Self::empty
    /// [`validate_appearance`]: Self::validate_appearance
    pub fn push_char_section(
        &mut self,
        race: u8,
        gender: u8,
        section: u8,
        variation: u8,
        colour: u8,
    ) {
        use wow_dbc::vanilla_tables::char_sections::{CharSectionsKey, CharSectionsRow};
        let id = u32::try_from(self.char_sections.rows.len() + 1).unwrap_or(u32::MAX);
        self.char_sections.rows.push(CharSectionsRow {
            id: CharSectionsKey::new(id),
            race: ChrRacesKey::new(u32::from(race)),
            gender: TryFrom::try_from(i32::from(gender)).expect("gender is 0 or 1"),
            ty: TryFrom::try_from(i32::from(section)).expect("section is a SelectionType"),
            variation_index: i32::from(variation),
            colour_index: i32::from(colour),
            texture_name: [String::new(), String::new(), String::new()],
            npc_only: false,
        });
    }

    /// Adds one `CharacterFacialHairStyles.dbc` row (no geosets).
    ///
    /// A seam, not a stub: see [`push_char_section`](Self::push_char_section).
    /// upstream: `CharacterFacialHairStylesEntry` (`sCharFacialHairMap`).
    ///
    /// # Panics
    /// If `gender` is not `0`/`1`.
    pub fn push_facial_hair_style(&mut self, race: u8, gender: u8, variation: u8) {
        use wow_dbc::vanilla_tables::character_facial_hair_styles::CharacterFacialHairStylesRow;
        self.character_facial_hair_styles
            .rows
            .push(CharacterFacialHairStylesRow {
                race: ChrRacesKey::new(u32::from(race)),
                gender: TryFrom::try_from(i32::from(gender)).expect("gender is 0 or 1"),
                variation_id: u32::from(variation),
                geoset: [0; 6],
            });
    }

    /// The model display id and faction-template id for a race/gender, from `ChrRaces`.
    ///
    /// `gender` is `0` for male, anything else for female. Returns `None` if `race` is not a known
    /// race id.
    #[must_use]
    pub fn race_display_and_faction(&self, race: u8, gender: u8) -> Option<(u32, u32)> {
        let row = self.races.get(ChrRacesKey::new(u32::from(race)))?;
        let display = if gender == 0 {
            row.male_display.id
        } else {
            row.female_display.id
        };
        Some((display, row.faction.id))
    }

    /// The intro cinematic sequence id for a race (the movie shown on first login), or `0` when the
    /// race is unknown or has none. upstream: `ChrRacesEntry::CinematicSequence`.
    #[must_use]
    pub fn race_cinematic(&self, race: u8) -> u32 {
        self.races
            .get(ChrRacesKey::new(u32::from(race)))
            .map_or(0, |row| row.cinematic_sequence.id)
    }

    /// The fly-by camera a cinematic sequence is shot through, or `None` when no such sequence
    /// exists. A known sequence whose row names no camera answers `Some(0)` — the distinction
    /// matters, because the server-side camera follow is created for any sequence the client can
    /// play and only then finds it has nothing to fly along.
    ///
    /// `CinematicSequences.dbc` carries an eight-wide camera array; every 1.12 row populates only
    /// the first slot, and upstream's struct reads exactly that one field.
    ///
    /// upstream: `CinematicSequencesEntry::cinematicCamera` (`m_camera[8]`, format `"nxixxxxxxx"`)
    #[must_use]
    pub fn sequence_camera(&self, sequence: u32) -> Option<u32> {
        self.cinematic_sequences
            .get(CinematicSequencesKey::new(sequence))
            .map(|row| row.cinematic_camera_1.first().copied().unwrap_or(0))
    }

    /// One cinematic camera's world origin `(x, y, z)` and origin facing, and the client model whose
    /// spline the path is stored in. `None` when the camera id is unknown.
    ///
    /// upstream: `CinematicCameraEntry` (`Origin`, `OriginFacing`, `Model`)
    #[must_use]
    pub fn cinematic_camera(&self, camera: u32) -> Option<(f32, f32, f32, f32, &str)> {
        self.cinematic_cameras
            .get(CinematicCameraKey::new(camera))
            .map(|row| {
                (
                    row.location_x,
                    row.location_y,
                    row.location_z,
                    row.rotation,
                    row.model.as_str(),
                )
            })
    }

    /// Whether a unit of faction-template `attacker` is hostile to one of faction-template `target`.
    ///
    /// The map's client directory name (`Map.dbc` internal name, e.g. `Azeroth`), used to
    /// locate its navigation data.
    #[must_use]
    pub fn map_internal_name(&self, map_id: u32) -> Option<&str> {
        self.maps
            .rows()
            .iter()
            .find(|row| row.id.id == map_id)
            .map(|row| row.internal_name.as_str())
    }

    /// The `Map.dbc` `InstanceType` of `map_id` (`0` = open-world continent, `1` = 5-man dungeon,
    /// `2` = raid, `3` = battleground), or `None` if the map is absent from the DBC. The caller
    /// uses `Some(0)` to mean "portable today" — an instanced target still needs the instance
    /// subsystem. upstream: `MapEntry::IsDungeon`/`IsContinent` via `sMapStore.LookupEntry`.
    #[must_use]
    pub fn map_instance_type(&self, map_id: u32) -> Option<u32> {
        self.maps
            .rows()
            .iter()
            .find(|row| row.id.id == map_id)
            .map(|row| u32::from(row.instance_type.as_int()))
    }

    /// The map's player-facing name in the `locale_slot`-th locale (`Blackrock Depths`), as the
    /// client shows it — distinct from [`Self::map_internal_name`], which is the directory name the
    /// nav data is filed under. Empty for a map absent from the DBC, and for a locale slot this
    /// build of `Map.dbc` carries no string in (see [`locale_string`] on why that is not filled in
    /// from another slot).
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `MapEntry::name`, read as
    /// `name[GetSessionDbcLocale()]`
    #[must_use]
    pub fn map_name(&self, map_id: u32, locale_slot: usize) -> &str {
        self.maps
            .rows()
            .iter()
            .find(|row| row.id.id == map_id)
            .map_or("", |row| locale_string(&row.map_name, locale_slot))
    }

    /// Whether `map_id` is a 5-man (non-raid) dungeon — `Map.dbc` `InstanceType == GROUP_INSTANCE`.
    /// Elite kills here award 2.5× XP instead of the open-world/raid 2.0×.
    /// upstream: `Map::IsNoRaid` / `IsNonRaidDungeon`.
    #[must_use]
    pub fn is_non_raid_dungeon(&self, map_id: u32) -> bool {
        self.maps
            .rows()
            .iter()
            .find(|row| row.id.id == map_id)
            // `InstanceType::GROUP_INSTANCE == 0x1` (a 5-man dungeon).
            .is_some_and(|row| row.instance_type.as_int() == 0x1)
    }

    /// Whether `map_id` is a raid — `Map.dbc` `InstanceType == RAID` (`0x2`). Drives the
    /// permanent instance bind a flagged boss kill applies. upstream: `Map::IsRaid`.
    #[must_use]
    pub fn is_raid(&self, map_id: u32) -> bool {
        self.maps
            .rows()
            .iter()
            .find(|row| row.id.id == map_id)
            .is_some_and(|row| row.instance_type.as_int() == 0x2)
    }

    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::IsHostileTo` — the target's
    /// faction in the attacker's enemy list forces hostility, in its friend list forces peace, otherwise
    /// the attacker's hostile group mask is tested against the target's faction group. Unknown templates
    /// are treated as non-hostile.
    #[must_use]
    pub fn is_hostile(&self, attacker: u32, target: u32) -> bool {
        let (Some(attacker), Some(target)) = (
            self.faction_templates
                .get(FactionTemplateKey::new(attacker)),
            self.faction_templates.get(FactionTemplateKey::new(target)),
        ) else {
            return false;
        };
        let target_faction = target.faction.id;
        if target_faction != 0 {
            if attacker.enemies.contains(&target_faction) {
                return true;
            }
            if attacker.friends.contains(&target_faction) {
                return false;
            }
        }
        attacker.enemy_group.id & target.faction_group.id != 0
    }

    /// Whether `template` is neutral to everyone: it names no enemy faction and carries no enemy or
    /// friend group mask. An unknown template is not.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::IsNeutralToAll`
    /// (:441-447)
    #[must_use]
    pub fn is_neutral_to_all(&self, template: u32) -> bool {
        self.faction_templates
            .get(FactionTemplateKey::new(template))
            .is_some_and(|row| {
                row.enemies.iter().all(|&enemy| enemy == 0)
                    && row.enemy_group.id == 0
                    && row.friend_group.id == 0
            })
    }

    /// Whether `template` is a *contested-guard* faction — one that attacks any player carrying
    /// `PLAYER_FLAGS_CONTESTED_PVP`, regardless of standing or the static faction masks. Eight
    /// templates carry the bit in 1.12 (121 Booty Bay, 475 Gadgetzan, 637 Ratchet, 854 Everlook,
    /// 1254 Moonglade/Cenarion, 1615 + 1635 Steamwheedle, 1625 Argent Dawn). An unknown template
    /// is not one.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::IsContestedGuardFaction`
    /// (`factionFlags & FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS`, `0x00001000`,
    /// DBCEnums.h:87)
    #[must_use]
    pub fn is_contested_guard_faction(&self, template: u32) -> bool {
        /// upstream: classic/src/game/Server/DBCEnums.h
        /// `FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS`
        const FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS: u16 = 0x1000;
        self.faction_templates
            .get(FactionTemplateKey::new(template))
            .is_some_and(|row| {
                row.flags.as_int() & FACTION_TEMPLATE_FLAG_ATTACK_PVP_ACTIVE_PLAYERS != 0
            })
    }

    /// The raw `FactionTemplate.dbc` flag word of `template`, or `None` when the template is not in
    /// the table.
    ///
    /// The tri-state is the point, not an accident: `CreatureAI::OnCallForHelp` reads its two
    /// call-for-help bits **only inside** `if (FactionTemplateEntry const* factionTemplate = ...)`,
    /// so a creature whose template is missing falls straight through to `AttackStart` instead of
    /// being treated as "flags 0" (which would mean *never respond*). Collapsing this to a `bool`
    /// pair would silently swap those two outcomes for every unknown template.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::factionFlags`
    #[must_use]
    pub fn faction_template_flags(&self, template: u32) -> Option<u16> {
        self.faction_templates
            .get(FactionTemplateKey::new(template))
            .map(|row| row.flags.as_int())
    }

    /// A `FactionTemplate.dbc` entry's own faction-group mask (`FACTION_GROUP_MASK_PLAYER` 1,
    /// `_ALLIANCE` 2, `_HORDE` 4, `_MONSTER` 8), or `None` for a template the DBC lacks.
    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::factionGroupMask`.
    #[must_use]
    pub fn faction_template_group_mask(&self, template: u32) -> Option<u32> {
        self.faction_templates
            .get(FactionTemplateKey::new(template))
            .map(|row| row.faction_group.id)
    }

    /// Overwrites the flag word of an already-pushed faction template.
    ///
    /// A seam, not a stub: [`push_faction_template`] writes the flag column as `Default` (no
    /// flags), so on an [`empty`] store [`faction_template_flags`] answers `Some(0)` for every
    /// template — which reads as "never responds to a call for help" and makes every assistance
    /// test assert the *silent* arm whether the responder logic exists or not. Measured against the
    /// shipped 1.12 `FactionTemplate.dbc` (314 rows): 191 templates carry
    /// `FACTION_TEMPLATE_RESPOND_TO_CALL_FOR_HELP` (`0x1`) and 7 carry
    /// `FACTION_TEMPLATE_FLEE_FROM_CALL_FOR_HELP` (`0x400`), so `Some(0)` is the *rare* production
    /// state, not the common one.
    ///
    /// [`push_faction_template`]: Self::push_faction_template
    /// [`faction_template_flags`]: Self::faction_template_flags
    /// [`empty`]: Self::empty
    pub fn set_faction_template_flags(&mut self, template: u32, flags: u16) {
        for row in &mut self.faction_templates.rows {
            if row.id.id == template {
                row.flags = wow_world_base::vanilla::PvpFlags::new(flags);
            }
        }
    }

    /// Whether a unit of faction-template `attacker` is friendly to one of faction-template
    /// `target` — the gate a player-initiated attack must fail (you cannot swing at a friend).
    ///
    /// The list precedence mirrors [`Self::is_hostile`]: the target's faction in the attacker's
    /// friend list forces friendliness, in its enemy list forces non-friendliness. Unknown templates
    /// are treated as non-friendly (so a missing template stays attackable).
    ///
    /// **The group test is a SYMMETRIC OR, and that asymmetry with `is_hostile` is deliberate
    /// upstream, not an oversight to tidy away.** `IsFriendlyTo` ends
    /// `(friendGroupMask & entry.factionGroupMask) || (factionGroupMask & entry.friendGroupMask)`
    /// — either side naming the other as a friend group is enough — while `IsHostileTo` ends with
    /// the single `(enemyGroupMask & entry.factionGroupMask)`. Carrying only the first arm here made
    /// every template that is friendly to everyone but claims no faction group of its own read as
    /// hostile-or-neutral: the classic *Friendly* template 35 (`factionGroup = 0`,
    /// `friendGroup = 1`) sits on **2,273 live spawns** and answered "not friendly" to every player.
    /// Measured over `FactionTemplate.dbc`: 2,422 of 98,596 ordered pairs disagreed between the two
    /// arms, 670 of them spawn-backed on both sides.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::IsFriendlyTo` (:415).
    #[must_use]
    pub fn is_friendly(&self, attacker: u32, target: u32) -> bool {
        let (Some(attacker), Some(target)) = (
            self.faction_templates
                .get(FactionTemplateKey::new(attacker)),
            self.faction_templates.get(FactionTemplateKey::new(target)),
        ) else {
            return false;
        };
        let target_faction = target.faction.id;
        if target_faction != 0 {
            if attacker.enemies.contains(&target_faction) {
                return false;
            }
            if attacker.friends.contains(&target_faction) {
                return true;
            }
        }
        attacker.friend_group.id & target.faction_group.id != 0
            || attacker.faction_group.id & target.friend_group.id != 0
    }
}

/// Whether `(x, y, z)` lies inside the area trigger `entry`'s volume (radius sphere or oriented box)
/// with `delta` yards of slack. The caller checks the map id. upstream: the radius/box branches of
/// `IsPointInAreaTriggerZone`.
fn area_trigger_contains(
    entry: &wow_dbc::vanilla_tables::area_trigger::AreaTriggerRow,
    x: f32,
    y: f32,
    z: f32,
    delta: f32,
) -> bool {
    let (dx, dy, dz) = (
        x - entry.location_x,
        y - entry.location_y,
        z - entry.location_z,
    );
    if entry.radius > 0.0 {
        let dist2 = dx * dx + dy * dy + dz * dz;
        let reach = entry.radius + delta;
        return dist2 <= reach * reach;
    }
    // Box trigger: rotate into the box frame, then per-axis half-extent checks.
    let (sin, cos) = entry.box_yaw.sin_cos();
    let rot_x = dx * cos + dy * sin;
    let rot_y = -dx * sin + dy * cos;
    rot_x.abs() <= entry.box_length * 0.5 + delta
        && rot_y.abs() <= entry.box_width * 0.5 + delta
        && dz.abs() <= entry.box_height * 0.5 + delta
}

/// Reads and parses one DBC table from `dir`, keyed off the table's own [`DbcTable::FILENAME`].
fn load_table<T: DbcTable>(dir: &Path) -> Result<T, Error> {
    let path = dir.join(T::FILENAME);
    let file = File::open(&path).map_err(|source| Error::Open {
        path: path.clone(),
        source,
    })?;
    let table =
        T::read(&mut BufReader::new(file)).map_err(|source| Error::Parse { path, source })?;
    tracing::debug!(
        file = T::FILENAME,
        rows = table.rows().len(),
        "loaded DBC table"
    );
    Ok(table)
}

/// Whether a `ChatChannels.dbc` name pattern matches a channel name: a pattern carrying the `%s`
/// zone placeholder has the placeholder stripped and the remainder matched as a substring
/// *anywhere* in the name (not anchored to either end, and never trimmed); a pattern without one
/// is a full compare.
///
/// upstream: classic/src/game/Server/DBCStores.cpp `GetChatChannelsEntryFor`
fn chat_channel_pattern_matches(pattern: &str, wanted: &str) -> bool {
    match pattern.split_once("%s") {
        Some((prefix, "")) => wanted.contains(prefix),
        Some((prefix, suffix)) => wanted.contains(&format!("{prefix}{suffix}")),
        None => wanted == pattern,
    }
}

#[cfg(test)]
mod tests {
    /// The ability pass of `LoadSpellChains` links a `SkillLineAbility` forward spell only when that
    /// forward spell is itself listed in `SkillLineAbility` ("some forward spells still exist but
    /// excluded from real use as ranks and not listed in skill abilities now" — the zzOLD 7390
    /// Sweeping Strikes after 355 Taunt), and forces Apprentice Herb Gathering 2366's missing
    /// forward to 2368 ("by some strange reason < 3.x clients not have forward spell for 2366").
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (:1339-1353)
    #[test]
    fn ability_rank_links_apply_the_forward_filters_and_the_herb_gathering_case() {
        let mut dbc = Dbc::empty();
        // (spell, forward): Taunt points at an unlisted spell; Apprentice Herb Gathering has no
        // forward of its own; the higher Herb Gathering ranks chain normally.
        for (spell, forward) in [
            (355_u32, 7390_u32),
            (2366, 0),
            (2368, 3570),
            (3570, 11_993),
            (11_993, 0),
        ] {
            dbc.push_skill_line_ability(spell, 182);
            if let Some(row) = dbc.skill_line_abilities.rows.last_mut() {
                row.acquire_method = i32::try_from(forward).expect("fits");
            }
        }

        let mut links: Vec<(u32, u32)> = dbc.ability_rank_links().collect();
        links.sort_unstable();

        assert_eq!(links, vec![(2366, 2368), (2368, 3570), (3570, 11_993)]);
    }

    /// A player's native size is the PRODUCT of the display row's scale and its model row's scale,
    /// because the two Tauren genders each carry their factor on a different row: male 59 is 1.35
    /// from `CreatureDisplayInfo`, female 60 is 1.25 from `CreatureModelData`. Reading either row
    /// alone leaves one of the two genders at 1.0 — the undersized Tauren this pins against.
    ///
    /// Gnomes (1.15) are in here because they are the second affected race and the reason this is
    /// not a Tauren special case; a human at 1.0 pins that the multiply is not scaling everyone.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::GetNativeScale`
    #[test]
    fn native_scale_multiplies_the_display_row_by_its_model_row() {
        let mut dbc = Dbc::empty();
        // The shipped 1.12 values: (display scale, model scale) per player display id.
        dbc.push_display_model(49, 1.0, 1.0); // Human male
        dbc.push_display_model(59, 1.35, 1.0); // Tauren male — factor on the display row
        dbc.push_display_model(60, 1.0, 1.25); // Tauren female — factor on the model row
        dbc.push_display_model(1563, 1.15, 1.0); // Gnome male

        assert!(
            (dbc.native_scale(49) - 1.0).abs() < f32::EPSILON,
            "a human is native size"
        );
        assert!(
            (dbc.native_scale(59) - 1.35).abs() < f32::EPSILON,
            "a Tauren male takes 1.35 from its display row"
        );
        assert!(
            (dbc.native_scale(60) - 1.25).abs() < f32::EPSILON,
            "a Tauren female takes 1.25 from its MODEL row, which the display row alone misses"
        );
        assert!(
            (dbc.native_scale(1563) - 1.15).abs() < f32::EPSILON,
            "gnomes are undersized by the same bug, not just Tauren"
        );
        assert!(
            (dbc.native_scale(4242) - 1.0).abs() < f32::EPSILON,
            "an unknown display id is native size, never an invisible zero"
        );
    }

    /// `map_area` prefers the map's ZONE-level row, because that is the level graveyard links are
    /// keyed at.
    ///
    /// A WMO-only instance never resolves an area from its position, so this reverse lookup is the
    /// only thing standing between an instance death and the faction-default graveyard — see the
    /// note on the function and in-game report 95 (died in Molten Core, released at Razor Hill).
    #[test]
    fn map_area_prefers_the_zone_level_row_over_a_sub_area() {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;

        let mut dbc = Dbc::empty();
        // A sub-area listed BEFORE its zone, so a naive "first row on the map" would take it.
        dbc.push_area(2718, 409);
        if let Some(sub) = dbc.area_tables.rows.last_mut() {
            sub.parent_area_table = AreaTableKey::new(2717);
        }
        dbc.push_area(2717, 409);
        dbc.push_area(1, 0);

        assert_eq!(
            dbc.map_area(409),
            Some(2717),
            "the zone-level row wins over a sub-area listed earlier"
        );
        assert_eq!(dbc.map_area(4242), None, "a map with no areas has none");
    }

    use super::*;

    /// A 1.12 localized string column is EIGHT slots, and slot `n` is `LocaleConstant` `n` — the
    /// binary layout the whole DBC-locale axis rests on.
    ///
    /// The order matters more than the count: `wow_dbc` labels slots 4 and 5 `en_cn`/`en_tw` where
    /// upstream calls them zhCN/zhTW, so reading the field names as if they were locale names puts
    /// Chinese sessions on Spanish strings. This pins the positions instead.
    ///
    /// Mutation: swapping any two arms of [`locale_string`] (say `4 => &text.en_tw`, `5 =>
    /// &text.en_cn`) fails this and only this test — nothing else in the workspace asserts on a
    /// specific slot number.
    ///
    /// upstream: classic/src/game/Server/DBCfmt.h `MapEntryfmt` (the eight `'s'` characters),
    /// classic/src/game/Globals/Locales.h `LocaleConstant`
    #[test]
    fn a_localized_column_is_eight_slots_in_locale_constant_order() {
        // Arrange: one string per slot, named for the locale that slot belongs to.
        let text = LocalizedString {
            en_gb: "enUS".to_owned(),
            ko_kr: "koKR".to_owned(),
            fr_fr: "frFR".to_owned(),
            de_de: "deDE".to_owned(),
            en_cn: "zhCN".to_owned(),
            en_tw: "zhTW".to_owned(),
            es_es: "esES".to_owned(),
            es_mx: "esMX".to_owned(),
            flags: 0,
        };

        // Act / Assert: slot n is LocaleConstant n, for the seven 1.12 locales…
        assert_eq!(locale_string(&text, 0), "enUS");
        assert_eq!(locale_string(&text, 1), "koKR");
        assert_eq!(locale_string(&text, 2), "frFR");
        assert_eq!(locale_string(&text, 3), "deDE");
        assert_eq!(locale_string(&text, 4), "zhCN");
        assert_eq!(locale_string(&text, 5), "zhTW");
        assert_eq!(locale_string(&text, 6), "esES");
        // …plus the eighth slot the file format carries but `MAX_LOCALE` (7) never names.
        assert_eq!(DBC_LOCALE_SLOTS, 8);
        assert_eq!(locale_string(&text, 7), "esMX");
        // Past the column, there is nothing — upstream cannot express such an index at all.
        assert_eq!(locale_string(&text, 8), "");
    }

    /// A locale directory fills only the slots the base table left EMPTY; it never overwrites one
    /// that already has a string.
    ///
    /// This is what makes the overlay safe to run once per installed locale: `dbc/deDE/Map.dbc` in a
    /// vanilla client carries the German name in slot 3 *and* the English name in slot 0, so a merge
    /// that overwrote would let the last locale directory on disk decide what English readers see.
    ///
    /// Mutation: dropping the `is_empty()` guard from [`fill_empty_locale_slots`] fails this and
    /// only this test.
    ///
    /// upstream: classic/src/shared/Database/DBCFileLoader.cpp `AutoProduceStrings` —
    /// `if (!*slot || !**slot)` (:292)
    #[test]
    fn a_locale_overlay_fills_only_the_empty_slots() {
        // Arrange: the base table has English; the locale file has German AND its own English.
        let mut base = LocalizedString {
            en_gb: "Shadowfang Keep".to_owned(),
            ..LocalizedString::default()
        };
        let overlay = LocalizedString {
            en_gb: "Shadowfang Keep (deDE build)".to_owned(),
            de_de: "Burg Shadowfang".to_owned(),
            ..LocalizedString::default()
        };

        // Act
        fill_empty_locale_slots(&mut base, &overlay);

        // Assert: the German slot is filled…
        assert_eq!(base.de_de, "Burg Shadowfang");
        // …and the English one is untouched, not replaced by the locale build's copy.
        assert_eq!(base.en_gb, "Shadowfang Keep");
        // Slots neither file carries stay empty rather than inheriting slot 0.
        assert_eq!(base.fr_fr, "");
    }

    /// `.go zonexy` feeds two 0..100 client-map percentages through the zone's `WorldMapArea.dbc`
    /// box. The client stores X in top/bottom and Y in left/right AND swaps the pair relative to
    /// world axes, so the inputs are swapped before scaling — a conversion that silently produces
    /// mirrored coordinates if either half is dropped.
    /// upstream: classic/src/game/Server/DBCStores.cpp `Zone2MapCoordinates`
    #[test]
    fn zone_map_coordinates_swap_then_scale_by_the_world_map_area_box() {
        use wow_dbc::vanilla_tables::area_table::AreaTableKey;
        use wow_dbc::vanilla_tables::world_map_area::{WorldMapArea, WorldMapAreaKey};
        use wow_dbc::vanilla_tables::world_map_continent::WorldMapContinentKey;

        // Arrange: one zone (area 12) whose box is x 100..200 (top/bottom), y 300..500
        // (left/right).
        let mut dbc = Dbc::empty();
        dbc.world_map_areas = WorldMapArea {
            rows: vec![wow_dbc::vanilla_tables::world_map_area::WorldMapAreaRow {
                id: WorldMapAreaKey::new(1),
                world_map_continent: WorldMapContinentKey::new(0),
                area_table: AreaTableKey::new(12),
                area_name: "Elwynn Forest".to_owned(),
                location_left: 300.0,
                location_right: 500.0,
                location_top: 100.0,
                location_bottom: 200.0,
            }],
        };

        // Act: the client's (x=25, y=75).
        let converted = dbc.zone_to_map_coordinates(12, 25.0, 75.0);

        // Assert: the pair is swapped first, so world-x comes from the CLIENT's y and vice versa —
        // x = 75 * (100/100) + 100 = 175, y = 25 * (200/100) + 300 = 350.
        assert_eq!(converted, Some((175.0, 350.0)));

        // A zone with no row (or a degenerate box) is "not listed" and converts to nothing.
        assert_eq!(dbc.zone_to_map_coordinates(9999, 25.0, 75.0), None);
    }

    #[test]
    fn a_built_in_channel_pattern_matches_anywhere_in_the_name() {
        // Arrange: the vanilla ChatChannels.dbc patterns as the client spells them.
        // Act / Assert: the ordinary client name matches, as does a name with the placeholder's
        // zone omitted entirely (upstream strips "%s" and asks only whether the remainder occurs
        // anywhere in the name).
        assert!(chat_channel_pattern_matches(
            "General - %s",
            "General - Elwynn Forest"
        ));
        assert!(chat_channel_pattern_matches("General - %s", "General - "));
        // A name with leading garbage still matches upstream's substring `find`.
        assert!(chat_channel_pattern_matches(
            "General - %s",
            "xxGeneral - Elwynn Forest"
        ));
        // The space after the pattern's prefix is significant — upstream never trims it.
        assert!(!chat_channel_pattern_matches(
            "General - %s",
            "General -Elwynn Forest"
        ));
        // The match is case-sensitive: a differently-cased name is a custom channel upstream.
        assert!(!chat_channel_pattern_matches(
            "General - %s",
            "general - elwynn forest"
        ));
        // A pattern without a placeholder is a full compare, not a substring test.
        assert!(chat_channel_pattern_matches("WorldDefense", "WorldDefense"));
        assert!(!chat_channel_pattern_matches(
            "WorldDefense",
            "WorldDefense - Orgrimmar"
        ));
    }

    /// The shipped `AuctionHouse.dbc`: the six faction houses take 5% deposit and 5% cut, the
    /// goblin house (7) 25% and 15%. upstream: `AuctionHouseEntry` (`"niiixxxxxxxxx"`).
    #[test]
    #[ignore = "needs data/dbc; run explicitly"]
    fn the_real_auction_house_dbc_carries_the_deposit_and_cut_percentages() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/dbc");
        let dbc = Dbc::load(dir).expect("data/dbc loads");
        for house in 1..=6 {
            assert_eq!(
                dbc.auction_house_rates(house),
                Some((5, 5)),
                "house {house}"
            );
        }
        assert_eq!(dbc.auction_house_rates(7), Some((25, 15)));
        assert_eq!(dbc.auction_house_rates(8), None);
    }

    #[test]
    #[ignore = "needs data/dbc; run explicitly"]
    fn the_real_chat_channels_dbc_gives_guild_recruitment_the_guilded_join_gate_flags() {
        // Arrange: the shipped ChatChannels.dbc.
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/dbc");
        let dbc = Dbc::load(dir).expect("data/dbc loads");

        // Act / Assert: GuildRecruitment is the only channel whose flag byte is 0x38, the value
        // `Channel::Join` compares against when it silently refuses a guilded player.
        assert_eq!(
            dbc.chat_channel_flags("GuildRecruitment - Stormwind City"),
            Some(0x38)
        );
        assert_eq!(
            dbc.chat_channel_flags("General - Elwynn Forest"),
            Some(0x18)
        );
        assert_eq!(dbc.chat_channel_flags("Trade - Stormwind City"), Some(0x3C));
        assert_eq!(dbc.chat_channel_flags("LookingForGroup"), Some(0x18));
        assert_eq!(dbc.chat_channel_flags("MyCustomChannel"), None);
    }

    /// The pet-family candidate walk hangs off `CreatureFamily.skillLine[0..1]`, which `wow_dbc`
    /// mis-names as `pet_food_mask`/`pet_talent_type`. Reading the wrong pair yields an empty (or
    /// nonsensical) candidate set and `LearnPetPassives` silently teaches nothing — the exact
    /// failure mode the port already had. This pins the reading against the shipped table.
    ///
    /// upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores` (:365-379)
    #[test]
    #[ignore = "needs data/dbc; run explicitly"]
    fn the_real_creature_family_dbc_reaches_pet_skill_lines() {
        // Arrange: the shipped CreatureFamily.dbc + SkillLineAbility.dbc.
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/dbc");
        let dbc = Dbc::load(dir).expect("data/dbc loads");

        // Act
        let candidates = dbc.pet_family_ability_candidates();

        // Assert: family 1 is Wolf, whose pet skill line is 208 — the same field the diet note
        // says holds `skillLine[0]`. Its abilities must show up under family 1.
        let wolf: Vec<u32> = candidates
            .iter()
            .filter(|&&(family, _)| family == 1)
            .map(|&(_, spell)| spell)
            .collect();
        // Read against the shipped tables: 99 abilities on the Wolf line, 1820 pairs in all. The
        // upper bound is the real check — reading the WRONG column pair would either find nothing
        // or sweep in a whole unrelated skill line.
        assert_eq!(wolf.len(), 99, "the Wolf family's skill line");
        assert_eq!(candidates.len(), 1820, "every pet-family ability pair");
        assert!(
            candidates.iter().all(|&(family, _)| family != 0),
            "family 0 is never a teacher"
        );
    }

    #[test]
    fn a_missing_directory_is_an_open_error() {
        // Act
        let result = Dbc::load("/nonexistent-dbc-dir");

        // Assert
        assert!(matches!(result, Err(Error::Open { .. })));
    }

    #[test]
    fn area_trigger_contains_respects_the_radius_and_slack() {
        use wow_dbc::vanilla_tables::area_trigger::{AreaTriggerKey, AreaTriggerRow};
        use wow_dbc::vanilla_tables::map::MapKey;
        // A 10-yard radius sphere at (100, 100, 50).
        let row = AreaTriggerRow {
            id: AreaTriggerKey::new(7),
            map: MapKey::new(0),
            location_x: 100.0,
            location_y: 100.0,
            location_z: 50.0,
            radius: 10.0,
            box_length: 0.0,
            box_width: 0.0,
            box_height: 0.0,
            box_yaw: 0.0,
        };
        // Dead centre is inside; a point 9y away is inside; 12y away is outside (radius 10).
        assert!(area_trigger_contains(&row, 100.0, 100.0, 50.0, 0.5));
        assert!(area_trigger_contains(&row, 109.0, 100.0, 50.0, 0.5));
        assert!(!area_trigger_contains(&row, 112.0, 100.0, 50.0, 0.5));
        // The slack widens the volume: 10.4y is inside only with 0.5y slack.
        assert!(area_trigger_contains(&row, 110.4, 100.0, 50.0, 0.5));
        assert!(!area_trigger_contains(&row, 110.4, 100.0, 50.0, 0.0));
    }

    /// The two enumerating accessors the `.trigger`/`.list areatriggers` readouts walk. Upstream
    /// sweeps `sAreaTriggerStore` row by row and filters on `mapid`; `area_triggers_containing` is
    /// the plural of [`Dbc::area_trigger_containing`] — `.trigger active` prints EVERY volume the
    /// caller stands in, not just the first.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `HandleTriggerActiveCommand`/`HandleTriggerNearCommand`
    #[test]
    fn area_trigger_enumeration_filters_by_map_and_lists_every_containing_volume() {
        use wow_dbc::vanilla_tables::area_trigger::{AreaTriggerKey, AreaTriggerRow};
        use wow_dbc::vanilla_tables::map::MapKey;

        let sphere = |id: u32, map: u32, x: f32| AreaTriggerRow {
            id: AreaTriggerKey::new(id),
            map: MapKey::new(map),
            location_x: x,
            location_y: 0.0,
            location_z: 0.0,
            radius: 10.0,
            box_length: 0.0,
            box_width: 0.0,
            box_height: 0.0,
            box_yaw: 0.0,
        };
        // Arrange: two overlapping volumes on map 0 and one on map 1.
        let mut dbc = Dbc::empty();
        dbc.area_triggers.rows = vec![sphere(1, 0, 0.0), sphere(2, 0, 5.0), sphere(3, 1, 0.0)];

        // Act / Assert: the map filter is upstream's `atEntry->mapid != GetMapId()` `continue`.
        let on_map: Vec<u32> = dbc
            .area_triggers_on_map(0)
            .map(|volume| volume.id)
            .collect();
        assert_eq!(on_map, vec![1, 2]);
        // A point 2y from the first centre sits in BOTH map-0 spheres.
        assert_eq!(
            dbc.area_triggers_containing(0, 2.0, 0.0, 0.0, 0.0)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        // 14y out has left the first sphere but is still 9y inside the second.
        assert_eq!(
            dbc.area_triggers_containing(0, 14.0, 0.0, 0.0, 0.0)
                .collect::<Vec<_>>(),
            vec![2]
        );
        // The map-1 volume is never reported for a map-0 caller standing on its centre.
        assert!(
            dbc.area_triggers_containing(0, 0.0, 0.0, 0.0, 0.0)
                .all(|id| id != 3)
        );
    }

    #[test]
    fn talent_rank_positions_are_cumulative_points_capped_at_five_ranks() {
        use wow_dbc::vanilla_tables::spell::SpellKey;
        use wow_dbc::vanilla_tables::talent::{TalentKey, TalentRow};
        use wow_dbc::vanilla_tables::talent_tab::TalentTabKey;

        let row = |id: u32, spell_rank: [u32; 9]| TalentRow {
            id: TalentKey::new(id),
            tab: TalentTabKey::new(1),
            tier: 0,
            column_index: 0,
            spell_rank,
            prereq_talents: [0; 3],
            prereq_ranks: [0; 3],
            flags: 0,
            required_spell: SpellKey::new(0),
        };
        let talents = Talent {
            // A three-rank talent, a one-rank talent, and a (malformed) sixth rank that must be ignored
            // to stay identical to the five-rank sweep.
            rows: vec![
                row(1, [101, 102, 103, 0, 0, 0, 0, 0, 0]),
                row(2, [201, 0, 0, 0, 0, 0, 0, 0, 0]),
                row(3, [301, 302, 303, 304, 305, 306, 0, 0, 0]),
            ],
        };

        let positions = build_talent_rank_positions(&talents);

        // Each rank spell maps to its owning talent and weighs rank_index + 1 (cumulative points to
        // reach it).
        assert_eq!(positions.get(&101), Some(&(1, 1)));
        assert_eq!(positions.get(&102), Some(&(1, 2)));
        assert_eq!(positions.get(&103), Some(&(1, 3)));
        assert_eq!(positions.get(&201), Some(&(2, 1)));
        assert_eq!(positions.get(&305), Some(&(3, 5)));
        // The sixth slot is beyond MAX_TALENT_RANK and is not counted.
        assert_eq!(positions.get(&306), None);
        // Non-talent spells have no position.
        assert_eq!(positions.get(&999), None);

        // The owning talent id is what makes the spent-point total independent of the spellbook's
        // shape. Both shapes the two learn paths produce must cost the same: `learn_talent` unlearns
        // the prior rank so only the top one is present, while a book saved before that pruning
        // existed still holds the whole ladder. Charging a talent once for its HIGHEST held rank
        // gives 3 + 1 = 4 either way; summing per row would bill the ladder 1+2+3 + 1 = 7 and drive
        // `Player::UpdateFreeTalentPoints` into its force-wipe.
        let spent = |book: &[u32]| -> u32 {
            let mut per_talent = std::collections::HashMap::new();
            for spell in book {
                if let Some(&(talent, weight)) = positions.get(spell) {
                    let held = per_talent.entry(talent).or_insert(0_u32);
                    *held = (*held).max(weight);
                }
            }
            per_talent.values().sum()
        };
        assert_eq!(spent(&[101, 102, 103, 201]), 4, "stored ladder");
        assert_eq!(spent(&[103, 201]), 4, "pruned book — identical cost");
    }

    /// Talent rank chains come off `Talent.dbc`'s `RankID` ladder: each multi-rank talent yields its
    /// consecutive `(prev, rank)` links, a single-rank talent yields none (upstream's
    /// `if (!talentInfo->RankID[1]) continue;`), and the sweep stops at the five-rank cap.
    ///
    /// upstream: classic/src/game/Spells/SpellMgr.cpp `SpellMgr::LoadSpellChains` (the
    /// "load known data for talents" pass, :1289-1314)
    #[test]
    fn talent_rank_links_walk_each_multi_rank_ladder() {
        use wow_dbc::vanilla_tables::spell::SpellKey;
        use wow_dbc::vanilla_tables::talent::{TalentKey, TalentRow};
        use wow_dbc::vanilla_tables::talent_tab::TalentTabKey;

        let row = |id: u32, spell_rank: [u32; 9]| TalentRow {
            id: TalentKey::new(id),
            tab: TalentTabKey::new(1),
            tier: 0,
            column_index: 0,
            spell_rank,
            prereq_talents: [0; 3],
            prereq_ranks: [0; 3],
            flags: 0,
            required_spell: SpellKey::new(0),
        };
        let mut dbc = Dbc::empty();
        dbc.talents = Talent {
            rows: vec![
                // Improved Mend Pet's real two ranks, a single-rank talent (no links), and a
                // malformed six-rank ladder whose sixth slot is beyond the cap.
                row(1, [19_572, 19_573, 0, 0, 0, 0, 0, 0, 0]),
                row(2, [19_552, 0, 0, 0, 0, 0, 0, 0, 0]),
                row(3, [301, 302, 303, 304, 305, 306, 0, 0, 0]),
            ],
        };

        let links: Vec<(u32, u32)> = dbc.talent_rank_links().collect();

        assert_eq!(
            links,
            vec![
                (19_572, 19_573),
                (301, 302),
                (302, 303),
                (303, 304),
                (304, 305),
            ],
            "consecutive links per ladder, none for a single rank, capped at five ranks"
        );
    }

    /// Loads the real extracted tables. Point `MANGOS_DATA_DIR` at a directory produced by
    /// `cargo run -p extractor -- dbc --client <client> --out <dir>` and run with
    /// `cargo nextest run -p dbc --run-ignored all`.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn negative_duration_bases_flatten_to_their_absolute_value() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act / Assert: index 427 (resurrection sickness 15007) stores base -600000 —
        // the reference's GetSpellDuration flattens it to abs() = the full 10 minutes.
        assert_eq!(dbc.spell_duration_ms(427), 600_000);
    }

    /// The REAL 1.12 client tables, not a fixture: the four player displays whose native size is
    /// not 1.0. This is the check a hand-built fixture cannot make — that `wow_dbc` maps the
    /// columns this reads onto the fields Blizzard actually shipped, so a silent field-order change
    /// in the parser cannot hand every race a plausible-looking 1.0 again.
    /// Same harness as [`negative_duration_bases_flatten_to_their_absolute_value`].
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn the_shipped_dbcs_size_tauren_and_gnome_players_above_native() {
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Tauren male 59 and female 60 (the reported bug), then both gnome models...
        for (display, expected, who) in [
            (59, 1.35_f32, "Tauren male"),
            (60, 1.25, "Tauren female"),
            (1563, 1.15, "gnome male"),
            (1564, 1.15, "gnome female"),
            // ...and every other player model really is native size.
            (49, 1.0, "human male"),
            (50, 1.0, "human female"),
            (51, 1.0, "orc male"),
            (52, 1.0, "orc female"),
            (53, 1.0, "dwarf male"),
            (54, 1.0, "dwarf female"),
            (55, 1.0, "night elf male"),
            (56, 1.0, "night elf female"),
            (57, 1.0, "undead male"),
            (58, 1.0, "undead female"),
            (1478, 1.0, "troll male"),
            (1479, 1.0, "troll female"),
        ] {
            let scale = dbc.native_scale(display);
            assert!(
                (scale - expected).abs() < f32::EPSILON,
                "{who} (display {display}) is {expected}, read back {scale}"
            );
        }
    }

    /// Pins the three-way collapse `spell_duration_ms` performs onto `0`, because only ONE of the
    /// three is permanent and the aura layer must not read the other two as "never expires":
    /// the `-1` infinite row (21), a row storing a genuine `0` (187, Kidney Shot — its whole
    /// duration comes from the combo scale), and an index with no row at all (0).
    /// Same harness as [`negative_duration_bases_flatten_to_their_absolute_value`].
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn permanence_is_the_minus_one_row_not_a_zero_duration() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act / Assert: all three report a `0` duration...
        assert_eq!(dbc.spell_duration_ms(21), 0, "the -1 sentinel reports 0");
        assert_eq!(dbc.spell_duration_ms(187), 0, "Kidney Shot's base is 0");
        assert_eq!(dbc.spell_duration_ms(0), 0, "index 0 has no row");
        // ...but only index 21 is infinite.
        assert!(dbc.spell_duration_is_infinite(21));
        assert!(
            !dbc.spell_duration_is_infinite(187),
            "a stored 0 is a real zero-length duration, not permanence"
        );
        assert!(
            !dbc.spell_duration_is_infinite(0),
            "a missing row is not permanence either"
        );
        assert_eq!(
            dbc.spell_duration_max_ms(187),
            5000,
            "Kidney Shot scales 0..5000 by combo points"
        );

        // And 21 is the ONLY infinite row in the whole table, so no other index may claim it.
        let infinite: Vec<u32> = (0..=553)
            .filter(|&i| dbc.spell_duration_is_infinite(i))
            .collect();
        assert_eq!(infinite, vec![21]);
    }

    /// The `AreaTable` `FactionGroupMask` column maps to the open-world PvP `AREATEAM` values
    /// (2 Alliance / 4 Horde), so a player in an enemy capital flags correctly. Pins the
    /// `area_team` mapping the PvP-flag enemy-capital edge relies on.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn area_team_marks_capitals_by_faction() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act / Assert: Stormwind (1519) / Ironforge (1537) / Darnassus (1657) are Alliance (2);
        // Orgrimmar (1637) / Undercity (1497) / Thunder Bluff (1638) are Horde (4); and the
        // capitals carry the AREA_FLAG_CAPITAL bit `area_is_city` reads.
        assert_eq!(dbc.area_team(1519), 2, "Stormwind is Alliance");
        assert_eq!(dbc.area_team(1537), 2, "Ironforge is Alliance");
        assert_eq!(dbc.area_team(1657), 2, "Darnassus is Alliance");
        assert_eq!(dbc.area_team(1637), 4, "Orgrimmar is Horde");
        assert_eq!(dbc.area_team(1497), 4, "Undercity is Horde");
        assert_eq!(dbc.area_team(1638), 4, "Thunder Bluff is Horde");
        assert!(dbc.area_is_city(1637), "Orgrimmar is a capital");
        assert!(dbc.area_is_city(1519), "Stormwind is a capital");
    }

    /// Skill ranges resolve per `SkillLine` category: Common is a language (300/300 grant), Swords is
    /// a levelling weapon line, and an unknown skill id is untracked.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn skill_ranges_follow_the_skill_line_category() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act / Assert: 98 = Language: Common, 43 = Weapon: Swords.
        assert_eq!(dbc.skill_range(98, false), SkillRange::Language);
        assert_eq!(dbc.skill_range(43, false), SkillRange::Level);
        assert_eq!(dbc.skill_range(9999, false), SkillRange::None);
    }

    /// First Aid's Apprentice step opens at 1/75 from its tier ladder, Alchemy is a primary
    /// profession while First Aid is not, and learning a sword proficiency (spell 201) grants
    /// the Swords skill line. Same harness as [`skill_ranges_follow_the_skill_line_category`].
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn profession_steps_and_grants_resolve_from_the_tables() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act / Assert: 129 = First Aid, 171 = Alchemy, 201 = One-Handed Swords proficiency.
        assert_eq!(
            dbc.skill_step_bounds(129, 1, 1, 1),
            Some((1, 75)),
            "First Aid Apprentice opens at 1/75"
        );
        assert_eq!(
            dbc.skill_step_bounds(129, 2, 1, 1),
            Some((1, 150)),
            "Journeyman raises the cap to 150"
        );
        assert_eq!(
            dbc.skill_step_for_max(129, 75, 1, 1),
            1,
            "a 75 cap reads back as the Apprentice step"
        );
        assert_eq!(
            dbc.skill_step_for_max(129, 150, 1, 1),
            2,
            "a 150 cap reads back as the Journeyman step"
        );
        assert_eq!(
            dbc.skill_step_for_max(43, 300, 1, 1),
            0,
            "weapon lines are unranked"
        );
        assert!(
            dbc.skill_trained_spells(129, 1, 1).contains(&(3275, 1)),
            "First Aid 1 auto-teaches Linen Bandage"
        );
        assert!(dbc.is_primary_profession(171), "Alchemy is primary");
        assert!(!dbc.is_primary_profession(129), "First Aid is secondary");
        assert_eq!(
            dbc.auto_granted_skills(201, 1, 1),
            vec![43],
            "the sword proficiency grants the Swords line"
        );
    }

    /// Repair pricing follows the DBC tables: zero loss is free, damage costs at least a
    /// copper, and rarer gear repairs dearer at the same item level.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn repair_costs_scale_with_quality() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act: a level-20 one-hand sword (class 2 subclass 7), common vs. epic quality.
        let free = dbc.repair_cost(0, 20, 2, 7, 1);
        let common = dbc.repair_cost(10, 20, 2, 7, 1);
        let epic = dbc.repair_cost(10, 20, 2, 7, 4);

        // Assert
        assert_eq!(free, Some(0), "no damage repairs for free");
        let common = common.expect("the cost tables cover item level 20");
        let epic = epic.expect("the quality tables cover epic");
        assert!(common >= 1, "damage always costs at least a copper");
        assert!(
            epic >= common,
            "epic repairs cost at least as much as common"
        );
    }

    /// A unit is never hostile to its own faction, and an unknown faction template is treated as
    /// non-hostile. Run with `cargo nextest run -p dbc --run-ignored all` (set `MANGOS_DATA_DIR`).
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn a_faction_is_not_hostile_to_itself() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");
        let (_, human) = dbc
            .race_display_and_faction(1, 0)
            .expect("Human has a faction template");

        // Act / Assert
        assert!(
            !dbc.is_hostile(human, human),
            "a unit is not hostile to its own faction"
        );
        assert!(
            !dbc.is_hostile(0, human),
            "an unknown attacker faction is not hostile"
        );
    }

    /// A Human Warrior has a non-empty starting outfit (it should at least include a weapon).
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn human_warrior_has_a_starting_outfit() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act: race 1 (Human), class 1 (Warrior), gender 0 (male).
        let outfit = dbc.starting_outfit(1, 1, 0);

        // Assert
        assert!(
            !outfit.is_empty(),
            "a Human Warrior starts with equipment from CharStartOutfit"
        );
    }

    /// A create's appearance must name real sections: the skin, the face in the skin's colour, the
    /// hairstyle and (for a Human male) the facial hair in the hair colour, plus a facial-hair style
    /// row. An out-of-range skin, a face in a colour the race lacks, or a missing style is refused;
    /// a Human female skips the facial-hair section (there is none) but not the style row.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ValidateAppearance` (:714-745)
    #[test]
    fn an_appearance_must_name_real_sections() {
        let mut dbc = Dbc::empty();
        for gender in [0, 1] {
            dbc.push_char_section(1, gender, 0, 0, 2); // skin colour 2
            dbc.push_char_section(1, gender, 1, 3, 2); // face 3 in colour 2
            dbc.push_char_section(1, gender, 3, 4, 5); // hairstyle 4 in colour 5
            dbc.push_facial_hair_style(1, gender, 1);
        }
        dbc.push_char_section(1, 0, 2, 1, 5); // the male's facial hair 1 in colour 5

        assert!(
            dbc.validate_appearance(1, 0, 2, 3, 4, 5, 1),
            "a real Human male"
        );
        assert!(
            dbc.validate_appearance(1, 1, 2, 3, 4, 5, 1),
            "a Human female needs no facial-hair section"
        );
        assert!(
            !dbc.validate_appearance(1, 0, 200, 3, 4, 5, 1),
            "no such skin"
        );
        assert!(
            !dbc.validate_appearance(1, 0, 2, 200, 4, 5, 1),
            "no such face"
        );
        assert!(
            !dbc.validate_appearance(1, 0, 2, 3, 4, 6, 1),
            "no such hair colour"
        );
        assert!(
            !dbc.validate_appearance(1, 0, 2, 3, 4, 5, 2),
            "no such facial hair"
        );
        assert!(
            !dbc.validate_appearance(2, 0, 2, 3, 4, 5, 1),
            "another race's sections do not count"
        );
    }

    /// The all-zero appearance the create screen's first slots name is a real one for every
    /// playable race and gender in the shipped DBCs, so [`Dbc::validate_appearance`] admits it.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn the_default_appearance_is_valid_for_every_playable_race() {
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");
        for race in [1, 2, 3, 4, 5, 6, 7, 8] {
            for gender in [0, 1] {
                assert!(
                    dbc.validate_appearance(race, gender, 0, 0, 0, 0, 0),
                    "race {race} gender {gender}"
                );
            }
        }
    }

    /// A Human male has a populated appearance set (skins, faces, hairstyles) in `CharSections`.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn human_male_has_appearance_options() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Act: race 1 (Human), gender 0 (male).
        let options = dbc.char_section_options(1, 0);

        // Assert: the picker needs a non-empty skin/face/hair set to roll an appearance.
        assert!(
            !options.skin_colors.is_empty(),
            "Human male has skin colours"
        );
        assert!(!options.faces.is_empty(), "Human male has faces");
        assert!(!options.hairs.is_empty(), "Human male has hairstyles");
    }

    /// The well-known vanilla radius rows: index 13 = 10 yd (Arcane Explosion),
    /// index 14 = 8 yd (Thunder Clap).
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn spell_radius_rows_match_known_values() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("tables load");

        // Act / Assert
        assert!(
            (dbc.spell_radius(13) - 10.0).abs() < 0.01,
            "index 13 is 10 yd"
        );
        assert!(
            (dbc.spell_radius(14) - 8.0).abs() < 0.01,
            "index 14 is 8 yd"
        );
        assert!(dbc.spell_radius(0).abs() < 0.01, "index 0 is absent");
    }

    /// Guards against `wow_dbc` column misalignment (the `SkillLineAbility` precedent):
    /// Improved Heroic Strike (talent 124) is the row-0 warrior Arms talent with known ranks.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn improved_heroic_strike_reads_through_the_talent_tables() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("tables load");

        // Act
        let talent = dbc.talent_info(124).expect("talent 124 exists");

        // Assert: Arms tab 161, row 0, ranks 12282/12663/12664, warrior-only class mask.
        assert_eq!(talent.tab, 161, "Improved Heroic Strike sits in Arms");
        assert_eq!(talent.row, 0, "row 0");
        assert_eq!(talent.ranks[..3], [12282, 12663, 12664]);
        assert_eq!(talent.ranks[3..], [0, 0]);
        assert_eq!(
            dbc.talent_tab_class_mask(161),
            1,
            "Arms is warrior-only (class mask bit 0)"
        );
    }

    /// Field report regression: an undead mage's trainer list must resolve its class spells.
    /// Fireball rank 2 (143), Frostbolt rank 2 (205), and Arcane Intellect (1459) are
    /// race-unrestricted mage spells — the fit must answer for every mage race.
    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn mage_spells_fit_every_mage_race() {
        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("tables load");

        // Act / Assert: human (1), undead (5), gnome (7), troll (8) mages all fit.
        for race in [1_u8, 5, 7, 8] {
            for spell in [143_u32, 205, 1459] {
                assert!(
                    dbc.spell_fit_by_class_and_race(spell, race, 8).is_some(),
                    "spell {spell} should fit a race-{race} mage"
                );
            }
        }
    }

    /// `wow_dbc` mis-names the 1.12 `CreatureFamily.dbc` columns: what it calls `pet_food_mask` is
    /// `skillLine[0]` and what it calls `category` is the real `petFoodMask`. Pinned with the two
    /// families' actual shipped values so a crate bump that renames the fields cannot silently put
    /// the skill line back in front of the diet.
    ///
    /// Read out of the shipped 1.12 `CreatureFamily.dbc`: Wolf (family 1) is
    /// `skillLine[0] = 208`, `petFoodMask = 1` (Meat); Bear (family 4) is `skillLine[0] = 210`,
    /// `petFoodMask = 63` (everything but raw meat and raw fish).
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `CreatureFamilyEntry` (:249-259)
    #[test]
    fn the_pet_diet_comes_from_field_seven_not_the_skill_line() {
        use wow_dbc::vanilla_tables::creature_family::{
            CreatureFamily, CreatureFamilyKey, CreatureFamilyRow,
        };
        let family = |id: u32, skill_line: i32, food_mask: i32| CreatureFamilyRow {
            id: CreatureFamilyKey::new(id),
            min_scale: 0.0,
            min_scale_level: 0,
            max_scale: 0.0,
            max_scale_level: 0,
            // `wow_dbc`'s `pet_food_mask` is really `skillLine[0]`.
            pet_food_mask: skill_line,
            // …its `pet_talent_type` is `skillLine[1]`…
            pet_talent_type: 0,
            // …and its `category` is the real `petFoodMask`.
            category: food_mask,
            name: wow_dbc::LocalizedString::default(),
            icon_path: String::new(),
        };
        let mut dbc = Dbc::empty();
        dbc.creature_families = CreatureFamily {
            rows: vec![family(1, 208, 1), family(4, 210, 63)],
        };

        assert_eq!(dbc.pet_food_mask(1), 1, "a wolf eats Meat (FoodType 1)");
        assert_eq!(dbc.pet_food_mask(4), 63, "a bear eats all six cooked types");
        assert_eq!(dbc.pet_food_mask(99), 0, "an unknown family eats nothing");
    }

    #[test]
    #[ignore = "requires a directory of extracted .dbc files (set MANGOS_DATA_DIR)"]
    fn loads_the_core_client_tables() {
        use wow_dbc::Indexable;
        use wow_dbc::vanilla_tables::chr_classes::ChrClassesKey;
        use wow_dbc::vanilla_tables::chr_races::ChrRacesKey;
        use wow_dbc::vanilla_tables::map::MapKey;

        // Arrange
        let dir = std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root");

        // Act
        let dbc = Dbc::load(std::path::Path::new(&dir).join("dbc")).expect("the core tables load");

        // Assert: the two vanilla continents, plus Human/Warrior, are present.
        assert!(
            dbc.maps.get(MapKey::new(0)).is_some(),
            "Eastern Kingdoms (map 0)"
        );
        assert!(dbc.maps.get(MapKey::new(1)).is_some(), "Kalimdor (map 1)");
        assert!(
            dbc.races.get(ChrRacesKey::new(1)).is_some(),
            "Human (race 1)"
        );
        assert!(
            dbc.classes.get(ChrClassesKey::new(1)).is_some(),
            "Warrior (class 1)"
        );
    }

    /// PIN for `SWEEP_two_paths_round2#F4`. `FactionTemplateEntry::IsFriendlyTo` ends in a SYMMETRIC
    /// OR — `(friendGroupMask & entry.factionGroupMask) || (factionGroupMask & entry.friendGroupMask)`
    /// — while `IsHostileTo` ends in the single `(enemyGroupMask & entry.factionGroupMask)`. That
    /// asymmetry is deliberate upstream, and carrying only the first arm here was the bug.
    ///
    /// The archetype is the classic **Friendly** template 35 (`factionGroup = 0`, `friendGroup = 1`):
    /// it names everyone a friend but claims no group of its own, so the first arm alone answers
    /// "not friendly" to every player. **2,273 live spawns** carry it. Measured over
    /// `FactionTemplate.dbc`, 2,422 of 98,596 ordered pairs disagreed between the two arms.
    ///
    /// The list precedence is asserted too, because it must still outrank the group test in both
    /// directions — an enemy-listed faction stays unfriendly however the groups line up.
    ///
    /// Mutation-checked: dropping the second arm fails the first assert; dropping the first fails
    /// the second.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `FactionTemplateEntry::IsFriendlyTo` (:415)
    #[test]
    fn is_friendly_tests_both_group_directions() {
        let mut dbc = Dbc::empty();
        // Template 35's shape: friendly to the player group, but claiming no group itself.
        dbc.push_faction_template(35, 0, 0, 1, 0);
        // A player: claims the player group, names no friend group.
        dbc.push_faction_template(7, 0, 1, 0, 0);
        // A hostile template that claims the player group as an ENEMY.
        dbc.push_faction_template(14, 0, 2, 0, 1);

        // The second arm: the PLAYER's faction group is in template 35's friend group.
        assert!(
            dbc.is_friendly(7, 35),
            "a player is friendly to a template that names the player group as a friend"
        );
        // The first arm, the direction that already worked.
        assert!(
            dbc.is_friendly(35, 7),
            "and the relation reads friendly from the other side too"
        );
        // Neither arm: an enemy-group template is not friendly in either direction.
        assert!(!dbc.is_friendly(7, 14));
        assert!(!dbc.is_friendly(14, 7));
        // An unknown template stays non-friendly, so a missing row keeps a unit attackable.
        assert!(!dbc.is_friendly(7, 9_999));
    }
}
