//! GM help tickets: the player-facing create/view/update/delete of a single *active* ticket per
//! character, backed by `vanilla.gm_ticket`.
//!
//! upstream: classic/src/game/GMTickets/GMTicketHandler.cpp + `GMTicketMgr`. The GM-side resolution
//! (assigning, answering, closing tickets) lives in the web portal, which drives `vanilla.gm_ticket`'s
//! `status` lifecycle. Here the in-game contract is "one *active* ticket per character" — active means
//! `status NOT IN ('resolved','closed')` — so the player abandoning a ticket marks it `closed` (kept
//! as history) rather than deleting the row, and create/get/update all target the active row.
//! The wire layouts and the `GMTICKET_*` codes live in [`wire::server::gm_ticket`]; this module is
//! the database half.

use anyhow::{Context, Result};
use sqlx::PgPool;
use wire::ServerOpcode;
use wire::server::gm_ticket::{
    RESPONSE_ALREADY_EXIST, RESPONSE_CREATE_ERROR, RESPONSE_CREATE_SUCCESS, RESPONSE_NOT_EXIST,
    RESPONSE_TICKET_DELETED, RESPONSE_UPDATE_ERROR, RESPONSE_UPDATE_SUCCESS, STATUS_DEFAULT,
    TicketView,
};

/// The maximum accepted ticket-body length, in bytes. upstream: `ChatHandler::CheckChatMessage`
/// rejects (and kicks) a message whose `length()` exceeds 255; the create/update handlers treat a
/// failed check as a CREATE/UPDATE error. We enforce the same length boundary on this untrusted
/// network string before it reaches the DB (the stock client caps input well below this).
/// `std::string::length()` counts bytes, which is what `str::len` counts too.
const MAX_TICKET_TEXT_BYTES: usize = 255;

/// What a create/update handler must do: reply with `code`, and — when `kick` — end the session
/// straight afterwards. The caller owns both halves because only it holds the socket.
///
/// upstream: classic/src/game/GMTickets/GMTicketHandler.cpp `HandleGMTicketCreateOpcode` /
/// `HandleGMTicketUpdateTextOpcode`, whose `CheckChatMessage` failure path kicks *and* sends the
/// error code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TicketOutcome {
    /// The `GMTICKET_RESPONSE_*` code to send back.
    pub code: u32,
    /// Whether the session must be terminated after the reply goes out.
    pub kick: bool,
}

impl TicketOutcome {
    /// An outcome that only answers, leaving the session alive.
    const fn reply(code: u32) -> Self {
        Self { code, kick: false }
    }
}

/// The `CheckChatMessage` length arm: `Some(outcome)` when the body is over the 255-byte boundary,
/// in which case the handler answers with `error_code` *and* the session is kicked. `None` means the
/// check passed and the handler continues.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::CheckChatMessage` — `if
/// (msg.length() > 255) { KickPlayer(); return false; }`. The escape-sequence arm below it is gated
/// on `CONFIG_UINT32_CHAT_STRICT_LINK_CHECKING_SEVERITY`, which defaults to `0`, so a stock server
/// never runs it and its absence here is faithful rather than missing.
fn failed_chat_message(text: &str, error_code: u32) -> Option<TicketOutcome> {
    (text.len() > MAX_TICKET_TEXT_BYTES).then_some(TicketOutcome {
        code: error_code,
        kick: true,
    })
}

/// The current wall-clock time in unix seconds (for ticket age).
fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// The `SMSG_GMTICKET_GETTICKET` reply: the player's open ticket, or the default "no ticket"
/// status. upstream: `HandleGMTicketGetTicketOpcode` / `SendGMTicket`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn get_ticket(pool: &PgPool, guid: u32) -> Result<(ServerOpcode, Vec<u8>)> {
    let guid = i32::try_from(guid).context("character guid out of range")?;
    let row = sqlx::query!(
        "SELECT category, text, created_at, updated_at FROM vanilla.gm_ticket \
         WHERE character_guid = $1 AND status NOT IN ('resolved', 'closed') \
         ORDER BY id DESC LIMIT 1",
        guid,
    )
    .fetch_optional(pool)
    .await
    .context("reading gm ticket")?;
    let Some(row) = row else {
        return Ok(wire::server::gm_ticket::ticket_status(STATUS_DEFAULT));
    };
    Ok(ticket_view(
        &row.text,
        u8::try_from(row.category).unwrap_or(0),
        row.created_at,
        now_unix(),
    ))
}

/// The `SMSG_GMTICKET_GETTICKET` "has ticket" reply for one stored row. Pure, so the queue-stat
/// choices below have a test of their own; the byte layout is pinned in
/// [`wire::server::gm_ticket`]. upstream: `SendGMTicket`.
fn ticket_view(text: &str, category: u8, created_at: i64, now: i64) -> (ServerOpcode, Vec<u8>) {
    // The two queue-stat floats are the manager-wide `GetOldestTicketAgeDays` /
    // `GetOldestTicketAgeLastUpdateDays`. Upstream those are NOT live values: they are snapshots
    // recomputed only inside `UpdateTicketQueueStats`, which runs when a ticket is *closed* by a GM.
    // With no GM-side resolution machinery (out of scope) that path never runs, so both stats keep
    // their initial unpopulated value of -1 — which is what a stock server with the same feature
    // scope sends. Fabricating them from this ticket's own age (as we used to) reported queue stats
    // that upstream would not have. upstream: `SendGMTicket` / `GMTicketMgr::m_statsOldestTicketAge*`.
    const UNPOPULATED_STAT_DAYS: f32 = -1.0;
    // Age in days since this ticket entered the queue. The age is small (days), so the i64→f32 cast
    // loses nothing meaningful.
    #[expect(clippy::cast_precision_loss)]
    let days_since_created = (now.saturating_sub(created_at) as f32) / 86_400.0;
    wire::server::gm_ticket::ticket(&TicketView {
        text,
        category,
        days_since_created,
        days_oldest_ticket: UNPOPULATED_STAT_DAYS,
        days_last_updated: UNPOPULATED_STAT_DAYS,
        // Never escalated and never opened by a GM without the GM-side tooling.
        escalation: 0,
        seen_by_gm: 0,
    })
}

/// Creates the player's ticket, or reports that one already exists, returning the
/// `GMTICKET_RESPONSE_*` code plus the kick decision (the caller renders the code with
/// [`wire::server::gm_ticket::create_result`], uses it to drive the per-session squelch timer, and
/// ends the session when `kick`).
/// upstream: `HandleGMTicketCreateOpcode`.
///
/// # Errors
/// Returns an error if a query fails.
#[expect(clippy::too_many_arguments)]
pub async fn create_ticket(
    pool: &PgPool,
    guid: u32,
    category: u8,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
    text: &str,
) -> Result<TicketOutcome> {
    // `CheckChatMessage` runs before the already-exists lookup and before any DB work; a failure
    // both kicks and answers CREATE_ERROR.
    if let Some(rejected) = failed_chat_message(text, RESPONSE_CREATE_ERROR) {
        return Ok(rejected);
    }
    let guid = i32::try_from(guid).context("character guid out of range")?;
    // One *active* ticket per character (resolved/closed history rows don't block a new one).
    // upstream: GetTicketByPlayer → ALREADY_EXIST.
    let exists = sqlx::query_scalar!(
        "SELECT EXISTS(SELECT 1 FROM vanilla.gm_ticket \
         WHERE character_guid = $1 AND status NOT IN ('resolved', 'closed'))",
        guid,
    )
    .fetch_one(pool)
    .await
    .context("checking existing gm ticket")?
    .unwrap_or(false);
    if exists {
        return Ok(TicketOutcome::reply(RESPONSE_ALREADY_EXIST));
    }
    let now = now_unix();
    let inserted = sqlx::query!(
        "INSERT INTO vanilla.gm_ticket \
            (character_guid, category, map, position_x, position_y, position_z, text, \
             created_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)",
        guid,
        i16::from(category),
        i32::try_from(map).unwrap_or(0),
        x,
        y,
        z,
        text,
        now,
    )
    .execute(pool)
    .await;
    match inserted {
        Ok(_) => Ok(TicketOutcome::reply(RESPONSE_CREATE_SUCCESS)),
        Err(err) => {
            tracing::error!(?err, "could not insert gm ticket");
            Ok(TicketOutcome::reply(RESPONSE_CREATE_ERROR))
        }
    }
}

/// Updates the player's open ticket text, returning the `GMTICKET_RESPONSE_*` code plus the kick
/// decision. upstream: `HandleGMTicketUpdateTextOpcode`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn update_ticket(pool: &PgPool, guid: u32, text: &str) -> Result<TicketOutcome> {
    // `CheckChatMessage` runs before the manager update; a failure both kicks and answers
    // UPDATE_ERROR.
    if let Some(rejected) = failed_chat_message(text, RESPONSE_UPDATE_ERROR) {
        return Ok(rejected);
    }
    let guid = i32::try_from(guid).context("character guid out of range")?;
    let now = now_unix();
    let affected = sqlx::query!(
        "UPDATE vanilla.gm_ticket SET text = $1, updated_at = $2 \
         WHERE character_guid = $3 AND status NOT IN ('resolved', 'closed')",
        text,
        now,
        guid,
    )
    .execute(pool)
    .await
    .context("updating gm ticket")?
    .rows_affected();
    Ok(TicketOutcome::reply(if affected > 0 {
        RESPONSE_UPDATE_SUCCESS
    } else {
        RESPONSE_UPDATE_ERROR
    }))
}

/// Abandons the player's active ticket. The row is kept as history with `status = 'closed'` (so the
/// portal can still show it) rather than deleted, and the player is then free to file a new one.
/// upstream: `HandleGMTicketDeleteTicketOpcode` (which closes the ticket via the manager).
///
/// # Errors
/// Returns an error if the query fails.
pub async fn delete_ticket(pool: &PgPool, guid: u32) -> Result<(ServerOpcode, Vec<u8>)> {
    let guid = i32::try_from(guid).context("character guid out of range")?;
    let now = now_unix();
    let affected = sqlx::query!(
        "UPDATE vanilla.gm_ticket SET status = 'closed', closed_at = $1, updated_at = $1 \
         WHERE character_guid = $2 AND status NOT IN ('resolved', 'closed')",
        now,
        guid,
    )
    .execute(pool)
    .await
    .context("closing gm ticket")?
    .rows_affected();
    Ok(wire::server::gm_ticket::delete_result(if affected > 0 {
        RESPONSE_TICKET_DELETED
    } else {
        RESPONSE_NOT_EXIST
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_over_long_body_is_rejected_and_kicks() {
        // Arrange: 256 bytes, one past `CheckChatMessage`'s `msg.length() > 255`.
        let too_long = "x".repeat(256);

        // Act
        let create = failed_chat_message(&too_long, RESPONSE_CREATE_ERROR);
        let update = failed_chat_message(&too_long, RESPONSE_UPDATE_ERROR);

        // Assert: the handler answers with its own error code *and* the session is kicked.
        assert_eq!(
            create,
            Some(TicketOutcome {
                code: RESPONSE_CREATE_ERROR,
                kick: true,
            }),
        );
        assert_eq!(
            update,
            Some(TicketOutcome {
                code: RESPONSE_UPDATE_ERROR,
                kick: true,
            }),
        );
    }

    #[test]
    fn a_body_at_the_boundary_is_accepted() {
        // 255 bytes is `msg.length() > 255` == false, so the check passes.
        assert_eq!(
            failed_chat_message(&"x".repeat(255), RESPONSE_CREATE_ERROR),
            None,
        );
    }

    /// The age this port reports is THIS ticket's, in days, and the two queue-wide statistics
    /// stay at their unpopulated `-1`: upstream recomputes them only inside
    /// `UpdateTicketQueueStats`, which runs when a GM closes a ticket, and this port has no
    /// GM-side resolution to run it. Fabricating them from this ticket's own age would report
    /// queue statistics a stock server with the same feature scope does not have.
    /// upstream: `SendGMTicket` / `GMTicketMgr::m_statsOldestTicketAge*`.
    #[test]
    fn the_ticket_view_reports_this_tickets_age_and_leaves_the_queue_stats_unpopulated() {
        // Arrange: a "Hi" ticket in category 2, created exactly one day before now.
        let created = 1_000_000_i64;
        let now = created + 86_400;

        // Act
        let (opcode, body) = ticket_view("Hi", 2, created, now);

        // Assert: the age word is 1.0 day, and both stat words are -1.
        assert_eq!(opcode, wire::opcodes::SMSG_GMTICKET_GETTICKET);
        assert_eq!(body.get(8..12), Some(&1.0_f32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&(-1.0_f32).to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&(-1.0_f32).to_le_bytes()[..]));
    }
}
