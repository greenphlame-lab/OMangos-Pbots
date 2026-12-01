//! Warsong Gulch match rules: the capture-the-flag state machine that owns the two flags and the
//! team scores, independent of the engine wiring (which drives it from the battleground instance —
//! flag gameobjects, the carrier auras, the world-state scoreboard, and the honor reward).
//!
//! Each base holds a flag: the Alliance's **Silverwing** flag (carried by horde) and the Horde's
//! **Warsong** flag (carried by alliance). A player carries the enemy's base flag to their own base
//! and, while their own flag is home, captures it for a point. First to [`MAX_SCORE`] wins.
//!
//! upstream: `classic/src/game/BattleGround/BattleGroundWS.cpp` (`BattleGroundWS`).

use shared::ObjectGuid;

/// Captures needed to win. upstream: `BG_WS_MAX_TEAM_SCORE`.
pub const MAX_SCORE: u8 = 3;

/// The Horde Warsong flag aura (carried by alliance); removing it drops the flag. upstream:
/// `BG_WS_SPELL_WARSONG_FLAG`.
pub const SPELL_WARSONG_FLAG: u32 = 23_333;
/// The Alliance Silverwing flag aura (carried by horde). upstream: `BG_WS_SPELL_SILVERWING_FLAG`.
pub const SPELL_SILVERWING_FLAG: u32 = 23_335;
/// Horde Flag Drop: the carrier of the Warsong flag casts it on losing the flag, summoning the
/// dropped flag at their feet. upstream: `BG_WS_SPELL_WARSONG_FLAG_DROPPED`.
pub const SPELL_WARSONG_FLAG_DROPPED: u32 = 23_334;
/// Alliance Flag Drop, the Silverwing flag's drop. upstream: `BG_WS_SPELL_SILVERWING_FLAG_DROPPED`.
pub const SPELL_SILVERWING_FLAG_DROPPED: u32 = 23_336;

/// The two factions. upstream: `ALLIANCE` / `HORDE` (the team index `0`/`1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Team {
    /// The Alliance.
    Alliance,
    /// The Horde.
    Horde,
}

impl Team {
    /// The opposing faction.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Team::Alliance => Team::Horde,
            Team::Horde => Team::Alliance,
        }
    }

    /// The PvP team index (`0` alliance, `1` horde), for indexing per-team battleground arrays.
    /// upstream: `PvpTeamIndex` (`TEAM_INDEX_ALLIANCE` / `TEAM_INDEX_HORDE`).
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Team::Alliance => 0,
            Team::Horde => 1,
        }
    }

    /// The aura applied to a carrier of *this faction's base* flag (held by the opposing team).
    /// upstream: the per-flag `spellId` of `wsgFlagData`.
    #[must_use]
    pub const fn flag_spell(self) -> u32 {
        match self {
            Team::Alliance => SPELL_SILVERWING_FLAG,
            Team::Horde => SPELL_WARSONG_FLAG,
        }
    }

    /// The spell a carrier of this base's flag casts on losing it, summoning the dropped flag.
    /// upstream: the per-flag `spellId` of `wsgFlagData[..][BG_WS_FLAG_ACTION_DROPPED]`.
    #[must_use]
    pub const fn drop_spell(self) -> u32 {
        match self {
            Team::Alliance => SPELL_SILVERWING_FLAG_DROPPED,
            Team::Horde => SPELL_WARSONG_FLAG_DROPPED,
        }
    }
}

/// Where one base's flag is. upstream: `BG_WS_FLAG_STATE_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagState {
    /// At its base, ready to be taken. upstream: `ON_BASE`.
    OnBase,
    /// Carried by a player of the opposing team. upstream: `ON_PLAYER`.
    Carried(ObjectGuid),
    /// Dropped on the ground (after the carrier died); auto-returns on its drop timer. upstream:
    /// `ON_GROUND`.
    OnGround,
    /// Taken off its base, but its carrier lost it after the match left progress (the end linger):
    /// the carrier is cleared and the flag is neither carried, on the ground nor home again — the
    /// match is over, so nothing moves it further. upstream: `HandlePlayerDroppedFlag`'s
    /// `GetStatus() != STATUS_IN_PROGRESS` arm — `ClearFlagCarrier` while `wsFlagPickedUp` stays
    /// `ON_PLAYER`.
    Released,
}

/// What an action changed, for the engine to react (apply/remove the carrier aura, move the flag
/// object, update the scoreboard, reward honor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsgEvent {
    /// `player` picked up `team`'s base flag (apply [`Team::flag_spell`]). upstream: the pickup arm
    /// of `EventPlayerClickedOnFlag`.
    FlagTaken {
        /// The base whose flag was taken.
        team: Team,
        /// The player now carrying it.
        player: ObjectGuid,
        /// Whether it was taken up off the ground where a carrier dropped it, not off its base.
        /// upstream: `ProcessDroppedFlagActions`' pickup arm, as against `ProcessFlagPickUpFromBase`.
        from_ground: bool,
    },
    /// `team`'s base flag returned home (its carrier's aura, if any, was removed). upstream:
    /// `EventPlayerClickedOnFlag` return / `RespawnFlagAtBase`.
    FlagReturned {
        /// The base whose flag returned.
        team: Team,
    },
    /// The dropped flag of `team`, formerly carried by `player`, hit the ground. upstream:
    /// `EventPlayerDroppedFlag`.
    FlagDropped {
        /// The base whose flag dropped.
        team: Team,
        /// The player who was carrying it.
        player: ObjectGuid,
    },
    /// `team` captured the enemy flag; `score` is their new total. upstream:
    /// `EventPlayerCapturedFlag`.
    Captured {
        /// The scoring team.
        team: Team,
        /// Their new capture count.
        score: u8,
    },
    /// `team` reached [`MAX_SCORE`] and won. upstream: `EndBattleGround(winner)`.
    Won {
        /// The winning team.
        team: Team,
    },
}

/// The Warsong Gulch match state. upstream: `BattleGroundWS`.
#[derive(Debug, Clone, Copy)]
pub struct WarsongGulch {
    alliance_score: u8,
    horde_score: u8,
    /// The Alliance base (Silverwing) flag — taken by horde.
    alliance_flag: FlagState,
    /// The Horde base (Warsong) flag — taken by alliance.
    horde_flag: FlagState,
    winner: Option<Team>,
}

impl Default for WarsongGulch {
    fn default() -> Self {
        WarsongGulch {
            alliance_score: 0,
            horde_score: 0,
            alliance_flag: FlagState::OnBase,
            horde_flag: FlagState::OnBase,
            winner: None,
        }
    }
}

impl WarsongGulch {
    /// A fresh match (both flags home, no score).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The score of `team`.
    #[must_use]
    pub fn score(&self, team: Team) -> u8 {
        match team {
            Team::Alliance => self.alliance_score,
            Team::Horde => self.horde_score,
        }
    }

    /// The state of `team`'s base flag.
    #[must_use]
    pub fn flag(&self, team: Team) -> FlagState {
        match team {
            Team::Alliance => self.alliance_flag,
            Team::Horde => self.horde_flag,
        }
    }

    /// Whether `player` is currently carrying either base flag (always the enemy's). Lets a
    /// playerbot carrier decide to run the flag home to its own base. upstream: the
    /// `Player::GetObjectGuid() == GetFlagCarrierGuid(team)` check behind `FlagCarrierValue`.
    #[must_use]
    pub fn is_flag_carrier(&self, player: ObjectGuid) -> bool {
        self.alliance_flag == FlagState::Carried(player)
            || self.horde_flag == FlagState::Carried(player)
    }

    /// The winner, once decided.
    #[must_use]
    pub fn winner(&self) -> Option<Team> {
        self.winner
    }

    fn set_flag(&mut self, team: Team, state: FlagState) {
        match team {
            Team::Alliance => self.alliance_flag = state,
            Team::Horde => self.horde_flag = state,
        }
    }

    /// A `player` of `player_team` touched the flag object of `flag_team`. Resolves to a pickup (the
    /// enemy base flag, on base or dropped), a return (your own dropped flag), or nothing. upstream:
    /// `EventPlayerClickedOnFlag`.
    pub fn touch_flag(
        &mut self,
        player: ObjectGuid,
        player_team: Team,
        flag_team: Team,
    ) -> Vec<WsgEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        if flag_team == player_team {
            // Your own flag: only a dropped one can be returned.
            if self.flag(flag_team) == FlagState::OnGround {
                self.set_flag(flag_team, FlagState::OnBase);
                return vec![WsgEvent::FlagReturned { team: flag_team }];
            }
            return Vec::new();
        }
        // The enemy's base flag: take it if it is on its base or lying on the ground.
        match self.flag(flag_team) {
            state @ (FlagState::OnBase | FlagState::OnGround) => {
                self.set_flag(flag_team, FlagState::Carried(player));
                vec![WsgEvent::FlagTaken {
                    team: flag_team,
                    player,
                    from_ground: state == FlagState::OnGround,
                }]
            }
            FlagState::Carried(_) | FlagState::Released => Vec::new(),
        }
    }

    /// `player` of `player_team` reached their base. Captures the enemy flag they carry if their own
    /// flag is home, scoring a point (and possibly winning). upstream: `EventPlayerCapturedFlag`.
    pub fn try_capture(&mut self, player: ObjectGuid, player_team: Team) -> Vec<WsgEvent> {
        if self.winner.is_some() {
            return Vec::new();
        }
        let enemy = player_team.opposite();
        // The capturing player must carry the enemy's base flag, and their own flag must be home.
        if self.flag(enemy) != FlagState::Carried(player)
            || self.flag(player_team) != FlagState::OnBase
        {
            return Vec::new();
        }
        self.set_flag(enemy, FlagState::OnBase);
        let score = match player_team {
            Team::Alliance => {
                self.alliance_score += 1;
                self.alliance_score
            }
            Team::Horde => {
                self.horde_score += 1;
                self.horde_score
            }
        };
        let mut events = vec![WsgEvent::Captured {
            team: player_team,
            score,
        }];
        if score >= MAX_SCORE {
            self.winner = Some(player_team);
            events.push(WsgEvent::Won { team: player_team });
        }
        events
    }

    /// The carrier of some flag died or left: the flag they held drops to the ground. upstream:
    /// `EventPlayerDroppedFlag` (on death / `RemovePlayer`).
    pub fn drop_flag(&mut self, carrier: ObjectGuid) -> Vec<WsgEvent> {
        for team in [Team::Alliance, Team::Horde] {
            if self.flag(team) == FlagState::Carried(carrier) {
                self.set_flag(team, FlagState::OnGround);
                return vec![WsgEvent::FlagDropped {
                    team,
                    player: carrier,
                }];
            }
        }
        Vec::new()
    }

    /// The match is no longer in progress and `carrier` lost the flag they held: they stop being
    /// its carrier, but it does not fall to the ground. Returns the team whose base flag that was
    /// (its aura is the one to remove), or `None` if `carrier` held nothing.
    ///
    /// upstream: `BattleGroundWS::HandlePlayerDroppedFlag`'s `GetStatus() != STATUS_IN_PROGRESS`
    /// arm (BattleGroundWS.cpp:229-236), with its carrier lookup indexed by the flag the player
    /// can actually hold — `UPSTREAM_BUGS.md` (WSG end-of-match drop checks the carrier's own flag).
    pub fn release_carrier(&mut self, carrier: ObjectGuid) -> Option<Team> {
        let team = [Team::Alliance, Team::Horde]
            .into_iter()
            .find(|&team| self.flag(team) == FlagState::Carried(carrier))?;
        self.set_flag(team, FlagState::Released);
        Some(team)
    }

    /// A dropped flag's return timer elapsed: it returns to its base. upstream: the
    /// `m_flagsDropTimer` expiry in `BattleGroundWS::Update`.
    pub fn return_dropped(&mut self, team: Team) -> Vec<WsgEvent> {
        if self.flag(team) == FlagState::OnGround {
            self.set_flag(team, FlagState::OnBase);
            return vec![WsgEvent::FlagReturned { team }];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use shared::{HighGuid, ObjectGuid};

    use super::{FlagState, MAX_SCORE, Team, WarsongGulch, WsgEvent};

    fn player(counter: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(HighGuid::Player, counter)
    }

    #[test]
    fn a_carry_to_base_with_own_flag_home_scores() {
        // Arrange: an alliance player takes the horde (Warsong) base flag.
        let mut wsg = WarsongGulch::new();
        let alice = player(1);
        let taken = wsg.touch_flag(alice, Team::Alliance, Team::Horde);

        // Assert pickup
        assert_eq!(
            taken,
            vec![WsgEvent::FlagTaken {
                team: Team::Horde,
                player: alice,
                from_ground: false,
            }]
        );
        assert_eq!(wsg.flag(Team::Horde), FlagState::Carried(alice));

        // Act: she reaches her base with the alliance flag still home.
        let events = wsg.try_capture(alice, Team::Alliance);

        // Assert: a point, the horde flag returns home.
        assert_eq!(
            events,
            vec![WsgEvent::Captured {
                team: Team::Alliance,
                score: 1
            }]
        );
        assert_eq!(wsg.score(Team::Alliance), 1);
        assert_eq!(wsg.flag(Team::Horde), FlagState::OnBase);
    }

    #[test]
    fn cannot_capture_while_own_flag_is_taken() {
        // Arrange: both base flags are out — alliance carries horde's, horde carries alliance's.
        let mut wsg = WarsongGulch::new();
        let alice = player(1);
        let horde = player(2);
        wsg.touch_flag(alice, Team::Alliance, Team::Horde);
        wsg.touch_flag(horde, Team::Horde, Team::Alliance);

        // Act: alliance carrier reaches base, but the alliance flag is not home.
        let events = wsg.try_capture(alice, Team::Alliance);

        // Assert: no score.
        assert!(events.is_empty());
        assert_eq!(wsg.score(Team::Alliance), 0);
    }

    #[test]
    fn a_dropped_flag_is_returned_by_an_owner_touch() {
        // Arrange: alliance takes the horde flag, then the carrier dies (drops it).
        let mut wsg = WarsongGulch::new();
        let alice = player(1);
        wsg.touch_flag(alice, Team::Alliance, Team::Horde);
        let dropped = wsg.drop_flag(alice);
        assert_eq!(
            dropped,
            vec![WsgEvent::FlagDropped {
                team: Team::Horde,
                player: alice
            }]
        );

        // Act: a horde player touches their own grounded flag.
        let events = wsg.touch_flag(player(2), Team::Horde, Team::Horde);

        // Assert: it returns home.
        assert_eq!(events, vec![WsgEvent::FlagReturned { team: Team::Horde }]);
        assert_eq!(wsg.flag(Team::Horde), FlagState::OnBase);
    }

    #[test]
    fn the_third_capture_wins() {
        // Arrange / Act: alliance captures three times.
        let mut wsg = WarsongGulch::new();
        let mut last = Vec::new();
        for n in 0..MAX_SCORE {
            let carrier = player(u32::from(n) + 1);
            wsg.touch_flag(carrier, Team::Alliance, Team::Horde);
            last = wsg.try_capture(carrier, Team::Alliance);
        }

        // Assert: the final capture also wins.
        assert!(last.contains(&WsgEvent::Won {
            team: Team::Alliance
        }));
        assert_eq!(wsg.winner(), Some(Team::Alliance));

        // A finished match ignores further actions.
        assert!(
            wsg.touch_flag(player(9), Team::Horde, Team::Alliance)
                .is_empty()
        );
    }

    #[test]
    fn is_flag_carrier_tracks_the_held_flag() {
        // Arrange: alice (alliance) takes the horde base flag.
        let mut wsg = WarsongGulch::new();
        let alice = player(1);
        let bob = player(2);
        wsg.touch_flag(alice, Team::Alliance, Team::Horde);

        // Assert: alice is a carrier, bob is not.
        assert!(wsg.is_flag_carrier(alice));
        assert!(!wsg.is_flag_carrier(bob));

        // Act: alice scores — the flag goes home, she is no longer a carrier.
        wsg.try_capture(alice, Team::Alliance);
        assert!(!wsg.is_flag_carrier(alice));
    }
}
