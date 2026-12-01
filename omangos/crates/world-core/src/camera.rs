//! Player camera / farsight: the binding from a player to the world object it currently *sees
//! from*. While a binding is active the player's visibility is computed from the viewpoint's
//! position rather than the player's own, and `PLAYER_FARSIGHT` carries the viewpoint's guid so
//! the 1.12.1 client centres its world on that object.
//!
//! The client only accepts a unit or a dynamic object as a viewpoint (`TYPEMASK_DYNAMICOBJECT |
//! TYPEMASK_UNIT`); a creature (which is a unit) is the common case — a Sentry Totem, a scrying
//! creature, the target of a Bind/Far Sight aura.
//!
//! Only the binding *state* and the `PLAYER_FARSIGHT` field builder live here; the wiring that
//! reacts to the binding (visibility origin switch, the active-object registration, the `SetView`/
//! `ResetView` entry points and their triggers) lives on `MapState` in `world.rs`, next to the
//! visibility refresh it drives.
//!
//! upstream: classic/src/game/Entities/Camera.{h,cpp} (`Camera`/`ViewPoint`, `Camera::SetView` /
//! `ResetView`, the `PLAYER_FARSIGHT` write, `UpdateVisibilityForOwner` keying on `m_source`).

use std::collections::HashMap;

use shared::ObjectGuid;

use crate::update;

/// Every active farsight binding on the map: a player guid → the world object it currently sees
/// from. Absence means the player views from itself (the default); a player is inserted only while
/// a viewpoint is bound, and removed on reset — so the map doubles as "who has an active camera".
///
/// upstream: the set of `Camera`s whose `m_source != &m_owner` (a `Camera` exists per `Player`,
/// but only a non-self `m_source` changes any behaviour).
#[derive(Debug, Default)]
pub struct Cameras {
    /// player → viewpoint object guid. Only non-self viewpoints are stored.
    bindings: HashMap<ObjectGuid, ObjectGuid>,
}

impl Cameras {
    /// The viewpoint a player currently sees from, if any. `None` means the player views from its
    /// own position (the default). upstream: `Camera::GetBody()` differing from the owner.
    #[must_use]
    pub fn viewpoint(&self, player: ObjectGuid) -> Option<ObjectGuid> {
        self.bindings.get(&player).copied()
    }

    /// Whether any active binding targets `object` — used to drive the active-object lifecycle and
    /// to find the cameras to reset when a viewpoint leaves the world.
    /// upstream: `ViewPoint::hasViewers()`.
    #[must_use]
    pub fn is_viewpoint(&self, object: ObjectGuid) -> bool {
        self.bindings.values().any(|&v| v == object)
    }

    /// Every player currently viewing from `object`. upstream: the `ViewPoint::m_cameras` list
    /// walked by `CameraCall` when the viewpoint changes state.
    pub fn viewers_of(&self, object: ObjectGuid) -> impl Iterator<Item = ObjectGuid> + '_ {
        self.bindings
            .iter()
            .filter(move |&(_, &v)| v == object)
            .map(|(&player, _)| player)
    }

    /// Binds `player`'s view to `viewpoint`, returning the previously bound viewpoint (if the
    /// player was already looking through something else). upstream: `Camera::SetView` replacing
    /// `m_source`.
    pub fn bind(&mut self, player: ObjectGuid, viewpoint: ObjectGuid) -> Option<ObjectGuid> {
        self.bindings.insert(player, viewpoint)
    }

    /// Resets `player`'s view to itself, returning the viewpoint it was bound to (if any).
    /// upstream: `Camera::ResetView` (`SetView(&m_owner)`).
    pub fn reset(&mut self, player: ObjectGuid) -> Option<ObjectGuid> {
        self.bindings.remove(&player)
    }
}

/// A partial player update writing `PLAYER_FARSIGHT` to `viewpoint` — or to a zero guid when
/// `viewpoint` is `None` (reset to self). The 1.12.1 client reads this field to decide where to
/// centre its camera. upstream: `Camera::SetView`'s `SetGuidValue(PLAYER_FARSIGHT, …)`.
#[must_use]
pub fn farsight_field_update(
    player: ObjectGuid,
    viewpoint: Option<ObjectGuid>,
) -> (wire::ServerOpcode, Vec<u8>) {
    update::farsight_update(player, viewpoint.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(n: u32) -> ObjectGuid {
        ObjectGuid::from_raw(0xF130_0000_0000_0000 | u64::from(n))
    }

    fn creature(n: u32) -> ObjectGuid {
        ObjectGuid::from_raw(0xF130_0000_0000_0000 | (u64::from(n) << 8))
    }

    #[test]
    fn a_fresh_player_views_from_itself() {
        let cameras = Cameras::default();

        assert_eq!(cameras.viewpoint(player(1)), None);
    }

    #[test]
    fn binding_records_the_viewpoint() {
        let mut cameras = Cameras::default();

        let prior = cameras.bind(player(1), creature(7));

        assert_eq!(prior, None);
        assert_eq!(cameras.viewpoint(player(1)), Some(creature(7)));
        assert!(cameras.is_viewpoint(creature(7)));
    }

    #[test]
    fn rebinding_returns_the_prior_viewpoint() {
        let mut cameras = Cameras::default();
        cameras.bind(player(1), creature(7));

        let prior = cameras.bind(player(1), creature(8));

        assert_eq!(prior, Some(creature(7)));
        assert_eq!(cameras.viewpoint(player(1)), Some(creature(8)));
        assert!(!cameras.is_viewpoint(creature(7)));
    }

    #[test]
    fn reset_clears_the_binding() {
        let mut cameras = Cameras::default();
        cameras.bind(player(1), creature(7));

        let prior = cameras.reset(player(1));

        assert_eq!(prior, Some(creature(7)));
        assert_eq!(cameras.viewpoint(player(1)), None);
        assert!(!cameras.is_viewpoint(creature(7)));
    }

    #[test]
    fn viewers_of_lists_every_player_on_a_shared_viewpoint() {
        let mut cameras = Cameras::default();
        cameras.bind(player(1), creature(7));
        cameras.bind(player(2), creature(7));
        cameras.bind(player(3), creature(8));

        let mut viewers: Vec<ObjectGuid> = cameras.viewers_of(creature(7)).collect();
        viewers.sort_by_key(|g| g.raw());

        assert_eq!(viewers, vec![player(1), player(2)]);
    }

    /// The visibility-origin selection `MapState::refresh` makes: the bound viewpoint while a camera
    /// is active, the observer itself otherwise (and again after a detach).
    fn visibility_origin(cameras: &Cameras, observer: ObjectGuid) -> ObjectGuid {
        cameras.viewpoint(observer).unwrap_or(observer)
    }

    #[test]
    fn visibility_origin_is_the_viewpoint_while_bound_and_the_observer_after_detach() {
        let mut cameras = Cameras::default();
        let observer = player(1);
        let viewpoint = creature(7);

        // No binding: the origin is the observer's own body.
        assert_eq!(visibility_origin(&cameras, observer), observer);

        // Bound: the origin switches to the viewpoint.
        cameras.bind(observer, viewpoint);
        assert_eq!(visibility_origin(&cameras, observer), viewpoint);

        // Detached: the origin returns to the observer.
        cameras.reset(observer);
        assert_eq!(visibility_origin(&cameras, observer), observer);
    }
}
