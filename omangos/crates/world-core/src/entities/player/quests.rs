//! Character quest persistence (`character_queststatus`) — save/reward/delete quest progress. Grouped from the by-direction `entities.rs` load/save split. Byte-identical.

use db::PgPool;

use crate::entities::LoadError;

/// Upserts one quest-log row (taken, progressed, completed, or failed).
///
/// # Errors
/// Returns [`LoadError`] if the upsert fails.
pub async fn save_quest(
    pool: &PgPool,
    guid: u32,
    quest: u32,
    status: u8,
    counts: [u8; 4],
    explored: bool,
    fail_at: i64,
) -> Result<(), LoadError> {
    sqlx::query!(
        "INSERT INTO vanilla.character_quest \
             (character_guid, quest, status, mob_count1, mob_count2, mob_count3, mob_count4, \
              explored, fail_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT (character_guid, quest) DO UPDATE \
         SET status = $3, mob_count1 = $4, mob_count2 = $5, mob_count3 = $6, mob_count4 = $7, \
             explored = $8, fail_at = $9",
        i32::try_from(guid).unwrap_or(0),
        i32::try_from(quest).unwrap_or(0),
        i16::from(status),
        i16::from(counts[0]),
        i16::from(counts[1]),
        i16::from(counts[2]),
        i16::from(counts[3]),
        explored,
        if fail_at == 0 { None } else { Some(fail_at) },
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a quest turned in (it leaves the log but stays as history).
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn reward_quest(pool: &PgPool, guid: u32, quest: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.character_quest SET rewarded = true, status = 1 \
         WHERE character_guid = $1 AND quest = $2",
        i32::try_from(guid).unwrap_or(0),
        i32::try_from(quest).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a REPEATABLE quest turned in: the row goes back to `QUEST_STATUS_NONE` (0) so the quest
/// is not in the log and can be taken again, but keeps `rewarded` so the turn-in still satisfies a
/// successor's `prevquestid` after a relog.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::RewardQuest`] —
/// `SetQuestStatus(quest_id, QUEST_STATUS_NONE); q_status.m_rewarded = true;`
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn reward_repeatable_quest(
    pool: &PgPool,
    guid: u32,
    quest: u32,
) -> Result<(), LoadError> {
    sqlx::query(
        "UPDATE vanilla.character_quest SET rewarded = true, status = 0 \
         WHERE character_guid = $1 AND quest = $2",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(i32::try_from(quest).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// Forgets an abandoned quest. A row that was never rewarded is removed; a re-taken repeatable's
/// row goes back to `QUEST_STATUS_NONE` (0) and keeps its `rewarded` bit, because abandoning the
/// second run does not undo the first turn-in.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp [`WorldSession::HandleQuestLogRemoveQuest`] —
/// `SetQuestStatus(quest, QUEST_STATUS_NONE)`, which leaves `m_rewarded` alone
///
/// # Errors
/// Returns [`LoadError`] if the delete or the update fails.
pub async fn delete_quest(pool: &PgPool, guid: u32, quest: u32) -> Result<(), LoadError> {
    sqlx::query(
        "DELETE FROM vanilla.character_quest \
         WHERE character_guid = $1 AND quest = $2 AND NOT rewarded",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(i32::try_from(quest).unwrap_or(0))
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE vanilla.character_quest SET status = 0 \
         WHERE character_guid = $1 AND quest = $2 AND rewarded",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(i32::try_from(quest).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes every quest row for a character (active, completed and rewarded).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_all_quests(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.character_quest WHERE character_guid = $1",
        i32::try_from(guid).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}
