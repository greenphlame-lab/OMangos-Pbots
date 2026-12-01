//! Guild/group population preferences ported from upstream `PlayerbotAI`.
//!
//! Each random bot has a *stable* preferred guild size and grouping disposition, derived
//! deterministically from its guid so the choice is fixed per character (a bot doesn't flip-flop
//! between solo and massive every tick). These preferences gate the guild-population behaviour:
//! whether a bot forms a guild, who it invites, and when it leaves an over-large one.
//!
//! upstream: `PlayerbotAI::GetFixedBotNumber` / `GetGuilderType` / `GetGrouperType` /
//! `GetMaxPreferedGuildSize` (vanilla = `MANGOSBOT_ZERO`).

/// Seed for the grouping-disposition draw. upstream: `BotTypeNumber::GROUPER_TYPE_NUMBER`.
const GROUPER_TYPE_NUMBER: u32 = 2;
/// Seed for the guild-size draw. upstream: `BotTypeNumber::GUILDER_TYPE_NUMBER`.
const GUILDER_TYPE_NUMBER: u32 = 3;

/// The first output of a `std::mt19937` (32-bit Mersenne Twister) seeded with `seed`. upstream:
/// `std::mt19937 rng(seedNumber); rng()` in `GetFixedBotNumber` — the C++ relies on the exact MT
/// sequence, so this reproduces the canonical algorithm bit-for-bit.
#[expect(
    clippy::indexing_slicing,
    reason = "the canonical MT19937 state recurrence indexes a fixed [u32; 624] by construction"
)]
fn mt19937_first_output(seed: u32) -> u32 {
    /// MT19937 word count.
    const N: usize = 624;
    /// Twist boundary.
    const M: usize = 397;
    /// Most-significant-bit mask.
    const UPPER: u32 = 0x8000_0000;
    /// Lower bits mask.
    const LOWER: u32 = 0x7fff_ffff;
    /// Twist XOR constant.
    const MATRIX_A: u32 = 0x9908_b0df;

    // Seed the state (the standard `init_genrand`).
    let mut mt = [0u32; N];
    mt[0] = seed;
    for i in 1..N {
        let prev = mt[i - 1];
        mt[i] = 1_812_433_253u32
            .wrapping_mul(prev ^ (prev >> 30))
            .wrapping_add(u32::try_from(i).unwrap_or(0));
    }

    // Generate the first word: twist the whole state once, then temper word 0.
    // Only word 0 is needed, but the twist must run over the words it depends on.
    let y0 = (mt[0] & UPPER) | (mt[1] & LOWER);
    let mut x = mt[M] ^ (y0 >> 1);
    if y0 & 1 != 0 {
        x ^= MATRIX_A;
    }

    // Tempering.
    x ^= x >> 11;
    x ^= (x << 7) & 0x9d2c_5680;
    x ^= (x << 15) & 0xefc6_0000;
    x ^= x >> 18;
    x
}

/// A per-bot number in `0..=max_num`, fixed for the life of the character (derived from its guid).
/// `cyclePerMin` is always 0 for the population draws, so this is the non-cycling form. upstream:
/// `PlayerbotAI::GetFixedBotNumber(typeNumber, maxNum, 0)`.
fn fixed_bot_number(type_number: u32, max_num: u32, guid_low: u32) -> u32 {
    let randnum = mt19937_first_output(type_number).wrapping_add(guid_low);
    randnum % (max_num + 1)
}

/// A bot's preferred guild size — both the disposition and (via its numeric value) the member count
/// it caps a guild at. upstream: `enum class GuilderType` (vanilla values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuilderType {
    /// Never wants a guild (only when masterless).
    Solo = 0,
    /// Up to ~30 members.
    Tiny = 30,
    /// Up to ~50 members.
    Small = 50,
    /// Up to ~70 members.
    Medium = 70,
    /// Up to ~120 members.
    Large = 120,
    /// Up to ~250 members.
    Massive = 250,
}

/// A bot's grouping disposition — whether it stays solo, joins groups, leads groups of a given size,
/// or seeks raids. upstream: `enum class GrouperType` (vanilla = `MANGOSBOT_ZERO` values).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrouperType {
    /// Stays solo (only when masterless).
    Solo = 0,
    /// Joins groups but doesn't lead.
    Member = 1,
    /// Leads a group of up to 2.
    Leader2 = 2,
    /// Leads a group of up to 3.
    Leader3 = 3,
    /// Leads a group of up to 4.
    Leader4 = 4,
    /// Leads a group of up to 5.
    Leader5 = 5,
    /// Seeks a 20-player raid (vanilla `RAIDER_20`).
    Raider20 = 20,
    /// Seeks the largest raid (vanilla `RAIDER_MAX` = 40).
    RaiderMax = 40,
}

/// The bot's stable preferred guild size. A masterless bot that draws low (< 20%) is solo; otherwise
/// the draw maps onto the tiny→massive bands. upstream: `PlayerbotAI::GetGuilderType` (without the
/// manual `guilder override`, which isn't modelled in the Rust port).
#[must_use]
pub fn guilder_type(guid_low: u32, has_real_player_master: bool) -> GuilderType {
    let n = fixed_bot_number(GUILDER_TYPE_NUMBER, 100, guid_low);
    if n < 20 && !has_real_player_master {
        GuilderType::Solo
    } else if n < 30 {
        GuilderType::Tiny
    } else if n < 40 {
        GuilderType::Small
    } else if n < 60 {
        GuilderType::Medium
    } else if n < 80 {
        GuilderType::Large
    } else {
        GuilderType::Massive
    }
}

/// The bot's stable grouping disposition. The leader/raider bands have level floors (a low-level bot
/// can't lead a large group or raid). `raid_nearby` widens the draw range to admit raiders. upstream:
/// `PlayerbotAI::GetGrouperType` (vanilla; without the manual `grouper override`).
#[must_use]
pub fn grouper_type(
    guid_low: u32,
    level: u32,
    has_real_player_master: bool,
    raid_nearby: bool,
) -> GrouperType {
    // Bots never autonomously group with each other: a bot only ever groups when a *human* invites it
    // (accepted via `AcceptGroupInvite`). Left to itself it stays Solo and roams the world (grind /
    // travel) instead of forming aimless bot-only parties — which, at a crowded hub, paired idle
    // neighbours into groups that then froze on mutual FollowLeader (being in any party disables the
    // autonomous BDI gate). Only a bot already serving a real player takes a leader/member/raider role,
    // to coordinate within that human's party. upstream let random bots self-organise; disabled here.
    if !has_real_player_master {
        return GrouperType::Solo;
    }
    let max_group = if raid_nearby { 100 } else { 95 };
    let n = fixed_bot_number(GROUPER_TYPE_NUMBER, max_group, guid_low);
    if n < 75 {
        GrouperType::Member
    } else if n < 80 || level < 3 {
        GrouperType::Leader2
    } else if n < 85 || level < 5 {
        GrouperType::Leader3
    } else if n < 90 || level < 7 {
        GrouperType::Leader4
    } else if n <= 95 || level < 9 {
        GrouperType::Leader5
    } else if n <= 97 {
        GrouperType::Raider20
    } else {
        GrouperType::RaiderMax
    }
}

/// The bot's own guild membership facts that scale its preferred size down by seniority. upstream:
/// the `Guild::GetRanksSize` / `MemberSlot::RankId` reads in `GetMaxPreferedGuildSize`.
#[derive(Debug, Clone, Copy)]
pub struct GuildRankFacts {
    /// The number of ranks in the guild (`Guild::GetRanksSize` = lowest rank id + 1).
    pub rank_count: u32,
    /// The bot's own rank id (`0` = guild master).
    pub bot_rank: u32,
}

/// The maximum guild size this bot prefers: its [`GuilderType`] value, scaled down by how junior it
/// is in its current guild (a more junior member tolerates a smaller guild). A guildless bot, or the
/// guild master, gets the full size. upstream: `PlayerbotAI::GetMaxPreferedGuildSize`.
#[must_use]
pub fn max_preferred_guild_size(guilder: GuilderType, guild: Option<GuildRankFacts>) -> u32 {
    let max_size = guilder as u32;
    match guild {
        // Guildless or guild master (rank 0) → the full preferred size.
        None => max_size,
        Some(facts) if facts.bot_rank == 0 || facts.rank_count == 0 => max_size,
        Some(facts) => {
            // A junior rank shaves up to 20% off (rank/rank_count of a 20-point penalty).
            let member_mod = (facts.bot_rank * 20) / facts.rank_count;
            (max_size * (100 - member_mod)) / 100
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mt19937_matches_the_canonical_first_output() {
        // The well-known reference vector: std::mt19937 seeded with the default 5489 yields
        // 3499211612 as its first output.
        assert_eq!(mt19937_first_output(5489), 3_499_211_612);
    }

    #[test]
    fn fixed_bot_number_is_stable_and_bounded() {
        // Deterministic per (type, guid) and always within 0..=max.
        let a = fixed_bot_number(GUILDER_TYPE_NUMBER, 100, 12345);
        assert_eq!(a, fixed_bot_number(GUILDER_TYPE_NUMBER, 100, 12345));
        assert!(a <= 100);
        // Adjacent guids land in different buckets (the +guid_low term).
        let b = fixed_bot_number(GUILDER_TYPE_NUMBER, 100, 12346);
        assert_eq!(b, (a + 1) % 101);
    }

    #[test]
    fn a_masterless_low_draw_is_solo_but_a_mastered_one_is_not() {
        // Find a guid whose guilder draw is < 20.
        let guid = (0..1000)
            .find(|&g| fixed_bot_number(GUILDER_TYPE_NUMBER, 100, g) < 20)
            .expect("a low draw exists");
        assert_eq!(guilder_type(guid, false), GuilderType::Solo);
        // The same draw with a real master is never solo (it falls through to a size band).
        assert_ne!(guilder_type(guid, true), GuilderType::Solo);
    }

    #[test]
    fn guilder_bands_map_the_draw_ranges() {
        // Drive each band by choosing a guid whose draw lands in it (with a master so the <20 SOLO
        // short-circuit never fires — isolating the band arithmetic).
        let band = |lo: u32, hi: u32| {
            let guid = (0..2000)
                .find(|&g| {
                    let n = fixed_bot_number(GUILDER_TYPE_NUMBER, 100, g);
                    n >= lo && n < hi
                })
                .expect("a draw in range exists");
            guilder_type(guid, true)
        };
        assert_eq!(band(0, 20), GuilderType::Tiny); // <20 with a master → Tiny band
        assert_eq!(band(20, 30), GuilderType::Tiny);
        assert_eq!(band(30, 40), GuilderType::Small);
        assert_eq!(band(40, 60), GuilderType::Medium);
        assert_eq!(band(60, 80), GuilderType::Large);
        assert_eq!(band(80, 101), GuilderType::Massive);
    }

    #[test]
    fn max_preferred_size_scales_down_for_junior_ranks() {
        // Guildless → full size.
        assert_eq!(max_preferred_guild_size(GuilderType::Massive, None), 250);
        // Guild master (rank 0) → full size.
        let gm = GuildRankFacts {
            rank_count: 5,
            bot_rank: 0,
        };
        assert_eq!(
            max_preferred_guild_size(GuilderType::Massive, Some(gm)),
            250
        );
        // The most junior rank (4 of 5) shaves (4*20/5)=16% off: 250 * 84 / 100 = 210.
        let junior = GuildRankFacts {
            rank_count: 5,
            bot_rank: 4,
        };
        assert_eq!(
            max_preferred_guild_size(GuilderType::Massive, Some(junior)),
            210
        );
    }

    #[test]
    fn grouper_low_level_bots_cannot_lead_large_or_raid() {
        // A high draw at level 1 is forced down to the smallest leader band by the level floors.
        let guid = (0..3000)
            .find(|&g| fixed_bot_number(GROUPER_TYPE_NUMBER, 95, g) >= 90)
            .expect("a high draw exists");
        assert_eq!(grouper_type(guid, 1, true, false), GrouperType::Leader2);
        // The same bot at a high level reaches a leader/raider band.
        assert_ne!(grouper_type(guid, 60, true, false), GrouperType::Leader2);
    }
}
