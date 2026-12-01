//! Accounts and credentials: `realmd.account` -> `realm.account`.
//!
//! Players keep the password they already had. CMaNGOS stores the SRP6 verifier `v` and salt `s` as
//! hex strings produced by `BN_bn2hex`, which is **big-endian**; `wow_srp` — and therefore
//! `realm.account.salt` / `password_verifier` — wants the same numbers as **little-endian** fixed-
//! width bytes. The conversion is a hex decode and a reverse, and because the verifier is bound to
//! the username (`x = SHA1(s ‖ SHA1(USER:PASS))`) and usernames carry over unchanged, the migrated
//! verifier authenticates real client logins untouched.
//!
//! upstream: classic/src/shared/Auth/SRP6.cpp (`SRP6::CalculateVerifier`, `BigNumber::AsHexStr`)

use anyhow::{Context, Result, bail};
use sqlx::{Postgres, Transaction};

use super::idmap::{IdMap, Kind};
use super::report::{Report, Topic};
use super::scope::{Scope, SourceAccount};

/// Byte width of the SRP6 large numbers (256-bit): `N`, `v`, `s`.
const KEY_LEN: usize = 32;

/// Decodes a CMaNGOS `BN_bn2hex` string into the little-endian fixed-width bytes `wow_srp` stores.
///
/// # Errors
/// Returns an error if the text is not hex, or is not exactly [`KEY_LEN`] bytes wide.
///
/// The width is checked rather than left-padded on purpose. `BN_bn2hex` drops leading zero bytes,
/// and CMaNGOS's own verifier derivation hashes `s.AsByteArray()` at its *natural* width — so a
/// salt with a leading zero byte was hashed as 31 bytes upstream and would need 31 bytes here to
/// reproduce the same verifier. Zero-padding it to 32 would produce a credential that silently
/// fails to authenticate. Refusing is the honest outcome; that account needs a password reset.
pub fn hex_to_le_bytes(hex: &str, field: &str, username: &str) -> Result<Vec<u8>> {
    let hex = hex.trim();
    if hex.is_empty() {
        bail!("account {username:?} has no SRP6 {field}; it cannot be migrated with its password");
    }
    if hex.len() != KEY_LEN * 2 {
        bail!(
            "account {username:?} has a {} hex-digit SRP6 {field}, expected {}. \
             CMaNGOS drops leading zero bytes and hashes the salt at its natural width, so padding \
             this would produce a verifier that never authenticates — reset this password instead",
            hex.len(),
            KEY_LEN * 2
        );
    }
    let mut bytes = Vec::with_capacity(KEY_LEN);
    for index in (0..hex.len()).step_by(2) {
        let pair = hex
            .get(index..index + 2)
            .context("hex string split off a character boundary")?;
        bytes.push(
            u8::from_str_radix(pair, 16)
                .with_context(|| format!("account {username:?} has a non-hex SRP6 {field}"))?,
        );
    }
    // `BN_bn2hex` is big-endian; the column and `wow_srp` are little-endian.
    bytes.reverse();
    Ok(bytes)
}

/// Silvermoon (our fork): decodes a pool bot's credential, left-padding a short one to full width.
///
/// Playerbots log in in-process and never through SRP6, so a bot account's verifier is never checked.
/// The Silvermoon realm holds one bot (`RNDBOT127`) whose verifier `BN_bn2hex` printed at 62 digits;
/// refusing it would block the whole bot pool. Padding keeps the same number; whether it would still
/// authenticate a password login does not matter for an account nobody logs in to. Returns the bytes
/// and whether padding was needed, so the run report can say which bots were touched.
///
/// # Errors
/// Returns an error if the text is not hex or is wider than [`KEY_LEN`] bytes.
pub fn bot_hex_to_le_bytes(hex: &str, field: &str, username: &str) -> Result<(Vec<u8>, bool)> {
    let hex = hex.trim();
    if hex.len() >= KEY_LEN * 2 {
        return Ok((hex_to_le_bytes(hex, field, username)?, false));
    }
    let padded = format!("{hex:0>width$}", width = KEY_LEN * 2);
    Ok((hex_to_le_bytes(&padded, field, username)?, true))
}

/// Validates an upstream IP string for the target's `inet` column, dropping anything unparseable.
///
/// `realmd` stores these as `varchar(30)`, so there is no guarantee they are addresses at all.
fn valid_inet(value: Option<&String>) -> Option<String> {
    value
        .filter(|text| text.parse::<std::net::IpAddr>().is_ok())
        .cloned()
}

/// Inserts every in-scope account and records its new id.
///
/// # Errors
/// Returns an error if a credential cannot be converted or an insert fails.
pub async fn migrate(
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    map: &mut IdMap,
    report: &mut Report,
) -> Result<()> {
    for account in &scope.accounts {
        let id = insert(tx, account, report).await?;
        map.insert(Kind::Account, account.id, id)?;
    }
    tracing::info!(accounts = scope.accounts.len(), "migrated accounts");
    Ok(())
}

/// Inserts one account, returning its database-assigned id.
async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    account: &SourceAccount,
    report: &mut Report,
) -> Result<i32> {
    let (salt, verifier) = if account.is_bot {
        let (salt, salt_padded) =
            bot_hex_to_le_bytes(&account.salt_hex, "salt", &account.username)?;
        let (verifier, verifier_padded) =
            bot_hex_to_le_bytes(&account.verifier_hex, "verifier", &account.username)?;
        if salt_padded || verifier_padded {
            report.note(
                Topic::Notes,
                format!(
                    "`{}`: bot account's short SRP6 credential zero-padded to full width \
                     (bots never log in by password)",
                    account.username
                ),
            );
        }
        (salt, verifier)
    } else {
        (
            hex_to_le_bytes(&account.salt_hex, "salt", &account.username)?,
            hex_to_le_bytes(&account.verifier_hex, "verifier", &account.username)?,
        )
    };

    let last_ip = valid_inet(account.last_ip.as_ref());
    if account.last_ip.is_some() && last_ip.is_none() {
        report.note(
            Topic::Notes,
            format!(
                "`{}`: dropped an unparseable last_ip {:?}",
                account.username, account.last_ip
            ),
        );
    }
    let locked_ip = valid_inet(account.locked_ip.as_ref());

    let security_level = i16::try_from(account.gm_level)
        .with_context(|| format!("account {:?} has an out-of-range gmlevel", account.username))?;
    let expansion = i16::try_from(account.expansion).with_context(|| {
        format!(
            "account {:?} has an out-of-range expansion",
            account.username
        )
    })?;
    let failed_logins = i32::try_from(account.failed_logins).unwrap_or(i32::MAX);
    // `0` is upstream's "not muted" sentinel, not the epoch.
    let mute_until = (account.mute_until > 0).then_some(account.mute_until);

    // Timestamps arrive as MySQL `DATETIME` text with no zone. Casting them in the session's
    // timezone is the only interpretation available — CMaNGOS wrote them in server-local time and
    // recorded nothing about which zone that was.
    let id: i32 = sqlx::query_scalar(
        "INSERT INTO realm.account \
             (username, salt, password_verifier, email, security_level, expansion, locked, \
              failed_logins, last_ip, last_login, created_at, locked_ip, kind, mute_until, locale) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CAST($9 AS inet), CAST($10 AS timestamptz), \
                 COALESCE(CAST($11 AS timestamptz), now()), CAST($12 AS inet), \
                 CAST($15 AS realm.account_kind), \
                 CASE WHEN $13::bigint IS NULL THEN NULL ELSE to_timestamp($13::bigint) END, $14) \
         RETURNING id",
    )
    .bind(target_username(&account.username, account.is_bot))
    .bind(&salt)
    .bind(&verifier)
    .bind(account.email.as_ref())
    .bind(security_level)
    .bind(expansion)
    .bind(account.locked)
    .bind(failed_logins)
    .bind(last_ip)
    .bind(account.last_login.as_ref())
    .bind(account.joindate.as_ref())
    .bind(locked_ip)
    .bind(mute_until)
    .bind(&account.locale)
    .bind(account_kind(account.is_bot))
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("inserting account {:?}", account.username))?;
    Ok(id)
}

/// The username a migrated account is written under. Silvermoon (our fork): pool bots are
/// lower-cased (`RNDBOT127` -> `rndbot127`), because the OMaNGOS bot factory looks its pool up with
/// a case-sensitive `username = 'rndbot<n>'`; upper-case names would be invisible to it and it would
/// try to create clashing accounts. Bots never log in by password, so the SRP binding to the
/// username does not matter. Players keep their username exactly.
fn target_username(username: &str, is_bot: bool) -> String {
    if is_bot {
        username.to_lowercase()
    } else {
        username.to_owned()
    }
}

/// The `realm.account.kind` a migrated account gets. Silvermoon (our fork): pool bots brought in by
/// `--include-bots` become `'bot'`, which is what the OMaNGOS random-bot login manager selects on.
fn account_kind(is_bot: bool) -> &'static str {
    if is_bot { "bot" } else { "player" }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A short bot credential is padded (same number, full width) and reported as padded; a
    /// full-width one passes through untouched. Players still get the strict decoder.
    #[test]
    fn a_short_bot_credential_is_zero_padded_and_flagged() {
        let short = "58204F49B0206D56243DAB85E5586DF0E5D3EC9EC29B04A3B65C1B0753B430";
        assert_eq!(short.len(), 62);

        let (bytes, padded) = bot_hex_to_le_bytes(short, "verifier", "RNDBOT127").expect("pads");

        assert!(padded);
        assert_eq!(bytes.len(), 32);
        assert_eq!(
            bytes.last(),
            Some(&0x00),
            "the padded high byte lands last in little-endian"
        );
        assert!(hex_to_le_bytes(short, "verifier", "PSIL").is_err());

        let full = "0158204F49B0206D56243DAB85E5586DF0E5D3EC9EC29B04A3B65C1B0753B430";
        let (bytes, padded) = bot_hex_to_le_bytes(full, "verifier", "RNDBOT1").expect("full width");
        assert!(!padded);
        assert_eq!(
            bytes,
            hex_to_le_bytes(full, "verifier", "RNDBOT1").expect("strict")
        );
    }

    #[test]
    fn pool_bot_usernames_are_lower_cased_and_player_usernames_are_kept() {
        assert_eq!(target_username("RNDBOT127", true), "rndbot127");
        assert_eq!(target_username("POG", false), "POG");
    }

    #[test]
    fn pool_bots_become_bot_accounts_and_everyone_else_stays_a_player() {
        assert_eq!(account_kind(true), "bot");
        assert_eq!(account_kind(false), "player");
    }

    /// The single most consequential conversion in the migration: get the byte order wrong and
    /// every player's password stops working, with no error anywhere — the server simply rejects
    /// the proof. `BN_bn2hex` is big-endian, `wow_srp` is little-endian.
    #[test]
    fn a_verifier_hex_string_decodes_big_endian_then_reverses_to_little_endian() {
        let hex = "0158204F49B0206D56243DAB85E5586DF0E5D3EC9EC29B04A3B65C1B0753B430";

        let bytes = hex_to_le_bytes(hex, "verifier", "PSIL").expect("valid verifier");

        assert_eq!(bytes.len(), 32);
        assert_eq!(
            bytes.first(),
            Some(&0x30),
            "the LAST hex byte must come first — this is the whole point of the reverse"
        );
        assert_eq!(
            bytes.last(),
            Some(&0x01),
            "the first hex byte must come last"
        );
    }

    /// A short hex string means `BN_bn2hex` dropped a leading zero byte, which means CMaNGOS hashed
    /// the salt at a narrower width than 32. Padding would yield a verifier that never
    /// authenticates, so this has to fail loudly rather than produce a broken login.
    #[test]
    fn a_short_hex_string_is_refused_rather_than_padded() {
        let err =
            hex_to_le_bytes("ABCD", "salt", "PSIL").expect_err("a short salt must be refused");

        let message = err.to_string();
        assert!(message.contains("4 hex-digit SRP6 salt"));
        assert!(
            message.contains("reset this password instead"),
            "the error has to name the remedy; the operator cannot infer it"
        );
    }

    #[test]
    fn an_empty_or_non_hex_credential_is_an_error() {
        assert!(hex_to_le_bytes("", "salt", "PSIL").is_err());
        assert!(
            hex_to_le_bytes(
                "ZZ58204F49B0206D56243DAB85E5586DF0E5D3EC9EC29B04A3B65C1B0753B430",
                "salt",
                "PSIL",
            )
            .is_err()
        );
    }

    /// `realmd` types these as `varchar(30)`, and the target column is `inet`. An unparseable value
    /// must be dropped rather than abort a migration over a cosmetic field.
    #[test]
    fn an_unparseable_ip_is_dropped_and_a_valid_one_is_kept() {
        assert_eq!(
            valid_inet(Some(&"10.1.10.10".to_owned())),
            Some("10.1.10.10".to_owned())
        );
        assert_eq!(valid_inet(Some(&"not-an-ip".to_owned())), None);
        assert_eq!(valid_inet(None), None);
    }
}
