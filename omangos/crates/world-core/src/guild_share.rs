//! Guild-share deficit aggregation types, ported from the playerbot `GuildValues` cross-member
//! deficit (`CountGuildFinishedItemDeficit` / `CountGuildFinishedItemDeficits`).
//!
//! A guild's GINFO publishes a `Share:` list — a per-role quota of materials each member should
//! hold. The deficit of a shared item is the shortfall summed over every online member the entry
//! applies to: `Σ max(0, amount − has)`. In the C++ server `Guild::BroadcastWorker` walks every
//! online member synchronously; here online members are scattered across map tasks, so the world
//! loop is the aggregation point: each map reports its resident guild members' role + counts (see
//! [`GuildMemberReport`]), and the world loop sums the deficit over [`share_entry_matches`]-matching
//! members ([`compute_guild_deficits`]). The parser that produces the share list lives in the
//! playerbot crate (`guild_values::parse_guild_share_list`); a bot publishes the parsed entries to
//! the world loop, which converts them to these world-core PODs at the seam boundary.

use std::collections::HashMap;

/// Which guild members a `Share:` entry's quota applies to. upstream: `enum class GuildShareFilter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuildShareFilter {
    /// Members of the entry's `player_class`.
    Class,
    /// Every member.
    All,
    /// Non-ranged (melee) members.
    Melee,
    /// Ranged members.
    Ranged,
    /// Tanks.
    Tank,
    /// Damage dealers (non-tank, non-heal).
    Dps,
    /// Healers.
    Heal,
}

/// One parsed `Share:` entry: a quota of `amount` × `item_id` for the members `filter` (and, for
/// [`GuildShareFilter::Class`], `player_class`) selects. The world-core mirror of the playerbot
/// crate's `guild_values::GuildShareItemEntry`, carried across the bot→world seam. upstream:
/// `struct GuildShareItemEntry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuildShareEntry {
    /// Which members the quota applies to.
    pub filter: GuildShareFilter,
    /// The class id for a [`GuildShareFilter::Class`] entry (`0` otherwise).
    pub player_class: u8,
    /// The shared item id.
    pub item_id: u32,
    /// How many of `item_id` the guild wants each matching member to hold.
    pub amount: u32,
}

/// The role facts a map reports about an online guild member, so the world loop can apply a
/// [`GuildShareEntry`]'s role filter. A real player (`has_bot_ai == false`) matches any role filter
/// unconditionally, so its role bits are ignored. Roles are the vanilla class-capability heuristic
/// (vanilla has no server-side spec), the same proxy the bot group logic keys off. upstream: the
/// `PlayerbotAI::IsTank`/`IsHeal`/`IsRanged` checks in `GuildShareItemEntry::MatchesPlayer`.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy)]
pub struct GuildMemberRole {
    /// Whether the member is bot-controlled (a real player matches any role filter).
    pub has_bot_ai: bool,
    /// Whether the member's class can tank.
    pub is_tank: bool,
    /// Whether the member's class can heal.
    pub is_heal: bool,
    /// Whether the member fights at range.
    pub is_ranged: bool,
}

/// One online guild member's contribution to the deficit, reported by the map it occupies: its
/// class, role facts, and how many of each tracked share item it holds. upstream: the per-member
/// body of `Guild::BroadcastWorker`'s deficit worker.
#[derive(Debug, Clone)]
pub struct GuildMemberReport {
    /// The member's class id.
    pub class: u8,
    /// The member's role facts (for the role filters).
    pub role: GuildMemberRole,
    /// How many of each tracked share item the member holds (`item_id` → count).
    pub counts: HashMap<u32, u32>,
}

/// Whether `entry`'s filter selects a member of `class` with role `role`. A real player
/// (`role.has_bot_ai == false`) matches any role filter unconditionally — only the explicit class
/// filter is checked for them. Mirrors the playerbot crate's `guild_values::matches_player`
/// (the two stay in sync; both port `GuildShareItemEntry::MatchesPlayer`).
#[must_use]
pub fn share_entry_matches(entry: &GuildShareEntry, class: u8, role: GuildMemberRole) -> bool {
    match entry.filter {
        GuildShareFilter::Class => class == entry.player_class,
        GuildShareFilter::All => true,
        GuildShareFilter::Melee => !role.has_bot_ai || !role.is_ranged,
        GuildShareFilter::Ranged => !role.has_bot_ai || role.is_ranged,
        GuildShareFilter::Tank => !role.has_bot_ai || role.is_tank,
        GuildShareFilter::Dps => !role.has_bot_ai || (!role.is_tank && !role.is_heal),
        GuildShareFilter::Heal => !role.has_bot_ai || role.is_heal,
    }
}

/// Compute each shared item's guild-wide deficit from the share list and the per-member reports
/// gathered across all maps. For every member, the first share entry whose item the member is
/// reported to track *and* whose filter matches the member contributes `max(0, amount − has)` to
/// that item's deficit — mirroring the C++ worker's per-member `break` after the first matching
/// entry. Items with no shortfall are omitted. upstream: `CountGuildFinishedItemDeficits`.
#[must_use]
pub fn compute_guild_deficits(
    share_list: &[GuildShareEntry],
    members: impl IntoIterator<Item = GuildMemberReport>,
) -> HashMap<u32, u32> {
    let mut deficits: HashMap<u32, u32> = HashMap::new();
    for member in members {
        for entry in share_list {
            if !member.counts.contains_key(&entry.item_id) {
                continue;
            }
            if !share_entry_matches(entry, member.class, member.role) {
                continue;
            }
            let has = member.counts.get(&entry.item_id).copied().unwrap_or(0);
            if has < entry.amount {
                *deficits.entry(entry.item_id).or_insert(0) += entry.amount - has;
            }
            break;
        }
    }
    deficits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bot member's role facts (`has_bot_ai == true`).
    fn bot(is_tank: bool, is_heal: bool, is_ranged: bool) -> GuildMemberRole {
        GuildMemberRole {
            has_bot_ai: true,
            is_tank,
            is_heal,
            is_ranged,
        }
    }

    /// A real player's role facts (`has_bot_ai == false`; role bits ignored by the filters).
    fn real() -> GuildMemberRole {
        GuildMemberRole {
            has_bot_ai: false,
            is_tank: false,
            is_heal: false,
            is_ranged: false,
        }
    }

    fn entry(
        filter: GuildShareFilter,
        player_class: u8,
        item_id: u32,
        amount: u32,
    ) -> GuildShareEntry {
        GuildShareEntry {
            filter,
            player_class,
            item_id,
            amount,
        }
    }

    fn report(class: u8, role: GuildMemberRole, counts: &[(u32, u32)]) -> GuildMemberReport {
        GuildMemberReport {
            class,
            role,
            counts: counts.iter().copied().collect(),
        }
    }

    #[test]
    fn a_real_player_matches_any_role_filter() {
        // Arrange
        let heal = entry(GuildShareFilter::Heal, 0, 100, 10);
        let ranged = entry(GuildShareFilter::Ranged, 0, 100, 10);

        // Act / Assert
        assert!(share_entry_matches(&heal, 1, real()));
        assert!(share_entry_matches(&ranged, 1, real()));
    }

    #[test]
    fn a_bot_matches_only_its_role() {
        // Arrange
        let melee_tank = bot(true, false, false);
        let heal = entry(GuildShareFilter::Heal, 0, 100, 10);
        let tank = entry(GuildShareFilter::Tank, 0, 100, 10);

        // Act / Assert
        assert!(!share_entry_matches(&heal, 1, melee_tank));
        assert!(share_entry_matches(&tank, 1, melee_tank));
    }

    #[test]
    fn deficit_sums_the_shortfall_over_matching_members() {
        // Arrange: two members want 10 of item 100; one holds 4, the other holds 12 (no shortfall).
        let share = vec![entry(GuildShareFilter::All, 0, 100, 10)];
        let members = vec![
            report(1, bot(false, false, false), &[(100, 4)]),
            report(2, bot(false, false, false), &[(100, 12)]),
        ];

        // Act
        let deficits = compute_guild_deficits(&share, members);

        // Assert: only the 6-short member contributes.
        assert_eq!(deficits.get(&100), Some(&6));
    }

    #[test]
    fn a_member_the_filter_excludes_does_not_contribute() {
        // Arrange: a Heal-filter entry; a bot that cannot heal is excluded even though it is short.
        let share = vec![entry(GuildShareFilter::Heal, 0, 100, 10)];
        let members = vec![report(1, bot(true, false, false), &[(100, 0)])];

        // Act
        let deficits = compute_guild_deficits(&share, members);

        // Assert
        assert!(deficits.is_empty());
    }

    #[test]
    fn only_the_first_matching_entry_counts_per_member() {
        // Arrange: two entries for the same item; the per-member break takes the first match only.
        let share = vec![
            entry(GuildShareFilter::All, 0, 100, 5),
            entry(GuildShareFilter::All, 0, 100, 50),
        ];
        let members = vec![report(1, bot(false, false, false), &[(100, 0)])];

        // Act
        let deficits = compute_guild_deficits(&share, members);

        // Assert: the first entry (amount 5) is used, not the second (amount 50).
        assert_eq!(deficits.get(&100), Some(&5));
    }
}
