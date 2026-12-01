//! Stage 10: `auction` -> `vanilla.auction`, plus refunds for bids that lose their auction.
//!
//! Only listings a migrated character owns come across — importing the auction-house bot's stock
//! would repopulate the new realm's market with the old one's fabricated inventory.
//!
//! That leaves an asymmetry worth handling rather than ignoring: a migrated character may hold the
//! top bid on an auction that is *not* being migrated. The gold for that bid is already out of
//! their pocket, and the auction it is attached to will not exist, so it is mailed back.

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use super::Allocators;
use super::idmap::{IdMap, Kind};
use super::report::{Report, Topic};
use super::row::Row;
use super::scope::{Scope, in_list};

/// Mail sent by the server rather than a player.
/// upstream: classic/src/game/Mails/Mail.h `MAIL_NORMAL` / `MAIL_AUCTION`.
const MAIL_AUCTION: i16 = 2;

/// How long a refund sits in the mailbox before expiring: 30 days, upstream's default.
const REFUND_EXPIRY_SECS: i64 = 30 * 24 * 60 * 60;

/// Migrates human-owned auction listings and refunds orphaned bids.
///
/// # Errors
/// Returns an error if a source read or an insert fails.
pub async fn migrate(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    map: &mut IdMap,
    ids: &mut Allocators,
    report: &mut Report,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());

    let lines = source.query_lines(&format!(
        "SELECT id, houseid, itemguid, item_template, item_count, itemowner, startbid, lastbid, \
                buyoutprice, buyguid, deposit, time \
         FROM auction WHERE itemowner IN ({guids}) ORDER BY id"
    ))?;
    let mut listed = 0_usize;
    for row in Row::parse_all(&lines, 12)? {
        // The escrowed item may have been dropped for content drift; without it there is no
        // auction, only a phantom listing the client could never resolve.
        let Some(item) = map.get(Kind::Item, row.int(2)?) else {
            report.note(
                Topic::ContentDrift,
                format!(
                    "auction {} dropped: its escrowed item was not migrated",
                    row.int(0)?
                ),
            );
            continue;
        };
        // A bid held by a character that is not migrated cannot be honoured; the listing survives
        // with no bidder, which is how upstream represents an unbid auction.
        let bidder = map.get(Kind::Character, row.int(9)?).unwrap_or(0);
        let new_id = ids.auction.next()?;
        sqlx::query(
            "INSERT INTO vanilla.auction \
                 (id, house, item_guid, item_entry, item_count, owner_guid, start_bid, \
                  current_bid, buyout, bidder_guid, deposit, expire_time, house_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(new_id)
        .bind(house_pool(row.int(1)?))
        .bind(i64::from(item))
        .bind(i32::try_from(row.int(3)?).unwrap_or(0))
        .bind(i32::try_from(row.int(4)?).unwrap_or(1))
        .bind(i64::from(map.require(Kind::Character, row.int(5)?)?))
        .bind(i32::try_from(row.int(6)?).unwrap_or(0))
        .bind(i32::try_from(row.int(7)?).unwrap_or(0))
        .bind(i32::try_from(row.int(8)?).unwrap_or(0))
        .bind(i64::from(bidder))
        .bind(i32::try_from(row.int(10)?).unwrap_or(0))
        .bind(row.int(11)?)
        .bind(i16::try_from(row.int(1)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting auction")?;
        listed += 1;
    }

    refund_orphaned_bids(source, tx, &guids, map, ids, report).await?;
    tracing::info!(listings = listed, "migrated auctions");
    Ok(())
}

/// Silvermoon (our fork): the pool (`house`: 0 Alliance, 1 Horde, 2 neutral) an `AuctionHouse.dbc`
/// house lists into. The source's `houseid` is the dbc house and belongs in `house_id`; copying it
/// into `house` put listings in pools 3-7 that no auctioneer shows, and the world never settled them.
/// upstream: world-core `auction::HouseType::for_house_id` (1-3 Alliance, 4-6 Horde, else neutral).
fn house_pool(house_id: i64) -> i16 {
    match house_id {
        1..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

/// Mails back every bid a migrated character holds on an auction that is not coming across.
async fn refund_orphaned_bids(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    guids: &str,
    map: &mut IdMap,
    ids: &mut Allocators,
    report: &mut Report,
) -> Result<()> {
    let now = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context("reading the clock")?
            .as_secs(),
    )
    .unwrap_or(0);

    let lines = source.query_lines(&format!(
        "SELECT a.id, a.buyguid, a.lastbid, a.item_template FROM auction a \
         WHERE a.buyguid IN ({guids}) AND a.itemowner NOT IN ({guids}) AND a.lastbid > 0 \
         ORDER BY a.id"
    ))?;
    for row in Row::parse_all(&lines, 4)? {
        let bidder = map.require(Kind::Character, row.int(1)?)?;
        let amount = i32::try_from(row.int(2)?).unwrap_or(0);
        let mail_id = ids.mail.next()?;
        sqlx::query(
            "INSERT INTO vanilla.mail \
                 (id, message_type, stationery, sender_guid, receiver_guid, subject, body, money, \
                  cod, checked, deliver_time, expire_time, has_items) \
             VALUES ($1, $2, 41, 0, $3, $4, $5, $6, 0, 0, $7, $8, false)",
        )
        .bind(mail_id)
        .bind(MAIL_AUCTION)
        .bind(i64::from(bidder))
        .bind("Auction bid refunded")
        .bind(format!(
            "The auction you bid on was not carried over from the previous realm. \
             Your bid of {amount} copper has been returned."
        ))
        .bind(amount)
        .bind(now)
        .bind(now + REFUND_EXPIRY_SECS)
        .execute(&mut **tx)
        .await
        .context("inserting an auction bid refund")?;
        report.note(
            Topic::RefundedBids,
            format!(
                "refunded {amount} copper to character {bidder} for source auction {} \
                 (item template {}), which was not migrated",
                row.int(0)?,
                row.int(3)?
            ),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn dbc_houses_map_to_their_pools() {
        assert_eq!(super::house_pool(1), 0);
        assert_eq!(super::house_pool(3), 0);
        assert_eq!(super::house_pool(6), 1);
        assert_eq!(super::house_pool(7), 2);
    }
}
