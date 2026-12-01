//! End-to-end logon tests: drive first-party [`wire::login::client`] clients (and the `wow_srp`
//! client) through the full challenge → proof → realm-list exchange over TCP against a live realmd.
//!
//! Covers both login protocols realmd speaks — vanilla 1.12.1 (protocol 3) and TBC/WotLK
//! (protocol 8) — and asserts the realm list is filtered to each client's build.
//!
//! The client half here is a SEPARATE implementation from the server half it drives — it reads
//! what `wire::login` writes and writes what that reads — so the one thing it cannot catch is a
//! layout wrong in both halves the same way. That is why the byte goldens in `wire::login` are
//! written out by hand rather than assembled from the builders' own pieces.
//!
//! Requires the dev Postgres (docker-compose). They are `#[ignore]`d so the default suite stays
//! DB-free; run them with `cargo nextest run -p realmd --run-ignored all`.

use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use wire::login;
use wow_srp::PublicKey;
use wow_srp::client::SrpClientChallenge;
use wow_srp::normalized_string::NormalizedString;

use crate::server;

const PASSWORD: &str = "SECRET";

const VANILLA_BUILD: u16 = 5875;
const TBC_BUILD: u16 = 8606;

#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn realm_list_is_filtered_per_client_build() -> Result<()> {
    let pool = db::DbConfig {
        url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
        ..db::DbConfig::default()
    }
    .connect()
    .await
    .context("connecting to Postgres")?;
    db::REALMD_MIGRATIONS.run(&pool).await?;

    // Unique names so reruns don't collide; account names are capped at 16 bytes by SRP6.
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos()
        % 10_000_000;
    let username = format!("ITEST{suffix}");
    let vanilla_realm = format!("ITESTVAN{suffix}");
    let tbc_realm = format!("ITESTTBC{suffix}");

    let credentials = auth::make_credentials(&username, PASSWORD).expect("valid credentials");
    sqlx::query!(
        "INSERT INTO realm.account (username, salt, password_verifier) VALUES ($1, $2, $3)",
        &username,
        &credentials.salt[..],
        &credentials.verifier[..],
    )
    .execute(&pool)
    .await
    .context("inserting test account")?;
    // One realm per client generation, tagged with the build it serves.
    sqlx::query!(
        "INSERT INTO realm.list (name, address, port, client_builds) VALUES ($1, '127.0.0.1', 8085, $2)",
        &vanilla_realm,
        &[i32::from(VANILLA_BUILD)],
    )
    .execute(&pool)
    .await
    .context("inserting vanilla realm")?;
    sqlx::query!(
        "INSERT INTO realm.list (name, address, port, client_builds) VALUES ($1, '127.0.0.1', 8086, $2)",
        &tbc_realm,
        &[i32::from(TBC_BUILD)],
    )
    .execute(&pool)
    .await
    .context("inserting tbc realm")?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server_pool = pool.clone();
    let server_config = crate::config::RealmdConfig::default();
    // The test aborts the task, so the shutdown future never needs to resolve.
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            &server_config,
            std::future::pending(),
        )
        .await
    });

    // A vanilla client (protocol 3) and a TBC client (protocol 8) authenticate against the one realmd.
    let vanilla = run_client(
        port,
        &username,
        3,
        VANILLA_BUILD,
        login::Generation::Vanilla,
    )
    .await;
    let tbc = run_client(port, &username, 8, TBC_BUILD, login::Generation::Modern).await;

    server.abort();
    sqlx::query!(
        "DELETE FROM realm.list WHERE name = ANY($1)",
        &[vanilla_realm.clone(), tbc_realm.clone()],
    )
    .execute(&pool)
    .await?;
    sqlx::query!("DELETE FROM realm.account WHERE username = $1", &username)
        .execute(&pool)
        .await?;

    let vanilla = vanilla?;
    assert!(
        vanilla.contains(&vanilla_realm) && !vanilla.contains(&tbc_realm),
        "vanilla client should see only the vanilla realm; got {vanilla:?}"
    );

    let tbc = tbc?;
    assert!(
        tbc.contains(&tbc_realm) && !tbc.contains(&vanilla_realm),
        "tbc client should see only the tbc realm; got {tbc:?}"
    );
    Ok(())
}

/// An authenticated client sitting on the realm-selection screen is not cut off by the logon
/// timeout: upstream arms the 30 s timer in `OnOpen` and cancels it as soon as the first command's
/// handler succeeds, so a later `REALM_LIST` (31 s in) is still answered.
///
/// upstream: classic/src/realmd/AuthSocket.cpp `AuthSocket::OnOpen` (:199-212) and the
/// `self->m_timeoutTimer.cancel()` after a successful handler (:277)
#[tokio::test]
#[ignore = "requires a running Postgres (docker-compose)"]
async fn an_authenticated_client_outlives_the_logon_timeout() -> Result<()> {
    let url = std::env::var("REALMD_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned());
    let pool = db::DbConfig {
        url,
        ..db::DbConfig::default()
    }
    .connect()
    .await
    .context("connecting to Postgres")?;
    db::REALMD_MIGRATIONS.run(&pool).await?;

    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos()
        % 10_000_000;
    let username = format!("ITOUT{suffix}");
    let credentials = auth::make_credentials(&username, PASSWORD).expect("valid credentials");
    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier) VALUES ($1, $2, $3)",
    )
    .bind(&username)
    .bind(&credentials.salt[..])
    .bind(&credentials.verifier[..])
    .execute(&pool)
    .await
    .context("inserting test account")?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server_pool = pool.clone();
    let server_config = crate::config::RealmdConfig::default();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            &server_config,
            std::future::pending(),
        )
        .await
    });

    let outcome = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
        stream
            .write_all(&login::client::logon_challenge(3, VANILLA_BUILD, &username))
            .await?;
        let challenge = read_message(&mut stream, |buf| {
            login::client::read_challenge_response(&mut &buf[..])
        })
        .await?;
        let (Some(server_public_key), Some(salt)) = (challenge.server_public_key, challenge.salt)
        else {
            return Err(anyhow!("challenge failed: {:#04X}", challenge.result));
        };
        let client = srp_client(
            &username,
            &challenge.generator,
            &challenge.large_safe_prime,
            server_public_key,
            salt,
        )?;
        stream
            .write_all(&login::client::logon_proof(
                client.client_public_key(),
                client.client_proof(),
            ))
            .await?;
        read_message(&mut stream, |buf| {
            login::client::read_logon_proof_response(&mut &buf[..])
        })
        .await?;
        // Idle on the realm-selection screen past the 30 s logon timeout, then ask again.
        tokio::time::sleep(std::time::Duration::from_secs(31)).await;
        stream.write_all(&login::client::realm_list()).await?;
        read_message(&mut stream, |buf| {
            login::client::read_realm_list_response(&mut &buf[..], login::Generation::Vanilla)
        })
        .await
    }
    .await;

    server.abort();
    sqlx::query("DELETE FROM realm.account WHERE username = $1")
        .bind(&username)
        .execute(&pool)
        .await?;

    outcome.context("a realm list request 31 s after authenticating must still be answered")?;
    Ok(())
}

/// Runs one full handshake and returns the realm names the server advertised.
///
/// Both generations take the SAME path: the protocol version byte and the build in the challenge
/// are what make the server pick its shapes, and `generation` is what makes these readers expect
/// them. Anything that had to differ per generation beyond those three arguments would itself be a
/// finding, so there is one runner rather than two.
async fn run_client(
    port: u16,
    username: &str,
    protocol_version: u8,
    build: u16,
    generation: login::Generation,
) -> Result<Vec<String>> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;

    // --- logon challenge ---
    stream
        .write_all(&login::client::logon_challenge(
            protocol_version,
            build,
            username,
        ))
        .await?;
    let challenge = read_message(&mut stream, |buf| {
        login::client::read_challenge_response(&mut &buf[..])
    })
    .await
    .context("reading challenge")?;
    let (Some(server_public_key), Some(salt)) = (challenge.server_public_key, challenge.salt)
    else {
        return Err(anyhow!(
            "challenge was not a success: result {:#04X}",
            challenge.result
        ));
    };

    let client = srp_client(
        username,
        &challenge.generator,
        &challenge.large_safe_prime,
        server_public_key,
        salt,
    )?;

    // --- logon proof ---
    stream
        .write_all(&login::client::logon_proof(
            client.client_public_key(),
            client.client_proof(),
        ))
        .await?;
    let server_proof = read_message(&mut stream, |buf| {
        login::client::read_logon_proof_response(&mut &buf[..])
    })
    .await
    .context("reading proof")?;
    client
        .verify_server_proof(server_proof)
        .map_err(|err| anyhow!("server proof M2 invalid: {err:?}"))?;

    // --- realm list ---
    stream.write_all(&login::client::realm_list()).await?;
    read_message(&mut stream, |buf| {
        login::client::read_realm_list_response(&mut &buf[..], generation)
    })
    .await
    .context("reading realm list")
}

/// Reads until one of the client readers stops asking for more bytes, then returns what it built.
///
/// The realm protocol gives a client no frame length to read to — every message ends where its own
/// fields end — so this is what a real client's incremental parser does. Only a truncation is
/// retried: any other error is a real disagreement about the layout, and more bytes would not
/// change the verdict. A message that never completes ends in a timeout rather than wedging the
/// suite.
async fn read_message<T>(
    stream: &mut TcpStream,
    parse: impl Fn(&[u8]) -> std::io::Result<T>,
) -> Result<T> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        match parse(&buf) {
            Ok(value) => return Ok(value),
            Err(err) if err.kind() != std::io::ErrorKind::UnexpectedEof => {
                return Err(anyhow!("{err}"));
            }
            Err(_) => {}
        }
        let read =
            tokio::time::timeout(std::time::Duration::from_secs(10), stream.read(&mut chunk))
                .await
                .context("server went quiet mid-message")??;
        if read == 0 {
            return Err(anyhow!(
                "server closed the connection after {} bytes",
                buf.len()
            ));
        }
        buf.extend_from_slice(chunk.get(..read).context("short read past the buffer")?);
    }
}

/// Computes the client-side SRP6 challenge from the server's challenge fields.
fn srp_client(
    username: &str,
    generator: &[u8],
    large_safe_prime: &[u8],
    server_public_key: [u8; 32],
    salt: [u8; 32],
) -> Result<SrpClientChallenge> {
    let generator = generator.first().copied().context("empty generator")?;
    let Ok(prime): Result<[u8; 32], _> = large_safe_prime.try_into() else {
        return Err(anyhow!("modulus N was not 32 bytes"));
    };
    let server_public_key =
        PublicKey::from_le_bytes(server_public_key).map_err(|err| anyhow!("invalid B: {err:?}"))?;
    Ok(SrpClientChallenge::new(
        NormalizedString::new(username)?,
        NormalizedString::new(PASSWORD)?,
        generator,
        prime,
        server_public_key,
        salt,
    ))
}
