# Spells — upstream triage

Slice: `src/game/Spells`, range `4d42ae0b..ead2f062b`.
Oracle: `../mangos-classic` (HEAD not moved; `git show`/`log` only).
Port: `.` (read-only).
Reachability queried against `postgres://mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla`, SELECT only.

counted: 27 of 27

Every commit was classified on its diff, not its subject. Three subjects are actively misleading and are
called out below (`bf5522146`, `5e645778b`, `38705808a`).

---

## PORT (highest risk first)

| SHA | Subject | Rust counterpart | Risk | Why |
|---|---|---|---|---|
| `f881698aa` | Spell: Fill amount for aura shapeshift in order to have data for displayid restore | `crates/world-core/src/world.rs` — `AURA_TRANSFORM` removal arm (:66943, :66959), shapeshift-removal arm (:67583-67592), `transform_unit` (:68236), `native_display_id` (:67762) | **high** | **The port has this bug and a superset of it.** See "Port may share the bug" — this is the headline finding of the slice. |
| `8b8406979` + `12bc8ce1a` | Spell: Add all per-zone area fishing requirements / Add missing break to fishing req | `crates/world-core/src/world.rs` `summon_fishing_bobber` (:41549), gate would sit beside the `NotFishable` check at :41565-41582 | medium | A **new cast-time** gate: `TARGET_LOCATION_CASTER_FISHING_SPOT` now fails `SPELL_FAILED_LOW_CASTLEVEL` when `GetSkillValue(SKILL_FISHING)` is under a hardcoded per-(map, zone, area) bracket (0 / 55 / 130 / 205 / 330). This is **additive to**, not a replacement for, `skill_fishing_base_level` — upstream still keeps that at loot time in `GameObject::Use` (GameObject.cpp:1756), and so does the port (`world.rs`:41734, `fishing_state.rs`:38). The port therefore lets a 0-skill character cast a bobber in Eastern Plaguelands (bracket 330); it just always fails the catch. Carry the two together — `12bc8ce1a` is the fall-through fix for maps 43/48 (Wailing Caverns / Blackfathom), which without it inherit 205 instead of 55. |
| `63ba563e1` | Hunter: Reimplement script for tame beast and add level check | no counterpart — `crates/world-core/src/world.rs` `tame_creature` (:38625) and the `13535` dummy arm (:28294) are the only Tame Beast code | medium | Adds `OnCheckCast` on 1515: no unit target → `SPELL_FAILED_BAD_IMPLICIT_TARGETS`; `target->GetLevel() > caster->GetLevel()` → `SPELL_FAILED_HIGHLEVEL`. The port has **no cast-time gate at all** on 1515 — a hunter can channel-tame a beast above their own level, and `tame_creature` will hand them the pet. The commit's other half (folding `TameBeastChannel` into a combined `SpellScript`+`AuraScript`) is a relocation; the level gate is the behaviour. |
| `5e645778b` | Warrior: Move intimidating shout to spell script **and add it to three creature spells** | `crates/content/src/spells/warrior.rs` — `IntimidatingShout` (:99), bound at :144 | medium | **Subject is wrong: the sql adds two rows, not three** — `(5246,'spell_intimidating_shout')` and `(19134,'spell_intimidating_shout')`. The C++ half is a pure relocation out of `Spell::OnCheckTarget` and the port already implements the rule for 5246. The live delta is **19134** (the creature Intimidating Shout, same shape: `effect1=64`, `effect2/3=6`, `targetA = 6/22/22`), which the port does **not** bind. Reach: **11 `creature_ai_scripts` rows** cast 19134; on each, the primary target currently receives both the focused disorient *and* the area cower instead of only the former. One line: `registry.bind_spell(19134, Box::new(IntimidatingShout));` beside :144. |
| `4fa5e7726` | [z2833] Implement effect inverse mask for spell_threat | `crates/world-core/src/spells.rs` `ThreatMod` (:1504) + loader (:2050); `crates/world-core/src/world/threat_state.rs` `handle_threat_spells` (:346) | low | Adds `spell_threat.InverseEffectMask` and gates each target with `CanCauseThreatOnMask(ihit->effectHitMask)`. The port's `ThreatMod` has three fields (no mask) and `handle_threat_spells` takes a flat `hit_targets: &[ObjectGuid]` with **no per-target effect hit mask** — implementing the gate needs that mask plumbed, which is the real cost, not the column. **Provably inert on current data:** the column already exists in the port's schema (`0001_initial_schema.sql`:2718, re-added by `0007_classicdb_4833_cls_rework.sql`:24) and **0 of 111 `vanilla.spell_threat` rows** have it non-zero. Upstream's own `sql/base/mangos.sql` ships it defaulted to 0 and sets no row either. So this is mechanism-for-future-data; the only live effect today is the reworded `outErrorDb` string. |

### DO NOT CARRY — `20cbeb408` (Mage: Remove now redundant arcane concentration impl)

Upstream deletes the `ArcaneConcentration` `OnCheckProc` script and its five `spell_scripts` rows
(11213, 12574-12577), on the grounds that a generic mechanism now covers it.

**The port must not follow, because the generic mechanism is exactly where the port diverges.**
Upstream's generic gate is `IsSpellProcEventCanTriggeredBy` (`UnitAuraProcHandler.cpp`:608):

```
if (data.spell->m_IsTriggeredSpell)
    if (!…HasAttribute(SPELL_ATTR_EX3_NOT_A_PROC) && !spellProto->HasAttribute(SPELL_ATTR_EX3_CAN_PROC_FROM_PROCS))
        return SPELL_PROC_TRIGGER_FAILED;
```

— i.e. **any** triggered spell is blocked, which in classic swallows every channel's per-tick damage
(Arcane Missiles' 7268 etc.), making the script redundant.

The port's counterpart (`crates/world-core/src/world.rs`:43218-43234) keys on
`self.sim.melee.in_proc` — a *cascade* flag set only inside the proc-firing block
(`world.rs`:43376, restored :43505) — **not** on "is this cast triggered". A channel's periodic
triggered damage does not set `in_proc`, so the port's generic gate lets it through. The
`ArcaneConcentration` script (`crates/content/src/spells/mage.rs`:38-50) is therefore load-bearing
here and the deletion would restore the bug.

Secondary finding worth its own ticket: **`in_proc` (cascade-scoped) vs `m_IsTriggeredSpell`
(cast-scoped) is a general proc-gate divergence**, not specific to Clearcasting. I did not measure
its full reach.

---

## Port may share the bug

### `f881698aa` — the port has no `RestoreDisplayId` ladder at all (HIGH)

Upstream's fix is one line — `GetModifier()->m_amount = displayId` when a shapeshift applies — but
it only makes sense as the *feed* for `Unit::RestoreDisplayId` (`src/game/Entities/Unit.cpp`:10234-10257),
which restores a model in strict priority:

1. an active **transform** aura → its `m_amount` (plus the creature template's scale);
2. else an active **shapeshift** aura → its `m_amount` — **the value this commit finally fills**;
3. else `GetNativeDisplayId()`.

Before the fix, step 2 read 0 and fell through to step 3.

**The port has no step 1 and no step 2.** Every model-restore path goes straight to
`native_display_id` (`crates/world-core/src/world.rs`:67762 — race/gender DBC for players, template
`display_id` for creatures):

- `crates/world-core/src/world.rs`:66943 and :66959 — `AURA_TRANSFORM` removal (both the
  script-customisation arm and the player arm) → `let native = self.native_display_id(holder); … set_unit_display(holder, native)`
- `crates/world-core/src/world.rs`:67585 — shapeshift removal → same
- `crates/world-core/src/world.rs`:68236 — `transform_unit`'s creature un-morph → `creature.display_id`

And on the apply side (`world.rs`:67488-67499) the shapeshift display id is computed from the form
each time and **never stored on the aura**, so there is nothing for a restore ladder to read even if
one existed.

Observable symptom, both directions:

- A druid in Cat/Bear form takes any `AURA_TRANSFORM` (Orb of Deception, Savory Deviate Delight,
  Noggenfogger, a boss polymorph). When the transform ends, the port sets the **humanoid race model**
  while the form aura is still active. Upstream post-fix restores the cat/bear model.
- Symmetrically, dropping form while a transform is still up sends the race model instead of the
  transform's.

Reach: **219 spells carry `SPELL_AURA_TRANSFORM` (56)** and **37 carry `SPELL_AURA_MOD_SHAPESHIFT` (36)**
in `vanilla.spell_template`; any overlap in time hits it. The port also cannot express the transform
priority when two transforms overlap.

Suggested shape: a single `restore_display_id(holder)` helper implementing upstream's three-step
ladder, called from all four sites above, with the shapeshift display id stashed on the aura at
apply. That is the carry — not the one-line `m_amount` assignment.

### `b1906186b` + `aa7ddd2d9` — the port's `CMSG_GAMEOBJ_USE` has one gate where upstream now has nine

These two commits move gates *out* of `SpellHandler.cpp` and into `GameObject::CanUseNow`
(`src/game/Entities/GameObject.cpp`), so within this slice they are pure deletions — see
DEFERRED-LAND. But the net upstream state is worth recording, because the port is **more permissive
than upstream was either before or after**.

`crates/world-core/src/world.rs` `gameobject_use` (:62128) has exactly one gate, `GO_FLAG_IN_USE`,
and its own doc comment already concedes the rest: *"The sibling `GO_FLAG_NO_INTERACT` /
`GO_FLAG_LOCKED` gates on the same handler are still unported and tracked separately."*
`gameobject_use_unchecked` (:62147) adds only a 10-yard distance check.

`GameObject::CanUseNow` at oracle HEAD gates on: chair slot distance; summoning-ritual
`NOT_IN_COMBAT_ONLY_PEACEFUL` + owner-group membership; mounted-and-cannot-unmount; shapeshifted
without `SHAPESHIFT_FLAG_CAN_NPC_INTERACT`; `!IsUsableInCombat() && IsInCombat()`;
`CannotBeUsedUnderImmunity()` + `UNIT_FLAG_IMMUNE`; and `GO_FLAG_LOCKED && !GetSpellForLock(player)`.

Note the last one is itself a **semantic change** made by `b1906186b`: the old handler refused a
`GO_FLAG_LOCKED` object unconditionally; `CanUseNow` allows it when the player has the lock spell.
Reach for the missing LOCKED gate alone: **110 templates with `flags & 2`, 439 live spawns** in
`vanilla.gameobject`. Whoever picks this up should port `CanUseNow` as a whole, in the GameObject
slice, not transcribe the handler deletions.

---

## DEFERRED-LAND

| SHA | Subject | Unbuilt symbol | Note |
|---|---|---|---|
| `cec5d348b` | Spell: Remove drain spell log from power burn based on evidence | `SMSG_SPELLLOGEXECUTE` / `m_spellLog` | **LANDED 2026-08-06.** The spell-log subsystem is built (`crates/world-core/src/world/spell_log.rs`, the `SpellLog` port; wire bytes in `crates/wire/src/spell_log.rs`). `effect_power_drain` emits its `SPELL_EFFECT_POWER_DRAIN` block; `effect_power_burn` emits nothing, i.e. the post-fix shape. Pinned by `power_drain_logs_its_block_and_power_burn_logs_nothing`, which mutation-checks: adding a drain block to the burn handler fails exactly that test. |
| `01f539619` | Disable SetFacingTo to prevent animation interruption during channel (#827) | `SPELL_ATTR_EX_TRACK_TARGET_IN_CHANNEL` re-facing | Upstream drops the `SetFacingTo` (packet) and keeps `SetOrientation` (server-side) in `Spell::update`'s channel branch. The port's channel state (`crates/world-core/src/world/cast_state.rs`, `channels` :50) does **no orientation update during a channel at all** — grep for `orientation` in that file returns nothing. Whoever builds the tracking arm must build it in the post-fix shape (orientation only, no facing packet). |
| `38705808a` | Add threat wipe to gahzrilla slam | scripted knock-away threat-reduction family | Two things. (1) The port has **no arm of this family**: none of 10101/18103/18670/18813/18945/19633/20686/22920/23382/25778 appears anywhere in `crates/`, and `script_effect` (`world.rs`:28653) has one hardcoded arm (Judgement 20271) plus a script/dbscript tail. Thirteen spells' `modifyThreatPercent` is a standing gap. (2) **The commit is dead code upstream as shipped, so there is nothing to gain by carrying it in isolation.** `EffectScriptEffect` runs only for effect 77 (`SpellEffects.cpp`:135), and spell **11902 Gahz'rilla Slam has effects `58, 98, 0`** — no 77 — both in the port's DB and in upstream's own `sql/base/dbc/original_data/Spell.sql` (verified: the row is `…,-1,0,0,58,98,0,…`; `cmangos_fixes/Spell.sql` has no 11902 row). The `case 11902` can never be reached. |
| `c2d43df41` | Reimplement Mend Pet using spell script | `Unit::HandleOverrideClassScriptAuraProc` | Moves Improved Mend Pet (override-class-script ids 4086/4087 → trigger 24406) out of the proc handler into a Hunter `AuraScript`. The port has an `SPELL_AURA_OVERRIDE_CLASS_SCRIPTS` *reader* (`world.rs`:6578-6597) but **no `HandleOverrideClassScriptAuraProc` equivalent**; 4086/4087/24406 appear nowhere in `crates/`. Behaviour is unchanged upstream apart from `triggerTarget` becoming explicit, so this is a relocation to mirror once the proc handler exists. |
| `0952fb28d` | [Hunter] Fix 'Taming the Beast' issues | the hunter taming-quest spells | Adds `TamingPetRodAura` on 19678 &co: on apply the tamed beast `MoveFollow`s the hunter; on `AURA_REMOVE_BY_EXPIRE` it `ForcedDespawn`s. The port implements **none** of the **24 `Tame *` quest spells** (19548-19700) present in `vanilla.spell_template`. Whole quest chain is a content gap; carry the script with it. |
| `f8ce5c311` | [z2835] Refactor PetAI | pet autocast / `CheckPetCast` | Within `src/game/Spells` this is a **pure deletion**: `Spell::CheckPetCast` and `Spell::CanAutoCast` move verbatim to `PetAI`, and `IsPossessCharmType` (whose classic body was a `case 999999` warning-suppressor, always false) is renamed to `IsSpellNeedSendOnObjectUpdate` returning true only for **39123, which does not exist in vanilla data** (0 rows). The commit's substance is 567 lines of `src/game/AI/BaseAI/PetAI.cpp` plus DB-driven pet spell lists — **belongs to the AI slice**, not here. |
| `aa7ddd2d9`, `b1906186b` | GameObject: Add CanUseNow logic … / Add rest of CanUseNow for GO checks | `GameObject::CanUseNow` | Deletions from `SpellHandler.cpp` only; the added logic is in `src/game/Entities/GameObject.cpp`. See "Port may share the bug" for the state of the port's gate and the 439-spawn reach. |

---

## OUT-OF-SCOPE

| SHA | Subject | Why |
|---|---|---|
| `bf5522146` + `137de11cb` | fix(spells): use std::equal for SpellVisual array comparison / Fix port compilation | **Subject describes a TBC change back-merged into classic and then reverted.** `bf5522146` swapped `entry->SpellVisual == entry2->SpellVisual` for `std::equal(begin(…), end(…), …)` — correct where `SpellVisual` is `uint32[2]` (TBC), but classic's `SpellEntry::SpellVisual` is a **scalar** (`src/game/Server/DBCStructure.h`:782), so `137de11cb` reverted it two commits later. Net classic delta: a reflowed comment. Independently, the port already knows this variable is dead: `crates/world-core/src/spells.rs`:3705 — *"(The reference also derives a `visual` alias here and never reads it.)"*. Nothing to do. |
| `137de11cb` (second hunk) | Fix port compilation | Also reverts `SpellAuraHolder::RefreshHolder`'s `ForceUpdateAuraDuration()` back to `UpdateAuraDuration()`, because `ForceUpdateAuraDuration` is TBC-only. **This retires `90f155e1c` ("Fix buggy display of aura max duration on refresh") from the parent report's PORT list — it is a net no-op in classic.** The port's `send_aura_duration` (`crates/world-core/src/world/aura_state.rs`:302) already mirrors classic's `UpdateAuraDuration` exactly (`GetAuraSlot() >= MAX_AURAS` early-out included). The third hunk is a header-only `CheckTarget` signature sync (`bool neutralFlagFill`) whose `.cpp` side landed with `920879bb2`. |
| `09b26c989` | Fix aura removal of tracking from tracker button | Narrows the `SPELL_ATTR_EX_NO_AURA_ICON` (0x10000000) refusal in `HandleCancelAuraOpcode` to spare `SPELL_AURA_TRACK_RESOURCES` (45). **The port never implemented that gate** — `cancel_aura` (`crates/world-core/src/world/aura_state.rs`:2158) documents the omission at :2156-2157 — so the tracking buttons already cancel, i.e. the port is already post-fix for the bug named. Exact reach of upstream's bug: **2 spells**, 4152 Detect Elven Gems and 11992 Detect Gahz'ridian (the only rows with both `attributesex & 0x10000000` and aura 45; Find Herbs/Minerals/Treasure carry `attributesex = 32`). Standing, unrelated divergence to leave acknowledged: the port is more permissive than post-fix upstream for the other 931 `NO_AURA_ICON` spells. |
| `b37631fd4` | Spell: Swap hook use to fix functionality | Swaps the `Aura::OnDamageCalculate(victim, attacker, …)` parameter names so the forwarded script call is no longer inverted. **The port's hook already has the correct order** — `AuraScript::calc_damage(ctx, caster, target, …)` with `caster` = healer, `crates/content/src/spells/paladin.rs`:55-79. And the only classic consumer that reads `attacker` is `BlessingOfLight`'s `GetAura(38320)` (Improved Blessing of Light), a **TBC spell with 0 rows in `vanilla.spell_template`** — which the port's own doc comment at `paladin.rs`:41-42 already states. Double no-op. |
| `e39543ecd` | Implement passing of bag slot for EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2 | All three `src/game/Spells` call sites pass the new `slot` as **`0`** — the value that was implicit before. The port's `failure_body_items` (`crates/world-core/src/inventory.rs`:439-451) hardcodes `body.push(0)` for that trailing byte, so the slice matches. The behavioural half lives in `Player.cpp`'s bag-store paths (Inventory slice). |
| `cfadfaf3a` | Refactor: Make function for generating Bitmasks | Verified, not assumed: `convertEnumToFlag` in `src/game/Globals/FlagConvertibleEnum.h` is literally `1 << (item - 1)` with **no zero guard**, so every rewritten site (`GetSpellMechanicMask`, `GetDiminishingReturnsGroupForSpell`, `HasMechanicMask`, `HandleDetectAmore`, `GetErrorAtShapeshiftedCast`, …) is textually identical. No behaviour. |
| `ce341ae2d` | Add flag convertible enum for enum class case | `mask & (1 << (WELL_FED-1))` → `HasFlag(convertEnumToFlag(WELL_FED))`. `SpellGroupId::WELL_FED = 3` (`SpellStacking.h`), so the flag is `4` and fits the old 32-bit shift; the new `uint64` overload changes nothing for the only value in use. No behaviour. |
| `2c1eee653` | Fix compiler warnings about enums and arithmetics (#634) | `static_cast` noise around `UNIT_FIELD_POWER_COST_MODIFIER + school` and `UNIT_MOD_POWER_START + powerType`. Same arithmetic. |
| `2872ec958` | Code quality : overrides. (#632) | `virtual ~X()` → `virtual ~X() override` on three aura subclasses. |
| `0166c81d6` | Various (very minor) fixes suggested by CppCheck | `SpellCastTargets::operator=` was dropping `m_CorpseTarget`. A real C++ copy bug, **structurally impossible in the port** (derived `Clone`, no hand-written assignment). |
| `cbd26aee8` | Spell: Fix uninit values in spellcastargs | `SpellCastArgs()` was leaving `m_itemSet`/`m_itemTarget` uninitialised. Uninitialised memory does not exist in the port's first-party crates (no `unsafe`, ADR 0013). |
| `fff315c00` | Fix epic typo | `IntimidatingShould` → `IntimidatingShout`. Identifier only. |
| `20cbeb408` | Mage: Remove now redundant arcane concentration impl | Filed under PORT as an explicit **do-not-carry** — see that section. The port's proc gate differs from upstream's, so the removal is not safe here. |

---

## DATA

No commit in this slice is data-only, but three carry sql companions that must land with the code:

- `4fa5e7726` — `spell_threat.InverseEffectMask` column. **Already present in the port's schema**
  (`crates/db/migrations/vanilla/0001_initial_schema.sql`:2718 and
  `0007_classicdb_4833_cls_rework.sql`:24), and **0 of 111 rows** are non-zero. Upstream's own base
  sql sets none either. No data migration owed today.
- `5e645778b` — two `spell_scripts` rows; the port binds natively, so the delta is one
  `registry.bind_spell(19134, …)` (see PORT).
- `20cbeb408` — deletes five `spell_scripts` rows for 11213/12574-12577. Do not mirror.

---

## Not read

None. All 27 diffs were read in full against `src/game/Spells`; the four commits whose substance
lies outside the slice (`f8ce5c311` → PetAI, `aa7ddd2d9`/`b1906186b` → GameObject, `e39543ecd` →
Player inventory) were followed into those files far enough to classify them, and are handed to the
owning slice rather than claimed here.

## Two corrections to the parent report

- **`90f155e1c` should come off the PORT list.** `137de11cb` reverted it in classic two commits
  later (`ForceUpdateAuraDuration` is TBC-only); the port already matches classic HEAD.
- The parent's "6 C++ crash / UB fixes are structurally impossible in this port" holds for
  `cbd26aee8` and `0166c81d6` in this slice — both verified as genuinely UB-only, with no behaviour
  rider.
