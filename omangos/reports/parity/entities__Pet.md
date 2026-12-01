---
area: entities
slice: entities__Pet — Pet.cpp / Pet.h (CreateBaseAtCreature, InitStatsForLevel, UpdateStats/UpdateMaxHealth/UpdateMaxPower/UpdateAttackPowerAndDamage, GivePetXP/GivePetLevel, SynchronizeLevelWithOwner, SavePetToDB/LoadPetFromDB, happiness/loyalty, learnSpell/ToggleAutocast, death/Unsummon)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F2/F3/F5/F8/F9 verified and resolved 2026-08-03; F1/F4/F6/F10 are recorded FIXED and F7 REFUTED in the ledger but were not re-audited in that pass)
checked: 2026-06-15
---

# Summary
The Rust port implements a deliberately "minimal pet" surface (M4.s): summon/tame, the
action bar, command/react states, follow/defend/pulse AI, and death-as-temp-summon. None of
the `Pet` class's *entity-defining* behaviors are present: the pet stat-scaling tables
(`InitStatsForLevel` + the `Pet::Update*` overrides), pet XP/level (`GivePetXP`/`GivePetLevel`),
owner level-sync (`SynchronizeLevelWithOwner`), happiness/loyalty (vanilla hunter pets), pet
spell learn/autocast (`learnSpell`/`ToggleAutocast`), and DB persistence (`SavePetToDB`/
`LoadPetFromDB`). Instead, a pet is loaded through the generic `entities::load_summon_template`
path, i.e. it is scaled as an ordinary `Creature` via `Creature::SelectLevel` +
`creature_template_classlevelstats`, **not** via the pet `pet_levelstats` tables and the
pet-specific stamina/intellect/strength formulas. For the two reachable low-level pets in scope
(Summon Imp 688 → creature 416, and a tamed hunter beast) this produces wrong base stats and
wrong attack power. Most of these gaps are correctly tracked in KNOWN as deferred milestones,
but several are *observable today* through the M4.s surface that KNOWN claims is shipped, so I
file them as findings; the genuinely out-of-band ones (full persistence, full loyalty economy)
are listed under Deferred. The single most material finding is the stat path (F1): the imp and
the hunter pet do not get pet-scaled stats, only creature-scaled stats.

# Findings

## F1: Pets scale as creatures (SelectLevel/classlevelstats), not via Pet::InitStatsForLevel / pet_levelstats [severity: major]
- C++: src/game/Entities/Pet.cpp:1199-1398 (`Pet::InitStatsForLevel`) + StatSystem.cpp:863-940
  (`Pet::UpdateMaxHealth`/`UpdateMaxPower`/`UpdateAttackPowerAndDamage`). A SUMMON_PET reads
  `pet_levelstats` keyed by **creature entry** (`GetPetLevelInfo(cInfo->Entry, petlevel)`) for
  STR/AGI/STA/INT/SPI, health, mana, armor; a HUNTER_PET reads `pet_levelstats` keyed by **entry 1**.
  Health then comes from `UpdateMaxHealth`'s pet formula
  `value = (BASE+CreateHealth)*BASE_PCT + (max((stamina-20)*10,0)+min(20,stamina)) ...`, mana from
  `(addInt-20)*15+20`, and attack power from `2*STR-20` (or `STR-10` for the imp, entry 416).
- Rust: crates/world-core/src/world.rs:17642 (`summon_player_pet`) →
  crates/world-core/src/entities.rs:755 (`load_summon_template`) →
  entities.rs:679 (`resolve_creature_vitals`) + entities.rs:560-616 (`resolve_creature_stats`).
  These use `creature_template_classlevelstats` and the generic creature damage/AP formula. The
  pet `pet_levelstats` table exists in the schema (0001_initial_schema.sql:2078) but is never read;
  `GetPetLevelInfo`, the stamina→health bonus, the intellect→mana bonus, and the
  `2*STR-20`/imp-`STR-10` attack-power formulas have no counterpart (grep for `pet_levelstats`,
  `416`, `UpdateMaxHealth` pet path: none in world-core).
- Difference: Summon Imp (creature 416) at e.g. owner level 20 gets creature-template HP/mana/AP
  rather than the imp's `pet_levelstats` row + `STR-10` attack power, so its Firebolt-supporting
  melee and survivability are wrong; a tamed wolf gets wolf-creature stats, not the shared
  hunter-pet level-1 stat curve and the happiness damage band (see F3). Concrete: imp AP in C++ is
  `GetStat(STR)-10`; in Rust it is the creature class-level `BaseMeleeAttackPower` path — different
  integer at every level.
- Suggested fix: add a `pet_levelstats` loader and a pet branch in the summon path that mirrors
  `InitStatsForLevel` (SUMMON_PET by entry, HUNTER_PET by entry 1) plus the
  `Pet::UpdateMaxHealth/UpdateMaxPower/UpdateAttackPowerAndDamage` stamina/intellect/strength
  formulas, keyed off a new `PetType` on the summoned creature.
- **Resolution (2026-08-01): PARTIAL → the hunter half is now complete.** The `pet_levelstats`
  loader and the vitals landed earlier (and their formula is corrected in F8). This pass adds the
  missing damage half for HUNTER_PET: `apply_pet_scaling` rebuilds the swing from
  `mDmg = (attackTime × petlevel) / 2000`, `min = mDmg − mDmg/4`, `max = min × 1.5`
  (`Pet::InitStatsForLevel`, Pet.cpp:1272-1277) and folds in the attack power
  `max(2 × STR − 20, 0) / 14 × attackTime/1000` (`Pet::UpdateAttackPowerAndDamage` +
  `Creature::UpdateDamagePhysical`; `GetTotalAttackPowerValue` clamps a negative AP to 0).
  Both are assignments, so `relevel_pet` re-scaling does not compound them.
  Change: crates/world-core/src/entities/creature_stats.rs:426-446.
  Test: `a_hunter_pet_swings_for_its_level_and_attack_power` (creature_stats.rs:1220-1290) — a level
  60 / 2.0 s / 136 STR beast swings 81 .. 103.5 (45 .. 67.5 weapon + 36 AP), a level 1 / 1 STR cub
  0.75 .. 1.125 with AP clamped to 0, and a second scaling call is a no-op.
  RED:
  ```
  thread 'entities::creature_stats::tests::a_hunter_pet_swings_for_its_level_and_attack_power'
  panicked at crates/world-core/src/entities/creature_stats.rs:1226:9: min 45 + 36, got 999
  Summary [0.004s] 1 test run: 0 passed, 1 failed, 1152 skipped
  ```
  GREEN:
  ```
  PASS [0.002s] (2/2) world-core entities::creature_stats::tests::a_hunter_pet_swings_for_its_level_and_attack_power
  Summary [0.003s] 2 tests run: 2 passed, 1151 skipped
  ```
  REMAINING (filed as F10): the SUMMON_PET attack power and the `InitStatsForLevel` weapon-damage
  shape, which need the class-level row threaded into `apply_pet_scaling` from three call sites in
  world.rs / world/bot_ops.rs.
- Resolution: FIXED — `PetLevelStatsStore` (`entities/creature_stats.rs:305-500`) loads
  `pet_levelstats` and `apply_pet_scaling` applies it, wired at `finish_pet_arrival`, `relevel_pet`
  and `bot_ops.rs:4310`. The remaining gap was the minion attack-power and weapon-damage shape, which
  is `#F10` and landed alongside this.

## F2: No pet XP or auto-level — GivePetXP/GivePetLevel absent [severity: major]
- C++: Pet.cpp:1087-1141 (`GivePetXP`, `GivePetLevel`); called on kills so a hunter pet gains XP,
  crosses `UNIT_FIELD_PETNEXTLEVELEXP` (`GetXPForPetLevel`), levels up to (but not past) the owner.
- Rust: crates/world-core/src/world.rs:21899-21902. The kill/XP path explicitly *returns* when the
  killer is a player-controlled pet and never routes any XP to the owner's pet. `PlayerPet`
  (world.rs:9994) has no level/experience/next-level fields; `UNIT_FIELD_PETEXPERIENCE`/
  `PETNEXTLEVELEXP` are never written; `GetXPForPetLevel` is unimplemented.
- Difference: a tamed hunter pet never gains XP or levels; it stays at its summon level forever.
  Observable with any tamed beast that kills a mob below the owner's level.
- Suggested fix: on a pet's kill, call a `give_pet_xp` that accumulates against a per-pet next-level
  threshold (port `GetXPForPetLevel`) and re-runs the F1 stat init on level-up; gate to HUNTER_PET.
- Resolution: the kill path returned early for a pet killer and nothing modelled pet XP. `give_pet_xp` (`crates/world-core/src/world.rs:44469`) now runs from the kill path (`world.rs:44462`, inside the owner's XP grant), gated to a live `Aspect::HunterPet` — the `getPetType() != HUNTER_PET` / `!IsAlive()` bails of `Pet::GivePetXP` (Pet.cpp:1087-1126). `GetXPForPetLevel` is `PetLevelStatsStore::xp_for_pet_level` (`crates/world-core/src/entities/creature_stats.rs:502`), literally `xp_for_level.get(level) / 4` == ObjectMgr.h:776. The level loop runs only while `level < owner_level`, subtracts the current level's threshold, and zeroes the remainder once the owner's level is reached (`world.rs:44500-44515`), reproducing upstream's `SetUInt32Value(UNIT_FIELD_PETEXPERIENCE, level < maxlevel ? newXP : 0)`; `relevel_pet` (`world.rs:44608`) re-stats on each gained level and training points accrue `levels_gained * (loyalty_level - 1)` per `GivePetLevel`'s `SetTP(m_TrainingPoints + (GetLoyaltyLevel() - 1))` (Pet.cpp:1128-1141). `Rate.Pet.XP.Kill` is applied INSIDE the below-owner gate as `apply_rate(xp, config.rate.xp.pet_kill)` (`config.rs:325`) while the loyalty charge `spend_owner_xp(xp)` and `KillLoyaltyBonus` run unconditionally on the same mutated local — the exact upstream ordering, and the reason the loyalty gate sees the scaled amount. `KillLoyaltyBonus`'s `((100 - level) / 10) + (6 - GetLoyaltyLevel())` (Pet.cpp:853-861) is `(100 - level) / 10 + (pets::LOYALTY_MAX - loyalty_level)` with `LOYALTY_MAX = 6` (`pets.rs:100`). Pinned by `the_loyalty_gate_is_charged_the_rate_scaled_kill_xp` and `a_level_60_owners_fresh_tame_is_gated_on_the_level_59_bar` (`cargo nextest run -p world-core -E 'test(/the_loyalty_gate_is_charged_the_rate_scaled_kill_xp/) + test(/a_level_60_owners_fresh_tame_is_gated_on_the_level_59_bar/)'` green 2026-08-03).

## F3: Hunter-pet happiness/loyalty entirely absent — no damage modifier, no focus/loyalty economy [severity: major]
- C++: Pet.cpp:698-870 (`RegenerateAll` happiness/loyalty timers, `LooseHappiness`,
  `ModifyLoyalty`, `TickLoyaltyChange`, `KillLoyaltyBonus`, `GetHappinessState`) + StatSystem.cpp:942
  (`GetConditionalTotalPhysicalDamageModifier`: HAPPY ×1.25, CONTENT ×1.0, UNHAPPY ×0.75) +
  CreateBaseAtCreature.cpp:1169-1170 (`SetPower(POWER_HAPPINESS, 166500)`).
- Rust: no counterpart anywhere (grep `happiness`, `loyalty`, `POWER_HAPPINESS`: none in world-core).
  `tame_creature` (world.rs:18127) hands off to `summon_player_pet` with no happiness power, no
  loyalty level, no diet/feed handling.
- Difference: a hunter pet deals flat damage (no ±25%/−25% happiness band), never loses happiness,
  never decays loyalty, never runs away. The damage band in particular is an *observable combat-math*
  difference for any tamed pet.
- Suggested fix: this is a sizeable subsystem; at minimum, once F1 lands, apply the happiness
  damage multiplier in the pet damage path and seed `POWER_HAPPINESS`. Full loyalty/feed economy is
  reasonably deferred (see Deferred), but the damage band should not be silently dropped given M4.s
  ships tamed pets.
- Resolution: the whole happiness/loyalty subsystem landed after the report. `crates/world-core/src/pets.rs` now holds it, every constant re-checked by number against the oracle: `HAPPINESS_LEVEL_SIZE = 333_000` (`pets.rs:75` == Pet.h:145), `START_HAPPINESS = 166_500` (`pets.rs:79` == the `SetPower(POWER_HAPPINESS, 166500)` at Pet.cpp:1170), `HAPPINESS_TICK_MS = 7_500` / `LOYALTY_TICK_MS = 12_000`, `LEVEL_UP_LOYALTY = [5500, 11500, 17000, 23500, 31000, 39500]` and `LEVEL_START_LOYALTY = [2000, 4500, 7000, 10000, 13500, 17500]` (`pets.rs:92-95` == `LevelUpLoyalty[6]`/`LevelStartLoyalty[6]`, Pet.cpp:31-49), `happiness_state` banding at `< 333k` / `>= 666k` (`pets.rs:132` == `Pet::GetHappinessState`), `happiness_loss = (140 >> loyalty_level) * 125` with the `× 3 / 2` in-combat multiplier (`pets.rs:145` == `Pet::LooseHappiness`, Pet.cpp:731-740), `loyalty_tick_delta` +20/+10/-20 (`pets.rs:159` == `Pet::TickLoyaltyChange`, Pet.cpp:838-851). The damage band is `Happiness::damage_factor` 0.75/1.0/1.25 (`pets.rs:121`), surfaced by `pet_happiness_damage_factor` (`crates/world-core/src/world.rs:35992`, `None` for anything but a hunter pet) and multiplied into the white swing at `world.rs:39998-40001` — `Pet::GetConditionalTotalPhysicalDamageModifier`'s HUNTER_PET/BASE_ATTACK arm (StatSystem.cpp:942-964). `POWER_HAPPINESS` reaches the client through `broadcast_pet_happiness` (`world.rs:35971`, `UNIT_FIELD_POWER5` 27 / `MAXPOWER5` 33); the decay/loyalty beats are `HAPPINESS_DECAY_INTERVAL`/`LOYALTY_TICK_INTERVAL` (`world.rs:19112`/`:19114`) and rebellion runs `pets::LoyaltyChange::Rebels => self.pet_rebels(owner, pet)` (`world.rs:36622`). Pinned by `happiness_bands_split_at_the_band_size`, `happiness_loss_halves_each_loyalty_level_and_rises_in_combat`, `loyalty_drifts_up_when_happy_and_down_when_unhappy`, `loyalty_point_tables_match_upstream`, `loyalty_drops_a_level_then_rebels_at_the_bottom`, `best_friend_loyalty_is_capped` (all green 2026-08-03). Live: 598 tameable beasts in `vanilla.creature_template`.

## F4: No owner level-sync — SynchronizeLevelWithOwner not ported [severity: minor]
- C++: Pet.cpp:2197-2217. On (re)summon/login a SUMMON_PET is forced to the owner's exact level; a
  HUNTER_PET is capped down to the owner's level.
- Rust: crates/world-core/src/world.rs:17663-17669 sets `owner_level = self.unit_level(owner)` with
  `clamp_to_band: false` at summon time, which matches `Spell::EffectSummonPet`'s `level =
  m_caster->GetLevel()` for the imp. But there is no later re-sync: a persisted/re-summoned pet
  would not be re-levelled. Today pets do not persist (F6), so this is latent rather than active.
- Difference: none observable today (no persistence); becomes a finding when F6 lands without F4.
- Suggested fix: when pet persistence arrives, run `SynchronizeLevelWithOwner` on load and on owner
  level-up.
- Resolution: FIXED — and this had been recorded as "latent rather than active" BECAUSE pets did not
  persist. They do (`#F6`), so both arms are live now.
  `Pet::SynchronizeLevelWithOwner` (`Pet.cpp:2197-2217`) is called from `Player::GiveLevel`
  (`Player.cpp:2804`), `Player::InitStatsForLevel` (`:3005`) and the tail of `LoadPetFromDB`
  (`Pet.cpp:388`); the port had none of the three, and `restore_saved_pet` explicitly documented "no
  owner-level clamp; the saved row is the source of truth".
  New `synchronize_pet_level_with_owner` (player-owner guard; `SUMMON_PET` tracks the owner exactly,
  `HUNTER_PET` caps DOWN only, charm no-ops), `give_pet_level` porting `Pet::GivePetLevel`, and
  `relevel_pet` generalised from hunter-only — it had hardcoded `pet_levelstats.get(1, level)` — to be
  entry-keyed for minions. Wired at `apply_level_up` and at `finish_pet_arrival`'s restore path.
  RED: a compile failure first, then two mutation checks each failing exactly one test —
  `an_owners_ding_relevels_its_minion` and `a_restored_minion_is_resynced_to_its_owners_level`.
- Suspected upstream bug, replicated: `Pet::GivePetLevel` runs
  `SetTP(m_TrainingPoints + (GetLoyaltyLevel() - 1))` unconditionally, INCLUDING on a level down — so
  capping a hunter pet down to its owner GRANTS training points. Inert at REBELLIOUS, but bot pets are
  pinned to `LOYALTY_MAX`, so a capped-down bot pet gains 5 TP.
- Resolution: no longer replicated. `give_pet_level` moves the training points by `(new level -
  old level) * (loyalty - 1)`, the per-level share of the `level * (loyalty - 1)` balance upstream
  keeps everywhere else, so a cap-down takes points back instead of granting them. Upstream bug
  filed in `docs/porting/UPSTREAM_BUGS.md` (Capping a pet's level down grants it training points);
  test `capping_a_hunter_pet_down_takes_back_its_levels_training_points`.
- Reachability measured: **2,201 warlocks** of 21,812 — every one whose minion is out when they ding.
  2,739 hunters, 58 of them level 60. The restore arm touches 0 stored minions today (all 312 stored
  pets are hunter), so it is forward-looking; the ding arm is immediate.

## F5: Pet spell learn + autocast toggle absent (learnSpell / ToggleAutocast) [severity: minor]
- C++: Pet.cpp:1782-1892 (`addSpell`/`learnSpell`, rank replacement, action-bar insert) and
  2060-2106 (`ToggleAutocast`, the `m_autospells` list driven by CMSG_PET_SPELL_AUTOCAST).
- Rust: the pet bar (world.rs:17753 `send_pet_bar`) hard-codes the single pulse spell as
  `ACT_ENABLED` and the rest `ACT_DISABLED`; `pet_action` (world.rs:18147) handles command/react/
  manual-cast but has no autocast-toggle arm and the server tracks no per-pet spell list. There is no
  learn path (`PetSpell` map, `m_autospells`, `CheckLearning`).
- Difference: a player cannot toggle a pet ability's autocast on/off; pets cannot learn ranks
  (hunter pets learn family spells / growl ranks; imp learns Firebolt ranks on level). For the imp
  the single pulse approximates rank-1 Firebolt only.
- Suggested fix: model a per-pet spell map with autocast flags and a CMSG_PET_SPELL_AUTOCAST handler;
  wire `learnSpell` to pet level-up (depends on F2).
- Resolution: both halves landed. Autocast — `CMSG_PET_SPELL_AUTOCAST` is decoded in `crates/wire/src/lib.rs:1089` (opcode 0x02F3, guid + u32 spell + u8 state, pinned by `pet_spell_autocast_and_battlemaster_join_read_plain_flag_bytes`), dispatched at `bin/vanilla-world/src/server.rs:3468` into `MapData::pet_spell_autocast` (`crates/world-core/src/world.rs:8852`) and applied by `pet_ops::pet_spell_autocast` (`crates/world-core/src/world/pet_ops.rs:343`), which maintains `state.autocast` in spell-book order; the `ACT_ENABLED`/`ACT_DISABLED` action-bar route reaches the same function (`pet_ops.rs:447-448`) and the bar reflects it. Learn — `resolve_pet_spells` (`world.rs:34892`) turns the entry's raw `petcreateinfo_spell` ids into the known set plus the teach map, and `pet_check_learning` (`world.rs:35951`) fires on a pet cast (`pet_ops.rs:166`, `:411`, `world.rs:36312`) with the 10% roll and one-shot erase — `Pet::CheckLearning`'s `if (urand(0, 100) < 10) { owner->learnSpell(itr->second, false); m_teachspells.erase(itr); }` (Pet.cpp:2001-2021), including its owner-must-be-a-player guard. Persisted per pet via `vanilla.pet_spell` (`crates/db/migrations/characters/0045_pet_spell.sql`).

## F6: No pet persistence — SavePetToDB / LoadPetFromDB / character_pet absent [severity: minor]
- C++: Pet.cpp:153-396 (`LoadPetFromDB`) and 397-537 (`SavePetToDB`) plus `_LoadSpells`/`_SaveSpells`,
  `_LoadAuras`/`_SaveAuras`, `_LoadSpellCooldowns`/`_SaveSpellCooldowns`, stable slots
  (`PetSaveMode`). A pet survives logout and is restored via Call Pet (hunter) / stable.
- Rust: no `character_pet` / `pet_aura` / `pet_spell` table in crates/db/migrations/characters/;
  `tamed_entry` (world.rs) is an in-memory, per-session `HashMap` (the doc comment at world.rs:9992
  states "the persistent stable arrives with M7"). On logout the pet is gone; a re-login cannot
  restore it; "Call Pet" only works within the live session.
- Difference: pets do not persist across logout/relog; XP/loyalty/spell-book state (once F2/F3/F5
  exist) would not survive. **Blocker: requires a `characters`-DB schema (`character_pet` + pet
  spell/aura/cooldown tables) that does not yet exist.**
- Suggested fix: deferred to the stable milestone (M7 per the code comment); add the schema then
  port Save/Load. Tracked — see Deferred.
- Resolution: FIXED — **the premise is dead; pet persistence is fully implemented.** This finding is
  from the 2026-06-15 baseline and its own text says `character_pet` is absent. It is not:
  `crates/db/migrations/characters/0043_character_pet.sql`, plus
  `0076_character_pet_slot_eviction_cleanup.sql` already applied.
  `crates/world-core/src/pets.rs` (1,558 lines) is a complete `SavePetToDB`/`LoadPetFromDB` port —
  `PetRow`, `save_pet` with upstream's three-statement slot bookkeeping, `load_current_pet` /
  `load_pet_in_slot`, pet-spell load/save, stable slots with `StableSlotPrices`, `delete_pet`.
  The wiring is live rather than dead code: `load_pet_at_enter` on enter-world, `save_and_dismiss_pet`
  on logout, and `snapshot_pet` at seven more sites across `pet_ops.rs`, `pet_stable.rs`, `bot_ops.rs`
  and `world.rs`.
  Measured on the live DB: `vanilla.character_pet` holds **312 rows, 312 distinct owners, all
  `pet_type = 1` (hunter), all class-3 characters** — one row per owner, so the `#F9` eviction fix is
  holding. No migration written; none needed.

## F7: GUARDIAN_PET stat path also unscaled (SelectLevel reused but pet stamina bonus skipped) [severity: minor]
- C++: Pet.cpp:1352-1356 — a GUARDIAN_PET routes to `SelectLevel(petlevel)` (creature scaling), which
  is what the Rust guardian path already does. This is the one case where the Rust generic-creature
  scaling is *correct*.
- Rust: crates/world-core/src/world.rs:17857 (`summon_guardian`) with `clamp_to_band: true` matches
  `level = max(min(ownerLevel, MaxLevel), MinLevel)` then SelectLevel. The doc comment at
  world.rs:17852-17854 correctly notes guardians do not need pet-scaling.
- Difference: none — recorded only to confirm the guardian branch is faithful and to scope F1 to
  SUMMON_PET/HUNTER_PET, not guardians.
- Suggested fix: none.

## F8: pet max health/mana add the FULL base stat bonus; upstream adds only the bonus ABOVE the create stat [severity: major]
- C++: `Pet::InitStatsForLevel` (Pet.cpp:1199-1398) does `SetCreateStat(STA, pInfo->stats[STAT_STAMINA])`
  and `SetCreateHealth(pInfo->health)`, then `UpdateAllStats()` → `Pet::UpdateMaxHealth`
  (StatSystem.cpp:863-881): `float stamina = GetStat(STAT_STAMINA) - GetCreateStat(STAT_STAMINA);`
  `addedStaminaBonus = max((stamina-20)*10, 0) + min(20, stamina);` `value = BASE_VALUE +
  GetCreateHealth(); ... value += TOTAL_VALUE + addedStaminaBonus;`. `Unit::GetTotalStatValue`
  (Unit.cpp:9387-9401) is `m_auraModifiersGroup[BASE_VALUE] + GetCreateStat(stat)`, so on a freshly
  summoned/levelled pet with no stat auras `GetStat(STA) - GetCreateStat(STA) == 0` and the bonus is
  **zero**: max health is exactly `pet_levelstats.hp`. `Pet::UpdateMaxPower` (StatSystem.cpp:883-903)
  is the same shape — `addValue = GetStat(INT) - GetCreateStat(INT)` = 0, and
  `max((0-20)*15 + 20, 0) == 0`, so max mana is exactly `pet_levelstats.mana`.
- Rust: `apply_pet_scaling`, crates/world-core/src/entities/creature_stats.rs:406-421 —
  `let max_health = (stats.health + stat_bonus(stats.stamina, 10)).max(1);` and
  `stats.mana + stat_bonus(stats.intellect, 15)`, where `stat_bonus` (entities.rs:1641-1644) is
  `min(stat,20) + (stat - min(stat,20)) * per_point`. It feeds the pet's **base** stamina/intellect
  into a formula upstream only applies to the *delta above* the base, and its `min(20, stat)` term
  is not upstream's flat `+20` for mana either.
- Difference (measured against `vanilla.pet_levelstats`):
  hunter pet (entry 1) level 60 — hp 3052, sta 256 → upstream max health **3052**, port
  `3052 + 20 + 236*10 = ` **5432** (+78%). Imp (entry 416) level 40 — mana 1026, inte 156 →
  upstream max mana **1026**, port `1026 + 20 + 136*15 = ` **3086** (+201%). Every player pet in the
  game is over-statted; the error grows with level. Reaches 2,739 hunters + 2,201 warlocks of the
  21,811 live characters.
- Suggested fix: in `apply_pet_scaling` set `max_health = stats.health` and `max_mana = stats.mana`
  (hunter pets 0), and keep the stamina/intellect bonus formulas for a *later* recompute that is fed
  `current_stat - create_stat` once pet stat auras exist.
- **Resolution (2026-08-01): FIXED.** Re-verified the C++ first: `Unit::GetTotalStatValue`
  (Unit.cpp:9387-9401) really is `m_auraModifiersGroup[BASE_VALUE] + GetCreateStat(stat)`, so the
  `GetStat(STA) - GetCreateStat(STA)` delta in `Pet::UpdateMaxHealth` (StatSystem.cpp:863-881) is 0
  on a pet with no stat auras, and `max((0-20)*15 + 20, 0) == 0` in `Pet::UpdateMaxPower`. The two
  `pet_levelstats` rows the finding cites were re-measured on the live DB, not estimated:
  `SELECT * FROM vanilla.pet_levelstats WHERE (creature_entry=1 AND level=60) OR (creature_entry=416
  AND level=40)` → `1|60|hp 3052|sta 256` and `416|40|mana 1026|inte 156` — both as filed.
  `apply_pet_scaling` now assigns `stats.health.max(1)` / `stats.mana` verbatim
  (crates/world-core/src/entities/creature_stats.rs:414-424) and the now-unused `stat_bonus` import
  is dropped (creature_stats.rs:16).
  Change: crates/world-core/src/entities/creature_stats.rs:399-446.
  Test: `pet_vitals_are_the_level_row_verbatim` (creature_stats.rs:1153-1218), pinning 3052 / 1026.
  RED (before the fix):
  ```
  thread 'entities::creature_stats::tests::pet_vitals_are_the_level_row_verbatim' panicked at
  crates/world-core/src/entities/creature_stats.rs:1156:9:
  assertion `left == right` failed: not 3052 + (20 + 236x10) = 5432
    left: 5432
   right: 3052
  Summary [0.004s] 1 test run: 0 passed, 1 failed, 1147 skipped
  ```
  GREEN (after):
  ```
  PASS [0.002s] (1/1) world-core entities::creature_stats::tests::pet_vitals_are_the_level_row_verbatim
  Summary [0.004s] 1 test run: 1 passed, 1147 skipped
  ```
## F9: pet save never evicts the previous row in the slot — `character_pet` grows without bound [severity: major]
- C++: `Pet::SavePetToDB` (Pet.cpp:452-473) runs three statements before the INSERT:
  `DELETE FROM character_pet WHERE owner = ? AND id = ?`; then, when
  `mode <= PET_SAVE_LAST_STABLE_SLOT`,
  `UPDATE character_pet SET slot = PET_SAVE_NOT_IN_SLOT WHERE owner = ? AND slot = ?`
  ("prevent duplicate using slot"); then, for a `HUNTER_PET` saved as
  `PET_SAVE_AS_CURRENT` or `> PET_SAVE_LAST_STABLE_SLOT`,
  `DELETE FROM character_pet WHERE owner = ? AND (slot = PET_SAVE_AS_CURRENT OR slot > PET_SAVE_LAST_STABLE_SLOT)`
  ("prevent existence another hunter pet"). The invariant is at most **one** row per owner in
  `PET_SAVE_AS_CURRENT`.
- Rust: `pets::save_pet`, crates/world-core/src/pets.rs:394-403 — the transaction opens with
  `DELETE FROM vanilla.character_pet WHERE pet_number = $1` **only**. Neither the slot-eviction
  UPDATE nor the hunter-pet owner-scoped DELETE exists. Each fresh summon/tame mints a new
  `pet_number`, so the previous row survives.
- Difference: `character_pet` accumulates one row per pet the character has ever had in slot 0.
  Measured on the live DB: `SELECT slot, count(*) FROM vanilla.character_pet GROUP BY 1` →
  **`0 | 24316`** rows over **312** distinct owners (max **2995** rows for `owner_guid = 1`), where
  upstream permits 312. `load_current_pet` (pets.rs:326) then reads
  `WHERE owner_guid = $1 AND slot = $2 LIMIT 1` with **no ORDER BY**, so which of those rows a
  hunter gets back at login is whatever Postgres returns first — a player can silently be handed an
  old pet instead of the one they logged out with.
- Suggested fix: mirror the two missing statements inside `save_pet`'s transaction, scoped by
  `owner_guid`: the slot-eviction `UPDATE ... SET slot = NOT_IN_SLOT WHERE owner_guid = $1 AND
  slot = $2` for `slot <= LAST_STABLE`, and the hunter-pet `DELETE ... WHERE owner_guid = $1 AND
  (slot = CURRENT OR slot > LAST_STABLE)`. A one-off cleanup of the 24k orphan rows is also needed.
- **Resolution (2026-08-01): FIXED, code + data.** Re-read `Pet::SavePetToDB` (Pet.cpp:440-478) and
  `PetSaveMode` (Pet.h:42-47, `MAX_PET_STABLES = 2` so `PET_SAVE_LAST_STABLE_SLOT = 2`,
  `PET_SAVE_NOT_IN_SLOT = 100`) — the port's `pets::slot` constants match.
  `save_pet` now runs the two missing statements between the by-number DELETE and the INSERT, driven
  by a pure `slot_eviction(pet_type, save_slot)` decision (crates/world-core/src/pets.rs:388-415,
  applied at pets.rs:440-464). `bring_stabled_pet_to_current` still works: a save into a freed stable
  slot only demotes that slot's occupant (`mode <= LAST_STABLE`, no purge), which is exactly what
  upstream's unstable path does before it moves the chosen pet to `PET_SAVE_AS_CURRENT`.
  Change: crates/world-core/src/pets.rs:388-464 (+ .sqlx entries
  `query-d7979b94…` UPDATE and `query-bb0c1a0f…` DELETE, copied in individually;
  `SQLX_OFFLINE=true cargo check -p world-core` passes).
  Cleanup migration: **crates/db/migrations/characters/0076_character_pet_slot_eviction_cleanup.sql**
  — note the dispatch named `migrations/vanilla/`, but `character_pet` is created by the *characters*
  migrator (characters/0043_character_pet.sql); the vanilla set is content the world server does not
  run at boot, so the cleanup would never have executed there.
  RED (measured on the live DB, not estimated):
  ```
  $ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos \
      -c "SELECT slot, pet_type, count(*), count(distinct owner_guid) FROM vanilla.character_pet GROUP BY 1,2"
   slot | pet_type | count | count
  ------+----------+-------+-------
      0 |        1 | 24316 |   312
  owner_guid 1 holds 2995 rows; vanilla.pet_spell holds 311842 rows.
  ```
  plus the unit test compiling RED against the missing decision helper:
  ```
  error[E0425]: cannot find function `slot_eviction` in this scope
      --> crates/world-core/src/pets.rs:1339:30
  1339 |         let current_hunter = slot_eviction(PetType::Hunter, slot::CURRENT);
       |                              ^^^^^^^^^^^^^ not found in this scope
  error: could not compile `world-core` (lib test) due to 6 previous errors
  ```
  GREEN:
  ```
  PASS [0.003s] (1/1) world-core pets::tests::a_save_evicts_whatever_else_holds_the_slot
  Summary [0.004s] 1 test run: 1 passed, 1146 skipped
  ```
  Migration dry-run (`BEGIN; \i …0076…; SELECT …; ROLLBACK;` against the live DB — rolled back, live
  data untouched):
  ```
   slot | rows_left | owners
  ------+-----------+--------
      0 |       312 |    312
  max rows per owner: 1;  vanilla.pet_spell 311842 -> 6332 (ON DELETE CASCADE)
  ```
## F10: a warlock minion's attack power is still the creature class-level one, and its weapon damage uses `SelectLevel`'s shape [severity: minor]
- C++: `Pet::UpdateAttackPowerAndDamage` (StatSystem.cpp:903-940) sets
  `val = (GetEntry() == 416) ? GetStat(STR) - 10 : 2 * GetStat(STR) - 20` for every non-guardian pet,
  and `Creature::UpdateDamagePhysical` (StatSystem.cpp:746-776) folds it into the swing as
  `GetTotalAttackPowerValue(BASE_ATTACK) * GetAPMultiplier(BASE_ATTACK, false) / 14` — the multiplier
  being `attackTime / 1000` (Unit.cpp:10849-10852). The SUMMON_PET weapon damage itself is
  `minDmg = (BaseDamage * DamageVariance + (BaseMeleeAttackPower / 14) * (MeleeBaseAttackTime / 1000))
  * DamageMultiplier`, then `*= _GetDamageMod(rank)`, `max = min * 1.5` (Pet.cpp:1305-1317) — note
  this differs from `Creature::SelectLevel`'s `((BaseDamage * variance) + (AP / 14)) * (attackTime /
  1000) * mult` (Creature.cpp:1380-1381): upstream's pet applies the attack-time factor to the AP
  term only, and derives max from min rather than from a 1.5× variance.
- Rust: `apply_pet_scaling` (crates/world-core/src/entities/creature_stats.rs:414-446) now rebuilds a
  HUNTER_PET's swing and attack power, but leaves a `SUMMON_PET` on the class-level swing computed at
  load (`resolve_creature_stats`, creature_stats.rs:128-156) with no strength-derived attack power.
- Difference: the imp (entry 416) and the other warlock minions swing for the generic
  `Creature::SelectLevel` amount. At level 40 the imp's `pet_levelstats.str` is 74, so upstream adds
  `(74 - 10)/14 × attackTime/1000` on top of a differently-shaped base — a few points of white damage
  per swing on a caster minion. 2,201 warlocks of 21,811 live characters.
- Suggested fix: thread the `ClassLevelStats` row (or the finished `(min, max)` pair from
  `class_level_melee_damage`) into `apply_pet_scaling` so the summon branch can recompute the swing
  the `InitStatsForLevel` way and then fold the `2·STR−20` / imp `STR−10` attack power in
  idempotently. Blocked on the three call sites — world.rs:32141 (`finish_pet_arrival`),
  world.rs:40936 (`relevel_pet`) and world/bot_ops.rs:4313 — all outside this fixer's file set; the
  fold cannot be applied to the summon branch without them because re-scaling would compound it.
- Resolution: FIXED, both halves. The shapes genuinely differ, re-read side by side:
  `Pet::InitStatsForLevel` SUMMON_PET (`Pet.cpp:1305-1330`) is
  `(BaseDamage*Variance + (BaseMeleeAP/14)*(attackTime/1000)) * DamageMultiplier` with `max = min*1.5`,
  where `Creature::SelectLevel` (`Creature.cpp:1380-1381`) is
  `((BaseDamage*Variance) + BaseMeleeAP/14) * (attackTime/1000) * DamageMultiplier` with the 1.5 on the
  variance instead. And `Pet::UpdateAttackPowerAndDamage` (`StatSystem.cpp:903-940`) gives every
  non-guardian pet `entry == 416 ? STR-10 : 2*STR-20`. The port's minions had neither.
  New `SummonPetSwing` + `summon_pet_melee_damage`, including upstream's missing-class-row fallback,
  plus `load_pet_template` delegating to a shared `load_template_creature`.
- The AP fold is computed AT LOAD rather than in `apply_pet_scaling`, and that is load-bearing: it must
  be an ASSIGNMENT, not an addition, or `bot_pet_refresh_stats` would compound it on every call — the
  same reason the hunter branch assigns. Doing it in `apply_pet_scaling` would need the class-level row
  threaded through, which is the plumbing this finding flagged as blocked; computing at load sidesteps
  it, and hunter pets are unaffected because `apply_pet_scaling` overwrites their swing wholesale.
- Measured with live DB values rather than estimated: imp 416 has `unitclass 8`, attack time 2000,
  damage multiplier 1.3, variance 1; `creature_template_classlevelstats(40, 8)` gives basedamage
  15.5617 and base melee AP 60; `pet_levelstats(416, 40).str` is 74. Before: 51.6033..71.8335. After:
  40.5159..56.2025 — **-21.5% / -21.8%**. Reachability 2,201 warlocks.
- Residual, deliberate and worth its own finding: `load_summon_template` never applied the per-rank
  `_GetDamageMod` config rate, where its sibling in `world_load.rs` does. Kept consistent with its own
  function rather than silently introducing the factor on one path.

# Acknowledged divergences
- Summon/dismiss/death-as-temp-summon (world.rs:17642/17817/21730) faithfully mirror
  `Spell::EffectSummonPet` + `Pet::Unsummon`; the level-direct (no clamp) choice for the imp matches
  `EffectSummonPet`'s `level = caster->GetLevel()`.
- The action bar layout (world.rs:17753), command/react handling (world.rs:18147), and pulse AI
  (world.rs:18226) are reasonable ports of `CharmInfo::InitPetActionBar` / `PetAI::UpdateAI` for the
  minimal surface; SMSG_PET_SPELLS is routed through the gtker message crate per MAPPING.md.
- Guardian scaling (F7) is faithful.
- Manager-singleton → owned-service and GUID-u64 → ObjectGuid idioms applied throughout; not findings.

# Deferred (tracked)
KNOWN scopes M4.s to "minimal pets … hunter pet taming and warlock imp (688) are the reachable
cases" and explicitly excludes the broader pet entity. The following are consistent with that
deferral note and the "persistent stable arrives with M7" code comment:
- Full hunter-pet loyalty economy (loyalty levels, training points, run-away, diet/feed,
  `GetCurrentFoodBenefitLevel`) — owner: post-M4.s pet milestone / M7 stable. (Relates to F3.)
- Full pet persistence (`character_pet` + pet spell/aura/cooldown schema, stable slots) — owner:
  M7 stable, per world.rs:9992 comment. (F6.)
- Pet talents reset / `resetTalentsCost` — out of the reachable M4.s surface.

NOTE: F1 (stat tables), F2 (XP/level), and the F3 *happiness damage band* are filed as findings —
not deferrals — because KNOWN states tamed hunter pets and the imp are *shipped* reachable cases,
and these are observable on that shipped surface (wrong stats / no leveling / wrong damage). The
deferral note covers the *economy*, not the base stat correctness of an already-summonable pet.

# Ledger & tag discrepancies
- No provenance tag in the repo points at `Pet.cpp` for the stat path: the pet stat scaling is
  silently the generic `entities::load_summon_template` (`upstream: Creature::SelectLevel /
  UpdateMaxHealth`). A reader of UPSTREAM_SYNC.md's "pets shipped (M4.s)" line would reasonably
  expect pet-scaled stats; the ledger should note that summoned/tamed pets currently use
  *creature* scaling, not `Pet::InitStatsForLevel`.
- `pet_levelstats` exists in the world schema (0001_initial_schema.sql:2078) but no code consumes it —
  the table is dead until F1 is implemented. Worth a ledger note so it is not mistaken for wired.
- Tag at world.rs:17663-17664 ("`Spell::EffectSummonPet — level = m_caster->GetLevel()`") is correct
  for the imp's level choice; the subsequent stat derivation, however, is `Creature::SelectLevel`,
  not `Pet::InitStatsForLevel`, and the comment does not flag that substitution.
- No constants were copied from typed crates in this slice; the power/byte field constants checked
  (UNIT_FIELD_SUMMON=8, SUMMONEDBY=12, CREATEDBY=14, PETNUMBER=139) match UpdateFields usage; ACT_*
  action-bar kinds (0x06/0x07/0x81/0xC1) match `ActiveStates`. POWER_HAPPINESS / loyalty bytes are
  simply absent (F3), not mis-valued.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: ~22 (CreateBaseAtCreature, InitStatsForLevel, UpdateStats, UpdateMaxHealth,
  UpdateMaxPower, UpdateAttackPowerAndDamage, GetConditionalTotalPhysicalDamageModifier, GivePetXP,
  GivePetLevel, SynchronizeLevelWithOwner, RegenerateAll, LooseHappiness, ModifyLoyalty,
  TickLoyaltyChange, KillLoyaltyBonus, GetHappinessState, SetLoyaltyLevel, addSpell, learnSpell,
  ToggleAutocast, SavePetToDB, LoadPetFromDB, Unsummon).
  Mapped via behavior to Rust: Unsummon (dismiss_pet / death path), partial CreateBaseAtCreature
  (summon path), action-bar/AI (not Pet.cpp proper). Missing: InitStatsForLevel, all four Update*
  overrides, GivePetXP, GivePetLevel, SynchronizeLevelWithOwner (re-sync), all happiness/loyalty,
  addSpell/learnSpell/ToggleAutocast, SavePetToDB/LoadPetFromDB.
- Delegated (wow_srp/gtker): SMSG_PET_SPELLS, SMSG_PET_NAME_QUERY_RESPONSE via wow_world_messages —
  delegation correct; no hand-written wire in this slice; no pet-specific golden test exists (the
  bar layout is assembled by hand into the typed message but not pinned). Minor; not movement/auth.
- Tests run: `cargo nextest run -p world-core --no-run` — builds clean (test profile finished, no
  compile errors). No pet stat/XP/happiness tests exist; only generic summon-level-clamp tests
  (entities.rs:4535-4570), which do not exercise the pet path.
