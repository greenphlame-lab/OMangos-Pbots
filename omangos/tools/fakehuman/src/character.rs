//! Character identity: the playable races and classes of 1.12.1 by their `ChrRaces.dbc` /
//! `ChrClasses.dbc` ids, the faction a race belongs to, and the spec for creating one.

use std::fmt;
use std::str::FromStr;

/// A playable 1.12.1 race, valued as its `ChrRaces.dbc` id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Race {
    Human = 1,
    Orc = 2,
    Dwarf = 3,
    NightElf = 4,
    Undead = 5,
    Tauren = 6,
    Gnome = 7,
    Troll = 8,
}

/// A playable 1.12.1 class, valued as its `ChrClasses.dbc` id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Class {
    Warrior = 1,
    Paladin = 2,
    Hunter = 3,
    Rogue = 4,
    Priest = 5,
    Shaman = 7,
    Mage = 8,
    Warlock = 9,
    Druid = 11,
}

/// The two player factions; only same-faction players can group or whisper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Faction {
    Alliance,
    Horde,
}

impl Faction {
    /// The faction of a `ChrRaces.dbc` id; `None` for a non-playable id.
    pub fn of_race_id(race: u32) -> Option<Self> {
        match race {
            1 | 3 | 4 | 7 => Some(Self::Alliance),
            2 | 5 | 6 | 8 => Some(Self::Horde),
            _ => None,
        }
    }
}

impl Race {
    const ALL: [(Self, &'static str); 8] = [
        (Self::Human, "human"),
        (Self::Orc, "orc"),
        (Self::Dwarf, "dwarf"),
        (Self::NightElf, "nightelf"),
        (Self::Undead, "undead"),
        (Self::Tauren, "tauren"),
        (Self::Gnome, "gnome"),
        (Self::Troll, "troll"),
    ];

    pub fn id(self) -> u8 {
        self as u8
    }

    pub fn faction(self) -> Faction {
        match self {
            Self::Human | Self::Dwarf | Self::NightElf | Self::Gnome => Faction::Alliance,
            Self::Orc | Self::Undead | Self::Tauren | Self::Troll => Faction::Horde,
        }
    }
}

impl Class {
    const ALL: [(Self, &'static str); 9] = [
        (Self::Warrior, "warrior"),
        (Self::Paladin, "paladin"),
        (Self::Hunter, "hunter"),
        (Self::Rogue, "rogue"),
        (Self::Priest, "priest"),
        (Self::Shaman, "shaman"),
        (Self::Mage, "mage"),
        (Self::Warlock, "warlock"),
        (Self::Druid, "druid"),
    ];

    pub fn id(self) -> u8 {
        self as u8
    }
}

/// An unknown race or class name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown {kind} `{given}` (expected one of: {expected})")]
pub struct UnknownName {
    kind: &'static str,
    given: String,
    expected: String,
}

fn parse_named<T: Copy>(
    table: &[(T, &'static str)],
    kind: &'static str,
    given: &str,
) -> Result<T, UnknownName> {
    let wanted: String = given
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    table
        .iter()
        .find(|(_, name)| *name == wanted)
        .map(|(value, _)| *value)
        .ok_or_else(|| UnknownName {
            kind,
            given: given.to_owned(),
            expected: table
                .iter()
                .map(|(_, name)| *name)
                .collect::<Vec<_>>()
                .join(", "),
        })
}

impl FromStr for Race {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_named(&Self::ALL, "race", s)
    }
}

impl FromStr for Class {
    type Err = UnknownName;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        parse_named(&Self::ALL, "class", s)
    }
}

impl fmt::Display for Race {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = Self::ALL
            .iter()
            .find(|(race, _)| race == self)
            .map_or("?", |(_, name)| name);
        f.write_str(name)
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = Self::ALL
            .iter()
            .find(|(class, _)| class == self)
            .map_or("?", |(_, name)| name);
        f.write_str(name)
    }
}

/// What to create when the account has no character of the wanted name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharSpec {
    /// Letters only, as the server's name check demands.
    pub name: String,
    pub race: Race,
    pub class: Class,
    /// 0 male, 1 female.
    pub gender: u8,
}

impl CharSpec {
    /// The `CMSG_CHAR_CREATE` request, default appearance.
    pub fn request(&self) -> benilla_protocol::CharCreateReq {
        benilla_protocol::CharCreateReq {
            name: self.name.clone(),
            race: self.race.id(),
            class: self.class.id(),
            gender: self.gender,
            skin: 0,
            face: 0,
            hair_style: 0,
            hair_color: 0,
            facial_hair: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_parse_loosely_and_round_trip() {
        assert_eq!("Night Elf".parse::<Race>(), Ok(Race::NightElf));
        assert_eq!("night-elf".parse::<Race>(), Ok(Race::NightElf));
        assert_eq!("WARLOCK".parse::<Class>(), Ok(Class::Warlock));
        for (race, _) in Race::ALL {
            assert_eq!(race.to_string().parse::<Race>(), Ok(race));
        }
        for (class, _) in Class::ALL {
            assert_eq!(class.to_string().parse::<Class>(), Ok(class));
        }
    }

    #[test]
    fn an_unknown_name_lists_the_choices() {
        let err = "draenei".parse::<Race>().expect_err("not in 1.12.1");
        assert!(err.to_string().contains("human, orc"), "{err}");
    }

    #[test]
    fn race_ids_and_factions_follow_chr_races() {
        for (race, _) in Race::ALL {
            assert_eq!(
                Faction::of_race_id(u32::from(race.id())),
                Some(race.faction())
            );
        }
        assert_eq!(Faction::of_race_id(9), None);
        assert_eq!(Class::Druid.id(), 11);
    }

    #[test]
    fn the_create_request_carries_the_ids() {
        let spec = CharSpec {
            name: "Fakehuman".to_owned(),
            race: Race::Orc,
            class: Class::Shaman,
            gender: 1,
        };
        let req = spec.request();
        assert_eq!((req.race, req.class, req.gender), (2, 7, 1));
        assert_eq!(req.name, "Fakehuman");
    }
}
