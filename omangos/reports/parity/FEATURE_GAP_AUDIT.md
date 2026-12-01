---
audited: 2026-08-06
oracle: classic @ ead2f062b
scope: core engine + content; playerbots excluded (separate project, MAPPING.md:146)
method: 12 read-only agents, per-symbol against the oracle, reach measured on a live 1.12 DB
---

# Feature-parity gap audit

Every item below is work to be done. This is a **complete enumeration**, not a shortlist —
"reach" and "size" are scheduling metadata, not a cut line. Items proven dead in 1.12 data are
listed too, in their own section, so nobody re-investigates them.

## How this list was built, and why the old sources were not trusted

`docs/porting/UPSTREAM_SYNC.md` was found stale **seventeen** times during this campaign, twice
naming symbols that do not exist (`Corpse::IsCorpseExpired` — the real symbol is `Corpse::IsExpired`
on a different class; `spell_script_target_unit` — really `resolve_script_near_caster`), and once
contradicting itself two screens apart (`dbscripts_on_creature_movement` recorded as both closed and
missing). `reports/parity/BURNDOWN.tsv` is drained (1036 FIXED, 0 OPEN, 0 BLOCKED) but that only
means every *previously filed* finding is closed — it says nothing about unexplored surface.

So the audit derived candidates from the **oracle** instead: 406 core `.cpp` files in scope, diffed
against `upstream:` provenance tags, then triaged per symbol by agents that re-verified everything.

**The candidate heuristic itself was wrong in three ways**, all found by the agents:
- it matched full paths only, missing the bare-filename tag form (`` upstream: `spline.cpp` ``);
- it missed the brace-expansion form (`ObjectGuid.{h,cpp}`) — 16 such tags exist;
- it missed symbol-only tags (`` upstream: `GuardAI::MoveInLineOfSight` ``).

A better oracle emerged mid-audit and is recommended for future sweeps: **which SQL tables each
upstream loader reads, versus which tables the port ever queries.** Of 250 tables in `vanilla`, 40
are referenced by no Rust file; that set is small enough to triage by hand and has no false
positives from tag style.

---

## Gaps — engine

### Terrain, collision and visibility

**WMO area info (`getAreaInfo` / `WMOAreaTable`) — untracked until this audit.**
Upstream chains `VMapManager2::getAreaInfo` → `ModelInstance::intersectPoint` →
`WorldModel::IntersectPoint` → `GroupModel::IsInsideObject` to yield `mogpFlags/adtId/rootId/groupId`,
then `TerrainInfo::GetAreaFlag` overrides the flat MCNK area with the WMO's. The port has only the
`mogpFlags & 0x8000` indoor bit; `rootId`/`adtId`/`groupId` are never produced, `WMOAreaTable.dbc` is
shipped but parsed nowhere, and `NavMap::zone_and_area` loads a tile then returns `None`
unconditionally.
*Reach:* **75 area ids exist only behind this path**, including **1537 Ironforge** and **1497
Undercity**, plus Northshire Abbey, Deadmines, Gnomeregan, Wailing Caverns, Blackfathom Deeps,
Uldaman, Sunken Temple, Maraudon, Dire Maul, Onyxia's Lair, Alterac Valley, Caverns of Time, and
every inn/tavern sub-area. Probed against shipped data: standing in Ironforge the port answers area
**1 (Dun Morogh)**. Breaks area-gated scripts and conditions, zone-keyed sounds, and exploration
inside every WMO.
*Note:* the port accidentally masks this — `player.position.zone` comes from the client's
`CMSG_ZONEUPDATE`, which **upstream deliberately ignores**. The stored zone is right while the
derived one is wrong: two disagreeing sources where upstream has one.
*Size:* 3–5 days. Extractor emits per-group `rootWmoId/adtId/groupWmoId` (a `.navbvh` format bump),
`CollisionBvh` gains an `area_info(point)` downward probe, a `WMOAreaTable` store lands in
`crates/dbc`, `area_at` grows a `z` argument and the triple lookup.

**`ignoreM2Model` dropped from line of sight.**
`VMapManager2::isInLineOfSight(..., bool ignoreM2Model)` defaults to `false` in
`WorldObject::IsWithinLOS`/`IsWithinLOSInMap` — M2 doodads **do** block. `CollisionBvh::line_of_sight`
hard-codes WMO-only, justifying it by citing namigator's convention, which is true of namigator and
false of CMaNGOS.
*Reach:* of 61 non-exempt upstream call sites, **30 take the M2-blocking default** — including the
persistent-area-aura target filter (Blizzard, Rain of Fire, Consecration, Hurricane, Volley),
call-for-help and assist scans, `CreatureEventAI::MoveInLineOfSight`, and escort AI. M2 is ~35% of
persisted collision triangles (sampled: 504,570 WMO vs 277,294 M2).
*Note:* `object_hit_position` already does it correctly, casting against `!tag.is_terrain()`.
*Size:* hours — add `ignore_m2: bool`, thread it through `NavMap::line_of_sight`/`LosView`, set each
call site to its upstream counterpart's value.

**WMO liquid (`WmoLiquid`, `GetLiquidLevel`) — already tracked at `UPSTREAM_SYNC.md:1983`.**
`TerrainInfo::getLiquidStatus` consults the vmap first, then the GridMap layer. The port extracts
only ADT `MCLQ`; `MLIQ` appears nowhere in `crates/nav-geom`.
*Reach:* every WMO-only instance has **zero liquid of any kind** — no lava damage in Molten Core or
Blackrock Depths, no slime in Gnomeregan, no drowning in Blackfathom Deeps or Sunken Temple.
*Size:* 2–3 days, after the format bump above.

**`ObjectPosSelector` LOS-retry sweep.**
Upstream computes the naive contact point, ground-snaps it, tests `abs(init_z - z) < dist &&
IsWithinLOS`, and on failure sweeps outward in alternating ± steps up to π. `MapState::near_point`
does projection and ground-snap only.
*Reach:* every chase, backpedal, fan-out, pet-attack and `GetContactPoint` call. The observable delta
is small because the port routes every leg through `find_path_smooth`, which snaps an
inside-geometry destination onto walkable mesh — so both end reachable; what differs is *which* side
of a pillar the mob ends on.
*Correction worth recording:* the used-area crowd-avoidance block is **commented out upstream**
(`// unused because its not blizzlike`), so this class collapses to the sweep alone — ~60 lines of
angle math, not a positioning subsystem.
*Size:* ~1 day.

**`near_point_2d` omits `NormalizeMapCoord`.** Consistency fix; requires a chaser within a few yards
of ±17066, where no vanilla content exists. *Size:* 10 minutes.

### Movement

**`PATH_MOTION_TYPE` (3) never dispatched at spawn.**
`place_creature` matches movement types 1/2/4; 3 falls into `_ => {}`.
*Reach:* **38 spawns with 1,610 `creature_movement` rows stand permanently still** — Sand Shark ×12,
Coral Shark ×8, Brood of Nozdormu ×5, Pridewing and Highperch Soarer ×3 each, Wandering Forest
Walker ×3, Soaring Razorbeak ×2, Blackrock Drake ×2.
*Size:* hours for ~90% of the effect (extend the arm with `WaypointWrap::Cyclic`); days for the
faithful version, which needs `Spline::init_cyclic_spline`, the `InitCatmullRom` cyclic padding
branch, `MoveSplineFlag::Cyclic`/`Enter_Cycle`, and a `WriteCatmullRomCyclicPath` wire body. That
cyclic spline maths is the only remaining consumer of `spline.cpp`'s and `packet_builder.cpp`'s
untranslated parts.

**`MoveFall` / `FallMovementGenerator` absent.**
`Unit::SetDeathState(JUST_DIED)` runs `if (!CanFly() || !MoveFall()) MoveIdle()`.
*Reach:* 32 flying templates / **260 spawns** — a killed airborne flyer's corpse hangs at death
height instead of dropping.
*Size:* hours. Needs `util.cpp`'s `computeFallTime`/`computeFallElevation` (~35 lines of closed-form
arithmetic, `gravity 19.29110527038574`, `terminalVelocity 60.148003`) plus a `Falling` spline flag —
the timing is `computeFallTime`, not `distance / velocity`.

**Taxi `Trim` + continuous spline.**
Upstream builds **one** spline across a whole flight chain and trims each junction using
`taxi_shortcuts`; the port flies each leg as a separate `SMSG_MONSTER_MOVE`, parking the rider at
every intermediate node. `taxi_shortcuts` appears only in the migration that creates it.
*Reach:* **98 rows** on the busiest junctions (Stormwind–Ironforge, Ironforge–Refuge Pointe); every
multi-hop flight descends and re-ascends at each junction and takes longer than upstream.
*Size:* ~1 day.

**Taxi persistence format.** The persisted `character.taxi_path` is the legacy space-separated node
list, not upstream's current `resumenode#pathid#pathid`. Self-consistent; an imported CMaNGOS row
would misparse. 0 live rows. Also: resume-after-relog restarts the current leg from its source node
rather than upstream's mid-leg `m_resumeIndex`.

### Gameobjects, loot and items

**`GameObject::GetInteractionDistance` unported — a flat 10-yard gate, and it breaks fishing outright.**
Upstream returns per-type distances: `5.55556` (QUESTGIVER/TEXT/FLAGSTAND/FLAGDROP/MINI_GAME),
`10.0` (BINDER), **`100.0` (CHAIR and FISHINGNODE)**, `0.0` (AREADAMAGE), else `INTERACTION_DISTANCE
= 5.0`. `SpellHandler.cpp:272` enforces it with `IsWithinDistInMap` — a **3D** check that adds both
objects' bounding radii. The port uses one flat `GO_INTERACTION_DISTANCE = 10.0` in **four** places
(`world.rs:64359`, `:64686`, `bot_ops.rs:3151`, `:5331`) with a **2D** `horizontal_distance` and no
bounding radii. The comment above it reads *"upstream per-type distances"* while implementing a
single value — the tag is a claim, not evidence.
*Reach and the concrete break:* all four fishing spells (7620/7731/7732/18248) are `rangeindex 8` =
**10.0–20.0 yards**, and `summon_fishing_bobber` places the bobber at `dis_roll*(max-min)+min +
bounding_radius`. **Every bobber therefore lands strictly beyond the 10.0 gate**, so `CMSG_GAMEOBJ_USE`
on it returns before reaching `use_fishing_node` — fishing is non-functional for a real client. It is
invisible today only because **every existing caller bypasses the gate**: the tests
(`fishing_state.rs:169,208`, `loot_state.rs:4021`) and the bots (`bot_ops.rs:3142`) all call
`use_fishing_node` directly. Separately, 322 questgiver spawns and 23,694 chests are interactable at
10 yd where upstream allows 5.
*Size:* hours — a per-`go_type` match plus 3D distance with bounding radii. The test must drive
`gameobject_use`, not `use_fishing_node`, or it will pass against the bug.

**Gameobject quest highlight is not per-target.**
The parity-bearing upstream site is **`Object::BuildValuesUpdate` (`Object.cpp:665-699`)**, not
`GameObject::Create` — the values `Create` writes are *never sent as-is* for a non-transport GO.
Per observer, upstream recomputes `IsActivateToQuest = ActivateToQuest(target) || IsGameMaster()`:
`ACTIVATE|SPARKLE` for QUESTGIVER/CHEST (only while lootstate is `GO_READY`/`GO_ACTIVATED`),
`ACTIVATE` alone for GENERIC/SPELL_FOCUS/GOOBER, and **`0`** when false. The port writes a constant,
target-independent value **with the polarity of both arms inverted**, and no per-observer GO
values-update lane exists — `set_gameobject_dyn_flags` has exactly one call site, so the state never
changes after create.
*Reach:* **47,715 GO spawns** — CHEST 23,694, GENERIC 10,443, SPELL_FOCUS 3,025, GOOBER 796,
QUESTGIVER 322. Every chest, herb, vein and generic prop sparkles for everyone forever; a questgiver
GO with an available quest never sparkles.
*Size:* ~2 days — needs `mGameObjectForQuestSet`, `HaveQuestLootFor`, `HasQuestForGO`, and a
per-observer GO update lane.
*Tag defect:* `update/object_create.rs:37-46` cites `GameObject::Create`, which is literally true and
parity-irrelevant.

**Conditional loot is gated at view, not at the roll.**
`loot.rs` documents the design as faithful — "upstream … never [gates] at the roll" — which is true
for quest items and **false for conditional ones**: `LootTemplate::Process`, `ExplicitlyChanced` and
`EqualChanced` all `continue` past a conditional entry before rolling.
*Reach:* 8 mixed creature groups + 49 mixed reference groups, consumed by 1,074 creature loot
templates. In a group that awards one slot, the port lets a condition-locked item win and then hides
it from every viewer — **the corpse silently drops one item fewer**.
*Size:* ~4 hours.

**Item enchantment roll scale.**
Upstream rolls `rand_chance()` — uniform **[0,100)** — and walks the cumulative chance; the port rolls
`random_range(0.0..total)` against the group's actual sum. Upstream's own comment confirms the
intent: *"we could get here only if sum of all enchantment chances is lower than 100%"*.
*Reach:* **544 of 772 groups sum above 100** (max 131.01). For those, upstream can never reach its
tail candidates while the port rolls them proportionally — so **1,194 item templates roll a
different random-suffix distribution than retail**, in both which suffixes are possible and each
one's probability.
*Size:* ~2 hours — roll `0.0..100.0` and add upstream's integer-truncated second pass (which only
fires for the 245 groups summing 99.52–100.0).

**`Loot::Update` chest restock / `SetChestDespawn`.** `chest.chestRestockTime` and the 5-minute
part-looted despawn are unported. *Reach:* 130 chest templates / 385 spawns; no herb or vein carries
it, so gathering is unaffected.

**`Loot::GetQualifiedWeapons` / `CreatureStaticFlags::CAN_WIELD_LOOT` (0x80).** Upstream prepares body
loot at spawn and sets `VIRTUAL_ITEM_SLOT_0..2` from the first qualifying weapons in the loot table.
*Reach:* 38 templates / 233 spawns (confirmed 2026-08-06 against `creature_template.staticflags1 &
128`); cosmetic (weapon models). *Size:* ~half a day — needs loot rolled at spawn rather than at
death.

> **DEFERRED 2026-08-06 — do not attempt this without doing the corpse-gating first.** The blocker is
> not the roll, it is that `loot_state.loot` presence currently *means* "lootable" with no death test
> anywhere:
>
> - `crates/world-core/src/world.rs` (`dynamic_flags_for`) sets `UNIT_DYNFLAG_LOOTABLE` on nothing
>   but `self.sim.loot_state.loot.contains_key(&unit)`. Rolling at spawn would light the loot
>   sparkle on **233 living creatures**.
> - `crates/world-core/src/world/map_data_reads.rs` pairs the presence check with `health == 0`, so
>   the two conventions already disagree.
> - Seven further `contains_key` sites on `loot_state.loot` gate the loot-open paths
>   (`world.rs` ~:73219/:73314/:73580/:73609/:73653/:73673).
>
> Doing this properly means auditing all ~8 presence checks and giving `LootEntry` an explicit
> corpse/alive discriminant — a real change to the loot state machine, traded for a cosmetic weapon
> model. It is deliberately left rather than half-done: a spawn-time roll into a *throwaway* loot
> object would be worse than not porting it, because upstream's whole point is that the weapon you
> see wielded is the weapon you actually loot.

**`Loot::GetLootItemsListFor` + the `item_loot` table.** An opened-but-unlooted lockbox loses its
contents on logout.

**Smaller gameobject items.** `SetCooldown` (GO use cooldown; low classic reach). `SetInUse` —
`GO_FLAG_IN_USE` is *read* by `gameobject_use_if_free` but never *set*, so the flag can only ever
arrive from the DB. `SetGameObjectGroup`/`ClearGameObjectGroup` — the port has `spawn_groups.rs` for
spawn groups but not the GO-group membership hooks. `HasStaticDBSpawnData` (guards `.gobject delete`).
`GetNameForLocaleIdx` (GO locale names). `TriggerDelayedAction`, `IsMoTransport`,
`SetCapturePointSlider` — no classic reach found. `GetWorldRotation`/`GetLocalRotation`/
`UpdateRotationFields` are partial: the create packet patches all four `GAMEOBJECT_ROTATION` slots,
but there is no packed-quaternion accessor (low reach — classic has no transport-relative GOs).

**`Loot::PrintLootList`, `LootMgr::CheckDropStats`, `ExistsRefLootTemplate`.** GM diagnostics and BG
player-skinning validation.

**Loot startup validation family** (`LootStore::Verify`, `CheckLootRefs`, `ReportUnusedIds`,
`ReportNotExistedId`, `IsValidItemTemplate`, `LootTemplate::Verify`). Log-only; the port substitutes a
runtime `MAX_LOOT_REF_DEPTH` cycle fuse.

### Mail

**~~`MailDraft::prepareItems` / `Mail::prepareTemplateItems`~~ — FIXED (`fix/mail-template-items`,
`fix/mail-prepare-template-items`).** `mail_loot_template` is loaded into `LootStore::mail`
(rate-neutral, matching upstream's `ratesAllowed = false`), `mail::prepare_items` mints the
attachment, `entities::insert_mail_item` persists the `item_instance` with no placement, and
`mail_ops::send_template_mail` posts the mail. Both senders are wired:
`quest_template.rewmailtemplateid`/`rewmaildelaysecs` on the reward path (74 quests) and the
`SEND_MAIL` db-script command (the runtime warning is gone). The deferred half is ported too:
migration 0085 adds `mail.has_items`, and `mail::prepare_template_items` runs from the character
load (`Player::_LoadMails`) to mint the items of any template mail posted while its receiver was
offline, flagging each mail so it is generated exactly once — including after the attachment is
taken. *Was:* 75 `mail_loot_template` entries; blocked 74 quest reward mails plus the event mail's
item.

**`MassMailMgr.cpp`** — whole file absent (`AddMassMailTask` ×3, `Update`, `GetStatistic`).
*Reach:* dormant. One `game_event_mail` row (event 17 Scourge Invasion, serverside, never
auto-starts), reachable only via `.event start 17`, fanning to 644 characters. The other three
upstream callers are `.send mass mail/items/money` — GM commands the port does not have either.
*Size:* ~4h queue + drain, ~3h for the `game_event_mail` load and `SendEventMails` hook (which must
be raised to the world loop, since `apply_event` is per-map and mass mail is cross-map).

### Battlegrounds and outdoor PvP

**`creature_battleground` / `SpawnEvent` never loaded.** The port loads `gameobject_battleground`
(banner→node) but nothing reads `creature_battleground`; it appears only in the migration that
creates it, while `gameobject_battleground` is read in nine places.
*Reach:* **1,033 rows** (923 AV / 108 AB / 2 WSG), 26 of them spirit guides. Both factions' spirit
guides and stablehands stand at every node simultaneously — and the port's spirit-healer flow keys on
a real creature guid, so this is not cosmetic. *Size:* ~1 day.

**`SMSG_BATTLEGROUND_PLAYER_JOINED` (0x2EC) / `_LEFT` (0x2ED).** Neither opcode constant nor sender
exists. `MSG_PVP_LOG_DATA` covers the final scoreboard, so the loss is the live participant list.
*Reach:* every match. *Size:* ~1 hour.

**`BattleGroundMgr::ToggleTesting`.** Dev-only (start a BG with one player).

**`OutdoorPvPMgr::GetScriptOfAffectedZone`.** Zones 2017 Stratholme, 2057 Scholomance (EP) and
3428/3429/3456 (AQ) appear nowhere; upstream adds those players with `isMainZone=false`, granting the
Echoes-of-Lordaeron / Cenarion Favor buff while correctly suppressing world states.
*Reach:* every player entering those zones loses a buff they should keep. *Architectural wrinkle:*
they are instance maps and outdoor-PvP state is map-local to the continent, so the tower count needs
snapshotting onto the player or sharing cross-map. May already be booked as an `outdoor_pvp__OutdoorPvP`
F1–F4 delta.

### Spells and auras

**`GetErrorAtShapeshiftedCast` — form/stance cast gating absent entirely.**
`SpellMgr.cpp:389-433`. The port's `SpellTemplate` has **no `stances`/`stancesnot` field**: the
columns are never SELECTed (`spells.rs:1810`), `Reason::OnlyShapeshift` does not exist anywhere, and
`player.shapeshift_form` is read at exactly one place (`cast_state.rs:907`) for the *mount* check.
*Reach:* **522 spells carry `stances`, 219 carry `stancesnot`.** Every druid form ability (Maul,
Shred, Swipe, Bash, Prowl, Frenzied Regeneration) and every warrior stance ability (Overpower,
Revenge, Whirlwind, Shield Block) is server-side castable from the wrong form or no form at all.
*Size:* days. Needs the two columns, `SpellShapeshiftForm.dbc flags1 & 1` (actAsShifted),
`SPELL_ATTR_NOT_SHAPESHIFT`, `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED`, and the
talent-`LEARN_SPELL` bypass.

**Diminishing-returns duration ladder absent.**
`SpellMgr.cpp:2713-2792` (`IsDiminishingReturnsGroupDurationLimited`, `…Diminished`,
`GetDiminishingReturnsGroupType`, `IsSubjectToDiminishingLevels`) plus `Unit.cpp:8863
ApplyDiminishingToDuration`. The port classifies the group correctly (`spells.rs:949`) and pins it on
the holder (`auras.rs:372/579`), but `holder.diminish_group` is read at exactly one place —
`aura_state.rs:978`, for holder *uniqueness*. There is **no `m_Diminishing` equivalent**:
`dr_level|DiminishingLevel|diminishing_level|dr_stack` returns zero hits across the workspace.
*Reach:* all PvP crowd control. A second Kidney Shot, Sap, Fear or Polymorph lands at **full duration,
forever**. *Size:* days — new per-target DR-level state with the 15-second decay.

**`LoadSpellProcItemEnchant` — weapon-enchant PPM read from the wrong table.**
`world.rs:44643` takes the PPM from `spell_proc_event.ppmrate`; the data lives in
`spell_proc_item_enchant`, which is never loaded. Verified: the seven carriers have **0 rows** in
`spell_proc_event`, and their `SpellItemEnchantment.dbc effect_points_min` is **0** — so every one
falls through to `delay_ms * 1.8 / 1000`.
*Reach:* 7 rows, but they are the commonest enchants in the game. **Fiery Weapon (13897, 6 PPM)** on
a 3.0s weapon: upstream `3000*6/600 = 30%` per swing, port `5.4%`. **Frostbrand (8034, 9 PPM)**: 45%
vs 5.4% — an 8× miss on a core shaman imbue. Crusader (1 PPM) lands near-correct by coincidence.
*Size:* hours — a 7-row table load and a lookup swap. The same commit should split the off-hand
fallback: upstream's `GetWeaponProcChance` uses **1.6** for off-hand where the port hardcodes 1.8.

**`SelectAuraRankForLevel` — the `SPELL_FAILED_LOWLEVEL` gate.**
`SpellMgr.cpp:1167`, three real callers. `rg LowLevel crates/world-core/` finds only `FOOD_LOWLEVEL`
and reputation rates. Note the **downrank arm is default-off upstream** (`AutoDownrank`, false), so
what is missing is the *reject* half: a positive-aura spell with `spellLevel > targetLevel + 10` and
no `SPELL_ATTR_EX2_ALLOW_LOW_LEVEL_BUFF` must fail. In the port a level-60 druid lands rank-7 Mark of
the Wild on a level-20, and `SpellAuras.cpp:499`'s `if (!actualSpellInfo) continue;` means area-party
buffs should skip too-low members entirely. *Size:* hours.

**`LoadSpellPetAuras` / `CastPetAuras` / `PetAura` — `spell_pet_auras` never read.**
The table exists in `0001_initial_schema.sql:2686` and is referenced by nothing in `crates/` or
`bin/`. *Reach:* **24 rows**, all live talent ranks confirmed against `Talent.dbc` — 23785 and
23822-23825 (**Master Demonologist**, family-keyed on pets 416/417/1860/1863), 19578/20895 (**Spirit
Bond**), 19028, 28757. Warlock and hunter pet talents silently do nothing. *Size:* hours to a day —
needs the dummy-effect → owner `m_petAuras` → pet-cast chain.

**`spell_area` / `GetSpellAllowedInLocationError` / `SpellArea::IsFitToRequirements`.**
The table has 5 rows and **4 are TBC leakage** (spell 31906). The hardcoded arm covers
`SPELL_ATTR_EX3_ONLY_BATTLEGROUNDS` (6 spells) plus ids 22563/22564/2584/22011/22012/24171. Smallest
real item in the audit; none is player-castable in a way that breaks.

**`spell_cone` (709 rows)** — loaded by `ObjectMgr::LoadSpellTemplate`, read by `Spell::GetCone`; the
port has no cone-angle table and uses the 60° default everywhere.

**`IsCastEndProcModifierAura` — uncertain, needs one follow-up read.** The port's
`proc_spell_aura_triggers` (`world.rs:31634`) is a different function; the spellmod-charge-at-cast-end
path was not located. Flagged rather than claimed.

### Data-driven scripts (dbscripts)

The dispatch itself is complete — the port's arm set is **byte-identical** to the live data's command
set (49/49 across 6,141 rows in the ten `dbscripts_on_*` tables), buddy resolution is complete, and
the `SCRIPT_FLAG_*` values were checked against `ScriptMgr.h:152-166` rather than trusted. What is
missing is data plumbing around it:

**`condition_id` never loaded — the first line of `ExecuteDbscriptCommand`.**
`ScriptMgr.cpp:1769` gates *every* command on
`IsConditionSatisfied(condition_id, …, CONDITION_FROM_DBSCRIPTS)`. The port's loader never SELECTs
the column and `Step` has no field for it.
*Reach:* 22 rows, two visibly broken encounters. **Zul'Gurub's Brazier of Madness** (GO template
180327): four `TEMP_SPAWN_CREATURE` rows gated on conditions 6029-6032 — without the gate **all four
Edge of Madness bosses spawn at once**. **Lunar Festival portals** (180867): eight `CAST_SPELL` rows
gated on faction conditions 3/4 — a player receives **all eight** teleports. Plus creature_movement
1487404 (Karu says both text variants), 929800 (Donova spawns 3 ambushers instead of 1), gossip 2208,
creature_death 4543.
*Size:* hours. The port already has a 112 KB conditions engine and already calls it for
`TERMINATE_COND`. One column, one call.

**`dbscript_random_templates` never loaded.** `LoadDbScriptRandomTemplates` +
`GetRandomScriptTemplateId`; `rg` finds only two comments admitting the store is not loaded
(`world.rs:30038`, `:51873`). Upstream's `SCRIPT_COMMAND_TALK` uses `datalong` as a
`stringTemplateId`; the port's arm ignores `datalong` entirely and uses `dataint[0]`.
*Reach:* 389 string-template rows over 65 ids, 29 relay-template rows over 8 ids. Of the 34 affected
TALK rows, **30 have `dataint = 0`, so the NPC says nothing at all**; the other 4 say one fixed line
instead of a random one. `START_RELAY_SCRIPT` ignores `datalong2` (3 rows), and EventAI
`ACTION_T_RANDOM_TEXT` (18 `creature_ai_scripts` rows) shares the store. *Size:* hours.

**`CanSpellEffectStartDBScript` / `GetSpellStartDBScriptPriority` — no priority gate.**
The port calls `start_dbscript(ScriptKind::Spell, …)` from both the `EffectDummy` (`world.rs:29256`)
and `EffectScriptEffect` (`:29649`) fallthroughs inside a per-effect-index loop.
*Reach:* exactly one spell diverges across all 21 `dbscripts_on_spell` ids — **19250**
(`Effect[] = [DUMMY, 76, DUMMY]`) fires its script **twice**, and its first step is
`SCRIPT_COMMAND_KILL_CREDIT`, so the player gets **double credit** for the Plaguewood scourge
structures (item 15736, Smokey's Special Compound). The priority-5/4 arms are dead in shipped data.

**`FIELD_SET` (2) / `FLAG_SET` (4) / `FLAG_REMOVE` (5) stubbed on a false premise.**
`world.rs:38147` no-ops them with the comment *"deprecated in classic — present in the command enum
but with no runtime handler"*. **That is factually wrong** — `ScriptMgr.cpp:1829/1897/1911` all have
full handlers calling `SetUInt32Value`/`SetFlag`/`RemoveFlag`.
*Reach:* 10 rows. Quest-end **943 "The Absent Minded Prospector"** removes `UNIT_NPC_FLAGS` bit 2
(QUESTGIVER) at t=0 and restores it at t=66s — the port leaves the `!` up through the whole RP event.
Eight more rows on `UNIT_FIELD_FLAGS` do what the already-ported `MODIFY_UNIT_FLAGS` (48) does.
Quest-end 489 writes display ids into `UNIT_FIELD_STAT2`, an upstream data bug that is harmless
either way. **`SET_ACTIVEOBJECT` (21) shares that arm and is correctly inert** — the port has no grid
activation at all, so its 327 rows are genuinely no-ops. Split the arm; do not touch 21.

**`speed` column never loaded.** `ScriptMgr.cpp:1856/1877/1894/2369` pass it to `MovePoint`/`MovePath`.
All 14 live rows are `MOVE_TO` with `speed = 7` (quest-end 524/930/931/3122, quest-start 3129) —
escort and RP walks run at default speed. *Size:* hours.

### AI and creatures

**`GuardianAI` follow + owner-assist.** Guardians and companions are created as temp spawns in
`guardian_owner`/`summons.guardians`, never in the pet registry `tick_pets` iterates, and none of the
nine `start_follow` call sites is a guardian or critter summon.
*Reach:* 235 guardian-summoning spells + 100 critter spells; 195 `creature_ai_scripts` rows cast one.
A warlock's Doomguard, a shaman's Fire Elemental, engineering dragonlings and **every vanity pet**
stand where they were summoned. Guardians also never cross the room to what is hitting their
summoner. *Size:* ~half a day; the follow generator already exists and already models the distance
band.

**`m_deathPrevented` one-shot latch.** `CreatureAI` fires `JustPreventedDeath` once, re-armed only by
`CreatureSettings::updateFlag(UNKILLABLE, true)`. The port dispatches unconditionally every time
health would reach 0.
*Reach:* ~12 native scripts + 30 `creature_ai_scripts` rows use action 42. Concretely: Mograine at
1 HP with any DoT re-notifies Whitemane every tick, and her handler re-enters combat-script mode and
replays her intro **indefinitely**. The port's Thekal script guards against this by hand and
comments on it; Mograine does not.
*Size:* ~2 hours.

**`GuardAI` tier 2 pet clause.** Upstream rescues against a hostile player's **pet**; the port
implements only player-vs-player. Narrow, PvP-only.

### Duels, pets, players

**`/forfeit` omits Grovel and the combat stop.** Upstream casts spell 7267 (3-second `MOD_STUN`) on
the forfeiter and calls `CombatStopWithPets(true)` on both players; the port calls only
`duel_complete`, so `player_combat_until` and any in-progress cast survive. *Reach:* every duel
forfeit. *Size:* ~30 minutes.

**`ObjectMgr::LoadPetNames` / `GeneratePetName`.** Every warlock summon is named from
`creature.name` — every Imp is called "Imp". *Reach:* 260 name rows over 4 classic demons; 68 warlock
characters live. Hunter pets are unaffected (upstream also uses the template name there).
*Size:* ~3 hours.

**`.pet levelloyalty` grants `LOYALTY_MAX` (17,500) in one call**, where upstream loops a count
(default 1) granting one level (4,500 on a rebellious pet), and the port drops the optional count
argument entirely. One invocation jumps a pet nearly to Best Friend. *Size:* one line.

**`.taxicheat off` wipes the persisted taximask.** `let word = if on { u32::MAX } else { 0 }` — then
persists. Upstream's `SetTaxiCheater(false)` clears a runtime bool and the real mask survives.
**Destructive and persisted: it permanently erases every flight path the character legitimately
learned.** *Size:* ~30 minutes.

**`Pet::SetTP` / `GetDispTP` — training points never reach the client.**
Upstream writes `UNIT_TRAINING_POINTS` with the client's negated encoding (`-m_TP` when TP < 0, else
`-(m_TP+1)`). The port keeps `training_points` as server state only (`pets.rs:309`,
`pet_ops.rs:389`, `world.rs:49210`); `rg -i training crates/world-core/src/update crates/wire/src`
returns **zero hits**. *Reach:* all **315** live pets — the pet spellbook always shows 0 training
points. *Size:* hours.

**`Pet::LearnPetPassives`** — `sPetFamilySpellsStore` (built in `DBCStores.cpp:377`) is never
consulted; there is no `pet_family_spell` equivalent. Affects every tamed pet's family passives.

**`Player::IsPetNeedBeTemporaryUnsummoned` / `UnsummonPetTemporaryIfAny` + `PetUnsummonAtMount`.**
`rg "IsPetNeedBeTemporaryUnsummoned|UnsummonPetTemporaryIfAny"` → **0 hits**; the whole temp-unsummon
lifecycle is absent. *Reach:* 315 pets × every mount and taxi flight. *Size:* days.

**`Pet::TryLoadFromDB` prechecks — uncertain.** The Call Pet path exists (`world.rs:28529`, `:38582`,
`:39887`) and `SPELL_FAILED_NO_PET` is produced, but the `SPELL_FAILED_TARGETS_DEAD` (dead saved pet)
and `mandatoryPetType` → `SPELL_FAILED_BAD_TARGETS` arms were not located. Needs one follow-up read
of the summon-pet effect.

**Smaller pet items:** `CanTakeMoreActiveSpells` (the `ACTIVE_SPELLS_MAX` chain-dedup cap),
`unlearnSpell` (`learnSpell`/`removeSpell`/`addSpell` are present), `CleanupActionBar` as a named
routine, `PlayDismissSound` (cosmetic), `ResetCorpseRespawn`.

**`ObjectMgr::GetGoBackTrigger`.** The login-inside-a-locked-instance fallback ladder; the port ports
only `Player::LoadFromDB`'s entrance relocation.

**`CheckPetName` charset/profanity half** — documented in-port at `pet_ops.rs:313`.

### World driver, sessions and config

Of 243 enumerated `World.cpp` config knobs, **194 are present**, 13 more under different names
(the `Rate.Creature.*` family maps onto `[rate.creature.*]`), and 13 are N/A by an existing rule
(ADR 0013 nav knobs, `CleanCharacterDB`, infrastructure keys). The remaining 23 are real:

**Login queue — `AddQueuedSession` / `GetQueuedSessionPos` / `RemoveQueuedSession` / `SetPlayerLimit`.**
`config.rs:175` declares `player_limit` with a default of 100 and a doc comment about reserving slots
for GMs, and has **exactly two references — its declaration and its default**. There is no queue and
`AUTH_WAIT_QUEUE` is never sent. *Reach:* every login once the realm is full. *Size:* days.

**`CONFIG_FLOAT_SIGHT_GUARDER` (50.0)** — `CreatureAI.cpp:46` and `PetAI.cpp:65` set
`m_visibilityDistance` from it. *Reach:* every guardian and pet on every map. *Size:* hours.

**`DetectPosCollision` (default true)** — the collision-aware arm of `Object::GetNearPoint`. Pairs
with the `ObjectPosSelector` item above. *Reach:* every summon, spawn and pet placement.

**`GridUnload` (true) — REOPENED, needs a user decision (see `DIVERGENCE_REGISTER.md` D2).** I marked this resolved unilaterally; divergence is not mine to decide. The evidence below stands as an argument, not a verdict. The audit's original framing ("memory grows with the
set of grids ever touched") is **wrong**, and the knob is meaningless here rather than missing:

- **The port loads eagerly, not lazily.** The spawn query in `entities/world_load.rs` is
  `WHERE c.map = $1` — every creature for a map at map startup, with no grid or position filter.
  Upstream needs `GridUnload` because it loads grids lazily as players approach, so without unloading
  memory climbs toward the all-spawns ceiling. The port is *at* that ceiling from startup. There is
  no lazy grid load, so there is nothing to unload.
- **The genuinely large consumer already evicts.** `NavMap` builds tiles lazily off-thread and evicts
  them to track the active area near players — LRU, a hard resident cap (`evict_to_cap`), and idle
  eviction (`evict_idle`). That is the "tens of GB per continent" problem, and it is solved.
- **The CPU half of what grids do is already there.** `MOVEMENT_ACTIVE_RANGE_SQ` (160 yd around a
  player, `world.rs:401`) gates whether a mover locomotes at the 20 Hz cadence or falls back to the
  500 ms world tick — tagged `upstream: Map ACTIVE-grid radius` — plus a `dormant_creatures` set for
  event-inactive and respawn-pending spawns.

Measured: ~2.8 GiB resident for two continents and 51k creatures. The known scaling wall is the
single-threaded per-map tick, not memory. **If the user accepts this argument**, it belongs in `docs/porting/M4I_AUDIT.md` under "Intentional divergences" — the only place a skip is legitimate. Until then it is an open question, not a skip.
*What would reverse this:* entity state becoming lazily loaded, or a dynamic population that grows
without bound (summons are clamped at `MAX_SUMMON_COUNT = 64` and corpses decay to bones, so there is
no such population today).

**`CharDelete.Method` / `MinLevel` / `KeepDays`** — soft-delete plus restore. *Reach:* all character
deletions. *Size:* days.

**`character_stats` + `PlayerSave.Stats.MinLevel` / `SaveOnlyOnLogout`** — the armory stats table is
absent from the port entirely.

**`CreatureLinkingAggroDelay` (2000)** — the port *has* `crates/world-core/src/linking.rs`; the delay
is hardcoded or absent. *Reach:* 155 `creature_linking_template` rows.

**`Autoload.Active` (true)** — `*_EXTRA_FLAG_ACTIVE` spawns forced active. *Reach:* 6 creature and 7
GO templates carry the flag.

**`Event.Announce`** (67 `game_event` rows), **`MassMailer.SendPerTick`**, **`Network.KickOnBadPacket`**,
**`TaxiFlightChatFix`**, **`TradeSkill.GMIgnore.MaxPrimarySkillsCount`** (the other two
`TradeSkill.GMIgnore.*` are present), **`Channel.RestrictedLfg`**, **`AutoDownrank`**,
**`Spawns.ZoneArea`**, **`RabbitDay`** — each hours, most default-off.

**`World::UpdateRealmCharCount` / `_UpdateRealmCharCount`** — the per-realm character count shown in
the client's realm list.

**`World::InvalidatePlayerDataToAllClient`** — the name-cache invalidation after a rename. `.character
rename` **is** ported, so a rename currently leaves stale names in every other client's cache.

**`World::LoadSpamRecords`** — chat antispam records.

**`KickAll` / `KickAllLess` / `WarnAccount` / `RemoveBanAccount`** — account admin is routed to the
gRPC control plane by `MAPPING.md`, but the *world-side kick sweep* that `ShutdownServ` uses has no
counterpart.

**`ResetWeeklyQuests` / `InitWeeklyQuestResetTime`** — **dead against 1.12 data** (0 quests carry
`questflags & 32768`). But the tail call `GameEventMgr::WeeklyEventTimerRecalculation` recomputes the
Darkmoon Faire / lunar / easter schedule types and is **not** dead. Port only the tail.

**Present under a Rust-native name, invisible to a symbol sweep:** `ServerMaintenanceStart` /
`InitServerMaintenanceCheck` / `FlushRankPoints` are implemented in
`crates/world-core/src/entities/honor.rs` (`load_honor_maintenance_day` + the standings batch) with
**no `upstream:` tag naming either C++ symbol**.

### Accounts, chat, tickets, tooling

**`Chat/debugcmds.cpp` — no `.debug` command table exists.** Around six of ~50 have near-equivalents
under other names, and the visibility/perf/spawn-list family is architecturally replaced by
`WorldInspectService` + `omangos-mcp` + `bot-inspector`. Genuinely absent with no counterpart:
`.debug get/set/mod value{,byindex,byname}`, `get/set/moditemvalue`, `listupdatefields`, `byte`,
`moveflag`, `debugflags`, `setaurastate`, `anim`, `getitemstate`, `lootrecipient`, `spellcheck`,
`spellcoefs`, `spellmods`, `taxi`, `play {cinematic,sound,music,petdismiss}`, all thirteen
`.debug send *`, `script {help,command}`, `utf8overflow`, `chatfreeze`, `opcode{out,inc}history`,
`packetlog`, and all four `.debug dbscript*`. *Reach:* zero data-driven; GM/dev only.

**In-game GM ticket workflow.** Resolution moved to the web portal, so `.ticket go`, `.ticket goname`,
`.ticket whisper` and `.ticket sort` are absent, and `.tickets queue on|off` cannot work because
`system_status_body()` hardcodes `STATUS_ENABLED` — **the queue can never be closed**. The data for
`.ticket go` already exists (`gm_ticket.map/position_x/y/z`); nothing reads it. Also absent:
escalation levels, assignee, `TicketChatIncoming/Outgoing`, `HookGMTicketWhisper`/`WhoQuery`,
`ShowMOTD`, survey ingest, `UpdateTicketQueueTimers`. *Size:* hours for the `go`/`goname`/`queue`
subset; needs-a-subsystem for in-game GM chat routing.

**`.send` GM command family** (`mail`, `items`, `money`, `message`, `mass *`) — no rows in the
85-row command table.

**`Chat/Level2.cpp` command surface: 74 of 97 reachable paths present**, 8 more N/A by rule
(`lookup account|player *` → the gRPC admin plane; `mmap loadedtiles|loc|path|stats` → ADR 0013,
replaced by `tools/nav-viewer`). `docs/gm-commands.md` (248 commands) is a reliable index, and
`UPSTREAM_BUGS.md` U1-U5 are `.wp` defects deliberately not reproduced. The genuine gaps:
`.go object <guid>` (the port has `.go creature` but no object form — 47,715 GO spawns),
`.character reputation [name]` (the only `.character` leaf besides `rename`),
`.pool <id>` bare (`HandlePoolInfoCommand`; the port has only `.pool list`/`.pool spawns`, over 4,208
`pool_template` rows), `.gobject nearspawned [dist]` (lists **in-world** GOs with spawn-group id,
where `.gobject near` queries the DB table instead), `.loot stats` / `.loot fullstats`, and
`.server corpses`. Hours each.

**`AccountMgr::ChangeUsername`** — zero in-server callers upstream.

**`Server/PacketLog.cpp`.** No PKT 3.1 writer, no `PacketLogFile` config key; `crates/golden`
*consumes* captures taken from the reference server but cannot produce them. Not listed in
`MAPPING.md`'s Do-NOT-port table. *Reach:* zero gameplay; the cost is that golden fixtures can only
be captured from CMaNGOS, never from OMaNGOS itself. *Size:* hours.

**`mmap.enabled` / `mmap.ignoreMapIds` operator knobs.** Config surface only; defaults make them
no-ops, and `IsIgnoringMMAP` returns FORCED for player-controlled units anyway.

**`spell_scripts` DB name-binding.** The port binds scripts by compile-time id and never reads
`vanilla.spell_scripts` (447 rows). 137 of those ids have an id-bound Rust script; the other 310 bind
to nothing **with no diagnostic**, where upstream emits two `outErrorDb` warnings. Adding a
`spell_scripts` row on a live server is a no-op here. Content-authoring hazard rather than a runtime
bug.

**`spell_cone` (709 rows).** Loaded by `ObjectMgr::LoadSpellTemplate`, read by `Spell::GetCone`; the
port has no cone-angle table and presumably uses the 60° default everywhere. Belongs to a spells
audit.

**`spawn_group_linked_group` (7 rows)** is not read by `LoadSpawnGroups`.

**`Cinematics/CinematicMgr.cpp` camera-follow** (`BeginCinematic`/`EndCinematic`/
`UpdateCinematicLocation`) and **`M2Stores.cpp`**. The trigger half is ported; the remote-sight
`VISUAL_WAYPOINT` camera follow is not, and `MAPPING.md:141` already records it as data-blocked.
*Reach:* 10 `CinematicSequences.dbc` rows, 2 camera gameobjects — **the client renders the movie from
its own data, so this is anti-cheat/observation only and no 1.12 player can see the difference.**
*Size:* 2–3 days, and it needs an extractor pass emitting the 10 camera `.m2` files first. The
deferral should be a named ledger item rather than a parenthetical.

**`Weather` season boundary** is one day early (`day_of_year()` is 1-based, `tm_yday` is 0-based).

**`WorldStateExpression` function 7 (`OLD_DIFFICULTY_ID`)** returns 0 where upstream returns -1,
flipping expression 3409. Unreachable: no `creature_spell_list` row references its conditions.

---

## Gaps — content (ScriptDevAI)

Content is the best-covered surface in the port: **382 of 394 live upstream scripts are bound
(~97%)**, and **every `boss_*` and `mob_*` AI in every raid and dungeon is present** — not one
encounter AI is missing. The registry carries 855 keys, and the port additionally ships ~44
vmangos-sourced scripts CMaNGOS has no script for at all (Darrowshire, Stitches, the Silithus ritual
chain, Riggle Bassbait, corrupted Felwood plants). The gaps are area-trigger arms, `SEND_EVENT`
relays and trigger-NPC helpers — plus one that is not a script at all:

**Blackrock Spire encounter state is never persisted.**
`instance_blackrock_spire.cpp:295-329` writes all six encounter slots to `m_strInstData` and calls
`SaveToDB()`; `Load()` reads them back, demoting `IN_PROGRESS` → `NOT_STARTED`. The port's
`blackrock_spire.rs` implements no `persisted_state`/`restore_state`, and the gate at
`world.rs:18398` is keyed on `persisted_state().is_some()` — so map 229 never saves or loads.
*Reach:* verified on the live DB — `instance_template` map 229 has **`reset_delay = 3`**, the same
saved-instance class as Zul'Gurub and AQ20, over **599 spawns**. BRS not being a "regular raid" does
not exempt it: the lockout is real, so a group that kills Pyroguard Emberseer or clears the Stadium
and then meets a server restart returns to a re-locked Hall of Binding and a re-armed Stadium event.
Only seven map scripts persist (MC, BWL, Naxx, ZG, Onyxia, AQ20, AQ40) and 229 is not among them.
*Size:* hours — `persisted_state`/`restore_state` over the six slots with upstream's demotion on load.

**`event_naxxramas` 10536 / 10537 — Kel'Thuzad's shackle clear.** Upstream (`naxxramas.cpp:803-820`):
when more than `MAX_SHACKLES` Guardians of Icecrown are shackled, KT yells and casts
`SPELL_CLEAR_ALL_SHACKLES`. Absent, so the shackle-cheese on the add wave is unmitigated. Reachable
on **every** KT pull.

**`event_weekly_chromatic_selection` (BWL, 20 event ids).** Upstream's `InitiateBreath` /
`InitiateDrakonid` store the choice on the instance, fixing Chromaggus's breath pair and Nefarian's
drakonid tunnels **for the lockout**. The port rolls both breaths in `ChromaggusAi::default()`
(`blackwing_lair.rs:461`) and picks a random spawner per tunnel (`:1298`), so a wipe re-rolls both
and the raid cannot pre-position for a known pair. The Chromaggus half is disclosed in the module
doc; the Nefarian half is not. *Reach:* every BWL lockout.

**Two genuinely broken quest escorts.** `npc_dorius_stonetender` (entry 8284, quest 3367 "Suntara
Stones", L40) — the escort AI is absent while the DB ships **34 `script_waypoint` rows** that nothing
consumes. `npc_captured_arkonarin` (entry 11016, quests 5202/5203 "A Strange Red Key" / "Rescue From
Jaedenar", L49) — same shape.

**Rune of the Defiler fires the wrong spell from the wrong object.**
Verified against `gameobject_template`: **153203** is the type-8 spell focus (`data2 = 153204`, its
linked trap) and **153204** is the type-6 trap carrying `data2 = 2` (radius) and `data3 = 12885`
(Teleport to Razelikh). Upstream binds `go_rune_of_the_defiler` to the **trap**, so a player holding
the Ward of the Defiler (item 10757) is teleported to Razelikh's plateau. The port binds
`lib.rs:692` → `153_203 => (12_938, 10_757, 5.0)`: the **spell focus**, spell **12938 Fel Curse**,
radius **5.0**. Spell 12885 is referenced nowhere in `crates/`. The Fel Curse dummy is itself inert
(its `spell_fel_curse` script has no `spell_scripts` row in this DB), so the final step of quest 3628
"You Are Rakh'likh, Demon" simply does nothing. *Reach:* 4 rune spawns, one L50 quest chain.

**Remaining instance arms.** `event_cthun_reset` (9738 — upstream sets `TYPE_CTHUN = FAIL`; the port
has no reset-trigger path). `npc_ouro_scarab` / `npc_ouro_trigger` (AQ40 — the mounds summon scarabs
correctly at `temple_of_ahnqiraj.rs:1988`, but the scarab AI and health-carryover trigger are
unported). `at_naxxramas` 4113 (Thaddius door — `SAY_THADDIUS_GREET` plus `TYPE_THADDIUS = SPECIAL`,
which has no other consumer upstream; cosmetic).

**Deliberate substitutions, already documented in-code — listed so they are not re-filed.**
`at_stomach_cthun` (4033/4034/4036): the port ejects on a timer from `CthunBodyAi` rather than on the
chamber triggers (`temple_of_ahnqiraj.rs:2306-2311`); the outcome matches. `event_razorgore_possess`
(8302) and `npc_blackwing_orb`: left unbound on purpose to avoid double-firing the possess
(`lib.rs:682-684`). Scourge Invasion necropolis and spawner AIs: replaced by the world-layer
orchestrator (`world_scripts/scourge_invasion.rs:95-120`), and the whole event is game-event gated.

*Scope caveat:* this audit answers **is it wired and reachable**, not **is every timer and threshold
faithful**. Depth was sampled on MC, BWL, Naxx, AQ40, ZG, BRD and Stratholme (port line counts run
0.9-1.2× the corresponding upstream folders); per-encounter behavioural parity is a separate pass.

## Documentation defects found during the audit

- `MAPPING.md:109` calls `game/BattleGround/*` a "later phase" while `UPSTREAM_SYNC.md:172` marks it
  ported — 3,532 lines of implemented code. The two contradict each other.
- `MAPPING.md:151` pointed the extractor at `bin/extractor`; it is `tools/extractor`. **Fixed** in
  `64ab0c2e` — the wrong path caused an agent to report the crate missing entirely.
- `UPSTREAM_SYNC.md:181` marks the whole `game/Mails/*` glob **ported** with no qualifier, while an
  entire file of that glob is absent.
- `COVERAGE_GRANULAR.md` #41 ("city guards don't defend attacked players") and
  `ai__TotemAI_PetAI.md` ("GuardAI has no counterpart here") are both contradicted by `guard_assist`,
  which exists and is wired into the tick across 1,285 guard spawns.
- `crates/wire/src/lib.rs:655` cites `PacketBuilder::WriteStopMovement`, a symbol that does not exist
  in this checkout; the bytes emitted are correct, only the tag is wrong.
- `MAPPING.md:152-156` — the "Reference-checkout caveat" warning that the oracle is a modded
  Eluna/SoloCraft fork is **stale**. `grep -c "Eluna\|SoloCraft" src/game/World/World.cpp` in the
  oracle returns **0**; HEAD is clean upstream at `ead2f062b`. Delete the paragraph.
- `crates/world-core/src/world.rs:64358` — the comment reads "upstream per-type distances" above a
  single flat `10.0` constant. The comment describes upstream; the code does not implement it.
- `crates/world-core/src/world.rs:38147` — the `2 | 4 | 5 | 21 => {}` arm justifies itself with
  "deprecated in classic … no runtime handler", which is false for 2/4/5 and true only for 21.
- `crates/world-core/src/config.rs:175` — `player_limit` carries a doc comment describing GM slot
  reservation, but has zero consumers; the doc implies a feature that does not exist.
- `crates/world-core/src/entities/honor.rs` — implements `ServerMaintenanceStart`/`FlushRankPoints`
  with no `upstream:` tag naming either C++ symbol, so a symbol-name sync reports it missing.
- Tag-grammar hygiene: `MAPPING.md` mandates `upstream: classic/src/game/...`, but many tags use bare
  filenames, brace expansion or symbol names alone — and the dbscript dispatch annotates **enum
  constants** (`// upstream: SCRIPT_COMMAND_TALK`) rather than files, hiding ~45 tags from any
  file-based sweep. That is what made the candidate heuristic noisy; a lint would pay for itself.

---

## Proven dead in 1.12 data — do not port, do not re-investigate

- **Empty tables:** `locales_creature`, `locales_gameobject`, `locales_npc_text`, `locales_page_text`,
  `locales_quest`, `reserved_name`, `pet_autocast_spell_list`, `playercreateinfo_item`,
  `creature_zone`, `gameobject_zone`, `spawn_group_squad`. `item_text` does not exist at all.
- **`NullCreatureAI`** — no row sets `ainame='NullAI'`, *and* `CreatureEventAI::Permissible` returns a
  higher permit value for every creature, so the selector can never fall through to it.
- **`MovementGenerator::IsActive`** — zero call sites in the entire upstream tree.
- **`FollowerReference.cpp`** — all three bodies bottom out in upstream no-ops.
- **`PointTOLMovementGenerator`** — zero callers outside `MotionMaster.h/.cpp`.
- **`SplineBase` Bezier3 mode** — no producer; `MoveSpline::init_spline` only picks Linear or
  Catmullrom.
- **`OutdoorPvP::HandlePlayerKillInsideArea`** — a virtual with no overrides.
- **`CastOwnerTalentAuras`** — an empty stub upstream.
- **`Entities/EntitiesMgr.cpp`** — a licence header plus one `#include`; the header is typedefs only.
- **`pchdef.cpp`** — a precompiled-header translation unit.
- **`VMapFactory::chompAndTrim`/`getNextId`** — dead in the oracle.
- **`SCRIPT_COMMAND_MOVEMENT` with `datalong ∈ {15,18}`** — 0 rows across all 10 `dbscripts_*` tables.
- **`spawn_group_formation.movementtype = 3`** — 0 rows.
- **`Bag::Create`'s `ContainerSlots > MAX_BAG_SIZE` reject** — data max is exactly 36 = `MAX_BAG_SIZE`.
- **`LoadWeatherZoneChances`'s `chance > 100` sanitisation** — 0 of 33 rows exceed 100.
- **`WSE_FUNCTION_MERSENNE_RANDOM`** — appears in 0 of 9,642 expression rows.
- **`RespawnSpawnGroupsInVicinity`** — zero callers upstream.
- **Transport-deck model navmesh** — reachable only by a pet or totem summoned on a moving zeppelin.
- **`LoadSpellElixirs` / `GetSpellElixirMask`** — `grep -rn Elixir src/game` outside `SpellMgr.*`
  returns zero hits. The mask has no consumer in 1.12.
- **`IsSkillBonusSpell`, `IsProfessionOrRidingSpell`, `IsExplicitPositiveTarget`,
  `IsExplicitNegativeTarget`** — zero callers upstream (the last two only inside
  `SelectAuraRankForLevel`).
- **Nine dbscript commands with 0 rows across all ten tables:** 19 `PLAY_MOVIE`, 30 `SEND_TAXI_PATH`,
  33 `RESERVED_1`, 41 `RESPAWN`, 46 `CAST_CUSTOM_SPELL`, 49 `SET_DATA_64`, 50 `ZONE_PULSE`,
  55 `SET_STRING_ID`, 58 `SPAWN_SPAWN_GROUP`. Also the `datafloat` column (0 rows).
- **Three `SCRIPT_FLAG_*` values with 0 rows:** `BUDDY_IS_PET` (0x20), `BUDDY_IS_DESPAWNED` (0x40),
  `BUDDY_BY_POOL` (0x80).
- **`SCRIPT_COMMAND_SET_ACTIVEOBJECT` (21)** — 327 rows, but the port has no grid activation at all,
  so they are genuinely inert. Do not "fix" it along with 2/4/5.
- **`CONFIG_FLOAT_SIGHT_MONSTER` (`MonsterSight`)** — registered at `World.cpp:470` and never read.
  Adding it would mirror an upstream defect.
- **`Quests.Weekly.ResetHour` / `ResetWeekDay`** — 0 quests in 1.12 carry `questflags & 32768`.
  (The `WeeklyEventTimerRecalculation` tail is *not* dead — see the world-driver section.)
- **`ScriptMgr::LoadStringIds`** — expected to be a hole and is not: the 13 `string_id` rows are
  id↔name only, and the port resolves `BUDDY_BY_STRING_ID` numerically off `spawn_group.stringid`,
  which is where classic's only string-id carriers live. Same observable result.
- **`GetSpellCastTimeForBonus`, `CalculateDefaultCoefficient`, `GetSpellAuraMaxTicks`** — N/A by
  design, not gaps: the port bakes coefficients into `spell_template.effectbonuscoefficient*` via
  `crates/db/postload`, documented at `spells.rs:583` and pinned by
  `imported_coefficients_match_reference_data`.
- **Nine `creature_template.scriptname` values that CMaNGOS itself does not implement** — zero files
  in the oracle register them: `mob_archaeras_add`, `npc_theldren_trigger`, `npc_loramus_thalipedes`,
  `npc_mizzle_crafty`, `npc_sentry_totem`, `npc_stone_watcher_of_norgannon`,
  `npc_anachronos_the_ancient`, `spell_anchor`, `spell_dummy_npc`. Any "DB scriptname has no Rust
  binding" sweep will flag these; they are not gaps. `crates/content/src/lib.rs:676-688` already
  documents most of them and its claims held up under check.
- **71 upstream `RegisterSpellScript` names with no port spell binding** — verified by mechanic to be
  folded into the encounter AIs (Decimate at `naxxramas.rs:1126`, Icebolt at `:1502`, Viscidus
  freeze/shatter at `temple_of_ahnqiraj.rs:761`, C'Thun's whole tentacle suite at `:2267-2490`).
  **"Spell script name coverage" is therefore not a usable metric for this port** and should not be
  dispatched as one.

---

## Method notes worth keeping

Two hypotheses this audit ran on turned out to be **wrong**, and future sweeps should not repeat them:

- **Lines-per-`upstream:`-tag does not predict coverage.** `Chat/Level2.cpp` had the *highest*
  lines-per-tag of any file examined and the *best* actual coverage (74/97). `ScriptMgr.cpp` looked
  thin because its 1,165-line dispatch annotates enum constants instead of the file. Citation density
  measures comment style.
- **Symbol-name search misses idiom-absorbed ports.** `ServerMaintenanceStart` is implemented, under
  Rust-native names, with no tag naming the C++ symbol. Several "missing" verdicts died this way.
- **Diffing script `Name = "..."` literals over-reports content gaps by tenfold.** 132 upstream
  script names are absent from `lib.rs` as string literals, but ~120 are bound by **numeric id**
  (instances by map id, area triggers by AT id, GOs by entry) or folded into a sibling AI. A naive
  name diff reports ~30% of content missing; the real figure is ~3%. Resolve by entry/id/map before
  calling anything missing.

What *did* work, and is recommended as the primary oracle next time: **compare the SQL tables each
upstream loader reads against the tables the port ever queries.** Of 250 tables in `vanilla`, 40 are
referenced by no Rust file — small enough to triage by hand, with no false positives from tag style.
Most of the highest-reach findings in this document (`spell_pet_auras`, `creature_battleground`,
`dbscript_random_templates`, `spell_proc_item_enchant`, `taxi_shortcuts`, `mail_loot_template`) are
exactly that shape: a table that exists, carries live rows, and is read by nothing.
