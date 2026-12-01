---
area: auras
slice: SpellAuras.cpp immunity/stealth/scale/feign/dummy-apply Handle* handlers
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (1 maj / 4 min — 5/5 resolved)
checked: 2026-06-15
---

# Summary
This is a `partial` subsystem; per the M4.i ledger (`docs/porting/M4I_AUDIT.md`)
only a thin slice of these handlers is claimed: `SCHOOL_IMMUNITY` = "★ damage
gate", `MOD_STEALTH`/`MOD_STEALTH_LEVEL` = "★ stealth strength", `MECHANIC_IMMUNITY`
/`DISPEL_IMMUNITY` = "◌-log until mechanics tagged". The rest of the named slice
(`HandleAuraModDmgImmunity`, `HandleAuraModScale`, `HandleFeignDeath`,
`HandleModPossessPet`, `HandleInvisibility`, `HandleModStealthDetect`,
`HandleModSpellDamagePercentFromStat`) is **not in the ≤12 spell set** and is
therefore correctly out of the implemented surface — none of those are findings
under a `partial` audit. Auditing what *exists*: the school-immunity damage gate
is faithful for the swallow-damage path but **omits two observable side effects**
the reference performs on apply (the `UNIT_FLAG_IMMUNE` flag and hostile-ref
suppression). The stealth apply/remove and break-on-action are faithful; the
stealth-strength derivation drops the `EffectDieSides` random term (benign for
real stealth spells) and the per-level term is applied unconditionally. One
genuine major: the C++ school-immunity gate is a true `IsImmuneToDamage` check
that **also blocks DoT/periodic and absorb ordering**, whereas the Rust gate is
applied only at the two direct-damage call sites.

# Findings

## F1: school immunity not applied to periodic / DoT damage [severity: major]
- C++: `src/game/Spells/SpellAuras.cpp:2992` (`HandleAuraModSchoolImmunity`) →
  `Unit::IsImmuneToDamage` (Unit.cpp), consulted by `Unit::DealDamage` /
  `Unit::SpellNonMeleeDamageLog` and the periodic-tick damage path. In the
  reference a unit under a school-immunity aura takes **zero damage from every
  source of that school**, including periodic DoT ticks and `PeriodicTick`
  school damage, not just the initial direct hit.
- Rust: `crates/world-core/src/world.rs:30892` (`school_immune`) is consulted at
  exactly two sites — `world.rs:14635` (direct spell-damage land) and
  `world.rs:19857` (a second direct-damage path). The periodic-damage tick in
  `crates/world-core/src/auras.rs` (`AURA_PERIODIC_DAMAGE`) and the melee
  `apply_damage` path do **not** consult `school_immune`.
- Difference: a target with an active `SPELL_AURA_SCHOOL_IMMUNITY` (school mask
  covering, e.g., Frost) still takes full damage from an already-ticking Frost
  DoT and from melee of that school. Concrete input: target has a school-immunity
  aura whose `misc = 0x10` (frost mask, bit 4); an active Frostbolt DoT or a
  frost-weapon proc DoT will keep ticking damage that the reference swallows.
- Suggested fix: route all damage application through a single `IsImmuneToDamage`
  check keyed on the damage school mask, rather than gating only the two direct
  spell-land sites.
- Resolution: the immunity gate now lives in the single damage chokepoint
  `MapTask::apply_damage` (`crates/world-core/src/world.rs`), keyed on the
  `school_mask` it already receives — so periodic/DoT ticks, melee swings, and
  damage shields all swallow correctly, mirroring `IsImmuneToDamage` being
  consulted from `DealDamage`/`CalculateMeleeDamage`/`Aura::PeriodicTick`.
  `school_immune` was generalised to a mask form (`school_immune_mask` →
  free fn `school_mask_immune`, `world.rs`). The periodic tick (world.rs, not
  auras.rs as the stale report said) already routes through `apply_damage`, so
  no auras.rs edit was needed. Pinned by
  `frost_school_immunity_swallows_frost_damage_but_not_fire`.

## F2: school-immunity apply omits UNIT_FLAG_IMMUNE [severity: minor]
- C++: `SpellAuras.cpp:3035-3043` — on apply, `SetFlag(UNIT_FIELD_FLAGS,
  UNIT_FLAG_IMMUNE)`; on remove, the flag is cleared only if no other
  `SPELL_AURA_SCHOOL_IMMUNITY` remains.
- Rust: no write of `UNIT_FLAG_IMMUNE` (0x40000000) anywhere
  (`rg UNIT_FLAG_IMMUNE crates/` is empty); `school_immune` is a read-only query.
- Difference: clients of an immune unit do not see the immune flag bit, so the
  golden-shield "(Immune)" combat-text / client-side handling driven by the unit
  flag is absent. Observable only as a UI/flag mismatch in vanilla; no damage
  divergence beyond F1.
- Suggested fix: set/clear `UNIT_FIELD_FLAGS & UNIT_FLAG_IMMUNE` on the
  last-aura boundary when applying/removing a school-immunity aura.
- Resolution: new `MapTask::handle_school_immunity_side_effects`
  (`crates/world-core/src/world.rs`), dispatched from `aura_side_effects`'s new
  `AURA_SCHOOL_IMMUNITY` arm, sets `UNIT_FLAG_IMMUNE` (0x40000000) on apply and
  clears it on the last-aura boundary (re-checked via `school_immune_mask` over
  all schools, the removed aura already gone from the book). Creatures persist
  the bit in `creature.unit_flags`; players (no persistent flag field, like the
  CC path) get the bit pushed via `values_update`. Caveat: `on_aura_removed`
  short-circuits for non-player holders, so a creature's immune-flag *clear*
  rides the same pre-existing creature-aura-removal limitation as the CC flags —
  apply works for both, remove cleanup is player-side. Not exercised by the ≤12
  set.

## F3: school-immunity apply omits hostile-ref suppression [severity: minor]
- C++: `SpellAuras.cpp:3033` —
  `getHostileRefManager().HandleSuppressed(apply, true)` on every apply/remove;
  `HandleAuraModDmgImmunity` (`:3050`) does the same.
- Rust: no threat-suppression call accompanies immunity application; threat
  lists keep the immune unit as a live, attackable threat target.
- Difference: while immune (e.g. Divine Shield-style school immunity, or
  Ice Block in later builds — none in the ≤12 set), creatures in the reference
  temporarily drop the unit from active threat targeting. In the Rust port the
  unit stays the current victim. Not exercised by ≤12 spells; flagged for when
  immunity-bearing content is ported.
- Suggested fix: when the immunity-bearing aura set transitions empty↔non-empty,
  suppress/restore the unit's hostile references.
- Resolution: a new map-owned `threat_suppressed: HashSet<ObjectGuid>` field
  (`crates/world-core/src/world.rs`) models reversible `HandleSuppressed` —
  threat is retained but a suppressed unit is skipped for victim selection in
  `select_threat_targets` (suppressed candidates are not selectable; a suppressed
  current victim anchors 0 effective threat so a creature re-picks or holds).
  `handle_school_immunity_side_effects` toggles it on the apply/remove boundary;
  `clear_threat_for` drops it when the unit leaves combat. `HandleAuraModDmgImmunity`
  (kind 40, `:3050`) is out of the ≤12 surface and unimplemented — left as
  documented; when it is ported it should reuse this same suppression primitive.

## F4: stealth strength drops the EffectDieSides random term [severity: minor]
- C++: the modifier amount fed to `AddStealthStrength` (`SpellAuras.cpp:2567`)
  is the standard effect value = `EffectBasePoints + RandomInt(EffectDieSides) +
  level*EffectRealPointsPerLevel` (`DBCStructure.h:817` `CalculateSimpleValue`
  is the no-random shorthand; the live aura uses the full
  `Unit::CalculateSpellEffectValue`).
- Rust: `world.rs:28273` computes
  `base_points + base_dice + real_points_per_level*level` — it folds in
  `base_dice` (which is not part of the amount; `EffectBaseDice` is the random
  range *floor*, not an additive constant) and omits the `EffectDieSides`
  random roll entirely.
- Difference: for the actual stealth spells (Stealth 1784, Vanish, Prowl) the
  die spread is 1, so the numeric strength matches and this is benign in
  practice; the formula would diverge for any stealth-strength aura with a real
  die range. Mainly a correctness-of-formula note.
- Suggested fix: derive stealth strength from the same effect-value routine the
  rest of the aura engine uses (base_points + rolled die), not an ad-hoc sum
  that adds `base_dice` as a constant.
- Resolution: `stealth_strength_via_auras` (now delegating to free fn
  `stealth_strength_of`, `crates/world-core/src/world.rs`) reads the stored
  `ActiveAura` modifier amount for kinds 16/154. That amount is the value the
  engine already rolled at apply time via `spells::rolled_aura_values` →
  `effect_value` (`base_points + roll(EffectDieSides) + level·EffectRealPointsPerLevel`),
  so the ad-hoc `base_points + base_dice + per_level·level` derivation (which
  double-counted `EffectBaseDice`) is gone. Pinned by
  `stealth_strength_is_the_stored_effect_value` and
  `stealth_strength_sums_stealth_and_stealth_level_modifiers`.

## F5: stealth per-level growth applied to creatures' (player-only) level path [severity: minor]
- C++: `AddStealthStrength` is called for any target; the amount's per-level
  term uses the *aura holder's* level.
- Rust: `stealth_strength_via_auras` (`world.rs:28254`) returns `None` for any
  non-player holder, so a stealthed creature has no derived stealth strength and
  `hidden_from`/visibility never treats a stealthed creature as stealthed.
- Difference: creature stealth (e.g. patrolling stealthed mobs) is not modeled —
  a stealthed creature is fully visible. The ledger frames stealth as a player
  ability (M4.g), and no ≤12 *player* spell is affected, so this is a scoped gap
  rather than a regression; noted because the named slice includes the creature
  path.
- Suggested fix: when creature stealth content is ported, extend the level
  lookup to creatures.
- Resolution: `stealth_strength_of` reads stored modifiers (holder-agnostic — no
  player-only level lookup), and `hidden_from` (`crates/world-core/src/world.rs`)
  no longer short-circuits on a non-player target, so a stealthed creature is
  hidden from a player that does not detect it (spirit-healer creatures are still
  handled by the earlier ghost-service arm; an ordinary non-stealthed creature
  has no stealth modifiers → not hidden). upstream: `IsVisibleForOrDetect` runs
  for every `Unit*`.

# Acknowledged divergences
- `MECHANIC_IMMUNITY` (kind 77) / `DISPEL_IMMUNITY` (kind 41): ledger marks both
  "◌-log until mechanics tagged on auras". Confirmed not implemented; the
  reference handlers (`HandleModMechanicImmunity` :2936, `HandleAuraModDispelImmunity`
  :3053) just register an immunity in `m_spellImmune` consulted by
  `IsImmuneToSpell`/dispel — both deferred as documented.
- Stealth apply/remove flag handling (`world.rs:28053-28077`): `UNIT_VIS_FLAG_CREEP`
  (0x02) + `PLAYER_FIELD_BYTES2` stealth bit toggle, last-aura-wins removal guard,
  and the `players_near` re-derive all match `HandleModStealth` :2563
  (`VISIBILITY_GROUP_STEALTH` and the BYTES2 byte). The 1.12 stealth UI bit is
  `0x20` in PLAYER_FIELD_BYTE2; the Rust const `PLAYER_FIELD_BYTE2_STEALTH_WORD =
  0x20 << 8` (byte index 1) is correct.
- `break_stealth` (`world.rs:28296`) maps `Unit::AttackerStateUpdate` /
  `Spell::cast` `RemoveSpellsCausingAura(SPELL_AURA_MOD_STEALTH)` — faithful.
- The two-stealth-aura overwrite guard (`world.rs:28055`, "Vanish over Stealth")
  matches the C++ `HasAuraType(SPELL_AURA_MOD_STEALTH)` last-remove guard at :2593.

# Deferred (tracked)
Per M4I_AUDIT.md the following are documented as not-yet-implemented and are not
findings:
- `MECHANIC_IMMUNITY` (77) — "◌-log until mechanics tagged".
- `DISPEL_IMMUNITY` (41) — "◌-log".
- `DUMMY` apply dispatch (kind 4 / effect 3) — "★ per-spell as data demands;
  others skip-log". The C++ `HandleAuraDummy` (:1229) is a multi-hundred-line
  per-spell switch; the Rust port implements only the data-demanded spells
  (Life Tap 1454, seals' dummy proc) and skip-logs the rest. None of the switch
  arms (Eye of Kilrogg, Curse of the Bleakheart periodic-conversion, etc.) are
  in the ≤12 set. Faithful to the documented "as data demands" policy.

# Ledger & tag discrepancies
- `HandleAuraModSchoolMaskDamageFromCaster` and `HandleSpellMagnet` named in the
  dispatch prompt's slice **do not exist as handlers in this 1.12 branch**:
  `SPELL_AURA_SPELL_MAGNET` (96) dispatches to `HandleNoImmediateEffect`
  (`SpellAuras.cpp:157`, implemented in `Unit::SelectMagnetTarget`), and the
  SchoolMask-damage-from-caster aura is a later-expansion addition with no 1.12
  handler. Not a code finding — slice-definition drift only. Neither is
  implemented in Rust, which is correct for 1.12.
- `HandleModPossessPet` (:2258), `HandleAuraModDmgImmunity` (:3046),
  `HandleAuraModScale` (:2182), `HandleFeignDeath` (:2382), `HandleInvisibility`
  (:2626), `HandleModStealthDetect` (:2616), `HandleModSpellDamagePercentFromStat`
  (:3508): none have an `upstream:` tag anywhere in `crates/`/`bin/` and none are
  implemented. All are absent from the M4.i ≤12-spell aura table (kinds 40/61/66/
  128/18/17/174 do not appear), so the ledger is internally consistent — these
  are genuinely out of the implemented surface, not untracked gaps. No ledger
  fix required; recorded so the next milestone that adds e.g. Feign Death (Hunter,
  level 30) knows these handlers are greenfield.
- `school_immune` (`world.rs:30892`) tag `upstream: Unit::IsImmuneToDamage` is
  accurate for the *query* but the C++ apply-side side effects
  (`HandleAuraModSchoolImmunity`) are not tagged anywhere — see F2/F3.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in
this slice).

# Coverage
- C++ symbols in slice: 14 named. Mapped via implementation: `HandleAuraModSchoolImmunity`
  (partial — damage gate only, F1-F3), `HandleModStealth` + `HandleModStealthLevel`
  (faithful, F4-F5 notes), `HandleAuraDummy` apply (per-spell, documented).
  Not implemented (correctly, out of ≤12 surface): `HandleModMechanicImmunity`,
  `HandleAuraModDmgImmunity`, `HandleAuraModDispelImmunity`, `HandleAuraModScale`,
  `HandleFeignDeath`, `HandleModPossessPet`, `HandleInvisibility`,
  `HandleModStealthDetect`, `HandleModSpellDamagePercentFromStat`.
  Non-existent in 1.12: `HandleAuraModSchoolMaskDamageFromCaster`, `HandleSpellMagnet`.
- Constants verified against CPP_ROOT: `SPELL_AURA_SCHOOL_IMMUNITY`=39,
  `MOD_STEALTH`=16, `MOD_STEALTH_LEVEL`=154, `MECHANIC_IMMUNITY`=77,
  `DISPEL_IMMUNITY`=41, `MOD_SCALE`=61, `FEIGN_DEATH`=66, `MOD_POSSESS_PET`=128
  (dispatch table `SpellAuras.cpp:65-235`) — all match the Rust consts in
  `auras.rs`/`world.rs`. `UNIT_VIS_FLAG_CREEP`=0x02 and the BYTES2 stealth bit
  0x20 confirmed.
- Delegated (wow_srp/gtker): none — these handlers touch no wire crate directly
  beyond `raw::values_update` / `SMSG_FORCE_MOVE_ROOT`.
- Tests run: `cargo nextest run -p world-core immunity` and `... stealth` →
  **no matching tests** (0 run). No dedicated unit test pins `school_immune` or
  the stealth-strength formula; absence of a regression test for the immunity
  gate is itself a (minor) coverage gap.
