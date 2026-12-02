//! Tradeskill-trainer recipe loading, relocated verbatim from [`super`](super).
//!
//! The trainer recipe/spell-chain loader and its cached table, plus the `sqlx::FromRow` staging rows
//! (`TradeskillRecipeRow`, `TrainCostRow`) the trainer chore reads through. The map-coupled trainer
//! *operations* stay on `MapState`. Byte-identical moves — bodies, doc comments, and `upstream:` tags
//! are carried unchanged; cross-accessed fields widened to `pub(crate)`.

use db::PgPool;

use super::block_on_in_place;

/// One tradeskill-trainer spell row joined to its `spell_template` effects: enough to resolve the
/// recipe it teaches and gate it the way `Player::GetTrainerSpellState` does.
#[derive(sqlx::FromRow)]
pub(crate) struct TradeskillRecipeRow {
    pub(crate) spell: i32,
    pub(crate) reqskill: i32,
    pub(crate) reqskillvalue: i32,
    pub(crate) reqlevel: i16,
    pub(crate) reqability1: Option<i64>,
    pub(crate) reqability2: Option<i64>,
    pub(crate) reqability3: Option<i64>,
    pub(crate) spelllevel: i64,
    pub(crate) effect1: i64,
    pub(crate) effect2: i64,
    pub(crate) effect3: i64,
    pub(crate) effecttriggerspell1: i64,
    pub(crate) effecttriggerspell2: i64,
    pub(crate) effecttriggerspell3: i64,
    pub(crate) effectmiscvalue2: i32,
}

/// Resolve a trainer spell to the recipe(s) it teaches: a spell with `LEARN_SPELL` effects teaches
/// its trigger spells, otherwise it teaches itself. upstream: the loader's `learnedSpell` resolution
/// plus the factory's per-effect learn loop.
pub(crate) fn resolve_taught_recipes(row: &TradeskillRecipeRow) -> Vec<u32> {
    const SPELL_EFFECT_LEARN_SPELL: i64 = 36;
    let triggers: Vec<u32> = [
        (row.effect1, row.effecttriggerspell1),
        (row.effect2, row.effecttriggerspell2),
        (row.effect3, row.effecttriggerspell3),
    ]
    .into_iter()
    .filter(|(effect, trigger)| *effect == SPELL_EFFECT_LEARN_SPELL && *trigger != 0)
    .map(|(_, trigger)| u32::try_from(trigger).unwrap_or(0))
    .collect();
    if triggers.is_empty() {
        vec![u32::try_from(row.spell).unwrap_or(0)]
    } else {
        triggers
    }
}

/// Load every tradeskill-trainer recipe row plus the spell-chain prerequisites for the recipes they
/// teach. Both queries run synchronously in-tick. upstream: the data the "learn recipes" loop in
/// `PlayerbotFactory::InitTradeSkills` walks (`sCreatureStorage` + `TrainerSpellData` + spell chain).
/// The tradeskill trainer recipe table (every trainable recipe + its spell-chain prerequisites),
/// loaded once and cached for the life of the process. This is static world data, so the factory's
/// one-shot `InitTradeSkills` learn and the runtime trainer chore share the same cached copy instead
/// of re-running the (heavy, multi-join) load on the map thread every time a bot visits a trainer.
#[expect(
    clippy::type_complexity,
    reason = "the cached tuple mirrors load_tradeskill_recipes' return shape"
)]
pub(crate) fn tradeskill_recipes(
    pool: &PgPool,
) -> &'static (
    Vec<TradeskillRecipeRow>,
    std::collections::HashMap<u32, (u32, u32)>,
) {
    static CACHE: std::sync::OnceLock<(
        Vec<TradeskillRecipeRow>,
        std::collections::HashMap<u32, (u32, u32)>,
    )> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| load_tradeskill_recipes(pool))
}

/// Every trainer's spell rows (cost, level, required skill) with the trainer's type, class and
/// race, loaded once and shared for the server's lifetime: trainer data never changes at runtime.
/// `bot_train_cost` runs on the map thread every time a bot works out its money budget, which the
/// vendor, repair, bag and weapon errands do often; querying per call stalled the busiest map on a
/// database round trip each time (Eastern Kingdoms bot ticks went from ~25 ms to ~150 ms with
/// Postgres at 160% CPU).
pub(crate) fn trainer_cost_rows(pool: &PgPool) -> &'static [TrainCostRow] {
    static CACHE: std::sync::OnceLock<Vec<TrainCostRow>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        let sql = "SELECT DISTINCT t.trainer_type, t.trainer_class, t.trainer_race, \
                   t.spell, t.spellcost, t.reqlevel, t.reqskill, t.reqskillvalue FROM ( \
               SELECT c.trainertype::int AS trainer_type, c.trainerclass::int AS trainer_class, \
                      c.trainerrace::int AS trainer_race, \
                      tt.spell, tt.spellcost, tt.reqlevel, tt.reqskill, tt.reqskillvalue \
                 FROM vanilla.npc_trainer_template tt \
                 JOIN plugins.creature_template_all c ON c.trainertemplateid = tt.entry \
                 WHERE c.trainertemplateid <> 0 \
               UNION ALL \
               SELECT c.trainertype::int, c.trainerclass::int, c.trainerrace::int, \
                      nt.spell, nt.spellcost, nt.reqlevel, nt.reqskill, nt.reqskillvalue \
                 FROM vanilla.npc_trainer nt \
                 JOIN plugins.creature_template_all c ON c.entry = nt.entry \
                 WHERE c.trainertemplateid = 0 \
             ) t";
        block_on_in_place(async { sqlx::query_as::<_, TrainCostRow>(sql).fetch_all(pool).await })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "loading trainer costs");
                Vec::new()
            })
    })
}

pub(crate) fn load_tradeskill_recipes(
    pool: &PgPool,
) -> (
    Vec<TradeskillRecipeRow>,
    std::collections::HashMap<u32, (u32, u32)>,
) {
    // Tradeskill trainers (trainertype 2), template-keyed preferred, else the trainer's own entry
    // rows, joined to each trainer spell's `spell_template` effects.
    let sql = "SELECT DISTINCT t.spell, t.reqskill, t.reqskillvalue, t.reqlevel, \
            t.reqability1, t.reqability2, t.reqability3, \
            st.spelllevel, st.effect1, st.effect2, st.effect3, \
            st.effecttriggerspell1, st.effecttriggerspell2, st.effecttriggerspell3, \
            st.effectmiscvalue2 \
        FROM ( \
            SELECT tt.spell, tt.reqskill, tt.reqskillvalue, tt.reqlevel, \
                   tt.reqability1, tt.reqability2, tt.reqability3 \
              FROM vanilla.npc_trainer_template tt \
              JOIN plugins.creature_template_all c ON c.trainertemplateid = tt.entry \
              WHERE c.trainertype = 2 AND c.trainertemplateid <> 0 \
            UNION \
            SELECT nt.spell, nt.reqskill, nt.reqskillvalue, nt.reqlevel, \
                   nt.reqability1, nt.reqability2, nt.reqability3 \
              FROM vanilla.npc_trainer nt \
              JOIN plugins.creature_template_all c ON c.entry = nt.entry \
              WHERE c.trainertype = 2 AND c.trainertemplateid = 0 \
        ) t \
        JOIN vanilla.spell_template st ON st.id = t.spell";
    let rows: Vec<TradeskillRecipeRow> = block_on_in_place(async {
        sqlx::query_as::<_, TradeskillRecipeRow>(sql)
            .fetch_all(pool)
            .await
    })
    .unwrap_or_else(|err| {
        tracing::error!(?err, "loading tradeskill trainer recipes");
        Vec::new()
    });

    let primaries: Vec<i32> = rows
        .iter()
        .filter_map(|row| resolve_taught_recipes(row).first().copied())
        .map(|spell| i32::try_from(spell).unwrap_or(0))
        .collect();
    let chain = block_on_in_place(async {
        sqlx::query_as::<_, (i32, i32, i32)>(
            "SELECT spell_id, prev_spell, req_spell FROM vanilla.spell_chain \
             WHERE spell_id = ANY($1)",
        )
        .bind(&primaries)
        .fetch_all(pool)
        .await
    })
    .unwrap_or_else(|err| {
        tracing::error!(?err, "loading recipe spell chains");
        Vec::new()
    })
    .into_iter()
    .map(|(spell_id, prev, req)| {
        (
            u32::try_from(spell_id).unwrap_or(0),
            (
                u32::try_from(prev).unwrap_or(0),
                u32::try_from(req).unwrap_or(0),
            ),
        )
    })
    .collect();

    (rows, chain)
}

/// One trainer-spell row reduced to its cost and learn requirements, for `bot_train_cost`, with the
/// trainer's type (0 class, 1 mount, 2 tradeskill) and the class / race it serves.
#[derive(sqlx::FromRow)]
pub(crate) struct TrainCostRow {
    pub(crate) trainer_type: i32,
    pub(crate) trainer_class: i32,
    pub(crate) trainer_race: i32,
    pub(crate) spell: i32,
    pub(crate) spellcost: i64,
    pub(crate) reqlevel: i16,
    pub(crate) reqskill: i32,
    pub(crate) reqskillvalue: i32,
}
