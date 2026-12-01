//! Combat barks — the `say` strategy (upstream `SayStrategy`).
//!
//! `SayStrategy` (`strategy/generic/SayStrategy.cpp`, registered as `"say"`) makes a bot bark a
//! line on a combat trigger. It is **off by default** for random bots — `PlayerbotAIConfig.cpp`
//! seeds `+custom::say` (the scriptable `custom` strategy), not `+say` — so the port gates it behind
//! [`StrategyFlags::SAY`](crate::bot::settings::StrategyFlags::SAY).
//!
//! Of the five trigger→`say::*` bindings the strategy registers, `tank aoe → say::taunt` points at
//! an **unregistered** trigger: `"tank aoe"` has no `TriggerContext` creator, so upstream's engine
//! skips it (`Engine.cpp`: `if (!trigger) continue;`) and the 113-line `taunt` catalog never fires.
//! The four live triggers (a line is said — or yelled, with a `/y ` prefix — with `<target>`,
//! `<randomfaction>` and `<subzone>` filled; upstream `SayAction::Execute`):
//!
//! | trigger              | qualifier (`say::`) | condition (upstream)                         |
//! |----------------------|---------------------|----------------------------------------------|
//! | `critical health`    | `critical health`   | `health% < CriticalHealth` (20)              |
//! | `low health`         | `low health`        | `CriticalHealth ≤ health% < LowHealth` (50)  |
//! | `low mana`           | `low mana`          | mana user and `mana% < LowMana` (15)         |
//! | `ranged medium aoe`  | `aoe`               | `≥ 3` attackers (`RangedMediumAoeTrigger`)   |
//!
//! Text comes from the text manager ([`crate::text_mgr`], the imported `ai_playerbot_texts`), which
//! also applies the per-category chance (`aoe` is said 75% of the time) and the `/y ` yell prefix;
//! [`BARK_TEXTS`] is the embedded enUS fallback it serves before the import has run.

/// A combat bark — the `say::<qualifier>` action bound to one [`SayStrategy`] trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SayBark {
    /// `health% < CriticalHealth` (`say::critical health`).
    CriticalHealth,
    /// `CriticalHealth ≤ health% < LowHealth` (`say::low health`).
    LowHealth,
    /// mana user below `LowMana` (`say::low mana`).
    LowMana,
    /// `≥ 3` attackers — `RangedMediumAoeTrigger` (`say::aoe`).
    Aoe,
}

impl SayBark {
    /// The `ai_playerbot_texts.name` key this bark draws its lines from.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            SayBark::CriticalHealth => "critical health",
            SayBark::LowHealth => "low health",
            SayBark::LowMana => "low mana",
            SayBark::Aoe => "aoe",
        }
    }
}

/// Embedded enUS bark catalog `(qualifier, line)` for the four live triggers, verbatim from
/// `sql/world/ai_playerbot_texts.sql`. The `taunt` qualifier is omitted — its trigger is
/// unregistered upstream, so it never fires (see the module docs).
static BARK_TEXTS: &[(&str, &str)] = &[
    // critical health
    ("critical health", "Heal me! Quick!"),
    ("critical health", "Almost dead! Heal me!"),
    ("critical health", "Help! Heal me!"),
    ("critical health", "Somebody! Heal me!"),
    ("critical health", "Heal! Heal! Heal!"),
    ("critical health", "I am dying! Heal! Aaaaarhg!"),
    ("critical health", "Heal me!"),
    (
        "critical health",
        "I will die. I will die. I will die. Heal!",
    ),
    ("critical health", "Healers, where are you? I am dying!"),
    ("critical health", "Oh the pain. Heal me quick!"),
    // low health
    ("low health", "Need heal"),
    ("low health", "Low health"),
    ("low health", "Drop a heal. Please."),
    ("low health", "Could somebody drop a heal on me?"),
    ("low health", "Hey! Better heal me now than rez later"),
    ("low health", "I am sorry. Need another heal"),
    ("low health", "Damn mobs. Heal me please"),
    ("low health", "One more hit and I am done for. Heal please"),
    ("low health", "Are there any healers?"),
    (
        "low health",
        "Why do they always punch me in the face? Need heal",
    ),
    ("low health", "Can anybody heal me a bit?"),
    // low mana
    ("low mana", "OOM"),
    ("low mana", "I am out of mana"),
    ("low mana", "Damn I wasted all my mana on this"),
    (
        "low mana",
        "You should wait until I drink or regenerate my mana",
    ),
    ("low mana", "Low mana"),
    ("low mana", "No mana. Again?"),
    ("low mana", "Low mana. Wanna drink"),
    (
        "low mana",
        "Do we have a vending machine? Out of mana again",
    ),
    ("low mana", "My mana is history"),
    ("low mana", "I'd get some drinks next time. Out of mana"),
    ("low mana", "Where is my mana?"),
    // aoe (ranged medium aoe → say::aoe)
    ("aoe", "Oh god!"),
    ("aoe", "I am scared"),
    ("aoe", "We are done for"),
    ("aoe", "This is over"),
    ("aoe", "This ends now"),
    ("aoe", "Could somebody cast blizzard or something?"),
    ("aoe", "Damn. The tank aggroed all the mobs around"),
    ("aoe", "We gonna die. We gonna die. We gonna die."),
    ("aoe", "Whoa! So many toys to play with"),
    ("aoe", "I gonna kill them all!"),
    ("aoe", "If the tank dies we are history"),
    ("aoe", "Aaaaaargh!"),
    ("aoe", "LEEEEERROOOYYYYYYYYYYYY JENNKINNNSSSSSS!!!!!!!"),
    ("aoe", "Right. What do we have in AOE?"),
    ("aoe", "This gets interesting"),
    ("aoe", "Cool. Get them in one place for a good flamestrike"),
    ("aoe", "Kill! Kill! Kill!"),
    ("aoe", "I think my pants are wet"),
    ("aoe", "We are history"),
    ("aoe", "I hope healers are ready. Leeeeroy!"),
    ("aoe", "I hope they won't come for me"),
    ("aoe", "Oh no. I can't see at this slaugther"),
];

/// The embedded enUS bark lines, the text manager's fallback ([`crate::text_mgr::TextMgr::embedded`]).
pub(crate) fn embedded_barks() -> &'static [(&'static str, &'static str)] {
    BARK_TEXTS
}

/// A bark for `qualifier` — chance-gated by `ai_playerbot_texts_chance` with `roll`, the line chosen
/// by `draw`, `placeholders` filled — or `None` (the roll failed, or no lines). Returns the text and
/// whether to yell it (a `/y ` prefix, stripped). upstream: `SayAction::Execute`'s
/// `GetBotText(qualifier, text, placeholders)` and its `text.find("/y ") == 0` yell branch.
pub(crate) fn bark_line(
    qualifier: &str,
    placeholders: &[(&str, &str)],
    roll: u64,
    draw: u64,
) -> Option<(String, bool)> {
    let locale = crate::config::get().town_life.text_locale;
    let text = crate::text_mgr::get().rolled_text(qualifier, placeholders, locale, roll, draw)?;
    Some(match text.strip_prefix("/y ") {
        Some(yelled) => (yelled.to_owned(), true),
        None => (text, false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bark_has_lines() {
        for bark in [
            SayBark::CriticalHealth,
            SayBark::LowHealth,
            SayBark::LowMana,
            SayBark::Aoe,
        ] {
            assert!(
                bark_line(bark.key(), &[], 0, 0).is_some(),
                "no catalog lines for {bark:?}"
            );
        }
    }

    #[test]
    fn unknown_qualifier_has_no_line() {
        // The dead `taunt` qualifier is intentionally not embedded.
        assert_eq!(bark_line("taunt", &[], 0, 0), None);
    }

    #[test]
    fn the_aoe_chance_row_silences_a_failed_roll() {
        // `ai_playerbot_texts_chance`: aoe = 75, so `urand(0, 100) < 75`.
        assert!(bark_line("aoe", &[], 10, 0).is_some());
        assert_eq!(bark_line("aoe", &[], 90, 0), None);
    }

    #[test]
    fn seed_selects_a_variant_deterministically() {
        let a = bark_line("critical health", &[], 0, 0);
        let b = bark_line("critical health", &[], 0, 1);
        assert!(a.is_some() && b.is_some());
        assert_ne!(a, b);
    }
}
