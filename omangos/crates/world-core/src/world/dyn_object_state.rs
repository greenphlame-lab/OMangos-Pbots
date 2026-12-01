//! Per-map dynamic-object state, extracted from [`MapState`](super::MapState).
//!
//! The dynamic-object trio a map tracks — live persistent-area ground auras, the client-visible
//! dynamic objects (their ground-circle visuals + far-sight focuses), and the far-sight viewpoints —
//! grouped into one owned sub-struct. Pure data grouping; the dynobject tick and visibility refresh
//! stay on `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use shared::ObjectGuid;

use super::PersistentArea;
use super::cast_state::FarsightFocus;
use crate::dynobject;

/// A map's dynamic-object state.
#[derive(Default)]
pub(crate) struct DynObjectState {
    /// Live `SPELL_EFFECT_PERSISTENT_AREA_AURA` ground effects (Blizzard, Rain of Fire, Hurricane,
    /// Flare …), keyed by the synthetic dynobject guid. upstream: a caster's `m_dynObjGUIDs` set of
    /// `DynamicObject`s.
    pub(crate) persistent: HashMap<ObjectGuid, PersistentArea>,
    /// Client-visible dynamic objects (`TYPEID_DYNAMICOBJECT`): the ground-circle visual of every
    /// live persistent area aura plus each far-sight focus, keyed by the same `HIGHGUID_DYNAMICOBJECT`
    /// guid their server-side state uses. The visibility refresh builds a `CREATE_OBJECT2` from these
    /// and destroys them when they leave range or are torn down. upstream: the casters' `DynamicObject`s
    /// sent through `CreateObject` and added to the grid.
    pub(crate) objects: dynobject::DynObjects,
    /// Live `SPELL_EFFECT_ADD_FARSIGHT` viewpoints: the far-sight dynobject guid → its caster and
    /// expiry. Each entry has a matching [`objects`](Self::objects) visual and a `camera` binding; on
    /// expiry the binding resets and the visual is destroyed. upstream: the `DynamicObject` a
    /// far-sight spell creates, whose `m_aliveTime` drives `DynamicObject::Update`'s self-deletion.
    pub(crate) farsight: HashMap<ObjectGuid, FarsightFocus>,
}
