//! The world-server TCP server: listener, the per-connection world handshake, and the post-handshake
//! packet loop that serves character selection.
//!
//! upstream: classic/src/game/Server/WorldSocket.cpp, classic/src/game/Entities/CharacterHandler.cpp
//!
//! The 1.12.1 world wire protocol is spoken via the `wow_world_messages` crate (the canonical,
//! version-aware implementation of these packets) and the header cipher via `wow_srp`. On connect the
//! server sends `SMSG_AUTH_CHALLENGE` and validates the client's `CMSG_AUTH_SESSION` against the
//! realmd-negotiated session key (keying the header cipher on success). It then reads encrypted
//! packets and serves the character-selection opcodes (enumerate / create / delete) plus keep-alive
//! pings. Opcodes for later milestones are logged and ignored, never half-handled. The server is a
//! headless daemon — it logs via `tracing` and reads no console input.
//!
//! # Finding a packet handler
//!
//! Every `CMSG_*` the 1.12.1 client sends arrives in this file. There are three dispatch points,
//! in the order a connection walks them:
//!
//! ```text
//! handle_connection -> authenticate -> serve_session
//!    character_select    the character screen: enumerate / create / delete / rename, PLAYER_LOGIN
//!    enter_world         the login handshake (see world_core::session)
//!    run_in_world        the in-world read loop: session-local opcodes + queries
//! ```
//!
//! To find or add one:
//!
//! ```text
//! rg -n 'CMSG_LOOT_MONEY' bin/vanilla-world/src/server.rs     # find the arm
//! ```
//!
//! An arm does as little as possible: validate, then send a command down the player's `MapHandle`.
//! The gameplay lives on the other side of that channel, in `world_core` — see that crate's docs for
//! which module owns which subsystem. Adding an opcode is therefore three edits: the match arm here,
//! a command on the map handle, and the handler in the matching `world/*_ops.rs`.

use std::future::Future;
use std::io::ErrorKind;
use std::sync::Arc;

use anyhow::{Context, Result};
use dbc::Dbc;
use sqlx::PgPool;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use wire::MovementInfo;
use wire::server::char_roster::ResponseCode;
use world_core::chat::ChatKind;
use world_core::config::ServerConfig;
use world_core::entities::Position;
use world_core::locales::{DbcLocales, Locale};
use world_core::login_queue::{Admission, PositionReceiver};
use world_core::world::{
    CharacterDeletion, MapHandle, MeetingStoneRequest, Outgoing, SessionSender, WorldHandle,
};
use wow_srp::SESSION_KEY_LENGTH;
use wow_srp::normalized_string::NormalizedString;
use wow_srp::vanilla_header::{DecrypterHalf, EncrypterHalf, HeaderCrypto, ProofSeed};

use crate::addons;
use character::{self, CreateOutcome, NewCharacter};
/// Maximum character-name length (`MAX_PLAYER_NAME`).
const MAX_PLAYER_NAME: usize = 12;
use wire::opcodes::SMSG_GOSSIP_COMPLETE;
use wire::opcodes::SMSG_ITEM_QUERY_SINGLE_RESPONSE as SMSG_ITEM_QUERY_SINGLE_RESPONSE_OPCODE;

/// Client builds this world server accepts.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `EXPECTED_MANGOSD_CLIENT_BUILD`
///
/// The reference accepts the three retail 1.12 builds; 5875 is 1.12.1, the canonical client.
const ACCEPTED_BUILDS: [u32; 3] = [5875, 6005, 6141];

/// Binds `bind` and serves connections until a shutdown signal (Ctrl-C) arrives.
///
/// # Errors
/// Returns an error if the address cannot be bound or accepting fails fatally.
pub async fn run(
    bind: &str,
    pool: PgPool,
    dbc: Arc<Dbc>,
    world: WorldHandle,
    config: Arc<ServerConfig>,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    serve_until(listener, pool, dbc, world, config, shutdown).await
}

/// Serves connections on an already-bound listener, indefinitely (until the task is dropped).
///
/// Splitting this from [`run`] lets tests bind an ephemeral port and learn it before serving; they
/// abort the task rather than signalling shutdown.
///
/// # Errors
/// Returns an error if accepting a connection fails fatally.
pub async fn serve(
    listener: TcpListener,
    pool: PgPool,
    dbc: Arc<Dbc>,
    world: WorldHandle,
    config: Arc<ServerConfig>,
) -> Result<()> {
    serve_until(listener, pool, dbc, world, config, std::future::pending()).await
}

/// Serves connections on an already-bound listener until `shutdown` resolves.
///
/// # Errors
/// Returns an error if accepting a connection fails fatally.
pub async fn serve_until(
    listener: TcpListener,
    pool: PgPool,
    dbc: Arc<Dbc>,
    world: WorldHandle,
    config: Arc<ServerConfig>,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    // Pin the server's ms clock epoch here rather than at the first movement relay, so the
    // `stime` observers read starts near zero at boot like the reference's.
    // upstream: classic/src/shared/Util/Timer.h `GetApplicationStartTime`
    wire::start_application_clock();

    // Which locales the extracted DBC data actually speaks, resolved against `DBC.Locale`, once,
    // before the first connection — every session's `GetSessionDbcLocale()` is filtered through it.
    // Upstream runs this at startup too (`World::SetInitialWorldSettings` → `DetectDBCLang`) and
    // calls `exit(1)` when nothing can be determined; failing the bind here is the same refusal to
    // serve nameless maps.
    // upstream: classic/src/game/World/World.cpp `World::DetectDBCLang` (:1462)
    let dbc_locales = DbcLocales::detect(&dbc, config.server.dbc_locale)
        .context("detecting the DBC locale (is <data_dir>/dbc populated?)")?;
    tracing::info!(
        default = %dbc_locales.default_locale(),
        available = %dbc_locales.available_names(),
        "using this DBC locale as the default; these are all the DBC locales the data carries"
    );
    let local = listener
        .local_addr()
        .map_or_else(|_| "?".to_owned(), |addr| addr.to_string());
    tracing::info!(address = %local, "world server listening");

    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted.context("accepting a connection")?;
                // Disable Nagle: the world protocol is latency-sensitive small packets.
                if let Err(err) = stream.set_nodelay(true) {
                    tracing::warn!(%peer, ?err, "could not set TCP_NODELAY");
                }
                let pool = pool.clone();
                let dbc = dbc.clone();
                let world = world.clone();
                let config = config.clone();
                tokio::spawn(async move {
                    // debug, not info: port scanners open a TCP connection and vanish before sending
                    // CMSG_AUTH_SESSION, so this fires once per scrape. A real client that authenticates
                    // is logged at login. upstream: not operator-actionable pre-auth noise.
                    tracing::debug!(%peer, "world client connected; starting handshake");
                    if let Err(err) = handle_connection(stream, &pool, dbc, world, &config, dbc_locales).await {
                        tracing::warn!(%peer, ?err, "connection ended with error");
                    }
                });
            }
            () = &mut shutdown => {
                tracing::info!("world server shutting down");
                return Ok(());
            }
        }
    }
}

/// An authenticated world session: the owning account and its keyed header cipher.
struct Session {
    account_id: u32,
    /// GM tier from `realm.account.security_level` (read-only in-game).
    security_level: u8,
    /// The account's chat-mute expiry as a unix epoch (`None` = not muted). A live `.mute` updates
    /// the in-world session's copy via [`Outgoing::SetMute`]. upstream: `WorldSession::m_muteTime`.
    mute_until: Option<i64>,
    /// The game client build from `CMSG_AUTH_SESSION` (e.g. `5875` for 1.12.1), carried onto the
    /// player at login so map-side data (a `/bug` report) can record the client it came from.
    build: u32,
    /// This session's client locale, from `realm.account.locale`. Carried onto the player at login
    /// so that every DB string built for this session — the gossip option rows, the gossip page
    /// text — is selected in the language the client is running.
    ///
    /// upstream: `WorldSession::m_sessionDbLocaleIndex` / `WorldSession::GetSessionDbLocaleIndex`,
    /// seeded in the `WorldSession` constructor from the account's locale.
    locale: Locale,
    /// This session's **DBC** locale — the slot every `*.dbc` string it is shown is read from.
    ///
    /// Not the same value as [`Self::locale`], and not derivable from the account alone: it is
    /// `GetAvailableDbcLocale(account locale)`, i.e. the account's locale when the extracted DBC
    /// data carries it and the realm's detected default when it does not. Resolved once here, so no
    /// read site has to re-check the availability mask.
    ///
    /// upstream: `WorldSession::m_sessionDbcLocale` / `WorldSession::GetSessionDbcLocale`, seeded in
    /// the `WorldSession` constructor as `m_sessionDbcLocale(sWorld.GetAvailableDbcLocale(locale))`
    /// (classic/src/game/Server/WorldSession.cpp:106).
    dbc_locale: Locale,
    crypto: HeaderCrypto,
}

/// How the character-select phase ended.
enum SessionFlow {
    /// The client requested to log into a character (its guid).
    Login(u64),
    /// The connection closed.
    Disconnected,
}

/// How the in-world phase ended.
enum InWorldExit {
    /// The client logged out — return to character select on the same connection.
    LoggedOut,
    /// The connection closed.
    Disconnected,
}

/// Runs the handshake on a freshly accepted connection, then serves it if authentication succeeds.
async fn handle_connection(
    mut stream: TcpStream,
    pool: &PgPool,
    dbc: Arc<Dbc>,
    world: WorldHandle,
    config: &ServerConfig,
    dbc_locales: DbcLocales,
) -> Result<()> {
    // Each connection gets its own challenge seed (mixed into the auth proof, defeating replay).
    let proof_seed = ProofSeed::new();
    let (challenge_opcode, challenge_body) =
        wire::server::session::auth_challenge(proof_seed.seed());
    write_raw_unencrypted(&mut stream, challenge_opcode, &challenge_body)
        .await
        .context("sending auth challenge")?;

    // The client's first packet is CMSG_AUTH_SESSION, sent before the cipher is keyed (plaintext).
    // Anything else (a stray opcode or a dropped connection) ends the handshake.
    let session = match wire::auth_session::read_auth_session(&mut stream).await {
        Ok(session) => session,
        Err(err) => {
            // debug, not warn: an early-EOF drop before the first packet is a scanner, not a fault.
            tracing::debug!(?err, "expected CMSG_AUTH_SESSION; dropping connection");
            return Ok(());
        }
    };

    if let Some(session) = authenticate(
        &mut stream,
        pool,
        proof_seed,
        &session,
        dbc_locales,
        // upstream: `sWorld.GetPlayerSecurityLimit()`, read by `WorldSocket::HandleAuthSession`.
        &world_core::login_queue::LoginQueue::new(config.server.player_limit),
    )
    .await?
    {
        serve_session(&mut stream, pool, &dbc, world, config, session).await?;
    }
    Ok(())
}

/// Holds an account's slot against the concurrent-player cap for as long as its connection lives,
/// and frees it on every exit path — a clean logout, a socket error, or a panic unwinding the
/// connection task. Without the `Drop` the cap would ratchet: a dropped connection would keep its
/// slot and the queue would never drain.
///
/// upstream: the `RemoveQueuedSession(pSession)` + `m_sessions.erase(itr)` pair that
/// `World::UpdateSessions` runs the moment a session's `Update` reports it dead.
struct SessionSlotGuard {
    world: WorldHandle,
    account_id: u32,
}

impl Drop for SessionSlotGuard {
    fn drop(&mut self) {
        self.world.remove_session(self.account_id);
    }
}

/// Sends the session's `SMSG_AUTH_RESPONSE` and, when the realm is full, keeps the connection alive
/// on the client's queue screen until a slot opens. Returns `false` when the connection ended while
/// waiting, in which case the caller must not proceed to character select.
///
/// upstream: the `WORLD_SESSION_STATE_CREATED` arm of `WorldSession::Update`, which sends
/// `SendAuthQueued()` or `SendAuthOk()` depending on `m_inQueue`.
#[expect(
    clippy::too_many_arguments,
    reason = "the queue phase needs both cipher halves, the account identity, the ping guard, the config, and the admission"
)]
async fn admit_session(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    decrypter: &mut DecrypterHalf,
    account_id: u32,
    security_level: u8,
    ping_filter: &mut PingFilter,
    config: &ServerConfig,
    admission: Admission,
    positions: PositionReceiver,
) -> Result<bool> {
    let Admission::Queued { position } = admission else {
        let (opcode, body) = wire::server::session::auth_ok();
        write_raw_server(stream, encrypter, opcode, &body)
            .await
            .context("sending auth response")?;
        return Ok(true);
    };
    tracing::info!(account_id, position, "realm is full; session queued");
    // The FIRST queued response carries the billing block as well as the position; every later one
    // is the short form. upstream: `SendAuthQueued` vs `SendAuthWaitQue`.
    let (opcode, body) = wire::server::session::auth_queued(position);
    write_raw_server(stream, encrypter, opcode, &body)
        .await
        .context("sending queued auth response")?;
    wait_in_login_queue(
        stream,
        encrypter,
        decrypter,
        account_id,
        security_level,
        ping_filter,
        config,
        positions,
    )
    .await
}

/// Holds a queued connection on the client's queue screen: it answers keep-alive pings and forwards
/// each new place in line, returning `true` once the world admits the session and `false` if the
/// connection dropped first.
///
/// **The frame read is never inside the `select!`.** `read_exact` is not cancellation-safe: a read
/// dropped between the header and the body swallows those bytes, and since the header cipher is a
/// stream, every later frame on that connection then misparses. So the `select!` waits on
/// `readable()` — which *is* cancellation-safe and consumes nothing — and only once a `peek` (also
/// non-consuming) confirms real bytes are there does it read one whole frame to completion,
/// uninterrupted. An admission that lands mid-frame therefore waits out that frame instead of
/// truncating it, and the character-select phase inherits a stream that is exactly on a boundary.
///
/// `peek` doubles as the disconnect probe: a peer that closed reports readable with zero bytes,
/// which is how a client that gives up on the queue frees its slot rather than holding it forever.
///
/// upstream: `WorldSession::SendAuthWaitQue`, driven by the renumbering loop of
/// `World::RemoveQueuedSession`; pings keep flowing because upstream answers them on the socket
/// thread (`WorldSocket::HandlePing`) regardless of the session's state.
#[expect(
    clippy::too_many_arguments,
    reason = "same context as `admit_session`, which is its only caller"
)]
async fn wait_in_login_queue(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    decrypter: &mut DecrypterHalf,
    account_id: u32,
    security_level: u8,
    ping_filter: &mut PingFilter,
    config: &ServerConfig,
    mut positions: PositionReceiver,
) -> Result<bool> {
    loop {
        tokio::select! {
            biased;
            position = positions.recv() => {
                match position {
                    // upstream: `SendAuthWaitQue(0)` — the bare `AUTH_OK` that admits the session.
                    Some(0) => {
                        let (opcode, body) = wire::server::session::auth_ok_short();
                        write_raw_server(&mut *stream, encrypter, opcode, &body)
                            .await
                        .context("admitting a queued session")?;
                        tracing::info!(account_id, "session admitted from the login queue");
                        return Ok(true);
                    }
                    Some(position) => {
                        let (opcode, body) = wire::server::session::auth_wait_queue(position);
                        write_raw_server(&mut *stream, encrypter, opcode, &body)
                            .await
                        .context("updating a queued session's position")?;
                    }
                    // The world registry is gone (shutdown): there is nothing left to be admitted to.
                    None => return Ok(false),
                }
            }
            readable = stream.readable() => {
                if let Err(err) = readable {
                    if is_disconnect(&err) {
                        return Ok(false);
                    }
                    return Err(anyhow::anyhow!("waiting on a queued session's socket: {err}"));
                }
                // Non-consuming: distinguishes a closed peer (0 bytes) from a spurious readiness
                // notification (`WouldBlock`) without touching the frame stream.
                let mut probe = [0_u8; 1];
                match stream.peek(&mut probe).await {
                    Ok(0) => return Ok(false),
                    Ok(_) => {}
                    Err(err) if err.kind() == ErrorKind::WouldBlock => continue,
                    Err(err) if is_disconnect(&err) => return Ok(false),
                    Err(err) => {
                        return Err(anyhow::anyhow!("probing a queued session's socket: {err}"));
                    }
                }
                if !handle_queued_packet(
                    stream,
                    encrypter,
                    decrypter,
                    account_id,
                    security_level,
                    ping_filter,
                    config,
                )
                .await?
                {
                    return Ok(false);
                }
            }
        }
    }
}

/// Reads and answers exactly one packet from a session waiting in the login queue, returning `false`
/// when the connection should end. Called only with bytes already pending, and never from inside a
/// `select!`, so the frame is always read to completion.
///
/// A client on the queue screen sends nothing but keep-alive pings; anything else is observed and
/// dropped rather than half-handled, exactly as the character-select phase does.
///
/// upstream: `WorldSocket::HandlePing`, which answers pings on the socket thread whatever state the
/// session is in.
async fn handle_queued_packet(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    decrypter: &mut DecrypterHalf,
    account_id: u32,
    security_level: u8,
    ping_filter: &mut PingFilter,
    config: &ServerConfig,
) -> Result<bool> {
    let packet = match wire::read_client_message(&mut *stream, decrypter).await {
        Ok(packet) => packet,
        Err(wire::ReadError::Io(err)) if is_disconnect(&err) => return Ok(false),
        Err(wire::ReadError::Io(err)) => {
            return Err(anyhow::anyhow!("reading queued-session packet: {err}"));
        }
        // The reader consumed the whole frame before parsing, so the stream stays aligned.
        Err(err) => {
            // upstream: `Network.KickOnBadPacket` — off, the malformed packet is logged and skipped
            // (which is what the real client needs when it sends an opcode this server does not
            // model); on, anything that fails to parse ends the connection.
            // upstream: classic/src/game/Server/WorldSession.cpp:336
            if config.network.kick_on_bad_packet {
                tracing::warn!(%err, "kicking a queued session for a bad packet");
                return Ok(false);
            }
            tracing::debug!(%err, "skipping unparsable packet from a queued session");
            return Ok(true);
        }
    };
    if let wire::ClientPacket::Ping {
        sequence_id,
        latency,
    } = packet
    {
        if security_level == 0
            && ping_filter.record(
                std::time::Instant::now(),
                latency,
                config.server.max_overspeed_pings,
            )
        {
            tracing::warn!(account_id, "kicking queued session for over-speed pings");
            return Ok(false);
        }
        let (opcode, body) = wire::server::session::pong(sequence_id);
        write_raw_server(stream, encrypter, opcode, &body)
            .await
            .context("sending pong to a queued session")?;
    } else {
        tracing::debug!(?packet, "opcode from a queued session");
    }
    Ok(true)
}

/// Validates the client's auth proof, replies with `SMSG_AUTH_RESPONSE`, and on success returns the
/// authenticated session (cipher keyed); on failure it sends the error code and returns `None`.
async fn authenticate(
    stream: &mut TcpStream,
    pool: &PgPool,
    proof_seed: ProofSeed,
    session: &wire::auth_session::AuthSession,
    dbc_locales: DbcLocales,
    realm_limit: &world_core::login_queue::LoginQueue,
) -> Result<Option<Session>> {
    if !ACCEPTED_BUILDS.contains(&session.build) {
        tracing::warn!(build = session.build, account = %session.username, "rejected client build");
        reply_auth_error(stream, wire::server::session::AUTH_VERSION_MISMATCH).await?;
        return Ok(None);
    }

    let Some(account) = load_account(pool, &session.username).await? else {
        tracing::warn!(account = %session.username, "unknown account");
        reply_auth_error(stream, wire::server::session::AUTH_UNKNOWN_ACCOUNT).await?;
        return Ok(None);
    };

    // Re-check the account and IP bans (the same check realmd ran at logon): a ban issued after the
    // logon wrote the session key must not be admitted on that key. Both refusals below go out
    // before the proof check, in clear, exactly as upstream sends them.
    // upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:417-433)
    let peer_ip = stream.peer_addr().ok().map(|addr| addr.ip().to_string());
    if is_banned(pool, account.id, peer_ip).await? {
        tracing::warn!(account = %session.username, "banned account refused at world auth");
        reply_auth_error(stream, wire::server::session::AUTH_BANNED).await?;
        return Ok(None);
    }

    // A realm locked to a minimum security level (a negative `PlayerLimit`) refuses everyone below
    // it. realmd also hides such a realm from them, but a stored session key outlives that check.
    // upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:435-447)
    if realm_limit.refuses_security(account.security_level) {
        tracing::info!(
            account = %session.username,
            security = account.security_level,
            security_limit = realm_limit.player_security_limit(),
            "account below the realm's security limit refused at world auth"
        );
        reply_auth_error(stream, wire::server::session::AUTH_UNAVAILABLE).await?;
        return Ok(None);
    }

    // An account that never completed realmd logon has no session key to validate against.
    let Some(session_key) = account.session_key else {
        tracing::warn!(account = %session.username, "account has no session key");
        reply_auth_error(stream, wire::server::session::AUTH_FAILED).await?;
        return Ok(None);
    };
    let Ok(session_key) = <[u8; SESSION_KEY_LENGTH as usize]>::try_from(session_key.as_slice())
    else {
        tracing::warn!(account = %session.username, "stored session key has the wrong length");
        reply_auth_error(stream, wire::server::session::AUTH_FAILED).await?;
        return Ok(None);
    };
    let Ok(username) = NormalizedString::new(session.username.clone()) else {
        tracing::warn!(account = %session.username, "account name is not valid for SRP6");
        reply_auth_error(stream, wire::server::session::AUTH_FAILED).await?;
        return Ok(None);
    };

    // `into_server_header_crypto` re-derives the world-auth proof from the session key and seeds,
    // compares it to the client's, and on a match yields the keyed header cipher.
    let Ok(mut crypto) = proof_seed.into_server_header_crypto(
        &username,
        session_key,
        session.client_proof,
        session.client_seed,
    ) else {
        tracing::warn!(account = %session.username, "auth-session proof mismatch");
        reply_auth_error(stream, wire::server::session::AUTH_FAILED).await?;
        return Ok(None);
    };

    // From here on every packet's header is encrypted. The `SMSG_AUTH_RESPONSE` itself is NOT sent
    // here: it depends on whether the concurrent-player cap admits this session or parks it in the
    // login queue, which only the world registry knows — so it is sent by [`admit_session`], from
    // which point on this connection also holds a slot against the cap. upstream splits it the same
    // way: `WorldSocket::HandleAuthSession` ends at `sWorld.AddSession`, and the response goes out on
    // the next world tick from `WorldSession::Update`'s `WORLD_SESSION_STATE_CREATED` arm.
    //
    // The addon reply still precedes it, exactly as upstream sends it from `HandleAuthSession`
    // before `AddSession`.

    // The client's addon list (CMSG_AUTH_SESSION) is answered with SMSG_ADDON_INFO: each addon is
    // acknowledged as loaded, with the public key for any non-stock addon. upstream:
    // WorldSocket::HandleAuthSession → AddonHandler::BuildAddonPacket.
    if let Some((opcode, body)) = addons::build_addon_info(&session.addon_info) {
        write_raw_server(stream, crypto.encrypter(), opcode, &body)
            .await
            .context("sending addon info")?;
    }

    tracing::info!(
        account = %session.username,
        build = session.build,
        locale = %account.locale,
        "world session authenticated"
    );
    Ok(Some(Session {
        account_id: account.id,
        security_level: account.security_level,
        mute_until: account.mute_until,
        build: session.build,
        locale: account.locale,
        // upstream: `m_sessionDbcLocale(sWorld.GetAvailableDbcLocale(locale))` — resolved here, in
        // the session's constructor, from the same account locale that feeds `m_sessionDbLocaleIndex`.
        dbc_locale: dbc_locales.available(account.locale),
        crypto,
    }))
}

/// Serves an authenticated connection: alternating character-select and in-world phases on the same
/// socket and cipher. The connection ends only on disconnect — **logging out returns to character
/// select** (as on retail), it does not drop the connection.
async fn serve_session(
    stream: &mut TcpStream,
    pool: &PgPool,
    dbc: &Dbc,
    world: WorldHandle,
    config: &ServerConfig,
    session: Session,
) -> Result<()> {
    let account_id = session.account_id;
    let security_level = session.security_level;
    let mute_until = session.mute_until;
    let build = session.build;
    let locale = session.locale;
    let dbc_locale = session.dbc_locale;
    // Split the cipher once; both phases share the halves (character select reads/writes sequentially,
    // the in-world phase reads and writes concurrently after also splitting the socket).
    let (mut encrypter, mut decrypter) = session.crypto.split();
    // The over-speed ping guard spans the whole connection (both phases alternate on one socket), so
    // its streak/last-ping clock outlives any single phase. upstream: WorldSocket holds it per socket.
    let mut ping_filter = PingFilter::new();
    // The account now occupies a slot against `PlayerLimit`; the guard frees it however this
    // connection ends. upstream: `World::AddSession_`.
    let _slot = SessionSlotGuard {
        world: world.clone(),
        account_id,
    };
    let (admission, positions) = world.add_session(account_id, security_level).await;
    if !admit_session(
        stream,
        &mut encrypter,
        &mut decrypter,
        account_id,
        security_level,
        &mut ping_filter,
        config,
        admission,
        positions,
    )
    .await?
    {
        return Ok(());
    }
    loop {
        match character_select(
            stream,
            &mut encrypter,
            &mut decrypter,
            account_id,
            security_level,
            &mut ping_filter,
            pool,
            dbc,
            &world,
            config,
        )
        .await?
        {
            SessionFlow::Disconnected => return Ok(()),
            SessionFlow::Login(guid) => {
                match enter_world(
                    stream,
                    &mut encrypter,
                    &mut decrypter,
                    account_id,
                    security_level,
                    mute_until,
                    build,
                    locale,
                    dbc_locale,
                    guid,
                    &mut ping_filter,
                    pool,
                    dbc,
                    &world,
                    config,
                )
                .await?
                {
                    InWorldExit::LoggedOut => {} // back to character select on the same connection
                    InWorldExit::Disconnected => return Ok(()),
                }
            }
        }
    }
}

/// The character-selection loop: enumerate / create / delete and keep-alive pings, until the client
/// requests login or the connection closes.
#[expect(
    clippy::too_many_arguments,
    reason = "the character-select phase needs the socket halves, account identity/security, and the shared pool/dbc/config"
)]
async fn character_select(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    decrypter: &mut DecrypterHalf,
    account_id: u32,
    security_level: u8,
    ping_filter: &mut PingFilter,
    pool: &PgPool,
    dbc: &Dbc,
    world: &WorldHandle,
    config: &ServerConfig,
) -> Result<SessionFlow> {
    loop {
        // The same reader the in-world loop uses. Character creation no longer needs the
        // dependency's parse error to be inspected: an out-of-range race, class or gender byte is
        // now a value the handler judges, not a frame that fails to decode.
        let packet = match wire::read_client_message(&mut *stream, decrypter).await {
            Ok(packet) => packet,
            Err(wire::ReadError::Io(err)) if is_disconnect(&err) => {
                return Ok(SessionFlow::Disconnected);
            }
            Err(wire::ReadError::Io(err)) => {
                return Err(anyhow::anyhow!("reading client packet: {err}"));
            }
            // The reader consumed the whole frame before parsing, so the stream stays aligned:
            // skip opcodes the message crate cannot decode instead of dropping the session.
            Err(err) => {
                if config.network.kick_on_bad_packet {
                    // upstream: `Network.KickOnBadPacket` (classic/src/game/Server/
                    // WorldSession.cpp:336) — on, a packet the server cannot decode ends the
                    // session instead of being skipped.
                    tracing::warn!(%err, "kicking a session for a bad packet");
                    return Ok(SessionFlow::Disconnected);
                }
                tracing::warn!(%err, "skipping unparsable client packet");
                continue;
            }
        };

        match packet {
            wire::ClientPacket::Ping {
                sequence_id,
                latency,
            } => {
                // Over-speed ping guard (GMs exempt): a non-GM flooding pings is dropped. upstream:
                // WorldSocket::HandlePing returning false (which closes the socket).
                // `record` takes the LATENCY the client reported, not the sequence id: the
                // reference reads `ping` then `latency` and stores the second
                // (`WorldSocket::HandlePing` -> `SetLatency`). gtker's field names — `sequence_id`
                // and `round_time_in_ms` — map to those two words in that order.
                if security_level == 0
                    && ping_filter.record(
                        std::time::Instant::now(),
                        latency,
                        config.server.max_overspeed_pings,
                    )
                {
                    tracing::warn!(account_id, "kicking session for over-speed pings");
                    return Ok(SessionFlow::Disconnected);
                }
                let (opcode, body) = wire::server::session::pong(sequence_id);
                write_raw_server(stream, encrypter, opcode, &body)
                    .await
                    .context("sending pong")?;
            }
            wire::ClientPacket::CharEnum => {
                handle_char_enum(stream, encrypter, account_id, pool).await?;
            }
            wire::ClientPacket::CharCreate(request) => {
                handle_char_create(
                    stream,
                    encrypter,
                    account_id,
                    security_level,
                    pool,
                    dbc,
                    world,
                    config,
                    &request,
                )
                .await?;
            }
            wire::ClientPacket::CharDelete { character } => {
                handle_char_delete(
                    stream, encrypter, account_id, pool, world, config, character,
                )
                .await?;
            }
            wire::ClientPacket::CharRename {
                character,
                new_name,
            } => {
                handle_char_rename(
                    stream,
                    encrypter,
                    account_id,
                    security_level,
                    pool,
                    world,
                    config,
                    character,
                    &new_name,
                )
                .await?;
            }
            wire::ClientPacket::PlayerLogin { character } => {
                return Ok(SessionFlow::Login(character));
            }
            // Opcodes for later milestones are observed but not acted on (no half-handling).
            other => tracing::warn!(packet = ?other, "unhandled opcode"),
        }
    }
}

/// Places a character that logged out INSIDE an instance copy: they resume where they stood while
/// their binding to it holds and they have been gone under 15 minutes; otherwise they are placed at
/// that instance's own entrance, still on the instance map — and, if the copy is gone, in a freshly
/// built one. Only the world registry knows which soft copies are still bound and which map tasks
/// are alive, so the answer comes from there. A no-op on a continent login.
///
/// Must run BEFORE the enter-world packet burst: `SMSG_LOGIN_VERIFY_WORLD` names the destination map
/// once, so a map change decided after it would never reach the client. Upstream is ordered the same
/// way — the relocate sits in `LoadFromDB`, ahead of `SendInitialPacketsBeforeAddToMap`.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::LoadFromDB`] (the instance-relocate arm)
async fn place_after_instance_relog(
    player: &mut world_core::entities::Player,
    world: &WorldHandle,
    low_guid: u32,
) {
    let relocation = world
        .relog_relocation(
            player.guid,
            player.position,
            player.instance_id,
            player.logout_time,
        )
        .await;
    if relocation.position != player.position || relocation.instance_id != player.instance_id {
        tracing::info!(
            low_guid,
            from_map = player.position.map,
            to_map = relocation.position.map,
            "relog inside an instance — relocating to the instance entrance"
        );
    }
    player.position = relocation.position;
    player.instance_id = relocation.instance_id;
}

/// Loads the character a `CMSG_PLAYER_LOGIN` names for `account_id`. A character the account cannot
/// load — not its own, not there at all, or a load error — is refused with
/// `CHAR_LOGIN_NO_CHARACTER`, and `None` tells the caller to kick the session.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin`
/// (`if (!pCurrChar->LoadFromDB(...)) { KickPlayer(); ... CHAR_LOGIN_NO_CHARACTER }`)
#[expect(
    clippy::too_many_arguments,
    reason = "the login load's inputs: the connection, the account and the realm's name rules"
)]
async fn load_for_login(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    pool: &PgPool,
    account_id: u32,
    security_level: u8,
    low_guid: u32,
    config: &ServerConfig,
    loot_store: &world_core::loot::LootStore,
) -> Result<Option<world_core::entities::Player>> {
    match world_core::entities::load(pool, account_id, low_guid, &config.rate.rest, loot_store)
        .await
    {
        // A stored name the realm's rules no longer accept — or a reserved one on a player
        // account — refuses the login and flags the character for a rename at the character
        // screen. upstream: `Player::LoadFromDB` — `if (CheckPlayerName(m_name) !=
        // CHAR_NAME_SUCCESS || (GetSecurity() == SEC_PLAYER && IsReservedName(m_name)))
        // { UPDATE characters SET at_login = at_login | AT_LOGIN_RENAME; return false; }`
        Ok(Some(player))
            if stored_name_needs_rename(&player.name, &config.server, security_level) =>
        {
            tracing::warn!(
                account = account_id,
                low_guid,
                name = %player.name,
                "login refused: the stored name fails the name check; flagged for rename"
            );
            if let Err(err) = world_core::entities::add_at_login_flag(
                pool,
                low_guid,
                world_core::entities::AT_LOGIN_RENAME,
            )
            .await
            {
                tracing::error!(low_guid, ?err, "flagging a character for rename");
            }
        }
        Ok(Some(player)) => return Ok(Some(player)),
        Ok(None) => tracing::warn!(
            account = account_id,
            low_guid,
            "login for a non-owned character"
        ),
        Err(err) => tracing::error!(
            account = account_id,
            low_guid,
            ?err,
            "loading character for login"
        ),
    }
    let (opcode, body) = wire::server::login_session::character_login_failed(
        wire::server::login_session::CHAR_LOGIN_NO_CHARACTER,
    );
    write_raw_server(stream, encrypter, opcode, &body).await?;
    Ok(None)
}

/// Drives the in-world phase: load the character, send the enter-world packet sequence, hand the player
/// to its map, then pump movement (client → map) and outgoing packets (map → client) until logout or
/// disconnect, at which point the player leaves the map (persisting its position).
#[expect(clippy::too_many_arguments)] // a cohesive per-connection context; not worth a struct yet
async fn enter_world(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    decrypter: &mut DecrypterHalf,
    account_id: u32,
    security_level: u8,
    mute_until: Option<i64>,
    build: u32,
    locale: Locale,
    dbc_locale: Locale,
    guid: u64,
    ping_filter: &mut PingFilter,
    pool: &PgPool,
    dbc: &Dbc,
    world: &WorldHandle,
    config: &ServerConfig,
) -> Result<InWorldExit> {
    // Player guids are the bare counter (the player high-guid type is zero in vanilla).
    let low_guid =
        u32::try_from(guid & u64::from(u32::MAX)).context("character guid out of range")?;
    // An always-online character playing as a server-side bot logs out (and its save lands) before
    // it is read, so its owner never loads the row from before it.
    #[cfg(feature = "playerbots")]
    world
        .hand_character_to_player(shared::ObjectGuid::from_raw(guid))
        .await;
    // The shared item-template cache, so the load builds owned items from memory.
    let loot_store = world.loot_store().await;
    let Some(mut player) = load_for_login(
        stream,
        encrypter,
        pool,
        account_id,
        security_level,
        low_guid,
        config,
        &loot_store,
    )
    .await?
    else {
        return Ok(InWorldExit::Disconnected);
    };

    // The session's GM tier rides on the loaded player (world-state commands gate on it).
    player.gm_level = security_level;
    // The `<GM>` chat badge: `GM.Chat == 1` turns it on for every GM login, `0` leaves it off, and
    // `2` ("last state") restores it from the character's saved extra flags — which this port does
    // not persist, so it resolves to off exactly as `GM.LoginState == 2` does for GM mode.
    // `GM.ChatLevel` is the minimum tier that may carry the badge at all.
    // upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`
    // (the `CONFIG_UINT32_GM_CHAT` switch) + `Player::isGMChat`.
    player.gm_chat = security_level > 0
        && u32::from(security_level) >= config.gm.chat_level
        && config.gm.chat == 1;
    // The client build rides too, so map-side data (a `/bug` report) records which client filed it.
    player.client_build = build;
    // …and the session's locale, so the map task can select DB strings in the client's language
    // without a round-trip back to the session. upstream: the map/gossip code reaches the same value
    // through `m_session->GetSessionDbLocaleIndex()`.
    player.locale = locale;
    // …and its DBC locale, which is NOT the same value: the account asks for a language, but only
    // the languages the extracted DBC data carries can actually be read out of a `*.dbc` string
    // column, so this one has already been through `GetAvailableDbcLocale`.
    // upstream: the map/readout code reaches this through `m_session->GetSessionDbcLocale()`.
    player.dbc_locale = dbc_locale;

    // Placed before the login packets: `SMSG_LOGIN_VERIFY_WORLD` (built by `before_add_packets`)
    // tells the client which world it is entering exactly once.
    place_after_instance_relog(&mut player, world, low_guid).await;

    // Restore the account-wide new-instance throttle so a relog cannot reset the per-hour cap; it
    // then rides this character through map transfers and is re-saved on leave. upstream:
    // Player::_LoadCreatedInstanceTimers.
    player.entered_instances = world_core::entities::load_entered_instances(
        pool,
        account_id,
        jiff::Timestamp::now().as_second(),
    )
    .await
    .unwrap_or_else(|err| {
        tracing::error!(account_id, ?err, "could not load instance throttle");
        std::collections::HashMap::new()
    });

    // Account-wide "seen tutorial" bits ride the login burst; the in-world loop updates them.
    let mut tutorials = world_core::entities::load_tutorials(pool, account_id)
        .await
        .unwrap_or_else(|err| {
            tracing::error!(account_id, ?err, "could not load tutorials");
            [0; 8]
        });
    // The per-block MD5 digests of the player's stored UI-config blocks, so the client only
    // re-uploads blocks whose server copy differs from its cache. upstream: SendAccountDataTimes.
    let account_data_times =
        crate::accountdata::account_data_times(pool, account_id, player.guid).await;
    // The skill-taught spells (Language spells, starter recipes) join the book before it is sent.
    // upstream: `Player::_LoadSpells` ("train spells by loaded skills")
    let spell_store = world.spell_store().await;
    world_core::entities::train_login_spells(dbc, &spell_store, pool, &mut player);
    let before_add =
        world_core::session::before_add_packets(&player, dbc, tutorials, &account_data_times);

    // Split the socket so the inbound read and outbound writes can run in one `select!`; the cipher
    // halves are already split (shared with character select).
    let (mut reader, mut writer) = stream.split();

    for packet in before_add {
        write_outgoing(&mut writer, &mut *encrypter, packet)
            .await
            .context("sending enter-world packet")?;
    }

    // Remember the spawn map/zone: normal movement only changes x/y/z/orientation.
    let player_guid = player.guid;
    let map_id = player.position.map;
    let zone_id = player.position.zone;

    let (session_tx, mut session_rx) =
        world_core::session_channel::session_channel(account_id, "client");
    let Some(mut map) = world.login(player, session_tx.clone()).await else {
        tracing::error!("world registry is gone");
        return Ok(InWorldExit::Disconnected);
    };

    let exit = run_in_world(
        &mut reader,
        &mut writer,
        encrypter,
        decrypter,
        &mut session_rx,
        &session_tx,
        &mut map,
        world,
        pool,
        dbc,
        player_guid,
        map_id,
        zone_id,
        account_id,
        security_level,
        mute_until,
        locale,
        dbc_locale,
        ping_filter,
        &mut tutorials,
        config,
    )
    .await;

    // However the loop ended, the player leaves the map (which persists its position) and drops
    // out of the whisper directory. The session waits for that save before it goes back to
    // character select: the client asks for the character list the moment its logout completes,
    // and a list read before the save landed showed the previous one (a blank zone, an old level).
    map.leave_and_wait(player_guid, std::time::Duration::from_secs(10))
        .await;
    world.logout(player_guid);
    exit
}

/// Per-session chat flood filter, mirroring the reference's `Player::m_speakTime`/`m_speakCount` and
/// `WorldSession::m_muteTime`. Sending more than `ChatFlood.MessageCount` messages inside the
/// `ChatFlood.MessageDelay` window mutes the session for `ChatFlood.MuteTime` seconds. GMs are exempt
/// (filtered by the caller). upstream: `Player::UpdateSpeakTime` / `Player::CanSpeak`.
struct FloodFilter {
    /// Deadline up to which the next message still counts toward the current burst.
    speak_time: std::time::Instant,
    /// Messages sent inside the current burst window.
    speak_count: u32,
    /// When the flood mute lifts, if the session is currently muted.
    mute_until: Option<std::time::Instant>,
}

impl FloodFilter {
    fn new(now: std::time::Instant) -> Self {
        Self {
            speak_time: now,
            speak_count: 0,
            mute_until: None,
        }
    }

    /// Whether the session may speak now. upstream: `Player::CanSpeak` (`m_muteTime <= now`).
    fn can_speak(&self, now: std::time::Instant) -> bool {
        self.mute_until.is_none_or(|until| until <= now)
    }

    /// Records a sent message, applying a flood mute when the burst reaches the configured count.
    /// upstream: `Player::UpdateSpeakTime`.
    fn record(&mut self, now: std::time::Instant, cfg: &world_core::config::Chat) {
        if self.speak_time > now {
            if cfg.flood_message_count == 0 {
                return; // counter disabled — leave speak_time as is, exactly as the oracle does
            }
            self.speak_count += 1;
            if self.speak_count >= cfg.flood_message_count {
                let new_mute = now + std::time::Duration::from_secs(u64::from(cfg.flood_mute_time));
                // Never shorten an existing (longer) mute, as the reference guards against.
                if self.mute_until.is_none_or(|until| until < new_mute) {
                    self.mute_until = Some(new_mute);
                }
                self.speak_count = 0;
            }
        } else {
            self.speak_count = 0;
        }
        self.speak_time = now + std::time::Duration::from_secs(u64::from(cfg.flood_message_delay));
    }
}

/// Minimum spacing between two `CMSG_PING`s before the second counts as "over-speed". The retail
/// client pings every 30 s; anything closer than this is faster than a real client ever sends.
/// upstream: the literal `27` in `WorldSocket::HandlePing`.
const MIN_PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(27);

/// Per-session ping guard, mirroring `WorldSocket`'s `m_lastPingTime`/`m_overSpeedPings` and the
/// `WorldSession` latency it records on each ping. A non-GM session that pings faster than
/// [`MIN_PING_INTERVAL`] more than `MaxOverspeedPings` times in a row is kicked (a cheat tool spamming
/// pings); a single slow (≥ 27 s) ping resets the streak. upstream: `WorldSocket::HandlePing`.
struct PingFilter {
    /// When the previous ping arrived; `None` until the first ping (which never counts as over-speed).
    last_ping: Option<std::time::Instant>,
    /// Consecutive over-speed pings since the last slow one. upstream: `m_overSpeedPings`.
    over_speed_pings: u32,
    /// The most recently reported client round-trip latency (ms). upstream: `WorldSession::m_latency`,
    /// set by `SetLatency`. No runtime consumer reads it yet — the GM `.account` latency readout isn't
    /// ported — so it is a faithful mirror awaiting that reader (the tests assert it is recorded).
    latency: u32,
}

impl PingFilter {
    fn new() -> Self {
        Self {
            last_ping: None,
            over_speed_pings: 0,
            latency: 0,
        }
    }

    /// Records a ping at `now` reporting `latency` ms, returning `true` if a non-GM session should be
    /// kicked for over-speeding. `max_overspeed_pings == 0` disables the check (the kick is never
    /// requested); GM exemption is the caller's responsibility, matching the `SEC_PLAYER` guard upstream.
    /// upstream: `WorldSocket::HandlePing`.
    fn record(&mut self, now: std::time::Instant, latency: u32, max_overspeed_pings: u32) -> bool {
        let mut kick = false;
        match self.last_ping {
            // The first ping only seeds the clock (upstream's `time_point::min()` branch).
            None => {}
            Some(previous) => {
                if now.duration_since(previous) < MIN_PING_INTERVAL {
                    self.over_speed_pings += 1;
                    kick = max_overspeed_pings != 0 && self.over_speed_pings > max_overspeed_pings;
                } else {
                    self.over_speed_pings = 0;
                }
            }
        }
        self.last_ping = Some(now);
        self.latency = latency;
        kick
    }
}
/// One `CMSG_MESSAGECHAT`, dispatched on the `CHAT_MSG_*` word the client sent.
///
/// The `match` below is the reference's own switch, on the same values. It used to be a match on
/// the dependency's `CMSG_MESSAGECHAT_ChatType`, whose `other =>` arm swallowed every type the
/// enum did not model.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode`
/// (:170-700).
fn handle_chat(
    chat: &wire::server::chat::ChatRequest,
    map: &MapHandle,
    world: &WorldHandle,
    player_guid: shared::ObjectGuid,
    security_level: u8,
) {
    use wire::server::chat as chat_wire;

    let language = chat.language;
    // World-wide dot-commands route here where the world handle lives (it owns every map's task);
    // every other dot-command is the map task's own state. Upstream runs `ParseCommands` in every
    // case that names it — say/yell/emote, whisper, party, guild, officer, raid and raid-leader —
    // so a `.mute` typed in the whisper box mutes just as it does in /say.
    if chat_type_runs_commands(chat.chat_type)
        && let Some(cmd) = world_routed_command(&chat.message, security_level)
    {
        run_world_command(cmd, world, player_guid);
        return;
    }
    match chat.chat_type {
        // Say/yell/emote share the dot-command gate, matching the combined
        // CHAT_MSG_SAY/EMOTE/YELL case in HandleMessagechatOpcode.
        chat_wire::CHAT_MSG_SAY | chat_wire::CHAT_MSG_YELL | chat_wire::CHAT_MSG_EMOTE => {
            let kind = match chat.chat_type {
                chat_wire::CHAT_MSG_YELL => ChatKind::Yell,
                chat_wire::CHAT_MSG_EMOTE => ChatKind::Emote,
                _ => ChatKind::Say,
            };
            map.chat(player_guid, kind, language, chat.message.clone());
        }
        chat_wire::CHAT_MSG_WHISPER => {
            // The custom BugReport addon whispers its typed reports to a reserved sentinel
            // name (see `world_core::bug_report`). Consume those here — before the whisper is
            // routed — so no "no such player" reply or self-echo reaches the reporter.
            if let Some(report) = world_core::bug_report::parse(&chat.to, &chat.message) {
                map.bug_report_addon(player_guid, report.typecode, report.content);
                return;
            }
            // Routed through the sender's map so the on-whisper plugin event fires (and can
            // suppress) before the world registry resolves the receiver and delivers. The
            // language rides along because an addon frame arrives as a whisper too — 1.12's
            // client-side `SendAddonMessage` has no WHISPER channel, so an addon addressing
            // the server whispers a sentinel name on the addon language — and only the map
            // can offer it to the plugins.
            map.whisper(player_guid, chat.to.clone(), chat.message.clone(), language);
        }
        chat_wire::CHAT_MSG_CHANNEL => {
            // Routed through the sender's map so the on-channel-chat plugin event fires (and
            // can suppress) before the world registry says it on the channel.
            map.channel_chat(
                player_guid,
                chat.channel.clone(),
                language,
                chat.message.clone(),
            );
        }
        // The map flips the player flag (the <AFK>/<DND> name tag, combat-gated);
        // the world registry mirrors the auto-reply line for whisperers.
        // upstream: HandleMessagechatOpcode (CHAT_MSG_AFK / CHAT_MSG_DND).
        chat_wire::CHAT_MSG_AFK => {
            map.set_away(player_guid, false, chat.message.clone());
            world.set_away(player_guid, false, chat.message.clone());
        }
        chat_wire::CHAT_MSG_DND => {
            map.set_away(player_guid, true, chat.message.clone());
            world.set_away(player_guid, true, chat.message.clone());
        }
        // Party/raid chat: routed through the sender's map so the on-group-chat plugin event
        // fires (and can suppress) before the world registry fans it to the group.
        chat_wire::CHAT_MSG_PARTY => {
            map.group_chat(
                player_guid,
                world_core::world::GroupChatKind::Party,
                language,
                chat.message.clone(),
            );
        }
        // A raid warning is its own case: it renders as the centre-screen banner and is
        // leader/assistant-only (and, in a plain party, gated by `Chat.RestrictedRaidWarnings`).
        // upstream: `HandleMessagechatOpcode`'s separate `CHAT_MSG_RAID_WARNING` case (:512)
        chat_wire::CHAT_MSG_RAID | chat_wire::CHAT_MSG_RAID_LEADER => {
            map.group_chat(
                player_guid,
                if chat.chat_type == chat_wire::CHAT_MSG_RAID_LEADER {
                    world_core::world::GroupChatKind::RaidLeader
                } else {
                    world_core::world::GroupChatKind::Raid
                },
                language,
                chat.message.clone(),
            );
        }
        chat_wire::CHAT_MSG_RAID_WARNING => {
            map.group_chat(
                player_guid,
                world_core::world::GroupChatKind::RaidWarning,
                language,
                chat.message.clone(),
            );
        }
        chat_wire::CHAT_MSG_BATTLEGROUND | chat_wire::CHAT_MSG_BATTLEGROUND_LEADER => {
            map.group_chat(
                player_guid,
                if chat.chat_type == chat_wire::CHAT_MSG_BATTLEGROUND_LEADER {
                    world_core::world::GroupChatKind::BattlegroundLeader
                } else {
                    world_core::world::GroupChatKind::Battleground
                },
                language,
                chat.message.clone(),
            );
        }
        // Guild and officer chat: routed through the sender's map for the on-guild-chat
        // plugin event before the world's guild registry fans it.
        chat_wire::CHAT_MSG_GUILD => {
            map.guild_chat(player_guid, false, language, chat.message.clone());
        }
        chat_wire::CHAT_MSG_OFFICER => {
            map.guild_chat(player_guid, true, language, chat.message.clone());
        }
        // A type at or above `MAX_CHAT_MSG_TYPE` is what upstream logs as
        // "CHAT: Wrong message type received" and drops; anything below it that this port does not
        // route is the same non-answer, logged the same way.
        // upstream: classic/src/game/Chat/ChatHandler.cpp (:92-96).
        other => tracing::warn!(chat_type = other, "unhandled chat type"),
    }
}

/// Whether a `CMSG_MESSAGECHAT` type runs `ChatHandler::ParseCommands` on its text before
/// delivering it: say/emote/yell, whisper, party, guild, officer, raid and raid-leader. Raid
/// warnings, battleground chat, channels and the AFK/DND toggles never parse a command.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode` (the
/// `if (ChatHandler(this).ParseCommands(msg.c_str())) break;` in each of those cases)
const fn chat_type_runs_commands(chat_type: u32) -> bool {
    use wire::server::chat as chat_wire;
    matches!(
        chat_type,
        chat_wire::CHAT_MSG_SAY
            | chat_wire::CHAT_MSG_EMOTE
            | chat_wire::CHAT_MSG_YELL
            | chat_wire::CHAT_MSG_WHISPER
            | chat_wire::CHAT_MSG_PARTY
            | chat_wire::CHAT_MSG_GUILD
            | chat_wire::CHAT_MSG_OFFICER
            | chat_wire::CHAT_MSG_RAID
            | chat_wire::CHAT_MSG_RAID_LEADER
    )
}

/// The world-routed dot-command a chat line carries, if any: one the world registry runs because
/// it spans every map (`.announce`, `.kick`, `.mute`, …), and that the speaker's tier may use.
///
/// ONE tier check, taken from the per-leaf table rather than a literal per arm: `#F5` built that
/// table so every command's tier lives in exactly one place. An under-tier command is `None` and
/// falls through to the map, where the map-side gate answers `LANG_NO_CMD` — upstream's
/// `ChatHandler::FindCommand` skips a row the caller may not use and then reports the command as
/// unknown, rather than announcing its existence.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ParseCommands` / `FindCommand`
fn world_routed_command(
    message: &str,
    security_level: u8,
) -> Option<world_core::commands::GmCommand> {
    use world_core::commands::GmCommand;
    if security_level == 0 {
        return None;
    }
    let cmd = world_core::commands::parse(message.strip_prefix('.')?).ok()?;
    if security_level < cmd.required_level() {
        return None;
    }
    matches!(
        cmd,
        GmCommand::Announce { .. }
            | GmCommand::Scourge { .. }
            | GmCommand::Notify { .. }
            | GmCommand::Kick { .. }
            | GmCommand::Mute { .. }
            | GmCommand::Unmute { .. }
            | GmCommand::EventStart { .. }
            | GmCommand::EventStop { .. }
            | GmCommand::SaveAll
            | GmCommand::GmIngame
            | GmCommand::GmList
    )
    .then_some(cmd)
}

/// Runs a [`world_routed_command`] on the world registry.
fn run_world_command(
    cmd: world_core::commands::GmCommand,
    world: &WorldHandle,
    player_guid: shared::ObjectGuid,
) {
    use world_core::commands::GmCommand;
    match cmd {
        GmCommand::Announce { text } => world.announce(text),
        GmCommand::Scourge { on } => world.set_scourge_invasion(on),
        GmCommand::Notify { text } => world.notify(text),
        GmCommand::Kick { name } => {
            let world = world.clone();
            tokio::spawn(async move {
                world.kick_by_name(name).await;
            });
        }
        GmCommand::Mute { name, minutes } => {
            let until = jiff::Timestamp::now().as_second() + i64::from(minutes) * 60;
            world.mute_account(name, Some(until));
        }
        GmCommand::Unmute { name } => world.mute_account(name, None),
        GmCommand::EventStart { id } => world.set_event_active(id, true),
        GmCommand::EventStop { id } => world.set_event_active(id, false),
        // upstream: HandleSaveAllCommand — `ObjectAccessor::SaveAllPlayers` spans every map, so
        // the world registry owns it.
        GmCommand::SaveAll => world.save_all_players(player_guid),
        GmCommand::GmIngame => world.gm_ingame_list(player_guid),
        GmCommand::GmList => world.gm_account_list(player_guid),
        other => tracing::warn!(?other, "not a world-routed command"),
    }
}

/// Whether `message` is a chat line subject to the mute check and flood control: every
/// `CMSG_MESSAGECHAT` except `LANG_ADDON` traffic and the AFK/DND auto-responder toggles.
/// upstream: `HandleMessagechatOpcode` — the `lang == LANG_ADDON` arm ("`LANG_ADDON` should not be
/// changed nor be affected by flood control") and the `type != CHAT_MSG_AFK && type !=
/// CHAT_MSG_DND` gate of its `else`.
const fn is_flood_controlled_chat(chat_type: u32, language: u32) -> bool {
    language != wire::server::chat::LANG_ADDON
        && !matches!(
            chat_type,
            wire::server::chat::CHAT_MSG_AFK | wire::server::chat::CHAT_MSG_DND
        )
}

/// The notification that refuses a line of speech, or `None` if the session may speak: an account
/// mute (`.mute`, expiring at the unix second `mute_until`) or a live flood mute. Both are the
/// reference's single `m_muteTime`, checked by `Player::CanSpeak` at the top of the chat handler and
/// again in the text-emote handler; the notice names the time left on whichever lasts longer.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode` /
/// `WorldSession::HandleTextEmoteOpcode` (`if (!GetPlayer()->CanSpeak())` →
/// `LANG_WAIT_BEFORE_SPEAKING` with `secsToTimeString(m_muteTime - time(nullptr))`)
fn speech_refusal(
    mute_until: Option<i64>,
    flood: &FloodFilter,
    now_secs: i64,
    now: std::time::Instant,
) -> Option<String> {
    let account = mute_until
        .map(|until| until - now_secs)
        .filter(|left| *left > 0);
    let flooded = (!flood.can_speak(now)).then(|| {
        flood.mute_until.map_or(0, |until| {
            i64::try_from(until.saturating_duration_since(now).as_secs()).unwrap_or(i64::MAX)
        })
    });
    let left = account.into_iter().chain(flooded).max()?;
    Some(format!(
        "You must wait {} before speaking again.",
        world_core::shutdown::secs_to_time_string(left)
    ))
}

/// How long a delayed logout takes: `ShouldLogOut` fires once `time(nullptr) >= _logoutTime + 20`.
///
/// upstream: classic/src/game/Server/WorldSession.h `WorldSession::ShouldLogOut`
const LOGOUT_COUNTDOWN: std::time::Duration = std::time::Duration::from_secs(20);

/// What follows the `SMSG_LOGOUT_RESPONSE` sent for one `CMSG_LOGOUT_REQUEST`.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LogoutAction {
    /// `cantLogout` — refused; the player stays in the world. `release_stun` is set when the
    /// refusal disarmed a running countdown, whose sit/root must then be lifted with it.
    Denied { release_stun: bool },
    /// `instLogout` — `LogoutPlayer()` right now.
    Immediate,
    /// The ordinary case: sit + root (`SetStunnedByLogout(true)`) and leave the world 20 s later.
    Countdown,
}

/// The session's logout bookkeeping — `WorldSession::_logoutTime` reduced to the one bit this port
/// needs (a countdown is armed or it is not; the deadline itself is a `tokio` sleep).
///
/// upstream: classic/src/game/Server/WorldSession.h `WorldSession::LogoutRequest` / `ShouldLogOut`
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LogoutState {
    /// `_logoutTime != 0` — the 20 s countdown is running.
    pending: bool,
}

impl LogoutState {
    /// Resolves one `CMSG_LOGOUT_REQUEST` into the response fields and what follows.
    ///
    /// `combat_or_duel` is `IsInCombat() || duel`, `jumping_or_falling` is
    /// `m_movementInfo.HasMovementFlag(MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR)` (`0x2000 | 0x4000`)
    /// and `instant` is `PLAYER_FLAGS_RESTING || IsTaxiFlying() || security >= InstantLogout`. The
    /// wire fields are `result = cantLogout ? 1 : 0` and `speed = (instLogout && !cantLogout) ? 1 : 0`.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    fn request(
        &mut self,
        combat_or_duel: bool,
        jumping_or_falling: bool,
        instant: bool,
    ) -> ((wire::ServerOpcode, Vec<u8>), LogoutAction) {
        let cant_logout = combat_or_duel || jumping_or_falling;
        let response = wire::server::session::logout_response(cant_logout, instant);
        let action = if cant_logout {
            // `LogoutRequest(0)`: the refusal also disarms a countdown started earlier. Upstream
            // leaves that countdown's sit/root in place with nothing left to end it; this port
            // lifts it with the countdown — UPSTREAM_BUGS.md (A refused logout leaves the
            // countdown's stun in place).
            let release_stun = self.pending;
            self.pending = false;
            LogoutAction::Denied { release_stun }
        } else if instant {
            // `LogoutPlayer()` clears `_logoutTime` on its way out.
            self.pending = false;
            LogoutAction::Immediate
        } else {
            // `LogoutRequest(time(nullptr))`: (re)arm the countdown.
            self.pending = true;
            LogoutAction::Countdown
        };
        (response, action)
    }

    /// Resolves one `CMSG_LOGOUT_CANCEL`, reporting whether to release the logout sit/root — always,
    /// which is why the return is unconditional: upstream calls `SetStunnedByLogout(false)` with no
    /// pending-logout test, and `Unit::SetStunned`'s `(logout && !apply)` term makes the un-stun body
    /// run even when nothing was pending.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutCancelOpcode`;
    /// classic/src/game/Entities/Unit.cpp `Unit::SetStunnedByLogout` / `Unit::SetStunned`
    fn cancel(&mut self) -> bool {
        self.pending = false;
        true
    }
}

/// The in-world `select!` loop: outbound map messages are written to the client, inbound movement is
/// routed to the map, and logout/disconnect ends it.
#[expect(clippy::too_many_arguments)]
// a cohesive per-connection in-world context; not worth a struct yet
// One select loop pumping four directions; splitting its arms would scatter the control flow.
#[expect(clippy::too_many_lines)]
async fn run_in_world(
    reader: &mut tokio::net::tcp::ReadHalf<'_>,
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    encrypter: &mut EncrypterHalf,
    decrypter: &mut DecrypterHalf,
    session_rx: &mut world_core::session_channel::SessionReceiver,
    session_tx: &SessionSender,
    map: &mut MapHandle,
    world: &WorldHandle,
    pool: &PgPool,
    dbc: &Dbc,
    player_guid: shared::ObjectGuid,
    mut map_id: u32,
    mut zone_id: u32,
    account_id: u32,
    security_level: u8,
    mute_until: Option<i64>,
    // This session's client locale — the one the DB-string queries answered on this connection are
    // resolved against. upstream: `WorldSession::GetSessionDbLocaleIndex`.
    locale: Locale,
    // …and its DBC locale, the *other* axis: the slot a `*.dbc` string column is read from, already
    // filtered through the locales the extracted data actually carries.
    // upstream: `WorldSession::GetSessionDbcLocale`.
    dbc_locale: Locale,
    ping_filter: &mut PingFilter,
    tutorials: &mut [u32; 8],
    config: &ServerConfig,
) -> Result<InWorldExit> {
    // A live `.mute`/`.unmute` updates this via `Outgoing::SetMute`; the flood gate below consults it.
    let mut mute_until = mute_until;
    // A single, persistent reader future feeds decoded client messages into a channel. Reading inline
    // in `select!` and recreating the read each iteration would drop an already-completed read whenever
    // an outbound packet was also ready (with `biased`, the outbound branch wins) — silently losing the
    // client message. One-shot packets like name/creature queries are the visible casualty (names show
    // as "..."). Pinned once and only ever resumed, the reader never discards a completed read, and the
    // channel hand-off is cancellation-safe.
    // A far teleport in flight: the old map released the player; it enters the destination
    // map when the client acks the loading screen. upstream: the teleport semaphore between
    // Player::TeleportTo and HandleMoveWorldportAckOpcode. The ack and the staged player
    // race (the old map persists before handing the player over, and a fast client acks
    // first), so whichever arrives second completes the transfer.
    let mut staged_transfer: Option<Box<world_core::entities::Player>> = None;
    let mut worldport_acked = false;
    // Per-session GM-ticket flood control: create/update/survey are squelched for 5s after a
    // successful action. upstream: `WorldSession::m_ticketSquelchTimer`.
    let mut gm_ticket_squelch: Option<std::time::Instant> = None;
    // Per-session chat flood control (GMs are exempt and never consult it). upstream: the per-session
    // m_speakTime/m_speakCount/m_muteTime.
    let mut flood = FloodFilter::new(std::time::Instant::now());
    let (client_tx, mut client_rx) = mpsc::unbounded_channel();
    let reader_loop = async {
        loop {
            // Our own frame reader: migrated opcodes (all movement) parse with
            // reference-verified layouts; the rest fall back to the typed crate.
            match wire::read_client_message(&mut *reader, decrypter).await {
                Ok(message) => {
                    if socket_trace() {
                        let mut seen = format!("{message:?}");
                        seen.truncate(SOCKET_TRACE_IN_CHARS);
                        tracing::info!(dir = "in", packet = %seen, "socket trace");
                    }
                    if client_tx.send(message).is_err() {
                        return Ok(InWorldExit::Disconnected);
                    }
                }
                Err(wire::ReadError::Io(err)) if is_disconnect(&err) => {
                    return Ok(InWorldExit::Disconnected);
                }
                Err(wire::ReadError::Io(err)) => {
                    return Err(anyhow::anyhow!("reading in-world packet: {err}"));
                }
                // The reader consumed the whole frame before parsing, so the stream stays
                // aligned: skip opcodes the message crate cannot decode instead of dropping the
                // session mid-play.
                Err(err) => {
                    // upstream: `Network.KickOnBadPacket` (classic/src/game/Server/
                    // WorldSession.cpp:336) — on, a packet the server cannot decode drops the
                    // player out of the world rather than being skipped mid-play.
                    if config.network.kick_on_bad_packet {
                        tracing::warn!(%err, "kicking an in-world session for a bad packet");
                        return Ok(InWorldExit::Disconnected);
                    }
                    tracing::warn!(%err, "skipping unparsable in-world packet");
                }
            }
        }
    };
    tokio::pin!(reader_loop);

    // The deferred logout countdown: a player without an instant-logout reason leaves the world 20 s
    // after CMSG_LOGOUT_REQUEST (rooted + sitting in the meantime), unless they cancel. The sleep
    // starts already-elapsed (disabled by the `logout.pending` guard) and is reset to the 20 s
    // deadline when a request lands. upstream: WorldSession::LogoutRequest + ShouldLogOut.
    let logout_timer = tokio::time::sleep(std::time::Duration::ZERO);
    tokio::pin!(logout_timer);
    let mut logout = LogoutState::default();
    // The client's last reported MOVEFLAG_JUMPING|MOVEFLAG_FALLINGFAR, refreshed from every accepted
    // movement packet — the logout gate reads it off `Player::m_movementInfo`.
    // upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    // `WorldSession::HandleMoverRelocation` (`plMover->m_movementInfo = movementInfo`).
    let mut jumping_or_falling = false;
    // The other half of the same tracked `m_movementInfo`: whether the logout stun may sit the
    // player. A fresh session has an empty flag word, so it starts eligible.
    // upstream: classic/src/game/Entities/Unit.cpp `Unit::SetStunnedByLogout`
    let mut logout_may_sit = true;
    // The session's client-to-server movement clock offset: latched by the first movement, cleared
    // by every CMSG_PING. upstream: `WorldSession::m_clientTimeDelay`.
    let mut client_time = wire::ClientTimeSync::default();

    loop {
        tokio::select! {
            // Bias outbound so map updates reach the client promptly.
            biased;
            outgoing = session_rx.recv() => {
                match outgoing {
                    Some(packet @ Outgoing::Packet { .. }) => {
                        write_outgoing(&mut *writer, encrypter, packet)
                            .await
                            .context("writing outbound packet")?;
                    }
                    Some(Outgoing::TransferToMap { player }) => {
                        if worldport_acked {
                            worldport_acked = false;
                            map_id = player.position.map;
                            zone_id = player.position.zone;
                            let Some(new_map) =
                                complete_worldport(writer, encrypter, world, session_tx, dbc, *tutorials, player).await?
                            else {
                                return Ok(InWorldExit::Disconnected);
                            };
                            *map = new_map;
                            // The countdown is session state and survives the worldport; the new
                            // map has to learn it. upstream: `WorldSession::isLogingOut`.
                            if logout.pending {
                                map.set_logging_out(player_guid, true);
                            }
                        } else {
                            staged_transfer = Some(player);
                        }
                    }
                    // A live `.mute`/`.unmute` updated this account's mute expiry.
                    Some(Outgoing::SetMute { until }) => {
                        mute_until = until;
                    }
                    // `Disconnect`: another character on this account logged in — end this session
                    // like a normal disconnect (the caller drains the map and persists). upstream:
                    // RemoveSession. `None`: the registry dropped the channel.
                    Some(Outgoing::Disconnect) | None => return Ok(InWorldExit::Disconnected),
                }
            }
            // The reader future only resolves when the client disconnects or a read fails.
            exit = &mut reader_loop => return exit,
            // The 20 s logout countdown elapsed: complete the logout, returning to character select.
            () = &mut logout_timer, if logout.pending => {
                let (opcode, body) = wire::server::session::logout_complete();
                write_raw_reply(writer, encrypter, opcode, &body)
                    .await
                    .context("sending logout complete")?;
                return Ok(InWorldExit::LoggedOut);
            }
            incoming = client_rx.recv() => {
                let Some(packet) = incoming else { return Ok(InWorldExit::Disconnected) };
                // Every arm the wire layer parses itself is answered here and the frame is done;
                // what falls through is an opcode `wire` does not model at all.
                let unhandled = match packet {
                    // The CMSG_SET_FACTION_* opcodes and CMSG_SET_WATCHED_FACTION: the typed crate
                    // reads a `u16` Faction enum for all three, the wrong size AND value space.
                    wire::ClientPacket::FactionToggle(toggle) => {
                        match toggle {
                            wire::FactionToggle::AtWar { list_index, at_war } => {
                                map.set_faction_at_war(player_guid, list_index, at_war);
                            }
                            wire::FactionToggle::Inactive { list_index, inactive } => {
                                map.set_faction_inactive(player_guid, list_index, inactive);
                            }
                            // upstream: classic/src/game/Entities/CharacterHandler.cpp
                            // `WorldSession::HandleSetWatchedFactionOpcode`.
                            wire::FactionToggle::Watched { list_index } => {
                                map.set_watched_faction(player_guid, list_index);
                            }
                        }
                        continue;
                    }
                    // CMSG_UPDATE_ACCOUNT_DATA: the client uploaded a UI-config / macros / bindings
                    // blob. The wire layer captured it raw (the typed crate's inline zlib inflate
                    // would panic on bad input); decompress + persist it here.
                    // upstream: HandleUpdateAccountData.
                    wire::ClientPacket::AccountDataUpdate(update) => {
                        crate::accountdata::handle_update(pool, account_id, player_guid, update);
                        continue;
                    }
                    // CMSG_AUCTION_LIST_ITEMS: the auction search. Parsed in the wire layer because
                    // the typed crate's ItemQuality enum cannot carry the client's 0xFFFFFFFF "any"
                    // sentinel (it fails the default, unfiltered search).
                    // upstream: HandleAuctionListItems.
                    wire::ClientPacket::AuctionListItems(search) => {
                        map.auction_list_items(
                            player_guid,
                            shared::ObjectGuid::from_raw(search.auctioneer),
                            search.list_from,
                            search.search_name,
                            search.min_level,
                            search.max_level,
                            search.item_class,
                            search.item_subclass,
                            search.inventory_type,
                            search.quality,
                            search.usable,
                        );
                        continue;
                    }
                    // MSG_QUEST_PUSH_RESULT: the sharee's verdict on a pushed quest. Parsed in the
                    // wire layer because the typed crate's QuestPartyMessage enum cannot carry a
                    // message byte outside 0..=8, where the reference reads a plain uint8 and relays
                    // it untouched. The guid relayed on is the one out of the BODY, not the
                    // divider's; the map resolves the divider and the world registry delivers it.
                    // upstream: classic/src/game/Quests/QuestHandler.cpp
                    // `WorldSession::HandleQuestPushResult`
                    wire::ClientPacket::QuestPushResult(result) => {
                        map.quest_push_result(
                            player_guid,
                            shared::ObjectGuid::from_raw(result.subject),
                            result.message,
                        );
                        continue;
                    }
                    // A typed `/`-emote. The id reaches the map as the integer the client sent;
                    // the map validates it against `EmotesText.dbc`, as the reference does.
                    // upstream: `WorldSession::HandleTextEmoteOpcode`.
                    // `CanSpeak` gates it like a chat line (a muted or flood-muted player's
                    // `/rude` goes nowhere), but a text emote does not count toward the flood.
                    wire::ClientPacket::TextEmote(request) => {
                        if let Some(notice) = speech_refusal(
                            mute_until,
                            &flood,
                            jiff::Timestamp::now().as_second(),
                            std::time::Instant::now(),
                        ) {
                            write_notification(writer, encrypter, &notice).await?;
                            continue;
                        }
                        map.text_emote(
                            player_guid,
                            request.text_emote,
                            request.emote_num,
                            shared::ObjectGuid::from_raw(request.target),
                        );
                        continue;
                    }
                    // Need / Greed / Pass on a group-loot roll. upstream: `HandleLootRoll`,
                    // which ignores a vote of `ROLL_NOT_EMITED_YET` or above.
                    // The player's TARGET field, which the reference sets here instead of the
                    // selection — the selection that drives spell targeting must not be
                    // overwritten from this opcode.
                    // upstream: classic/src/game/Entities/MiscHandler.cpp
                    // `WorldSession::HandleSetTargetOpcode`
                    wire::ClientPacket::SetTarget { guid } => {
                        map.set_target(player_guid, shared::ObjectGuid::from_raw(guid));
                        continue;
                    }
                    // Interrupts only `CURRENT_CHANNELED_SPELL`; a pending cast bar keeps running.
                    // The body's spell id is read and discarded upstream.
                    // upstream: classic/src/game/Spells/SpellHandler.cpp
                    // `WorldSession::HandleCancelChanneling`
                    wire::ClientPacket::CancelChannelling => {
                        map.cancel_channeling(player_guid);
                        continue;
                    }
                    wire::ClientPacket::LootRoll(vote) => {
                        if vote.vote < wire::server::loot::ROLL_NOT_EMITED_YET {
                            map.loot_roll(
                                player_guid,
                                shared::ObjectGuid::from_raw(vote.looted_target),
                                u8::try_from(vote.item_slot).unwrap_or(0),
                                vote.vote,
                            );
                        }
                        continue;
                    }
                    // The mail family. upstream: classic/src/game/Mails/MailHandler.cpp.
                    wire::ClientPacket::SendMail(mail) => {
                        map.send_mail(
                            player_guid,
                            shared::ObjectGuid::from_raw(mail.mailbox),
                            mail.receiver,
                            mail.subject,
                            mail.body,
                            shared::ObjectGuid::from_raw(mail.item),
                            mail.money,
                            mail.cash_on_delivery,
                        );
                        continue;
                    }
                    wire::ClientPacket::GetMailList { mailbox } => {
                        map.get_mail_list(player_guid, shared::ObjectGuid::from_raw(mailbox));
                        continue;
                    }
                    wire::ClientPacket::ItemTextQuery(query) => {
                        map.mail_body_query(player_guid, query.item_text_id);
                        continue;
                    }
                    wire::ClientPacket::MailTakeMoney(action) => {
                        map.mail_take_money(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.mailbox),
                            action.mail_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::MailTakeItem(action) => {
                        map.mail_take_item(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.mailbox),
                            action.mail_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::MailMarkAsRead(action) => {
                        map.mail_mark_read(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.mailbox),
                            action.mail_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::MailReturnToSender(action) => {
                        map.mail_return(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.mailbox),
                            action.mail_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::MailDelete(action) => {
                        map.mail_delete(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.mailbox),
                            action.mail_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::MailCreateTextItem(action) => {
                        map.mail_create_text_item(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.mailbox),
                            action.mail_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::QueryNextMailTime => {
                        map.mail_query_next_time(player_guid);
                        continue;
                    }
                    // Logout request/cancel need the map's combat/duel/rested state and the 20 s
                    // timer, so they are handled here (async + timer) rather than in the sync
                    // dispatch. upstream: HandleLogoutRequestOpcode / HandleLogoutCancelOpcode.
                    wire::ClientPacket::LogoutRequest => {
                        // `logout_state` already folds in the configured `InstantLogout` security
                        // tier (resting/taxi, or gm level >= config.server.instant_logout), so
                        // `instant` is authoritative — don't override it with a literal tier here.
                        let (combat_or_duel, instant) = map.logout_state(player_guid).await;
                        let ((opcode, body), action) =
                            logout.request(combat_or_duel, jumping_or_falling, instant);
                        // The map's copy of `isLogingOut` follows the countdown: armed by a
                        // countdown, disarmed by a refusal (`LogoutRequest(0)`).
                        if action != LogoutAction::Immediate {
                            map.set_logging_out(player_guid, logout.pending);
                        }
                        write_raw_reply(writer, encrypter, opcode, &body)
                            .await
                            .context("sending logout response")?;
                        match action {
                            // Refused: stay in-world, freed of a disarmed countdown's sit/root
                            // (`SetStunnedByLogout(false)`, as `HandleLogoutCancelOpcode` does).
                            LogoutAction::Denied { release_stun } => {
                                if release_stun {
                                    map.set_logout_stun(player_guid, false, logout_may_sit);
                                }
                            }
                            LogoutAction::Immediate => {
                                let (opcode, body) = wire::server::session::logout_complete();
                                write_raw_reply(writer, encrypter, opcode, &body)
                                    .await
                                    .context("sending logout complete")?;
                                return Ok(InWorldExit::LoggedOut);
                            }
                            LogoutAction::Countdown => {
                                // Sit + root the player and start the 20 s countdown.
                                map.set_logout_stun(player_guid, true, logout_may_sit);
                                logout_timer
                                    .as_mut()
                                    .reset(tokio::time::Instant::now() + LOGOUT_COUNTDOWN);
                            }
                        }
                        continue;
                    }
                    wire::ClientPacket::LogoutCancel => {
                        if logout.cancel() {
                            map.set_logging_out(player_guid, logout.pending);
                            // The cancel arm ignores the flags entirely (`else if getStandState()
                            // == UNIT_STAND_STATE_SIT`), so `sit` is not consulted.
                            map.set_logout_stun(player_guid, false, logout_may_sit);
                        }
                        let (opcode, body) = wire::server::notices::logout_cancel_ack();
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    // The client answered the innkeeper's bind question. upstream:
                    // `WorldSession::HandleBinderActivateOpcode`.
                    wire::ClientPacket::BinderActivate { binder } => {
                        map.binder_activate(player_guid, shared::ObjectGuid::from_raw(binder));
                        continue;
                    }
                    // The challenged player accepted a duel. upstream:
                    // `WorldSession::HandleDuelAcceptedOpcode`.
                    wire::ClientPacket::DuelAccepted => {
                        map.duel_accepted(player_guid);
                        continue;
                    }
                    // Declined the popup, cancelled the countdown, or `/forfeit` mid-fight.
                    // upstream: `WorldSession::HandleDuelCancelledOpcode`.
                    wire::ClientPacket::DuelCancelled => {
                        map.duel_cancelled(player_guid);
                        continue;
                    }
                    // Right-clicked a banker to open the bank window. upstream:
                    // `WorldSession::HandleBankerActivateOpcode`.
                    wire::ClientPacket::BankerActivate { banker } => {
                        map.banker_activate(player_guid, shared::ObjectGuid::from_raw(banker));
                        continue;
                    }
                    // Bought the next bank bag slot. upstream:
                    // `WorldSession::HandleBuyBankSlotOpcode`.
                    wire::ClientPacket::BuyBankSlot { banker } => {
                        map.buy_bank_slot(player_guid, shared::ObjectGuid::from_raw(banker));
                        continue;
                    }
                    // Right-click deposit into the bank. upstream:
                    // `WorldSession::HandleAutoBankItemOpcode`.
                    wire::ClientPacket::AutoBankItem { bag, slot } => {
                        map.auto_bank_item(player_guid, bag, slot);
                        continue;
                    }
                    // Right-click move between bank and bags. upstream:
                    // `WorldSession::HandleAutoStoreBankItemOpcode`.
                    wire::ClientPacket::AutoStoreBankItem { bag, slot } => {
                        map.auto_store_bank_item(player_guid, bag, slot);
                        continue;
                    }
                    // The ten trade opcodes. upstream: classic/src/game/Trade/TradeHandler.cpp.
                    wire::ClientPacket::InitiateTrade { target } => {
                        map.initiate_trade(player_guid, shared::ObjectGuid::from_raw(target));
                        continue;
                    }
                    wire::ClientPacket::BeginTrade => {
                        map.begin_trade(player_guid);
                        continue;
                    }
                    wire::ClientPacket::BusyTrade => {
                        map.reject_trade(player_guid, u32::from(world_core::trade::REJECT_BUSY));
                        continue;
                    }
                    wire::ClientPacket::IgnoreTrade => {
                        map.reject_trade(player_guid, u32::from(world_core::trade::REJECT_IGNORE));
                        continue;
                    }
                    wire::ClientPacket::AcceptTrade => {
                        map.accept_trade(player_guid);
                        continue;
                    }
                    wire::ClientPacket::UnacceptTrade => {
                        map.unaccept_trade(player_guid);
                        continue;
                    }
                    wire::ClientPacket::CancelTrade => {
                        map.cancel_trade(player_guid);
                        continue;
                    }
                    wire::ClientPacket::SetTradeItem { trade_slot, bag, slot } => {
                        map.set_trade_item(player_guid, trade_slot, bag, slot);
                        continue;
                    }
                    wire::ClientPacket::ClearTradeItem { trade_slot } => {
                        map.clear_trade_item(player_guid, trade_slot);
                        continue;
                    }
                    wire::ClientPacket::SetTradeGold { gold } => {
                        map.set_trade_gold(player_guid, gold);
                        continue;
                    }
                    // Cancelled a buff/debuff on the player. upstream: HandleCancelAuraOpcode.
                    wire::ClientPacket::CancelAura { spell_id } => {
                        map.cancel_aura(player_guid, spell_id);
                        continue;
                    }
                    // The pet family. upstream: classic/src/game/Entities/PetHandler.cpp,
                    // classic/src/game/Spells/SpellHandler.cpp.
                    wire::ClientPacket::PetSetAction(set) => {
                        // The (position, data) pairs go through whole: the position picks the bar
                        // slot each button lands in. upstream: HandlePetSetAction.
                        map.pet_set_action(
                            player_guid,
                            shared::ObjectGuid::from_raw(set.pet),
                            set.slots,
                        );
                        continue;
                    }
                    wire::ClientPacket::PetAction(action) => {
                        map.pet_action(
                            player_guid,
                            shared::ObjectGuid::from_raw(action.pet),
                            action.data,
                            shared::ObjectGuid::from_raw(action.target),
                        );
                        continue;
                    }
                    wire::ClientPacket::PetAbandon { pet } => {
                        map.pet_abandon(player_guid, shared::ObjectGuid::from_raw(pet));
                        continue;
                    }
                    wire::ClientPacket::PetRename { pet, name } => {
                        map.pet_rename(player_guid, shared::ObjectGuid::from_raw(pet), name);
                        continue;
                    }
                    wire::ClientPacket::PetCancelAura(cancel) => {
                        map.pet_cancel_aura(
                            player_guid,
                            shared::ObjectGuid::from_raw(cancel.pet),
                            cancel.spell_id,
                        );
                        continue;
                    }
                    wire::ClientPacket::PetStopAttack { pet } => {
                        map.pet_stop_attack(player_guid, shared::ObjectGuid::from_raw(pet));
                        continue;
                    }
                    wire::ClientPacket::PetUnlearn { pet } => {
                        map.pet_unlearn(player_guid, shared::ObjectGuid::from_raw(pet));
                        continue;
                    }
                    // The stable-master family. upstream:
                    // classic/src/game/Entities/NPCHandler.cpp.
                    wire::ClientPacket::ListStabledPets { npc } => {
                        map.list_stabled_pets(player_guid, shared::ObjectGuid::from_raw(npc));
                        continue;
                    }
                    wire::ClientPacket::StablePet { npc } => {
                        map.stable_pet(player_guid, shared::ObjectGuid::from_raw(npc));
                        continue;
                    }
                    wire::ClientPacket::UnstablePet { npc, pet_number } => {
                        map.unstable_pet(player_guid, shared::ObjectGuid::from_raw(npc), pet_number);
                        continue;
                    }
                    wire::ClientPacket::BuyStableSlot { npc } => {
                        map.buy_stable_slot(player_guid, shared::ObjectGuid::from_raw(npc));
                        continue;
                    }
                    // The gossip family. upstream: classic/src/game/Entities/NPCHandler.cpp,
                    // classic/src/game/Entities/QueryHandler.cpp,
                    // classic/src/game/Entities/ItemHandler.cpp,
                    // classic/src/game/Guilds/GuildHandler.cpp,
                    // classic/src/game/Entities/SkillHandler.cpp.
                    wire::ClientPacket::GossipHello { npc } => {
                        map.gossip_hello(player_guid, shared::ObjectGuid::from_raw(npc));
                        continue;
                    }
                    wire::ClientPacket::GossipSelectOption(select) => {
                        map.gossip_select(
                            player_guid,
                            shared::ObjectGuid::from_raw(select.guid),
                            select.gossip_list_id,
                            select.code,
                        );
                        continue;
                    }
                    // The gossip greeting text: session-locale hand-serialized reply, like the page
                    // text query above. upstream: HandleNpcTextQueryOpcode.
                    wire::ClientPacket::NpcTextQuery { text_id, guid: _ } => {
                        let (opcode, body) =
                            crate::query::npc_text_response(pool, text_id, locale).await?;
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    wire::ClientPacket::ListInventory { vendor } => {
                        map.list_inventory(player_guid, shared::ObjectGuid::from_raw(vendor));
                        continue;
                    }
                    // The vendor buy/sell/buyback/repair family. upstream:
                    // classic/src/game/Entities/ItemHandler.cpp,
                    // classic/src/game/Entities/NPCHandler.cpp.
                    wire::ClientPacket::SellItem(sell) => {
                        map.sell_item(
                            player_guid,
                            shared::ObjectGuid::from_raw(sell.vendor),
                            shared::ObjectGuid::from_raw(sell.item),
                            sell.count,
                        );
                        continue;
                    }
                    wire::ClientPacket::BuyItem(buy) => {
                        map.buy_item(
                            player_guid,
                            shared::ObjectGuid::from_raw(buy.vendor),
                            buy.item,
                            buy.count,
                            None,
                        );
                        continue;
                    }
                    wire::ClientPacket::BuyItemInSlot(buy) => {
                        // The backpack is bag guid == the player; equipped-bag destinations fall
                        // back to normal placement until container storage exists.
                        let dest = (buy.bag == player_guid.raw()).then_some((255_u8, buy.bag_slot));
                        map.buy_item(
                            player_guid,
                            shared::ObjectGuid::from_raw(buy.vendor),
                            buy.item,
                            buy.count,
                            dest,
                        );
                        continue;
                    }
                    wire::ClientPacket::BuybackItem { vendor, slot } => {
                        map.buyback_item(player_guid, shared::ObjectGuid::from_raw(vendor), slot);
                        continue;
                    }
                    wire::ClientPacket::RepairItem { npc, item } => {
                        map.repair_item(
                            player_guid,
                            shared::ObjectGuid::from_raw(npc),
                            shared::ObjectGuid::from_raw(item),
                        );
                        continue;
                    }
                    // CMSG_NAME_QUERY: hand-serialized (see the query module's own doc) — a bare
                    // guid in, an optional DB-backed reply out. upstream:
                    // WorldSession::HandleNameQueryOpcode.
                    wire::ClientPacket::NameQuery { guid } => {
                        if let Some((opcode, body)) =
                            crate::query::name_response(pool, shared::ObjectGuid::from_raw(guid))
                                .await?
                        {
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                        }
                        continue;
                    }
                    // The friend/ignore family. upstream:
                    // classic/src/game/Entities/MiscHandler.cpp.
                    wire::ClientPacket::FriendList => {
                        world.social(player_guid, world_core::world::SocialRequest::FriendList);
                        continue;
                    }
                    wire::ClientPacket::AddFriend { name } => {
                        world.social(player_guid, world_core::world::SocialRequest::AddFriend { name });
                        continue;
                    }
                    wire::ClientPacket::DelFriend { guid } => {
                        world.social(
                            player_guid,
                            world_core::world::SocialRequest::DelFriend {
                                guid: shared::ObjectGuid::from_raw(guid),
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::AddIgnore { name } => {
                        world.social(player_guid, world_core::world::SocialRequest::AddIgnore { name });
                        continue;
                    }
                    wire::ClientPacket::DelIgnore { guid } => {
                        world.social(
                            player_guid,
                            world_core::world::SocialRequest::DelIgnore {
                                guid: shared::ObjectGuid::from_raw(guid),
                            },
                        );
                        continue;
                    }
                    // CMSG_WHO. upstream: classic/src/game/Entities/MiscHandler.cpp
                    // `WorldSession::HandleWhoOpcode`.
                    wire::ClientPacket::Who(who) => {
                        let mut filters = world_core::world::WhoFilters {
                            guild_name: who.guild_name,
                            race_mask: who.race_mask,
                            class_mask: who.class_mask,
                            zones: who.zones,
                            search_strings: who.search_strings,
                            search_areas: Vec::new(),
                        };
                        // The zone-name arm of upstream's `s_show` OR: the free-text strings are
                        // resolved against `AreaTable.dbc` here, at the only layer that holds the
                        // `Dbc`, so `respond_who` can test a candidate's zone id against the
                        // resolved set. upstream:
                        // `Utf8FitTo(GetAreaEntryByAreaID(pzoneid)->area_name, str[i])`.
                        filters.resolve_search_areas(dbc, dbc_locale);
                        world.who(
                            player_guid,
                            who.min_level,
                            who.max_level,
                            who.player_name,
                            filters,
                        );
                        continue;
                    }
                    // The trainer window. upstream:
                    // classic/src/game/Entities/NPCHandler.cpp.
                    wire::ClientPacket::TrainerList { trainer } => {
                        map.trainer_list(player_guid, shared::ObjectGuid::from_raw(trainer));
                        continue;
                    }
                    wire::ClientPacket::TrainerBuySpell(buy) => {
                        map.trainer_buy_spell(
                            player_guid,
                            shared::ObjectGuid::from_raw(buy.trainer),
                            buy.spell,
                        );
                        continue;
                    }
                    // The flight-master family. upstream:
                    // classic/src/game/Maps/TaxiHandler.cpp.
                    wire::ClientPacket::TaxiNodeStatusQuery { guid } => {
                        map.taxi_node_status(player_guid, shared::ObjectGuid::from_raw(guid));
                        continue;
                    }
                    wire::ClientPacket::TaxiQueryAvailableNodes { guid } => {
                        map.taxi_query_nodes(player_guid, shared::ObjectGuid::from_raw(guid));
                        continue;
                    }
                    wire::ClientPacket::ActivateTaxi(activate) => {
                        map.activate_taxi(
                            player_guid,
                            shared::ObjectGuid::from_raw(activate.guid),
                            vec![activate.source_node, activate.destination_node],
                            logout.pending,
                        );
                        continue;
                    }
                    wire::ClientPacket::ActivateTaxiExpress(activate) => {
                        map.activate_taxi(
                            player_guid,
                            shared::ObjectGuid::from_raw(activate.guid),
                            activate.nodes,
                            logout.pending,
                        );
                        continue;
                    }
                    // Death and resurrection. upstream:
                    // classic/src/game/Entities/QueryHandler.cpp,
                    // classic/src/game/Entities/MiscHandler.cpp,
                    // classic/src/game/Entities/NPCHandler.cpp.
                    wire::ClientPacket::ResurrectResponse(response) => {
                        map.resurrect_response(
                            player_guid,
                            shared::ObjectGuid::from_raw(response.caster),
                            response.status != 0,
                        );
                        continue;
                    }
                    wire::ClientPacket::ReclaimCorpse { .. } => {
                        map.reclaim_corpse(player_guid);
                        continue;
                    }
                    wire::ClientPacket::CorpseQuery => {
                        map.corpse_query(player_guid);
                        continue;
                    }
                    wire::ClientPacket::SpiritHealerActivate { guid } => {
                        map.spirit_healer_activate(player_guid, shared::ObjectGuid::from_raw(guid));
                        continue;
                    }
                    // The petition (guild charter) family. upstream:
                    // classic/src/game/Entities/PetitionsHandler.cpp.
                    wire::ClientPacket::PetitionShowlist { npc } => {
                        map.petition_showlist(player_guid, shared::ObjectGuid::from_raw(npc));
                        continue;
                    }
                    wire::ClientPacket::PetitionBuy(buy) => {
                        map.petition_buy(
                            player_guid,
                            shared::ObjectGuid::from_raw(buy.npc),
                            buy.name,
                        );
                        continue;
                    }
                    wire::ClientPacket::PetitionShowSignatures { petition } => {
                        map.petition_show_signatures(
                            player_guid,
                            shared::ObjectGuid::from_raw(petition).counter(),
                        );
                        continue;
                    }
                    wire::ClientPacket::PetitionSign(sign) => {
                        map.petition_sign(
                            player_guid,
                            shared::ObjectGuid::from_raw(sign.petition).counter(),
                        );
                        continue;
                    }
                    wire::ClientPacket::PetitionDecline { petition } => {
                        map.petition_decline(
                            player_guid,
                            shared::ObjectGuid::from_raw(petition).counter(),
                        );
                        continue;
                    }
                    wire::ClientPacket::OfferPetition(offer) => {
                        map.petition_offer(
                            player_guid,
                            shared::ObjectGuid::from_raw(offer.petition).counter(),
                            shared::ObjectGuid::from_raw(offer.target),
                        );
                        continue;
                    }
                    wire::ClientPacket::TurnInPetition { petition } => {
                        map.petition_turn_in(
                            player_guid,
                            shared::ObjectGuid::from_raw(petition).counter(),
                        );
                        continue;
                    }
                    wire::ClientPacket::PetitionQuery { petition } => {
                        map.petition_query(
                            player_guid,
                            shared::ObjectGuid::from_raw(petition).counter(),
                        );
                        continue;
                    }
                    wire::ClientPacket::PetitionRename(rename) => {
                        map.petition_rename(
                            player_guid,
                            shared::ObjectGuid::from_raw(rename.petition).counter(),
                            rename.new_name,
                        );
                        continue;
                    }
                    // The guild family. upstream: classic/src/game/Guilds/GuildHandler.cpp.
                    wire::ClientPacket::GuildQuery { guild_id } => {
                        world.guild(player_guid, world_core::world::GuildRequest::Query { guild_id });
                        continue;
                    }
                    wire::ClientPacket::GuildCreate { name } => {
                        world.guild(player_guid, world_core::world::GuildRequest::Create { name });
                        continue;
                    }
                    wire::ClientPacket::GuildInvite { target_name } => {
                        world.guild(
                            player_guid,
                            world_core::world::GuildRequest::Invite { target_name },
                        );
                        continue;
                    }
                    wire::ClientPacket::GuildAccept => {
                        world.guild(player_guid, world_core::world::GuildRequest::Accept);
                        continue;
                    }
                    wire::ClientPacket::GuildDecline => {
                        world.guild(player_guid, world_core::world::GuildRequest::Decline);
                        continue;
                    }
                    wire::ClientPacket::GuildInfo => {
                        world.guild(player_guid, world_core::world::GuildRequest::Info);
                        continue;
                    }
                    wire::ClientPacket::GuildRoster => {
                        world.guild(player_guid, world_core::world::GuildRequest::Roster);
                        continue;
                    }
                    wire::ClientPacket::GuildPromote { name } => {
                        world.guild(player_guid, world_core::world::GuildRequest::Promote { name });
                        continue;
                    }
                    wire::ClientPacket::GuildDemote { name } => {
                        world.guild(player_guid, world_core::world::GuildRequest::Demote { name });
                        continue;
                    }
                    wire::ClientPacket::GuildLeave => {
                        world.guild(player_guid, world_core::world::GuildRequest::Leave);
                        continue;
                    }
                    wire::ClientPacket::GuildRemove { name } => {
                        world.guild(player_guid, world_core::world::GuildRequest::Remove { name });
                        continue;
                    }
                    wire::ClientPacket::GuildDisband => {
                        world.guild(player_guid, world_core::world::GuildRequest::Disband);
                        continue;
                    }
                    wire::ClientPacket::GuildLeader { name } => {
                        world.guild(
                            player_guid,
                            world_core::world::GuildRequest::SetLeader { name },
                        );
                        continue;
                    }
                    wire::ClientPacket::GuildMotd { motd } => {
                        world.guild(player_guid, world_core::world::GuildRequest::SetMotd { motd });
                        continue;
                    }
                    wire::ClientPacket::GuildInfoText { info } => {
                        world.guild(player_guid, world_core::world::GuildRequest::SetInfo { info });
                        continue;
                    }
                    wire::ClientPacket::GuildRank {
                        rank_id,
                        rights,
                        name,
                    } => {
                        world.guild(
                            player_guid,
                            world_core::world::GuildRequest::SetRank {
                                rank_id,
                                rights,
                                name,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::GuildAddRank { name } => {
                        world.guild(player_guid, world_core::world::GuildRequest::AddRank { name });
                        continue;
                    }
                    wire::ClientPacket::GuildDelRank => {
                        world.guild(player_guid, world_core::world::GuildRequest::DelRank);
                        continue;
                    }
                    wire::ClientPacket::GuildSetPublicNote { name, note } => {
                        world.guild(
                            player_guid,
                            world_core::world::GuildRequest::SetPublicNote { name, note },
                        );
                        continue;
                    }
                    wire::ClientPacket::GuildSetOfficerNote { name, note } => {
                        world.guild(
                            player_guid,
                            world_core::world::GuildRequest::SetOfficerNote { name, note },
                        );
                        continue;
                    }
                    // The chat-channel family. upstream: classic/src/game/Chat/ChannelHandler.cpp.
                    wire::ClientPacket::ChannelJoin { name, password } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::Join { name, password },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelLeave { name } => {
                        world.channel(player_guid, world_core::world::ChannelRequest::Leave { name });
                        continue;
                    }
                    wire::ClientPacket::ChannelList { name } => {
                        world.channel(player_guid, world_core::world::ChannelRequest::List { name });
                        continue;
                    }
                    wire::ClientPacket::ChannelPassword { name, password } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::Password { name, password },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelSetOwner { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::SetOwner { name, target },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelOwner { name } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::OwnerInquiry { name },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelModerator { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::MemberFlag {
                                name,
                                target,
                                flag: world_core::channels::member::MODERATOR,
                                set: true,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelUnmoderator { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::MemberFlag {
                                name,
                                target,
                                flag: world_core::channels::member::MODERATOR,
                                set: false,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelMute { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::MemberFlag {
                                name,
                                target,
                                flag: world_core::channels::member::MUTED,
                                set: true,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelUnmute { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::MemberFlag {
                                name,
                                target,
                                flag: world_core::channels::member::MUTED,
                                set: false,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelInvite { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::Invite { name, target },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelKick { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::KickOrBan {
                                name,
                                target,
                                ban: false,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelBan { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::KickOrBan {
                                name,
                                target,
                                ban: true,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelUnban { name, target } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::Unban { name, target },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelAnnouncements { name } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::Announcements { name },
                        );
                        continue;
                    }
                    wire::ClientPacket::ChannelModerate { name } => {
                        world.channel(
                            player_guid,
                            world_core::world::ChannelRequest::Moderate { name },
                        );
                        continue;
                    }
                    // The loot window. upstream: classic/src/game/Loot/LootHandler.cpp.
                    wire::ClientPacket::AutostoreLootItem { slot } => {
                        map.autostore_loot_item(player_guid, slot);
                        continue;
                    }
                    wire::ClientPacket::LootMoney => {
                        map.loot_money(player_guid);
                        continue;
                    }
                    wire::ClientPacket::LootRelease { loot } => {
                        map.loot_release(player_guid, shared::ObjectGuid::from_raw(loot));
                        continue;
                    }
                    wire::ClientPacket::LootMasterGive(give) => {
                        map.loot_master_give(
                            player_guid,
                            shared::ObjectGuid::from_raw(give.loot),
                            give.slot,
                            shared::ObjectGuid::from_raw(give.receiver),
                        );
                        continue;
                    }
                    // Inventory slot moves, item use, and the cast that shares their target
                    // block. upstream: classic/src/game/Entities/ItemHandler.cpp,
                    // classic/src/game/Spells/SpellHandler.cpp.
                    //
                    // A used item or a cast may aim at a unit OR a gameobject (a key on a locked
                    // door, a mining vein); both are guids the map resolves against whichever
                    // entity they name, which is what `entity()` folds together.
                    // The whole target block reaches the map, as for `CMSG_CAST_SPELL`: an
                    // engineering bomb's clicked ground point rides the destination.
                    // upstream: classic/src/game/Spells/SpellHandler.cpp
                    // `WorldSession::HandleUseItemOpcode` (:120, `recvPacket >> targets`)
                    wire::ClientPacket::UseItem(use_item) => {
                        let point = |v: wire::Vector3d| (v.x, v.y, v.z);
                        let targets = &use_item.targets;
                        map.use_item(
                            player_guid,
                            use_item.bag,
                            use_item.slot,
                            use_item.spell_index,
                            world_core::ClientCastTargets {
                                target: targets.entity().map(shared::ObjectGuid::from_raw),
                                // A sharpening stone or poison targets an inventory item; aimed at
                                // the trade window, the item field is the trade-slot number
                                // instead. upstream: `SpellCastTargets::Update` (`if ITEM ... else
                                // if TRADE_ITEM`).
                                item_target: targets.item.map(shared::ObjectGuid::from_raw),
                                trade_item: targets.mask
                                    & wire::server::spell_targets::TARGET_FLAG_ITEM
                                    == 0
                                    && targets.mask
                                        & wire::server::spell_targets::TARGET_FLAG_TRADE_ITEM
                                        != 0,
                                source: targets.source.map(point),
                                destination: targets.destination.map(point),
                                mask: targets.mask,
                                corpse: targets.corpse.map(shared::ObjectGuid::from_raw),
                            },
                        );
                        continue;
                    }
                    // The whole target block reaches the map: the unit, the item, and the source and
                    // destination points a ground-targeted spell carries.
                    // upstream: classic/src/game/Spells/SpellHandler.cpp
                    // `WorldSession::HandleCastSpellOpcode` → classic/src/game/Spells/Spell.cpp
                    // `SpellCastTargets::read` (:237-280)
                    wire::ClientPacket::CastSpell { spell_id, targets } => {
                        let point = |v: wire::Vector3d| (v.x, v.y, v.z);
                        map.cast_spell(
                            player_guid,
                            spell_id,
                            world_core::ClientCastTargets {
                                target: targets.entity().map(shared::ObjectGuid::from_raw),
                                // Weapon buffs, poisons and enchant scrolls target an inventory
                                // item.
                                item_target: targets.item.map(shared::ObjectGuid::from_raw),
                                // `TARGET_FLAG_TRADE_ITEM` without `TARGET_FLAG_ITEM`: the item
                                // field holds a trade-slot number, not a guid. upstream:
                                // `SpellCastTargets::Update` (`if ITEM ... else if TRADE_ITEM`).
                                trade_item: targets.mask
                                    & wire::server::spell_targets::TARGET_FLAG_ITEM
                                    == 0
                                    && targets.mask
                                        & wire::server::spell_targets::TARGET_FLAG_TRADE_ITEM
                                        != 0,
                                source: targets.source.map(point),
                                destination: targets.destination.map(point),
                                mask: targets.mask,
                                corpse: targets.corpse.map(shared::ObjectGuid::from_raw),
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::OpenItem { bag, slot } => {
                        map.open_item(player_guid, bag, slot);
                        continue;
                    }
                    wire::ClientPacket::AutoEquipItem { bag, slot } => {
                        map.auto_equip_item(player_guid, bag, slot, logout.pending);
                        continue;
                    }
                    wire::ClientPacket::AutoStoreBagItem {
                        source_bag,
                        source_slot,
                        dest_bag,
                    } => {
                        map.autostore_bag_item(
                            player_guid,
                            source_bag,
                            source_slot,
                            dest_bag,
                            logout.pending,
                        );
                        continue;
                    }
                    wire::ClientPacket::SwapItem(swap) => {
                        map.swap_items(
                            player_guid,
                            (swap.source_bag, swap.source_slot),
                            (swap.dest_bag, swap.dest_slot),
                            logout.pending,
                        );
                        continue;
                    }
                    // Both ends are player-array slots, so the bag index is the array itself.
                    wire::ClientPacket::SwapInvItem {
                        source_slot,
                        dest_slot,
                    } => {
                        map.swap_items(
                            player_guid,
                            (255, source_slot),
                            (255, dest_slot),
                            logout.pending,
                        );
                        continue;
                    }
                    wire::ClientPacket::SplitItem(split) => {
                        map.split_item(
                            player_guid,
                            (split.source_bag, split.source_slot),
                            (split.dest_bag, split.dest_slot),
                            u32::from(split.count),
                        );
                        continue;
                    }
                    wire::ClientPacket::DestroyItem(destroy) => {
                        // `CanUnequipItem` refuses worn gear and bags while the logout countdown
                        // runs (`GetSession()->isLogingOut()`), which only the session knows.
                        map.destroy_item(
                            player_guid,
                            destroy.bag,
                            destroy.slot,
                            destroy.count,
                            logout.pending,
                        );
                        continue;
                    }
                    // The client picks the ammo stack its ranged weapon fires (PLAYER_AMMO_ID).
                    // upstream: WorldSession::HandleSetAmmoOpcode.
                    wire::ClientPacket::SetAmmo { item } => {
                        map.set_ammo(player_guid, item);
                        continue;
                    }
                    // The auction house. upstream:
                    // classic/src/game/AuctionHouse/AuctionHouseHandler.cpp. CMSG_AUCTION_LIST_ITEMS
                    // reaches the map through its own `auction_search` lane, migrated earlier.
                    wire::ClientPacket::AuctionHello { auctioneer } => {
                        map.auction_hello(player_guid, shared::ObjectGuid::from_raw(auctioneer));
                        continue;
                    }
                    wire::ClientPacket::AuctionSellItem(sell) => {
                        map.auction_sell(
                            player_guid,
                            shared::ObjectGuid::from_raw(sell.auctioneer),
                            shared::ObjectGuid::from_raw(sell.item),
                            sell.bid,
                            sell.buyout,
                            sell.duration,
                        );
                        continue;
                    }
                    wire::ClientPacket::AuctionPlaceBid {
                        auctioneer,
                        auction_id,
                        price,
                    } => {
                        map.auction_place_bid(
                            player_guid,
                            shared::ObjectGuid::from_raw(auctioneer),
                            auction_id,
                            price,
                        );
                        continue;
                    }
                    wire::ClientPacket::AuctionRemoveItem {
                        auctioneer,
                        auction_id,
                    } => {
                        map.auction_remove(
                            player_guid,
                            shared::ObjectGuid::from_raw(auctioneer),
                            auction_id,
                        );
                        continue;
                    }
                    // The page offset the client sends is read and, as before this migration,
                    // not yet used: both list handlers answer with the first page.
                    wire::ClientPacket::AuctionListOwnerItems { auctioneer, .. } => {
                        map.auction_list_owner(
                            player_guid,
                            shared::ObjectGuid::from_raw(auctioneer),
                        );
                        continue;
                    }
                    wire::ClientPacket::AuctionListBidderItems(list) => {
                        map.auction_list_bidder(
                            player_guid,
                            shared::ObjectGuid::from_raw(list.auctioneer),
                        );
                        continue;
                    }
                    // The questgiver panels. upstream: classic/src/game/Quests/QuestHandler.cpp.
                    wire::ClientPacket::QuestGiverStatusQuery { giver } => {
                        map.questgiver_status_query(
                            player_guid,
                            shared::ObjectGuid::from_raw(giver),
                        );
                        continue;
                    }
                    wire::ClientPacket::QuestGiverHello { giver } => {
                        map.questgiver_hello(player_guid, shared::ObjectGuid::from_raw(giver));
                        continue;
                    }
                    wire::ClientPacket::QuestGiverQueryQuest { giver, quest } => {
                        map.questgiver_query_quest(
                            player_guid,
                            shared::ObjectGuid::from_raw(giver),
                            quest,
                        );
                        continue;
                    }
                    wire::ClientPacket::QuestGiverAcceptQuest { giver, quest } => {
                        map.questgiver_accept_quest(
                            player_guid,
                            shared::ObjectGuid::from_raw(giver),
                            quest,
                        );
                        continue;
                    }
                    wire::ClientPacket::QuestGiverCompleteQuest { giver, quest } => {
                        map.questgiver_complete_quest(
                            player_guid,
                            shared::ObjectGuid::from_raw(giver),
                            quest,
                        );
                        continue;
                    }
                    wire::ClientPacket::QuestGiverRequestReward { giver, quest } => {
                        map.questgiver_request_reward(
                            player_guid,
                            shared::ObjectGuid::from_raw(giver),
                            quest,
                        );
                        continue;
                    }
                    wire::ClientPacket::QuestGiverChooseReward {
                        giver,
                        quest,
                        reward,
                    } => {
                        map.questgiver_choose_reward(
                            player_guid,
                            shared::ObjectGuid::from_raw(giver),
                            quest,
                            reward,
                        );
                        continue;
                    }
                    // The party/raid family. Party opcodes are world-scoped (members span maps),
                    // so they route to the world registry like whispers and channels. upstream:
                    // classic/src/game/Groups/GroupHandler.cpp.
                    wire::ClientPacket::GroupInvite { name } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::Invite { target_name: name },
                        );
                        continue;
                    }
                    wire::ClientPacket::GroupAccept => {
                        world.group(player_guid, world_core::world::GroupRequest::Accept);
                        continue;
                    }
                    wire::ClientPacket::GroupDecline => {
                        world.group(player_guid, world_core::world::GroupRequest::Decline);
                        continue;
                    }
                    wire::ClientPacket::GroupDisband => {
                        world.group(player_guid, world_core::world::GroupRequest::Leave);
                        continue;
                    }
                    wire::ClientPacket::GroupRaidConvert => {
                        world.group(player_guid, world_core::world::GroupRequest::ConvertToRaid);
                        continue;
                    }
                    wire::ClientPacket::GroupUninvite { name } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::KickByName { name },
                        );
                        continue;
                    }
                    wire::ClientPacket::GroupUninviteGuid { target } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::Kick {
                                target: shared::ObjectGuid::from_raw(target),
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::GroupSetLeader { target } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::SetLeader {
                                target: shared::ObjectGuid::from_raw(target),
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::RequestPartyMemberStats { target } => {
                        world.request_party_member_stats(
                            player_guid,
                            shared::ObjectGuid::from_raw(target),
                        );
                        continue;
                    }
                    wire::ClientPacket::LootMethod(change) => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::SetLootMethod {
                                method: change.method,
                                master: shared::ObjectGuid::from_raw(change.master),
                                threshold: change.threshold,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::GroupChangeSubGroup { name, subgroup } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::ChangeSubgroup { name, subgroup },
                        );
                        continue;
                    }
                    wire::ClientPacket::GroupSwapSubGroup { first, second } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::SwapSubgroup {
                                name1: first,
                                name2: second,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::GroupAssistantLeader { target, assistant } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::SetAssistant {
                                target: shared::ObjectGuid::from_raw(target),
                                assistant,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::MinimapPing { x, y } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::MinimapPing { x, y },
                        );
                        continue;
                    }
                    wire::ClientPacket::RandomRoll { minimum, maximum } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::RandomRoll { minimum, maximum },
                        );
                        continue;
                    }
                    // The `0xFF` query carries no guid at all, so a null one is the right stand-in
                    // — `fan_raid_target` branches on the index before ever reading it.
                    wire::ClientPacket::RaidTargetUpdate { index, target } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::RaidTarget {
                                index,
                                target: target
                                    .map(shared::ObjectGuid::from_raw)
                                    .unwrap_or_default(),
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::RaidReadyCheck { answer } => {
                        world.group(
                            player_guid,
                            world_core::world::GroupRequest::ReadyCheck { answer },
                        );
                        continue;
                    }
                    // CMSG_PING is intercepted earlier in this same select! loop (the over-speed
                    // guard can end the session, and the loop owns the per-connection
                    // PingFilter), so it never reaches this dispatch and stays on the typed path.
                    wire::ClientPacket::QueryTime => {
                        map.query_time(player_guid);
                        continue;
                    }
                    // upstream: WorldSession::HandlePetNameQueryOpcode.
                    wire::ClientPacket::PetNameQuery { pet_number, pet } => {
                        map.pet_name_query(player_guid, pet_number, shared::ObjectGuid::from_raw(pet));
                        continue;
                    }
                    wire::ClientPacket::SaveGuildEmblem(save) => {
                        map.save_guild_emblem(
                            player_guid,
                            shared::ObjectGuid::from_raw(save.vendor),
                            [
                                save.emblem_style,
                                save.emblem_color,
                                save.border_style,
                                save.border_color,
                                save.background_color,
                            ],
                        );
                        continue;
                    }
                    // Gameobject use, and the hand-serialized reply to its template query
                    // (a crate wire bug: the GO data words). upstream:
                    // classic/src/game/Spells/SpellHandler.cpp `HandleGameObjectUseOpcode` /
                    // classic/src/game/Entities/QueryHandler.cpp `HandleGameObjectQueryOpcode`.
                    wire::ClientPacket::GameObjectUse { object } => {
                        map.gameobject_use(player_guid, shared::ObjectGuid::from_raw(object));
                        continue;
                    }
                    wire::ClientPacket::GameObjectQuery { entry, .. } => {
                        let (opcode, body) =
                            crate::query::gameobject_response(pool, entry, locale).await?;
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    // The quest log and quest sharing. upstream:
                    // classic/src/game/Quests/QuestHandler.cpp.
                    //
                    // The typed crate's quest faction fields are four bytes short — bug #8 —
                    // which truncates titles client-side; see `wire::server::quest_query`.
                    wire::ClientPacket::QuestQuery { quest_id } => {
                        if let Some((opcode, body)) =
                            crate::query::quest_response(
                                pool,
                                quest_id,
                                locale,
                                config.rate.drop.money,
                            )
                            .await?
                        {
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                        }
                        continue;
                    }
                    // Escaping out of a quest dialog. The reference's whole handler is
                    // `_player->GetPlayerMenu()->CloseGossip()`, and `PlayerMenu::CloseGossip` is
                    // one empty-bodied `SMSG_GOSSIP_COMPLETE` to the requesting session — it does
                    // *not* clear the menu (`ClearMenus` runs only from `~PlayerMenu`), so neither
                    // do we. upstream: `HandleQuestgiverCancel` / `PlayerMenu::CloseGossip`.
                    wire::ClientPacket::QuestGiverCancel => {
                        write_raw_reply(writer, encrypter, SMSG_GOSSIP_COMPLETE, &[]).await?;
                        continue;
                    }
                    wire::ClientPacket::PushQuestToParty { quest_id } => {
                        map.push_quest_to_party(player_guid, quest_id);
                        continue;
                    }
                    wire::ClientPacket::QuestLogRemoveQuest { slot } => {
                        map.questlog_remove_quest(player_guid, slot);
                        continue;
                    }
                    // The slot gate (distinct, both under `MAX_QUEST_LOG_SIZE`) lives with the swap
                    // it guards, because that is the state the reference's `return` protects.
                    // upstream: `HandleQuestLogSwapQuest`.
                    wire::ClientPacket::QuestLogSwapQuest { first, second } => {
                        map.questlog_swap_quest(player_guid, first, second);
                        continue;
                    }
                    // The Accept button on a groupmate's `QUEST_FLAGS_PARTY_ACCEPT` confirmation
                    // box. Every input the handler needs (the quest flag, the divider, party
                    // membership) is map state. upstream: `HandleQuestConfirmAccept`.
                    wire::ClientPacket::QuestConfirmAccept { quest_id } => {
                        map.quest_confirm_accept(player_guid, quest_id);
                        continue;
                    }
                    // GM help tickets (player-facing CRUD; GM-side resolution needs the admin
                    // interface). upstream: classic/src/game/GMTickets/GMTicketHandler.cpp.
                    wire::ClientPacket::GmTicketSystemStatus => {
                        let (opcode, body) = wire::server::gm_ticket::system_status(
                            world.ticket_queue_open().await,
                        );
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    wire::ClientPacket::GmTicketGetTicket => {
                        // A closed queue answers the default "no ticket" status without reading
                        // the database — the client must not be shown a ticket it cannot act on.
                        // upstream: `HandleGMTicketGetTicketOpcode`'s
                        // `if (sTicketMgr.GetSystemStatus() != GMTICKET_QUEUE_STATUS_ENABLED)
                        // return SendGMTicketResult(SMSG_GMTICKET_GETTICKET, GMTICKET_STATUS_DEFAULT);`
                        let (opcode, body) = if world.ticket_queue_open().await {
                            crate::gmticket::get_ticket(pool, player_guid.counter()).await?
                        } else {
                            wire::server::gm_ticket::ticket_status(
                                wire::server::gm_ticket::STATUS_DEFAULT,
                            )
                        };
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    wire::ClientPacket::GmTicketCreate(create) => {
                        // A closed queue or a squelch within 5s of the last successful ticket
                        // action → CREATE_ERROR, no DB work. Both are the same upstream early
                        // return — `if (sTicketMgr.GetSystemStatus() != GMTICKET_QUEUE_STATUS_ENABLED
                        // || !m_ticketSquelchTimer.Passed())` — which runs *before*
                        // CheckChatMessage, so it never kicks.
                        let outcome = if !world.ticket_queue_open().await
                            || gm_ticket_squelch
                                .is_some_and(|until| std::time::Instant::now() < until)
                        {
                            crate::gmticket::TicketOutcome {
                                code: wire::server::gm_ticket::RESPONSE_CREATE_ERROR,
                                kick: false,
                            }
                        } else {
                            crate::gmticket::create_ticket(
                                pool,
                                player_guid.counter(),
                                create.category,
                                create.map_id,
                                create.position.0,
                                create.position.1,
                                create.position.2,
                                &create.message,
                            )
                            .await?
                        };
                        // Any non-error outcome (SUCCESS or ALREADY_EXIST) re-arms the 5s squelch.
                        if outcome.code != wire::server::gm_ticket::RESPONSE_CREATE_ERROR {
                            gm_ticket_squelch = Some(
                                std::time::Instant::now() + std::time::Duration::from_secs(5),
                            );
                        }
                        let (opcode, body) =
                            wire::server::gm_ticket::create_result(outcome.code);
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        // `CheckChatMessage` kicks *and* sends the error code: the reply above is
                        // the reference's `SendGMTicketResult`, this is its `KickPlayer()`, whose
                        // `LogoutPlayer` tail closes the socket (`m_kickSession`).
                        // upstream: classic/src/game/Chat/ChatHandler.cpp
                        // `WorldSession::CheckChatMessage`
                        if outcome.kick {
                            return Ok(InWorldExit::Disconnected);
                        }
                        continue;
                    }
                    wire::ClientPacket::GmTicketUpdateText { message } => {
                        // A closed queue or a squelch within 5s of the last successful ticket
                        // action → UPDATE_ERROR. upstream: `HandleGMTicketUpdateTextOpcode`'s
                        // combined status/squelch early return.
                        let outcome = if !world.ticket_queue_open().await
                            || gm_ticket_squelch
                                .is_some_and(|until| std::time::Instant::now() < until)
                        {
                            crate::gmticket::TicketOutcome {
                                code: wire::server::gm_ticket::RESPONSE_UPDATE_ERROR,
                                kick: false,
                            }
                        } else {
                            crate::gmticket::update_ticket(
                                pool,
                                player_guid.counter(),
                                &message,
                            )
                            .await?
                        };
                        // Only a successful update re-arms the squelch.
                        if outcome.code == wire::server::gm_ticket::RESPONSE_UPDATE_SUCCESS {
                            gm_ticket_squelch = Some(
                                std::time::Instant::now() + std::time::Duration::from_secs(5),
                            );
                        }
                        let (opcode, body) =
                            wire::server::gm_ticket::update_result(outcome.code);
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        // The over-long body kicks after the reply, as on create.
                        if outcome.kick {
                            return Ok(InWorldExit::Disconnected);
                        }
                        continue;
                    }
                    // The melee handshake. `map.attack` does the reference's own
                    // `IsUnit()` / `GetMap()->GetUnit()` / `CanAttackNow` gauntlet on the guid;
                    // the wire layer only carries the number.
                    // upstream: classic/src/game/Combat/CombatHandler.cpp
                    // `WorldSession::HandleAttackSwingOpcode` (:26-57).
                    wire::ClientPacket::AttackSwing { victim } => {
                        map.attack(player_guid, shared::ObjectGuid::from_raw(victim));
                        continue;
                    }
                    wire::ClientPacket::AttackStop => {
                        map.attack_stop(player_guid);
                        continue;
                    }
                    wire::ClientPacket::GmTicketDeleteTicket => {
                        // A closed queue refuses the abandon outright rather than closing the row.
                        // upstream: `HandleGMTicketDeleteTicketOpcode`'s
                        // `if (sTicketMgr.GetSystemStatus() != GMTICKET_QUEUE_STATUS_ENABLED)
                        // return SendGMTicketResult(SMSG_GMTICKET_DELETETICKET,
                        // GMTICKET_RESPONSE_NOT_EXIST);`
                        let (opcode, body) = if world.ticket_queue_open().await {
                            crate::gmticket::delete_ticket(pool, player_guid.counter()).await?
                        } else {
                            wire::server::gm_ticket::delete_result(
                                wire::server::gm_ticket::RESPONSE_NOT_EXIST,
                            )
                        };
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    // The post-resolution satisfaction survey. Parsed so the frame is validated
                    // and then dropped: the survey is only shown after
                    // `SMSG_GM_TICKET_STATUS_UPDATE` with status 3, which needs the GM-side
                    // resolution machinery this port does not have, so nothing can arrive here
                    // from a stock client. upstream: `HandleGMSurveySubmitOpcode`, whose own
                    // squelched path is `read_skip(size)` and return.
                    wire::ClientPacket::GmSurveySubmit(survey) => {
                        tracing::debug!(
                            survey_id = survey.survey_id,
                            answers = survey.answers.len(),
                            "dropping a GM survey: no ticket-resolution machinery to attach it to"
                        );
                        continue;
                    }
                    // The battleground family. upstream:
                    // classic/src/game/BattleGround/BattleGroundHandler.cpp.
                    wire::ClientPacket::BattlemasterHello { battlemaster } => {
                        map.battlemaster_hello(
                            player_guid,
                            shared::ObjectGuid::from_raw(battlemaster),
                        );
                        continue;
                    }
                    wire::ClientPacket::BattlemasterJoin(join) => {
                        // Solo-join Deserter gate. Join-as-group deliberately proceeds to the
                        // world registry, which asks every member's owning map and reports the
                        // group-specific LANG_BG_GROUP_MEMBER_DESERTER refusal in
                        // Group::CanJoinBattleGroundQueue order. `join_as_group` is the raw byte
                        // and upstream tests it for truth, so any non-zero value joins as a group.
                        // An unknown battleground map, or a guid that is not a battlemaster
                        // creature on the player's map, is dropped silently before anything else.
                        // upstream: `WorldSession::HandleBattlemasterJoinOpcode` (the
                        // `BATTLEGROUND_TYPE_NONE` return, then `GetMap()->GetCreature(guid)` +
                        // `isBattleMaster()`) +
                        // classic/src/game/Groups/Group.cpp `Group::CanJoinBattleGroundQueue`.
                        let Some(bg_type) =
                            world_core::bg::BattlegroundType::from_map_id(join.map_id)
                        else {
                            continue;
                        };
                        if !map
                            .battlemaster_join_gate(shared::ObjectGuid::from_raw(join.battlemaster))
                            .await
                        {
                            continue;
                        }
                        if join.join_as_group == 0
                            && map.battleground_deserter(player_guid).await
                        {
                            let (opcode, body) = wire::server::bg::group_joined_battleground(
                                wire::server::bg::BG_GROUP_JOIN_STATUS_DESERTERS,
                            );
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                            continue;
                        }
                        world.battleground(
                            player_guid,
                            world_core::bg::BgRequest::Join {
                                bg_type,
                                as_group: join.join_as_group != 0,
                                client_instance_id: join.instance_id,
                            },
                        );
                        continue;
                    }
                    wire::ClientPacket::BattlefieldList { map_id } => {
                        map.battlefield_list(player_guid, map_id);
                        continue;
                    }
                    wire::ClientPacket::BattlefieldStatusRequest => {
                        world.battleground(player_guid, world_core::bg::BgRequest::StatusPoll);
                        continue;
                    }
                    wire::ClientPacket::BattlefieldPort { map_id, action } => {
                        // upstream refuses any action but 0 or 1 before it looks at anything else
                        // (`sLog.outError("BattlegroundHandler: invalid action (%u) received.")`),
                        // which is why the action rides in as a raw byte rather than an enum that
                        // could not carry the bad value to be refused.
                        if action != 0 && action != 1 {
                            tracing::warn!(action, "battlefield port: invalid action");
                            continue;
                        }
                        let accept = action == 1;
                        if accept && map.battleground_deserter(player_guid).await {
                            let (opcode, body) = wire::server::bg::group_joined_battleground(
                                wire::server::bg::BG_GROUP_JOIN_STATUS_DESERTERS,
                            );
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                            continue;
                        }
                        if let Some(bg_type) =
                            world_core::bg::BattlegroundType::from_map_id(map_id)
                        {
                            world.battleground(
                                player_guid,
                                world_core::bg::BgRequest::Port { bg_type, accept },
                            );
                        }
                        continue;
                    }
                    wire::ClientPacket::LeaveBattlefield { map_id } => {
                        map.leave_battleground(player_guid, map_id);
                        continue;
                    }
                    wire::ClientPacket::PvpLogDataRequest => {
                        map.request_pvp_log_data(player_guid);
                        continue;
                    }
                    wire::ClientPacket::BattlegroundPlayerPositionsRequest => {
                        map.battleground_player_positions(player_guid);
                        continue;
                    }
                    wire::ClientPacket::AreaSpiritHealerQuery { healer } => {
                        map.area_spirit_healer_query(
                            player_guid,
                            shared::ObjectGuid::from_raw(healer),
                        );
                        continue;
                    }
                    wire::ClientPacket::AreaSpiritHealerQueue { healer } => {
                        map.area_spirit_healer_queue(
                            player_guid,
                            shared::ObjectGuid::from_raw(healer),
                        );
                        continue;
                    }
                    wire::ClientPacket::TabardVendorActivate { guid } => {
                        map.tabard_vendor_activate(player_guid, shared::ObjectGuid::from_raw(guid));
                        continue;
                    }
                    wire::ClientPacket::TalentWipeConfirm { guid } => {
                        map.talent_wipe_confirm(player_guid, shared::ObjectGuid::from_raw(guid));
                        continue;
                    }
                    // A book/scroll/letter's page chain (one response per page). The 12-byte form
                    // the client sends for an item fails the typed crate's 4-byte size assertion,
                    // so the wire layer reads the id itself. Hand-serialized and multi-packet.
                    // upstream: HandlePageTextQueryOpcode.
                    wire::ClientPacket::PageTextQuery { page_id } => {
                        for (opcode, body) in
                            crate::query::page_text_responses(pool, page_id, locale).await?
                        {
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                        }
                        continue;
                    }
                    // The client toggles Auto Shot / wand Shoot off (or stops it to start
                    // meleeing). upstream: HandleCancelAutoRepeatSpellOpcode -> InterruptSpell.
                    wire::ClientPacket::CancelAutoRepeatSpell => {
                        map.cancel_auto_repeat(player_guid);
                        continue;
                    }
                    // The Accept button on the Soulstone / Reincarnation release popup. The spell
                    // to cast is the `PLAYER_SELF_RES_SPELL` the map armed at death.
                    // upstream: classic/src/game/Spells/SpellHandler.cpp
                    // `WorldSession::HandleSelfResOpcode`
                    wire::ClientPacket::SelfRes => {
                        map.self_res(player_guid);
                        continue;
                    }
                    // The tutorial bits are account-scoped and never touch the map task.
                    // upstream: `WorldSession::HandleTutorialClearOpcode` / `ResetOpcode`.
                    wire::ClientPacket::TutorialClear => {
                        *tutorials = [u32::MAX; 8];
                        persist_tutorials(pool, account_id, *tutorials);
                        continue;
                    }
                    wire::ClientPacket::TutorialReset => {
                        *tutorials = [0; 8];
                        persist_tutorials(pool, account_id, *tutorials);
                        continue;
                    }
                    // Both are TOGGLES upstream, not "set to what I say": the handler flips
                    // `PLAYER_FLAGS_HIDE_HELM` / `_HIDE_CLOAK` with no value in the packet.
                    // upstream: HandleShowingHelmOpcode / HandleShowingCloakOpcode.
                    wire::ClientPacket::ToggleHelm => {
                        map.toggle_helm(player_guid);
                        continue;
                    }
                    wire::ClientPacket::ToggleCloak => {
                        map.toggle_cloak(player_guid);
                        continue;
                    }
                    // Sent when the cinematic actually BEGAN, despite the opcode's name: the
                    // camera follow starts, an invisible remote-sight object is flown along the
                    // cinematic's camera path with the player's view bound to it, so the world
                    // streams in around the camera rather than around the player's body. The movie
                    // itself is rendered client-side either way.
                    // upstream: HandleNextCinematicCamera -> Player::StartCinematic.
                    wire::ClientPacket::NextCinematicCamera => {
                        map.start_cinematic(player_guid);
                        continue;
                    }
                    // The cinematic finished or was skipped: release the remote-sight view and
                    // remove its object.
                    // upstream: HandleCompleteCinematic -> Player::StopCinematic.
                    wire::ClientPacket::CompleteCinematic => {
                        map.stop_cinematic(player_guid);
                        continue;
                    }
                    // `/played`. upstream: HandlePlayedTime.
                    wire::ClientPacket::PlayedTime => {
                        map.played_time(player_guid);
                        continue;
                    }
                    // Resets the GROUP's instances when the sender leads it, and only its own
                    // otherwise — which is why this is world-scoped, not map-scoped.
                    // upstream: HandleResetInstancesOpcode.
                    wire::ClientPacket::ResetInstances => {
                        world.reset_instances(player_guid);
                        continue;
                    }
                    // upstream: WorldSession::HandleRequestPetInfoOpcode.
                    wire::ClientPacket::RequestPetInfo => {
                        map.request_pet_info(player_guid);
                        continue;
                    }
                    // The character screen's saved-instance list; the client asks every time that
                    // screen opens. upstream: HandleRequestRaidInfoOpcode -> Player::SendRaidInfo.
                    wire::ClientPacket::RequestRaidInfo => {
                        map.request_raid_info(player_guid);
                        continue;
                    }
                    // The mount-special key; the map broadcasts SMSG_MOUNTSPECIAL_ANIM to the
                    // observers around the player.
                    // upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
                    // `WorldSession::HandleMountSpecialAnimOpcode`
                    wire::ClientPacket::MountSpecialAnim => {
                        map.mount_special_anim(player_guid);
                        continue;
                    }
                    // The client finished the loading screen of a far teleport: re-send the
                    // pre-add packet set for the new map and enter it. upstream:
                    // WorldSession::HandleMoveWorldportAckOpcode (unexpected acks are ignored).
                    wire::ClientPacket::MoveWorldportAck => {
                        let Some(player) = staged_transfer.take() else {
                            // The ack outran the staged player; the transfer arm completes it.
                            worldport_acked = true;
                            continue;
                        };
                        map_id = player.position.map;
                        zone_id = player.position.zone;
                        let Some(new_map) =
                            complete_worldport(writer, encrypter, world, session_tx, dbc, *tutorials, player).await?
                        else {
                            return Ok(InWorldExit::Disconnected);
                        };
                        *map = new_map;
                        // The countdown is session state and survives the worldport; the new map
                        // has to learn it. upstream: `WorldSession::isLogingOut`.
                        if logout.pending {
                            map.set_logging_out(player_guid, true);
                        }
                        continue;
                    }
                    // The player walked into an area trigger. The id is only a hint: the map
                    // checks it against `AreaTrigger.dbc` and the player's distance from it.
                    // upstream: HandleAreaTriggerOpcode.
                    wire::ClientPacket::AreaTrigger { trigger_id } => {
                        map.area_trigger(player_guid, trigger_id);
                        continue;
                    }
                    // A BIT INDEX, not a mask; a word index of 8 or more is dropped, matching the
                    // reference's `if (wInt >= 8) return`.
                    // upstream: HandleTutorialFlagOpcode.
                    wire::ClientPacket::TutorialFlag { flag } => {
                        let word_index = (flag / 32) as usize;
                        if let Some(slot) = tutorials.get_mut(word_index) {
                            *slot |= 1 << (flag % 32);
                            persist_tutorials(pool, account_id, *tutorials);
                        }
                        continue;
                    }
                    // upstream: HandleStandStateChangeOpcode.
                    wire::ClientPacket::StandStateChange { animation_state } => {
                        map.stand_state_change(player_guid, animation_state);
                        continue;
                    }
                    // The client's own hardcoded wave/none animation — a different opcode from
                    // CMSG_TEXT_EMOTE, and the only emote path that breaks
                    // AURA_INTERRUPT_FLAG_ANIM_CANCELS.
                    // upstream: classic/src/game/Chat/ChatHandler.cpp
                    // `WorldSession::HandleEmoteOpcode`
                    wire::ClientPacket::Emote { emote } => {
                        map.emote(player_guid, emote);
                        continue;
                    }
                    // upstream: HandleInspectOpcode.
                    wire::ClientPacket::Inspect { target } => {
                        map.inspect(player_guid, shared::ObjectGuid::from_raw(target));
                        continue;
                    }
                    // The interrupt is SCOPED to the named spell: a stale cancel naming an
                    // already-replaced cast stops nothing.
                    // upstream: WorldSession::HandleCancelCastOpcode.
                    wire::ClientPacket::CancelCast { spell } => {
                        map.cancel_cast(player_guid, spell);
                        continue;
                    }
                    // Sets only the target field + the reputation-pane visibility. `0` clears it.
                    // upstream: HandleSetSelectionOpcode.
                    wire::ClientPacket::SetSelection { target } => {
                        map.set_selection(player_guid, shared::ObjectGuid::from_raw(target));
                        continue;
                    }
                    // upstream: HandleSetSheathedOpcode.
                    wire::ClientPacket::SetSheathed { sheathed } => {
                        map.set_sheathed(player_guid, sheathed);
                        continue;
                    }
                    // upstream: HandleZoneUpdateOpcode.
                    wire::ClientPacket::ZoneUpdate { zone } => {
                        map.zone_update(player_guid, zone);
                        continue;
                    }
                    // upstream: WorldSession::HandleUnlearnSkillOpcode.
                    wire::ClientPacket::UnlearnSkill { skill } => {
                        map.unlearn_skill(player_guid, skill);
                        continue;
                    }
                    // The client wants one of its stored blobs back. Recompress it and reply
                    // SMSG_UPDATE_ACCOUNT_DATA. upstream: HandleRequestAccountData.
                    wire::ClientPacket::RequestAccountData { data_type } => {
                        let reply = crate::accountdata::request_reply(
                            pool,
                            account_id,
                            player_guid,
                            data_type,
                        )
                        .await;
                        if let Some((opcode, body)) = reply {
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                        }
                        continue;
                    }
                    // The guid in the body is the WHISPERER — the session that receives the notice
                    // — and the notice names this session's player, the one doing the ignoring.
                    // upstream: classic/src/game/Chat/ChatHandler.cpp
                    // `WorldSession::HandleChatIgnoredOpcode`
                    wire::ClientPacket::ChatIgnored { whisperer } => {
                        map.chat_ignored(player_guid, shared::ObjectGuid::from_raw(whisperer));
                        continue;
                    }
                    // upstream: WorldSession::HandleLearnTalentOpcode -> Player::LearnTalent.
                    wire::ClientPacket::LearnTalent {
                        talent,
                        requested_rank,
                    } => {
                        map.learn_talent(player_guid, talent, requested_rank);
                        continue;
                    }
                    // The far-sight camera. `1` binds it to the armed object, anything else
                    // releases — the reference switches on the byte and ignores the rest.
                    // upstream: HandleFarSightOpcode.
                    wire::ClientPacket::FarSight { operation } => {
                        map.far_sight(player_guid, operation == 1);
                        continue;
                    }
                    // Meeting-stone LFG. JOIN goes through the map (it owns the stone GO + its
                    // area); LEAVE/INFO need only the world-owned queue/group state.
                    // upstream: the LFGHandler opcodes.
                    wire::ClientPacket::MeetingStoneJoin { stone } => {
                        map.meetingstone_join(player_guid, shared::ObjectGuid::from_raw(stone));
                        continue;
                    }
                    wire::ClientPacket::MeetingStoneLeave => {
                        world.meetingstone(player_guid, MeetingStoneRequest::Leave);
                        continue;
                    }
                    wire::ClientPacket::MeetingStoneInfo => {
                        world.meetingstone(player_guid, MeetingStoneRequest::Info);
                        continue;
                    }
                    // upstream: HandleSetActionBarTogglesOpcode.
                    wire::ClientPacket::SetActionBarToggles { action_bar } => {
                        map.set_action_bar_toggles(player_guid, action_bar);
                        continue;
                    }
                    // upstream: HandleInspectHonorStatsOpcode.
                    wire::ClientPacket::InspectHonorStats { target } => {
                        map.inspect_honor_stats(player_guid, shared::ObjectGuid::from_raw(target));
                        continue;
                    }
                    // The name lookup for an uncached item (mail/AH).
                    // upstream: HandleItemNameQueryOpcode.
                    wire::ClientPacket::ItemNameQuery { entry } => {
                        if let Some((opcode, body)) =
                            crate::query::item_name_response(pool, entry, locale).await?
                        {
                            write_raw_reply(writer, encrypter, opcode, &body).await?;
                        }
                        continue;
                    }
                    // Hand-serialized: the response's class/subclass field uses a complete enum the
                    // typed crate lacks (a missing pair otherwise fails the write and drops the
                    // connection). upstream: WorldSession::HandleItemQuerySingleOpcode.
                    wire::ClientPacket::ItemQuerySingle { entry } => {
                        let body = crate::query::item_response(pool, entry, locale).await?;
                        write_raw_reply(
                            writer,
                            encrypter,
                            SMSG_ITEM_QUERY_SINGLE_RESPONSE_OPCODE,
                            &body,
                        )
                        .await?;
                        continue;
                    }
                    // upstream: WorldSession::HandleCreatureQueryOpcode. The guid the client sends
                    // alongside the entry is read and never used, upstream and here.
                    wire::ClientPacket::CreatureQuery { entry, .. } => {
                        let (opcode, body) =
                            crate::query::creature_response(pool, entry, locale).await?;
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    // An admin asks for the account behind an online character. Needs async DB
                    // (realm.account) + the cross-map name directory, so it is answered here.
                    // upstream: WorldSession::HandleWhoisOpcode.
                    wire::ClientPacket::Whois { character } => {
                        handle_whois(writer, encrypter, world, pool, security_level, &character)
                            .await?;
                        continue;
                    }
                    // The same-map teleport acknowledgement. The guid, counter and clock the client
                    // sends are parsed and none is acted on — upstream logs them and moves on.
                    // upstream: WorldSession::HandleMoveTeleportAckOpcode.
                    wire::ClientPacket::MoveTeleportAck { .. } => {
                        map.teleport_ack(player_guid);
                        continue;
                    }
                    // upstream: WorldSession::HandleReadItemOpcode.
                    wire::ClientPacket::ReadItem { bag, slot } => {
                        map.read_item(player_guid, bag, slot);
                        continue;
                    }
                    // PAPER first, then the item being wrapped.
                    // upstream: WorldSession::HandleWrapItemOpcode.
                    wire::ClientPacket::WrapItem {
                        gift_bag,
                        gift_slot,
                        item_bag,
                        item_slot,
                    } => {
                        map.wrap_item(player_guid, gift_bag, gift_slot, item_bag, item_slot);
                        continue;
                    }
                    // upstream: WorldSession::HandleAutoEquipItemSlotOpcode.
                    wire::ClientPacket::AutoEquipItemSlot {
                        item,
                        destination_slot,
                    } => {
                        map.auto_equip_item_slot(
                            player_guid,
                            shared::ObjectGuid::from_raw(item),
                            destination_slot,
                        );
                        continue;
                    }
                    // The wire packs a 24-bit action with the type in the top byte; the split is
                    // the reference's own `ACTION_BUTTON_ACTION` / `ACTION_BUTTON_TYPE`, done here
                    // rather than on the network path.
                    // upstream: classic/src/game/Entities/Player.h:157-158.
                    wire::ClientPacket::SetActionButton {
                        button,
                        packed_data,
                    } => {
                        let action = packed_data & 0x00FF_FFFF;
                        let action_type = u8::try_from(packed_data >> 24).unwrap_or(0);
                        map.set_action_button(player_guid, button, action, action_type);
                        continue;
                    }
                    // upstream: WorldSession::HandleStableSwapPet.
                    wire::ClientPacket::StableSwapPet {
                        stable_master,
                        pet_number,
                    } => {
                        map.stable_swap_pet(
                            player_guid,
                            shared::ObjectGuid::from_raw(stable_master),
                            pet_number,
                        );
                        continue;
                    }
                    // The client's clock jumped; the map relays MSG_MOVE_TIME_SKIPPED (0x0319 —
                    // not this inbound opcode) to everyone around the mover except the sender. The
                    // 8-byte guid here is plain, not packed, matching `recv_data >> guid`.
                    // upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
                    // `WorldSession::HandleMoveTimeSkippedOpcode`
                    wire::ClientPacket::MoveTimeSkipped { mover, skipped_ms } => {
                        map.move_time_skipped(
                            player_guid,
                            shared::ObjectGuid::from_raw(mover),
                            skipped_ms,
                        );
                        continue;
                    }
                    // The client's half of the mover handshake. The agreement check needs the
                    // port's possess state, which only the map holds, so the comparison is made
                    // there rather than here.
                    // upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
                    // `WorldSession::HandleSetActiveMoverOpcode`
                    wire::ClientPacket::SetActiveMover { mover } => {
                        map.set_active_mover(player_guid, shared::ObjectGuid::from_raw(mover));
                        continue;
                    }
                    // upstream: WorldSession::HandleSummonResponseOpcode.
                    wire::ClientPacket::SummonResponse { summoner } => {
                        map.summon_response(
                            player_guid,
                            shared::ObjectGuid::from_raw(summoner),
                        );
                        continue;
                    }
                    // upstream: WorldSession::HandleRepopRequestOpcode.
                    wire::ClientPacket::RepopRequest => {
                        map.repop(player_guid);
                        continue;
                    }
                    // The in-client `worldport`/`.console worldport` command. The map task enforces
                    // the taxi-flying guard and the admin-tier gate, then teleports (same-map
                    // relocation or cross-map far transfer).
                    // upstream: WorldSession::HandleWorldTeleportOpcode.
                    wire::ClientPacket::WorldTeleport {
                        map: destination,
                        x,
                        y,
                        z,
                        orientation,
                    } => {
                        map.world_teleport(
                            player_guid,
                            security_level,
                            destination,
                            x,
                            y,
                            z,
                            orientation,
                        );
                        continue;
                    }
                    // The in-client bug/suggestion form. `suggestion` is compared against
                    // zero and nothing else, exactly as the reference does.
                    // upstream: WorldSession::HandleBugOpcode.
                    wire::ClientPacket::Bug {
                        suggestion,
                        content,
                        bug_type,
                    } => {
                        map.bug_report(player_guid, suggestion != 0, bug_type, content);
                        continue;
                    }
                    // upstream: WorldSession::HandlePetCastSpellOpcode.
                    wire::ClientPacket::PetCastSpell {
                        pet,
                        spell_id,
                        targets,
                    } => {
                        let target = targets
                            .unit
                            .map_or(shared::ObjectGuid::EMPTY, shared::ObjectGuid::from_raw);
                        map.pet_cast_spell(
                            player_guid,
                            shared::ObjectGuid::from_raw(pet),
                            spell_id,
                            target,
                        );
                        continue;
                    }
                    // Every line of chat. The mute and flood gates run first because upstream's
                    // `CanSpeak`/`UpdateSpeakTime` pair sits at the top of the handler, before the
                    // type switch — and both are exempt for AFK/DND, which are auto-responder
                    // toggles rather than speech.
                    // upstream: classic/src/game/Chat/ChatHandler.cpp
                    // `WorldSession::HandleMessagechatOpcode` (:157-167).
                    wire::ClientPacket::MessageChat(chat) => {
                        if is_flood_controlled_chat(chat.chat_type, chat.language) {
                            let now = std::time::Instant::now();
                            if let Some(notice) = speech_refusal(
                                mute_until,
                                &flood,
                                jiff::Timestamp::now().as_second(),
                                now,
                            ) {
                                write_notification(writer, encrypter, &notice).await?;
                                continue;
                            }
                            if security_level == 0 {
                                flood.record(now, &config.chat);
                            }
                        }
                        handle_chat(&chat, map, world, player_guid, security_level);
                        continue;
                    }
                    // The character-select frames. `run_session` answers these before the
                    // player is in the world; a client that sends one here is out of sequence, so
                    // it is logged rather than acted on. Named explicitly rather than swept into a
                    // catch-all, so a genuinely new variant still fails to compile.
                    // Over-speed ping guard (GMs exempt). The streak/last-ping clock is the
                    // same `PingFilter` used during character select — it spans the whole
                    // connection. On a kick the in-world phase ends like a disconnect (the caller
                    // drains the map and persists); otherwise the pong rides the session channel
                    // via `map.ping`. upstream: `WorldSocket::HandlePing` (returning false closes
                    // the socket); `SetLatency` records the reported round-trip.
                    wire::ClientPacket::Ping {
                        sequence_id,
                        latency,
                    } => {
                        if security_level == 0
                            && ping_filter.record(
                                std::time::Instant::now(),
                                latency,
                                config.server.max_overspeed_pings,
                            )
                        {
                            tracing::warn!(account_id, "kicking session for over-speed pings");
                            return Ok(InWorldExit::Disconnected);
                        }
                        // upstream: `WorldSocket::HandlePing` → `ResetClientTimeDelay()` (:620)
                        client_time.reset();
                        map.ping(player_guid, sequence_id);
                        continue;
                    }
                    // A login from a session already in the world is refused: `CHAR_LOGIN_FAILED`
                    // for a character in the world (its own included), else
                    // `CHAR_LOGIN_DUPLICATE_CHARACTER`. upstream: classic/src/game/Entities/
                    // CharacterHandler.cpp `WorldSession::HandlePlayerLoginOpcode` (`if (_player)`)
                    wire::ClientPacket::PlayerLogin { character } => {
                        let requested = shared::ObjectGuid::from_raw(character);
                        let in_world =
                            requested == player_guid || world.is_online(requested).await;
                        let (opcode, body) = wire::server::login_session::character_login_failed(
                            wire::server::login_session::in_world_login_refusal(in_world),
                        );
                        write_raw_reply(writer, encrypter, opcode, &body).await?;
                        continue;
                    }
                    wire::ClientPacket::CharEnum
                    | wire::ClientPacket::CharCreate(_)
                    | wire::ClientPacket::CharDelete { .. }
                    | wire::ClientPacket::CharRename { .. } => {
                        tracing::warn!(?player_guid, "character-select opcode sent from in-world");
                        continue;
                    }
                    // The frames the reference consumes and acts on in no way. Merged into one
                    // arm because they compile to one; each is a distinct reason, not a catch-all:
                    // - `MoveSplineDone`: the body is read and discarded — landing is
                    //   server-clocked, so the client's account of it decides nothing.
                    // - `CancelGrowthAura`: the handler body is literally `// nothing do` — the
                    //   growth aura is cancelled by the ordinary aura path, not by this opcode.
                    //   upstream: classic/src/game/Spells/SpellHandler.cpp
                    //   `WorldSession::HandleCancelGrowthAuraOpcode`
                    // - `PlayerLogout`: the client's "I am leaving" notice. The reference's
                    //   whole handler is a `DEBUG_LOG`; the logout is driven by
                    //   `CMSG_LOGOUT_REQUEST`. upstream: HandlePlayerLogoutOpcode.
                    // - `Ignored`: the handler is a lone DEBUG_LOG that reads nothing and replies
                    //   nothing, so reading and dropping IS the reference behaviour.
                    wire::ClientPacket::MoveSplineDone
                    | wire::ClientPacket::CancelGrowthAura
                    | wire::ClientPacket::PlayerLogout
                    | wire::ClientPacket::Ignored { .. } => {
                        continue;
                    }
                    // upstream: classic/src/game/Loot/LootHandler.cpp
                    // `WorldSession::HandleLootOpcode`
                    wire::ClientPacket::Loot { target } => {
                        map.loot(player_guid, shared::ObjectGuid::from_raw(target));
                        continue;
                    }
                    // The `/pvp` toggle. The BODY SIZE is the discriminant: one byte sets the
                    // state explicitly, anything else (the stock client sends nothing) flips it.
                    // upstream: classic/src/game/Entities/MiscHandler.cpp
                    // `WorldSession::HandleTogglePvP`
                    wire::ClientPacket::TogglePvp { enable } => {
                        map.toggle_pvp(player_guid, enable);
                        continue;
                    }
                    // upstream: classic/src/game/Entities/PetHandler.cpp
                    // `WorldSession::HandlePetSpellAutocastOpcode`
                    wire::ClientPacket::PetSpellAutocast { pet, spell, enable } => {
                        map.pet_spell_autocast(
                            player_guid,
                            shared::ObjectGuid::from_raw(pet),
                            spell,
                            enable,
                        );
                        continue;
                    }
                    // A movement opcode or MovementInfo-bearing ACK: the layout is ours, the
                    // opcode came off the header, and the exact bytes ride along because a relay
                    // forwards them verbatim. Nothing here needs the typed dispatch below.
                    wire::ClientPacket::Movement(movement) => {
                        if verify_movement_info(&movement.info).is_ok() {
                            jumping_or_falling = jump_or_fall_flags(movement.info.flags);
                            logout_may_sit = logout_sit_eligible(movement.info.flags);
                        }
                        handle_movement(
                            *movement,
                            &mut client_time,
                            map,
                            player_guid,
                            map_id,
                            zone_id,
                        );
                        continue;
                    }
                    // An opcode `wire` does not model. Its frame was read whole, so the stream
                    // stays aligned; all that is left is to name the number.
                    wire::ClientPacket::Unhandled { opcode } => opcode,
                };
                tracing::warn!(
                    opcode = format!("{unhandled:#06X}"),
                    "unhandled in-world opcode"
                );
            }
        }
    }
}

/// Handles `CMSG_WHOIS`: an admin asks for the account behind an online character. Below admin tier is
/// refused; an empty/invalid name asks for one; an offline/unknown character or a missing account row
/// are reported. Otherwise `SMSG_WHOIS` carries `"<name>'s account is <user>, e-mail: <email>, last
/// ip: <ip>"` (blank fields → `"Unknown"`) back to the requester. All replies go to the requester's
/// own socket. upstream: `WorldSession::HandleWhoisOpcode`.
async fn handle_whois(
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    encrypter: &mut EncrypterHalf,
    world: &WorldHandle,
    pool: &PgPool,
    security_level: u8,
    requested_name: &str,
) -> Result<()> {
    let notify = "You do not have permission to perform that function";
    if security_level < world_core::commands::security::ADMINISTRATOR {
        write_notification(writer, encrypter, notify).await?;
        return Ok(());
    }
    // upstream: `if (charname.empty() || !normalizePlayerName(charname))` → LANG_NEED_CHARACTER_NAME.
    let Some(name) = normalize_player_name(requested_name) else {
        write_notification(writer, encrypter, "Please provide character name").await?;
        return Ok(());
    };
    // The target must be online (resolved against the cross-map whisper directory), and its account
    // must have a row. Either miss is reported with the upstream notice; success replies SMSG_WHOIS.
    match world.whois_lookup(name.clone()).await {
        None => {
            write_notification(
                writer,
                encrypter,
                &format!("Player {name} not found or offline"),
            )
            .await?;
        }
        Some(target) => match whois_account(pool, target.account_id).await? {
            None => {
                write_notification(
                    writer,
                    encrypter,
                    &format!("Account for character {} not found", target.character_name),
                )
                .await?;
            }
            Some((username, email, last_ip)) => {
                let message = world_core::world::whois_message(
                    &target.character_name,
                    &username,
                    &email,
                    &last_ip,
                );
                let (opcode, body) = wire::server::session::whois(&message);
                write_raw_reply(writer, encrypter, opcode, &body)
                    .await
                    .context("sending whois")?;
            }
        },
    }
    Ok(())
}

/// Completes a staged far teleport once the client acks the loading screen: the pre-add
/// packet set for the destination, then entry into its map task. Returns the new map handle,
/// or `None` if the world registry is gone.
///
/// upstream: `WorldSession::HandleMoveWorldportAckOpcode`.
async fn complete_worldport(
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    encrypter: &mut EncrypterHalf,
    world: &WorldHandle,
    session_tx: &SessionSender,
    dbc: &Dbc,
    tutorials: [u32; 8],
    player: Box<world_core::entities::Player>,
) -> Result<Option<MapHandle>> {
    let packets = world_core::session::worldport_packets(&player, dbc, tutorials);
    for packet in packets {
        write_outgoing(&mut *writer, encrypter, packet)
            .await
            .context("sending worldport packet")?;
    }
    let handle = world.login(*player, session_tx.clone()).await;
    if handle.is_none() {
        tracing::error!("world registry is gone");
    }
    Ok(handle)
}

/// Sends one `SMSG_NOTIFICATION` — the red center-screen line the client shows for a session-level
/// refusal (muted, no permission, target not found).
///
/// upstream: classic/src/game/Server/WorldSession.cpp (:935-937, :953-955).
async fn write_notification(
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    encrypter: &mut EncrypterHalf,
    text: &str,
) -> Result<()> {
    let (opcode, body) = world_core::chat::notification(text);
    write_raw_reply(writer, encrypter, opcode, &body).await
}

/// Writes one hand-serialized server packet (encrypted header + raw body) to the client.
///
/// Delegates to [`write_raw_server`] so query and session replies go through the same framing and
/// `OMANGOS_TRACE_SOCKET` / `OMANGOS_TRACE_SOCKET=hex` hooks as outbound map packets.
async fn write_raw_reply(
    writer: &mut tokio::net::tcp::WriteHalf<'_>,
    encrypter: &mut EncrypterHalf,
    opcode: wire::ServerOpcode,
    body: &[u8],
) -> Result<()> {
    write_raw_server(writer, encrypter, opcode, body).await
}

/// Writes the account's tutorial words back, off the session task.
///
/// Shared by the three opcodes that change them — `CMSG_TUTORIAL_FLAG` here, and
/// `CMSG_TUTORIAL_CLEAR`/`_RESET` in the wire dispatch — so all three persist identically.
fn persist_tutorials(pool: &PgPool, account_id: u32, words: [u32; 8]) {
    let pool = pool.clone();
    tokio::spawn(async move {
        if let Err(err) = world_core::entities::save_tutorials(&pool, account_id, words).await {
            tracing::error!(account_id, ?err, "could not persist tutorials");
        }
    });
}

/// Rejects an `ONTRANSPORT` movement whose deck offset is not deck-local. The 1.12 client
/// sometimes sends the transport position as ABSOLUTE continent coordinates ("received at
/// zeppelin/lift leave by some reason … can be safely skipped"); accepting one would corrupt
/// the tracked boarding offset, so the whole packet is dropped like the reference does.
///
/// upstream: MovementHandler.cpp `WorldSession::ProcessMovementInfo` (transport size gate).
fn transport_offset_is_sane(info: &MovementInfo) -> bool {
    info.transport.is_none_or(|on| {
        let pos = on.pos;
        // Spelled as the reference's REJECTION (`> 50 || > 50 || > 100`) rather than its inverse:
        // a NaN offset compares false to every one of them, so upstream lets it past this gate and
        // catches it on the `IsValidMapCoord` sum instead. Inverting the comparisons would reject
        // it here and mislabel the reason.
        let too_big = pos.x > 50.0 || pos.y > 50.0 || pos.z > 100.0;
        !too_big
    })
}

/// `SIZE_OF_GRIDS` — the side of one grid in yards, as the reference spells it (`533.33333f`).
/// upstream: classic/src/game/Maps/GridDefines.h `SIZE_OF_GRIDS`.
#[expect(
    clippy::excessive_precision,
    reason = "the literal is copied digit-for-digit from the reference's `533.33333f`; \
              shortening it would hide that this is the same constant"
)]
const SIZE_OF_GRIDS: f32 = 533.333_33;
/// `MAX_NUMBER_OF_GRIDS` — a map is 64×64 grids.
/// upstream: classic/src/game/Maps/GridDefines.h `MAX_NUMBER_OF_GRIDS`.
const MAX_NUMBER_OF_GRIDS: f32 = 64.0;
/// `MAP_HALFSIZE` = `MAP_SIZE / 2` = `(SIZE_OF_GRIDS * MAX_NUMBER_OF_GRIDS) / 2` — the half-width
/// of a map in yards. Scaling a `float` by 64 then 1/2 is exact, so this is bit-identical to the
/// reference's macro expansion: `17066.666015625`.
/// upstream: classic/src/game/Maps/GridDefines.h `MAP_HALFSIZE`.
const MAP_HALFSIZE: f32 = SIZE_OF_GRIDS * MAX_NUMBER_OF_GRIDS / 2.0;

/// One coordinate of `MaNGOS::IsValidMapCoord(float)`: finite, and inside the map's half-width
/// less the half-yard `NormalizeMapCoord` clamps to. The comparison is done in `f64` because the
/// reference's `MAP_HALFSIZE - 0.5` promotes the `float` macro to `double` before comparing.
///
/// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::IsValidMapCoord`
fn is_valid_map_coord(c: f32) -> bool {
    c.is_finite() && f64::from(c.abs()) <= f64::from(MAP_HALFSIZE) - 0.5
}

/// `MaNGOS::IsValidMapCoord(x, y, z, o)` — x and y must clear the map bounds, z and o need only be
/// finite. upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::IsValidMapCoord`
fn is_valid_map_position(x: f32, y: f32, z: f32, o: f32) -> bool {
    is_valid_map_coord(x) && is_valid_map_coord(y) && z.is_finite() && o.is_finite()
}

/// Why `verify_movement_info` refused a packet — the two rejections the reference can reach from a
/// `MovementInfo` alone, kept apart so the log names the one that fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MovementReject {
    /// `IsValidMapCoord` failed on the reported position (NaN, infinity, or off the map).
    InvalidMapCoord,
    /// The `ONTRANSPORT` deck offset is not deck-local (the absolute-coordinate client quirk).
    AbsoluteTransportOffset,
}

/// The position half of `WorldSession::VerifyMovementInfo`, in the reference's order: the reported
/// position must be a valid map coordinate, then — when riding — the deck offset must be deck-local
/// and the absolute position it implies must itself be a valid map coordinate. The mover-guid and
/// root arms live with the session/mover state, not here.
///
/// Without this a movement packet carrying `f32::NAN` (or a coordinate far off the map) is written
/// straight into the entity and fanned out to every observer; the reference drops the packet before
/// any relocation.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::VerifyMovementInfo`
///
/// # Errors
/// Returns the rejection the reference would have returned `false` on.
fn verify_movement_info(info: &MovementInfo) -> Result<(), MovementReject> {
    if !is_valid_map_position(
        info.position.x,
        info.position.y,
        info.position.z,
        info.orientation,
    ) {
        return Err(MovementReject::InvalidMapCoord);
    }
    if let Some(on) = info.transport {
        if !transport_offset_is_sane(info) {
            return Err(MovementReject::AbsoluteTransportOffset);
        }
        if !is_valid_map_position(
            info.position.x + on.pos.x,
            info.position.y + on.pos.y,
            info.position.z + on.pos.z,
            info.orientation + on.orientation,
        ) {
            return Err(MovementReject::InvalidMapCoord);
        }
    }
    Ok(())
}

/// The `tracing` message for a rejected movement packet.
fn movement_reject_reason(reject: MovementReject) -> &'static str {
    match reject {
        MovementReject::InvalidMapCoord => {
            "dropped a movement packet whose position is not a valid map coordinate"
        }
        MovementReject::AbsoluteTransportOffset => {
            "dropped a movement packet with an absolute transport offset (client quirk)"
        }
    }
}

/// The opcode a movement packet is RELAYED under, or `None` when the reference applies it and
/// broadcasts nothing from this path.
///
/// Most are relayed under the number they arrived as — that is what `MSG_` means. The exceptions:
/// `CMSG_MOVE_FALL_RESET` (0x2CA) runs the whole `ProcessMovementInfo` and then `return`s before
/// `SendMessageToSetExcept` ("CMSG opcode has no handler in client, should not be sent to
/// others"), the three `HandleMoveFlagChangeOpcode` ACKs relay their `MSG_MOVE_*` counterparts,
/// which are NOT adjacent to them in `Opcodes.h` (:285, :726, :727), and so do the root / unroot
/// ACKs (`MSG_MOVE_ROOT` / `MSG_MOVE_UNROOT`) and the knock-back ACK (`MSG_MOVE_KNOCK_BACK`), each
/// to everyone who sees the mover (9ba2ca458).
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMovementOpcodes` / `HandleMoveFlagChangeOpcode` / `HandleMoveRootAck` /
/// `HandleMoveKnockBackAck`
fn relay_opcode(inbound: u32) -> Option<u16> {
    match inbound {
        0x00F6 => Some(0x00F7), // CMSG_MOVE_HOVER_ACK        -> MSG_MOVE_HOVER
        0x02CF => Some(0x02B0), // CMSG_MOVE_FEATHER_FALL_ACK -> MSG_MOVE_FEATHER_FALL
        0x02D0 => Some(0x02B1), // CMSG_MOVE_WATER_WALK_ACK   -> MSG_MOVE_WATER_WALK
        0x00E9 => Some(0x00EC), // CMSG_FORCE_MOVE_ROOT_ACK   -> MSG_MOVE_ROOT
        0x00EB => Some(0x00ED), // CMSG_FORCE_MOVE_UNROOT_ACK -> MSG_MOVE_UNROOT
        0x00F0 => Some(0x00F1), // CMSG_MOVE_KNOCK_BACK_ACK   -> MSG_MOVE_KNOCK_BACK
        // `0x2CA CMSG_MOVE_FALL_RESET` is applied and never relayed. The
        // `*_SPEED_CHANGE_ACK` family and `CMSG_MOVE_NOT_ACTIVE_MOVER` have their own handlers,
        // which do their own broadcasting; this path does not relay them either.
        0x02CA | 0x00E3 | 0x00E5 | 0x00E7 | 0x02DB | 0x02DD | 0x02D1 => None,
        other => u16::try_from(other).ok(),
    }
}

/// `MOVEFLAG_WALK_MODE`. upstream: classic/src/game/Entities/Object.h `MovementFlags`.
const MOVEFLAG_WALK_MODE: u32 = 0x0000_0100;

/// Applies one movement packet: verify it, then relocate the mover and relay the frame.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMovementOpcodes`
fn handle_movement(
    mut movement: wire::MovementPacket,
    client_time: &mut wire::ClientTimeSync,
    map: &mut MapHandle,
    player_guid: shared::ObjectGuid,
    map_id: u32,
    zone_id: u32,
) {
    /// `CMSG_MOVE_NOT_ACTIVE_MOVER`. upstream: `Opcodes.h` (:759).
    const MOVE_NOT_ACTIVE_MOVER: u32 = 0x02D1;
    /// `CMSG_FORCE_RUN_SPEED_CHANGE_ACK`. upstream: `Opcodes.h` (:285).
    const FORCE_RUN_SPEED_CHANGE_ACK: u32 = 0x00E3;
    /// `CMSG_FORCE_MOVE_UNROOT_ACK`. upstream: `Opcodes.h` (:273).
    const FORCE_MOVE_UNROOT_ACK: u32 = 0x00EB;
    /// `CMSG_MOVE_KNOCK_BACK_ACK`. upstream: `Opcodes.h` (:278).
    const MOVE_KNOCK_BACK_ACK: u32 = 0x00F0;

    // A movement that passes `VerifyMovementInfo` reaches `HandleMoverRelocation`, whose first act
    // is `SynchronizeMovement`: the stored and relayed time become `ctime + m_clientTimeDelay`.
    // `CMSG_MOVE_NOT_ACTIVE_MOVER` never goes through `ProcessMovementInfo`, so it keeps the arrival
    // stamp `MovementInfo::Read` gave it. upstream: classic/src/game/MotionGenerators/
    // MovementHandler.cpp `WorldSession::ProcessMovementInfo` (:805-831) →
    // `WorldSession::HandleMoverRelocation` (:717-719)
    if movement.opcode != MOVE_NOT_ACTIVE_MOVER && verify_movement_info(&movement.info).is_ok() {
        movement.synchronize_time(client_time, wire::server_ms_time());
    }
    let info = &movement.info;
    // The deck-local offset while standing on a boat/zeppelin; its presence is the boarding
    // signal. upstream: MovementInfo's `MOVEFLAG_ONTRANSPORT` block.
    let aboard = info
        .transport
        .map(|on| (on.guid, on.pos.x, on.pos.y, on.pos.z, on.orientation));

    if movement.opcode == MOVE_NOT_ACTIVE_MOVER {
        // The client reports the movement state of a unit it has just STOPPED driving. The
        // reference stores the `MovementInfo` on the player (`_player->m_movementInfo = mi`) and
        // does nothing else — no relocation, no relay — so this must not go through `move_to`. The
        // two gates (still client-controlling that mover; taxi-flying) live in map state.
        //
        // No `transport_offset_is_sane` gate: that is `VerifyMovementInfo`, reached only from
        // `ProcessMovementInfo`, which this handler never calls — the assignment is unconditional
        // apart from those two gates. upstream: HandleMoveNotActiveMoverOpcode.
        map.move_not_active_mover(
            player_guid,
            shared::ObjectGuid::from_raw(movement.old_mover.unwrap_or_default()),
            moving_or_turning(info.flags),
            info.flags & MOVEFLAG_WALK_MODE != 0,
            aboard,
            *info,
        );
        return;
    }

    if let Err(reject) = verify_movement_info(info) {
        tracing::warn!(
            ?player_guid,
            opcode = movement.opcode,
            reason = movement_reject_reason(reject),
            "dropped an inbound movement packet: VerifyMovementInfo refused it"
        );
        return;
    }

    if movement.opcode == FORCE_RUN_SPEED_CHANGE_ACK {
        // The ack to our forced speed change (stealth slow). The reference re-broadcasts
        // `SetSpeed2Opc_table[MOVE_RUN][2]` — `MSG_MOVE_SET_RUN_SPEED` — with the speed appended
        // after the movement block. This port used to relay a bare `MSG_MOVE_HEARTBEAT` instead,
        // because the typed crate models no vanilla `MSG_MOVE_SET_RUN_SPEED`: observers got a
        // position update that never mentioned the speed change and kept dead-reckoning the unit
        // at its old rate.
        //
        // The packed MOVER guid is prefixed map-side — this session only knows `_player` — so what
        // travels here is everything after it: the movement block, then `newspeed`.
        // upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
        // `WorldSession::HandleForceSpeedChangeAckOpcodes` (:444-449).
        map.move_to(
            player_guid,
            Position {
                map: map_id,
                zone: zone_id,
                x: info.position.x,
                y: info.position.y,
                z: info.position.z,
                orientation: info.orientation,
            },
            moving_or_turning(info.flags),
            jump_or_fall_flags(info.flags),
            info.flags & MOVEFLAG_WALK_MODE != 0,
            aboard,
            *info,
            Some((
                wire::server::movement_relay::MSG_MOVE_SET_RUN_SPEED,
                wire::server::movement_relay::speed_change_payload(
                    &movement.movement_bytes,
                    movement.new_speed.unwrap_or_default(),
                ),
            )),
            None,
        );
        return;
    }
    // The relay carries the client's movement bytes; the packed guid upstream writes is
    // `mover->GetPackGUID()`, and only the map knows which unit the session drives, so the prefix
    // is added there. upstream: HandleMovementOpcodes' `data << mover->GetPackGUID()`. The
    // knock-back relay appends the acknowledged launch after the block.
    // upstream: `HandleMoveKnockBackAck` (:557-563).
    let relay = relay_opcode(movement.opcode).map(|opcode| {
        let body = if movement.opcode == MOVE_KNOCK_BACK_ACK {
            wire::server::movement_relay::knock_back_payload(&movement.movement_bytes, info.jump)
        } else {
            movement.movement_bytes.clone()
        };
        (wire::ServerOpcode::new(opcode), body)
    });
    // A root / unroot ACK carries the guid it acknowledges for, which the map checks against the
    // mover together with the mover's stored root state. upstream: `HandleMoveRootAck`.
    let root_ack = movement.acked_mover.map(|named| world_core::RootAck {
        named: shared::ObjectGuid::from_raw(named),
        unroot: movement.opcode == FORCE_MOVE_UNROOT_ACK,
    });
    map.move_to(
        player_guid,
        Position {
            map: map_id,
            zone: zone_id,
            x: info.position.x,
            y: info.position.y,
            z: info.position.z,
            orientation: info.orientation,
        },
        moving_or_turning(info.flags),
        jump_or_fall_flags(info.flags),
        info.flags & MOVEFLAG_WALK_MODE != 0,
        aboard,
        *info,
        relay,
        root_ack,
    );
}

/// `MOVEFLAG_JUMPING`. upstream: classic/src/game/Entities/Object.h `MovementFlags`.
const MOVEFLAG_JUMPING: u32 = 0x0000_2000;
/// `MOVEFLAG_FALLINGFAR`.
const MOVEFLAG_FALLINGFAR: u32 = 0x0000_4000;
/// `MOVEFLAG_SWIMMING`.
const MOVEFLAG_SWIMMING: u32 = 0x0020_0000;
/// `MOVEFLAG_SPLINE_ENABLED`.
const MOVEFLAG_SPLINE_ENABLED: u32 = 0x0040_0000;

/// `movementFlagsMask` — `FORWARD | BACKWARD | STRAFE_LEFT | STRAFE_RIGHT | PITCH_UP | PITCH_DOWN
/// | JUMPING | FALLINGFAR | SPLINE_ELEVATION`. Deliberately NOT `movementOrTurningFlagsMask` one
/// line below it: turning still sits.
///
/// upstream: classic/src/game/Entities/Object.h `movementFlagsMask` (:791-796)
const MOVEMENT_FLAGS_MASK: u32 = 0x0000_0001 // FORWARD
    | 0x0000_0002 // BACKWARD
    | 0x0000_0004 // STRAFE_LEFT
    | 0x0000_0008 // STRAFE_RIGHT
    | 0x0000_0040 // PITCH_UP
    | 0x0000_0080 // PITCH_DOWN
    | MOVEFLAG_JUMPING
    | MOVEFLAG_FALLINGFAR
    | 0x0400_0000; // SPLINE_ELEVATION

/// `movementOrTurningFlagsMask` — the mask above plus the two turn bits, which is what standing a
/// seated player up tests.
///
/// upstream: classic/src/game/Entities/Object.h `movementOrTurningFlagsMask` (:798)
const MOVEMENT_OR_TURNING_FLAGS_MASK: u32 = MOVEMENT_FLAGS_MASK
    | 0x0000_0010 // TURN_LEFT
    | 0x0000_0020; // TURN_RIGHT

/// Whether the reported flags put the client mid-jump or in a long fall
/// (`MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR` = `0x2000 | 0x4000`) — the logout refusal.
///
/// upstream: classic/src/game/Entities/Object.h `MovementFlags`
fn jump_or_fall_flags(flags: u32) -> bool {
    flags & (MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR) != 0
}

/// Whether the reported flags leave the player eligible to *sit* for the logout countdown:
/// `!m_movementInfo.HasMovementFlag(movementFlagsMask | MOVEFLAG_SWIMMING |
/// MOVEFLAG_SPLINE_ENABLED)`. `movementFlagsMask` (Object.h:791-796) is
/// `FORWARD 0x1 | BACKWARD 0x2 | STRAFE_LEFT 0x4 | STRAFE_RIGHT 0x8 | PITCH_UP 0x40 |
/// PITCH_DOWN 0x80 | JUMPING 0x2000 | FALLINGFAR 0x4000 | SPLINE_ELEVATION 0x4000000`, plus
/// `SWIMMING 0x200000` and `SPLINE_ENABLED 0x400000`. It is deliberately NOT
/// `movementOrTurningFlagsMask` (Object.h:798, one line below): turning still sits.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetStunnedByLogout`
fn logout_sit_eligible(flags: u32) -> bool {
    flags & (MOVEMENT_FLAGS_MASK | MOVEFLAG_SWIMMING | MOVEFLAG_SPLINE_ENABLED) == 0
}

/// Whether a movement packet's flags include any moving or turning bit — the gate for standing a
/// seated player up. upstream: Object.h `MOVEFLAG_MASK_MOVING_OR_TURN`.
fn moving_or_turning(flags: u32) -> bool {
    flags & MOVEMENT_OR_TURNING_FLAGS_MASK != 0
}

/// Whether a read error marks the client closing the connection rather than a protocol fault.
fn is_disconnect(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
    )
}

/// Sends the account's character list in `SMSG_CHAR_ENUM` (hand-serialized; see [`SMSG_CHAR_ENUM_OPCODE`]).
async fn handle_char_enum(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    account_id: u32,
    pool: &PgPool,
) -> Result<()> {
    let characters = character::list_for_account(pool, account_id).await?;
    let mut equipment = character::equipment_for_account(pool, account_id).await?;
    let mut blocks = Vec::with_capacity(characters.len());
    for character in &characters {
        let gear = equipment.remove(&character.guid).unwrap_or_default();
        blocks.push(character::enum_entry_bytes(character, gear));
    }
    let borrowed: Vec<&[u8]> = blocks.iter().map(Vec::as_slice).collect();
    let (opcode, body) = wire::server::char_roster::char_enum(&borrowed);
    write_raw_server(stream, encrypter, opcode, &body).await
}

/// Writes one hand-serialized server packet (encrypted header + raw body) directly to the stream.
///
/// Mirrors [`write_raw_reply`], but for the character-select loop, which holds the whole `TcpStream`.
/// Writes one queued [`Outgoing`] packet to the socket, encrypting the header.
///
/// The two arms are the outbound migration counter: `Packet` is a body this port serialized and
/// `Legacy` is one `wow_world_messages` serialized, so when no packet reaches `Legacy` the
/// dependency's writers can be deleted. Both the enter-world burst and the map's outbound queue
/// go through here, so a packet's family can migrate without either caller caring.
///
/// Only the packet arms are handled: the control variants (`TransferToMap`, `Disconnect`,
/// `SetMute`) are session lifecycle, not bytes, and the caller must deal with them.
async fn write_outgoing(
    writer: &mut (impl tokio::io::AsyncWrite + Unpin + Send),
    encrypter: &mut EncrypterHalf,
    packet: Outgoing,
) -> Result<()> {
    match packet {
        Outgoing::Packet { opcode, body } => {
            write_raw_server(writer, encrypter, opcode, &body).await?;
        }
        other => anyhow::bail!("write_outgoing was handed a control variant: {other:?}"),
    }
    Ok(())
}

/// Writes one server packet in CLEAR — the pre-cipher case.
///
/// Only `SMSG_AUTH_CHALLENGE` and the `SMSG_AUTH_RESPONSE` error replies take this path: both are
/// sent before the header cipher is keyed. The header is the same shape the encrypted writer
/// produces, minus the encryption: a big-endian size covering the opcode, then the opcode itself
/// little-endian.
///
/// upstream: classic/src/game/Server/WorldSocket.cpp — the pre-`m_Crypt.IsInitialized()` sends.
async fn write_raw_unencrypted(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    opcode: wire::ServerOpcode,
    body: &[u8],
) -> Result<()> {
    let size = u16::try_from(body.len() + 2).context("raw server packet too large")?;
    if socket_trace() {
        tracing::info!(
            dir = "out-clear",
            opcode = opcode.get(),
            len = body.len(),
            "socket trace"
        );
    }
    let mut header = Vec::with_capacity(4 + body.len());
    header.extend_from_slice(&size.to_be_bytes());
    header.extend_from_slice(&opcode.get().to_le_bytes());
    header.extend_from_slice(body);
    tokio::io::AsyncWriteExt::write_all(&mut *stream, &header)
        .await
        .context("writing an unencrypted server packet")?;
    Ok(())
}

async fn write_raw_server(
    stream: &mut (impl tokio::io::AsyncWrite + Unpin),
    encrypter: &mut EncrypterHalf,
    opcode: wire::ServerOpcode,
    body: &[u8],
) -> Result<()> {
    // An update body over 100 bytes leaves as SMSG_COMPRESSED_UPDATE_OBJECT, decided where the
    // reference decides it: when the packet is built for the socket.
    // upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::BuildPacket` (:140-159).
    if socket_trace_hex() {
        tracing::info!(
            dir = "out-raw",
            opcode = opcode.get(),
            len = body.len(),
            hex = %hex_bytes(body),
            "socket trace"
        );
    }
    let compressed = wire::server::update_object::compressed_update_object(opcode, body);
    let (opcode, body) = match &compressed {
        Some((opcode, body)) => (*opcode, body.as_slice()),
        None => (opcode, body),
    };
    let size = u16::try_from(body.len() + 2).context("raw server packet too large")?;
    if socket_trace() {
        tracing::info!(
            dir = "out",
            opcode = opcode.get(),
            len = body.len(),
            "socket trace"
        );
    }
    let header = encrypter.encrypt_server_header(size, opcode.get());
    tokio::io::AsyncWriteExt::write_all(&mut *stream, &header)
        .await
        .context("writing raw server header")?;
    tokio::io::AsyncWriteExt::write_all(&mut *stream, body)
        .await
        .context("writing raw server body")?;
    Ok(())
}

/// Handles `CMSG_CHAR_CREATE`: validate, persist, and reply with the result in `SMSG_CHAR_CREATE`.
#[expect(
    clippy::too_many_arguments,
    reason = "char creation needs the socket halves, account identity/security, the shared pool/dbc/config, and the request"
)]
async fn handle_char_create(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    account_id: u32,
    security_level: u8,
    pool: &PgPool,
    dbc: &Dbc,
    world: &WorldHandle,
    config: &ServerConfig,
    request: &wire::CharCreateRequest,
) -> Result<()> {
    let result = create_character(pool, dbc, config, account_id, security_level, request).await?;
    if result == ResponseCode::CHAR_CREATE_SUCCESS.get() {
        // The realm list shows how many characters an account has here; without this recount it
        // reads zero forever. upstream: the `DELETE`+`INSERT INTO realmcharacters` that closes
        // `WorldSession::HandleCharCreateOpcode` (CharacterHandler.cpp:515).
        world.update_realm_char_count(account_id);
    }
    let (opcode, body) = wire::server::char_roster::char_create(result);
    write_raw_server(stream, encrypter, opcode, &body).await
}

/// Runs character-creation policy and persistence, returning the single wire result byte.
async fn create_character(
    pool: &PgPool,
    dbc: &Dbc,
    config: &ServerConfig,
    account_id: u32,
    security_level: u8,
    request: &wire::CharCreateRequest,
) -> Result<u8> {
    let name = match precheck_character_create(dbc, &config.server, security_level, request) {
        Ok(name) => name,
        Err(code) => return Ok(code),
    };
    let (race, class) = (request.race, request.class);
    // upstream: `if (sObjectMgr.GetPlayerGuidByName(name))` → `CHAR_CREATE_NAME_IN_USE`, ahead of
    // the account limits. The insert below still answers a name taken in the meantime.
    if character::name_in_use(pool, &name).await? {
        return Ok(ResponseCode::CHAR_CREATE_NAME_IN_USE.get());
    }
    // upstream: `CharactersPerAccount`.
    let held = character::count_for_account(pool, account_id).await?;
    if held >= i64::from(config.server.characters_per_account) {
        return Ok(ResponseCode::CHAR_CREATE_ACCOUNT_LIMIT.get());
    }
    // The realm's own per-account cap, checked separately and answered with a different code — the
    // client shows "you have too many characters on this realm" rather than the account message.
    // upstream: `HandleCharCreateOpcode`'s `charcount >= CharactersPerRealm` → `CHAR_CREATE_SERVER_LIMIT`
    if held >= i64::from(config.server.characters_per_realm) {
        return Ok(ResponseCode::CHAR_CREATE_SERVER_LIMIT.get());
    }
    // On a PvP realm, an account is locked to one faction unless `AllowTwoSide.Accounts` is set or the
    // creator is a GM. upstream: HandleCharCreateOpcode — `AllowTwoSideAccounts = !IsPvPRealm() ||
    // ALLOW_TWO_SIDE_ACCOUNTS || GetSecurity() > SEC_PLAYER`, then the existing-character team match.
    let is_pvp_realm = matches!(config.server.game_type, 1 | 8 | 16);
    let allow_two_side_accounts =
        !is_pvp_realm || config.allow_two_side.accounts || security_level > 0;
    if !allow_two_side_accounts
        && let Some(existing_alliance) = character::account_team(pool, account_id).await?
        && existing_alliance != character::is_alliance_race(race)
    {
        return Ok(ResponseCode::CHAR_CREATE_PVP_TEAMS_VIOLATION.get());
    }
    // `Player::Create` refuses a race/class pair with no create-info row and a gender that is
    // neither male nor female; the handler answers both with `CHAR_CREATE_ERROR`, a different code
    // from the `CHAR_CREATE_FAILED` the DBC and appearance gates above give. (A gender above 1
    // normally fails the appearance gate first: no `CharSections` row carries it.)
    // upstream: `Player::Create` (Player.cpp:755-774) returning false → `HandleCharCreateOpcode`'s
    // `CHAR_CREATE_ERROR` (CharacterHandler.cpp:493-501)
    let Some(start) = character::starting_position(pool, race, class).await? else {
        return Ok(ResponseCode::CHAR_CREATE_ERROR.get());
    };
    if request.gender > 1 {
        return Ok(ResponseCode::CHAR_CREATE_ERROR.get());
    }

    let gender = request.gender;
    let outfit = dbc.starting_outfit(race, class, gender);
    // upstream: `SkipCinematics` — 0 never skips, 2 always skips, 1 skips when the account already
    // has a character of this race. A skipped intro is recorded by pre-marking `cinematic = 1`.
    let skip_cinematic = match config.server.skip_cinematics {
        2 => true,
        1 => character::account_has_race(pool, account_id, race).await?,
        _ => false,
    };
    let outcome = character::create(
        pool,
        &NewCharacter {
            account_id,
            name: &name,
            race,
            class,
            gender,
            appearance: character::Appearance {
                skin: request.skin,
                face: request.face,
                hair_style: request.hair_style,
                hair_color: request.hair_color,
                facial_hair: request.facial_hair,
            },
            start,
        },
        &outfit,
        dbc,
        // A staff account's characters start at `GM.StartLevel` instead of `StartPlayerLevel`.
        // upstream: `Player::Create`'s `GetSecurity() >= SEC_MODERATOR` level branch.
        config.start_level_for(security_level),
        config.server.start_player_money,
        skip_cinematic,
    )
    .await?;
    Ok(match outcome {
        #[cfg_attr(not(feature = "plugins"), expect(unused_variables))]
        CreateOutcome::Created(new_guid) => {
            // upstream Eluna: PLAYER_EVENT_ON_CHARACTER_CREATE — fired into the world plugin host
            // (no map yet; the character only exists in the DB). Fire-and-forget.
            #[cfg(feature = "plugins")]
            if let Some(handle) = wasm_host::world_plugin_handle() {
                handle.character_create(
                    u64::from(new_guid),
                    account_id,
                    name.clone(),
                    race,
                    class,
                    gender,
                );
            }
            ResponseCode::CHAR_CREATE_SUCCESS.get()
        }
        CreateOutcome::NameTaken => ResponseCode::CHAR_CREATE_NAME_IN_USE.get(),
    })
}

/// The character-create gates that need no database, in upstream's order, returning the
/// normalized name or the wire result byte of the first that refuses:
///
/// 1. a faction closed to new characters (`CharactersCreatingDisabled`; bit 0 bars Alliance,
///    bit 1 Horde; GMs exempt) → `CHAR_CREATE_DISABLED`;
/// 2. a race or class `ChrRaces`/`ChrClasses` does not know → `CHAR_CREATE_FAILED`;
/// 3. an appearance the race/gender cannot wear → `CHAR_CREATE_FAILED`;
/// 4. the name: `normalizePlayerName`, then `CheckPlayerName` → its `CHAR_NAME_*` code;
/// 5. a name in `reserved_name`, for a player account only → `CHAR_NAME_RESERVED`.
///
/// So a request that is wrong in two ways is answered with the earlier gate's code.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandleCharCreateOpcode` (:349-414)
fn precheck_character_create(
    dbc: &Dbc,
    server: &world_core::config::Server,
    security_level: u8,
    request: &wire::CharCreateRequest,
) -> Result<String, u8> {
    let (race, class) = (request.race, request.class);
    if security_level == 0 {
        let bit = if character::is_alliance_race(race) {
            1 << 0
        } else {
            1 << 1
        };
        if server.characters_creating_disabled & bit != 0 {
            return Err(ResponseCode::CHAR_CREATE_DISABLED.get());
        }
    }
    if !dbc.knows_race_and_class(race, class) {
        tracing::error!(
            race,
            class,
            "attempted to create a character of an invalid class or race"
        );
        return Err(ResponseCode::CHAR_CREATE_FAILED.get());
    }
    if !appearance_is_valid(dbc, request) {
        return Err(ResponseCode::CHAR_CREATE_FAILED.get());
    }
    let name = check_player_name(&request.name, server).map_err(NameError::code)?;
    if security_level == 0 && world_core::names::is_reserved_name(&name) {
        return Err(NameError::Reserved.code());
    }
    Ok(name)
}

/// Whether a create request's appearance is one its race/gender can wear — a crafted skin or face
/// index the client has no texture for is refused (and logged against the account).
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandleCharCreateOpcode`'s
/// `Player::ValidateAppearance(…, true)` → `CHAR_CREATE_FAILED` (:383-389)
fn appearance_is_valid(dbc: &Dbc, request: &wire::CharCreateRequest) -> bool {
    let valid = dbc.validate_appearance(
        request.race,
        request.gender,
        request.skin,
        request.face,
        request.hair_style,
        request.hair_color,
        request.facial_hair,
    );
    if !valid {
        tracing::error!("attempted to create a character with invalid appearance attributes");
    }
    valid
}

/// The `CHAR_NAME_*` wire codes a name check can fail with, carrying the exact 1.12 byte.
///
/// The typed `WorldResult` enum is unusable here: the gtker crate serializes the `CHAR_NAME_*` error
/// variants two higher than the 1.12 client expects (`CharNameNoName` → `0x45`, which the client reads
/// as `CHAR_NAME_TOO_LONG`). So name results travel as the raw byte from `SharedDefines.h`.
///
/// upstream: `SharedDefines.h` `CHAR_NAME_*` (`NO_NAME=0x43`, `TOO_SHORT=0x44`, `TOO_LONG=0x45`,
/// `MIXED_LANGUAGES=0x47`, `RESERVED=0x49`). `INVALID_CHARACTER` is upstream's answer to a name
/// that is not valid UTF-8, which a Rust `&str` cannot be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NameError {
    /// `CHAR_NAME_NO_NAME` — empty after normalization.
    NoName = 0x43,
    /// `CHAR_NAME_TOO_SHORT` — fewer than the configured `MinPlayerName` letters.
    TooShort = 0x44,
    /// `CHAR_NAME_TOO_LONG` — more than [`MAX_PLAYER_NAME`] letters.
    TooLong = 0x45,
    /// `CHAR_NAME_MIXED_LANGUAGES` — not written in one script the `StrictPlayerNames` mask admits.
    MixedLanguages = 0x47,
    /// `CHAR_NAME_RESERVED` — in the `reserved_name` table (player accounts only).
    Reserved = 0x49,
}

impl NameError {
    /// The 1.12 wire byte for this name error.
    const fn code(self) -> u8 {
        self as u8
    }
}

/// The name check a character create or rename runs: normalized to title case, then held to the
/// length bounds and to `StrictPlayerNames` — the whole name in ONE script the mask admits (any
/// single one of extended Latin, Cyrillic or East Asian at the default `0`), no digits or spaces.
/// A name that fails the script rule — a Cyrillic `А` in front of Latin letters, a Greek name, a
/// digit — answers `CHAR_NAME_MIXED_LANGUAGES`.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::CheckPlayerName` (:8204, with
/// `create = true`) after `normalizePlayerName`, from
/// classic/src/game/Entities/CharacterHandler.cpp `HandleCharCreateOpcode` (:392-407) and
/// `HandleCharRenameOpcode` (:1158-1173)
fn check_player_name(raw: &str, server: &world_core::config::Server) -> Result<String, NameError> {
    let name = normalize_player_name(raw).ok_or(NameError::NoName)?;
    let length = name.chars().count();
    if length > MAX_PLAYER_NAME {
        return Err(NameError::TooLong);
    }
    if length < (server.min_player_name as usize).max(1) {
        return Err(NameError::TooShort);
    }
    if !world_core::names::is_valid_string(
        &name,
        server.strict_player_names,
        server.realm_zone,
        false,
        true,
    ) {
        return Err(NameError::MixedLanguages);
    }
    Ok(name)
}

/// Whether a character's STORED name fails the name check its login runs, which refuses the login
/// and flags the character for a rename: the length bounds and `StrictPlayerNames` over the name as
/// stored (no normalization, the non-create script rule), then the `reserved_name` table for a
/// player account.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (:14103-14110) →
/// classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::CheckPlayerName(name, create = false)` +
/// `IsReservedName`
fn stored_name_needs_rename(
    name: &str,
    server: &world_core::config::Server,
    security_level: u8,
) -> bool {
    let length = name.chars().count();
    length > MAX_PLAYER_NAME
        || length < server.min_player_name as usize
        || !world_core::names::is_valid_string(
            name,
            server.strict_player_names,
            server.realm_zone,
            false,
            false,
        )
        || (security_level == 0 && world_core::names::is_reserved_name(name))
}

/// The name check a character rename runs: [`check_player_name`], then the `reserved_name`
/// table for a player account (`CHAR_NAME_RESERVED`).
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandleCharRenameOpcode` (:1158-1182)
fn check_rename_name(
    raw: &str,
    server: &world_core::config::Server,
    security_level: u8,
) -> Result<String, NameError> {
    let name = check_player_name(raw, server)?;
    if security_level == 0 && world_core::names::is_reserved_name(&name) {
        return Err(NameError::Reserved);
    }
    Ok(name)
}

/// First letter upper, the rest lower — how the client stores and displays names.
/// upstream: `normalizePlayerName`.
fn title_case(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    for (index, letter) in name.chars().enumerate() {
        if index == 0 {
            normalized.extend(letter.to_uppercase());
        } else {
            normalized.extend(letter.to_lowercase());
        }
    }
    normalized
}

/// `MAX_INTERNAL_PLAYER_NAME`: the longest name `normalizePlayerName` accepts (longer than the
/// client's [`MAX_PLAYER_NAME`]). upstream: classic/src/game/Globals/ObjectMgr.h
const MAX_INTERNAL_PLAYER_NAME: usize = 15;

/// Title-cases a character name, or `None` for an empty one or one over
/// [`MAX_INTERNAL_PLAYER_NAME`] characters. Nothing is trimmed and no character is refused here:
/// a surrounding space stays part of the name, for [`check_player_name`]'s script rule (or the
/// lookup) to judge.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `normalizePlayerName` (:69)
fn normalize_player_name(raw: &str) -> Option<String> {
    let length = raw.chars().count();
    if length == 0 || length > MAX_INTERNAL_PLAYER_NAME {
        return None;
    }
    Some(title_case(raw))
}

/// Handles `CMSG_CHAR_DELETE`: delete one of the account's characters and reply in `SMSG_CHAR_DELETE`.
///
/// A guild leader is refused with `CHAR_DELETE_FAILED_GUILD_LEADER` (wire byte `0x3A`, the same
/// `CHAR_DELETE_FAILED` value in 1.12). The currently-loaded guard is mitigated structurally: delete
/// only arrives at character-select, when this session's character is not in world.
///
/// Which of the two deletions runs is `CharDelete.Method`, demoted to the outright removal for a
/// character below `CharDelete.MinLevel` — the level lookup, the demotion and the two branches are
/// upstream's, just moved from `Player::DeleteFromDB` (which this port does not have as one
/// function) into the one handler that reaches them.
///
/// upstream: `WorldSession::HandleCharDeleteOpcode` → `Player::DeleteFromDB` (Player.cpp:4027).
async fn handle_char_delete(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    account_id: u32,
    pool: &PgPool,
    world: &WorldHandle,
    config: &ServerConfig,
    guid: u64,
) -> Result<()> {
    // Player guids are the bare counter (the player high-guid type is zero in vanilla).
    let low_guid =
        u32::try_from(guid & u64::from(u32::MAX)).context("character guid out of range")?;

    // Guild leaders cannot be deleted; cmangos sends CHAR_DELETE_FAILED_GUILD_LEADER (0x3A).
    if character::is_guild_leader(pool, low_guid).await? {
        let (opcode, body) =
            wire::server::char_roster::char_delete(ResponseCode::CHAR_DELETE_FAILED.get());
        return write_raw_server(stream, encrypter, opcode, &body).await;
    }

    // upstream: `Player::GetLevelFromDB(playerguid) < charDelete_minLvl` demotes the method to 0.
    // A missing row reads as level 0 there too (`GetLevelFromDB` returns 0 on an empty result), and
    // the delete below then finds nothing and answers CharDeleteFailed.
    let level = world_core::entities::deleted_characters::level_of(pool, low_guid)
        .await?
        .unwrap_or(0);
    // The rest of `Player::DeleteFromDB` runs on the world registry: unwinding a character means
    // taking it out of its guild, its party, everyone's friends list and its charter, and none of
    // that state is reachable from a session task. The account scoping (upstream's anti-forgery
    // check) travels with the request.
    let deletion = if config
        .char_delete
        .keeps_row(level, u32::from(config.server.max_player_level))
    {
        CharacterDeletion::Unlink { account_id }
    } else {
        CharacterDeletion::Remove {
            account_id: Some(account_id),
        }
    };
    let deleted = world.delete_character(low_guid, deletion).await;
    let result = if deleted {
        // upstream Eluna: PLAYER_EVENT_ON_CHARACTER_DELETE — fired into the world plugin host (the
        // character is gone as far as the account is concerned, whether the row was removed or only
        // unlinked; only its guid/account remain). Fire-and-forget.
        #[cfg(feature = "plugins")]
        if let Some(handle) = wasm_host::world_plugin_handle() {
            handle.character_delete(u64::from(low_guid), account_id);
        }
        // upstream: the `sWorld.UpdateRealmCharCount(accountId)` that closes
        // `Player::DeleteFromDB` (Player.cpp:4219).
        world.update_realm_char_count(account_id);
        ResponseCode::CHAR_DELETE_SUCCESS
    } else {
        ResponseCode::CHAR_DELETE_FAILED
    };
    let (opcode, body) = wire::server::char_roster::char_delete(result.get());
    write_raw_server(stream, encrypter, opcode, &body).await
}

/// Handles `CMSG_CHAR_RENAME`: validate the new name, require the character to be flagged for rename
/// and the name free, rename it, clear the flag, and reply in `SMSG_CHAR_RENAME`.
///
/// Nothing in this server sets `AT_LOGIN_RENAME` yet, so this is dormant until a forced-rename feature
/// exists; it is ported faithfully so the flow is correct when that lands.
///
/// upstream: `WorldSession::HandleCharRenameOpcode` / `HandleChangePlayerNameOpcodeCallBack`.
#[expect(
    clippy::too_many_arguments,
    reason = "the rename needs the socket halves, the account and its security, the pool, the world (for the name-cache invalidation), the config and the request"
)]
async fn handle_char_rename(
    stream: &mut TcpStream,
    encrypter: &mut EncrypterHalf,
    account_id: u32,
    security_level: u8,
    pool: &PgPool,
    world: &WorldHandle,
    config: &ServerConfig,
    character: u64,
    new_name: &str,
) -> Result<()> {
    let new_name = match check_rename_name(new_name, &config.server, security_level) {
        Ok(name) => name,
        // Failure body is just the result byte.
        Err(error) => {
            let (opcode, body) = wire::server::char_roster::char_rename_failed(error.code());
            return write_raw_server(stream, encrypter, opcode, &body).await;
        }
    };

    let low_guid =
        u32::try_from(character & u64::from(u32::MAX)).context("character guid out of range")?;
    let outcome = character::rename(pool, account_id, low_guid, &new_name).await?;
    match outcome {
        character::RenameOutcome::Renamed => {
            // Every connected client caches names it has queried, so without this the old name
            // keeps showing in their chat, friends lists and unit frames until they reconnect.
            // upstream: the `sWorld.InvalidatePlayerDataToAllClient(guid)` that closes
            // `WorldSession::HandleChangePlayerNameOpcodeCallBack`.
            world.invalidate_player_data(shared::ObjectGuid::from_high_counter(
                shared::HighGuid::Player,
                low_guid,
            ));
            // The SUCCESS body is nine bytes longer than a refusal — see
            // `wire::server::char_roster`'s module doc for why answering it short leaves the old
            // name on the client's list.
            let raw_guid =
                shared::ObjectGuid::from_high_counter(shared::HighGuid::Player, low_guid).raw();
            let (opcode, body) = wire::server::char_roster::char_renamed(raw_guid, &new_name);
            write_raw_server(stream, encrypter, opcode, &body).await
        }
        // No eligible row (wrong account, flag unset, or name taken): cmangos replies CHAR_CREATE_ERROR.
        character::RenameOutcome::NotEligible => {
            let (opcode, body) = wire::server::char_roster::char_rename_failed(
                ResponseCode::CHAR_CREATE_ERROR.get(),
            );
            write_raw_server(stream, encrypter, opcode, &body).await
        }
        character::RenameOutcome::NameTaken => {
            let (opcode, body) = wire::server::char_roster::char_rename_failed(
                ResponseCode::CHAR_CREATE_NAME_IN_USE.get(),
            );
            write_raw_server(stream, encrypter, opcode, &body).await
        }
    }
}

/// Writes a plaintext `SMSG_AUTH_RESPONSE` error and flushes it.
///
/// Failures are reported before the cipher is keyed, so the header is sent in clear.
async fn reply_auth_error(stream: &mut TcpStream, result: u8) -> Result<()> {
    let (opcode, body) = wire::server::session::auth_refused(result);
    write_raw_unencrypted(stream, opcode, &body)
        .await
        .context("sending auth error")
}

// -- database access -----------------------------------------------------------------------------

/// An account's identity, session key, and GM tier, for the world handshake.
struct AccountAuth {
    id: u32,
    session_key: Option<Vec<u8>>,
    /// GM tier (`realm.account.security_level`, set outside the client — never writable
    /// in-game). upstream: `account.gmlevel` / `AccountTypes`.
    security_level: u8,
    /// The account's chat-mute expiry as a unix epoch (`None` = never muted). upstream:
    /// `account.mutetime`.
    mute_until: Option<i64>,
    /// The client locale the logon server recorded for this account, resolved from its name. Every
    /// DB string this session is shown is selected with it. upstream: `locale` (field 8) of
    /// `WorldSocket::HandleAuthSession`'s account SELECT, through `GetLocaleByName`.
    locale: Locale,
}

/// Whether `account_id` has an in-force ban, or the connecting address `peer_ip` does: either a
/// permanent one (`expires_at = banned_at`) or a temporary one not yet expired.
///
/// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession`
/// (the `account_banned UNION ip_banned` query, :418-422)
async fn is_banned(pool: &PgPool, account_id: u32, peer_ip: Option<String>) -> Result<bool> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM realm.account_banned WHERE account_id = $1 AND active = true \
           AND (expires_at > now() OR expires_at = banned_at) \
         UNION \
         SELECT 1 FROM realm.ip_banned WHERE (expires_at = banned_at OR expires_at > now()) \
           AND ip = $2::inet \
         LIMIT 1",
    )
    .bind(i32::try_from(account_id).context("account id out of range")?)
    .bind(peer_ip)
    .fetch_optional(pool)
    .await
    .context("querying bans")?;
    Ok(row.is_some())
}

/// Loads an account's id, stored session key, GM tier, mute expiry, and client locale from the
/// shared `realm.account` table.
///
/// A runtime query reading by column name, not the `query!` macro: the columns are read back
/// individually below with their `information_schema` types (`id integer`, `session_key bytea NULL`,
/// `security_level smallint`, `locale varchar NOT NULL`), and the epoch cast is a `bigint`.
async fn load_account(pool: &PgPool, account: &str) -> Result<Option<AccountAuth>> {
    use sqlx::Row as _;

    let row = sqlx::query(
        "SELECT id, session_key, security_level, locale, \
                extract(epoch FROM mute_until)::bigint AS mute_until \
         FROM realm.account \
         WHERE lower(username) = lower($1)",
    )
    .bind(account)
    .fetch_optional(pool)
    .await
    .context("querying account")?;

    let Some(row) = row else { return Ok(None) };
    let id: i32 = row.try_get("id").context("reading account id")?;
    let session_key: Option<Vec<u8>> = row
        .try_get("session_key")
        .context("reading account session key")?;
    let security_level: i16 = row
        .try_get("security_level")
        .context("reading account security level")?;
    let locale: String = row.try_get("locale").context("reading account locale")?;
    let mute_until: Option<i64> = row
        .try_get("mute_until")
        .context("reading account mute expiry")?;

    Ok(Some(AccountAuth {
        id: u32::try_from(id).context("account id out of range")?,
        session_key,
        security_level: u8::try_from(security_level).unwrap_or(0),
        mute_until,
        // upstream: `locale = GetLocaleByName(fields[8].GetString())` — an unset or post-classic
        // name resolves to the default locale rather than failing the login.
        locale: Locale::by_name(&locale),
    }))
}

/// An account's `CMSG_WHOIS` contact fields: `(username, email, last_ip)`, each as plain text (the
/// `inet` `last_ip` is cast). A `NULL` email/last-ip becomes `""`; the formatter renders blanks as
/// `"Unknown"`. upstream: the `SELECT username, email, ip ...` in `HandleWhoisOpcode`.
async fn whois_account(pool: &PgPool, account_id: u32) -> Result<Option<(String, String, String)>> {
    let id = i32::try_from(account_id).context("account id out of range")?;
    let row = sqlx::query!(
        "SELECT username, email, last_ip::text AS last_ip FROM realm.account WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
    .context("querying account for whois")?;
    Ok(row.map(|row| {
        (
            row.username,
            row.email.unwrap_or_default(),
            row.last_ip.unwrap_or_default(),
        )
    }))
}

/// How much of an inbound packet's debug form the socket trace keeps.
const SOCKET_TRACE_IN_CHARS: usize = 160;

/// Whether every frame on a real client's socket is logged (`OMANGOS_TRACE_SOCKET` set to anything
/// but empty or `0`): each server packet as it is written, after compression (opcode, length), and
/// each in-world client packet as it is read. A diagnostic for client crashes the client gives no
/// reason for: the last frames before the drop say what it choked on. Bots have no socket, so only
/// human sessions are traced. Read once.
fn socket_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("OMANGOS_TRACE_SOCKET").is_ok_and(|v| !v.is_empty() && v != "0")
    })
}

/// Whether the socket trace also logs every outgoing packet's body in hex, before compression
/// (`OMANGOS_TRACE_SOCKET=hex`): to diff what two characters' clients are sent byte for byte when
/// one of them crashes and the other doesn't.
fn socket_trace_hex() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("OMANGOS_TRACE_SOCKET").is_ok_and(|v| v == "hex"))
}

/// `bytes` as lowercase hex, two digits each.
fn hex_bytes(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    /// `LANG_ADDON` traffic is neither mute-gated nor counted by flood control; every other
    /// language is, except the AFK/DND toggles.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode` — `if (lang ==
    /// LANG_ADDON) {...} // LANG_ADDON should not be changed nor be affected by flood control else
    /// { ... CanSpeak() ... UpdateSpeakTime(); }`
    #[test]
    fn addon_messages_skip_mute_and_flood_control() {
        use wire::server::chat::{CHAT_MSG_AFK, CHAT_MSG_PARTY, LANG_ADDON};
        assert!(
            !super::is_flood_controlled_chat(CHAT_MSG_PARTY, LANG_ADDON),
            "an addon frame is exempt"
        );
        assert!(
            super::is_flood_controlled_chat(CHAT_MSG_PARTY, 0),
            "a universal party line is counted"
        );
        assert!(
            !super::is_flood_controlled_chat(CHAT_MSG_AFK, 0),
            "the AFK toggle is exempt"
        );
    }

    /// The world-router intercept takes every tier from the per-leaf table, never a literal.
    ///
    /// Eleven hand-written guards had drifted from it in BOTH directions, and the second one is the
    /// easier to miss: `.scourge` was gated at GAMEMASTER while every row of `scourgeInvasionTable`
    /// and its parent is `SEC_ADMINISTRATOR` (`Chat.cpp:851-858`, `:1018`) — a privilege escalation,
    /// because the router's literal passes FIRST and the correct map-side gate is never reached.
    /// `.guild` was gated at ADMINISTRATOR while all five rows are `SEC_GAMEMASTER`
    /// (`Chat.cpp:343-347`, head `:932`) — the opposite, and a GM who should have been allowed it
    /// was refused.
    ///
    /// The third assertion is the one that keeps the other two honest: replacing the whole check
    /// with "always allow" would satisfy the first two and must not satisfy this.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp — the command table's security column, which
    /// `ChatHandler::FindCommand` is the sole consumer of.
    #[test]
    fn the_world_router_takes_its_tiers_from_the_leaf_table() {
        use world_core::commands::{GmCommand, parse, security};

        let tier = |line: &str| parse(line).expect("parses").required_level();

        // Was GAMEMASTER here; the table says ADMINISTRATOR.
        assert_eq!(tier("scourge on"), security::ADMINISTRATOR);
        // Was ADMINISTRATOR here; the table says GAMEMASTER.
        assert_eq!(tier("guild create \"Foo\""), security::GAMEMASTER);
        // Unchanged, and must stay unchanged — this is what "always allow" would break.
        assert_eq!(tier("gm list"), security::ADMINISTRATOR);
        assert_eq!(tier("kick Someone"), security::GAMEMASTER);
        assert_eq!(tier("notify hello"), security::MODERATOR);
        assert_eq!(tier("saveall"), security::MODERATOR);
        // `.announce` carried no literal at all — it rode the outer `security_level > 0`, correct
        // only because MODERATOR happens to be 1. Now it is stated.
        assert_eq!(tier("announce hello"), security::MODERATOR);
        assert!(matches!(
            parse("announce hello"),
            Ok(GmCommand::Announce { .. })
        ));
    }

    use super::*;

    /// What [`authenticate`] put on the wire, and whether it admitted the session, for a throwaway
    /// account that holds a valid realmd session key and has been through `prepare` (a ban row, a
    /// security level), connecting from loopback address `client_ip` to a realm whose
    /// `PlayerLimit` is `player_limit`.
    async fn auth_attempt(
        client_ip: std::net::Ipv4Addr,
        player_limit: i32,
        prepare: impl AsyncFnOnce(&PgPool, i32) -> Result<()>,
    ) -> Result<(Vec<u8>, bool)> {
        use tokio::io::AsyncReadExt as _;

        let pool = test_pool().await?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let username = format!("AUTHT{}", nanos % 1_000_000_000);
        let normalized = NormalizedString::new(username.clone())?;
        let key = [0x5A_u8; 40];
        let (account_id,): (i32,) = sqlx::query_as(
            "INSERT INTO realm.account (username, salt, password_verifier, session_key) \
             VALUES ($1, $2, $3, $4) RETURNING id",
        )
        .bind(&username)
        .bind(&[0_u8; 32][..])
        .bind(&[0_u8; 32][..])
        .bind(&key[..])
        .fetch_one(&pool)
        .await
        .context("inserting test account")?;
        let prepared = prepare(&pool, account_id).await;

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let socket = tokio::net::TcpSocket::new_v4()?;
        socket.bind(std::net::SocketAddr::from((client_ip, 0)))?;
        let mut client = socket.connect(listener.local_addr()?).await?;
        let (mut server, _) = listener.accept().await?;
        let proof_seed = ProofSeed::new();
        let client_seed = ProofSeed::new();
        let client_seed_value = client_seed.seed();
        let (client_proof, _client_crypto) =
            client_seed.into_client_header_crypto(&normalized, key, proof_seed.seed());
        let session = wire::auth_session::AuthSession {
            build: 5875,
            server_id: 0,
            username,
            client_seed: client_seed_value,
            client_proof,
            addon_info: Vec::new(),
        };
        let outcome = if prepared.is_ok() {
            authenticate(
                &mut server,
                &pool,
                proof_seed,
                &session,
                DbcLocales::default(),
                &world_core::login_queue::LoginQueue::new(player_limit),
            )
            .await
        } else {
            Ok(None)
        };
        drop(server);
        let mut sent = Vec::new();
        client.read_to_end(&mut sent).await?;
        sqlx::query("DELETE FROM realm.account WHERE id = $1")
            .bind(account_id)
            .execute(&pool)
            .await?;
        prepared?;
        Ok((sent, outcome?.is_some()))
    }

    /// The dev Postgres the DB-backed auth tests run against.
    async fn test_pool() -> Result<PgPool> {
        db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await
        .context("connecting to Postgres")
    }

    /// The loopback address every auth test but the IP-ban one connects from.
    const LOOPBACK: std::net::Ipv4Addr = std::net::Ipv4Addr::LOCALHOST;
    /// The loopback address the IP-ban test bans and connects from.
    const BANNED_LOOPBACK: std::net::Ipv4Addr = std::net::Ipv4Addr::new(127, 0, 0, 77);

    /// A plaintext `SMSG_AUTH_RESPONSE` carrying the single result byte `code`: big-endian size
    /// (opcode + body), little-endian opcode `0x1EE`, then the byte.
    fn auth_refusal(code: u8) -> Vec<u8> {
        vec![0x00, 0x03, 0xEE, 0x01, code]
    }

    /// The world auth session re-checks the account ban, so an account banned AFTER its realmd logon
    /// wrote the session key is refused with the one-byte `AUTH_BANNED` (0x1C), in clear, before
    /// the proof is even looked at — not admitted on the still-valid key.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:417-433);
    /// `AUTH_BANNED = 0x1C` at classic/src/game/Globals/SharedDefines.h:1775.
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn a_banned_account_is_refused_with_auth_banned() -> Result<()> {
        let (sent, admitted) = auth_attempt(LOOPBACK, 100, async |pool: &PgPool, account_id| {
            // `expires_at = banned_at`: a permanent ban.
            sqlx::query(
                "INSERT INTO realm.account_banned \
                   (account_id, banned_at, expires_at, banned_by, reason) \
                 VALUES ($1, now(), now(), 'test', 'test')",
            )
            .bind(account_id)
            .execute(pool)
            .await?;
            Ok(())
        })
        .await?;
        assert_eq!(sent, auth_refusal(0x1C), "the one-byte AUTH_BANNED refusal");
        assert!(!admitted, "a banned account is not admitted");
        Ok(())
    }

    /// A ban that has been lifted (`active = false`) or has run out no longer refuses the account:
    /// the same predicate realmd uses, so the refusal above is the ban and not the test account.
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn a_lifted_or_expired_ban_does_not_refuse_the_account() -> Result<()> {
        let (sent, admitted) = auth_attempt(LOOPBACK, 100, async |pool: &PgPool, account_id| {
            sqlx::query(
                "INSERT INTO realm.account_banned \
                   (account_id, banned_at, expires_at, banned_by, reason, active) \
                 VALUES ($1, now(), now(), 'test', 'lifted', false), \
                        ($1, now() - interval '2 days', now() - interval '1 day', 'test', 'expired', true)",
            )
            .bind(account_id)
            .execute(pool)
            .await?;
            Ok(())
        })
        .await?;
        assert!(admitted, "a lifted or expired ban is not in force");
        assert!(sent.is_empty(), "nothing is refused: {sent:02X?}");
        Ok(())
    }

    /// A banned connecting ADDRESS refuses the session too: upstream's query is the account ban
    /// `UNION` the IP ban.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:418-422)
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn a_banned_address_is_refused_with_auth_banned() -> Result<()> {
        // A loopback address of its own, so the ban cannot refuse the other tests running beside
        // it; a temporary one-minute ban keeps a crashed run from leaving it banned for long, and
        // the row is deleted either way.
        let attempt = auth_attempt(BANNED_LOOPBACK, 100, async |pool: &PgPool, _| {
            sqlx::query(
                "INSERT INTO realm.ip_banned (ip, banned_at, expires_at, banned_by, reason) \
                 VALUES ('127.0.0.77'::inet, now(), now() + interval '1 minute', 'test', 'ip-ban-test')",
            )
            .execute(pool)
            .await?;
            Ok(())
        })
        .await;
        sqlx::query("DELETE FROM realm.ip_banned WHERE reason = 'ip-ban-test'")
            .execute(&test_pool().await?)
            .await?;
        let (sent, admitted) = attempt?;
        assert_eq!(sent, auth_refusal(0x1C), "the one-byte AUTH_BANNED refusal");
        assert!(!admitted, "a session from a banned address is not admitted");
        Ok(())
    }

    /// A realm locked to a minimum security level (`PlayerLimit = -2`) refuses a lower account with
    /// the one-byte `AUTH_UNAVAILABLE` (0x10), and admits one at the limit.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession` (:435-447);
    /// `AUTH_UNAVAILABLE = 0x10` at classic/src/game/Globals/SharedDefines.h:1763.
    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn an_account_below_the_realms_security_limit_is_refused_with_auth_unavailable()
    -> Result<()> {
        let limit = -2;
        let (sent, admitted) = auth_attempt(LOOPBACK, limit, async |pool: &PgPool, account_id| {
            sqlx::query("UPDATE realm.account SET security_level = 1 WHERE id = $1")
                .bind(account_id)
                .execute(pool)
                .await?;
            Ok(())
        })
        .await?;
        assert_eq!(
            sent,
            auth_refusal(0x10),
            "the one-byte AUTH_UNAVAILABLE refusal"
        );
        assert!(!admitted, "an account below the limit is not admitted");

        let (sent, admitted) = auth_attempt(LOOPBACK, limit, async |pool: &PgPool, account_id| {
            sqlx::query("UPDATE realm.account SET security_level = 2 WHERE id = $1")
                .bind(account_id)
                .execute(pool)
                .await?;
            Ok(())
        })
        .await?;
        assert!(admitted, "an account at the limit is admitted");
        assert!(sent.is_empty(), "nothing is refused: {sent:02X?}");
        Ok(())
    }

    /// A flood config with a small burst so the tests read clearly: 3 messages per 10 s, 5 s mute.
    fn flood_cfg() -> world_core::config::Chat {
        world_core::config::Chat {
            flood_message_count: 3,
            flood_message_delay: 10,
            flood_mute_time: 5,
            ..world_core::config::Chat::default()
        }
    }

    #[test]
    fn flood_filter_mutes_a_rapid_burst() {
        // Arrange
        use std::time::Duration;
        let cfg = flood_cfg();
        let base = std::time::Instant::now();
        let mut flood = FloodFilter::new(base);

        // Act — one priming message, then three more inside the delay window.
        flood.record(base, &cfg);
        flood.record(base + Duration::from_millis(100), &cfg);
        flood.record(base + Duration::from_millis(200), &cfg);
        flood.record(base + Duration::from_millis(300), &cfg);

        // Assert — muted now, free again once MuteTime elapses.
        assert!(!flood.can_speak(base + Duration::from_millis(300)));
        assert!(flood.can_speak(base + Duration::from_secs(6)));
    }

    /// The `CanSpeak` gate both the chat and the text-emote handlers run: an account mute and a
    /// live flood mute each refuse, with upstream's `LANG_WAIT_BEFORE_SPEAKING` notice.
    #[test]
    fn speech_refusal_covers_account_and_flood_mutes() {
        use std::time::Duration;
        let cfg = flood_cfg();
        let base = std::time::Instant::now();
        let free = FloodFilter::new(base);
        assert_eq!(speech_refusal(None, &free, 1_000, base), None);
        assert_eq!(
            speech_refusal(Some(999), &free, 1_000, base),
            None,
            "an expired mute no longer refuses"
        );
        assert_eq!(
            speech_refusal(Some(1_030), &free, 1_000, base).as_deref(),
            Some("You must wait 30 Second(s). before speaking again."),
            "LANG_WAIT_BEFORE_SPEAKING with secsToTimeString's long form"
        );
        let mut flooded = FloodFilter::new(base);
        for offset in 0..4 {
            flooded.record(base + Duration::from_millis(offset * 100), &cfg);
        }
        assert!(
            speech_refusal(None, &flooded, 1_000, base + Duration::from_millis(300))
                .is_some_and(|notice| notice.starts_with("You must wait ")),
            "a flood mute is the same m_muteTime"
        );
    }

    /// Every chat box upstream parses commands in reaches the world-routed commands, so a GM's
    /// `.mute` typed into a whisper, party, raid or guild line runs instead of being said; raid
    /// warnings, battleground lines and channels never parse one.
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `HandleMessagechatOpcode`
    #[test]
    fn world_commands_run_from_every_chat_box_upstream_parses() {
        use wire::server::chat as chat_wire;
        for parses in [
            chat_wire::CHAT_MSG_SAY,
            chat_wire::CHAT_MSG_YELL,
            chat_wire::CHAT_MSG_EMOTE,
            chat_wire::CHAT_MSG_WHISPER,
            chat_wire::CHAT_MSG_PARTY,
            chat_wire::CHAT_MSG_GUILD,
            chat_wire::CHAT_MSG_OFFICER,
            chat_wire::CHAT_MSG_RAID,
            chat_wire::CHAT_MSG_RAID_LEADER,
        ] {
            assert!(
                chat_type_runs_commands(parses),
                "type {parses} parses commands"
            );
        }
        for plain in [
            chat_wire::CHAT_MSG_RAID_WARNING,
            chat_wire::CHAT_MSG_BATTLEGROUND,
            chat_wire::CHAT_MSG_BATTLEGROUND_LEADER,
            chat_wire::CHAT_MSG_CHANNEL,
            chat_wire::CHAT_MSG_AFK,
        ] {
            assert!(!chat_type_runs_commands(plain), "type {plain} does not");
        }
        let gm = world_core::commands::security::GAMEMASTER;
        assert!(matches!(
            world_routed_command(".mute Spammer 30", gm),
            Some(world_core::commands::GmCommand::Mute { .. })
        ));
        assert!(
            world_routed_command(".mute Spammer 30", 0).is_none(),
            "a plain player's dot-text never reaches the world router"
        );
        assert!(
            world_routed_command(".gps", gm).is_none(),
            "a map-side command is left to the map"
        );
    }

    #[test]
    fn flood_filter_allows_paced_messages() {
        // Arrange
        use std::time::Duration;
        let cfg = flood_cfg();
        let base = std::time::Instant::now();
        let mut flood = FloodFilter::new(base);

        // Act — each message lands after the delay window, so the burst counter keeps resetting.
        flood.record(base, &cfg);
        flood.record(base + Duration::from_secs(11), &cfg);
        flood.record(base + Duration::from_secs(22), &cfg);
        flood.record(base + Duration::from_secs(33), &cfg);

        // Assert
        assert!(flood.can_speak(base + Duration::from_secs(33)));
    }

    #[test]
    fn flood_filter_with_zero_count_never_mutes() {
        // Arrange — MessageCount = 0 disables the counter entirely.
        use std::time::Duration;
        let cfg = world_core::config::Chat {
            flood_message_count: 0,
            ..flood_cfg()
        };
        let base = std::time::Instant::now();
        let mut flood = FloodFilter::new(base);

        // Act — a rapid burst that would otherwise trip the mute.
        for offset in 0..10 {
            flood.record(base + Duration::from_millis(offset * 50), &cfg);
        }

        // Assert
        assert!(flood.can_speak(base + Duration::from_millis(500)));
    }

    #[test]
    fn ping_filter_kicks_after_exceeding_the_overspeed_threshold() {
        // Arrange — threshold 2: the streak must exceed 2 before a kick is requested.
        use std::time::Duration;
        let base = std::time::Instant::now();
        let mut ping = PingFilter::new();
        let fast = Duration::from_secs(1);

        // Act — the first ping only seeds the clock; each rapid follow-up grows the streak.
        let mut now = base;
        let first = ping.record(now, 0, 2);
        now += fast;
        let second = ping.record(now, 0, 2); // streak 1
        now += fast;
        let third = ping.record(now, 0, 2); // streak 2 (== max, not yet over)
        now += fast;
        let fourth = ping.record(now, 0, 2); // streak 3 (> max) → kick

        // Assert
        assert!(!first, "the first ping never kicks");
        assert!(!second);
        assert!(!third, "a streak equal to the max is not yet over-speed");
        assert!(fourth, "the streak exceeding the max kicks the session");
    }

    #[test]
    fn ping_filter_resets_the_streak_after_a_slow_ping() {
        // Arrange
        use std::time::Duration;
        let base = std::time::Instant::now();
        let mut ping = PingFilter::new();

        // Act — build a streak of fast pings, then one spaced beyond MIN_PING_INTERVAL.
        let mut now = base;
        ping.record(now, 0, 2);
        now += Duration::from_secs(1);
        ping.record(now, 0, 2); // streak 1
        now += Duration::from_secs(1);
        ping.record(now, 0, 2); // streak 2
        now += MIN_PING_INTERVAL; // a real client's 30 s cadence resets the streak
        let after_slow = ping.record(now, 0, 2);
        now += Duration::from_secs(1);
        let resumed = ping.record(now, 0, 2); // streak back at 1

        // Assert
        assert!(!after_slow, "a slow ping resets the over-speed streak");
        assert!(!resumed, "the streak resumes from zero after the slow ping");
    }

    #[test]
    fn ping_filter_with_zero_threshold_never_kicks() {
        // Arrange — MaxOverspeedPings = 0 disables the guard entirely.
        use std::time::Duration;
        let base = std::time::Instant::now();
        let mut ping = PingFilter::new();

        // Act — a long burst of rapid pings that would otherwise trip any positive threshold.
        let mut kicked = false;
        for step in 0..10 {
            kicked |= ping.record(base + Duration::from_secs(step), 0, 0);
        }

        // Assert
        assert!(!kicked);
    }

    #[test]
    fn ping_filter_stores_the_reported_latency() {
        // Arrange
        let base = std::time::Instant::now();
        let mut ping = PingFilter::new();

        // Act
        ping.record(base, 142, 2);

        // Assert — the latest reported round-trip is retained (upstream: SetLatency).
        assert_eq!(ping.latency, 142);
    }

    /// `normalizePlayerName` title-cases and only refuses an empty name or one over 15 characters:
    /// it trims nothing and refuses no character (the WHOIS lookup then simply finds nobody).
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `normalizePlayerName` (:69-87)
    #[test]
    fn normalizing_a_player_name_title_cases_and_trims_nothing() {
        assert_eq!(normalize_player_name("tHRALL").as_deref(), Some("Thrall"));
        assert_eq!(
            normalize_player_name("  jaina ").as_deref(),
            Some("  jaina ")
        );
        assert_eq!(normalize_player_name("zara9").as_deref(), Some("Zara9"));
        assert_eq!(normalize_player_name("").as_deref(), None);
        assert_eq!(
            normalize_player_name("Fifteencharsabc").as_deref(),
            Some("Fifteencharsabc")
        );
        assert_eq!(normalize_player_name("Sixteencharsabcd").as_deref(), None);
    }

    /// The create/rename name check answers each `CHAR_NAME_*` code where upstream does: empty
    /// or over 15 characters `NO_NAME` (from `normalizePlayerName`), 13-15 `TOO_LONG`, below
    /// `MinPlayerName` `TOO_SHORT`, and a surrounding space — kept, not trimmed — fails the script
    /// rule as `MIXED_LANGUAGES`.
    /// upstream: `HandleCharCreateOpcode` (:392-407) → `normalizePlayerName` + `CheckPlayerName`
    #[test]
    fn the_create_name_check_codes_follow_upstream() {
        let server = world_core::config::Server {
            min_player_name: 2,
            strict_player_names: 0,
            realm_zone: 1,
            ..world_core::config::Server::default()
        };
        assert_eq!(check_player_name("", &server), Err(NameError::NoName));
        assert_eq!(
            check_player_name("Sixteencharsabcd", &server),
            Err(NameError::NoName)
        );
        assert_eq!(
            check_player_name("Thirteenchars", &server),
            Err(NameError::TooLong)
        );
        assert_eq!(check_player_name("X", &server), Err(NameError::TooShort));
        assert_eq!(
            check_player_name(" Jaina", &server),
            Err(NameError::MixedLanguages)
        );
        assert_eq!(
            check_player_name("jaina ", &server),
            Err(NameError::MixedLanguages)
        );
    }

    /// A login whose stored name fails `CheckPlayerName` — too short, too long, mixed scripts — or
    /// is reserved on a player account is refused and flagged for a rename; a GM keeps a reserved
    /// name.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB` (:14103-14110)
    #[test]
    fn a_stored_name_failing_the_name_check_needs_a_rename() {
        world_core::names::install(world_core::names::NameBlocklists::new(
            ["Thrall".to_owned()],
            [],
        ));
        let server = world_core::config::Server {
            min_player_name: 2,
            strict_player_names: 0,
            realm_zone: 1,
            ..world_core::config::Server::default()
        };

        assert!(!stored_name_needs_rename("Arthas", &server, 0));
        assert!(stored_name_needs_rename("X", &server, 0), "too short");
        assert!(
            stored_name_needs_rename("Thirteenchars", &server, 0),
            "too long"
        );
        assert!(stored_name_needs_rename("Ja1na", &server, 0), "a digit");
        assert!(stored_name_needs_rename("Thrall", &server, 0), "reserved");
        assert!(
            !stored_name_needs_rename("Thrall", &server, 1),
            "a GM account keeps a reserved name"
        );
    }

    /// A character-create request that is wrong in more than one way is answered with the first
    /// gate upstream runs: race/class, then appearance, then the name, then the reserved list
    /// (players only).
    /// upstream: classic/src/game/Entities/CharacterHandler.cpp `HandleCharCreateOpcode` (:349-414)
    #[test]
    fn character_create_gates_run_in_upstream_order() {
        world_core::names::install(world_core::names::NameBlocklists::new(
            ["Thrall".to_owned()],
            [],
        ));
        let server = world_core::config::Server {
            min_player_name: 2,
            strict_player_names: 0,
            realm_zone: 1,
            ..world_core::config::Server::default()
        };
        // A human warrior (race 1, class 1) whose look is skin 0 / face 0 / hair 0-0 / beard 0.
        let mut dbc = Dbc::empty();
        dbc.push_race(1, 49, 50, 1);
        dbc.push_class(1);
        for section in [0, 1, 2, 3] {
            dbc.push_char_section(1, 0, section, 0, 0);
        }
        dbc.push_facial_hair_style(1, 0, 0);
        let request = |name: &str| wire::CharCreateRequest {
            name: name.to_owned(),
            race: 1,
            class: 1,
            gender: 0,
            skin: 0,
            face: 0,
            hair_style: 0,
            hair_color: 0,
            facial_hair: 0,
            outfit_id: 0,
        };
        let failed = ResponseCode::CHAR_CREATE_FAILED.get();

        assert_eq!(
            precheck_character_create(&dbc, &server, 0, &request("arthas")),
            Ok("Arthas".to_owned()),
            "the fixture passes every gate"
        );
        assert_eq!(
            precheck_character_create(
                &dbc,
                &server,
                0,
                &wire::CharCreateRequest {
                    class: 2,
                    ..request("")
                }
            ),
            Err(failed),
            "an unknown class beats a bad name"
        );
        assert_eq!(
            precheck_character_create(
                &dbc,
                &server,
                0,
                &wire::CharCreateRequest {
                    face: 9,
                    ..request("")
                }
            ),
            Err(failed),
            "a bad appearance beats a bad name"
        );
        assert_eq!(
            precheck_character_create(
                &dbc,
                &server,
                0,
                &wire::CharCreateRequest {
                    gender: 2,
                    ..request("arthas")
                }
            ),
            Err(failed),
            "a gender no CharSections row carries fails the appearance gate"
        );
        assert_eq!(
            precheck_character_create(&dbc, &server, 0, &request("thrall")),
            Err(NameError::Reserved.code()),
            "a player may not take a reserved name"
        );
        assert_eq!(
            precheck_character_create(&dbc, &server, 1, &request("thrall")),
            Ok("Thrall".to_owned()),
            "a GM may"
        );
        assert_eq!(
            check_rename_name("thrall", &server, 0),
            Err(NameError::Reserved),
            "nor rename to one"
        );
        assert_eq!(NameError::Reserved.code(), 0x49);
    }

    /// A created or renamed character's name must be written in one script `StrictPlayerNames`
    /// admits: at the default `0` any single one of extended Latin, Cyrillic or East Asian, so a
    /// Cyrillic `А` passing for a Latin `A`, a Greek name or a digit is `CHAR_NAME_MIXED_LANGUAGES`;
    /// mask `1` (basic Latin) also refuses `Zoë`.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::CheckPlayerName` (:8204) →
    /// `isValidString`
    #[test]
    fn a_new_name_is_one_script_the_strict_mask_admits() {
        let mut server = world_core::config::Server {
            min_player_name: 2,
            strict_player_names: 0,
            realm_zone: 1,
            ..world_core::config::Server::default()
        };
        assert_eq!(
            check_player_name("arthas", &server),
            Ok("Arthas".to_owned())
        );
        assert_eq!(check_player_name("мишка", &server), Ok("Мишка".to_owned()));
        assert_eq!(check_player_name("Zoë", &server), Ok("Zoë".to_owned()));
        assert_eq!(
            check_player_name("Аrthas", &server),
            Err(NameError::MixedLanguages),
            "a Cyrillic A in front of Latin letters"
        );
        assert_eq!(
            check_player_name("Ωmega", &server),
            Err(NameError::MixedLanguages)
        );
        assert_eq!(
            check_player_name("Zara9", &server),
            Err(NameError::MixedLanguages)
        );

        server.strict_player_names = 1;
        assert_eq!(
            check_player_name("Zoë", &server),
            Err(NameError::MixedLanguages)
        );
        assert_eq!(check_player_name("Zoe", &server), Ok("Zoe".to_owned()));
        assert_eq!(NameError::MixedLanguages.code(), 0x47);
    }

    /// The `CHAR_NAME_*` wire bytes match `SharedDefines.h` exactly — not the typed `WorldResult`
    /// enum, which serializes them two higher (gtker offset). upstream: `SharedDefines.h`.
    #[test]
    fn name_error_bytes_match_the_1_12_codes() {
        assert_eq!(NameError::NoName.code(), 0x43);
        assert_eq!(NameError::TooShort.code(), 0x44);
        assert_eq!(NameError::TooLong.code(), 0x45);
    }

    /// A movement report carrying `flags`, as the client would send it mid-move.
    fn move_message(flags: u32) -> MovementInfo {
        MovementInfo {
            flags,
            ..MovementInfo::default()
        }
    }

    /// A heartbeat reporting `at`, with no transport block.
    fn move_message_at(x: f32, y: f32, z: f32, orientation: f32) -> MovementInfo {
        MovementInfo {
            position: wire::Vector3d { x, y, z },
            orientation,
            ..MovementInfo::default()
        }
    }

    /// A `MovementInfo` at `at` riding a transport with deck offset `deck`.
    fn riding_movement(at: (f32, f32, f32, f32), deck: (f32, f32, f32, f32)) -> MovementInfo {
        MovementInfo {
            flags: wire::MOVEFLAG_ONTRANSPORT,
            transport: Some(wire::TransportPose {
                guid: 0x1FC0_0000_0002_8407,
                pos: wire::Vector3d {
                    x: deck.0,
                    y: deck.1,
                    z: deck.2,
                },
                orientation: deck.3,
            }),
            position: wire::Vector3d {
                x: at.0,
                y: at.1,
                z: at.2,
            },
            orientation: at.3,
            ..MovementInfo::default()
        }
    }

    /// `MaNGOS::IsValidMapCoord` refuses every non-finite coordinate: a hostile or malformed client
    /// that reports `NAN`/`INFINITY` must not relocate the player, and the packet must never reach
    /// the tracked `Player::m_movementInfo` either.
    ///
    /// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::IsValidMapCoord`;
    /// classic/src/game/MotionGenerators/MovementHandler.cpp `WorldSession::VerifyMovementInfo`
    #[test]
    fn a_movement_packet_with_a_non_finite_coordinate_is_refused() {
        // Arrange: one bad slot at a time, on an otherwise-legal Anvilmar position.
        let bad = [
            ("x = NaN", (f32::NAN, 331.0, 382.7, 0.5)),
            ("y = NaN", (-6240.0, f32::NAN, 382.7, 0.5)),
            ("z = NaN", (-6240.0, 331.0, f32::NAN, 0.5)),
            ("o = NaN", (-6240.0, 331.0, 382.7, f32::NAN)),
            ("x = inf", (f32::INFINITY, 331.0, 382.7, 0.5)),
            ("z = -inf", (-6240.0, 331.0, f32::NEG_INFINITY, 0.5)),
            ("o = inf", (-6240.0, 331.0, 382.7, f32::INFINITY)),
        ];

        // Act / Assert
        for (label, (x, y, z, o)) in bad {
            let info = move_message_at(x, y, z, o);
            assert_eq!(
                verify_movement_info(&info),
                Err(MovementReject::InvalidMapCoord),
                "{label} must be refused before any relocation",
            );
        }
    }

    /// The bound is `fabs(c) <= MAP_HALFSIZE - 0.5` BY NUMBER: `MAP_HALFSIZE` is
    /// `(533.33333f * 64) / 2 = 17066.666015625`, so the last accepted coordinate is
    /// `17066.166015625` — and only x/y are bounded, z and o need only be finite.
    ///
    /// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::IsValidMapCoord` / `MAP_HALFSIZE`
    #[test]
    fn the_map_coord_bound_is_map_halfsize_less_a_half_yard() {
        // Arrange
        let limit = 17_066.166_015_625_f64;
        assert!(
            (f64::from(MAP_HALFSIZE) - 0.5 - limit).abs() < f64::EPSILON,
            "MAP_HALFSIZE - 0.5 is the reference's 17066.166015625",
        );

        // Act / Assert
        assert!(is_valid_map_coord(17_066.166), "just inside the bound");
        assert!(is_valid_map_coord(-17_066.166), "and its mirror");
        assert!(!is_valid_map_coord(17_066.2), "just outside the bound");
        assert!(!is_valid_map_coord(-17_066.2), "and its mirror");
        assert!(
            is_valid_map_position(0.0, 0.0, -100_000.0, 12_345.0),
            "z and o are only checked for finiteness, never bounded",
        );
    }

    /// The guard must not reject anything the world legitimately produces — it sits on the same
    /// position pipeline the server-side bots ride. The three positions below are real: the dwarf
    /// start (`playercreateinfo` race 3 / class 3), a bot travel target from
    /// `ai_playerbot_named_location`, and the furthest-out creature spawn magnitudes in the
    /// content DB (|x| 16320.2, |y| 16243.6) — all inside `MAP_HALFSIZE - 0.5`.
    ///
    /// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::IsValidMapCoord`
    #[test]
    fn real_world_and_bot_travel_positions_are_accepted() {
        // Arrange
        let real = [
            ("dwarf start", (-6240.32, 331.033, 382.758, 6.177_16)),
            ("bot travel target", (4554.848, 366.2538, 32.481_487, 2.0)),
            ("furthest content spawn", (16_320.2, 16_243.6, 1402.76, 0.0)),
            (
                "its mirror",
                (-16_320.2, -16_243.6, -1402.76, std::f32::consts::PI),
            ),
        ];

        // Act / Assert
        for (label, (x, y, z, o)) in real {
            assert!(
                verify_movement_info(&MovementInfo {
                    position: wire::Vector3d { x, y, z },
                    orientation: o,
                    ..MovementInfo::default()
                })
                .is_ok(),
                "{label} is a legitimate position and must be accepted",
            );
        }
    }

    /// A rider is checked twice: the deck offset must be deck-local (50/50/100), and the ABSOLUTE
    /// position it implies must itself be a valid map coordinate. The size gate is checked first,
    /// as in the reference, so an absolute-coordinate deck offset still reports the client quirk.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::VerifyMovementInfo` (the `ONTRANSPORT` arm)
    #[test]
    fn a_riders_transport_offset_is_size_gated_then_summed_and_revalidated() {
        // Arrange / Act / Assert
        assert_eq!(
            verify_movement_info(&riding_movement(
                (2050.0, 242.0, 99.0, 0.25),
                (1.0, 1.5, 2.0, 0.5)
            )),
            Ok(()),
            "an ordinary zeppelin rider is accepted",
        );
        assert_eq!(
            verify_movement_info(&riding_movement(
                (2050.0, 242.0, 99.0, 0.25),
                (2050.0, 242.0, 99.0, 0.25)
            )),
            Err(MovementReject::AbsoluteTransportOffset),
            "an absolute-coordinate deck offset is the client quirk, refused by the size gate",
        );
        assert_eq!(
            verify_movement_info(&riding_movement(
                (17_066.0, 242.0, 99.0, 0.25),
                (40.0, 1.5, 2.0, 0.5)
            )),
            Err(MovementReject::InvalidMapCoord),
            "a deck-local offset whose SUM leaves the map is refused",
        );
        assert_eq!(
            verify_movement_info(&riding_movement(
                (2050.0, 242.0, 99.0, 0.25),
                (1.0, 1.5, f32::NAN, 0.5)
            )),
            Err(MovementReject::InvalidMapCoord),
            "a non-finite deck offset poisons the sum and is refused",
        );
    }

    /// `CMSG_LOGOUT_REQUEST` in combat is refused, and the refusal is the 1.12 wire pair
    /// `result = 1` (u32) / `speed = 0` (u8) — the client keeps the player in the world and prints
    /// "You can't log out now."
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    #[test]
    fn logout_in_combat_is_refused_with_the_1_12_response_bytes() {
        // Arrange
        let mut logout = LogoutState::default();

        // Act
        let ((_, body), action) = logout.request(true, false, false);

        // Assert
        assert_eq!(
            action,
            LogoutAction::Denied {
                release_stun: false
            },
            "nothing was counting down, so there is no sit/root to lift"
        );
        assert_eq!(
            body.get(..4),
            Some(&1u32.to_le_bytes()[..]),
            "result = cantLogout ? 1 : 0"
        );
        assert_eq!(body.get(4), Some(&0), "speed = instLogout && !cantLogout");
        assert!(!logout.pending, "a refused request arms no countdown");
    }

    /// A duel is the same `cantLogout` arm as combat (`GetPlayer()->duel`).
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    #[test]
    fn logout_in_a_duel_is_refused() {
        let ((_, body), action) = LogoutState::default().request(true, false, false);
        assert_eq!(
            action,
            LogoutAction::Denied {
                release_stun: false
            },
            "nothing was counting down, so there is no sit/root to lift"
        );
        assert_eq!(body.get(..4), Some(&1u32.to_le_bytes()[..]));
    }

    /// `cantLogout` also covers `MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR`: a player who hits the
    /// logout key mid-jump (or in a long fall) is refused, even while resting — `speed` is
    /// `instLogout && !cantLogout`, so the instant bit is suppressed by the refusal.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    #[test]
    fn logout_while_jumping_or_falling_is_refused() {
        // Arrange
        let mut logout = LogoutState::default();

        // Act — not in combat, not duelling, resting (instant-eligible), but airborne.
        let ((_, body), action) = logout.request(false, true, true);

        // Assert
        assert_eq!(
            action,
            LogoutAction::Denied {
                release_stun: false
            },
            "nothing was counting down, so there is no sit/root to lift"
        );
        assert_eq!(body.get(..4), Some(&1u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(4),
            Some(&0),
            "a refused request never claims an instant logout"
        );
    }

    /// Resting / taxi-flying / a security tier at or above `InstantLogout` leaves the world at once,
    /// with `result = 0` / `speed = 1`.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    #[test]
    fn a_resting_player_logs_out_instantly() {
        // Arrange
        let mut logout = LogoutState::default();

        // Act
        let ((_, body), action) = logout.request(false, false, true);

        // Assert
        assert_eq!(action, LogoutAction::Immediate);
        assert_eq!(body.get(..4), Some(&0u32.to_le_bytes()[..]));
        assert_eq!(body.get(4), Some(&1));
    }

    /// The ordinary case: `result = 0` / `speed = 0`, the player is sat + rooted, and the world exit
    /// happens 20 s later (`ShouldLogOut` = `currTime >= _logoutTime + 20`).
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`;
    /// classic/src/game/Server/WorldSession.h `WorldSession::ShouldLogOut`
    #[test]
    fn an_ordinary_logout_arms_the_twenty_second_countdown() {
        // Arrange
        let mut logout = LogoutState::default();

        // Act
        let ((_, body), action) = logout.request(false, false, false);

        // Assert
        assert_eq!(action, LogoutAction::Countdown);
        assert_eq!(body.get(..4), Some(&0u32.to_le_bytes()[..]));
        assert_eq!(body.get(4), Some(&0));
        assert!(logout.pending);
        assert_eq!(LOGOUT_COUNTDOWN, std::time::Duration::from_secs(20));
    }

    /// A refused request also disarms a countdown started earlier (`LogoutRequest(0)`): a player who
    /// starts logging out and is then pulled into combat must not still drop out of the world when
    /// the 20 s elapse.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    /// (the `cantLogout` → `LogoutRequest(0)` arm)
    #[test]
    fn a_refused_request_disarms_a_running_countdown() {
        // Arrange — an ordinary logout is already counting down.
        let mut logout = LogoutState::default();
        let (_, action) = logout.request(false, false, false);
        assert_eq!(action, LogoutAction::Countdown);

        // Act — a mob pulls the player into combat and they press logout again.
        let (_, action) = logout.request(true, false, false);

        // Assert
        assert!(matches!(action, LogoutAction::Denied { .. }));
        assert!(
            !logout.pending,
            "LogoutRequest(0) cancels the pending logout, so the countdown must not fire",
        );
    }

    /// A refusal that disarms a running countdown lifts that countdown's sit/root with it. Upstream
    /// leaves the player sat, rooted and stunned with no countdown left to end it (see
    /// `UPSTREAM_BUGS.md` (A refused logout leaves the countdown's stun in place)); only a later
    /// `CMSG_LOGOUT_CANCEL` would free them.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutRequestOpcode`
    /// (the `cantLogout` arm) / `HandleLogoutCancelOpcode` (`SetStunnedByLogout(false)`)
    #[test]
    fn a_refused_request_releases_the_stun_of_the_countdown_it_disarms() {
        // Arrange — an ordinary logout is counting down: the player is sat and rooted.
        let mut logout = LogoutState::default();
        let (_, action) = logout.request(false, false, false);
        assert_eq!(action, LogoutAction::Countdown);

        // Act — pulled into combat, the player presses logout again and is refused.
        let (_, action) = logout.request(true, false, false);

        // Assert
        assert_eq!(
            action,
            LogoutAction::Denied { release_stun: true },
            "the countdown that sat and rooted the player is gone, so its stun must go too",
        );
    }

    /// `CMSG_LOGOUT_CANCEL` releases the sit/root unconditionally. Upstream calls
    /// `SetStunnedByLogout(false)` with no pending-logout test, and `Unit::SetStunned`'s
    /// `(logout && !apply)` term makes the un-stun body run even when nothing was pending.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutCancelOpcode`;
    /// classic/src/game/Entities/Unit.cpp `Unit::SetStunned` / `Unit::SetStunnedByLogout`
    #[test]
    fn logout_cancel_releases_the_root_even_with_no_countdown_pending() {
        // Arrange — a countdown that a combat-refusal then disarmed.
        let mut logout = LogoutState::default();
        logout.request(false, false, false);
        logout.request(true, false, false);
        assert!(!logout.pending);

        // Act
        let release = logout.cancel();

        // Assert
        assert!(
            release,
            "the cancel must unroot and stand the player up even with no countdown armed",
        );
        assert!(!logout.pending);
    }

    /// A cancel during the countdown disarms it and releases the root.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleLogoutCancelOpcode`
    #[test]
    fn logout_cancel_disarms_the_countdown() {
        let mut logout = LogoutState::default();
        logout.request(false, false, false);
        assert!(logout.cancel());
        assert!(!logout.pending);
    }

    /// The tracked movement flags follow the client: a jump sets the airborne bit, and the packet
    /// that lands clears it again.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoverRelocation`; classic/src/game/Entities/Object.h `MovementFlags`
    #[test]
    fn jump_and_fall_flags_are_read_off_the_movement_packet() {
        // Arrange — the bits by number, so a moved constant fails here.
        let jumping = 0x0000_2000_u32;
        let falling_far = 0x0000_4000;
        let walking = 0x0000_0001;

        // Act / Assert
        assert!(jump_or_fall_flags(move_message(jumping).flags));
        assert!(jump_or_fall_flags(move_message(falling_far).flags));
        assert!(!jump_or_fall_flags(move_message(walking).flags));
        assert!(
            !jump_or_fall_flags(move_message(!(jumping | falling_far)).flags),
            "only JUMPING and FALLINGFAR are airborne; every other bit set at once must not be",
        );
    }

    /// The logout sit is gated on `movementFlagsMask | MOVEFLAG_SWIMMING |
    /// MOVEFLAG_SPLINE_ENABLED`, NOT on `movementOrTurningFlagsMask` (the constant one line below
    /// it in `Object.h`): a turning player still sits, a running or swimming one is rooted
    /// standing.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetStunnedByLogout`;
    /// classic/src/game/Entities/Object.h `movementFlagsMask`
    #[test]
    fn logout_sit_gate_is_the_movement_mask_not_the_moving_or_turning_mask() {
        // Arrange — every bit of the mask, by number.
        let blockers = [
            ("FORWARD", 0x0000_0001_u32),
            ("BACKWARD", 0x0000_0002),
            ("STRAFE_LEFT", 0x0000_0004),
            ("STRAFE_RIGHT", 0x0000_0008),
            ("PITCH_UP", 0x0000_0040),
            ("PITCH_DOWN", 0x0000_0080),
            ("JUMPING", 0x0000_2000),
            ("FALLINGFAR", 0x0000_4000),
            ("SWIMMING", 0x0020_0000),
            ("SPLINE_ENABLED", 0x0040_0000),
            ("SPLINE_ELEVATION", 0x0400_0000),
        ];

        // Act / Assert
        for (name, flags) in blockers {
            assert!(
                !logout_sit_eligible(move_message(flags).flags),
                "{name} ({flags:#010X}) is in the sit mask, so the player must be rooted standing",
            );
        }
        for (name, flags) in [
            ("nothing", 0x0000_0000_u32),
            ("TURN_LEFT", 0x0000_0010),
            ("TURN_RIGHT", 0x0000_0020),
            ("WALK_MODE", 0x0000_0100),
        ] {
            assert!(
                logout_sit_eligible(move_message(flags).flags),
                "{name} ({flags:#010X}) is outside movementFlagsMask, so the player still sits",
            );
        }
    }

    /// The body of the named top-level function as source text, from its signature to the next
    /// top-level `fn`/`async fn`.
    fn function_body(signature: &str) -> &'static str {
        const SRC: &str = include_str!("server.rs");
        let start = SRC.find(signature).expect("the function is defined");
        let tail = SRC
            .get(start + signature.len()..)
            .expect("the split point is a char boundary");
        let body_end = ["\nfn ", "\nasync fn "]
            .iter()
            .filter_map(|marker| tail.find(marker))
            .min()
            .expect("another function follows it");
        tail.get(..body_end).expect("body_end is a char boundary")
    }

    /// The body of `run_in_world` — the async half of the in-world loop, which owns the socket —
    /// as source text. It holds the whole in-world dispatch: an opcode absent from this body falls
    /// through to the `unhandled in-world opcode` warning instead of reaching a handler.
    fn run_in_world_body() -> &'static str {
        function_body("\nasync fn run_in_world")
    }

    /// The wire-migration ledger names every opcode the dispatch still hands to
    /// `wow_world_messages`, and it must not drift from the dispatch it describes.
    ///
    /// `docs/porting/WIRE_MIGRATION.tsv` is the burn-down for taking the 1.12.1 protocol off the
    /// dependency (see `crates/wire/FORK.md`). Its `legacy` count is the number that has to reach
    /// zero, so it is only worth anything if it stays true: a ledger that quietly under-counts
    /// reads as progress, and one that over-counts sends someone to migrate an opcode that is
    /// already done. Both are the failure this repo has hit before with hand-maintained lists.
    ///
    /// The inbound half is finished — `wire::read_client_message` answers every in-world opcode
    /// and this file names no `ClientOpcodeMessage::` variant at all — so the two guards are:
    /// every inbound row reads `wire`, and nothing here dispatches a typed variant without a row
    /// to match. Re-introduce a typed arm and the second one fails until the ledger is regenerated
    /// (`python3 docs/porting/wire_migration_ledger.py`), which is the point.
    #[test]
    fn the_ledger_matches_the_dispatch() {
        // The whole file's PRODUCTION half, not just the in-world dispatch: the char-select and
        // queued-session loops match their own opcodes, and the ledger covers every opcode the
        // dependency still decodes wherever it is handled.
        //
        // Cut at `mod tests` deliberately. A test that merely NAMES an opcode is not the dispatch
        // decoding it — that mention alone used to demand a `legacy` row for an opcode the wire
        // layer reads. Same mistake the ledger's own `native` scan made in the other direction.
        const WHOLE_FILE: &str = include_str!("server.rs");
        let src = WHOLE_FILE
            .split_once("\nmod tests")
            .map_or(WHOLE_FILE, |(code, _)| code);
        let ledger = include_str!("../../../docs/porting/WIRE_MIGRATION.tsv");
        let inbound: Vec<(&str, &str)> = ledger
            .lines()
            .skip(1)
            .filter_map(|line| {
                let mut cols = line.split('\t');
                let _opcode = cols.next()?;
                let direction = cols.next()?;
                let _family = cols.next()?;
                let symbol = cols.next()?;
                let status = cols.nth(1)?;
                (direction == "inbound").then_some((symbol, status))
            })
            .collect();

        let unfinished: Vec<&str> = inbound
            .iter()
            .filter(|(_, status)| *status != "wire")
            .map(|(symbol, _)| *symbol)
            .collect();
        assert!(
            unfinished.is_empty(),
            "the inbound protocol is fully migrated; these rows say otherwise, so either the \
             ledger is stale (regenerate it) or an opcode went back to the dependency: \
             {unfinished:?}",
        );

        let listed: std::collections::BTreeSet<&str> =
            inbound.iter().map(|(symbol, _)| *symbol).collect();
        let dispatched: std::collections::BTreeSet<&str> = src
            .match_indices("ClientOpcodeMessage::")
            .map(|(at, marker)| {
                let rest = src.get(at + marker.len()..).unwrap_or_default();
                let end = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(rest.len());
                rest.get(..end).unwrap_or_default()
            })
            // Variants are SCREAMING_SNAKE; the associated readers (`tokio_read_encrypted`,
            // ...) are snake_case and are not opcodes.
            .filter(|name| name.starts_with(|c: char| c.is_ascii_uppercase()))
            .collect();

        let missing: Vec<_> = dispatched.difference(&listed).copied().collect();
        assert!(
            missing.is_empty(),
            "dispatched but absent from WIRE_MIGRATION.tsv (the ledger under-counts the work \
             left, which reads as progress that did not happen): {missing:?}",
        );
    }

    /// `0x02E7 CMSG_WARDEN_DATA` must reach a dispatch arm, not the unhandled fallthrough. In the
    /// stock reference build (no `USE_ANTICHEAT`) `HandleWardenDataOpcode` forwards the body to
    /// `NullSessionAnticheat::WardenPacket`, whose whole body is `{}` — the packet is read and
    /// dropped — so consuming it here *is* the reference behaviour, and the fallthrough's warning
    /// is not.
    ///
    /// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::HandleWardenDataOpcode`
    /// (via classic/src/game/Anticheat/Anticheat.hpp `NullSessionAnticheat::WardenPacket`).
    #[test]
    fn warden_data_is_dispatched_rather_than_reaching_the_unhandled_fallthrough() {
        // Consumed one layer earlier now: the wire reader answers it with `ClientPacket::Ignored`,
        // which the in-world loop drops without a warning.
        const WIRE_SRC: &str = include_str!("../../../crates/wire/src/lib.rs");
        assert!(
            WIRE_SRC.contains("opcode: CMSG_WARDEN_DATA,"),
            "CMSG_WARDEN_DATA is not consumed by the wire layer, so it is logged as an unhandled \
             in-world opcode; the reference's stock build reads and drops it",
        );
    }

    /// `0x004A CMSG_PLAYER_LOGOUT` must reach a dispatch arm. The reference's whole handler is a
    /// `DEBUG_LOG` — the packet is read and dropped — so consuming it here *is* the reference
    /// behaviour, and the `unhandled in-world opcode` warning is not.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandlePlayerLogoutOpcode`
    #[test]
    fn player_logout_is_dispatched_rather_than_reaching_the_unhandled_fallthrough() {
        // Consumed one layer earlier: the wire reader answers it with `ClientPacket::PlayerLogout`,
        // which the in-world loop drops without a warning.
        const WIRE_SRC: &str = include_str!("../../../crates/wire/src/lib.rs");
        assert!(
            WIRE_SRC.contains("(CMSG_PLAYER_LOGOUT, || ClientPacket::PlayerLogout)"),
            "CMSG_PLAYER_LOGOUT is not consumed by the wire layer, so it is logged as an \
             unhandled in-world opcode; the reference reads and drops it",
        );
    }

    /// `0x02D1 CMSG_MOVE_NOT_ACTIVE_MOVER` must reach a dispatch arm. The reference reads the old
    /// mover's guid plus a `MovementInfo` and, unless the session still client-controls that mover,
    /// adopts the info as `_player->m_movementInfo` when not taxi-flying; the fallthrough's
    /// `unhandled in-world opcode` warning is not that.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveNotActiveMoverOpcode`
    #[test]
    fn move_not_active_mover_is_dispatched() {
        // It arrives as a `MovementPacket` (it carries a `MovementInfo`), so its arm is keyed on
        // the opcode inside `handle_movement` rather than on a variant name.
        assert!(
            function_body("\nfn handle_movement").contains("map.move_not_active_mover("),
            "CMSG_MOVE_NOT_ACTIVE_MOVER has no arm in handle_movement, so the mover hand-back at \
             the end of a possess is never absorbed",
        );
    }

    /// `0x0171 CMSG_MOUNTSPECIAL_ANIM` must reach a dispatch arm. The reference broadcasts
    /// `SMSG_MOUNTSPECIAL_ANIM{guid}` to the observers around the sender; the fallthrough's warning
    /// is not that.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMountSpecialAnimOpcode`
    #[test]
    fn mountspecial_anim_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::MountSpecialAnim"),
            "CMSG_MOUNTSPECIAL_ANIM has no arm in run_in_world, so the mount-special key does \
             nothing for a real player",
        );
    }

    /// `0x0102 CMSG_EMOTE` must reach a dispatch arm. It is a different opcode from the handled
    /// `0x0104 CMSG_TEXT_EMOTE`: this is the client's hardcoded wave/none animation, and the only
    /// emote path that fires `AURA_INTERRUPT_FLAG_ANIM_CANCELS`.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleEmoteOpcode`
    #[test]
    fn emote_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::Emote {"),
            "CMSG_EMOTE has no arm in run_in_world; CMSG_TEXT_EMOTE is a different opcode (and a \
             different variant, `TextEmote`) and not a substitute",
        );
    }

    /// `0x013E CMSG_SET_TARGET_OBSOLETE` must reach a dispatch arm. Despite the `_OBSOLETE` name the
    /// 1.12 table row is `STATUS_LOGGEDIN` with a live handler that sets the target guid and makes
    /// the target's faction visible in the reputation pane. Now parsed in the wire layer, so its
    /// arm lives in `run_in_world`'s `wire::ClientPacket` match rather than `handle_in_world`.
    ///
    /// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleSetTargetOpcode`
    #[test]
    fn set_target_obsolete_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::SetTarget"),
            "SetTarget has no inbound arm in run_in_world, so a faction met only by \
             targeting never becomes visible",
        );
    }

    /// `0x01F2 MSG_TABARDVENDOR_ACTIVATE` must reach a dispatch arm — the client sends it directly
    /// when re-opening the tabard designer without re-running gossip, and the port only ever emitted
    /// it from the gossip option. Now parsed in the wire layer, so its arm lives in
    /// `run_in_world`'s `wire::ClientPacket` match rather than `handle_in_world`.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp
    /// `WorldSession::HandleTabardVendorActivateOpcode`
    #[test]
    fn tabardvendor_activate_is_dispatched_inbound() {
        assert!(
            run_in_world_body().contains("TabardVendorActivate"),
            "TabardVendorActivate has no inbound arm in run_in_world, so re-opening the \
             designer yields no panel",
        );
    }

    /// `0x02CE CMSG_MOVE_TIME_SKIPPED` must reach a dispatch arm. The client sends it on every clock
    /// jump (alt-tab, zone load, lag spike) and the reference relays `MSG_MOVE_TIME_SKIPPED`
    /// (`0x0319`) to the observers around the mover.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveTimeSkippedOpcode`
    #[test]
    fn move_time_skipped_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::MoveTimeSkipped"),
            "CMSG_MOVE_TIME_SKIPPED has no arm in run_in_world, so observers never receive the \
             MSG_MOVE_TIME_SKIPPED relay",
        );
    }

    /// `0x026A CMSG_SET_ACTIVE_MOVER` must reach a dispatch arm. The reference's handler is
    /// validation-only — it logs an error when the claimed mover disagrees with `GetMover()` — and
    /// that diagnostic is the whole of its stock-build behaviour.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleSetActiveMoverOpcode`
    #[test]
    fn set_active_mover_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::SetActiveMover"),
            "CMSG_SET_ACTIVE_MOVER has no arm in run_in_world, so the port runs no \
             mover-agreement check at all",
        );
    }

    /// `0x0225 CMSG_CHAT_IGNORED` must reach a dispatch arm. The guid in the body is the *whisperer*
    /// — the session that receives the `CHAT_MSG_IGNORED` notice — and the notice names the sender
    /// of this opcode, i.e. the player doing the ignoring.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleChatIgnoredOpcode`
    #[test]
    fn chat_ignored_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::ChatIgnored"),
            "CMSG_CHAT_IGNORED has no arm in run_in_world, so whispering an ignoring player \
             produces no 'you are being ignored' reply",
        );
    }

    /// `0x0190 CMSG_QUESTGIVER_CANCEL` must reach a dispatch arm. The reference's whole handler is
    /// `_player->GetPlayerMenu()->CloseGossip()`, and `PlayerMenu::CloseGossip` is exactly one
    /// empty-bodied `SMSG_GOSSIP_COMPLETE` (`0x017E`, `Opcodes.h:420`) to the requesting session —
    /// it does *not* clear the menu (`ClearMenus` runs only from `~PlayerMenu`), so the port must
    /// not clear it either.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestgiverCancel`
    /// (via classic/src/game/Entities/GossipDef.cpp `PlayerMenu::CloseGossip`)
    #[test]
    fn questgiver_cancel_is_dispatched() {
        assert!(
            run_in_world_body().contains("ClientPacket::QuestGiverCancel"),
            "CMSG_QUESTGIVER_CANCEL has no arm in the in-world loop, so escaping out of a quest \
             dialog never closes the client's gossip window",
        );
        assert_eq!(
            SMSG_GOSSIP_COMPLETE, 0x017E,
            "SMSG_GOSSIP_COMPLETE is 0x17E (Opcodes.h:420), not whatever its name suggests",
        );
    }

    /// The four opcodes that close the quest-sharing circuit and the self-resurrect popup must all
    /// reach a dispatch arm. Opcode numbers re-read from `Opcodes.h` rather than trusted from a
    /// table: `CMSG_QUESTLOG_SWAP_QUEST = 0x193` (:441), `CMSG_QUEST_CONFIRM_ACCEPT = 0x19B` (:449),
    /// `MSG_QUEST_PUSH_RESULT = 0x276` (:668) — the port already *emits* that one, so it is
    /// genuinely bidirectional — and `CMSG_SELF_RES = 0x2B3` (:729). All four are migrated, so
    /// every arm is a `wire::ClientPacket` match in `run_in_world`.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestLogSwapQuest`,
    /// `WorldSession::HandleQuestConfirmAccept`, `WorldSession::HandleQuestPushResult`;
    /// classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleSelfResOpcode`
    #[test]
    fn quest_sharing_and_self_res_are_dispatched() {
        let in_world = run_in_world_body();
        assert!(
            in_world.contains("ClientPacket::QuestLogSwapQuest"),
            "CMSG_QUESTLOG_SWAP_QUEST has no arm in run_in_world, so dragging a quest to \
             reorder the log does nothing",
        );
        assert!(
            in_world.contains("ClientPacket::QuestConfirmAccept"),
            "CMSG_QUEST_CONFIRM_ACCEPT has no arm in run_in_world, so a QUEST_FLAGS_PARTY_ACCEPT \
             quest can never be confirmed",
        );
        // 0x276 is parsed in the wire layer (its message byte is a raw `uint8` upstream relays
        // without validating, which the typed crate's `QuestPartyMessage` enum cannot carry), so
        // its inbound arm is a `wire::ClientPacket` match arm in `run_in_world`, not a typed one.
        assert!(
            run_in_world_body().contains("quest_push_result"),
            "MSG_QUEST_PUSH_RESULT has no INBOUND arm in run_in_world, so quest sharing is \
             one-way: the sharer never learns what the groupmate did",
        );
        assert!(
            in_world.contains("ClientPacket::SelfRes"),
            "CMSG_SELF_RES has no arm in run_in_world, so the Soulstone / Reincarnation Accept \
             button does nothing",
        );
    }

    /// `0x0187 CMSG_QUESTGIVER_QUEST_AUTOLAUNCH` and `0x029B CMSG_CANCEL_GROWTH_AURA` must reach a
    /// dispatch arm. Both reference handlers are no-ops — a bare `DEBUG_LOG` and a body that is
    /// literally `// nothing do` — so *consuming* them is the port, exactly as for
    /// `CMSG_WARDEN_DATA`; the `unhandled in-world opcode` warning is not.
    ///
    /// upstream: classic/src/game/Quests/QuestHandler.cpp
    /// `WorldSession::HandleQuestgiverQuestAutoLaunch`, classic/src/game/Spells/SpellHandler.cpp
    /// `WorldSession::HandleCancelGrowthAuraOpcode`
    #[test]
    fn the_no_op_handlers_are_dispatched_rather_than_reaching_the_unhandled_fallthrough() {
        // The autolaunch is consumed one layer earlier: the wire reader answers it with
        // `ClientPacket::Ignored`, which the in-world loop drops without a warning.
        const WIRE_SRC: &str = include_str!("../../../crates/wire/src/lib.rs");
        assert!(
            WIRE_SRC.contains("opcode: CMSG_QUESTGIVER_QUEST_AUTOLAUNCH,"),
            "CMSG_QUESTGIVER_QUEST_AUTOLAUNCH is not consumed by the wire layer, so it is logged \
             as an unhandled in-world opcode; the reference reads and drops it",
        );
        assert!(
            WIRE_SRC.contains("(CMSG_CANCEL_GROWTH_AURA, || ClientPacket::CancelGrowthAura)"),
            "CMSG_CANCEL_GROWTH_AURA is not recognised by the wire layer's empty-body table",
        );
        assert!(
            run_in_world_body().contains("ClientPacket::CancelGrowthAura"),
            "CMSG_CANCEL_GROWTH_AURA has no arm in run_in_world, so it is logged as an \
             unhandled in-world opcode; the reference's handler body is `// nothing do`",
        );
    }

    /// A GM-ticket body over 255 bytes must be answered with the `*_ERROR` code **and then** kick
    /// the session. `CheckChatMessage` calls `KickPlayer()` *before* returning false, and the
    /// create/update handlers still send `GMTICKET_RESPONSE_CREATE_ERROR` / `_UPDATE_ERROR`
    /// afterwards; `KickPlayer()` is `LogoutRequest(now - 20, save = false, kickSession = true)`,
    /// whose `LogoutPlayer` tail closes the socket — a disconnect, not a return to character select.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::CheckChatMessage`
    /// (+ classic/src/game/Server/WorldSession.cpp `WorldSession::KickPlayer`)
    #[test]
    fn an_overlong_gm_ticket_body_kicks_the_session() {
        // Arrange: the two GM-ticket arms that run CheckChatMessage, as source text.
        let body = run_in_world_body();
        let start = body
            .find("ClientPacket::GmTicketCreate(create)")
            .expect("the create arm exists");
        let end = body
            .find("ClientPacket::GmTicketDeleteTicket")
            .expect("the delete arm follows");
        let ticket_arms = body
            .get(start..end)
            .expect("both markers are char boundaries");

        // Act + Assert
        assert!(
            ticket_arms.contains("outcome.kick"),
            "the GM-ticket create/update arms ignore the kick half of CheckChatMessage, so an \
             over-long body is answered with an error but the session survives",
        );
        assert!(
            ticket_arms.contains("InWorldExit::Disconnected"),
            "the kick must end the session (KickPlayer closes the socket), not merely log it",
        );
    }

    /// The three `HandleMoveFlagChangeOpcode` ACKs must relay their `MSG_MOVE_*` counterpart to the
    /// observers around the mover, carrying the acknowledged `MovementInfo`. The relay opcodes are
    /// *not* adjacent to their ACKs: `MSG_MOVE_HOVER = 0x0F7` (`Opcodes.h:285`),
    /// `MSG_MOVE_FEATHER_FALL = 0x2B0` (:726), `MSG_MOVE_WATER_WALK = 0x2B1` (:727) — pinned here by
    /// number so a transposed constant fails.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveFlagChangeOpcode`
    #[test]
    fn move_flag_change_acks_relay_their_msg_move_counterparts() {
        // Arrange / Act + Assert — the ack opcodes are `Opcodes.h` :284, :725, :726.
        for (ack, expected, name) in [
            (0x00F6_u32, 0x00F7_u16, "MSG_MOVE_HOVER"),
            (0x02CF, 0x02B0, "MSG_MOVE_FEATHER_FALL"),
            (0x02D0, 0x02B1, "MSG_MOVE_WATER_WALK"),
        ] {
            assert_eq!(
                relay_opcode(ack),
                Some(expected),
                "{ack:#06X} must relay {name} ({expected:#06X}); observers otherwise never see \
                 the hover / slow-fall / water-walk state change",
            );
        }
    }

    /// The root / unroot / knockback ACKs relay their `MSG_MOVE_*` counterpart to everyone who
    /// sees the mover: `MSG_MOVE_ROOT = 0x0EC`, `MSG_MOVE_UNROOT = 0x0ED`,
    /// `MSG_MOVE_KNOCK_BACK = 0x0F1` (`Opcodes.h:274`, :275, :279).
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveRootAck` / `HandleMoveKnockBackAck`
    /// (`mover->SendMessageToAllWhoSeeMe*`, re-targeted by 9ba2ca458)
    #[test]
    fn root_unroot_and_knockback_acks_relay_their_msg_move_counterparts() {
        for (ack, expected, name) in [
            (0x00E9_u32, 0x00EC_u16, "MSG_MOVE_ROOT"),
            (0x00EB, 0x00ED, "MSG_MOVE_UNROOT"),
            (0x00F0, 0x00F1, "MSG_MOVE_KNOCK_BACK"),
        ] {
            assert_eq!(
                relay_opcode(ack),
                Some(expected),
                "{ack:#06X} must relay {name} ({expected:#06X}) to the mover's observers",
            );
        }
    }

    /// `0x2CA CMSG_MOVE_FALL_RESET` runs the full position update but must NOT be relayed: the
    /// reference `return`s before the broadcast because "CMSG opcode has no handler in client,
    /// should not be sent to others".
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMovementOpcodes`
    #[test]
    fn fall_reset_is_never_relayed_to_observers() {
        // Arrange / Act
        let relay = relay_opcode(0x02CA);

        // Assert
        assert!(
            relay.is_none(),
            "CMSG_MOVE_FALL_RESET must not join the relay table — the client has no handler for it",
        );
    }

    /// `0x2CA CMSG_MOVE_FALL_RESET` must still reach the position update. The reference parses its
    /// `MovementInfo` and runs the whole `ProcessMovementInfo` (which stores `m_movementInfo` and
    /// relocates the mover) before the `return` that suppresses only the observer broadcast — so the
    /// packet is a movement *update* with no relay, not a dropped packet.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMovementOpcodes`
    #[test]
    fn fall_reset_runs_the_position_update_without_a_relay() {
        // Arrange — the body of `handle_movement`, which is where a movement packet is either
        // applied or dropped.
        let body = function_body("fn handle_movement(");

        // Assert — 0x2CA has no early `return` of its own, so it falls through to the generic
        // `map.move_to`; only its relay is suppressed, by `relay_opcode`.
        assert!(
            !body.contains("0x02CA"),
            "CMSG_MOVE_FALL_RESET must not be special-cased in handle_movement: the reference \
             runs the whole ProcessMovementInfo for it and suppresses only the broadcast",
        );
        assert_eq!(
            relay_opcode(0x02CA),
            None,
            "0x2CA must reach the position update with no observer broadcast",
        );
    }

    /// Dispatch-shadowing guard. A packet consumed by a layer that runs BEFORE the in-world
    /// `match packet` — anything that reads it and `continue`s the read loop — silently shadows the
    /// in-world handler. That is exactly how the minimap mail-icon bug happened
    /// (`MSG_QUERY_NEXT_MAIL_TIME` was answered with a hardcoded "no mail" in `session_service`, so
    /// the real `mail_query_next_time` never ran), and the class is invisible to symbol-level
    /// parity: the shadowed handler keeps its `upstream:` tag and looks faithful.
    ///
    /// The in-world phase dispatches from ONE `match packet` now that the typed
    /// `ClientOpcodeMessage` half is gone, so a second claim on a packet can only come from code
    /// ahead of that match inside `run_in_world`. This asserts there is none: name a
    /// `ClientPacket::` variant up there and the build fails. A pre-gate that only *gates* and
    /// falls through has to be listed here with its reason — the flood-control and
    /// battleground-Deserter gates used to be exactly that, and both now live inside their own arms.
    #[test]
    fn no_early_dispatch_layer_shadows_an_in_world_handler() {
        // Arrange — `run_in_world` from its signature to the head of the in-world dispatch.
        const MATCH_HEAD: &str = "                let unhandled = match packet {";
        let run = function_body("\nasync fn run_in_world");
        let (ahead, _) = run
            .split_once(MATCH_HEAD)
            .expect("run_in_world dispatches from a `match packet`");

        // Act
        let claimed: Vec<&str> = ahead
            .split("ClientPacket::")
            .skip(1)
            .map(|seg| {
                let end = seg
                    .find(|c: char| !c.is_ascii_alphanumeric())
                    .unwrap_or(seg.len());
                seg.get(..end).unwrap_or_default()
            })
            .filter(|ident| ident.starts_with(|c: char| c.is_ascii_uppercase()))
            .collect();

        // Assert
        assert!(
            claimed.is_empty(),
            "packet(s) claimed before the in-world dispatch, which shadows their real handler (see \
             the mail-icon bug). Handle each in one place, or, if the early reference is only a \
             gate that falls through, say so here with the reason: {claimed:?}",
        );
    }

    /// The run-speed ack relays `MSG_MOVE_SET_RUN_SPEED` with the speed on the end — not a bare
    /// `MSG_MOVE_HEARTBEAT`.
    ///
    /// The heartbeat workaround was silent: it is a valid movement packet, so observers' positions
    /// stayed correct and no test failed — they simply never learned the unit's new rate and kept
    /// dead-reckoning it at the old one. Nothing but the opcode and the trailing field distinguish
    /// the two, so both are named here.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleForceSpeedChangeAckOpcodes` (:444-449) —
    /// `WorldPacket data(SetSpeed2Opc_table[MOVE_RUN][2], 18); data << guid.WriteAsPacked();
    /// data << movementInfo; data << newspeed;`
    #[test]
    fn the_run_speed_ack_relays_its_own_opcode_and_the_new_speed() {
        // Arrange: the movement block the client acked, and the speed it reports.
        let movement_bytes = [0x11_u8; 32];

        // Act
        let payload = wire::server::movement_relay::speed_change_payload(&movement_bytes, 4.5_f32);
        let (opcode, body) = wire::server::movement_relay::relay(
            wire::server::movement_relay::MSG_MOVE_SET_RUN_SPEED,
            0x42,
            &payload,
        );

        // Assert
        assert_eq!(u16::from(opcode), 0x00CD, "Opcodes.h:243");
        assert_ne!(
            opcode,
            wire::opcodes::MSG_MOVE_HEARTBEAT,
            "the heartbeat is the workaround this replaced",
        );
        assert_eq!(
            body.get(body.len() - 4..),
            Some(&4.5_f32.to_le_bytes()[..]),
            "the new speed is the last field, and the relay must not drop it",
        );
    }
}
