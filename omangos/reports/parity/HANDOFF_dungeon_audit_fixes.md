# Handoff — Dungeon mechanics fix wave (interrupted 2026-07-02 ~11:15 by session limit)

Session limit hit mid-fix-wave (resets 13:50 Europe/Stockholm). This file is the exact resume
state. Branch: `fix/dungeon-mechanics-audit` (do not push/merge without the user's say-so).

## Done — 7 green commits on the branch

1. `17382349` corpse worn-gear rides the create block (P2 lead confirmed + fixed, test added)
2. `ac26603a` hide-helm/cloak → corpse flags (`corpse_flag::on_death`, test)
3. `8d6090c3` CORPSE_FIELD_GUILD snapshot + persist (migration 0074, sqlx cache regen, applied
   to dev DB and recorded in `vanilla._sqlx_migrations` as version 74)
4. `2dfdc562` Razorgore egg event start (enter-combat hook) + retry bookkeeping (RA-1, RA-2)
5. `1ad9e169` autoCloseTime=0 doors latch open; reset guards; DoUseDoorOrButton toggle pair
   (G-1 / MID-1 / BRD-1)
6. `458d90f9` Eye of C'Thun: in-combat-only wipe scan + 60s comeback both phases (RC-2, RC-3)
7. `58d18ddd` Kel'Thuzad gauntlet gated on areatrigger 4112 + wipe re-arm + restore sanitize
   (RC-9)

Audit deliverables (UNCOMMITTED, untracked): `reports/parity/DUNGEON_MECHANICS_AUDIT.md`
(triage, G-1..G-25 + content + data-blocks + live-verify) and 12 `DUNGEON_AUDIT_*.md` cluster
reports. `gameobject__GameObject_Use.md` is modified (door-clamp retraction, belongs with the
door commit's paper trail). Commit all reports together when convenient.

## UPDATE (post-reset): partials salvaged
- ES-1 completed + committed `d5f51f66` (added the two sites the fixer missed: GO-gossip
  endpoint split per Player.cpp:12042, cmd-13 chained script endpoints per ScriptMgr.cpp:2094;
  includes ES-2's BUDDY_BY_GO resolution).
- Onyxia RA-12/13/14 committed `62ed3aa5` (kite tests added).
- AQ20 RB-8/9/10 committed `5957f32a`.
- Stratholme SS-4/5/6 partial REVERTED (fragments only, SS-4 core absent) — still OPEN, redo
  from the finding. Uldaman MID-2/MID-5 left no diff — still OPEN.

## (historical) IN THE WORKING TREE — 4 partial fixer diffs (compile, full nextest 1228/1228
green, but the fixers died before finishing their gates/reports — REVIEW EACH AGAINST ITS
FINDING before committing; do NOT blind-commit)

Safety copies of each diff: scratchpad `partials/*.patch` (session dir). The diffs:

- `crates/world-core/src/world.rs` (+~73) — **ES-1 GO-dbscript endpoint reversal** (agent had
  ~66 tool-uses, likely near-complete). Verify against DUNGEON_AUDIT_engine_sweep.md ES-1: every
  GO-initiated script kind (go_use, go_template_use, goober data6, camera, chest events, GO
  gossip) must pass upstream's (source=GO, target=user) endpoints; check the 37b6bc62/0880cd2d
  regression tests still pin; check whether it added the promised regression tests (grep new
  test fns in world.rs diff).
- `crates/content/src/kalimdor/ruins_of_ahnqiraj.rs` (+~225) — **RB-8/9/10** (Andorov
  re-spawn/persist latch, last-wave→Rajaxx charge, Buru 20% egg hatch).
- `crates/content/src/kalimdor/boss_onyxia.rs` (+~105) — **RA-12/13/14** (edge-triggered FAIL,
  Fireball threat wipe, check_in_lair polarity). NOTE instance-side RA-12 may also need
  onyxias_lair.rs — check the finding.
- `crates/content/src/eastern_kingdoms/stratholme.rs` (+~40) — **SS-4/5/6 barely started**
  (Baron-run combat/evade hooks). Probably easiest to review + finish or discard and redo.

Uldaman fixer (MID-2/MID-5) died with NO diff — nothing to salvage, redo from the finding.

## Next queue (after salvaging the partials)

world.rs serial queue: G-3 (MH-1 goober/camera native EventScript dispatch), G-4 (ES-2 GO
buddies), G-5 (open_lock P4 cluster ES-5/LE-1/MID-4/LK-6), G-9 **startquest full port
(user-approved: use_item quest-details + item-guid accept + LootMgr gate)**, G-6 dormant
negative-spawntime GOs, G-7 (ES-4), G-8 (ES-3 GO gossip), G-10..G-24 (see triage report).
Content queue: MID-2/MID-5 (redo), rest of section B by cluster.
Method that worked: parity-fixer agents, single-owner world.rs, parallel disjoint content
files, fixers do NOT commit — orchestrator reviews diff vs finding, commits with upstream: tag.

## Gate before "done" (not yet run on the full workspace this session)
SQLX_OFFLINE=true; cargo fmt --check; taplo fmt --check; cargo clippy --workspace --all-targets
-- -D warnings; cargo nextest run --workspace; cargo test --workspace --doc; ast-grep scan;
typos. (Dev DB has migration 0074 applied; offline builds use the committed .sqlx cache.)

## Live-verify queue
See section D of DUNGEON_MECHANICS_AUDIT.md (corpse gear visual, elevators, graveyard
tie-break, BRD arena movement, Naxx Sapphiron/KT specifics, suppression cadence).


## UPDATE 2 (2026-07-02 ~15:30): waves 2-4 landed on main

Method held: parity-fixer fleets on disjoint content files, orchestrator reviews + commits.
Waves 2-4 commits (content, all gate-green on -p content nextest/fmt):
9598613e Strat Baron-run · 7a674138 DM Mizzle path · 6e0a13e6 MC rune/cache/Majordomo ·
df0309e9 Uldaman keepers · c957a54d BRS stadium · ae5ecd38 ZG spell scripts · 450717bb AQ40
doors/trio/ATs · e3995d8f Naxx tail · 2ac5554c Scholo · 83c31f48 BWL Nef/Scepter/Vael ·
c9fdeab8 BRD princess/prisoners · d1d3ae0a WC/BFD/RFK · b29e90fa SM Ashbringer/Trainees ·
93512a2d AQ20 traps/Moam/Ossirian · 5f2202b8 low-EK · 68c8ac70 ZF · c23fb219 BRS Beast ·
36f479f7 Strat ziggurats/Bastion. Triage markers current in DUNGEON_MECHANICS_AUDIT.md.

### Remaining OPEN
- Content: BRD-5/8/9/10/11 (bar events + bridge ambush + Exploding Heart — scaffold patch in
  scratchpad partials/brd5-8-11-bar-events.patch, mostly redo), SS-3 (Strat gate traps +
  critter waves), MID-7, RA-16 (MC/BWL slots), residual polish items listed per report.
- ENGINE QUEUE — BLOCKED on the OTHER session's uncommitted world.rs/entities.rs/server.rs
  work (relog-to-entrance + graveyard cross-map). Once that lands: G-5 open_lock P4 cluster,
  G-9 startquest FULL PORT (user-approved), G-6 dormant negative-spawntime GOs (unblocks
  LK-1/LE-2/BRD-4/DM-3 + the RA-10/LE-4 dormancy halves), G-7 DESPAWN_SELF target, G-8 GO
  questgiver gossip, G-10 condition 33, G-11 movement-cmd fallback, G-12/G-13 evade order +
  invisibility clear, G-14 trap open_lock, G-15 SetGameObjectFlag MapEffect (+ on_player_enter
  Position; unblocks DM-4/BRD-3/SS-7/MH-7/LE-5 + Naxx portal flags), G-16 on_player_leave,
  G-17 corpse-despawn hook (Finkle), G-18 skip-top-threat, G-19 escort group credit, G-20 lock
  skill check, G-22 gong re-ring gating, G-23 pagetext, G-24 areatrigger veto, ES-2 remainder
  (GO_LOCK_STATE etc.), + small verbs noted in fixer residuals (respawn-by-guid raising parked
  despawns, GO-despawn effect, orientation-only facing, start_relay_with_target, 10254
  SpellScript in world_scripts).
- Live-verify queue: section D of the triage report.
- Session limits killed two fixer fleets (~11:10 and ~15:00, resets 13:50/18:50) — salvage
  procedure both times: check tree compiles/tests, review each partial vs its finding, finish
  small gaps (bindings/report notes) solo, commit; discard scaffolding-only fragments.


## UPDATE 3 (2026-07-03): engine heavyweights + verb consumers landed; only the tail remains

All content findings and the big engine gaps are DONE and pushed to origin/main (HEAD eaa299d5
at handoff — a portal WIP by the user sits uncommitted on top; do NOT touch bin/portal/).
Landed since UPDATE 2 (all gate-green, upstream: tagged, tested):
- G-5 open_lock full GO-Use pipeline + G-14 trap disarm (85a2fddd)
- G-9 item startquest — query/accept/loot-gate; client-driven, use_item premise was wrong (2fbeecc8)
- G-6 dormant negative-spawntime GOs + respawn-by-guid seam + quest couplings (3d79b9e0)
- G-15/G-16/G-17 engine surfaces: SetGameObjectFlag / DespawnGameObject / SetCreatureNpcFlags
  effects + on_player_enter_at / on_player_leave / on_creature_corpse_removed hooks (4c9a6f29),
  consumed by f4231ae3 (DM), b73fc3b3 (BRD/BRS/BWL), f4cc072b (Naxx), 8f409087 (Strat/ST/Gnomer)
- G-7/G-22/G-23 + ES-2 buddy resolution — dbscript executor tail (d595362b)
- content: Stratholme ziggurats+traps, BRD bar events, ST event visuals, Stoned script,
  Maraudon larva disarm, BWL suppression pulse (many commits; see git log)

### STILL OPEN — the engine tail (all serialize through crates/world-core/src/world.rs; one
### owner at a time. Each is a named finding in DUNGEON_MECHANICS_AUDIT.md + the cluster reports):
- G-12 (RC-4): engine dispatches reset() before on_evade(), inverse of C++ — Viscidus post-wipe
  suicide marks the encounter DONE; Ouro mounds / C'Thun stomach leak. BROAD: touches every
  encounter's reset ordering — do this one carefully and alone, verify no regression across the
  boss-AI test suite.
- G-13 (RC-5): set_invisible never cleared on evade — Ouro/Viscidus stay invisible after a wipe.
  Pairs naturally with G-12 (same evade seam).
- G-8 (ES-3, RA-4): QUESTGIVER-GO gossip menus never offered — send_prepared_quest/build_gossip
  are creature-only. Punchographs, Un'Goro pylons, BWL Orb of Command, Soothsaying inert.
- G-10 (DM-1): CONDITION_LAST_WAYPOINT (33) unported + ConditionContext lacks the NPC source —
  fails closed, hides the Pusillin chase gossip → Crescent Key unobtainable → DM East blocked.
- G-11 (DM-2): SCRIPT_COMMAND_MOVEMENT (cmd 20) waypoint arm lacks the creature_movement_template
  fallback + scripted walks never fire dbscripts_on_creature_movement — Ironbark's door script
  never runs, Alzzin unreachable. (Note: the SummonCreatureOnPath route already works — DM-5
  proved it; this is the cmd-20 shortcut specifically.)
- G-18 (SS-15, MID-8): skip-top-threat target selector on ScriptCtx — Jandice Banish / Anastari
  Possess / Doan Polymorph should skip the main tank. One verb closes 4+ sites.
- G-19 (BRD-12): escort completion credits only the escorting player, not the group.
- G-20 (LE-8, MID-9): Pick Lock / blasting on a DOOR bypasses the lock-skill validation
  server-side (the 1.12 client honors the wire flag; the exploit is skill 1 opening lock-300).
- G-24 (RC-12): areatrigger veto seam — let an instance script veto a teleport areatrigger (Naxx
  Frostwyrm wing-gate). Check whether it's already partially covered before building.
- Content-only leftovers (can run parallel to a world.rs owner): MID-7 (SM FAIL despawn matrix),
  SS-8/9/10 (Strat abomination march / Aurius+Barthilas / undead movement polish), BRS-6 tail
  facing residual, various cosmetic residuals flagged per cluster report.

### Live-verify queue (needs the real 1.12 client — a dedicated session, MCP drives it):
section D of DUNGEON_MECHANICS_AUDIT.md — corpse worn-gear render, GO elevators (crash-sensitive,
do NOT speculate), graveyard tie-breaks, BRD/BRS arena movement, Naxx Sapphiron/KT specifics,
suppression pulse cadence, Razuvious possess bar.

### Method that worked (18+ fixer rounds): parity-fixer agents, single-owner world.rs, parallel
disjoint content files, fixers do NOT commit — orchestrator reviews each diff vs its finding and
commits with an upstream: tag. DB is up (mangos:mangos@127.0.0.1:5432/mangos, schema vanilla);
offline builds use the committed .sqlx. Gate before "done": SQLX_OFFLINE=true; cargo fmt --check,
taplo fmt --check, cargo clippy --workspace --all-targets -- -D warnings, cargo nextest run
--workspace, cargo test --workspace --doc (NOTE: portal doctest currently red from the user's
uncommitted portal WIP — ignore it, it is not our code), ast-grep scan, typos.
