---
area: Scholomance (map 289) + Stratholme (map 329) dungeon mechanics
slice: instance scripts, doors/gates, GO events, boss encounters, quests, traps, graveyard
cpp_root: ../mangos-classic
rust: crates/content/src/eastern_kingdoms/{scholomance.rs,stratholme.rs} + world-core engine
checked: 2026-07-02
status: PARTIAL (SS-2/SS-4/SS-5/SS-8/SS-10/SS-15 verified against the oracle and resolved 2026-08-03; every other finding already carried a Resolution; SS-9 stays OPEN — the Barthilas run is missing upstream's `!IsInCombat()` gate, see its Status bullet)
---

# Summary

Scholomance is a faithful, near-complete port: the boss-gate state machine, shadow-portal
room traps, Rattlegore entrance-room reseed, Dawn Gambit, Gandling summon/teleport, and the
Kirtonos brazier chain (data-driven) all check out against the C++ oracle and the DB. Its
findings are minor (guardian re-seal, a missing triggered summon, cosmetics) — SS-11, SS-12,
and SS-13 are FIXED (2026-07-02, see per-finding Resolutions), and SS-6 + SS-7 are FIXED
(2026-07-02, the SetCreatureNpcFlags/SetGameObjectFlag consumers of engine 4c9a6f29).
Stratholme is the divergent half: the Rust `InstanceStratholme` module doc itself admits the
"big sub-events" are follow-ups, and the oracle confirms they are real, reachable, and
player-visible — the ziggurat acolyte/crystal SPECIAL flow (which is the ONLY live path that
opens the gauntlet/slaughter ports toward Ramstein/Baron), the whole Scarlet Bastion defense
chain (Timmy the Cruel never spawns), the two gate traps with plagued critters, and the
instance enter-combat/evade wiring (Baron door seal, Aurius join, run-clock pause, all FAIL
paths) are absent. 15 findings total: 7 broken-visible, 4 broken-subtle, 4 cosmetic.
Named risks from the dispatch: the postbox P4 risk and Kirtonos brazier P3/P1 risk are
REFUTED in code (open_lock routes DOOR/BUTTON to the full `gameobject_use` pipeline, which
fires GoUseScript + template + guid dbscripts); the item-startquest P5 sweep found exactly
one item.

# Findings

## SS-1: Ziggurat acolyte/crystal SPECIAL flow — Slaughter Square never opens live [broken-visible]
- Instance: Stratholme (UD). Category: (1) doors + (4) encounter. Pattern: new (unported C++ surface).
- C++: stratholme.cpp:560-638 (`DoSortZiggurats`), 778-805 (`ThazudinAcolyteJustDied` — per-ziggurat
  acolyte clear → zone yell SAY_ANNOUNCE_ZIGGURAT_1..3, crystal `SPELL_SUICIDE` (7), SetData
  BARONESS/NERUB/PALLID = SPECIAL), 85-99 (`StartSlaughterSquare` — all three SPECIAL →
  SAY_ANNOUNCE_RIVENDARE + open GO_PORT_GAUNTLET 175374 + GO_PORT_SLAUGHTER 175373).
- Rust: stratholme.rs — `on_creature_death` (1001-1033) has NO arm for NPC_THUZADIN_ACOLYTE
  10399 or NPC_CRYSTAL 10415; nothing ever sets a ziggurat slot to SPECIAL;
  `all_ziggurats_special` (947-951) is consulted ONLY in `on_object_create` (reload). The
  crystals never die, the announcer yells never fire, and in a live run the two portcullises
  toward Slaughter Square never open by script (boss kills set DONE, which opens only the
  ziggurat's own door).
- Reachability: DB map 329 spawns 16 acolytes (10399) and 3 crystals (10415); every UD-side
  run hits this. (Ziggurat doors on reload accept DONE|SPECIAL, so a reload masks it.)
- Fix sketch: track acolytes per ziggurat (the C++ sorts by 35yd distance to each ziggurat
  door — a MapScript port can sort by the three known door positions at create time), on the
  last acolyte of a ziggurat: yell, kill/suicide its crystal, set slot SPECIAL; when all
  three SPECIAL: Rivendare announce + open both ports. Content-specific.
- Resolution: FIXED — `on_creature_create` now bins acolytes (35 yd 2D) and crystals (50 yd 2D)
  per ziggurat against the three static door spawn points (`ZIGGURAT_DOOR_POS`, world-DB
  `gameobject` 175380/175379/175381 on map 329 — the C++ sorts against the live door objects,
  which are these same static spawns), and tracks the highest-spawned acolyte as the announcer
  (the C++ max-height pick; the DB announcer at z 156.6 sits >35 yd from every door, so the
  distance bins exclude it exactly like upstream's explicit erase).
  `thuzadin_acolyte_died` empties the bin → `SAY_ANNOUNCE_ZIGGURAT_1..3` via the announcer
  (`MonsterScriptTextGuid`, entry-keyed fallback), crystal `CreatureCastSpell` self-cast of
  `SPELL_SUICIDE` (7, engine instakill path), `set_data(slot, SPECIAL)`; the ziggurat arm of
  `set_data` now runs `start_slaughter_square()` on SPECIAL (store-first order like upstream) —
  Rivendare announce (-1329007) + `UseDoorOrButton` on 175374 + 175373.
  `all_ziggurats_special` tightened to the strict upstream `== SPECIAL` (a DONE boss with its
  crystal standing no longer opens the ports on object-create). Respawn guard: this engine
  re-fires the create hook on respawns (upstream only fires `OnCreatureRespawn`), so bins fill
  once per guid (`first_bin`). crates/content/src/eastern_kingdoms/stratholme.rs:889-919
  (consts), :1105-1136 (`all_ziggurats_special`/`start_slaughter_square`), :1150-1195
  (`first_bin`/`thuzadin_acolyte_died`), :1409-1431 (create bins), :1503 (death arm),
  :1596-1609 (`set_data` SPECIAL arm). Tests:
  `clearing_a_ziggurats_acolytes_shatters_its_crystal`,
  `the_first_cleared_ziggurat_does_not_open_the_slaughter_ports`,
  `all_three_shattered_crystals_open_the_slaughter_ports`.

## SS-2: Scarlet Bastion defense chain + Timmy the Cruel missing [broken-visible]
- Instance: Stratholme (Live). Category: (4) encounter. Pattern: new.
- C++: stratholme.cpp:126-147 (`OnCreatureCreate` sorts Crimson defenders into 8 defense
  points), 727-745 (`OnCreatureDeath` — a cleared defense group fires `DoScarletBastionDefense`),
  807-961 (`DoSpawnScarletGuards`, `DoSpawnScourgeInvaders`, `DoMoveBackDefenders`); TIMMY step
  summons NPC_TIMMY_THE_CRUEL 10808 at scourgeInvaders[0] when the courtyard Crimson pack
  (40yd of defensePoints[TIMMY]) is dead; Balnazzar's death drives the CRIMSON_THRONE invader
  wave; barricade/stairs steps move defenders back; ENTRANCE/INNER_BASTION waves of 5
  Skeletal Guardians/Berserkers; HALL_OF_LIGHTS/INNER_BASTION_2 spawn scarlet guards; yells
  YELL_BASTION_* (-1329023..28).
- Rust: stratholme.rs — no Crimson defender tracking of any kind (grep for 10808/Timmy/
  10420/10424/10418/10419/10425 across crates/content + world-core: nothing).
- Reachability: creature 10808 has NO static spawn on map 329 (DB count = 0) — Timmy can
  ONLY exist via this event. Every Live-side clear of the courtyard should spawn him; he is
  a famous named drop source (Timmy's Galoshes).
- Fix sketch: port the defense-point sort (positions are constants in stratholme.h) into
  `on_creature_create`/`on_creature_death`, with the seven step actions as MapEffects.
  Content-specific.

- Resolution (SS-2): FIXED on main (fixer interrupted before writing this note; verified by the
  orchestrator) — the Bastion defense chain now bins the defense-point groups against their sort
  points, each wiped bin fires its step (defenders falling back, the scarlet-guard
  reinforcements, the Scourge invader waves loosed by Balnazzar's death), and clearing the
  courtyard pack summons Timmy the Cruel exactly once. Tests:
  `clearing_the_courtyard_pack_summons_timmy_once`,
  `balnazzars_death_looses_the_crimson_throne_invaders`.

## SS-3: Gauntlet gate traps + plagued critters missing [broken-visible]
- Instance: Stratholme (both sides). Category: (7) traps. Pattern: new.
- C++: stratholme.cpp:964-996 (`DoGateTrap` — closes the 2x2 portcullis pairs 175351+175350 /
  175355+175354, arms 30-min cooldown, 20 s reopen, 2 s critter delay) + 1000-1052 (Update:
  proximity scan — any non-GM player OR PET within 5.5yd of gateTrap[0] (3612.29,-3335.39,
  Scarlet side) or gateTrap[1] (3919.88,-3547.34, UD side) springs it; then 30 random-point
  summons of ONE critter type (Plagued Rat 10441 / Insect 10461 / Maggot 10536) that
  immediately `Attack` the player).
- Rust: nothing — no PORT_TRAP/plagued handling anywhere (grepped). The four portcullises
  spawn open (data0=1) and never close.
- Reachability: both trap squares sit on the mandatory paths between the two sides; every
  full run crosses at least one.
- Fix sketch: MapScript::update proximity check needs player positions — either a
  player-position query on the map ctx or a data-side areatrigger; the door close/open +
  timed critter waves are plain MapEffects. Content-specific (may need one engine verb to
  enumerate player positions from a MapScript).
- Resolution: FIXED 2026-07-02, content-only (no engine verb needed). Verified first that no
  faithful data seam exists: AreaTrigger.dbc has no volume at either trap square (map-329
  triggers: 2187/2209/2210/2221 only) and the DB has no TRAP-type GO there (only the 4
  door-type portcullises + the Cannonball trap 176211) — upstream is a raw
  `instance_stratholme::Update` player/pet scan. Ported via the hidden-controller idiom
  (cf. Darrowshire 10947): `InstanceStratholme` parks an invisible "Stratholme Trigger"
  (14646, a vanilla template native to this map) on each trap square when its portcullis
  pair spawns (`summon_gate_trap_watcher`, stratholme.rs:1496) and adopts it on arrival
  with a gate-index NotifyCreature (`on_creature_create` arm, stratholme.rs:1598). The
  entry-bound `GateTrapWatcher` (stratholme.rs:1115, lib.rs:612) senses via
  `move_in_line_of_sight`: any non-GM player, or a non-GM player's pet/charm
  (`controlling_player`), within 5.5 yd 2D of the square springs the trap through native
  slots `TYPE_GATE_TRAP_SCARLET/UNDEAD` (10/11, above the persisted range). The instance
  owns the exact upstream state machine: `spring_gate_trap` (= `DoGateTrap`,
  stratholme.rs:1517) slams both portcullises and arms the 30-min rearm / 20-s reopen /
  2-s critter clocks (`m_gateTrapTimers[gate][0..2]` → `gate_trap_{reset,reopen,critters}_ms`),
  ticked at the top of `update()` (stratholme.rs:2129); `spawn_plagued_critters`
  (= `DoSpawnPlaguedCritters`, stratholme.rs:1551) rolls ONE of rat 10441 / maggot 10536 /
  insect 10461 per wave and places 30 as manual-despawn (DEAD_DESPAWN-parity) summons at
  random points within 8 yd of the square. 6 instance tests + 1 lib.rs binding guard added
  (`gate_trap`/`watcher`/`critter` tests, stratholme.rs instance_tests). Two knowing,
  minor divergences: (1) critters are not force-`Attack`ed onto `GetPlayerInMap()` — the
  faction-16 level-55 critters acquire the party standing on the sprung trap through
  normal proximity aggro (no player-anchored summon-attack MapEffect exists); (2) the wave
  spawns even if the map momentarily has zero players (upstream's `GetPlayerInMap()` null
  gate — unreachable in practice 2 s after a player sprang it).

## SS-4: InstanceStratholme has no enter-combat/evade wiring — Baron door, Aurius join, run-clock pause, and every FAIL path dead [broken-visible]
- Instance: Stratholme. Category: (1)+(4). Pattern: new (hook exists in engine, unused here).
- C++: stratholme.cpp:640-689 — OnCreatureEnterCombat: Baron → SetData(TYPE_BARON,
  IN_PROGRESS) (seals GO_ZIGGURAT_DOOR_5, re-seals gauntlet after fail, arms the 5 s Aurius
  summon when TYPE_AURIUS==DONE); Baroness/Maleki/Nerub/Ramstein IN_PROGRESS; abom aggro →
  TYPE_RAMSTEIN SPECIAL (opens gauntlet port on FIRST AGGRO, not first death); mindless/
  black-guard aggro → TYPE_BLACK_GUARDS IN_PROGRESS. OnCreatureEvade: all the FAIL arms,
  including Ramstein evade re-opening the Slaughterhouse door and abom evade FAIL stopping
  the march. Update:1138 gates the 45-min clock on `GetData(TYPE_BARON) != IN_PROGRESS`.
- Rust: stratholme.rs implements neither `on_creature_enter_combat` nor `on_creature_evade`
  (grep: absent). Nothing in the tree ever calls `set_data(TYPE_BARON, IN_PROGRESS)` (only
  tests do). Consequences, all live: the Baron fights with his door open; enlisted Aurius
  NEVER joins the fight (aurius_summon_ms is only armed inside the IN_PROGRESS arm) — the
  whole Medallion of Faith payoff is inert despite being ported; the 45-min clock keeps
  ticking during the Baron fight (update():1391 checks a slot that is never IN_PROGRESS), so
  the run can fail mid-kill — upstream explicitly prevents this; no wipe ever sets FAIL, so
  e.g. a Ramstein wipe leaves the Slaughterhouse door shut with him outside it.
- Reachability: every Baron attempt; Aurius path needs quest 5122 (Medallion of Faith, item
  12845 from Malor's Strongbox in the instance — self-contained).
- Fix sketch: add the two hooks mirroring the C++ switch; ~40 lines. Content-specific,
  highest value-per-line of the whole report.
- Resolution: neither hook was implemented, so nothing outside the tests ever set TYPE_BARON IN_PROGRESS. `InstanceStratholme::on_creature_enter_combat` and `on_creature_evade` in `crates/content/src/eastern_kingdoms/stratholme.rs` now mirror `instance_stratholme::OnCreatureEnterCombat` (stratholme.cpp:640-662) and `OnCreatureEvade` (stratholme.cpp:664-689) arm for arm: Baroness Anastari / Maleki the Pallid / Nerub'enkan / Ramstein / the Baron raise IN_PROGRESS; the FIRST abomination AGGRO (not its death) sets TYPE_RAMSTEIN SPECIAL; mindless-undead and Black Guard aggro raise TYPE_BLACK_GUARDS IN_PROGRESS; and every evade arm fails its slot, with Ramstein's additionally re-opening `GO_ZIGGURAT_DOOR_RAMSTEIN` for his walk back. That makes the Baron door seal, the enlisted-Aurius join and the 45-minute run-clock pause live. Pinned by `engaging_the_baron_seals_his_door_and_releasing_reopens_it`, `the_run_clock_pauses_while_the_baron_fights`, `enlisted_aurius_joins_when_the_baron_is_engaged` and `the_last_abomination_looses_ramstein` (green 2026-08-03).

## SS-5: Ysida not re-summoned on player enter after run resolution [broken-subtle]
- Instance: Stratholme. Category: (4). Pattern: new.
- C++: stratholme.cpp:58-69 — OnPlayerEnter: TYPE_BARON_RUN DONE → summon Ysida alive at
  stratholmeLocation[8]; FAIL → summon her and cast 29266 (feign death) so latecomers/
  re-entrants see the outcome.
- Rust: no `on_player_enter` impl for InstanceStratholme. A player who relogs/re-enters after
  the run resolved finds no Ysida at all if her temp-spawn is gone (quest 8945 turn-in is on
  her — a player who got kill credit but re-entered later cannot turn in).
- Fix: implement on_player_enter mirroring both arms. Content-specific.
- Resolution: `InstanceStratholme::on_player_enter` in `crates/content/src/eastern_kingdoms/stratholme.rs` re-summons Ysida at `YSIDA_MOVE_POS` whenever `slot(TYPE_BARON_RUN)` is ENCOUNTER_DONE or ENCOUNTER_FAIL and no Ysida handle is held, and `ysida_spawned` lays `SPELL_YSIDA_FEIGN_DEATH` on a FAIL-run spawn — both arms of `instance_stratholme::OnPlayerEnter` (stratholme.cpp:58-69). Constants checked by number: `stratholmeLocation[8]` = 4041.9/-3337.6/115.06/3.82 (stratholme.h:142) and the feign-death spell 29266 (stratholme.cpp:67). Deliberate narrowing, recorded here rather than left implicit: the port gates on `self.ysida.is_none()` (the handle is nulled by her death) where upstream summons a fresh Ysida for EVERY entering player, which would stack duplicates. Pinned by `a_late_entrant_finds_ysida_resummoned_after_the_run_resolved` (green 2026-08-03).

## SS-6: Baron Ultimatum aura + Ysida flag/movement choreography missing [broken-visible]
- Instance: Stratholme. Category: (3)+(4). Pattern: new (Rust code comment labels the aura a
  "cosmetic follow-up" — it is the signature countdown icon of the 45-min run).
- C++: stratholmeScripts.cpp:61-91 — gauntlet gate use casts SPELL_BARON_ULTIMATUM 27861 on
  EVERY group member lacking it; stratholme.cpp:226-227 strips Ysida's
  questgiver+gossip flags when she is summoned caged (template npcflags=3); :386-392 on
  success — cage opens, Ysida walks out (MovePoint loc[8]) and gets her flags back; :1164-1167
  on first expiry Ysida walks out to face the Baron.
- Rust: stratholme.rs GauntletGate (1503-1510) sets the run state only — no aura (comment:
  needs a player-cast verb EventCtx lacks); Ysida keeps npcflags=3 while caged (players can
  gossip a hostage through the cage; harmless for 8945 since the objective is kill credit,
  but visibly wrong), and never walks out on success/fail.
- Reachability: every Dead Man's Plea run (8945). The success-path `RewardMapPlayers`
  already removes 27861 — currently a no-op since nothing applies it.
- Fix sketch: add an EventCtx/MapEffect "cast spell on all map players (group of user)"
  verb — same shape as the existing RewardMapPlayers — plus SetCreatureUnitFlag off/on for
  Ysida at summon/success and a CreatureMoveToPoint on resolution. General-engine (the verb)
  + content-specific.
- Resolution: FIXED 2026-07-02, in two parts. Aura + walk-out landed earlier (9598613e:
  RewardMapPlayers casts 27861 at run start, Ysida MovePoints out on success/expiry). The
  npc-flag residual now rides `MapEffect::SetCreatureNpcFlags` (engine 4c9a6f29):
  `InstanceStratholme::ysida_spawned` (stratholme.rs:1582-1607) strips
  QUESTGIVER|GOSSIP when she materialises into an IN_PROGRESS run (the caged summon —
  the FAIL/DONE re-summons keep template flags 3, exactly upstream's summon-site-only
  `RemoveFlag`), and the TYPE_BARON DONE arm restores them after her walk-out
  (stratholme.rs:2019-2026); a failed run never restores them, like upstream. Bonus
  routing fix in the same file: Aurius's three npc-flag toggles went through
  `SetCreatureUnitFlag` (which writes `UNIT_FIELD_FLAGS` — bits 0x3 there are
  SERVER_CONTROLLED|NON_ATTACKABLE, so his post-Baron "restore" actually made him
  unattackable and never returned his cursor); all three now use `SetCreatureNpcFlags`
  (aggro strip :2295-2300, death restore :2041-2046, turn-in strip :2062-2069 — the
  turn-in now also strips QUESTGIVER only, matching upstream's single-flag RemoveFlag),
  plus the missed OnCreatureCreate re-create strip (:1631-1642). Tests:
  `caged_ysida_loses_her_gossip_until_the_baron_falls_in_time`, negative arm added to
  `the_run_fails_when_the_ultimatum_timer_expires`.

## SS-7: Gauntlet gate 175357 missing the GO_FLAG_LOCKED create patch [broken-subtle]
- Instance: Stratholme. Category: (3) key gate. Pattern: 2-adjacent (create-block field).
- C++: stratholme.cpp:157-161 — OnObjectCreate(GO_GAUNTLET_GATE1): `SetFlag(GAMEOBJECT_FLAGS,
  GO_FLAG_LOCKED)` with the comment "unless flag is set, client will not respond as
  expected. DB bug?". DB confirms: template flags=0, lock 879 (= Key to the City item 12382,
  or lockpicking 300).
- Rust: no flag patch; the gate spawns with template flags=0, so the 1.12 client treats it
  as unlocked and opens it with a bare click — the Key-to-the-City requirement on the Baron
  run start is bypassed (its twin 175356 and the King's Square/service gates carry the same
  lock; only 175357 is patched upstream).
- Fix: set the LOCKED flag in the create block for entry 175357 on map 329 (instance
  on_object_create → MapEffect, or a gameobject_addon-style patch). Content-specific.
- Resolution: FIXED 2026-07-02 — `InstanceStratholme::on_object_create` grew a
  `GO_GAUNTLET_GATE1` arm pushing `MapEffect::SetGameObjectFlag { 175357, GO_FLAG_LOCKED,
  on: true }` (stratholme.rs:1724-1733; consts :815-819), replicating upstream's "DB bug?"
  create patch bug-for-bug (only 175357 is patched; its twin 175356 stays as the DB has
  it, like upstream). Test: `the_gauntlet_gate_spawns_carrying_the_locked_flag`.
- Resolution: the patch is kept, but it is not an upstream bug to mirror. The live
  `gameobject_template` row for 175357 has `flags = 0`, so raising `GO_FLAG_LOCKED` works around a
  DB defect and is the correct behaviour; the code comment no longer calls it replicated
  (eb11dc3c). No UPSTREAM_BUGS entry.

## SS-8: Slaughter Square abomination march missing [cosmetic]
- Instance: Stratholme. Category: (4). Pattern: new. (Module doc admits "positional follow-up".)
- C++: stratholme.cpp:261 (20 s `m_slaughterSquareTimer` armed on first abom SPECIAL) +
  1221-1251 (every 30-45 s one idle abomination walks to a random point near GO_PORT_SLAUGHTER),
  :331-343 FAIL stops movers.
- Rust: aboms stand still until pulled; also the gauntlet-port toggle rides the first abom
  DEATH instead of first AGGRO (folds into SS-4's missing enter-combat arm).
- Fix: timer in update() + a CreatureMoveToPoint at a random point near the door. Content-specific.
- Resolution: the abominations stood still until pulled. `InstanceStratholme::update` in `crates/content/src/eastern_kingdoms/stratholme.rs` now runs the march: `slaughter_square_ms` is armed when the square opens and, on each expiry, walks the first not-yet-marched abomination with `MapEffect::CreatureMoveToPoint` at a uniform random point within `SLAUGHTER_MARCH_RADIUS` (10.0) of `GO_PORT_SLAUGHTER_POS`, then re-arms with `urand(30, 45) * 1_000` and records the mover in `abominations_marched` — matching `m_slaughterSquareTimer`'s 20 s arm, its 30-45 s cadence, its 'first alive, not-walking abomination then break' pick and its `GetRandomPoint(door, 10.0f)` (stratholme.cpp:261, 1221-1251); the FAIL arm clears the timer, as upstream's `m_slaughterSquareTimer = 0` does. Pinned by `an_idle_abomination_marches_toward_the_slaughter_port` and `a_gauntlet_wipe_stops_the_slaughter_square_march` (green 2026-08-03).

## SS-9: Aurius/Barthilas edge conditions [broken-subtle]
- Instance: Stratholme. Category: (4)/(5). Pattern: new.
- C++: stratholme.cpp:105-108 (Aurius spawns KNEELING; questgiver flag stripped at create
  when TYPE_AURIUS==DONE — reload guard), :396-414 (post-Baron feign-death arc gated on
  `aurius->IsAlive()`, sets health to 1, interrupts casts), :701-703 (Aurius's actual death →
  SAY_AURIUS_DEATH), :430-437 (Barthilas run only if alive && !in-combat; SetWalk(false)),
  :761-768 (OnCreatureRespawn: Barthilas respawns at the throne once the run started).
- Rust: stratholme.rs — no kneel, no create-time flag strip, Baron-DONE arm (1161-1178)
  applies the yell/feign/flags to Aurius even if he died in the fight (upstream: silently
  nothing; his corpse just lies there), no death yell on his real death, Barthilas move/
  teleport unguarded by alive/in-combat, and the MapScript trait has no on_creature_respawn
  hook for the throne relocation.
- Fix: alive-guard needs a unit_health check before queueing the Aurius finale; kneel/flag
  strip in on_creature_create; respawn relocation needs a new (small) MapScript hook —
  general-engine for the hook, content for the rest.
- Status 2026-08-03: ESCALATED, do not close — three of the four edges hold, the Barthilas one is HALF ported. Verified in `crates/content/src/eastern_kingdoms/stratholme.rs`: (a) Aurius kneels via `MapEffect::SetCreatureStandState { state: STAND_STATE_KNEEL }` (8) in `on_creature_create`, with the `slot(TYPE_AURIUS) == ENCOUNTER_DONE` questgiver-flag strip beside it — `instance_stratholme::OnCreatureCreate` (stratholme.cpp:105-108); (b) `on_creature_death`'s NPC_AURIUS arm yells `SAY_AURIUS_DEATH` (-1329022, stratholme.h:101) and nulls `self.aurius`, so the Baron-DONE finale at the TYPE_BARON arm (`&& let Some(aurius) = self.aurius`) skips a corpse — upstream's `aurius->IsAlive()` gate (stratholme.cpp:396-414) and `OnCreatureDeath` (stratholme.cpp:701-703); (c) `MapScript::on_creature_respawn` exists (`crates/world-core/src/scripts.rs`) and relocates Barthilas to `BARTHILAS_THRONE_POS` = `stratholmeLocation[1]` (4068.284/-3535.678/122.771/2.50, stratholme.h:135) once the run started — stratholme.cpp:761-768. WHAT IS MISSING: upstream gates the Barthilas run on `barthilas && barthilas->IsAlive() && !barthilas->IsInCombat()` (stratholme.cpp:427-439), and the port's `TYPE_BARTHILAS_RUN` IN_PROGRESS arm gates only on `let Some(barthilas) = self.barthilas` — that covers the ALIVE half (the handle is nulled in `on_creature_death`) but NOT the in-combat half, and neither the arm nor `ServiceGate::on_use` has any combat query available (no `unit_in_combat`-style predicate is exposed to a `MapScript`/`EventCtx`). Concretely: using the service gate while Barthilas is fighting the group yanks him to `BARTHILAS_DOOR_POS` and teleports him to the throne 8 s later, where upstream leaves him in the fight. Needed: an in-combat predicate for the instance layer (general-engine), then the one-line gate.

- Resolution (2026-08-04): the in-combat half of the Barthilas gate is ported; SS-9 closes.
  **The escalation's own blocker was false.** It said "no `unit_in_combat`-style predicate is exposed
  to a `MapScript`/`EventCtx`" — but `EventCtx::in_combat` (`crates/world-core/src/world.rs:2114`,
  over `melee.state`, tagged `upstream: Unit::IsInCombat`) and `EventCtx::is_alive` (`:2120`) both
  already existed, and areatrigger content was already using that exact gate shape. What was actually
  missing was one accessor: `EventCtx` had no `map_select_guid`, so a gameobject script could not ask
  the instance for its Barthilas handle. Added, copied verbatim from `ScriptCtx::map_select_guid`.
  **The load-bearing detail is that upstream's slot store sits OUTSIDE the guard**
  (`m_auiEncounter[type] = data`, stratholme.cpp:440). An embattled or dead Barthilas therefore still
  SPENDS the gate: it is one-shot either way, no run is armed, and `OnCreatureRespawn` still relocates
  a later respawn to the throne. A port that "skips the `SetData`" when he is busy would be wrong on
  all three counts, and would brick the arc for the lockout — so `store_slot` stays unconditional and
  only the yell/run/timer move behind the guard.
  Upstream evaluates the two live reads inside `SetData` itself, which a pure `MapScript` cannot do.
  They are sampled one call earlier in `ServiceGate::on_use` — same tick, off the instance's own guid
  store — and handed over through a native `DATA_BARTHILAS_BUSY = 12` slot, above `MAX_ENCOUNTER`
  (10) so it can never reach the persisted encounter blob, exactly like the existing
  `TYPE_GATE_TRAP_*` 10/11. The sample is consumed by the raise it was taken for, because upstream
  re-reads the creature every time and a stale `true` would silently kill the gate for good.
  **The zero-engine alternative was measured and rejected**: tracking combat from the
  `on_creature_enter_combat`/`on_creature_evade` hooks (the `scarlet_monastery` idiom) has an exact
  set edge but a leaky clear edge — three paths drop `melee.state` via `end_attack` without firing
  `on_creature_evade` (`world.rs` victim-off-map, victim-corpse-respawning, and GM-mode purge), so
  the flag would stick at `true` with Barthilas genuinely out of combat and permanently consume the
  run. Reading `melee.state` at the decision instant has none of those edges.
  Reachability: creature 10435 is a single stationary spawn (`movementtype 0`) on map 329, **44.70 yd**
  from the single spawn of gameobject 175368 — inside the same pull, so a straggler opening the gate
  while melee is on him is the ordinary case, not a corner.
  Pinned by `an_embattled_barthilas_stays_in_his_fight_and_still_spends_the_gate`, which asserts both
  halves (no run AND the slot spent). Mutation-checked twice against the full 552-test `content` lib
  suite: dropping `!self.barthilas_busy &&` fails exactly that test, and dropping the one-shot reset
  fails exactly that test. Workspace 4,127 passing.

## SS-10: Slaughter event polish — SAY_UNDEAD_DEFEAT, guard scatter, undead march [cosmetic]
- Instance: Stratholme. Category: (4). Pattern: new.
- C++: stratholme.cpp:453-457 (TYPE_BLACK_GUARDS DONE → Baron yells SAY_UNDEAD_DEFEAT
  -1329014), :317-325 (5 guards summoned at random points within 5 yd), :1199-1210 (each
  mindless undead runs to a random point at the square centre), :1060-1072 (guards march out
  to loc[5] when the 60 s timer fires — Rust only opens the door).
- Rust: stratholme.rs 1195-1210 / 1100-1115 / 1300-1336 — no yell, fixed-point spawns, no
  marches. Wave logic/counts/timers otherwise correct.
- Fix: one MonsterScriptText + CreatureMoveToPoint effects. Content-specific.
- Resolution: two of the three items land outright and the third's premise is refuted by the oracle. SAY_UNDEAD_DEFEAT: `const SAY_UNDEAD_DEFEAT: i32 = -1_329_014` in `crates/content/src/eastern_kingdoms/stratholme.rs` matches stratholme.h:97 and is emitted as `MapEffect::MonsterScriptText { entry: NPC_BARON, .. }` on the TYPE_BLACK_GUARDS DONE arm, per stratholme.cpp:453-457. Undead march: `MINDLESS_SCATTER = 20.0` around `SLAUGHTER_SQUARE_CENTER` = `stratholmeLocation[5]` (4033.044/-3431.031/119.055, stratholme.h:139) matches `baron->GetRandomPoint(stratholmeLocation[5], 20.0f)` at stratholme.cpp:1200-1203. Guard scatter: NEVER WAS A DIVERGENCE — upstream computes `GetRandomPoint(stratholmeLocation[6], 5.0f)` and then DISCARDS the result, summoning all five Black Guards at the raw `stratholmeLocation[6]` (stratholme.cpp:317-325), which is exactly what `BLACK_GUARD_SPAWN` (4032.602/-3378.506/119.752/4.74, = stratholme.h:140) does; the ledger row's `INVADER_SCATTER = 6.0` citation belongs to the Scarlet Bastion invader rush at stratholme.cpp:884, not to this mechanic. Residual, documented at the emit site: the 60 s march-out now happens (`MapEffect::RushCreaturesToPoint` to `SLAUGHTER_SQUARE_CENTER`, alive-filtered) but as one shared destination instead of upstream's per-guard `GetRandomPoint(stratholmeLocation[5], 10.0f)`, and it does not skip an in-combat guard. Pinned by `the_black_guards_defeat_makes_the_baron_gloat` and `the_cleared_zombie_flood_marches_the_black_guards_out` (green 2026-08-03).

## SS-11: Risen Guardian re-engage does not re-seal the portal room [broken-subtle]
- Instance: Scholomance. Category: (1) doors. Pattern: new.
- C++: instance_scholomance.cpp:339-353 — OnCreatureEnterCombat(NPC_RISEN_GUARDIAN) →
  `HandlePortalEvent(room, IN_PROGRESS)` which toggles the gate CLOSED when `!m_bIsActive`
  (the case after a FAIL/evade reopened it: re-engaging the surviving guardians seals the
  player in again).
- Rust: scholomance.rs `on_creature_enter_combat` (571-580) handles only the boss entries;
  a wipe reopens the gate (on_creature_evade, correct) but re-pulling the same guardians
  leaves it open for good.
- Reachability: any Gandling fight with a portal wipe where guardians survive.
- Fix: add a guardian arm mirroring seal_portal via portal_of_guardian. Content-specific, ~8 lines.
- Resolution: FIXED — `on_creature_enter_combat` grew the `NPC_RISEN_GUARDIAN` arm
  (`portal_of_guardian` → `seal_portal`, idempotent like upstream's `!m_bIsActive` toggle),
  crates/content/src/eastern_kingdoms/scholomance.rs:628-637. Tests:
  `re_engaging_a_surviving_guardian_re_seals_the_room`,
  `pulling_a_guardian_behind_a_sealed_gate_leaves_it_shut`.

## SS-12: Spectral Tutor's Image Projection summon omitted [cosmetic]
- Instance: Scholomance. Category: (4). Pattern: new.
- C++: scholomance.cpp:107-112 — on a successful SPELL_IMAGE_PROJECTION (17651) cast the
  tutor also triggers SPELL_IMAGE_PROJECTION_SUMMON 17653 (Spell.dbc: summon-wild of
  creature 11263, the projected image).
- Rust: scholomance.rs 895-903 casts only 17651 — the image never appears; the tutor just
  freezes 1 s and self-heals.
- Reachability: Spectral Tutor 10498 is common map-289 trash with the scriptname bound.
- Fix: one `cast_triggered(me, 17_653)` beside the projection cast.
- Resolution: FIXED — `SpectralTutorAi::update` now fires
  `ctx.cast_triggered(me, SPELL_IMAGE_PROJECTION_SUMMON)` (17653) on a successful 17651 cast,
  crates/content/src/eastern_kingdoms/scholomance.rs:966-969 (const at :894-897). No in-process
  test: the module's test pattern covers `MapScript` only (no `ScriptCtx` harness for
  `CreatureScript` AIs in crate tests); the summon itself is data-driven (17653 summon-wild
  of 11263 through the engine's spell effects).

## SS-13: Gandling spawn yell + Winter Veil model missing [cosmetic]
- Instance: Scholomance. Category: (4). Pattern: new.
- C++: instance_scholomance.cpp:252-260 — the six-wing summon does
  `DoScriptText(SAY_GANDLING_SPAWN)` (-1289000, skipped only when re-summoned by player
  enter) and casts SPELL_XMAS_GANDLING 26199 while Feast of Winter Veil is active.
- Rust: scholomance.rs 457-469 — silent summon, no holiday arm. (The OnPlayerEnter
  re-summon-on-reload half is a persistence-framework item — see Ledger notes.)
- Fix: MonsterScriptText on the summon effect; holiday model needs the game-event query verb.
- Resolution: FIXED — no new engine verb needed: the existing `MapScript::on_event_happened`
  hook (the Gurubashi-arena pattern) tracks Winter Veil (`GAME_EVENT_WINTER_VEIL` = game_event
  2, holiday 141 — verified single row in `vanilla.game_event`), and the summon's arrival is
  greeted from `on_creature_create` via a `GandlingSummon` NotSummoned→Pending→Arrived
  lifecycle (a GM-spawned Gandling takes neither greeting, matching upstream where the yell
  lives in `DoSpawnGandlingIfCan`). Guise = `CreatureCastSpell` self-cast of 26199 (upstream
  `TRIGGERED_NONE`), yell = `MonsterScriptTextGuid` -1289000 ("School is in session!",
  verified present in `vanilla.script_texts`), cast-before-yell order preserved.
  crates/content/src/eastern_kingdoms/scholomance.rs:70-77 (consts), :219-233 (lifecycle
  enum), :486-496 (summon queues Pending), :550-571 (arrival arm), :658-665
  (`on_event_happened`). The M4.f0 holiday-guise data path (`game_event_creature_data`) is
  guid-keyed for DB spawns and cannot cover this temp summon, so the script-side cast is the
  faithful mechanism. Upstream's `bByPlayerEnter` yell-skip stays moot until the OnPlayerEnter
  re-summon (persistence framework) lands — noted in the arrival arm's comment. Tests:
  `the_summoned_gandling_announces_himself`,
  `gandling_dons_his_guise_during_the_feast_of_winter_veil`,
  `a_gandling_the_script_did_not_summon_stays_silent`.

## SS-14: Second Dawn's Gambit fires the transform instantly upstream [cosmetic]
- Instance: Scholomance. Category: (2)/(4). Pattern: new.
- C++: instance_scholomance.cpp:440-448 — `HandleDawnGambitEvent` with a running timer
  (second flask use, event 5140 mid-fuse) transforms the Viewing Room IMMEDIATELY.
- Rust: scholomance.rs 419-424 ignores a re-use while the fuse ticks (a test pins the
  Rust behavior: `re_using_the_dawn_gambit_flask_does_not_restart_its_fuse`).
- Reachability: needs two Dawn's Gambit items (12368) in one visit — rare but legal.
- Fix (if wanted): on re-raise with fuse armed, fire immediately. Arguably an upstream
  accident; flag for judgment rather than blind mirroring.
- Resolution: FIXED — `set_data(EVENT_ID_DAWN_GAMBIT)` no longer swallows a re-use; it now
  calls one re-entrant `handle_dawn_gambit_event`
  (crates/content/src/eastern_kingdoms/scholomance.rs:394-405) that mirrors the upstream
  two-phase timer exactly: an unlit fuse (`None`) arms `GAMBIT_DELAY_MS` and returns, any
  other entry spends the fuse and looses `fire_dawn_gambit` on the spot. Call site
  scholomance.rs:459-467; module doc scholomance.rs:18-20. The judgment call the finding
  asked for is settled by the project rule, not by taste: bug-for-bug against the oracle,
  and the behaviour is not even obviously an accident (a second flask being the "detonator"
  is a coherent reading of `HandleDawnGambitEvent`'s own contract).
- Test inversion: `re_using_the_dawn_gambit_flask_does_not_restart_its_fuse` — which pinned
  the WRONG behaviour — is gone; `re_using_the_dawn_gambit_flask_fires_the_transform_immediately`
  (scholomance.rs:1362-1385) replaces it and additionally asserts the fuse is spent (no second
  fire on the next `update`).
- Fail-first (RED, before the fix, against unchanged `set_data`):

  ```
  test eastern_kingdoms::scholomance::tests::re_using_the_dawn_gambit_flask_fires_the_transform_immediately ... FAILED
  thread '...' panicked at crates/content/src/eastern_kingdoms/scholomance.rs:1377:9:
  assertion failed: sm.take_effects().iter().any(|e|
          matches!(e, MapEffect::CreatureCastSpell { spell, .. } if *spell ==
              super::SPELL_STUDENT_TRANSFORM))
  Summary [0.004s] 1 test run: 0 passed, 1 failed, 517 skipped
  ```

- GREEN (after the fix): `Summary [0.012s] 22 tests run: 22 passed, 496 skipped`
  (`cargo nextest run -p content scholomance`), whole crate `522 tests run: 522 passed`.
- Suspected upstream bug (recorded, NOT replicated): `instance_scholomance::Update` burns the
  fuse with `if (m_uiGambitTransformTimer < uiDiff)` — strictly less. A diff that lands
  exactly on the remaining fuse decrements the timer to 0 instead, and the outer
  `if (m_uiGambitTransformTimer)` then never runs again, so the gambit silently never fires.
  On CMaNGOS this is unreachable in practice (Update's diff is real elapsed ms), but the port
  drives `MapScript::update` with a FIXED `TICK_INTERVAL` of 500 ms (world.rs:357, 19982) and
  the fuse is 12 000 ms — an exact multiple — so replicating the `<` would strand every Dawn
  Gambit at zero, deterministically. The port keeps `remaining <= diff`
  (scholomance.rs:615-625), which reproduces upstream's *observable* behaviour on a
  variable-diff server. Parity in behaviour, not in shape.
- Resolution: SS-14's "blind mirroring" question is settled above (upstream's re-use detonation
  is ported; it is not a bug). The strict-`<` fuse is an upstream bug the port does not replicate;
  now filed in `docs/porting/UPSTREAM_BUGS.md` (A Dawn's Gambit fuse that runs out exactly on a
  tick never fires) and pinned by `a_dawn_gambit_fuse_that_runs_out_exactly_on_a_tick_fires`
  (mutation-checked: `<` fails it).

## SS-15: Jandice's Banish can hit the main tank [cosmetic]
- Instance: Scholomance. Category: (4). Pattern: new (target-selector granularity).
- C++: boss_jandice_barov.cpp:75 — `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1)`
  skips the top-threat target; Rust scholomance.rs 657 uses `random_attacker()` (includes
  the tank). Same family as the two selector approximations the module doc already declares
  for Maleki (Ice Tomb second-on-threat) and Willey (Shoot not-in-melee); Anastari's Possess
  also uses RANDOM,1 upstream vs random_player_attacker in Rust.
- Fix: a `random_attacker_skip_top()` selector verb would close all four at once. General-engine.
- Resolution: the selector verb the finding asked for exists — `ScriptCtx::random_attacker_skip_top` in `crates/world-core/src/world.rs`, which picks a random living threat-list entry excluding the current melee victim and is tagged to `Unit::SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1)` — and Jandice's Banish arm in `crates/content/src/eastern_kingdoms/scholomance.rs` calls it before `ctx.cast(target, SPELL_BANISH)` with the `urand(17_000, 21_000)` re-arm, matching boss_jandice_barov.cpp:72-80 (`SPELL_BANISH = 8994`). Scope note carried from the ledger and re-measured 2026-08-03: `random_attacker_skip_top` has exactly ONE call site in `crates/content`, so the three sibling approximations the finding named (Maleki's Ice Tomb, Willey's Shoot, Anastari's Possess) are NOT covered by this resolution.

# Flagged (needs judgment)
- SS-14 (above): CLOSED 2026-08-01 — decided by the bug-for-bug rule and fixed; the test that
  pinned the divergent behaviour was inverted. See SS-14's Resolution.
- 5-man instance state persistence: upstream saves Scholo/Strat encounter slots to DB
  (SetData DONE → SaveToDB; Load remaps ziggurat DONE→SPECIAL). The Rust `persisted_state()`
  default (None = "5-mans never saved") means a server restart while a dungeon instance is
  bound loses boss/door state. This is the instancing framework's documented territory
  (INSTANCE_FRAMEWORK_SWEEP F1-F4) — surfacing, not re-auditing. Note the Strat Load quirk
  (DONE ziggurats reload as SPECIAL so the ports re-open) must ride along if persistence
  arrives.

# Verified-faithful (checked, holds)
- P4 postboxes REFUTED as a risk: the six Strat postboxes (176346/49/50/51/52/53, BUTTON
  type w/ locks 1079-84 = per-box keys 13302-07) are opened via key → Opening →
  `open_lock` (world.rs:77717), which routes DOOR/BUTTON/GOOBER to the full
  `gameobject_use` pipeline (77725-77735) — GoUseScript (StratholmePostbox), template
  dbscripts (parcel-chest respawns, cmd 9), and guid dbscripts all fire on the lockpick/key
  path. Postmaster count logic (2 ready, 3rd summons Malown 11143 = spell 24627's summon
  target per Spell.dbc) and 3-postmen-per-box match stratholmeScripts.cpp:97-125.
- P3/P1 Kirtonos brazier REFUTED as a risk: Brazier of the Herald 175564 (BUTTON, lock
  1179 = Blood of Innocents 13523) rides the same open_lock→gameobject_use path; its
  guid-keyed dbscript (go_use id 2890009: cmd 12 CLOSE_DOOR gate-guid 2890010 [175570] for
  600 s, then cmd 10 TEMP_SUMMON 10506 at the porch after 5 s) uses only implemented
  commands and never despawns its source. The instance TYPE_KIRTONOS first-pull guard
  (don't toggle the dbscript-shut gate) matches instance_scholomance.cpp:164-169 and is
  test-pinned.
- Scholomance gate maps all verified against scholomance.h: boss entry→TYPE (10506/11622/
  10508/10505/11261/10901/10507/10504/10502/1853), TYPE→gate (175570/177370/177375/177377/
  177376/177372/177373/177371/177374), portal event→gate (5618→177376, 5619→177377,
  5620→177375, 5621→177371, 5622→177373, 5623→177372), Gandling spawn loc, entrance-room
  17 spawn points + box volume (edge-only test faithfully mirrored), 4-group composition +
  shuffle, necrofiend waypoint path.
- Gandling AI + Shadow Portal: timers, 3% portal floor, -100% threat wipe, and the
  SpellEffects.cpp:670-679 six-spell list (17863/17939/17943/17944/17946/17948) match; all
  six have spell_target_position rows on map 289; room events 5618-23 carry only cmd-10
  guardian summons (11598) — engine-supported. Portal seal/unseal + wipe-reopen test-pinned.
- Dawn Gambit core: event 5140 binding, 12 s fuse in update(), faction 233 swap, stand,
  2.0 wander, self-cast 18115, Vectus yell -1289001 — matches HandleDawnGambitEvent.
- Rattlegore reseed: one-shot guard, in-volume-only despawn, on_player_enter re-check, and
  the Viewing Room door reload-open (GO_STATE_ACTIVE analog) — match; Viewing Room Key
  (13873/lock 1199) and Skeleton Key front door (174626/lock 1159 = 13704 or lockpick 280)
  are generic lock machinery.
- Stratholme boss AIs: Maleki, Willey (incl. rifleman JustSummoned→AttackStart), Dathrohan/
  Balnazzar (40% transform arc, full-heal spell 17288, morph both ways, unarmed swap, Mind
  Blast in both phases per the C++'s duplicated timer), Anastari possess lifecycle (50%
  release with <=, 1 s poll, threat<=1 break, invis cloak polling) — parity within the
  declared selector approximations.
- Ghostly Citizen / Restless Soul: Egan's Blaster (17368) tag flow, 2 s / 1 s timers,
  morph to Freed Soul 11136, urand(0,6) silence odds, group kill credit, emote responses
  incl. the INTERACTION_DISTANCE slap split — match stratholmeScripts.cpp.
- Baron run core: 45/10/5-min yells + the 10 s Ysida offset (5*60_000-10_000 matches
  (5*MINUTE-10)*IN_MILLISECONDS), two-stage fail (cage first, 8 s gap, then soul drain
  27640 + Ysida yell), success path (aura strip no-op, kill credit 16031, 27773 rep reward,
  cage open, epilogue) — matches Update/SetData; test-pinned.
- Slaughter waves: 13-abom count (DB: 4+9 spawns), Ramstein spawn loc, 10 s door re-close,
  30x400 ms mindless flood, 60 s black-guard delay, 5 guards, last-guard→Baron-door — match.
- Chest data6 events on map 329 (Premium Siabi Tobacco 176248→event 5225 summons Fras
  Siabi 11058; Blacksmithing Plans 176325/27→5300/5301 summon the two smiths) ride
  `use_chest` on BOTH the click and Opening/lockpick paths (dfba0d3a fix) — commands all
  cmd 10. Scarlet Archive goober 176245 (quest 5251, event 5258 cmd-9 fire respawn) rides
  `use_goober` which fires data2 events + GO kill credit — Archivist Galford burn works.
- gameobject_addon.state IS applied by the engine (entities.rs:4455,4506) — the one
  relevant row (guid 2890020, Scholo door 175619, state 0 = open) resolves correctly.
- dbscripts command sweep for both maps: only commands 0,9,10,11,12,15 appear (postboxes,
  braziers, torch 177385→secret door 175610, Jandice death script, Sarkhoff remains events
  5438/5439, room events) — all inside the implemented set; no engine-gap rows.
- Graveyards: no world_safe_locs inside 289/329 (correct — ghosts route to the
  instance_template ghost entrance, which the engine reads, entities.rs:1044); entrance
  areatriggers (2214/2216/2217/2567) carry no item/quest gates.
- Ras Frostwhisper Human Illusion: engine-generic, not script territory — item 13752
  (Keepsake of Remembrance) casts 17179 whose spell_script_target row (type 1 → creature
  10508) exists; the head 13626 drops unconditionally in this DB, so no loot-condition
  coupling. Recommend a live-verify pass only.
- Alchemy Lab 177387/Scarlet Cannon/supply crates: spell-focus/plain chest types, engine-generic.
- Scarlet Key gates (Bastion Door 175967, Hoard Door 175968, Hall of the High Command
  176194 — lock 299 = item 7146 or lockpick 175): generic lock path; upstream applies no
  special handling; template flag differences (only 175967 has LOCKED) are shared data.
- Aurius enlist gating (no re-enlist after Baron DONE or double turn-in) matches
  QuestRewarded_npc_aurius; the instance-condition hook (CheckConditionCriteriaMeet) has NO
  consumer rows in the conditions table (types 37/38 scan) — nothing to port there.

# Acknowledged divergences / not-in-oracle
- "Marduk/Vectus dark-blue-thing event": absent from BOTH the CMaNGOS oracle (their EventAI
  is combat spells only: Blast Wave/Flamestrike, Defiling Aura/SBV/Cleave/Shadow Shield)
  and vmangos (no 'dark blue' text anywhere). Nothing to port; the pair's combat behavior
  and their Dawn Gambit faction-flip are covered.
- Aurius three-page gossip (npc_text 3755-57): consciously traded away in Rust (a script
  gossip page would hide the quest turn-in); documented in-code. Cosmetic, accepted.
- Gandling gate driven from his AI instead of the instance enter-combat hook: same
  observable toggles, avoids a double-fire — idiomatic, fine.

# Deferred (tracked) / data-blocks
- Jarien & Sothos (16101/16102, winner-box 27645, OnCreatureDeath/Respawn arms): NO summon
  path exists in the vanilla DB (no spawns, no dbscripts referencing them) and no C++
  outside stratholme.cpp — unreachable; the missing handling is a no-op. Data-block.
- P5 item-startquest sweep (maps 289/329 loot): exactly ONE hit — item 13920 Healthy
  Dragon Scale → quest 5582 (drops from plagued dragonflight on 329). Listed for the
  startquest design effort; no other in-dungeon quest starts from looted items here (the
  Kirtonos/Ras/Archive chains all start at NPCs or use key items).

# Ledger & tag discrepancies
- Both instance modules describe their missing sub-events as "follow-ups" in doc comments
  only; nothing in UPSTREAM_SYNC/M4I tracks them. SS-1..SS-10 are therefore UNTRACKED gaps,
  not deferred ones.
- stratholme.rs:820 tags the Rust `SPELL_BARON_ULTIMATUM` constant as ported while the
  aura is never cast (only removed) — the comment at GauntletGate admits it; keep the two
  in sync when SS-6 lands. (Resolved: SS-6 landed — the run-start RewardMapPlayers now
  casts 27861 and the DONE arm strips it.)
- scholomance.rs comment "Kirtonos's balcony gate is shut by DB-scripts at load" is
  imprecise: the dbscript (go_use 2890009 cmd 12) shuts it at BRAZIER USE, not load. The
  guard logic is right anyway.

# Coverage
- C++ surface: scholomance/ (4 cpp + h) fully read; stratholme/ (5 cpp + h) fully read;
  SpellEffects.cpp case 17950. Rust: both instance modules fully read; lib.rs bindings;
  engine paths open_lock/gameobject_use/use_chest/use_goober/map-script wiring read.
- DB: instance_template, gameobject(+template/addon), dbscripts_* (all 10 tables probed),
  areatrigger_teleport, world_safe_locs, item startquest join, spell_target_position,
  conditions, creature spawn counts, creature_ai_scripts presence. DBC: Spell.dbc
  (17179/17651-53/18115/24627/27640/27861/17045), Lock.dbc (all relevant lock ids).
- Not covered: live-client behavior of locked-button Opening casts (brazier/postboxes) —
  recommend one live pass; Scarlet Bastion defense positions untested beyond constants.
- Tests run: none (read-only audit); existing in-file unit tests inspected for pinned behavior.
