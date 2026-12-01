---
area: entities (Unit state setters / field-value semantics)
slice: SetHealth/ModifyHealth/SetMaxHealth, SetPower/ModifyPower/SetMaxPower, SetStandState/SetStandFlags, SetDeathState, HandleEmoteCommand/HandleEmote, SetLevel
cpp_root: ../mangos-classic
baseline: 2137d99 (== CPP_ROOT HEAD, verified)
checked: 2026-06-16
status: PARITY
---

# Summary
The Unit state-setter surface is a faithful port. Health/power clamping, the
per-power-type maxima (rage raw 1000, energy 100, focus 100, mana from base +
intellect), the stand-state interrupt rules, the death-state side-effects
(combat stop, aura shed keeping passives, channel/cast interrupt, motion halt),
the one-shot vs looping emote split, and SetLevel are all behavior-correct
against the C++. Every field index and per-type default I checked matches the
1.12 headers byte-for-byte (UNIT_FIELD_HEALTH=22, MAXHEALTH=28, POWER1=23,
MAXPOWER1=29, BYTES_1=138, NPC_EMOTESTATE=148, FLAGS=46, LEVEL=34;
POWER_RAGE_DEFAULT=1000, ENERGY=100, FOCUS=100; Powers MANA=0/RAGE=1/ENERGY=3).
No divergent findings. Two items are noted as architecture-faithful
translations rather than gaps, and the KNOWN creature-stand-state raw-lane note
is confirmed correct and lossless for creatures in this port.

# Findings
None.

# Acknowledged divergences (KNOWN items confirmed + idiom checks)

## Creature stand-state via raw UNIT_FIELD_BYTES_1 lane (KNOWN)
- C++: Unit.cpp:10500 `SetStandState` — `SetByteValue(UNIT_FIELD_BYTES_1,
  OFFSET_STAND_STATE=0, state)` mutates only byte 0, preserving byte 2
  (shapeshift form) and byte 3 (vis flags).
- Rust: world.rs:21616 `creature_stand_state` writes the live
  `Creature::stand_state` field and broadcasts `(UNIT_FIELD_BYTES_1,
  u32::from(state))` — i.e. state in byte 0, zeros in bytes 1-3.
- Verdict: faithful for creatures. The `Creature` struct (entities.rs:1531)
  carries ONLY `stand_state` for this word — no `shapeshift_form`/`vis_flags`
  fields (those live on `Player`, entities.rs:345/347, which correctly composes
  them via `update::unit_bytes1_update`). Creature morphs in this port use
  UNIT_FIELD_DISPLAYID, not bytes1 byte 2, so the raw write clobbers nothing
  observable. The create path likewise only seeds byte 0 from stand_state, so
  the field is internally consistent.

## Player stand-state interrupt + acknowledge semantics
- C++: MiscHandler.cpp:403 `HandleStandStateChangeOpcode` rejects animstate
  outside {STAND,SIT,SLEEP,KNEEL}, gates on UNIT_FLAG_PREVENT_ANIM, interrupts
  AURA_INTERRUPT_FLAG_ANIM_CANCELS, then calls `SetStandState(state, true)`.
  Unit.cpp:10500 `SetStandState` no-ops on no-change, then removes
  STANDING_CANCELS only when `!IsSeatedState()` (i.e. state is STAND(0) or
  SLEEP(3)), and sends SMSG_STANDSTATE_UPDATE only when `!acknowledge`.
- Rust: world.rs:34106 `set_stand_state` rejects state>SLEEP (0-3 only),
  no-ops on equality, interrupts ANIM_CANCELS, sets the field, broadcasts
  bytes1, sends SMSG_STANDSTATE_UPDATE only when `!acknowledge`, then interrupts
  STANDING_CANCELS only for STAND|SLEEP. The CMSG handler (world.rs:10387)
  passes `acknowledge=true`, suppressing the echo exactly as upstream.
- Verdict: faithful. ANIM_CANCELS is interrupted (upstream does it in the
  handler, Rust folds it into the same function) and ordering is preserved.
  The PREVENT_ANIM gate is correctly noted moot (players carry no unit-flags
  field in this port).

## SetDeathState side-effects (player + creature kill paths)
- C++: Unit.cpp:8858 `SetDeathState(JUST_DIED)` -> RemoveAllAurasOnDeath,
  break charms, unsummon totems/minipet, StopMoving, MoveIdle, StopEvade,
  clear reactives/diminishings; for any non-alive: CombatStop,
  ClearComboPointHolders, InterruptNonMeleeSpells.
- Rust: `kill_creature` (world.rs:25009) and `kill_player` (world.rs:23605)
  end attacks for self + all attackers, settle channels (InterruptNonMeleeSpells
  equiv), clear all auras while keeping passives (RemoveAllAurasOnDeath keeps
  death-persistent holders), halt motion, end charm. Player path additionally
  clears threat, pending casts, sobers, persists death. Faithful.

## Power-type clamping (rage x10 / energy 100)
- C++: Unit.cpp:9598 `SetPower` clamps `val = min(val, GetMaxPower(power))`;
  9631 `SetMaxPower` re-clamps current with `if (val < cur) SetPower(val)`.
  GetCreatePowers (Unit.cpp:9698) gives RAGE=1000, ENERGY=100, FOCUS=100;
  SetPowerType (6209) starts rage at 0.
- Rust: entities.rs:2057-2063 seeds rage (0,1000), energy (100,100), mana from
  base+intellect; regen/energize paths clamp `.min(player.max_power)`
  (world.rs:14625/16865/17432 etc.); max re-derivation re-clamps current at
  world.rs:17386 `player.power.min(new_max_power)`. Powers offset map
  mana=0/rage=1/energy=3 (world.rs:29849) matches the enum. Rage test pins
  max=1000 (entities.rs:5892). Faithful.

## Emote one-shot vs state
- C++: Unit.cpp:2338 `HandleEmote` reads EmotesEntry.EmoteType to route a raw
  id to either HandleEmoteState (UNIT_NPC_EMOTESTATE) or HandleEmoteCommand
  (SMSG_EMOTE one-shot).
- Rust: split by call-site intent into `emote()` -> SMSG_EMOTE
  (world.rs:27203 monster_oneshot_emote) and `set_emote_state()` ->
  UNIT_NPC_EMOTESTATE field 148 (world.rs:21836). Behavior-preserving idiom
  translation: the DBC EmoteType lookup only existed to disambiguate a raw id;
  scripts/addons select the variant directly. Looping addon emotes correctly
  use the state field. Faithful.

## SetHealth-to-0 does NOT auto-kill (matches upstream)
- C++: `SetHealth(0)` (Unit.cpp:9548) only clamps to maxHealth at the top; it
  does NOT trigger death. Death is driven exclusively by DealDamage.
- Rust: `set_creature_health` (world.rs:21634) clamps to max_health and does
  not route through the death pipeline; actual death flows through
  apply_damage/kill_creature (audited separately, KNOWN: FIXED). Parity holds —
  the SLICE's concern ("SetHealth-to-0 not auto-killing where upstream would")
  is a non-issue because upstream also does not auto-kill on SetHealth.

# Notes (benign deviations, not findings)

## set_health_pct enforces a floor of 1
- world.rs:1366 `set_health_pct` applies `health.max(1)`; upstream
  `SetHealthPercent` (Unit.cpp:9592) does not. No observable divergence: the
  only callers pass positive fractions (triage.rs 0.5x-ish, garments.rs 0.7),
  never 0, and even SetHealthPercent(0) upstream leaves an alive-at-0 creature
  (no auto-kill). The floor is a harmless script-safety guard.

## SetStandFlags is n/a in classic 1.12
- The SLICE lists `SetStandFlags`, but Unit.h:111 explicitly documents that the
  stand-flags byte "not exist in 1.12, moved/merged in (UNIT_FIELD_BYTES_1,3)".
  There is no `Unit::SetStandFlags` in CPP_ROOT. Nothing to port; correctly
  absent in the Rust port.

# Deferred (tracked)
None in scope.

# Ledger & tag discrepancies
- All provenance tags in the slice point at the correct upstream symbol and the
  constant VALUES match the 1.12 headers (verified field indices against
  src/game/Entities/UpdateFields.h with OBJECT_END=6, and power defaults against
  Unit.h:1011-1014). No tag drift found.

# Out of scope
- LuaEngine Powers-enum reference (src/game/LuaEngine/...) used only to confirm
  the enum order; Eluna itself is Do-NOT-port.

# Coverage
- C++ symbols in slice: 11 (SetHealth, ModifyHealth, SetMaxHealth, SetHealthPercent,
  SetPower, ModifyPower, SetMaxPower, SetStandState, SetDeathState, HandleEmote*,
  SetLevel) + IsSeatedState/GetCreatePowers/SetPowerType referenced.
  - SetStandFlags: n/a upstream (1.12 — no such symbol).
  - All others mapped to Rust counterparts via field-index/provenance search.
- Delegated (wow_srp/gtker): SMSG_STANDSTATE_UPDATE, SMSG_EMOTE, SMSG_LEVELUP_INFO
  via wow_world_messages typed; stand-state bytes1 + emote-state + health/power
  fields use the hand-written raw values_update lane (parity-bearing; verified
  field indices). No golden byte test was located specifically pinning the raw
  bytes1 stand-state word vs the typed unit_bytes1 path — low risk (creature
  word has only byte 0 populated), but a pin would harden the KNOWN raw lane.
- Tests run: none (no TEST_CMD); inspected in-tree unit tests
  (entities.rs:5892 rage cap, world.rs:41830 heal_gain) — consistent with C++.
