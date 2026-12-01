# Defects found in the upstream reference

Bugs in **CMaNGOS classic** itself, found while porting it. Each was verified by reading the oracle
source, and where the effect is data-dependent it was measured against a live 1.12.1 world database.

This file exists to be handed to the CMaNGOS maintainers. It describes the defects and nothing
else — no downstream workarounds, no porting decisions.

Line numbers are against the reference checkout recorded in each report's `cpp_root:`
(`classic` branch, see `UPSTREAM_SYNC.md` for the synced commit).

Reproduction steps assume a GM account at the tier each command requires.

---

## U1 — five of the six `WaypointManager` mutators cannot ever have worked on a template path

**Files:** `src/game/MotionGenerators/WaypointManager.cpp`
**Symbols:** `DeleteNode` (:591), `SetNodePosition` (:630), `SetNodeWaittime` (:663),
`SetNodeOrientation` (:692), `SetNodeScriptId` (:722)
**Severity:** the `.wp modify` family is inoperative against `creature_movement_template`, and
silently so.

### What happens

`WaypointManager` keys its in-memory `WaypointPathMap` for entry-origin paths by a packed
`(entry << 8) + pathId` (`:543`):

```cpp
WaypointPath& path = (*wpMap)[wpDest == PATH_FROM_GUID ? dbGuid : ((entry << 8) + pathId)];
```

That packed value is a **map key**, not a column value. `AddNode` knows this and unpacks it before
building SQL (`:568`):

```cpp
uint32 key = wpDest == PATH_FROM_GUID ? dbGuid : entry;
```

The other five mutators do not. Each computes (`DeleteNode`, `:602`; the others identically):

```cpp
uint32 key = 0;
if (wpOrigin == PATH_FROM_GUID)
    key = dbGuid;
else if (wpOrigin == PATH_FROM_WAYPOINT_PATH)
    key = pathId;
else
    key = ((entry << 8) + pathId);          // <-- the map key, not the column value
```

and binds it straight to the `Entry` column:

```cpp
WorldDatabase.PExecuteLog("DELETE FROM %s WHERE %s=%u AND Point=%u AND PathId=%u",
                          table, key_field, key, point, pathId);
```

For any `entry > 0`, `(entry << 8) + pathId != entry`, so the statement matches **zero rows**.

### Why it is not obvious in play

Each of the five also mutates the in-memory path, and that half is correct — it goes through
`GetPathFromOrigin`, which packs the key properly. So a GM runs `.wp modify waittime 3000` on a
creature driven by a `creature_movement_template` path, sees the change take effect immediately, and
loses it at the next `.reload` or server restart with no error anywhere. `PExecuteLog` logs the
statement it ran, not the row count.

`PATH_FROM_GUID` is unaffected: `key = dbGuid` on every one of the six, so `.wp modify` against
`creature_movement` works.

### Reproduction

1. Pick an entry whose path lives in `creature_movement_template` and which has no per-spawn
   `creature_movement` row (most patrolling city guards qualify).
2. Select one in-world, `.wp show on`, select a marker, `.wp modify waittime 3000`.
3. Observe the pause take effect.
4. `SELECT waittime FROM creature_movement_template WHERE entry = <e> AND point = <p>;` — unchanged.

### Measured exposure

On a stock 1.12.1 world database: **620 entry-origin paths across 546 entries, 17,131 rows** are
unreachable by five of the six mutators. `creature_movement` (53,469 rows) is unaffected.

### Suggested fix

Give the five the same unpacking `AddNode` already does — `key = entry` for `PATH_FROM_ENTRY`. The
`pathId` is already carried separately in the `AND PathId=%u` clause, which is what makes the packed
value redundant as well as wrong.


---

## U2 — `waypointOriginTables[PATH_FROM_WAYPOINT_PATH]` names a table that does not exist

**File:** `src/game/MotionGenerators/WaypointManager.cpp:29-36`
**Severity:** every mutator issues invalid SQL at origin 4.

```cpp
char const* waypointOriginTables[] =
{
    "",
    "creature_movement",
    "creature_movement_template",
    "DND",// Todo:: delete this DND?
    "movement_template",
};
```

There is no `movement_template` table in the upstream DDL. The real table is `waypoint_path`, which
is what `HandleWpExportCommand` uses for the same origin (`Level2.cpp:3580`):

```cpp
case PATH_FROM_WAYPOINT_PATH: key = ...; key_field = "PathId"; table = "waypoint_path"; break;
```

So the same origin resolves to two different table names in two different files, and the
`WaypointManager` one is the wrong one. `AddNode` and `DeleteNode` guard origin 4 off before
reaching the table (`AddNode` refuses anything but `PATH_FROM_GUID`/`PATH_FROM_ENTRY`), but the four
setters do not — `SetNodePosition` and friends only refuse `PATH_FROM_EXTERNAL`.

Note also the `key_field` for that origin is `"entry"` in `waypointKeyColumn` (`:44`) while the
export path uses `"PathId"` — a second disagreement about the same origin.

### Suggested fix

Either point index 4 at `waypoint_path` with key column `PathId`, matching the export path, or give
the four setters `AddNode`'s origin guard so index 4 is unreachable from them. The `"DND"` at index
3 and its `// Todo` suggest the array was never audited.


---

## U3 — `.wp export`'s generated SQL destroys the other paths of a multi-path entry

**File:** `src/game/Chat/Level2.cpp`, `ChatHandler::HandleWpExportCommand` (:3458), writer at :3585
**Severity:** data loss on re-applying an exported file, silently.

### What happens

The exporter writes a `DELETE` scoped to the key column alone (`:3585`):

```cpp
outfile << "DELETE FROM " << table << " WHERE " << key_field << "=" << key << ";\n";
```

and an `INSERT` whose column list has no `PathId` (`:3587`):

```cpp
outfile << "INSERT INTO " << table << " (" << key_field
        << ", Point, PositionX, PositionY, PositionZ, Orientation, WaitTime, ScriptId) VALUES\n";
```

For `PATH_FROM_ENTRY` the key is the entry and `pathId` never appears in either statement. So
exporting path **1** of an entry that also has path **0**, then applying the file, does two
destructive things at once:

1. `DELETE FROM creature_movement_template WHERE Entry=<e>` removes **every** path of that entry,
   not the exported one.
2. The re-inserted rows carry no `PathId`, so they land on the column default — path **0**. The
   exported path 1 comes back as path 0, and the original path 0 is gone.

The round trip is not idempotent, and it is lossy in a way that looks like it worked: the file
applies cleanly and the creature still walks a path.

### Reproduction

1. Find an entry with two paths:
   `SELECT entry FROM creature_movement_template GROUP BY entry HAVING count(DISTINCT pathid) > 1;`
2. `.wp export <file> <pathId=1>` on a creature of that entry.
3. Apply the file.
4. `SELECT pathid, count(*) FROM creature_movement_template WHERE entry = <e> GROUP BY pathid;` —
   one path where there were two.

### Measured exposure

On a stock 1.12.1 world database: **38 entries carry more than one path**, totalling **112 paths and
1,222 rows**; **1,169 rows** overall sit on a non-zero `pathid`.

### Suggested fix

Add `PathId` to both statements on the `PATH_FROM_ENTRY` arm — `DELETE ... WHERE Entry=%u AND
PathId=%u`, and `PathId` in the `INSERT` column list and each `VALUES` tuple. The guid arm is
correct as written (`creature_movement` has no `PathId` column).


---

## U4 — `.wp add` writes an orientation to the database that it does not keep in memory

**File:** `src/game/MotionGenerators/WaypointManager.cpp`, `AddNode` (:552, :585)
**Severity:** minor; in-memory and stored state disagree until the next reload.

The in-memory node is constructed with the "no orientation" sentinel regardless of the argument
(`:552`):

```cpp
WaypointNode temp = WaypointNode(x, y, z, 100, 0, 0);
```

while the `INSERT` two dozen lines later writes the `orientation` **parameter** (`:585`):

```cpp
WorldDatabase.PExecuteLog("INSERT INTO %s (%s,Point,PositionX,PositionY,PositionZ,Orientation) "
                          "VALUES (%u,%u, %f,%f,%f, %f)", table, key_field, key, pointId, x, y, z, orientation);
```

So a freshly added node holds no facing in memory — the creature keeps its travel heading — and
holds the caller's facing on disk. The two agree again only after a reload.

### Suggested fix

Construct `temp` with the passed orientation, or pass `100` to the `INSERT`. The first matches the
call site's evident intent.


---

## U5 — `.wp export` reports success when the file could not be written

**File:** `src/game/Chat/Level2.cpp`, `HandleWpExportCommand` (:3569, :3609)
**Severity:** minor, but it is the failure mode an operator most needs to see.

```cpp
std::ofstream outfile;
outfile.open(export_str);
```

`export_str` is a raw whitespace-delimited token off the chat line. There is no existence check, no
directory creation, and the stream state is never tested. If `open` fails, every subsequent `<<` is
a no-op and the handler still finishes with:

```cpp
PSendSysMessage(LANG_WAYPOINT_EXPORTED);   // "WP export successfull."
```

### Suggested fix

Test `outfile.is_open()` (or the stream state after writing) and send a distinct failure message.


---

## U6 — two `.link` statements target columns and syntax the schema does not have

**File:** `src/game/Chat/Level3.cpp`, `HandleLinkEditCommand` (:6855, :6860) /
`HandleLinkToggleCommand` (:6905, :6910)
**Severity:** both commands print success over a statement the database rejected.

`creature_linking`'s column is **`flag`**, singular. The file's own reads agree — `SELECT flag FROM
creature_linking` at :6791, :6821 and :6851, and `INSERT INTO creature_linking(guid,master_guid,flag)`
at :6799. But every write says `flags`:

```cpp
:6855  UPDATE creature_linking SET flags = flags | '%u'  WHERE guid = '%u' AND master_guid = '%u'
:6905  UPDATE creature_linking SET flags = flags &~ '%u' WHERE guid = '%u' AND master_guid = '%u'
:6910  UPDATE creature_linking SET flags = flags | '%u'  WHERE guid = '%u' AND master_guid = '%u'
```

So the same file reads one column name and writes another. `HandleLinkEditCommand` also has a stray
trailing parenthesis on its `DELETE` (:6860):

```cpp
:6823  "DELETE FROM creature_linking WHERE guid = '%u' AND master_guid = '%u'"     // correct
:6860  "DELETE FROM creature_linking WHERE guid = '%u' AND master_guid = '%u')"    // <-- syntax error
```

Compounding it, `creature_linking`'s PRIMARY KEY is `guid` **alone**, not `(guid, master_guid)` —
verified against a live schema — which is what lets `.link add` report success over a rejected
insert when the spawn already links to a different master.


---

## How to add to this file

One section per defect, in the order found. Required: the oracle file and symbol with line numbers,
the quoted C++ the claim rests on, a reproduction, and a measured exposure (query included) or an
explicit statement that it is not data-dependent. A suggested fix is welcome; a downstream
workaround is not — that belongs at its call site.

A defect with no oracle quote is a hypothesis, not an entry.

---

## U7 — the reworked creature-damage formula discards its own result, and the max variant loses its base term

**File:** `src/game/Entities/Creature.cpp`
**Symbol:** `Creature::SelectLevel` (:1333-1350, the `if (cinfo->DamageMultiplier >= 0 && cinfo->ArmorMultiplier >= 0)` branch)
**Introduced by:** `101a87e2a` "[z2836] Rework CLS formulae"
**Severity (historical):** between `101a87e2a` and `9c4fb5556` every class-level-stats creature
swung for its base damage band alone — no attack power, no damage multiplier. At the oracle's
current HEAD the creature damage is correct; only the dead locals remain.
**Status:** fixed upstream by `9c4fb5556` ("Creature: Properly use AP with damage multiplier").
`SelectLevel` still computes and drops `modifiedMainMinDmg` / `modifiedMainMaxDmg` (and the ranged
pair), but it now stores the bare band as base weapon damage, `m_baseAP` and `m_damageMultiplier`,
and `Creature::UpdateDamagePhysical` (StatSystem.cpp:761-767) applies
`band × m_damageMultiplier + GetTotalAttackPowerValue / 14`, where
`Creature::UpdateAttackPowerAndDamage` (:715) builds the attack power from
`m_baseAP × m_damageMultiplier`. That folds to `(band + BaseMeleeAttackPower / 14) ×
DamageMultiplier`, exactly the expression the dead store intended.

### What this port does

No divergence: the port follows the oracle's current behaviour, not the dead store.
`class_level_melee_damage` / `resolve_creature_ranged` (`crates/world-core/src/entities/creature_stats.rs`)
build the spawn band as `(band + base AP / 14) × DamageMultiplier`, the folded form of
`UpdateDamagePhysical`, and `MapState::creature_swing_band` adds the live attack power's movement
over the spawn value (`MapState::creature_melee_attack_power`) on top. The sections below describe
the window in which upstream shipped the defect.

### What happens

The branch computes each modified damage figure into an `auto` local that is then never read:

```cpp
mainMinDmg = ((cCLS->BaseDamage - cCLS->BaseDamage * (cinfo->DamageVariance / 2)));
auto modifiedMainMinDmg = (mainMinDmg + (cCLS->BaseMeleeAttackPower / 14.0f)) * damageMulti;
mainMaxDmg = (cCLS->BaseDamage + cCLS->BaseDamage * (cinfo->DamageVariance / 2));
auto modifiedMainMaxDmg = ( + (cCLS->BaseMeleeAttackPower / 14.0f)) * damageMulti;
```

Only `mainMinDmg` / `mainMaxDmg` reach `SetBaseWeaponDamage` further down; `modifiedMainMinDmg` and
`modifiedMainMaxDmg` are dead stores. So the attack-power term and `DamageMultiplier` — both read,
both computed — are silently dropped from the value the creature actually uses.

The max line carries a second, separate defect: `( + (cCLS->BaseMeleeAttackPower / 14.0f))` applies
**unary plus** to the attack-power term with `mainMaxDmg` absent. Had the dead store been read, the
maximum would have been the attack-power term times the multiplier, with no base damage in it at
all — smaller than the minimum for most creatures.

The same pattern repeats immediately below for ranged damage: `modifiedMinRangedDmg` and
`modifiedMaxRangedDmg` are likewise unused, and both carry the same missing-base typo.

### Effect, measured against a live 1.12.1 database (classic-db at `4833_cls_rework`)

| Creature | What it swings for now | With the discarded terms applied |
|---|---|---|
| Orgrimmar Grunt (3296, level 55) | 38.4 – 57.6 | 93.0 – 125.7 |
| Simone the Inconspicuous (14527, level 60) | 44.2 – 66.2 | 95.3 – 129.7 |
| Young Wolf (299, level 1) | 0.4 – 0.5 | 1.6 – 1.6 |

`DamageMultiplier` is the per-creature knob the content database uses to make an elite hit harder
than a critter of the same level; with the multiplier dropped, two creatures of the same level and
class swing for identical damage whatever their template says.

### How to reproduce

1. Build `classic` at `101a87e2a` or later with a classic-db carrying `4833_cls_rework.sql`.
2. Uncomment the diagnostic already present on the following line:
   `printf("CLS DIFF OLD %f NEW %f\n", (oldMainMinDmg + oldMainMaxDmg) / 2, (mainMinDmg + mainMaxDmg) / 2);`
3. Spawn any creature whose `creature_template.DamageMultiplier` differs from `1.0`
   (`.npc add 3296`) and compare the printed NEW figure against
   `(BaseDamage ± BaseDamage·DamageVariance/2 + BaseMeleeAttackPower/14) · DamageMultiplier`.
   The printed value omits both the attack-power term and the multiplier.
4. `.npc info` on the spawn shows the same band in its melee damage.

A compiler warning for the unused locals (`-Wunused-variable`) reports both directly.

---

## U8 — `SpellLog` counts effect blocks it did not write, overflowing the client's read

**File:** `src/game/Spells/Spell.h` (:241-247), `src/game/Spells/Spell.cpp` (:350-364)
**Symbols:** `SpellLog::AddLog`, `SpellLog::SetCurrentEffect`
**Severity:** `SMSG_SPELLLOGEXECUTE` declares more effect blocks than it contains whenever one
effect logs more than one target; the client parses past the end of the packet.

### What happens

`SetCurrentEffect` deliberately folds repeated effects into the block already open, incrementing the
per-block **target** counter and returning before writing a new header:

```cpp
void SpellLog::SetCurrentEffect(uint32 effect)
{
    // check if its same effect so we don't have to put header
    if (effect == m_currentEffect)
    {
        ++m_spellLogDataTargetsCounter;
        return;
    }
    FinalizePrevious();
    m_spellLogData << effect;
    ...
}
```

but `AddLog` increments the **effect** counter unconditionally afterwards, folded or not:

```cpp
template<typename... Args>
void AddLog(uint32 spellEffect, Args... args)
{
    SetCurrentEffect(spellEffect);
    AddLogData(args...);
    ++m_spellLogDataEffectsCounter;      // incremented even when the call was folded
}
```

`SendToSet` then writes `m_spellLogDataEffectsCounter` as the packet's effect-block count. Logging
one effect against three targets produces a header claiming **three** blocks over a body containing
**one**, so the client reads two blocks' worth of whatever follows in its buffer.

The counter is only correct when every logged effect has exactly one target — which is why this has
survived: that is the common case.

### Reachability in classic

Any effect that logs per target while hitting several. Two concrete paths, both verified against
1.12 `spell_template`:

- Multi-target `SPELL_EFFECT_DISPEL` — logs once per dispelled TARGET (the `AddLog` is in
  `EvaluateResultLists`, guarded by `if (!successList.empty())`, so it fires per unit with at least
  one stripped aura, not per aura). 86 spells carry effect 38; the area ones are the carriers —
  Mass Dispell 4526, Dispel Magic 21076, Antimagic Pulse 19492, Cleanse Nova 24022, Mass Nullify
  10832, all `implicit_target_a = 22` (`TARGET_ALL_ENEMY_IN_AREA_INSTANT`) with a radius index.
- `SPELL_EFFECT_ATTACK_ME` — logs once per unit taunted. Only 4 spells carry effect 114, and only
  **23790 "Stoneclaw Totem Effect TEST"** is an area cast (`implicit_target_a = 22`, radius index
  13); 355 Taunt, 6795 Growl and 29060 Taunt are all single-target (`implicit_target_a = 6`).

  Corrected 2026-08-06: an earlier revision of this entry named **Challenging Shout (spell 1161)**
  as the `SPELL_EFFECT_ATTACK_ME` carrier. It is not one — 1161 is `effect1 = 6`
  (`SPELL_EFFECT_APPLY_AURA`) with `effectapplyauraname1 = 11` (`SPELL_AURA_MOD_TAUNT`), so it
  never reaches `EffectTaunt` and never logs.

### How to reproduce

1. Build `classic` at any commit carrying the current `SpellLog` (the class predates `4d42ae0b`).
2. Cast an area dispel (Mass Dispell, spell 4526) on three or more units each holding a dispellable
   aura, with a sniffer attached (or a breakpoint on `SpellLog::SendToSet`).
3. Compare `m_spellLogDataEffectsCounter` against the number of effect headers actually written to
   `m_spellLogData` — the counter will equal the number of TARGETS, the body will hold one block.
4. The emitted `SMSG_SPELLLOGEXECUTE` declares that target count as its effect-block count.

### Suggested shape of a fix

Increment `m_spellLogDataEffectsCounter` only on the path that actually writes a new effect header —
i.e. move it into `SetCurrentEffect` after the `FinalizePrevious()` call, or return a bool from
`SetCurrentEffect` and have `AddLog` increment only when a new block was opened.

---

## U9 — `UnitAI::UpdateAI` dereferences a null `m_mainSpellInfo` for a non-mana ranged-mode creature

**Files:** `src/game/AI/BaseAI/UnitAI.cpp`
**Symbols:** `UnitAI::UpdateAI` (:1100, :1104), `UnitAI::IsEligibleForDistancing` (:1147),
`UnitAI::IsMainSpellPrevented` (:1134)
**Severity:** null pointer dereference reached from ordinary combat — the creature's first melee
contact while in ranged mode.

### What happens

`UpdateAI`'s ranged arm guards its distancing decision with `IsEligibleForDistancing()` and then
passes the main spell straight into `IsMainSpellPrevented`:

```cpp
if (!m_currentRangedMode && victim->IsImmobilizedState() && IsCombatMovement()
        && IsEligibleForDistancing() && !IsMainSpellPrevented(m_mainSpellInfo))      // :1100
...
else if (!m_currentRangedMode && !m_unit->CanReachWithMeleeAttack(victim, 3.f)
        && IsEligibleForDistancing() && !IsMainSpellPrevented(m_mainSpellInfo))      // :1104
```

The guard looks like it establishes the pointer, and for a mana user it does:

```cpp
bool UnitAI::IsEligibleForDistancing() const
{
    if (m_unit->GetPowerType() != POWER_MANA)
        return true;                                                    // :1150 — early out

    return m_mainSpellInfo && m_mainSpellCost * 2 < m_unit->GetPower(POWER_MANA);
}
```

The `POWER_MANA` arm tests `m_mainSpellInfo` explicitly. The early-out at `:1150` does not — it
returns `true` for every non-mana creature regardless. The callee then dereferences unconditionally
on its first line:

```cpp
bool UnitAI::IsMainSpellPrevented(SpellEntry const* spellInfo) const
{
    if (!m_unit->IsSpellReady(*spellInfo))                              // :1136 — deref
```

`m_mainSpellInfo` is `nullptr` from the constructor (:57) and is reset to `nullptr` by
`SpellListChanged` (:1161). It is only ever set by `AddMainSpell` (:960), which is reached from the
EventAI `CAST_MAIN_SPELL` cast flag (`CreatureEventAI.cpp:139`), from a `creature_spell_list` row
carrying `SPELL_LIST_FLAG_RANGED_ACTION` (`UnitAI.cpp:1172`), or from three native scripts. A
creature that is put into ranged mode by none of those routes reaches `:1100`/`:1104` with a null
pointer.

`Creature::SetPowerType` (`Creature.cpp:371-383`) gives `POWER_MANA` only to `CLASS_PALADIN` and
`CLASS_MAGE`, so `unitclass` 1 (rage) and 4 (energy) take the unguarded early-out.

### Reproduction

1. Take a creature template with `unitclass = 1`, no `spelllist`, and a `creature_ai_scripts` row
   whose action is `ACTION_T_SET_RANGED_MODE` (57).
2. Give it no `ACTION_T_CAST` action carrying `CAST_MAIN_SPELL` (`0x100`).
3. Pull it and close to melee, or root it, so `UpdateAI` reaches `:1104` (or `:1100`).
4. `IsEligibleForDistancing()` returns `true` at `:1150`; `IsMainSpellPrevented(nullptr)`
   dereferences at `:1136`.

### Measured exposure, and a warning about the obvious query

Against a live 1.12.1 world database: 686 creature entries carry `ACTION_T_SET_RANGED_MODE`, of
which 199 have a non-mana `unitclass`. Filtering those to entries with no EventAI `CAST_MAIN_SPELL`
action leaves **14** — and that is the number a straightforward query produces, but it is wrong.

Thirteen of the fourteen carry a `creature_spell_list` with exactly one `SPELL_LIST_FLAG_RANGED_ACTION`
row, which populates `m_mainSpellInfo` through `UpdateSpellLists`. Checking that second source
leaves exactly **one** genuinely exposed entry:

| entry | name | unitclass | spelllist |
|---|---|---|---|
| 10411 | Eye of Naxxramas | 1 (rage) | 0 |

So the live exposure is a single Naxxramas creature rather than the dozen the first-pass query
suggests. The defect is still a real unguarded dereference — data is what keeps it rare, not the
code — and any future template matching the shape above will hit it.

### Suggested fix

Give the non-mana early-out the same test the mana arm already has:

```cpp
if (m_unit->GetPowerType() != POWER_MANA)
    return m_mainSpellInfo != nullptr;
```

That keeps `IsEligibleForDistancing`'s contract ("there is a main spell worth backing away to
cast") honest for both power types, and leaves `IsMainSpellPrevented`'s signature unchanged. A
defensive `if (!spellInfo) return false;` in `IsMainSpellPrevented` would also stop the crash, but
it hides the fact that the eligibility test is what is incomplete.

---

## U10 — `HasNegativeAuraWithInterruptFlag` looks for a POSITIVE aura

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::HasNegativeAuraWithInterruptFlag` (:5605)
**Severity:** the `HAS_HARMFUL_AURA_CANCELLED_BY_DAMAGE` unit condition answers the opposite of
what it asks; a creature gated on it acts on the wrong units.

### What happens

```cpp
bool Unit::HasNegativeAuraWithInterruptFlag(SpellAuraInterruptFlags flag) const
{
    ...
        if (holder->GetSpellProto()->AuraInterruptFlags & flag && holder->IsPositive())
            return true;
```

The function is named `HasNegative…`, and its **only** caller in the tree is

```cpp
case UnitCondition::HAS_HARMFUL_AURA_CANCELLED_BY_DAMAGE:
    return source->HasNegativeAuraWithInterruptFlag(AURA_INTERRUPT_FLAG_DAMAGE);
```
(`src/game/Globals/UnitCondition.cpp:193`)

but the holder test is `IsPositive()`, not `!IsPositive()`. So a condition asking "does this unit
carry a HARMFUL aura that damage would cancel" returns true only when the unit carries a
**helpful** one. The two sets are disjoint — a holder is positive or it is not — so the answer is
not merely imprecise, it is inverted.

The name, the caller, and the condition's own identifier all agree on the intent; only the
predicate disagrees, which is the signature of a dropped `!` rather than a deliberate choice.

### Reproduction

1. Give a creature an EventAI or spell-list entry gated on a `unit_condition` whose variable is
   `42` (`HAS_HARMFUL_AURA_CANCELLED_BY_DAMAGE`).
2. Apply a damage-cancelled HARMFUL aura to the target (any of the 238 spells below) — e.g. a
   Polymorph or a Sap-style effect.
3. The condition answers **false**.
4. Apply a damage-cancelled HELPFUL aura instead. The condition answers **true**.

### Measured exposure (live 1.12.1 world database)

- **238** spells carry `AURA_INTERRUPT_FLAG_DAMAGE` (`aurainterruptflags & 0x2`, "removed by any
  damage"); exactly **1** of them is flagged passive, so essentially the whole set is a visible
  holder whose polarity this test reads.
- **3** `unit_condition` rows ask variable `42`, so the condition is live in shipped data rather
  than a theoretical path.

### Suggested fix

```cpp
if (holder->GetSpellProto()->AuraInterruptFlags & flag && !holder->IsPositive())
```

That makes the function match its name and its only caller. If the current behaviour is instead
intended, the function wants renaming and the `HAS_HARMFUL_…` condition wants a different helper —
but the disagreement between name, caller and body should not stand either way.

---

## U11 — `AddItemToBuyBackSlot`'s "found empty" branch is dead, so a sale destroys a parked item

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::AddItemToBuyBackSlot` (:11002)
**Severity:** an item a player could still buy back is deleted while a free buyback slot sits
unused. Player-visible loss of a recoverable item.

### What happens

The slot search sets `slot` on finding an empty slot, breaks out of the loop — and is then
overwritten unconditionally:

```cpp
uint32 slot = m_currentBuybackSlot;
if (m_items[slot])                                   // :11008 — cursor slot occupied
{
    uint32 oldest_time = GetUInt32Value(PLAYER_FIELD_BUYBACK_TIMESTAMP_1);
    uint32 oldest_slot = BUYBACK_SLOT_START;

    for (uint32 i = BUYBACK_SLOT_START + 1; i < BUYBACK_SLOT_END; ++i)
    {
        // found empty
        if (!m_items[i])
        {
            slot = i;                                // :11018
            break;                                   // :11019
        }
        ...oldest tracking...
    }

    // find oldest
    slot = oldest_slot;                              // :11032 — discards :11018 in every case
}

RemoveItemFromBuyBackSlot(slot, true);               // :11035 — `del = true` destroys it
```

`:11032` is not inside an `else`, and the `break` at `:11019` reaches it just as falling off the
end of the loop does. So the empty-slot result computed at `:11018` can never survive, and the
function always evicts `oldest_slot`. `RemoveItemFromBuyBackSlot(slot, true)` then sets the parked
item `ITEM_REMOVED`, which deletes it.

The comment above the loop — "if current back slot non-empty search oldest **or free**" — and the
`// found empty` label both state the intent the code does not carry out.

There are 12 buyback slots (`BUYBACK_SLOT_START = 69`, `BUYBACK_SLOT_END = 81`). The defect is
invisible while the ring is full, because then eviction is correct anyway; it bites whenever a free
slot exists *past* the first occupied one — the ordinary state after a player buys one item back
out of several.

A second, smaller quirk sits alongside it: the loop starts at `BUYBACK_SLOT_START + 1`, so
`BUYBACK_SLOT_START` itself is never tested for emptiness, though it is seeded as the initial
`oldest_slot` with `PLAYER_FIELD_BUYBACK_TIMESTAMP_1`.

### Reproduction

1. Sell several items to a vendor so the buyback tab holds, say, four.
2. Buy back the item in the second slot, leaving that slot free while later slots stay occupied.
   (`RemoveItemFromBuyBackSlot` also leaves `m_currentBuybackSlot` pointing at an occupied slot,
   so the next sale enters the `if` at `:11008`.)
3. Sell a fifth item.
4. Expected: the new item takes the free second slot.
   Actual: `slot` is set to the free slot at `:11018`, overwritten at `:11032`, and the OLDEST
   still-parked item is destroyed instead — while the second slot remains empty.

### Suggested fix

Only fall back to the oldest slot when no empty one was found:

```cpp
    uint32 oldest_time = GetUInt32Value(PLAYER_FIELD_BUYBACK_TIMESTAMP_1);
    uint32 oldest_slot = BUYBACK_SLOT_START;
    bool found_empty = false;

    for (uint32 i = BUYBACK_SLOT_START; i < BUYBACK_SLOT_END; ++i)   // also covers _START
    {
        if (!m_items[i]) { slot = i; found_empty = true; break; }
        ...oldest tracking...
    }

    if (!found_empty)
        slot = oldest_slot;
```

Starting the loop at `BUYBACK_SLOT_START` rather than `+ 1` closes the second quirk; the oldest
tracking is unaffected because that slot is already the seed.

---

## U12 — a crowd control that finds no free debuff slot leaks a diminishing stack, freezing that group's diminishing level

**Files:** `src/game/Spells/SpellAuras.cpp`, `src/game/Entities/Unit.cpp`
**Symbols:** `SpellAuraHolder::_AddSpellAuraHolder` (:5297-5299),
`SpellAuraHolder::_RemoveSpellAuraHolder` (:5321-5337), `Unit::GetDiminishing` (:8813),
`Unit::ApplyDiminishingAura` (:8892)
**Severity:** a unit can be permanently stuck at its current diminishing level for a group — after
three stuns it stays stun-immune until it dies, or after one it is halved forever.

### What happens

The two halves of the diminishing-aura registration are not symmetric.

`_AddSpellAuraHolder` registers the holder unconditionally, after the slot search, whatever slot the
search produced:

```cpp
    SetAuraSlot(slot);
    if (slot < MAX_AURAS)                                   // slot found
    {
        ...field writes...
    }
    ...
    // register aura diminishing on apply
    if (getDiminishGroup() != DIMINISHING_NONE)
        m_target->ApplyDiminishingAura(getDiminishGroup(), true);
```

`_RemoveSpellAuraHolder` unregisters it only *after* two early returns that depend on the holder
having held a visible aura slot:

```cpp
    uint8 slot = GetAuraSlot();

    if (slot >= MAX_AURAS)                                  // slot not set
        return;

    if (m_target->GetUInt32Value((uint16)(UNIT_FIELD_AURA + slot)) == 0)
        return;

    // unregister aura diminishing (and store last time)
    if (getDiminishGroup() != DIMINISHING_NONE)
        m_target->ApplyDiminishingAura(getDiminishGroup(), false);
```

`slot` is left at `NULL_AURA_SLOT` (`0xFF`) whenever the slot search found no free field — for a
negative aura, when all sixteen debuff slots (`MAX_POSITIVE_AURAS .. MAX_AURAS`) are occupied. The
aura still applies and still runs; it simply has no client-side row. So a Kidney Shot, Sap or
Polymorph landing on a fully-debuffed target increments `DiminishingReturn::stack` and never
decrements it.

That leaked stack is load-bearing. `Unit::GetDiminishing` only decays a group back to
`DIMINISHING_LEVEL_1` when nothing of the group is on the target:

```cpp
        if (diminished && i.stack == 0 && WorldTimer::getMSTimeDiff(i.hitTime, WorldTimer::getMSTime()) > (15 * IN_MILLISECONDS))
        {
            i.hitCount = DIMINISHING_LEVEL_1;
            return DIMINISHING_LEVEL_1;
        }
```

With `stack` stuck above zero the 15-second window can never open again, so `hitCount` keeps
whatever value it had. `Unit::ClearDiminishings` is called only from `SetDeathState(JUST_DIED)`
(`Unit.cpp:8554`), so the only cure is dying.

### Reproduction

1. Put sixteen debuffs on a target (a raid boss or a duel partner in a busy fight reaches this
   routinely; any sixteen distinct negative auras will do).
2. With the debuff slots full, land a Kidney Shot on it. `_AddSpellAuraHolder` finds no free slot,
   sets `NULL_AURA_SLOT`, and calls `ApplyDiminishingAura(DIMINISHING_KIDNEYSHOT, true)` —
   `stack` becomes 1.
3. Let it wear off (or dispel it). `_RemoveSpellAuraHolder` returns at `if (slot >= MAX_AURAS)`;
   `stack` stays 1.
4. Wait any length of time, then land Kidney Shot twice more so `hitCount` reaches
   `DIMINISHING_LEVEL_IMMUNE`.
5. Expected: fifteen seconds after the last one falls off, Kidney Shot lands at full duration again.
   Actual: `GetDiminishing` keeps returning `DIMINISHING_LEVEL_IMMUNE`, so every further Kidney Shot
   on that target is refused for the rest of its life.

The same happens one step earlier, and more often: a single slot-less crowd control leaves the group
pinned at `DIMINISHING_LEVEL_2`, halving every later application indefinitely.

### Suggested fix

Unregister as unconditionally as the registration, by hoisting the call above the slot early-outs:

```cpp
void SpellAuraHolder::_RemoveSpellAuraHolder()
{
    ...
    // unregister aura diminishing (and store last time)
    if (getDiminishGroup() != DIMINISHING_NONE)
        m_target->ApplyDiminishingAura(getDiminishGroup(), false);

    uint8 slot = GetAuraSlot();

    if (slot >= MAX_AURAS)                                  // slot not set
        return;
    ...
}
```

The slot early-outs guard the client-field cleanup below them, which genuinely has nothing to do
when there is no slot; the diminishing bookkeeping is unit state and does not belong behind them.

---

## U13 — Thaddius's bridge greeting is a `script_texts` id handed to `DoBroadcastText`, so it never plays

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/naxxramas.cpp`,
`src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/naxxramas.h`,
`src/game/AI/ScriptDevAI/ScriptDevAIMgr.cpp`
**Symbols:** `instance_naxxramas::DoHandleAreaTrigger` (:1106-1116), `SAY_THADDIUS_GREET`
(`naxxramas.h`:13), `DoBroadcastText` (`ScriptDevAIMgr.cpp`:70)
**Severity:** cosmetic — one boss line is silently dropped and a script error is logged in its place
every time a raid crosses the trigger.

### What happens

`naxxramas.h` declares the greeting as a **negative** `script_texts` id:

```cpp
    SAY_THADDIUS_GREET          = -1533029,
```

and the area-trigger handler speaks it with `DoBroadcastText`, which is the **positive**
`broadcast_text` path:

```cpp
    if (areaTrigger->id == AREATRIGGER_THADDIUS_DOOR)
    {
        if (GetData(TYPE_THADDIUS) == NOT_STARTED)
        {
            if (Creature* thaddius = GetSingleCreatureFromStorage(NPC_THADDIUS))
            {
                SetData(TYPE_THADDIUS, SPECIAL);
                DoBroadcastText(SAY_THADDIUS_GREET, thaddius);
            }
        }
    }
```

`DoBroadcastText` rejects the call outright:

```cpp
    if (iTextEntry <= 0)
    {
        script_error_log("DoBroadcastText with source entry %u ... attempts to process text entry %i,"
                         " but text entry must be positive.", ..., iTextEntry);
        return;
    }
```

Every other negative id in the same header is spoken with `DoScriptText`/`DoOrSimulateScriptTextForMap`;
this is the one site that crosses the two conventions. The row exists and is well-formed —
`script_texts` `-1533029` is *"You are too late!! I... must... obey!!"* — it is simply never reached.

Note the encounter-state write is unaffected: `SetData(TYPE_THADDIUS, SPECIAL)` still runs, so the
one-shot guard burns on the first crossing and the line cannot even play on a later attempt.

### Reproduction

1. Enter Naxxramas with Thaddius untouched (`GetData(TYPE_THADDIUS) == NOT_STARTED`).
2. Walk onto the Construct Quarter bridge, crossing area trigger `4113`.
3. Expected: Thaddius yells *"You are too late!! I... must... obey!!"*.
   Actual: nothing is said; the server log records
   `DoBroadcastText ... attempts to process text entry -1533029, but text entry must be positive`.

### Suggested fix

Speak it through the `script_texts` path the id belongs to:

```cpp
-               DoBroadcastText(SAY_THADDIUS_GREET, thaddius);
+               DoScriptText(SAY_THADDIUS_GREET, thaddius);
```

Alternatively, migrate the line to `broadcast_text` and make `SAY_THADDIUS_GREET` its positive id,
matching the other `DoBroadcastText` call sites in the same file (`SAY_KELTHUZAD_SHACKLES_1` etc.).

---

## U14 — `InitCatmullRom`'s cyclic branch reads one control point past the end of the array

**Files:** `src/game/Movement/spline.cpp`, `src/game/Movement/MoveSpline.cpp`,
`src/game/Movement/MoveSplineInit.cpp`
**Symbols:** `SplineBase::InitCatmullRom` (:241), `MoveSpline::init_spline` (:104),
`MoveSplineInit::Launch` (:76)
**Severity:** out-of-bounds read of a `std::vector<Vector3>` on every two-point cyclic spline. The
value read is garbage, and it becomes a real spline control point that both the server position and
the client's animation are computed from.

### What happens

`InitCatmullRom`'s cyclic branch writes two trailing virtual points, taken from `cyclic_point` and
`cyclic_point + 1`:

```cpp
void SplineBase::InitCatmullRom(const Vector3* controls, index_type count, bool isCyclic, index_type cyclic_point)
{
    ...
    if (isCyclic)
    {
        if (cyclic_point == 0)
            points[0] = controls[count - 1];
        else
            points[0] = controls[0].lerp(controls[1], -1);

        points[high_index + 1] = controls[cyclic_point];
        points[high_index + 2] = controls[cyclic_point + 1];       // <-- unguarded
    }
    ...
}
```

`cyclic_point` is `1` for every launched cyclic spline. `MoveSplineInit::Launch` sets
`args.flags.enter_cycle = args.flags.cyclic` unconditionally (`:76`), and `init_spline` reads that
back (`:109-112`):

```cpp
if (args.flags.cyclic)
{
    uint32 cyclic_point = 0;
    if (splineflags.enter_cycle)
        cyclic_point = 1;   // shouldn't be modified, came from client
    spline.init_cyclic_spline(&args.path[0], args.path.size(), modes[args.flags.isSmooth()], cyclic_point);
}
```

So `controls[cyclic_point + 1]` is `controls[2]`, which requires `count >= 3`. The only validation
the path gets is `MoveSplineInitArgs::Validate` (`MoveSpline.cpp:177`):

```cpp
CHECK(path.size() > 1);
```

which admits `count == 2`. `args.path` is a `PointsArray` (`std::vector<Vector3>`), so `controls[2]`
on a two-element vector reads 12 bytes past its end.

A two-point cyclic path is reachable: `args.path` is built as `[current position, ...nodes]`, so any
cyclic launch over a **single** node produces it — e.g. a `PATH_MOTION_TYPE` creature whose
`creature_movement` holds one row, or `MotionMaster::MovePath(..., cyclic = true)` called from a
script (`SCRIPT_COMMAND_MOVEMENT`) with a one-node path.

The read is not merely discarded: `points[high_index + 2]` is the second trailing virtual point, so
it participates in the Catmull-Rom evaluation of the closing segment (`EvaluateCatmullRom` reads
`&points[index - 1] .. points[index + 2]`). Whatever heap bytes follow the vector are interpreted as
a world position for both `MoveSpline::ComputePosition` and — via `WriteCatmullRomCyclicPath`, which
puts the whole run from `getPoint(2)` on the wire — the client's own spline.

### Reproduction

1. Give a creature a single-row `creature_movement` path and `MovementType = 3` (`PATH_MOTION_TYPE`),
   with `waittime = 0` on that row (a non-zero delay clears `m_cyclic` in
   `AbstractPathMovementGenerator`'s constructor and takes the non-cyclic branch instead).
2. Spawn it. `FixedPathMovementGenerator(Creature&)` launches with `cyclic = true`, `count == 2`.
3. Expected: the creature loops between its position and its one node.
   Actual: `points[3]` is uninitialised heap memory; under ASan the `points[high_index + 2] =
   controls[cyclic_point + 1]` line reports a heap-buffer-overflow read, and without it the creature
   flies toward a garbage coordinate on the closing segment.

### Suggested fix

Clamp the cycle point so both trailing virtual points exist, and treat a path too short for an
entry-point cycle as an ordinary ring:

```cpp
void SplineBase::InitCatmullRom(const Vector3* controls, index_type count, bool isCyclic, index_type cyclic_point)
{
    ...
    if (isCyclic)
    {
        if (cyclic_point + 1 >= count)          // no second trailing point available
            cyclic_point = 0;
        ...
    }
}
```

Tightening `MoveSplineInitArgs::Validate` to `CHECK(!flags.cyclic || path.size() > 2)` would also
close it, at the cost of rejecting the path outright rather than degrading it.

---

## U15 — `BattleGroundAV::HandleQuestComplete` has no call site, so Alterac Valley's whole quest layer is dead

**Files:** `src/game/BattleGround/BattleGroundAV.cpp`, `src/game/BattleGround/BattleGroundAV.h`
**Symbols:** `BattleGroundAV::HandleQuestComplete` (`.cpp`:156, declared `.h`:610),
`BattleGroundAV::CanPlayerDoMineQuest` (`.cpp`:574, declared `.h`:611),
`BattleGroundAV::m_teamQuestStatus` (`.h`:636)
**Severity:** every Alterac Valley quest turn-in is inert — no team reputation is paid and the
graveyard-defender upgrade never happens, though the world database ships all four ranks of guards
for every graveyard.

### What happens

`HandleQuestComplete` is the only writer of `m_teamQuestStatus`, the per-team array of nine quest
counters. It pays team reputation for each of the 22 Alterac Valley quests and, on the armour-scrap
chain, re-fields the guards at every graveyard the team controls:

```cpp
        case BG_AV_QUEST_ARMOR_SCRAPS_A:
        ...
            m_teamQuestStatus[teamIdx][0] += 20;
            reputation = 1;
            if (m_teamQuestStatus[teamIdx][0] == 500 || m_teamQuestStatus[teamIdx][0] == 1000 || m_teamQuestStatus[teamIdx][0] == 1500)  // 25,50,75 turn ins
            {
                for (uint8 i = BG_AV_NODES_FIRSTAID_STATION; i < BG_AV_NODES_FROSTWOLF_HUT; ++i)
                    if (m_nodes[i].owner == teamIdx && m_nodes[i].state == POINT_CONTROLLED)
                        PopulateNode(AVNodeIds(i));
            }
```

Nothing in the tree calls it. Grepping the whole source for `HandleQuestComplete` finds the
declaration, the definition, and — unrelated — `ChatHandler::HandleQuestCompleteCommand`; there is
no `GetBattleGround()->HandleQuestComplete(...)` anywhere, and `Player::RewardQuest` has no
battleground arm at all. `CanPlayerDoMineQuest`, which would gate the two mine supply turn-ins on
actually owning the mine, is dead in exactly the same way.

The consequences are entirely observable:

* `m_teamQuestStatus` is only ever written by `Reset` (`:876`, zeroing it), so the
  `graveDefenderType` that `PopulateNode` (`:594`) computes from counter 0 is permanently `0`.
* `creature_battleground` ships all four ranks. On a 1.12.1 world database, map 30 has 8 distinct
  `event2` values (0-7 = two teams × four ranks) for each of the seven graveyard-guard events
  15-21, four creatures apiece. Ranks 1-3 — the Seasoned, Veteran and Champion defenders — can
  never be spawned.
* No Alterac Valley turn-in pays the team reputation the function computes, for any of the 22
  quests.

### Reproduction

1. Start an Alterac Valley match and hold Stormpike Graveyard as the Alliance.
2. Hand in *Armor Scraps* (7223) / *More Armor Scraps* (6781) twenty-five times.
3. Expected: the graveyard's Stormpike Defenders are replaced by Seasoned Defenders, and each
   turn-in gives every Alliance player +1 Stormpike Guard reputation.
   Actual: the guards never change and no team reputation is paid — `HandleQuestComplete` did not
   run.

### Suggested fix

Call it from the quest reward path, which is where every other "the quest was turned in" hook
lives:

```cpp
--- a/src/game/Entities/Player.cpp
+++ b/src/game/Entities/Player.cpp
@@ Player::RewardQuest
+    if (BattleGround* bg = GetBattleGround())
+        if (bg->GetTypeId() == BATTLEGROUND_AV)
+            static_cast<BattleGroundAV*>(bg)->HandleQuestComplete(quest_id, this);
```

and gate the two mine supply quests on `CanPlayerDoMineQuest` from the gameobject-use path that
offers them.

---

## U16 — the Alterac Valley guard upgrade stops one graveyard short

**Files:** `src/game/BattleGround/BattleGroundAV.cpp`
**Symbols:** `BattleGroundAV::HandleQuestComplete` (:178-180)
**Severity:** Frostwolf Hut's guards are never upgraded; the other six graveyards are. Latent behind
U14 — it only becomes observable once `HandleQuestComplete` is reachable.

### What happens

The armour-scrap upgrade walks the graveyard nodes with a strictly-less-than bound:

```cpp
                for (uint8 i = BG_AV_NODES_FIRSTAID_STATION; i < BG_AV_NODES_FROSTWOLF_HUT; ++i)
                    if (m_nodes[i].owner == teamIdx && m_nodes[i].state == POINT_CONTROLLED)
                        PopulateNode(AVNodeIds(i));
```

`AVNodeIds` runs `BG_AV_NODES_FIRSTAID_STATION = 0` … `BG_AV_NODES_FROSTWOLF_HUT = 6`, then the
towers from `BG_AV_NODES_DUNBALDAR_SOUTH = 7`. The seven graveyards are therefore `0..=6`, but the
loop covers `0..=5`: Frostwolf Hut, the Horde keep graveyard, is excluded. Its guards keep whatever
rank they were posted at when it was last captured, while the six other graveyards step up.

### Reproduction

(Requires U14 fixed first, or the loop will not run at all.)

1. As the Horde, hold Frostwolf Hut and Frostwolf Graveyard.
2. Hand in *Enemy Booty* (7224) / *More Booty!* (6741) twenty-five times.
3. Expected: both graveyards field Seasoned Defenders.
   Actual: Frostwolf Graveyard upgrades, Frostwolf Hut does not.

### Suggested fix

Include the last graveyard by bounding on the first tower instead:

```cpp
-                for (uint8 i = BG_AV_NODES_FIRSTAID_STATION; i < BG_AV_NODES_FROSTWOLF_HUT; ++i)
+                for (uint8 i = BG_AV_NODES_FIRSTAID_STATION; i < BG_AV_NODES_DUNBALDAR_SOUTH; ++i)
```

---

## U17 — `PopulateNode`'s guard despawn pairs the previous owner with the *new* owner's rank

**Files:** `src/game/BattleGround/BattleGroundAV.cpp`
**Symbols:** `BattleGroundAV::PopulateNode` (:585-604)
**Severity:** when the two teams have handed in different numbers of armour scraps, assaulting a
graveyard leaves the defending team's guards standing on it. Latent behind U14.

### What happens

`PopulateNode` computes one `graveDefenderType` — from the node's **current** `owner` — and uses it
for both the spawn and the despawn:

```cpp
        uint32 graveDefenderType;
        if (m_teamQuestStatus[teamIdx][0] < 500)
            graveDefenderType = 0;
        ...
        if (m_nodes[node].state == POINT_CONTROLLED)
            SpawnEvent(BG_AV_MAX_NODES + node, teamIdx * BG_AV_MAX_GRAVETYPES + graveDefenderType, true);
        else
            SpawnEvent(BG_AV_MAX_NODES + node, m_nodes[node].prevOwner * BG_AV_MAX_GRAVETYPES + graveDefenderType, false);
```

The despawn arm names `prevOwner`'s team index but the *current* owner's rank. `SpawnEvent` returns
immediately when asked to despawn an event that is not the active one:

```cpp
    if (event2 == BG_EVENT_NONE || (spawn && IsActiveEvent(event1, event2)) || (!spawn && !IsActiveEvent(event1, event2)))
        return;
```

So whenever the assaulting team's rank differs from the previous owner's, the computed `event2` is
not the live one, the despawn silently does nothing, and the previous owner's guards remain on a
graveyard that is now contested — and stay there, because the next `PopulateNode` for that node will
spawn the new owner's set on top rather than clearing them.

### Reproduction

(Requires U14 fixed first.)

1. As the Alliance, hand in twenty-five *Armor Scraps* so the Alliance rank is 1 while the Horde's
   is still 0.
2. Assault a Horde-held graveyard.
3. Expected: the Horde guards despawn while the node is contested.
   Actual: they stay standing — `SpawnEvent(.., 1 * 4 + 1, false)` names an event that is not
   active, since the live one is `1 * 4 + 0`.

### Suggested fix

Compute the despawn from the previous owner's own rank, not the new owner's:

```cpp
         else
-            SpawnEvent(BG_AV_MAX_NODES + node, m_nodes[node].prevOwner * BG_AV_MAX_GRAVETYPES + graveDefenderType, false);
+        {
+            PvpTeamIndex prevIdx = m_nodes[node].prevOwner;
+            uint32 prevDefenderType = /* the same ladder, read with m_teamQuestStatus[prevIdx][0] */;
+            SpawnEvent(BG_AV_MAX_NODES + node, prevIdx * BG_AV_MAX_GRAVETYPES + prevDefenderType, false);
+        }
```

---

## U18 — the Ichman/Mulverick air-strike arm increments counter 3 but tests counter 1

**Files:** `src/game/BattleGround/BattleGroundAV.cpp`
**Symbols:** `BattleGroundAV::HandleQuestComplete` (:198-203)
**Severity:** the quota milestone for the third air-strike beacon pair fires off the wrong counter.
Today only a `DEBUG_LOG` depends on it, so the effect is limited to a misleading log line — but the
counter it reads is the one the *first* beacon pair fills, and the events the log is a placeholder
for would inherit the mistake. Latent behind U14.

### What happens

Each `Call of Air` pair has its own counter — `[1]` for Slidore/Guse, `[2]` for Vipore/Jeztor,
`[3]` for Ichman/Mulverick. The third arm writes `[3]` and then reads `[1]`:

```cpp
        case BG_AV_QUEST_ICHMANS_FLEET:
        case BG_AV_QUEST_MULVERICKS_FLEET:
            m_teamQuestStatus[teamIdx][3]++;
            reputation = 5;
            if (m_teamQuestStatus[teamIdx][1] == 30)
                DEBUG_LOG("BattleGroundAV: Quest %i completed (need to implement some events here", questid);
            break;
```

Its two sibling arms both test the counter they just incremented (`[1] == 120`, `[2] == 60`), so the
`[1]` here is a copy-paste slip. As written the milestone fires on the 30th *Slidore/Guse* turn-in
provided an Ichman/Mulverick turn-in happens to follow it, and never fires for reaching 30
Ichman/Mulverick turn-ins.

### Reproduction

(Requires U14 fixed first.)

1. Hand in *Call of Air - Ichman's Fleet* (6943) thirty times without touching Slidore's.
2. Expected: the "quest completed" debug line for the third beacon pair.
   Actual: nothing is logged; `m_teamQuestStatus[teamIdx][1]` is still 0.

### Suggested fix

```cpp
-            if (m_teamQuestStatus[teamIdx][1] == 30)
+            if (m_teamQuestStatus[teamIdx][3] == 30)
```

---

## U19 — `WorldModel::modelFlags` is shared mutable state, so `ignoreM2Model` on a game object's model is load-order dependent

**Files:** `src/game/vmap/WorldModel.h`, `src/game/vmap/VMapManager2.cpp`,
`src/game/vmap/MapTree.cpp`, `src/game/vmap/GameObjectModel.cpp`
**Symbols:** `WorldModel::setModelFlags` (`WorldModel.h:126`), `VMapManager2::acquireModelInstance`
(`VMapManager2.cpp:310`), `StaticMapTree::LoadMapTile` (`MapTree.cpp:312`, `:401`),
`GameObjectModel::initialize` (`GameObjectModel.cpp:91`)
**Severity:** whether a spell/chase line of sight passes through a game object built from an `.mdx`
depends on whether some *other*, unrelated map tile happens to have that same model statically
spawned and loaded at that moment.

### What happens

`WorldModel` carries the `MOD_M2` bit that `ignoreM2Model` tests:

```cpp
bool WorldModel::IntersectRay(const G3D::Ray& ray, float& distance, bool stopAtFirstHit, bool ignoreM2Model) const
{
    if (ignoreM2Model && (modelFlags & MOD_M2))
        return false;
```

`modelFlags` is **not** stored in the `.vmo` file. `WorldModel::writeFile` writes only `RootWMOID`
into the `WMOD` chunk, and `readFile` reads only `RootWMOID` back:

```cpp
if (result && fwrite("WMOD", 1, 4, wf) != 4) result = false;
chunkSize = sizeof(uint32) + sizeof(uint32);
if (result && fwrite(&chunkSize, sizeof(uint32), 1, wf) != 1) result = false;
if (result && fwrite(&RootWMOID, sizeof(uint32), 1, wf) != 1) result = false;
```

So the value comes solely from the constructor default and from the single writer:

```cpp
WorldModel(): RootWMOID(0), modelFlags(0) {}
...
WorldModel* model = vm->acquireModelInstance(iBasePath, spawn.name);
if (model)
    model->setModelFlags(spawn.flags);       // MapTree.cpp:312 and :401 — the only two calls
```

`acquireModelInstance` returns **one refcounted `WorldModel` per filename**, shared by every
consumer:

```cpp
ModelFileMap::iterator model = iLoadedModelFiles.find(filename);
if (model == iLoadedModelFiles.end()) { ... }
model->second.incRefCount();
return model->second.getModel();
```

`GameObjectModel::initialize` acquires through that same map and never calls `setModelFlags`:

```cpp
iModel = ((VMAP::VMapManager2*)VMAP::VMapFactory::createOrGetVMapManager())
             ->acquireModelInstance(sWorld.GetDataPath() + "vmaps/", it->second.name);
```

Two consequences follow:

1. A display model that is **never** statically spawned keeps `modelFlags == 0`. Its game objects
   block `ignoreM2Model = true` casts even though the model is an M2.
2. A display model that **is** also statically spawned somewhere has `MOD_M2` written into the shared
   instance by whichever map tile loaded it. From that moment its game objects become transparent to
   `ignoreM2Model = true` casts — and stay so, on every map, for as long as any tile holds the
   reference. Unloading the last referencing tile and reloading it can flip the value back.

The observable behaviour of a door or an ice block therefore depends on unrelated tile-load order.

### Reproduction

Not data-dependent; it is a static property of the flag's storage. To observe it:

1. Pick a `GameObjectDisplayInfo` row whose model is an `.mdx`/`.m2` that is also placed by an ADT
   (`MDDF`) somewhere — the two name sets overlap heavily.
2. Start a world where that ADT tile is **not** loaded. Spawn the game object. Have a creature chase a
   target through it — `TargetedMovementGenerator` passes `ignoreM2Model = true`
   (`TargetedMovementGenerator.cpp:603`, `:899`, `:993`). The model blocks.
3. Move a player onto the ADT tile so `StaticMapTree::LoadMapTile` runs `setModelFlags(spawn.flags)`
   on the shared `WorldModel`.
4. Repeat the chase. The same game object is now transparent, with no state change of its own.

### Suggested fix

`modelFlags` describes the *model file*, not the spawn, so it should not be a mutable field on a
shared instance written from spawn records. Either persist it into the `.vmo` alongside `RootWMOID`
at extraction time (the extractor already knows: `model.cpp:187` sets `uint32 flags = MOD_M2;`), or
move it out of `WorldModel` and onto the per-instance holders that have a spawn to read it from
(`ModelInstance` already stores its own `flags`, and `GameObjectModel` would gain one from
`GameObjectModelData`).

---

## U20 — `ModelInstance::intersectPoint` keeps `adtId` from the nearest model but `rootId`/`groupId`/`flags` from the last one

**File:** `src/game/vmap/ModelInstance.cpp`
**Symbol:** `ModelInstance::intersectPoint` (:65-97)
**Severity:** where two WMO instances overlap at a point, `getAreaInfo` can return a
`(rootId, adtId, groupId)` triple that no `WMOAreaTable.dbc` row holds, so the area lookup falls
through to the terrain grid and the interior's own area is lost.

### What happens

`StaticMapTree::getAreaInfo` accumulates into one `AreaInfo` across every model instance whose bound
contains the point. Per instance:

```cpp
if (iModel->IntersectPoint(pModel, zDirModel, zDist, info))
{
    Vector3 modelGround = pModel + zDist * zDirModel;
    float world_Z = ((modelGround * iInvRot) * iScale + iPos).z;
    if (info.ground_Z < world_Z)
    {
        info.ground_Z = world_Z;
        info.adtId = adtId;
    }
}
```

`WorldModel::IntersectPoint` writes three of the four fields **unconditionally** on any hit:

```cpp
info.rootId = RootWMOID;
info.groupId = callback.hit->GetWmoID();
info.flags   = callback.hit->GetMogpFlags();
info.result  = true;
```

Only `adtId` is guarded by the `ground_Z` comparison. So when instance A is hit first with the higher
surface and instance B is hit second with a lower one, the result keeps A's `adtId` and B's
`rootId`/`groupId`/`flags` — a triple assembled from two different buildings. `TerrainInfo::GetAreaFlag`
then queries `GetWMOAreaTableEntriesByTripple(rootId, adtId, groupId)` with it and finds nothing.

The same mismatch corrupts `IsOutdoors`, which reads only `flags` and so answers for whichever
instance happened to be visited last rather than the one the player is standing on.

### Reproduction

Not data-dependent in the sense of needing a particular DB row, but it needs overlapping geometry:
any point where two distinct WMO placements' bounding boxes intersect and both have collision below
the point — a building placed against a bridge or a cave mouth. `getAreaInfo` there returns a mixed
triple whenever the tree happens to visit the lower building last.

### Suggested fix

Move all four assignments under the height test, so one hit wins the whole record:

```cpp
-        if (iModel->IntersectPoint(pModel, zDirModel, zDist, info))
+        AreaInfo candidate;
+        if (iModel->IntersectPoint(pModel, zDirModel, zDist, candidate))
         {
             Vector3 modelGround = pModel + zDist * zDirModel;
             float world_Z = ((modelGround * iInvRot) * iScale + iPos).z;
             if (info.ground_Z < world_Z)
             {
                 info.ground_Z = world_Z;
-                info.adtId = adtId;
+                info.adtId   = adtId;
+                info.rootId  = candidate.rootId;
+                info.groupId = candidate.groupId;
+                info.flags   = candidate.flags;
+                info.result  = true;
             }
         }
```

---

## U21 — `CreatureLinkingAggroDelay` is never read; the deferral it was added for uses `CreatureCheckForHelpAggroDelay`

**Files:** `src/game/World/World.cpp` (:475), `src/game/World/World.h` (:195),
`src/game/Entities/Unit.cpp` (:581)
**Symbols:** `CONFIG_UINT32_CREATURE_LINKING_AGGRO_DELAY`, `Unit::TriggerAggroLinkingEvent`
**Severity:** a documented config option silently does nothing; setting it has no effect, and the
creature-linking / spawn-group aggro fan-out is instead governed by an unrelated key.

### What happens

`CreatureLinkingAggroDelay` is registered and documented:

```cpp
// World.cpp:475
setConfig(CONFIG_UINT32_CREATURE_LINKING_AGGRO_DELAY, "CreatureLinkingAggroDelay", 2000);
```

```
#    CreatureLinkingAggroDelay
#        Time after which spawn_group and linking aggro is triggered
#        Default: 2000 (2 seconds)
```

A repository-wide grep for `CONFIG_UINT32_CREATURE_LINKING_AGGRO_DELAY` returns exactly two hits —
the enum member and the `setConfig` line above. **It is never read.**

The deferral it exists for is in `Unit::TriggerAggroLinkingEvent`, which queues the linking event,
the creature-group event and the assistance call behind a timer:

```cpp
// Unit.cpp:581
m_events.AddEvent(new UnitLambdaEvent(...),
    m_events.CalculateTime(sWorld.getConfig(CONFIG_UINT32_CREATURE_CHECK_FOR_HELP_AGGRO_DELAY)));
```

That reads `CreatureCheckForHelpAggroDelay`, not the key added alongside the deferral. Both default
to `2000`, so the substitution is invisible on a stock config and only shows up on a realm that
tunes one of the two — where changing `CreatureLinkingAggroDelay` does nothing and changing
`CreatureCheckForHelpAggroDelay` moves the linking and spawn-group aggro as a side effect.

The pairing was introduced together in commit `ae23e6add` ("Creature: Implement
CreatureLinkingAggroDelay"), and is unchanged at `ead2f062b`.

### Reproduction

1. Set `CreatureLinkingAggroDelay = 10000` and `CreatureCheckForHelpAggroDelay = 2000`.
2. Pull a creature that is the master of a `creature_linking_template` row with
   `LINKING_EVENT_AGGRO`.
3. The linked slave aggroes after ~2 s, not the configured 10 s.
4. Swap the two values and the linked aggro moves to 10 s, showing that only
   `CreatureCheckForHelpAggroDelay` is in play.

### Suggested fix

Read the key the option names, and keep the check-for-help key for the assistance call it names:

```cpp
-            m_events.CalculateTime(sWorld.getConfig(CONFIG_UINT32_CREATURE_CHECK_FOR_HELP_AGGRO_DELAY)));
+            m_events.CalculateTime(sWorld.getConfig(CONFIG_UINT32_CREATURE_LINKING_AGGRO_DELAY)));
```

If the intent is that one timer governs all three bodies, then `CreatureLinkingAggroDelay` should be
removed from `World.cpp` and from `mangosd.conf.dist.in` rather than left as a knob that does
nothing.

---

## U22 — a WMO liquid whose `LiquidType.dbc` entry does not exist is reported as **magma**

**File:** `src/game/Maps/GridMap.cpp`
**Symbol:** `TerrainInfo::getLiquidStatus` (:1054-1122)
**Severity:** water can be flagged `MAP_LIQUID_TYPE_MAGMA`, which
`Player::UpdateTerainEnvironmentFlags` turns into `ENVIRONMENT_FLAG_IN_MAGMA` and the mirror timer
turns into periodic `DAMAGE_LAVA` — a player takes fire damage for swimming.

### What happens

The vmap arm reads the liquid's `LiquidType.dbc` entry off the hit `GroupModel` and derives the flag
byte from that row's `Type` column:

```cpp
uint32 liquidFlagType = 0;
if (LiquidTypeEntry const* liq = sLiquidTypeStore.LookupEntry(liquid_type))
    liquidFlagType = liq->Type;
...
data->type_flags = 1 << liquidFlagType;
```

When `LookupEntry` fails, `liquidFlagType` is left at its initialiser `0` and the code stores
`1 << 0`. `GridMapDefines.h` defines that bit as `MAP_LIQUID_TYPE_MAGMA` — the `Type` column of
`LiquidType.dbc` row 3, *Magma*. So an **unknown** liquid is not reported as "no liquid" or as
water, it is reported as lava.

The GridMap arm of the same function does not have the defect: `GridMap::getLiquidStatus` computes
`type` entirely inside `if (LiquidTypeEntry const* liquidEntry = sLiquidTypeStore.LookupEntry(entry))`,
so a missing row leaves `type` at the raw `MAP_LIQUID_TYPE_DEEP_WATER` bits and the function returns
`LIQUID_MAP_NO_WATER`.

### Reproduction

The reachable path is an entry that `GetLiquidMask` (a free function in `namespace VMAP`,
`VMapManager2.cpp:272`, carrying the comment `// wotlk uses dbc`) admits but `sLiquidTypeStore` does
not hold. It maps entries `41` and `61` to `MAP_LIQUID_TYPE_WATER`:

```cpp
case 41: return MAP_LIQUID_TYPE_WATER;
case 61: return MAP_LIQUID_TYPE_WATER;
```

but the 1.12.1 `LiquidType.dbc` ships exactly five rows — `1` Water, `2` Ocean, `3` Magma, `4` Slime,
`21` Naxxramas - Slime. So a `.vmo` whose `WmoLiquid::iType` is 41 or 61 passes every caller's
`MAP_ALL_LIQUIDS` mask, fails `LookupEntry`, and is handed to the player as magma. `iType` reaches
those values through `WMOGroup::ConvertToVMAPGroupWmo`'s root-flag-`0x4` branch, which copies
`MOGP.liquidType` verbatim and then skips the normalising `switch` for any value `>= 21`.

There is a second, currently unreachable path: with `ReqLiquidType == 0` the mask test is skipped
entirely, so entry `0` ("no liquid resolved", which the same converter can produce when
`MOGP.liquidType == 15` and every `MLIQ` tile flag is disabled) also reaches `1 << 0`. No caller in
the tree passes `0` today, so this one is latent.

### Suggested fix

Treat an unresolvable entry as no liquid, matching the GridMap arm — the flag byte should never be
synthesised from an initialiser that happens to collide with a real liquid class:

```cpp
     if (data)
     {
-        uint32 liquidFlagType = 0;
-        if (LiquidTypeEntry const* liq = sLiquidTypeStore.LookupEntry(liquid_type))
-            liquidFlagType = liq->Type;
+        LiquidTypeEntry const* liq = sLiquidTypeStore.LookupEntry(liquid_type);
+        if (!liq)
+            return LIQUID_MAP_NO_WATER;
+        uint32 liquidFlagType = liq->Type;
```

---

## U23 — `goober.cooldown` can never throttle anything: `GameObject::Use` overwrites it before returning

**Files:** `src/game/Entities/GameObject.cpp`
**Symbols:** `GameObject::Use` (:1461), its use-throttle (:1478-1486) and its
`GAMEOBJECT_TYPE_GOOBER` arm (:1640-1665); `GameObjectInfo::GetCooldown` (GameObject.h:458)
**Severity:** one of the two template fields `GetCooldown()` exists to serve is inert. Five 1.12
goober templates carry a cooldown, and none of them is throttled by it.

### What happens

`GameObject::Use` opens with a use-throttle keyed on the template cooldown:

```cpp
// test only for exist cooldown data (cooldown timer used for door/buttons reset that not have use cooldown)
uint32 cooldown = GetGOInfo()->GetCooldown();
if ( cooldown > 0)
{
    if (m_cooldownTime > sWorld.GetGameTime())
        return;

    m_cooldownTime = sWorld.GetGameTime() + cooldown;
}
```

`GetCooldown()` returns `trap.cooldown` for a trap and `goober.cooldown` for a goober, and `0` for
every other type. For a trap the arm at the bottom of the same function re-arms the *same* value
(`m_cooldownTime = time(nullptr) + (goInfo->trap.cooldown ? goInfo->trap.cooldown : 4)`, :1595), so
the throttle holds.

For a goober it does not. `m_cooldownTime` is a single scalar, and the GOOBER arm unconditionally
overwrites it further down the same call (:1660):

```cpp
if (GetGOInfo()->id != 185871)
    m_cooldownTime = time(nullptr) + info->GetAutoCloseTime();
else // hypothesis - consumable GOs despawn immediately
    m_cooldownTime = time(nullptr) + 1;
```

So by the time `Use` returns, the value written at :1485 is gone and the window the *next* `Use`
tests at :1482 is `GetAutoCloseTime()` — `goober.autoCloseTime / 0x10000` — never
`goober.cooldown`. The field is read, stored and discarded within one call.

### Measured effect on 1.12.1 content

Five goober templates carry a non-zero `goober.cooldown` (`gameobject_template.data6` where
`type = 10`), and four of them also carry `autoCloseTime = 0`:

| entry | name | `autoCloseTime` (data3) | `cooldown` (data6) | intended throttle | actual throttle |
|---|---|---|---|---|---|
| 22234 | Signal Torch | 0 | 180 | 180 s | none |
| 164883 | Cleansed Whipper Root | 0 | 1500 | 25 min | none |
| 180452 | Blastenheimer 5000 Ultra Cannon | 0 | 5 | 5 s | none |
| 180515 | Blastenheimer 5000 Ultra Cannon | 0 | 5 | 5 s | none |
| 153556 | Thaurissan Relic | 196608 | 10 | 10 s | 3 s |

`GO_FLAG_IN_USE` is latched over the same `m_cooldownTime` window and is what
`WorldSession::HandleGameObjectUseOpcode` (:300) tests, so the observable result is that the four
`autoCloseTime = 0` goobers are re-usable as fast as a client can send `CMSG_GAMEOBJ_USE`, and the
Thaurissan Relic is throttled for 3 s rather than its stated 10.

### Reproduction

1. Stand next to Cleansed Whipper Root (`GO 164883`, Felwood) — or spawn one with
   `.gobject add 164883`.
2. Click it repeatedly. Its `goober.spellId` lands on every click; nothing waits out the
   1500-second cooldown the template asks for.
3. Contrast a trap with a cooldown (`trap.cooldown`, `data5`), which does hold its window.

### Suggested fix

Give the goober arm the same "only if the throttle did not already set it" discipline the trap arm
has — i.e. do not clobber a cooldown the entry gate has just armed:

```cpp
-            if (GetGOInfo()->id != 185871)
-                m_cooldownTime = time(nullptr) + info->GetAutoCloseTime();
-            else // hypothesis - consumable GOs despawn immediately
-                m_cooldownTime = time(nullptr) + 1;
+            // the entry throttle (:1478-1486) has already armed `cooldown` when the template
+            // carries one; the auto-close window must not shorten it
+            time_t autoClose = time(nullptr) +
+                (GetGOInfo()->id != 185871 ? info->GetAutoCloseTime() : 1);
+            if (autoClose > m_cooldownTime)
+                m_cooldownTime = autoClose;
```

Note that `m_cooldownTime` doubles as the goober's `GO_FLAG_IN_USE` / `GO_JUST_DEACTIVATED` timer
(:550-555), so lengthening it also holds the goober `GO_ACTIVATED` for the cooldown — which is what
the flag lockout would have to do anyway for the throttle to be visible to the client.

---

## U24 — a looping loot reference is "disarmed" into a live item drop instead of being ignored

**Files:** `src/game/Loot/LootMgr.cpp`
**Symbols:** `IsValidReference` (:73), `LootTemplate::Process` (:2609), `LootItem::LootItem` (:2336)
**Severity:** a `reference_loot_template` cycle turns one of its rows into a phantom drop of that
row's `item` column, at that row's chance, with a stack size that can be zero — rather than into the
inert row the code says it is making.

### What happens

`IsValidReference` breaks a detected reference loop by zeroing the offending row's `mincountOrRef`:

```cpp
// set it to 0 so it will be ignored from now
lsi.mincountOrRef = 0;
return false;
```

Nothing ignores it. `mincountOrRef == 0` is not `< 0`, so `LootTemplate::Process` no longer treats
the row as a reference and falls into the plain-item branch (`:2647`):

```cpp
if (Entrie.mincountOrRef < 0)                   // References processing
{ ... }
else                                            // Plain entries (not a reference, not grouped)
{
    loot.AddItem(Entrie);                       // Chance is already checked, just add
}
```

`AddItem` builds a `LootItem`, whose constructor rolls the stack size from the same field (`:2364`):

```cpp
count = urand(li.mincountOrRef, li.maxcount);   // constructor called for mincountOrRef > 0 only
```

The trailing comment states the invariant the zeroing has just broken. `urand(0, maxcount)` can
return `0`, so the corpse gains a zero-count entry of `Entrie.itemid` — and when it returns
non-zero, a drop that the content author never wrote.

`mincountOrRef == 0` is otherwise impossible: `IsValidItemTemplate` (:322) rejects it at load with
*"wrong mincountOrRef (%d) - skipped"*. The disarming path is the only producer of the state the
loader exists to exclude.

### Reproduction

1. Insert a self-referential reference row, e.g.
   `INSERT INTO reference_loot_template (entry, item, ChanceOrQuestChance, groupid, mincountOrRef, maxcount)
   VALUES (34567, 2589, 100, 0, -34567, 1);`
   and point some creature's `LootId` at a template that references `34567`.
2. Start the server. The log shows
   `Critical: Table 'reference_loot_template' reference 34567 (reference id) is pointing to itself.`
3. Kill that creature repeatedly. Its loot contains Linen Cloth (2589) — the `item` column of the
   row that was supposed to have been switched off.

### Suggested fix

Make the row genuinely inert. Either skip a zeroed row in `Process`:

```cpp
 for (auto const& Entrie : Entries)
 {
+    if (Entrie.mincountOrRef == 0)              // disarmed by IsValidReference
+        continue;
     // Check condition
```

or, better, erase the row from `Entries` / the group it sits in at load, so the group's
equal-chanced denominator is corrected too and nothing downstream has to know about the sentinel.

---

## U25 — the nonexistent-refloot warning always names refloot id 0

**Files:** `src/game/BattleGround/BattleGroundMgr.cpp`
**Symbols:** `BattleGroundMgr::CreateInitialBattleGrounds` (:512)
**Severity:** cosmetic, but it removes the only clue the message exists to give.

### What happens

The local is zeroed before it is printed:

```cpp
uint32 playerSkinReflootId = fields[8].GetUInt32();
if (playerSkinReflootId && !sLootMgr.ExistsRefLootTemplate(playerSkinReflootId))
{
    playerSkinReflootId = 0;
    sLog.outErrorDb("Table `battleground_template` for id %u associated with nonexistent refloot id %u. Setting to 0.", bgTypeId, playerSkinReflootId);
}
```

so the message always reads *"...associated with nonexistent refloot id 0. Setting to 0."* The
administrator is told a value is wrong but not which value, and "0" is precisely the value that
cannot have triggered the branch (the `playerSkinReflootId &&` guard excludes it).

### Reproduction

`UPDATE battleground_template SET PlayerSkinReflootId = 999999 WHERE id = 1;` and start the server.

### Suggested fix

Log before zeroing:

```cpp
 if (playerSkinReflootId && !sLootMgr.ExistsRefLootTemplate(playerSkinReflootId))
 {
-    playerSkinReflootId = 0;
     sLog.outErrorDb("Table `battleground_template` for id %u associated with nonexistent refloot id %u. Setting to 0.", bgTypeId, playerSkinReflootId);
+    playerSkinReflootId = 0;
 }
```

---

## U26 — every `SetModeFlags` call builds the `PetModeFlags` word with the react and command halves swapped

**Files:** `src/game/Entities/Pet.h`, `src/game/Entities/Pet.cpp`, `src/game/Entities/Player.cpp`
**Symbols:** `enum PetModeFlags` (Pet.h:51-64), `Pet::TickLoyaltyChange` (Pet.cpp:810, :819),
`Player::Unmount` (Player.cpp:1844)
**Severity:** every `SMSG_PET_MODE` for a pet that is not both `REACT_DEFENSIVE` and
`COMMAND_FOLLOW` carries a word the client cannot read as the stance the pet is actually in.

### What happens

`PetModeFlags` names two triples. The low bits are a **command** triple and the `0x100` bits a
**react** triple:

```cpp
enum PetModeFlags
{
    PET_MODE_STAY              = 0x0000000,   // COMMAND_STAY       == 0
    PET_MODE_FOLLOW            = 0x0000001,   // COMMAND_FOLLOW     == 1
    PET_MODE_ATTACK            = 0x0000002,   // COMMAND_ATTACK     == 2

    PET_MODE_PASSIVE           = 0x0000000,   // REACT_PASSIVE      == 0
    PET_MODE_DEFENSIVE         = 0x0000100,   // REACT_DEFENSIVE    == 1
    PET_MODE_AGGRESSIVE        = 0x0000200,   // REACT_AGGRESSIVE   == 2

    PET_MODE_DISABLE_ACTIONS   = 0x8000000,

    PET_MODE_DEFAULT           = PET_MODE_FOLLOW | PET_MODE_DEFENSIVE,
};
```

All three sites that ever compose a stance word do it the other way round — react in the low bits,
command shifted into `0x100`:

```cpp
SetModeFlags(PetModeFlags(AI()->GetReactState() | charmInfo->GetCommandState() * 0x100));
```

The two agree only because `REACT_DEFENSIVE` and `COMMAND_FOLLOW` are both `1`, so the default
`0x101` is right by coincidence. Any other stance is transposed:

| pet's actual stance | word sent | what the enum names that word |
|---|---|---|
| `REACT_DEFENSIVE`, `COMMAND_FOLLOW` | `0x101` | `FOLLOW\|DEFENSIVE` — correct |
| `REACT_AGGRESSIVE`, `COMMAND_FOLLOW` | `0x102` | `ATTACK\|DEFENSIVE` — wrong on both halves |
| `REACT_PASSIVE`, `COMMAND_STAY` | `0x000` | `STAY\|PASSIVE` — right by coincidence (both zero) |
| `REACT_DEFENSIVE`, `COMMAND_STAY` | `0x001` | `FOLLOW\|PASSIVE` — wrong on both halves |

`Pet::TickLoyaltyChange`'s two rebellion arms are where this is most visible: the "turn aggressive"
arm sets `REACT_AGGRESSIVE` and then announces `0x102`, and the "stay + passive" arm sets
`COMMAND_STAY`/`REACT_PASSIVE` and announces `0x000`, which the enum reads as stay + passive purely
because both constants are zero.

### Reproduction

Summon a pet, set it to Aggressive, mount and dismount. `Player::Unmount` sends `SMSG_PET_MODE` with
`0x102`; by the enum's own names that is `PET_MODE_ATTACK | PET_MODE_DEFENSIVE`, not
`PET_MODE_FOLLOW | PET_MODE_AGGRESSIVE`.

### Suggested fix

One of the two has to move. If the enum is right, every composition site becomes:

```cpp
-SetModeFlags(PetModeFlags(AI()->GetReactState() | charmInfo->GetCommandState() * 0x100));
+SetModeFlags(PetModeFlags(charmInfo->GetCommandState() | AI()->GetReactState() * 0x100));
```

If the composition is right, the enum's two triples should swap names and values so that
`PET_MODE_DEFENSIVE == 0x1` and `PET_MODE_FOLLOW == 0x100`. Which way round the 1.12 client wants it
decides that, and only a client can answer it — which is why this is filed as a report rather than
carried as a change.

---

## U27 — `Player::LoadPet`'s mounted arm is unreachable

**Files:** `src/game/Entities/Player.cpp`, `src/game/Entities/Pet.cpp`
**Symbols:** `Player::LoadPet` (:15101-15116), `Pet::LoadPetFromDB` (:224),
`Player::IsPetNeedBeTemporaryUnsummoned` (:19787)
**Severity:** dead code; harmless, but it reads as a behaviour that exists and does not.

### What happens

```cpp
void Player::LoadPet()
{
    if (IsInWorld())
    {
        Pet* pet = new Pet;
        if (!pet->LoadPetFromDB(this, pet->GetPetSpawnPosition(this), 0, 0, true, 0, true))
        {
            delete pet;
            return;
        }
        if (IsMounted())
            pet->SetModeFlags(PET_MODE_DISABLE_ACTIONS);
    }
}
```

`LoadPetFromDB` returns `false` for a mounted owner: it asks
`owner->IsPetNeedBeTemporaryUnsummoned(nullptr)` (:224), and that function's mounted arm takes the
`else` branch for a null `pet` and returns `true` unconditionally (:19792-19801). So when
`IsMounted()` would be true, `LoadPetFromDB` has already returned `false` and the function returned
at the `delete pet` above. The `SetModeFlags` line can never run.

### Reproduction

Log out mounted with a pet out, log back in. The pet is stored as temporarily-unsummoned and comes
back on dismount; the `SetModeFlags` line is not involved either way. A breakpoint on it is never
hit.

### Suggested fix

Remove the `if (IsMounted())` arm, or — if greying the bar at login was the intent — move it to
`Player::ResummonPetTemporaryUnSummonedIfAny`, which is where a login-stored pet actually comes back.

---

## U28 — `character_stats` rows outlive the character, and a recycled guid inherits them

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::DeleteFromDB` (:4027), `Player::_SaveStats` (:16283)
**Severity:** an external armory reads one character's paperdoll under another character's name;
the table grows without bound on a realm that ever enables `PlayerSave.Stats.MinLevel`.

### What happens

`_SaveStats` writes one `character_stats` row per character, keyed by `guid`:

```cpp
SqlStatement stmt = CharacterDatabase.CreateStatement(delStats, "DELETE FROM character_stats WHERE guid = ?");
stmt.PExecute(GetGUIDLow());

stmt = CharacterDatabase.CreateStatement(insertStats, "INSERT INTO character_stats (guid, maxhealth, ...
```

`Player::DeleteFromDB`'s `case 0` then enumerates 21 `DELETE FROM character_*` statements for the
character being removed (`:4181-4202`) — `character_action`, `character_aura`,
`character_battleground_data`, `character_gifts`, `character_homebind`, `character_instance`,
`character_inventory`, `character_queststatus`, `character_reputation`, `character_skills`,
`character_spell`, `character_spell_cooldown`, `character_social`, `character_pet`, and the rest —
but **not** `character_stats`. `sql/base/characters.sql` declares the table with
`PRIMARY KEY (guid)` and no foreign key, so nothing removes the row on the database side either.

The row therefore survives the character. `characters.guid` is `AUTO_INCREMENT`, and MySQL resets
`AUTO_INCREMENT` to `MAX(guid) + 1` on restart for InnoDB before 8.0 (and any realm that ever
renumbers or restores characters can reuse a guid deliberately), so a later character can be created
on a freed guid and will read as the deleted character's stats until its own first `_SaveStats`
— which, with `PlayerSave.Stats.MinLevel` set to anything above 1, is not until it reaches that
level.

`case 1` (the unlink) is unaffected in kind but not in effect: the row stays correct there, because
the character itself stays.

### Reproduction

1. `PlayerSave.Stats.MinLevel = 1`, `CharDelete.Method = 0`.
2. Create a character, log in, log out. `SELECT * FROM character_stats WHERE guid = <guid>;` — one row.
3. Delete the character from the character-selection screen.
4. `SELECT * FROM character_stats WHERE guid = <guid>;` — **the row is still there**, and
   `SELECT * FROM characters WHERE guid = <guid>;` is empty.

### Suggested fix

Add the table to the `case 0` block, beside the other 21:

```cpp
 CharacterDatabase.PExecute("DELETE FROM character_spell_cooldown WHERE guid = '%u'", lowguid);
+CharacterDatabase.PExecute("DELETE FROM character_stats WHERE guid = '%u'", lowguid);
 CharacterDatabase.PExecute("DELETE FROM item_instance WHERE owner_guid = '%u'", lowguid);
```

---

## U29 — `Spawns.ZoneArea` drops the tail of both tables it regenerates, and short-batches the first gameobjects

**Files:** `src/game/Globals/ObjectMgr.cpp`
**Symbols:** `ObjectMgr::GenerateZoneAndAreaIds` (:6067)
**Severity:** `creature_zone` and `gameobject_zone` are regenerated incomplete — up to 99 missing
creatures, up to 99 missing gameobjects, and a first gameobject batch that is short by however many
creatures were left over.

### What happens

The generator accumulates `VALUES` tuples into `query` and flushes every 100 rows:

```cpp
std::string baseCreature = "INSERT INTO creature_zone(Guid, ZoneId, AreaId, WmoGroupId) VALUES";
int i = 0;
int total = 0;
std::string query = "";
for (auto& data : mCreatureDataMap)
{
    ...
    query += "(" + ... + "),";
    ++i; ++total;
    if (i >= 100)
    {
        std::string finalQuery = baseCreature + query;
        finalQuery[finalQuery.length() - 1] = ';';
        WorldDatabase.DirectExecute(finalQuery.c_str());
        query = "";
        i = 0;
    }
}
```

Three defects follow:

1. **The creature loop never flushes its remainder.** When the loop ends with `0 < i < 100` the
   accumulated tuples are simply dropped. With `mCreatureDataMap.size() % 100 != 0` — which is the
   normal case — the last up-to-99 creatures never reach `creature_zone`.
2. **`i` and `query` are not reset between the two loops.** The gameobject loop reuses whatever `i`
   and `query` the creature loop left behind, so its first flush fires after only `100 - i`
   gameobjects, and (worse) that first `INSERT INTO gameobject_zone` still carries the leftover
   **creature** tuples in `query`, writing creature guids into `gameobject_zone`.
3. **The gameobject loop never flushes its remainder either**, for the same reason as (1).

`total` is incremented but never read.

### Reproduction

`Spawns.ZoneArea = 1` and start the server, then:

```sql
SELECT (SELECT COUNT(*) FROM creature) AS spawns, (SELECT COUNT(*) FROM creature_zone) AS written;
```

`written` is `spawns - (spawns % 100)`. Repeat for `gameobject` / `gameobject_zone`, and check
whether any `gameobject_zone.Guid` is absent from `gameobject` (the leaked creature tuples).

### Suggested fix

Reset the accumulator between the loops and flush the remainder of each, e.g. by extracting the
flush into a lambda:

```cpp
auto flush = [](std::string const& base, std::string& q)
{
    if (q.empty())
        return;
    std::string finalQuery = base + q;
    finalQuery[finalQuery.length() - 1] = ';';
    WorldDatabase.DirectExecute(finalQuery.c_str());
    q.clear();
};
```

called with `if (i >= 100) { flush(baseCreature, query); i = 0; }` inside each loop and
`flush(baseCreature, query); i = 0;` after the creature loop, `flush(baseGo, query);` after the
gameobject one.

---

## U30 — `RockbiterWeaponSelector` is registered but dataless: the 36494..36777 spells it selects exist in no shipped SQL

**Files:** `src/game/Spells/Scripts/Scripting/ClassScripts/Shaman.cpp:103-232`, `sql/base/dbc/original_data/Spell.sql`, `sql/base/dbc/cmangos_fixes/Spell.sql`
**Symbols:** `RockbiterWeaponSelector`
**Severity:** the Rockbiter rework never fires; the Elemental Weapons talent has no effect on Rockbiter Weapon.

### What happens

The script fires from a dummy at `EFFECT_INDEX_1` of the Rockbiter imbue ranks and casts one of the
server-side spells 36494..36777, selected by imbue rank and the Elemental Weapons talent
(priority 29080 > 29079 > 16266). Neither half of the data it needs exists in the shipped SQL:

- the imbue templates (8017, 8018, 8019, 10399, 16314, 16315, 16316) carry only `Effect1 = 54`
  (ENCHANT_ITEM_TEMPORARY) in `original_data/Spell.sql` — there is no dummy at effect 2, so the
  script's trigger point never executes;
- no spell rows exist anywhere in 36494..36777: not in `original_data/Spell.sql`, not in
  `cmangos_fixes/Spell.sql` (its only INSERT is the QA 1517x block), not in any
  `sql/updates/mangos/z*.sql` including `z2836_01_mangos_cls_rework.sql` (which touches creature
  columns only), and not in classic-db.

Live Rockbiter behavior therefore falls back to the client-DBC equip-spell enchants
(29/6/1/503/1663/683/1664 → the 10400-family passives), on which Elemental Weapons has no effect.
The script and its `spell.sql` registration are dead code as shipped.

---

## U31 — Retaliation answers a frontal swing twice, and its rear-attack gate never fires

**Files:** `src/game/Spells/Scripts/Scripting/ClassScripts/Warrior.cpp:63-74`,
`src/game/Spells/UnitAuraProcHandler.cpp:481-484, 844-853`, `src/game/Entities/Object.cpp:1530-1544`
**Symbols:** `RetaliationWarrior::OnProc`, `Unit::HandleDummyAuraProc` (`case 20230`),
`WorldObject::IsFacingTargetsBack`
**Severity:** Retaliation deals roughly double its intended counterattack damage from the front, and
counterattacks that upstream means to gate out are the only ones gated in.

### What happens

Two independent handlers answer one Retaliation proc:

- the `AuraScript` (`Warrior.cpp:63-74`) casts **20240**, guarded by
  `victim->IsFacingTargetsBack(attacker)`. That predicate is true only when the *victim* stands
  behind the attacker's back arc, which a melee attacker swinging at the warrior never satisfies —
  so the guard essentially never vetoes, and in particular does **not** veto a rear attack, which
  is what its own comment ("check attack comes not from behind") says it is for;
- because the script returns `SPELL_AURA_PROC_OK`, the proc walk (`UnitAuraProcHandler.cpp:481-484`)
  continues into the legacy `case 20230` arm (`:844-853`), which triggers **22858** behind the real
  from-behind gate `!HasInArc(pVictim)`.

Net effect per swing taken: a frontal attacker is counterattacked twice (20240 + 22858), a rear
attacker once (20240 only, since 22858's gate rejects it). Retail 1.12 Retaliation counterattacks
once and does not answer attacks from behind at all — the inverse of both halves.

The 2020 script (`f3f9a628d`) was added without removing the legacy dummy arm it was replacing;
the same double-registration pattern also survives in Seal of the Crusader (see the
`m_modAttackBaseDPSPct /= 1.4` arm at `SpellAuras.cpp:1561-1573` alongside its 2020 script),
recorded and fixed separately as U36.

---

## U32 — `CreatureStaticFlags::CAN_WIELD_LOOT` is inoperative, and it empties the corpses it is set on

**Files:** `src/game/Loot/LootMgr.cpp`, `src/game/Entities/Creature.cpp`
**Symbols:** `Loot::FillLoot` (:952), `Loot::Loot(Player*, Creature*, LootType)` (:1665),
`Loot::GetQualifiedWeapons` (:2084), `Creature::InitEntry` (:403), `Creature::PrepareBodyLootState`
(:1067)
**Severity:** the feature never does anything, **and** every creature carrying the flag drops no
items at all — 38 templates / 233 spawns on current classic-db, including the Deadmines boss
Rhahk'Zor (644).

### What happens

`CAN_WIELD_LOOT` (`0x80`) is meant to make a creature show, in its weapon slots, the first weapons
its own loot table rolled. `Creature::InitEntry` prepares the body loot at spawn and reads it back:

```cpp
if (GetSettings().HasFlag(CreatureStaticFlags::CAN_WIELD_LOOT)) // override from loot if any
{
    PrepareBodyLootState(nullptr);
    if (m_loot != nullptr)
    {
        auto [mh, oh, ranged] = m_loot->GetQualifiedWeapons();
        if (mh != 0) SetVirtualItem(VIRTUAL_ITEM_SLOT_0, mh);
        ...
```

`PrepareBodyLootState(nullptr)` reaches, with `looter == nullptr`:

```cpp
if (looter || GetSettings().HasFlag(CreatureStaticFlags::CAN_WIELD_LOOT))
    m_loot = new Loot(looter, this, LOOT_CORPSE);
```

and the `LOOT_CORPSE` arm of that constructor calls

```cpp
if ((creatureInfo->LootId && FillLoot(creatureInfo->LootId, LootTemplates_Creature, player, false)) || creatureInfo->MaxLootGold > 0)
```

with `player == nullptr`. But `Loot::FillLoot` opens with

```cpp
bool Loot::FillLoot(uint32 loot_id, LootStore const& store, Player* lootOwner, bool /*personal*/, bool noEmptyError)
{
    // Must be provided
    if (!lootOwner)
        return false;
```

so **no items are ever rolled**. `9cb5d4a5b` ("Creature: Implement
`CreatureStaticFlags::CAN_WIELD_LOOT`") relaxed the constructor's own `if (!player)` guard to admit
a null player for this flag, but not `FillLoot`'s, which predates it. Two consequences follow.

**1 — the feature is dead code.** `GetQualifiedWeapons` iterates `m_lootItems`, which is empty, so it
returns `{0, 0, 0}` and no `SetVirtualItem` call is ever made. No creature has ever wielded its loot.

**2 — the corpse is emptied.** The spawn-built `Loot` survives, holding only money (the
`creatureInfo->MaxLootGold > 0` arm still runs `GenerateMoneyLoot`) and an **empty `m_ownerSet`**
(`SetGroupLootRight` is reached only under `else if (player)`). At death,
`Unit::DealDamage` → `Creature::PrepareBodyLootState(killer)` hits the guard added by the same
commit:

```cpp
// if can weild loot - already generated on spawn
if (GetSettings().HasFlag(CreatureStaticFlags::CAN_WIELD_LOOT) && m_loot != nullptr && m_loot->GetLootType() == LOOT_CORPSE)
    return;
```

and returns immediately, so the killer is never added as an owner and the item roll — which every
other creature gets here — never happens. The body yields its gold and nothing else. Before
`9cb5d4a5b` these 38 templates rolled `creature_loot_template` normally at death.

Two smaller defects in the same path: the live creature is flagged
`UNIT_DYNFLAG_LOOTABLE` from spawn (the `if (!isLootedForAll)` arm runs while it is still alive),
and `GetQualifiedWeapons`'s main-hand test parses as
`(a == INVTYPE_WEAPON) || (a == INVTYPE_WEAPONMAINHAND) || ((a == INVTYPE_2HWEAPON) && oh == 0)`,
which is unlikely to be the intended grouping given `oh` is still 0 on the first iteration.

### Reproduction

```sql
SELECT entry, name, lootid, maxlootgold FROM creature_template WHERE staticflags1 & 0x80 <> 0;
```

Pick any row with a non-empty `creature_loot_template` for its `lootid` — e.g. 644 Rhahk'Zor — kill
it, and observe that the corpse offers money only, and that the creature carried no weapon model
from its loot table. Compare against the same creature with `staticflags1 & 0x80` cleared, which
drops its table normally.

### Suggested fix

`FillLoot` needs to tolerate a null owner for this one path, since a spawn-time roll has no owner by
construction. `LootTemplate::Process` and `LootTemplate::PlayerOrGroupFulfilsCondition` already guard
their own `lootOwner` uses, so the roll itself is null-safe; the per-owner `allowedGuid` loop below
is a no-op on an empty `m_ownerSet`. Replacing the blanket

```cpp
if (!lootOwner)
    return false;
```

with a check that admits the ownerless corpse-at-spawn case would make `GetQualifiedWeapons` see real
items.

That alone still leaves defect 2, because the spawn-built loot has no owner set. The
`PrepareBodyLootState` early return has to establish loot rights before it returns, e.g.

```cpp
if (GetSettings().HasFlag(CreatureStaticFlags::CAN_WIELD_LOOT) && m_loot != nullptr && m_loot->GetLootType() == LOOT_CORPSE)
{
    if (Player* looter = GetSettings().HasFlag(CreatureStaticFlags3::CAN_BE_MULTITAPPED) ? dynamic_cast<Player*>(killer) : GetLootRecipient())
        m_loot->SetGroupLootRight(looter);
    return;
}
```

so the killer can open the body the spawn rolled. The `UNIT_DYNFLAG_LOOTABLE` set at spawn should
also be withheld until the creature actually dies.

---

## U105 — Wyvern Sting's poison hand-over is skipped whenever the victim is stunned by anything else

**Files:** `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Aura::HandleAuraModStun` (the `HasAuraType(SPELL_AURA_MOD_STUN)` early return at
:2514, the `SPELLFAMILY_HUNTER` Wyvern Sting tail at :2519-2545)
**Severity:** Wyvern Sting silently loses its damage-over-time half in any fight where a second stun
overlaps the sleep.

### What happens

Wyvern Sting's design is a sleep that, when it ends, hands over to a poison DoT on the same victim.
That hand-over is implemented as a tail inside the stun aura's removal handler — but the handler
returns early, before reaching it, whenever the victim still carries another `SPELL_AURA_MOD_STUN`
aura:

```cpp
if (target->HasAuraType(SPELL_AURA_MOD_STUN))
    return;                       // exists so SetStunned(false) is not run while still stunned
…
// SPELLFAMILY_HUNTER: Wyvern Sting → cast the paired DoT
```

The guard is bookkeeping for `SetStunned(false)`: it must not clear the stunned state while another
stun is active. Gating the Wyvern Sting hand-over on it as well is incidental to where the tail was
placed. Concretely: a hunter Wyvern Stings a target that is then Intimidation-stunned, the sleep
expires while the stun is still up, and the poison never applies — the hunter loses the DoT for
reasons that have nothing to do with Wyvern Sting.

The fix is to move the family tail above the early return (or out of the stun handler entirely).

---

## U33 — the felhunter can never Devour Magic off itself, because a per-aura test is loop-invariant

**Files:** `src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp:249`
**Symbols:** `DevourMagic::OnCheckCast`
**Severity:** Devour Magic self-cast always fails with `SPELL_FAILED_NOTHING_TO_DISPEL`, so a
felhunter cannot remove a magic debuff from itself — which retail 1.12 allowed.

### What happens

The check-cast scans the *target's* aura holders and admits the cast when it finds a dispellable
one:

```cpp
auto auras = target->GetSpellAuraHolderMap();
for (auto itr : auras)
    if (itr.second->GetTarget()->GetObjectGuid() != caster->GetObjectGuid() && spell->Dispel == DISPEL_MAGIC && …)
        return SPELL_CAST_OK;
```

`itr.second->GetTarget()` is the unit whose holder map is being iterated — it is `target` for every
iteration. So `GetTarget() != caster` does not vary per aura the way its placement suggests; it is
`target != caster` hoisted into the loop, and when the felhunter is its own target every candidate
is rejected regardless of what it carries. The cast then always fails.

If the intent was to skip auras the caster itself applied, the test would need to compare the
holder's *caster* (`GetCasterGuid()`), not its target.

---

## U34 — Frenzied Regeneration casts its heal on every tick, including when no rage was drained

**Files:** `src/game/Spells/SpellAuras.cpp:1106-1119`
**Symbols:** `Aura::TriggerSpell` (the `SPELLFAMILY_DRUID` Frenzied Regeneration arm)
**Severity:** cosmetic but persistent — a rageless bear emits a `heal 0` combat-log entry once a
second for the buff's full 10 ticks, to itself and every onlooker, and parsers count it as healing
done.

### What happens

Each tick drains up to 10 rage and converts it:

```cpp
int32 lRage = target->GetPower(POWER_RAGE);
if (lRage > 100) lRage = 100;
target->ModifyPower(POWER_RAGE, -lRage);
int32 FRTriggerBasePoints = int32(lRage * m_modifier.m_amount / 10);
target->CastCustomSpell(target, 22845, &FRTriggerBasePoints, …);
```

There is no `lRage == 0` guard, so a bear that entered the buff with no rage — or ran dry partway
through, which is the normal case, since the buff drains 10 rage a second — still casts 22845 with
base points 0 on every remaining tick. The cast lands, logs, and heals nothing.

Guarding the cast on `lRage > 0` leaves the healing behavior identical and stops the empty log
lines.

---

## U35 — `MELEE_BASED_TRIGGER_MASK` lists `TAKE_RANGED_ABILITY` twice and omits `TAKE_RANGED_ATTACK`

**Files:** `src/game/Spells/SpellMgr.h:1694-1702`
**Symbols:** `MELEE_BASED_TRIGGER_MASK`, `NEGATIVE_TRIGGER_MASK`
**Severity:** a ranged auto-attack taken is not recognised as a hostile landing, so the
all-positive-effects drop that `NEGATIVE_TRIGGER_MASK` guards does not apply to it.

### What happens

The macro pairs the DEAL and TAKE flag of each attack type — melee swing, melee ability, ranged
attack, ranged ability — except that the ranged-attack pair is broken:

```cpp
#define MELEE_BASED_TRIGGER_MASK (PROC_FLAG_DEAL_MELEE_SWING     | \
                                  PROC_FLAG_TAKE_MELEE_SWING     | \
                                  PROC_FLAG_DEAL_MELEE_ABILITY   | \
                                  PROC_FLAG_TAKE_MELEE_ABILITY   | \
                                  PROC_FLAG_DEAL_RANGED_ATTACK   | \
                                  PROC_FLAG_TAKE_RANGED_ABILITY  | \   // ← should be TAKE_RANGED_ATTACK
                                  PROC_FLAG_DEAL_RANGED_ABILITY  | \
                                  PROC_FLAG_TAKE_RANGED_ABILITY)       // ← duplicate
```

`PROC_FLAG_TAKE_RANGED_ABILITY` appears in both the fifth and eighth positions, and
`PROC_FLAG_TAKE_RANGED_ATTACK` (0x00000080) appears nowhere, so it is absent from
`NEGATIVE_TRIGGER_MASK` as well. The duplicate is a no-op in a bitwise OR, which is why the mistake
is invisible at the use sites: the mask simply silently lacks one flag.

---

## U36 — Seal of the Crusader's damage reduction is applied twice

**Files:** `src/game/Spells/Scripts/Scripting/ClassScripts/Paladin.cpp:24-34`,
`src/game/Spells/SpellAuras.cpp:1561-1573`
**Symbols:** `SealOfTheCrusader::OnApply`, `Aura::HandleAuraDummy`
**Affects:** 21082, 20162, 20305, 20306, 20307, 20308 (all six ranks)
**Severity:** a seal designed to be DPS-neutral becomes a ~28% DPS loss on the weapon term,
contradicting the 1.12 client tooltip.

### What happens

Seal of the Crusader raises attack speed by 40% and reduces weapon damage to compensate. Two
handlers apply that compensation independently:

- the 2020 class script pushes `reduction = (-100 × amount) / (amount + 100)` = −28.5714% into
  `UNIT_MOD_DAMAGE_MAINHAND TOTAL_PCT`;
- `Aura::HandleAuraDummy` separately runs
  `ApplyPercentModFloatVar(target->m_modAttackBaseDPSPct[BASE_ATTACK], 40, !apply)`, i.e.
  `m_modAttackBaseDPSPct /= 1.4`.

They occupy different slots of `Player::CalculateMinMaxDamage` — `TOTAL_PCT` multiplies the whole
swing while `m_modAttackBaseDPSPct` scales only `GetBaseWeaponDamage`'s raw min/max — so neither
supersedes the other and the two compound to roughly ×0.51 on the weapon term.

The design identity is exact: `1.4 × (1 − 0.285714) = 1.0`. Applying it once is DPS-neutral, which
is the entire point of the seal. The `HandleAuraDummy` arm is the pre-script spelling of the same
mechanic and was never deleted when the script landed — the same omission that produced the
Retaliation double-fire (U31).

---

## U37 — WITHDRAWN (not an upstream defect; the defect is in this port's loader)

This entry claimed that the zeroed `spell_proc_event` rows of ranks 2+ (Master of Elements 29075/29076,
Magic Absorption 29444-29447) shadow the gated rank-1 row upstream. That reading is backwards, and the
entry is kept only so the number is not silently reused.

`SpellRankHelper::RecordRank` (`src/game/Spells/SpellMgr.cpp:525-541`) runs
`IsValidCustomRank` (:611-619) on every non-first-rank row. A row with `ppmRate == 0` fails it and
returns **before `AddEntry`**, so it is never loaded. `FillHigherRanks` then copies rank 1's row to
every rank without one. Upstream therefore gates all ranks correctly.

The port loads every row verbatim (`crates/world-core/src/spells.rs` `proc_events`), and
`SpellStore::proc_event` prefers a rank's own row. The stub rows DO shadow rank 1 in the port, and
not only for these talents. In the local import (2026-10-20), Seal of Command 20915/20918/20919/20920
carry `ppmRate 0` against rank 1's 7, so ranks 2+ proc at the template chance. The Master of Elements
"DELIBERATE DEVIATION" in `world.rs` exists only because of this loader defect. Tracked as
`DEEP_W2_partial` (lead a08-03, F60). Fixed: `SpellStore::proc_event` now ignores a non-first-rank row
with `ppmRate == 0` and answers with rank 1's row, as the upstream loader does.

---

## U38 — WITHDRAWN (not an upstream defect)

This entry claimed that a finisher landing on both its enemy and its caster made Ruthlessness roll
twice upstream. That is wrong, and the entry is kept only so the number is not silently reused.

CMaNGOS **does** carry the guard, in `src/game/Spells/UnitAuraProcHandler.cpp` `case 14157:`:

```cpp
// Only trigger if you are not the target (Slice and Dice casts twice, ignore on you, keep on target)
if (pVictim->GetObjectGuid() != GetObjectGuid())
{
    spell->AddTriggeredSpell(trigger_spell_id);
    return SPELL_AURA_PROC_OK;
}
else
    return SPELL_AURA_PROC_FAILED;
```

vmangos carries the same rule for its main-target combo triggers (`case 15250`, "applied only for
main target"). The double roll was OUR defect — the guard had simply not been ported — and it is
fixed in this port, pinned by
`world::tests::a_combo_granting_trigger_refuses_the_finishers_self_landing`.

---

## U39 — Wrenix's Gizmotronic Apparatus hands out the opposite item from the button pressed

**Files:** classic-db `gossip_menu_option` (menu 524), `dbscripts_on_gossip` (52401, 52402)
**Symbols:** the two `action_script_id` values on menu 524
**Affects:** Wrenix's Gizmotronic Apparatus (creature 7166), Ratchet — the Barrens questing around
level 16
**Severity:** the machine is unusable as labelled; a player who wants one item must know to press
the other button.

### What happens

The apparatus is a gossip dispenser with two buttons:

```
gossip_menu_option (menu 524)
  id 0  'Press the yellow button labeled ''Thieves'' Tools.''   action_script_id 52402
  id 1  'Press the red button labeled ''E.C.A.C.'''             action_script_id 52401

dbscripts_on_gossip
  52401  command 15 (CAST_SPELL) datalong 9949  -- 'cast Thieves'' Tool Rack Conjure'
  52402  command 15 (CAST_SPELL) datalong 9977  -- 'cast Conjure E.C.A.C'
```

The spells resolve unambiguously: `spell_template` 9949 is `Thieves' Tool Rack Conjure`, effect 24
(`SPELL_EFFECT_CREATE_ITEM`) creating item 5060 `Thieves' Tools`; 9977 is `Conjure E.C.A.C`, effect
24 creating item 7970 `E.C.A.C.`.

So the *Thieves' Tools* button casts the E.C.A.C. conjure and the *E.C.A.C.* button casts the
Thieves' Tools conjure. The two `action_script_id` values are transposed. The script comments and
the spell names agree with each other and disagree only with the button text, which is what makes
the direction of the error unambiguous: the scripts are right, the wiring is crossed.

Verified present in the upstream classic-db dump itself, so this is imported faithfully rather
than an import defect.

Reported in-game (report 79): "When you get Thieves Tools and ECAC from Wrenix's Gizmotronic
Apparatus you get Thieves Tools when you select ECAC and the other way around".

### Fixed here

`crates/db/migrations/vanilla/0010_u39_wrenix_apparatus_button_swap.sql` swaps the two
`action_script_id` values back so each button casts the conjure its label names.

---

## U40 — `Player::CanStoreItems` checks each traded item's `MaxCount` against the pre-trade bags

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::CanStoreItems` (:9198), its `CanTakeMoreSimilarItems(pItem)` call (:9273)
**Severity:** a trade can leave the receiver holding more of a `MaxCount` item than the cap allows,
but only when the giver was already over the cap.

### What happens

`WorldSession::HandleAcceptTradeOpcode` validates the whole incoming side of a trade in one call:

```cpp
hisCanCompleteInfo.Result = trader->CanStoreItems(myItems, TRADE_SLOT_TRADED_COUNT);
myCanCompleteInfo.Result  = _player->CanStoreItems(hisItems, TRADE_SLOT_TRADED_COUNT);
```

`CanStoreItems` walks the incoming array and, per item, asks:

```cpp
// item is 'one item only'
InventoryResult res = CanTakeMoreSimilarItems(pItem);
if (res != EQUIP_ERR_OK)
    return res;
```

`CanTakeMoreSimilarItems` resolves the held count with `GetItemCount(entry, true, pItem)` — a read
of the receiver's *current* inventory. The function's free-slot bookkeeping is accumulated across
the loop (`inv_slot_items`, `inv_bags`, `inv_keys` are updated per item), but the `MaxCount` check
is not: every iteration re-reads the same pre-trade totals.

So two copies of the same `MaxCount 1` item, placed in two trade slots of one window, are each
tested against "the receiver holds zero" and both pass. The receiver ends the trade holding two.

The same omission is present in vmangos (`src/game/Objects/Player.cpp`, `CanStoreItems` :9572, the
`CanTakeMoreSimilarItems` call at :9648).

### Why it is mostly latent

Reaching it needs a giver who already holds two copies of a `MaxCount 1` item, which the rest of the
inventory code is designed to prevent. It therefore acts as an amplifier for any other duplication
bug rather than as a duplication source of its own — once one over-cap stack exists anywhere, the
trade window will happily replicate that state onto another character instead of stopping it.

### Suggested fix

Accumulate the counts already granted by earlier items in the same call and add them to the held
count before comparing against `MaxCount`, the way the slot bookkeeping is already accumulated.

---

## U41 — `SkipCinematics = 1` never matches the account's first character, so the intro replays

**Files:** `src/game/Entities/CharacterHandler.cpp`
**Symbols:** `WorldSession::HandleCharCreateOpcode` (:453-506)
**Severity:** cosmetic — with `SkipCinematics = 1` (show the intro only for the first character of a
race) the intro plays a second time for an account whose only character is of that race.

### What happens

The same-race scan reads the first row of the result set *before* the loop, then starts the loop
with `NextRow()`:

```cpp
Field* field = queryResult2->Fetch();
uint8 acc_race  = field[0].GetUInt32();
...
while (skipCinematics == CINEMATICS_SKIP_SAME_RACE && !have_same_race)
{
    if (!queryResult2->NextRow())
        break;

    field = queryResult2->Fetch();
    acc_race = field[0].GetUInt32();

    have_same_race = race_ == acc_race;
}
```

`acc_race` is assigned from row 0 outside the loop and then immediately overwritten by row 1 inside
it; the comparison `race_ == acc_race` never runs against row 0. Row 0 is consumed by the
`AllowTwoSideAccounts` team check above, which needs only one row — but that check runs
independently, so the same-race scan silently loses its first candidate.

For an account holding exactly one character, the result set has one row, `NextRow()` fails
immediately, and `have_same_race` stays `false`. `setCinematic(1)` (:506-507) is therefore not
called, and the second character of that race plays the intro again — the exact case the option
exists to suppress.

The same structure is present in vmangos (`src/game/CharacterHandler.cpp`, the
`CINEMATICS_SKIP_SAME_RACE` loop).

### Suggested fix

Compare row 0 before entering the loop, or restructure as a `do { … } while (NextRow())`.

---

## U42 — a declined guild invite is not recorded anywhere, so every recruiter in range re-offers forever

**Files:** in the `cmangos/playerbots` module —
`playerbot/strategy/actions/GuildManagementActions.cpp`,
`playerbot/strategy/actions/GuildCreateActions.cpp`; in the core —
`src/game/Guilds/GuildHandler.cpp`
**Symbols:** `GuildManageNearbyAction::Execute` (`GuildManagementActions.cpp:67-121`),
`PetitionOfferNearbyAction::Execute` (`GuildCreateActions.cpp:168-183`),
`WorldSession::HandleGuildDeclineOpcode` (`GuildHandler.cpp:214-238`)
**Severity:** a player who is not in a guild cannot stop being recruited. In a capital with a
populated bot roster the guild-invite and charter-signature dialogs re-open every few seconds,
indefinitely, and clicking Decline has no effect beyond the current popup.

### What happens

Both recruiting actions scan `"nearest friendly players"` and gate an unguilded candidate on a
*pending* invite and nothing else. `GuildManageNearbyAction::Execute` (:121):

```cpp
if (player->GetGuildIdInvited())
    continue;
```

`PetitionOfferNearbyAction::Execute` is identical (`GuildCreateActions.cpp:183`).

`GetGuildIdInvited()` is set when the invite is sent (`GuildHandler.cpp:124`,
`player->SetGuildIdInvited(GetPlayer()->GetGuildId())`) and cleared the moment the player answers.
`HandleGuildDeclineOpcode` notifies the inviter and then clears it (`:237`):

```cpp
GetPlayer()->SetGuildIdInvited(0);
```

Nothing else is written. There is no per-player record that the offer was made, and none that it
was refused — so the flag the scan consults is `0` again on the very next pass, and the candidate
is indistinguishable from one who has never been asked.

Both actions hang off the `random` trigger (`GuildStrategy::InitNonCombatTriggers`,
`GuildStrategy.cpp:9-15`, as `"offer petition nearby"` and `"guild manage nearby"`), which re-fires on the bot's own schedule for as long as it is in range.
The result compounds three ways:

- **One bot re-offers indefinitely.** Decline, and the same bot's next `random` tick sees a clear
  `GetGuildIdInvited()` and invites again.
- **Every other recruiter in range does the same, independently.** The gate is per *player*, not
  per (player, guild), but it is only ever set while a dialog is open — so once the player answers,
  every guilded officer bot within `sightDistance` is free to invite at once.
- **Ignoring the popup is the only thing that works.** A player who leaves the dialog open keeps
  `GetGuildIdInvited()` non-zero and is skipped. Answering — with either button — is what makes the
  spam resume. The one recorded refusal signal in the protocol is discarded.

The charter path is worse still: `PetitionOfferNearbyAction` has no equivalent of
`HandlePetitionDeclineOpcode` touching `GetGuildIdInvited()` at all, so a refused charter offer
leaves no trace of any kind.

### Suggested fix

Record the offer and the refusal per (player, guild) — and, for charters, per (player, petition) —
with a cooldown the scan consults alongside `GetGuildIdInvited()`, so that a decline suppresses the
declining guild for a long window and any decline briefly suppresses every recruiter. Recording the
*send* as well as the refusal is what covers the player who dismisses the dialog without answering.

---

## U43 — `IsInPlayerGuild` treats "both guildless" as a shared guild, so one guildless player admits the whole bot pool

**File:** `src/modules/PB2/playerbot/PlayerbotLoginMgr.cpp`
**Symbol:** `PlayerLoginInfo::IsInPlayerGuild` (:113-127)

```cpp
bool PlayerLoginInfo::IsInPlayerGuild(const LoginSpace& space) const
{
    if (space.realPlayerInfos.empty())
        return false;

    for (auto& player : space.realPlayerInfos)
    {
        if (player.guildId == guildId)
        {
            return true;
        }
    }

    return false;
}
```

`guildId` is `0` for a character in no guild, on both sides of the comparison. So when an online
player is guildless, `player.guildId == guildId` holds for **every guildless bot**, and the
predicate reports that each of them shares a guild with that player.

The sibling predicate on the very next lines gets this right. `PlayerLoginInfo::IsInPlayerGroup`
(:97-111) guards the sentinel explicitly:

```cpp
    if (space.realPlayerInfos.empty() || !groupId)
        return false;
```

`groupId` is guarded; `guildId` is not.

**Reproduction.** `guild` is the fourth login attempt in the shipped fallback table
(`PlayerbotAIConfig.cpp:299-308`, `loginCriteria.push_back({ "guild" })`), and the criterion is
consulted via `ADD_KEEP_CRITERIA(GUILD, info.IsInPlayerGuild(space))` (`PlayerbotLoginMgr.cpp:542`).
Log in one guildless character with no other players online. Attempt 3 then evaluates
`[maxbots, spareroom, offline, guild]` against the candidate pool; every guildless bot passes the
`guild` criterion, so the attempt is bounded only by `maxbots` and the per-interval login rate
rather than by the class/race and level brackets the later attempts exist to apply.

**Exposure:** not data-dependent in the sense of needing a particular row — it fires whenever an
online player has no guild, which is the normal state of a freshly created character. It is,
however, sensitive to how many bots are guildless: upstream seeds guilds for much of its pool
(`AiPlayerbot.RandomBotGuildCount`), so a mostly-guilded pool masks how wide the hole is.

### Suggested fix

Guard the sentinel exactly as `IsInPlayerGroup` does:

```cpp
    if (space.realPlayerInfos.empty() || !guildId)
        return false;
```

"Shares a guild with an online player" is what the criterion is named for and what the login
cascade uses it to mean; "is, like the player, in no guild at all" is not a relationship.

**Fixed here:** `crates/playerbot/src/login/criteria.rs` `is_in_player_guild` carries the
`guild_id == 0` guard, with the divergence noted at the function.

---

## U44 — seven `pool_*` pools have no `pool_template` row, so every Plaguebloom node in the game is unspawnable

**Files:** the world database (`classic-db`, verified at `Full_DB/ClassicDB_1_12_1_z2815.sql.gz`
with `Updates/` applied); `src/game/Pools/PoolManager.cpp`
**Symbols:** `PoolManager::LoadFromDB` (:606-649), `PoolGroup<T>::SpawnObject`
**Severity:** 198 gatherable nodes never spawn. Four of the seven pools are **every Plaguebloom
pool in the database**, so the herb cannot be gathered anywhere in Azeroth — which also strands
alchemy recipes and any quest wanting it.

### What happens

`pool_gameobject` places spawn points into seven pool ids that `pool_template` never defines:

| pool | members | description carried on the `pool_gameobject` rows |
|---|---|---|
| 8648 | 41 | Plaguebloom - Eastern Plaguelands - subzone 1 |
| 8654 | 56 | Plaguebloom - Eastern Plaguelands - subzone 2 |
| 8660 | 51 | Plaguebloom - Eastern Plaguelands - subzone 3 |
| 8667 | 43 | Plaguebloom - Eastern Plaguelands - subzone 4 |
| 5645 | 2 | Mineral nodes - Searing Gorge - multinodes subzone 19 |
| 5936 | 4 | Mineral nodes - Feralas - subzone 57 |
| 5937 | 1 | Mineral nodes - Feralas - subzone 58 |

`LoadFromDB` sizes the template vector from the table's maximum id and then fills only the rows
that exist (:616):

```cpp
mPoolTemplate.resize(max_pool_id + 1);
```

An id below that maximum with no row is therefore **not** rejected — the out-of-range guard at
:824 never fires for it — and it keeps a default-constructed `PoolTemplateData`, whose `MaxLimit`
is 0. `SpawnObject` then spawns while the live count is under that limit, so nothing is ever
spawned. There is no diagnostic: the content is silently absent.

The neighbouring pools show what the intended values were. Every sibling in the two mineral
multinode runs (5641, 5646, 5647, 5648, 5650; 5934, 5938, 5939) carries `max_limit` 1, and the
other four herbs in each Eastern Plaguelands subzone carry 1–5. Plaguebloom is the only herb of
the group with no template anywhere.

### Reproduction

```sql
SELECT DISTINCT pg.pool_entry
  FROM pool_gameobject pg
  LEFT JOIN pool_template pt ON pt.entry = pg.pool_entry
 WHERE pt.entry IS NULL;
```

Then fly to Eastern Plaguelands with Herbalism 285+ and find no Plaguebloom.

### Suggested fix

Add the seven `pool_template` rows. For the mineral pools `max_limit` 1 matches every sibling. For
the Plaguebloom pools, vmangos models the same zone as 15 single-node pools over 96 spawn points —
15 nodes up at once — which apportioned across classic-db's 191 spawn points by pool share gives
3 / 5 / 4 / 3.

**Fixed here:** `content-fixes/0006_pool_template_missing_herb_and_mineral_pools.sql`, written in
classic-db's dialect so it can be applied upstream verbatim. This port also reports the condition
rather than swallowing it — `world_core::pools` warns "pool missing from pool_template; its
members never spawn".

---

## U45 — four vendors carry the same items in `npc_vendor` and `npc_vendor_template`, and the client lists each twice

**Files:** the world database (`classic-db`; the Innkeeper Grosk half is introduced by
`Updates/4784_WDB-5753_c.6928.sql`); `src/game/Globals/ObjectMgr.cpp`
**Symbols:** `ObjectMgr::LoadVendors`, `ObjectMgr::IsVendorItemValid`
**Severity:** cosmetic but player-visible — 30 duplicated rows across four vendor windows.

### What happens

A creature's sale list is the union of its own `npc_vendor` rows and the `npc_vendor_template`
its `creature_template.vendortemplateid` names. The two are meant to be disjoint. Four creatures
list items in both:

| creature | template | duplicated items |
|---|---|---|
| 3530 Pyrewood Tailor | 201 | 6 |
| 3532 Pyrewood Leatherworker | 218 | 6 |
| 3536 Kris Legace | 220 | 6 of its 12 |
| 6928 Innkeeper Grosk | 1202 | 12 |

`LoadVendors` reports each colliding pair, but the message names only the creature and never the
item, so Innkeeper Grosk's twelve collisions arrive as twelve indistinguishable lines — and both
copies are kept regardless.

The first three collide in the base dump with byte-identical rows on both sides (`maxcount`,
`incrtime`, `slot` and `condition_id` all 0), so their `npc_vendor` rows carry nothing the shared
template does not already say.

6928 is a regression rather than an inherited duplicate. `Updates/4784_WDB-5753_c.6928.sql`
rewrote its `npc_vendor` into a complete, explicitly slotted 15-item list — three condition-gated
Love is in the Air items, then the twelve default innkeeper goods — but left `vendortemplateid`
= 1202 pointing at a template holding those same twelve.

### Reproduction

```sql
SELECT v.entry, t.vendortemplateid, COUNT(*) AS duplicated
  FROM npc_vendor v
  JOIN creature_template t ON t.entry = v.entry
  JOIN npc_vendor_template vt ON vt.entry = t.vendortemplateid AND vt.item = v.item
 GROUP BY v.entry, t.vendortemplateid;
```

Then open Innkeeper Grosk's vendor window and count two of every food and drink.

### Suggested fix

Two different fixes, because the two cases put the authoritative list in different places. For
3530, 3532 and 3536 the `npc_vendor` rows are the redundant half — drop the colliding ones and
let the shared template stand (3536's six non-colliding rows must survive). For 6928 the update's
list is the intended one and the only one carrying the slot ordering, so clear
`vendortemplateid`; deleting its `npc_vendor` rows instead would throw that ordering away.

**Fixed here:** `content-fixes/0007_vendor_lists_duplicated_between_npc_vendor_and_template.sql`.
This port's loader also names the offending items rather than emitting one anonymous line per
pair — see `crates/world-core/src/npc.rs`.

---

## U46 — a filled gameobject objective never darkens the objects it was counting

**File:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::KilledMonsterCredit` (:13544), `Player::CastedCreatureOrGO` (:13597),
`Player::HasQuestForGO` (:18490), `Player::UpdateForQuestWorldObjects` (:18526)
**Severity:** cosmetic but persistent — quest objects keep an interact cursor with nothing left to
do on them for the rest of the session.

### What happens

`GameObject::ActivateToQuest` opens with the "use/gather N of these" test
(`src/game/Entities/GameObject.cpp:1172`):

```cpp
    // if GO is ReqCreatureOrGoN for quest
    if (pTarget->HasQuestForGO(GetEntry()))
        return true;
```

and `HasQuestForGO` stops admitting the entry the moment the objective is full (:18518):

```cpp
                if ((-1)*GOId == qinfo->ReqCreatureOrGOId[j] && qs.m_creatureOrGOcount[j] < qinfo->ReqCreatureOrGOCount[j])
                    return true;
```

So the dyn-flags word an observer *should* now be told is zero. Nothing tells them. The credit
paths advance `m_creatureOrGOcount` and then reach the refresh only through completion
(`KilledMonsterCredit`, :13588):

```cpp
        if (CanCompleteQuest(questid))
            CompleteQuest(questid);
```

`CompleteQuest` → `SetQuestStatus` → `UpdateForQuestWorldObjects`. On a quest whose *other*
objectives are still unmet, `CanCompleteQuest` is false, so no refresh is sent at all — and the
remaining objects of that entry keep the `GO_DYNFLAG_LO_ACTIVATE` they were created with.

The sibling item path does not have this hole. `Player::ItemAddedQuestCheck` (:13444) handles the
same "objective full, quest not complete" case explicitly:

```cpp
                if (CanCompleteQuest(questid))
                    CompleteQuest(questid); // will call UpdateForQuestWorldObjects to clean sparkles for this quest on client
                else if (q_status.m_itemcount[j] == reqitemcount)
                    UpdateForQuestWorldObjects(); // call UpdateForQuestWorldObjects to remove sparkles from finished objective on client
```

The `else if` arm is exactly what the creature-or-GO path is missing. Its comment even names the
symptom: "remove sparkles from finished objective on client".

### Reproduction

Any quest with a gameobject objective plus a second, slower objective. Take the quest, use the
gameobject objective to its full count while leaving the other unmet, and stand where more spawns
of the same entry are in sight. They keep their interact cursor and answer clicks, awarding
nothing, until the quest completes or they leave and re-enter visibility.

**Exposure:** 76 gameobject entries on 1.12.1 data are named by a `ReqCreatureOrGOId` objective.
Quests whose GO objective is their *only* objective are unaffected (filling it completes the quest,
which refreshes).

### Suggested fix

Give `KilledMonsterCredit` and `CastedCreatureOrGO` the `else if` arm `ItemAddedQuestCheck`
already has:

```cpp
        if (CanCompleteQuest(questid))
            CompleteQuest(questid);
        else if (q_status.m_creatureOrGOcount[j] == reqCastCount)
            UpdateForQuestWorldObjects();
```

**Fixed here:** `crates/world-core/src/world.rs` `quest_credit_inner` refreshes when a gameobject
objective reaches its required count without the quest transitioning; the deviation is noted at the
call. Creature objectives are excluded — a corpse carries no quest highlight.

---

## U47 — `UpdateForQuestWorldObjects` skips the very objects `ActivateToQuest` admits first

**Files:** `src/game/Entities/Player.cpp`, `src/game/Globals/ObjectMgr.cpp`
**Symbols:** `Player::UpdateForQuestWorldObjects` (:18526),
`ObjectMgr::LoadGameObjectForQuests` (:8301), `GameObject::ActivateToQuest` (:1169)
**Severity:** a quest object that is not clickable until the player relogs — and, once used, stays
clickable for the rest of the session.

### What happens

The two predicates disagree about which gameobjects are quest objects.

`GameObject::ActivateToQuest` admits an object through **either** of two independent tests, and
takes the objective test *first*, before the precomputed set is consulted at all
(`src/game/Entities/GameObject.cpp:1172-1176`):

```cpp
    // if GO is ReqCreatureOrGoN for quest
    if (pTarget->HasQuestForGO(GetEntry()))
        return true;

    if (!sObjectMgr.IsGameObjectForQuests(GetEntry()))
        return false;
```

`ObjectMgr::LoadGameObjectForQuests`, which builds the set behind `IsGameObjectForQuests`, reads
only `gameobject_template` columns — quest relations, `chest.questId` / quest loot,
`_generic.questID`, `spellFocus.questID`, `goober.questId` (:8318-8373). It never looks at any
quest's `ReqCreatureOrGOId`. So an object named *only* by an objective is admitted by
`ActivateToQuest` and absent from `mGameObjectForQuestSet`.

`Player::UpdateForQuestWorldObjects` filters on the set (:18535):

```cpp
            if (GameObject* obj = GetMap()->GetGameObject(m_clientGUID))
                if (sObjectMgr.IsGameObjectForQuests(obj->GetEntry()))
                    obj->BuildValuesUpdateBlockForPlayerWithFlags(updateData, this, UF_FLAG_DYNAMIC);
```

Those objects are therefore lit correctly by the create block — `BuildValuesUpdate` calls
`ActivateToQuest`, which admits them — and then never refreshed for as long as they stay in
`m_clientGUIDs`. Accepting the quest beside them does nothing; the object only becomes clickable
after something rebuilds its create, i.e. after leaving and re-entering visibility, or a relog.

### Reproduction

Stand next to a `GAMEOBJECT_TYPE_GOOBER` whose `goober.questId` is 0 but which some quest names as
`ReqCreatureOrGOId`, and accept that quest without moving. The object does not become clickable.
Walk far enough away for it to be destroyed on the client, walk back, and it is.

**Exposure:** measured on 1.12.1 data — of the 76 gameobject entries named by a
`ReqCreatureOrGOId` objective, **26 are not in `mGameObjectForQuestSet`**. All 26 are goobers with
`goober.questId = 0`.

### Suggested fix

Fold the objectives into the set, so it covers everything `ActivateToQuest` can admit. In
`LoadGameObjectForQuests`, after the template scan, walk the quest templates:

```cpp
    for (auto const& itr : GetQuestTemplates())
        for (int j = 0; j < QUEST_OBJECTIVES_COUNT; ++j)
            if (itr.second->ReqCreatureOrGOId[j] < 0)
                mGameObjectForQuestSet.insert(-itr.second->ReqCreatureOrGOId[j]);
```

The set is only ever used as a cheap "can this entry matter to a quest at all" filter, so widening
it costs one hash lookup per refreshed object and cannot make any object activate that
`ActivateToQuest` would not have activated anyway.

**Fixed here:** `crates/world-core/src/quests.rs` indexes the objectives
(`QuestStore::is_go_objective`), and `crates/world-core/src/world/map_data_reads.rs`
`gameobject_can_activate_for_quests` is the widened filter the refresh uses — deliberately one arm
wider than the faithful `is_gameobject_for_quests` beside it, which stays as upstream has it.

---

## U48 — the per-zone fishing gate refuses fishing outright in every zone it does not list

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::CheckCast`, the `TARGET_LOCATION_CASTER_FISHING_SPOT` arm (:2043-2153), added by
`8b8406979` and `12bc8ce1a`
**Severity:** fishing is refused with `SPELL_FAILED_LOW_CASTLEVEL` wherever the hard-coded switch has
no entry.

### What happens

The new cast-time gate looks the bobber's zone and area up in a hard-coded switch of minimum fishing
skills (0/55/130/205/330, plus dungeons). Any place the switch does not name falls through to
**500**, above the 1.12 cap of 300. A cast there always fails: Mulgore, Ironforge, Moonglade and
Silithus are among the unlisted places.

### Why the port does not adopt it

The minimum fishing skill per area already lives in data, in `skill_fishing_base_level`, which upstream
itself loads. vmangos (`src/game/Objects/GameObject.cpp:1660-1700`) applies it at **catch** time, as
`skill >= zone_skill && skill - zone_skill + 5 >= roll`, and has no cast-time zone gate. The port
follows that model (`crates/world-core/src/world/fishing_state.rs`, `fishing_levels`), so there is no
fallback value that can lock a zone out.

### Suggested fix

Drive the gate from `skill_fishing_base_level` instead of the switch. A zone with no row is then
"no minimum", not 500.

---

## U49 — the weekly rank-point update adds the week's earning twice

**Files:** `src/game/Globals/ObjectMgr.cpp`, `src/game/Tools/Formulas.h`
**Symbols:** `ObjectMgr::DistributeRankPoints` (:3880-3888), `MaNGOS::Honor::CalculateRpDecay` (:184-197)
**Severity:** every player who earns rank points this week gets them twice, so ranks inflate week on
week.

### What happens

`CalculateRpDecay(rpEarning, RP)` is the whole update. It returns `RP + Delta`, where
`Delta = rpEarning - floor(0.2 * RP + 0.5)` (halved when negative, floored at -2500). So the week's
earning is already in the result. `DistributeRankPoints` assigns that to `RP` and then stores
`RP + itr->rpEarning`, which adds the earning a second time.

### Evidence it is a bug

vmangos `HonorMgr.cpp:159` stores `newRp = CalculateRpDecay(earning, oldRp)` and adds nothing more.
The decay formula exists to replace the old value. Adding the earning again turns a decaying
standing into a monotonically inflating one.

### What this port does

It stores `calculate_rp_decay(earning, stored_rp)` only: `honor::weekly_rank_points`, called from
`run_honor_maintenance` (`crates/world-core/src/world.rs`). Pinned by
`honor::tests::weekly_rank_points_counts_the_earning_once` (`DEEP_W8_pvp` lead honor-01).

---

## U50 — `ATTACKING_TARGET_BOTTOMAGGRO` returns the top of the threat list

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::SelectAttackingTarget`, the `ATTACKING_TARGET_BOTTOMAGGRO` arm (:12261-12278)
**Severity:** every "lowest threat" pick (`TARGET_T_HOSTILE_LAST_AGGRO` in EventAI, the
bottom-aggro selectors in ScriptDev and spell lists) lands on the tank whenever the tank passes the
filter.

### What happens

The arm advances a reverse iterator `ritr`, but the unit it looks up is read through the FORWARD
iterator `itr`, which still points at the head of the list:

```cpp
ThreatList::const_reverse_iterator ritr = threatlist.rbegin();
...
for (; ritr != threatlist.rend(); ++ritr)
{
    if (Unit* pTarget = GetMap()->GetUnit((*itr)->getUnitGuid()))
```

So the loop tests the top-threat unit on every pass and returns it as soon as it qualifies.

### Evidence it is a bug

The enum documents the value as "Selects targets from bottom aggro to top", the loop variable it
advances is the reverse iterator, and `position` is applied to that reverse iterator. Only the
dereference is wrong.

### What this port does

The reverse walk reads what it walks: `MapState::select_attacking_target`
(`crates/world-core/src/world/select_attacking.rs`) takes the first admitted unit from the tail.

---

## U51 — a respawn throws away the spawn's `npcflags` override

**Files:** `src/game/Entities/Creature.cpp`
**Symbols:** `Creature::SetDeathState`, the `JUST_ALIVED` arm (:1934-1936)
**Severity:** a spawn whose `creature_spawn_data_template.NpcFlags` overrides its template's comes
back from its first death with the template's npc flags instead (2 spawns in the classic content).

### What happens

`ResetEntry(true)` → `UpdateEntry` writes `UNIT_NPC_FLAGS` from `data->spawnTemplate->npcFlags`
when the spawn overrides it (:551-554). A few lines later the `JUST_ALIVED` arm writes it AGAIN,
from the bare template:

```cpp
// Flags after LoadCreatureAddon. Any spell in *addon
// will not be able to adjust these.
SetUInt32Value(UNIT_NPC_FLAGS, GetCreatureInfo()->NpcFlags);
```

### Evidence it is a bug

The comment states the intent: undo whatever `LoadCreatureAddon`'s auras did to the flags. That
intent is met by re-writing the value `UpdateEntry` just computed; the line predates the spawn
template overrides and was not updated when they were added, so it reverts them. `CreateFromProto`
honours the override on the first spawn, so a creature's npc flags differ between its first and
every later life.

### What this port does

A respawn restores the spawn-resolved npc flags: `Creature::reset_entry`
(`crates/world-core/src/entities.rs`) writes back the `entry_defaults` captured after the spawn
template was applied.

---

## U52 — the speed, haste and attack-power spellmods no longer reach a landed aura

**Files:** `src/game/Spells/SpellAuras.cpp`, `src/game/Spells/Spell.cpp`
**Symbols:** `Aura::CalculateAuraEffectValue` (:6050-6097), its only caller `Spell::CheckCast`
(:4978)
**Severity:** every `SPELLMOD_SPEED` (12), `SPELLMOD_HASTE` (23) and `SPELLMOD_ATTACK_POWER` (3)
modifier is inert — 23, 6 and 15 `spell_template` rows respectively: Permafrost, Improved Curse of
Exhaustion, Amplify Curse's Curse of Exhaustion half, Pathfinding, Camouflage, the Ghost Wolf PvP
boots, Improved Enslave Demon, Elemental Weapons, Improved Seal of the Crusader, Libram of Fervor.

### What happens

Commit 1ffc3a574 ("Move SpellMods out of Handlers", 2023) removed the `ApplySpellMod` calls from
`HandleAuraModIncreaseSpeed` / `HandleAuraModDecreaseSpeed`, the haste handlers and
`HandleAuraModAttackPower` (+ the `_PCT` and ranged twins) and gathered them into
`Aura::CalculateAuraEffectValue`:

```cpp
case SPELL_AURA_MOD_DECREASE_SPEED:
case SPELL_AURA_MOD_INCREASE_SPEED:
    if (Player* modOwner = caster->GetSpellModOwner())
        modOwner->ApplySpellMod(spellProto->Id, SPELLMOD_SPEED, value);
```

But nothing on the aura-creation path calls that function. Its one caller is `Spell::CheckCast`'s
"is a similar existing aura stronger" comparison (:4978); the `Aura` constructor runs only
`OnAuraValueCalculate`. The modifier therefore decides whether a recast is refused, and never what
the landed aura does.

### Evidence it is a bug

The commit's title says the calls were MOVED, not removed, and the function's switch is a copy of
the removed handler code. Before it, a Permafrost mage's Frostbolt slowed by 51% instead of 40%;
after it, by 40%, with no changelog entry.

### What this port does

The rolled-value fold of `apply_spell_auras` (`crates/world-core/src/world/aura_state.rs`) applies
the op `CalculateAuraEffectValue` names for the aura's kind to the aura's own amount, signed, after
`SPELLMOD_ALL_EFFECTS` — where the pre-1ffc3a574 handlers applied it.

---

## U53 — Unstuck in a dungeon with no entrance trigger dereferences a null pointer

**Files:** `src/game/Spells/SpellEffects.cpp`
**Symbols:** `Spell::EffectStuck` (:4338-4342)
**Severity:** a player who presses Help → Stuck with no Hearthstone ready, inside any dungeon map
that no `areatrigger_teleport` row targets, crashes the world server.

### What happens

The dungeon arm reads the entrance trigger without checking it:

```cpp
AreaTrigger const* trigger = sObjectMgr.GetMapEntranceTrigger(player->GetMapId());
player->NearTeleportTo(trigger->target_X, trigger->target_Y, trigger->target_Z, player->GetOrientation());
```

`ObjectMgr::GetMapEntranceTrigger` returns `nullptr` when no trigger's `target_map` is the map
(:6692-6720), so `trigger->target_X` is a null dereference.

### Evidence it is a bug

Every other caller of `GetMapEntranceTrigger` tests the result before using it
(`MovementHandler.cpp:121`, `CharacterHandler.cpp:813`, `Player.cpp:1937/4403/14352/18194`,
`Spell.cpp:5728`); the reset-instance login relocation even logs the missing-trigger case. A custom
or partially-scripted instance map without an entrance trigger row is enough to reach it.

### What this port does

`MapState::effect_stuck` (`crates/world-core/src/world.rs`) takes the open-world nudge (ten yards
along the player's facing) when the dungeon has no entrance trigger.

---

## U54 — a held-item enchant with a duration index lasts a thousand times too long

**Files:** `src/game/Spells/SpellEffects.cpp`
**Symbols:** `Spell::EffectEnchantHeldItem` (:4603-4621)
**Severity:** latent in the 1.12 data (every live `SPELL_EFFECT_ENCHANT_HELD_ITEM` row has
`DurationIndex = 0`), but any row given a duration enchants the weapon for a thousand times its
listed time.

### What happens

```cpp
int32 duration = m_duration;                        // Try duration index first...
if (!duration)
    duration = m_currentBasePoints[eff_idx];        // Base points after...
if (!duration)
    duration = 10;                                  // 10 seconds for enchants which don't have listed duration
...
item->SetEnchantment(slot, enchant_id, duration * IN_MILLISECONDS, 0);
```

`Spell::m_duration` is in milliseconds (it is what `CalculateSpellDuration` returns and what the aura
holders are built from), while the other two arms and the final multiply treat `duration` as
seconds. A 10-second `SpellDuration.dbc` row becomes 10,000 seconds.

### Evidence it is a bug

The variable's own fallback comment ("10 seconds") and the `* IN_MILLISECONDS` fix its unit as
seconds; only the first arm feeds it milliseconds.

### What this port does

`MapState::effect_enchant_held_item` (`crates/world-core/src/world.rs`) reads the duration index in
seconds (`spell_duration_ms / 1000`) before falling back to the base points and the ten seconds.

---

## U55 — a summon's spawn-data template never applies its faction

**Files:** `src/game/Entities/Object.cpp`
**Symbols:** `WorldObject::SummonCreature`, the `settings.spawnDataEntry` block (:2096-2100)
**Severity:** a scripted summon whose `creature_spawn_data_template` row sets `Faction` keeps its
template faction (no classic row used by `TEMP_SPAWN_CREATURE` sets one today), and has its mana set
from `CurMana` instead.

### What happens

```cpp
if (templateData->faction > 0)
    creature->SetPower(POWER_MANA, templateData->curMana);
```

The faction arm writes the mana pool. The faction override is never applied on this path.

### Evidence it is a bug

The test reads the faction column and the body ignores it; the mana write is duplicated two lines
further down under its own `curMana > 0` test. `Creature::CreateFromProto` applies the same row to a
static spawn with `setFaction(data->spawnTemplate->faction)`, so a static spawn and a summon of the
same row disagree.

### What this port does

`apply_summon_spawn_data` (`crates/world-core/src/world.rs`) sets the faction from the row.

---

## U56 — a spell-list attack row's unit condition is never read

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::MeetsSelectAttackingRequirement` (:12086-12201)
**Severity:** every `creature_spell_targeting` ATTACK row with a `UnitCondition` ignores it (one
classic row: targeting 123 "Attack - random player dispel type 1", condition 150, used by spell
lists 1605302 and 1605501), so the cast goes to any candidate instead of the ones the condition
names.

### What happens

`UnitAI::ChooseTarget` passes the row's spell and its `UnitCondition` to `SelectAttackingTarget`,
which hands both to `MeetsSelectAttackingRequirement`. There the condition is tested last:

```cpp
if (spellInfo)
{
    ...
    switch (spellInfo->rangeIndex) { case SPELL_RANGE_IDX_ANYWHERE: return true; ... }
    if (selectFlags & (SELECT_FLAG_USE_EFFECT_RADIUS | ...)) { ...; return dist < max_range; }
    else { ...; return dist < max_range && dist >= min_range; }
}

if (unitConditionId && !sObjectMgr.IsUnitConditionSatisfied(unitConditionId, target, this))
    return false;
```

Every arm of the spell block returns, so for any pick made for a spell the condition line is
unreachable. A spell-list pick always has a spell.

### Evidence it is a bug

The parameter exists only to be checked, `ChooseTarget` takes the trouble to pass it, and the one
row that sets it describes a selection ("random player dispel type 1") the flags alone cannot make.

### What this port does

`meets_select_attacking_requirement` (`crates/world-core/src/world/select_attacking.rs`) tests the
unit condition ahead of the spell block, so it gates spell picks too.

---

## U57 — an over-long flee route becomes a straight line through walls

**Files:** `src/game/MotionGenerators/RandomMovementGenerator.cpp`,
`src/game/MotionGenerators/PathFinder.cpp`
**Symbols:** `FleeingMovementGenerator::FleeingMovementGenerator` (`i_pathLength = 30`),
`AbstractRandomMovementGenerator::_setLocation`, `PathFinder::BuildPointPath` (:953-958)
**Severity:** every fear whose random flee point is more than about 30 yards of route away (a
point across a wall, a ledge or a corridor bend), on every map with a navmesh.

### What happens

The fleeing generator caps its path at 30 yards: `setPathLengthLimit(30)` turns that into a point
limit of `30 / SMOOTH_PATH_STEP_SIZE * 1.25` = 9 points. When the route the mesh finds fills that
limit, `BuildPointPath` does not shorten it or refuse it:

```cpp
if (pointCount == m_pointPathLimit)
{
    BuildShortcut();
    m_type = PATHFIND_SHORT;
    return;
}
```

`BuildShortcut` replaces the route with the straight two-point line from the unit to the target.
`_setLocation` only rejects `PATHFIND_NOPATH`, so it launches that line: the feared unit runs
through the wall or off the ledge the route was going around.

### Evidence it is a bug

The limit exists to keep flee legs short, and the fallback does the opposite of routing: the
unit takes exactly the leg the navmesh said cannot be walked. `PATHFIND_SHORT` is not checked
anywhere on this path.

### What this port does

`creature_flee_point` (`crates/world-core/src/world.rs`) picks the quiet-distance point the same
way, and the leg is routed in full over the navmesh. No straight-line replacement is made for a
long route.

---

## U58 — a caster that reflects its own reflected spell never raises its reflect procs

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::AddUnitTarget` (:1001-1014), `Spell::ProcReflectProcs` (:7594-7608)
**Severity:** the second `ProcDamageAndSpell` in `ProcReflectProcs` — the caster's own
`PROC_FLAG_TAKE_HARMFUL_SPELL` + `PROC_EX_REFLECT` procs when it turns a reflected spell back in
turn — can never run. No 1.12 aura procs on `PROC_EX_REFLECT` today, so nothing visible changes;
any that is added is silent on the full-circle bounce.

### What happens

`AddUnitTarget` rolls the reflected spell against its caster and then rewrites a second reflect
before it ever reaches the proc call:

```cpp
targetInfo.reflectResult = Unit::SpellHitResult(m_caster, m_caster, m_spellInfo, ..., true, ...);
if (targetInfo.reflectResult == SPELL_MISS_REFLECT || !m_caster)
    targetInfo.reflectResult = SPELL_MISS_IMMUNE;
...
if (targetInfo.timeDelay == 0)
    ProcReflectProcs(targetInfo);
```

`ProcReflectProcs` (also reached later from `handle_delayed`) raises the caster's procs only when
`targetInfo.reflectResult == SPELL_MISS_REFLECT`, which by then is always `SPELL_MISS_IMMUNE`.

### Evidence it is a bug

The arm is commented "Apply reflect procs on self" and exists for exactly the full-circle case. The
rewrite that kills it is there for the client's "Immune" display, not for the proc system.

### What this port does

`MapState::proc_reflect_procs` (`crates/world-core/src/world.rs`) is handed the full-circle fact
separately from the wire result: the `SMSG_SPELL_GO` entry still shows Immune, and the caster's
reflect procs fire.

---

## U59 — the full party snapshot writes every pet aura into the positive pet block

**Files:** `src/game/Groups/GroupHandler.cpp`
**Symbols:** `WorldSession::HandleRequestPartyMemberStatsOpcode` (:859-871)
**Severity:** a party member holding a charm (Mind Control, a possess, Eyes of the Beast) that
carries any negative aura is answered with a `SMSG_PARTY_MEMBER_STATS_FULL` whose pet block the
client misreads.

### What happens

The member's own auras are written as two blocks: a `uint32` mask over slots `0..32` with one id
per set bit, then a `uint16` mask over slots `32..48`. The charm's pet block is meant to follow the
same layout, and its negative half does, but the positive half loops over every slot:

```cpp
uint32 petauramask = 0;
...
for (uint8 i = 0; i < MAX_AURAS; ++i)            // MAX_AURAS = 48, not MAX_POSITIVE_AURAS
{
    if (uint32 petaura = charm->GetUInt32Value(UNIT_FIELD_AURA + i))
    {
        petauramask |= (uint32(1) << i);         // i >= 32 shifts a uint32 past its width
        data << uint16(petaura);
    }
}
```

So every occupied negative slot writes its id into the positive block (under a mask bit that is
undefined behaviour to compute, in practice `1 << (i % 32)` on x86), and the negative block that
follows writes the same ids again.

### Evidence it is a bug

The incremental builder in the same file, `BuildPartyMemberStatsChangedPacket`, bounds the
positive pet block at `MAX_POSITIVE_AURAS` ("In all checked pre-2.x data of packets included only
positive auras"), as does the member's own block four lines above. The mask is a `uint32`; no
reading of it can name slot 40.

### What this port does

`party_member_stats_full` (`crates/wire/src/server/party_stats.rs`) writes the charm's positive
block over slots `0..32` only, the same writer the member's own block uses.

---

## U60 — `CanInteractNow` reads the caller's type where it means the dead target's

**Files:** `src/game/Entities/Relations.cpp`
**Symbols:** `Unit::CanInteractNow` (:645-650)
**Severity:** no creature flagged `INTERACT_WHILE_DEAD` (`creature_template.CreatureTypeFlags`
`0x800`, or `StaticFlags2` `0x80`) can ever be talked to by a player once dead. The classic world
database flags none today, so the defect is latent until content uses the flag.

### What happens

```cpp
// We can't interact with dead units, unless it's a creature with special flag
if (!unit->IsAlive())
{
    if (GetTypeId() != TYPEID_UNIT || !(static_cast<const Creature*>(unit)->GetCreatureInfo()->HasFlag(CreatureTypeFlags::INTERACT_WHILE_DEAD)))
        return false;
}
```

`GetTypeId()` is the CALLER's — in every NPC handler a player, so the first operand is always true
and the flag is never consulted. When the caller is a creature the cast of `unit` to `Creature`
runs whatever `unit` actually is.

### Evidence it is a bug

The comment and the cast both describe the target: "unless it's a creature with special flag",
`static_cast<const Creature*>(unit)`. The intended test is `unit->GetTypeId() != TYPEID_UNIT`.

### What this port does

`MapState::can_interact_now` (`crates/world-core/src/world/npc_interact.rs`) refuses a dead target
unless it is a creature carrying `INTERACT_WHILE_DEAD` in either column.

---

## U61 — Reindeer Transformation reads the run speed after it has removed the mount

**Files:** `src/game/Spells/SpellEffects.cpp`
**Symbols:** `Spell::EffectDummy`, `case 25860` (:1176-1186)
**Severity:** a player on an epic (100%) mount who uses the Winter Veil reindeer transformation
always becomes the 60% reindeer (25858), never the 100% one (25859).

### What happens

```cpp
if (m_caster->HasAuraType(SPELL_AURA_MOUNTED))
{
    m_caster->RemoveSpellsCausingAura(SPELL_AURA_MOUNTED);

    // 25859 = 100% ground reindeer | 25858 = 60% ground reindeer
    m_caster->CastSpell(m_caster, ((m_caster->GetSpeedRate(MOVE_RUN) >= 2.0f) ? 25859 : 25858), ...);
}
```

Every mount spell carries its `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED` in the same holder as its
`SPELL_AURA_MOUNTED`, so `RemoveSpellsCausingAura` takes the speed with it and `UpdateSpeed` drops
the rate back to the unmounted 1.0 before `GetSpeedRate` is read.

### Evidence it is a bug

The comment and the `>= 2.0f` test exist only to tell an epic mount from a normal one; read after
the removal, the test can never be true, and 25859 is unreachable.

### What this port does

`reindeer_transformation` (`crates/world-core/src/world/generic_effects.rs`) reads the run speed
before it removes the mount.

---

## U62 — ending a temporary faction throws away the spawn's faction override

**Files:** `src/game/Entities/Creature.cpp`
**Symbols:** `Creature::ClearTemporaryFaction` (:2672-2698)
**Severity:** a spawn whose `creature_spawn_data_template.Faction` overrides its template's ends
every temporary faction (an escort, a scripted fight, `SET_FACTION 0`) in the template's faction
instead of its own (5 spawns in the classic content); the unit-flag restore reads the template the
same way.

### What happens

```cpp
// Reset to original faction
setFaction(GetCreatureInfo()->Faction);
...
if (m_temporaryFactionFlags & TEMPFACTION_TOGGLE_IMMUNE_TO_PLAYER && GetCreatureInfo()->UnitFlags & UNIT_FLAG_IMMUNE_TO_PLAYER)
    SetImmuneToPlayer(true);
```

`CreateFromProto` and every respawn's `UpdateEntry` (:540-543, :560-562) apply the spawn template's
faction and unit flags; `ClearTemporaryFaction` reads the bare `creature_template` row.

### Evidence it is a bug

The comment's "original faction" is the faction the creature spawned with, which for these spawns
is the override. The same creature returns to its override on its next respawn, so it holds two
different "original" factions depending on how the swap ended. Same family as U51 (the respawn's
npc-flags re-write predating the spawn template overrides).

### What this port does

`clear_temporary_faction` (`crates/world-core/src/world.rs`) restores the creature's
`entry_defaults`, captured after the spawn template was applied, for both the faction and the
unit-flag bits.

---

## U63 — Sir Zeliek enrages with his first taunt

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_four_horsemen.cpp`
**Symbols:** `boss_sir_zeliekAI::ExecuteAction` (:365-374)
**Severity:** Sir Zeliek swaps to his enrage spell list (1606302, Mark of Zeliek every second) 5-120
s into every Four Horsemen pull instead of at twenty minutes, and his twenty-minute action only
speaks.

### What happens

```cpp
AddCombatAction(ZELIEK_SPECIAL, 5s, 120s);
AddCombatAction(ZELIEK_ENRAGE, 20min);
...
case ZELIEK_ENRAGE:
{
    DoBroadcastText(SAY_ZELI_SPECIAL, m_creature);
    ResetCombatAction(action, RandomTimer(5s, 120s));
    break;
}
case ZELIEK_SPECIAL:
    m_creature->SetSpellList(m_creature->GetCreatureInfo()->SpellList + 1);
    DisableCombatAction(action);
    break;
```

The two case bodies are swapped: the 5-120 s `ZELIEK_SPECIAL` timer performs the enrage list swap,
and the 20-minute `ZELIEK_ENRAGE` timer performs the repeating taunt.

### Evidence it is a bug

The other three Horsemen (`BLAUMEUX_*` :164-173, `MOGRAINE_*`, `KORTHAZZ_*`) pair the same timers
the other way round: `*_SPECIAL` broadcasts the taunt and re-arms at 5-120 s, `*_ENRAGE` swaps to
`SpellList + 1` and disables itself. Zeliek's own taunt only begins after twenty minutes, while the
others taunt from the first two minutes.

### What this port does

`HorsemanAi` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) runs one body for all four:
the 5-120 s taunt and the twenty-minute swap to the enrage list.

---

## U64 — Gothik's side check stops at the first raider across the gate

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_gothik.cpp`
**Symbols:** `CheckGothikSide::OnEffectExecute` (:437-477)
**Severity:** while Gothik's central gate is shut, whether a freshly spawned wave add charges the
raiders on its own side depends on the order of the map's player list; a single dead raider, or a
single raider on the far side listed first, keeps it idle.

### What happens

```cpp
for (const auto& playerInList : playersList)
{
    if (Player* player = playerInList.getSource())
    {
        if (!player->IsAlive())
            return;

        if (spell->m_spellInfo->Id == SPELL_CHECK_UNRELENTING_SIDE && instance->IsInRightSideGothikArea(player))
            caster->AI()->AttackClosestEnemy();
        else if (spell->m_spellInfo->Id == SPELL_CHECK_SPECTRAL_SIDE && !instance->IsInRightSideGothikArea(player))
            caster->AI()->AttackClosestEnemy();
        else
            return;
    }
}
```

Each non-matching player `return`s out of the whole check instead of moving on to the next one,
and a matching player calls `AttackClosestEnemy` once per further player.

### Evidence it is a bug

The comment above the loop says "look for a target in the side the summoned NPC is". The raid is
split across both sides by design, so the first listed player is on the wrong side about half the
time and the add never engages anyone, though raiders stand on its side.

### What this port does

`CheckGothikSide` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) engages the add once when
any living raider stands on its side.

---

## U65 — Kel'Thuzad yells his Chains line twice

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_kelthuzad.cpp`
**Symbols:** `boss_kelthuzadAI::OnSpellCast` (:407-415), `ChainsKelThuzad::OnEffectExecute` (:553-590)
**Severity:** every Chains of Kel'Thuzad that mind-controls the raid makes him yell two random
Chains lines back to back.

### What happens

`OnSpellCast` runs `case SPELL_CHAINS_OF_KELTHUZAD: DoScriptText(urand(0, 1) ? SAY_CHAIN1 :
SAY_CHAIN2, m_creature)` for the cast, and the spell's own script then runs
`DoBroadcastText(urand(0, 1) ? SAY_CHAIN1 : SAY_CHAIN2, caster)` (:578) before mind-controlling its
targets.

### Evidence it is a bug

Both sites pick from the same two lines for the same event, so the boss announces one Chains twice
(and, when the script bails because too few raiders remain, still announces it once with no mind
control following).

### What this port does

`KelthuzadAi::on_spell_cast` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) yells the line;
`ChainsKelThuzad` does not.

---

## U66 — Belnistrasz's brazier stands for 41 days, not an hour

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/razorfen_downs/razorfen_downs.cpp`
**Symbols:** `npc_belnistraszAI::UpdateEscortAI` (ritual case 10, :235)
**Severity:** the quest 3525 ender (Belnistrasz's Brazier, gameobject 152097) stays up for
3,600,000 seconds once raised instead of one hour.

### What happens

```cpp
if (!pGo->IsSpawned())
{
    pGo->SetRespawnTime(HOUR * IN_MILLISECONDS);
    pGo->Refresh();
}
```

`GameObject::SetRespawnTime(time_t respawn)` takes **seconds** (`m_respawnTime = time(nullptr) +
respawn`, `GameObject.h:757`). `HOUR * IN_MILLISECONDS` is 3,600,000, so the brazier, a dormant
script spawn (`spawntimesecs` -100), stays in the world for about 41.7 days.

### Evidence it is a bug

`HOUR` is already a seconds constant. Multiplying by `IN_MILLISECONDS` only makes sense for the
millisecond timers of the AI, not for this seconds argument. Every other `SetRespawnTime` caller in
ScriptDevAI passes seconds (`5 * MINUTE` for the Blueleaf Tubber in `razorfen_kraul.cpp`, the same
dungeon family).

### What this port does

`BelnistraszAi::ritual_step` (`crates/content/src/kalimdor/razorfen_downs.rs`) raises the brazier
for 3600 seconds.

---

## U67 — Whitemane's Dominate Mind re-arms only when it fails

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/scarlet_monastery/boss_mograine_and_whitemane.cpp`
**Symbols:** `boss_high_inquisitor_whitemaneAI::ExecuteAction` (`WHITEMANE_ACTION_DOMINATE_MIND`, :497-504)
**Severity:** once High Inquisitor Whitemane's Dominate Mind lands, the action is never re-armed and
she re-rolls it every AI tick for the rest of the fight; a failed cast is the only thing that puts
it on its 20-30 s cooldown.

### What happens

```cpp
case WHITEMANE_ACTION_DOMINATE_MIND:
{
    if (!urand(0, 50))
        if (Unit* target = m_creature->SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 0, SPELL_DOMINATEMIND, SELECT_FLAG_PLAYER))
            if (DoCastSpellIfCan(target, SPELL_DOMINATEMIND))
                ResetCombatAction(action, urand(20000, 30000));
    return;
}
```

`DoCastSpellIfCan` returns a `CanCastResult`, and `CAST_OK` is `0` (`UnitAI.h:49`). The `if` is
true for every failure and false for the success, so the cooldown is applied only when the cast
did not go off.

### Evidence it is a bug

Every other action in the same `ExecuteAction` compares against `CAST_OK`
(`if (DoCastSpellIfCan(...) == CAST_OK) ResetCombatAction(...)` for Heal, Holy Smite and Power Word:
Shield). The 20-30 s window is meant to space successful Dominates.

### What this port does

`WhitemaneAi::update` (`crates/content/src/eastern_kingdoms/scarlet_monastery.rs`) keeps the action
ready (a 1-in-51 roll every tick) until a Dominate Mind cast goes off, then re-arms it for 20-30 s.

---

## U68 — the group kill pays a pet its rate twice

**Files:** `src/game/Groups/Group.cpp`
**Symbols:** `RewardGroupAtKill_helper` (:1511-1516)
**Severity:** a hunter pet levelling in a group earns a fraction of the experience it should — at
a two-member group's typical rate of ~0.5 a quarter of its share instead of half, less in bigger
groups.

### What happens

```cpp
uint32 pet_xp = MaNGOS::XP::Gain(pet, creatureVictim);
itr_xp = (member_with_max_level == not_gray_member_with_max_level) ? pet_xp * rate : (pet_xp * rate * 0.5f) + 1.0f;
pet->GivePetXP((uint32)(std::round(itr_xp * rate)));
```

`itr_xp` already carries `rate` (the group rate times the owner's level share); the award then
multiplies by `rate` again.

### Evidence it is a bug

The owner's own award two lines above is `GiveXP(round(itr_xp))` with `rate` applied once, and the
pet line is a copy of that computation. A grouped pet is paid `rate²` of its `Gain` where the
same pet soloing (`RewardSinglePlayerAtKill`) is paid its whole `Gain`.

### What this port does

`award_group_kill_xp` (`crates/world-core/src/world.rs`) pays the pet `round(itr_xp)`, the share
with the rate applied once.

---

## U69 — the AHbot outbid never refunds the displaced bidder

**Files:** `src/modules/PlayerBots/ahbot/AhBot.cpp`
**Symbols:** `AhBot::Answer` (:361-383)
**Severity:** with `AhBot.Enabled`, a player whose bid the AHbot tops loses their whole escrowed
bid: no refund, no "you were outbid" letter or popup.

### What happens

```cpp
entry->bidder = bidder;
entry->bid = curPrice + urand(1, 1 + bidPrice / 10);
...
CharacterDatabase.PExecute("UPDATE auction SET buyguid = '%u',lastbid = '%u' WHERE id = '%u'",
    entry->bidder, entry->bid, entry->Id);
```

The AHbot writes its bid straight over the entry. The previous bidder's gold was taken when they
bid (`HandleAuctionPlaceBid` → `ModifyMoney(-price)`), and nothing returns it.

### Evidence it is a bug

Every other path that replaces a standing bid goes through `AuctionEntry::UpdateBid`, whose
`newbidder != bidder` branch calls `WorldSession::SendAuctionOutbiddedMail(this)` to mail the old
bid back. The AHbot's bid is a bid like any other; the old bidder's money simply vanishes.

### What this port does

`dispatch_ahbot_bid` (`crates/playerbot-host/src/random_mgr_world.rs`) reads the bidder the
auction-house actor displaced (`BidOutcome::displaced`) and mails them their bid back with the
`AUCTION_OUTBIDDED` letter and popup (`auction::refund_outbid_mail`), for a plain bid and a buyout
alike.

---

## U70 — the LFG roster update overwrites a queued group's area and team

**Files:** `src/game/LFG/LFGMgr.cpp`, `src/game/LFG/LFGQueue.cpp`
**Symbols:** `LFGMgr::UpdateGroup` (:277-286), `LFGQueue::UpdateGroup` (:237-250)
**Severity:** a queued party that gains or loses a member is matched against garbage: its area and
team (and its "still waiting" timer) become whatever was on the stack, so it stops matching the
players queued for its dungeon. A party that just filled may not leave the queue at all.

### What happens

```cpp
LFGGroupQueueInfo groupInfo;
if (!group->IsFull())
    group->CalculateLFGRoles(groupInfo);
...
existingGroupInfo = groupInfo;
if (groupInfo.playerCount == 5)
    RemoveGroupFromQueue(groupId, GROUP_SYSTEM_LEAVE);
```

`CalculateLFGRoles` fills only `availableRoles`, `dpsCount` and `playerCount`; `team`, `areaId`
and `groupTimer` stay uninitialized, and the whole struct is copied over the queued entry. For a
full group not even `playerCount` is filled, so the `== 5` check reads an uninitialized value.

### Evidence it is a bug

`LFGMgr::AddToQueue` fills `team`, `areaId` and `groupTimer` explicitly before queuing a group;
nothing about a roster change moves a party to another dungeon or faction.

### What this port does

`LfgQueue::update_group` (`crates/world-core/src/lfg.rs`) replaces only the roles, damage count and
size, keeps the group's team, area and timer, and takes a group that reached five out of the queue.

---

## U71 — A sessile creature walks after respawn

**Files:** `src/game/Entities/Creature.cpp`, `src/game/AI/BaseAI/CreatureAI.cpp`
**Symbols:** `Creature::SetDeathState` (`JUST_ALIVED`, :1912-1914), `Creature::ResetEntry`
(:642-651), `CreatureAI::CreatureAI` (:36-37)
**Severity:** every `SESSILE` creature (`creature_template_movement.Rooted = 1`) stands rooted
only for its first life; once killed and respawned it wanders, chases and evades like any mob.

### What happens

The `SESSILE` root is applied once, by the `CreatureAI` constructor
(`SetAIImmobilizedState(true)` adds `UNIT_STAT_AI_ROOT` and roots the unit). A respawn runs
`SetDeathState(JUST_ALIVED)`, whose first act is `clearUnitState(UNIT_STAT_ALL_STATE)`, clearing
the root. `ResetEntry(true)` only re-runs `AIM_Initialize` (building a fresh AI) when the spawn
rolls a random entry; for the ordinary respawn nothing re-applies the root.

### Evidence it is a bug

The flag is a template property and `ResetStaticFlags` re-reads it on every respawn, so the
creature carries `SESSILE` while not being rooted. A random-entry respawn of the same spawn point
is rooted again, so the outcome depends on whether the spawn has alternative entries.

### What this port does

`init_creature_ai` (`crates/world-core/src/world.rs`), which runs on every spawn and respawn,
re-roots a creature whose static flags carry `SESSILE` after clearing the previous life's AI root.

---

## U72 — A reflected projectile comes back instantly

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::handle_delayed` (:3398-3406)
**Severity:** a reflected Frostbolt or Shadow Bolt hits its caster the moment it reaches the
reflector, with no return flight at all.

### What happens

```cpp
if (ihit.procReflect)
{
    ihit.timeDelay = ihit.initialDelay / 2; // return it at twice the speed
    ihit.procReflect = false;
    ProcReflectProcs(ihit);
    if (next_time == 0 || ihit.timeDelay < next_time)
        next_time = ihit.timeDelay;
}
```

`timeDelay` is an offset from the moment the spell started travelling (`SpellEvent::Execute`
passes `t_offset = e_time - GetDelayStart()` and re-queues at `GetDelayStart() + n_offset`). The
branch runs once `t_offset >= initialDelay`, so the new `timeDelay` of `initialDelay / 2` is
already in the past: the event is re-queued at a time that has gone by and the target is processed
on the very next update.

### Evidence it is a bug

The comment states the intent, a return flight at twice the speed, which is half the outward
flight again. Setting the offset to `initialDelay / 2` only makes sense as a duration, not as the
offset from launch the field actually holds.

### What this port does

`queue_reflected_landings` (`crates/world-core/src/world.rs`) lands the reflected spell on its
caster at `initialDelay + initialDelay / 2` after launch, half a flight after the reflector's
reflect procs fire.

---

## U73 — Noth never returns to his balcony

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_noth.cpp`
**Symbols:** `boss_nothAI::ExecuteAction` (`NOTH_PHASE_GROUND`, :256-277)
**Severity:** Noth the Plaguebringer teleports to his balcony once and then stays on the floor for
the rest of the fight; his second and third balconies (and the Guardian and Construct waves only
they summon) never happen.

### What happens

Teleporting up (`NOTH_PHASE_BALCONY`) disables the balcony action. Coming back down schedules the
next trip like this:

```cpp
switch (m_phaseSub)
{
    case PHASE_SKELETON_1: ResetTimer(NOTH_PHASE_GROUND, 110u * IN_MILLISECONDS); break;
    case PHASE_SKELETON_2: ResetTimer(NOTH_PHASE_GROUND, 180u * IN_MILLISECONDS); break;
    case PHASE_SKELETON_3: DisableTimer(NOTH_PHASE_GROUND); break;
}
m_phase = PHASE_GROUND;
DisableCombatAction(action);
```

`action` is `NOTH_PHASE_GROUND`, so the timer set two lines up is disabled again
(`CombatActions::DisableCombatAction` → `TimerManager::DisableTimer`, `TimerAI.cpp:82-91`), and
`NOTH_PHASE_BALCONY` is never re-enabled by anything.

### Evidence it is a bug

The switch only makes sense for the balcony action: 110 s and 180 s are the gaps between the
three balcony phases, `PHASE_SKELETON_3` disables the timer because there is no fourth, and
`NOTH_SUMMON` carries dedicated `PHASE_SKELETON_2` / `PHASE_SKELETON_3` waves (Guardians, then
Constructs) that are unreachable as written.

### What this port does

`NothAi::return_ground` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) re-arms the balcony
110 s after the first return and 180 s after the second, and leaves it off after the third.

---

## U74 — A group join sends members a mask built from their own fields

**Files:** `src/game/Groups/Group.cpp`
**Symbols:** `Group::AddMember` (:313-351)
**Severity:** when a player joins a group, every member that already sees the joiner is sent the
joiner's `UF_FLAG_GROUP_ONLY` fields (the twenty `PLAYER_QUEST_LOG_n_1` quest ids) under a mask
built from the *member's* own non-zero quest slots. The member's client learns the joiner's quest in
each slot the member happens to fill, and nothing about the slots only the joiner fills, until the
joiner's next quest-log change or a re-create.

### What happens

The second arm of the loop marks the mask from the wrong player:

```cpp
if (member->HasAtClient(player))
{
    UpdateMask updateMask;
    updateMask.SetCount(member->GetValuesCount());
    member->MarkUpdateFieldsWithFlagForUpdate(updateMask, UF_FLAG_GROUP_ONLY);
    ...
    player->BuildValuesUpdateBlockForPlayer(newData, updateMask, member);
```

`MarkUpdateFieldsWithFlagForUpdate` sets a bit for each of `member`'s own non-zero
`GROUP_ONLY` fields, and the block is then built from `player`'s values.

### Evidence it is a bug

The first arm, which sends the member's fields to the joiner, marks `member` and builds from
`member`: the mask and the values come from the same object. The second arm is its mirror and
must mark `player`, the object whose block it builds.

### What this port does

`MapState::push_group_only_fields` (`crates/world-core/src/world.rs`) runs for each player whose
roster gains members, and sends it each new member's own non-zero quest ids. Each side of the join
receives the other's fields, built from the right player.

---

## U75 — Alterac Valley's herald calls a draw for the Horde

**Files:** `src/game/BattleGround/BattleGroundAV.cpp`
**Symbols:** `BattleGroundAV::EndBattleGround` (:421-432)
**Severity:** a drawn Alterac Valley (a premature finish with level reinforcements and team sizes,
or a GM `.bg stop`) ends with the neutral herald yelling "The Stormpike General is dead!" and "The
Horde wins!" to everyone, although nobody won and Vanndar is alive.

### What happens

```cpp
if (winner == ALLIANCE) { SendBcdToAll(YELL_FROSTWOLF_DEAD, ..); SendBcdToAll(YELL_ALLIANCE_WINS, ..); }
else                    { SendBcdToAll(YELL_STORMPIKE_DEAD, ..); SendBcdToAll(YELL_HORDE_WINS, ..); }
```

`winner` is `TEAM_NONE` for a draw (`GetPrematureWinner` falls through to `BattleGround`'s, which
returns `TEAM_NONE` on a tie; `.bg stop` passes `TEAM_NONE`), and the `else` arm catches it.

### Evidence it is a bug

`BattleGround::EndBattleGround` itself treats `TEAM_NONE` as a draw: no winner sound, no winner
marks, no "wins" announcement. Only this AV tail announces a victor for it.

### What this port does

`bg_end_battleground` (`crates/world-core/src/world/battlegrounds.rs`) yells the herald lines only
when there is a winner; a draw is silent.

---

## U76 — Waiting to Resurrect outlives the resurrection

**Files:** `src/game/Spells/SpellEffects.cpp`, `src/game/Entities/Player.cpp`
**Symbols:** `Spell::EffectSpiritHeal` (:5461-5493), `Player::ResurrectPlayer` (:4300-4340)
**Severity:** a battleground player raised by a spirit guide (or by any other resurrection) keeps
the Waiting to Resurrect buff while alive, and on their next death is raised in place by the next
Spirit Heal of a guide beside their body without ever queueing.

### What happens

Waiting to Resurrect (2584) is an infinite `SPELL_AURA_DUMMY` carrying
`SPELL_ATTR_EX3_DEATH_PERSISTENT`. `EffectSpiritHeal` resurrects the ghost without removing it,
except under `#ifdef ENABLE_PLAYERBOTS`:

```cpp
#ifdef ENABLE_PLAYERBOTS
        player->RemoveAurasDueToSpell(2584);
#endif
        player->ResurrectPlayer(1.0f);
```

`ResurrectPlayer` removes the ghost auras (8326, 20584) but not 2584, so the aura survives both the
resurrection and the following death.

### Evidence it is a bug

The aura's own purpose ("players who cancel this aura don't want a resurrection",
battlegrounds.cpp:48) is to mark a ghost queued at a guide; a living player is in no queue. The
playerbots build already removes it at exactly this point.

### What this port does

`MapState::end_ghost` (`crates/world-core/src/world.rs`), the single funnel every return to life
runs through, removes Waiting to Resurrect along with the ghost auras.

---

## U77 — A returned item to an online sender is always delayed

**Files:** `src/game/Mails/Mail.cpp`
**Symbols:** `MailDraft::SendReturnToSender` (:226-265)
**Severity:** returning an item mail between two characters of the same account waits the full
`MailDeliveryDelay` (an hour by default) whenever the original sender is online — which, for an
alt returning to the character that is being played, is always.

### What happens

```cpp
Player* receiver = sObjectMgr.GetPlayer(receiver_guid);

uint32 rc_account = 0;
if (!receiver)
    rc_account = sObjectMgr.GetPlayerAccountIdByGUID(receiver_guid);
...
needItemDelay = sender_acc != rc_account;
```

`rc_account` is looked up only for an offline receiver. For an online one it stays `0`, so
`sender_acc != rc_account` is true for every real account and the delay applies.

### Evidence it is a bug

The comment above the comparison states the intent — "if item send to character at another
account, then apply item delivery delay" — and `WorldSession::HandleSendMail` resolves the
receiver's account in both cases (`receive ? receive->GetSession()->GetAccountId() :
GetPlayerAccountIdByGUID(rc)`).

### What this port does

`returned_mail_delay` (`crates/world-core/src/world/mail_ops.rs`) compares the returner's account
with the sender character's stored account whether or not the sender is online.

---

## U78 — A GM speed change is lost at the next speed recompute

**Files:** `src/game/Chat/Level1.cpp`, `src/game/Entities/Unit.cpp`
**Symbols:** `ChatHandler::HandleModifySpeedCommand` / `HandleModifyASpeedCommand` /
`HandleModifySwimCommand` / `HandleModifyBWalkCommand`, `Unit::UpdateSpeed`
**Severity:** A Game Master's `.modify speed` (and `aspeed`, `swim`, `bwalk`) silently reverts the
first time anything else touches the target's speed — mounting, dismounting, a sprint or a slow
landing or falling off, a shapeshift — so the command holds only until the target's next buff.

### What happens

Every one of these handlers applies its rate as the one-shot `ratio` argument of the recompute:

```cpp
chr->UpdateSpeed(MOVE_RUN, true, modSpeed);
```

`UpdateSpeed` folds the auras into `speed` and ends with `SetSpeedRate(mtype, speed * ratio,
forced)`. Nothing stores `ratio`. Every aura handler that moves a speed calls
`UpdateSpeed(MOVE_RUN, true)` (`SpellAuras.cpp:2891`, `:2900`, `:2920-2921`, `:2933`), whose
`ratio` defaults to `1.0f`, so the next aura change recomputes the rate without the GM's factor.

### Evidence it is a bug

The command answers `LANG_YOURS_SPEED_CHANGED` / `LANG_YOU_CHANGE_SPEED` and does not say "until
your next buff". A Game Master using `.modify speed 5` to cross a zone loses it the moment they
mount, which is the first thing anyone crossing a zone does. Whether the factor survives depends
on unrelated aura traffic, not on anything the GM chose.

### What this port does

The factors are session state on the player (`Player::gm_speed`, `Player::gm_speeds`), multiplied
into every recompute by `MapState::move_speed_rate`, so the GM's choice holds until another
`.modify` sets it (`1` restores normal speed) or the session ends.

---

## U79 — Cheat Death subtracts the hit twice

**Files:** `src/game/Spells/UnitAuraProcHandler.cpp`, `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::HandleProcTriggerSpellAuraProc` (`auraSpellInfo->Id == 28845`, :1377-1383),
`Unit::AttackerStateUpdate` (:2660-2661), `Spell::DoAllEffectOnTarget` (:1295-1319)
**Severity:** the Dreadnaught (warrior T3) 8-piece bonus fires on the wrong hits. A hit that does
take the warrior below 20% health never procs it; instead it procs on hits that leave him above
20%, whenever the hit is big enough that a second one like it would take him under.

### What happens

```cpp
// When your health drops below 20% ....
int32 health20 = int32(GetMaxHealth()) / 5;
if (int32(GetHealth()) - int32(damage) >= health20 || int32(GetHealth()) < health20)
    return SPELL_AURA_PROC_FAILED;
```

The test reads `GetHealth()` as the health before the hit. But the victim's proc walk runs after
the damage has landed: `DealMeleeDamage` (which calls `DealDamage`) precedes
`ProcDamageAndSpell` in `AttackerStateUpdate`, and `DealSpellDamage` precedes it in
`DoAllEffectOnTarget`. So `GetHealth()` is already the post-hit health, and the hit is subtracted a
second time. With 1000 max health and a 200-point hit that takes the warrior from 350 to 150, the
second clause (`150 < 200`) fails the proc. A 200-point hit from 550 to 350 procs it.

### Evidence it is a bug

The comment states the intent ("When your health drops below 20%"), and so does the spell's
description. Both clauses of the test only make sense on pre-hit health: "the hit leaves him at or
above 20%" and "he was already below 20%". vmangos carries the same code with the same ordering.

### What this port does

The 28845 arm of `MapState::trigger_procs` (`crates/world-core/src/world.rs`) rebuilds the pre-hit
health as the post-hit health plus the hit, and procs only when the pre-hit health is at least 20%
of the maximum and the post-hit health is below it.

---

## U80 — The Exploding Heart leash is √5 yards, not 5

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/blackrock_depths/blackrock_depths.cpp`,
`src/game/Entities/Object.h`
**Symbols:** `FiveFatFingerExplodingHeartTechnique::OnPeriodicTrigger` (:1920-1927),
`FiveFatFingerExplodingHeartTechnique::OnPeriodicTickEnd` (:1929-1936), `Position::GetDistance`
(`Object.h`:298)
**Severity:** Lefty's Five Fat Finger Exploding Heart Technique (27673) detonates Exploding Heart
(27676, 6650 damage) when its victim has moved about 2.24 yards from where the aura landed, not the
five yards the script intends.

### What happens

```cpp
// 5 steps 5 yards?
if (static_cast<FatFingerStorage*>(aura->GetScriptStorage())->pos.GetDistance(aura->GetTarget()->GetPosition()) >= 5.f)
```

`Position::GetDistance` is declared as
`float GetDistance(Position const& other) const; // WARNING: Returns squared distance for performance reasons`.
So the test is `dx*dx + dy*dy + dz*dz >= 5`, which is true once the victim is √5 ≈ 2.24 yards away.

### Evidence it is a bug

The comment on both checks, `// 5 steps 5 yards?`, states a five-yard leash, and the threshold is
written as a distance (`5.f`), not as its square (`25.f`). The header carries an explicit warning
that this overload is squared, which the script did not account for.

### Reproduce

Run the Ring of Law with the Banner of Provocation (quest 9015) until Lefty (16049) is one of the
gladiators. Let his 27672 stack 27673 to five on a player, then sidestep three yards: the heart
bursts.

### What this port does

`FiveFatFingerExplodingHeartTechnique` in `crates/content/src/eastern_kingdoms/blackrock_depths.rs`
compares the squared distance against `5.0 * 5.0`, so the heart bursts at five yards.

---

## U81 — The Disciple of Naralex never calls the party to the ritual

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/wailing_caverns/wailing_cavernsScripts.cpp`,
`src/game/AI/ScriptDevAI/scripts/kalimdor/wailing_caverns/wailing_caverns.cpp`,
`src/game/Entities/Creature.cpp`
**Symbols:** `npc_disciple_of_naralexAI::JustRespawned` (:147-154),
`instance_wailing_caverns::SetData` (:90-101), `Creature::AIM_Initialize`
**Severity:** the Disciple's one-time call to the party (`SAY_INTRO`, broadcast text 2101) when the
four Fang lords are dead is never spoken. The escort itself still arms.

### What happens

```cpp
void JustRespawned() override
{
    npc_escortAI::JustRespawned();

    // Reset event if can
    if (m_instance && m_instance->GetData(TYPE_DISCIPLE) != DONE)
        m_instance->SetData(TYPE_DISCIPLE, FAIL);
}
```

`Creature::AIM_Initialize` calls `JustRespawned` for every new creature, including the Disciple's
first spawn at map load. So `TYPE_DISCIPLE` is `FAIL` before any lord has died. The instance plays
the intro only from `NOT_STARTED`:

```cpp
if (m_auiEncounter[0] == DONE && ... && (m_auiEncounter[4] == NOT_STARTED || m_auiEncounter[4] == FAIL))
{
    // Yell intro text; only the first time
    if (m_auiEncounter[4] == NOT_STARTED)
        ...DoBroadcastText(SAY_INTRO, pDisciple);
    m_auiEncounter[4] = SPECIAL;
}
```

The slot is never `NOT_STARTED` when the fourth lord dies, so the line can never play.

### Evidence it is a bug

The instance code says what it means ("Yell intro text; only the first time") and keeps a
`NOT_STARTED` branch for it. `JustRespawned`'s own comment ("Reset event if can") is about resetting
an event that ran, not one that never started.

### Reproduce

Enter a fresh Wailing Caverns and kill Lady Anacondra, Lord Cobrahn, Lord Pythas and Lord
Serpentis. The Disciple of Naralex says nothing, though his escort gossip becomes available.

### What this port does

`DiscipleOfNaralexAi::reset` in `crates/content/src/kalimdor/wailing_caverns.rs` fails the slot
only when the event had been armed or was running (not `NOT_STARTED`, not `DONE`), so a respawn
after a failed attempt still re-arms it silently, and the first kill of the four lords plays the
call.

---

## U82 — A run home cut short leaves the creature an active object

**Files:** `src/game/MotionGenerators/HomeMovementGenerator.cpp`,
`src/game/MotionGenerators/HomeMovementGenerator.h`
**Symbols:** `HomeMovementGenerator<Creature>::Initialize` (:26-31),
`HomeMovementGenerator<Creature>::Finalize` (:88-111), `HomeMovementGenerator::wasActive`
**Severity:** a creature that evades, re-aggroes before it gets home, and then evades again stays an
active object for as long as it lives. An active object keeps the grids within its sight loaded,
so every such creature pins its corner of the map in memory and keeps it updating with no player
near.

### What happens

```cpp
void HomeMovementGenerator<Creature>::Initialize(Creature& owner)
{
    wasActive = owner.isActiveObject();
    if (!wasActive)
        owner.SetActiveObjectState(true);
    ...
}

void HomeMovementGenerator<Creature>::Finalize(Creature& owner)
{
    ...
    if (arrived)
    {
        ...
        if (!wasActive && owner.IsInWorld())
            owner.SetActiveObjectState(false);
        ...
    }
}
```

The first evade makes the creature active and records `wasActive = false`. If it re-aggroes on the
way, its home generator is finalized with `arrived == false`, so the activation is not undone. The
second evade builds a new generator whose `Initialize` now reads `wasActive = true` (the leftover
activation), so its arrival keeps the creature active too. From then on nothing clears it.

### Evidence it is a bug

`wasActive` exists to restore the creature's own state after the run home. The leftover activation
is the generator's own doing, not the creature's state, and the code clears it only on one of the
two ways the generator can end.

### Reproduce

Pull a non-active creature (any ordinary trash mob), run past its leash so it evades, and re-engage
it while it is still running home. Let it evade again and reach home: it is still an active
object, and the grid it stands in never unloads.

### What this port does

`MapState::evade_inner` in `crates/world-core/src/world.rs` marks a creature its run home activated in
`home_activated`. The mark survives a re-aggro, so the next run home's arrival
(`MapState::fire_reached_home`) clears the activation.

---

## U83 — War Effort "collected" conditions read the wrong counter and turn false once over-delivered

**Files:** `src/game/World/WorldState.cpp`
**Symbols:** `WorldState::IsConditionFulfilled` (:408-440), `WorldState::AddWarEffortProgress`
(:634-662)
**Severity:** the AQ War Effort quartermasters' "All <resource> Collected" gossip texts
(`CONDITION_WORLD_SCRIPT` rows 2039-2131) show the wrong state. A Horde resource reads as
collected when the Alliance copy is full, and any resource turned in past its total reads as not
collected again. A world-script id the function does not know crashes the server.

### What happens

```cpp
auto itr = m_aqWorldstateMapReverse.find(conditionId);
if (itr != m_aqWorldstateMapReverse.end())
{
    uint32 id = (*itr).second;
    if (id >= aqWorldStateTotalsMap.size())
        id -= 5;
    return m_aqData.m_WarEffortCounters[id] == aqWorldStateTotalsMap[id].second;
}
...
return m_transportStates.at(conditionId) == state;
```

`id` is moved from the Horde resource (25-29) to its Alliance twin (20-24) so the TOTAL can be
looked up, but the same shifted `id` then indexes the COUNTER, so Horde Copper Bars (2018) reads
the Alliance Copper Bars counter. The comparison is `==`, while `AddWarEffortProgress` keeps adding
past the total and itself tests `>=`, so a resource one turn-in over its total is "not collected".
The fallback `m_transportStates.at()` throws `std::out_of_range` for any id not in the map, and
nothing in classic calls `HandleConditionStateChange` to fill it.

### Evidence it is a bug

`AddWarEffortProgress`, a few lines further down the same file, shifts only the TOTAL's index and
reads `m_WarEffortCounters[resource]`, and declares completion with `>=`. The phase transition
fires on `>=` for every resource, so the gossip and the event disagree about whether a resource is
done. The `.at()` lookup has no `find` guard, unlike the AQ branch above it.

### What this port does

`WorldState::is_condition_fulfilled` (`crates/world-core/src/world_state.rs`) judges a resource on
its own counter reaching its total (`>=`), and answers `false` for an id none of its arms knows.

---

## U84 — the 1.12 PIN check drops zero bytes from its hashes and answers in the four-byte form

**Files:** `src/realmd/AuthSocket.cpp`
**Symbols:** `AuthSocket::VerifyPinData` (:1068-1135), `AuthSocket::_HandleLogonProof` (:630-638),
`logonProofUnknownAccount` / `logonProofUnknownAccountVanilla` (:188-189)
**Severity:** an account with a `token` on a 1.12 client: about 1 logon in 128 refuses the right
PIN, and every wrong PIN is answered in the form upstream itself says that client misreads.

### What happens

```cpp
sha.UpdateData(m_serverSecuritySalt.AsByteArray());   // salt sent as AsByteArray(16)
...
sha.UpdateData(hash.AsByteArray());                   // inner SHA-1 digest
```

`BigNumber::AsByteArray()` with no minimum length returns the number's significant bytes only, so
a salt whose last (most significant, little-endian) byte is `0x00` is hashed as 15 bytes, and an
inner digest ending in `0x00` as 19. The challenge sent the salt padded to 16 bytes
(`AsByteArray(16)`), and the client hashes the full 16 and 20 bytes, so in those cases the two
hashes differ and the right PIN is refused (a 1 in 256 chance for each value).

A wrong PIN is then refused with `logonProofUnknownAccount`, the four-byte form, whatever the
build. For the wrong password the same handler picks the two-byte `logonProofUnknownAccountVanilla`
for builds up to 6005, with the comment "1.x not react incorrectly at 4-byte message use 3 as
real error".

### Evidence it is a bug

The salt is sent padded and hashed unpadded, so the server and the client do not hash the same
bytes. The wrong-password branch shows upstream knows a 1.12.1 client needs the two-byte
refusal; the PIN branch, added later, does not apply it.

### What this port does

`auth::second_factor::PinChallenge::verify` hashes the full 16-byte salt and 20-byte digest, and
`realmd`'s `check_second_factor` refuses a wrong PIN with `wire::login::logon_proof_failure`, the
build's own form (two bytes up to 6005, four after).

---

## U85 — the login `FRIEND_ONLINE` broadcast tells every lister the friend is offline, in no zone, at level 0

**Files:** `src/game/Social/SocialMgr.cpp`, `src/game/Entities/CharacterHandler.cpp`
**Symbols:** `SocialMgr::SendFriendStatus` (:234-261), `SocialMgr::GetFriendInfo` (:186-225),
`WorldSession::HandlePlayerLogin` (:856, `SendFriendStatus(pCurrChar, FRIEND_ONLINE,
pCurrChar->GetObjectGuid(), true)`)
**Severity:** every friends list that has a player on it shows that player with no zone, level or
class after they log in, until the lister's list is next rebuilt in full.

### What happens

```cpp
GetFriendInfo(player, friend_lowguid, fi);   // player == the one logging in, friend == player
...
case FRIEND_ONLINE:
    data << uint8(fi.Status);                // FRIEND_STATUS_OFFLINE
    data << uint32(fi.Area);                 // 0
    data << uint32(fi.Level);                // 0
    data << uint32(fi.Class);                // 0
```

On login the player is both `player` and `friend_guid`. `GetFriendInfo` looks the friend up in
`player`'s own social map, where a player is never listed, so `fi` keeps its constructor defaults:
OFFLINE and zeros. That block is broadcast to every friend-lister.

### Evidence it is a bug

The packet says `FRIEND_ONLINE` and, in the same body, that the friend is offline. The status block
exists to describe the friend as the lister will see them; the `FRIEND_ADDED_ONLINE` path, where
`player` is the lister, fills it correctly from the same function.

### What this port does

`social_state::fan_friend_presence` builds the block from the player's own directory entry (online,
AFK or DND; zone; level; class) for every lister allowed to see them.

---

## U86 — CastItemCombatSpell returns on a proc under cooldown

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::CastItemCombatSpell` (:7390-7396)
**Severity:** while one of a weapon's chance-on-hit spells is on cooldown or its global cooldown
runs (or, during extra attacks, while it grants extra attacks), none of the weapon's later
chance-on-hit spells and none of its combat enchants (Crusader, Fiery Weapon, a poison) can proc.

### What happens

```cpp
for (const auto& spellData : proto->Spells)
{
    ...
    // check if spell is under CD. TODO : this may be fixed in better way ...
    if (HasGCD(spellInfo) || !IsSpellReady(*spellInfo, proto))
        return;

    // not allow proc extra attack spell at extra attack
    if (m_extraAttacks && IsSpellHaveEffect(spellInfo, SPELL_EFFECT_ADD_EXTRA_ATTACKS))
        return;
    ...
}

// item combat enchantments
for (int e_slot = 0; e_slot < MAX_ENCHANTMENT_SLOT; ++e_slot)
```

Both tests `return` out of the whole function from inside the per-spell loop. The rest of the
item's spells are never looked at, and neither is the enchantment loop that follows.

### Evidence it is a bug

The enchantment loop below makes the same extra-attack test and `continue`s. Nothing ties an
enchant on a weapon to the cooldown of an unrelated spell on the item. The test is about whether
*this* spell may fire ("check if spell is under CD"). The TODO beside it says the check is a
stand-in, not a rule.

### What this port does

`MapState::cast_item_combat_spells` (`crates/world-core/src/world.rs`) `continue`s past a spell
under cooldown, under its global cooldown, or granting extra attacks while some are owed. The
weapon's other spells still roll. The combat enchants roll on their own in
`MapState::cast_weapon_enchant_procs`.

---

## U87 — Remulos never replaces a defender that despawned alive

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/moonglade.cpp`
**Symbols:** `npc_keeper_remulosAI::SummonedCreatureJustDied` (:236-240), the
`m_shadesummonTimer` block of `UpdateEscortAI` (:408-446)
**Severity:** in "Nightmare Manifests", the Nighthaven Defenders thin out over the event and are
never topped back up to ten.

### What happens

The first wave summons all ten defenders as `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN` with a 3-minute
timer. Every later wave tops the list up:

```cpp
for (uint32 i = 0; i < MAX_DEFENDERS - m_defendersList.size(); ++i)
    // summon a replacement
```

A defender leaves `m_defendersList` only in `SummonedCreatureJustDied`. A first-wave defender that
spends three minutes out of combat despawns alive. Its guid stays in the list and holds a slot
that no top-up will ever fill.

### Evidence it is a bug

The top-up exists to keep `MAX_DEFENDERS` defenders on the field. A despawned defender is just as
gone as a dead one. `DoDespawnSummoned` then walks the stale guid and finds no creature.

### What this port does

`RemulosAi` (`crates/content/src/kalimdor/moonglade.rs`) removes a defender from the list in
`on_summon_despawn` (a summon that left the world alive) as well as in `on_summon_died`. The next
wave replaces it.

---

## U88 — A creature mounted onto an entry runs at a flat base speed

**Files:** `src/game/Entities/Unit.cpp`, `src/game/Entities/Creature.cpp`, `src/game/Entities/Unit.h`
**Symbols:** `Unit::Mount` / `Unit::Unmount` (:7755-7790), `Creature::SetBaseRunSpeed` (:2901-2915),
`Unit::MountEntry` (:7739-7746)
**Severity:** a creature that a script mounts onto a creature entry (EventAI
`ACTION_T_MOUNT_TO_ENTRY_OR_MODEL` with a creature id, a `dbscripts` mount with `speedChange`) runs
at a base speed of 1.0, slower than both its mount's `speedrun` and its own.

### What happens

`MountEntry` first calls `SetMountInfo(ci)`, which sets the base run speed to the mount's
`SpeedRun`. It then calls `Mount`:

```cpp
if (GetMountInfo())
{
    SetBaseRunSpeed(1.f); // overriden inside
    UpdateSpeed(MOVE_RUN, true);
}
```

`SetBaseRunSpeed`'s `force` parameter defaults to `true` (`Unit.h:2400`, `Creature.h:874`). With
`force` set, `Creature::SetBaseRunSpeed` skips its precedence block ("mount precedes everything",
then the template, then the model) and stores the literal 1.0. The mount's speed that
`SetMountInfo` had just set is lost. `Unmount` does the same while the mount info is still set.

### Evidence it is a bug

The comment "overriden inside" says the 1.0 is a placeholder that the precedence block replaces,
and only `force = false` does that. `SetBaseRunSpeed`'s own comment reads "mount precedes
everything". No creature template runs at 1.0: the engine default is 1.14286.

### What this port does

`MapState::creature_mount_entry` (`crates/world-core/src/world.rs`) records the mount entry, and the
run-speed fold applies the precedence: a script-forced rate, then the mount entry's `speedrun`, then
the creature's own. `creature_unmount_entry` clears the mount info.

---

## U89 — A guild charter is destroyed when its guild cannot be founded

**Files:** `src/game/Entities/PetitionsHandler.cpp`, `src/game/Guilds/Guild.cpp`
**Symbols:** `WorldSession::HandleTurnInPetitionOpcode` (:573-590), `Guild::Create` (:104-118)
**Severity:** a fully signed charter whose name trips the antispam blacklist is lost on turn-in,
with no guild founded and no message to the player.

### What happens

`HandleTurnInPetitionOpcode` destroys the charter item before it founds the guild:

```cpp
// delete charter item
_player->DestroyItem(item->GetBagSlot(), item->GetSlot(), true);

Guild* guild = new Guild;
if (!guild->Create(_player, name))
{
    delete guild;
    return;
}
```

`Guild::Create` returns `false` when `sAnticheatLib->ValidateGuildName(gname)` finds a blacklisted
string in the name (it also refuses a taken name and a missing session, which the handler has
already ruled out). The handler then returns without a reply. The charter is gone, its
`petition` and `petition_sign` rows are left with no item, and the player is not told why.

The name can reach this point. `HandlePetitionBuyOpcode` runs `ValidateGuildName` (:101), but
`HandlePetitionRenameOpcode` does not, so a charter renamed to a blacklisted name, or one bought
before the blacklist entry was added, gets as far as the turn-in.

### Evidence it is a bug

Every other refusal in the handler (already in a guild, too few signatures, name taken, no
charter) keeps the charter and answers the client. Only this one destroys it first. The checks the
handler makes before the destroy cover everything `Guild::Create` tests except the spam name.

### What this port does

`petition_turn_in` (`crates/world-core/src/world/petition_ops.rs`) asks the guild registry to found
the guild first. It destroys the charter and deletes the petition only when the guild was
created. When the registry refuses, it sends the player the `GUILD_CREATE_S` result
(`ERR_GUILD_NAME_INVALID` for a spam name) and the charter stays in the bags.

---

## U90 — Loot release drops the looter from OnLootStateChange

**Files:** `src/game/Loot/LootMgr.cpp`, `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/elwynn_forest.cpp`
**Symbols:** `Loot::Release` (the `GAMEOBJECT_TYPE_CHEST` default arm, `go->SetLootState(GO_JUST_DEACTIVATED)`),
`go_marshal_haggards_chestAI::OnLootStateChange`
**Severity:** the Forlorn Spirit rises from Marshal Haggard's Chest but never attacks the player
who emptied it.

### What happens

`GameObject::SetLootState(LootState state, Unit* user = nullptr)` hands `user` to the object's AI.
`Loot::Release` drops an emptied chest to `GO_JUST_DEACTIVATED` without one:

```cpp
default:
    go->SetLootState(GO_JUST_DEACTIVATED);
```

Marshal Haggard's Chest reacts to exactly that state and does `spirit->AI()->AttackStart(user)`.
`user` is always null there, so the attack start is a no-op.

### Evidence it is a bug

The script's only reason to read `user` is to send the spirit at the looter, and the loot release
is the only place the chest ever reaches `GO_JUST_DEACTIVATED`. `Loot::Release` has the player in
hand (`Release(Player* player)`) and simply does not pass it.

### What this port does

`release_loot` (`crates/world-core/src/world/loot_state.rs`) and the lockless arm of `use_chest`
(`crates/world-core/src/world.rs`) tell the object's own `GameObjectScript` about
`JUST_DEACTIVATED` with the looter as the user, while the object still stands.
`MarshalHaggardsChest` (`crates/content/src/eastern_kingdoms/elwynn_forest.rs`) summons the spirit
attacking that player.

---

## U91 — The Gizelton Caravan has no formation, so it never moves

**Files:** classic-db `spawn_group` / `spawn_group_spawn` / `spawn_group_formation` (group 19019),
`src/game/AI/ScriptDevAI/scripts/kalimdor/desolace.cpp`
**Symbols:** `npc_cork_gizeltonAI` (`WAYPOINT_PATH_ID = 19019`, `GetCreatureGroup()`)
**Affects:** the Gizelton Caravan in Desolace — Cork Gizelton (11625), Rigger Gizelton (11626) and
their two kodos (11564) — and both of its escort quests, "Bodyguard for Hire" (5821) and "Gizelton
Caravan" (5943)
**Severity:** the caravan stands at its spawn point for good, and during either escort Cork walks the
road alone while the kodos and Rigger stay behind.

### What happens

The data carries everything for a caravan that circles the zone except the piece that makes it
move:

```
spawn_group            19019 'Desolace - Gizelton Caravan'
spawn_group_spawn      19019: 28714 (Cork) slot 0, 28728 (Rigger) slot 1,
                              27290 (kodo) slot 2, 27289 (kodo) slot 3
waypoint_path          19019: 152 nodes
spawn_group_formation  (no row for 19019)
creature               28714 / 28728 / 27290 / 27289: MovementType 0
```

With every member at `MovementType` 0 and no formation, nothing ever puts the group on
`waypoint_path` 19019, and no follower is attached to Cork.

### Evidence it is a bug

`npc_cork_gizeltonAI` is written against a caravan that loops the zone. At the end of each escort it
sends Cork back onto `WAYPOINT_PATH_ID` 19019 at node 33 or 100 with the comment "normal movement
resumes - caravan doesnt despawn - it loops through zone", and it fails a run and cleans up through
`m_creature->GetCreatureGroup()`. The circuit path is in the data under the group's own id, which
is the classic-db convention for a formation's `PathId`. The group, its slots and the path are
there, and only the formation row that ties them together is missing.

### Fixed here

`crates/db/migrations/vanilla/0013_gizelton_caravan_formation.sql` adds the row in the convention
the other patrolling groups use: `Id` = `PathId` = 19019, `MovementType` 2 (cyclic waypoint), single
file (`SPAWN_GROUP_FORMATION_TYPE_SINGLE_FILE`) with a three-yard spread. Cork leads the caravan
round its circuit with Rigger and the kodos behind him, and they follow him through both escorts.

---

## U92 — Scourge Invasion minions never fade out

**Files:** classic-db `creature_template_addon` (entries 14697, 16141, 16298, 16299, 16379, 16380),
`src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.h`, `scourge_invasion.cpp`
**Symbols:** `SPELL_MINION_DESPAWN_TIMER` (28090), `SPELL_MINION_DESPAWN_TIMER_UNCOMMON` (28292),
`DespawnerSelf` (`spell_despawner_self`, 28091)
**Affects:** every Scourge Invasion shard camp
**Severity:** a camp's minions never leave on their own. Each one stands for the full hour of its
summon, so an idle camp fills up to its finder budget and stops spawning fresh minions.

### What happens

The fade-out is a four-link chain, and classic-db has the last three links:

```
28090 / 28292  periodic aura, triggers 28091 every 150 s / 10 min     <- applied by nothing
28091          Despawner, self: spell_despawner_self                  -> casts 17680 if out of combat
17680          Spirit Spawn-out                                        -> minion EventAI
creature_ai_scripts  SPELL_HIT 17680 -> FORCED_DESPAWN 3000            (all six minions)
```

No `creature_template_addon`, `creature_addon` or script ever puts 28090 or 28292 on a minion.
Nothing starts the chain, so the `spell_despawner_self` script and the six EventAI despawn rows
never run.

### Evidence it is a bug

The header describes both auras by what they do to a minion ("Triggers 28091 (Despawner, self)
every 150 seconds" / "every 10 minutes"). The script binds the dummy those auras trigger, and every
minion's EventAI answers the spell that dummy casts. vmangos applies them through
`creature_template.auras` (`20210529122700_world.sql`): 28090 on Ghoul Berserker 16141, Spectral
Soldier 16298 and Skeletal Shocktrooper 16299, and 28292 on the rares Lumbering Horror 14697, Spirit
of the Damned 16379 and Bone Witch 16380.

### Fixed here

`crates/db/migrations/vanilla/0014_scourge_minion_despawn_timers.sql` adds the two auras as
`creature_template_addon.auras` rows for those six entries. That is the CMaNGOS home for a
template's standing auras, and `Creature::Create` → `LoadCreatureAddon` casts them on every spawn
and summon of the entry. The port did not load a template addon for a summoned creature at all.
`MapState::temp_summon_creature` now does, through `entities::load_template_addon`.
`finish_temp_summon` leaves it off the `EffectSummonGuardian` guardians and companions, which
upstream builds as a `Pet` without that call.

---

## U93 — Realm list count omits the locked realms it lists

**Files:** `src/realmd/AuthSocket.cpp`
**Symbols:** `AuthSocket::LoadRealmlist` (:897, :921-936, :963, :985-989),
`AuthSocket::getEligibleRealmCount` (:1027-1035)
**Severity:** an account above security level 0 that is below some realm's `allowedSecurityLevel`
gets a realm list whose row count is short; the client reads that many rows and loses the last
ones.

### What happens

```cpp
pkt << uint8(getEligibleRealmCount(securityLevel));   // counts allowedSecurityLevel <= securityLevel
for (const auto& i : sRealmList)
{
    ...
    if (!securityLevel && i.second.allowedSecurityLevel > 0)
        continue;                                      // hides only from security-0 accounts
    ...
    if (!ok_build || (i.second.allowedSecurityLevel > _accountSecurityLevel))
        realmflags = RealmFlags(realmflags | REALM_FLAG_OFFLINE);
    pkt << ...;                                        // the row is written
}
```

The count and the loop disagree. `getEligibleRealmCount` counts the realms whose
`allowedSecurityLevel` the account meets, but the loop skips a realm only for a security-0
account. A moderator (level 1) is sent every realm, including a level-2 realm shown OFFLINE (or
locked on 2.4.3+), while the count leaves that realm out. The client reads one row fewer than were
written, so the last realm in name order disappears from the list and the bytes after it are read
as the trailer.

### Reproduction

1. Set `realmlist.allowedSecurityLevel = 2` on one of two realms.
2. Log in with a `gmlevel = 1` account. The header says one realm; two rows follow.

### Fixed here

`realm_list_for_account` (`bin/realmd/src/server.rs`) builds the rows first, and the encoder writes
the count of the rows it writes.

---

## U94 — Scourge Invasion shard minions lack their purple particles and the Spectral Soldier its second weapon

**Files:** classic-db `creature_template_addon` / `creature_template` (entries 14697, 16141, 16298,
16299, 16379, 16380), `src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.h`
**Symbols:** `SPELL_SPIRIT_PARTICLES_PURPLE` (28126), Dual Wield (674), `Spell::EffectDualWield`
**Affects:** every Scourge Invasion shard camp
**Severity:** the camp's minions spawn without the purple spirit glow every other invasion undead
wears, and the Spectral Soldier fights with one weapon instead of two.

### What happens

The header names 28126 the "Purple Minions Aura", but no script, EventAI row or addon row puts it
on the six minions a Necrotic Shard's camp summons (Ghoul Berserker 16141, Spectral Soldier 16298,
Skeletal Shocktrooper 16299, and the rares Lumbering Horror 14697, Spirit of the Damned 16379, Bone
Witch 16380). The Spectral Soldier carries neither `CREATURE_EXTRA_FLAG_DUAL_WIELD_FORCED` nor 674,
so it never swings its off hand.

### Evidence it is a bug

classic-db's own EventAI casts 28126 on spawn for the four city invaders (Skeletal Soldier 16422,
Spectral Apparition 16423, Spectral Spirit 16437, Skeletal Trooper 16438), so the aura is the
invasion's minion look, missing only from the shard camps. vmangos applies it to all six shard
minions through `creature_template.auras` (`20210529122700_world.sql`): `'28090 28126'` on 16141
and 16299, `'28292 28126'` on the three rares, and `'28090 28126 674'` on the Spectral Soldier.

### Fixed here

`crates/db/migrations/vanilla/0015_scourge_minion_spirit_particles.sql` appends 28126 to the six
minions' `creature_template_addon.auras` (the rows migration 0014 created for the despawn timers),
and 674 to the Spectral Soldier's. `Creature::Create` → `LoadCreatureAddon` casts both on every
summon. The port treated `SPELL_EFFECT_DUAL_WIELD` (40) as a silent marker, so the 674 cast would
have changed nothing on a creature. It now sets the struck creature's `dual_wields`, as
`Spell::EffectDualWield` (`SetCanDualWield(true)`) does.

---

## U100 — `ChaseTo` walks the range toward the target instead of stopping at it

**Files:** `src/modules/PlayerBots/playerbot/strategy/actions/MovementActions.cpp`,
`src/modules/PlayerBots/playerbot/strategy/actions/ReachTargetActions.h`
**Symbols:** `MovementAction::ChaseTo`, `ReachTargetAction::Execute`
**Affects:** every ranged reach a bot makes — `reach spell` (casters), `reach pull`, the hunter and
caster approach to casting range
**Severity:** a ranged bot that has to close distance ends up far inside its range, often in melee
of the mob it meant to cast at.

### What happens

`ReachTargetAction::Execute` asks to be `range - contactDistance` from the target and hands that to
`ChaseTo(target, chaseDist, angle)`. `ChaseTo` then computes its end point as

```cpp
const Vector3 endPoint = botPoint + (directionToTarget * std::min(distance, distanceToTarget));
```

— `distance` yards *from the bot, toward* the target, not `distance` yards *from the target*. A
caster 40 yards out reaching to 29.5 yards walks 29.5 yards and stops 10.5 yards from the mob; one
45 yards out stops at 15.5. Only a bot already almost at the requested range lands near it.

### Evidence it is a bug

The value passed in is a distance from the target everywhere else it is used: `ReachTargetAction`
derives it from the spell's maximum range and its own `isUseful` compares it against
`GetDistance(target)`; the fallback at the end of the same function is
`MoveChase(target, distance, angle)`, whose `distance` is the chase offset from the target. Only
the path end point reads it as a walk length.

### Fixed here

`crates/playerbot-world/src/chase.rs` `plan_chase` puts the stop point on the bot's bearing at
`dist - CONTACT_DISTANCE` from the target, and both the native world and the test mock route
`World::chase` through it.

---

## U101 — A masterless bot's loot range is never checked

**Files:** `src/modules/PlayerBots/playerbot/strategy/actions/AddLootAction.cpp`,
`src/modules/PlayerBots/playerbot/ServerFacade.cpp`
**Symbols:** `AddAllLootAction::Execute` (:30), `AddAllLootAction::AddLoot` (:110-155),
`ServerFacade::GetDistance2d(Unit*, WorldObject*)` (:41-44)
**Affects:** every random bot with no master (the whole ambient population)
**Severity:** such a bot walks off to loot any lootable corpse or chest within sight distance
(`AiPlayerbot.SightDistance`, 75 yd) instead of within `AiPlayerbot.LootDistance` (25 yd).

### What happens

`AddAllLootAction::Execute` takes its distance reference from the event owner or the master:

```cpp
Player* requester = event.getOwner() ? event.getOwner() : GetMaster();
```

For a random bot nobody controls, both are null, so `requester` is null. `AddLoot` then picks
`lootDistanceToUse` correctly (`lootDistance` for an ungrouped bot or a group leader,
`groupMemberLootDistance[WithActiveMaster]` for a follower) and measures the object against it:

```cpp
if (sServerFacade.IsDistanceGreaterThan(sServerFacade.GetDistance2d(requester, wo), lootDistanceToUse))
```

`ServerFacade::GetDistance2d` answers a null unit with `return false;` — a distance of `0.0` — so
the comparison never fails and every candidate passes. The candidates come from
`"nearest corpses"` / `"nearest game objects no los"`, whose reach is `sightDistance`.

### Evidence it is a bug

The function computes a per-context loot range and then measures against it, so a check that can
never fail for the most common caller is not the intent; `lootDistance` exists precisely for the
ungrouped case it selects. The null-unit `return false` is a guard against a crash, not a distance.

### Fixed here

`crates/playerbot/src/engine/bt/loot.rs` (`loot_range` / `tick_loot`) measures from the master when
the bot follows one and from the bot itself otherwise, so an ungrouped bot loots within
`[playerbots.distance] loot` (25 yd) of itself and a follower within the group-member range of its
master.

---

## U102 — A bot too far from its master's portal says "I won't follow" and then follows

**Upstream:** classic/src/modules/PlayerBots/playerbot/strategy/actions/AreaTriggerAction.cpp
`ReachAreaTriggerAction::Execute` (:34-38)

When the master steps through a teleport area-trigger and the bot is on another map or beyond
`sightDistance` of it, the bot tells the master:

```cpp
ai->TellError(requester, "I won't follow: too far away");
return true;
```

But the follow strategy keeps running: `MovementAction::Follow` sees the master is no longer
`IsSafe` (another map) and calls `MoveTo2(target)`, which routes the bot through the travel-node
graph — boats, flights, the very entrance trigger — to the master anyway.

### Evidence it is a bug

The message promises the opposite of what the bot then does whenever the graph reaches the
master's map, so the master is told to expect no follower and gets one minutes later. It is only
true when no route exists.

### Fixed here

`crates/world-core/src/world/bot_travel_exec.rs` (`MapState::note_master_took_portal`) says
"Too far away to follow you straight in — I'll make my own way there." when the bot's travel graph
reaches the destination (`bot_travel_route_exists`), and upstream's line only when it does not.

---

## U95 — A per-tile mmap config key can name two tiles

**Upstream:** classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::getTileConfig`

The movement-map generator's JSON config holds per-tile overrides inside a map's entry, keyed by
the tile. The generator looks a tile up by building its key as

```cpp
std::string key = std::to_string(tileX) + std::to_string(tileY);
```

— the two indices written back to back, with no separator and no padding. Tile (1, 23) and tile
(12, 3) both build `"123"`, so an override written for one is applied to the other as well; the
same holds for every pair whose digits run together the same way (`"110"` is (1, 10) and (11, 0)).

### Evidence it is a bug

A per-tile override exists to tune one tile (the shipped file's notes name the creature on the
tile it fixes), and the file gives no way to say which of the two tiles a key means. None of the
keys the reference ships is ambiguous (every one is two two-digit indices), so it has not bitten
yet; the first override for a tile with a one-digit index will.

### Fixed here

`crates/nav-build/src/config.rs` (`GeneratorConfig::from_json`) refuses a config with an
ambiguous tile key and accepts the explicit `"<tileX>,<tileY>"` form for any tile; an unambiguous
back-to-back key reads exactly as upstream's.

---

## U96 — A WMO's ocean is pathed as magma and its slime as water

**Upstream:** classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadVMap`

When the movement-map generator adds a building's `MLIQ` liquid to a navmesh tile, it picks the
navmesh area from the liquid's type:

```cpp
switch (liquid->GetType() & 3)
{
    case 0:
    case 1:
        type = NAV_AREA_WATER;
        break;
    case 2:
    case 3:
        type = NAV_MAGMA_SLIME;
        break;
}
```

That reads the type as the zero-based `MOGP` liquid index (0 water, 1 ocean, 2 magma, 3 slime). But
the vmap extractor (`WMOGroup::ConvertToVMAPGroupWmo`) stores the one-based `LiquidType.dbc` entry
(1 water, 2 ocean, 3 magma, 4 slime, 21 Naxxramas slime), so `& 3` gives water → water, ocean →
magma/slime, magma → magma/slime, slime → water, and Naxxramas slime → water.

### Evidence it is a bug

The same entry is read as a DBC entry everywhere else: `TerrainInfo::getLiquidStatus` looks it up in
`LiquidType.dbc` to get its `Type`. A swimming creature's filter takes both liquids, but a playerbot's
excludes `NAV_MAGMA_SLIME`, so it will not path through a building's ocean and will path through
its slime.

### Fixed here

`crates/nav-geom/src/liquid.rs` (`WmoLiquidGrid::nav_liquid`) reads the entry as an entry: 1-20 by
`(entry - 1) & 3` (the extractor's own normalisation), 21 as slime, an unresolved 0 as water.

---

## U97 — Straight-line path backs a ray fraction off by a width in yards

**Upstream:** classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
(:693-724, the `m_straightLine` branch)

A straight-line path (`calculate(.., straightLine = true)`, which `WorldObject::
MovePositionToFirstCollision` uses for every unit) casts a ray along the navmesh and, when the ray
meets a wall, backs the hit off by the unit's width:

```cpp
dtResult = m_navMeshQuery->raycast(startPoly, startPoint, endPoint, &m_filter, &hit, ...);
if (hit != FLT_MAX)
{
    hit = hit - m_sourceUnit->GetCollisionWidth();
    if (hit < 0.1f)
    {
        m_type = PATHFIND_NOPATH;
        return;
    }
    dtVlerp(hitPos, startPoint, endPoint, hit);
```

Detour's `raycast` returns `hit` as a FRACTION of the start-to-end segment (0..1), and `dtVlerp`
reads it as one, but `GetCollisionWidth()` is a length in yards (0.5097 by default).

### Evidence it is a bug

The units do not mix. A unit of default width only keeps a partial path when the wall is more than
61% of the way along (`hit - 0.51 >= 0.1`); a wall met any earlier is "no path", and the caller
falls back to the raw, unclamped projection. Where the partial path survives, the back-off is
`0.51 × length` yards — 15 yards on a 30-yard projection — not the half-yard the width means.

### Fixed here

`crates/nav-query/src/poly_mesh.rs` (`TileSet::route_straight_filtered`) subtracts the width as
the fraction of the ray it is (`width / length`) before the `0.1` test and the lerp.

---

## U98 — The Pallid Horror and the Shadow of Doom lack their purple particles

**Files:** classic-db `creature_template_addon` (entries 16394, 16382, 16143),
`src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.h`
**Symbols:** `SPELL_SPIRIT_PARTICLES_PURPLE` (28126), `PallidHorrorAI`, `ShadowOfDoomAI`
**Affects:** every Pallid Horror / Patchwork Terror city raid and every Shadow of Doom
**Severity:** the invasion's two named horrors stand without the purple spirit glow every other
invasion undead wears.

### What happens

Nothing casts 28126 on the Pallid Horror (16394), the Patchwork Terror (16382) or the Shadow of Doom
(16143): classic-db has no addon row and no EventAI row for them, and neither script AI casts it.
The shard-camp minions had the same hole (U94).

### Evidence it is a bug

classic-db's own EventAI casts 28126 on spawn for the city invaders and the Scholomance/Stratholme
invasion bosses (Sever 14682, Balzaphon 14684, Revanchion 14690, …), so the aura is the invasion's
undead look. vmangos carries it on all three templates (`creature_template.auras = '28126'`,
`sql/old_migrations/20210529122700_world.sql`).

### Fixed here

`crates/db/migrations/vanilla/0016_scourge_pallid_shadow_spirit_particles.sql` appends 28126 to the
three templates' `creature_template_addon.auras` (creating the rows), which `Creature::Create` →
`LoadCreatureAddon` casts on every spawn and summon.

---

## U99 — A necropolis death never leaves the continent's necropolis list

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/world_eastern_kingdoms.cpp`,
`src/game/AI/ScriptDevAI/scripts/kalimdor/world_kalimdor.cpp`
**Symbols:** `OnCreatureDeath` (`NPC_NECROPOLIS_HEALTH`), `m_npcEntryGuidCollection`
**Affects:** nothing a player sees — the erase is dead code
**Severity:** none at runtime; a trap for a port that "fixes" it literally.

### What happens

Both continents collect every `NPC_NECROPOLIS_HEALTH` on `OnCreatureCreate` into
`m_npcEntryGuidCollection[NPC_NECROPOLIS_HEALTH]`, and on its death call
`m_npcEntryGuidCollection.erase(pCreature->GetObjectGuid())`. That container is keyed by creature
*entry*, so the guid converts to a key that names no entry and the erase removes nothing: a fallen
necropolis stays listed.

### Evidence it is a bug

The intent is plainly to drop the dead necropolis. But the one reader, the Necrotic Shard's camp
check (custom action 11), already skips a dead one (`IsAlive()`), and treats an EMPTY list as "this
continent knows of no necropolis" and keeps the camp. Erasing on death as intended would empty the
list when the last necropolis falls, and its camps would then stand forever instead of clearing.

### Fixed here

`crates/content/src/eastern_kingdoms/world_eastern_kingdoms.rs` and
`crates/content/src/kalimdor/world_kalimdor.rs` keep every necropolis created (once each) and have no
death erase. The intended effect — a dead necropolis no longer holds a camp — is delivered by the
shard's own alive test (`camp_is_anchored` in `crates/content/src/world_scripts/scourge_invasion.rs`).

---

## U103 — A classic shaman can never pull

**Files:** `src/modules/PlayerBots/playerbot/strategy/generic/PullStrategy.cpp`
**Symbols:** `PullStrategy::CanDoPullAction`
**Affects:** the `pull` command (`PullRequestAction`) for every shaman bot on the classic core
**Severity:** a shaman told to pull refuses ("Can't perform pull action 'lightning bolt'") every
time, whatever it carries.

### What happens

Before it looks at the pull action at all, `CanDoPullAction` refuses any bot without an item in
the ranged equipment slot, exempting only druids and paladins:

```cpp
if (ai->GetBot()->getClass() != CLASS_DRUID && ai->GetBot()->getClass() != CLASS_PALADIN && !ai->GetBot()->GetItemByPos(INVENTORY_SLOT_BAG_0, EQUIPMENT_SLOT_RANGED))
    return false;
```

The exemption list is the later expansions' relic classes (librams, idols — and totems, which
`MANGOSBOT_ZERO` does not have). A classic shaman can equip nothing in the ranged slot, and its
pull action, `lightning bolt`, needs nothing there.

### Evidence it is a bug

The test exists to stop a shooter without a bow from pulling with `shoot`; the shaman factory in
the same module (`ShamanAiObjectContext.cpp`) registers `lightning bolt` as its classic pull. A
check that makes a registered pull action unreachable for the class it is registered for is not
the intent.

### Fixed here

`crates/playerbot/src/combat/pull.rs` (`PullAction::needs_ranged_weapon`, `can_do_pull_action`)
requires a ranged weapon only for the actions fired from the ranged slot — the `shoot` family and
the hunter's sting — so a shaman pulls with Lightning Bolt and a druid / paladin as before.

---

## U104 — A re-armed pull start leaves the pet passive

**Files:** `src/modules/PlayerBots/playerbot/strategy/actions/PullActions.cpp`,
`src/modules/PlayerBots/playerbot/strategy/generic/PullStrategy.cpp`
**Symbols:** `PullStartAction::Execute`, `PullAction::Execute`, `PullStrategy::RequestPull`
**Affects:** every pull by a bot with a pet (hunter, warlock) that is not already in range
**Severity:** after the pull the pet stays passive for good — it no longer defends its owner.

### What happens

`PullStartAction` saves the pet's reaction state and sets it passive:

```cpp
strategy->SetPetReactState(creatureAI->GetReactState());
creatureAI->SetReactState(REACT_PASSIVE);
```

But `PullAction::Execute` re-requests the pull every time it is not yet in range or had to stop
(`strategy->RequestPull(target, false)`), and once more after it fires; each `RequestPull` sets
`pendingToStart`, so `PullStartAction` runs again — and now saves `REACT_PASSIVE`, the state it set
itself. `PullEndAction` "restores" that.

### Evidence it is a bug

The save exists only to undo the pull's own change at its end (`PullEndAction` restores it and,
unless passive, sends the pet at the target). Overwriting it with the pull's own value defeats that
on any pull longer than one tick — i.e. every pull with a walk into range.

### Fixed here

`crates/playerbot/src/engine/bt/combat_engage.rs` (`step_pull`) saves the pet's stance once per
pull (`PullState::started`), and `crates/playerbot/src/commands.rs` (`begin_pull`) carries the saved
stance over when a new pull is ordered over one in progress.

---

## U106 — The Necropolis Health's circle prune steps an erased iterator

**Files:** `src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
**Symbols:** `NecropolisHealthAI` (custom action 0, the `ownedCircles.size() > 3` branch)
**Affects:** a necropolis that has adopted more than three summoning circles and one of them is
gone from the map
**Severity:** undefined behaviour — a likely crash or a corrupted `std::set`.

### What happens

```cpp
for (auto itr = ownedCircles.begin(); itr != ownedCircles.end();)
{
    if (!m_creature->GetMap()->GetGameObject(*itr))
    {
        auto itr2 = itr;
        ownedCircles.erase(itr2);
    }
    itr++;
}
```

`itr2` is a copy of `itr`, so erasing it invalidates `itr` too; the following `itr++` then steps an
iterator into freed memory.

### Evidence it is a bug

The intent is plain from the condition: forget the circles the map no longer holds. The erase-and-
advance idiom needs `itr = ownedCircles.erase(itr)` (or a post-increment copy taken *before* the
erase); as written, any erase is undefined behaviour.

### Fixed here

`crates/content/src/world_scripts/scourge_invasion.rs` (`NecropolisHealthAi::sustain`) prunes with
`BTreeSet::retain`, keeping exactly the circles the map still knows.

---

## U107 — `GetHeightInRange` measures the distance between absolute heights

**Files:** `src/game/Maps/Map.cpp`
**Symbols:** `Map::GetHeightInRange`
**Affects:** ground random points (`GetReachableRandomPointOnGround`, the creature wander leg) and
the front-leap walk (`TARGET_LOCATION_CASTER_FRONT_LEAP`, Blink) near `z = 0`, where the probe and a
candidate surface sit on opposite sides of zero
**Severity:** wrong height accepted — a wander point snapped to a surface up to `2 * maxSearchDist`
away, or a real nearby surface ranked wrongly against the other candidate.

### What happens

```cpp
float diffMaps = fabs(fabs(z) - fabs(mapHeight));
float diffVmaps = fabs(fabs(z) - fabs(vmapHeight));
if (diffVmaps < maxSearchDist)
```

The distance between `z` and a height is taken between their absolute values, so a surface is
folded onto its mirror image across `z = 0`: at `z = 3` a floor at `-3` reads as distance `0` and
is accepted inside the 4-yard window, though it lies six yards below.

### Evidence it is a bug

The function's own comment states the intent, "find an height within a reasonable range of provided
Z", and the tie-break two lines later compares `std::fabs(mapHeight - z)` with
`std::fabs(vmapHeight - z)`, the true vertical distance. The double `fabs` only matters when the
signs differ, which no "range of Z" reading wants.

### Fixed here

`crates/nav/src/backend_rust.rs` (`height_in_range`) measures `|z - height|` for both candidates;
every same-sign case answers exactly as the reference does. The front-leap probe
(`crates/world-core/src/world.rs`, `impl LeapProbe for MapState`) reads the same
`NavMap::height_in_range`, so a Blink cast mid-air 30 yards up no longer snaps onto a pit floor at
`-25` (53 yards below its dropped probe) and continues its fall; the `> 40` yard drop guard the
mirrored floor used to trip is unreachable with a true-distance window and stays as written.

---

## U108 — `SCRIPT_COMMAND_RESPAWN_GAMEOBJECT` with despawnDelay 0 never despawns

**Files:** `src/game/DBScripts/ScriptMgr.cpp`
**Symbols:** `ScriptAction::HandleScriptStep` (`SCRIPT_COMMAND_RESPAWN_GAMEOBJECT`, :2001-2047)
**Affects:** every `RESPAWN_GAMEOBJECT` row whose `datalong2` (despawnDelay) is 0. In the classic
world database those are `dbscripts_on_event` 466, 467 and 468 (the Water Well Cleansing Auras of
quests 754, 758 and 760, gameobject guids 46424, 46425 and 46429) and `dbscripts_on_go_template_use`
176210 (the Command Tent raising the Scarlet Crusade Forward Camp, entry 176088)
**Severity:** a script-spawned object raised by such a row stands until the server restarts; the
quest visuals and spell focus it provides stay up for everyone.

### What happens

```cpp
uint32 time_to_despawn = m_script->respawnGo.despawnDelay;
...
pGo->SetLootState(GO_READY);
pGo->SetRespawnTime(time_to_despawn);           // despawn object in ? seconds
pGo->Refresh();
```

`SetRespawnTime(0)` sets both `m_respawnTime` and `m_respawnDelay` to 0. `GameObject::Update` only
despawns a non-default-spawned object once `m_respawnTime` passes, and a use or loot returns early on
`!m_respawnDelay`, so nothing ever takes the object down again.

### Evidence it is a bug

- Until commit `dd44c8b3a` ("Attempt to add static go respawn capability to
  SCRIPT_COMMAND_RESPAWN_GAMEOBJECT", 2018) the command read
  `despawnDelay < 5 ? 5 : despawnDelay`, so a 0 meant five seconds. That commit was about
  spawned-by-default objects and dropped the floor in passing; vmangos still carries it.
- All four objects carry `spawntimesecs = -180`: a three-minute stand, which a zero delay never
  reaches.
- vmangos gives the same events explicit delays: 60 s on its Water Well Cleansing Aura rows
  (migration `20210312231945`) and 180 s on its Forward Camp row (migration `20230602125230`).

### Fixed here

`crates/world-core/src/world.rs` (`run_script_step`, command 9) reads a despawnDelay of 0 as the
object's own `-spawntimesecs` window (`GoUptime::OwnWindow`), so the wells and the camp stand for
180 s. A non-zero delay is still handed on as it stands, and `.gobject respawn` with a time of 0 still
raises an object for good, as an operator asked.

---

## U109 — Alzzin's Felvine Shards stand for one minute

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/instance_dire_maul.cpp`
**Symbols:** `instance_dire_maul::SetData` (`TYPE_ALZZIN`, `DONE`, :241-245)
**Affects:** the five Felvine Shard chests (179559) behind Alzzin the Wildshaper's wall in Dire Maul
East, raised when he dies
**Severity:** the shards despawn 60 seconds after the kill, often before the party has walked over to
loot them; they do not come back for that instance.

### What happens

```cpp
for (GuidList::const_iterator itr = m_lFelvineShardGUIDs.begin(); itr != m_lFelvineShardGUIDs.end(); ++itr)
    DoRespawnGameObject(*itr);
```

`ScriptedInstance::DoRespawnGameObject(ObjectGuid guid, uint32 timeToDespawn = MINUTE)` takes its
default, so each shard gets `SetRespawnTime(60)`.

### Evidence it is a bug

- It is the only `DoRespawnGameObject` call in the classic scripts that raises a loot chest without
  a time. Every other one passes `HOUR` (the Ancient Treasure of Uldaman, the Mysterious Chests of
  the Deadmines and Wailing Caverns, the Arena Spoils and the Chest of the Seven in Blackrock Depths,
  the Cache of the Firelord) or `30 * MINUTE` (the Four Horsemen's chest).
- The shards' own `spawntimesecs` is `-604800`, the same value the Cache of the Firelord (179703)
  and the Four Horsemen Chest (181366) carry, and their scripts raise those for `HOUR` and
  `30 * MINUTE`.
- vmangos' copy of the script has the same bare call, which it inherits from the shared ScriptDev2
  source; it is not independent evidence for a one-minute window.

### Fixed here

`crates/content/src/kalimdor/dire_maul.rs` (`InstanceDireMaul::set_data`, `TYPE_ALZZIN`) raises the
shards for an `HOUR`, as the other script-raised loot chests are.

---

## U110 — Script-targeted gameobject searches pick unspawned objects

**Files:** `src/game/Grids/GridNotifiers.h`, `src/game/Spells/Spell.cpp`
**Symbols:** `AllGameObjectEntriesListInObjectRangeCheck` (:665-679), `Spell::CheckScriptTargeting`
(`SPELL_TARGET_TYPE_GAMEOBJECT` / `_GAMEOBJECT_GUID`, :2756-2770)
**Affects:** every spell whose `spell_script_target` rows name gameobjects through
`TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER` (40) or `TARGET_UNIT_SCRIPT_NEAR_CASTER` (38): the Silithus
wind stone summons (24734-24790), Onyxia's Eruption (17731), Toss Fuel on Bonfire (28806)
**Severity:** a spell can land on, or be licensed by, an object no client can see.

### What happens

A gameobject that has been used, looted or despawned stays in its grid, unspawned, until its respawn
time. The range check that the script-target search uses accepts it:

```cpp
bool operator()(GameObject* go)
{
    if (i_entries.find(go->GetEntry()) != i_entries.end())
    {
        if (i_obj.IsWithinDistInMap(go, i_range, i_is3D))
            return true;
```

There is no `IsSpawned()` test. Mode 40 then sorts the list by distance and keeps the nearest, so an
unspawned object nearer the caster wins over a spawned one further away. The by-guid arm
(`GetMap()->GetGameObject(guid)`) and mode 38's checks behave the same way.

### Evidence it is a bug

- The area sibling of the same check, `AllGameObjectEntriesListInPosRangeCheck` (:723), used by
  `TARGET_ENUM_GAMEOBJECTS_SCRIPT_AOE_AT_SRC_LOC` (51), opens with `go->IsSpawned()`, and so does the
  fishing-hole search (:623).
- The wind stone summons are `ACTIVATE_OBJECT` with `MAKE_ACTIVE`: `EffectActivateObject` summons the
  Twilight creature at the stone and sets it `GO_JUST_DEACTIVATED`, which despawns the stone for its
  respawn time. With two stones of the entry in range and the nearer one mid-respawn, the creature
  comes out of the invisible stone and the stone the player actually used stays up, ready to be
  used again.

### Fixed here

Despawned and dormant objects are not on the port's map at all, so
`MapState::script_target_gameobjects` (modes 40 and 51) and
`MapState::script_near_caster_gameobject` (mode 38) only ever see objects standing in the world.
The test `a_despawned_object_is_not_a_script_target` pins it.

---

## U111 — An immune split-damage caster discards the victim's whole mitigation

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::CalculateDamageAbsorbAndResist` (:2551-2555 `SPELL_AURA_SPLIT_DAMAGE_FLAT`,
:2585-2589 `SPELL_AURA_SPLIT_DAMAGE_PCT`)
**Severity:** a unit under Blessing of Sacrifice or Soul Link takes the entire hit, its absorb
shields spent for nothing, whenever the split's caster is immune to the hit's school (a paladin in
Divine Shield, a warlock under a school immunity).

### What happens

Both split loops take the share off `remainingDamage` and only then test the split caster:

```cpp
remainingDamage -= currentAbsorb;

if (caster->IsImmuneToDamage(schoolMask))
{
    Unit::SendSpellMiss(this, caster, (*i)->GetSpellProto()->Id, SPELL_MISS_IMMUNE);
    return;
}
```

The `return` leaves the whole function, above its last line,
`*absorb = damage - remainingDamage - *resist;`. The caller's `*absorb` therefore keeps its incoming
value (0), so the caller subtracts no absorb at all: the victim takes the full post-resist hit, the
school-absorb and mana-shield pools it already drained this call stay drained, the immune caster's
share is dealt to nobody yet is not dealt back to the victim either, every later split aura is
skipped, and the death-prevention aura below the loops never runs.

### Evidence it is a bug

- The immunity test exists to spare the immune caster its share. Nothing about a caster's immunity
  can explain why the victim should lose its own Power Word: Shield absorb, or why a second split
  aura from a different caster should stop working.
- The share is subtracted from `remainingDamage` before the test, which only makes sense if the
  walk was meant to carry on (`continue`) with that share already off the victim.
- vMaNGOS (`Unit::CalculateDamageAbsorbAndResist`, `HandleSplitDamage`) runs the same loops with no
  early exit: the share comes off the victim and the walk always goes on to the next aura.

### Fixed here

`MapState::apply_damage_with` takes the share off the victim, announces the immune caster with
`SPELL_MISS_IMMUNE`, and carries on to the next split aura; the victim's absorb stays credited. The
test `an_immune_split_caster_takes_nothing_and_the_victim_keeps_its_mitigation` pins it.

---

## U112 — Will of the Forsaken only answers a fear

**Files:** `src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.h`
**Symbols:** `WOtFTrigger::IsActive` (:1028-1040)
**Affects:** every undead bot that is charmed (Mind Control, a mob's charm) in combat
**Severity:** the racial that breaks a charm is never used against one.

### What happens

```cpp
virtual bool IsActive() override
{
    return bot->HasAuraType(SPELL_AURA_MOD_FEAR);
    return bot->HasAuraType(SPELL_AURA_MOD_STUN);
    return bot->HasAuraType(SPELL_AURA_MOD_CHARM);
    return bot->HasAuraType(SPELL_AURA_MOD_CONFUSE);
}
```

The function returns on its first line; the three checks below it are dead code.

### Evidence it is a bug

- The four lines read as an `||` chain that lost its operators: each names a loss-of-control aura,
  and nothing about them is meant to be unreachable.
- In 1.12 Will of the Forsaken (7744) removes Charm, Fear and Sleep effects — a charm is exactly what
  it is for. (It does not remove a stun or a confuse, so those two stay out.)

### Fixed here

`behaviours::combat_reactions::racials` (`racial_escapes`) triggers Will of the Forsaken on a
`SPELL_AURA_MOD_FEAR` or `SPELL_AURA_MOD_CHARM` aura on the bot. The test
`a_charmed_undead_breaks_the_charm` pins the fix.

---

## U113 — A cast avoided by several targets refunds its cost once per target

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::finish` (:3748-3763, the `SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS` block)
**Severity:** none on 1.12 data (every carrier is single-target); a multi-target carrier would hand
back more power than it cost.

### What happens

The refund walks `m_UniqueTargetInfo` and calls
`m_caster->ModifyPower(powerType, int32(float(m_powerCost) * 0.8f))` once for **every** target whose
outcome was MISS, DODGE, PARRY or DEFLECT. The cost was paid once, in `Spell::TakePower`. A cast two
targets avoid refunds 160% of its cost; three avoiding targets refund 240%.

### Evidence it is a bug

- The attribute discounts the cost of a cast that whiffed. A refund larger than the cost turns
  missing into a power gain.
- `m_powerCost` is the single per-cast cost, never scaled by the target count.
- The 206 1.12 rows carrying the bit (Heroic Strike 78/284/285, Backstab 53, Shield Bash 72,
  Sinister Strike 1752, …) are all single-target, so the loop was only ever exercised with one
  entry.

### Fixed here

`discount_power_on_miss_refund` (`crates/world-core/src/world/spell_math.rs`) credits 80% of the
cost once when at least one target avoided the cast. The test
`discount_power_on_miss_refunds_four_fifths_per_avoided_target` pins it.

---

## U114 — Deep Wounds divides its bleed by six ticks where 1.12 has four

**Files:** `src/game/Spells/UnitAuraProcHandler.cpp`
**Symbols:** `Unit::HandleProcTriggerSpellAuraProc` (the `SPELLFAMILY_WARRIOR` icon-243 arm,
:1315-1343)
**Severity:** every warrior's Deep Wounds deals two thirds of its tooltip damage.

### What happens

The arm seeds the 12721 bleed with `basepoints[0] = int32(weaponDamage × {0.2, 0.4, 0.6})` and then
`basepoints[0] /= 6;`, commented "1 tick/sec * 6 sec = 6 ticks". The 1.12 12721 row is
`DurationIndex` 29 (12 000 ms) with `EffectAmplitude` 3000 ms: it ticks **four** times. Four ticks of
a sixth deal 4/6 of the intended total — a rank-3 Deep Wounds bleeds 40% of the weapon's average
damage, not 60%.

### Evidence it is a bug

- The talent tooltip promises 20/40/60% of the weapon's average damage over 12 seconds.
- The "1 tick/sec * 6 sec" comment describes a later expansion's bleed, not the 1.12 row the proc
  casts.
- vMaNGOS (`Spell::EffectDummy`, Deep Wounds) seeds the same bleed with `int32(damage / 4)`.

### Fixed here

`MapState::deep_wounds_proc` divides by the bleed's 4 ticks. The test
`deep_wounds_applies_the_12721_bleed_instead_of_its_dummy_trigger` pins it.

---

## U115 — EventAI's missing-buff search ignores the row's radius

**Files:** `src/game/AI/BaseAI/UnitAI.cpp`
**Symbols:** `UnitAI::DoFindFriendlyMissingBuff` (:730-745)
**Severity:** 13 of the 34 live `EVENT_T_FRIENDLY_MISSING_BUFF` rows scan a range their author
never wrote — 11 of them wider than the row's radius.

### What happens

`CreatureEventAI` passes the row's `Radius` (param2) to the 5-argument
`DoFindFriendlyMissingBuff(float /*range*/, uint32 spellId, …)`. The parameter is commented out: the
overload forwards to the `SpellEntry` overload, which searches at `CalculateSpellRange(spellInfo)`,
the spell's `SpellRange.dbc` maximum. Crimson Sorcerer 10422's row 1042201 asks for 10 yards and
searches 30.

### Evidence it is a bug

- `doc/EventAI.txt` documents event 16's parameter 2 as "Radius — This is the Range in Yards the NPC
  will scan for nearby Friendlies", and the overload still takes the argument.
- The radius was dropped when the overload was refactored for spell lists (`bf1be73d1`), not by a
  change to the event's contract.
- vMaNGOS (`ScriptedAI::DoFindFriendlyMissingBuff(fRange, uiSpellId)`) searches at the radius.

### Fixed here

The `EVENT_T_FRIENDLY_MISSING_BUFF` arm of `MapState::ai_tick`'s event check searches at the row's
radius. The test `missing_buff_searches_at_the_event_radius_not_the_spells_range` pins it.

---

## U116 — A bonfire burn the combat log calls absorbed is taken in full

**Files:** `src/game/Spells/SpellEffects.cpp`, `src/game/Entities/Player.cpp`
**Symbols:** `Spell::EffectEnvironmentalDMG` (:223-238), `Player::EnvironmentalDamage` (:1005-1027)
**Severity:** a fire absorb (Fire Ward, Power Word: Shield) never soaks a bonfire or fire trap, while
the combat log says it did.

### What happens

`EffectEnvironmentalDMG` runs `CalculateDamageAbsorbAndResist` against the spell's (fire) school,
puts the absorb in `SendSpellNonMeleeDamageLog`, and then calls
`Player::EnvironmentalDamage(DAMAGE_FIRE, damage)` with the **unreduced** damage.
`EnvironmentalDamage` computes absorb only for `DAMAGE_LAVA` and `DAMAGE_SLIME`. The shield is never
charged and the player takes the whole burn.

### Evidence it is a bug

- The effect computes the absorb at all only to report it; the report and the health change then
  disagree.
- Lava, the same element from the terrain, is absorbed by the same function.

### Fixed here

`MapState::environmental_damage` runs a `DAMAGE_FIRE` burn through the victim's fire absorbs and
logs what they soaked (recorded as an intentional divergence in `M4I_AUDIT.md`). The test
`a_bonfire_burn_is_soaked_by_a_fire_ward` pins it.

---

## U117 — A spell that cancels auto-attack sends the player `SMSG_CANCEL_COMBAT` twice

**Files:** `src/game/Spells/Spell.cpp`, `src/game/Entities/Unit.cpp`
**Symbols:** `Spell::finish` (:3792-3802), `Unit::AttackStop` (:6352-6353)
**Severity:** a redundant packet on every Polymorph, Gouge or mount cast by a player.

### What happens

For a `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` spell, `Spell::finish` calls `m_caster->AttackStop()`,
which sends `SendAttackSwingCancelAttack()` to any player, and then sends it again to
`m_caster->GetClientControlling()`. For a player controlling itself both reach the same session.

### Evidence it is a bug

- The second send exists for the caster `AttackStop` does not reach: a unit possessed by another
  player, whose possessor's client is the one swinging. For a self-controlled player it repeats a
  packet the client already has.

### Fixed here

`MapState::stop_auto_attack_on_finish` sends the second cancel only when the controlling client is
not the caster's own. The test `a_cast_that_cancels_auto_attack_cancels_the_swing_once` pins it.

---

## U118 — A lower rank learned under a known higher one stays active beside it

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::addSpell` (:3318-3366, the `newspell.active && !newspell.disabled` sweep)
**Severity:** a quest or `.learn` that teaches a rank below one the player knows puts both ranks in
the spellbook, for every spell whose ranks supersede one another.

### What happens

The sweep walks the known spells. Its first arm handles a known spell whose spellbook successor is
the spell being learned: the known rank is superseded. Its second arm, "mark new spell as disable
(not learned yet for client and will not learned)", is meant for the reverse — the new spell is a
lower rank of a known one — but tests `m_spell.first == spell_id`. The spell being learned is not
in `m_spells` yet (`m_spells[spell_id] = newspell` runs after the loop), so the arm never runs. The
lower rank is stored active and `learnSpell` announces it with `SMSG_LEARNED_SPELL`.

### Evidence it is a bug

- The arm's body (`SendSupercededSpell(spell_id, m_spell.first)`, `newspell.active = false`) only
  makes sense when `m_spell.first` is a higher rank of `spell_id`, which the condition cannot
  express.
- vMaNGOS carries the same dead condition under the same comment, so neither core has ever run
  the arm.

### Fixed here

`MapState::learn_spell` walks the new spell's spellbook successors; if one is known and active, the
new rank is stored inactive, the client is sent `SMSG_SUPERCEDED_SPELL` (new rank, known rank) and
no `SMSG_LEARNED_SPELL`. The test `a_lower_rank_learned_under_a_known_higher_one_joins_inactive`
pins it.

---

## U119 — A percent max-power aura adds its percentage to current power as flat points

**Files:** `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Aura::HandleAuraModIncreaseEnergyPercent` (:3734-3743)
**Severity:** small: Arcane Mind, Ancestral Knowledge and Mental Strength hand out 1–10 mana on apply
and take it back on removal.

### What happens

After `HandleStatModifier(UNIT_MOD_POWER_START + powerType, TOTAL_PCT, amount, apply)` the handler
runs `target->ModifyPower(powerType, apply ? m_modifier.m_amount : -m_modifier.m_amount)`. The
amount is a percentage; it is added to the current pool as that many flat points.

### Evidence it is a bug

- A percentage has no meaning as a point count; the flat `MOD_INCREASE_ENERGY` handler next to it
  does not nudge current power at all.
- vMaNGOS keeps the current pool's percentage across the maximum change instead.

### Fixed here

The port never nudges current power: the maximum changes and the current pool is clamped to it. The
test `a_percent_max_power_aura_leaves_current_power_alone` pins it.

---

## U120 — `/chan owner` names the asker, not the owner

**Files:** `src/game/Chat/Channel.cpp`
**Symbols:** `Channel::SendChannelOwnerResponse` (:446-477), `Channel::MakeChannelOwner` (:817)
**Severity:** `/chan owner` on any channel tells the asker that they own it.

### What happens

The handler copies the owner into a local and runs the GM-visibility check on it:

```cpp
ObjectGuid ownerGuid = m_ownerGuid;
if (const bool visibilityCheck = (player->GetSession()->GetSecurity() == SEC_PLAYER))
    ...
            ownerGuid = ObjectGuid();
```

and then never reads it again. The packet is built from the asker's guid:

```cpp
MakeChannelOwner(data, m_name, guid);   // guid == player->GetObjectGuid()
```

So the answer is always "Channel owner is <your own name>", and since the asker must be a member to
get this far, the "Nobody" arm of `MakeChannelOwner` can never be reached either.

### Evidence it is a bug

- `ownerGuid` and the whole visibility check are dead code unless they reach the packet.
- vMaNGOS (`Channel::SendWhoOwner` -> `MakeChannelOwner`) names `m_ownerGuid`.

### Fixed here

`Channels::owner_inquiry` names the visibility-checked owner ("Nobody" when there is none or it is
hidden from the asker). The tests `the_owner_inquiry_names_the_owner_not_the_asker` and
`an_owner_hidden_from_the_asker_is_answered_as_nobody` pin it.

---

## U121 — the War Effort caravan never shrinks

**Files:** `src/game/World/WorldState.cpp`
**Symbols:** `WorldState::Update` (Phase-2 arm, :513-518), `WorldState::HandleWarEffortPhaseTransition`
(:671-680), `WorldState::ChangeWarEffortPhase2Tier` (:872)
**Severity:** the Ahn'Qiraj resource caravans never thin out over the five transport days.

### What happens

During `PHASE_2_TRANSPORTING_RESOURCES` the update loop is meant to shed one caravan tier per day:

```cpp
uint32 remainingDays = m_aqData.m_timer % (DAY * IN_MILLISECONDS);
if (remainingDays < m_aqData.m_phase2Tier)
    ChangeWarEffortPhase2Tier(remainingDays);
```

Two defects stop it:

1. `%` gives the milliseconds left in the current day (0..86 399 999), not the number of days.
2. `m_phase2Tier` starts at 0 and nothing but `ChangeWarEffortPhase2Tier` and the save loader writes
   it; the phase-2 transition does not arm it. `remainingDays < 0` on an unsigned value is never
   true, so the branch is dead.

If the tier were armed, the `%` would make the shrink fire only on the rare tick that lands within a
few milliseconds of a day boundary, and it would then set the tier to that millisecond count.

### Evidence it is a bug

- The local is called `remainingDays`, is compared with a tier in 0..5, and is passed to
  `ChangeWarEffortPhase2Tier(uint32 remainingDays)`, which despawns props whose `resourceTier`
  exceeds it. `AhnQirajData::GetDaysRemaining` divides the same timer by the same day.
- A server restarted during phase 2 runs `SpawnWarEffortGos` with the stored tier 0 and shows only
  the tier-0 props, while one that kept running still shows all of them: the tier is plainly meant
  to start at the top.

### Fixed here

`AhnQiraj::transition` arms the tier at 5 on entering the transport phase, and
`AhnQiraj::tick_phase2_caravan` divides the timer by a day. The test
`the_transport_caravan_sheds_one_tier_per_elapsed_day` pins it.

---

## U122 — Stratholme's entrance invaders rush a point in the sky

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stratholme/stratholme.h`
**Symbols:** `scourgeInvaders` (:184-193, third row), used by `instance_stratholme::DoSpawnScourgeInvaders`
**Severity:** the Scourge wave released when the Scarlet Bastion entrance falls is sent towards a
point 180 yd above the walkway.

### What happens

The rush target for the entrance wave is

```cpp
{3642.50f, -3106.24f, 314.18f, 0.5210f},
```

`DoSpawnScourgeInvaders` takes a random point within 6 yd of it and `MovePoint`s each skeleton
there. Every other row of the table, and both of its neighbours on this walkway (the entrance at
z 134.78 and the Inner Bastion at z 135.00), sits at ground height near 134-135. 314.18 is 134.18
with two digits swapped. Whether the skeletons reach the walkway at all depends on how far the
height lookup in `GetRandomPoint` happens to search down from 314 yd.

### Fixed here

The port's `SCOURGE_INVADERS` table reads z 134.18. The test
`the_entrance_invaders_rush_a_point_on_the_ground` pins it.

---

## U123 — random ground points due north or south of the origin are always rejected

**Files:** `src/game/Maps/Map.cpp`
**Symbols:** `Map::GetReachableRandomPointOnGround` (:2846-2885)
**Severity:** random ground movement (wander, flee, scripted random points) is biased towards
east/west legs; a draw near the origin's own X is thrown away as too steep on flat ground.

### What happens

The slope gate builds a right triangle from the horizontal and vertical deltas, but measures the
horizontal leg with the X delta alone:

```cpp
float ab = fabs(x - i_x);
float ac = fabs(z - i_z);
...
if (ab > 0.0f)
{
    float slope = atan(ac / ab);
    if (slope < MAX_SLOPE_IN_RADIAN)
        return true;
}
```

A candidate on the origin's own X has `ab == 0` and is rejected outright; a candidate nearly due
north or south has a tiny `ab`, so any height difference reads as a cliff.

### Evidence it is a bug

- The comment diagram above the gate draws the horizontal leg between the two points, i.e. their
  2-D distance. Nothing about a slope depends on the compass direction of the step.

### Fixed here

`LosView::reachable_random_point_on_ground` takes `ab` as the 2-D distance. The test
`ground_random_point_accepts_a_due_north_candidate` pins it.

---

## U124 — an exactly-lethal blow slips past a surrender check

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`,
`src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/wetlands.cpp`
**Symbols:** `npc_private_hendelAI::DamageTaken` (:546-548),
`npc_tapoke_slim_jahnAI::DamageTaken` (wetlands.cpp:141)
**Severity:** Private Hendel dies instead of surrendering when a hit lands exactly on his remaining
health, and the quest *The Missing Diplomat* (part 16) cannot be completed until he respawns. Tapoke
"Slim" Jahn has the same test, so the same blow kills him and fails *The Missing Diplomat* (part 11,
quest 1249) for that spawn.
**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/dustwallow_marsh.cpp`,
`src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/wetlands.cpp`
**Symbols:** `npc_private_hendelAI::DamageTaken` (:546-548), `npc_tapoke_slim_jahnAI::DamageTaken`
(:141)
**Severity:** Private Hendel and Tapoke "Slim" Jahn die instead of surrendering when a hit lands
exactly on their remaining health, and the quest *The Missing Diplomat* (part 16 for Hendel, part 11
for Slim) cannot be completed until they respawn.

### What happens

```cpp
if (damage > m_creature->GetHealth() || m_creature->GetHealthPercent() < 20.0f)
```

Slim's is `GetHealthPercent() < 20.0f || damage > m_creature->GetHealth()`, the same arm in the
other order.

The lethality arm is meant to catch the blow that would kill him. `Unit::DealDamage` kills on
`health <= damage` (Unit.cpp:1009), so a blow equal to his remaining health is lethal, but the strict
`>` lets it through: above 20% health that blow kills him.

### Evidence it is a bug

- The arm exists only to stop a killing blow; the kill test it guards against is `<=`.
- Sibling scripts written the same way avoid it by accident (`(health - damage) * 100 / max < 15`
  catches `damage == health`), while `shadowfang_keep.cpp:595` writes `damage >= GetHealth()`.

### Fixed here

`hendel_surrenders` and `slim_yields` use `damage >= health`. The tests
`hendel_yields_to_an_exactly_lethal_blow_from_high_health` and
`slim_surrenders_below_a_fifth_or_on_a_lethal_blow` pin it.

---

## U125 — A pushed-back ground object drops its units instead of delaying their auras

**Files:** `src/game/Entities/DynamicObject.cpp`
**Symbols:** `DynamicObject::Delay` (:159-195), reached from `Spell::DelayedChannel` (Spell.cpp
:6875-6880)
**Severity:** every pushback of a channeled ground spell (Blizzard, Rain of Fire, Volley,
Hurricane) strips the field's aura off every unit standing in it and rebuilds it on the next update:
the periodic clock restarts, the entry engagement (`CasterHitTargetWithSpell`) fires again, and a
one-slot field's holders are never shortened by the pushback at all.

### What happens

`Spell::DelayedChannel` calls `Delay(delaytime)` on the caster's object for each effect slot. For
each affected unit, `Delay` looks for a persistent-area aura on the unit's holder at a LATER slot
than its own:

```cpp
bool foundAura = false;
for (int32 i = m_effIndex + 1; i < MAX_EFFECT_INDEX; ++i)
{
    if ((holder->GetSpellProto()->Effect[i] == SPELL_EFFECT_PERSISTENT_AREA_AURA || ...) && holder->m_auras[i])
    { foundAura = true; break; }
}

if (!foundAura)
{
    m_affected.erase(iter++);
    continue;
}

target->DelaySpellAuraHolder(m_spellId, delaytime, GetCasterGuid());
```

The object of the last persistent slot — the ONLY slot of Blizzard, Rain of Fire and Volley — never
finds one, so it erases every unit from `m_affected` and delays nothing. On the unit's next update
`PersistentAreaAura::Update` finds no object affecting it (`GetDynObject(id, effIndex, target)`
requires `IsAffecting`) and removes the aura; the object's next visit then treats the unit as a new
arrival and builds the aura afresh.

### Evidence it is a bug

- The loop's evident purpose is to delay the holder the objects SHARE exactly once: an earlier
  slot's object delays it when a later slot's aura is on it, so the later object need not. Erasing
  the units from the last object is not part of that; it turns a shortening into a remove-and-rebuild.
- A one-slot field is the common case, and for it the holder is never delayed by `Delay` at all — the
  only shortening it gets is the rebuild taking the object's reduced `GetDuration()`, at the cost of a
  restarted tick clock and a second `CasterHitTargetWithSpell`.
- Nothing about a pushback should re-engage a unit or reset a damage-over-time clock; outside
  `Delay`, a unit leaves `m_affected` only by walking out of the radius.

### Fixed here

`MapState::delay_persistent_areas` shortens each slot's object by the pushback, shortens every
affected unit's shared holder once (whichever objects affect it), lets go only of units that no
longer hold the holder, and keeps the rest affected. The test
`a_pushed_back_channel_shortens_its_ground_objects_and_their_holder_once` pins it.

---

## U126 — Coarse Weightstone is handed out under Rough Weightstone's item id

**Files:** `src/modules/PlayerBots/playerbot/PlayerbotFactory.h`
**Symbols:** `CONSUM_ID_COARSE_WEIGHTSTONE` (:142), `PlayerbotFactory::AddConsumables`
**Severity:** every level 5–14 warrior, paladin and hunter bot gets a second stack of the level-1
Rough Weightstone instead of the Coarse Weightstone its level calls for.

### What happens

```cpp
CONSUM_ID_ROUGH_WEIGHTSTONE  = 3239,
CONSUM_ID_COARSE_WEIGHTSTONE = 3239,   // Coarse Weightstone is item 3240
```

`AddConsumables` hands the "coarse" tier (levels 5–14) `CONSUM_ID_COARSE_WEIGHTSTONE`, which is the
Rough Weightstone's id. Item 3240 is Coarse Weightstone (required level 5) in the 1.12 item table; 3239
is Rough Weightstone (required level 1).

### Fixed here

`crates/playerbot/src/factory/consumables.rs` `COARSE_WEIGHTSTONE` is `ItemId(3240)`. The test
`a_level_ten_melee_bot_gets_the_coarse_weightstone` pins it.

---

## U127 — A bot in a battleground is logged out or evicted mid-match

**Files:** `src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp`,
`src/modules/PlayerBots/playerbot/PlayerbotLoginMgr.cpp`
**Symbols:** `RandomPlayerbotMgr::ProcessBot(uint32)` (the logout path),
`PlayerBotLoginMgr` (population-pressure eviction)
**Severity:** a random bot fighting in a battleground is logged out by its in-world timer, or picked
to make room for another bot, in the middle of the match — emptying its side of the fight — and,
because the battleground holds a logged-out participant's slot for `MAX_OFFLINE_TIME` before
flagging them, it comes back with the deserter debuff and is locked out of the queues it exists to
fill.

### What happens

The teleport / randomize path of `RandomPlayerbotMgr::ProcessBot(Player*)` skips a bot in a
battleground (`if (player->InBattleGround()) return false;`), but the logout path,
`ProcessBot(uint32)`, has no such guard — its only concession is a two-minute delay for a grouped
bot, itself skipped when `botsAllowedInWorld` is false, i.e. exactly the mass-drain case.
`PlayerbotLoginMgr.cpp` has no battleground reference at all, so its spare-room eviction can choose
a bot that is mid-match.

### Fixed here

`random_mgr/process.rs` `step_bot_lifecycle` skips a bot in a battleground (the exemption lapses the
moment the match ends), and `login/manager.rs` evicts a bot that is not in a match instead. The tests
in `random_mgr/process.rs` and `population_pressure_evicts_a_bot_outside_the_battleground_instead`
pin them.

---

## U128 — A refused logout leaves the countdown's stun in place

**Files:** `src/game/Entities/MiscHandler.cpp`
**Symbols:** `WorldSession::HandleLogoutRequestOpcode` (:286-289)
**Severity:** a player who starts an ordinary logout and is then refused stays sat, rooted and
stunned with no countdown left to end it.

### What happens

An ordinary logout calls `LogoutRequest(time(nullptr))` and `SetStunnedByLogout(true)`: the player
sits, is rooted, and carries `UNIT_STAT_LOGOUT_TIMER`. If the player is pulled into combat during
the 20 seconds and presses logout again, the `cantLogout` arm runs:

```cpp
if (cantLogout)
{
    LogoutRequest(0);
}
```

`LogoutRequest(0)` disarms the countdown, so the logout never happens, but nothing undoes
`SetStunnedByLogout(true)`. The player stays stunned in combat until the client happens to send
`CMSG_LOGOUT_CANCEL`.

### Evidence it is a bug

- The sit/root exists only for the countdown. `HandleLogoutCancelOpcode`, the other path that
  disarms the countdown, pairs `LogoutRequest(0)` with `SetStunnedByLogout(false)` ("Undo flags and
  states set by logout").

### Fixed here

`LogoutState::request` reports `Denied { release_stun: true }` when the refusal disarmed a running
countdown, and the session lifts the logout stun as the cancel handler does. The test
`a_refused_request_releases_the_stun_of_the_countdown_it_disarms` pins it.

---

## U129 — A full vendor list counts as empty

**Files:** `src/game/Entities/Creature.h`, `src/game/Globals/ObjectMgr.cpp`
**Symbols:** `VendorItemData::GetItemCount` (Creature.h:457), `ObjectMgr::IsVendorItemValid`
(:9605-9608)
**Severity:** `.npc additem` stops refusing once a vendor's list reaches 256 rows, so the list
grows without bound.

### What happens

```cpp
uint8 GetItemCount() const { return m_items.size(); }
...
uint32 countItems = vItems ? vItems->GetItemCount() : 0;
countItems += tItems ? tItems->GetItemCount() : 0;
if (countItems > std::numeric_limits<uint8>::max())
```

`GetItemCount` narrows the list size to a byte. A list of 256 rows reports 0, so the "too many
items" gate passes and the GM can keep adding rows, each one wrapping the count again.

### Evidence it is a bug

- The gate's whole purpose is to cap the combined list; it can only work on the real size.
- `countItems` is already a `uint32` and is compared against 255, so the byte return is the only
  thing that defeats it.

### Fixed here

`NpcStore::vendor_item_counts` returns the lists' real lengths. The test
`a_full_vendor_list_counts_every_row` pins it.

---

## U130 — The camp's minion budget only counts minions touching the crystal

**Files:** `src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
**Symbols:** `HasMinion` (:224-237), `NecroticShard::SpellHit` (:778)
**Severity:** a Scourge Invasion camp whose minions have walked off the crystal keeps throwing
new ones; the finder-count budget almost never applies.

### What happens

```cpp
uint32 HasMinion(Creature* summoner, float /*range*/)
{
    ...
    GetCreatureListWithEntryInGrid(minionList, summoner, { ... }, ATTACK_DISTANCE);
```

The wave gate asks `if (m_finders < HasMinion(m_creature, 60.0f)) return;` — stop while the camp's
live minions outnumber its minion finders, which stand up to 60 yards out. `HasMinion` discards the
range and always scans 5 yards, so only minions standing on the crystal count.

### Evidence it is a bug

- The call site passes `60.0f`, the same radius `GetFindersAmount` counts the finders in; the
  budget compares the two counts, so both must cover the camp.
- The second call site, `HasMinion(pFinder, ATTACK_DISTANCE)`, passes the 5 yards explicitly — it
  only works by accident.

### Fixed here

`NecroticShardAi`'s wave counts live minions within the 60 yards the call site names
(`MINION_CAMP_RANGE`). The test `a_camp_counts_its_minions_across_the_whole_camp` pins it.

---

## U131 — A wading player is treated as swimming for a random point

**Files:** `src/game/Maps/Map.cpp`
**Symbols:** `Map::GetReachableRandomPosition` (:2893-2935)
**Severity:** for a player standing in shallow water the random-point search always fails;
`.mmap testheight` reports no points there.

### What happens

```cpp
bool isFlying;
bool isSwimming = true;
switch (unit->GetTypeId())
{
    case TYPEID_PLAYER:
        isFlying = static_cast<Player*>(unit)->IsFlying();
        break;
    case TYPEID_UNIT:
        isFlying = static_cast<Creature*>(unit)->IsFlying();
        isSwimming = static_cast<Creature*>(unit)->IsSwimming();
        break;
```

The player arm never assigns `isSwimming`, so a player whose liquid status is `LIQUID_MAP_IN_WATER`
(feet below the surface, which includes wading through a puddle) takes `GetRandomPointUnderWater`.
In shallow water that function finds no room under `level - 2` and returns false, where the ground
branch would have found a point.

### Evidence it is a bug

- `Player::IsSwimming()` exists with the same body as the creature's (`MOVEFLAG_SWIMMING`,
  Player.h:2039); only the call is missing from the player arm.

### Fixed here

`nav::RandomMover::is_swimming` is documented as the mover's own `MOVEFLAG_SWIMMING` for players and
creatures alike, so a player caller passes its real flag. The test
`underwater_random_point_needs_a_water_column` pins that a wading mover finds a ground point in the
puddle where a swimming one does not.

---

## U132 — `.list auras` with a non-numeric filter reads an uninitialised id

**Files:** `src/game/Chat/Level3.cpp`
**Symbols:** `ChatHandler::HandleListAurasCommand` (:4273-4280)
**Severity:** undefined behaviour on a GM typo; in practice a random filter or a spurious "Need to
use aura name id below" refusal.

### What happens

```cpp
uint32 auraNameId;
ExtractOptUInt32(&args, auraNameId, 0);
```

`ExtractOptUInt32` writes the default only when no argument is given. With a non-numeric argument
it returns false and leaves `auraNameId` untouched, the return value is ignored, and the command
goes on to read the uninitialised local.

### Evidence it is a bug

- `ExtractOptUInt32` leaves the value unmodified on failure by contract, which is why callers such
  as the `.server shutdown` exit code (:4624) and `.auction` buyout (:4038) check its return value
  (`if (!ExtractOptUInt32(...)) return false;`).

### Fixed here

The parser takes the no-argument value, 0 ("list every aura"), for a non-numeric filter. The test
`list_parses_its_six_leaves_with_upstream_argument_shapes` pins `list auras junk`.

---

## U133 — `.list item` prints an unpassed guild count

**Files:** `src/game/Chat/Level3.cpp`, `sql/base/mangos.sql`
**Symbols:** `ChatHandler::HandleListItemCommand` (:1917), `mangos_string` 438
**Severity:** the summary line's last number is read past the end of the argument list.

### What happens

`mangos_string` 438 is `'n %u: %u ( inventory %u mail %u auction %u guild %u)'` — six `%u`, the
last one added for the guild bank in a later expansion. `HandleListItemCommand` passes five values,
so `PSendSysMessage` formats the sixth from whatever follows them.

### Evidence it is a bug

- Reading a missing variadic argument is undefined behaviour; the output varies between calls.

### Fixed here

`list_item_summary` prints `guild 0`; classic has no guild bank. The test
`the_list_item_summary_counts_no_guild_bank` pins it.

---

## U134 — `.cooldown list` drops the hours of a long cooldown

**Files:** `src/game/Entities/Object.cpp`
**Symbols:** `ConvertMillisecondToStr` (:2813-2819)
**Severity:** a cooldown of an hour or more is shown as the minutes past the last full hour; a
Hearthstone with 60 minutes left reads `0m 0s 0ms`.

### What happens

```cpp
std::chrono::minutes mm = std::chrono::duration_cast<std::chrono::minutes>(duration % std::chrono::hours(1));
...
durationStr << mm.count() << "m " << ss.count() << "s " << msec.count() << "ms";
```

The minutes are taken modulo an hour, but no hour field is printed, so the hours are lost.

### Evidence it is a bug

- The modulo exists to carry the remainder into a larger unit that the line then never prints.

### Fixed here

`cooldown_state::duration_str` leads with `<h>h` once a cooldown reaches an hour; shorter cooldowns
read exactly as upstream's. The test `a_cooldown_readout_keeps_its_hours` pins it.

---

## U135 — Warsong Gulch never pays its map-completion honor

**Files:** `src/game/BattleGround/BattleGroundWS.cpp`, `src/game/BattleGround/BattleGroundWS.h`
**Symbols:** `BattleGroundWS::Reset` (:529-530), `BattleGroundWS::EndBattleGround` (:539-545),
`BG_WS_NORMAL_MAP_COMPLETE_KILLS` / `BG_WS_WEEKEND_MAP_COMPLETE_KILLS` (BattleGroundWS.h:40-41)
**Severity:** every Warsong Gulch match ends without the map-completion bonus honor — two kills'
worth to each team, four on the Call to Arms weekend.

### What happens

`Reset` sets both bonuses:

```cpp
m_honorWinKills = (isBgWeekend) ? BG_WS_WEEKEND_WIN_KILLS : BG_WS_NORMAL_WIN_KILLS;
m_honorEndKills = (isBgWeekend) ? BG_WS_WEEKEND_MAP_COMPLETE_KILLS : BG_WS_NORMAL_MAP_COMPLETE_KILLS;
```

`EndBattleGround` pays only the first:

```cpp
RewardHonorToTeam(GetBonusHonorFromKill(m_honorWinKills), winner);
```

`m_honorEndKills` is never read anywhere in the tree.

### Evidence it is a bug

- The value is computed per match, with its own weekend variant, and then discarded.
- `BattleGroundAB::EndBattleGround` pays the same kind of bonus to both teams ("complete map_end
  rewards (even if no team wins)"), and `BattleGroundAV::EndBattleGround` pays `m_honorMapComplete`.

### Fixed here

`BgShared::wsg_reward_map_complete` pays both teams `wsg_map_complete_kills` at the end of every
match, after the winners' bonus. The test
`a_finished_warsong_gulch_pays_both_teams_the_map_completion_bonus` pins it.

---

## U136 — A Twisting Nether proc beats a Soulstone

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::GetResurrectionSpellId` (:18746-18784)
**Severity:** A soulstoned warlock wearing the Nemesis eight-piece loses the Soulstone's
resurrection to the 10% Twisting Nether proc, and the Soulstone, which does not survive the death,
is wasted.

### What happens

```cpp
// Soulstone Resurrection                           // prio: 3 (max, non death persistent)
if (prio < 2 && dummyAura->GetSpellProto()->SpellVisual == 99 && ...SpellIconID == 92) { ...; prio = 3; }
// Twisting Nether                                  // prio: 2 (max)
else if (dummyAura->GetId() == 23701 && roll_chance_i(10)) { prio = 2; spell_id = 23700; }
```

The walk over the dummy auras ranks the Soulstone 3 and Twisting Nether 2, but the guards do not
follow the ranks. When Twisting Nether is walked first and procs, `prio` becomes 2 and the
Soulstone's `prio < 2` guard skips it. When the Soulstone is walked first, `prio` becomes 3, and the
unguarded Twisting Nether arm then overwrites it on its roll. Either way every Twisting Nether proc
wins.

### Evidence it is a bug

- The comments name the Soulstone the maximum priority, and the Reincarnation arm below uses the
  matching guard (`prio < 1` for priority 1).
- The Soulstone is the one resurrection that is lost if unused ("non death persistent"); the set
  bonus is there for the next death.

### Fixed here

`MapState::resurrection_spell_id` guards the Soulstone arm with `prio < 3` and the Twisting Nether
arm with `prio < 2`, so a Soulstone always wins. The test `a_soulstone_outranks_a_twisting_nether_proc`
pins it.

---

## U137 — A spent Lightwell is never locked

**Files:** `src/game/Entities/GameObject.cpp`
**Symbols:** `GameObject::Use` (`GAMEOBJECT_TYPE_SPELLCASTER`, :1911-1920)
**Severity:** Between the use that spends a charged spellcaster's last charge and its next
`GameObject::Update`, the object can still be used, one charge beyond its count.

### What happens

```cpp
onSuccess = [&]()
{
    AddUse();
    // ... Now only doing it on it being consumed to prevent further use.
    if (info->spellcaster.charges > 0 && !GetUseCount())
        SetUInt32Value(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED);
};
```

The lock is meant to close a consumed caster (the Lightwell, 5 charges). It is tested after
`AddUse()`, so `GetUseCount()` is at least 1 and the lock never fires. Only `GameObject::Update`'s
`GO_READY` expiry then retires the object.

### Evidence it is a bug

- The comment says the lock is applied "on it being consumed to prevent further use"; as written it
  is never applied at all.

### Fixed here

`MapState::use_spellcaster` despawns the object in the same call as the use that spends its last
charge, so no further use can reach it. The test
`a_partyonly_spellcaster_serves_only_its_conjurers_group_and_dies_with_its_charges` pins the
despawn.

---

## U138 — A player already over an item's carry limit is told the bags are full

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::_CanStoreItem` (:8853-8864), `Player::_CanTakeMoreSimilarItems` (:8552-8577)
**Severity:** A player holding more copies of a unique item than its `MaxCount` (3,256
(character, entry) pairs on the live snapshot) is refused a further copy with
`EQUIP_ERR_INVENTORY_FULL` instead of `EQUIP_ERR_CANT_CARRY_MORE_OF_THIS`, after a walk over every
slot.

### What happens

`_CanTakeMoreSimilarItems` reports the shortfall as `count + curcount - MaxCount`, which is larger
than `count` once `curcount > MaxCount`. `_CanStoreItem` returns early only on `count ==
no_similar_count`; otherwise it runs `count -= no_similar_count`, which underflows its `uint32`. The
placement walk then fails to place the huge count and falls out of its trailing
`return EQUIP_ERR_INVENTORY_FULL`.

### Evidence it is a bug

- Not one copy can be stored in either case; the early return exists to answer exactly that with
  `CANT_CARRY_MORE_OF_THIS`.
- The underflow makes `no_space_count` and the walk meaningless.

### Fixed here

`MapState::store_new_item_attempt` refuses with `TOO_MANY` whenever the shortfall is at least the
request. The test `a_grant_to_a_player_already_past_max_count_is_cant_carry_more` pins it.

---

## U139 — A fading Water Walking sinks a ghost

**Files:** `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Aura::HandleAuraWaterWalk` (:1663-1670), `Aura::HandleAuraGhost` (:4401-4425)
**Severity:** A ghost under Water Walking (546) or Levitate (1706) sinks the moment that buff
expires mid-lake; a player under two water-walk auras sinks when the first falls off.

### What happens

`HandleAuraWaterWalk` calls `SetWaterWalk(apply)` unconditionally. On removal it lands the holder
even when the ghost aura or another water-walk aura still wants the state.

### Evidence it is a bug

- `HandleAuraGhost` guards its own toggle with `!HasAuraType(SPELL_AURA_WATER_WALK)` so that it
  does not take the state from a held water-walk aura; the water-walk handler has no matching guard.
- A ghost always water-walks (that is why the ghost handler sets it), whatever buff came and went.

### Fixed here

The `AURA_WATER_WALK` arm of `MapState::aura_side_effects` lands the holder on removal only when no
other water-walk aura and no ghost aura remains. The test
`a_fading_water_walk_keeps_a_ghost_or_a_second_water_walk_afloat` pins it.

---

## U140 — A school immunity drops the flag again when it ends

**Files:** `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Aura::HandleAuraModSchoolImmunity` (:3002-3004)
**Severity:** A battleground flag picked up while a punch-through immunity (Divine Shield, Blessing
of Protection, Ice Block) is up is dropped when the immunity ends.

### What happens

```cpp
// remove all flag auras (they are positive, but they must be removed when you are immune)
if (GetSpellProto()->HasAttribute(SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT))
    target->RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS);
```

The purge has no `apply` test, so it also runs when the immunity is removed.

### Evidence it is a bug

- The comment gives the reason: flag auras "must be removed when you are immune". At removal the
  holder is no longer immune.
- The negative-aura purge directly below it is guarded `Real && apply`, and vmangos guards this
  purge with `apply` too.

### Fixed here

`MapState::handle_school_immunity_side_effects` runs the flag purge on apply only. The test
`a_school_immunity_ending_does_not_drop_the_flag` pins it.

---

## U141 — The first of two banishes to fall ends the isolation

**Files:** `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Aura::HandleAuraModSchoolImmunity` (:3030-3036)
**Severity:** A unit held by two banishes has its area auras reach others again as soon as the first
banish falls, while the second still holds it.

### What happens

```cpp
if (Real && GetSpellProto()->Mechanic == MECHANIC_BANISH)
{
    if (apply)
        target->addUnitState(UNIT_STAT_ISOLATED);
    else
        target->clearUnitState(UNIT_STAT_ISOLATED);
}
```

`UNIT_STAT_ISOLATED` is a single bit, not a count, so removing any banish clears it.

### Evidence it is a bug

- The bit stands for "banished". The unit is still banished while any banish holds it.
- The `UNIT_FLAG_IMMUNE` bit in the same handler is cleared only once no school immunity remains;
  the isolation has no such check.

### Fixed here

`MapState::handle_school_immunity_side_effects` clears the isolation only when no banish
school-immunity aura is left on the unit. The test `a_unit_stays_isolated_while_any_banish_holds_it`
pins it.

---

## U142 — An untapped creature in combat is grey to everyone

**Files:** `src/game/Entities/Object.cpp`, `src/game/Entities/Creature.cpp`
**Symbols:** `Object::BuildValuesUpdate` (`UNIT_DYNAMIC_FLAGS`, :572-587), `Creature::IsTappedBy`
(:2868-2886)
**Severity:** A creature fighting an NPC (a guard, an escort, a summoned defender), or killed by one,
is shown tapped (grey) to every player, although no player holds its tap and any player may still
tag it.

### What happens

While the creature is in combat or dead, the per-observer block sets `UNIT_DYNFLAG_TAPPED` for every
observer for whom `IsTappedBy(target)` is false. `IsTappedBy` returns false for everyone when there
is no loot recipient, so the untapped creature goes out grey to the whole zone.

### Evidence it is a bug

- The flag means "tapped by someone else". With no loot recipient, nobody holds the tap.
- vmangos tests `HasLootRecipient()` first and clears the flag when there is none.

### Fixed here

`MapState::tap_view` sets the tint only when another player's party holds the tap
(`MapState::tapped_by_other`). The test `an_untapped_creature_is_grey_to_nobody` pins it.

---

## U143 — A swallowed raider never gets Digestive Acid

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/boss_cthun.cpp`
**Symbols:** `CThunMouthTentacle` (:737-751), `AreaTrigger_at_stomach_cthun` (`AREATRIGGER_STOMACH_3`,
:581-591), `DigestiveAcidPeriodic` (:753-767); spell_template rows 26220 and 26479
**Severity:** A raider C'Thun swallows lands in the stomach without the Digestive Acid DoT, so the
stomach never hurts, and the area trigger at C'Thun's foot, which only acts on a player carrying the
acid, never finishes the eject.

### What happens

The Mouth Tentacle's ride ending casts Digestive Acid Teleport (26220). Its effect 0 teleports the
raider to the stomach. Its effect 1 triggers 26479 "Digestive Acid", a `SPELL_EFFECT_SCRIPT_EFFECT`.
No script, `dbscripts_on_spell` row or core handler exists for 26479, so nothing happens. Nothing else
in the core or the scripts casts 26476 on a raider entering the stomach. `DigestiveAcidPeriodic` only
re-applies an acid that is already ticking, and the enum's own comment says the acid "should be
handled by the map".

### Evidence it is a bug

- 26479 is named "Digestive Acid" and is triggered by the stomach teleport itself. Its only plausible
  job is to start the acid on the raider who arrives.
- `AREATRIGGER_STOMACH_3` returns early for a player without `SPELL_DIGESTIVE_ACID`. Without the acid,
  the eject (`SPELL_EXIT_STOMACH_EFFECT`, whose `ExitStomach` arm strips the acid) never runs.

### Fixed here

`DigestiveAcidEnter` (bound to 26479) makes its caster, the raider who just landed in the stomach,
cast 26476 on themselves. `DigestiveAcidPeriodic` then stacks it on every tick. The test
`landing_in_the_stomach_starts_the_digestive_acid` pins it.

---

## U144 — A refused aura still strips the auras it would have replaced

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::RemoveNoStackAurasDueToAuraHolder` (:5023-5049)
**Severity:** A downrank (or any weaker conflicting aura) that is refused can still remove the
target's other conflicting auras first, so the target loses buffs and gains nothing.

### What happens

The function walks the target's holders in spell-id order. For each conflicting holder it first
asks whether the existing holder is stronger (`IsSimilarExistingAuraStronger`, or a higher rank)
and returns `false` if so; otherwise it removes that holder at once and walks on. Holders met
before the stronger one are therefore already gone when the incoming aura is refused.

### Evidence it is a bug

- The return value means "do not apply"; the incoming aura never lands, so nothing replaces what
  was removed.
- What is lost depends on spell-id order, not on any rule: the same cast keeps or strips a buff
  depending on whether its id sorts before or after the blocking aura.

### Fixed here

`no_stack_removals` returns a refusal with no removals (`NoStackOutcome::refused`). The test
`a_refused_holder_removes_none_of_the_holders_it_would_displace` pins it.

---

## U145 — A zero-strength aura outranks a real reduction

**Files:** `src/game/Spells/SpellMgr.h`
**Symbols:** `IsSimilarExistingAuraStronger` (both overloads, :1589-1595 and :1626-1632)
**Severity:** A similar existing aura with amount 0 (an effect slot with no live aura reads 0)
refuses a real reduction of the same kind, and a 0-amount newcomer replaces a real one.

### What happens

```cpp
if (value < 0 && value2 < 0)
{
    value = abs(value);
    value2 = abs(value2);
}
if (value2 > value)
    return true;
```

Magnitudes are compared only when both amounts are strictly negative. With an existing 0 and an
incoming -30, `0 > -30` holds and the -30 reduction is refused. With an existing -30 and an
incoming 0, `-30 > 0` fails and the -30 is removed for the 0.

### Evidence it is a bug

- `IsSimilarAuraEffect` already requires both effects to have the same positivity, so a pair of
  negative effects is being compared; 0 is the weakest reduction, not a strong buff.
- The code reads 0 for a slot with no aura (`aura1 ? ... : 0`), so "no effect at all" wins the
  comparison.

### Fixed here

`similar_existing_stronger` compares magnitudes when neither amount is positive (`<= 0`). The test
`a_zero_existing_effect_does_not_outrank_a_negative_incoming_one` pins it.

---

## U146 — Enrage cancels a pending auto-attack

**Files:** `src/game/Spells/SpellAuras.cpp`, `src/game/Entities/Unit.cpp`,
`src/game/Combat/CombatManager.cpp`
**Symbols:** `Aura::HandleInterruptRegen` (:5114-5123), `Unit::SetInDummyCombatState` (:7898-7907),
`CombatManager::Update` (:88-101)
**Severity:** A druid who starts auto-attack on a target and presses Enrage (5229) before anyone
holds a hostile reference to him has his auto-attack stopped.

### What happens

`HandleInterruptRegen` calls `SetInDummyCombatState(true)` for 5229 and 29131, which sets
`m_dummyCombatState` and enters combat. Nothing ever reads `m_dummyCombatState`. Within the same
update, `CombatManager::Update` finds a player-controlled unit with no combat timer, no forced
combat and an empty hostile-reference list, and runs `HandleExitCombat` → `CombatStop` →
`AttackStop`, which cancels the auto-attack.

### Evidence it is a bug

- `m_dummyCombatState` is declared "Used to keep combat state during some aura" and is written in
  two places and read in none, so the state it was meant to hold is dropped at once.
- The only visible effect of pressing Enrage on the combat state is the cancelled swing, which
  nothing about a rage-generation buff asks for.

### Fixed here

Enrage carries no combat arm in the port, so the swing is never touched. The test
`enrage_carries_no_forced_combat_script` pins it.

---

## U147 — A participant who leaves the roster while offline stalls the offline queue

**Files:** `src/game/BattleGround/BattleGround.cpp`
**Symbols:** `BattleGround::Update` (:292-307)
**Severity:** Once the head of `m_offlineQueue` names a guid no longer in `m_players`, no later
logged-out participant is ever removed from the match or given the deserter flag.

### What happens

`Update` looks only at the front of `m_offlineQueue`, and pops it only inside the
`itr != m_players.end()` branch, after the player has been removed. A guid that left `m_players` by
any other path (`RemovePlayerAtLeave` from elsewhere) stays at the front for good; every entry
behind it is never examined.

### Evidence it is a bug

- The block's own comment is "remove offline players from bg after 5 minutes"; the players behind
  the stale head keep their slots indefinitely.
- `EventPlayerLoggedIn` erases its guid from anywhere in the queue, so the queue is not meant to be
  a strict head-only structure.

### Fixed here

`bg::drain_expired_offline_holds` drains every due hold in one pass, so there is no head to stall.
The test `a_participant_offline_past_five_minutes_is_removed_and_flagged` pins it.

---

## U148 — An elemental swing's resist-to-miss conversion drops the fraction

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::CalculateEffectiveMissChance` (:3810-3820)
**Severity:** An elemental-school creature's white swing gains up to 0.99 points less miss chance
from the victim's resistance than the partial-resist table gives.

### What happens

```cpp
chance += float(chances.at(SPELL_PARTIAL_RESIST_PCT_100) / 100);
```

The table entries are `uint32` hundredths of a percent, so `/ 100` is an integer division and the
fraction is gone before the cast: a column of 550 adds 5.0, not 5.5.

### Evidence it is a bug

- The other reader of the same column, `Unit::CalculateSpellResistChance` (:4022), writes
  `float(...) * 0.01f` and keeps the fraction.
- The table stores hundredths precisely so that fractions of a percent survive.

### Fixed here

`combat::elemental_miss_conversion` divides as a float. The test
`an_elemental_white_swing_converts_full_resists_into_extra_misses` pins it.

---

## U149 — A negative durability percent skips its guard on the all-items path

**Files:** `src/game/Spells/SpellEffects.cpp`, `src/game/Entities/Player.cpp`
**Symbols:** `Spell::EffectDurabilityDamagePCT` (:5235-5258), `Player::DurabilityLoss`
**Severity:** No 1.12 spell carries a negative base on effect 115, so nothing reaches it today; a
custom or future row would hit undefined behaviour.

### What happens

The per-slot arm returns on `damage <= 0`, but the `slot < 0` arm (every worn or every carried
item) returns before that guard and passes a negative percent to `DurabilityLossAll`. Inside
`DurabilityLoss`, `uint32(pMaxDurability * percent)` converts a negative double to `uint32`, which
is undefined behaviour.

### Evidence it is a bug

- The guard exists for exactly this input on the other arm; the order of the two arms decides
  whether it applies.
- A negative-to-unsigned float conversion has no defined result in C++.

### Fixed here

`MapState::effect_durability_damage_pct` takes the percent floored at 0 (`spells::effect_count`)
and rejects 0 before branching, so both arms are guarded.

---

## U150 — A mode-1 missing-buff row never buffs its own caster

**Files:** `src/game/AI/EventAI/CreatureEventAI.cpp`, `src/game/AI/BaseAI/UnitAI.h`
**Symbols:** `CreatureEventAI::CheckEvent` (`EVENT_T_FRIENDLY_MISSING_BUFF`, :423-424),
`UnitAI::DoFindFriendlyMissingBuff(float, uint32, bool, bool self = true, uint32 spawnGroupId = 0)`
**Severity:** No 1.12 `creature_ai_scripts` row uses mode 1 today. Such a row would never pick the
caster itself as its buff target, and its `0x4` spawn-group restriction would do nothing.

### What happens

```cpp
else if ((event.friendly_buff.flags & 0x1) != 0)
    pList = DoFindFriendlyMissingBuff((float)event.friendly_buff.radius, event.friendly_buff.spellId, m_creature->IsInCombat(), spawnGroupId);
```

The call passes four arguments, so `spawnGroupId` lands in `bool self` and the real
`spawnGroupId` parameter takes its default of 0. Without the `0x4` flag `spawnGroupId` is 0, so
`self` is false and the caster is erased from the list; with it, `self` is true but no group filter
is applied.

### Evidence it is a bug

- The other two modes call the five-argument form, `(..., inCombat, true, spawnGroupId)`.
- Mode 1 means "in and out of combat"; nothing about it should change whether the caster counts.

### Fixed here

The `EVENT_T_FRIENDLY_MISSING_BUFF` arm of `MapState`'s EventAI check keeps `self = true` on every
mode. The test `missing_buff_gates_the_friend_on_combat_only_in_mode_zero_and_admits_the_creature`
pins the self-target on the shared path.

---

## U151 — The Venture Co. counters answer every rogue strike

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/the_barrens.cpp`
**Symbols:** `npc_gallywixAI::DamageTaken` (:692-696), `npc_venture_co_lookoutAI::DamageTaken`
(:713-717)
**Severity:** Grand Foreman Puzik Gallywix (7288) casts Decimate, and the Venture Co. Lookouts
(7307) cast Slush, on any rogue melee ability, not only the one each is commented to counter.

### What happens

```cpp
if (spellInfo && spellInfo->SpellFamilyName == SPELLFAMILY_ROGUE && spellInfo->IsFitToFamilyMask(0x0000000000800200)) // on Ambush
...
if (spellInfo && spellInfo->SpellFamilyName == SPELLFAMILY_ROGUE && spellInfo->IsFitToFamilyMask(0x0000000000820000)) // on Eviscerate
```

The masks are Ambush's and Eviscerate's whole `SpellFamilyFlags`. `IsFitToFamilyMask` matches on
any shared bit, and bit `0x800000` is set on every 1.12 rogue melee ability: Ambush, Backstab,
Eviscerate, Hemorrhage and Sinister Strike. So Gallywix Decimates an Eviscerate or a Sinister
Strike, and the Lookout Slushes an Ambush.

### Evidence it is a bug

- The comments name one spell each ("on Ambush", "on Eviscerate").
- `0x200` is set only on Ambush and `0x20000` only on Eviscerate (every rank, live
  `spell_template`); those are the bits that tell the two apart.

### Fixed here

`GallywixAi` and `VentureCoLookoutAi` in `crates/content/src/kalimdor/the_barrens.rs` test `0x200`
and `0x20000`. The test `the_venture_co_counters_answer_only_their_own_rogue_ability` pins it.

---

## U152 — `IS_CHANNELING` reads the casting slot

**Files:** `src/game/Globals/UnitCondition.cpp`
**Symbols:** `UnitConditionEntry` value switch, `IS_CHANNELING` / `IS_CHANNELING_SPELL` (:182-183)
**Severity:** No live `creature_spell_list`, `creature_spell_targeting` or
`pet_autocast_spell_list` row references the six `unit_condition` entries (855, 934, 969, 973,
974, 975) that use these variables, so nothing reaches it today; any row that does would read
"channeling" as "casting".

### What happens

```cpp
case UnitCondition::IS_CASTING: return source->GetCurrentSpell(CURRENT_GENERIC_SPELL) != nullptr;
...
case UnitCondition::IS_CHANNELING: return source->GetCurrentSpell(CURRENT_GENERIC_SPELL) != nullptr;
case UnitCondition::IS_CHANNELING_SPELL: return source->GetCurrentSpell(CURRENT_GENERIC_SPELL) != nullptr/* ... */;
```

A channeled spell is held in `CURRENT_CHANNELED_SPELL`, never in `CURRENT_GENERIC_SPELL`, so
`IS_CHANNELING` is false for a channeling unit and true for one with a cast bar.

### Evidence it is a bug

- The two lines are the `IS_CASTING` pair copied with only the case label changed.
- `Unit` keeps a separate `CURRENT_CHANNELED_SPELL` slot precisely for channels.

### Fixed here

`MapUnitView::is_channeling` reads the unit's live channel. The test
`is_channeling_reads_the_channel_not_the_cast_bar` pins it.

---

## U153 — An ending mount aura dismounts a taxi or command mount

**Files:** `src/game/Entities/Unit.cpp`, `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Unit::Unmount(const Aura* aura)` (:7772-7786), `Aura::HandleAuraMounted` (:1657-1660)
**Severity:** A unit on a taxi or a `.mount` model that also receives a mount aura is put on foot
when that aura ends, although the aura never showed its model.

### What happens

`Unit::Mount` refuses an aura mount while a different (taxi or command) model is up:
`if (!displayid || (IsMounted() && aura && uint32(aura->GetAmount()) != GetMountID())) return false;`.
On removal `HandleAuraMounted` calls `Unmount(this)`, and `Unmount` takes the aura but never reads
it: it zeroes `UNIT_FIELD_MOUNTDISPLAYID` whatever model is up.

### Evidence it is a bug

- `Mount`'s own comment, "Custom mount (non-aura such as taxi or command) overwrites aura mounts",
  is undone by the aura's removal.
- `Unmount` has an `aura` parameter with no use, the counterpart of the check `Mount` makes.

### Fixed here

The `AURA_MOUNTED` removal arm of `MapState::aura_side_effects` leaves a taxi or command model that
is not the aura's own in place. The test `an_ending_mount_aura_leaves_a_command_mount_up` pins it.

---

## U154 — A change to a breath-length aura ends Water Breathing

**Files:** `src/game/Spells/SpellAuras.cpp`
**Symbols:** `Aura::HandleModWaterBreathing` (:1703-1709), `Aura::HandleWaterBreathing` (:1690-1701)
**Severity:** Unobservable on 1.12 data (the only aura-155 carriers are the night elf racial 5227,
applied once at login, and the unused test spell 20624); any other aura-155 applied or removed
while Water Breathing is up would give the player a finite breath bar until the next aura-82
change.

### What happens

`HandleModWaterBreathing` writes `SetWaterBreathingIntervalMultiplier(GetTotalAuraMultiplier(
SPELL_AURA_MOD_WATER_BREATHING))` on every apply and remove without checking for a held
`SPELL_AURA_WATER_BREATHING`, overwriting the 0 (unlimited) that aura 82 set.

### Evidence it is a bug

- `HandleWaterBreathing` itself keeps the multiplier at 0 while any aura 82 remains
  (`apply || HasAuraType(SPELL_AURA_WATER_BREATHING)`); the aura-155 handler skips that test.

### Fixed here

`aura_state::water_breathing_multiplier` recomputes from every held aura, and any aura 82 makes it
0. The test `an_unlimited_breathing_aura_zeroes_the_interval` pins it.

---

## U155 — Mechanic bit shifts have no range guard

**Files:** `src/game/Globals/FlagConvertibleEnum.h`, `src/game/Spells/SpellAuras.cpp`,
`src/game/Entities/Unit.cpp`
**Symbols:** `convertEnumToFlag(T)` (`1 << (item - 1)`), `SpellAuraHolder::HasMechanicMask`
(:5804-5813), the `SPELL_AURA_MECHANIC_IMMUNITY_MASK` tests in `Unit::IsImmuneToSpell` /
`IsImmuneToSpellEffect` (:7378, :7406)
**Severity:** Unobservable on 1.12 data: no mechanic exceeds 31 and no mask reaches bit 31.

### What happens

`convertEnumToFlag` shifts `1 << (item - 1)`. `HasMechanicMask` passes the spell's `Mechanic`
unguarded, which is 0 for most spells, so the shift count is `0xFFFFFFFF`: undefined behaviour,
which x86 masks to bit 31. In the immunity checks a mechanic of 33 or more would alias a low bit
for the same reason.

### Evidence it is a bug

- A shift by the type width or more is undefined in C++.
- The `EffectMechanic` leg of the same `HasMechanicMask` does test `EffectMechanic[i]` for 0 first;
  the spell-wide leg does not.

### Fixed here

`spell_math::holder_has_mechanic_mask` and `spell_math::aura_mechanic_immune` use `checked_sub` /
`checked_shl`, so mechanic 0 or an out-of-range mechanic matches nothing.

---

## U156 — The Naralex outro never reaches its despawn step

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/wailing_caverns/wailing_cavernsScripts.cpp`
**Symbols:** `npc_disciple_of_naralexAI::UpdateEscortAI` (point 70, cases 12-13, :400-424)
**Severity:** After Naralex wakes, the Disciple and Naralex never despawn on the script's cue and
the instance's `DespawnAll` sweep never runs; step 12 instead repeats every 30 seconds.

### What happens

Every step of the last stop ends with `++m_uiSubeventPhase` except case 12, which resumes the
escort, makes both creatures hover and sets `m_uiEventTimer = 30000`. Thirty seconds later case 12
runs again, and so on; case 13 (`ForcedDespawn(1000)` on both, `m_instance->DespawnAll()`) is
unreachable.

### Evidence it is a bug

- Case 13 exists only to be reached from case 12, and nothing else sets the phase to 13.
- Case 12's work (re-arming levitate and the follow) has no reason to repeat.

### Fixed here

`DiscipleOfNaralexAi::run_phase` in `crates/content/src/kalimdor/wailing_caverns.rs` advances to
step 13 after step 12. The test `the_flight_out_advances_to_the_despawn_step` pins it.

---

## U157 — Noxxion's defeat is saved as the spewer's SPECIAL

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/maraudon/instance_maraudon.cpp`
**Symbols:** `instance_maraudon::SetData` (:55-95), the larva spewer's `OnLootStateChange` bridge
(`go_ai_larva_spewer`)
**Severity:** After Noxxion dies, the instance saves his slot as SPECIAL (4) instead of DONE; on
reload `OnObjectCreate`'s `== DONE` checks miss, the larva timer starts again and the spewers stand
intact.

### What happens

`SetData(TYPE_NOXXION, DONE)` stores DONE, then (falling through to the `SPECIAL` arm) calls
`SetLootState(GO_ACTIVATED)` on the larva spewer. That notifies the spewer's GO AI synchronously,
which calls `SetData(TYPE_NOXXION, SPECIAL)` and overwrites the slot with SPECIAL. Back in the outer
call, `if (data == DONE)` saves `m_encounter[0]`, which now reads SPECIAL.

### Evidence it is a bug

- The DONE arm exists to finish the encounter; the spewer's SPECIAL is only meant to stop the
  larvae early ("spewer attacked"), never to replace a kill.
- The value saved is not the value the caller set.

### Fixed here

`InstanceMaraudon` in `crates/content/src/kalimdor/maraudon.rs` destroys the spewers through a
queued `MapEffect` that raises no loot-state notification, so the slot stays DONE. The test
`slaying_noxxion_stops_the_spew_and_destroys_both_spewers` pins it.

---

## U158 — One starter is kept for both Uldaman altars

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/uldaman/instance_uldaman.cpp`
**Symbols:** `instance_uldaman::StartEvent` (:192-206), the keeper wake (:284)
**Severity:** A player who uses the Archaedas altar while the Stone Keepers are waking takes over
the keeper event: each keeper still to wake attacks that player, not the one who started it.

### What happens

`StartEvent` writes `m_playerGuid = pPlayer->GetObjectGuid()` for either altar before it checks
which event was started. The keeper wake reads `m_playerGuid` for every keeper it raises.

### Evidence it is a bug

- The two altars start two independent events; the keeper event's target has nothing to do with
  who touched the Archaedas altar.
- The overwrite happens even when the Archaedas branch changes nothing (its slot already SPECIAL or
  DONE).

### Fixed here

The port's keepers hold the player who started their own event (`crates/content/src/eastern_kingdoms/uldaman.rs`),
so the Archaedas altar cannot retarget them.

---

## U159 — A partial wipe leaves Majordomo unable to submit

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/molten_core/boss_majordomo_executus.cpp`
**Symbols:** `boss_majordomoAI::Reset` (:110-114), `JustSummoned` (`SetRespawnDelay(2 * HOUR)`,
:192), the add-death count against `m_luiMajordomoAddsGUIDs.size()`
**Severity:** A raid that wipes after killing some of Majordomo's eight guards cannot make him
submit on the next pull until the dead guards respawn two hours later and are killed again.

### What happens

`Reset` zeroes `m_addsKilled`. The guards that died stay dead (their respawn delay is two hours),
and the ones that survived come back. Majordomo submits when `m_addsKilled` reaches the size of
his guard list, which still counts all eight, so killing every guard that is standing never gets
there.

### Evidence it is a bug

- The submit condition is "every guard is dead"; after the wipe every guard standing can be dead
  and he still fights on.
- Zeroing the count is only right if the guard set is restored with it, which nothing does.

### Fixed here

`MajordomoAi` in `crates/content/src/eastern_kingdoms/molten_core.rs` sweeps the surviving guards
on a reset before he submits and summons a fresh eight, so the count and the set start over
together. The tests `a_reset_sweeps_leftover_guards_but_never_the_summoned_ragnaros` and
`killing_every_guard_makes_majordomo_submit` pin it.

---

## U160 — An Ossirian wipe never clears his crystals

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/ruins_of_ahnqiraj/ruins_of_ahnqiraj.cpp`
**Symbols:** `instance_ruins_of_ahnqiraj::SetData` (`TYPE_AYAMISS` / `TYPE_OSSIRIAN` arm, :222-237)
**Severity:** After a wipe on Ossirian the crystals his fight bloomed stay up, and the next pull
blooms more beside them.

### What happens

```cpp
case TYPE_OSSIRIAN:
    if (type == FAIL)
    {
        // despawn every stored GO_OSSIRIAN_CRYSTAL but the first
```

The test compares the slot id with `FAIL` (2). In this arm `type` is `TYPE_AYAMISS` (4) or
`TYPE_OSSIRIAN` (5), never 2, so the sweep never runs.

### Evidence it is a bug

- The block only makes sense on a failed attempt, which is `data == FAIL`; its own body keeps the
  first crystal for the next pull.

### Fixed here

`InstanceRuinsOfAhnqiraj::set_data` in `crates/content/src/kalimdor/ruins_of_ahnqiraj.rs` sweeps the
crystals on `TYPE_OSSIRIAN` FAIL. The test `an_ossirian_wipe_sweeps_his_crystals` pins it.

---

## U161 — A raider entering during the hatch summons a second Sapphiron

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/naxxramas.cpp`
**Symbols:** `instance_naxxramas::OnPlayerEnter` (:124-135), the `m_sapphironSpawnTimer` hatch in
`Update`
**Severity:** A player who enters Naxxramas during the 22 seconds between lighting Sapphiron's birth
object and his hatch gets a Sapphiron summoned for them, and the hatch summons another.

### What happens

`OnPlayerEnter` summons Sapphiron when the slot is SPECIAL and none is stored. During the hatch the
slot is SPECIAL and none is stored yet, so it summons one; when `m_sapphironSpawnTimer` runs out,
`Update` summons the second.

### Evidence it is a bug

- The function's own comment: "only used to summon Sapphiron in case of server reload". A running
  hatch is not a reload.

### Fixed here

`InstanceNaxxramas::on_player_enter` in `crates/content/src/eastern_kingdoms/naxxramas.rs` does not
summon while the hatch timer runs. The test
`a_player_entering_mid_hatch_or_with_sapphiron_up_summons_nothing` pins it.

---

## U162 — A reload after a Sapphiron wipe loses Sapphiron

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/naxxramas.cpp`
**Symbols:** `instance_naxxramas::OnPlayerEnter` (:124-135), `Load` (:708-731)
**Severity:** If the instance is saved after a wipe on Sapphiron (any later boss kill saves) and the
server restarts, Sapphiron never returns for the rest of the lockout, and Kel'Thuzad's waterfall
door behind him stays shut.

### What happens

Sapphiron is a temporary summon, not a database spawn, so a reload drops him. `OnPlayerEnter`
brings him back only when his slot is SPECIAL. After a wipe the slot is FAIL, which `Load` keeps,
and the birth object's use answers only NOT_STARTED, so nothing can summon him again.

### Evidence it is a bug

- FAIL is written only by his evade, so a FAIL slot always means he had hatched; the reload
  re-summon exists for exactly that state.

### Fixed here

`InstanceNaxxramas::on_player_enter` re-summons him for a restored FAIL as for SPECIAL. The test
`a_restored_failed_slot_resummons_sapphiron_on_player_enter` pins it.

---

## U163 — Kel'Thuzad's second phase reopens his exit door

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/naxxramas.cpp`
**Symbols:** `instance_naxxramas::SetData` (`TYPE_KELTHUZAD`, :645-647), `BossAI::Aggro`
**Severity:** The exit door that seals when the Kel'Thuzad encounter opens swings open again when
he engages in phase two, so raiders can leave and adds can path out mid-fight.

### What happens

The `TYPE_KELTHUZAD` arm calls `DoUseDoorOrButton(GO_KELTHUZAD_EXIT_DOOR)` on every `SetData`. The
areatrigger sets IN_PROGRESS (door seals); when phase two starts, `BossAI::Aggro` sets IN_PROGRESS
again, and on the already-activated door `DoUseDoorOrButton` runs `ResetDoorOrButton`, opening it.

### Evidence it is a bug

- The door seals the fight; a second IN_PROGRESS is not a change of encounter state.

### Fixed here

`InstanceNaxxramas::set_data` toggles the exit door only when the slot changes. The test
`kelthuzads_phase_two_aggro_keeps_the_exit_door_sealed` pins it.

---

## U164 — A Dawn's Gambit fuse that runs out exactly on a tick never fires

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/scholomance/instance_scholomance.cpp`
**Symbols:** `instance_scholomance::Update` (:429-438)
**Severity:** When an update's elapsed time equals the fuse's remaining time, the Viewing Room never
transforms and the Dawn's Gambit is spent for nothing.

### What happens

```cpp
if (m_uiGambitTransformTimer)
{
    if (m_uiGambitTransformTimer < uiDiff)
        HandleDawnGambitEvent();
    else
        m_uiGambitTransformTimer -= uiDiff;
}
```

With `uiDiff` equal to the remaining time the `else` branch takes the timer to 0, and the outer
`if (m_uiGambitTransformTimer)` is false from then on, so `HandleDawnGambitEvent` is never called.

### Evidence it is a bug

- The usual script timer pattern (`if (timer < diff) … else timer -= diff;`) recovers from an
  exact landing because the 0 left behind is `< diff` on the next update; the outer
  `if (m_uiGambitTransformTimer)` guard, which doubles as the "fuse not lit" test, removes that
  recovery.

### Fixed here

`InstanceScholomance::update` in `crates/content/src/eastern_kingdoms/scholomance.rs` fires on
`remaining <= diff`. The port's map scripts tick at a fixed 500 ms against a 12 000 ms fuse, so the
upstream comparison would strand every gambit; the test
`a_dawn_gambit_fuse_that_runs_out_exactly_on_a_tick_fires` pins it.

---

## U165 — Capping a pet's level down grants it training points

**Files:** `src/game/Entities/Pet.cpp`
**Symbols:** `Pet::GivePetLevel` (:1128-1141), called from `Pet::SynchronizeLevelWithOwner`
(:2197-2217) and the `.pet level` / `.modify level` commands
**Severity:** A hunter pet that is capped down to its owner's level gains `loyalty - 1` training
points instead of losing them; a pet moved several levels at once by a command gains one level's
worth.

### What happens

```cpp
InitStatsForLevel(level);
SetTP(m_TrainingPoints + (GetLoyaltyLevel() - 1));
```

The grant is the same whatever the move: up one level, up ten, or down.

### Evidence it is a bug

- The rest of `Pet` keeps the balance at `level * (loyalty - 1)` less what was spent: a loyalty
  rank gained adds `GetLevel()` (:833) and one lost takes `GetLevel()` away (:788). Per level the
  balance should move by `loyalty - 1` in the direction of the move.

### Fixed here

`MapState::give_pet_level` moves the balance by `(new level - old level) * (loyalty - 1)`. The test
`capping_a_hunter_pet_down_takes_back_its_levels_training_points` pins it.

---

## U166 — A dead looter is refused in silence

**Files:** `src/game/Loot/LootHandler.cpp`
**Symbols:** `WorldSession::HandleLootOpcode` (:97-99)
**Severity:** A player who dies between clicking a corpse and the server reading the click is left
in the loot kneel with no window and no error to release it.

### What happens

```cpp
// Check possible cheat
if (!_player->IsAlive())
    return;
```

Every other refusal in the same ladder (`!IsStandState`, `IsStunned`, out of range) answers with
`SendLootError`, which is the `SMSG_LOOT_RESPONSE` the client waits on after its `CMSG_LOOT`. The
dead arm sends nothing.

### Evidence it is a bug

- The client enters its loot animation when it sends `CMSG_LOOT` and leaves it only on a
  `SMSG_LOOT_RESPONSE`; the sibling refusals exist to deliver exactly that.
- vMaNGOS answers the same check with `SendLootError(guid, LOOT_ERROR_PLAYER_NOT_FOUND)`.

### Fixed here

`loot_corpse` (`crates/world-core/src/world/loot_state.rs`) sends `LOOT_ERROR_PLAYER_NOT_FOUND` to a
dead looter. The test `a_dead_looter_is_refused_with_player_not_found_not_silence` pins it.

---

## U167 — An object off the grid is never removed from the map

**Files:** `src/game/Maps/Map.cpp`
**Symbols:** `Map::Remove<T>` (:1087-1094), `Map::Add(Player*)` (:444-451)
**Severity:** A creature or game object whose position has gone off the cell grid is never taken off
the map: it is not removed from the active list, not cleaned up, not queued in `m_objRemoveList`,
and never deleted. `Map::Add(Player*)` indexes a grid cell outside the grid array.

### What happens

```cpp
CellPair p = MaNGOS::ComputeCellPair(obj->GetPositionX(), obj->GetPositionY());
if (p.x_coord >= TOTAL_NUMBER_OF_CELLS_PER_MAP || p.y_coord >= TOTAL_NUMBER_OF_CELLS_PER_MAP)
{
    sLog.outError("Map::Remove: Object (GUID: %u TypeId:%u) have invalid coordinates ...");
    return;
}
```

The guard is copied from `Map::Add<T>`, where refusing is harmless because the object never
entered. In `Remove` the object is already in the world, so the early return leaks it: the caller
believes it is gone, and it stays in its grid cell with its timers running.

`Map::Add(Player*)` has no guard at all and builds a `Cell` from the out-of-range pair
(`Cell cell(p);`, :451), which indexes past the grid array.

### Evidence it is a bug

- `Remove` exists to unlink an object; the log line marks the branch as "should not happen", and
  returning from it leaves a live object nobody owns.
- The player overload, `Map::Remove(Player*, bool)` (:1033-1061), shows the intended shape: it runs
  `CleanupsBeforeDelete` / `RemoveFromWorld` first, and on invalid coordinates still calls
  `ResetMap` and `DeleteFromWorld` before it returns.
- vMaNGOS has the same guard and the same leak in `Remove<T>`.

### Fixed here

`Map::remove` (`crates/world-core/src/maps.rs`) logs the invalid coordinates and still removes the
object from the border cell `Map::update_position` clamped it into. A player off the grid is
indexed in that clamped border cell instead of out of bounds. The test
`an_object_that_drifts_off_map_is_still_removed` pins the removal.

---

## U168 — A turn-in that reaches the level cap shows no XP and money it never paid

**Files:** `src/game/Entities/Player.cpp`
**Symbols:** `Player::RewardQuest` (:12660-12688), `Player::SendQuestReward` (:13987-13996)
**Severity:** A player one level below the cap whose turn-in experience carries them to the cap sees
"0 experience" and a max-level money bonus on the quest-complete panel. The experience was granted
and the bonus was not paid.

### What happens

`RewardQuest` decides on the level before the grant, then calls `GiveXP` (which levels the player)
and only afterwards `SendQuestReward`:

```cpp
if (GetLevel() < sWorld.getConfig(CONFIG_UINT32_MAX_PLAYER_LEVEL))
    GiveXP(xp, nullptr);
else
    ModifyMoney(int32(pQuest->GetRewMoneyMaxLevel() * ...));
...
if (announce)
    SendQuestReward(pQuest, xp);
```

`SendQuestReward` tests `GetLevel() < MAX_PLAYER_LEVEL` again, now on the post-grant level, and
takes the at-cap branch: it writes `0` for the experience and adds `GetRewMoneyMaxLevel()` to the
money word.

### Evidence it is a bug

- The panel reports the reward; the two branches of `RewardQuest` and `SendQuestReward` are meant to
  agree, and they do for every turn-in except the one that crosses the cap.
- vMaNGOS orders the calls the same way and shares the defect.

### Fixed here

`questgiver_choose_reward` (`crates/world-core/src/world/questgiver_ops.rs`) captures the player's
level before any grant and builds the panel (`quest_reward_message`) from that level, then grants the
experience after the panel is sent, so the panel shows exactly what was paid. The level-up itself
lands later through `MapCommand::ApplyLevelUp`, so no read in the turn-in can see the new level.

---

## U169 — A bot with a thrown weapon is never given anything to throw

**Files:** in the `PlayerBots` module — `playerbot/PlayerbotFactory.cpp`,
`playerbot/RandomItemMgr.cpp`
**Symbols:** `PlayerbotFactory::InitAmmo` (:4602, :4619), `RandomItemMgr::BuildAmmoCache`
(:3522-3533), `RandomItemMgr::GetAmmo`
**Severity:** A warrior or rogue bot whose ranged slot holds a thrown weapon gets no thrown stacks
from the factory, so it has nothing to throw.

### What happens

`InitAmmo` looks the thrown entry up under the ammo subclass:

```cpp
subClass = ITEM_SUBCLASS_THROWN;            // ItemPrototype.h: 4
...
entry = sRandomItemMgr.GetAmmo(level, subClass);
if (!entry)
    return;
```

`BuildAmmoCache` stores the thrown entry under the weapon subclass instead:

```cpp
ammoCache[level / 10][ITEM_SUBCLASS_WEAPON_THROWN] = entry;   // 16
```

The cache fills only indices 2, 3 and 16, so `GetAmmo(level, 4)` answers 0 and `InitAmmo` returns
before it adds any stack.

### Evidence it is a bug

- The cache builder queries thrown weapons for exactly this lookup; the two sides use different
  constants for the same thing.
- The arrow and bullet arms use one constant on both sides and work.

### Fixed here

`crates/playerbot/src/factory/ammo.rs` (`ammo_for_weapon` / `restock_plan`) stocks a thrown-weapon bot
with its thrown item from the level-banded pick, and still never loads it into `PLAYER_AMMO_ID`
(`Player::CanUseAmmo` refuses a thrown weapon). The test
`rogue_with_thrown_weapon_is_stocked_but_never_loads_it_as_ammo` pins it.

---

## U170 — A health-cost spell's miss refund writes the wrong field

**Files:** `src/game/Spells/Spell.cpp`, `src/game/Entities/Unit.h`
**Symbols:** `Spell::finish` (`SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS`, :3758), `Unit::ModifyPower`,
`Unit::GetPower` / `Unit::SetPower`
**Severity:** Latent: no 1.12 spell carries both `POWER_HEALTH` and the discount attribute (the 206
carriers are 3 mana, 125 rage and 78 energy). If one did, an avoided cast would add 80% of its cost
to an unrelated update field instead of to health.

### What happens

```cpp
m_caster->ModifyPower(Powers(m_spellInfo->powerType), int32(float(m_powerCost) * 0.8f));
```

`POWER_HEALTH` is `0xFFFFFFFE`. `GetPower` / `SetPower` address
`UNIT_FIELD_POWER1 + static_cast<uint16>(power)`, which wraps to the field two before
`UNIT_FIELD_POWER1`.

### Evidence it is a bug

- `Spell::TakePower`, the payment side of the same cost, has a `POWER_HEALTH` arm that calls
  `ModifyHealth`; the refund has none.

### Fixed here

`MapState::refund_discount_power_on_miss` (`crates/world-core/src/world.rs`) returns before the
refund for a `POWER_HEALTH` spell and never touches another field.

---

## U171 — Battleground quests carrying `QUEST_FLAGS_RAID` get no credit in a raid

**Files:** `src/game/Quests/QuestDef.cpp`, `src/game/Quests/QuestDef.h`
**Symbols:** `Quest::IsAllowedInRaid` (:219-225), `QUEST_FLAGS_RAID` (QuestDef.h:139)
**Severity:** Kill objectives of 26 quests never advance for a player in a raid group, and
most of them are battleground quests, whose group is always a raid: Alterac Valley (7081/7082, 7101/7102,
7122/7124, 7281/7282, 7301/7302, 7367/7368), Arathi Basin (8105-8171 "The Battle for Arathi
Basin!"), and 8606, 9165, 9419/9422/9664/9665.

### What happens

```cpp
bool Quest::IsAllowedInRaid() const
{
    if (Type == QUEST_TYPE_RAID)
        return true;

    return sWorld.getConfig(CONFIG_BOOL_QUEST_IGNORE_RAID);
}
```

`KilledMonsterCredit` (and `HasQuestForItem`, outside a battleground) skip a quest when the player's
group is a raid and `IsAllowedInRaid()` is false. The data marks raid-allowed quests two ways, the `Type` column (304
rows) and the `QUEST_FLAGS_RAID` bit (389 rows, 182 in common); the function reads only the first.

### Evidence it is a bug

- Most of the 26 quests the bit alone admits are battleground quests, played only inside the
  battleground raid; with the bit ignored their objectives cannot be completed where they exist.
- vMaNGOS `Quest::IsAllowedInRaid` returns true for `m_QuestFlags & QUEST_FLAGS_RAID` as well.

### Fixed here

`QuestTemplate::is_allowed_in_raid_cfg` (`crates/world-core/src/quests.rs`) admits a quest by its
type or by `QUEST_FLAGS_RAID`. The test `raid_gate_admits_the_raid_type_or_the_questflags_bit` pins
it.

---

## U172 — CanPierceImmuneAura reads the mechanic mask 0-based

**Files:** `src/game/Spells/SpellMgr.h`
**Symbols:** `CanPierceImmuneAura` (the `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` arm, :1312-1321)
**Severity:** Latent in the 1.12 data: no spell carries both `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT`
and a `SPELL_AURA_MECHANIC_IMMUNITY_MASK` effect, so the arm never runs. A spell that did would
pierce the immunity of the mechanic one below the one its mask names, and never its own.

### What happens

```cpp
if (miscValue & (1 << auraSpellInfo->Mechanic) || miscValue & (1 << auraSpellInfo->EffectMechanic[effIdx]))
    return true;
```

### Evidence it is a bug

- Every other reader of a `SPELL_AURA_MECHANIC_IMMUNITY_MASK` misc value builds the bit with
  `convertEnumToFlag(mechanic)`, which is `1 << (mechanic - 1)`: `Unit::IsImmuneToSpell`
  (Unit.cpp:7378) and `Unit::IsImmuneToSpellEffect` (:7406). The aura's own purge
  (`Aura::HandleModMechanicImmunityMask` → `RemoveAurasAtMechanicImmunity`) matches it against
  `HasMechanicMask`, built the same way. The same mask cannot be 1-based where it grants an
  immunity and 0-based where it pierces one.
- `1 << 0` would make mechanic 0 ("no mechanic") a match for a mask holding bit 0, which names
  `MECHANIC_CHARM` (1).

### Fixed here

`can_pierce_immune_aura` (`crates/world-core/src/world/spell_math.rs`) shifts by `mechanic - 1` and
treats mechanic 0 as no bit. The test `immunity_purges_effect_reads_the_mechanic_mask_one_based`
pins it.

---

## U173 — C'Thun's Giant Tentacle scans strike the whole raid

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/boss_cthun.cpp`,
`sql/base/dbc/cmangos_fixes/Spell.sql`
**Symbols:** `SummonCThunTentacles` (:611-633); the `MaxAffectedTargets = 1` list; spell_template rows
26217 and 26767
**Severity:** Every minute of C'Thun's armored phase a Giant Claw Tentacle erupts under every raider
in the chamber, and 30 s later a Giant Eye Tentacle under every raider, where the encounter has one of
each.

### What happens

C'Thun's periodic auras 26213 and 26766 trigger 26217 and 26767 every 60 s. Both are a
`SPELL_EFFECT_SCRIPT_EFFECT` aimed at `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` (radius index 12)
and `MaxAffectedTargets` 0. `SummonCThunTentacles` makes each struck raider cast the summon (26216 or
26768) on himself, so every raider in range summons one. The fixes file caps the two sibling scans
that go through the same script, 26237 (Mouth Tentacle) and 26398 (Claw Tentacle), to one target
("restricted to one target"), but not these two.

### Evidence it is a bug

- The script's own comments say the periodic spells cast the summon "on random target", singular.
- The two other scans `SummonCThunTentacles` serves are capped at one target for that reason.
- vMaNGOS `boss_cthun.cpp` `SpawnTentacleIfReady` summons one Giant Claw and one Giant Eye Tentacle
  per 60 s timer, on one `SelectRandomAliveNotStomach` raider.

### Fixed here

`SummonCThunTentacles::max_affected_targets` caps all four scans at one raider
(`crates/content/src/kalimdor/temple_of_ahnqiraj.rs`). The test
`a_giant_claw_tentacle_scan_sends_one_raider_to_summon_it` pins it.

---

## U174 — `CLOSE_DOOR` leaves a blown-open door open

**Files:** `src/game/Entities/GameObject.cpp`, `src/game/DBScripts/ScriptMgr.cpp`
**Symbols:** `GameObject::UseOpenableObject` (:1347-1369); `SCRIPT_COMMAND_CLOSE_DOOR` (:2074-2112)
**Severity:** A `CLOSE_DOOR` dbscript aimed at a door standing in its `GO_STATE_ACTIVE_ALTERNATIVE`
("blown apart") pose does nothing: the door stays open and the script carries on as if it had shut.

### What happens

The command's own precheck lets the close through for any door that is not `GO_STATE_READY`:

```cpp
if ((m_script->command == SCRIPT_COMMAND_OPEN_DOOR && door->GetGoState() != GO_STATE_READY) ||
        (m_script->command == SCRIPT_COMMAND_CLOSE_DOOR && door->GetGoState() == GO_STATE_READY))
    break;
door->UseOpenableObject(m_script->command == SCRIPT_COMMAND_OPEN_DOOR, ...);
```

`UseOpenableObject(false)` then acts only on `GetGoState() == GO_STATE_ACTIVE`. A door in
`GO_STATE_ACTIVE_ALTERNATIVE`, which is open (`UseDoorOrButton(…, true)` and
`GameObjectActions::DESTROY` put it there), passes the precheck and is then ignored.

### Evidence it is a bug

- The precheck treats every non-`READY` state as open. The two halves of the same command
  disagree about which doors are open.
- The open arm is symmetric with the precheck (`== GO_STATE_READY`); only the close arm is narrower.
- vMaNGOS `Map::ScriptCommand_CloseDoor` aborts only for `GO_STATE_READY` and otherwise calls
  `UseDoorOrButton`, so it closes the alternative-open door.

### Fixed here

`MapState::change_door` (`crates/world-core/src/world.rs`) closes any door that is not
`GO_STATE_READY`. The test `a_scripted_close_shuts_a_blown_open_door` pins it.

---

## U175 — A chat reply type with no lines indexes an empty list

**Files:** `src/modules/PlayerBots/playerbot/PlayerbotTextMgr.cpp`
**Symbols:** `PlayerbotTextMgr::GetBotText(ChatReplyType, std::map<std::string, std::string>)`
(:126-163)
**Severity:** Undefined behaviour (an out-of-bounds read, typically a crash) whenever a bot answers
chat with a reply type the `ai_playerbot_texts` table has no `reply` row for.

### What happens

The function filters the `reply` lines down to `proper_list` — those whose `reply_type` equals the
requested type — and then reads `proper_list[urand(0, proper_list.size() - 1)]` without checking
the list is non-empty. For an empty list `size() - 1` wraps to `UINT32_MAX`, `urand` returns some
value in that range, and the vector is indexed far past its end. It only guards the case where the
whole `reply` category is empty.

### Evidence it is a bug

- `GetBotText(std::string name)` right above it checks `botTexts[name].empty()` before indexing; the
  reply overload checks the unfiltered list, not the one it indexes.
- A trimmed or partly translated catalog (or a new `ChatReplyType`) leaves a type with no rows, and
  every reply of that type then reads out of bounds.

### Fixed here

`TextMgr::reply_text` (`crates/playerbot/src/text_mgr.rs`) returns `None` for a reply type with no
lines, and the caller says nothing. The test `a_reply_is_drawn_only_from_lines_of_its_reply_type`
pins it.

---

## U176 — Onyxia never taunts a slain raider

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/onyxias_lair/boss_onyxia.cpp`,
`src/game/AI/ScriptDevAI/base/CombatAI.cpp`, `src/game/AI/ScriptDevAI/ScriptDevAIMgr.cpp`
**Symbols:** `boss_onyxiaAI::boss_onyxiaAI` (:166, `AddOnKillText(SAY_KILL)`); `SAY_KILL = -1249001`
(:33); `CombatAI::KilledUnit` (:94-107); `DoBroadcastText` (:78-83)
**Severity:** Onyxia's "Learn your place, mortal!" is never yelled. Every player she kills is met
with silence and a script error in the log.

### What happens

The constructor registers her slay line with `AddOnKillText(SAY_KILL)`, but `SAY_KILL` is still the
legacy `script_texts` entry -1249001. `CombatAI::KilledUnit` hands every text reaction to
`DoBroadcastText`, which opens with:

```cpp
if (iTextEntry <= 0)
{
    script_error_log("DoBroadcastText ... text entry must be positive.", ...);
    return;
}
```

So the one reaction in her pool is refused every time, and the ten-second cooldown starts anyway.

### Evidence it is a bug

- Every other `AddOnKillText` caller in the tree (Ragnaros, Majordomo, the AQ40 and Naxxramas
  bosses) passes a positive `broadcast_text` id; Onyxia's enum was not converted with them.
- The `script_texts` row -1249001 carries `broadcast_text_id` 8287, the same line, so the data
  already names the text she was meant to say.
- vMaNGOS `boss_onyxia.cpp` sets `SAY_KILL = 8287` and says it from `KilledUnit` on a player kill.

### Fixed here

`KillReaction::ScriptText` (`crates/content/src/base/combat_ai.rs`) speaks a negative entry through
`script_text`, and Onyxia's pool uses it (`crates/content/src/kalimdor/boss_onyxia.rs`). The test
`onyxia_taunts_a_slain_raider_once_per_ten_seconds` pins it.

---

## U177 — Noth's second slay line is never said

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_noth.cpp`
**Symbols:** `boss_nothAI::boss_nothAI` (:125, `AddOnKillText(SAY_SLAY1, SAY_SLAY1)`); `SAY_SLAY2`
(:35)
**Severity:** Noth the Plaguebringer only ever says his first slay line (13065). His second (13066)
is defined and never used.

### What happens

The constructor registers the on-kill pool as `AddOnKillText(SAY_SLAY1, SAY_SLAY1)`.
`CombatAI::KilledUnit` picks uniformly from that pool, so both picks are line 13065. `SAY_SLAY2`
appears nowhere else in the file.

### Evidence it is a bug

- `SAY_SLAY2 = 13066` is declared next to `SAY_SLAY1` and has no other use.
- Every other two-line caller (Faerlina, Mograine, Kel'Thuzad) registers both lines.
- vMaNGOS `boss_noth.cpp` `KilledUnit` says `urand(0, 1) ? SAY_SLAY1 : SAY_SLAY2`.

### Fixed here

`NOTH_ON_KILL` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) holds both lines. The tests
`noth_slay_pool_holds_both_lines` and
`naxxramas_slay_lines_react_to_player_kills_once_per_ten_seconds` pin it.

---

## U178 — `OutNumberedTrigger` makes one mob a level up outnumber any wounded bot

**Files:** `src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp`
**Symbols:** `OutNumberedTrigger::IsActive` (:91-147)
**Severity:** Behavioural. A solo random bot flees fights it is winning, handing the mob free hits
while it runs, and turns back only once the flee gives up.

### What happens

The trigger weighs each attacker as `std::max(100 + 10 * dLevel, dLevel * 200) * healthMod` and the
bot itself as `100 + 100 * healthMod`. For `dLevel == 0` the foe is worth 100, but at `dLevel == 1`
the second arm already wins (`200 > 110`), so a single full-health mob one level above the bot is
worth 200. The bot is worth at most 200 at full health, so the moment the mob lands its first hit the
bot counts as outnumbered and `FleeStrategy` runs it away, even though the fight is one on one and
the mob is an ordinary yellow con.

### Evidence it is a bug

- The trigger is named and documented as an *outnumbered* check. With one attacker nothing
  outnumbers the bot; the `dLevel * 200` arm is meant for big level gaps and takes over at a gap of
  one.
- Measured live: a level-9 bot at 88% health fled a level-10 Defias Bandit eleven times in one fight
  and then killed it at 2% of its own health, after taking every hit in the back while it ran.
- Running from one melee mob that is as fast as the bot gains nothing: the mob follows and keeps
  hitting.

### Fixed here

The same arithmetic makes two same-level mobs (100 + 100) outnumber any wounded bot. Measured live:
bots at 90-96% health fled two Murlocs or Forest Spiders for the full eight-second flight, never
casting, and died once they turned to fight.

For an ungrouped bot with no master, yellow-con attackers (none more than two levels above it) are
left to the wild back-off rule (low health, losing the race, out of mana); `OutNumberedTrigger` still
runs once any attacker is orange or red. Grouped bots keep upstream's check unchanged.
`tick_should_flee` (`crates/playerbot/src/engine/bt/guards.rs`) is the change. The tests
`a_wild_bot_does_not_flee_one_mob_a_level_above_it`, `a_wild_bot_stands_against_two_yellow_mobs`
and `a_wild_bot_still_flees_when_outnumbered_by_an_orange_mob` pin it.

---

## U179 — A wild summon never runs its spell's `OnSummon`

**Files:** `src/game/Spells/SpellEffects.cpp`,
`src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/boss_cthun.cpp`,
`sql/scriptdev2/spell.sql`
**Symbols:** `Spell::EffectSummonWild` (:2726-2815); `Spell::EffectSummonGuardian` (`OnSummon`,
:2987); `SummonHookTentacle`, `SummonGiantHookTentacles`, `SummonEyeTentacle`,
`SummonGiantEyeTentacles`, `BirthTentacles` (:792-848)
**Severity:** Encounter. No Claw, Eye, Giant Claw or Giant Eye Tentacle in the C'Thun fight ever
opens its Tentacle Portal (15904) or Giant Tentacle Portal (15910), and no Claw or Eye Tentacle
throws up a Ground Rupture (26139) as it breaks the floor. Instill Lord Valthalak's Spirit (27360)
never tracks the spirit it summons.

### What happens

Every summon handler that a spell script can hook ends with `OnSummon(summon)`: `EffectSummon`,
`EffectSummonGuardian`, `EffectSummonPet` and the gameobject summons. `EffectSummonWild`
(`SPELL_EFFECT_SUMMON_WILD`, 41) does not. It summons, tells the caster's AI `JustSummoned`, and
returns. A `SpellScript::OnSummon` on a wild-summon spell is never called.

C'Thun's tentacles are all wild summons: Summon Hook Tentacle 26140, the eight Summon Eye Tentacle
spells 26144-26151, Summon Giant Hook Tentacles 26216 and Summon Giant Eye Tentacles 26768. Their
four `OnSummon` scripts make the new tentacle cast Birth (26586), and Birth's script opens the
portal and casts the Ground Rupture. None of it runs. The scripts are also unbound:
`sql/scriptdev2/spell.sql` has no row for `spell_birth_tentacles` or any of the four summon names.
The one Eye Tentacle script names only 26150 of the eight ring spells.

Instill Lord Valthalak's Spirit (27360) is a wild summon too, so its `OnSummon` (tracking the
spirit under the caster) is dead the same way.

### Evidence it is a bug

- The scripts exist only to run from `OnSummon`. Upstream wrote five of them for the C'Thun portals
  alone, and `DespawnTentacles` / `DespawnTentPort` clean up portals that, without these scripts,
  only the Mouth Tentacle's 26332 ever opens.
- `EffectSummonGuardian` makes the same kind of creature summon and calls `OnSummon`. Nothing about
  a wild summon makes the hook meaningless.
- Nothing else makes a tentacle cast Birth (26586): no creature AI and no EventAI row does. The
  only EventAI caster of Birth is the Eye Stalk (16236), on its own spawn.

### Fixed here

`summon_wild_creature` (`crates/world-core/src/world.rs`) parks a scripted spell's summon for
`SpellScript::on_summon`, which runs when the creature lands, as a guardian's does. `SummonTentacle`
and `BirthTentacles` (`crates/content/src/kalimdor/temple_of_ahnqiraj.rs`) are bound by id to all
eleven tentacle summon spells and to 26586, and by upstream's script names. The tests
`a_scripted_wild_summon_fires_on_summon_when_it_lands`,
`a_claw_or_eye_tentacle_opens_its_portal_and_ruptures_the_ground` and
`a_giant_tentacle_opens_the_giant_portal` pin it.

---

## U180 — Arcane Cloaking reads a unit target its targetless dummy never has

**Files:** `src/game/AI/ScriptDevAI/scripts/world/spell_scripts.cpp`, `src/game/Spells/Spell.cpp`,
`src/game/Spells/SpellTargets.cpp`
**Symbols:** `ArcaneCloaking::OnEffectExecute` (:139-152); `Spell::FillTargetMap` (:578-604);
`Spell::DoAllTargetlessEffects` (:1504-1528); `Spell::HandleEffect` (:4587);
`SpellTargetMgr::Initialize` (:306-310)
**Severity:** Content. Nobody who turns in "The Dread Citadel - Naxxramas" (9121, 9122, 9123) is
given the Naxxramas entry flag (quest 9378), and both Naxxramas entrance area triggers (4055,
4156) require it.

### What happens

The three quests' `RewSpellCast` is Arcane Cloaking (28006). `Player::RewardQuest` casts it from the
player at the player (none of its effects is `LEARN_SPELL`, `CREATE_ITEM`, `TARGET_UNIT` or
`TARGET_UNIT_FRIEND`, so the giver does not cast it). 28006's one effect is `SPELL_EFFECT_DUMMY`
with `EffectImplicitTargetA1 = EffectImplicitTargetB1 = TARGET_NONE` and `Targets = 0`, so
`SpellTargetMgr::Initialize` resolves it to `TARGET_TYPE_NONE` and `FillTargetMap` puts it in
`m_targetlessMask`. `DoAllTargetlessEffects` runs it with `HandleEffect(nullptr, nullptr, nullptr,
…)`, which sets `unitTarget = nullptr`.

The script then reads that null:

```cpp
Unit* target = spell->GetUnitTarget();
// Naxxramas Entry Flag Effect DND
if (target && target->IsPlayer())
    caster->CastSpell(target, 29296, TRIGGERED_OLD_TRIGGERED);
```

`GetUnitTarget()` returns `unitTarget`, so the condition is never true and Naxxramas Entry Flag
Trigger (29296), whose trigger 29294 is the `QUEST_COMPLETE` for 9378, is never cast.

### Evidence it is a bug

- The script exists only to cast 29296 on the player; with the spell's data it can never do so.
- The cast's explicit target (`m_targets.getUnitTarget()`) is the player who turned the quest in,
  which is the unit the script means.
- Nothing else grants the flag upstream (re-verified against classic `547c55eb9` and the
  ClassicDB z2815 dump). 9121-9123 carry `RewSpellCast = 28006` and no `CompleteScript`; there is
  no `dbscripts_on_quest_end`, `dbscripts_on_spell` or `areatrigger_involvedrelation` row for any
  of 9121-9123, 9378, 28006, 29294 or 29296; 9378 (`SpecialFlags` 2) is completed only by 29294's
  `SPELL_EFFECT_QUEST_COMPLETE`, which only 29296 triggers. The only other caster of 29296 is the
  GM test NPC Johnny McWeaksauce (`dbscripts_on_gossip` 733600). The C++ grep finds 28006, 29294,
  29296 and 9378 nowhere outside `spell_scripts.cpp`. The targetless reading holds too:
  `SpellEffectInfoTable[SPELL_EFFECT_DUMMY]` is `TARGET_TYPE_DYNAMIC` with no default target
  ("confirmed none", SpellTargets.cpp:104), so `TARGET_NONE`/`TARGET_NONE` is `TARGET_TYPE_NONE`.
- vMaNGOS does grant it, and through the unit the port uses: its `Spell::FillTargetMap` sends a
  `TARGET_NONE`/`TARGET_NONE` effect to `SetTargetMap(TARGET_LOCATION_CASTER_DEST)`, whose
  `SPELL_EFFECT_DUMMY` default arm pushes `m_targets.getUnitTarget()`, and its `EffectDummy`
  `case 28006` then casts 29296 on that player (vmangos-core `Spell.cpp` :234-238 and
  :2976-3020, `SpellEffects.cpp` :1221-1227).

### Fixed here

The port runs a targetless dummy's script with the cast's explicit target as its context unit, and
`ArcaneCloaking` (`crates/content/src/world_scripts/spell_scripts.rs`) casts 29296 on it. The test
`arcane_cloaking_flags_the_player_who_turned_the_quest_in` pins it.

---

## U181 — Entrapment never procs off a sprung trap

**Files:** `src/game/Spells/UnitAuraProcHandler.cpp`, `src/game/Spells/SpellAuras.cpp`,
`src/game/Entities/GameObject.cpp`
**Symbols:** `Unit::IsTriggeredAtSpellProcEvent` (:606-611), `Aura::CanProcFrom` (:717-757),
`GameObject::Use` (`GAMEOBJECT_TYPE_TRAP`, :1590)
**Severity:** the hunter talent Entrapment (19184 / 19387 / 19388) never roots anyone off a trap's
activation; only the separate Frost Trap pulse lane (`Spell::EffectDummy`, `case 18350` →
`case 13810`) ever rolls it.

### What happens

The trap activation lane is wired end to end on the cast side. `Spell::PrepareMasksForProcSystem`
adds `PROC_FLAG_ON_TRAP_ACTIVATION` (0x200000) to the attacker flags of every hunter trap-effect
spell (`SPELLFAMILY_HUNTER`, family mask `0x000020000000001C`: Freezing Trap Effect, Immolation
Trap Effect, Explosive Trap Effect, Frost Trap Aura) with the comment "Hunter traps spells (for
Entrapment trigger)"; `Spell::DoAllEffectOnTarget` (:1331) and `Spell::DoAllTargetlessEffects`
(:1551) redirect the proc victim to the unit that sprang the trap ("traps need to be procced at
trap triggerer"); and `SpellMgr::IsSpellProcEventCanTriggeredBy` (:853) lists the flag among the
"Always trigger for this" ones. Entrapment's three ranks carry `procFlags = 0x200000` and nothing
else, and no `spell_proc_event` or `spell_affect` row.

Two checks on the aura side then refuse every such event:

1. `GameObject::Use` casts the trap spell with `TRIGGERED_OLD_TRIGGERED`, so the `Spell` is
   `m_IsTriggeredSpell`, and `IsTriggeredAtSpellProcEvent` drops it for any aura without
   `SPELL_ATTR_EX3_CAN_PROC_FROM_PROCS` (or a spell without `SPELL_ATTR_EX3_NOT_A_PROC`):

   ```cpp
   if (data.spell->m_IsTriggeredSpell)
   {
       if (!data.spell->m_spellInfo->HasAttribute(SPELL_ATTR_EX3_NOT_A_PROC) && !spellProto->HasAttribute(SPELL_ATTR_EX3_CAN_PROC_FROM_PROCS))
           return SpellProcEventTriggerCheck::SPELL_PROC_TRIGGER_FAILED;
   }
   ```

   Neither Entrapment nor any trap-effect spell carries either attribute.

2. Even past that, `Aura::CanProcFrom` with no class mask and `EventProcEx == PROC_EX_NONE`
   answers "can trigger only for active (damage/healing present) and hit/crit": the Freezing Trap
   stun, the Immolation Trap burn's application and the Frost Trap ice field deal no damage, and the
   targetless pass that carries the ice field raises `PROC_EX_NONE`, so all of them are refused.
   Only an Explosive Trap blast that deals damage would pass this test, and check 1 refuses it.

### Evidence it is a bug

- The talent text is "Gives your Immolation Trap, Frost Trap, and Explosive Trap a 5% chance to
  entrap the target, preventing them from moving for 5 sec." None of the three can roll it from its
  activation.
- Upstream builds the whole activation lane — the family-mask arm, the victim redirect in two
  places, the "always trigger" listing — for this one talent, and every piece of it is dead.

### Fixed here

The port casts a trap's spell through its owner (`MapState::cast_trap_spell`), whose procs are not
inside a proc cascade, and `proc_trigger_check` lets a trap activation reach an aura keyed on
`PROC_FLAG_ON_TRAP_ACTIVATION` whatever the trap spell did to its victim. The test
`entrapment_procs_off_a_trap_springing_and_roots_its_victim` pins it.

---

## U182 — A second string-id script target is never reached

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::CheckSpellScriptTargets` (:2923-2979)
**Severity:** Latent. No 1.12 spell carries a string-id `spell_script_target` row beside another
row today, so no shipped spell is affected; a spell given two string-id rows would only ever reach
the creatures of the first.

### What happens

`CheckSpellScriptTargets` walks a swept creature against the spell's rows and stops at the first
row whose identity test passes. The identity test is a `switch` on the row type: a guid row
compares the spawn guid, every other row compares the entry, and `SPELL_TARGET_TYPE_STRING_ID`
has an empty `case` — it never fails. The tag itself is only read in the second `switch`, after
the row has been chosen:

```cpp
case SPELL_TARGET_TYPE_STRING_ID:
    if (target->HasStringId(spellST->targetEntry))
        targetUnitMap.push_back(target);
    break;
...
break; // the first row that passed the identity test decides
```

So the first usable string-id row decides every creature that reaches it. A creature carrying the
tag of a later string-id row is tested against the first row's tag, fails it, and is dropped.

### Evidence it is a bug

- Every other row type is matched on its own key before it decides; the empty `case` is the odd one
  out, and the tag test it is missing is the one the second `switch` performs.
- `spell_script_target` allows several rows per spell, and a string-id row is the replacement the
  enum's own comments name for the obsolete guid rows, which a spell may list many of.

### Fixed here

`MapState::script_rows_admit` (`crates/world-core/src/world.rs`) holds a string-id row to its own
tag as its identity test, so the first row whose tag the creature carries decides. The test
`a_script_sweep_takes_the_creatures_of_every_string_id_row` pins it.

---

## U183 — `RandomTeleport` lands a bot on a creature's spawn point, inside its camp

**Files:** `src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp`
**Symbols:** `RandomPlayerbotMgr::RandomTeleport(Player*, std::vector<WorldLocation>&, bool, bool)`,
`RandomPlayerbotMgr::PrepareTeleportCache` (`locsPerLevelCache`)
**Severity:** Behavioural. A random bot teleported "for its level" arrives standing on a mob — the
mob itself, or the middle of its pack — and is in a fight it did not choose before its first tick.

### What happens

`PrepareTeleportCache` fills `locsPerLevelCache[level]` with the positions of lootable creature
spawns whose level suits the bot. `RandomTeleport` filters those by map, zone side and starting
zone, then teleports the bot to the chosen location as is (on the first attempt; later attempts
jitter by up to `grindDistance / 2`). Nothing checks whether the point lies inside a hostile
creature's aggro distance — and by construction it does: it is a creature's own spawn point.

### Evidence it is a bug

- The teleport is meant to put the bot where it can grind, not into a fight: the bot's own grind
  logic chooses its targets, and `FindCorpseAction` goes out of its way (`getUnitsAggro`,
  `FleeManager`) to revive somewhere no mob aggroes.
- Measured live (the population model draws its wild login spots from the same cache): a level-9
  priest logged in at Jasperlode Mine and was dead within four seconds, a level-10 bot at Fargodeep
  Mine within twenty, both "defending itself" against several Kobold Miners at once.

### Fixed here

The bot teleport (`BotDispatchOp::Teleport`, the random manager's and the population model's
relocation) lands at the clear walkable point nearest the requested one within 50 yards — out of
every hostile creature's aggro reach plus 5 yards (`MapData::bot_safe_spot_preferring`) — and at
the requested point only when it is already clear or no clear point is found
(`crates/world-core/src/world.rs`). A bot logging in on such a spot (the population model's wild
login spots come from the same cache) is moved the same way before anyone is sent it
(`MapState::bot_login_clear_of_aggro`). The test
`a_teleport_arrival_on_a_mob_moves_out_of_its_reach` pins the search.

Both searches draw their candidate points from the resident navmesh, and on a freshly opened map (the
first human just logged in; every tile still loads on demand) there is none: the search found no
clear point and left the bot where it was — live, a level-9 bot dead in Fargodeep Mine four seconds
after login. With no nav sample to draw the searches now fall back to a fixed spiral of points round
the spot (`arrival_ring_point`, ground-snapped on arrival); the test
`a_bot_logging_in_on_a_mob_is_moved_clear_even_with_no_navmesh` pins it.

---

## U184 — A trap spell's auras have no caster

**Files:** `src/game/Spells/Spell.cpp`, `src/game/Spells/SpellAuras.cpp`,
`src/game/Entities/GameObject.cpp`
**Symbols:** `Spell::DoSpellHitOnUnit` (:1444-1445), `SpellAuraHolder::GetCaster` (:5497-5509),
`GameObject::Use` (`GAMEOBJECT_TYPE_TRAP`, :1578-1592), `GameObject::CastSpell` (:2656-2657)
**Severity:** every aura a trap's spell leaves behind — a hunter's Freezing Trap stun, the
Immolation Trap burn, a world trap's poison or slow — acts for its whole duration as if nobody had
cast it: its ticks credit no one, raise no threat and cannot be found by caster.

### What happens

`GameObject::Use` casts a trap's `trap.spellId` through `GameObject::CastSpell`, which builds the
`Spell` with the object as its true caster and sets the trap's owner (or the unit that sprang an
ownerless trap) as the fake caster:

```cpp
Spell* spell = new Spell(this, spellInfo, triggeredFlags, GetObjectGuid(), triggeredBy);
spell->SetFakeCaster(temporaryCaster);
```

Everything the spell does on hit runs through the fake caster — damage, healing, threat, procs.
The aura holder alone does not:

```cpp
// Only unit caster to be passed here
m_spellAuraHolder = CreateSpellAuraHolder(m_spellInfo, unit, m_trueCaster, m_CastItem, m_triggeredBySpellInfo);
```

`m_trueCaster` is the game object, so the holder's caster guid is the object's, and
`SpellAuraHolder::GetCaster` answers `nullptr` for it on every call:

```cpp
if (m_casterGuid.IsGameObject())
    return nullptr;
```

From then on the aura is casterless. `Aura::PeriodicTick` deals an Immolation Trap tick with
`Unit::DealDamage(nullptr, target, …)`: the hunter gets no kill credit and no threat from the burn.
A trap's aura cannot be removed by its caster
(`RemoveAurasByCasterSpell`) or counted as the hunter's, and a periodic leech or mana drain from a
world trap returns early on its `if (!caster)` guard and does nothing at all.

### Evidence it is a bug

- The line's own comment says "Only unit caster to be passed here", and the argument it passes is
  the one caster that is never a unit on this path.
- The rest of the cast already treats the fake caster as the caster: the instant part of the same
  spell (an Explosive Trap's blast) deals its damage and threat as the hunter, while the burn it
  leaves behind deals its ticks as nobody.
- `Aura::PeriodicTick`'s `SPELL_EFFECT_PERSISTENT_AREA_AURA` arm asserts a caster exists ("safe
  case - caster always will exist"); the holder-level casterlessness is not a designed state.

### Fixed here

`MapState::cast_trap_spell` (`crates/world-core/src/world.rs`) casts a trap's spell with the stand-in
unit as the cast's caster and the object as its casting object only, so the auras it applies are
held as that unit's — the hunter's for a hunter's trap. The tests
`a_hunters_freezing_trap_springs_on_a_creature_and_stuns_it_as_the_hunter`,
`immolation_trap_burns_the_creature_as_the_hunter` and
`a_spell_activated_trap_casts_through_its_owner` pin it.

---

## U185 — A gameobject's untriggered cast checks a pet or group target through its absent unit caster

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::CheckCast` (:5046-5094, "check targets")
**Severity:** Latent. No 1.12 spell an object casts untriggered names one of these target modes;
one that did would crash the server.

### What happens

`GameObject::CastSpell` builds its `Spell` with the object as the true caster and no unit caster
(`m_caster == nullptr`, unless a script hands it a temporary one). `CheckCast`'s per-effect target
walk then reads that unit caster unguarded in two arms:

```cpp
case TARGET_UNIT_CASTER_PET: // special pet checks
{
    Unit* pet = m_caster->GetPet();
...
case TARGET_PARTY:
case TARGET_GROUP: if (!m_trueCaster->CanAssistSpell(target, m_spellInfo) || !m_caster->IsInGroup(target, ...))
```

An object's cast whose spell names `TARGET_UNIT_CASTER_PET`, or a party/raid single or chain mode
at a target the object may assist, dereferences a null pointer.

### Evidence it is a bug

- Every other arm of the same function an object's cast reaches guards the unit caster
  (`if (m_caster)`, `m_trueCaster->IsPlayer()`, `!m_trueCaster->IsUnit()`), and `CheckPower` says
  it outright: "item or GO cast does not use power" (`if (m_CastItem || !m_caster)`).
- An object has no pet and belongs to no group, so neither question has any answer but "no".

### Fixed here

`MapState::gameobject_cast_refusal` (`crates/world-core/src/world/gameobject_cast.rs`) answers both
arms for an object caster: `SPELL_FAILED_NO_PET` for `TARGET_UNIT_CASTER_PET`, and
`SPELL_FAILED_BAD_TARGETS` for the party and raid modes.

---

## U186 — A pet's cast failure is reported as the owner's own cast result

**Files:** `src/game/Spells/Spell.cpp`, `src/game/Entities/Unit.cpp`
**Symbols:** `Spell::SendCastResult(Player const*, SpellEntry const*, SpellCastResult, bool
isPetCastResult, …)` (:3844-3899), `Unit::SendPetCastFail` (:9848-9860)
**Severity:** Every refused pet cast is misreported. The owner's client is told that *its own*
cast of the pet's spell failed, on the opcode it reads for the player's spells, and the pet-cast
opcode the client has a handler for is never sent.

### What happens

A pet's commanded cast is built with `TRIGGERED_PET_CAST`, which sets `m_petCast` "Spell that
should report error through pet opcode". `Spell::SendCastResult(SpellCastResult)` honours it as far
as the recipient — the controlling player rather than the pet — and passes `m_petCast` on as
`isPetCastResult`. The static overload then ignores the argument:

```cpp
void Spell::SendCastResult(Player const* caster, SpellEntry const* spellInfo, SpellCastResult result, bool isPetCastResult /*=false*/, ...)
{
    WorldPacket data(SMSG_CAST_RESULT, (4 + 1 + 1));
```

So the pet's failure goes out as `SMSG_CAST_RESULT`. `Unit::SendPetCastFail`, the one writer of
`SMSG_PET_CAST_FAILED`, is never called by anything, and its body (`uint32 spell, uint8 msg`) is
one byte short of the 1.12 layout besides.

### Evidence it is a bug

- `isPetCastResult` is threaded through from `m_petCast` and then never read: the only thing it
  could select in this function is the opcode, and the body is otherwise identical either way.
- `TRIGGERED_PET_CAST`'s own comment says the error is reported "through pet opcode".
- vmangos, the 1.12 wire oracle, answers every refused pet cast with `SMSG_PET_CAST_FAILED`
  (`Unit::SendPetCastFail`, `u32 spellId, u8 status, u8 reason`).

### Fixed here

`pet_ops::send_pet_cast_failed` (`crates/world-core/src/world/pet_ops.rs`) reports a pet's refused
cast to its controlling player as `SMSG_PET_CAST_FAILED` in vmangos's layout
(`wire::server::pet::pet_cast_failed`), with `SendCastResult`'s passive and do-not-report wording.
The test `a_refused_pet_cast_tells_the_owner_why` pins it.

---

## U187 — A pet-bar spell click never teaches the hunter

**Files:** `src/game/Entities/PetHandler.cpp`
**Symbols:** `WorldSession::HandlePetAction` (the `ACT_ENABLED`/`ACT_DISABLED`/`ACT_PASSIVE` arm,
:305-389)
**Severity:** A hunter's Beast Training from a tamed pet stalls: casting the pet's ability from its
action bar — the way a player normally uses it — never gives the hunter the 10% chance to learn
it. Only the pet's autocast and `CMSG_PET_CAST_SPELL` roll it.

### What happens

`Pet::CheckLearning(spellid)` is the roll that teaches a hunter the ability its tamed beast just
used. Two of the three pet cast paths call it: `PetAI::Cast` (autocast and the spell opener) and
`HandlePetCastSpellOpcode` on `SPELL_CAST_OK`. The pet-bar path in `HandlePetAction` builds the same
`Spell`, checks `SPELL_CAST_OK` itself, and calls only `SendPetTalk`.

### Evidence it is a bug

- The three paths cast the same spells from the same `Pet` and differ only in how the client asked;
  nothing about a bar click makes the beast's ability less learnable.
- vmangos's `HandlePetAction` calls `CheckLearning(spellid)` on `SPELL_CAST_OK` in the same arm.

### Fixed here

`pet_ops::pet_action` (`crates/world-core/src/world/pet_ops.rs`) calls `pet_check_learning` when the
bar's cast starts, as `HandlePetCastSpellOpcode` does.

---

## U188 — A bot's travel teleport-hop blinks out in front of the player it is walking away from

**Files:** `src/modules/PlayerBots/playerbot/strategy/actions/MovementActions.cpp`
**Symbols:** `MovementAction::MoveTo` (the `totalDistance > maxDist && !detailedMove &&
!ai->HasPlayerNearby(movePosition)` → `bot->TeleportTo(...)` branch), `PlayerbotAI::HasPlayerNearby`
**Severity:** Cosmetic, visible. A travelling bot a player is watching vanishes from the spot it
stands on.

### What happens

A bot travelling farther than `maxDist` without a detailed path teleports a bounded chunk
(`movePosition.limit(startPosition, maxDist)`) toward its target instead of walking, unless a player
is near. The only "near" test is `HasPlayerNearby(movePosition)`: a real player within the visibility
distance of the point the bot lands on. Where the bot stands now is never checked, so a player
watching the bot walk off — with the landing point 150 yards on, outside their view — sees it blink
out of existence mid-stride.

### Evidence it is a bug

- The gate exists precisely so no player sees a bot teleport ("Why walk if you can fly?" — only when
  nobody is looking); a bot vanishing in front of a player is the same event seen from the other end.
- Every other unseen-move rule in the playerbots treats both ends the same way (`RandomTeleport`
  skips a bot a player can see, and lands it away from players).

### Fixed here

Both teleport-hop paths — the bot's own travel leaf (`teleport_hop_toward`,
`crates/playerbot/src/engine/bt/travel.rs`) and the core travel executor
(`MapState::travel_move_to`, `crates/world-core/src/world/bot_travel_exec.rs`) — hop only when no
real player is within the client's render range (`HUMAN_RENDER_KEEPOUT`, 175 yards) of the bot's
position AND of the landing point; otherwise the bot walks. The ported 75-yard `SightDistance` range
was also short of what a client renders. Tests: `a_teleport_hop_never_lands_in_front_of_a_player`,
`a_travel_hop_never_lands_in_a_players_view`, `an_unwatched_travel_leg_hops`.

---

## U189 — A malformed Ahn'Qiraj save wipes the Love is in the Air counters

**Files:** `src/game/World/WorldState.cpp`
**Symbols:** `WorldState::Load` (the `SAVE_ID_AHN_QIRAJ` arm, :140-167)
**Severity:** Data loss on a corrupt row. A `world_state` row for the War Effort that fails to
parse zeroes every Love is in the Air leader counter, and leaves the half-read War Effort as it is.

### What happens

The War Effort arm of `Load` reads its blob inside a `try`, and its `catch` resets the wrong
member:

```cpp
catch (std::exception& e)
{
    sLog.outError("%s", e.what());
    memset(m_loveIsInTheAirData.counters, 0, sizeof(LoveIsInTheAir));
}
```

The Love is in the Air counters are a different save id (`SAVE_ID_LOVE_IS_IN_THE_AIR`). If their
row was read first, a bad War Effort row wipes them; the War Effort data the stream stopped in the
middle of is kept.

### Evidence it is a bug

- The arm is a copy of the `SAVE_ID_LOVE_IS_IN_THE_AIR` arm below it, whose `catch` resets the
  counters it was reading. The Scourge Invasion arm's `catch` resets its own data too
  (`m_siData.Reset()`).
- Nothing about a War Effort parse failure says anything about gifts to the city leaders.

### Fixed here

The port stores each event in its own `vanilla.world_event_state` row, decoded column by column
(`load_world_state`, `crates/world-core/src/world/game_event_state.rs`). The Love is in the Air
counters are restored only from the `love_is_in_the_air` row, and no other row's failure can touch
them.

---

## U190 — A Warsong Gulch flag click hands out a carrier aura nobody carries

**Files:** `src/game/AI/ScriptDevAI/scripts/battlegrounds/battlegrounds.cpp`,
`src/game/BattleGround/BattleGroundWS.cpp`
**Symbols:** `FlagClickBg::OnEffectExecute`, `BattleGroundWS::HandlePlayerClickedOnFlag`,
`BattleGroundWS::ProcessFlagPickUpFromBase`, `BattleGroundWS::ProcessDroppedFlagActions`
**Severity:** A player wears a flag-carrier aura (the flag on their back, its speed and immunity
rules) while the battleground has no carrier for that flag. Losing the aura later drops nothing.

### What happens

A flag click (23383 / 23384) always has the clicker cast the flag's carrier aura (23335 / 23333),
whose `SEND_EVENT` only then asks the battleground whether a pickup happens. The aura is on the
player before the battleground answers, and nothing takes it back when the answer is no. Three
clicks get a no:

- **A dropped flag whose dropper has left.** `FlagClickBg` tells a return (already handled by the
  dropped flag's own event) from a pickup by the team of the flag's *spawner*:

  ```cpp
  if (WorldObject* spawner = static_cast<GameObject*>(spell->GetTrueCaster())->GetSpawner())
      if (spawner->IsPlayer() && target->IsPlayer())
          if (static_cast<Player*>(spawner)->GetTeam() != static_cast<Player*>(target)->GetTeam())
              return; // return of own flag already handled
  ```

  A carrier who drops the flag and then leaves the map (logout, the exit portal) leaves no spawner,
  so the returner's click falls through and they cast their own team's carrier aura. Its event
  reaches `ProcessDroppedFlagActions`, which finds the flag already back `ON_BASE` and does nothing.
- **A team's own base flag.** `HandlePlayerClickedOnFlag` does not look at which stand was clicked:
  `ProcessFlagPickUpFromBase(player, player->GetTeam())` takes the *enemy* flag. A click on your own
  stand hands you your own flag's aura and, when the enemy flag is home, lifts it off its stand on
  the other side of the map.
- **Any base flag outside a match in progress** (the flags still stand after a premature finish).
  `HandlePlayerClickedOnFlag` returns on `GetStatus() != STATUS_IN_PROGRESS` after the aura is on.

### Evidence it is a bug

- The aura is the carry: `FlagAuraBg::OnApply(false)` calls `HandlePlayerDroppedFlag`, which drops
  only when the player is the stored carrier. In all three cases the player holds the aura without
  being the carrier.
- The spawner test is a stand-in for "the flag belongs to the clicker's team": the dropped flag of
  a team is only ever spawned by an enemy carrier, and the dropped flag's entry already names its
  team (`wsDroppedFlagId`).

### Fixed here

`MapState::flag_click` (`crates/world-core/src/world/battlegrounds.rs`) casts no carrier aura for a
click on a dropped flag of the clicker's own team (judged by the flag's entry, not its spawner), on
the clicker's own team's base flag, or on a base flag while the match is not in progress. Every
other click still goes through the full cast: the object's untriggered pickup cast, the aura and
its event.

---

## U191 — A possessed unit's refused attack order is reported twice

**Files:** `src/game/Entities/PetHandler.cpp`
**Symbols:** `WorldSession::HandlePetAction` (the possess case, :120-169, and the common
`ACT_COMMAND` switch, :172-270)
**Severity:** Cosmetic: the possessor's client gets two `SMSG_PET_ACTION_FEEDBACK` packets (and
two error sounds/messages) for one refused Attack click on a possess bar.

### What happens

For a unit that is not a `Pet` and is `UNIT_STAT_POSSESSED`, `HandlePetAction` first runs a possess
case for `ACT_COMMAND` buttons. Its `COMMAND_ATTACK` arm sends `FEEDBACK_NOTHING_TO_ATT` (no target)
or `FEEDBACK_CANT_ATT_TARGET` (the unit itself, or one it may not attack) and breaks. Then
`if (!petUnit->HasCharmer()) return;` — a possessed unit always has its charmer — lets the same
packet fall into the common switch, whose `COMMAND_ATTACK` arm runs the same two target checks and
sends the same feedback again.

### Evidence it is a bug

- The common switch already has a `UNIT_STAT_POSSESSED` branch for the attack itself, so the possess
  case's attack arm is a leftover duplicate of it; for a valid target the second pass is a no-op
  (`GetVictim() == targetUnit`), only the refusal is doubled.
- One click is one refusal everywhere else in the handler.

### Fixed here

`pet_ops::pet_action` (`crates/world-core/src/world/pet_ops.rs`) lets a possessed unit's
`ACT_COMMAND` fall through to the common switch once (Dismiss aside, which frees the unit and
stops), and `possessed_attack_order` sends a single feedback. The test
`a_possessed_creature_takes_its_possessors_orders` pins it.

---

## U194 — A gameobject's triggered cast reaches the cast check's effect and aura arms through its absent unit caster

**Files:** `src/game/Spells/Spell.cpp`
**Symbols:** `Spell::CheckCast` (the effect switch, :5185-5760, and the aura switch, :5762-5960)
**Severity:** Latent. No 1.12 spell an object casts triggered carries one of these effects or
auras today; one that did would crash the server or read a creature as a player.

### What happens

A gameobject's `Spell` has the object as its true caster and no unit caster (`m_caster ==
nullptr`). `CheckCast(true)` runs both switches for every cast, triggered or not, and nearly every
arm reads that unit caster unguarded: the summon arms (`m_caster->GetPetGuid()`,
`m_caster->HasCharm()`), the charge arm (`m_caster->hasUnitState(UNIT_STAT_ROOT)`), the feed-pet,
power-drain, skinning and open-lock arms (`m_caster->GetTypeId()`), the charm arms
(`m_caster->HasCharmer()`), the mount arm (`m_caster->IsInWater()`) and Hunter's Mark's
(`m_caster->CanAttack(...)`). The create-item arm goes further for a unit caster that is no player:
a unit target that is not a player is replaced by `m_caster`, which is then cast to `Player*` and
asked whether it can store the item.

### Evidence it is a bug

- The one arm that does guard it — the leap's `if (!m_caster || m_caster->IsTaxiFlying())` — shows
  an absent unit caster is a case the function means to answer, not to crash on.
- An object holds no pet, charm, charmer or root and is no player; a creature has no bags. Every
  question these arms ask has an answer for them, and it is never "dereference a null pointer".

### Fixed here

`MapState::triggered_effect_refusal` (`crates/world-core/src/world/check_cast_effects.rs`) reads an
absent unit caster as a caster that is no player and holds no pet, charm, charmer, root or taxi
seat, so each arm answers as it would for such a unit (the player-only arms refuse with
`SPELL_FAILED_BAD_TARGETS`, the leap with `SPELL_FAILED_NOT_ON_TAXI` as upstream already does), and
the create-item arm sizes no bags it does not have.

---

## U195 — The Dire Maul bell and wheel pulse only while the candle's aura trap exists

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/dire_maul/dire_maul.cpp`
**Symbols:** `DreadsteedQuestObjects::UpdateAI`
**Severity:** Low in practice. The Ritual Candle Aura trap (179688) is a static spawn beside the
Doomsday Candle, so it normally exists. Whenever it does not (despawned, its cell not loaded when
the ritual starts), a lit Bell of Dethmoora and a lit Wheel of the Black March stop protecting the
warlock who lit them.

### What happens

Each of the three Dreadsteed ritual objects pulses its survival aura on the player who lit it every
6 s. The pulse is wrapped in one lookup of the candle's aura trap:

```cpp
if (instance_dire_maul* instance = (instance_dire_maul*)m_go->GetInstanceData())
    if (GameObject* candleAura = instance->GetSingleGameObjectFromStorage(GO_RITUAL_CANDLE_AURA))
        if (Unit* target = m_go->GetMap()->GetUnit(m_lastUserGuid))
        {
            if (spellId == SPELL_RITUAL_CANDLE_AURA)
                candleAura->CastSpell(target, nullptr, spellId, TRIGGERED_OLD_TRIGGERED);
            else
                m_go->CastSpell(target, nullptr, spellId, TRIGGERED_OLD_TRIGGERED);
        }
```

Only the candle's spell (23226) is cast by the trap. The bell (23117) and the wheel (23120) cast from
themselves (`m_go`), but they are still gated on the trap.

### Evidence it is a bug

- The bell and wheel never use `candleAura`. The trap is "the true caster of 23226"
  (`dire_maul.h`), the candle's spell only.
- The three objects are interchangeable everywhere else: the ritual snuffs out any one of them at
  random, and it fails only when all three are dark.

### Fixed here

`InstanceDireMaul::update` (`crates/content/src/kalimdor/dire_maul.rs`) gates only the candle's
pulse on the trap and casts nothing for it without one (it does not fall back to the candle). The
bell and the wheel pulse whether or not the trap exists. The test
`the_candle_casts_nothing_without_its_aura_trap` pins it.

---

## U192 — The LFG role-priority gate shuts out every multi-role spec

**Files:** `src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp`,
`src/game/LFG/LFGMgr.cpp`
**Symbols:** `LfgJoinAction::isUseful` (`MANGOSBOT_ZERO`), `LFGMgr::CalculateTalentRoles`,
`LFGMgr::GetPriority`
**Severity:** Functional, quiet. A feral druid bot never joins the meeting-stone queue for a human.

### What happens

`LfgJoinAction::isUseful` reads the bot's spec roles with `CalculateTalentRoles` and refuses unless
`GetPriority(class, roles) >= LFG_PRIORITY_NORMAL`. `CalculateTalentRoles` answers a feral druid
(talent tab 1) with the two-role mask `PLAYER_ROLE_TANK | PLAYER_ROLE_DAMAGE`, but `GetPriority`
switches on a single role and its `default:` arm returns `LFG_PRIORITY_NONE` for any mask that is
not exactly one role. So the gate always fails for that spec: the druid tank a group of humans most
often lacks is never queued.

### Evidence it is a bug

- `GetPriority` is written for one role at a time — the queue itself calls it per role
  (`LFGQueue.cpp`, `rolePriority.emplace_back(role, GetPriority(class, role))` over each bit), never
  with a mask.
- The same druid queued by a human player is offered as tank: the core queue reads the mask bit by
  bit. Only the bot-side gate collapses it.

### Fixed here

`playerbot::lfg::lfg_join_refusal` (`crates/playerbot/src/lfg.rs`) weighs a mask by its best single
role's priority (a feral druid: tank, `LFG_PRIORITY_NORMAL`), so it queues; a spec whose every role
is below `NORMAL` (a shadow priest's `LOW` damage) is still refused. Test:
`a_feral_druid_is_not_shut_out_by_its_two_role_mask`.

---

## U193 — A raid leader's bare `lfg` asks the bots for a five-man party

**Files:** `src/modules/PlayerBots/playerbot/strategy/actions/InviteToGroupAction.cpp`
**Symbols:** `LfgAction::Execute`
**Severity:** Functional. A raid leader saying `lfg` gets no bots at all.

### What happens

`LfgAction::Execute` normalises the size first — `if (!Qualified::isValidNumberString(param))
param = "5";` — and only then tests `if (param.empty() && group->IsRaidGroup()) param = "40";`.
The size is never empty by then, so the raid branch is dead: a raid's bare `lfg` is counted against
a five-man party's slots (one tank, one healer, three damage), which a raid of six or more has long
used up, and every bot refuses.

### Evidence it is a bug

- The raid branch's own comment — "If no input use max raid for raid groups." — says what it means
  to do; the line before it makes that impossible.
- `lfg 40` from the same raid leader works, so the only difference is the missing number.

### Fixed here

`playerbot::lfg::lfg_answer` (`crates/playerbot/src/lfg.rs`) reads a missing size as 40 for a raid
and 5 otherwise before validating it, and the broker (`crates/playerbot-host/src/lib.rs`
`resolve_lfg_calls`) counts the open roles the same way. Test:
`a_raid_leaders_bare_lfg_asks_for_the_raid_not_five`.

---

## U196 — The Defias Cutpurse hits five times as hard as its level

**Files:** classic-db `Updates/4835_charm_cls.sql` (:83), `Updates/4833_cls_rework.sql` (:359)
**Symbols:** `creature_template` entry 94 (Defias Cutpurse), `DamageMultiplier` / `DamageVariance`
read by `Creature::SelectLevel`
**Severity:** Gameplay, visible. A level 5-6 player or bot meeting a Cutpurse in Elwynn takes
31-35 per swing and dies in a few hits.

### What happens

The charm/class-level-stats update sets the Cutpurse to `DamageMultiplier=5`,
`DamageVariance=0.2`. On the class-level damage path that is a 31-35 swing for a level 5-6 normal
mob.

### Evidence it is a bug

- The same update writes every other level-6 warrior mob around it at 1.2 (Kobold Miner, Riverpaw
  Gnoll, … → 7-9), and the level 8-9 Defias Bandit at 1.4 (10-14); the Cutpurse alone is at 5.
- The earlier rework of the same table (`4833_cls_rework.sql`) gave it 1.4632803 with the usual 0.4
  variance, in line with its neighbours.
- Live (bot program R5, 2026-10-28): every level 5-6 bot death in the Elwynn wild-questing runs
  was to a Cutpurse, with the bots fighting and drinking potions correctly.

### Fixed here

Content fix `content-fixes/0008_defias_cutpurse_damage_multiplier.sql` restores 1.4632803 / 0.4 and
rescales the stored min/max melee damage to match. `dbtool import` applies it to the consolidated
classic-db before the content load (a Postgres migration would be lost to the load's `TRUNCATE`).

---

## U197 — WSG end-of-match drop checks the carrier's own flag

**Files:** `src/game/BattleGround/BattleGroundWS.cpp`
**Symbols:** `BattleGroundWS::HandlePlayerDroppedFlag`
**Severity:** Functional. A flag carrier at the end of a match keeps the carrier aura and stays
the recorded carrier for the whole end linger.

### What happens

`HandlePlayerDroppedFlag` has two arms. While the match is in progress it tests
`IsFlagPickedUp(otherTeamIdx) && GetFlagCarrierGuid(otherTeamIdx) == player` and drops the flag.
Once the match has left `STATUS_IN_PROGRESS` it is meant to clear the carrier and strip the
carrier aura only, but that arm tests `IsFlagPickedUp(teamIdx) && GetFlagCarrierGuid(teamIdx) ==
player`, `teamIdx` being the player's OWN team. `SetFlagCarrier(otherTeamIdx, player)` (in
`ProcessFlagPickUpFromBase` and `ProcessDroppedFlagActions`) keys the carrier by the flag's owner,
which is always the enemy, so `m_flagCarrier[teamIdx]` is never this player and the arm never
runs. A carrier who leaves or loses the aura during the end linger stays `m_flagCarrier`, and the
`RemoveAurasDueToSpell` of the carrier aura never happens.

### Evidence it is a bug

- The in-progress arm right below it uses `otherTeamIdx` for the same check, and every other
  carrier lookup in the file (`ProcessPlayerFlagScoreEvent`, `RemovePlayer`, `HandleAreaTrigger`)
  indexes the carrier by the enemy flag.
- The arm's `RemoveAurasDueToSpell(wsgFlagData[teamIdx][PICKEDUP].spellId)` names the aura for
  carrying the player's own flag, which that player can never wear.

### Fixed here

`BgWsg::player_dropped_flag` (`crates/world-core/src/world/battlegrounds.rs`) takes the
not-in-progress arm through `WarsongGulch::release_carrier` (`crates/world-core/src/bg_wsg.rs`),
which finds the flag the player actually carries, clears the carrier, and strips that flag's
carrier aura, with no drop spell, announcement or ground timer. Test:
`a_wsg_carrier_who_loses_the_flag_after_the_match_ends_only_lets_go_of_it`.

---

## U198 — Thaddius's polarity charges never pulse their damage

**Files:** `src/game/Spells/SpellAuras.cpp`, `src/game/Spells/Spell.cpp`,
`src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_thaddius.cpp`
**Symbols:** `Aura::TriggerSpell`, `Aura::CastTriggeredSpell`, `Spell::CheckCast`,
`ThaddiusCharge::OnPeriodicTrigger` (`spell_thaddius_charge_buff`)
**Severity:** Functional. Positive Charge (28059) and Negative Charge (28084) never deal their
5-second damage pulse to the raiders around their holder, so Polarity Shift punishes nobody for
standing among the opposite charge.

### What happens

Each charge aura's second effect is a `PERIODIC_TRIGGER_SPELL` of the damage pulse (28062 /
28085, `TARGET_UNIT_CASTER_SRC` area damage). The script's `OnPeriodicTrigger` only re-stacks the
damage buff and leaves `data.spellInfo` alone, so `Aura::TriggerSpell` casts the pulse through
`Aura::CastTriggeredSpell`, which calls `targets.setUnitTarget(data.target)` with the trigger
target: the aura's own holder, who is also the cast's caster. The pulse spells carry
`SPELL_ATTR_EX_EXCLUDE_CASTER` (`AttributesEx` `0x80088`), and `Spell::CheckCast`'s unit block
refuses such a spell when `m_trueCaster == target` with `SPELL_FAILED_BAD_TARGETS` (the cast is
not selfTargeting, since its unit target was named). Every pulse is refused before it gathers a
single raider.

### Evidence it is a bug

- The pulse's damage effect gathers around the caster (`TARGET_UNIT_CASTER_SRC` + its B mode) and
  the exclude-caster attribute exists only to keep the holder out of its own pulse: a spell built
  to hit everyone near its caster except the caster is never meant to be refused for naming him.
- The same file registers `ThaddiusChargeDamage::OnCheckTarget` on the pulse to spare every raider
  holding the same charge, the holder included: the script was written for a pulse that runs and
  gathers targets, which this refusal never lets happen.

### Fixed here

`ThaddiusCharge::on_periodic_trigger` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) casts
the pulse naming no unit (`ScriptCtx::creature_cast_triggered_untargeted`, upstream's
`CastSpell(nullptr, …)` reading), so it fills its own targets around the holder and the
exclude-caster attribute keeps only the holder out. Test:
`polarity_shift_names_the_raider_and_the_charge_pulse_names_nothing`.

---

## U199 — Explode Orb's struck units cast their exclude-caster Explosion at themselves

**Files:** `src/game/Spells/SpellEffects.cpp`
**Symbols:** `Spell::EffectDummy` (case 20037), `Spell::CheckCast`
**Severity:** Functional. The Blackwing Orb Trigger's Explode Orb never sets anything off: every
Explosion it hands its struck units (an instakill over a scripted area around the unit, plus an
object-activation effect) is refused before either effect runs.

### What happens

Explode Orb (20037) strikes the units around the Blackwing Orb Trigger, and its dummy effect has
each struck unit cast Explosion (20038): `unitTarget->CastSpell(unitTarget, 20038,
TRIGGERED_OLD_TRIGGERED)`. Naming the unit sets `TARGET_FLAG_UNIT` with the caster as the unit
target, so `CheckCast` runs its target block at the caster and is not the selfTargeting cast.
20038 carries `SPELL_ATTR_EX_EXCLUDE_CASTER` (its instakill area spares the unit that sets it off),
and the block's arm `!selfTargeting && (m_targetMask == TARGET_FLAG_SELF || m_trueCaster ==
target) && HasAttribute(SPELL_ATTR_EX_EXCLUDE_CASTER)` answers `SPELL_FAILED_BAD_TARGETS`. Every
Explosion is refused; nothing dies.

### Evidence it is a bug

- 20038's own targets are an area around the caster's spot (`TARGET_LOCATION_CASTER_DEST` +
  `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_DEST_LOC`); it names no unit and needs none, and its
  exclude-caster attribute only keeps the struck unit out of its own blast.
- The dummy exists only to make the struck units explode; a cast that can never pass `CheckCast`
  makes the whole 20037 → 20038 chain dead code.

### Fixed here

`ExplodeOrb` (`crates/content/src/eastern_kingdoms/blackwing_lair.rs`) has each struck unit cast
20038 with no unit target (`ScriptCtx::creature_cast_triggered_untargeted`), so the target block is
skipped and the explosion goes off around it. Test: `explode_orb_sets_off_each_struck_units_explosion`.

---

## U200 — Script casts hand a `TriggerCastFlags` value to `DoCastSpellIfCan`'s `CastFlags`

**Files:** `src/game/AI/ScriptDevAI/scripts/kalimdor/ashenvale.cpp`,
`src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/mob_anubisath_sentinel.cpp`,
`src/game/AI/ScriptDevAI/scripts/kalimdor/temple_of_ahnqiraj/boss_cthun.cpp`,
`src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_gothik.cpp`,
`src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/sunken_temple/sunken_templeScripts.cpp`
**Symbols:** `UnitAI::DoCastSpellIfCan(Unit*, uint32, uint32 castFlags)`, `TriggerCastFlags`,
`CastFlags`
**Severity:** Functional. Casts the scripts mean to be triggered (instant, free, unchecked) go out
as untriggered casts that cut the caster's current cast: they wait out their cast time, pay their
cost, and can be refused by `CheckCast`.

### What happens

`DoCastSpellIfCan`'s third parameter is a `CastFlags` mask (`CAST_INTERRUPT_PREVIOUS = 0x01`,
`CAST_TRIGGERED = 0x02`, …), but these calls pass a `TriggerCastFlags` value — the flag set
`Unit::CastSpell` takes. `TRIGGERED_OLD_TRIGGERED` is `0x01`, so it reads as
`CAST_INTERRUPT_PREVIOUS`, never as `CAST_TRIGGERED`, and `DoCastSpellIfCan` builds an untriggered
`TRIGGERED_NONE` cast that first interrupts whatever the caster is casting:

- `npc_ruul_snowhoofAI::Reset` — `DoCastSpellIfCan(m_creature, SPELL_RUUL_SHAPECHANGE,
  TRIGGERED_OLD_TRIGGERED)` (ashenvale.cpp:400);
- `npc_anubisath_defenderAI` — Meteor, Plague, Shadow Storm, Thunderclap and the two summons
  (mob_anubisath_sentinel.cpp:336-371);
- `boss_eye_of_cthunAI::EnterEvadeMode` / `boss_cthunAI::JustDied` — `SPELL_DESPAWN_TENTACLES`
  (boss_cthun.cpp:169, :333);
- `boss_gothikAI` — `SPELL_IMMUNE_ALL` (boss_gothik.cpp:171);
- `npc_malfurionAI` — `SPELL_SPIRIT_SPAWN_IN` (sunken_templeScripts.cpp:91);
- vmangos `npc_commander_felstromAI` — `DoCastSpellIfCan(m_creature, 3488, true)` (duskwood.cpp:325), where
  `true` reaches vmangos's own `CastFlags` as `CF_INTERRUPT_PREVIOUS` (0x001), not `CF_TRIGGERED`.

### Evidence it is a bug

- The constant's own name and comment ("Legacy bool support") say triggered; nobody spells
  "interrupt my own cast" as `TRIGGERED_OLD_TRIGGERED`.
- The same scripts write `CAST_TRIGGERED` wherever they reach `DoCastSpellIfCan` through its own
  flag set, and `npc_ruul_snowhoofAI` casts the very same shapechange untriggered on purpose at
  waypoint 34 (`DoCastSpellIfCan(m_creature, SPELL_RUUL_SHAPECHANGE)`), which would make the Reset
  flag pointless if an untriggered cast were meant.

### Fixed here

The Rust casts each of these triggered, as meant: `RuulSnowhoofAi::reset`
(`crates/content/src/kalimdor/ashenvale.rs`), `AnubisathDefenderAi::update`,
`EyeOfCthunAi::wipe` and `CthunBodyAi::just_died`
(`crates/content/src/kalimdor/temple_of_ahnqiraj.rs`), `GothikAi::aggro`
(`crates/content/src/eastern_kingdoms/naxxramas.rs`), `MalfurionStormrageAi::reset`
(`crates/content/src/eastern_kingdoms/sunken_temple.rs`, which had cast the fade-in untriggered)
and the Felstrom resurrection (`crates/content/src/eastern_kingdoms/duskwood.rs`).
Test: `malfurion_fades_in_on_a_triggered_cast`.

---

## U201 — A spell list's blocking roll casts every eligible spell after the rolled one

**Files:** `src/game/AI/BaseAI/UnitAI.cpp`
**Symbols:** `UnitAI::UpdateSpellLists`
**Severity:** Functional. A creature driven by a `creature_spell_list` can fire several of its
blocking (one-per-turn) spells in the same 1.2-second turn instead of one: every instant blocking
spell positioned after the rolled one goes off as well, and a priority list (every probability
0) casts all of its eligible instants at once.

### What happens

The blocking pick is a do-while around a walk of the shuffled eligible spells. Each entry is cast
when `spellRoll < probability`, and `spellRoll -= probability` runs for every entry, cast or not.
Once `spellRoll` drops below the rolled entry's probability it goes negative, and a negative roll
is below every later entry's probability too, so the inner `for` casts every remaining entry. The
`success` flag is only read by the outer `while`, after the inner walk has finished. A priority
list starts at `spellRoll = -1`, below every probability of 0, so it casts each eligible entry in
turn. An untriggered cast with a cast time stops the later ones (`CAST_FAIL_IS_CASTING`), but
instants all land.

### Evidence it is a bug

- The comment above the loop states the intent: "loop until either one spell was cast
  successfully or ran out of eligible spells". The non-blocking list exists exactly for spells
  meant to go off together with the turn's one blocking spell.
- The `sum == 0` comment says a priority list "will hit first eligible spell", which describes a
  single pick, not every eligible spell.

### Fixed here

`spell_list::blocking_attempt_order` (`crates/world-core/src/spell_list.rs`) keeps upstream's
retry order: the rolled entry, then the ones after it, then the ones the first pass skipped.
`tick_spell_lists` (`crates/world-core/src/world.rs`) casts down that order and stops at the first
cast that goes off. Test:
`a_refused_blocking_spell_list_roll_retries_the_next_eligible_spell_only`.

---

## U202 — An ownerless ritual's first user keeps channeling after it fires

**Files:** `src/game/Entities/GameObject.cpp`
**Symbols:** `GameObject::TriggerSummoningRitual` (:2472-2509)
**Severity:** Functional. The first player to use an ownerless summoning-ritual object (a DB-placed
altar such as the Blackrock Altar 175706 that starts the Pyroguard Emberseer event) is left
channeling the ritual's anim spell after the ritual completes, while every other participant's
channel ends.

### What happens

`TriggerSummoningRitual` picks the caster: the object's owner, or, for an ownerless object, its
first user (`m_firstUser`). It finishes the owner's channel only in the `else` arm of
`if (!owner)`, then walks the unique users finishing each channel but skips the one whose guid is
the caster's (`if (m_UniqueUser == caster->GetObjectGuid()) continue;`). For an owned portal the
skipped user is the owner, whose channel was already finished. For an ownerless altar the skipped
user is the first user, whose channel nothing finishes: it keeps running to its full duration.

### Evidence it is a bug

- The skip exists to avoid finishing the owner's channel twice ("finish owners spell" just above):
  it only makes sense when the caster is the owner.
- The first user channels the same anim spell (`GameObject::Use`, `CastSpell(player, animSpell,
  TRIGGERED_NONE)`) as every other participant, and the ritual that channel feeds is over; nothing
  about being first makes that participant's channel outlive the ritual.

### Fixed here

`MapState::finish_ritual_if_ready` (`crates/world-core/src/world.rs`) finishes every participant's
channel, the first user's included, whether or not the object has an owner. Test:
`a_completed_ownerless_ritual_ends_its_first_users_channel_too`.

---

## U203 — The Four Horsemen raise both Shield Walls at the pull

**Files:** `src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/naxxramas/boss_four_horsemen.cpp`
**Symbols:** `boss_lady_blaumeuxAI`, `boss_alexandros_mograineAI`, `boss_thane_korthazzAI`,
`boss_sir_zeliekAI` (constructors and `ExecuteAction`, `*_SHIELD_WALL_50` / `*_SHIELD_WALL_20`)
**Severity:** every Horseman casts Shield Wall (29061, 75% less damage taken) the moment the fight
opens and again as soon as the first one is accepted, instead of once at 50% and once at 20%
health; the raid never sees the mid-fight damage-reduction windows the encounter is built around.

### What happens

```cpp
AddTimerlessCombatAction(BLAUMEUX_SHIELD_WALL_50, true);
AddTimerlessCombatAction(BLAUMEUX_SHIELD_WALL_20, true);
...
case BLAUMEUX_SHIELD_WALL_50:
    if (DoCastSpellIfCan(nullptr, SPELL_SHIELDWALL) == CAST_OK)
        DisableCombatAction(action);
    break;
```

A timerless combat action enabled by default is ready from the first combat tick; nothing gates
these two on health, so both run at the pull.

### Evidence it is a bug

- The action names (`_50`, `_20`) state the thresholds, and nothing else would distinguish two
  otherwise identical actions.
- Before the Naxxramas rework (e24155ae0) the shared horseman base gated the same cast on
  `GetHealthPercent() <= m_healthPercentageCheck`, starting at 50 and lowered by 30 on each
  accepted cast: 50% then 20%.

### What this port does

`HorsemanAi::update` (`crates/content/src/eastern_kingdoms/naxxramas.rs`) casts the first Shield
Wall once health is at or below 50% and the second at or below 20%, each retried while he is
mid-cast. Test: `a_horsemans_shield_walls_wait_for_half_and_a_fifth_health`.

---

## U204 — An item cast whose slot names no category ignores its category cooldown

**Files:** `src/game/Entities/Object.cpp`, `src/game/Entities/Player.cpp`
**Symbols:** `WorldObject::IsSpellReady` (:2702-2746), `Player::AddCooldown` (:20196-20218)
**Severity:** Functional. An item whose spell slot leaves `spellcategory` at 0 while its spell has
a shared category recovery (Thunder Ale 2686, Southshore Stout 3703 and the other drinks of spell
11007/11008/11009, category 59, 10 s) can be used again at once: the category recovery the first
use started is never read for the second.

### What happens

`Player::AddCooldown` overrides the spell's category with the item slot's only when the slot names
one (`if (Spell.SpellCategory) spellCategory = Spell.SpellCategory;`), so the drink's use records
category 59. `IsSpellReady`, asked about the next use with the same item prototype, takes the
slot's category unconditionally (`spellCategory = Spell.SpellCategory;`), reads 0, and skips the
category check altogether.

### Evidence it is a bug

- The two functions read the same item slot to decide the same category; the one that records the
  cooldown and the one that checks it disagree on what a 0 slot means, so the check cannot see the
  recovery that was just recorded.
- The comment on the `IsSpellReady` override reads "overwrite category by provided category in item
  prototype during item cast if need": a slot that names no category gives no reason to.

### What this port does

`MapState::spell_ready` (`crates/world-core/src/world.rs`), the one `IsSpellReady` every caster
asks, keeps the spell's own category when the item slot names none, as `AddCooldown` does. Test:
`an_item_slot_naming_no_category_keeps_the_spells_category_cooldown`.

---

## U205 — Life Tap's health check prices the tap at nothing and lets it spend the last hit point

**Files:** `src/game/Spells/Spell.cpp`,
`src/game/Spells/Scripts/Scripting/ClassScripts/Warlock.cpp`
**Symbols:** `Spell::CheckPower` (:6373-6387), `Spell::CheckCast` (:5150, :6002),
`LifeTap::OnCheckCast` (:67-80), `Spell::TakePower` (:4379-4389), `Unit::ModifyHealth` (:8062-8074)
**Severity:** Functional. A warlock whose health equals the value of the Life Tap he casts (a
level 1 warlock at 20 health tapping rank 1, any warlock whose Plagueheart-trimmed cost matches his
health) taps his health down to 0 without dying: he stands alive at 0 health.

### What happens

Life Tap spends health (`powerType` `POWER_HEALTH`, `manaCost` 0 in every rank). `CheckCast` asks
`CheckPower` (:5150) before its last arm, `OnCheckCast` (:6002), and `CheckPower` prices the cast
with `CalculatePowerCost`, which reads the DBC's 0: its `POWER_HEALTH` arm,
`if (m_caster->GetHealth() <= m_powerCost) return SPELL_FAILED_CASTER_AURASTATE;`, compares the
health with 0 and never refuses. Only afterwards does `LifeTap::OnCheckCast`'s non-strict pass set
the real cost (`SetPowerCost(dmg)`), having refused only a value strictly greater than the health
(`SPELL_FAILED_FIZZLE`). At equality the cast goes off and `TakePower` calls
`ModifyHealth(-m_powerCost)`, which clamps at 0 with `SetHealth(0)` and kills nobody.

### Evidence it is a bug

- `CheckPower`'s `POWER_HEALTH` arm exists for exactly this ("health as power used - need check
  health amount") and refuses at equality: it means that a health cost may never take the last
  hit point. Life Tap, the one health-cost spell a player casts, is priced after that arm has run,
  so the arm can never fire for it.
- `ModifyHealth` is not a damage path: a unit it drops to 0 never reaches `Unit::DealDamage`'s
  death handling, so the warlock is left alive at 0 health — a state nothing else produces.

### Fixed here

`MapState::life_tap_refusal` (`crates/world-core/src/world.rs`) runs the health-as-power check with
the real (Plagueheart-folded) cost at the cast gate: `SPELL_FAILED_CASTER_AURASTATE` when the
health is at or below it, after `LifeTap::OnCheckCast`'s `SPELL_FAILED_FIZZLE`. Test:
`life_tap_fizzles_at_the_cast_gate_when_health_cannot_pay`.

---

## U206 — A protection warrior's random gear never includes a bow, gun or crossbow

**Files:** `src/modules/PlayerBots/playerbot/RandomItemMgr.cpp`,
`src/modules/PlayerBots/sql/world/classic/ai_playerbot_weightscales.sql`
**Symbols:** `RandomItemMgr::CalculateStatWeight` (the weapon-DPS arm :1650-1670, the tank speed caps
:2087-2091), `RandomItemMgr::ShouldEquipWeaponForSpec` (:591-611)
**Severity:** Functional. Factory-built warriors (and rogues) leave the ranged slot empty: no shot to
pull with, no ammo bought, and a tank whose ranged pull is the opening move of every dungeon pack has
to walk into the pack instead.

### What happens

`ShouldEquipWeaponForSpec` lets every warrior spec carry `BOW`, `CROSSBOW` and `GUN` in the ranged
slot, but the stat weight that decides whether one ever reaches the equip cache is zero for nearly
all of them, twice over:

- The weapon-DPS arm weighs a ranged weapon's DPS by the scale's `rgddps` entry, and only the three
  hunter scales list one. Every warrior and rogue scale has `mledps` and no `rgddps`, so a bow's DPS
  counts for nothing; a vanilla bow or gun below level 40 carries no stats and no random property, so
  its weight is 0 and the equip cache drops it (`statWeight == 0 → continue`).
- For the protection scale (spec 3) the tank-weapon speed cap,
  `if (!isWhitelist && spec == 3 && proto->IsWeapon() && proto->Delay > 2300) return 0;`, tests
  `IsWeapon()`, which is true for ranged weapons, and no bow, gun or crossbow swings at 2.3 s or
  faster (2.5-3.2 s). So even a bow with stats is zeroed for a protection warrior.

### Evidence it is a bug

The cap is a tank's melee-swing preference (fast one-handers for threat); the same spec's
`ShouldEquipWeaponForSpec` arm lists the ranged types it wants, which the cap and the missing weight
then make unreachable. Measured on the classic world DB: of the 47 bows, guns and crossbows with a
required level of 1-25, one has a stat (Ranger Bow, +1 agility) and none has a random property.

### Fixed here

`ranged_dps_stat` (`crates/playerbot/src/itempool/stat_weight.rs`) weighs a ranged weapon's DPS by
`mledps` when the scale lists no `rgddps` (a wand stays on `rgddps`), and the protection speed cap
applies to melee weapons only. Tests: `a_protection_warrior_weighs_a_plain_bow_by_its_dps`,
`the_tank_speed_cap_still_rejects_a_slow_melee_weapon_but_not_a_bow`,
`a_protection_warrior_wants_a_plain_bow_in_its_ranged_slot`.

---

## U207 — Uncharm rebuilds the motion of the wrong charms

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::Uncharm` (:11567-11592), against `Unit::TakeCharmOf` (:11413)
**Severity:** Functional. A feared or confused creature freed from a plain charm keeps the pet's
follow on its former charmer instead of fleeing or staggering, and a creature that kept its own AI
through the charm has its own motion master wiped and re-initialized when it is freed.

### What happens

`TakeCharmOf` swaps in `PetAI` (and a fresh threat list) when the creature's template does NOT carry
`CreatureStaticFlags2::ACTION_TRIGGERS_WHILE_CHARMED`:

```cpp
bool changeAI = !static_cast<Creature*>(charmed)->GetSettings().HasFlag(CreatureStaticFlags2::ACTION_TRIGGERS_WHILE_CHARMED);
```

`Uncharm` names its variable the same but drops the negation, and only for creatures:

```cpp
bool changeAI = charmed->IsCreature() && static_cast<Creature*>(charmed)->GetSettings().HasFlag(CreatureStaticFlags2::ACTION_TRIGGERS_WHILE_CHARMED);
if (changeAI) { StopMoving(true); GetMotionMaster()->Initialize(); MoveConfused() / MoveFleeing(...) }
```

So the motion rebuild runs exactly for the charms that never changed the creature's AI or motion,
and is skipped for every charm that ran `PetAI` (its follow/stay/chase generators stay on the stack
of the freed unit) and for a charmed player, who also ran a charm AI.

### Evidence it is a bug

Both lines came in together with commit f8ce5c311 ("Refactor PetAI"), which replaced the old
condition `if (!IsPossessCharmType(spellId))` — rebuild for every plain (non-possess) charm, players
included — with this flag test. The rebuild exists to tear down the movement the charm AI pushed
("We are effectively rebuilding motion master contents: confused > fleeing > panic"); a creature
that kept its own AI has no charm movement to tear down. The `TakeCharmOf` side of the same commit
reads the flag the right way round.

### Fixed here

`MapState::uncharm` (`crates/world-core/src/world.rs`) rebuilds the motion for a plain charm whose unit
did not keep its own AI (`!possess && !keeps_own_ai_while_charmed`), creatures and players alike,
through `rebuild_uncharmed_motion`: stop, empty the motion master, then confused over fleeing (a
fear's caster, else the former charmer). Test: `an_uncharmed_feared_creature_flees_instead_of_heeling`.

---

## U208 — Uncharm turns away the freed creature's enemies instead of its friends

**Files:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::RemoveUnattackableTargets` (:11734-11766), reached from `Unit::Uncharm` (:11625)
**Severity:** Functional. When a charm on a creature ends, every creature still attacking it that it
may attack (a hostile mob, a hunter's pet) is made to stop attacking it and drops it off its threat
list, while a creature attacking it that is its own ally again keeps swinging at it.

### What happens

`RemoveUnattackableTargets` collects the creatures that should stop fighting the freed unit from
two places. Its threat-list loop keeps the ones the unit may NOT attack:

```cpp
if (!CanAttack(attacker))
    friendlyTargets.insert(attacker);
```

Its attackers loop, directly above it under the comment "first find friendly target", drops the
negation:

```cpp
if (CanAttack(attacker))
    friendlyTargets.insert(attacker);
```

Every unit in `friendlyTargets` then gets `AttackStop(true, true)` and
`modifyThreatPercent(this, -101)`. So a creature that attacked the charmed unit and is still its
enemy is pulled out of the fight, and one the uncharm has made its friend again keeps attacking it.

### Evidence it is a bug

- The set is named `friendlyTargets`, the comment says "first find friendly target", and the
  sibling loop over the threat list, filling the same set for the same purpose, tests `!CanAttack`.
- The function exists to clear out the fights the faction change made impossible (the same job
  `CharmInfo::ProcessUnattackableTargets` does at the charm's start, with `!m_unit->CanAttack` in
  both of its arms). Turning away a unit that can still legitimately fight the freed creature has no
  purpose.
- The asymmetry predates the function: commit 688447e3b ("Generalize Uncharm unattackable targets")
  moved the two loops out of `Uncharm` verbatim.

### Fixed here

`MapState::remove_unattackable_targets` (`crates/world-core/src/world.rs`) reads both loops as
`!CanAttack`: a creature attacking the freed unit, or on its threat list, that the unit may not
attack stops attacking (and casting) and drops it off its threat list; one it may still attack
fights on. `MapState::uncharm` calls it for a freed creature that is not its master's own pet. Test:
`an_uncharm_turns_away_the_allies_that_fought_the_charmed_creature`.

---

## U209 — A new channel breaks the generic cast only when an auto-repeat runs

`Unit::SetCurrentCastedSpell` (`classic/src/game/Entities/Unit.cpp`), in its
`CURRENT_CHANNELED_SPELL` arm, says "channel spells always break generic non-delayed and any
channeled spells". The code under that comment reads the wrong slot:

```cpp
if (Spell const* genericSpell = m_currentSpells[CURRENT_AUTOREPEAT_SPELL])
    if (!genericSpell->m_spellInfo->HasAttribute(SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING))
        InterruptSpell(CURRENT_GENERIC_SPELL, false);
```

So a channel started while a generic cast runs breaks that cast only if an auto-repeat spell also
happens to be running. Otherwise the two run side by side: the caster holds a cast bar and a channel
at once.

### Evidence it is a bug

- The comment above the block says the channel always breaks the generic spell, and the local is
  named `genericSpell`, holding the auto-repeat slot.
- The attribute test is on that local, and `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING` is what exempts
  the spell in the generic slot from every other break in this function.
- The `CURRENT_AUTOREPEAT_SPELL` arm of the same switch breaks the generic slot directly, and the
  `CURRENT_GENERIC_SPELL` arm breaks the channel slot, reading the slot it means to.

### Fixed here

`CastSlot::breaks_generic_cast` (`crates/world-core/src/world/cast_state.rs`) has a new channel break
the generic slot whatever the auto-repeat slot holds, a `TRIGGERED_CHANNEL_ONLY` cast and the
channelled ritual helper's included. The attribute test is on the spell in the generic slot, as the
arm means it, and answers itself: a spell carrying `SPELL_ATTR_EX4_ALLOW_CAST_WHILE_CASTING` takes no
generic slot (`m_ignoreConcurrentCasts`). Tests: `a_channel_only_cast_takes_over_from_a_running_cast`,
`casts_allowed_while_casting_keep_clear_of_the_bar`.

---

## U210 — A channel-only cast still runs its targetless, gameobject and item effects

`TRIGGERED_CHANNEL_ONLY` is declared "Only starts channel and no effects", and `Spell::CheckCast`
sets `m_partialApplicationMask = EFFECT_MASK_ALL` with the comment "no effects to be executed but
spell needs to go through". That mask is only ever applied in `Spell::AddUnitTarget` and
`Spell::AddDestExecution` (`classic/src/game/Spells/Spell.cpp`). `FillTargetMap` fills
`m_targetlessMask`, and `AddGOTarget` and `AddItemTarget` store their effect masks, without it, so
`Spell::DoAllTargetlessEffects(false)` and the gameobject and item `DoAllEffectOnTarget` overloads
still execute those effects for a channel-only cast.

### Evidence it is a bug

- The flag's own comment and the mask's comment both say no effect runs.
- The only caller is the summoning ritual's `GameObject::Use`, which casts the summoner's own spell
  on each helper for its animation (`player->CastSpell(player, GetSpellId(),
  TRIGGERED_CHANNEL_ONLY)`). Any such effect would run once per helper, on top of the summoner's
  cast and the ritual's own `TriggerSummoningRitual`.

### Fixed here

`finish_channel_only_cast` (`crates/world-core/src/world/cast_state.rs`) runs no effect of any kind:
the gathered units, and the gameobjects the cast would have processed, are only entries that time
its finish and name its channel. Test: `a_channel_only_cast_fills_its_target_map`.

---

## U211 — `CharmInfo` saves a chase's gait as the creature's default

`CharmInfo::SetCharmState` saves `SetWalk(m_unit->IsWalking())` and `CharmInfo::ResetCharmState`
restores it with `Creature::SetWalk(GetWalk(), true)` (`classic/src/game/Entities/Unit.cpp`). The
save reads `MOVEFLAG_WALK_MODE`, which `MoveSplineInit::Launch` rewrites from whichever spline ran
last. The restore writes `UNIT_STAT_RUNNING`, the creature's default gait, because `asDefault` is
true.

### Evidence it is a bug

- A patroller's default is walking, and it walks its path with
  `init.SetWalk(!creature.hasUnitState(UNIT_STAT_RUNNING))`. A chase launches with the walk bit
  clear, without touching `UNIT_STAT_RUNNING`.
- Mind Control on a creature in a fight therefore saves "running". After the uncharm the creature
  carries `UNIT_STAT_RUNNING` and runs its patrol until something else sets its gait, although it
  never ran by default.
- The same creature charmed out of combat walks its patrol after the uncharm.

### Fixed here

`take_charm_of_with` (`crates/world-core/src/world.rs`) saves the creature's default gait, so
`uncharm` restores what the creature had before the charm. Test:
`an_uncharm_gives_the_creature_back_its_gait`.

---

## U212 — A player charmed into a formation keeps its slot past a dead charmer

`Unit::Uncharm` (`classic/src/game/Entities/Unit.cpp`) frees the charmed unit's formation slot only
through the charmer's own: `if (GetFormationSlot()) GetFormationSlot()->GetFormationData()->
Remove(charmed);`. `PlayerAI::JustGotCharmed` added the player through the same slot, but a charmer
that died in between has already given its slot up in `FormationData::OnDeath`
(`creature->SetFormationSlot(nullptr)`, `classic/src/game/Maps/SpawnGroup.cpp`).

### Evidence it is a bug

- The test reads the charmer, while what must end is the player's own slot, which
  `FormationData::Remove(Player*)` finds from the player.
- A killed charmer is how Mind Control usually ends. The player then keeps its
  `SPAWN_GROUP_FORMATION_SLOT_TYPE_PLAYER` slot after the charm: `FormationData::Add(Player*)`
  refuses a later charm into another formation because `GetFormationSlot()` is still set, and
  `SetFollowersMaster` keeps ordering the free player's motion master whenever the formation changes
  master.

### Fixed here

`leave_formation_after_charm` (`crates/world-core/src/world.rs`) gives a freed player's slot up
whatever became of the charmer. Test: `a_freed_player_gives_its_slot_up_past_a_dead_charmer`.

---

## U213 — A game object's reflected spell reads a null unit caster

`Spell::AddUnitTarget` (`classic/src/game/Spells/Spell.cpp`) decides a reflected spell's fate with
`!m_originalCasterGUID.IsUnit() && (!m_caster->IsInCombat() || !m_caster->IsAttackedBy(target))`. A
game object casting with no temporary caster (`GameObject::CastSpell(nullptr, victim, …)`) has
`m_caster == nullptr`: the constructor's `dynamic_cast<Unit*>` of the object. The first half of the
test holds for every such cast, so any reflectable spell of its that a reflector turns back reads
through the null pointer.

### Evidence it is a bug

- `m_caster` is treated as nullable by the arm's own else branch, a few lines below: `if (m_caster)`
  and `|| !m_caster` guard the same reflect.
- `Spell::ProcReflectProcs` opens with `if (!m_caster) return;`, and the negating arm passes
  `nullptr` as the proc's attacker: the case was meant to work.
- An object has nobody to turn the spell back on, so the only sane outcome is the negation the arm
  describes.

### Fixed here

`reflect_negating_object` (`crates/world-core/src/world/cast_state.rs`) answers the negation for a
cast with no unit caster. Test:
`a_game_objects_reflected_spell_is_negated_unless_its_caster_is_fought`.

---

## U214 — `CasterAuraState` is never checked at a cast

`Spell::CheckCast` (`classic/src/game/Spells/Spell.cpp`) has no arm for the spell's
`CasterAuraState` column. The column's only reader in the core is
`Player::IsNeedCastPassiveLikeSpellAtLearn` (`classic/src/game/Entities/Player.cpp`), which decides
whether a passive is applied at learn time. So the server takes the client's word for every ability
the column gates: a client that sends Revenge, Riposte, Mongoose Bite or Counterattack with no window
open gets it cast. The 24 live rows also hold Berserking and Judgement.

### Evidence it is a bug

- Overpower, the one reactive ability not on the column, is gated: `CheckCast`'s combo-point arm
  answers `SPELL_FAILED_CASTER_AURASTATE` for it ("warrior not have real combo-points at client side
  but use this way for mark allow Overpower use"). The same refusal for its siblings is missing, not
  decided against.
- The vmangos core, the other 1.12 reference, refuses it in `Spell::CheckCast`:
  `if (m_spellInfo->CasterAuraState && m_casterUnit && !m_casterUnit->HasAuraState(…)) return
  SPELL_FAILED_CASTER_AURASTATE;`.
- The client greying the button out checks nothing a modified client does not choose to, and the
  abilities are cheap and strong because they are tied to the window.

### Fixed here

`begin_cast_with_trade_slot` (`crates/world-core/src/world/cast_state.rs`) refuses a cast the client
or a bot's brain asks for while the caster lacks the state. The bots' rotations lean on it: `can_cast`
does not read the column, so Revenge sits in a rotation waiting on this refusal. The server's own
casts stay exempt, as a script casting Revenge has no button to be greyed. Test:
`a_server_cast_is_not_held_to_the_casters_aura_state`.

---

## U215 — Uncharm frees a slot through the charmer's formation

**Files:** `src/game/Entities/Unit.cpp`, `src/game/Maps/SpawnGroup.cpp`
**Symbols:** `Unit::Uncharm` (:11671-11674), `FormationData::Remove(Creature*)` (:1292-1332),
`FormationData::OnDeath` (:1034-1061)
**Severity:** Functional. A creature of one formation freed by a member of another leaves a formation
with no master and nobody promoted, while the charmer's formation hands its lead on for no reason.

### What happens

`Uncharm` asks the charmer's slot for the formation:

```cpp
if (GetFormationSlot())
{
    GetFormationSlot()->GetFormationData()->Remove(charmed);
}
```

`Remove` and `OnDeath` then mix the two. The slot they read is the freed creature's
(`creature->GetFormationSlot()`), which belongs to the creature's own formation, but everything else
is `this`, the charmer's: `IsOutOfCombat()`, `m_masterDied`, `TrySetNewMaster()`, `m_lastWP` and the
`KEEP_CONPACT` re-spacing.

### Evidence it is a bug

- `OnDeath` empties a slot of formation B and promotes in formation A. If the freed creature led B,
  B keeps a dead slot 0 with live followers and nobody calls `TrySetNewMaster` on it, so they stand
  masterless until something resets it.
- A lost nobody, yet `TrySetNewMaster` runs `StopFollower` on it and restarts its master's movement
  through `SetMasterMovement`.
- `Add` and `Remove` for a player go through the charmer's formation correctly: the player's slot is
  in it. Only a creature can hold a slot of a different one.

### Fixed here

`leave_formation_after_charm` (`crates/world-core/src/world.rs`) keeps upstream's gate on the charmer
holding a slot, and frees the creature's slot in the creature's own formation. The lead passes on
there, at once out of combat and at the group's arrival home otherwise. Tests:
`an_uncharm_passes_the_lead_on_in_the_freed_creatures_own_formation`,
`a_master_freed_in_its_groups_fight_hands_the_lead_on_at_home`.

---

## U216 — A critter holds a dungeon group in combat

**Files:** `src/game/Entities/Unit.cpp`, `src/game/Combat/HostileRefManager.cpp`, `src/game/Combat/CombatManager.cpp`
**Symbols:** `Unit::CasterHitTargetWithSpell` (:6005-6041), `HostileRefManager::threatAssist` (:39-67), `CombatManager::Update` (:77-101), `Unit::SelectHostileTarget` (:8690-8805)
**Severity:** Functional. A warrior's Demoralizing Shout (or any hostile area spell) that reaches a
passive critter keeps the warrior — and the healer who heals him — in combat for as long as the
critter lives: no eating, no drinking, no mounting, and a group leader that waits for nobody to be
in combat waits on it. Derived from code reading, not reproduced live against the C++ server.

### What happens

A hostile area spell that lands on the critter engages it like any target:
`CasterHitTargetWithSpell` → `target->AddThreat(realCaster)` + `target->SetInCombatWithAggressor`.
A passive critter takes no victim but is in combat with the caster on its threat list. Every heal on
the caster then adds to that list (`threatAssist` walks every creature whose list holds the healed
unit), the healer included. The critter never leaves combat: its `SelectHostileTarget` always finds
a target on the list (so no evade), and `CombatManager::Update`'s leash is "disabled in instances
except for players in BGs". The player's own combat exit needs `getHostileRefManager().getSize() == 0`,
which the critter's reference never allows.

### Fixed here

A critter's threat reference holds nobody in combat (`MapState::holds_hostile_reference` skips it,
`idle_critter`), so the group leaves combat when its fight ends. Live in R13 the same Rat (spell 1160
on it, from the tank) held the tank and the healer in combat after every fight in the mine. Tests:
`a_critter_holds_nobody_in_combat`. Separately (this port's own defect, not upstream's): a creature
that had dropped out of both combat records while its list stood now rejoins its combat on the next
`SelectHostileTarget` (`a_creature_holding_a_threat_list_is_in_combat`).


## U217 — A formation event takes a follower out of its fight or its charm

**Files:** `src/game/Maps/SpawnGroup.cpp`, `src/game/MotionGenerators/MotionMaster.cpp`
**Symbols:** `FormationData::SetFollowersMaster` (:767-808), `MotionMaster::MoveInFormation` (:368-386)
**Severity:** Functional. A formation member fighting or charmed when a slot of its formation fills
or the lead changes stops chasing its victim, or walks away from its charmer.

### What happens

`SetFollowersMaster` tests only that the follower is alive and not already on a formation generator:

```cpp
if (setMgen)
{
    follower->GetMotionMaster()->Clear(false, true);
    follower->GetMotionMaster()->MoveInFormation(currentSlot, true);
    currentSlot->GetRecomputePosition() = true;
}
```

`Clear(false, true)` empties the whole stack, chase included, and nothing puts the chase back until
the creature next starts an attack.

### Evidence it is a bug

- `SetFormationSlot` runs this whenever any member respawns, so one respawn in a long fight stops every
  fighting follower of the group from closing on its victim.
- `TrySetNewMaster` is careful about the same fight: `OnDeath` defers it to arrival home while the
  group is in combat.
- The `UNIT_STAT_LOST_CONTROL` gate in `MoveInFormation` does not cover a plain charm, so a charmed
  follower is taken off the `PetAI` follow its charmer gave it and walks back to the formation.
- The gate also comes too late for a feared follower: its fear generator is already gone by then.

### Fixed here

`seat_idle_formation_followers` (`crates/world-core/src/world.rs`) passes over a follower with a master
or under a crowd control, and `MotionMaster::set_formation_follow`
(`crates/world-core/src/motion/motion_master.rs`) replaces the default movement under whatever is pushed
over it, so a fight ends on the slot. Tests:
`a_fighting_follower_keeps_its_chase_over_its_idle_formation_slot`,
`a_charmed_follower_stays_on_its_charmer`.

---

## U218 — A creature leaving a formation at the uncharm loses its crowd-control motion

**Files:** `src/game/Entities/Unit.cpp`, `src/game/Maps/SpawnGroup.cpp`
**Symbols:** `Unit::Uncharm` (:11567-11592, :11671-11674), `FormationData::Remove(Creature*)` (:1324)
**Severity:** Functional. A confused or feared creature freed by a charmer that holds a formation slot
walks its default movement with the aura still on it.

### What happens

`Uncharm` rebuilds the motion master with the crowd control on top ("We are effectively rebuilding
motion master contents: confused > fleeing > panic"), and further down hands the creature to its
formation:

```cpp
if (GetFormationSlot())
{
    GetFormationSlot()->GetFormationData()->Remove(charmed);
}
```

`Remove` ends in `creature->GetMotionMaster()->Initialize()`, which clears every generator and puts
back the default one, so the `MoveConfused` or `MoveFleeing` just pushed is gone.

### Evidence it is a bug

- `Uncharm`'s comment names the rebuild as the point of the block, and nothing runs after `Remove` to
  put the crowd control back.
- The aura stays on the creature, so its client shows it confused or feared while it walks its path.

### Fixed here

`Unit::uncharm`'s port (`crates/world-core/src/world.rs`) frees the slot first and then runs
`rebuild_uncharmed_motion` for a creature that left a formation, whatever the charm was. That is
`Remove`'s `Initialize` with the crowd control put back on top. Test:
`leaving_a_formation_at_the_uncharm_keeps_the_crowd_control_motion`.

---

## U219 — The auto-repeat re-check for a cast that resets nothing always passes

**File:** `src/game/Entities/Unit.cpp`
**Symbols:** `Unit::_UpdateAutoRepeatSpell` (:4140-4153), `Unit::IsNonMeleeSpellCasted` (:4343-4381)
**Severity:** Functional. A hunter's flagged shot (Aimed Shot, Arcane Shot, the stings) winds Auto
Shot up again for 0.5 s on every update of its bar.

### What happens

`_UpdateAutoRepeatSpell` asks a second, stricter question before it interrupts anything:

```cpp
if (IsMoving() || IsNonMeleeSpellCasted(false, false, true))
{
    if (!IsNonMeleeSpellCasted(false, false, true, false, true)) // stricter check to see if we should introduce cooldown or just return
        return;
```

With `forAutoIgnore` set, `IsNonMeleeSpellCasted` skips a spell flagged
`SPELL_ATTR_EX2_DO_NOT_RESET_COMBAT_TIMERS`, then ends on `return forAutoIgnore;`. Every path out of
the function therefore answers `true`, and the early `return` above can never run.

### Evidence it is a bug

- Commit 0b9684399 ("Fix a case of auto-non-interrupting spells interrupting auto spells for 0.5s
  during cast") added the check, and it worked: the function still ended on `return false`.
- Commit 20602b3ea ("Fix autoshot not reinstating 0.5 sec cooldown on stopping") changed that line to
  `return forAutoIgnore` so that moving with no cast at all would reach the wind-up. That also
  undid the earlier fix, whose check has been dead code since.

### Fixed here

`update_auto_repeat` (`crates/world-core/src/world.rs`) keeps both commits' intent. Moving reaches
the wind-up whatever is cast, and a cast counts for it unless flagged; a flagged cast alone holds the
shot and changes nothing else. Test:
`a_cast_or_a_channel_holds_an_auto_repeat_as_the_reference_counts_them`.

---

## U220 — A follower freed from a charm loses its formation motion

**Files:** `src/game/Entities/Unit.cpp`, `src/game/MotionGenerators/MotionMaster.cpp`
**Symbols:** `Unit::Uncharm` (:11573-11591), `MotionMaster::Initialize` (:68-94),
`FormationData::SetFollowersMaster` (:767-808)
**Severity:** Functional. A formation follower charmed by a unit outside its formation, then freed,
stands where the charm left it, or walks its own spawn data's path, while the formation moves on.

### What happens

`Uncharm` rebuilds the freed creature's motion with `GetMotionMaster()->Initialize()`, which clears
every generator and pushes the one `selectMovementGenerator` picks from the creature's own
`GetDefaultMovementType()`. That is never `FORMATION_MOTION_TYPE`. `FormationData::Remove` runs only
when the charmer itself holds a slot, so a follower charmed by anyone else keeps its slot and loses the
generator that uses it.

### Evidence it is a bug

- Only `SetFollowersMaster` puts a follower back on its slot, and it runs for a formation event: a
  member's arrival or a new master. A formation that loses no member sees none, so the follower stays
  off its slot for as long as the formation stands.
- The creature still owns the slot: `to_string` lists it, and the shape keeps a place for it.

### Fixed here

`rebuild_uncharmed_motion` puts a creature that still holds a slot back on it, under the crowd control
the rebuild restores. Test: `a_follower_freed_from_a_charm_goes_back_to_its_slot`.

`Map::CreatureRespawnRelocation` has the same shape, through the same `Initialize`: a follower turned
back at an unloaded grid. `creature_respawn_relocation` shares the fix. Test:
`a_follower_turned_back_at_a_grid_keeps_its_slot`.

---

## U221 — A low-health flee panics from the creature itself

**Files:** `src/game/AI/BaseAI/UnitAI.cpp`, `src/game/Entities/Unit.h`
**Symbols:** `UnitAI::DoFlee` (:823-837), `Unit::SetInPanic` (:2291)
**Severity:** Minor. A creature that flees at low health mills around the spot it stood on rather than
the spot its attacker stood on.

### What happens

`DoFlee` calls `SetInPanic`, which is `SetFleeing(true, GetObjectGuid(), 0, duration)`: the creature is
its own fear source, so `MoveFleeing` anchors the `FleeingMovementGenerator` on the creature.

### Evidence it is a bug

- vmangos `Creature::DoFlee` (src/game/Objects/Creature.cpp) passes
  `GetVictim()->GetObjectGuid()`: the creature flees its attacker.
- The creature is running in fear of something. The same panic out of a fight has no attacker to name,
  which is what the self source is for.

### Fixed here

`MapState::flee` anchors the flee on the victim when it has one, and on itself otherwise. The
`SetInPanic` callers with no victim (the critter's panic, the flee from a call for help) keep the self
source. Test: `a_timed_flee_runs_around_where_its_victim_stood`.

---

## U222 — A queued melee spell strikes the unit it was queued at, not the swing's victim

**Files:** `src/game/Entities/Unit.cpp`, `src/game/Spells/Spell.cpp`
**Symbols:** `Unit::AttackerStateUpdate` (:2632-2642), `Spell::cast` (:3181-3206)
**Severity:** Functional. A warrior who changes target with Heroic Strike queued hits the old target,
or, once it is out of reach, loses the spell to a white swing at the new one. A creature that has
turned to a new victim strikes the old one the same way.

### What happens

`AttackerStateUpdate` runs `m_currentSpells[CURRENT_MELEE_SPELL]->cast()` on the swing's `pVictim`'s
behalf, but the spell keeps the `m_targets` it was started with. `cast()` then answers for that unit:
its `CheckCast(false)` measures its range, and a refusal leaves the swing to run white at `pVictim`.

### Evidence it is a bug

- vmangos overrides the target at the swing, with `m_targets.setUnitTarget(pVictim)` ahead of `cast()`
  (`Objects/Unit.cpp` :2177-2181), so the spell replaces the swing it was queued on.
- `GetMinMaxRange` answers 0..100 yards for such a spell at its start, so nothing ever asked that the
  queued unit be in reach: the spell is about the swing, not about a unit.

### Fixed here

`cast_melee_slot` and `swing` (`crates/world-core/src/world/cast_state.rs`,
`crates/world-core/src/world.rs`) strike the swing's victim. The unit a spell was cast at still
cancels it by leaving the map, in both cores. Tests: `a_swing_spell_strikes_the_swings_victim`,
`a_players_queued_swing_spell_ends_when_its_target_leaves_the_map`.
