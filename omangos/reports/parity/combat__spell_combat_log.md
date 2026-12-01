---
area: combat
slice: spell combat-log packets (SMSG_SPELLNONMELEEDAMAGELOG / SPELLLOGMISS / PERIODICAURALOG / SPELLHEALLOG / SPELLENERGIZELOG / SPELLORDAMAGE_IMMUNE)
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (deep-check majors batch 1, 2026-10-20)
checked: 2026-06-16
---

# Summary
The direct-cast logs (SMSG_SPELLNONMELEEDAMAGELOG for school damage, SMSG_SPELLHEALLOG,
SMSG_SPELLENERGIZELOG) are faithfully built and emitted with correct wire byte layouts,
correct opcode numbers, and correct crit flags. Miss/Resist/Immune feedback reaches the
client through both the SMSG_SPELL_GO miss-target list and SMSG_SPELLLOGMISS, matching the
C++ feedback mechanism, and SMSG_SPELLLOGMISS's wire layout is byte-correct. Two real
divergences exist: (F1, major) periodic ticks (DoT/HoT/energize/leech) never emit
SMSG_PERIODICAURALOG — DoTs are mis-reported through SMSG_SPELLNONMELEEDAMAGELOG and HoT /
periodic-energize ticks emit no combat-log line at all; (F2, minor) the weapon-damage
(melee-ability) branch of the non-melee damage log is built before absorb is applied, so it
reports absorbed_damage=0 and the pre-absorb amount against shielded targets.

# Findings

## F1: Periodic ticks never send SMSG_PERIODICAURALOG [severity: major]
- C++: src/game/Spells/SpellAuras.cpp:4494 `Aura::PeriodicTick` — every periodic tick calls
  `target->SendPeriodicAuraLog(&pInfo)` (SMSG_PERIODICAURALOG, opcode 0x24E):
  PERIODIC_DAMAGE/DAMAGE_PERCENT at :4577-4578, PERIODIC_LEECH at :4638-area,
  PERIODIC_HEAL/OBS_MOD_HEALTH at :4726-4727, PERIODIC_MANA_LEECH at :4797-4798,
  OBS_MOD_MANA/PERIODIC_ENERGIZE at :4841-4842 and :4883-4884. The packet body is built in
  src/game/Entities/Unit.cpp:5926 `Unit::SendPeriodicAuraLog`.
- Rust: crates/world-core/src/world.rs:17456 `process_auras` / `due_ticks` loop. There is
  no SMSG_PERIODICAURALOG anywhere in the workspace (grep for `PERIODICAURALOG` /
  `periodic_aura` returns zero hits in crates/; the typed message
  `wow_world_messages::vanilla::SMSG_PERIODICAURALOG` is never constructed).
  - PERIODIC_DAMAGE (world.rs:17491-17511) instead emits SMSG_SPELLNONMELEEDAMAGELOG via
    `update::spell_damage_log` with `periodic_log: false` (update.rs:2280). C++ does NOT
    send the non-melee log for DoTs; it sends SMSG_PERIODICAURALOG. Wrong opcode and wrong
    record shape for every DoT tick.
  - PERIODIC_HEAL / MOD_REGEN (world.rs:17514-17524) emits only a health-field broadcast —
    no combat-log packet at all.
  - PERIODIC_ENERGIZE (world.rs:17469-17489) and MOD_POWER_REGEN (world.rs:17526+) emit only
    a power-field update — no SMSG_PERIODICAURALOG.
  - PERIODIC_MANA_LEECH (const declared at world.rs:17463) has no handler emitting a log.
- Difference: Concrete case — cast Corruption (spell 172) or Immolate's DoT on a target. C++
  shows a recurring periodic combat-log line ("X suffers N Shadow damage from your
  Corruption") every tick via SMSG_PERIODICAURALOG. The Rust port shows a one-off non-melee
  damage line styled like a direct nuke (periodic_log=0), which renders with the wrong combat
  log wording. Renew (HoT) and Evocation/periodic-energize ticks produce NO combat-log line in
  the Rust port where C++ produces one per tick. The damage/heal/power values themselves are
  applied correctly; only the client-facing log packet is wrong or absent.
- Suggested fix: Build `SMSG_PERIODICAURALOG` in update.rs (target packed, caster packed,
  spell, count=1, one AuraLog record whose variant matches the aura type per Unit.cpp:5937-5963)
  and emit it from each periodic branch in `process_auras`; drop the spell_damage_log call on
  the DoT branch.
- Resolution: no periodic tick sent `SMSG_PERIODICAURALOG` (0x024E) at all - DoTs went out on the direct-cast non-melee log and HoT/energize ticks sent no combat-log packet. All five upstream `SendPeriodicAuraLog` call sites (SpellAuras.cpp:4578/4727/4798/4842/4884, enumerated by `rg 'SendPeriodicAuraLog' src/` on the oracle 2026-08-03) now have a counterpart: PERIODIC_DAMAGE and PERIODIC_DAMAGE_PERCENT through `tick_periodic_damage` (hand-rolled `update::periodic_damage_log_body`, because the typed vanilla model writes the school as one byte where the 1.12.1 client reads a u32), PERIODIC_HEAL / OBS_MOD_HEALTH in `crates/world-core/src/world/aura_state.rs`, PERIODIC_MANA_LEECH in `mana_leech_tick`, and PERIODIC_ENERGIZE and OBS_MOD_MANA through `tick_periodic_energize` - all via `update::periodic_aura_log` in `crates/world-core/src/update/combat_wire.rs`. PERIODIC_LEECH correctly stays off that opcode (upstream's leech arm is not one of the five sites and uses the non-melee log with `isPeriodic = true`). The three residual `mana_leech_tick` defects the ledger row listed are also closed: it takes a `caster` parameter and credits `gain_amount = drained x EffectMultipleValue` back to the caster's pool with `gain x 0.5` threat sized on what actually landed, it drains creature holders as well as players (`mana_leech_drain` matches `Entity::Creature` through `creature_power_kind`), and it enforces the `m_miscvalue < 0 || >= MAX_POWERS` and `GetPowerType() != power` guards. Pinned by `mana_leech_drains_a_creature_holders_pool`, `mana_leech_honours_the_effect_misc_value`, `mana_leech_gain_follows_the_effect_multiplier`, `mana_leech_caps_the_drain_at_the_holders_remaining_pool`, `mana_leech_takes_nothing_from_a_dead_or_manaless_holder` (`cargo nextest run -p world-core --run-ignored all -E 'test(/mana_leech/)'` green 2026-08-03).
- Reopened: DEEP_W0b 2026-10-19 — An OBS_MOD_MANA (21) tick (Drink 24355, Food 24707, etc.) sends SMSG_PERIODICAURALOG with aura id 24 (PERIODIC_ENERGIZE) instead of 21. The payload layout is the same for both, so this is a wrong wire field and not a missing packet. Whether the client displays it any differently is unmeasured. The 'player-only' and 'amount==0' sub-claims have almost no reach: a creature with an OBS_MOD_MANA aura is rare, and a zero amount needs max mana × pct < 100. Proof: `reports/parity/deep_proofs/w0/combat__spell_combat_log_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): tick_periodic_energize takes the aura type, so OBS_MOD_MANA logs 21. It now reaches creature holders and logs 0-amount ticks. It runs the misc/MAX_POWERS and GetMaxPower==0 breaks, credits cross-pool for players, and runs threatAssist on the gain. Test: world-core world::aura_state::tests::{an_obs_mod_mana_tick_logs_aura_id_21, a_drinking_creature_regains_mana} (RED before, GREEN after).

## F2: weapon-damage spell log built before absorb, reports absorbed_damage=0 [severity: minor]
- C++: src/game/Entities/Unit.cpp:5908 `SendSpellNonMeleeDamageLog(...)` and the cast path
  compute CalculateDamageAbsorbAndResist first, then log `damage` net of absorb with the
  `absorb` field populated (Unit.cpp:5912-5917).
- Rust: crates/world-core/src/world.rs:16761-16784 — the weapon_damage branch builds
  `update::spell_damage_log(..., resisted=0, absorbed=0)` and broadcasts it (line 16776)
  BEFORE calling `apply_damage` (line 16777), discarding the absorbed amount that
  `apply_damage` returns. The school_damage branch immediately below (world.rs:16853-16863)
  does it correctly: it calls apply_damage first and logs `damage - absorbed` with the
  absorbed field set.
- Difference: A melee-ability spell (e.g. Sinister Strike 1752, Mortal Strike 12294) landing
  on a target with an active absorb shield (Power Word: Shield 17, Ice Barrier) reports the
  full pre-absorb number with absorbed_damage=0; the victim's health drops by less. The
  client combat log shows a damage number larger than the HP actually lost and omits the
  "(N absorbed)" suffix. Magic-damage spells are unaffected.
- Suggested fix: Mirror the school_damage branch — capture the `apply_damage` return and
  build the log after, with `damage - absorbed` and `absorbed` populated.
- Resolution: the weapon-damage branch built and broadcast its log before `apply_damage`, so it reported the pre-absorb number with `absorbed_damage = 0`. Reordered inside `land_spell` (`crates/world-core/src/world.rs`): `let absorbed = self.apply_damage(target, outcome.weapon_damage, caster, DamageKind::Direct, 1 << spell.school, now);` runs first and `update::spell_damage_log(caster, target, spell_id, outcome.weapon_damage - absorbed, school, 0, absorbed, false)` is built after, so the log carries net damage with the absorb field populated - the same order as the school_damage branch it was compared against, and as `Unit::SendSpellNonMeleeDamageLog` (Unit.cpp:5908-5917), which logs after `CalculateDamageAbsorbAndResist`. Sinister Strike / Mortal Strike into PW:Shield or Ice Barrier now report the post-absorb number with the "(N absorbed)" suffix. No test names this branch; the surrounding absorb accounting is pinned by `a_vetoed_hit_is_reported_as_absorbed` and `a_fully_absorbed_hit_still_breaks_a_damage_flagged_channel` (`cargo nextest run -p world-core --run-ignored all` green 2026-08-03).

# Acknowledged divergences
- SMSG_SPELLNONMELEEDAMAGELOG, SMSG_SPELLHEALLOG, SMSG_SPELLENERGIZELOG: direct-cast forms
  build with byte layouts matching C++ (`data << ...` order in Unit.cpp:5860-5905,
  7201-7221) and the gtker typed structs; crit flags set correctly (heal crit at
  world.rs:16895; damage crit via hit_flag 0x02 at world.rs:16724/16774/16862). The crate's
  `HitInfo::AffectsVictim` serializes to 0x2 (wow_world_base hit_info_vanilla_tbc.rs:53),
  equal to C++ `SPELL_HIT_TYPE_CRIT = 0x02` — wire value correct despite the crate's melee-
  flavored enum name; the divergence is documented in code at world.rs:38699.
- SMSG_SPELLLOGMISS wire layout (full Guid caster, u8 unknown1, u32 count, SpellLogMiss
  records) matches Unit.cpp:5968-5980; emitted at world.rs:17061 and 18859.
- Miss/Resist/Immune client feedback: C++ surfaces the main floating text through the
  SMSG_SPELL_GO miss-target list (Spell.cpp WriteSpellGoTargets) plus SendSpellMiss in
  specific paths. The Rust port populates both the SPELL_GO miss list (update::spell_go_multi,
  update.rs:1949/1978) and SMSG_SPELLLOGMISS (world.rs:17061) — behavior preserved.
  IMMUNE2 is classified into the SPELL_GO miss list (world.rs:18736), matching C++ routing
  immune targets into the miss list rather than a damage line.

# Deferred (tracked)
None. KNOWN scopes out the resist MATH, absorb pools, and CalcAbsorbResist (audited/fixed in
earlier batches) and the cast pipeline + melee swing log; this audit covered only log-packet
emission and fields, where the gaps above are not listed in KNOWN.

# Ledger & tag discrepancies
- F1 is an untracked gap: the Spells/auras + Combat partial-port note does not mention that
  SMSG_PERIODICAURALOG is unimplemented. The opcode/typed message exists in the dependency
  (wow_world_messages SMSG_PERIODICAURALOG = 0x024E) but has zero call sites in the workspace.
- update.rs:2275 tags spell_damage_log's `damage` semantics to
  `Unit::SendSpellNonMeleeDamageLog`; that tag is accurate for the direct-cast school path but
  the function is reused for DoT ticks (world.rs:17502) where C++ uses a different emitter
  (SendPeriodicAuraLog) — the reuse, not the tag, is the defect (see F1).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: 7 emitters — SendSpellNonMeleeDamageLog (both overloads),
  SendPeriodicAuraLog, SendSpellMiss, SendSpellOrDamageImmune, SendHealSpellLog,
  SendEnergizeSpellLog. Mapped via Rust counterparts: 5 (damage log, heal log, energize log,
  spell-log-miss, and the SPELL_GO miss list standing in for immune). Missing emission:
  SendPeriodicAuraLog (SMSG_PERIODICAURALOG) — F1.
- Opcode numbers verified against Opcodes.h: SMSG_SPELLHEALLOG 0x150, SMSG_SPELLENERGIZELOG
  0x151, SMSG_SPELLLOGMISS 0x24B, SMSG_PERIODICAURALOG 0x24E, SMSG_SPELLNONMELEEDAMAGELOG
  0x250 — all match the gtker typed-crate OPCODE constants.
- Delegated (gtker wow_world_messages): SMSG_SPELLNONMELEEDAMAGELOG, SMSG_SPELLHEALLOG,
  SMSG_SPELLENERGIZELOG, SMSG_SPELLLOGMISS, SMSG_PERIODICAURALOG — struct field order verified
  against C++ `data << ...` order; all consistent. Golden byte tests: not located for these
  opcodes in this pass (the message read/write round-trips are covered inside the crate's own
  tests); a workspace golden test pinning the DoT PERIODICAURALOG layout should accompany the
  F1 fix.
- Tests run: none (read-only audit; no TEST_CMD supplied).
