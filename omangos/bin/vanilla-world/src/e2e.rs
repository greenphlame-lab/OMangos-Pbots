//! End-to-end M2/M3 tests: drive a client through the world handshake, character selection, and
//! entering the world, against a live world server.
//!
//! `world_handshake_and_character_select` exercises enumerate → create → enumerate → delete over the
//! encrypted channel. `enter_world_after_login` creates a character, sends `CMSG_PLAYER_LOGIN`, and
//! asserts the server emits the enter-world packet sequence (starting with `SMSG_LOGIN_VERIFY_WORLD`)
//! followed by the player's own `SMSG_UPDATE_OBJECT`, then logs out. Both sides speak the protocol
//! through `wow_world_messages`.
//!
//! Requires the dev Postgres (docker-compose) and the extracted data root in `MANGOS_DATA_DIR`.
//! `#[ignore]`d so the default suite stays offline; run with
//! `MANGOS_DATA_DIR=… cargo nextest run -p vanilla-world --run-ignored all`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use db::PgPool;
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout_at;
use wire::MovementInfo;
use wire::messages::{
    Character, Object, ObjectType, ServerPacket, bank_slot_result, client, opcode, parse_server,
    trainer_spell_state,
};
use world_core::WorldHandle;
use world_core::quests::dialog;
use wow_srp::normalized_string::NormalizedString;
use wow_srp::vanilla_header::{HeaderCrypto, ProofSeed};

use crate::server;

const CLIENT_BUILD: u32 = 5875;
use wire::opcodes::SMSG_COMPRESSED_UPDATE_OBJECT as SMSG_COMPRESSED_UPDATE_OBJECT_OP;
use wire::opcodes::SMSG_MONSTER_MOVE as SMSG_MONSTER_MOVE_OP;
use wire::opcodes::SMSG_QUESTGIVER_OFFER_REWARD;
use wire::opcodes::SMSG_QUESTGIVER_QUEST_COMPLETE;
use wire::opcodes::SMSG_QUESTGIVER_QUEST_DETAILS;
use wire::opcodes::SMSG_UPDATE_OBJECT as SMSG_UPDATE_OBJECT_OP;

use wire::Vector3d;

/// Connects to the dev Postgres in the `vanilla` schema, applying the realm and character migrations.
async fn connect_and_migrate() -> Result<PgPool> {
    // The realm schema is realmd's; applying it on its own connection keeps migration histories apart.
    let realm_pool = db::DbConfig {
        url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
        ..db::DbConfig::default()
    }
    .connect()
    .await
    .context("connecting to Postgres (realm)")?;
    db::REALMD_MIGRATIONS.run(&realm_pool).await?;

    let pool = db::DbConfig {
        url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
        search_path: "vanilla".to_owned(),
        ..db::DbConfig::default()
    }
    .connect()
    .await
    .context("connecting to Postgres (vanilla)")?;
    sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
        .execute(&pool)
        .await?;
    db::CHARACTER_MIGRATIONS.run(&pool).await?;
    // Seed the item-GUID allocator above the persisted MAX so fixtures (and the server under test)
    // mint GUIDs that never collide with existing rows. The static is process-global; seeding once
    // is enough, and `allocate()` is monotonic across every test sharing this DB.
    db::item_ids::seed_from_db(&pool).await?;
    Ok(pool)
}

/// Spawns the world registry backed by the extracted data root (`MANGOS_DATA_DIR`).
///
/// Protocol tests run **without** navigation data: dozens of parallel test servers loading nav
/// tiles contend on IO and stall map tasks nondeterministically. The dbc/maps artifacts are
/// exposed through a per-process symlink root that simply lacks `nav/` (the world degrades
/// gracefully). [`spawn_test_world_with_nav`] opts a dedicated test into the real root.
fn spawn_test_world(pool: &PgPool) -> (WorldHandle, Arc<dbc::Dbc>) {
    spawn_test_world_inner(pool, false, None)
}

/// Like [`spawn_test_world`], but with the real data root including `nav/`.
fn spawn_test_world_with_nav(pool: &PgPool) -> (WorldHandle, Arc<dbc::Dbc>) {
    spawn_test_world_inner(pool, true, None)
}

/// Like [`spawn_test_world`], but with the server-side bot host installed, so a logged-in bot
/// ticks its BT in-map (Phase C).
#[cfg(feature = "playerbots")]
fn spawn_test_world_with_bots(pool: &PgPool) -> (WorldHandle, Arc<dbc::Dbc>) {
    spawn_test_world_inner(
        pool,
        false,
        // A never-set shutdown flag: bots tick normally for the lifetime of the test.
        Some(std::sync::Arc::new(playerbot_host::HostFactory::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ))),
    )
}

/// Worker-thread stack for the world runtime under test. The server's `main` gives its workers
/// 16 MiB for an optimised build; the test profile is unoptimised, whose frames for the same cast
/// cascade are several times larger, so the harness reserves 64 MiB. Linux commits stack pages only
/// on touch, so the reservation costs nothing until a deep cascade uses it.
const WORLD_THREAD_STACK_SIZE: usize = 64 * 1024 * 1024;

fn spawn_test_world_inner(
    pool: &PgPool,
    with_nav: bool,
    bot_host_factory: Option<std::sync::Arc<dyn world_core::bot_host::BotHostFactory>>,
) -> (WorldHandle, Arc<dbc::Dbc>) {
    let data_dir = PathBuf::from(
        std::env::var("MANGOS_DATA_DIR")
            .expect("set MANGOS_DATA_DIR to the extracted data root (bin/extractor all)"),
    );
    let dbc = Arc::new(dbc::Dbc::load(data_dir.join("dbc")).expect("DBCs load"));
    let world_root = if with_nav {
        data_dir
    } else {
        let root = std::env::temp_dir().join(format!("mangos-e2e-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        for artifact in ["dbc", "maps"] {
            let link = root.join(artifact);
            if !link.exists() {
                let _ = std::os::unix::fs::symlink(data_dir.join(artifact), &link);
            }
        }
        root
    };
    // The world and every map task it spawns run on their own runtime, built as `main` builds the
    // server's but with [`WORLD_THREAD_STACK_SIZE`]. On the test's own runtime they would run on the
    // libtest thread's 2 MiB stack, which a single nested cast (a reflected spell bouncing
    // back through `land_spell` → `apply_damage` → `trigger_procs`) overflows. The runtime is
    // leaked: it must outlive the test's async body, and dropping a runtime from inside another
    // one panics. Each e2e test is its own process under nextest, so nothing accumulates.
    let world_runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_stack_size(WORLD_THREAD_STACK_SIZE)
            .build()
            .expect("building the e2e world runtime"),
    ));
    let _world_context = world_runtime.enter();
    let world = world_core::world::spawn(
        dbc.clone(),
        pool.clone(),
        world_root,
        content::registry(),
        std::sync::Arc::new(world_core::config::ServerConfig::default()),
        // The e2e harness is a single-realm fixture; realm id 0 (unset) is fine for its reports.
        0,
        bot_host_factory,
        // The e2e harness runs no population-manager thread, so there is nothing to drain a `.bot`
        // control channel: leave the seam unwired (`.bot` then reports playerbots disabled).
        None,
    );
    (world, dbc)
}

/// Inserts a test account with a known session key (as realmd would after logon).
async fn seed_account(pool: &PgPool, username: &str, session_key: &[u8; 40]) -> Result<()> {
    sqlx::query!(
        "INSERT INTO realm.account (username, salt, password_verifier, session_key) \
         VALUES ($1, $2, $3, $4)",
        username,
        &[0u8; 32][..],
        &[0u8; 32][..],
        &session_key[..],
    )
    .execute(pool)
    .await
    .context("inserting test account")?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn world_handshake_and_character_select() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("WTEST{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 3 + 1).unwrap_or(0));
    seed_account(&pool, &username, &session_key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_client(port, &username, &char_name, &session_key).await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn enter_world_after_login() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("WLOG{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 2 + 3).unwrap_or(0));
    seed_account(&pool, &username, &session_key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_login_client(port, &username, &char_name, &session_key).await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Completes the handshake, then drives enumerate → create → enumerate → delete → enumerate.
async fn run_client(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;

    // 1. A fresh account enumerates to no characters.
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    assert!(enumeration.is_empty(), "no characters yet");

    // 2. Create a human warrior.
    create_human_warrior(&mut stream, &mut crypto, char_name).await?;

    // 3. It now appears in the enumeration; read back its guid and name.
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let [character] = enumeration.as_slice() else {
        panic!("exactly one character after create");
    };
    assert_eq!(character.name, char_name, "name round-trips title-cased");
    let guid = character.guid;

    // 4. Delete it.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_CHAR_DELETE,
        &client::char_delete(guid),
    )
    .await?;
    let deleted = expect(&mut stream, &mut crypto, opcode::SMSG_CHAR_DELETE)
        .await
        .context("reading char delete")?;
    assert!(
        matches!(deleted, ServerPacket::CharDelete { result } if result == CHAR_DELETE_SUCCESS),
        "delete succeeds, got {}",
        deleted.name()
    );

    // 5. Enumeration is empty again.
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    assert!(enumeration.is_empty(), "no characters after delete");
    Ok(())
}

/// Creates a character, logs in, and asserts the enter-world sequence + self object, then logs out.
async fn run_login_client(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;

    create_human_warrior(&mut stream, &mut crypto, char_name).await?;
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let [character] = enumeration.as_slice() else {
        panic!("exactly one character before login");
    };
    let guid = character.guid;

    // Enter the world.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;

    // The sequence opens with SMSG_LOGIN_VERIFY_WORLD ...
    let first = read_packet(&mut stream, &mut crypto)
        .await
        .context("reading first enter-world packet")?;
    assert!(
        matches!(first, ServerPacket::LoginVerifyWorld { .. }),
        "enter-world starts with SMSG_LOGIN_VERIFY_WORLD, got {}",
        first.name()
    );

    // ... and the player's own object arrives within the sequence.
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { .. })
    })
    .await
    .context("the player's self SMSG_UPDATE_OBJECT is sent")?;

    // The client resolves unit names via CMSG_NAME_QUERY; the server must answer (otherwise names show
    // as "..."). A player guid has high part 0, so its raw value is just the low counter.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_NAME_QUERY,
        &client::name_query(guid),
    )
    .await?;
    let name = recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::NameQueryResponse { .. })
    })
    .await
    .context("server answers CMSG_NAME_QUERY")?;
    let ServerPacket::NameQueryResponse { name, .. } = name else {
        unreachable!("recv_until matched SMSG_NAME_QUERY_RESPONSE");
    };
    assert_eq!(name, char_name, "name query returns the name");

    // Casting a known spell without its resource round-trips a cast failure. It has to be a spell
    // the character actually knows: an unknown spell id is dropped silently before any resource
    // check (`cast_state.rs`, matching `SpellHandler.cpp`'s "not in spellbook" early return), so
    // the test would wait forever for a reply the server is right not to send.
    //
    // Heroic Strike (78) is in `playercreateinfo_spell` for race 1 / class 1 and costs rage, which
    // a fresh warrior standing still has none of. Battle Shout (6673) — which this test used to
    // cast, on the stated belief that a fresh warrior knows it — is NOT in that table; the starting
    // set is 78, 81, 107, 196, 198, 201, 203, 204, 522, ....
    let unpayable: u32 = 78;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_CAST_SPELL,
        &client::cast_spell(unpayable, None),
    )
    .await?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::CastResult { spell_id, .. } if *spell_id == unpayable),
    )
    .await
    .context("the server answers an unpayable cast with SMSG_CAST_RESULT")?;

    // Log out cleanly; the server acknowledges with SMSG_LOGOUT_COMPLETE.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_LOGOUT_REQUEST,
        &client::logout_request(),
    )
    .await?;
    // The server arms a 20 s logout countdown; instant logout needs resting, a taxi or GM, and a
    // fresh warrior in Northshire is none of those. upstream:
    // `WorldSession::HandleLogoutRequestOpcode`.
    recv_until_within(&mut stream, &mut crypto, Duration::from_secs(30), |m| {
        matches!(m, ServerPacket::LogoutComplete)
    })
    .await
    .context("logout completes after the 20s countdown")?;

    // Logout returns to character select on the *same* connection (it does not disconnect): the
    // client can enumerate again and the character is still there.
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum after logout")?;
    assert_eq!(
        enumeration.len(),
        1,
        "after logout the character is back in the list on the same connection"
    );
    Ok(())
}

/// Sends `CMSG_CHAR_CREATE` for a human warrior and asserts success.
async fn create_human_warrior(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    name: &str,
) -> Result<()> {
    create_character(stream, crypto, name, RACE_HUMAN, CLASS_WARRIOR).await
}

async fn create_warrior(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    name: &str,
    race: u8,
) -> Result<()> {
    create_character(stream, crypto, name, race, CLASS_WARRIOR).await
}

async fn create_character(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    name: &str,
    race: u8,
    class: u8,
) -> Result<()> {
    send(
        &mut *stream,
        crypto,
        opcode::CMSG_CHAR_CREATE,
        &client::char_create(&wire::messages::CharCreateReq {
            name: name.to_owned(),
            race,
            class,
            gender: GENDER_MALE,
            skin: 0,
            face: 0,
            hair_style: 0,
            hair_color: 0,
            facial_hair: 0,
        }),
    )
    .await?;
    let created = expect(&mut *stream, &mut *crypto, opcode::SMSG_CHAR_CREATE)
        .await
        .context("reading char create")?;
    assert!(
        matches!(created, ServerPacket::CharCreate { result } if result == CHAR_CREATE_SUCCESS),
        "create succeeds, got {}",
        created.name()
    );
    Ok(())
}

/// Runs the world handshake and returns the keyed client cipher.
async fn handshake(
    stream: &mut TcpStream,
    username: &str,
    session_key: &[u8; 40],
) -> Result<HeaderCrypto> {
    // The challenge is the ONE server packet that arrives unencrypted: it carries the seed the
    // cipher is keyed from, so it necessarily precedes the cipher.
    let ServerPacket::AuthChallenge { server_seed } = read_unencrypted(stream)
        .await
        .context("reading auth challenge")?
    else {
        anyhow::bail!("the world server opens with SMSG_AUTH_CHALLENGE");
    };

    let normalized = NormalizedString::new(username)?;
    let client_seed = ProofSeed::new();
    let client_seed_value = client_seed.seed();
    let (client_proof, crypto) =
        client_seed.into_client_header_crypto(&normalized, *session_key, server_seed);

    send_unencrypted(
        &mut *stream,
        opcode::CMSG_AUTH_SESSION,
        &client::auth_session(CLIENT_BUILD, username, client_seed_value, &client_proof),
    )
    .await?;

    let mut crypto = crypto;
    let response = expect(stream, &mut crypto, opcode::SMSG_AUTH_RESPONSE)
        .await
        .context("reading auth response")?;
    // `AUTH_OK` is the raw byte the reference writes, not a modelled outcome: every other value is
    // a refusal, and naming them is `world-core`'s job, not the wire's.
    assert!(
        matches!(response, ServerPacket::AuthResponse { result } if result == AUTH_OK),
        "handshake should succeed, got {}",
        response.name()
    );
    Ok(crypto)
}

/// Deletes the test character and account.
async fn cleanup(pool: &PgPool, username: &str, char_name: &str) -> Result<()> {
    sqlx::query!(
        "DELETE FROM vanilla.character WHERE lower(name) = lower($1)",
        char_name
    )
    .execute(pool)
    .await?;
    sqlx::query!("DELETE FROM realm.account WHERE username = $1", username)
        .execute(pool)
        .await?;
    Ok(())
}

/// A unique value derived from the current time, to keep concurrent/repeat runs from colliding.
fn unique_suffix() -> Result<u128> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos())
}

/// A unique, letters-only, title-cased name (`T` + 7 lowercase letters) within the 12-char limit.
fn letters_name(seed: u128) -> String {
    let mut name = String::from("T");
    let mut value = seed;
    for _ in 0..7 {
        let letter = b'a' + u8::try_from(value % 26).expect("a remainder mod 26 fits in a byte");
        name.push(char::from(letter));
        value /= 26;
    }
    name
}

/// A level-10 warrior spends its first talent point: `.levelup 9` through the GM path,
/// then `CMSG_LEARN_TALENT` for Improved Heroic Strike rank 1 → `SMSG_LEARNED_SPELL`.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn talent_point_learns_improved_heroic_strike() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("TAL{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key = [7_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    // GM rights so `.levelup` works (read at session load).
    sqlx::query!(
        "UPDATE realm.account SET security_level = 3 WHERE username = $1",
        username,
    )
    .execute(&pool)
    .await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let (mut stream, mut crypto, _guid) =
        login_in_world(port, &username, &char_name, &session_key).await?;

    // Level to 10 through the GM command.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_MESSAGECHAT,
        &client::messagechat(
            u32::from(wire::messages::CHAT_MSG_SAY),
            LANG_COMMON,
            ".levelup 9",
        ),
    )
    .await?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::LevelUp(info) if info.level == 10),
    )
    .await
    .context("the GM levelup should report level 10")?;

    // Spend the point: Improved Heroic Strike (talent 124) rank 1.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_LEARN_TALENT,
        &client::learn_talent(124, 0),
    )
    .await?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::LearnedSpell { spell_id } if *spell_id == 12282),
    )
    .await
    .context("the talent rank spell should be learned")?;

    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_LOGOUT_REQUEST,
        &client::logout_request(),
    )
    .await?;
    drop(stream);
    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    Ok(())
}

/// Boats and zeppelins are map-wide objects: any login on the Eastern Kingdoms receives the
/// `MO_TRANSPORT` creates for the routes currently on that map, with the `TRANSPORT` update
/// flag's path-progress timestamp the client animates from.
///
/// upstream: `Transport::UpdateForMap` + the create's `UPDATEFLAG_TRANSPORT` block.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn transports_sail_into_view() -> Result<()> {
    /// `HIGHGUID_MO_TRANSPORT`.
    const MO_TRANSPORT_HIGH: u64 = 0x1FC0;
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("SHP{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [19_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let (mut stream, mut crypto, _guid) =
            login_in_world(port, &username, &char_name, &session_key).await?;
        // Transports arrive as plain CREATE_OBJECT — MO_TRANSPORT is not in the
        // reference's CREATE_OBJECT2 promotion switch (the client only registers a
        // boardable transport from this form).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, object_type: ObjectType::GameObject, .. }
                        if guid >> 48 == MO_TRANSPORT_HIGH)))
        })
        .await
        .context("a boat or zeppelin should be created for the new arrival")?;
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// The full zeppelin ride: board the Orgrimmar-Undercity zeppelin (an `ONTRANSPORT`
/// heartbeat), wait out the real schedule until the crossing, and assert the reference
/// sequence: the transfer pair with the transport block arrives, the deck is never
/// destroyed for the rider, and the worldport ack lands the player on Kalimdor.
///
/// Slow by nature (up to one full loop of the real timetable, ~6 minutes); run on demand.
// One linear wire conversation; the length is the packet sequence, not complexity.
#[expect(clippy::too_many_lines)]
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR; waits out the real zeppelin timetable"]
async fn zeppelin_carries_a_rider_across_maps() -> Result<()> {
    /// The Orgrimmar-Undercity zeppelin.
    const ZEPPELIN: u32 = 164_871;
    let zeppelin_guid =
        shared::ObjectGuid::from_high_counter(shared::HighGuid::MoTransport, ZEPPELIN).raw();
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("ZEP{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [21_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let (mut stream, mut crypto, guid) =
            login_in_world(port, &username, &char_name, &session_key).await?;

        // Board: a heartbeat whose movement info carries the deck-local offset. Written in
        // the REFERENCE layout (raw u64 transport guid, no timestamp) — what a real 1.12
        // client sends and what the server's wire reader parses; the typed crate would
        // pack the guid and append a phantom timestamp.
        let info = wire::MovementInfo {
            flags: wire::MOVEFLAG_ONTRANSPORT,
            transport: Some(wire::TransportPose {
                guid: zeppelin_guid,
                pos: wire::Vector3d {
                    x: 1.0,
                    y: 1.5,
                    z: 2.0,
                },
                orientation: 0.0,
            }),
            timestamp: 2,
            position: wire::Vector3d {
                x: 2050.0,
                y: 242.0,
                z: 99.0,
            },
            orientation: 0.0,
            ..wire::MovementInfo::default()
        };
        send_raw_movement(&mut stream, &mut crypto, 0x00EE, &info).await?;

        // Wait out the timetable for the crossing. The rider must never see its deck
        // destroyed; the loading-screen pair must carry the transport block.
        let mut pending_seen = false;
        for _ in 0..40 {
            let result = recv_until(&mut stream, &mut crypto, |m| match m {
                ServerPacket::TransferPending { .. } => true,
                ServerPacket::DestroyObject { guid } => *guid == zeppelin_guid,
                _ => false,
            })
            .await;
            match result {
                Ok(ServerPacket::TransferPending { map, transport }) => {
                    anyhow::ensure!(
                        map == MAP_KALIMDOR,
                        "the crossing should head to Kalimdor: map {map}"
                    );
                    anyhow::ensure!(
                        transport.is_some_and(|(entry, from_map)| {
                            entry == ZEPPELIN && from_map == MAP_EASTERN_KINGDOMS
                        }),
                        "the transfer should carry the zeppelin block: {transport:?}"
                    );
                    pending_seen = true;
                    break;
                }
                Ok(other) => {
                    anyhow::bail!("the rider's deck was destroyed under it: {}", other.name());
                }
                Err(_) => {} // window elapsed without either packet; keep waiting
            }
        }
        anyhow::ensure!(pending_seen, "no crossing within the timetable window");

        // The new-world coordinates are deck-local: our boarding offset.
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::NewWorld { map, position, .. }
                if *map == MAP_KALIMDOR
                    && (position.x - 1.0).abs() < 0.01
                    && (position.y - 1.5).abs() < 0.01)
        })
        .await
        .context("the new world should carry the deck-local offset")?;

        send(
            &mut stream,
            &mut crypto,
            opcode::MSG_MOVE_WORLDPORT_ACK,
            &client::move_worldport_ack(),
        )
        .await?;
        // The arrival creates are read raw: the rider's own create carries the deck
        // reference in the REFERENCE layout (raw u64 transport guid), which the typed
        // test reader cannot parse. The deck's own create must arrive first
        // (Map::SendInitSelf opens with the transport).
        let contains = |body: &[u8], needle: &[u8]| body.windows(needle.len()).any(|w| w == needle);
        let mut deck_prefix = vec![2_u8]; // UPDATETYPE_CREATE_OBJECT (never CREATE_OBJECT2)
        wire::write_packed_guid(zeppelin_guid, &mut deck_prefix);
        deck_prefix.push(5); // TYPEID_GAMEOBJECT
        let mut rider_prefix = vec![3_u8];
        wire::write_packed_guid(guid, &mut rider_prefix);
        rider_prefix.push(4); // TYPEID_PLAYER
        let deck_reference = zeppelin_guid.to_le_bytes();
        let mut deck_seen = false;
        recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
            if opcode != wire::SMSG_UPDATE_OBJECT {
                return false;
            }
            if contains(body, &deck_prefix) {
                deck_seen = true;
            }
            // The rider's block, with the raw deck guid in its movement info after it.
            body.windows(rider_prefix.len())
                .position(|w| w == rider_prefix)
                .is_some_and(|at| {
                    body.get(at..)
                        .is_some_and(|tail| contains(tail, &deck_reference))
                })
        })
        .await
        .context("Kalimdor should answer with the rider's create carrying the deck reference")?;
        anyhow::ensure!(
            deck_seen,
            "the deck's create must precede the rider's own create"
        );
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// A rider who logs out mid-route logs back in ON the deck: the aboard offset persists
/// (`aboard_*` columns), the login restore re-places them at the route's current position,
/// and the enter packet train opens with the deck create followed by the rider's own
/// create carrying the raw deck reference.
///
/// upstream: `Player::SaveToDB` (`transguid` + `trans_x/y/z/o`) + `Player::LoadFromDB`
/// (the transport arm).
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn zeppelin_rider_relogs_onto_the_deck() -> Result<()> {
    const ZEPPELIN: u32 = 164_871;
    let zeppelin_guid =
        shared::ObjectGuid::from_high_counter(shared::HighGuid::MoTransport, ZEPPELIN).raw();
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("ZRL{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [23_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let (mut stream, mut crypto, guid) =
            login_in_world(port, &username, &char_name, &session_key).await?;

        // Board: a reference-layout heartbeat carrying the deck-local offset.
        let info = wire::MovementInfo {
            flags: wire::MOVEFLAG_ONTRANSPORT,
            transport: Some(wire::TransportPose {
                guid: zeppelin_guid,
                pos: wire::Vector3d {
                    x: 1.0,
                    y: 1.5,
                    z: 2.0,
                },
                orientation: 0.0,
            }),
            timestamp: 2,
            position: wire::Vector3d {
                x: 2050.0,
                y: 242.0,
                z: 99.0,
            },
            orientation: 0.0,
            ..wire::MovementInfo::default()
        };
        send_raw_movement(&mut stream, &mut crypto, 0x00EE, &info).await?;

        // Give the map task a moment to track the boarding, then disconnect: the
        // session's leave persists the aboard columns before any later enter runs.
        tokio::time::sleep(Duration::from_millis(600)).await;
        drop(stream);
        tokio::time::sleep(Duration::from_millis(600)).await;

        // Relog the same character: the world registry places the rider back on the
        // deck wherever the route is now.
        let (mut stream, mut crypto, _) = relogin_in_world(port, &username, &session_key).await?;

        let contains = |body: &[u8], needle: &[u8]| body.windows(needle.len()).any(|w| w == needle);
        let mut deck_prefix = vec![2_u8]; // UPDATETYPE_CREATE_OBJECT (never CREATE_OBJECT2)
        wire::write_packed_guid(zeppelin_guid, &mut deck_prefix);
        deck_prefix.push(5); // TYPEID_GAMEOBJECT
        // A player is never in a `Map::Add` window, so even its self-create is plain CREATE_OBJECT.
        let mut rider_prefix = vec![2_u8]; // UPDATETYPE_CREATE_OBJECT
        wire::write_packed_guid(guid, &mut rider_prefix);
        rider_prefix.push(4); // TYPEID_PLAYER
        let deck_reference = zeppelin_guid.to_le_bytes();
        let mut deck_seen = false;
        recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
            if opcode != wire::SMSG_UPDATE_OBJECT {
                return false;
            }
            if contains(body, &deck_prefix) {
                deck_seen = true;
            }
            body.windows(rider_prefix.len())
                .position(|w| w == rider_prefix)
                .is_some_and(|at| {
                    body.get(at..)
                        .is_some_and(|tail| contains(tail, &deck_reference))
                })
        })
        .await
        .context("the relogged rider's create should carry the deck reference")?;
        anyhow::ensure!(
            deck_seen,
            "the deck's create must precede the relogged rider's own create"
        );
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// A GM `.tele Orgrimmar` from the Eastern Kingdoms crosses to Kalimdor: the loading-screen
/// pair arrives, the worldport ack re-enters, and the new map answers with the player's own
/// create-object at the destination.
///
/// upstream: `Player::TeleportTo` (far arm) + `WorldSession::HandleMoveWorldportAckOpcode`.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn gm_tele_crosses_maps() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("XMP{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [17_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    sqlx::query!(
        "UPDATE realm.account SET security_level = 3 WHERE username = $1",
        username,
    )
    .execute(&pool)
    .await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let (mut stream, mut crypto, guid) =
            login_in_world(port, &username, &char_name, &session_key).await?;

        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                ".tele Orgrimmar",
            ),
        )
        .await?;
        recv_until(
            &mut stream,
            &mut crypto,
            |m| matches!(m, ServerPacket::TransferPending { map, .. } if *map == MAP_KALIMDOR),
        )
        .await
        .context("the cross-map tele should open the loading screen")?;
        recv_until(
            &mut stream,
            &mut crypto,
            |m| matches!(m, ServerPacket::NewWorld { map, .. } if *map == MAP_KALIMDOR),
        )
        .await
        .context("the new-world coordinates should follow")?;

        // The loading screen finished: ack, then the new map sends our own create.
        // Two waits: Kalimdor's first boot (30k spawns) can exceed one recv window in the
        // unoptimized test profile.
        send(
            &mut stream,
            &mut crypto,
            opcode::MSG_MOVE_WORLDPORT_ACK,
            &client::move_worldport_ack(),
        )
        .await?;
        // The self-create packs the inventory item objects ahead of the player object,
        // so scan the whole update, not just the first object.
        let own_create = |m: &ServerPacket| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid: created, .. }
                        if *created == guid)))
        };
        if recv_until(&mut stream, &mut crypto, own_create)
            .await
            .is_err()
        {
            recv_until(&mut stream, &mut crypto, own_create)
                .await
                .context("Kalimdor should answer with the player's own create-object")?;
        }
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// The bank loop at an Ironforge banker: the window opens, an item deposits into core slot
/// 39, comes back out, and the first bag slot purchase fails broke / succeeds funded.
///
/// upstream: `HandleBankerActivateOpcode`/`HandleAutoBankItemOpcode`/
/// `HandleAutoStoreBankItemOpcode`/`HandleBuyBankSlotOpcode`.
// One linear wire conversation; the length is the packet sequence, not complexity.
#[expect(clippy::too_many_lines)]
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn bank_deposits_withdraws_and_sells_slots() -> Result<()> {
    /// Soleil Stonemantle, an Ironforge banker.
    const BANKER: u32 = 5099;
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("BNK{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [13_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    // GM rights so `.modify money` can fund the slot purchase.
    sqlx::query!(
        "UPDATE realm.account SET security_level = 3 WHERE username = $1",
        username,
    )
    .execute(&pool)
    .await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let (mut stream, mut crypto, _guid) =
            login_in_world(port, &username, &char_name, &session_key).await?;

        // Walk to the banker so her create arrives.
        send(
            &mut stream,
            &mut crypto,
            opcode::MSG_MOVE_HEARTBEAT,
            &client::movement(&MovementInfo {
                flags: 0,
                timestamp: 2,
                position: Vector3d {
                    x: -4895.6,
                    y: -1004.7,
                    z: 504.0,
                },
                orientation: 0.0,
                fall_time: 0,
                ..MovementInfo::default()
            }),
        )
        .await?;
        let mut banker = None;
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && shared::ObjectGuid::from_raw(guid).entry() == BANKER
            {
                banker = Some(guid);
            }
            banker.is_some()
        })
        .await
        .context("the banker should appear in Ironforge")?;
        let banker = banker.context("the banker create carries a guid")?;

        // The window opens.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_BANKER_ACTIVATE,
            &client::banker_activate(banker),
        )
        .await?;
        recv_until(
            &mut stream,
            &mut crypto,
            |m| matches!(m, ServerPacket::ShowBank { banker: shown } if *shown == banker),
        )
        .await
        .context("activating the banker should open the bank window")?;

        // The hearthstone (backpack slot 23) deposits into core bank slot 39.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_AUTOBANK_ITEM,
            &client::autobank_item(255, 23),
        )
        .await?;
        let mut deposited = 0;
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && let Some(guid) = update.iter().find_map(|object| match object {
                    Object::Values { mask, .. } => {
                        mask.player_bank_slot(0).filter(|guid| *guid != 0)
                    }
                    _ => None,
                })
            {
                deposited = guid;
            }
            deposited != 0
        })
        .await
        .context("the deposit should land in bank slot 39")?;

        // And comes back to the bags.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_AUTOSTORE_BANK_ITEM,
            &client::autostore_bank_item(255, 39),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Values { mask, .. }
                        if mask.player_bank_slot(0)
                            .is_some_and(|guid| guid == 0))))
        })
        .await
        .context("the withdrawal should clear bank slot 39")?;

        // Broke: the first bag slot (10 silver) is refused.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_BUY_BANK_SLOT,
            &client::buy_bank_slot(banker),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::BuyBankSlotResult { result }
                if *result == bank_slot_result::INSUFFICIENT_FUNDS)
        })
        .await
        .context("an empty purse should fail the slot purchase")?;

        // Funded: the purchase succeeds.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                ".modify money 100000",
            ),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if coinage_update(update).is_some_and(|money| money >= 100_000))
        })
        .await
        .context("the GM money grant should land")?;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_BUY_BANK_SLOT,
            &client::buy_bank_slot(banker),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::BuyBankSlotResult { result }
                if *result == bank_slot_result::OK)
        })
        .await
        .context("a funded purse should buy the first bank bag slot")?;
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Field report: selecting the deposit-box row in a banker's gossip menu did nothing. A banker
/// that carries the gossip npcflag (e.g. the Stormwind Burnsides) is opened with
/// `CMSG_GOSSIP_HELLO`/`CMSG_GOSSIP_SELECT_OPTION`, not the bare `CMSG_BANKER_ACTIVATE` — the
/// server must answer the selected `GOSSIP_OPTION_BANKER` with `SMSG_SHOW_BANK` itself.
///
/// upstream: `Player::OnGossipSelect` `GOSSIP_OPTION_BANKER` → `SendShowBank`.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn bank_opens_from_the_gossip_menu() -> Result<()> {
    /// Olivia Burnside, a Stormwind banker with the gossip flag (npcflags 257, menu 699).
    const BANKER: u32 = 2455;
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("GBK{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [17_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let (mut stream, mut crypto, _guid) =
            login_in_world(port, &username, &char_name, &session_key).await?;

        // Walk to the banker in the Stormwind bank so her create arrives.
        send(
            &mut stream,
            &mut crypto,
            opcode::MSG_MOVE_HEARTBEAT,
            &client::movement(&MovementInfo {
                flags: 0,
                timestamp: 2,
                position: Vector3d {
                    x: -8931.2,
                    y: 605.8,
                    z: 99.6,
                },
                orientation: 0.0,
                fall_time: 0,
                ..MovementInfo::default()
            }),
        )
        .await?;
        let mut banker = None;
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && shared::ObjectGuid::from_raw(guid).entry() == BANKER
            {
                banker = Some(guid);
            }
            banker.is_some()
        })
        .await
        .context("the Stormwind banker should appear")?;
        let banker = banker.context("the banker create carries a guid")?;

        // The client opens a gossip-flagged banker with CMSG_GOSSIP_HELLO; the menu carries the
        // single deposit-box row (gossip_menu_option 699/0, npcflag-filtered to the banker).
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_GOSSIP_HELLO,
            &client::gossip_hello(banker),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::GossipMessage { npc, options, .. }
                if *npc == banker
                    && matches!(options.as_slice(),
                        [row] if row.message == "I would like to check my deposit box."))
        })
        .await
        .context("the banker's gossip should carry the deposit-box row")?;

        // Selecting it must open the bank window server-side (the regression: this used to fall
        // into the unserviced-option catch-all that just closed the dialog).
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_GOSSIP_SELECT_OPTION,
            &client::gossip_select_option(banker, 0, None),
        )
        .await?;
        recv_until(
            &mut stream,
            &mut crypto,
            |m| matches!(m, ServerPacket::ShowBank { banker: shown } if *shown == banker),
        )
        .await
        .context("selecting the banker gossip option should open the bank window")?;
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Field report: after `.levelup` the trainer window went empty. The list must answer with
/// rows both before and after a GM level bump (states may shift, the rows never vanish).
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn trainer_list_survives_levelup() -> Result<()> {
    // Dannal Stern, the Deathknell warrior trainer behind the church; Battle Shout probe.
    trainer_levelup_probe(
        "TRL",
        RACE_HUMAN,
        CLASS_WARRIOR,
        2119,
        (1862.5, 1556.3, 94.9),
        6674,
    )
    .await
}

/// The mage variant: `.levelup` on a mana class exercises the maxpower1 arm of the level-up
/// update, and the mage trainer answers with a far larger list (146 rows).
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn mage_trainer_list_survives_levelup() -> Result<()> {
    // Khelden Bremen, the Northshire mage trainer; Fireball rank 2 wrapper probe.
    trainer_levelup_probe(
        "TRM",
        RACE_HUMAN,
        CLASS_MAGE,
        198,
        (-8851.6, -188.2, 89.5),
        1472,
    )
    .await
}

/// Field report: "I do not get rested in Undercity." Crossing into a capital zone
/// (`CMSG_ZONEUPDATE` 1497) must raise `PLAYER_FLAGS_RESTING` (the Zzz icon).
/// upstream: `Player::UpdateZone`'s `AREA_FLAG_CAPITAL` arm.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn undercity_grants_city_rest() -> Result<()> {
    /// `PLAYER_FLAGS_RESTING`.
    const RESTING: u32 = 0x20;
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("UCR{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [11_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
        let mut crypto = handshake(&mut stream, &username, &session_key).await?;
        create_character(
            &mut stream,
            &mut crypto,
            &char_name,
            RACE_UNDEAD,
            CLASS_MAGE,
        )
        .await?;
        let enumeration = char_enum(&mut stream, &mut crypto)
            .await
            .context("reading char enum")?;
        let guid = enumeration.first().expect("a character to log in as").guid;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_PLAYER_LOGIN,
            &client::player_login(guid),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { .. })
        })
        .await
        .context("draining the enter-world sequence")?;

        // Walk into the Trade Quarter and report the zone crossing like the client does.
        send(
            &mut stream,
            &mut crypto,
            opcode::MSG_MOVE_HEARTBEAT,
            &client::movement(&MovementInfo {
                flags: 0,
                timestamp: 2,
                position: Vector3d {
                    x: 1595.4,
                    y: 232.5,
                    z: -52.1,
                },
                orientation: 0.0,
                fall_time: 0,
                ..MovementInfo::default()
            }),
        )
        .await?;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_ZONEUPDATE,
            &client::zone_update(1497),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Values { mask, .. }
                        if mask.player_flags() & RESTING != 0)))
        })
        .await
        .context("entering Undercity should raise the resting flag")?;
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// The field report's exact shape: an undead mage at the Deathknell mage trainer.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn undead_mage_trainer_list_survives_levelup() -> Result<()> {
    // Cain Firesong, the Deathknell mage trainer.
    trainer_levelup_probe(
        "TUM",
        RACE_UNDEAD,
        CLASS_MAGE,
        2128,
        (2256.8, 233.2, 41.2),
        1472,
    )
    .await
}

/// Creates a fresh character of `race`/`class`, walks to the trainer, and asserts the trainer
/// list answers with rows both at level 1 and again after `.levelup 9`.
// One linear wire conversation; the length is the packet sequence, not complexity.
#[expect(clippy::too_many_lines)]
async fn trainer_levelup_probe(
    prefix: &str,
    race: u8,
    class: u8,
    trainer_entry: u32,
    trainer_pos: (f32, f32, f32),
    probe_spell: u32,
) -> Result<()> {
    let pool = connect_and_migrate().await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let suffix = unique_suffix()?;
    let username = format!("{prefix}{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key = [9_u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    sqlx::query!(
        "UPDATE realm.account SET security_level = 3 WHERE username = $1",
        username,
    )
    .execute(&pool)
    .await?;
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
        let mut crypto = handshake(&mut stream, &username, &session_key).await?;
        create_character(&mut stream, &mut crypto, &char_name, race, class).await?;
        let enumeration = char_enum(&mut stream, &mut crypto)
            .await
            .context("reading char enum")?;
        let guid = enumeration.first().expect("a character to log in as").guid;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_PLAYER_LOGIN,
            &client::player_login(guid),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { .. })
        })
        .await
        .context("draining the enter-world sequence to the self object")?;

        // Walk to the trainer so its create arrives.
        send(
            &mut stream,
            &mut crypto,
            opcode::MSG_MOVE_HEARTBEAT,
            &client::movement(&MovementInfo {
                flags: 0,
                timestamp: 2,
                position: Vector3d {
                    x: trainer_pos.0,
                    y: trainer_pos.1,
                    z: trainer_pos.2,
                },
                orientation: 0.0,
                fall_time: 0,
                ..MovementInfo::default()
            }),
        )
        .await?;
        let mut trainer = None;
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && shared::ObjectGuid::from_raw(guid).entry() == trainer_entry
            {
                trainer = Some(guid);
            }
            trainer.is_some()
        })
        .await
        .context("the class trainer should appear")?;
        let trainer = trainer.context("the trainer create carries a guid")?;

        // Level 1: the direct list request answers with rows (the probe row green).
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_TRAINER_LIST,
            &client::trainer_list(trainer),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::TrainerList { trainer: npc, services, .. }
                if *npc == trainer
                    && services.iter().any(|s| s.spell == probe_spell
                        && s.state == trainer_spell_state::GREEN))
        })
        .await
        .context("the level-1 trainer list should hold the probe row green")?;

        // Bump to 10 through the GM path.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                ".levelup 9",
            ),
        )
        .await?;
        recv_until(
            &mut stream,
            &mut crypto,
            |m| matches!(m, ServerPacket::LevelUp(info) if info.level == 10),
        )
        .await
        .context("the GM levelup should report level 10")?;

        // Level 10: re-opening the trainer must still list its rows — the probe row stays
        // (gray once known, green otherwise), and greens exist.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_TRAINER_LIST,
            &client::trainer_list(trainer),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::TrainerList { trainer: npc, services, .. }
                if *npc == trainer
                    && services.iter().any(|s| s.spell == probe_spell)
                    && services.iter().any(|s| s.state == trainer_spell_state::GREEN))
        })
        .await
        .context("the level-10 trainer list should keep its rows")?;
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn two_players_see_each_other() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let a_user = format!("WVA{}", suffix % 1_000_000);
    let b_user = format!("WVB{}", suffix % 1_000_000);
    let a_name = letters_name(suffix);
    let b_name = letters_name(suffix / 11 + 1);
    let key_a: [u8; 40] = std::array::from_fn(|i| u8::try_from(i + 1).unwrap_or(0));
    let key_b: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 2 + 5).unwrap_or(0));
    seed_account(&pool, &a_user, &key_a).await?;
    seed_account(&pool, &b_user, &key_b).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_two_clients(port, &a_user, &a_name, &key_a, &b_user, &b_name, &key_b).await;

    server.abort();
    cleanup(&pool, &a_user, &a_name).await?;
    cleanup(&pool, &b_user, &b_name).await?;
    outcome
}

/// Logs a fresh human of `class` into the world, draining to the self object — for tests needing a
/// mana class (a warrior cannot pay a spell's mana cost).
async fn login_class(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
    class: u8,
) -> Result<(TcpStream, HeaderCrypto, u64)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_character(&mut stream, &mut crypto, char_name, RACE_HUMAN, class).await?;
    let guid = enter_world(&mut stream, &mut crypto).await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { .. })
    })
    .await
    .context("draining the enter-world sequence to the self object")?;
    Ok((stream, crypto, guid))
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn split_item_into_an_equipped_bag() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("SPL{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 3 + 2).unwrap_or(0));
    seed_account(&pool, &username, &session_key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_split(port, &pool, &username, &char_name, &session_key).await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Seeds a known inventory — a 6-slot bag in slot 19 and a stack of 10 Linen Cloth in the backpack —
/// then splits 3 cloth into the equipped bag. Asserts the DB ends with two stacks: 7 in the backpack
/// and 3 inside the bag (which exercises split validation, the equipped-bag placement rules, and the
/// bag persistence path together).
async fn run_split(
    port: u16,
    pool: &PgPool,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    /// Linen Cloth (stack 20) and Small Red Pouch (a generic 6-slot bag).
    const LINEN_CLOTH: i32 = 2589;
    const SMALL_RED_POUCH: i32 = 805;
    const EQUIPPED_BAG: i16 = 255;
    const BAG_SLOT: i16 = 19; // first equipped-bag slot
    const CLOTH_SLOT: i16 = 23; // first backpack slot

    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_human_warrior(&mut stream, &mut crypto, char_name).await?;
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let guid = enumeration.first().expect("a character to log in as").guid;
    let owner: i32 =
        sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE lower(name) = lower($1)")
            .bind(char_name)
            .fetch_one(pool)
            .await?;

    // Replace the starting outfit with a controlled layout: bag in slot 19, cloth in backpack.
    // Deleting the item instances cascades to their `character_inventory` placements (FK ON DELETE).
    sqlx::query("DELETE FROM vanilla.item_instance WHERE owner_guid = $1")
        .bind(owner)
        .execute(pool)
        .await?;
    let place = |entry: i32, count: i32, bag: i16, slot: i16| {
        let pool = pool.clone();
        async move {
            let item_guid = i32::try_from(db::item_ids::allocate())?; // server-assigned now
            sqlx::query(
                "INSERT INTO vanilla.item_instance (item_guid, owner_guid, entry, stack_count) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(item_guid)
            .bind(owner)
            .bind(entry)
            .bind(count)
            .execute(&pool)
            .await?;
            sqlx::query(
                "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(owner)
            .bind(bag)
            .bind(slot)
            .bind(item_guid)
            .execute(&pool)
            .await?;
            anyhow::Ok(())
        }
    };
    place(SMALL_RED_POUCH, 1, EQUIPPED_BAG, BAG_SLOT).await?;
    place(LINEN_CLOTH, 10, EQUIPPED_BAG, CLOTH_SLOT).await?;

    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { .. })
    })
    .await
    .context("draining the enter-world sequence")?;

    // Split 3 cloth out of the backpack stack and into the bag's first slot.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_SPLIT_ITEM,
        &client::split_item(
            255,
            u8::try_from(CLOTH_SLOT).unwrap_or(0),
            u8::try_from(BAG_SLOT).unwrap_or(0),
            0,
            3,
        ),
    )
    .await?;

    // The split persists asynchronously; poll until the two stacks land.
    for _ in 0..40 {
        let stacks: Vec<(i16, i16, i32)> = sqlx::query_as(
            "SELECT ci.bag, ci.slot, ii.stack_count \
             FROM vanilla.item_instance ii \
             JOIN vanilla.character_inventory ci ON ci.item_guid = ii.item_guid \
             WHERE ii.owner_guid = $1 AND ii.entry = $2 \
             ORDER BY ci.bag, ci.slot",
        )
        .bind(owner)
        .bind(LINEN_CLOTH)
        .fetch_all(pool)
        .await?;
        // Ordered by bag ascending: the equipped bag (19) before the built-in bag (255).
        if stacks == vec![(BAG_SLOT, 0, 3), (EQUIPPED_BAG, CLOTH_SLOT, 7)] {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    anyhow::bail!("the split did not produce a 7-stack in the backpack and a 3-stack in the bag");
}

/// Seeds an account at GM tier (security 3) so its character can drive `.` commands.
async fn seed_gm_account(pool: &PgPool, username: &str, session_key: &[u8; 40]) -> Result<()> {
    seed_account(pool, username, session_key).await?;
    sqlx::query("UPDATE realm.account SET security_level = 3 WHERE username = $1")
        .bind(username)
        .execute(pool)
        .await
        .context("granting GM security")?;
    Ok(())
}

/// Sends a `Say` chat line — used to issue the dot-prefixed GM commands.
async fn say(stream: &mut TcpStream, crypto: &mut HeaderCrypto, message: &str) -> Result<()> {
    send(
        stream,
        crypto,
        opcode::CMSG_MESSAGECHAT,
        &client::messagechat(
            u32::from(wire::messages::CHAT_MSG_SAY),
            LANG_COMMON,
            message,
        ),
    )
    .await?;
    Ok(())
}

/// Like [`recv_until`] but bounded by `dur`; `Ok(None)` on timeout, so a send can be retried while
/// asynchronous world state (a party roster fanning to the map) settles.
async fn recv_within(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    dur: Duration,
    pred: impl FnMut(&ServerPacket) -> bool,
) -> Result<Option<ServerPacket>> {
    match tokio::time::timeout(dur, recv_until(stream, crypto, pred)).await {
        Ok(found) => found.map(Some),
        Err(_) => Ok(None),
    }
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn shared_quest_reaches_a_nearby_groupmate() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let a_user = format!("QSA{}", suffix % 1_000_000);
    let b_user = format!("QSB{}", suffix % 1_000_000);
    let a_name = letters_name(suffix);
    let b_name = letters_name(suffix / 11 + 1);
    let key_a: [u8; 40] = std::array::from_fn(|i| u8::try_from(i + 1).unwrap_or(0));
    let key_b: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 2 + 5).unwrap_or(0));
    seed_gm_account(&pool, &a_user, &key_a).await?; // A shares (needs `.quest add`)
    seed_account(&pool, &b_user, &key_b).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_quest_share(port, &a_user, &a_name, &key_a, &b_user, &b_name, &key_b).await;

    server.abort();
    cleanup(&pool, &a_user, &a_name).await?;
    cleanup(&pool, &b_user, &b_name).await?;
    outcome
}

/// A and B party up in the same starting zone; A `.quest add`s a sharable quest (7, Kobold Camp
/// Cleanup) and pushes it to the party. The server confirms the offer reached B with
/// `MSG_QUEST_PUSH_RESULT::SharingQuest` (which is only sent when the groupmate is eligible and gets
/// the dialog). The push is retried while the party roster fans from the world registry to the map.
async fn run_quest_share(
    port: u16,
    a_user: &str,
    a_name: &str,
    key_a: &[u8; 40],
    b_user: &str,
    b_name: &str,
    key_b: &[u8; 40],
) -> Result<()> {
    /// Give Gerard a Drink — `QUEST_FLAGS_SHARABLE`, no prerequisite, human-takeable at level 1.
    const SHARABLE_QUEST: u32 = 16;
    let (mut a_stream, mut a_crypto, _a_guid) = login_in_world(port, a_user, a_name, key_a).await?;
    let (mut b_stream, mut b_crypto, b_guid) = login_in_world(port, b_user, b_name, key_b).await?;

    // A must see B before inviting (and they start co-located, within share range).
    recv_until(&mut a_stream, &mut a_crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u } if object_guid(u) == Some(b_guid))
    })
    .await
    .context("A should see B in the starting zone")?;

    // Form the party: A invites B by name, B accepts.
    send(
        &mut a_stream,
        &mut a_crypto,
        opcode::CMSG_GROUP_INVITE,
        &client::group_invite(b_name),
    )
    .await?;
    recv_until(&mut b_stream, &mut b_crypto, |m| {
        matches!(m, ServerPacket::GroupInvite { .. })
    })
    .await
    .context("B should receive the group invite")?;
    send(
        &mut b_stream,
        &mut b_crypto,
        opcode::CMSG_GROUP_ACCEPT,
        &client::group_accept(),
    )
    .await?;
    recv_until(&mut a_stream, &mut a_crypto, |m| {
        matches!(m, ServerPacket::GroupList { .. })
    })
    .await
    .context("A should see the formed party (SMSG_GROUP_LIST)")?;

    // A takes the sharable quest, then pushes it to the party.
    say(&mut a_stream, &mut a_crypto, ".quest add 16").await?;

    // Retry the push until the result lands — both the quest-add and the roster fan-out to A's map
    // are asynchronous, so the first push may see an empty log or roster.
    for _ in 0..10 {
        send(
            &mut a_stream,
            &mut a_crypto,
            opcode::CMSG_PUSHQUESTTOPARTY,
            &client::push_quest_to_party(SHARABLE_QUEST),
        )
        .await?;
        if let Some(result) = recv_within(
            &mut a_stream,
            &mut a_crypto,
            Duration::from_millis(1500),
            |m| {
                matches!(m, ServerPacket::QuestPushResult { message: r, .. }
                    if *r == QUEST_PARTY_MSG_SHARING_QUEST)
            },
        )
        .await?
        {
            let ServerPacket::QuestPushResult { subject, .. } = result else {
                unreachable!("matched MSG_QUEST_PUSH_RESULT");
            };
            assert_eq!(
                subject, b_guid,
                "the push result names the groupmate who got the offer"
            );
            return Ok(());
        }
    }
    anyhow::bail!("A never received MSG_QUEST_PUSH_RESULT::SharingQuest for the shared quest");
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn reflected_spell_bounces_to_the_caster() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let a_user = format!("RFA{}", suffix % 1_000_000);
    let b_user = format!("RFB{}", suffix % 1_000_000);
    let a_name = letters_name(suffix);
    let b_name = letters_name(suffix / 11 + 1);
    let key_a: [u8; 40] = std::array::from_fn(|i| u8::try_from(i + 2).unwrap_or(0));
    let key_b: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 2 + 3).unwrap_or(0));
    seed_gm_account(&pool, &a_user, &key_a).await?; // A applies the reflect aura
    seed_gm_account(&pool, &b_user, &key_b).await?; // B learns the spell to cast

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_reflect(port, &a_user, &a_name, &key_a, &b_user, &b_name, &key_b).await;

    server.abort();
    cleanup(&pool, &a_user, &a_name).await?;
    cleanup(&pool, &b_user, &b_name).await?;
    outcome
}

/// A gives itself a 100% reflect-all-schools aura (13022, Fire and Arcane Reflect — aura 74) and B
/// casts Fireball (133, a `DAMAGE_CLASS_MAGIC` spell) at A. The shot bounces inside B's own cast:
/// B receives B's `SMSG_SPELL_GO` for Fireball listing A as a `SPELL_MISS_REFLECT` miss, and no
/// Fireball `SMSG_SPELL_GO` cast by A ever follows — the reflector casts nothing, the caster's own
/// spell rolls its reflect result on the caster. The cast is retried while the aura and the learned
/// spell settle (it is a permanent, charge-less reflect, so each cast bounces).
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::AddUnitTarget` (:983-1018, the
/// `reflectResult` rolled on `m_caster`), `Spell::WriteSpellGoTargets` (the `REFLECT` miss entry)
async fn run_reflect(
    port: u16,
    a_user: &str,
    a_name: &str,
    key_a: &[u8; 40],
    b_user: &str,
    b_name: &str,
    key_b: &[u8; 40],
) -> Result<()> {
    /// Fire and Arcane Reflect (aura 74, all schools, 100%).
    const REFLECT_ALL: &str = ".aura 13022";
    /// Fireball rank 1 — `DAMAGE_CLASS_MAGIC`, fire school.
    const FIREBALL: u32 = 133;
    /// `SPELL_MISS_REFLECT`. upstream: classic/src/game/Spells/SpellDefines.h `SpellMissInfo`
    const SPELL_MISS_REFLECT: u8 = 11;
    let (mut a_stream, mut a_crypto, a_guid) = login_in_world(port, a_user, a_name, key_a).await?;
    // B is a mage — a warrior cannot pay Fireball's mana cost.
    let (mut b_stream, mut b_crypto, b_guid) =
        login_class(port, b_user, b_name, key_b, CLASS_MAGE).await?;

    // B must see A to target it.
    recv_until(&mut b_stream, &mut b_crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u } if object_guid(u) == Some(a_guid))
    })
    .await
    .context("B should see A in the starting zone")?;

    // A shields itself with the reflect aura; B learns Fireball.
    say(&mut a_stream, &mut a_crypto, REFLECT_ALL).await?;
    say(&mut b_stream, &mut b_crypto, ".learn 133").await?;

    // Two players of one faction may not fight: B challenges A to a duel (Duel, 7266), A accepts
    // the flag it is handed, and the 3-second countdown runs out before B's first Fireball.
    say(&mut b_stream, &mut b_crypto, ".learn 7266").await?;
    let mut arbiter = None;
    for _ in 0..10 {
        send(
            &mut b_stream,
            &mut b_crypto,
            opcode::CMSG_CAST_SPELL,
            &client::cast_spell(7266, Some(a_guid)),
        )
        .await?;
        if let Some(ServerPacket::DuelRequested { arbiter: flag, .. }) = recv_within(
            &mut a_stream,
            &mut a_crypto,
            Duration::from_millis(1500),
            |m| matches!(m, ServerPacket::DuelRequested { .. }),
        )
        .await?
        {
            arbiter = Some(flag);
            break;
        }
    }
    let arbiter = arbiter.context("A was never challenged to the duel")?;
    send(
        &mut a_stream,
        &mut a_crypto,
        opcode::CMSG_DUEL_ACCEPTED,
        &arbiter.to_le_bytes(),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(3500)).await;

    // Retry the cast until B's own Fireball lists A as a reflect — the aura application and the
    // learned spell both settle asynchronously. Any Fireball cast by A is a failure.
    for _ in 0..10 {
        send(
            &mut b_stream,
            &mut b_crypto,
            opcode::CMSG_CAST_SPELL,
            &client::cast_spell(FIREBALL, Some(a_guid)),
        )
        .await?;
        let seen = recv_within(
            &mut b_stream,
            &mut b_crypto,
            Duration::from_millis(3000),
            |m| {
                matches!(m, ServerPacket::SpellGo(go)
                    if go.spell_id == FIREBALL
                        && (go.caster == a_guid
                            || (go.caster == b_guid
                                && go.misses.contains(&(a_guid, SPELL_MISS_REFLECT)))))
            },
        )
        .await?;
        match seen {
            Some(ServerPacket::SpellGo(go)) if go.caster == a_guid => {
                anyhow::bail!(
                    "A cast a Fireball of its own: the reflect re-cast from the reflector"
                );
            }
            Some(_) => {
                // No reflector cast follows the bounce.
                let echo = recv_within(
                    &mut b_stream,
                    &mut b_crypto,
                    Duration::from_millis(1500),
                    |m| {
                        matches!(m, ServerPacket::SpellGo(go)
                            if go.spell_id == FIREBALL && go.caster == a_guid)
                    },
                )
                .await?;
                anyhow::ensure!(
                    echo.is_none(),
                    "A cast a Fireball after the bounce: the reflect re-cast from the reflector"
                );
                return Ok(());
            }
            None => {}
        }
    }
    anyhow::bail!("B never received its Fireball's SMSG_SPELL_GO listing A as a reflect");
}

/// A ground-targeted spell cast with the clicked point in `TARGET_FLAG_DEST_LOCATION` and no unit
/// starts its cast: the destination reaches the map, so the cast is not refused for want of a
/// target. upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:259-264) →
/// `Spell::CheckCast` / `Spell::CheckRange` (the `TARGET_FLAG_DEST_LOCATION` arm, :6252-6261).
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn a_ground_targeted_cast_carries_its_clicked_point() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("GDT{}", suffix % 1_000_000);
    let name = letters_name(suffix / 7 + 3);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 1).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_ground_target(port, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// A human mage in Northshire learns Flamestrike (2120: a 3 s cast whose damage effect is
/// `TARGET_ENUM_UNITS_ENEMY_AOE_AT_DEST_LOC`), gets the mana to pay it, and clicks a point five
/// yards away. The server answers with the mage's `SMSG_SPELL_START`, never a refusal.
async fn run_ground_target(port: u16, user: &str, name: &str, key: &[u8; 40]) -> Result<()> {
    /// Flamestrike rank 1.
    const FLAMESTRIKE: u32 = 2120;
    /// `playercreateinfo` for a human: Northshire Abbey.
    const START: (f32, f32, f32) = (-8949.95, -132.493, 83.5312);
    let (mut stream, mut crypto, guid) = login_class(port, user, name, key, CLASS_MAGE).await?;
    say(&mut stream, &mut crypto, ".modify mana 5000").await?;
    say(&mut stream, &mut crypto, ".learn 2120").await?;
    let dest = (START.0 + 5.0, START.1, START.2);
    // The learned spell and the mana settle asynchronously: retry until the cast answers.
    for _ in 0..10 {
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_CAST_SPELL,
            &client::cast_spell_at_dest(FLAMESTRIKE, dest),
        )
        .await?;
        let answer = recv_within(
            &mut stream,
            &mut crypto,
            Duration::from_millis(1500),
            |m| match m {
                ServerPacket::SpellStart(start) => {
                    start.spell_id == FLAMESTRIKE && start.caster == guid
                }
                ServerPacket::CastResult { spell_id, .. } => *spell_id == FLAMESTRIKE,
                _ => false,
            },
        )
        .await?;
        match answer {
            Some(ServerPacket::SpellStart(_)) => return Ok(()),
            Some(ServerPacket::CastResult { outcome, .. }) => {
                anyhow::bail!("the ground-targeted Flamestrike was refused: {outcome:?}")
            }
            _ => {}
        }
    }
    anyhow::bail!("the ground-targeted Flamestrike never answered")
}

/// A caster-targeted buff must land on the caster even though the 1.12 client names the player's
/// current selection in `TARGET_FLAG_UNIT`. Regression guard for the bug where every self-buff
/// (Slice and Dice, Blade Flurry, Sprint, Evasion — 7007 of the 9989 aura-bearing 1.12 spells)
/// attached its aura to whatever the player had targeted, showing up on the mob instead of the
/// player. upstream: `Spell::SetTargetMap` case `TARGET_UNIT_CASTER`.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn self_buff_lands_on_the_caster_not_the_selected_target() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let a_user = format!("SBA{}", suffix % 1_000_000);
    let b_user = format!("SBB{}", suffix % 1_000_000);
    let a_name = letters_name(suffix);
    let b_name = letters_name(suffix / 11 + 1);
    let key_a: [u8; 40] = std::array::from_fn(|i| u8::try_from(i + 5).unwrap_or(0));
    let key_b: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 3 + 7).unwrap_or(0));
    seed_gm_account(&pool, &a_user, &key_a).await?; // A casts the self-buff
    seed_account(&pool, &b_user, &key_b).await?; // B is only ever the selected target

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_self_buff_targeting(
        port,
        &inspect_world,
        &a_user,
        &a_name,
        &key_a,
        &b_user,
        &b_name,
        &key_b,
    )
    .await;

    server.abort();
    cleanup(&pool, &a_user, &a_name).await?;
    cleanup(&pool, &b_user, &b_name).await?;
    outcome
}

/// A learns Blade Flurry (13877 — a single `SPELL_EFFECT_APPLY_AURA` on `TARGET_UNIT_CASTER`) and
/// casts it while B is its selected unit target, exactly the packet a real client sends for a
/// self-buff. The aura must appear on A and never on B.
#[cfg(feature = "inspect")]
#[expect(clippy::too_many_arguments)]
async fn run_self_buff_targeting(
    port: u16,
    world: &WorldHandle,
    a_user: &str,
    a_name: &str,
    key_a: &[u8; 40],
    b_user: &str,
    b_name: &str,
    key_b: &[u8; 40],
) -> Result<()> {
    /// Blade Flurry: `Effect[0] = APPLY_AURA`, `EffectImplicitTargetA[0] = TARGET_UNIT_CASTER`.
    const BLADE_FLURRY: u32 = 13877;
    // A is a rogue — Blade Flurry is a rogue ability, and a class that cannot cast it would make
    // this test pass/fail for the wrong reason.
    let (mut a_stream, mut a_crypto, a_guid) =
        login_class(port, a_user, a_name, key_a, CLASS_ROGUE).await?;
    let (mut b_stream, mut b_crypto, b_guid) = login_in_world(port, b_user, b_name, key_b).await?;

    // A must see B before it can name B as the cast's unit target.
    recv_until(&mut a_stream, &mut a_crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u } if object_guid(u) == Some(b_guid))
    })
    .await
    .context("A should see B in the starting zone")?;

    say(&mut a_stream, &mut a_crypto, ".learn 13877").await?;
    // Selection is what the real client reflects into the cast packet; set it so the scenario
    // matches a player casting a buff with a target selected, not just a hand-built packet.
    send(
        &mut a_stream,
        &mut a_crypto,
        opcode::CMSG_SET_SELECTION,
        &client::set_selection(b_guid),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(600)).await;

    // THE CAST: Blade Flurry with B named in TARGET_FLAG_UNIT — the shape the 1.12 client sends.
    let mut cast_fired = false;
    for _ in 0..10 {
        if cast_at_unit(
            &mut a_stream,
            &mut a_crypto,
            BLADE_FLURRY,
            b_guid,
            a_guid,
            Duration::from_millis(1500),
        )
        .await?
        {
            cast_fired = true;
            break;
        }
    }
    // Separate "the cast never happened" from "the cast landed on the wrong unit" — otherwise a
    // spell that silently fails to cast looks identical to a correctly-placed aura being absent.
    anyhow::ensure!(
        cast_fired,
        "A never cast Blade Flurry at all (no SMSG_SPELL_GO) — the cast failed, \
         which is a different defect from the aura landing on the wrong unit",
    );

    // Drain B's socket so its session stays live for the inspection reads below.
    let _ = recv_within(
        &mut b_stream,
        &mut b_crypto,
        Duration::from_millis(200),
        |_| false,
    )
    .await?;

    let holds_flurry = |view: &world_core::inspect::EntityView| {
        view.auras.iter().any(|a| a.spell_id == BLADE_FLURRY)
    };
    let caster = world
        .inspect_entity(a_guid)
        .await
        .context("the caster should have a live inspection view")?;
    let selected = world
        .inspect_entity(b_guid)
        .await
        .context("the selected target should have a live inspection view")?;

    anyhow::ensure!(
        holds_flurry(&caster),
        "Blade Flurry should buff the CASTER; caster auras were {:?}",
        caster.auras.iter().map(|a| a.spell_id).collect::<Vec<_>>(),
    );
    anyhow::ensure!(
        !holds_flurry(&selected),
        "Blade Flurry must NOT land on the selected target; its auras were {:?}",
        selected
            .auras
            .iter()
            .map(|a| a.spell_id)
            .collect::<Vec<_>>(),
    );
    Ok(())
}

/// A character that logs out at full health must come back at full health. Regression guard for the
/// login ordering bug: the stored health was clamped against the NAKED race/class/level maximum at
/// DB-load time, before equipment and auras raised the real maximum, and the later stat recompute
/// only ever clamps downward — so every relog returned the player at a fraction of their real pool.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn full_health_survives_a_relog() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("HPR{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 7 + 13).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_relog_health(port, &inspect_world, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// Logs in, records the full-health pool, logs out cleanly, logs back in, and asserts the player is
/// still at full health with the same maximum.
#[cfg(feature = "inspect")]
async fn run_relog_health(
    port: u16,
    world: &WorldHandle,
    user: &str,
    name: &str,
    key: &[u8; 40],
) -> Result<()> {
    /// Power Word: Fortitude rank 6 — `SPELL_AURA_MOD_STAT` stamina +54, 30 min. A persisted aura
    /// that raises max health well above the naked race/class/level pool, which is precisely the
    /// gap the login clamp used to discard. A fresh character's starting gear adds no health, so
    /// without a buff like this the naked and real maxima coincide and the bug cannot show.
    const FORTITUDE: u32 = 10938;
    let (mut stream, mut crypto, guid) = login_in_world(port, user, name, key).await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let naked = world
        .inspect_entity(guid)
        .await
        .context("the character should have a live inspection view at login")?;

    say(&mut stream, &mut crypto, &format!(".aura {FORTITUDE}")).await?;
    tokio::time::sleep(Duration::from_millis(900)).await;
    // Top the pool up so the logout value sits far above the naked maximum. Without this the buffed
    // pool is full but CURRENT health still sits near the naked value, and out-of-combat regen
    // during the reconnect would close that small gap and mask a clamp.
    let buffed_max = world
        .inspect_entity(guid)
        .await
        .context("the character should have a live inspection view after the buff")?
        .max_health;
    say(
        &mut stream,
        &mut crypto,
        &format!(".modify hp {buffed_max}"),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(900)).await;
    let before = world
        .inspect_entity(guid)
        .await
        .context("the character should have a live inspection view before logout")?;
    anyhow::ensure!(
        before.max_health > naked.max_health,
        "precondition: Fortitude should raise the max health pool above the naked {} (was {})",
        naked.max_health,
        before.max_health,
    );
    // The stored health must exceed the NAKED maximum — that is the value the old login path threw
    // away, and without it the round-trip below cannot distinguish a fix from a no-op.
    anyhow::ensure!(
        before.health > naked.max_health,
        "precondition: stored health ({}) must exceed the naked max ({}) for this to be a \
         meaningful round-trip",
        before.health,
        naked.max_health,
    );

    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_LOGOUT_REQUEST,
        &client::logout_request(),
    )
    .await?;
    // Let the logout persist the stored vitals before reconnecting.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drop(stream);

    let (_stream, _crypto, guid) = relogin_in_world(port, user, key).await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let after = world
        .inspect_entity(guid)
        .await
        .context("the character should have a live inspection view after relog")?;

    anyhow::ensure!(
        after.max_health == before.max_health,
        "the maximum health pool changed across the relog: {} -> {}",
        before.max_health,
        after.max_health,
    );
    // The heart of it: health must not be clamped down by the relog. The old path bounded the
    // stored value by the naked maximum at DB-load time, so it came back as `naked.max_health` no
    // matter how large the real pool was. Asserted as "no lower than we logged out at" rather than
    // an exact match, because health regenerates during the logout/reconnect gap.
    anyhow::ensure!(
        after.health >= before.health,
        "health was clamped by the relog: logged out at {}/{}, came back at {}/{} \
         (naked max is {} — landing at or below that is the pre-gear clamp)",
        before.health,
        before.max_health,
        after.health,
        after.max_health,
        naked.max_health,
    );
    Ok(())
}

/// An enchant on a worn item must actually do something. Every stat enchant in 1.12 is
/// `ITEM_ENCHANTMENT_TYPE_EQUIP_SPELL` — "+3 Strength" is enchant 70 casting spell 7466 — and that
/// type was unhandled, while the `ITEM_ENCHANTMENT_TYPE_STAT` branch the port did implement has no
/// rows at all in vanilla. So an enchanted item was indistinguishable from a plain one.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn an_equip_spell_enchant_applies_its_bonus() -> Result<()> {
    /// Enchant 1214 "+46 Stamina" (`EQUIP_SPELL` → spell 14958 "Increased Stamina 46",
    /// `SPELL_AURA_MOD_STAT` with misc 2 = stamina). Stamina is chosen over a flat health bonus
    /// because `SPELL_AURA_MOD_INCREASE_HEALTH` (34) is not implemented in this port, so that would
    /// measure the wrong thing — and over the neighbouring intellect enchants because the starting
    /// character need not have a mana pool at all.
    const ENCHANT: i32 = 1214;
    /// The first 20 stamina are 1 health each, the rest 10 — so +46 stamina is a large, obvious
    /// jump whichever side of the knee the character sits on.
    const MIN_BONUS: u32 = 46;
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("ENC{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 17 + 29).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Log in once to create the character and record its unenchanted pool.
        let (mut stream, mut crypto, guid) = login_in_world(port, &user, &name, &key).await?;
        tokio::time::sleep(Duration::from_millis(900)).await;
        let before = inspect_world
            .inspect_entity(guid)
            .await
            .context("the character should have a live inspection view")?
            .max_health;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_LOGOUT_REQUEST,
            &client::logout_request(),
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        drop(stream);

        // Enchant one of its equipped starting items directly — there is no GM enchant command.
        let enchanted = sqlx::query!(
            "UPDATE vanilla.item_instance SET perm_enchant_id = $1 \
             WHERE item_guid = ( \
                 SELECT inv.item_guid FROM vanilla.character_inventory inv \
                 JOIN vanilla.character c ON c.guid = inv.owner_guid \
                 WHERE c.name = $2 AND inv.bag = 255 AND inv.slot <= 18 \
                 ORDER BY inv.slot LIMIT 1)",
            ENCHANT,
            name,
        )
        .execute(&pool)
        .await?
        .rows_affected();
        anyhow::ensure!(
            enchanted == 1,
            "precondition: expected to enchant exactly one equipped starting item, touched \
             {enchanted} rows"
        );

        let (_stream, _crypto, guid) = relogin_in_world(port, &user, &key).await?;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let after = inspect_world
            .inspect_entity(guid)
            .await
            .context("the character should have a live inspection view after the relog")?
            .max_health;

        anyhow::ensure!(
            after >= before + MIN_BONUS,
            "the EQUIP_SPELL enchant granted nothing: max health {before} -> {after}, expected at \
             least +{MIN_BONUS} from +46 stamina",
        );
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// A rolled random suffix ("of the Bear") must grant its stats too. In 1.12 a suffix is stored as
/// enchant ids in the item's property slots and delivers its bonus through the very same
/// `ITEM_ENCHANTMENT_TYPE_EQUIP_SPELL` arm as a permanent enchant — 2991 of the 2991 non-trivial
/// random-property enchant effects are that type — so the unhandled arm silently flattened every
/// green suffix item to its base stats as well.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn a_random_suffix_applies_its_bonus() -> Result<()> {
    /// Random property 1272, whose property slot holds enchant 1214 "+46 Stamina" (spell 14958) —
    /// the same bonus the permanent-enchant test measures, reached by the other route.
    const RANDOM_PROP: i32 = 1272;
    /// The first 20 stamina are 1 health each, the rest 10 — so +46 stamina is a large, obvious
    /// jump whichever side of the knee the character sits on.
    const MIN_BONUS: u32 = 46;
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("SFX{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 19 + 31).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Log in once to create the character and record its plain pool.
        let (mut stream, mut crypto, guid) = login_in_world(port, &user, &name, &key).await?;
        tokio::time::sleep(Duration::from_millis(900)).await;
        let before = inspect_world
            .inspect_entity(guid)
            .await
            .context("the character should have a live inspection view")?
            .max_health;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_LOGOUT_REQUEST,
            &client::logout_request(),
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        drop(stream);

        // Roll the suffix onto one of its equipped starting items directly.
        let rolled = sqlx::query!(
            "UPDATE vanilla.item_instance SET randomprop_id = $1 \
             WHERE item_guid = ( \
                 SELECT inv.item_guid FROM vanilla.character_inventory inv \
                 JOIN vanilla.character c ON c.guid = inv.owner_guid \
                 WHERE c.name = $2 AND inv.bag = 255 AND inv.slot <= 18 \
                 ORDER BY inv.slot LIMIT 1)",
            RANDOM_PROP,
            name,
        )
        .execute(&pool)
        .await?
        .rows_affected();
        anyhow::ensure!(
            rolled == 1,
            "precondition: expected to roll the suffix onto exactly one equipped starting item, \
             touched {rolled} rows"
        );

        let (_stream, _crypto, guid) = relogin_in_world(port, &user, &key).await?;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let after = inspect_world
            .inspect_entity(guid)
            .await
            .context("the character should have a live inspection view after the relog")?
            .max_health;

        anyhow::ensure!(
            after >= before + MIN_BONUS,
            "the random suffix granted nothing: max health {before} -> {after}, expected at least \
             +{MIN_BONUS} from +46 stamina",
        );
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// The same enchant on TWO worn items must count twice. Aura identity was keyed on spell id alone,
/// so a matched pair of enchanted items collapsed into a single aura and quietly lost half the
/// bonus; the reference tells the two apart by their cast item and lets passive holders coexist.
///
/// The test calibrates itself: it measures what ONE copy of the enchant is worth on this very
/// character, then requires the second copy to add exactly as much again. A fixed health floor
/// could not tell the two cases apart — a single +46 stamina is already worth ~460 health at
/// level 1, where every point sits above the 20-point knee.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn the_same_enchant_on_two_items_counts_twice() -> Result<()> {
    /// Enchant 1214 "+46 Stamina" (`EQUIP_SPELL` → spell 14958), put on two worn items at once.
    const ENCHANT: i32 = 1214;
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("TWO{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 23 + 37).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Enchants the character's `count` lowest equipped slots, and reports the max health it
        // logs back in with.
        let enchant_and_measure = |count: i64| {
            let (pool, user, name, key) = (pool.clone(), user.clone(), name.clone(), key);
            let inspect_world = inspect_world.clone();
            async move {
                let enchanted = sqlx::query!(
                    "UPDATE vanilla.item_instance SET perm_enchant_id = $1 \
                     WHERE item_guid IN ( \
                         SELECT inv.item_guid FROM vanilla.character_inventory inv \
                         JOIN vanilla.character c ON c.guid = inv.owner_guid \
                         WHERE c.name = $2 AND inv.bag = 255 AND inv.slot <= 18 \
                         ORDER BY inv.slot LIMIT $3)",
                    ENCHANT,
                    name,
                    count,
                )
                .execute(&pool)
                .await?
                .rows_affected();
                anyhow::ensure!(
                    enchanted == u64::try_from(count).unwrap_or(0),
                    "precondition: expected to enchant exactly {count} equipped starting items, \
                     touched {enchanted} rows"
                );
                let (_stream, _crypto, guid) = relogin_in_world(port, &user, &key).await?;
                tokio::time::sleep(Duration::from_millis(1500)).await;
                let health = inspect_world
                    .inspect_entity(guid)
                    .await
                    .context("the character should have a live inspection view")?
                    .max_health;
                Ok::<u32, anyhow::Error>(health)
            }
        };

        // Log in once to create the character and record its unenchanted pool.
        let (mut stream, mut crypto, guid) = login_in_world(port, &user, &name, &key).await?;
        tokio::time::sleep(Duration::from_millis(900)).await;
        let bare = inspect_world
            .inspect_entity(guid)
            .await
            .context("the character should have a live inspection view")?
            .max_health;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_LOGOUT_REQUEST,
            &client::logout_request(),
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(1200)).await;
        drop(stream);

        // One enchanted item, then a second carrying the very same enchant.
        let one = enchant_and_measure(1).await?;
        let two = enchant_and_measure(2).await?;

        let single = one.saturating_sub(bare);
        let double = two.saturating_sub(bare);
        anyhow::ensure!(
            single > 0,
            "precondition: one enchant should already grant health, got {bare} -> {one}"
        );
        anyhow::ensure!(
            double == single * 2,
            "the second item's identical enchant was swallowed: bare {bare}, one enchant {one} \
             (+{single}), two enchants {two} (+{double}) — the second copy should have added \
             another {single}",
        );
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// The fix loop's fast regression net: one scripted minute that walks the whole core loop, so a
/// batch that broke the game in a way a player notices inside their first minute cannot land.
///
/// The full `--run-ignored all` sweep takes eleven minutes and is the per-session gate. This is the
/// per-batch one. It deliberately asserts INVARIANTS — monotonic, non-zero, state transitions —
/// and never exact numbers: melee damage, crit and miss are all rolls, and a test that pins a
/// rolled value is a test that fails for no reason.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn campaign_smoke() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("SMK{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 7 + 29).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_campaign_smoke(port, &inspect_world, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// The body of [`campaign_smoke`], split out so the server is always torn down.
#[cfg(feature = "inspect")]
async fn run_campaign_smoke(
    port: u16,
    world: &world_core::WorldHandle,
    user: &str,
    name: &str,
    key: &[u8; 40],
) -> Result<()> {
    /// A level-1 Northshire boar — low enough that a levelled warrior kills it in a few swings.
    const BOAR: u32 = 2809;

    // 1. Log in. `login_in_world` covers the handshake, character create, enter-world and the
    //    first self object; if any of that were broken nothing below could run.
    let (mut stream, mut crypto, player) = login_in_world(port, user, name, key).await?;
    let before = world
        .inspect_entity(player)
        .await
        .context("the player should be inspectable right after entering the world")?;
    anyhow::ensure!(before.alive, "a freshly created character should be alive");
    anyhow::ensure!(
        before.max_health > 0,
        "a freshly created character should have a stat block, got max_health 0"
    );

    // 2. Level up, so the boar dies in a sensible number of swings.
    say(&mut stream, &mut crypto, ".levelup 9").await?;
    let levelled = poll_entity(world, player, "the player should reach level 10", |view| {
        view.level >= 10
    })
    .await?;
    anyhow::ensure!(
        levelled.max_health > before.max_health,
        "levelling should raise max health: {} -> {}",
        before.max_health,
        levelled.max_health
    );

    // 3. Spawn a sparring partner and engage it.
    let boar = spawn_and_select_hostile(&mut stream, &mut crypto, BOAR).await?;
    let boar_before = world
        .inspect_entity(boar)
        .await
        .context("the tempspawned boar should be inspectable")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_ATTACKSWING,
        &client::attack_swing(boar),
    )
    .await?;

    // 4. The swing loop must actually do something: the boar loses health and the player is
    //    pulled into combat with it. Both are invariants — how MUCH damage is a roll.
    let hit = poll_entity(world, boar, "the boar should take melee damage", |view| {
        view.health < boar_before.max_health || !view.alive
    })
    .await?;
    anyhow::ensure!(
        hit.health < boar_before.max_health || !hit.alive,
        "the boar should have lost health from the swing"
    );
    let fighting = poll_entity(
        world,
        player,
        "the player should enter combat when swinging",
        |view| view.in_combat || !hit.alive,
    )
    .await?;
    anyhow::ensure!(
        fighting.cast_spell_id == 0,
        "no cast should be stuck in flight after a melee swing, found spell {}",
        fighting.cast_spell_id
    );

    // 5. Finish it. Auto-swing alone is a poor closer for a fixed budget — misses and the swing
    //    timer make the kill time a roll — so land the last blow with `.damage`, which still runs
    //    the real apply-damage -> death -> kill-credit path rather than teleporting the corpse in.
    say(&mut stream, &mut crypto, ".damage 500").await?;
    let dead = poll_entity(world, boar, "the boar should die when damaged", |view| {
        !view.alive || view.health == 0
    })
    .await?;
    anyhow::ensure!(!dead.alive || dead.health == 0, "the boar should be dead");
    let after_kill = poll_entity(
        world,
        player,
        "the player should drop out of combat once the boar dies",
        |view| !view.in_combat,
    )
    .await?;
    anyhow::ensure!(
        after_kill.alive,
        "the player should survive a level-1 boar at level 10"
    );

    // 6. Teleport. Exercises the map/position write and the client's world-port handshake.
    say(&mut stream, &mut crypto, ".tele stormwind").await?;
    let ported = poll_entity(world, player, "the player should teleport", |view| {
        (view.x - after_kill.x).abs() > 1.0 || (view.y - after_kill.y).abs() > 1.0
    })
    .await?;
    anyhow::ensure!(ported.alive, "the player should survive a teleport");

    Ok(())
}

/// Polls `inspect_entity` until `pred` holds, or fails with `what` after ~25 s.
///
/// The inspection view is a snapshot taken on the map thread, so the only sound way to wait on a
/// world-state change is to re-read it.
#[cfg(feature = "inspect")]
async fn poll_entity(
    world: &world_core::WorldHandle,
    guid: u64,
    what: &str,
    mut pred: impl FnMut(&world_core::inspect::EntityView) -> bool,
) -> Result<world_core::inspect::EntityView> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    let mut last = None;
    while tokio::time::Instant::now() < deadline {
        if let Some(view) = world.inspect_entity(guid).await {
            if pred(&view) {
                return Ok(view);
            }
            last = Some(view);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    match last {
        Some(view) => anyhow::bail!(
            "{what} (timed out; last seen hp {}/{} alive {} in_combat {} level {})",
            view.health,
            view.max_health,
            view.alive,
            view.in_combat,
            view.level
        ),
        None => anyhow::bail!("{what} (timed out; entity never became inspectable)"),
    }
}

/// A chance-on-hit weapon must actually proc. `ITEM_SPELLTRIGGER_CHANCE_ON_HIT` was not modelled at
/// all — the item loader kept only `ON_USE`/`ON_EQUIP` rows — so all 232 proc weapons were just
/// their stat blocks. Thunderfury is the probe: 1.9s speed at 6 PPM is a 19% chance per swing.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn thunderfury_procs_its_chain_lightning_on_hit() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("TFY{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 13 + 23).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_thunderfury_proc(port, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// The warrior is handed Thunderfury, equips it, and swings at a boar until the proc fires. The
/// master sees `SMSG_SPELL_GO` for 21992 cast by itself — the chain lightning going off.
#[cfg(feature = "inspect")]
async fn run_thunderfury_proc(port: u16, user: &str, name: &str, key: &[u8; 40]) -> Result<()> {
    /// Thunderfury, Blessed Blade of the Windseeker — `spelltrigger 2`, 6 PPM, 1.9s speed.
    const THUNDERFURY: u32 = 19019;
    /// The proc it rolls.
    const THUNDERFURY_PROC: u32 = 21992;
    /// Level-1 Boar — something to swing at. It dies fast, so respawn as needed.
    const HOSTILE: u32 = 2809;
    let (mut stream, mut crypto, player) = login_in_world(port, user, name, key).await?;

    // Thunderfury is `requiredlevel 60`; a fresh character simply cannot equip it.
    say(&mut stream, &mut crypto, ".levelup 60").await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    say(&mut stream, &mut crypto, &format!(".additem {THUNDERFURY}")).await?;
    tokio::time::sleep(Duration::from_millis(900)).await;
    // A fresh character's backpack already holds starting items, so the sword's slot is not fixed —
    // try each backpack slot; the wrong ones are rejected harmlessly.
    for slot in 23..=38 {
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_AUTOEQUIP_ITEM,
            &client::autoequip_item(255, slot),
        )
        .await?;
    }
    tokio::time::sleep(Duration::from_millis(1200)).await;

    // Swing until the 19%-per-swing proc lands. Boars die, so keep spawning fresh ones.
    for _ in 0..8 {
        let hostile = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_ATTACKSWING,
            &client::attack_swing(hostile),
        )
        .await?;
        if recv_within(&mut stream, &mut crypto, Duration::from_secs(6), |m| {
            matches!(m, ServerPacket::SpellGo(go)
                if go.spell_id == THUNDERFURY_PROC && go.caster == player)
        })
        .await?
        .is_some()
        {
            return Ok(());
        }
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_ATTACKSTOP,
            &client::attack_stop(),
        )
        .await?;
    }
    anyhow::bail!(
        "Thunderfury never procced {THUNDERFURY_PROC} across many swings — a 6 PPM weapon at 1.9s \
         speed should fire roughly every fifth swing"
    )
}

/// Thunderfury's chain must carry only the effects that actually chain. Its resistance debuff has
/// `EffectChainTarget = 5`; its 300-damage bolt and its cyclone slow have none, so a jumped-to enemy
/// should be debuffed and nothing else. The port took the highest chain count across the whole spell
/// and ran every effect on all five links, so each proc damaged and cycloned every nearby enemy.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn thunderfury_jumps_only_its_debuff_to_the_second_enemy() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("TFJ{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 29 + 41).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_thunderfury_chain_split(port, &inspect_world, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// Swings Thunderfury at one boar with a second standing beside it, and inspects the SECOND boar the
/// moment the proc goes off: it must carry the resistance debuff, must NOT carry the cyclone, and
/// must be untouched — a level-1 boar hit by the 300-damage bolt would simply be dead.
#[cfg(feature = "inspect")]
async fn run_thunderfury_chain_split(
    port: u16,
    world: &WorldHandle,
    user: &str,
    name: &str,
    key: &[u8; 40],
) -> Result<()> {
    /// Thunderfury, Blessed Blade of the Windseeker.
    const THUNDERFURY: u32 = 19019;
    /// Its proc: -25 nature resistance chaining to 5, 300 nature damage, and a triggered cyclone.
    const THUNDERFURY_PROC: u32 = 21992;
    /// The cyclone the proc triggers — 20% attack-speed slow, primary target only.
    const THUNDERFURY_CYCLONE: u32 = 27648;
    /// Level-1 Boar — the same sparring partner the sibling proc test uses. Its fragility is the
    /// point for the bystander: a boar that takes the 300-damage bolt is simply dead, so "did the
    /// damage chain?" needs no health arithmetic.
    const HOSTILE: u32 = 2809;
    let (mut stream, mut crypto, player) = login_in_world(port, user, name, key).await?;

    // Thunderfury is `requiredlevel 60`.
    say(&mut stream, &mut crypto, ".levelup 60").await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    say(&mut stream, &mut crypto, &format!(".additem {THUNDERFURY}")).await?;
    tokio::time::sleep(Duration::from_millis(900)).await;
    for slot in 23..=38 {
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_AUTOEQUIP_ITEM,
            &client::autoequip_item(255, slot),
        )
        .await?;
    }
    tokio::time::sleep(Duration::from_millis(1200)).await;

    // The bystander goes down first and is then left strictly alone — never selected, never struck.
    let bystander = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;

    // A level-60 warrior one-shots a boar and swings stop on a corpse, so each round brings a fresh
    // primary to keep swinging at, exactly as the sibling proc test does. After each round the
    // bystander is inspected: the chain reaching it is what the test is here to judge.
    for _ in 0..8 {
        let struck = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;
        anyhow::ensure!(struck != bystander, "the primary must not be the bystander");
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_ATTACKSWING,
            &client::attack_swing(struck),
        )
        .await?;
        let procced = recv_within(&mut stream, &mut crypto, Duration::from_secs(6), |m| {
            matches!(m, ServerPacket::SpellGo(go)
                if go.spell_id == THUNDERFURY_PROC && go.caster == player)
        })
        .await?
        .is_some();
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_ATTACKSTOP,
            &client::attack_stop(),
        )
        .await?;
        if !procced {
            continue;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;

        // A boar that took the bolt is dead and gone, which is a failure all by itself.
        let Some(view) = world.inspect_entity(bystander).await else {
            anyhow::bail!(
                "the damage chained: the bystander boar is gone after the proc, but only the \
                 resistance debuff carries a chain count — the 300-damage bolt belongs to the \
                 primary target alone"
            );
        };
        let auras: Vec<u32> = view.auras.iter().map(|aura| aura.spell_id).collect();
        anyhow::ensure!(
            view.alive && view.health == view.max_health,
            "the damage chained: the bystander boar is at {}/{} health (alive {}), but only the \
             resistance debuff jumps",
            view.health,
            view.max_health,
            view.alive,
        );
        anyhow::ensure!(
            !auras.contains(&THUNDERFURY_CYCLONE),
            "the cyclone chained: the bystander boar carries {THUNDERFURY_CYCLONE}, but that \
             effect has no chain count and belongs to the primary target alone (auras {auras:?})"
        );
        // Only a proc that actually reached the bystander proves the debuff still jumps; if this
        // one stopped short, swing again rather than passing on a chain that never arrived.
        if auras.contains(&THUNDERFURY_PROC) {
            return Ok(());
        }
    }
    anyhow::bail!(
        "the chain never reached the bystander across many procs, so the split was never \
         exercised — expected the {THUNDERFURY_PROC} resistance debuff to jump to it"
    )
}

/// Blade Flurry must CLEAVE: while its haste aura is up, a landed swing echoes onto a second nearby
/// enemy. Its aura is `MOD_MELEE_HASTE` rather than a proc-trigger, so the generic proc sweep never
/// saw it and the buff granted attack speed and nothing else.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn blade_flurry_cleaves_onto_a_second_enemy() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("BFC{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 11 + 19).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_blade_flurry_cleave(port, &inspect_world, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// The rogue spawns TWO boars, buffs Blade Flurry, and attacks only the first. The second must lose
/// health anyway — that is the cleave, and it is the only thing that distinguishes the working buff
/// from the haste-only one.
#[cfg(feature = "inspect")]
async fn run_blade_flurry_cleave(
    port: u16,
    world: &WorldHandle,
    user: &str,
    name: &str,
    key: &[u8; 40],
) -> Result<()> {
    /// Blade Flurry — the haste aura carrying the cleave.
    const BLADE_FLURRY: u32 = 13877;
    /// Level-1 Boar.
    const HOSTILE: u32 = 2809;
    let (mut stream, mut crypto, rogue) = login_class(port, user, name, key, CLASS_ROGUE).await?;
    say(&mut stream, &mut crypto, &format!(".learn {BLADE_FLURRY}")).await?;

    // Two boars at the rogue's feet: one to hit, one to be cleaved onto.
    let struck = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;
    let bystander = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;
    anyhow::ensure!(
        struck != bystander,
        "the two tempspawns must be distinct for the cleave to have somewhere to go",
    );

    // Buff up, then attack ONLY the first boar.
    let buffed = cast_at_unit(
        &mut stream,
        &mut crypto,
        BLADE_FLURRY,
        struck,
        rogue,
        Duration::from_secs(2),
    )
    .await?;
    anyhow::ensure!(
        buffed,
        "the rogue never cast Blade Flurry (no SMSG_SPELL_GO)"
    );
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_SET_SELECTION,
        &client::set_selection(struck),
    )
    .await?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_ATTACKSWING,
        &client::attack_swing(struck),
    )
    .await?;

    // Watch the BYSTANDER — never attacked, never selected. Only the cleave can hurt it.
    let mut cleaved = false;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        if let Some(view) = world.inspect_entity(bystander).await
            && view.health < view.max_health
        {
            cleaved = true;
            break;
        }
    }
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_ATTACKSTOP,
        &client::attack_stop(),
    )
    .await?;
    anyhow::ensure!(
        cleaved,
        "Blade Flurry did not cleave: the second boar took no damage while the rogue attacked the \
         first with the buff up",
    );
    Ok(())
}

/// A self-targeted HEAL must heal the caster, not the selected enemy. The aura-holder redirect only
/// moved `SPELL_EFFECT_APPLY_AURA`; every other effect kind on `TARGET_UNIT_CASTER` (heal, energize,
/// create-item, dummy — 4011 effects in 1.12) still resolves to whatever the cast packet named.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn self_heal_heals_the_caster_not_the_selected_enemy() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("SHL{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 9 + 17).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_self_heal(port, &inspect_world, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// The priest drops to low health, selects a hostile, and casts Desperate Prayer (13908 —
/// `SPELL_EFFECT_HEAL` on `TARGET_UNIT_CASTER`). Its own health must go up.
#[cfg(feature = "inspect")]
async fn run_self_heal(
    port: u16,
    world: &WorldHandle,
    user: &str,
    name: &str,
    key: &[u8; 40],
) -> Result<()> {
    /// Desperate Prayer rank 1 — heals the caster, `EffectImplicitTargetA = TARGET_UNIT_CASTER`.
    const DESPERATE_PRAYER: u32 = 13908;
    /// Level-1 Boar — merely something hostile to have selected while casting.
    const HOSTILE: u32 = 2809;
    let (mut stream, mut crypto, priest) = login_class(port, user, name, key, CLASS_PRIEST).await?;

    say(
        &mut stream,
        &mut crypto,
        &format!(".learn {DESPERATE_PRAYER}"),
    )
    .await?;
    let hostile = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;
    // Take real damage so the heal has room to show. `.modify hp` would move the MAXIMUM too, so
    // let the boar do it — it aggros on spawn. (Poll rather than sleep a fixed time: how fast a
    // level-1 boar lands its first hit varies.)
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_ATTACKSWING,
        &client::attack_swing(hostile),
    )
    .await?;
    let mut before = None;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        if let Some(view) = world.inspect_entity(priest).await
            && view.health < view.max_health
            && view.alive
        {
            before = Some(view);
            break;
        }
    }
    let before = before.context(
        "precondition: the boar never damaged the priest, so the heal would have nothing to show",
    )?;
    // Stop swinging so melee damage does not race the heal measurement.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_ATTACKSTOP,
        &client::attack_stop(),
    )
    .await?;

    // THE CAST: a self-heal while an enemy is the packet's unit target.
    let fired = cast_at_unit(
        &mut stream,
        &mut crypto,
        DESPERATE_PRAYER,
        hostile,
        priest,
        Duration::from_secs(2),
    )
    .await?;
    anyhow::ensure!(
        fired,
        "the priest never cast Desperate Prayer (no SMSG_SPELL_GO)"
    );
    tokio::time::sleep(Duration::from_millis(900)).await;

    let after = world
        .inspect_entity(priest)
        .await
        .context("the priest should have a live inspection view after the heal")?;
    anyhow::ensure!(
        after.health > before.health,
        "a self-targeted heal did not heal its CASTER: {} -> {} (max {}) — it went to the \
         selected enemy instead",
        before.health,
        after.health,
        after.max_health,
    );
    Ok(())
}

/// Slice and Dice is the reported case and the interesting one: it splits its effects across two
/// units — `EffectImplicitTargetA = [TARGET_UNIT_ENEMY, TARGET_UNIT_CASTER]`, a dummy on the victim
/// plus the melee-haste aura on the rogue. A whole-spell "self only" test would miss it, so this
/// guards the per-effect resolution against the enemy-side effect dragging the aura onto the mob.
/// Needs real combo points, so the rogue builds one with Sinister Strike on a tempspawned boar.
#[cfg(feature = "inspect")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn slice_and_dice_buffs_the_rogue_not_the_victim() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("SND{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 11).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let inspect_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_slice_and_dice(port, &inspect_world, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// Casts `spell` naming `unit_target` in `TARGET_FLAG_UNIT` — the shape the 1.12 client sends, and
/// the one that provokes the caster-targeted-aura bug — then reports whether the server echoed an
/// `SMSG_SPELL_GO` for it within `window`. A `false` means the cast never happened, which is a
/// distinct outcome from a cast that landed on the wrong unit.
#[cfg(feature = "inspect")]
async fn cast_at_unit(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    spell: u32,
    unit_target: u64,
    caster: u64,
    window: Duration,
) -> Result<bool> {
    send(
        &mut *stream,
        crypto,
        opcode::CMSG_CAST_SPELL,
        &client::cast_spell(spell, Some(unit_target)),
    )
    .await?;
    Ok(recv_within(stream, crypto, window, |m| {
        matches!(m, ServerPacket::SpellGo(go)
            if go.spell_id == spell && go.caster == caster)
    })
    .await?
    .is_some())
}

/// Logs out and back in, then asserts the restored Slice and Dice holder is still in the buff row.
/// A restored holder goes through a different code path from a freshly applied one, and that path
/// also runs on every cross-map teleport — so a whole-spell polarity rule there would drop the buff
/// into the debuff row on zoning. Returns the fresh session.
#[cfg(feature = "inspect")]
async fn relog_and_assert_snd_still_a_buff(
    port: u16,
    world: &WorldHandle,
    user: &str,
    key: &[u8; 40],
    mut stream: TcpStream,
    crypto: &mut HeaderCrypto,
) -> Result<(TcpStream, HeaderCrypto, u64)> {
    /// Slice and Dice rank 1.
    const SLICE_AND_DICE: u32 = 5171;
    send(
        &mut stream,
        crypto,
        opcode::CMSG_LOGOUT_REQUEST,
        &client::logout_request(),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    drop(stream);

    let (stream, crypto, rogue) = relogin_in_world(port, user, key).await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let restored = world
        .inspect_entity(rogue)
        .await
        .context("the rogue should have a live inspection view after the relog")?;
    let snd = restored
        .auras
        .iter()
        .find(|a| a.spell_id == SLICE_AND_DICE)
        .context(
            "Slice and Dice should still be up after the relog (it is saved and restored); \
             without it the polarity assertion below would be vacuous",
        )?;
    anyhow::ensure!(
        !snd.is_harmful,
        "Slice and Dice flipped into the debuff row when the aura was RESTORED on login — the \
         restore path is using whole-spell polarity instead of the holder rule",
    );
    Ok((stream, crypto, rogue))
}

/// Asserts where a cast Slice and Dice ended up: on the rogue and not the victim, in the buff row,
/// and with a duration that reflects the combo points spent.
#[cfg(feature = "inspect")]
fn assert_slice_and_dice_landed(
    caster: &world_core::inspect::EntityView,
    victim: &world_core::inspect::EntityView,
) -> Result<()> {
    /// Slice and Dice rank 1.
    const SLICE_AND_DICE: u32 = 5171;
    /// `SpellDuration.dbc` row 185's base. It scales to 21000ms at five combo points, so a duration
    /// at or below this means the finisher applied its zero-point duration whatever it consumed.
    const BASE_DURATION_MS: u32 = 6000;
    let holds = |view: &world_core::inspect::EntityView| {
        view.auras.iter().any(|a| a.spell_id == SLICE_AND_DICE)
    };
    anyhow::ensure!(
        holds(caster),
        "Slice and Dice should buff the ROGUE; rogue auras were {:?}",
        caster.auras.iter().map(|a| a.spell_id).collect::<Vec<_>>(),
    );
    anyhow::ensure!(
        !holds(victim),
        "Slice and Dice must NOT land on the victim; victim auras were {:?}",
        victim.auras.iter().map(|a| a.spell_id).collect::<Vec<_>>(),
    );
    let snd = caster
        .auras
        .iter()
        .find(|a| a.spell_id == SLICE_AND_DICE)
        .context("just asserted the rogue holds Slice and Dice")?;
    // The enemy-targeted dummy at effect 0 makes the spell-wide positivity rule call the whole
    // spell negative; the holder's polarity has to come from the aura effect alone.
    anyhow::ensure!(
        !snd.is_harmful,
        "Slice and Dice must sit in the buff row, not the debuff row (is_harmful was true)",
    );
    anyhow::ensure!(
        snd.duration_ms > BASE_DURATION_MS,
        "Slice and Dice did not scale its duration with combo points: {}ms, base is {}ms \
         (5 points should reach 21000ms)",
        snd.duration_ms,
        BASE_DURATION_MS,
    );
    Ok(())
}

/// GM-`tempspawn`s creature `entry` at the caller's feet, waits for its create, and selects it —
/// the sparring partner setup shared by the combat-driven spell e2e. Returns its guid.
#[cfg(feature = "inspect")]
async fn spawn_and_select_hostile(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    entry: u32,
) -> Result<u64> {
    say(stream, crypto, &format!(".npc tempspawn {entry} 300")).await?;
    let mut hostile = None;
    recv_until(stream, crypto, |m| {
        if let ServerPacket::UpdateObject { objects: update } = m
            && is_creature_create(update)
            && let Some(guid) = object_guid(update)
            && shared::ObjectGuid::from_raw(guid).entry() == entry
        {
            hostile = Some(guid);
        }
        hostile.is_some()
    })
    .await
    .context("the tempspawned sparring partner should appear")?;
    let hostile = hostile.context("the sparring partner create carries a guid")?;

    send(
        &mut *stream,
        crypto,
        opcode::CMSG_SET_SELECTION,
        &client::set_selection(hostile),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(600)).await;
    Ok(hostile)
}

/// The rogue spawns a boar, builds a combo point with Sinister Strike, then casts Slice and Dice
/// with the boar as its unit target. The haste aura must sit on the rogue, never on the boar.
#[cfg(feature = "inspect")]
async fn run_slice_and_dice(
    port: u16,
    world: &WorldHandle,
    user: &str,
    name: &str,
    key: &[u8; 40],
) -> Result<()> {
    /// Level-1 Boar — the sparring partner. Kept at the rogue's own level so the builder lands
    /// reliably; a higher-level target raises the miss chance far more than its extra health helps.
    const HOSTILE: u32 = 2809;
    /// Sinister Strike rank 1 — a combo-point builder.
    const SINISTER_STRIKE: u32 = 1752;
    /// Slice and Dice rank 1 — dummy on the victim, melee-haste aura on the caster.
    const SLICE_AND_DICE: u32 = 5171;
    let (mut stream, mut crypto, rogue) = login_class(port, user, name, key, CLASS_ROGUE).await?;

    say(
        &mut stream,
        &mut crypto,
        &format!(".learn {SINISTER_STRIKE}"),
    )
    .await?;
    say(
        &mut stream,
        &mut crypto,
        &format!(".learn {SLICE_AND_DICE}"),
    )
    .await?;
    let hostile = spawn_and_select_hostile(&mut stream, &mut crypto, HOSTILE).await?;

    // Build a combo point, then finish with Slice and Dice. These are interleaved rather than run
    // as two separate loops because `SMSG_SPELL_GO` fires for a Sinister Strike that MISSES, and a
    // miss grants no combo point — so "the builder was cast" is not "a combo point exists". Retrying
    // the pair lets a missed builder simply come round again.
    let mut cast_fired = false;
    for _ in 0..12 {
        let builder = Duration::from_millis(700);
        cast_at_unit(
            &mut stream,
            &mut crypto,
            SINISTER_STRIKE,
            hostile,
            rogue,
            builder,
        )
        .await?;
        // Stop the auto-swing the strike started — the target must outlive the finisher.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_ATTACKSTOP,
            &client::attack_stop(),
        )
        .await?;

        // THE CAST: Slice and Dice naming the victim as its unit target, as the real client does.
        if cast_at_unit(
            &mut stream,
            &mut crypto,
            SLICE_AND_DICE,
            hostile,
            rogue,
            Duration::from_millis(900),
        )
        .await?
        {
            cast_fired = true;
            break;
        }
        // Let energy regenerate before the next builder+finisher pair.
        tokio::time::sleep(builder).await;
    }
    anyhow::ensure!(
        cast_fired,
        "the rogue never cast Slice and Dice (no SMSG_SPELL_GO) — no combo point, or the boar died, \
         either of which would make the aura-placement assertions below vacuous",
    );

    let caster = world
        .inspect_entity(rogue)
        .await
        .context("the rogue should have a live inspection view")?;
    let victim = world
        .inspect_entity(hostile)
        .await
        .context("the boar should have a live inspection view")?;
    assert_slice_and_dice_landed(&caster, &victim)?;

    let (mut stream, mut crypto, rogue) =
        relog_and_assert_snd_still_a_buff(port, world, user, key, stream, &mut crypto).await?;

    // …and the finisher must have SPENT the points. The relog above also gave energy time to
    // refill: a re-cast rejected for want of energy would pass this check whether or not the
    // points were consumed.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let energy = world
        .inspect_entity(rogue)
        .await
        .context("the rogue should still have a live inspection view")?
        .power;
    anyhow::ensure!(
        energy >= 25,
        "precondition: the rogue needs energy for the re-cast to test combo consumption, had {energy}",
    );
    // If it fires, the points were never consumed and could be spent forever.
    let recast = cast_at_unit(
        &mut stream,
        &mut crypto,
        SLICE_AND_DICE,
        hostile,
        rogue,
        Duration::from_millis(900),
    )
    .await?;
    anyhow::ensure!(
        !recast,
        "Slice and Dice cast a second time with no combo points built — the finisher is not \
         consuming them",
    );
    Ok(())
}

/// Two characters enter the same starting zone; A must see B appear, move, and disappear.
async fn run_two_clients(
    port: u16,
    a_user: &str,
    a_name: &str,
    key_a: &[u8; 40],
    b_user: &str,
    b_name: &str,
    key_b: &[u8; 40],
) -> Result<()> {
    let (mut a_stream, mut a_crypto, _) = login_in_world(port, a_user, a_name, key_a).await?;
    let (mut b_stream, mut b_crypto, b_guid) = login_in_world(port, b_user, b_name, key_b).await?;

    // 1. B entering range makes A receive B's create-object.
    recv_until(&mut a_stream, &mut a_crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u } if object_guid(u) == Some(b_guid))
    })
    .await
    .context("A should see B appear")?;

    // 2. B moves; A receives the relayed movement.
    send(
        &mut b_stream,
        &mut b_crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&sample_movement()),
    )
    .await?;
    recv_until(
        &mut a_stream,
        &mut a_crypto,
        |m| matches!(m, ServerPacket::PlayerMove { guid, .. } if *guid == b_guid),
    )
    .await
    .context("A should see B move")?;

    // 3. B says hello; A hears it with B's guid and language. (Human warriors speak Common.)
    send(
        &mut b_stream,
        &mut b_crypto,
        opcode::CMSG_MESSAGECHAT,
        &client::messagechat(
            u32::from(wire::messages::CHAT_MSG_SAY),
            LANG_COMMON,
            "Hello Azeroth",
        ),
    )
    .await?;
    recv_until(&mut a_stream, &mut a_crypto, |m| {
        matches!(m, ServerPacket::MessageChat(chat)
            if chat.text == "Hello Azeroth"
                && chat.language == LANG_COMMON
                && chat.chat_type == wire::messages::CHAT_MSG_SAY
                && chat.sender_guid == b_guid)
    })
    .await
    .context("A should hear B say hello")?;

    // 4. A whispers B by name; B receives the whisper, A the inform echo.
    send(
        &mut a_stream,
        &mut a_crypto,
        opcode::CMSG_MESSAGECHAT,
        &client::messagechat_whisper(LANG_COMMON, b_name, "psst"),
    )
    .await?;
    recv_until(&mut b_stream, &mut b_crypto, |m| {
        matches!(m, ServerPacket::MessageChat(chat)
            if chat.text == "psst"
                && chat.chat_type == wire::messages::CHAT_MSG_WHISPER)
    })
    .await
    .context("B should receive A's whisper")?;
    recv_until(&mut a_stream, &mut a_crypto, |m| {
        matches!(m, ServerPacket::MessageChat(chat)
            if chat.text == "psst"
                && chat.chat_type == wire::messages::CHAT_MSG_WHISPER_INFORM
                && chat.sender_guid == b_guid)
    })
    .await
    .context("A should receive the whisper inform echo")?;

    // 5. B logs out; A receives B's destroy.
    send(
        &mut b_stream,
        &mut b_crypto,
        opcode::CMSG_LOGOUT_REQUEST,
        &client::logout_request(),
    )
    .await?;
    // B leaves on the 20-second logout countdown, not immediately. Instant logout needs resting,
    // a taxi, or GM, and a fresh warrior standing in Northshire is none of those — faithful to
    // `WorldSession::HandleLogoutRequestOpcode`. `recv_until`'s 15-second deadline expires while
    // the server is still counting down, so this waits on the longer clock explicitly rather than
    // reading a correct delay as a missing packet.
    recv_until_within(
        &mut a_stream,
        &mut a_crypto,
        Duration::from_secs(30),
        |m| matches!(m, ServerPacket::DestroyObject { guid } if *guid == b_guid),
    )
    .await
    .context("A should see B disappear after B's 20s logout countdown")?;
    Ok(())
}

/// Logs a client all the way into the world, returning the connection, cipher, and the player's guid
/// (after draining the enter-world sequence up to its own object).
async fn login_in_world(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<(TcpStream, HeaderCrypto, u64)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_human_warrior(&mut stream, &mut crypto, char_name).await?;
    let guid = enter_world(&mut stream, &mut crypto).await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { .. })
    })
    .await
    .context("draining the enter-world sequence to the self object")?;
    Ok((stream, crypto, guid))
}

/// Logs an EXISTING character back in — no character create, and no draining, so the
/// caller can inspect the enter packet train from its very first frame.
async fn relogin_in_world(
    port: u16,
    username: &str,
    session_key: &[u8; 40],
) -> Result<(TcpStream, HeaderCrypto, u64)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    let guid = enter_world(&mut stream, &mut crypto).await?;
    Ok((stream, crypto, guid))
}

/// Enumerates characters and logs the first one in.
async fn enter_world(stream: &mut TcpStream, crypto: &mut HeaderCrypto) -> Result<u64> {
    let enumeration = char_enum(&mut *stream, crypto)
        .await
        .context("reading char enum")?;
    let guid = enumeration.first().expect("a character to log in as").guid;
    send(
        &mut *stream,
        crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;
    Ok(guid)
}

/// `SMSG_AUTH_RESPONSE`'s only success code. upstream: classic/src/game/SharedDefines.h
/// `AUTH_OK`.
const AUTH_OK: u8 = 0x0C;
/// `SMSG_CHAR_CREATE` / `SMSG_CHAR_DELETE` success. upstream: classic/src/game/SharedDefines.h
/// `ResponseCodes` — `CHAR_CREATE_SUCCESS` and `CHAR_DELETE_SUCCESS`.
const CHAR_CREATE_SUCCESS: u8 = 0x2E;
const CHAR_DELETE_SUCCESS: u8 = 0x39;
/// `Language::LANG_ADDON` — the pseudo-language addon traffic rides on, `0xFFFFFFFF` rather than a
/// `Languages` entry. upstream: classic/src/game/Chat/Chat.cpp `LANG_ADDON`.
#[cfg(feature = "playerbots")]
const LANG_ADDON: u32 = 0xFFFF_FFFF;
/// `ChrRaces.dbc` ids. upstream: classic/src/game/SharedDefines.h `Races`.
const RACE_HUMAN: u8 = 1;
const RACE_DWARF: u8 = 3;
const RACE_UNDEAD: u8 = 5;
/// `ChrClasses.dbc` ids. upstream: classic/src/game/SharedDefines.h `Classes`.
const CLASS_WARRIOR: u8 = 1;
const CLASS_HUNTER: u8 = 3;
#[cfg(feature = "inspect")]
const CLASS_ROGUE: u8 = 4;
#[cfg(feature = "inspect")]
const CLASS_PRIEST: u8 = 5;
const CLASS_MAGE: u8 = 8;
/// 0 male, 1 female — the byte the create screen sends.
const GENDER_MALE: u8 = 0;
/// `Map.dbc` ids. upstream: classic/src/game/Maps/Map.h.
const MAP_EASTERN_KINGDOMS: u32 = 0;
const MAP_KALIMDOR: u32 = 1;
/// `UNIT_STAND_STATE_SIT_MEDIUM_CHAIR`. upstream: classic/src/game/Entities/Unit.h
/// `UnitStandStateType`.
const UNIT_STAND_STATE_SIT_MEDIUM_CHAIR: u8 = 5;
/// `QUEST_PARTY_MSG_SHARING_QUEST`. upstream: classic/src/game/Quests/QuestDef.h.
const QUEST_PARTY_MSG_SHARING_QUEST: u8 = 0;

/// `Language::LANG_COMMON`. upstream: classic/src/game/SharedDefines.h `Languages`.
const LANG_COMMON: u32 = 7;

/// Sends one client packet before the cipher is keyed — only `CMSG_AUTH_SESSION` qualifies.
async fn send_unencrypted(stream: &mut TcpStream, opcode: u16, body: &[u8]) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let size = u16::try_from(body.len() + 4).context("a client body fits one frame")?;
    let mut frame = Vec::with_capacity(6 + body.len());
    frame.extend_from_slice(&size.to_be_bytes()); // the size is BIG-endian on the client header
    frame.extend_from_slice(&u32::from(opcode).to_le_bytes());
    frame.extend_from_slice(body);
    stream.write_all(&frame).await?;
    Ok(())
}

/// Reads the one server packet that arrives before the cipher exists: `SMSG_AUTH_CHALLENGE`.
async fn read_unencrypted(stream: &mut TcpStream) -> Result<ServerPacket> {
    use tokio::io::AsyncReadExt;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await?;
    let size = u16::from_be_bytes([header[0], header[1]]);
    let opcode = u16::from_le_bytes([header[2], header[3]]);
    let mut body = vec![0u8; usize::from(size.saturating_sub(2))];
    stream.read_exact(&mut body).await?;
    parse_server(opcode, &body).map_err(Into::into)
}

/// Reads the next server packet, whatever it is.
async fn read_packet(stream: &mut TcpStream, crypto: &mut HeaderCrypto) -> Result<ServerPacket> {
    let (opcode, body) = recv_frame(stream, crypto).await?;
    parse_server(opcode, &body).map_err(Into::into)
}

/// Reads the next server packet and asserts its opcode.
///
/// Strict where [`recv_until`] is patient: this is for the answers that must come back FIRST — a
/// query's response, a create's verdict. A different packet arriving here is a finding.
async fn expect(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    opcode: u16,
) -> Result<ServerPacket> {
    let (got, body) = recv_frame(stream, crypto).await?;
    anyhow::ensure!(
        got == opcode,
        "expected opcode {opcode:#06x}, got {got:#06x}"
    );
    Ok(parse_server(got, &body)?)
}

/// Sends `CMSG_CHAR_ENUM` and returns the roster it answers with.
async fn char_enum(stream: &mut TcpStream, crypto: &mut HeaderCrypto) -> Result<Vec<Character>> {
    send(
        &mut *stream,
        &mut *crypto,
        opcode::CMSG_CHAR_ENUM,
        &client::char_enum(),
    )
    .await?;
    let ServerPacket::CharEnum { characters } =
        expect(stream, crypto, opcode::SMSG_CHAR_ENUM).await?
    else {
        unreachable!("expect() asserted the opcode");
    };
    Ok(characters)
}

/// Sends one client packet as an encrypted frame: the 6-byte client header, then the body.
///
/// This is the whole client send path. The bodies come from `wire::messages::client`, which is a
/// SEPARATE implementation from the server's readers — the point of the fork is that the two halves
/// disagree loudly rather than agreeing on a shape no real client sends.
async fn send(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    opcode: u16,
    body: &[u8],
) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let size = u16::try_from(body.len() + 4).context("a client body fits one frame")?;
    let header = crypto
        .encrypter()
        .encrypt_client_header(size, u32::from(opcode));
    stream.write_all(&header).await?;
    stream.write_all(body).await?;
    Ok(())
}

/// Reads one server frame and returns its decrypted opcode and body.
async fn recv_frame(stream: &mut TcpStream, crypto: &mut HeaderCrypto) -> Result<(u16, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await?;
    let header = crypto.decrypter().decrypt_server_header(header);
    let mut body = vec![0u8; usize::from(header.size.saturating_sub(2))];
    stream.read_exact(&mut body).await?;
    Ok((header.opcode, body))
}

/// A `SMSG_COMPRESSED_UPDATE_OBJECT` frame as the plain `SMSG_UPDATE_OBJECT` it inflates to (the
/// u32 inflated size, then the zlib stream); any other frame as it is.
fn inflate_update_object(opcode: u16, body: Vec<u8>) -> Result<(u16, Vec<u8>)> {
    use std::io::Read as _;
    if wire::ServerOpcode::new(opcode) != SMSG_COMPRESSED_UPDATE_OBJECT_OP {
        return Ok((opcode, body));
    }
    let size = body
        .get(..4)
        .and_then(|head| <[u8; 4]>::try_from(head).ok())
        .map(u32::from_le_bytes)
        .context("a compressed update opens with its inflated size")?;
    let mut inflated = Vec::new();
    flate2::read::ZlibDecoder::new(body.get(4..).unwrap_or_default())
        .read_to_end(&mut inflated)
        .context("a compressed update carries a zlib stream")?;
    anyhow::ensure!(
        usize::try_from(size).ok() == Some(inflated.len()),
        "the inflated size word ({size}) disagrees with the stream ({})",
        inflated.len()
    );
    Ok((SMSG_UPDATE_OBJECT_OP.get(), inflated))
}

/// Receives raw frames (decrypted header + body bytes) until `pred` matches, bypassing the packet
/// model — for the tests that walk a body byte by byte. A compressed update is handed to `pred`
/// inflated, as the plain `SMSG_UPDATE_OBJECT` it carries.
async fn recv_raw_until(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    mut pred: impl FnMut(u16, &[u8]) -> bool,
) -> Result<Vec<u8>> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let (opcode, body) = tokio::time::timeout_at(deadline, recv_frame(stream, crypto))
            .await
            .context("timed out waiting for a raw frame")??;
        let (opcode, body) = inflate_update_object(opcode, body)?;
        if pred(opcode, &body) {
            return Ok(body);
        }
    }
}

/// Sends a movement opcode as a raw encrypted client frame in the REFERENCE layout — what a real
/// 1.12 client puts on the wire, and what `wire::read_movement_info` parses.
async fn send_raw_movement(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    opcode: u32,
    info: &wire::MovementInfo,
) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut body = Vec::new();
    info.write(&mut body);
    let size = u16::try_from(body.len() + 4).context("movement body fits a frame")?;
    let header = crypto.encrypter().encrypt_client_header(size, opcode);
    stream.write_all(&header).await?;
    stream.write_all(&body).await?;
    Ok(())
}

/// Reads server packets until `pred` matches, returning it; times out so a missing packet fails the
/// test instead of hanging.
async fn recv_until(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    pred: impl FnMut(&ServerPacket) -> bool,
) -> Result<ServerPacket> {
    recv_until_within(stream, crypto, Duration::from_secs(15), pred).await
}

/// [`recv_until`] with an explicit overall deadline.
///
/// The default 15 s is shorter than some faithful server behaviour — the logout countdown is 20 s
/// — and a test that waits 15 s for a 20 s event reads a correct delay as a missing packet. Note
/// this must be the deadline `recv_until` itself uses: wrapping `recv_until` in a longer
/// `tokio::time::timeout` does nothing, because its internal deadline still expires first.
async fn recv_until_within(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    within: Duration,
    mut pred: impl FnMut(&ServerPacket) -> bool,
) -> Result<ServerPacket> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "no matching server packet within the deadline"
        );
        // The per-message gap matches the overall deadline: with many test servers loading
        // nav tiles in parallel, a cold map task can legitimately stall past 5s once.
        let (opcode, body) = timeout_at(deadline, recv_frame(&mut *stream, &mut *crypto))
            .await
            .ok()
            .ok_or_else(|| anyhow::anyhow!("timed out waiting for an expected server packet"))??;
        // A body this reader cannot make sense of is a finding, not a reason to fail the test it
        // appeared during: the frame was consumed whole, so skip it the way the server's own
        // reader skips an opcode it does not model, and let the test time out if the packet it
        // was actually waiting for never comes.
        let message = match parse_server(opcode, &body) {
            Ok(message) => message,
            Err(err) => {
                tracing::warn!(%err, opcode, "skipping unparsable server packet");
                continue;
            }
        };
        if pred(&message) {
            return Ok(message);
        }
    }
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn quest_loop_completes() -> Result<()> {
    // Arrange
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("QU{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key = [7u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(server::serve(
        listener,
        pool.clone(),
        dbc,
        world,
        std::sync::Arc::new(world_core::config::ServerConfig::default()),
    ));

    // Act + Assert
    let outcome = run_quest_client(port, &username, &char_name, &session_key).await;

    // Cleanup
    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Replays sitting on a Brill tavern chair: use the gameobject, receive the seat teleport, ack
/// it like the client does, and only then expect the chair-height stand state — the 1.12 client
/// resets its stand state when it completes a relocation, so a sit sent earlier is lost.
// The whole client-side conversation in order; splitting it would hide the protocol flow.
#[expect(clippy::too_many_lines)]
async fn run_chair_client(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    /// Wooden Chair spawn 44858 in the Gallows' End Tavern (1 slot, height 1).
    const CHAIR_ENTRY: u32 = 22746;
    const CHAIR_COUNTER: u32 = 44858;
    let chair_pos = Vector3d {
        x: 2253.39,
        y: 234.318,
        z: 33.6378,
    };
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_warrior(&mut stream, &mut crypto, char_name, RACE_UNDEAD).await?;
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let me = enumeration.first().expect("a character to log in as").guid;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(me),
    )
    .await?;

    // Walk from Deathknell into the tavern; the chair's create arrives with the refresh.
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 2,
            position: chair_pos,
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    let chair = shared::ObjectGuid::from_high_entry_counter(
        shared::HighGuid::GameObject,
        CHAIR_ENTRY,
        CHAIR_COUNTER,
    )
    .raw();
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: update }
            if object_guid(update) == Some(chair))
    })
    .await
    .context("the tavern chair should appear after walking to Brill")?;

    // Act: sit down.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_GAMEOBJ_USE,
        &client::gameobject_use(chair),
    )
    .await?;

    // The server first snaps us onto the seat…
    let mut counter = 0;
    recv_until(&mut stream, &mut crypto, |m| {
        if let ServerPacket::Teleport { counter: ack, .. } = m {
            counter = *ack;
            true
        } else {
            false
        }
    })
    .await
    .context("using a chair should teleport onto the seat")?;
    // A real client has movement packets in flight when the teleport order arrives; they are
    // stale and must be dropped, not applied (upstream: IsBeingTeleported).
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 4,
            position: Vector3d {
                x: chair_pos.x - 1.5,
                y: chair_pos.y,
                z: chair_pos.z,
            },
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    // …and the sit must wait for our acknowledgement.
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_TELEPORT_ACK,
        &client::teleport_ack(me, counter, 0),
    )
    .await?;

    // The chair's height (data1 = 1) seats us in a medium chair.
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(
            m,
            ServerPacket::StandStateUpdate { state }
                if *state == UNIT_STAND_STATE_SIT_MEDIUM_CHAIR
        )
    })
    .await
    .context("acknowledging the seat teleport should sit the character on the chair")?;

    // The client keeps sending stationary heartbeats while seated; those carry no moving or
    // turning flags and must not stand us back up (upstream: MOVEFLAG_MASK_MOVING_OR_TURN gate).
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 5,
            position: chair_pos,
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    // Order a marker reply through the same map task: anything the heartbeat broadcast must
    // arrive before it.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_STATUS_QUERY,
        &client::questgiver_status_query(chair),
    )
    .await?;
    let me_guid = me;
    let mut stood_up = false;
    recv_until(&mut stream, &mut crypto, |m| match m {
        ServerPacket::UpdateObject { objects: update } => {
            if let Some(Object::Values { guid, mask: values }) = update.first()
                && *guid == me_guid
                && values.unit_stand_state() == 0
            {
                stood_up = true;
            }
            stood_up
        }
        ServerPacket::QuestGiverStatus { .. } => true,
        _ => false,
    })
    .await
    .context("the marker reply should arrive")?;
    anyhow::ensure!(
        !stood_up,
        "a stationary heartbeat must not stand the seated character up"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn chair_seats_the_player_after_teleport_ack() -> Result<()> {
    // Arrange
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("CH{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key = [11u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(server::serve(
        listener,
        pool.clone(),
        dbc,
        world,
        std::sync::Arc::new(world_core::config::ServerConfig::default()),
    ));

    // Act + Assert
    let outcome = run_chair_client(port, &username, &char_name, &session_key).await;

    // Cleanup
    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Boots a world with the real data root (including `nav/`) and plays the login handshake: the
/// navigation integration must not stall or break the map task. Path/LoS correctness itself is
/// pinned by the nav build validation; this guards the server wiring.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR with generated nav data"]
async fn world_boots_and_serves_with_nav_data() -> Result<()> {
    // Arrange
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("NV{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key = [13u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let (world, dbc) = spawn_test_world_with_nav(&pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(server::serve(
        listener,
        pool.clone(),
        dbc,
        world,
        std::sync::Arc::new(world_core::config::ServerConfig::default()),
    ));

    // Act + Assert: logging in and receiving nearby creature creates exercises the nav-loaded
    // map task (aggro LoS scans, wander legs near the player).
    let outcome = async {
        let (mut stream, mut crypto, _) =
            login_in_world(port, &username, &char_name, &session_key).await?;
        recv_until(
            &mut stream,
            &mut crypto,
            |m| matches!(m, ServerPacket::UpdateObject { objects: u } if is_creature_create(u)),
        )
        .await
        .context("creatures should appear with nav data loaded")?;
        Ok(())
    }
    .await;

    // Cleanup
    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn deathknell_turn_in_quest_completes() -> Result<()> {
    // Arrange
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("QD{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key = [9u8; 40];
    seed_account(&pool, &username, &session_key).await?;
    let (world, dbc) = spawn_test_world(&pool);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(server::serve(
        listener,
        pool.clone(),
        dbc,
        world,
        std::sync::Arc::new(world_core::config::ServerConfig::default()),
    ));

    // Act + Assert
    let outcome = run_deathknell_client(port, &username, &char_name, &session_key).await;

    // Cleanup
    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Replays the first undead quest exactly as a player does it: accept "Rude Awakening" (363) at
/// Undertaker Mordo (1568) by the crypt, walk ~165yd to Shadow Priest Sarvis (1569) at the
/// church, and turn it in. The walk leaves the login visibility bubble, so Sarvis's create only
/// arrives after moving — the part the human-start loop cannot exercise.
// The whole client-side conversation in order; splitting it would hide the protocol flow.
#[expect(clippy::too_many_lines)]
async fn run_deathknell_client(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    const QUEST: u32 = 363;
    const FOLLOW_UP: u32 = 364;
    const MORDO: u32 = 1568;
    const SARVIS: u32 = 1569;
    const DANNAL: u32 = 2119;
    const KIEN: u32 = 2115;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_warrior(&mut stream, &mut crypto, char_name, RACE_UNDEAD).await?;
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let guid = enumeration.first().expect("a character to log in as").guid;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;

    // Mordo stands at the crypt exit, inside the login bubble. The same burst creates the
    // starting inventory; remember the item guids for the vendor leg.
    let mut mordo: Option<(u64, Vector3d)> = None;
    let mut items: Vec<(u64, u32)> = Vec::new();
    recv_until(&mut stream, &mut crypto, |m| {
        if let ServerPacket::UpdateObject { objects: update } = m {
            items.extend(item_creates(update));
            if is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && let Some(position) = object_position(update)
                && shared::ObjectGuid::from_raw(guid).entry() == MORDO
            {
                mordo = Some((guid, position));
            }
        }
        mordo.is_some()
    })
    .await
    .context("the breadcrumb questgiver (Undertaker Mordo) should spawn by the crypt")?;
    let (mordo, mordo_pos) = mordo.context("the starter create carries a guid")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 2,
            position: mordo_pos,
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_ACCEPT_QUEST,
        &client::questgiver_accept_quest(mordo, QUEST),
    )
    .await?;

    // Walk down the slope to the church: Sarvis is outside the login bubble, so his create
    // arrives through the visibility refresh after moving.
    let mut sarvis: Option<(u64, Vector3d)> = None;
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 3,
            position: Vector3d {
                x: 1843.3,
                y: 1639.9,
                z: 96.9,
            },
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    let mut dannal: Option<u64> = None;
    let mut kien: Option<u64> = None;
    // Drain the WHOLE church burst here — do not return the moment Sarvis shows up.
    //
    // A create is sent exactly ONCE, when an entity enters the observer's bubble: `MapState::
    // refresh` (crates/world-core/src/world.rs) latches it into `sim.visible` and every later pass
    // skips it while the player stays in range. Sarvis (0yd from this spot), Joshua Kien (69yd) and
    // Dannal Stern (86yd) all sit inside the same 100yd `BASE_VISIBILITY_DISTANCE`, so all three
    // creates ride this one post-move burst — and `refresh` emits it out of a `HashSet`, whose
    // iteration order is randomised per process. Stopping at Sarvis therefore left the other two
    // creates sitting on the socket for whichever unrelated `recv_until` ran next to swallow and
    // discard, after which no amount of walking could make the server re-send them: the "wait for
    // the trainer" further down timed out in 5 of 5 measured runs. Collecting all three before
    // moving on makes the test independent of the burst order.
    recv_until(&mut stream, &mut crypto, |m| {
        if let ServerPacket::UpdateObject { objects: update } = m
            && is_creature_create(update)
            && let Some(guid) = object_guid(update)
            && let Some(position) = object_position(update)
        {
            match shared::ObjectGuid::from_raw(guid).entry() {
                SARVIS => sarvis = Some((guid, position)),
                DANNAL => dannal = Some(guid),
                KIEN => kien = Some(guid),
                _ => {}
            }
        }
        sarvis.is_some() && dannal.is_some() && kien.is_some()
    })
    .await
    .context(
        "the church NPCs (Shadow Priest Sarvis, Dannal Stern, Joshua Kien) should appear after \
         walking to the church",
    )?;
    let (sarvis, _) = sarvis.context("the finisher create carries a guid")?;

    // His icon must be the yellow turn-in marker, and the menu must list the quest.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_STATUS_QUERY,
        &client::questgiver_status_query(sarvis),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::QuestGiverStatus { npc, status }
            if *npc == sarvis && *status == u32::from(dialog::REWARD2))
    })
    .await
    .context("the finisher should show the turn-in marker")?;
    // Sarvis has the gossip npcflag (3), so the real client opens him with CMSG_GOSSIP_HELLO —
    // the quest entries ride inside the gossip frame.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_GOSSIP_HELLO,
        &client::gossip_hello(sarvis),
    )
    .await?;
    // Sarvis's gossip_menu (4044) carries npc_text 4934 as the window text.
    let sarvis_gossip_text: u32 = 4934;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::GossipMessage { text_id, quests, .. }
            if quests.iter().any(|q| q.quest_id == QUEST)
                && *text_id == sarvis_gossip_text)
    })
    .await
    .context("the gossip window should list the turn-in under the menu's text")?;
    // The client queries the window's title text and renders nothing until it answers.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_NPC_TEXT_QUERY,
        &client::npc_text_query(sarvis_gossip_text, sarvis),
    )
    .await?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::NpcText { text_id, .. } if *text_id == sarvis_gossip_text),
    )
    .await
    .context("the gossip title text query should be answered")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_COMPLETE_QUEST,
        &client::questgiver_complete_quest(sarvis, QUEST),
    )
    .await?;
    recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
        opcode == SMSG_QUESTGIVER_OFFER_REWARD
            && body.get(8..12) == Some(QUEST.to_le_bytes().as_slice())
    })
    .await
    .context("the finisher should offer the reward")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_CHOOSE_REWARD,
        &client::questgiver_choose_reward(sarvis, QUEST, 0),
    )
    .await?;
    recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
        opcode == SMSG_QUESTGIVER_QUEST_COMPLETE
            && body.get(0..4) == Some(QUEST.to_le_bytes().as_slice())
    })
    .await
    .context("turning in should complete the quest")?;

    // The follow-up kill quest's accept dialog must carry reward (id, count, DISPLAY) triplets —
    // the typed crate writes pairs, which shifts every reward after the first (wrong icons,
    // unknown items). Quest 364 offers Flax Gloves (3275) and Battered Cloak (11847).
    //
    // Do NOT re-query the dialog. Turning in 363 auto-opens 364 — its `nextquestinchain` is 364 and
    // `creature_questrelation` has (1569, 364) — so the server has already sent these details,
    // faithful to `HandleQuestgiverChooseRewardOpcode` -> `GetNextQuest` ->
    // `SendQuestGiverQuestDetails`. A real client does not ask again for a dialog the server just
    // opened, and asking queued a SECOND identical frame that `recv_raw_until` left behind for a
    // later typed `recv_until` to choke on:
    //
    // gtker's CString reader caps at 256 bytes (`util/functions/base.rs`
    // `CSTRING_LARGEST_ALLOWED`) and stops WITHOUT consuming the terminator, so any longer string
    // desyncs the reader by `len - 256`. Quest 364's `details` is 401 bytes, which walks the reader
    // 145 bytes into `objectives` ("Shadow Priest Sarvis...") and makes it read "Shad" =
    // 1684105299 as a `Bool32`. The server's bytes are correct; only this client mis-reads them.
    let details = recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
        opcode == SMSG_QUESTGIVER_QUEST_DETAILS
            && body.get(8..12) == Some(FOLLOW_UP.to_le_bytes().as_slice())
    })
    .await
    .context("the follow-up quest details should arrive")?;
    // Skip guid + quest id + the three texts, then auto-finish; rewards follow.
    let mut at = 12;
    for _ in 0..3 {
        let nul = details
            .get(at..)
            .and_then(|rest| rest.iter().position(|&b| b == 0))
            .context("text terminator")?;
        at += nul + 1;
    }
    at += 4; // activate accept
    let word = |offset: usize| -> Result<u32> {
        Ok(u32::from_le_bytes(
            details
                .get(offset..offset + 4)
                .context("details body too short")?
                .try_into()?,
        ))
    };
    let choices = word(at)?;
    anyhow::ensure!(choices == 2, "two choice rewards, got {choices}");
    let first_item = word(at + 4)?;
    let first_display = word(at + 12)?;
    let second_item = word(at + 16)?;
    anyhow::ensure!(
        first_item == 3275,
        "first choice is Flax Gloves, got {first_item}"
    );
    anyhow::ensure!(
        first_display != 0,
        "the first reward carries its display id"
    );
    anyhow::ensure!(
        second_item == 11847,
        "second choice is Battered Cloak, got {second_item}"
    );

    // The warrior trainer (Dannal Stern, 2119) stands behind the church; walk up to him so the
    // gossip is inside interaction range, then open it and click the training row. His create is
    // NOT waited for here — it already arrived with the church burst above, and the server does
    // not re-send a create for an entity that never left the bubble, so a wait here would hang.
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 5,
            position: Vector3d {
                x: 1862.5,
                y: 1556.3,
                z: 94.9,
            },
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    let dannal = dannal.context("the trainer create carries a guid")?;
    // gossip_menu_option 4653/0 is the class-gated training row; the menu text for warriors is
    // npc_text 1219 (condition 13), not the non-warrior variant.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_GOSSIP_HELLO,
        &client::gossip_hello(dannal),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::GossipMessage { npc, text_id, options, .. }
            if *npc == dannal
                && *text_id == 1219
                && matches!(options.as_slice(),
                    [row] if row.message == "I require warrior training."))
    })
    .await
    .context("the trainer's gossip should carry the warrior training row")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_GOSSIP_SELECT_OPTION,
        &client::gossip_select_option(dannal, 0, None),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::TrainerList { trainer, services, .. }
            if *trainer == dannal
                && services.iter().any(|s| s.spell == 6674
                    && s.state == trainer_spell_state::GREEN
                    && s.cost == 10)
                && services.iter().any(|s| s.state == trainer_spell_state::RED))
    })
    .await
    .context("clicking the training row should list Battle Shout green at 10 copper")?;

    // The drink vendor (Joshua Kien) stands a few steps away: sell the starting shortsword,
    // buy it back, sell it again with some spare gear, and pay Dannal for Battle Shout.
    let kien = kien.context("the drink vendor should have appeared by the church")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_LIST_INVENTORY,
        &client::list_inventory(kien),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::VendorList { vendor, items }
            if *vendor == kien && !items.is_empty())
    })
    .await
    .context("the vendor should list his goods")?;
    let item_guid = |entry: u32| -> Result<u64> {
        items
            .iter()
            .find(|(_, e)| *e == entry)
            .map(|(guid, _)| *guid)
            .with_context(|| format!("starting inventory should hold item {entry}"))
    };
    let sword = item_guid(25)?; // Worn Shortsword, sells for 7 copper.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_SELL_ITEM,
        &client::sell_item(kien, sword, 0),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: update }
            if coinage_update(update) == Some(7))
    })
    .await
    .context("selling the shortsword should pay 7 copper")?;
    // Buy it back: the coin returns to the vendor and the sword to the bags.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_BUYBACK_ITEM,
        &client::buyback_item(kien, 69),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: update }
            if coinage_update(update) == Some(0))
    })
    .await
    .context("buying the sword back should cost the same 7 copper")?;
    // Sell sword and spare clothes to afford the 10-copper training.
    for entry in [25_u32, 139, 140, 4604] {
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_SELL_ITEM,
            &client::sell_item(kien, item_guid(entry)?, 0),
        )
        .await?;
    }
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: update }
            if coinage_update(update).is_some_and(|money| money >= 10))
    })
    .await
    .context("selling the spare gear should fund the training")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_TRAINER_BUY_SPELL,
        &client::trainer_buy_spell(dannal, 6674),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::TrainerBuySucceeded { trainer, spell_id }
            if *trainer == dannal && *spell_id == 6674)
    })
    .await
    .context("the trainer should accept the payment")?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::LearnedSpell { spell_id } if *spell_id == 6673),
    )
    .await
    .context("Battle Shout itself should land in the spellbook")?;
    Ok(())
}

/// Runs the full quest loop for "A Threat Within" (783): no objectives, accepted at Deputy
/// Willem (823) and turned in at Marshal `McBride` (197), both near the human start. The turn-in
/// packets carry 250+ character texts, which gtker's typed reader cannot parse (256-byte C-string
/// cap) — those steps assert on raw frames instead.
// The whole client-side quest conversation in order; splitting it would hide the protocol flow.
#[expect(clippy::too_many_lines)]
async fn run_quest_client(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    const QUEST: u32 = 783;
    const WILLEM: u32 = 823;
    const MCBRIDE: u32 = 197;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_human_warrior(&mut stream, &mut crypto, char_name).await?;
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let guid = enumeration.first().expect("a character to log in as").guid;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;

    // Both NPC creates arrive in the login burst; one scan captures them both (a second
    // recv_until would discard whichever came first).
    let mut willem: Option<(u64, Vector3d)> = None;
    let mut mcbride: Option<(u64, Vector3d)> = None;
    recv_until(&mut stream, &mut crypto, |m| {
        if let ServerPacket::UpdateObject { objects: update } = m
            && is_creature_create(update)
            && let Some(guid) = object_guid(update)
            && let Some(position) = object_position(update)
        {
            match shared::ObjectGuid::from_raw(guid).entry() {
                WILLEM => willem = Some((guid, position)),
                MCBRIDE => mcbride = Some((guid, position)),
                _ => {}
            }
        }
        willem.is_some() && mcbride.is_some()
    })
    .await
    .context("both questgivers should spawn near the start")?;
    let (willem, willem_pos) = willem.context("the starter create carries a guid")?;
    let (mcbride, mcbride_pos) = mcbride.context("the finisher create carries a guid")?;

    // Step up to the questgiver, check his icon, and accept the quest.
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 2,
            position: willem_pos,
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_STATUS_QUERY,
        &client::questgiver_status_query(willem),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::QuestGiverStatus { npc, status }
            if *npc == willem && *status == u32::from(dialog::AVAILABLE))
    })
    .await
    .context("the starter should advertise an available quest")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_HELLO,
        &client::questgiver_hello(willem),
    )
    .await?;
    // Willem offers exactly one quest to a fresh character, so the server auto-opens the
    // accept dialog (upstream: SendPreparedQuest's single-element case). The packet is
    // hand-serialized; read it raw and check the quest id (offset 8, after the giver guid).
    recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
        opcode == world_core::quests::SMSG_QUESTGIVER_QUEST_DETAILS
            && body.get(8..12) == Some(QUEST.to_le_bytes().as_slice())
    })
    .await
    .context("the lone quest should auto-open its accept dialog")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_ACCEPT_QUEST,
        &client::questgiver_accept_quest(willem, QUEST),
    )
    .await?;

    // Walk to the finisher and turn it in.
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 3,
            position: mcbride_pos,
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_COMPLETE_QUEST,
        &client::questgiver_complete_quest(mcbride, QUEST),
    )
    .await?;
    // The offer carries the long turn-in text: assert on the raw frame (npc guid u64 + quest u32).
    recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
        opcode == SMSG_QUESTGIVER_OFFER_REWARD
            && body.get(8..12) == Some(QUEST.to_le_bytes().as_slice())
    })
    .await
    .context("the finisher should offer the reward")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_QUESTGIVER_CHOOSE_REWARD,
        &client::questgiver_choose_reward(mcbride, QUEST, 0),
    )
    .await?;
    // Quest id u32, unknown u32, then the experience reward u32.
    recv_raw_until(&mut stream, &mut crypto, |opcode, body| {
        opcode == SMSG_QUESTGIVER_QUEST_COMPLETE
            && body.get(0..4) == Some(QUEST.to_le_bytes().as_slice())
            && body.get(8..12).is_some_and(|xp| xp != [0u8; 4])
    })
    .await
    .context("turning in should complete the quest with experience")?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn player_sees_nearby_creatures() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("WCR{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 4 + 7).unwrap_or(0));
    seed_account(&pool, &username, &session_key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_creature_client(port, &username, &char_name, &session_key).await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Logs in (the human start in Northshire is dense with creatures) and asserts the player receives at
/// least one creature (Unit) create-object.
async fn run_creature_client(
    port: u16,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
) -> Result<()> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_human_warrior(&mut stream, &mut crypto, char_name).await?;
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let guid = enumeration.first().expect("a character to log in as").guid;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;

    // Pin the target to a creature that can actually be attacked, rather than taking whichever
    // create happens to arrive first. The login burst is emitted in `HashSet` iteration order, so
    // "first creature" is randomised per process: some runs picked Brother Neals (entry 952,
    // faction 12, `unitflags 4864` = IMMUNE_TO_PLAYER), whose swing `can_player_attack` correctly
    // refuses with SMSG_ATTACKSTOP — and the test then timed out waiting for a swing that was
    // never going to land. That made this test pass ~8 runs in 14 and read as "melee is broken".
    //
    // Young Wolf is faction 32, `unitflags 0`, level 1, and has 29 spawns around Northshire.
    let young_wolf: u32 = 299;
    let creature_create = recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u }
        if is_creature_create(u)
            && object_guid(u).is_some_and(|g| {
                shared::ObjectGuid::from_raw(g).entry() == young_wolf
            }))
    })
    .await
    .context("the player should see an attackable creature (Young Wolf) nearby")?;

    // The starter questgiver must spawn too (Marshal McBride, entry 197, ~40yd from the start):
    // friendly NPCs go through the same create path as mobs.
    let mcbride: u32 = 197;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u }
        if is_creature_create(u)
            && object_guid(u).is_some_and(|g| {
                shared::ObjectGuid::from_raw(g).entry() == mcbride
            }))
    })
    .await
    .context("the starter questgiver (Marshal McBride) should spawn near the start")?;

    // Northshire has patrolling creatures near the start, so a patrol movement packet arrives too.
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::MonsterMove { .. })
    })
    .await
    .context("the player should see a creature patrolling")?;

    // Attacking that creature round-trips: walk into melee range first (the server only lands swings
    // within reach), then the server confirms with SMSG_ATTACKSTART and a swing
    // (SMSG_ATTACKERSTATEUPDATE) lands within the 2s base attack time.
    let ServerPacket::UpdateObject { objects: update } = &creature_create else {
        unreachable!("recv_until matched SMSG_UPDATE_OBJECT");
    };
    let target = object_guid(update).context("creature create carries a guid")?;
    let creature_pos = object_position(update).context("creature create carries a position")?;
    send(
        &mut stream,
        &mut crypto,
        opcode::MSG_MOVE_HEARTBEAT,
        &client::movement(&MovementInfo {
            flags: 0,
            timestamp: 2,
            position: creature_pos,
            orientation: 0.0,
            fall_time: 0,
            ..MovementInfo::default()
        }),
    )
    .await?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_ATTACKSWING,
        &client::attack_swing(target),
    )
    .await?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::AttackStart { victim, .. } if *victim == target),
    )
    .await
    .context("the server confirms the attack with SMSG_ATTACKSTART")?;
    recv_until(
        &mut stream,
        &mut crypto,
        |m| matches!(m, ServerPacket::AttackerState(swing) if swing.victim == target),
    )
    .await
    .context("a melee swing lands on the target")?;
    Ok(())
}

/// `creature_template.staticflags1` for the auto-shot target dummy:
/// `UNKILLABLE 0x8 | SESSILE 0x100 | NO_MELEE_FLEE 0x100000` = `0x0010_0108`. `SESSILE` roots it
/// (no chase into Auto Shot's dead zone), `NO_MELEE_FLEE` stops it swinging back at the level-1
/// hunter, `UNKILLABLE` stops three shots from killing it — the three ways ambient creature AI
/// used to end the loop before the test could observe it.
/// upstream: classic/src/game/Entities/CreatureDefines.h `CreatureStaticFlags`
const AUTO_SHOT_DUMMY_STATIC_FLAGS: i64 = 0x0010_0108;

/// How far along `+x` from the dwarf hunter's start the dummy is seeded. Auto Shot's `SpellRange`
/// row (index 114) is `min 8 / max 35`, widened by the two units' combat reach, so 20 yards sits in
/// the middle of the band with room on both sides — and the hunter never has to move to reach it.
/// upstream: `SpellRange.dbc` row 114 (`Spell::CheckRange`)
const AUTO_SHOT_STANDOFF: f64 = 20.0;

/// Seeds the auto-shot target dummy: a clone of the level-1 Boar template (2809 — a real model,
/// so the create block and combat reach are ordinary) re-faction-ed to 14 (Monster, hostile to all
/// players, so `CanAttack` holds) and given [`AUTO_SHOT_DUMMY_STATIC_FLAGS`], plus one spawn a few
/// yards from the dwarf hunter's `playercreateinfo` start so the login burst carries its create.
///
/// The rows go in before the world boots, because a map task loads its creature spawns once when
/// it starts.
async fn seed_auto_shot_dummy(pool: &PgPool, entry: i32, spawn_guid: i64) -> Result<()> {
    sqlx::query(
        "INSERT INTO vanilla.creature_template \
         SELECT (jsonb_populate_record(NULL::vanilla.creature_template, \
                 to_jsonb(t) || jsonb_build_object( \
                   'entry', $1::int, 'name', 'Parity Auto Shot Dummy', 'faction', 14, \
                   'staticflags1', $2::bigint, 'minlevel', 1, 'maxlevel', 1, \
                   'minlevelhealth', 100000, 'maxlevelhealth', 100000, \
                   'minmeleedmg', 0, 'maxmeleedmg', 0, 'spelllist', 0, \
                   'ainame', '', 'scriptname', '', 'lootid', 0, 'pickpocketlootid', 0, \
                   'skinninglootid', 0, 'minlootgold', 0, 'maxlootgold', 0, \
                   'npcflags', 0, 'movementtype', 0))).* \
         FROM vanilla.creature_template t WHERE t.entry = 2809",
    )
    .bind(entry)
    .bind(AUTO_SHOT_DUMMY_STATIC_FLAGS)
    .execute(pool)
    .await
    .context("seeding the auto-shot dummy template")?;
    // [`AUTO_SHOT_STANDOFF`] yards along `+x` from the dwarf hunter start; `spawndist 0` +
    // `movementtype 0` keep it put even before SESSILE applies.
    sqlx::query(
        "INSERT INTO vanilla.creature \
           (guid, id, map, position_x, position_y, position_z, orientation, spawndist, movementtype) \
         SELECT $1, $2, p.map, p.position_x + $3, p.position_y, p.position_z, p.orientation, 0, 0 \
         FROM vanilla.playercreateinfo p WHERE p.race = 3 AND p.class = 3",
    )
    .bind(spawn_guid)
    .bind(entry)
    .bind(AUTO_SHOT_STANDOFF)
    .execute(pool)
    .await
    .context("seeding the auto-shot dummy spawn")?;
    Ok(())
}

/// Removes the seeded dummy (spawn first, then the template it references).
async fn cleanup_auto_shot_dummy(pool: &PgPool, entry: i32, spawn_guid: i64) -> Result<()> {
    sqlx::query("DELETE FROM vanilla.creature WHERE guid = $1")
        .bind(spawn_guid)
        .execute(pool)
        .await?;
    sqlx::query("DELETE FROM vanilla.creature_template WHERE entry = $1")
        .bind(entry)
        .execute(pool)
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn hunter_auto_shot_repeats_then_cancels() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("WHUN{}", suffix % 1_000_000);
    let char_name = letters_name(suffix);
    let session_key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 3).unwrap_or(0));
    seed_account(&pool, &username, &session_key).await?;

    // Both ids stay below 2^24: a creature GUID packs its entry into bits 24..48 and its counter
    // into bits 0..24. Content tops out at entry 18,199 / spawn guid 5,331,301, so the 9,000,000
    // band is free. upstream: classic/src/game/Entities/ObjectGuid.h
    let unique = i64::try_from(suffix % 1_000_000)?;
    let dummy_entry = i32::try_from(9_000_000 + unique)?;
    let dummy_guid = 9_000_000 + unique;
    seed_auto_shot_dummy(&pool, dummy_entry, dummy_guid).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_auto_shot_client(
        port,
        &pool,
        &username,
        &char_name,
        &session_key,
        dummy_entry,
    )
    .await;

    server.abort();
    cleanup_auto_shot_dummy(&pool, dummy_entry, dummy_guid).await?;
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Drives a dwarf hunter through the ranged auto-attack loop end to end: it equips a bow and a
/// stack of arrows (seeded directly — a fresh hunter has no starting gear in this dataset), enters
/// the world, selects the seeded target dummy, selects the ammo, and casts Auto Shot. The server
/// arms the auto-repeat slot and fires `SMSG_SPELL_GO` for the shot after the wind-up, then
/// re-fires on the ranged swing timer (the defining auto-repeat behaviour).
/// `CMSG_CANCEL_AUTO_REPEAT_SPELL` stops it and the server confirms with `SMSG_CANCEL_AUTO_REPEAT`.
///
/// The hunter never moves and never picks its own target. The previous shape did both — it stood
/// 12 yards from whatever creature the login burst created first — and 12 yards is INSIDE Auto
/// Shot's dead zone once combat reach is counted (`min 8` + the two units' reach, measured at
/// between 4 and 5 yards here), so whether the very first shot cleared `Spell::CheckRange` came
/// down to which creature the burst happened to pick and how big its model was.
#[expect(clippy::too_many_lines)]
async fn run_auto_shot_client(
    port: u16,
    pool: &PgPool,
    username: &str,
    char_name: &str,
    session_key: &[u8; 40],
    dummy_entry: i32,
) -> Result<()> {
    /// Hunter Auto Shot. upstream: spell 75.
    const AUTO_SHOT: u32 = 75;
    /// Worn Shortbow (class 2 / subclass 2 / bow) and Rough Arrow (class 6 / subclass 2).
    const WORN_SHORTBOW: i32 = 2504;
    const ROUGH_ARROW: i32 = 2512;
    /// Built-in bag, the ranged equip slot, and the first backpack slot.
    const EQUIPPED_BAG: i16 = 255;
    const RANGED_SLOT: i16 = 17;
    const FIRST_BACKPACK_SLOT: i16 = 23;
    /// `INVTYPE_AMMO` — what the projectile block reports once the ammo prototype resolves.
    /// upstream: classic/src/game/Entities/ItemPrototype.h:133
    const INVTYPE_AMMO: u32 = 24;

    let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let mut crypto = handshake(&mut stream, username, session_key).await?;
    create_character(
        &mut stream,
        &mut crypto,
        char_name,
        RACE_DWARF,
        CLASS_HUNTER,
    )
    .await?;

    // Read the new character's guid (for login) and its numeric id (for inventory seeding).
    let enumeration = char_enum(&mut stream, &mut crypto)
        .await
        .context("reading char enum")?;
    let guid = enumeration.first().expect("a character to log in as").guid;
    let owner: i32 =
        sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE lower(name) = lower($1)")
            .bind(char_name)
            .fetch_one(pool)
            .await
            .context("looking up the new character's guid")?;

    // Clear the auto-granted starting outfit (a dwarf hunter already gets a ranged weapon in
    // slot 17, which would collide) so the loadout below is the character's entire inventory.
    sqlx::query("DELETE FROM vanilla.character_inventory WHERE owner_guid = $1")
        .bind(owner)
        .execute(pool)
        .await
        .context("clearing the starting outfit placement")?;
    sqlx::query("DELETE FROM vanilla.item_instance WHERE owner_guid = $1")
        .bind(owner)
        .execute(pool)
        .await
        .context("clearing the starting outfit items")?;

    // Seed the ranged loadout directly: a bow in the ranged slot, a stack of arrows in the
    // backpack. Runtime queries (not the `query!` macro) keep the offline `.sqlx` cache untouched.
    let equip = |entry: i32, count: i32, slot: i16| {
        let pool = pool.clone();
        async move {
            // GUIDs are server-assigned now: mint one and write it explicitly.
            let item_guid = i32::try_from(db::item_ids::allocate())?;
            sqlx::query(
                "INSERT INTO vanilla.item_instance (item_guid, owner_guid, entry, stack_count) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(item_guid)
            .bind(owner)
            .bind(entry)
            .bind(count)
            .execute(&pool)
            .await?;
            sqlx::query(
                "INSERT INTO vanilla.character_inventory (owner_guid, bag, slot, item_guid) \
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(owner)
            .bind(EQUIPPED_BAG)
            .bind(slot)
            .bind(item_guid)
            .execute(&pool)
            .await?;
            anyhow::Ok(())
        }
    };
    equip(WORN_SHORTBOW, 1, RANGED_SLOT)
        .await
        .context("equipping the bow")?;
    equip(ROUGH_ARROW, 200, FIRST_BACKPACK_SLOT)
        .await
        .context("stocking arrows")?;

    // Enter the world with the loadout, then find a creature to shoot.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_PLAYER_LOGIN,
        &client::player_login(guid),
    )
    .await?;
    // The SEEDED dummy, never "whatever creature the burst created first": an ambient mob aggroes,
    // closes into the ranged dead zone, swings back and can kill a level-1 hunter — and some of
    // them are not attackable at all — so the loop was racing creature AI rather than measuring it.
    let dummy = u32::try_from(dummy_entry)?;
    let creature_create = recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::UpdateObject { objects: u } if creature_create_of(u, dummy).is_some())
    })
    .await
    .context("the hunter should see the seeded target dummy")?;
    let ServerPacket::UpdateObject { objects: update } = &creature_create else {
        unreachable!("recv_until matched SMSG_UPDATE_OBJECT");
    };
    let (target, _dummy_pos) =
        creature_create_of(update, dummy).context("the dummy's create carries guid + position")?;

    // No heartbeat: the hunter shoots from exactly where it logs in. The dummy is seeded
    // `AUTO_SHOT_STANDOFF` yards along `+x` from the same `playercreateinfo` row, which is inside
    // Auto Shot's 8..35 yard band (`SpellRange` index 114) and in front of the dwarf's start facing
    // (6.17716 rad ≈ 6° off `+x`), so the `spell_facing` gate — `entry 75, facingcasterflag 1` —
    // is satisfied without the client ever having to turn. Driving the shooter into position with a
    // heartbeat made the whole assertion depend on that one relocation packet landing.

    // Select the target the way a real client does. `Unit::_UpdateAutoRepeatSpell` re-reads
    // `GetTargetGuid()` — the client's selection — on every re-fire and interrupts the loop when it
    // names nothing, so a shooter that never sent `CMSG_SET_SELECTION` has its auto-repeat
    // cancelled before the first shot. upstream: classic/src/game/Entities/Unit.cpp
    // `Unit::_UpdateAutoRepeatSpell` (the `currTargetGuid` block).
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_SET_SELECTION,
        &client::set_selection(target),
    )
    .await?;

    // Select the arrows, then start Auto Shot on the creature.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_SET_AMMO,
        &client::set_ammo(u32::try_from(ROUGH_ARROW).unwrap_or(0)),
    )
    .await?;
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_CAST_SPELL,
        &client::cast_spell(AUTO_SHOT, Some(target)),
    )
    .await?;

    // The auto-repeat loop fires the first shot after the wind-up, then re-fires twice on the
    // ranged swing timer — the behaviour that makes it auto-repeat.
    //
    // These wait longer than the 15 s default because they are the one place in the suite that
    // depends on THREE consecutive server-driven ticks rather than a reply to something the client
    // sent. The auto-repeat cadence rides the 500 ms map tick, so when this test runs after another
    // world boot the whole chain stretches: it takes ~9 s alone and has timed out at 15 s when it
    // follows `campaign_smoke` in the serial group. That is the harness being impatient, not the
    // shot loop breaking — verified by running it alone three times at 8.8 s each.
    for label in [
        "Auto Shot fires its first shot (SMSG_SPELL_GO)",
        "Auto Shot re-fires on the swing timer",
        "Auto Shot re-fires again on the swing timer",
    ] {
        // A stalled shot loop is silent by nature — the deadline expires and "no matching server
        // packet" names nothing. Keep the opcodes that DID arrive so the failure says which
        // interrupt (a cancel, the target dying, the shooter dying) ate the loop.
        let mut trail: Vec<String> = Vec::new();
        let outcome = recv_until_within(&mut stream, &mut crypto, Duration::from_secs(40), |m| {
            trail.push(m.name());
            matches!(m, ServerPacket::SpellGo(go) if go.spell_id == AUTO_SHOT)
        })
        .await;
        let shot = outcome
            .with_context(|| format!("{label}; opcodes seen while waiting: {}", trail.join(" ")))?;

        // Every shot must carry the projectile the client draws. `CAST_FLAG_AMMO`'s trailing
        // `(display id, inventory type)` pair is what puts an arrow in the air — a zero display
        // id is a silent, invisible shot, which is what a bow fired for as long as
        // `Spell::WriteAmmoToPacket`'s `PLAYER_AMMO_ID` arm went unported. The pair must name the
        // ROUGH ARROW loaded above, not the bow: upstream overwrites the inventory type with the
        // ammo prototype's `INVTYPE_AMMO` (24).
        //
        // upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteAmmoToPacket` (:3986)
        let ServerPacket::SpellGo(go) = &shot else {
            anyhow::bail!("{label}: matched a non-SPELL_GO message");
        };
        let ammo = go
            .ammo
            .with_context(|| format!("{label}: the shot carries no CAST_FLAG_AMMO block"))?;
        anyhow::ensure!(
            ammo.display_id != 0,
            "{label}: the projectile has display id 0 — the client draws no arrow at all"
        );
        anyhow::ensure!(
            ammo.inventory_type == INVTYPE_AMMO,
            "{label}: the projectile block should describe the loaded ammo (INVTYPE_AMMO = \
             {INVTYPE_AMMO}), got inventory type {}",
            ammo.inventory_type
        );
    }

    // Cancelling stops the loop and the server acknowledges it.
    send(
        &mut stream,
        &mut crypto,
        opcode::CMSG_CANCEL_AUTO_REPEAT_SPELL,
        &client::cancel_auto_repeat_spell(),
    )
    .await?;
    recv_until(&mut stream, &mut crypto, |m| {
        matches!(m, ServerPacket::CancelAutoRepeat)
    })
    .await
    .context("the server confirms the auto-repeat cancel")?;
    Ok(())
}

/// Every item (or container) object created in an update, as `(guid, entry)` pairs — the login
/// burst carries the whole starting inventory this way.
///
/// `OBJECT_FIELD_ENTRY` lives at descriptor index 3 for every object type, so one accessor reads
/// it off an item and a container alike; the dependency needed a per-type mask enum here.
fn item_creates(objects: &[Object]) -> Vec<(u64, u32)> {
    objects
        .iter()
        .filter_map(|object| match object {
            Object::Create {
                guid,
                mask,
                object_type: ObjectType::Item | ObjectType::Container,
                ..
            } => Some((*guid, mask.object_entry()?)),
            _ => None,
        })
        .collect()
}

/// The player's coinage if this update rewrites it.
fn coinage_update(objects: &[Object]) -> Option<u32> {
    objects.iter().find_map(|object| match object {
        Object::Values { mask, .. } => mask.player_money(),
        _ => None,
    })
}

/// The guid and spawn position of the creature with `entry` created in this update, if it carries
/// one. Unlike [`is_creature_create`] this scans EVERY block, not just the first: a login burst
/// packs many creates into one `SMSG_UPDATE_OBJECT`, and the one the test seeded is rarely first.
fn creature_create_of(objects: &[Object], entry: u32) -> Option<(u64, Vector3d)> {
    objects.iter().find_map(|object| {
        let Object::Create {
            guid,
            mask,
            movement,
            object_type: ObjectType::Unit,
        } = object
        else {
            return None;
        };
        if mask.object_entry()? != entry {
            return None;
        }
        // One `position` for both block shapes: LIVING and HAS_POSITION differ in what ELSE they
        // carry, not in whether they carry a pose.
        let (position, _orientation) = movement.position?;
        Some((*guid, position))
    })
}

fn is_creature_create(objects: &[Object]) -> bool {
    matches!(
        objects.first(),
        Some(Object::Create {
            object_type: ObjectType::Unit,
            ..
        })
    )
}

/// The guid of the (first) object created in an `SMSG_UPDATE_OBJECT`, if it is a create.
fn object_guid(objects: &[Object]) -> Option<u64> {
    match objects.first()? {
        Object::Create { guid, .. } => Some(*guid),
        _ => None,
    }
}

/// The spawn position of the (first) object created in an `SMSG_UPDATE_OBJECT`, from its
/// movement block.
fn object_position(objects: &[Object]) -> Option<Vector3d> {
    match objects.first()? {
        Object::Create { movement, .. } => Some(movement.position?.0),
        _ => None,
    }
}

/// A movement packet at a position near the human start (so the mover stays in visibility range).
fn sample_movement() -> MovementInfo {
    MovementInfo {
        flags: 0,
        timestamp: 1,
        position: Vector3d {
            x: -8948.0,
            y: -131.0,
            z: 83.5,
        },
        orientation: 0.1,
        fall_time: 0,
        ..MovementInfo::default()
    }
}

/// A strict byte-walker over reference-layout packets: every read is bounds-checked and
/// the caller asserts the cursor lands exactly on the body's end. Used by the join
/// packet audit to catch malformed movement packets before a real client does.
struct Walk<'frame> {
    body: &'frame [u8],
    at: usize,
}

impl Walk<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let slice = self
            .body
            .get(self.at..self.at + n)
            .with_context(|| format!("read past end at offset {} (+{n})", self.at))?;
        self.at += n;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8> {
        let bytes = self.take(1)?;
        bytes.first().copied().context("one byte")
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes: [u8; 4] = self.take(4)?.try_into().context("four bytes")?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn packed_guid(&mut self) -> Result<u64> {
        let mask = self.u8()?;
        let mut guid = 0_u64;
        for bit in 0..8 {
            if mask & (1 << bit) != 0 {
                guid |= u64::from(self.u8()?) << (bit * 8);
            }
        }
        Ok(guid)
    }
}

/// Walks one `SMSG_UPDATE_OBJECT` body with the 1.12 client's layout, returning a
/// human-readable note per block and failing on any structural inconsistency.
#[expect(
    clippy::too_many_lines,
    reason = "one straight-line walk of the reference layout"
)]
fn audit_update_object(body: &[u8]) -> Result<Vec<String>> {
    use std::fmt::Write as _;
    /// `UPDATEFLAG_*`. upstream: Object.h (1.12).
    const TRANSPORT: u8 = 0x02;
    const FULLGUID: u8 = 0x04;
    const HIGHGUID: u8 = 0x08;
    const ALL: u8 = 0x10;
    const LIVING: u8 = 0x20;
    const HAS_POSITION: u8 = 0x40;
    /// `MovementFlags`. upstream: Object.h (1.12).
    const MOVE_ONTRANSPORT: u32 = 0x0200_0000;
    const MOVE_SWIMMING: u32 = 0x0020_0000;
    const MOVE_JUMPING: u32 = 0x0000_2000;
    const MOVE_SPLINE_ELEVATION: u32 = 0x0400_0000;
    const MOVE_SPLINE_ENABLED: u32 = 0x0040_0000;
    /// `MoveSplineFlag` facing bits. upstream: MoveSplineFlag.h.
    const SPLINE_FINAL_POINT: u32 = 0x0001_0000;
    const SPLINE_FINAL_TARGET: u32 = 0x0002_0000;
    const SPLINE_FINAL_ANGLE: u32 = 0x0004_0000;

    let mut walk = Walk { body, at: 0 };
    let mut notes = Vec::new();
    let block_count = walk.u32()?;
    let _has_transport = walk.u8()?;
    for block in 0..block_count {
        let update_type = walk.u8()?;
        match update_type {
            // VALUES / MOVEMENT / CREATE_OBJECT / CREATE_OBJECT2
            0..=3 => {
                let guid = walk.packed_guid()?;
                let mut note = format!("block {block}: type {update_type} guid {guid:#x}");
                if update_type >= 2 {
                    let type_id = walk.u8()?;
                    let _ = write!(note, " typeid {type_id}");
                }
                if update_type >= 1 {
                    let flags = walk.u8()?;
                    let _ = write!(note, " flags {flags:#04x}");
                    if flags & LIVING != 0 {
                        let moveflags = walk.u32()?;
                        let snapshot_time = walk.u32()?;
                        let (x, y) = (walk.f32()?, walk.f32()?);
                        let (_z, _o) = (walk.f32()?, walk.f32()?);
                        let _ = write!(note, " move {moveflags:#010x} at ({x:.1},{y:.1})");
                        if moveflags & MOVE_ONTRANSPORT != 0 {
                            walk.packed_guid()?;
                            walk.take(16)?;
                        }
                        if moveflags & MOVE_SWIMMING != 0 {
                            walk.f32()?;
                        }
                        let _fall_time = walk.u32()?;
                        if moveflags & MOVE_JUMPING != 0 {
                            walk.take(16)?;
                        }
                        if moveflags & MOVE_SPLINE_ELEVATION != 0 {
                            walk.f32()?;
                        }
                        walk.take(24)?; // the six speeds
                        if moveflags & MOVE_SPLINE_ENABLED != 0 {
                            let spline_flags = walk.u32()?;
                            if spline_flags & SPLINE_FINAL_POINT != 0 {
                                walk.take(12)?;
                            } else if spline_flags & SPLINE_FINAL_TARGET != 0 {
                                walk.take(8)?;
                            } else if spline_flags & SPLINE_FINAL_ANGLE != 0 {
                                walk.take(4)?;
                            }
                            let time_passed = walk.u32()?;
                            let duration = walk.u32()?;
                            let id = walk.u32()?;
                            let point_count = walk.u32()?;
                            let _ = write!(
                                note,
                                " spline[flags {spline_flags:#x} {time_passed}/{duration}ms id {id} nodes {point_count}]"
                            );
                            anyhow::ensure!(
                                (3..1000).contains(&point_count),
                                "create spline with {point_count} nodes (guid {guid:#x}): \
                                 the linear internal array is at least [start, dest, virtual]"
                            );
                            anyhow::ensure!(
                                duration > 0 && time_passed < duration,
                                "create spline clock {time_passed}/{duration} (guid {guid:#x})"
                            );
                            // A zero snapshot time makes the client read a whole
                            // server-uptime of elapsed spline progress (the third
                            // field crash: t = uptime/duration legs past the end).
                            anyhow::ensure!(
                                snapshot_time != 0,
                                "spline-bearing create with zero timestamp (guid {guid:#x})"
                            );
                            // Consecutive duplicate nodes corrupt the client's spline
                            // (the second field crash); vmangos breaks them with a z
                            // offset, and so must we.
                            let mut previous: Option<[u32; 3]> = None;
                            for _ in 0..point_count {
                                let point = [walk.u32()?, walk.u32()?, walk.u32()?];
                                anyhow::ensure!(
                                    previous != Some(point),
                                    "consecutive duplicate spline nodes (guid {guid:#x})"
                                );
                                previous = Some(point);
                            }
                            walk.take(12)?; // final destination
                        }
                    } else if flags & HAS_POSITION != 0 {
                        walk.take(16)?;
                    }
                    if flags & HIGHGUID != 0 {
                        walk.u32()?;
                    }
                    if flags & ALL != 0 {
                        walk.u32()?;
                    }
                    if flags & FULLGUID != 0 {
                        walk.packed_guid()?;
                    }
                    if flags & TRANSPORT != 0 {
                        walk.u32()?;
                    }
                }
                if update_type == 0 || update_type >= 2 {
                    let mask_blocks = walk.u8()?;
                    let mut set_bits = 0_u32;
                    for _ in 0..mask_blocks {
                        set_bits += walk.u32()?.count_ones();
                    }
                    walk.take(4 * usize::try_from(set_bits)?)?;
                    let _ = write!(note, " values[{set_bits}]");
                }
                notes.push(note);
            }
            // OUT_OF_RANGE_OBJECTS / NEAR_OBJECTS
            4 | 5 => {
                let count = walk.u32()?;
                for _ in 0..count {
                    walk.packed_guid()?;
                }
                notes.push(format!("block {block}: type {update_type} x{count}"));
            }
            other => anyhow::bail!("unknown update type {other} in block {block}"),
        }
    }
    anyhow::ensure!(
        walk.at == body.len(),
        "cursor {} != body len {} after {} blocks",
        walk.at,
        body.len(),
        block_count
    );
    Ok(notes)
}

/// Walks one `SMSG_MONSTER_MOVE` body (1.12 layout).
fn audit_monster_move(body: &[u8]) -> Result<String> {
    /// upstream: `packet_builder.cpp` `MonsterMoveType`.
    const MONSTER_MOVE_STOP: u8 = 1;
    const MONSTER_MOVE_FACING_SPOT: u8 = 2;
    const MONSTER_MOVE_FACING_TARGET: u8 = 3;
    const MONSTER_MOVE_FACING_ANGLE: u8 = 4;
    /// upstream: MoveSplineFlag.h `Mask_CatmullRom` (Flying | Catmullrom-spline bits).
    const SPLINE_FLYING: u32 = 0x0000_0200;

    let mut walk = Walk { body, at: 0 };
    let guid = walk.packed_guid()?;
    let (x, y) = (walk.f32()?, walk.f32()?);
    let _z = walk.f32()?;
    let id = walk.u32()?;
    let move_type = walk.u8()?;
    if move_type == MONSTER_MOVE_STOP {
        anyhow::ensure!(walk.at == body.len(), "stop with trailing bytes");
        return Ok(format!("guid {guid:#x} STOP id {id}"));
    }
    match move_type {
        MONSTER_MOVE_FACING_SPOT => {
            walk.take(12)?;
        }
        MONSTER_MOVE_FACING_TARGET => {
            walk.take(8)?;
        }
        MONSTER_MOVE_FACING_ANGLE => {
            walk.take(4)?;
        }
        _ => {}
    }
    let flags = walk.u32()?;
    let duration = walk.u32()?;
    let count = walk.u32()?;
    anyhow::ensure!(
        count > 0,
        "monster move with zero path points (guid {guid:#x})"
    );
    anyhow::ensure!(
        duration > 0,
        "monster move with zero duration (guid {guid:#x})"
    );
    if flags & SPLINE_FLYING != 0 {
        walk.take(12 * usize::try_from(count)?)?;
    } else {
        walk.take(12)?; // destination, full
        walk.take(4 * usize::try_from(count - 1)?)?; // packed offsets
    }
    anyhow::ensure!(
        walk.at == body.len(),
        "monster move cursor {} != len {} (guid {guid:#x})",
        walk.at,
        body.len()
    );
    Ok(format!(
        "guid {guid:#x} from ({x:.1},{y:.1}) id {id} flags {flags:#x} {duration}ms x{count}"
    ))
}

/// Field-crash audit (2026-06-12): join at Undercity center — the position whose real
/// join crashed the live client twice — and validate the entire movement-family packet
/// stream against the reference layout for ten seconds. Any malformed update block,
/// degenerate spline clock, or zero-point monster move fails loudly with its frame.
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
#[expect(
    clippy::disallowed_macros,
    reason = "a diagnostic audit's whole point is stdout"
)]
async fn undercity_join_packet_audit() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let username = format!("WUCA{}", suffix % 10_000_000);
    let char_name = letters_name(suffix);
    let session_key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));
    seed_account(&pool, &username, &session_key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &username, &session_key).await?;
            create_human_warrior(&mut stream, &mut crypto, &char_name).await?;
        }
        sqlx::query!(
            "UPDATE vanilla.character SET map = 0, zone = 1497, \
             position_x = 1568.6, position_y = 268.0, position_z = -43.1 WHERE name = $1",
            char_name,
        )
        .execute(&pool)
        .await?;

        // Let the patrols get mid-leg first: a fresh boot has every patroller parked,
        // and the point is auditing creates that carry in-flight spline blocks (the
        // field crash happened against a long-running server).
        tokio::time::sleep(Duration::from_secs(6)).await;
        let (mut stream, mut crypto, _guid) =
            relogin_in_world(port, &username, &session_key).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut frames = 0_u32;
        let mut anomalies: Vec<String> = Vec::new();
        loop {
            use tokio::io::AsyncReadExt;
            let frame = async {
                let mut header = [0u8; 4];
                stream.read_exact(&mut header).await?;
                let header = crypto.decrypter().decrypt_server_header(header);
                let mut body = vec![0u8; usize::from(header.size.saturating_sub(2))];
                stream.read_exact(&mut body).await?;
                anyhow::Ok((header.opcode, body))
            };
            let Ok(received) = tokio::time::timeout_at(deadline, frame).await else {
                break; // the ten-second capture window closed
            };
            let (opcode, body) = received?;
            frames += 1;
            let audited = match wire::ServerOpcode::new(opcode) {
                SMSG_UPDATE_OBJECT_OP => audit_update_object(&body).map(|notes| {
                    for note in notes {
                        println!("[0x{opcode:04x}] {note}");
                    }
                }),
                SMSG_MONSTER_MOVE_OP => audit_monster_move(&body).map(|note| {
                    println!("[0x{opcode:04x}] {note}");
                }),
                SMSG_COMPRESSED_UPDATE_OBJECT_OP => inflate_update_object(opcode, body.clone())
                    .and_then(|(_, inflated)| audit_update_object(&inflated))
                    .map(|notes| {
                        for note in notes {
                            println!("[0x{opcode:04x}] {note}");
                        }
                    }),
                _ => Ok(()),
            };
            if let Err(err) = audited {
                let hex: Vec<String> = body.iter().map(|b| format!("{b:02x}")).collect();
                anomalies.push(format!("opcode {opcode:#06x}: {err}\n  {}", hex.join(" ")));
            }
        }
        println!("audited {frames} frames, {} anomalies", anomalies.len());
        anyhow::ensure!(
            anomalies.is_empty(),
            "malformed packets in the join stream:\n{}",
            anomalies.join("\n")
        );
        Ok(())
    }
    .await;

    server.abort();
    cleanup(&pool, &username, &char_name).await?;
    outcome
}

/// Phase B: a server-side bot logs into the live world through
/// [`playerbot_host::HostLoginWorld`] with a **sink session** (no client
/// socket), a real player standing at the same start location sees the bot's
/// object, and a clean despawn logs it back out.
///
/// `#[ignore]`d and DB-gated like the other e2e tests, and additionally gated
/// on the `playerbots` feature (the host crates only exist then). Written
/// against the harness but **not yet executed** — the development sandbox has
/// no Postgres; a maintainer runs it with the database up
/// (`docs/porting/PLAYERBOTS-phase-b.md`).
#[cfg(feature = "playerbots")]
#[tokio::test]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); Phase-B bot-login e2e"]
// One linear setup → login → visibility → logout conversation; the length is
// the sequence, not branching complexity (matches the other e2e tests).
#[expect(clippy::too_many_lines)]
async fn bot_logs_in_and_a_player_sees_it() -> Result<()> {
    use playerbot_host::HostLoginWorld;

    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let bot_user = format!("BOTACC{}", suffix % 10_000_000);
    let bot_char = letters_name(suffix);
    let watcher_user = format!("WATCH{}", suffix % 10_000_000);
    let watcher_char = letters_name(suffix.wrapping_add(1));
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));

    // The bot account is `kind = 'bot'` so `query_candidates` finds it; the
    // watcher is a normal player. Runtime queries (not the `query!` macro): the
    // `kind` column post-dates the offline `.sqlx` cache and these are test-only.
    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, session_key, kind) \
         VALUES ($1, $2, $3, $4, 'bot')",
    )
    .bind(&bot_user)
    .bind(&[0u8; 32][..])
    .bind(&[0u8; 32][..])
    .bind(&key[..])
    .execute(&pool)
    .await
    .context("seeding bot account")?;
    seed_account(&pool, &watcher_user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let bot_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Create the bot's character through the normal char-create path (a
        // throwaway client that never enters the world), then read back its guid.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &bot_user, &key).await?;
            create_human_warrior(&mut stream, &mut crypto, &bot_char).await?;
        }
        let bot_account_id: i32 =
            sqlx::query_scalar("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
                .bind(&bot_user)
                .fetch_one(&pool)
                .await
                .context("reading bot account id")?;
        let bot_guid_low: i32 =
            sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(bot_account_id)
                .fetch_one(&pool)
                .await
                .context("reading bot character guid")?;
        let bot_guid = u32::try_from(bot_guid_low).unwrap_or(0);
        let bot_account = u32::try_from(bot_account_id).unwrap_or(0);

        // Log the bot in through the host seam. `perform_login` bridges to async
        // via `block_on`, so it must run off the Tokio runtime — drive it (and
        // the holder poll) from a blocking thread.
        let host = HostLoginWorld::new(
            bot_world,
            pool.clone(),
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
            tokio::runtime::Handle::current(),
        );
        let login_host = host.clone();
        let logged_in = tokio::task::spawn_blocking(move || {
            use playerbot_world::{HolderState, LoginWorld};
            if !login_host.send_holder(bot_account, bot_guid) {
                return false;
            }
            for _ in 0..100 {
                match login_host.holder_state(bot_guid) {
                    HolderState::Received => break,
                    HolderState::Empty => return false,
                    HolderState::Sent => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            login_host.perform_login(bot_guid)
        })
        .await
        .context("joining the bot-login blocking task")?;
        assert!(logged_in, "the bot logs into the world");

        // A real player enters the world at the same Human start location and
        // should see the bot's player object created in its visibility sweep.
        let (mut stream, mut crypto, _watcher_guid) =
            login_in_world(port, &watcher_user, &watcher_char, &key).await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, .. }
                        if *guid == u64::from(bot_guid))))
        })
        .await
        .context("the watching player should see the bot's object")?;

        // Despawn: log the bot out (off the runtime again) and confirm success.
        let logout_host = host.clone();
        let logged_out = tokio::task::spawn_blocking(move || {
            use playerbot_world::LoginWorld;
            logout_host.perform_logout(bot_guid)
        })
        .await
        .context("joining the bot-logout blocking task")?;
        assert!(logged_out, "the bot logs out cleanly");
        Ok(())
    }
    .await;

    server.abort();
    let _ = cleanup(&pool, &bot_user, &bot_char).await;
    let _ = cleanup(&pool, &watcher_user, &watcher_char).await;
    outcome
}

/// Phase C: a server-side bot, once logged in, ticks its behaviour tree inside its map task and
/// emits its first-tick greeting — a real player standing nearby both sees the bot's object and
/// hears its `/say`. This exercises the full in-map path: `MapTask::enter` registers the bot with
/// the per-map `BotHost`, `run_map`'s ~200ms bot interval ticks it, and `NativeWorld::say` writes
/// back to the live map's chat fan-out.
///
/// `#[ignore]`d and DB-gated like the other e2e tests, additionally gated on `playerbots`. Written
/// against the harness but not yet executed here (no reachable Postgres in the dev sandbox); a
/// maintainer runs it with the database up (`docs/porting/PLAYERBOTS-phase-c.md`).
#[cfg(feature = "playerbots")]
// Multi-threaded: the bot factory does synchronous in-tick DB via `block_in_place`, which panics on
// a current-thread runtime (the default `#[tokio::test]`). Production runs multi-thread (`#[tokio::main]`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); Phase-C in-map bot-tick e2e"]
// One linear setup → login → visibility → chat conversation; length is the sequence.
#[expect(clippy::too_many_lines)]
async fn bot_ticks_in_map_and_greets_nearby() -> Result<()> {
    use playerbot_host::HostLoginWorld;

    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let bot_user = format!("BOTTICK{}", suffix % 10_000_000);
    let bot_char = letters_name(suffix);
    let watcher_user = format!("WTICK{}", suffix % 10_000_000);
    let watcher_char = letters_name(suffix.wrapping_add(1));
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));

    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, session_key, kind) \
         VALUES ($1, $2, $3, $4, 'bot')",
    )
    .bind(&bot_user)
    .bind(&[0u8; 32][..])
    .bind(&[0u8; 32][..])
    .bind(&key[..])
    .execute(&pool)
    .await
    .context("seeding bot account")?;
    seed_account(&pool, &watcher_user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    // The bot host is installed, so the logged-in bot ticks in-map.
    let (world, dbc) = spawn_test_world_with_bots(&pool);
    let bot_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Create the bot's character (throwaway client) and read its guid.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &bot_user, &key).await?;
            create_human_warrior(&mut stream, &mut crypto, &bot_char).await?;
        }
        let bot_account_id: i32 =
            sqlx::query_scalar("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
                .bind(&bot_user)
                .fetch_one(&pool)
                .await
                .context("reading bot account id")?;
        let bot_guid_low: i32 =
            sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(bot_account_id)
                .fetch_one(&pool)
                .await
                .context("reading bot character guid")?;
        let bot_guid = u32::try_from(bot_guid_low).unwrap_or(0);
        let bot_account = u32::try_from(bot_account_id).unwrap_or(0);

        // The watcher enters first, so it is already in range for the bot's first-tick greeting.
        let (mut stream, mut crypto, _watcher_guid) =
            login_in_world(port, &watcher_user, &watcher_char, &key).await?;

        // Log the bot in (off-runtime block_on bridge); it enters the watcher's map.
        let host = HostLoginWorld::new(
            bot_world,
            pool.clone(),
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
            tokio::runtime::Handle::current(),
        );
        let login_host = host.clone();
        let logged_in = tokio::task::spawn_blocking(move || {
            use playerbot_world::{HolderState, LoginWorld};
            if !login_host.send_holder(bot_account, bot_guid) {
                return false;
            }
            for _ in 0..100 {
                match login_host.holder_state(bot_guid) {
                    HolderState::Received => break,
                    HolderState::Empty => return false,
                    HolderState::Sent => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            login_host.perform_login(bot_guid)
        })
        .await
        .context("joining the bot-login blocking task")?;
        assert!(logged_in, "the bot logs into the world");

        let bot_guid_obj = u64::from(bot_guid);
        // The watcher sees the bot appear...
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, .. }
                        if *guid == u64::from(bot_guid))))
        })
        .await
        .context("the watcher should see the bot's object")?;
        // ...and then hears its first-tick greeting (the in-map bot tick fired and wrote to chat).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::MessageChat(chat)
                if chat.chat_type == wire::messages::CHAT_MSG_SAY
                    && chat.sender_guid == bot_guid_obj)
        })
        .await
        .context("the watcher should hear the bot's in-map greeting")?;

        let logout_host = host.clone();
        let logged_out = tokio::task::spawn_blocking(move || {
            use playerbot_world::LoginWorld;
            logout_host.perform_logout(bot_guid)
        })
        .await
        .context("joining the bot-logout blocking task")?;
        assert!(logged_out, "the bot logs out cleanly");
        Ok(())
    }
    .await;

    server.abort();
    let _ = cleanup(&pool, &bot_user, &bot_char).await;
    let _ = cleanup(&pool, &watcher_user, &watcher_char).await;
    outcome
}

/// Role self-announce verbosity (Bug 2 lock), end to end against the real server: the coordinator's
/// cosmetic role SELF-ANNOUNCE must be **silent at the default verbosity** and, at High, fire **exactly
/// once per assignment change** (never on re-eval). A human invites a server-side bot; the coordinator
/// assigns it a role.
///
/// - **Default → silent:** the master hears NO "On it — …" line over a window, even though the bot is
///   assigned and grouped (verified by `SMSG_GROUP_LIST`). This is the fix for the reported chat spam —
///   40 bots announcing themselves every re-eval was chat hell (D12).
/// - **High → once per change:** the master raises `verbosity high`; still nothing is re-announced
///   while the assignment is unchanged (the coordinator dedupes on (master, role), so a re-eval emits
///   nothing). A kick + re-invite is a genuine assignment change, and the bot announces its role
///   exactly once — with no repeats after, proving it is edge-triggered, not per-tick.
///
/// `#[ignore]`d + DB-gated + `playerbots`-gated; mirrors [`bot_ticks_in_map_and_greets_nearby`]'s setup
/// (master enters first, bot logs into the master's map, both same-faction humans).
#[cfg(feature = "playerbots")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); role-announce verbosity e2e"]
#[expect(clippy::too_many_lines)]
async fn role_announce_silent_by_default_once_per_change_at_high() -> Result<()> {
    use playerbot_host::HostLoginWorld;

    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let bot_user = format!("BOTROLE{}", suffix % 10_000_000);
    let bot_char = letters_name(suffix);
    let master_user = format!("MROLE{}", suffix % 10_000_000);
    let master_char = letters_name(suffix.wrapping_add(1));
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));

    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, session_key, kind) \
         VALUES ($1, $2, $3, $4, 'bot')",
    )
    .bind(&bot_user)
    .bind(&[0u8; 32][..])
    .bind(&[0u8; 32][..])
    .bind(&key[..])
    .execute(&pool)
    .await
    .context("seeding bot account")?;
    seed_account(&pool, &master_user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world_with_bots(&pool);
    let bot_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Create the bot's character (throwaway client) and read its guid.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &bot_user, &key).await?;
            create_human_warrior(&mut stream, &mut crypto, &bot_char).await?;
        }
        let bot_account_id: i32 =
            sqlx::query_scalar("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
                .bind(&bot_user)
                .fetch_one(&pool)
                .await
                .context("reading bot account id")?;
        let bot_guid_low: i32 =
            sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(bot_account_id)
                .fetch_one(&pool)
                .await
                .context("reading bot character guid")?;
        let bot_guid = u32::try_from(bot_guid_low).unwrap_or(0);
        let bot_account = u32::try_from(bot_account_id).unwrap_or(0);

        // The human master enters first, so it is co-located and in chat range when the bot arrives.
        let (mut stream, mut crypto, _master_guid) =
            login_in_world(port, &master_user, &master_char, &key).await?;

        // Log the bot in; it enters the master's map.
        let host = HostLoginWorld::new(
            bot_world,
            pool.clone(),
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
            tokio::runtime::Handle::current(),
        );
        let login_host = host.clone();
        let logged_in = tokio::task::spawn_blocking(move || {
            use playerbot_world::{HolderState, LoginWorld};
            if !login_host.send_holder(bot_account, bot_guid) {
                return false;
            }
            for _ in 0..100 {
                match login_host.holder_state(bot_guid) {
                    HolderState::Received => break,
                    HolderState::Empty => return false,
                    HolderState::Sent => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            login_host.perform_login(bot_guid)
        })
        .await
        .context("joining the bot-login blocking task")?;
        assert!(logged_in, "the bot logs into the world");

        let bot_guid_obj = u64::from(bot_guid);
        // The master must see the bot before inviting it (co-located, within share range).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, .. }
                        if *guid == u64::from(bot_guid))))
        })
        .await
        .context("the master should see the bot's object")?;

        // A predicate matching the bot's cosmetic role self-announce ("On it — …" in /say).
        let is_role_line = move |m: &ServerPacket| -> bool {
            matches!(m, ServerPacket::MessageChat(chat)
                if chat.chat_type == wire::messages::CHAT_MSG_SAY
                    && chat.sender_guid == bot_guid_obj
                    && chat.text.contains("On it"))
        };

        // Invite the bot by name. The bot's unconditional per-tick `accept_group_invite` completes the
        // party on its next tick, making the human its master — the trigger for the coordinator.
send(&mut stream, &mut crypto, opcode::CMSG_GROUP_INVITE, &client::group_invite(&bot_char)).await?;
        // Grouped barrier — verbosity-independent (the role line is silent by default, so it can't be
        // the barrier). SMSG_GROUP_LIST reaches the master the moment the bot auto-accepts.
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::GroupList { .. })
        })
        .await
        .context("the bot should auto-accept and group (SMSG_GROUP_LIST)")?;

        // (1) DEFAULT verbosity ⇒ SILENT. The coordinator has assigned the role by now, but the bot must
        // NOT announce it: over a generous window no "On it — …" line reaches the master.
        let silent =
            recv_within(&mut stream, &mut crypto, Duration::from_secs(3), is_role_line).await?;
        anyhow::ensure!(
            silent.is_none(),
            "role self-announce must be SILENT at default verbosity, but the master heard one"
        );

        // (2) Raise verbosity to High via the exact Mangosbot addon wire, and confirm the bot took it.
send(&mut stream, &mut crypto, opcode::CMSG_MESSAGECHAT, &client::messagechat_whisper(LANG_COMMON, &bot_char, "BOT\tPB:v1:verbosity high")).await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::MessageChat(chat)
                if chat.text.contains("Narration verbosity: high"))
        })
        .await
        .context("the bot should acknowledge `verbosity high`")?;

        // Raising verbosity is not an assignment change, so nothing is re-announced: still silent.
        let no_reannounce =
            recv_within(&mut stream, &mut crypto, Duration::from_millis(1500), is_role_line).await?;
        anyhow::ensure!(
            no_reannounce.is_none(),
            "raising verbosity re-announced the role — it must be edge-triggered on a change, not on \
             re-eval"
        );

        // (3) A genuine assignment change: kick the bot (group dissolves → the bot goes solo, clearing
        // its assignment) then re-invite it. At High, the coordinator re-assigns and the bot announces
        // its role EXACTLY ONCE.
send(&mut stream, &mut crypto, opcode::CMSG_GROUP_DISBAND, &client::group_disband()).await?;
        tokio::time::sleep(Duration::from_millis(800)).await;
send(&mut stream, &mut crypto, opcode::CMSG_GROUP_INVITE, &client::group_invite(&bot_char)).await?;
        recv_until(&mut stream, &mut crypto, is_role_line)
            .await
            .context("at High verbosity the re-grouped bot should announce its role once")?;

        // ...and ONLY once: no second "On it" line over a further window (edge-triggered, no re-eval
        // spam — this is the once-per-change guarantee, and it also catches any master-resolution
        // flicker that would re-emit RoleAssigned every tick).
        let repeat =
            recv_within(&mut stream, &mut crypto, Duration::from_secs(3), is_role_line).await?;
        anyhow::ensure!(
            repeat.is_none(),
            "the role announce repeated — it must fire once per assignment change, not on re-eval"
        );

        let logout_host = host.clone();
        let logged_out = tokio::task::spawn_blocking(move || {
            use playerbot_world::LoginWorld;
            logout_host.perform_logout(bot_guid)
        })
        .await
        .context("joining the bot-logout blocking task")?;
        assert!(logged_out, "the bot logs out cleanly");
        Ok(())
    }
    .await;

    server.abort();
    let _ = cleanup(&pool, &bot_user, &bot_char).await;
    let _ = cleanup(&pool, &master_user, &master_char).await;
    outcome
}

/// Mangosbot command transport, end to end against the real server: a human groups a server-side bot
/// and then drives it with the EXACT wire a 1.12 Mangosbot addon puts on the wire —
/// `SendChatMessage("BOT\tPB:v1:stay", "WHISPER", nil, botname)` — a real whisper whose body is the
/// `BOT\t`-wrapped `PB:v1:` addon protocol (1.12 has no WHISPER addon channel, so the addon spoofs it
/// with the tab prefix). Proves the whole inbound path: the server routes the whisper to the bot host,
/// `deliver_chat` strips `BOT\t`, `preprocess`/`PB:v1` decodes it, the parser recognises `stay`, and
/// `apply_command` runs — confirmed by the bot's reply, which routes back on the addon channel
/// (`CHAT_MSG_PARTY` + `LANG_ADDON`, body `BOT\tStaying...`) exactly as the reference
/// `PlayerbotAI::TellPlayerNoFacing` addon arm builds it, so the addon's `CHAT_MSG_ADDON` handler
/// parses `arg2 = "Staying..."`. Without the transport fix the raw `BOT\tPB:v1:stay` parses to
/// `Unknown` and no reply is sent — this test fails.
///
/// Mirrors [`coordinator_assigns_role_to_grouped_bot`]'s setup (bot char + human master, same map,
/// invite → auto-accept → mastered), then adds the command round-trip.
#[cfg(feature = "playerbots")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); Mangosbot command transport e2e"]
#[expect(clippy::too_many_lines)]
async fn mangosbot_whisper_command_drives_grouped_bot() -> Result<()> {
    use playerbot_host::HostLoginWorld;

    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let bot_user = format!("BOTCMD{}", suffix % 10_000_000);
    let bot_char = letters_name(suffix);
    let master_user = format!("MCMD{}", suffix % 10_000_000);
    let master_char = letters_name(suffix.wrapping_add(1));
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));

    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, session_key, kind) \
         VALUES ($1, $2, $3, $4, 'bot')",
    )
    .bind(&bot_user)
    .bind(&[0u8; 32][..])
    .bind(&[0u8; 32][..])
    .bind(&key[..])
    .execute(&pool)
    .await
    .context("seeding bot account")?;
    seed_account(&pool, &master_user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world_with_bots(&pool);
    let bot_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Create the bot's character (throwaway client) and read its guid.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &bot_user, &key).await?;
            create_human_warrior(&mut stream, &mut crypto, &bot_char).await?;
        }
        let bot_account_id: i32 =
            sqlx::query_scalar("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
                .bind(&bot_user)
                .fetch_one(&pool)
                .await
                .context("reading bot account id")?;
        let bot_guid_low: i32 =
            sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(bot_account_id)
                .fetch_one(&pool)
                .await
                .context("reading bot character guid")?;
        let bot_guid = u32::try_from(bot_guid_low).unwrap_or(0);
        let bot_account = u32::try_from(bot_account_id).unwrap_or(0);

        // The human master enters first, so it is co-located and in chat range when the bot arrives.
        let (mut stream, mut crypto, _master_guid) =
            login_in_world(port, &master_user, &master_char, &key).await?;

        // Log the bot in; it enters the master's map.
        let host = HostLoginWorld::new(
            bot_world,
            pool.clone(),
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
            tokio::runtime::Handle::current(),
        );
        let login_host = host.clone();
        let logged_in = tokio::task::spawn_blocking(move || {
            use playerbot_world::{HolderState, LoginWorld};
            if !login_host.send_holder(bot_account, bot_guid) {
                return false;
            }
            for _ in 0..100 {
                match login_host.holder_state(bot_guid) {
                    HolderState::Received => break,
                    HolderState::Empty => return false,
                    HolderState::Sent => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            login_host.perform_login(bot_guid)
        })
        .await
        .context("joining the bot-login blocking task")?;
        assert!(logged_in, "the bot logs into the world");

        // The master must see the bot before inviting it (co-located, within share range).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, .. }
                        if *guid == u64::from(bot_guid))))
        })
        .await
        .context("the master should see the bot's object")?;

        // Invite the bot by name; its per-tick `accept_group_invite` completes the party, making the
        // human its master — so the command trust check grants ALLOW_ALL (master + groupmate).
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_GROUP_INVITE,
            &client::group_invite(&bot_char),
        )
        .await?;

        // Wait for the party roster to reach the master (SMSG_GROUP_LIST) — the bot has auto-accepted
        // and is now mastered + grouped, so the command trust check grants ALLOW_ALL. A
        // verbosity-independent "the bot is now commandable" barrier (the role self-announce is silent
        // by default now, D12, so it can't be the barrier).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::GroupList { .. })
        })
        .await
        .context("the bot should be mastered + grouped (party roster fanned to the master)")?;

        // THE TEST: send the exact bytes a Mangosbot `stay` button click puts on the wire — a real
        // WHISPER to the bot whose body is the `BOT\t`-wrapped `PB:v1:` command.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat_whisper(LANG_COMMON, &bot_char, "BOT\tPB:v1:stay"),
        )
        .await?;

        // The bot applies `stay` on its next tick and replies "Staying...". A PB:v1 command replies on
        // the addon channel: a `CHAT_MSG_PARTY` line on `LANG_ADDON` with body `BOT\tStaying...` — what
        // Mangosbot's `CHAT_MSG_ADDON` handler consumes (arg2 = "Staying..."). Matching the `Addon`
        // language + `BOT\t` prefix + "Staying" proves the whole inbound+reply round-trip.
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::MessageChat(chat) = m {
                chat.language == LANG_ADDON
                    && chat.text.starts_with("BOT\t")
                    && chat.text.contains("Staying")
            } else {
                false
            }
        })
        .await
        .context("the master should receive the bot's addon reply to the Mangosbot stay command")?;

        let logout_host = host.clone();
        let logged_out = tokio::task::spawn_blocking(move || {
            use playerbot_world::LoginWorld;
            logout_host.perform_logout(bot_guid)
        })
        .await
        .context("joining the bot-logout blocking task")?;
        assert!(logged_out, "the bot logs out cleanly");
        Ok(())
    }
    .await;

    server.abort();
    let _ = cleanup(&pool, &bot_user, &bot_char).await;
    let _ = cleanup(&pool, &master_user, &master_char).await;
    outcome
}

/// Role-driven active-duty gear auto-swap (§9 / D9), end to end against the real server: a Protection
/// warrior bot — the coordinator's default TANK — grouped under a human, given a `tank` and a `dps`
/// outfit, visibly swaps to its tank set the instant it enters combat, narrating the change in `/say`
/// so the nearby master hears it. Proves the live glue the `gear_swap_*` unit tests cannot:
/// `synthesize_self_state_events` catching the server combat-flag edge, pushing
/// `GearSetSwap { Tank }`, and the handler's `equip_named` + narration.
///
/// The bot is a fresh warrior: `MapData::bot_get_spec_tab` returns the per-class default tab 2
/// (Protection) for a talentless warrior, so `spec_from_tab` → `WarriorProtection` →
/// `BotRole::TANK`, and the map coordinator assigns it the TANK slot (the "On it — tanking" barrier).
/// Combat is forced deterministically: the GM master `.npc tempspawn`s a hostile Boar at its feet (a
/// timed spawn — auto-despawns, so there is no persisted `creature` row to clean up), selects it, and
/// whispers the `attack` command — the bot resolves the master's target, engages, and the server
/// flips its combat flag.
///
/// Mirrors [`mangosbot_whisper_command_drives_grouped_bot`]'s setup (bot char + human master, invite →
/// auto-accept → mastered), plus a `RandomMgrWorld` install so the outfit KV round-trips (the e2e's
/// `HostFactory` path skips the full playerbots bootstrap that normally installs it), then adds the
/// outfit build + combat drive.
#[cfg(feature = "playerbots")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); gear-swap combat-edge e2e"]
#[expect(clippy::too_many_lines)]
async fn tank_bot_swaps_to_tank_set_on_combat_edge() -> Result<()> {
    use playerbot_host::{HostLoginWorld, ManagerConfig, NativeRandomMgrWorld};
    use playerbot_world::RandomMgrWorld;

    /// A level-1 Boar (`creature_template` faction 14 = Monster, hostile to all players) — a valid
    /// melee target the tank bot can be sent to attack.
    const HOSTILE: u32 = 2809;

    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let bot_user = format!("BOTGEAR{}", suffix % 10_000_000);
    let bot_char = letters_name(suffix);
    let master_user = format!("MGEAR{}", suffix % 10_000_000);
    let master_char = letters_name(suffix.wrapping_add(1));
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));

    sqlx::query(
        "INSERT INTO realm.account (username, salt, password_verifier, session_key, kind) \
         VALUES ($1, $2, $3, $4, 'bot')",
    )
    .bind(&bot_user)
    .bind(&[0u8; 32][..])
    .bind(&[0u8; 32][..])
    .bind(&key[..])
    .execute(&pool)
    .await
    .context("seeding bot account")?;
    seed_account(&pool, &master_user, &key).await?;
    // GM rights so the master can `.npc tempspawn` the sparring partner.
    sqlx::query!(
        "UPDATE realm.account SET security_level = 3 WHERE username = $1",
        master_user,
    )
    .execute(&pool)
    .await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world_with_bots(&pool);

    // The bot's outfit subsystem reads/writes the random-mgr event KV; the e2e's `HostFactory` path
    // doesn't run the full playerbots bootstrap that installs it, so wire a DB-backed
    // `NativeRandomMgrWorld` here (a pure constructor — no manager thread). Without it `equip_named`
    // reads an empty set and the swap is a silent no-op with nothing to narrate.
    {
        let mgr_config = ManagerConfig {
            max_player_level: 60,
            start_player_level: 1,
            randombot_starting_level: 1,
            random_bot_min_level: 1,
            random_bot_max_level: 60,
            random_bot_max_level_chance: 0.0,
            tele_level: 1,
            tele_maps: Vec::new(),
        };
        let mgr_world: Arc<dyn RandomMgrWorld> = Arc::new(NativeRandomMgrWorld::new(
            pool.clone(),
            world.clone(),
            tokio::runtime::Handle::current(),
            &mgr_config,
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ));
        playerbot::random_mgr::host::install(mgr_world);
    }

    let bot_world = world.clone();
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = async {
        // Create the bot's character (throwaway client) and read its guid.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &bot_user, &key).await?;
            create_human_warrior(&mut stream, &mut crypto, &bot_char).await?;
        }
        let bot_account_id: i32 =
            sqlx::query_scalar("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
                .bind(&bot_user)
                .fetch_one(&pool)
                .await
                .context("reading bot account id")?;
        let bot_guid_low: i32 =
            sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(bot_account_id)
                .fetch_one(&pool)
                .await
                .context("reading bot character guid")?;
        let bot_guid = u32::try_from(bot_guid_low).unwrap_or(0);
        let bot_account = u32::try_from(bot_account_id).unwrap_or(0);

        // The human master enters first, co-located and in chat range when the bot arrives.
        let (mut stream, mut crypto, _master_guid) =
            login_in_world(port, &master_user, &master_char, &key).await?;

        // Log the bot in; it enters the master's map.
        let host = HostLoginWorld::new(
            bot_world,
            pool.clone(),
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
            tokio::runtime::Handle::current(),
        );
        let login_host = host.clone();
        let logged_in = tokio::task::spawn_blocking(move || {
            use playerbot_world::{HolderState, LoginWorld};
            if !login_host.send_holder(bot_account, bot_guid) {
                return false;
            }
            for _ in 0..100 {
                match login_host.holder_state(bot_guid) {
                    HolderState::Received => break,
                    HolderState::Empty => return false,
                    HolderState::Sent => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            login_host.perform_login(bot_guid)
        })
        .await
        .context("joining the bot-login blocking task")?;
        assert!(logged_in, "the bot logs into the world");

        let bot_guid_obj = u64::from(bot_guid);
        // The master must see the bot before inviting it (co-located, within share range).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, .. }
                        if *guid == u64::from(bot_guid))))
        })
        .await
        .context("the master should see the bot's object")?;

        // Invite → auto-accept → mastered → the coordinator assigns the TANK slot. The "tanking" line
        // (not merely "On it") proves the warrior bot is the coordinator's TANK — the precondition for
        // the gear swap; a talentless warrior defaults to the Protection tab.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_GROUP_INVITE,
            &client::group_invite(&bot_char),
        )
        .await?;
        // Grouped + mastered barrier (verbosity-independent): the master's client receives the party
        // roster. The coordinator assigns the TANK slot on its next tick — silently, at default
        // verbosity — which the downstream `tank set` gear-swap narration (the test's payoff) proves;
        // the old "On it — tanking" say is no longer emitted by default (D12).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::GroupList { .. })
        })
        .await
        .context("the bot should be mastered + grouped (party roster fanned to the master)")?;

        // Build two named outfits on the bot through the real `outfit` command path (which writes the
        // event KV). The ids need not be equippable — the swap narrates whenever the named set is
        // non-empty; distinct ids keep tank ≠ dps. Wait for the `dps` reply so BOTH are stored before
        // combat starts (else the engage edge would swap to an empty set and stay silent).
        for (name, id) in [("tank", 25_u32), ("dps", 2361_u32)] {
            send(
                &mut stream,
                &mut crypto,
                opcode::CMSG_MESSAGECHAT,
                &client::messagechat_whisper(
                    LANG_COMMON,
                    &bot_char,
                    &format!("BOT\tPB:v1:outfit {name}={id}"),
                ),
            )
            .await?;
        }
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::MessageChat(chat)
                if chat.text.contains("Setting outfit dps"))
        })
        .await
        .context("both outfits should be stored (the dps outfit reply is seen)")?;

        // Read the outfits back through `outfit ?` (the same event KV the swap's `equip_named` reads):
        // the `tank: 25` line proves the set actually persisted. A saved outfit is written with a 0 TTL
        // ("no expiry"); this guards the regression where a 0 window read as "always expired" and the
        // set silently evaporated, making the swap a no-op regardless of combat.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat_whisper(LANG_COMMON, &bot_char, "BOT\tPB:v1:outfit ?"),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::MessageChat(chat)
                if chat.text.contains("tank: 25"))
        })
        .await
        .context("the stored tank outfit should read back (event KV round-trips)")?;

        // Spawn the hostile sparring partner at the master's feet. `tempspawn` is a timed summon, so it
        // despawns on its own — no persisted `creature` spawn row to clean up after the test.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                &format!(".npc tempspawn {HOSTILE} 300"),
            ),
        )
        .await?;
        let mut hostile = None;
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && shared::ObjectGuid::from_raw(guid).entry() == HOSTILE
            {
                hostile = Some(guid);
            }
            hostile.is_some()
        })
        .await
        .context("the tempspawned hostile Boar should appear")?;
        let hostile = hostile.context("the hostile create carries a guid")?;

        // The master targets the Boar, then whispers `attack`: the bot resolves the master's target
        // (PlayerBots parity — master's target first), engages it, and the server flips its combat flag.
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_SET_SELECTION,
            &client::set_selection(hostile),
        )
        .await?;
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat_whisper(LANG_COMMON, &bot_char, "BOT\tPB:v1:attack"),
        )
        .await?;

        // The bot must actually be in combat before the swap can fire — wait for an attack start with
        // the bot as attacker or victim, so a later swap timeout is unambiguously a swap-glue failure
        // rather than the bot never engaging.
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::AttackStart { attacker, victim }
                if *attacker == bot_guid_obj || *victim == bot_guid_obj)
        })
        .await
        .context("the bot should enter combat (attack start with the bot as attacker or victim)")?;

        // THE PAYOFF: as the bot enters combat, `synthesize_self_state_events` catches the combat-flag
        // edge and fires `GearSetSwap { Tank }`; the handler equips the `tank` set and says so — heard
        // by the master, exactly like the role line. Without the live glue no such /say is ever sent.
        recv_until(&mut stream, &mut crypto, |m| {
            if let ServerPacket::MessageChat(chat) = m {
                chat.chat_type == wire::messages::CHAT_MSG_SAY
                    && chat.sender_guid == bot_guid_obj
                    && chat.text.contains("tank set")
            } else {
                false
            }
        })
        .await
        .context("the master should hear the tank bot swap to its tank set on engage")?;

        let logout_host = host.clone();
        let logged_out = tokio::task::spawn_blocking(move || {
            use playerbot_world::LoginWorld;
            logout_host.perform_logout(bot_guid)
        })
        .await
        .context("joining the bot-logout blocking task")?;
        assert!(logged_out, "the bot logs out cleanly");
        Ok(())
    }
    .await;

    server.abort();
    // Drop the bot's outfit KV rows before the character/account rows go, so the shared test DB
    // doesn't accumulate them across runs. Keyed off the account so it needs no in-scope guid.
    let _ = sqlx::query(
        "DELETE FROM vanilla.ai_playerbot_random_bots WHERE bot IN (\
             SELECT c.guid FROM vanilla.character c \
             JOIN realm.account a ON c.account_id = a.id \
             WHERE lower(a.username) = lower($1))",
    )
    .bind(&bot_user)
    .execute(&pool)
    .await;
    let _ = cleanup(&pool, &bot_user, &bot_char).await;
    let _ = cleanup(&pool, &master_user, &master_char).await;
    outcome
}

// ---------------------------------------------------------------------------------------------------
// Command-primitive drive+observe scaffold (build order Step 0).
//
// The role/raid tower stands on the command primitives firing RELIABLY, and the design's iron rule is
// that a primitive is only "done" once a bot is WATCHED obeying it live — never on a green unit test
// (docs/design/bot-role-and-raid-coordination.md §12). These e2e tests are the reproducible stand-in
// for eyeballing a client: they drive the EXACT PB:v1 wire a Mangosbot addon puts out and then WATCH
// the bot's real behaviour — position, combat, cast — through the in-process inspection channel
// (`WorldHandle::inspect_entity`, the same read the omangos gRPC serves), not merely its chat reply.
// ---------------------------------------------------------------------------------------------------

/// A test world WITH navmesh AND the bot host. The plain [`spawn_test_world_with_bots`] omits nav
/// (`with_nav = false`), so a grouped bot cannot pathfind — fine for the combat-edge gear test whose
/// mob spawns at the bot's feet, but the movement primitives (`follow`/`come`/`pull`) need the bot to
/// actually path across the ground, which requires the real nav tiles.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
fn spawn_test_world_with_bots_nav(pool: &PgPool) -> (WorldHandle, Arc<dbc::Dbc>) {
    spawn_test_world_inner(
        pool,
        true,
        Some(std::sync::Arc::new(playerbot_host::HostFactory::new(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ))),
    )
}

/// Squared horizontal distance between two world points (z ignored — the bot ground-snaps, so a
/// master's self-reported z need not match terrain).
#[cfg(all(feature = "playerbots", feature = "inspect"))]
fn dist2(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (ax - bx, ay - by);
    dx * dx + dy * dy
}

/// A grouped, coordinator-assigned bot under a live human master, plus an inspect handle on its world.
/// The reusable scaffold the command-primitive drive+observe tests share, mirroring the setup the
/// `coordinator_assigns_role`/`mangosbot_whisper_command` tests build inline: a bot char + a human
/// master on the same nav-enabled map, invite → the bot's per-tick auto-accept → mastered, and the
/// coordinator's role narration heard, so the bot is provably commandable.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
struct DriveHarness {
    pool: PgPool,
    server: tokio::task::JoinHandle<Result<()>>,
    host: playerbot_host::HostLoginWorld,
    world: WorldHandle,
    stream: TcpStream,
    crypto: HeaderCrypto,
    bot_guid: u32,
    bot_guid_obj: u64,
    master_guid: u64,
    bot_char: String,
    bot_user: String,
    master_user: String,
    master_char: String,
}

#[cfg(all(feature = "playerbots", feature = "inspect"))]
impl DriveHarness {
    /// Full setup up to and including the role-narration barrier. `gm` grants the master security
    /// level 3 (needed only by tests that `.npc tempspawn` a sparring partner).
    #[expect(clippy::too_many_lines)]
    async fn setup(gm: bool) -> Result<Self> {
        use playerbot_host::HostLoginWorld;

        let pool = connect_and_migrate().await?;
        let suffix = unique_suffix()?;
        let bot_user = format!("BOTDRV{}", suffix % 10_000_000);
        let bot_char = letters_name(suffix);
        let master_user = format!("MDRV{}", suffix % 10_000_000);
        let master_char = letters_name(suffix.wrapping_add(1));
        let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 5 + 7).unwrap_or(0));

        sqlx::query(
            "INSERT INTO realm.account (username, salt, password_verifier, session_key, kind) \
             VALUES ($1, $2, $3, $4, 'bot')",
        )
        .bind(&bot_user)
        .bind(&[0u8; 32][..])
        .bind(&[0u8; 32][..])
        .bind(&key[..])
        .execute(&pool)
        .await
        .context("seeding bot account")?;
        seed_account(&pool, &master_user, &key).await?;
        if gm {
            sqlx::query!(
                "UPDATE realm.account SET security_level = 3 WHERE username = $1",
                master_user,
            )
            .execute(&pool)
            .await?;
        }

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let (world, dbc) = spawn_test_world_with_bots_nav(&pool);
        let bot_world = world.clone();
        let inspect_world = world.clone();
        let server_pool = pool.clone();
        let server = tokio::spawn(async move {
            server::serve(
                listener,
                server_pool,
                dbc,
                world,
                std::sync::Arc::new(world_core::config::ServerConfig::default()),
            )
            .await
        });

        // Create the bot's character (throwaway client) and read its guid.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let mut crypto = handshake(&mut stream, &bot_user, &key).await?;
            create_human_warrior(&mut stream, &mut crypto, &bot_char).await?;
        }
        let bot_account_id: i32 =
            sqlx::query_scalar("SELECT id FROM realm.account WHERE lower(username) = lower($1)")
                .bind(&bot_user)
                .fetch_one(&pool)
                .await
                .context("reading bot account id")?;
        let bot_guid_low: i32 =
            sqlx::query_scalar("SELECT guid FROM vanilla.character WHERE account_id = $1")
                .bind(bot_account_id)
                .fetch_one(&pool)
                .await
                .context("reading bot character guid")?;
        let bot_guid = u32::try_from(bot_guid_low).unwrap_or(0);
        let bot_account = u32::try_from(bot_account_id).unwrap_or(0);

        // The human master enters first, co-located and in chat range when the bot arrives.
        let (mut stream, mut crypto, master_guid) =
            login_in_world(port, &master_user, &master_char, &key).await?;

        // Log the bot in; it enters the master's map.
        let host = HostLoginWorld::new(
            bot_world,
            pool.clone(),
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
            tokio::runtime::Handle::current(),
        );
        let login_host = host.clone();
        let logged_in = tokio::task::spawn_blocking(move || {
            use playerbot_world::{HolderState, LoginWorld};
            if !login_host.send_holder(bot_account, bot_guid) {
                return false;
            }
            for _ in 0..100 {
                match login_host.holder_state(bot_guid) {
                    HolderState::Received => break,
                    HolderState::Empty => return false,
                    HolderState::Sent => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
            login_host.perform_login(bot_guid)
        })
        .await
        .context("joining the bot-login blocking task")?;
        anyhow::ensure!(logged_in, "the bot logs into the world");

        let bot_guid_obj = u64::from(bot_guid);
        // The master must see the bot before inviting it (co-located, within share range).
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::UpdateObject { objects: update }
                if update.iter().any(|object| matches!(object,
                    Object::Create { guid, .. }
                        if *guid == u64::from(bot_guid))))
        })
        .await
        .context("the master should see the bot's object")?;

        // Invite → auto-accept → mastered → coordinator assigns the role (silently, at default
        // verbosity). The master's client receives SMSG_GROUP_LIST the moment the bot auto-accepts — a
        // verbosity-independent "the bot is grouped + mastered (commandable)" barrier. (The role
        // self-announce is silent by default now — D12 — so it can no longer serve as the barrier.)
        send(
            &mut stream,
            &mut crypto,
            opcode::CMSG_GROUP_INVITE,
            &client::group_invite(&bot_char),
        )
        .await?;
        recv_until(&mut stream, &mut crypto, |m| {
            matches!(m, ServerPacket::GroupList { .. })
        })
        .await
        .context("the bot should be mastered + grouped (party roster fanned to the master)")?;

        Ok(Self {
            pool,
            server,
            host,
            world: inspect_world,
            stream,
            crypto,
            bot_guid,
            bot_guid_obj,
            master_guid,
            bot_char,
            bot_user,
            master_user,
            master_char,
        })
    }

    /// Send a PB:v1 command as the exact wire a Mangosbot addon puts out — a real whisper whose body
    /// is `BOT\t`-wrapped `PB:v1:<cmd>`.
    async fn whisper(&mut self, cmd: &str) -> Result<()> {
        send(
            &mut self.stream,
            &mut self.crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat_whisper(LANG_COMMON, &self.bot_char, &format!("BOT\tPB:v1:{cmd}")),
        )
        .await?;
        Ok(())
    }

    /// Wait until the master hears any bot reply whose body contains `needle` (proves the command was
    /// parsed + applied; the behavioural assertion is separate, via [`Self::watch_bot`]).
    async fn wait_reply(&mut self, needle: &str) -> Result<()> {
        recv_until(
            &mut self.stream,
            &mut self.crypto,
            |m| matches!(m, ServerPacket::MessageChat(chat) if chat.text.contains(needle)),
        )
        .await
        .with_context(|| format!("expected a bot reply containing {needle:?}"))?;
        Ok(())
    }

    /// A point-in-time inspection view of any live entity by raw guid.
    async fn entity(&self, guid: u64) -> Option<world_core::inspect::EntityView> {
        self.world.inspect_entity(guid).await
    }

    /// The bot's current inspection view (never `None` while it is logged in).
    async fn bot(&self) -> Result<world_core::inspect::EntityView> {
        self.entity(u64::from(self.bot_guid))
            .await
            .context("the bot should have a live inspection view")
    }

    /// Poll the bot's live view until `pred` accepts it or the deadline passes — the behaviour
    /// observation window. `what` names the awaited behaviour for the timeout message.
    async fn watch_bot(
        &self,
        what: &str,
        mut pred: impl FnMut(&world_core::inspect::EntityView) -> bool,
    ) -> Result<world_core::inspect::EntityView> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        let mut last: Option<world_core::inspect::EntityView> = None;
        loop {
            if let Some(view) = self.entity(u64::from(self.bot_guid)).await {
                let hit = pred(&view);
                last = Some(view);
                if hit {
                    return Ok(last.expect("just recorded a view"));
                }
            }
            anyhow::ensure!(
                tokio::time::Instant::now() < deadline,
                "the bot never {what} (last view: {:?})",
                last.as_ref()
                    .map(|v| (v.x, v.y, v.in_combat, v.target, v.cast_spell_id)),
            );
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Relocate the master to `(x, y, z)` with client movement heartbeats — players are
    /// position-authoritative, so this is how a real client walks. Returns once the server confirms
    /// the master sits near the target, giving a following bot somewhere new to path to.
    async fn move_master_to(&mut self, x: f32, y: f32, z: f32) -> Result<()> {
        for _ in 0..4 {
            send(
                &mut self.stream,
                &mut self.crypto,
                opcode::MSG_MOVE_HEARTBEAT,
                &client::movement(&MovementInfo {
                    flags: 0,
                    timestamp: 1,
                    position: Vector3d { x, y, z },
                    orientation: 0.1,
                    fall_time: 0,
                    ..MovementInfo::default()
                }),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(120)).await;
        }
        let master = self.master_guid;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        loop {
            if let Some(v) = self.entity(master).await
                && dist2(v.x, v.y, x, y) < 4.0 * 4.0
            {
                return Ok(());
            }
            anyhow::ensure!(
                tokio::time::Instant::now() < deadline,
                "the master never relocated near ({x}, {y})"
            );
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    /// Log the bot out, stop the server, and drop both test accounts. Best-effort — a failing test
    /// still tears down.
    async fn teardown(self) -> Result<()> {
        let host = self.host.clone();
        let bot_guid = self.bot_guid;
        let _ = tokio::task::spawn_blocking(move || {
            use playerbot_world::LoginWorld;
            host.perform_logout(bot_guid)
        })
        .await;
        self.server.abort();
        let _ = cleanup(&self.pool, &self.bot_user, &self.bot_char).await;
        let _ = cleanup(&self.pool, &self.master_user, &self.master_char).await;
        Ok(())
    }
}

/// `follow` (build order Step 0), drive+observe: a grouped bot, first frozen with `stay`, is told to
/// `follow` and is WATCHED pathing across the ground to the master's new position — not merely
/// replying "Following...". Freezing first makes the movement unambiguously the `follow` command's
/// doing (not a pre-existing default), and the freeze itself proves `stay` holds the bot in place
/// while the master walks off.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); follow primitive drive+observe e2e"]
async fn follow_command_moves_grouped_bot_to_master() -> Result<()> {
    let mut h = DriveHarness::setup(false).await?;

    let outcome = async {
        // Freeze the bot so its later movement is unambiguously `follow`'s doing.
        h.whisper("stay").await?;
        h.wait_reply("Staying").await?;

        // Where the server placed the master and the now-frozen bot.
        let master0 = h.entity(h.master_guid).await.context("master view")?;
        let bot0 = h.bot().await?;

        // Walk the master ~14yd away (open Northshire valley — walkable, so the bot can path there).
        let (tx, ty, tz) = (master0.x, master0.y + 14.0, master0.z);
        h.move_master_to(tx, ty, tz).await?;
        let start_gap = dist2(bot0.x, bot0.y, tx, ty).sqrt();

        // The `stay`ed bot must NOT have chased the master — prove the freeze holds.
        tokio::time::sleep(Duration::from_millis(900)).await;
        let stayed = h.bot().await?;
        anyhow::ensure!(
            dist2(stayed.x, stayed.y, bot0.x, bot0.y).sqrt() < 3.0,
            "the stayed bot should hold its ground while the master walks off (it moved {:.1}yd)",
            dist2(stayed.x, stayed.y, bot0.x, bot0.y).sqrt(),
        );

        // THE TEST: `follow`. The bot leaves its stay spot and paths to the master.
        h.whisper("follow").await?;
        h.wait_reply("Following").await?;
        let arrived = h
            .watch_bot("followed the master", |v| {
                dist2(v.x, v.y, tx, ty).sqrt() < start_gap - 6.0
            })
            .await?;
        anyhow::ensure!(
            dist2(arrived.x, arrived.y, bot0.x, bot0.y).sqrt() > 5.0,
            "the bot should have physically left its stay spot to follow",
        );
        Ok(())
    }
    .await;

    h.teardown().await?;
    outcome
}

/// `come` (build order Step 0), drive+observe: `come` carries NO reply (it just sets Follow mode), so
/// it can only be judged by behaviour — the whole point of the iron rule. A `stay`ed bot told to
/// `come` must leave its spot and path to the master. This also guards the flag-sync fix: `come` must
/// flip the mode flags to FOLLOW (not just `s.mode`), otherwise a later `nc ?`/strategy sync bridges
/// the stale STAY flag back to Stay mode and the bot silently stops coming.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); come primitive drive+observe e2e"]
async fn come_command_moves_grouped_bot_to_master() -> Result<()> {
    let mut h = DriveHarness::setup(false).await?;

    let outcome = async {
        h.whisper("stay").await?;
        h.wait_reply("Staying").await?;
        let master0 = h.entity(h.master_guid).await.context("master view")?;
        let bot0 = h.bot().await?;

        let (tx, ty, tz) = (master0.x, master0.y + 14.0, master0.z);
        h.move_master_to(tx, ty, tz).await?;
        let start_gap = dist2(bot0.x, bot0.y, tx, ty).sqrt();

        // THE TEST: `come` — no reply to wait on; watch the bot leave its stay spot for the master.
        h.whisper("come").await?;
        let arrived = h
            .watch_bot("came to the master", |v| {
                dist2(v.x, v.y, tx, ty).sqrt() < start_gap - 6.0
            })
            .await?;
        anyhow::ensure!(
            dist2(arrived.x, arrived.y, bot0.x, bot0.y).sqrt() > 5.0,
            "the bot should have physically left its stay spot to come",
        );

        // The move must be sticky: any `enable`/`disable`/`strat` edit runs the flag→mode bridge,
        // which reads the mode flags and rewrites `s.mode`. If `come` had left the STAY flag set
        // (only touching `s.mode`), that bridge would flip the bot back to Stay and it would halt.
        // `enable aoe` is a harmless combat-flag edit that exercises the bridge. Move the master again
        // so a still-Following bot has a fresh reason to move; a reverted-to-Stay bot would sit.
        h.whisper("enable aoe").await?;
        let (tx2, ty2) = (tx, ty + 12.0);
        h.move_master_to(tx2, ty2, tz).await?;
        h.watch_bot(
            "kept following after a strategy edit (come was sticky)",
            |v| dist2(v.x, v.y, tx2, ty2).sqrt() < dist2(tx, ty, tx2, ty2).sqrt() - 5.0,
        )
        .await
        .context("come was not sticky — the flag→mode bridge reverted the bot to Stay")?;
        Ok(())
    }
    .await;

    h.teardown().await?;
    outcome
}

/// `pull` (build order Step 0), drive+observe: the bot is `stay`ed and a hostile is spawned ~18yd
/// away at the master's spot, where it aggros the adjacent master — never the distant bot. A `stay`ed
/// bot on default (Defensive) reactivity only fights when IT is attacked, so it ignores that boar
/// (baseline). Only when the master designates the boar and whispers `pull` does the bot acquire it
/// as its attack target and enter combat. That isolates the command: with the bot unattacked,
/// `ShouldEngage` is false, so the engage is unambiguously `pull` seeding `focus_target` — not
/// reactive defence. The bot targeting exactly the master's designated mob is the tell.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); pull primitive drive+observe e2e"]
async fn pull_command_makes_bot_engage_designated_target() -> Result<()> {
    /// Level-1 Boar (`creature_template` faction 14 = Monster, hostile to all players) — a valid
    /// melee target the bot can be sent to pull.
    const HOSTILE: u32 = 2809;

    let mut h = DriveHarness::setup(true).await?;

    let outcome = async {
        // The `pull` handler self-guards on the PULL combat strategy — turn it on first. Freeze the
        // bot so it holds its ground ~18yd from where the boar will spawn (out of the boar's aggro).
        h.whisper("enable pull").await?;
        h.whisper("stay").await?;
        h.wait_reply("Staying").await?;
        let master0 = h.entity(h.master_guid).await.context("master view")?;

        // Walk the master ~18yd off; the boar will drop there and aggro the adjacent master, not the
        // distant stayed bot.
        let (tx, ty, tz) = (master0.x, master0.y + 18.0, master0.z);
        h.move_master_to(tx, ty, tz).await?;

        // Spawn the hostile at the master's feet (a timed summon — despawns itself, no DB row) and
        // capture its guid from the create.
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                &format!(".npc tempspawn {HOSTILE} 300"),
            ),
        )
        .await?;
        let mut hostile = None;
        recv_until(&mut h.stream, &mut h.crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && shared::ObjectGuid::from_raw(guid).entry() == HOSTILE
            {
                hostile = Some(guid);
            }
            hostile.is_some()
        })
        .await
        .context("the tempspawned hostile Boar should appear")?;
        let hostile = hostile.context("the hostile create carries a guid")?;

        // Baseline: the distant, unattacked, stayed bot must NOT pick the boar up on its own.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        let idle = h.bot().await?;
        anyhow::ensure!(
            idle.target != hostile,
            "the stayed bot should not auto-engage the distant boar before the pull command",
        );

        // The master designates the boar, then whispers `pull`: the bot resolves the master's target
        // (`unit_current_target(master)`) and engages it. Let the selection register on the server
        // before pull reads it, and re-issue a few times — a stayed bot's ~200ms cadence can drop a
        // single command, and under a cold-nav batch run the selection→pull gap widens.
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_SET_SELECTION,
            &client::set_selection(hostile),
        )
        .await?;
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(400)).await;
            h.whisper("pull").await?;
        }

        // THE TEST: the bot now acquires the master's designated boar as its target and enters combat
        // — the behaviour that only the `pull` command produces here.
        h.watch_bot("pulled the boar (targeted it and entered combat)", |v| {
            v.target == hostile && v.in_combat
        })
        .await?;
        Ok(())
    }
    .await;

    h.teardown().await?;
    outcome
}

/// `cast` (build order Step 0), drive+observe: the GM master teaches the warrior bot Bloodrage (an
/// instant, cost-free, self-cast), then whispers `cast self bloodrage`. The bot is WATCHED actually
/// casting it — the master receives the bot's `SMSG_SPELL_GO` for that exact spell with the bot as
/// caster — not merely accepting the command.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); cast primitive drive+observe e2e"]
async fn cast_command_makes_bot_cast_named_spell() -> Result<()> {
    /// Bloodrage — instant, costs no mana/rage (spends a little health for rage), self-only, and
    /// applies a visible aura. An ideal, deterministic "did the bot cast?" probe.
    const BLOODRAGE: u32 = 2687;

    let mut h = DriveHarness::setup(true).await?;

    let outcome = async {
        // Teach the bot Bloodrage: the GM master selects it and `.learn`s the spell onto the
        // selection (a fresh warrior does not know it). Give the learn a moment to apply.
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_SET_SELECTION,
            &client::set_selection(h.bot_guid_obj),
        )
        .await?;
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                &format!(".learn {BLOODRAGE}"),
            ),
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(600)).await;

        // THE TEST: whisper `cast self bloodrage` (Bloodrage is self-only); the bot casts it and the
        // master receives the bot's SMSG_SPELL_GO for Bloodrage.
        h.whisper("cast self bloodrage").await?;
        let bot = h.bot_guid_obj;
        recv_until(&mut h.stream, &mut h.crypto, |m| {
            matches!(m, ServerPacket::SpellGo(go)
                if go.spell_id == BLOODRAGE && go.caster == bot)
        })
        .await
        .context("the master should see the bot cast Bloodrage (SMSG_SPELL_GO)")?;
        Ok(())
    }
    .await;

    h.teardown().await?;
    outcome
}

/// `mark` (build order Step 0), drive+observe: placing a raid marker is a leader/assistant action
/// (upstream `HandleRaidTargetUpdateOpcode`'s `IsLeader || IsAssistant` gate), so the human hands
/// party leadership to the bot — leaving the human its real-player master, so it stays commandable —
/// then designates a boar and whispers `mark skull`. The bot marks the master's target and the
/// change fans out as `MSG_RAID_TARGET_UPDATE` carrying the boar's guid — WATCHED arriving on the
/// master's wire, the same packet a Mangosbot/RaidControl marker UI redraws from. Proves the `mark`
/// command drives the `group_set_target_icon` plumbing end to end (the same plumbing the Step-3 boss
/// FSMs reuse when a tank marks its assigned target).
#[cfg(all(feature = "playerbots", feature = "inspect"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); mark primitive drive+observe e2e"]
async fn mark_command_places_raid_icon_on_target() -> Result<()> {
    /// Level-1 Boar — a convenient unit to mark.
    const HOSTILE: u32 = 2809;

    let mut h = DriveHarness::setup(true).await?;

    let outcome =
        async {
            // Hand leadership to the bot so it may place raid markers (only a leader/assistant can). The
            // bot's master stays the human (`bot_real_player_master` finds the real player in the group),
            // so it is still commandable and still resolves the master's target.
            send(
                &mut h.stream,
                &mut h.crypto,
                opcode::CMSG_GROUP_SET_LEADER,
                &client::group_set_leader(h.bot_guid_obj),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(500)).await;

            // Spawn the hostile at the master's feet (a timed summon — despawns itself, no DB row) and
            // capture its guid from the create.
            send(
                &mut h.stream,
                &mut h.crypto,
                opcode::CMSG_MESSAGECHAT,
                &client::messagechat(
                    u32::from(wire::messages::CHAT_MSG_SAY),
                    LANG_COMMON,
                    &format!(".npc tempspawn {HOSTILE} 300"),
                ),
            )
            .await?;
            let mut hostile = None;
            recv_until(&mut h.stream, &mut h.crypto, |m| {
                if let ServerPacket::UpdateObject { objects: update } = m
                    && is_creature_create(update)
                    && let Some(guid) = object_guid(update)
                    && shared::ObjectGuid::from_raw(guid).entry() == HOSTILE
                {
                    hostile = Some(guid);
                }
                hostile.is_some()
            })
            .await
            .context("the tempspawned hostile Boar should appear")?;
            let hostile = hostile.context("the hostile create carries a guid")?;

            // The master designates the boar; the leader bot is told to mark it with skull.
            send(
                &mut h.stream,
                &mut h.crypto,
                opcode::CMSG_SET_SELECTION,
                &client::set_selection(hostile),
            )
            .await?;
            h.whisper("mark skull").await?;

            // THE TEST: the bot's mark fans out to the group. The master receives MSG_RAID_TARGET_UPDATE
            // assigning a marker to the boar — the packet a marker UI redraws from.
            recv_until(&mut h.stream, &mut h.crypto, |m| {
            matches!(m, ServerPacket::RaidTargetSet { guid, .. } if *guid == hostile)
        })
        .await
        .context(
            "the master should receive the bot's raid mark on the boar (MSG_RAID_TARGET_UPDATE)",
        )?;
            Ok(())
        }
        .await;

    h.teardown().await?;
    outcome
}

/// Warrior-tank re-engagement across fights (Bug 1 lock), drive+observe: a coordinator-assigned tank
/// that finishes a COMMANDED fight must re-engage on its own for the NEXT one — assisting the master's
/// target — instead of sitting inert. Regression guard for the orphaned-command wedge: a finished
/// `.attack`'s `forced_intention` kept `command_owns_focus` true forever, so `bot::policy` short-
/// circuited and never ran its assist / re-acquire path — the tank ignored the whole next fight
/// (watched live: planted, `combat=true`, target `0`, the master's 42-HP boar untouched for the entire
/// OOC-combat window, then it just drifted back to follow).
///
/// Fight 1 (commanded): the master designates a boar and whispers `attack`; the tank closes and kills
/// it — proving sustained auto-attack + rotation. Fight 2 (assist, NO command): the master merely
/// SELECTS a fresh boar ~18yd off; the tank must acquire it, path to it, and kill it on its own. The
/// GM master never swings, so a dead boar is unambiguously the tank's kill.
#[cfg(all(feature = "playerbots", feature = "inspect"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose); tank re-engage drive+observe e2e"]
#[expect(clippy::too_many_lines)]
async fn warrior_tank_reengages_after_commanded_kill() -> Result<()> {
    const HOSTILE: u32 = 2809; // level-1 Boar, hostile to all players

    // Helpers defined before the first statement (clippy::items_after_statements).
    /// Spawn a hostile boar at the master's feet (timed summon — despawns itself) and return its guid.
    async fn spawn_boar(h: &mut DriveHarness) -> Result<u64> {
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_MESSAGECHAT,
            &client::messagechat(
                u32::from(wire::messages::CHAT_MSG_SAY),
                LANG_COMMON,
                &format!(".npc tempspawn {HOSTILE} 300"),
            ),
        )
        .await?;
        let mut boar = None;
        recv_until(&mut h.stream, &mut h.crypto, |m| {
            if let ServerPacket::UpdateObject { objects: update } = m
                && is_creature_create(update)
                && let Some(guid) = object_guid(update)
                && shared::ObjectGuid::from_raw(guid).entry() == HOSTILE
            {
                boar = Some(guid);
            }
            boar.is_some()
        })
        .await
        .context("the tempspawned hostile boar should appear")?;
        boar.context("the boar create carries a guid")
    }

    /// Watch the tank fight `mob` to death: it must acquire it as its target (`engaged`) and drop it to
    /// 0 HP within the window. A surviving mob means the tank sat inert (the wedge) — the failure
    /// carries the last snapshot so a regression is legible.
    async fn fight_to_death(h: &DriveHarness, mob: u64, what: &str) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(35);
        let mut engaged = false;
        let mut last = String::new();
        loop {
            let bot = h.bot().await?;
            if bot.target == mob {
                engaged = true;
            }
            match h.entity(mob).await {
                Some(m) => {
                    last = format!(
                        "bot=({:.1},{:.1}) tgt=0x{:X} combat={} engaged={engaged} | mob hp={} alive={} dist={:.1}",
                        bot.x,
                        bot.y,
                        bot.target,
                        bot.in_combat,
                        m.health,
                        m.alive,
                        dist2(bot.x, bot.y, m.x, m.y).sqrt()
                    );
                    if !m.alive {
                        anyhow::ensure!(
                            engaged,
                            "the mob died but the tank never targeted it ({last})"
                        );
                        return Ok(());
                    }
                }
                None if engaged => return Ok(()), // targeted, then gone → killed + corpse decayed
                None => {}
            }
            anyhow::ensure!(
                tokio::time::Instant::now() < deadline,
                "the tank never {what} (last: {last})"
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    let mut h = DriveHarness::setup(true).await?;

    let outcome: Result<()> = async {
        let bot0 = h.bot().await?;

        // ── Fight 1: commanded. Boar ~15yd off; the master designates it and whispers `attack`. ──
        h.move_master_to(bot0.x, bot0.y + 15.0, bot0.z).await?;
        let boar1 = spawn_boar(&mut h).await?;
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_SET_SELECTION,
            &client::set_selection(boar1),
        )
        .await?;
        h.whisper("attack").await?;
        fight_to_death(&h, boar1, "closed and killed the commanded boar")
            .await
            .context("fight 1 (commanded): the tank should close on and kill its ordered target")?;

        // ── Fight 2: ASSIST, no command. The master walks off and spawns a fresh boar. ──
        let after1 = h.bot().await?;
        h.move_master_to(after1.x, after1.y + 18.0, after1.z)
            .await?;
        let boar2 = spawn_boar(&mut h).await?;

        // The master designates the boar AND actually swings at it, so it is genuinely in combat with
        // it — a real engagement the grouped tank must join on its own. (Assist deliberately requires
        // a real fight, not a bare selection: the "bots attack everything I target" rule is pinned
        // deterministically by the `policy` unit tests, where a hostile spawn can't drag the world
        // into a real fight the way it does here.) A finished command that left `forced_intention`
        // orphaned would pin `command_owns_focus`, the policy would never run its assist path, and
        // the tank would sit inert through this whole fight — that is the Bug-1 regression.
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_SET_SELECTION,
            &client::set_selection(boar2),
        )
        .await?;
        send(
            &mut h.stream,
            &mut h.crypto,
            opcode::CMSG_ATTACKSWING,
            &client::attack_swing(boar2),
        )
        .await?;
        fight_to_death(
            &h,
            boar2,
            "joined the master's fight and killed the boar unprompted",
        )
        .await
        .context(
            "fight 2 (assist): once the master is actually fighting, the tank must join in on its \
                 own — a survivor means the finished command left it wedged/inert",
        )?;
        Ok(())
    }
    .await;

    h.teardown().await?;
    outcome
}

/// Reading a note, over the real socket, exactly as the client does it.
///
/// This is the coverage whose absence let support #11 and #111 survive two rounds of triage. Every
/// existing test of this feature stops short of the wire: `world.rs` pins `read_item` against an
/// in-process `Map`, and `query.rs` walks a `page_text_responses` body it built itself. Both were
/// green the whole time the feature was broken, because the packet never reached either of them —
/// the 12-byte `CMSG_PAGE_TEXT_QUERY` the client sends for an *item* failed the typed crate's
/// `body_size == 4` assertion and was dropped as unparsable before dispatch.
///
/// So the page query here is hand-built raw bytes in the client's layout, not the typed struct.
/// Sending the typed struct would emit the 4-byte form and re-create the same self-consistent blind
/// spot the unit tests already had.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp:422 `WorldSession::HandleReadItemOpcode` →
/// classic/src/game/Entities/QueryHandler.cpp:375 `WorldSession::HandlePageTextQueryOpcode`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Postgres + MANGOS_DATA_DIR (docker-compose)"]
async fn a_readable_note_opens_over_the_wire() -> Result<()> {
    let pool = connect_and_migrate().await?;
    let suffix = unique_suffix()?;
    let user = format!("RDN{}", suffix % 1_000_000);
    let name = letters_name(suffix);
    let key: [u8; 40] = std::array::from_fn(|i| u8::try_from(i * 11 + 5).unwrap_or(0));
    seed_gm_account(&pool, &user, &key).await?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (world, dbc) = spawn_test_world(&pool);
    let server_pool = pool.clone();
    let server = tokio::spawn(async move {
        server::serve(
            listener,
            server_pool,
            dbc,
            world,
            std::sync::Arc::new(world_core::config::ServerConfig::default()),
        )
        .await
    });

    let outcome = run_readable_note(port, &user, &name, &key).await;

    server.abort();
    cleanup(&pool, &user, &name).await?;
    outcome
}

/// Sends an arbitrary opcode as a raw encrypted client frame, body bytes verbatim. The counterpart
/// of [`recv_raw_until`] on the outbound side, for the layouts the typed writer cannot express.
async fn send_raw_client(
    stream: &mut TcpStream,
    crypto: &mut HeaderCrypto,
    opcode: u32,
    body: &[u8],
) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    // The client header's size field covers the 4-byte opcode plus the body.
    let size = u16::try_from(body.len() + 4).context("the body fits a frame")?;
    let header = crypto.encrypter().encrypt_client_header(size, opcode);
    stream.write_all(&header).await?;
    stream.write_all(body).await?;
    Ok(())
}

async fn run_readable_note(port: u16, user: &str, name: &str, key: &[u8; 40]) -> Result<()> {
    use wire::opcodes::{SMSG_PAGE_TEXT_QUERY_RESPONSE, SMSG_READ_ITEM_OK};

    /// Verdant Note — the druid letter from the ticket's reproduction, `pagetext` 2458, with
    /// `allowableclass`/`allowablerace` open to every character so a human warrior may read it.
    const VERDANT_NOTE: u32 = 9581;
    /// Its page: Gart Mistrunner's letter. One page, `next_page` 0.
    const VERDANT_NOTE_PAGE: u32 = 2458;
    /// `CMSG_READ_ITEM`. upstream: classic/src/game/Server/Opcodes.h:211.
    const CMSG_READ_ITEM_OP: u32 = 0x00AD;
    /// `CMSG_PAGE_TEXT_QUERY`. upstream: classic/src/game/Server/Opcodes.h:128.
    const CMSG_PAGE_TEXT_QUERY_OP: u32 = 0x005A;

    let (mut stream, mut crypto, _player) = login_in_world(port, user, name, key).await?;
    say(
        &mut stream,
        &mut crypto,
        &format!(".additem {VERDANT_NOTE}"),
    )
    .await?;
    tokio::time::sleep(Duration::from_millis(900)).await;

    // A fresh character's backpack already holds starting items, so the note's slot is not fixed.
    // Ask every backpack slot to be read: only a slot holding an item with `page_text != 0` answers
    // `SMSG_READ_ITEM_OK`, the rest answer an inventory failure this test ignores. The one OK is
    // both the assertion for step one and the source of the guid step two needs.
    for slot in 23..=38_u8 {
        send_raw_client(&mut stream, &mut crypto, CMSG_READ_ITEM_OP, &[255_u8, slot]).await?;
    }
    let ok = recv_raw_until(&mut stream, &mut crypto, |opcode, _| {
        opcode == SMSG_READ_ITEM_OK
    })
    .await
    .context(
        "no SMSG_READ_ITEM_OK for a readable note — the server never accepted CMSG_READ_ITEM",
    )?;
    anyhow::ensure!(
        ok.len() == 8,
        "SMSG_READ_ITEM_OK carries the item's full 8-byte guid, got {} bytes",
        ok.len()
    );
    let item_guid = u64::from_le_bytes(ok.as_slice().try_into().expect("checked 8 bytes"));
    anyhow::ensure!(item_guid != 0, "the ok names a real item");

    // The client's real page query: the page id followed by the source item's guid. Twelve bytes,
    // hand-built — this is the frame the typed crate rejects and the whole reason for this test.
    let mut body = VERDANT_NOTE_PAGE.to_le_bytes().to_vec();
    body.extend_from_slice(&item_guid.to_le_bytes());
    anyhow::ensure!(body.len() == 12, "pageID plus an 8-byte object guid");
    send_raw_client(&mut stream, &mut crypto, CMSG_PAGE_TEXT_QUERY_OP, &body).await?;

    let page = recv_raw_until(&mut stream, &mut crypto, |opcode, _| {
        opcode == SMSG_PAGE_TEXT_QUERY_RESPONSE
    })
    .await
    .context(
        "no SMSG_PAGE_TEXT_QUERY_RESPONSE — the 12-byte page query the client actually sends was \
         dropped before dispatch (support #11, #111)",
    )?;

    // Walk the body the way the client reads it: u32 page id, NUL-terminated text, u32 next page.
    // Every step is fallible so a short or misaligned body reports WHERE it broke, rather than
    // panicking the runner — the point of the walk is that the tail lands where the client looks.
    let echoed = page
        .get(0..4)
        .and_then(|word| <[u8; 4]>::try_from(word).ok())
        .map(u32::from_le_bytes)
        .context("the response opens with a page id")?;
    anyhow::ensure!(
        echoed == VERDANT_NOTE_PAGE,
        "the response echoes the REQUESTED page, got {echoed}"
    );
    let tail = page.get(4..).context("the response carries a body")?;
    let len = tail
        .iter()
        .position(|&byte| byte == 0)
        .context("the page text is NUL-terminated")?;
    let text = tail
        .get(..len)
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .context("the page text is UTF-8")?;
    anyhow::ensure!(
        text.contains("Gart Mistrunner"),
        "page {VERDANT_NOTE_PAGE} is the druid letter, got {text:?}"
    );
    let next = tail
        .get(len + 1..len + 5)
        .and_then(|word| <[u8; 4]>::try_from(word).ok())
        .map(u32::from_le_bytes)
        .context("the trailing next-page word")?;
    anyhow::ensure!(next == 0, "Verdant Note is a single page, got next {next}");
    anyhow::ensure!(
        tail.len() == len + 5,
        "the walk consumes the body exactly: {} bytes left",
        tail.len() - (len + 5)
    );
    Ok(())
}
