//! The per-character record, and the keys it lives under.
//!
//! Pure: no host imports, so it unit-tests on the host target.
//!
//! # Why there is a sentinel key
//!
//! `Persisted::get` **swallows a deserialization failure and returns `None`** — that is its
//! documented behaviour, so a broken value looks exactly like a value that was never written. If
//! "never written" meant "unassigned", one bad byte would re-offer the irrevocable choice to a
//! level-50 character.
//!
//! So the authoritative "this character has chosen" bit is a separate key holding a bare `u8`, which
//! cannot fail to parse, and the record is designed to be **deserialization-total** on top of that:
//! every field `#[serde(default)]`, and [`Aura`] a string-tagged enum with `#[serde(other)]`, so a
//! record written by a newer plugin version always loads in an older one.
//!
//! When the sentinel says "claimed" and the record still will not load, [`resolve`] **fails closed**:
//! settled, carrying an Aura this build does not act on, and never re-offered. It never hands out a
//! fresh choice, because that would be a free re-roll — choose, corrupt the value, choose again.

use serde::{Deserialize, Serialize};

/// An Aura a character can carry.
///
/// There is **no `Normal`**. Normal is the absence of an Aura, not one of them: a character with no Aura
/// is played exactly as if this plugin were not installed, and the plugin does nothing for it. That is
/// why the record holds an `Option<Aura>` rather than an enum with a do-nothing arm — "no Aura" is
/// unrepresentable as an Aura, so no code path can accidentally treat it as one.
///
/// Serialized as a **string**, deliberately: the tokens are stable names, so adding an Aura later cannot
/// renumber the existing ones. It is also what makes [`Unknown`](Self::Unknown) work as the landing spot
/// for a token this build has never heard of — including `hardcore` and `selffound`, which earlier
/// versions of this plugin wrote and this one no longer offers.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Aura {
    /// Boosted rewards.
    Boosted,
    /// A token this build does not know — a newer plugin version's Aura, or a retired one. The
    /// character is settled and is played at the realm's own rates: it chose *something*, so it is never
    /// handed a fresh choice, and this build will not guess at what that something did.
    #[serde(other)]
    Unknown,
}

impl Aura {
    /// The token a GM types, or `None` for a name that is not an Aura.
    ///
    /// `normal` is deliberately absent: there is nothing to set a character *to*. Clearing an Aura is
    /// `.ruleset unclaim`, which is a different act with a different name. `unknown` is absent for the
    /// same reason — it is where unreadable tokens land, not something to put a character on.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "boosted" | "xp" => Some(Self::Boosted),
            _ => None,
        }
    }

    /// The player-facing name.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Boosted => "XP Boost",
            Self::Unknown => "Unknown",
        }
    }

    /// The token used on the addon wire and in `.ruleset` output.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Boosted => "boosted",
            Self::Unknown => "unknown",
        }
    }
}

/// The label and wire token for an optional Aura — `None` being the ordinary, unmodified character.
#[must_use]
pub fn aura_label(aura: Option<Aura>) -> &'static str {
    aura.map_or("no Aura", Aura::label)
}

/// The wire token for an optional Aura.
#[must_use]
pub fn aura_token(aura: Option<Aura>) -> &'static str {
    aura.map_or("none", Aura::token)
}

/// One character's settled choice: the Aura it carries (if any), and what the boost has handed it.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
pub struct CharacterRuleset {
    /// The Aura, or `None` for an ordinary character — one that took no Aura, or was locked into having
    /// none by earning something before choosing. The plugin does nothing at all for `None`.
    #[serde(default)]
    pub aura: Option<Aura>,
    /// Unix seconds the choice was recorded; `0` = never.
    #[serde(default)]
    pub chosen_at: u64,
    /// Whether a GM set it rather than the player choosing.
    #[serde(default)]
    pub chosen_by_gm: bool,
    /// Whether this character took the Boost-to-max track.
    ///
    /// The boost's follow-ups — pre-raid BiS sets and the capital/trainer teleports — belong to the boost
    /// and to nothing else. Not to "any character at max level": someone who levelled there on their own
    /// did not ask to be handed gear, and offering it to them would make every track the boost track in
    /// the end.
    #[serde(default)]
    pub boosted: bool,
    /// Whether a GM handed this character the boost's follow-ups without it having taken the Boost
    /// track — a max-level character a GM opened `.boost` on.
    ///
    /// Persisted rather than inferred, because the click that redeems a BiS set arrives as an ordinary
    /// gossip select from the *character*, not from the GM: there is nothing in it a re-check could
    /// trust. A stored grant is also the honest record of what happened, and it is auditable.
    #[serde(default)]
    pub services_by_gm: bool,
    /// How many times a GM has overridden this record. An audit trail that survives a later change.
    #[serde(default)]
    pub overrides: u32,
}

/// What `load` found for a character.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Loaded {
    /// No choice has been made. The only state that may be offered the menu.
    Unclaimed,
    /// A choice was made, and this is it.
    Claimed(CharacterRuleset),
}

/// The KV key holding a character's record.
#[must_use]
pub fn record_key(guid: u64) -> String {
    format!("char:{guid}")
}

/// The KV key holding a character's "has chosen" sentinel.
#[must_use]
pub fn claimed_key(guid: u64) -> String {
    format!("char:{guid}:claimed")
}

/// The record to fall back on when the sentinel says a character has chosen but the record itself
/// cannot be read.
///
/// Fails **closed**: settled, carrying an Aura this build does not act on, and never re-offered. A
/// corrupt record must not become a free re-roll — choose, corrupt the value, choose again — and it must
/// not silently become the *best* Aura either, which is what defaulting to `None` would eventually be
/// used for.
#[must_use]
pub fn fail_closed() -> CharacterRuleset {
    CharacterRuleset {
        aura: Some(Aura::Unknown),
        ..CharacterRuleset::default()
    }
}

/// Resolves `(sentinel present, record)` into a [`Loaded`].
///
/// The impure half — reading the two keys — lives in `lib.rs`; this is the decision, so it is
/// testable.
#[must_use]
pub fn resolve(claimed: bool, record: Option<CharacterRuleset>) -> Loaded {
    match (claimed, record) {
        (false, _) => Loaded::Unclaimed,
        (true, Some(record)) => Loaded::Claimed(record),
        // Claimed but unreadable: see `fail_closed`.
        (true, None) => Loaded::Claimed(fail_closed()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An older build reading a record a newer build wrote must not fail — it takes the defaults for
    /// fields it does not know. This is the evolution rule the whole design leans on.
    #[test]
    fn an_added_field_defaults_when_reading_an_older_record() {
        // Arrange: a record as an older version wrote it — an Aura and nothing else.
        let old = r#"{"aura":"boosted"}"#;

        // Act
        let record: CharacterRuleset =
            serde_json::from_str(old).expect("an old record still loads");

        // Assert
        assert_eq!(record.aura, Some(Aura::Boosted));
        assert!(
            !record.boosted,
            "a field the old writer omitted takes its default"
        );
        assert_eq!(record.overrides, 0);
    }

    /// A field this build has **retired** is ignored rather than refused. Records written while the
    /// permadeath Auras existed carry a `dead` flag and a `death` object, and they must still load: a
    /// character whose record stopped parsing would be re-offered the choice, which is the one thing the
    /// sentinel exists to prevent.
    #[test]
    fn a_retired_field_is_ignored_rather_than_refused() {
        let with_retired_fields = r#"{
            "aura":"boosted","dead":true,
            "death":{"at":1700000500,"level":24,"zone":"Duskwood","cause":"creature","killer":"Mor'Ladim"}
        }"#;

        let record: CharacterRuleset =
            serde_json::from_str(with_retired_fields).expect("an old record still loads");

        assert_eq!(record.aura, Some(Aura::Boosted));
        assert!(!record.boosted);
    }

    /// A retired **Aura** reads as `Unknown`, so a character who took Hardcore before it was withdrawn
    /// stays settled and playable at the realm's own rates instead of being handed a fresh choice.
    #[test]
    fn a_retired_aura_reads_as_unknown_and_stays_settled() {
        for token in ["hardcore", "selffound"] {
            let json = format!(r#"{{"aura":"{token}","dead":true}}"#);
            let record: CharacterRuleset = serde_json::from_str(&json).expect("still loads");
            assert_eq!(record.aura, Some(Aura::Unknown), "{token}");
        }
    }

    /// A settled character with no Aura round-trips as such — the case that *is* an ordinary character.
    /// It must not read back as some do-nothing Aura, because there is no such thing.
    #[test]
    fn a_character_with_no_aura_round_trips_as_none() {
        let record: CharacterRuleset = serde_json::from_str(r#"{"aura":null}"#).expect("loads");
        assert_eq!(record.aura, None);
        // And a record that never mentioned an Aura at all reads the same way.
        let bare: CharacterRuleset = serde_json::from_str("{}").expect("loads");
        assert_eq!(bare.aura, None);
    }

    /// An Aura token this build does not know reads as `Unknown` rather than erroring, so a character on
    /// some future Aura keeps a loadable record instead of being treated as corrupt.
    #[test]
    fn an_unknown_aura_token_reads_as_unknown_not_an_error() {
        let record: CharacterRuleset =
            serde_json::from_str(r#"{"aura":"ironman","overrides":3}"#).expect("still loads");
        assert_eq!(record.aura, Some(Aura::Unknown));
        assert_eq!(
            record.overrides, 3,
            "and the rest of the record is honoured"
        );
    }

    /// The full record round-trips.
    #[test]
    fn a_record_round_trips() {
        // Arrange
        let original = CharacterRuleset {
            aura: Some(Aura::Boosted),
            chosen_at: 1_700_000_000,
            chosen_by_gm: true,
            boosted: true,
            services_by_gm: true,
            overrides: 2,
        };

        // Act
        let json = serde_json::to_string(&original).expect("serialize");
        let restored: CharacterRuleset = serde_json::from_str(&json).expect("deserialize");

        // Assert
        assert_eq!(restored, original);
    }

    /// No sentinel means unclaimed, whatever the record says — the sentinel is the authority on whether
    /// a choice was ever made.
    #[test]
    fn without_the_sentinel_a_character_is_unclaimed() {
        assert_eq!(resolve(false, None), Loaded::Unclaimed);
        assert_eq!(
            resolve(
                false,
                Some(CharacterRuleset {
                    aura: Some(Aura::Boosted),
                    ..CharacterRuleset::default()
                })
            ),
            Loaded::Unclaimed,
            "a record with no sentinel is not a claim",
        );
    }

    /// Sentinel present but the record unreadable: settled, on an Aura this build does not act on, and
    /// NOT re-offered. The thing this must never do is hand out a fresh choice.
    #[test]
    fn a_claimed_character_with_an_unreadable_record_fails_closed() {
        // Act
        let loaded = resolve(true, None);

        // Assert
        let Loaded::Claimed(record) = loaded else {
            panic!("a claimed character is never re-offered the choice");
        };
        assert_eq!(record.aura, Some(Aura::Unknown));
        assert!(!record.boosted, "and it is handed nothing");
    }

    /// Every token a GM can type maps to an Aura — and `normal` does not, because there is no such Aura
    /// to set a character to. Clearing one is `unclaim`, a different act with a different name.
    #[test]
    fn gm_tokens_cover_the_real_auras_only() {
        assert_eq!(Aura::parse("boosted"), Some(Aura::Boosted));
        assert_eq!(Aura::parse("xp"), Some(Aura::Boosted));
        assert_eq!(
            Aura::parse("normal"),
            None,
            "Normal is the absence of an Aura, not one you can be set to",
        );
        assert_eq!(
            Aura::parse("unknown"),
            None,
            "`unknown` is where retired tokens land, not somewhere to put a character",
        );
        assert_eq!(
            Aura::parse("hardcore"),
            None,
            "a withdrawn Aura is not settable — the tracks are gone, not hidden",
        );
        assert_eq!(Aura::parse("selffound"), None);
        assert_eq!(Aura::parse(""), None);
    }

    /// An absent Aura reads as an ordinary character everywhere it is shown.
    #[test]
    fn an_absent_aura_labels_as_an_ordinary_character() {
        assert_eq!(aura_label(None), "no Aura");
        assert_eq!(aura_token(None), "none");
        assert_eq!(aura_label(Some(Aura::Boosted)), "XP Boost");
        assert_eq!(aura_token(Some(Aura::Boosted)), "boosted");
    }

    /// A token round-trips back through `parse`, so the addon wire and the GM verb agree.
    #[test]
    fn every_real_aura_token_parses_back() {
        assert_eq!(Aura::parse(Aura::Boosted.token()), Some(Aura::Boosted));
    }
}
