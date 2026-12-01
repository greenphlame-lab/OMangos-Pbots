---
area: small-aura cluster (160 AOE_AVOIDANCE / 121 EMPATHY / 170 DETECT_AMORE / 159 NO_PVP_CREDIT / 183 MOD_CRITICAL_THREAT)
slice: commits 9688a328 / fc7daa27 / 8ff4eb93 / cc14e79a
cpp_root: ../mangos-classic/src
baseline: main @ f894befd
checked: 2026-06-25
---

# Summary
All five auras in the cluster are faithful. AOE_AVOIDANCE (160) is applied exactly as upstream:
a flat addition to the *victim's miss chance*, gated on `IsAreaOfEffectSpell`, reaching both the
melee/ranged-ability path and the magic path, and never touching white swings or single-target
spells. DETECT_AMORE (170) writes bit 0x01 of byte 1 of PLAYER_FIELD_BYTES2 — which is exactly
`1 << (miscValue-1)` for the sole vanilla carrier 26802 (miscValue=1, verified in DB).
NO_PVP_CREDIT (159) gates honor on the aura kind, behaviorally identical to upstream's spell-id
2479 check because 2479 is the only carrier (verified). MOD_CRITICAL_THREAT (183) is a genuinely
evidenced no-op: its only two carriers (12593 zzOLD, 28746 TBC Plagueheart) are absent from
SkillLineAbility.dbc and Talent.dbc (verified by reading both DBCs) and from every DB caster path.
EMPATHY (121) sets UNIT_DYNFLAG_SPECIALINFO on the beast and rebroadcasts it — which matches
upstream (the dynflag is broadcast to all viewers in C++ too); only the caster-targeted
special-info field push is unmodelled, a documented tooltip-only simplification. No CONFIRMED
divergences.

# Findings
None (no CONFIRMED-DIVERGENCE).

## S1: aura 160 MOD_AOE_AVOIDANCE [VERIFIED-FAITHFUL]
- C++: game/Entities/Unit.cpp:3718-3744 (`Unit::GetMissChance(const SpellEntry*, SpellSchoolMask)`)
  — `if (IsAreaOfEffectSpell(entry)) chance += GetTotalAuraModifier(SPELL_AURA_MOD_AOE_AVOIDANCE);`
  on top of the 4%/5%/weapon base. Consumed by `CalculateEffectiveMissChance` (melee/ranged ability)
  and `CalculateSpellMissChance` (magic). `IsAreaOfEffectSpell` = SpellMgr.h:886, target list
  IsAreaEffectTarget = SpellMgr.h:860 (targets 7,8,15,16,20,24,28,30,31,33,34,37,52,56,61).
- Rust: crates/world-core/src/world.rs:41128-41189 computes `aoe_avoidance` only when
  `spells::is_area_of_effect_spell(spell)`; applies it as `side.bonus_miss` in the melee/ranged arm
  (41145) and as a subtraction from caster hit (raising victim miss) in the magic arm (41175-41177).
  combat.rs:282 adds `side.bonus_miss.max(0.0)` to miss; white swings construct `bonus_miss: 0.0`
  (world.rs:75553). `is_area_of_effect_spell` (spells.rs:2040) + `is_area_effect_target`
  (spells.rs:2031) target list = 7,8,15,16,20,24,28,30,31,33,34,37,52,56,61 — byte-for-byte equal to
  the C++ enum values (SpellTargetDefines.h:31-85, checked individually).
- Verification: miss-chance not damage-cut (confirmed); only AoE spells, not white melee, not
  single-target (confirmed via the gate + bonus_miss defaults). Sole carrier 23198 "Avoidance"
  (aura 160, +25) reachable via pet passive 23647 (effect 36, EffectTriggerSpell 23198) — confirmed
  in vanilla.spell_template.

## S2: aura 121 EMPATHY — the caster-targeted `UF_FLAG_SPECIAL_INFO` push is unmodelled [severity: minor]
- C++: game/Spells/SpellAuras.cpp:4351-4372 (`Aura::HandleAuraEmpathy`) —
  `target->ApplyModUInt32Value(UNIT_DYNAMIC_FLAGS, UNIT_DYNFLAG_SPECIALINFO, apply)` for a
  player or CREATURE_TYPE_BEAST target (the dirty field is broadcast to ALL nearby players in the
  normal update cycle), THEN on apply only, a targeted `BuildValuesUpdateBlockForPlayerWithFlags(...
  UF_FLAG_SPECIAL_INFO ...)` block to the casting player to expose the privileged
  mana/damage/resistance fields. UNIT_DYNFLAG_SPECIALINFO = 0x0010 (SharedDefines.h:1481).
- Rust: crates/world-core/src/world.rs:72244-72270 (`handle_empathy`) + 80929-80941
  (`empathy_dynamic_flags`, SPECIALINFO = 0x10). Sets the bit on a beast holder, multi-hunter
  refcount via "another AURA_EMPATHY still present" keeps it lit, broadcast via
  `broadcast_dynamic_flags`.
- Re-verified 2026-08-02 at `731a9e29`. The stale `world.rs` line numbers above resolve today to
  `handle_empathy` at **world.rs:59721** and `empathy_dynamic_flags` at **world/math.rs:263**, which
  carries three unit tests (`empathy_apply_sets_special_info_bit`, `empathy_remove_clears_bit_when_last`,
  `empathy_remove_keeps_bit_while_another_holds`). The dynflag half is genuinely DONE.
  **What remains, and why this stays OPEN:** upstream's `Aura::HandleAuraEmpathy` does TWO things, and
  the port does one. The second — on apply only, a caster-targeted
  `BuildValuesUpdateBlockForPlayerWithFlags(... UF_FLAG_SPECIAL_INFO ...)` to the inspecting hunter —
  has no port at all. That is a missing code path, not a framing question.
  The `[FLAGGED-NEEDS-JUDGMENT — judged acceptable, trivial]` marker has been REMOVED from the heading.
  Per `docs/porting/M4I_AUDIT.md:121-136`, a "judged acceptable" block written by the same report that
  raised the finding is not a decision; the only permitted skips are that file's "Intentional
  divergences" section, which has exactly one entry and it is about environmental fire damage. The
  impact argument below (that a beast's stat fields are already public, so nothing observable is lost)
  is a REACHABILITY argument — it sets priority, never existence.
  Two ways to close this honestly: port the targeted field push, or get an "Intentional divergences"
  entry written by a maintainer. Not by re-asserting the acceptance here.

Verdict (W6, 2026-08-02): premise CONFIRMED, and the residue is **now ported** — it was
representable after all. `raw::values_update` already serialises an arbitrary
`(field index, value)` values-update body to a single observer, which is exactly the shape of
`BuildValuesUpdateBlockForPlayerWithFlags`. `handle_empathy` (world.rs) now calls a new
`MapState::push_special_info` on apply only.

The field set was taken BY NUMBER from `classic/src/game/Entities/UpdateFields.cpp`, converting the
table's UNIT-block offsets with the port's `OBJECT_END = 6` convention (checked against the two
constants the port already carries: `UNIT_FIELD_FLAGS` 0x28 -> 46, `UNIT_BYTES_0` 0x1E -> 36):
`UF_FLAG_DYNAMIC` gives `UNIT_FIELD_HEALTH` (0x16 -> 28), `UNIT_FIELD_MAXHEALTH` (0x1C -> 34) and
`UNIT_DYNAMIC_FLAGS` (0x8F -> 149); `UF_FLAG_SPECIAL_INFO` gives `UNIT_FIELD_MINDAMAGE` /
`MAXDAMAGE` / `MINOFFHANDDAMAGE` / `MAXOFFHANDDAMAGE` (0x86..0x89 -> 140..143) and the seven
`UNIT_FIELD_RESISTANCES` words (0x9B -> 161..=167). Those five rows are the complete
`UF_FLAG_SPECIAL_INFO` set in 1.12 — no power/mana field carries the flag, despite the tooltip
showing mana (the client reads mana from the public block).

Two deliberate shapes, both narrower than they look:
- The watcher set is derived from the aura book (every player caster of an aura-121 on the holder)
  rather than from the single applying aura, because `aura_side_effects`/`handle_empathy` is not
  given the caster. With one hunter it is identical to upstream; with two it is *more* correct
  (upstream's second Beast Lore also refreshes only its own caster, but the first hunter's view is
  not stale either way since the fields did not change).
- Off-hand damage is sent as `0`: the port models no creature off-hand weapon, which is the value a
  main-hand-only creature carries upstream too.

Pinned by `world::tests::beast_lore_pushes_the_special_info_fields_to_the_inspecting_hunter`
(seen RED before the change, and mutation-checked afterwards by disabling the `if apply` call).

Noted while reading, NOT fixed (out of this finding's scope, and the file is outside the batch's
ownership): `crates/world-core/src/update/object_create.rs:372` puts a creature's
`UNIT_FIELD_MINDAMAGE`/`MAXDAMAGE` in the PUBLIC create block, while upstream marks both
`UF_FLAG_PRIVATE + UF_FLAG_OWNER_ONLY + UF_FLAG_SPECIAL_INFO` — i.e. every observer already sees a
creature's weapon damage without Beast Lore. That is a separate (pre-existing) divergence and
deserves its own finding.

- Original judgment text, retained for the record: the prompt's framing ("the bit is broadcast to ALL viewers not only the inspecting
  hunter") is NOT a divergence — upstream's `ApplyModUInt32Value` marks the public dynflag field
  dirty, so the bit reaches every viewer in C++ as well. Other viewers see the flag but lack the
  privileged fields, so nothing leaks. The only unmodelled piece is the caster-targeted
  UF_FLAG_SPECIAL_INFO field push; for a beast holder the stat fields the tooltip reads are already
  in the creature's public block (per the in-code note). This is a client-tooltip nicety, not a
  gameplay behavior. Accepted faithful-lite, severity trivial. Minor note: the player-holder branch
  is an early-return no-op (creature-scoped path), but Beast Lore 1462 can only target beasts, so it
  is unreachable.
- Resolution: FIXED — the residue turned out to be REPRESENTABLE after all, contrary to the earlier
  note. `raw::values_update` is exactly the shape of `BuildValuesUpdateBlockForPlayerWithFlags`, so the
  caster-targeted `UF_FLAG_SPECIAL_INFO` push now lands. The field set was taken BY NUMBER from
  `UpdateFields.cpp` using the port's `OBJECT_END = 6` convention, validated against two known
  anchors (`UNIT_FIELD_FLAGS` 0x28 -> 46, `UNIT_BYTES_0` 0x1E -> 36). RED confirmed and
  mutation-checked.
  The dynflag half was already done (`handle_empathy`, `empathy_dynamic_flags`, three tests), so this
  closes the finding rather than the whole aura.
- Noted, not fixed, outside ownership: `update/object_create.rs:372` puts creature min/max damage in
  the PUBLIC create block, where upstream marks those fields
  `UF_FLAG_PRIVATE + OWNER_ONLY + SPECIAL_INFO`. Pre-existing and deserves its own finding.

## S6: `push_special_info` writes five wrong update-field indices [severity: major]
Filed 2026-08-02 while landing `S2`. Same function neighbourhood, different defect, and this one is a
live player-facing bug rather than a missing feature.
- C++: the Beast Lore targeted block sends the privileged fields at their real indices.
- Rust: `crates/world-core/src/world.rs:60598` `push_special_info` builds its constants by ADDING
  `OBJECT_END` to values that already include it, so five indices are each 6 too high:
  health `28` should be **22**, maxhealth `34` should be **28**, dynflags `149` should be **143**,
  mindamage `140` should be **134**, resistances `161` should be **155**.
- Difference: a hunter casting Beast Lore does not see the beast's stats — he rewrites the target's
  maxhealth, level and training-point words **on his own client**. Wrong data written to the wrong
  fields, visible immediately, on a spell whose entire purpose is to display them.
- Evidence, cross-checked both directions: `UpdateFields.h` is expressed as `rel + OBJECT_END` while
  `UpdateFields.cpp`'s table is absolute, and the rest of this port consistently uses the absolute
  form — `UNIT_FIELD_FLAGS` 46, `UNIT_FIELD_LEVEL` 34, `UNIT_FIELD_HEALTH` 22. So the five constants
  here are the outliers, not the convention.
- Reachability: Beast Lore 1462 is known by 253 characters (the same population as
  `DISPATCH_COVERAGE_AURAS#F47`).
- Suggested fix: drop the double `OBJECT_END` addition at all five sites and pin them by number against
  `UpdateFields.cpp`, the way the `S2` field set was validated.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: FIXED — all five constants repinned by number. `UpdateFields.h` states every unit field
  as `<rel> + OBJECT_END(6)` while `UpdateFields.cpp`'s flag table states the same rows ABSOLUTELY;
  `push_special_info` read the `.cpp` values and added 6 again. Verified each: HEALTH `0x10+6=22`,
  MAXHEALTH `0x16+6=28`, DYNAMIC_FLAGS `0x89+6=143`, MINDAMAGE `0x80+6=134`, RESISTANCES `0x95+6=155`
  — and `UNIT_FIELD_LEVEL = 0x1C+6 = 34`, which is the word the bogus MAXHEALTH index was writing into.
  The new test decodes the raw `SMSG_UPDATE_OBJECT` mask back to `(index, value)` pairs and asserts
  every index AND that nothing lands on 34/140/149/167.
  RED: `UNIT_FIELD_HEALTH is 22, not 28`, with the full decoded pair list in the failure message.

## S3: aura 170 DETECT_AMORE [VERIFIED-FAITHFUL]
- C++: game/Spells/SpellAuras.cpp:2719-2725 (`Aura::HandleDetectAmore`) —
  `GetTarget()->ApplyModByteFlag(PLAYER_FIELD_BYTES2, 1, 1 << (GetMiscValue() - 1), apply)` for a
  player target. (The Player.h:402-405 PLAYER_FIELD_BYTE2_DETECT_AMORE_* enum values 0x02..0x10 are
  legacy/"maybe not relected to" comments; the live bit is the shift.)
- Rust: crates/world-core/src/world.rs:80747-80758 (`player_bytes2_word`) + refresh at 71597-71611.
  DETECT_AMORE_BIT = `0x01 << 8` (bit 0 of byte 1).
- Verification: sole vanilla carrier 26802 "Detect Amore" has EffectMiscValue1 = 1
  (vanilla.spell_template), so upstream sets `1 << (1-1)` = 0x01 in byte 1 — exactly the Rust value.
  Byte index (1) and stealth coexistence (0x20<<8) match `SetByteFlag(PLAYER_FIELD_BYTES2, 1, ...)`.
- Resolution: NEVER A DIVERGENCE — the port is faithful and this section's `[VERIFIED-FAITHFUL]` verdict stands. `Aura::HandleDetectAmore` is `GetTarget()->ApplyModByteFlag(PLAYER_FIELD_BYTES2, 1, 1 << (GetMiscValue() - 1), apply)` for a player target, and the sole vanilla carrier 26802 "Detect Amore" has `EffectMiscValue1 = 1`, so upstream sets `1 << 0 = 0x01` in byte 1 — exactly `DETECT_AMORE_BIT = 0x01 << 8` in `player_bytes2_word` (`crates/world-core/src/world/math.rs`), byte index and stealth-bit coexistence included. NOTE — a corpus defect, not a finding: this report carries TWO sections headed `## S3:`, and the ledger row `DELTA_aoe_avoid_small_auras#S3` takes its TITLE from this one while its EVIDENCE describes the other (`push_special_info` writing five wrong update-field indices), which already carries its own `- Resolution:`. That other S3 was re-verified independently on 2026-08-03 and HOLDS: `push_special_info` in `crates/world-core/src/world.rs` carries `UNIT_FIELD_HEALTH = 22`, `UNIT_FIELD_MAXHEALTH = 28`, `UNIT_DYNAMIC_FLAGS = 143`, `UNIT_FIELD_MINDAMAGE = 134` and `UNIT_FIELD_RESISTANCES = 155`, each equal to `<rel> + OBJECT_END(6)` in `Entities/UpdateFields.h` (0x10, 0x16, 0x89, 0x80, 0x95 — lines 76/82/131/122/143) and to the absolute values `Entities/UpdateFields.cpp` states for the `UF_FLAG_SPECIAL_INFO` rows (0x86 MINDAMAGE, 0x9B RESISTANCES); `UNIT_FIELD_LEVEL = 0x1C + 6 = 34` is confirmed to be the word the old bogus MAXHEALTH index was overwriting, and the seven resistance words land on 155..=161. `beast_lore_pushes_the_special_info_fields_to_the_inspecting_hunter` is green (`cargo nextest run -p world-core` 2026-08-03).

## S4: aura 159 NO_PVP_CREDIT [VERIFIED-FAITHFUL]
- C++: game/Entities/Player.cpp:6699 (`Player::RewardHonor`) —
  `if (uVictim->GetAura(2479, EFFECT_INDEX_0)) return false;` (checks the Honorless Target spell id).
- Rust: crates/world-core/src/world.rs:62700 (`award_honorable_kill`) —
  `if self.auras.has_kind(victim, auras::AURA_NO_PVP_CREDIT) { return; }`.
- Verification: spell 2479 is the ONLY carrier of aura 159 (vanilla.spell_template), and it carries
  aura 159 on effect index 0, so gating on aura kind 159 is observably identical to the upstream
  spell-id-2479 / EFFECT_INDEX_0 check. (See Ledger note: the in-code comment claims this "matches
  Player::RewardHonor" by aura type; the local oracle actually matches by spell id — equivalent
  here, but the comment slightly mis-states the upstream mechanism.)

## S5: aura 183 MOD_CRITICAL_THREAT [VERIFIED-FAITHFUL no-op]
- C++: game/Spells/SpellAuras.cpp:244 — handler is `HandleNoImmediateEffect`, commented
  "only used in 28746, implemented in ThreatCalcHelper::CalcThreat".
- Rust: crates/world-core/src/auras.rs:67-82 — documented no-op constant only; no apply/proc/threat
  wiring.
- Verification (done independently): the only two carriers of aura 183 are 12593 "zzOLDArcane
  Subtlety" and 28746 "Plagueheart" (vanilla.spell_template). Read SkillLineAbility.dbc (5072 rows)
  and Talent.dbc (432 rows) directly — NEITHER 12593 nor 28746 appears in either; also absent from
  spell_learn_spell, npc_trainer, spell_chain, and item_template. Genuinely unreachable as a player
  ability, so the no-op is faithful 1.12 disposition.

# Acknowledged divergences
- EMPATHY (S2) caster-targeted special-info field push: documented "Accepted faithful-lite" in
  world.rs:72236-72242. Confirmed harmless (dynflag itself is broadcast in C++ too).

# Deferred (tracked)
None.

# Ledger & tag discrepancies
- world.rs:62696-62699 (`award_honorable_kill`): comment says gating on the aura type "matches
  Player::RewardHonor"; the pinned oracle (Player.cpp:6699) checks `GetAura(2479, EFFECT_INDEX_0)`
  by spell id, not aura type. Behaviorally equivalent (2479 is the sole aura-159 carrier), but the
  comment overstates the literal upstream mechanism. Doc-only nit.
- auras.rs:80 cites "SpellAuraDefines.h:318" and 170/160 cite ":295/:294" line numbers — not
  re-verified against the local header path; values themselves are correct.

# Out of scope
None.

# Coverage
- C++ symbols in slice: 5 (auras 160/121/170/159/183) + helpers (IsAreaOfEffectSpell,
  IsAreaEffectTarget, GetMissChance, RewardHonor). All mapped via code + provenance comments; 0
  missing.
- Constants opened & value-checked in CPP_ROOT: UNIT_DYNFLAG_SPECIALINFO=0x0010 (SharedDefines.h
  :1481, matches Rust 0x10); AoE target enum 7..61 (SpellTargetDefines.h, matches Rust list);
  detect-amore bit = 1<<(miscValue-1)=0x01 for misc=1 (SpellAuras.cpp:2723 + DB miscvalue).
- DBC/DB verification: SkillLineAbility.dbc + Talent.dbc read directly for 12593/28746 absence;
  spell_template queried for all five aura carriers + misc values + 23647 trigger chain.
- Delegated (wow_srp/gtker): none.
- Tests run: none executed (read-only audit). Existing unit tests: auras.rs:1353-1364 (AOE
  modifier_total), 1329-1348 (NO_PVP_CREDIT), world.rs:81006-81036 (empathy SPECIALINFO).
