//! Script grid searches reach as far as their own radius, not the map's visibility.
//!
//! Upstream's script searchers (`GetClosestCreatureWithEntry`, `GetCreatureListWithEntryInGrid`,
//! `GetClosestGameObjectWithEntry`, `GetGameObjectListWithEntryInGrid`, …) all run
//! `Cell::VisitGridObjects(source, searcher, maxSearchRange)`, and `Cell::Visit` sizes the cell
//! area it walks by that radius. A 200-yard necropolis lookup or the Pallid Horror's 533-yard
//! sweep therefore sees everything inside its circle, however small the map's visibility is.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/include/sc_grid_searchers.cpp` +
//! classic/src/game/Grids/CellImpl.h `Cell::Visit(…, radius)`

use shared::ObjectGuid;

use super::ScriptCtx;
use super::harness::TestMap;
use crate::entities::Entity;

/// Further than any visibility cell walk reaches (the fixture's continent visibility is one
/// 66-yard cell; even production's widest is 3 cells, at most ~267 yards from the searcher).
const FAR: f32 = 280.0;
/// A script search radius wide enough to cover [`FAR`].
const WIDE: f32 = 300.0;
const ENTRY: u32 = 16_394;

fn searcher_and_far_creature(fixture: &mut TestMap, health: u32) -> (ObjectGuid, ObjectGuid) {
    let me = fixture.spawn_creature(|c| c.entry = 1);
    let far = fixture.spawn_creature(|c| {
        c.entry = ENTRY;
        c.position.x = FAR;
        c.health = health;
    });
    (me, far)
}

#[tokio::test]
async fn a_wide_creature_search_reaches_past_the_visibility_cells() {
    let mut fixture = TestMap::new();
    let (me, far) = searcher_and_far_creature(&mut fixture, 100);
    let ctx = ScriptCtx::new(fixture.map(), me);
    assert_eq!(ctx.nearest_creature(ENTRY, WIDE), Some(far));
    assert_eq!(ctx.creatures_near(ENTRY, WIDE), vec![far]);
    assert_eq!(ctx.nearest_creature_to(me, ENTRY, WIDE), Some(far));
    // And the radius still bounds it.
    assert_eq!(ctx.nearest_creature(ENTRY, FAR - 1.0), None);
}

#[tokio::test]
async fn a_wide_dead_creature_search_reaches_past_the_visibility_cells() {
    let mut fixture = TestMap::new();
    let (me, far) = searcher_and_far_creature(&mut fixture, 0);
    let ctx = ScriptCtx::new(fixture.map(), me);
    assert_eq!(ctx.nearest_dead_creature(ENTRY, WIDE), Some(far));
}

#[tokio::test]
async fn a_wide_friendly_search_reaches_past_the_visibility_cells() {
    let mut fixture = TestMap::new();
    let me = fixture.spawn_creature(|c| c.entry = 1);
    let wounded = fixture.spawn_creature(|c| {
        c.entry = ENTRY;
        c.position.x = FAR;
        c.health = c.max_health / 2;
    });
    let ctx = ScriptCtx::new(fixture.map(), me);
    assert_eq!(ctx.lowest_hp_friendly(WIDE), Some(wounded));
}

#[tokio::test]
async fn a_wide_gameobject_search_reaches_past_the_visibility_cells() {
    let mut fixture = TestMap::new();
    let me = fixture.spawn_creature(|c| c.entry = 1);
    let far = fixture.spawn_gameobject(|go| {
        go.entry = ENTRY;
        go.position.x = FAR;
    });
    let mut ctx = ScriptCtx::new(fixture.map(), me);
    assert_eq!(ctx.nearest_gameobject_guid(ENTRY, WIDE), Some(far));
    assert!(ctx.nearest_gameobject(ENTRY, WIDE).is_some());
    ctx.despawn_gameobjects_near_unit(me, ENTRY, WIDE);
    assert!(
        fixture.map().sim.map.get(far).is_none(),
        "the far object is taken down"
    );
}

#[test]
fn entities_within_covers_its_whole_circle() {
    let mut map = crate::maps::Map::with_visibility(0, 1);
    let mut far = crate::entities::Creature::test_dummy();
    let origin = far.position;
    far.position.x = origin.x + FAR;
    far.position.y = origin.y - FAR / 4.0;
    let guid = far.guid;
    map.add(Entity::Creature(far));
    assert!(
        map.entities_near(&origin).iter().all(|e| e.guid() != guid),
        "the visibility walk does not reach it"
    );
    assert!(
        map.entities_within(&origin, WIDE)
            .iter()
            .any(|e| e.guid() == guid)
    );
}
