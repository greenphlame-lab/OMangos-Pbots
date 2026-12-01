//! The looking-for-group role model: which roles a class (or a spec) can fill and how strongly a
//! class is preferred for each — shared by the core meeting-stone queue (`world-core::lfg`) and the
//! bots that queue into it or answer `lfg` / `need <role>` (`playerbot`).
//!
//! upstream: classic/src/game/LFG/{LFGMgr.cpp,LFGDefines.h} (`LFGMgr::CalculateRoles`,
//! `LFGMgr::GetHighestTalentTree`, `LFGMgr::CalculateTalentRoles`, `LFGMgr::GetPriority`).

/// `PLAYER_ROLE_TANK`. upstream: `LFGDefines.h` `LfgRoles`.
pub const ROLE_TANK: u8 = 0x01;
/// `PLAYER_ROLE_HEALER`.
pub const ROLE_HEALER: u8 = 0x02;
/// `PLAYER_ROLE_DAMAGE`.
pub const ROLE_DAMAGE: u8 = 0x04;

// Class ids. upstream: `SharedDefines.h` `Classes`.
/// `CLASS_WARRIOR`.
pub const CLASS_WARRIOR: u8 = 1;
/// `CLASS_PALADIN`.
pub const CLASS_PALADIN: u8 = 2;
/// `CLASS_HUNTER`.
pub const CLASS_HUNTER: u8 = 3;
/// `CLASS_ROGUE`.
pub const CLASS_ROGUE: u8 = 4;
/// `CLASS_PRIEST`.
pub const CLASS_PRIEST: u8 = 5;
/// `CLASS_SHAMAN`.
pub const CLASS_SHAMAN: u8 = 7;
/// `CLASS_MAGE`.
pub const CLASS_MAGE: u8 = 8;
/// `CLASS_WARLOCK`.
pub const CLASS_WARLOCK: u8 = 9;
/// `CLASS_DRUID`.
pub const CLASS_DRUID: u8 = 11;

// Role priority levels. upstream: `LFGDefines.h` `LfgRolePriority`.
/// `LFG_PRIORITY_NONE`.
pub const PRIORITY_NONE: u8 = 0;
/// `LFG_PRIORITY_LOW`.
pub const PRIORITY_LOW: u8 = 1;
/// `LFG_PRIORITY_NORMAL`.
pub const PRIORITY_NORMAL: u8 = 2;
/// `LFG_PRIORITY_HIGH`.
pub const PRIORITY_HIGH: u8 = 3;

/// The roles a class can fill. upstream: `LFGMgr::CalculateRoles`.
#[must_use]
pub fn class_roles(class: u8) -> u8 {
    match class {
        CLASS_DRUID | CLASS_PALADIN => ROLE_TANK | ROLE_DAMAGE | ROLE_HEALER,
        CLASS_WARRIOR => ROLE_TANK | ROLE_DAMAGE,
        CLASS_PRIEST | CLASS_SHAMAN => ROLE_DAMAGE | ROLE_HEALER,
        CLASS_HUNTER | CLASS_MAGE | CLASS_ROGUE | CLASS_WARLOCK => ROLE_DAMAGE,
        _ => 0,
    }
}

/// The talent tab a character is judged on when `LFG.Matchmaking` is enabled: the one they have
/// invested most in, or a per-class default when they have none (below level 10, or simply
/// unspent). `counts` is the per-tab talent-point count, tabs in DBC order.
///
/// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::GetHighestTalentTree` (:197-228)
#[must_use]
pub fn highest_talent_tab(class: u8, level: u8, counts: [u32; 3]) -> u32 {
    if level >= 10 && counts.iter().sum::<u32>() > 0 {
        let mut best = 0_u32;
        let mut max = 0_u32;
        // Strict `>` keeps the lowest tab on a tie, matching upstream's argmax loop.
        for (tab, &count) in counts.iter().enumerate() {
            if count > max {
                max = count;
                best = u32::try_from(tab).unwrap_or(0);
            }
        }
        return best;
    }
    // "if no talents picked, use standard values" — the tab each hybrid is assumed to lean toward.
    match class {
        CLASS_SHAMAN | CLASS_DRUID | CLASS_WARRIOR => 2,
        CLASS_PRIEST => 1,
        _ => 0,
    }
}

/// The single role a character is queued as under `LFG.Matchmaking`: read off their dominant talent
/// tab rather than "every role the class can fill". A holy priest is offered as a healer and a
/// shadow priest as damage, instead of both being both.
///
/// This is the narrower answer — a pure class-role query is [`class_roles`], which is what
/// matchmaking falls back to (per player) once `LFG.MatchmakingTimer` has elapsed, so nobody is
/// stuck waiting for a slot their spec does not fit.
///
/// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::CalculateTalentRoles` (:230-274)
#[must_use]
pub fn talent_roles(class: u8, tab: u32) -> u8 {
    match class {
        CLASS_PRIEST => {
            if tab == 2 {
                ROLE_DAMAGE
            } else {
                ROLE_HEALER
            }
        }
        CLASS_SHAMAN => {
            if tab == 2 {
                ROLE_HEALER
            } else {
                ROLE_DAMAGE
            }
        }
        CLASS_WARRIOR => {
            if tab == 2 {
                ROLE_TANK
            } else {
                ROLE_DAMAGE
            }
        }
        CLASS_PALADIN => match tab {
            0 => ROLE_HEALER,
            1 => ROLE_TANK,
            2 => ROLE_DAMAGE,
            _ => 0,
        },
        CLASS_DRUID => match tab {
            0 => ROLE_DAMAGE,
            1 => ROLE_TANK | ROLE_DAMAGE,
            2 => ROLE_HEALER,
            _ => 0,
        },
        _ => ROLE_DAMAGE,
    }
}

/// How strongly a class is preferred for a role (`PRIORITY_NONE` for a role mask that is not one
/// single role). upstream: `LFGMgr::GetPriority`.
#[must_use]
pub fn role_priority(class: u8, role: u8) -> u8 {
    match role {
        ROLE_TANK => match class {
            CLASS_DRUID | CLASS_PALADIN => PRIORITY_NORMAL,
            CLASS_WARRIOR => PRIORITY_HIGH,
            _ => PRIORITY_NONE,
        },
        ROLE_HEALER => match class {
            CLASS_DRUID | CLASS_PALADIN | CLASS_PRIEST | CLASS_SHAMAN => PRIORITY_HIGH,
            _ => PRIORITY_NONE,
        },
        ROLE_DAMAGE => match class {
            CLASS_HUNTER | CLASS_MAGE | CLASS_ROGUE | CLASS_WARLOCK => PRIORITY_HIGH,
            CLASS_DRUID | CLASS_PALADIN | CLASS_SHAMAN | CLASS_WARRIOR => PRIORITY_NORMAL,
            CLASS_PRIEST => PRIORITY_LOW,
            _ => PRIORITY_NONE,
        },
        _ => PRIORITY_NONE,
    }
}
