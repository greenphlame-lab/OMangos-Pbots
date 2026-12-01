//! `mangos-admin` — the server-maintainer admin client.
//!
//! Drives two gRPC control planes: realmd (account administration, realm management) and, once a
//! realm is targeted, that realm's world server (announce/kick/shutdown/saveall/motd/online-list,
//! GM commands, and WASM plugin management). Run with no subcommand for the interactive console (the
//! default); pass a subcommand for one-shot, scriptable use.
//!
//! Realmd-scoped commands (`account`, `realm`, `bots`, `portal`, `ban-ip`) talk to realmd directly.
//! World-scoped commands (`announce`, `kick`, `shutdown`, `saveall`, `motd`, `online-list`, `gm`,
//! `plugins`) need a realm: pass `--realm <id|name>` (or `--world-endpoint`) in one-shot mode, or
//! select one in the console. The realmd environment is chosen with `--context` (see [`config`]).

mod account_view;
mod config;
mod ssh;
mod tui;

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use admin_proto::v1::admin_service_client::AdminServiceClient;
use admin_proto::v1::world_admin_service_client::WorldAdminServiceClient;
use admin_proto::v1::{
    AccountKindFilter, AnnounceRequest, BanAccountRequest, BanIpRequest, CreateAccountRequest,
    CreateDownloadRequest, CreateRealmRequest, DeleteAccountRequest, DeleteDownloadRequest,
    DeleteRealmRequest, Download, DownloadKind, DownloadPlatform, GetAccountRequest,
    GetMotdRequest, GetRegistrationStatusRequest, InstallPluginRequest, KickRequest,
    ListAccountActivityRequest, ListCharactersRequest, ListDownloadsRequest,
    ListPluginSettingsRequest, ListPluginsRequest, ListRealmsRequest, LockAccountRequest,
    OnlineListRequest, PingRequest, Realm, ReloadPluginsRequest, ReorderDownloadsRequest,
    RunGmCommandRequest, SaveAllRequest, SetExpansionRequest, SetGmLevelRequest, SetMotdRequest,
    SetPasswordRequest, SetPluginSettingRequest, SetPluginSettingResponse,
    SetRegistrationOpenRequest, ShutdownPhase, ShutdownRequest, UnbanAccountRequest,
    UnbanIpRequest, UninstallPluginRequest, UnlockAccountRequest, UpdateDownloadRequest,
    UpdateRealmRequest, WipeBotsRequest,
};
use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use config::Config;
use tonic::transport::{Channel, Endpoint};

/// The host a world server's admin gRPC binds by default, and so the default far-end target of a
/// realm's SSH tunnel.
const LOOPBACK: &str = "127.0.0.1";

/// The realmd admin gRPC port assumed when a context's `grpc_endpoint` omits one.
const DEFAULT_REALMD_PORT: u16 = 50051;

/// The default world-server gRPC port assumed when resolving a realm to a world endpoint.
pub(crate) const DEFAULT_WORLD_PORT: u16 = 50052;

/// The default game-endpoint port a new realm serves (the vanilla world-server listen port).
const DEFAULT_GAME_PORT: i32 = 8085;

/// The default client build a new realm serves (vanilla 1.12.1).
const DEFAULT_CLIENT_BUILD: i32 = 5875;

/// How long to wait for a gRPC connection (incl. the local end of an SSH tunnel) before giving up,
/// so an unreachable server fails fast instead of hanging the console.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// A per-request deadline, so a stalled call (e.g. a tunnel whose forward died) can't hang forever.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Builds a tonic endpoint for `url` with a connect timeout and, unless `request_timeout` is `None`,
/// a per-request deadline.
///
/// The deadline is a channel-wide layer, so it applies to a server *stream* as a whole — a waiting
/// `shutdown --wait` sitting out a ten-minute countdown must therefore be built without one, or the
/// stream is killed 15 seconds in. Connect timeouts always apply.
fn endpoint_with(url: &str, request_timeout: Option<Duration>) -> Result<Endpoint> {
    let endpoint = Endpoint::from_shared(url.to_owned())
        .with_context(|| format!("invalid endpoint {url}"))?
        .connect_timeout(CONNECT_TIMEOUT);
    Ok(match request_timeout {
        Some(timeout) => endpoint.timeout(timeout),
        None => endpoint,
    })
}

/// Builds a tonic endpoint for `url` with connect + request timeouts.
fn endpoint(url: &str) -> Result<Endpoint> {
    endpoint_with(url, Some(REQUEST_TIMEOUT))
}

/// Connects to realmd and verifies the link with a `Ping` round-trip (so a dead tunnel, whose local
/// port still accepts, is caught here rather than on the first real call).
///
/// # Errors
/// Returns an error if the endpoint is invalid, unreachable, or the ping fails.
pub(crate) async fn connect_admin(url: &str) -> Result<AdminServiceClient<Channel>> {
    let channel = endpoint(url)?
        .connect()
        .await
        .with_context(|| format!("connecting to {url}"))?;
    let mut client = AdminServiceClient::new(channel);
    client
        .ping(PingRequest {})
        .await
        .with_context(|| format!("realmd at {url} did not answer"))?;
    Ok(client)
}

/// Connects to a world server and verifies the link with a `Ping` round-trip.
///
/// # Errors
/// Returns an error if the endpoint is invalid, unreachable, or the ping fails.
pub(crate) async fn connect_world_at(url: &str) -> Result<WorldAdminServiceClient<Channel>> {
    connect_world_with(url, Some(REQUEST_TIMEOUT)).await
}

/// Connects to a world server like [`connect_world_at`], but with an explicit per-request deadline —
/// `None` for the long-lived `ShutdownAndWait` stream, which outlives any fixed deadline.
///
/// # Errors
/// Returns an error if the endpoint is invalid, unreachable, or the ping fails.
async fn connect_world_with(
    url: &str,
    request_timeout: Option<Duration>,
) -> Result<WorldAdminServiceClient<Channel>> {
    let channel = endpoint_with(url, request_timeout)?
        .connect()
        .await
        .with_context(|| format!("connecting to world server {url}"))?;
    let mut client = WorldAdminServiceClient::new(channel);
    client
        .ping(PingRequest {})
        .await
        .with_context(|| format!("world server at {url} did not answer"))?;
    Ok(client)
}

/// Administer an OMaNGOS server (realmd + its world servers) over the gRPC control plane.
#[derive(Parser)]
#[command(
    name = "mangos-admin",
    about = "Server-maintainer admin client for OMaNGOS (realmd + world servers)"
)]
struct Cli {
    /// Path to the config file (default: `$MANGOS_ADMIN_CONFIG`, else `~/.config/mangos-admin/config.toml`).
    #[arg(long, env = "MANGOS_ADMIN_CONFIG", global = true)]
    config: Option<PathBuf>,
    /// The realmd environment to use (default: the config's `default_context`, else "local").
    #[arg(long, env = "MANGOS_ADMIN_CONTEXT", global = true)]
    context: Option<String>,
    /// The realmd gRPC admin endpoint (overrides the context's stored endpoint).
    #[arg(long, env = "MANGOS_ADMIN_ENDPOINT", global = true)]
    endpoint: Option<String>,
    /// SSH host (a ~/.ssh/config alias or user@host:port) to tunnel the realmd connection through.
    #[arg(long, env = "MANGOS_ADMIN_REALMD_SSH", global = true)]
    realmd_ssh: Option<String>,
    /// Target this realm (id or quoted name) for world-scoped commands, instead of selecting one in
    /// the console. Required by world-scoped commands in one-shot mode (unless --world-endpoint).
    #[arg(long, global = true)]
    realm: Option<String>,
    /// Connect world-scoped commands straight to this world gRPC endpoint, skipping realm resolution
    /// (handy for a local dev world server).
    #[arg(long, env = "MANGOS_ADMIN_WORLD_ENDPOINT", global = true)]
    world_endpoint: Option<String>,
    /// The operation to run; omit for the interactive console.
    #[command(subcommand)]
    command: Option<Command>,
}

/// Parses one interactive-console input line into a [`Command`], reusing the CLI's command tree.
#[derive(Parser)]
#[command(name = "", no_binary_name = true, disable_help_flag = true)]
pub(crate) struct ReplLine {
    #[command(subcommand)]
    pub(crate) command: Command,
}

/// Which characters `online-list` includes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, clap::ValueEnum)]
pub(crate) enum OnlineFilter {
    /// Real players only.
    #[default]
    Human,
    /// Server-side playerbots only.
    Bot,
    /// Everyone.
    All,
}

#[derive(Subcommand)]
pub(crate) enum Command {
    /// Account administration.
    Account {
        #[command(subcommand)]
        action: AccountCmd,
    },
    /// Realm management (list, add, edit, delete, target).
    Realm {
        #[command(subcommand)]
        action: RealmCmd,
    },
    /// Server-side playerbot administration (talks to realmd's control plane).
    Bots {
        #[command(subcommand)]
        action: BotsCmd,
    },
    /// Web-portal administration.
    Portal {
        #[command(subcommand)]
        action: PortalCmd,
    },
    /// The files the portal offers players: clients, addon packs, tools.
    Download {
        #[command(subcommand)]
        action: DownloadCmd,
    },
    /// Ban a source IP.
    BanIp(BanIpArgs),
    /// Lift an IP ban.
    UnbanIp {
        /// The IP to unban.
        ip: String,
    },
    /// Broadcast a system message to every online player on the targeted realm.
    Announce {
        #[arg(trailing_var_arg = true, required = true)]
        text: Vec<String>,
    },
    /// List the online characters on the targeted realm.
    OnlineList {
        /// Which characters to include.
        #[arg(long, value_enum, default_value_t = OnlineFilter::Human)]
        filter: OnlineFilter,
    },
    /// Disconnect an online character on the targeted realm.
    Kick {
        /// The online character to disconnect.
        character: String,
    },
    /// Shut the targeted realm's world server down after an optional delay, with a player countdown.
    Shutdown {
        #[arg(long, default_value_t = 0)]
        delay_secs: i64,
        /// Cancel an in-progress timed shutdown/restart (`delay_secs` is ignored).
        #[arg(long)]
        cancel: bool,
        /// Frame the countdown as a restart rather than a shutdown.
        #[arg(long)]
        restart: bool,
        /// Wait for the countdown but only stop once the server is empty (no countdown notices).
        #[arg(long)]
        idle: bool,
        /// Block until the server has actually shut down, printing the countdown as it goes.
        ///
        /// Exits 0 only once every player has been persisted and the world has drained, so an update
        /// script can safely swap the build on the next line. Exits non-zero if the shutdown is
        /// cancelled or the server dies without confirming it finished. Ctrl-C stops watching; it
        /// does not call the shutdown off (use `--cancel` for that).
        #[arg(long, conflicts_with = "cancel")]
        wait: bool,
    },
    /// Run a GM command (without the leading dot) on the targeted realm, as an online character.
    /// The character goes *after* the command, as a trailing `on <character>` clause — e.g.
    /// `gm additem 1234 5 on Thrall`. A target character is always required.
    Gm {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Persist every online player's live state on the targeted realm (a manual save point).
    SaveAll,
    /// Show or replace the targeted realm's runtime message of the day (no text = show).
    Motd {
        #[arg(trailing_var_arg = true)]
        text: Vec<String>,
    },
    /// WASM plugin management on the targeted realm's world server.
    Plugins {
        #[command(subcommand)]
        action: PluginCmd,
    },
}

impl Command {
    /// Whether this command blocks for the whole of a shutdown, and so must not be dialled on a
    /// channel carrying a per-request deadline.
    pub(crate) fn waits_for_shutdown(&self) -> bool {
        matches!(self, Command::Shutdown { wait: true, .. })
    }

    /// Whether this command runs against a realm's world server (and so needs a realm target), as
    /// opposed to talking to realmd directly.
    fn is_world_scoped(&self) -> bool {
        match self {
            Command::Account { .. }
            | Command::Realm { .. }
            | Command::Bots { .. }
            | Command::Portal { .. }
            | Command::Download { .. }
            | Command::BanIp(_)
            | Command::UnbanIp { .. } => false,
            Command::Announce { .. }
            | Command::OnlineList { .. }
            | Command::Kick { .. }
            | Command::Shutdown { .. }
            | Command::Gm { .. }
            | Command::SaveAll
            | Command::Motd { .. }
            | Command::Plugins { .. } => true,
        }
    }
}

#[derive(Subcommand)]
enum BotsCmd {
    /// Delete EVERY server-side playerbot (all `kind='bot'` accounts, their characters, and the
    /// random-bot registry), so the world repopulates a fresh pool on next start. Run with the world
    /// server STOPPED. Irreversible — requires `--yes`.
    Wipe {
        /// Confirm the wipe. Without it the command refuses and only prints what it would delete.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum PluginCmd {
    /// List the plugins available on disk and installed, with version + description.
    List,
    /// Install (or upgrade) a WASM plugin: reads `<plugins.dir>/<name>.wasm`, registers it, and
    /// hot-reloads every loaded map so it takes effect at once (no restart).
    Install {
        /// The plugin's manifest name — also its `<name>.wasm` file in the plugins directory.
        name: String,
    },
    /// Uninstall a plugin: runs its on-uninstall, removes everything it owns, drops its registry row,
    /// and hot-reloads every loaded map so it stops dispatching at once (no restart).
    Uninstall {
        /// The installed plugin's registry name.
        name: String,
    },
    /// Reload plugins: with a name, re-install that one component from disk (pick up a rebuilt
    /// `<name>.wasm`); with no name, rebuild every map's whole plugin set from the registry + disk.
    Reload {
        /// The plugin to re-install from disk; omit to rebuild every map's full plugin set.
        name: Option<String>,
    },
    /// Read or change a plugin's operator-editable settings. A plugin declares these when it is
    /// installed; changing one hot-reloads every map, so it takes effect without a restart.
    Config {
        #[command(subcommand)]
        cmd: PluginConfigCmd,
    },
}

#[derive(Subcommand)]
pub(crate) enum PluginConfigCmd {
    /// Show a plugin's settings: what it does, the plugin's default, and your override if you set one.
    List {
        /// The installed plugin's registry name.
        name: String,
    },
    /// Override one setting. The value is checked against the setting's declared type before anything
    /// is written, so a typo is refused rather than stored.
    Set {
        /// The installed plugin's registry name.
        name: String,
        /// The setting key, as `plugins config list` shows it.
        key: String,
        /// The new value. A list is comma-separated; a flag accepts true/false, 1/0, yes/no, on/off.
        value: String,
    },
    /// Drop your override and go back to the plugin's own default.
    Reset {
        /// The installed plugin's registry name.
        name: String,
        /// The setting key.
        key: String,
    },
}

#[derive(Subcommand)]
enum AccountCmd {
    /// Create an account.
    Create {
        name: String,
        password: String,
        #[arg(long)]
        email: Option<String>,
    },
    /// Delete an account (refused while it owns characters unless `--force`).
    Delete {
        name: String,
        #[arg(long)]
        force: bool,
    },
    /// Show an account.
    Get { name: String },
    /// Set an account attribute (password, gmlevel, expansion).
    Set {
        #[command(subcommand)]
        action: AccountSetCmd,
    },
    /// Lock an account, optionally pinning it to an IP.
    Lock {
        name: String,
        #[arg(long)]
        ip: Option<String>,
    },
    /// Clear an account's IP lock.
    Unlock { name: String },
    /// Ban an account.
    Ban {
        name: String,
        #[arg(long)]
        reason: Option<String>,
        /// Ban duration in seconds (omit or 0 = permanent).
        #[arg(long)]
        duration_secs: Option<i64>,
        #[arg(long)]
        by: Option<String>,
    },
    /// Lift every active ban on an account.
    Unban {
        name: String,
        #[arg(long)]
        by: Option<String>,
    },
    /// List an account's characters.
    Characters { name: String },
    /// List accounts with their characters and when each was last played, newest login first.
    ///
    /// One row per live (not soft-deleted) character; an account with no characters still gets one
    /// row with the character columns empty. Real player accounts only unless `--kind` says
    /// otherwise. Times are local, and `never` means the account never logged in (or the character
    /// never logged out).
    List {
        /// Only this account.
        #[arg(long)]
        account: Option<String>,
        /// At most this many rows.
        #[arg(long)]
        limit: Option<u32>,
        /// Which accounts to cover, by account kind.
        #[arg(long, value_enum, default_value_t)]
        kind: AccountKindArg,
    },
}

/// `account list --kind`: which accounts to cover, by `realm.account.kind`.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum AccountKindArg {
    /// Human players (the default).
    #[default]
    Player,
    /// Server-side playerbot accounts.
    Bot,
    /// Every account.
    All,
}

impl From<AccountKindArg> for AccountKindFilter {
    fn from(kind: AccountKindArg) -> Self {
        match kind {
            AccountKindArg::Player => Self::Player,
            AccountKindArg::Bot => Self::Bot,
            AccountKindArg::All => Self::All,
        }
    }
}

#[derive(Subcommand)]
enum AccountSetCmd {
    /// Change an account's password.
    Password { name: String, password: String },
    /// Set an account's GM/security level.
    Gmlevel { name: String, level: i32 },
    /// Set an account's expansion (addon) level.
    Expansion { name: String, expansion: i32 },
}

#[derive(Subcommand)]
pub(crate) enum RealmCmd {
    /// List every realm the realmd knows.
    List,
    /// Register a new realm.
    Add(RealmAddArgs),
    /// Edit an existing realm (only the flags you pass change).
    Edit {
        /// The realm to edit (id or quoted name).
        realm: String,
        #[command(flatten)]
        fields: RealmEditArgs,
    },
    /// Delete a realm (one-shot mode requires `--yes`; the console asks for confirmation).
    Delete {
        /// The realm to delete (id or quoted name).
        realm: String,
        /// Confirm the deletion (required in one-shot mode).
        #[arg(long)]
        yes: bool,
    },
    /// In the console, target a realm so world-scoped commands go to it; in one-shot mode, print the
    /// realm's resolved world endpoint. With `--via` / `--grpc-endpoint`, also set how to reach it.
    Use {
        /// The realm to target (id or quoted name).
        realm: String,
        /// Tunnel this realm's world server through this SSH host (a ~/.ssh/config alias or
        /// user@host:port); stored under the active context. Pass an empty string to clear it.
        #[arg(long)]
        via: Option<String>,
        /// Where this realm's world gRPC listens (`http://host:port`; a bare host or `host:port`
        /// is filled out), overriding the realm's client-facing `address`. Stored under the active
        /// context; an empty string clears it.
        #[arg(long)]
        grpc_endpoint: Option<String>,
    },
}

/// The fields of a new realm (the runtime-only columns keep their DB defaults).
#[derive(clap::Args)]
pub(crate) struct RealmAddArgs {
    /// The realm's display name (may contain spaces — quote it).
    name: String,
    /// The game endpoint host the client connects to.
    address: String,
    /// The game endpoint port.
    #[arg(long, default_value_t = DEFAULT_GAME_PORT)]
    port: i32,
    /// The world server's admin gRPC port.
    #[arg(long, default_value_t = i32::from(DEFAULT_WORLD_PORT))]
    grpc_port: i32,
    /// Realm type: 0 Normal, 1 PvP, 6 RP, 8 RP-PvP.
    #[arg(long, default_value_t = 0)]
    realm_type: i32,
    /// Realm-list flag bitmask.
    #[arg(long, default_value_t = 0)]
    flags: i32,
    /// A client build this realm serves (repeat for several).
    #[arg(long = "client-build", default_values_t = [DEFAULT_CLIENT_BUILD])]
    client_builds: Vec<i32>,
    /// Tunnel this realm's world server through this SSH host (stored under the active context).
    #[arg(long)]
    ssh_host: Option<String>,
    /// Where this realm's world gRPC listens (`http://host:port`), if it is not the client-facing
    /// `address` above — typically `http://127.0.0.1:50052` (stored under the active context).
    #[arg(long)]
    grpc_endpoint: Option<String>,
}

/// The editable fields of an existing realm; only the ones given are changed.
#[derive(clap::Args)]
pub(crate) struct RealmEditArgs {
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    address: Option<String>,
    #[arg(long)]
    port: Option<i32>,
    #[arg(long)]
    grpc_port: Option<i32>,
    #[arg(long)]
    realm_type: Option<i32>,
    #[arg(long)]
    flags: Option<i32>,
    /// Replace the client-build list (repeat for several); omit to leave it unchanged.
    #[arg(long = "client-build")]
    client_builds: Vec<i32>,
    /// Set this realm's world-server SSH host (empty string clears it).
    #[arg(long)]
    ssh_host: Option<String>,
    /// Set where this realm's world gRPC listens, as `http://host:port` (empty string clears it).
    #[arg(long)]
    grpc_endpoint: Option<String>,
}

#[derive(Subcommand)]
enum DownloadCmd {
    /// List downloads: every one, or a single scope with `--realm` / `--site`.
    List(DownloadScopeArgs),
    /// Add a download.
    Add(DownloadAddArgs),
    /// Change an existing download; only the fields given are touched.
    Edit {
        /// The download id (from `download list`).
        id: i32,
        #[command(flatten)]
        fields: DownloadEditArgs,
    },
    /// Remove a download.
    Rm {
        /// The download id (from `download list`).
        id: i32,
    },
    /// Move a download one place up or down within its scope.
    Move {
        /// The download id (from `download list`).
        id: i32,
        /// Which way to move it.
        direction: MoveDirection,
    },
}

/// Which scope a listing covers. Neither flag means "every download".
#[derive(clap::Args)]
#[group(multiple = false)]
pub(crate) struct DownloadScopeArgs {
    /// Only this realm's downloads (id or name).
    #[arg(long)]
    realm: Option<String>,
    /// Only the site-wide downloads (the ones tied to no realm).
    #[arg(long)]
    site: bool,
}

/// Which way `download move` shifts a row.
#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum MoveDirection {
    Up,
    Down,
}

/// What a download is, which decides the section the portal files it under.
#[derive(Clone, Copy, Default, clap::ValueEnum)]
pub(crate) enum KindArg {
    #[default]
    Client,
    Addons,
    Tools,
    Patch,
}

impl KindArg {
    /// The name this variant is spelled with on the command line and in `download list`.
    fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Addons => "addons",
            Self::Tools => "tools",
            Self::Patch => "patch",
        }
    }
}

impl From<KindArg> for DownloadKind {
    fn from(kind: KindArg) -> Self {
        match kind {
            KindArg::Client => Self::Client,
            KindArg::Addons => Self::Addons,
            KindArg::Tools => Self::Tools,
            KindArg::Patch => Self::Patch,
        }
    }
}

impl From<DownloadKind> for KindArg {
    fn from(kind: DownloadKind) -> Self {
        match kind {
            DownloadKind::Client => Self::Client,
            DownloadKind::Addons => Self::Addons,
            DownloadKind::Tools => Self::Tools,
            DownloadKind::Patch => Self::Patch,
        }
    }
}

/// Which platform a download is built for, which picks the portal's row icon.
#[derive(Clone, Copy, Default, clap::ValueEnum)]
pub(crate) enum PlatformArg {
    #[default]
    Any,
    Windows,
    Macos,
    Linux,
}

impl PlatformArg {
    /// The name this variant is spelled with on the command line and in `download list`.
    fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
        }
    }
}

impl From<PlatformArg> for DownloadPlatform {
    fn from(platform: PlatformArg) -> Self {
        match platform {
            PlatformArg::Any => Self::Any,
            PlatformArg::Windows => Self::Windows,
            PlatformArg::Macos => Self::Macos,
            PlatformArg::Linux => Self::Linux,
        }
    }
}

impl From<DownloadPlatform> for PlatformArg {
    fn from(platform: DownloadPlatform) -> Self {
        match platform {
            DownloadPlatform::Any => Self::Any,
            DownloadPlatform::Windows => Self::Windows,
            DownloadPlatform::Macos => Self::Macos,
            DownloadPlatform::Linux => Self::Linux,
        }
    }
}

#[derive(clap::Args)]
pub(crate) struct DownloadAddArgs {
    /// The link text the portal shows, e.g. "Windows Client".
    #[arg(long)]
    label: String,
    /// Where the file lives. Must be http:// or https:// — the portal renders it into a link.
    #[arg(long)]
    url: String,
    /// Attach it to this realm (id or name); omit for a site-wide download.
    #[arg(long)]
    realm: Option<String>,
    /// What the file is, which decides the section it appears under.
    #[arg(long, value_enum, default_value_t = KindArg::Client)]
    kind: KindArg,
    /// Which platform it is built for.
    #[arg(long, value_enum, default_value_t = PlatformArg::Any)]
    platform: PlatformArg,
    /// A short badge beside the label, e.g. "experimental".
    #[arg(long, default_value = "")]
    note: String,
    /// Display order within its scope (lower first).
    #[arg(long, default_value_t = 0)]
    sort: i32,
}

/// The editable fields of an existing download; only the ones given are changed.
#[derive(clap::Args)]
pub(crate) struct DownloadEditArgs {
    #[arg(long)]
    label: Option<String>,
    #[arg(long)]
    url: Option<String>,
    /// Move it to this realm (id or name).
    #[arg(long)]
    realm: Option<String>,
    /// Move it to the site-wide set (tied to no realm).
    #[arg(long, conflicts_with = "realm")]
    site: bool,
    #[arg(long, value_enum)]
    kind: Option<KindArg>,
    #[arg(long, value_enum)]
    platform: Option<PlatformArg>,
    #[arg(long)]
    note: Option<String>,
    #[arg(long)]
    sort: Option<i32>,
}

#[derive(Subcommand)]
enum PortalCmd {
    /// Control whether the portal accepts new account registrations.
    Registration {
        #[command(subcommand)]
        action: RegistrationCmd,
    },
}

#[derive(Subcommand)]
enum RegistrationCmd {
    /// Allow new registrations.
    Open,
    /// Refuse new registrations (existing accounts are unaffected).
    Close,
    /// Show whether registration is currently open.
    Status,
}

#[derive(clap::Args)]
struct BanIpArgs {
    ip: String,
    #[arg(long)]
    reason: Option<String>,
    /// Ban duration in seconds (omit or 0 = permanent).
    #[arg(long)]
    duration_secs: Option<i64>,
    #[arg(long)]
    by: Option<String>,
}

/// How a world-scoped command reaches a world server.
pub(crate) enum WorldTarget {
    /// Resolve the realm (id or name) via realmd's realm list, then connect to its world server.
    Realm(String),
    /// A pre-resolved world gRPC endpoint (the console's selected realm, or `--world-endpoint`).
    Endpoint(String),
    /// No realm targeted — world-scoped commands error.
    None,
}

/// Everything a dispatched command needs: the realmd client, the persistent config + active context
/// (for realm SSH hosts and write-back), and how to reach the targeted world server.
pub(crate) struct Session<'a> {
    pub(crate) realmd: &'a mut AdminServiceClient<Channel>,
    pub(crate) config: &'a mut Config,
    pub(crate) context: String,
    pub(crate) world: WorldTarget,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut cfg = Config::load(cli.config.as_deref()).context("loading config")?;
    // Naming an endpoint or bastion registers a context, so an unknown name is legal on those runs.
    let registering = cli.endpoint.is_some() || cli.realmd_ssh.is_some();
    let context = cfg
        .select_context(cli.context.as_deref(), registering)
        .context("selecting the config context")?;
    // Resolve the realmd endpoint and bastion: flag/env, else the context's stored value, else the
    // default (no bastion).
    let endpoint = cli
        .endpoint
        .clone()
        .or_else(|| cfg.context(&context).map(|c| c.grpc_endpoint.clone()))
        .unwrap_or_else(|| config::DEFAULT_ENDPOINT.to_owned());
    let endpoint = normalize_grpc_endpoint(&endpoint, DEFAULT_REALMD_PORT)
        .context("the context's realmd grpc_endpoint")?;
    let realmd_ssh = cli
        .realmd_ssh
        .clone()
        .or_else(|| cfg.context(&context).and_then(|c| c.ssh_host.clone()));

    // Naming a context together with an endpoint/bastion registers it, so a later bare `--context
    // <name>` reuses the connection.
    if cli.context.is_some() && registering {
        let entry = cfg.context_entry(&context);
        endpoint.clone_into(&mut entry.grpc_endpoint);
        entry.ssh_host.clone_from(&realmd_ssh);
        cfg.save().context("saving the context to the config")?;
    }

    // Tunnel the realmd connection through its bastion if one is configured. The tunnel must outlive
    // every realmd connection, so it's held for the whole program (across the console session too).
    let (realmd_endpoint, _realmd_tunnel) = open_endpoint_tunnel(&endpoint, realmd_ssh.as_deref())
        .await
        .context("opening the realmd ssh tunnel")?;

    let world = world_target(&cli);
    match cli.command {
        // A one-shot subcommand: connect, dispatch, print to stdout.
        Some(command) => {
            let mut realmd = connect_admin(&realmd_endpoint).await?;
            let mut session = Session {
                realmd: &mut realmd,
                config: &mut cfg,
                context,
                world,
            };
            let mut out = std::io::stdout().lock();
            run(&mut session, command, &mut out).await
        }
        // No subcommand: the interactive console (the default). The realmd bastion (if any) is
        // passed for the tunnel status widget.
        None => tui::run(realmd_endpoint, realmd_ssh, cfg, context).await,
    }
}

/// Opens an SSH tunnel to `endpoint`'s host:port through `ssh_host` (when set), returning the local
/// endpoint to dial and the live tunnel; or the endpoint unchanged with no tunnel.
async fn open_endpoint_tunnel(
    endpoint: &str,
    ssh_host: Option<&str>,
) -> Result<(String, Option<ssh::Tunnel>)> {
    let Some(ssh_host) = ssh_host else {
        return Ok((endpoint.to_owned(), None));
    };
    let (host, port) = parse_endpoint_host_port(endpoint)?;
    let tunnel = ssh::Tunnel::open(ssh_host, &host, port, ssh::terminal_prompter()).await?;
    let local = tunnel.local_endpoint();
    Ok((local, Some(tunnel)))
}

/// Resolves the `host:port` a realm's world gRPC is dialed at — directly when `tunnelled` is false,
/// otherwise from the far end of the bastion.
///
/// `realm.list`'s `address` is the **client-facing game address**, routinely a public IP or DNS name
/// that the admin gRPC does not answer on (it binds loopback), so it is only a fallback here. A
/// configured `grpc_endpoint` overrides it; when tunnelling, the default is
/// the far end's loopback rather than the game address, which was never reachable through a bastion.
///
/// # Errors
/// Returns an error if `configured` carries a port that is not a number in `1..=65535`.
fn world_grpc_target(
    configured: Option<&str>,
    realm_address: &str,
    grpc_port: i32,
    tunnelled: bool,
) -> Result<(String, u16)> {
    let default_port = u16::try_from(grpc_port).unwrap_or(DEFAULT_WORLD_PORT);
    let Some(configured) = configured.map(str::trim).filter(|a| !a.is_empty()) else {
        let host = if tunnelled {
            LOOPBACK
        } else {
            realm_address.split(':').next().unwrap_or(realm_address)
        };
        return Ok((host.to_owned(), default_port));
    };
    let (_scheme, host, port) = split_grpc_endpoint(configured, default_port)?;
    Ok((host, port))
}

/// Splits a `grpc_endpoint` value into its scheme, host and port. Accepts the canonical full URL
/// (`http://host:port`) as well as the shorthands `host` and `host:port`, filling in `default_port`
/// when none is given, so an operator can type `127.0.0.1` and still get a well-formed endpoint.
///
/// # Errors
/// Returns an error if the value has no host, or a port that is not a number in `1..=65535`.
fn split_grpc_endpoint(value: &str, default_port: u16) -> Result<(&'static str, String, u16)> {
    let value = value.trim();
    let (scheme, authority) = match value.strip_prefix("https://") {
        Some(rest) => ("https", rest),
        None => ("http", value.strip_prefix("http://").unwrap_or(value)),
    };
    // Drop any path/query — a gRPC endpoint is an authority, not a resource.
    let authority = authority.split(['/', '?']).next().unwrap_or(authority);
    if authority.is_empty() {
        bail!("grpc endpoint {value:?} has no host");
    }
    // Split on the LAST colon so a bracketed IPv6 literal keeps its own; a `]` after it means the
    // colon belonged to the address rather than introducing a port.
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !port.contains(']') => {
            let parsed = port
                .parse::<u16>()
                .ok()
                .filter(|p| *p != 0)
                .with_context(|| format!("grpc endpoint {value:?} has an invalid port {port:?}"))?;
            Ok((scheme, host.to_owned(), parsed))
        }
        _ => Ok((scheme, authority.to_owned(), default_port)),
    }
}

/// Canonicalizes a `grpc_endpoint` value to the stored form, `scheme://host:port`, so the config
/// file reads the same at both levels no matter which shorthand was typed.
///
/// # Errors
/// Returns an error if the value cannot be split by [`split_grpc_endpoint`].
fn normalize_grpc_endpoint(value: &str, default_port: u16) -> Result<String> {
    let (scheme, host, port) = split_grpc_endpoint(value, default_port)?;
    Ok(format!("{scheme}://{host}:{port}"))
}

/// Extracts the host and port a realmd endpoint is dialed at, for the SSH forward.
///
/// # Errors
/// Returns an error if the endpoint has no host or an invalid port.
fn parse_endpoint_host_port(endpoint: &str) -> Result<(String, u16)> {
    let (_scheme, host, port) = split_grpc_endpoint(endpoint, DEFAULT_REALMD_PORT)?;
    Ok((host, port))
}

/// The world target for a one-shot run: an explicit `--world-endpoint`, else `--realm`, else none.
fn world_target(cli: &Cli) -> WorldTarget {
    if let Some(endpoint) = &cli.world_endpoint {
        WorldTarget::Endpoint(endpoint.clone())
    } else if let Some(realm) = &cli.realm {
        WorldTarget::Realm(realm.clone())
    } else {
        WorldTarget::None
    }
}

pub(crate) async fn run(
    session: &mut Session<'_>,
    command: Command,
    out: &mut impl Write,
) -> Result<()> {
    // World-scoped commands resolve and connect to the targeted realm's world server first. The
    // tunnel (if any) is held across the dispatch.
    if command.is_world_scoped() {
        // A waiting shutdown sits out the whole countdown on one stream, so it gets a channel with no
        // per-request deadline; every other command keeps the fail-fast one.
        let deadline = if command.waits_for_shutdown() {
            None
        } else {
            Some(REQUEST_TIMEOUT)
        };
        let (mut world, _tunnel) = resolve_world(session, deadline).await?;
        return world_dispatch(&mut world, command, out).await;
    }
    match command {
        Command::Account { action } => account(session.realmd, action, out).await,
        Command::Bots { action } => bots(session.realmd, action, out).await,
        Command::Portal { action } => portal(session.realmd, action, out).await,
        Command::Download { action } => download(session, action, out).await,
        Command::Realm { action } => realm(session, action, out).await,
        Command::BanIp(args) => {
            session
                .realmd
                .ban_ip(BanIpRequest {
                    ip: args.ip.clone(),
                    reason: args.reason.unwrap_or_default(),
                    duration_secs: args.duration_secs.unwrap_or(0),
                    banned_by: args.by.unwrap_or_default(),
                })
                .await?;
            writeln!(out, "banned {}", args.ip)?;
            Ok(())
        }
        Command::UnbanIp { ip } => {
            session
                .realmd
                .unban_ip(UnbanIpRequest { ip: ip.clone() })
                .await?;
            writeln!(out, "unbanned {ip}")?;
            Ok(())
        }
        // World-scoped commands are handled above.
        Command::Announce { .. }
        | Command::OnlineList { .. }
        | Command::Kick { .. }
        | Command::Shutdown { .. }
        | Command::Gm { .. }
        | Command::SaveAll
        | Command::Motd { .. }
        | Command::Plugins { .. } => {
            unreachable!("world-scoped commands are dispatched before this match")
        }
    }
}

/// Connects to the targeted realm's world server, resolving a realm selector (id or name) through
/// realmd's realm list and tunnelling through the realm's configured SSH host when set. Returns the
/// client plus any tunnel that must be held for the connection's lifetime.
async fn resolve_world(
    session: &mut Session<'_>,
    request_timeout: Option<Duration>,
) -> Result<(WorldAdminServiceClient<Channel>, Option<ssh::Tunnel>)> {
    let (endpoint, tunnel) = match &session.world {
        WorldTarget::Endpoint(endpoint) => (endpoint.clone(), None),
        WorldTarget::Realm(selector) => {
            let realms = session
                .realmd
                .list_realms(ListRealmsRequest {})
                .await?
                .into_inner()
                .realms;
            let realm = find_realm(&realms, selector)
                .with_context(|| format!("no realm matching {selector:?}"))?;
            let ssh_host = session
                .config
                .realm_ssh_host(&session.context, realm.id)
                .map(str::to_owned);
            let (host, port) = world_grpc_target(
                session
                    .config
                    .realm_grpc_endpoint(&session.context, realm.id),
                &realm.address,
                realm.grpc_port,
                ssh_host.is_some(),
            )?;
            match ssh_host {
                Some(ssh_host) => {
                    let tunnel =
                        ssh::Tunnel::open(&ssh_host, &host, port, ssh::terminal_prompter())
                            .await
                            .with_context(|| {
                                format!("tunnelling realm #{}'s world server", realm.id)
                            })?;
                    (tunnel.local_endpoint(), Some(tunnel))
                }
                // Direct (no bastion): a local dev world, one whose gRPC is bound non-loopback, or
                // this tool running *on* the server with `grpc_endpoint = "http://127.0.0.1:…"`.
                None => (format!("http://{host}:{port}"), None),
            }
        }
        WorldTarget::None => bail!(
            "a world-scoped command needs a realm — pass `--realm <id|name>` or `--world-endpoint`, \
             or target one in the console"
        ),
    };
    let client = connect_world_with(&endpoint, request_timeout).await?;
    Ok((client, tunnel))
}

/// How long to wait for the world server's listener to stop answering after it reports a completed
/// shutdown. The drain is done by then; this only confirms the process itself went away, which is
/// what a deploy script needs before it swaps the build. Bounded so a supervisor that instantly
/// restarts the server cannot keep `--wait` running forever.
const SHUTDOWN_CONFIRM_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a single confirmation `Ping` may hang before it counts as unanswered. The waiting
/// channel carries no per-request deadline (it has to outlive the countdown), so this supplies one.
const SHUTDOWN_CONFIRM_PING_TIMEOUT: Duration = Duration::from_secs(2);

/// Schedules a shutdown and blocks until the server confirms it finished, printing the countdown the
/// players are seeing as it goes.
///
/// The stream ends at a terminal phase. Only `Complete` is success: it is published after every map
/// has drained and every player has been persisted, which is the point at which an update script may
/// safely replace the build.
async fn shutdown_and_wait(
    world: &mut WorldAdminServiceClient<Channel>,
    request: ShutdownRequest,
    out: &mut impl Write,
) -> Result<()> {
    let kind = if request.restart {
        "restart"
    } else {
        "shutdown"
    };
    let mut stream = world.shutdown_and_wait(request).await?.into_inner();
    let mut last = None;
    while let Some(event) = stream.message().await? {
        let phase = event.phase();
        last = Some(phase);
        match phase {
            ShutdownPhase::Scheduled => {
                writeln!(
                    out,
                    "{kind} scheduled ({}s) — waiting",
                    event.remaining_secs
                )?;
            }
            ShutdownPhase::Countdown => writeln!(out, "  {}", event.message)?,
            ShutdownPhase::Draining => {
                writeln!(out, "draining: sessions kicked, maps saving players")?;
            }
            ShutdownPhase::Complete => writeln!(
                out,
                "{kind} complete — {} map(s) drained, {} player(s) saved",
                event.maps_drained, event.players_saved
            )?,
            ShutdownPhase::Cancelled => {
                writeln!(out, "{kind} cancelled — the server is staying up")?;
            }
            ShutdownPhase::Unspecified => {}
        }
    }
    shutdown_outcome(last, kind)?;
    // The world drained, but the process was still exiting when it said so. Confirm the listener is
    // really gone before returning, so the caller's next step cannot race a half-exited server.
    if wait_until_unreachable(world).await {
        writeln!(out, "the world server is no longer answering")?;
    } else {
        writeln!(
            out,
            "warning: the world drained, but the server is still answering after \
             {}s — check whether a supervisor restarted it",
            SHUTDOWN_CONFIRM_TIMEOUT.as_secs()
        )?;
    }
    Ok(())
}

/// Turns the last phase a `--wait` shutdown observed into the command's outcome.
///
/// Anything other than a completion is a failure: an update script must not proceed on a shutdown
/// that was cancelled, or on a stream that simply stopped without ever confirming the world drained.
fn shutdown_outcome(last: Option<ShutdownPhase>, kind: &str) -> Result<()> {
    match last {
        Some(ShutdownPhase::Complete) => Ok(()),
        Some(ShutdownPhase::Cancelled) => {
            bail!("the {kind} was cancelled before it ran")
        }
        _ => bail!(
            "the world server stopped answering without confirming it shut down cleanly — its \
             players may not have been saved"
        ),
    }
}

/// Pings until the world server stops answering, or the confirmation budget runs out. Returns
/// whether the server actually went quiet.
async fn wait_until_unreachable(world: &mut WorldAdminServiceClient<Channel>) -> bool {
    let deadline = tokio::time::Instant::now() + SHUTDOWN_CONFIRM_TIMEOUT;
    while tokio::time::Instant::now() < deadline {
        let ping = tokio::time::timeout(SHUTDOWN_CONFIRM_PING_TIMEOUT, world.ping(PingRequest {}));
        // Either a refused/failed call or a hung one means the listener is gone. Through an SSH
        // tunnel the local port keeps accepting after the far end dies, so it is the RPC — not a TCP
        // connect — that has to be the probe.
        if !matches!(ping.await, Ok(Ok(_))) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    false
}

/// Finds a realm by selector: a numeric `realm.list` id, else a case-insensitive name match.
fn find_realm<'a>(realms: &'a [Realm], selector: &str) -> Option<&'a Realm> {
    if let Ok(id) = selector.parse::<i32>()
        && let Some(realm) = realms.iter().find(|realm| realm.id == id)
    {
        return Some(realm);
    }
    realms
        .iter()
        .find(|realm| realm.name.eq_ignore_ascii_case(selector))
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per realm subcommand; length is the command count"
)]
async fn realm(session: &mut Session<'_>, action: RealmCmd, out: &mut impl Write) -> Result<()> {
    match action {
        RealmCmd::List => {
            let realms = session
                .realmd
                .list_realms(ListRealmsRequest {})
                .await?
                .into_inner()
                .realms;
            if realms.is_empty() {
                writeln!(out, "no realms registered")?;
            }
            for realm in realms {
                let ssh = session.config.realm_ssh_host(&session.context, realm.id);
                let via = ssh.map(|h| format!(", ssh {h}")).unwrap_or_default();
                let grpc_at = session
                    .config
                    .realm_grpc_endpoint(&session.context, realm.id)
                    .map(|endpoint| format!(", grpc at {endpoint}"))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "#{} {} — {}:{} (grpc {}, type {}, builds {:?}{via}{grpc_at})",
                    realm.id,
                    realm.name,
                    realm.address,
                    realm.port,
                    realm.grpc_port,
                    realm.realm_type,
                    realm.client_builds,
                )?;
                let downloads = session
                    .realmd
                    .list_downloads(ListDownloadsRequest {
                        realm_id: Some(realm.id),
                    })
                    .await?
                    .into_inner()
                    .downloads;
                for download in &downloads {
                    write_download(out, download)?;
                }
            }
            Ok(())
        }
        RealmCmd::Add(args) => {
            let ssh_host = args.ssh_host.clone();
            let grpc_endpoint = args
                .grpc_endpoint
                .clone()
                .map(|value| validated_grpc_endpoint(value, args.grpc_port))
                .transpose()?
                .flatten();
            let realm = session
                .realmd
                .create_realm(CreateRealmRequest {
                    name: args.name,
                    address: args.address,
                    port: args.port,
                    realm_type: args.realm_type,
                    flags: args.flags,
                    client_builds: args.client_builds,
                    grpc_port: args.grpc_port,
                })
                .await?
                .into_inner();
            persist_realm_ssh(session, realm.id, ssh_host)?;
            persist_realm_grpc_endpoint(session, realm.id, grpc_endpoint)?;
            writeln!(out, "created realm #{} {}", realm.id, realm.name)?;
            Ok(())
        }
        RealmCmd::Edit { realm, fields } => {
            let realms = session
                .realmd
                .list_realms(ListRealmsRequest {})
                .await?
                .into_inner()
                .realms;
            let current = find_realm(&realms, &realm)
                .with_context(|| format!("no realm matching {realm:?}"))?
                .clone();
            let request = apply_edits(&current, &fields);
            let id = request.id;
            let updated = session.realmd.update_realm(request).await?.into_inner();
            if let Some(ssh_host) = fields.ssh_host {
                persist_realm_ssh(session, id, normalize_ssh(ssh_host))?;
            }
            if let Some(value) = fields.grpc_endpoint {
                let endpoint = validated_grpc_endpoint(value, updated.grpc_port)?;
                persist_realm_grpc_endpoint(session, id, endpoint)?;
            }
            writeln!(out, "updated realm #{} {}", updated.id, updated.name)?;
            Ok(())
        }
        RealmCmd::Delete { realm, yes } => {
            if !yes {
                bail!("refusing to delete realm {realm:?} without --yes");
            }
            let realms = session
                .realmd
                .list_realms(ListRealmsRequest {})
                .await?
                .into_inner()
                .realms;
            let target = find_realm(&realms, &realm)
                .with_context(|| format!("no realm matching {realm:?}"))?;
            let (id, name) = (target.id, target.name.clone());
            session
                .realmd
                .delete_realm(DeleteRealmRequest { id })
                .await?;
            persist_realm_ssh(session, id, None)?;
            persist_realm_grpc_endpoint(session, id, None)?;
            writeln!(out, "deleted realm #{id} {name}")?;
            Ok(())
        }
        RealmCmd::Use {
            realm,
            via,
            grpc_endpoint,
        } => {
            let realms = session
                .realmd
                .list_realms(ListRealmsRequest {})
                .await?
                .into_inner()
                .realms;
            let target = find_realm(&realms, &realm)
                .with_context(|| format!("no realm matching {realm:?}"))?;
            let (id, name, address, grpc_port) = (
                target.id,
                target.name.clone(),
                target.address.clone(),
                target.grpc_port,
            );
            if let Some(via) = via {
                persist_realm_ssh(session, id, normalize_ssh(via))?;
            }
            if let Some(value) = grpc_endpoint {
                let endpoint = validated_grpc_endpoint(value, grpc_port)?;
                persist_realm_grpc_endpoint(session, id, endpoint)?;
            }
            // Report what a world command would actually dial, so a misconfigured address shows up
            // here rather than as a connect timeout three commands later.
            let ssh_host = session
                .config
                .realm_ssh_host(&session.context, id)
                .map(str::to_owned);
            let (host, port) = world_grpc_target(
                session.config.realm_grpc_endpoint(&session.context, id),
                &address,
                grpc_port,
                ssh_host.is_some(),
            )?;
            let ssh = ssh_host
                .map(|h| format!(" via ssh {h}"))
                .unwrap_or_default();
            writeln!(
                out,
                "realm #{id} {name} → world endpoint http://{host}:{port}{ssh}"
            )?;
            Ok(())
        }
    }
}

/// Builds an [`UpdateRealmRequest`] from a realm's current state, overriding the fields the operator
/// supplied (an empty `client_builds` means "leave unchanged").
fn apply_edits(current: &Realm, edits: &RealmEditArgs) -> UpdateRealmRequest {
    UpdateRealmRequest {
        id: current.id,
        name: edits.name.clone().unwrap_or_else(|| current.name.clone()),
        address: edits
            .address
            .clone()
            .unwrap_or_else(|| current.address.clone()),
        port: edits.port.unwrap_or(current.port),
        realm_type: edits.realm_type.unwrap_or(current.realm_type),
        flags: edits.flags.unwrap_or(current.flags),
        client_builds: if edits.client_builds.is_empty() {
            current.client_builds.clone()
        } else {
            edits.client_builds.clone()
        },
        grpc_port: edits.grpc_port.unwrap_or(current.grpc_port),
    }
}

/// Persists realm `id`'s world-server SSH host under the active context, then writes the config.
fn persist_realm_ssh(session: &mut Session<'_>, id: i32, host: Option<String>) -> Result<()> {
    session
        .config
        .set_realm_ssh_host(&session.context, id, host);
    session.config.save().context("saving config")
}

/// Canonicalizes an operator-supplied world gRPC endpoint to `scheme://host:port` (empty = clear),
/// rejecting a malformed one *before* it reaches the config: a stored bad endpoint would fail every
/// later run until the operator worked out they had to clear it. The realm's `grpc_port` supplies
/// the port when the value omits one.
///
/// # Errors
/// Returns an error if the value carries a port that is not a number in `1..=65535`.
fn validated_grpc_endpoint(supplied: String, grpc_port: i32) -> Result<Option<String>> {
    let Some(supplied) = normalize_ssh(supplied) else {
        return Ok(None);
    };
    let default_port = u16::try_from(grpc_port).unwrap_or(DEFAULT_WORLD_PORT);
    Ok(Some(normalize_grpc_endpoint(&supplied, default_port)?))
}

/// Stores (or clears) realm `id`'s world gRPC endpoint under the active context and saves.
fn persist_realm_grpc_endpoint(
    session: &mut Session<'_>,
    id: i32,
    endpoint: Option<String>,
) -> Result<()> {
    session
        .config
        .set_realm_grpc_endpoint(&session.context, id, endpoint);
    session.config.save().context("saving config")
}

/// Maps an empty SSH-host string (the "clear it" sentinel) to `None`.
fn normalize_ssh(host: String) -> Option<String> {
    if host.trim().is_empty() {
        None
    } else {
        Some(host)
    }
}

/// Resolves a `--realm <id|name>` selector to a realm id, or `None` for the site-wide scope.
async fn resolve_realm_id(
    client: &mut AdminServiceClient<Channel>,
    selector: Option<&str>,
) -> Result<Option<i32>> {
    let Some(selector) = selector else {
        return Ok(None);
    };
    let realms = client
        .list_realms(ListRealmsRequest {})
        .await?
        .into_inner()
        .realms;
    let realm =
        find_realm(&realms, selector).with_context(|| format!("no realm matching {selector:?}"))?;
    Ok(Some(realm.id))
}

/// The `realm_id` filter for `ListDownloadsRequest`: `None` = every download, `Some(0)` = the
/// site-wide set, `Some(id)` = one realm.
async fn download_filter(
    client: &mut AdminServiceClient<Channel>,
    scope: &DownloadScopeArgs,
) -> Result<Option<i32>> {
    if scope.site {
        return Ok(Some(0));
    }
    resolve_realm_id(client, scope.realm.as_deref()).await
}

/// One download as `#id  label — url (kind/platform) [note]`, indented under its scope.
fn write_download(out: &mut impl Write, download: &Download) -> Result<()> {
    let kind = KindArg::from(download.kind()).as_str();
    let platform = PlatformArg::from(download.platform()).as_str();
    let note = if download.note.is_empty() {
        String::new()
    } else {
        format!(" [{}]", download.note)
    };
    writeln!(
        out,
        "    #{} {} — {} ({kind}/{platform}){note}",
        download.id, download.label, download.url,
    )?;
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per download subcommand; length is the command count"
)]
async fn download(
    session: &mut Session<'_>,
    action: DownloadCmd,
    out: &mut impl Write,
) -> Result<()> {
    match action {
        DownloadCmd::List(scope) => {
            let realm_id = download_filter(session.realmd, &scope).await?;
            let downloads = session
                .realmd
                .list_downloads(ListDownloadsRequest { realm_id })
                .await?
                .into_inner()
                .downloads;
            if downloads.is_empty() {
                writeln!(out, "no downloads configured")?;
                return Ok(());
            }
            // Name the realms once so each group heading can say more than an id.
            let realms = session
                .realmd
                .list_realms(ListRealmsRequest {})
                .await?
                .into_inner()
                .realms;
            let mut heading: Option<Option<i32>> = None;
            for entry in &downloads {
                if heading != Some(entry.realm_id) {
                    heading = Some(entry.realm_id);
                    match entry.realm_id {
                        None => writeln!(out, "site-wide")?,
                        Some(id) => {
                            let name = realms
                                .iter()
                                .find(|realm| realm.id == id)
                                .map_or("?", |realm| realm.name.as_str());
                            writeln!(out, "#{id} {name}")?;
                        }
                    }
                }
                write_download(out, entry)?;
            }
            Ok(())
        }
        DownloadCmd::Add(args) => {
            let realm_id = resolve_realm_id(session.realmd, args.realm.as_deref()).await?;
            let created = session
                .realmd
                .create_download(CreateDownloadRequest {
                    realm_id,
                    label: args.label,
                    url: args.url,
                    kind: DownloadKind::from(args.kind).into(),
                    platform: DownloadPlatform::from(args.platform).into(),
                    note: args.note,
                    sort_order: args.sort,
                })
                .await?
                .into_inner();
            writeln!(out, "added download #{} {}", created.id, created.label)?;
            Ok(())
        }
        DownloadCmd::Edit { id, fields } => {
            let current = find_download(session.realmd, id).await?;
            // `--realm` moves it to a realm, `--site` to the site-wide set, neither leaves it put.
            let realm_id = if fields.site {
                None
            } else if fields.realm.is_some() {
                resolve_realm_id(session.realmd, fields.realm.as_deref()).await?
            } else {
                current.realm_id
            };
            let updated = session
                .realmd
                .update_download(UpdateDownloadRequest {
                    id,
                    realm_id,
                    label: fields.label.unwrap_or(current.label),
                    url: fields.url.unwrap_or(current.url),
                    kind: fields
                        .kind
                        .map_or(current.kind, |kind| DownloadKind::from(kind).into()),
                    platform: fields.platform.map_or(current.platform, |platform| {
                        DownloadPlatform::from(platform).into()
                    }),
                    note: fields.note.unwrap_or(current.note),
                    sort_order: fields.sort.unwrap_or(current.sort_order),
                })
                .await?
                .into_inner();
            writeln!(out, "updated download #{} {}", updated.id, updated.label)?;
            Ok(())
        }
        DownloadCmd::Rm { id } => {
            session
                .realmd
                .delete_download(DeleteDownloadRequest { id })
                .await?;
            writeln!(out, "deleted download #{id}")?;
            Ok(())
        }
        DownloadCmd::Move { id, direction } => {
            let current = find_download(session.realmd, id).await?;
            let mut ids: Vec<i32> = session
                .realmd
                .list_downloads(ListDownloadsRequest {
                    realm_id: Some(current.realm_id.unwrap_or(0)),
                })
                .await?
                .into_inner()
                .downloads
                .iter()
                .map(|entry| entry.id)
                .collect();
            let Some(at) = ids.iter().position(|&entry| entry == id) else {
                anyhow::bail!("download #{id} is not in its own scope");
            };
            let to = match direction {
                MoveDirection::Up if at == 0 => anyhow::bail!("download #{id} is already first"),
                MoveDirection::Up => at - 1,
                MoveDirection::Down if at + 1 == ids.len() => {
                    anyhow::bail!("download #{id} is already last")
                }
                MoveDirection::Down => at + 1,
            };
            ids.swap(at, to);
            session
                .realmd
                .reorder_downloads(ReorderDownloadsRequest {
                    realm_id: current.realm_id.unwrap_or(0),
                    ids,
                })
                .await?;
            writeln!(out, "moved download #{id} to position {}", to + 1)?;
            Ok(())
        }
    }
}

/// Fetches one download by id, so an edit can merge onto its current values.
async fn find_download(client: &mut AdminServiceClient<Channel>, id: i32) -> Result<Download> {
    client
        .list_downloads(ListDownloadsRequest { realm_id: None })
        .await?
        .into_inner()
        .downloads
        .into_iter()
        .find(|entry| entry.id == id)
        .with_context(|| format!("no download #{id}"))
}

async fn portal(
    client: &mut AdminServiceClient<Channel>,
    action: PortalCmd,
    out: &mut impl Write,
) -> Result<()> {
    let PortalCmd::Registration { action } = action;
    let open = match action {
        RegistrationCmd::Open => {
            client
                .set_registration_open(SetRegistrationOpenRequest { open: true })
                .await?
                .into_inner()
                .open
        }
        RegistrationCmd::Close => {
            client
                .set_registration_open(SetRegistrationOpenRequest { open: false })
                .await?
                .into_inner()
                .open
        }
        RegistrationCmd::Status => {
            client
                .get_registration_status(GetRegistrationStatusRequest {})
                .await?
                .into_inner()
                .open
        }
    };
    writeln!(
        out,
        "registration is {}",
        if open { "open" } else { "closed" }
    )?;
    Ok(())
}

#[expect(clippy::too_many_lines, reason = "one match arm per world admin RPC")]
pub(crate) async fn world_dispatch(
    world: &mut WorldAdminServiceClient<Channel>,
    command: Command,
    out: &mut impl Write,
) -> Result<()> {
    match command {
        Command::Announce { text } => {
            world
                .announce(AnnounceRequest {
                    text: text.join(" "),
                })
                .await?;
            writeln!(out, "announced")?;
        }
        Command::OnlineList { filter } => {
            let players: Vec<_> = world
                .online_list(OnlineListRequest {})
                .await?
                .into_inner()
                .players
                .into_iter()
                .filter(|p| match filter {
                    OnlineFilter::Human => !p.is_bot,
                    OnlineFilter::Bot => p.is_bot,
                    OnlineFilter::All => true,
                })
                .collect();
            if players.is_empty() {
                writeln!(out, "no players online")?;
            }
            for player in players {
                // In `all` mode, mark bots so a mixed list stays legible.
                let tag = if player.is_bot && filter == OnlineFilter::All {
                    " [bot]"
                } else {
                    ""
                };
                writeln!(
                    out,
                    "{}{} — level {}, race {}, class {}, zone {}, map {}, account {}",
                    player.name,
                    tag,
                    player.level,
                    player.race,
                    player.class,
                    player.zone,
                    player.map_id,
                    player.account_id,
                )?;
            }
        }
        Command::Kick { character } => {
            let found = world
                .kick(KickRequest {
                    character_name: character.clone(),
                })
                .await?
                .into_inner()
                .found;
            if found {
                writeln!(out, "kicked {character}")?;
            } else {
                writeln!(out, "no online character named {character}")?;
            }
        }
        Command::Shutdown {
            delay_secs,
            cancel,
            restart,
            idle,
            wait,
        } => {
            let request = ShutdownRequest {
                delay_secs,
                cancel,
                restart,
                idle,
            };
            if wait {
                return shutdown_and_wait(world, request, out).await;
            }
            let scheduled = world.shutdown(request).await?.into_inner().scheduled;
            if cancel {
                writeln!(
                    out,
                    "{}",
                    if scheduled {
                        "timed shutdown cancelled"
                    } else {
                        "no timed shutdown was in progress"
                    }
                )?;
            } else {
                let kind = if restart { "restart" } else { "shutdown" };
                writeln!(out, "{kind} scheduled ({delay_secs}s)")?;
            }
        }
        Command::Gm { command } => {
            let (gm_command, character) = split_gm_target(&command)?;
            let response = world
                .run_gm_command(RunGmCommandRequest {
                    command: gm_command,
                    character_name: character.clone(),
                })
                .await?
                .into_inner();
            if response.ok {
                writeln!(out, "dispatched to {character}")?;
            } else {
                writeln!(out, "error: {}", response.message)?;
            }
        }
        Command::SaveAll => {
            let saved = world.save_all(SaveAllRequest {}).await?.into_inner().saved;
            writeln!(out, "saved {saved} player(s)")?;
        }
        Command::Motd { text } => {
            if text.is_empty() {
                let motd = world.get_motd(GetMotdRequest {}).await?.into_inner().motd;
                writeln!(out, "{motd}")?;
            } else {
                let motd = world
                    .set_motd(SetMotdRequest {
                        text: text.join(" "),
                    })
                    .await?
                    .into_inner()
                    .motd;
                writeln!(out, "motd set: {motd}")?;
            }
        }
        Command::Plugins { action } => plugins(world, action, out).await?,
        // Realmd-scoped commands never reach world dispatch.
        Command::Account { .. }
        | Command::Realm { .. }
        | Command::Bots { .. }
        | Command::Portal { .. }
        | Command::Download { .. }
        | Command::BanIp(_)
        | Command::UnbanIp { .. } => {
            unreachable!("realmd-scoped commands are dispatched before world dispatch")
        }
    }
    Ok(())
}

/// Splits a GM invocation `<command...> on <character>` into the dotless command and the target
/// character. The character is the single token after a trailing literal `on`.
///
/// # Errors
/// Returns an error when the trailing `on <character>` clause is missing (the world server always
/// runs a GM command as an online character).
fn split_gm_target(tokens: &[String]) -> Result<(String, String)> {
    // The clause is the last two tokens: `on <character>` (character names have no spaces); the
    // command is everything before, and must be non-empty.
    if let [command @ .., on, character] = tokens
        && on.eq_ignore_ascii_case("on")
        && !command.is_empty()
    {
        return Ok((command.join(" "), character.clone()));
    }
    Err(anyhow!(
        "a GM command needs a target character: `<command> on <character>` \
         (e.g. `additem 1234 5 on Thrall`)"
    ))
}

async fn plugins(
    world: &mut WorldAdminServiceClient<Channel>,
    action: PluginCmd,
    out: &mut impl Write,
) -> Result<()> {
    match action {
        PluginCmd::List => {
            let plugins = world
                .list_plugins(ListPluginsRequest {})
                .await?
                .into_inner()
                .plugins;
            if plugins.is_empty() {
                writeln!(out, "no plugins on disk or in the registry")?;
            }
            for plugin in plugins {
                let status = match (plugin.installed, plugin.enabled, plugin.available) {
                    (true, true, _) => "installed, enabled",
                    (true, false, _) => "installed, disabled",
                    (false, _, true) => "available",
                    (false, _, false) => "unknown",
                };
                writeln!(
                    out,
                    "{:<24} {:<10} {:<20} {}",
                    plugin.name, plugin.version, status, plugin.description
                )?;
            }
        }
        PluginCmd::Install { name } => {
            let response = world
                // `version` is deliberately left unset: the server reads it from the component's
                // own metadata, so there is nothing here for a client to get wrong.
                .install_plugin(InstallPluginRequest {
                    name: name.clone(),
                    ..Default::default()
                })
                .await?
                .into_inner();
            writeln!(
                out,
                "installed `{name}` from {} and hot-reloaded across {} map(s)",
                response.component_path, response.maps_reloaded
            )?;
        }
        PluginCmd::Uninstall { name } => {
            let response = world
                .uninstall_plugin(UninstallPluginRequest { name: name.clone() })
                .await?
                .into_inner();
            if response.found {
                writeln!(
                    out,
                    "uninstalled `{name}` and hot-reloaded across {} map(s)",
                    response.maps_reloaded
                )?;
            } else {
                writeln!(out, "no plugin named `{name}` is installed")?;
            }
        }
        // With a name, reloading is a re-install of that one component from disk (an upgrade-in-place
        // that picks up a rebuilt `<name>.wasm`); with no name, rebuild every map's whole plugin set.
        PluginCmd::Reload { name: Some(name) } => {
            let response = world
                .install_plugin(InstallPluginRequest {
                    name: name.clone(),
                    ..Default::default()
                })
                .await?
                .into_inner();
            writeln!(
                out,
                "reloaded `{name}` from {} across {} map(s)",
                response.component_path, response.maps_reloaded
            )?;
        }
        PluginCmd::Reload { name: None } => {
            let maps = world
                .reload_plugins(ReloadPluginsRequest {})
                .await?
                .into_inner()
                .maps;
            writeln!(out, "reloaded plugins across {maps} map(s)")?;
        }
        // The config family is its own sub-command tree; keeping it out of line here keeps this
        // dispatch readable as one screen of "which plugin verb was it".
        PluginCmd::Config { cmd } => plugin_config(world, cmd, out).await?,
    }
    Ok(())
}

/// `plugins config` — read or change a plugin's operator-editable settings.
///
/// Split out of [`plugins`] because it is a sub-command tree of its own, and because every arm here
/// shares the same three failure modes (see [`report_setting_change`]).
async fn plugin_config(
    world: &mut WorldAdminServiceClient<Channel>,
    action: PluginConfigCmd,
    out: &mut impl Write,
) -> Result<()> {
    match action {
        PluginConfigCmd::List { name } => {
            let response = world
                .list_plugin_settings(ListPluginSettingsRequest { name: name.clone() })
                .await?
                .into_inner();
            if !response.found {
                writeln!(out, "no plugin named `{name}` is installed")?;
                return Ok(());
            }
            if response.settings.is_empty() {
                writeln!(out, "`{name}` declares no settings")?;
                return Ok(());
            }
            writeln!(out, "settings for `{name}`:")?;
            for setting in response.settings {
                // The effective value first — that is what the plugin is actually reading — then where
                // it came from, so "why is this 6" is answerable at a glance.
                let (effective, origin) = if setting.overridden {
                    (
                        setting.value.as_str(),
                        format!("set by operator; default {}", setting.declared_value),
                    )
                } else {
                    (setting.declared_value.as_str(), "default".to_owned())
                };
                writeln!(
                    out,
                    "  {} = {effective}  ({}, {origin})",
                    setting.key, setting.value_kind,
                )?;
                if !setting.doc.is_empty() {
                    writeln!(out, "      {}", setting.doc)?;
                }
            }
        }
        PluginConfigCmd::Set { name, key, value } => {
            let response = world
                .set_plugin_setting(SetPluginSettingRequest {
                    name: name.clone(),
                    key: key.clone(),
                    value,
                    reset: false,
                })
                .await?
                .into_inner();
            report_setting_change(&name, &key, &response, false, out)?;
        }
        PluginConfigCmd::Reset { name, key } => {
            let response = world
                .set_plugin_setting(SetPluginSettingRequest {
                    name: name.clone(),
                    key: key.clone(),
                    value: String::new(),
                    reset: true,
                })
                .await?
                .into_inner();
            report_setting_change(&name, &key, &response, true, out)?;
        }
    }
    Ok(())
}

/// Reports the outcome of a `plugins config set` / `reset`.
///
/// Shared because the two differ only in wording: both can fail the same three ways (no such plugin, no
/// such declared key, a value of the wrong type), and an operator should get the same shape of answer.
fn report_setting_change(
    name: &str,
    key: &str,
    response: &SetPluginSettingResponse,
    reset: bool,
    out: &mut impl Write,
) -> anyhow::Result<()> {
    if !response.found {
        // One message for both causes: from the operator's side "that plugin does not have that
        // setting" is the same problem whichever half is missing, and `plugins config list` is the
        // answer either way.
        writeln!(
            out,
            "`{name}` has no setting `{key}` (is it installed? try `plugins config list {name}`)"
        )?;
        return Ok(());
    }
    if !response.type_error.is_empty() {
        writeln!(out, "refused: {}", response.type_error)?;
        return Ok(());
    }
    let what = if reset { "reset to" } else { "set to" };
    writeln!(
        out,
        "`{name}` {key} {what} {} across {} map(s)",
        response.effective_value, response.maps_reloaded,
    )?;
    Ok(())
}

async fn bots(
    client: &mut AdminServiceClient<Channel>,
    action: BotsCmd,
    out: &mut impl Write,
) -> Result<()> {
    match action {
        BotsCmd::Wipe { yes } => {
            if !yes {
                bail!(
                    "refusing to wipe all server-side bots without --yes (stop the world server \
                     first; it repopulates a fresh pool on next start)"
                );
            }
            let resp = client.wipe_bots(WipeBotsRequest {}).await?.into_inner();
            writeln!(
                out,
                "wiped bots: {} accounts, {} characters, {} registry rows deleted",
                resp.accounts_deleted, resp.characters_deleted, resp.registry_rows_deleted
            )?;
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per account subcommand; length is the command count"
)]
async fn account(
    client: &mut AdminServiceClient<Channel>,
    action: AccountCmd,
    out: &mut impl Write,
) -> Result<()> {
    let tz = jiff::tz::TimeZone::system();
    match action {
        AccountCmd::Create {
            name,
            password,
            email,
        } => {
            let account = client
                .create_account(CreateAccountRequest {
                    name,
                    password,
                    email: email.unwrap_or_default(),
                })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Delete { name, force } => {
            client
                .delete_account(DeleteAccountRequest {
                    name: name.clone(),
                    force,
                })
                .await?;
            writeln!(out, "deleted account {name}")?;
        }
        AccountCmd::Get { name } => {
            let account = client
                .get_account(GetAccountRequest { name })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Set {
            action: AccountSetCmd::Password { name, password },
        } => {
            let account = client
                .set_password(SetPasswordRequest {
                    name,
                    new_password: password,
                })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Set {
            action: AccountSetCmd::Gmlevel { name, level },
        } => {
            let account = client
                .set_gm_level(SetGmLevelRequest { name, level })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Set {
            action: AccountSetCmd::Expansion { name, expansion },
        } => {
            let account = client
                .set_expansion(SetExpansionRequest { name, expansion })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Lock { name, ip } => {
            let account = client
                .lock_account(LockAccountRequest {
                    name,
                    locked_ip: ip.unwrap_or_default(),
                })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Unlock { name } => {
            let account = client
                .unlock_account(UnlockAccountRequest { name })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Ban {
            name,
            reason,
            duration_secs,
            by,
        } => {
            let account = client
                .ban_account(BanAccountRequest {
                    name,
                    reason: reason.unwrap_or_default(),
                    duration_secs: duration_secs.unwrap_or(0),
                    banned_by: by.unwrap_or_default(),
                })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::Unban { name, by } => {
            let account = client
                .unban_account(UnbanAccountRequest {
                    name,
                    unbanned_by: by.unwrap_or_default(),
                })
                .await?
                .into_inner();
            account_view::print_account(out, &account, &tz)?;
        }
        AccountCmd::List {
            account,
            limit,
            kind,
        } => {
            let rows = client
                .list_account_activity(ListAccountActivityRequest {
                    account: account.unwrap_or_default(),
                    kind: AccountKindFilter::from(kind).into(),
                    limit: limit.map_or(0, |n| i32::try_from(n).unwrap_or(i32::MAX)),
                })
                .await?
                .into_inner()
                .rows;
            account_view::write_activity_table(out, &rows, &tz)?;
        }
        AccountCmd::Characters { name } => {
            let characters = client
                .list_characters(ListCharactersRequest { name })
                .await?
                .into_inner()
                .characters;
            if characters.is_empty() {
                writeln!(out, "no characters")?;
            }
            for character in characters {
                writeln!(
                    out,
                    "#{} {} (race {}, class {}, level {})",
                    character.guid,
                    character.name,
                    character.race,
                    character.class,
                    character.level,
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::{
        AccountCmd, AccountKindArg, Command, DownloadCmd, KindArg, PlatformArg, ReplLine,
        ShutdownPhase, shutdown_outcome, split_gm_target,
    };

    /// Parses one console line the way the interactive console does, so these tests exercise the
    /// real command tree rather than a hand-built value.
    fn parse(line: &str) -> Result<super::Command, clap::Error> {
        ReplLine::try_parse_from(line.split_whitespace()).map(|parsed| parsed.command)
    }

    /// Only a completion means the world actually drained. Everything else must fail the command, so
    /// a deploy script's `&&` stops rather than replacing the build under a live server.
    #[test]
    fn only_a_completed_shutdown_is_a_success() {
        // Arrange / Act / Assert
        assert!(shutdown_outcome(Some(ShutdownPhase::Complete), "shutdown").is_ok());
        assert!(shutdown_outcome(Some(ShutdownPhase::Cancelled), "shutdown").is_err());
        // The stream ended mid-countdown: the server died without confirming it saved anyone.
        assert!(shutdown_outcome(Some(ShutdownPhase::Countdown), "shutdown").is_err());
        assert!(shutdown_outcome(Some(ShutdownPhase::Draining), "shutdown").is_err());
        // The stream carried nothing at all.
        assert!(shutdown_outcome(None, "shutdown").is_err());
    }

    /// A cancellation names itself, so an operator reading a failed deploy log can tell "somebody
    /// called it off" apart from "the server fell over".
    #[test]
    fn a_cancelled_shutdown_says_so() {
        // Arrange / Act
        let err = shutdown_outcome(Some(ShutdownPhase::Cancelled), "restart")
            .expect_err("a cancellation fails");

        // Assert
        assert!(err.to_string().contains("restart was cancelled"), "{err}");
    }

    /// `--wait` blocks until the shutdown finishes; `--cancel` calls one off. Asking for both is a
    /// contradiction, and clap must reject it rather than letting one silently win.
    #[test]
    fn wait_and_cancel_are_mutually_exclusive() {
        // Arrange / Act / Assert
        assert!(parse("shutdown --wait --cancel").is_err());
        assert!(parse("shutdown --wait").is_ok());
        assert!(parse("shutdown --cancel").is_ok());
    }

    /// Only the waiting shutdown outlives a per-request deadline, and only it is refused by the
    /// console — both decisions read this one predicate.
    #[test]
    fn only_the_waiting_shutdown_waits() {
        // Arrange
        let waiting = parse("shutdown --wait").expect("parses");
        let plain = parse("shutdown --delay-secs 60").expect("parses");

        // Act / Assert
        assert!(waiting.waits_for_shutdown());
        assert!(!plain.waits_for_shutdown());
        assert!(!parse("save-all").expect("parses").waits_for_shutdown());
    }

    fn tokens(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn gm_target_splits_command_from_trailing_on_character() {
        // Arrange
        let line = tokens("additem 1234 5 on Thrall");

        // Act
        let (command, character) = split_gm_target(&line).expect("has a target");

        // Assert
        assert_eq!(command, "additem 1234 5");
        assert_eq!(character, "Thrall");
    }

    #[test]
    fn gm_target_handles_a_single_word_command() {
        let (command, character) =
            split_gm_target(&tokens("revive on Thrall")).expect("has target");
        assert_eq!(command, "revive");
        assert_eq!(character, "Thrall");
    }

    #[test]
    fn gm_target_rejects_a_missing_on_clause() {
        assert!(split_gm_target(&tokens("additem 1234 5")).is_err());
        assert!(split_gm_target(&tokens("revive")).is_err());
    }

    #[test]
    fn gm_target_uses_the_last_on_when_the_command_text_contains_on() {
        // A command whose own text contains "on" still splits on the trailing clause.
        let (command, character) =
            split_gm_target(&tokens("modify standstate 1 on Thrall")).expect("has target");
        assert_eq!(command, "modify standstate 1");
        assert_eq!(character, "Thrall");
    }

    /// The reported bug: prod's `realm.list` address is a public IP the admin gRPC never answers on,
    /// so an unconfigured direct dial goes to an unreachable host.
    #[test]
    fn a_configured_grpc_endpoint_overrides_the_realms_public_address() {
        // Arrange + Act — running on the box itself, world gRPC on loopback.
        let (host, port) =
            super::world_grpc_target(Some("http://127.0.0.1:50052"), "203.0.113.7", 50052, false)
                .expect("ok");

        // Assert
        assert_eq!((host.as_str(), port), ("127.0.0.1", 50052));
    }

    /// The canonical stored form is a full URL at both config levels; the shorthands an operator may
    /// type on the command line are filled out to it, so the file reads the same either way.
    #[test]
    fn a_typed_shorthand_is_canonicalized_to_a_full_url() {
        for (typed, expected) in [
            ("127.0.0.1", "http://127.0.0.1:50052"),
            ("127.0.0.1:50060", "http://127.0.0.1:50060"),
            ("http://10.0.0.5:50052", "http://10.0.0.5:50052"),
            ("https://world.example:443", "https://world.example:443"),
            // A pasted URL with a trailing path is still just an authority.
            ("http://10.0.0.5:50052/", "http://10.0.0.5:50052"),
            ("[::1]", "http://[::1]:50052"),
        ] {
            let got = super::normalize_grpc_endpoint(typed, 50052).expect("normalize");
            assert_eq!(got, expected, "typed {typed:?}");
        }
    }

    /// `validated_grpc_endpoint` is what the CLI and the TUI form both store through.
    #[test]
    fn a_stored_endpoint_is_canonical_and_an_empty_one_clears() {
        assert_eq!(
            super::validated_grpc_endpoint("127.0.0.1".to_owned(), 50052).expect("ok"),
            Some("http://127.0.0.1:50052".to_owned())
        );
        assert_eq!(
            super::validated_grpc_endpoint("   ".to_owned(), 50052).expect("ok"),
            None
        );
        assert!(super::validated_grpc_endpoint("10.0.0.5:nope".to_owned(), 50052).is_err());
    }

    /// A context's realmd endpoint accepts the same shorthands, defaulting to realmd's port.
    #[test]
    fn a_context_endpoint_defaults_to_the_realmd_port() {
        let got = super::normalize_grpc_endpoint("127.0.0.1", super::DEFAULT_REALMD_PORT)
            .expect("normalize");
        assert_eq!(got, "http://127.0.0.1:50051");
    }

    #[test]
    fn an_endpoint_without_a_host_is_rejected() {
        assert!(super::normalize_grpc_endpoint("http://", 50052).is_err());
        assert!(super::normalize_grpc_endpoint("", 50052).is_err());
    }

    #[test]
    fn without_an_override_a_direct_dial_still_uses_the_realm_address() {
        let (host, port) =
            super::world_grpc_target(None, "203.0.113.7:8085", 50052, false).expect("ok");
        assert_eq!((host.as_str(), port), ("203.0.113.7", 50052));
    }

    /// A bastion forwards to the far end's loopback, never to the client-facing game address.
    #[test]
    fn without_an_override_a_tunnel_targets_the_far_ends_loopback() {
        let (host, port) = super::world_grpc_target(None, "203.0.113.7", 50052, true).expect("ok");
        assert_eq!((host.as_str(), port), (super::LOOPBACK, 50052));
    }

    /// Behind a bastion the world may sit on a *third* internal box, not the bastion's loopback.
    #[test]
    fn an_override_redirects_the_far_end_of_a_tunnel_too() {
        let (host, port) =
            super::world_grpc_target(Some("http://10.0.0.5:50052"), "203.0.113.7", 50052, true)
                .expect("ok");
        assert_eq!((host.as_str(), port), ("10.0.0.5", 50052));
    }

    #[test]
    fn an_override_may_carry_its_own_port() {
        let (host, port) =
            super::world_grpc_target(Some("http://10.0.0.5:50060"), "203.0.113.7", 50052, false)
                .expect("ok");
        assert_eq!((host.as_str(), port), ("10.0.0.5", 50060));
    }

    /// An empty override is the "cleared" sentinel, not a hostname.
    #[test]
    fn a_blank_override_falls_back_to_the_realm_address() {
        let (host, _) =
            super::world_grpc_target(Some("   "), "203.0.113.7", 50052, false).expect("ok");
        assert_eq!(host, "203.0.113.7");
    }

    /// An IPv6 literal's own colons must not be mistaken for a port separator.
    #[test]
    fn an_ipv6_literal_override_keeps_its_colons() {
        let (host, port) =
            super::world_grpc_target(Some("http://[::1]"), "203.0.113.7", 50052, false)
                .expect("ok");
        assert_eq!((host.as_str(), port), ("[::1]", 50052));

        let (host, port) =
            super::world_grpc_target(Some("http://[::1]:50060"), "203.0.113.7", 50052, false)
                .expect("ok");
        assert_eq!((host.as_str(), port), ("[::1]", 50060));
    }

    #[test]
    fn a_non_numeric_or_zero_port_in_an_override_is_rejected() {
        for bad in [
            "http://10.0.0.5:http",
            "http://10.0.0.5:0",
            "http://10.0.0.5:99999",
        ] {
            assert!(
                super::world_grpc_target(Some(bad), "203.0.113.7", 50052, false).is_err(),
                "{bad} should be rejected"
            );
        }
    }

    /// `realm.list.grpc_port` is an `i32` column; a nonsense value falls back rather than panicking.
    #[test]
    fn an_out_of_range_grpc_port_falls_back_to_the_default() {
        let (_, port) = super::world_grpc_target(None, "203.0.113.7", -1, false).expect("ok");
        assert_eq!(port, super::DEFAULT_WORLD_PORT);
    }

    /// `download list` prints the kind and platform back; if the printed spelling ever drifted from
    /// the flag's, copying a value out of the listing into `--kind` would stop working.
    #[test]
    fn every_kind_prints_the_name_its_flag_accepts() {
        for kind in [
            KindArg::Client,
            KindArg::Addons,
            KindArg::Tools,
            KindArg::Patch,
        ] {
            let flag_name = clap::ValueEnum::to_possible_value(&kind)
                .expect("every KindArg variant is selectable");
            assert_eq!(flag_name.get_name(), kind.as_str());
        }
    }

    #[test]
    fn every_platform_prints_the_name_its_flag_accepts() {
        for platform in [
            PlatformArg::Any,
            PlatformArg::Windows,
            PlatformArg::Macos,
            PlatformArg::Linux,
        ] {
            let flag_name = clap::ValueEnum::to_possible_value(&platform)
                .expect("every PlatformArg variant is selectable");
            assert_eq!(flag_name.get_name(), platform.as_str());
        }
    }

    #[test]
    fn adding_a_download_without_a_realm_is_site_wide() {
        // Arrange / Act
        let parsed = parse("download add --label Addons --url https://example.com/a.zip");

        // Assert
        let Ok(Command::Download {
            action: DownloadCmd::Add(args),
        }) = parsed
        else {
            panic!("expected a download add command");
        };
        assert_eq!(args.realm, None, "no --realm means the site-wide scope");
    }

    #[test]
    fn a_listing_cannot_be_both_realm_scoped_and_site_wide() {
        // `--realm` and `--site` name different scopes; clap must reject the pair rather than let
        // one silently win.
        assert!(parse("download list --realm 1 --site").is_err());
    }

    #[test]
    fn an_unknown_download_kind_is_refused_at_parse_time() {
        assert!(
            parse("download add --label X --url https://e.com/x.zip --kind screensaver").is_err()
        );
    }

    #[test]
    fn a_bare_account_list_covers_every_player_account() {
        // Arrange / Act
        let parsed = parse("account list");

        // Assert — players only, no account filter, no cap.
        let Ok(Command::Account {
            action:
                AccountCmd::List {
                    account,
                    limit,
                    kind,
                },
        }) = parsed
        else {
            panic!("expected an account list command");
        };
        assert_eq!(kind, AccountKindArg::Player);
        assert_eq!(account, None);
        assert_eq!(limit, None);
    }

    #[test]
    fn account_list_takes_a_kind_an_account_and_a_limit() {
        let Ok(Command::Account {
            action:
                AccountCmd::List {
                    account,
                    limit,
                    kind,
                },
        }) = parse("account list --kind all --account carl --limit 5")
        else {
            panic!("expected an account list command");
        };
        assert_eq!(kind, AccountKindArg::All);
        assert_eq!(account.as_deref(), Some("carl"));
        assert_eq!(limit, Some(5));
        assert!(
            parse("account list --kind npc").is_err(),
            "unknown kinds are refused"
        );
        assert!(
            parse("account list --limit -1").is_err(),
            "a negative cap is refused"
        );
    }
}
