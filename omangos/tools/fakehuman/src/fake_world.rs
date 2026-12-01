//! End to end over a real loopback socket, no OMaNGOS needed: a scripted fake world server takes a
//! [`Human`] through the handshake, the character list, the world entry, a walk, a teleport, a
//! turn-and-walk and the logout, and every client packet is checked the way a server reads it.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

use benilla_protocol::messages::{self, opcode};
use benilla_srp::SESSION_KEY_LENGTH;
use benilla_srp::vanilla_header::HeaderCrypto;

use crate::human::Human;
use crate::path::{self, Pos};
use crate::session::{self, CharacterChoice};

const SESSION_KEY: [u8; SESSION_KEY_LENGTH] = [7u8; SESSION_KEY_LENGTH];
const ME: u64 = 0x2a;
const SPAWN: Pos = [-8949.95, -132.493, 83.5312];
/// The spawn facing the create block carries.
const SPAWN_FACING: f32 = 2.0;
const TELEPORT_TO: Pos = [100.0, 200.0, 50.0];
const TELEPORT_FACING: f32 = 0.25;
const FORWARD: u32 = 0x1;

/// A unit create block as vmangos writes one (benilla's `update_object_fixture_decodes`), re-keyed
/// to our guid (`01 2a`) and object type 4 (player): LIVING at `SPAWN`, facing 2.0, run 7.0.
const PLAYER_CREATE_BLOCK: &str = "03012a04200000000000000000cdd70bc6357e04c3f90fa74200000040000000000000803f0000e040000090400000000000000000db0f4940051700000000000000000000000000000008000000aa00000000000000090000000000c03f32000000";

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| {
            s.get(i..i + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .expect("valid hex fixture")
        })
        .collect()
}

/// One client packet as the fake server read it.
#[derive(Debug, Clone)]
struct Seen {
    opcode: u16,
    body: Vec<u8>,
}

/// A `MovementInfo`'s head: flags, time, position, facing (no tails: we send none).
fn movement_of(body: &[u8]) -> (u32, Pos, f32) {
    let word = |at: usize| {
        let bytes: [u8; 4] = body
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .expect("a full MovementInfo");
        bytes
    };
    let f = |at: usize| f32::from_le_bytes(word(at));
    (u32::from_le_bytes(word(0)), [f(8), f(12), f(16)], f(20))
}

struct FakeWorld {
    stream: TcpStream,
    crypto: HeaderCrypto,
}

impl FakeWorld {
    fn send_plain(stream: &mut TcpStream, op: u16, body: &[u8]) {
        let size = u16::try_from(body.len() + 2)
            .expect("small packet")
            .to_be_bytes();
        let o = op.to_le_bytes();
        stream
            .write_all(&[size[0], size[1], o[0], o[1]])
            .expect("server write");
        stream.write_all(body).expect("server write");
    }

    fn send(&mut self, op: u16, body: &[u8]) {
        let size = u16::try_from(body.len() + 2)
            .expect("small packet")
            .to_be_bytes();
        let o = op.to_le_bytes();
        let mut header = [size[0], size[1], o[0], o[1]];
        self.crypto.encrypter().encrypt(&mut header);
        self.stream.write_all(&header).expect("server write");
        self.stream.write_all(body).expect("server write");
    }

    /// The next client packet, or `None` once the client closed the socket.
    fn recv(&mut self) -> Option<Seen> {
        let mut header = [0u8; 6];
        self.stream.read_exact(&mut header).ok()?;
        self.crypto.decrypter().decrypt(&mut header);
        let size = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let mut body = vec![0u8; size.saturating_sub(4)];
        self.stream.read_exact(&mut body).ok()?;
        Some(Seen {
            opcode: u16::from_le_bytes([header[2], header[3]]),
            body,
        })
    }

    fn char_enum_body() -> Vec<u8> {
        let mut body = vec![1u8];
        body.extend_from_slice(&ME.to_le_bytes());
        body.extend_from_slice(b"Fakehuman\0");
        // race, class, gender, skin, face, hair style, hair colour, facial hair, level
        body.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 0, 1]);
        body.extend_from_slice(&12u32.to_le_bytes()); // zone: Elwynn Forest
        body.extend_from_slice(&0u32.to_le_bytes()); // map
        for v in SPAWN {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&0u32.to_le_bytes()); // guild
        body.extend_from_slice(&0u32.to_le_bytes()); // flags
        body.push(0); // first login
        body.extend_from_slice(&[0u8; 12]); // pet display, level, family
        body.extend_from_slice(&[0u8; 20 * 5]); // 19 equipment slots + the first bag
        body
    }

    fn enter_world(&mut self) {
        let mut verify = 0u32.to_le_bytes().to_vec();
        for v in SPAWN {
            verify.extend_from_slice(&v.to_le_bytes());
        }
        verify.extend_from_slice(&SPAWN_FACING.to_le_bytes());
        self.send(opcode::SMSG_LOGIN_VERIFY_WORLD, &verify);
        let mut update = 1u32.to_le_bytes().to_vec();
        update.push(0); // no transport
        update.extend_from_slice(&hex(PLAYER_CREATE_BLOCK));
        self.send(opcode::SMSG_UPDATE_OBJECT, &update);
    }

    fn teleport(&mut self) {
        let mut body = Vec::new();
        benilla_protocol::wire::write_packed_guid(ME, &mut body).expect("in-memory write");
        body.extend_from_slice(&9u32.to_le_bytes()); // counter
        body.extend_from_slice(&0u32.to_le_bytes()); // flags
        body.extend_from_slice(&1u32.to_le_bytes()); // time
        for v in TELEPORT_TO {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&TELEPORT_FACING.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes()); // fall time
        self.send(opcode::MSG_MOVE_TELEPORT_ACK, &body);
    }

    /// Serve one client until it hangs up, answering what a world server answers, and return
    /// every packet it sent after the handshake.
    fn serve(listener: &TcpListener) -> Vec<Seen> {
        let (mut stream, _peer) = listener.accept().expect("the client connects");
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .expect("read timeout");
        Self::send_plain(
            &mut stream,
            opcode::SMSG_AUTH_CHALLENGE,
            &0xDEAD_BEEFu32.to_le_bytes(),
        );
        // CMSG_AUTH_SESSION is sent before the cipher: a plain 6-byte header.
        let mut header = [0u8; 6];
        stream.read_exact(&mut header).expect("auth session header");
        let size = usize::from(u16::from_be_bytes([header[0], header[1]]));
        let mut auth = vec![0u8; size - 4];
        stream.read_exact(&mut auth).expect("auth session body");
        let mut world = Self {
            stream,
            crypto: HeaderCrypto::from_session_key(SESSION_KEY),
        };
        world.send(opcode::SMSG_AUTH_RESPONSE, &[messages::AUTH_OK]);
        let mut seen = Vec::new();
        let mut stops = 0;
        while let Some(packet) = world.recv() {
            match packet.opcode {
                opcode::CMSG_CHAR_ENUM => {
                    world.send(opcode::SMSG_CHAR_ENUM, &Self::char_enum_body());
                }
                opcode::CMSG_PLAYER_LOGIN => world.enter_world(),
                opcode::MSG_MOVE_STOP => {
                    stops += 1;
                    if stops == 1 {
                        world.teleport();
                    }
                }
                opcode::CMSG_LOGOUT_REQUEST => {
                    // Accepted, instant (a GM / resting character), then complete.
                    world.send(opcode::SMSG_LOGOUT_RESPONSE, &[0, 0, 0, 0, 1]);
                    world.send(opcode::SMSG_LOGOUT_COMPLETE, &[]);
                }
                _ => {}
            }
            seen.push(packet);
        }
        seen
    }
}

fn spawn_fake_world() -> (String, JoinHandle<Vec<Seen>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let address = listener.local_addr().expect("bound").to_string();
    let server = std::thread::Builder::new()
        .name("fake-world".to_owned())
        .spawn(move || FakeWorld::serve(&listener))
        .expect("spawn the fake world");
    (address, server)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_human_logs_in_walks_teleports_turns_and_logs_out_like_a_client() {
    let (address, server) = spawn_fake_world();
    let entering = tokio::task::spawn_blocking(move || {
        session::enter_world_with_key(
            &address,
            "one",
            SESSION_KEY,
            &CharacterChoice::Existing("fakehuman".to_owned()),
        )
    })
    .await
    .expect("the login task runs")
    .expect("the fake world lets us in");
    let human = Human::start(entering)
        .await
        .expect("our body enters the world");
    assert_eq!(human.guid(), ME);
    assert_eq!(human.name(), "Fakehuman");
    assert!(path::distance_3d(human.position(), SPAWN) < 1e-3);

    // 7 yards along the spawn facing, at the create block's 7 yd/s.
    let end = human.walk_forward(7.0).await.expect("the walk completes");
    let expected_end = path::ahead(SPAWN, SPAWN_FACING, 7.0);
    assert!(path::distance_3d(end, expected_end) < 1e-3, "{end:?}");

    // The fake world answers the stop with a teleport; we ack it and stand there.
    human
        .wait_for("the teleport", Duration::from_secs(5), |m| {
            m.teleports == 1 && path::distance_3d(m.position, TELEPORT_TO) < 1e-3
        })
        .await
        .expect("teleported");

    // A walk off our facing turns first.
    let target = [TELEPORT_TO[0] + 5.0, TELEPORT_TO[1], TELEPORT_TO[2]];
    let reached = human
        .move_to(target)
        .await
        .expect("the second walk completes");
    assert!(path::distance_3d(reached, target) < 1e-3, "{reached:?}");

    human
        .logout()
        .await
        .expect("the logout completes and closes the socket");
    let seen = server
        .join()
        .expect("the fake world ran to the client's hang-up");

    let ops: Vec<u16> = seen.iter().map(|p| p.opcode).collect();
    let index_of = |op: u16| {
        ops.iter()
            .position(|&o| o == op)
            .unwrap_or_else(|| panic!("the client never sent {op:#06x}: {ops:04x?}"))
    };
    // Character select, then the world entry, then the mover claim on our own create.
    assert!(index_of(opcode::CMSG_CHAR_ENUM) < index_of(opcode::CMSG_PLAYER_LOGIN));
    let claim = seen
        .iter()
        .find(|p| p.opcode == opcode::CMSG_SET_ACTIVE_MOVER)
        .expect("the mover is claimed");
    assert_eq!(claim.body, ME.to_le_bytes());

    // The first walk: START_FORWARD at the spawn, FORWARD heartbeats, STOP at the end without it.
    let moves: Vec<(u16, u32, Pos, f32)> = seen
        .iter()
        .filter(|p| {
            matches!(
                p.opcode,
                opcode::MSG_MOVE_START_FORWARD
                    | opcode::MSG_MOVE_HEARTBEAT
                    | opcode::MSG_MOVE_STOP
                    | opcode::MSG_MOVE_SET_FACING
            )
        })
        .map(|p| {
            let (flags, pos, facing) = movement_of(&p.body);
            (p.opcode, flags, pos, facing)
        })
        .collect();
    let first_stop = moves
        .iter()
        .position(|m| m.0 == opcode::MSG_MOVE_STOP)
        .expect("the first walk stops");
    let (first_walk, second_walk) = moves.split_at(first_stop + 1);
    let Some((start_op, start_flags, start_pos, start_facing)) = first_walk.first().copied() else {
        panic!("no movement sent");
    };
    assert_eq!(start_op, opcode::MSG_MOVE_START_FORWARD, "{first_walk:?}");
    assert_eq!(start_flags, FORWARD);
    assert!(path::distance_3d(start_pos, SPAWN) < 1e-3);
    assert!((start_facing - SPAWN_FACING).abs() < 1e-5, "no turn needed");
    let heartbeats: Vec<_> = first_walk
        .iter()
        .filter(|m| m.0 == opcode::MSG_MOVE_HEARTBEAT)
        .collect();
    assert!(
        !heartbeats.is_empty(),
        "a 1 s walk sends a heartbeat at 500 ms: {first_walk:?}"
    );
    for (_, flags, pos, _) in &heartbeats {
        assert_eq!(*flags, FORWARD);
        let along = path::distance_2d(*pos, SPAWN);
        assert!(along > 0.0 && along < 7.0, "a heartbeat mid-walk: {pos:?}");
    }
    let Some((_, stop_flags, stop_pos, _)) = first_walk.last().copied() else {
        panic!("no stop");
    };
    assert_eq!(stop_flags, 0, "the stop clears the move flags");
    assert!(path::distance_3d(stop_pos, expected_end) < 1e-3);

    // The teleport was acked with its counter, after that stop.
    let ack = seen
        .iter()
        .position(|p| p.opcode == opcode::MSG_MOVE_TELEPORT_ACK)
        .expect("the teleport is acked");
    assert_eq!(
        seen.get(ack).and_then(|p| p.body.get(8..12)),
        Some(&9u32.to_le_bytes()[..]),
        "full guid, then the server's counter"
    );

    // The second walk faces east first (we stood at 0.25 rad), then runs and stops at the target.
    let ops2: Vec<u16> = second_walk.iter().map(|m| m.0).collect();
    assert_eq!(
        ops2.first().copied(),
        Some(opcode::MSG_MOVE_SET_FACING),
        "{ops2:04x?}"
    );
    assert_eq!(ops2.get(1).copied(), Some(opcode::MSG_MOVE_START_FORWARD));
    assert_eq!(ops2.last().copied(), Some(opcode::MSG_MOVE_STOP));
    let turn = second_walk.first().map(|m| m.3).expect("the turn");
    assert!(turn.abs() < 1e-5, "facing +x: {turn}");

    // Logout last; the socket then closed (the server's read loop ended).
    assert_eq!(ops.last().copied(), Some(opcode::CMSG_LOGOUT_REQUEST));
}
