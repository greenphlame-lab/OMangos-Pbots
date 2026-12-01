---
area: game_events
slice: whole-file — schedule evaluation, spawn/despawn flips, creature-data overrides, linked chains, pool/quest/mail hooks
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED (1 maj/2 min)
---

# Summary
The implemented surface is a faithful, well-tagged port. Schedule evaluation
(`CheckOneGameEvent`), yearly transposition, the Gauss-Easter and lunar-phase
math, occurence/length repetition, positive/negative spawn flips, event-bound
pool exclusion/reroll, the entry/model/equipment creature overrides with
snapshot-and-restore, event start/end spell cast/lift, mid-event respawn
re-application, and quest gating all match the reference's observable behavior.
One genuine behavioral divergence exists in linked-event lifecycle: the Rust
`active_set` treats `linkedTo` as a *continuous* dependency (a child is dropped
the instant its parent goes inactive), whereas the reference treats it as a
*start gate only* (a child keeps running until its own window closes). Two minor
items: the Easter year-basis uses local time where the reference uses UTC, and
the `game_event` validity-log fidelity differs slightly. The mail hook, operator
events, and resume-across-restart are correctly DEFERRED per KNOWN.

# Findings

## F1: linkedTo is a continuous dependency in Rust, a start-gate in C++ [severity: major]
- C++: GameEventMgr.cpp:679-705 (`GameEventMgr::Update`). The `linkedTo` test
  (line 684: `linkedTo == 0 || IsActiveEvent(linkedTo)`) gates only the
  *transition into* active (`!IsActiveEvent(itr)` branch). Once a linked child
  has started, the only thing that stops it is its own `CheckOneGameEvent`
  returning false (line 694 `StopEvent`). A parent going inactive does **not**
  stop a still-in-window child.
- Rust: crates/world-core/src/game_events.rs:217-240 (`GameEventStore::active_set`).
  The fix-point loop drops every active event whose `linked_to` parent is not in
  the active set, on *every* evaluation. A child whose own window is still open
  is forced inactive as soon as the parent's window closes.
- Difference: construct event P (parent) with window [00:00, 02:00) and child C
  with `linkedTo = P` and window [00:00, 06:00), occurence=length=window. At
  03:00 the reference reports C active (it started at 00:00 while P was active,
  and C's own window is still open). The Rust port reports C inactive at 03:00
  because P is no longer active. Observable: C's positive spawns despawn and its
  negative spawns return three hours early; its creature overrides lift early.
  There is a second, smaller facet: C++'s single ascending pass means a child
  with a *lower* id than its parent cannot start in the same minute its parent
  starts (it must wait one check cycle); `active_set` is order-independent and
  starts them together. The cross-the-minute timing facet is negligible (one
  60s tick); the early-stop facet is the real divergence.
- Suggested fix: apply the linkage filter only when *admitting* an event that
  was not in `applied_events` last tick, not as a steady-state filter — i.e.
  evaluate the link gate against the previous active set at start time, then let
  each event's own window govern its stop. This requires `active_set` to take
  the prior set (or the caller in `apply_game_events` to diff start vs. stop with
  the gate applied only to the `started` set). Do NOT apply.
- Resolution: `GameEventStore::active_set` now takes the prior active set and gates
  `linkedTo` only when admitting a not-previously-active event (and against the prior
  set); an already-active event keeps running while its own window is open. The
  caller diffs started/stopped as before. crates/world-core/src/game_events.rs:216-242
  (active_set), call sites crates/world-core/src/world.rs:10013-10016 and
  crates/world-core/src/world.rs:10779-10783. New unit tests:
  `linked_child_keeps_running_after_parent_window_closes` (parent [00:00,02:00),
  child linkedTo parent [00:00,06:00): child active at 03:00),
  `linked_child_stops_when_its_own_window_closes`, and the renamed
  `linked_event_needs_its_parent_active_to_start`.

## F2: Easter year basis is server-local, reference is UTC [severity: minor]
- C++: GameEventMgr.cpp:1307 (`ComputeEventStartAndEndTime`, EASTER):
  `tm todayT = *gmtime(&today)` — the year for `gaussEaster` is taken in **UTC**.
  (Lunar New Year at line 1277 uses `localtime`, and the Rust port matches that
  one by using the server tz.)
- Rust: crates/world-core/src/game_events.rs:284 — `now.to_zoned(tz).year()`
  uses the *server-local* year for both Easter and Lunar New Year.
- Difference: only diverges when `now` is within the local↔UTC offset of a
  year boundary (i.e. the last/first few hours of Dec 31 / Jan 1 in a non-UTC
  server tz). In that sliver the two paths compute Easter for adjacent years.
  In practice Easter is in March/April and the schedule is re-evaluated every
  minute, so a same-minute wrong-year window would self-correct within a tick
  and is unreachable in any realistic deployment. Faithful-port nit, not a
  functional bug.
- Suggested fix: take the Easter year from `now`'s UTC year (`now.year()` on the
  UTC zoned value) to mirror `gmtime`. Do NOT apply.
- Resolution: Easter now takes its year from `now.to_zoned(TimeZone::UTC).year()`
  (mirroring `gmtime`); Lunar New Year stays on the server tz (mirroring `localtime`).
  crates/world-core/src/game_events.rs (Schedule::window, Easter arm).

## F3: validity-rule logging fidelity differs from the reference [severity: minor]
- C++: GameEventMgr.cpp:161-178 distinguishes three reject reasons with distinct
  log lines and *distinct state*: occurence==0 → "disabled", start=FAR_FUTURE,
  `occurence = length`; length==0 (non-serverside) → errorDb, start=FAR_FUTURE;
  occurence<length → errorDb, start=FAR_FUTURE. All three remain in
  `m_gameEvents` and are still iterated (always failing `CheckOneGameEvent`).
- Rust: crates/world-core/src/game_events.rs:133-148 collapses length==0 and
  occurence<length into one `Schedule::Never` arm with one warn line.
- Difference: purely observational (log text / internal `occurence=length`
  rewrite). Net behavior is identical — all three classes are permanently
  inactive, which `Schedule::Never` reproduces exactly. No player-visible or
  wire difference. Listed only for completeness.
- Suggested fix: none warranted; the collapse is a faithful behavior-preserving
  idiom. Do NOT apply.
- Resolution: split the single warn into three distinct arms matching upstream's
  three reject reasons with the reference's log wording — `occurence == 0`
  ("disabled"), `length == 0` non-serverside, and `occurence < length` (the latter
  ungated on schedule type, as upstream) — all still mapping to `Schedule::Never`
  (the permanently-inactive state). crates/world-core/src/game_events.rs
  (LoadFromDB validity match).

# Acknowledged divergences
- Schedule evaluation as a pure function of wall time re-checked once a minute
  (game_events.rs:217-258; EVENT_CHECK_TICKS, world.rs:102/11024). Matches
  `CheckOneGameEvent` exactly: `start < now && now < end && (now-start) %
  occurence < length`, strict bounds, minute units (MINUTE=60).
- Yearly transposition (game_events.rs:268-273) → C++ 1262-1273: same-date,
  current-year. Verified by `yearly_window_transposes_to_the_current_year`.
- gaussEaster (game_events.rs:313-342) byte-for-byte against C++ 1162-1208,
  including both (29,6) and (28,6) corner cases and the float-truncation of the
  `m`/`n` month terms (p/4 as a fraction). Verified against published Easters
  2024-2026.
- moon.cpp lunar math (game_events.rs:369-513) — flmoon, Calendar2Julian,
  Julian2Calendar, nextphase(nph=0) ported with the documented omission of the
  host-DST nudges (KNOWN). China-UTC+8 day roll preserved. Verified against
  published Chinese New Year 2025/2026.
- Positive/negative spawn flips (world.rs:10536-10614 `flip_event_spawns`) →
  `GameEventSpawn`/`GameEventUnspawn`: positive spawn while active, negative
  removed while active, reverse on stop. Negative pool members barred via
  `exclude_*` + reroll rather than direct removal — matches the
  `SetExcludeObject`+pool-update path (C++ 793-799, 905-909).
- Creature-data overrides (world.rs:10342-10469) → `UpdateCreatureData` +
  `Creature::UpdateEntry` + `ApplyGameEventSpells`: entry swap changes the guid
  via a preloaded variant, model/equipment broadcast on the live creature,
  original snapshotted and restored at end. First-active-event selection
  (world.rs:10273-10283 `.find(applied_events.contains)`) matches
  `GetCreatureUpdateDataForActiveEvent` (C++ 993-1015).
- Event spell cast/lift (world.rs:10513-10528) → `ApplyGameEventSpells`: start
  spell cast on apply / removed on lift, end spell the inverse.
- Mid-event respawn re-applies the active guise (world.rs:10269-10284) →
  reference's `Creature::Create` applying GameEventCreatureData.
- Quest gating (world.rs:22500-22504 `quest_event_open`) → `UpdateEventQuests` /
  default-inactive quest state: an event-gated quest is offerable only while its
  event runs.
- Server-wide driver (`apply_event`, world.rs:9848) for AQ phases / Scourge
  Invasion handles only the positive-spawn flip; these content events use only
  positive `game_event_creature` rows, so omitting the negative/override/pool
  branches is correct for that lane (documented architecture translation, KNOWN).
- Idiom translations: GameEventMgr singleton → owned `Arc<GameEventStore>` +
  per-map evaluation; GUID u64 counters; manager → map-task channel
  (`MapCommand::SetEventActive`). Behavior preserved.

# Deferred (tracked)
KNOWN lists these as "Missing — owners"; not findings:
- Operator-started events (`schedule_type` SERVERSIDE=0) and resume-across-
  restart via `game_event_status` — needs admin interface. The Rust loader maps
  SERVERSIDE to `Schedule::Never` (game_events.rs:149), so these can never
  auto-activate, exactly as KNOWN states.
- `game_event_mail` — needs mail. The C++ `SendEventMails` / `m_gameEventMails`
  table (C++ 555-631, 1073-1096) is not loaded or invoked. Deferred per KNOWN.

# Ledger & tag discrepancies
- Observable side-effects of `ApplyNewEvent`/`UnApplyEvent` that are **not**
  ported and **not** mentioned in KNOWN — these are untracked gaps in the
  partial-port note (not code findings for the implemented surface, but the
  ledger's completeness claim should record them):
  - Event 987 weekly-restart special-case (`ApplyNewEvent`, C++ 738-742:
    `ShutdownServ(... RESTART)` and skip spawns). No equivalent in the Rust
    port. If a `game_event` row 987 exists, the reference triggers a timed
    server restart; the port would instead treat 987 as an ordinary spawn event.
  - Event-announce world text (`ApplyNewEvent`, C++ 746-747:
    `SendWorldText(LANG_EVENTMESSAGE, description)` under
    CONFIG_BOOL_EVENT_ANNOUNCE). No port; players get no "An event has begun"
    chat line.
  - `IsActiveHoliday` / `IsHolidayActive(HolidayIds)` (C++ 1136-1151) — the
    holiday_id column is not loaded (game_events.rs SELECT omits `holiday`) and
    no holiday-active query exists. Anything keyed on holiday id (e.g. holiday-
    gated content checks) cannot consult game events.
  - `OnEventHappened` instance-data hook (C++ 1153-1160) — instances are not
    notified of event start/stop. Relevant only for scripted instances that key
    off events; none in the current content set.
  Recommend adding these four to the UPSTREAM_SYNC "Missing — owners" list so
  the partial-port note is complete.
- All provenance tags in game_events.rs verified against the cited C++ symbols
  and line ranges; schedule_type constants (0/1/11/12/13) match
  GameEventMgr.h `GameEventScheduleType`. No mis-tagged constants found.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in
this file).

# Coverage
- C++ symbols in slice: CheckOneGameEvent, NextCheck, StartEvent, StopEvent,
  LoadFromDB, Initialize(x2), Update, UnApplyEvent, ApplyNewEvent, GameEventSpawn,
  GameEventUnspawn, GetCreatureUpdateDataForActiveEvent, UpdateCreatureData,
  UpdateEventQuests, SendEventMails, GetGameEventId<*>, IsActiveHoliday,
  IsHolidayActive, OnEventHappened, gaussEaster, ComputeEventStartAndEndTime,
  WeeklyEventTimerRecalculation (~25). Mapped via tags/behavior: 21. Not ported
  (deferred/untracked, see above): SendEventMails (deferred), event-987 restart,
  EVENT_ANNOUNCE text, IsActiveHoliday, OnEventHappened. NextCheck has no direct
  analogue (Rust re-checks on a fixed 60s tick instead of computing per-event
  next-delay) — behavior-equivalent for minute-granularity windows.
- Delegated (wow_srp/gtker): none; no wire layout in this slice.
- Tests run: `cargo nextest run -p world-core game_event` → 6 passed, 0 failed.
