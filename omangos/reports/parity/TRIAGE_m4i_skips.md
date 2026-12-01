---
area: triage (docs/porting/M4I_AUDIT.md `◌` rows)
slice: every row in M4I_AUDIT.md whose status column is `◌ no server action needed`
cpp_root: ../mangos-classic
baseline: 2137d9922 (verified `git -C … rev-parse --short HEAD`)
rust_head: 8b5e15ad
db: postgres://mangos@127.0.0.1:5432/mangos schema `vanilla` (UP — 22374 spell_template rows, 21811 characters)
checked: 2026-08-01
---

# Scope and method

`docs/porting/M4I_AUDIT.md` carries 20 rows (23 distinct effect/aura ids) marked `◌ no server
action needed`. The audit's own "Intentional divergences" preamble states: *"Anything not listed
here is a bug, not a choice — the port is faithful by default, and reachability arguments do not
retire work."* That section holds exactly one entry (environmental fire damage absorbed). A `◌`
marker is therefore **not** a recorded divergence, and none of these rows are `ACK`-able.

Each row is classified:

- **(A)** genuinely no server action — the 1.12 handler is `EffectEmpty` / `EffectUnused` /
  `HandleNULL`, or the behaviour is purely a client render of state the server already owns.
- **(B)** already implemented since the audit was written — the row is stale.
- **(C)** unported upstream behaviour wearing a `◌` — a bug, to be filed.

Reachability was measured against the live DB, never estimated. Reachability sets **priority, not
existence**.

**Result: 9 (A) · 6 (B) · 8 (C).** Of the 8 (C), two are already tracked
(`DISPATCH_COVERAGE_AURAS#F58`, `DISPATCH_COVERAGE_AURAS#F18`); six are new and are written out
ready-to-paste below.

---

## Row 24 — effect 60 `SPELL_EFFECT_PROFICIENCY` (n=21) — **(C)**

*Row reason: "proficiency lives in the known-spell set; equips are not gated server-side in vanilla"*

- **C++**: `Spell::EffectProficiency` (SpellEffects.cpp:2317-2335) is **not** empty. It ORs the
  spell's `EquippedItemSubClassMask` into `m_WeaponProficiency` / `m_ArmorProficiency` and then
  calls `player->SendProficiency(ITEM_CLASS_WEAPON|ARMOR, mask)` — `Player::SendProficiency`
  (Player.cpp:17119) writes `SMSG_SET_PROFICIENCY` (`uint8 itemClass; uint32 subclassMask`).
  Proficiency spells carry `SPELL_ATTR_PASSIVE`, so they are cast on learn and on every login,
  meaning upstream sends these packets on every character login.
- **Row's premise is HALF right**: the mask has no other server consumer in classic — the only
  reader in the whole tree is `SendProficiency` itself (`rg GetWeaponProficiency|GetArmorProficiency`
  → 6 hits, all inside EffectProficiency + the accessors). Equip gating really is skill-driven
  (`Player::CanUseItem`, Player.cpp:9855 `if (!GetSkillValue(skill)) return
  EQUIP_ERR_NO_REQUIRED_PROFICIENCY`), and the port reproduces exactly that at
  `crates/world-core/src/inventory.rs:207-213`. **The unported half is the packet.**
- **Rust**: `rg -n "SET_PROFICIENCY|0x0127|SendProficiency" crates/ bin/` → **zero hits**. Nothing
  in the port ever emits opcode `0x0127`.
- **Measured reach**: 28 spells carry effect 60. All 28 are held by live characters; the two
  "Generic" rows (2382 weapon, 9125 armor) and 9078 Cloth are held by **21810 of 21811** characters
  — i.e. every character logs in missing at least three `SMSG_SET_PROFICIENCY` packets. Top rows:
  9125/2382/9078 = 21810, 9077 Leather = 14763, 1180 Daggers = 10767, 9116 Shield = 7215,
  750 Plate Mail = 322.
- **Owning file**: the effect dispatch in `crates/world-core/src/world.rs` (needs the world.rs lock)
  + a new packet in the update/wire layer. Login-time replay also touches the session send path.

## Row 26 — effect 25 `SPELL_EFFECT_WEAPON` (n=14) — **(A)**

- **C++**: SpellEffects.cpp:86 binds `&Spell::EffectEmpty` with the in-tree comment *"spell per
  weapon type, in ItemSubclassmask store mask that can be used for usability check at equip, but
  current way using skill also work."* `EffectEmpty` (SpellEffects.cpp:193) has an empty body.
- **Rust**: nothing needed; the skill-driven equip gate that substitutes for it is at
  `crates/world-core/src/inventory.rs:207-213`.
- **Measured reach**: 20 spells carry effect 25. Genuinely no server action.
- **Owning file**: none.

## Row 30 — effect 39 `SPELL_EFFECT_LANGUAGE` (n=8) — **(A)**

- **C++**: SpellEffects.cpp:100 → `&Spell::EffectEmpty` ("misc store lang id"). The real gate is
  `WorldSession::HandleMessagechatOpcode` (ChatHandler.cpp:110):
  `if (langDesc->skill_id != 0 && !_player->HasSkill(langDesc->skill_id))` — the **skill** row, not
  the spell. The row's stated reason is correct.
- **Rust**: the substitute IS ported — `crates/world-core/src/chat.rs:22 language_skill()` (the
  `lang_description` table) consulted at `crates/world-core/src/world.rs:43861`.
- **Measured reach**: 14 spells carry effect 39. Genuinely no server action.
- **Owning file**: none.

## Row 41 — effect 108 `SPELL_EFFECT_DISPEL_MECHANIC` (n=3) — **(C)**

*Row reason: "◌-log until mechanics are tagged on auras" — stale; the bulk landed, one arm did not.*

- **C++**: `Spell::EffectDispelMechanic` (SpellEffects.cpp:2502-2522) walks the target's holder map
  and selects on `iter->second->HasMechanic(mechanic)`. `SpellAuraHolder::HasMechanic`
  (SpellAuras.cpp:5788-5797) matches **either** `m_spellProto->Mechanic` **or**
  `m_spellProto->EffectMechanic[i]` for any applied aura slot.
- **Rust**: ported at `crates/world-core/src/world.rs:23396-23413` (the `DISPEL_MECHANIC` arm) →
  `MapState::dispel_mechanic` (`crates/world-core/src/world.rs:24281`). Its filter is
  `spell.mechanic == mechanic` **only** — the per-effect `EffectMechanic` half of `HasMechanic` is
  absent, even though `spells::SpellTemplate::effect_mechanic` exists
  (`crates/world-core/src/spells.rs:311`) and is loaded (`spells.rs:1483`).
- **Measured reach**: 20 spells carry effect 108. The reachable consumer is **Escape Artist (20589,
  gnome racial, misc 7 root + 11 snare), held by 2149 live characters**. Snare placement in
  `spell_template`: 64 spells declare `mechanic = 11` spell-wide but **98** declare it only in
  `effectmechanic*` — including **Frostbolt (116), Cone of Cold (120), Hamstring (1715), Wing Clip
  (2974)** and every `Chilled` proc. Root: 75 spell-wide vs **9** effect-only. So in the port a gnome's
  Escape Artist cannot break a warrior's Hamstring, a mage's Frostbolt slow, or a hunter's Wing Clip
  — the four snares it exists to break. Also affected: Tremor Totem Effect (8146) and Undo Crowd
  Control (22890/22891).
- **Owning file**: `crates/world-core/src/world.rs` (`dispel_mechanic`, needs the world.rs lock).

## Row 47 — effect 49 `SPELL_EFFECT_DETECT` (n=1) — **(A)**

- **C++**: SpellEffects.cpp:110 → `&Spell::EffectUnused` ("one spell: Detect"). `EffectUnused`
  (SpellEffects.cpp:203) has an empty body — *"NOT USED BY ANY SPELL OR USELESS OR IMPLEMENTED IN
  DIFFERENT WAY IN MANGOS"*.
- **Measured reach**: exactly one spell, 3050 "Detect", held by 21810 of 21811 characters — maximum
  reach, zero server behaviour. Genuinely no server action.
- **Owning file**: none.

## Row 52 — effect 40 `SPELL_EFFECT_DUAL_WIELD` (n=1) — **(B)**

*Row reason: "combat already reads spell 674" — correct, and verified at HEAD.*

- **C++**: `Spell::EffectDualWield` (SpellEffects.cpp:2631-2635) → `unitTarget->SetCanDualWield(true)`,
  read at StatSystem.cpp:296 (off-hand damage update) and Player.cpp:9577 (equip veto).
- **Rust**: `crates/world-core/src/inventory.rs:221-225 can_dual_wield(player)` →
  `player.spells.contains(&SPELL_DUAL_WIELD /* 674 */)`, used by the equip path
  (`world/bot_ops.rs:2841/2868`); the hit-table twin is
  `crates/world-core/src/world.rs:59538 dual_wields()`, which additionally requires an off-hand of
  `item_class == 2` and reads `creature.dual_wields` for creatures
  (`entities/creature_stats.rs:855`, `extraflags & 0x0080_0000` = `CREATURE_EXTRA_FLAG_DUAL_WIELD_FORCED`).
- **Measured reach**: exactly one spell carries effect 40 — **674 "Dual Wield"** — so keying on the
  spell id is complete, not an approximation. Held by 1128 characters (436 warriors, 267 hunters,
  425 rogues); 14 creature_template rows carry the forced flag.
- **Owning file**: none.

## Row 53 — effect 78 `SPELL_EFFECT_ATTACK` (n=1) — **(A)**

- **C++**: SpellEffects.cpp:139 → `&Spell::EffectUnused` (empty body).
- **Measured reach**: exactly one spell, 6603 "Attack", held by 21810 of 21811 characters. Auto-attack
  really is opcode-driven (`CMSG_ATTACKSWING`). Genuinely no server action.
- **Owning file**: none.

## Row 54 — effect 37 `SPELL_EFFECT_SPELL_DEFENSE` (n=1) — **(A)**

- **C++**: SpellEffects.cpp:98 → `&Spell::EffectEmpty` ("one spell: SPELLDEFENSE (DND)").
- **Measured reach**: exactly one spell, 522 "SPELLDEFENSE (DND)", held by 21810 characters.
  Genuinely no server action.
- **Owning file**: none.

## Row 57a — effect 26 `SPELL_EFFECT_DEFENSE` — **(A)**

- **C++**: SpellEffects.cpp:87 → `&Spell::EffectEmpty` ("one spell: Defense").
- **Measured reach**: exactly one spell, 204 "Defense", held by 21810 characters. The Defense *skill*
  (95) is what the combat table reads, and the port reads it (`world.rs:59160` in `melee_side`,
  `update/player_create.rs:181`). Genuinely no server action.
- **Owning file**: none.

## Row 57b — effect 20 `SPELL_EFFECT_DODGE` — **(A)**

- **C++**: SpellEffects.cpp:81 → `&Spell::EffectEmpty` ("one spell: Dodge"). Note the asymmetry: 20
  and 26 are empty, but 22 and 23 are **not** — see below.
- **Measured reach**: exactly one spell, 81 "Dodge", held by 21810 characters; every class is granted
  it at creation (`playercreateinfo_spell` covers classes 1,2,3,4,5,7,8,9,11). Dodge is derived from
  class base + agility upstream and in the port (`combat::base_dodge_percent` +
  `combat::dodge_from_agility`, wired at `world.rs:59169`). Genuinely no server action.
- **Owning file**: none.

## Row 57c — effect 23 `SPELL_EFFECT_BLOCK` — **(B)**

*Row reason: "the combat table reads the known-spell set" — TRUE for block, verified at HEAD.*

- **C++**: `Spell::EffectBlock` (SpellEffects.cpp:4899) → `m_caster->SetCanBlock(true)`, gating
  `Player::UpdateBlockPercentage` (StatSystem.cpp:409 `if (CanBlock())`) and
  `Unit::CanBlockInCombat` (Unit.cpp:3109).
- **Rust**: `crates/world-core/src/world.rs:59454 block_chance()` returns **0.0 early** unless
  `shield && player.spells.contains(&SPELL_BLOCK /* 107 */)`, and the hit table only opens a block
  band when `side.block_chance > 0.0` (`combat.rs:335`). The paperdoll twin is
  `update/player_create.rs:174-177`. Both key on spell 107 + an off-hand with `block > 0`, matching
  `CanBlockInCombat`'s shield requirement.
- **Measured reach**: exactly one spell carries effect 23 — 107 "Block" — held by 7215 characters
  (4507 warriors, 1101 paladins, 1607 shamans), granted at creation to those three classes.
- **Owning file**: none.

## Row 57d — effect 22 `SPELL_EFFECT_PARRY` — **(C)** ← largest item in this triage

*Row reason: "the combat table reads the known-spell set" — FALSE for parry. Nothing reads spell 3127.*

- **C++**: `Spell::EffectParry` (SpellEffects.cpp:4894-4897) → `m_caster->SetCanParry(true)`.
  `Unit::SetCanParry` (Unit.cpp:3043) flips `m_canParry` and re-runs `UpdateParryPercentage`, which
  (StatSystem.cpp:465-481) computes `real = 0.0f` and only sets `value = 5.0f + …` **inside
  `if (CanParry())`**, storing `m_modParryChance = real`. `Unit::GetParryChance` (Unit.cpp:3433) is
  `(GetTypeId() == TYPEID_UNIT ? 5.0f : 0.0f) + m_modParryChance` — a player who never learned Parry
  has `GetParryChance() == 0`. `CalculateEffectiveParryChance` (Unit.cpp:3267-3277) then returns
  `0.0f` on the `chance < 0.005f` short-circuit, and `RollMeleeOutcomeAgainst` (Unit.cpp:2742) never
  even sets the die side because `CanParryInCombat` (Unit.cpp:3085) is false.
- **Rust**: `crates/world-core/src/combat.rs:321-334` — the parry band is
  `(5.0 + side.bonus_parry + diff * parry_factor).max(0.0)`, gated **only** on
  `side.behind || side.victim_stunned || side.ranged`. `MeleeSide` (`combat.rs:57-119`) has no
  can-parry field at all, and `MapState::melee_side` (`world.rs:59121-59200`) never supplies one —
  unlike `block_chance`, which is explicitly zeroed for a non-blocker. The only `can_parry` in the
  tree is `crates/world-core/src/update/player_create.rs:171`,
  `matches!(player.class, 1 | 2 | 3 | 4 | 7) && main.is_some()`, and it feeds **only the paperdoll
  display** (`combat::paperdoll_percentages`) — it never reaches `roll_melee` / `roll_ability_hit`.
  So the port grants a flat 5% parry band to **every** player victim, and additionally displays parry
  to shamans who never learn it.
- **Measured reach**: 3 spells carry effect 22 (3124/3127/18848 "Parry"); 3127 is the live one,
  taught by the learn-wrapper 3128 from 87 trainer rows — warrior@6, paladin@8, hunter@8, rogue@12,
  and **no shaman trainer at all**. Held by 1387 characters (538 warriors, 113 paladins, 324 hunters,
  412 rogues; **zero** shamans). **20,424 of 21,811 live characters do not hold 3127 and are being
  given a 5% parry band upstream would give them 0%** — every mage (2167), priest (2679), warlock
  (2201), druid (1082), shaman (1607), plus 3970 untrained warriors, 2415 hunters, 3315 rogues and
  988 paladins. The class hardcode's shaman arm (class 7) is wrong in the other direction, though it
  only affects the displayed number.
  Creature side is fine: upstream's `+5` for `TYPEID_UNIT` matches, and **zero** `creature_template`
  rows in this DB carry `CREATURE_EXTRA_FLAG_NO_PARRY` (0x4) or `NO_BLOCK` (0x10).
- **Owning file**: `crates/world-core/src/combat.rs` (add the gate field) **plus**
  `crates/world-core/src/world.rs` (`melee_side` must fill it) — **needs the world.rs lock**;
  `update/player_create.rs` for the display arm.

## Row 75 — aura 4 `SPELL_AURA_DUMMY` (n=6) — **(A)** *(within the audit's stated ≤12 scope)*

- **C++**: `Aura::HandleAuraDummy` (SpellAuras.cpp:1229-1420+) is a per-spell-id switch. Its apply
  arms are 126, 6946, 7054, 7057, 13139, 21094, 23183, 23487, 25042, 25471, 26681, 26682, 23427,
  30238; its remove arms are the quest-tame family (19548…19700), 11129, 11826, 12774, 17189, 25185…
  **None is a level-≤12 class ability.**
- **Measured reach**: the ≤12 set (playercreateinfo_spell ∪ trainer rows with `reqlevel ≤ 12` ∪ their
  learn-wrapper targets) contains exactly **5** aura-4 spells: **5143 Arcane Missiles**,
  **20154 / 20287 Seal of Righteousness**, **20162 / 21082 Seal of the Crusader**. Upstream's
  `HandleAuraDummy` does nothing on apply or remove for any of them — their behaviour rides
  `Unit::HandleDummyAuraProc` and the Judgement consumer, both of which the audit's own status note
  records as ported (port: `world.rs:37330` dummy-proc walk; `world.rs:23744` dummy-mod scan).
  So the `◌-log per spell` decision is correct *for this row's scope*.
- **Caveat for a future sweep (NOT this row)**: the kind has 510 carriers overall and upstream's
  switch has ~25 real arms outside the ≤12 tier. Only 13139 (net-o-matic) appears in the port
  (`spells.rs:2378`). That is a separate, wider question and belongs to a dummy-aura sweep, not to
  this M4.i row.
- **Owning file**: none for this row.

## Row 78 — aura 77 `SPELL_AURA_MECHANIC_IMMUNITY` (n=3) — **(B)**

*Row reason: "◌-log until mechanics tagged" — stale.*

- **C++**: `Aura::HandleModMechanicImmunity` (SpellAuras.cpp:2936-2948) — purge arm
  (`RemoveAurasAtMechanicImmunity` when `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`) plus
  `ApplySpellImmune(this, IMMUNITY_MECHANIC, misc, apply)`, consulted by `Unit::IsImmuneToSpell` /
  `IsImmuneToSpellEffect`.
- **Rust**: fully ported. Holder-side immunity:
  `crates/world-core/src/world/spell_math.rs:598 aura_mechanic_immune()` (kind 77 **and** the
  bitmask twin 147), consumed by `spell_immunity_verdict` (`spell_math.rs:1283`) which
  `world.rs:28961` calls ahead of every hit roll. Purge arm:
  `spell_math.rs:523 spell_cancels_aura_effect()` with the `IMMUNITY_PURGES_EFFECT` (0x8000) and
  `NO_IMMUNITIES` (0x2000_0000) attribute checks, called from `world/cast_state.rs:288`. Ids verified
  by number against SpellAuraDefines.h:212 (77) and :282 (147).
- **Measured reach**: 72 spells carry aura 77. Already closed as `DISPATCH_COVERAGE_AURAS#F1` (FIXED).
- **Owning file**: none.

## Row 93 — aura 156 `SPELL_AURA_MOD_REPUTATION_GAIN` (n=1) — **(B)**

*Row reason: "◌-log" — stale.*

- **C++**: SpellAuras.cpp:217 `HandleNoImmediateEffect` — "implemented in
  `Player::CalculateReputationGain`" (Player.cpp:6370:
  `float repMod = noAuraBonus ? 0.0f : (float)GetTotalAuraModifier(SPELL_AURA_MOD_REPUTATION_GAIN)`).
- **Rust**: `crates/world-core/src/auras.rs:85 AURA_MOD_REPUTATION_GAIN = 156` (id verified against
  SpellAuraDefines.h:291) → `crates/world-core/src/world/aura_state.rs:249
  reputation_gain_aura_pct()`, wired into **all three** upstream sources: quest turn-in
  (`world/questgiver_ops.rs:598`), spell-granted rep (`world.rs:23379`), and kill rep
  (`world.rs:46711`, which also passes `noAuraBonus`-equivalent `true` for the faction-specific arm).
- **Measured reach**: exactly one spell carries aura 156 — **20599 Diplomacy** (human racial) — held
  by 3322 characters.
- **Owning file**: none.

## Row 94 — aura 159 `SPELL_AURA_NO_PVP_CREDIT` (n=1) — **(B)**

*Row reason: "no pvp credit exists" — stale; the port has a full honor subsystem.*

- **C++**: SpellAuras.cpp:220 `HandleNoImmediateEffect` — "implemented in `Player::RewardHonor`".
  Note the reference keys on the **spell id**, not the aura kind:
  `if (uVictim->GetAura(2479, EFFECT_INDEX_0)) return false;` (Player.cpp:6699).
- **Rust**: `crates/world-core/src/world.rs:50665-50671` —
  `if self.sim.aura.book.has_kind(victim, auras::AURA_NO_PVP_CREDIT) { return; }` inside
  `award_honorable_kill`, alongside the same-team and trivial-level gates.
  `AURA_NO_PVP_CREDIT = 159` at `crates/world-core/src/auras.rs:61` (id verified against
  SpellAuraDefines.h:294). Guard test at `auras.rs:1447-1466`.
- **Measured reach**: exactly one spell carries aura 159 — **2479 Honorless Target** — which every
  character can receive (21810 hold the spell row). Gating on the kind rather than id 2479 is a
  superset of upstream and cannot diverge, since 2479 is the sole carrier.
- **Owning file**: none.

## Row 95 — aura 0 `SPELL_AURA_NONE` (n=1) — **(A)**

- **C++**: SpellAuras.cpp:61 → `&Aura::HandleNULL`, whose body (SpellAuras.h:275-278) is literally
  `{ // NOT IMPLEMENTED }`.
- **Measured reach**: the only ≤12-reachable `effect = APPLY_AURA, aura = 0` spell is **21563
  "Command"** (the orc pet-damage racial's marker row). Upstream applies a holder with a no-op aura;
  nothing reads it. Genuinely no server action.
- **Owning file**: none.

## Row 96 — aura 168 `SPELL_AURA_MOD_DAMAGE_DONE_VERSUS` (n=1) — **(C)** *(already filed)*

*Row reason: "◌-log: creature-type damage bonus" — was never a divergence; work is 3/4 done.*

- **C++**: SpellAuras.cpp:229 `HandleNoImmediateEffect` — "implemented in
  `Unit::SpellDamageBonusDone`, `Unit::MeleeDamageBonusDone`" (Unit.cpp:7337 and Unit.cpp:7792,
  both `DoneTotalMod *= GetTotalAuraMultiplierByMiscMask(SPELL_AURA_MOD_DAMAGE_DONE_VERSUS,
  creatureTypeMask)`).
- **Rust**: helper `damage_done_versus_mult` (`world/spell_math.rs:440`). Wired into the direct
  spell-damage fold (`world.rs:25055`), the persistent-area tick (`world.rs:28538`) and the melee
  fold (`world.rs:59705` inside `melee_bonus_damage`). **Still missing** from the periodic-DoT apply
  fold: `crates/world-core/src/world/aura_state.rs:420-421` computes
  `let mult = world.spell_damage_done_mult(caster, school_bit) *
  world.sim.aura.spell_damage_taken_mult(target, school_bit);` — no creature-type factor (the
  neighbouring flat kind-180 arm at `aura_state.rs:444-450` *is* wired, which is what makes the
  omission visible).
- **Measured reach**: 19 spells carry aura 168. **20557 Beast Slaying** (troll racial) is held by
  3229 of 21811 characters; 14158/14159 Murder (rogue talent) by 27.
- **ALREADY TRACKED**: `DISPATCH_COVERAGE_AURAS#F58` (OPEN) states exactly this remainder. **Do not
  double-file.** My evidence confirms its state; no BURNDOWN change.
- **Owning file**: `crates/world-core/src/world/aura_state.rs` (one line; does NOT need world.rs).

## Row 105 — aura 41 `SPELL_AURA_DISPEL_IMMUNITY` (n=1) — **(B)**

*Row reason: "◌-log" — stale.*

- **C++**: `Aura::HandleAuraModDispelImmunity` (SpellAuras.cpp:3053-3060) →
  `Unit::ApplySpellDispelImmunity` (Unit.cpp:7986-7992): `ApplySpellImmune(aura, IMMUNITY_DISPEL,
  type, apply)` plus `RemoveAurasWithDispelType(type)` under `IMMUNITY_PURGES_EFFECT`.
- **Rust**: holder-side immunity at `crates/world-core/src/world/spell_math.rs:917-924`
  (`kind == DISPEL_IMMUNITY /* 41 */ && misc == spell.dispel`), folded into
  `spell_immunity_verdict` (`spell_math.rs:1283`), which `world.rs:28961` consults before every hit
  roll; the purge arm is the `DISPEL_IMMUNITY => misc == cc.dispel` case of
  `spell_cancels_aura_effect` (`spell_math.rs:568`). Id verified against SpellAuraDefines.h:176.
- **Measured reach**: 28 spells carry aura 41 (Stoneform, Flare, Faerie Fire…). Already closed as
  `DISPATCH_COVERAGE_AURAS#F3` (FIXED).
- **Owning file**: none.

## Row 107 — aura 68 `SPELL_AURA_MOD_STALKED` (n=1) — **(C)** *(already filed)*

*Row reason: "minimap marker, client-side" — WRONG. The flag is server-written.*

- **C++**: `Aura::HandleAuraModStalked` (SpellAuras.cpp:3079-3086) —
  `SetFlag(UNIT_DYNAMIC_FLAGS, UNIT_DYNFLAG_TRACK_UNIT)` / `RemoveFlag(...)`. Two further
  server-side consumers: `Object::BuildValuesUpdate` (Object.cpp:606-611) masks the bit off for any
  observer who is not the caster (`HasAuraTypeWithCaster(SPELL_AURA_MOD_STALKED,
  target->GetObjectGuid())`), and `Unit::IsVisibleForOrDetect` (Unit.cpp:8556-8559) makes a stealthed
  or invisible target visible to whoever marked it.
- **Rust**: `rg -n "TRACK_UNIT" crates/` → **zero hits**. Aura 68 appears only at
  `crates/world-core/src/spells.rs:2788/2801` as an `is_single_target_spell` predicate (a correct
  port of SpellMgr.h:2256, but a different behaviour). `Player` has no `dynamic_flags` field at all
  (`entities.rs:869` is the Creature one), so the per-observer masking has no substrate either.
- **Measured reach**: 7 spells carry aura 68. Held: **Hunter's Mark 1130 = 335 characters**,
  14323 = 260, Mind Vision 2096 = 241.
- **ALREADY TRACKED**: `DISPATCH_COVERAGE_AURAS#F18` (OPEN). A **second** row,
  `auras__SpellAuras_shapeshift_mount#F4`, is marked `ACK` **citing this very `◌` row** as the
  decision — that is not a decision on the record (the audit's "Intentional divergences" section
  holds only the environmental-fire entry). Its state must change; see the fenced block at the end.
- **Owning file**: `crates/world-core/src/world.rs` (aura side-effects + a player dynamic-flags
  field + per-observer masking in the update builder) — **needs the world.rs lock**.

## Row 109 — aura 94 `SPELL_AURA_INTERRUPT_REGEN` (n=1) — **(C)** *(partial: 2 of 3 arms done)*

*Row reason: "five-second rule already models it" — WRONG on two counts. Aura 94 has nothing to do
with the FSR (that is mana); it holds RAGE decay, and it also forces a combat state.*

- **C++**: two distinct behaviours.
  1. `Player::RegenerateAll` (Player.cpp:2313):
     `if (!IsInCombat() && !HasAuraType(SPELL_AURA_INTERRUPT_REGEN)) Regenerate(POWER_RAGE, diff);`
     — the aura holds rage decay.
  2. `Aura::HandleInterruptRegen` (SpellAuras.cpp:5109-5118): for spell ids **5229** and **29131**
     only, `GetTarget()->SetInDummyCombatState(apply)`; `Unit::SetInDummyCombatState`
     (Unit.cpp:8173-8182) calls `SetInCombatState(false)` on apply, i.e. it raises
     `UNIT_FLAG_IN_COMBAT` for the buff's duration.
- **Rust**: arm 1 is ported — `crates/world-core/src/world.rs:20703-20706`,
  `if !in_combat && player.power > 0 && !self.sim.aura.book.has_kind(guid, INTERRUPT_REGEN)`
  with `const INTERRUPT_REGEN: u32 = 94` at `world.rs:20674` (id verified against
  SpellAuraDefines.h:229); tracked as `entities__Player_regen#F3` (FIXED).
  Arm 2 is ported for **Bloodrage only** — `crates/content/src/spells/warrior.rs:63-67`
  `ctx.force_combat_for_aura(SPELL_BLOODRAGE /* 29131 */)`. **Druid Enrage (5229) has no such arm**:
  `rg -n "force_combat_for_aura" crates/` returns exactly one call site, and the port's 5229 handler
  (`world.rs:23787` → `druid_enrage`, `world.rs:23916`) only casts the 25503 armour reduction.
- **Measured reach**: 4 spells carry aura 94 — 5229 Enrage, 17057 Furor, 27795 Spirit of Redemption,
  29131 Bloodrage. **5229 is held by 125 live characters**; 29131 (already handled) is the warrior
  ability every warrior gets. 17057/27795 are talents with no INTERRUPT_REGEN spell-id arm upstream,
  so they correctly get only arm 1.
- **Owning file**: `crates/content/src/spells/druid.rs` (an `AuraScript` mirroring `Bloodrage`) —
  does **not** need world.rs.

## Row 111 — aura 105 `SPELL_AURA_FEATHER_FALL` (n=1) — **(C)** *(partial: the exemption is done, the packet is not)*

*Row reason: "no fall damage yet" — stale. Fall damage is fully modelled.*

- **C++**: `Aura::HandleAuraFeatherFall` (SpellAuras.cpp:1670-1677) → `GetTarget()->SetFeatherFall(apply)`.
  `Unit::SetFeatherFall` (Unit.cpp:12751-12790) does three things: (a) for a non-client-controlled
  unit it toggles `MOVEFLAG_SAFE_FALL` in `m_movementInfo`; (b) for a client-controlled player it
  sends `SMSG_MOVE_FEATHER_FALL` / `SMSG_MOVE_NORMAL_FALL` with the session order counter (registered
  with the anticheat) and, on disable, calls `SetFallInformation(0, GetPositionZ())`; (c) otherwise it
  broadcasts `SMSG_SPLINE_MOVE_FEATHER_FALL` / `SMSG_SPLINE_MOVE_NORMAL_FALL` to the observer set.
  Separately, `Player::HandleFall` (Player.cpp:19747) skips damage on `HasAuraType(SPELL_AURA_FEATHER_FALL)`.
- **Rust**: the **damage exemption is ported** —
  `crates/world-core/src/world.rs:60352-60365 handle_fall()`:
  `const AURA_FEATHER_FALL: u32 = 105; … if … has_kind(guid, AURA_FEATHER_FALL) || has_kind(guid,
  AURA_HOVER) { return; }`, driven by `apply_fall_effects` (`world.rs:60313`). The **movement packet
  is not**: the only feather-fall sender is `MapState::creature_set_feather_fall`
  (`world.rs:34494`), which emits the *spline* variants and is reachable only from a content script
  (`crates/content/src/world_scripts/item_scripts.rs:404 set_summon_feather_fall`). No aura
  apply/remove path calls it, and the player-controlled `SMSG_MOVE_FEATHER_FALL` (0x0CF) /
  `SMSG_MOVE_NORMAL_FALL` (0x0CE) pair does not exist in the tree.
- **Measured reach**: 14 spells carry aura 105. **Slow Fall (130) is a mage ability at level 12 —
  squarely in the M4.i tier — held by 225 live characters**; Levitate (1706) by 190. Others:
  Noggenfogger Elixir (16593), Feather Fall (10729), Magic Wings (24742), Chromatic Mount (24576).
  Without the packet the client keeps normal gravity and normal landing prediction while the server
  silently swallows the damage — a visible desync on the game's most-used slow-fall spell.
- **Owning file**: `crates/world-core/src/world.rs` (aura apply/remove side effects + a
  player-controlled sender next to `creature_set_feather_fall`) — **needs the world.rs lock**.

## Row 113 — aura 117 `SPELL_AURA_MOD_MECHANIC_RESISTANCE` (n=1) — **(C)** *(partial: spell-wide arm done, per-effect arm missing)*

*Row reason: "◌-log" — stale, and incomplete.*

- **C++**: SpellAuras.cpp:178 `HandleNoImmediateEffect` — "implemented in
  `Unit::MagicSpellHitResult`". That function (Unit.cpp:4043-4058) adds **two** terms:
  ```
  if (const int32 mechanic = int32(spell->Mechanic))
      chance += victim->GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_MECHANIC_RESISTANCE, mechanic);
  float effects = 0.0f;
  for (uint32 i = EFFECT_INDEX_0; i < MAX_EFFECT_INDEX; ++i) {
      if (!spell->Effect[i]) continue;
      if (const int32 mechanic = int32(spell->EffectMechanic[i])) {
          const float resist = victim->GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_MECHANIC_RESISTANCE, mechanic);
          if (resist > effects) effects = resist;   // MAX, not sum
      }
  }
  chance += effects;
  ```
- **Rust**: only the first term. `crates/world-core/src/world.rs:28975-28981` inside
  `spell_hit_result`:
  `if spell.mechanic != 0 { resist_chance += … modifier_total(target, MOD_MECHANIC_RESISTANCE,
  spell.mechanic) }` with `const MOD_MECHANIC_RESISTANCE: u32 = 117` at `world.rs:28946` (id verified
  against SpellAuraDefines.h:252 — and note `world/map_data_reads.rs:2003` already carries a comment
  warning that 117 was once confused with 77). The per-effect max loop has no counterpart, though
  `spell.effect_mechanic` is loaded (`spells.rs:311`, `spells.rs:1483`) and used elsewhere
  (`spell_math.rs:544-548`).
- **Measured reach**: 35 spells carry aura 117. Held: **20573 Hardiness (orc racial, misc 12 stun) =
  2756 characters**, 12300 Iron Will = 53, 14522 Unbreakable Will = 34, 19290 Surefooted (misc 11
  snare + 7 root) = 27, 9453 Unyielding Faith = 5. Mechanic placement in `spell_template` decides how
  much the missing arm costs: snare (11) 64 spell-wide vs **98 effect-only**; interrupt (26) 7
  spell-wide vs **42 effect-only**; root (7) 75 vs 9; stun (12) 180 vs 6; silence (9) 29 vs 2. So
  Surefooted's snare resistance and Concentration Aura's / Focused Casting's interrupt resistance are
  effectively dead, while Hardiness's stun arm mostly works.
- **Owning file**: `crates/world-core/src/world.rs` (`spell_hit_result`) — **needs the world.rs lock**.

---

# Findings to file

Six new findings. Two more (C) rows — aura 168 and aura 68 — are already tracked as
`DISPATCH_COVERAGE_AURAS#F58` and `DISPATCH_COVERAGE_AURAS#F18` and must **not** be double-filed.

## → append to `reports/parity/combat__Unit_RollMeleeOutcome.md` (next free number: F7)

```markdown
### FILED AS `combat__Unit_RollMeleeOutcome#F7` — F7: Every player victim gets a 5% parry band; nothing ports the SPELL_EFFECT_PARRY gate [severity: major] [reachability: 20424 of 21811 live characters]
- C++: parry is a learned capability, not a universal one. `Spell::EffectParry`
  (src/game/Spells/SpellEffects.cpp:4894) does `m_caster->SetCanParry(true)`; `Unit::SetCanParry`
  (Entities/Unit.cpp:3043) re-runs `Player::UpdateParryPercentage`, which (Entities/StatSystem.cpp:465)
  starts `real = 0.0f` and only assigns `5.0f + GetTotalAuraModifier(SPELL_AURA_MOD_PARRY_PERCENT)`
  *inside* `if (CanParry())`, then stores `m_modParryChance = real`. `Unit::GetParryChance`
  (Unit.cpp:3433) is `(TYPEID_UNIT ? 5.0f : 0.0f) + m_modParryChance`, so an untrained player is 0.
  `Unit::CalculateEffectiveParryChance` (Unit.cpp:3267) then short-circuits at `chance < 0.005f`, and
  `Unit::RollMeleeOutcomeAgainst` (Unit.cpp:2742) only sets the die side
  `if (pVictim->CanParryInCombat(this))` — `CanParryInCombat` (Unit.cpp:3085) additionally requires
  not-disarmed, not-casting, and a usable BASE_ATTACK or OFF_ATTACK weapon.
- Rust: crates/world-core/src/combat.rs:321-334 opens the parry band unconditionally —
  `(5.0 + side.bonus_parry + diff * parry_factor).max(0.0)` — gated only on `side.behind`,
  `side.victim_stunned` and `side.ranged`. `MeleeSide` (combat.rs:57-119) carries no can-parry
  predicate and `MapState::melee_side` (crates/world-core/src/world.rs:59167-59200) supplies none,
  unlike `block_chance` (world.rs:59454) which returns 0.0 early for a non-blocker. The only
  `can_parry` expression in the tree, crates/world-core/src/update/player_create.rs:171
  (`matches!(player.class, 1 | 2 | 3 | 4 | 7) && main.is_some()`), reaches only the paperdoll
  (`combat::paperdoll_percentages`), never `roll_melee`/`roll_ability_hit`.
- Difference: every mage, priest, warlock, druid and shaman — and every martial-class character who
  has not trained Parry — mitigates 5% of incoming melee swings and weapon abilities that upstream
  would let land. Measured: spell 3127 is taught by wrapper 3128 from 87 trainer rows
  (warrior@6 / paladin@8 / hunter@8 / rogue@12, no shaman) and is held by 1387 of 21811 characters,
  so **20424 characters carry a parry band upstream gives them 0%**. Secondary, display-only:
  player_create.rs:171 lists class 7 (shaman) among parry classes, but zero shamans hold 3127 and no
  shaman trainer teaches 3128. Also missing from the gate: the disarm, in-cast, and
  has-a-usable-weapon conditions of `CanParryInCombat`. Creature side is correct (upstream's flat +5
  for TYPEID_UNIT), and no creature_template row in the live DB sets CREATURE_EXTRA_FLAG_NO_PARRY.
- Suggested fix: add a `can_parry: bool` to `MeleeSide` alongside the existing `block_chance`
  convention and zero the band when false; fill it in `melee_side` from
  `player.spells.contains(&3127)` plus `CanParryInCombat`'s weapon/disarm/casting conditions
  (creatures stay `true`, since no live template carries NO_PARRY). Re-point
  player_create.rs:171 at the same predicate so the paperdoll and the hit table cannot disagree, which
  also drops the incorrect shaman arm.
```

## → append to `reports/parity/spells__SpellEffects_misc.md` (next free number: F5)

```markdown
### FILED AS `spells__SpellEffects_misc#F5` — F5: SPELL_EFFECT_PROFICIENCY sends no SMSG_SET_PROFICIENCY [severity: minor] [reachability: 21810 of 21811 characters]
- C++: `Spell::EffectProficiency` (src/game/Spells/SpellEffects.cpp:2317-2335) ORs the spell's
  `EquippedItemSubClassMask` into the player's `m_WeaponProficiency` / `m_ArmorProficiency` and calls
  `player->SendProficiency(ITEM_CLASS_WEAPON|ITEM_CLASS_ARMOR, mask)`. `Player::SendProficiency`
  (Entities/Player.cpp:17119) writes `SMSG_SET_PROFICIENCY` (`uint8 itemClass; uint32 subclassMask`).
  Proficiency spells are `SPELL_ATTR_PASSIVE`, so they are cast at learn time and re-cast on every
  login — upstream emits these packets on each character login.
- Rust: `rg -n "SET_PROFICIENCY|0x0127|SendProficiency|proficiency" crates/ bin/` finds only the
  `EQUIP_ERR_NO_REQUIRED_PROFICIENCY` result code (crates/world-core/src/inventory.rs:21) and the
  skill-based equip gate (inventory.rs:207-213). Effect 60 has no arm in the effect dispatch and no
  packet is ever sent.
- Difference: the mask itself has no other server reader in classic (the only consumers of
  `GetWeaponProficiency`/`GetArmorProficiency` are the two `SendProficiency` calls), and the equip
  veto is skill-driven in both trees, so gameplay gating is unaffected. What diverges is the wire:
  the 1.12 client never learns which item subclasses this character may use, so its bag/character-pane
  usability shading and equip prediction are wrong. 28 spells carry effect 60; 9125 (armor Generic),
  2382 (weapon Generic) and 9078 (Cloth) are each held by 21810 of 21811 live characters, so every
  login is short at least three packets.
- Suggested fix: add a PROFICIENCY arm to the effect dispatch that accumulates the two masks on the
  `Player` and emits `SMSG_SET_PROFICIENCY` (0x0127, `u8 item_class` + `u32 subclass_mask`), and
  replay both masks at login the way the passive re-cast does upstream.
```

## → append to `reports/parity/spells__SpellEffects_dispel_threat.md` (next free number: F4)

```markdown
### FILED AS `spells__SpellEffects_dispel_threat#F4` — F4: EffectDispelMechanic matches only the spell-wide Mechanic, never EffectMechanic [severity: major] [reachability: Escape Artist, 2149 characters]
- C++: `Spell::EffectDispelMechanic` (src/game/Spells/SpellEffects.cpp:2502-2522) selects holders with
  `iter->second->HasMechanic(mechanic)`. `SpellAuraHolder::HasMechanic`
  (src/game/Spells/SpellAuras.cpp:5788-5797) returns true for `m_spellProto->Mechanic == mechanic`
  **or** `m_spellProto->EffectMechanic[i] == mechanic` on any applied aura slot.
- Rust: crates/world-core/src/world.rs:24281 `MapState::dispel_mechanic` filters with
  `.is_some_and(|spell| spell.mechanic == mechanic)` — the per-effect half is absent, although
  `SpellTemplate::effect_mechanic` exists (crates/world-core/src/spells.rs:311) and is loaded
  (spells.rs:1483) and is already used for the immunity path (world/spell_math.rs:544-548).
- Difference: the snare and root mechanics are carried almost entirely per-effect in 1.12. Measured in
  `vanilla.spell_template`: mechanic 11 (snare) appears spell-wide on 64 spells but effect-only on 98,
  including Frostbolt (116), Cone of Cold (120), Hamstring (1715), Wing Clip (2974) and every
  `Chilled` proc; mechanic 7 (root) is 75 spell-wide vs 9 effect-only. Escape Artist (20589, gnome
  racial, misc 7 and 11, held by 2149 of 21811 live characters) therefore fails against exactly the
  snares it exists to break. Tremor Totem Effect (8146) and Undo Crowd Control (22890/22891) are
  affected the same way.
- Suggested fix: extend the `dispel_mechanic` filter to `spell.mechanic == mechanic ||
  spell.effect_mechanic.iter().any(|&m| m == mechanic)`, matching `HasMechanic`. (Upstream additionally
  requires the slot's aura to be applied; the port's aura book only holds applied auras, so the simple
  `any` is equivalent here.)
```

## → append to `reports/parity/spells__Unit_SpellHitResult.md` (next free number: F2)

```markdown
### FILED AS `spells__Unit_SpellHitResult#F2` — F2: MOD_MECHANIC_RESISTANCE omits the per-effect EffectMechanic term [severity: minor] [reachability: Surefooted/Concentration Aura arms fully dead]
- C++: `Unit::MagicSpellHitResult` (src/game/Entities/Unit.cpp:4043-4058) adds two independent terms:
  the spell-wide `if (const int32 mechanic = int32(spell->Mechanic)) chance +=
  GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_MECHANIC_RESISTANCE, mechanic);` and then a loop over
  the three effects taking the **maximum** (not the sum) of
  `GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_MECHANIC_RESISTANCE, spell->EffectMechanic[i])`,
  added as `chance += effects`.
- Rust: crates/world-core/src/world.rs:28975-28981 in `spell_hit_result` implements only the first
  term — `if spell.mechanic != 0 { resist_chance += … modifier_total(target,
  MOD_MECHANIC_RESISTANCE, spell.mechanic) }` (`const MOD_MECHANIC_RESISTANCE: u32 = 117`,
  world.rs:28946; id correct per SpellAuraDefines.h:252). No loop over `spell.effect_mechanic`, which
  is loaded (crates/world-core/src/spells.rs:311, :1483) and used elsewhere
  (world/spell_math.rs:544-548).
- Difference: which resistances work depends entirely on where the DB puts the mechanic. Measured in
  `vanilla.spell_template`: mechanic 11 (snare) 64 spell-wide vs 98 effect-only; mechanic 26
  (interrupt) 7 vs 42; mechanic 9 (silence) 29 vs 2; mechanic 7 (root) 75 vs 9; mechanic 12 (stun)
  180 vs 6. So Surefooted's (19290/19294/24283, misc 11 + 7; 27 holders) snare resistance and the
  interrupt-resistance arms of Concentration Aura (19746, misc 26 + 9) and Focused Casting
  (14743/27828) are effectively inert, while Orc Hardiness (20573, misc 12, 2756 holders) mostly
  works by luck of the data layout.
- Suggested fix: after the existing spell-wide add, fold in `spell.effect_mechanic.iter().filter(|&&m|
  m != 0).map(|&m| modifier_total(target, MOD_MECHANIC_RESISTANCE, m)).max()` and add it — the MAX,
  not a sum, to match upstream's `if (resist > effects) effects = resist`.
```

## → append to `reports/parity/auras__SpellAuras_shapeshift_mount.md` (next free number: F5)

```markdown
### FILED AS `auras__SpellAuras_shapeshift_mount#F5` — F5: SPELL_AURA_FEATHER_FALL (105) sends no movement packet to the client [severity: minor] [reachability: Slow Fall 130, 225 characters]
- C++: `Aura::HandleAuraFeatherFall` (src/game/Spells/SpellAuras.cpp:1670-1677) calls
  `GetTarget()->SetFeatherFall(apply)`. `Unit::SetFeatherFall` (src/game/Entities/Unit.cpp:12751-12790)
  branches on `IsClientControlled()`: a non-controlled unit toggles `MOVEFLAG_SAFE_FALL` in
  `m_movementInfo`; a client-controlled player is sent `SMSG_MOVE_FEATHER_FALL` /
  `SMSG_MOVE_NORMAL_FALL` carrying the session order counter (registered with the anticheat via
  `OrderSent`), and on disable also gets `SetFallInformation(0, GetPositionZ())`; anything else
  broadcasts `SMSG_SPLINE_MOVE_FEATHER_FALL` / `SMSG_SPLINE_MOVE_NORMAL_FALL` to the observer set.
- Rust: the fall-damage exemption IS ported — crates/world-core/src/world.rs:60352-60365
  `handle_fall` returns early on `has_kind(guid, AURA_FEATHER_FALL /* 105 */) || has_kind(guid,
  AURA_HOVER /* 106 */)`. The movement side is not: the only sender in the tree is
  `MapState::creature_set_feather_fall` (crates/world-core/src/world.rs:34494), which emits the
  *spline* opcodes and is reachable only from a content script
  (crates/content/src/world_scripts/item_scripts.rs:404). No aura apply/remove path calls it, and the
  player-controlled `SMSG_MOVE_FEATHER_FALL` / `SMSG_MOVE_NORMAL_FALL` pair does not exist.
- Difference: a player under Slow Fall / Levitate keeps normal client-side gravity and landing
  prediction; only the server-side damage is suppressed, so the client plays the full-speed descent
  and land. The unset `MOVEFLAG_SAFE_FALL` on non-controlled units also means the flag never reaches
  observers. 14 spells carry aura 105; Slow Fall (130) is a level-12 mage ability — inside the M4.i
  tier — held by 225 live characters, Levitate (1706) by 190.
- Suggested fix: hook aura 105 apply/remove into an aura side-effect that mirrors `Unit::SetFeatherFall`
  — the client-controlled `SMSG_MOVE_FEATHER_FALL`/`SMSG_MOVE_NORMAL_FALL` pair for players (with the
  fall-information reset on disable) and the existing spline pair for everything else — reusing
  `creature_set_feather_fall`'s sender.
```

## → append to `reports/parity/auras__SpellAuras_handlers.md` (next free number: F3)

```markdown
### FILED AS `auras__SpellAuras_handlers#F3` — F3: HandleInterruptRegen's forced-combat arm is ported for Bloodrage but not Enrage (5229) [severity: minor] [reachability: 125 characters]
- C++: `Aura::HandleInterruptRegen` (src/game/Spells/SpellAuras.cpp:5109-5118) is spell-id-gated:
  `if (GetSpellProto()->Id != 5229 && GetSpellProto()->Id != 29131) return;` then
  `GetTarget()->SetInDummyCombatState(apply)`. `Unit::SetInDummyCombatState`
  (src/game/Entities/Unit.cpp:8173-8182) calls `SetInCombatState(false)` on apply, raising
  `UNIT_FLAG_IN_COMBAT` for the buff's duration. This is separate from the aura's other effect, the
  rage-decay hold at `Player::RegenerateAll` (Entities/Player.cpp:2313).
- Rust: the rage-decay hold is ported (crates/world-core/src/world.rs:20703-20706, `const
  INTERRUPT_REGEN: u32 = 94` at world.rs:20674). The forced-combat arm exists only for Bloodrage:
  crates/content/src/spells/warrior.rs:63-67 `ctx.force_combat_for_aura(SPELL_BLOODRAGE /* 29131 */)`,
  and `rg -n "force_combat_for_aura" crates/` returns that single call site. Druid Enrage's port
  (crates/world-core/src/world.rs:23787 → `druid_enrage`, world.rs:23916) only casts the 25503 armour
  reduction; nothing puts the druid in combat.
- Difference: a bear-form druid who presses Enrage stays out of combat in the port, so he can keep
  eating/drinking, mount, and regenerate health — upstream flags him in combat for the buff. 4 spells
  carry aura 94; 5229 Enrage is held by 125 of 21811 live characters. (17057 Furor and 27795 Spirit of
  Redemption correctly get only the rage-decay arm — upstream's id gate excludes them.)
- Suggested fix: add a druid `AuraScript` for 5229 mirroring `content::spells::warrior::Bloodrage`
  (`on_apply` → `force_combat_for_aura(5229)`); no world.rs change is required.
```

---

# Batches

Ordered cheapest-and-most-reachable first, grouped by owning file. `world.rs` items are marked —
only one agent may hold `crates/world-core/src/world.rs`.

### Batch 1 — content crate only, no lock, no shared file (1 item)
1. **aura 94 / Enrage forced combat** → `crates/content/src/spells/druid.rs`.
   New `AuraScript` copied from `warrior.rs:63-67`. Reach 125 characters. Smallest change in the set.

### Batch 2 — `crates/world-core/src/world.rs` (needs the lock), ordered by reach × cheapness
2. **effect 22 / parry gate** → `combat.rs` (`MeleeSide` + `avoidance`) **and** `world.rs`
   (`melee_side`) **and** `update/player_create.rs`. Reach **20424 of 21811 characters**. Highest
   gameplay impact in this triage; do it first inside the lock.
3. **effect 108 / dispel-mechanic per-effect** → `world.rs:24281` `dispel_mechanic`. One predicate.
   Reach 2149 characters (Escape Artist) against the four most common snares in the game.
4. **aura 117 / mechanic-resistance per-effect max** → `world.rs:28975` `spell_hit_result`. One loop.
   Reach 2756 characters hold Hardiness; Surefooted / Concentration Aura arms currently inert.
5. **aura 105 / feather-fall movement packet** → `world.rs` aura side effects + a sender beside
   `world.rs:34494`. Reach 225 (Slow Fall) + 190 (Levitate). Needs a new client-controlled opcode pair.
6. **aura 68 / MOD_STALKED dynflag** → already `DISPATCH_COVERAGE_AURAS#F18`; needs a player
   `dynamic_flags` field plus per-observer masking in the update builder — the largest world.rs item.
   Reach 335 (Hunter's Mark).

### Batch 3 — `crates/world-core/src/world/aura_state.rs` (no world.rs lock)
7. **aura 168 / DoT-apply creature-type multiplier** → already `DISPATCH_COVERAGE_AURAS#F58`;
   one line at `aura_state.rs:420-421`. Reach 3229 characters (troll Beast Slaying).

### Batch 4 — wire/session surface
8. **effect 60 / SMSG_SET_PROFICIENCY** → effect dispatch in `world.rs` (lock) + a new packet +
   a login replay. Reach 21810 characters but the impact is client-side display only, so it sits last.

---

# BURNDOWN.tsv state changes

Only rows already in `reports/parity/BURNDOWN.tsv` whose state this evidence changes.

```
auras__SpellAuras_shapeshift_mount#F4	DUP	DISPATCH_COVERAGE_AURAS#F18 — same defect (nothing writes UNIT_DYNFLAG_TRACK_UNIT; `rg -n "TRACK_UNIT" crates/` = 0 hits at 8b5e15ad). The current ACK rests solely on docs/porting/M4I_AUDIT.md:107 `| 68 | MOD_STALKED | 1 | ◌ minimap marker, client-side |`, which is a status marker in the coverage table, NOT an entry in that file's "Intentional divergences" section — that section holds exactly one entry (environmental fire absorb) and its preamble reads "Anything not listed here is a bug, not a choice … reachability arguments do not retire work". No UPSTREAM_SYNC.md "Missing — owners" row covers it either.	The `◌` reason is also factually wrong, not merely undocumented: Aura::HandleAuraModStalked (SpellAuras.cpp:3079) is a SERVER-side SetFlag(UNIT_DYNAMIC_FLAGS, UNIT_DYNFLAG_TRACK_UNIT), with two further server consumers — Object.cpp:606-611 masks the bit per observer, Unit.cpp:8556-8559 reveals a stealthed/invisible marked target to its marker. Reach: 7 carriers; Hunter's Mark 1130 held by 335 of 21811 live characters, 14323 by 260, Mind Vision 2096 by 241. Keep the work under DISPATCH_COVERAGE_AURAS#F18 (OPEN, Batch D there); this row should stop claiming an acknowledgement that was never recorded.
```
