//! Client-visible dynamic objects: the `TYPEID_DYNAMICOBJECT` world objects the 1.12.1 client
//! renders for a persistent area aura's ground circle (Blizzard, Rain of Fire, …) and for a
//! far-sight spell's viewpoint focus.
//!
//! A [`DynObject`] is not an [`Entity`](crate::entities) — it has no AI, no movement and never
//! enters the creature/gameobject grid. It is a pure visual/viewpoint anchor: a position, a radius,
//! the owning caster and the originating spell. Its server-side behaviour (the per-tick damage of a
//! persistent area, the camera binding of a far-sight) is owned elsewhere (the `persistent_areas`
//! ticker, the [`camera`](crate::camera) bindings); this registry exists only so the visibility
//! refresh can build a `CREATE_OBJECT2` for it and tear it down with a `SMSG_DESTROY_OBJECT`.
//!
//! upstream: classic/src/game/Entities/DynamicObject.{h,cpp} (`DynamicObject` as a `WorldObject` that
//! is sent through `CreateObject` and added to the visibility grid).

use std::collections::HashMap;

use shared::ObjectGuid;

use crate::entities::Position;

/// One client-visible dynamic object: everything the create-block needs, plus the ground point the
/// visibility refresh measures range from. upstream: the `DYNAMICOBJECT_*` update fields +
/// `DynamicObject`'s relocated `WorldObject` position.
#[derive(Debug, Clone)]
pub struct DynObject {
    /// The unit that cast the spell — `DYNAMICOBJECT_CASTER`. upstream: `SetCasterGuid`.
    pub caster: ObjectGuid,
    /// The originating spell — `OBJECT_FIELD_ENTRY` and `DYNAMICOBJECT_SPELLID`. upstream:
    /// `SetEntry(spellId)` + `SetUInt32Value(DYNAMICOBJECT_SPELLID, …)`.
    pub spell: u32,
    /// The `DYNAMICOBJECT_BYTES` byte-0 type (`DynamicObjectType`): an area-spell circle or a
    /// far-sight focus. upstream: `SetByteValue(DYNAMICOBJECT_BYTES, 0, type)`.
    pub type_byte: u8,
    /// The visual's reach — `DYNAMICOBJECT_RADIUS` (0 for a far-sight focus). upstream: `m_radius`.
    pub radius: f32,
    /// The world point the object is anchored at — `DYNAMICOBJECT_POS_*` and the create's movement
    /// block. upstream: the `Relocate`d `WorldObject` position.
    pub position: Position,
}

/// Every client-visible dynamic object on the map, keyed by its `HIGHGUID_DYNAMICOBJECT` guid — the
/// same guid the owning subsystem (persistent area or far-sight) uses, so a single insert/remove
/// keeps the server-side state and the client visual in lock-step.
///
/// upstream: the union of every caster's `m_dynObjGUIDs`, walked by the visibility updater.
#[derive(Debug, Default)]
pub struct DynObjects {
    objects: HashMap<ObjectGuid, DynObject>,
}

impl DynObjects {
    /// Registers a client-visible dynamic object under `guid` (replacing any prior one on the same
    /// guid). upstream: `Unit::AddDynObject` + `Map::Add(dynObj)`.
    pub fn insert(&mut self, guid: ObjectGuid, object: DynObject) {
        self.objects.insert(guid, object);
    }

    /// Removes the dynamic object `guid`, returning it if it was present. upstream:
    /// `DynamicObject::Delete` / `Unit::RemoveDynObjectWithGUID`.
    pub fn remove(&mut self, guid: ObjectGuid) -> Option<DynObject> {
        self.objects.remove(&guid)
    }

    /// The dynamic object `guid`, if present.
    #[must_use]
    pub fn get(&self, guid: ObjectGuid) -> Option<&DynObject> {
        self.objects.get(&guid)
    }

    /// Number of live dynamic objects on the map — the inspection census reads it for
    /// [`MapDetail::dynobject_count`](crate::inspect::MapDetail).
    #[cfg(feature = "inspect")]
    #[must_use]
    pub fn count(&self) -> usize {
        self.objects.len()
    }

    /// The ground position of `guid`, if it is a live dynamic object — the visibility origin when a
    /// far-sight camera is bound to it. upstream: the viewpoint's `GetPosition`.
    #[must_use]
    pub fn position(&self, guid: ObjectGuid) -> Option<Position> {
        self.objects.get(&guid).map(|object| object.position)
    }

    /// Every dynamic object guid whose anchor is within `range` (2D) of `at`, for the visibility
    /// refresh's nearby-object scan. upstream: the grid cell visit that finds dynobjects near a
    /// player.
    pub fn near<'a>(
        &'a self,
        at: &'a Position,
        range: f32,
    ) -> impl Iterator<Item = ObjectGuid> + 'a {
        self.objects.iter().filter_map(move |(&guid, object)| {
            let dx = object.position.x - at.x;
            let dy = object.position.y - at.y;
            (dx.mul_add(dx, dy * dy) <= range * range).then_some(guid)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32) -> Position {
        Position {
            map: 0,
            zone: 0,
            x,
            y,
            z: 0.0,
            orientation: 0.0,
        }
    }

    fn guid(n: u32) -> ObjectGuid {
        ObjectGuid::from_high_counter(shared::HighGuid::DynamicObject, n)
    }

    fn object(position: Position) -> DynObject {
        DynObject {
            caster: ObjectGuid::from_raw(0x42),
            spell: 10185,
            type_byte: 1,
            radius: 8.0,
            position,
        }
    }

    #[test]
    fn insert_then_remove_round_trips_the_object() {
        let mut objects = DynObjects::default();

        objects.insert(guid(1), object(at(0.0, 0.0)));
        let removed = objects.remove(guid(1));

        assert!(removed.is_some());
        assert!(objects.get(guid(1)).is_none());
    }

    #[test]
    fn near_returns_only_objects_inside_the_range() {
        let mut objects = DynObjects::default();
        objects.insert(guid(1), object(at(0.0, 0.0)));
        objects.insert(guid(2), object(at(50.0, 0.0)));

        let mut found: Vec<ObjectGuid> = objects.near(&at(0.0, 0.0), 10.0).collect();
        found.sort_by_key(|guid| guid.raw());

        assert_eq!(found, vec![guid(1)]);
    }

    #[test]
    fn position_reports_the_anchor_of_a_live_object() {
        let mut objects = DynObjects::default();
        objects.insert(guid(1), object(at(3.0, 4.0)));

        let position = objects.position(guid(1)).expect("a live object");

        assert_eq!((position.x, position.y), (3.0, 4.0));
        assert!(objects.position(guid(2)).is_none());
    }
}
