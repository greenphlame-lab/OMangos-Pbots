# P2/P3 triage — 23 open findings

- Oracle: `../mangos-classic` @ `2137d9922` (verified).
- Port: `main` @ `0c2baa28`. Working tree clean apart from `crates/content/src/world_scripts/scourge_invasion.rs`
  (+48 lines, unrelated to any finding below) — nothing in the BG / PvP / DBC / guild / petition
  surface reads half-applied.
- Reachability oracle: Postgres `mangos` schema `vanilla` (up), **21,811 rows in `vanilla.character`**;
  client DBCs under `data/dbc/`.
- Result: **2 FIXED, 13 PARTIAL (stay open), 1 REFUTED, 7 still OPEN, 10 recommended for re-tier.**
- Two NEW divergences filed: `bg__BattleGroundWS#F6` and `bg__BattleGroundAV#F8` (Call-to-Arms
  weekend reward values for the other two battlegrounds — see "New findings filed" below).

## Loud flags

### (a) A status marker standing in for a decision

`docs/porting/UPSTREAM_SYNC.md:66` carries the BattleGrounds row at `LEDGER_STATUS = ported` and ends
with **"Missing — owners: nothing material"**. Eleven of the 23 findings triaged here are
battleground gaps, several of them player-observable (no doors during the start countdown, no
offline/deserter removal, no Call-to-Arms weekend rates, no post-match creature freeze). That row is
a status marker, **not** an intentional-divergence decision. `docs/porting/M4I_AUDIT.md:121-150`
holds exactly ONE entry in "Intentional divergences" (environmental fire absorb) and its preamble
says "Anything not listed here is a bug, not a choice". **No BG finding here is `ACK`-able.** The row
should either drop to `partial` and enumerate these under "Missing — owners", or the gaps should be
closed.

Four reports also decline their own findings in prose — `bg__BattleGroundQueue#F4` ("Acceptable as a
documented simplification… Do NOT apply"), `guilds__Guild#F3` ("Do NOT apply"),
`handlers__GuildHandler#F2` ("Do NOT apply"), `dbc__DBCStores#F1` ("Suggested fix: none required").
Same author declining the same finding is not a decision on the record; all four stay open
(one, `dbc__DBCStores#F1`, is actually *wrong in its own reasoning* — see below).

### (b) Suggested fixes that would themselves regress

1. **`bg__BattleGround_base#F2`** — "apply the deserter penalty on logout" would be a regression.
   The port **already** casts Deserter (26013) on leaving via the exit portal
   (`crates/world-core/src/world/battlegrounds.rs:1005-1014`). Upstream does **not** penalise a
   logout immediately: `BattleGround::EventPlayerLoggedOut` (`BattleGround.cpp:1323-1334`) only
   queues the player, and the `at_login` deserter bit is written **5 minutes later**
   (`MAX_OFFLINE_TIME`, `BattleGround.cpp:296-306`) if they have not returned —
   `EventPlayerLoggedIn` (`:1298-1316`) cancels it. A naive "deserter on logout" would double-punish
   and remove the reconnect grace. The fix must be a **timer**, not an edge.
2. **`entities__Player_pvp_flagging#F1`** — fixing this "as filed" would preserve an inversion I
   found while reading the oracle (see that section): the port puts `PLAYER_FLAGS_CONTESTED_PVP` on
   the **victim**; upstream puts it on the **aggressor**. Do not port the remaining PvPInfo fields
   without correcting the side.
3. **`bg__BattleGround_base#F1`** — the warmup already exists; re-adding one would double-gate.
   Only doors / start sound / start-position teleport remain.

### (c) A "blocked on infrastructure" claim that is false, twice

Both `petition__PetitionsHandler#F3` and `handlers__GuildHandler#F2` are documented (in source and
in the report) as blocked because "the map task has only the world (`vanilla`) pool and no
characters-DB pool". **This is not true at HEAD**: characters live in the *same* schema and are
already read through `sim.pool` — e.g. `crates/world-core/src/entities/misc_db.rs:212`
(`SELECT guid, race, account_id FROM vanilla.character WHERE lower(name) = lower($1)`) and
`crates/world-core/src/entities/player/load.rs:68`. `GetPlayerTeamByGUID` is one query away in both
places. Neither is `BLOCKED`.

---

# Findings

## bg__BattleGroundAB#F1 — Weekend BG honor/reputation intervals not applied — **OPEN** (re-tier P2→P1)

- **C++ read:** `BattleGroundAB.cpp:410-413` (`Reset`) →
  `m_honorTicks = isBgWeekend ? BG_AB_WEEKEND_HONOR_INTERVAL : BG_AB_NORMAL_HONOR_INTERVAL`.
  Constants checked **by number** in `BattleGroundAB.h:70-73`: 260 / **160** / 160 / **120**.
  `BattleGroundMgr::IsBgWeekend` = `BattleGroundMgr.cpp:720-724` →
  `sGameEventMgr.IsActiveHoliday(BgTypeToWeekendHolidayId(bgTypeId))` (`:689-698`).
- **Rust read:** `crates/world-core/src/bg_ab.rs:29-32` declares only `NORMAL_HONOR_INTERVAL = 260` /
  `NORMAL_REPUTATION_INTERVAL = 160`; `bg_ab.rs:335-341` (`ArathiBasin::default`) pins both. No
  weekend constants, no `IsBgWeekend` call (`rg 'IsBgWeekend|bg_weekend|WEEKEND' crates/ bin/` → 0 hits).
  Unchanged since the report.
- **The report's "blocked on the unimplemented holiday calendar" premise is STALE.** The
  infrastructure now exists: `crates/world-core/src/game_events.rs:275`
  `GameEventStore::is_active_holiday(&applied, holiday) -> bool`, reachable from a map task at
  `crates/world-core/src/world.rs:63949-63956` (`holiday_active`). The fix is a lookup, not a subsystem.
- **Reachability, MEASURED (this is the re-tier):** `vanilla.game_event` entries 18/19/20 are the
  three Call-to-Arms events with `holiday` 283/284/285 (matching `HOLIDAY_CALL_TO_ARMS_AV/WS/AB`),
  `schedule_type = 1`, `occurence = 30240` min, `length = 6240` min, `game_event_time` start
  2020-05-01/08/15 → end 2030-12-31. Each battleground is therefore on Call-to-Arms
  **6240/30240 = 20.6 % of wall-clock time**, forever. This is not a holiday edge case: one match in
  five pays the wrong honor and reputation rate. **Recommend re-tier P2 → P1.**
- **Owning file:** `crates/world-core/src/bg_ab.rs` (+ its construction site in
  `crates/world-core/src/world/battlegrounds.rs`). **Does NOT need `world.rs`.**
- **Scope note:** the identical unported arm exists for WSG (`BattleGroundWS.cpp:527-530`) and AV
  (`BattleGroundAV.cpp:835-847`) and was **not** on the ledger — filed below as
  `bg__BattleGroundWS#F6` and `bg__BattleGroundAV#F8`. Fix all three in one pass.

## bg__BattleGroundAV#F5 — Start-of-match mine yell absent — **OPEN** (re-tier P2→P3)

- **C++ read:** `BattleGroundAV.cpp:297-313` (`Update`) — a one-shot `m_mineYellTimer`
  (`BG_AV_MINE_YELL = 25 * IN_MILLISECONDS`, `BattleGroundAV.h:27`) fires
  `SendBcdToTeam(YELL_MORLOCH_MINE = 10024, …, ALLIANCE)` and
  `SendBcdToTeam(YELL_SNIVVLE_MINE = 10025, …, HORDE)`. Ids verified **by number** at
  `BattleGroundAV.h:463-464`.
- **Rust read:** no mine-yell timer. `grep -n '10024\|10025\|mine_yell\|Morloch\|Snivvle' crates/ bin/`
  finds only unrelated coordinate literals in a bot-location migration. `BgAv::tick`
  (`crates/world-core/src/world/battlegrounds.rs:473-479`) has no such arm.
- **Reachability, measured:** both broadcast texts exist —
  `select id, text from vanilla.broadcast_text where id in (10024,10025)` returns 2 rows
  ("I am here!  And the Irondeep Mine is... MINE!" / "Snivvle is here!  Snivvle claims the Coldtooth
  mine!"). Pure flavour: one monster-yell per match, no state, no reward. **Recommend re-tier P2 → P3.**
- **Fix is cheap:** the herald infrastructure already exists (`av_herald_yell`,
  `crates/world-core/src/world/battlegrounds.rs`), so this is a `Option<Instant>` field on `BgAv`
  plus a branch in `BgAv::tick`.
- **Owning file:** `crates/world-core/src/world/battlegrounds.rs`. **Does NOT need `world.rs`.**

## bg__BattleGroundAV#F7 — No warmup / STATUS_IN_PROGRESS gate — **OPEN (PARTIAL)**

- **Substantially fixed since the report.** A shared warmup now exists (`BgShared.warmup`,
  `crates/world-core/src/world/battlegrounds.rs:162-166`, armed at `:198-201` with
  `BG_WARMUP = Duration::from_mins(2)` matching `BG_START_DELAY_2M = 120000`,
  `BattleGround.h:103`). The banner/flag arms of this finding are closed:
  - WSG flag capture gate: `battlegrounds.rs:575-578` (`if shared.warmup.is_some() { … }`)
  - AB banner gate: `battlegrounds.rs:1239-1241`
  - AV banner gate (`HandlePlayerClickedOnFlag`, `BattleGroundAV.cpp:613-615`):
    `battlegrounds.rs:1481-1484` — `if shared.warmup.is_some() { return true; }`
- **Remaining scope (this is why it stays open):** the two *kill* handlers are still ungated.
  Upstream `BattleGroundAV::HandleKillPlayer` (`BattleGroundAV.cpp:38-41`) and `HandleKillUnit`
  (`:48-52`) both `if (GetStatus() != STATUS_IN_PROGRESS) return;`. The port's
  `BgAv::player_died` (`battlegrounds.rs:1392-1403`, reinforcement −1) and `BgAv::creature_killed`
  (`battlegrounds.rs:1525-…`, general/captain/mine-boss hooks) have **no** `shared.warmup` check.
  `HandleQuestComplete` (`:157-159`) is unported entirely (that is `bg__BattleGroundAV#F2`).
- **Reachability:** the port also does not close the start doors (see `bg__BattleGround_base#F1`), so
  players *can* reach each other during the 2-minute warmup — a kill there really does move the
  reinforcement counter. Not theoretical.
- **Owning file:** `crates/world-core/src/world/battlegrounds.rs`. **Does NOT need `world.rs`.**
- Not a DUP of `bg__BattleGround_base#F1` any more: the base warmup landed, these two call sites did not.

## bg__BattleGroundHandler#F5 — Battleground player-positions handler missing — **OPEN (PARTIAL)** (re-tier P2→P3)

- **Half fixed.** The opcode is handled now: `bin/vanilla-world/src/server.rs:2155-2156` →
  `crates/world-core/src/world.rs:8279` → `world.rs:15533` →
  `world.rs:51705-51713` `send_bg_player_positions`, which writes `u32(0)` + `u8(0)` and sends
  `OPCODE_MSG_BATTLEGROUND_PLAYER_POSITIONS = 0x02E9` (`world.rs:416`).
- **Faithful for AB/AV**: matches the `case BATTLEGROUND_AB: case BATTLEGROUND_AV:` default arm at
  `BattleGroundHandler.cpp:306-315` exactly, including the `!bg` early return
  (`world.rs:51706` `if self.current_bg_type().is_none() { return; }` vs `:263-265`).
- **Remaining scope:** the `case BATTLEGROUND_WS:` arm (`BattleGroundHandler.cpp:267-305`) — the
  same-team `guid + x + y` list with a back-patched count, then `u8(carrier?1:0)` and the carrier's
  `guid + x + y`. The port always sends the empty default in WSG, so the minimap teammate/flag-carrier
  dots never appear. The doc comment at `world.rs:51701-51704` self-describes this as "a minimap
  nicety" — a source comment, not a recorded decision.
- **Reachability:** WSG only, cosmetic minimap overlay, no state or reward. **Recommend re-tier P2 → P3.**
- **Owning file:** `crates/world-core/src/world.rs:51705`. **NEEDS `world.rs`.**

## bg__BattleGroundHandler#F8 — Port-accept omits STATUS_IN_PROGRESS, resurrect, taxi interrupt — **OPEN (PARTIAL)**

- **One of three sub-claims fixed.** `BgStatusKind::InProgress { time_to_autoleave_ms,
  time_since_start_ms }` now exists (`crates/world-core/src/bg.rs:230-234`) and is encoded by
  `bg::status_body` (`bg.rs:285-288`); it is sent from `poll_battleground_status`
  (`crates/world-core/src/world/battlegrounds.rs:3204-3215`) when the player is standing on a BG map.
- **Remaining scope (all still absent):** re-read `BattleGroundHandler.cpp:450-485` —
  1. `if (!player->IsAlive()) { ResurrectPlayer(1.0f); SpawnCorpseBones(); }` — not done;
  2. `player->TaxiFlightInterrupt();` — not done;
  3. the `STATUS_IN_PROGRESS` `SMSG_BATTLEFIELD_STATUS` carrying `bg->GetStartTime()` sent **at
     accept, before** `SendToBattleGround` — the port only sends it later, reactively, when the
     client polls `CMSG_BATTLEFIELD_STATUS`.
  The accept path is `battlegrounds.rs:3314-3350` (`BgRequest::Port { accept: true }` →
  `handle.enter_battleground`) and the map side is `crates/world-core/src/world.rs:15490-15505`
  (`MapCommand::EnterBattleground`), which stamps `instance_id` + `bg_entry_point` and far-teleports —
  nothing else.
- **Concrete divergence:** accept the port while dead → you enter the battleground as a ghost;
  accept mid-taxi → you keep flying.
- **Owning files:** `crates/world-core/src/world/battlegrounds.rs` (status packet) **and**
  `crates/world-core/src/world.rs:15490` (resurrect + taxi interrupt on the map side). **NEEDS `world.rs`.**

## bg__BattleGroundQueue#F4 — Matcher always forms balanced teams, never refills — **OPEN** (unchanged)

- **C++ read:** `BattleGroundQueue.cpp:494-569` (`FillPlayersToBg`), the `abs(ali-horde) > 2` reject
  at `:682` in `CheckNormalMatch`, and the `Update` free-slot top-up loop at `:790-827`
  (`GetFreeSlotsForTeam` over `STATUS_WAIT_JOIN`/`STATUS_IN_PROGRESS` instances).
- **Rust read:** `crates/world-core/src/bg.rs:649-677` (`BgQueue::form_matches`) —
  `let take = queue.alliance.len().min(queue.horde.len()).min(max);` then drains `take` from each
  side. Exactly-equal teams, always. `form_and_invite_battlegrounds`
  (`crates/world-core/src/world/battlegrounds.rs:3425`) allocates a fresh instance every time; there
  is no free-slot scan. Verbatim unchanged from the report.
- **Verdict rationale:** the report's own "Acceptable as a documented simplification… Do NOT apply"
  is the author declining their own finding — not a decision in `M4I_AUDIT.md` or a
  `UPSTREAM_SYNC.md` "Missing — owners" row. Stays open. If someone wants to accept it, that is a
  human's call to write down.
- **Owning file:** `crates/world-core/src/bg.rs` + `crates/world-core/src/world/battlegrounds.rs`.
  **Does NOT need `world.rs`.**

## bg__BattleGroundWS#F3 — Post-capture flag respawn is instant — **OPEN (PARTIAL)**

- **Main claim FIXED.** `WSG_FLAG_RESPAWN_TIME: Duration = Duration::from_secs(23)`
  (`crates/world-core/src/world.rs:10725-10726`, matching `BG_WS_FLAG_RESPAWN_TIME = 23 *
  IN_MILLISECONDS`, `BattleGroundWS.h:30`). The `Captured` arm now defers the respawn:
  `crates/world-core/src/world/battlegrounds.rs:1870-1877` —
  `self.flag_respawn_at.push((enemy, Instant::now() + WSG_FLAG_RESPAWN_TIME));` — drained by
  `respawn_pending_flags` (`battlegrounds.rs:441-454`) into `respawn_base_flag` (`:666-675`).
  The flag's world state is set to `WSG_FLAG_ICON_INVISIBLE` (= 1 = `BG_WS_FLAG_STATE_ON_BASE`) at
  `:1878-1882`, which is correct.
- **Remaining scope:** `RespawnFlagAtBase(team, wasCaptured = true)` (`BattleGroundWS.cpp:102-122`)
  additionally does `SendMessageToAll(LANG_BG_WS_F_PLACED, CHAT_MSG_BG_SYSTEM_NEUTRAL)` and
  `PlaySoundToAll(BG_WS_SOUND_FLAGS_RESPAWNED)` (8232). Neither is emitted —
  `respawn_base_flag` only re-adds the gameobject and refreshes observers.
- **Fix is ~3 lines:** both helpers already exist next door —
  `bg_system_message_to_all` and `MapState::play_sound_to_all`
  (used at `battlegrounds.rs:1975-2081`).
- **Owning file:** `crates/world-core/src/world/battlegrounds.rs:666`. **Does NOT need `world.rs`.**

## bg__BattleGround_base#F1 — Start-delay countdown state machine absent — **OPEN (PARTIAL)**

- **Mostly FIXED.** `BgShared.warmup: Option<BgWarmup>` (`battlegrounds.rs:162-166`), armed for
  2 minutes at construction (`:198-201`), ticked by `tick_warmup` (`:297-342`):
  - the countdown announces at 1 min and 30 s and then "The Battle for X has begun!"
    (`:307-338`) — and correctly **suppresses the 2-minute message**, matching
    `m_startMessageIds[BG_STARTING_EVENT_FIRST] = 0` in all three ctors
    (`BattleGroundWS.cpp:31`, `BattleGroundAB.cpp:31`, `BattleGroundAV.cpp:32`) and the
    `if (m_startMessageIds[FIRST])` guard at `BattleGround.cpp:386-387`;
  - `SetStatus(STATUS_IN_PROGRESS)` is modelled by `self.warmup = None` (`:309`);
  - objectives are inert during the warmup (`:577`, `:1240`, `:1482`).
- **Remaining scope, re-read against `BattleGround.cpp:354-431`:**
  1. **The doors.** `StartingEventCloseDoors()` / `StartingEventOpenDoors()` (`:385`, `:408`;
     WSG's is `BattleGroundWS.cpp:74-83` → `OpenDoorEvent(BG_EVENT_DOOR)`) are unported —
     `grep -n 'door\|Door' crates/world-core/src/world/battlegrounds.rs` finds only prose in
     comments. Players are physically free during the whole 2-minute warmup, which is what makes
     `bg__BattleGroundAV#F7`'s ungated kill handlers reachable.
  2. **`PlaySoundToAll(SOUND_BG_START)`** — id checked by number: `SOUND_BG_START = 3439`
     (`BattleGround.h:54`). `grep -n '3439' crates/world-core/` → 0 hits.
  3. **The `STATUS_WAIT_JOIN` valid-start-position teleport** (`BattleGround.cpp:355-377`,
     `GetStartMaxDist` + `CHECK_PLAYER_POSITION_INVERVAL`) — unported.
  - Not a gap: `LANG_BG_STARTED_ANNOUNCE_WORLD` (`:432`) is gated on
    `CONFIG_BOOL_BATTLEGROUND_QUEUE_ANNOUNCER_START`, which defaults **false**
    (`World.cpp:717`), so its absence is faithful to a stock server.
- **Owning file:** `crates/world-core/src/world/battlegrounds.rs`. **Does NOT need `world.rs`.**

## bg__BattleGround_base#F2 — AFK / deserter / offline-player removal not ported — **OPEN (PARTIAL)**

- **Two sub-claims FIXED:**
  - a departing WSG flag carrier now returns the flag — `crates/world-core/src/world.rs:62634-62639`
    calls `wsg.player_left(...)` on the logout path, implemented at
    `crates/world-core/src/world/battlegrounds.rs:611-…` (upstream `BattleGroundWS::RemovePlayer`);
  - Deserter (26013, id verified by number at `battlegrounds.rs:2875-2878` against
    `SharedDefines.h SPELL_ID_BATTLEGROUND_DESERTER`) is cast on leaving a still-live match via the
    exit portal — `battlegrounds.rs:1005-1014`, gated on `config.battleground.cast_deserter`,
    matching upstream's `Battleground.CastDeserter` config gate.
- **Remaining scope:** the **offline queue**. `BattleGround::EventPlayerLoggedOut`
  (`BattleGround.cpp:1323-1334`) pushes to `m_offlineQueue` with
  `offlineRemoveTime = now + MAX_OFFLINE_TIME`; `BattleGround::Update` (`:294-311`) then, on expiry,
  writes `at_login |= AT_LOGIN_ADD_BG_DESERTER` to the characters row and `RemovePlayerAtLeave`s;
  `EventPlayerLoggedIn` (`:1298-1316`) cancels it. `grep -n 'deserter\|MAX_OFFLINE\|offline_queue\|at_login'`
  over `battlegrounds.rs` shows no offline queue at all. Also unported: the AFK-flag clear in
  `BattleGround::AddPlayer` (`:1229-1232`).
- **See flag (b) 1: do NOT implement this as "deserter on logout".** Upstream gives a 5-minute
  reconnect grace and only then writes an `at_login` bit consumed at the *next* login.
- **Owning files:** `crates/world-core/src/world/battlegrounds.rs` (timer) +
  `crates/world-core/src/world.rs` (the logout hook at `:62634` and the `at_login` persist).
  **NEEDS `world.rs`.**

## bg__BattleGround_base#F3 — No per-player score model or SMSG_PVP_LOG_DATA — **OPEN (PARTIAL)** (re-tier P2→P3)

- **Main claims FIXED.** `bg::BgPlayerScore` exists with `killing_blows` / `honorable_kills` /
  `deaths` / `bonus_honor` (`crates/world-core/src/bg.rs:498-520`); `BgShared.scores` +
  `score_mut` (`crates/world-core/src/world/battlegrounds.rs:940-950`);
  `broadcast_pvp_log_data` (`:937`, packet built at `:2265-2275` writing
  `killing_blows` then `honorable_kills`) over `OPCODE_MSG_PVP_LOG_DATA`; fired at
  `EndBattleGround` (`:933-937`) and on a WSG win (`:1916`). Killing blow + death are credited at
  `crates/world-core/src/world.rs:38358-38365`; honorable kills at `world.rs:51046-51051`;
  flag captures at `battlegrounds.rs:1908-1911`.
- **Remaining scope — the fan-out semantics.** Upstream `BattleGround::HandleKillPlayer`
  (`BattleGround.cpp:1828-1852`) credits an honorable kill to **every same-team battleground player
  at `IsAtGroupRewardDistance`**, unconditionally. The port hangs the credit off
  `award_honorable_kill` (`world.rs:50974-51051`), whose recipient list is
  `kill_honor_recipients` (`world.rs:50907-50925`) = **the killer's group only**, and which
  short-circuits entirely on the same-faction / trivial-level / `AURA_NO_PVP_CREDIT` gates
  (`world.rs:50986-51005`). So: an ungrouped teammate standing on the kill gets no scoreboard HK,
  and a trivial-level or Honorless-Target kill credits nobody, where upstream credits everyone
  nearby. Also unported: `player->SetFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_SKINNABLE)` on the victim
  (`BattleGround.cpp:1851`).
- **Re-tier:** the scoreboard exists and populates; what is left is a credit-attribution nuance on
  one column. **Recommend re-tier P2 → P3.**
- **Owning file:** `crates/world-core/src/world.rs:50907` / `:51046`. **NEEDS `world.rs`.**

## bg__BattleGround_base#F6 — EndBattleGround win sound + winner broadcast incomplete — **OPEN (PARTIAL)**

- **Two sub-claims FIXED**, ids verified by number against `BattleGround.h`:
  - `SOUND_ALLIANCE_WINS = 8455` / `SOUND_HORDE_WINS = 8454`
    (`crates/world-core/src/world/battlegrounds.rs:2902-2903`), played **to the winning team only**
    at `battlegrounds.rs:814-837` — matching `PlaySoundToTeam(..., winner)` (`BattleGround.cpp:722-741`);
  - the winner broadcast with the AV suppression: `battlegrounds.rs:840-848` —
    `if bg_type != AlteracValley { "The Alliance wins!" / "The Horde wins!" }`, matching
    `if (winmsg_id && GetTypeId() != BATTLEGROUND_AV)` (`BattleGround.cpp:857-859`).
- **Remaining scope, re-read at `BattleGround.cpp:770-808`:**
  1. the end-of-match creature freeze — every non-`IsClientControlled` creature gets
     `SetImmuneToNPC(true) + SetImmuneToPlayer(true) + SetStunned(true)` (`:770-779`);
  2. the per-player pass (`:781-808`) — remove Spirit of Redemption, then
     `if (!IsAlive()) { ResurrectPlayer(1.0f); SpawnCorpseBones(); } else { CombatStop(); }`.
     Upstream's own comment says the `CombatStop` exists "cause else in av some creatures will kill
     the players at the end". `grep -n 'combat_stop\|SetStunned\|immune'` over `battlegrounds.rs`
     shows neither. The port has a 30 s spirit-healer revive pulse (`tick_revive`, `:400`) but no
     end-of-match sweep.
- **Owning file:** `crates/world-core/src/world/battlegrounds.rs` (`bg_reward_end_of_match`, `:775`).
  **Does NOT need `world.rs`.**

## dbc__DBCStores#F1 — `spell_duration_ms` collapses -1 to 0 — **OPEN** (the finding's own reasoning is wrong)

The report concludes "This is NOT observable… the merge is intentional… Suggested fix: none
required." **That conclusion does not survive reading the oracle.**

- **C++ read:** `SpellMgr.cpp:56-64` `GetSpellDuration` returns `-1` for the sentinel row, `0` for a
  missing row — as the report says. But the consumer distinguishes them:
  `SpellAuraHolder::SpellAuraHolder` (`SpellAuras.cpp:5179-5182`) sets
  `m_permanent = true` only `if (m_maxDuration == -1 || (m_isPassive && spellproto->DurationIndex == 0))`.
  A **non-passive** aura with duration 0 is therefore **not** permanent, and
  `Unit::_UpdateSpells` (`Unit.cpp:4135`) removes it on the next tick:
  `if (!(holder->IsPermanent() || holder->IsPassive()) && holder->GetAuraDuration() == 0)`.
- **Rust read:** `crates/dbc/src/lib.rs:1624-1631` maps `-1 → 0`; `crates/world-core/src/auras.rs:575-576`
  then treats `0` as permanent (`expires_at: (duration_ms > 0).then(...)`), on the live path
  `crates/world-core/src/world/aura_state.rs:491`. So a non-passive `DurationIndex = 0` aura that
  upstream drops immediately **never expires** in the port.
- **Reachability, MEASURED (this is what the report guessed at):**
  - `data/dbc/SpellDuration.dbc` parsed directly: 82 rows, **exactly one** carries `-1` — row id 21.
  - `select durationindex, count(*) from vanilla.spell_template where durationindex in (0,21) group by 1`
    → index **21: 6,145 spells** (correctly permanent either way — no divergence), index
    **0: 11,007 spells**.
  - The divergent subset — non-passive (`attributes & 64 = 0`) with an aura effect and
    `durationindex = 0` — is **8 spells**: 10451 Implosion, 12332 Lathoric the Black,
    19770 Gizelton Caravan, 20939 Undying Soul, 24402 Deafened, 29127 Maypole Buff,
    29154 Dummy Stoneskin (+1 unnamed). None is a levelling player's button.
- **Verdict:** real but tiny; P3 is the right tier and it stays there. The value of this entry is
  that the *stated* justification ("no construction diverges") is false and should not be reused.
- **Owning files:** `crates/dbc/src/lib.rs:1624` + `crates/world-core/src/world/aura_state.rs:491`
  (the caller must learn the passive/non-passive split). **Does NOT need `world.rs`.**

## dbc__DBCStores#F2 — `GetTalentSpellCost`/`Pos` exist only as inlined logic — **REFUTED**

- **C++ read:** `DBCStores.cpp:614-634` — `GetTalentSpellPos` is a map lookup;
  `GetTalentSpellCost(pos)` returns `pos->rank + 1`.
- **Rust read:** the port does **not** merely inline this — it has the dedicated accessor
  `Dbc::talent_rank_weight(spell) -> Option<u32>` (`crates/dbc/src/lib.rs:695-701`), backed by the
  `talent_rank_weights` index built at `crates/dbc/src/lib.rs:110` and `:200` ("each non-zero rank
  spell maps to `rank_index + 1`"), used at `crates/world-core/src/world.rs:11437-11441` to
  reconstruct `used_talent_count` on login. Value semantics are identical (`rank_index + 1`).
- This is a manager-singleton → owned-service idiom translation with no behavioural delta — exactly
  what the report itself concluded ("Suggested fix: none"). It should never have been ledgered as a
  finding. **REFUTED.**

## duel__DuelHandler#F2 — Pre-start logout sends no winner packet — **OPEN** (unchanged)

- **C++ read:** `Player::CleanupsBeforeDelete` (`Player.cpp:706-712`) calls
  `DuelComplete(DUEL_FLED)` **unconditionally** — and `DuelComplete` (`Player.cpp:7020-7040`) has
  **no** started/`startTime` guard, only `if (!duel) return;`. Because `DUEL_FLED != DUEL_INTERRUPTED`
  it always emits `SMSG_DUEL_WINNER` with reason byte 1 (fled).
- **Rust read:** `crates/world-core/src/world.rs:62359-62372` (`drop_session_state`) —
  ```
  let started = ... .is_some_and(|duel| duel.started);
  if started { self.duel_complete(key, DuelOutcome::Decided(guid, DuelWinnerReason::Fled)); }
  else       { self.duel_complete(key, DuelOutcome::Interrupted); }
  ```
  Unchanged since the report; only the line numbers moved (report cited `34442-34451`).
- **Fix:** drop the `started` branch on the *logout* path only — the `CMSG_DUEL_CANCELLED` handler
  (`DuelHandler.cpp:75-95`) is genuinely `DUEL_INTERRUPTED` and is already faithful. One-line change.
- **Owning file:** `crates/world-core/src/world.rs:62361`. **NEEDS `world.rs`.**

## entities__Player_pvp_flagging#F1 — PvP-flag / contested state machine not ported — **OPEN (PARTIAL)** (re-tier P2→P1)

- **Most of the machine is now ported**, and the flag values check out **by number**:
  `UNIT_FLAG_PVP = 0x0000_1000` (`crates/world-core/src/entities.rs:499` vs `Unit.h:478`),
  `PLAYER_FLAGS_CONTESTED_PVP = 0x0000_0100` and `PLAYER_FLAGS_PVP_DESIRED = 0x0000_0200`
  (`entities.rs:501,507` vs `Player.h:377-378`). Present:
  - `PvpInfo` with 4 of upstream's 6 fields (`entities.rs:513-523`);
  - `update_pvp` / `update_pvp_contested` with the 300000 / 30000 refreshes and the
    "only drop at 0 or when overriding" shape (`world.rs:27768-27817`) — faithful to
    `Player.cpp:17879-17933`;
  - the drop-timer decay with the correct freeze set (`tick_pvp_timers`, `world.rs:27823-27847`);
  - `SetPvP` propagating to the active pet (`world.rs:27718-27723`);
  - the `UpdateZone` `AREATEAM_ALLY/HORDE/NONE` + capital + PvP-realm gate
    (`world.rs:50816-50836`), matching `Player.cpp:6940-6958`.
- **REMAINING SCOPE — and one of the two sub-claims is INVERTED, which is new information:**
  1. **The contested flag is on the wrong player.** Upstream:
     `Unit::SetInCombatWithVictim` — *"we are the aggressor"* — does
     `UpdatePvP(true); UpdatePvPContested(true);` (`Unit.cpp:8156-8161`), while
     `Unit::SetInCombatWithAggressor` — *"we are the victim"* — does `UpdatePvP(true)` **only**
     (`Unit.cpp:8085-8090`). The port has it the other way round:
     `crates/world-core/src/world.rs:27475-27482`
     ```
     self.flag_pvp_combat(attacker_owner, false);   // attacker: no contested
     self.flag_pvp_combat(target_owner,  true);     // victim:   contested
     ```
     (`flag_pvp_combat`, `world.rs:27543-27551`, sets contested when its bool is true;
     `update_pvp_contested(.., true, ..)` has exactly one call site, `world.rs:27549`).
     `PLAYER_FLAGS_CONTESTED_PVP` is what makes enemy-faction guards attack you — so in the port,
     **being attacked** makes you guard-attackable and **attacking** does not. This is the opposite
     of retail.
  2. The `aggressor->IsPvP()` / `victim->IsPvP()` precondition on both edges is absent (the port
     flags on any player-vs-player hit).
  3. `Unit::SetInCombatWithAssisted` (`Unit.cpp:8099-8137`) — the healer/assist edge, including the
     `if (assistedPlayer->IsPvPContested()) UpdatePvPContested(true)` propagation — is unported
     (`grep -n 'assist'` finds no PvP arm).
  4. `PvPInfo::inPvPCapturePoint` and `isPvPFlagCarrier` are omitted from the freeze set
     (self-documented at `entities.rs:509-512` — a source comment, not a recorded decision), so a
     WSG flag carrier's or an EP-tower occupant's 5-minute timer ticks down where upstream freezes it.
  5. `UpdateVisibilityAndView()` on the first contested set (`Player.cpp:17920`) is not called.
- **Re-tier:** sub-claim 1 is a live, everyday inversion affecting every open-world PvP engagement
  across 21,811 characters, not a corner. **Recommend re-tier P2 → P1.** See flag (b) 2 — a fixer
  who only ports the *missing* pieces will leave the inversion in place.
- **Owning file:** `crates/world-core/src/world.rs:27475` (+ `:27543`). **NEEDS `world.rs`.**

## gm__commands#F3 — Many in-world GM commands absent and untracked — **OPEN (PARTIAL)** (re-tier P2→P3)

- **~95 % closed since the report.** Extracting every dispatched literal from
  `crates/world-core/src/commands.rs` yields **116** top-level commands. Every single item the
  report listed under `.modify` is now present (`rage`, `energy`, `swim`, `bwalk`, `aspeed`,
  `faction`, `tp`, `mount`, `honor`, `rep`, `drunk`, `standstate`, `morph`, `gender`, and the whole
  stat/resist/`ap`/`crit`/`haste`/`block`/`dodge`/`parry` block), as are `demorph`, `dismount`,
  `damage`, `kill`, `taxicheat`, `explorecheat`, `showarea`/`hidearea`, `waterwalk`, `maxskill`,
  `start`, `recall`, `distance`, `guid`, `itemmove`, `linkgrave`/`neargrave`, `additemset`, `bank`,
  `stable`, `groupgo`, `pinfo`, `combat`. Sub-tables are broad too: `.npc` has
  `setmovetype/move/factionid/flag/changelevel/setmodel/spawndist/spawntime/follow/tame/say/yell/whisper/textemote/playemote/tempspawn/evade/despawn`;
  `.gobject` has `move/turn/near/target/activate/despawn`; `.go` has
  `creature/object/grid/taxinode/trigger/warp/xy/next`; `.learn` has
  `all_default/all_lang/all_myclass/all_recipes/all_crafts`; `.lookup` has
  `faction/itemset/event/pool/taxinode`; `.gm` has `fly/visible`.
- **Remaining scope**, each cross-checked against `Chat.cpp` by name and security tier:
  `.save` (`Chat.cpp:978`, **SEC_PLAYER** — the most reachable one), `.saveall` (`:979`),
  `.los` (`:976`), `.go zonexy` (`:318`), `.npc allowmove` (`:535`),
  `.npc additem`/`.npc delitem` (`:539`), and the `.cast back|dist|self|target` sub-table
  (`:144-147`). Verified absent by `grep -c` over `commands.rs` (0 hits each).
- **Re-tier:** eight residual commands, all admin/debug, none content-blocking.
  **Recommend re-tier P2 → P3.**
- **Owning files:** `crates/world-core/src/commands.rs` (parse) + handlers in
  `crates/world-core/src/world.rs`. **NEEDS `world.rs`.**

## gmticket__GMTicketHandler#F3 — >255-byte message does not kick — **OPEN (PARTIAL)** (re-tier P2→P3)

- **The security boundary is FIXED.** `bin/vanilla-world/src/gmticket.rs:52-56` declares
  `MAX_TICKET_TEXT_BYTES: usize = 255` (tagged to `ChatHandler::CheckChatMessage`) and both write
  paths reject before touching the DB: `:144-145` (create) and `:195-196` (update). The unbounded
  `text` column can no longer be stuffed.
- **Remaining scope:** upstream `WorldSession::CheckChatMessage` (`ChatHandler.cpp:55-60`) does
  `KickPlayer(); return false;` — it **disconnects**. The port returns the error code and leaves the
  session up. The optional escape-sequence arm (`:71-83`) is gated on
  `CONFIG_UINT32_CHAT_STRICT_LINK_CHECKING_SEVERITY`, so its absence is faithful by default.
- **Re-tier:** what remains is the kick semantics on a rejected packet, not a data-integrity hole.
  **Recommend re-tier P2 → P3.**
- **Owning file:** `bin/vanilla-world/src/gmticket.rs` + `bin/vanilla-world/src/server.rs:1139`.
  **Does NOT need `world.rs`.**

## guilds__Guild#F3 — No golden byte tests for any guild opcode — **OPEN** (unchanged)

- **Verified still true.** `SMSG_GUILD_ROSTER` / `SMSG_GUILD_QUERY_RESPONSE` / `SMSG_GUILD_EVENT` /
  `SMSG_GUILD_INFO` are constructed only in `crates/world-core/src/world/guild_state.rs`
  (`:569`, `:608`, `:638`, `:1240`) through the gtker typed crate. A repo-wide grep for those
  opcode names finds exactly one file — no test module, no `crates/wire/tests` directory at all.
- **Why it matters concretely:** `MEMORY` records that `wow_world_messages` has mis-encoded 1.12
  layouts before; the roster's online/offline member split (`Guild::Roster`, `Guild.cpp:758`) is
  precisely the shape that breaks silently on a crate bump. The report's own F1 was a roster bug.
- **Verdict rationale:** the report's "Do NOT apply" is the author declining their own finding, not
  a decision in `M4I_AUDIT.md`. Stays open.
- **Owning file:** a new test file (e.g. `crates/world-core/tests/guild_golden.rs`).
  **Does NOT need `world.rs` — fully parallelisable.**

## handlers__GuildHandler#F2 — Accept cross-faction gate uses any online member's team — **OPEN** (re-tier P2→P3)

- **C++ read:** `GuildHandler.cpp:221-223` compares `player->GetTeam()` against
  `sObjectMgr.GetPlayerTeamByGUID(guild->GetLeaderGuid())`, which derives the team from the
  **leader's stored race** and works offline.
- **Rust read (relocated — the report's `world.rs:8234` and `:7997` are stale):**
  `crates/world-core/src/world/guild_state.rs:1178-1182` gates on
  `guild_team(registry, online, guild_id)`; `guild_team` (`guild_state.rs:709-719`) resolves
  `online.get(&guild.leader).or_else(|| guild.members.iter().find_map(|m| online.get(&m.guid)))`
  and returns `None` when nobody is online — the `if let Some(...)` then short-circuits and the
  gate is skipped. Unchanged.
- **NOT BLOCKED** (see flag (c)): `vanilla.guild_member` has no `race` column (verified: guild_id,
  player_guid, player_name, rank_id, level, class, zone, account_id, notes, logout_unix), **but**
  `vanilla.character` does and is read through the same pool at
  `crates/world-core/src/entities/misc_db.rs:212`. Cheapest faithful fix: persist the guild's team
  on the `vanilla.guild` row at creation, or add the one-row race lookup.
- **Reachability, measured:** 92 rows in `vanilla.guild`. The window additionally requires a
  *cross-faction* pending invite, which the invite gate already refuses
  (`guild_state.rs`, upstream `GuildHandler.cpp:114-119`) — so this is defence-in-depth, not a live
  exploit. **Recommend re-tier P2 → P3.**
- **Owning file:** `crates/world-core/src/world/guild_state.rs:709`. **Does NOT need `world.rs`.**

## outdoor_pvp__OutdoorPvP#F1 — Capture-point filter ignores `CanUseCapturePoint()` — **OPEN (PARTIAL)** (re-tier P2→P3)

- **Mostly FIXED, and the Rust moved file** (report cited `world.rs:30581`; it now lives in
  `crates/world-core/src/world/continent.rs:55-92`, `tick_one_capture_point`). Against
  `Player::CanUseCapturePoint` (`Player.cpp:6892-6901`), 5 of 8 predicates are now enforced:
  - PvP-flagged — `continent.rs:78` `player.unit_flags & entities::UNIT_FLAG_PVP != 0`
  - not GM — `:88` `!world.sim.gm.mode.contains(&guid)`
  - not on a taxi — `:89` `!world.sim.transport.taxi_flights.contains_key(&guid)`
  - not stealthed — `:90` `world.sim.aura.stealth_strength_via_auras(guid).is_none()`
  - in radius — `:77`
- **Remaining scope:**
  1. **`IsAlive()` is approximated by `player.health > 0`** (`continent.rs:76`). In this port a
     released ghost has **health 1** plus `PLAYER_FLAGS_GHOST` — `Player::is_dead`
     (`crates/world-core/src/entities.rs:604-610`) exists precisely to express that, and the filter
     does not use it. A ghost on a corpse run through an EP tower still moves the slider.
  2. `!HasInvisibilityAura()` — invisibility auras are unmodelled (noted in-source at `:67`).
  3. `!HasMovementFlag(MOVEFLAG_FLYING)`.
  4. The `|| sWorld.IsPvPRealm()` alternative to `IsPvP()` is dropped (the port always demands the
     flag). Benign on a PvE realm, arguably benign on PvP too since contested zones auto-flag.
- **Reachability, measured:** `gameobject_template` has 16 `type = 29` (capture point) rows, of
  which only **5 have live `gameobject` spawns** — the four Eastern Plaguelands towers
  (181899 ×2, 182096, 182097, 182098); the ten TBC entries have 0 spawns.
  **Recommend re-tier P2 → P3.**
- **Owning file:** `crates/world-core/src/world/continent.rs:76`. **Does NOT need `world.rs`.**

## petition__PetitionsHandler#F3 — Petition-sign rejections diverge — **OPEN (PARTIAL)** (re-tier P2→P3)

- **The report already carries a "Resolution" block and it checks out.** In
  `crates/world-core/src/world/petition_ops.rs:248-330` (`petition_sign`; the report's
  `world.rs:29055` is stale) the branches now run in upstream order own → faction → guild → invited,
  matching `PetitionsHandler.cpp:349-369`:
  - own petition → bare `return`, no packet (`:257-261`);
  - cross-faction → `SMSG_GUILD_COMMAND_RESULT { Create, GuildNotAllied }` (`:273-288`);
  - already in a guild → `{ Invite, AlreadyInGuildS }` (`:308-315`);
  - already invited → `{ Invite, AlreadyInvitedToGuildS }` (`:316-324`).
  The cross-map owner lookup goes through `WorldCommand::PlayerPetitionInfo` (`world.rs:9003-9006`).
- **Remaining scope:** the cross-faction gate is skipped when the **petition owner is offline**
  (`petition_ops.rs:269-273`) — upstream's `GetPlayerTeamByGUID` reads the characters row and works
  offline.
- **The in-source "needs a characters pool threaded into the map task" justification is FALSE**
  (flag (c)): `petition_sign` already queries the same pool three lines up
  (`petition::load(&world.sim.pool, petition)`, `:249`), and `vanilla.character` — which carries
  `race` — is read from that pool at `crates/world-core/src/entities/misc_db.rs:212`. This is one
  `SELECT race FROM vanilla.character WHERE guid = $1`, **not** a shared-struct change.
- **Reachability:** requires signing an offline cross-faction player's charter — narrow.
  **Recommend re-tier P2 → P3.**
- **Owning file:** `crates/world-core/src/world/petition_ops.rs:269`. **Does NOT need `world.rs`.**

## world__World_lifecycle#F1 — No duplicate-account session kick — **FIXED**

- **Rust, at HEAD:** `crates/world-core/src/world.rs:11676-11691`, inside the `WorldCommand::Login`
  arm, tagged `upstream: World::AddSession_ → RemoveSession`:
  ```
  let stale: Vec<ObjectGuid> = online.iter()
      .filter_map(|(&other, entry)| (entry.account_id == account_id && other != guid).then_some(other))
      .collect();
  for other in stale {
      if let Some(entry) = online.get(&other) { let _ = entry.session.send(Outgoing::Disconnect); }
  }
  ```
  executed **before** `online.insert(player.guid, …)` at `:11692`. The finding's stated Difference —
  "two `OnlinePlayer` entries for one account" — can no longer occur.
- **Residual, not part of this finding's Difference:** upstream's `RemoveSession`
  (`World.cpp:200-213`) returns `false` while the incumbent is still `PlayerLoading()`, in which case
  `AddSession_` (`:236-241`) kicks the *newcomer* instead. The port always evicts the incumbent.
  That race window is architecturally different here (`online` is only populated after the character
  loads) and is a fair follow-up, not a re-open of F1.
- **Owning file:** `crates/world-core/src/world.rs` (no work needed).

## world__World_lifecycle#F2 — SendDefenseMessage narrowed to same-continent — **FIXED**

- **Rust, at HEAD:** the map side no longer fans out locally —
  `crates/world-core/src/world.rs:51215-51220` (`send_defense_message`) delegates to
  `script_services.world.defense_message(zone_id, message)` (`world.rs:10090-10094`), which sends
  `WorldCommand::DefenseMessage` (`:9390-9391`). The world registry handles it at
  `crates/world-core/src/world.rs:12823-12840`, building `SMSG_DEFENSE_MESSAGE` (0x033B) as
  `u32 zone` + `u32 len` + bytes + NUL and looping `for player in online.values()` — i.e. **every
  in-world player on every map**, matching `World::SendDefenseMessage` (`World.cpp:2009-2052`).
  The report's cited `world.rs:31831-31846` local loop is gone.
- **Residual belongs to a different finding:** upstream also gates on
  `!player->GetMap()->Instanceable()` (`World.cpp:2016`); `online.values()` has no such filter. That
  is `world__World_lifecycle#F3` (informational), which is not in this triage batch —
  and note `OnlinePlayer` now carries `map_id`, so it is implementable whenever F3 is picked up.
- **Owning file:** `crates/world-core/src/world.rs` (no work needed).

---

# New findings filed

Two divergences surfaced while measuring `bg__BattleGroundAB#F1` that were **absent from the
ledger** — the same Call-to-Arms weekend gap in the other two battlegrounds. Both were written into
their owning reports as numbered headings inside `# Findings`, before the next top-level heading:

- **`bg__BattleGroundWS#F6`** (`reports/parity/bg__BattleGroundWS.md:116`) — Call-to-Arms weekend
  WSG reward values not applied. `BattleGroundWS.cpp:527-530` picks
  `BG_WS_WEEKEND_FLAG_CAPTURE_REPUTATION` 45 / `BG_WS_WEEKEND_WIN_KILLS` 3 /
  `BG_WS_WEEKEND_MAP_COMPLETE_KILLS` 4 (`BattleGroundWS.h:36-41`); the port pins 35 / 1 / 2 at
  `crates/world-core/src/world/battlegrounds.rs:2949` and `crates/world-core/src/world.rs:10743-10744`.
- **`bg__BattleGroundAV#F8`** (`reports/parity/bg__BattleGroundAV.md:114`) — Call-to-Arms weekend AV
  reputation/honor values not applied. `BattleGroundAV.cpp:835-847` swaps eight magnitudes to their
  `_HOLIDAY` variants (`BattleGroundAV.h:53-84`: boss 350→525, captain 125→185, tower 12→18,
  surviving-captain 125→175, surviving-tower 12→18, owned-grave 12→18, owned-mine 24→36,
  map-complete 0→4); the port pins all eight normal values at
  `crates/world-core/src/world/battlegrounds.rs:3016-3036` and `crates/world-core/src/world.rs:10784`.

Both carry the same measured 20.6 % duty cycle as AB and should be fixed in the same pass.

---

# Batches

Ordered cheapest-and-most-reachable first, grouped by owning file so the `world.rs` contention is
visible. **Batches A–D touch no `world.rs` and can run fully in parallel.**

### Batch A — `crates/world-core/src/bg_ab.rs` + `world/battlegrounds.rs`: the Call-to-Arms weekend (highest measured reach, self-contained)
Duty cycle **20.6 % of wall-clock**, infrastructure already present (`is_active_holiday`).
1. `bg__BattleGroundAB#F1` (re-tier → P1)
2. `bg__BattleGroundWS#F6` (new)
3. `bg__BattleGroundAV#F8` (new)

### Batch B — `crates/world-core/src/world/battlegrounds.rs`: BG runtime polish (single file, no `world.rs`)
Ordered cheapest first; 4–6 are the ones a player actually notices.
1. `bg__BattleGroundWS#F3` — the respawn message + sound 8232 (~3 lines; helpers next door)
2. `bg__BattleGroundAV#F5` — the 25 s mine yell (re-tier → P3; `av_herald_yell` exists)
3. `bg__BattleGroundAV#F7` — add the `shared.warmup` guard to `BgAv::player_died` / `creature_killed`
4. `bg__BattleGround_base#F6` — end-of-match creature freeze + resurrect/CombatStop sweep
5. `bg__BattleGround_base#F1` — doors, `SOUND_BG_START` 3439, start-position teleport
6. `bg__BattleGroundQueue#F4` — `FillPlayersToBg` balancing + free-slot refill (largest; also
   `crates/world-core/src/bg.rs`)

### Batch C — small single-file fixes, each independent
1. `outdoor_pvp__OutdoorPvP#F1` — `world/continent.rs:76`: use `!p.is_dead()` instead of `health > 0`
   (re-tier → P3)
2. `petition__PetitionsHandler#F3` — `world/petition_ops.rs:269`: one `SELECT race` (re-tier → P3;
   **not** blocked)
3. `handlers__GuildHandler#F2` — `world/guild_state.rs:709`: leader team from the stored race
   (re-tier → P3; **not** blocked)
4. `gmticket__GMTicketHandler#F3` — `bin/vanilla-world/src/gmticket.rs`: kick on over-length
   (re-tier → P3)
5. `dbc__DBCStores#F1` — `crates/dbc/src/lib.rs:1624` + `world/aura_state.rs:491`: split permanent
   from missing-row (8 spells; stays P3)

### Batch D — test-only, zero source risk, parallel with everything
1. `guilds__Guild#F3` — golden byte tests for `SMSG_GUILD_ROSTER` / `QUERY_RESPONSE` / `EVENT` / `INFO`

### Batch E — **serialised on `crates/world-core/src/world.rs`** (single owner; run in this order)
1. `duel__DuelHandler#F2` — `world.rs:62361`, one line (drop the `started` branch on logout)
2. `entities__Player_pvp_flagging#F1` — `world.rs:27475`/`:27543`, **fix the contested-side
   inversion first**, then the `IsPvP()` preconditions and `SetInCombatWithAssisted` (re-tier → P1)
3. `bg__BattleGroundHandler#F8` — `world.rs:15490` (resurrect + taxi interrupt) plus the
   accept-time status packet in `world/battlegrounds.rs`
4. `bg__BattleGround_base#F2` — `world.rs:62634` logout hook + `at_login` persist + the 5-minute
   offline timer in `world/battlegrounds.rs` (**timer, not edge** — see flag (b) 1)
5. `bg__BattleGround_base#F3` — `world.rs:50907`/`:51046`, HK fan-out to same-team-at-reward-distance
   (re-tier → P3)
6. `bg__BattleGroundHandler#F5` — `world.rs:51705`, the WSG position/carrier list (re-tier → P3)
7. `gm__commands#F3` — `crates/world-core/src/commands.rs` + `world.rs` handlers for the eight
   residual commands (re-tier → P3)

### No work
`dbc__DBCStores#F2` (refuted), `world__World_lifecycle#F1`, `world__World_lifecycle#F2` (both fixed).

### Ledger follow-up (human call, not a fixer task)
`docs/porting/UPSTREAM_SYNC.md:66` — drop the BattleGrounds row from `ported` /
"Missing — owners: nothing material" to `partial`, enumerating the eight open BG findings above.

---

```
bg__BattleGroundAB#F1	open	crates/world-core/src/bg_ab.rs:29-32,335-341 pins NORMAL_HONOR_INTERVAL 260 / NORMAL_REPUTATION_INTERVAL 160 with no weekend arm; upstream BattleGroundAB.cpp:410-413 picks BG_AB_WEEKEND_HONOR_INTERVAL 160 / BG_AB_WEEKEND_REPUTATION_INTERVAL 120 (BattleGroundAB.h:70-73) via BattleGroundMgr::IsBgWeekend (BattleGroundMgr.cpp:720-724). rg 'IsBgWeekend|bg_weekend|WEEKEND' crates/ bin/ = 0 hits	RE-TIER P2->P1. Report's "no IsBgWeekend mechanism exists" premise is STALE: game_events.rs:275 is_active_holiday + world.rs:63949 holiday_active now exist, so this is a lookup not a subsystem. MEASURED reach: vanilla.game_event 18/19/20 (holidays 283/284/285) occurence 30240 min, length 6240 min = 20.6% of wall-clock per BG, forever. Same gap filed for WSG (bg__BattleGroundWS#F6) and AV (bg__BattleGroundAV#F8). Does not need world.rs
bg__BattleGroundAV#F5	open	no mine-yell timer anywhere; BgAv::tick crates/world-core/src/world/battlegrounds.rs:473-479 has no arm for it; grep '10024|10025|mine_yell|Morloch|Snivvle' over crates/ bin/ finds only unrelated bot-location coordinates. upstream BattleGroundAV.cpp:297-313 fires YELL_MORLOCH_MINE 10024 / YELL_SNIVVLE_MINE 10025 (ids by number at BattleGroundAV.h:463-464) on a one-shot BG_AV_MINE_YELL 25s timer (BattleGroundAV.h:27)	RE-TIER P2->P3: pure flavour, one monster-yell per match, no state or reward. Both texts exist (select id,text from vanilla.broadcast_text where id in (10024,10025) = 2 rows). Cheap: av_herald_yell already exists; needs one Option<Instant> on BgAv + a tick branch. Does not need world.rs
bg__BattleGroundAV#F7	open	PARTIAL. Warmup landed: BgShared.warmup crates/world-core/src/world/battlegrounds.rs:162-166,198-201 (BG_WARMUP 2min = BG_START_DELAY_2M 120000, BattleGround.h:103) and the banner/flag gates are done — WSG :575-578, AB :1239-1241, AV :1481-1484. REMAINING: the two kill handlers are still ungated — BgAv::player_died battlegrounds.rs:1392-1403 and BgAv::creature_killed :1525 have no shared.warmup check, vs upstream BattleGroundAV.cpp:38-41 (HandleKillPlayer) and :48-52 (HandleKillUnit) which both early-return unless STATUS_IN_PROGRESS	No longer a DUP of bg__BattleGround_base#F1 — the base warmup landed, these two call sites did not. Reachable because the port also never closes the start doors (see base#F1), so players can meet and kill during the 2-minute warmup and move the reinforcement counter. HandleQuestComplete (BattleGroundAV.cpp:157-159) is unported entirely = bg__BattleGroundAV#F2. Does not need world.rs
bg__BattleGroundHandler#F5	open	PARTIAL. Opcode now handled: bin/vanilla-world/src/server.rs:2155 -> crates/world-core/src/world.rs:8279 -> :15533 -> send_bg_player_positions world.rs:51705-51713 writing u32(0)+u8(0) on OPCODE_MSG_BATTLEGROUND_PLAYER_POSITIONS 0x02E9 (world.rs:416), with the !bg early return at :51706 — faithful to the AB/AV default arm BattleGroundHandler.cpp:306-315. REMAINING: the BATTLEGROUND_WS arm BattleGroundHandler.cpp:267-305 (same-team guid+x+y list with back-patched count, then u8(carrier) + carrier guid+x+y) is not built	RE-TIER P2->P3: WSG-only cosmetic minimap overlay, no state or reward. The self-describing comment at world.rs:51701-51704 ("a minimap nicety") is a source comment, not a recorded decision. NEEDS world.rs (world.rs:51705)
bg__BattleGroundHandler#F8	open	PARTIAL. BgStatusKind::InProgress now exists (crates/world-core/src/bg.rs:230-234, encoded at bg.rs:285-288) and is sent from poll_battleground_status world/battlegrounds.rs:3204-3215. REMAINING, all absent, vs BattleGroundHandler.cpp:450-485: (1) ResurrectPlayer(1.0f)+SpawnCorpseBones if dead; (2) TaxiFlightInterrupt(); (3) the STATUS_IN_PROGRESS SMSG_BATTLEFIELD_STATUS carrying bg->GetStartTime() sent AT accept before SendToBattleGround. Accept path battlegrounds.rs:3314-3350 -> world.rs:15490-15505 only stamps instance_id + bg_entry_point and far-teleports	Concrete: accept the port while dead and you enter the BG as a ghost; accept mid-taxi and you keep flying. NEEDS world.rs (world.rs:15490 for resurrect+taxi) plus world/battlegrounds.rs for the status packet
bg__BattleGroundQueue#F4	open	crates/world-core/src/bg.rs:649-677 form_matches: `let take = queue.alliance.len().min(queue.horde.len()).min(max)` then drains take per side = always exactly equal teams; form_and_invite_battlegrounds world/battlegrounds.rs:3425 always allocates a fresh instance, no free-slot scan. upstream BattleGroundQueue.cpp:494-569 FillPlayersToBg, the abs(ali-horde)>2 reject at :682, and the Update free-slot top-up loop at :790-827. Verbatim unchanged from the report	The report's own "Acceptable as a documented simplification... Do NOT apply" is the author declining their own finding — not an M4I_AUDIT entry nor an UPSTREAM_SYNC "Missing — owners" row, so it stays open. If it should be accepted, that is a human decision to write down. Does not need world.rs (bg.rs + world/battlegrounds.rs)
bg__BattleGroundWS#F3	open	PARTIAL. Timer FIXED: WSG_FLAG_RESPAWN_TIME = 23s at crates/world-core/src/world.rs:10725-10726 (= BG_WS_FLAG_RESPAWN_TIME, BattleGroundWS.h:30); Captured arm defers via `self.flag_respawn_at.push((enemy, Instant::now() + WSG_FLAG_RESPAWN_TIME))` world/battlegrounds.rs:1870-1877, drained by respawn_pending_flags :441-454 -> respawn_base_flag :666-675; flag world state set to WSG_FLAG_ICON_INVISIBLE (=1=BG_WS_FLAG_STATE_ON_BASE) at :1878-1882. REMAINING: RespawnFlagAtBase(team, wasCaptured=true) BattleGroundWS.cpp:118-121 also sends LANG_BG_WS_F_PLACED (CHAT_MSG_BG_SYSTEM_NEUTRAL) and PlaySoundToAll(BG_WS_SOUND_FLAGS_RESPAWNED 8232) — neither is emitted	~3-line fix: bg_system_message_to_all and MapState::play_sound_to_all already exist in the same file (used at battlegrounds.rs:1975-2081). Does not need world.rs
bg__BattleGround_base#F1	open	PARTIAL. Warmup FIXED: BgShared.warmup world/battlegrounds.rs:162-166 armed 2min at :198-201 (BG_WARMUP = BG_START_DELAY_2M 120000, BattleGround.h:103), tick_warmup :297-342 announcing at 1min/30s/begun and correctly SUPPRESSING the 2-minute message (matches m_startMessageIds[FIRST]=0 in all three ctors + the `if (m_startMessageIds[FIRST])` guard BattleGround.cpp:386-387); STATUS_IN_PROGRESS modelled as warmup=None :309; objectives inert during warmup :577,:1240,:1482. REMAINING vs BattleGround.cpp:354-431: (1) StartingEventCloseDoors/OpenDoors :385,:408 (WSG's is BattleGroundWS.cpp:74-83 OpenDoorEvent(BG_EVENT_DOOR)) unported — grep 'door' in battlegrounds.rs finds only comments; (2) PlaySoundToAll(SOUND_BG_START), id 3439 by number at BattleGround.h:54, grep '3439' crates/ = 0 hits; (3) the STATUS_WAIT_JOIN valid-start-position teleport :355-377 (GetStartMaxDist + CHECK_PLAYER_POSITION_INVERVAL)	Do NOT re-add a warmup — it exists; only doors/sound/start-position remain. LANG_BG_STARTED_ANNOUNCE_WORLD is NOT a gap: gated on CONFIG_BOOL_BATTLEGROUND_QUEUE_ANNOUNCER_START which defaults false (World.cpp:717). The missing doors are what make bg__BattleGroundAV#F7's ungated kill handlers reachable. Does not need world.rs
bg__BattleGround_base#F2	open	PARTIAL. FIXED: a departing WSG carrier returns the flag (crates/world-core/src/world.rs:62634-62639 calls wsg.player_left, impl world/battlegrounds.rs:611); Deserter 26013 (id by number, battlegrounds.rs:2875-2878) is cast on exit-portal leave of a live match at battlegrounds.rs:1005-1014 behind config.battleground.cast_deserter, matching upstream's Battleground.CastDeserter gate. REMAINING: the whole offline queue — EventPlayerLoggedOut BattleGround.cpp:1323-1334 (m_offlineQueue + offlineRemoveTime = now + MAX_OFFLINE_TIME), the Update expiry at :294-311 writing at_login |= AT_LOGIN_ADD_BG_DESERTER then RemovePlayerAtLeave, and EventPlayerLoggedIn :1298-1316 cancelling it; plus the AFK-flag clear in AddPlayer :1229-1232	REGRESSION WARNING: do NOT implement this as "deserter on logout". Upstream gives a 5-minute reconnect grace (MAX_OFFLINE_TIME) and only then writes an at_login bit consumed at the NEXT login; an edge-triggered version would double-penalise on top of the exit-portal cast already at battlegrounds.rs:1009. Must be a timer. NEEDS world.rs (logout hook :62634 + at_login persist)
bg__BattleGround_base#F3	open	PARTIAL. Score model + scoreboard FIXED: bg::BgPlayerScore with killing_blows/honorable_kills/deaths/bonus_honor at crates/world-core/src/bg.rs:498-520; BgShared.scores + score_mut world/battlegrounds.rs:940-950; broadcast_pvp_log_data :937 (body built :2265-2275) over OPCODE_MSG_PVP_LOG_DATA, fired at EndBattleGround :933-937 and on a WSG win :1916; killing blow + death credited world.rs:38358-38365, honorable kills world.rs:51046-51051, flag captures battlegrounds.rs:1908-1911. REMAINING: fan-out semantics. upstream BattleGround::HandleKillPlayer BattleGround.cpp:1828-1852 credits an HK to EVERY same-team BG player at IsAtGroupRewardDistance, unconditionally; the port hangs it off award_honorable_kill world.rs:50974-51051 whose recipients are kill_honor_recipients world.rs:50907-50925 = the killer's GROUP only, and which short-circuits entirely on the same-faction/trivial-level/AURA_NO_PVP_CREDIT gates world.rs:50986-51005. Also unported: SetFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_SKINNABLE) on the victim, BattleGround.cpp:1851	RE-TIER P2->P3: the scoreboard exists and populates; what remains is a credit-attribution nuance on one column (an ungrouped teammate on the kill gets no HK; a trivial-level or Honorless-Target kill credits nobody). NEEDS world.rs (:50907, :51046)
bg__BattleGround_base#F6	open	PARTIAL. FIXED, ids by number vs BattleGround.h: SOUND_ALLIANCE_WINS 8455 / SOUND_HORDE_WINS 8454 at world/battlegrounds.rs:2902-2903, played to the WINNING TEAM ONLY at :814-837 (matches PlaySoundToTeam(...,winner) BattleGround.cpp:722-741); winner broadcast with the AV suppression at :840-848 (`if bg_type != AlteracValley`), matching `if (winmsg_id && GetTypeId() != BATTLEGROUND_AV)` BattleGround.cpp:857-859. REMAINING vs BattleGround.cpp:770-808: (1) the end-of-match creature freeze — every non-IsClientControlled creature gets SetImmuneToNPC+SetImmuneToPlayer+SetStunned (:770-779); (2) the per-player pass (:781-808) — remove Spirit of Redemption, then resurrect the dead (ResurrectPlayer(1.0f)+SpawnCorpseBones) else CombatStop(). grep 'combat_stop|SetStunned|immune' over battlegrounds.rs = neither	Upstream's own comment on the CombatStop: "needed cause else in av some creatures will kill the players at the end". The port has a 30s spirit-healer revive pulse (tick_revive :400) but no end-of-match sweep. Owning fn is bg_reward_end_of_match battlegrounds.rs:775. Does not need world.rs
dbc__DBCStores#F1	open	The report's own conclusion ("NOT observable... no construction diverges... Suggested fix: none required") is WRONG. upstream SpellAuraHolder ctor SpellAuras.cpp:5179-5182 sets m_permanent only `if (m_maxDuration == -1 || (m_isPassive && spellproto->DurationIndex == 0))`, and Unit::_UpdateSpells Unit.cpp:4135 removes a non-passive non-permanent aura whose duration is 0. The port maps both -1 and missing-row to 0 at crates/dbc/src/lib.rs:1624-1631 and then treats 0 as permanent at crates/world-core/src/auras.rs:575-576 (`expires_at: (duration_ms > 0).then(...)`), live path crates/world-core/src/world/aura_state.rs:491 — so a non-passive DurationIndex=0 aura never expires here	MEASURED (report only guessed): data/dbc/SpellDuration.dbc parsed = 82 rows, exactly ONE carries -1 (row id 21). vanilla.spell_template durationindex=21 -> 6145 spells (permanent either way, no divergence); durationindex=0 -> 11007 spells, but the divergent subset (non-passive, attributes&64=0, with an aura effect) is only 8 spells: 10451 Implosion, 12332 Lathoric the Black, 19770 Gizelton Caravan, 20939 Undying Soul, 24402 Deafened, 29127 Maypole Buff, 29154 Dummy Stoneskin (+1 unnamed). Tier P3 correct, stays P3. Does not need world.rs (dbc/src/lib.rs + world/aura_state.rs)
dbc__DBCStores#F2	refuted	The port does not merely inline this: crates/dbc/src/lib.rs:695-701 has the dedicated accessor `Dbc::talent_rank_weight(spell) -> Option<u32>`, backed by the talent_rank_weights index built at crates/dbc/src/lib.rs:110 and :200 ("each non-zero rank spell maps to rank_index + 1"), consumed at crates/world-core/src/world.rs:11437-11441. Value semantics identical to GetTalentSpellCost (DBCStores.cpp:625-629, `return pos->rank + 1`)	Manager-singleton -> owned-service idiom translation with no behavioural delta, which is what the report itself concluded ("Suggested fix: none"). Should never have been ledgered as a finding
duel__DuelHandler#F2	open	crates/world-core/src/world.rs:62359-62372 (drop_session_state; the report's :34442 is stale) gates the winner packet on `duel.started`: started -> Decided(guid, Fled), else Interrupted. upstream Player::CleanupsBeforeDelete Player.cpp:706-712 calls DuelComplete(DUEL_FLED) UNCONDITIONALLY, and DuelComplete Player.cpp:7020-7040 has no started/startTime guard (only `if (!duel) return;`), so SMSG_DUEL_WINNER reason byte 1 always goes out	One-line fix at world.rs:62361: drop the `started` branch on the LOGOUT path only. The CMSG_DUEL_CANCELLED handler (DuelHandler.cpp:75-95) is genuinely DUEL_INTERRUPTED and is already faithful — leave it. NEEDS world.rs
entities__Player_pvp_flagging#F1	open	PARTIAL, and the remaining defect is an INVERSION not described in the report. Present and faithful: flag values by number (UNIT_FLAG_PVP 0x1000 entities.rs:499 vs Unit.h:478; PLAYER_FLAGS_CONTESTED_PVP 0x100 / PVP_DESIRED 0x200 entities.rs:501,507 vs Player.h:377-378); update_pvp/update_pvp_contested with the 300000/30000 refresh and drop-at-zero shape world.rs:27768-27817 (vs Player.cpp:17879-17933); timer decay + freeze set tick_pvp_timers world.rs:27823-27847; SetPvP pet propagation world.rs:27718-27723; UpdateZone AREATEAM gate world.rs:50816-50836 (vs Player.cpp:6940-6958). REMAINING: (1) THE CONTESTED FLAG IS ON THE WRONG PLAYER — upstream SetInCombatWithVictim ("we are the aggressor") does UpdatePvP(true)+UpdatePvPContested(true) Unit.cpp:8156-8161 while SetInCombatWithAggressor ("we are the victim") does UpdatePvP(true) only Unit.cpp:8085-8090, but world.rs:27475-27482 calls flag_pvp_combat(attacker_owner,false) and flag_pvp_combat(target_owner,true) — contested lands on the victim (sole call site of update_pvp_contested(..,true,..) is world.rs:27549); (2) the aggressor->IsPvP()/victim->IsPvP() precondition on both edges is absent; (3) Unit::SetInCombatWithAssisted Unit.cpp:8099-8137 (assist edge + the IsPvPContested propagation) is unported; (4) PvPInfo::inPvPCapturePoint and isPvPFlagCarrier omitted from the freeze set (self-documented at entities.rs:509-512 — a source comment, not a recorded decision), so a WSG carrier's / EP-tower occupant's 5-minute timer ticks down where upstream freezes it; (5) UpdateVisibilityAndView() on first contested set (Player.cpp:17920) not called	RE-TIER P2->P1. PLAYER_FLAGS_CONTESTED_PVP is what makes enemy-faction guards attack you, so today being ATTACKED makes you guard-attackable and ATTACKING does not — the opposite of retail, on every open-world PvP engagement across 21811 characters. REGRESSION WARNING: a fixer who only ports the missing pieces will leave the inversion in place — correct the side first. NEEDS world.rs (:27475, :27543)
gm__commands#F3	open	PARTIAL, ~95% closed. Extracting every dispatched literal from crates/world-core/src/commands.rs yields 116 top-level commands: every .modify item the report listed is present (rage energy swim bwalk aspeed faction tp mount honor rep drunk standstate morph gender + the full stat/resist/ap/crit/haste/block/dodge/parry block), plus demorph dismount damage kill taxicheat explorecheat showarea hidearea waterwalk maxskill start recall distance guid itemmove linkgrave neargrave additemset bank stable groupgo pinfo combat; sub-tables cover .npc setmovetype/move/factionid/flag/changelevel/setmodel/spawndist/spawntime/follow/tame/say/yell/whisper/textemote/playemote/tempspawn/evade/despawn, .gobject move/turn/near/target/activate/despawn, .go creature/object/grid/taxinode/trigger/warp/xy/next, .learn all_default/all_lang/all_myclass/all_recipes/all_crafts, .lookup faction/itemset/event/pool/taxinode, .gm fly/visible. REMAINING (grep -c = 0 each, each confirmed present upstream): .save Chat.cpp:978 (SEC_PLAYER), .saveall :979, .los :976, .go zonexy :318, .npc allowmove :535, .npc additem/.npc delitem :539, and the .cast back|dist|self|target sub-table :144-147	RE-TIER P2->P3: eight residual commands, all admin/debug, none content-blocking; .save is the only SEC_PLAYER one. NEEDS world.rs (commands.rs parse + world.rs handlers)
gmticket__GMTicketHandler#F3	open	PARTIAL. The security boundary is FIXED: MAX_TICKET_TEXT_BYTES = 255 at bin/vanilla-world/src/gmticket.rs:52-56 (tagged to ChatHandler::CheckChatMessage), enforced before any DB write at :144-145 (create) and :195-196 (update), so the unbounded text column can no longer be stuffed. REMAINING: upstream CheckChatMessage ChatHandler.cpp:55-60 does KickPlayer(); return false; — it DISCONNECTS. The port returns the error code and leaves the session up	The escape-sequence arm ChatHandler.cpp:71-83 is gated on CONFIG_UINT32_CHAT_STRICT_LINK_CHECKING_SEVERITY so its absence is faithful by default. RE-TIER P2->P3: what remains is kick semantics on a rejected packet, not a data-integrity hole. Does not need world.rs (bin/vanilla-world/src/gmticket.rs + server.rs:1139)
guilds__Guild#F3	open	Still true. SMSG_GUILD_ROSTER / SMSG_GUILD_QUERY_RESPONSE / SMSG_GUILD_EVENT / SMSG_GUILD_INFO are built only in crates/world-core/src/world/guild_state.rs (:569, :608, :638, :1240) through the gtker typed crate; a repo-wide grep for those opcode names returns exactly that one file — no test module and no crates/wire/tests directory exists at all	The report's "Do NOT apply" is the author declining their own finding, not an M4I_AUDIT entry — stays open. Concretely justified: this project has already been bitten by wow_world_messages mis-encoding 1.12 layouts, and the roster online/offline member split (Guild::Roster, Guild.cpp:758) is exactly the shape that breaks silently on a crate bump; the report's own F1 was a roster bug. Owning file is a NEW test file — does not need world.rs, fully parallelisable
handlers__GuildHandler#F2	open	Unchanged, but relocated (report's world.rs:8234/:7997 are stale). crates/world-core/src/world/guild_state.rs:1178-1182 gates on guild_team(registry, online, guild_id); guild_team :709-719 resolves `online.get(&guild.leader).or_else(|| guild.members.iter().find_map(|m| online.get(&m.guid)))` and returns None when nobody is online, so the `if let Some(...)` short-circuits and the cross-faction check is skipped. upstream GuildHandler.cpp:221-223 compares against sObjectMgr.GetPlayerTeamByGUID(leader), which derives the team from the leader's stored race and works offline	NOT BLOCKED: vanilla.guild_member has no race column (guild_id, player_guid, player_name, rank_id, level, class, zone, account_id, notes, logout_unix) but vanilla.character does and is read through the same sim.pool at crates/world-core/src/entities/misc_db.rs:212. Cheapest faithful fix: persist the guild's team on the vanilla.guild row at creation. MEASURED reach: 92 rows in vanilla.guild, and the window also needs a cross-faction pending invite which the invite gate already refuses — defence-in-depth, not a live exploit. RE-TIER P2->P3. Does not need world.rs
outdoor_pvp__OutdoorPvP#F1	open	PARTIAL, and the Rust moved (report's world.rs:30581 is stale) to crates/world-core/src/world/continent.rs:55-92 tick_one_capture_point. 5 of the 8 CanUseCapturePoint predicates (Player.cpp:6892-6901) are now enforced: PvP-flagged :78 (unit_flags & UNIT_FLAG_PVP), not GM :88, not on taxi :89, not stealthed :90 (stealth_strength_via_auras), in radius :77. REMAINING: (1) IsAlive() is approximated by `player.health > 0` at continent.rs:76, but a released ghost in this port has health 1 plus PLAYER_FLAGS_GHOST — Player::is_dead exists for exactly this at crates/world-core/src/entities.rs:604-610 and is not used, so a ghost on a corpse run still moves the slider; (2) !HasInvisibilityAura() (unmodelled, noted at :67); (3) !HasMovementFlag(MOVEFLAG_FLYING); (4) the `|| sWorld.IsPvPRealm()` alternative to IsPvP() is dropped	MEASURED reach: gameobject_template has 16 type=29 rows but only 5 have live gameobject spawns — the four Eastern Plaguelands towers (181899 x2, 182096, 182097, 182098); the ten TBC entries have 0 spawns. RE-TIER P2->P3. One-line highest-value part: swap `player.health > 0` for `!player.is_dead()`. Does not need world.rs
petition__PetitionsHandler#F3	open	PARTIAL, and the report's own Resolution block checks out. crates/world-core/src/world/petition_ops.rs:248-330 petition_sign (report's world.rs:29055 is stale) now runs upstream's order own->faction->guild->invited per PetitionsHandler.cpp:349-369: own petition is a bare return with no packet :257-261; cross-faction sends SMSG_GUILD_COMMAND_RESULT{Create, GuildNotAllied} :273-288; already-in-guild {Invite, AlreadyInGuildS} :308-315; already-invited {Invite, AlreadyInvitedToGuildS} :316-324; cross-map owner resolved via WorldCommand::PlayerPetitionInfo world.rs:9003-9006. REMAINING: the cross-faction gate is skipped when the petition owner is OFFLINE (petition_ops.rs:269-273)	NOT BLOCKED — the in-source "needs a characters pool threaded into the map task (a shared-struct change)" justification is FALSE at HEAD: petition_sign already queries that pool three lines earlier (petition::load(&world.sim.pool, petition) at :249) and vanilla.character, which carries race, is read from the same pool at crates/world-core/src/entities/misc_db.rs:212. This is one `SELECT race FROM vanilla.character WHERE guid = $1`. RE-TIER P2->P3 (needs signing an offline cross-faction player's charter). Does not need world.rs
world__World_lifecycle#F1	fixed	crates/world-core/src/world.rs:11676-11691, inside the WorldCommand::Login arm and tagged `upstream: World::AddSession_ -> RemoveSession`: `let stale: Vec<ObjectGuid> = online.iter().filter_map(|(&other, entry)| (entry.account_id == account_id && other != guid).then_some(other)).collect();` then `for other in stale { ... entry.session.send(Outgoing::Disconnect) }`, executed before online.insert(player.guid, ...) at :11692. The finding's stated Difference (two OnlinePlayer entries for one account) can no longer occur	Residual outside this finding's Difference: upstream RemoveSession World.cpp:200-213 returns false while the incumbent is still PlayerLoading(), in which case AddSession_ :236-241 kicks the NEWCOMER instead; the port always evicts the incumbent. That race window is architecturally different here (online is only populated after the character loads) — a fair follow-up, not a re-open
world__World_lifecycle#F2	fixed	The local fan-out the report cited (world.rs:31831-31846) is gone. crates/world-core/src/world.rs:51215-51220 send_defense_message now delegates to script_services.world.defense_message (world.rs:10090-10094 -> WorldCommand::DefenseMessage, declared :9390-9391), and the world registry handles it at world.rs:12823-12840, building SMSG_DEFENSE_MESSAGE 0x033B as u32 zone + u32 len + bytes + NUL and looping `for player in online.values()` — every in-world player on every map, matching World::SendDefenseMessage World.cpp:2009-2052	Residual belongs to a different finding: upstream also gates on !player->GetMap()->Instanceable() (World.cpp:2016) and online.values() has no such filter — that is world__World_lifecycle#F3 (informational), not in this batch. Note OnlinePlayer now carries map_id, so F3 is implementable whenever it is picked up
```
