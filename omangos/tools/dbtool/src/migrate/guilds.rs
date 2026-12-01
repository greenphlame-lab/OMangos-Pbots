//! Stage 9: `guild` + `guild_member` + `guild_rank` -> the target's guild tables.
//!
//! A guild survives iff at least one in-scope character is in it. On the realm this was written
//! against most guilds are pure bot rosters and vanish, which is the intended outcome.
//!
//! Two things need care. A guild whose recorded leader was a bot would arrive **headless** — no
//! invites, no rank changes, no disband, and no way for the members to fix it in game — so the
//! highest-ranked survivor is promoted instead. And `guild_member` here caches
//! `player_name`/`level`/`class`/`zone`/`account_id`/`logout_unix`, which upstream derives by
//! joining `characters`; leaving those at zero would show a roster of level-0 unknowns.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::clients::MariaDb;

use super::idmap::{Allocator, IdMap, Kind};
use super::report::{Report, Topic};
use super::row::Row;
use super::scope::{Scope, in_list};

/// One surviving member, with the denormalized cache the target keeps on the row.
struct Member {
    old_guid: i64,
    rank: i64,
    public_note: String,
    officer_note: String,
    name: String,
    level: i64,
    class: i64,
    zone: i64,
    old_account: i64,
    logout_unix: i64,
}

/// Picks the member who should lead a guild whose recorded leader was not migrated.
///
/// Lowest rank number wins (rank 0 is Guild Master), tie-broken by lowest source guid so the
/// outcome is deterministic across re-runs rather than dependent on row order.
fn successor(members: &[Member]) -> Option<&Member> {
    members
        .iter()
        .min_by_key(|member| (member.rank, member.old_guid))
}

/// Migrates every guild that retains at least one in-scope member.
///
/// # Errors
/// Returns an error if a source read or an insert fails.
pub async fn migrate(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    scope: &Scope,
    map: &mut IdMap,
    guild_ids: &mut Allocator,
    report: &mut Report,
) -> Result<()> {
    let guids = in_list(&scope.character_guids());

    let lines = source.query_lines(&format!(
        "SELECT gm.guildid, gm.guid, gm.rank, COALESCE(gm.pnote, ''), COALESCE(gm.offnote, ''), \
                c.name, c.level, c.class, c.zone, c.account, c.logout_time \
         FROM guild_member gm JOIN characters c ON c.guid = gm.guid \
         WHERE gm.guid IN ({guids}) ORDER BY gm.guildid, gm.guid"
    ))?;
    let mut by_guild: BTreeMap<i64, Vec<Member>> = BTreeMap::new();
    for row in Row::parse_all(&lines, 11)? {
        by_guild.entry(row.int(0)?).or_default().push(Member {
            old_guid: row.int(1)?,
            rank: row.int(2)?,
            public_note: row.str(3)?.to_owned(),
            officer_note: row.str(4)?.to_owned(),
            name: row.str(5)?.to_owned(),
            level: row.int(6)?,
            class: row.int(7)?,
            zone: row.int(8)?,
            old_account: row.int(9)?,
            logout_unix: row.int(10)?,
        });
    }
    if by_guild.is_empty() {
        tracing::info!("no guild retained an in-scope member");
        return Ok(());
    }

    let survivors = in_list(&by_guild.keys().copied().collect::<Vec<_>>());
    // Silvermoon (our fork): each survivor's full source roster size, so the report only speaks
    // of dropped members when some actually were (it used to say so for every guild).
    let mut roster_sizes: BTreeMap<i64, usize> = BTreeMap::new();
    for row in Row::parse_all(
        &source.query_lines(&format!(
            "SELECT guildid, COUNT(*) FROM guild_member WHERE guildid IN ({survivors}) GROUP BY guildid"
        ))?,
        2,
    )? {
        roster_sizes.insert(row.int(0)?, usize::try_from(row.int(1)?).unwrap_or(usize::MAX));
    }
    let lines = source.query_lines(&format!(
        "SELECT guildid, name, leaderguid, EmblemStyle, EmblemColor, BorderStyle, BorderColor, \
                BackgroundColor, COALESCE(info, ''), COALESCE(motd, ''), createdate \
         FROM guild WHERE guildid IN ({survivors}) ORDER BY guildid"
    ))?;

    for row in Row::parse_all(&lines, 11)? {
        let old_id = row.int(0)?;
        let Some(members) = by_guild.get(&old_id) else {
            continue;
        };
        let new_id = guild_ids.next()?;
        migrate_one(source, tx, &row, new_id, members, map, report).await?;
        let roster = roster_sizes.get(&old_id).copied().unwrap_or(members.len());
        if members.len() < roster {
            report.note(
                Topic::Notes,
                format!(
                    "guild {:?} kept {} of its {roster} members; the rest were not migrated",
                    row.str(1)?,
                    members.len()
                ),
            );
        }
    }
    tracing::info!(guilds = map.len(Kind::Guild), "migrated guilds");
    Ok(())
}

/// Migrates one surviving guild: the guild row, its rank ladder, and its surviving members.
async fn migrate_one(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    row: &Row,
    new_id: i32,
    members: &[Member],
    map: &mut IdMap,
    report: &mut Report,
) -> Result<()> {
    let old_id = row.int(0)?;
    let name = row.str(1)?.to_owned();

    // Decide who leads before inserting, because `guild.leader_guid` is NOT NULL.
    let recorded_leader = row.int(2)?;
    let (leader_old, promoted) = match map.get(Kind::Character, recorded_leader) {
        Some(_) if members.iter().any(|m| m.old_guid == recorded_leader) => {
            (recorded_leader, false)
        }
        _ => {
            let heir = successor(members).with_context(|| {
                format!("guild {name:?} survived with no members, which cannot happen")
            })?;
            (heir.old_guid, true)
        }
    };
    let leader = map.require(Kind::Character, leader_old)?;

    sqlx::query(
        "INSERT INTO vanilla.guild \
             (id, name, leader_guid, motd, info, created_unix, emblem_style, emblem_color, \
              border_style, border_color, background_color) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(new_id)
    .bind(&name)
    .bind(i64::from(leader))
    .bind(row.str(9)?)
    .bind(row.str(8)?)
    .bind(row.int(10)?)
    .bind(i32::try_from(row.int(3)?).unwrap_or(0))
    .bind(i32::try_from(row.int(4)?).unwrap_or(0))
    .bind(i32::try_from(row.int(5)?).unwrap_or(0))
    .bind(i32::try_from(row.int(6)?).unwrap_or(0))
    .bind(i32::try_from(row.int(7)?).unwrap_or(0))
    .execute(&mut **tx)
    .await
    .with_context(|| format!("inserting guild {name:?}"))?;
    map.insert(Kind::Guild, old_id, new_id)?;

    ranks(source, tx, old_id, new_id).await?;

    for member in members {
        // The promoted survivor takes rank 0 (Guild Master); everyone else keeps their rank.
        let rank = if promoted && member.old_guid == leader_old {
            0
        } else {
            member.rank
        };
        sqlx::query(
            "INSERT INTO vanilla.guild_member \
                 (guild_id, player_guid, player_name, rank_id, level, class, zone, account_id, \
                  public_note, officer_note, logout_unix) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(new_id)
        .bind(i64::from(map.require(Kind::Character, member.old_guid)?))
        .bind(&member.name)
        .bind(i16::try_from(rank).unwrap_or(0))
        .bind(i16::try_from(member.level).unwrap_or(0))
        .bind(i16::try_from(member.class).unwrap_or(0))
        .bind(i32::try_from(member.zone).unwrap_or(0))
        .bind(map.require(Kind::Account, member.old_account)?)
        .bind(&member.public_note)
        .bind(&member.officer_note)
        .bind(member.logout_unix)
        .execute(&mut **tx)
        .await
        .context("inserting guild_member")?;
    }

    if promoted {
        let heir = members
            .iter()
            .find(|m| m.old_guid == leader_old)
            .map_or("?", |m| m.name.as_str());
        report.note(
            Topic::PromotedLeaders,
            format!(
                "guild {name:?}: recorded leader (source guid {recorded_leader}) was not \
                 migrated; promoted {heir:?} to Guild Master"
            ),
        );
    }
    Ok(())
}

/// Copies a guild's rank ladder. Every rank comes across, including ones no survivor holds — the
/// ladder is the guild's own configuration, not a property of its current roster.
async fn ranks(
    source: &MariaDb,
    tx: &mut Transaction<'_, Postgres>,
    old_id: i64,
    new_id: i32,
) -> Result<()> {
    let lines = source.query_lines(&format!(
        "SELECT rid, rname, rights FROM guild_rank WHERE guildid = {old_id} ORDER BY rid"
    ))?;
    for row in Row::parse_all(&lines, 3)? {
        sqlx::query(
            "INSERT INTO vanilla.guild_rank (guild_id, rank_id, name, rights) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (guild_id, rank_id) DO NOTHING",
        )
        .bind(new_id)
        .bind(i16::try_from(row.int(0)?).unwrap_or(0))
        .bind(row.str(1)?)
        .bind(i32::try_from(row.int(2)?).unwrap_or(0))
        .execute(&mut **tx)
        .await
        .context("inserting guild_rank")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(old_guid: i64, rank: i64) -> Member {
        Member {
            old_guid,
            rank,
            public_note: String::new(),
            officer_note: String::new(),
            name: format!("Member{old_guid}"),
            level: 60,
            class: 1,
            zone: 1519,
            old_account: 5,
            logout_unix: 0,
        }
    }

    /// Rank 0 is Guild Master, so the *lowest* rank number is the most senior survivor.
    #[test]
    fn the_most_senior_survivor_inherits_the_guild() {
        let members = [member(300, 4), member(100, 1), member(200, 3)];

        let heir = successor(&members).expect("a survivor exists");

        assert_eq!(heir.old_guid, 100, "rank 1 outranks rank 3 and rank 4");
    }

    /// Two members of equal rank must resolve the same way on every run, or a re-migration hands
    /// the guild to a different person.
    #[test]
    fn an_equal_rank_tie_breaks_on_the_lowest_source_guid() {
        let members = [member(900, 2), member(150, 2)];

        assert_eq!(successor(&members).expect("a survivor").old_guid, 150);
    }

    #[test]
    fn a_guild_with_no_survivors_has_no_heir() {
        assert!(successor(&[]).is_none());
    }
}
