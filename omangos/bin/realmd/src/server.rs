//! The realmd TCP server: listener and the per-connection logon state machine.
//!
//! upstream: classic/src/realmd/AuthSocket.cpp
//!
//! The login wire protocol is spoken via the `wow_login_messages` crate (the canonical,
//! version-aware implementation of these packets), and the SRP6 cryptography via the `auth` crate
//! (over `wow_srp`). This module wires those to the account database: each connection follows logon
//! challenge → logon proof → realm list (the last repeatable). The server is a headless daemon — it
//! logs via `tracing` and reads no console input.
//!
//! One realmd fronts world servers for several client generations. The client announces its login
//! protocol in the challenge ([`Protocol`]): vanilla 1.12.1 speaks protocol 3 (`version_3` messages);
//! TBC 2.4.3 and `WotLK` 3.3.5 both speak protocol 8 (`version_8` messages), differing only by build
//! number. SRP6 is identical across all of them, so only the surrounding packet shapes branch. The
//! realm list is filtered to realms tagged (`realm.list.client_builds`) as serving the client's build.

use std::future::Future;
use std::net::IpAddr;
use std::time::Duration;

use anyhow::{Context, Result};
use auth::{
    Challenge, Credentials, LogonChallenge, RECONNECT_DATA_LEN, ReconnectChallenge, VerifiedProof,
};
use sqlx::PgPool;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use wire::login::{self, ChallengeRequest, InitialMessage};

use crate::config::RealmdConfig;

/// How long a new connection has to deliver its first command before realmd drops it. Only the
/// first: the timer is cancelled once that command's handler succeeds, so an authenticated client
/// may sit on the realm-selection screen for as long as it likes.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `OnOpen` (30-second `m_timeoutTimer`), cancelled in
/// `ProcessIncomingData` (`self->m_timeoutTimer.cancel()`).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Failed-login autoban policy, mirroring cmangos's `WrongPass.*` config.
///
/// `max_count == 0` disables the counter entirely (the oracle does not even increment `failed_logins`
/// in that case — AuthSocket.cpp:657-658), which is the upstream default.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (WrongPass.MaxCount/BanTime/BanType)
#[derive(Debug, Clone, Copy)]
struct WrongPassPolicy {
    /// Failed-login threshold; `0` disables autoban (and the counter).
    max_count: u32,
    /// Ban duration once the threshold is reached.
    ban_time: Duration,
    /// `true` bans the account, `false` bans the source IP (cmangos `WrongPass.BanType`: 1 → account,
    /// 0 → IP).
    ban_account: bool,
}

impl WrongPassPolicy {
    /// Builds the policy from the loaded `WrongPass` config. upstream: the `WrongPass.BanType` bool —
    /// `true` (1) bans the account, `false` (0, the default) bans the source IP.
    fn from_config(config: &crate::config::WrongPass) -> Self {
        Self {
            max_count: config.max_count,
            ban_time: Duration::from_secs(u64::from(config.ban_time)),
            ban_account: config.ban_type != 0,
        }
    }
}

/// A client build realmd knows, with the version it is (1 classic, 2 TBC, 3 `WotLK`).
/// upstream: classic/src/realmd/RealmList.h `RealmBuildInfo`
struct ClientBuild {
    build: u16,
    major: u8,
    minor: u8,
    bugfix: u8,
}

/// Client builds realmd accepts at logon, mirroring `ExpectedRealmdClientBuilds`
/// (classic/src/realmd/RealmList.cpp:39-83): the first (highest) entry is an always-accepted lower
/// bound, the rest are matched exactly.
const SUPPORTED_BUILDS: &[ClientBuild] = &[
    ClientBuild {
        build: 13930,
        major: 3,
        minor: 3,
        bugfix: 5,
    },
    ClientBuild {
        build: 12340,
        major: 3,
        minor: 3,
        bugfix: 5,
    },
    ClientBuild {
        build: 11723,
        major: 3,
        minor: 3,
        bugfix: 3,
    },
    ClientBuild {
        build: 11403,
        major: 3,
        minor: 3,
        bugfix: 2,
    },
    ClientBuild {
        build: 11159,
        major: 3,
        minor: 3,
        bugfix: 0,
    },
    ClientBuild {
        build: 10505,
        major: 3,
        minor: 2,
        bugfix: 2,
    },
    ClientBuild {
        build: 9947,
        major: 3,
        minor: 1,
        bugfix: 3,
    },
    ClientBuild {
        build: 8606,
        major: 2,
        minor: 4,
        bugfix: 3,
    },
    ClientBuild {
        build: 6141,
        major: 1,
        minor: 12,
        bugfix: 3,
    },
    ClientBuild {
        build: 6005,
        major: 1,
        minor: 12,
        bugfix: 2,
    },
    ClientBuild {
        build: 5875,
        major: 1,
        minor: 12,
        bugfix: 1,
    },
];

/// The table entry for a client build, or `None` for a build realmd does not know: any build `>=`
/// the highest listed entry takes that entry (a forward-compatible lower bound), otherwise it must
/// match exactly.
///
/// upstream: classic/src/realmd/RealmList.cpp `FindBuildInfo`
fn find_build_info(build: u16) -> Option<&'static ClientBuild> {
    match SUPPORTED_BUILDS.first() {
        Some(highest) if build >= highest.build => Some(highest),
        _ => SUPPORTED_BUILDS.iter().find(|known| known.build == build),
    }
}

/// The major version of an accepted client build, or `None` for a build realmd does not know.
///
/// upstream: classic/src/realmd/RealmList.cpp `FindBuildInfo` (`->major_version`)
fn build_major_version(build: u16) -> Option<u8> {
    find_build_info(build).map(|info| info.major)
}

/// Whether `build` is an accepted client build. upstream: classic/src/realmd/RealmList.cpp
/// `FindBuildInfo` (non-null).
fn is_supported_build(build: u16) -> bool {
    build_major_version(build).is_some()
}

/// A client build's expected EXE integrity hashes (`SHA1` of the client binary), per OS, mirroring
/// `RealmBuildInfo`'s `WindowsHash`/`MacHash`. A `None` slot is one upstream left empty (`{{}}`), in
/// which case [`verify_version`] treats the client as valid ("not filled serverside").
///
/// Only builds that carry a real hash in the oracle table are listed; an unlisted (or `None`) build
/// passes the integrity check, exactly as `FindBuildInfo` + the empty-hash short-circuit do upstream.
///
/// upstream: classic/src/realmd/RealmList.cpp `ExpectedRealmdClientBuilds`
struct BuildHashes {
    /// The client build number.
    build: u16,
    /// The Windows client EXE hash, if the oracle table fills it.
    windows: Option<[u8; 20]>,
    /// The macOS client EXE hash, if the oracle table fills it.
    mac: Option<[u8; 20]>,
}

/// The per-build client-integrity hashes the oracle ships, used only when `StrictVersionCheck` is on.
const BUILD_HASHES: &[BuildHashes] = &[
    BuildHashes {
        build: 12340,
        windows: Some([
            0xCD, 0xCB, 0xBD, 0x51, 0x88, 0x31, 0x5E, 0x6B, 0x4D, 0x19, 0x44, 0x9D, 0x49, 0x2D,
            0xBC, 0xFA, 0xF1, 0x56, 0xA3, 0x47,
        ]),
        mac: Some([
            0xB7, 0x06, 0xD1, 0x3F, 0xF2, 0xF4, 0x01, 0x88, 0x39, 0x72, 0x94, 0x61, 0xE3, 0xF8,
            0xA0, 0xE2, 0xB5, 0xFD, 0xC0, 0x34,
        ]),
    },
    BuildHashes {
        build: 8606,
        windows: Some([
            0x31, 0x9A, 0xFA, 0xA3, 0xF2, 0x55, 0x96, 0x82, 0xF9, 0xFF, 0x65, 0x8B, 0xE0, 0x14,
            0x56, 0x25, 0x5F, 0x45, 0x6F, 0xB1,
        ]),
        mac: Some([
            0xD8, 0xB0, 0xEC, 0xFE, 0x53, 0x4B, 0xC1, 0x13, 0x1E, 0x19, 0xBA, 0xD1, 0xD4, 0xC0,
            0xE8, 0x13, 0xEE, 0xE4, 0x99, 0x4F,
        ]),
    },
    BuildHashes {
        build: 6141,
        windows: Some([
            0xEB, 0x88, 0x24, 0x3E, 0x94, 0x26, 0xC9, 0xD6, 0x8C, 0x81, 0x87, 0xF7, 0xDA, 0xE2,
            0x25, 0xEA, 0xF3, 0x88, 0xD8, 0xAF,
        ]),
        mac: None,
    },
    BuildHashes {
        build: 6005,
        windows: Some([
            0x06, 0x97, 0x32, 0x38, 0x76, 0x56, 0x96, 0x41, 0x48, 0x79, 0x28, 0xFD, 0xC7, 0xC9,
            0xE3, 0x3B, 0x44, 0x70, 0xC8, 0x80,
        ]),
        mac: None,
    },
    BuildHashes {
        build: 5875,
        windows: Some([
            0x95, 0xED, 0xB2, 0x7C, 0x78, 0x23, 0xB3, 0x63, 0xCB, 0xDD, 0xAB, 0x56, 0xA3, 0x92,
            0xE7, 0xCB, 0x73, 0xFC, 0xCA, 0x20,
        ]),
        mac: Some([
            0x8D, 0x17, 0x3C, 0xC3, 0x81, 0x96, 0x1E, 0xEB, 0xAB, 0xF3, 0x36, 0xF5, 0xE6, 0x67,
            0x5B, 0x10, 0x1B, 0xB5, 0x13, 0xE5,
        ]),
    },
];

/// The expected client EXE hash for `build` on `os`, or `None` when the oracle table leaves it empty
/// (or the OS is one we have no hash for). upstream: `RealmBuildInfo`'s `WindowsHash`/`MacHash`.
fn build_exe_hash(build: u16, os: [u8; 4]) -> Option<[u8; 20]> {
    let entry = BUILD_HASHES.iter().find(|entry| entry.build == build)?;
    match reversed_tag(os).as_str() {
        "Win" => entry.windows,
        "OSX" => entry.mac,
        _ => None,
    }
}

/// One of the challenge's four-byte tag fields, read the way the client writes it: BACKWARDS.
///
/// `country` arrives as `SUne` for enUS and `os` as `\0niW` for Win. Reversing is the whole decode,
/// and unlike an enum it carries a tag nobody enumerated through unchanged. Trailing NULs are
/// trimmed (the three-character tags pad to four), and a tag that is not printable ASCII becomes
/// the empty string rather than mojibake.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `sAuthLogonChallengeBody::country` / `::os` (:75-77)
fn reversed_tag(tag: [u8; 4]) -> String {
    let mut bytes = tag;
    bytes.reverse();
    let trimmed: &[u8] = match bytes.iter().position(|&byte| byte == 0) {
        Some(end) => bytes.get(..end).unwrap_or_default(),
        None => &bytes,
    };
    if trimmed.iter().all(u8::is_ascii_graphic) {
        String::from_utf8_lossy(trimmed).into_owned()
    } else {
        String::new()
    }
}

/// Whether a client's integrity proof is acceptable under `StrictVersionCheck`.
///
/// With the check disabled (the default) every client passes. With it enabled, the proof must equal
/// `SHA1(a || exe_hash)` — `a` is the SRP6 public key `A` (logon) or the reconnect data `R1`
/// (`is_reconnect`), and `exe_hash` is the per-build EXE hash (all-zero for reconnect). A build whose
/// hash the oracle left empty passes, mirroring the "not filled serverside" short-circuit.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `AuthSocket::VerifyVersion`
fn verify_version(
    a: &[u8],
    proof: &[u8; 20],
    os: [u8; 4],
    build: u16,
    strict: bool,
    is_reconnect: bool,
) -> bool {
    use sha1::{Digest, Sha1};

    if !strict {
        return true;
    }
    let exe_hash = if is_reconnect {
        [0u8; 20]
    } else {
        match build_exe_hash(build, os) {
            Some(hash) => hash,
            None => return true, // not filled serverside (or an OS we hold no hash for)
        }
    };
    let mut hasher = Sha1::new();
    hasher.update(a);
    hasher.update(exe_hash);
    hasher.finalize().as_slice() == proof.as_slice()
}

/// The login wire protocol a connected client speaks, selected from the challenge's
/// `protocol_version`.
///
/// Vanilla 1.12.1 uses protocol 3; TBC 2.4.3 and `WotLK` 3.3.5 both use protocol 8 (they differ only by
/// build number, not by login wire format). The SRP6 handshake is identical for both — only the
/// `wow_login_messages` struct shapes differ.
#[derive(Clone, Copy, Debug)]
enum Protocol {
    /// Protocol 3 — vanilla 1.12.1 (`wow_login_messages::version_3`).
    V3,
    /// Protocol 8 — TBC 2.4.3 and `WotLK` 3.3.5 (`wow_login_messages::version_8`).
    V8,
}

impl Protocol {
    /// Maps a challenge `protocol_version` to a supported [`Protocol`], or `None` if unsupported.
    fn from_protocol_version(version: u8) -> Option<Self> {
        match version {
            3 => Some(Self::V3),
            8 => Some(Self::V8),
            _ => None,
        }
    }
}

/// Binds `bind` and serves connections until `shutdown` resolves.
///
/// # Errors
/// Returns an error if the address cannot be bound or accepting fails fatally.
pub async fn run(
    bind: &str,
    pool: PgPool,
    config: &RealmdConfig,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let listener = TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    serve(listener, pool, config, shutdown).await
}

/// Serves connections on an already-bound listener until `shutdown` resolves.
///
/// Splitting this from [`run`] lets tests bind an ephemeral port and learn it before serving.
///
/// # Errors
/// Returns an error if accepting a connection fails fatally.
pub async fn serve(
    listener: TcpListener,
    pool: PgPool,
    config: &RealmdConfig,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let local = listener
        .local_addr()
        .map_or_else(|_| "?".to_owned(), |addr| addr.to_string());
    tracing::info!(address = %local, "realmd listening");

    // Both are `Copy`, so each spawned connection task gets its own snapshot of the policy.
    let policy = WrongPassPolicy::from_config(&config.wrong_pass);
    let strict_version = config.strict_version_check;

    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted.context("accepting a connection")?;
                // Disable Nagle: the logon protocol is a latency-sensitive request/response exchange
                // of small packets.
                if let Err(err) = stream.set_nodelay(true) {
                    tracing::warn!(%peer, ?err, "could not set TCP_NODELAY");
                }
                let pool = pool.clone();
                let peer_ip = peer.ip();
                tokio::spawn(async move {
                    // Held for the connection task's whole lifetime: the drop (however the task
                    // ends) is what decrements the active-session count.
                    #[cfg(feature = "metrics")]
                    let _session = crate::metrics::SessionGuard::accept();
                    // The 30-second OnOpen timer covers only the first command (see
                    // `handle_connection`); after that the connection lives as long as the client.
                    if let Err(err) = handle_connection(stream, &pool, peer_ip, policy, strict_version).await {
                        tracing::warn!(%peer, ?err, "connection ended with error");
                    }
                });
            }
            () = &mut shutdown => {
                tracing::info!("auth server shutting down");
                return Ok(());
            }
        }
    }
}

/// Reads the initial message and dispatches a fresh logon ([`login`]) or a reconnect ([`reconnect`]).
async fn handle_connection(
    mut stream: TcpStream,
    pool: &PgPool,
    peer_ip: IpAddr,
    policy: WrongPassPolicy,
    strict_version: bool,
) -> Result<()> {
    // The first packet is either a logon challenge (0x00) or a reconnect challenge (0x02); an unknown
    // opcode or a read error drops the connection.
    // upstream: `OnOpen` arms the 30 s `m_timeoutTimer`, cancelled once the first handler succeeds.
    let Ok(Ok(Some(initial))) =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, read_initial(&mut stream)).await
    else {
        tracing::info!(%peer_ip, "logon handshake timed out or failed; dropping connection");
        return Ok(());
    };

    match initial {
        InitialMessage::Logon {
            protocol_version,
            request,
        } => {
            let Some(protocol) = supported_protocol(protocol_version, request.build) else {
                return Ok(());
            };
            login(
                &mut stream,
                pool,
                peer_ip,
                protocol,
                request,
                policy,
                strict_version,
            )
            .await
        }
        InitialMessage::Reconnect {
            protocol_version,
            request,
        } => {
            let Some(protocol) = supported_protocol(protocol_version, request.build) else {
                return Ok(());
            };
            reconnect(&mut stream, pool, protocol, request, strict_version).await
        }
    }
}

/// Reads the connection's first message off the socket.
///
/// The login protocol has no frame header of its own: the challenge carries `[cmd][protocol
/// version][size u16]` and the `size` counts the body that follows, so the header is read first and
/// the body pulled in one go.
async fn read_initial(stream: &mut TcpStream) -> Result<Option<InitialMessage>> {
    let mut head = [0_u8; 4];
    stream.read_exact(&mut head).await?;
    let mut framed = head.to_vec();
    framed.resize(
        head.len() + usize::from(u16::from_le_bytes([head[2], head[3]])),
        0,
    );
    stream
        .read_exact(framed.get_mut(head.len()..).unwrap_or(&mut []))
        .await?;
    Ok(login::read_initial_message(&mut framed.as_slice())?)
}

/// Writes one already-serialized login message.
async fn send(stream: &mut TcpStream, body: &[u8], what: &'static str) -> Result<()> {
    stream.write_all(body).await.context(what)
}

/// Maps a challenge's `protocol_version` to a supported [`Protocol`], logging and dropping unsupported
/// protocols (the same gate the old `handle_connection` applied inline).
fn supported_protocol(protocol_version: u8, build: u16) -> Option<Protocol> {
    let protocol = Protocol::from_protocol_version(protocol_version);
    if protocol.is_none() {
        tracing::warn!(
            protocol = protocol_version,
            build,
            "unsupported logon protocol version; dropping connection"
        );
    }
    protocol
}

/// A logon-rejection result code, mirroring the `AUTH_LOGON_FAILED_*` bytes the oracle writes
/// (AuthCodes.h:59-91). [`Self::code`] is the byte itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LogonFailure {
    /// `AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT` (0x04) — also used for wrong password (the client locks out
    /// on 0x05, so the oracle deliberately reuses 0x04).
    UnknownAccount,
    /// `AUTH_LOGON_FAILED_BANNED` (0x03) — a permanent account ban.
    Banned,
    /// `AUTH_LOGON_FAILED_SUSPENDED` (0x0C) — a temporary account ban or an IP-lock mismatch.
    Suspended,
    /// `AUTH_LOGON_FAILED_FAIL_NOACCESS` (0x0D) — a banned source IP.
    NoAccess,
    /// `AUTH_LOGON_FAILED_VERSION_INVALID` (0x09) — an unsupported client build.
    VersionInvalid,
}

impl LogonFailure {
    /// The `AUTH_LOGON_FAILED_*` byte the reference writes for this reason.
    ///
    /// upstream: classic/src/realmd/AuthCodes.h `AuthResult` (:61-75)
    const fn code(self) -> u8 {
        match self {
            Self::UnknownAccount => wire::login::AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT,
            Self::Banned => wire::login::AUTH_LOGON_FAILED_BANNED,
            Self::Suspended => wire::login::AUTH_LOGON_FAILED_SUSPENDED,
            Self::NoAccess => wire::login::AUTH_LOGON_FAILED_FAIL_NOACCESS,
            Self::VersionInvalid => wire::login::AUTH_LOGON_FAILED_VERSION_INVALID,
        }
    }
}

#[cfg(feature = "metrics")]
impl LogonFailure {
    /// The `result` label of `realmd_login_attempts_total` for this internal failure reason.
    fn metric_label(self) -> &'static str {
        match self {
            Self::UnknownAccount => "unknown_account",
            Self::Banned => "banned",
            Self::Suspended => "suspended",
            Self::NoAccess => "no_access",
            Self::VersionInvalid => "version_invalid",
        }
    }
}

/// Runs the logon challenge → proof → realm-list exchange, speaking the client's [`Protocol`].
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge`, `_HandleLogonProof`
async fn login(
    stream: &mut TcpStream,
    pool: &PgPool,
    peer_ip: IpAddr,
    protocol: Protocol,
    challenge: ChallengeRequest,
    policy: WrongPassPolicy,
    strict_version: bool,
) -> Result<()> {
    // The build identifies the exact client (5875 vanilla, 8606 TBC, 12340 `WotLK`); it selects which
    // realms are advertised below.
    let build = challenge.build;
    let os = challenge.os;
    // The client's language, captured off the challenge and persisted with the session key below —
    // the world handshake has no locale field, so this is the only place it enters the server.
    // upstream: `AuthSocket::_HandleLogonChallenge` stashes `m_locale` for the finalize UPDATE.
    let locale = locale_name(challenge.country);
    let account_name = challenge.account;

    // The IP-ban check precedes the account lookup (AuthSocket.cpp:408-417): a banned IP gets
    // FAIL_NOACCESS before we even reveal whether the account exists.
    if is_ip_banned(pool, peer_ip).await? {
        tracing::info!(%peer_ip, "logon challenge: banned IP");
        send_challenge_failure(stream, protocol, LogonFailure::NoAccess).await?;
        return Ok(());
    }

    let Some(account) = load_account(pool, &account_name).await? else {
        tracing::info!(account = %account_name, "logon challenge: unknown account");
        send_challenge_failure(stream, protocol, LogonFailure::UnknownAccount).await?;
        return Ok(());
    };

    // IP-lock: if the account is locked to an IP, the connection must come from that address
    // (AuthSocket.cpp:429-441).
    if account.locked && account.locked_ip != Some(peer_ip) {
        tracing::info!(account = %account_name, %peer_ip, locked_ip = ?account.locked_ip, "logon challenge: account is IP-locked and the address differs");
        send_challenge_failure(stream, protocol, LogonFailure::Suspended).await?;
        return Ok(());
    }

    // Account ban: a permanent ban → BANNED, a temporary one → SUSPENDED (AuthSocket.cpp:459-473).
    if let Some(permanent) = account_ban(pool, account.id).await? {
        let failure = if permanent {
            LogonFailure::Banned
        } else {
            LogonFailure::Suspended
        };
        tracing::info!(account = %account_name, permanent, "logon challenge: account is banned");
        send_challenge_failure(stream, protocol, failure).await?;
        return Ok(());
    }

    let credentials = Credentials {
        salt: account.salt,
        verifier: account.verifier,
    };
    let Ok((srp, pending)) = LogonChallenge::start(&account_name, &credentials) else {
        tracing::warn!(account = %account_name, "account name is not valid for SRP6");
        send_challenge_failure(stream, protocol, LogonFailure::NoAccess).await?;
        return Ok(());
    };

    // An account with a token is asked for its second factor: a PIN on a 1.12 client, the
    // authenticator on 2.4.3+. upstream: `_HandleLogonChallenge` (:495-526).
    let flags = auth::second_factor::security_flags(&account.token, build);
    let pin_challenge = (flags & auth::second_factor::SECURITY_FLAG_PIN != 0)
        .then(auth::second_factor::PinChallenge::generate);
    let security = if let Some(pin) = &pin_challenge {
        login::SecurityChallenge::Pin {
            grid_seed: pin.grid_seed,
            salt: pin.server_salt,
        }
    } else if flags & auth::second_factor::SECURITY_FLAG_AUTHENTICATOR != 0 {
        login::SecurityChallenge::Authenticator
    } else {
        login::SecurityChallenge::None
    };

    tracing::info!(account = %account_name, ?protocol, build, "logon challenge: sending SRP6 challenge");
    send_challenge_success(stream, protocol, &srp, security).await?;

    let proof = read_proof(stream, protocol, pin_challenge.is_some()).await?;

    // The oracle validates the build only after reading the proof, rejecting unknown clients with
    // VERSION_INVALID before any SRP work (AuthSocket.cpp:567-578).
    if !is_supported_build(build) {
        tracing::info!(account = %account_name, build, "logon proof: unsupported client build");
        send_challenge_failure(stream, protocol, LogonFailure::VersionInvalid).await?;
        return Ok(());
    }

    let Ok(verified) = pending.verify(proof.public_key, proof.proof) else {
        // Wrong password is reported as "unknown account" (as the reference does, to avoid leaking).
        tracing::warn!(account = %account_name, "logon proof rejected (wrong password)");
        record_failed_login(pool, peer_ip, account.id, &account_name, &policy).await?;
        send_proof_failure(stream, build).await?;
        return Ok(());
    };

    // The second factor, if the account has one, before the integrity check.
    if !check_second_factor(
        stream,
        build,
        &account_name,
        &account.token,
        &proof,
        pin_challenge.as_ref(),
    )
    .await?
    {
        return Ok(());
    }

    // With the password verified, the oracle runs the client-integrity check before finalizing:
    // `StrictVersionCheck` makes a mismatched `crc_hash` (a modified client) fail with VERSION_INVALID.
    // upstream: `AuthSocket::verifyVersionAndFinalizeAuthentication`.
    if !verify_version(
        &proof.public_key,
        &proof.crc_hash,
        os,
        build,
        strict_version,
        false,
    ) {
        tracing::warn!(account = %account_name, build, "logon proof: client failed the strict integrity check");
        send_proof_version_invalid(stream).await?;
        return Ok(());
    }

    save_session_key(pool, account.id, peer_ip, &verified.session_key, &locale).await?;
    tracing::info!(account = %account_name, %locale, "logon proof accepted; session key stored");
    send_proof_success(stream, protocol, &verified).await?;

    // The client requests the realm list (repeatedly, while on the realm-selection screen). A realm
    // the client cannot join is listed OFFLINE (or locked), not dropped.
    while read_realm_list_request(stream, protocol).await? {
        let realms = load_realms(pool, build, account.id, account.security_level, protocol).await?;
        tracing::info!(realms = realms.len(), build, "sending realm list");
        send_realm_list(stream, protocol, &realms, build).await?;
    }
    Ok(())
}

/// Runs the reconnect challenge → proof exchange for a client that already holds a session key.
///
/// On the reconnect challenge the server loads the stored session key, sends 16 random bytes plus the
/// version challenge, then verifies the client's `SHA1(login | R1 | R(server) | K)` on the reconnect
/// proof.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectChallenge`, `_HandleReconnectProof`
async fn reconnect(
    stream: &mut TcpStream,
    pool: &PgPool,
    protocol: Protocol,
    challenge: ChallengeRequest,
    strict_version: bool,
) -> Result<()> {
    let account_name = challenge.account;

    // The reconnect needs a stored session key for the account; without one the oracle closes the
    // connection (AuthSocket.cpp:755-761).
    let Some(session_key) = load_session_key(pool, &account_name).await? else {
        tracing::info!(account = %account_name, "reconnect: no stored session key");
        return Ok(());
    };

    let Ok(reconnect_state) = ReconnectChallenge::generate(&account_name, session_key) else {
        tracing::warn!(account = %account_name, "reconnect: account name is not valid for SRP6");
        return Ok(());
    };

    tracing::info!(account = %account_name, ?protocol, "reconnect: sending challenge");
    send_reconnect_challenge(stream, protocol, reconnect_state.server_data()).await?;

    let (client_data, client_proof, client_checksum) =
        read_reconnect_proof(stream, protocol).await?;
    if !reconnect_state.verify(client_data, client_proof) {
        tracing::warn!(account = %account_name, "reconnect proof rejected (invalid session)");
        return Ok(());
    }

    // The reconnect integrity check hashes the reconnect data against a zero EXE-hash (isReconnect).
    // upstream: `_HandleReconnectProof`'s `VerifyVersion(R1, 16, R3, true)`.
    if !verify_version(
        &client_data,
        &client_checksum,
        challenge.os,
        challenge.build,
        strict_version,
        true,
    ) {
        tracing::warn!(account = %account_name, "reconnect proof: client failed the strict integrity check");
        return Ok(());
    }

    tracing::info!(account = %account_name, "reconnect proof accepted");
    send_reconnect_success(stream, protocol).await?;
    Ok(())
}

// -- protocol-branched wire I/O ------------------------------------------------------------------

/// Builds the v3 (vanilla) challenge-success message, carrying `B`, `g`, `N`, the salt, and the fixed
/// version challenge in `crc_salt`. Factored out so the golden byte test can pin its exact layout.
fn challenge_success_body(srp: &Challenge, security: login::SecurityChallenge) -> Vec<u8> {
    login::logon_challenge_response(
        login::AUTH_LOGON_SUCCESS,
        Some(login::ChallengeProof {
            server_public_key: &srp.server_public,
            generator: std::slice::from_ref(&srp.generator),
            prime: &srp.prime,
            salt: &srp.salt,
            security,
        }),
    )
}

/// Sends the SRP6 challenge (the `Success` result carrying `B`, `g`, `N`, and the salt).
///
/// The challenge does not branch on build: `_HandleLogonChallenge` writes one shape for every
/// client.
async fn send_challenge_success(
    stream: &mut TcpStream,
    _protocol: Protocol,
    srp: &Challenge,
    security: login::SecurityChallenge,
) -> Result<()> {
    send(
        stream,
        &challenge_success_body(srp, security),
        "sending logon challenge",
    )
    .await
}

/// Sends a logon-challenge failure carrying the given [`LogonFailure`] result code. The oracle reports
/// every pre-proof rejection (banned IP, unknown account, IP-lock, account ban, version) through the
/// challenge-response result byte (AuthSocket.cpp:405-538, 567-578).
async fn send_challenge_failure(
    stream: &mut TcpStream,
    _protocol: Protocol,
    failure: LogonFailure,
) -> Result<()> {
    // The single chokepoint every challenge-stage rejection funnels through, so each internal
    // `LogonFailure` reason is counted exactly where it is reported.
    #[cfg(feature = "metrics")]
    crate::metrics::record_login_attempt(failure.metric_label());
    send(
        stream,
        &login::logon_challenge_response(failure.code(), None),
        "sending logon challenge failure",
    )
    .await
}

/// Reads the client's SRP6 proof, returning its public key `A` and proof `M1`, and — when the
/// challenge asked for a PIN — the PIN tail that follows.
async fn read_proof(
    stream: &mut TcpStream,
    _protocol: Protocol,
    prompt_pin: bool,
) -> Result<ClientProof> {
    // `[cmd][A 32][M1 20][crc_hash 20][number_of_keys][securityFlags]` — the same 75 bytes for
    // every protocol version, then `[salt 16][hash 20]` when a PIN was asked for.
    // upstream: `sAuthLogonProof_C` / `sAuthLogonProof_C::getSize(m_promptPin)`.
    let mut framed = [0_u8; 75];
    stream
        .read_exact(&mut framed)
        .await
        .context("reading logon proof")?;
    let proof = login::read_logon_proof(&mut framed.get(1..).unwrap_or_default())
        .context("parsing logon proof")?;
    let pin = if prompt_pin {
        let mut tail = [0_u8; 36];
        stream
            .read_exact(&mut tail)
            .await
            .context("reading logon proof PIN data")?;
        Some(login::read_logon_proof_pin(&mut tail.as_slice()).context("parsing PIN data")?)
    } else {
        None
    };
    Ok(ClientProof {
        public_key: proof.client_public_key,
        proof: proof.client_proof,
        crc_hash: proof.crc_hash,
        security_flags: proof.security_flags,
        pin,
    })
}

/// The client's logon-proof payload: its SRP6 public key `A`, the password proof `M1`, the
/// `crc_hash` integrity checksum (`SHA1(A || EXE-hash)`) the `StrictVersionCheck` gate verifies,
/// the second factor it says it answered, and the PIN tail when one was asked for.
struct ClientProof {
    public_key: [u8; 32],
    proof: [u8; 20],
    crc_hash: [u8; 20],
    security_flags: u8,
    pin: Option<login::LogonProofPin>,
}

/// Which second factor a password-verified logon proof must still pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecondFactor {
    /// None: the password was enough.
    None,
    /// A 2.4.3+ authenticator code, read off the socket after the proof.
    Authenticator,
    /// A 1.12 PIN, carried in the proof's PIN tail.
    Pin,
}

/// The second factor a logon proof must pass: the authenticator for a client newer than 1.12.3
/// that answered one or whose account has a token, the PIN for a client that answered one when
/// the account has a token.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (:594, :630)
fn second_factor(build: u16, client_flags: u8, token: &str) -> SecondFactor {
    use auth::second_factor::{SECURITY_FLAG_AUTHENTICATOR, SECURITY_FLAG_PIN};
    if build > 6141 && (client_flags & SECURITY_FLAG_AUTHENTICATOR != 0 || !token.is_empty()) {
        SecondFactor::Authenticator
    } else if client_flags & SECURITY_FLAG_PIN != 0 && !token.is_empty() {
        SecondFactor::Pin
    } else {
        SecondFactor::None
    }
}

/// The current unix time, for the TOTP step.
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Runs the second factor of a password-verified logon, answering a refusal itself. Returns
/// whether the logon may go on.
///
/// The authenticator answer is `[count u8][count key bytes]` after the proof; more than 16 keys or
/// a short read is `logonProofUnknownAccountPinInvalid`, a wrong code the unknown-account refusal.
/// A wrong PIN is the unknown-account refusal too — in the build's own form: upstream writes the
/// four-byte form even to a 1.12.1 client, the form its own comment says that client misreads.
/// See `UPSTREAM_BUGS.md` (the 1.12 PIN check drops zero bytes from its hashes and answers in the
/// four-byte form).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (:592-640)
async fn check_second_factor(
    stream: &mut TcpStream,
    build: u16,
    account_name: &str,
    token: &str,
    proof: &ClientProof,
    pin_challenge: Option<&auth::second_factor::PinChallenge>,
) -> Result<bool> {
    use auth::second_factor::{MAX_AUTHENTICATOR_KEYS, atoi, totp};
    let refuse = login::logon_proof_failure(build, login::AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT);
    match second_factor(build, proof.security_flags, token) {
        SecondFactor::None => Ok(true),
        SecondFactor::Authenticator => {
            let mut count = [0_u8; 1];
            let read = stream.read_exact(&mut count).await;
            if read.is_err() || count[0] > MAX_AUTHENTICATOR_KEYS {
                send(
                    stream,
                    &login::logon_proof_pin_invalid(),
                    "refusing the authenticator",
                )
                .await?;
                return Ok(false);
            }
            let mut keys = vec![0_u8; usize::from(count[0])];
            if stream.read_exact(&mut keys).await.is_err() {
                send(
                    stream,
                    &login::logon_proof_pin_invalid(),
                    "refusing the authenticator",
                )
                .await?;
                return Ok(false);
            }
            let expected = totp(token, unix_now());
            if atoi(&keys) != i64::from(expected) {
                tracing::info!(account = %account_name, "logon proof: wrong authenticator code");
                send(stream, &refuse, "refusing the authenticator").await?;
                return Ok(false);
            }
            Ok(true)
        }
        SecondFactor::Pin => {
            let verified = match (pin_challenge, proof.pin) {
                (Some(challenge), Some(pin)) => {
                    challenge.verify(totp(token, unix_now()), &pin.salt, &pin.hash)
                }
                _ => false,
            };
            if !verified {
                tracing::info!(account = %account_name, "logon proof: wrong PIN");
                send(stream, &refuse, "refusing the PIN").await?;
            }
            Ok(verified)
        }
    }
}

/// Builds the v3 (vanilla) proof-success message (`M2` + hardware survey id). Factored out so the
/// golden byte test can pin its exact layout.
fn v3_proof_success(verified: &VerifiedProof) -> Vec<u8> {
    login::logon_proof_response(login::Generation::Vanilla, &verified.server_proof)
}

/// Sends the server's SRP6 proof `M2`, completing mutual authentication.
async fn send_proof_success(
    stream: &mut TcpStream,
    protocol: Protocol,
    verified: &VerifiedProof,
) -> Result<()> {
    #[cfg(feature = "metrics")]
    crate::metrics::record_login_attempt("success");
    let body = match protocol {
        Protocol::V3 => v3_proof_success(verified),
        Protocol::V8 => {
            login::logon_proof_response(login::Generation::Modern, &verified.server_proof)
        }
    };
    send(stream, &body, "sending logon proof").await
}

/// Sends a logon-proof failure (`FailUnknownAccount`) after a rejected proof.
async fn send_proof_failure(stream: &mut TcpStream, build: u16) -> Result<()> {
    // The metric records the internal truth (a failed SRP proof = wrong password) even though the
    // wire deliberately reuses the unknown-account code to avoid leaking account existence.
    #[cfg(feature = "metrics")]
    crate::metrics::record_login_attempt("bad_password");
    send(
        stream,
        &login::logon_proof_failure(build, login::AUTH_LOGON_FAILED_UNKNOWN_ACCOUNT),
        "sending logon proof failure",
    )
    .await
}

/// Sends a logon-proof failure with `AUTH_LOGON_FAILED_VERSION_INVALID` — a client that failed the
/// `StrictVersionCheck` integrity test. upstream: the `logonProofVersionInvalid` packet.
async fn send_proof_version_invalid(stream: &mut TcpStream) -> Result<()> {
    #[cfg(feature = "metrics")]
    crate::metrics::record_login_attempt("version_invalid");
    send(
        stream,
        &login::logon_proof_version_invalid(login::AUTH_LOGON_FAILED_VERSION_INVALID),
        "sending logon proof version-invalid",
    )
    .await
}

// -- reconnect wire I/O --------------------------------------------------------------------------
//
// The reconnect packets do not branch on build in the oracle: `_HandleReconnectChallenge` always
// writes `0x02, 0x00, <16 random>, <16 version challenge>` and `_HandleReconnectProof` always writes
// `0x03, 0x00, <u16 zero>`. The `version_8` message types reproduce exactly those byte layouts, so they
// are used for both protocols.

/// Sends the reconnect challenge: the 16 random server-challenge bytes plus the version challenge.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectChallenge` (response assembly, 770-776)
async fn send_reconnect_challenge(
    stream: &mut TcpStream,
    _protocol: Protocol,
    server_data: [u8; RECONNECT_DATA_LEN],
) -> Result<()> {
    send(
        stream,
        &login::reconnect_challenge_response(&server_data),
        "sending reconnect challenge",
    )
    .await
}

/// Reads the client's reconnect proof, returning its random data (`R1`), proof (`R2`), and the
/// integrity checksum (`R3`) the `StrictVersionCheck` gate verifies.
async fn read_reconnect_proof(
    stream: &mut TcpStream,
    _protocol: Protocol,
) -> Result<([u8; RECONNECT_DATA_LEN], [u8; 20], [u8; 20])> {
    // `[cmd][R1 16][R2 20][R3 20][number_of_keys]` — 58 bytes. upstream: `sAuthReconnectProof_C`.
    let mut framed = [0_u8; 58];
    stream
        .read_exact(&mut framed)
        .await
        .context("reading reconnect proof")?;
    let proof = login::read_reconnect_proof(&mut framed.get(1..).unwrap_or_default())
        .context("parsing reconnect proof")?;
    Ok((proof.proof_data, proof.client_proof, proof.crc_hash))
}

/// Sends the reconnect success result, authenticating the reconnecting client.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectProof` (success response, 826-828)
async fn send_reconnect_success(stream: &mut TcpStream, _protocol: Protocol) -> Result<()> {
    send(
        stream,
        &login::reconnect_proof_response(login::AUTH_LOGON_SUCCESS),
        "sending reconnect proof success",
    )
    .await
}

/// Waits for the next realm-list request, returning `false` when the client has disconnected.
async fn read_realm_list_request(stream: &mut TcpStream, _protocol: Protocol) -> Result<bool> {
    // `[cmd][u32 unused]` — the client's request carries nothing the server reads.
    // upstream: classic/src/realmd/AuthSocket.cpp `_HandleRealmList`.
    let mut request = [0_u8; 5];
    let received = stream.read_exact(&mut request).await.is_ok()
        && request.first() == Some(&login::CMD_REALM_LIST);
    Ok(received)
}

/// Encodes and sends the realm list in the client's protocol.
async fn send_realm_list(
    stream: &mut TcpStream,
    protocol: Protocol,
    realms: &[ListedRealm],
    build: u16,
) -> Result<()> {
    // The trailing byte per row: `0x00` for the vanilla family, `0x2C` after.
    // upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:947 / :1010).
    let (generation, realm_id) = match protocol {
        Protocol::V3 => (login::Generation::Vanilla, 0x00),
        Protocol::V8 => (login::Generation::Modern, 0x2C),
    };
    let addresses: Vec<String> = realms
        .iter()
        .map(|listed| listed.row.socket_address())
        .collect();
    let rows: Vec<login::Realm<'_>> = realms
        .iter()
        .zip(&addresses)
        .map(|(listed, address)| login::Realm {
            // The integer the row holds. A closed enum here rewrote anything it could not name.
            realm_type: u32::from(realm_type_byte(listed.row.realm_type)),
            flags: listed.flags,
            // upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:989)
            locked: listed.locked,
            name: &listed.row.name,
            address,
            population: listed.row.population,
            character_count: listed.row.character_count,
            // upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:938 / :1000)
            category: realm_category(build, listed.row.timezone),
            realm_id,
            build: listed.build,
        })
        .collect();
    send(
        stream,
        &login::realm_list_response(generation, &rows),
        "sending realm list",
    )
    .await
}

/// Narrows a stored realm-type column to the wire byte (the client icon; PvE/PvP/RP).
fn realm_type_byte(realm_type: i16) -> u8 {
    u8::try_from(realm_type).unwrap_or(0)
}

/// Narrows the stored `realmlist.flag` column to the single wire flag byte.
///
/// The DB stores the CMaNGOS bit layout, which is byte-for-byte the wire `RealmFlag`
/// (INVALID 0x01 / OFFLINE 0x02 / `SPECIFYBUILD` 0x04 / `NEW_PLAYERS` 0x20 / RECOMMENDED 0x40 /
/// FULL 0x80), so the bits keep their positions; [`wire_realm_flags`] masks the disallowed ones.
fn realm_flag_byte(flags: i16) -> u8 {
    u8::try_from(flags).unwrap_or(0)
}

/// `REALM_FLAG_INVALID`: a realm retired from the list. upstream: classic/src/shared/Common.h
/// `RealmFlags`.
const REALM_FLAG_INVALID: i16 = 0x01;

/// `REALM_FLAG_OFFLINE`: the realm is shown greyed out and cannot be joined.
/// upstream: classic/src/shared/Common.h `RealmFlags`.
const REALM_FLAG_OFFLINE: u8 = 0x02;

/// The flag bits a realm may carry: OFFLINE 0x02, `SPECIFYBUILD` 0x04, `NEW_PLAYERS` 0x20 and
/// RECOMMENDED 0x40. Every other bit (INVALID, 0x08, 0x10, FULL 0x80) is masked off at load.
/// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealms` (:202-206)
const REALM_FLAGS_ALLOWED: u8 = 0x02 | login::REALM_FLAG_SPECIFYBUILD | 0x20 | 0x40;

/// Whether a realm row is listed at all: a realm flagged INVALID is not.
/// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealms` (:182,
/// `WHERE (realmflags & 1) = 0`)
fn realm_is_listed(flags: i16) -> bool {
    flags & REALM_FLAG_INVALID == 0
}

/// The realm's flag byte as it goes on the wire: the stored bits masked to the allowed set.
/// `SPECIFYBUILD` stays: the encoder shows the realm's version for it.
/// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealms` (:202-206)
fn wire_realm_flags(flags: i16) -> u8 {
    realm_flag_byte(flags) & REALM_FLAGS_ALLOWED
}

/// The version a realm's own build list names: its LOWEST build's table entry when that build is
/// one realmd lists exactly, else none (all zeros on the wire).
///
/// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealm` (:142-154 —
/// `first_build = *realm.realmbuilds.begin()` of a `std::set`, then `FindBuildInfo(first_build)`
/// only `if (bInfo->build == first_build)`)
fn realm_own_build_info(builds: &[i32]) -> Option<&'static ClientBuild> {
    let first = u16::try_from(*builds.iter().min()?).ok()?;
    find_build_info(first).filter(|info| info.build == first)
}

/// The version a realm shows a client of `build`: the client's own when the realm serves that
/// build, else the realm's own (see [`realm_own_build_info`]). The trailing build number is the
/// client's either way.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:913-917 / :978-982)
fn realm_build_for_client(builds: &[i32], build: u16, ok_build: bool) -> login::RealmBuild {
    let info = ok_build
        .then(|| find_build_info(build))
        .flatten()
        .or_else(|| realm_own_build_info(builds));
    info.map_or(
        login::RealmBuild {
            build,
            ..login::RealmBuild::default()
        },
        |info| login::RealmBuild {
            major: info.major,
            minor: info.minor,
            bugfix: info.bugfix,
            build,
        },
    )
}

/// `MAX_REALM_ZONES`. upstream: classic/src/shared/Common.h
const MAX_REALM_ZONES: usize = 38;

/// `REALM_ZONE_DEVELOPMENT`, the zone an out-of-range `timezone` reads as.
/// upstream: classic/src/shared/Common.h `RealmZone`
const REALM_ZONE_DEVELOPMENT: usize = 1;

/// The realm-list category per major version (alpha, classic, TBC, `WotLK`) and `RealmZone`.
/// upstream: classic/src/realmd/RealmList.cpp `RealmCategoryIdsByRealmZoneByMajorVersion` (:85-91)
const REALM_CATEGORY_BY_ZONE: [[u8; MAX_REALM_ZONES]; 4] = [
    [
        0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1,
    ],
    [
        0, 1, 1, 5, 1, 1, 1, 1, 1, 2, 3, 5, 1, 1, 1, 1, 1, 1, 1, 2, 1, 1, 1, 3, 1, 1, 1, 1, 1, 1,
        1, 1, 1, 1, 1, 1, 1, 1,
    ],
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        25, 26, 27, 28, 29, 30, 0, 0, 0, 0, 0, 0, 0,
    ],
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37,
    ],
];

/// The realm-list category byte for a realm whose `timezone` column holds `zone` (its
/// `RealmZone`, written there by the world server at startup), as seen by a client of `build`.
/// An out-of-range zone reads as Development; an unknown build gets the zone itself.
///
/// upstream: classic/src/realmd/RealmList.cpp `GetRealmCategoryIdByBuildAndZone` (:93-101)
fn realm_category(build: u16, zone: i16) -> u8 {
    let zone = usize::try_from(zone)
        .ok()
        .filter(|&zone| zone < MAX_REALM_ZONES)
        .unwrap_or(REALM_ZONE_DEVELOPMENT);
    build_major_version(build)
        .and_then(|major| REALM_CATEGORY_BY_ZONE.get(usize::from(major)))
        .and_then(|row| row.get(zone).copied())
        .unwrap_or_else(|| u8::try_from(zone).unwrap_or(u8::MAX))
}

// -- database access -----------------------------------------------------------------------------
//
// The ban/lock/security queries below touch columns and tables added by `0002_bans.sql` that are not in
// the committed sqlx offline cache, so they use the runtime (`sqlx::query` / `query_as`) API with manual
// row mapping rather than the checked macros. A checked-macro pass can follow once the offline cache is
// regenerated against a live DB.

/// An account's identity, SRP6 secrets, IP-lock state, and security level.
struct Account {
    id: i32,
    salt: [u8; auth::KEY_LEN],
    verifier: [u8; auth::KEY_LEN],
    /// Whether the account is locked to a single IP (`realm.account.locked`).
    locked: bool,
    /// The IP the account is locked to, if any (`realm.account.locked_ip`).
    locked_ip: Option<IpAddr>,
    /// The account's security level, used to filter the realm list.
    security_level: i16,
    /// The base32 TOTP secret of the account's second factor; empty for none
    /// (`realm.account.token`). upstream: `account.token`.
    token: String,
}

/// The raw account columns as fetched:
/// `(id, salt, verifier, locked, locked_ip text, security_level, token)`.
type AccountRow = (i32, Vec<u8>, Vec<u8>, bool, Option<String>, i16, String);

/// Loads an account by case-insensitive username from the `realm.account` table.
///
/// `inet` columns are read as text (`host(...)`) and parsed, since the workspace's sqlx build does not
/// enable the `ipnetwork` feature.
async fn load_account(pool: &PgPool, username: &str) -> Result<Option<Account>> {
    let row: Option<AccountRow> = sqlx::query_as(
        "SELECT id, salt, password_verifier, locked, host(locked_ip), security_level, \
         COALESCE(token, '') FROM realm.account WHERE lower(username) = lower($1)",
    )
    .bind(username)
    .fetch_optional(pool)
    .await
    .context("querying account")?;

    match row {
        None => Ok(None),
        Some((id, salt, verifier, locked, locked_ip, security_level, token)) => Ok(Some(Account {
            id,
            salt: to_secret(salt, "salt")?,
            verifier: to_secret(verifier, "verifier")?,
            locked,
            locked_ip: locked_ip.and_then(|ip| ip.parse().ok()),
            security_level,
            token,
        })),
    }
}

/// Loads the stored session key for a reconnecting account, or `None` if there is no account or it has
/// never logged in (no session key yet).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleReconnectChallenge` (`SELECT sessionkey ...`)
async fn load_session_key(
    pool: &PgPool,
    username: &str,
) -> Result<Option<[u8; auth::SESSION_KEY_LEN]>> {
    let row: Option<(Option<Vec<u8>>,)> =
        sqlx::query_as("SELECT session_key FROM realm.account WHERE lower(username) = lower($1)")
            .bind(username)
            .fetch_optional(pool)
            .await
            .context("querying session key")?;

    match row {
        Some((Some(bytes),)) => {
            let key = bytes.try_into().map_err(|bytes: Vec<u8>| {
                anyhow::anyhow!(
                    "stored session key is {} bytes, expected {}",
                    bytes.len(),
                    auth::SESSION_KEY_LEN
                )
            })?;
            Ok(Some(key))
        }
        _ => Ok(None),
    }
}

/// Whether the connecting IP is in `realm.ip_banned` with an in-force ban: either permanent
/// (`expires_at = banned_at`) or temporary and not yet expired (`expires_at > now()`).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (`ip_banned` query, 410-417)
async fn is_ip_banned(pool: &PgPool, ip: IpAddr) -> Result<bool> {
    let row: Option<(i32,)> = sqlx::query_as(
        "SELECT 1 FROM realm.ip_banned \
         WHERE ip = $1::inet AND (expires_at = banned_at OR expires_at > now()) LIMIT 1",
    )
    .bind(ip.to_string())
    .fetch_optional(pool)
    .await
    .context("querying ip_banned")?;
    Ok(row.is_some())
}

/// Returns `Some(permanent)` if the account has an active in-force ban in `realm.account_banned`, where
/// `permanent == true` for a permanent ban (`expires_at = banned_at`) and `false` for a temporary one.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (`account_banned` query, 459-473)
async fn account_ban(pool: &PgPool, account_id: i32) -> Result<Option<bool>> {
    let row: Option<(bool,)> = sqlx::query_as(
        "SELECT (expires_at = banned_at) AS permanent FROM realm.account_banned \
         WHERE account_id = $1 AND active = true \
           AND (expires_at > now() OR expires_at = banned_at) LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await
    .context("querying account_banned")?;
    Ok(row.map(|(permanent,)| permanent))
}

/// Records a failed login attempt and applies the autoban policy, mirroring the oracle's
/// `WrongPass.MaxCount` handling (AuthSocket.cpp:657-693).
///
/// With `max_count == 0` (the upstream default) the counter is disabled and nothing is written, exactly
/// as the oracle skips the UPDATE when the threshold is zero. Otherwise `failed_logins` is incremented
/// and, on reaching the threshold, the account or the source IP is banned for `ban_time`.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (failed-login autoban)
async fn record_failed_login(
    pool: &PgPool,
    peer_ip: IpAddr,
    account_id: i32,
    account_name: &str,
    policy: &WrongPassPolicy,
) -> Result<()> {
    if policy.max_count == 0 {
        return Ok(());
    }

    let row: (i32,) = sqlx::query_as(
        "UPDATE realm.account SET failed_logins = failed_logins + 1 WHERE id = $1 \
         RETURNING failed_logins",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await
    .context("incrementing failed_logins")?;
    let failed_logins = u32::try_from(row.0).unwrap_or(u32::MAX);

    if failed_logins < policy.max_count {
        return Ok(());
    }

    // The ban duration in seconds, clamped to a 4-byte interval argument.
    let ban_secs = i32::try_from(policy.ban_time.as_secs()).unwrap_or(i32::MAX);
    if policy.ban_account {
        sqlx::query(
            "INSERT INTO realm.account_banned \
             (account_id, banned_at, expires_at, banned_by, reason, active) \
             VALUES ($1, now(), now() + make_interval(secs => $2), 'realmd', 'Failed login autoban', true)",
        )
        .bind(account_id)
        .bind(ban_secs)
        .execute(pool)
        .await
        .context("inserting account autoban")?;
        tracing::warn!(account = %account_name, ban_secs, failed_logins, "account autobanned for repeated failed logins");
    } else {
        sqlx::query(
            "INSERT INTO realm.ip_banned (ip, banned_at, expires_at, banned_by, reason) \
             VALUES ($1::inet, now(), now() + make_interval(secs => $2), 'realmd', 'Failed login autoban')",
        )
        .bind(peer_ip.to_string())
        .bind(ban_secs)
        .execute(pool)
        .await
        .context("inserting ip autoban")?;
        tracing::warn!(%peer_ip, ban_secs, failed_logins, account = %account_name, "IP autobanned for repeated failed logins");
    }
    Ok(())
}

/// Converts a stored secret column into a fixed 32-byte array.
fn to_secret(bytes: Vec<u8>, field: &str) -> Result<[u8; auth::KEY_LEN]> {
    bytes.try_into().map_err(|bytes: Vec<u8>| {
        anyhow::anyhow!(
            "account {field} is {} bytes, expected {}",
            bytes.len(),
            auth::KEY_LEN
        )
    })
}

/// Persists the negotiated session key (for the world handshake), the client's locale, records the
/// login IP, and resets the failure counter.
///
/// The locale is written **here**, at logon, because it is the logon protocol that carries it: the
/// world server's `CMSG_AUTH_SESSION` has no locale field, so the world session can only learn the
/// client's language by reading it back off the account. Persisting it is therefore not incidental
/// bookkeeping — it is the only thing that makes a non-default session locale reachable at all.
///
/// upstream: classic/src/realmd/AuthSocket.cpp
/// `UPDATE account SET sessionkey = '%s', locale = '%s', failed_logins = 0, ... WHERE username = '%s'`
/// in [`AuthSocket::verifyVersionAndFinalizeAuthentication`]
async fn save_session_key(
    pool: &PgPool,
    account_id: i32,
    peer_ip: IpAddr,
    session_key: &[u8],
    locale: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE realm.account \
         SET session_key = $1, last_login = now(), last_ip = $2::inet, failed_logins = 0, \
             locale = $3 \
         WHERE id = $4",
    )
    .bind(session_key)
    .bind(peer_ip.to_string())
    .bind(locale)
    .bind(account_id)
    .execute(pool)
    .await
    .context("saving session key")?;
    Ok(())
}

/// The client's locale as its four-character tag (`enUS`, `deDE`, …).
///
/// The wire field is that tag written BACKWARDS (`SUne`), so reversing it IS the decode — see
/// [`reversed_tag`]. The typed model this replaces enumerated fourteen locales and fell back to
/// the same reversal for the rest, which is all this ever needed to be.
///
/// upstream: classic/src/realmd/AuthSocket.cpp — `_HandleLogonChallenge` stashes `m_locale` for
/// the finalize UPDATE
fn locale_name(country: [u8; 4]) -> String {
    reversed_tag(country)
}

/// A realm row, protocol-neutral so a single query feeds both the `version_3` and `version_8`
/// realm-list encoders.
struct RealmRow {
    /// `realm.list.id` — which row's values a name shared by several rows ends up with.
    id: i32,
    name: String,
    address: String,
    port: i32,
    realm_type: i16,
    /// Realm-list flag bits, stored in the CMaNGOS `realmlist.flag` layout
    /// (INVALID/OFFLINE/`SPECIFYBUILD`/`NEW_PLAYERS`/RECOMMENDED/FULL — the same bit positions the
    /// wire `RealmFlag` uses). An INVALID row is never listed, and [`wire_realm_flags`] masks the
    /// rest to the allowed bits.
    flags: i16,
    /// The realm's `RealmZone`, written by its world server at startup; it picks the realm-list
    /// category.
    timezone: i16,
    /// Server-load gauge sent as an IEEE-754 float; the client colours the realm by its value.
    population: f32,
    /// Number of characters this account has on the realm (shown in the realm list).
    character_count: u8,
    /// The client builds the realm accepts (`realm.list.client_builds`).
    builds: Vec<i32>,
    /// The lowest account security level the realm is shown to.
    allowed_security_level: i16,
}

impl RealmRow {
    /// The `host:port` string the client connects to for this realm's world server.
    fn socket_address(&self) -> String {
        format!("{}:{}", self.address, self.port)
    }
}

/// Loads the realms advertised to `account_id` (security level `security_level`) for a client of the
/// given `build`.
///
/// [`realm_list_for_account`] decides which realms the account sees and which of them are OFFLINE
/// or locked for it. The per-account character count is joined from `realm.character_count`
/// (LoadRealmlist:904-911).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist`
async fn load_realms(
    pool: &PgPool,
    build: u16,
    account_id: i32,
    security_level: i16,
    protocol: Protocol,
) -> Result<Vec<ListedRealm>> {
    // (id, name, address, port, realm_type, flags, timezone, population, character_count,
    // client_builds, allowed_security_level).
    type RealmListRow = (
        i32,
        String,
        String,
        i32,
        i16,
        i16,
        i16,
        f32,
        Option<i16>,
        Vec<i32>,
        i16,
    );
    // Every listed row is loaded and the build and security filters run on the realm map, so rows
    // sharing a name merge first: upstream `RealmList::UpdateRealms` fills the map,
    // `AuthSocket::LoadRealmlist` filters it.
    let rows: Vec<RealmListRow> = sqlx::query_as(
        "SELECT l.id, l.name, l.address, l.port, l.realm_type, l.flags, l.timezone, \
         l.population, c.character_count, l.client_builds, l.allowed_security_level \
         FROM realm.list l \
         LEFT JOIN realm.character_count c ON c.realm_id = l.id AND c.account_id = $1",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
    .context("querying realms")?;

    let realms = rows
        .into_iter()
        .filter(|row| realm_is_listed(row.5))
        .map(
            |(
                id,
                name,
                address,
                port,
                realm_type,
                flags,
                timezone,
                population,
                character_count,
                builds,
                allowed_security_level,
            )| {
                RealmRow {
                    id,
                    name,
                    address,
                    port,
                    realm_type,
                    flags,
                    timezone,
                    population,
                    // Clamp the stored count to the single wire byte; 0 when the account has no row.
                    character_count: character_count.unwrap_or(0).try_into().unwrap_or(u8::MAX),
                    builds,
                    allowed_security_level,
                }
            },
        )
        .collect();
    Ok(realm_list_for_account(
        in_realm_list_order(realms),
        build,
        security_level,
        protocol,
    ))
}

/// A realm as one account's client sees it: the row, the flag byte it goes on the wire with, and
/// the 2.4.3+ lock byte.
struct ListedRealm {
    row: RealmRow,
    /// The wire flag byte: [`wire_realm_flags`] plus OFFLINE when the client cannot use the realm.
    flags: u8,
    /// 2.4.3+ only: 1 when the realm's security level is above the account's.
    locked: u8,
    /// The version a `SPECIFYBUILD` realm shows this client.
    build: login::RealmBuild,
}

/// `SEC_ADMINISTRATOR`, the ceiling the logon challenge clamps an account's level to before the
/// realm list compares it with a realm's `allowedSecurityLevel`.
/// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonChallenge` (:528-529)
const SEC_ADMINISTRATOR: i16 = 3;

/// The realms one account is shown, in list order, each with its wire flags.
///
/// A security-0 account does not see a realm whose `allowed_security_level` is above 0; every other
/// realm is listed. A realm the client's build cannot join, or (vanilla) one whose security level is
/// above the account's, is listed OFFLINE; 2.4.3+ shows the second case with the lock byte instead.
///
/// The row count the encoder writes is the number of rows listed. Upstream counts the realms whose
/// security level the account meets, which is short by every locked realm it still lists: see
/// `UPSTREAM_BUGS.md` (Realm list count omits the locked realms it lists).
///
/// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:913, :921-923, :934-936 vanilla;
/// :979, :985-995 2.4.3+), `getEligibleRealmCount`
fn realm_list_for_account(
    realms: Vec<RealmRow>,
    build: u16,
    security_level: i16,
    protocol: Protocol,
) -> Vec<ListedRealm> {
    let account_level = security_level.min(SEC_ADMINISTRATOR);
    realms
        .into_iter()
        // "Don't display higher security realms for players."
        .filter(|realm| security_level != 0 || realm.allowed_security_level <= 0)
        .map(|realm| {
            let ok_build = realm.builds.contains(&i32::from(build));
            let above_account = realm.allowed_security_level > account_level;
            let offline = match protocol {
                Protocol::V3 => !ok_build || above_account,
                Protocol::V8 => !ok_build,
            };
            let mut flags = wire_realm_flags(realm.flags);
            if offline {
                flags |= REALM_FLAG_OFFLINE;
            }
            let locked = match protocol {
                Protocol::V3 => 0,
                Protocol::V8 => u8::from(above_account),
            };
            ListedRealm {
                build: realm_build_for_client(&realm.builds, build, ok_build),
                row: realm,
                flags,
                locked,
            }
        })
        .collect()
}

/// The realms in the order the client lists them: by name, compared byte for byte. Upstream keeps
/// its realms in a `std::map<std::string, Realm>` keyed by name, and the realm list walks that map,
/// so the order is the name's, independent of the realm ids and of the database's collation.
///
/// The map is keyed by name, so rows sharing a name are ONE realm: `UpdateRealm` writes each row
/// over the entry `m_realms[name]` already holds, the later row's values winning (the id, address,
/// flags, security level, population) and its builds joining the ones already there. Rows of one
/// name are taken in id order.
///
/// upstream: classic/src/realmd/RealmList.h `RealmList::RealmMap` (`std::map<std::string, Realm>`),
/// classic/src/realmd/RealmList.cpp `RealmList::UpdateRealms` (`... ORDER BY name`) and
/// `RealmList::UpdateRealm` (:126 `Realm& realm = m_realms[name];`, :136-140 the build set)
fn in_realm_list_order(mut realms: Vec<RealmRow>) -> Vec<RealmRow> {
    realms.sort_by(|a, b| {
        a.name
            .as_bytes()
            .cmp(b.name.as_bytes())
            .then(a.id.cmp(&b.id))
    });
    let mut map: Vec<RealmRow> = Vec::with_capacity(realms.len());
    for mut realm in realms {
        if let Some(entry) = map.last_mut()
            && entry.name == realm.name
        {
            let mut builds = std::mem::take(&mut entry.builds);
            for build in realm.builds.drain(..) {
                if !builds.contains(&build) {
                    builds.push(build);
                }
            }
            realm.builds = builds;
            *entry = realm;
        } else {
            map.push(realm);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::{
        Challenge, ListedRealm, Protocol, RealmRow, VerifiedProof, build_exe_hash,
        challenge_success_body, in_realm_list_order, is_supported_build, locale_name,
        realm_category, realm_is_listed, realm_list_for_account, v3_proof_success, verify_version,
        wire_realm_flags,
    };

    /// A listed realm row named `name` with id `id`, accepting 1.12.1.
    fn realm_row(id: i32, name: &str) -> RealmRow {
        RealmRow {
            id,
            name: name.to_owned(),
            address: "127.0.0.1".to_owned(),
            port: 8085,
            realm_type: 0,
            flags: 0,
            timezone: 1,
            population: 0.0,
            character_count: 0,
            builds: vec![5875],
            allowed_security_level: 0,
        }
    }

    /// Two rows with one name are one realm, as upstream's name-keyed map makes them: the later
    /// row's values win and the builds join.
    /// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealm` (:126, :136-140)
    #[test]
    fn rows_sharing_a_name_are_one_realm() {
        let first = realm_row(1, "Anathema");
        let mut second = realm_row(2, "Anathema");
        second.address = "10.0.0.2".to_owned();
        second.builds = vec![6005];
        let listed = in_realm_list_order(vec![second, first, realm_row(3, "Bloodsail")]);
        let names: Vec<&str> = listed.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["Anathema", "Bloodsail"]);
        let merged = listed.first().expect("the merged realm");
        assert_eq!(merged.id, 2);
        assert_eq!(merged.address, "10.0.0.2");
        assert_eq!(merged.builds, [5875, 6005]);
    }

    /// The realm list is ordered by realm NAME, byte for byte (upper case before lower case), not
    /// by realm id: upstream walks a `std::map<std::string, Realm>`.
    /// upstream: classic/src/realmd/RealmList.h `RealmList::RealmMap`
    #[test]
    fn the_realm_list_is_ordered_by_name() {
        // In id order: 1 Zeth'Kur, 2 Anathema, 3 azuregos, 4 Bloodsail.
        let listed = in_realm_list_order(vec![
            realm_row(1, "Zeth'Kur"),
            realm_row(2, "Anathema"),
            realm_row(3, "azuregos"),
            realm_row(4, "Bloodsail"),
        ]);
        let names: Vec<&str> = listed.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["Anathema", "Bloodsail", "Zeth'Kur", "azuregos"]);
    }

    /// The realms of the account-filter fixture: one the client's build serves, one for 1.12.2
    /// only, and one locked to security level 2.
    fn account_filter_realms() -> Vec<RealmRow> {
        let mut other_build = realm_row(2, "Bloodsail");
        other_build.builds = vec![6005];
        let mut locked = realm_row(3, "Zeth'Kur");
        locked.allowed_security_level = 2;
        vec![realm_row(1, "Anathema"), other_build, locked]
    }

    /// `(name, flags, locked)` of each listed realm.
    fn listed_summary(listed: &[ListedRealm]) -> Vec<(&str, u8, u8)> {
        listed
            .iter()
            .map(|realm| (realm.row.name.as_str(), realm.flags, realm.locked))
            .collect()
    }

    /// A realm the client's build cannot join is listed OFFLINE, not dropped; a security-0 account
    /// does not see a realm above level 0 at all.
    /// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:913, :921-923, :934-936)
    #[test]
    fn a_player_sees_a_wrong_build_realm_offline_and_no_gm_realm() {
        let listed = realm_list_for_account(account_filter_realms(), 5875, 0, Protocol::V3);
        assert_eq!(
            listed_summary(&listed),
            [("Anathema", 0, 0), ("Bloodsail", 0x02, 0)]
        );
    }

    /// A moderator (level 1) sees the level-2 realm: a vanilla client gets it OFFLINE, a 2.4.3+
    /// client gets it locked and otherwise online.
    /// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:934-936 vanilla, :989-995
    /// 2.4.3+)
    #[test]
    fn a_realm_above_the_accounts_level_is_offline_or_locked() {
        let vanilla = realm_list_for_account(account_filter_realms(), 5875, 1, Protocol::V3);
        assert_eq!(
            listed_summary(&vanilla),
            [
                ("Anathema", 0, 0),
                ("Bloodsail", 0x02, 0),
                ("Zeth'Kur", 0x02, 0)
            ]
        );
        let mut realms = account_filter_realms();
        for realm in &mut realms {
            realm.builds.push(8606);
        }
        let modern = realm_list_for_account(realms, 8606, 1, Protocol::V8);
        assert_eq!(
            listed_summary(&modern),
            [("Anathema", 0, 0), ("Bloodsail", 0, 0), ("Zeth'Kur", 0, 1)]
        );
        let admin = realm_list_for_account(account_filter_realms(), 5875, 2, Protocol::V3);
        assert_eq!(
            listed_summary(&admin),
            [
                ("Anathema", 0, 0),
                ("Bloodsail", 0x02, 0),
                ("Zeth'Kur", 0, 0)
            ]
        );
    }
    use wire::login::VERSION_CHALLENGE;

    /// A `SPECIFYBUILD` realm keeps the flag and shows the client's own version when it serves
    /// that build; a client it does not serve sees the version of the realm's lowest build (and the
    /// realm OFFLINE), and a lowest build realmd does not list exactly reads as 0.0.0.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `LoadRealmlist` (:913-917, :923-930),
    /// classic/src/realmd/RealmList.cpp `RealmList::UpdateRealm` (:142-154)
    #[test]
    fn a_specify_build_realm_shows_the_clients_version_or_its_own() {
        let mut realm = realm_row(1, "Anathema");
        realm.flags = 0x04;
        realm.builds = vec![6005, 5875];
        let served = realm_list_for_account(vec![realm], 6005, 0, Protocol::V3);
        let served = served.first().expect("listed");
        assert_eq!(served.flags, 0x04);
        assert_eq!(
            served.build,
            wire::login::RealmBuild {
                major: 1,
                minor: 12,
                bugfix: 2,
                build: 6005
            }
        );

        let mut realm = realm_row(1, "Anathema");
        realm.flags = 0x04;
        realm.builds = vec![6005, 5875];
        let other = realm_list_for_account(vec![realm], 8606, 0, Protocol::V8);
        let other = other.first().expect("listed");
        assert_eq!(other.flags, 0x04 | 0x02);
        assert_eq!(
            other.build,
            wire::login::RealmBuild {
                major: 1,
                minor: 12,
                bugfix: 1,
                build: 8606
            }
        );

        let mut realm = realm_row(1, "Anathema");
        realm.flags = 0x04;
        realm.builds = vec![5874];
        let unknown = realm_list_for_account(vec![realm], 5875, 0, Protocol::V3);
        assert_eq!(
            unknown.first().expect("listed").build,
            wire::login::RealmBuild {
                build: 5875,
                ..wire::login::RealmBuild::default()
            }
        );
    }

    /// A connection that never sends its first command is dropped once the 30-second logon window
    /// runs out — the window covers only that first command, so `handle_connection` returns on its
    /// own rather than holding the task open forever. Needs no database: nothing past the silent
    /// read touches the pool.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `AuthSocket::OnOpen` (:199-212, the 30 s
    /// `m_timeoutTimer` that `Close()`s the socket)
    #[tokio::test(start_paused = true)]
    async fn a_silent_connection_is_dropped_at_the_logon_timeout() {
        use std::net::{IpAddr, Ipv4Addr};
        use std::time::Duration;
        // Arrange
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("a bound address");
        let _client = tokio::net::TcpStream::connect(address)
            .await
            .expect("the client connects");
        let (server_side, _) = listener.accept().await.expect("the server accepts");
        let pool = sqlx::PgPool::connect_lazy("postgres://unused@127.0.0.1:1/unused")
            .expect("a lazy pool never dials");
        let policy = super::WrongPassPolicy {
            max_count: 0,
            ban_time: Duration::ZERO,
            ban_account: false,
        };

        // Act
        let handled = tokio::time::timeout(
            Duration::from_secs(31),
            super::handle_connection(
                server_side,
                &pool,
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                policy,
                false,
            ),
        )
        .await;

        // Assert
        assert!(
            handled.is_ok(),
            "a silent connection must be let go at the 30 s logon timeout"
        );
    }

    /// `Win` and `OSX` as the client writes them: the tag, backwards.
    const OS_WINDOWS: [u8; 4] = [0, b'n', b'i', b'W'];
    const OS_MAC: [u8; 4] = [0, b'X', b'S', b'O'];

    /// The logon challenge's locale becomes the four-character name the world server later reads
    /// back and resolves. Without this the `locale` column is always `''` and the entire session
    /// locale layer downstream is unreachable — it would compile, read correctly, and never fire.
    ///
    /// Mutation: dropping the reversal fails this and only this test — the name would be stored
    /// backwards (`NChz` for `zhCN`) and `Locale::by_name` would silently fall back to enUS for
    /// every Chinese client.
    #[test]
    #[expect(
        clippy::byte_char_slices,
        reason = "the reversed locale tags read as misspellings as byte strings"
    )]
    fn the_challenge_locale_becomes_the_account_locale_name() {
        // The client writes the tag BACKWARDS, so the wire bytes are the name reversed. Spelled
        // as reversed byte arrays rather than string literals, which read as misspellings.
        assert_eq!(locale_name([b'E', b'D', b'e', b'd']), "deDE");
        assert_eq!(locale_name([b'B', b'G', b'n', b'e']), "enGB");
        assert_eq!(locale_name([b'R', b'K', b'o', b'k']), "koKR");

        // A locale no enum ever named comes through unchanged, which is the point of reading the
        // bytes instead of matching a closed set.
        assert_eq!(locale_name([b'N', b'C', b'h', b'z']), "zhCN");

        // A malformed country field must not put control bytes into a varchar(4).
        assert_eq!(locale_name([0; 4]), "");
    }

    /// The `SHA1(a || exe_hash)` a well-behaved client would send for build/OS, so the strict check
    /// accepts it.
    fn good_proof(a: &[u8], build: u16, os: [u8; 4]) -> [u8; 20] {
        use sha1::{Digest, Sha1};
        let exe_hash = build_exe_hash(build, os).expect("build has a hash in the test");
        let mut hasher = Sha1::new();
        hasher.update(a);
        hasher.update(exe_hash);
        hasher.finalize().into()
    }

    #[test]
    fn strict_version_disabled_accepts_any_proof() {
        // With StrictVersionCheck off, even an all-zero (garbage) proof passes.
        assert!(verify_version(
            &[1u8; 32], &[0u8; 20], OS_WINDOWS, 5875, false, false
        ));
    }

    #[test]
    fn strict_version_accepts_the_matching_integrity_hash() {
        // Arrange
        let a = [7u8; 32];
        let proof = good_proof(&a, 5875, OS_WINDOWS);

        // Act / Assert
        assert!(verify_version(&a, &proof, OS_WINDOWS, 5875, true, false));
    }

    #[test]
    fn strict_version_rejects_a_tampered_client() {
        // Arrange — a client whose checksum does not match the expected EXE hash.
        let a = [7u8; 32];

        // Act / Assert
        assert!(!verify_version(
            &a, &[0u8; 20], OS_WINDOWS, 5875, true, false
        ));
    }

    #[test]
    fn strict_version_passes_a_build_with_no_serverside_hash() {
        // Build 6141 has no Mac hash in the oracle table, so the Mac client passes ("not filled").
        assert!(verify_version(
            &[1u8; 32], &[0u8; 20], OS_MAC, 6141, true, false
        ));
    }

    #[test]
    fn maps_supported_protocol_versions() {
        // Vanilla 1.12.1 speaks protocol 3; TBC 2.4.3 and `WotLK` 3.3.5 both speak protocol 8.
        assert!(matches!(
            Protocol::from_protocol_version(3),
            Some(Protocol::V3)
        ));
        assert!(matches!(
            Protocol::from_protocol_version(8),
            Some(Protocol::V8)
        ));
    }

    #[test]
    fn rejects_unsupported_protocol_versions() {
        for version in [0_u8, 2, 5, 6, 7, 255] {
            assert!(
                Protocol::from_protocol_version(version).is_none(),
                "protocol {version} should be unsupported"
            );
        }
    }

    #[test]
    fn accepts_only_known_client_builds() {
        // Every listed build (and anything at/above the highest entry) is accepted.
        for build in [5875, 6005, 6141, 8606, 9947, 12340, 13930, 20000] {
            assert!(
                is_supported_build(build),
                "build {build} should be accepted"
            );
        }
        // Builds below the lowest entry and unknown in-range builds are rejected.
        for build in [0, 1, 100, 5000, 5874, 7000, 9999] {
            assert!(
                !is_supported_build(build),
                "build {build} should be rejected"
            );
        }
    }

    /// A deterministic challenge: `B`/`N`/salt filled with distinct constant bytes so the field
    /// boundaries are visible in the golden vector.
    fn fixed_challenge() -> Challenge {
        Challenge {
            server_public: [0xAA; 32],
            generator: 7,
            prime: [0xBB; 32],
            salt: [0xCC; 32],
        }
    }

    /// Golden byte test for the v3 (vanilla) challenge-success layout. This pins F3: `crc_salt` must
    /// carry the fixed [`VERSION_CHALLENGE`], not zeros.
    #[test]
    fn v3_challenge_success_wire_layout_is_byte_faithful() {
        // Arrange
        let challenge = fixed_challenge();

        // Act
        let bytes = challenge_success_body(&challenge, wire::login::SecurityChallenge::None);

        // Assert: opcode, protocol_version, result, B, g_len, g, N_len, N, salt, crc_salt, sec_flag.
        let mut expected = Vec::new();
        expected.push(0x00); // CMD_AUTH_LOGON_CHALLENGE
        expected.push(0x00); // protocol_version (constant)
        expected.push(0x00); // LoginResult::Success
        expected.extend_from_slice(&[0xAA; 32]); // server_public_key B
        expected.push(1); // generator length
        expected.push(7); // generator
        expected.push(32); // large_safe_prime length
        expected.extend_from_slice(&[0xBB; 32]); // N
        expected.extend_from_slice(&[0xCC; 32]); // salt
        expected.extend_from_slice(&VERSION_CHALLENGE); // crc_salt — the fixed version challenge
        expected.push(0x00); // security_flag: None

        assert_eq!(
            bytes, expected,
            "v3 challenge-success bytes diverge from the oracle layout"
        );
        // Spell out the F3 invariant: the 16 bytes before the trailing security flag are the constant.
        let crc_salt_start = bytes.len().saturating_sub(17);
        let crc_salt = bytes
            .get(crc_salt_start..bytes.len().saturating_sub(1))
            .expect("crc_salt slice within the serialized challenge");
        assert_eq!(
            crc_salt, VERSION_CHALLENGE,
            "crc_salt must be the fixed version challenge"
        );
    }

    /// Golden byte test for the v3 (vanilla) proof-success layout (`M2` + 4-byte hardware survey id).
    #[test]
    fn v3_proof_success_wire_layout_is_byte_faithful() {
        // Arrange
        let verified = VerifiedProof {
            server_proof: [0xDD; 20],
            session_key: [0xEE; 40],
        };

        // Act
        let bytes = v3_proof_success(&verified);

        // Assert: opcode, result, M2[20], hardware_survey_id(u32 LE = 0).
        let mut expected = Vec::new();
        expected.push(0x01); // CMD_AUTH_LOGON_PROOF
        expected.push(0x00); // LoginResult::Success
        expected.extend_from_slice(&[0xDD; 20]); // server_proof M2
        expected.extend_from_slice(&0u32.to_le_bytes()); // hardware_survey_id

        assert_eq!(
            bytes, expected,
            "v3 proof-success bytes diverge from the oracle layout"
        );
    }

    /// Which second factor a password-verified proof still owes: a client newer than 1.12.3 owes
    /// the authenticator when it answered one or its account has a token; a 1.12 client owes the
    /// PIN only when it answered one and the account has a token.
    ///
    /// upstream: classic/src/realmd/AuthSocket.cpp `_HandleLogonProof` (:594, :630)
    #[test]
    fn the_second_factor_owed_follows_the_build_flags_and_token() {
        use super::{SecondFactor, second_factor};
        assert_eq!(second_factor(5875, 0, ""), SecondFactor::None);
        assert_eq!(second_factor(5875, 0, "SECRET"), SecondFactor::None);
        assert_eq!(second_factor(5875, 0x01, "SECRET"), SecondFactor::Pin);
        assert_eq!(second_factor(5875, 0x01, ""), SecondFactor::None);
        assert_eq!(
            second_factor(8606, 0, "SECRET"),
            SecondFactor::Authenticator
        );
        assert_eq!(second_factor(8606, 0x04, ""), SecondFactor::Authenticator);
        assert_eq!(second_factor(8606, 0, ""), SecondFactor::None);
    }

    /// The realm-list category comes from the realm's `timezone` (its `RealmZone`) through the
    /// per-major-version table: a classic client sees zone 2 (United States) as category 1 and zone
    /// 3 (Oceanic) as 5; an out-of-range zone reads as Development; an unknown build gets the zone
    /// itself.
    ///
    /// upstream: classic/src/realmd/RealmList.cpp `GetRealmCategoryIdByBuildAndZone` (:85-104)
    #[test]
    fn the_realm_category_derives_from_the_build_and_the_realm_zone() {
        assert_eq!(realm_category(5875, 2), 1, "classic, United States");
        assert_eq!(realm_category(5875, 3), 5, "classic, Oceanic");
        assert_eq!(realm_category(5875, 9), 2, "classic, German");
        assert_eq!(realm_category(5875, 0), 0, "classic, Unknown");
        assert_eq!(
            realm_category(5875, 200),
            1,
            "out of range reads as Development"
        );
        assert_eq!(realm_category(8606, 3), 3, "TBC, Oceanic");
        assert_eq!(realm_category(12340, 37), 37, "WotLK, CN5_8");
        assert_eq!(realm_category(8606, 37), 0, "TBC has no CN5_8 category");
        assert_eq!(
            realm_category(20000, 3),
            3,
            "above the highest build is WotLK"
        );
        assert_eq!(
            realm_category(7000, 3),
            3,
            "an unknown build gets the zone itself"
        );
    }

    /// A realm flagged INVALID (0x01) is not listed at all.
    ///
    /// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealms` (:182,
    /// `WHERE (realmflags & 1) = 0`)
    #[test]
    fn an_invalid_realm_is_not_listed() {
        assert!(!realm_is_listed(0x01));
        assert!(!realm_is_listed(0x01 | 0x02));
        assert!(realm_is_listed(0x02));
        assert!(realm_is_listed(0));
    }

    /// Only OFFLINE, `SPECIFYBUILD`, `NEW_PLAYERS` and RECOMMENDED reach the wire: upstream masks
    /// every other bit (0x08, 0x10, FULL 0x80) off at load.
    ///
    /// upstream: classic/src/realmd/RealmList.cpp `RealmList::UpdateRealms` (:202-206)
    #[test]
    fn disallowed_realm_flag_bits_are_masked_off_the_wire() {
        assert_eq!(wire_realm_flags(0x80 | 0x02), 0x02, "FULL is stripped");
        assert_eq!(
            wire_realm_flags(0x08 | 0x10 | 0x40),
            0x40,
            "0x08/0x10 are stripped"
        );
        assert_eq!(
            wire_realm_flags(0x20 | 0x04),
            0x24,
            "SPECIFYBUILD reaches the wire"
        );
        assert_eq!(
            wire_realm_flags(0x01 | 0x02),
            0x02,
            "INVALID never reaches the wire"
        );
    }
}
