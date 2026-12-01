//! The `mangos_string` table: every system message the server sends a player, resolved per session
//! locale and substituted at runtime.
//!
//! # What this replaces
//!
//! Upstream keeps its system messages in a database table and looks each one up by id at send time:
//! `ObjectMgr::LoadMangosStrings` fills `mMangosStringLocaleMap` at startup, `WorldSession::
//! GetMangosString(entry)` resolves one at the session's locale, and `ChatHandler::PSendSysMessage`
//! feeds the result to `vsnprintf`. Three properties follow, and all three are the point:
//!
//! 1. a realm operator can reword any message by editing a row — no rebuild;
//! 2. a `koKR` session gets the `koKR` text from the same row a `deDE` session reads;
//! 3. the ids are stable and public, so content, scripts and tools can name a message.
//!
//! Embedding the English text at the call site as a Rust literal gets the enUS bytes right and
//! loses all three. This module is the loader, the resolver, and the formatter that give them back.
//!
//! # Shape of a call site
//!
//! ```ignore
//! // upstream: PSendSysMessage(LANG_ITEM_NOT_FOUND, item_id);
//! gm_reply_lang(world, player, lang::ITEM_NOT_FOUND, &[FmtArg::from(item)]);
//! ```
//!
//! The argument slice transcribes upstream's vararg list left to right; see
//! [`crate::printf`] for the substitution contract and how it degrades.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadMangosStrings` (:8396) /
//! `ObjectMgr::GetMangosString` (:8559), classic/src/game/Globals/ObjectMgr.h
//! `MangosStringLocale` (:149)

use std::collections::HashMap;

use db::PgPool;
use sqlx::Row;

use crate::locales::{Locale, LocaleText};
use crate::printf::{self, FmtArg};

/// The locale a session-less sender resolves at: `ObjectMgr::m_Dbc2StorageLocaleIndex`, which
/// upstream pins to the realm's **detected** DBC locale once, at startup.
///
/// Upstream's console handler does **not** read a session locale — `CliHandler::
/// GetSessionDbLocaleIndex` returns `sObjectMgr.GetDbc2StorageLocaleIndex()`, the storage index of
/// the *DBC* locale — so a console-issued command answers in the realm's language while every
/// player on it reads its own.
///
/// # This is the one place the two locale axes meet
///
/// The value is a **DBC** locale used to select a **DB** string, and that is exactly what
/// `SetDbc2StorageLocaleIndex(GetDefaultDbcLocale())` does. So the number that decides it is not
/// `DBC.Locale` as written in the config — it is what `DetectDBCLang` made of that key after
/// probing the extracted data, which is why this takes the DBC stores and not just the integer:
///
/// - `DBC.Locale = 255` (the default) means *auto-detect*. Reading the key literally lands on
///   `enUS` because 255 names no locale; resolving it lands on whatever locale the data actually
///   carries — `deDE` on a German-only data root, where upstream's console answers German.
/// - `DBC.Locale = 3` on data with no German is refused by the detector and leaves the scan's pick
///   standing. Reading the key literally would pin `deDE` and answer empty strings.
///
/// A data root that names no locale at all logs and degrades to [`crate::locales::DEFAULT_LOCALE`]
/// rather than aborting here: `bin/vanilla-world`'s `serve_until` runs the same detection and is
/// the one that refuses to serve (upstream's `exit(1)`), so failing twice would only obscure it.
///
/// upstream: classic/src/game/World/World.cpp:910
/// `sObjectMgr.SetDbc2StorageLocaleIndex(GetDefaultDbcLocale())` — "Get once for all the locale
/// index of DBC language (console/broadcasts)"; read back at classic/src/game/Chat/Chat.cpp
/// `CliHandler::GetSessionDbLocaleIndex` (:3497) → classic/src/game/Globals/ObjectMgr.h
/// `GetDbc2StorageLocaleIndex` (:1018)
#[must_use]
pub fn console_locale(dbc: &dbc::Dbc, dbc_locale: u32) -> Locale {
    match crate::locales::DbcLocales::detect(dbc, dbc_locale) {
        Ok(locales) => locales.default_locale(),
        Err(err) => {
            tracing::warn!(
                ?err,
                "no DBC locale could be detected; session-less output falls back to the default"
            );
            crate::locales::DEFAULT_LOCALE
        }
    }
}

/// The lowest id `mangos_string` may hold. Ids below it belong to the negative-range tables
/// (`script_texts`, `gossip_texts`) the same loader also serves.
/// upstream: classic/src/game/Globals/ObjectMgr.h `MIN_MANGOS_STRING_ID` (:146)
pub const MIN_MANGOS_STRING_ID: i32 = 1;

/// One past the highest id `mangos_string` may hold — upstream's range test is
/// `entry < min || entry >= max`, so `2000000000` itself is out of range.
/// upstream: classic/src/game/Globals/ObjectMgr.h `MAX_MANGOS_STRING_ID` (:147)
pub const MAX_MANGOS_STRING_ID: i32 = 2_000_000_000;

/// What `GetMangosString` answers for an id with no row. Upstream returns this literal (it cannot
/// return null — the caller feeds it straight to `vsnprintf`), and so does this port: a visibly
/// wrong line beside a logged error beats a silent empty message.
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetMangosString`'s
/// `return "<error>"` (:8572)
pub const MISSING_STRING: &str = "<error>";

/// The loaded `mangos_string` table.
///
/// Immutable after load and shared by `Arc` into every map task, like the other server-wide lookup
/// tables. Reloading (upstream's `.reload mangos_string`) is not wired: this port has no reload
/// command family at all, so adding one here would be the only half of it.
///
/// upstream: classic/src/game/Globals/ObjectMgr.h `MangosStringLocaleMap mMangosStringLocaleMap`
/// (:1369)
#[derive(Debug, Default)]
pub struct MangosStrings {
    strings: HashMap<i32, LocaleText>,
    /// The locale a session-less sender resolves at (the console / CLI locale). See
    /// [`MangosStrings::console`].
    console_locale: Locale,
}

impl MangosStrings {
    /// Loads every `mangos_string` row.
    ///
    /// `console_locale` is the realm's `DBC.Locale` — the locale a session-less sender resolves at;
    /// see [`MangosStrings::console`].
    ///
    /// Rows outside `MIN_MANGOS_STRING_ID .. MAX_MANGOS_STRING_ID` (and the reserved id `0`) are
    /// rejected row by row with a log line, not by failing the load, exactly as upstream's
    /// `_DoStringError` does. A second row for an id already loaded is likewise refused, keeping
    /// the first.
    ///
    /// Only `content_default` and `content_loc1..content_loc6` are read: 1.12's `MAX_LOCALE` is 7,
    /// so `_loc7`/`_loc8` (which the shared schema carries for later expansions) are never touched.
    ///
    /// # Errors
    /// Returns the query error if the select fails. A failed load leaves the server with no system
    /// messages at all, which upstream treats as fatal ("Cannot continue") — this port logs and
    /// degrades to `<error>` lines instead, because a world that boots and complains is more useful
    /// to an operator than one that refuses to.
    pub async fn load(pool: &PgPool, console_locale: Locale) -> Result<MangosStrings, sqlx::Error> {
        // Runtime query, columns read BY NAME through `try_get`: `cargo sqlx prepare` is banned for
        // this campaign, and six same-typed `content_locN` neighbours are precisely the shape where
        // a positional bind swaps two locales with neither a compile error nor a DB error.
        let rows = sqlx::query(
            "SELECT entry, content_default, content_loc1, content_loc2, content_loc3, \
                    content_loc4, content_loc5, content_loc6 \
             FROM vanilla.mangos_string",
        )
        .fetch_all(pool)
        .await?;

        let mut strings: HashMap<i32, LocaleText> = HashMap::with_capacity(rows.len());
        let mut rejected = 0u32;
        for row in &rows {
            // `entry` is `integer`; decoding it as anything else fails on every row, not just the
            // big ones, so the type is pinned here rather than inferred.
            let entry: i32 = row.try_get("entry")?;
            if entry == 0 {
                tracing::warn!("`mangos_string` holds the reserved entry 0; ignored");
                rejected += 1;
                continue;
            }
            if !(MIN_MANGOS_STRING_ID..MAX_MANGOS_STRING_ID).contains(&entry) {
                tracing::warn!(
                    entry,
                    min = MIN_MANGOS_STRING_ID,
                    max = MAX_MANGOS_STRING_ID,
                    "`mangos_string` entry out of the allowed range; ignored"
                );
                rejected += 1;
                continue;
            }
            // `content_default` + `content_loc1..6`, the same column family every other localized
            // table uses — so the shared reader does the whole of it. `_loc7`/`_loc8` stay unread.
            let default: String = row.try_get("content_default")?;
            let text = LocaleText::from_locale_columns(row, "content", default)?;
            if strings.insert(entry, text).is_some() {
                tracing::warn!(entry, "`mangos_string` holds a duplicate entry; ignored");
                rejected += 1;
            }
        }

        let overrides: usize = strings.values().map(LocaleText::override_count).sum();
        tracing::info!(
            strings = strings.len(),
            locale_overrides = overrides,
            rejected,
            console_locale = console_locale.name(),
            "loaded mangos strings"
        );
        Ok(MangosStrings {
            strings,
            console_locale,
        })
    }

    /// Builds a store straight from `(entry, text)` pairs.
    ///
    /// The shipped `mangos_string` table carries **zero** locale overrides, so a test that reads it
    /// cannot tell a working locale resolver from one that always returns `content_default`. This
    /// is how the locale tests get rows worth asserting on.
    #[must_use]
    pub fn from_rows(
        console_locale: Locale,
        rows: impl IntoIterator<Item = (i32, LocaleText)>,
    ) -> MangosStrings {
        MangosStrings {
            strings: rows.into_iter().collect(),
            console_locale,
        }
    }

    /// The text of `entry` at `locale`: the locale's own override when it has a non-empty one, else
    /// `content_default`; [`MISSING_STRING`] (and an error log) for an id with no row.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetMangosString` (:8559)
    #[must_use]
    pub fn get(&self, entry: i32, locale: Locale) -> &str {
        let Some(text) = self.strings.get(&entry) else {
            tracing::error!(entry, "`mangos_string` entry not found but requested");
            return MISSING_STRING;
        };
        text.get(locale)
    }

    /// The whole row of `entry` — every locale of it, not one.
    ///
    /// [`MangosStrings::get`] answers a *session*, and that is the right shape almost everywhere.
    /// This is for the handful of senders that must resolve **later, once per receiver**: upstream's
    /// `World::SendDefenseMessage` calls `session->GetMangosString(textId)` inside its own loop over
    /// the session list, so the id survives until each session is in hand. This port's equivalent
    /// crosses a task boundary between the decision and the send, and the row is what crosses it.
    ///
    /// An id with no row yields a row whose only text is [`MISSING_STRING`], which is what every
    /// receiver would have been told individually anyway.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::SendDefenseMessage` (:1875)
    #[must_use]
    pub fn locale_text(&self, entry: i32) -> LocaleText {
        if let Some(text) = self.strings.get(&entry) {
            return text.clone();
        }
        tracing::error!(entry, "`mangos_string` entry not found but requested");
        LocaleText::new(MISSING_STRING.to_owned())
    }

    /// [`MangosStrings::get`] at the console locale — the resolver for a sender with no session
    /// behind it.
    ///
    /// This is a real distinction upstream draws and not a convenience: `ChatHandler::
    /// GetMangosString` goes through `m_session`, while `CliHandler::GetMangosString` calls
    /// `GetMangosStringForDbcLocale` and `CliHandler::GetSessionDbLocaleIndex` returns the *server's*
    /// `DBC.Locale` index rather than any session's. A console-issued command therefore answers in
    /// the realm's configured locale even while every player on it reads a different one.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `CliHandler::GetMangosString` (:3451) /
    /// `CliHandler::GetSessionDbLocaleIndex` (:3497)
    #[must_use]
    pub fn console(&self, entry: i32) -> &str {
        self.get(entry, self.console_locale)
    }

    /// The locale a session-less sender resolves at (`DBC.Locale`).
    #[must_use]
    pub fn console_locale(&self) -> Locale {
        self.console_locale
    }

    /// [`MangosStrings::get`] with `args` substituted into it.
    ///
    /// The counterpart of `PSendSysMessage(entry, ...)`; `get` alone is `SendSysMessage(entry)`.
    /// Arguments are consumed positionally in the order the upstream call pushes them. A template
    /// that disagrees with `args` is logged against its row id and still sent — see
    /// [`crate::printf`] for the exact degrade of each disagreement.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::PSendSysMessage(int32 entry, ...)`
    /// (:1194)
    #[must_use]
    pub fn format(&self, entry: i32, locale: Locale, args: &[FmtArg<'_>]) -> String {
        let template = self.get(entry, locale);
        let (text, report) = printf::format(template, args);
        if let Some(summary) = printf::report_summary(report) {
            tracing::warn!(
                entry,
                locale = locale.name(),
                arguments = args.len(),
                disagreement = summary,
                "a `mangos_string` template disagrees with its arguments; sent as rendered"
            );
        }
        text
    }

    /// [`MangosStrings::format`] at the console locale.
    #[must_use]
    pub fn format_console(&self, entry: i32, args: &[FmtArg<'_>]) -> String {
        self.format(entry, self.console_locale, args)
    }

    /// Whether `entry` has a row.
    #[must_use]
    pub fn contains(&self, entry: i32) -> bool {
        self.strings.contains_key(&entry)
    }

    /// How many rows are loaded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.strings.len()
    }

    /// Whether the table came up empty — the state a failed load leaves behind, in which every
    /// message resolves to [`MISSING_STRING`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }
}

/// The `mangos_string` rows the in-process test harness serves, as `(id, content_default)`.
///
/// The harness builds a `MapState` with no database (see `world::harness`), so a converted call
/// site would resolve every id to [`MISSING_STRING`] there and every message assertion in the suite
/// would go dark. This table keeps them meaningful.
///
/// It is **not** a second source of truth. `mangos_string_fixture_matches_the_database` compares
/// every row here against `vanilla.mangos_string` byte for byte, which is a stronger check than the
/// hardcoded call-site literals it replaces ever had: those only ever compared one Rust literal to
/// another. Grow this table as each call-site family converts.
#[cfg(any(test, feature = "testkit"))]
pub(crate) const HARNESS_ROWS: &[(i32, &str)] = &[
    (
        crate::lang::ITEM_ADDED_TO_LIST,
        "Item '%i' '%s' added to list with maxcount '%i' and incrtime '%i'",
    ),
    (
        crate::lang::ITEM_NOT_FOUND,
        "Item '%i' not found in database.",
    ),
    (
        crate::lang::ITEM_DELETED_FROM_LIST,
        "Item '%i' '%s' deleted from vendor list",
    ),
    (
        crate::lang::ITEM_NOT_IN_LIST,
        "Item '%i' not found in vendor list.",
    ),
    (
        crate::lang::ITEM_ALREADY_IN_LIST,
        "Item '%i' already in vendor list.",
    ),
    (
        crate::lang::COMMAND_VENDORSELECTION,
        "You must select a vendor",
    ),
    (
        crate::lang::COMMAND_ADDVENDORITEMITEMS,
        "Vendor has too many items (max 128)",
    ),
    (
        crate::lang::OPVP_SI_CAPTURE_H,
        "|cffffff00The Horde has collected 200 silithyst!|r",
    ),
    (
        crate::lang::OPVP_SI_CAPTURE_A,
        "|cffffff00The Alliance has collected 200 silithyst!|r",
    ),
    (
        crate::lang::LOOKUP_PLAYER_ACCOUNT,
        "Characters at account %s (Id: %u)",
    ),
    (crate::lang::NO_PLAYERS_FOUND, "No players found!"),
    (crate::lang::YOU_IN_FLIGHT, "Cannot do that while flying."),
    (crate::lang::NO_MOUNT, "There is no such mount."),
    (crate::lang::BAD_VALUE, "Incorrect values."),
    (crate::lang::COMMAND_NOCREATUREFOUND, "No creatures found!"),
    (crate::lang::YOU_GIVE_MOUNT, "You give a mount to %s."),
    (crate::lang::MOUNT_GIVED, "%s gave you a mount."),
    (
        crate::lang::YOURS_SECURITY_IS_LOW,
        "You have low security level for this.",
    ),
    (crate::lang::ACCOUNT_LIST_EMPTY, "No online players."),
    (
        crate::lang::CHARACTERS_LIST_LINE_CHAT,
        "%u - |cffffffff|Hplayer:%s|h[%s]|h|r %s %s %u",
    ),
    (
        crate::lang::ACCOUNT_LIST_LINE_CHAT,
        "%u - %s (Online:%s IP:%s GM:%u Expansion:%u)",
    ),
];

/// [`HARNESS_ROWS`] as a store, at the default console locale.
#[cfg(any(test, feature = "testkit"))]
#[must_use]
pub(crate) fn harness_strings() -> MangosStrings {
    MangosStrings::from_rows(
        crate::locales::DEFAULT_LOCALE,
        HARNESS_ROWS
            .iter()
            .map(|&(entry, text)| (entry, LocaleText::new(text.to_owned()))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang;

    /// A row with its `content_default` and whichever `content_locN` overrides the test needs —
    /// the builder `LocaleText`'s mutating `set` does not provide.
    fn row(default: &str, overrides: &[(Locale, &str)]) -> LocaleText {
        let mut text = LocaleText::new(default.to_owned());
        for &(locale, override_text) in overrides {
            text.set(locale, override_text.to_owned());
        }
        text
    }

    /// A store with a German override on the vendor refusal and the four-argument add-to-list row,
    /// standing in for a realm that has a locale pack installed. The live table has none, so this
    /// fixture is the only thing that can tell a working locale resolver from a broken one.
    fn localized_store() -> MangosStrings {
        MangosStrings::from_rows(
            Locale::EnUs,
            [
                (
                    lang::COMMAND_VENDORSELECTION,
                    row(
                        "You must select a vendor",
                        &[
                            (Locale::DeDe, "Du musst einen Handler auswahlen"),
                            (Locale::FrFr, ""),
                        ],
                    ),
                ),
                (
                    lang::ITEM_ADDED_TO_LIST,
                    row(
                        "Item '%i' '%s' added to list with maxcount '%i' and incrtime '%i'",
                        &[(
                            Locale::DeDe,
                            "Gegenstand '%i' '%s' mit maxcount '%i' und incrtime '%i' eingetragen",
                        )],
                    ),
                ),
                (
                    lang::ITEM_NOT_FOUND,
                    row("Item '%i' not found in database.", &[]),
                ),
            ],
        )
    }

    #[test]
    fn a_session_locale_actually_changes_the_string() {
        // Arrange
        let strings = localized_store();

        // Act / Assert: the German session reads the override…
        assert_eq!(
            strings.get(lang::COMMAND_VENDORSELECTION, Locale::DeDe),
            "Du musst einen Handler auswahlen"
        );
        // …and every other locale still reads `content_default`.
        assert_eq!(
            strings.get(lang::COMMAND_VENDORSELECTION, Locale::EnUs),
            "You must select a vendor"
        );
        assert_eq!(
            strings.get(lang::COMMAND_VENDORSELECTION, Locale::KoKr),
            "You must select a vendor"
        );
        // An empty override is not an override — a blank `content_loc2` must not blank the message.
        assert_eq!(
            strings.get(lang::COMMAND_VENDORSELECTION, Locale::FrFr),
            "You must select a vendor"
        );
    }

    #[test]
    fn substitution_follows_the_localized_template_not_the_default_one() {
        // Arrange: the German row reorders nothing but re-words everything — a formatter that
        // ignored the locale would produce the English sentence with German-session arguments.
        let strings = localized_store();

        // Act
        let text = strings.format(
            lang::ITEM_ADDED_TO_LIST,
            Locale::DeDe,
            &[
                FmtArg::from(2589u32),
                FmtArg::from("Leinenstoff"),
                FmtArg::from(10u32),
                FmtArg::from(3600u32),
            ],
        );

        // Assert
        assert_eq!(
            text,
            "Gegenstand '2589' 'Leinenstoff' mit maxcount '10' und incrtime '3600' eingetragen"
        );
    }

    #[test]
    fn arguments_land_in_upstream_order() {
        // Arrange: four arguments, two of them interchangeable-looking integers.
        let strings = localized_store();

        // Act
        let text = strings.format(
            lang::ITEM_ADDED_TO_LIST,
            Locale::EnUs,
            &[
                FmtArg::from(2589u32),
                FmtArg::from("Linen Cloth"),
                FmtArg::from(10u32),
                FmtArg::from(3600u32),
            ],
        );

        // Assert: maxcount is 10 and incrtime 3600, in that order — a transposition still renders.
        assert_eq!(
            text,
            "Item '2589' 'Linen Cloth' added to list with maxcount '10' and incrtime '3600'"
        );
    }

    #[test]
    fn an_argument_count_mismatch_degrades_instead_of_panicking() {
        // Arrange: a four-directive row and a caller that passes two — the shape an operator
        // creates by editing a row, and the shape a future call site creates by dropping an arg.
        let strings = localized_store();

        // Act
        let text = strings.format(
            lang::ITEM_ADDED_TO_LIST,
            Locale::EnUs,
            &[FmtArg::from(2589u32), FmtArg::from("Linen Cloth")],
        );

        // Assert: what could be substituted was, the rest is visibly unfilled, nothing panicked,
        // and nothing was truncated away.
        assert_eq!(
            text,
            "Item '2589' 'Linen Cloth' added to list with maxcount '%i' and incrtime '%i'"
        );

        // …and the same holds with too many arguments.
        let text = strings.format(
            lang::ITEM_NOT_FOUND,
            Locale::EnUs,
            &[FmtArg::from(7u32), FmtArg::from(8u32)],
        );
        assert_eq!(text, "Item '7' not found in database.");
    }

    #[test]
    fn a_missing_entry_answers_the_upstream_error_literal() {
        let strings = localized_store();
        assert_eq!(strings.get(1_999_999, Locale::EnUs), MISSING_STRING);
        assert!(!strings.contains(1_999_999));
        assert_eq!(strings.format(1_999_999, Locale::EnUs, &[]), MISSING_STRING);
    }

    /// The proof the harness fixture is not a second source of truth: every row it serves must be
    /// byte-identical to the shipped table, template directives and all.
    ///
    /// This is what replaced the hardcoded call-site literals' "byte-for-byte" tests. Those
    /// compared one Rust literal to another and could only ever restate themselves; this one puts
    /// the DB on the other side of the `assert_eq!`.
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn mangos_string_fixture_matches_the_database() -> Result<(), Box<dyn std::error::Error>>
    {
        // Arrange
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act
        let strings = MangosStrings::load(&pool, Locale::EnUs).await?;

        // Assert: every fixture row exists and reads exactly as the table has it.
        for &(entry, expected) in super::HARNESS_ROWS {
            assert!(strings.contains(entry), "mangos_string {entry} is missing");
            assert_eq!(
                strings.get(entry, Locale::EnUs),
                expected,
                "mangos_string {entry} drifted from the harness fixture"
            );
        }
        Ok(())
    }

    #[test]
    fn the_console_resolves_at_the_realm_locale_not_a_session_one() {
        // Arrange: a realm configured `DBC.Locale = 3` (deDE), on data that HAS German, with
        // English-speaking sessions on it.
        let strings = MangosStrings::from_rows(
            super::console_locale(&dbc_speaking(&[Locale::EnUs, Locale::DeDe]), 3),
            [(
                lang::COMMAND_VENDORSELECTION,
                row(
                    "You must select a vendor",
                    &[(Locale::DeDe, "Du musst einen Handler auswahlen")],
                ),
            )],
        );

        // Act / Assert: the console answers in the realm's locale…
        assert_eq!(
            strings.console(lang::COMMAND_VENDORSELECTION),
            "Du musst einen Handler auswahlen"
        );
        assert_eq!(strings.console_locale(), Locale::DeDe);
        // …while an English session on the same realm still reads English.
        assert_eq!(
            strings.get(lang::COMMAND_VENDORSELECTION, Locale::EnUs),
            "You must select a vendor"
        );
    }

    /// A `ChrRaces.dbc` whose Human row is named in each of `locales` — the row
    /// `World::DetectDBCLang` probes. See `crate::locales::tests` for why this has to be synthetic.
    fn dbc_speaking(locales: &[Locale]) -> dbc::Dbc {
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

    /// `DBC.Locale` is resolved by `DetectDBCLang`, not read literally — so `255` ("auto-detect")
    /// answers the locale the DATA carries, and a configured locale the data lacks is refused.
    ///
    /// This is the seam `mangos_strings` was written with and the DBC-locale axis now fills: the
    /// console's locale is `SetDbc2StorageLocaleIndex(GetDefaultDbcLocale())`, i.e. the *detected*
    /// default, and reading the config integer directly gets two cases wrong. Both are asserted
    /// below because both are reachable on a shipped realm: `255` is the shipped default value.
    ///
    /// Mutation: making [`console_locale`] read the key literally again
    /// (`ALL_LOCALES.get(dbc_locale as usize).unwrap_or(DEFAULT_LOCALE)`) fails this and only this
    /// test — measured, 1 failure.
    ///
    /// upstream: classic/src/game/World/World.cpp:910 + `World::DetectDBCLang` (:1462)
    #[test]
    fn the_console_locale_is_the_detected_dbc_locale_not_the_raw_config_key() {
        // Auto-detect on German-only data answers German — NOT `enUS`, which is what reading the
        // key literally gives, and which would have made upstream's console speak the wrong
        // language on every non-English realm running the shipped default config.
        let german_only = dbc_speaking(&[Locale::DeDe]);
        assert_eq!(super::console_locale(&german_only, 255), Locale::DeDe);

        // A configured locale the data HAS is honoured…
        let both = dbc_speaking(&[Locale::EnUs, Locale::DeDe]);
        assert_eq!(super::console_locale(&both, 3), Locale::DeDe);
        assert_eq!(super::console_locale(&both, 0), Locale::EnUs);

        // …and one the data LACKS is refused, leaving the detector's own pick rather than pinning
        // an empty slot. `DBC.Locale = 3` on English-only data is English, not German.
        let english_only = dbc_speaking(&[Locale::EnUs]);
        assert_eq!(super::console_locale(&english_only, 3), Locale::EnUs);
        // An out-of-range key is upstream's "Incorrect DBC.Locale!" branch, then the same probe.
        assert_eq!(super::console_locale(&english_only, 7), Locale::EnUs);

        // Data that names no locale at all cannot abort here — `serve_until` is the one that
        // refuses to serve — so it degrades to the default and warns.
        assert_eq!(
            super::console_locale(&dbc::Dbc::empty(), 255),
            crate::locales::DEFAULT_LOCALE
        );
    }
}
