---
area: game/Spells/Spell.cpp (cast lifecycle)
slice: SpellStart/Prepare, cast, handle_immediate/handle_delayed, finish, update, cancel, SendSpellStart/SendSpellGo, SendCastResult, SendSpellCooldown, TakePower/TakeReagents/TakeCastItem/TakeAmmo, CalculatePowerCost, Delayed/DelayedChannel (pushback) — excludes CheckCast and per-effect handlers
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-14
---

# Summary
The START->GO->FINISH wire flow and resource consumption are largely faithful: SMSG_SPELL_START / SMSG_SPELL_GO cast flags match (UNKNOWN2 / UNKNOWN9 + UNKNOWN7-for-item), the cast-source guid rule is correct, the hand-serialized SMSG_CAST_RESULT polarity (0=ok, 2=fail+reason) and SMSG_SPELL_DELAYED (0x1E2) match the reference byte-for-byte with golden tests, and the damage-pushback progression (1000/800/600/400/200, floor 200) is identical to GetNextDelayAtDamageMsTime. Power/reagent consumption ordering relative to SendSpellGo is preserved. However, the cast pipeline omits three observable behaviors the reference enforces during a running cast bar: (1) movement does not interrupt a movement-flagged cast, (2) applying a stun/silence/fear mid-cast does not interrupt the cast, and (3) cancelling a cast does not reset the GCD. There is no re-validation of caster/target state at cast completion (the reference re-runs CheckCast in cast()). Smaller divergences: percent mana cost is taken off max power instead of base (create) mana, the five-second-rule attribute exemption and the manaCostPerlevel term are unmodeled, and TakeAmmo is absent (currently unreachable — no ranged combat).

# Findings

## F1: A moving player's cast bar is not interrupted [severity: major]
- C++: src/game/Spells/Spell.cpp:3448-3459 (`Spell::update`) — when an in-world unit caster moves while m_timer != 0 and `m_spellInfo->InterruptFlags & SPELL_INTERRUPT_FLAG_MOVEMENT` (0x01, SpellDefines.h:353), the cast is `cancel()`led.
- Rust: crates/world-core/src/world.rs:29974-30016 (`move_player`) interrupts auras and channels on movement (`break_spell_channel`) but never touches `pending_casts`. The only `pending_casts.remove` sites are cancel, completion, interrupt-cast effect, damage-cancel, and death (grep: lines 8533, 12886, 12989, 14582, 18929). `SPELL_INTERRUPT_FLAG_MOVEMENT` (0x01) has no Rust constant (crates/world-core/src/spells.rs:46-49 define only 0x02/0x10).
- Difference: A player who begins a movement-interruptible cast (e.g. Fireball/Frostbolt, InterruptFlags bit 0 set) and then moves before completion keeps casting; the cast lands on the next `finish_casts` tick. In vanilla the cast is cancelled the instant the player moves. The spell template field is already loaded (`interrupt_flags`, spells.rs:288/591) — only the cancel logic is missing.
- Suggested fix: In `move_player`, when `moved` and the mover has a pending cast whose `interrupt_flags & 0x01 != 0`, remove the pending cast and send SMSG_CAST_RESULT(Interrupted) (mirroring the damage-cancel arm in `spell_pushback`).

## F2: Stun/silence/fear applied during a cast bar do not interrupt the cast [severity: major]
- C++: src/game/Entities/Unit.cpp:10340-10369 (`Unit::SetStunned`) calls `CastStop(...)` on initial stun application; `HandleAuraModStun` (SpellAuras.cpp:2453-2471) drives it. Silence/fear/confuse apply the same interrupt via their Set* handlers. Independently, `cast()` re-runs `CheckCast(false)` at completion (Spell.cpp:3101-3109), which would also reject a now-stunned/silenced caster.
- Rust: crates/world-core/src/world.rs:26421-26428 + `refresh_cc_state` (26511-26572) update UNIT_FIELD_FLAGS and root the player on a CC aura, but never inspect or remove `pending_casts`. `finish_casts` (12878-12897) executes the stored cast unconditionally — no gate is re-checked at completion (all gates live only in `begin_cast`).
- Difference: Cast a 2.5s Fireball, then land Hammer of Justice (stun) / Counterspell-silence / Intimidating Shout on the caster at t=1s. In vanilla the Fireball is interrupted immediately; in OMaNGOS it completes and the spell lands. Reachable with any vanilla CC that hits a casting target.
- Suggested fix: When a CC aura (stun/silence-on-magic/fear/confuse) is applied to a unit with a pending cast, cancel that cast (and send Interrupted); optionally re-run the relevant CheckCast gates inside `execute_cast`/`finish_casts` for the timed-cast path.

## F3: Cancelling a cast does not reset the GCD [severity: major]
- C++: src/game/Spells/Spell.cpp:3016-3023 (`Spell::cancel`) — for CREATED/TARGETING/CASTING states it calls `m_caster->ResetGCD(m_spellInfo)`, which erases the GCD category entry (Object.cpp:2847-2858).
- Rust: crates/world-core/src/world.rs:8532-8535 (CancelCast handler) removes the pending cast and stops the channel but never clears `gcd_ready`. The GCD was inserted in `begin_cast` (12854-12857) before the pending cast.
- Difference: A timed cast sets gcd_ready = now + start_recovery_time. If the player cancels the cast bar (or it is interrupted) before the GCD elapses, the GCD stays locked in Rust, blocking the next instant; vanilla clears it on cancel so the player can immediately act. Reachable on every cancelled/interrupted timed cast whose cast time exceeds the time already elapsed against the 1.5s GCD.
- Suggested fix: In the CancelCast handler (and any interrupt path that removes a pending cast), also remove the caster's `gcd_ready` entry, matching `ResetGCD`.

## F4: Percent mana cost uses max power instead of base (create) mana [severity: minor]
- C++: src/game/Spells/Spell.cpp:6355-6356 (`Spell::CalculatePowerCost`) — for POWER_MANA the percent cost is `ManaCostPercentage * caster->GetCreateMana() / 100` (the class/level base-mana table). Rage/energy use GetMaxPower (6358-6362).
- Rust: crates/world-core/src/spells.rs:855-859 (`plan`) — `mana_cost_percent * player.max_power / 100` for all power types. Player already carries `base_mana` (entities.rs:221), which is the GetCreateMana analogue.
- Difference: For a mana caster with +max-mana gear/buffs, the percent cost is computed off the inflated max pool rather than the base pool, overcharging the cast. Vanilla player-castable percent-mana-cost spells are rare (most percent costs are USE_ALL_MANA Lay on Hands or health-based Life Tap), so the reachable surface is small. Rage/energy percent costs (vs GetMaxPower) match.
- Suggested fix: Use `player.base_mana` for the mana branch of the percent-cost calculation; keep max_power only for the rage/energy branch.

## F5: TakeAmmo is not modeled [severity: minor]
- C++: src/game/Spells/Spell.cpp:4314-4342 (`Spell::TakeAmmo`), called from `cast()` (3189) — decrements the equipped ammo stack (PLAYER_AMMO_ID) or, for thrown weapons, loses a durability point / a thrown-stack count.
- Rust: no counterpart anywhere (grep for PLAYER_AMMO_ID / TakeAmmo / ammo returns nothing in world.rs/spells.rs).
- Difference: Ranged casts would not consume arrows/bullets or thrown durability. Currently unreachable — ranged auto-attack/shot is not simulated at all (no RANGED_ATTACK / Auto Shot path). Untracked in KNOWN; surfaces only when ranged combat is ported.
- Suggested fix: Implement when ranged combat lands; record it on the ledger as a deferred ranged-combat dependency so it is not silently dropped.
- Resolution: ranged combat has since landed, and TakeAmmo with it — so the "no possible caller"
  premise of this finding, and of the F5 bullet in the 2026-06-14 note below, is now DEAD.
  Re-verified 2026-08-02: `MapState::consume_ranged_ammo`
  (`crates/world-core/src/world.rs:62499-62522`) reproduces `Spell::TakeAmmo`
  (Spell.cpp:4314-4342) arm for arm — a non-player returns `true` (nothing to spend);
  `RangedShotDraw::Nothing` (a wand) is a no-op; `ThrownDurability` calls
  `durability_point_loss_for_slot(shooter, EQUIPMENT_SLOT_RANGED)`; `ThrownStack` calls
  `destroy_item(shooter, BUILTIN_BAG, EQUIPMENT_SLOT_RANGED, 1)`; and `Ammo` resolves
  `ranged_ammo_to_spend` and calls `take_item(shooter, ammo_id, 1)`, returning `false` (the shot
  does not fire) when there is none. It is called from the auto-shot loop at `world.rs:62408`, whose
  `if !self.consume_ranged_ammo(shooter)` aborts the shot. The loaded stack itself is
  `MapSim::selected_ammo` (`world.rs:17559-17562`), set from `CMSG_SET_AMMO` — the port's
  `PLAYER_AMMO_ID`. REGRESSION WARNING, carried over from the ledger row: do NOT collapse the two
  thrown arms into the ammo arm; that breaks every thrown-weapon bot.

# Acknowledged divergences
- SMSG_CAST_RESULT / SMSG_SPELL_DELAYED hand-serialization (KNOWN: typed-crate polarity inverted). Verified byte-for-byte: ok = `[spell][0]`, fail = `[spell][2][reason]` (wire/src/lib.rs:417-435), SMSG_CAST_RESULT=0x130, SMSG_SPELL_DELAYED=0x1E2 — all match upstream Opcodes.h and Spell.cpp:3756-3811. Golden tests update.rs:2306 and wire/src/lib.rs:804 pin them.
- Cast flags: SendSpellStart uses CAST_FLAG_UNKNOWN2 (0x02), SendSpellGo uses CAST_FLAG_UNKNOWN9 (0x100) + CAST_FLAG_UNKNOWN7 (0x40) for item casts (Spell.h:45-57). Rust `spell_start`/`spell_go` set exactly these (update.rs:1764, 1781-1784). Cast-source guid rule (item guid else caster, never zero) matches and is golden-tested (update.rs:2322).
- Cast-bar pushback + channel pushback (KNOWN M4.o). `pushback_ms` (world.rs:30537) is identical to GetNextDelayAtDamageMsTime (Spell.h:826). Cast-bar extension capped at full cast time, channel shortened toward 0 — equivalent to Spell::Delayed/DelayedChannel. The default (no-mod) resist roll evaluates to 0% in both (resistChance 100 - 100), matching.
- Cast time computed up-front in `plan` and applied after the gates (KNOWN idiom). GCD = start_recovery_time with no min/cap, matching AddGCD (Object.cpp:2649-2656).
- Consumption ordering: reagents and power both precede SendSpellGo and the effect handlers; cast-item consumed after item effects. Reference order is TakePower->TakeReagents (Rust reverses these two), but both are invisible — they complete before any client packet, so this is a behavior-preserving idiom difference, not a finding.
- Talent/spellmod trimming of cost and cast time via SPELLMOD_COST / SPELLMOD_CASTING_TIME (KNOWN task #51) is wired in begin_cast (world.rs:12660-12662).

# Deferred (tracked)
- None specific to this slice. KNOWN tracks talents/spellmods on cost/time (#51) which is partially present and acknowledged above.

# Ledger & tag discrepancies
- This CMaNGOS build has no `Spell::prepare`; the entry point is `Spell::SpellStart` -> `Spell::Prepare` (Spell.cpp:2902/2928). Several Rust tags say `upstream: Spell::prepare` (world.rs:12835, update.rs comments). The behavior they describe ("will show cast bar / SendSpellStart before instant cast") is correct, but the symbol name is stale — the code lives in `Spell::Prepare`/`SpellStart`. Doc/tag fix only.
- `cast_triggered` -> `execute_cast` (world.rs:703) always emits SMSG_SPELL_GO and (for player casters) SMSG_CAST_RESULT(ok). The reference gates client sends behind `IsNeedSendToClient` (Spell.cpp:7108-7115): a triggered spell with no SpellVisual, zero speed, and not channeled is silent. Minor cosmetic over-send for no-visual triggered effects; note for completeness.
- SendCastResult passive-spell suppression: the reference rewrites the reason to SPELL_FAILED_DONT_REPORT for passive spells and skips reporting under SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE (Spell.cpp:3761-3764). `cast_result_fail` always writes the real reason. Unreachable from the player begin_cast path (player casts are never passive); recorded only as a fidelity note.
- Five-second mana rule: `pay_cast_cost` (world.rs:15024) keys the 5sr on the player's class being a mana class; the reference keys on the spell's powerType == POWER_MANA and honors SPELL_ATTR_EX2_DONT_BLOCK_MANA_REGEN (Spell.cpp:4310-4311). The attribute exemption is unmodeled. Minor.
- manaCostPerlevel term: the reference base cost adds `manaCostPerlevel * (rank/5 - baseLevel)` (Spell.cpp:6345); Rust has no such field. Effectively always 0 for 1.12 player spells (a TBC+ mechanic), so non-reachable, but the field is absent from the template.
- Triggered-spell recursion: EffectTriggerSpell recurses through `execute_cast` (world.rs:2981-2986) with only a one-level self-guard (`trigger != spell.id`); the reference has a cast-counter depth guard (CheckAndIncreaseCastCounter, Spell.cpp:3067) preventing stack overflow. No mutually-triggering vanilla chain is known, so non-reachable with real data; note as a defensive gap.

# Out of scope
- BUILD_ELUNA `OnSpellCast` hook in Spell::cast (Spell.cpp:3160-3168) — Eluna is on the Do-NOT-port list.

# Coverage
- C++ symbols in slice: SpellStart, Prepare, cast, handle_immediate, handle_delayed, finish, update, cancel, SendSpellStart, SendSpellGo, WriteSpellGoTargets, WriteAmmoToPacket, SendCastResult (both overloads), SendSpellCooldown, TakePower, TakeReagents, TakeCastItem, TakeAmmo, CalculatePowerCost, Delayed, DelayedChannel, GetNextDelayAtDamageMsTime, IsNeedSendToClient (24). Mapped via tags/inspection: 22. Not individually mapped: SendInterrupted (read; routes to cast-result Interrupted path), prepareDataForTriggerSystem (proc-mask setup, out of lifecycle scope).
- Delegated (wow_srp/gtker): SMSG_SPELL_START / SMSG_SPELL_GO use the typed wow_world_messages models (CastFlags, SpellCastTargets). Cast-flag bit values (UNKNOWN2=0x02, UNKNOWN9=0x100, UNKNOWN7=0x40) confirmed at the call sites via set_unknown2/9/7; the crate's flag encoding is its own concern per MAPPING.md. SMSG_CAST_RESULT and SMSG_SPELL_DELAYED are hand-rolled in crates/wire (typed model wrong/absent) — verified byte-for-byte, golden tests present and passing.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib spells::` -> 4 passed, 3 ignored (require live Postgres content), 0 failed. The two cast-flow golden tests (update.rs cast_results_match_the_reference_wire, spell_confirmations_carry_the_cast_source_guid) compile and are part of the world-core lib test set.

## Fix history (2026-06-14)
HISTORICAL. F1-F4 are closed by the `**Fn FIXED**` markers below. Its **F5** bullet is OUT OF DATE:
it calls TakeAmmo "INFRA-blocked" because ranged combat did not exist, and ranged combat has since
landed — see F5's own `- Resolution:` bullet above for the live code.

- **F1 FIXED**: `move_player` cancels a movement-interruptible cast (`interrupt_flags & SPELL_INTERRUPT_FLAG_MOVEMENT` 0x01) the instant the caster's coordinates change, via the new `interrupt_cast` helper. Added the 0x01 constant.
- **F2 FIXED**: `aura_side_effects` interrupts an in-progress cast when stun/fear/confuse is applied; silence interrupts only a SILENCE-prevention (magic) cast; root/pacify do not. upstream: SetStunned/SetFeared/SetConfused → CastStop + HandleAuraModSilence.
- **F3 FIXED**: `interrupt_cast` and the client-initiated `CancelCast` handler now free the GCD the cast reserved (`gcd_ready.remove`), matching `Spell::cancel → ResetGCD`. Server-initiated interrupts (F1/F2) also send `SMSG_CAST_RESULT(Interrupted)`; the client-initiated cancel does not (the client already knows).
- **F4 FIXED**: percent mana cost is now computed off `player.base_mana` (GetCreateMana) instead of `max_power`; rage/energy percent costs keep `max_power`. upstream: Spell::CalculatePowerCost.
- **F5 (TakeAmmo)** remains an INFRA-blocked deferral: ranged combat (Auto Shot / RANGED_ATTACK) does not exist, so there is no caller — adding TakeAmmo now would be dead code. Tracked as a ranged-combat dependency (the consuming feature must land first). Not a script/data deferral; the [[no-deferrals]] policy targets content, not a function with no possible caller.
The interrupt trio is map-task state-machine behavior (exercised by the e2e client harness); the existing spells unit tests are DB-gated.
