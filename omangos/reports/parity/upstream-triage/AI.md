# AI — upstream triage

counted: 19 of 19

Slice: `src/game/AI`, range `4d42ae0b..ead2f062b`. Oracle read-only (`git show`/`git log` only, HEAD
unmoved). No DBScripts (`SCRIPT_COMMAND_*`) commits fall in this slice — those live under
`src/game/DBScripts`, so the 184-of-758-summons class of bug has no new entries here.

Reachability was measured against live `vanilla` on `127.0.0.1:5432` (SELECT only).

---

## PORT (highest risk first)

| SHA | Subject | Rust counterpart | Risk | Why |
|---|---|---|---|---|
| `94e6e4d23` | EAI: Implement EVENT_T_FRIENDLY_MISSING_BUFF 0x4 field in renamed InCombat to Flags | `crates/world-core/src/world.rs:48916-48926` (`ai::event::FRIENDLY_MISSING_BUFF` arm) | **high** | The commit message says "Old behaviour is the same". **It is not.** Mode 0 changed `DoFindFriendlyMissingBuff(..., false)` → `(..., true)` and mode 2 changed `true` → `false`, i.e. the friend-side combat gate is inverted relative to what the port implements. **All 34 live rows are affected** (32 mode-0, 2 mode-2). See "Port may share the bug" below for the full reading. |
| `f8ce5c311` | [z2835] Refactor PetAI | `crates/world-core/src/world.rs:39141` `pick_pet_autocast` + `:38921` `tick_pets` | **high** | 567-line rewrite of the pet autocast pipeline. The port transcribed the **pre-refactor** `targetSpellStore` shape: build a candidate list, then pick **one at random**. Upstream now builds `nonBlockingSpells` and **casts every one of them** each `UpdateAI`. It also adds: AoE handling (harmful AoE held until the victim is in melee range; positive AoE only in combat — Furious Howl, Thunderstomp), a `ShouldCast` hardcode table (Spell Lock 19244/19647 only vs a casting victim; Dive 23145/23147/23148 and Dash 23099/23109/23110 only when the victim is out of melee; Shell Shield 26064 only in combat below 50 % HP), a full `CheckPetCast` validity gate, an owner→group-member fallback chain (`PickGroupMemberForSpell`, replacing the 10 s `UpdateAllies` poll and `m_AllySet`), area-aura effects in `CanAutoCast`, and **removal** of the old `duration < cooldown` skip for out-of-combat combat spells — which the port still has at `world.rs:~39170`. `MoveInLineOfSight`/`AttackedBy` also gained `GetCombatScriptStatus()` and CC guards. The DB-driven `pet_autocast_spell_list` arm is **unreachable**: `vanilla.pet_autocast_spell_list` has **0 rows**, so that part can be skipped. |
| `13aa63bb4` | Fix compilation warnings. Change Location to Position… | `crates/content/src/world_scripts/triage.rs:68` + `:176-215` | **medium** | Classified on the diff, not the subject: 23 of the 24 files are a mechanical `Location`→`Position` rename, but `npcs_special.cpp` **rewrites `npc_doctorAI`** (the Triage quest, 6622/6624). Upstream now counts living patients and spawns a batch — `urand(2,3)` when none are alive, `urand(1,2)` when one is, none otherwise — and picks the next tick from what it actually spawned (`urand(2000,3000)` / `urand(8000,9000)` / `10000`). The port summons exactly **one** patient on a flat `SUMMON_INTERVAL_MS = 10_000`, which is the pre-commit behaviour. |
| `7cd99ec83` | Strat: Add threat wipe to ice tomb on maleki the pallid | `crates/content/src/eastern_kingdoms/stratholme.rs:90-98` | low | Upstream now does `modifyThreatPercent(pTarget, -100)` inside the successful `SPELL_ICE_TOMB` cast. The port casts and re-arms the timer with no threat change. Boss is ported, so this is a straight one-line carry once a `modify_threat_percent` ctx hook exists. |
| `6b2f8e13e` | Implement script for linkens boomerang return | `crates/content/src/world_scripts/spell_item_vmangos.rs:131-155` (`LinkensBoomerang`) | low | The port's script is vmangos-derived and only implements the **effect-chance** rolls for effects 1 and 2. Upstream's new cmangos script adds an `OnEffectExecute` on **effect 0**: the hit target casts `15713` back at the caster (the boomerang's return). The port has no counterpart for effect 0; the two are additive, not alternatives. |
| `c0279d379` | Port spell_summon_water_elemental from wotlk | *none located* — no `17162` anywhere in `crates/` | low | `OnSummon` → `summon->SelectLevel(caster->GetLevel())`, so the elemental scales to its summoner instead of keeping the template level. **Reachable:** 2 live `creature_ai_scripts` rows cast 17162 as an EAI action-11 (creatures `10419`, `11949`). I did not find any port-side level-matching for summons on this path. |

---

## Port may share the bug

### `94e6e4d23` — the port implements the inverted friend-combat gate, on all 34 live rows

This is the loudest item in the slice.

Upstream **before** this commit (which is exactly what the port transcribed):

```cpp
if (event.friendly_buff.inCombat == 0)      { if (!IsInCombat()) return false;
                                              pList = DoFindFriendlyMissingBuff(r, id, false); }
else if (event.friendly_buff.inCombat == 1)   pList = DoFindFriendlyMissingBuff(r, id, IsInCombat());
else if (event.friendly_buff.inCombat == 2) { if (IsInCombat()) return false;
                                              pList = DoFindFriendlyMissingBuff(r, id, true); }
```

Upstream **at the tip** (`CreatureEventAI.cpp:404-430`):

```cpp
if ((event.friendly_buff.flags & 0x3) == 0)  { … DoFindFriendlyMissingBuff(r, id, true,  true, spawnGroupId); }
else if ((event.friendly_buff.flags & 0x1))    … DoFindFriendlyMissingBuff(r, id, IsInCombat(), spawnGroupId);
else if ((event.friendly_buff.flags & 0x2))  { … DoFindFriendlyMissingBuff(r, id, false, true, spawnGroupId); }
```

`inCombat == true` selects `FriendlyMissingBuffInRangeInCombatCheck`, whose extra clause is
`u->IsInCombat()` (`GridNotifiers.h:945`); `false` selects the `NotInCombat` check, which has no such
clause. So the **friend-must-be-fighting** predicate flipped in both the mode-0 and mode-2 arms.

The port, `crates/world-core/src/world.rs:48922-48926`:

```rust
let friend_must_fight = match mode {
    0 => false,
    2 => true,
    _ => in_combat,
};
```

Post-fix upstream is the exact opposite for modes 0 and 2. The port's doc comment at `:48904-48910`
and the regression test
`missing_buff_gates_the_friend_on_combat_only_in_mode_two_and_admits_the_creature`
(`world.rs:86394` doc / `:86482` fn) deliberately **pin the pre-fix semantics**, so carrying this
means flipping the match *and* rewriting that test — it will not fail loudly on its own.

Measured live shape (2026-08-05, `vanilla.creature_ai_scripts`):

| `event_param5` | rows | effect of the divergence |
|---|---|---|
| `0` | **32** | Port searches all friends; tip requires the friend to be **in combat**. Port **over-fires** — it buffs idle bystanders. |
| `2` | **2** (Crimson Sorcerer 10422 → Arcane Might 17150, Crimson Inquisitor 10426 → 17151) | Port requires the friend to be in combat while the caster is out of it — the port's arm is close to **never firing**; the tip fires freely. |

Two further notes on this commit:

- The new **`0x4` spawn-group bit is unreachable**: every live row has `event_param5` ∈ {0, 2}, none
  sets bit 2. Genuinely inert content — do not build a creature-group plumbing story for it.
- **Do not copy upstream's mode-1 call.** `DoFindFriendlyMissingBuff(r, id, IsInCombat(), spawnGroupId)`
  binds `spawnGroupId` (a `uint32`) to the **4th parameter, which is `bool self`** — so with no group
  flag it passes `self = false` and silently drops the creature from its own candidate list, and it
  never forwards the spawn group at all. That is an upstream regression introduced by this very
  commit. It happens to be harmless here (0 live mode-1 rows), but the correct carry is `self = true`
  plus the group id in the 5th slot. `ScriptedAI::DoFindFriendlyMissingBuff` in `sc_creature.cpp` also
  still has its own `inCombat`/check mapping inverted at the tip — upstream did not fix that one.

### `13aa63bb4` — the Triage rewrite is buried in a "compilation warnings" commit

Called out separately because the subject line actively hides it. `crates/content/src/world_scripts/triage.rs`
matches the pre-commit one-patient-per-10s pacing. Not a correctness bug so much as a difficulty
regression: the tip keeps 2–3 patients alive at a time and tightens the retry to 2–3 s when a spawn
fails, which materially changes whether the quest is completable.

---

## DEFERRED-LAND

| SHA | Subject | Why it can't land yet |
|---|---|---|
| `075438014` | Implement silithus areatrigger with fetchable spawn group by string id | Upstream now has **two** scripts for areatrigger 3146: the old `at_hive_tower` (`areatrigger_scripts.cpp:319`, still present at the tip) and the new `at_southwind_tower` (`silithus.cpp:303`). Live `vanilla.scripted_areatrigger` binds 3146 → **`at_hive_tower`**, and the spawn group the new script fetches (`SILITHUS_HIVE_ASHI_TRAP_AREATRIGGER`) **does not exist** in `vanilla.spawn_group`. The port's `crates/content/src/world_scripts/areatrigger_scripts.rs:396` (`HiveTower`) matches what the DB actually binds. Land when the SQL side ships the group + the rebinding; the new script also adds a quest-1126 gate and `DoBroadcastText(8676)`. |
| `38ad365c8` + `ecddb763a` | PlayerAI: Add check against mandatory target (+ its compile fix) | Adds `SpellData::failureOnNoTarget`, set for spells with `TARGET_FLAG_DEST_LOCATION`, so a null target skips the action instead of casting at nothing. The port's counterpart is `charmed_player_execute_spells` (`crates/world-core/src/world.rs:38787`), which is a **different shape**: it early-returns unless a live victim exists and then casts every shuffled class spell at that one victim. There is no per-spell selector that can return null, so the fixed condition is unreachable. Land it if/when the port grows upstream's per-action `targetFinder` framework. `ecddb763a` is only the header fixup for this commit. |

---

## OUT-OF-SCOPE

| SHA | Subject | Reason |
|---|---|---|
| `3b0d4e84b` | Spell: fix castspell server crash (#819) | One-line null guard: `m_pet->getPetType()` → `(m_pet && …)` for a charmed non-pet creature. Memory-safety class; Rust has no counterpart (`self.sim.controlled.get(pet)` already yields `Option`). Also lands inside `PickSpellWithTarget`, which the port does not have — subsumed by `f8ce5c311` if that is ever carried. |
| `2872ec958` | Code quality : overrides. (#632) | `override` on two destructors plus removal of three `m_instance` members in `boss_bug_trio.cpp` that **shadowed** the parent's. Checked: both parent and child initialised it to `static_cast<ScriptedInstance*>(creature->GetInstanceData())`, so the shadowing was benign — no behaviour change. |
| `0166c81d6` | Various (very minor) fixes suggested by CppCheck | The `src/game/AI` hunk is `if (!IsSelfRooted) { IsSelfRooted = true; }` → `IsSelfRooted = true;`. Provably a no-op. The port has no `generic_creatureAI` counterpart at all (grep for `generic_creature`/`IsSelfRooted` in `crates/` is empty). |
| `b4d553c82` | Fix compilation warnings. ++ on volatile… start change Location to Position | Read in full: the `src/game/AI` half is only `SpawnLocation`/`Location` → `Position` with `m_fX`→`x` renames in BWL and Loch Modan. Pure mechanical, unlike its sibling `13aa63bb4`. |
| `a0b1d499e` | EAI: Remove now redundant error due to spell lists use | Deletes a startup `sLog.outErrorEventAI` when a creature's events are all instance-filtered out. Logging only; control flow is identical. |
| `91de3f826` | [Spell] Rename GreaterInvisibilityMob to DetectThroughInvisibilityMob | Class + registered-name rename (`spell_greater_invisibility_mob` → `spell_detect_through_invisibility_mob`) and a comment listing 32811/32943 (TBC ids, not in classic). No logic change. The port binds `16_380 => GreaterInvisibilityMob` at `crates/content/src/lib.rs:1035` — a rename at most, and the port binds by spell id rather than script name, so even the registration name is moot. |
| `cfadfaf3a` | Refactor: Make function for generating Bitmasks | Verified against `src/game/Globals/FlagConvertibleEnum.h:56-59`: `convertEnumToFlag(x)` is exactly `1 << (x - 1)`, the expression it replaces. Byte-identical semantics, including the `x == 0` UB the old code had. |
| `d13b6a3ba` | AI: Tryfix linux compilation | Two `#include`s added to `PetAI.h`. |
| `2329fc3bc` | Remove a few unneeded includes. | Two `#include`s removed from `PetAI.cpp`/`.h`. |

---

## DATA

| SHA | Subject | Measurement |
|---|---|---|
| `54327c8fa` | Script more on death avenger spells | Adds Frostsaber Cub Death (`15782` → Frostsaber Pride Watcher `7434`, rage `15716`, + the `SAY_RAGE_FALLEN` broadcast). The port's `TribalDeath` (`crates/content/src/world_scripts/spell_scripts.rs:367`, bound at `crates/content/src/lib.rs:870-873`) covers 8603/8655/8894/9144 only. **`15782` is unreachable in this DB**: 0 rows in `creature_ai_scripts` (any of `action1/2/3_param1`), 0 in `dbscripts_on_creature_death`, 0 in `creature_spell_list`. By contrast `8603` (6 rows) and `8894` (2 rows) *are* live, which validates the query. An honest no-op until the SQL side adds the cub's death row — carry the code arm together with that data, not before. |
| `94e6e4d23` (partial) | the `0x4` spawn-group bit | 0 of 34 live event-16 rows set it. Inert content. The rest of this commit is a **PORT**, above. |

---

## Not read

Nothing. All 19 diffs were read in full against `src/game/AI`, including the large ones
(`f8ce5c311` 567 lines, `13aa63bb4` 24 files).

Caveats on what I did *not* do (out of the read-only mandate):

- I did not run `cargo`/tests, so the claim that the port's `friend_must_fight` test pins the pre-fix
  semantics is from reading the test source, not from a mutation run. It is worth a
  `--no-fail-fast` mutation check when the fix lands, per `mutation-check-harness-script`.
- For `c0279d379` I confirmed no `17162` exists in `crates/`, but I did not trace whether the port's
  generic summon path already levels summons to the caster by some other route — the "no Rust
  counterpart" claim is about the script, not about the outcome.
- `f8ce5c311`'s behavioural delta is large enough that the table above is a summary, not a port plan.
  It wants a `parity-verifier` pass over `pick_pet_autocast` / `pet_can_auto_cast` / `tick_pets`
  before anyone transcribes it.
