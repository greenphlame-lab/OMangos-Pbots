//! In-process SSH local-port-forward tunnels (via [`russh`]), so the admin client can reach a realmd
//! or world server whose gRPC binds to loopback on a remote host.
//!
//! A [`Tunnel`] dials an SSH host (a `~/.ssh/config` alias or `user@host:port`), authenticates with
//! the ssh-agent or an identity key, binds a fresh local `127.0.0.1` port, and forwards every
//! accepted connection to a remote `127.0.0.1:<port>` over a `direct-tcpip` channel. Dropping the
//! tunnel aborts its accept loop, which drops the session and closes the SSH connection.
//!
//! Trust and credential decisions go through a [`Prompter`]. The [`TerminalPrompter`] asks the
//! operator interactively: an unknown host key is shown (with its fingerprint) and trusted only on a
//! `yes` — then recorded in `~/.ssh/known_hosts`; a changed key is refused as a possible MITM; an
//! encrypted key's passphrase and a server password are read without echo. When stdin is not a
//! terminal (scripts/CI) it falls back to accept-new for host keys and `$MANGOS_ADMIN_SSH_PASSWORD`
//! for the password.

use std::future::Future;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use russh::client::{self, Handle, Handler};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::AgentClient;
use russh::keys::ssh_key;
use russh::keys::{
    HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, known_hosts, load_secret_key,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// The environment variable holding an SSH password for non-interactive (non-tty) runs.
const SSH_PASSWORD_ENV: &str = "MANGOS_ADMIN_SSH_PASSWORD";

/// How long to wait for the TCP connect + SSH handshake before giving up.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// A future returned by a [`Prompter`] method.
type PromptFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Makes the interactive trust/credential decisions during an SSH handshake. Implemented by
/// [`TerminalPrompter`]; abstracted so tunnels can be opened both before and during the console UI.
pub trait Prompter: Send + Sync {
    /// Whether to trust an unknown host key (shown with its `fingerprint`) and record it. `false`
    /// aborts the connection.
    fn confirm_host_key<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        fingerprint: &'a str,
    ) -> PromptFuture<'a, bool>;

    /// Reads a secret for `label` (a key passphrase or a server password) without echo. `None`
    /// cancels that authentication step.
    fn secret<'a>(&'a self, label: &'a str) -> PromptFuture<'a, Option<String>>;
}

/// A [`Prompter`] that prompts on the controlling terminal: host-key trust via a `yes`/`no` question
/// on stderr, secrets read without echo. Non-interactive stdin falls back to accept-new + the
/// password environment variable.
pub struct TerminalPrompter;

/// A shared [`TerminalPrompter`] as a trait object, for passing to [`Tunnel::open`].
#[must_use]
pub fn terminal_prompter() -> Arc<dyn Prompter> {
    Arc::new(TerminalPrompter)
}

impl Prompter for TerminalPrompter {
    fn confirm_host_key<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        fingerprint: &'a str,
    ) -> PromptFuture<'a, bool> {
        let host = host.to_owned();
        let fingerprint = fingerprint.to_owned();
        Box::pin(async move {
            // Non-interactive: trust on first use (like ssh's accept-new), since we can't ask.
            if !std::io::stdin().is_terminal() {
                return true;
            }
            tokio::task::spawn_blocking(move || confirm_on_terminal(&host, port, &fingerprint))
                .await
                .unwrap_or(false)
        })
    }

    fn secret<'a>(&'a self, label: &'a str) -> PromptFuture<'a, Option<String>> {
        let label = label.to_owned();
        Box::pin(async move {
            if !std::io::stdin().is_terminal() {
                return None;
            }
            tokio::task::spawn_blocking(move || {
                rpassword::prompt_password(format!("{label}: ")).ok()
            })
            .await
            .unwrap_or(None)
        })
    }
}

/// Prints the unknown-host warning to stderr and reads a `yes`/`no` answer from stdin (blocking).
fn confirm_on_terminal(host: &str, port: u16, fingerprint: &str) -> bool {
    let mut stderr = std::io::stderr();
    let _ = writeln!(
        stderr,
        "The authenticity of host '{host}:{port}' can't be established."
    );
    let _ = writeln!(stderr, "  key fingerprint: {fingerprint}");
    let _ = write!(stderr, "Trust this host and continue connecting? (yes/no) ");
    let _ = stderr.flush();
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "yes" | "y")
}

/// A resolved SSH destination and its credential hints.
struct SshTarget {
    host: String,
    port: u16,
    user: String,
    identity_files: Vec<PathBuf>,
}

/// An established SSH local-port-forward. While alive, connections to its local port are forwarded to
/// the remote loopback port; dropping it tears the tunnel (and SSH session) down.
pub struct Tunnel {
    local_port: u16,
    accept: JoinHandle<()>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        // Aborting the accept loop drops the SSH session handle it owns, closing the connection.
        self.accept.abort();
    }
}

impl Tunnel {
    /// Opens a tunnel through SSH host `ssh_host` forwarding a local port to `remote_host:remote_port`
    /// (typically `127.0.0.1:<grpc port>` on the remote box), using `prompter` for any trust or
    /// credential decisions.
    ///
    /// # Errors
    /// Returns an error if the SSH host can't be reached or authenticated, or the local port can't be
    /// bound.
    pub async fn open(
        ssh_host: &str,
        remote_host: &str,
        remote_port: u16,
        prompter: Arc<dyn Prompter>,
    ) -> Result<Self> {
        let target = resolve_target(ssh_host);
        let config = Arc::new(client::Config {
            nodelay: true,
            ..client::Config::default()
        });
        let handler = HostKeyChecker {
            host: target.host.clone(),
            port: target.port,
            prompter: Arc::clone(&prompter),
        };
        let address = format!("{}:{}", target.host, target.port);
        // Bound the TCP connect + SSH handshake so an unreachable bastion fails fast.
        let mut session = tokio::time::timeout(
            CONNECT_TIMEOUT,
            client::connect(config, address.as_str(), handler),
        )
        .await
        .map_err(|_elapsed| anyhow!("connecting to ssh host {address} timed out"))?
        .with_context(|| format!("connecting to ssh host {address}"))?;
        authenticate(&mut session, &target, prompter.as_ref()).await?;

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("binding a local tunnel port")?;
        let local_port = listener
            .local_addr()
            .context("reading the local tunnel port")?
            .port();

        let remote_host = remote_host.to_owned();
        let accept = tokio::spawn(forward_loop(session, listener, remote_host, remote_port));
        Ok(Self { local_port, accept })
    }

    /// The local gRPC endpoint URL that tunnels to the remote server.
    #[must_use]
    pub fn local_endpoint(&self) -> String {
        format!("http://127.0.0.1:{}", self.local_port)
    }
}

/// Accepts local connections and forwards each over its own `direct-tcpip` channel until the listener
/// closes (or the task is aborted when its [`Tunnel`] drops). Owns the SSH session for its lifetime.
async fn forward_loop(
    session: Handle<HostKeyChecker>,
    listener: TcpListener,
    remote_host: String,
    remote_port: u16,
) {
    loop {
        let Ok((mut inbound, peer)) = listener.accept().await else {
            break;
        };
        let channel = match session
            .channel_open_direct_tcpip(
                remote_host.clone(),
                u32::from(remote_port),
                peer.ip().to_string(),
                u32::from(peer.port()),
            )
            .await
        {
            Ok(channel) => channel,
            // A single failed forward shouldn't kill the tunnel; the caller sees a dropped connection.
            Err(_err) => continue,
        };
        tokio::spawn(async move {
            let mut stream = channel.into_stream();
            // Best-effort pump; both halves close when either side hangs up.
            let _ = tokio::io::copy_bidirectional(&mut inbound, &mut stream).await;
        });
    }
}

/// The russh client handler: verifies the server host key against `~/.ssh/known_hosts`, asking the
/// prompter to trust an unknown one.
struct HostKeyChecker {
    host: String,
    port: u16,
    prompter: Arc<dyn Prompter>,
}

impl Handler for HostKeyChecker {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // russh 0.65 can present an OpenSSH host certificate. `known_hosts` pins plain keys only,
        // so a certificate is refused rather than trusted without a CA check.
        let server_public_key = match server_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key,
            PublicKeyOrCertificate::Certificate(_) => return Ok(false),
        };
        match known_hosts::check_known_hosts(&self.host, self.port, server_public_key) {
            // Known host, key matches.
            Ok(true) => Ok(true),
            // Unknown host: ask the operator, recording it on a `yes`.
            Ok(false) => {
                let fingerprint = server_public_key
                    .fingerprint(ssh_key::HashAlg::Sha256)
                    .to_string();
                if self
                    .prompter
                    .confirm_host_key(&self.host, self.port, &fingerprint)
                    .await
                {
                    known_hosts::learn_known_hosts(&self.host, self.port, server_public_key)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            // Known host but the key changed: refuse (possible MITM).
            Err(russh::keys::Error::KeyChanged { .. }) => Ok(false),
            Err(err) => Err(err.into()),
        }
    }
}

/// Authenticates `session` as `target.user`, trying the ssh-agent, then identity keys (prompting for
/// a passphrase if a key is encrypted), then a password.
async fn authenticate(
    session: &mut Handle<HostKeyChecker>,
    target: &SshTarget,
    prompter: &dyn Prompter,
) -> Result<()> {
    // The RSA signature hash the server accepts (irrelevant for ed25519 keys, which ignore it).
    let rsa_hash: Option<HashAlg> = session
        .best_supported_rsa_hash()
        .await
        .unwrap_or(None)
        .flatten();

    if agent_auth(session, target, rsa_hash).await {
        return Ok(());
    }
    if key_file_auth(session, target, rsa_hash, prompter).await {
        return Ok(());
    }
    if password_auth(session, target, prompter).await {
        return Ok(());
    }
    bail!(
        "ssh authentication failed for {}@{} — load a key into ssh-agent, point IdentityFile at a \
         usable key, or provide the password",
        target.user,
        target.host
    );
}

/// Tries every ssh-agent identity; returns whether one authenticated.
async fn agent_auth(
    session: &mut Handle<HostKeyChecker>,
    target: &SshTarget,
    rsa_hash: Option<HashAlg>,
) -> bool {
    let Ok(mut agent) = AgentClient::connect_env().await else {
        return false;
    };
    let Ok(identities) = agent.request_identities().await else {
        return false;
    };
    for identity in identities {
        let AgentIdentity::PublicKey { key, .. } = identity else {
            continue;
        };
        if let Ok(result) = session
            .authenticate_publickey_with(target.user.clone(), key, rsa_hash, &mut agent)
            .await
            && result.success()
        {
            return true;
        }
    }
    false
}

/// Tries every identity file, prompting for a passphrase when a key is encrypted; returns whether one
/// authenticated.
async fn key_file_auth(
    session: &mut Handle<HostKeyChecker>,
    target: &SshTarget,
    rsa_hash: Option<HashAlg>,
    prompter: &dyn Prompter,
) -> bool {
    for path in &target.identity_files {
        let Some(key) = load_identity(path, prompter).await else {
            continue;
        };
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), rsa_hash);
        if let Ok(result) = session
            .authenticate_publickey(target.user.clone(), key)
            .await
            && result.success()
        {
            return true;
        }
    }
    false
}

/// Loads an identity key, prompting once for its passphrase if it is encrypted. `None` when the key
/// is missing/unreadable or the passphrase was wrong/cancelled.
async fn load_identity(path: &Path, prompter: &dyn Prompter) -> Option<russh::keys::PrivateKey> {
    if !path.exists() {
        return None;
    }
    if let Ok(key) = load_secret_key(path, None) {
        return Some(key);
    }
    // Likely encrypted: ask for the passphrase and retry once.
    let passphrase = prompter
        .secret(&format!("passphrase for {}", path.display()))
        .await?;
    load_secret_key(path, Some(&passphrase)).ok()
}

/// Tries password authentication, from `$MANGOS_ADMIN_SSH_PASSWORD` or an interactive prompt; returns
/// whether it authenticated.
async fn password_auth(
    session: &mut Handle<HostKeyChecker>,
    target: &SshTarget,
    prompter: &dyn Prompter,
) -> bool {
    let password = match std::env::var(SSH_PASSWORD_ENV) {
        Ok(password) if !password.is_empty() => Some(password),
        _ => {
            prompter
                .secret(&format!("{}@{} password", target.user, target.host))
                .await
        }
    };
    let Some(password) = password else {
        return false;
    };
    matches!(
        session
            .authenticate_password(target.user.clone(), password)
            .await,
        Ok(result) if result.success()
    )
}

/// Resolves an SSH host spec into a destination + credentials: a `user@host:port` literal, or a
/// `~/.ssh/config` alias (its `HostName` / `User` / `Port` / `IdentityFile`). Falls back to defaults.
fn resolve_target(spec: &str) -> SshTarget {
    if spec.contains('@') || spec.contains(':') {
        return parse_literal(spec);
    }
    match russh_config::parse_home(spec) {
        Ok(config) => {
            let host = if config.host_name.is_empty() {
                spec.to_owned()
            } else {
                config.host_name
            };
            SshTarget {
                host,
                port: config.host_config.port.unwrap_or(22),
                user: config.host_config.user.unwrap_or_else(default_user),
                identity_files: config
                    .host_config
                    .identity_file
                    .unwrap_or_else(default_identity_files),
            }
        }
        Err(_err) => SshTarget {
            host: spec.to_owned(),
            port: 22,
            user: default_user(),
            identity_files: default_identity_files(),
        },
    }
}

/// Parses a `[user@]host[:port]` literal.
fn parse_literal(spec: &str) -> SshTarget {
    let (user, rest) = match spec.split_once('@') {
        Some((user, rest)) => (user.to_owned(), rest),
        None => (default_user(), spec),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.parse().unwrap_or(22)),
        None => (rest.to_owned(), 22),
    };
    SshTarget {
        host,
        port,
        user,
        identity_files: default_identity_files(),
    }
}

/// The current login name, or `root` when it can't be determined.
fn default_user() -> String {
    std::env::var("USER")
        .ok()
        .filter(|user| !user.is_empty())
        .unwrap_or_else(|| "root".to_owned())
}

/// The default identity files to try when `~/.ssh/config` names none.
fn default_identity_files() -> Vec<PathBuf> {
    let Ok(home) = std::env::var("HOME") else {
        return Vec::new();
    };
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|name| PathBuf::from(&home).join(".ssh").join(name))
        .filter(|path| path.exists())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse_literal;

    #[test]
    fn parses_user_host_port() {
        let target = parse_literal("cg@10.0.0.5:2222");
        assert_eq!(target.user, "cg");
        assert_eq!(target.host, "10.0.0.5");
        assert_eq!(target.port, 2222);
    }

    #[test]
    fn parses_bare_host_with_defaults() {
        let target = parse_literal("example.com:22");
        assert_eq!(target.host, "example.com");
        assert_eq!(target.port, 22);
    }
}
