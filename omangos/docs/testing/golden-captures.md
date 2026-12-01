# Golden packet-capture testing

The faithful port is verified against the C++ reference server's actual wire output. The mechanism:
capture a scenario once from the reference, store it as a fixture, then replay it against the Rust
server and assert byte-for-byte parity (ignoring volatile fields). The `golden` crate
(`crates/golden`) is the storage-and-comparison core; the capture and replay *drivers* live with the
server they target (realmd first), because they need running processes.

## Fixture format

One frame per line: a direction token (`c2s` = client→server, `s2c` = server→client) followed by
space-separated bytes, each a two-hex-digit pair or `??` for a **volatile** byte that must not be
compared. Blank lines and `#` comments are ignored. Fixtures are committed as `.txt` so they diff
cleanly in review (e.g. `crates/<server-bin>/tests/golden/<scenario>.txt`).

```text
# logon challenge
c2s 00 03 1f 00 57 6f 57 00 ...
# server picks a random ephemeral B and salt; mask the volatile parts:
s2c 00 00 ?? ?? ?? ?? ...
```

### What to mask (`??`)

Anything the server derives from randomness or wall-clock time, since two runs legitimately differ:

- SRP6 server public key `B`, the server proof `M2`, and any derived session key on the wire.
- Timestamps / uptime / "now" fields.
- Freshly-allocated `ObjectGuid` counters and other RNG-seeded values.

Everything else is deterministic and **must** match exactly.

## Capturing from the reference

1. Run the C++ reference server (`../mangos-classic`) with packet
   logging enabled (`Server/PacketLog.cpp`), or sniff the loopback exchange.
2. Drive the scenario with the retail 1.12.1 client (e.g. log in).
3. Convert the logged frames to the fixture format, replacing volatile fields with `??`.

## Replaying against the Rust server (added per server, from M1)

A small driver — a `#[tokio::test]` next to the server binary — does:

1. Start the Rust server against a scratch database seeded to match the capture.
2. For each frame in fixture order: send `c2s` frames to the server; read the server's `s2c` frames
   into [`golden::ActualFrame`]s.
3. Call [`golden::Capture::compare`]; a mismatch fails the test with the exact frame/offset and the
   expected vs actual byte.

```rust
let golden = golden::Capture::parse(include_str!("golden/logon_challenge.txt"))?;
let actual = replay_against_realmd(&golden).await?; // server-specific driver
golden.compare(&actual)?;
```
