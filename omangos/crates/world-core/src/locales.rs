//! Client locales and the per-locale DB strings they select.
//!
//! Every player-visible string that comes out of the **content database** (as opposed to a DBC or a
//! hardcoded literal) has a default column and a set of per-locale overrides. Which override a given
//! player sees is a property of *their* session, captured at auth from the account's locale — not a
//! server-wide setting. This module is the vocabulary for that: the locale set 1.12 knows, the
//! account-column name that names one, and [`LocaleText`] — a default string plus its overrides,
//! with the exact fallback upstream applies.
//!
//! upstream: classic/src/game/Globals/Locales.h, classic/src/game/Globals/Locales.cpp
//! (`LocaleConstant`, `localeNames`, `fullLocaleNameList`, `GetLocaleByName`)

use std::fmt;

/// A client locale, in the DBC/DB column order the 1.12 content database uses: locale `n` is the
/// `content_locN` column (and `LOCALE_enUS` is the `content_default` column, never a `_locN` one).
///
/// The 1.12 client shipped **seven** locales. Later expansions added `esMX`, `ruRU` and `ptBR`;
/// those are deliberately absent here, so a row naming one is not a classic locale and falls back to
/// the default exactly as upstream's `GetLocaleByName` does.
///
/// upstream: classic/src/game/Globals/Locales.h [`LocaleConstant`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
#[repr(u8)]
pub enum Locale {
    /// `enUS` — also `enGB`, and the `content_default` column.
    #[default]
    EnUs = 0,
    /// `koKR` — `content_loc1`.
    KoKr = 1,
    /// `frFR` — `content_loc2`.
    FrFr = 2,
    /// `deDE` — `content_loc3`.
    DeDe = 3,
    /// `zhCN` — `content_loc4`.
    ZhCn = 4,
    /// `zhTW` — `content_loc5`.
    ZhTw = 5,
    /// `esES` — `content_loc6`.
    EsEs = 6,
}

/// How many locales 1.12 knows. upstream: classic/src/game/Globals/Locales.h `MAX_LOCALE` (7).
pub const MAX_LOCALE: usize = 7;

/// The locale a session falls back to, and the one `content_default` holds.
/// upstream: classic/src/game/Globals/Locales.h `DEFAULT_LOCALE` (`LOCALE_enUS`).
pub const DEFAULT_LOCALE: Locale = Locale::EnUs;

/// Every locale, in column order — for iteration over the `content_locN` columns.
pub const ALL_LOCALES: [Locale; MAX_LOCALE] = [
    Locale::EnUs,
    Locale::KoKr,
    Locale::FrFr,
    Locale::DeDe,
    Locale::ZhCn,
    Locale::ZhTw,
    Locale::EsEs,
];

impl Locale {
    /// The locale's canonical name, as it is written in `realm.account.locale` and in the
    /// `broadcast_text_locale.locale` column.
    ///
    /// upstream: classic/src/game/Globals/Locales.cpp [`localeNames`]
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Locale::EnUs => "enUS",
            Locale::KoKr => "koKR",
            Locale::FrFr => "frFR",
            Locale::DeDe => "deDE",
            Locale::ZhCn => "zhCN",
            Locale::ZhTw => "zhTW",
            Locale::EsEs => "esES",
        }
    }

    /// The locale's column index: `0` selects `content_default`, `n > 0` selects `content_locN`.
    /// It is the same number as the DBC slot index and as the `LocaleConstant` value.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// The locale's id as the `DBC.Locale` config key spells it — the same number as
    /// [`Self::index`], widened rather than cast down.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` compares the config value
    /// to `LocaleConstant` values directly.
    #[must_use]
    pub const fn config_id(self) -> u32 {
        self as u32
    }

    /// Resolves a locale *name* — an account's `locale` column, or a `broadcast_text_locale` row's.
    ///
    /// Matching is exact and case-sensitive, as upstream's table scan is. `enGB` is an alias for
    /// `enUS` (the 1.12 European English client reports `enGB`, and the content DB has no separate
    /// column for it). **Anything else — an empty column, or a post-classic locale name such as
    /// `esMX` / `ptBR` / `ruRU` — resolves to the default locale**, which is upstream's behaviour and
    /// is why rows naming those locales are dropped rather than mis-filed.
    ///
    /// upstream: classic/src/game/Globals/Locales.cpp [`GetLocaleByName`] / `fullLocaleNameList`
    #[must_use]
    pub fn by_name(name: &str) -> Locale {
        match name {
            // upstream lists `enUS` and `enGB` as separate rows mapping to the same constant.
            "enUS" | "enGB" => Locale::EnUs,
            "koKR" => Locale::KoKr,
            "frFR" => Locale::FrFr,
            "deDE" => Locale::DeDe,
            "zhCN" => Locale::ZhCn,
            "zhTW" => Locale::ZhTw,
            "esES" => Locale::EsEs,
            // upstream: the loop falls off the end of `fullLocaleNameList` and returns `LOCALE_enUS`
            // — "including enGB case", i.e. an unknown name is the default locale, not an error.
            _ => DEFAULT_LOCALE,
        }
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Which locales the loaded DBC data actually speaks, and which one everything else falls back to.
///
/// # This is a different axis from [`LocaleText`]
///
/// A session carries **two** locales upstream, and they are indexed against different data:
/// `m_sessionDbLocaleIndex` selects the content database's `content_locN` columns (that is
/// [`Locale`] as used by [`LocaleText`], and it is whatever the account says), while
/// `m_sessionDbcLocale` selects a slot of a DBC localized string column. The second one cannot be
/// taken from the account alone: a DBC data root extracted from an English client has *no* German
/// strings, so a German session indexing slot 3 would read empty names. This type is the filter that
/// stops that — it records which slots the data has and maps every other session onto the default.
///
/// # The one legitimate meeting point
///
/// [`DbcLocales::default_locale`] is also what upstream feeds to
/// `ObjectMgr::SetDbc2StorageLocaleIndex`, which pins the *DB-string* locale used by output that has
/// no session to ask — console lines, RA, world broadcasts, and the auction/mail "Unknown" filler.
/// That is `GetMangosStringForDbcLocale`, and it is the only place the two axes touch.
///
/// upstream: classic/src/game/World/World.h `m_defaultDbcLocale` / `m_availableDbcLocaleMask` /
/// [`World::GetAvailableDbcLocale`] (:445, :556-560, :666-667),
/// classic/src/game/World/World.cpp [`World::DetectDBCLang`] (:1462-1506),
/// classic/src/game/Globals/ObjectMgr.h [`ObjectMgr::SetDbc2StorageLocaleIndex`] (:1016-1019)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbcLocales {
    /// upstream: `World::m_defaultDbcLocale` — "from config for one from loaded DBC locales".
    default: Locale,
    /// upstream: `World::m_availableDbcLocaleMask` — "by loaded DBC", bit `n` = [`Locale::index`] `n`.
    mask: u32,
}

impl Default for DbcLocales {
    /// The pre-detection state: no locale known available, everything answering `enUS`.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::World` — `m_defaultDbcLocale =
    /// DEFAULT_LOCALE; m_availableDbcLocaleMask = 0;` (:131-132). A mask of zero is not "all
    /// locales"; it makes [`DbcLocales::available`] fold every session onto the default, which is
    /// exactly what a server that has not detected its DBC language should do.
    fn default() -> DbcLocales {
        DbcLocales {
            default: DEFAULT_LOCALE,
            mask: 0,
        }
    }
}

/// The DBC data names no locale at all — upstream's fatal "Unable to determine your DBC Locale!".
///
/// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` (:1495-1500), which logs
/// "Unable to determine your DBC Locale! (corrupt DBC?)" and calls `exit(1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "unable to determine the DBC locale (corrupt DBC, or ChrRaces.dbc has no localized names?)"
)]
pub struct UndeterminedDbcLocale;

/// `ChrRaces.dbc` id 1 — the race upstream probes for the DBC language.
///
/// Any localized row would do; upstream picks Human and asserts it exists, because a `ChrRaces.dbc`
/// without race 1 is not a 1.12 client table at all.
///
/// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` (`sChrRacesStore.LookupEntry(RACE_HUMAN)`)
const RACE_HUMAN: u32 = 1;

/// The `DBC.Locale` value meaning "auto-detect from the extracted data".
///
/// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` — `sConfig.GetIntDefault("DBC.Locale", 255)`
pub const DBC_LOCALE_AUTO: u32 = 255;

impl DbcLocales {
    /// Probes the loaded DBC data for the locales it carries and resolves the default against the
    /// `DBC.Locale` config key.
    ///
    /// The probe is upstream's: read `ChrRaces.dbc`'s Human row and treat each locale slot whose
    /// string is non-empty as an available locale. Then, if the configured locale is a real one
    /// (`< MAX_LOCALE`) **and the data actually has it**, it becomes the default; otherwise the
    /// scan's own pick stands. Because the scan runs from `MAX_LOCALE - 1` down to `0`, that pick is
    /// the *lowest*-numbered available locale — `enUS` whenever `enUS` is present.
    ///
    /// A configured value that is neither [`DBC_LOCALE_AUTO`] nor a valid locale is logged and reset
    /// to the default locale, exactly as upstream's "Incorrect DBC.Locale!" branch does. Note the
    /// reset is to `0`, not to auto-detect, so it still has to pass the availability test below.
    ///
    /// # Errors
    /// Returns [`UndeterminedDbcLocale`] when no slot of the Human row holds a string — the data
    /// root is empty, absent, or not a 1.12 `ChrRaces.dbc`. Upstream calls `exit(1)` here; the
    /// caller is expected to fail startup rather than serve nameless maps.
    ///
    /// upstream: classic/src/game/World/World.cpp [`World::DetectDBCLang`] (:1462-1506)
    pub fn detect(dbc: &dbc::Dbc, configured: u32) -> Result<DbcLocales, UndeterminedDbcLocale> {
        use dbc::Indexable;
        use wow_dbc::vanilla_tables::chr_races::ChrRacesKey;

        // upstream: `if (m_lang_confid != 255 && m_lang_confid >= MAX_LOCALE)` — out of range is a
        // config error that resets to locale 0, NOT to auto-detect.
        let configured = if configured != DBC_LOCALE_AUTO && configured as usize >= MAX_LOCALE {
            tracing::error!(
                configured,
                max = MAX_LOCALE,
                reset_to = DEFAULT_LOCALE.config_id(),
                "Incorrect DBC.Locale! Must be >= 0 and < MAX_LOCALE"
            );
            DEFAULT_LOCALE.config_id()
        } else {
            configured
        };

        let race = dbc.races.get(ChrRacesKey::new(RACE_HUMAN));
        // upstream: `MANGOS_ASSERT(race)`. A missing Human row leaves every slot empty below, which
        // lands on the same fatal path as a row whose slots are all blank — one failure mode, not two.
        let mut mask = 0_u32;
        // upstream seeds `default_locale = MAX_LOCALE`, i.e. "none found yet".
        let mut default_locale: Option<Locale> = None;
        // Descending, so the final assignment — and therefore the pick — is the LOWEST available
        // locale. upstream: `for (int i = MAX_LOCALE - 1; i >= 0; --i)`.
        for locale in ALL_LOCALES.iter().rev().copied() {
            let named = race.is_some_and(|row| {
                // upstream: `strlen(race->name[i]) > 0`.
                !dbc::locale_string(&row.name, locale.index()).is_empty()
            });
            if named {
                default_locale = Some(locale);
                mask |= 1 << locale.index();
            }
        }

        // upstream: the configured locale wins only if it differs from the scan's pick AND the data
        // has it. Dropping the mask term here is the bug this guards — it would let `DBC.Locale = 3`
        // point every session at an empty German slot on English data.
        let mut default_locale = default_locale.ok_or(UndeterminedDbcLocale)?;
        if let Some(wanted) = ALL_LOCALES.get(configured as usize).copied()
            && wanted != default_locale
            && mask & (1 << wanted.index()) != 0
        {
            default_locale = wanted;
        }

        Ok(DbcLocales {
            default: default_locale,
            mask,
        })
    }

    /// The locale a session whose account asks for `locale` actually gets: `locale` itself when the
    /// DBC data has it, and the default otherwise.
    ///
    /// This is the whole safety net. Every DBC string read is a bare indexed slot read with no
    /// fallback (see [`dbc::locale_string`]), so a session must never be handed a locale the data
    /// does not carry — that is what this function guarantees, and why the mask has to be consulted
    /// rather than assumed full.
    ///
    /// upstream: classic/src/game/World/World.h [`World::GetAvailableDbcLocale`] (:556-560)
    #[must_use]
    pub fn available(&self, locale: Locale) -> Locale {
        if self.mask & (1 << locale.index()) != 0 {
            locale
        } else {
            self.default
        }
    }

    /// The realm's default DBC locale — what a session with no better option reads, what console and
    /// broadcast output uses, and what upstream pins `ObjectMgr::SetDbc2StorageLocaleIndex` to.
    ///
    /// upstream: classic/src/game/World/World.h [`World::GetDefaultDbcLocale`] (:445)
    #[must_use]
    pub fn default_locale(&self) -> Locale {
        self.default
    }

    /// The available-locale bitmask, bit `n` being [`Locale::index`] `n`.
    ///
    /// upstream: classic/src/game/World/World.h `World::m_availableDbcLocaleMask` (:667)
    #[must_use]
    pub fn mask(&self) -> u32 {
        self.mask
    }

    /// Every available locale's name, space-separated, in the order upstream's log line prints them
    /// — which is *descending*, because it builds the string inside the `MAX_LOCALE - 1 .. 0` scan.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` — `availableLocalsStr`
    /// (:1484-1485), printed as "All available DBC locales: %s" (or `<none>` when empty).
    #[must_use]
    pub fn available_names(&self) -> String {
        let names: Vec<&str> = ALL_LOCALES
            .iter()
            .rev()
            .filter(|locale| self.mask & (1 << locale.index()) != 0)
            .map(|locale| locale.name())
            .collect();
        if names.is_empty() {
            "<none>".to_owned()
        } else {
            names.join(" ")
        }
    }
}

/// A database string: the `content_default` value plus whatever per-locale overrides the row has.
///
/// # Why there is no storage-index indirection here
///
/// Upstream does not store overrides by locale id. It keeps a *compacted* index
/// (`ObjectMgr::m_LocalForIndex`), assigns each locale that actually appears in the data the next
/// free slot via `GetOrNewStorageLocaleIndexFor`, writes the override at `Content[slot + 1]`, and at
/// read time maps the session's locale through the same table with `GetStorageLocaleIndexFor` before
/// indexing `Content[slot + 1]`. The write and the read compose through *the same* permutation, so
/// the observable mapping is exactly locale → that locale's string; the compaction only saves the
/// slots of locales that no row uses. Storing overrides directly by [`Locale`] is therefore
/// observably identical and does not need a process-wide mutable registry.
///
/// The one place the compaction is load-bearing is the default locale:
/// `GetStorageLocaleIndexFor(DEFAULT_LOCALE)` returns `-1` rather than a slot, so an `enUS` override
/// can never be written and never be read — the default column always answers. [`LocaleText::set`]
/// reproduces that by refusing to store an `enUS` override.
///
/// upstream: classic/src/game/Globals/ObjectMgr.h `MangosStringLocale::Content` /
/// [`BroadcastText::GetText`], classic/src/game/Globals/ObjectMgr.cpp
/// [`ObjectMgr::GetMangosString`] / [`ObjectMgr::GetStorageLocaleIndexFor`]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleText {
    /// The `content_default` value — upstream's `Content[0]`, which "always exist[s]".
    default: String,
    /// Per-locale overrides, indexed by [`Locale::index`]. Slot 0 (`enUS`) is never written; see the
    /// type docs.
    overrides: [Option<String>; MAX_LOCALE],
}

impl LocaleText {
    /// A string with only its default value — the shape every row starts in before its locale
    /// columns are read.
    #[must_use]
    pub fn new(default: String) -> LocaleText {
        LocaleText {
            default,
            overrides: Default::default(),
        }
    }

    /// Records `text` as the `locale` override.
    ///
    /// An **empty** override is dropped, not stored: upstream's loader guards every locale column
    /// with `if (!str.empty())`, so a blank column leaves the slot untouched and the default keeps
    /// answering. An `enUS` override is likewise dropped — upstream cannot address a slot for the
    /// default locale (see the type docs).
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::LoadMangosStrings`]
    /// (the `for (int i = 1; i < MAX_LOCALE; ++i)` column loop) and
    /// [`ObjectMgr::LoadBroadcastTextLocales`]
    pub fn set(&mut self, locale: Locale, text: String) {
        if text.is_empty() || locale == DEFAULT_LOCALE {
            return;
        }
        if let Some(slot) = self.overrides.get_mut(locale.index()) {
            *slot = Some(text);
        }
    }

    /// The string this `locale` should see: its override when the row has a non-empty one, and the
    /// default otherwise.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GetMangosString`] —
    /// `if (Content.size() > loc_idx + 1 && !Content[loc_idx + 1].empty()) return that; return Content[0];`
    #[must_use]
    pub fn get(&self, locale: Locale) -> &str {
        match self.overrides.get(locale.index()) {
            Some(Some(text)) if !text.is_empty() => text,
            _ => &self.default,
        }
    }

    /// The `content_default` value, whatever the session locale.
    #[must_use]
    pub fn default_text(&self) -> &str {
        &self.default
    }

    /// Replaces the default string, keeping the overrides.
    ///
    /// For the tables whose translations live in a *separate* `locales_*` table rather than in
    /// `_locN` columns beside the base one: the overrides are read from one row and the default
    /// from another, and upstream likewise fills `Content[0]` from the base table and
    /// `Content[idx+1]` from the locale table.
    #[must_use]
    pub fn with_default(mut self, default: String) -> LocaleText {
        self.default = default;
        self
    }

    /// How many non-default locales this row actually carries. Used to report, at load, whether a
    /// locale table holds any usable data at all — a locale layer whose tables are empty resolves
    /// every lookup to the default and is otherwise indistinguishable from having no layer.
    #[must_use]
    pub fn override_count(&self) -> usize {
        self.overrides.iter().flatten().count()
    }

    /// Reads the six `{prefix}_loc1`..`{prefix}_loc6` columns off a `locales_*` row onto `default`.
    ///
    /// Every `locales_*` table is the same shape — an entry key plus one `_locN` column per locale,
    /// per translatable field — so this is the whole of every one of those loaders. `_loc7`/`_loc8`
    /// exist in the schema (it is shared with later expansions) and are deliberately not read:
    /// 1.12's `MAX_LOCALE` is 7, so locales 7 and 8 do not exist for this client. Upstream selects
    /// them and then never reads them, because its column loop stops at `MAX_LOCALE`.
    ///
    /// # Errors
    /// Returns the decode error if a column is absent or not text.
    ///
    /// upstream: the `for (int i = 1; i < MAX_LOCALE; ++i)` loop repeated verbatim in every
    /// `ObjectMgr::Load*Locales` (classic/src/game/Globals/ObjectMgr.cpp)
    pub fn from_locale_columns(
        row: &sqlx::postgres::PgRow,
        prefix: &str,
        default: String,
    ) -> Result<LocaleText, sqlx::Error> {
        use sqlx::Row as _;

        let mut text = LocaleText::new(default);
        for locale in ALL_LOCALES {
            if locale == DEFAULT_LOCALE {
                continue;
            }
            let column = format!("{prefix}_loc{}", locale.index());
            let value: Option<String> = row.try_get(column.as_str())?;
            text.set(locale, value.unwrap_or_default());
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `ChrRaces.dbc` holding only the Human row, with a name in each of `locales`.
    ///
    /// This is the exact shape `World::DetectDBCLang` probes, and building it synthetically is the
    /// only way to test the multi-locale branches: every real data root on this machine is
    /// single-locale (an enUS client fills slot 0 and leaves 1-7 blank), so extracted data can never
    /// exercise the mask.
    fn races_named_in(locales: &[Locale]) -> dbc::Dbc {
        let mut dbc = dbc::Dbc::empty();
        dbc.push_race(1, 1, 0, 0);
        let row = dbc.races.rows.last_mut().expect("just pushed");
        for locale in locales {
            let named = format!("Human ({})", locale.name());
            match locale {
                Locale::EnUs => row.name.en_gb = named,
                Locale::KoKr => row.name.ko_kr = named,
                Locale::FrFr => row.name.fr_fr = named,
                Locale::DeDe => row.name.de_de = named,
                Locale::ZhCn => row.name.en_cn = named,
                Locale::ZhTw => row.name.en_tw = named,
                Locale::EsEs => row.name.es_es = named,
            }
        }
        dbc
    }

    /// `GetAvailableDbcLocale` returns the requested locale when the mask has it and the default
    /// when it does not — the filter that stops a session reading an empty DBC slot.
    ///
    /// Mutation: making [`DbcLocales::available`] ignore the mask and return `locale`
    /// unconditionally. That mutation is the tempting one — it compiles, it looks like "respect the
    /// account's locale", and it silently serves empty map/zone names to every non-English session
    /// on English data. Measured: 4 failures, all in this module —
    /// `an_unavailable_locale_falls_back_to_the_default_and_an_available_one_does_not`,
    /// `a_session_on_a_missing_locale_reads_the_default_string_not_an_empty_one`,
    /// `auto_detect_picks_the_lowest_locale_and_an_explicit_one_must_be_available` (its
    /// `available(KoKr)` assertion) and `the_undetected_default_admits_no_locale_at_all`. Nothing
    /// outside `locales` moves, which is the point: no other test in the workspace exercises the
    /// mask at all.
    ///
    /// upstream: classic/src/game/World/World.h `World::GetAvailableDbcLocale` (:556-560)
    #[test]
    fn an_unavailable_locale_falls_back_to_the_default_and_an_available_one_does_not() {
        // Arrange: data that speaks English and German only, with German pinned as the default.
        let dbc = races_named_in(&[Locale::EnUs, Locale::DeDe]);
        let locales = DbcLocales::detect(&dbc, Locale::DeDe.config_id())
            .expect("the Human row carries two locales");
        assert_eq!(locales.default_locale(), Locale::DeDe);

        // Act / Assert: the two locales the data HAS come back unchanged…
        assert_eq!(locales.available(Locale::EnUs), Locale::EnUs);
        assert_eq!(locales.available(Locale::DeDe), Locale::DeDe);
        // …and every locale it does not is folded onto the default, never onto `enUS` by reflex.
        assert_eq!(locales.available(Locale::FrFr), Locale::DeDe);
        assert_eq!(locales.available(Locale::KoKr), Locale::DeDe);
        assert_eq!(locales.available(Locale::EsEs), Locale::DeDe);
    }

    /// A session whose account locale the DBC data carries reads a DIFFERENT string than one whose
    /// account locale it does not — the end-to-end point of the whole axis.
    ///
    /// Mutation: making [`DbcLocales::available`] ignore the mask — the French session then reads
    /// slot 2, which is empty, and both the "sees the German default" and the "is not empty"
    /// assertions break. Measured with the rest of that mutation's blast radius on
    /// `an_unavailable_locale_falls_back_to_the_default_and_an_available_one_does_not` above: 4
    /// failures total, this among them.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp:106
    /// (`m_sessionDbcLocale(sWorld.GetAvailableDbcLocale(locale))`), read back at
    /// classic/src/game/Chat/Level3.cpp:6033 (`entry->name[GetSessionDbcLocale()]`)
    #[test]
    fn a_session_on_a_missing_locale_reads_the_default_string_not_an_empty_one() {
        use dbc::DbcTable;

        // Arrange: data with English and German, defaulting to German, plus a Map row filled the
        // same way — exactly what merging `dbc/deDE/` into an enGB base produces.
        let mut dbc = races_named_in(&[Locale::EnUs, Locale::DeDe]);
        dbc.push_map(33, 1, false);
        let row = dbc.maps.rows.last_mut().expect("just pushed");
        row.map_name.en_gb = "Shadowfang Keep".to_owned();
        row.map_name.de_de = "Burg Shadowfang".to_owned();
        let locales = DbcLocales::detect(&dbc, Locale::DeDe.config_id()).expect("two locales");
        let name = |session_locale: Locale| {
            let slot = locales.available(session_locale).index();
            dbc.maps
                .rows()
                .iter()
                .find(|row| row.id.id == 33)
                .map(|row| dbc::locale_string(&row.map_name, slot))
                .expect("map 33 was pushed")
        };

        // Act / Assert: the German account gets German, the English one English…
        assert_eq!(name(Locale::DeDe), "Burg Shadowfang");
        assert_eq!(name(Locale::EnUs), "Shadowfang Keep");
        // …and the French account — whose locale the data does NOT have — gets the realm default's
        // string, never the empty slot 2.
        assert_eq!(name(Locale::FrFr), "Burg Shadowfang");
        assert_ne!(name(Locale::FrFr), "");
    }

    /// `DBC.Locale = 255` auto-detects (the LOWEST available locale wins, because upstream's probe
    /// counts DOWN); an explicit value pins that locale, but only if the data actually has it.
    ///
    /// Mutation: dropping the `mask & (1 << wanted.index()) != 0` term from [`DbcLocales::detect`].
    /// `DBC.Locale = 1` would then pin Korean on data that has no Korean, and every session would
    /// read empty strings with no way to tell. Measured: 2 failures — this test, and
    /// `mangos_strings::tests::the_console_locale_is_the_detected_dbc_locale_not_the_raw_config_key`,
    /// which resolves the console's locale through this same `detect` and so inherits the bug.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` (:1464, :1478-1493)
    #[test]
    fn auto_detect_picks_the_lowest_locale_and_an_explicit_one_must_be_available() {
        // Arrange: data speaking German, French and Spanish — deliberately NOT English, so "auto"
        // picking the lowest index is distinguishable from it hardcoding `enUS`.
        let dbc = races_named_in(&[Locale::FrFr, Locale::DeDe, Locale::EsEs]);

        // Act / Assert — 255 auto-detects: the scan runs MAX_LOCALE-1 .. 0, so the last assignment
        // (and therefore the pick) is the lowest-numbered available locale, frFR (2).
        let auto = DbcLocales::detect(&dbc, DBC_LOCALE_AUTO).expect("three locales");
        assert_eq!(auto.default_locale(), Locale::FrFr);
        assert_eq!(auto.available_names(), "esES deDE frFR");

        // An explicit, available locale pins it instead of the scan's pick.
        let pinned = DbcLocales::detect(&dbc, Locale::EsEs.config_id()).expect("three locales");
        assert_eq!(pinned.default_locale(), Locale::EsEs);
        // …and the mask is the same either way: it describes the DATA, not the config.
        assert_eq!(pinned.mask(), auto.mask());

        // An explicit locale the data does NOT carry is ignored, leaving the scan's pick standing.
        let unavailable =
            DbcLocales::detect(&dbc, Locale::KoKr.config_id()).expect("three locales");
        assert_eq!(unavailable.default_locale(), Locale::FrFr);
        assert_eq!(unavailable.available(Locale::KoKr), Locale::FrFr);

        // An out-of-range value is upstream's "Incorrect DBC.Locale! … (set to 0)" branch: it
        // becomes locale 0, which this data does not have either, so the scan's pick still stands.
        let nonsense = DbcLocales::detect(&dbc, 42).expect("three locales");
        assert_eq!(nonsense.default_locale(), Locale::FrFr);
    }

    /// DBC data that names no locale at all is upstream's fatal "Unable to determine your DBC
    /// Locale!" — the port refuses to start rather than serving nameless maps.
    ///
    /// Mutation: making [`DbcLocales::detect`] fall back to `DEFAULT_LOCALE` instead of erroring.
    /// Measured: 1 failure, this test.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` (:1495-1500) — `exit(1)`
    #[test]
    fn dbc_data_with_no_localized_race_name_is_a_startup_failure() {
        // Arrange / Act / Assert — an unextracted data root: every table empty.
        assert_eq!(
            DbcLocales::detect(&dbc::Dbc::empty(), DBC_LOCALE_AUTO),
            Err(UndeterminedDbcLocale)
        );
        // …and a `ChrRaces.dbc` that has the Human row but no strings in it is the same failure.
        assert_eq!(
            DbcLocales::detect(&races_named_in(&[]), DBC_LOCALE_AUTO),
            Err(UndeterminedDbcLocale)
        );
    }

    /// The pre-detection state folds every session onto `enUS` — a zero mask is "nothing known
    /// available", not "everything available".
    ///
    /// Mutation: initialising `DbcLocales::default`'s mask to `u32::MAX` (the plausible-looking
    /// "allow everything until we know better") fails this and only this test.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::World` (:131-132)
    #[test]
    fn the_undetected_default_admits_no_locale_at_all() {
        let locales = DbcLocales::default();
        assert_eq!(locales.mask(), 0);
        assert_eq!(locales.default_locale(), DEFAULT_LOCALE);
        assert_eq!(locales.available(Locale::DeDe), DEFAULT_LOCALE);
        assert_eq!(locales.available_names(), "<none>");
    }

    /// The locale ids are the `content_locN` column numbers, and 1.12 stops at `esES`.
    ///
    /// Mutation: renumbering any variant (say `DeDe = 4`) fails this and only this test — it is the
    /// only assertion that pins the discriminants to the column order the loaders index by.
    #[test]
    fn locale_ids_are_the_content_loc_column_numbers() {
        // Assert: upstream `LocaleConstant` — enUS is the default column, loc1..loc6 follow.
        assert_eq!(Locale::EnUs.index(), 0);
        assert_eq!(Locale::KoKr.index(), 1);
        assert_eq!(Locale::FrFr.index(), 2);
        assert_eq!(Locale::DeDe.index(), 3);
        assert_eq!(Locale::ZhCn.index(), 4);
        assert_eq!(Locale::ZhTw.index(), 5);
        assert_eq!(Locale::EsEs.index(), 6);
        // 1.12's MAX_LOCALE is 7: there is no locale 7/8, so `content_loc7`/`content_loc8` are
        // columns this build must never read.
        assert_eq!(MAX_LOCALE, 7);
        assert_eq!(ALL_LOCALES.len(), MAX_LOCALE);
    }

    /// `enGB` is `enUS`, and every post-classic locale name falls back to the default.
    ///
    /// Mutation: adding an `"esMX" => Locale::EsEs`-style arm to `by_name` fails this and only this
    /// test. That arm is the tempting bug — `broadcast_text_locale` really does ship `esMX`, `ptBR`
    /// and `ruRU` rows, and mapping them onto a classic locale would serve Mexican Spanish to an
    /// `esES` client.
    #[test]
    fn unknown_and_post_classic_locale_names_are_the_default() {
        // Arrange/Act/Assert: the aliases upstream lists.
        assert_eq!(Locale::by_name("enUS"), Locale::EnUs);
        assert_eq!(Locale::by_name("enGB"), Locale::EnUs);
        assert_eq!(Locale::by_name("deDE"), Locale::DeDe);
        assert_eq!(Locale::by_name("esES"), Locale::EsEs);

        // The locales `broadcast_text_locale` ships that 1.12 does not have.
        assert_eq!(Locale::by_name("esMX"), DEFAULT_LOCALE);
        assert_eq!(Locale::by_name("ptBR"), DEFAULT_LOCALE);
        assert_eq!(Locale::by_name("ruRU"), DEFAULT_LOCALE);

        // An unset account column, and a name that is merely mis-cased.
        assert_eq!(Locale::by_name(""), DEFAULT_LOCALE);
        assert_eq!(Locale::by_name("dede"), DEFAULT_LOCALE);
    }

    /// A locale with an override sees it; every other locale sees the default.
    ///
    /// Mutation: making `LocaleText::get` ignore its argument and always return `self.default` —
    /// the exact shape of a resolver that compiles, looks right, and silently serves enUS to
    /// everyone. This is the narrowest test that catches it; it also fails
    /// `world::tests::a_gossip_option_id_resolves_in_each_players_own_locale`, necessarily, because
    /// that end-to-end test resolves through this very method. Nothing else in the suite moves.
    #[test]
    fn an_override_changes_the_string_for_that_locale_only() {
        // Arrange: one row with a German override, as `gossip_texts.content_loc3` would give.
        let mut text = LocaleText::new("Tell me more.".to_owned());
        text.set(Locale::DeDe, "Erzähl mir mehr.".to_owned());

        // Act/Assert: the German session sees German…
        assert_eq!(text.get(Locale::DeDe), "Erzähl mir mehr.");
        // …and every other locale, including the default, still sees the default column.
        assert_eq!(text.get(Locale::EnUs), "Tell me more.");
        assert_eq!(text.get(Locale::FrFr), "Tell me more.");
        assert_eq!(text.default_text(), "Tell me more.");
        assert_eq!(text.override_count(), 1);
    }

    /// Blank locale columns and `enUS` overrides are dropped, not stored.
    ///
    /// Mutation: dropping the `text.is_empty()` guard from `LocaleText::set` fails this and only
    /// this test — an empty `content_loc2` would then blank the option row for French clients
    /// instead of falling back.
    #[test]
    fn empty_and_default_locale_overrides_are_not_stored() {
        // Arrange
        let mut text = LocaleText::new("I am ready.".to_owned());

        // Act: an empty column (the overwhelmingly common case in the shipped data) …
        text.set(Locale::FrFr, String::new());
        // … and an attempt to override the default locale, which upstream cannot address at all.
        text.set(Locale::EnUs, "clobbered".to_owned());

        // Assert
        assert_eq!(text.get(Locale::FrFr), "I am ready.");
        assert_eq!(text.get(Locale::EnUs), "I am ready.");
        assert_eq!(text.override_count(), 0);
    }
}
