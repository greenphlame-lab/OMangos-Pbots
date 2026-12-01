//! Area-trigger teleport data, extracted from [`super`](super) (the `entities.rs` monolith split).
//!
//! The `areatrigger_teleport` portal table — where each teleport area-trigger sends the player and the
//! level/item/quest requirements it gates on. Pure persistence. Byte-identical: the items move
//! verbatim from `entities.rs`.

use std::collections::HashMap;

use db::PgPool;

use super::Position;

/// One `areatrigger_teleport` portal: where a teleport area-trigger sends the player and the
/// requirements it gates on. upstream: `ObjectMgr::GetAreaTrigger` / the `AreaTrigger` struct.
#[derive(Debug, Clone)]
pub struct AreaTriggerTeleport {
    /// The trigger's own `AreaTrigger.dbc` id — the table's primary key, carried on the row itself
    /// because the lock ladder gates two triggers *by id* (Champions Hall / Hall of Legends need a
    /// PvP rank), and because an index keyed by destination map has no other way to name them.
    /// upstream: `AreaTrigger::entry`.
    pub entry: u32,
    /// Destination (map + position).
    pub target: Position,
    /// Minimum character level (0 = none).
    pub required_level: u8,
    /// Required item; the player needs this OR [`Self::required_item2`] (0 = none).
    pub required_item: u32,
    /// Alternative required item (0 = none).
    pub required_item2: u32,
    /// A quest that must already be rewarded (0 = none). upstream: `requiredQuest`.
    pub required_quest: u32,
    /// A `conditions` row that must be satisfied (0 = none); failing it shows
    /// [`Self::status_failed_text`].
    pub condition_id: u32,
    /// The message shown when the condition gate fails (empty = silent), with its translations.
    ///
    /// Read with the *entering player's* locale — upstream builds this string per session, in
    /// `HandleAreaTriggerOpcode`: `sObjectMgr.GetAreaTriggerLocales(at->entry,
    /// GetSessionDbLocaleIndex(), &message)` (classic/src/game/Entities/MiscHandler.cpp:754).
    pub status_failed_text: crate::locales::LocaleText,
}

/// Loads the whole `areatrigger_teleport` table, keyed by trigger id, with the
/// `locales_areatrigger_teleport` translations of each trigger's failure message.
///
/// upstream: `ObjectMgr::LoadAreaTriggerTeleports` +
/// `ObjectMgr::LoadAreaTriggerTeleportLocales` (classic/src/game/Globals/ObjectMgr.cpp:6021,
/// `SELECT Entry, Text_loc1 … Text_loc8 FROM locales_areatrigger_teleport`).
///
/// # Errors
/// Returns the `sqlx::Error` if either query fails.
pub async fn load_areatrigger_teleports(
    pool: &PgPool,
) -> Result<HashMap<u32, AreaTriggerTeleport>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query!(
        r#"SELECT id, target_map, target_position_x, target_position_y, target_position_z,
                  target_orientation, required_level, required_item, required_item2,
                  required_quest_done, condition_id, status_failed_text
           FROM vanilla.areatrigger_teleport"#
    )
    .fetch_all(pool)
    .await?;

    // The translations, indexed by trigger id. A runtime query read by name: `entry` is `integer`
    // and every `text_locN` is `text` (verified against `information_schema`). `_loc7`/`_loc8` are
    // deliberately not read — 1.12's MAX_LOCALE is 7.
    let locale_rows = sqlx::query(
        "SELECT entry, text_loc1, text_loc2, text_loc3, text_loc4, text_loc5, text_loc6 \
         FROM vanilla.locales_areatrigger_teleport",
    )
    .fetch_all(pool)
    .await?;
    let mut translations: HashMap<u32, crate::locales::LocaleText> =
        HashMap::with_capacity(locale_rows.len());
    let mut override_count = 0_usize;
    for row in locale_rows {
        let entry: i32 = row.try_get("entry")?;
        let text = crate::locales::LocaleText::from_locale_columns(&row, "text", String::new())?;
        override_count += text.override_count();
        translations.insert(u32::try_from(entry).unwrap_or(0), text);
    }
    tracing::info!(
        rows = translations.len(),
        locale_overrides = override_count,
        "loaded locales_areatrigger_teleport"
    );

    Ok(rows
        .into_iter()
        .map(|row| {
            (
                u32::try_from(row.id).unwrap_or(0),
                AreaTriggerTeleport {
                    entry: u32::try_from(row.id).unwrap_or(0),
                    target: Position {
                        map: u32::try_from(row.target_map).unwrap_or(0),
                        zone: 0,
                        x: row.target_position_x,
                        y: row.target_position_y,
                        z: row.target_position_z,
                        orientation: row.target_orientation,
                    },
                    required_level: u8::try_from(row.required_level).unwrap_or(0),
                    required_item: u32::try_from(row.required_item).unwrap_or(0),
                    required_item2: u32::try_from(row.required_item2).unwrap_or(0),
                    required_quest: u32::try_from(row.required_quest_done).unwrap_or(0),
                    condition_id: u32::try_from(row.condition_id).unwrap_or(0),
                    // The base column is the default; the `locales_*` row, when there is one,
                    // supplies the per-locale overrides on top of it.
                    status_failed_text: {
                        let base = row.status_failed_text.unwrap_or_default();
                        let id = u32::try_from(row.id).unwrap_or(0);
                        translations.get(&id).map_or_else(
                            || crate::locales::LocaleText::new(base.clone()),
                            |text| text.clone().with_default(base.clone()),
                        )
                    },
                },
            )
        })
        .collect())
}

impl AreaTriggerTeleport {
    /// The reference's partial order over two triggers landing on the SAME map: every requirement of
    /// `self` is no greater than `other`'s. Deliberately not a total order — `a.le(b)` and `b.le(a)`
    /// can both be false, which is why [`map_entrance_triggers`] mirrors upstream's iteration order
    /// rather than sorting. upstream: `AreaTrigger::IsLessOrEqualThan`.
    fn is_less_or_equal_than(&self, other: &Self) -> bool {
        self.required_level <= other.required_level
            && self.required_item <= other.required_item
            && self.required_item2 <= other.required_item2
            && self.required_quest <= other.required_quest
    }

    /// Whether the trigger gates on nothing at all — the reference's short-circuit: no candidate can
    /// beat it, so the search stops. upstream: `AreaTrigger::IsMinimal`.
    fn is_minimal(&self) -> bool {
        self.required_level == 0
            && self.required_item == 0
            && self.required_item2 == 0
            && self.required_quest == 0
    }
}

/// The entry point of every map that some teleport trigger leads *into*, keyed by that destination
/// map — i.e. where a player arrives just inside the door.
///
/// For an instanceable destination the reference keeps the MOST-gated trigger (the last one the
/// running comparand is `<=`), and for an open-world destination the LEAST-gated one; `instanceable`
/// supplies that predicate per destination map. Because `IsLessOrEqualThan` is only a partial order,
/// the outcome depends on visit order, so triggers are walked in ascending id to match upstream's
/// `std::map` iteration.
///
/// The whole trigger is kept, not just its arrival spot: upstream hands the `AreaTrigger const*`
/// straight to `Player::GetAreaTriggerLockStatus`, which reads every requirement field off it
/// (`requiredLevel`, `requiredItem`/`requiredItem2`, `requiredQuest`) *and* the trigger's own
/// `entry`, for the two Hall-of-Legends/Champions-Hall triggers gated on PvP rank. An index that
/// dropped those fields could answer where the door leads but never whether it opens.
///
/// upstream: `ObjectMgr::GetMapEntranceTrigger`, hoisted from a per-call scan to a one-shot index
/// because the login path consults it for every character that logs in inside an instance.
pub fn map_entrance_triggers<S: std::hash::BuildHasher>(
    triggers: &HashMap<u32, AreaTriggerTeleport, S>,
    instanceable: impl Fn(u32) -> bool,
) -> HashMap<u32, AreaTriggerTeleport> {
    let mut by_id: Vec<(&u32, &AreaTriggerTeleport)> = triggers.iter().collect();
    by_id.sort_unstable_by_key(|&(id, _)| *id);

    let mut best: HashMap<u32, &AreaTriggerTeleport> = HashMap::new();
    for (_, candidate) in by_id {
        let map = candidate.target.map;
        match best.get(&map) {
            None => {
                best.insert(map, candidate);
            }
            Some(current) => {
                let replace = if instanceable(map) {
                    current.is_less_or_equal_than(candidate)
                } else {
                    candidate.is_less_or_equal_than(current)
                };
                if replace {
                    best.insert(map, candidate);
                }
            }
        }
    }
    best.into_iter()
        .map(|(map, trigger)| (map, trigger.clone()))
        .collect()
}

/// [`map_entrance_triggers`] for a single destination map — the same selection rule, run on demand.
///
/// The index above is built once at startup because the login path consults it for every character;
/// this form exists for the one caller that asks about a map it only learns at the moment it asks:
/// a ghost walking into a dungeon whose corpse turns out to lie in a *nested* instance, which then
/// needs that inner instance's own door. That is rare enough (and the trigger table small enough)
/// that a scan beats threading a second index down to every map task.
///
/// `instanceable` is the destination map's own kind, exactly as the index's predicate would have
/// answered for it: an instanceable destination keeps the MOST-gated trigger, an open-world one the
/// LEAST-gated. Candidates are walked in ascending id for the same reason — `IsLessOrEqualThan` is a
/// partial order, so the winner depends on visit order.
///
/// upstream: `ObjectMgr::GetMapEntranceTrigger`
pub fn map_entrance_trigger<S: std::hash::BuildHasher>(
    triggers: &HashMap<u32, AreaTriggerTeleport, S>,
    map: u32,
    instanceable: bool,
) -> Option<&AreaTriggerTeleport> {
    let mut by_id: Vec<(&u32, &AreaTriggerTeleport)> = triggers
        .iter()
        .filter(|(_, candidate)| candidate.target.map == map)
        .collect();
    by_id.sort_unstable_by_key(|&(id, _)| *id);

    let mut best: Option<&AreaTriggerTeleport> = None;
    for (_, candidate) in by_id {
        let replace = match best {
            None => true,
            Some(current) if instanceable => current.is_less_or_equal_than(candidate),
            Some(current) => candidate.is_less_or_equal_than(current),
        };
        if replace {
            best = Some(candidate);
        }
    }
    best
}

/// The way *out* of every instanceable map: the teleport trigger that lands on that map's
/// `instance_template.ghostentrancemap`, keyed by the instance map it leads out of.
///
/// The reference searches in two passes and takes the LEAST-gated candidate in each, short-circuiting
/// on a wholly ungated one. The first pass only considers triggers whose own `AreaTrigger.dbc` volume
/// sits inside the instance — the real exit portal, standing by the door on the inside — and a hit
/// there wins outright. Only if the instance contains no such trigger does the second pass accept any
/// trigger at all that happens to land on the entrance map. `trigger_map` supplies the DBC volume's
/// map for a trigger id; a trigger with no DBC row can never win the first pass, as upstream's
/// `LookupEntry` deref would be a null map on it.
///
/// Because `IsLessOrEqualThan` is only a partial order the outcome depends on visit order, so both
/// passes walk triggers in ascending id to match upstream's `std::map` iteration.
///
/// Like [`map_entrance_triggers`] this keeps the whole trigger rather than its arrival spot alone:
/// upstream runs the way *out* through `GetAreaTriggerLockStatus` too, and falls through to the
/// homebind when even the exit is gated shut.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GetGoBackTrigger`], hoisted from a
/// per-call scan over the whole table to a one-shot index
pub fn go_back_triggers<S: std::hash::BuildHasher, T: std::hash::BuildHasher>(
    triggers: &HashMap<u32, AreaTriggerTeleport, S>,
    instance_templates: &HashMap<u32, super::InstanceTemplate, T>,
    trigger_map: impl Fn(u32) -> Option<u32>,
) -> HashMap<u32, AreaTriggerTeleport> {
    let mut by_id: Vec<(&u32, &AreaTriggerTeleport)> = triggers.iter().collect();
    by_id.sort_unstable_by_key(|&(id, _)| *id);

    let mut out = HashMap::with_capacity(instance_templates.len());
    for (&map_id, template) in instance_templates {
        let entrance_map = template.ghost_entrance.map;
        // Pass 1: the exit portal standing inside this very instance.
        let inside = pick_go_back(by_id.iter().filter(|&&(id, candidate)| {
            candidate.target.map == entrance_map && trigger_map(*id) == Some(map_id)
        }));
        // Pass 2: any trigger landing on the entrance map, wherever it stands.
        let chosen = inside.or_else(|| {
            pick_go_back(
                by_id
                    .iter()
                    .filter(|&&(_, candidate)| candidate.target.map == entrance_map),
            )
        });
        if let Some(trigger) = chosen {
            out.insert(map_id, trigger.clone());
        }
    }
    out
}

/// The least-gated trigger of `candidates` in visit order, stopping at the first wholly ungated one.
/// upstream: the shared body of `GetGoBackTrigger`'s two passes.
fn pick_go_back<'a, 'b: 'a>(
    candidates: impl Iterator<Item = &'a (&'b u32, &'b AreaTriggerTeleport)>,
) -> Option<&'b AreaTriggerTeleport> {
    let mut best: Option<&AreaTriggerTeleport> = None;
    for &(_, candidate) in candidates {
        if best.is_none_or(|current| candidate.is_less_or_equal_than(current)) {
            if candidate.is_minimal() {
                return Some(candidate);
            }
            best = Some(candidate);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trigger(target_map: u32, level: u8, x: f32) -> AreaTriggerTeleport {
        AreaTriggerTeleport {
            entry: 0,
            target: Position {
                map: target_map,
                zone: 0,
                x,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            required_level: level,
            required_item: 0,
            required_item2: 0,
            required_quest: 0,
            condition_id: 0,
            status_failed_text: crate::locales::LocaleText::default(),
        }
    }

    /// The whole point of indexing the trigger rather than its arrival spot: the lock ladder reads
    /// `entry` (the two honour-hall doors are named by id), the level, both key items and the
    /// attunement quest off the very row the index handed back. An index that kept only the
    /// destination could answer where the door leads but never whether it opens.
    #[test]
    fn both_indexes_carry_every_requirement_field_through() {
        // Arrange: Molten Core's real gate — level 50 and the attunement quest — plus a key item and
        // an alternative, so nothing can be dropped unnoticed.
        let mut gate = trigger(409, 50, 1.0);
        gate.entry = 3528;
        gate.required_item = 16309;
        gate.required_item2 = 16310;
        gate.required_quest = 7848;
        let mut out = trigger(0, 0, 2.0);
        out.entry = 4000;
        let triggers = HashMap::from([(3528, gate.clone()), (4000, out)]);
        let templates = HashMap::from([(
            409,
            super::super::InstanceTemplate {
                parent: 0,
                level_min: 0,
                level_max: 0,
                max_players: 40,
                reset_delay: 7,
                ghost_entrance: Position {
                    map: 0,
                    zone: 0,
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    orientation: 0.0,
                },
            },
        )]);

        // Act
        let entrances = map_entrance_triggers(&triggers, |map| map != 0);
        let exits = go_back_triggers(&triggers, &templates, |_| Some(409));

        // Assert
        let entrance = entrances.get(&409).expect("map 409 has an entrance");
        assert_eq!(entrance.entry, 3528);
        assert_eq!(entrance.required_level, 50);
        assert_eq!(entrance.required_item, 16309);
        assert_eq!(entrance.required_item2, 16310);
        assert_eq!(entrance.required_quest, 7848);
        assert_eq!(exits.get(&409).map(|at| at.entry), Some(4000));
    }

    #[test]
    fn an_instanceable_destination_keeps_the_most_gated_trigger() {
        // Arrange: two doors into dungeon map 33, one ungated and one level-gated.
        let gated = trigger(33, 60, 2.0);
        let triggers = HashMap::from([(1, trigger(33, 0, 1.0)), (2, gated.clone())]);

        // Act
        let entrances = map_entrance_triggers(&triggers, |_| true);

        // Assert: the level-60 door wins for an instanceable map.
        assert_eq!(entrances.get(&33).map(|at| at.target), Some(gated.target));
    }

    #[test]
    fn an_open_world_destination_keeps_the_least_gated_trigger() {
        // Arrange: the same pair, but the destination is a continent.
        let ungated = trigger(0, 0, 1.0);
        let triggers = HashMap::from([(1, ungated.clone()), (2, trigger(0, 60, 2.0))]);

        // Act
        let entrances = map_entrance_triggers(&triggers, |_| false);

        // Assert: the ungated door wins off an instance.
        assert_eq!(entrances.get(&0).map(|at| at.target), Some(ungated.target));
    }

    /// The on-demand lookup and the startup index are two spellings of one upstream function, so the
    /// only thing worth asserting is that they never disagree — including on the partial-order case
    /// where the answer depends on which trigger is visited first, and on a map no door leads to.
    #[test]
    fn the_on_demand_lookup_agrees_with_the_startup_index() {
        // Arrange: two doors into a dungeon and two into a continent, deliberately ordered so the
        // higher id is the *less* gated one — the pair that would diverge if either walk stopped
        // at the first candidate instead of running the ladder.
        let triggers = HashMap::from([
            (1, trigger(409, 60, 1.0)),
            (2, trigger(409, 0, 2.0)),
            (3, trigger(0, 60, 3.0)),
            (4, trigger(0, 0, 4.0)),
        ]);
        let instanceable = |map: u32| map != 0;
        let index = map_entrance_triggers(&triggers, instanceable);

        // Act / Assert: same winner per map, and both agree that nothing leads to map 30.
        for map in [409, 0] {
            assert_eq!(
                map_entrance_trigger(&triggers, map, instanceable(map)).map(|at| at.target),
                index.get(&map).map(|at| at.target),
                "the two forms disagree about map {map}"
            );
        }
        assert!(map_entrance_trigger(&triggers, 30, true).is_none());
        assert!(!index.contains_key(&30));
    }

    #[test]
    fn each_destination_map_is_indexed_independently() {
        // Arrange / Act: triggers into three different maps.
        let (into_scholo, into_brd, into_continent) = (
            trigger(289, 0, 1.0),
            trigger(230, 0, 2.0),
            trigger(0, 0, 3.0),
        );
        let triggers = HashMap::from([
            (1, into_scholo.clone()),
            (2, into_brd.clone()),
            (3, into_continent.clone()),
        ]);
        let entrances = map_entrance_triggers(&triggers, |map| map != 0);

        // Assert
        assert_eq!(entrances.len(), 3);
        assert_eq!(
            entrances.get(&289).map(|at| at.target),
            Some(into_scholo.target)
        );
        assert_eq!(
            entrances.get(&230).map(|at| at.target),
            Some(into_brd.target)
        );
        assert_eq!(
            entrances.get(&0).map(|at| at.target),
            Some(into_continent.target)
        );
    }

    #[test]
    fn a_map_no_trigger_leads_into_has_no_entrance() {
        // Arrange / Act / Assert: the login path must fall back rather than relocate blindly.
        let triggers = HashMap::from([(1, trigger(33, 0, 1.0))]);
        assert!(!map_entrance_triggers(&triggers, |_| true).contains_key(&409));
    }

    /// Scholomance (map 289), exiting to Eastern Kingdoms (map 0).
    fn scholomance() -> HashMap<u32, super::super::InstanceTemplate> {
        HashMap::from([(
            289,
            super::super::InstanceTemplate {
                parent: 0,
                level_min: 0,
                level_max: 0,
                max_players: 5,
                reset_delay: 0,
                ghost_entrance: Position {
                    map: 0,
                    zone: 0,
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                    orientation: 0.0,
                },
            },
        )])
    }

    #[test]
    fn the_exit_portal_inside_the_instance_wins_over_one_standing_elsewhere() {
        // Arrange: two triggers land on the entrance map. Trigger 1 stands out on the continent and
        // is ungated; trigger 2 stands INSIDE Scholomance and is level-gated. Upstream's first pass
        // only sees triggers on the instance's own map, so the gated one wins despite being worse.
        let inside = trigger(0, 60, 2.0);
        let triggers = HashMap::from([(1, trigger(0, 0, 1.0)), (2, inside.clone())]);

        // Act
        let exits = go_back_triggers(&triggers, &scholomance(), |id| {
            if id == 2 { Some(289) } else { Some(0) }
        });

        // Assert
        assert_eq!(exits.get(&289).map(|at| at.target), Some(inside.target));
    }

    #[test]
    fn with_no_trigger_inside_the_least_gated_one_landing_on_the_entrance_map_is_taken() {
        // Arrange: neither trigger stands inside the instance, so the second pass runs and keeps the
        // least-gated candidate (upstream returns on the first `IsMinimal` one it reaches).
        let ungated = trigger(0, 0, 1.0);
        let triggers = HashMap::from([(1, trigger(0, 60, 2.0)), (2, ungated.clone())]);

        // Act
        let exits = go_back_triggers(&triggers, &scholomance(), |_| Some(0));

        // Assert
        assert_eq!(exits.get(&289).map(|at| at.target), Some(ungated.target));
    }

    #[test]
    fn an_instance_whose_entrance_map_no_trigger_reaches_has_no_way_back() {
        // Arrange / Act: every trigger lands on map 1, but Scholomance exits to map 0.
        let triggers = HashMap::from([(1, trigger(1, 0, 1.0))]);
        let exits = go_back_triggers(&triggers, &scholomance(), |_| Some(289));

        // Assert: absent, so the caller falls through to the homebind rung rather than teleporting
        // the player somewhere arbitrary.
        assert!(exits.is_empty());
    }
}
