//! Deciding what comes across.
//!
//! The filter is **evidence of a human**, not a name pattern: an account is in scope when it has at
//! least one row in `realmd.account_logons`. On the realm this was written against that is 9 of 214
//! accounts — the other 205 are the ike3 playerbot pool (`RNDBOT0`..`RNDBOT199`), four 2006 stock
//! seed accounts, and one GM account that was created but never used.
//!
//! The `RNDBOT` name pattern is deliberately *not* the default filter, only a cross-check reported
//! alongside it. `ai_playerbot_random_bots` is not the filter either, and must never become one: it
//! lists 11 genuine level-60 player characters that the bot system was driving, and filtering on it
//! would delete real players' alts.
//!
//! Silvermoon (our fork): `--include-bots` widens the scope to the playerbot pool as well, because
//! that realm's bots are its population and keep their names, gear and history across the move.
//! A bot account is one whose username matches `RNDBOT<n>`; it is written as `kind = 'bot'` so the
//! OMaNGOS login manager (which selects `kind = 'bot'` accounts by the `rndbot` prefix) drives it.
//! Accounts with a logon stay in scope exactly as upstream decides, whatever their name.

use anyhow::{Context, Result};

use crate::clients::MariaDb;

use super::row::Row;

/// One in-scope account, as read from `realmd`.
pub struct SourceAccount {
    /// `realmd.account.id`.
    pub id: i64,
    /// `realmd.account.username` — carried verbatim; the target's unique index is case-insensitive.
    pub username: String,
    /// `realmd.account.gmlevel`, which becomes `realm.account.security_level`.
    pub gm_level: i64,
    /// SRP6 verifier `v` as CMaNGOS stores it: big-endian hex from `BN_bn2hex`.
    pub verifier_hex: String,
    /// SRP6 salt `s`, same encoding as [`Self::verifier_hex`].
    pub salt_hex: String,
    /// `realmd.account.email`, NULL-preserving.
    pub email: Option<String>,
    /// `realmd.account.joindate`, which becomes `realm.account.created_at`.
    pub joindate: Option<String>,
    /// `realmd.account.lockedIp`. `0.0.0.0` upstream means "no lock" and becomes NULL here.
    pub locked_ip: Option<String>,
    /// Whether IP locking is enforced.
    pub locked: bool,
    /// Consecutive failed logins.
    pub failed_logins: i64,
    /// Client expansion level (0 for every account on a classic realm).
    pub expansion: i64,
    /// Client locale string.
    pub locale: String,
    /// `realmd.account.mutetime` as a unix second; `0` means not muted.
    pub mute_until: i64,
    /// The most recent `account_logons.ip`, since `realmd.account` has no `last_ip` column.
    pub last_ip: Option<String>,
    /// The most recent `account_logons.loginTime`, for the same reason.
    pub last_login: Option<String>,
    /// Whether this is a playerbot pool account (`RNDBOT<n>`), brought in by `--include-bots`.
    /// Always `false` without that flag.
    pub is_bot: bool,
}

/// One in-scope character's identity, as needed before the full row is read.
pub struct SourceCharacter {
    /// `characters.guid`.
    pub guid: i64,
    /// `characters.name`.
    pub name: String,
}

/// Everything the migration will touch on the source side.
pub struct Scope {
    /// The in-scope accounts, ordered by source id.
    pub accounts: Vec<SourceAccount>,
    /// The characters those accounts own, ordered by source guid.
    pub characters: Vec<SourceCharacter>,
    /// How many accounts exist in total, for the report's cross-check.
    pub total_accounts: i64,
    /// How many of those match the `RNDBOT<n>` playerbot pattern, for the report's cross-check.
    pub bot_pattern_accounts: i64,
    /// How many characters exist in total, for the report's cross-check.
    pub total_characters: i64,
}

impl Scope {
    /// The in-scope character guids, ordered.
    pub fn character_guids(&self) -> Vec<i64> {
        self.characters.iter().map(|c| c.guid).collect()
    }

    /// The in-scope account ids, ordered.
    pub fn account_ids(&self) -> Vec<i64> {
        self.accounts.iter().map(|a| a.id).collect()
    }
}

/// Renders `ids` as a SQL `IN` list. Empty yields `NULL`, which matches nothing — the correct
/// reading of "no accounts are in scope", and safer than emitting `IN ()`, which is a syntax error.
pub fn in_list(ids: &[i64]) -> String {
    if ids.is_empty() {
        return "NULL".to_owned();
    }
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// The `RNDBOT<n>` playerbot pool pattern, as a `MySQL` regular expression.
const BOT_ACCOUNT_PATTERN: &str = "^RNDBOT[0-9]+$";

/// Builds the in-scope account query. Without `include_bots` it is upstream's evidence-of-a-human
/// filter (an `account_logons` row); with it, `RNDBOT<n>` accounts join the scope and are flagged.
/// The logon join is a `LEFT JOIN` either way so bot accounts, which never log on, still read.
fn account_query(realmd: &str, include_bots: bool) -> String {
    let (is_bot, filter) = if include_bots {
        (
            format!("(a.username REGEXP '{BOT_ACCOUNT_PATTERN}')"),
            format!("m.accountId IS NOT NULL OR a.username REGEXP '{BOT_ACCOUNT_PATTERN}'"),
        )
    } else {
        ("0".to_owned(), "m.accountId IS NOT NULL".to_owned())
    };
    format!(
        "SELECT a.id, a.username, a.gmlevel, a.v, a.s, COALESCE(a.email, ''), a.joindate, a.lockedIp, \
                a.locked, a.failed_logins, a.expansion, a.locale, a.mutetime, COALESCE(l.ip, ''), \
                l.loginTime, {is_bot} \
         FROM {realmd}.account a \
         LEFT JOIN (SELECT accountId, MAX(id) AS last_id FROM {realmd}.account_logons GROUP BY accountId) m \
              ON m.accountId = a.id \
         LEFT JOIN {realmd}.account_logons l ON l.id = m.last_id \
         WHERE {filter} \
         ORDER BY a.id"
    )
}

/// Resolves the migration's scope from the source databases.
///
/// # Errors
/// Returns an error if a source query fails or a row is malformed.
pub fn resolve(source: &MariaDb, realmd_db: &str, include_bots: bool) -> Result<Scope> {
    let realmd = crate::clients::quote_ident_mysql(realmd_db);

    // The latest logon per account, joined in so `last_ip`/`last_login` have a source: modern
    // CMaNGOS moved both out of `account` into `account_logons`, and tooling that expects the old
    // columns silently reads nothing.
    let account_query = account_query(&realmd, include_bots);
    let lines = source
        .query_lines(&account_query)
        .context("reading the in-scope accounts from realmd")?;
    let rows = Row::parse_all(&lines, 16).context("parsing realmd.account rows")?;

    let mut accounts = Vec::with_capacity(rows.len());
    for row in &rows {
        accounts.push(SourceAccount {
            id: row.int(0)?,
            username: row.str(1)?.to_owned(),
            gm_level: row.int(2)?,
            verifier_hex: row.str(3)?.to_owned(),
            salt_hex: row.str(4)?.to_owned(),
            email: row
                .opt_str(5)?
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            joindate: row.opt_str(6)?.map(str::to_owned),
            // Upstream's "no lock" sentinel is the literal `0.0.0.0`, not NULL; the target column is
            // `inet` and nullable, so the sentinel becomes an honest absence.
            locked_ip: row
                .opt_str(7)?
                .filter(|ip| !ip.is_empty() && *ip != "0.0.0.0")
                .map(str::to_owned),
            locked: row.int(8)? != 0,
            failed_logins: row.int(9)?,
            expansion: row.int(10)?,
            locale: row.str(11)?.to_owned(),
            mute_until: row.int(12)?,
            last_ip: row
                .opt_str(13)?
                .filter(|ip| !ip.is_empty())
                .map(str::to_owned),
            last_login: row.opt_str(14)?.map(str::to_owned),
            is_bot: row.int(15)? != 0,
        });
    }

    let ids = in_list(&accounts.iter().map(|a| a.id).collect::<Vec<_>>());
    let character_query =
        format!("SELECT guid, name FROM characters WHERE account IN ({ids}) ORDER BY guid");
    let lines = source
        .query_lines(&character_query)
        .context("reading the in-scope characters")?;
    let characters = Row::parse_all(&lines, 2)
        .context("parsing characters rows")?
        .iter()
        .map(|row| {
            Ok(SourceCharacter {
                guid: row.int(0)?,
                name: row.str(1)?.to_owned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;

    let counts = source.query_lines(&format!(
        "SELECT (SELECT COUNT(*) FROM {realmd}.account), \
                (SELECT COUNT(*) FROM {realmd}.account WHERE username REGEXP '{BOT_ACCOUNT_PATTERN}'), \
                (SELECT COUNT(*) FROM characters)"
    ))?;
    let counts = Row::parse_all(&counts, 3).context("parsing the source cross-check counts")?;
    let counts = counts.first().context("no cross-check counts returned")?;

    Ok(Scope {
        accounts,
        characters,
        total_accounts: counts.int(0)?,
        bot_pattern_accounts: counts.int(1)?,
        total_characters: counts.int(2)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `IN ()` is a `MySQL` syntax error, so an empty scope has to render as something that parses
    /// and matches nothing — otherwise "no accounts in scope" crashes instead of doing nothing.
    #[test]
    fn an_empty_scope_renders_as_a_predicate_that_matches_nothing() {
        assert_eq!(in_list(&[]), "NULL");
    }

    #[test]
    fn ids_render_as_a_comma_list() {
        assert_eq!(in_list(&[5, 206, 214]), "5,206,214");
    }

    /// Without `--include-bots` the scope must stay upstream's: only accounts with a logon, and no
    /// account flagged as a bot — otherwise a plain run would quietly start carrying the bot pool.
    #[test]
    fn the_default_scope_is_accounts_with_a_logon_and_flags_no_bots() {
        let query = account_query("`realmd`", false);

        assert!(query.contains("WHERE m.accountId IS NOT NULL ORDER BY"));
        assert!(query.contains("l.loginTime, 0 FROM"));
        assert!(!query.contains("RNDBOT"));
    }

    /// With `--include-bots` the bot pool joins the scope and is flagged, while accounts with a
    /// logon stay in regardless of their name.
    #[test]
    fn include_bots_adds_the_rndbot_pool_and_flags_it() {
        let query = account_query("`realmd`", true);

        assert!(
            query.contains("WHERE m.accountId IS NOT NULL OR a.username REGEXP '^RNDBOT[0-9]+$'")
        );
        assert!(query.contains("l.loginTime, (a.username REGEXP '^RNDBOT[0-9]+$') FROM"));
        assert!(query.contains("LEFT JOIN (SELECT accountId"));
    }
}
