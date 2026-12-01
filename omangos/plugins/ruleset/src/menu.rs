//! The two-step choice menu: sender/action codes and the text each option carries.
//!
//! Two steps on purpose. The choice is irrevocable, so a single misclick must not decide a character's
//! whole life; the confirm page spells out exactly what is being agreed to.

use crate::record::Aura;

/// `sender` for "a track was highlighted" — opens its confirm page.
pub const SENDER_PICK: u32 = 1;
/// `sender` for "yes, this one" — writes the record.
pub const SENDER_CONFIRM: u32 = 2;
/// `sender` for the `[Back]` option, matching the boost plugin's convention.
pub const SENDER_BACK: u32 = 0;
/// `sender` for a post-choice service row (BiS set, teleport).
pub const SENDER_SERVICE: u32 = 3;
/// `sender` for "the Nth BiS set", whose `action` is the 1-based set index.
pub const SENDER_BIS: u32 = 4;
/// `action` for the `[Back]` option.
pub const ACTION_BACK: u32 = 999;

/// Who opened the menu, which decides **one** thing: whether an existing choice blocks it.
///
/// It deliberately does *not* decide what the menu contains — [`Stage`] does, from the character's own
/// state. The two menus were built from different track lists once, and the result was a GM opening
/// `.boost` on a levelled character and being offered less than the character could actually take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    /// The character asking for itself, on login or from the NPC. An Aura already taken is final, so a
    /// settled character is turned away.
    Choice,
    /// A GM opening it for a character (`.boost`). An override by definition: a settled character is
    /// *not* turned away, which is the entire point of the verb.
    GmGrant,
}

/// How far along a character is, which is what decides the rows.
///
/// The choice menu and the GM grant show the same thing for the same character; only the state moves.
/// Read from the character rather than from the caller, so there is one answer to "what can this
/// character take" instead of two that can disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Level 1 with nothing earned: every track is still honestly available, declining included.
    Fresh,
    /// Underway — levels behind them. A pace or a boost still means something; declining does not,
    /// because an unchosen character is *already* playing normally.
    Underway,
    /// At the realm's ceiling. Nothing left to re-pace and nothing left to boost, so the only thing
    /// still worth offering is the kit.
    MaxLevel,
}

impl Stage {
    /// The stage a character at `level` with `xp` earned toward the next level is in.
    ///
    /// `xp` alone is not enough to recognise a fresh character: it counts *toward the next level* and
    /// resets on every level-up, so a level-40 character that just levelled reads as `0`. The level is
    /// what distinguishes "has earned nothing" from "has earned exactly a level's worth".
    #[must_use]
    pub const fn of(level: u32, xp: u32, max_level: u32) -> Self {
        if level >= max_level {
            Self::MaxLevel
        } else if level <= 1 && xp <= 1 {
            Self::Fresh
        } else {
            Self::Underway
        }
    }
}

/// One row on the menu.
///
/// Note what is *not* here: there is no `Normal` track. Playing normally is [`Track::Decline`] — the
/// plugin records that the character is settled and then does nothing at all for it, forever. It is the
/// absence of an Aura, not one of them, and the type says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Track {
    /// Take an Aura and play from level 1.
    Aura(Aura),
    /// Jump to max level with the full kit. Not an Aura: it is something that happens to a character
    /// once, and afterwards the character has no Aura at all.
    Boost,
    /// Take nothing. The realm's own rates, no restrictions, no further involvement from this plugin.
    Decline,
}

impl Track {
    /// Every track, in menu order: decline first (it is the ordinary answer), then the pace, then the
    /// boost.
    pub const ALL: [Self; 3] = [Self::Decline, Self::Aura(Aura::Boosted), Self::Boost];

    /// The Aura this track settles the character with — `None` for the two that leave it ordinary.
    #[must_use]
    pub const fn aura(self) -> Option<Aura> {
        match self {
            Self::Aura(aura) => Some(aura),
            // A boosted character has no Aura: the boost changed where it started, not how it is played.
            Self::Boost | Self::Decline => None,
        }
    }

    /// Whether this track may appear for a character at `stage`.
    ///
    /// * **Fresh** — everything. This is the login menu, and it is also what `.boost` shows on a fresh
    ///   character: nothing about the character rules anything out yet.
    /// * **Underway** — the pace and the boost. Declining is not a decision left to make: an unchosen
    ///   character is *already* playing normally, and its first earn settles it that way regardless.
    /// * **MaxLevel** — nothing. There is no pace left to change and no level left to skip; the caller
    ///   offers the boost's services instead.
    #[must_use]
    pub const fn offered_at(self, stage: Stage) -> bool {
        match stage {
            Stage::Fresh => !matches!(self, Self::Aura(Aura::Unknown)),
            Stage::Underway => matches!(self, Self::Aura(Aura::Boosted) | Self::Boost),
            Stage::MaxLevel => false,
        }
    }

    /// The `action` code for this track. Stable, and distinct across every track — a collision would let
    /// a click on one row land on another, which in an irreversible menu is the worst bug available.
    #[must_use]
    pub const fn action(self) -> u32 {
        match self {
            Self::Decline => 1,
            Self::Aura(Aura::Boosted) => 2,
            // Never offered (see `ALL`), but an arm is needed and must not alias a real one.
            Self::Aura(Aura::Unknown) => 0,
            Self::Boost => 900,
        }
    }

    /// The track an `action` code refers to, or `None` for a code outside the menu.
    #[must_use]
    pub fn from_action(action: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|track| track.action() == action)
    }

    /// The settings key gating this track.
    ///
    /// [`Track::Decline`] has none: an operator cannot switch off "play the game normally".
    #[must_use]
    pub const fn offer_key(self) -> Option<&'static str> {
        match self {
            Self::Decline | Self::Aura(Aura::Unknown) => None,
            Self::Aura(Aura::Boosted) => Some(OFFER_XP_BOOST),
            Self::Boost => Some(OFFER_BOOST),
        }
    }

    /// The one-line summary for this track's menu row.
    #[must_use]
    pub const fn summary(self) -> &'static str {
        match self {
            Self::Decline => "Play normally - this realm's own rates, nothing added.",
            Self::Aura(Aura::Boosted) => "XP Boost - everything you earn comes in faster.",
            Self::Aura(Aura::Unknown) => "",
            Self::Boost => "Boost - jump straight to max level, geared and ready.",
        }
    }

    /// The consequences page, shown before the choice is written.
    #[must_use]
    pub const fn consequences(self) -> &'static str {
        match self {
            Self::Decline => {
                "You will play at this realm's own rates, exactly as if this plugin were not \
                 installed. This choice is permanent for this character."
            }
            Self::Aura(Aura::Boosted) => {
                "Experience, quest gold, looted coin, profession and weapon skill-ups and reputation \
                 are all multiplied by this realm's XP Boost rate. This choice is permanent for this \
                 character."
            }
            Self::Aura(Aura::Unknown) => "",
            Self::Boost => {
                "You will be raised to max level with gear, skills, reputations and a mount, and can \
                 then ask for pre-raid sets and teleports. You will carry no Aura. This choice is \
                 permanent for this character."
            }
        }
    }
}

/// The settings key gating the XP Boost Aura.
pub const OFFER_XP_BOOST: &str = "offer.xp_boost";

/// The settings key gating the boost — the whole feature, as one switch.
///
/// Deliberately **one** setting rather than one per piece. The boost is a single thing an operator either
/// offers or does not: instant max level, the gear, the skills, the reputations, the mount, the follow-up
/// BiS sets and teleports. Splitting it would invite configurations nobody wants — a boost that grants
/// max level but no skills — and every one of those would be a support question.
pub const OFFER_BOOST: &str = "offer.boost";

/// The settings key for the XP Boost Aura's rate.
pub const XP_BOOST_RATE: &str = "xp_boost.rate";

#[cfg(test)]
mod tests {
    use super::*;

    /// Every track round-trips through its action code, and no two share one. A collision would let a
    /// click on one row land on another, which in an irreversible menu is the worst bug available.
    #[test]
    fn every_track_round_trips_and_no_two_share_an_action() {
        let mut actions = Vec::new();
        for track in Track::ALL {
            assert_eq!(
                Track::from_action(track.action()),
                Some(track),
                "{track:?} at action {}",
                track.action(),
            );
            actions.push(track.action());
        }
        actions.sort_unstable();
        let before = actions.len();
        actions.dedup();
        assert_eq!(actions.len(), before, "duplicate action codes: {actions:?}");
        assert!(
            !actions.contains(&ACTION_BACK),
            "a track must not share the [Back] code",
        );
    }

    /// Neither the boost nor declining carries an Aura: both leave the character ordinary, which is what
    /// makes "no Aura" the plugin doing nothing rather than a special case to remember.
    #[test]
    fn only_the_aura_tracks_carry_an_aura() {
        assert_eq!(Track::Decline.aura(), None);
        assert_eq!(Track::Boost.aura(), None);
        assert_eq!(Track::Aura(Aura::Boosted).aura(), Some(Aura::Boosted));
    }

    /// Declining is a fresh-character row only. Once a character has been played there is nothing to
    /// decline: it is already playing normally, and its next earn settles it that way.
    #[test]
    fn declining_is_only_offered_before_anything_has_been_earned() {
        assert!(Track::Decline.offered_at(Stage::Fresh));
        assert!(!Track::Decline.offered_at(Stage::Underway));
        assert!(!Track::Decline.offered_at(Stage::MaxLevel));
    }

    /// The pace and the boost survive into `Underway`: they change what happens next rather than
    /// re-describing what already happened, so a levelled character can still take either. This is the
    /// pair a GM's `.boost` on a level-40 character must show.
    #[test]
    fn the_pace_and_the_boost_are_still_offered_to_a_levelled_character() {
        for track in [Track::Aura(Aura::Boosted), Track::Boost] {
            assert!(track.offered_at(Stage::Fresh), "{track:?} on a fresh one");
            assert!(track.offered_at(Stage::Underway), "{track:?} once levelled");
        }
    }

    /// A fresh character is offered every real track — this is the login menu, and it is what `.boost`
    /// shows on a fresh character too. `Unknown` is not a real track and must never render a row.
    #[test]
    fn a_fresh_character_is_offered_every_real_track() {
        let offered: Vec<Track> = Track::ALL
            .into_iter()
            .filter(|track| track.offered_at(Stage::Fresh))
            .collect();
        assert_eq!(offered, Track::ALL.to_vec());
        assert!(!Track::Aura(Aura::Unknown).offered_at(Stage::Fresh));
    }

    /// At the ceiling there is nothing left to choose: no pace to change, no level to skip. The caller
    /// offers the boost's services instead of an empty menu.
    #[test]
    fn nothing_is_offered_at_max_level() {
        for track in Track::ALL {
            assert!(!track.offered_at(Stage::MaxLevel), "{track:?} at max level");
        }
    }

    /// The stage a character is in, including the case `xp` alone gets wrong: experience counts toward
    /// the next level and resets on every level-up, so a levelled character reads as `0` earned.
    #[test]
    fn the_stage_reads_the_level_and_not_only_the_experience() {
        const MAX: u32 = 60;
        assert_eq!(Stage::of(1, 0, MAX), Stage::Fresh);
        assert_eq!(Stage::of(1, 1, MAX), Stage::Fresh);
        assert_eq!(
            Stage::of(1, 2, MAX),
            Stage::Underway,
            "a single point earned already settles it",
        );
        assert_eq!(
            Stage::of(40, 0, MAX),
            Stage::Underway,
            "just levelled, so no experience toward the next one — not a fresh character",
        );
        assert_eq!(Stage::of(MAX, 0, MAX), Stage::MaxLevel);
        assert_eq!(
            Stage::of(MAX + 1, 0, MAX),
            Stage::MaxLevel,
            "a character above the ceiling is still at it",
        );
    }

    /// Every offered track has both texts, so no row can render blank.
    #[test]
    fn every_offered_track_has_text() {
        for track in Track::ALL {
            assert!(!track.summary().is_empty(), "{track:?}");
            assert!(!track.consequences().is_empty(), "{track:?}");
        }
    }

    /// Every gated track has its own settings key, so one toggle cannot silently gate two — and playing
    /// normally has none, because an operator cannot switch that off.
    #[test]
    fn gated_tracks_have_distinct_keys_and_declining_has_none() {
        assert_eq!(Track::Decline.offer_key(), None);
        let mut keys: Vec<&str> = Track::ALL
            .into_iter()
            .filter_map(Track::offer_key)
            .collect();
        assert_eq!(keys.len(), 2, "the Aura and the boost are gated");
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), before, "duplicate offer keys: {keys:?}");
    }

    /// The confirm page says the choice cannot be taken back. Every track is permanent, and a player
    /// agreeing to one must have been told so plainly on the page that asks.
    #[test]
    fn every_confirm_page_says_the_choice_is_permanent() {
        for track in Track::ALL {
            assert!(
                track.consequences().contains("permanent"),
                "{track:?}: {}",
                track.consequences(),
            );
        }
    }
}
