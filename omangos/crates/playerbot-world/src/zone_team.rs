//! Which side's land a place is, for placing and routing bots: a Horde bot is never put down, and
//! never sent, where the land is the Alliance's, and the reverse.
//!
//! ## The side of a place is `AreaTable`'s
//!
//! [`ZoneTeam`] is read from `AreaTable.dbc`'s `FactionGroupMask` (upstream `AreaTableEntry::team`,
//! `AREATEAM_ALLY` = 2 / `AREATEAM_HORDE` = 4, anything else contested). In 1.12 the team sits on
//! the ZONE row and every sub-area of it carries 0, so a place's side is its zone's
//! ([`ZoneTeam::of`]): Westfall, Elwynn, Dun Morogh, Loch Modan, Teldrassil and Darkshore are the
//! Alliance's; Durotar, Mulgore, Tirisfal, Silverpine and the Barrens the Horde's; Duskwood,
//! Redridge, Stranglethorn, Ashenvale, Hillsbrad and the rest are contested. The host resolves a
//! world position to that zone through the terrain area grid (`playerbot_host::area_team`); this
//! module is the pure rule over the answer.
//!
//! This replaces a hand-written table of coordinate boxes that covered only the racial starting
//! zones and capitals and called everything else contested — so a Horde bot passed in Westfall,
//! and a Horde human there was surrounded by Horde bots.
//!
//! ## Strict, at every level
//!
//! Upstream's `RandomPlayerbotMgr::RandomTeleport` lets a bot of level 21+ into the other side's
//! non-capital zones. Here a bot never stands in, nor is routed into, the other side's land at any
//! level (design D21/D22): the other side's zones are where its inhabitants live, and a
//! level-30 Horde bot grinding in Westfall is the immersion break this exists to stop. Contested
//! land stays open to both.
//!
//! ## The race half
//!
//! [`is_implausible_for_race`] is the other, independent half: a young bot never stands in ANOTHER
//! RACE'S starting zone even of its own side (a level-6 undead in Mulgore). It still keys on the
//! coordinate boxes below, which now exist for that rule alone.
//!
//! The `team` convention matches [`RandomMgrWorld::bot_team`](crate::RandomMgrWorld::bot_team)
//! and `Player::GetTeam`: `0 = Alliance`, `1 = Horde`.

/// `AreaTable.FactionGroupMask` of an Alliance zone. upstream: `AREATEAM_ALLY`.
pub const AREATEAM_ALLY: u32 = 2;
/// `AreaTable.FactionGroupMask` of a Horde zone. upstream: `AREATEAM_HORDE`.
pub const AREATEAM_HORDE: u32 = 4;

/// Whose land a place is.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum ZoneTeam {
    /// An Alliance zone (`AREATEAM_ALLY`).
    Alliance,
    /// A Horde zone (`AREATEAM_HORDE`).
    Horde,
    /// Contested land, or a place whose area is unknown: open to both.
    #[default]
    Contested,
}

impl ZoneTeam {
    /// One `AreaTable.FactionGroupMask` value.
    #[must_use]
    pub const fn from_area_team(raw: u32) -> Self {
        match raw {
            AREATEAM_ALLY => Self::Alliance,
            AREATEAM_HORDE => Self::Horde,
            _ => Self::Contested,
        }
    }

    /// The side of a place from its zone's `FactionGroupMask` and its own area's: the zone's when it
    /// has one (1.12 keeps the team on the zone row; sub-areas carry 0), else the area's own (an
    /// area that is a zone of its own). upstream: `RandomPlayerbotMgr::RandomTeleport`'s starter-zone
    /// filter, which reads `zone->team` and then `area->team`.
    #[must_use]
    pub const fn of(zone_team: u32, area_team: u32) -> Self {
        match Self::from_area_team(zone_team) {
            Self::Contested => Self::from_area_team(area_team),
            side => side,
        }
    }

    /// The side whose land this is (`0` Alliance, `1` Horde), `None` for contested land.
    #[must_use]
    pub const fn owner(self) -> Option<u32> {
        match self {
            Self::Alliance => Some(TEAM_ALLIANCE),
            Self::Horde => Some(TEAM_HORDE),
            Self::Contested => None,
        }
    }

    /// Whether a bot of `team` (`0` Alliance, `1` Horde) may NOT stand here: the land is the other
    /// side's.
    #[must_use]
    pub const fn forbids(self, team: u32) -> bool {
        match self.owner() {
            Some(owner) => owner != team,
            None => false,
        }
    }
}

/// `0 = Alliance`, `1 = Horde` (the `Player::GetTeam` / `bot_team` convention).
pub const TEAM_ALLIANCE: u32 = 0;
/// `0 = Alliance`, `1 = Horde` (the `Player::GetTeam` / `bot_team` convention).
pub const TEAM_HORDE: u32 = 1;

/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_HUMAN: u8 = 1;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_ORC: u8 = 2;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_DWARF: u8 = 3;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_NIGHT_ELF: u8 = 4;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_UNDEAD: u8 = 5;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_TAUREN: u8 = 6;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_GNOME: u8 = 7;
/// `ChrRaces` ids, as persisted on `vanilla.character.race`.
pub const RACE_TROLL: u8 = 8;

/// Level at and below which a bot is treated as still "at home": too young to have plausibly
/// travelled into a DIFFERENT race's starting zone.
///
/// Vanilla starting zones run roughly levels 1-10 and a character moves on to its second zone around
/// 10-12; reaching another race's start means crossing a continent by boat or zeppelin, which a bot
/// this young has no business having done. Above this level only the side of the land ([`ZoneTeam`]) applies —
/// a level-30 undead in Mulgore is odd but reachable, and bots roaming friendly territory is wanted.
pub const RACE_HOME_MAX_LEVEL: u32 = 12;

/// One racial starting zone (with its capital): an axis-aligned box in world coordinates on a single
/// continent map.
struct ExclusiveZone {
    map_id: u32,
    /// Inclusive world-X bounds `[min, max]`.
    x: (f32, f32),
    /// Inclusive world-Y bounds `[min, max]`.
    y: (f32, f32),
    /// The races that actually START here. Every box in [`EXCLUSIVE_ZONES`] is one racial starting
    /// zone plus its capital, so this is what makes the table race-aware as well as faction-aware —
    /// see [`is_implausible_for_race`].
    races: &'static [u8],
}

impl ExclusiveZone {
    fn contains(&self, map_id: u32, x: f32, y: f32) -> bool {
        map_id == self.map_id && x >= self.x.0 && x <= self.x.1 && y >= self.y.0 && y <= self.y.1
    }
}

/// The starting-zone + capital boxes, anchored on the racial start coordinates
/// from `playercreateinfo` and each zone's home city. Map `0` is Eastern
/// Kingdoms, map `1` is Kalimdor.
///
/// Boxes intentionally err on the generous side so the whole newbie zone and
/// its capital are covered. They serve the race rule ([`is_implausible_for_race`]) only; whose land a
/// place is comes from `AreaTable` ([`ZoneTeam`]).
const EXCLUSIVE_ZONES: &[ExclusiveZone] = &[
    // ── Alliance ────────────────────────────────────────────────────────────
    // Elwynn Forest + Stormwind City (human start; anchor -8950,-132).
    ExclusiveZone {
        map_id: 0,
        x: (-9900.0, -8100.0),
        y: (-1450.0, 1700.0),
        races: &[RACE_HUMAN],
    },
    // Dun Morogh + Ironforge (dwarf/gnome start; anchor -6240,331).
    ExclusiveZone {
        map_id: 0,
        x: (-6900.0, -4500.0),
        y: (-1200.0, 1200.0),
        races: &[RACE_DWARF, RACE_GNOME],
    },
    // Teldrassil + Darnassus (night-elf start; anchor 10311,831).
    ExclusiveZone {
        map_id: 1,
        x: (6600.0, 11000.0),
        y: (400.0, 4500.0),
        races: &[RACE_NIGHT_ELF],
    },
    // ── Horde ───────────────────────────────────────────────────────────────
    // Tirisfal Glades + Undercity (undead start; anchor 1676,1677).
    ExclusiveZone {
        map_id: 0,
        x: (100.0, 2900.0),
        y: (-1100.0, 3100.0),
        races: &[RACE_UNDEAD],
    },
    // Durotar + Orgrimmar (orc/troll start; anchor -619,-4252).
    ExclusiveZone {
        map_id: 1,
        x: (-1700.0, 2100.0),
        y: (-5600.0, -3700.0),
        races: &[RACE_ORC, RACE_TROLL],
    },
    // Mulgore + Thunder Bluff (tauren start; anchor -2918,-258).
    ExclusiveZone {
        map_id: 1,
        x: (-4100.0, -1000.0),
        y: (-2300.0, 1100.0),
        races: &[RACE_TAUREN],
    },
];

/// Whether dropping a level-`level` bot of `race` at `(map, x, y)` is implausible: true when the
/// position sits inside a racial starting zone that is NOT this race's own, and the bot is young
/// enough ([`RACE_HOME_MAX_LEVEL`]) that it could not credibly have travelled there.
///
/// This is the RACE half of placement gating; [`ZoneTeam::forbids`] is the FACTION half, and the
/// two are independent. Faction alone is not enough: Mulgore is Horde territory, so a level-6
/// UNDEAD bot passes the faction check cleanly and was being relocated into the tauren starting zone
/// — which is what this predicate exists to stop. Same-race starts stay allowed, contested and
/// leveling zones stay open at every level.
#[must_use]
pub fn is_implausible_for_race(race: u8, level: u32, map_id: u32, x: f32, y: f32) -> bool {
    if level > RACE_HOME_MAX_LEVEL {
        return false;
    }
    EXCLUSIVE_ZONES
        .iter()
        .any(|zone| zone.contains(map_id, x, y) && !zone.races.contains(&race))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Racial start coordinates from `vanilla.playercreateinfo`.
    const ELWYNN_START: (u32, f32, f32) = (0, -8950.0, -132.0);
    const DUN_MOROGH_START: (u32, f32, f32) = (0, -6240.0, 331.0);
    const TELDRASSIL_START: (u32, f32, f32) = (1, 10311.0, 831.0);
    const TIRISFAL_START: (u32, f32, f32) = (0, 1676.0, 1677.0);
    const DUROTAR_START: (u32, f32, f32) = (1, -619.0, -4252.0);
    const MULGORE_START: (u32, f32, f32) = (1, -2918.0, -258.0);

    /// `AreaTable` names whose land a zone is with `FactionGroupMask` 2 / 4; anything else is
    /// contested.
    #[test]
    fn the_area_team_column_names_the_side() {
        assert_eq!(ZoneTeam::from_area_team(AREATEAM_ALLY), ZoneTeam::Alliance);
        assert_eq!(ZoneTeam::from_area_team(AREATEAM_HORDE), ZoneTeam::Horde);
        assert_eq!(ZoneTeam::from_area_team(0), ZoneTeam::Contested);
        assert_eq!(ZoneTeam::from_area_team(6), ZoneTeam::Contested);
    }

    /// 1.12 keeps the team on the zone row; a sub-area (Sentinel Hill in Westfall) carries 0 and
    /// takes its zone's side. A zone with no team falls back to the area's own row.
    #[test]
    fn a_sub_area_takes_its_zones_side() {
        assert_eq!(ZoneTeam::of(AREATEAM_ALLY, 0), ZoneTeam::Alliance);
        assert_eq!(ZoneTeam::of(AREATEAM_HORDE, 0), ZoneTeam::Horde);
        assert_eq!(ZoneTeam::of(0, AREATEAM_HORDE), ZoneTeam::Horde);
        assert_eq!(ZoneTeam::of(0, 0), ZoneTeam::Contested);
    }

    /// Each side is kept out of the other's land and only the other's; contested land is open.
    #[test]
    fn the_other_sides_land_is_forbidden_and_only_that() {
        assert!(ZoneTeam::Alliance.forbids(TEAM_HORDE));
        assert!(!ZoneTeam::Alliance.forbids(TEAM_ALLIANCE));
        assert!(ZoneTeam::Horde.forbids(TEAM_ALLIANCE));
        assert!(!ZoneTeam::Horde.forbids(TEAM_HORDE));
        assert!(!ZoneTeam::Contested.forbids(TEAM_ALLIANCE));
        assert!(!ZoneTeam::Contested.forbids(TEAM_HORDE));
        assert_eq!(ZoneTeam::Alliance.owner(), Some(TEAM_ALLIANCE));
        assert_eq!(ZoneTeam::Horde.owner(), Some(TEAM_HORDE));
        assert_eq!(ZoneTeam::Contested.owner(), None);
    }

    /// The faction gate alone permits a level-6 UNDEAD to stand in Mulgore: both are Horde, so
    /// [`ZoneTeam::forbids`] says nothing. The race gate is what refuses it.
    #[test]
    fn a_young_bot_may_not_be_placed_in_another_races_starting_zone() {
        let (map, x, y) = MULGORE_START;

        // The faction check is genuinely silent here — this is why the race check has to exist.
        assert!(
            !ZoneTeam::Horde.forbids(TEAM_HORDE),
            "Mulgore is Horde territory, so faction alone cannot refuse an undead"
        );

        assert!(
            is_implausible_for_race(RACE_UNDEAD, 6, map, x, y),
            "a level-6 undead has no plausible way to be in the tauren starting zone"
        );
        assert!(
            !is_implausible_for_race(RACE_TAUREN, 6, map, x, y),
            "a tauren belongs in its own starting zone"
        );
    }

    /// The rule is a young-bot rule only: grown bots roam friendly territory freely.
    #[test]
    fn a_grown_bot_may_visit_another_races_starting_zone() {
        let (map, x, y) = MULGORE_START;
        assert!(!is_implausible_for_race(
            RACE_UNDEAD,
            RACE_HOME_MAX_LEVEL + 1,
            map,
            x,
            y
        ));
        assert!(is_implausible_for_race(
            RACE_UNDEAD,
            RACE_HOME_MAX_LEVEL,
            map,
            x,
            y
        ));
    }

    /// Shared starting zones admit every race that starts there, and open world stays open at any
    /// level — the gate must not pin young bots to a single box.
    #[test]
    fn shared_starts_admit_their_races_and_open_world_is_never_implausible() {
        let (map, x, y) = DUN_MOROGH_START;
        assert!(!is_implausible_for_race(RACE_DWARF, 1, map, x, y));
        assert!(!is_implausible_for_race(RACE_GNOME, 1, map, x, y));
        assert!(is_implausible_for_race(RACE_HUMAN, 1, map, x, y));

        let (dmap, dx, dy) = DUROTAR_START;
        assert!(!is_implausible_for_race(RACE_ORC, 1, dmap, dx, dy));
        assert!(!is_implausible_for_race(RACE_TROLL, 1, dmap, dx, dy));

        // The Barrens — contested/levelling ground, in no exclusive box.
        assert!(!is_implausible_for_race(RACE_UNDEAD, 1, 1, -600.0, -2400.0));
    }

    /// Every racial start admits its own race and refuses a young bot of another.
    #[test]
    fn each_start_admits_its_own_race_only() {
        for (start, own, other) in [
            (ELWYNN_START, RACE_HUMAN, RACE_NIGHT_ELF),
            (TELDRASSIL_START, RACE_NIGHT_ELF, RACE_HUMAN),
            (TIRISFAL_START, RACE_UNDEAD, RACE_TAUREN),
            (MULGORE_START, RACE_TAUREN, RACE_UNDEAD),
        ] {
            let (map, x, y) = start;
            assert!(
                !is_implausible_for_race(own, 1, map, x, y),
                "{own} at {x},{y}"
            );
            assert!(
                is_implausible_for_race(other, 1, map, x, y),
                "{other} at {x},{y}"
            );
        }
    }
}
