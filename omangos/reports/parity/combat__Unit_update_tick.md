---
area: combat
slice: Unit::Update / Player::Update per-tick driver (aura expiry+periodic ticks, swing timers, power regen, combat OOC reset, melee-attacking state)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARITY
checked: 2026-06-16
---

# Summary
The Rust port does not have a single `Unit::Update`; the per-entity update loop is collapsed into one map-task `MapTask::tick` (crates/world-core/src/world.rs:13262) driven by a fixed `tokio::time::interval` of `TICK_INTERVAL = 500ms` (world.rs:102, 10237, 10760). The two cadence-bearing subsystems that C++ advances by `diff` every tick — aura expiry/periodic ticks and melee swing timers — are modeled in the Rust port with **absolute `Instant` deadlines** rather than per-tick countdown subtraction, so their firing times are independent of the 500ms loop and are correct to within one tick (≤500ms) of the wall clock. Power regen fires every 4 ticks (2000ms == `REGEN_TIME_FULL`), creature regen every 10 ticks (5000ms == `REGEN_TIME_FULL_UNIT`), the combat OOC reset uses the correct 15s PvE / 5s PvP windows with never-shorten semantics, and the energy/rage/mana per-2s amounts match the C++ default-rate computations. No subsystem that should advance every update is missing. No behavioral divergence rising to a finding; two cadence-granularity observations are recorded as acknowledged divergences.

# Findings
None.

# Acknowledged divergences

## A1: 500ms tick granularity vs per-`diff` advance (intentional architecture)
- C++: `Unit::Update(diff)` / `Player::Update(diff)` are called with the real frame `diff` and subtract it from every countdown timer (attack timers Unit.cpp:508-512, `m_regenTimer += diff` Player.cpp:1529, reactives Unit.cpp:10656). The driver runs as fast as the world heartbeat.
- Rust: one fixed 500ms interval (world.rs:102) drives every subsystem; aura ticks (`process_auras` → `auras.due_ticks(now)` world.rs:17273), swing timers (`resolve_combat` comparing `now >= next_swing_at` world.rs:15161), reactives (`tick_reactives(now)` world.rs:18240) all use absolute `Instant` deadlines, so they fire at the right wall-clock time, quantized to the 500ms tick. KNOWN documents this ("spread across the map-task tick rather than one Unit::Update"). Observable behavior (a 1.5s DoT ticks every 1.5s; a 2.0s swing lands every 2.0s) is preserved within ±500ms — faithful for a server whose client interpolates.

## A2: player in-combat *flag* re-derived on the 2s regen beat, not every update
- C++: the `m_combatTimer` is decremented and the in-combat state cleared inside `CombatManager::Update`, called every `Unit::Update` (Unit.cpp:535).
- Rust: `refresh_combat_flag` (world.rs:17808) clears `UNIT_FLAG_IN_COMBAT` from inside `regenerate_players` (world.rs:14679), which only runs every `REGEN_EVERY_TICKS` = 2s. The red name-plate can therefore linger up to ~2s past the timer's true expiry. This is cosmetic only: the regen *gate* itself reads the live timer via `player_in_combat` (world.rs:17792-17799, which checks `player_combat_until > now`), so health/mana regen resumes at the correct instant; only the visual flag is coarse. Not a finding — the load-bearing behavior (when regen resumes) is exact.

## Idiom translations checked and fine
- Manager singletons (`CombatManager`, the per-`Unit` spell/aura update) → owned `MapTask` services + `Instant` timetables. Verified observable cadence, not structure.
- Attack-timer init to 0 at engage (`next_swing_at = now`, world.rs:17505) matches C++ "main hand swings on contact"; off-hand staggered by half its own interval (world.rs:17512) matches the `Unit` off-attack init. `ATTACK_DISPLAY_DELAY` (200ms) stagger between main/off in the same instant (world.rs:15166-15169) matches Unit.cpp:678-696.

# Verified cadence parity (subsystem by subsystem)
- **Aura expiry + periodic ticks** — C++ `_UpdateSpells` (Unit.cpp:4118-4142) advances every holder by `diff` each tick, then removes holders at duration 0. Rust `process_auras` (world.rs:17262) expires (`auras.expire(now)`) and fires due periodic ticks (`auras.due_ticks(now)`) on absolute deadlines, every 500ms tick. Damage/heal/energize/power-regen/mana-leech/trigger effect kinds all dispatched (world.rs:17273-17371). PARITY.
- **Melee swing advance + `UpdateMeleeAttackingState`** — C++ Player.cpp:1465-1467 calls `UpdateMeleeAttackingState` every tick while `UNIT_STAT_MELEE_ATTACKING`, gated on `isAttackReady`; auto-attack continues while in range/facing (Unit.cpp:648-727). Rust `resolve_combat` (world.rs:15048) runs every tick, fires when `now >= next_swing_at`, honors melee reach (world.rs:15114), arc/facing for players (world.rs:15144), suppresses on in-flight non-melee cast and pacify (world.rs:15137), and never clears the combat entry on the OOC timer — so auto-attack persists exactly as `UNIT_STAT_MELEE_ATTACKING` does. PARITY.
- **Power regen cadence (~2s mana/energy, 5s OOC mana)** — C++ `m_regenTimer >= REGEN_TIME_FULL` (2000ms, Unit.h:1005). Rust fires regen every `REGEN_EVERY_TICKS = 4 × 500ms = 2000ms` (world.rs:104, 13322). Energy +20/2s, rage decay −25 raw/2s, both scaled by `MOD_POWER_REGEN_PERCENT`. Five-second rule via `last_mana_use` `elapsed() < 5s` applying `MOD_MANA_REGEN_INTERRUPT` fraction (world.rs:14580-14595). PARITY. (Config rate multipliers `CONFIG_FLOAT_RATE_POWER_*` default to 1.0; out-of-scope.)
- **Combat OOC reset timer** — C++ 15s PvE / 5s PvP `m_combatTimer`. Rust `COMBAT_TIMER_PVE = 15s`, `COMBAT_TIMER_PVP = 5s` (world.rs:109-110), armed with `.max()` never-shorten semantics (world.rs:17567) matching `TriggerCombatTimer`. PARITY.
- **Creature OOC regen** — C++ `REGEN_TIME_FULL_UNIT = 5000`. Rust every `CREATURE_REGEN_EVERY_TICKS = 10 × 500ms = 5000ms`. PARITY.
- **Reactives (overpower/defense/hunter-parry windows)** — C++ `UpdateReactives` every tick. Rust `tick_reactives(now)` every tick (world.rs:13279). PARITY.

# Deferred (tracked)
None in scope — every item KNOWN lists is present and verified.

# Ledger & tag discrepancies
- No constant mismatches found. `REGEN_TIME_FULL` (2000) / `REGEN_TIME_FULL_UNIT` (5000) verified against Unit.h:1005-1006; `ATTACK_DISPLAY_DELAY` 200ms and `UNIT_FLAG_IN_COMBAT` 0x00080000 consistent.
- The Player::Update half also advances mirror/breath timers, item durations, death timers, mail delivery, drunk-sobering, played-time, zone-update — these have their own `tick_*` drivers (world.rs:13273-13292), out of this slice's named scope but confirmed present, so the "spread across the map-task tick" ledger claim is accurate and complete.

# Out of scope
- `m_cinematicMgr` location update, playerbot AI hook (do-NOT-port), ticket-squelch timer.
- `CONFIG_FLOAT_RATE_POWER_*` server-config rate multipliers — config surface, not driver behavior.

# Coverage
- C++ symbols in slice: Unit::Update, Player::Update, _UpdateSpells, _UpdateAutoRepeatSpell, UpdateMeleeAttackingState, RegenerateAll, Regenerate, RegenerateHealth, UpdateReactives, CombatManager::Update/TriggerCombatTimer — 10. Mapped to Rust drivers: 10. Missing: none.
- Delegated (wow_srp/gtker): none — hand-written engine logic, no wire layout in the slice.
- Tests run: `cargo test -p world-core` → 363 passed, 0 failed, 8 ignored.
