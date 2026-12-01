//! Boot-time load of the bot text catalog (`vanilla.ai_playerbot_texts` +
//! `vanilla.ai_playerbot_texts_chance`, imported by `dbtool import`) into the process-wide
//! [`playerbot::text_mgr`]. Loaded once, like the fishing spots: the in-map bot tick has no DB pool.
//! An empty or missing table leaves the bots on their embedded fallback lines.
//!
//! upstream: `PlayerbotTextMgr::LoadBotTexts` + `LoadBotTextChance`.

use playerbot::text_mgr::{LOCALE_COLUMNS, TextMgr, TextRow};
use sqlx::PgPool;

/// One `ai_playerbot_texts` row as read: name, text, `say_type`, `reply_type`, `text_loc1..8`.
type RawRow = (
    String,
    String,
    i16,
    i16,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

/// Lower a read row into the text manager's input. A `say_type` / `reply_type` outside `u8` is
/// treated as `0` (say / not understood) — upstream reads them as `uint32` and compares exactly.
fn to_row(raw: RawRow) -> TextRow {
    let (name, text, say_type, reply_type, l1, l2, l3, l4, l5, l6, l7, l8) = raw;
    let locales: [String; LOCALE_COLUMNS] = [l1, l2, l3, l4, l5, l6, l7, l8];
    TextRow {
        name,
        text,
        say_type: u8::try_from(say_type).unwrap_or(0),
        reply_type: u8::try_from(reply_type).unwrap_or(0),
        locales,
    }
}

/// Load the catalog and install it. Call once at world boot, before bots tick. Runs the queries
/// synchronously via `rt`, so it must be called off a Tokio worker — the world boot path qualifies.
pub fn load_and_install(pool: &PgPool, rt: &tokio::runtime::Handle) {
    let rows: Vec<RawRow> = rt
        .block_on(async {
            sqlx::query_as::<_, RawRow>(
                "SELECT name, text, say_type, reply_type, text_loc1, text_loc2, text_loc3, \
                 text_loc4, text_loc5, text_loc6, text_loc7, text_loc8 \
                 FROM vanilla.ai_playerbot_texts ORDER BY id",
            )
            .fetch_all(pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading playerbot texts");
            Vec::new()
        });
    let chances: Vec<(String, i64)> = rt
        .block_on(async {
            sqlx::query_as::<_, (String, i64)>(
                "SELECT name, probability FROM vanilla.ai_playerbot_texts_chance",
            )
            .fetch_all(pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading playerbot text chances");
            Vec::new()
        });
    let chances = chances
        .into_iter()
        .map(|(name, p)| (name, u32::try_from(p.clamp(0, 100)).unwrap_or(0)))
        .collect();
    playerbot::text_mgr::install(TextMgr::from_rows(
        rows.into_iter().map(to_row).collect(),
        chances,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_keeps_its_locale_columns_in_order() {
        let raw: RawRow = (
            "hello".into(),
            "Hello".into(),
            0,
            4,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            "Hola".into(),
            String::new(),
            "Привет".into(),
        );
        let row = to_row(raw);
        assert_eq!(row.reply_type, 4);
        assert_eq!(row.locales.get(5).map(String::as_str), Some("Hola"));
        assert_eq!(row.locales.get(7).map(String::as_str), Some("Привет"));
    }

    #[test]
    fn an_out_of_range_type_reads_as_zero() {
        let raw: RawRow = (
            "x".into(),
            "y".into(),
            -1,
            300,
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
            String::new(),
        );
        let row = to_row(raw);
        assert_eq!((row.say_type, row.reply_type), (0, 0));
    }
}
