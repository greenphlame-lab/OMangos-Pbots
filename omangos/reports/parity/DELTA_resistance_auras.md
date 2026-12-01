---
area: game/Spells + game/Object — Resistance aura aggregation (aura 143 vs 22)
slice: Aura::HandleAuraModResistanceExclusive (143) / HandleAuraModResistance (22) and their feed into paperdoll (refresh_aura_modifiers) + combat (victim_resistance)
cpp_root: ../mangos-classic/src
baseline: commit 9688a328
checked: 2026-06-25
status: PARITY (VERIFIED-FAITHFUL) — 0 confirmed divergences; 2 pre-existing judgment notes (not in the 143 delta)
---

# Summary
The new `SPELL_AURA_MOD_RESISTANCE_EXCLUSIVE` (143) handling is a faithful port of
`Aura::HandleAuraModResistanceExclusive`. The Rust `resistance_exclusive_masked` returns
`max(positive amounts) + min(negative amounts)` per school across all 143 auras, which is
exactly the steady state the C++ `bonusMax`/`malusMax` delta-application converges to. It is
combined ADDITIVELY (never double-counted) with the `MOD_RESISTANCE` (22) pool in BOTH the
paperdoll path (`refresh_aura_modifiers`) and the combat-mitigation path (`victim_resistance`),
using the identical masked aggregation in each. The misc value is correctly treated as a SCHOOL
MASK (bitwise), the physical/armor bit (0) is correctly excluded from magic resistance and
routed to armor via aura 22, negative resistance debuffs (Curse of Elements/Shadow) correctly
use the additive aura-22 pool, and cross-school bleed is prevented. A unit test pins the best-of
semantics. DBC ground truth confirms every spell's aura/misc assignment.

# Findings
(none — no confirmed divergence in the resistance-143 slice)

## N1: Combat path ignores player gear/base resistance [severity: minor, FLAGGED-NEEDS-JUDGMENT, PRE-EXISTING]
- C++: Unit.cpp `Unit::GetResistance` returns `UNIT_FIELD_RESISTANCES[school]`, which for a
  PLAYER includes worn gear + enchants + buffs (all folded by HandleStatModifier).
- Rust: world.rs:40960 `victim_resistance` — `base = match target { Creature => creature.resistance(school), _ => 0 }`.
  For a player victim, gear/base resistance is dropped; only aura-22 and aura-143 contributions count.
- Difference: a player taking a magic hit has their gear resistance ignored in mitigation
  (their MotW/totem 143 resistance IS counted, their resistance gear is not). PvE players are
  rarely the magic-spell victim, so the practical impact is small.
- This is orthogonal to the 143 work (gear-resistance-in-combat for players predates it). Not a
  143 divergence.
- Resolution: FIXED — re-verified 2026-08-03 (world.rs line numbers have drifted ~2,660 lines
  from the ledger's). `victim_resistance` is at crates/world-core/src/world.rs:31135 and its player
  arm (:31143-31152) reads
  `usize::from(school).checked_sub(1).and_then(|index| player.equipped_resistances().get(index)
  .copied()).unwrap_or(0)`, fed as the `gear` (BASE_VALUE) argument to `school_resistance_value` at
  :31190 (helper at crates/world-core/src/world/spell_math.rs:435,
  `equipped_resistances` at crates/world-core/src/entities.rs:616).
  THE `school - 1` INDEX ARITHMETIC WAS CHECKED BY NUMBER rather than eyeballed, because an
  off-by-one here is silent: SharedDefines.h:161-167 gives `SPELL_SCHOOL_NORMAL = 0` (commented
  "Physical, Armor") through `SPELL_SCHOOL_ARCANE = 6`; Unit.h:281 declares `UNIT_MOD_ARMOR` as
  "accessed by index values of SpellSchools enum" with `UNIT_MOD_RESISTANCE_START = UNIT_MOD_ARMOR`
  (Unit.h:297); and `Player::UpdateResistances` (StatSystem.cpp:125-133) guards
  `if (school > SPELL_SCHOOL_NORMAL) ... else UpdateArmor();`. `equipped_resistances()` returns
  `[u32; 6]` = holy..arcane, so index 0 is holy = school 1, and school 0 falls to
  `checked_sub(1) == None -> 0`, which is correct because armor is `victim_armor`'s job.
  Upstream chain confirmed present as cited: Player.cpp:7189-7204 `_ApplyItemBonuses` doing
  `HandleStatModifier(UNIT_MOD_RESISTANCE_{HOLY..ARCANE}, BASE_VALUE, ...)`, and Unit.cpp:9403
  `GetTotalResistanceValue` with the `((base_value * base_pct) + total_value) * total_pct` chain,
  mirrored in `resistance_chain` (spell_math.rs:325-345). Test
  `worn_resistance_gear_counts_against_a_spell` (spell_math.rs:2517) green 2026-08-03.
  RESIDUAL — real, still present, and STILL NOT FILED anywhere, so it is recorded here rather than
  lost: `equipped_resistances` (entities.rs:616-629) does
  `*acc += u32::from(*add.0) + u32::from(add.1);`, summing item resistance and enchant resistance
  into one number that lands in BASE_VALUE. Upstream splits them — Player.cpp:7189+ puts the item
  proto value in BASE_VALUE, while Player.cpp:11462-11464
  (`case ITEM_ENCHANTMENT_TYPE_RESISTANCE: HandleStatModifier(UnitMods(UNIT_MOD_RESISTANCE_START +
  enchant_spell_id), TOTAL_VALUE, ...)`) puts the enchant in TOTAL_VALUE. The two differ only under
  an aura-142 BASE_PCT (the 25177-family Weakness debuffs). A search of the corpus finds it only as
  prose in reports/parity/TRIAGE_combat_aura_batch.md:69-70 and :436-437 and as the "file separately"
  note on this row — there is NO independent ledger row for it, and
  `entities__Player_item_bonuses#F4` is a different issue (the arg-0/armor enchant path). The
  file-separately action item is outstanding.

## N2: Combat path omits MOD_RESISTANCE_PCT (aura 101) [severity: minor, FLAGGED-NEEDS-JUDGMENT, PRE-EXISTING]
- C++: GetResistance reflects the TOTAL_PCT slot, so a `SPELL_AURA_MOD_RESISTANCE_PCT` aura
  scales the value used in combat mitigation.
- Rust: `victim_resistance` (world.rs:40960) applies only flat additions (22 + 143 + penetration);
  the paperdoll path (world.rs:38323) DOES apply the pct product. Aura 101 is essentially unused
  in vanilla classic, so impact is negligible. Not a 143 divergence.
- Resolution: FIXED — re-verified 2026-08-03 (line numbers drifted ~2,660). `const
  MOD_RESISTANCE_PCT: u32 = 101;` is at crates/world-core/src/world.rs:31137 and is consumed at
  :31176-31180: `let total_pct = total_pct_product(masked_amounts(self.sim.aura.book.of(target),
  MOD_RESISTANCE_PCT, 1 << school));`, feeding `school_resistance_value`
  (crates/world-core/src/world/spell_math.rs:435) -> `resistance_chain` (:325), whose early return
  `if total_pct <= 0.0 { return 0; }` is at :326-328.
  THE AURA NUMBER WAS CHECKED AGAINST THE DEFINITION, not from memory: SpellAuraDefines.h:236 is
  `SPELL_AURA_MOD_RESISTANCE_PCT = 101,` and the handler table entry SpellAuras.cpp:162 is
  `&Aura::HandleModResistancePercent, // 101 SPELL_AURA_MOD_RESISTANCE_PCT` (body at :3388). The
  upstream chain matches exactly — Unit.cpp:9403 `GetTotalResistanceValue`, with
  `if (m_auraModifiersGroup[unitMod][TOTAL_PCT] <= 0.0f) return 0.0f;` at :9407-9408 and the closing
  `value *= m_auraModifiersGroup[unitMod][TOTAL_PCT];` at :9418; both cited line numbers are exact.
  Reachability RE-MEASURED on the live DB 2026-08-03, both figures confirmed:
  `select count(*) from vanilla.spell_template where effectapplyauraname1=101 or
  effectapplyauraname2=101 or effectapplyauraname3=101` -> **42**; and spell 15007 (Resurrection
  Sickness, applied on every death) carries aura 101 in effect 3 with basepoints -76 -> amount -75
  and misc 127 (all schools + armor), exactly as recorded.
  Test `worn_resistance_gear_counts_against_a_spell` (spell_math.rs:2517) covers the TOTAL_PCT slot
  at :2523 (`assert_eq!(school_resistance_value(0, 200, 1.0, 0, 1.99, 0), 398);`); green 2026-08-03.
  Caveat stated rather than glossed: that is a helper-level test — no integration test drives aura
  101 through `victim_resistance`, consistent with the note on N1.

# Acknowledged divergences / idiom translations checked and fine
- Best-of steady state vs C++ incremental delta application: `resistance_exclusive_masked`
  (auras.rs:860) recomputes max-positive + min-negative from scratch on every refresh, which
  equals the C++ steady state after all apply/remove deltas. bonusMax/malusMax both seed at 0
  in C++; Rust seeds bonus/malus at 0 — identical (all-negative schools yield bonus=0).
- Aura 143 and aura 22 are summed, not double-counted: 143 filters `k==143`, 22 filters `k==22`;
  the paperdoll (world.rs:38317-38322) and combat (world.rs:40969-40972) both add the two
  disjoint pools. Confirmed no overlap.
- Misc value is a school MASK: both `modifier_total_masked` (auras.rs:843, bitwise `& bit`) and
  `resistance_exclusive_masked` (auras.rs:865, bitwise `unsigned_abs() & bit`) treat misc as a
  bitmask, with `-1`/`m<0` as the all-schools sentinel — matches the C++ `misc & (1<<i)` loop.
- Physical/armor (bit 0) excluded from magic resist: paperdoll uses `1<<(i+1)` (schools 1..6
  only, world.rs:38313); combat uses `1<<school` with `school>=2` gated by `magic_resist_percent`
  (`spell.school <= 1` returns 0, world.rs:41020). MotW's armor (aura 22, misc=1) is routed to
  `victim_armor` via `modifier_total(victim,22,1)` (world.rs:76030), never into the magic array.
- Negative debuffs via additive aura 22: Curse of the Elements (1490) and Curse of Shadow
  (17937) carry their resistance reduction on aura 22 (NOT 143) per DBC, so they stack additively
  through `modifier_total_masked`, with negative amounts handled by `add_mod`'s saturating_sub.
- Unit test `resistance_exclusive_takes_the_best_bonus_and_worst_malus_per_school`
  (auras.rs:1422) pins +60/+40 buffs + −30 debuff → +30, cross-school isolation, and the −1
  all-school mask.

# DBC verification (data/dbc/Spell.dbc, WDBC 173 fields)
- 9885 Mark of the Wild: eff(6,6,6) aura(22,29,143) misc(1,-1,126) — aura 22/misc 1 = ARMOR,
  aura 143/misc 126 = all six magic schools (bits 1..6, physical bit 0 excluded). CONFIRMED.
- 8182 Frost Resistance Totem: aura 143, misc 16 (bit 4 = frost). CONFIRMED.
- 8185 Fire Resistance Totem: aura 143, misc 4 (bit 2 = fire). CONFIRMED.
- 19888 Frost Resistance Aura (paladin): aura 143, misc 16 (frost). CONFIRMED.
- 3487 resist potion/elixir: aura 143, misc 126 (all magic). CONFIRMED.
- 1490 Curse of the Elements: aura 22, misc 20 (fire+frost) — additive, NOT 143. CONFIRMED.
- 17937 Curse of Shadow: aura 22, misc 96 (shadow+arcane) — additive, NOT 143. CONFIRMED.

# Theoretical-only note
C++ `HandleAuraModResistanceExclusive` loops schools 0..6 inclusive, so a 143 aura with bit 0
set would modify ARMOR. The Rust 143 helper is only ever called with magic-school bits
(`1<<(i+1)`, `1<<school>=2`), so a bit-0 143 aura would not touch armor. No vanilla 143 aura
sets bit 0 (totems=16/4, MotW potion=126), so this is unreachable in practice — not a finding.

# Ledger & tag discrepancies
None. Provenance comments at auras.rs:858 and world.rs:38312/40959/40967 point at the correct
upstream symbols, and the constant values (school bits, misc masks) match the DBC.

# Out of scope
None encountered.

# Coverage
- C++ symbols in slice: HandleAuraModResistanceExclusive (3314), HandleAuraModResistance (3362),
  GetResistance/victim resistance roll, StatSystem resistance summation — all mapped.
- Rust counterparts: auras.rs:860 resistance_exclusive_masked, auras.rs:843 modifier_total_masked,
  world.rs:38285 refresh_aura_modifiers, world.rs:40960 victim_resistance, world.rs:76008
  victim_armor.
- DBC: 8 spells parsed directly from data/dbc/Spell.dbc, all aura/misc values confirmed.
- Tests run: none executed (read-only); existing unit test auras.rs:1422 reviewed and correct.
