---
area: Server-loop gaps (R9)
slice: ReturnOrDeleteOldMails, RemoveOldCorpses (player corpse persist+sweep), World::ShutdownServ/ShutdownMsg/ShutdownCancel, worldstate_name loader (#59); spot-check #60-#63
cpp_root: ../mangos-classic/src
baseline: 651080e0
status: FIXED (F1-F2 both resolved; re-verified against ObjectMgr.cpp `ReturnOrDeleteOldMails` / Mail.cpp `has_items` and the mail unit tests 2026-08-03)
checked: 2026-06-25
---

# Summary
Three of the four primary subsystems are faithful and fully wired into running
tasks: the player-corpse persistence + 3-day stale sweep (`remove_old_corpses`,
`CORPSE_SWEEP_TICK`), the timed shutdown countdown (`shutdown::run_countdown`,
gRPC-driven with a `CancellationToken` cancel and a `watch` stop signal, cadence
table byte-faithful to `World::ShutdownMsg`), and the `worldstate_name` loader
(`SELECT id,name FROM vanilla.worldstate_name`, loaded at startup, read by the GM
diag + `CONDITION_WORLD_STATE`). The earlier items (#60 over-speed ping guard,
#61 SetLatency, #62 uptime, #63 UpdateOfflineLeader) are present and wired. The
one real defect is in the mail reaper: `mail::expiry_action` treats attached
**money** as a returnable attachment, but upstream gates return-to-sender solely
on `has_items` (item attachments only). A money-only player mail is therefore
returned to its sender in Rust where C++ deletes it (money destroyed). A second,
cosmetic divergence: the return path ORs the `checked` mask where C++ overwrites
it with `MAIL_CHECK_MASK_RETURNED`.

# Findings

## F1: money-only player mail is returned instead of deleted on expiry [severity: minor]
- C++: game/Globals/ObjectMgr.cpp:6184-6228 (`ObjectMgr::ReturnOrDeleteOldMails`)
  + game/Mails/Mail.cpp:288 (`bool has_items = !m_items.empty();`). The entire
  return-to-sender block is gated on `if (has_items)`; `has_items` reflects
  **item** attachments only, never money. A NORMAL player mail with money but no
  item (`has_items == 0`) skips the block entirely and falls through to
  `DELETE FROM mail` — the attached copper is destroyed.
- Rust: crates/world-core/src/mail.rs:159-167 (`expiry_action`):
  `let has_attachment = mail.item_guid.is_some() || mail.money != 0;` — counting
  money makes a money-only NORMAL mail resolve to `ExpiryAction::ReturnToSender`,
  and crates/world-core/src/world.rs:15026-15050 then bounces it back to the
  sender (money preserved on the row). The unit test
  `an_expired_player_mail_with_only_money_is_returned` (mail.rs:656-668) pins the
  divergent behavior.
- Difference: send a NORMAL player→player mail with money>0 and no item; leave it
  30 days. C++ deletes it (copper lost); Rust returns the copper to the sender.
  Diverges in money conservation (Rust is the more player-friendly behavior, but
  it is not faithful and lets a player "park" gold in mail and always recover it).
- Suggested fix: drop the `|| mail.money != 0` term so the gate is
  `mail.item_guid.is_some()` only, matching upstream `has_items`. Update the
  `an_expired_player_mail_with_only_money_is_returned` test to expect `Delete`.
- Resolution: FIXED — `mail::expiry_action` in `crates/world-core/src/mail.rs` now computes `let has_items = mail.item_guid.is_some();` (the `|| mail.money != 0` term dropped) and gates the bounce on `has_items && mail.message_type == message_type::NORMAL && !already_handled`, matching `bool has_items = !m_items.empty();` (Mail.cpp:288) and the `if (has_items)` wrapper around the entire return-to-sender block in `ObjectMgr::ReturnOrDeleteOldMails` (ObjectMgr.cpp:6184-6220) — a money-only NORMAL mail falls straight through to `DELETE FROM mail` and the copper is destroyed. The pinning test was flipped: `an_expired_player_mail_with_only_money_is_deleted` now asserts `ExpiryAction::Delete` (`cargo nextest run -p world-core -E 'test(/an_expired_player_mail_with_only_money_is_deleted/)'` green 2026-08-03).

## F2: return-to-sender ORs the checked mask instead of overwriting it [severity: minor]
- C++: game/Globals/ObjectMgr.cpp:6210-6211 — the return `UPDATE mail` sets
  `checked = MAIL_CHECK_MASK_RETURNED` (a plain assignment), so READ (0x01),
  COPIED (0x04) and HAS_BODY (0x10) are all cleared on the bounced mail.
- Rust: crates/world-core/src/mail.rs:510-522 (`return_to_sender`):
  `checked = checked | $6` with `$6 = RETURNED`, preserving any READ/COPIED/
  HAS_BODY bits that were set.
- Difference: an expired mail the receiver had opened (READ set) but not taken,
  once bounced, shows as already-read in Rust and as unread in C++ (and HAS_BODY
  is preserved vs cleared). Purely cosmetic inbox state; no economy impact.
- Suggested fix: set `checked = $6` (overwrite) rather than `checked = checked | $6`.
- Resolution: FIXED — `mail::return_to_sender` in `crates/world-core/src/mail.rs` now issues `UPDATE vanilla.mail SET sender_guid = $2, receiver_guid = $3, cod = 0, deliver_time = $4, expire_time = $5, checked = $6, message_type = $7` with `$6 = check_mask::RETURNED`, a plain assignment rather than `checked = checked | $6`, matching `UPDATE mail SET … cod = '0', checked = '%u'` with `MAIL_CHECK_MASK_RETURNED` (ObjectMgr.cpp:6209-6210), so READ/COPIED/HAS_BODY are cleared on the bounce and the mail shows fresh-unread to the sender; the function doc states the overwrite explicitly. The two surviving `checked = checked | $2` statements are `mark_read` and `flag_copied`, where upstream also ORs. Re-verified 2026-08-03; no named test pins it.

# Acknowledged divergences
- Mail body is stored inline in `vanilla.mail.body` rather than a separate
  `item_text` table; the C++ `DELETE FROM item_text` on reap is subsumed by
  deleting the mail row (documented architecture translation in mail.rs header).
- Corpse persistence schema (`vanilla.corpse`) + the in-memory→bones conversion
  is the ADR-style translation: C++ keeps resurrectable corpses in
  `i_player2corpse`; Rust persists them and converts to bones only when the owning
  map is loaded — matching C++'s `if (map && ...)` bones gate
  (ObjectAccessor.cpp:253). Bones are never persisted in either.
- Shutdown singleton (`m_ShutdownTimer`/`m_ShutdownMask`) → owned countdown task +
  `CancellationToken` + `watch` stop signal (idiom translation; behavior verified).
- Reaper/sweep cadence: C++ runs the mail expire once/day and the corpse loop
  ~every 20 min; Rust beats both hourly. The per-row decisions are idempotent and
  the player-observable outcome is identical (only promptness differs).

# Deferred (tracked)
None in scope.

# Ledger & tag discrepancies
- Startup bulk-purge not replicated: C++ `ReturnOrDeleteOldMails(false)` (serverUp
  == false, ObjectMgr.cpp:6135-6136) first runs
  `DELETE FROM mail WHERE expire_time < now AND has_items = 0 AND itemTextId = 0`
  to immediately drop bodyless/itemless expired mail at boot. Rust only runs the
  periodic (serverUp == true) pass. No behavioral loss — the hourly reaper deletes
  the same rows within an hour — but the startup fast-path is absent. Doc note only.
  Resolution: not an upstream bug and no behavioural gap, so no code changed. The purge only
  deletes rows the periodic pass would delete anyway (no items, so never returned; no text), and
  the port's `mail_reap_interval` is not skipped on its first tick, so `reap_expired_mail` runs at
  boot with nobody online — the same rows go at startup, not an hour later.
- worldstate cadence comment (world.rs:10299-10303) states "Upstream runs the
  corpse loop every 20 minutes"; the actual C++ corpse-sweep timer should be
  confirmed against `World::Update` if the comment is to be authoritative
  (the 3-day expiry makes the exact interval immaterial).

# Out of scope
SoloCraft / Eluna shutdown hooks (`OnShutdownInitiate`/`OnShutdownCancel`,
World.cpp:2236-2240, 2284-2287) — do-not-port.

# Coverage
- C++ symbols in slice: 4 primary (ReturnOrDeleteOldMails, RemoveOldCorpses+Corpse
  save/IsExpired, ShutdownServ/ShutdownMsg/ShutdownCancel, LoadWorldStateNames) +
  4 spot-check (#60-#63). Mapped via tags/names: all 8. Missing: none.
- Constants verified against source: corpse expiry 3*DAY (Corpse.cpp:274 ==
  CORPSE_RESURRECTABLE_LIFETIME_SECS, strict `<`); shutdown cadence bands
  15s/15s/60s/300s/3600s/43200s + per-second<=15 (World.cpp:2252-2257 == mail
  shutdown.rs CADENCE/PER_SECOND_AT_OR_BELOW); SERVER_MSG_* enum 1-5
  (World.h:63-67 == ServerMessage variants); has_items = !m_items.empty()
  (Mail.cpp:288); worldstate table name `worldstate_name` (ObjectMgr.cpp:5488).
- DB: vanilla.mail, vanilla.corpse, vanilla.worldstate_name all present.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none requested (TEST_CMD absent); existing mail/corpse/shutdown unit
  tests read for behavior — note mail.rs:656 test pins the F1 divergence.
