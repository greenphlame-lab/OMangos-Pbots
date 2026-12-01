//! In-game bug/suggestion report row, relocated verbatim from [`super`](super).
//!
//! The `support.bug_report` staging row with its constructors and insert, plus the target-entity
//! snapshot helper. The map-coupled `/bug` handler stays on `MapState`. Byte-identical moves —
//! bodies, doc comments, and `upstream:` provenance tags are carried unchanged; the impl's
//! constructors/insert widened to `pub(crate)` for the map-side call sites.

use db::PgPool;
use shared::ObjectGuid;

use super::now_unix;
use crate::entities::{self, Entity};

/// One `support.bug_report` row: an in-game `/bug` or `/suggestion` ready to persist. Built from the
/// reporting player (its account, character guid + name, and connecting client build) plus the realm it
/// was filed on, so the shared cross-expansion table attributes each report to its origin.
/// upstream: `WorldSession::HandleBugOpcode`'s `bugreport` INSERT (extended with realm/build/name).
pub(crate) struct BugReportRow {
    realm_id: i32,
    client_build: i32,
    account_id: i32,
    pub(crate) character_guid: i32,
    character_name: String,
    suggestion: bool,
    report_type: String,
    content: String,
    reported_at: i64,
    /// Server-harvested context snapshot, serialized as a JSON object string (bound into the `jsonb`
    /// column). Empty object (`"{}"`) for the native `CMSG_BUG` path, which carries no metadata; the
    /// custom addon path fills it via [`BugReportRow::with_metadata`].
    metadata: String,
}

impl BugReportRow {
    /// Assembles a row from its raw fields, stamped at the current time. The wide `u32` ids are
    /// reinterpreted into the table's signed columns by bit pattern (a realm/guid/account/build never
    /// exceeds `i32::MAX` in practice, and the value round-trips on read).
    #[expect(clippy::too_many_arguments)] // one parameter per persisted column; a struct adds no clarity.
    pub(crate) fn new(
        realm_id: u32,
        client_build: u32,
        account_id: u32,
        character_guid: u32,
        character_name: String,
        suggestion: bool,
        report_type: &str,
        content: &str,
    ) -> Self {
        Self {
            realm_id: i32::from_ne_bytes(realm_id.to_ne_bytes()),
            client_build: i32::from_ne_bytes(client_build.to_ne_bytes()),
            account_id: i32::from_ne_bytes(account_id.to_ne_bytes()),
            character_guid: i32::from_ne_bytes(character_guid.to_ne_bytes()),
            character_name,
            suggestion,
            report_type: report_type.to_owned(),
            content: content.to_owned(),
            reported_at: now_unix(),
            metadata: "{}".to_owned(),
        }
    }

    /// Attaches the harvested context snapshot (a serialized JSON object) to the row. Used by the
    /// custom addon report path; the native `CMSG_BUG` path leaves the default empty object.
    pub(crate) fn with_metadata(mut self, metadata: String) -> Self {
        self.metadata = metadata;
        self
    }

    /// Assembles a row from the reporting `player` and the `realm_id` it was filed on, plus the
    /// client's `suggestion` flag, `report_type` category, and `content`.
    pub(crate) fn from_player(
        realm_id: u32,
        player: &entities::Player,
        suggestion: bool,
        report_type: &str,
        content: &str,
    ) -> Self {
        Self::new(
            realm_id,
            player.client_build,
            player.account_id,
            player.guid.counter(),
            player.name.clone(),
            suggestion,
            report_type,
            content,
        )
    }

    /// Inserts the row into the shared `support.bug_report` table on `pool` (the world server's pool,
    /// which owns both the `realm`/`support` and `vanilla` schemas).
    pub(crate) async fn insert(&self, pool: &PgPool) -> Result<(), sqlx::Error> {
        sqlx::query!(
            // `$10::text::jsonb` parses the harvested JSON string into the jsonb column without
            // requiring sqlx's `json` feature (the parameter stays a plain text bind).
            "INSERT INTO support.bug_report \
             (realm_id, client_build, account_id, character_guid, character_name, \
              suggestion, report_type, content, reported_at, metadata) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10::text::jsonb)",
            self.realm_id,
            self.client_build,
            self.account_id,
            self.character_guid,
            self.character_name,
            self.suggestion,
            self.report_type,
            self.content,
            self.reported_at,
            self.metadata,
        )
        .execute(pool)
        .await
        .map(drop)
    }
}

/// Builds a [`bug_report::TargetSnapshot`] from a bug reporter's resolved target entity. Game objects
/// carry no health, so those fields read `0`; a player target has no template `entry`.
pub(crate) fn target_snapshot(
    guid: ObjectGuid,
    entity: &Entity,
) -> crate::bug_report::TargetSnapshot {
    use crate::bug_report::TargetSnapshot;
    match entity {
        Entity::Player(p) => TargetSnapshot {
            guid: guid.raw(),
            entry: 0,
            kind: "player",
            name: p.name.clone(),
            health: p.health,
            max_health: p.max_health,
        },
        Entity::Creature(c) => TargetSnapshot {
            guid: guid.raw(),
            entry: c.entry,
            kind: "creature",
            name: c.name.clone(),
            health: c.health,
            max_health: c.max_health,
        },
        Entity::GameObject(g) => TargetSnapshot {
            guid: guid.raw(),
            entry: g.entry,
            kind: "gameobject",
            name: String::new(),
            health: 0,
            max_health: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug_report_row_carries_its_fields_into_the_signed_columns() {
        // Arrange / Act
        let row = BugReportRow::new(
            2,
            5875,
            42,
            1337,
            "Anduin".to_owned(),
            true,
            "ui",
            "the button is missing",
        );

        // Assert: each id round-trips by bit pattern into the table's signed columns, and the
        // text/flag fields are carried verbatim.
        assert_eq!(row.realm_id, 2);
        assert_eq!(row.client_build, 5875);
        assert_eq!(row.account_id, 42);
        assert_eq!(row.character_guid, 1337);
        assert_eq!(row.character_name, "Anduin");
        assert!(row.suggestion);
        assert_eq!(row.report_type, "ui");
        assert_eq!(row.content, "the button is missing");
    }
}
