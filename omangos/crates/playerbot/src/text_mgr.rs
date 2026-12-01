//! The bot text catalog — every line a bot says, by category name (`hello`, `goodbye`,
//! `suggest_instance`, `reply`, `aoe`, …), with its localised variants and the per-category chance
//! a line is said at all.
//!
//! A port of upstream's `PlayerbotTextMgr`. The rows are `vanilla.ai_playerbot_texts` and
//! `vanilla.ai_playerbot_texts_chance`, imported by `dbtool import` from the playerbots checkout
//! (all categories, the toxic and meme ones included) and loaded once at world boot
//! (`playerbot_host::texts::load_and_install`) into the process-wide manager behind [`get`]. Until
//! that load runs — unit tests, a world started before the import — [`get`] serves an embedded
//! fallback built from the small enUS subsets the suggestion, bark and reply modules carry
//! ([`TextMgr::embedded`]), so a bot is never mute.
//!
//! Selection mirrors upstream: a uniformly random row of the category ([`TextMgr::bot_text`]), the
//! row's locale text when a locale is chosen and that column is filled, else the base text;
//! [`TextMgr::roll_text_chance`] is `urand(0, 100) < probability` for a category with a chance row
//! and always true otherwise. The caller supplies the random draws, so the pick is deterministic
//! under test.
//!
//! Placeholders (`%zone_name`, `%instance_name`, `%item_link`, `%s`, `<target>`, …) are replaced by
//! [`replace_placeholders`], longest key first — see its doc for why that differs from upstream.
//!
//! upstream: `classic/src/modules/PlayerBots/playerbot/PlayerbotTextMgr.cpp` [`PlayerbotTextMgr`]

use std::collections::HashMap;
use std::sync::OnceLock;

/// The number of locale columns (`text_loc1` … `text_loc8`). upstream: `MAX_LOCALE - 1`.
pub const LOCALE_COLUMNS: usize = 8;

/// One `ai_playerbot_texts` row as the loader reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextRow {
    /// The category (`name`).
    pub name: String,
    /// The base (enUS) text.
    pub text: String,
    /// `0` = say, `1` = yell.
    pub say_type: u8,
    /// For `name = 'reply'`: the [`ChatReplyType`] this line answers.
    pub reply_type: u8,
    /// `text_loc1` … `text_loc8` (empty = not translated).
    pub locales: [String; LOCALE_COLUMNS],
}

/// One line of a category. upstream: `BotTextEntry`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BotTextEntry {
    /// The base (enUS) text.
    pub text: String,
    /// `text_loc1` … `text_loc8`.
    pub locales: [String; LOCALE_COLUMNS],
    /// `0` = say, `1` = yell.
    pub say_type: u8,
    /// The [`ChatReplyType`] a `reply` line answers.
    pub reply_type: u8,
}

impl BotTextEntry {
    /// The text for `locale` (`1..=8` selects `text_loc<n>`; `0` or an empty column is the base
    /// text). upstream: the `localePrio == -1 ? m_text : m_text_locales[localePrio]` choice.
    #[must_use]
    pub fn text_for(&self, locale: u8) -> &str {
        usize::from(locale)
            .checked_sub(1)
            .and_then(|i| self.locales.get(i))
            .filter(|t| !t.is_empty())
            .map_or(self.text.as_str(), String::as_str)
    }
}

/// What a chat reply answers. upstream: `ChatReplyType` (`PlayerbotTextMgr.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChatReplyType {
    /// `REPLY_NOT_UNDERSTAND`.
    NotUnderstand = 0,
    /// `REPLY_GRUDGE`.
    Grudge = 1,
    /// `REPLY_VICTIM`.
    Victim = 2,
    /// `REPLY_ATTACKER`.
    Attacker = 3,
    /// `REPLY_HELLO`.
    Hello = 4,
    /// `REPLY_NAME`.
    Name = 5,
    /// `REPLY_ADMIN_ABUSE`.
    AdminAbuse = 6,
}

/// The process-wide catalog. upstream: the `sPlayerbotTextMgr` singleton.
#[derive(Clone, Debug, Default)]
pub struct TextMgr {
    texts: HashMap<String, Vec<BotTextEntry>>,
    chances: HashMap<String, u32>,
    loaded_from_db: bool,
}

/// Reduce a random draw to an index below `len`, or `None` for an empty list.
fn index(draw: u64, len: usize) -> Option<usize> {
    (len != 0).then(|| crate::num::usize_from_u64(draw) % len)
}

impl TextMgr {
    /// Build the catalog from the table rows and the `(name, probability)` chance rows. upstream:
    /// `PlayerbotTextMgr::LoadBotTexts` + `LoadBotTextChance`.
    #[must_use]
    pub fn from_rows(rows: Vec<TextRow>, chances: Vec<(String, u32)>) -> Self {
        let mut texts: HashMap<String, Vec<BotTextEntry>> = HashMap::new();
        for row in rows {
            texts.entry(row.name).or_default().push(BotTextEntry {
                text: row.text,
                locales: row.locales,
                say_type: row.say_type,
                reply_type: row.reply_type,
            });
        }
        Self {
            texts,
            chances: chances.into_iter().collect(),
            loaded_from_db: true,
        }
    }

    /// The fallback catalog: the enUS lines embedded in the suggestion, combat-bark and chat-reply
    /// modules, plus the greeting / farewell lines the town life says, and upstream's three chance
    /// rows. Served by [`get`] until the database catalog is installed.
    #[must_use]
    pub fn embedded() -> Self {
        let mut mgr = Self::default();
        let mut push = |name: &str, text: &str, reply_type: u8| {
            mgr.texts
                .entry(name.to_owned())
                .or_default()
                .push(BotTextEntry {
                    text: text.to_owned(),
                    reply_type,
                    ..BotTextEntry::default()
                });
        };
        for &(name, text) in crate::suggest::embedded_texts() {
            push(name, text, 0);
        }
        for &(name, text) in crate::say::embedded_barks() {
            push(name, text, 0);
        }
        for &(kind, text) in crate::chat_reply::embedded_replies() {
            push("reply", text, kind.reply_type() as u8);
        }
        for &text in EMBEDDED_HELLO {
            push("hello", text, 0);
        }
        for &text in EMBEDDED_GOODBYE {
            push("goodbye", text, 0);
        }
        for &(name, chance) in EMBEDDED_CHANCES {
            mgr.chances.insert(name.to_owned(), chance);
        }
        mgr
    }

    /// Whether this catalog came from the database (not the embedded fallback).
    #[must_use]
    pub fn loaded_from_db(&self) -> bool {
        self.loaded_from_db
    }

    /// How many lines `name` has.
    #[must_use]
    pub fn count(&self, name: &str) -> usize {
        self.texts.get(name).map_or(0, Vec::len)
    }

    /// Every category name, for diagnostics.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.texts.keys().map(String::as_str)
    }

    /// Every line of `name` (empty when unknown).
    #[must_use]
    pub fn lines(&self, name: &str) -> &[BotTextEntry] {
        self.texts.get(name).map_or(&[], Vec::as_slice)
    }

    /// A random line of `name`, `draw` choosing it; `None` when the category is empty (pick the
    /// locale with [`BotTextEntry::text_for`]). upstream: `GetBotText(std::string name)` (which returns `""`
    /// for an unknown name).
    #[must_use]
    pub fn bot_text(&self, name: &str, draw: u64) -> Option<&BotTextEntry> {
        let list = self.texts.get(name)?;
        list.get(index(draw, list.len())?)
    }

    /// A random line of `name` with `placeholders` replaced — the category name itself when it has
    /// no lines, exactly like upstream (`if (botText.empty()) botText = name;`), which is how a
    /// caller's literal template (`"Posted to trade, %rand1"`) is still said.
    /// upstream: `GetBotText(std::string name, std::map placeholders)`.
    #[must_use]
    pub fn bot_text_with(
        &self,
        name: &str,
        placeholders: &[(&str, &str)],
        locale: u8,
        draw: u64,
    ) -> String {
        let text = self
            .bot_text(name, draw)
            .map_or(name, |entry| entry.text_for(locale));
        replace_placeholders(text, placeholders)
    }

    /// A random `reply` line answering `reply_type`, placeholders replaced, or `None` when no line
    /// answers it.
    ///
    /// upstream: `GetBotText(ChatReplyType, placeholders)` indexes `proper_list[urand(0, size - 1)]`
    /// without checking the filtered list is non-empty — for a reply type with no rows that is
    /// `urand(0, UINT32_MAX)` into an empty vector, undefined behaviour. Here it is `None`
    /// (`UPSTREAM_BUGS` U175, a chat reply type with no lines indexes an empty list).
    #[must_use]
    pub fn reply_text(
        &self,
        reply_type: ChatReplyType,
        placeholders: &[(&str, &str)],
        locale: u8,
        draw: u64,
    ) -> Option<String> {
        let proper: Vec<&BotTextEntry> = self
            .lines("reply")
            .iter()
            .filter(|entry| entry.reply_type == reply_type as u8)
            .collect();
        let entry = proper.get(index(draw, proper.len())?)?;
        Some(replace_placeholders(entry.text_for(locale), placeholders))
    }

    /// Whether a line of `name` is said this time: always, for a name with no (or a zero) chance
    /// row; else `urand(0, 100) < probability` with `draw` as the roll. upstream:
    /// `PlayerbotTextMgr::rollTextChance` (`if (!botTextChance[name]) return true;`).
    #[must_use]
    pub fn roll_text_chance(&self, name: &str, draw: u64) -> bool {
        match self.chances.get(name).copied() {
            None | Some(0) => true,
            Some(probability) => draw % 101 < u64::from(probability),
        }
    }

    /// The chance-gated pick: `None` when the chance roll fails or `name` has no lines, else a line
    /// with `placeholders` replaced. upstream: `GetBotText(name, text&, placeholders)`.
    #[must_use]
    pub fn rolled_text(
        &self,
        name: &str,
        placeholders: &[(&str, &str)],
        locale: u8,
        roll: u64,
        draw: u64,
    ) -> Option<String> {
        if !self.roll_text_chance(name, roll) {
            return None;
        }
        let entry = self.bot_text(name, draw)?;
        Some(replace_placeholders(entry.text_for(locale), placeholders))
    }
}

/// Replace every placeholder key in `text` with its value. Keys are applied **longest first**:
/// upstream walks a `std::map` in key order, so `%quest` is replaced before `%quest_link` and eats
/// its prefix (`"%quest_link"` becomes `"<quest>_link"`) whenever both are supplied. No upstream
/// caller supplies a key together with one it prefixes today (`%price` and `%price_min` are set on
/// different branches), so the order is not observable there; here the longer key wins regardless,
/// so a caller that ever does cannot corrupt its line. A value containing its own key is not
/// re-scanned.
/// upstream: `PlayerbotTextMgr::ReplacePlaceholders` / `ReplaceAll`.
#[must_use]
pub fn replace_placeholders(text: &str, placeholders: &[(&str, &str)]) -> String {
    let mut ordered: Vec<&(&str, &str)> =
        placeholders.iter().filter(|(k, _)| !k.is_empty()).collect();
    ordered.sort_by_key(|(key, _)| std::cmp::Reverse(key.len()));
    let mut out = text.to_owned();
    for (key, value) in ordered {
        out = out.replace(key, value);
    }
    out
}

static INSTALLED: OnceLock<TextMgr> = OnceLock::new();
static EMBEDDED: OnceLock<TextMgr> = OnceLock::new();

/// Install the database catalog. Call once at world boot, before bots tick; a second call is
/// ignored (the catalog is static). An empty catalog (the import has not run) is not installed, so
/// [`get`] keeps serving the embedded fallback.
pub fn install(mgr: TextMgr) {
    let lines: usize = mgr.texts.values().map(Vec::len).sum();
    if lines == 0 {
        tracing::warn!(
            "no playerbot texts in the database (run `dbtool import`); bots use their embedded lines"
        );
        return;
    }
    let categories = mgr.texts.len();
    if INSTALLED.set(mgr).is_err() {
        tracing::warn!("playerbot texts already installed; ignoring");
    } else {
        tracing::info!(lines, categories, "loaded playerbot texts");
    }
}

/// The catalog: the database one once installed, else the embedded fallback.
#[must_use]
pub fn get() -> &'static TextMgr {
    INSTALLED
        .get()
        .unwrap_or_else(|| EMBEDDED.get_or_init(TextMgr::embedded))
}

/// enUS `hello` lines for the fallback, verbatim from `ai_playerbot_texts`.
const EMBEDDED_HELLO: &[&str] = &[
    "Hello",
    "Hello!",
    "Hi",
    "Hi!",
    "Hello there!",
    "Hey there!",
    "Greetings!",
    "Well met!",
];

/// enUS `goodbye` lines for the fallback, verbatim from `ai_playerbot_texts`.
const EMBEDDED_GOODBYE: &[&str] = &[
    "Goodbye!",
    "Bye bye!",
    "See you later!",
    "Take care!",
    "Catch you later!",
    "Farewell, friend!",
];

/// `ai_playerbot_texts_chance`, verbatim.
const EMBEDDED_CHANCES: &[(&str, u32)] = &[("taunt", 30), ("aoe", 75), ("loot", 20)];

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, text: &str) -> TextRow {
        TextRow {
            name: name.to_owned(),
            text: text.to_owned(),
            ..TextRow::default()
        }
    }

    #[test]
    fn a_category_draw_selects_each_of_its_lines() {
        let mgr = TextMgr::from_rows(vec![row("hello", "Hi"), row("hello", "Yo")], vec![]);
        let picked: Vec<&str> = (0..2)
            .filter_map(|d| mgr.bot_text("hello", d).map(|e| e.text.as_str()))
            .collect();
        assert_eq!(picked, vec!["Hi", "Yo"]);
        assert!(mgr.bot_text("goodbye", 0).is_none());
    }

    #[test]
    fn a_locale_column_replaces_the_base_text_only_when_filled() {
        let mut spanish = row("hello", "Hello");
        if let Some(loc) = spanish.locales.get_mut(5) {
            "Hola".clone_into(loc);
        }
        let mgr = TextMgr::from_rows(vec![spanish], vec![]);
        let entry = mgr.bot_text("hello", 0).expect("a line");
        assert_eq!(entry.text_for(6), "Hola");
        assert_eq!(entry.text_for(0), "Hello");
        assert_eq!(
            entry.text_for(2),
            "Hello",
            "an empty column falls back to enUS"
        );
    }

    #[test]
    fn an_unknown_category_says_its_own_name_with_placeholders_filled() {
        let mgr = TextMgr::from_rows(vec![row("hello", "Hi")], vec![]);
        assert_eq!(
            mgr.bot_text_with("Posted to trade, %rand1", &[("%rand1", "x")], 0, 0),
            "Posted to trade, x"
        );
    }

    #[test]
    fn placeholders_are_filled_longest_key_first() {
        assert_eq!(
            replace_placeholders(
                "%quest_link for %quest",
                &[("%quest", "Q"), ("%quest_link", "[Link]")]
            ),
            "[Link] for Q"
        );
        assert_eq!(
            replace_placeholders(
                "%zone_name is %s",
                &[("%zone_name", "Elwynn"), ("%s", "fine")]
            ),
            "Elwynn is fine"
        );
    }

    #[test]
    fn the_chance_row_gates_a_category_and_a_missing_row_always_passes() {
        let mgr = TextMgr::from_rows(vec![row("aoe", "Run!")], vec![("aoe".to_owned(), 75)]);
        assert!(mgr.roll_text_chance("aoe", 74));
        assert!(!mgr.roll_text_chance("aoe", 75));
        assert!(!mgr.roll_text_chance("aoe", 100));
        assert!(mgr.roll_text_chance("hello", 100), "no chance row = always");
        assert_eq!(mgr.rolled_text("aoe", &[], 0, 80, 0), None);
        assert_eq!(
            mgr.rolled_text("aoe", &[], 0, 10, 0).as_deref(),
            Some("Run!")
        );
    }

    #[test]
    fn a_reply_is_drawn_only_from_lines_of_its_reply_type() {
        let mut hello = row("reply", "Hi %s");
        hello.reply_type = ChatReplyType::Hello as u8;
        let shrug = row("reply", "what?");
        let mgr = TextMgr::from_rows(vec![hello, shrug], vec![]);
        for draw in 0..4 {
            assert_eq!(
                mgr.reply_text(ChatReplyType::Hello, &[("%s", "Bob")], 0, draw)
                    .as_deref(),
                Some("Hi Bob")
            );
        }
        assert_eq!(
            mgr.reply_text(ChatReplyType::AdminAbuse, &[], 0, 0),
            None,
            "a reply type with no rows is None, not a pick out of an empty list"
        );
    }

    #[test]
    fn the_embedded_fallback_covers_every_category_the_bots_say() {
        let mgr = TextMgr::embedded();
        assert!(!mgr.loaded_from_db());
        for name in [
            "suggest_something",
            "suggest_instance",
            "suggest_trade",
            "suggest_sell",
            "hello",
            "goodbye",
            "aoe",
            "low health",
            "reply",
        ] {
            assert!(mgr.count(name) > 0, "embedded catalog has no {name}");
        }
        assert!(mgr.reply_text(ChatReplyType::Hello, &[], 0, 0).is_some());
    }
}
