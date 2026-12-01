---
area: combat (auto-attack swing pipeline)
slice: Unit::AttackerStateUpdate, UpdateMeleeAttackingState, Attack/AttackStop/MeleeAttackStop, setAttackTimer/resetAttackTimer, SendAttackStateUpdate, on-next-swing substitution, sit-to-stand-on-attack (excl. per-hit damage roll/outcome math)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check majors batch 1, 2026-10-20)
checked: 2026-06-14
---

# Summary
The wire layout of `SMSG_ATTACKERSTATEUPDATE` is delegated to `wow_world_messages` and is byte-faithful (field order and the `HitInfo`/`DamageInfo`/`damage_state`/`spell_id`/`blocked_amount` tail all match `Unit::SendAttackStateUpdate`); the `HitInfo` flag *constants* in `wow_world_base::shared::hit_info_vanilla_tbc` match `Unit.h` value-for-value. The schedule shape (main + offhand timers, half-offhand start delay, end-of-swing reset, dual-wield) is in place and the on-next-swing (Heroic Strike) substitution emits SMSG_SPELL_GO + a non-melee log instead of a white swing, as the reference does. However the slice carries several behavioral divergences from the C++ swing loop: (1) the `HitInfo` field is sent as a single scalar variant where C++ OR-accumulates flags — the main-hand `NORMALSWING2 (0x2)` base bit, the off-hand `LEFTSWING (0x4)` base bit on non-trivial outcomes, and the `HITINFO_BLOCK (0x800)` bit are all dropped; (2) the player swing interval is a hardcoded 2000 ms, ignoring the equipped weapon delay that the create/equip path already puts on the wire (client/server speed desync); (3) the first main-hand swing on engage is delayed a full interval where C++ swings immediately (idle timer is 0); (4) the melee tick swings even while the attacker is mid-cast (`IsNonMeleeSpellCasted` gate missing); (5) a sitting victim is never stood up by incoming damage, so it is auto-crit on *every* swing instead of only the first; plus minor gaps (no 200 ms ATTACK_DISPLAY_DELAY stagger, no swing-error feedback packets, no PACIFIED/CAN_NOT_REACT guard). No golden test pins the attacker-state-update bytes.

# Findings

## F1: HitInfo sent as a scalar variant, dropping the accumulated flag bits [severity: major]
- C++: `src/game/Entities/Unit.cpp:1895-1922,1988-2123` (`Unit::CalculateMeleeDamage`) — `HitInfo` is a bitmask: BASE_ATTACK starts at `HITINFO_NORMALSWING2 (0x2)`, OFF_ATTACK at `HITINFO_LEFTSWING (0x4)`, then outcome flags are OR'd on top (`|= HITINFO_CRITICALHIT/GLANCING/CRUSHING/BLOCK/MISS/ABSORB/RESIST`). Sent verbatim in `Unit::SendAttackStateUpdate` (`Unit.cpp:6114`).
- Rust: `crates/world-core/src/update.rs:1175-1196` (`melee_swing`) and `:1902-1935` (`melee_swing_outcome`). `HitInfo` (`wow_world_base hit_info_vanilla_tbc`) is a scalar enum with no `Block (0x800)` variant; the code assigns exactly one variant per swing.
- Difference: a normal main-hand hit sends `0x0` (NormalSwing) instead of `0x2` (NORMALSWING2). A main-hand crit sends `0x80` instead of `0x2|0x80=0x82`; a main-hand glance `0x4000` instead of `0x4002`. An **off-hand crit/glance/crush loses the LEFTSWING (0x4) bit entirely** (the offhand bit is only applied in the Dodge/Parry/Block/Hit arm), so the client renders an off-hand special as a main-hand animation. A **block never sets HITINFO_BLOCK (0x800)** — only `damage_state=5` is sent; the crate enum cannot represent it at all. Concrete: dual-wielder lands an off-hand critical → C++ `hit_info=0x84`, Rust `hit_info=0x80`.
- Suggested fix: replace the scalar `HitInfo` field with a `u32` flag accumulator (hand-roll or use a bitflags newtype) starting from `0x2`/`0x4` per hand and OR'ing crit/glance/crush/block/miss; add the missing `0x800` block bit.

## F2: Player swing interval is hardcoded 2000 ms, ignoring equipped weapon speed [severity: major]
- C++: `src/game/Entities/Unit.cpp:780-783` (`resetAttackTimer`) / `:6577-6579` — timers derive from `GetAttackTime(type)` which is `UNIT_FIELD_BASEATTACKTIME`, set from the equipped weapon's delay.
- Rust: `crates/world-core/src/world.rs:126-128,29286-29299` (`swing_interval`) — `PLAYER_SWING_MS = 2_000` is used for every player regardless of weapon; only creatures read `attack_time_ms`. The comment concedes "Weapon-derived timing awaits gear."
- Difference: the create/equip path already sends the real weapon delay on the wire (`update.rs:1686,354` set `UNIT_FIELD_BASEATTACKTIME` from `weapon.delay_ms`), so the client shows e.g. a 3.6s swing bar while the server deals damage every 2.0s. Concrete: equip a 3.6s two-hander → server lands ~1.8x the intended swings; off-hand start delay (interval/2) is also wrong (should be offhand-speed/2).
- Suggested fix: have `swing_interval` read the player's main/off-hand `delay_ms` (the value already plumbed for the create block) for the respective hand, falling back to `BASE_ATTACK_TIME` unarmed.

## F3: Sitting victim is never stood up by incoming damage -> perpetual auto-crit [severity: major]
- C++: `src/game/Entities/Unit.cpp:905-907` (`Unit::DealDamage`) — since patch 1.5.0 any non-DOT/non-INSTAKILL damage stands a sitting victim up (players even while stunned). After the first auto-crit (`RollMeleeOutcomeAgainst`, `:2730`) the victim is standing, so only that swing auto-crits.
- Rust: `crates/world-core/src/world.rs:18641-18718` (`apply_damage`) does not touch `stand_state`; `melee_side.victim_sitting` (`:28965`) reads `stand_state != 0` on every roll.
- Difference: a sitting player attacked in melee stays seated in the server model and is auto-crit on **every** swing for as long as the engine leaves them sitting, instead of only the first. Concrete: AFK-sitting player taking creature melee — C++ first hit crits then normal; Rust every hit crits.
- Suggested fix: in `apply_damage`, for non-DOT damage stand a sitting victim (`set_stand_state(target, STAND, ...)` + SMSG_STANDSTATE_UPDATE) before the health write, mirroring DealDamage's 1.5.0 rule.
- Reopened: DEEP_W0b 2026-10-19 — A melee swing that deals 0 damage (a MISS, or a hit fully absorbed by a shield) does not stand a sitting player up. Upstream stands the victim up at the very top of DealDamage, before the `if (!damage)` bail, and DealMeleeDamage always calls DealDamage. The sitting-victim die keeps its miss chance, so misses really happen against a sitting player. After one, the player stays seated in Rust and the next swing auto-crits again. Proof: `reports/parity/deep_proofs/w0/combat__Unit_AttackerStateUpdate_F3.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): The stand-up moved to the top of apply_damage_with, before every 0-damage bail. It uses IsStandState semantics, so players stand always and creatures unless stunned. Test: world-core world::tests::{a_zero_damage_swing_stands_a_sitting_player_up, a_hit_stands_a_seated_creature_up_unless_stunned} (RED before, GREEN after).

## F4: Melee tick swings while the attacker is mid-cast [severity: major]
- C++: `src/game/Entities/Unit.cpp:651` (`UpdateMeleeAttackingState`: `if (!victim || IsNonMeleeSpellCasted(false)) return false;`) and `:2634` (`AttackerStateUpdate`: `if (!extra && IsNonMeleeSpellCasted(false)) return;`) — a unit casting a timed non-melee spell does not auto-swing.
- Rust: `crates/world-core/src/world.rs:12415-12501` (`resolve_combat`) — the swing path checks respawn/leash/flee/crowd_controlled/distance but never `self.pending_casts`.
- Difference: an attacker with a cast in flight still lands white swings every interval (extra damage + extra SMSG_ATTACKERSTATEUPDATE packets). Concrete: a creature casting a 2s nuke keeps meleeing during the cast; a player auto-attacking while casting Fireball still swings.
- Suggested fix: gate the swing in `resolve_combat` (or at the top of `swing`) on `!self.pending_casts.contains_key(&attacker)` for non-extra swings, matching `IsNonMeleeSpellCasted(false)`.

## F5: First main-hand swing on engage is delayed a full interval [severity: minor]
- C++: `src/game/Entities/Unit.cpp:342-344` (timers init 0) + `:6573-6579` (`Attack` resets only OFF_ATTACK to offhand/2; BASE_ATTACK is left untouched) — an idle unit's base timer is 0, so the next `UpdateMeleeAttackingState` swings immediately.
- Rust: `crates/world-core/src/world.rs:14224-14234` (`begin_attack`) sets `next_swing_at = now + interval`, delaying the first main-hand swing a full weapon interval.
- Difference: a fresh engage's first hit lands one swing-interval later than the reference (and a target-switch loses the carried-over partial timer). Concrete: player/creature opening on a target waits ~2s for the first hit instead of swinging on contact.
- Suggested fix: set `next_swing_at = now` (or carry the residual timer across target switches) so the first eligible tick swings.

## F6: No ATTACK_DISPLAY_DELAY (200 ms) stagger between same-tick main/off swings [severity: minor]
- C++: `src/game/Entities/Unit.cpp:678-696` — when one hand is ready it pushes the other hand's timer up to `ATTACK_DISPLAY_DELAY (200)` (`Unit.h:1000`) so both hands never resolve in the same instant.
- Rust: `crates/world-core/src/world.rs:12492-12500` resolves offhand then mainhand in the same tick with no displacement.
- Difference: a dual-wielder whose timers coincide lands both swings simultaneously (cosmetic packet bunching; both swings still occur).
- Suggested fix: on a swing, if the other hand's `next_*_at` is within 200 ms, push it to `now + 200ms`.

## F7: No swing-error feedback packets to the player [severity: minor]
- C++: `src/game/Entities/Unit.cpp:699-724` — out-of-range/bad-facing/dead-target/cant-attack each send the matching `SendAttackSwing*` packet (deduped via `LastSwingErrorMsg`) and set both timers to 100 ms.
- Rust: `crates/world-core/src/world.rs:12478-12500` `continue`s on out-of-range with no error packet, no 100 ms retry timer, and no attacker-facing arc gate (`HasInArc(victim, 2*M_PI/3)` at `Unit.cpp:668` is absent for the swing decision).
- Difference: a player facing away or out of range gets no "must be in front of you / out of range" message; a player turned away still swings (no attacker-side facing gate).
- Suggested fix: add an attacker front-arc gate for player swings and emit the corresponding SMSG_ATTACKSWING_* error packet.

## F8: PACIFIED / CAN_NOT_REACT swing guard missing [severity: minor]
- C++: `src/game/Entities/Unit.cpp:2628-2629` (`AttackerStateUpdate`: returns if `UNIT_STAT_CAN_NOT_REACT` or `UNIT_FLAG_PACIFIED`).
- Rust: no equivalent guard in `resolve_combat`/`swing`; `UNIT_FLAG_PACIFIED` is set on the wire (`world.rs:26346,26364`) but does not stop swings.
- Difference: a pacified attacker still lands white swings. Reachable only where a pacify/can-not-react aura is applied.
- Suggested fix: skip the swing when the attacker carries pacify/can-not-react.

# Acknowledged divergences
- SMSG_ATTACKERSTATEUPDATE field layout (HitInfo u32, PackedGuid attacker/target, total_damage, u8 count, DamageInfo[], damage_state, unknown1, spell_id, blocked_amount) delegated to wow_world_messages vanilla — verified field-for-field against `Unit::SendAttackStateUpdate` (`Unit.cpp:6114-6139`). The optional HITINFO_UNK0 debug-block trailer is correctly not emitted (Rust never sets that bit).
- `HitInfo` flag constants in `wow_world_base hit_info_vanilla_tbc.rs` match `Unit.h:174-191` value-for-value (NORMALSWING 0x0 … SWINGNOHITSOUND 0x80000).
- VictimState mapping (1 normal / 2 dodge / 3 parry / 5 block) matches `Unit.h` `VictimState`.
- On-next-swing substitution (Heroic Strike/Cleave): replaces the white swing with SMSG_SPELL_GO + non-melee damage log, main-hand only, never an attacker-state update — matches the `CURRENT_MELEE_SPELL->cast()` early-return in `AttackerStateUpdate` (`Unit.cpp:2647-2655`). Cost-on-land vs cost-on-cast is a behavior-preserving idiom shift (the fizzle-for-lack-of-power edge falls through to a normal swing on both sides).
- Off-hand 0.5x damage and +19% dual-wield miss, MOD_ATTACKSPEED/MELEE_HASTE, facing-for-dodge/parry/block, sitting auto-crit roll, glancing gate on victim level > 10 — all present (KNOWN-listed), verified routed through `melee_side`/`combat::roll_melee`.
- Half-offhand start delay (`next_offhand_at = now + interval/2`) matches `setAttackTimer(OFF_ATTACK, GetAttackTime(OFF_ATTACK)*mod/2)`.
- End-of-swing unconditional timer reset (even on miss/dodge) matches the unconditional `resetAttackTimer` after `AttackerStateUpdate`.
- Ranged auto-shot absent — EXPECTED-MISSING per KNOWN (no hunters).

# Deferred (tracked)
- KNOWN (Combat partial note) covers swing timing / dual-wield / haste / facing / sitting-crit as "shipped"; ranged auto-shot as expected-missing. F2 (weapon-derived player swing speed) is acknowledged in-code ("Weapon-derived timing awaits gear") but is NOT itemised as a named "Missing — owner" entry in the ledger, so it is reported as F2 rather than deferred — see Ledger discrepancies.

# Ledger & tag discrepancies
- The Combat KNOWN note lists "swing timing ... shipped" without flagging that player swing interval is a fixed 2000 ms (F2) — the ledger over-claims; either itemise it as a tracked gap or fix.
- The KNOWN note lists "facing ... shipped"; this is true for the *defensive* roll table (dodge/parry/block-from-behind) but the *attacker-side* front-arc swing gate (`HasInArc`) and its BAD_FACING feedback (F7) are absent. The claim is narrower than it reads.
- `update.rs:1170` provenance tag cites `classic/src/game/Objects/Unit.cpp` for `Unit::SendAttackStateUpdate`; in this checkout the symbol lives at `src/game/Entities/Unit.cpp:6105` (path drift, harmless — likely a different upstream layout).
- `world.rs:18171` comment says the swing-start break is "RemoveSpellsCausingAura MOD_STEALTH"; the reference call is `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ATTACKING)` (`Unit.cpp:2658`), which is broader than stealth. Behavior likely covered by `break_stealth` for the reachable surface, but the tag mislabels the upstream symbol.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in this slice). The per-hit damage roll/outcome math (`CalculateMeleeDamage` lines 1928-2200, `RollMeleeOutcomeAgainst`) was excluded by the slice except where its `HitInfo` *output flags* bear on the wire layout (F1).

# Coverage
- C++ symbols in slice: AttackerStateUpdate, UpdateMeleeAttackingState, Attack, AttackStop, MeleeAttackStop, SendMeleeAttackStart/Stop, setAttackTimer/resetAttackTimer/isAttackReady, SendAttackStateUpdate, DoExtraAttacks, sit-to-stand (DealDamage:905), HitInfo enum, ATTACK_DISPLAY_DELAY = 11 areas; mapped via tags/hints: all 11; missing: attacker front-arc swing gate, swing-error packets, PACIFIED guard, 200ms stagger (F6-F8 — absent in Rust).
- Delegated (wow_world_messages/wow_world_base): SMSG_ATTACKERSTATEUPDATE struct + HitInfo/DamageInfo enums — layout and flag values verified; golden byte test status: NONE found for melee_swing/melee_swing_outcome (the update.rs test module pins create-blocks, cast results, transport/spline create, but not the attacker-state-update). Missing golden test for a migrated combat opcode = minor (folded into F1's risk).
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` -> 175 passed, 0 failed, 7 ignored.

## Resolution — swing-path group (2026-06-14)
- **F2 FIXED**: `swing_interval` now takes a `offhand` flag and reads the player's equipped main/off-hand weapon delay (`UNIT_FIELD_BASEATTACKTIME`), falling back to the unarmed `PLAYER_SWING_MS` (2000); creatures still use `attack_time_ms`. `begin_attack` schedules the off-hand's first swing by half its *own* speed (`offhand_interval/2`), and each landed swing reschedules its hand with the hand-correct interval. Haste auras still apply. (Matches `Unit::GetAttackTime`.)
- **F3 FIXED**: `apply_damage` stands a seated victim up on any connecting non-DOT hit (`DamageKind::Direct` → `set_stand_state(target, 0, false)`, which no-ops for non-players/already-standing and breaks seated-only auras). The crit is rolled in `swing` before `apply_damage`, so the first hit against a sitting target still auto-crits and subsequent swings roll normally — matching `Unit::DealDamage`'s 1.5.0 rule. (Also closes `combat__Unit_DealDamage` F7.)
- **F4 FIXED**: `resolve_combat` skips auto-swings (main and off-hand) while the attacker has a timed cast in flight (`pending_casts.contains_key`), matching `UpdateMeleeAttackingState`/`AttackerStateUpdate`'s `IsNonMeleeSpellCasted(false)` guard. Chase still runs.
- Still open: F1 (HitInfo scalar vs accumulated flags — wire), F5/F6 (engage-delay/display-stagger timing), F7 (front-arc swing gate + BAD_FACING feedback), F8 (PACIFIED/CAN_NOT_REACT guard).

## Resolution — HitInfo flags (2026-06-14)
- **F1 FIXED**: `SMSG_ATTACKERSTATEUPDATE` for white swings is now hand-rolled (`update::melee_swing_body`) so `hit_info` is a u32 flag accumulator — the per-hand base bit (NORMALSWING2 0x2 / LEFTSWING 0x4) OR'd with the outcome flag (MISS 0x10 / CRITICALHIT 0x80 / BLOCK 0x800 / GLANCING 0x4000 / CRUSHING 0x8000), matching `Unit::CalculateMeleeDamage`. The typed `HitInfo` enum (scalar, no combined values, no BLOCK) is bypassed. Off-hand specials keep their LEFTSWING bit; block now sets HITINFO_BLOCK. The DamageInfo line + packed guids + victim-state are serialized to the same layout the typed message used. Test: `update::tests::melee_swing_body_accumulates_hit_info_flags`.

## Resolution — swing edges F5–F8 (2026-06-14)
- **F5 FIXED**: `begin_attack` sets `next_swing_at = now` so the main hand swings on contact (its base timer is 0 at engage), not a full interval later.
- **F6 FIXED**: when the off-hand fires a tick where the main hand is also ready, the main swing is staggered to `now + 200ms` (`ATTACK_DISPLAY_DELAY`) so both hands never resolve in the same instant.
- **F7 FIXED**: a player attacker out of melee range gets `SMSG_ATTACKSWING_NOTINRANGE`, and one not facing the target's front arc (`has_in_arc(2π/3)`) gets `SMSG_ATTACKSWING_BADFACING` and does not swing; both are deduped via a `swing_error` map (`m_lastSwingErrorMsg`) and cleared once in range/facing or on `end_attack`. Creatures auto-face and chase, so they never error.
- **F8 FIXED**: a pacified attacker (`AURA_MOD_PACIFY`) no longer swings (alongside the mid-cast guard), matching `AttackerStateUpdate`'s `UNIT_FLAG_PACIFIED` return.
**All AttackerStateUpdate findings (F1–F8) closed.**
