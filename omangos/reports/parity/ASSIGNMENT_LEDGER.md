---
tracks: reports/parity/FEATURE_GAP_AUDIT.md
base_sha: fecebb9b476b09eb124857e20d3c27c2e299c7cd
---

# Assignment ledger

Every gap in `FEATURE_GAP_AUDIT.md` maps to exactly one row here. Nothing is "understood to be
covered" — if it is not on this table with a branch, it is not assigned. This file exists because a
paraphrased-from-memory wave-2 list silently dropped 20 items, including a **destructive** one
(`.taxicheat off`, which permanently erases a character's learned flight paths).

Status: `running` | `queued` | `merged` | `refuted`

## Wave 1 — running

| Branch | Items |
|---|---|
| ~~`fix/shapeshift-cast-gating`~~ | **MERGED** `73638ca3` — `GetErrorAtShapeshiftedCast` (522 + 219 spells) + `SPELL_FAILED_ONLY_STEALTHED` sibling gate (34 rows). live bot check → `fix/bot-stance-form-awareness` |
| ~~`fix/diminishing-returns-ladder`~~ | **MERGED** `59fa58fa` — DR ladder + per-target state + 15s decay; **also fixed two live rogue family masks that were one hex digit too wide**; filed U12 |
| ~~`fix/content-script-gaps`~~ | **MERGED** — BRS persistence, BWL weekly, both escorts, Rune, C'Thun reset, Ouro scarab, Thaddius AT. KT shackles + Ouro trigger **REFUTED** (already ported); filed U13 |
| ~~`fix/dbscript-data-plumbing`~~ | **MERGED** — all five; EventAI reach was 109 rows not 18 |
| ~~`fix/go-interaction-distance`~~ | **MERGED** `bf2aa34e` — `GetInteractionDistance` per-type, 3D, `combat_reach` (NOT bounding radii — brief was wrong); gate moved to `gameobject_use` |
| ~~`fix/loot-divergences`~~ | **MERGED** `6e213662` — conditional gate at roll; enchant scale; chest restock; `item_loot` (migration 0084). `SetChestDespawn` **REFUTED** (already ported). `GetQualifiedWeapons` not done → queued |
| ~~`fix/pet-subsystem-gaps`~~ | **MERGED** — pet auras, training points, family passives, levelloyalty, LEARN_SPELL CheckCast arm. `TryLoadFromDB` + 4 small items → queued |
| ~~`fix/weapon-enchant-proc-rates`~~ | **MERGED** `d3e2c9eb` — `LoadSpellProcItemEnchant`; off-hand 1.6; first-rank chain resolution; `amount != 0` |
| ~~`fix/los-ignore-m2-model`~~ | **MERGED** `f1f11900` — `ignoreM2Model` threaded, full 76-site mapping; brief corrected (AoE gather ignores M2; the `false` site is the dynobject re-filter) |
| ~~`fix/movement-generators`~~ | **MERGED** `28a140c6` — type-3 cyclic + delay-split arms; `MoveFall`; filed U14 |
| ~~`fix/battleground-gaps`~~ | **MERGED** `e48eecba` — `creature_battleground`/`SpawnEvent`; both opcodes; `MAPPING.md:109` was the stale side |
| ~~`fix/mail-template-items`~~ | **MERGED** `95dcc903` — `prepareItems`; `rewmailtemplateid` (74 mails); `rewmaildelaysecs` bigint guarded; `MassMailMgr` deliberately not attempted |

## Wave 1b — dispatched after the ledger audit

| Branch | Items |
|---|---|
| `fix/taxi-subsystem` | **`.taxicheat off` destructive taximask wipe (do FIRST, commit alone)**; `Trim` + continuous spline; `taxi_shortcuts` (98 rows); persistence format (`resumenode#pathid#pathid`); mid-leg `m_resumeIndex` resume |
| ~~`fix/gm-ops-tooling`~~ **MERGED** — ticket queue, `.send` family, 5 Level2 commands; `.go object` **REFUTED** (existed); `.debug`/PacketLog/`.ticket go`/`.loot fullstats` → queued |  <!-- `.debug` command family; in-game GM ticket workflow incl. `system_status_body()` hardcoding `STATUS_ENABLED` so the queue can never be closed; `.send` family; `.go object`; `.character reputation`; `.pool <id>`; `.gobject nearspawned`; `.loot stats`/`fullstats`; `.server corpses`; `PacketLog`; `BattleGroundMgr::ToggleTesting` |
| ~~`fix/zone-and-misc-small`~~ | **MERGED** `2a1bd183` — affected zones (3478 not 3456, no ADR needed); season boundary; WSE fn 7; `near_point_2d`; `CheckPetName` charset. `GetGoBackTrigger` PARTIAL → queued |

## Wave 2 — queued (dispatch after wave 1 merges free the contended files)

| Branch | Items | Blocked on |
|---|---|---|
| `fix/wmo-area-info` | `getAreaInfo`/`WMOAreaTable`; extractor `.navbvh` format bump; `area_at` z-argument; 75 area ids incl. Ironforge 1537 / Undercity 1497 | nothing — dispatch next |
| `fix/dynamic-model-m2-flag` | The dynamic (gameobject) collision tree still blocks unconditionally: `gameobject_models.navgo` stores geometry with no record of which display models came from an `.mdx`, so `MOD_M2` cannot be honoured there. Needs an artifact format bump + re-extract — **same bump as `fix/wmo-area-info`**, so do them together | `fix/wmo-area-info` |
| `fix/wmo-liquid` | `WmoLiquid`/`GetLiquidLevel`; `MLIQ` extraction; lava/slime/drowning in WMO-only instances | `fix/wmo-area-info` (same format bump) |
| `fix/go-quest-sparkle` | `ActivateToQuest` + per-observer `BuildValuesUpdate` GO dyn-flag lane (47,715 spawns) | `fix/go-interaction-distance` |
| `fix/go-smaller-items` | `SetCooldown`; `SetInUse`; `SetGameObjectGroup`/`Clear`; `HasStaticDBSpawnData`; `GetNameForLocaleIdx`; `TriggerDelayedAction`; `IsMoTransport`; `SetCapturePointSlider`; rotation accessors | `fix/go-quest-sparkle` |
| `fix/spell-rank-and-tables` | `SelectAuraRankForLevel` (`SPELL_FAILED_LOWLEVEL`); `spell_area`/`GetSpellAllowedInLocationError`; `spell_cone` (709 rows); `IsCastEndProcModifierAura` (resolve the uncertainty first) | `fix/shapeshift-cast-gating` (same `SpellTemplate` SELECT) |
| `fix/ai-guardian-and-death` | `GuardianAI` follow + owner-assist (235 + 100 spells); `m_deathPrevented` latch (Mograine/Whitemane); `GuardAI` tier-2 pet clause | `world.rs` contention |
| `fix/pet-temp-unsummon` | `IsPetNeedBeTemporaryUnsummoned`/`UnsummonPetTemporaryIfAny` + `PetUnsummonAtMount` (315 pets × every mount/taxi) | `fix/pet-subsystem-gaps` |
| `fix/duel-forfeit` | `/forfeit` Grovel 7267 + `CombatStopWithPets`; `ObjectMgr::LoadPetNames`/`GeneratePetName` (260 rows) | `world.rs` contention |
| `fix/world-driver-config` | login queue (`AddQueuedSession` family, `SetPlayerLimit`); `GuarderSight`; `DetectPosCollision`; `GridUnload` — **RESOLVED, do not port**; instead add an `M4I_AUDIT.md` "Intentional divergences" entry (eager per-map spawn load = fixed ceiling, nav already evicts, `MOVEMENT_ACTIVE_RANGE_SQ` gates tick cost); `CharDelete.*`; `character_stats` + `PlayerSave.Stats.*`; `CreatureLinkingAggroDelay`; `Autoload.Active`; `Event.Announce`; `Network.KickOnBadPacket`; `TaxiFlightChatFix`; `TradeSkill.GMIgnore.MaxPrimarySkillsCount`; `Channel.RestrictedLfg`; `AutoDownrank`; `Spawns.ZoneArea`; `RabbitDay`; `UpdateRealmCharCount`; `InvalidatePlayerDataToAllClient`; `LoadSpamRecords`; `KickAll` sweep; `WeeklyEventTimerRecalculation` tail only | `world.rs` contention |
| `fix/object-pos-selector` | `ObjectPosSelector` LOS-retry sweep (the crowd-avoidance block is commented out upstream — sweep only) | `fix/los-ignore-m2-model` |
| `fix/script-binding-diagnostics` | `spell_scripts` DB name-binding (310 of 447 ids bind to nothing silently — upstream emits two `outErrorDb` warnings); `spawn_group_linked_group` (7 rows) | `fix/dbscript-data-plumbing` |
| `fix/loot-diagnostics` | `PrintLootList`; `CheckDropStats`; `ExistsRefLootTemplate`; the startup validation family (`LootStore::Verify`, `CheckLootRefs`, `ReportUnusedIds`, `ReportNotExistedId`, `IsValidItemTemplate`, `LootTemplate::Verify`) — log-only upstream; decide whether the runtime `MAX_LOOT_REF_DEPTH` fuse supersedes them and record the decision | `fix/loot-divergences` |
| `fix/cinematic-camera` | `CinematicMgr` `BeginCinematic`/`EndCinematic`/`UpdateCinematicLocation`; `M2Stores`; needs an extractor pass emitting 10 camera `.m2` files. **No 1.12 player can see the difference** (the client renders from its own data) — this is anti-cheat/observation only. Currently a parenthetical in `MAPPING.md:141`; promote it to a named ledger item | extractor work |
| `fix/doc-defects` | `MAPPING.md:152-156` stale Eluna caveat; `world.rs:64358` misleading comment; `object_create.rs` tag; `config.rs:175` `player_limit` doc; `honor.rs` untagged; `crates/wire/src/lib.rs:655` nonexistent `WriteStopMovement`; `COVERAGE_GRANULAR.md` #41 + `ai__TotemAI_PetAI.md` contradicted by `guard_assist`; the tag-grammar lint | last (many are fixed in passing by other branches) |

## Follow-ups surfaced by agents mid-flight (not in the original audit)

| Item | Source | Status |
|---|---|---|
| `ApplySpellMod(SPELLMOD_CHANCE_OF_SUCCESS, chance)` before the enchant proc roll (`Player.cpp:7450`) — the port has no equivalent at that site | `fix/weapon-enchant-proc-rates` | queued |
| ~~Bots must learn stance/form requirements~~ **MERGED** — `can_cast` had no form/stealth check (proved by mutation); shadow priest was the broken class, not the three I named; `attributesex2` load-bearing (244 spells). Original text: `bot_host.rs` `SpellInfo` lacks `stances`, so the brains cannot see what the server now enforces. **The server enforcement is upstream-correct and is not to be relaxed for bots** — the brains adapt. Dispatched as `fix/bot-stance-form-awareness` off `73638ca3`, live verification explicitly requested | `fix/shapeshift-cast-gating` | running |
| AV graveyard-guard tier pinned at 0 — `m_teamQuestStatus` (armour-scrap turn-ins) is unported. Tier 0 is every match's starting value, so only an unreachable upgrade is suppressed | `fix/battleground-gaps` | queued |
| BG five-minute offline-hold expiry does not send `PLAYER_LEFT`: the world router drains those and holds no handle on the instance's map task. Needs a new cross-task command | `fix/battleground-gaps` | queued |
| `MassMailMgr` still absent — deliberately not attempted; needs `SendEventMails` raised from per-map `apply_event` to the world loop | `fix/mail-template-items` | queued |
| `roll_mail` admits all conditions — upstream passes the RECEIVER to `FillLoot`; the port has no receiver at that site. Inert today (0 conditional `mail_loot_template` rows) but NOT faithful. Thread the receiver with `prepareTemplateItems` | merge repair of `fix/loot-divergences` | **required** |
| `CONDITION_CREATURE_IN_RANGE` (kind 37) unimplemented, falls closed with a warn — backs 3 conditions on 6 `creature_movement` rows | `fix/dbscript-data-plumbing` | queued |
| `GetQualifiedWeapons` / `CAN_WIELD_LOOT` — needs corpse loot rolled at spawn | `fix/loot-divergences` | queued |
| `GetGoBackTrigger` login lock-status ladder — entrance-trigger index drops the requirement fields | `fix/zone-and-misc-small` | queued |
| `reserved_name` table never loaded (0 live rows) — `IsReservedName` gap | `fix/zone-and-misc-small` | queued |
| `item_loot` restore covers login but not cross-map teleport (pre-existing) | `fix/loot-divergences` | queued |
| Duplicate mail-attachment inserters `insert_mail_item` / `insert_mail_item_instance` — consolidate | two agents | assigned to `fix/mass-mail-mgr` |
| **Class-tree spell constants point at wrong or nonexistent ids** — `druid::MAUL = 10628` is Grace of Air Totem; `SWIPE_BEAR = 26996` and `DEMORALIZING_ROAR = 26998` do not exist in `vanilla.spell_template` (verified); `rogue::VANISH = 11327` is the form-locked effect half, not castable 1856/1857. **The feral bear rotation's headline ability has never fired.** Needs its own audit | `fix/bot-stance-form-awareness` | queued |
| **Bots never reach combat on a fresh pool** — 60 bots ran 18 min in `World`/`Follow`; the account pool defaults to `BehaviorMode::Follow` with no master, so nothing engages. Pre-existing; blocks live verification of every combat change | `fix/bot-stance-form-awareness` | **blocks live verification** |
| **Combat rotations test auras by a single max-rank id**, so a bot that down-ranked its cast never sees its own aura and re-casts every GCD. 16 sites — `IMMOLATE` (8 ranks), `CORRUPTION` (7), `CURSE_OF_AGONY` (6), `POWER_WORD_SHIELD` (10), `FLAME_SHOCK` (6), `ASPECT_OF_THE_HAWK` (7), `RUPTURE`, `INNER_FIRE`, `DEMON_ARMOR`, `SLICE_AND_DICE`, `STEALTH`. Rank tables exist for three and are simply not wired. **Affects essentially every levelling bot** | `fix/bot-engagement-and-spell-ids` | queued |
| `could not save pet ... deadlock detected` (Postgres 40P01) x5 during the mass bot-creation burst — pre-existing | `fix/bot-engagement-and-spell-ids` | queued |
| **Bots spawn at their race's starting position regardless of rolled level** (210 characters on one Coldridge Valley point, levels 1-60). Upstream-faithful — relocation is the 30-120 min `change_strategy`, human-gated `teleport` otherwise. Changing it would be a divergence: **user's call**. Local workaround: `min/max_change_strategy_time = 20/40` | `fix/bot-engagement-and-spell-ids` | **needs decision** |
| `bot_update_fishing` calls `use_fishing_node` directly, so it also skips `can_use_now` — a mounted bot can reel in | `fix/go-interaction-distance` | queued |
| Enchant default branch ignores haste: upstream uses `proto->Delay` for the PPM branch but haste-modified `GetAttackTime(hand)` for the default branch; the port uses item `delay_ms` for both. Pre-dates the PPM fix | `fix/weapon-enchant-proc-rates` | queued |

## Deliberately not assigned — see the "proven dead" section of the audit

`AccountMgr::ChangeUsername` (zero in-server callers), `mmap.enabled`/`ignoreMapIds` (ADR 0013
no-ops), `MonsterSight`, `Quests.Weekly.*`, `CastOwnerTalentAuras`, `MovementGenerator::IsActive`,
`PointTOLMovementGenerator`, Bezier3 splines, `NullCreatureAI`, `HandlePlayerKillInsideArea`,
`EntitiesMgr.cpp`, `pchdef.cpp`, the nine zero-row dbscript commands, the three zero-row
`SCRIPT_FLAG_*` values, `SET_ACTIVEOBJECT` (21), the eleven empty tables, and the nine dead
`creature_template.scriptname` values CMaNGOS itself does not implement.

## Autonomous run — sequencing decisions

Running the fleet to completion. Two deliberate ordering calls, recorded so they are not
mistaken for omissions:

- **Grid stage 1 (D2, deferred instantiation, ~2 weeks) is HELD until wave 3 merges.** It
  restructures `load_creatures`/`load_gameobjects` in `world.rs` and `entities/world_load.rs`, and
  four wave-3 agents are already in `world.rs`. Starting it concurrently would cost more in merge
  conflicts than it buys. Stages 2-4 follow stage 1 by construction — unload without deferred load
  leaves grids that can never come back.
- **`entities.rs`'s `pub use item_db::{...}` is this campaign's worst conflict hotspot** — three
  merges damaged by hand-resolution, once truncating the list and breaking 18 call sites. Resolve it
  by taking the union and then re-running the full gate, never by eyeballing the hunk.

Standing rule for the run: after EVERY merge, run the whole gate (`fmt`, `taplo`, `clippy -D
warnings`, `check`, `nextest`, doc tests, `ast-grep`, `typos`, `docgen --check`), not just tests.
Four merge artefacts today were invisible to `nextest` alone — two would not compile, two failed
lint.

## Known blocker — shared-DB migration drift

Migration **0086 (game event status)** is applied to the shared dev `mangos` database from an
**unmerged** branch. Any worktree forked before it cannot start a world server
(*"migration 86 was previously applied but is missing in the resolved migrations"*), so **live
verification is blocked fleet-wide** until that branch merges and agents rebase. It already cost
`fix/bot-downranked-aura-checks` its live pass.

The fleet contract now forbids applying a branch migration to the shared DB — verify against a
`pg_dump` copy and drop it afterwards.

## UNVERIFIED WIP branches — preserved after a session-limit termination

Three sub-agents were cut off mid-work by an API session limit. Their uncommitted changes were
preserved as labelled WIP commits by their parent agent. **None is gated and none may be merged
without re-running the full check suite.**

| Branch | WIP commit | Contents | Known state |
|---|---|---|---|
| `fix/goback-trigger-lock-status` | `7ea92531` | 11 modified + new `world/area_lock.rs` | no report — completeness unknown |
| `fix/spell-scripts-name-binding` | `88cc3836` | 14 modified (8 class spell files, `scripts.rs`, `content/lib.rs`) | nextest green at 4829; doc tests, docgen and the live-schema guard outstanding |
| `fix/loot-startup-validation` | `149813c6` | 7 modified + new `reports/parity/LOOT_STARTUP_VALIDATION.md` | no report — completeness unknown |

The two untracked files would have been destroyed by any worktree cleanup. This is why the campaign
rule is to commit before anything else on resume.

## Live verification pass — findings (2026-08-07)

Two local worlds at `92961a9c`, 60 bots, maps 0 and 1, observed through `WorldInspectService`.
**These are runtime defects that 4955 green tests did not see.** Recorded here because the campaign's
standing weakness was that almost nothing had been watched running.

### Broken

| # | Finding | Dispatched |
|---|---|---|
| L1 | **Long-cooldown abilities cast repeatedly, seconds apart** — Divine Favor (120 s) 12x in 2.2 s, Rapid Fire (300 s) 8x in 14 s, Stealth *in combat* 15x in 2.7 s. DB cooldowns and `can_cast`'s gate both verified correct, so the arming path is the suspect | `fix/boost-starvation-and-cooldowns` |
| L2 | **`boost()` starves every class rotation** — it is the first child of every class combat `Sel!` and its documented premise ("fails on cooldown, falls through") depends on L1. Mages never cast a damage spell; **no warrior or druid ever enters a stance or form** (1 of ~37 form-capable bots had one) | same |
| L3 | **Combat state and target survive a map change** — a bot on map 0 chasing a live target on map 1, 3176 yards away | `fix/cross-map-combat-state` |
| L4 | Bots wedge in the Combat FSM with no target, position frozen, `in_combat: true` | same |
| L5 | `MOVE: out of contact (dist=0.9y < radius=2.0y)` — inverted comparison or mislabelled message | same |
| L6 | 226 boot ERRORs from the new `spell_scripts` name binding — the diagnostic works, the severity is wrong for unported content | same |

### Confirmed working (first live evidence in this campaign)

Nav v6 healthy — 3490 tiles resident with mesh and BVH, zero parse failures, `vm 21030 MiB / rss 2683
MiB` exactly matching the mmap profile. WMO liquid in the shipped artifacts matches the pinned
numbers (Molten Core 13 volumes, Blackfathom 24, Gnomeregan 0). The shapeshift gate fires correctly
and falls through rather than retrying. Pets follow at 1.9-6.2 yd, assist, and exit combat cleanly on
a kill. AI sight is sane — one of 12 hostiles at 2-54 yd engaged, no absurd-range aggro. No panic, no
OOM, tick p50 96-137 ms with 60 bots on a debug build.

### Not reachable from the inspection stack, and why

Diminishing returns emits no tracing at all (its only wire signal is `SMSG_SPELLLOGMISS`). Ironforge
area 1537 is **structurally invisible to a bot** — `MapData::unit_area_id` is grid-only by design
because `MapData` is the `Sync` half and holds no `NavMap`. Fishing, chest reach and quest sparkle
have zero log lines and no `EntityView` field; they are client-visible only. **Closing these gaps
needs either a real client or new inspection surface** — worth deciding which.

### Method caveat worth keeping

`min/max_change_strategy_time = 20/40` reaches combat fast because `ChangeStrategy` **relocates** the
bot — 314 map changes and 178 deaths in 7.3 minutes. Faithful to upstream, but a teleport treadmill:
movement and nav observations under it are worthless. 600/1200 is the calm control, and every finding
above reproduced under both.
