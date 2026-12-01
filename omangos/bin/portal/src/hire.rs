//! Hire a random bot into your account — the player-driven half of upstream `HireAction`.
//!
//! A player who has built up a trade-familiarity discount with a random bot (by trading it gold
//! in-world; see the bot's `Bt::AcceptTradeRequest` reaction, which writes
//! `trade_discount_<requesterGuidLow>` into `ai_playerbot_random_bots`) can claim that bot onto
//! their account here. The bot leaves the random pool the moment its character row moves to a
//! `kind = 'player'` account (the login candidate scan only picks `kind = 'bot'` accounts), so the
//! account transfer alone removes it from the pool.
//!
//! upstream: `HireAction::Execute` (`strategy/actions/HireAction.cpp`) +
//! `RandomPlayerbotMgr::GetTradeDiscount`. The in-game whisper command that triggers it is unwired
//! in the native model (there is no player→bot chat channel), so the portal is the trigger.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

/// The maximum characters an account may hold (vanilla `MAX_CHARACTERS_PER_REALM`). upstream:
/// `HireAction`'s `charCount >= 10` gate. Server-only: the gate runs in the `#[server]` bodies, which
/// the client (WASM) build replaces with network stubs.
#[cfg(feature = "ssr")]
const MAX_CHARACTERS_PER_ACCOUNT: i64 = 10;

/// One of the requesting player's characters, for the "who knows this bot" dropdown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharSummary {
    /// The character's name.
    pub name: String,
    /// The character's level.
    pub level: u32,
}

/// Format a copper amount as `Ng Ms Pc`, dropping leading zero denominations — upstream
/// `ChatHelper::formatMoney`.
#[must_use]
pub fn format_money(copper: u64) -> String {
    let gold = copper / 10_000;
    let silver = (copper % 10_000) / 100;
    let copper = copper % 100;
    let mut parts = Vec::new();
    if gold > 0 {
        parts.push(format!("{gold}g"));
    }
    if silver > 0 {
        parts.push(format!("{silver}s"));
    }
    if copper > 0 || parts.is_empty() {
        parts.push(format!("{copper}c"));
    }
    parts.join(" ")
}

/// The gold a hire costs at `level` — upstream `m * 5000 * level` with `m = 1 + level / 10`. This is
/// also the discount the player must have accumulated, and the money the hired bot keeps
/// (`SetMoney`).
#[must_use]
pub fn hire_cost(level: u32) -> u64 {
    let m = 1 + u64::from(level) / 10;
    m * 5000 * u64::from(level)
}

#[cfg(feature = "ssr")]
mod ssr {
    use super::MAX_CHARACTERS_PER_ACCOUNT;
    use crate::app::DbPool;
    use crate::auth::ssr::AuthSession;
    use leptos::prelude::*;

    /// The logged-in account id, or a "not logged in" error.
    pub fn current_account_id() -> Result<i32, ServerFnError> {
        let auth =
            use_context::<AuthSession>().ok_or_else(|| ServerFnError::new("Not logged in"))?;
        let user = auth
            .current_user
            .ok_or_else(|| ServerFnError::new("Not logged in"))?;
        Ok(i32::try_from(user.id).unwrap_or(i32::MAX))
    }

    /// Refuse hire operations unless the operator enabled the feature (`PORTAL_HIRE_A_BOT`). Reading
    /// the flag from the request context (provided in `server_fn_handler`) makes this the real
    /// boundary — the `/hire` page may render, but the API stays closed. Fails safe to disabled when
    /// the config context is absent.
    pub fn ensure_hire_enabled() -> Result<(), ServerFnError> {
        if use_context::<crate::config::PortalConfig>()
            .unwrap_or_default()
            .hire_enabled
        {
            Ok(())
        } else {
            Err(ServerFnError::new("Bot hiring is disabled on this server."))
        }
    }

    /// Unix seconds now, for the discount TTL check.
    pub fn now_secs() -> i64 {
        i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        )
        .unwrap_or(i64::MAX)
    }

    /// The accumulated trade discount the bot `bot_guid` holds for the requesting character
    /// `requester_guid`, honouring the KV row's TTL (an expired row reads as `0`). upstream:
    /// `RandomPlayerbotMgr::GetTradeDiscount` → `GetEventValue`.
    pub async fn trade_discount(pool: &DbPool, bot_guid: i32, requester_guid: i32) -> u64 {
        let event = format!("trade_discount_{requester_guid}");
        let row: Option<(i64, i64, i64)> = sqlx::query_as(
            "SELECT value, last_change_time, valid_in FROM vanilla.ai_playerbot_random_bots \
             WHERE owner = 0 AND bot = $1 AND event = $2",
        )
        .bind(i64::from(bot_guid))
        .bind(&event)
        .fetch_optional(pool)
        .await
        .unwrap_or(None);
        match row {
            Some((value, last_change, valid_in)) => {
                if valid_in > 0 && now_secs().saturating_sub(last_change) > valid_in {
                    0
                } else {
                    u64::try_from(value).unwrap_or(0)
                }
            }
            None => 0,
        }
    }

    /// The number of characters on `account_id` (the `charCount >= 10` gate input).
    pub async fn character_count(pool: &DbPool, account_id: i32) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM vanilla.character WHERE account_id = $1")
            .bind(account_id)
            .fetch_one(pool)
            .await
            .unwrap_or(MAX_CHARACTERS_PER_ACCOUNT)
    }

    /// Perform the hire transfer: set the bot's money to the cost and move its character row onto the
    /// player's account (which removes it from the random pool, since the login scan only takes
    /// `kind = 'bot'` accounts). upstream: `bot->SetMoney(moneyReq)` + `Remove(bot)` +
    /// `UPDATE characters SET account = ...`.
    pub async fn transfer_bot(
        pool: &DbPool,
        bot_guid: i32,
        account_id: i32,
        cost: u64,
    ) -> Result<(), ServerFnError> {
        sqlx::query("UPDATE vanilla.character SET account_id = $1, money = $2 WHERE guid = $3")
            .bind(account_id)
            .bind(i64::try_from(cost).unwrap_or(i64::MAX))
            .bind(bot_guid)
            .execute(pool)
            .await
            .map_err(|err| ServerFnError::new(format!("Hire failed: {err}")))?;
        Ok(())
    }
}

/// The requesting player's own characters (the requester dropdown for the hire form).
#[server(ListMyCharacters, "/api")]
pub async fn list_my_characters() -> Result<Vec<CharSummary>, ServerFnError> {
    self::ssr::ensure_hire_enabled()?;
    let pool = expect_context::<crate::app::DbPool>();
    let account_id = self::ssr::current_account_id()?;
    let rows: Vec<(String, i16)> = sqlx::query_as(
        "SELECT name, level FROM vanilla.character WHERE account_id = $1 ORDER BY name",
    )
    .bind(account_id)
    .fetch_all(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Could not load characters: {err}")))?;
    Ok(rows
        .into_iter()
        .map(|(name, level)| CharSummary {
            name,
            level: u32::try_from(level).unwrap_or(0),
        })
        .collect())
}

/// Hire the random bot `bot` onto the logged-in account, on behalf of the requesting character
/// `requester` (whose accumulated trade discount with the bot must cover the cost). Mirrors
/// `HireAction::Execute`'s gates: requester owned by the account, bot is a random bot no higher level
/// than the requester, the account is under the character cap, and the discount covers
/// `hire_cost(level)`. On success the bot's row moves to the account (leaving the pool) and it keeps
/// the cost as money; it joins on its next login.
#[server(HireBot, "/api")]
pub async fn hire_bot(requester: String, bot: String) -> Result<String, ServerFnError> {
    self::ssr::ensure_hire_enabled()?;
    let pool = expect_context::<crate::app::DbPool>();
    let account_id = self::ssr::current_account_id()?;

    // The requester must be one of the player's own characters (its discount is what counts).
    let requester_row: Option<(i32, i16)> = sqlx::query_as(
        "SELECT guid, level FROM vanilla.character WHERE lower(name) = lower($1) AND account_id = $2",
    )
    .bind(requester.trim())
    .bind(account_id)
    .fetch_optional(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Lookup failed: {err}")))?;
    let Some((requester_guid, requester_level)) = requester_row else {
        return Err(ServerFnError::new(
            "You don't own a character by that name.",
        ));
    };

    // The bot must be a random bot (a character under a `kind = 'bot'` account). upstream: IsRandomBot.
    let bot_row: Option<(i32, i16)> = sqlx::query_as(
        "SELECT c.guid, c.level FROM vanilla.character c \
         JOIN realm.account a ON a.id = c.account_id \
         WHERE lower(c.name) = lower($1) AND a.kind = 'bot'",
    )
    .bind(bot.trim())
    .fetch_optional(&pool)
    .await
    .map_err(|err| ServerFnError::new(format!("Lookup failed: {err}")))?;
    let Some((bot_guid, bot_level)) = bot_row else {
        return Err(ServerFnError::new("No such bot is available to hire."));
    };

    // upstream gate order: character cap, then level, then discount.
    if self::ssr::character_count(&pool, account_id).await >= MAX_CHARACTERS_PER_ACCOUNT {
        return Err(ServerFnError::new(
            "You already have the maximum number of characters.",
        ));
    }
    if bot_level > requester_level {
        return Err(ServerFnError::new(
            "You cannot hire higher level characters than you.",
        ));
    }
    let level = u32::try_from(bot_level).unwrap_or(0);
    let cost = hire_cost(level);
    let discount = self::ssr::trade_discount(&pool, bot_guid, requester_guid).await;
    if discount < cost {
        return Err(ServerFnError::new(format!(
            "You cannot hire me - I barely know you. Make sure you have at least {} as a trade discount.",
            format_money(cost)
        )));
    }

    self::ssr::transfer_bot(&pool, bot_guid, account_id, cost).await?;
    Ok("I will join you at your next relogin.".to_string())
}

#[cfg(test)]
mod tests {
    use super::{format_money, hire_cost};

    #[test]
    fn hire_cost_matches_the_upstream_formula() {
        // Arrange / Act / Assert: m = 1 + level/10, cost = m * 5000 * level.
        assert_eq!(hire_cost(1), 5_000); // m = 1
        assert_eq!(hire_cost(10), 2 * 5000 * 10); // m = 2
        assert_eq!(hire_cost(60), 7 * 5000 * 60); // m = 1 + 6
    }

    #[test]
    fn format_money_drops_empty_denominations() {
        // Arrange / Act / Assert.
        assert_eq!(format_money(0), "0c");
        assert_eq!(format_money(5_000), "50s");
        assert_eq!(format_money(2_100_000), "210g");
        assert_eq!(format_money(10_203), "1g 2s 3c");
    }
}
