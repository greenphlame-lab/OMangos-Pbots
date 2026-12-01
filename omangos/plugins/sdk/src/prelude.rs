//! The one import a plugin author needs: `use mangos_plugin_sdk::prelude::*;`.
//!
//! Re-exports the programming model (`Script`, the event contexts, the `Player` proxy), the
//! contract value types authors touch, the typed domain enums, and the `host` module. Authors
//! should not reach into the raw `mangos::scripting::*` binding modules.
//!
//! Grows as the SDK does: the `Item` proxy, the `GossipMenu` builder, `Persisted<T>`, and the
//! `#[plugin]` macro join this prelude as they land.

pub use crate::ctx::{EventCtx, GossipCtx};
pub use crate::enums::{Class, Icon, Race, Slot, Team};
pub use crate::gossip::GossipMenu;
pub use crate::host_ext::player_by_guid;
pub use crate::install::InstallCtx;
pub use crate::item::Item;
pub use crate::player::Player;
pub use crate::script::Script;
pub use mangos_plugin_macro::plugin;

// Lifecycle/installer contract types authors use inside `on_install`.
pub use crate::mangos::scripting::lifecycle::{CreatureTemplate, IdKind, InstallError, SqlValue};

// Contract value types authors pass or receive directly.
pub use crate::mangos::scripting::game_types::{GossipSource, Position, Stale};

// The reason/gate enums the hooks carry — matched on inside `on_give_xp`, `on_can_resurrect`, and
// friends, so they belong in the one import a plugin author needs.
pub use crate::mangos::scripting::game_types::{
    AddonChannel, AuctionAction, ChatKind, DeathCause, DuelEndType, HonorSource, MoneySource,
    QuestStatusChange, ReputationSource, ResurrectMethod, SkillSource, TradeStage, XpSource,
};

// Leveled logging to the server log, reached as `log::info(...)`, `log::warn(...)`, etc.
pub use crate::log;

// Host imports, reached as `host::get_core_expansion()`. Prefer the `log` module over the raw
// `host::log(level, msg)`.
pub use crate::mangos::scripting::host;

// Durable plugin state, reached as `state::persisted::<T>(key)` (plugin-scoped → stays free).
pub use crate::state;

// Operator-editable settings: `setting::flag("k")` / `number` / `text` / `list` at runtime, and the
// `Setting::flag(..)` builders for the `declare_setting` calls in `on_install`.
pub use crate::setting;
pub use crate::setting::Setting;
