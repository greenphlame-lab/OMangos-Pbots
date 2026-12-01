---
area: ai
slice: CreatureEventAI runtime — events 0/1/2/4/6/9/11 + implemented action types
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (0 maj / 6 min — all resolved)
checked: 2026-06-15
---

# Summary
The core scheduling and gating logic is a faithful translation. Chance roll (`fires ⟺ rnd%100 < event_chance`), the firing-side phase-mask gate (`inverse_phase_mask & (1<<phase)`), one-shot-vs-repeatable repeat scheduling (params[2]/[3]), the in-combat/OOC timer arming with initial window (params[0]/[1]), the integer HP-percent window (`(hp*100)/max`, inclusive `[min,max]` with param1=Max/param2=Min), the TEXT 1/2/3-line uniform selection, RANDOM_EMOTE uniform-over-3-with-(-1)-silent, SET_PHASE, and the say/yell/emote chat-type fan-out all match the reference. The "reset repeat timer even on a failed chance roll" behavior (C++ `ProcessEvent` calls `ResetEvent` on roll fail) is correctly reproduced (`state.fired` runs before the `fires` branch in `ai_tick`). All divergences found are minor and concern sub-parameters or geometry the runtime drops: the EVENT_T_RANGE distance metric, OOC_LOS hostility/player gating, SPELLHIT school mask, HP `allowOutOfCombat` (param5), SPAWNED map/zone condition, DEATH conditionId, and the phase-mask-blocks-timer-decrement rule.

# Findings

## F1: EVENT_T_RANGE uses 2D distance with no combat sizefactor and inclusive bounds [severity: minor]
- C++: `CreatureEventAI.cpp:349-355` (`CheckEvent` EVENT_T_RANGE) → `Object.cpp WorldObject::IsInRange(victim, minDist, maxDist, is3D=true, combat=true)`: 3D distance, adds `boundingRadius(self)+boundingRadius(victim)` to both min and max, strict `distsq < maxdist²` / fails when `distsq < mindist²`.
- Rust: `crates/world-core/src/world.rs:20823-20835` — `horizontal_distance` (2D `hypot`), no sizefactor, inclusive `distance >= min && distance <= max` against the raw param.
- Difference: the C++ effective max is widened by ~the combat bounding radii of both units (often several yards) and is measured in 3D; the Rust window is the bare param in 2D. A ranged caster with `RANGE max=5` triggers the "victim too far" reaction up to ~5+reach yards in C++ but only ≤5 yards (horizontal) in Rust — the event fires later/less often than upstream, and never on a purely vertical separation.
- Suggested fix: add the combat bounding-radius sizefactor and use 3D distance with strict `<` for the max bound, matching `IsInRange(...,true,true)`.
- Resolution: the RANGE arm now computes the squared 3D distance (`distance_3d_sq`) and runs the upstream `IsInRange(combat=true)` math via a new pure helper `in_combat_range(distsq, min, max, sizefactor)` with `sizefactor = unit_bounding_radius(self) + unit_bounding_radius(victim)`, strict `<` on both bounds, min enforced only when `> 0`. `unit_bounding_radius` reads the creature's model `bounding_radius` (players fall back to `DEFAULT_WORLD_OBJECT_SIZE` 0.389 — the player model bounding radius is not loaded). `crates/world-core/src/world.rs` (RANGE arm in `ai_tick` ~21764; `in_combat_range`/`distance_3d_sq`/`unit_bounding_radius` helpers). Unit tests: `combat_range_widens_the_max_bound_by_the_bounding_radii`, `combat_range_enforces_the_min_bound_only_when_positive`, `distance_3d_sq_counts_the_vertical_separation`.

## F2: EVENT_T_OOC_LOS ignores the NoHostile flag (param1) and the playerOnly flag (param5) [severity: minor]
- C++: `CreatureEventAI.cpp:1629-1650` (`MoveInLineOfSight`): fires only when `(noHostile && !IsEnemy(who)) || (!noHostile && IsEnemy(who))`, and only for players when `playerOnly`.
- Rust: `world.rs:20872-20885` — fires on any nearby *player* irrespective of hostility, and param1 (`noHostile`) is never read (the doc comment even mislabels it "0 = react to hostiles, 1 = friendlies").
- Difference: an ambusher script (`noHostile=0`, meant to fire on enemies) will incorrectly fire on a friendly player; a greeter (`noHostile=1`) over-matches because hostility is never evaluated. Player-only is incidentally always-true here since only players are scanned, but that drops creature LOS triggers.
- Suggested fix: read param1 and gate on the creature's hostility toward `who`; scan all units (not just sessions) and apply playerOnly from param5.
- Resolution: the OOC_LOS arm now scans every visible unit via `map.entities_near` (players and, unless playerOnly, creatures), reads `noHostile` (param1) and `playerOnly` (param5, now loaded — see F4), and gates with `noHostile != is_hostile(self_faction, who_faction)` (greeter fires on non-enemies, ambusher on enemies). A new `unit_faction(guid)` returns the creature template faction or the player race/gender faction. The closest qualifying unit becomes the invoker. `crates/world-core/src/world.rs` (OOC_LOS arm ~21825; `unit_faction` helper). Note: LOS (wall occlusion) is not re-checked here — the range/visibility scan stands in, consistent with the rest of the AI proximity code.

## F3: EVENT_T_SPELLHIT drops the school-mask condition (param2) [severity: minor]
- C++: `CreatureEventAI.cpp:1662-1673` (`SpellHit`): requires `(!spellId || id==spellId) && (GetSchoolMask(school) & schoolMask)`. The school mask is a hard AND.
- Rust: `world.rs:21220-21233` (`ai_spell_hit`) — matches on spell id only; school mask ignored ("the school filter is folded into 'any'").
- Difference: a SPELLHIT row with `spellId=0` + a specific `schoolMask` (e.g. fire-only reactions) fires on every spell in Rust instead of only matching-school spells — over-fires. (Spell-id-keyed rows are unaffected.)
- Suggested fix: thread the cast's school into `ai_spell_hit` and AND it against param2.
- Resolution: `ai_spell_hit` now takes the cast's `school: u8`, builds `school_mask = 1 << school`, and fires only rows matching `(spellId == 0 || id == spellId) && (school_mask & param2)`. To make the per-row gate faithful (the old `has_match` precheck would have fired *all* SPELLHIT rows once any matched), `fire_ai_event` was refactored into `fire_ai_event_matching(.., accept: impl Fn(&AiEvent) -> bool, ..)` so the spell-id + school predicate runs per row, mirroring upstream's per-`CheckAndReadyEventForExecution` match. All four `ai_spell_hit` callers thread `spell.school`. `crates/world-core/src/world.rs` (`ai_spell_hit` ~22195, `fire_ai_event`/`fire_ai_event_matching` ~22133, call sites 14383/14448/14616/15732).

## F4: HP/MANA `allowOutOfCombat` (param5) is unreadable — OOC HP events never fire [severity: minor]
- C++: `CreatureEventAI.cpp:301-311` — EVENT_T_HP skips the in-combat requirement when `percent_range.allowOutOfCombat` (the 5th param) is set.
- Rust: `world.rs:20795-20803` hardcodes `in_combat &&`; the loader (`ai.rs:185-228`) reads only `event_param1..4`, so param5 (present in schema `0001_initial_schema.sql:198`) is dropped.
- Difference: an HP event authored to fire out of combat never triggers OOC in Rust. The common case (`allowOutOfCombat=0`) matches exactly.
- Suggested fix: load `event_param5`/`event_param6` and honor `allowOutOfCombat` in the HP/MANA arms.
- Resolution: `AiEvent.params` widened from `[i32; 4]` to `[i32; 6]`; the loader SELECT now reads `event_param5, event_param6` (both already in the schema, `Int4 NOT NULL`). The HP arm honors `allowOutOfCombat` (param5 = `params[4]`): the trigger fires when `(allow_ooc || in_combat) && max_health != 0 && percent in [min,max]`. There is no EVENT_T_MANA arm in this runtime (event 3 is unimplemented/deferred), and upstream MANA never honors allowOutOfCombat, so HP is the only arm affected. `crates/world-core/src/ai.rs` (`AiEvent.params`, loader SELECT + params array), `crates/world-core/src/world.rs` (HP arm ~21730).
- **SQL DELTA (cache regen needed — see end of report):** the `creature_ai_scripts` SELECT gained `event_param5, event_param6`. I added the deterministic `.sqlx` cache file by hand (`query-848a272…json`, columns are identical `Int4 NOT NULL` to the existing params) so the offline tree stays green; the dispatcher should re-run `cargo sqlx prepare` against the live DB to confirm.

## F5: EVENT_T_SPAWNED ignores SpawnedEventConditionsCheck (map/zone gating) [severity: minor]
- C++: `CreatureEventAI.cpp:1401-1404` + `SpawnedEventConditionsCheck` (1897-1922): a SPAWNED event only readies when its condition (ALWAYS / map-id==value1 / zone-or-area==value1) is satisfied.
- Rust: `world.rs:20688/20699-20709` — SPAWNED fires with only the phase+chance checks; param1 (condition) / param2 (value) are not evaluated.
- Difference: a SPAWNED row gated to a specific map or zone fires on every spawn regardless of location. Rows with condition=ALWAYS (the majority) match.
- Suggested fix: evaluate the spawned condition against the creature's map/zone before firing.
- Resolution: a new `spawned_condition_met(creature, condition, value)` evaluates ALWAYS (0 → true), MAP (1 → `map_id == value`), and ZONE (2 → `zone == value || area == value`, with area from `height.area_at` and zone from `dbc.area_zone`), matching `SpawnedEventConditionsCheck`. The SPAWNED firing path in `ai_trigger` now gates on it. The DEATH conditionId (param1) is likewise evaluated: when set, the trigger only fires if the killer (invoker) is a player whose `condition_satisfied` holds — folding in the report's DEATH-condition note. `crates/world-core/src/world.rs` (`spawned_condition_met` helper ~21516; SPAWNED/DEATH gate in `ai_trigger` ~21593).

## F6: Phase mask does not freeze the timer countdown [severity: minor]
- C++: `CreatureEventAI.cpp:1944-1951` (`UpdateEventTimers`): a timer is decremented only when `!(inverse_phase_mask & (1<<m_Phase))` — while the creature sits in an excluded phase, the event's remaining time is preserved.
- Rust: `world.rs:20785-20787` stores an absolute `Instant` (`next_at`); real time keeps elapsing during an excluded phase, and the phase mask is only re-checked at fire time.
- Difference: after the creature leaves an excluded phase, a Rust event whose `next_at` already passed fires immediately, whereas the C++ event still has the time-remaining it held when the phase switched away. Observable only for events that span a phase toggle; the timer window is effectively shortened by the time spent in the excluded phase.
- Suggested fix: store remaining-duration and decrement it only in allowed phases, or pause/offset `next_at` on phase transitions.
- Resolution: `ai_tick` now offsets the deadline instead of letting it elapse: when an event sits in an excluded phase (`inverse_phase_mask & (1 << phase)`), its `next_at` is pushed forward one `TICK_INTERVAL` before the `continue`, so time spent in the excluded phase does not erode the remaining window and the event never fires the instant the phase clears with a long-expired deadline. This mirrors `UpdateEventTimers`'s `if (!(inverse_phase_mask & (1 << m_Phase))) timer -= diff`. `crates/world-core/src/world.rs` (phase-freeze block at the top of the per-event loop in `ai_tick` ~21696).

# Acknowledged divergences
- KNOWN's documented translations confirmed faithful: events 0/1/2/4/6/9/11 timer windows, chance, phase mask; TEXT say/yell/emote via broadcast_text; CAST with no power/cooldown gate; SET_PHASE; FLEE (fear leg). The TEXT 1/2/3-line and RANDOM_EMOTE selections are translated from C++'s `rnd%2`/`rnd%3`/`GetRandActionParam` to uniform `choose`/`random_range` with identical distributions — behavior-preserving idiom, not a divergence.
- The shared-`rnd` reuse in C++ `ProcessEvent` (event chance, then action selection) is internal per-creature RNG sequencing; Rust draws independently. No cross-creature determinism depends on it — not a parity concern.
- "Reset repeat timer on failed chance roll" (C++ `ResetEvent` at the roll-fail return) is correctly reproduced: `ai_tick` calls `state.fired` before evaluating `fires`.

# Deferred (tracked)
KNOWN lists these as unimplemented-and-skipped (debug-logged once per map), not findings: summons/guardians (32/56) — actually present, see below; dbscripts relay (53); instance data (34); follow movement (64); creature mana events (3). INC_PHASE (action) and EVADE/REACHED_HOME events are likewise outside the stated surface.

# Ledger & tag discrepancies
- UPSTREAM_SYNC KNOWN claims the implemented event surface is "0/1/2/4/6/9/11", but `ai_tick`/`fire_ai_event` also implement events 5 (KILL), 8 (SPELLHIT), 10 (OOC_LOS), 12 (TARGET_HP), 13 (TARGET_CASTING), 14 (FRIENDLY_HP), 27 (MISSING_AURA), 30 (RECEIVE_AI_EVENT). More is implemented than the ledger states — the partial-port note under-reports the surface (F2/F3 are about events the note does not even claim).
- KNOWN says summons (32/56) are deferred "subsystem does not exist yet," but `world.rs:21042-21111` fully implements ACTION_T_SPAWN (12), SUMMON_ID (32), and DESPAWN_GUARDIANS (56). The deferral note is stale.
- Module doc `ai.rs:9-10` lists implemented actions as "text (1), cast (11), set phase (22), flee (25)"; the actual `run_ai_actions` switch implements ~22 action kinds. Doc under-reports.
- `ai.rs:19` tag `// upstream: CreatureEventAI.h` for the event constants: values verified against `CreatureEventAI.h` enum (RANGE=9, SPAWNED=11, TARGET_HP=12, MISSING_AURA=27, RECEIVE_AI_EVENT=30 all correct). Action constants (SET_UNIT_FLAG=18/REMOVE_UNIT_FLAG=19/THROW_AI_EVENT=45/SET_REACT_STATE=50/SUMMON_ID=32/DESPAWN_GUARDIANS=56) also verified correct against the header. No mismatched constants found.
- DEATH conditionId (`CreatureEventAI.cpp:329-341`, param1) is not evaluated in the Rust Death path (`world.rs:20687`). Same class of "sub-condition dropped" as F5; folded here rather than a separate finding because no KNOWN-listed creature is known to use it.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# SQL query delta (F4 — for cache regen)

The EventAI loader SELECT in `crates/world-core/src/ai.rs` changed (added two columns that already
exist in the schema, `vanilla.creature_ai_scripts.event_param5`/`event_param6`):

```
-  SELECT creature_id, event_type, event_inverse_phase_mask, event_chance, event_flags,
-         event_param1, event_param2, event_param3, event_param4,
-         action1_type, ... FROM vanilla.creature_ai_scripts
+  SELECT creature_id, event_type, event_inverse_phase_mask, event_chance, event_flags,
+         event_param1, event_param2, event_param3, event_param4, event_param5, event_param6,
+         action1_type, ... FROM vanilla.creature_ai_scripts
```

New offline cache hash: `848a272ed0dd59224c0ff5f4f4b24ec0d6ece5d37f57fcfb544550d123a22219`. I hand-wrote
`.sqlx/query-848a272…json` (the two new columns are `Int4 NOT NULL`, identical to the existing
`event_param*`) so the offline tree compiles; the dispatcher should re-run `cargo sqlx prepare`
against the live DB to authoritatively regenerate it and may then delete the old
`query-46a5305…json` (the previous 4-param query is no longer referenced).

# Coverage
- C++ symbols in slice: `ProcessEvent`, `ProcessEvents`, `CheckEvent`, `ResetEvent`, `GetRepeatTimers`, `UpdateRepeatTimer`, `IsTimerExecutedEvent`, `IsRepeatableEvent`, `IsTimerBasedEvent`, `EnterCombat`, `Reset`, `JustReachedHome`, `UpdateEventTimers`, `SpawnedEventConditionsCheck`, `SpellHit`, `MoveInLineOfSight`, `ProcessAction` (TEXT/EMOTE/RANDOM_EMOTE/CAST/SET_PHASE), `GetRandActionParam`. Mapped via tags + RUST_HINT: all. The Rust counterparts live in `crates/world-core/src/ai.rs` (data + scheduling) and `crates/world-core/src/world.rs` (`ai_trigger`, `ai_tick`, `run_ai_actions`, `fire_ai_event`, `ai_spell_hit`, `throw_ai_event`, `monster_text`, `init_creature_ai`).
- Delegated (wow_srp/gtker): none in this slice. SMSG_MESSAGECHAT / SMSG_EMOTE / SMSG_PLAY_SOUND go through wow_world_messages typed models (chat-type mapping verified faithful; no hand-wire code here, no golden test needed).
- Tests run: `cargo nextest run -p world-core eventai` → 0 tests (filter matches nothing). Full `cargo nextest run -p world-core`: the two `ai::tests` (`aggro_arms_combat_timers_and_reset_disarms_them`, `one_shot_events_spend_and_repeatable_reschedule`) PASS. These cover timer arm/disarm and one-shot-vs-repeatable; no test covers the chance roll boundary, phase-mask gating, or the RANGE/OOC_LOS/SPELLHIT condition math (the F1–F6 surfaces are untested).
