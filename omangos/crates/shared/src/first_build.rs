//! The first build a never-levelled random bot is given when the population model logs it in for
//! a place (design §16 D21): the level of that place, and, for a group need, a talent tab that
//! plays the role asked for.
//!
//! The login manager decides it while the bot is still offline and leaves it in the random-bot KV
//! (`vanilla.ai_playerbot_random_bots`, owner 0) under these keys, each with a short TTL. Once the
//! bot is in the world, the random-bot manager's first randomize builds it at the pinned level
//! (`RandomPlayerbotMgr::RandomizeFirst`'s level, chosen instead of rolled) and the factory's spec
//! pick takes the pinned tab (`PlayerbotFactory::InitTalentsTree`'s `specNo`, chosen instead of
//! rolled). Both read the database directly, so the pin reaches them whichever thread wrote it.
//! A bot with a level history never gets a pin: it is placed where it fits, never re-levelled.
//!
//! These live in `shared` because the three readers sit on both sides of the workspace:
//! `playerbot` (the planner), `playerbot-host` (the randomize dispatch) and `world-core` (the spec
//! pick).

/// KV key: the level a never-levelled bot's first randomize builds it at.
pub const FIRST_LEVEL_KEY: &str = "first_level";

/// KV key: the talent tab (stored as tab + 1, like `specNo`) its first full factory pass takes.
pub const FIRST_SPEC_KEY: &str = "first_spec";

/// How long (seconds) a pin stays valid: long enough for the holder load, the login and the first
/// randomize; short enough that a pin whose login never happened does not reach a later one.
pub const FIRST_BUILD_TTL_SECS: i32 = 900;
