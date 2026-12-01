# Entities — upstream triage
counted: 33 commits read of 33

Oracle: `../mangos-classic` @ `ead2f062b` (HEAD untouched, read-only `git show`/`log` only).
Port: `.` @ `5b05f5d8` (no files touched).
Reachability measured against live `postgres://…/mangos`, schema `vanilla`, SELECT only.

## PORT (highest risk first)

| SHA | Subject | Rust counterpart | Risk | Why it matters |
|---|---|---|---|---|
| `101a87e2a` + `9c4fb5556` | [z2836] Rework CLS formulae / properly use AP with damage multiplier | `crates/world-core/src/entities/creature_stats.rs:116` `class_level_melee_damage`; `:143` `resolve_creature_stats`; `:253` `summon_pet_melee_damage`; `:1081-1149` (summon query) | **high** | The whole creature melee-damage formula changed shape *and* the DB columns feeding it changed meaning. **The live DB already carries the post-z2836 data** (see "Port may share the bug" below) — this is not a future-facing port, it is a live wrongness. |
| `63ca53387` | Player: Fix load skill mono type not taking maximized into account | `crates/world-core/src/entities/player/skills.rs:62` (`SkillRange::Mono => (1, 1)`) | **high** | **Port has the identical bug** — see below. |
| `aa7ddd2d9` → `b1906186b` → `e76616c32` → `48275eca6` | GameObject `CanUseNow` (4-commit chain; `48275eca6` fixes a `!` that `b1906186b` introduced — port the **final** state, not the chain) | No counterpart. Would slot in front of `crates/world-core/src/world.rs:62270` (`use_gameobject` type dispatch) and `:64497` `sit_on_chair` | medium | New server-side re-check of what the client already gates: chair ≤3 yd, summoning-ritual group membership + `SPELL_ATTR_NOT_IN_COMBAT_ONLY_PEACEFUL`, chest `notInCombat` while in combat, `UNIT_FLAG_IMMUNE`, mounted/shapeshift interaction, `GO_FLAG_LOCKED` without a qualifying `SPELL_EFFECT_OPEN_LOCK` spell. Reachability: **2,840** chairs, **8** ritual GOs, **65 of 770** chests carry `data12 <> 0` (notInCombat). Port currently gates none of this — an exploitable "use a chest mid-combat / loot a locked GO" gap. |
| `2fe23564c` | Fix cooldowns (#647) | `crates/world-core/src/world/combat_math.rs:104` `cooldown_mod_target`; `crates/world-core/src/world.rs:66475-66489` | medium | Upstream turned `if recTime … else if (cat && catRecTime) …` into **two independent `if`s**, so `SPELLMOD_COOLDOWN` now trims the category recovery *even when the spell has its own cooldown*. The port's `cooldown_mod_target` is verbatim the pre-fix `else if`. **The underflow half of this commit is a no-op for the port** — `modded_value` (`world.rs:34731`) already computes in `i64` and clamps via `u32::try_from(...).unwrap_or(0)`, so the u32 wrap that produced 12h Blind cooldowns cannot happen here. The second half (`_SaveSpellCooldowns` skipping already-expired rows) is a persistence tidy-up for `crates/world-core/src/entities/player/cooldowns.rs::save_cooldowns` — cosmetic. |
| `e39543ecd` | Pass bag slot for `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG2` | `crates/world-core/src/inventory.rs:439` `failure_body_items` (trailing `body.push(0)`); `fail::WRONG_BAG` at `:27` | medium | Wire-visible. Upstream now fills the trailing byte of `SMSG_INVENTORY_CHANGE_FAILURE` with the offending bag slot and splits the single `EQUIP_ERR_ITEM_DOESNT_GO_INTO_BAG` into `…_BAG2` (item/bag mismatch) vs `EQUIP_ERR_INT_BAG_ERROR` (missing/invalid bag). The port hard-codes that byte to `0` and only knows `WRONG_BAG` — client shows the wrong (or an unlocalised) refusal. |
| `f8ce5c311` | [z2835] Refactor PetAI (**Entities slice only**) | `crates/world-core/src/world/combat_ai_state.rs:23` (combat-script status); pet command handling in `crates/world-core/src/pets.rs` | medium | Two real behaviour changes inside `src/game/Entities`: (1) `PetHandler.cpp` now refuses ATTACK / STAY / FOLLOW / REACT_PASSIVE / spell-cast pet commands while `AI()->GetCombatScriptStatus()` — the port has the flag (`world.rs:4078`) but does not gate pet commands on it; (2) `Unit::TakeCharmOf`/`Uncharm` drop the `IsPossessCharmType(spellId)` branch entirely and key on `CreatureStaticFlags2::ACTION_TRIGGERS_WHILE_CHARMED` instead, so possess and charm now share one code path. The port has no `ACTION_TRIGGERS_WHILE_CHARMED` reference at all. **The bulk of this commit is `AI/BaseAI/PetAI.cpp` + a new `pet_spell_list` SQL table — out of my slice; whoever owns AI/ must see it too.** |
| `d13f5d4f7` | Player: random skillup component to deterministic fishing | `crates/world-core/src/world.rs:69598` `update_fishing_skill` | low | Two changes: `urand(0, stepsNeeded) == 0` grants a bonus step, and the counter now does `m_fishingSteps -= stepsNeededToLevelUp` instead of `= 0` (carries the remainder). Port does `*steps = 0` at `:69624` and has no random arm — deterministic fishing skill-ups, one step per cast. |

## Port may share the bug

### 1. `63ca53387` — mono skills load back as 1/1, discarding `SKILL_FLAG_MAXIMIZED`

**`./crates/world-core/src/entities/player/skills.rs:62`**

```rust
let (mut value, mut max) = match dbc.skill_range(row.skill, false) {
    dbc::SkillRange::Language => (LANGUAGE_VALUE, LANGUAGE_VALUE),
    dbc::SkillRange::Mono => (1, 1),          // <-- exactly the pre-fix upstream line
    dbc::SkillRange::Level => (row.value, level_max),
    dbc::SkillRange::Rank | dbc::SkillRange::None => (row.value, row.max),
};
```

This is `Player::_LoadSkills`' `case SKILL_RANGE_MONO: value = max = 1;` verbatim. Upstream now reads
`GetSkillInfo(skillId)` there and, on `SKILL_FLAG_MAXIMIZED`, sets `value = max = GetSkillMaxForLevel()`.

The port's follow-up walk (`crates/dbc/src/lib.rs:2044` `skill_login_bounds`) *does* honour `MAXIMIZED` —
but only raises `max` to `level_max` when `SKILL_FLAG_DISPLAY_AS_MONO` (`0x400`) is **also** set. A mono-range
line flagged `MAXIMIZED` **without** `DISPLAY_AS_MONO` therefore lands on `value = max = 1`, which is exactly
the "wrong calc and tooltips" upstream is fixing.

**Reachability is proven inside the port itself, no DBC dump needed:** the character-*create* path already
takes the fixed branch —

`./crates/character/src/lib.rs:489`
```rust
dbc::SkillRange::Mono => {
    if dbc.skill_is_maximized(skill, race, class) {
        (LEVEL_1_MAX, LEVEL_1_MAX)      // 5/5
    } else {
        (1, 1)
    }
}
```

So the port grants such a skill at `5/5` on create and then normalises it back down to `1/1` on the very next
login. Create and login disagree today. Fix belongs in `skills.rs:62`, mirroring `character/src/lib.rs:489`
but with `GetSkillMaxForLevel()` (`level_max`) rather than the level-1 constant.

### 2. `101a87e2a` — the DB is already on the new CLS schema; the port still runs the old formula

Measured on the live DB:

```
vanilla.creature_template_classlevelstats  → has  basedamageexp0  AND  basedamageexp0old
vanilla.creature_template                  → has  damagemultiplier/damagevariance  AND
                                                  damagemultiplierold/damagevarianceold
SELECT count(*) FROM vanilla.creature_template;                                  → 10384
  … WHERE damagemultiplierold IS DISTINCT FROM damagemultiplier                  → 10331
  … WHERE damagevarianceold   IS DISTINCT FROM damagevariance                    → 10384
```

i.e. the imported dataset is post-z2836: `basedamageexp0`, `damagemultiplier` and `damagevariance` now hold
**new-formula** values, and the pre-z2836 values were preserved in the `…old` columns. The port reads only the
new columns (`creature_stats.rs:54`, `:78`, `world_load.rs:563/623/708`) and feeds them through the **old**
formula at `creature_stats.rs:124-125`:

```rust
let min = (stats.base_damage * damage_variance + ap_term) * seconds * damage_multiplier;
let max = (stats.base_damage * damage_variance * 1.5 + ap_term) * seconds * damage_multiplier;
```

Upstream's post-`9c4fb5556` shape is `BaseDamage ∓ BaseDamage·(variance/2)` with **no** `attackTime/1000`
factor, the multiplier moved onto the weapon-damage term (`UpdateDamagePhysical`), and the class-row AP kept
separately in `m_baseAP`/`m_baseRAP` and multiplied by `m_damageMultiplier` inside
`Creature::UpdateAttackPowerAndDamage` (which also swapped the hard-coded `- 10.0f` for `- GetCreateStat(...)`).

Worked example, Orgrimmar Grunt (entry 3296, `damagemultiplier` 1.70134 / old 1, `damagevariance` 0.4 / old 1,
`meleebaseattacktime` 2000) against the level-40 class-1 row (`basedamageexp0` 25.1584, old 18.2971, melee AP 136):

* port today:            **67.3 – 84.4**
* upstream post-z2836:   **50.8 – 67.9**
* pre-z2836 (old cols):  56.0 – 74.3

~25 % hot on the low end and a spread that is wrong in both directions. This affects **every** creature swing
on the server, so I would rank it the single highest-value item in this slice after the skills one-liner.

## DEFERRED-LAND

| SHA | Subject | Owning subsystem the port has not built |
|---|---|---|
| ~~`3b08b4d55`~~ | Movement: fix charms and possess sending packets to themselves | **PORTED** — `MapCommand::Move` / `World::move_to` now carry the *controlling player*, the map resolves `client_mover` (`Player::GetMover`), and `MapState::relay_mover_movement` is `Unit::SendMessageToAllWhoSeeMeMove`. See the `Globals-Motion.md` row for the boundary. |
| `a6c293c95` | fix calling `.back()` on empty vector | `WorldObject::MovePositionToFirstCollision` is not ported — only referenced in a doc comment at `crates/world-core/src/world/movement_math.rs:211`. Knockback/charge destination projection. Note for whoever ports it: this is the empty-path guard, and in Rust the equivalent is `path.last()` returning `None`, so the bug class disappears if the port is written idiomatically. |
| `cf4164164` | Fix wrong use of looting `UNIT_FIELD_FLAGS` field | **LANDED.** The `CreatureLootStatus` ladder now exists — `crates/world-core/src/world/loot_state.rs` `CreatureLootStatus` + `set_loot_status`, wired to `roll_corpse_loot` / `release_loot` / `MapState::pickpocket` / `MapState::skin_creature` / `place_creature`. The wrong-field bug the commit fixes still has no counterpart here: this port *derives* `UNIT_DYNFLAG_LOOTABLE` from "a loot object exists" (`stored_dynamic_flags`) instead of storing the bit, so there is no field to name wrongly. Ported at the commit's final state. |
| `09beee82f` | Player/Quest: move `QUEST_FLAGS_STAY_ALIVE` to release | `Player::FailQuestsOnDeath` is not ported at all — `rg` finds only scripted `ctx.fail_quest(...)` call sites, no death-driven auto-fail. Reachability: **6** `quest_template` rows carry `questflags & 1`. Log this as "when stay-alive quests are implemented, fail them on **release** (`BuildPlayerRepop`), not on `SetDeathState`". |

## OUT-OF-SCOPE

| SHA | Subject | Why |
|---|---|---|
| `4fd5a9e28` + `5b64366c0` | Fix for talents that modify AP based on another stat / remove redundant double call to mod value | **Net no-op, and the first one was a no-op on its own.** `4fd5a9e28` added `statBonus = int32(attPowerMod) - int32(GetModifierValue(unitMod, TOTAL_VALUE))` where `attPowerMod` had *just* been assigned `GetModifierValue(unitMod, TOTAL_VALUE)` — always 0. `5b64366c0` then replaced it with a literal `0.f`. The pair leaves `UNIT_FIELD_ATTACK_POWER_MODS[0]` exactly where it started. Nothing to port; do not let the commit titles ("fixes Mental Dexterity / Careful Aim / Armored to the Teeth") mislead — those are WotLK talents that classic does not compile anyway. |
| `733b909f6` | Player: slot safety check for `CMSG_BUY_BANK_SLOT` | **Port already has the equivalent guard.** `crates/world-core/src/world.rs:52288` — `self.sim.dbc.bank_bag_slot_price(next)` returns `None` past the last `BankBagSlotPrices` row and answers `BuyBankSlotResult::FailedTooMany`, which is the same rejection the added `if (slot > BANK_SLOT_BAG_END - BANK_SLOT_BAG_START) return;` produces. No-op. |
| `3b0d4e84b` | Spell: fix castspell server crash (#819) | Null-`Victim` deref guard in `Unit::CastSpell`. The port passes targets as `Option<ObjectGuid>` and resolves through `map.get(...)` with `let … else`, so the C++ failure mode is unrepresentable. No-op. (The `PetAI.cpp` half is outside this slice.) |
| `89b87fc8b` | Pet: make hp scale with cls for npc controlled guardians | Replaces `getPetType() == GUARDIAN_PET` with an `m_scaleWithCls` bool that is set **only** in `InitStatsForLevel`'s `GUARDIAN_PET` arm — the same predicate, minus a pre-`InitStatsForLevel` window. The port's guardian path already routes through the `SelectLevel` vitals (`creature_stats.rs:350` `resolve_creature_vitals`). No behavioural delta worth carrying. |
| `de631b6ec` + `49f8ff39b` | Creature: increase say range proportionally to large/gigantic aoi (+ same for `DoScriptText`) | **Structurally a no-op for this port, and arguably the port is already more correct.** Upstream multiplies the flat 25 yd `LISTEN_RANGE_SAY` by 2/4 for `LARGE_AOI`/`GIGANTIC_AOI` creatures. The port does not use a listen-range at all for monster chat: `monster_script_text` / `monster_text_typed` (`world.rs:51344`, `:51381`) broadcast via `players_near_pos(&position)`, i.e. the grid/visibility radius, which for a large/gigantic-AoI creature is already the 200/400 yd the commit is approximating. The port *does* model the AoI tiers (`crates/world-core/src/entities.rs:1314-1343`, `crates/world-core/src/maps.rs:47-49`). Only worth revisiting if the port ever narrows monster say to a config listen-range. |
| `137de11cb` | Fix port compilation | Deletes the duplicate `GameObject::GetSpellForLock` that `b1906186b` had already added higher up. Dedup only. |
| `60be4d261` | Unit: use pos/neg enum for 0 and 1 | Literal `0`/`1` → named enumerators in `GetTotalAttackPowerValue`. Zero behaviour change. |
| `2c1eee653` | Fix compiler warnings about enums and arithmetics (#634) | `static_cast<uint32>`/`<uint16>` hygiene around `UNIT_MOD_*_START + enum` and `UNIT_FIELD_* + enum` in `StatSystem.cpp`/`Unit.cpp`/`Unit.h`. Read the whole Entities hunk — no value changes. |
| `2872ec958` | Code quality: overrides (#632) | `virtual` → `override` in `Creature.h`, `Object.h`, `Player.h`, `Totem.h`, `Unit.h`. |
| `0166c81d6` | Various (very minor) fixes suggested by CppCheck | One-line `GossipDef.cpp` touch. |
| `cfadfaf3a` | Refactor: make function for generating Bitmasks | Introduces `convertEnumToFlag`; the Entities hunks (`Corpse.h`, `Creature.cpp`, `Pet.cpp`, `Unit.cpp/h`) just call it instead of open-coding `1 << (x-1)`. Same values. |
| `75121e2dd` | Object: remove unused function | Deletes `Object::BuildMovementUpdateBlock` (dead). |
| `28434e27e` | Add notes and new item flag | `ITEM_DYNFLAG_UNK1` → `ITEM_DYNFLAG_TRANSLATED` rename + two **commented-out** lines in `HandleReadItemOpcode`. Nothing executes. |
| `40195df51` | Add minor adjustments to `SMSG_TRADE_STATUS` | Entities part is a comment on `TradeStatusInfo::ItemLimitCategoryId`; the field removal is in `Globals/SharedDefines.h` + `Trade/TradeHandler.cpp` (a different slice) and is TBC-only reasoning. |
| `7de7f0fe8` | Player: update comment to be more useful | Comment. |

## DATA

| SHA | Table / column | Notes |
|---|---|---|
| `101a87e2a` (`z2836_01_mangos_cls_rework.sql`) | `creature_template.DamageMultiplierOLD`, `.DamageVarianceOLD`; `creature_template_classlevelstats.BaseDamageOLD` | **Already present in the live DB** — verified via `information_schema.columns`. No `dbtool import` refresh needed for the schema; what *is* needed is the code change (see PORT #1). The `…OLD` columns exist purely so upstream can print an old-vs-new diff; the port does not need to read them. |
| `fae655c8a` (`z2834_01_mangos_spillover_rename.sql`) | `quest_template` reputation-spillover column rename (WotLK-originated) | Rename only; `Player.cpp`, `ObjectMgr.cpp`, `QuestDef.cpp/h` follow the new name. Flag for a `dbtool import` refresh **only if** the port's quest loader selects the old column name — I did not chase the port-side column name, so treat this as "verify then close". |
| `f8ce5c311` (`z2835_01_mangos_pet_spell_lists.sql`) | new `pet_spell_list` content | Part of the PetAI refactor; belongs with whoever picks up the `AI/` slice. |

## Not read

None — all 33 commits in `todo-Entities.txt` were opened with `git show <sha> -- src/game/Entities` and read.

Caveats on depth (honest limits, not omissions):
* `f8ce5c311` and `3b0d4e84b`: I read only their `src/game/Entities` hunks. Both have substantial `AI/BaseAI/PetAI.cpp` / `Spells/Spell.cpp` halves that another slice owns; my classification covers the Entities part only.
* `63ca53387` reachability: I proved the create-vs-login divergence from the port's own two code paths. I did **not** enumerate which `SkillLine` ids are `MAXIMIZED && !DISPLAY_AS_MONO`, because that lives in `SkillRaceClassInfo.dbc`, not Postgres, and reading it would have meant running port code.
* `fae655c8a`: I did not locate the port-side quest-loader column name, so its DATA row is "verify then close" rather than a confirmed refresh.
