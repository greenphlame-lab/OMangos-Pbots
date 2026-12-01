---
area: game/Spells (cast lifecycle — prepare/cast/CheckCast/pushback/interrupt/lockout/GCD/cast-result)
slice: Spell::prepare/cast/CheckCast/CheckRange/CheckPower, Spell::Delayed/DelayedChannel, GetNextDelayAtDamageMsTime, EffectInterruptCast/LockOutSpells, Unit::InterruptOrDelaySpell, SendSpellStart/SendSpellGo/SendCastResult, Player::AddGCD
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-21
---

# Summary
The cast lifecycle is mature and largely faithful: the cast-time pushback ladder
(`pushback_ms`) matches `GetNextDelayAtDamageMsTime` byte-for-byte (1000 − hits×200,
floor 200, cap at 5 hits), the never-past-a-fresh-bar clamp matches `Spell::Delayed`,
channel duration-loss matches `Spell::DelayedChannel`, GCD haste-clamp matches
`Player::AddGCD`, the cast-result and SPELL_START/SPELL_GO wire layouts are correctly
hand-serialized with golden tests passing, and movement interrupt of casts/channels is
faithful. Five real divergences remain, one of them a genuine gameplay gap not tracked
in the ledger: **school lockout (`ProhibitSpellSchool`/`LockOutSpells`) from
Counterspell/Kick/Pummel/Earth Shock is entirely absent** — the `INTERRUPT_CAST`
effect only removes the pending cast. The other four are narrow edge cases (fully-absorbed
hits not triggering channel-break/aura-interrupt, no facing `NOT_INFRONT` gate, power
checked against un-modded cost, missing `SPELL_AURA_RESIST_PUSHBACK` term).

# Findings

## F1: School lockout (ProhibitSpellSchool / LockOutSpells) entirely missing [severity: major]
- C++: `src/game/Spells/SpellEffects.cpp:3594-3621` (`Spell::EffectInterruptCast`) —
  on a successful interrupt, calls
  `unitTarget->LockOutSpells(GetSpellSchoolMask(curSpellInfo), GetSpellDuration(m_spellInfo))`
  *before* `InterruptSpell`, locking the school of the **interrupted** spell for the
  **counterspell's** duration. `CheckCast` (`Spell.cpp`) then rejects casts of a
  locked-out school with `SPELL_FAILED_NOT_READY` (via `IsSpellReady`/prohibited-school).
- Rust: `crates/world-core/src/world.rs:21084-21090` (`INTERRUPT_CAST` effect arm) —
  removes `pending_casts[target]` and logs `"cast interrupted"`; the inline comment
  states "The lockout-by-school refinement waits on creature cast histories." No
  `ProhibitSpellSchool`/`LockOutSpells` state exists anywhere (grep across `crates/`
  returns nothing), and `begin_cast` (`world.rs:20475-20602`) has no school-lockout gate.
- Difference: After a Counterspell (2139) / Kick (1766) / Pummel (6552) / Earth Shock
  (8042), the victim can immediately recast a spell of the locked school. Concrete:
  mage Counterspell on an enemy mage's Frostbolt should lock Frost+all-magic
  (`GetSpellSchoolMask`) for 8000ms; in the port the enemy mage can recast Frostbolt the
  same instant. ACTIVE — affects PvP and any caster encounter with an interrupt.
- Suggested fix: add a per-unit `prohibited_schools: HashMap<ObjectGuid, (school_mask,
  Instant)>`, set it in the `INTERRUPT_CAST` arm using the interrupted spell's school mask
  and the counterspell's `GetSpellDuration`, and gate `begin_cast` on it (returning
  `Reason::NotReady`, matching `SendCastResult`'s NOT_READY for a prohibited school).
- Resolution: done as suggested (`62527660`), re-verified 2026-08-02. STATE: `MapSim::school_lockout`
  is a `HashMap<(ObjectGuid, u8), Instant>` (`crates/world-core/src/world.rs:17597-17600`), keyed by
  school rather than by mask so `CheckLockout`'s per-school question answers directly.
  SET: the `INTERRUPT_CAST` effect arm (`world.rs:23590-23605`) now reads the INTERRUPTED spell's
  school off `self.sim.cast.pending.remove(&target)`, takes the COUNTERSPELL's own duration via
  `self.sim.dbc.spell_duration_ms(spell.duration_index)`, and calls
  `self.lock_out_school(target, 1 << interrupted_school, duration)` — only when a cast was actually
  interrupted, matching `EffectInterruptCast`'s ordering. `lock_out_school`
  (`world.rs:23029-23042`) walks schools `0..7` (`MAX_SPELL_SCHOOL`) of the mask and is a no-op at
  zero duration, porting `WorldObject::LockOutSpells`.
  GATE: `world.rs:23046` `school_locked_out` is the `CheckLockout` read, and it is consulted at the
  two cast entry points — `crates/world-core/src/world/cast_state.rs:506-510` and
  `world.rs:45084` — both gated on `spell.prevention_type ==
  spells::SPELL_PREVENTION_TYPE_SILENCE`, which is the last arm of `WorldObject::IsSpellReady`
  (`PreventionType == SILENCE && CheckLockout`), returning `Reason::NotReady` as suggested.

## F2: Fully-absorbed direct damage does not break channels / interrupt auras [severity: minor]
- C++: `src/game/Entities/Unit.cpp:900-963` (`Unit::DealDamage`) — the
  `AURA_INTERRUPT_FLAG_DAMAGE` aura-removal and `CURRENT_CHANNELED_SPELL` break
  (lines 917-952) run on `cleanDamage->takenOrAbsorbedDamage`, i.e. **before** the
  `if (!damage) return 0;` at 955-963. A direct hit that is wholly absorbed still strips
  `AURA_INTERRUPT_FLAG_DAMAGE` auras and breaks a `DAMAGE`-flagged channel.
- Rust: `crates/world-core/src/world.rs:31190-31197` (`apply_damage`) — absorb is applied,
  then `let damage = damage - absorbed; if damage == 0 { return absorbed; }` returns
  **before** `interrupt_auras` (31211) and `spell_pushback` (31218). A fully-absorbed hit
  triggers neither aura interrupt nor channel break.
- Difference: a victim with an absorb shield (Power Word: Shield, Ice Barrier) exactly
  soaking a direct hit keeps channeling (e.g. Drain Life) and retains
  `AURA_INTERRUPT_FLAG_DAMAGE` auras (Drink, food) that C++ would drop. ACTIVE but narrow
  (requires the absorb to cover the entire hit). Note: cast pushback (`Delayed`) correctly
  should NOT fire on zero damage — only the early aura/channel-break block diverges.
- Suggested fix: run `interrupt_auras` and the channel-`DAMAGE`-break portion of
  `spell_pushback` on `absorbed > 0 || damage > 0` (the `takenOrAbsorbedDamage` condition),
  keeping the cast-pushback `Delayed`/`DelayedChannel` paths gated on `damage > 0`.
- Resolution: FIXED — the channel half, which `2f16b1b0` did NOT land despite its subject line
  claiming "a fully-absorbed hit still breaks channels and Drink" (its diff moved only
  `interrupt_auras`). Upstream `Unit.cpp:917-952` runs the aura strip AND the channel interrupt inside
  the one `takenOrAbsorbedDamage` block, above `if (!damage) return 0;` at `:955`. The port's channel
  arm lived in `spell_pushback`, which maps to upstream's SEPARATE `Unit::InterruptOrDelaySpell`
  (called at `Unit.cpp:1262`, below the return). It now fires on `landed > 0` beside `interrupt_auras`
  (`world.rs:39213-39231`); `spell_pushback`'s Delayed/DelayedChannel arms are untouched and still
  gated on post-absorb damage, mirroring upstream keeping both copies.
  Two things checked rather than assumed: the fix uses upstream's `DAMAGE|NON_PERIODIC` mask rather
  than a bare `0x2`, and that widening is provably a no-op — **0 of 22,374 `spell_template` rows** carry
  `channelinterruptflags & 0x01000000` without `& 0x2`. And a channel carrying the damage bit can now
  never reach the duration-loss arm, which is upstream's ordering.
  RED: `a wholly absorbed hit still breaks a DAMAGE-flagged channel`.

## F3: No SPELL_FAILED_UNIT_NOT_INFRONT facing gate in CheckCast [severity: minor]
- C++: `src/game/Spells/Spell.cpp:6260-6262` (`Spell::CheckRange`) — for a player caster,
  `sSpellMgr.GetSpellFacingFlag(id) & SPELL_FACING_FLAG_INFRONT && !HasInArc(target)`
  returns `SPELL_FAILED_UNIT_NOT_INFRONT`.
- Rust: `crates/world-core/src/world.rs:20637-20672` — the offensive-target block does
  range, min-range (`TooClose`), max-range (`OutOfRange`) and LoS (`LineOfSight`), but no
  facing check. The `vanilla.spell_facing` table exists in the schema
  (`crates/db/migrations/vanilla/0001_initial_schema.sql:2649`) but is not loaded or
  consulted on the cast path.
- Difference: a facing-required spell (the small `spell_facing` set) cast at a target
  behind the player is accepted by the port; C++ rejects with NOT_INFRONT. ACTIVE but
  narrow (few spells carry the flag). Data-backed: needs the `spell_facing` table wired.
- Suggested fix: load `spell_facing` into the spell store, and add the `HasInArc` /
  `Reason::UnitNotInfront` gate inside the offensive-target block.
- Resolution: done exactly as suggested (`6b17a0e5`), re-verified 2026-08-02. LOAD:
  `SELECT entry FROM vanilla.spell_facing WHERE facingcasterflag & 1 <> 0`
  (`crates/world-core/src/spells.rs:1786-1793`) fills `SpellStore::infront_spells`
  (`spells.rs:1156-1158`) — the `& 1` is `SPELL_FACING_FLAG_INFRONT` by number, matching
  `SpellMgr::LoadSpellFacing`. GATE: inside the range block of `begin_cast`,
  `if caster.is_player() && world.sim.spell_store.requires_facing(spell_id) &&
  !world.has_in_arc(caster, target, std::f32::consts::PI) { return fail(world,
  Reason::UnitNotInfront); }` (`crates/world-core/src/world/cast_state.rs:667-672`) — the player-only
  restriction and the `HasInArc` front-180° arc (`PI` radians total, i.e. ±90°) are both upstream's
  (Spell.cpp:6260-6262).

## F4: CheckPower tests affordability against the un-modded cost [severity: minor]
- C++: `src/game/Spells/Spell.cpp:6387-6413` (`Spell::CheckPower`) → `CalculatePowerCost`
  (6325, applies `SPELLMOD_COST` at 6375) **before** the `SPELL_FAILED_NO_POWER` test.
- Rust: `crates/world-core/src/spells.rs:1356-1370` (`plan`) computes `cost` and tests
  `player.power < cost` with the base cost; `SPELLMOD_COST` is only applied afterward in
  `begin_cast` (`world.rs:20533`, `plan.cost = self.modded_value(...)`).
- Difference: a spell whose base cost exceeds current mana but whose talent-reduced cost
  would fit is falsely rejected `NO_POWER` (e.g. a cost-reduction talent near OOM). The
  reverse cannot occur (mods only reduce here). ACTIVE but narrow.
- Suggested fix: apply the `SPELLMOD_COST` reduction before the affordability check
  (compute the modded cost in `plan`, or move the power check into `begin_cast` after the
  `modded_value` line).
- Resolution: done as suggested (`63b66e9a`) by the second of the two options, re-verified
  2026-08-02. `begin_cast` now computes
  `let cost = world.modded_value(caster, spell, spells::SPELLMOD_COST, spells::power_cost(player,
  spell));` and PASSES it into `spells::plan(&world.sim.dbc, player, spell, cost)`
  (`crates/world-core/src/world/cast_state.rs:673-686`), so the affordability test inside `plan`
  sees the talent-reduced number. The comment at `cast_state.rs:673-676` states the ordering
  explicitly against `Spell::CalculatePowerCost` running ahead of `Spell::CheckPower`. `plan` no
  longer derives the cost itself — it takes it — so there is one spelling, not two.

## F5: Pushback resist omits the SPELL_AURA_RESIST_PUSHBACK term [severity: minor]
- C++: `src/game/Spells/Spell.cpp:6832` and `:6864` (`Delayed`/`DelayedChannel`) —
  `resistChance += m_caster->GetTotalAuraModifier(SPELL_AURA_RESIST_PUSHBACK) - 100;`
  adds the flat aura-117 pushback-resist contribution on top of
  `SPELLMOD_NOT_LOSE_CASTING_TIME`.
- Rust: `crates/world-core/src/world.rs:25009-25020` (`resists_pushback`) — uses only the
  `SPELLMOD_NOT_LOSE_CASTING_TIME` spellmod (over a base of 100); no
  `SPELL_AURA_RESIST_PUSHBACK` (aura type 117) summation.
- Difference: spells/sets/talents granting aura-117 (e.g. Burning Soul, Concentration
  Aura-style pushback resist, some set bonuses) give the port less pushback resistance
  than the reference. ACTIVE for those specific auras; DORMANT until such an aura is held.
- Suggested fix: add the unit's total aura-117 modifier to the rolled resist chance.
- Resolution: done (`43a7491d`), re-verified 2026-08-02 — but the aura number in this finding is
  WRONG and was corrected in the fix. `SPELL_AURA_RESIST_PUSHBACK` is **149**
  (SpellAuraDefines.h:284); **117** is `SPELL_AURA_MOD_MECHANIC_RESISTANCE`
  (SpellAuraDefines.h:252), an unrelated aura this report's `- C++:` and `- Rust:` bullets both name
  by mistake. The port declares the right one: `pub const AURA_RESIST_PUSHBACK: u32 = 149;`
  (`crates/world-core/src/auras.rs:89-91`). `resists_pushback`
  (`crates/world-core/src/world.rs:29998-30018`) now sums
  `self.sim.aura.book.modifier_total(caster, auras::AURA_RESIST_PUSHBACK, 0)` into the chance
  alongside the `SPELLMOD_NOT_LOSE_CASTING_TIME` mod over a base of 100, then subtracts 100 —
  literally `resistChance += GetTotalAuraModifier(RESIST_PUSHBACK) - 100`. It is consulted from both
  pushback paths, the cast bar (`world.rs:29424`, `Spell::Delayed`) and the channel
  (`world.rs:29456`, `Spell::DelayedChannel`).

# Acknowledged divergences
- Cast-while-channeling: C++ `CheckCast` rejects a new generic cast while a non-triggered,
  non-`ALLOW_CAST_WHILE_CASTING` channel is up with `SPELL_FAILED_SPELL_IN_PROGRESS`
  (`Spell.cpp:5915`, `IsNonMeleeSpellCasted(false)` counts channels —
  `Unit.cpp:4357`). The port instead silently displaces the channel
  (`world.rs:20720`, `stop_spell_channel`) and lets the new cast through; the
  `pending_casts` IN_PROGRESS gate (`world.rs:20592`) covers only the generic case, not
  channels. DORMANT for honest clients (the client sends CMSG_CANCEL_CHANNELLING before
  casting), but a behavioral difference for a queued/macro double-cast. Noted, not raised
  as a separate finding since no honest client reaches it.
- `SMSG_SPELL_GO` omits `CAST_FLAG_PERSISTENT_AA` (`Spell.cpp:3866-3867`) for persistent
  area-aura spells; cosmetic (client persistent-dynobject visual). Acknowledged in
  `spells.rs:501`. DORMANT.
- GCD latency/map-diff subtraction (`Player::AddGCD` lines 20328-20336) intentionally
  omitted — session RTT is not plumbed into world-core; documented at
  `world.rs:55424-55426`. Faithful omission.
- Idiom translations checked and fine: manager singletons → map-owned `pending_casts` /
  `spell_channels` HashMaps; `SMSG_CAST_RESULT` hand-serialized in `crates/wire`
  (typed-crate polarity is inverted — the hand-written body is the parity-bearing artifact,
  golden test `cast_results_match_the_reference_layout` passes); `GUID u64` →
  `ObjectGuid`; cast-failure `SpellCastResult` enum → `wow_world_messages CastFailureReason`.

# Deferred (tracked)
- The KNOWN ledger note (UPSTREAM_SYNC.md:108-120) lists "channeled casts + cast pushback
  (task #49 M4.o)" as Missing — but both are now IMPLEMENTED and faithful (see Summary).
  This is a stale ledger entry, not an open gap (see Ledger & tag discrepancies).

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:118 still lists "channeled casts + cast pushback (task #49 M4.o)" under
  "Missing — every item has a planned owner". Both are implemented (`start_spell_channel`,
  `tick_spell_channels`, `spell_pushback`, `pushback_ms`) with passing tests. The ledger
  should move these from Missing to ported.
- F1 (school lockout) is an UNTRACKED GAP: the Spells partial-port note lists
  `interrupt-cast` among IMPLEMENTED kinds, but `EffectInterruptCast`'s
  `LockOutSpells`/`ProhibitSpellSchool` half is unimplemented and not listed under
  "Missing — owners". The in-code deferral (`world.rs:21087`, "waits on creature cast
  histories") is not reflected in the ledger. Either the note's "interrupt-cast" claim
  should be qualified (cast-removal only, no school lockout) or a tracked task added.
- All provenance tags checked in the slice point at the correct upstream symbols; the
  constants verified against the headers are correct: `AURA_INTERRUPT_FLAG_DAMAGE` 0x2,
  `AURA_INTERRUPT_FLAG_MOVING` 0x8, `AURA_INTERRUPT_FLAG_TURNING` 0x10,
  `AURA_INTERRUPT_FLAG_NON_PERIODIC_DAMAGE` 0x0100_0000,
  `AURA_INTERRUPT_FLAG_DAMAGE_CHANNEL_DURATION` 0x4000, `SMSG_SPELL_DELAYED` 0x01E2,
  `SMSG_CAST_RESULT` 0x0130, GCD category 133 / 1500ms — all match the oracle.

# Out of scope
None (no Eluna/PlayerBot/SOAP/anticheat symbols in the cast slice; the `#[cfg(feature
= "plugins")]` Eluna PLAYER_EVENT_ON_SPELL_CAST / SPELL_EVENT_ON_CAST hooks at
`world.rs:20746-20759` are the documented plugin parity layer, not in scope).

# Coverage
- C++ symbols in slice: `Spell::prepare`/`cast`/`finish`, `CheckCast`, `CheckRange`,
  `CheckPower`, `CheckItems` (reagents/weapon), `Delayed`, `DelayedChannel`,
  `GetNextDelayAtDamageMsTime`, `Unit::InterruptOrDelaySpell`, `Unit::DealDamage`
  (interrupt block), `Unit::IsNonMeleeSpellCasted`, `Unit::InterruptSpell`,
  `EffectInterruptCast`/`LockOutSpells`, `SendSpellStart`, `SendSpellGo`,
  `SendCastResult`, `Player::AddGCD` — 18 symbols; mapped via tags/behavior: 17;
  missing (no Rust counterpart): `LockOutSpells`/`ProhibitSpellSchool` (F1).
- Delegated (wow_world_messages / crates/wire): `SMSG_CAST_RESULT` ok+fail bodies,
  `SMSG_SPELL_START`/`SMSG_SPELL_GO` cast flags — golden test
  `wire::cast_results_match_the_reference_layout` PASSES; SPELL_START/GO flags verified
  by reading against `Spell.cpp:3814-3892` (UNKNOWN2 / UNKNOWN9 / HIDDEN_COMBATLOG / AMMO
  / UNKNOWN7 all match; PERSISTENT_AA omitted — minor, noted).
- Tests run: `cargo test -p world-core --lib pushback` PASS
  (pushback_shrinks_per_hit_and_floors_at_200ms); `gcd_haste_clamp_...` PASS;
  `cargo test -p wire cast_results` PASS.

---

## Fix history (2026-06-21)

HISTORICAL. F1, F3, F4 and F5 were re-verified against today's tree on 2026-08-02 and their evidence
now lives in each finding's own `- Resolution:` bullet with current `file:line`. **F2 deliberately
has no such bullet: the first entry below overstates its own closure and F2 is still OPEN.** F5's
entry also records a constant correction (aura 149, not the 117 this report's F5 body names).

- **Fully-absorbed hit skips channel-break / aura-interrupt** — HALF FIXED `2f16b1b0`, and the
  "channel-break" half of that claim is **not true today** (re-checked 2026-08-02). What landed: the
  AURA-INTERRUPT half. `apply_damage` binds `let landed = damage;` before subtracting the absorb and
  runs `aura_state::interrupt_auras(self, target, interrupt_mask)` under `if landed > 0`
  (`crates/world-core/src/world.rs:38562-38575`), so a wholly-soaked hit does drop Drink/food and
  does add `NON_PERIODIC_DAMAGE` for a direct hit. What did NOT land: the CHANNEL-BREAK half. The
  `channel.interrupt_flags & DAMAGE != 0 → cancel_spell_channel` arm lives at the tail of
  `spell_pushback` (`world.rs:29476-29479`), and `spell_pushback` is called at `world.rs:38627` —
  **after** `if damage == 0 { return absorbed; }` at `world.rs:38614`. Upstream runs the channel
  break inside the same `cleanDamage->takenOrAbsorbedDamage` block as the aura removal
  (Unit.cpp:917-952), ahead of its `if (!damage) return 0;` at :955. So a fully-absorbed hit still
  fails to break a `DAMAGE`-flagged channel. F2's ledger row correctly reads OPEN; its
  `- Suggested fix:` bullet already describes the remaining work.
- **F1 (school lockout / ProhibitSpellSchool)** — FIXED `62527660`. A per-(unit, school) lockout map
  set by INTERRUPT_CAST gates silence-prevention spells of that school in both the player and
  creature-AI cast paths (IsSpellReady's CheckLockout arm).
- **F3 (facing gate)** — FIXED `6b17a0e5`. spell_facing loaded into the store; begin_cast rejects a
  facing-required cast at a target outside the front 180° arc (SPELL_FAILED_UNIT_NOT_INFRONT).
- **F4 (power vs un-modded cost)** — FIXED `63b66e9a`. `plan` now takes the SPELLMOD_COST-reduced cost.
- **F5 (pushback resist aura)** — FIXED `43a7491d`. Added the SPELL_AURA_RESIST_PUSHBACK term — the aura
  is **149**, not the 117 this report guessed (verified against SpellAuraDefines.h:284).
