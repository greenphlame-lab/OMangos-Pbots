//! Name character-set validation: the script whitelists a player, pet or guild-charter name is
//! measured against, and the realm-zone policy that picks which of them apply.
//!
//! upstream: classic/src/shared/Util/Util.h (`isBasicLatinCharacter` … `isEastAsianString`) +
//! classic/src/game/Globals/ObjectMgr.cpp (`LanguageType`, `GetRealmLanguageType`, `isValidString`)

/// Which scripts a realm zone admits, as the `LanguageType` bitmask upstream ORs together.
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `LanguageType`
mod language_type {
    /// `LT_BASIC_LATIN` — no extended script admitted, only the basic-Latin fallback arm.
    pub const BASIC_LATIN: u32 = 0x0000;
    /// `LT_EXTENDEN_LATIN` (upstream's spelling).
    pub const EXTENDED_LATIN: u32 = 0x0001;
    /// `LT_CYRILLIC`.
    pub const CYRILLIC: u32 = 0x0002;
    /// `LT_EAST_ASIA`.
    pub const EAST_ASIA: u32 = 0x0004;
    /// `LT_ANY` — every script.
    pub const ANY: u32 = 0xFFFF;
}

/// The scripts realm zone `realm_zone` admits. `create` distinguishes character creation from
/// login/rename: the tournament and CN realm zones are basic-Latin-only at create but accept
/// anything afterwards, so an already-created name is never retroactively rejected.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `GetRealmLanguageType`
#[must_use]
pub fn realm_language_type(realm_zone: u32, create: bool) -> u32 {
    match realm_zone {
        // REALM_ZONE_UNKNOWN / _DEVELOPMENT / _TEST_SERVER / _QA_SERVER — any language.
        0 | 1 | 26 | 28 => language_type::ANY,
        // _UNITED_STATES / _OCEANIC / _LATIN_AMERICA / _ENGLISH / _GERMAN / _FRENCH / _SPANISH.
        2..=4 | 8..=11 => language_type::EXTENDED_LATIN,
        // _KOREA / _TAIWAN / _CHINA.
        6 | 14 | 16 => language_type::EAST_ASIA,
        // _RUSSIAN.
        12 => language_type::CYRILLIC,
        // The tournament and CN zones: basic-Latin at create, any at login.
        _ => {
            if create {
                language_type::BASIC_LATIN
            } else {
                language_type::ANY
            }
        }
    }
}

/// `isBasicLatinCharacter` — `a`–`z` / `A`–`Z` only.
/// upstream: classic/src/shared/Util/Util.h `isBasicLatinCharacter`
fn is_basic_latin(c: char) -> bool {
    c.is_ascii_alphabetic()
}

/// `isExtendedLatinCharacter` — basic Latin plus the Latin-1 Supplement and Latin Extended-A ranges
/// vanilla whitelists.
/// upstream: classic/src/shared/Util/Util.h `isExtendedLatinCharacter`
fn is_extended_latin(c: char) -> bool {
    is_basic_latin(c)
        || matches!(c,
            // LATIN CAPITAL LETTER A WITH GRAVE - LATIN CAPITAL LETTER O WITH DIAERESIS
            '\u{00C0}'..='\u{00D6}'
            // LATIN CAPITAL LETTER O WITH STROKE - LATIN SMALL LETTER SHARP S
            | '\u{00D8}'..='\u{00DF}'
            // LATIN SMALL LETTER A WITH GRAVE - LATIN SMALL LETTER O WITH DIAERESIS
            | '\u{00E0}'..='\u{00F6}'
            // LATIN SMALL LETTER O WITH STROKE - LATIN SMALL LETTER THORN
            | '\u{00F8}'..='\u{00FE}'
            // LATIN CAPITAL LETTER A WITH MACRON - LATIN SMALL LETTER I WITH OGONEK
            | '\u{0100}'..='\u{012F}'
            // LATIN CAPITAL LETTER SHARP S
            | '\u{1E9E}')
}

/// `isCyrillicCharacter` — А–я plus Ё/ё.
/// upstream: classic/src/shared/Util/Util.h `isCyrillicCharacter`
fn is_cyrillic(c: char) -> bool {
    matches!(c, '\u{0410}'..='\u{044F}' | '\u{0401}' | '\u{0451}')
}

/// `isEastAsianCharacter` — Hangul, kana, CJK ideographs and halfwidth forms.
/// upstream: classic/src/shared/Util/Util.h `isEastAsianCharacter`
fn is_east_asian(c: char) -> bool {
    matches!(c,
        '\u{1100}'..='\u{11F9}'   // Hangul Jamo
        | '\u{3041}'..='\u{30FF}' // Hiragana + Katakana
        | '\u{3131}'..='\u{318E}' // Hangul Compatibility Jamo
        | '\u{31F0}'..='\u{31FF}' // Katakana Phonetic Ext.
        | '\u{3400}'..='\u{4DB5}' // CJK Ideographs Ext. A
        | '\u{4E00}'..='\u{9FC3}' // Unified CJK Ideographs
        | '\u{AC00}'..='\u{D7A3}' // Hangul Syllables
        | '\u{FF01}'..='\u{FFEE}') // Halfwidth forms
}

/// `isNumericOrSpace` — an ASCII digit or a plain space.
/// upstream: classic/src/shared/Util/Util.h `isNumericOrSpace`
fn is_numeric_or_space(c: char) -> bool {
    c.is_ascii_digit() || c == ' '
}

/// Whether every character of `name` passes `admits`, with digits and spaces additionally allowed
/// when `numeric_or_space`. The empty string passes, exactly as upstream's `for` loop does — length
/// is the caller's separate check.
///
/// upstream: classic/src/shared/Util/Util.h `isBasicLatinString` and friends
fn is_all(name: &str, numeric_or_space: bool, admits: fn(char) -> bool) -> bool {
    name.chars()
        .all(|c| admits(c) || (numeric_or_space && is_numeric_or_space(c)))
}

/// Whether a public chat line is written in a script the realm admits.
///
/// Unlike [`is_valid_string`], this is per *character* and does not require the whole line to sit in
/// one script: basic ASCII always passes, and every other character must satisfy each admitted
/// class the realm's `LanguageType` names. A realm whose zone admits any language (`LT_ANY`, the
/// development/test zones) accepts everything.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::CheckPublicMessageLanguage` (:8163)
#[must_use]
pub fn check_public_message_language(message: &str, realm_zone: u32) -> bool {
    let admitted = realm_language_type(realm_zone, false);
    if admitted == language_type::ANY {
        return true;
    }
    message.chars().all(|c| {
        if (c as u32) <= 127 {
            return true;
        }
        if admitted & language_type::EXTENDED_LATIN != 0 && !is_extended_latin(c) {
            return false;
        }
        if admitted & language_type::CYRILLIC != 0 && !is_cyrillic(c) {
            return false;
        }
        if admitted & language_type::EAST_ASIA != 0 && !is_east_asian(c) {
            return false;
        }
        true
    })
}

/// Whether `name` is written entirely in one script the realm admits.
///
/// `strict_mask` is the `StrictPlayerNames`/`StrictPetNames`/`StrictCharterNames` config value:
/// bit `0x2` admits whatever [`realm_language_type`] returns for the realm zone, bit `0x1` admits
/// basic Latin, and a mask of `0` ignores the realm entirely and admits any single one of extended
/// Latin, Cyrillic or East Asian. **A mask with neither bit set but not equal to zero rejects
/// everything** — that is upstream's behaviour, not an oversight here.
///
/// The point of the check is that a name may not *mix* scripts: each arm tests the whole string
/// against one whitelist, so "Ｒex" (halfwidth R + ASCII) satisfies neither the Latin nor the East
/// Asian arm.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `isValidString`
#[must_use]
pub fn is_valid_string(
    name: &str,
    strict_mask: u32,
    realm_zone: u32,
    numeric_or_space: bool,
    create: bool,
) -> bool {
    if strict_mask == 0 {
        // Any language, ignoring the realm zone.
        return is_all(name, numeric_or_space, is_extended_latin)
            || is_all(name, numeric_or_space, is_cyrillic)
            || is_all(name, numeric_or_space, is_east_asian);
    }
    if strict_mask & 0x2 != 0 {
        let admitted = realm_language_type(realm_zone, create);
        if admitted & language_type::EXTENDED_LATIN != 0
            && is_all(name, numeric_or_space, is_extended_latin)
        {
            return true;
        }
        if admitted & language_type::CYRILLIC != 0 && is_all(name, numeric_or_space, is_cyrillic) {
            return true;
        }
        if admitted & language_type::EAST_ASIA != 0 && is_all(name, numeric_or_space, is_east_asian)
        {
            return true;
        }
    }
    strict_mask & 0x1 != 0 && is_all(name, numeric_or_space, is_basic_latin)
}

/// The two DB-driven name blocklists: the content database's `reserved_name` table (player, pet
/// and charter names nobody below GM may take) and the realm's antispam blacklist (substrings no
/// guild or charter name may contain).
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadReservedPlayersNames` /
/// `IsReservedName` and classic/src/game/Anticheat/module/Antispam/antispammgr.cpp
/// `AntispamMgr::LoadFromDB` / `CheckBlacklist`
#[derive(Debug, Default, Clone)]
pub struct NameBlocklists {
    /// `reserved_name.name`, lower-cased. upstream: `ObjectMgr::m_ReservedNames`.
    reserved: std::collections::HashSet<String>,
    /// `antispam_blacklist.string`, upper-cased, empty entries dropped.
    /// upstream: `AntispamMgr::_blacklist`.
    spam: Vec<String>,
}

impl NameBlocklists {
    /// Builds the lists from the raw table rows, normalizing them the way upstream's loaders do:
    /// reserved names lower-cased, blacklist entries upper-cased (`::toupper`, ASCII only) and the
    /// empty ones refused.
    ///
    /// upstream: `ObjectMgr::LoadReservedPlayersNames` (`wstrToLower`) and
    /// `AntispamMgr::LoadFromDB` (`std::transform(..., ::toupper)`)
    #[must_use]
    pub fn new(
        reserved: impl IntoIterator<Item = String>,
        spam: impl IntoIterator<Item = String>,
    ) -> Self {
        let mut blacklist: Vec<String> = Vec::new();
        for entry in spam {
            if entry.is_empty() {
                tracing::error!("refusing to load an empty antispam blacklist entry");
                continue;
            }
            let entry = entry.to_ascii_uppercase();
            if !blacklist.contains(&entry) {
                blacklist.push(entry);
            }
        }
        Self {
            reserved: reserved
                .into_iter()
                .map(|name| name.to_lowercase())
                .collect(),
            spam: blacklist,
        }
    }

    /// Loads both lists: `reserved_name` from the content schema and `realm.antispam_blacklist`.
    ///
    /// # Errors
    /// Returns the database error if either query fails.
    pub async fn load(pool: &sqlx::PgPool) -> Result<Self, sqlx::Error> {
        let reserved: Vec<String> = sqlx::query_scalar("SELECT name FROM vanilla.reserved_name")
            .fetch_all(pool)
            .await?;
        let spam: Vec<String> = sqlx::query_scalar("SELECT string FROM realm.antispam_blacklist")
            .fetch_all(pool)
            .await?;
        Ok(Self::new(reserved, spam))
    }

    /// Whether `name` is reserved, compared case-insensitively.
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::IsReservedName`
    #[must_use]
    pub fn is_reserved(&self, name: &str) -> bool {
        self.reserved.contains(&name.to_lowercase())
    }

    /// Whether a guild or charter name contains a blacklisted string. The match is a plain
    /// substring search of the name as given against the upper-cased entries, so it is
    /// case-sensitive: upstream's default `Antispam.NormalizeMask` of `0` normalizes nothing, which
    /// makes the normalized search identical to the original one.
    ///
    /// upstream: classic/src/game/Anticheat/module/libanticheat.cpp `AnticheatLib::ValidateGuildName`
    /// → antispammgr.cpp `AntispamMgr::CheckBlacklist`
    #[must_use]
    pub fn is_spam_guild_name(&self, name: &str) -> bool {
        self.spam.iter().any(|entry| name.contains(entry.as_str()))
    }
}

/// The process-global name blocklists, installed once at world boot.
static BLOCKLISTS: std::sync::OnceLock<NameBlocklists> = std::sync::OnceLock::new();

/// Installs the name blocklists for the process. A second install is ignored (logged), so the
/// first loaded lists stay authoritative.
pub fn install(lists: NameBlocklists) {
    if BLOCKLISTS.set(lists).is_err() {
        tracing::warn!("the name blocklists were already installed");
    }
}

/// The installed blocklists, or empty lists before [`install`] has run (headless tooling).
fn blocklists() -> &'static NameBlocklists {
    static EMPTY: std::sync::OnceLock<NameBlocklists> = std::sync::OnceLock::new();
    BLOCKLISTS
        .get()
        .unwrap_or_else(|| EMPTY.get_or_init(NameBlocklists::default))
}

/// Whether `name` is in the `reserved_name` table. upstream: `ObjectMgr::IsReservedName`.
#[must_use]
pub fn is_reserved_name(name: &str) -> bool {
    blocklists().is_reserved(name)
}

/// Whether a guild or charter name trips the antispam blacklist. upstream:
/// `AnticheatLib::ValidateGuildName`.
#[must_use]
pub fn is_spam_guild_name(name: &str) -> bool {
    blocklists().is_spam_guild_name(name)
}

#[cfg(test)]
mod tests {
    use super::{NameBlocklists, is_valid_string, realm_language_type};

    /// A reserved name matches whatever its case; the table's own case does not matter.
    /// upstream: `ObjectMgr::IsReservedName` (both sides `wstrToLower`ed)
    #[test]
    fn a_reserved_name_matches_case_insensitively() {
        let lists = NameBlocklists::new(["Thrall".to_owned()], []);
        assert!(lists.is_reserved("thrall"));
        assert!(lists.is_reserved("THRALL"));
        assert!(!lists.is_reserved("Thral"));
    }

    /// A guild name containing an upper-cased blacklist entry is spam; the match is a
    /// case-sensitive substring search, as upstream's default (`NormalizeMask` 0) leaves it.
    /// upstream: `AntispamMgr::CheckBlacklist`
    #[test]
    fn a_guild_name_containing_a_blacklisted_string_is_spam() {
        let lists = NameBlocklists::new([], ["goldpower".to_owned(), String::new()]);
        assert!(lists.is_spam_guild_name("GOLDPOWER"));
        assert!(lists.is_spam_guild_name("BESTGOLDPOWERX"));
        assert!(!lists.is_spam_guild_name("Goldpower"), "case-sensitive");
        assert!(!lists.is_spam_guild_name("Knights"));
    }

    /// The default shard config: `StrictPetNames`/`StrictPlayerNames` 0, which ignores the realm
    /// zone and admits any *single* script.
    const ANY_SCRIPT: u32 = 0;
    /// `REALM_ZONE_UNITED_STATES`.
    const US: u32 = 2;

    /// A public chat line is judged per character, not as a whole: basic ASCII always passes, so a
    /// mixed ASCII+admitted-script line is fine where the same string would fail
    /// [`is_valid_string`]'s single-script rule. A realm zone that admits any language never
    /// refuses anything.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::CheckPublicMessageLanguage`
    #[test]
    fn a_public_line_is_checked_per_character_against_the_realm_zone() {
        use super::check_public_message_language;
        /// `REALM_ZONE_RUSSIAN` — Cyrillic only.
        const RU: u32 = 12;
        /// `REALM_ZONE_DEVELOPMENT` — `LT_ANY`.
        const DEV: u32 = 1;

        // A US (extended latin) realm.
        assert!(check_public_message_language("hello there", US));
        assert!(check_public_message_language("Grìmfang says hi", US));
        assert!(
            !check_public_message_language("Мишка", US),
            "cyrillic is not admitted on an extended-latin realm"
        );
        // A Russian realm admits Cyrillic, and ASCII alongside it.
        assert!(check_public_message_language("Мишка", RU));
        assert!(
            check_public_message_language("Мишка lvl 60", RU),
            "basic ASCII is whitelisted in every locale, mixed in or not"
        );
        // A development realm admits everything.
        assert!(check_public_message_language("Мишка こまいぬ Grìm", DEV));
    }

    #[test]
    fn a_single_script_name_passes_and_a_mixed_one_does_not() {
        // Arrange/Act/Assert: each of the three whitelists on its own.
        assert!(is_valid_string("Rex", ANY_SCRIPT, US, false, false));
        assert!(is_valid_string("Grìmfang", ANY_SCRIPT, US, false, false));
        assert!(is_valid_string("Мишка", ANY_SCRIPT, US, false, false));
        assert!(is_valid_string("こまいぬ", ANY_SCRIPT, US, false, false));

        // Mixing scripts satisfies no single arm.
        assert!(
            !is_valid_string("Rexмишка", ANY_SCRIPT, US, false, false),
            "Latin + Cyrillic is not one script"
        );
    }

    #[test]
    fn digits_and_spaces_are_barred_unless_numeric_or_space_is_set() {
        // A pet/player name is checked with `numericOrSpace == false`; a guild charter with `true`.
        assert!(!is_valid_string("Rex 2", ANY_SCRIPT, US, false, false));
        assert!(is_valid_string("Rex 2", ANY_SCRIPT, US, true, false));
    }

    #[test]
    fn a_realm_zone_mask_admits_only_that_realms_scripts() {
        // Arrange: mask 0x2 = "realm zone specific" with no basic-Latin fallback.
        const REALM_ONLY: u32 = 0x2;
        const RUSSIAN: u32 = 12;

        // Act + Assert: a US realm takes extended Latin but not Cyrillic; a Russian realm the
        // reverse.
        assert!(is_valid_string("Rex", REALM_ONLY, US, false, false));
        assert!(!is_valid_string("Мишка", REALM_ONLY, US, false, false));
        assert!(is_valid_string("Мишка", REALM_ONLY, RUSSIAN, false, false));
        assert!(!is_valid_string("Rex", REALM_ONLY, RUSSIAN, false, false));

        // Bit 0x1 adds the basic-Latin fallback on top of the realm's own scripts.
        assert!(is_valid_string(
            "Rex",
            REALM_ONLY | 0x1,
            RUSSIAN,
            false,
            false
        ));
    }

    #[test]
    fn a_tournament_realm_is_basic_latin_at_create_and_open_afterwards() {
        // Arrange: REALM_ZONE_TOURNAMENT_5 falls to upstream's `create ? LT_BASIC_LATIN : LT_ANY`.
        const TOURNAMENT: u32 = 5;

        // Act + Assert.
        assert_eq!(realm_language_type(TOURNAMENT, true), 0x0000);
        assert_eq!(realm_language_type(TOURNAMENT, false), 0xFFFF);
        assert!(!is_valid_string("Мишка", 0x2, TOURNAMENT, false, true));
        assert!(is_valid_string("Мишка", 0x2, TOURNAMENT, false, false));
    }
}
