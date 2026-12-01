//! Canned conversational replies — a minimal port of `ChatReplyAction::GenerateReplyMessage`
//! (`strategy/actions/SayAction.cpp:1052`).
//!
//! Upstream a free/random bot answers a nearby `/say`, `/yell`, or whisper with a keyword-driven
//! canned line drawn from the `ai_playerbot_texts` `reply`/`hello` catalogs — no LLM required. Our
//! port keeps the player-visible behaviour (a bot greets back, acknowledges its name, brushes off an
//! insult, or shrugs at anything else) without the full word-by-word tense/quest parser, which only
//! drove finer text selection. The host gates *when* a reply fires (whisper always; say/yell only
//! when the bot is named — see `deliver_chat`); this module decides *what* it says.

/// The kind of canned reply, mirroring the subset of `ChatReplyType` a classic free bot actually
/// produces from a stranger's line. upstream: `ChatReplyType` (`PlayerbotTextMgr.h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyKind {
    /// Greeting keyword (`hi`/`hey`/`hello`/`wazzup`). upstream: `REPLY_HELLO`.
    Hello,
    /// The bot was named alongside an insult (`shut`/`noob`). upstream: `REPLY_GRUDGE`.
    Grudge,
    /// The bot was addressed by name with no other keyword. upstream: `REPLY_NAME`.
    Name,
    /// Anything else — a non-committal shrug. upstream: `REPLY_NOT_UNDERSTAND`.
    NotUnderstand,
}

/// Greeting keywords that trigger `REPLY_HELLO`. upstream: SayAction.cpp:1104.
const HELLO_WORDS: &[&str] = &["hi", "hey", "hello", "wazzup"];
/// Insult keywords that, when the bot is named, trigger `REPLY_GRUDGE`. upstream: SayAction.cpp:1130.
const INSULT_WORDS: &[&str] = &["shut", "noob"];

/// Classify an incoming chat line into a [`ReplyKind`]. `message` is the raw text; `named` is whether
/// the bot's own name appears in it (the host computes this so this stays pure). A greeting always
/// wins (upstream breaks on the first `hi`/`hey`/… hit); otherwise being named selects grudge (with
/// an insult) or a plain name-acknowledge; anything else is a shrug.
#[must_use]
pub fn classify(message: &str, named: bool) -> ReplyKind {
    let lower = message.to_lowercase();
    let greeted = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| HELLO_WORDS.contains(&w));
    if greeted {
        return ReplyKind::Hello;
    }
    if named {
        let insulted = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| INSULT_WORDS.contains(&w));
        return if insulted {
            ReplyKind::Grudge
        } else {
            ReplyKind::Name
        };
    }
    ReplyKind::NotUnderstand
}

/// enUS reply catalogs `(kind, line)`, `%s` standing in for the speaker's name. The greeting and
/// not-understand lines are verbatim from `ai_playerbot_texts` (`hello`/`reply`); the name/grudge
/// lines are in the same terse register (their exact upstream rows are locale-keyed and not embedded
/// here). The variant is chosen by `seed`, mirroring `PlayerbotTextMgr::GetBotText`'s random pick.
static REPLY_TEXTS: &[(ReplyKind, &str)] = &[
    (ReplyKind::Hello, "Hello"),
    (ReplyKind::Hello, "Hello!"),
    (ReplyKind::Hello, "Hi"),
    (ReplyKind::Hello, "Hi!"),
    (ReplyKind::Hello, "Hello there!"),
    (ReplyKind::Name, "Yes, %s?"),
    (ReplyKind::Name, "What is it, %s?"),
    (ReplyKind::Name, "You called, %s?"),
    (ReplyKind::Name, "That's me!"),
    (ReplyKind::Grudge, "Watch your tongue, %s."),
    (ReplyKind::Grudge, "Keep talking, %s."),
    (ReplyKind::Grudge, "Whatever you say, %s."),
    (ReplyKind::NotUnderstand, "what?"),
    (ReplyKind::NotUnderstand, "huh?"),
    (ReplyKind::NotUnderstand, "you talkin to me %s?"),
    (ReplyKind::NotUnderstand, "not sure I understand %s?"),
    (ReplyKind::NotUnderstand, "you lost me"),
    (ReplyKind::NotUnderstand, "whatever dude"),
    (
        ReplyKind::NotUnderstand,
        "uh... no clue what yer talkin bout",
    ),
];

impl ReplyKind {
    /// The `ai_playerbot_texts.reply_type` this kind's lines carry.
    #[must_use]
    pub const fn reply_type(self) -> crate::text_mgr::ChatReplyType {
        use crate::text_mgr::ChatReplyType;
        match self {
            ReplyKind::Hello => ChatReplyType::Hello,
            ReplyKind::Grudge => ChatReplyType::Grudge,
            ReplyKind::Name => ChatReplyType::Name,
            ReplyKind::NotUnderstand => ChatReplyType::NotUnderstand,
        }
    }
}

/// The embedded enUS reply lines, the text manager's fallback ([`crate::text_mgr::TextMgr::embedded`]).
pub(crate) fn embedded_replies() -> &'static [(ReplyKind, &'static str)] {
    REPLY_TEXTS
}

/// Build the reply text for `kind` from the text manager's `reply` lines of its reply type,
/// substituting `sender_name` for `%s`. `seed` (a rolling value such as the server clock) selects
/// the variant. `None` only when no line answers the kind. upstream:
/// `PlayerbotTextMgr::GetBotText(ChatReplyType, std::string name)`.
#[must_use]
pub fn reply_line(kind: ReplyKind, sender_name: &str, seed: u64) -> Option<String> {
    let locale = crate::config::get().town_life.text_locale;
    crate::text_mgr::get().reply_text(kind.reply_type(), &[("%s", sender_name)], locale, seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_wins_even_when_named() {
        assert_eq!(classify("hello Bob", true), ReplyKind::Hello);
        assert_eq!(classify("hey there", false), ReplyKind::Hello);
        assert_eq!(classify("WAZZUP", false), ReplyKind::Hello);
    }

    #[test]
    fn named_insult_is_a_grudge_plain_name_is_acknowledge() {
        assert_eq!(classify("shut up Bob", true), ReplyKind::Grudge);
        assert_eq!(classify("you noob", true), ReplyKind::Grudge);
        assert_eq!(classify("Bob come here", true), ReplyKind::Name);
    }

    #[test]
    fn unaddressed_non_greeting_is_not_understood() {
        assert_eq!(
            classify("the weather is nice", false),
            ReplyKind::NotUnderstand
        );
        // An insult that does NOT name the bot is not a grudge (upstream `continue`s past it).
        assert_eq!(classify("noob", false), ReplyKind::NotUnderstand);
    }

    #[test]
    fn substring_keywords_do_not_false_match() {
        // "ship" contains "hi" only as a substring — word-split avoids a false greeting.
        assert_eq!(classify("the ship sailed", false), ReplyKind::NotUnderstand);
    }

    #[test]
    fn reply_line_substitutes_sender_name() {
        let line = reply_line(ReplyKind::Name, "Bob", 0).expect("name catalog non-empty");
        assert!(!line.contains("%s"));
        assert!(reply_line(ReplyKind::Hello, "Bob", 0).is_some());
        assert!(reply_line(ReplyKind::NotUnderstand, "Bob", 3).is_some());
        assert!(reply_line(ReplyKind::Grudge, "Bob", 1).is_some());
    }
}
