//! The **server** half of the message layer: the packets this port writes, and the client
//! packets it reads.
//!
//! [`messages`](crate::messages) is benilla's, and it is a *client*: it parses `SMSG_*` and builds
//! `CMSG_*`. This module is the mirror — `SMSG_*` builders and `CMSG_*` parsers — added family by
//! family as each one leaves `wow_world_messages`. The split is deliberate and load-bearing:
//!
//! - it keeps the vendored tree free of our edits, so a later upstream snapshot can still be
//!   diffed against the forked rev (see `crates/wire/FORK.md`);
//! - and it makes the e2e harness a genuine round trip, because that harness *is* a client: it
//!   decodes what this module writes using benilla's parsers, and encodes what this module reads
//!   using benilla's builders. Two independent transcriptions of one spec, rather than checking
//!   our own output with our own encoder.
//!
//! Each family here carries, per packet: the C++ `<<` / `>>` sequence transcribed field by field,
//! an `// upstream:` tag naming it, and a golden byte test pinned to that sequence — **not**
//! round-tripped through our own builder, which would pass just as happily on a wrong layout.
//!
//! The rule for field types, which is why this migration exists at all: **a field is the integer
//! the C++ reads.** `recv_data >> uint32` is a `u32` here, never an enum, even when today's values
//! look like a closed set. Interpretation belongs in `world-core`, where a value outside the set
//! can be logged and shrugged off — not on the network path, where the dependency's closed enums
//! turned an unknown value into a dropped frame, a defaulted field, or a panic.

pub mod addons;
pub mod attack;
pub mod auction;
pub mod bank;
pub mod bg;
pub mod binder;
pub mod cast_result;
pub mod channel;
pub mod char_roster;
pub mod chat;
pub mod chat_notices;
pub mod combat_log;
pub mod cooldowns;
pub mod creature_query;
pub mod death;
pub mod duel;
pub mod emote;
pub mod gameobject;
pub mod gm_ticket;
pub mod gossip;
pub mod group;
pub mod guild;
pub mod homebind;
pub mod honor;
pub mod instance;
pub mod item_query;
pub mod items;
pub mod lfg;
pub mod login_session;
pub mod loot;
pub mod mail;
pub mod mirror_timer;
pub mod misc_notices;
pub mod monster_move;
pub mod movement_flags;
pub mod movement_force;
pub mod movement_relay;
pub mod name_query;
pub mod notices;
pub mod party_stats;
pub mod pet;
pub mod pet_stable;
pub mod petition;
pub mod quest_giver;
pub mod quest_log;
pub mod quest_query;
pub mod session;
pub mod social;
pub mod sound;
pub mod spell_cast;
pub mod spell_log;
pub mod spell_mods;
pub mod spell_targets;
pub mod taxi;
pub mod trade;
pub mod trainer;
pub mod update_object;
pub mod vendor;
pub mod visuals;
pub mod world_events;
pub mod worldport;
