//! The dedicated **world plugin host**: a single-owner home for world-scoped plugin events that
//! have no map task to dispatch from — character create/delete at the character-select screen, and
//! (later) the world-lifecycle `RegisterServerEvent` family.
//!
//! The per-map host ([`MapPlugins`](crate::MapPlugins)) only exists while a map task is running and
//! fires events by shuttling that map's `MapState` through a guest call. Character create/delete
//! happen at the session/account layer, before the player is ever placed on a map, so there is no
//! `MapState` to shuttle. This host loads the enabled plugins **a second time** into their own
//! `Store`s (a plugin's world-host state is therefore isolated from its map-host state, exactly as
//! it already is between maps) and fires plain-data, fire-and-forget events into them.
//!
//! Ownership follows the channel model: a single dedicated task owns the [`WorldPlugins`] and
//! receives [`WorldPluginEvent`]s over an unbounded channel, so the many session tasks never share
//! the (single-owner) wasmtime `Store`s — they hold a cloneable [`WorldPluginHandle`] instead.

use std::sync::OnceLock;

use anyhow::Result;
use sqlx::PgPool;
use tokio::sync::mpsc;

use crate::driver::{LoadedPlugin, PluginHost};

/// The process-wide world plugin handle, set once at startup (mirrors the map host's dispatch
/// factory). The session layer reaches it via [`world_plugin_handle`] without threading the handle
/// through every character-select function. Absent when the plugin layer is off or no plugins are
/// enabled.
static WORLD_HANDLE: OnceLock<WorldPluginHandle> = OnceLock::new();

/// Registers the process-wide world plugin handle. Call once at startup with the handle from
/// [`spawn_world_plugins`]. A second call is ignored (the first registration wins).
pub fn register_world_plugins(handle: WorldPluginHandle) {
    let _ = WORLD_HANDLE.set(handle);
}

/// The process-wide world plugin handle, if one was registered. The session layer fires character
/// create/delete through this; `None` means no world host is running (layer off / no plugins).
#[must_use]
pub fn world_plugin_handle() -> Option<&'static WorldPluginHandle> {
    WORLD_HANDLE.get()
}

/// A world-scoped plugin event, sent from a session task to the world plugin host.
#[derive(Debug, Clone)]
pub enum WorldPluginEvent {
    /// A character was created at character-select. upstream Eluna: `PLAYER_EVENT_ON_CHARACTER_CREATE`.
    CharacterCreate {
        /// The new character's guid (the bare player counter, as on the wire).
        guid: u64,
        /// The owning account id.
        account: u32,
        /// The character's (normalized) name.
        name: String,
        /// `ChrRaces` id.
        race: u8,
        /// `ChrClasses` id.
        class: u8,
        /// Gender byte.
        gender: u8,
    },
    /// A character was deleted at character-select. upstream Eluna: `PLAYER_EVENT_ON_CHARACTER_DELETE`.
    CharacterDelete {
        /// The deleted character's guid.
        guid: u64,
        /// The owning account id.
        account: u32,
    },
    /// The server configuration was loaded. upstream Eluna: `SERVER_EVENT_ON_CONFIG_LOAD`.
    ConfigLoad {
        /// `false` for the initial startup load (this server has no runtime reload).
        reload: bool,
    },
    /// The world is up and accepting connections. upstream Eluna: `SERVER_EVENT_ON_STARTUP`.
    WorldStartup,
    /// The server is shutting down. upstream Eluna: `SERVER_EVENT_ON_SHUTDOWN`.
    WorldShutdown,
    /// A new auction was listed. upstream Eluna: `SERVER_EVENT_ON_AUCTION_ADD`.
    AuctionAdd {
        /// The auction id.
        auction: u32,
        /// The seller's guid.
        owner: u64,
        /// The listed item's template entry.
        item: u32,
        /// Starting bid.
        start_bid: u32,
        /// Buyout price (0 = none).
        buyout: u32,
    },
    /// An auction was cancelled by its owner. upstream Eluna: `SERVER_EVENT_ON_AUCTION_REMOVE`.
    AuctionRemove {
        /// The auction id.
        auction: u32,
        /// The seller's guid.
        owner: u64,
        /// The listed item's entry.
        item: u32,
    },
    /// An auction sold. upstream Eluna: `SERVER_EVENT_ON_AUCTION_SUCCESSFUL`.
    AuctionSuccessful {
        /// The auction id.
        auction: u32,
        /// The seller's guid.
        owner: u64,
        /// The winning bidder's guid.
        bidder: u64,
        /// The item's entry.
        item: u32,
        /// The winning amount.
        price: u32,
    },
    /// An auction expired with no buyer. upstream Eluna: `SERVER_EVENT_ON_AUCTION_EXPIRE`.
    AuctionExpire {
        /// The auction id.
        auction: u32,
        /// The seller's guid.
        owner: u64,
        /// The item's entry.
        item: u32,
    },
    /// A guild was created. upstream Eluna: `GUILD_EVENT_ON_CREATE`.
    GuildCreate {
        /// The guild id.
        guild: u32,
        /// The founder's guid.
        leader: u64,
        /// The guild name.
        name: String,
    },
    /// A player joined a guild. upstream Eluna: `GUILD_EVENT_ON_ADD_MEMBER`.
    GuildAddMember {
        /// The guild id.
        guild: u32,
        /// The new member's guid.
        player: u64,
    },
    /// A player left/was removed from a guild. upstream Eluna: `GUILD_EVENT_ON_REMOVE_MEMBER`.
    GuildRemoveMember {
        /// The guild id.
        guild: u32,
        /// The member's guid.
        player: u64,
    },
    /// A guild was disbanded. upstream Eluna: `GUILD_EVENT_ON_DISBAND`.
    GuildDisband {
        /// The (now gone) guild id.
        guild: u32,
    },
    /// A group was formed. upstream Eluna: `GROUP_EVENT_ON_CREATE`.
    GroupCreate {
        /// The group id.
        group: u32,
        /// The leader's guid.
        leader: u64,
    },
    /// A player joined a group. upstream Eluna: `GROUP_EVENT_ON_MEMBER_ADD`.
    GroupMemberAdd {
        /// The group id.
        group: u32,
        /// The new member's guid.
        player: u64,
    },
    /// A player left/was removed from a group. upstream Eluna: `GROUP_EVENT_ON_MEMBER_REMOVE`.
    GroupMemberRemove {
        /// The group id.
        group: u32,
        /// The member's guid.
        player: u64,
    },
    /// A group was disbanded. upstream Eluna: `GROUP_EVENT_ON_DISBAND`.
    GroupDisband {
        /// The (now gone) group id.
        group: u32,
    },
}

/// The plugins loaded into the world host, fired sequentially. Owned by the world plugin task; one
/// wasmtime `Store` per plugin (single-owner), so this type is never shared.
pub struct WorldPlugins {
    plugins: Vec<LoadedPlugin>,
}

impl WorldPlugins {
    /// Wraps the plugins loaded for the world host.
    #[must_use]
    pub fn new(plugins: Vec<LoadedPlugin>) -> Self {
        Self { plugins }
    }

    /// Fires one world event into every plugin that registered for it. Traps are logged, never
    /// propagated — one bad plugin must not stop the others (or the server).
    // One arm per world event; the length is the dispatch table, not branching complexity.
    #[expect(clippy::too_many_lines)]
    pub fn fire(&mut self, event: WorldPluginEvent) {
        match event {
            WorldPluginEvent::CharacterCreate {
                guid,
                account,
                name,
                race,
                class,
                gender,
            } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_character_create() {
                        continue;
                    }
                    if let Err(error) =
                        plugin.fire_character_create(guid, account, &name, race, class, gender)
                    {
                        tracing::warn!(
                            plugin = plugin.name(),
                            %error,
                            "plugin on_character_create trapped"
                        );
                    }
                }
            }
            WorldPluginEvent::CharacterDelete { guid, account } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_character_delete() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_character_delete(guid, account) {
                        tracing::warn!(
                            plugin = plugin.name(),
                            %error,
                            "plugin on_character_delete trapped"
                        );
                    }
                }
            }
            WorldPluginEvent::ConfigLoad { reload } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_config_load() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_config_load(reload) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_config_load trapped");
                    }
                }
            }
            WorldPluginEvent::WorldStartup => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_world_startup() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_world_startup() {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_world_startup trapped");
                    }
                }
            }
            WorldPluginEvent::WorldShutdown => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_world_shutdown() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_world_shutdown() {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_world_shutdown trapped");
                    }
                }
            }
            WorldPluginEvent::AuctionAdd {
                auction,
                owner,
                item,
                start_bid,
                buyout,
            } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_auction_add() {
                        continue;
                    }
                    if let Err(error) =
                        plugin.fire_auction_add(auction, owner, item, start_bid, buyout)
                    {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_auction_add trapped");
                    }
                }
            }
            WorldPluginEvent::AuctionRemove {
                auction,
                owner,
                item,
            } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_auction_remove() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_auction_remove(auction, owner, item) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_auction_remove trapped");
                    }
                }
            }
            WorldPluginEvent::AuctionSuccessful {
                auction,
                owner,
                bidder,
                item,
                price,
            } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_auction_successful() {
                        continue;
                    }
                    if let Err(error) =
                        plugin.fire_auction_successful(auction, owner, bidder, item, price)
                    {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_auction_successful trapped");
                    }
                }
            }
            WorldPluginEvent::AuctionExpire {
                auction,
                owner,
                item,
            } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_auction_expire() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_auction_expire(auction, owner, item) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_auction_expire trapped");
                    }
                }
            }
            WorldPluginEvent::GuildCreate {
                guild,
                leader,
                name,
            } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_guild_create() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_guild_create(guild, leader, &name) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_guild_create trapped");
                    }
                }
            }
            WorldPluginEvent::GuildAddMember { guild, player } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_guild_add_member() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_guild_add_member(guild, player) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_guild_add_member trapped");
                    }
                }
            }
            WorldPluginEvent::GuildRemoveMember { guild, player } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_guild_remove_member() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_guild_remove_member(guild, player) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_guild_remove_member trapped");
                    }
                }
            }
            WorldPluginEvent::GuildDisband { guild } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_guild_disband() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_guild_disband(guild) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_guild_disband trapped");
                    }
                }
            }
            WorldPluginEvent::GroupCreate { group, leader } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_group_create() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_group_create(group, leader) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_group_create trapped");
                    }
                }
            }
            WorldPluginEvent::GroupMemberAdd { group, player } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_group_member_add() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_group_member_add(group, player) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_group_member_add trapped");
                    }
                }
            }
            WorldPluginEvent::GroupMemberRemove { group, player } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_group_member_remove() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_group_member_remove(group, player) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_group_member_remove trapped");
                    }
                }
            }
            WorldPluginEvent::GroupDisband { group } => {
                for plugin in &mut self.plugins {
                    if !plugin.handles_group_disband() {
                        continue;
                    }
                    if let Err(error) = plugin.fire_group_disband(group) {
                        tracing::warn!(plugin = plugin.name(), %error, "plugin on_group_disband trapped");
                    }
                }
            }
        }
    }
}

/// A cloneable handle the session layer uses to fire world events at the world plugin host. Dropping
/// every clone ends the host task. When the plugin layer is off (or no plugins are enabled), the
/// handle is absent and callers simply skip firing.
#[derive(Debug, Clone)]
pub struct WorldPluginHandle {
    tx: mpsc::UnboundedSender<WorldPluginEvent>,
}

impl WorldPluginHandle {
    /// Fires `on-character-create` (fire-and-forget; a closed channel means the host task is gone).
    pub fn character_create(
        &self,
        guid: u64,
        account: u32,
        name: String,
        race: u8,
        class: u8,
        gender: u8,
    ) {
        let _ = self.tx.send(WorldPluginEvent::CharacterCreate {
            guid,
            account,
            name,
            race,
            class,
            gender,
        });
    }

    /// Fires `on-character-delete` (fire-and-forget).
    pub fn character_delete(&self, guid: u64, account: u32) {
        let _ = self
            .tx
            .send(WorldPluginEvent::CharacterDelete { guid, account });
    }

    /// Fires `on-config-load` (fire-and-forget).
    pub fn config_load(&self, reload: bool) {
        let _ = self.tx.send(WorldPluginEvent::ConfigLoad { reload });
    }

    /// Fires `on-world-startup` (fire-and-forget).
    pub fn world_startup(&self) {
        let _ = self.tx.send(WorldPluginEvent::WorldStartup);
    }

    /// Fires `on-world-shutdown` (fire-and-forget; best-effort — the process may exit before a slow
    /// plugin finishes).
    pub fn world_shutdown(&self) {
        let _ = self.tx.send(WorldPluginEvent::WorldShutdown);
    }
}

/// Lets `world-core` fire its world-scoped events (the auction house, whose resolution runs in the
/// world-registry loop with no map task) at the world plugin host without naming this crate's types.
/// The binary registers a cloned handle as the [`WorldEvents`](world_core::plugins::WorldEvents)
/// sink. All methods are fire-and-forget sends onto the host channel.
impl world_core::plugins::WorldEvents for WorldPluginHandle {
    fn auction_added(&self, auction: u32, owner: u64, item: u32, start_bid: u32, buyout: u32) {
        let _ = self.tx.send(WorldPluginEvent::AuctionAdd {
            auction,
            owner,
            item,
            start_bid,
            buyout,
        });
    }

    fn auction_removed(&self, auction: u32, owner: u64, item: u32) {
        let _ = self.tx.send(WorldPluginEvent::AuctionRemove {
            auction,
            owner,
            item,
        });
    }

    fn auction_successful(&self, auction: u32, owner: u64, bidder: u64, item: u32, price: u32) {
        let _ = self.tx.send(WorldPluginEvent::AuctionSuccessful {
            auction,
            owner,
            bidder,
            item,
            price,
        });
    }

    fn auction_expired(&self, auction: u32, owner: u64, item: u32) {
        let _ = self.tx.send(WorldPluginEvent::AuctionExpire {
            auction,
            owner,
            item,
        });
    }

    fn guild_create(&self, guild: u32, leader: u64, name: String) {
        let _ = self.tx.send(WorldPluginEvent::GuildCreate {
            guild,
            leader,
            name,
        });
    }

    fn guild_add_member(&self, guild: u32, player: u64) {
        let _ = self
            .tx
            .send(WorldPluginEvent::GuildAddMember { guild, player });
    }

    fn guild_remove_member(&self, guild: u32, player: u64) {
        let _ = self
            .tx
            .send(WorldPluginEvent::GuildRemoveMember { guild, player });
    }

    fn guild_disband(&self, guild: u32) {
        let _ = self.tx.send(WorldPluginEvent::GuildDisband { guild });
    }

    fn group_create(&self, group: u32, leader: u64) {
        let _ = self
            .tx
            .send(WorldPluginEvent::GroupCreate { group, leader });
    }

    fn group_member_add(&self, group: u32, player: u64) {
        let _ = self
            .tx
            .send(WorldPluginEvent::GroupMemberAdd { group, player });
    }

    fn group_member_remove(&self, group: u32, player: u64) {
        let _ = self
            .tx
            .send(WorldPluginEvent::GroupMemberRemove { group, player });
    }

    fn group_disband(&self, group: u32) {
        let _ = self.tx.send(WorldPluginEvent::GroupDisband { group });
    }
}

/// Loads the enabled plugins into a fresh world host and spawns the task that owns it, returning a
/// handle to fire world events. Returns `Ok(None)` when the layer is off or no plugins are enabled
/// (nothing to dispatch to), so callers add zero overhead in that case.
///
/// # Errors
/// Returns an error only if loading the enabled plugins fails as a whole (a single bad plugin is
/// logged and skipped by [`PluginHost::load_enabled`], never failing the rest).
pub fn spawn_world_plugins(
    host: &PluginHost,
    pool: &PgPool,
    config: &world_core::config::Plugins,
) -> Result<Option<WorldPluginHandle>> {
    let plugins = host.load_enabled(pool, config)?;
    if plugins.is_empty() {
        return Ok(None);
    }
    let mut world = WorldPlugins::new(plugins);
    let (tx, mut rx) = mpsc::unbounded_channel();
    // The task owns the Stores; firing a guest call is synchronous (any async host import inside
    // uses `block_in_place`, like the map host), so the loop drives them directly.
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            world.fire(event);
        }
        tracing::debug!("world plugin host shut down (all handles dropped)");
    });
    Ok(Some(WorldPluginHandle { tx }))
}
