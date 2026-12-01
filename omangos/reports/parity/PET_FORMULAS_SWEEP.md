---
area: game/Entities/Pet (hunter pet loyalty / happiness / training / feeding)
slice: LooseHappiness, GetHappinessState, TickLoyaltyChange, ModifyLoyalty, GetMax/StartLoyaltyPoints, GetCurrentFoodBenefitLevel, HaveInDiet, SetRequiredXpForNextLoyaltyLevel, GivePetXP/GivePetLevel/KillLoyaltyBonus, GetTPForSpell, damage factor, timers
cpp_root: ../mangos-classic
baseline: (UPSTREAM_SYNC ledger Synced-to SHA for game/Entities/Pet — not re-read here)
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT (F1-F4 resolved; F5 and F6 filed 2026-08-02 while re-verifying F1/F2)")
checked: 2026-06-22
---

# Summary
The numeric core of the hunter-pet system is a faithful port: happiness bands, the
`(140 >> loyaltyLevel) * 125` decay with the ×1.5 combat multiplier, the loyalty-tick
deltas (+20/+10/-20), both loyalty-point tables element-for-element, the food-benefit
bands (35000/17000/8000/0), `HaveInDiet`, the ±25% happiness damage factor, the 7.5 s /
12 s timers, `GetXPForPetLevel = GetXPForLevel(level)/4`, the per-kill `KillLoyaltyBonus`
formula, and the training-point bookkeeping on loyalty level-up/down all MATCH. Two real
divergences exist: (1) a freshly tamed pet starts with the wrong loyalty/owner-XP state —
`loyalty_points` and `xp_for_next_loyalty` are both 0 where upstream tame sets
`m_loyaltyPoints = 1000` and `SetRequiredXpForNextLoyaltyLevel()`; this makes the very
first loyalty level-up free (ungated) and starts the pet 1000 points lower. (2) kill XP fed
to the pet is not scaled by `Rate.PetXP.Kill` (no such config key exists in the port);
behaviour matches only at the default 1.0 rate. A third low item: `EffectFeedPet` applies
the food benefit as a single instantaneous happiness add, where upstream casts a periodic
"Feed Pet Effect" aura that ticks the benefit per-tick — the net total needs DBC verification.

# Findings

## F1: tamed pet starts with loyalty_points = 0 and xp_for_next_loyalty = 0 [severity: Med]
- C++: src/game/Entities/Pet.cpp:1182 (`CreateBaseAtCreature`) — `m_loyaltyPoints = 1000;`
  and Pet.cpp:1194 `SetLoyaltyLevel(REBELLIOUS)`; then SpellEffects.cpp:3219
  (`EffectTameCreature`) calls `pet->SetRequiredXpForNextLoyaltyLevel()` which sets
  `m_xpRequiredForNextLoyaltyLevel = GetXPForLevel(ownerLevel) * 5 / 100`.
- Rust: crates/world-core/src/world.rs:27223-27226 — fresh-tame `HunterPet` sets
  `loyalty_level: LOYALTY_MIN, loyalty_points: 0, xp_for_next_loyalty: 0`.
- Difference: Two effects. (a) The pet begins 1000 loyalty points below upstream, so it
  reaches the level-1 cap (5500) later. (b) Because `modify_loyalty` gates a level-up on
  `xp_for_next_loyalty == 0` (world.rs/pets.rs:793), starting at 0 means the FIRST loyalty
  level-up (REBELLIOUS→1, i.e. to loyalty level 2) is not gated on owner XP at all — upstream
  requires the owner to earn 5% of a level's XP first. Concrete: tame a pet with a level-40
  owner; upstream sets xp_for_next_loyalty to ~5% of the level-40 XP bar and the pet cannot
  rank up loyalty until that is earned; the port lets it rank up on the next 12 s happy beat.
- Suggested fix: at tame, set `loyalty_points = 1000` and seed
  `xp_for_next_loyalty = owner_next_level_xp * 5 / 100` (the same expression used in
  tick_pet_loyalty at world.rs:28540).
- Resolution: done as suggested (`b467dcf5`), re-verified 2026-08-02. The fresh-tame branch of
  `summon_pet` (`crates/world-core/src/world.rs:32588-32611`) now builds the `HunterPet` with
  `loyalty_level: pets::LOYALTY_MIN, loyalty_points: pets::TAME_LOYALTY_POINTS,
  xp_for_next_loyalty`, where `xp_for_next_loyalty` is
  `player.next_level_xp * 5 / 100` off the owning player (`world.rs:32594-32597`).
  CONSTANT CHECKED BY NUMBER: `pets::TAME_LOYALTY_POINTS` is `1000`
  (`crates/world-core/src/pets.rs:103`), matching `Pet.cpp:1182` `m_loyaltyPoints = 1000`; and
  `next_level_xp` is `SELECT xp_for_next_level FROM vanilla.player_xp_for_level WHERE lvl = <owner
  level>` (`crates/world-core/src/entities/player/load.rs:127-133`), i.e. upstream's
  `sObjectMgr.GetXPForLevel(ownerLevel)`. Both halves of the stated defect are gone: the pet no
  longer starts 1000 points low, and the first loyalty rank-up is no longer ungated. PARTIAL — one
  arm of `SetRequiredXpForNextLoyaltyLevel` that this finding never named is still missing (the
  max-level `GetXPForLevel(ownerLevel - 1)` fallback); filed separately as F5 rather than left inside
  this bullet.

## F2: pet kill XP not scaled by Rate.PetXP.Kill [severity: Low]
- C++: src/game/Entities/Pet.cpp:1105 (`GivePetXP`) — `xp *= CONFIG_FLOAT_RATE_PET_XP_KILL;`
  applied before accumulation, and the scaled xp also feeds
  `UpdateRequireXpForNextLoyaltyLevel(xp)` at Pet.cpp:1124.
- Rust: crates/world-core/src/world.rs:33842-33885 (`give_pet_xp`) uses the raw kill `xp`
  with no pet-xp-kill rate; `grep` for `pet_xp_kill` / `RATE_PET_XP` in crates/world-core
  finds no such config key.
- Difference: only observable when the operator sets Rate.PetXP.Kill != 1.0; at the default
  1.0 the result is identical. The same unscaled xp is passed to `spend_owner_xp`, matching
  upstream's use of the (here unscaled) value.
- Suggested fix: add a `rate.pet_xp_kill` config key and scale `xp` at the top of
  `give_pet_xp` before accumulating and before `spend_owner_xp`.
- Resolution: done (`a0b54d2a`), re-verified 2026-08-02, under the name `rate.xp.pet_kill` rather
  than `rate.pet_xp_kill`. `give_pet_xp` now does
  `experience += apply_rate(xp, self.sim.config.rate.xp.pet_kill);`
  (`crates/world-core/src/world.rs:41372`), inside the `if level < owner_level` gate, matching
  `Pet::GivePetXP`'s `xp *= CONFIG_FLOAT_RATE_PET_XP_KILL`. The key exists at
  `crates/world-core/src/config.rs:325` with `pet_kill: 1.0` as the default
  (`config.rs:334`) — the same default as `CONFIG_FLOAT_RATE_PET_XP_KILL`, so behaviour is unchanged
  at stock settings. PARTIAL — the accumulation arm this finding asked for is done; the second half
  of the same C++ statement is not. `hunter.spend_owner_xp(xp)` (`world.rs:41412`) is still passed
  the UNSCALED `xp`. This finding's `- C++:` and `- Difference:` bullets contradict each other about
  that, and re-reading Pet.cpp:1105-1124 settles it: `xp *= CONFIG_FLOAT_RATE_PET_XP_KILL` mutates
  the local INSIDE the `level < maxlevel` block, and `UpdateRequireXpForNextLoyaltyLevel(xp)` then
  reads that same mutated local from outside it — so upstream passes the SCALED value whenever the
  pet was below the owner's level. Filed as F6.

## F3: feed benefit applied instantaneously, not via the periodic Feed Pet aura [severity: Low]
- C++: src/game/Spells/SpellEffects.cpp:4708-4720 (`EffectFeedPet`) — computes
  `benefit = GetCurrentFoodBenefitLevel(itemLevel)` then casts the food's
  `EffectTriggerSpell` ("Feed Pet Effect", a periodic SPELL_AURA energize on POWER_HAPPINESS)
  with `benefit` as base points; happiness rises per tick over the aura's duration. Note
  upstream does NOT call `HaveInDiet` here (diet is enforced at cast-target validation).
- Rust: crates/world-core/src/world.rs:28652-28659 (`feed_pet`) — adds the full `benefit`
  to happiness in a single step, clamped to MAX_HAPPINESS, and additionally gates on
  `have_in_diet` (a safe extra check).
- Difference: the net happiness gained per feed depends on the triggered aura's
  tick-count/amplitude (Feed Pet Effect base points are per-tick). If upstream's net total is
  `benefit × ticks`, the port under-feeds; if the aura's base points are scaled so the net is
  `benefit`, they match. Cannot be resolved without the Spell.dbc duration/amplitude for the
  Feed Pet Effect family. The diet gate itself is a faithful-safe addition (the bad-food case
  is already blocked client-side / at validation in both).
- Suggested fix: confirm against Spell.dbc whether the in-port single add equals upstream's
  aura net; if not, multiply by the tick count (or apply as the periodic aura for exactness).
- Resolution: FIXED 2026-08-01 — the 2026-06-22 "ACCEPTED (faithful net effect)" verdict below was
  wrong. Live code: `pets::FEED_PET_TICKS = 10` (`crates/world-core/src/pets.rs:189`) and
  `pets::feed_pet_happiness` (`pets.rs:197-199`) =
  `food_benefit_level(pet_level, item_level).saturating_mul(FEED_PET_TICKS)`, consumed by `feed_pet`
  at `crates/world-core/src/world.rs:34206` (`let benefit = pets::feed_pet_happiness(pet_level,
  info.item_level);`) — re-verified against today's tree 2026-08-02, where `feed_pet` has moved to
  `world.rs:34166-34225`. Test `pets::tests::one_feed_banks_the_benefit_once_per_aura_tick`
  (`pets.rs:1322-1333`) pins `feed_pet_happiness(60, 55) == 350_000`, `FEED_PET_TICKS == 10`, and
  `feed_pet_happiness(60, 60) > HAPPINESS_LEVEL_SIZE`. Evidence for the tick count, unchanged:
  The DBC data the original audit said it could not obtain was read directly, twice,
  from two independent sources:
  - `data/dbc/Spell.dbc` (md5 `b385a3ea…`, byte-identical to the reference checkout's
    `run/bin/dbc/Spell.dbc`), decoded on the canonical 173-field 1.12 layout: spell **6991 "Feed
    Pet"** has `Effect[0] = 101 (SPELL_EFFECT_FEED_PET)` and `EffectTriggerSpell[0] = 1539`; spell
    **1539 "Feed Pet Effect"** has `Effect[0] = 6 (APPLY_AURA)`,
    `EffectApplyAuraName[0] = 24 (SPELL_AURA_PERIODIC_ENERGIZE)`, `EffectMiscValue[0] = 4
    (POWER_HAPPINESS)`, **`EffectAmplitude[0] = 2000`**, **`DurationIndex = 18`**.
  - `data/dbc/SpellDuration.dbc` row **18 = `(18, 20000, 0, 20000)`** — 20000 ms.
  - cross-checked against the live content DB: `SELECT id, durationindex, effect1,
    effectapplyauraname1, effectamplitude1, effectmiscvalue1 FROM vanilla.spell_template WHERE id IN
    (1539, 6991)` → `1539 | 18 | 6 | 24 | 2000 | 4` and `6991 | 0 | 101 | 0 | 0 | 0`. Same numbers.
  20000 / 2000 = **ten** ticks (`Aura::Update`, SpellAuras.cpp:395-408, ticks "also at
  m_periodicTimer == 0 to prevent lost last tick"; the holder's duration is decremented *after* the
  auras update, SpellAuras.cpp:5661-5714, so the tenth tick lands before expiry). `EffectFeedPet`
  passes `benefit` through `CastCustomSpell(…, &benefit, …)`, which sets
  `m_currentBasePoints[EFFECT_INDEX_0] = benefit` (Unit.cpp:1569-1570); with `EffectBaseDice = 1` and
  `EffectDieSides = 1`, `WorldObject::CalculateSpellEffectValue` (Object.cpp:2963-3005) returns
  `benefit − 1 + 1 = benefit` **per tick**. So one feed banks `benefit × 10`, and the port granted a
  tenth of it: a level-60 pet fed level-55+ food got 35 000 happiness where upstream gives 350 000 —
  about one full happiness band (`HAPPINESS_LEVEL_SIZE = 333 000`) versus a tenth of one.
  Change: `pets::FEED_PET_TICKS` + `pets::feed_pet_happiness`
  (crates/world-core/src/pets.rs:183-198), consumed by `feed_pet`
  (crates/world-core/src/world.rs:33718-33725).
  Test: `one_feed_banks_the_benefit_once_per_aura_tick` (pets.rs:1322-1334).
  RED (the test run with `FEED_PET_TICKS` pinned to 1, i.e. the port's single un-ticked add):
  ```
  thread 'pets::tests::one_feed_banks_the_benefit_once_per_aura_tick' panicked at
  crates/world-core/src/pets.rs:1325:9: assertion `left == right` failed
    left: 35000
   right: 350000
  Summary [0.005s] 1 test run: 0 passed, 1 failed, 1149 skipped
  ```
  GREEN:
  ```
  PASS [0.002s] (1/1) world-core pets::tests::one_feed_banks_the_benefit_once_per_aura_tick
  Summary [0.003s] 1 test run: 1 passed, 1149 skipped
  ```
  Note for future readers: `wow_dbc` 0.3.0's `vanilla_tables::spell` row omits `InterruptFlags`, so
  decoding Spell.dbc with it shifts every numeric field between `AuraInterruptFlags` and
  `spellPriority` by one (it reports `DurationIndex = 0` for 1539). The port does not use it for
  spell data — spells come from `vanilla.spell_template` — but it is a live trap for anyone
  verifying DBC claims through that crate.

## F4: food with zero benefit is eaten anyway [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp:4708-4718 (`EffectFeedPet`) — `int32 benefit =
  pet->GetCurrentFoodBenefitLevel(foodItem->GetProto()->ItemLevel); if (benefit <= 0) return;` sits
  **before** `player->DestroyItemCount(*foodItem, count, true)`, so food more than 14 levels under
  the pet is refused and stays in the bag.
- Rust: `feed_pet` (crates/world-core/src/world.rs, the `benefit` block) computed the benefit,
  added it (a no-op at 0) and then called `self.consume_item(caster, item_guid)` unconditionally.
- Difference: feeding a level-60 pet a level-45 item destroyed the item and gave nothing. Reachable
  by any hunter with old food in the bag — the diet gate does not catch it, since the food type is
  right and only the level gap is wrong.
- Resolution: FIXED 2026-08-01 alongside F3 — `if benefit == 0 { return; }` sits before the
  happiness add and before `self.consume_item(caster, item_guid)`
  (`crates/world-core/src/world.rs:34207-34209`; `consume_item` at `world.rs:34221`), re-verified
  2026-08-02 at those lines. Checking the
  total is equivalent to upstream's per-tick check: `benefit × 10 == 0` iff `benefit == 0`.
  Covered by `one_feed_banks_the_benefit_once_per_aura_tick`'s
  `assert_eq!(feed_pet_happiness(60, 45), 0)`; no separate RED (the finding was discovered while
  re-reading `EffectFeedPet` for F3 and is a two-line consequence of the same call site).

## F5: loyalty XP gate omits `SetRequiredXpForNextLoyaltyLevel`'s max-level arm [severity: minor]
Found 2026-08-02 while re-verifying F1's fix; NOT part of F1's stated defect, which was the 0/0
start and is genuinely fixed.
- C++: src/game/Entities/Pet.cpp:754 — `m_xpRequiredForNextLoyaltyLevel = ownerLevel <
  sWorld.getConfig(CONFIG_UINT32_MAX_PLAYER_LEVEL) ? sObjectMgr.GetXPForLevel(ownerLevel) * 5 / 100 :
  sObjectMgr.GetXPForLevel(ownerLevel - 1) * 5 / 100;` — a max-level owner is charged against the
  PREVIOUS level's bar, because at the cap `GetXPForLevel(ownerLevel)` is not the bar the owner is
  filling.
- Rust: both call sites use `player.next_level_xp * 5 / 100` unconditionally — the fresh-tame seed
  (`crates/world-core/src/world.rs:32594-32597`) and the loyalty tick's `owner_xp_req`
  (`crates/world-core/src/world.rs:34083`, consumed at `:34104-34108`). There is no
  `max_player_level` comparison in either.
- Difference: measured against the live `vanilla.player_xp_for_level` (which carries rows 1..60,
  `max(lvl) = 60`, `count = 60`): for a level-60 owner upstream uses row 59 = 209800 → a gate of
  10490, the port uses row 60 = 217400 → a gate of 10870. The pet's loyalty rank-ups cost a max-level
  owner about 3.6% more XP than upstream. Not the "free rank-up" F1 described — the port does read a
  real number here, it just reads the wrong row.
- Reachability: every level-60 hunter with a pet, which is the common endgame case.
- Suggested fix: at both call sites, `if owner_level < config.server.max_player_level {
  next_level_xp } else { xp_for_level(owner_level - 1) }` — needs an owner-level-indexed XP lookup at
  the tame/tick sites, which today only carry the owner's own `next_level_xp`.
- Resolution: FIXED — and the REASON matters more than the finding said.
  `ObjectMgr::LoadPlayerXP` (`ObjectMgr.cpp:3661`) sizes `mPlayerXPperLevel` to `MAX_PLAYER_LEVEL` and
  DROPS every row at or past the cap, so `GetXPForLevel(60)` hits `if (level < size)` and returns **0**
  (`ObjectMgr.cpp:7233`). So the `ownerLevel - 1` arm in `Pet::SetRequiredXpForNextLoyaltyLevel`
  (`Pet.cpp:754`) is not a rounding nicety — without it a capped owner's pet would rank up **for free**.
  The port reads row 60 from the DB and gets a real 217,400, so its error is the 3.6% over-charge as
  filed.
  New `PetLevelStatsStore::loyalty_xp_requirement` + `MapState::loyalty_xp_requirement`, used at both
  sites (fresh tame, loyalty tick). Below the cap it still reads `player.next_level_xp`, so the degraded
  no-store path is unchanged.
  RED: a compile failure, then a mutation check reverting the tame call site, failing
  `a_level_60_owners_fresh_tame_is_gated_on_the_level_59_bar`.
- Measured: `player_xp_for_level` rows give 58|202300, 59|209800, 60|217400, so the level-60 gate is now
  10,490 where it was 10,870. **Reachability is 58 level-60 hunters** of 451 level-60 characters — the
  report called this "the common endgame case"; it is 58 characters, not thousands.

## F6: `spend_owner_xp` gets the unscaled kill XP where upstream passes the rate-scaled value [severity: minor]
Found 2026-08-02 while re-verifying F2's fix. F2's own `- C++:` and `- Difference:` bullets
contradict each other on this point; the C++ settles it.
- C++: src/game/Entities/Pet.cpp:1105-1124 (`GivePetXP`) — `xp *=
  sWorld.getConfig(CONFIG_FLOAT_RATE_PET_XP_KILL);` mutates the local INSIDE the `if (level <
  maxlevel)` block, and `UpdateRequireXpForNextLoyaltyLevel(xp)` at :1124 sits OUTSIDE that block and
  reads the same mutated local. So the loyalty-requirement spend sees the SCALED xp whenever the pet
  was below the owner's level, and the raw xp only when it was not.
- Rust: `give_pet_xp` (`crates/world-core/src/world.rs:41387-41412`) scales only the accumulation —
  `experience += apply_rate(xp, self.sim.config.rate.xp.pet_kill);` (`:41372`) — and then calls
  `hunter.spend_owner_xp(xp)` (`:41412`) with the original unscaled binding, in both branches.
- Difference: none at the stock `rate.xp.pet_kill = 1.0`. At any other rate the pet's loyalty
  rank-ups are gated on a different amount of owner XP than upstream: at rate 2.0 the port charges
  half of what upstream charges.
- Reachability: operator-configured rates only; inert on a stock server.
- Suggested fix: scale once into a local at the top of the `level < owner_level` block and pass that
  same local to both `experience +=` and `spend_owner_xp`, mirroring the single mutated C++ local.
- Resolution: FIXED — `Pet::GivePetXP` (`Pet.cpp:1105-1124`) mutates the local with
  `xp *= RATE_PET_XP_KILL` INSIDE `if (level < maxlevel)`, and
  `UpdateRequireXpForNextLoyaltyLevel(xp)` at `:1124` sits OUTSIDE and reads that same local. So the
  loyalty gate sees the scaled value. `give_pet_xp` now shadows `xp` with the scaled value inside the
  gate, so both `experience +=` and `spend_owner_xp` read one local.
  RED: `1000 - (100 x Rate.Pet.XP.Kill 2.0), not 1000 - 100 / left: Some(900) / right: Some(800)`.
- Reachability: inert at the stock `rate.xp.pet_kill = 1.0`; operator-configured rates only. Correctly
  filed as minor.

## F7: a hunter pet's create block publishes rage, not focus [severity: major]
Filed and FIXED 2026-08-04 by a sweep for the "two paths compute the same quantity" shape, not by an
audit of this unit.
- C++: `Pet::CreateBaseAtCreature` calls `SetPowerType(POWER_FOCUS)` (`Pet.cpp:1171`, and the byte
  write at `:1186`), which puts focus in `UNIT_FIELD_BYTES_0`'s byte 3 — the shared field array, so
  every create block for every observer carries it thereafter.
- Rust: two paths disagreed. `update::creature_extra_fields` **re-derived** the power type from
  `creature.unit_class` (warrior → rage, rogue → energy, else mana), while `setup_pet_focus` wrote
  the correct `POWER_FOCUS` byte once, as a values-update, to the owner alone. `creature_extra_fields`
  is re-sent on every new sighting and on an `UpdateEntry` morph, so the correct byte was overwritten
  for the owner and never reached anybody else.
- Difference: every hunter pet advertised the wrong power bar kind. Measured live: of the **312**
  `character_pet` rows joined to their template, **307 are `unitclass = 1` (published as Rage) and 5
  are `unitclass = 2` (Mana) — not one derives to focus**, across 2,739 hunters.
- Resolution: FIXED — `Creature` now carries a stored `power_type`, which is what upstream's field
  write amounts to, seeded from the class at load by `entities::default_power_type` and overwritten
  to focus at tame time by `setup_pet_focus`. `creature_extra_fields` reads the stored value instead
  of recomputing, so every observer's create block carries it.
  Pinned by `a_hunter_pets_create_block_publishes_focus_not_its_class_power`, which asserts BOTH that
  an ordinary warrior-class creature still publishes rage (so the default cannot have moved) and that
  a class-1 template that has been tamed publishes focus. Mutation-checked: reverting to the derived
  form fails exactly one of world-core's 1,645 tests.
- Residual recorded rather than fixed here: the create block still carries no `UNIT_FIELD_POWER3` /
  `MAXPOWER3`, so a newly-sighting observer sees the focus BAR kind but an empty value until the next
  power update. `setup_pet_focus` sends both to the owner.

# Acknowledged divergences
- `GetMaxLoyaltyPoints`/`GetStartLoyaltyPoints` clamp: upstream clamps `level > 7` (a latent
  out-of-bounds index into a 6-element array, unreachable since BEST_FRIEND = 6); the port
  clamps to LOYALTY_MAX = 6 (pets.rs:168,176). Functionally equivalent and safer — MATCH.
- Manager-singleton → service idiom (sObjectMgr.GetXPForPetLevel → PetLevelStats), config
  floats → ServerConfig rates: behaviour-preserving idiom translations.
- `feed_pet` adds a `have_in_diet` guard not present in upstream's EffectFeedPet (enforced
  elsewhere upstream); does not change the observable outcome for legal food.

# Deferred (tracked)
None — this slice is implemented surface.

# Ledger & tag discrepancies
- pets.rs:92,95 tag the tables as `LevelUpLoyalty[6]` / `LevelStartLoyalty[6]` — correct
  (the upstream arrays are genuinely 6 elements; the `level > 7` clamp in Pet.cpp:965/972 is
  a latent upstream bug, not a 7th element).

# Out of scope
- React-state default at tame (REACT_DEFENSIVE) and abandon/aggressive/passive rebel rolls,
  spell-chain training-point spend (`GetTPForSpell`) — checked structurally and consistent,
  but the per-spell `reqtrainpoints` lookup is DBC/SkillLineAbility-driven (not a constant).

# Coverage
- C++ symbols in slice: 13 (LooseHappiness, GetHappinessState, TickLoyaltyChange,
  ModifyLoyalty, GetMaxLoyaltyPoints, GetStartLoyaltyPoints, GetCurrentFoodBenefitLevel,
  HaveInDiet, SetRequiredXpForNextLoyaltyLevel, GivePetXP, GivePetLevel, KillLoyaltyBonus,
  GetTPForSpell + the GetConditionalTotalPhysicalDamageModifier happiness branch and the
  two timers). Mapped: all 13. Missing: none.
- Constant/table verification (opened upstream lines):
  HAPPINESS_LEVEL_SIZE 333000 (Pet.h:145) = pets.rs:75 MATCH;
  START_HAPPINESS 166500 (Pet.cpp:1170) = pets.rs:79 MATCH;
  happiness decay (140>>lvl)*125 ×1.5 combat (Pet.cpp:736-738) = pets.rs:142-150 MATCH;
  loyalty deltas +20/+10/-20 (Pet.cpp:844-846) = pets.rs:156-161 MATCH;
  LevelUpLoyalty {5500,11500,17000,23500,31000,39500} (Pet.cpp:31-39) = pets.rs:92 MATCH;
  LevelStartLoyalty {2000,4500,7000,10000,13500,17500} (Pet.cpp:41-49) = pets.rs:95 MATCH;
  food benefit 35000/17000/8000/0 at +5/+10/+14 (Pet.cpp:1445-1454) = pets.rs:184-193 MATCH;
  HaveInDiet 1<<(FoodType-1) (Pet.cpp:1438) = pets.rs:199-203 MATCH;
  damage factor 0.75/1.0/1.25 (StatSystem.cpp:950-960) = pets.rs:118-124 MATCH;
  timers 7500/12000 (Pet.cpp:54,717,725) = pets.rs:85,88 MATCH;
  GetXPForPetLevel /4 (ObjectMgr.h:776) = entities.rs:1414-1419 MATCH;
  loyalty XP req = GetXPForLevel(ownerLevel)*5/100 (Pet.cpp:754) = world.rs:28540 MATCH;
  TP on loyalty up/down ±GetLevel (Pet.cpp:788,833) = pets.rs:788,797 MATCH;
  TP on GivePetLevel +(loyalty-1) (Pet.cpp:1140) = world.rs:33884 MATCH;
  KillLoyaltyBonus ((100-lvl)/10)+(6-loyalty), lvl<=100 (Pet.cpp:855-860) = world.rs:33891-33893 MATCH.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none (read-only audit; pets.rs unit tests assert the matched constants).

Counts: 2 diverge (+1 needs-data), 14 match

---

## Fix history (2026-06-22, re-verified against oracle, all on `main`)

HISTORICAL. Each finding's own `- Resolution:` bullet above carries the 2026-08-02 re-verification
and today's `file:line`. Note that the F1/F2 paragraphs below are narrower than they read: two arms
of the same two upstream statements are still missing and are now filed as F5 and F6.

Re-verified by reading `Pet::CreateBaseAtCreature`, `SetRequiredXpForNextLoyaltyLevel`, the tame
effect, and the loyalty tables directly. The numeric core (all constants, both loyalty tables, decay,
deltas, food bands, diet, damage factor, timers, training points) is confirmed faithful — MATCH.

- **F1 tame loyalty init — FIXED** (`b467dcf5`). A freshly tamed pet now starts with
  `loyalty_points = 1000` (`Pet::CreateBaseAtCreature`) and `xp_for_next_loyalty = 5% of the owner's
  level XP` (`SetRequiredXpForNextLoyaltyLevel`) instead of 0/0, which had started it 1000 points low
  with a free first loyalty rank-up.
- **F2 Rate.Pet.XP.Kill — FIXED** (`a0b54d2a`). The shared kill XP is now scaled by the
  `rate.xp.pet_kill` config (default 1.0) inside the below-owner-level gate, matching `GivePetXP`'s
  `xp *= CONFIG_FLOAT_RATE_PET_XP_KILL`. (The config field already existed; it just wasn't consumed.)
- **F3 feed-pet timing — ~~ACCEPTED (faithful net effect)~~ WRONG, see the F3 Resolution above.**
  This block claimed "the total happiness granted is the same". It is not: Spell.dbc 1539 runs
  `SpellDuration.dbc` row 18 (20000 ms) at `EffectAmplitude[0] = 2000` ms and energizes `benefit`
  **per tick**, so upstream grants `benefit × 10`. The claim was made without opening the DBC. FIXED
  2026-08-01.

Status: pet loyalty/happiness/training formulas are at parity; feeding was fixed 2026-08-01 (F3
tick count, F4 zero-benefit food no longer consumed).
