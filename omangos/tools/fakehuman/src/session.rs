//! One world connection, run the way the 1.12.1 client runs it.
//!
//! benilla-protocol's session is blocking, so it is split in two:
//!
//! - a **reader thread** blocks on [`WorldReader::poll`] and forwards every decoded event batch;
//!   on `SMSG_LOGOUT_COMPLETE` it hands its half back and exits, so the actor can rejoin the
//!   halves and close the socket;
//! - the **session actor** (a tokio task) owns the [`WorldWriter`] and the [`Mirror`] (published
//!   through a `watch` channel). It folds events into the mirror and sends what the client owes
//!   for them (mover claim, teleport / worldport / speed / mode / knockback acks, name queries),
//!   keeps the session alive with the 30 s `CMSG_PING`, runs walks as `MSG_MOVE_*` streams with a
//!   500 ms heartbeat, and executes the scenario's commands.

use std::time::{Duration, Instant};

use anyhow::Context as _;
use benilla_protocol::messages::opcode;
use benilla_protocol::{
    Character, Poll, SessionEvent, SpeedKind, WorldReader, WorldSession, WorldWriter, auth,
};
use benilla_srp::SESSION_KEY_LENGTH;
use tokio::sync::{mpsc, oneshot, watch};

use crate::character::CharSpec;
use crate::error::HumanError;
use crate::mirror::{Mirror, Reaction};
use crate::path::{self, Pos};

/// `MOVEFLAG_FORWARD`.
const MOVEFLAG_FORWARD: u32 = 0x0000_0001;
/// `MOVEFLAG_JUMPING`: set on the knockback ack, whose jump tail rides with it.
const MOVEFLAG_JUMPING: u32 = 0x0000_2000;
/// The mode bits a granted root / water walk / feather fall / hover sets, which every later
/// movement packet must echo.
const MODE_BITS: u32 = 0x0000_1000 | 0x1000_0000 | 0x2000_0000 | 0x4000_0000;
/// The client's `MSG_MOVE_HEARTBEAT` period while moving (benilla `movement_net`, reference
/// `0x615b80`: now + 500 ms).
const HEARTBEAT: Duration = Duration::from_millis(500);
/// The client's keepalive period (reference `0x537ff0`); the server kicks pings under ~27 s apart.
const PING_INTERVAL: Duration = Duration::from_secs(30);
/// How often the actor advances a walk and fires due timers.
const TICK: Duration = Duration::from_millis(50);
/// 1.12.1 gravity (yd/s²), for a knockback's flight time.
const GRAVITY: f32 = 19.291_105;
/// How long a dropped [`crate::Human`] keeps its session to log out cleanly.
const DROP_LOGOUT_GRACE: Duration = Duration::from_secs(30);

/// Where to log in.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// realmd `host[:port]` (port 3724 when none).
    pub realmd: String,
    /// The realm to enter, by name (case-insensitive); the first listed when `None`.
    pub realm: Option<String>,
    /// Override the realm list's world address (`host:port`).
    pub world: Option<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            realmd: "127.0.0.1:3724".to_owned(),
            realm: None,
            world: None,
        }
    }
}

/// Which character to enter the world as.
#[derive(Debug, Clone)]
pub enum CharacterChoice {
    /// An existing character of this name.
    Existing(String),
    /// This character, created first when the account has none of that name.
    CreateIfMissing(CharSpec),
}

impl CharacterChoice {
    fn name(&self) -> &str {
        match self {
            Self::Existing(name) => name,
            Self::CreateIfMissing(spec) => &spec.name,
        }
    }
}

/// The outcome of [`create_character_blocking`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    /// The character was created.
    New,
    /// The account already had a character of that name.
    AlreadyThere,
}

/// A world session at character select: authenticated, character list read.
struct AtCharSelect {
    session: WorldSession,
    characters: Vec<Character>,
}

/// SRP6 logon, realm pick, world handshake and the character list.
fn connect_to_char_select(
    server: &ServerConfig,
    account: &str,
    password: &str,
) -> Result<AtCharSelect, HumanError> {
    let mut logon =
        benilla_protocol::logon(&server.realmd, account, password, auth::LOCALE_TAG_EN_US)
            .map_err(|err| {
                HumanError::Login(format!("realmd logon at {} failed: {err:#}", server.realmd))
            })?;
    let address = match (&server.world, &server.realm) {
        (Some(world), _) => world.clone(),
        (None, Some(wanted)) => logon
            .realms
            .iter()
            .find(|realm| realm.name.eq_ignore_ascii_case(wanted))
            .map(|realm| realm.address.clone())
            .ok_or_else(|| {
                HumanError::Login(format!(
                    "no realm named `{wanted}` (listed: {})",
                    logon
                        .realms
                        .iter()
                        .map(|r| r.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?,
        (None, None) => logon
            .realms
            .first()
            .map(|realm| realm.address.clone())
            .ok_or_else(|| HumanError::Login("realmd listed no realms".to_owned()))?,
    };
    // The realmd socket is not needed once the world handshake has the session key.
    logon.close();
    world_char_select(&address, account, logon.session_key)
}

/// The world handshake with a session key realmd issued, and the character list.
fn world_char_select(
    address: &str,
    account: &str,
    session_key: [u8; SESSION_KEY_LENGTH],
) -> Result<AtCharSelect, HumanError> {
    let mut session = WorldSession::connect(address, account, session_key)
        .map_err(|err| HumanError::Login(format!("world handshake with {address}: {err:#}")))?;
    let characters = session
        .char_enum()
        .context("reading the character list")
        .map_err(HumanError::Wire)?;
    Ok(AtCharSelect {
        session,
        characters,
    })
}

/// Create `spec` on the account unless it already has a character of that name, then disconnect.
pub fn create_character_blocking(
    server: &ServerConfig,
    account: &str,
    password: &str,
    spec: &CharSpec,
) -> Result<Created, HumanError> {
    let mut at = connect_to_char_select(server, account, password)?;
    if at
        .characters
        .iter()
        .any(|c| c.name.eq_ignore_ascii_case(&spec.name))
    {
        return Ok(Created::AlreadyThere);
    }
    create_on(&mut at, spec)?;
    Ok(Created::New)
}

fn create_on(at: &mut AtCharSelect, spec: &CharSpec) -> Result<(), HumanError> {
    use benilla_protocol::messages::{CHAR_CREATE_NAME_IN_USE, CHAR_CREATE_SUCCESS};
    let result = at
        .session
        .create_character(&spec.request())
        .context("sending CMSG_CHAR_CREATE")?;
    match result {
        CHAR_CREATE_SUCCESS => {}
        CHAR_CREATE_NAME_IN_USE => {
            return Err(HumanError::Refused(format!(
                "the name {} belongs to another account",
                spec.name
            )));
        }
        other => {
            return Err(HumanError::Refused(format!(
                "character creation of {} refused (SMSG_CHAR_CREATE result {other:#04x})",
                spec.name
            )));
        }
    }
    at.characters = at
        .session
        .char_enum()
        .context("re-reading the character list")?;
    Ok(())
}

/// A character entering the world: the split halves and its roster row.
pub(crate) struct Entering {
    reader: WorldReader,
    writer: WorldWriter,
    pub(crate) character: Character,
}

/// Log in and send `CMSG_PLAYER_LOGIN`; blocking (run it on a blocking thread).
pub(crate) fn enter_world_blocking(
    server: &ServerConfig,
    account: &str,
    password: &str,
    choice: &CharacterChoice,
) -> Result<Entering, HumanError> {
    let at = connect_to_char_select(server, account, password)?;
    pick_and_enter(at, choice)
}

/// [`enter_world_blocking`] past realmd: straight to a world server with a session key already
/// issued (a test's fake world).
#[cfg(test)]
pub(crate) fn enter_world_with_key(
    address: &str,
    account: &str,
    session_key: [u8; SESSION_KEY_LENGTH],
    choice: &CharacterChoice,
) -> Result<Entering, HumanError> {
    let at = world_char_select(address, account, session_key)?;
    pick_and_enter(at, choice)
}

/// Find (or create) the chosen character and send `CMSG_PLAYER_LOGIN`.
fn pick_and_enter(mut at: AtCharSelect, choice: &CharacterChoice) -> Result<Entering, HumanError> {
    let wanted = choice.name();
    let found = |at: &AtCharSelect| {
        at.characters
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(wanted))
            .cloned()
    };
    let character = match (found(&at), choice) {
        (Some(character), _) => character,
        (None, CharacterChoice::CreateIfMissing(spec)) => {
            create_on(&mut at, spec)?;
            found(&at).ok_or_else(|| {
                HumanError::Login(format!("{wanted} was created but is not in the list"))
            })?
        }
        (None, CharacterChoice::Existing(_)) => {
            return Err(HumanError::Login(format!(
                "the account has no character named {wanted} (has: {})",
                at.characters
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    };
    at.session
        .player_login(character.guid)
        .context("sending CMSG_PLAYER_LOGIN")?;
    let (reader, writer) = at
        .session
        .into_split()
        .context("splitting the world session")?;
    Ok(Entering {
        reader,
        writer,
        character,
    })
}

/// A command a [`crate::Human`] sends its session actor.
pub(crate) enum Command {
    /// Run one send against the writer, with the mirror for bookkeeping (a selection, a target).
    Verb {
        verb: Verb,
        done: oneshot::Sender<Result<(), HumanError>>,
    },
    /// Walk the polyline from where we stand through `points`.
    Walk {
        points: Vec<Pos>,
        done: oneshot::Sender<Result<Pos, HumanError>>,
    },
    /// Stop walking where we are.
    Halt {
        done: oneshot::Sender<Result<(), HumanError>>,
    },
    /// Log out and close the connection.
    Logout {
        done: oneshot::Sender<Result<(), HumanError>>,
    },
}

/// One send, run on the actor with the writer and the mirror.
pub(crate) type Verb =
    Box<dyn FnOnce(&mut WorldWriter, &mut Mirror) -> anyhow::Result<()> + Send + 'static>;

/// What the reader thread forwards.
enum ReaderMsg {
    Events(Vec<SessionEvent>),
    /// `SMSG_LOGOUT_COMPLETE` arrived: the reader half, handed back for the rejoin.
    Parked(WorldReader),
    /// The socket failed or closed.
    Closed(String),
}

/// A running session: the command line in and the mirror out.
pub(crate) struct SessionHandle {
    pub(crate) commands: mpsc::Sender<Command>,
    pub(crate) mirror: watch::Receiver<Mirror>,
}

/// Start the reader thread and the session actor for a character that is entering the world.
pub(crate) fn start(entering: Entering) -> Result<SessionHandle, HumanError> {
    let Entering {
        reader,
        writer,
        character,
    } = entering;
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name(format!("fakehuman-rx-{}", character.name))
        .spawn(move || read_loop(reader, &event_tx))
        .context("spawning the world reader thread")?;
    let (mirror_tx, mirror_rx) = watch::channel(Mirror::new(&character));
    let (command_tx, command_rx) = mpsc::channel(64);
    let now = Instant::now();
    let actor = Actor {
        writer,
        mirror: mirror_tx,
        mover: Mover::default(),
        walk: None,
        timers: Vec::new(),
        ping: Ping {
            sequence: 0,
            next_at: now + PING_INTERVAL,
            sent_at: None,
            last_rtt_ms: 0,
        },
        logout: None,
        drop_deadline: None,
    };
    tokio::spawn(actor.run(event_rx, command_rx));
    Ok(SessionHandle {
        commands: command_tx,
        mirror: mirror_rx,
    })
}

/// The reader thread's body. It ends at `SMSG_LOGOUT_COMPLETE` (handing its half back) or when
/// the socket fails or closes; the half is a blocking clone of the socket that nothing else can
/// shut down, so after a session that ended without a completed logout the thread lives until the
/// server closes the connection or the process exits.
fn read_loop(mut reader: WorldReader, events: &mpsc::UnboundedSender<ReaderMsg>) {
    loop {
        match reader.poll() {
            Ok(Poll::Events {
                events: batch,
                opcode,
                ..
            }) => {
                let logged_out = batch
                    .iter()
                    .any(|event| matches!(event, SessionEvent::LoggedOut));
                if !batch.is_empty() && events.send(ReaderMsg::Events(batch)).is_err() {
                    tracing::debug!(opcode, "session actor gone; reader exits");
                    return;
                }
                if logged_out {
                    if events.send(ReaderMsg::Parked(reader)).is_err() {
                        tracing::debug!("session actor gone at logout; reader exits");
                    }
                    return;
                }
            }
            Ok(Poll::Skipped { opcode, reason, .. }) => {
                tracing::debug!(opcode, %reason, "skipped an unparseable server packet");
            }
            Err(err) => {
                if events.send(ReaderMsg::Closed(format!("{err:#}"))).is_err() {
                    tracing::debug!("session actor gone; reader exits");
                }
                return;
            }
        }
    }
}

/// Our movement-flag state as the server last heard it.
#[derive(Debug, Default)]
struct Mover {
    /// Granted root / water walk / feather fall / hover bits.
    mode_bits: u32,
    /// `MOVEFLAG_FORWARD` is on the wire.
    moving: bool,
}

impl Mover {
    fn flags(&self) -> u32 {
        self.mode_bits | if self.moving { MOVEFLAG_FORWARD } else { 0 }
    }
}

/// A walk in progress.
struct Walk {
    /// Start to end; `points[0]` is where this leg of the walk began.
    points: Vec<Pos>,
    started: Instant,
    speed: f32,
    segment: usize,
    last_heartbeat: Instant,
    done: oneshot::Sender<Result<Pos, HumanError>>,
}

/// Sends owed later.
enum Timer {
    /// A server spline on our body ends: `CMSG_MOVE_SPLINE_DONE`.
    SplineDone {
        at: Instant,
        spline_id: u32,
        end: Pos,
    },
    /// A knockback arc lands: `MSG_MOVE_FALL_LAND`.
    FallLand {
        at: Instant,
        end: Pos,
        fall_time_ms: u32,
    },
}

impl Timer {
    fn due(&self) -> Instant {
        match self {
            Self::SplineDone { at, .. } | Self::FallLand { at, .. } => *at,
        }
    }
}

struct Ping {
    sequence: u32,
    next_at: Instant,
    sent_at: Option<Instant>,
    last_rtt_ms: u32,
}

/// Why the actor loop ended.
enum Exit {
    /// Logout completed: rejoin the halves and close.
    Parked(WorldReader),
    /// The socket is gone.
    Closed(String),
    /// The handle was dropped and the grace for a clean logout ran out.
    Abandoned,
}

struct Actor {
    writer: WorldWriter,
    mirror: watch::Sender<Mirror>,
    mover: Mover,
    walk: Option<Walk>,
    timers: Vec<Timer>,
    ping: Ping,
    logout: Option<oneshot::Sender<Result<(), HumanError>>>,
    /// Set once every handle is gone: log out cleanly before this, then give up.
    drop_deadline: Option<Instant>,
}

impl Actor {
    async fn run(
        mut self,
        mut events: mpsc::UnboundedReceiver<ReaderMsg>,
        mut commands: mpsc::Receiver<Command>,
    ) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let exit = loop {
            tokio::select! {
                message = events.recv() => match message {
                    Some(ReaderMsg::Events(batch)) => {
                        if let Err(err) = self.on_events(batch) {
                            break Exit::Closed(format!("{err:#}"));
                        }
                    }
                    Some(ReaderMsg::Parked(reader)) => break Exit::Parked(reader),
                    Some(ReaderMsg::Closed(reason)) => break Exit::Closed(reason),
                    None => break Exit::Closed("the reader thread ended".to_owned()),
                },
                command = commands.recv(), if self.drop_deadline.is_none() => match command {
                    Some(command) => {
                        if let Err(err) = self.on_command(command) {
                            break Exit::Closed(format!("{err:#}"));
                        }
                    }
                    None => {
                        // Every handle is gone without a logout: log out cleanly, as a closed
                        // client window does not, so the character is saved and leaves the world.
                        self.drop_deadline = Some(Instant::now() + DROP_LOGOUT_GRACE);
                        let logout = self
                            .stop_walking("the player was dropped")
                            .and_then(|()| self.writer.logout_request());
                        if let Err(err) = logout {
                            break Exit::Closed(format!("{err:#}"));
                        }
                    }
                },
                _ = tick.tick() => {
                    let now = Instant::now();
                    if self.drop_deadline.is_some_and(|deadline| now >= deadline) {
                        break Exit::Abandoned;
                    }
                    if let Err(err) = self.on_tick(now) {
                        break Exit::Closed(format!("{err:#}"));
                    }
                }
            }
        };
        self.finish(exit);
    }

    /// Settle every pending reply and, after a logout, close the socket.
    fn finish(mut self, exit: Exit) {
        let reason = match exit {
            Exit::Parked(reader) => {
                // Both halves dropped together close the connection.
                match WorldSession::rejoin(reader, self.writer) {
                    Ok(session) => drop(session),
                    Err(err) => tracing::warn!(?err, "rejoining the halves after logout"),
                }
                if let Some(done) = self.logout.take() {
                    let _sent = done.send(Ok(()));
                }
                "logged out".to_owned()
            }
            Exit::Closed(reason) => reason,
            Exit::Abandoned => "dropped without a completed logout".to_owned(),
        };
        self.mirror.send_modify(|mirror| {
            mirror.in_world = false;
            if mirror.ended.is_none() {
                mirror.ended = Some(reason.clone());
            }
        });
        if let Some(walk) = self.walk.take() {
            let _sent = walk
                .done
                .send(Err(HumanError::SessionEnded(reason.clone())));
        }
        if let Some(done) = self.logout.take() {
            let _sent = done.send(Err(HumanError::SessionEnded(reason)));
        }
    }

    fn pose(&self) -> (Pos, f32) {
        let mirror = self.mirror.borrow();
        (mirror.position, mirror.orientation)
    }

    fn self_guid(&self) -> u64 {
        self.mirror.borrow().self_guid
    }

    fn on_events(&mut self, batch: Vec<SessionEvent>) -> anyhow::Result<()> {
        let now = Instant::now();
        for event in batch {
            match &event {
                SessionEvent::Pong { sequence } if *sequence == self.ping.sequence => {
                    if let Some(sent) = self.ping.sent_at.take() {
                        self.ping.last_rtt_ms =
                            u32::try_from(sent.elapsed().as_millis()).unwrap_or(u32::MAX);
                    }
                }
                SessionEvent::LogoutResponse { reason, .. } if *reason != 0 => {
                    if let Some(done) = self.logout.take() {
                        let _sent = done.send(Err(HumanError::Refused(format!(
                            "logout refused (SMSG_LOGOUT_RESPONSE reason {reason}: 1 in combat, \
                             2 frozen, 3 falling)"
                        ))));
                    }
                }
                _ => {}
            }
            let mut owed = Vec::new();
            self.mirror
                .send_modify(|mirror| owed = mirror.apply(event, now));
            for reaction in owed {
                self.react(reaction, now)?;
            }
        }
        Ok(())
    }

    fn react(&mut self, reaction: Reaction, now: Instant) -> anyhow::Result<()> {
        let self_guid = self.self_guid();
        match reaction {
            Reaction::ClaimMover(guid) => self.writer.set_active_mover(guid)?,
            Reaction::WorldportAck => {
                self.halt_walk("worldported");
                self.writer.worldport_ack()?;
            }
            Reaction::TeleportAck { guid, counter } => {
                if guid == self_guid {
                    self.halt_walk("teleported");
                }
                self.writer.teleport_ack(guid, counter)?;
            }
            Reaction::SpeedAck {
                kind,
                guid,
                counter,
                speed,
            } => {
                let (pos, orientation) = self.pose();
                self.writer.force_speed_change_ack(
                    kind,
                    guid,
                    counter,
                    speed,
                    self.mover.flags(),
                    pos,
                    orientation,
                    0.0,
                    0,
                    None,
                    None,
                )?;
                if guid == self_guid && kind == SpeedKind::Run {
                    self.rebase_walk(now, speed);
                }
            }
            Reaction::MoveModeAck {
                guid,
                counter,
                mode,
                apply,
            } => {
                if guid == self_guid {
                    if apply {
                        self.mover.mode_bits |= mode.flag() & MODE_BITS;
                    } else {
                        self.mover.mode_bits &= !mode.flag();
                    }
                    if apply && mode == benilla_protocol::MoveMode::Root {
                        // A rooted client stops; the root ack must carry no moving bit.
                        self.halt_walk("rooted");
                    }
                }
                let pose = self.pose();
                self.writer
                    .move_mode_ack(guid, counter, mode, apply, self.mover.flags(), pose)?;
            }
            Reaction::KnockBackAck {
                guid,
                counter,
                launch,
            } => {
                self.halt_walk("knocked back");
                let (pos, orientation) = self.pose();
                self.writer.knock_back_ack(
                    guid,
                    counter,
                    launch,
                    MOVEFLAG_JUMPING | self.mover.mode_bits,
                    (pos, orientation),
                    None,
                )?;
                // Fly the ballistic arc on flat ground and land where it comes down.
                let rise = (-launch.zspeed).max(0.0);
                let airtime = 2.0 * rise / GRAVITY;
                let travel = launch.xy_speed * airtime;
                let end = [
                    pos[0] + launch.cos_angle * travel,
                    pos[1] + launch.sin_angle * travel,
                    pos[2],
                ];
                self.timers.push(Timer::FallLand {
                    at: now + Duration::from_secs_f32(airtime),
                    end,
                    fall_time_ms: (airtime * 1000.0) as u32,
                });
            }
            Reaction::CompleteCinematic => self.writer.complete_cinematic()?,
            Reaction::NameQuery(guid) => self.writer.name_query(guid)?,
            Reaction::CreatureQuery { entry, guid } => self.writer.creature_query(entry, guid)?,
            Reaction::SplineDone {
                spline_id,
                end,
                after,
            } => {
                self.halt_walk("moved by the server");
                self.timers.push(Timer::SplineDone {
                    at: now + after,
                    spline_id,
                    end,
                });
            }
        }
        Ok(())
    }

    fn on_command(&mut self, command: Command) -> anyhow::Result<()> {
        match command {
            Command::Verb { verb, done } => {
                let mut result = Ok(());
                let writer = &mut self.writer;
                self.mirror
                    .send_modify(|mirror| result = verb(writer, mirror));
                let failed = result.as_ref().err().map(|err| format!("{err:#}"));
                let _sent = done.send(result.map_err(HumanError::Wire));
                if let Some(err) = failed {
                    anyhow::bail!("a send failed: {err}");
                }
            }
            Command::Walk { points, done } => self.start_walk(points, done)?,
            Command::Halt { done } => {
                self.stop_walking("halted")?;
                let _sent = done.send(Ok(()));
            }
            Command::Logout { done } => {
                self.stop_walking("logging out")?;
                self.writer.logout_request()?;
                self.logout = Some(done);
            }
        }
        Ok(())
    }

    /// Stop a walk in progress where we stand (`MSG_MOVE_STOP`), failing its waiter with `why`.
    fn stop_walking(&mut self, why: &str) -> anyhow::Result<()> {
        if self.walk.is_some() {
            let (pos, orientation) = self.pose();
            self.mover.moving = false;
            self.writer.send_movement(
                opcode::MSG_MOVE_STOP,
                self.mover.flags(),
                pos,
                orientation,
                0.0,
                0,
                None,
                None,
            )?;
            self.halt_walk(why);
        }
        Ok(())
    }

    fn start_walk(
        &mut self,
        points: Vec<Pos>,
        done: oneshot::Sender<Result<Pos, HumanError>>,
    ) -> anyhow::Result<()> {
        let (start, orientation) = self.pose();
        let mut route = Vec::with_capacity(points.len() + 1);
        route.push(start);
        for point in points {
            if route
                .last()
                .is_none_or(|last| path::distance_3d(*last, point) > 0.05)
            {
                route.push(point);
            }
        }
        if let Some(previous) = self.walk.take() {
            let _sent = previous.done.send(Err(HumanError::WalkInterrupted(
                "superseded by a newer walk".to_owned(),
            )));
        }
        let Some(&first_leg_end) = route.get(1) else {
            let _sent = done.send(Ok(start));
            return Ok(());
        };
        let face = path::facing(start, first_leg_end);
        if (face - orientation).abs() > 1e-3 {
            // Turning in place before setting off, as the client does when its facing changes.
            self.writer.send_movement(
                opcode::MSG_MOVE_SET_FACING,
                self.mover.flags(),
                start,
                face,
                0.0,
                0,
                None,
                None,
            )?;
        }
        self.mover.moving = true;
        self.writer.send_movement(
            opcode::MSG_MOVE_START_FORWARD,
            self.mover.flags(),
            start,
            face,
            0.0,
            0,
            None,
            None,
        )?;
        self.mirror.send_modify(|mirror| mirror.orientation = face);
        let now = Instant::now();
        let speed = self.mirror.borrow().run_speed;
        self.walk = Some(Walk {
            points: route,
            started: now,
            speed,
            segment: 0,
            last_heartbeat: now,
            done,
        });
        Ok(())
    }

    /// A new run speed mid-walk: the rest of the route continues from here at that speed.
    fn rebase_walk(&mut self, now: Instant, speed: f32) {
        let (pos, _) = self.pose();
        if let Some(walk) = self.walk.as_mut() {
            let rest = walk.points.get(walk.segment + 1..).unwrap_or_default();
            let mut points = Vec::with_capacity(rest.len() + 1);
            points.push(pos);
            points.extend_from_slice(rest);
            walk.points = points;
            walk.started = now;
            walk.segment = 0;
            walk.speed = speed;
        }
    }

    /// End the walk in progress with an interruption. The caller has sent the stop, or a server
    /// event (teleport, root, knockback, server spline) ended the walk, where the client drops
    /// its move flags without sending one.
    fn halt_walk(&mut self, why: &str) {
        self.mover.moving = false;
        if let Some(walk) = self.walk.take() {
            let _sent = walk
                .done
                .send(Err(HumanError::WalkInterrupted(why.to_owned())));
        }
    }

    fn on_tick(&mut self, now: Instant) -> anyhow::Result<()> {
        self.fire_timers(now)?;
        if now >= self.ping.next_at {
            self.ping.sequence = self.ping.sequence.wrapping_add(1);
            self.writer
                .ping(self.ping.sequence, self.ping.last_rtt_ms)?;
            self.ping.sent_at = Some(now);
            self.ping.next_at = now + PING_INTERVAL;
        }
        self.step_walk(now)
    }

    fn fire_timers(&mut self, now: Instant) -> anyhow::Result<()> {
        let (due, later): (Vec<Timer>, Vec<Timer>) = std::mem::take(&mut self.timers)
            .into_iter()
            .partition(|timer| timer.due() <= now);
        self.timers = later;
        for timer in due {
            let orientation = self.pose().1;
            match timer {
                Timer::SplineDone { spline_id, end, .. } => {
                    self.writer.move_spline_done(
                        self.mover.mode_bits,
                        end,
                        orientation,
                        spline_id,
                    )?;
                }
                Timer::FallLand {
                    end, fall_time_ms, ..
                } => {
                    self.writer.send_movement(
                        opcode::MSG_MOVE_FALL_LAND,
                        self.mover.mode_bits,
                        end,
                        orientation,
                        0.0,
                        fall_time_ms,
                        None,
                        None,
                    )?;
                    self.mirror.send_modify(|mirror| mirror.position = end);
                }
            }
        }
        Ok(())
    }

    fn step_walk(&mut self, now: Instant) -> anyhow::Result<()> {
        let Some(walk) = self.walk.as_mut() else {
            return Ok(());
        };
        let travelled = walk.speed * now.saturating_duration_since(walk.started).as_secs_f32();
        let at = path::along(&walk.points, travelled);
        self.mirror.send_modify(|mirror| {
            mirror.position = at.position;
            mirror.orientation = at.facing;
        });
        if at.arrived {
            self.mover.moving = false;
            self.writer.send_movement(
                opcode::MSG_MOVE_STOP,
                self.mover.flags(),
                at.position,
                at.facing,
                0.0,
                0,
                None,
                None,
            )?;
            if let Some(walk) = self.walk.take() {
                let _sent = walk.done.send(Ok(at.position));
            }
            return Ok(());
        }
        let flags = self.mover.flags();
        if at.segment != walk.segment {
            // A corner: the client reports the new facing as it turns, which also carries the
            // position, so it stands in for this period's heartbeat.
            walk.segment = at.segment;
            walk.last_heartbeat = now;
            self.writer.send_movement(
                opcode::MSG_MOVE_SET_FACING,
                flags,
                at.position,
                at.facing,
                0.0,
                0,
                None,
                None,
            )?;
        } else if now.saturating_duration_since(walk.last_heartbeat) >= HEARTBEAT {
            walk.last_heartbeat = now;
            self.writer.send_movement(
                opcode::MSG_MOVE_HEARTBEAT,
                flags,
                at.position,
                at.facing,
                0.0,
                0,
                None,
                None,
            )?;
        }
        Ok(())
    }
}
