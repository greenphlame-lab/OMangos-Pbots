//! The DB-scripts engine's data: step sequences keyed by script id, loaded from the ten
//! `dbscripts_on_*` tables. The map task owns execution (delays, buddy resolution, command
//! effects) — this module is the store.
//!
//! upstream: classic/src/game/DBScripts/ScriptMgr.* (`ScriptInfo`, `LoadScripts`).

use std::collections::HashMap;

use db::PgPool;

/// Which trigger family a script id belongs to (separate id spaces per table).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScriptKind {
    /// `dbscripts_on_quest_start` — fired by `quest_template.startscript` at accept.
    QuestStart,
    /// `dbscripts_on_quest_end` — fired by `quest_template.completescript` at reward.
    QuestEnd,
    /// `dbscripts_on_gossip` — fired by `gossip_menu_option.action_script_id`.
    Gossip,
    /// `dbscripts_on_creature_death` — keyed by creature entry.
    CreatureDeath,
    /// `dbscripts_on_go_use` — keyed by the game object's spawn guid.
    GoUse,
    /// `dbscripts_on_go_template_use` — keyed by the game object's entry.
    GoTemplateUse,
    /// `dbscripts_on_spell` — keyed by spell id (the script-effect fallthrough).
    Spell,
    /// `dbscripts_on_event` — goober/trap/spell `SEND_EVENT` ids.
    Event,
    /// `dbscripts_on_relay` — chained from `SCRIPT_COMMAND_START_RELAY_SCRIPT`.
    Relay,
    /// `dbscripts_on_creature_movement` — fired when a patroller reaches a scripted point
    /// (`creature_movement`/`waypoint_path` `scriptid`).
    CreatureMovement,
}

/// One script step, fired `delay` milliseconds after the script starts.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    /// Milliseconds after script start (a 1s beat is stored as `1000`). upstream: the
    /// `std::chrono::milliseconds(delay)` schedule in `Map::ScriptsProcess`.
    pub delay: u32,
    /// A `conditions` row every command is gated on: a non-zero id that does not hold skips the
    /// step outright — this is the FIRST line of the command switch, ahead of every arm.
    /// upstream: `ScriptAction::ExecuteDbscriptCommand`'s
    /// `if (m_script->condition_id && !sObjectMgr.IsConditionSatisfied(...)) return false;`
    pub condition_id: u32,
    /// The movement velocity in yards/second for the `MOVE_TO`/`MOVE_DYNAMIC` splines; `0` means
    /// "the unit's own speed". upstream: `ScriptInfo::speed` → `MotionMaster::MovePoint(…, speed,
    /// …)` → `MoveSplineInit::SetVelocity` (which falls back to `GetSpeed()` for `0`).
    pub speed: f32,
    /// `SCRIPT_COMMAND_*`.
    pub command: u32,
    /// The three generic arguments.
    pub datalong: [u32; 3],
    /// Search for this creature/GO entry near the source to (re)bind source or target.
    pub buddy_entry: u32,
    /// Buddy search radius in yards (with `BUDDY_BY_GUID`, the spawn guid instead).
    pub search_radius: u32,
    /// `SCRIPT_FLAG_*` bits (buddy-as-target, reverse, self-target, additional…).
    pub data_flags: u32,
    /// The four signed arguments (text ids, relay ids…).
    pub dataint: [i32; 4],
    /// Position arguments.
    pub x: f32,
    /// Position arguments.
    pub y: f32,
    /// Position arguments.
    pub z: f32,
    /// Facing argument.
    pub o: f32,
}

impl Step {
    /// Whether this step's buddy resolves against creatures (`true`) or gameobjects (`false`).
    /// The GO-typed commands (`RESPAWN_GAMEOBJECT`, `OPEN_DOOR`/`CLOSE_DOOR`, `ACTIVATE_OBJECT`,
    /// `GO_LOCK_STATE`, `DESPAWN_GO`, `RESET_GO`) always take a gameobject buddy;
    /// `TERMINATE_SCRIPT`, `SET_FACING` and `MOVE_DYNAMIC` accept either, selected by
    /// `BUDDY_BY_GO`; everything else is a creature buddy. upstream:
    /// `ScriptInfo::IsCreatureBuddy` / `IsCreatureAndGOBuddy` (DBScripts/ScriptMgr.h).
    #[must_use]
    pub fn is_creature_buddy(&self) -> bool {
        match self.command {
            // TERMINATE_SCRIPT (31) / SET_FACING (36) / MOVE_DYNAMIC (37): the flag decides.
            31 | 36 | 37 => self.data_flags & flag::BUDDY_BY_GO == 0,
            // The gameobject commands: 9, 11, 12, 13, 27, 40, 43.
            9 | 11 | 12 | 13 | 27 | 40 | 43 => false,
            _ => true,
        }
    }
}

/// `SCRIPT_FLAG_*`. upstream: DBScripts/ScriptMgr.h.
pub mod flag {
    /// The buddy becomes the target (else the source).
    pub const BUDDY_AS_TARGET: u32 = 0x01;
    /// Swap source and target before running.
    pub const REVERSE_DIRECTION: u32 = 0x02;
    /// The source targets itself.
    pub const SOURCE_TARGETS_SELF: u32 = 0x04;
    /// Command-specific extra behavior.
    pub const COMMAND_ADDITIONAL: u32 = 0x08;
    /// `search_radius` is a spawn guid, not a radius.
    pub const BUDDY_BY_GUID: u32 = 0x10;
    /// `buddy_entry` is a spawn-group id; the buddies are that group's live members.
    pub const BUDDY_BY_SPAWN_GROUP: u32 = 0x100;
    /// Every eligible buddy acts, not just the nearest one.
    pub const ALL_ELIGIBLE_BUDDIES: u32 = 0x200;
    /// The buddy/search entry is a gameobject, not a creature (commands that accept either).
    pub const BUDDY_BY_GO: u32 = 0x400;
    /// `buddy_entry` is a string id; the buddies are the objects tagged with it.
    pub const BUDDY_BY_STRING_ID: u32 = 0x800;
}

/// The SELECT for one `dbscripts_on_*` table, assembled at compile time so every statement stays
/// a `&'static str` literal (sqlx refuses a runtime-built SQL string).
macro_rules! script_query {
    ($table:literal) => {
        concat!(
            "SELECT id, delay, command, datalong::bigint AS datalong, datalong2, datalong3, \
             buddy_entry::bigint AS buddy_entry, search_radius::bigint AS search_radius, \
             data_flags, dataint, dataint2, dataint3, dataint4, x, y, z, o, condition_id, speed \
             FROM vanilla.",
            $table,
            " ORDER BY id, delay, priority"
        )
    };
}

/// The ten `dbscripts_on_*` tables as `(kind, table name, statement)`, in the order
/// [`ScriptStore::load`] reads them.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `scriptTableNames`
const SCRIPT_TABLES: [(ScriptKind, &str, &str); 10] = [
    (
        ScriptKind::QuestStart,
        "dbscripts_on_quest_start",
        script_query!("dbscripts_on_quest_start"),
    ),
    (
        ScriptKind::QuestEnd,
        "dbscripts_on_quest_end",
        script_query!("dbscripts_on_quest_end"),
    ),
    (
        ScriptKind::Gossip,
        "dbscripts_on_gossip",
        script_query!("dbscripts_on_gossip"),
    ),
    (
        ScriptKind::CreatureDeath,
        "dbscripts_on_creature_death",
        script_query!("dbscripts_on_creature_death"),
    ),
    (
        ScriptKind::GoUse,
        "dbscripts_on_go_use",
        script_query!("dbscripts_on_go_use"),
    ),
    (
        ScriptKind::GoTemplateUse,
        "dbscripts_on_go_template_use",
        script_query!("dbscripts_on_go_template_use"),
    ),
    (
        ScriptKind::Spell,
        "dbscripts_on_spell",
        script_query!("dbscripts_on_spell"),
    ),
    (
        ScriptKind::Event,
        "dbscripts_on_event",
        script_query!("dbscripts_on_event"),
    ),
    (
        ScriptKind::CreatureMovement,
        "dbscripts_on_creature_movement",
        script_query!("dbscripts_on_creature_movement"),
    ),
    (
        ScriptKind::Relay,
        "dbscripts_on_relay",
        script_query!("dbscripts_on_relay"),
    ),
];

/// One raw `dbscripts_on_*` row.
///
/// A runtime `query_as` rather than the checked `sqlx::query!` macro: the ten tables disagree on
/// the width of `datalong`, `buddy_entry` and `search_radius` (`integer` in some, `bigint` in
/// others), so the SELECT widens those three to `bigint` and one `FromRow` serves every table.
/// Not being compile-time checked, the decode is covered by
/// `every_dbscript_query_decodes_against_the_live_schema`.
#[derive(sqlx::FromRow)]
struct ScriptRow {
    id: i32,
    delay: i64,
    command: i32,
    datalong: i64,
    datalong2: i64,
    datalong3: i64,
    buddy_entry: i64,
    search_radius: i64,
    data_flags: i64,
    dataint: i32,
    dataint2: i32,
    dataint3: i32,
    dataint4: i32,
    x: f32,
    y: f32,
    z: f32,
    o: f32,
    condition_id: i32,
    speed: f32,
}

/// Which `dbscript_random_templates` id space a template id lives in.
/// upstream: classic/src/game/DBScripts/ScriptMgr.h `ScriptMgr::ScriptTemplateType`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TemplateKind {
    /// `STRING_TEMPLATE` — a pool of `broadcast_text` ids for `SCRIPT_COMMAND_TALK`'s
    /// `datalong` and `EventAI`'s `ACTION_T_TEXT_NEW` template parameter.
    String,
    /// `RELAY_TEMPLATE` — a pool of `dbscripts_on_relay` ids for
    /// `SCRIPT_COMMAND_START_RELAY_SCRIPT`'s `datalong2`.
    Relay,
}

impl TemplateKind {
    /// The `dbscript_random_templates.type` value, or `None` for a row upstream rejects
    /// (`type >= MAX_TYPE`).
    fn from_raw(raw: i64) -> Option<Self> {
        match raw {
            0 => Some(Self::String),
            1 => Some(Self::Relay),
            _ => None,
        }
    }
}

/// One template id's candidates, split the way upstream keeps them: rows with a non-zero `chance`
/// are rolled first as a cumulative percentage, and the zero-chance rows are the uniform fallback.
///
/// upstream: `ScriptMgr::m_scriptTemplatesExplicitlyChanced` / `m_scriptTemplatesEquallyChanced`
#[derive(Debug, Default)]
struct RandomTemplate {
    /// `(target_id, chance)` in load order — the cumulative roll walks them in exactly this order.
    chanced: Vec<(i32, u32)>,
    /// The `chance = 0` targets, picked uniformly when the chanced walk selects nothing.
    equal: Vec<i32>,
}

/// Every loaded script, by kind and id, plus the `dbscript_random_templates` pools the TALK and
/// `START_RELAY_SCRIPT` commands roll against.
#[derive(Debug, Default)]
pub struct ScriptStore {
    scripts: HashMap<(ScriptKind, u32), Vec<Step>>,
    templates: HashMap<(TemplateKind, u32), RandomTemplate>,
}

impl ScriptStore {
    /// An empty store (load-failure fallback: triggers simply do nothing).
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// The steps of one script, in firing order.
    #[must_use]
    pub fn get(&self, kind: ScriptKind, id: u32) -> Option<&[Step]> {
        self.scripts.get(&(kind, id)).map(Vec::as_slice)
    }

    /// Test seam: a store holding one script's steps under `(kind, id)`.
    #[cfg(test)]
    pub(crate) fn from_steps(kind: ScriptKind, id: u32, steps: Vec<Step>) -> Self {
        let mut store = Self::default();
        store.scripts.insert((kind, id), steps);
        store
    }

    /// Test seam: add one more script's steps under `(kind, id)` — a chain of scripts that start
    /// one another.
    #[cfg(test)]
    pub(crate) fn with_steps(mut self, kind: ScriptKind, id: u32, steps: Vec<Step>) -> Self {
        self.scripts.insert((kind, id), steps);
        self
    }

    /// Test seam: register a `dbscript_random_templates` pool of equally-chanced targets.
    #[cfg(test)]
    pub(crate) fn with_equal_template(
        mut self,
        kind: TemplateKind,
        id: u32,
        targets: Vec<i32>,
    ) -> Self {
        self.templates.insert(
            (kind, id),
            RandomTemplate {
                chanced: Vec::new(),
                equal: targets,
            },
        );
        self
    }

    /// Loads all ten script tables plus `dbscript_random_templates`.
    ///
    /// # Errors
    /// Returns the database error if a read fails.
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let mut store = Self::default();
        let wide = |value: i64| u32::try_from(value.unsigned_abs()).unwrap_or(u32::MAX);
        for (kind, _, query) in SCRIPT_TABLES {
            let rows: Vec<ScriptRow> = sqlx::query_as(query).fetch_all(pool).await?;
            for row in rows {
                store
                    .scripts
                    .entry((kind, wide(i64::from(row.id))))
                    .or_default()
                    .push(Step {
                        delay: wide(row.delay),
                        condition_id: wide(i64::from(row.condition_id)),
                        speed: row.speed,
                        command: wide(i64::from(row.command)),
                        datalong: [wide(row.datalong), wide(row.datalong2), wide(row.datalong3)],
                        buddy_entry: wide(row.buddy_entry),
                        search_radius: wide(row.search_radius),
                        data_flags: wide(row.data_flags),
                        dataint: [row.dataint, row.dataint2, row.dataint3, row.dataint4],
                        x: row.x,
                        y: row.y,
                        z: row.z,
                        o: row.o,
                    });
            }
        }
        // upstream: `ScriptMgr::LoadDbScriptRandomTemplates` — a row with an out-of-range `type`
        // is logged and dropped, and `chance` splits the pool into the cumulative-roll list and
        // the uniform one.
        let templates: Vec<(i64, i64, i32, i32)> = sqlx::query_as(
            "SELECT id, type, target_id, chance FROM vanilla.dbscript_random_templates",
        )
        .fetch_all(pool)
        .await?;
        for (id, kind, target_id, chance) in templates {
            let Some(kind) = TemplateKind::from_raw(kind) else {
                tracing::warn!(
                    id,
                    kind,
                    "dbscript_random_templates row has an invalid type"
                );
                continue;
            };
            let entry = store.templates.entry((kind, wide(id))).or_default();
            if chance == 0 {
                entry.equal.push(target_id);
            } else {
                entry.chanced.push((target_id, chance.unsigned_abs()));
            }
        }
        Ok(store)
    }

    /// A `dbscript_random_templates` roll: the `target_id` chosen for template `id`, or `0` when
    /// the template is empty or the chanced walk falls through with no uniform fallback (upstream's
    /// callers treat `0` as "do nothing", not as text/relay id zero).
    ///
    /// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `ScriptMgr::GetRandomScriptTemplateId`
    #[must_use]
    pub fn random_template(&self, kind: TemplateKind, id: u32) -> i32 {
        use rand::Rng;
        let mut rng = rand::rng();
        // `rand_chance()` is `rand_norm() * 100`, i.e. [0, 100).
        let chance_roll = rng.random_range(0.0..100.0);
        self.random_template_with(kind, id, chance_roll, |len| rng.random_range(0..len))
    }

    /// [`Self::random_template`] with both rolls injected, so the selection is testable.
    /// `chance_roll` is upstream's `rand_chance()` in [0, 100); `equal_pick` is `urand(0, len - 1)`.
    fn random_template_with(
        &self,
        kind: TemplateKind,
        id: u32,
        chance_roll: f32,
        equal_pick: impl FnOnce(usize) -> usize,
    ) -> i32 {
        let Some(template) = self.templates.get(&(kind, id)) else {
            return 0;
        };
        let mut cumulative = 0_u32;
        for &(target, chance) in &template.chanced {
            cumulative += chance;
            #[expect(
                clippy::cast_precision_loss,
                reason = "upstream compares the cumulative percentage against a float roll"
            )]
            if cumulative as f32 >= chance_roll {
                return target;
            }
        }
        if template.equal.is_empty() {
            return 0;
        }
        let index = equal_pick(template.equal.len());
        template
            .equal
            .get(index)
            .or_else(|| template.equal.last())
            .copied()
            .unwrap_or(0)
    }

    /// Total `dbscript_random_templates` ids loaded (startup log).
    #[must_use]
    pub fn template_count(&self) -> usize {
        self.templates.len()
    }

    /// Total scripts loaded (startup log).
    #[must_use]
    pub fn len(&self) -> usize {
        self.scripts.len()
    }

    /// Whether nothing loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A step with everything zeroed but the fields under test.
    fn step(command: u32, data_flags: u32) -> Step {
        Step {
            delay: 0,
            condition_id: 0,
            speed: 0.0,
            command,
            datalong: [0; 3],
            buddy_entry: 0,
            search_radius: 0,
            data_flags,
            dataint: [0; 4],
            x: 0.0,
            y: 0.0,
            z: 0.0,
            o: 0.0,
        }
    }

    #[test]
    fn gameobject_commands_take_gameobject_buddies() {
        // upstream: `IsCreatureBuddy` returns false for the GO commands regardless of flags.
        for command in [9, 11, 12, 13, 27, 40, 43] {
            assert!(
                !step(command, 0).is_creature_buddy(),
                "command {command} must resolve a gameobject buddy"
            );
        }
    }

    #[test]
    fn dual_commands_follow_the_buddy_by_go_flag() {
        // TERMINATE_SCRIPT / SET_FACING / MOVE_DYNAMIC accept either kind.
        for command in [31, 36, 37] {
            assert!(step(command, 0).is_creature_buddy());
            assert!(!step(command, flag::BUDDY_BY_GO).is_creature_buddy());
        }
    }

    #[test]
    fn other_commands_default_to_creature_buddies_even_with_the_go_flag() {
        // upstream checks `IsCreatureAndGOBuddy` before honouring BUDDY_BY_GO; a plain command
        // keeps its creature buddy even when the flag is wrongly set.
        assert!(step(18, flag::BUDDY_BY_GO).is_creature_buddy());
    }

    /// A store with one chanced and one equal template, mirroring the shipped shape:
    /// 65 string-template ids are entirely equally-chanced, and the relay side carries the only
    /// non-zero `chance` rows (template 20's 50/50 and 4072/61935's 20/80).
    fn template_store() -> ScriptStore {
        let mut store = ScriptStore::default();
        store.templates.insert(
            (TemplateKind::Relay, 4072),
            RandomTemplate {
                chanced: vec![(0, 20), (4072, 80)],
                equal: Vec::new(),
            },
        );
        store.templates.insert(
            (TemplateKind::String, 901),
            RandomTemplate {
                chanced: Vec::new(),
                equal: vec![1521, 1522, 1523],
            },
        );
        store
    }

    #[test]
    fn an_unknown_random_template_rolls_zero() {
        // upstream: `m_scriptTemplates[type][id].empty()` returns 0, and every caller treats 0 as
        // "do nothing" — the NPC stays silent, the relay does not start.
        let store = template_store();
        assert_eq!(
            store.random_template_with(TemplateKind::String, 7, 0.0, |_| 0),
            0
        );
        assert_eq!(
            store.random_template_with(TemplateKind::Relay, 7, 0.0, |_| 0),
            0
        );
    }

    #[test]
    fn an_explicitly_chanced_template_walks_the_cumulative_percentage() {
        // upstream: the chanced list is walked in load order accumulating `chance` until the sum
        // reaches `rand_chance()`; 20/80 means rolls in [0, 20] take the first target.
        let store = template_store();
        for (roll, expected) in [(0.0, 0), (19.5, 0), (20.0, 0), (20.5, 4072), (99.9, 4072)] {
            assert_eq!(
                store.random_template_with(TemplateKind::Relay, 4072, roll, |_| 0),
                expected,
                "roll {roll} must select {expected}"
            );
        }
    }

    #[test]
    fn an_equally_chanced_template_picks_uniformly() {
        // upstream: `urand(0, equallyChanced.size() - 1)` indexes the zero-chance list.
        let store = template_store();
        for (index, expected) in [(0, 1521), (1, 1522), (2, 1523)] {
            assert_eq!(
                store.random_template_with(TemplateKind::String, 901, 50.0, |_| index),
                expected
            );
        }
    }

    /// The ten `dbscripts_on_*` reads and the `dbscript_random_templates` read are runtime
    /// `sqlx::query_as`, not the checked macro: nothing offline verifies that `delay`/`data_flags`
    /// really are `bigint`, that `condition_id` is an `integer`, or that `speed` is a `real`. A
    /// width mismatch makes `fetch_all` fail at startup and the whole script engine fall back to
    /// an empty store — every scripted event in the world silently stops. This runs the real
    /// statements against the live schema.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_dbscript_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let store = ScriptStore::load(&pool).await?;
        for (kind, table, _) in SCRIPT_TABLES {
            let census: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT count(DISTINCT id) FROM vanilla.{table}"
            )))
            .fetch_one(&pool)
            .await?;
            let loaded = store
                .scripts
                .keys()
                .filter(|(loaded_kind, _)| *loaded_kind == kind)
                .count();
            assert_eq!(
                i64::try_from(loaded).unwrap_or(i64::MAX),
                census,
                "every {table} script id must survive the decode"
            );
        }
        // The two columns this loader gained: a decode that quietly zeroed them would leave the
        // gate and the escort speed looking exactly like the pre-fix behaviour.
        let gated: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.dbscripts_on_go_template_use WHERE condition_id <> 0",
        )
        .fetch_one(&pool)
        .await?;
        let loaded_gated = store
            .scripts
            .iter()
            .filter(|((kind, _), _)| *kind == ScriptKind::GoTemplateUse)
            .flat_map(|(_, steps)| steps.iter())
            .filter(|step| step.condition_id != 0)
            .count();
        assert_eq!(
            i64::try_from(loaded_gated).unwrap_or(i64::MAX),
            gated,
            "every condition-gated go_template_use step must keep its condition id"
        );
        let fast: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM vanilla.dbscripts_on_quest_end WHERE speed <> 0",
        )
        .fetch_one(&pool)
        .await?;
        let loaded_fast = store
            .scripts
            .iter()
            .filter(|((kind, _), _)| *kind == ScriptKind::QuestEnd)
            .flat_map(|(_, steps)| steps.iter())
            .filter(|step| step.speed != 0.0)
            .count();
        assert_eq!(
            i64::try_from(loaded_fast).unwrap_or(i64::MAX),
            fast,
            "every quest_end step with a scripted speed must keep it"
        );

        let template_ids: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (SELECT DISTINCT id, type FROM vanilla.dbscript_random_templates \
             WHERE type < 2) t",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            i64::try_from(store.template_count()).unwrap_or(i64::MAX),
            template_ids,
            "every dbscript_random_templates id must survive the decode"
        );
        Ok(())
    }
}
