---
area: death
slice: death__Player_Corpse — KillPlayer / BuildPlayerRepop / RepopAtGraveyard / CreateCorpse / Corpse / SendSpiritResurrect / ResurrectPlayer / resurrection sickness / reclaim delay / ghost visibility
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F4 all resolved; F1/F2/F3 re-verified against MiscHandler.cpp/Player.cpp and the reclaim-delay test 2026-08-03)
checked: 2026-06-15
---

# Summary
The implemented death/corpse/spirit-healer surface is a faithful translation of the
C++ slice: the constants (PLAYER_FLAGS_GHOST=0x10, spirit npcflags 0x20|0x40,
CORPSE_RECLAIM_RADIUS=39, resurrection-sickness spell 15007, death-sickness start
level 11, the (level-10)*1min sickness duration ramp), the 0.5 vitals / rage-to-0
resurrect math, the 10% (death, equip-only) vs 25% (spirit-healer) durability split,
and the corpse→graveyard relocation logic all match. Four behavioral divergences exist:
(F1) the reclaim handler does not enforce the corpse-reclaim delay before allowing a
reclaim; (F2) there is no 6-minute auto-release timer for a dead-but-unreleased player;
(F3) the spirit-healer 25% durability hit omits backpack-inventory items the C++ path
includes; (F4) general ghost-vs-living creature visibility (ghost sees only corpse-local
live creatures + VISIBLE_TO_GHOSTS) is not modelled beyond the spirit-healer case. Two
items (corpse decay-to-bones over time, reclaim-delay escalation) are KNOWN-deferred and
are not findings. Verdict: DIVERGENT — 0 critical, 1 major, 3 minor.

# Findings

## F1: Corpse reclaim ignores the post-release reclaim delay [severity: major]
- C++: src/game/Entities/MiscHandler.cpp:632 (`HandleReclaimCorpseOpcode`) — rejects the
  reclaim when `corpse->GetGhostTime() + GetCorpseReclaimDelay(...) > time(now)`, i.e. the
  ghost cannot reclaim until the (≥30s) delay since body release has elapsed. The radius
  check is a separate, later gate (line 635).
- Rust: crates/world-core/src/world.rs:21175 (`reclaim_corpse`) — gates only on the 39yd
  radius; there is no elapsed-time check. The repop path does send
  `SMSG_CORPSE_RECLAIM_DELAY{30s}` (line 21141) so the client greys its button, but the
  server accepts a `CMSG_RECLAIM_CORPSE` arriving before the delay.
- Difference: a client (or crafted packet) that sends CMSG_RECLAIM_CORPSE immediately after
  release is resurrected at once in the Rust port, bypassing the 30s wait the C++ enforces
  server-side. Observable via any non-stock client or a replayed packet.
- Suggested fix: stamp a release/ghost time on the stored corpse and reject reclaim until
  `release_time + reclaim_delay <= now`, mirroring line 632.
- Resolution: the reclaim handler gated only on the 39yd radius, so a crafted `CMSG_RECLAIM_CORPSE` resurrected instantly. The deadline is now stamped at release and enforced at reclaim, both in `crates/world-core/src/world/resurrect_ops.rs`: `repop` ends with `world.sim.corpse.reclaim_at.insert(player_guid, Instant::now() + reclaim_delay)` alongside the raw `SMSG_CORPSE_RECLAIM_DELAY` (0x269, ms) it sends the client, and `reclaim_corpse` rejects with `if world.sim.corpse.reclaim_at.get(&player_guid).is_some_and(|&ready| Instant::now() < ready) { return; }` placed BEFORE the radius check, mirroring `WorldSession::HandleReclaimCorpseOpcode`'s `if (corpse->GetGhostTime() + GetPlayer()->GetCorpseReclaimDelay(...) > time(nullptr)) return;` ahead of its own `IsWithinDistInMap(CORPSE_RECLAIM_RADIUS)` (`classic/src/game/Entities/MiscHandler.cpp:612-636`); the entry is cleared on success and on every other return-to-life path. The escalation the row calls the deferred sibling also landed: `corpse_reclaim_delay_secs(death_expire_time, now)` in `crates/world-core/src/world/corpse_state.rs` is `getCorpseReclaimDelayHelper` (`Player.cpp:1372-1386`) and `update_corpse_reclaim_delay` in `crates/world-core/src/world.rs` is `Player::UpdateCorpseReclaimDelay` (`Player.cpp:19144-19164`), called from `kill_player`. Every constant checked by number against the oracle: `corpseReclaimDelay[MAX_DEATH_COUNT] = {30, 60, 120}` (`Player.cpp:141`), `DEATH_EXPIRE_STEP (5*MINUTE)` = the Rust `STEP: i64 = 5 * 60` (`Player.cpp:138`), `MAX_DEATH_COUNT 3` (`Player.cpp:139`). Pinned by `corpse_reclaim_delay_escalates_with_recent_deaths` in `crates/world-core/src/world.rs`, which walks 30/60/120 over `DEATH_EXPIRE_STEP` including the cap and the expired-window reset. The report's `world.rs:21175` is stale — the path lives in `world/resurrect_ops.rs`.

## F2: No 6-minute auto-release of a dead-but-unreleased player [severity: minor]
- C++: src/game/Entities/Player.cpp:4488 (`KillPlayer` sets `m_deathTimer = 6*MINUTE`) +
  Player.cpp:1582-1592 (`Player::Update`) — on a non-instance map, when the death timer
  expires the player is force-repopped: `BuildPlayerRepop(); RepopAtGraveyard();`.
- Rust: crates/world-core/src/world.rs:20992 (`kill_player`) sends the release-timer byte
  but stores no death timer; no update path force-releases the corpse. (Searched
  `death_timer`, `auto.*repop`, `6 * 60` — none.)
- Difference: a player who dies and never clicks "Release Spirit" stays an unreleased corpse
  indefinitely in the Rust port; C++ auto-releases them to the graveyard after 6 minutes
  (outside instances). Matters for AFK-at-death and for the ghost-view transition.
- Suggested fix: arm a per-player 6-minute timer at kill on non-instance maps and invoke the
  repop path on expiry.
- Resolution: no death timer was stored, so an unreleased corpse persisted forever. `kill_player` in `crates/world-core/src/world.rs` now ends with `if !self.map_is_instanceable() { self.sim.corpse.death_timers.insert(player, Instant::now() + Duration::from_mins(6)); }` — the instanceable gate matching `Player::Update`'s `if (m_deathTimer > 0 && !GetMap()->Instanceable())` (`classic/src/game/Entities/Player.cpp:1582-1592`) and the 6 minutes matching `KillPlayer`'s `m_deathTimer = 6 * MINUTE * IN_MILLISECONDS` (`Player.cpp:4488`). `tick_death_timers(now)` in the same file reaps expired entries and, only for a player still at `health == 0`, sends `MapCommand::Repop { player }` to self (the release path is async) — upstream's `BuildPlayerRepop(); RepopAtGraveyard();`. It is driven from the world tick (`self.tick_death_timers(now);`), and `repop` clears the timer on a manual release (`world.sim.corpse.death_timers.remove(&player_guid)` in `crates/world-core/src/world/resurrect_ops.rs`). `map_is_instanceable` reads `Map.dbc` `instance_type != 0`, matching upstream's `sMapStore.LookupEntry(GetMapId())->Instanceable()` — the same predicate `KillPlayer` uses for the `PLAYER_FIELD_BYTE_RELEASE_TIMER` byte the port already sent.

## F3: Spirit-healer durability loss skips backpack inventory [severity: minor]
- C++: src/game/Entities/NPCHandler.cpp:459 (`SendSpiritResurrect`) calls
  `DurabilityLossAll(0.25f, true)`; Player.cpp:4573-4596 — with `inventory==true` the loss
  applies to equipped slots AND backpack item slots AND items inside equipped bags. (The
  death path at Unit.cpp:1156 deliberately passes `false` — equip only.)
- Rust: crates/world-core/src/world.rs:21278 calls `durability_loss_all(.., 0.25)`;
  world.rs:6378 (`durability_loss_all`) only ever iterates equipment slots
  (`item.slot <= LAST_EQUIPMENT_SLOT`) — there is no `inventory` parameter, so carried items
  never take the hit. The death-path 10% call (world.rs:21027) is correct precisely because
  C++ also passes `false` there.
- Difference: on spirit-healer resurrection, a player carrying repairable gear in their bags
  loses no durability on those items in the Rust port; C++ docks them 25% too.
- Suggested fix: give `durability_loss_all` an `inventory: bool` and, when set, also iterate
  backpack/bag item slots; pass `true` only from the spirit-healer site.
- Resolution: the helper had no `inventory` parameter and only ever swept equipment slots. `fn durability_loss_all(&mut self, player_guid: ObjectGuid, percent: f64, inventory: bool)` in `crates/world-core/src/world.rs` now filters on `let worn = item.bag == BUILTIN_BAG && item.slot <= inventory::LAST_EQUIPMENT_SLOT; (worn || inventory) && item.max_durability > 0 && item.durability > 0`, so with `inventory` set the loss reaches backpack slots and items inside equipped bags. The three call sites carry upstream's own arguments: the spirit healer passes `true` (`world.durability_loss_all(player_guid, 0.25, true)` in `crates/world-core/src/world/resurrect_ops.rs`, = `SendSpiritResurrect`'s `DurabilityLossAll(0.25f, true)` at `classic/src/game/Entities/NPCHandler.cpp:459`), the death path `false` (`self.durability_loss_all(player, 0.10, false)` in `kill_player`, = `Unit.cpp:1156`'s `DurabilityLossAll(0.10f, false)`), and the durability-damage spell effect `misc <= -2` (= `SpellEffects.cpp:5256`'s `(slot < -1)`). Upstream's `DurabilityLossAll` (`Player.cpp:4573-4597`) explicitly skips the bags themselves ("bags not have durability") and the keyring; the Rust `max_durability > 0` predicate excludes both, so the sets are equivalent. The report's `world.rs:6378`/`:21278` are stale line numbers.

## F4: Ghost-vs-living creature visibility limited to spirit services [severity: minor]
- C++: src/game/Entities/Creature.cpp:2152 (`IsVisibleInGridForPlayer`) — a released ghost
  sees only (a) live creatures within (20+25)*aggro-rate of its own corpse and (b) creatures
  flagged `VISIBLE_TO_GHOSTS`; it does NOT see ordinary live creatures elsewhere. Conversely
  a living/unreleased player never sees ghost-only creatures.
- Rust: crates/world-core/src/world.rs:30260 (`hidden_from`) models only the spirit-service
  half — npcflag 0x20|0x40 creatures are hidden from non-ghosts. A ghost still sees every
  ordinary live creature at any distance.
- Difference: in the Rust port a ghost running back sees all the live mobs around it; in C++
  the world is "emptied" except near its corpse and for ghost-flagged NPCs. Cosmetic for
  gameplay (ghosts cannot fight) but a visible grid-content difference.
- Note: the KNOWN note scopes its visibility claim to "Spirit healers/guides visible ONLY to
  released ghosts," which IS implemented; the broader ghost-view emptying is outside that
  claim, hence recorded as a (minor) finding rather than an acknowledged divergence.
- Suggested fix: extend `hidden_from` so a ghost observer also hides ordinary live creatures
  beyond the corpse-local radius, and surface `VISIBLE_TO_GHOSTS`.
- Resolution: FIXED as part of the `hidden_from` rewrite. `hidden_from` now mirrors
  `Unit::IsVisibleForOrDetect`'s order: the GM early-out hoisted to the top (the reference states it
  three times — once per `IsVisibleInGridForPlayer` override and once in `IsVisibleForOrDetect`), then
  a new `visible_in_grid_for_player` porting BOTH overrides, then the existing arms.
  Two new helpers: `invisible_for_alive`, porting `Unit::isInvisibleForAlive` (`UNIT_AURAFLAG_ALIVE_INVISIBLE
  || isSpiritService()`) and replacing the ad-hoc spirit-service early-return; and
  `creature_corpse_expired`. Constants by number: `PLAYER_FLAGS_GHOST` 0x10,
  `UNIT_NPC_FLAG_SPIRITHEALER|SPIRITGUIDE` 0x20|0x40 = 96, and — the one that mattered —
  `CreatureTypeFlags::VISIBLE_TO_GHOSTS` is **0x00000002** (`CreatureDefines.h:285`), NOT
  `CreatureStaticFlags::VISIBLE_TO_GHOSTS` 0x00200000 at `:50`, which is a different enum with a
  colliding name.
  All four findings are branches of one function and landed as one edit; splitting them would have
  been four conflicting rewrites.
- Live-DB check of the ghost-visible set: 49 templates carry `creaturetypeflags & 2`; spawned ones are
  85 Spirit Healers, 16 Alliance + 16 Horde Spirit Guides, and 8 scripted NPCs. Every real graveyard
  NPC has the flag, so a ghost still sees its healer — verified rather than assumed, because this is
  the surface behind the project's prior graveyard death-loop incident.
- Two behaviour deltas named rather than discovered later: a dead-but-UNRELEASED player now sees spirit
  healers (upstream skips `isInvisibleForAlive` when `IsAlive()` is false, and the creature grid gate
  passes on `!ghost`) where the old code hid them; and a living GM now sees them, matching
  `Creature::IsVisibleInGridForPlayer`'s GM-true-at-the-top.
- `IsCorpseExpired` translation, stated honestly: the port removes decayed bodies at the top of
  `process_respawns`, and `corpse.decay` deliberately holds NO entry for spawn-group/pool corpses,
  which linger until the group re-selects. "Expired" is therefore defined as "a scheduled decay
  deadline that has passed"; a body with no deadline is not expired. Reading a missing entry as
  expired would have made every group and pool corpse vanish instantly — a worse divergence than the
  one being fixed. Documented on the helper.
- Bot hazard, verified concretely because this was the flagged risk: `hidden_from` has exactly ONE
  caller, `MapState::refresh` (the client visible-set diff), and `sim.visible` is touched in six
  places all inside that diff or its teardown. Grepping the entire playerbot stack plus `bot_ops.rs`,
  `bot_decide.rs`, `bot_travel_exec.rs`, `bot_mirror.rs` and `map_data_reads.rs` for `hidden_from` /
  `sim.visible` returns ZERO hits. Corpse-run perception goes `bot_use_spirit_healer` ->
  `bot_nearest_npc_with_flag` -> `Map::entities_near`, and never through `hidden_from`. A ghost bot's
  world cannot "empty" — bots have no client. No graveyard-loop risk on any of the four branches.
- Operational note: release and resurrect now cause a create/destroy burst. Every transition was
  checked to refresh both sides — `repop` ends in `teleport_player`/`TeleportFar`, and all four
  resurrect paths call `world.refresh`. No path leaves a resurrected player with an empty world.
- Evidence: same code and same red set as `maps__visibility#F5` — this finding and that one describe
  the same branch of `hidden_from` from opposite sides.

# Acknowledged divergences
- save_death_state at death/release/reclaim/resurrect and the relog restore (KNOWN) are
  present: kill_player→persist_death_state (world.rs:21031), repop (21137), reclaim (21216),
  spirit-healer (21314) all persist; entities::save_death_state (entities.rs:2379).
- Corpse stored as location-only and rebuilt at login (KNOWN, ADR-style translation): the
  PlayerCorpse snapshot (world.rs:21063) rebuilds display/equipment from the character, and
  `player.corpse = Some((map,x,y,z))` (21131) is the persisted location. Verified the
  cosmetic field math (display | inventory_type<<24) matches CreateCorpse (Player.cpp:4547).
- Resurrection sickness: spell 15007, start level 11, (level-10)*60s duration override below
  20, full at 20+ (world.rs:21709) matches ResurrectPlayer (Player.cpp:4410-4428) exactly.
- 0.5 vitals + rage→0 on resurrect (world.rs:21190/21252) matches ResurrectPlayer
  (Player.cpp:4374-4380); single-primary-power model is behaviorally equivalent to C++'s
  set-mana-and-energy.
- 10% death durability only when not a player kill (world.rs:21026) matches the
  `!responsiblePlayer && !InBattleGround()` gate (Unit.cpp:1151) and equip-only `false`.
- Durability loss math `(max*pct as u32).max(1)` (world.rs:6394) matches DurabilityLoss
  (Player.cpp:4618-4621) byte-for-byte (truncate then floor-to-1).
- Corpse→graveyard relocation only when corpse-grave != ghost-grave (world.rs:21280-21311)
  matches SendSpiritResurrect (NPCHandler.cpp:462-483).
- Spirit-healer/guide visible only to ghosts (world.rs:30256) matches the spirit-service
  half of IsVisibleInGridForPlayer.

# Deferred (tracked)
- Corpse decay to bones over time (`Corpse::IsCorpseExpired`) — KNOWN "Missing — owners".
  Not a finding. (Rust turns the corpse to bones immediately on spirit-healer use only.)
- Reclaim-delay escalation per repeated death (30/60/120 over the
  DEATH_EXPIRE_STEP=5min × MAX_DEATH_COUNT=3 window; Player.cpp:138-141, 19144-19164) —
  KNOWN "Missing — owners". Rust sends a fixed 30s (world.rs:21141), the first-death value.

# Ledger & tag discrepancies
- None. Provenance tags in the slice point at the correct upstream symbols. Spot-checked:
  KillPlayer (world.rs:20991), BuildPlayerRepop+RepopAtGraveyard (21094), CreateCorpse
  (21062/761), ResurrectPlayer-sickness (21707), SendSpiritResurrect→ResurrectPlayer
  (21224), IsVisibleInGridForPlayer (30258). All constants verified against the upstream
  headers (Player.h:373, Unit.h:515-516, Corpse.h:36, World.cpp:701), values correct.

# Out of scope
- Eluna OnResurrect hook (Player.cpp:4398-4401) — do-not-port.
- PlayerBot DurabilityLoss branch (Player.cpp:4601-4607) — do-not-port.
- BattleGround full-vitals reclaim / insignia-lootable corpse flag (MiscHandler.cpp:639,
  Player.cpp:4532) — no BG subsystem; n/a.
- Pet/guardian removal on death detail (SetDeathState, Player.cpp:1679-1685) — the Rust
  kill_player dismisses guardians (world.rs:21033); full pet save-mode parity is the pets
  slice, not this one.

# Coverage
- C++ symbols in slice: KillPlayer, SetDeathState, BuildPlayerRepop, RepopAtGraveyard,
  CreateCorpse, SpawnCorpseBones, GetCorpse, ResurrectPlayer, SendSpiritResurrect,
  HandleSpiritHealerActivateOpcode, HandleReclaimCorpseOpcode, DurabilityLossAll/Loss,
  SendCorpseReclaimDelay/UpdateCorpseReclaimDelay, IsVisibleInGridForPlayer (15). Mapped via
  tags: 14. Not separately ported (folded into immediate-bones translation, KNOWN): the
  Corpse.cpp object lifecycle / SaveToDB / IsCorpseExpired (decay deferred).
- Delegated (wow_srp/gtker): none in this slice. Wire packets used (SMSG_CORPSE_RECLAIM_DELAY,
  MSG_CORPSE_QUERY, player flag/byte/health/power updates) are typed-crate / existing
  hand-serialized helpers, not new wire layouts in scope here.
- Tests run: `cargo nextest run -p world-core --no-run` — compiles clean. No death-specific
  golden test exists.
