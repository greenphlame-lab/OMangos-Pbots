---
area: entities (hunter-pet loyalty / happiness / feeding loop)
slice: Pet::{LooseHappiness,GetHappinessState,ModifyLoyalty,TickLoyaltyChange,SetLoyaltyLevel,GetMaxLoyaltyPoints,GetStartLoyaltyPoints,SetRequiredXpForNextLoyaltyLevel,KillLoyaltyBonus} + POWER_HAPPINESS + EffectFeedPet + character_pet loyalty/happiness columns
cpp_root: ../mangos-classic
baseline: 2137d99 (verified == CPP_ROOT HEAD 2137d9922)
status: FIXED (F1/F2 verified and resolved 2026-08-03 — the happiness/loyalty subsystem landed and the ledger owner exists)
checked: 2026-06-16
---

# Summary
The entire hunter-pet keep-a-pet loop — happiness (POWER_HAPPINESS / UNIT_FIELD_POWER5), the
three happiness states and their damage modifier, the six loyalty levels with loyalty points and
loyalty XP, feeding to restore happiness, and the persistence columns — is **absent** from
OMaNGOS. The Rust pet model is a bare ownership link (`pet_owner: HashMap<ObjectGuid, ObjectGuid>`)
plus a minimal `PlayerPet { guid, command, react, pulse_spell, next_pulse_at, next_follow_at }`
state struct (`crates/world-core/src/world.rs:11525`). It carries no power-5 value, no loyalty
byte, no loyalty points/XP, and there is no `character_pet` table. SPELL_EFFECT_FEED_PET (101) is
unhandled. This absence is **expected** per KNOWN (F3 happiness band flagged as its own subsystem)
and is therefore DEFERRED, not a divergence — but the ledger does **not** name an owner/task for it,
so the gap is currently **untracked**. The single highest-impact piece is the happiness damage
modifier (UNHAPPY pets deal 75%, HAPPY pets 125% of base melee), which moves every hunter-pet's
melee DPS by up to ±25% and is fully implementable now without the pet-XP subsystem.

# Findings
(MISSING-subsystem report: the items below scope what would need building. Per audit rules,
LEDGER_STATUS=partial means the question is "is what exists faithful?" — what exists, the minimal
pet, is faithful. The findings here are the untracked-gap call and the precise build surface.)

## F1: Happiness damage modifier absent — every hunter-pet melee DPS is wrong [severity: major]
- C++: `src/game/Entities/StatSystem.cpp:942-964` (`Pet::GetConditionalTotalPhysicalDamageModifier`)
  — for HUNTER_PET on BASE_ATTACK, multiplies base physical damage by 1.25 (HAPPY), 1.00 (CONTENT),
  or 0.75 (UNHAPPY) via `GetHappinessState()` (`Pet.cpp:863-870`, thresholds
  `HAPPINESS_LEVEL_SIZE = 333000`, max 1_000_000 = `POWER_HAPPINESS_DEFAULT`).
- Rust: MISSING. No happiness-conditional modifier on pet attacks anywhere
  (`crates/world-core/src/world.rs`; searched `happiness`, `0.75`, `1.25`, `conditional`). The lone
  `happiness: 0` at `world.rs:25726` is the player level-up packet field (correct — players have no
  happiness diff), not pet state.
- Difference: a freshly summoned pet starts at 166500 happiness (`Pet.cpp:1170`, < `HAPPINESS_LEVEL_SIZE`
  → UNHAPPY), and absent any feeding it stays UNHAPPY, so an authentic server would have the pet at
  75% base melee damage. OMaNGOS always applies 100%. Concretely: a hunter pet whose CONTENT base
  swing is 100 should hit for 75 when unhappy and 125 when happy; OMaNGOS always deals 100. This
  affects every hunter pet in the game on every melee swing.
- Suggested fix: this slice is **implementable now** in isolation. Add a `happiness: u32` to
  `PlayerPet`, a 7.5s decay tick mirroring `LooseHappiness` (addvalue `= (140 >> loyalty_level) * 125`,
  ×1.5 in combat), a `happiness_state()` helper (thresholds 333000 / 666000), and apply the
  ×0.75/1.00/1.25 factor at the pet's base-melee damage site. Loyalty-level 1 (REBELLIOUS) can be
  assumed for the decay-rate shift until the loyalty subsystem lands, since a minimal pet has no
  loyalty level yet (`140 >> 1` matches the C++ start state).
- Resolution: same defect as entities__Pet#F3 and closed by the same landing. `pet_happiness_damage_factor` (`crates/world-core/src/world.rs:35992`) returns `pets::happiness_state(happiness).damage_factor()` — 0.75 UNHAPPY / 1.0 CONTENT / 1.25 HAPPY (`pets.rs:121`) — and returns `None` for anything but an `Aspect::HunterPet` (`pets.rs:939`), so only a hunter pet is scaled; it is multiplied into the white swing at `world.rs:40001` (`let mut damage = (rolled * factor * happiness_factor) as u32;`), which is the base-attack melee path — `Pet::GetConditionalTotalPhysicalDamageModifier`'s `HUNTER_PET && attType == BASE_ATTACK` arm (StatSystem.cpp:942-964). `happiness_state` (`pets.rs:132`) uses the `HAPPINESS_LEVEL_SIZE = 333_000` bands (`pets.rs:75` == Pet.h:145), `START_HAPPINESS = 166_500` (`pets.rs:79`) seeds the tame at Pet.cpp:1170's value, the 7.5 s LooseHappiness beat is `HAPPINESS_DECAY_INTERVAL` (`world.rs:19112` over `pets::HAPPINESS_TICK_MS`), and `happiness_loss = (140 >> loyalty_level) * 125` with the in-combat `× 1.5` (`pets.rs:145` == Pet.cpp:731-740). Pinned by `happiness_bands_split_at_the_band_size` and `happiness_loss_halves_each_loyalty_level_and_rises_in_combat` (green 2026-08-03). Live: 598 tameable beasts.

## F2: Untracked gap — loyalty/happiness subsystem has no named owner in the ledger [severity: minor]
- C++: the full loop in `Pet.cpp` — `LooseHappiness` (731), `ModifyLoyalty` (766),
  `TickLoyaltyChange` (838), `SetLoyaltyLevel` (872), `GetMaxLoyaltyPoints`/`GetStartLoyaltyPoints`
  (962/969), `SetRequiredXpForNextLoyaltyLevel` (742), `KillLoyaltyBonus` (853), and the
  `character_pet` save/load of `m_loyaltyPoints`, `POWER_HAPPINESS`, the loyalty byte, and
  `m_xpRequiredForNextLoyaltyLevel` (`Pet.cpp:278-287`, `488-524`).
- Rust: MISSING entirely; KNOWN flags it ("F3 happiness band noted as its own subsystem") but
  UPSTREAM_SYNC.md lists no "Missing — owners" entry naming a task/slice/milestone for it.
- Difference: per the audit's DEFERRED-vs-MISSING rule, an in-scope gap not on the KNOWN
  "Missing — owners" list is an untracked-gap finding even when the absence is expected. The code
  absence is fine; the **ledger** lacks the tracking entry.
- Suggested fix: add a "Missing — owners" line to the entities/Pet ledger entry naming the
  happiness+loyalty subsystem as a future task, split as F1 (happiness/damage, now) vs the
  loyalty/XP retention loop (subsystem-blocked, see Deferred).
- Resolution: never a code divergence — the finding asked only for a named owner in the ledger, and `docs/porting/UPSTREAM_SYNC.md:1694-1698` now carries it: the M4.s pet entry ends `**Missing — owners (all M7 pet system)**: character_pet persistence across sessions, feeding/loyalty/happiness, pet XP/levels/stats (pet_levelstats — template stats for now), autocast toggling (CMSG_PET_SET_ACTION), the stable, Revive Pet/Mend Pet riders, aggressive-react proximity scans`. CAUTION for whoever edits that entry next: it is now stale in the OTHER direction — persistence (entities__Pet#F6), loyalty/happiness (F3 / this report's F1), pet XP and levels (F2/F4) and `pet_levelstats` scaling (F1/F8) have all since landed and belong out of 'Missing — owners'. That is a doc-only follow-up, not a reopening of this finding.

# Acknowledged divergences
- Minimal pet (summon/guardian, tame 13535, pet bar/commands/react/pulse/heel, death-skips-respawn)
  is present and, as a *minimal* surface, faithful: `tame_creature` (`world.rs:20938`),
  `pet_action` (`world.rs:20958`), `PlayerPet` (`world.rs:11525`). It legitimately omits
  happiness/loyalty per KNOWN.
- `pet_levelstats` scaling (the entities__Pet F-FIX) is out of this slice and not re-checked.

# Deferred (tracked)
KNOWN states "F2 pet XP/level and F3 happiness band were noted as own subsystems." The following
pieces of THIS slice are genuinely subsystem-blocked on pet XP and on `character_pet` persistence,
and should remain deferred:
- **Loyalty XP gating** — `SetRequiredXpForNextLoyaltyLevel` (`Pet.cpp:742`) and
  `UpdateRequireXpForNextLoyaltyLevel` (758) consume the pet-XP feed (`sObjectMgr.GetXPForLevel(...)*5/100`).
  Loyalty level-ups in `ModifyLoyalty` (828) require `m_xpRequiredForNextLoyaltyLevel <= 0`. Blocked
  on the absent pet-XP subsystem (KNOWN F2).
- **Loyalty persistence** — `character_pet` columns for loyalty points, happiness power, loyalty
  byte, and required-XP (`Pet.cpp:278-287`, `488-524`). No `character_pet` store exists
  (`world.rs:21047` explicitly notes pet persistence is gated on the absent `character_pet` store).
  Blocked on the pet-persistence subsystem.
- **`EffectFeedPet` (SPELL_EFFECT_FEED_PET, 101)** — `SpellEffects.cpp:4690`. Restores happiness via
  a triggered spell scaled by `GetCurrentFoodBenefitLevel(food ItemLevel)`. Unhandled in Rust
  (effect 101 has no arm). The *feed effect proper* is in the other slice; the happiness-restore it
  drives needs F1's happiness field first, then is bounded/implementable.

## Bounded-now vs subsystem-blocked (explicit split)
- **Implementable now (no pet-XP, no persistence needed):** the happiness field + 7.5s decay
  (`LooseHappiness`), the three happiness states (`GetHappinessState`), and the ±25% damage modifier
  (F1). This is the player-visible DPS swing and the dominant gameplay impact.
- **Subsystem-blocked (needs pet XP):** loyalty points/levels (`ModifyLoyalty`, `TickLoyaltyChange`,
  `SetLoyaltyLevel`, `GetMax/StartLoyaltyPoints`, `KillLoyaltyBonus`), required-XP gating, and the
  rebellious-pet runaway/aggro/passive outcomes (`ModifyLoyalty` 780-825, incl. SMSG_PET_BROKEN).
- **Subsystem-blocked (needs `character_pet` persistence):** retention of happiness/loyalty across
  logout; feeding's lasting benefit.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md / KNOWN flags happiness as "its own subsystem" but provides no "Missing — owners"
  entry naming a task or milestone for the loyalty/happiness loop (see F2). Recommend adding one,
  and explicitly noting that the happiness *damage modifier* (F1) is separable and implementable
  ahead of the pet-XP/persistence subsystems.
- No provenance-tag mismatches found in this slice (there is no ported counterpart to mis-tag).
- Constant values verified against upstream headers (all consistent, none ported yet, recorded so a
  future port matches the 1.12 values): `HAPPINESS_LEVEL_SIZE = 333000` (`Pet.h:145`),
  `POWER_HAPPINESS_DEFAULT = 1000000` (`Unit.h:1014`), summon start happiness `166500`
  (`Pet.cpp:1170`), `LevelUpLoyalty[6] = {5500,11500,17000,23500,31000,39500}` (`Pet.cpp:31`),
  `LevelStartLoyalty[6] = {2000,4500,7000,10000,13500,17500}` (`Pet.cpp:41`), happiness states
  UNHAPPY/CONTENT/HAPPY = 1/2/3 (`Pet.h:66-70`), loyalty levels REBELLIOUS=1..BEST_FRIEND=6
  (`Pet.h:73-80`), TickLoyalty deltas HAPPY +20 / CONTENT +10 / UNHAPPY -20 (`Pet.cpp:844-846`),
  damage factors HAPPY 1.25 / CONTENT 1.00 / UNHAPPY 0.75 (`StatSystem.cpp:950-960`).

# Out of scope
None encountered (no Do-NOT-port symbols in this slice).

# Coverage
- C++ symbols in slice: 10 (LooseHappiness, GetHappinessState, ModifyLoyalty, TickLoyaltyChange,
  SetLoyaltyLevel, GetMaxLoyaltyPoints, GetStartLoyaltyPoints, SetRequiredXpForNextLoyaltyLevel,
  KillLoyaltyBonus, EffectFeedPet) + the POWER_HAPPINESS field + the character_pet loyalty/happiness
  columns. Mapped via tags: 0. Missing: all 10 (entire subsystem absent).
- Delegated (wow_srp/gtker): none. No wire golden tests apply (SMSG_PET_BROKEN unsent; the
  level-up `happiness` field is the player-context 0, verified correct).
- Tests run: none available (no TEST_CMD; nothing to pin for an absent subsystem).
