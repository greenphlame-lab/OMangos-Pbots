---
area: gm tickets
slice: GMTicketHandler.cpp / GMTicketMgr
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

# gmticket__GMTicketHandler | baseline 2137d99 | DIVERGENT (F3 FIXED 2026-08-01)

---
area: gmticket
slice: GMTicketHandler player-facing create/view/update/delete + GMTicketMgr (system status, getticket, create, updatetext, deleteticket)
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1/F2/F4 verified resolved 2026-08-03 line-by-line against GMTicketHandler.cpp and GMTicketMgr.h; F3 closed earlier; all five gmticket tests green)
checked: 2026-06-16
---

# Summary
The player-facing surface is a faithful, well-tagged port. All five SMSG opcode
constants match `Opcodes.h` byte-for-byte (0x206/0x208/0x218/0x21B and the typed
0x212), the `SMSG_GMTICKET_GETTICKET` wire layout matches `SendGMTicket`
field-for-field, every `GMTICKET_RESPONSE_*` and `GMTICKET_STATUS_*` constant
matches `GMTicketMgr.h`, and the inbound `CMSG_GMTICKET_CREATE` parse (category,
map, vec3, message, reserved, category==2 chat-log tail) is correct via the typed
crate. The "one open ticket per character" invariant and the response-code
selection on each handler are right. The divergences are all behavioral, not
wire-layout: (F1) the 5-second `m_ticketSquelchTimer` flood-control on
create/update/survey is entirely absent; (F2) the GETTICKET "days since oldest
ticket" field reports the player's own ticket age instead of the manager-wide
oldest-ticket stat; (F3) the >255-byte `CheckChatMessage` kick is not enforced;
(F4) no golden byte test pins the hand-serialized SMSG bodies. None are critical;
the GM-side resolution path is correctly out of scope per the KNOWN note.

# Findings

## F1: Missing 5-second ticket squelch (flood control) [severity: minor]
- C++: GMTicketHandler.cpp:75-77, 130, 161, 198 (`m_ticketSquelchTimer`) — every
  create/update/delete-adjacent action that succeeds calls
  `m_ticketSquelchTimer.Reset(5000)`, and create/update/survey early-return
  `CREATE_ERROR`/`UPDATE_ERROR` (or silently drop, for survey) while
  `!m_ticketSquelchTimer.Passed()`. ALREADY_EXIST on create also arms the 5s timer.
- Rust: bin/vanilla-world-server/src/gmticket.rs:100-147 (`create_ticket`),
  153-171 (`update_ticket`) — no squelch state exists; the dispatch arms at
  server.rs:670-732 call the handlers unconditionally.
- Difference: a client can spam `CMSG_GMTICKET_CREATE`/`CMSG_GMTICKET_UPDATETEXT`
  with no 5s throttle. Observable: rapid create-after-already-exists returns
  `ALREADY_EXIST` immediately every time instead of `ERROR` during the 5s window;
  rapid updates all succeed. Player-facing but cosmetic — the retail UI does not
  let the player click faster than this anyway, so impact is limited to crafted
  clients.
- Suggested fix: add a per-session `Instant` squelch deadline (5s) checked/reset
  in the create/update dispatch arms; on a live deadline return
  `RESPONSE_CREATE_ERROR`/`RESPONSE_UPDATE_ERROR` without touching the DB.
- Resolution: the 5-second squelch exists per session. `let mut gm_ticket_squelch: Option<Instant> = None;` in `bin/vanilla-world/src/server.rs`'s in-world loop, consulted at `:1185-1191` (create -> `RESPONSE_CREATE_ERROR` with `kick: false`, no DB work) and `:1243-1249` (update -> `RESPONSE_UPDATE_ERROR`), and re-armed to `Instant::now() + 5s` at `:1219-1223` on any non-`CREATE_ERROR` create outcome — so `ALREADY_EXIST` arms it too — and at `:1259-1263` only on `RESPONSE_UPDATE_SUCCESS`. Verified line by line against the oracle: `HandleGMTicketCreateOpcode` early-returns `CREATE_ERROR` on `!m_ticketSquelchTimer.Passed()` (`classic/src/game/GMTickets/GMTicketHandler.cpp:71-76`) and `Reset(5000)` fires on ALREADY_EXIST (`:115`), on the recycle success (`:127`) and on the add success (`:139`) but never on the failure arms (`:131`, `:145`); `HandleGMTicketUpdateTextOpcode` mirrors it (`:153-158`, `:171`); `HandleGMTicketDeleteTicketOpcode` (`:178-190`) has no squelch at all, which is why the port's delete path re-arms nothing. Upstream's squelch arm runs before `CheckChatMessage` and so can never kick — mirrored by both early returns constructing `kick: false`.

## F2: GETTICKET "days since oldest ticket" reports own age, not queue stat [severity: minor]
- C++: GMTicketHandler.cpp:35-49 (`SendGMTicket`) — field 2 is
  `sTicketMgr.GetOldestTicketAgeDays()` (manager-wide oldest *open* ticket age,
  `m_statsOldestTicketAgeDays`, initialised to `-1`) and field 3 is
  `GetOldestTicketAgeLastUpdateDays(now)` (time since that stat last changed).
- Rust: gmticket.rs:86-88 — writes `days_since(row.created_at)` for both field 1
  (own age, correct) AND field 2 (oldest), and `days_since(row.updated_at)` for
  field 3.
- Difference: the second float (queue position the client shows as "your ticket
  has been in the queue ~N days" context) is wrong whenever there is more than one
  ticket in the system, and field 3 is the player's own last-edit age rather than
  the queue-stat update age. For a single-ticket world the values coincide; with
  multiple players' tickets they diverge. Purely the UI's informational
  age-in-queue display; no gameplay effect.
- Suggested fix: when a manager-wide oldest-ticket stat is introduced (it requires
  scanning all open tickets, currently impossible since rows are per-character with
  no shared aggregate), source field 2 from `MIN(created_at)` across the table and
  field 3 from the last time that minimum changed. Acceptable to defer; note in
  the ledger that this is a known approximation, not a layout bug.
- Resolution: the port was inventing queue stats; it now sends what the reference sends. `build_get_ticket_body` (`bin/vanilla-world/src/gmticket.rs:138`) writes `const UNPOPULATED_STAT_DAYS: f32 = -1.0;` into both queue-stat floats and keeps the real age only in field 1 (`days_since_created`, `:150`). Checked against the oracle: `m_statsOldestTicketAgeDays = -1` (`classic/src/game/GMTickets/GMTicketMgr.h:318`), `GetOldestTicketAgeDays()` returns it raw (`:277`), and `GetOldestTicketAgeLastUpdateDays` is `(m_statsOldestTicketAgeLastUpdate ? GetDaysPassed(now, ...) : -1)` (`GMTicketMgr.cpp:1340-1343`); both are written only by the private `UpdateTicketQueueStats` (declared `GMTicketMgr.h:298`), which runs solely from the GM close path — out of this slice's scope per the KNOWN note — so `-1 / -1` is exactly what a reference server with the same feature scope emits. Pinned by `get_ticket_body_pins_the_send_gm_ticket_layout` (`SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(/gmticket/)'`: 5 passed, green 2026-08-03).

## F3: >255-byte message does not kick (CheckChatMessage not applied) [severity: minor]
- C++: GMTicketHandler.cpp:111, 158 call `CheckChatMessage(message)`; ChatHandler.cpp:56-60
  kicks the player and returns false (→ `CREATE_ERROR`/`UPDATE_ERROR`) when
  `msg.length() > 255`, and optionally validates escape sequences.
- Rust: gmticket.rs:100-147 / 153-171 — the message is stored verbatim with no
  length cap or escape-sequence validation; server.rs:685-694 passes
  `&create.message` straight through.
- Difference: a crafted client can store a >255-char (up to the ~1999-byte client
  buffer) ticket body, or one with control/escape sequences, that the C++ would
  reject-and-kick. The `text` column is unbounded `text`, so it persists. Low
  impact (stock UI caps input; the escape check is config-gated off by default)
  but it is a missing server-side validation boundary on untrusted network input.
- Suggested fix: reject (return the ERROR code) when the message exceeds 255 bytes
  before the DB write; mirror the optional escape-sequence check if/when the chat
  config surface lands.
- Status re-checked against the oracle: the **data-integrity half is already fixed** —
  `MAX_TICKET_TEXT_BYTES = 255` at `bin/vanilla-world/src/gmticket.rs:52-56`, enforced before any
  DB write at `:144-147` (create → `RESPONSE_CREATE_ERROR`) and `:195-198` (update →
  `RESPONSE_UPDATE_ERROR`), so the unbounded `text` column can no longer be stuffed. The
  escape-sequence arm (`ChatHandler.cpp:71-83`) is gated on
  `CONFIG_UINT32_CHAT_STRICT_LINK_CHECKING_SEVERITY`, which defaults to 0, so its absence is
  faithful on a stock server. What remains is only the **kick**: `CheckChatMessage`
  (`ChatHandler.cpp:48-60`) calls `KickPlayer()` *before* returning false, and the handlers
  (`GMTicketHandler.cpp:105-109` create, `:159-163` update) then still send
  `GMTICKET_RESPONSE_CREATE_ERROR` / `UPDATE_ERROR`. `KickPlayer` is
  `LogoutRequest(time(nullptr) - 20)`, a forced logout on the next world update, so the error packet
  does go out and the session dies immediately after.
- NOT APPLIED — the fix does not fit in `gmticket.rs`. That module is a pure pool/serialization
  helper returning `Result<u32>`; the decision to terminate the session belongs to the dispatch in
  `bin/vanilla-world/src/server.rs:1139-1215`, which is the only place that can write the error
  packet *and then* stop the session loop. Returning `Err` from `create_ticket`/`update_ticket`
  would disconnect via the caller's `?`, but it would skip the `SMSG_GMTICKET_CREATE` /
  `SMSG_GMTICKET_UPDATETEXT` error packet that upstream still sends, and it would surface as a
  session error rather than a clean kick — a different divergence, not a fix.
  The change, ready to apply: give `gmticket.rs` an outcome type carrying the kick decision
  (e.g. `pub struct TicketOutcome { pub code: u32, pub kick: bool }`, `kick` set only on the
  `text.len() > MAX_TICKET_TEXT_BYTES` arm — note upstream measures `std::string::length()`, i.e.
  **bytes**, which `text.len()` already matches), have `create_ticket`/`update_ticket` return it,
  and in `server.rs` write the existing `crate::gmticket::result(outcome.code)` reply first, then
  `return Ok(InWorldExit::Disconnected)` instead of `continue` when `outcome.kick`. Note the
  squelch re-arm must stay keyed on the code, not the outcome, since a kicked session has no
  squelch to re-arm.
- ESCALATION: `bin/vanilla-world/src/server.rs` is required and was not in this dispatch's allowed
  files (the triage entry itself names `gmticket.rs + server.rs:1139`; only the former was listed).
- **Pass with `gmticket.rs` + `server.rs` owned together: the kick landed.** The escalated analysis
  was re-verified against the oracle before editing, and it holds on every point:
  `CheckChatMessage` (`Chat/ChatHandler.cpp:48-60`) calls `KickPlayer()` and *then* returns false;
  `HandleGMTicketCreateOpcode` (`GMTickets/GMTicketHandler.cpp:106-110`) and
  `HandleGMTicketUpdateTextOpcode` (`:163-167`) each still `SendGMTicketResult(...,
  GMTICKET_RESPONSE_CREATE_ERROR / _UPDATE_ERROR)` on that false. Two details were checked by
  reading rather than trusting the summary: (a) `WorldSession::KickPlayer()`
  (`Server/WorldSession.cpp:841-867`) with its default arguments is
  `LogoutRequest(time(nullptr) - 20, save = false, kickSession = true)`, and `LogoutPlayer`'s tail
  (`:829-837`) closes the socket when `m_kickSession` — so this is a **disconnect**, not a return to
  character select, which is why the arm returns `InWorldExit::Disconnected` and not
  `::LoggedOut`; (b) `CheckChatMessage` runs *before* the already-exists lookup on create
  (`:106` vs `:113`) and before the manager update on update (`:163` vs `:169`), so an over-long
  body never reaches the DB and never re-arms the squelch — which the port's existing
  "re-arm only on a non-error code" already gives for free.
- The **escape-sequence arm stays deliberately absent, and this is faithful, not an omission.**
  `ChatHandler.cpp:71-83` runs `ChatHandler::CheckEscapeSequences` only under
  `sWorld.getConfig(CONFIG_UINT32_CHAT_STRICT_LINK_CHECKING_SEVERITY)`, which a stock
  `mangosd.conf` leaves at `0`, and the kick inside it needs a second config
  (`CONFIG_UINT32_CHAT_STRICT_LINK_CHECKING_KICK`) as well. The `stripLineInvisibleChars` arm above
  it (`:67-68`) is likewise gated on `CONFIG_BOOL_CHAT_FAKE_MESSAGE_PREVENTING`. A stock reference
  server therefore runs exactly one arm of `CheckChatMessage` — the 255-byte length test — which is
  exactly what this port runs. This is recorded here explicitly so the gap is not re-filed.
- Resolution: FIXED. `pub struct TicketOutcome { code, kick }`
  (bin/vanilla-world/src/gmticket.rs:59-72) plus the pure `failed_chat_message(text, error_code)`
  (gmticket.rs:81-93), which is the reference's `msg.length() > 255` arm and nothing else;
  `create_ticket` (gmticket.rs:182-186) and `update_ticket` (gmticket.rs:234-238) now return that
  outcome instead of a bare `u32`. The dispatch writes the reply first and *then* ends the session:
  `bin/vanilla-world/src/server.rs:1203-1210` (create) and `:1243-1245` (update), each
  `return Ok(InWorldExit::Disconnected)` in place of `continue`. The squelch stays keyed on
  `outcome.code`, so a kicked session never re-arms a timer it no longer has (server.rs:1187,
  :1233). Both squelch early-returns construct `TicketOutcome { kick: false }` — upstream's
  `!m_ticketSquelchTimer.Passed()` arm returns before `CheckChatMessage` and cannot kick.
  - Fail-first, step 1 (the outcome type did not exist):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(gmticket)'
    error[E0422]: cannot find struct, variant or union type `TicketOutcome` in this scope
       --> bin/vanilla-world/src/gmticket.rs:272:18
    error[E0425]: cannot find function `failed_chat_message` in this scope
       --> bin/vanilla-world/src/gmticket.rs:266:22
    error: could not compile `vanilla-world` (lib test) due to 5 previous errors
    ```
  - Fail-first, step 2 (the dispatch guard, run against the arms with the kick removed):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world \
        -E 'test(an_overlong_gm_ticket_body_kicks_the_session)'
        FAIL [   0.003s] (1/1) vanilla-world server::tests::an_overlong_gm_ticket_body_kicks_the_session
      thread '...' panicked at bin/vanilla-world/src/server.rs:4858:9:
      the GM-ticket create/update arms ignore the kick half of CheckChatMessage, so an over-long
      body is answered with an error but the session survives
    ```
  - GREEN:
    ```
        PASS vanilla-world gmticket::tests::an_over_long_body_is_rejected_and_kicks
        PASS vanilla-world gmticket::tests::a_body_at_the_boundary_is_accepted
        PASS vanilla-world server::tests::an_overlong_gm_ticket_body_kicks_the_session
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world
         Summary 65 tests run: 65 passed, 50 skipped
    ```
    `a_body_at_the_boundary_is_accepted` pins the boundary as `> 255`, not `>= 255` — upstream's
    test is `msg.length() > 255`, so a 255-byte body is legal.
  - **Known narrowing, recorded rather than hidden:** upstream's `KickPlayer()` passes `save =
    false`, so `LogoutPlayer` skips `_player->SaveToDB()` (`WorldSession.cpp:735-736`) — the kicked
    character is *not* persisted. This port has no unsaved-exit path: `enter_world`
    (bin/vanilla-world/src/server.rs:615-619) always runs `map.leave` (which persists the position)
    and `world.logout` on every exit, and adding a "leave without persisting" variant would be a
    world-core change well outside this finding, with a data-loss failure mode if it were ever
    reached by another path. The player-observable half of the kick — error packet, then the socket
    closes — is exact.

## F4: No golden byte test for the hand-serialized SMSG bodies [severity: minor]
- C++: the wire layout is defined by `SendGMTicketResult` (single u32) and
  `SendGMTicket` (status/text/category/3×f32/u8/u8).
- Rust: gmticket.rs hand-builds these bodies (`result`, `get_ticket_body`,
  `system_status_body`); there are no `#[test]`/golden tests in the file or
  elsewhere referencing `get_ticket_body`/`create_ticket`/`system_status_body`.
- Difference: per MAPPING.md rule 3, a migrated/hand-serialized opcode without a
  golden byte test is a minor finding. The GETTICKET body is hand-rolled rather
  than going through the typed `SMSG_GMTICKET_GETTICKET::HasText` encoder, so a
  field-order or float-order regression would not be caught.
- Suggested fix: add a golden test asserting `get_ticket_body` for a known row
  equals the bytes produced by the typed `SMSG_GMTICKET_GETTICKET::HasText`
  encoder (or a hand-pinned hex), and a one-line test that `result(code)` is the
  4-byte LE encoding.
- Resolution: the golden tests exist. `get_ticket_body_pins_the_send_gm_ticket_layout` (`bin/vanilla-world/src/gmticket.rs:335-355`) asserts the exact bytes of the has-ticket body — u32 `0x06` | `"Hi\0"` | category `2` | f32 `1.0` | f32 `-1` | f32 `-1` | `0` | `0` — against `SendGMTicket`'s field order (`classic/src/game/GMTickets/GMTicketHandler.cpp:41-50`), and `result_is_the_little_endian_code_word` (`:289-293`) plus `system_status_reports_the_queue_enabled` (`:295-298`) pin the single-u32 `SendGMTicketResult` shape. The test was made possible by splitting the pure `build_get_ticket_body` (`:138`) out of the async `get_ticket_body` query (`:114`). All five `gmticket` tests green 2026-08-03 (`SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(/gmticket/)'`: 5 passed, 119 skipped).

# Acknowledged divergences
- System status hard-wired to ENABLED (gmticket.rs:24,54 `system_status_body`):
  the `CMSG_GMTICKETSYSTEM_TOGGLE` path is GM-side and KNOWN-out-of-scope, so
  always-enabled is the correct player-observable default. Not a finding.
- DELETE issues a hard `DELETE` row instead of the C++ abandon→recycle lifecycle
  (gmticket.rs:177-192 vs GMTicketHandler.cpp:175-186 + `Recycle`). The
  abandoned/recycle machinery is purely a DB-spam optimisation; for the player the
  observable outcome (ticket gone, `TICKET_DELETED`; a fresh create afterwards
  succeeds) is identical. Architecture simplification, behavior-preserving.
- Manager-singleton `sTicketMgr` → owned DB-backed service is the prescribed
  idiom (MAPPING.md). The squelch timer (F1) is the one piece of that singleton's
  state that was dropped and IS player-observable, hence reported.
- CMSG_GMTICKET_CREATE inbound parse delegated to the typed crate
  (cmsg_gmticket_create.rs:40-112): verified the read order matches C++ including
  the post-message `reserved_for_future_use` CString and the category==2
  chat-data tail. Correct.

# Deferred (tracked)
The KNOWN note scopes this slice to "player-facing create/view/update/delete of
one open ticket per character … GM-side resolution gated on the future admin
interface." All GM-side handlers (assign/escalate/comment/close/resolve/survey
processing, MOTD, chat-alert hooks, `CMSG_GMSURVEY_SUBMIT` body processing) are on
that deferral. `CMSG_GMSURVEY_SUBMIT` is explicitly acknowledged-and-dropped at
server.rs:2416-2421 (only ever shown after a GM closes a ticket). Not findings.

# Ledger & tag discrepancies
- none. The provenance tags (gmticket.rs:4-7, 12-37; migration 0034 header) point
  at the correct upstream symbols, and every constant was opened against
  `GMTicketMgr.h` / `Opcodes.h` and matches. The KNOWN note's scope accurately
  describes the implemented surface.

# Out of scope
- CMSG_GMTICKETSYSTEM_TOGGLE (GM toggle), CMSG_GMSURVEY_SUBMIT processing, and all
  GM resolution/escalation handlers — gated on the admin interface per KNOWN.

# Coverage
- C++ symbols in slice: HandleGMTicketSystemStatusOpcode, HandleGMTicketGetTicketOpcode,
  HandleGMTicketCreateOpcode, HandleGMTicketUpdateTextOpcode,
  HandleGMTicketDeleteTicketOpcode, SendGMTicketResult, SendGMTicket (7);
  mapped via tags: 7/7. GMTicketMgr.h enums all verified against Rust consts.
- Delegated: CMSG_GMTICKET_CREATE inbound + SMSG_GMTICKET_GETTICKET layout via
  wow_world_messages 0.3.0 — read order & layout verified against C++; golden test
  status: NONE (see F4).
- Tests run: none available (no gmticket tests in the workspace).
