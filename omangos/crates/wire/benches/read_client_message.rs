//! The inbound frame read, benchmarked on the three shapes the migration moves between.
//!
//! `read_client_message` runs once per client packet per session, so it is the one path the
//! wire-own-protocol migration must not make slower. The three cases here are the migration's
//! before/after pair plus the outbound side:
//!
//! - **migrated** (`MSG_MOVE_HEARTBEAT`): parsed by this crate straight off the body slice. This
//!   is what every opcode looks like once its family leaves the `Legacy` arm.
//! - **legacy** (`CMSG_NAME_QUERY`): still on the typed crate's reader, which means
//!   `read_client_message` rebuilds a **second** complete frame `Vec` (`6 + body.len()`, memcpy)
//!   and re-parses it. Migrating an opcode deletes that allocation and copy, so `legacy` should
//!   always be the slower of the two — if it ever is not, the assumption behind the migration is
//!   wrong and the plan needs revisiting.
//! - **build** (`SMSG_MONSTER_MOVE`): a representative outbound body builder, so a regression in
//!   the writers shows up too.
//!
//! Record the numbers before Phase 1 reshapes the seam, and re-run per opcode-family batch.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use wire::server::monster_move;
use wow_srp::normalized_string::NormalizedString;
use wow_srp::vanilla_header::{HeaderCrypto, ProofSeed};

/// A keyed client/server header-cipher pair over one shared session key, so the bench can encrypt
/// a frame exactly as the real client does and read it back through the server's decrypter.
///
/// Mirrors `keyed_header_ciphers` in the crate's test module; the two cannot be shared because
/// that one lives behind `#[cfg(test)]`.
fn keyed_header_ciphers() -> (HeaderCrypto, HeaderCrypto) {
    let session_key = [0x5A_u8; 40];
    let username = NormalizedString::new("TESTER").expect("an ASCII name normalizes");
    let server_seed = ProofSeed::new();
    let server_seed_value = server_seed.seed();
    let client_seed = ProofSeed::new();
    let client_seed_value = client_seed.seed();
    let (client_proof, client) =
        client_seed.into_client_header_crypto(&username, session_key, server_seed_value);
    let server = server_seed
        .into_server_header_crypto(&username, session_key, client_proof, client_seed_value)
        .expect("both halves derive the same proof from one session key");
    (client, server)
}

/// A `MovementInfo` body with no conditional tails — flags, timestamp, position, orientation,
/// `fallTime`. The shape the heartbeat carries while a player runs on flat ground.
fn movement_body() -> Vec<u8> {
    let mut body = Vec::with_capacity(32);
    body.extend_from_slice(&wire::MOVEFLAG_FORWARD.to_le_bytes());
    body.extend_from_slice(&1_234_567_u32.to_le_bytes()); // timestamp
    body.extend_from_slice(&(-8949.95_f32).to_le_bytes()); // x
    body.extend_from_slice(&(-132.49_f32).to_le_bytes()); // y
    body.extend_from_slice(&83.53_f32.to_le_bytes()); // z
    body.extend_from_slice(&2.1_f32.to_le_bytes()); // orientation
    body.extend_from_slice(&0_u32.to_le_bytes()); // fallTime
    body
}

/// Encrypts `body` under `client` into a full 6-byte-header frame, exactly as the client sends it.
fn frame(client: &mut HeaderCrypto, opcode: u32, body: &[u8]) -> Vec<u8> {
    let size = u16::try_from(body.len() + 4).expect("bench bodies are small");
    let header = client.encrypt_client_header(size, opcode);
    let mut out = Vec::with_capacity(6 + body.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(body);
    out
}

fn read_client_message(c: &mut Criterion) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime always builds");

    let mut group = c.benchmark_group("read_client_message");

    // MSG_MOVE_HEARTBEAT (0x00EE) — already migrated: parsed off the body slice, no re-frame.
    group.bench_function("migrated/move_heartbeat", |b| {
        b.iter_batched(
            || {
                let (mut client, server) = keyed_header_ciphers();
                (frame(&mut client, 0x00EE, &movement_body()), server)
            },
            |(bytes, mut server)| {
                runtime.block_on(async {
                    let message = wire::read_client_message(
                        &mut bytes.as_slice(),
                        black_box(server.decrypter()),
                    )
                    .await
                    .expect("the heartbeat frame parses");
                    black_box(message);
                });
            },
            criterion::BatchSize::SmallInput,
        );
    });

    // CMSG_NAME_QUERY (0x0050) — still legacy: rebuilds a second frame Vec for the typed reader.
    group.bench_function("legacy/name_query", |b| {
        b.iter_batched(
            || {
                let (mut client, server) = keyed_header_ciphers();
                let body = 0x0000_0000_0000_002A_u64.to_le_bytes().to_vec();
                (frame(&mut client, 0x0050, &body), server)
            },
            |(bytes, mut server)| {
                runtime.block_on(async {
                    let message = wire::read_client_message(
                        &mut bytes.as_slice(),
                        black_box(server.decrypter()),
                    )
                    .await
                    .expect("the name-query frame parses");
                    black_box(message);
                });
            },
            criterion::BatchSize::SmallInput,
        );
    });

    group.finish();

    // The outbound side: a representative body builder, so a writer regression is visible too.
    c.bench_function("build/monster_move_linear", |b| {
        b.iter(|| {
            let body = monster_move::linear_body(
                black_box(0x2A),
                black_box(7),
                black_box(1_500),
                black_box(&[
                    (-8949.95, -132.49, 83.53),
                    (-8940.0, -130.0, 83.0),
                    (-8930.0, -128.0, 82.5),
                ]),
                black_box(monster_move::MonsterMoveFacing::None),
            );
            black_box(body);
        });
    });
}

criterion_group!(benches, read_client_message);
criterion_main!(benches);
