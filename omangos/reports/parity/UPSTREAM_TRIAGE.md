---
upstream_tip: ead2f062b6884bfc527bc2f6b66c0b840f1c281d (2026-08-04)
anchor: 4d42ae0bfac5b70b6c3f73a6827f57fdf27d32b2 (2026-05-23)
checked: 2026-08-05
---

# Read this first: the ledger's Synced-to SHAs cannot be used

Every per-subsystem `Synced-to` in `UPSTREAM_SYNC.md` is `2137d99`, a commit from the **retired
Eluna fork**. It is not in `cmangos/mangos-classic` history, so the per-row
`git log <Synced-to>..<tip>` the procedure calls for **fails on every row**. It also survives
locally as a leftover object, so `git cat-file -e` succeeds on it and will mislead you.

This triage therefore uses the re-anchored project baseline **`4d42ae0b` (2026-05-23)** — the newest
cmangos commit at or before the old fork baseline's date — uniformly for all rows. Per-row
Synced-to SHAs become meaningful again only as `/port-upstream` bumps them to real cmangos commits.

**136 commits** in `4d42ae0b..origin/master`. Commits touching several subsystems are counted in
each, so the per-subsystem column sums to more than 136.

# Owed work, by subsystem

| Subsystem | Commits | Status |
|---|---|---|
| Spells / auras | 39 | partial |
| Entities (Player/Creature/Item) | 23 | partial |
| AI (BaseAI / EventAI / DBScripts) | 17 | partial |
| ScriptDevAI content | 14 | partial |
| Maps / grids / visibility | 12 | partial |
| Combat | 12 | partial |
| Protocol / opcodes / messages | 11 | partial |
| Inventory / item storage | 9 | partial |
| Death / corpses | 9 | partial |
| Reputation | 8 | ported |
| World tick / runtime | 6 | partial |
| GameObjects | 5 | partial |
| BattleGrounds | 5 | ported |
| NPC interactions | 4 | partial |
| Instancing | 4 | partial |
| Charmed-player AI | 4 | partial |
| Movement / nav / LoS | 3 | partial |
| Trade, Social, Mail, Loot, Groups/guilds, DBC, Auth | 2 each | mixed |
| World events (WorldState) | 1 | ported |

# PORT — highest risk first

The procedure's ordering is combat math, then wire layouts, then movement flags. These are the ones
worth carrying before anything else, and several land squarely on work this campaign just did.

| Commit | Why it matters here | Risk |
|---|---|---|
| `f5bc5acd0` Unit: unify assistance between family and linkage on aggro | **Directly on top of a fix landed this campaign.** `entities__Creature_movement#F3` changed `CallAssistance` from recruiting by creature *family* to recruiting by *faction* — 47,724 spawns that rallied nobody. Upstream has since unified the family and linkage paths to stop them double-firing. Carry this before touching assistance again. | **high** |
| `bbc93ce84` Creature: fix call for help not caching receivers on pull | Same subsystem, same week. Changes *when* the receiver set is computed. | **high** |
| `de8f72993` Unit: fix wrong check for non-weapon spells not getting their % aura | One line: the aura-79 filter tested `GetMeleeDamageSchoolMask(...)` where it must test the **spell's** school. Sanctity aura vs Seal of Righteousness. **Do not carry this as a one-line transcription — see the note below; the port's shape differs and the real question is bigger.** | **high** |
| `7937b5450` + `7d7ed27ad` Spell: SMSG_SPELL_UPDATE_CHAIN_TARGETS, twice, "with more evidence" | **Wire layout**, revised twice. `crates/wire` hand-assembles layouts and byte-verifies against the oracle; a layout upstream changed its mind about twice is exactly where this port has been burned. | **high** |
| `915b940d4` Fix SMSG_SUMMON_REQUEST to send area not zone | Wire content bug — area vs zone id. Trivially checkable against the port's summon-request builder. | medium |
| `356e9beed` Spell: implement SpellCategoryFlags::CooldownIsGlobal | New behaviour, not a fix — a category flag that makes a cooldown global. | medium |
| `2e24a228b` Spell: fix rule mirror for APPLY_AREA_AURA_PARTY + SPELL_ATTR_EX_AURA_UNIQUE | Aura application/removal symmetry; the campaign has an `AURA_STACKING_SWEEP` report this lands on. | medium |
| `89f227e8d` + `478a5e388` skill-up: remove second roll / intellect logic | Skill-up rolls, 98+17 lines in `Player.cpp`. The port has `SkillGain.*`/`SkillChance.*` wired and a `Player_skills` report. | medium |
| `a7ba01274` Fixes "Auto-Shot" spamming clipping itself | The port did auto-shot work (`bot_auto_shoot`, the ranged-pull fixes). | medium |
| `21fb99db3` / `920879bb2` Spell/Targeting: event effect consuming target; TARGET_FLAG_UNIT neutral for CheckTarget | Targeting rules — `Spell_FillTargetMap` has already produced two mis-read findings in this campaign. | medium |
| `60c29a077` Move AURA_INTERRUPT_FLAG_ITEM_USE to spell code | Interrupt-flag placement, interacts with stealth/invis attrs. | medium |
| `df5440ac6` Fix Ruthlessness bug with Slice and Dice | Named talent interaction. | low |
| `90f155e1c` Fix buggy display of aura max duration on refresh | Client-visible duration on refresh. | low |

## `de8f72993` — RESOLVED 2026-08-05: NO-OP as a carry, but it found a P0

Verified in full. **Two of my own premises above were wrong, and the correction matters:**

1. **`de8f72993` is already in the pinned oracle** — it is 133 commits behind `ead2f062`, and
   `git log -L` on the line confirms it is the last commit to touch it. This is true of **all 136**:
   the oracle is at the tip, so every report written against it already describes post-fix
   behaviour. "Carrying" a commit is never about changing the C++ we read; it is only ever about
   whether the *port* matches. My framing above invited the wrong question.
2. `melee_bonus_damage` is the wrong function for the commit's own example. Seal of Righteousness's
   proc reaches neither it nor the spell-landing pipeline.

**The port splits damage by EFFECT TYPE, not by `DmgClass`**, so the answer is path-dependent and
none of my three hypotheses (a)/(b)/(c) was right as posed:

- Judgement of Command (melee-class, `SCHOOL_DAMAGE` effect, cast normally) → `land_spell`, whose
  damage block has no `dmg_class` gate and multiplies by `spell_damage_done_mult(caster,
  1 << spell.school)`. **Already post-fix-correct.**
- Seal of Command / Holy Strike (weapon-damage effects only) → physical-only aura 79 via the weapon
  roll, which **matches** upstream, since `isWeaponDamageBasedSpell` makes upstream skip the loop too.
- **Seal of Righteousness → no percent chain at all.** Worse than upstream's pre-fix bug, which at
  least applied the all-schools auras.

So: **nothing to carry, and a P0 to fix.** Filed as `spells__SpellMgr_proc#F3` with the measured
reach — a retribution paladin loses ~26.5% (Sanctity Aura + Vengeance) on every SoR tick while
correctly receiving it on Judgement of Command. Re-measured independently: 793 `dmgclass=2` spells,
55 non-physical, 16 with a `SCHOOL_DAMAGE` effect (9 SoR ranks including upstream's own `25742`,
5 Judgement of Command, Fatal Sting, Zulian Slice).

**Lesson for the rest of this queue:** the triage question is never "what does the diff say" but
"does the port match the tip". Reading a carry can be worth doing even when the carry itself is a
no-op — this one was a no-op that found a major live defect.

### Original note, kept because the reasoning still applies

The obvious move is to find the port's `GetMeleeDamageSchoolMask` and swap it. That would be wrong,
because **the port does not implement the arm upstream is fixing.**

Upstream's `Unit::MeleeDamageBonusDone` takes a `spellInfo` and applies `MOD_DAMAGE_PERCENT_DONE`
(79) filtered on *two* masks — the spell's school and (buggily, until this commit) the weapon's. The
port's counterpart `melee_bonus_damage` (`world.rs:70909`) **takes no spell at all** and applies only
aura 59 (by creature type) and 168 (versus creature type). Aura 79 is applied in a different place —
the white-swing weapon calculation at `world.rs:~71466` — where the school mask is hardcoded
`NORMAL_SCHOOL` and physical is genuinely correct.

So the port cannot have upstream's bug in upstream's form. The open question is the inverse and is
larger: **does a melee-school SPELL (`DMG_CLASS_MELEE` — Seal of Righteousness is the commit's own
example) receive its `MOD_DAMAGE_PERCENT_DONE` auras at all here, and filtered on which school?**
There is a separate `spell_damage_done_mult(caster, school_bit)` (`world.rs:34419`) that filters
aura 79 by the spell's school; if melee-class spell damage routes through that, the port may already
be doing what upstream has only now corrected itself into.

**Owner slice:** `crates/world-core/src/world.rs` (`melee_bonus_damage`, `spell_damage_done_mult`,
the aura-79 white-swing gate). This wants a parity-verifier pass, not a transcription — which is
precisely the campaign's own rule that a finding's suggested fix is wrong about as often as its
premise.

## Wire trio — RESOLVED 2026-08-05, and three more of my premises were wrong

1. **`crates/wire` is not where these opcodes live.** It has two files and zero `SMSG_*` constants —
   it is a primitive encoder (`write_packed_guid`, `write_movement_info`). Hand-assembled bodies live
   in the sending subsystem as a pure `fn …_body() -> Vec<u8>` plus a file-local `const SMSG_*: u16`
   and `send_raw`, in `crates/world-core/src/world.rs`. My "byte-verify in `crates/wire`" framing
   pointed at the wrong crate.
2. **`915b940d4` is not a layout change at all** — same fields, same offsets, same 16 bytes. One
   accessor swap, `GetZoneId()` → `GetAreaId()`. I filed it under "wire layouts"; it is a value bug.
3. **The port does not implement `SMSG_SPELL_UPDATE_CHAIN_TARGETS` (0x330) at all** — a whole-repo
   grep finds one hit, in this file. So there is no "which shape does the port have"; it is a
   from-scratch build, a bigger gap than a carry.

**Chain targets.** Final layout after both revisions:
`u64 caster | u32 spell | u32 count (back-patched, 1..=32) | u64 channel target FIRST | u64 extras…`,
size `16 + 8*count`, full guids not packed. The `7d7ed27ad` intermediate hard-codes `count = 1` and
discards every secondary target — it compiles and looks correct in a packet log, which is exactly
why upstream needed a second pass. **The send gate is attribute `0x04` alone, not `IsChanneledSpell`
(`0x44`)**; the port's `spells::is_channeled` is `& 0x44`, and 72 live spells sit in that gap and
must not send. 247 DB spells carry `attributesEx & 0x04`, so it fires often.

**Summon request (0x2AB).** Opcode and the 120 s delay both match by number; only the middle `u32` is
wrong. The port has a single `Position::zone` field, doc-commented "Zone (area) id", that **cannot
express area** — proof it holds the zone is that the teleport path (`world.rs:45299-45306`) resolves
the true area and then folds it through `Dbc::area_zone` before storing, and `duel_ops.rs:242`
stamps a `NO_DUEL_ZONE` sentinel into the same field. Live senders: `SPELL_EFFECT_SUMMON_PLAYER`
(85) → 2 spells (7720 Ritual of Summoning, 27802 test), over 2 plumbing arms, **both wrong**.
Parsing `AreaTable.dbc` directly: **959 of 1081 rows have `ParentAreaID != 0`**, so 88.7% of areas
would send a differing value (Goldshire = area 87, parent zone 12). The five capitals have parent 0
and are unaffected — which is precisely why this could go unnoticed.

**Dead-code hazard, named and sharp.** `spell_chain_targets` / `hostile_chain_targets` /
`friendly_chain_targets` (`world.rs:28988+`) is Chain *Lightning* jump targeting — a near-total name
collision with an unrelated concept. Wiring the writer there compiles, carries a plausible
`upstream:` tag, and never executes, because it returns `None` for every all-zero
`effect_chain_target` via `.max().unwrap_or(0)`. The stated rule: `chain_targets_body` must have
exactly one caller.

Nine tests with literal byte vectors are specified in `scratchpad/spec-upstream-wire.md`, each
naming the single mutation that fails it and only it.

## Skill-up pair — RESOLVED 2026-08-05: one no-op, one real, and a P0 beside them

- **`478a5e388` is a provable no-op on this realm.** At `MaxPlayerLevel = 60` (the port's default)
  all three quantities it changes evaluate identically before and after: `levelCapScale` = 1,
  `intellectMax` = 750 either way, `levelBracket/level` = `levelMax/level`. It bites only if an
  operator moves `server.max_player_level` off 60, which the port permits.
- **The port has no second roll and never did** — it is a *third* shape: post-commit on roll count,
  pre-commit on the curve. So the carry is the curve (a piecewise log/quadratic replacing the
  multiplier form) plus the intellect inversion: intellect was a multiplier that 250 int turned into
  6×, pushing chance past 100%; it becomes an additive bonus capped at 10 percentage points.
- **`SkillChance.*` is the wrong config family** — those keys feed `UpdateSkillPro` (craft/gather),
  which neither commit touches. Only `SkillGain.Weapon`/`Defense` are in scope. My dispatch said
  otherwise.
- **`entities__Player_skills.md` currently blesses the pre-commit formula as faithful** in its
  Acknowledged divergences. That ack goes stale the moment this lands and must be rewritten in the
  same change, or the report starts lying.
- Two port defects the carry should close: `.max(1)` on `skill_gain` (`world.rs:71298`) makes
  `SkillGain.* = 0` impossible — exactly the knob the commit adds — and there is no
  `UpdateDefenseBonusesMod`/`UpdateAllCritPercentages` equivalent after a gain, so the paperdoll
  dodge/parry/block/crit go stale.
- Reach: 99,165 of 111,721 weapon+defense rows on 21,807 characters roll differently, but 19,192
  characters are level 1; restricted to the 2,621 at level ≥ 2 it is 12,289 melee + 2,151 defense
  rows, split 6,877 quadratic / 7,563 log — both arms live.
- **And it exposed a P0 that is not a carry at all:** ranged and wand weapon skills can never rise.
  Filed as `entities__Player_skills#F6` — 32,989 rows across 17,109 characters, 28,669 below cap.
  Land that before or with the curve, or 17,109 characters cannot use the new curve on ranged lines.
- **LANDED 2026-08-05 (`903d6266`)**, F6 and both commits together as advised. Two notes for whoever
  reads this next:
  - `478a5e388` was carried as a transcription rather than skipped as a no-op. The analysis above is
    right that it changes nothing at cap 60, but the port now spells `levelCapScale` as the literal
    `1` and brackets on the character's level — matching what the reference computes for *every*
    cap, so moving `server.max_player_level` off 60 no longer diverges.
  - The stale ack in `entities__Player_skills.md` was rewritten in the same change, as required.
  - Both port defects the note listed are closed: `SkillGain.* = 0` now means zero, and the paperdoll
    refresh after a gain (`UpdateDefenseBonusesMod` / `UpdateAllCritPercentages`) is **still absent**
    — it was not in scope and is not claimed. It stays owed.

# Out of scope

- **15 refactor / build / code-quality commits** (`Refactor: Make function for generating Bitmasks`,
  `Code quality : overrides`, `Fix compiler warnings about enums and arithmetics`, CppCheck sweeps,
  `Fix epic typo`, compilation fixes). No behaviour.
- **6 C++ crash / UB fixes** — `castspell server crash`, `uninit values in spellcastargs`,
  `MoveSplineInitArgs::Validate logging`, `MassMailerQueryHandle memory leak`, a chat-handler crash,
  and `Unit: Fix crash due to rewrite of trigger aggro linking event`. **These are structurally
  impossible in this port** (no `unsafe` in first-party crates, ADR 0013), which is a real and
  recurring saving as upstream churns.
  **Caveat, stated rather than assumed:** a commit titled "fix crash" can carry a behaviour change
  alongside the crash fix. `bc4dc0926` in particular says *"due to rewrite of trigger aggro linking
  event"* — the rewrite is the interesting part. Read it before dismissing it.
- `src/game/PlayerBot` (11 files touched) and `src/game/Anticheat` (4) — do-not-port surfaces.

# Second tier — behaviour engines, triaged 2026-08-05

The 115 candidates spread over: Entities 34, Spells 31, AI 17, `sql/` 13, Maps 10, Globals 10,
Chat 7, Server 4, DBScripts 4, MotionGenerators 3. Reading the AI / DBScripts / movement slice —
the behaviour engines, where a change is most likely to be load-bearing — these are the ones that
land on subsystems this port has actually built:

| Commit | Lands on | Note |
|---|---|---|
| `68e7c9269` EAI: Implement retreat | `DELTA_eventai_fill`, the EventAI action table | **A NEW EventAI action.** The port transcribed the action matrix; a missing action is silently inert content, not a crash. Check whether any live `creature_ai_scripts` row uses it. |
| `643590bd3` Include pets for `SelectAttackingTarget ATTACKING_TARGET_RANDOM` | `combat__Unit_target_selection` | Target selection — the campaign's `#F6` there had three arms and only one landed. Read together with that finding. |
| `e12c8be61` AI: fix combat-only root vs `UNIT_STAT_NO_COMBAT_MOVEMENT` | motion / combat AI | Root-vs-movement-disable interaction; the port models both. |
| `32bc1f855` SpawnGroup: split ignoring respawn time from forced on `::Spawn` | respawn | **Adjacent to `instancing__MapPersistentStateMgr#F6`**, the per-instance respawn persistence that landed days ago and is not live-verified. |
| `9ba2ca458` Movement: send movement packets to all who see me rather than grid search | visibility / movement broadcast | Changes WHO receives movement. The port did a movement-parity arc (`MOVEMENT_SWEEP`) and has its own observer model; this is a shape change, not a value change. |
| `f1d8112d0` Scripts: add `SCRIPT_COMMAND_SPAWN_SPAWN_GROUP` | `ai__ScriptMgr_dbscripts` | A new dbscript command — same class as the `TEMP_SPAWN_CREATURE` bug the campaign found (184 of 758 summons never seen). |
| `75b8b368e` Scripts: add persistence to movepoint and dynamic in scripts | dbscripts | Persistence semantics for script movement. |
| `080084ef0` + `14fe6a306` PetAI: autocast area-aura spam / selfcast with null target | `ai__TotemAI_PetAI` | The campaign already fixed pet-ability cadence (~25% throughput) and has two findings in this file. Blood Pact spam is the same surface. |
| `cf92f1748` Player/Item: implement `SMSG_OPEN_CONTAINER` | wire + inventory | A new opcode. Check whether the port sends it at all. |
| `c74f057c4` Dialogue: separate `broadcast_text` entries in Dialogue Helper | content dialogue | Data-shape change; likely a `sql/` companion. |

**Still unread: the remaining ~105**, dominated by Entities (34) and Spells (31) and by per-boss
ScriptDevAI fixes. Individually low risk, collectively the bulk of the carry. Drain them per
subsystem with `/upstream-check <subsystem>` rather than in bulk — the subsystem framing is what
makes each diff readable against a mapped Rust counterpart.

# Suggested order

1. `de8f72993` — one line, high value, and the port's counterpart looks like it has the same bug.
2. `f5bc5acd0` + `bbc93ce84` — assistance, on top of a fix that just landed and is not yet
   live-verified. Carrying these before verifying that fix avoids verifying behaviour upstream has
   already changed.
3. `7937b5450` + `7d7ed27ad` + `915b940d4` — the wire trio, together, byte-verified.
4. The skill-up pair, then the targeting pair.
5. Then drain the 115-commit tail by subsystem, using `/upstream-check` per subsystem rather than
   in bulk.

# Handoff

Porting is `/port-upstream`'s job, and it bumps each row's `Synced-to` to a **real cmangos SHA**,
which is what makes the ledger usable again. Expect `/parity-sweep` to re-queue each bumped
subsystem as STALE afterwards.
