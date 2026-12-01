//! The playerbot `World` seam — the host-agnostic contract the behaviour-tree
//! AI (`playerbot`) talks to, plus the plain-old-data types and owned-list
//! return type that cross it.
//!
//! This is the lightweight boundary crate of the playerbot subsystem (the
//! project's Rust port of the cmangos bots — see `docs/porting/PLAYERBOTS.md`).
//! It is pure Rust with no host dependency: the POD types live in [`pod`], the
//! owned list is a safe `Box<[T]>` wrapper ([`owned`]), and the production
//! `World` impl lives in `playerbot-host` over the map's own state.
//! `world-core` depends only on *this* crate, never on the AI above it.
//!
//! Built up incrementally: this revision lands the foundation
//! (`pod` / `ids` / `owned`); the `World` trait, `MockWorld`, and the cold-path
//! `*_world` seams follow.

pub mod ahbot_store;
pub mod chase;
pub mod ids;
pub mod item_world;
pub mod login_world;
#[cfg(any(test, feature = "mock"))]
pub mod mock;
pub mod movement;
pub mod owned;
pub mod pod;
pub mod random_factory_world;
pub mod random_mgr_world;
pub mod world;
pub mod zone_team;

pub use ahbot_store::{AhbotCategoryRow, AhbotHistoryRow, AhbotStore, won};
pub use chase::{CONTACT_DISTANCE, ChasePlan, MELEE_CHASE_MAX_DIST, plan_chase};
pub use ids::{BotRole, ItemId, RaidSlot, SkillId, SpellId, TalentId};
pub use item_world::{ItemWorld, QuestStatus, TalentTabInfo};
pub use login_world::{GroupNeedOrder, HolderState, LoginSpot, LoginWorld, TownAnchor, WildSpot};
#[cfg(feature = "bot-debug")]
pub use movement::{ArbiterLogEntry, ArbiterOutcome};
pub use movement::{MoveClass, MoveGoal, MoveRequest, MovementArbiter};
pub use owned::{
    AuraList, BotSpellList, GatherableList, InventoryList, OwnedCString, OwnedList, QuestLog,
    ReputationList, SkillList, TalentList, TaxiNodeList, ThreatList, TravelDestList, UnitList,
};
pub use pod::*;
pub use random_factory_world::{
    BotDeleteEvent, CharAppearance, CharacterAccount, CreateParams, NamePoolRow, PlayerSnapshot,
    RandomFactoryWorld,
};
pub use random_mgr_world::{
    AhListingRow, AhMirrorRow, AhbotBid, AhbotMail, AhbotPost, BgQueueEntry, BotStatsFlags,
    BotStatsSnapshotRow, EventRow, LfgQueueEntry, NamedLocationRow, RandomMgrWorld,
    RealPlayerLevel, TeleportRow, WorldDiffSample,
};
pub use world::{BotNotice, BotNoticeKind, FollowAim, GuildSummary, World};
pub use zone_team::ZoneTeam;

#[cfg(any(test, feature = "mock"))]
pub use ahbot_store::MockAhbotStore;
#[cfg(any(test, feature = "mock"))]
pub use item_world::{MockItemEvent, MockItemWorld};
#[cfg(any(test, feature = "mock"))]
pub use login_world::{MockLoginEvent, MockLoginWorld};
#[cfg(any(test, feature = "mock"))]
pub use mock::{MockBot, MockEvent, MockState, MockUnit, MockWorld, MockWorldBuilder, PetCreature};
#[cfg(any(test, feature = "mock"))]
pub use random_factory_world::{MockRandomFactoryEvent, MockRandomFactoryWorld};
#[cfg(any(test, feature = "mock"))]
pub use random_mgr_world::{MockRandomMgrEvent, MockRandomMgrWorld};
