//! Stage 8: `mail` + `mail_items` + `item_text` -> `vanilla.mail`.
//!
//! Two model differences:
//!
//! **The body moved.** Classic has no `mail.body`: the text lives in `item_text`, and `mail` points
//! at it by `itemTextId`. The target inlines the body and has no `item_text` table, so the text has
//! to be resolved and carried across.
//!
//! **Attachments are inline.** The target holds one attachment per mail (`item_guid`/`item_entry`
//! columns, no join table), which matches vanilla — every mail on the source realm this was written
//! against carries exactly one. Should a source ever hold more, the original keeps its first
//! attachment and the remainder are re-sent as separate mails rather than being dropped.

use std::collections::HashMap;

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use super::Allocators;
use super::idmap::{IdMap, Kind};
use super::report::{Report, Topic};
use super::row::Row;
use super::scope::{Scope, in_list};

/// Migrates every mail addressed to an in-scope character.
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

    // Attachments, grouped by mail. Ordered by item guid so "the first attachment" is deterministic
    // rather than whatever order the client happened to return.
    let mut attachments: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let lines = source.query_lines(&format!(
        "SELECT mi.mail_id, mi.item_guid, mi.item_template FROM mail_items mi \
         JOIN mail m ON m.id = mi.mail_id WHERE m.receiver IN ({guids}) \
         ORDER BY mi.mail_id, mi.item_guid"
    ))?;
    for row in Row::parse_all(&lines, 3)? {
        attachments
            .entry(row.int(0)?)
            .or_default()
            .push((row.int(1)?, row.int(2)?));
    }

    let lines = source.query_lines(&format!(
        "SELECT m.id, m.messageType, m.stationery, m.mailTemplateId, m.sender, m.receiver, \
                COALESCE(m.subject, ''), COALESCE(t.text, ''), m.expire_time, m.deliver_time, m.money, m.cod, \
                m.checked \
         FROM mail m LEFT JOIN item_text t ON t.id = m.itemTextId \
         WHERE m.receiver IN ({guids}) ORDER BY m.id"
    ))?;

    let mut stubbed = 0_usize;
    let mut split = 0_usize;
    for row in Row::parse_all(&lines, 13)? {
        let old_id = row.int(0)?;
        let receiver = map.require(Kind::Character, row.int(5)?)?;

        // A mail from a character that is not being migrated keeps its attachments and its money;
        // only the sender's identity is lost. Dropping the mail would destroy real loot and gold.
        let sender_old = row.int(4)?;
        let sender = map.get(Kind::Character, sender_old).unwrap_or(0);
        if sender_old != 0 && sender == 0 {
            stubbed += 1;
        }

        let carried: Vec<(i64, i64)> = attachments
            .get(&old_id)
            .into_iter()
            .flatten()
            .filter(|(item, _)| map.contains(Kind::Item, *item))
            .copied()
            .collect();
        let mut carried = carried.into_iter();
        let first = carried.next();

        let new_id = ids.mail.next()?;
        insert(
            tx,
            new_id,
            &row,
            sender,
            receiver,
            first
                .map(|(item, entry)| {
                    Ok::<_, anyhow::Error>((map.require(Kind::Item, item)?, entry))
                })
                .transpose()?,
            None,
            true,
        )
        .await?;
        map.insert(Kind::Mail, old_id, new_id)?;

        // Every remaining attachment becomes its own mail. Vanilla never produces these, so this
        // path is defensive — but silently dropping a player's items would not be.
        for (item, entry) in carried {
            let extra_id = ids.mail.next()?;
            insert(
                tx,
                extra_id,
                &row,
                sender,
                receiver,
                Some((map.require(Kind::Item, item)?, entry)),
                Some(old_id),
                false,
            )
            .await?;
            split += 1;
            report.note(
                Topic::SplitMail,
                format!(
                    "source mail {old_id} carried more than one attachment; item {item} was \
                     re-sent as mail {extra_id}"
                ),
            );
        }
    }

    if stubbed > 0 {
        report.note(
            Topic::StubbedSenders,
            format!(
                "{stubbed} mail(s) came from characters that were not migrated; the attachments \
                 and money are intact and only the sender's name is lost"
            ),
        );
    }
    tracing::info!(mails = map.len(Kind::Mail), split, "migrated mail");
    Ok(())
}

/// Inserts one target mail row.
#[expect(clippy::too_many_arguments)] // one INSERT's worth of columns, all from one source row
async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    id: i32,
    row: &Row,
    sender: i32,
    receiver: i32,
    attachment: Option<(i32, i64)>,
    split_from: Option<i64>,
    carries_money: bool,
) -> Result<()> {
    let subject = match split_from {
        None => row.str(6)?.to_owned(),
        Some(original) => format!("{} (attachment from mail {original})", row.str(6)?),
    };
    sqlx::query(
        "INSERT INTO vanilla.mail \
             (id, message_type, stationery, sender_guid, receiver_guid, subject, body, money, cod, \
              item_guid, item_entry, checked, deliver_time, expire_time, mail_template_id, has_items) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
    )
    .bind(id)
    .bind(i16::try_from(row.int(1)?).unwrap_or(0))
    .bind(i16::try_from(row.int(2)?).unwrap_or(41))
    .bind(i64::from(sender))
    .bind(i64::from(receiver))
    .bind(subject)
    .bind(row.str(7)?)
    // Money and COD stay on the original mail; a split-off attachment carries only the item.
    .bind(if carries_money { i32::try_from(row.int(10)?).unwrap_or(0) } else { 0 })
    .bind(if carries_money { i32::try_from(row.int(11)?).unwrap_or(0) } else { 0 })
    .bind(attachment.map(|(item, _)| item))
    .bind(attachment.map(|(_, entry)| i32::try_from(entry).unwrap_or(0)))
    .bind(i32::try_from(row.int(12)?).unwrap_or(0))
    .bind(row.int(9)?)
    .bind(row.int(8)?)
    .bind(i32::try_from(row.int(3)?).unwrap_or(0))
    .bind(attachment.is_some())
    .execute(&mut **tx)
    .await
    .context("inserting mail")?;
    Ok(())
}
