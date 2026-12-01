//! In-game bug reports filed by the custom `BugReport` client addon.
//!
//! A 1.12.1 Lua sandbox has no networking, so the addon can't reach the web portal directly. Instead
//! it ships a short, typed report over the game chat channel (a whisper to a reserved sentinel name),
//! and the world server harvests the debugging context it authoritatively knows about the reporter
//! before writing the row into the shared `support.bug_report` table.
//!
//! This module owns two pure pieces: the wire format the addon speaks ([`parse`]) and the metadata
//! snapshot ([`harvest`]). The map task ([`crate::world`]) owns the impure parts — the per-account
//! cooldown, resolving the reporter's current target, and the persist write.

use crate::entities::{PLAYER_FLAGS_GHOST, Player};
use serde::Serialize;
use std::borrow::Cow;

/// Marker the addon prefixes onto every payload, so a report is recognisable regardless of transport
/// (a `SendAddonMessage` prefix or the whisper fallback's inline marker).
pub const ADDON_MARKER: &str = "OMBUG";

/// Reserved character name the addon whispers its reports to. No real character can hold this name,
/// so a whisper targeting it is unambiguously a bug report and never a real conversation.
pub const SENTINEL_NAME: &str = "OMBugReport";

/// Hard cap on the free-text description, mirroring the addon's own `EditBox:SetMaxLetters`. Counts
/// characters (not bytes) so a multibyte tail is never split.
const MAX_CONTENT_CHARS: usize = 200;

/// `UNIT_FLAG_IN_COMBAT` (`UNIT_FIELD_FLAGS`). upstream: Unit.h.
const UNIT_FLAG_IN_COMBAT: u32 = 0x0008_0000;

/// A parsed addon report: the chosen category and the (already length-capped) free-text description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonReport {
    /// The dropdown selection, `1..=12` (see [`category`]).
    pub typecode: u8,
    /// The player's description, trimmed and capped to [`MAX_CONTENT_CHARS`].
    pub content: String,
}

/// The human-readable category label for a dropdown `typecode`, or `None` for an out-of-range code.
/// The order matches the addon's dropdown.
#[must_use]
pub fn category(typecode: u8) -> Option<&'static str> {
    Some(match typecode {
        1 => "Quest",
        2 => "Creature / NPC",
        3 => "Item",
        4 => "Spell / Aura",
        5 => "Loot / Vendor / Economy",
        6 => "Movement / Pathing / Nav",
        7 => "Text / Localization",
        8 => "Client crash / UI",
        9 => "Suggestion / Feedback",
        10 => "Instance / Dungeon / Raid",
        11 => "Other",
        // Appended rather than slotted in before "Other": the typecode is positional, so inserting
        // would make an un-updated addon's "Other" arrive as a bot report.
        12 => "Bot",
        _ => return None,
    })
}

/// Whether a `typecode` is a suggestion rather than a bug (only `Suggestion / Feedback`). Drives the
/// existing `support.bug_report.suggestion` flag.
#[must_use]
pub fn is_suggestion(typecode: u8) -> bool {
    typecode == 9
}

/// Recognises and parses an incoming chat message as a bug report, or `None` if it isn't one.
///
/// A message counts as a report when it carries the [`ADDON_MARKER`] prefix *or* is a whisper to
/// [`SENTINEL_NAME`]. The body is `v1|<typecode>|<description>`; an unknown version, an out-of-range
/// typecode, or an empty description all reject.
#[must_use]
pub fn parse(target: &str, message: &str) -> Option<AddonReport> {
    // The addon doubles every '|' to '||' so the client's chat escape validator accepts the payload
    // (a lone '|' is an invalid escape code and blocks the send). Collapse them back before parsing.
    // Idempotent: a message that already carries single pipes has no '||' to collapse, so this
    // borrows without allocating.
    let collapsed: Cow<str> = if message.contains("||") {
        Cow::Owned(message.replace("||", "|"))
    } else {
        Cow::Borrowed(message)
    };
    let message: &str = &collapsed;

    let marked = strip_marker(message);
    if marked.is_none() && !target.eq_ignore_ascii_case(SENTINEL_NAME) {
        return None;
    }
    let body = marked.unwrap_or(message);

    let mut parts = body.splitn(3, '|');
    if parts.next()? != "v1" {
        return None;
    }
    let typecode: u8 = parts.next()?.trim().parse().ok()?;
    category(typecode)?;
    let content = parts.next().unwrap_or("").trim();
    if content.is_empty() {
        return None;
    }
    Some(AddonReport {
        typecode,
        content: content.chars().take(MAX_CONTENT_CHARS).collect(),
    })
}

/// Strips the `OMBUG` marker (tab- or space-separated, as `SendAddonMessage` and the whisper fallback
/// respectively deliver it) from the front of `message`, returning the remaining body.
fn strip_marker(message: &str) -> Option<&str> {
    let rest = message.strip_prefix(ADDON_MARKER)?;
    Some(
        rest.strip_prefix('\t')
            .or_else(|| rest.strip_prefix(' '))
            .or_else(|| rest.strip_prefix('|'))
            .unwrap_or(rest),
    )
}

/// A snapshot of the reporter's current target, resolved by the map task from its selection map.
#[derive(Debug, Clone)]
pub struct TargetSnapshot {
    /// The target's raw object guid.
    pub guid: u64,
    /// Template entry (`0` for a player target).
    pub entry: u32,
    /// `"creature"`, `"player"`, or `"gameobject"`.
    pub kind: &'static str,
    /// Display/template name (empty when unavailable, e.g. a game object).
    pub name: String,
    /// Current health (`0` for a game object).
    pub health: u32,
    /// Maximum health (`0` for a game object).
    pub max_health: u32,
}

/// The full context snapshot, serialized into the report's `metadata` jsonb. Typed (rather than the
/// `json!` macro, whose expansion trips the workspace `.unwrap()` ban) and borrowed from the live
/// `Player`/[`TargetSnapshot`] so the harvest allocates nothing beyond the final string.
#[derive(Serialize)]
struct Metadata<'a> {
    character: Character<'a>,
    realm_id: u32,
    /// The revision the server was built from, stamped at harvest.
    ///
    /// `realm.uptime` carries the same string, but it keeps ONE row per realm and overwrites it on
    /// every restart — so by the time a report is triaged, the build it was filed against is gone.
    /// Recording it on the report is what makes "already fixed, not yet deployed" distinguishable
    /// from "the fix does not work", which is otherwise the same observation.
    server_build: &'static str,
    location: Location,
    state: LiveState,
    target: Option<Target<'a>>,
    quests: Vec<QuestProgress>,
    completed_quest_count: usize,
    inventory: Vec<InventorySlot>,
}

#[derive(Serialize)]
struct Character<'a> {
    guid: u32,
    name: &'a str,
    account_id: u32,
    race: u8,
    class: u8,
    gender: u8,
    level: u8,
    xp: u32,
    next_level_xp: u32,
    money_copper: u32,
    gm_level: u8,
    client_build: u32,
    total_played_secs: u32,
    guild_id: u32,
}

#[derive(Serialize)]
struct Location {
    map: u32,
    zone: u32,
    x: f32,
    y: f32,
    z: f32,
    orientation: f32,
    instance_id: Option<u32>,
    on_transport: bool,
}

#[derive(Serialize)]
struct LiveState {
    health: u32,
    max_health: u32,
    power: u32,
    max_power: u32,
    in_combat: bool,
    is_ghost: bool,
    resting: bool,
    stand_state: u8,
    shapeshift_form: u8,
    drunk: u16,
}

#[derive(Serialize)]
struct Target<'a> {
    guid: u64,
    entry: u32,
    kind: &'a str,
    name: &'a str,
    health: u32,
    max_health: u32,
}

#[derive(Serialize)]
struct QuestProgress {
    quest: u32,
    status: u8,
    counts: [u8; 4],
    fail_at: i64,
}

/// One carried or equipped item, captured for triaging item/loot/economy reports. Compact: the
/// template entry and where it sits, plus the fields that most often matter to a repro (stack size,
/// wear, and enchant). `bag == 255` is the built-in slots (equipment + backpack); any other `bag` is
/// an equipped container.
#[derive(Serialize)]
struct InventorySlot {
    guid: u32,
    entry: u32,
    bag: u8,
    slot: u8,
    count: u32,
    durability: u32,
    max_durability: u32,
    perm_enchant: u32,
}

/// Builds the server-authoritative context snapshot for a report: who filed it, where they stood,
/// their live state, what they had targeted, their quest log, and their inventory. Pure — the map
/// task passes in the already-resolved `player`, `realm_id`, and optional `target`. Returns the
/// serialized JSON object (an empty `"{}"` in the impossible event serialization fails).
#[must_use]
pub fn harvest(player: &Player, realm_id: u32, target: Option<&TargetSnapshot>) -> String {
    let pos = player.position;
    let meta = Metadata {
        character: Character {
            guid: player.guid.counter(),
            name: &player.name,
            account_id: player.account_id,
            race: player.race,
            class: player.class,
            gender: player.gender,
            level: player.level,
            xp: player.xp,
            next_level_xp: player.next_level_xp,
            money_copper: player.money,
            gm_level: player.gm_level,
            client_build: player.client_build,
            total_played_secs: player.total_played,
            guild_id: player.guild_id,
        },
        realm_id,
        server_build: shared::build_info::GIT_SHA,
        location: Location {
            map: pos.map,
            zone: pos.zone,
            x: pos.x,
            y: pos.y,
            z: pos.z,
            orientation: pos.orientation,
            instance_id: player.instance_id,
            on_transport: player.aboard.is_some(),
        },
        state: LiveState {
            health: player.health,
            max_health: player.max_health,
            power: player.power,
            max_power: player.max_power,
            in_combat: player.unit_flags & UNIT_FLAG_IN_COMBAT != 0,
            is_ghost: player.player_flags & PLAYER_FLAGS_GHOST != 0,
            resting: player.rest_source != 0,
            stand_state: player.stand_state,
            shapeshift_form: player.shapeshift_form,
            drunk: player.drunk,
        },
        target: target.map(|t| Target {
            guid: t.guid,
            entry: t.entry,
            kind: t.kind,
            name: &t.name,
            health: t.health,
            max_health: t.max_health,
        }),
        quests: player
            .quest_log
            .iter()
            .map(|q| QuestProgress {
                quest: q.quest,
                status: q.status,
                counts: q.counts,
                fail_at: q.fail_at,
            })
            .collect(),
        completed_quest_count: player.completed_quests.len(),
        inventory: player
            .items
            .iter()
            .map(|item| InventorySlot {
                guid: item.guid.counter(),
                entry: item.entry,
                bag: item.bag,
                slot: item.slot,
                count: item.count,
                durability: item.durability,
                max_durability: item.max_durability,
                perm_enchant: item.perm_enchant,
            })
            .collect(),
    };
    serde_json::to_string(&meta).unwrap_or_else(|_| "{}".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_marked_report() {
        // Arrange
        let msg = "OMBUG|v1|1|the quest turn-in did nothing";

        // Act
        let report = parse("someone", msg);

        // Assert
        assert_eq!(
            report,
            Some(AddonReport {
                typecode: 1,
                content: "the quest turn-in did nothing".to_owned(),
            })
        );
    }

    #[test]
    fn parses_a_sentinel_whisper_without_marker() {
        // Arrange
        let body = "v1|10|something odd happened";

        // Act
        let report = parse(SENTINEL_NAME, body);

        // Assert
        assert_eq!(report.map(|r| r.typecode), Some(10));
    }

    #[test]
    fn rejects_a_plain_whisper() {
        // Act
        let report = parse("Thrall", "v1|1|hey are you there");

        // Assert
        assert_eq!(report, None);
    }

    #[test]
    fn rejects_an_out_of_range_typecode() {
        // Act: 13 is one past the dropdown's last entry ("Bot" = 12).
        let report = parse(SENTINEL_NAME, "v1|13|nope");

        // Assert
        assert_eq!(report, None);
    }

    #[test]
    fn rejects_an_empty_description() {
        // Act
        let report = parse(SENTINEL_NAME, "v1|3|   ");

        // Assert
        assert_eq!(report, None);
    }

    #[test]
    fn caps_the_description_length() {
        // Arrange
        let long = "x".repeat(500);
        let msg = format!("OMBUG|v1|4|{long}");

        // Act
        let report = parse(SENTINEL_NAME, &msg).expect("valid report");

        // Assert
        assert_eq!(report.content.chars().count(), MAX_CONTENT_CHARS);
    }

    #[test]
    fn keeps_pipes_inside_the_description() {
        // Act — splitn(3) leaves the remainder (pipes and all) as the description.
        let report = parse(SENTINEL_NAME, "v1|2|a|b|c").expect("valid report");

        // Assert
        assert_eq!(report.content, "a|b|c");
    }

    #[test]
    fn parses_a_pipe_doubled_payload() {
        // Arrange — exactly what the addon sends after doubling every pipe to '||'.
        let msg = "OMBUG||v1||2||a||b";

        // Act
        let report = parse(SENTINEL_NAME, msg).expect("valid report");

        // Assert — collapse restores single pipes: typecode 2, description "a|b".
        assert_eq!(
            report,
            AddonReport {
                typecode: 2,
                content: "a|b".to_owned(),
            }
        );
    }

    #[test]
    fn pipe_collapse_leaves_single_pipe_messages_untouched() {
        // A message that already uses single pipes has nothing to collapse.
        let report = parse(SENTINEL_NAME, "v1|1|nothing to collapse").expect("valid report");

        assert_eq!(report.content, "nothing to collapse");
    }

    #[test]
    fn only_typecode_nine_is_a_suggestion() {
        // Assert
        assert!(is_suggestion(9));
        assert!(!is_suggestion(1));
        assert!(!is_suggestion(10));
        assert!(!is_suggestion(11));
    }

    #[test]
    fn category_covers_one_through_twelve_only() {
        // Assert
        assert_eq!(category(1), Some("Quest"));
        assert_eq!(category(10), Some("Instance / Dungeon / Raid"));
        assert_eq!(category(11), Some("Other"));
        assert_eq!(category(12), Some("Bot"));
        assert_eq!(category(0), None);
        assert_eq!(category(13), None);
    }

    /// The snapshot names the build it was taken on.
    ///
    /// This is the field that makes a report self-describing. `realm.uptime` keeps one row per
    /// realm and overwrites it on every restart, so it cannot answer "what was running when this
    /// was filed" for anything older than the current process — and without an answer, "fixed but
    /// not deployed" and "the fix does not work" are the same observation. Triage has been bitten
    /// by that twice (support #55/#84).
    ///
    /// Mutation: dropping `server_build` from `Metadata` fails this and only this test.
    #[test]
    fn the_snapshot_records_the_build_it_was_taken_on() {
        let harvested = harvest(&Player::test_dummy(), 1, None);

        assert!(
            harvested.contains(&format!(
                "\"server_build\":\"{}\"",
                shared::build_info::GIT_SHA
            )),
            "the snapshot must name the revision; got {harvested}"
        );
    }
}
