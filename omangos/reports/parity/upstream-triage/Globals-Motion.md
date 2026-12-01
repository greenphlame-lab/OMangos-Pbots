# Globals + MotionGenerators — upstream triage

counted: 16 of 16

Oracle: `../mangos-classic` @ `ead2f062b` (HEAD never moved).
Port: `.` @ `5b05f5d8`. Read-only; no build, no worktree, no writes
outside this file. Live DB probed read-only (`vanilla` schema, SELECT only).

---

## PORT (highest risk first)

| SHA | Area | Subject | Rust counterpart | Risk | Why |
|---|---|---|---|---|---|
| `101a87e2a` | Globals | [z2836] Rework CLS formulae | `crates/world-core/src/entities/creature_stats.rs:107-126` (`class_level_melee_damage`), called from `resolve_creature_stats` :143-171 | **HIGH** | The Globals hunk is one column, but the commit's payload is a **rewritten creature melee-damage formula** in `Creature::SelectLevel` + `Creature::UpdateDamagePhysical`. The port still runs the pre-rework formula, and the classic-db bump to `88add820` already loaded post-rework data. Detail below. |
| `33ce1227f` | Globals | Add error for item being in vendor and template for same npc | none — `NpcStore::vendor_items` (`crates/world-core/src/npc.rs:873-880`) chains own-then-template with no dedup or diagnostic; loader is `:596-626` | LOW (diagnostic) | Upstream adds a startup `outErrorDb` when an item is in both `npc_vendor` and `npc_vendor_template` for the same NPC. Port has no such check. **4 live NPCs trip it** (see "Port may share the bug"). |
| `e17890201` + `6a6bd14e0` | Globals | Spell-list min/max safeties (added, then the read-order bug in them fixed) | `crates/world-core/src/spell_list.rs:246-281` (`SpellListStore::load`) | LOW | Net upstream state after both commits: a `creature_spell_list` row with `InitialMin > InitialMax` or `RepeatMin > RepeatMax` is **skipped entirely**. The port loads every row unvalidated. Not a crash — port `urand` (`spell_list.rs:400-401`) explicitly tolerates `lo > hi` and returns `lo` — but the row still exists and still fires, where upstream's creature would not have the spell at all. **Reachability: 0 offending rows** of 1,808 in the live DB, so this is latent, not live. |

### `101a87e2a` in detail — the one that matters

Upstream `Creature::SelectLevel` (`src/game/Entities/Creature.cpp:1334-1345`) went from

```
mainMinDmg = (BaseDamage * DamageVariance          + AP/14) * (attackTime/1000) * damageMulti
mainMaxDmg = (BaseDamage * DamageVariance * 1.5f   + AP/14) * (attackTime/1000) * damageMulti
```

to

```
mainMinDmg = (BaseDamage - BaseDamage*(DamageVariance/2) + AP/14) * damageMulti
mainMaxDmg = (BaseDamage + BaseDamage*(DamageVariance/2) + AP/14) * damageMulti
```

— variance became **centred** on `BaseDamage`, and the **attack-time factor was dropped entirely**.
Same rewrite for the ranged pair off `BaseRangedAttackPower`. The commit also adds
`m_damageMultiplier` and applies it to the AP bonus in `Creature::UpdateDamagePhysical`
(`StatSystem.cpp:756`), and stores the OLD inputs (`BaseDamageOLD`, `DamageMultiplierOLD`,
`DamageVarianceOLD`) purely to print a comparison — those three are dead weight, do not port them.

The port's `creature_stats.rs:124-125` is verbatim the **old** pair:

```rust
let min = (stats.base_damage * damage_variance + ap_term) * seconds * damage_multiplier;
let max = (stats.base_damage * damage_variance * 1.5 + ap_term) * seconds * damage_multiplier;
```

Why this is live and not theoretical — the numbers, from the running DB:

- `creature_template_classlevelstats` level 60, class 1: `basedamageexp0 = 55.1888`,
  `basemeleeattackpower = 252`. `creature_template.damagevariance` is `0.4` for 9,972 rows.
- Old (port), attackTime 2000, mult 1: min `(55.1888·0.4 + 18)·2 = 80.2`, max `(33.1 + 18)·2 = 102.2`.
- New (upstream): min `55.1888 − 11.04 + 18 = 62.2`, max `55.1888 + 11.04 + 18 = 84.2`.
- **~29% too much melee damage** on a level-60 creature.

The weapon term alone happens to coincide when `attackTime == 2000` **and** `variance == 0.4`
(`BD·0.4·2 == BD·0.8`), which is why this can hide. The divergence is (a) the AP term, which the port
still multiplies by `attackTime/1000` and upstream no longer does — that is **every creature**, and
(b) the weapon term for the **910 creature templates whose `meleebaseattacktime != 2000`** and for
every non-0.4 variance.

Secondary gap found while checking: the port's `ClassLevelStats`
(`creature_stats.rs:73-84`, `:93-99`) never reads `baserangedattackpower`, so the ranged half of
either formula has no counterpart at all. Pre-existing, not caused by this commit, but the same
function is where it would land.

Do **not** port `BaseDamageOLD` / `DamageMultiplierOLD` / `DamageVarianceOLD`: the ledger
(`docs/porting/UPSTREAM_SYNC.md:66-68`) already calls them bookkeeping, and it is right about the
columns — but the ledger's conclusion "**nothing behavioural changed with the bump**" is **wrong for
this commit**: `basedamageexp0` itself was re-derived for the new formula. Worth correcting there.

Column-width check (the recurring bite in this area): clean. `basedamageexp0` is `real` and read as
`f32` via `row.try_get("basedamageexp0")` by name, and `class_level_stats_from_row` is shared by the
bulk load and the single-row summon fetch so the two cannot drift. `basedamageexp0old` exists in the
live schema (nonzero on 210 rows) and is correctly ignored.

---

## Port may share the bug

- **`33ce1227f` — duplicate vendor items.** Upstream only *reports* it; both servers still show the
  item twice. `NpcStore::vendor_items` (`crates/world-core/src/npc.rs:873-880`) does
  `own_rows.chain(template_rows)` exactly as `VendorItemData` does, with no dedup. Live DB has
  **4 NPCs** with colliding rows: 3530 Pyrewood Tailor (tmpl 201, items 792-795, 3602, 3603),
  3532 Pyrewood Leatherworker (tmpl 218, items 796-799, 1839, 1840), 3536 Kris Legace (tmpl 220,
  items 236-239, 1849, 1850), 6928 Innkeeper Grosk (tmpl 1202, 12 items). So the port's vendor
  windows for those four show duplicated entries today. Porting the diagnostic is cheap; the actual
  content fix is classic-db's.
- **`6a6bd14e0`'s specific bug is NOT shared.** Upstream validated `RepeatMin/RepeatMax` before
  assigning them (reading uninitialised stack). The port assigns all four fields together at
  `spell_list.rs:275-278` and never validates, so it never read garbage — it just lacks the guard
  (tracked under PORT above).

---

## DEFERRED-LAND

| SHA | Area | Subject | Why deferred |
|---|---|---|---|
| ~~`3b08b4d55`~~ | MotionGenerators | Movement: Fix charms and possess sending packets to themselves | **PORTED** — the mover/controller split landed. `MapCommand::Move`'s guid is now the *controlling player* (a 1.12 `CMSG_MOVE_*` body carries no guid, so the mover is server knowledge), the map resolves the mover with `client_mover` (`Player::GetMover`), and `MapState::relay_mover_movement` is `Unit::SendMessageToAllWhoSeeMeMove`: everyone who sees the mover except the controller, plus the mover's own session when it is a player other than the controller. A possessed creature takes `HandleMoverRelocation`'s `else // creature charmed` arm (relocation + relay only). Not covered: `MoveSplineInit`'s `SendMessageToAllWhoSeeMeMove(data, ObjectGuid())` — see `ead2f062b` in `Uncategorised.md`. |
| `f8ce5c311` | Globals | [z2835] Refactor PetAI — `ObjectMgr::LoadPetAutocastInfo` | New loader for the new `pet_autocast_spell_list` table (entry, spell, combatCondition, targetId), validated against the spell store and the spell-list targeting map. The port derives pet autocast from the pet's own spells in `pick_pet_autocast` (`crates/world-core/src/world.rs`; see `reports/parity/ai__TotemAI_PetAI.md:88,231`) — a different, faithful-to-`PetAI::UpdateAI` model. **Reachability: the table exists in the live schema and holds 0 rows.** Land the loader when classic-db starts shipping content for it; porting it now would be a no-op table read. |

---

## OUT-OF-SCOPE

| SHA | Area | Subject | Why |
|---|---|---|---|
| `914c78594` | MotionGenerators | fix nullptr in `HandleMoveWorldportAckOpcode` | **Honest no-op — structurally impossible in the port.** The C++ bug is `GetPlayer()` returning null after logout races the ack. The Rust equivalent is `bin/vanilla-world/src/server.rs:1151-1156`, where the staged player is an `Option<Box<Player>>` and the absent case is already the `let Some(player) = staged_transfer.take() else { … continue }` arm. There is no dereference to guard. |
| `2872ec958` | MotionGenerators | Code quality: overrides (#632) | Adds `override` to `~WaypointMovementGenerator`. C++-only; one line in this area. |
| `ce341ae2d` | Globals | Add flag convertible enum for enum class case | New `FlagConvertibleEnum.h`, moves the `convertEnumToFlag` templates out of `SharedDefines.h`. C++ template machinery; Rust has no counterpart concept. |
| `3fb1d35c9` | Globals | Fix linux compilation | Parenthesis fix inside `convertEnumToFlag`'s shift. Follow-up to the above. |
| `f1fe076b4` | Globals | Fix pch linux compile | `#include <concepts>`. |
| `e8be4eb4f` | Globals | Tryfix linux compilation | `#include <utility>`. |
| `cfadfaf3a` | Globals | Refactor: make function for generating bitmasks | Replaces `(1 << (X-1))` with `convertEnumToFlag(X)` at ~15 `ObjectMgr` validation sites and rebuilds `RACEMASK_*`/`CLASSMASK_*` in `SharedDefines.h`. Pure refactor; the port's loaders do the equivalent checks arithmetically. **One note worth keeping:** the refactor introduced a paren typo at `ObjectMgr.cpp:3425` (`playercreateinfo_action`) — `!convertEnumToFlag((current_class) & CLASSMASK_ALL_PLAYABLE)` instead of `!(convertEnumToFlag(current_class) & CLASSMASK_ALL_PLAYABLE)`. Harmless in practice (the preceding `sChrClassesStore` lookup screens class 0, the only input that would shift by `-1`), still upstream-broken. Do not transcribe it. |
| `40195df51` | Globals | Add minor adjustments to SMSG_TRADE_STATUS | Deletes `TRADE_STATUS_NOT_ON_TAPLIST = 23` from the classic `TradeStatus` enum — it is TBC+. The port has no hand-rolled `TradeStatus`; it uses `wow_world_messages`', and nothing references 23. Only doc drift: `reports/parity/trade__TradeHandler.md:181` still says "`TradeStatus` (0..23)"; it is 0..22 in classic now. |

---

## DATA

| SHA | Area | Subject | Status |
|---|---|---|---|
| `fae655c8a` | Globals | [z2834] Add column rename from wotlk work | `quest_template.ReputationSpilloverMask` → `RewFactionFlags`. **Already carried.** `crates/world-core/src/quests.rs:103-105` (`rew_faction_flags`) reads `row.rewfactionflags` at `:518`; consumed at `crates/world-core/src/world/questgiver_ops.rs:642-643`; migration `crates/db/migrations/vanilla/0007_classicdb_4833_cls_rework.sql:27`; ledger row `docs/porting/UPSTREAM_SYNC.md:62`. No action. |
| `b080fb69b` | Globals | [z2831] Implement wmogroupid generation alongside zone/area | `ObjectMgr::GenerateZoneAndAreaIds` writes a fourth column `WmoGroupId` into `creature_zone` / `gameobject_zone`, sourced from `TerrainInfo::GetZoneAndAreaId`'s new out-param. This is the **offline zone-cache generator**, not a runtime loader. The schema side is already in `0007_classicdb_4833_cls_rework.sql` (ledger `UPSTREAM_SYNC.md:60`). Port only when the Rust side grows an equivalent generator; nothing reads the column at runtime today. |

---

## Not read

None — all 16 commits in the two todo files were diffed against the oracle and classified on the
diff. What I did **not** do, and it bounds the confidence on `101a87e2a`: I did not run the port, so
the "~29% too much melee damage" figure is arithmetic on the live DB rows plus the two source
formulas, not an observed creature. It also assumes the port has no second AP-folding step at update
time — I found no `Creature::UpdateDamagePhysical` counterpart in `crates/` (only doc references to
it), so `class_level_melee_damage` appears to be the single place creature swing damage is derived.
