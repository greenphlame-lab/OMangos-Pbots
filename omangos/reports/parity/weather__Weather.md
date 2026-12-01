---
area: weather
slice: Weather.cpp / WeatherMgr
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

# weather__Weather | baseline 2137d99 | PARITY

---
area: weather
slice: whole subsystem — Weather generation + SMSG_WEATHER wire
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-08-02
status: PARITY
---

## Summary

The generation state machine (`Weather::ReGenerate`), the season chance table, the
`GetSound` grade thresholds, the `NormalizeGrade` clamp, the SMSG_WEATHER wire layout
(opcode 0x2F4; `u32 type`, `f32 grade`, `u32 sound`, `u8 change`), the 10-minute change
timer, and the zone-scoped broadcast all match the oracle byte-for-byte and roll-for-roll,
including RNG range semantics (`urand`/`rand_norm_f` inclusivity) and the C++ fall-through
ordering bugs that the Rust deliberately preserves.

The one divergence this report found — that the Rust subsystem implemented **only** the
timer-driven `ReGenerate` path, with no `Map::SetWeather` / `Weather::SetWeather` equivalent,
so forced/permanent weather (`m_isPermanentWeather`) could not be set by the `.wchange` GM
command or by the scourge-invasion / AQ-Ossirian scripts — was **fixed in `fde161c4`** and
re-verified at `1f86a6a6` (2026-08-02). `WeatherZone::set` now mirrors `Weather::SetWeather`
statement for statement, including the permanent-flag-before-short-circuit ordering, and
`regenerate` early-returns while pinned. See the resolutions on F1 and F2. The subsystem is
at parity.

# Findings

## F1: No `SetWeather` / permanent-weather path — `.wchange` GM command unportable [severity: major]

- C++: `Weather/Weather.cpp:284` (`Weather::SetWeather`) + `Maps/Map.cpp:1889`
  (`Map::SetWeather`) — force a zone to a specific `WeatherType`/grade and optionally pin it
  with `m_isPermanentWeather = true`. `ReGenerate` early-returns `false` while
  `m_isPermanentWeather` is set (`Weather.cpp:88`), freezing the rolled weather. The GM
  command `.wchange` (`Chat/Level3.cpp:4143`, `HandleChangeWeather`) drives this with
  `permanently=false`; the scourge-invasion and Ossirian scripts drive it with
  `permanently=true` (`SetWeather(zone, WEATHER_TYPE_STORM, 0.25f/1.0f, true)`).
- Rust: `crates/world-core/src/weather.rs` — `WeatherZone` has no setter that forces a
  type/grade and broadcasts, and no `permanent` field; `regenerate` is the only mutator.
  `crates/world-core/src/world.rs` has no `.wchange`/`set_weather` handler (grep:
  `set_weather`/`force_weather`/`wchange` → none). MISSING.
- Difference: a GM cannot set the weather in their zone, and no script/AI can pin a zone's
  weather. Concrete input: `.wchange 1 0.5` (rain, grade 0.5) is a no-op/unhandled in Rust;
  in C++ it immediately broadcasts SMSG_WEATHER to the zone. Permanent weather (Ossirian's
  storm, scourge necropolis storms) never appears.
- Suggested fix: add `WeatherZone::set(type, grade, permanent)` mirroring
  `Weather::SetWeather` (skip broadcast when type+grade unchanged; set a `permanent` flag
  that makes `regenerate` early-return), expose a map method that finds-or-creates the zone
  and broadcasts, and wire the `.wchange` command (gated on the zone having a
  `game_weather` row, matching `LANG_NO_WEATHER`). Do NOT apply.
- Resolution: FIXED in `fde161c4` (feat(weather): forced/permanent weather + .wchange GM command),
  later relocated by `9e8fdb99`/`e7b83d6a`. Re-verified at `1f86a6a6`: every element the finding
  called MISSING now exists. `WeatherZone::permanent` is `weather.rs:159`; `WeatherZone::set(type,
  grade, permanent)` is `weather.rs:176` and matches `Weather::SetWeather` (oracle
  `Weather/Weather.cpp:250-260`) statement for statement — `m_isPermanentWeather = isPermanent`
  assigned BEFORE the `m_type == type && m_grade == grade` early return, so the pin applies even on
  an unchanged set. `regenerate`'s permanent early-return is `weather.rs:200`, matching
  `ReGenerate`'s `if (m_isPermanentWeather) return false` (oracle `Weather.cpp:85-86`).
  `WeatherState::set` (`world/weather_state.rs:65`) lazily creates the zone and returns the packet
  body; `MapState::set_weather` (`world.rs:52213`) broadcasts it to `players_in_zone`. The
  `.wchange` command is wired at `commands.rs:1529` + `world.rs:49180-49201`, and the script-facing
  setter at `world.rs:5273`. The finding's own grep evidence
  (`set_weather`/`force_weather`/`wchange` → none) no longer holds. Pinned by
  `permanent_weather_does_not_roll` (`weather.rs:390`) and the unchanged-set test (`weather.rs:416`).

## F2: `SetWeather` broadcasts even when no chances row exists; the change-detect short-circuit differs [severity: minor]

- C++: `Weather/Weather.cpp:284-294` — `SetWeather` returns early only when
  `m_type == type && m_grade == grade`; otherwise it always calls
  `SendWeatherForPlayersInZone`, regardless of whether the zone has a `game_weather` row.
  The `.wchange` command warns `LANG_NO_WEATHER` but still calls `SetWeather`.
- Rust: N/A — the path does not exist (see F1).
- Difference: documents the exact broadcast/short-circuit semantics the F1 fix must
  reproduce; the no-row warning is cosmetic and must not block the broadcast.
- Suggested fix: when implementing F1, mirror the equality short-circuit and the
  "warn-but-still-send" behavior. Do NOT apply.
- Resolution: FIXED with F1 in `fde161c4`; re-verified at `1f86a6a6`. Both semantics this finding
  asked the F1 fix to reproduce are present. The equality short-circuit is `weather.rs:178`
  (`self.weather_type == weather_type && (self.grade - grade).abs() <= f32::EPSILON`), with the
  permanent flag assigned above it so an unchanged set still pins — the oracle's ordering at
  `Weather/Weather.cpp:252-255`. The no-chances-row case does not gate the broadcast:
  `WeatherState::set` (`world/weather_state.rs:65`) `or_insert_with(WeatherZone::fine)` regardless
  of whether a `game_weather` row exists, and the `.wchange` handler (`world.rs:49193-49201`) emits
  the LANG_NO_WEATHER-equivalent notice and then calls `set_weather` anyway, with the comment
  naming that upstream behaviour. Pinned by `weather.rs:416`, which asserts an unchanged
  type+grade reports no change while `zone.permanent` is still applied.

## Acknowledged divergences

- Manager singleton -> owned service: `WeatherMgr` (singleton) becomes a shared read-only
  `WeatherChancesStore` (`Arc`), `WeatherSystem` becomes map-owned
  `weathers: HashMap<zone, (WeatherZone, Instant)>`. Idiom translation, behavior preserved.
- `ShortIntervalTimer` -> per-zone `Instant` deadline; the 10-minute interval
  (`CONFIG_UINT32_INTERVAL_CHANGEWEATHER` default `10*MINUTE*IN_MILLISECONDS`,
  `World.cpp:515`) matches `WEATHER_CHANGE_INTERVAL = Duration::from_mins(10)`
  (`world.rs:8756`).
- Lazy zone creation on entry: `WeatherSystem::FindOrCreateWeather` (always starts FINE,
  grade 0) == `send_zone_weather`'s `or_insert_with(WeatherZone::fine, ...)`
  (`world.rs:29614-29621`). Empty-zone teardown (`Weather::Update` returning false when
  `SendToPlayersInZone` finds no player) == `tick_weather` removing the zone when
  `players_in_zone` is empty (`world.rs:29650-29655`).
- Zone-entry send == `Player::UpdateZone` -> `SendWeatherUpdateToPlayer`
  (`Player.cpp:6921`); broadcast scope `SendToPlayersInZone` (same map, same zone,
  `Map.cpp:1660`) == `players_in_zone` (same map task, `p.position.zone == zone`,
  `world.rs:29666`).
- Wire layout verified against the 1.12 oracle directly (not the typed crate): opcode
  `0x2F4` (`Opcodes.h:794`); body `u32(m_type)` (NOTE: the oracle sends `WeatherType`
  0..3, NOT the `WeatherState` enum — `state` is computed only for logging/Eluna in
  `SendWeatherForPlayersInZone`), `f32(m_grade)`, `u32(GetSound())` (the 1.12 sound word
  IS present), `u8(0)` smooth-change. Rust `packet_body` (`weather.rs:packet_body`) emits
  exactly these in LE order, 13 bytes, pinned by `the_packet_body_is_type_grade_sound_change`.
- `GetSound` thresholds (rain silent <0.27, light <0.40, medium <0.70, heavy else; snow/
  storm light <0.40 / medium <0.70 / heavy) and the sound ids (8533-8538, 8556-8558,
  0 = nosound) match exactly (`weather.rs::sound` vs `Weather.cpp` `GetSound`).
- `ReGenerate` math verified line-for-line, including: the 30/30/30/10 `urand(0,99)` bands;
  the `THIRD = 0.333_333_34` step; the deliberate fall-through where "get fair" sets
  type=FINE so the subsequent "get better" `m_type != FINE` guard skips (Rust uses separate
  `if` blocks, not `else if`, preserving this); the radical-change branches (light->0.9999,
  heavy 50% -> -0.6667, else clear); the cumulative `chance1/chance2/chance3` bands with
  `urand(1,100)`; the intensity bands (`u<90` -> `rand_norm_f()*0.3333`, else 50/50 split
  with `+0.3334` / `+0.6667`); `NormalizeGrade` (>=1 -> 0.9999, <0 -> 0.0001).
- RNG range fidelity confirmed against `Util.cpp`: `urand(min,max)` is inclusive
  (`uniform_int_distribution`) so `urand(0,99)`==`0..100`, `urand(1,100)`==`1..=100`;
  `rand_norm_f()` is `[0,1)` (`uniform_real_distribution(0,1)`, upper-exclusive) ==
  `rng.random::<f32>()`. All map correctly.
- Season index `((tm_yday - 78 + 365) / 91) % 4` (`Weather.cpp` ReGenerate) ==
  `current_season` (`weather.rs`); `localtime(GetGameTime())->tm_yday` ==
  `jiff::Zoned::now().date().day_of_year()` (`world.rs:8760`). Both server-local.
- `game_weather` load: 12 season columns, the `>100 -> reset to 25` validation is the only
  C++-side guard; the Rust loader clamps negatives to 0 via `nn` but does not reproduce the
  `>100 -> 25` reset. In practice `>100` chance only inflates a cumulative band that is then
  compared against `urand(1,100)`, so a too-high rain chance simply makes rain certain and
  starves snow/storm — same as C++ after its reset only if the bad value were small. This is
  a data-sanitization divergence with negligible observable effect on conformant DB rows;
  flagged here for completeness rather than as a finding.

## Deferred (tracked)

- Script storm weather (scourge invasion `PallidHorrorAI`/necropolis, `GoNecropolis`): the
  WorldState ledger row and `scourge_invasion.rs:401` + `UPSTREAM_SYNC.md:858,921` document
  "no weather subsystem yet / storm weather omitted" as an intentional per-AI cosmetic. Now
  that the subsystem exists, this is unblocked by the F1 fix but remains a tracked omission
  under the WorldState row, not the weather row.

## Ledger & tag discrepancies

- `UPSTREAM_SYNC.md:48` (Weather row) is marked "ported" and enumerates only the season
  chances + ReGenerate roll + zone-entry/change broadcast. It does not mention that
  `Weather::SetWeather` / `Map::SetWeather` / `m_isPermanentWeather` / the `.wchange` GM
  command are unported (F1). For a "ported" row the missing `SetWeather` surface is an
  untracked gap — either implement it (F1) or qualify the ledger note to say
  "timer-driven generation only; forced/permanent weather and `.wchange` not yet ported".
- Provenance tags spot-checked and correct: `SMSG_WEATHER = 0x02F4` tag vs `Opcodes.h:794`
  (0x2F4) — matches; `WeatherType` Fine/Rain/Snow/Storm = 0/1/2/3 vs `SharedDefines.h:1499`
  — matches; sound ids 8533-8538/8556-8558 vs `Weather.cpp` `WeatherSounds` — match; the
  10-min interval tag vs `World.cpp:515` — matches. No mistagged constants found.
- Note: the `WeatherState` enum (`Weather.h:37`, values 0/3/4/5/6/7/8/22/41/42) is
  intentionally NOT modeled in Rust because the 1.12 SMSG_WEATHER carries `WeatherType`,
  not `WeatherState` (the C++ computes `state` only for logging/Eluna). This is correct;
  no `WeatherState` is needed for wire parity.
