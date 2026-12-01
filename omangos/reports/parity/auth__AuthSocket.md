---
area: auth
slice: AuthSocket — logon challenge/proof, reconnect challenge/proof, realm list, result/error codes
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED (deep-check minors batch 2, 2026-10-21)
---

# Resolution summary (2026-06-15)
All 7 findings (4 major, 3 minor) implemented. `cargo nextest run -p auth -p realmd` → 12 passed,
1 skipped (DB-gated e2e); `cargo clippy -p auth -p realmd --all-targets -- -D warnings` clean.

Files changed (ALLOWED): `bin/realmd/src/server.rs`, new `crates/auth/src/reconnect.rs`, new
`crates/db/migrations/realmd/0002_bans.sql`.

SHARED-FILE EDITS REQUIRED (applied locally to verify, then reverted — dispatcher must apply):
1. `crates/auth/src/lib.rs`: add `mod reconnect;` and
   `pub use reconnect::{RECONNECT_DATA_LEN, ReconnectChallenge};` alongside the existing `srp` exports.
2. `crates/auth/Cargo.toml`: add to `[dependencies]`: `rand = "0.8"` and `sha1 = "0.10"`
   (both already in the lockfile transitively via wow_srp; versions match `sha-1 0.10`/`rand 0.8.6`).
   These power the reconnect proof SHA1 and the CSPRNG for the 16-byte server challenge — wow_srp does
   not expose `calculate_reconnect_proof` or an `SrpServer` constructor from a stored session key, so the
   one SHA1 is recomputed in `reconnect.rs` (same field order/algorithm as wow_srp).

No other dep/feature changes. `inet` columns are read/written as text (`host()` / `$N::inet`) because the
workspace sqlx build does not enable the `ipnetwork` feature; the new ban/lock queries use runtime
`sqlx::query`/`query_as` (UNCHECKED) since their columns/tables are not in the committed `.sqlx` offline
cache — a checked-macro pass can follow once the cache is regenerated against a live DB.

# Summary
The SRP6 math is correctly delegated to `wow_srp` and the happy-path challenge→proof→realm-list
sequence is faithful: field order/sizes for `B/g/N/salt`, M1 verification, M2, and the success result
codes all match the oracle, and the e2e test drives a real `wow_srp` client (vanilla + TBC) through the
full handshake. However, the port drops a substantial amount of the AuthSocket security surface that the
ledger marks `ported`: **reconnect challenge/proof is entirely absent** (the C++ command table entries
`CMD_AUTH_RECONNECT_CHALLENGE`/`_PROOF` have no Rust counterpart — a reconnect just drops the socket),
the **IP-ban / account-ban / IP-lock / failed-login-autoban checks are gone**, the **`crc_salt`
version-challenge constant is sent as zeros instead of the fixed 16-byte value**, the **realm-list
security-level filtering and per-account character counts are not implemented**, and there is **no
connection timeout**. None of these gaps is recorded in the ledger's KNOWN note, so they are untracked.
Most are major; the missing reconnect path and ban enforcement are the headline findings.

# Findings

## F1: Reconnect challenge/proof entirely unimplemented [severity: major]
- C++: AuthSocket.cpp:702-841 (`_HandleReconnectChallenge`, `_HandleReconnectProof`) + table rows
  224-225. On `CMD_AUTH_RECONNECT_CHALLENGE` the server loads the stored `sessionkey`, sends a 16-byte
  random `_reconnectProof` + the version challenge, then on `CMD_AUTH_RECONNECT_PROOF` verifies
  `SHA1(login | R1 | reconnectProof | K)` against `R2` and returns `AUTH_LOGON_SUCCESS`.
- Rust: MISSING. `handle_connection` (server.rs:101-118) only accepts `InitialMessage::Logon`; the
  comment at 102-103 states "reconnect (cached session key) is not supported yet". No tag
  `upstream:..._HandleReconnectChallenge/_HandleReconnectProof` exists anywhere.
- Difference: A client that already has a session key (e.g. bounced from the world server, or clicking
  "reconnect") sends opcode 0x02; the Rust realmd reads it as a non-logon initial message and silently
  drops the connection, forcing a full re-logon every time. Concretely: any world→realm handoff or
  transient disconnect that the retail client services via reconnect fails against this server.
- Suggested fix: Add reconnect-challenge/proof handlers using `wow_srp::vanilla_header`'s reconnect
  digest (already a dependency per the crate docs) and the stored `session_key`; wire opcodes 0x02/0x03.
- Resolution: New `crates/auth/src/reconnect.rs` (`ReconnectChallenge::generate`/`with_server_data`/
  `verify`) recomputes `SHA1(login | R1 | server_data | K)` (wow_srp keeps `calculate_reconnect_proof`
  private and has no `SrpServer`-from-session-key constructor). `handle_connection` now matches
  `InitialMessage::Reconnect` and runs `reconnect()` (server.rs `reconnect`, `send_reconnect_challenge`,
  `read_reconnect_proof`, `send_reconnect_success`); the 16 random bytes + version challenge go out on
  0x02 and the success on 0x03. `load_session_key` reads the stored `session_key`. Tag:
  `upstream: classic/src/realmd/AuthSocket.cpp (_HandleReconnectChallenge, _HandleReconnectProof)`.

## F2: No IP-ban, account-ban, IP-lock, or failed-login autoban enforcement [severity: major]
- C++: AuthSocket.cpp:410-417 (ip_banned → `AUTH_LOGON_FAILED_FAIL_NOACCESS`), 429-441 (account
  `locked` to IP → `AUTH_LOGON_FAILED_SUSPENDED`), 459-473 (account_banned → `_BANNED` permanent vs
  `_SUSPENDED` temporary), 657-693 (`WrongPass.MaxCount` failed-login counter → autoban account or IP).
- Rust: MISSING. `load_account` (server.rs:392-409) selects only `id, salt, password_verifier`. There
  is no ban/lock query and no failed-login increment; `save_session_key` (423-434) only *resets*
  `failed_logins = 0` on success but nothing ever increments it. The realm schema
  (0001_initial_schema.sql) has `locked` and `failed_logins` columns but no `ip_banned`/`account_banned`
  tables at all.
- Difference: A banned account or banned IP authenticates normally; an IP-locked account can log in from
  any address; brute-force password guessing is never throttled or autobanned. Distinct result codes
  (`_BANNED` 0x03, `_SUSPENDED` 0x0C, `_FAIL_NOACCESS` 0x0D) are never emitted.
- Suggested fix: Port the ban/lock/failed-login queries; add `ip_banned`/`account_banned` tables (or
  equivalent) to the realm schema; emit the matching result codes.
- Resolution: New migration `crates/db/migrations/realmd/0002_bans.sql` adds `realm.ip_banned` and
  `realm.account_banned` (modelled on cmangos's tables, Postgres idioms: `timestamptz`/`inet`) plus a
  `locked_ip` column on `realm.account`. server.rs `login` now: (a) `is_ip_banned` → `NoAccess` (0x0D)
  before the account lookup; (b) `account.locked && locked_ip != peer` → `Suspended` (0x0C); (c)
  `account_ban` → `Banned` (0x03) permanent vs `Suspended` (0x0C) temporary; (d) `record_failed_login`
  increments `failed_logins` and autobans the account/IP per the `WrongPass.*` policy. `LogonFailure`
  enum + generalized `send_challenge_failure` emit the exact result bytes. `WrongPassPolicy` bakes the
  upstream `realmd.conf.dist` defaults (MaxCount=0 disables, BanTime=10m, BanType=IP); MaxCount=0
  matches the oracle (no increment when the threshold is zero). NOTE: wiring `WrongPass.*` to
  `RealmdConfig` (config.rs, outside ALLOWED_FILES) is a follow-up.

## F3: crc_salt (version challenge) sent as zeros, not the fixed constant [severity: major]
- C++: AuthSocket.cpp:187, 493. The challenge response appends the 16-byte `VersionChallenge`
  `{0xBA,0xA3,0x1E,0x99,0xA0,0x0B,0x21,0x57,0xFC,0x37,0x3F,0xB3,0x69,0xCD,0xD2,0xF1}`. This is the seed
  the client folds into the `crc_hash`/`R3` it returns, which `VerifyVersion` (1197-1230) checks against
  the per-build EXE hash.
- Rust: server.rs:190 and 204 send `crc_salt: [0; 16]` in both v3 and v8 challenge responses (the
  `crc_salt` field of `wow_login_messages` is exactly this wire slot — confirmed in
  cmd_auth_logon_challenge_server.rs:21,104-105).
- Difference: A genuine wire-byte divergence from the oracle for every challenge. With the default
  `StrictVersionCheck=false` the C++ `VerifyVersion` short-circuits to `true` (1199-1200), so the retail
  client still authenticates, which is why the e2e passes. But it is not byte-faithful, and it makes any
  future strict-version / client-integrity check impossible because the seed the client hashed is wrong.
- Suggested fix: Send the fixed `VersionChallenge` constant in `crc_salt` (tag it
  `upstream: realmd/AuthSocket.cpp [VersionChallenge]` and pin it with a golden byte test).
- Resolution: Added `const VERSION_CHALLENGE: [u8; 16]` (tagged
  `upstream: realmd/AuthSocket.cpp [VersionChallenge]`) and send it in `crc_salt` for both v3 and v8
  challenge responses, and as the `checksum_salt` of the reconnect challenge. Pinned by the golden test
  `v3_challenge_success_wire_layout_is_byte_faithful` (server.rs tests).

## F4: No version/build validation at proof time [severity: major]
- C++: AuthSocket.cpp:567-578. `_HandleLogonProof` rejects unknown builds with
  `AUTH_LOGON_FAILED_VERSION_INVALID` (0x09) via `FindBuildInfo` before any SRP work; `VerifyVersion`
  (1139-1146) additionally rejects modified clients when strict checking is on.
- Rust: server.rs only filters the *realm list* by build (load_realms, 457-477); it never rejects an
  unsupported build during logon. `Protocol::from_protocol_version` (44-51) gates on the protocol byte
  (3/8), not the build number, so e.g. build 1 / 99999 declaring protocol 3 proceeds to full auth.
- Difference: The `AUTH_LOGON_FAILED_VERSION_INVALID` code is never produced; clients of unknown builds
  are authenticated rather than told to patch.
- Suggested fix: Validate `challenge.version.build` against the supported set and emit
  `VERSION_INVALID` (a v3/v8 `LoginResult` variant) when unknown.
- Resolution: `is_supported_build` mirrors `FindBuildInfo`/`ExpectedRealmdClientBuilds` (lowest entry is
  an accepted lower bound; the rest matched exactly). `login` validates the build right after reading the
  proof (as the oracle does at AuthSocket.cpp:567-578) and sends `LogonFailure::VersionInvalid` (0x09)
  before SRP work. Covered by `accepts_only_known_client_builds` (server.rs tests).

## F5: Realm-list security filtering and character counts not implemented [severity: minor]
- C++: LoadRealmlist (888-1025): hides higher-security realms from low-security accounts (922-923),
  marks locked/offline realms (935-936), sets the trailer `0x0002` (vanilla) / `0x0010`, and fills the
  per-account `numchars` from `realmcharacters` (904-911). Realm-id byte is `0x00` (vanilla, 947).
- Rust: send_realm_list (323-370) advertises every realm whose `client_builds` contains the build,
  hardcodes `number_of_characters_on_realm: 0`, `flag: empty()`, and emits `realm_id_byte(row.id)` (the
  DB id truncated to u8, server.rs:378-380) where vanilla C++ always writes `0x00`. The schema has
  `allowed_security_level` (0001:42) but it is never queried, and `realm.character_count` (0001:50)
  exists but is never read.
- Difference: Players see realms they shouldn't (no security gating), every realm shows 0 characters,
  and the per-realm trailing id byte differs from the oracle's `0x00`. The `0x0002`/`0x0010` trailer is
  emitted by `wow_login_messages` (delegated) so that part is fine.
- Suggested fix: Join `character_count`, filter by `allowed_security_level` against the account's
  security level, and pass `0` for the vanilla realm-id byte to match the oracle.
- Resolution: `load_realms` now takes the account id + security level, LEFT JOINs
  `realm.character_count` (per-account `number_of_characters_on_realm`) and adds
  `WHERE allowed_security_level <= $security` (the oracle's "don't show higher-security realms" filter).
  `send_realm_list` writes the joined count and the trailing realm-id byte as `0x00` for v3 (vanilla,
  LoadRealmlist:947) and `0x2C` for v8 (LoadRealmlist:1010) — matching the oracle's per-build constants
  rather than the DB id.

## F6: No per-connection logon timeout [severity: minor]
- C++: AuthSocket.cpp:199-214 (`OnOpen`) arms a 30-second timer that closes the socket if no valid
  command completes; ProcessIncomingData cancels it on success (278).
- Rust: handle_connection/login have no timeout; a connection that opens and stalls mid-handshake is
  held by the spawned task until the client disconnects.
- Difference: A slow-loris client can hold connections/tasks open indefinitely (mild DoS surface).
- Suggested fix: Wrap the handshake in `tokio::time::timeout(Duration::from_secs(30), …)`.
- Resolution: `serve` wraps `handle_connection` in `tokio::time::timeout(HANDSHAKE_TIMEOUT, …)`
  (`HANDSHAKE_TIMEOUT = 30s`), logging and dropping the connection on elapse (server.rs spawn block).
- Reopened: DEEP_W0b 2026-10-19 — Overcorrected. Rust wraps the whole connection, including login()'s realm-list request loop, in one 30 s timeout. Every authenticated client is cut off 30 s after connecting, even while still on the realm-selection screen. Upstream cancels the 30 s timer as soon as the first valid command's handler succeeds, and never times out afterwards. No ADR or register entry covers this. Proof: `reports/parity/deep_proofs/w0/auth__AuthSocket_F6.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-upstream @ee478725, merged to main): 823c032f: realmd: the 30 s logon timeout covers the first command only (auth__AuthSocket#F6) Test: see commit 823c032f.

## F7: No golden byte test for the migrated logon/realm-list wire layout [severity: minor]
- The challenge/proof/realm-list packets are delegated to `wow_login_messages`, which is the prescribed
  migration (MAPPING.md:59,61,92). Per the delegated-parity rule a golden byte test should pin each
  migrated opcode's layout. The only coverage is the `#[ignore]`d, DB-requiring e2e roundtrip
  (e2e.rs:28-29); there is no byte-level assertion of the on-wire challenge/proof bytes, so F3's
  zero `crc_salt` (and any future field-order regression in the crate) goes uncaught by `nextest run`.
- Suggested fix: Add a golden test serializing the v3 challenge/proof to bytes and comparing against a
  captured C++ frame (this would have caught F3).
- Resolution: Added `v3_challenge_success_wire_layout_is_byte_faithful` and
  `v3_proof_success_wire_layout_is_byte_faithful` (server.rs tests), which serialize the messages via
  `tokio_write` into a `Vec<u8>` and assert the full byte layout (opcode/result/B/g/N/salt/crc_salt/flag
  and opcode/result/M2/survey-id). The challenge test explicitly asserts the 16 `crc_salt` bytes equal
  `VERSION_CHALLENGE`, which would have caught F3. Builders `v3_challenge_success`/`v3_proof_success`
  were factored out so the test and the sender share one definition.

# Acknowledged divergences
- SRP6 math delegated to `wow_srp` — verified only at the boundary (field LE-ness, B/g/N/salt sizes,
  M1 in / M2 out). The handshake *sequencing* in `login` (server.rs:121-172) matches the oracle's
  challenge→proof→(repeatable) realm-list order. `srp.rs` is a faithful thin adapter.
- Wrong password reported as `FailUnknownAccount` (0x04) rather than `INCORRECT_PASSWORD` (0x05): this
  is intentional and matches the oracle exactly (AuthSocket.cpp:188,620,636 + AuthCodes.h:67 comment —
  the client locks out after 0x05, so cmangos deliberately uses 0x04). server.rs:154 comment confirms.
- Singleton→service and ByteBuffer→typed-message idiom translations are behavior-preserving.

# Deferred (tracked)
None. The KNOWN note ("Auth (SRP6, realm list, world handshake): ported. SRP6 via the wow_srp crate")
lists no "Missing — owners" items for this subsystem, so every gap above is untracked, not deferred.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:28 marks the Auth row `ported` with no partial-port note, but reconnect (F1), ban
  enforcement (F2), version gating (F4), the crc_salt constant (F3), realm security filtering /
  character counts (F5), and the connection timeout (F6) are all absent. The ledger status overstates
  completeness; it should be `partial` with these listed under "Missing — owners", or the gaps closed.
- The `account.locked` and `account.failed_logins` columns and the `realm.character_count` /
  `allowed_security_level` schema fields exist but are dead (never read/written except the
  `failed_logins = 0` reset). No `ip_banned`/`account_banned` tables exist at all.
- crates/auth/src/srp.rs:3 tags the module `upstream: classic/src/realmd/AuthSocket.cpp
  (_HandleLogonChallenge, _HandleLogonProof)` — accurate for the SRP adapter, but the wire-assembly and
  the dropped handlers live in bin/realmd/src/server.rs (tagged only at file level, server.rs:3), so the
  missing symbols have no negative-space marker.

# Out of scope
- PIN / matrix / authenticator-token paths (AuthSocket.cpp:505-526, 594-639, 1067-1195,
  `generateToken`/`VerifyPinData`): these guard `_build >= 8606` (TBC+) or require a stored `token`;
  for the vanilla 1.12.1 (build 5875) target they are never reached (securityFlags stays 0). Not a
  vanilla finding, but note they are also absent for the v8/TBC protocol the realmd otherwise serves.
- XFER (patch transfer) handlers (1037-1065) — patch streaming, not in the vanilla logon path.

# Coverage
- C++ symbols in slice: `_HandleLogonChallenge`, `_HandleLogonProof`, `_HandleReconnectChallenge`,
  `_HandleReconnectProof`, `_HandleRealmList`, `LoadRealmlist`, `getEligibleRealmCount`, `SendProof`,
  `verifyVersionAndFinalizeAuthentication`, `VerifyVersion`, `ProcessIncomingData`, `OnOpen`,
  result-code enum. Mapped via tags/code: `_HandleLogonChallenge`/`_HandleLogonProof` (srp.rs +
  server.rs login/send_*), `_HandleRealmList`/`LoadRealmlist`/`getEligibleRealmCount` (partial, see F5),
  `SendProof`/`verifyVersionAndFinalize` (server.rs send_proof_success/save_session_key).
  Missing: `_HandleReconnectChallenge`, `_HandleReconnectProof` (F1), `VerifyVersion`/FindBuildInfo gate
  (F4), `OnOpen` timeout (F6), ban/lock/autoban (F2).
- Delegated (wow_srp / wow_login_messages): SRP6 math (wow_srp) — boundary-verified, e2e green. Wire
  layout (wow_login_messages v3/v8 challenge/proof/realm-list) — field order/sizes confirmed against the
  oracle by reading the crate source; **no golden byte test** (F7); crc_salt slot is fed zeros (F3).
- Constants checked against CPP_ROOT: result codes vs AuthCodes.h:59-91 (SUCCESS=0x00,
  UNKNOWN_ACCOUNT=0x04, BANNED=0x03, SUSPENDED=0x0C, FAIL_NOACCESS=0x0D, VERSION_INVALID=0x09) — the
  ones the Rust does emit (SUCCESS, UNKNOWN_ACCOUNT) are correct; the rest are unreachable (F2/F4).
  VersionChallenge 16-byte value (AuthSocket.cpp:187) — NOT matched on the wire (F3). generator=7,
  N length=32, B length=32 — correct.
- Tests run: `cargo nextest run -p auth -p realmd` → 6 passed, 1 skipped (the DB-gated e2e roundtrip).
