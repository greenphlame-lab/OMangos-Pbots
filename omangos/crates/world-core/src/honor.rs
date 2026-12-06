//! PvP honor: the contribution-point (CP) → rank-point (RP) → rank formulas.
//!
//! upstream: classic/src/game/Tools/Formulas.h (`MaNGOS::Honor`) + the honor methods of
//! `Entities/Player.cpp`. This module is the pure math core — the rank ladder and the per-kill
//! point formulas — with no player state, persistence, or the server-wide weekly maintenance (those
//! are later increments). A character's honor standing is one of 19 ranks: four "negative"
//! (dishonorable) ranks below zero, then the fifteen positive ranks (Private/Scout … Grand
//! Marshal/High Warlord).

/// The four below-zero (dishonorable) ranks. upstream: `NEGATIVE_HONOR_RANK_COUNT`.
pub const NEGATIVE_HONOR_RANK_COUNT: i32 = 4;
/// The fifteen at-or-above-zero ranks. upstream: `POSITIVE_HONOR_RANK_COUNT`.
pub const POSITIVE_HONOR_RANK_COUNT: i32 = 15;
/// The total internal rank slots (negative + positive). upstream: `HONOR_RANK_COUNT`.
pub const HONOR_RANK_COUNT: i32 = 19;

/// `HONORABLE` kill/award type. upstream: `HonorKillType`.
pub const HONORABLE: u8 = 1;
/// `DISHONORABLE` kill type (killing a civilian). upstream: `HonorKillType`.
pub const DISHONORABLE: u8 = 2;

/// The weekly honorable-kill count a character must reach to enter the team standing list and earn
/// rank points. Below it, the weekly maintenance leaves the stored RP untouched. The default of the
/// `MinHonorKills` config. upstream: `HONOR_STANDING_MIN_KILL` (`SharedDefines.h`).
pub const MIN_HONOR_KILLS: u32 = 15;

/// Whether a character's weekly honorable-kill count admits them to their team's standing list —
/// and so to a score breakpoint, a standing position, and this week's rank-point earning or decay.
///
/// The bar is the `MinHonorKills` CONFIG value, not the `HONOR_STANDING_MIN_KILL` default: a
/// low-population realm lowers it so its players still earn rank points. Upstream registers the key
/// with `setConfigMin(..., 1)`, which clamps any configured `0` up to `1` at load; the clamp is
/// applied here so a hand-edited `[server] min_honor_kills = 0` cannot admit every character who
/// never fought. The comparison is upstream's `if (kills < bar) continue`, i.e. inclusive at the
/// bar.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadStandingList` (:3751-3753) +
/// classic/src/game/World/World.cpp:565 (`setConfigMin(CONFIG_UINT32_MIN_HONOR_KILLS,
/// "MinHonorKills", HONOR_STANDING_MIN_KILL, 1)`)
#[must_use]
pub fn qualifies_for_standing(this_week_kills: u32, min_honor_kills: u32) -> bool {
    this_week_kills >= min_honor_kills.max(1)
}

/// A character's honor standing. upstream: `HonorRankInfo`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct HonorRankInfo {
    /// Internal rank slot `[0..=18]`. upstream: `rank`.
    pub rank: u8,
    /// The number shown on the rank bar `[-4..=14]`. upstream: `visualRank`.
    pub visual_rank: i8,
    /// The rank-point ceiling of this rank. upstream: `maxRP`.
    pub max_rp: f32,
    /// The rank-point floor of this rank. upstream: `minRP`.
    pub min_rp: f32,
    /// Whether this is an at-or-above-zero rank. upstream: `positive`.
    pub positive: bool,
}

impl Default for HonorRankInfo {
    /// Rank zero (no standing). upstream: `MaNGOS::Honor::InitRankInfo`.
    fn default() -> Self {
        Self {
            rank: 0,
            visual_rank: 0,
            max_rp: 2000.0,
            min_rp: 0.0,
            positive: true,
        }
    }
}

/// Fills in a rank's RP bounds + visual number from its slot. upstream:
/// `MaNGOS::Honor::CalculateRankInfo`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "ranks are bounded to [0..=18] / [-4..=14]"
)]
fn fill_rank_info(mut prk: HonorRankInfo) -> HonorRankInfo {
    if prk.rank == 0 {
        return HonorRankInfo::default();
    }
    let slot = i32::from(prk.rank);
    let rank = if prk.positive {
        slot - NEGATIVE_HONOR_RANK_COUNT - 1
    } else {
        slot - NEGATIVE_HONOR_RANK_COUNT
    };
    prk.max_rp = (rank as f32 * 5000.0).abs();
    prk.min_rp = if prk.max_rp > 5000.0 {
        prk.max_rp - 5000.0
    } else {
        2000.0
    };
    prk.visual_rank = if slot > NEGATIVE_HONOR_RANK_COUNT {
        (slot - NEGATIVE_HONOR_RANK_COUNT) as i8
    } else {
        (-slot) as i8
    };
    prk
}

/// Reconstructs a rank's full info from a stored slot, assuming a positive (at-or-above-zero)
/// rank — the only kind ever stored as the highest-ever peak. upstream:
/// `MaNGOS::Honor::CalculateRankInfo(m_highest_rank)`.
#[must_use]
fn rank_info_from_slot(slot: u8) -> HonorRankInfo {
    if slot == 0 {
        return HonorRankInfo::default();
    }
    fill_rank_info(HonorRankInfo {
        rank: slot,
        positive: true,
        ..HonorRankInfo::default()
    })
}

/// The rank a character holds for a given rank-point total (negative for a dishonorable standing).
/// upstream: `MaNGOS::Honor::CalculateHonorRank`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rank slots are small bounded integers"
)]
pub fn calculate_honor_rank(rank_points: f32) -> HonorRankInfo {
    let mut prk = HonorRankInfo::default();
    if rank_points == 0.0 {
        return prk;
    }
    prk.positive = rank_points > 0.0;
    let honor = rank_points.abs();
    let r_count = if prk.positive {
        POSITIVE_HONOR_RANK_COUNT - 2
    } else {
        NEGATIVE_HONOR_RANK_COUNT
    };
    let first_rank = if prk.positive {
        NEGATIVE_HONOR_RANK_COUNT + 1
    } else {
        1
    };
    let slot = if honor < 2000.0 {
        if prk.positive {
            first_rank
        } else {
            NEGATIVE_HONOR_RANK_COUNT
        }
    } else if honor > (r_count - 1) as f32 * 5000.0 {
        if prk.positive {
            HONOR_RANK_COUNT - 1
        } else {
            first_rank
        }
    } else {
        let r = (honor / 5000.0) as i32 + first_rank;
        if prk.positive {
            r + 1
        } else {
            NEGATIVE_HONOR_RANK_COUNT - r
        }
    };
    prk.rank = slot as u8;
    fill_rank_info(prk)
}

/// The lifetime-honorable-kill contribution at a given level (the `hk_honor_at_level` curve, used by
/// the rank progression). upstream: `MaNGOS::Honor::hk_honor_at_level`.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "level/count are small")]
pub fn hk_honor_at_level(level: u32, count: u32) -> f32 {
    (count as f32 * (-0.531_77 + 0.593_57 * ((level as f32 + 23.540_42) / 26.078_59).exp())).ceil()
}

/// The dishonor penalty for killing a civilian of the given level. upstream:
/// `MaNGOS::Honor::DishonorableKillPoints`.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "level is small")]
pub fn dishonorable_kill_points(level: i32) -> f32 {
    let level_f = level as f32;
    let mut result = 10.0;
    if (30..=35).contains(&level) {
        result += 1.5 * (level_f - 29.0);
    }
    if (36..=41).contains(&level) {
        result += 9.0 + 2.0 * (level_f - 35.0);
    }
    if (42..=50).contains(&level) {
        result += 21.0 + 3.2 * (level_f - 41.0);
    }
    if level >= 51 {
        result += 50.0 + 4.0 * (level_f - 50.0);
    }
    result.min(100.0)
}

/// The honorable-kill contribution points a killer earns for a victim. The reward falls off with
/// repeat kills of the same victim today (`total_kills`), scales with the killer's level and the
/// victim's rank, and is split across the killer's group. upstream:
/// `MaNGOS::Honor::HonorableKillPoints`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "levels/ranks/kill counts are small bounded integers"
)]
pub fn honorable_kill_points(
    killer_level: u32,
    killer_rank_points: f32,
    victim_level: u32,
    victim_rank_points: f32,
    victim_visual_rank: i32,
    total_kills: u32,
    group_size: u32,
) -> f32 {
    if group_size == 0 {
        return 0.0;
    }
    let diff_honor = (victim_rank_points / (killer_rank_points + 1.0)) + 1.0;
    let diff_level = victim_level as f32 * (1.0 / killer_level as f32);
    let f = 10_u32.saturating_sub(total_kills) as f32;
    let points = (f * 0.25)
        * ((killer_level as f32 + (victim_visual_rank as f32 * 5.0 + 1.0))
            * (1.0 + 0.05 * diff_honor)
            * diff_level);
    // upstream caps the truncated points at 400 then INTEGER-divides by the group size
    // (`(honor_points <= 400 ? honor_points : 400) / groupsize`), so the per-member remainder is
    // truncated before the value is promoted to the float `AddHonorCP` argument. upstream:
    // `MaNGOS::Honor::HonorableKillPoints` (Formulas.h:232-233).
    let points = points.trunc().min(400.0);
    (points / group_size as f32).trunc()
}

/// The honor day number for a unix time: whole days since the epoch counted in the SERVER'S LOCAL
/// time zone (the `TZ` the realm runs in), so "Today" / "Yesterday" and the weekly maintenance
/// turn over at local midnight rather than at UTC midnight. Day 0 is still Thursday 1970-01-01, so
/// [`weekday_of`] and the `day % 7` week math are unchanged.
///
/// upstream: `World::GetDateToday` → `GetDateByLocalTime(time(nullptr))`, which is `localtime`-based.
#[must_use]
pub fn local_day_number(unix: i64) -> i32 {
    let offset = jiff::Timestamp::from_second(unix).map_or(0, |at| {
        i64::from(jiff::tz::TimeZone::system().to_offset(at).seconds())
    });
    local_day_number_at_offset(unix, offset)
}

/// [`local_day_number`] for an explicit UTC offset in seconds.
#[must_use]
pub fn local_day_number_at_offset(unix: i64, offset_seconds: i64) -> i32 {
    i32::try_from((unix + offset_seconds).div_euclid(86_400)).unwrap_or(0)
}

/// Today's honor day number in the server's local time. See [`local_day_number`].
#[must_use]
pub fn honor_day_today() -> i32 {
    local_day_number(jiff::Timestamp::now().as_second())
}

/// How many times a character has killed each enemy player TODAY, for the honor repeat-kill falloff
/// (each kill of the same victim on the same day pays 25% less, and the 10th onward pays nothing).
///
/// Lives on the `Player`, so it travels with the character across map transfers (a battleground
/// is a fresh map instance every match), and is seeded at login from today's rows of the dated
/// `character_honor_cp` log, so a relog or server restart does not reset the falloff either.
/// Keyed by the victim's guid counter, as the log's `victim_id` column is.
///
/// upstream: `Player::CalculateTotalKills(victim, today, today)` over the in-memory `m_honorCP`
/// (loaded from `character_honor_cp`), called from `MaNGOS::Honor::HonorableKillPoints`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TodayVictimKills {
    /// The unix day number the counts belong to. A count from any other day reads as zero.
    pub day: i32,
    /// Kill count per victim guid counter.
    pub counts: std::collections::HashMap<u32, u32>,
}

impl TodayVictimKills {
    /// Today's kills of `victim` (zero if the counts are from an earlier day).
    #[must_use]
    pub fn count(&self, today: i32, victim: u32) -> u32 {
        if self.day == today {
            self.counts.get(&victim).copied().unwrap_or(0)
        } else {
            0
        }
    }

    /// Records one more kill of `victim` today, dropping any earlier day's counts.
    pub fn record(&mut self, today: i32, victim: u32) {
        if self.day != today {
            self.day = today;
            self.counts.clear();
        }
        let count = self.counts.entry(victim).or_insert(0);
        *count = count.saturating_add(1);
    }
}

/// A character's live honor accumulation. The dated kill log + the weekly server-wide RP
/// maintenance are later increments; this tracks the running totals the UI shows and the stored RP
/// that fixes the rank. upstream: the `Player` honor members + `UpdateHonor`'s aggregates.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct HonorState {
    /// The stored rank points that determine the rank (set by the weekly maintenance; dishonor
    /// subtracts from it immediately). upstream: `m_stored_honor` / `m_rank_points`.
    pub stored_rp: f32,
    /// This week's contribution points. upstream: the this-week `honorPoints` sum.
    pub this_week_cp: f32,
    /// Lifetime honorable kills. upstream: `PLAYER_FIELD_LIFETIME_HONORABLE_KILLS`.
    pub lifetime_hk: u32,
    /// Lifetime dishonorable kills. upstream: `PLAYER_FIELD_LIFETIME_DISHONORABLE_KILLS`.
    pub lifetime_dk: u32,
    /// Today's honorable kills (the session counter). upstream: `PLAYER_FIELD_SESSION_KILLS` slot 0.
    pub today_hk: u16,
    /// Today's dishonorable kills. upstream: `PLAYER_FIELD_SESSION_KILLS` slot 1.
    pub today_dk: u16,
    /// Today's honorable contribution — what becomes "Yesterday" at the next day boundary.
    /// upstream: the `itr->date == today` honorable entries of `m_honorCP`.
    pub today_cp: f32,
    /// The server-local day number ([`local_day_number`]) the `today_*` counters belong to.
    /// upstream: `sWorld.GetDateToday()` as `UpdateHonor` last bucketed the log.
    pub today_day: i32,
    /// This week's honorable kills. upstream: `PLAYER_FIELD_THIS_WEEK_KILLS`.
    pub this_week_kills: u32,
    /// Yesterday's honorable contribution (from the dated log). upstream:
    /// `PLAYER_FIELD_YESTERDAY_CONTRIBUTION`.
    pub yesterday_cp: f32,
    /// Yesterday's honorable kills. upstream: `PLAYER_FIELD_YESTERDAY_KILLS`.
    pub yesterday_kills: u32,
    /// Last week's honorable contribution. upstream: `PLAYER_FIELD_LAST_WEEK_CONTRIBUTION`.
    pub last_week_cp: f32,
    /// Last week's honorable kills. upstream: `PLAYER_FIELD_LAST_WEEK_KILLS`.
    pub last_week_kills: u32,
    /// The highest rank slot ever reached (`PLAYER_FIELD_BYTES` byte 3). Distinct from the current
    /// rank because weekly maintenance and dishonor can lower the stored RP below the peak; the
    /// highest only ever climbs. Persisted as `highest_honor_rank`. upstream: `m_highest_rank`.
    pub highest_rank: u8,
    /// The character's team-standing position in the previous week's maintenance run (1-based; 0 if
    /// the character missed the `MIN_HONOR_KILLS` threshold and so was absent from the standing list).
    /// Written by the weekly maintenance and read back on inspect, because — unlike upstream, which
    /// keeps the standing list in memory and recomputes the position live — this port has no
    /// cross-week in-memory standing list. Persisted as `last_week_standing`. upstream:
    /// `PLAYER_FIELD_LAST_WEEK_RANK` (set from `ObjectMgr::GetHonorStandingPositionByGUID`).
    pub last_week_standing: u32,
}

impl HonorState {
    /// Re-buckets the today / yesterday counters for `today` (a unix day number). Crossing one
    /// midnight moves today's honorable kills and contribution into yesterday; crossing more leaves
    /// yesterday empty; either way today starts over. A no-op on the same day. upstream:
    /// `Player::UpdateHonor`, which rebuilds both from the dated log by `itr->date == today` /
    /// `== today - 1` whenever it runs (login, every `SaveToDB`, every `AddHonorCP`).
    pub fn roll_to(&mut self, today: i32) {
        if today == self.today_day {
            return;
        }
        if today == self.today_day + 1 {
            self.yesterday_kills = u32::from(self.today_hk);
            self.yesterday_cp = self.today_cp;
        } else {
            self.yesterday_kills = 0;
            self.yesterday_cp = 0.0;
        }
        self.today_hk = 0;
        self.today_dk = 0;
        self.today_cp = 0.0;
        self.today_day = today;
    }

    /// Records a contribution-point award. A dishonorable award subtracts from the stored RP
    /// immediately (so the rank can drop); an honorable award adds to this week's CP. A kill also
    /// bumps the kill counters. upstream: `Player::AddHonorCP` + `UpdateHonor`.
    pub fn award(&mut self, honor: f32, dishonorable: bool, is_kill: bool) {
        if dishonorable {
            self.stored_rp = (self.stored_rp - honor).max(0.0);
            if is_kill {
                self.lifetime_dk = self.lifetime_dk.saturating_add(1);
                self.today_dk = self.today_dk.saturating_add(1);
            }
        } else {
            self.this_week_cp += honor;
            self.today_cp += honor;
            if is_kill {
                self.lifetime_hk = self.lifetime_hk.saturating_add(1);
                self.today_hk = self.today_hk.saturating_add(1);
                self.this_week_kills = self.this_week_kills.saturating_add(1);
            }
        }
        self.raise_highest();
    }

    /// The current rank from the stored RP. upstream: `CalculateHonorRank(GetRankPoints())`.
    #[must_use]
    pub fn rank(&self) -> HonorRankInfo {
        calculate_honor_rank(self.stored_rp)
    }

    /// The highest rank ever reached, reconstructed from the stored slot. upstream:
    /// `GetHonorHighestRankInfo` (`MaNGOS::Honor::CalculateRankInfo(m_highest_rank)`).
    #[must_use]
    pub fn highest_rank_info(&self) -> HonorRankInfo {
        rank_info_from_slot(self.highest_rank)
    }

    /// Raises the stored highest rank if the current rank's visual rank now exceeds it. The peak
    /// only climbs (a weekly decay or dishonor that lowers the current rank leaves it). upstream:
    /// `UpdateHonor` — `if (prk.visualRank > 0 && prk.visualRank > GetHonorHighestRankInfo().visualRank) SetHonorHighestRankInfo(prk)`.
    pub fn raise_highest(&mut self) {
        let current = self.rank();
        if current.visual_rank > 0 && current.visual_rank > self.highest_rank_info().visual_rank {
            self.highest_rank = current.rank;
        }
    }

    /// The `0..=255` progress within the current rank (the `PLAYER_FIELD_BYTES2` honor bar byte).
    /// upstream: `UpdateHonor` —
    /// `RP = uint32(abs(rankPoints)); RP = int8(((RP - minRP)/(maxRP - minRP)) * (positive ? 255 : -255))`.
    /// The stored RP is truncated to an integer first, the scale is `+255` for positive ranks and
    /// `-255` for the dishonorable (negative) ranks, and the result rides through `int8` so a
    /// negative value wraps into the high byte range — reproduced here by truncating then taking the
    /// low byte (`as i32 as u8`).
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "faithful reproduction of the C++ int8 wrap into the byte field"
    )]
    pub fn rank_bar(&self) -> u8 {
        let rank = self.rank();
        let span = rank.max_rp - rank.min_rp;
        if span <= 0.0 {
            return 0;
        }
        let rp = self.stored_rp.abs().trunc();
        let scale = if rank.positive { 255.0 } else { -255.0 };
        (((rp - rank.min_rp) / span) * scale).trunc() as i32 as u8
    }
}

/// The `SMSG_PVP_CREDIT` packet: the signed honor awarded, the victim's guid, and the victim's
/// visual rank. A dishonorable award passes a negative honor.
///
/// The layout lives in [`wire::server::honor::pvp_credit`]; this is here so callers reach it
/// through the same module that owns the honor state.
///
/// upstream: the packet built in `Player::AddHonorCP`.
#[must_use]
pub fn pvp_credit(
    signed_honor: i32,
    victim_guid: u64,
    victim_rank: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::honor::pvp_credit(signed_honor, victim_guid, victim_rank)
}

/// The `MSG_INSPECT_HONOR_STATS` reply for an inspected player's honor sheet.
///
/// The 50-byte layout belongs to [`wire::server::honor::inspect_honor_stats`]; what happens here
/// is the interpretation the wire layer must not do — the float contributions floored to
/// non-negative words, today's honorable+dishonorable kills packed two-u16-per-u32 to match
/// `PLAYER_FIELD_SESSION_KILLS`, and the rank tables behind `rank_bar` and `highest_rank_info`.
///
/// `last_week_standing` is the previous week's team-standing position, persisted by the weekly honor
/// maintenance (which ranks each team's qualifying characters and stores `1 + index` per character)
/// and loaded into the honor state at login — mirroring upstream's `PLAYER_FIELD_LAST_WEEK_RANK`.
///
/// upstream: `WorldSession::HandleInspectHonorStatsOpcode`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "contributions are non-negative once floored; widths are deliberate"
)]
pub fn inspect_honor_stats(guid: u64, honor: &HonorState) -> (wire::ServerOpcode, Vec<u8>) {
    let to_u32 = |value: f32| -> u32 { value.max(0.0).trunc() as u32 };
    let sheet = wire::server::honor::HonorSheet {
        rank_bar: honor.rank_bar(),
        // `PLAYER_FIELD_SESSION_KILLS` is two u16s in one word: honorable low, dishonorable high.
        session_kills: u32::from(honor.today_hk) | (u32::from(honor.today_dk) << 16),
        yesterday_kills: honor.yesterday_kills,
        last_week_kills: honor.last_week_kills,
        this_week_kills: honor.this_week_kills,
        lifetime_honorable_kills: honor.lifetime_hk,
        lifetime_dishonorable_kills: honor.lifetime_dk,
        yesterday_contribution: to_u32(honor.yesterday_cp),
        last_week_contribution: to_u32(honor.last_week_cp),
        this_week_contribution: to_u32(honor.this_week_cp),
        last_week_standing: honor.last_week_standing,
        highest_visual_rank: honor.highest_rank_info().visual_rank as u8,
    };
    wire::server::honor::inspect_honor_stats(guid, &sheet)
}

/// The weekly RP-conversion brackets for a team, derived from its honor standings. The breakpoints
/// map each character's weekly contribution points (CP) to earned rank points (RP) by piecewise
/// interpolation. upstream: `HonorScores`.
#[derive(Clone, Debug)]
pub struct HonorScores {
    /// The standing position at each of the 14 breakpoints. upstream: `BRK`.
    brk: [f32; 14],
    /// The CP value at each breakpoint (15, the last is the top scorer). upstream: `FX`.
    fx: [f32; 15],
    /// The RP value at each breakpoint. upstream: `FY`.
    fy: [f32; 15],
}

/// Builds a team's weekly RP brackets from its standings — each character's weekly CP, sorted
/// descending. upstream: `MaNGOS::Honor::GenerateScores`.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    reason = "standings positions are small bounded integers"
)]
pub fn generate_scores(sorted_cp_desc: &[f32]) -> HonorScores {
    // Breakpoint fractions, top (whole list) down to the top 0.2%. upstream: BRK[0..=13].
    const FRACS: [f32; 14] = [
        1.0, 0.858, 0.715, 0.587, 0.477, 0.377, 0.287, 0.207, 0.137, 0.077, 0.037, 0.017, 0.007,
        0.002,
    ];
    let size = sorted_cp_desc.len();
    // The CP at a 1-indexed standing position (0 past the end). upstream: GetHonorStandingByPosition.
    let cp_at = |pos: usize| -> f32 {
        if pos == 0 {
            0.0
        } else {
            sorted_cp_desc.get(pos - 1).copied().unwrap_or(0.0)
        }
    };
    let mut brk = [0.0_f32; 14];
    for (slot, &frac) in brk.iter_mut().zip(FRACS.iter()) {
        *slot = (frac * size as f32 + 0.5).floor();
    }
    // The RP at each breakpoint: 0, 400, then (i-1)*1000 (so the top is 13000). upstream: FY.
    let mut fy = [0.0_f32; 15];
    for (i, slot) in fy.iter_mut().enumerate() {
        *slot = match i {
            0 => 0.0,
            1 => 400.0,
            _ => (i as f32 - 1.0) * 1000.0,
        };
    }
    // The CP at each breakpoint (the average of the two characters straddling it); the high point
    // is the top scorer. upstream: FX.
    let mut fx = [0.0_f32; 15];
    for i in 1..=13 {
        let pos = brk.get(i).copied().unwrap_or(0.0) as usize;
        let honor = if pos >= 1 && pos <= size {
            cp_at(pos) + cp_at(pos + 1)
        } else {
            0.0
        };
        if let Some(slot) = fx.get_mut(i) {
            *slot = if honor > 0.0 { honor / 2.0 } else { 0.0 };
        }
    }
    if fx.get(13).copied().unwrap_or(0.0) > 0.0
        && let Some(slot) = fx.get_mut(14)
    {
        *slot = cp_at(1);
    }
    HonorScores { brk, fx, fy }
}

/// The rank points a character earns this week from its contribution points, interpolated across the
/// team's brackets. upstream: `MaNGOS::Honor::CalculateRpEarning`.
#[must_use]
pub fn calculate_rp_earning(cp: f32, scores: &HonorScores) -> f32 {
    let mut i = 0;
    while i < 14
        && scores.brk.get(i).copied().unwrap_or(0.0) > 0.0
        && scores.fx.get(i).copied().unwrap_or(0.0) <= cp
    {
        i += 1;
    }
    if i == 0 {
        return 0.0;
    }
    let rp_above = scores.fy.get(i).copied().unwrap_or(0.0);
    let rp_below = scores.fy.get(i - 1).copied().unwrap_or(0.0);
    let cp_above = scores.fx.get(i).copied().unwrap_or(0.0);
    let cp_below = scores.fx.get(i - 1).copied().unwrap_or(0.0);
    let span = cp_above - cp_below;
    if span.abs() < f32::EPSILON {
        return rp_below;
    }
    (rp_above - rp_below) * (cp - cp_below) / span + rp_below
}

/// Applies the weekly rank-point decay to a character's stored RP given its earning: a fifth of the
/// current RP erodes, softened when the earning does not cover it, and floored. upstream:
/// `MaNGOS::Honor::CalculateRpDecay`.
#[must_use]
pub fn calculate_rp_decay(rp_earning: f32, rp: f32) -> f32 {
    let decay = (0.2 * rp + 0.5).floor();
    let mut delta = rp_earning - decay;
    if delta < 0.0 {
        delta /= 2.0;
    }
    if delta < -2500.0 {
        delta = -2500.0;
    }
    rp + delta
}

/// A qualifying character's stored rank points after the weekly maintenance: the week's earning from
/// its contribution points, folded into the old RP by the decay formula. `calculate_rp_decay` is the
/// whole update (it returns `rp + (earning - decay)`), so its result is stored as-is.
///
/// Upstream stores `RP + rpEarning` after `RP = CalculateRpDecay(rpEarning, RP)`, adding the earning
/// a second time; that is documented as `UPSTREAM_BUGS.md` U49 and fixed here (vmangos
/// `HonorMgr.cpp` stores the decay result alone).
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::DistributeRankPoints`] (:3880)
#[must_use]
pub fn weekly_rank_points(this_week_cp: f32, stored_rp: f32, scores: &HonorScores) -> f32 {
    let earning = calculate_rp_earning(this_week_cp, scores);
    calculate_rp_decay(earning, stored_rp)
}

/// The weekday of an honor day number ([`local_day_number`]), `0` = Sunday … `6` = Saturday. Unix day 0 was a
/// Thursday. upstream: the `tm_wday` of `World::GetLocalTimeByTime`.
#[must_use]
pub const fn weekday_of(day: i32) -> i32 {
    (day + 4).rem_euclid(7)
}

/// The most recent `maintenance_weekday` (`MaintenanceDay`) on or before `today` — where the week
/// the next maintenance ranks ends. upstream: classic/src/game/World/World.h
/// `World::GetDateLastMaintenanceDay` (`today - ((tm_wday - mDay + 7) % 7)`).
#[must_use]
pub const fn last_maintenance_day(today: i32, maintenance_weekday: i32) -> i32 {
    today - (weekday_of(today) - maintenance_weekday).rem_euclid(7)
}

/// The weeks a weekly honor maintenance run on `today` has to rank, oldest first, each named by the
/// day it begins and spanning `[begin, begin + 7)`; the last one ends on the latest maintenance day.
/// Empty when no maintenance is due.
///
/// `last_run_day` is the maintenance day the previous run ranked up to (`0` = never ran);
/// `oldest_entry` is the earliest day of the honorable contribution log before that latest
/// maintenance day (`None` = nothing logged). A run is due once `today` reaches the day after the
/// last one plus a week — so a maintenance day the server was down for is caught up the next time
/// it is up, and every week it missed is ranked on its own rather than merged into one.
///
/// upstream: classic/src/game/World/World.cpp `World::InitServerMaintenanceCheck` /
/// `World::Update` (`if (GetDateToday() >= m_NextMaintenanceDate) ServerMaintenanceStart()`),
/// `World::ServerMaintenanceStart` (`m_NextMaintenanceDate = LastWeekEnd + 7`), and
/// classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::FlushRankPoints` (:3791-3818 — the
/// `WeekBegin` walk back to the oldest unprocessed date, then one `LoadStandingList` +
/// `DistributeRankPoints` per week).
#[must_use]
pub fn due_maintenance_weeks(
    today: i32,
    maintenance_weekday: i32,
    last_run_day: i32,
    oldest_entry: Option<i32>,
) -> Vec<i32> {
    let date_top = last_maintenance_day(today, maintenance_weekday);
    // A realm that never ran one schedules its first for the next maintenance day (or today, if
    // today is one). upstream: `InitServerMaintenanceCheck`'s no-saved-date arm.
    let next = if last_run_day <= 0 {
        if date_top == today {
            date_top
        } else {
            date_top + 7
        }
    } else {
        last_run_day + 7
    };
    if today < next {
        return Vec::new();
    }
    // Walk back a week at a time while an unranked log day lies before the window, never into a
    // week a previous run already ranked.
    let floor = if last_run_day > 0 {
        last_run_day
    } else {
        i32::MIN
    };
    let mut begin = date_top - 7;
    if let Some(oldest) = oldest_entry {
        while oldest < begin && begin - 7 >= floor {
            begin -= 7;
        }
    }
    let mut weeks = Vec::new();
    while begin < date_top {
        weeks.push(begin);
        begin += 7;
    }
    weeks
}

/// One character's honorable contribution over one ranked week, from the dated log.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeekContribution {
    /// The character's low guid.
    pub guid: u32,
    /// The week's honorable contribution points. upstream: `SUM(honor)` of `TYPE = HONORABLE`.
    pub cp: f32,
    /// The week's honorable kills. upstream: the `victim > 0` count.
    pub kills: u32,
}

/// One character's running honor standing while the maintenance ranks week after week.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StandingCharacter {
    /// Alliance (else horde) — the standings are per team.
    pub alliance: bool,
    /// The stored rank points, updated week by week.
    pub stored_rp: f32,
    /// Lifetime honorable kills, each ranked week's kills rolled in.
    pub lifetime_hk: u32,
    /// The 1-based standing position in the most recently ranked week (0 = not in its list).
    pub standing: u32,
}

/// Ranks one week: per team, the characters with at least `min_honor_kills` honorable kills that
/// week form the standing list (by contribution, highest first), set the score breakpoints, and
/// earn or decay rank points; every character's week kills roll into its lifetime total, and the
/// standing positions are this week's. upstream: classic/src/game/Globals/ObjectMgr.cpp
/// `ObjectMgr::LoadStandingList(dateBegin)` + `ObjectMgr::DistributeRankPoints` (with the U49
/// double-earning fixed — see [`weekly_rank_points`]).
pub fn rank_week<S: std::hash::BuildHasher>(
    characters: &mut std::collections::HashMap<u32, StandingCharacter, S>,
    week: &[WeekContribution],
    min_honor_kills: u32,
) {
    for character in characters.values_mut() {
        character.standing = 0;
    }
    for alliance in [true, false] {
        let mut ranked: Vec<&WeekContribution> = week
            .iter()
            .filter(|entry| {
                characters
                    .get(&entry.guid)
                    .is_some_and(|c| c.alliance == alliance)
                    && qualifies_for_standing(entry.kills, min_honor_kills)
            })
            .collect();
        ranked.sort_by(|a, b| b.cp.total_cmp(&a.cp));
        if ranked.is_empty() {
            continue;
        }
        let cp_list: Vec<f32> = ranked.iter().map(|entry| entry.cp).collect();
        let scores = generate_scores(&cp_list);
        for (position, entry) in ranked.iter().enumerate() {
            if let Some(character) = characters.get_mut(&entry.guid) {
                character.stored_rp = weekly_rank_points(entry.cp, character.stored_rp, &scores);
                character.standing = u32::try_from(position).unwrap_or(u32::MAX - 1) + 1;
            }
        }
    }
    for entry in week {
        if let Some(character) = characters.get_mut(&entry.guid) {
            character.lifetime_hk = character.lifetime_hk.saturating_add(entry.kills);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Thursday is weekday 4 (`MaintenanceDay = 4`); unix day 0 (1970-01-01) was one.
    const THURSDAY: i32 = 4;

    /// On time: the run on the maintenance day ranks the one week that ended on it.
    #[test]
    fn an_on_time_maintenance_ranks_the_week_that_just_ended() {
        let thursday = 7 * 2900; // a Thursday
        assert_eq!(weekday_of(thursday), THURSDAY);
        assert_eq!(
            due_maintenance_weeks(thursday, THURSDAY, thursday - 7, Some(thursday - 20)),
            vec![thursday - 7]
        );
        // …and nothing more the next day.
        assert!(due_maintenance_weeks(thursday + 1, THURSDAY, thursday, Some(thursday)).is_empty());
    }

    /// A maintenance day the realm was down for is caught up the next time it is up, and each
    /// missed week is ranked on its own: down across two Thursdays, up again on the Sunday after
    /// them, the run ranks both weeks.
    ///
    /// upstream: classic/src/game/World/World.cpp `World::Update` (`GetDateToday() >=
    /// m_NextMaintenanceDate`) + classic/src/game/Globals/ObjectMgr.cpp `FlushRankPoints`'s
    /// per-week loop.
    #[test]
    fn a_missed_maintenance_day_is_caught_up_week_by_week() {
        let last_run = 7 * 2900; // the Thursday of the last run
        // The next two Thursdays were missed; the server is next up on the Sunday after them.
        let sunday = last_run + 17;
        assert_eq!(weekday_of(sunday), 0);
        assert_eq!(
            due_maintenance_weeks(sunday, THURSDAY, last_run, Some(last_run + 1)),
            vec![last_run, last_run + 7],
            "both missed weeks are ranked, separately"
        );
        // Even on a non-maintenance weekday the very next day, a missed run is due.
        assert_eq!(
            due_maintenance_weeks(last_run + 8, THURSDAY, last_run, Some(last_run + 1)),
            vec![last_run]
        );
    }

    /// Two weeks ranked one after the other are not one merged week: a character who earned only
    /// in the first week is absent from the second week's list and keeps the first week's RP,
    /// where a merged ranking would rate its sum against the other character's sum. The standing
    /// reported is the latest week's, and both weeks' kills reach the lifetime total.
    #[test]
    fn each_week_is_ranked_against_its_own_standing_list() {
        let mut characters = std::collections::HashMap::from([
            (
                1,
                StandingCharacter {
                    alliance: true,
                    stored_rp: 0.0,
                    lifetime_hk: 0,
                    standing: 0,
                },
            ),
            (
                2,
                StandingCharacter {
                    alliance: true,
                    stored_rp: 0.0,
                    lifetime_hk: 0,
                    standing: 0,
                },
            ),
        ]);
        let first = [
            WeekContribution {
                guid: 1,
                cp: 5000.0,
                kills: 30,
            },
            WeekContribution {
                guid: 2,
                cp: 1000.0,
                kills: 30,
            },
        ];
        let second = [WeekContribution {
            guid: 2,
            cp: 6000.0,
            kills: 30,
        }];
        rank_week(&mut characters, &first, 15);
        let after_first = characters.get(&1).map(|c| c.stored_rp);
        rank_week(&mut characters, &second, 15);

        let one = characters.get(&1).copied().expect("character 1");
        let two = characters.get(&2).copied().expect("character 2");
        assert_eq!(
            Some(one.stored_rp),
            after_first,
            "absent from week two's list, character 1 keeps week one's RP"
        );
        assert_eq!(one.standing, 0, "and has no standing in the latest week");
        assert_eq!(two.standing, 1, "character 2 tops week two");
        assert_eq!((one.lifetime_hk, two.lifetime_hk), (30, 60));
    }

    /// U49: the weekly update stores `calculate_rp_decay(earning, rp)` and nothing more. A character
    /// with no RP stores exactly its earning (upstream's double add stores twice the earning).
    #[test]
    fn weekly_rank_points_counts_the_earning_once() {
        // Arrange: a team where the first character tops the standings.
        let standings = [5000.0, 3000.0, 1500.0, 800.0, 400.0, 100.0];
        let scores = generate_scores(&standings);
        let earning = calculate_rp_earning(5000.0, &scores);
        assert!(
            earning > 4000.0,
            "the top scorer out-earns a 20000-RP decay"
        );

        // Act
        let from_zero = weekly_rank_points(5000.0, 0.0, &scores);
        let from_standing = weekly_rank_points(5000.0, 20_000.0, &scores);

        // Assert: 0 RP keeps exactly the earning; 20000 RP decays by 4000 and gains the earning once.
        assert!(
            approx(from_zero, earning),
            "the earning is counted once: expected {earning} RP, got {from_zero}"
        );
        let expected = 20_000.0 + earning - 4000.0;
        assert!(
            approx(from_standing, expected),
            "expected {expected} RP, got {from_standing}"
        );
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    /// A day with no activity in between leaves "Yesterday" empty: `UpdateHonor` buckets the log by
    /// `itr->date == today - 1`, and nothing was logged that day.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHonor` (:6453-6572)
    #[test]
    fn a_skipped_day_leaves_yesterday_empty() {
        let mut honor = HonorState {
            today_day: 100,
            today_hk: 4,
            today_dk: 1,
            today_cp: 80.0,
            yesterday_kills: 9,
            yesterday_cp: 300.0,
            ..HonorState::default()
        };

        honor.roll_to(100);
        assert_eq!(honor.today_hk, 4, "the same day changes nothing");

        honor.roll_to(102);
        assert_eq!(
            (honor.today_hk, honor.today_dk, honor.yesterday_kills),
            (0, 0, 0)
        );
        assert!(honor.yesterday_cp.abs() < f32::EPSILON);
        assert!(honor.today_cp.abs() < f32::EPSILON);
        assert_eq!(honor.today_day, 102);
    }

    #[test]
    #[expect(clippy::indexing_slicing)] // asserts on a fixed-size 50-byte packet body
    fn inspect_honor_stats_has_the_reference_layout() {
        // Arrange: a populated honor sheet.
        let honor = HonorState {
            today_hk: 3,
            today_dk: 1,
            yesterday_kills: 7,
            last_week_kills: 11,
            this_week_kills: 5,
            lifetime_hk: 123,
            lifetime_dk: 4,
            yesterday_cp: 250.0,
            last_week_cp: 999.0,
            this_week_cp: 60.0,
            last_week_standing: 42,
            ..HonorState::default()
        };

        // Act
        let (_, body) = inspect_honor_stats(0x1122_3344_5566_7788, &honor);

        // Assert: 50 bytes, guid first, then the rank-bar byte, ten u32 counters, the highest byte.
        assert_eq!(body.len(), 50, "the honor sheet is exactly 50 bytes");
        assert_eq!(
            &body[0..8],
            &0x1122_3344_5566_7788u64.to_le_bytes(),
            "the inspected guid leads the packet"
        );
        // Today's kills are packed HK (low u16) | DK (high u16) at offset 9 (after the bar byte).
        let today = u32::from_le_bytes([body[9], body[10], body[11], body[12]]);
        assert_eq!(today, 3 | (1 << 16), "today HK+DK are packed two-per-u32");
        // This-week kills sit at the fourth u32 (offset 9 + 3*4 = 21).
        let this_week = u32::from_le_bytes([body[21], body[22], body[23], body[24]]);
        assert_eq!(this_week, 5);
        // Last-week standing is the tenth (final) u32 at offset 9 + 9*4 = 45.
        let last_week_standing = u32::from_le_bytes([body[45], body[46], body[47], body[48]]);
        assert_eq!(
            last_week_standing, 42,
            "the persisted last-week standing is echoed back"
        );
    }

    #[test]
    fn the_top_scorer_earns_the_most_rp() {
        // Arrange: a spread of weekly CP, sorted descending.
        let standings = [5000.0, 3000.0, 1500.0, 800.0, 400.0, 100.0];
        let scores = generate_scores(&standings);

        // Act
        let top = calculate_rp_earning(5000.0, &scores);
        let bottom = calculate_rp_earning(100.0, &scores);

        // Assert: more CP earns at least as much RP, and the top earns something.
        assert!(top >= bottom);
        assert!(top > 0.0);
    }

    #[test]
    fn rp_decay_softens_an_unearned_loss_and_is_floored() {
        // No earning: the 20% decay (200 of 1000) is halved because the delta is negative → -100.
        let decayed = calculate_rp_decay(0.0, 1000.0);
        assert!(approx(decayed, 900.0));
        // A single week's loss is floored at 2500.
        assert!(calculate_rp_decay(0.0, 100_000.0) >= 100_000.0 - 2500.0 - 1.0);
    }

    #[test]
    fn no_contribution_earns_no_rp() {
        let scores = generate_scores(&[1000.0, 500.0]);
        assert!(approx(calculate_rp_earning(0.0, &scores), 0.0));
    }

    /// The standing-list bar is the `MinHonorKills` CONFIG value, read on every use, not the
    /// `HONOR_STANDING_MIN_KILL` default compiled in. A low-population realm lowering the bar is the
    /// whole reason the key exists; a shard that set it got no effect at all while the weekly
    /// maintenance compared against a hard `15`.
    ///
    /// `setConfigMin`'s floor of `1` is part of the contract: upstream clamps a configured `0` up at
    /// load, so a character who fought nobody all week never enters the list.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadStandingList` (:3751-3753,
    /// `if (kills < sWorld.getConfig(CONFIG_UINT32_MIN_HONOR_KILLS)) continue`) +
    /// classic/src/game/World/World.cpp:565
    #[test]
    fn the_standing_list_bar_follows_the_configured_min_honor_kills() {
        // The shipped default is the upstream `HONOR_STANDING_MIN_KILL`, inclusive at the bar.
        assert!(!qualifies_for_standing(14, MIN_HONOR_KILLS));
        assert!(qualifies_for_standing(15, MIN_HONOR_KILLS));

        // A realm that lowers the bar to 5 admits a five-kill week that the default rejects.
        assert!(qualifies_for_standing(5, 5));
        assert!(!qualifies_for_standing(5, MIN_HONOR_KILLS));

        // …and one that raises it to 50 rejects a fifteen-kill week the default admits.
        assert!(!qualifies_for_standing(15, 50));

        // A configured `0` is clamped up to `1`: no kills is still no standing.
        assert!(!qualifies_for_standing(0, 0));
        assert!(qualifies_for_standing(1, 0));
    }

    #[test]
    fn awarding_honor_accumulates_weekly_cp_and_kills() {
        // Arrange
        let mut honor = HonorState::default();

        // Act: an honorable kill, then a no-kill objective award.
        honor.award(50.0, false, true);
        honor.award(199.0, false, false);

        // Assert
        assert!(approx(honor.this_week_cp, 249.0));
        assert_eq!(honor.lifetime_hk, 1);
        assert_eq!(honor.today_hk, 1);
        assert_eq!(honor.this_week_kills, 1);
    }

    #[test]
    fn a_dishonorable_kill_subtracts_stored_rp_immediately() {
        // Arrange: a character with some standing.
        let mut honor = HonorState {
            stored_rp: 100.0,
            ..HonorState::default()
        };

        // Act
        honor.award(40.0, true, true);

        // Assert: RP dropped, dishonorable kill counted, weekly CP untouched.
        assert!(approx(honor.stored_rp, 60.0));
        assert_eq!(honor.lifetime_dk, 1);
        assert!(approx(honor.this_week_cp, 0.0));
    }

    #[test]
    fn highest_rank_climbs_but_never_falls() {
        // Arrange: a character who has earned a solid positive standing.
        let mut honor = HonorState {
            stored_rp: 7000.0,
            ..HonorState::default()
        };

        // Act: reconcile the peak, then suffer a decay back toward a lower rank.
        honor.raise_highest();
        let peak = honor.highest_rank;
        honor.stored_rp = 2500.0;
        honor.raise_highest();

        // Assert: the peak was recorded, the decayed current rank sits below it, and the stored
        // highest does not follow the rank down.
        assert!(peak > 0);
        assert!(honor.highest_rank_info().visual_rank > 0);
        assert!(honor.rank().rank < peak);
        assert_eq!(honor.highest_rank, peak);
        assert_eq!(honor.highest_rank_info().rank, peak);
    }

    #[test]
    fn zero_rank_points_is_no_standing() {
        let rank = calculate_honor_rank(0.0);
        assert_eq!(rank.rank, 0);
        assert_eq!(rank.visual_rank, 0);
        assert!(rank.positive);
    }

    #[test]
    fn the_first_positive_rank_starts_above_the_negative_band() {
        // < 2000 RP positive → the first positive slot (NEGATIVE_COUNT + 1 = 5), visual rank 1.
        let rank = calculate_honor_rank(1000.0);
        assert_eq!(rank.rank, 5);
        assert_eq!(rank.visual_rank, 1);
        assert!(rank.positive);
    }

    #[test]
    fn the_top_positive_rank_caps_at_visual_fourteen() {
        // Well past the top breakpoint → the highest rank slot (18), visual rank 14.
        let rank = calculate_honor_rank(1_000_000.0);
        assert_eq!(rank.rank, 18);
        assert_eq!(rank.visual_rank, 14);
    }

    #[test]
    fn negative_rank_points_give_a_dishonorable_standing() {
        let rank = calculate_honor_rank(-1000.0);
        assert!(!rank.positive);
        assert!(rank.visual_rank < 0);
    }

    #[test]
    fn dishonorable_points_scale_with_level_and_cap_at_one_hundred() {
        assert!(approx(dishonorable_kill_points(20), 10.0));
        assert!(dishonorable_kill_points(40) > 10.0);
        assert!(approx(dishonorable_kill_points(80), 100.0), "capped at 100");
    }

    #[test]
    fn a_first_kill_is_worth_more_than_a_repeat_kill() {
        let first = honorable_kill_points(60, 1000.0, 60, 1000.0, 5, 0, 1);
        let tenth = honorable_kill_points(60, 1000.0, 60, 1000.0, 5, 9, 1);
        assert!(first > tenth, "diminishing returns on repeat kills");
        // The reward is split across the group, integer-truncated like the C++ integer division.
        let solo = honorable_kill_points(60, 1000.0, 60, 1000.0, 5, 0, 1);
        let grouped = honorable_kill_points(60, 1000.0, 60, 1000.0, 5, 0, 5);
        assert!(approx(grouped, (solo / 5.0).trunc()));
    }

    #[test]
    fn the_group_split_truncates_the_per_member_remainder() {
        // A 1-member award is the truncated cap; the 3-member share drops the fractional CP, so the
        // per-member value is an integer (matching `(honor_points <= 400 ? honor_points : 400) /
        // groupsize` in C++ integer arithmetic), not `solo / 3.0`.
        let solo = honorable_kill_points(60, 1000.0, 60, 1000.0, 5, 0, 1);
        let grouped = honorable_kill_points(60, 1000.0, 60, 1000.0, 5, 0, 3);
        assert!(
            approx(grouped, grouped.trunc()),
            "the share has no fractional CP"
        );
        assert!(approx(grouped, (solo / 3.0).trunc()));
    }

    #[test]
    fn the_honor_bar_uses_the_negative_scale_for_a_dishonorable_standing() {
        // A below-zero (dishonorable) standing must take the `-255` branch + int8 wrap rather than
        // the positive-only formula — exercising it must not panic and must stay a valid byte.
        let dishonor = HonorState {
            stored_rp: -1000.0,
            ..Default::default()
        };
        let _bar = dishonor.rank_bar();
        // Within a positive rank the bar is monotonic in stored RP.
        let low = HonorState {
            stored_rp: 100.0,
            ..Default::default()
        };
        let high = HonorState {
            stored_rp: 1500.0,
            ..Default::default()
        };
        assert!(high.rank_bar() >= low.rank_bar() || high.rank() != low.rank());
    }

    /// The signedness is pinned in `wire::server::honor`; this checks only that a dishonorable
    /// award reaches it already negated.
    #[test]
    fn a_dishonorable_award_reaches_the_builder_negated() {
        let (_, body) = pvp_credit(-100, 0x1122_3344_5566_7788, 7);
        assert_eq!(body.get(..4), Some(&(-100_i32).to_le_bytes()[..]));
    }

    #[test]
    fn the_honor_day_turns_over_at_local_midnight_not_utc() {
        // 2026-12-06 00:30 UTC is still 2026-12-05 18:30 in US Central (UTC-6).
        let utc_half_past_midnight = 1_796_517_000;
        let central = -6 * 3600;
        assert_eq!(
            local_day_number_at_offset(utc_half_past_midnight, central) + 1,
            local_day_number_at_offset(utc_half_past_midnight, 0),
            "Central is still on the previous day"
        );
        // 06:30 UTC = 00:30 Central: both on the new day.
        assert_eq!(
            local_day_number_at_offset(utc_half_past_midnight + 6 * 3600, central),
            local_day_number_at_offset(utc_half_past_midnight, 0)
        );
    }
}
