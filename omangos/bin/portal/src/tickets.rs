//! GM support tickets in the portal: every logged-in player sees their own tickets; a GM
//! (`security_level >= 1`) sees all of them. Both can post to a ticket's comment thread; only a GM
//! can change a ticket's status.
//!
//! Tickets live in `vanilla.gm_ticket` (created in-game via the `SMSG_GMTICKET_*` opcodes, see
//! `vanilla-world`'s `gmticket` module) and are keyed by character; the portal logs in as an
//! *account*, so "my tickets" are the tickets of every character on the account
//! (`vanilla.character.account_id`). The comment thread (`vanilla.gm_ticket_comment`) is portal-only
//! and is not surfaced to the in-game client.
//!
//! The view components live in `app.rs` alongside the other pages; this module owns the data types
//! and the `#[server]` functions. All authorization is enforced server-side here, never by the client
//! gate.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// The maximum length of a posted comment, in bytes. Comments are free text from an authenticated
/// user; this is a sanity bound on an untrusted string before it reaches the database.
#[cfg(feature = "ssr")]
const MAX_COMMENT_BYTES: usize = 4_000;

/// The GM-managed status lifecycle of a ticket. The portal renders these and a GM moves a ticket
/// between them; `resolved`/`closed` are the terminal states that release the in-game "one active
/// ticket per character" lock. Kept as wire strings to match the `gm_ticket.status` CHECK constraint.
pub const TICKET_STATUSES: [&str; 5] = ["open", "assigned", "escalated", "resolved", "closed"];

/// A ticket's account/security level needed to manage every ticket. Any non-zero `security_level`
/// counts as GM/staff, matching the portal's existing `HasPermission` comparison.
pub const GM_LEVEL: i64 = 1;

/// A row in the tickets table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketSummary {
    /// The ticket's surrogate id (also the detail-page route key).
    pub id: i32,
    /// The character who opened the ticket.
    pub character_name: String,
    /// The human-readable category label.
    pub category: String,
    /// The current status (one of [`TICKET_STATUSES`]).
    pub status: String,
    /// A short single-line preview of the ticket body.
    pub preview: String,
    /// Unix seconds of the last update (drives the table's "updated" column and ordering).
    pub updated_at: i64,
}

/// A single comment in a ticket's thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketComment {
    /// The display name of whoever posted (account username).
    pub author_name: String,
    /// Whether the author posted as a GM (drives a badge in the thread).
    pub is_gm: bool,
    /// The comment body.
    pub body: String,
    /// Unix seconds the comment was posted.
    pub created_at: i64,
}

/// The full ticket detail view: the ticket itself plus its comment thread.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketDetail {
    /// The ticket's surrogate id.
    pub id: i32,
    /// The character who opened the ticket.
    pub character_name: String,
    /// The human-readable category label.
    pub category: String,
    /// The current status (one of [`TICKET_STATUSES`]).
    pub status: String,
    /// The full ticket body.
    pub text: String,
    /// The GM's resolution note, empty when none.
    pub conclusion: String,
    /// The GM currently handling the ticket, if assigned.
    pub assignee_name: Option<String>,
    /// Unix seconds the ticket was created.
    pub created_at: i64,
    /// The comment thread, oldest first.
    pub comments: Vec<TicketComment>,
    /// Whether the viewer may manage the ticket (change status). `true` only for a GM.
    pub can_manage: bool,
}

/// The display label for a GM-ticket category. upstream: `GMTicketCategory` / the client's
/// help-request category list. Category `0` and anything unmapped fall back to "General".
#[must_use]
pub fn category_label(category: i16) -> &'static str {
    match category {
        1 => "Stuck",
        2 => "Behavior / Harassment",
        3 => "Guild",
        4 => "Item Restoration",
        5 => "Environmental",
        6 => "Non-quest Creep",
        7 => "Quest / NPC",
        8 => "Technical",
        9 => "Account / Billing",
        10 => "Character",
        _ => "General",
    }
}

/// The human-readable label for a status wire string (one of [`TICKET_STATUSES`]).
#[must_use]
pub fn status_label(status: &str) -> &'static str {
    match status {
        "open" => "Open",
        "assigned" => "Assigned",
        "escalated" => "Escalated",
        "resolved" => "Resolved",
        "closed" => "Closed",
        _ => "Unknown",
    }
}

/// A one-line preview of a ticket body for the list: collapse whitespace and cap the length.
#[must_use]
pub fn preview(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > max_chars {
        let mut s: String = collapsed
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect();
        s.push('…');
        s
    } else {
        collapsed
    }
}

/// Format a unix timestamp (seconds) as a `YYYY-MM-DD HH:MM` UTC string. Dependency-free (the portal
/// has no datetime crate) via Howard Hinnant's `civil_from_days` algorithm; works identically on the
/// server and in the WASM client.
#[must_use]
pub fn format_timestamp(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;

    // civil_from_days: shift the epoch so the era starts on a leap-cycle boundary, then unpack.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097; // day of era, [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // year of era, [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of year (Mar-based), [0, 365]
    let mp = (5 * doy + 2) / 153; // Mar-based month, [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = yoe + era * 400 + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

#[cfg(feature = "ssr")]
mod ssr {
    use crate::app::DbPool;
    use crate::auth::User;
    use crate::auth::ssr::AuthSession;
    use leptos::prelude::*;

    /// The logged-in user (id, username, gmlevel), or a "not logged in" error.
    pub fn current_user() -> Result<User, ServerFnError> {
        let auth =
            use_context::<AuthSession>().ok_or_else(|| ServerFnError::new("Not logged in"))?;
        auth.current_user
            .ok_or_else(|| ServerFnError::new("Not logged in"))
    }

    /// Unix seconds now, for ticket/comment timestamps.
    pub fn now_secs() -> i64 {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        )
        .unwrap_or(i64::MAX)
    }

    /// Whether the ticket `ticket_id` is visible to the viewer: always for a GM, otherwise only when
    /// the ticket's character belongs to the viewer's account. A normal user querying a ticket they
    /// don't own reads as "not visible" (the caller turns that into a not-found error).
    pub async fn ticket_visible(
        pool: &DbPool,
        ticket_id: i32,
        account_id: i32,
        is_gm: bool,
    ) -> Result<bool, ServerFnError> {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM vanilla.gm_ticket t \
             JOIN vanilla.character c ON c.guid = t.character_guid \
             WHERE t.id = $1 AND ($2 OR c.account_id = $3))",
        )
        .bind(ticket_id)
        .bind(is_gm)
        .bind(account_id)
        .fetch_one(pool)
        .await
        .map_err(|err| ServerFnError::new(format!("Lookup failed: {err}")))
    }
}

/// List the tickets the viewer may see: their own (every character on the account) for a normal user,
/// or all tickets for a GM. Ordered most-recently-updated first.
#[server(ListTickets, "/api")]
pub async fn list_tickets() -> Result<Vec<TicketSummary>, ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let user = self::ssr::current_user()?;
    let account_id = i32::try_from(user.id).unwrap_or(i32::MAX);
    let is_gm = user.gmlevel >= GM_LEVEL;

    // (id, character name, category, status, text, updated_at). A GM sees everything; a normal user
    // is scoped to the characters on their account.
    let sql = "SELECT t.id, c.name, t.category, t.status, t.text, t.updated_at \
               FROM vanilla.gm_ticket t \
               JOIN vanilla.character c ON c.guid = t.character_guid \
               WHERE $1 OR c.account_id = $2 \
               ORDER BY t.updated_at DESC, t.id DESC";
    let rows: Vec<(i32, String, i16, String, String, i64)> = sqlx::query_as(sql)
        .bind(is_gm)
        .bind(account_id)
        .fetch_all(&pool)
        .await
        .map_err(|err| ServerFnError::new(format!("Could not load tickets: {err}")))?;

    Ok(rows
        .into_iter()
        .map(
            |(id, character_name, category, status, text, updated_at)| TicketSummary {
                id,
                character_name,
                category: category_label(category).to_owned(),
                status,
                preview: preview(&text, 80),
                updated_at,
            },
        )
        .collect())
}

/// The raw `gm_ticket` row joined to its character, as fetched by [`get_ticket`]:
/// `(id, character name, category, status, text, conclusion, assignee_name, created_at)`.
#[cfg(feature = "ssr")]
type TicketRow = (
    i32,
    String,
    i16,
    String,
    String,
    String,
    Option<String>,
    i64,
);

/// Fetch one ticket and its comment thread, if the viewer may see it. A normal user requesting a
/// ticket they don't own gets a "not found" error (the same as a missing ticket — it doesn't leak
/// existence).
#[server(GetTicket, "/api")]
pub async fn get_ticket(id: i32) -> Result<TicketDetail, ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let user = self::ssr::current_user()?;
    let account_id = i32::try_from(user.id).unwrap_or(i32::MAX);
    let is_gm = user.gmlevel >= GM_LEVEL;

    // (id, name, category, status, text, conclusion, assignee_name, created_at). The visibility
    // predicate is folded into the query so a non-owner simply finds nothing.
    let row: Option<TicketRow> = sqlx::query_as(
        "SELECT t.id, c.name, t.category, t.status, t.text, t.conclusion, t.assignee_name, \
                    t.created_at \
             FROM vanilla.gm_ticket t \
             JOIN vanilla.character c ON c.guid = t.character_guid \
             WHERE t.id = $1 AND ($2 OR c.account_id = $3)",
    )
    .bind(id)
    .bind(is_gm)
    .bind(account_id)
    .fetch_optional(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not load ticket: {err}")))?;
    let Some((id, character_name, category, status, text, conclusion, assignee_name, created_at)) =
        row
    else {
        return Err(ServerFnError::new("Ticket not found."));
    };

    let comments: Vec<(String, bool, String, i64)> = sqlx::query_as(
        "SELECT author_name, is_gm, body, created_at FROM vanilla.gm_ticket_comment \
         WHERE ticket_id = $1 ORDER BY created_at, id",
    )
    .bind(id)
    .fetch_all(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not load comments: {err}")))?;

    Ok(TicketDetail {
        id,
        character_name,
        category: category_label(category).to_owned(),
        status,
        text,
        conclusion,
        assignee_name,
        created_at,
        comments: comments
            .into_iter()
            .map(|(author_name, is_gm, body, created_at)| TicketComment {
                author_name,
                is_gm,
                body,
                created_at,
            })
            .collect(),
        can_manage: is_gm,
    })
}

/// Post a comment to a ticket the viewer may see. Both players and GMs use this; the comment records
/// who posted and whether they posted as a GM. Bumps the ticket's `updated_at` so it sorts to the top
/// of a GM's queue.
#[server(AddTicketComment, "/api")]
pub async fn add_comment(ticket_id: i32, body: String) -> Result<(), ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let user = self::ssr::current_user()?;
    let account_id = i32::try_from(user.id).unwrap_or(i32::MAX);
    let is_gm = user.gmlevel >= GM_LEVEL;

    let body = body.trim();
    if body.is_empty() {
        return Err(ServerFnError::new("A comment can't be empty."));
    }
    if body.len() > MAX_COMMENT_BYTES {
        return Err(ServerFnError::new("That comment is too long."));
    }
    if !self::ssr::ticket_visible(&pool, ticket_id, account_id, is_gm).await? {
        return Err(ServerFnError::new("Ticket not found."));
    }

    let now = self::ssr::now_secs();
    sqlx::query(
        "INSERT INTO vanilla.gm_ticket_comment \
            (ticket_id, author_account_id, author_name, is_gm, body, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(ticket_id)
    .bind(account_id)
    .bind(&user.username)
    .bind(is_gm)
    .bind(body)
    .bind(now)
    .execute(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not post comment: {err}")))?;

    sqlx::query("UPDATE vanilla.gm_ticket SET updated_at = $1 WHERE id = $2")
        .bind(now)
        .bind(ticket_id)
        .execute(&pool)
        .await
        .map_err(|err| ServerFnError::new(format!("Could not update ticket: {err}")))?;
    Ok(())
}

/// Change a ticket's status (GM only). Records the acting GM as the assignee, stores the optional
/// conclusion note, and stamps `closed_at` when the ticket reaches a terminal (`resolved`/`closed`)
/// state — clearing it again if it reopens.
#[server(SetTicketStatus, "/api")]
pub async fn set_ticket_status(
    ticket_id: i32,
    status: String,
    conclusion: String,
) -> Result<(), ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let user = self::ssr::current_user()?;
    if user.gmlevel < GM_LEVEL {
        return Err(ServerFnError::new(
            "Only a GM can change a ticket's status.",
        ));
    }
    if !TICKET_STATUSES.contains(&status.as_str()) {
        return Err(ServerFnError::new("Unknown ticket status."));
    }

    let now = self::ssr::now_secs();
    let terminal = status == "resolved" || status == "closed";
    let affected = sqlx::query(
        "UPDATE vanilla.gm_ticket \
         SET status = $1, conclusion = $2, assignee_account_id = $3, assignee_name = $4, \
             closed_at = CASE WHEN $5 THEN $6 ELSE NULL END, updated_at = $6 \
         WHERE id = $7",
    )
    .bind(&status)
    .bind(conclusion.trim())
    .bind(i32::try_from(user.id).unwrap_or(i32::MAX))
    .bind(&user.username)
    .bind(terminal)
    .bind(now)
    .bind(ticket_id)
    .execute(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not update ticket: {err}")))?
    .rows_affected();
    if affected == 0 {
        return Err(ServerFnError::new("Ticket not found."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{category_label, format_timestamp, preview};

    #[test]
    fn format_timestamp_renders_utc() {
        // Arrange / Act / Assert: the unix epoch and a known later instant.
        assert_eq!(format_timestamp(0), "1970-01-01 00:00");
        // 2021-01-01 00:00:00 UTC.
        assert_eq!(format_timestamp(1_609_459_200), "2021-01-01 00:00");
    }

    #[test]
    fn category_label_maps_known_and_unknown() {
        // Arrange / Act / Assert.
        assert_eq!(category_label(1), "Stuck");
        assert_eq!(category_label(10), "Character");
        assert_eq!(category_label(0), "General");
        assert_eq!(category_label(99), "General");
    }

    #[test]
    fn preview_collapses_whitespace_and_caps_length() {
        // Arrange / Act / Assert.
        assert_eq!(preview("  hello   world\n", 80), "hello world");
        let long = "x".repeat(100);
        let got = preview(&long, 10);
        assert_eq!(got.chars().count(), 10);
        assert!(got.ends_with('…'));
    }
}
