//! The interactive admin console (the default when `mangos-admin` runs with no subcommand).
//!
//! A ratatui terminal UI: an output/log pane, an input line with command history, and a live
//! autocomplete popup. Completion is driven by the CLI's own clap command tree (commands →
//! subcommands → flags, each labelled with its description) and, at name-argument positions, by
//! dynamic server data — account names (`ListAccounts`), realm names (`ListRealms`), online
//! character names (`OnlineList`), and, once a realm is targeted, that world server's plugin names
//! (`ListPlugins`, filtered by install state) — fetched over gRPC on demand and cached for a few
//! seconds so the sync completer can read them. World-scoped commands (announce/kick/shutdown/…/gm/
//! plugins) are hidden until a realm is targeted (Ctrl-R, or `realm use <id|name>`). Each entered
//! line is parsed with the same [`crate::ReplLine`] parser and dispatched through [`crate::run`].

use std::io::{self, Stdout, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use admin_proto::v1::admin_service_client::AdminServiceClient;
use admin_proto::v1::world_admin_service_client::WorldAdminServiceClient;
use admin_proto::v1::{
    CreateDownloadRequest, CreateRealmRequest, DeleteDownloadRequest, DeleteRealmRequest,
    DownloadKind, DownloadPlatform, ListAccountsRequest, ListDownloadsRequest, ListPluginsRequest,
    ListRealmsRequest, OnlineListRequest, PluginInfo, ReorderDownloadsRequest,
    UpdateDownloadRequest, UpdateRealmRequest,
};
use anyhow::{Context, Result};
use clap::CommandFactory;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use crossterm::{event, execute};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};
use tonic::transport::Channel;

use crate::config::Config;

/// Runs the interactive console against the realmd admin endpoint `endpoint` until the operator
/// quits (Esc / Ctrl-C / Ctrl-D). `config`/`context` carry the persistent settings of the active
/// realmd environment (per-realm SSH hosts, last realm) and are written back as the operator
/// targets realms.
///
/// # Errors
/// Returns an error if the endpoint is unreachable or the terminal cannot be driven.
pub(crate) async fn run(
    endpoint: String,
    realmd_bastion: Option<String>,
    config: Config,
    context: String,
) -> Result<()> {
    let mut client = crate::connect_admin(&endpoint).await?;

    let mut app = App::new(&endpoint, realmd_bastion, config, context);
    app.restore_last_realm(&mut client).await;

    let mut terminal = enter_terminal().context("entering the terminal UI")?;
    let result = event_loop(&mut terminal, &mut client, &mut app).await;
    // Restore the terminal regardless of how the loop ended.
    restore_terminal();
    result
}

/// Enters raw mode + the alternate screen and installs a panic hook that restores the terminal
/// before the panic message prints (so a crash never leaves the operator's terminal wedged).
fn enter_terminal() -> Result<Terminal<CrosstermBackend<Stdout>>> {
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        original_hook(info);
    }));
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    Ok(Terminal::new(CrosstermBackend::new(stdout))?)
}

/// Best-effort restore of the terminal (raw mode off, leave the alternate screen). Also used to
/// suspend the UI while an interactive SSH prompt runs on the plain terminal.
fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
}

/// Best-effort re-entry into the console UI after a suspend (raw mode on, alternate screen).
fn resume_terminal() {
    let _ = enable_raw_mode();
    let _ = execute!(io::stdout(), EnterAlternateScreen);
}

/// Whether the loop should keep running after an event.
enum Flow {
    Continue,
    Quit,
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    client: &mut AdminServiceClient<Channel>,
    app: &mut App,
) -> Result<()> {
    // A blocking task reads terminal events and forwards them to this async loop, so the loop can
    // `.await` gRPC dispatch without blocking on input. It pauses (without touching stdin) while the
    // terminal is suspended for an interactive SSH prompt, so the prompt has stdin to itself.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let reader_paused = Arc::clone(&app.reader_paused);
    tokio::task::spawn_blocking(move || {
        loop {
            if reader_paused.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            match event::poll(Duration::from_millis(50)) {
                Ok(true) => match event::read() {
                    Ok(event) => {
                        if tx.send(event).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(_) => break,
            }
        }
    });

    loop {
        // A redraw from scratch after the terminal was suspended for a prompt.
        if std::mem::take(&mut app.needs_clear) {
            terminal.clear()?;
        }
        terminal.draw(|frame| app.render(frame))?;
        let Some(event) = rx.recv().await else {
            break;
        };
        if let Event::Key(key) = event {
            // On most terminals only Press is reported; guard against Release double-firing.
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if let Flow::Quit = app.handle_key(key, client).await {
                break;
            }
        }
    }
    Ok(())
}

/// One autocomplete entry. `value` is what gets inserted into the input line; `label` is what the
/// popup shows — for commands/flags it appends the description, for plugins the version + a
/// description hint, so the operator sees the metadata while only `value` is inserted.
#[derive(Clone)]
struct Suggestion {
    value: String,
    label: String,
}

impl Suggestion {
    /// A plain entry whose popup label is just the inserted value (account/realm/character names).
    fn plain(value: String) -> Self {
        Self {
            label: value.clone(),
            value,
        }
    }
}

/// A short-lived cache of a name list fetched over gRPC, so the completer can read it synchronously.
#[derive(Default)]
struct NameCache {
    fetched: Option<std::time::Instant>,
    names: Vec<String>,
}

impl NameCache {
    /// Whether the cache was filled within the last 5 seconds.
    fn is_fresh(&self) -> bool {
        self.fetched
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5))
    }

    fn set(&mut self, names: Vec<String>) {
        self.names = names;
        self.fetched = Some(std::time::Instant::now());
    }
}

/// A short-lived cache of the targeted realm's plugin list (`ListPlugins`), so the completer can
/// read it synchronously and filter by install state for each plugin command.
#[derive(Default)]
struct PluginCache {
    fetched: Option<std::time::Instant>,
    plugins: Vec<PluginInfo>,
}

impl PluginCache {
    /// Whether the cache was filled within the last 5 seconds.
    fn is_fresh(&self) -> bool {
        self.fetched
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(5))
    }

    fn set(&mut self, plugins: Vec<PluginInfo>) {
        self.plugins = plugins;
        self.fetched = Some(std::time::Instant::now());
    }
}

/// The world-scoped top-level commands: hidden from completion until a realm is targeted, since they
/// act on a specific world server. Names are as clap renders them (kebab-case).
const REALM_GATED_COMMANDS: [&str; 8] = [
    "announce",
    "online-list",
    "kick",
    "shutdown",
    "gm",
    "save-all",
    "motd",
    "plugins",
];

/// One realm in the picker overlay — the full `realm.list` row, so the edit form can prefill from it.
#[derive(Clone)]
struct RealmEntry {
    id: i32,
    name: String,
    address: String,
    port: i32,
    realm_type: i32,
    flags: i32,
    client_builds: Vec<i32>,
    grpc_port: i32,
}

impl RealmEntry {
    /// The world gRPC endpoint for this realm (`address` host + `grpc_port`).
    fn world_endpoint(&self) -> String {
        let host = self.address.split(':').next().unwrap_or(&self.address);
        format!("http://{host}:{}", self.grpc_port)
    }
}

/// What pressing Enter in the realm picker does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PickerMode {
    /// Target the realm (the default, Ctrl-R / `realm use`).
    Target,
    /// Open the edit form for the realm.
    Edit,
    /// Open the delete confirmation for the realm.
    Delete,
    /// Open the realm's downloads editor.
    Downloads,
}

/// The modal realm picker: the fetched realms, the highlighted row, and what Enter does.
struct RealmPicker {
    realms: Vec<RealmEntry>,
    selected: usize,
    mode: PickerMode,
}

/// The selectable realm types, as `(label, realm.list.realm_type)`. upstream: the realm-list type.
const REALM_TYPES: [(&str, i32); 4] = [("Normal", 0), ("PvP", 1), ("RP", 6), ("RP-PvP", 8)];

/// The `realm.list.flags` bit for the "recommended" badge. upstream: `RealmFlag::RECOMMENDED`.
const REALM_FLAG_RECOMMENDED: i32 = 0x40;
/// The `realm.list.flags` bit for the "new players" badge. upstream: `RealmFlag::NEW_PLAYERS`.
const REALM_FLAG_NEW_PLAYERS: i32 = 0x20;

/// One field of the realm form, in focus order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FormField {
    Name,
    Address,
    Port,
    GrpcPort,
    RealmType,
    Recommended,
    NewPlayers,
    ClientBuilds,
    SshHost,
    GrpcEndpoint,
}

/// The fields of the realm form in display/focus order.
const FORM_FIELDS: [FormField; 10] = [
    FormField::Name,
    FormField::Address,
    FormField::Port,
    FormField::GrpcPort,
    FormField::RealmType,
    FormField::Recommended,
    FormField::NewPlayers,
    FormField::ClientBuilds,
    FormField::SshHost,
    FormField::GrpcEndpoint,
];

impl FormField {
    /// Whether the field holds free text (vs the realm-type select or a flag toggle).
    const fn is_text(self) -> bool {
        matches!(
            self,
            FormField::Name
                | FormField::Address
                | FormField::Port
                | FormField::GrpcPort
                | FormField::ClientBuilds
                | FormField::SshHost
                | FormField::GrpcEndpoint
        )
    }

    /// The field's display label.
    const fn label(self) -> &'static str {
        match self {
            FormField::Name => "name",
            FormField::Address => "address",
            FormField::Port => "port",
            FormField::GrpcPort => "grpc port",
            FormField::RealmType => "type",
            FormField::Recommended => "recommended",
            FormField::NewPlayers => "new players",
            FormField::ClientBuilds => "client builds",
            FormField::SshHost => "ssh host",
            FormField::GrpcEndpoint => "grpc endpoint",
        }
    }
}

/// The modal realm add/edit form (Ctrl-S submits, Esc cancels, Tab/↑↓ moves, Space toggles selects).
struct RealmForm {
    /// `None` = adding a new realm; `Some(id)` = editing that realm.
    edit_id: Option<i32>,
    /// Flag bits not surfaced as toggles (preserved across an edit).
    other_flags: i32,
    name: String,
    address: String,
    port: String,
    grpc_port: String,
    /// Index into [`REALM_TYPES`].
    realm_type: usize,
    recommended: bool,
    new_players: bool,
    /// Space/comma-separated client builds, parsed on submit.
    client_builds: String,
    ssh_host: String,
    /// Where the world gRPC listens (`http://host:port`), if not the client-facing `address`.
    /// Stored in the tool config, not `realm.list`. Empty = derive it from `address`/the bastion.
    grpc_endpoint: String,
    /// The focused field (index into [`FORM_FIELDS`]).
    focus: usize,
    /// The last validation error, shown under the form.
    error: Option<String>,
}

impl RealmForm {
    /// A blank form pre-filled with the defaults for a new realm.
    fn new_add() -> Self {
        Self {
            edit_id: None,
            other_flags: 0,
            name: String::new(),
            address: String::new(),
            port: crate::DEFAULT_GAME_PORT.to_string(),
            grpc_port: crate::DEFAULT_WORLD_PORT.to_string(),
            realm_type: 0,
            recommended: false,
            new_players: false,
            client_builds: crate::DEFAULT_CLIENT_BUILD.to_string(),
            ssh_host: String::new(),
            grpc_endpoint: String::new(),
            focus: 0,
            error: None,
        }
    }

    /// A form pre-filled from an existing realm and its stored world-server settings for editing.
    fn from_entry(entry: &RealmEntry, ssh_host: Option<&str>, grpc_endpoint: Option<&str>) -> Self {
        let realm_type = REALM_TYPES
            .iter()
            .position(|(_, ty)| *ty == entry.realm_type)
            .unwrap_or(0);
        let builds = entry
            .client_builds
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        Self {
            edit_id: Some(entry.id),
            other_flags: entry.flags & !(REALM_FLAG_RECOMMENDED | REALM_FLAG_NEW_PLAYERS),
            name: entry.name.clone(),
            address: entry.address.clone(),
            port: entry.port.to_string(),
            grpc_port: entry.grpc_port.to_string(),
            realm_type,
            recommended: entry.flags & REALM_FLAG_RECOMMENDED != 0,
            new_players: entry.flags & REALM_FLAG_NEW_PLAYERS != 0,
            client_builds: builds,
            ssh_host: ssh_host.unwrap_or_default().to_owned(),
            grpc_endpoint: grpc_endpoint.unwrap_or_default().to_owned(),
            focus: 0,
            error: None,
        }
    }

    /// The flag bitmask from the toggles plus the preserved bits.
    fn flags(&self) -> i32 {
        self.other_flags
            | if self.recommended {
                REALM_FLAG_RECOMMENDED
            } else {
                0
            }
            | if self.new_players {
                REALM_FLAG_NEW_PLAYERS
            } else {
                0
            }
    }

    /// Cycles the realm-type selection one step forward or backward.
    fn cycle_type(&mut self, forward: bool) {
        let n = REALM_TYPES.len();
        self.realm_type = if forward {
            (self.realm_type + 1) % n
        } else {
            (self.realm_type + n - 1) % n
        };
    }

    /// The mutable text buffer for `field`, or `None` for the non-text (select/toggle) fields.
    fn text_field(&mut self, field: FormField) -> Option<&mut String> {
        match field {
            FormField::Name => Some(&mut self.name),
            FormField::Address => Some(&mut self.address),
            FormField::Port => Some(&mut self.port),
            FormField::GrpcPort => Some(&mut self.grpc_port),
            FormField::ClientBuilds => Some(&mut self.client_builds),
            FormField::SshHost => Some(&mut self.ssh_host),
            FormField::GrpcEndpoint => Some(&mut self.grpc_endpoint),
            FormField::RealmType | FormField::Recommended | FormField::NewPlayers => None,
        }
    }
}

/// The validated realm fields parsed out of a [`RealmForm`] on submit.
struct RealmFormValues {
    name: String,
    address: String,
    port: i32,
    grpc_port: i32,
    realm_type: i32,
    flags: i32,
    client_builds: Vec<i32>,
    /// The world-server SSH host (empty = none), stored in the tool config, not `realm.list`.
    ssh_host: Option<String>,
    /// The world gRPC endpoint (empty = derive it), stored in the tool config, not `realm.list`.
    grpc_endpoint: Option<String>,
}

/// What a delete confirmation is about. Both flows share the modal; only the RPC and the sentence
/// differ.
enum DeleteTarget {
    /// A realm, and everything that cascades off it.
    Realm(i32),
    /// One download, returning to its scope's editor afterwards.
    Download { id: i32, scope: DownloadScope },
}

/// The modal delete confirmation (y / N).
struct ConfirmDelete {
    target: DeleteTarget,
    name: String,
}

/// Which downloads the editor is showing.
#[derive(Clone, PartialEq, Eq)]
enum DownloadScope {
    /// One realm's downloads, as `(id, name)` so the title can name it.
    Realm(i32, String),
    /// The downloads tied to no realm.
    SiteWide,
}

impl DownloadScope {
    /// How this scope is spelled on the wire: a realm id, or `0` for the site-wide set.
    fn realm_id(&self) -> i32 {
        match self {
            Self::Realm(id, _) => *id,
            Self::SiteWide => 0,
        }
    }

    /// The scope's name, for the overlay title.
    fn title(&self) -> &str {
        match self {
            Self::Realm(_, name) => name,
            Self::SiteWide => "site-wide",
        }
    }
}

/// One row in the downloads editor — enough to redraw the list and prefill the edit form.
#[derive(Clone)]
struct DownloadEntry {
    id: i32,
    label: String,
    url: String,
    kind: crate::KindArg,
    platform: crate::PlatformArg,
    note: String,
    sort_order: i32,
}

/// The downloads editor: one scope's rows and the highlighted one.
struct DownloadList {
    scope: DownloadScope,
    entries: Vec<DownloadEntry>,
    selected: usize,
}

/// The selectable download kinds, in cycle order.
const DOWNLOAD_KINDS: [crate::KindArg; 4] = [
    crate::KindArg::Client,
    crate::KindArg::Addons,
    crate::KindArg::Tools,
    crate::KindArg::Patch,
];

/// The selectable download platforms, in cycle order.
const DOWNLOAD_PLATFORMS: [crate::PlatformArg; 4] = [
    crate::PlatformArg::Any,
    crate::PlatformArg::Windows,
    crate::PlatformArg::Macos,
    crate::PlatformArg::Linux,
];

/// One field of the download form, in focus order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DownloadField {
    Label,
    Url,
    Kind,
    Platform,
    Note,
}

/// The fields of the download form in display/focus order.
const DOWNLOAD_FIELDS: [DownloadField; 5] = [
    DownloadField::Label,
    DownloadField::Url,
    DownloadField::Kind,
    DownloadField::Platform,
    DownloadField::Note,
];

impl DownloadField {
    /// Whether the field holds free text (vs one of the two selects).
    const fn is_text(self) -> bool {
        matches!(self, Self::Label | Self::Url | Self::Note)
    }

    /// The field's display label.
    const fn label(self) -> &'static str {
        match self {
            Self::Label => "label",
            Self::Url => "url",
            Self::Kind => "kind",
            Self::Platform => "platform",
            Self::Note => "note",
        }
    }
}

/// The add/edit form for one download.
struct DownloadForm {
    /// The scope the row belongs to, carried so saving can reopen that scope's list.
    scope: DownloadScope,
    /// The row being edited; `None` adds a new one at the end of the scope.
    edit_id: Option<i32>,
    label: String,
    url: String,
    /// Index into [`DOWNLOAD_KINDS`].
    kind: usize,
    /// Index into [`DOWNLOAD_PLATFORMS`].
    platform: usize,
    note: String,
    /// The slot this row holds in its scope. An edit keeps the row where it is; a new row is
    /// appended past the last one. Reordering is the list's job (`K`/`J`), never the form's.
    sort_order: i32,
    /// Index into [`DOWNLOAD_FIELDS`] of the focused field.
    focus: usize,
    error: Option<String>,
}

impl DownloadForm {
    /// A blank form that appends a new download to `scope`, after the `existing` rows already there.
    fn new_add(scope: DownloadScope, existing: usize) -> Self {
        Self {
            scope,
            edit_id: None,
            label: String::new(),
            url: String::new(),
            kind: 0,
            platform: 0,
            note: String::new(),
            sort_order: i32::try_from(existing).unwrap_or(i32::MAX),
            focus: 0,
            error: None,
        }
    }

    /// A form pre-filled from an existing row.
    fn from_entry(scope: DownloadScope, entry: &DownloadEntry) -> Self {
        Self {
            scope,
            edit_id: Some(entry.id),
            label: entry.label.clone(),
            url: entry.url.clone(),
            kind: DOWNLOAD_KINDS
                .iter()
                .position(|k| k.as_str() == entry.kind.as_str())
                .unwrap_or(0),
            platform: DOWNLOAD_PLATFORMS
                .iter()
                .position(|p| p.as_str() == entry.platform.as_str())
                .unwrap_or(0),
            note: entry.note.clone(),
            sort_order: entry.sort_order,
            focus: 0,
            error: None,
        }
    }

    /// Cycles the select at `field` one step forward or backward.
    fn cycle(&mut self, field: DownloadField, forward: bool) {
        let (slot, len) = match field {
            DownloadField::Kind => (&mut self.kind, DOWNLOAD_KINDS.len()),
            DownloadField::Platform => (&mut self.platform, DOWNLOAD_PLATFORMS.len()),
            DownloadField::Label | DownloadField::Url | DownloadField::Note => return,
        };
        *slot = if forward {
            (*slot + 1) % len
        } else {
            (*slot + len - 1) % len
        };
    }

    /// The mutable text buffer for `field`, or `None` for the selects.
    fn text_field(&mut self, field: DownloadField) -> Option<&mut String> {
        match field {
            DownloadField::Label => Some(&mut self.label),
            DownloadField::Url => Some(&mut self.url),
            DownloadField::Note => Some(&mut self.note),
            DownloadField::Kind | DownloadField::Platform => None,
        }
    }
}

/// The modal overlay currently drawn over the console, if any.
///
/// Exactly one modal is open at a time, so they share a single field: three independent `Option`s
/// let "picker and form both open" be representable, and the key router would have had to keep
/// picking a winner.
enum Overlay {
    /// The realm picker (Ctrl-R, `realm edit`/`delete` without a selector).
    Picker(RealmPicker),
    /// The realm add/edit form. Boxed: it is by far the largest variant, and a modal is opened
    /// once per keypress, so the allocation is free next to keeping every other variant small.
    Form(Box<RealmForm>),
    /// The delete confirmation, for a realm or a download.
    Confirm(ConfirmDelete),
    /// One scope's downloads (`download` / `download site`).
    Downloads(DownloadList),
    /// The add/edit form for one download. Boxed for the same reason as [`Self::Form`].
    DownloadForm(Box<DownloadForm>),
}

/// The console's state.
struct App {
    /// The current input line, as characters (so the cursor is a simple index).
    input: Vec<char>,
    /// Cursor position within `input`.
    cursor: usize,
    /// The scrollback log of command output.
    log: Vec<String>,
    /// Entered command history (newest last).
    history: Vec<String>,
    /// Position while browsing history with Up/Down (`None` = editing a fresh line).
    history_pos: Option<usize>,
    /// Current autocomplete suggestions for the token under the cursor.
    suggestions: Vec<Suggestion>,
    /// The highlighted suggestion in the popup.
    suggestion: usize,
    /// Cached account names (realmd `ListAccounts`) for argument completion.
    accounts: NameCache,
    /// Cached realm names (realmd `ListRealms`).
    realms: NameCache,
    /// Cached online character names (world `OnlineList`).
    characters: NameCache,
    /// Cached plugin list of the targeted realm's world server (`ListPlugins`). Populated only while
    /// a realm is selected.
    plugins: PluginCache,
    /// A lazily-connected world client for character/plugin-name completion (the targeted endpoint).
    world: Option<WorldAdminServiceClient<Channel>>,
    /// The world gRPC endpoint used for completion and world-scoped commands (set on realm select);
    /// the local end of [`App::world_tunnel`] when the targeted realm is tunnelled.
    world_endpoint: String,
    /// A human-readable description of the *remote* world target for the status widget — the realm's
    /// gRPC port on its host/bastion, with the local forward port as a hint. Set on realm select.
    world_remote: String,
    /// The SSH tunnel to the targeted realm's world server, held while that realm is targeted.
    world_tunnel: Option<crate::ssh::Tunnel>,
    /// The id of the realm currently targeted (via the picker or `realm use`), if any.
    selected_realm_id: Option<i32>,
    /// The name of the realm currently targeted, for the prompt; `None` = none.
    selected_realm: Option<String>,
    /// The persistent config of the active realmd environment (per-realm SSH hosts, last realm).
    config: Config,
    /// The active context name (which environment in `config` we read/write).
    context: String,
    /// The realmd gRPC endpoint actually dialed (the local end of its tunnel when bastioned).
    realmd_endpoint: String,
    /// The SSH bastion the realmd connection tunnels through, for the status widget (`None` = direct).
    realmd_bastion: Option<String>,
    /// The modal overlay drawn over the console, when one is open.
    overlay: Option<Overlay>,
    /// Pauses the key-reader task while the terminal is suspended for an interactive SSH prompt.
    reader_paused: Arc<AtomicBool>,
    /// Set after the terminal is restored from a suspend, so the event loop clears + redraws it.
    needs_clear: bool,
}

impl App {
    fn new(
        endpoint: &str,
        realmd_bastion: Option<String>,
        config: Config,
        context: String,
    ) -> Self {
        let log = vec![
            format!("mangos-admin console [{context}] — connected to {endpoint}"),
            "Tab completes, ↑/↓ history, Ctrl-W deletes a word, Esc/Ctrl-C quits.".to_owned(),
            "Ctrl-R targets a realm (or `realm use <id|name>`); Ctrl-O reopens tunnels. Try: help"
                .to_owned(),
            "`download` edits the targeted realm's download links; `download site` the shared ones."
                .to_owned(),
        ];
        Self {
            input: Vec::new(),
            cursor: 0,
            log,
            history: Vec::new(),
            history_pos: None,
            suggestions: Vec::new(),
            suggestion: 0,
            accounts: NameCache::default(),
            realms: NameCache::default(),
            characters: NameCache::default(),
            plugins: PluginCache::default(),
            world: None,
            // Defaults to the local world gRPC endpoint until a realm is targeted.
            world_endpoint: format!("http://127.0.0.1:{}", crate::DEFAULT_WORLD_PORT),
            world_remote: String::new(),
            world_tunnel: None,
            selected_realm_id: None,
            selected_realm: None,
            config,
            context,
            realmd_endpoint: endpoint.to_owned(),
            realmd_bastion,
            overlay: None,
            reader_paused: Arc::new(AtomicBool::new(false)),
            needs_clear: false,
        }
    }

    /// The input as a string.
    fn line(&self) -> String {
        self.input.iter().collect()
    }

    /// Re-targets the realm remembered in the config (`last_realm`) on startup, if it still exists.
    async fn restore_last_realm(&mut self, client: &mut AdminServiceClient<Channel>) {
        let Some(id) = self.config.last_realm(&self.context) else {
            return;
        };
        if let Ok(realms) = self.fetch_realms(client).await
            && let Some(entry) = realms.into_iter().find(|r| r.id == id)
        {
            self.apply_realm(&entry).await;
        }
    }

    /// Routes a key to the open modal overlay. Returns `Some` when a modal consumed the key, `None`
    /// when none is open.
    async fn handle_modal_key(
        &mut self,
        key: KeyEvent,
        client: &mut AdminServiceClient<Channel>,
    ) -> Option<Flow> {
        let overlay = self.overlay.as_ref()?;
        // Ctrl-C/D still quits from inside a modal.
        if let (KeyCode::Char('c' | 'd'), KeyModifiers::CONTROL) = (key.code, key.modifiers) {
            return Some(Flow::Quit);
        }
        match overlay {
            Overlay::Confirm(_) => self.handle_confirm_key(key, client).await,
            Overlay::Form(_) => self.handle_form_key(key, client).await,
            Overlay::Picker(_) => self.handle_picker_key(key, client).await,
            Overlay::Downloads(_) => self.handle_download_list_key(key, client).await,
            Overlay::DownloadForm(_) => self.handle_download_form_key(key, client).await,
        }
        Some(Flow::Continue)
    }

    /// The open realm form, when the form is the overlay showing.
    fn form(&self) -> Option<&RealmForm> {
        match &self.overlay {
            Some(Overlay::Form(form)) => Some(form),
            _ => None,
        }
    }

    /// The open realm form, mutably.
    fn form_mut(&mut self) -> Option<&mut RealmForm> {
        match &mut self.overlay {
            Some(Overlay::Form(form)) => Some(form),
            _ => None,
        }
    }

    /// The open realm picker, mutably.
    fn picker_mut(&mut self) -> Option<&mut RealmPicker> {
        match &mut self.overlay {
            Some(Overlay::Picker(picker)) => Some(picker),
            _ => None,
        }
    }

    /// The open downloads editor, mutably.
    fn downloads_mut(&mut self) -> Option<&mut DownloadList> {
        match &mut self.overlay {
            Some(Overlay::Downloads(list)) => Some(list),
            _ => None,
        }
    }

    /// The open download form, mutably.
    fn download_form_mut(&mut self) -> Option<&mut DownloadForm> {
        match &mut self.overlay {
            Some(Overlay::DownloadForm(form)) => Some(form),
            _ => None,
        }
    }

    async fn handle_key(
        &mut self,
        key: KeyEvent,
        client: &mut AdminServiceClient<Channel>,
    ) -> Flow {
        // An open modal (confirm / form / picker) captures the key first.
        if let Some(flow) = self.handle_modal_key(key, client).await {
            return flow;
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char('c' | 'd'), KeyModifiers::CONTROL) => return Flow::Quit,
            (KeyCode::Char('r'), KeyModifiers::CONTROL) => {
                self.open_picker(PickerMode::Target, client).await;
                return Flow::Continue;
            }
            (KeyCode::Char('o'), KeyModifiers::CONTROL) => {
                self.reopen_tunnels(client).await;
                return Flow::Continue;
            }
            (KeyCode::Esc, _) => {
                if self.suggestions.is_empty() {
                    return Flow::Quit;
                }
                self.suggestions.clear();
                return Flow::Continue;
            }
            (KeyCode::Enter, _) => {
                self.submit(client).await;
                return Flow::Continue;
            }
            (KeyCode::Left, _) => {
                self.cursor = self.cursor.saturating_sub(1);
                return Flow::Continue;
            }
            (KeyCode::Right, _) => {
                self.cursor = (self.cursor + 1).min(self.input.len());
                return Flow::Continue;
            }
            (KeyCode::Home, _) | (KeyCode::Char('a'), KeyModifiers::CONTROL) => {
                self.cursor = 0;
                return Flow::Continue;
            }
            (KeyCode::End, _) | (KeyCode::Char('e'), KeyModifiers::CONTROL) => {
                self.cursor = self.input.len();
                return Flow::Continue;
            }
            // Up/Down cycle the popup when it is open, otherwise browse history.
            (KeyCode::Up, _) => {
                if !self.suggestions.is_empty() {
                    let len = self.suggestions.len();
                    self.suggestion = (self.suggestion + len - 1) % len;
                    return Flow::Continue;
                }
                self.history_prev();
            }
            (KeyCode::Down, _) => {
                if !self.suggestions.is_empty() {
                    self.suggestion = (self.suggestion + 1) % self.suggestions.len();
                    return Flow::Continue;
                }
                self.history_next();
            }
            (KeyCode::Tab, _) => self.accept_suggestion(),
            // Readline-style line editing (terminal muscle memory). Ctrl-A/E share the Home/End arms.
            (KeyCode::Char('w'), KeyModifiers::CONTROL) => {
                let start = word_start_before(&self.input, self.cursor);
                self.input.drain(start..self.cursor);
                self.cursor = start;
            }
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => {
                self.input.drain(..self.cursor);
                self.cursor = 0;
            }
            (KeyCode::Char('k'), KeyModifiers::CONTROL) => {
                self.input.truncate(self.cursor);
            }
            (KeyCode::Char(c), _) => {
                self.input.insert(self.cursor, c);
                self.cursor += 1;
            }
            (KeyCode::Backspace, _) => {
                if self.cursor == 0 {
                    return Flow::Continue;
                }
                self.cursor -= 1;
                self.input.remove(self.cursor);
            }
            (KeyCode::Delete, _) => {
                if self.cursor >= self.input.len() {
                    return Flow::Continue;
                }
                self.input.remove(self.cursor);
            }
            _ => return Flow::Continue,
        }
        // The line changed (an edit, a completion, or a history move): recompute suggestions.
        self.refresh_suggestions(client).await;
        Flow::Continue
    }

    /// Walks back through command history into the input line.
    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.history_pos {
            None => self.history.len() - 1,
            Some(0) => 0,
            Some(pos) => pos - 1,
        };
        if let Some(entry) = self.history.get(next).cloned() {
            self.history_pos = Some(next);
            self.set_input(&entry);
        }
    }

    /// Walks forward through command history (back to a blank line at the end).
    fn history_next(&mut self) {
        match self.history_pos {
            Some(pos) if pos + 1 < self.history.len() => {
                if let Some(entry) = self.history.get(pos + 1).cloned() {
                    self.history_pos = Some(pos + 1);
                    self.set_input(&entry);
                }
            }
            Some(_) => {
                self.history_pos = None;
                self.set_input("");
            }
            None => {}
        }
    }

    /// Replaces the input line and moves the cursor to its end.
    fn set_input(&mut self, line: &str) {
        self.input = line.chars().collect();
        self.cursor = self.input.len();
    }

    /// Recomputes the autocomplete suggestions for the token under the cursor: static command-tree
    /// candidates (each labelled with its description), or — at a name argument — the cached
    /// account/realm/character/plugin names filtered by the partial token.
    async fn refresh_suggestions(&mut self, client: &mut AdminServiceClient<Channel>) {
        self.suggestion = 0;
        let line = self.line();
        self.suggestions = match name_completion(&line) {
            None => {
                let mut candidates = static_complete(&line);
                // The world-scoped commands only surface once a realm is targeted.
                if self.selected_realm.is_none() {
                    candidates.retain(|s| !REALM_GATED_COMMANDS.contains(&s.value.as_str()));
                }
                candidates
            }
            Some((kind, partial)) => {
                let lower = partial.to_lowercase();
                self.names(kind, client)
                    .await
                    .into_iter()
                    .filter(|s| s.value.to_lowercase().starts_with(&lower))
                    .collect()
            }
        };
    }

    /// The cached name list for `kind`, refreshing it over gRPC when stale.
    async fn names(
        &mut self,
        kind: NameKind,
        client: &mut AdminServiceClient<Channel>,
    ) -> Vec<Suggestion> {
        match kind {
            NameKind::Account => {
                if !self.accounts.is_fresh()
                    && let Ok(response) = client
                        .list_accounts(ListAccountsRequest {
                            prefix: String::new(),
                            limit: 0,
                        })
                        .await
                {
                    self.accounts.set(response.into_inner().usernames);
                }
                self.accounts
                    .names
                    .iter()
                    .cloned()
                    .map(Suggestion::plain)
                    .collect()
            }
            NameKind::Realm => {
                if !self.realms.is_fresh()
                    && let Ok(response) = client.list_realms(ListRealmsRequest {}).await
                {
                    self.realms.set(
                        response
                            .into_inner()
                            .realms
                            .into_iter()
                            .map(|r| r.name)
                            .collect(),
                    );
                }
                self.realms
                    .names
                    .iter()
                    .cloned()
                    .map(Suggestion::plain)
                    .collect()
            }
            NameKind::Character => {
                // Use the world client connected when the realm was targeted — never connect here, so
                // a keystroke can't stall on an unreachable world server.
                if !self.characters.is_fresh()
                    && let Some(world) = self.world.as_mut()
                    && let Ok(response) = world.online_list(OnlineListRequest {}).await
                {
                    self.characters.set(
                        response
                            .into_inner()
                            .players
                            .into_iter()
                            .map(|p| p.name)
                            .collect(),
                    );
                }
                self.characters
                    .names
                    .iter()
                    .cloned()
                    .map(Suggestion::plain)
                    .collect()
            }
            NameKind::InstallablePlugin | NameKind::InstalledPlugin => {
                // Plugin completion is realm-scoped: only against the targeted realm's world client
                // (connected on target; never connect here).
                if self.selected_realm.is_none() {
                    return Vec::new();
                }
                if !self.plugins.is_fresh()
                    && let Some(world) = self.world.as_mut()
                    && let Ok(response) = world.list_plugins(ListPluginsRequest {}).await
                {
                    self.plugins.set(response.into_inner().plugins);
                }
                self.plugins
                    .plugins
                    .iter()
                    .filter(|info| match kind {
                        // Installable: present on disk but not yet registered.
                        NameKind::InstallablePlugin => info.available && !info.installed,
                        // Uninstallable / reloadable: registered.
                        NameKind::InstalledPlugin => info.installed,
                        _ => false,
                    })
                    .map(|info| Suggestion {
                        value: info.name.clone(),
                        label: plugin_label(info),
                    })
                    .collect()
            }
        }
    }

    /// Replaces the partial token under the cursor with the highlighted suggestion.
    fn accept_suggestion(&mut self) {
        let Some(choice) = self
            .suggestions
            .get(self.suggestion)
            .map(|s| s.value.clone())
        else {
            return;
        };
        let line = self.line();
        // Drop the partial last token (unless the line already ends in a space) and append the
        // chosen word plus a trailing space, ready for the next token.
        let mut base: String = if line.ends_with(char::is_whitespace) {
            line.clone()
        } else {
            line.trim_end_matches(|c: char| !c.is_whitespace())
                .to_owned()
        };
        base.push_str(&choice);
        base.push(' ');
        self.set_input(&base);
    }

    /// Parses and runs the current line, appending its output (and the line itself) to the log.
    ///
    /// Two console-stateful behaviours layer over the shared parser: `realm use <id|name>` targets
    /// the realm (handled here, not in [`crate::run`]), and world-scoped commands are routed to the
    /// targeted realm's world server (refused when none is targeted).
    async fn submit(&mut self, client: &mut AdminServiceClient<Channel>) {
        let trimmed = self.line().trim().to_owned();
        self.input.clear();
        self.cursor = 0;
        self.suggestions.clear();
        self.history_pos = None;
        if trimmed.is_empty() {
            return;
        }
        self.log.push(format!("> {trimmed}"));
        self.history.push(trimmed.clone());

        let tokens = match split_line(&trimmed) {
            Ok(tokens) => tokens,
            Err(err) => {
                self.log
                    .push(format!("{err} — quote the value, or drop the quote"));
                return;
            }
        };

        // Interactive realm flows: bare `realm add/edit/delete` (and the one-selector forms) open a
        // form / picker / confirm overlay. Flag-laden forms fall through to the shared parser.
        if let Some(flow) = realm_flow(&tokens) {
            self.start_realm_flow(flow, client).await;
            return;
        }

        // `download` / `download site` open the downloads editor. Everything with a subcommand
        // (`download list`, `download add ...`) is a one-shot and falls through to the parser.
        if let Some(flow) = download_flow(&tokens) {
            self.start_download_flow(flow, client).await;
            return;
        }

        let command = match <crate::ReplLine as clap::Parser>::try_parse_from(&tokens) {
            Ok(repl) => repl.command,
            // clap renders usage / unknown-command help text here.
            Err(err) => {
                self.log.extend(err.to_string().lines().map(str::to_owned));
                return;
            }
        };

        // `realm use` targets a realm in the console (optionally setting how to reach its world).
        if let crate::Command::Realm {
            action:
                crate::RealmCmd::Use {
                    realm,
                    via,
                    grpc_endpoint,
                },
        } = &command
        {
            self.select_realm(realm.clone(), via.clone(), grpc_endpoint.clone(), client)
                .await;
            return;
        }

        let mut buffer = Vec::new();
        // The console collects a command's whole output and only shows it once the command returns,
        // on the one shared world client — so a `--wait` shutdown would freeze the UI, silently, for
        // the entire countdown. Point the operator at one-shot mode instead of appearing to hang.
        if command.waits_for_shutdown() {
            self.log.push(
                "`--wait` is for one-shot use (`mangos-admin shutdown --delay-secs N --wait`) —                  from the console, schedule it without `--wait` and watch the countdown in game"
                    .to_owned(),
            );
            return;
        }
        if command.is_world_scoped() {
            // Route world commands through the client connected when the realm was targeted, so they
            // never reconnect (and never freeze on an unreachable server). A missing client means the
            // world was unreachable at target time — re-target to retry.
            if self.selected_realm.is_none() {
                self.log.push(
                    "no realm targeted — press Ctrl-R to pick one (or `realm use <id|name>`)"
                        .to_owned(),
                );
                return;
            }
            match self.world.as_mut() {
                Some(world) => {
                    if let Err(err) = crate::world_dispatch(world, command, &mut buffer).await {
                        let _ = writeln!(buffer, "error: {err}");
                    }
                }
                None => {
                    let _ = writeln!(
                        buffer,
                        "world server is unreachable — re-target the realm (Ctrl-R) to reconnect"
                    );
                }
            }
        } else {
            let mut session = crate::Session {
                realmd: client,
                config: &mut self.config,
                context: self.context.clone(),
                world: crate::WorldTarget::None,
            };
            if let Err(err) = crate::run(&mut session, command, &mut buffer).await {
                let _ = writeln!(buffer, "error: {err}");
            }
        }
        self.log
            .extend(String::from_utf8_lossy(&buffer).lines().map(str::to_owned));
    }

    /// Drives an interactive realm flow: a form (add / edit) or a delete confirm, possibly via a
    /// realm picker when no selector was given.
    async fn start_realm_flow(
        &mut self,
        flow: RealmFlow,
        client: &mut AdminServiceClient<Channel>,
    ) {
        match flow {
            RealmFlow::Add => self.overlay = Some(Overlay::Form(Box::new(RealmForm::new_add()))),
            RealmFlow::EditPick => self.open_picker(PickerMode::Edit, client).await,
            RealmFlow::DeletePick => self.open_picker(PickerMode::Delete, client).await,
            RealmFlow::EditSelector(selector) => {
                if let Some(entry) = self.resolve_realm(&selector, client).await {
                    self.open_form_for(&entry);
                }
            }
            RealmFlow::DeleteSelector(selector) => {
                if let Some(entry) = self.resolve_realm(&selector, client).await {
                    self.overlay = Some(Overlay::Confirm(ConfirmDelete {
                        target: DeleteTarget::Realm(entry.id),
                        name: entry.name,
                    }));
                }
            }
        }
    }

    /// Drives an interactive downloads flow: the targeted realm's editor (picking one first when no
    /// realm is targeted), or the site-wide set.
    async fn start_download_flow(
        &mut self,
        flow: DownloadFlow,
        client: &mut AdminServiceClient<Channel>,
    ) {
        match flow {
            DownloadFlow::SiteWide => {
                self.open_downloads(DownloadScope::SiteWide, client).await;
            }
            DownloadFlow::Targeted => match (self.selected_realm_id, self.selected_realm.clone()) {
                (Some(id), Some(name)) => {
                    self.open_downloads(DownloadScope::Realm(id, name), client)
                        .await;
                }
                _ => self.open_picker(PickerMode::Downloads, client).await,
            },
        }
    }

    /// Fetches the realm list and finds the entry matching `selector` (id or name), logging when it
    /// can't be resolved.
    async fn resolve_realm(
        &mut self,
        selector: &str,
        client: &mut AdminServiceClient<Channel>,
    ) -> Option<RealmEntry> {
        match self.fetch_realms(client).await {
            Ok(realms) => {
                let found = find_realm_entry(&realms, selector).cloned();
                if found.is_none() {
                    self.log.push(format!("no realm matching {selector:?}"));
                }
                found
            }
            Err(err) => {
                self.log.push(format!("error: {err}"));
                None
            }
        }
    }

    /// Handles a key while the realm form is open: field navigation, editing, submit (Ctrl-S /
    /// Enter), cancel (Esc).
    async fn handle_form_key(&mut self, key: KeyEvent, client: &mut AdminServiceClient<Channel>) {
        let Some(form) = self.form_mut() else {
            return;
        };
        let Some(&field) = FORM_FIELDS.get(form.focus) else {
            return;
        };
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => self.overlay = None,
            (KeyCode::Char('s'), KeyModifiers::CONTROL) | (KeyCode::Enter, _) => {
                self.submit_form(client).await;
            }
            (KeyCode::Tab | KeyCode::Down, _) => {
                form.focus = (form.focus + 1) % FORM_FIELDS.len();
            }
            (KeyCode::BackTab | KeyCode::Up, _) => {
                form.focus = (form.focus + FORM_FIELDS.len() - 1) % FORM_FIELDS.len();
            }
            (KeyCode::Left, _) if field == FormField::RealmType => form.cycle_type(false),
            (KeyCode::Right, _) if field == FormField::RealmType => form.cycle_type(true),
            (KeyCode::Char(' '), _) if !field.is_text() => match field {
                FormField::RealmType => form.cycle_type(true),
                FormField::Recommended => form.recommended = !form.recommended,
                FormField::NewPlayers => form.new_players = !form.new_players,
                _ => {}
            },
            (KeyCode::Char(c), m) if m == KeyModifiers::NONE || m == KeyModifiers::SHIFT => {
                if let Some(buf) = form.text_field(field) {
                    buf.push(c);
                }
            }
            (KeyCode::Backspace, _) => {
                if let Some(buf) = form.text_field(field) {
                    buf.pop();
                }
            }
            _ => {}
        }
    }

    /// Validates the form and creates or updates the realm; on success closes the form and persists
    /// the realm's tool-local world-server settings (SSH host + gRPC address), on failure keeps the
    /// form open with the error.
    async fn submit_form(&mut self, client: &mut AdminServiceClient<Channel>) {
        let Some(form) = self.form() else {
            return;
        };
        let values = match parse_form(form) {
            Ok(values) => values,
            Err(message) => {
                if let Some(form) = self.form_mut() {
                    form.error = Some(message);
                }
                return;
            }
        };
        let edit_id = form.edit_id;
        let result = if let Some(id) = edit_id {
            client
                .update_realm(UpdateRealmRequest {
                    id,
                    name: values.name,
                    address: values.address,
                    port: values.port,
                    realm_type: values.realm_type,
                    flags: values.flags,
                    client_builds: values.client_builds,
                    grpc_port: values.grpc_port,
                })
                .await
                .map(tonic::Response::into_inner)
        } else {
            client
                .create_realm(CreateRealmRequest {
                    name: values.name,
                    address: values.address,
                    port: values.port,
                    realm_type: values.realm_type,
                    flags: values.flags,
                    client_builds: values.client_builds,
                    grpc_port: values.grpc_port,
                })
                .await
                .map(tonic::Response::into_inner)
        };
        match result {
            Ok(realm) => {
                self.config
                    .set_realm_ssh_host(&self.context, realm.id, values.ssh_host);
                self.config
                    .set_realm_grpc_endpoint(&self.context, realm.id, values.grpc_endpoint);
                if let Err(err) = self.config.save() {
                    self.log
                        .push(format!("warning: could not save config: {err}"));
                }
                self.realms = NameCache::default(); // the name list may have changed
                self.overlay = None;
                self.log.push(format!(
                    "{} realm #{} {}",
                    if edit_id.is_some() {
                        "updated"
                    } else {
                        "created"
                    },
                    realm.id,
                    realm.name
                ));
            }
            Err(status) => {
                if let Some(form) = self.form_mut() {
                    form.error = Some(status.message().to_owned());
                }
            }
        }
    }

    /// Handles a key while the delete confirmation is open: `y` deletes, `n`/Esc cancels.
    async fn handle_confirm_key(
        &mut self,
        key: KeyEvent,
        client: &mut AdminServiceClient<Channel>,
    ) {
        match key.code {
            KeyCode::Char('y' | 'Y') => {
                let Some(Overlay::Confirm(confirm)) = self.overlay.take() else {
                    return;
                };
                match confirm.target {
                    DeleteTarget::Realm(id) => self.delete_realm(id, &confirm.name, client).await,
                    DeleteTarget::Download { id, scope } => {
                        match client.delete_download(DeleteDownloadRequest { id }).await {
                            Ok(_) => {
                                self.log
                                    .push(format!("deleted download #{id} {}", confirm.name));
                            }
                            Err(status) => {
                                self.log.push(format!("error: {}", status.message()));
                            }
                        }
                        // Back to the list either way, so the operator sees the current state.
                        self.open_downloads(scope, client).await;
                    }
                }
            }
            KeyCode::Char('n' | 'N') | KeyCode::Esc => self.overlay = None,
            _ => {}
        }
    }

    /// Opens the downloads editor for `scope`, fetching its rows. An empty scope still opens — that
    /// is where the operator presses `a` to add the first one.
    async fn open_downloads(
        &mut self,
        scope: DownloadScope,
        client: &mut AdminServiceClient<Channel>,
    ) {
        match self.fetch_downloads(&scope, client).await {
            Ok(entries) => {
                self.suggestions.clear();
                self.overlay = Some(Overlay::Downloads(DownloadList {
                    scope,
                    entries,
                    selected: 0,
                }));
            }
            Err(err) => self.log.push(format!("error: {err}")),
        }
    }

    /// Fetches one scope's downloads, in display order.
    async fn fetch_downloads(
        &self,
        scope: &DownloadScope,
        client: &mut AdminServiceClient<Channel>,
    ) -> Result<Vec<DownloadEntry>> {
        let downloads = client
            .list_downloads(ListDownloadsRequest {
                realm_id: Some(scope.realm_id()),
            })
            .await?
            .into_inner()
            .downloads;
        Ok(downloads
            .into_iter()
            .map(|d| DownloadEntry {
                id: d.id,
                kind: crate::KindArg::from(d.kind()),
                platform: crate::PlatformArg::from(d.platform()),
                label: d.label,
                url: d.url,
                note: d.note,
                sort_order: d.sort_order,
            })
            .collect())
    }

    /// Handles a key in the downloads editor: navigate, add (`a`), edit (Enter), delete (`d`),
    /// reorder (`K`/`J`), close (Esc).
    async fn handle_download_list_key(
        &mut self,
        key: KeyEvent,
        client: &mut AdminServiceClient<Channel>,
    ) {
        match key.code {
            KeyCode::Up => {
                if let Some(list) = self.downloads_mut() {
                    list.selected = list.selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if let Some(list) = self.downloads_mut()
                    && list.selected + 1 < list.entries.len()
                {
                    list.selected += 1;
                }
            }
            KeyCode::Char('K') => self.move_selected_download(true, client).await,
            KeyCode::Char('J') => self.move_selected_download(false, client).await,
            KeyCode::Char('a') => {
                if let Some(list) = self.downloads_mut() {
                    let (scope, existing) = (list.scope.clone(), list.entries.len());
                    self.overlay = Some(Overlay::DownloadForm(Box::new(DownloadForm::new_add(
                        scope, existing,
                    ))));
                }
            }
            KeyCode::Enter | KeyCode::Char('e') => {
                if let Some(list) = self.downloads_mut()
                    && let Some(entry) = list.entries.get(list.selected).cloned()
                {
                    let scope = list.scope.clone();
                    self.overlay = Some(Overlay::DownloadForm(Box::new(DownloadForm::from_entry(
                        scope, &entry,
                    ))));
                }
            }
            KeyCode::Char('d') => {
                if let Some(list) = self.downloads_mut()
                    && let Some(entry) = list.entries.get(list.selected).cloned()
                {
                    let scope = list.scope.clone();
                    self.overlay = Some(Overlay::Confirm(ConfirmDelete {
                        target: DeleteTarget::Download {
                            id: entry.id,
                            scope,
                        },
                        name: entry.label,
                    }));
                }
            }
            KeyCode::Esc => self.overlay = None,
            _ => {}
        }
    }

    /// Swaps the highlighted download with its neighbour and persists the whole scope's new order.
    ///
    /// The server rewrites every `sort_order` in the scope in one transaction, so a half-applied
    /// order is not observable; on failure the local list is left untouched and refetched.
    async fn move_selected_download(&mut self, up: bool, client: &mut AdminServiceClient<Channel>) {
        let Some(list) = self.downloads_mut() else {
            return;
        };
        let at = list.selected;
        let Some(to) = (if up {
            at.checked_sub(1)
        } else {
            (at + 1 < list.entries.len()).then_some(at + 1)
        }) else {
            return;
        };
        list.entries.swap(at, to);
        list.selected = to;
        let ids: Vec<i32> = list.entries.iter().map(|entry| entry.id).collect();
        let scope = list.scope.clone();

        if let Err(status) = client
            .reorder_downloads(ReorderDownloadsRequest {
                realm_id: scope.realm_id(),
                ids,
            })
            .await
        {
            self.log.push(format!("error: {}", status.message()));
            self.open_downloads(scope, client).await;
        }
    }

    /// Handles a key while the download form is open: field navigation, editing, submit (Ctrl-S /
    /// Enter), back to the list (Esc).
    async fn handle_download_form_key(
        &mut self,
        key: KeyEvent,
        client: &mut AdminServiceClient<Channel>,
    ) {
        let Some(form) = self.download_form_mut() else {
            return;
        };
        let Some(&field) = DOWNLOAD_FIELDS.get(form.focus) else {
            return;
        };
        match (key.code, key.modifiers) {
            (KeyCode::Esc, _) => {
                let scope = form.scope.clone();
                self.open_downloads(scope, client).await;
            }
            (KeyCode::Char('s'), KeyModifiers::CONTROL) | (KeyCode::Enter, _) => {
                self.submit_download_form(client).await;
            }
            (KeyCode::Tab | KeyCode::Down, _) => {
                form.focus = (form.focus + 1) % DOWNLOAD_FIELDS.len();
            }
            (KeyCode::BackTab | KeyCode::Up, _) => {
                form.focus = (form.focus + DOWNLOAD_FIELDS.len() - 1) % DOWNLOAD_FIELDS.len();
            }
            (KeyCode::Left, _) if !field.is_text() => form.cycle(field, false),
            (KeyCode::Right | KeyCode::Char(' '), _) if !field.is_text() => {
                form.cycle(field, true);
            }
            (KeyCode::Char(c), m) if m == KeyModifiers::NONE || m == KeyModifiers::SHIFT => {
                if let Some(buf) = form.text_field(field) {
                    buf.push(c);
                }
            }
            (KeyCode::Backspace, _) => {
                if let Some(buf) = form.text_field(field) {
                    buf.pop();
                }
            }
            _ => {}
        }
    }

    /// Creates or updates the download; on success returns to its scope's list, on failure keeps the
    /// form open with the server's message.
    async fn submit_download_form(&mut self, client: &mut AdminServiceClient<Channel>) {
        let Some(form) = self.download_form_mut() else {
            return;
        };
        let scope = form.scope.clone();
        let realm_id = match scope {
            DownloadScope::Realm(id, _) => Some(id),
            DownloadScope::SiteWide => None,
        };
        let kind = DOWNLOAD_KINDS.get(form.kind).copied().unwrap_or_default();
        let platform = DOWNLOAD_PLATFORMS
            .get(form.platform)
            .copied()
            .unwrap_or_default();
        let (label, url, note) = (form.label.clone(), form.url.clone(), form.note.clone());
        let (edit_id, sort_order) = (form.edit_id, form.sort_order);

        let result = if let Some(id) = edit_id {
            client
                .update_download(UpdateDownloadRequest {
                    id,
                    realm_id,
                    label,
                    url,
                    kind: DownloadKind::from(kind).into(),
                    platform: DownloadPlatform::from(platform).into(),
                    note,
                    // An edit never moves a row — reordering is `K`/`J` in the list — so it keeps the
                    // slot it already held.
                    sort_order,
                })
                .await
                .map(tonic::Response::into_inner)
        } else {
            client
                .create_download(CreateDownloadRequest {
                    realm_id,
                    label,
                    url,
                    kind: DownloadKind::from(kind).into(),
                    platform: DownloadPlatform::from(platform).into(),
                    note,
                    sort_order,
                })
                .await
                .map(tonic::Response::into_inner)
        };

        match result {
            Ok(download) => {
                self.log.push(format!(
                    "{} download #{} {}",
                    if edit_id.is_some() {
                        "updated"
                    } else {
                        "added"
                    },
                    download.id,
                    download.label
                ));
                self.open_downloads(scope, client).await;
            }
            Err(status) => {
                if let Some(form) = self.download_form_mut() {
                    form.error = Some(status.message().to_owned());
                }
            }
        }
    }

    /// Deletes a realm and forgets its tool-local settings.
    async fn delete_realm(
        &mut self,
        id: i32,
        name: &str,
        client: &mut AdminServiceClient<Channel>,
    ) {
        match client.delete_realm(DeleteRealmRequest { id }).await {
            Ok(_) => {
                self.config.set_realm_ssh_host(&self.context, id, None);
                self.config.set_realm_grpc_endpoint(&self.context, id, None);
                if self.selected_realm_id == Some(id) {
                    self.selected_realm_id = None;
                    self.selected_realm = None;
                }
                if let Err(err) = self.config.save() {
                    self.log
                        .push(format!("warning: could not save config: {err}"));
                }
                self.realms = NameCache::default();
                self.log.push(format!("deleted realm #{id} {name}"));
            }
            Err(status) => self.log.push(format!("error: {}", status.message())),
        }
    }

    /// Targets the realm `entry`: world-scoped commands and completion go to its world gRPC endpoint,
    /// tunnelling through the realm's configured SSH host when set; the choice is remembered in the
    /// config (`last_realm`).
    async fn apply_realm(&mut self, entry: &RealmEntry) {
        self.world = None; // reconnect to the new endpoint on the next use
        self.world_tunnel = None; // drop the previous realm's tunnel before opening a new one
        self.characters = NameCache::default(); // its names came from the old realm
        self.plugins = PluginCache::default(); // the plugin list is per-world-server

        // Tunnel the world server through the realm's SSH host, falling back to a direct connection.
        let ssh_host = self
            .config
            .realm_ssh_host(&self.context, entry.id)
            .map(str::to_owned);
        let configured = self
            .config
            .realm_grpc_endpoint(&self.context, entry.id)
            .map(str::to_owned);
        // Where the world gRPC actually answers — the configured address, else loopback behind a
        // bastion, else the realm's client-facing address. A bad configured port is reported here
        // and falls back to the unconfigured answer rather than aborting the target.
        let (host, port) = match crate::world_grpc_target(
            configured.as_deref(),
            &entry.address,
            entry.grpc_port,
            ssh_host.is_some(),
        ) {
            Ok(target) => target,
            Err(err) => {
                self.log.push(format!("warning: {err}"));
                crate::world_grpc_target(None, &entry.address, entry.grpc_port, ssh_host.is_some())
                    .unwrap_or_else(|_| (entry.address.clone(), crate::DEFAULT_WORLD_PORT))
            }
        };

        self.world_endpoint = match &ssh_host {
            Some(via) => match self.open_world_tunnel(via, &host, port).await {
                Some(tunnel) => {
                    let endpoint = tunnel.local_endpoint();
                    self.world_tunnel = Some(tunnel);
                    endpoint
                }
                // The tunnel is down. Fall back to the realm's own address rather than `host`, which
                // is typically loopback: dialing that locally would silently reach a *different*
                // world server (a dev one on this machine) and run commands against the wrong realm.
                None => entry.world_endpoint(),
            },
            None => format!("http://{host}:{port}"),
        };

        // Describe the *remote* world target for the status widget, with the local forward port as a
        // hint when tunnelled.
        self.world_remote = match (&ssh_host, self.world_tunnel.is_some()) {
            (Some(via), true) => {
                let local = local_port(&self.world_endpoint)
                    .map(|port| format!(" (local :{port})"))
                    .unwrap_or_default();
                format!("{host}:{port} via {via}{local}")
            }
            // Direct, or a failed tunnel that fell back above — describe what is really dialed.
            _ => self
                .world_endpoint
                .trim_start_matches("http://")
                .trim_start_matches("https://")
                .to_owned(),
        };

        self.selected_realm_id = Some(entry.id);
        self.selected_realm = Some(entry.name.clone());
        self.config.set_last_realm(&self.context, entry.id);
        if let Err(err) = self.config.save() {
            self.log
                .push(format!("warning: could not save config: {err}"));
        }
        self.log.push(format!(
            "targeting realm #{} {} (world {})",
            entry.id, entry.name, self.world_remote
        ));

        // Connect (and health-check) the world client once now, so completion and world commands
        // reuse it instead of reconnecting — and so an unreachable world server is reported here, on
        // an explicit action, rather than freezing a later keystroke.
        match crate::connect_world_at(&self.world_endpoint).await {
            Ok(world) => self.world = Some(world),
            Err(err) => {
                self.world = None;
                self.log.push(format!("world server unreachable: {err}"));
            }
        }
    }

    /// Re-establishes the targeted realm's world tunnel + connection (Ctrl-O), by re-targeting it. A
    /// no-op (with a hint) when no realm is targeted. The realmd tunnel is the session lifeline and
    /// is not reopenable in place — restart to change it.
    async fn reopen_tunnels(&mut self, client: &mut AdminServiceClient<Channel>) {
        let Some(id) = self.selected_realm_id else {
            self.log
                .push("no realm targeted — nothing to reopen (Ctrl-R to target one)".to_owned());
            return;
        };
        match self.fetch_realms(client).await {
            Ok(realms) => match realms.into_iter().find(|r| r.id == id) {
                Some(entry) => {
                    self.log.push("reopening world tunnel…".to_owned());
                    self.apply_realm(&entry).await;
                }
                None => self.log.push(format!("realm #{id} no longer exists")),
            },
            Err(err) => self.log.push(format!("error: {err}")),
        }
    }

    /// Opens an SSH tunnel to a realm's world server, suspending the console UI so the interactive
    /// host-key/password prompts can use the terminal, then restoring it. `None` (and a log line) on
    /// failure, so the caller can fall back to a direct connection.
    async fn open_world_tunnel(
        &mut self,
        ssh_host: &str,
        host: &str,
        port: u16,
    ) -> Option<crate::ssh::Tunnel> {
        // Pause the key reader and drop out of the alternate screen so the prompt owns the terminal.
        self.reader_paused.store(true, Ordering::Relaxed);
        restore_terminal();
        let result =
            crate::ssh::Tunnel::open(ssh_host, host, port, crate::ssh::terminal_prompter()).await;
        resume_terminal();
        self.reader_paused.store(false, Ordering::Relaxed);
        self.needs_clear = true;
        match result {
            Ok(tunnel) => Some(tunnel),
            Err(err) => {
                self.log
                    .push(format!("ssh tunnel failed ({err}); connecting directly"));
                None
            }
        }
    }

    /// Resolves `selector` (id or name) in the realm list and targets it (the `realm use` path),
    /// optionally setting the realm's world SSH host from `via` and its world gRPC endpoint from
    /// `grpc_endpoint` (an empty string clears either).
    async fn select_realm(
        &mut self,
        selector: String,
        via: Option<String>,
        grpc_endpoint: Option<String>,
        client: &mut AdminServiceClient<Channel>,
    ) {
        let realms = match self.fetch_realms(client).await {
            Ok(realms) => realms,
            Err(err) => {
                self.log.push(format!("error: {err}"));
                return;
            }
        };
        let Some(entry) = find_realm_entry(&realms, &selector) else {
            self.log.push(format!("no realm matching {selector:?}"));
            return;
        };
        let entry = entry.clone();
        if let Some(via) = via {
            let host = (!via.trim().is_empty()).then_some(via);
            self.config
                .set_realm_ssh_host(&self.context, entry.id, host);
        }
        if let Some(address) = grpc_endpoint {
            let address = (!address.trim().is_empty()).then_some(address);
            self.config
                .set_realm_grpc_endpoint(&self.context, entry.id, address);
        }
        self.apply_realm(&entry).await;
    }

    /// Opens the realm picker in `mode`, fetching the current realm list and preselecting the
    /// currently-targeted realm. Logs and does nothing when no realms are registered.
    async fn open_picker(&mut self, mode: PickerMode, client: &mut AdminServiceClient<Channel>) {
        match self.fetch_realms(client).await {
            Ok(realms) if realms.is_empty() => self.log.push("no realms registered".to_owned()),
            Ok(realms) => {
                let selected = self
                    .selected_realm_id
                    .and_then(|id| realms.iter().position(|r| r.id == id))
                    .unwrap_or(0);
                self.suggestions.clear();
                self.overlay = Some(Overlay::Picker(RealmPicker {
                    realms,
                    selected,
                    mode,
                }));
            }
            Err(err) => self.log.push(format!("error: {err}")),
        }
    }

    /// Handles a key while the realm picker is open: navigate (↑/↓), act (Enter), cancel (Esc). What
    /// Enter does depends on the picker's mode (target / edit / delete).
    async fn handle_picker_key(&mut self, key: KeyEvent, client: &mut AdminServiceClient<Channel>) {
        match key.code {
            KeyCode::Up => {
                if let Some(picker) = self.picker_mut() {
                    picker.selected = picker.selected.saturating_sub(1);
                }
            }
            KeyCode::Down => {
                if let Some(picker) = self.picker_mut()
                    && picker.selected + 1 < picker.realms.len()
                {
                    picker.selected += 1;
                }
            }
            KeyCode::Enter => {
                let Some(Overlay::Picker(picker)) = self.overlay.take() else {
                    return;
                };
                let Some(entry) = picker.realms.get(picker.selected).cloned() else {
                    return;
                };
                match picker.mode {
                    PickerMode::Target => self.apply_realm(&entry).await,
                    PickerMode::Edit => self.open_form_for(&entry),
                    PickerMode::Delete => {
                        self.overlay = Some(Overlay::Confirm(ConfirmDelete {
                            target: DeleteTarget::Realm(entry.id),
                            name: entry.name.clone(),
                        }));
                    }
                    PickerMode::Downloads => {
                        let scope = DownloadScope::Realm(entry.id, entry.name.clone());
                        self.open_downloads(scope, client).await;
                    }
                }
            }
            KeyCode::Esc => self.overlay = None,
            _ => {}
        }
    }

    /// Opens the edit form pre-filled from `entry` and its stored world-server settings.
    fn open_form_for(&mut self, entry: &RealmEntry) {
        let ssh = self.config.realm_ssh_host(&self.context, entry.id);
        let grpc_endpoint = self.config.realm_grpc_endpoint(&self.context, entry.id);
        self.overlay = Some(Overlay::Form(Box::new(RealmForm::from_entry(
            entry,
            ssh,
            grpc_endpoint,
        ))));
    }

    /// Fetches the realm list as picker entries.
    async fn fetch_realms(
        &self,
        client: &mut AdminServiceClient<Channel>,
    ) -> Result<Vec<RealmEntry>> {
        let realms = client
            .list_realms(ListRealmsRequest {})
            .await?
            .into_inner()
            .realms;
        Ok(realms
            .into_iter()
            .map(|r| RealmEntry {
                id: r.id,
                name: r.name,
                address: r.address,
                port: r.port,
                realm_type: r.realm_type,
                flags: r.flags,
                client_builds: r.client_builds,
                grpc_port: r.grpc_port,
            })
            .collect())
    }

    fn render(&self, frame: &mut ratatui::Frame) {
        let [status_area, log_area, input_area] = Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(3),
        ])
        .areas(frame.area());

        render_status(frame, status_area, self);

        // The log pane: show the tail that fits.
        let height = usize::from(log_area.height.saturating_sub(2)); // borders
        let start = self.log.len().saturating_sub(height.max(1));
        let lines: Vec<Line> = self
            .log
            .iter()
            .skip(start)
            .map(|l| Line::raw(l.clone()))
            .collect();
        frame.render_widget(
            Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" output ")),
            log_area,
        );

        // The input line, prefixed with the selected realm (if any) so the target is always visible.
        let prefix = match &self.selected_realm {
            Some(realm) => format!("[{realm}] > "),
            None => "> ".to_owned(),
        };
        let prompt = format!("{prefix}{}", self.line());
        frame.render_widget(
            Paragraph::new(prompt).block(Block::default().borders(Borders::ALL)),
            input_area,
        );
        // Cursor: after the prompt prefix + the input cursor, inside the left border (+1).
        let prefix_cols = u16::try_from(prefix.chars().count()).unwrap_or(0);
        let cursor_x = input_area.x + 1 + prefix_cols + u16::try_from(self.cursor).unwrap_or(0);
        frame.set_cursor_position(Position::new(cursor_x, input_area.y + 1));

        // The autocomplete popup, floating just above the input line.
        if !self.suggestions.is_empty() {
            let rows = u16::try_from(self.suggestions.len()).unwrap_or(1).min(6);
            let width = self
                .suggestions
                .iter()
                .map(|s| u16::try_from(s.label.chars().count()).unwrap_or(0))
                .max()
                .unwrap_or(4)
                + 2;
            // Clipped to the frame: the popup is anchored above the input line rather than
            // centered, so on a terminal only a few rows tall it asks for space that isn't there,
            // and rendering outside the buffer panics.
            let area = Rect {
                x: input_area.x,
                y: input_area.y.saturating_sub(rows + 2),
                width: width.min(log_area.width),
                height: rows + 2,
            }
            .intersection(frame.area());
            let items: Vec<ListItem> = self
                .suggestions
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let style = if i == self.suggestion {
                        Style::default().fg(Color::Black).bg(Color::Cyan)
                    } else {
                        Style::default().fg(Color::Cyan)
                    };
                    ListItem::new(Line::styled(s.label.clone(), style))
                })
                .collect();
            frame.render_widget(Clear, area);
            frame.render_widget(
                List::new(items).block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(" complete ")
                        .style(Style::default().add_modifier(Modifier::DIM)),
                ),
                area,
            );
        }

        // The modal overlay, centered over everything.
        match &self.overlay {
            Some(Overlay::Picker(picker)) => render_picker(frame, picker),
            Some(Overlay::Form(form)) => render_form(frame, form),
            Some(Overlay::Confirm(confirm)) => render_confirm(frame, confirm),
            Some(Overlay::Downloads(list)) => render_download_list(frame, list),
            Some(Overlay::DownloadForm(form)) => render_download_form(frame, form),
            None => {}
        }
    }
}

/// The port from a `http://host:port` endpoint, for showing the local end of a tunnel.
fn local_port(endpoint: &str) -> Option<u16> {
    endpoint.rsplit(':').next()?.parse().ok()
}

/// Finds a realm entry by selector: a numeric `realm.list` id, else a case-insensitive name match.
fn find_realm_entry<'a>(realms: &'a [RealmEntry], selector: &str) -> Option<&'a RealmEntry> {
    if let Ok(id) = selector.parse::<i32>()
        && let Some(entry) = realms.iter().find(|r| r.id == id)
    {
        return Some(entry);
    }
    realms
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(selector))
}

/// Draws the SSH-tunnel status bar: the realmd connection (and its bastion) and the targeted realm's
/// world connection (its bastion + up/down), with a hint to reopen.
fn render_status(frame: &mut ratatui::Frame, area: Rect, app: &App) {
    let realmd_via = match &app.realmd_bastion {
        Some(host) => format!(" via {host}"),
        None => String::new(),
    };
    let realmd = Span::raw(format!("realmd {}{realmd_via}", app.realmd_endpoint));

    let world = match (&app.selected_realm, app.selected_realm_id) {
        (Some(name), Some(id)) => {
            let (status, color) = if app.world.is_some() {
                ("up", Color::Green)
            } else {
                ("DOWN — Ctrl-O", Color::Red)
            };
            Span::styled(
                format!("world #{id} {name} {} [{status}]", app.world_remote),
                Style::default().fg(color),
            )
        }
        _ => Span::styled(
            "world: no realm targeted (Ctrl-R)",
            Style::default().fg(Color::DarkGray),
        ),
    };

    let line = Line::from(vec![realmd, Span::raw("    │    "), world]);
    frame.render_widget(
        Paragraph::new(line).block(Block::default().borders(Borders::ALL).title(" tunnels ")),
        area,
    );
}

/// Centers an overlay `width` × `height` inside `full`, shrinking it to whatever the terminal has.
///
/// Both dimensions are capped here rather than with `clamp(min, full.width/height)`: `clamp` panics
/// when `max < min`, and a terminal dragged down to two rows produces exactly that.
fn centered(full: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(full.width);
    let height = height.min(full.height);
    Rect {
        x: full.x + (full.width.saturating_sub(width)) / 2,
        y: full.y + (full.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

/// Draws the realm picker overlay centered in `frame`.
fn render_picker(frame: &mut ratatui::Frame, picker: &RealmPicker) {
    let full = frame.area();
    let rows = u16::try_from(picker.realms.len()).unwrap_or(1);
    let area = centered(full, 64, (rows + 2).max(3));
    let items: Vec<ListItem> = picker
        .realms
        .iter()
        .enumerate()
        .map(|(i, realm)| {
            let label = format!(
                "#{}  {}  —  {}  (grpc {})",
                realm.id, realm.name, realm.address, realm.grpc_port
            );
            let style = if i == picker.selected {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default().fg(Color::Cyan)
            };
            ListItem::new(Line::styled(label, style))
        })
        .collect();
    frame.render_widget(Clear, area);
    frame.render_widget(
        List::new(items).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" select realm — ↑/↓, Enter, Esc "),
        ),
        area,
    );
}

/// Draws the downloads editor for one scope.
fn render_download_list(frame: &mut ratatui::Frame, list: &DownloadList) {
    let full = frame.area();
    // At least one row, so an empty scope still shows its "add the first one" hint.
    let rows = u16::try_from(list.entries.len().max(1)).unwrap_or(1);
    let area = centered(full, 78, (rows + 2).max(3));
    let items: Vec<ListItem> = if list.entries.is_empty() {
        vec![ListItem::new(Line::styled(
            "  (none yet — press a to add one)",
            Style::default().fg(Color::DarkGray),
        ))]
    } else {
        list.entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let note = if entry.note.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", entry.note)
                };
                let label = format!(
                    "#{}  {}  ({}/{}){note}  —  {}",
                    entry.id,
                    entry.label,
                    entry.kind.as_str(),
                    entry.platform.as_str(),
                    entry.url,
                );
                let style = if i == list.selected {
                    Style::default().fg(Color::Black).bg(Color::Cyan)
                } else {
                    Style::default().fg(Color::Cyan)
                };
                ListItem::new(Line::styled(label, style))
            })
            .collect()
    };
    let title = format!(
        " downloads — {} — ↑/↓ · a add · Enter edit · d delete · K/J move · Esc ",
        list.scope.title()
    );
    frame.render_widget(Clear, area);
    frame.render_widget(
        List::new(items).block(Block::default().borders(Borders::ALL).title(title)),
        area,
    );
}

/// Draws the add/edit form for one download.
fn render_download_form(frame: &mut ratatui::Frame, form: &DownloadForm) {
    let full = frame.area();
    let rows = u16::try_from(DOWNLOAD_FIELDS.len()).unwrap_or(5);
    let area = centered(full, 78, (rows + 4).max(6));
    let mut lines: Vec<Line> = DOWNLOAD_FIELDS
        .iter()
        .enumerate()
        .map(|(i, &field)| {
            let value = download_field_value(form, field);
            let marker = if i == form.focus { "▸ " } else { "  " };
            let text = format!("{marker}{:>10}  {value}", field.label());
            let style = if i == form.focus {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default().fg(Color::Cyan)
            };
            Line::styled(text, style)
        })
        .collect();
    if let Some(error) = &form.error {
        lines.push(Line::styled(
            format!("  ! {error}"),
            Style::default().fg(Color::Red),
        ));
    }
    let title = match form.edit_id {
        Some(id) => format!(" edit download #{id} — Tab/↑↓ move · ←/→ select · Ctrl-S save · Esc "),
        None => format!(
            " add download to {} — Tab/↑↓ move · ←/→ select · Ctrl-S save · Esc ",
            form.scope.title()
        ),
    };
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
        area,
    );
}

/// One download form field rendered for display.
fn download_field_value(form: &DownloadForm, field: DownloadField) -> String {
    match field {
        DownloadField::Label => form.label.clone(),
        DownloadField::Url => form.url.clone(),
        DownloadField::Note => form.note.clone(),
        DownloadField::Kind => DOWNLOAD_KINDS
            .get(form.kind)
            .copied()
            .unwrap_or_default()
            .as_str()
            .to_owned(),
        DownloadField::Platform => DOWNLOAD_PLATFORMS
            .get(form.platform)
            .copied()
            .unwrap_or_default()
            .as_str()
            .to_owned(),
    }
}

/// An interactive realm flow opened from a console line.
enum RealmFlow {
    /// `realm add` — a blank add form.
    Add,
    /// `realm edit` — pick a realm, then its edit form.
    EditPick,
    /// `realm edit <id|name>` — the edit form for the named realm.
    EditSelector(String),
    /// `realm delete` — pick a realm, then confirm.
    DeletePick,
    /// `realm delete <id|name>` — confirm deleting the named realm.
    DeleteSelector(String),
}

/// An interactive downloads flow opened from a console line.
enum DownloadFlow {
    /// `download` — the targeted realm's downloads, picking a realm first when none is targeted.
    Targeted,
    /// `download site` — the downloads tied to no realm.
    SiteWide,
}

/// Classifies a console line as an interactive downloads flow, or `None` to fall through to the
/// parser. Only the two bare forms are interactive; `download list/add/edit/rm/move` are one-shots.
fn download_flow(tokens: &[String]) -> Option<DownloadFlow> {
    let parts: Vec<&str> = tokens.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["download"] => Some(DownloadFlow::Targeted),
        ["download", "site"] => Some(DownloadFlow::SiteWide),
        _ => None,
    }
}

/// Classifies a console line as an interactive realm flow, or `None` to fall through to the parser.
/// Bare `realm add/edit/delete` and the single-selector forms are interactive; anything with flags
/// (a `-`-prefixed token, or extra positionals) goes to the flag-based one-shot path.
fn realm_flow(tokens: &[String]) -> Option<RealmFlow> {
    let parts: Vec<&str> = tokens.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["realm", "add"] => Some(RealmFlow::Add),
        ["realm", "edit"] => Some(RealmFlow::EditPick),
        ["realm", "delete"] => Some(RealmFlow::DeletePick),
        ["realm", "edit", selector] if !selector.starts_with('-') => {
            Some(RealmFlow::EditSelector((*selector).to_owned()))
        }
        ["realm", "delete", selector] if !selector.starts_with('-') => {
            Some(RealmFlow::DeleteSelector((*selector).to_owned()))
        }
        _ => None,
    }
}

/// Validates a realm form, parsing its text fields into the typed request values.
fn parse_form(form: &RealmForm) -> Result<RealmFormValues, String> {
    let name = form.name.trim();
    if name.is_empty() {
        return Err("name is required".to_owned());
    }
    let address = form.address.trim();
    if address.is_empty() {
        return Err("address is required".to_owned());
    }
    let port = parse_port(&form.port, "port")?;
    let grpc_port = parse_port(&form.grpc_port, "grpc port")?;
    let mut client_builds = Vec::new();
    for token in form
        .client_builds
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
    {
        let build = token
            .parse::<i32>()
            .map_err(|_err| format!("client build must be a number: {token:?}"))?;
        client_builds.push(build);
    }
    if client_builds.is_empty() {
        client_builds.push(crate::DEFAULT_CLIENT_BUILD);
    }
    let realm_type = REALM_TYPES.get(form.realm_type).map_or(0, |(_, ty)| *ty);
    let ssh = form.ssh_host.trim();
    // Catch a bad endpoint here, in the form, rather than at connect time — and store the same
    // canonical `scheme://host:port` shape a context's `grpc_endpoint` uses.
    let grpc_endpoint = crate::validated_grpc_endpoint(form.grpc_endpoint.clone(), grpc_port)
        .map_err(|err| err.to_string())?;
    Ok(RealmFormValues {
        name: name.to_owned(),
        address: address.to_owned(),
        port,
        grpc_port,
        realm_type,
        flags: form.flags(),
        client_builds,
        ssh_host: (!ssh.is_empty()).then(|| ssh.to_owned()),
        grpc_endpoint,
    })
}

/// Parses a port field as a non-negative `i32`, with a field-named error.
fn parse_port(text: &str, field: &str) -> Result<i32, String> {
    let value = text
        .trim()
        .parse::<i32>()
        .map_err(|_err| format!("{field} must be a number: {:?}", text.trim()))?;
    if value < 0 {
        return Err(format!("{field} must not be negative"));
    }
    Ok(value)
}

/// Draws the realm add/edit form, centered, with the focused field highlighted.
fn render_form(frame: &mut ratatui::Frame, form: &RealmForm) {
    let full = frame.area();
    let rows = u16::try_from(FORM_FIELDS.len()).unwrap_or(10);
    let area = centered(full, 72, (rows + 4).max(6));
    let mut lines: Vec<Line> = FORM_FIELDS
        .iter()
        .enumerate()
        .map(|(i, &field)| {
            let value = form_field_value(form, field);
            let marker = if i == form.focus { "▸ " } else { "  " };
            let text = format!("{marker}{:>13}  {value}", field.label());
            let style = if i == form.focus {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default().fg(Color::Cyan)
            };
            Line::styled(text, style)
        })
        .collect();
    if let Some(error) = &form.error {
        lines.push(Line::styled(
            format!("  ! {error}"),
            Style::default().fg(Color::Red),
        ));
    }
    let title = match form.edit_id {
        Some(id) => format!(" edit realm #{id} — Tab/↑↓ move · Space toggle · Ctrl-S save · Esc "),
        None => " add realm — Tab/↑↓ move · Space toggle · Ctrl-S save · Esc ".to_owned(),
    };
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(title)),
        area,
    );
}

/// The display value of one form field.
fn form_field_value(form: &RealmForm, field: FormField) -> String {
    let checkbox = |on: bool| if on { "[x]" } else { "[ ]" };
    match field {
        FormField::Name => form.name.clone(),
        FormField::Address => form.address.clone(),
        FormField::Port => form.port.clone(),
        FormField::GrpcPort => form.grpc_port.clone(),
        FormField::GrpcEndpoint => form.grpc_endpoint.clone(),
        FormField::RealmType => {
            let label = REALM_TYPES
                .get(form.realm_type)
                .map_or("?", |(name, _)| name);
            format!("< {label} >")
        }
        FormField::Recommended => checkbox(form.recommended).to_owned(),
        FormField::NewPlayers => checkbox(form.new_players).to_owned(),
        FormField::ClientBuilds => form.client_builds.clone(),
        FormField::SshHost => {
            if form.ssh_host.trim().is_empty() {
                "<none>".to_owned()
            } else {
                form.ssh_host.clone()
            }
        }
    }
}

/// Draws the delete-confirmation overlay.
fn render_confirm(frame: &mut ratatui::Frame, confirm: &ConfirmDelete) {
    // Two borders around the prompt and the key hint.
    let area = centered(frame.area(), 60, 4);
    let subject = match confirm.target {
        DeleteTarget::Realm(id) => format!("realm #{id} {}", confirm.name),
        DeleteTarget::Download { id, .. } => format!("download #{id} {}", confirm.name),
    };
    let text =
        format!("Delete {subject}?  This cannot be undone.\n   y = delete    n / Esc = cancel");
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(text).block(
            Block::default()
                .borders(Borders::ALL)
                .title(" confirm delete ")
                .style(Style::default().fg(Color::Red)),
        ),
        area,
    );
}

/// Splits a console line into arguments the way a shell would, so a value with a space in it can be
/// quoted: `download add --label "Windows Client"`.
///
/// One-shot mode gets this from the user's shell; the console has no shell, and splitting on
/// whitespace alone both breaks such a value in half and leaves the quotes in the ones it doesn't.
/// `'...'` is literal throughout; inside `"..."` and outside quotes a backslash escapes the next
/// character. An unterminated quote is an error rather than a command that silently splits wrong.
fn split_line(line: &str) -> Result<Vec<String>, &'static str> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    // Set while a token is being built, so `--note ""` yields an empty argument rather than nothing.
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if started {
                    tokens.push(std::mem::take(&mut token));
                    started = false;
                }
            }
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => token.push(c),
                        None => return Err("unterminated ' quote"),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            // Only the two characters that would otherwise end or escape; anything
                            // else keeps its backslash, so a Windows-ish path stays intact.
                            Some(escaped @ ('"' | '\\')) => token.push(escaped),
                            Some(other) => {
                                token.push('\\');
                                token.push(other);
                            }
                            None => return Err("unterminated \" quote"),
                        },
                        Some(c) => token.push(c),
                        None => return Err("unterminated \" quote"),
                    }
                }
            }
            '\\' => {
                started = true;
                match chars.next() {
                    Some(escaped) => token.push(escaped),
                    None => return Err("line ends in a trailing backslash"),
                }
            }
            c => {
                started = true;
                token.push(c);
            }
        }
    }
    if started {
        tokens.push(token);
    }
    Ok(tokens)
}

/// The index where the word before `cursor` begins — skipping any whitespace immediately before the
/// cursor, then the run of non-whitespace — for Ctrl-W deletion.
fn word_start_before(input: &[char], cursor: usize) -> usize {
    let mut start = cursor;
    while start > 0 && input.get(start - 1).is_some_and(|c| c.is_whitespace()) {
        start -= 1;
    }
    while start > 0 && input.get(start - 1).is_some_and(|c| !c.is_whitespace()) {
        start -= 1;
    }
    start
}

/// A kind of dynamic, server-sourced name to complete at an argument position.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NameKind {
    Account,
    Realm,
    Character,
    /// A plugin that can be installed: on disk but not yet registered (`plugins install`).
    InstallablePlugin,
    /// A plugin that is installed: registered, so it can be uninstalled or reloaded
    /// (`plugins uninstall` / `plugins reload`).
    InstalledPlugin,
}

/// Classifies whether the token under the cursor is a dynamic name argument (and which kind),
/// returning the kind and the partial token. `None` means a static command-tree completion applies.
fn name_completion(line: &str) -> Option<(NameKind, String)> {
    let trailing_space = line.ends_with(char::is_whitespace);
    let mut tokens: Vec<&str> = line.split_whitespace().collect();
    let partial = if trailing_space {
        String::new()
    } else {
        tokens.pop().unwrap_or("").to_owned()
    };

    // The value of `--realm <id|name>` completes a realm name.
    if tokens.last() == Some(&"--realm") {
        return Some((NameKind::Realm, partial));
    }
    // The value of `account list --account <name>` completes an account name.
    if tokens.last() == Some(&"--account") {
        return Some((NameKind::Account, partial));
    }
    // `gm <command...> on <character>` — the token after a trailing literal `on` completes a
    // character (the GM command's target).
    if tokens.first() == Some(&"gm") && tokens.last() == Some(&"on") {
        return Some((NameKind::Character, partial));
    }

    // A name argument is the FIRST positional after its leaf subcommand; past it, no name applies.
    let (path, positionals) = command_path(&tokens);
    if positionals != 0 {
        return None;
    }
    let kind = match path.as_slice() {
        [head, sub]
            if head == "account"
                && matches!(
                    sub.as_str(),
                    "get" | "delete" | "lock" | "unlock" | "ban" | "unban" | "characters"
                ) =>
        {
            NameKind::Account
        }
        // `account set <password|gmlevel|expansion> <name>` — the account name is the first positional.
        [head, sub, _attr] if head == "account" && sub == "set" => NameKind::Account,
        [cmd] if cmd == "kick" => NameKind::Character,
        [head, sub] if head == "plugins" && sub == "install" => NameKind::InstallablePlugin,
        [head, sub] if head == "plugins" && matches!(sub.as_str(), "uninstall" | "reload") => {
            NameKind::InstalledPlugin
        }
        // `plugins config <list|set|reset> <name>` — the plugin name is the first positional after the
        // config verb, and only an installed plugin has settings to read or change.
        [head, sub, verb]
            if head == "plugins"
                && sub == "config"
                && matches!(verb.as_str(), "list" | "set" | "reset") =>
        {
            NameKind::InstalledPlugin
        }
        [head, sub] if head == "realm" && matches!(sub.as_str(), "use" | "edit" | "delete") => {
            NameKind::Realm
        }
        _ => return None,
    };
    Some((kind, partial))
}

/// Walks the clap command tree over `tokens`, returning the matched subcommand path and the number
/// of positional tokens given after the deepest subcommand (a flag's value is skipped, not counted).
fn command_path(tokens: &[&str]) -> (Vec<String>, usize) {
    let mut command = crate::ReplLine::command();
    let mut path = Vec::new();
    let mut positionals = 0;
    let mut skip_value = false;
    for &token in tokens {
        if skip_value {
            skip_value = false;
            continue;
        }
        if token.starts_with('-') {
            skip_value = flag_takes_value(&command, token);
            continue;
        }
        match command.find_subcommand(token).cloned() {
            Some(sub) => {
                path.push(token.to_owned());
                command = sub;
                positionals = 0;
            }
            None => positionals += 1,
        }
    }
    (path, positionals)
}

/// Whether the long flag `token` of `command` consumes a following value (vs a boolean toggle).
fn flag_takes_value(command: &clap::Command, token: &str) -> bool {
    let long = token.trim_start_matches('-');
    command.get_arguments().any(|arg| {
        arg.get_long() == Some(long)
            && !matches!(
                arg.get_action(),
                clap::ArgAction::SetTrue
                    | clap::ArgAction::SetFalse
                    | clap::ArgAction::Count
                    | clap::ArgAction::Help
                    | clap::ArgAction::Version
            )
    })
}

/// Computes the static autocomplete candidates for the token under the cursor, walking the clap
/// command tree of [`crate::ReplLine`]: descend through the already-complete tokens, then offer the
/// subcommand names (and long flags) that start with the partial token, each labelled with its
/// description so the popup explains every command.
fn static_complete(line: &str) -> Vec<Suggestion> {
    let trailing_space = line.ends_with(char::is_whitespace);
    let mut tokens: Vec<&str> = line.split_whitespace().collect();
    let partial = if trailing_space {
        ""
    } else {
        tokens.pop().unwrap_or("")
    };

    let mut command = crate::ReplLine::command();
    for token in tokens {
        match command.find_subcommand(token).cloned() {
            Some(sub) => command = sub,
            // Not a subcommand: at a leaf command the token is a positional arg, so stay here (its
            // flags can still complete); at a command that *has* subcommands it is an unknown path.
            None if command.get_subcommands().next().is_some() => return Vec::new(),
            None => {}
        }
    }

    let mut candidates: Vec<Suggestion> = command
        .get_subcommands()
        .filter(|sub| sub.get_name().starts_with(partial))
        .map(|sub| {
            let name = sub.get_name().to_owned();
            let label = match sub.get_about() {
                Some(about) => format!("{name}  —  {}", first_line(&about.to_string())),
                None => name.clone(),
            };
            Suggestion { value: name, label }
        })
        .collect();
    if partial.starts_with('-') {
        candidates.extend(command.get_arguments().filter_map(|arg| {
            let long = arg.get_long()?;
            let flag = format!("--{long}");
            if !flag.starts_with(partial) {
                return None;
            }
            let label = match arg.get_help() {
                Some(help) => format!("{flag}  —  {}", first_line(&help.to_string())),
                None => flag.clone(),
            };
            Some(Suggestion { value: flag, label })
        }));
    }
    candidates.sort_by(|a, b| a.value.cmp(&b.value));
    candidates.dedup_by(|a, b| a.value == b.value);
    candidates
}

/// The first line of a (possibly multi-line) help string, for a one-line popup label.
fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

/// Renders a plugin's autocomplete popup label: the name, then a dimmed version and a first-line
/// description snippet, so the operator sees the metadata while [`Suggestion::value`] (the bare
/// name) is what gets inserted into the command line.
fn plugin_label(info: &PluginInfo) -> String {
    let version = if info.version.is_empty() {
        String::new()
    } else {
        format!("  v{}", info.version)
    };
    let description = match info.description.lines().next() {
        Some(line) if !line.is_empty() => {
            let snippet: String = line.chars().take(48).collect();
            format!("  — {snippet}")
        }
        _ => String::new(),
    };
    format!("{}{version}{description}", info.name)
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    use super::{
        App, Config, ConfirmDelete, DOWNLOAD_FIELDS, DeleteTarget, DownloadEntry, DownloadFlow,
        DownloadForm, DownloadList, DownloadScope, NameKind, Overlay, PickerMode, PluginInfo,
        RealmEntry, RealmForm, RealmPicker, Suggestion, centered, download_flow, name_completion,
        plugin_label, split_line, static_complete, word_start_before,
    };

    /// A console line as the submit path sees it.
    fn tokens(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    /// The inserted values of a suggestion list, for assertions.
    fn values(suggestions: Vec<Suggestion>) -> Vec<String> {
        suggestions.into_iter().map(|s| s.value).collect()
    }

    #[test]
    fn ctrl_w_deletes_the_word_and_its_trailing_space() {
        let input: Vec<char> = "account create ".chars().collect();
        // From the end: skip the trailing space, then delete "create" — leaving "account ".
        assert_eq!(word_start_before(&input, input.len()), "account ".len());
    }

    #[test]
    fn ctrl_w_at_line_start_deletes_nothing() {
        let input: Vec<char> = "abc".chars().collect();
        assert_eq!(word_start_before(&input, 0), 0);
    }

    #[test]
    fn completes_realm_subcommands_and_their_name_argument() {
        assert!(values(static_complete("realm ")).contains(&"use".to_owned()));
        assert!(values(static_complete("realm ")).contains(&"add".to_owned()));
        assert_eq!(
            name_completion("realm use "),
            Some((NameKind::Realm, String::new()))
        );
        assert_eq!(
            name_completion("realm edit ka"),
            Some((NameKind::Realm, "ka".to_owned()))
        );
    }

    #[test]
    fn completes_top_level_commands_from_a_prefix() {
        assert!(values(static_complete("acc")).contains(&"account".to_owned()));
        assert!(values(static_complete("")).contains(&"realm".to_owned()));
        assert!(values(static_complete("")).contains(&"plugins".to_owned()));
    }

    #[test]
    fn command_suggestions_carry_their_description() {
        let realm = static_complete("real")
            .into_iter()
            .find(|s| s.value == "realm")
            .expect("realm command");
        // The label is the name plus the clap `about` text.
        assert!(realm.label.starts_with("realm"));
        assert!(realm.label.len() > "realm".len());
    }

    #[test]
    fn completes_account_subcommands() {
        assert!(values(static_complete("account cr")).contains(&"create".to_owned()));
        let all = values(static_complete("account "));
        assert!(all.contains(&"delete".to_owned()) && all.contains(&"ban".to_owned()));
        // `set` is its own group: `account set password|gmlevel|expansion`.
        assert!(all.contains(&"set".to_owned()));
        let set = values(static_complete("account set "));
        assert!(set.contains(&"password".to_owned()) && set.contains(&"gmlevel".to_owned()));
    }

    #[test]
    fn completes_long_flags() {
        assert!(values(static_complete("account delete bob --")).contains(&"--force".to_owned()));
    }

    #[test]
    fn offers_nothing_past_the_known_command_path() {
        // After a leaf command's positional args there is no subcommand to complete.
        assert!(static_complete("account create bob ").is_empty());
    }

    #[test]
    fn classifies_account_name_positions() {
        assert_eq!(
            name_completion("account get "),
            Some((NameKind::Account, String::new()))
        );
        assert_eq!(
            name_completion("account delete bo"),
            Some((NameKind::Account, "bo".to_owned()))
        );
        // Past the name argument (a second positional) → not a name position.
        assert_eq!(name_completion("account delete bob "), None);
        // `create` is excluded (a fresh name).
        assert_eq!(name_completion("account create "), None);
        // `account list --account <name>` completes the filter's account name.
        assert_eq!(
            name_completion("account list --account ca"),
            Some((NameKind::Account, "ca".to_owned()))
        );
        // `account set <attr> <name>` completes the account name.
        assert_eq!(
            name_completion("account set gmlevel "),
            Some((NameKind::Account, String::new()))
        );
        assert_eq!(
            name_completion("account set password bo"),
            Some((NameKind::Account, "bo".to_owned()))
        );
    }

    #[test]
    fn classifies_character_and_realm_positions() {
        assert_eq!(
            name_completion("kick "),
            Some((NameKind::Character, String::new()))
        );
        // The GM target completes after a trailing `on`.
        assert_eq!(
            name_completion("gm additem 1234 5 on "),
            Some((NameKind::Character, String::new()))
        );
        assert_eq!(
            name_completion("gm revive on Bo"),
            Some((NameKind::Character, "Bo".to_owned()))
        );
        assert_eq!(
            name_completion("--realm ka"),
            Some((NameKind::Realm, "ka".to_owned()))
        );
    }

    #[test]
    fn plain_commands_are_static() {
        assert_eq!(name_completion("account "), None);
        assert_eq!(name_completion("acc"), None);
        // `gm` before its `on` clause is not a name position.
        assert_eq!(name_completion("gm additem "), None);
    }

    #[test]
    fn classifies_plugin_name_positions_by_install_state() {
        assert_eq!(
            name_completion("plugins install "),
            Some((NameKind::InstallablePlugin, String::new()))
        );
        assert_eq!(
            name_completion("plugins uninstall he"),
            Some((NameKind::InstalledPlugin, "he".to_owned()))
        );
        assert_eq!(
            name_completion("plugins reload he"),
            Some((NameKind::InstalledPlugin, "he".to_owned()))
        );
        // `list` takes no name argument.
        assert_eq!(name_completion("plugins list "), None);
    }

    #[test]
    fn plugin_label_shows_name_version_and_description() {
        let info = PluginInfo {
            name: "hello".to_owned(),
            version: "1.2.0".to_owned(),
            description: "A greeter".to_owned(),
            ..PluginInfo::default()
        };
        let label = plugin_label(&info);
        assert!(label.starts_with("hello"));
        assert!(label.contains("v1.2.0"));
        assert!(label.contains("A greeter"));
    }

    #[test]
    fn plugin_label_omits_absent_metadata() {
        let info = PluginInfo {
            name: "bare".to_owned(),
            ..PluginInfo::default()
        };
        assert_eq!(plugin_label(&info), "bare");
    }

    #[test]
    fn bare_download_opens_the_targeted_realms_editor() {
        assert!(matches!(
            download_flow(&tokens("download")),
            Some(DownloadFlow::Targeted)
        ));
    }

    #[test]
    fn download_site_opens_the_site_wide_editor() {
        assert!(matches!(
            download_flow(&tokens("download site")),
            Some(DownloadFlow::SiteWide)
        ));
    }

    #[test]
    fn download_subcommands_stay_one_shots() {
        // These have to reach clap: intercepting them would break `download add --label ...`.
        for line in [
            "download list",
            "download list --site",
            "download add --label X --url https://e.com/x.zip",
            "download rm 4",
            "download move 4 up",
        ] {
            assert!(
                download_flow(&tokens(line)).is_none(),
                "{line:?} should fall through to the parser"
            );
        }
    }

    #[test]
    fn the_site_wide_scope_is_realm_zero_on_the_wire() {
        assert_eq!(DownloadScope::SiteWide.realm_id(), 0);
        assert_eq!(DownloadScope::Realm(3, "Karazhan".to_owned()).realm_id(), 3);
    }

    #[test]
    fn only_the_two_selects_are_non_text_fields() {
        let non_text: Vec<&str> = DOWNLOAD_FIELDS
            .iter()
            .filter(|field| !field.is_text())
            .map(|field| field.label())
            .collect();

        assert_eq!(non_text, ["kind", "platform"]);
    }

    #[test]
    fn every_download_field_has_a_distinct_label() {
        let mut labels: Vec<&str> = DOWNLOAD_FIELDS.iter().map(|f| f.label()).collect();
        let count = labels.len();
        labels.sort_unstable();
        labels.dedup();

        assert_eq!(labels.len(), count, "two fields would render identically");
    }

    /// The bug this fixes: `--label "Windows Client"` reached clap as two arguments, and a
    /// single-word value kept its quotes, so rows landed in the database labelled `"WoW"`.
    #[test]
    fn a_quoted_value_survives_as_one_argument() {
        // Arrange
        let line = r#"download add --label "Windows Client" --url https://example.com/w.zip"#;

        // Act
        let tokens = split_line(line).expect("the quotes are balanced");

        // Assert
        assert_eq!(
            tokens,
            [
                "download",
                "add",
                "--label",
                "Windows Client",
                "--url",
                "https://example.com/w.zip",
            ]
        );
    }

    #[test]
    fn quotes_around_a_single_word_are_stripped() {
        assert_eq!(
            split_line(r#"--label "WoW""#),
            Ok(vec!["--label".to_owned(), "WoW".to_owned(),])
        );
    }

    #[test]
    fn single_quotes_group_without_interpreting_anything() {
        assert_eq!(
            split_line(r#"--note 'a "quoted" \word'"#),
            Ok(vec!["--note".to_owned(), r#"a "quoted" \word"#.to_owned()])
        );
    }

    #[test]
    fn a_backslash_escapes_the_character_after_it() {
        assert_eq!(
            split_line(r"--label Some\ thing"),
            Ok(vec!["--label".to_owned(), "Some thing".to_owned()])
        );
    }

    #[test]
    fn a_quote_can_be_escaped_inside_a_double_quoted_value() {
        assert_eq!(
            split_line(r#"--label "The \"Best\" Client""#),
            Ok(vec![
                "--label".to_owned(),
                r#"The "Best" Client"#.to_owned()
            ])
        );
    }

    /// A backslash that isn't escaping a quote keeps itself, so a pasted path stays intact.
    #[test]
    fn an_ordinary_backslash_inside_double_quotes_is_kept() {
        assert_eq!(
            split_line(r#""C:\Games\WoW""#),
            Ok(vec![r"C:\Games\WoW".to_owned()])
        );
    }

    #[test]
    fn an_empty_quoted_value_is_still_an_argument() {
        assert_eq!(
            split_line(r#"--note "" --kind client"#),
            Ok(vec![
                "--note".to_owned(),
                String::new(),
                "--kind".to_owned(),
                "client".to_owned(),
            ])
        );
    }

    #[test]
    fn an_unterminated_quote_is_refused_rather_than_split_wrongly() {
        assert!(split_line(r#"--label "Windows Client"#).is_err());
        assert!(split_line("--label 'Windows Client").is_err());
        assert!(split_line(r"--label trailing\").is_err());
    }

    /// Unquoted lines have to tokenize exactly as they did before, since every existing command is
    /// written that way.
    #[test]
    fn an_unquoted_line_splits_on_whitespace_as_before() {
        let line = "  download list   --realm 3  ";

        assert_eq!(
            split_line(line).expect("no quotes to balance"),
            line.split_whitespace().collect::<Vec<_>>()
        );
    }

    /// A console with the completion popup open, so that widget has something to draw too.
    fn populated_app() -> App {
        let mut app = App::new(
            "http://127.0.0.1:50051",
            None,
            Config::default(),
            "test".to_owned(),
        );
        app.suggestions = vec![
            Suggestion::plain("download".to_owned()),
            Suggestion::plain("account".to_owned()),
        ];
        app.input = vec!['d'];
        app.cursor = 1;
        app
    }

    fn a_realm() -> RealmEntry {
        RealmEntry {
            id: 1,
            name: "Karazhan".to_owned(),
            address: "127.0.0.1".to_owned(),
            port: 8085,
            realm_type: 0,
            flags: 0,
            client_builds: vec![5875],
            grpc_port: 50052,
        }
    }

    fn a_download() -> DownloadEntry {
        DownloadEntry {
            id: 1,
            label: "Windows Client".to_owned(),
            url: "https://example.com/client.zip".to_owned(),
            kind: crate::KindArg::Client,
            platform: crate::PlatformArg::Windows,
            note: "1.12.1".to_owned(),
            sort_order: 0,
        }
    }

    /// Every modal state the console can be in, named for the failure message. Rebuilt per size
    /// because an overlay is owned, not cloned.
    fn every_overlay() -> Vec<(&'static str, Option<Overlay>)> {
        let scope = || DownloadScope::Realm(1, "Karazhan".to_owned());
        vec![
            ("no overlay", None),
            (
                "realm picker",
                Some(Overlay::Picker(RealmPicker {
                    realms: vec![a_realm()],
                    selected: 0,
                    mode: PickerMode::Target,
                })),
            ),
            (
                "realm form",
                Some(Overlay::Form(Box::new(RealmForm::new_add()))),
            ),
            (
                "delete confirmation",
                Some(Overlay::Confirm(ConfirmDelete {
                    target: DeleteTarget::Realm(1),
                    name: "Karazhan".to_owned(),
                })),
            ),
            (
                "downloads list",
                Some(Overlay::Downloads(DownloadList {
                    scope: scope(),
                    entries: vec![a_download()],
                    selected: 0,
                })),
            ),
            (
                "empty downloads list",
                Some(Overlay::Downloads(DownloadList {
                    scope: scope(),
                    entries: Vec::new(),
                    selected: 0,
                })),
            ),
            (
                "download form",
                Some(Overlay::DownloadForm(Box::new(DownloadForm::new_add(
                    scope(),
                    0,
                )))),
            ),
        ]
    }

    /// A terminal can be dragged to any size and the console has to keep drawing at all of them:
    /// ratatui panics when a widget lands outside the buffer, which takes the session down
    /// mid-command. The interesting sizes are the ones shorter than an overlay's or the completion
    /// popup's natural height.
    #[test]
    fn the_console_renders_at_every_terminal_size() {
        for (width, height) in [
            (1, 1),
            (2, 1),
            (40, 2),
            (40, 3),
            (40, 5),
            (10, 9),
            (130, 45),
        ] {
            for (label, overlay) in every_overlay() {
                // Arrange
                let mut app = populated_app();
                app.overlay = overlay;
                let mut terminal = Terminal::new(TestBackend::new(width, height))
                    .expect("a TestBackend terminal is infallible");

                // Act
                let drawn = terminal.draw(|frame| app.render(frame));

                // Assert
                assert!(
                    drawn.is_ok(),
                    "{label} should draw at {width}x{height}: {drawn:?}"
                );
            }
        }
    }

    /// Every overlay asks for more room than a shrunken terminal has; the answer must be a smaller
    /// overlay, not a panic. (`clamp(min, max)` panics when `max < min`, which is what a window
    /// dragged down to two rows produces.)
    #[test]
    fn an_overlay_shrinks_to_a_terminal_smaller_than_its_minimum() {
        // Arrange
        let tiny = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 1,
        };

        // Act
        let area = centered(tiny, 78, 14);

        // Assert
        assert_eq!(
            (area.width, area.height),
            (2, 1),
            "the overlay should fill the terminal it cannot fit in"
        );
    }
}
