---
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
generated: 2026-06-24
source: reports/parity/COVERAGE_GRANULAR.md (granular symbol-level sweep B1–B9)
status: PROPOSED — for human review. Apply after the verification pass confirms the
        load-bearing claims (COVERAGE_VERIFICATION.md). Do NOT apply mechanically.
---

# Proposed porting-doc edits from the granular coverage sweep

Two classes of edit: **(A) ledger-drift corrections** (the docs over/under-state what's done —
fix regardless of verification) and **(B) new tracking rows/notes** for genuinely-untracked surface
(apply once verified). Each cites the finding number in `COVERAGE_GRANULAR.md`.

---

## A. Ledger-drift corrections (`UPSTREAM_SYNC.md`) — apply now, low risk

### A1. AI / EventAI row — downgrade the "code-complete" claim
The row `| AI (BaseAI / EventAI / DBScripts) | … | partial |` carries (via `[[m4b-threat-eventai]]`)
the implication that EventAI is runtime-complete. **It is not** — DB-confirmed unimplemented types are
used by live content. Replace the partial-note prose with:

> **EventAI runtime is PARTIAL at the type level** (sized 2026-06-24 vs `vanilla.creature_ai_scripts`):
> 16/43 `EVENT_T_*` and 31/65 `ACTION_T_*` implemented. Unimplemented-but-content-used events
> (rows): TARGET_MISSING_AURA(28)=93, RECEIVE_EMOTE(22)=90, FACING_TARGET(33)=89, TARGET_AURA(24)=69,
> TIMER_GENERIC(29)=51, FRIENDLY_MISSING_BUFF(16)=34, REACHED_HOME(21)=24, +smaller. Unimplemented-but-
> used actions (rows): COMBAT_MOVEMENT(21)=28, UPDATE_TEMPLATE(36)=21, SET_FACTION(2)=17,
> ZONE_COMBAT_PULSE(38)=17, DIE(37)=11, RANDOM_PHASE_RANGE(31)=11, QUEST_EVENT(15)=10, EVADE(24)=10,
> +smaller. Many actions already have a World method on the dbscript side (SET_FACING, INTERRUPT_SPELL,
> PAUSE_WAYPOINTS, SET_SHEATH, MORPH, UPDATE_TEMPLATE) → wiring, not new engine work.
> **DBScripts: 52/56 live commands ported** (was claimed "24+"); missing live = SEND_TAXI_PATH(30),
> SET_DATA_64(49), ZONE_PULSE(50), SET_STRING_ID(55).

### A2. OutdoorPvP row — the "only remaining gap" is closed
The row's note ends: "The ONLY remaining gap is the honor-CP reward …". **Now closed** — SI grants 199,
EP grants 189 via `add_honor_cp`. Replace that closing sentence with:
> The honor-CP reward is now wired (SI 199 / EP 189 via `add_honor_cp`); the honor subsystem shipped.
> Remaining: only the minor `outdoor_pvp__OutdoorPvP` F1–F4 deltas.

### A3. Instancing / dbscripts cross-ref — note the 52/56 figure (see A1).

### A4. (MAPPING.md) — handlers__ItemHandler F6 is stale
Not a ledger row, but note in the relevant sweep/INDEX that SET_AMMO/READ_ITEM/ITEM_NAME_QUERY/
WRAP_ITEM/OPEN_ITEM are now dispatched; only `CMSG_AUTOEQUIP_ITEM_SLOT` remains.

---

## B. New tracking rows / notes (`UPSTREAM_SYNC.md`) — apply after verification

### B1. NEW ROW — Spell class-scripts (the biggest untracked surface)
```
| Spell class-scripts (SpellScript hooks) | crates/world-core::{scripts,world} | game/Spells/Scripts/Scripting/ClassScripts/* | 2137d99 | not started (infra-blocked) |
```
Note:
> The CMaNGOS `SpellScript`/`AuraScript` per-class handlers are largely unported (~40 spells: Warrior
> Execute, Mage Shatter, Curse of Agony ramp, Rockbiter rank-select, Vanish re-stealth, Preparation,
> Judgement of Light/Wisdom/Command intermediates, Blessing of Light, Devour Magic, Create Healthstone,
> Curse of Doom, Demonic Sacrifice, Soul Link, Inferno, Power Infusion, Spirit-of-Redemption heal,
> Blackout/Setup/Arcane-Concentration proc filters, Swiftmend/Regrowth/Predatory-Strikes, Seal of the
> Crusader, Divine Intervention, Sentry Totem, Healing Way, Windfury-Totem value). Root cause = the Rust
> `AuraScript`/`SpellScript` traits lack the hook types these rely on: `OnCast`/`OnHit`, `OnCheckProc`,
> `OnAuraValueCalculate`, `OnCritChanceCalculate`, `OnPeriodicCalculateAmount`, `OnDamageCalculate`.
> (Verified: `check_cast`/OnCheckCast already EXISTS — `scripts.rs:164`, dispatched `world.rs:30214` —
> so cast-validation is NOT the blocker.) Accounted today: Judgement, Life Tap (base), Tame
> Beast. **Owed: a design slice adding the missing hook types, then the ~40 spell ports.**

### B2. NEW Missing-notes — Spells/auras row (effects + auras)
Append to the Spells/auras partial-note:
> **Unimplemented spell effects (B3, 2026-06-24):** 94 SELF_RESURRECT (Soulstone/Reincarnation/Ankh),
> 8 POWER_DRAIN / 62 POWER_BURN (Mana Burn), 19/70 ADD_EXTRA_ATTACKS (Windfury/HoJ/Sword Spec — verify
> enum id), 112 SUMMON_DEMON (Infernal/Doomguard), 110 DESTROY_ALL_TOTEMS (Totemic Recall), 99 DISENCHANT,
> 103 REPUTATION, 45 ADD_HONOR; niche: 92 ENCHANT_HELD_ITEM (NOTE shaman imbues use effect 54, ported),
> 73 SUMMON_POSSESSED, 72 ADD_FARSIGHT, 108 DISPEL_MECHANIC, 104-107 SUMMON_OBJECT_SLOT, 111/115
> DURABILITY_DAMAGE, 116 SKIN_PLAYER_CORPSE, 75 HEAL_MECHANICAL, 97 SUMMON_CRITTER.
> **Unimplemented aura types (B4):** periodic 20 OBS_MOD_HEALTH / 21 OBS_MOD_MANA / 89
> PERIODIC_DAMAGE_PERCENT / 162 POWER_BURN_MANA (recognized for stacking but never added to the tick
> vec); 67 MOD_DISARM, 61 MOD_SCALE, 76 FAR_SIGHT, 176 SPIRIT_OF_REDEMPTION, 177 AOE_CHARM; minor
> 72/73/122/132/147/148/191/37/40.

### B3. NEW Missing-notes — Entities / GameObjects / visibility
> **Visibility/farsight/invisibility cluster (B2):** Camera farsight subsystem (PLAYER_FARSIGHT + aura
> 76 FAR_SIGHT / aura 6 BIND_SIGHT / effect 72 / CMSG_FAR_SIGHT) absent; general invisibility detection
> (`CanDetectInvisibilityOf` — drunk/trap/spell invis) absent; per-object AOI distance override
> (LARGE/GIGANTIC/INFINITE_AOI) absent; `CreatureSettings::ResetStaticFlags` reads only no-XP bit
> (UNINTERACTIBLE/IMMUNE_TO_PC-NPC/UNKILLABLE/NO_MELEE_FLEE/SESSILE/AOI + staticflags2-4 unparsed);
> stealth formula omits detector detection-strength + player cap + alert widening.
> **DynamicObject periodic area-aura (B1):** `DynamicObject::Update`/`OnPersistentAreaAuraCheckTarget`
> absent — channeled ground AoEs (Blizzard, Rain of Fire, Hurricane, Volley, Flare) deal no periodic
> damage to units in radius. **HIGH-IMPACT — verify live first.**
> **Smaller (B1):** ConvertItem (effect 34), ModifySkillBonus (aura 30), DestroyZoneLimitedItem,
> RemovedInsignia + Corpse rank-snapshot (BG insignia), Corpse→bones conversion, fishing-hole pool loot,
> DoExtraAttacks (= effect ADD_EXTRA_ATTACKS), creature SetNoWoundedSlowdown/CombatOnlyStealth/
> NoWeaponSkillGain, TemporarySpawn owner-aura link.

### B4. NEW Missing-notes — AI / creature assist
> **Creature-assist AI (B5/B6):** `GuardAI::MoveInLineOfSight` (city guards don't defend attacked
> players), `UnitAI::CheckForHelp` (creatures don't aggro when a same-faction neighbor is attacked;
> dead config `check_for_help_aggro_delay`), `AssistanceMovementGenerator` family-rally + distract-hold
> (dead config `family_assistance_*`). `GameObjectAI::OnLootStateChange` + `OnEventHappened` engine hooks
> absent. **ScriptDevAI `world/` utility scripts:** spell_scripts.cpp (~22), item_scripts.cpp (~15),
> areatrigger_scripts.cpp (~10 world ATs), world_eastern_kingdoms.cpp (Kalimdor twin IS ported),
> partial go_scripts/npcs_special. (Instances/raids = ~100% ported.)

### B5. NEW Missing-notes — Globals / Server loop
> **ObjectMgr content tables loaded in C++ but never read in Rust (B7):** `creature_immunities`
> (+ EventAI SET_IMMUNITY_SET), `creature_conditional_spawn` (faction-swap spawns),
> `creature_spawn_data_template` (per-spawn overrides), `creature_cooldowns`, `world_state_name` (diag).
> **Server-loop gaps (B7):** ping over-speed flood guard (only anti-abuse in classic), timed shutdown
> countdown (`SMSG_SERVER_MESSAGE`), `UpdateOfflineLeader` group handoff (dead config
> `offline_leader_delay`), `WUPDATE_UPTIME` write (dead config `update_uptime`), `ReturnOrDeleteOldMails`
> (expired-mail attachment return/reap), player-corpse staleness sweep, `SetLatency`.

### B6. NEW Missing-notes — UnitCondition engine (B6)
> `UnitConditionEntry`/`WorldStateExpressionEntry`/`CombatConditionEntry` evaluators absent —
> spell_list AI `unit_condition`/`combat_condition` gates **fail closed** (in-code ADR-0009-slice-3
> deferral). Belongs to the conditions engine; not currently in any ledger row.

---

## C. MAPPING.md edits

### C1. Do-NOT-port — add SoloCraft
Add a row to the "Do NOT port" table:
```
| SoloCraft (`Map::CalculateDifficulty`/`ApplyBuffs`/`_unitDifficulty` dungeon solo-scaling in this checkout's Map.cpp/World.cpp) | Community mod baked into the reference checkout, NOT stock CMaNGOS. Targets stock vanilla — omitted. Diff a clean CMaNGOS checkout for upstream-sync. |
```

### C2. Subsystem table — add the SpellScript hook layer location
```
| game/Spells/Scripts/Scripting/ClassScripts/* | crates/world-core::scripts (+ world.rs dummy/script arms) | Per-class scripted spell behaviour; check_cast/check_target/on_effect exist, but needs OnCast/OnHit/OnCheckProc/On*Calculate hook types (~40 spells unported — see UPSTREAM_SYNC B1). |
```

### C3. Methodology note (near "Upstream sources")
> The local reference checkout `../mangos-classic` is CMaNGOS
