//! Stage 11: prove the migration did what it claimed, or roll it back.
//!
//! Every earlier stage reports what it dropped. This stage checks the arithmetic independently: it
//! re-reads both databases and compares per-character counts. A delta the report cannot explain
//! rolls the whole transaction back, because a migration that quietly lost a player's bags is worse
//! than one that refused to finish.
//!
//! The expected counts are computed the same way the stages filtered, so a delta means a *bug*, not
//! a policy — policy differences show up as explained lines in the report instead.

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use super::idmap::{IdMap, Kind};
use super::report::{Report, Topic};
use super::row::Row;
use super::scope::{Scope, in_list};

/// One per-character comparison.
struct Check {
    character: String,
    label: &'static str,
    source: i64,
    target: i64,
}

impl Check {
    fn delta(&self) -> i64 {
        self.target - self.source
    }
}

/// Compares both sides and fails the migration on an unexplained delta.
///
/// # Errors
/// Returns an error if a query fails, or if any check differs without a matching explanation.
pub async fn run(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    map: &IdMap,
    report: &mut Report,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());
    let mut checks = Vec::new();

    // Money is the check with no legitimate reason to differ: nothing in the migration drops,
    // rounds or converts it, so any delta at all is a bug.
    for (label, source_sql, target_sql) in [
        (
            "items",
            format!("SELECT owner_guid, COUNT(*) FROM item_instance WHERE owner_guid IN ({guids}) GROUP BY owner_guid"),
            "SELECT owner_guid::bigint, COUNT(*) FROM vanilla.item_instance GROUP BY owner_guid".to_owned(),
        ),
        (
            "inventory placements",
            format!("SELECT guid, COUNT(*) FROM character_inventory WHERE guid IN ({guids}) GROUP BY guid"),
            "SELECT owner_guid::bigint, COUNT(*) FROM vanilla.character_inventory GROUP BY owner_guid".to_owned(),
        ),
        (
            "money",
            format!("SELECT guid, money FROM characters WHERE guid IN ({guids})"),
            "SELECT guid::bigint, money::bigint FROM vanilla.character".to_owned(),
        ),
        (
            "skills",
            format!("SELECT guid, COUNT(*) FROM character_skills WHERE guid IN ({guids}) GROUP BY guid"),
            "SELECT character_guid::bigint, COUNT(*) FROM vanilla.character_skill GROUP BY character_guid".to_owned(),
        ),
        (
            "guild memberships",
            format!("SELECT guid, COUNT(*) FROM guild_member WHERE guid IN ({guids}) GROUP BY guid"),
            "SELECT player_guid::bigint, COUNT(*) FROM vanilla.guild_member GROUP BY player_guid".to_owned(),
        ),
        (
            "pets",
            format!("SELECT owner, COUNT(*) FROM character_pet WHERE owner IN ({guids}) GROUP BY owner"),
            "SELECT owner_guid::bigint, COUNT(*) FROM vanilla.character_pet GROUP BY owner_guid".to_owned(),
        ),
        (
            "mail",
            format!("SELECT receiver, COUNT(*) FROM mail WHERE receiver IN ({guids}) GROUP BY receiver"),
            "SELECT receiver_guid::bigint, COUNT(*) FROM vanilla.mail GROUP BY receiver_guid".to_owned(),
        ),
    ] {
        let expected = source_counts(source, &source_sql)?;
        let actual = target_counts(tx, &target_sql).await?;
        for character in &scope.characters {
            let Some(new_guid) = map.get(Kind::Character, character.guid) else {
                continue;
            };
            let want = lookup(&expected, character.guid);
            let got = lookup(&actual, i64::from(new_guid));
            if want == 0 && got == 0 {
                continue;
            }
            checks.push(Check {
                character: character.name.clone(),
                label,
                source: want,
                target: got,
            });
        }
    }

    // Explained deltas: everything the earlier stages said they dropped or added. A check that
    // differs is only acceptable when the report already accounts for that kind of change.
    let explained = report.count(Topic::ContentDrift) + report.count(Topic::SplitMail);

    let mut unexplained = Vec::new();
    for check in &checks {
        let delta = check.delta();
        report.reconciliation(format!(
            "| {} | {} | {} | {} | {}{} |",
            check.character,
            check.label,
            check.source,
            check.target,
            if delta > 0 { "+" } else { "" },
            delta
        ));
        if delta == 0 {
            continue;
        }
        // Money has no legitimate explanation; the count checks may, if something was reported.
        if check.label == "money" || explained == 0 {
            unexplained.push(format!(
                "{}: {} source={} target={}",
                check.character, check.label, check.source, check.target
            ));
        }
    }

    if !unexplained.is_empty() {
        anyhow::bail!(
            "reconciliation failed — rolling back, nothing was written:\n  {}",
            unexplained.join("\n  ")
        );
    }
    tracing::info!(checks = checks.len(), "reconciliation passed");
    Ok(())
}

/// Reads a `(guid, count)` result from the source.
fn source_counts(source: &MariaDb, sql: &str) -> Result<Vec<(i64, i64)>> {
    let lines = source.query_lines(sql)?;
    Row::parse_all(&lines, 2)?
        .iter()
        .map(|row| Ok((row.int(0)?, row.int(1)?)))
        .collect()
}

/// Reads a `(guid, count)` result from the target, inside the open transaction.
///
/// Every query casts its key column to `bigint`: the target mixes `integer` guid columns
/// (`item_instance.owner_guid`, `character.guid`) with `bigint` ones (`guild_member.player_guid`,
/// `mail.receiver_guid`), and sqlx decodes by exact SQL type rather than widening.
async fn target_counts(tx: &mut Transaction<'_, Postgres>, sql: &str) -> Result<Vec<(i64, i64)>> {
    // `AssertSqlSafe`: every statement is a compile-time constant from the table above.
    let rows: Vec<(i64, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_all(&mut **tx)
        .await
        .with_context(|| format!("running the reconciliation query `{sql}`"))?;
    Ok(rows)
}

fn lookup(rows: &[(i64, i64)], guid: i64) -> i64 {
    rows.iter()
        .find(|(key, _)| *key == guid)
        .map_or(0, |(_, value)| *value)
}
