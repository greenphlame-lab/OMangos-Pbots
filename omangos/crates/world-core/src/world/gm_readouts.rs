//! The read-only GM inventories: the `.trigger` sub-table and the `.list` sub-table.
//!
//! Every handler here PRINTS and changes nothing — they are the content-debugging surface a GM uses
//! to answer "where is this spawned", "who owns one of these" and "what am I standing in". The
//! spawn/item inventories run their queries off the map loop and come back as a single
//! [`MapCommand::GmReply`]; the area-trigger and aura/talent readouts are answered synchronously
//! from the DBCs and the map's own state.
//!
//! upstream: classic/src/game/Chat/Level2.cpp `HandleTriggerCommand`/`HandleTriggerActiveCommand`/
//! `HandleTriggerNearCommand` + classic/src/game/Chat/Level3.cpp `HandleListAreaTriggerCommand`/
//! `HandleListAurasCommand`/`HandleListCreatureCommand`/`HandleListItemCommand`/
//! `HandleListObjectCommand`/`HandleListTalentsCommand`

use std::collections::HashMap;

use db::PgPool;
use dbc::AreaTriggerVolume;
use shared::ObjectGuid;

use super::MapState;
use super::gm_state::{self, gm_reply};
use super::{MapCommand, commands, quests};
use crate::entities::{AreaTriggerTeleport, Entity};

/// `LANG_TRIGGER_TAVERN` — appended to a trigger line when `areatrigger_tavern` names it.
const TAVERN: &str = " [Tavern]";
/// `LANG_TRIGGER_QUEST` — appended when `areatrigger_involvedrelation` names it.
const QUEST: &str = " [Quest]";
/// `LANG_COMMAND_NOTRIGGERFOUND`.
const NO_TRIGGER_FOUND: &str = "No areatriggers found!";

/// `SPELL_EFFECT_LEARN_SPELL`. upstream: SharedDefines.h.
const SPELL_EFFECT_LEARN_SPELL: i32 = 36;

/// `WorldObject::GetDistance2d(x, y)` — plane distance MINUS the caller's bounding radius, floored
/// at zero. Upstream's default `DIST_CALC_BOUNDING_RADIUS`, which is what every `(Dist %f)` suffix
/// in the trigger readouts is measured with.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::GetDistance2d` (:1344)
fn distance_2d(from: (f32, f32), bounding_radius: f32, x: f32, y: f32) -> f32 {
    let (dx, dy) = (from.0 - x, from.1 - y);
    let dist = dx.hypot(dy) - bounding_radius;
    if dist > 0.0 { dist } else { 0.0 }
}

/// The caller's position and bounding radius — everything the distance suffixes need.
fn caller_origin(world: &MapState, player_guid: ObjectGuid) -> Option<((f32, f32, f32), f32)> {
    let position = world.sim.map.get(player_guid).map(Entity::position)?;
    Some((
        (position.x, position.y, position.z),
        world.sim.unit_bounding_radius(player_guid),
    ))
}

/// One `-> [Trigger target N] …` line for a trigger that has an `areatrigger_teleport` row.
/// `subpart` is upstream's "this hangs off the trigger line above" form, which prints the arrow and
/// drops the distance suffix.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::ShowTriggerTargetListHelper` (:169)
fn trigger_target_line(
    id: u32,
    teleport: &AreaTriggerTeleport,
    from: (f32, f32),
    bounding_radius: f32,
    subpart: bool,
) -> String {
    let arrow = if subpart { " -> " } else { "" };
    let target = &teleport.target;
    let distance = if subpart {
        String::new()
    } else {
        format!(
            " (Dist {:.6})",
            distance_2d(from, bounding_radius, target.x, target.y)
        )
    };
    // upstream: LANG_TRIGGER_TARGET_LIST_CHAT.
    format!(
        "{arrow}|cffffffff|Hareatrigger_target:{id}|h[Trigger target {id}]|h|r Map {} X:{:.6} Y:{:.6} Z:{:.6}{distance}",
        target.map, target.x, target.y, target.z,
    )
}

/// The one-or-two lines describing a single area trigger: where its volume is, how far off it is,
/// its tavern/quest badges, and — when it teleports — the destination hanging below it.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::ShowTriggerListHelper` (:190)
fn trigger_lines(
    world: &MapState,
    volume: &AreaTriggerVolume,
    from: (f32, f32),
    bounding_radius: f32,
) -> Vec<String> {
    let tavern = if world.sim.quest_store.is_tavern_trigger(volume.id) {
        TAVERN
    } else {
        ""
    };
    let quest = if world.sim.quest_store.trigger_quest(volume.id).is_some() {
        QUEST
    } else {
        ""
    };
    // upstream: LANG_TRIGGER_LIST_CHAT.
    let mut lines = vec![format!(
        "|cffffffff|Hareatrigger:{id}|h[Trigger {id}]|h|r Map {map} X:{x:.6} Y:{y:.6} Z:{z:.6} (Dist {dist:.6}){tavern}{quest}",
        id = volume.id,
        map = volume.map,
        x = volume.x,
        y = volume.y,
        z = volume.z,
        dist = distance_2d(from, bounding_radius, volume.x, volume.y),
    )];
    if let Some(teleport) = world.sim.areatrigger_teleports.get(&volume.id) {
        lines.push(trigger_target_line(
            volume.id,
            teleport,
            from,
            bounding_radius,
            true,
        ));
    }
    lines
}

/// The character fields `Player::CanUseItem(ItemPrototype const*)` reads, snapshotted off the map
/// so the `[usable]` badge can be decided beside the `item_template` row the name comes from.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CanUseItem` (:9873)
struct ItemViewer {
    /// `getClassMask()`.
    class_mask: i32,
    /// `getRaceMask()`.
    race_mask: i32,
    /// `GetLevel()`.
    level: i32,
    /// `GetHonorHighestRankInfo().rank`.
    honor_rank: i32,
    /// `GetSkillValue(line)` per known line.
    skills: Vec<(u16, u16)>,
    /// `HasSpell(id)`.
    spells: Vec<u32>,
}

/// Snapshots the caller for [`item_list_line`]; `None` when they are not a player on this map
/// (upstream's console case, where `target` is null and nothing is ever marked usable).
fn item_viewer(world: &MapState, player_guid: ObjectGuid) -> Option<ItemViewer> {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return None;
    };
    Some(ItemViewer {
        class_mask: 1_i32 << (i32::from(player.class).saturating_sub(1)),
        race_mask: 1_i32 << (i32::from(player.race).saturating_sub(1)),
        level: i32::from(player.level),
        honor_rank: i32::from(player.honor.highest_rank_info().rank),
        skills: player
            .skills
            .iter()
            .map(|rank| (rank.skill, rank.value))
            .collect(),
        spells: player.spells.clone(),
    })
}

/// `ShowItemListHelper` — the item line for a requirement listing, with `[usable]` when the caller
/// could equip/use it. The name and the gate columns come from one `item_template` read; an entry
/// with no row prints nothing at all, exactly as upstream's early `return`.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::ShowItemListHelper` (:2375)
async fn item_list_line(pool: &PgPool, item: u32, viewer: Option<&ItemViewer>) -> String {
    let row = sqlx::query_as::<_, (String, i32, i32, i32, i32, i32, i32, i16)>(
        "SELECT name, allowableclass, allowablerace, requiredskill, requiredskillrank, \
         requiredspell, requiredhonorrank, requiredlevel \
         FROM vanilla.item_template WHERE entry = $1",
    )
    .bind(i32::try_from(item).unwrap_or(0))
    .fetch_optional(pool)
    .await;
    let (
        name,
        allowable_class,
        allowable_race,
        required_skill,
        required_skill_rank,
        required_spell,
        required_honor_rank,
        required_level,
    ) = match row {
        Ok(Some(row)) => row,
        Ok(None) => return String::new(),
        Err(err) => {
            tracing::error!(?err, item, "GM item listing query failed");
            return String::new();
        }
    };
    let usable = viewer.is_some_and(|viewer| {
        if allowable_class & viewer.class_mask == 0 || allowable_race & viewer.race_mask == 0 {
            return false;
        }
        if let Ok(line) = u16::try_from(required_skill)
            && line != 0
        {
            let value = viewer
                .skills
                .iter()
                .find(|(known, _)| *known == line)
                .map_or(0, |(_, value)| *value);
            if value == 0 || i32::from(value) < required_skill_rank {
                return false;
            }
        }
        if let Ok(spell) = u32::try_from(required_spell)
            && spell != 0
            && !viewer.spells.contains(&spell)
        {
            return false;
        }
        // `direct_action` defaults to true at this call site, so the honor gate applies.
        if viewer.honor_rank < required_honor_rank {
            return false;
        }
        viewer.level >= i32::from(required_level)
    });
    // upstream: LANG_COMMAND_ITEM_USABLE / LANG_ITEM_LIST_CHAT.
    let usable_str = if usable { "[usable]" } else { "" };
    format!("{item} - |cffffffff|Hitem:{item}:0:0:0:0:0:0:0|h[{name}]|h|r {usable_str}")
}

/// `ShowQuestListHelper` — the quest line, with the caller's own status on it appended.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::ShowQuestListHelper` (:2693)
fn quest_list_line(world: &MapState, quest: u32, viewer: ObjectGuid) -> Option<String> {
    let template = world.sim.quest_store.get(quest)?;
    let status = match world.sim.map.get(viewer) {
        Some(Entity::Player(player)) => {
            let logged = player
                .quest_log
                .iter()
                .find(|slot| slot.quest == quest)
                .map_or(quests::status::NONE, |slot| slot.status);
            if logged == quests::status::COMPLETE {
                if player.completed_quests.contains(&quest) {
                    // upstream: LANG_COMMAND_QUEST_REWARDED.
                    " [rewarded]"
                } else {
                    // upstream: LANG_COMMAND_QUEST_COMPLETE.
                    " [complete]"
                }
            } else if logged == quests::status::INCOMPLETE {
                // upstream: LANG_COMMAND_QUEST_ACTIVE.
                " [active]"
            } else {
                ""
            }
        }
        _ => "",
    };
    // upstream: LANG_QUEST_LIST_CHAT.
    Some(format!(
        "{quest} - |cffffffff|Hquest:{quest}:{level}|h[{title}]|h|r {status}",
        level = template.quest_level,
        title = template.title,
    ))
}

/// `.trigger [id]` — one area trigger in full: its volume, its destination, and every requirement
/// the `areatrigger_teleport` row gates entry on. With no id it picks the nearest trigger on the
/// caller's map.
///
/// The requirement ITEM names are the one thing that is not on this map, so when a trigger gates on
/// items the tail of the reply is assembled off-loop from `item_template` and arrives as a second
/// message; everything before it goes out immediately, preserving upstream's print order.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleTriggerCommand` (:213)
pub(crate) fn gm_trigger(world: &mut MapState, player_guid: ObjectGuid, id: Option<u32>) {
    /// `MAP_SIZE * MAP_SIZE` — upstream's initial "nothing found yet" squared distance. A trigger
    /// further away than one map edge therefore cannot win the nearest-trigger search, which is
    /// upstream's behaviour and not a rounding artefact.
    #[expect(
        clippy::excessive_precision,
        reason = "upstream's SIZE_OF_GRIDS literal (533.33333f) verbatim"
    )]
    const MAP_SIZE: f32 = 533.333_33 * 64.0;

    let Some(((x, y, _z), bounding_radius)) = caller_origin(world, player_guid) else {
        return;
    };
    let map = world.sim.map_id;
    let volume = if let Some(id) = id {
        let Some((trigger_map, tx, ty, tz)) = world.sim.dbc.area_trigger_source(id) else {
            // upstream: LANG_COMMAND_GOAREATRNOTFOUND.
            return gm_reply(
                world,
                player_guid,
                format!("Areatrigger ID {id} not found!"),
            );
        };
        AreaTriggerVolume {
            id,
            map: trigger_map,
            x: tx,
            y: ty,
            z: tz,
        }
    } else {
        {
            let mut best: Option<(f32, AreaTriggerVolume)> = None;
            let mut closest = MAP_SIZE * MAP_SIZE;
            for volume in world.sim.dbc.area_triggers_on_map(map) {
                let (dx, dy) = (volume.x - x, volume.y - y);
                let test = dx.mul_add(dx, dy * dy);
                if test >= closest {
                    continue;
                }
                closest = test;
                best = Some((test, volume));
            }
            match best {
                Some((_, volume)) => volume,
                None => return gm_reply(world, player_guid, NO_TRIGGER_FOUND),
            }
        }
    };

    let mut lines = trigger_lines(world, &volume, (x, y), bounding_radius);
    let teleport = world.sim.areatrigger_teleports.get(&volume.id).cloned();
    if let Some(teleport) = &teleport {
        // upstream: LANG_TRIGGER_REQ_LEVEL.
        lines.push(format!("Required level {}", teleport.required_level));
    }
    if let Some(quest) = world.sim.quest_store.trigger_quest(volume.id) {
        // upstream: LANG_TRIGGER_EXPLORE_QUEST.
        lines.push("Explore quest:".to_owned());
        lines.extend(quest_list_line(world, quest, player_guid));
    }
    // The required-quest block prints AFTER the required-item block, so when items are involved the
    // whole tail has to travel with them.
    let mut tail = Vec::new();
    if let Some(teleport) = &teleport
        && teleport.required_quest != 0
    {
        // upstream: LANG_TRIGGER_REQ_QUEST.
        tail.push("Required quest:".to_owned());
        tail.extend(quest_list_line(world, teleport.required_quest, player_guid));
    }
    let required_items: Vec<u32> = teleport
        .as_ref()
        .map(|teleport| {
            [teleport.required_item, teleport.required_item2]
                .into_iter()
                .filter(|item| *item != 0)
                .collect()
        })
        .unwrap_or_default();
    if required_items.is_empty() {
        lines.extend(tail);
        for line in lines {
            gm_reply(world, player_guid, line);
        }
        return;
    }
    for line in lines {
        gm_reply(world, player_guid, line);
    }
    // upstream: LANG_TRIGGER_REQ_ITEMS, then one `ShowItemListHelper` per required item.
    let viewer = item_viewer(world, player_guid);
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let mut lines = vec!["Required Items:".to_owned()];
        for item in required_items {
            lines.push(item_list_line(&pool, item, viewer.as_ref()).await);
        }
        lines.extend(tail);
        let _ = tx.send(MapCommand::GmReply {
            player: player_guid,
            lines,
        });
    });
}

/// `.trigger active` — every area-trigger volume the caller is standing inside.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleTriggerActiveCommand` (:312)
pub(crate) fn gm_trigger_active(world: &mut MapState, player_guid: ObjectGuid) {
    let Some(((x, y, z), bounding_radius)) = caller_origin(world, player_guid) else {
        return;
    };
    let map = world.sim.map_id;
    // `IsPointInAreaTriggerZone(atEntry, mapid, x, y, z)` with the default zero slack.
    let inside: Vec<u32> = world
        .sim
        .dbc
        .area_triggers_containing(map, x, y, z, 0.0)
        .collect();
    let mut lines = Vec::new();
    for id in inside {
        if let Some((map, tx, ty, tz)) = world.sim.dbc.area_trigger_source(id) {
            lines.extend(trigger_lines(
                world,
                &AreaTriggerVolume {
                    id,
                    map,
                    x: tx,
                    y: ty,
                    z: tz,
                },
                (x, y),
                bounding_radius,
            ));
        }
    }
    if lines.is_empty() {
        return gm_reply(world, player_guid, NO_TRIGGER_FOUND);
    }
    for line in lines {
        gm_reply(world, player_guid, line);
    }
}

/// `.trigger near [distance]` — the trigger volumes AND the teleport destinations within
/// `distance` yards (2D, centre to centre) of the caller on this map. Upstream runs the two sweeps
/// separately and in that order, so a trigger whose own volume and whose destination are both close
/// is printed twice.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleTriggerNearCommand` (:339)
pub(crate) fn gm_trigger_near(world: &mut MapState, player_guid: ObjectGuid, distance: f32) {
    let Some(((x, y, _z), bounding_radius)) = caller_origin(world, player_guid) else {
        return;
    };
    let map = world.sim.map_id;
    let dist2 = distance * distance;
    // Upstream's radius test is on the RAW squared delta, with no bounding-radius subtraction —
    // only the printed `(Dist %f)` suffix pays that.
    let near = |px: f32, py: f32| {
        let (dx, dy) = (px - x, py - y);
        dx.mul_add(dx, dy * dy) <= dist2
    };
    let volumes: Vec<AreaTriggerVolume> = world
        .sim
        .dbc
        .area_triggers_on_map(map)
        .filter(|volume| near(volume.x, volume.y))
        .collect();
    let mut lines = Vec::new();
    for volume in &volumes {
        lines.extend(trigger_lines(world, volume, (x, y), bounding_radius));
    }
    // Second sweep: the teleport DESTINATIONS that land on this map near the caller. Walked over
    // EVERY `AreaTrigger.dbc` row — the trigger's own map is irrelevant here, only where it sends
    // you — in row order, like upstream's `for (id = 0; id < GetNumRows(); ++id)`.
    let destinations: Vec<u32> = {
        use dbc::DbcTable;
        world
            .sim
            .dbc
            .area_triggers
            .rows()
            .iter()
            .map(|row| row.id.id)
            .filter(|id| {
                world
                    .sim
                    .areatrigger_teleports
                    .get(id)
                    .is_some_and(|teleport| {
                        teleport.target.map == map && near(teleport.target.x, teleport.target.y)
                    })
            })
            .collect()
    };
    for id in destinations {
        if let Some(teleport) = world.sim.areatrigger_teleports.get(&id) {
            lines.push(trigger_target_line(
                id,
                teleport,
                (x, y),
                bounding_radius,
                false,
            ));
        }
    }
    if lines.is_empty() {
        return gm_reply(world, player_guid, NO_TRIGGER_FOUND);
    }
    for line in lines {
        gm_reply(world, player_guid, line);
    }
}

/// Which spawn table `.list creature`/`.list object` is walking. Upstream keeps the two handlers as
/// near-identical copies; the only differences are the table names, the `spawn_group.Type` filter,
/// the client link key and the "not found" wording.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListCreatureCommand`/`HandleListObjectCommand`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpawnKind {
    /// `creature` / `creature_spawn_entry` / `spawn_group.Type = 0`.
    Creature,
    /// `gameobject` / `gameobject_spawn_entry` / `spawn_group.Type = 1`.
    Gameobject,
}

impl SpawnKind {
    /// `QueryTablesName[]` — the three sources, in the order upstream queries them. Each row's
    /// prefix names the one it came from verbatim.
    const fn source_tables(self) -> [&'static str; 3] {
        match self {
            Self::Creature => ["creature", "creature_spawn_entry", "spawn_group_entry"],
            Self::Gameobject => ["gameobject", "gameobject_spawn_entry", "spawn_group_entry"],
        }
    }
}

/// One spawn row as the content database returned it, plus the pool/event membership its
/// `PrepareStringNpcOrGoSpawnInformation` suffix reports.
#[derive(Debug, Clone)]
pub(crate) struct SpawnRow {
    /// The spawn's low guid.
    guid: u32,
    /// World position.
    x: f32,
    /// World position.
    y: f32,
    /// World position.
    z: f32,
    /// The map the spawn sits on.
    map: u32,
    /// Index into [`SpawnKind::source_tables`].
    origin: usize,
    /// The pool this spawn belongs to, if any (`PoolManager::IsPartOfAPool`).
    pool: Option<u32>,
    /// The game event its top pool — or the spawn itself — is bound to
    /// (`GameEventMgr::GetGameEventId`). Negative for a "removed while the event runs" row.
    event: Option<i32>,
}

/// Everything the map thread needs to finish a `.list creature`/`.list object`: the rows, the
/// template name to print beside each of them, and the argument shape the caller typed.
#[derive(Debug, Clone)]
pub(crate) struct SpawnListing {
    /// Which family was asked for.
    kind: SpawnKind,
    /// The template entry.
    entry: u32,
    /// `cInfo->Name` / `gInfo->name`.
    name: String,
    /// How far out to report.
    scope: commands::ListScope,
    /// Row cap.
    count: u32,
    /// The rows, in the order the three source queries returned them.
    rows: Vec<SpawnRow>,
}

/// `.list creature <id> …` / `.list object <id> …` — resolves the template and the three spawn
/// sources off the map loop, then hands the rows back for terrain classification.
///
/// Query cost against the live content database (2026-08-04): the primary table lookup is an index
/// scan (`creature_index_id` over 66,436 rows / `gameobject_idx_id` over 47,715); the two
/// spawn-entry joins are sequential scans of 8,073 / 5,103 rows and 2,137 `spawn_group_entry` rows;
/// the pool and game-event membership lookups are `= ANY` scans over 156 / 20,418 `pool_*` rows,
/// 2,985 `pool_pool` rows and 3,239 / 11,204 `game_event_*` rows. All of it runs off the map loop.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListCreatureCommand` (:2152) /
/// `HandleListObjectCommand` (:1922)
pub(crate) fn gm_list_spawns(
    world: &mut MapState,
    player_guid: ObjectGuid,
    kind: SpawnKind,
    entry: u32,
    scope: commands::ListScope,
    count: u32,
) {
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let template_sql = match kind {
            // The plugin-aware union view, so a plugin-registered spawn reads back with its name.
            SpawnKind::Creature => {
                "SELECT name FROM plugins.creature_template_all WHERE entry = $1"
            }
            SpawnKind::Gameobject => {
                "SELECT name FROM vanilla.gameobject_template WHERE entry = $1"
            }
        };
        let entry_i32 = i32::try_from(entry).unwrap_or(0);
        let name = sqlx::query_as::<_, (String,)>(template_sql)
            .bind(entry_i32)
            .fetch_optional(&pool)
            .await;
        let name = match name {
            Ok(Some((name,))) => name,
            Ok(None) => {
                // upstream: LANG_COMMAND_INVALIDCREATUREID / LANG_COMMAND_LISTOBJINVALIDID.
                let line = match kind {
                    SpawnKind::Creature => format!("Invalid creature id: {entry}"),
                    SpawnKind::Gameobject => format!("Invalid gameobject id: {entry}"),
                };
                let _ = tx.send(MapCommand::GmReply {
                    player: player_guid,
                    lines: vec![line],
                });
                return;
            }
            Err(err) => {
                tracing::error!(?err, entry, "GM spawn listing template query failed");
                return;
            }
        };
        let rows = match load_spawn_rows(&pool, kind, entry_i32).await {
            Ok(rows) => rows,
            Err(err) => {
                tracing::error!(?err, entry, "GM spawn listing query failed");
                return;
            }
        };
        let _ = tx.send(MapCommand::GmListSpawns {
            player: player_guid,
            listing: Box::new(SpawnListing {
                kind,
                entry,
                name,
                scope,
                count,
                rows,
            }),
        });
    });
}

/// The three spawn queries plus the pool/game-event membership of everything they returned.
///
/// upstream: the `creature`/`creature_spawn_entry`/`spawn_group_entry` trio in
/// `HandleListCreatureCommand` (:2316-2343) and `PoolManager::IsPartOfAPool` /
/// `GameEventMgr::GetGameEventId`
async fn load_spawn_rows(
    pool: &PgPool,
    kind: SpawnKind,
    entry: i32,
) -> Result<Vec<SpawnRow>, sqlx::Error> {
    // sqlx refuses an interpolated statement, so the two families carry their own literals.
    let (direct_sql, random_sql, grouped_sql, group_type) = match kind {
        SpawnKind::Creature => (
            "SELECT guid, position_x, position_y, position_z, map \
             FROM vanilla.creature WHERE id = $1",
            "SELECT a.guid, b.position_x, b.position_y, b.position_z, b.map \
             FROM vanilla.creature_spawn_entry a \
             JOIN vanilla.creature b ON a.guid = b.guid WHERE a.entry = $1",
            "SELECT d.guid, d.position_x, d.position_y, d.position_z, d.map \
             FROM vanilla.spawn_group_entry a \
             JOIN vanilla.spawn_group b ON a.id = b.id \
             JOIN vanilla.spawn_group_spawn c ON a.id = c.id \
             JOIN vanilla.creature d ON c.guid = d.guid \
             WHERE a.entry = $1 AND b.type = $2",
            0_i16,
        ),
        SpawnKind::Gameobject => (
            "SELECT guid, position_x, position_y, position_z, map \
             FROM vanilla.gameobject WHERE id = $1",
            "SELECT a.guid, b.position_x, b.position_y, b.position_z, b.map \
             FROM vanilla.gameobject_spawn_entry a \
             JOIN vanilla.gameobject b ON a.guid = b.guid WHERE a.entry = $1",
            "SELECT d.guid, d.position_x, d.position_y, d.position_z, d.map \
             FROM vanilla.spawn_group_entry a \
             JOIN vanilla.spawn_group b ON a.id = b.id \
             JOIN vanilla.spawn_group_spawn c ON a.id = c.id \
             JOIN vanilla.gameobject d ON c.guid = d.guid \
             WHERE a.entry = $1 AND b.type = $2",
            1_i16,
        ),
    };
    // Source 0: the spawn table's own `id` column.
    let direct = sqlx::query_as::<_, (i64, f32, f32, f32, i16)>(direct_sql)
        .bind(entry)
        .fetch_all(pool)
        .await?;
    // Source 1: the random-entry table, joined back to the spawn for its position.
    let random = sqlx::query_as::<_, (i64, f32, f32, f32, i16)>(random_sql)
        .bind(entry)
        .fetch_all(pool)
        .await?;
    // Source 2: the spawn-group members whose group lists this entry.
    let grouped = sqlx::query_as::<_, (i64, f32, f32, f32, i16)>(grouped_sql)
        .bind(entry)
        .bind(group_type)
        .fetch_all(pool)
        .await?;
    let mut rows: Vec<SpawnRow> = Vec::new();
    for (origin, source) in [direct, random, grouped].into_iter().enumerate() {
        for (guid, x, y, z, map) in source {
            rows.push(SpawnRow {
                guid: u32::try_from(guid).unwrap_or(0),
                x,
                y,
                z,
                map: u32::try_from(map).unwrap_or(0),
                origin,
                pool: None,
                event: None,
            });
        }
    }
    annotate_pool_and_event(pool, kind, &mut rows).await?;
    Ok(rows)
}

/// Fills each row's pool/game-event membership — the two halves of
/// `PrepareStringNpcOrGoSpawnInformation`. A pooled spawn reports its DIRECT pool id, but the event
/// is looked up against the TOP of its mother chain, which is where the pool↔event binding lives.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::PrepareStringNpcOrGoSpawnInformation`
/// (:3564)
async fn annotate_pool_and_event(
    pool: &PgPool,
    kind: SpawnKind,
    rows: &mut [SpawnRow],
) -> Result<(), sqlx::Error> {
    if rows.is_empty() {
        return Ok(());
    }
    let (pool_sql, event_sql, pooled_event_sql) = match kind {
        SpawnKind::Creature => (
            "SELECT guid, pool_entry FROM vanilla.pool_creature WHERE guid = ANY($1)",
            "SELECT guid, event FROM vanilla.game_event_creature WHERE guid = ANY($1)",
            "SELECT p.pool_entry, e.event FROM vanilla.pool_creature p \
             JOIN vanilla.game_event_creature e ON e.guid = p.guid",
        ),
        SpawnKind::Gameobject => (
            "SELECT guid, pool_entry FROM vanilla.pool_gameobject WHERE guid = ANY($1)",
            "SELECT guid, event FROM vanilla.game_event_gameobject WHERE guid = ANY($1)",
            "SELECT p.pool_entry, e.event FROM vanilla.pool_gameobject p \
             JOIN vanilla.game_event_gameobject e ON e.guid = p.guid",
        ),
    };
    let guids: Vec<i64> = rows.iter().map(|row| i64::from(row.guid)).collect();
    let pools = sqlx::query_as::<_, (i64, i32)>(pool_sql)
        .bind(&guids)
        .fetch_all(pool)
        .await?;
    let own_events = sqlx::query_as::<_, (i64, i16)>(event_sql)
        .bind(&guids)
        .fetch_all(pool)
        .await?;
    // The mother-pool chain (`pool_pool`), walked to the top for every pool a row landed in.
    let mothers: HashMap<i32, i32> =
        sqlx::query_as::<_, (i32, i32)>("SELECT pool_id, mother_pool FROM vanilla.pool_pool")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    // A pool's event is bound through its members' `game_event_*` rows: a pooled spawn tagged for an
    // event binds its TOP pool, exactly as `PoolStore::bind_events` derives it at load. This schema
    // carries no `game_event_pool` table, so that derivation is the only source there is.
    let pooled_events = sqlx::query_as::<_, (i32, i16)>(pooled_event_sql)
        .fetch_all(pool)
        .await?;
    let top_of = |mut id: i32| {
        // The mother chain is data, so a cycle in it must not hang the query task.
        for _ in 0..=mothers.len() {
            match mothers.get(&id) {
                Some(&mother) => id = mother,
                None => break,
            }
        }
        id
    };
    let mut event_of_top: HashMap<i32, i16> = HashMap::new();
    for (member_pool, event) in pooled_events {
        event_of_top.entry(top_of(member_pool)).or_insert(event);
    }
    let pool_of: HashMap<i64, i32> = pools.into_iter().collect();
    let own_event_of: HashMap<i64, i16> = own_events.into_iter().collect();
    for row in rows {
        let guid = i64::from(row.guid);
        if let Some(&member_pool) = pool_of.get(&guid) {
            row.pool = u32::try_from(member_pool).ok();
            row.event = event_of_top
                .get(&top_of(member_pool))
                .map(|&event| i32::from(event));
        } else if let Some(&event) = own_event_of.get(&guid) {
            row.event = Some(i32::from(event));
        }
    }
    Ok(())
}

/// Finishes a `.list creature`/`.list object`: classifies every row against this map's terrain,
/// sorts by squared distance, prints up to `count` of them and then the four totals.
///
/// The zone/area classification is computed ONLY for rows on the caller's own map. Upstream runs it
/// for every row, but against the caller's own `TerrainInfo` — so an off-map coordinate is
/// classified against the wrong terrain and the result is then discarded by the very next
/// `if (player->GetMapId() == data.mapid)`. Skipping it is observationally identical and is what
/// keeps a world-scope listing from paging in a terrain tile per off-map spawn.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListCreatureCommand`'s `AddPlayerData`
/// lambda and result loop (:2249-2372)
pub(crate) fn gm_list_spawns_reply(
    world: &mut MapState,
    player_guid: ObjectGuid,
    listing: &SpawnListing,
) {
    let Some(here) = world.sim.map.get(player_guid).map(Entity::position) else {
        return;
    };
    let map = world.sim.map_id;
    let player_area = world.area_at(here.x, here.y, here.z).unwrap_or(0);
    let player_zone = world.sim.dbc.area_zone(player_area);
    let (mut world_counter, mut zone_counter, mut area_counter, mut map_counter) = (0_u32, 0, 0, 0);
    let mut selected: Vec<(f32, &SpawnRow)> = Vec::new();
    for row in &listing.rows {
        let (dx, dy, dz) = (row.x - here.x, row.y - here.y, row.z - here.z);
        let distance = dz.mul_add(dz, dx.mul_add(dx, dy * dy));
        let mut keep = listing.scope == commands::ListScope::World;
        if row.map == map {
            // Resident-nav probe: this loop visits every spawn row on the map, and the
            // loading form would enqueue a navmesh tile for each unloaded ADT they scatter
            // across — a whole continent's worth, to decorate a chat readout.
            let area = crate::world::area_at_resident_nav(
                world.nav.as_ref(),
                &mut world.sim.height,
                &world.sim.dbc,
                world.sim.map_id,
                row.x,
                row.y,
                row.z,
            )
            .unwrap_or(0);
            let zone = world.sim.dbc.area_zone(area);
            if zone == player_zone {
                zone_counter += 1;
                keep |= listing.scope == commands::ListScope::Zone;
            }
            if area == player_area {
                area_counter += 1;
                keep |= listing.scope == commands::ListScope::Area;
            }
            map_counter += 1;
            keep |= listing.scope == commands::ListScope::Map;
        }
        if keep {
            selected.push((distance, row));
        }
        world_counter += 1;
    }
    if selected.is_empty() {
        return gm_reply(
            world,
            player_guid,
            match listing.kind {
                SpawnKind::Creature => "Creature not found!",
                SpawnKind::Gameobject => "Object not found!",
            },
        );
    }
    // `std::set<TempCreatureData>` ordered by `dist` alone: rows at an identical distance collapse
    // into one entry there. A stable sort keeps them all, which is the one place this differs.
    selected.sort_by(|(left, _), (right, _)| left.total_cmp(right));
    let tables = listing.kind.source_tables();
    let mut lines: Vec<String> = Vec::new();
    for (_, row) in selected.iter().take(listing.count as usize) {
        let table = tables.get(row.origin).copied().unwrap_or_default();
        // upstream: LANG_NPC_GO_INFO_POOL_EVENT_STRING / _POOL_STRING / _EVENT_STRING.
        let spawn_info = match (row.pool, row.event) {
            (Some(pool), Some(event)) => format!(" (Pool {pool} Event {event})"),
            (Some(pool), None) => format!(" (Pool {pool})"),
            (None, Some(event)) => format!(" (Event {event})"),
            (None, None) => String::new(),
        };
        // upstream: LANG_CREATURE_LIST_CHAT / LANG_GO_LIST_CHAT.
        let link = match listing.kind {
            SpawnKind::Creature => "creature",
            SpawnKind::Gameobject => "gameobject",
        };
        lines.push(format!(
            "{guid} - From `{table}`{spawn_info} - |cffffffff|H{link}:{guid}|h[{name} X:{x:.6} Y:{y:.6} Z:{z:.6} MapId:{map}]|h|r ",
            guid = row.guid,
            name = listing.name,
            x = row.x,
            y = row.y,
            z = row.z,
            map = row.map,
        ));
    }
    let noun = match listing.kind {
        SpawnKind::Creature => "creature",
        SpawnKind::Gameobject => "object",
    };
    lines.push(format!(
        "{world_counter} {noun}[{}] found in the world!",
        listing.entry
    ));
    lines.push(format!("Total in your map : {map_counter}"));
    lines.push(format!("Total in your zone : {zone_counter}"));
    lines.push(format!("Total in your area : {area_counter}"));
    for line in lines {
        gm_reply(world, player_guid, line);
    }
}

/// `.list <leaf>` — routes to the six `listCommandTable` handlers.
///
/// upstream: classic/src/game/Chat/Chat.cpp `listCommandTable` (:394-403)
pub(crate) fn gm_list(world: &mut MapState, player_guid: ObjectGuid, leaf: &commands::ListCommand) {
    use commands::ListCommand;
    match *leaf {
        ListCommand::Creature { id, scope, count } => {
            gm_list_spawns(world, player_guid, SpawnKind::Creature, id, scope, count);
        }
        ListCommand::Object { id, scope, count } => {
            gm_list_spawns(world, player_guid, SpawnKind::Gameobject, id, scope, count);
        }
        ListCommand::Item { id, count } => gm_list_item(world, player_guid, id, count),
        ListCommand::AreaTriggers => gm_list_areatriggers(world, player_guid),
        ListCommand::Auras { aura_type } => gm_list_auras(world, player_guid, aura_type),
        ListCommand::Talents => gm_list_talents(world, player_guid),
    }
}

/// `.list areatriggers` — every area trigger in the caller's AREA when they stand on a continent,
/// or on their whole MAP anywhere else.
///
/// The per-trigger area classification is a terrain read, so this pages in one `.map` tile per
/// distinct trigger location on the caller's continent — at most 133 of them (map 0), 202 KiB each.
/// That is upstream's cost too (`TerrainInfo::GetAreaId` loads the grid map it lands on).
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListAreaTriggerCommand` (:4206)
pub(crate) fn gm_list_areatriggers(world: &mut MapState, player_guid: ObjectGuid) {
    let Some(((x, y, z), bounding_radius)) = caller_origin(world, player_guid) else {
        return;
    };
    let map = world.sim.map_id;
    // `MapEntry::IsContinent()` is `MapID == 0 || MapID == 1` — nothing else, not even the
    // instance-type column.
    let continent = map == 0 || map == 1;
    let volumes: Vec<AreaTriggerVolume> = world.sim.dbc.area_triggers_on_map(map).collect();
    // upstream: `areaEntry->area_name[GetSessionDbcLocale()]` / `mapEntry->name[GetSessionDbcLocale()]`
    // — both headers are read in the *calling GM's* DBC locale, not the realm default.
    let locale = caller_dbc_locale(world, player_guid);
    let (header, kept) = if continent {
        let player_area = world.area_at(x, y, z).unwrap_or(0);
        let area_name = area_display_name(&world.sim.dbc, player_area, locale)
            .unwrap_or("<unknown>")
            .to_owned();
        let mut kept = Vec::new();
        for volume in volumes {
            // As above: the trigger volumes are spread over the whole map.
            let volume_area = crate::world::area_at_resident_nav(
                world.nav.as_ref(),
                &mut world.sim.height,
                &world.sim.dbc,
                world.sim.map_id,
                volume.x,
                volume.y,
                volume.z,
            );
            if volume_area == Some(player_area) {
                kept.push(volume);
            }
        }
        // upstream: LANG_AREATRIGGER_LIST.
        (
            format!("Showing all areatriggers in area {area_name}:"),
            kept,
        )
    } else {
        let map_name = map_display_name(&world.sim.dbc, map, locale)
            .unwrap_or_default()
            .to_owned();
        (
            format!("Showing all areatriggers in map {map_name}:"),
            volumes,
        )
    };
    gm_reply(world, player_guid, header);
    if kept.is_empty() {
        return gm_reply(world, player_guid, NO_TRIGGER_FOUND);
    }
    let mut lines = Vec::new();
    for volume in &kept {
        lines.extend(trigger_lines(world, volume, (x, y), bounding_radius));
    }
    for line in lines {
        gm_reply(world, player_guid, line);
    }
}

/// `.list item <id> [count]` — who holds an item entry: in bags/bank/equipped, in the mail, and on
/// the auction house, with the three totals.
///
/// Query cost against the live character database (2026-08-04): `item_instance.entry` carries no
/// index, so each of the three counts and each of the three listings is a parallel sequential scan
/// of its 266,716 rows — measured at ~10 ms per query, six of them, all off the map loop.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListItemCommand` (:1751)
pub(crate) fn gm_list_item(world: &mut MapState, player_guid: ObjectGuid, item: u32, count: u32) {
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        match list_item_lines(&pool, item, count).await {
            Ok(lines) => {
                let _ = tx.send(MapCommand::GmReply {
                    player: player_guid,
                    lines,
                });
            }
            Err(err) => tracing::error!(?err, item, "GM item ownership listing failed"),
        }
    });
}

/// The six queries behind [`gm_list_item`], in upstream's order: count then listing, per source,
/// with the row budget shrinking as each source consumes it.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListItemCommand` (:1751)
#[expect(
    clippy::too_many_lines,
    reason = "one block per loot source, in upstream's order; splitting them would hide the shrinking row budget they hand to each other"
)]
async fn list_item_lines(
    pool: &PgPool,
    item: u32,
    mut count: u32,
) -> Result<Vec<String>, sqlx::Error> {
    let entry = i32::try_from(item).unwrap_or(0);
    // The item template gates the whole command — upstream refuses an unknown entry outright.
    if sqlx::query_as::<_, (i32,)>("SELECT entry FROM vanilla.item_template WHERE entry = $1")
        .bind(entry)
        .fetch_optional(pool)
        .await?
        .is_none()
    {
        // upstream: LANG_COMMAND_ITEMIDINVALID.
        return Ok(vec![format!("Invalid item id: {item}")]);
    }
    let mut lines: Vec<String> = Vec::new();
    // --- inventory ---
    // This schema keeps the item's entry on `item_instance`, not on `character_inventory` (upstream
    // duplicates it into `character_inventory.item_template`), so every count and listing joins.
    let (inv_count,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM vanilla.character_inventory ci \
         JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid WHERE ii.entry = $1",
    )
    .bind(entry)
    .fetch_one(pool)
    .await?;
    let inventory = sqlx::query_as::<_, (i32, i16, i16, i32, i32, String)>(
        "SELECT ci.item_guid, ci.bag, ci.slot, ci.owner_guid, c.account_id, c.name \
         FROM vanilla.character_inventory ci \
         JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid \
         JOIN vanilla.\"character\" c ON c.guid = ci.owner_guid \
         WHERE ii.entry = $1 LIMIT $2",
    )
    .bind(entry)
    .bind(i64::from(count))
    .fetch_all(pool)
    .await?;
    for (item_guid, bag, slot, owner_guid, account, owner_name) in &inventory {
        // upstream: LANG_ITEMLIST_SLOT.
        lines.push(format!(
            "{item_guid} - owner: {owner_name} (guid: {owner_guid} account: {account} ) {}",
            inventory_position(*bag, *slot)
        ));
    }
    count = count.saturating_sub(u32::try_from(inventory.len()).unwrap_or(0));
    // --- mail ---
    // Upstream's `mail_items` is a side table; this schema hangs the single attachment off the
    // `mail` row itself, so `mail.item_entry` is both the count key and the listing key.
    let (mail_count,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM vanilla.mail WHERE item_entry = $1")
            .bind(entry)
            .fetch_one(pool)
            .await?;
    if count > 0 {
        let mails = sqlx::query_as::<_, (i32, i64, i64, i32, String, i32, String)>(
            "SELECT m.item_guid, m.sender_guid, m.receiver_guid, s.account_id, s.name, \
                    r.account_id, r.name \
             FROM vanilla.mail m \
             JOIN vanilla.\"character\" s ON s.guid = m.sender_guid \
             JOIN vanilla.\"character\" r ON r.guid = m.receiver_guid \
             WHERE m.item_entry = $1 LIMIT $2",
        )
        .bind(entry)
        .bind(i64::from(count))
        .fetch_all(pool)
        .await?;
        for (
            item_guid,
            sender,
            receiver,
            sender_account,
            sender_name,
            receiver_account,
            receiver_name,
        ) in &mails
        {
            // upstream: LANG_ITEMLIST_MAIL.
            lines.push(format!(
                "{item_guid} - sender: {sender_name} (guid: {sender} account: {sender_account} ) \
                 receiver: {receiver_name} (guid: {receiver} account: {receiver_account} ) [in mail]"
            ));
        }
        count = count.saturating_sub(u32::try_from(mails.len()).unwrap_or(0));
    }
    // --- auction ---
    let (auction_count,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM vanilla.auction WHERE item_entry = $1")
            .bind(entry)
            .fetch_one(pool)
            .await?;
    if count > 0 {
        let auctions = sqlx::query_as::<_, (i64, i64, i32, String)>(
            "SELECT a.item_guid, a.owner_guid, c.account_id, c.name \
             FROM vanilla.auction a JOIN vanilla.\"character\" c ON c.guid = a.owner_guid \
             WHERE a.item_entry = $1 LIMIT $2",
        )
        .bind(entry)
        .bind(i64::from(count))
        .fetch_all(pool)
        .await?;
        for (item_guid, owner, account, owner_name) in &auctions {
            // upstream: LANG_ITEMLIST_AUCTION.
            lines.push(format!(
                "{item_guid} - owner: {owner_name} (guid: {owner} account: {account} ) [in auction]"
            ));
        }
    }
    let total = inv_count + mail_count + auction_count;
    if total == 0 {
        // upstream: LANG_COMMAND_NOITEMFOUND.
        return Ok(vec!["No items found!".to_owned()]);
    }
    lines.push(list_item_summary(
        item,
        total,
        inv_count,
        mail_count,
        auction_count,
    ));
    Ok(lines)
}

/// `.list item`'s closing summary line.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListItemCommand` (:1917) →
/// `LANG_COMMAND_LISTITEMMESSAGE`. The string carries six `%u` but upstream passes five arguments,
/// so its guild count reads past the argument list. Classic has no guild bank, so this port prints
/// `guild 0` — `UPSTREAM_BUGS.md` (`.list item` prints an unpassed guild count).
fn list_item_summary(item: u32, total: i64, inventory: i64, mail: i64, auction: i64) -> String {
    format!(
        "Found items {item}: {total} ( inventory {inventory} mail {mail} auction {auction} guild 0)"
    )
}

/// `[equipped]` / `[in inventory]` / `[in bank]` for a stored `(bag, slot)` pair.
///
/// **Upstream's own query cannot produce these labels for the built-in container.** Its
/// `character_inventory.bag` holds the CONTAINER'S ITEM GUID, and the listing self-joins it to a
/// bag slot (`cibag.slot AS bag`), which resolves to 0 — not `INVENTORY_SLOT_BAG_0` (255) — for
/// anything carried directly, so `IsEquipmentPos`/`IsInventoryPos`/`IsBankPos` all answer false and
/// equipped/backpack/bank items print no position at all. This port stores the bag SLOT in that
/// column, which is exactly the value the three predicates expect, so the labels come out right.
/// Deliberately NOT bug-compatible: reproducing it would mean mapping 255 back to 0 on purpose.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::IsEquipmentPos`/`IsInventoryPos`/
/// `IsBankPos` (:8431-8462)
fn inventory_position(bag: i16, slot: i16) -> &'static str {
    let builtin = bag == i16::from(crate::inventory::BUILTIN_BAG);
    let equipped_bag = (i16::from(crate::inventory::FIRST_BAG_SLOT)
        ..=i16::from(crate::inventory::LAST_BAG_SLOT))
        .contains(&bag);
    let bank_bag = (i16::from(crate::inventory::BANK_BAG_START)
        ..i16::from(crate::inventory::BANK_BAG_END))
        .contains(&bag);
    if builtin
        && (slot <= i16::from(crate::inventory::LAST_EQUIPMENT_SLOT)
            || (i16::from(crate::inventory::FIRST_BAG_SLOT)
                ..=i16::from(crate::inventory::LAST_BAG_SLOT))
                .contains(&slot))
    {
        return "[equipped]";
    }
    if builtin
        && ((i16::from(crate::inventory::BACKPACK_START)
            ..i16::from(crate::inventory::BACKPACK_END))
            .contains(&slot)
            || (i16::from(crate::inventory::KEYRING_START)
                ..i16::from(crate::inventory::KEYRING_END))
                .contains(&slot))
        || equipped_bag
    {
        return "[in inventory]";
    }
    if builtin
        && ((i16::from(crate::inventory::BANK_ITEM_START)
            ..i16::from(crate::inventory::BANK_ITEM_END))
            .contains(&slot)
            || (i16::from(crate::inventory::BANK_BAG_START)
                ..i16::from(crate::inventory::BANK_BAG_END))
                .contains(&slot))
        || bank_bag
    {
        return "[in bank]";
    }
    ""
}

/// One reply line whose spell NAME is the only part that is not on the map — spliced in off-loop
/// from `spell_template`. This port keeps no spell names in memory (`SpellTemplate` has no name
/// field), so the aura/talent readouts assemble everything else here and resolve the names in one
/// `id = ANY(...)` query.
struct SpellNamedLine {
    /// Everything before the name.
    prefix: String,
    /// The spell whose name goes in the middle.
    spell: u32,
    /// Everything after the name.
    suffix: String,
}

/// Resolves every line's spell name in ONE query and sends the finished block back to the map.
/// A spell with no `spell_template` row keeps an empty name, which is what upstream's
/// `SpellName[loc]` on a missing row would print.
fn reply_with_spell_names(
    world: &mut MapState,
    player_guid: ObjectGuid,
    header: String,
    lines: Vec<SpellNamedLine>,
    footer: Option<String>,
) {
    if lines.is_empty() {
        gm_reply(world, player_guid, header);
        if let Some(footer) = footer {
            gm_reply(world, player_guid, footer);
        }
        return;
    }
    let ids: Vec<i64> = lines.iter().map(|line| i64::from(line.spell)).collect();
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let names = sqlx::query_as::<_, (i64, String)>(
            "SELECT id, spellname FROM vanilla.spell_template WHERE id = ANY($1)",
        )
        .bind(&ids)
        .fetch_all(&pool)
        .await;
        let names: HashMap<i64, String> = match names {
            Ok(rows) => rows.into_iter().collect(),
            Err(err) => {
                tracing::error!(?err, "GM spell-name resolution failed");
                return;
            }
        };
        let mut out = vec![header];
        for line in lines {
            let name = names.get(&i64::from(line.spell)).map_or("", String::as_str);
            out.push(format!("{}{name}{}", line.prefix, line.suffix));
        }
        out.extend(footer);
        let _ = tx.send(MapCommand::GmReply {
            player: player_guid,
            lines: out,
        });
    });
}

/// One aura EFFECT of one holder, as `.list auras` prints it. Upstream has an `Aura*` object per
/// effect index; this port folds a holder's effects into modifier/periodic lists, so the index and
/// aura type are recovered from `EffectApplyAuraName[0..3]`.
///
/// upstream: classic/src/game/Spells/SpellAuras.h `Aura` (the fields `HandleListAurasCommand` reads)
#[derive(Debug, Clone, Copy)]
struct AuraEffect {
    /// The holder's spell.
    spell: u32,
    /// `Aura::GetEffIndex()`.
    index: usize,
    /// `Modifier::m_auraname`.
    kind: u32,
    /// `Aura::GetAuraDuration()` in ms; `-1` for a permanent holder.
    duration: i32,
    /// `Aura::GetAuraMaxDuration()` in ms; `-1` for a permanent holder.
    max_duration: i32,
    /// `SpellAuraHolder::IsPassive()`.
    passive: bool,
    /// `GetTalentSpellCost(id) > 0`.
    talent: bool,
    /// `SpellAuraHolder::GetCasterGuid()`.
    caster: ObjectGuid,
    /// `SpellAuraHolder::GetStackAmount()`.
    stacks: u32,
}

/// Every aura effect on `unit`, in holder application order then effect index — upstream's
/// `GetSpellAuraHolderMap()` walk with `GetAuraByEffectIndex(0..MAX_EFFECT_INDEX)` inside it.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListAurasCommand` (:4288-4303)
fn aura_effects(world: &MapState, unit: ObjectGuid) -> Vec<AuraEffect> {
    let now = std::time::Instant::now();
    world
        .sim
        .aura
        .book
        .of(unit)
        .iter()
        .filter_map(|aura| {
            let spell = world.sim.spell_store.get(aura.spell)?;
            let passive = crate::spells::is_passive(spell);
            let talent = world.sim.dbc.talent_rank_position(aura.spell).is_some();
            // `GetAuraDuration()` is -1 for a permanent holder; `GetAuraMaxDuration()` is the span
            // it was created with, which is exactly `expires_at - applied_at` here.
            let (duration, max_duration) = match aura.expires_at {
                None => (-1, -1),
                Some(expires) => (
                    i32::try_from(expires.saturating_duration_since(now).as_millis()).unwrap_or(0),
                    i32::try_from(
                        expires
                            .saturating_duration_since(aura.applied_at)
                            .as_millis(),
                    )
                    .unwrap_or(0),
                ),
            };
            Some(
                spell
                    .apply_aura
                    .iter()
                    .enumerate()
                    .filter(|&(_, &kind)| kind != 0)
                    .map(|(index, &kind)| AuraEffect {
                        spell: aura.spell,
                        index,
                        kind,
                        duration,
                        max_duration,
                        passive,
                        talent,
                        caster: aura.caster,
                        stacks: aura.stacks,
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect()
}

/// `.list auras [type]` — the selected unit's auras. With no argument it prints every holder's
/// effects and then the per-type index; with one it prints only that type's list.
///
/// The effect INDEX upstream reads off each `Aura*` is recovered from the spell template: this port
/// keeps one holder per spell with its effects folded into modifier/periodic lists, and those lists
/// are built by walking `EffectApplyAuraName[0..3]` in order, so the non-zero slots of that array
/// ARE the effect indices the holder carries.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListAurasCommand` (:4263)
pub(crate) fn gm_list_auras(world: &mut MapState, player_guid: ObjectGuid, aura_type: u32) {
    let Some(unit) = gm_state::gm_unit_target(world, player_guid) else {
        return gm_reply(world, player_guid, gm_state::SELECT_CHAR_OR_CREATURE);
    };
    if aura_type >= crate::auras::TOTAL_AURAS {
        return gm_reply(
            world,
            player_guid,
            format!(
                "Need to use aura name id below {}.",
                crate::auras::TOTAL_AURAS
            ),
        );
    }
    let Some((header, lines)) = aura_list_block(world, unit, aura_type) else {
        // Nothing of the asked-for type: upstream prints nothing at all rather than a notice.
        return;
    };
    reply_with_spell_names(world, player_guid, header, lines, None);
}

/// The `.list auras` block: the header line and every line under it, with only the spell NAMES
/// still to be spliced in. `None` when the unit carries nothing of the asked-for type — upstream
/// prints nothing at all in that case, not a "no auras" notice.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListAurasCommand` (:4283-4352)
fn aura_list_block(
    world: &MapState,
    unit: ObjectGuid,
    aura_type: u32,
) -> Option<(String, Vec<SpellNamedLine>)> {
    let effects = aura_effects(world, unit);
    let mut lines: Vec<SpellNamedLine> = Vec::new();
    let mut header = String::new();
    if aura_type == 0 {
        // upstream: LANG_COMMAND_TARGET_LISTAURAS — the HOLDER count, not the effect count.
        header = format!(
            "Target unit has {} auras:",
            world.sim.aura.book.of(unit).len()
        );
        for effect in &effects {
            let (spell, index, kind) = (effect.spell, effect.index, effect.kind);
            let (duration, max_duration) = (effect.duration, effect.max_duration);
            let (passive, talent) = (effect.passive, effect.talent);
            let (caster, stacks) = (effect.caster, effect.stacks);
            // upstream: LANG_COMMAND_TARGET_AURADETAIL.
            lines.push(SpellNamedLine {
                prefix: format!(
                    "id: {spell} eff: {index} type: {kind} duration: {duration} maxduration: {max_duration} name: |cffffffff|Hspell:{spell}|h["
                ),
                spell,
                suffix: format!(
                    "]|h|r{}{} caster: {caster} stacks: {stacks}",
                    if passive { " [passive]" } else { "" },
                    if talent { " [talent]" } else { "" },
                ),
            });
        }
    }
    // The by-type index: one block per aura type that has any effects, or just the asked-for one.
    let range = if aura_type == 0 {
        0..crate::auras::TOTAL_AURAS
    } else {
        aura_type..aura_type + 1
    };
    for kind in range {
        let of_type: Vec<AuraEffect> = effects
            .iter()
            .filter(|effect| effect.kind == kind)
            .copied()
            .collect();
        if of_type.is_empty() {
            continue;
        }
        // upstream: LANG_COMMAND_TARGET_LISTAURATYPE — printed as its own line, so it becomes the
        // header of a block when this is the only thing asked for.
        let block_header = format!("Target unit has {} auras of type {kind}:", of_type.len());
        if header.is_empty() {
            header = block_header;
        } else {
            lines.push(SpellNamedLine {
                prefix: block_header,
                spell: 0,
                suffix: String::new(),
            });
        }
        for effect in of_type {
            let (spell, index) = (effect.spell, effect.index);
            let (passive, talent, caster) = (effect.passive, effect.talent, effect.caster);
            // upstream: LANG_COMMAND_TARGET_AURASIMPLE.
            lines.push(SpellNamedLine {
                prefix: format!("id: {spell} eff: {index} name: |cffffffff|Hspell:{spell}|h["),
                spell,
                suffix: format!(
                    "]|h|r{}{} caster: {caster}",
                    if passive { " [passive]" } else { "" },
                    if talent { " [talent]" } else { "" },
                ),
            });
        }
    }
    if header.is_empty() {
        return None;
    }
    Some((header, lines))
}

/// `.list talents` — the selected player's known talent-rank spells and the points they cost.
///
/// Walked in ascending spell id, because upstream iterates `GetSpellMap()` — a `std::map` — and the
/// printed order is observable.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListTalentsCommand` (:4357)
pub(crate) fn gm_list_talents(world: &mut MapState, player_guid: ObjectGuid) {
    let Some(target) =
        gm_state::gm_player_target_or_reply(world, player_guid, gm_state::NO_CHAR_SELECTED)
    else {
        return;
    };
    let (lines, count, cost) = talent_list_block(world, target);
    reply_with_spell_names(
        world,
        player_guid,
        // upstream: LANG_LIST_TALENTS_TITLE.
        "List known talents:".to_owned(),
        lines,
        // upstream: LANG_LIST_TALENTS_COUNT.
        Some(format!(
            "   (Found talents: {count} used talent points: {cost})"
        )),
    );
}

/// The `.list talents` body: one line per known talent-rank spell, plus the found/spent totals.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleListTalentsCommand` (:4366-4386) +
/// `ChatHandler::ShowSpellListHelper` (:2586)
fn talent_list_block(world: &MapState, target: ObjectGuid) -> (Vec<SpellNamedLine>, u32, u32) {
    let Some(Entity::Player(player)) = world.sim.map.get(target) else {
        return (Vec::new(), 0, 0);
    };
    let mut known: Vec<u32> = player.spells.clone();
    known.sort_unstable();
    known.dedup();
    let mut lines: Vec<SpellNamedLine> = Vec::new();
    let mut count = 0_u32;
    let mut cost = 0_u32;
    for spell_id in known {
        let Some((_, rank_cost)) = world.sim.dbc.talent_rank_position(spell_id) else {
            continue;
        };
        if rank_cost == 0 {
            continue;
        }
        let Some(spell) = world.sim.spell_store.get(spell_id) else {
            continue;
        };
        // `ShowSpellListHelper`: the rank shown for a talent is its POINT COST, not its chain rank.
        let learn = spell.effect.first() == Some(&SPELL_EFFECT_LEARN_SPELL);
        let passive = crate::spells::is_passive(spell);
        let active = world
            .sim
            .aura
            .book
            .of(target)
            .iter()
            .any(|aura| aura.spell == spell_id);
        lines.push(SpellNamedLine {
            prefix: format!("{spell_id} - |cffffffff|Hspell:{spell_id}|h["),
            spell: spell_id,
            // upstream: LANG_SPELL_RANK / LANG_TALENT / LANG_PASSIVE / LANG_LEARN / LANG_KNOWN /
            // LANG_ACTIVE, in that order. `known` is unconditional here — the spell came out of the
            // target's own book.
            suffix: format!(
                ", rank {rank_cost} enUS]|h|r [talent]{}{} [known]{}",
                if passive { " [passive]" } else { "" },
                if learn { " [learn]" } else { "" },
                if active { " [active]" } else { "" },
            ),
        });
        count += 1;
        cost += rank_cost;
    }
    (lines, count, cost)
}

// ---------------------------------------------------------------------------
// The `.instance` sub-table's printing half.
// ---------------------------------------------------------------------------

/// A remaining-seconds count in upstream's SHORT form: `1d5h3m2s`, units concatenated with no
/// separator, each printed only when non-zero — except seconds, which are also printed when
/// everything else is zero, so `0` renders `0s` rather than nothing.
///
/// This is `secsToTimeString(secs, /*shortText =*/ true)`, which is NOT what
/// [`crate::shutdown::secs_to_time_string`] produces: that one is the LONG form
/// (`1 Hour(s) 5 Minute(s)`) the shutdown notices use, and it floors a non-positive input at
/// `0 Second(s)`. A bind whose reset has already passed is printed by upstream with C's
/// truncate-toward-zero division, i.e. as a negative countdown (`-1m-30s`), and Rust's `/` and `%`
/// truncate the same way — so this reproduces it rather than clamping.
///
/// upstream: classic/src/shared/Util/Util.cpp `secsToTimeString` (:211)
pub(crate) fn secs_to_time_string_short(total: i64) -> String {
    use std::fmt::Write as _;

    let secs = total % 60;
    let minutes = total % 3_600 / 60;
    let hours = total % 86_400 / 3_600;
    let days = total / 86_400;
    let mut out = String::new();
    if days != 0 {
        let _ = write!(out, "{days}d");
    }
    if hours != 0 {
        let _ = write!(out, "{hours}h");
    }
    if minutes != 0 {
        let _ = write!(out, "{minutes}m");
    }
    if secs != 0 || (days == 0 && hours == 0 && minutes == 0) {
        let _ = write!(out, "{secs}s");
    }
    out
}

/// `.worldstate variables` — every world-state variable this map holds, two lines each: its id and
/// value, then its `worldstate_name` row (blank when it has none).
///
/// Three details are upstream's and easy to get wrong. The variables come out in ascending id
/// order because `m_variables` is a `std::map`. There is **no space after `Name:`** — the
/// concatenation is `"\n" + "Name:" + name`. And an empty store prints NOTHING: the handler passes
/// the empty string to `PSendSysMessage`, whose `SendSysMessage` `strtok`s it into zero lines and
/// therefore sends no packet at all.
///
/// The name lookup lives in the world registry (`worldstate_name` is loaded once at startup), so
/// the formatting runs off the map loop and comes back as one [`MapCommand::GmReply`].
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleVariablePrint` (:6967) →
/// classic/src/game/World/WorldStateVariableManager.cpp
/// `WorldStateVariableManager::GetVariableList` (:123)
pub(crate) fn gm_worldstate_variables(world: &mut MapState, player_guid: ObjectGuid) {
    let entries: Vec<(i32, i32)> = world.sim.variables.iter().collect();
    if entries.is_empty() {
        return;
    }
    let registry = world.sim.script_services.world.clone();
    let tx = world.sim.self_tx.clone();
    tokio::spawn(async move {
        let mut lines = Vec::with_capacity(entries.len() * 2);
        for (id, value) in entries {
            lines.push(format!("Id: {id} Val: {value}"));
            let name = registry.worldstate_name(id).await.unwrap_or_default();
            lines.push(format!("Name:{name}"));
        }
        let _ = tx.send(MapCommand::GmReply {
            player: player_guid,
            lines,
        });
    });
}

/// One `.instance listbinds` / `.instance unbind` line.
///
/// `prefix` is `""` for the listing and `"unbinding "` for the unbind sweep — upstream spells the
/// two format strings out separately and they differ by exactly that word. A `map_name` of `None` is
/// the `sMapStore.LookupEntry` miss, which prints a different line entirely and drops every other
/// fact about the bind.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceListBindsCommand` (:6019) /
/// `HandleInstanceUnbindCommand` (:6068)
pub(crate) fn instance_bind_line(
    prefix: &str,
    map: u32,
    map_name: Option<&str>,
    instance: u32,
    perm: bool,
    can_reset: bool,
    time_to_reset: i64,
) -> String {
    let Some(name) = map_name else {
        return format!("bound for a nonexistent map {map}");
    };
    let yes_no = |flag: bool| if flag { "yes" } else { "no" };
    format!(
        "{prefix}map: {map} ({name}) inst: {instance} perm: {} canReset: {} TTR: {}",
        yes_no(perm),
        yes_no(can_reset),
        secs_to_time_string_short(time_to_reset),
    )
}

/// The localized `Map.dbc` name of `map`, in `locale` — `MapEntry::name[GetSessionDbcLocale()]`.
/// `None` is upstream's `sMapStore.LookupEntry` miss.
///
/// `locale` is the reader's **DBC** locale (`Player::dbc_locale`), not their DB locale: it has
/// already been filtered through [`crate::locales::DbcLocales::available`], so the slot it names is
/// one the extracted data actually carries. Pass [`crate::locales::DEFAULT_LOCALE`] for output that
/// has no session behind it, as upstream's `CliHandler` does.
///
/// Note this is NOT [`dbc::Dbc::map_internal_name`], which is `m_Directory` (`ShadowfangKeep`) —
/// upstream's `name` field is `m_MapName_lang` (`Shadowfang Keep`).
///
/// upstream: classic/src/game/Server/DBCStructure.h `MapEntry::name` (:578), indexed by
/// `GetSessionDbcLocale()` at classic/src/game/Chat/Level3.cpp `HandleInstanceListBindsCommand`
/// (:6033)
pub(crate) fn map_display_name(
    dbc: &dbc::Dbc,
    map: u32,
    locale: crate::locales::Locale,
) -> Option<&str> {
    use dbc::DbcTable;

    dbc.maps
        .rows()
        .iter()
        .find(|row| row.id.id == map)
        .map(|row| dbc::locale_string(&row.map_name, locale.index()))
}

/// The DBC locale a GM readout addressed to `player_guid` is written in — their session's
/// `GetSessionDbcLocale()`.
///
/// A guid that is not a live player on this map answers the default locale, which is what upstream's
/// session-less readouts (`CliHandler::GetSessionDbcLocale`, `sWorld.GetDefaultDbcLocale()`) read.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::GetSessionDbcLocale` (:3441-3444) and
/// `CliHandler::GetSessionDbcLocale` (:3492-3495)
pub(crate) fn caller_dbc_locale(
    world: &MapState,
    player_guid: ObjectGuid,
) -> crate::locales::Locale {
    match world.sim.map.get(player_guid) {
        Some(crate::entities::Entity::Player(player)) => player.dbc_locale,
        _ => crate::locales::DEFAULT_LOCALE,
    }
}

/// The localized `AreaTable.dbc` name of `area`, in `locale` —
/// `AreaTableEntry::area_name[GetSessionDbcLocale()]`. `None` is upstream's `LookupEntry` miss.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleAreaTriggerCommand` (:4220) /
/// classic/src/game/Chat/Level1.cpp `HandleGoZoneXYCommand` (:1854)
pub(crate) fn area_display_name(
    dbc: &dbc::Dbc,
    area: u32,
    locale: crate::locales::Locale,
) -> Option<&str> {
    use dbc::DbcTable;

    dbc.area_tables
        .rows()
        .iter()
        .find(|row| row.id.id == area)
        .map(|row| dbc::locale_string(&row.area_name, locale.index()))
}

/// One line of a `.character reputation` dump, kept as data so the formatting has a unit test that
/// does not need a live map.
///
/// upstream: the `std::ostringstream` of `ChatHandler::ShowFactionListHelper`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FactionLine {
    /// `Faction.dbc` id.
    pub(crate) id: u32,
    /// The faction's localized name.
    pub(crate) name: String,
    /// The rank name (`LANG_REP_*`).
    pub(crate) rank: String,
    /// The total standing (base + earned) the rank was computed from.
    pub(crate) standing: i32,
    /// The `FactionState::Flags` bits, already rendered as their `LANG_FACTION_*` suffixes.
    pub(crate) flags: Vec<String>,
}

impl FactionLine {
    /// `id - |cffffffff|Hfaction:id|h[name]|h|r rank (standing)` plus one suffix per set flag —
    /// the session form of `ShowFactionListHelper`'s line.
    ///
    /// The locale name upstream appends after the faction name is deliberately dropped: it is
    /// `localeNames[loc]`, the *session's* locale tag, identical on every line of one dump, and it
    /// exists there only because the same helper serves `.lookup faction`, which walks locales.
    pub(crate) fn render(&self) -> String {
        let mut line = format!(
            "{} - |cffffffff|Hfaction:{}|h[{}]|h|r {} ({})",
            self.id, self.id, self.name, self.rank, self.standing
        );
        for flag in &self.flags {
            line.push_str(flag);
        }
        line
    }
}

/// The `LANG_REP_*` string id for a rank on the 0-hated…7-exalted scale.
/// upstream: classic/src/game/Chat/Level2.cpp `ReputationRankStrIndex` (:59)
const fn reputation_rank_string(rank: u8) -> i32 {
    match rank {
        0 => crate::lang::REP_HATED,
        1 => crate::lang::REP_HOSTILE,
        2 => crate::lang::REP_UNFRIENDLY,
        3 => crate::lang::REP_NEUTRAL,
        4 => crate::lang::REP_FRIENDLY,
        5 => crate::lang::REP_HONORED,
        6 => crate::lang::REP_REVERED,
        // `MAX_REPUTATION_RANK` is 8, so 7 is the last index the table holds.
        _ => crate::lang::REP_EXALTED,
    }
}

/// `.character reputation [$name]` — every faction the target has a standing with.
///
/// Upstream's `ExtractPlayerTarget(&args, &target)` takes only the one-out-param form, which fails
/// unless the character is **online**: the standings it prints live on `Player::GetReputationMgr()`,
/// not in the database. So a name that resolves to nobody on this map is `LANG_PLAYER_NOT_FOUND`
/// rather than a database lookup, and the whole handler stays synchronous.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleCharacterReputationCommand`
/// (:3654) → `ShowFactionListHelper` (:1414)
pub(crate) fn gm_character_reputation(
    world: &mut MapState,
    player_guid: ObjectGuid,
    name: Option<&str>,
) {
    let Some(target) = gm_state::gm_named_player_target(world, player_guid, name) else {
        return gm_reply(world, player_guid, gm_state::PLAYER_NOT_FOUND);
    };
    let Some(Entity::Player(target_player)) = world.sim.map.get(target) else {
        return gm_reply(world, player_guid, gm_state::PLAYER_NOT_FOUND);
    };
    let (race, class) = (target_player.race, target_player.class);
    // `FactionStateList` is keyed by the faction's reputation-list index and holds one entry per
    // faction the character has ever been made aware of; this port's per-faction maps are the same
    // set, so the union of the two is the list to walk.
    let mut factions: Vec<u32> = target_player
        .reputations
        .keys()
        .chain(target_player.reputation_flags.keys())
        .copied()
        .collect();
    factions.sort_unstable();
    factions.dedup();
    let earned: Vec<(u32, i32, u8)> = factions
        .into_iter()
        .map(|faction| {
            (
                faction,
                target_player
                    .reputations
                    .get(&faction)
                    .copied()
                    .unwrap_or(0),
                target_player
                    .reputation_flags
                    .get(&faction)
                    .copied()
                    .unwrap_or(0),
            )
        })
        .collect();
    if earned.is_empty() {
        // upstream: the `else if (target)` arm — a known character with an empty state list.
        return gm_state::gm_reply_lang(world, player_guid, crate::lang::FACTION_NOREPUTATION, &[]);
    }
    let locale = match world.sim.map.get(player_guid) {
        Some(Entity::Player(session)) => session.locale,
        _ => crate::locales::DEFAULT_LOCALE,
    };
    let lines: Vec<String> = earned
        .into_iter()
        .map(|(faction, earned, flags)| {
            // The client is sent the earned delta; the *displayed* standing is that plus the
            // race/class base, which is what `ReputationMgr::GetReputation` returns.
            let standing = world
                .sim
                .dbc
                .faction_base_standing(faction, race, class)
                .saturating_add(earned);
            let rank = gm_state::gm_string(
                world,
                player_guid,
                reputation_rank_string(crate::conditions::reputation_rank(standing)),
                &[],
            );
            FactionLine {
                id: faction,
                name: faction_display_name(&world.sim.dbc, faction, locale)
                    .unwrap_or("<unknown>")
                    .to_owned(),
                rank,
                standing,
                flags: faction_flag_suffixes(world, player_guid, flags),
            }
            .render()
        })
        .collect();
    for line in lines {
        gm_reply(world, player_guid, line);
    }
}

/// The `LANG_FACTION_*` suffixes for a faction state's flag bits, in the order
/// `ShowFactionListHelper` appends them.
fn faction_flag_suffixes(world: &MapState, player_guid: ObjectGuid, flags: u8) -> Vec<String> {
    /// `(bit, LANG_FACTION_* string id)` in upstream's append order.
    const SUFFIXES: [(u8, i32); 6] = [
        (0x01, crate::lang::FACTION_VISIBLE),
        (0x02, crate::lang::FACTION_ATWAR),
        (0x10, crate::lang::FACTION_PEACE_FORCED),
        (0x04, crate::lang::FACTION_HIDDEN),
        (0x08, crate::lang::FACTION_INVISIBLE_FORCED),
        (0x20, crate::lang::FACTION_INACTIVE),
    ];
    SUFFIXES
        .into_iter()
        .filter(|&(bit, _)| flags & bit != 0)
        .map(|(_, entry)| gm_state::gm_string(world, player_guid, entry, &[]))
        .collect()
}

/// The localized `Faction.dbc` name of `faction`, in `locale`.
/// upstream: `FactionEntry::name[loc]`.
fn faction_display_name(
    dbc: &dbc::Dbc,
    faction: u32,
    locale: crate::locales::Locale,
) -> Option<&str> {
    use dbc::DbcTable;

    dbc.factions
        .rows()
        .iter()
        .find(|row| row.id.id == faction)
        .map(|row| dbc::locale_string(&row.name, locale.index()))
}

/// `.pool <id>` — one pool's limit, nesting and full membership with live spawn state.
///
/// Upstream guards with `pool_id > sPoolMgr.GetMaxPoolId()`, a *global* bound because its pool
/// manager is global; this port loads only the pools with members on the current map, so the same
/// guard is "does this map hold that pool". A pool that exists but belongs to another continent is
/// therefore reported as unknown *here*, which is the honest answer for a per-map store.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandlePoolInfoCommand` (:4601)
pub(crate) fn gm_pool_info(world: &mut MapState, player_guid: ObjectGuid, id: u16) {
    use crate::pools::PoolMemberKind;

    if !world.sim.pools.store.contains(id) {
        return gm_reply(
            world,
            player_guid,
            format!("Pool {id} is not loaded on this map."),
        );
    }
    // upstream: LANG_POOL_INFO_HEADER / LANG_POOL_INFO_HEADER_CHAT — the second form names the
    // mother pool when this one is nested.
    let auto_spawn = world.sim.pools.store.auto_spawns(id);
    let max_limit = world.sim.pools.store.max_limit(id);
    let header = match world.sim.pools.store.mother_pool(id) {
        Some(mother) => format!(
            "Pool {id} (mother pool {mother}) — auto spawn: {auto_spawn}, max limit: {max_limit}"
        ),
        None => format!("Pool {id} — auto spawn: {auto_spawn}, max limit: {max_limit}"),
    };
    gm_reply(world, player_guid, header);
    // upstream prints the explicitly-chanced group before the equal-chanced one, and creatures
    // before game objects before sub-pools. `members_in_pool` merges the two chance groups and
    // flags which is which, so one pass covers both headers.
    for (kind, label) in [
        (PoolMemberKind::Creature, "creature"),
        (PoolMemberKind::GameObject, "gameobject"),
        (PoolMemberKind::SubPool, "pool"),
    ] {
        let members = world.sim.pools.store.members_in_pool(id, kind);
        if members.is_empty() {
            continue;
        }
        gm_reply(world, player_guid, format!("{label} members:"));
        for (member, chance, explicit) in members.into_iter().take(POOL_INFO_MEMBER_LIMIT) {
            // upstream's `active` suffix: the member is the one the pool currently holds spawned.
            let active = match kind {
                PoolMemberKind::Creature => world.sim.pools.state.creature_spawned(member),
                PoolMemberKind::GameObject => world.sim.pools.state.gameobject_spawned(member),
                PoolMemberKind::SubPool => {
                    world
                        .sim
                        .pools
                        .state
                        .spawned_count(u16::try_from(member).unwrap_or(u16::MAX))
                        > 0
                }
            };
            let chance = if explicit {
                format!("{chance:.1}%")
            } else {
                "equal".to_owned()
            };
            let active = if active { " [active]" } else { "" };
            gm_reply(
                world,
                player_guid,
                format!("  {label} {member} (chance {chance}){active}"),
            );
        }
    }
}

/// How many members of one kind `.pool <id>` prints. Upstream has no cap because its output can go
/// to a console; a chat window cannot take an unbounded dump, and `.pool spawns` already caps at
/// 40 for the same reason.
const POOL_INFO_MEMBER_LIMIT: usize = 40;

/// How many rows the two `.gobject near*` listings print.
const GOBJECT_NEAR_LIMIT: usize = 20;

/// `.gobject near [dist]` — the game object **spawn table** rows near the GM.
///
/// The difference from [`gm_gobject_near_spawned`] is the source, and it is the whole point of
/// there being two commands: upstream's `near` runs a `SELECT … FROM gameobject WHERE map=…` and
/// so lists spawn rows whether or not the object is in the world right now, while `nearspawned`
/// walks the grid. This port loads the whole map's spawn table at init, so the same set is
/// (live objects ∪ dormant ones awaiting respawn) and no query is needed — but the *distinction*
/// is real and was being lost: both commands used to run the grid search, which silently hid every
/// despawned spawn from the command whose job is to show them.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleGameObjectNearCommand` (:1206)
pub(crate) fn gm_gobject_near(world: &mut MapState, player_guid: ObjectGuid, distance: f32) {
    let Some(origin) = world.sim.map.get(player_guid).map(Entity::position) else {
        return;
    };
    let mut found: Vec<(u32, u32, f32, bool)> = Vec::new();
    for entity in world.sim.map.iter() {
        if let Entity::GameObject(object) = entity {
            let dist = distance_3d(&origin, &object.position);
            if dist <= distance {
                found.push((object.guid.counter(), object.entry, dist, true));
            }
        }
    }
    // The dormant half: a spawn row whose object is not in the world (despawned, or waiting out a
    // respawn timer). These are exactly the rows the grid search cannot see.
    for object in world.sim.respawn.dormant_objects.values() {
        let dist = distance_3d(&origin, &object.position);
        if dist <= distance {
            found.push((object.guid.counter(), object.entry, dist, false));
        }
    }
    found.sort_by(|a, b| a.2.total_cmp(&b.2));
    // upstream: `SendSysMessage("Database spawns around:")` opens the listing unconditionally.
    gm_reply(world, player_guid, "Database spawns around:");
    for (guid, entry, dist, live) in found.iter().take(GOBJECT_NEAR_LIMIT).copied() {
        // upstream: LANG_GO_MIXED_LIST_CHAT carries the db guid, the entry, the *dynamic* guid
        // (zero when the spawn is not in the world) and the spawn-group id. A spawn's object guid
        // IS its db counter in this port, so the dynamic guid carries no information the db guid
        // does not — what it actually told upstream's reader is whether the spawn is in the world,
        // which is what this prints instead.
        let group = world
            .sim
            .spawn_groups
            .gameobject_group(guid)
            .map_or(0, |group| group.id);
        let live = if live { "spawned" } else { "not spawned" };
        gm_reply(
            world,
            player_guid,
            format!("  db guid {guid}, entry {entry}, {live}, group {group}, {dist:.1} yd"),
        );
    }
    // upstream: LANG_COMMAND_NEAROBJMESSAGE — the count is of everything found, not of what fit.
    let count = found.len();
    gm_reply(
        world,
        player_guid,
        format!("Found near gameobjects (distance {distance}): {count}"),
    );
}

/// `.gobject nearspawned [dist]` — the game objects actually **in the world** near the GM.
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleGameObjectNearSpawnedCommand`
/// (:1324), a `Cell::VisitGridObjects` search
pub(crate) fn gm_gobject_near_spawned(
    world: &mut MapState,
    player_guid: ObjectGuid,
    distance: f32,
) {
    let Some(origin) = world.sim.map.get(player_guid).map(Entity::position) else {
        return;
    };
    let mut found: Vec<(u32, u32, f32)> = world
        .sim
        .map
        .iter()
        .filter_map(|entity| match entity {
            Entity::GameObject(object) => {
                let dist = distance_3d(&origin, &object.position);
                (dist <= distance).then_some((object.guid.counter(), object.entry, dist))
            }
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| a.2.total_cmp(&b.2));
    for (guid, entry, dist) in found.iter().take(GOBJECT_NEAR_LIMIT).copied() {
        let group = world
            .sim
            .spawn_groups
            .gameobject_group(guid)
            .map_or(0, |group| group.id);
        gm_reply(
            world,
            player_guid,
            format!("  guid {guid}, entry {entry}, group {group}, {dist:.1} yd"),
        );
    }
    let count = found.len();
    gm_reply(
        world,
        player_guid,
        format!("Found near gameobjects (distance {distance}): {count}"),
    );
}

/// `.loot stats [<store> <id>] [rolls]` — a Monte-Carlo dump of a loot table.
///
/// Runs the real roller `rolls` times and reports how often each item came out, most frequent
/// first, with the observed drop rate. That is upstream's whole `stats` form; the `fullstats` form
/// additionally breaks the counts down per loot *group* and per referenced sub-table, which needs a
/// statistics sink threaded through `LootTemplate::Process` itself. That instrumentation is not
/// ported, and `.loot fullstats` is therefore absent rather than half-present.
///
/// The rolls run inline, on the map thread, exactly as `CheckDropStats` runs on upstream's world
/// thread. A hundred thousand rolls of a large table is measurable — this is a content-authoring
/// diagnostic, not something to fire on a busy realm without meaning to.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::LootStatsHelper` (:5163) →
/// classic/src/game/Loot/LootMgr.cpp `LootMgr::CheckDropStats` (:3072)
pub(crate) fn gm_loot_stats(
    world: &mut MapState,
    player_guid: ObjectGuid,
    store: Option<commands::LootStoreKind>,
    id: Option<u32>,
    rolls: u32,
) {
    use commands::LootStoreKind;

    // With no store/id the selected creature supplies both: `if (target) lootId =
    // target->GetCreatureInfo()->LootId;`, which is a *creature* loot id.
    let (store, id) = if let (Some(store), Some(id)) = (store, id) {
        (store, id)
    } else {
        let Some(selected) = gm_state::gm_selected_creature(world, player_guid) else {
            return gm_reply(world, player_guid, LOOT_STATS_NEEDS_TARGET);
        };
        let Some(Entity::Creature(creature)) = world.sim.map.get(selected) else {
            return gm_reply(world, player_guid, LOOT_STATS_NEEDS_TARGET);
        };
        (LootStoreKind::Creature, creature.loot_id)
    };
    let mut rng = rand::rng();
    let rates = world.sim.config.rate.drop.clone();
    let loot = world.sim.loot_state.store.clone();
    // upstream: `CheckDropStats` runs `lootTable->Process(*loot, nullptr, ...)` — a simulation with
    // no player, so a conditional entry is admitted only if its condition holds without one. That is
    // exactly `ConditionStore::satisfied_without_player` (upstream's `CanBeUsedWithoutPlayer`
    // gating); a player-dependent condition fails closed here, as it does upstream.
    let conditions = |condition: u32| {
        world.sim.condition_store.satisfied_without_player(
            condition,
            &crate::conditions::PlayerlessContext::without_target(
                &|id| world.sim.variables.get(id),
                &world.sim.events.applied,
                &|id, state| world.sim.world_script_condition(id, state),
            ),
        )
    };
    let mut counts: HashMap<u32, u32> = HashMap::new();
    for _ in 0..rolls {
        // Gold is not counted — `CheckDropStats` tallies `loot->m_lootItems` only — so the
        // creature roll's min/max coin are passed as zero.
        let rolled = match store {
            LootStoreKind::Creature => loot.roll(id, 0, 0, &rates, &conditions, &mut rng),
            LootStoreKind::GameObject => loot.roll_gameobject(id, &rates, &conditions, &mut rng),
            // `CheckDropStats` looks the fishing table up by the one id it was given; the port's
            // roller takes the area and its parent zone so a real cast can fall back, and passing
            // the id as both is that same single-key lookup.
            LootStoreKind::Fishing => loot.roll_fishing(id, id, &rates, &conditions, &mut rng),
            LootStoreKind::Item => loot.roll_item(id, &rates, &conditions, &mut rng),
            LootStoreKind::Pickpocketing => loot.roll_pickpocket(id, &rates, &conditions, &mut rng),
            LootStoreKind::Skinning => loot.roll_skinning(id, &rates, &conditions, &mut rng),
            LootStoreKind::Disenchanting => loot.roll_disenchant(id, &rates, &conditions, &mut rng),
            LootStoreKind::Reference => loot.roll_reference(id, &rates, &conditions, &mut rng),
        };
        for slot in rolled.items {
            *counts.entry(slot.item).or_insert(0) += 1;
        }
    }
    if counts.is_empty() {
        // upstream: "No table loot found for lootId(%u) in table loot table '%s'." — an id with no
        // template and an id whose template never drops anything are indistinguishable from the
        // outside of the roller, and both mean the same thing to the GM asking.
        return gm_reply(
            world,
            player_guid,
            format!("No loot found for id {id} in the {} table.", store.name()),
        );
    }
    let mut sorted: Vec<(u32, u32)> = counts.into_iter().collect();
    // Most frequent first; ties by item id so the listing is reproducible.
    sorted.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    gm_reply(
        world,
        player_guid,
        format!("Loot stats for {} {id} over {rolls} roll(s):", store.name()),
    );
    for (item, count) in sorted.into_iter().take(LOOT_STATS_LIMIT) {
        let name = world
            .sim
            .loot_state
            .store
            .item_name(item)
            .unwrap_or("<unknown>")
            .to_owned();
        let pct = f64::from(count) * 100.0 / f64::from(rolls.max(1));
        gm_reply(
            world,
            player_guid,
            format!("  {item} |cffffffff|Hitem:{item}:0:0:0|h[{name}]|h|r — {count} ({pct:.2}%)"),
        );
    }
}

/// The refusal when `.loot stats` was given neither a store/id pair nor a creature selection.
/// upstream: the `usageStr` block `LootStatsHelper`'s `showError` sends.
const LOOT_STATS_NEEDS_TARGET: &str =
    "Select a creature, or give a loot store and id: .loot stats <store> <id> [rolls]";

/// How many item rows `.loot stats` prints. Upstream is uncapped because its output can go to a
/// console log; a chat window cannot take a whole reference table.
const LOOT_STATS_LIMIT: usize = 25;

/// Straight-line distance between two positions — what both `.gobject near*` listings sort by.
/// upstream's `near` orders by the squared-distance `order_` column and `nearspawned` by
/// `GameObjectInPosRangeCheck`, which are the same ordering.
fn distance_3d(from: &crate::entities::Position, to: &crate::entities::Position) -> f32 {
    ((to.x - from.x).powi(2) + (to.y - from.y).powi(2) + (to.z - from.z).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands;
    use crate::entities::Position;
    use crate::world::harness::TestMap;
    use wow_dbc::vanilla_tables::area_trigger::{AreaTriggerKey, AreaTriggerRow};
    use wow_dbc::vanilla_tables::map::MapKey;

    /// A radius-10 sphere trigger at `(x, y, 0)` on `map`.
    fn sphere(id: u32, map: u32, x: f32, y: f32) -> AreaTriggerRow {
        AreaTriggerRow {
            id: AreaTriggerKey::new(id),
            map: MapKey::new(map),
            location_x: x,
            location_y: y,
            location_z: 0.0,
            radius: 10.0,
            box_length: 0.0,
            box_width: 0.0,
            box_height: 0.0,
            box_yaw: 0.0,
        }
    }

    /// `.list item`'s summary fills every slot of `mangos_string` 438, the guild one with 0: classic
    /// has no guild bank, and upstream passes no value for it at all.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleListItemCommand` (:1917)
    #[test]
    fn the_list_item_summary_counts_no_guild_bank() {
        assert_eq!(
            list_item_summary(2589, 7, 4, 2, 1),
            "Found items 2589: 7 ( inventory 4 mail 2 auction 1 guild 0)"
        );
    }

    /// The system-chat lines the command sent back.
    fn replies(fixture: &mut TestMap, who: ObjectGuid) -> Vec<String> {
        fixture
            .drain_packets(who)
            .iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_MESSAGECHAT =>
                {
                    wire::server::chat::read_chat_line(body)
                        .ok()
                        .map(|line| line.message)
                }
                _ => None,
            })
            .collect()
    }

    /// The SHORT form of `secsToTimeString`, which is what both `.instance` bind readouts pass
    /// (`secsToTimeString(secs, true)`) and what `crate::shutdown::secs_to_time_string` is NOT.
    ///
    /// Three details are load-bearing and each has a case below: units are concatenated with no
    /// separator; a zero unit is omitted, EXCEPT that seconds are printed when every unit is zero
    /// (so `0` is `0s`, not the empty string); and a bind whose reset has already passed is printed
    /// with C's truncate-toward-zero arithmetic, i.e. as a negative countdown, not clamped.
    ///
    /// upstream: classic/src/shared/Util/Util.cpp `secsToTimeString` (:211-232)
    #[test]
    fn the_short_time_form_concatenates_nonzero_units_and_never_clamps() {
        // Act / Assert — a single unit each.
        assert_eq!(secs_to_time_string_short(30), "30s");
        assert_eq!(secs_to_time_string_short(60), "1m");
        assert_eq!(secs_to_time_string_short(3_600), "1h");
        assert_eq!(secs_to_time_string_short(86_400), "1d");
        // Concatenated, no separator — this is the whole difference from the long form.
        assert_eq!(secs_to_time_string_short(90), "1m30s");
        assert_eq!(secs_to_time_string_short(3_661), "1h1m1s");
        assert_eq!(secs_to_time_string_short(90_061), "1d1h1m1s");
        // A zero unit in the middle is skipped, not printed as `0h`.
        assert_eq!(secs_to_time_string_short(86_460), "1d1m");
        // `if (secs || (!days && !hours && !minutes))` — the all-zero case still prints seconds.
        assert_eq!(secs_to_time_string_short(0), "0s");
        // …but a whole number of hours does not get a trailing `0s`.
        assert_eq!(secs_to_time_string_short(7_200), "2h");
        // An expired bind: `%` and `/` truncate toward zero on both sides of the port.
        assert_eq!(secs_to_time_string_short(-90), "-1m-30s");
        assert_eq!(secs_to_time_string_short(-1), "-1s");
    }

    /// The bind line both `.instance listbinds` and `.instance unbind` print, and the separate line
    /// upstream falls back to when `sMapStore.LookupEntry` misses — which drops every other fact
    /// about the bind, including the instance id.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceListBindsCommand` (:6032) /
    /// `HandleInstanceUnbindCommand` (:6104)
    #[test]
    fn the_bind_line_matches_upstreams_two_format_strings() {
        // Act / Assert — the listing form.
        assert_eq!(
            instance_bind_line("", 33, Some("Shadowfang Keep"), 7, true, false, 3_600),
            "map: 33 (Shadowfang Keep) inst: 7 perm: yes canReset: no TTR: 1h"
        );
        // The unbind form differs by exactly the leading word.
        assert_eq!(
            instance_bind_line(
                "unbinding ",
                249,
                Some("Onyxia's Lair"),
                12,
                false,
                true,
                90
            ),
            "unbinding map: 249 (Onyxia's Lair) inst: 12 perm: no canReset: yes TTR: 1m30s"
        );
        // A map the DBC does not know prints the other line entirely.
        assert_eq!(
            instance_bind_line("", 533, None, 12, true, true, 90),
            "bound for a nonexistent map 533"
        );
    }

    /// `MapEntry::name` is `m_MapName_lang` (`Shadowfang Keep`), NOT `m_Directory`
    /// (`ShadowfangKeep`) — which is what `Dbc::map_internal_name` answers and what a careless port
    /// of this readout would print.
    ///
    /// upstream: classic/src/game/Server/DBCStructure.h `MapEntry` (:574-578)
    #[test]
    fn the_map_display_name_is_the_localized_name_not_the_directory() {
        use crate::locales::DEFAULT_LOCALE;

        // Arrange — `Map.dbc` row 33, directory and display name deliberately different.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_map(33, 1, false);
        let row = dbc.maps.rows.last_mut().expect("just pushed");
        row.internal_name = "ShadowfangKeep".to_owned();
        row.map_name.en_gb = "Shadowfang Keep".to_owned();

        // Act / Assert
        assert_eq!(
            map_display_name(&dbc, 33, DEFAULT_LOCALE),
            Some("Shadowfang Keep")
        );
        assert_eq!(dbc.map_internal_name(33), Some("ShadowfangKeep"));
        // A map with no row at all is upstream's `LookupEntry` miss.
        assert_eq!(map_display_name(&dbc, 533, DEFAULT_LOCALE), None);
    }

    /// The map readout reads the slot its `locale` argument names — `MapEntry::name[locale]` — so
    /// two GMs on different DBC locales get different strings out of the same row.
    ///
    /// Mutation: making [`map_display_name`] ignore its `locale` and read `row.map_name.en_gb`
    /// (which is what this port did before the DBC-locale axis existed) fails this and only this
    /// test in the whole suite. Nothing else asserts on a non-`enUS` DBC slot.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceListBindsCommand` (:6033) —
    /// `entry->name[GetSessionDbcLocale()]`
    #[test]
    fn the_map_display_name_is_read_from_the_sessions_dbc_locale_slot() {
        use crate::locales::Locale;

        // Arrange — one `Map.dbc` row whose German and French slots are filled, as a data root with
        // `dbc/deDE/` and `dbc/frFR/` merged in would leave it.
        let mut dbc = dbc::Dbc::empty();
        dbc.push_map(33, 1, false);
        let row = dbc.maps.rows.last_mut().expect("just pushed");
        row.map_name.en_gb = "Shadowfang Keep".to_owned();
        row.map_name.de_de = "Burg Shadowfang".to_owned();
        row.map_name.fr_fr = "Château Shadowfang".to_owned();

        // Act / Assert — each locale reads its own slot.
        assert_eq!(
            map_display_name(&dbc, 33, Locale::EnUs),
            Some("Shadowfang Keep")
        );
        assert_eq!(
            map_display_name(&dbc, 33, Locale::DeDe),
            Some("Burg Shadowfang")
        );
        assert_eq!(
            map_display_name(&dbc, 33, Locale::FrFr),
            Some("Château Shadowfang")
        );
        // A slot the data does not carry reads EMPTY, with no silent fallback to slot 0 — upstream
        // has none either. What keeps a session off an empty slot is `DbcLocales::available`, not
        // this function; see `crate::locales`.
        assert_eq!(map_display_name(&dbc, 33, Locale::KoKr), Some(""));
    }

    /// `.instance listbinds` and `.instance unbind` read `getSelectedPlayer()` and fall back to the
    /// caller, and both route to the world registry that owns the bindings. `unbind` also carries
    /// the map the target is standing on, which upstream refuses to unbind.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceListBindsCommand` (:6021) /
    /// `HandleInstanceUnbindCommand` (:6073)
    #[tokio::test]
    async fn instance_bind_leaves_target_the_selection_and_route_to_the_registry() {
        use crate::commands::{GmCommand, InstanceCommand};
        use crate::world::WorldCommand;

        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });
        let other = fixture.spawn_player(|player| player.gm_level = 0);

        // Act / Assert — nothing selected: `if (!player) player = m_session->GetPlayer()`.
        fixture
            .map()
            .run_gm_command(gm, GmCommand::Instance(InstanceCommand::ListBinds));
        assert!(
            matches!(
                fixture.drain_world_commands().as_slice(),
                [WorldCommand::GmInstanceListBinds { requester, target, .. }]
                    if *requester == gm && *target == gm
            ),
            "with no selection the caller's own binds are listed"
        );

        // Act / Assert — with another player selected, it is THEIR binds.
        fixture.map().sim.selections.insert(gm, other);
        fixture
            .map()
            .run_gm_command(gm, GmCommand::Instance(InstanceCommand::ListBinds));
        assert!(
            matches!(
                fixture.drain_world_commands().as_slice(),
                [WorldCommand::GmInstanceListBinds { requester, target, .. }]
                    if *requester == gm && *target == other
            ),
            "`getSelectedPlayer()` decides whose binds are listed"
        );

        // Act / Assert — unbind carries the same target, this map's id, and the map filter.
        fixture.map().run_gm_command(
            gm,
            GmCommand::Instance(InstanceCommand::Unbind { map: Some(33) }),
        );
        assert!(
            matches!(
                fixture.drain_world_commands().as_slice(),
                [WorldCommand::GmInstanceUnbind {
                    requester,
                    target,
                    current_map,
                    map_filter,
                    ..
                }] if *requester == gm
                    && *target == other
                    && *current_map == 0
                    && *map_filter == Some(33)
            ),
            "unbind carries the target's current map, which upstream never unbinds"
        );

        // Act / Assert — stats needs no target at all.
        fixture
            .map()
            .run_gm_command(gm, GmCommand::Instance(InstanceCommand::Stats));
        assert!(matches!(
            fixture.drain_world_commands().as_slice(),
            [WorldCommand::GmInstanceStats { requester }] if *requester == gm
        ));
    }

    /// `.instance savedata` is the one leaf the map answers itself, and it refuses a map with no
    /// instance script: upstream's `i_data` is built from the map's script id, so
    /// `GetInstanceData()` is null for any map without one.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleInstanceSaveDataCommand` (:6134) over
    /// classic/src/game/Maps/Map.cpp `Map::CreateInstanceData` (:1793)
    #[tokio::test]
    async fn instance_savedata_refuses_a_map_with_no_instance_script() {
        use crate::commands::{GmCommand, InstanceCommand};

        /// A `MapScript` stand-in whose only job is to make `map_script` `Some` — this port's
        /// `i_data != nullptr`.
        struct BoundMapScript;
        impl crate::scripts::MapScript for BoundMapScript {
            fn set_data(&mut self, _kind: u32, _value: u32) {}
            fn get_data(&self, _kind: u32) -> u32 {
                0
            }
        }

        // Arrange — `TestMap` builds a map with `map_script: None`, i.e. `i_data == nullptr`.
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });

        // Act
        fixture
            .map()
            .run_gm_command(gm, GmCommand::Instance(InstanceCommand::SaveData));

        // Assert
        assert_eq!(replies(&mut fixture, gm), vec!["Map has no instance data."]);
        assert!(
            fixture.drain_world_commands().is_empty(),
            "savedata is answered by the map, never routed to the registry"
        );

        // Act / Assert — the same command on a map that HAS a script says nothing at all, which is
        // what upstream does on success. Without this half the test above would also pass against
        // an unconditional error reply.
        fixture.map().map_script = Some(Box::new(BoundMapScript));
        fixture
            .map()
            .run_gm_command(gm, GmCommand::Instance(InstanceCommand::SaveData));
        assert!(
            replies(&mut fixture, gm).is_empty(),
            "upstream's success path prints nothing"
        );
    }

    /// `GetAQPrintout` is two lines exactly: `Phase: <n> Timer: <ms>` and `Values:` followed by
    /// all thirty counters. The timer is MILLISECONDS, printed raw, and `wareffort phase` with no
    /// (or a malformed) argument prints the very same thing rather than refusing.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::GetAQPrintout` (:990) and
    /// classic/src/game/Chat/Level3.cpp `HandleWarEffortCommand` (:6979) /
    /// `HandleWarEffortPhaseCommand` (:6985)
    #[tokio::test]
    async fn wareffort_show_prints_the_phase_the_raw_ms_timer_and_all_thirty_counters() {
        use crate::commands::{GmCommand, WorldStateCommand};
        use crate::world_state::{AhnQiraj, AqPhase};

        // Arrange — Phase 2 with five days on the clock and two resources part-filled.
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });
        let mut counters = [0_u32; 30];
        counters[0] = 5;
        counters[29] = 91;
        fixture
            .map()
            .sim
            .script_services
            .world_state
            .lock()
            .ahn_qiraj =
            AhnQiraj::restore(AqPhase::TransportingResources, 432_000_000, 0, &counters, 0);
        let expected = vec![
            "Phase: 2 Timer: 432000000".to_owned(),
            "Values: 5 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 91".to_owned(),
        ];

        // Act / Assert — `show`.
        fixture
            .map()
            .run_gm_command(gm, GmCommand::WorldState(WorldStateCommand::WarEffortShow));
        assert_eq!(replies(&mut fixture, gm), expected);

        // Act / Assert — the argument-less `phase` form prints the same readout and transitions
        // nothing: `if (!ExtractUInt32(&args, param)) { print; return true; }`.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::WarEffortPhase { phase: None }),
        );
        assert_eq!(replies(&mut fixture, gm), expected);
        assert_eq!(
            fixture
                .map()
                .sim
                .script_services
                .world_state
                .lock()
                .ahn_qiraj
                .phase(),
            AqPhase::TransportingResources,
            "the readout-only form must not move the phase"
        );
    }

    /// `HandleWarEffortPhaseTransition` calls `StopWarEffortEvent()` BEFORE assigning the new
    /// phase, so the events it stops are the ones the phase actually standing was running. That
    /// only coincides with "the new phase minus one" when the event steps forward by one, which is
    /// the case for all three of this port's other callers and emphatically not for a GM jump.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp
    /// `WorldState::HandleWarEffortPhaseTransition` (:665)
    #[tokio::test]
    async fn wareffort_phase_stops_the_phase_that_was_actually_running_not_the_new_one_minus_one() {
        use crate::commands::{GmCommand, WorldStateCommand};
        use crate::world::WorldCommand;
        use crate::world_state::{AhnQiraj, AqPhase, SilithusBoss};

        /// `GAME_EVENT_AHN_QIRAJ_EFFORT_PHASE_1` — the phase actually running.
        const PHASE_1_EVENT: u16 = 120;
        /// `GAME_EVENT_AHN_QIRAJ_EFFORT_PHASE_3` — `new_phase - 1`, which must NOT be consulted.
        const PHASE_3_EVENT: u16 = 122;
        /// `GAME_EVENT_AHN_QIRAJ_EFFORT_PHASE_4`.
        const PHASE_4_EVENT: u16 = 123;

        // Arrange — gathering resources, with Ashi already dead.
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });
        fixture
            .map()
            .sim
            .script_services
            .world_state
            .lock()
            .ahn_qiraj = AhnQiraj::restore(
            AqPhase::GatheringResources,
            0,
            1 << 0, // AQ_SILITHUS_BOSS_ASHI
            &[0; 30],
            0,
        );

        // Act — jump straight to the ten-hour war.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::WarEffortPhase { phase: Some(4) }),
        );

        // Assert
        let toggles: Vec<(u16, bool)> = fixture
            .drain_world_commands()
            .into_iter()
            .filter_map(|command| match command {
                WorldCommand::SetEventActive { event, active } => Some((event, active)),
                _ => None,
            })
            .collect();
        assert!(
            toggles.contains(&(PHASE_1_EVENT, false)),
            "the phase that was running must be stopped, got {toggles:?}"
        );
        assert!(
            !toggles.iter().any(|&(event, _)| event == PHASE_3_EVENT),
            "`new_phase - 1` is not a phase that was ever running here, got {toggles:?}"
        );
        assert!(toggles.contains(&(PHASE_4_EVENT, true)), "the war starts");
        assert!(
            toggles.contains(&(SilithusBoss::Ashi.dead_event(), true)),
            "entering the war re-asserts an already-felled colossus"
        );
        assert!(
            !toggles.contains(&(SilithusBoss::Regal.dead_event(), true)),
            "a colossus that is still alive is not suppressed"
        );
        assert_eq!(
            fixture
                .map()
                .sim
                .script_services
                .world_state
                .lock()
                .ahn_qiraj
                .phase(),
            AqPhase::TenHourWar
        );
    }

    /// `.worldstate wareffort counter` is `AddWarEffortProgress`, the same entry point a player's
    /// turn-in takes — so it obeys the gathering-phase gate and pushes the resource's `_NOW`
    /// counter to capital-city players.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleWarEffortCounterCommand` (:6992) over
    /// classic/src/game/World/WorldState.cpp `WorldState::AddWarEffortProgress` (:634)
    #[tokio::test]
    async fn wareffort_counter_credits_the_resource_and_pushes_its_capital_readout() {
        use crate::commands::{GmCommand, WorldStateCommand};
        use crate::world::WorldCommand;
        use crate::world_state::{AhnQiraj, AqPhase, resource_now_world_state};

        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });
        fixture
            .map()
            .sim
            .script_services
            .world_state
            .lock()
            .ahn_qiraj = AhnQiraj::restore(AqPhase::GatheringResources, 0, 0, &[0; 30], 0);

        // Act
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::WarEffortCounter {
                index: 3,
                value: 700,
            }),
        );

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .script_services
                .world_state
                .lock()
                .ahn_qiraj
                .counter(3),
            700
        );
        let expected = resource_now_world_state(3).expect("resource 3 has a _NOW worldstate");
        assert!(
            fixture
                .drain_world_commands()
                .into_iter()
                .any(|command| matches!(
                    command,
                    WorldCommand::UpdateWorldStates { states, capitals_only }
                        if capitals_only && states.contains(&(expected, 700))
                )),
            "the turn-in pushes the resource's `_NOW` counter to the capitals"
        );
    }

    /// The one leaf with nothing to port: `HandleScourgeInvasionCommand(char* args)` is
    /// `{ return true; }`. It prints nothing, routes nothing, and changes nothing — and the two
    /// leaves that DO reach the registry carry their argument through unvalidated, `startzone`
    /// negatives included.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `HandleScourgeInvasionCommand` (:7012) /
    /// `HandleScourgeInvasionStateCommand` (:7017) / `HandleScourgeInvasionStartZone` (:7043)
    #[tokio::test]
    async fn scourgeinvasion_show_prints_nothing_while_state_and_startzone_route_out() {
        use crate::commands::{GmCommand, WorldStateCommand};
        use crate::world::WorldCommand;
        use crate::world_state::SiState;

        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });

        // Act / Assert — `show` has an empty upstream body.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::ScourgeInvasionShow),
        );
        assert!(
            replies(&mut fixture, gm).is_empty(),
            "upstream's handler body is `return true;` — there is no readout"
        );
        assert!(fixture.drain_world_commands().is_empty());

        // Act / Assert — `state 2` is STATE_2_DEBUG, not a boolean.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::ScourgeInvasionState { value: 2 }),
        );
        assert!(matches!(
            fixture.drain_world_commands().as_slice(),
            [WorldCommand::SetScourgeInvasionState {
                state: SiState::Debug
            }]
        ));

        // Act / Assert — `startzone` is `ExtractInt32` and is NOT range checked.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::ScourgeInvasionStartZone { zone: -3 }),
        );
        assert!(matches!(
            fixture.drain_world_commands().as_slice(),
            [WorldCommand::ScourgeStartZone { zone: -3 }]
        ));
    }

    /// `AddBattlesWon(int32 count)` adds a SIGNED delta to a `uint32` tally, then re-runs
    /// `HandleDefendedZones()`. A negative that would take the tally below zero wraps rather than
    /// clamping, and the wrapped value then trips the 150-victories arm — which is upstream's
    /// behaviour, not a rounding of it.
    ///
    /// upstream: classic/src/game/World/WorldState.cpp `WorldState::AddBattlesWon` (:1229) +
    /// `HandleDefendedZones` (:1285)
    #[tokio::test]
    async fn battleswon_is_signed_walks_the_milestone_events_and_wraps_below_zero() {
        use crate::commands::{GmCommand, WorldStateCommand};
        use crate::world::WorldCommand;

        /// `GAME_EVENT_SCOURGE_INVASION_50_INVASIONS`.
        const EVENT_50: u16 = 96;
        /// `GAME_EVENT_SCOURGE_INVASION_150_INVASIONS`.
        const EVENT_150: u16 = 98;

        // Arrange — two shy of the first milestone.
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });
        fixture
            .map()
            .sim
            .script_services
            .world_state
            .lock()
            .scourge_invasion
            .add_battles_won(48);

        // Act — a positive delta crosses 50.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::ScourgeInvasionBattlesWon { count: 5 }),
        );

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .script_services
                .world_state
                .lock()
                .scourge_invasion
                .battles_won(),
            53
        );
        assert!(
            fixture
                .drain_world_commands()
                .into_iter()
                .any(|command| matches!(
                    command,
                    WorldCommand::SetEventActive {
                        event: EVENT_50,
                        active: true
                    }
                )),
            "crossing 50 defended zones starts the first reinforcement wave"
        );

        // Act — a negative delta below zero wraps the uint32, exactly as `+=` does upstream.
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::ScourgeInvasionBattlesWon { count: -54 }),
        );

        // Assert
        assert_eq!(
            fixture
                .map()
                .sim
                .script_services
                .world_state
                .lock()
                .scourge_invasion
                .battles_won(),
            u32::MAX,
            "53 + (-54) on a uint32 is 0xFFFFFFFF, not a clamp at zero"
        );
        assert!(
            fixture
                .drain_world_commands()
                .into_iter()
                .any(|command| matches!(
                    command,
                    WorldCommand::SetEventActive {
                        event: EVENT_150,
                        active: true
                    }
                )),
            "the wrapped tally is above 150, so the invasion reads as won"
        );
    }

    /// `GetVariableList` walks a `std::map`, so the lines come out in ascending id order; each
    /// variable is two lines; and the name line has NO space after the colon (`"Name:" + name`),
    /// with an unnamed variable printing a bare `Name:`. An empty store prints nothing at all,
    /// because `SendSysMessage` `strtok`s the empty string into zero lines.
    ///
    /// upstream: classic/src/game/World/WorldStateVariableManager.cpp
    /// `WorldStateVariableManager::GetVariableList` (:123) via
    /// classic/src/game/Chat/Level3.cpp `HandleVariablePrint` (:6967)
    #[tokio::test]
    async fn variables_lists_in_id_order_two_lines_each_with_no_space_after_name() {
        use crate::commands::{GmCommand, WorldStateCommand};
        use crate::world::WorldCommand;

        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });

        // Act / Assert — an empty store sends no packet at all.
        fixture
            .map()
            .run_gm_command(gm, GmCommand::WorldState(WorldStateCommand::Variables));
        assert!(fixture.drain_world_commands().is_empty());
        assert!(fixture.drain_self_commands().is_empty());

        // Arrange — three variables, inserted out of order.
        for (id, value) in [(330_002, 1), (-7, 4), (330_001, 0)] {
            fixture.map().sim.variables.set(id, value);
        }

        // Act
        fixture
            .map()
            .run_gm_command(gm, GmCommand::WorldState(WorldStateCommand::Variables));

        // The readout runs off the map loop: it asks the registry for each name in turn, so the
        // pump both drops the pending `WorldStateName` requests (which is what makes the reply
        // resolve to "no name") and collects the ids it asked for.
        let mut requested = Vec::new();
        let mut lines = None;
        for _ in 0..32 {
            tokio::task::yield_now().await;
            for command in fixture.drain_world_commands() {
                if let WorldCommand::WorldStateName { id, .. } = command {
                    requested.push(id);
                }
            }
            for command in fixture.drain_self_commands() {
                if let MapCommand::GmReply { lines: reply, .. } = command {
                    lines = Some(reply);
                }
            }
            if lines.is_some() {
                break;
            }
        }

        // Assert
        assert_eq!(
            requested,
            vec![-7, 330_001, 330_002],
            "`m_variables` is a std::map — ascending id order, negatives first"
        );
        assert_eq!(
            lines.expect("the readout replies"),
            vec![
                "Id: -7 Val: 4",
                "Name:",
                "Id: 330001 Val: 0",
                "Name:",
                "Id: 330002 Val: 1",
                "Name:",
            ],
            "two lines per variable, and no space after `Name:`"
        );
    }

    /// `.worldstate set` writes the map's `VariableManager` — the very store
    /// `CONDITION_WORLDSTATE` and every worldstate expression read — and it takes signed values on
    /// both sides, so it can write a negative id and a negative value.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleSetVariable` (:7053)
    #[tokio::test]
    async fn set_writes_the_variable_store_the_conditions_read() {
        use crate::commands::{GmCommand, WorldStateCommand};

        // Arrange
        let mut fixture = TestMap::new();
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });

        // Act
        for (id, value) in [(330_001, 7), (-12, -99)] {
            fixture.map().run_gm_command(
                gm,
                GmCommand::WorldState(WorldStateCommand::Set { id, value }),
            );
        }

        // Assert
        assert_eq!(fixture.map().sim.variables.get(330_001), 7);
        assert_eq!(fixture.map().sim.variables.get(-12), -99);
        // Overwriting is a plain write; there is no client broadcast to gate (see
        // `VariableManager::set`).
        fixture.map().run_gm_command(
            gm,
            GmCommand::WorldState(WorldStateCommand::Set {
                id: 330_001,
                value: 0,
            }),
        );
        assert_eq!(fixture.map().sim.variables.get(330_001), 0);
        assert!(
            replies(&mut fixture, gm).is_empty(),
            "the success path prints nothing"
        );
    }

    /// `.trigger active` prints EVERY volume the caller is inside, not just the nearest — the
    /// volumes overlap all over the world and picking one would hide the rest. It is also the one
    /// leaf that runs the box/radius containment test rather than a plain 2D distance.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleTriggerActiveCommand` (:312)
    #[tokio::test]
    async fn trigger_active_lists_every_overlapping_volume_and_ignores_the_ones_you_are_outside() {
        // Arrange — two spheres overlapping the origin and one 40y away.
        let mut fixture = TestMap::new().with_dbc(|dbc| {
            dbc.area_triggers.rows = vec![
                sphere(11, 0, 0.0, 0.0),
                sphere(12, 0, 5.0, 0.0),
                sphere(13, 0, 40.0, 0.0),
            ];
        });
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::GAMEMASTER;
            player.position = Position {
                map: 0,
                zone: 0,
                x: 2.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            };
        });

        // Act
        fixture
            .map()
            .run_gm_command(gm, commands::GmCommand::TriggerActive);

        // Assert
        let lines = replies(&mut fixture, gm);
        assert!(
            lines.iter().any(|line| line.contains("[Trigger 11]")),
            "the volume centred on the caller must be listed: {lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("[Trigger 12]")),
            "an OVERLAPPING volume must be listed too, not just the first: {lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("[Trigger 13]")),
            "a volume the caller is outside must not be listed: {lines:?}"
        );
    }

    /// `.trigger <id>` on a portal prints the destination as a `->` subpart and then every gate the
    /// `areatrigger_teleport` row carries. The required LEVEL line is printed for any row, even a
    /// zero one, because upstream's `if (at)` guards the whole block and not the value.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleTriggerCommand` (:213)
    #[tokio::test]
    async fn trigger_prints_the_portal_destination_and_its_level_gate() {
        // Arrange — trigger 45 on this map, teleporting to map 249 with a level-50 gate.
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| dbc.area_triggers.rows = vec![sphere(45, 0, 100.0, 0.0)])
            .with_areatrigger_teleports(HashMap::from([(
                45,
                AreaTriggerTeleport {
                    entry: 45,
                    target: Position {
                        map: 249,
                        zone: 0,
                        x: -1.0,
                        y: -2.0,
                        z: -3.0,
                        orientation: 0.0,
                    },
                    required_level: 50,
                    required_item: 0,
                    required_item2: 0,
                    required_quest: 0,
                    condition_id: 0,
                    status_failed_text: crate::locales::LocaleText::default(),
                },
            )]));
        let gm = fixture.spawn_player(|player| player.gm_level = commands::security::GAMEMASTER);

        // Act
        fixture
            .map()
            .run_gm_command(gm, commands::GmCommand::Trigger { id: Some(45) });

        // Assert
        let lines = replies(&mut fixture, gm);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with(" -> ") && line.contains("Map 249")),
            "the destination hangs off the trigger line as a ` -> ` subpart: {lines:?}"
        );
        assert!(
            lines.iter().any(|line| line == "Required level 50"),
            "the portal's level gate must be printed: {lines:?}"
        );
    }

    /// `.trigger near` runs TWO sweeps: the trigger volumes near you, and separately the teleport
    /// DESTINATIONS that land near you. A portal whose own volume is on the far side of the map
    /// still shows up when its exit is at your feet — that is the whole point of the second sweep.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleTriggerNearCommand` (:339)
    #[tokio::test]
    async fn trigger_near_reports_a_destination_that_lands_beside_you() {
        // Arrange — the trigger's own volume is 500y away, but it drops you 3y from the caller.
        let mut fixture = TestMap::new()
            .with_dbc(|dbc| dbc.area_triggers.rows = vec![sphere(77, 0, 500.0, 0.0)])
            .with_areatrigger_teleports(HashMap::from([(
                77,
                AreaTriggerTeleport {
                    entry: 77,
                    target: Position {
                        map: 0,
                        zone: 0,
                        x: 3.0,
                        y: 0.0,
                        z: 0.0,
                        orientation: 0.0,
                    },
                    required_level: 0,
                    required_item: 0,
                    required_item2: 0,
                    required_quest: 0,
                    condition_id: 0,
                    status_failed_text: crate::locales::LocaleText::default(),
                },
            )]));
        let gm = fixture.spawn_player(|player| player.gm_level = commands::security::GAMEMASTER);

        // Act
        fixture
            .map()
            .run_gm_command(gm, commands::GmCommand::TriggerNear { distance: 10.0 });

        // Assert
        let lines = replies(&mut fixture, gm);
        assert!(
            lines
                .iter()
                .any(|line| line.contains("[Trigger target 77]")),
            "the destination sweep must report a nearby exit: {lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("[Trigger 77]")),
            "its own volume is 500y away and must NOT be reported: {lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.contains("[Trigger target 77]") && line.contains("(Dist ")),
            "a non-subpart target line carries the distance suffix: {lines:?}"
        );
    }

    /// Off a continent `.list areatriggers` scopes to the whole MAP, with no per-trigger terrain
    /// classification at all — `MapEntry::IsContinent()` is `MapID == 0 || MapID == 1` and nothing
    /// else, so every instance takes the map branch.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListAreaTriggerCommand` (:4206)
    #[tokio::test]
    async fn list_areatriggers_scopes_to_the_whole_map_off_a_continent() {
        // Arrange — two triggers on instance map 249 and one on the continent.
        let mut fixture = TestMap::new().with_map_id(249, 1).with_dbc(|dbc| {
            dbc.area_triggers.rows = vec![
                sphere(21, 249, 0.0, 0.0),
                sphere(22, 249, 900.0, 900.0),
                sphere(23, 0, 0.0, 0.0),
            ];
        });
        let gm = fixture.spawn_player(|player| player.gm_level = commands::security::ADMINISTRATOR);

        // Act
        fixture.map().run_gm_command(
            gm,
            commands::GmCommand::List(commands::ListCommand::AreaTriggers),
        );

        // Assert — both map-249 triggers, including the one 1200y away, and not the map-0 one.
        let lines = replies(&mut fixture, gm);
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Showing all areatriggers in map ")),
            "an instance takes the map branch, not the area branch: {lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("[Trigger 21]"))
                && lines.iter().any(|line| line.contains("[Trigger 22]")),
            "every trigger on the map is listed regardless of distance: {lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("[Trigger 23]")),
            "a trigger on another map must not be listed: {lines:?}"
        );
    }

    /// `.list talents` charges each talent its RANK COST — `GetTalentSpellCost`, the 1-based rank —
    /// and prints that same number as the spell's "rank", not its chain position. A non-talent
    /// spell in the same book is skipped entirely.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListTalentsCommand` (:4357)
    #[tokio::test]
    async fn list_talents_charges_and_prints_each_talent_its_rank_cost() {
        /// `SPELL_ATTR_PASSIVE`. upstream: SharedDefines.h.
        const SPELL_ATTR_PASSIVE: u32 = 0x40;
        // Arrange — one talent held at its 3rd rank, plus an ordinary spell that is not a talent.
        let talent_rank_3 = 3003;
        let plain = 4004;
        let mut passive = crate::spells::SpellTemplate::test_zeroed();
        passive.id = talent_rank_3;
        passive.attributes = SPELL_ATTR_PASSIVE;
        let mut ordinary = crate::spells::SpellTemplate::test_zeroed();
        ordinary.id = plain;
        let mut fixture = TestMap::new()
            .with_spells([passive, ordinary])
            .with_dbc(|dbc| dbc.push_talent(7, 1, [1001, 2002, talent_rank_3, 0, 0]));
        let gm = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
            player.spells = vec![plain, talent_rank_3];
        });

        // Act
        let (lines, count, cost) = talent_list_block(fixture.map(), gm);

        // Assert
        assert_eq!(count, 1, "the non-talent spell must not be counted");
        assert_eq!(cost, 3, "rank 3 of a talent costs 3 points");
        assert_eq!(lines.len(), 1);
        let line = lines
            .first()
            .map(|line| format!("{}{}", line.prefix, line.suffix));
        assert_eq!(
            line.as_deref(),
            Some("3003 - |cffffffff|Hspell:3003|h[, rank 3 enUS]|h|r [talent] [passive] [known]"),
            "the printed rank is the point cost and the badges follow upstream's order"
        );
    }

    /// `.list auras` reports one line per aura EFFECT, with the effect index recovered from the
    /// spell's `EffectApplyAuraName` slots — a two-effect aura is two lines under a holder count of
    /// one, and the `type:` column is that slot's aura kind.
    ///
    /// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleListAurasCommand` (:4263)
    #[tokio::test]
    async fn list_auras_prints_one_line_per_effect_index_of_a_single_holder() {
        /// `SPELL_EFFECT_APPLY_AURA`. upstream: SharedDefines.h.
        const EFFECT_APPLY_AURA: i32 = 6;
        // Arrange — one spell with two aura effects (slots 0 and 2).
        let mut two_effects = crate::spells::SpellTemplate::test_zeroed();
        two_effects.id = 5005;
        two_effects.effect = [EFFECT_APPLY_AURA, 0, EFFECT_APPLY_AURA];
        two_effects.apply_aura = [29, 0, 99];
        let mut fixture = TestMap::new().with_spells([two_effects]);
        let gm = fixture.spawn_player(|player| player.gm_level = commands::security::ADMINISTRATOR);
        fixture
            .map()
            .run_gm_command(gm, commands::GmCommand::Aura { spell: 5005 });
        let _ = replies(&mut fixture, gm);

        // Act
        let block = aura_list_block(fixture.map(), gm, 0);

        // Assert
        let (header, lines) = block.expect("a unit carrying an aura has a block");
        assert_eq!(
            header, "Target unit has 1 auras:",
            "the header counts HOLDERS, not effects"
        );
        let detail: Vec<String> = lines
            .iter()
            .map(|line| format!("{}{}", line.prefix, line.suffix))
            .filter(|line| line.starts_with("id: 5005 eff: "))
            .collect();
        assert!(
            detail.iter().any(|line| line.contains("eff: 0 type: 29")),
            "effect slot 0 carries aura type 29: {detail:?}"
        );
        assert!(
            detail.iter().any(|line| line.contains("eff: 2 type: 99")),
            "effect slot 2 carries aura type 99 — the EMPTY slot 1 must not shift it: {detail:?}"
        );
        // The by-type index follows, one block per type that has effects.
        let all: Vec<String> = lines
            .iter()
            .map(|line| format!("{}{}", line.prefix, line.suffix))
            .collect();
        assert!(
            all.iter()
                .any(|line| line == "Target unit has 1 auras of type 29:"),
            "the per-type index must list type 29: {all:?}"
        );
    }

    /// `ShowFactionListHelper`'s line shape: `id - [faction link] rank (standing)` with one suffix
    /// per set flag, in upstream's append order (visible, at-war, peace-forced, hidden,
    /// invisible-forced, inactive).
    /// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::ShowFactionListHelper` (:1414)
    #[test]
    fn a_faction_line_carries_its_link_rank_standing_and_flags() {
        // Arrange: Stormwind at Revered, visible and at war.
        let line = FactionLine {
            id: 72,
            name: "Stormwind".to_owned(),
            rank: "Revered".to_owned(),
            standing: 21_000,
            flags: vec![" visible".to_owned(), " at war".to_owned()],
        };

        // Act + Assert
        assert_eq!(
            line.render(),
            "72 - |cffffffff|Hfaction:72|h[Stormwind]|h|r Revered (21000) visible at war",
        );

        // A faction with no flags set renders the same line without a suffix.
        let bare = FactionLine {
            flags: Vec::new(),
            ..line
        };
        assert_eq!(
            bare.render(),
            "72 - |cffffffff|Hfaction:72|h[Stormwind]|h|r Revered (21000)",
        );
    }

    /// The rank-name table is indexed by the 0-hated…7-exalted rank, and index 7 is the last one
    /// `MAX_REPUTATION_RANK` admits — so an out-of-range rank must land on Exalted rather than
    /// wrapping to Hated.
    /// upstream: classic/src/game/Chat/Level2.cpp `ReputationRankStrIndex` (:59)
    #[test]
    fn the_reputation_rank_strings_run_hated_to_exalted() {
        assert_eq!(reputation_rank_string(0), crate::lang::REP_HATED);
        assert_eq!(reputation_rank_string(3), crate::lang::REP_NEUTRAL);
        assert_eq!(reputation_rank_string(7), crate::lang::REP_EXALTED);
        assert_eq!(
            reputation_rank_string(200),
            crate::lang::REP_EXALTED,
            "an out-of-range rank clamps up, never wraps to Hated",
        );
    }
}
