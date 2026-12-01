//! Stage 1: everything that must be true before a single row is written.
//!
//! Every check accumulates and the stage aborts once, listing all of it. Reporting only the first
//! problem turns one bad migration into N sequential ones, and the operator has to re-read a
//! production database between each — the same reasoning as the content importer's column-drift
//! preflight, applied to player data.

use std::collections::{BTreeSet, HashSet};

use anyhow::{Context, Result, bail};
use sqlx::{PgPool, Postgres, Transaction};

use crate::clients::MariaDb;

use super::report::{Report, Topic};
use super::row::Row;
use super::scope::{Scope, in_list};

/// A target row that must be deleted before the migration can use its name.
pub enum Eviction {
    /// A bot character holding a name an incoming human owns.
    Character {
        /// The target `vanilla.character.guid`.
        guid: i32,
        /// The name being freed.
        name: String,
    },
    /// A bot account holding a username an incoming account owns, plus every character on it.
    Account {
        /// The target `realm.account.id`.
        id: i32,
        /// The username being freed.
        username: String,
    },
}

impl Eviction {
    /// How this eviction reads in the confirmation prompt.
    pub fn label(&self) -> String {
        match self {
            Self::Character { guid, name } => format!("bot character {name:?} (guid {guid})"),
            Self::Account { id, username } => format!("bot account {username:?} (id {id})"),
        }
    }
}

/// What stage 1 decided, consumed by the stages that follow.
#[derive(Default)]
pub struct Plan {
    /// Target rows to delete so incoming names are free.
    pub evictions: Vec<Eviction>,
    /// Item template entries absent from the target's content; their instances are skipped.
    pub dropped_item_entries: HashSet<i64>,
    /// Quest ids absent from the target's content.
    pub dropped_quests: HashSet<i64>,
    /// Spell ids absent from the target's content.
    pub dropped_spells: HashSet<i64>,
    /// Non-fatal findings surfaced in the confirmation prompt.
    pub warnings: Vec<String>,
}

impl Plan {
    /// Whether an item instance of `entry` can be migrated.
    pub fn keeps_item(&self, entry: i64) -> bool {
        !self.dropped_item_entries.contains(&entry)
    }
}

/// Runs every pre-flight check, returning the plan or an error naming all the problems at once.
///
/// # Errors
/// Returns an error if a query fails, if content drift is present without `allow_drift`, if an
/// incoming name is held by a real player character, or if a petition would be orphaned.
pub async fn run(
    source: &MariaDb,
    pool: &PgPool,
    scope: &Scope,
    allow_drift: bool,
    truncate: bool,
    report: &mut Report,
) -> Result<Plan> {
    let mut plan = Plan::default();
    let mut fatal: Vec<String> = Vec::new();

    online_check(pool, &mut plan).await?;
    privilege_summary(scope, report);
    content_drift(
        source,
        pool,
        scope,
        allow_drift,
        &mut plan,
        report,
        &mut fatal,
    )
    .await?;
    name_collisions(pool, scope, truncate, &mut plan, report, &mut fatal).await?;
    // Source-vs-source, both of them, so `--truncate` does not make either moot.
    guild_name_case_collisions(source, scope, &mut fatal)?;
    petition_guard(source, scope, &mut fatal)?;

    if !fatal.is_empty() {
        bail!(
            "pre-flight failed — nothing was written:\n  {}",
            fatal.join("\n  ")
        );
    }
    tracing::info!(
        evictions = plan.evictions.len(),
        warnings = plan.warnings.len(),
        "pre-flight passed"
    );
    Ok(plan)
}

/// Warns if a world server looks live. Decision 13 of the plan chose warn-and-proceed here.
///
/// The hazard is specific and worth naming in full: OMaNGOS allocates item, mail, auction and pet
/// identifiers from in-process atomics seeded from `MAX(...)` at world-server boot, not from
/// database sequences. A server that booted before this migration keeps issuing identifiers from
/// its stale seed and will overwrite the rows written here — silently, and long after the fact.
async fn online_check(pool: &PgPool, plan: &mut Plan) -> Result<()> {
    let recent: Option<i64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (now() - (started_at + make_interval(secs => uptime_secs))))::bigint \
         FROM realm.uptime ORDER BY started_at DESC LIMIT 1",
    )
    .fetch_optional(pool)
    .await
    .context("reading realm.uptime")?
    .flatten();

    // A heartbeat inside five minutes means a server is almost certainly still running.
    if let Some(age) = recent.filter(|age| *age < 300) {
        plan.warnings.push(format!(
            "a world server heartbeat is {age}s old — item/mail/auction/pet ids come from \
             in-process counters seeded at BOOT, so a running server will keep issuing ids from its \
             stale seed and OVERWRITE the rows this migration writes. Stop the world server."
        ));
    }
    Ok(())
}

/// Lists every account arriving with GM privilege.
///
/// This runs in pre-flight rather than during the account insert so that `--dry-run` and the
/// confirmation prompt both show it. Minting level-3 GMs as a side effect of a data migration is
/// precisely the kind of thing an operator must see *before* approving the run, not discover in the
/// report afterwards.
fn privilege_summary(scope: &Scope, report: &mut Report) {
    for account in &scope.accounts {
        if account.gm_level > 0 {
            report.note(
                Topic::Privilege,
                format!(
                    "`{}` (source id {}) arrives with security_level {}",
                    account.username, account.id, account.gm_level
                ),
            );
        }
    }
}

/// Checks every referenced item entry, quest and spell against the target's content tables.
///
/// Faction, skill and taxi-node ids are deliberately *not* checked: they are DBC-driven and have no
/// world-DB table to validate against, so a check here would be theatre. That limit is reported
/// rather than left implicit.
async fn content_drift(
    source: &MariaDb,
    pool: &PgPool,
    scope: &Scope,
    allow_drift: bool,
    plan: &mut Plan,
    report: &mut Report,
    fatal: &mut Vec<String>,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());

    let items = distinct_ids(
        source,
        &format!(
            "SELECT DISTINCT itemEntry FROM item_instance WHERE owner_guid IN ({guids}) \
             UNION SELECT DISTINCT item_template FROM mail_items WHERE receiver IN ({guids}) \
             UNION SELECT DISTINCT item_template FROM auction WHERE itemowner IN ({guids})"
        ),
    )?;
    let quests = distinct_ids(
        source,
        &format!("SELECT DISTINCT quest FROM character_queststatus WHERE guid IN ({guids})"),
    )?;
    let spells = distinct_ids(
        source,
        &format!("SELECT DISTINCT spell FROM character_spell WHERE guid IN ({guids})"),
    )?;
    plan.dropped_item_entries = missing(pool, &items, "vanilla.item_template", "entry").await?;
    plan.dropped_quests = missing(pool, &quests, "vanilla.quest_template", "entry").await?;
    plan.dropped_spells = missing(pool, &spells, "vanilla.spell_template", "id").await?;

    let total =
        plan.dropped_item_entries.len() + plan.dropped_quests.len() + plan.dropped_spells.len();
    if total == 0 {
        return Ok(());
    }

    for (label, ids) in [
        ("item template", &plan.dropped_item_entries),
        ("quest", &plan.dropped_quests),
        ("spell", &plan.dropped_spells),
    ] {
        for id in ids.iter().collect::<BTreeSet<_>>() {
            let owners = owners_of(source, label, *id, &guids)?;
            report.note(
                Topic::ContentDrift,
                format!("{label} {id} is absent from the target content; affects {owners}"),
            );
        }
    }

    if allow_drift {
        plan.warnings.push(format!(
            "{total} content references are absent from the target and will be DROPPED \
             (--allow-content-drift)"
        ));
        return Ok(());
    }
    fatal.push(format!(
        "{total} content references are absent from the target world DB (see the report's \
         content-drift section). Either load matching classic-db content, or re-run with \
         --allow-content-drift to drop the affected rows."
    ));
    Ok(())
}

/// Names the characters affected by one missing content id, so the report is actionable.
fn owners_of(source: &MariaDb, label: &str, id: i64, guids: &str) -> Result<String> {
    let query = match label {
        "item template" => format!(
            "SELECT DISTINCT c.name FROM item_instance i JOIN characters c ON c.guid = i.owner_guid \
             WHERE i.itemEntry = {id} AND i.owner_guid IN ({guids}) ORDER BY c.name"
        ),
        "quest" => format!(
            "SELECT DISTINCT c.name FROM character_queststatus q JOIN characters c ON c.guid = q.guid \
             WHERE q.quest = {id} AND q.guid IN ({guids}) ORDER BY c.name"
        ),
        _ => format!(
            "SELECT DISTINCT c.name FROM character_spell s JOIN characters c ON c.guid = s.guid \
             WHERE s.spell = {id} AND s.guid IN ({guids}) ORDER BY c.name"
        ),
    };
    let names = source.query_lines(&query)?;
    if names.is_empty() {
        return Ok("no in-scope character".to_owned());
    }
    Ok(names.join(", "))
}

/// Reads a single-column id query from the source.
fn distinct_ids(source: &MariaDb, query: &str) -> Result<Vec<i64>> {
    let lines = source.query_lines(query)?;
    Row::parse_all(&lines, 1)?
        .iter()
        .map(|row| row.int(0))
        .collect()
}

/// Which of `ids` are absent from `table`.
async fn missing(pool: &PgPool, ids: &[i64], table: &str, column: &str) -> Result<HashSet<i64>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    // `AssertSqlSafe`: `table` and `column` are compile-time constants from the call sites; the ids
    // travel as a bound array, never interpolated.
    let rows: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT candidate FROM unnest($1::bigint[]) AS candidate \
         WHERE NOT EXISTS (SELECT 1 FROM {table} t WHERE t.{column}::bigint = candidate)"
    )))
    .bind(ids)
    .fetch_all(pool)
    .await
    .with_context(|| format!("checking ids against {table}"))?;
    Ok(rows.into_iter().collect())
}

/// Resolves incoming character-name and account-username collisions.
///
/// A bot holder is evicted — bots are regenerated on demand and their names are meaningless, while
/// the human's name is the identity this migration exists to preserve. A *player* holder is fatal:
/// that means a re-run or a genuine conflict, and silently picking a winner would be the wrong call.
async fn name_collisions(
    pool: &PgPool,
    scope: &Scope,
    truncate: bool,
    plan: &mut Plan,
    report: &mut Report,
    fatal: &mut Vec<String>,
) -> Result<()> {
    // Nothing in the target can collide with anything when the target's player data is about to be
    // deleted in full. Checking anyway would abort the wipe-and-migrate cutover on names it is
    // itself about to remove — and there would be no way forward but deleting them by hand.
    if truncate {
        report.note(
            Topic::EvictedBots,
            "Name-collision checks were skipped: --truncate deletes every existing character and \
             account before the migration writes, so no incoming name can be contested.",
        );
        return Ok(());
    }
    let names: Vec<String> = scope
        .characters
        .iter()
        .map(|c| c.name.to_lowercase())
        .collect();
    if !names.is_empty() {
        let rows: Vec<(i32, String, Option<String>)> = sqlx::query_as(
            "SELECT c.guid, c.name, a.kind::text \
             FROM vanilla.character c \
             LEFT JOIN realm.account a ON a.id = c.account_id \
             WHERE lower(c.name) = ANY($1) AND c.delete_date IS NULL",
        )
        .bind(&names)
        .fetch_all(pool)
        .await
        .context("checking incoming character names against the target")?;
        for (guid, name, kind) in rows {
            if kind.as_deref() == Some("bot") {
                report.note(
                    Topic::EvictedBots,
                    format!(
                        "bot character {name:?} (target guid {guid}) will be deleted so the \
                         incoming character can keep its name"
                    ),
                );
                plan.evictions.push(Eviction::Character { guid, name });
            } else {
                fatal.push(format!(
                    "character name {name:?} is already held by a PLAYER character (guid {guid}); \
                     resolve it by hand — this migration will not choose between two people"
                ));
            }
        }
    }

    let usernames: Vec<String> = scope
        .accounts
        .iter()
        .map(|a| a.username.to_lowercase())
        .collect();
    if usernames.is_empty() {
        return Ok(());
    }
    let rows: Vec<(i32, String, String)> = sqlx::query_as(
        "SELECT id, username, kind::text FROM realm.account WHERE lower(username) = ANY($1)",
    )
    .bind(&usernames)
    .fetch_all(pool)
    .await
    .context("checking incoming usernames against the target")?;
    for (id, username, kind) in rows {
        if kind == "bot" {
            report.note(
                Topic::EvictedBots,
                format!(
                    "bot account {username:?} (target id {id}) and its characters will be deleted \
                     so the incoming account can keep its username"
                ),
            );
            plan.evictions.push(Eviction::Account { id, username });
        } else {
            fatal.push(format!(
                "username {username:?} is already held by a PLAYER account (id {id}); \
                 resolve it by hand"
            ));
        }
    }
    Ok(())
}

/// `vanilla.guild.name` is a plain case-sensitive `UNIQUE`, while the source collates
/// `utf8_general_ci`. Two source guilds differing only in case are legal upstream and would both
/// insert here — producing two guilds the client cannot tell apart. Catch it before it happens.
fn guild_name_case_collisions(
    source: &MariaDb,
    scope: &Scope,
    fatal: &mut Vec<String>,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());
    let query = format!(
        "SELECT LOWER(g.name), COUNT(*), GROUP_CONCAT(g.name SEPARATOR ' | ') \
         FROM guild g WHERE g.guildid IN \
             (SELECT DISTINCT guildid FROM guild_member WHERE guid IN ({guids})) \
         GROUP BY LOWER(g.name) HAVING COUNT(*) > 1"
    );
    for row in Row::parse_all(&source.query_lines(&query)?, 3)? {
        fatal.push(format!(
            "surviving guilds {:?} differ only in case, but vanilla.guild.name is a \
             case-SENSITIVE unique index — rename one upstream first",
            row.str(2)?
        ));
    }
    Ok(())
}

/// Petitions (guild charters mid-signature) are out of scope. On the realm this was written against
/// all 64 belong to bots, so the exclusion costs nothing — but if that ever stops being true the
/// migration would silently destroy a real player's charter, so assert it instead of assuming it.
fn petition_guard(source: &MariaDb, scope: &Scope, fatal: &mut Vec<String>) -> Result<()> {
    let guids = in_list(&scope.character_guids());
    let query = format!(
        "SELECT COUNT(*) FROM petition WHERE ownerguid IN ({guids}) \
         UNION ALL SELECT COUNT(*) FROM petition_sign WHERE playerguid IN ({guids})"
    );
    let rows = Row::parse_all(&source.query_lines(&query)?, 1)?;
    let owned = rows.first().map(|r| r.int(0)).transpose()?.unwrap_or(0);
    let signed = rows.get(1).map(|r| r.int(0)).transpose()?.unwrap_or(0);
    if owned > 0 || signed > 0 {
        fatal.push(format!(
            "{owned} petition(s) are owned and {signed} signed by in-scope characters, but \
             petitions are out of scope — migrating would silently destroy a real guild charter. \
             Widen the scope or resolve the charters upstream first."
        ));
    }
    Ok(())
}

/// Stage 4: delete the target rows stage 1 marked, freeing the names.
///
/// # Errors
/// Returns an error if a delete fails.
pub async fn evict(tx: &mut Transaction<'_, Postgres>, plan: &Plan) -> Result<()> {
    for eviction in &plan.evictions {
        match eviction {
            Eviction::Character { guid, .. } => delete_characters(tx, &[*guid]).await?,
            Eviction::Account { id, .. } => {
                let guids: Vec<i32> =
                    sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                        .bind(id)
                        .fetch_all(&mut **tx)
                        .await
                        .context("listing a bot account's characters")?;
                delete_characters(tx, &guids).await?;
                sqlx::query("DELETE FROM realm.account WHERE id = $1")
                    .bind(id)
                    .execute(&mut **tx)
                    .await
                    .context("deleting a bot account")?;
            }
        }
    }
    Ok(())
}

/// Deletes characters and every row that does **not** cascade from `vanilla.character`.
///
/// These cascade and need no help: `character_account_data`, `character_action`, `character_aura`,
/// `character_inventory`, `character_quest`, `character_reputation`, `character_skill`,
/// `character_spell`, `character_stats`, `gm_ticket`, and `item_instance` (which in turn cascades
/// `character_gifts`, `character_inventory` and `item_loot`).
///
/// These do not, because their guid columns are bare `bigint`s with no foreign key — miss one and
/// the eviction leaves orphans pointing at a guid the next character to be created will reuse.
async fn delete_characters(tx: &mut Transaction<'_, Postgres>, guids: &[i32]) -> Result<()> {
    if guids.is_empty() {
        return Ok(());
    }
    let wide: Vec<i64> = guids.iter().map(|guid| i64::from(*guid)).collect();

    for (sql, bind_wide) in [
        (
            "DELETE FROM vanilla.pet_spell WHERE pet_number IN \
          (SELECT pet_number FROM vanilla.character_pet WHERE owner_guid = ANY($1))",
            true,
        ),
        (
            "DELETE FROM vanilla.character_pet WHERE owner_guid = ANY($1)",
            true,
        ),
        (
            "DELETE FROM vanilla.character_stable WHERE owner_guid = ANY($1)",
            true,
        ),
        (
            "DELETE FROM vanilla.character_social WHERE char_guid = ANY($1) OR contact_guid = ANY($1)",
            true,
        ),
        (
            "DELETE FROM vanilla.mail WHERE receiver_guid = ANY($1) OR sender_guid = ANY($1)",
            true,
        ),
        (
            "DELETE FROM vanilla.auction WHERE owner_guid = ANY($1) OR bidder_guid = ANY($1)",
            true,
        ),
        (
            "DELETE FROM vanilla.guild_member WHERE player_guid = ANY($1)",
            true,
        ),
        (
            "DELETE FROM vanilla.character_honor_cp WHERE character_guid = ANY($1)",
            false,
        ),
        (
            "DELETE FROM vanilla.character_spell_cooldown WHERE character_guid = ANY($1)",
            false,
        ),
        (
            "DELETE FROM vanilla.character_battleground_data WHERE character_guid = ANY($1)",
            false,
        ),
    ] {
        let query = sqlx::query(sql);
        let query = if bind_wide {
            query.bind(&wide)
        } else {
            query.bind(guids)
        };
        query
            .execute(&mut **tx)
            .await
            .with_context(|| format!("evicting rows: {sql}"))?;
    }

    sqlx::query("DELETE FROM vanilla.character WHERE guid = ANY($1)")
        .bind(guids)
        .execute(&mut **tx)
        .await
        .context("deleting evicted characters")?;
    Ok(())
}
