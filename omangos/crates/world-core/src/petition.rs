//! Guild petitions (charters): the DB-backed model, its persistence, and the wire packets.
//!
//! upstream: classic/src/game/Entities/PetitionsHandler.cpp.
//!
//! A guild is founded by buying a **Guild Charter** item (entry [`GUILD_CHARTER`]) from a petitioner
//! NPC, collecting [`MIN_SIGNATURES`] signatures, and turning it in. The charter is a real inventory
//! item; its guid is the petition's key, so the client addresses the petition by that item guid. The
//! `vanilla.petition` / `petition_sign` tables are the source of truth (signers are usually offline),
//! queried per request like [mail](crate::mail). Turn-in hands off to the guild registry.

use db::PgPool;
use shared::{HighGuid, ObjectGuid};

use crate::entities::LoadError;

/// The result code shared by `SMSG_PETITION_SIGN_RESULTS` and `SMSG_TURN_IN_PETITION_RESULTS`.
///
/// The two packets carry two *different* C++ enums with overlapping wire values —
/// `PetitionSigns` (`OK` = 0, `ALREADY_SIGNED` = 1) and `PetitionTurns` (`OK` = 0,
/// `ALREADY_IN_GUILD` = 2, `NEED_MORE_SIGNATURES` = 4) — that this port merges into one Rust
/// type as the union of both code spaces. Match on the numeric value the caller expects for its
/// own packet, never on the variant name across packets.
///
/// upstream: classic/src/game/Guilds/Guild.h `enum PetitionSigns` / `enum PetitionTurns`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PetitionResult {
    /// `PETITION_SIGN_OK` / `PETITION_TURN_OK` — wire value 0, shared by both packets.
    Ok,
    /// `PETITION_SIGN_ALREADY_SIGNED` — `SMSG_PETITION_SIGN_RESULTS` only, wire value 1.
    AlreadySigned,
    /// `PETITION_TURN_ALREADY_IN_GUILD` — `SMSG_TURN_IN_PETITION_RESULTS` only, wire value 2.
    AlreadyInGuild,
    /// `PETITION_TURN_NEED_MORE_SIGNATURES` — `SMSG_TURN_IN_PETITION_RESULTS` only, wire value 4.
    NeedMore,
}

impl PetitionResult {
    /// The wire value this result carries on the wire.
    #[must_use]
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Ok => 0,
            Self::AlreadySigned => 1,
            Self::AlreadyInGuild => 2,
            Self::NeedMore => 4,
        }
    }
}

/// The Guild Charter item entry sold by petitioner NPCs. upstream: `GUILD_CHARTER`.
pub const GUILD_CHARTER: u32 = 5863;
/// The charter item's display id, shown in the petitioner's list. upstream: `CHARTER_DISPLAY_ID`.
pub const CHARTER_DISPLAY_ID: u32 = 16161;
/// The cost to buy a charter, in copper (10 silver). upstream: `GUILD_CHARTER_COST`.
pub const CHARTER_COST: u32 = 1000;
/// The default signature count a charter needs — the shipped `MinPetitionSigns`. Prefer the
/// configured value (`[server].min_petition_signs`); this is the fallback for the places that have
/// no config to hand.
/// upstream: classic/src/game/World/World.cpp `setConfigMinMax(CONFIG_UINT32_MIN_PETITION_SIGNS, …, 9, 0, 9)`
pub const MIN_SIGNATURES: usize = 9;

/// Signatures needed to turn a charter into a guild, from the running config, clamped to the 9 the
/// 1.12 client's charter UI can display.
/// upstream: classic/src/game/Entities/PetitionsHandler.cpp
/// `WorldSession::HandleTurnInPetitionOpcode` (`signs < CONFIG_UINT32_MIN_PETITION_SIGNS`)
#[must_use]
pub fn min_signatures(config: &crate::config::ServerConfig) -> usize {
    (config.server.min_petition_signs as usize).min(MIN_SIGNATURES)
}

/// Longest charter name the client allows. upstream: `ObjectMgr.h` `MAX_CHARTER_NAME`.
pub const MAX_CHARTER_NAME: usize = 24;

/// Whether `name` is an acceptable charter name: between the configured `MinCharterName` (at least
/// one character) and [`MAX_CHARTER_NAME`], measured in characters, and written in one script the
/// `StrictCharterNames` mask admits — digits and spaces allowed, unlike a player name.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::IsValidCharterName` —
/// `isValidString(wname, strictMask, true)`
#[must_use]
pub fn is_valid_charter_name(name: &str, server: &crate::config::Server) -> bool {
    let len = name.chars().count();
    len >= (server.min_charter_name.max(1) as usize)
        && len <= MAX_CHARTER_NAME
        && crate::names::is_valid_string(
            name,
            server.strict_charter_names,
            server.realm_zone,
            true,
            false,
        )
}

/// `UNIT_NPC_FLAG_PETITIONER` — a charter-selling NPC. upstream: Unit.h `NPCFlags`.
pub const NPC_FLAG_PETITIONER: u32 = 0x0200;

pub use wire::opcodes::SMSG_PETITION_SHOWLIST;

/// The number of signatures a charter requires, as shown in the petitioner's list. upstream: the
/// trailing `uint32(9)` of `SendPetitionShowList`.
const SHOWLIST_REQUIRED_SIGNS: u32 = 9;

/// Builds the `SMSG_PETITION_SHOWLIST` body advertising the guild charter for sale at `npc`.
/// upstream: `WorldSession::SendPetitionShowList`.
#[must_use]
pub fn showlist_body(npc: ObjectGuid) -> Vec<u8> {
    wire::server::petition::showlist(
        npc.raw(),
        GUILD_CHARTER,
        CHARTER_DISPLAY_ID,
        CHARTER_COST,
        SHOWLIST_REQUIRED_SIGNS,
    )
    .1
}

/// Builds the `SMSG_PETITION_QUERY_RESPONSE` for a petition. upstream:
/// `WorldSession::SendPetitionQueryOpcode` (the static guild-charter values).
#[must_use]
pub fn query_response(
    petition_guid: u32,
    owner: u32,
    name: &str,
    minimum: usize,
) -> (wire::ServerOpcode, Vec<u8>) {
    let owner_guid = ObjectGuid::from_high_counter(HighGuid::Player, owner).raw();
    wire::server::petition::query_response(
        petition_guid,
        owner_guid,
        name,
        u32::try_from(minimum).unwrap_or(9),
        u32::try_from(MIN_SIGNATURES).unwrap_or(9),
    )
}

/// Builds the `SMSG_PETITION_SHOW_SIGNATURES` listing a charter's current signers. upstream:
/// `WorldSession::HandlePetitionShowSignOpcode`.
#[must_use]
pub fn show_signatures(
    petition_guid: u32,
    owner: u32,
    signers: &[u32],
) -> (wire::ServerOpcode, Vec<u8>) {
    let item_guid = ObjectGuid::from_high_counter(HighGuid::Item, petition_guid).raw();
    let owner_guid = ObjectGuid::from_high_counter(HighGuid::Player, owner).raw();
    let signer_guids: Vec<u64> = signers
        .iter()
        .map(|&guid| ObjectGuid::from_high_counter(HighGuid::Player, guid).raw())
        .collect();
    wire::server::petition::show_signatures(item_guid, owner_guid, &signer_guids)
}

/// Inserts a fresh petition (keyed by the charter item guid).
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn insert(
    pool: &PgPool,
    petition_guid: u32,
    owner: u32,
    name: &str,
) -> Result<(), LoadError> {
    sqlx::query!(
        "INSERT INTO vanilla.petition (petition_guid, owner_guid, name) VALUES ($1, $2, $3)",
        i64::from(petition_guid),
        i64::from(owner),
        name,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Loads a petition's `(owner, name)`, if it exists.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load(pool: &PgPool, petition_guid: u32) -> Result<Option<(u32, String)>, LoadError> {
    let row = sqlx::query!(
        "SELECT owner_guid, name FROM vanilla.petition WHERE petition_guid = $1",
        i64::from(petition_guid),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| (u32::try_from(row.owner_guid).unwrap_or(0), row.name)))
}

/// Renames a petition. upstream: `HandlePetitionRenameOpcode`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn rename(pool: &PgPool, petition_guid: u32, name: &str) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.petition SET name = $2 WHERE petition_guid = $1",
        i64::from(petition_guid),
        name,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The signer guids on a petition, in signing order.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn signatures(pool: &PgPool, petition_guid: u32) -> Result<Vec<u32>, LoadError> {
    let rows = sqlx::query!(
        "SELECT player_guid FROM vanilla.petition_sign WHERE petition_guid = $1 ORDER BY player_guid",
        i64::from(petition_guid),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| u32::try_from(row.player_guid).unwrap_or(0))
        .collect())
}

/// Whether any character on `account` has already signed this petition. upstream: the
/// `player_account` duplicate check in `HandlePetitionSignOpcode`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn account_has_signed(
    pool: &PgPool,
    petition_guid: u32,
    account: u32,
) -> Result<bool, LoadError> {
    let row = sqlx::query!(
        "SELECT 1 AS \"exists!\" FROM vanilla.petition_sign \
         WHERE petition_guid = $1 AND account_id = $2 LIMIT 1",
        i64::from(petition_guid),
        i32::try_from(account).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.is_some())
}

/// Records a signature.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn add_signature(
    pool: &PgPool,
    petition_guid: u32,
    player: u32,
    account: u32,
) -> Result<(), LoadError> {
    sqlx::query!(
        "INSERT INTO vanilla.petition_sign (petition_guid, player_guid, account_id) \
         VALUES ($1, $2, $3)",
        i64::from(petition_guid),
        i64::from(player),
        i32::try_from(account).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes a petition and its signatures (turn-in or a stale-charter cleanup).
///
/// # Errors
/// Returns [`LoadError`] if either delete fails.
pub async fn delete(pool: &PgPool, petition_guid: u32) -> Result<(), LoadError> {
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM vanilla.petition_sign WHERE petition_guid = $1",
        i64::from(petition_guid),
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM vanilla.petition WHERE petition_guid = $1",
        i64::from(petition_guid),
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::indexing_slicing,
    reason = "asserting on known-length test results"
)]
mod tests {
    use super::*;

    #[test]
    fn the_showlist_body_pins_the_thirty_three_byte_layout() {
        // Arrange
        let npc = ObjectGuid::from_raw(42);

        // Act
        let body = showlist_body(npc);

        // Assert — 8 (guid) + 1 (count) + 6 × 4 (one entry incl. the trailing required-signs u32).
        let mut want = Vec::new();
        want.extend_from_slice(&42u64.to_le_bytes());
        want.push(1);
        want.extend_from_slice(&1u32.to_le_bytes()); // index
        want.extend_from_slice(&5863u32.to_le_bytes()); // GUILD_CHARTER
        want.extend_from_slice(&16161u32.to_le_bytes()); // CHARTER_DISPLAY_ID
        want.extend_from_slice(&1000u32.to_le_bytes()); // CHARTER_COST
        want.extend_from_slice(&1u32.to_le_bytes()); // unknown
        want.extend_from_slice(&9u32.to_le_bytes()); // required signs
        assert_eq!(body.len(), 33, "body must be 33 bytes");
        assert_eq!(body, want);
    }

    /// The server config with `MinCharterName` = `min` and the default strict mask (0).
    fn charter_rules(min: u32) -> crate::config::Server {
        crate::config::Server {
            min_charter_name: min,
            ..crate::config::Server::default()
        }
    }

    #[test]
    fn name_bounds_reject_too_short_and_too_long() {
        // Arrange — the default MinCharterName is 2.
        let rules = charter_rules(2);

        // Act / Assert
        assert!(
            !is_valid_charter_name("A", &rules),
            "one character is below the minimum"
        );
        assert!(
            is_valid_charter_name("Ab", &rules),
            "the minimum length is accepted"
        );
        assert!(
            is_valid_charter_name(&"x".repeat(MAX_CHARTER_NAME), &rules),
            "the maximum length is accepted"
        );
        assert!(
            !is_valid_charter_name(&"x".repeat(MAX_CHARTER_NAME + 1), &rules),
            "one over the maximum is rejected"
        );
    }

    #[test]
    fn name_bounds_treat_zero_minimum_as_at_least_one() {
        let rules = charter_rules(0);
        assert!(
            !is_valid_charter_name("", &rules),
            "an empty name is rejected even when the minimum is zero"
        );
        assert!(
            is_valid_charter_name("A", &rules),
            "a single character clears a zero minimum"
        );
    }

    /// A charter name is held to `StrictCharterNames` like a player name, except that digits and
    /// spaces pass: one script, so a Latin + Cyrillic mix does not.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::IsValidCharterName` —
    /// `isValidString(wname, strictMask, true)`
    #[test]
    fn a_charter_name_is_one_script_with_digits_and_spaces_allowed() {
        let rules = charter_rules(2);
        assert!(is_valid_charter_name("Knights of 1st Dawn", &rules));
        assert!(!is_valid_charter_name("Knights Мишка", &rules));
    }

    #[test]
    fn the_query_reports_nine_required_signatures() {
        let (_, body) = query_response(5, 7, "Knights", MIN_SIGNATURES);
        assert!(
            body.windows(b"Knights".len()).any(|w| w == b"Knights"),
            "the guild name is present in the body"
        );
        // petition(4) + owner(8) + "Knights\0"(8) + body_text(1) + flags(4) = offset 25 for min.
        let min_offset = 25;
        assert_eq!(&body[min_offset..min_offset + 4], &9u32.to_le_bytes());
        assert_eq!(&body[min_offset + 4..min_offset + 8], &9u32.to_le_bytes());
    }

    /// `MinPetitionSigns` decides how many signatures a charter needs, and the charter UI is told
    /// the same number so it does not ask for nine when the server accepts two. Upstream clamps the
    /// option to 0..=9 at load; the clamp lives here instead, so a config naming a larger value
    /// cannot promise the client more slots than the 1.12 charter frame has.
    ///
    /// upstream: classic/src/game/World/World.cpp
    /// `setConfigMinMax(CONFIG_UINT32_MIN_PETITION_SIGNS, "MinPetitionSigns", 9, 0, 9)`
    #[test]
    fn the_required_signature_count_follows_the_config_and_is_capped_at_nine() {
        // Arrange
        let lowered = crate::config::ServerConfig {
            server: crate::config::Server {
                min_petition_signs: 2,
                ..crate::config::Server::default()
            },
            ..crate::config::ServerConfig::default()
        };
        let absurd = crate::config::ServerConfig {
            server: crate::config::Server {
                min_petition_signs: 40,
                ..crate::config::Server::default()
            },
            ..crate::config::ServerConfig::default()
        };

        // Act + Assert
        assert_eq!(min_signatures(&lowered), 2, "a lowered requirement is used");
        let (_, body) = query_response(5, 7, "Knights", min_signatures(&lowered));
        let min_offset = 25;
        assert_eq!(
            &body[min_offset..min_offset + 4],
            &2u32.to_le_bytes(),
            "the charter frame is told the same number the turn-in enforces"
        );
        assert_eq!(
            min_signatures(&absurd),
            9,
            "more than the frame's nine slots is clamped"
        );
    }

    #[test]
    fn show_signatures_lists_every_signer() {
        let (_, body) = show_signatures(5, 7, &[11, 12, 13]);
        // petition(8) + owner(8) + guild_guid(4) + count(1) = offset 20 for the count byte.
        assert_eq!(body[20], 3);
    }

    #[test]
    fn turn_in_result_codes_match_the_petition_turns_enum() {
        // The three SMSG_TURN_IN_PETITION_RESULTS codes the handler sends, by wire value.
        // upstream: Guild.h `enum PetitionTurns` (OK=0, ALREADY_IN_GUILD=2, NEED_MORE_SIGNATURES=4).
        assert_eq!(PetitionResult::Ok.as_u32(), 0);
        assert_eq!(PetitionResult::AlreadyInGuild.as_u32(), 2);
        assert_eq!(PetitionResult::NeedMore.as_u32(), 4);
    }
}
