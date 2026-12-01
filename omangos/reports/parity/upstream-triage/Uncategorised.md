# The 14 commits the subsystem split missed

The fleet was dispatched per `src/game/<Subsystem>` path plus `sql/`. That covered 94 commits and
`UPSTREAM_TRIAGE.md` had 31 more, for 122 of the 136 in `4d42ae0b..ead2f062b` — leaving **14 that
nobody read**, all of them living in paths the split did not enumerate: `src/shared`, `dep/`,
`contrib/`, `src/mangosd`, and the `Loot/`, `Server/`, `Network/` corners of `src/game`.

Read here, 2026-08-05, to bring coverage to **136 of 136**. Method as before: classify on the diff,
not the subject.

## PORT — the port has this gap

| SHA | Subject | Rust counterpart | Risk |
|---|---|---|---|
| `a5af42744` | Loot: add distance check for corpse | `loot_state::loot_corpse` — but see below | medium |

**This row's original diagnosis was wrong and is corrected here.** It claimed "zero loot functions
consult `INTERACTION_DISTANCE`" and "a player can open a corpse's loot window from any distance".
Both are false: `loot_out_of_range` is `loot_state.rs:666`, complete with the handler's inline
`4.f / 3.f`, `loot_corpse` calls it at `:714` and answers `LOOT_ERROR_TOO_FAR`, and it has had tests
at `:2010`-`:2022` all along.

The real gap is larger and different. The target here is `lguid.IsCorpse()` — the CORPSE high-guid,
a *player's* bones, so the live reach is battleground insignia looting rather than creature
skinning. And `loot_corpse` opens with `let Some(Entity::Creature(creature)) = ... else { return }`
(`:684`), while bones live in `sim.corpse.bones`, outside `sim.map`. So `CMSG_LOOT` on a CORPSE guid
is dropped **silently — no window, no error packet at all**. Porting the 5-yard gate by itself would
have gated a path that never runs.

The follow-up is therefore the corpse branch of `sLootMgr::GetLoot` first — `corpse_state::corpse_or_bones()`
already provides the lookup — and only then the range check on top of it.

## DEFERRED-LAND — needs a subsystem the port has not built

- ~~**`ead2f062b`** (the oracle's own HEAD)~~ — **PORTED 2026-08-06.** `world/move_audience.rs`'s
  `who_see_me_move` is the one statement of `Unit::SendMessageToAllWhoSeeMeMove`, and all twelve
  broadcast `SMSG_MONSTER_MOVE` emitters plus `relay_mover_movement` route through it. Two
  corrections to the description above: the function is `stop_creature_movement`, not `stop_motion`;
  and the emitter count is **thirteen**, of which twelve are broadcasts and one
  (`resend_bot_move_leg`) is a directed per-observer resync that upstream has no
  `SendMessageToAllWhoSeeMeMove` for, so it is deliberately not routed. Only three of the twelve were
  actually wrong (`stop_creature_movement`, the wander leg, `pull_wander_followers` — all using
  `players_near`); the rest already had a correct-by-accident `players_near_pos`, which is why
  patching site-by-site would have looked done long before it was.
- **`14717bbce`** — reorders the auth-queue reply and adds tutorial data on session reuse. The port's
  session lifecycle is its own (`bin/vanilla-world`'s `serve_session`), with no `m_inQueue` login
  queue to reorder. Revisit if a login queue is ever built.

## OUT-OF-SCOPE — structurally inapplicable to this port

Five are C++ memory- or UB-class fixes that cannot exist in a `#![forbid(unsafe)]` first-party
workspace (ADR 0013). This is a real and recurring saving, not a dodge:

- `48c0bb892` erasing items while iterating (iterator invalidation — the borrow checker's whole job)
- `8050f1e1b` missing `va_end` (no varargs)
- `8aacc0170` `MassMailerQueryHandle` memory leak (no manual lifetime)
- `ae494998a` SRP6 potential out-of-bounds access (the port's realmd SRP6 is Rust; slice indexing is
  checked, and the auth path is separately tested)
- `b65a02eda` crash from an unported `MoveSplineInitArgs::Validate` log — already noted as N/A by the
  Globals slice

Four are build/infrastructure with no behaviour:

- `60b5534d0` Boost bind deprecation warning · `7878d2e19` `Database::AsyncQuery` simplification ·
  `c43bb24b8` a `dep/` compile warning · `053b065e1` honours a `Network.TcpNodelay` config key
  (the port sets its own socket options; adding the knob is a config-parity question, not a defect)

One is nav tooling the port replaced wholesale:

- `15740ea1a` fixes MMAP pathfinding for Dire Maul in `contrib/`. The port's nav stack is all-Rust
  (ADR 0013) and does not use `contrib/mmap`. **Worth a look anyway**: the underlying complaint is
  that Dire Maul is unpathable around GO 11496, which is a map-data question this port could have
  independently. Not checked here.

## DATA

- `5c177a392` — corrects the spawn node for Seradane Nightmare Dragon. Not measured against the live
  database; belongs with the `sql.md` slice's classic-db-bump question.

## What this does NOT cover

The range ends at `ead2f062b`, the oracle checkout's HEAD as of 2026-08-05. Commits pushed upstream
after that are unread by anyone, and the oracle must be `git fetch`ed (never checked out) to see
them.

## Follow-ups the fleet named while porting, 2026-08-05

Each was found by an agent doing other work, verified, and deliberately left rather than
half-landed. Listed here so they are not lost with the agents' contexts.

- ~~**`SpawnGroup::m_chosenEntries`**~~ — **LANDED 2026-08-06.** `GroupSpawnCandidates::chosen_entries`
  (per group id, never cleared) + `spawn_groups::dungeon_entry_freeze` + the two-pass dungeon pick,
  and `chanced_rolls_reset_on_wipe` for `RemoveObject`'s `!IsDungeon()` gate. The note above was
  wrong about WHAT freezes: upstream re-assigns `m_chosenEntries[dbGuid]` unconditionally each pass,
  so the *spawn points* are frozen for the instance's life, not the entry each one stands as — a
  random-entry point still re-rolls its template. Reach re-measured: the 122 random-entry members on
  maps 47/109/309/429/509/531 is exact, but the point-freeze only changes an outcome in the 2 dungeon
  groups whose `maxcount` is below their member count (both Naxxramas Crypt Reaver, 1 of 2).
- ~~**A shared `SMSG_MONSTER_MOVE` audience helper**~~ — **DONE 2026-08-06**, see the corrected
  `ead2f062b` entry above. Thirteen emitters, not ten — and only three were actually broken.
- ~~**`Camera::SetView`**~~ — **DONE 2026-08-06.** The premise was half wrong: the camera subsystem
  was already built and wired (`crate::camera::Cameras`, `MapState::set_view` / `reset_view` /
  `detach_viewpoint`, the `PLAYER_FARSIGHT` write, and `refresh`'s viewpoint-keyed visibility
  origin) for far-sight, bind-sight, Sentry Totem and `.setview`. Possession was simply not one of
  its callers. `take_charm_of`'s possess branch now calls `set_view` and `uncharm` calls
  `reset_view`, in upstream's order relative to the client-control handoff.
- ~~**The engage-time assistance call**~~ — **LANDED** (`crates/world-core/src/world/assistance_state.rs`).
  `MarkCallAssistanceOnPull` + `CallAssistanceOnPull` + `CreatureAI::HandleAssistanceCall` +
  `CreatureAI::OnCallForHelp`, hung off `begin_attack` and delivered by `tick_assistance_calls`
  after `CreatureCheckForHelpAggroDelay`. Creature linking and spawn groups turned out to be
  already ported (`linking.rs`, `spawn_groups.rs`); the "delayed event queue" was NOT built as a
  generic `EventProcessor` — the port's idiom is a purpose-built deadline list drained in
  `MapState::tick` (`delayed_aggro`, `pending_script_steps`), and this follows it. The
  `m_AlreadyCallAssistance` latch is still not ported, and the module header records *why* the
  earlier "provable no-op" reading was right about `Creature::CallAssistance` but wrong about
  `MarkCallAssistanceOnPull`: the latch is genuinely load-bearing upstream, because
  `TriggerAggroLinkingEvent` fires twice per pull there and returns the PREVIOUS value, so the
  first fire is suppressed and the second is the real call.
- ~~**`remove_aura` must dispatch `AuraScript::on_remove`**~~ — **LANDED 2026-08-06.**
  `AuraRemoveMode::Default` added (and `Expire` narrowed to a real duration expiry, which it was
  silently conflated with), and the new `aura_state::dispatch_aura_script_removal` is now called from
  every `AURA_REMOVE_BY_DEFAULT` path: `remove_aura`, `remove_item_aura`, `remove_aura_stack`,
  `remove_caster_aura` (evade / `RemoveAurasByCasterSpell`) and `interrupt_auras_except`. Still
  unwired: `AuraRemoveMode::Dispel` has no producer, and the PLAYER death path
  (`world.rs`, `RemoveAllAurasOnDeath`) still sheds auras without dispatching, where the creature
  death path does.
- **~20 `SMSG_SPELLLOGEXECUTE` call sites in world-core** still hand-assemble their bodies rather
  than going through `wire::spell_log`. Note POWER_BURN must NOT emit a POWER_DRAIN entry.
- **Spell 1515 (Tame Beast) CheckCast level gate.**
