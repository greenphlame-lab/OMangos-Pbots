# cinematic__Cinematic | baseline 2137d99 | PARITY

---
area: cinematic
slice: race intro cinematic — SMSG_TRIGGER_CINEMATIC + CMSG_NEXT_CINEMATIC_CAMERA / CMSG_COMPLETE_CINEMATIC handlers
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: PARITY
---

# Summary
The implemented surface of the race-intro cinematic is a faithful port of the
C++ oracle. The per-race CinematicSequenceId is read from the ChrRaces DBC
`CinematicSequence` column (not hardcoded), `SMSG_TRIGGER_CINEMATIC` carries the
correct single u32 with the correct opcode (0x0FA), the trigger fires only on
first login gated by a persisted `cinematic` flag (migration 0033, defaulting to
0), and the two inbound CMSG handlers are honoured as read-and-acknowledge with
no desync. The server-side `CinematicMgr` camera-path follow is genuinely
data-blocked — there is no `CinematicSequences`/`CinematicCamera` DBC load and no
M2 fly-by-camera extraction anywhere in the tree — which exactly matches the
KNOWN partial-port note. No divergences found in the implemented surface.

# Findings
(none)

# Acknowledged divergences / data-block confirmation

## Server-side camera-path follow is genuinely data-blocked (note, not a finding)
- C++: `Cinematics/CinematicMgr.cpp` (`BeginCinematic`/`UpdateCinematicLocation`/
  `EndCinematic`); `Player::SendCinematicStart` (Player.cpp:6196-6208) also looks
  up `sCinematicSequencesStore` and calls
  `SetActiveCinematicCamera(sequence->cinematicCamera)`, then
  `HandleNextCinematicCamera`→`StartCinematic`→`BeginCinematic` drives a summoned
  `VISUAL_WAYPOINT` creature along the `sFlyByCameraStore` path.
- Rust: the trigger is sent (world.rs:30920-30927) but no camera follow exists.
  Confirmed absent: no `FlyByCamera`/`CinematicCamera`/`CinematicSequences` store
  in crates/dbc/src/lib.rs, no M2 cinematic-camera extraction anywhere
  (`rg FlyByCamera|CinematicCamera|CameraPath crates/ bin/` returns nothing).
- Difference: the client plays the movie from its own data, identical to what the
  player observes; only the server's camera anti-cheat tracking is absent. This is
  the KNOWN data-block, not a divergence.

## CMSG handlers as read-and-acknowledge (idiom, fine)
- C++: `HandleCompleteCinematic`→`StopCinematic`, `HandleNextCinematicCamera`→
  `StartCinematic` (MiscHandler.cpp:891-903; Player.cpp:20680-20697). Both read no
  payload (`WorldPacket& /*recv_data*/`); their only effect is begin/end of the
  data-blocked camera follow.
- Rust: server.rs:2418-2423 routes both opcodes to a no-op early-return with an
  explanatory comment tagging the upstream handlers. Because the only behaviour
  they drive (BeginCinematic/EndCinematic) is data-blocked, the no-op is the
  correct degraded behaviour with no observable desync — the typed-crate opcodes
  are unit structs (no payload to consume), matching the unused `recv_data`.

# Verified parity points
- Per-race id from DBC: `race_cinematic` (dbc/src/lib.rs:1210-1214) reads
  `ChrRaces` row `cinematic_sequence.id` = column 16 (`m_cinematicSequenceID`),
  matching `ChrRacesEntry::CinematicSequence` (DBCStructure.h:198; fmt
  `ChrRacesEntryfmt` DBCfmt.h:29). Not hardcoded.
- Payload: `SendCinematicStart` writes a single `uint32` (Player.cpp:6198-6200);
  Rust sends `sequence.to_le_bytes()` as the body (world.rs:30922-30926). One u32,
  little-endian — match.
- Opcode value: C++ `SMSG_TRIGGER_CINEMATIC = 0x0FA` (Opcodes.h:288); Rust
  `raw::SMSG_TRIGGER_CINEMATIC = 0x00FA` (raw.rs:20). Match. CMSG 0x0FB/0x0FC
  routed by the typed crate.
- First-login gating: C++ `if (!getCinematic()) { setCinematic(1); ... }`
  (CharacterHandler.cpp:816-822). Rust checks `player.cinematic_shown`
  (world.rs:30917), sets it true (30929), and persists via
  `save_cinematic_shown` → `UPDATE ... SET cinematic = 1` (entities.rs:2729-2735).
  Loaded back as `row.cinematic != 0` (entities.rs:2019); column defaults to 0 at
  creation (migration 0033). Fires exactly once across sessions — match.
- Call site/ordering: invoked in the login add-to-map sequence after initial
  packets (world.rs:37580), matching C++ placement after
  `SendInitialPacketsBeforeAddToMap` in `HandlePlayerLogin`
  (CharacterHandler.cpp:813-822).

# Deferred (tracked)
- Server-side CinematicMgr camera-path follow: data-blocked on unextracted client
  M2 cinematic-camera data / CinematicSequences+CinematicCamera DBCs, per the
  UPSTREAM_SYNC.md KNOWN note. Not a finding.

# Ledger & tag discrepancies
- Minor doc-comment paste artifact (not a code issue): the doc block for
  `maybe_play_intro_cinematic` (world.rs:30904-30912) opens with two lines that
  belong to `use_camera` ("Uses a cinematic-camera object… → `SendCinematicStart`
  +") before the correct race-intro description begins mid-block. The provenance
  tag itself is correct (`HandlePlayerLogin`'s
  `SendCinematicStart(race->CinematicSequence)`); only the leading prose is
  mis-spliced. Cosmetic; feeds a doc tidy, not a code fix.
- Otherwise the provenance tags point at the right C++ symbols and the ledger's
  partial-port scope matches reality.

# Out of scope
- Eluna `SendCinematicStart` Lua bindings, PlayerBots cinematic use — Do-NOT-port.

# Coverage
- C++ symbols in slice: SendCinematicStart, HandleCompleteCinematic,
  HandleNextCinematicCamera, StartCinematic/StopCinematic, the HandlePlayerLogin
  first-login gate, ChrRacesEntry::CinematicSequence (6 mapped via tags + DBC
  lookup; CinematicMgr begin/update/end = data-blocked, confirmed absent).
- Delegated (wow_world_messages): CMSG_NEXT_CINEMATIC_CAMERA /
  CMSG_COMPLETE_CINEMATIC opcode framing — payload-less, no golden test needed;
  SMSG_TRIGGER_CINEMATIC hand-sent via raw lane (typed crate models the id as a
  closed enum), opcode+payload verified by inspection against Opcodes.h and
  SendCinematicStart.
- Tests run: none specified (TEST_CMD absent).
