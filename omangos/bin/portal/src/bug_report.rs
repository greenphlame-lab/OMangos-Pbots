//! In-game bug reports in the portal: one staff triage surface, under `/admin/bugreports`.
//!
//! Reports are filed *in-game* by the custom `BugReport` addon (see `world-core`'s `bug_report`
//! module), which whispers a typed report to a sentinel; the world server writes the row — with a
//! harvested context snapshot in `support.bug_report.metadata` — into the shared realm database.
//! There is no portal-side *submission*. Staff (`gmlevel >= GM_LEVEL`) list/filter the reports and, on
//! a report's detail page, triage it — set status, category, and dev notes ([`list_bug_reports`],
//! [`get_bug_report`], [`set_bug_report_triage`]).
//!
//! The one exception to "read-only for the viewer": a maintainer who *filed a report themselves* can
//! expand its description on that same page while it's still open — the quick in-game field report
//! complemented later with full repro steps ([`edit_my_bug_report`]). That's gated on the report
//! belonging to the viewer's own `account_id` (surfaced as [`BugReportDetail::can_edit_content`]), so
//! it's the reporter editing their own words, not staff rewriting someone else's.
//!
//! Authorization is always enforced server-side (`gmlevel` for triage; the caller's `account_id` for
//! the description edit), never by the client route gate. The view components live in `app.rs`; this
//! module owns the data types, the `#[server]` functions, and the status vocabulary.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

// The triage helpers `format_timestamp` and `GM_LEVEL` are shared with the tickets page.
pub use crate::tickets::{GM_LEVEL, format_timestamp};

/// The triage status lifecycle of a bug report, matching the `support.bug_report.status` values the
/// world server defaults (`new`) and the portal writes. Ordered by workflow: the non-terminal
/// [`OPEN_STATUSES`] (`new` → `in_progress` → `ready_for_test`) then the terminal [`CLOSED_STATUSES`]
/// (`resolved`/`wont_fix`/`duplicate`). The column is plain text (no DB `CHECK`); this array is the
/// authoritative vocabulary, validated in the portal layer.
pub const BUG_STATUSES: [&str; 6] = [
    "new",
    "in_progress",
    "ready_for_test",
    "resolved",
    "wont_fix",
    "duplicate",
];

/// The non-terminal statuses — active work, shown in the triage list's "Open" tab. `ready_for_test`
/// marks a fix that has been written and is awaiting the reporter's (or QA's) verification. Together
/// with [`CLOSED_STATUSES`] this partitions [`BUG_STATUSES`].
pub const OPEN_STATUSES: [&str; 3] = ["new", "in_progress", "ready_for_test"];

/// The terminal triage decisions — shown in the "Closed" tab. The complement of [`OPEN_STATUSES`].
pub const CLOSED_STATUSES: [&str; 3] = ["resolved", "wont_fix", "duplicate"];

/// The triage states in which the *reporter* may still edit their own report. Once staff move it to a
/// terminal state, the report locks against reporter edits — a closed report must not silently change
/// under triage. Equal to [`OPEN_STATUSES`] today (a report is editable exactly while it's open), but
/// kept as a distinct name: open-tab membership is a triage-workflow concern, editability is the
/// reporter's, and they could diverge (e.g. freezing a report once it's `ready_for_test`).
pub const EDITABLE_STATUSES: [&str; 3] = OPEN_STATUSES;

/// Whether a report in triage `status` may still be edited by its reporter (see [`EDITABLE_STATUSES`]).
#[must_use]
pub fn is_editable(status: &str) -> bool {
    EDITABLE_STATUSES.contains(&status)
}

/// Maximum length of a reporter's edited description, in bytes. The in-game addon caps at 200
/// *characters*; the portal lifts that here so a reporter can expand a quick field report into full
/// repro steps. A sanity bound on an untrusted string before it reaches the database.
#[cfg(feature = "ssr")]
const MAX_CONTENT_BYTES: usize = 4_000;

/// The category labels a report's `report_type` can hold, in dropdown order. Mirrors the addon's
/// dropdown and `world_core::bug_report::category` (the stored value is the label string). Kept here
/// as the portal's copy of that wire contract so the type filter needs no dependency on `world-core`.
pub const REPORT_TYPES: [&str; 12] = [
    "Quest",
    "Creature / NPC",
    "Item",
    "Spell / Aura",
    "Loot / Vendor / Economy",
    "Movement / Pathing / Nav",
    "Text / Localization",
    "Client crash / UI",
    "Suggestion / Feedback",
    "Instance / Dungeon / Raid",
    "Other",
    "Bot",
];

/// The category label a report is filed as when marked a suggestion. Also the value staff can pick in
/// the triage category dropdown to (re)flag a report as a suggestion — see [`set_bug_report_triage`].
pub const SUGGESTION_TYPE: &str = "Suggestion / Feedback";

/// How many reports the triage list shows per page.
pub const BUG_PAGE_SIZE: i64 = 25;

/// The human-readable label for a status wire string (one of [`BUG_STATUSES`]).
#[must_use]
pub fn status_label(status: &str) -> &'static str {
    match status {
        "new" => "New",
        "in_progress" => "In progress",
        "ready_for_test" => "Ready for test",
        "resolved" => "Resolved",
        "wont_fix" => "Won't fix",
        "duplicate" => "Duplicate",
        _ => "Unknown",
    }
}

/// The class name for a `vanilla.character.class` id (vanilla 1.12 class ids), or `"?"` for an
/// unknown id. Used only to label the reporting character on the detail page.
#[must_use]
pub fn class_name(class: i16) -> &'static str {
    match class {
        1 => "Warrior",
        2 => "Paladin",
        3 => "Hunter",
        4 => "Rogue",
        5 => "Priest",
        7 => "Shaman",
        8 => "Mage",
        9 => "Warlock",
        11 => "Druid",
        _ => "?",
    }
}

/// A row in the triage list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugReportSummary {
    /// Surrogate id (also the detail-page route key).
    pub id: i32,
    /// The reporting player's *account* name (falls back to the stored character name if the account
    /// row is gone). Shown in the list instead of the character name so staff triage by player.
    pub account_name: String,
    /// The category label (one of [`REPORT_TYPES`]).
    pub report_type: String,
    /// Whether the report is a suggestion rather than a bug.
    pub suggestion: bool,
    /// Current triage status (one of [`BUG_STATUSES`]).
    pub status: String,
    /// The player's full description. Capped at 200 characters at submission, so it is shown in full
    /// in the triage list rather than previewed.
    pub content: String,
    /// Unix seconds the report was filed (drives ordering and the "filed" column).
    pub reported_at: i64,
}

/// One page of the triage list: the rows for the requested page plus the total number of matching
/// reports (across all pages), so the UI can render the page count without a second query.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugReportPage {
    /// The reports on this page (at most [`BUG_PAGE_SIZE`]).
    pub rows: Vec<BugReportSummary>,
    /// Total matching reports across every page (pre-`LIMIT`), for the page count.
    pub total: i64,
}

/// The full report detail view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugReportDetail {
    /// Surrogate id.
    pub id: i32,
    /// The reporting player's *account* name (falls back to the character name if the account is gone).
    pub account_name: String,
    /// The reporting character's name (as stored when the report was filed).
    pub character_name: String,
    /// The reporting character's level, or `None` if the character no longer exists.
    pub level: Option<i16>,
    /// The reporting character's class id (see [`class_name`]), or `None` if the character is gone.
    pub class: Option<i16>,
    /// The category label (one of [`REPORT_TYPES`]).
    pub report_type: String,
    /// Whether the report is a suggestion rather than a bug.
    pub suggestion: bool,
    /// The player's description.
    pub content: String,
    /// Current triage status (one of [`BUG_STATUSES`]).
    pub status: String,
    /// Free-text triage notes.
    pub dev_notes: String,
    /// The server-harvested context snapshot, pretty-printed (via `jsonb_pretty`) for display.
    pub metadata: String,
    /// Unix seconds the report was filed.
    pub reported_at: i64,
    /// Unix seconds of the last edit — triage *or* the reporter expanding their description
    /// (`0` = untouched since filing).
    pub updated_at: i64,
    /// Whether the *viewer* may edit this report's description here: true exactly when the report
    /// belongs to the viewer's own account and is still open ([`is_editable`]). Computed server-side
    /// by [`get_bug_report`]; drives the owner's inline description-edit form on the detail page.
    pub can_edit_content: bool,
}

#[cfg(feature = "ssr")]
mod ssr {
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

    /// Unix seconds now, for the triage `updated_at` stamp.
    pub fn now_secs() -> i64 {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        )
        .unwrap_or(i64::MAX)
    }

    /// Rejects a non-staff caller. Returns the staff [`User`] on success.
    pub fn require_staff() -> Result<User, ServerFnError> {
        let user = current_user()?;
        if user.gmlevel < super::GM_LEVEL {
            return Err(ServerFnError::new("Staff only."));
        }
        Ok(user)
    }
}

/// Serialises every *unfixed* bug report as one pretty-printed JSON document
/// (`{ exported_at, count, reports: [...] }`), each report carrying its full harvested `metadata`
/// context snapshot. The document is assembled entirely in Postgres (`jsonb_build_object` /
/// `jsonb_agg`) so the portal needs no JSON dependency and the embedded metadata stays structured
/// rather than double-encoded. Backs the staff "Export unfixed" download wired in `main.rs`.
///
/// "Unfixed" is `new` or `in_progress` only — reports that still need a *fix written*. The terminal
/// `resolved`/`wont_fix`/`duplicate` states are excluded (triage decisions, not open work), and so is
/// `ready_for_test`: that fix has already been written and is only awaiting verification, so surfacing
/// it to a fixing workflow would invite redundant re-work.
///
/// # Errors
/// Propagates the `sqlx` error if the query fails (e.g. the database is unreachable).
#[cfg(feature = "ssr")]
pub async fn export_unfixed_reports(
    pool: &sqlx::Pool<sqlx::Postgres>,
) -> Result<String, sqlx::Error> {
    let now = self::ssr::now_secs();
    let (json,): (String,) = sqlx::query_as(
        "SELECT jsonb_pretty(jsonb_build_object( \
             'exported_at', $1::bigint, \
             'count', count(*), \
             'reports', coalesce( \
                 jsonb_agg(jsonb_build_object( \
                     'id', b.id, \
                     'character_name', b.character_name, \
                     'report_type', b.report_type, \
                     'suggestion', b.suggestion, \
                     'status', b.status, \
                     'dev_notes', b.dev_notes, \
                     'content', b.content, \
                     'reported_at', b.reported_at, \
                     'updated_at', b.updated_at, \
                     'metadata', b.metadata \
                 ) ORDER BY b.reported_at DESC, b.id DESC), \
                 '[]'::jsonb) \
         )) \
         FROM support.bug_report b \
         WHERE b.status IN ('new', 'in_progress')",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    Ok(json)
}

/// A raw list row: `(id, account name, report type, suggestion, status, content, reported_at,
/// total)`, where `total` is the windowed full-match count repeated on every row.
#[cfg(feature = "ssr")]
type BugListRow = (i32, String, String, bool, String, String, i64, i64);

/// One page of bug reports for triage (staff only), most-recently-filed first.
///
/// `tab` splits the list into open work (`open` → `new`/`in_progress`) and finished reports
/// (`closed` → `resolved`/`wont_fix`/`duplicate`); any other value is treated as `open`. `status`
/// optionally narrows to a single status *within that tab* (empty = all in the tab; a status that
/// does not belong to the tab is ignored). `q` is a case-insensitive substring matched against the
/// account name, character name, description, and category (empty = no search). `page` is 1-based;
/// the window is [`BUG_PAGE_SIZE`] rows.
#[server(ListBugReports, "/api")]
pub async fn list_bug_reports(
    tab: String,
    status: String,
    q: String,
    page: i32,
) -> Result<BugReportPage, ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    self::ssr::require_staff()?;

    let closed = tab == "closed";
    // The set of statuses the tab shows, from the authoritative vocabulary; a `status` filter outside
    // it is ignored (defensive — the UI only ever offers in-tab statuses).
    let tab_statuses: &[&str] = if closed {
        &CLOSED_STATUSES
    } else {
        &OPEN_STATUSES
    };
    let status_filter =
        (!status.is_empty() && tab_statuses.contains(&status.as_str())).then_some(status);
    // Trim so a whitespace-only search is treated as "no search".
    let search = q.trim();
    let search_filter = (!search.is_empty()).then(|| search.to_owned());

    let page = i64::from(page.max(1));
    let offset = (page - 1) * BUG_PAGE_SIZE;

    // `count(*) OVER()` is evaluated before `LIMIT`, so it yields the full match total on every row.
    // The tab's status set is bound as an array (`= ANY`) from the constants above — not built from
    // caller text — and `q` is only ever a bound `ILIKE` parameter, so no SQL is interpolated.
    let rows: Vec<BugListRow> = sqlx::query_as(
        "SELECT b.id, coalesce(a.username, b.character_name), b.report_type, b.suggestion, \
                b.status, b.content, b.reported_at, count(*) OVER() AS total \
         FROM support.bug_report b \
         LEFT JOIN realm.account a ON a.id = b.account_id \
         WHERE b.status = ANY($1::text[]) \
           AND ($2::text IS NULL OR b.status = $2) \
           AND ($3::text IS NULL OR \
                a.username ILIKE '%' || $3 || '%' OR \
                b.character_name ILIKE '%' || $3 || '%' OR \
                b.content ILIKE '%' || $3 || '%' OR \
                b.report_type ILIKE '%' || $3 || '%') \
         ORDER BY b.reported_at DESC, b.id DESC \
         LIMIT $4 OFFSET $5",
    )
    .bind(tab_statuses)
    .bind(&status_filter)
    .bind(&search_filter)
    .bind(BUG_PAGE_SIZE)
    .bind(offset)
    .fetch_all(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not load bug reports: {err}")))?;

    let total = rows.first().map_or(0, |r| r.7);
    let rows = rows
        .into_iter()
        .map(
            |(id, account_name, report_type, suggestion, status, content, reported_at, _)| {
                BugReportSummary {
                    id,
                    account_name,
                    report_type,
                    suggestion,
                    status,
                    content,
                    reported_at,
                }
            },
        )
        .collect();

    Ok(BugReportPage { rows, total })
}

/// The raw joined-and-formatted detail row: `(id, account_id, account name, character name, level,
/// class, report type, suggestion, content, status, dev notes, pretty metadata, reported_at,
/// updated_at)`. `level`/`class` are `NULL` (→ `None`) when the reporting character no longer exists.
#[cfg(feature = "ssr")]
type BugReportRow = (
    i32,
    i32,
    String,
    String,
    Option<i16>,
    Option<i16>,
    String,
    bool,
    String,
    String,
    String,
    String,
    i64,
    i64,
);

/// Fetch one bug report for the detail page (staff only). The returned [`BugReportDetail`] carries a
/// `can_edit_content` flag set when the *viewer* is the report's own reporter and it's still open — so
/// the same staff page lets a maintainer expand a bug they filed themselves, without a second list.
#[server(GetBugReport, "/api")]
pub async fn get_bug_report(id: i32) -> Result<BugReportDetail, ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let user = self::ssr::require_staff()?;

    // Join the account (for the display name) and the character (for level/class); both are LEFT so a
    // report survives a deleted account or character — the fields just fall back / go `None`.
    let row: Option<BugReportRow> = sqlx::query_as(
        "SELECT b.id, b.account_id, coalesce(a.username, b.character_name), b.character_name, \
                c.level, c.class, b.report_type, b.suggestion, b.content, b.status, b.dev_notes, \
                jsonb_pretty(b.metadata), b.reported_at, b.updated_at \
         FROM support.bug_report b \
         LEFT JOIN realm.account a ON a.id = b.account_id \
         LEFT JOIN vanilla.character c ON c.guid = b.character_guid \
         WHERE b.id = $1",
    )
    .bind(id)
    .fetch_optional(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not load bug report: {err}")))?;

    let Some((
        id,
        account_id,
        account_name,
        character_name,
        level,
        class,
        report_type,
        suggestion,
        content,
        status,
        dev_notes,
        metadata,
        reported_at,
        updated_at,
    )) = row
    else {
        return Err(ServerFnError::new("Bug report not found."));
    };

    let viewer_id = i32::try_from(user.id).unwrap_or(i32::MAX);
    let can_edit_content = account_id == viewer_id && is_editable(&status);

    Ok(BugReportDetail {
        id,
        account_name,
        character_name,
        level,
        class,
        report_type,
        suggestion,
        content,
        status,
        dev_notes,
        metadata,
        reported_at,
        updated_at,
        can_edit_content,
    })
}

/// Save a report's triage state — status, category, and notes — in one edit (staff only). Stamps
/// `updated_at`. The `suggestion` flag is kept in lockstep with the category: it is set exactly when
/// the category is [`SUGGESTION_TYPE`], so re-categorising a report also (un)marks it a suggestion.
#[server(SetBugReportTriage, "/api")]
pub async fn set_bug_report_triage(
    id: i32,
    status: String,
    report_type: String,
    dev_notes: String,
) -> Result<(), ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    self::ssr::require_staff()?;
    if !BUG_STATUSES.contains(&status.as_str()) {
        return Err(ServerFnError::new("Unknown status."));
    }
    if !REPORT_TYPES.contains(&report_type.as_str()) {
        return Err(ServerFnError::new("Unknown category."));
    }
    let suggestion = report_type == SUGGESTION_TYPE;

    let now = self::ssr::now_secs();
    let affected = sqlx::query(
        "UPDATE support.bug_report \
         SET status = $1, report_type = $2, suggestion = $3, dev_notes = $4, updated_at = $5 \
         WHERE id = $6",
    )
    .bind(&status)
    .bind(&report_type)
    .bind(suggestion)
    .bind(dev_notes.trim())
    .bind(now)
    .bind(id)
    .execute(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not update report: {err}")))?
    .rows_affected();
    if affected == 0 {
        return Err(ServerFnError::new("Bug report not found."));
    }
    Ok(())
}

/// Replace the description of one of the caller's *own* bug reports, while it is still open. This is
/// the "complement a quick in-game report with more detail" path: the reporter expands the 200-char
/// field report into full repro steps, from the report's own detail page. Ownership and editability
/// are enforced server-side — a report the caller doesn't own reads as "not found", and one staff have
/// already closed ([`is_editable`] is false) is rejected without change. Stamps `updated_at`; the
/// harvested `metadata` snapshot is never touched (it records the report's original context).
#[server(EditMyBugReport, "/api")]
pub async fn edit_my_bug_report(id: i32, content: String) -> Result<(), ServerFnError> {
    let pool = expect_context::<crate::app::DbPool>();
    let user = self::ssr::current_user()?;
    let account_id = i32::try_from(user.id).unwrap_or(i32::MAX);

    let content = content.trim();
    if content.is_empty() {
        return Err(ServerFnError::new("A bug report can't be empty."));
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ServerFnError::new(
            "That description is too long — please trim it.",
        ));
    }

    // Look up the owner + status first, so a report that exists but isn't editable gets a precise
    // message ("closed by staff") rather than the generic not-found the WHERE-scoped UPDATE would
    // otherwise yield. A report owned by someone else is indistinguishable from a missing one.
    let existing: Option<(i32, String)> =
        sqlx::query_as("SELECT account_id, status FROM support.bug_report WHERE id = $1")
            .bind(id)
            .fetch_optional(&pool)
            .await
            .map_err(|err| ServerFnError::new(format!("Could not load bug report: {err}")))?;
    match existing {
        None => return Err(ServerFnError::new("Bug report not found.")),
        Some((owner, _)) if owner != account_id => {
            return Err(ServerFnError::new("Bug report not found."));
        }
        Some((_, status)) if !is_editable(&status) => {
            return Err(ServerFnError::new(
                "This report has been closed by staff and can no longer be edited.",
            ));
        }
        Some(_) => {}
    }

    // Re-assert ownership + editability in the UPDATE itself, so a status change racing between the
    // check above and here can't slip an edit into a report staff just closed. The editable set is
    // bound (`= ANY`) from [`EDITABLE_STATUSES`], so this guard can never drift from [`is_editable`].
    let now = self::ssr::now_secs();
    let affected = sqlx::query(
        "UPDATE support.bug_report SET content = $1, updated_at = $2 \
         WHERE id = $3 AND account_id = $4 AND status = ANY($5::text[])",
    )
    .bind(content)
    .bind(now)
    .bind(id)
    .bind(account_id)
    .bind(&EDITABLE_STATUSES[..])
    .execute(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not update bug report: {err}")))?
    .rows_affected();
    if affected == 0 {
        return Err(ServerFnError::new("This report can no longer be edited."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        BUG_STATUSES, CLOSED_STATUSES, EDITABLE_STATUSES, OPEN_STATUSES, REPORT_TYPES, is_editable,
        status_label,
    };

    #[test]
    fn status_label_maps_known_and_unknown() {
        // Arrange / Act / Assert.
        assert_eq!(status_label("new"), "New");
        assert_eq!(status_label("wont_fix"), "Won't fix");
        assert_eq!(status_label("bogus"), "Unknown");
    }

    #[test]
    fn every_status_has_a_label() {
        // Assert — no status renders as the "Unknown" fallback.
        for s in BUG_STATUSES {
            assert_ne!(status_label(s), "Unknown", "status {s} lacks a label");
        }
    }

    #[test]
    fn class_name_maps_vanilla_ids_and_unknown() {
        // Arrange / Act / Assert.
        assert_eq!(super::class_name(1), "Warrior");
        assert_eq!(super::class_name(11), "Druid");
        assert_eq!(super::class_name(6), "?");
    }

    #[test]
    fn only_open_reports_are_reporter_editable() {
        // Assert — the non-terminal states (incl. ready_for_test) are editable; the terminal triage
        // decisions are locked.
        assert!(is_editable("new"));
        assert!(is_editable("in_progress"));
        assert!(is_editable("ready_for_test"));
        assert!(!is_editable("resolved"));
        assert!(!is_editable("wont_fix"));
        assert!(!is_editable("duplicate"));
    }

    #[test]
    fn editable_set_matches_the_open_set() {
        // Assert — a report is editable exactly while it is open (the SQL guard binds this same set).
        assert_eq!(EDITABLE_STATUSES, OPEN_STATUSES);
        for s in EDITABLE_STATUSES {
            assert!(is_editable(s));
        }
    }

    #[test]
    fn open_and_closed_partition_all_statuses() {
        // Assert — every status is in exactly one tab: the union covers BUG_STATUSES and the sets are
        // disjoint. This is what lets the "Open"/"Closed" tabs bind these arrays directly.
        for s in BUG_STATUSES {
            let in_open = OPEN_STATUSES.contains(&s);
            let in_closed = CLOSED_STATUSES.contains(&s);
            assert!(in_open ^ in_closed, "status {s} must be in exactly one tab");
        }
        assert_eq!(
            OPEN_STATUSES.len() + CLOSED_STATUSES.len(),
            BUG_STATUSES.len()
        );
    }

    #[test]
    fn report_types_match_the_addon_dropdown() {
        // Assert — twelve categories, in order, first and last pinned, with Instance before Other.
        assert_eq!(REPORT_TYPES.len(), 12);
        assert_eq!(REPORT_TYPES[0], "Quest");
        assert_eq!(REPORT_TYPES[9], "Instance / Dungeon / Raid");
        assert_eq!(REPORT_TYPES[10], "Other");
        assert_eq!(REPORT_TYPES[11], "Bot");
    }
}
