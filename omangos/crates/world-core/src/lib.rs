//! The vanilla (1.12.1) gameplay core.
//!
//! This is the cohesive entity graph the world server drives: live [`entities`] (the player and, later,
//! creatures/objects), the map-owned state that holds them, and the in-world session plumbing. It is
//! one crate because the entity graph is mutually referential and Rust forbids crate cycles.
//!
//! Concurrency follows ADR 0001: each map owns its entities on a single task (deterministic, no locks),
//! sessions route packets to the owning map over channels, and cross-map concerns are channel-addressed
//! services. See `docs/adr/0001-world-core-enter-world-architecture.md`.
//!
//! # Start here
//!
//! One packet's journey, and the files that matter:
//!
//! ```text
//! client packet
//!   -> bin/vanilla-world/src/server.rs   decode + dispatch: every CMSG_* arm lives here
//!   -> WorldHandle / MapHandle           channel to the map that owns the player (ADR 0001)
//!   -> world.rs  run_map                 that map's task mutates its MapState, no locks
//!   -> Outgoing                          queued back onto the session's own channel
//! ```
//!
//! Gameplay *rules* live in this crate's top-level modules ([`spells`], [`combat`], [`loot`], ...).
//! Live per-map *state* lives in the `world/` submodules, which are private and so do not appear in
//! these docs — the [`world`] module doc is their index.
//!
//! # Where do I look?
//!
//! Phrased the way a bug report is. Paths are relative to `crates/world-core/src/`.
//!
//! | Symptom | Look in |
//! |---|---|
//! | spell does nothing, wrong effect, wrong cost | `spells.rs`, `world/cast_state.rs`, `world/spell_math.rs` |
//! | spell "out of range" or fires at the wrong spot | `world/spell_range.rs`, `world/caster_relative_dest.rs`, `world/aoe_leeway.rs` |
//! | buff/debuff duration, stacking or tick is wrong | `auras.rs`, `world/aura_state.rs` |
//! | cooldown or global cooldown is wrong | `world/cooldown_state.rs` |
//! | talent will not learn, wrong rank | `world/talent.rs` |
//! | melee misses, dodges, crits or glances too often | `combat.rs`, `world/combat_math.rs`, `world/weapon_skill.rs` |
//! | mob will not aggro, drops combat, picks the wrong target | `ai.rs`, `world/threat_state.rs`, `world/melee_state.rs`, `world/combat_ai_state.rs` |
//! | mob will not path, walks through walls, never evades | `motion.rs`, `world/motion_state.rs`, and the `nav` crate |
//! | teleport, zone-in or hearthstone lands wrong | `world/worldport.rs`, `world/far_teleport.rs`, `world/homebind.rs` |
//! | flight path, boat or zeppelin | `taxi.rs`, `transports.rs`, `world/taxi_state.rs`, `world/transport_state.rs` |
//! | loot table wrong, roll stuck, skinning/mining fails | `loot.rs`, `world/loot_state.rs`, `world/gather_skill.rs` |
//! | quest will not offer or turn in | `quests.rs`, `conditions.rs`, `world/questgiver_ops.rs` |
//! | item will not equip, bag/bank slot, durability | `items.rs`, `inventory.rs`, `world/item_helpers.rs` |
//! | vendor, buyback or trainer list is wrong | `npc.rs`, `world/trainer_ops.rs`, `world/buyback_state.rs` |
//! | gossip menu shows the wrong options | `world/gossip_state.rs` |
//! | mail, auction house or player trade | `mail.rs`, `auction.rs`, `trade.rs`, `world/mail_ops.rs`, `world/auction_state.rs`, `world/trade_ops.rs` |
//! | group/raid membership, loot method, party frames | `groups.rs`, `world/group_state.rs` |
//! | guild roster, ranks, charter | `guilds.rs`, `petition.rs`, `world/guild_state.rs`, `world/petition_ops.rs` |
//! | chat, channels, whispers, emotes | `chat.rs`, `channels.rs`, `world/chat_state.rs`, `world/social_state.rs` |
//! | a GM `.command` is missing or misbehaves | `commands.rs` — `docs/gm-commands.md` is generated from it, so run `just docgen` after editing |
//! | creature/object will not spawn, respawn timer wrong | `spawn_groups.rs`, `pools.rs`, `world/respawn_state.rs`, `world/spawn_registry.rs` |
//! | boss encounter or instance script misbehaves | the `content` crate, `encounters.rs`, `world/script_state.rs`, `dbscripts.rs` |
//! | instance lockout, raid reset, saved instance | `world/instance.rs`, `world/raid_reset.rs` |
//! | battleground scoring, honor, PvP flagging | `bg.rs`, `bg_wsg.rs`, `bg_ab.rs`, `bg_av.rs`, `honor.rs`, `outdoor_pvp.rs`, `world/battlegrounds.rs` |
//! | pet, charm or summon behaves wrong | `pets.rs`, `world/pet_ops.rs`, `world/pet_stable.rs`, `world/summon_state.rs` |
//! | weather, day/night, seasonal world event | `weather.rs`, `game_events.rs`, `environment.rs`, `world/game_event_state.rs` |
//! | death, corpse, resurrection, graveyard | `world/corpse_state.rs`, `world/resurrect_ops.rs` |
//! | XP, reputation or skill-up is wrong | `entities/player/`, `world/reputation_state.rs`, `world/tradeskill_state.rs` |
//! | a player or creature is invisible to others | `maps.rs` (the visibility grid), `update.rs` |
//! | a bot stands still or does the wrong thing | the `playerbot` crate — start at its crate doc |
//! | a plugin hook never fires | `plugins.rs`, `hooks.rs`, and `docs/plugin-api.md` |
//!
//! # The four kinds of module
//!
//! Names carry meaning here, which is most of the navigation:
//!
//! - **`foo.rs` at the crate root** — the pure *rules*, independent of live state: what a spell
//!   costs, what a hit rolls, what a loot table contains. Unit-testable on their own.
//! - **`world/foo_state.rs`** — a field group owned by `MapState`, holding one subsystem's live
//!   per-map data (`loot_state`, `aura_state`, `group_state`, ...).
//! - **`world/foo_ops.rs`** — the opcode handlers for one subsystem, as free functions over
//!   `&mut MapState` (`mail_ops`, `questgiver_ops`, `trade_ops`, ...).
//! - **`world/foo_math.rs`** — pure predicates and formulas, no state at all (`spell_math`,
//!   `combat_math`, `movement_math`).
//!
//! Everything else in `world/` is one self-contained concern named after it (`instance`,
//! `continent`, `homebind`, `daze`, `talent`, `worldport`).
//!
//! # Worked example: chasing one bug
//!
//! ```text
//! Bug report: "the slow from a frost spell wears off early"
//!
//! 1. find the spell      rg -n 'Frost Nova' crates/world-core/src crates/content/src
//!                        (or search vanilla.spell_template by id -- spell data is DB, not DBC)
//! 2. the effect handler  crates/world-core/src/spells.rs   -- what the cast applies
//! 3. the live aura       crates/world-core/src/world/aura_state.rs   -- duration, refresh, stacking
//! 4. what upstream does  rg 'upstream:.*SpellAuras' crates/world-core/src
//!                        then read that C++ symbol in the reference checkout -- it is the oracle
//! 5. pin the fix         add a case to the `#[cfg(test)] mod tests` in the file you changed
//! 6. before you push     just check
//! ```
//!
//! # Finding the C++ original
//!
//! Every non-trivial ported item carries an `upstream:` tag naming the CMaNGOS symbol it came from,
//! so the C++ is always one grep away:
//!
//! ```text
//! rg 'upstream:.*Player::RewardQuest'    # by C++ symbol
//! rg 'upstream:.*Entities/Player'        # by C++ path
//! ```
//!
//! `docs/porting/MAPPING.md` runs the same map the other way (C++ area -> Rust crate/module) and
//! names the reference checkout. `AGENTS.md` is the contributor contract; `just check` is the gate.

#![warn(missing_docs)]

pub mod ai;
pub mod auction;
pub mod auction_house;
pub mod auras;
pub mod bg;
pub mod bg_ab;
pub mod bg_av;
pub mod bg_wsg;
// The bot-host seam (`BotHost`/`MapAccess`/`BotHostFactory`) is a dep-free,
// zero-cost extension point compiled unconditionally — like the script
// registry. The `playerbots` feature gates the *implementation* (the
// playerbot-host crate) and factory injection, not this seam; with no factory
// passed to `world::spawn` it is entirely inert.
pub mod bot_economy;
pub mod bot_host;
pub mod bug_report;
pub mod camera;
pub mod channels;
pub mod chat;
pub mod cinematics;
pub mod combat;
pub mod commands;
pub mod conditions;
pub mod config;
pub mod dbscripts;
pub mod dynobject;
pub mod encounters;
pub mod entities;
pub mod environment;
pub mod game_events;
pub mod groups;
#[cfg(feature = "playerbots")]
pub mod guild_share;
pub mod guilds;
pub mod honor;
pub mod hooks;
#[cfg(feature = "inspect")]
pub mod inspect;
pub mod inventory;
pub mod ironforge_roof;
pub mod items;
pub mod lang;
pub mod lfg;
pub mod linking;
pub mod locales;
pub mod login_queue;
pub mod loot;
pub mod mail;
pub mod mangos_strings;
pub mod maps;
pub mod mass_mail;
#[cfg(feature = "metrics")]
pub mod metrics;
pub mod motion;
pub mod names;
pub mod npc;
pub mod outdoor_pvp;
pub mod persist;
pub mod petition;
pub mod pets;
#[cfg(feature = "plugins")]
pub mod plugins;
pub mod pools;
pub mod printf;
pub mod quests;
pub mod raw;
pub mod scripts;
pub mod session;
pub mod session_channel;
pub mod shutdown;
pub mod silvermoon_policy;
pub mod spawn_groups;
pub mod spell_list;
pub mod spells;
pub mod taxi;
pub mod tick_metrics;
pub mod trade;
pub mod transports;
pub mod update;
pub mod weather;
pub mod world;
pub mod world_state;

pub use entities::{Creature, Entity, Player};
pub use maps::Map;
pub use world::{
    ClientCastTargets, MapHandle, Outgoing, RootAck, SessionSender, WorldHandle, set_decide_runtime,
};
