# Granular Oracle-Verified Sweep — Spell & Aura Effect Handlers (batch 1)

2026-06-21. Fabrication-lens audit of the highest-value spell/aura math: three `parity-verifier`
slices (stat/attribute mod auras, spell damage/heal bonus & crit, periodic ticks), each candidate
**re-verified against the oracle by hand** before any verdict here. Oracle:
`../mangos-classic`.

## Headline
**Fabrication class is CLEAN for this slice.** Every aura-type / dmg-class / crit constant and every
`upstream:` tag checked against `SpellAuraDefines.h` / `SharedDefines.h` / `Unit.cpp` matched. No
hallucinated constants, no false provenance. What the sweep surfaced is real **arithmetic
divergences** and **missing-coverage** gaps, not fabrications.

## Fixed / ported this batch
- ✅ **Heal `DmgClass==NONE` skips coeff + done-percent** (verified both oracle branches).
  ~134 NONE heals were over-healed by +healing. Committed.
- ✅ **Health leech (53) + health funnel (62) ported** — Drain Life / Soul Siphon / Health Funnel
  now tick (DOT + heal-back × `EffectMultipleValue`). New `SpellTemplate.effect_multiple_value`
  (sqlx cache regenerated), parse + `tick_periodic_leech`, parity-verified (4 minor findings; the
  health-clamp + dead-party guards fixed, flat-heal-taken / multi-slot acknowledged). Committed.

## Still-missing periodic types (same family — next port candidates)
- OBS_MOD_HEALTH (20), OBS_MOD_MANA (21), PERIODIC_DAMAGE_PERCENT (4), POWER_BURN_MANA (162) — lower
  vanilla usage; port with the same pattern when convenient.

## Medium — plausibly real, need my own oracle re-verification before any fix
- **Drink aura (MOD_POWER_REGEN 85) model** — agent claims 5000 ms tick vs oracle default 2000 ms,
  and that mana drink should flow through the regen *rate* (UpdateManaRegen / 2 s Regenerate) not as a
  flat per-tick periodic. Plausible; not yet hand-verified. (Food / MOD_REGEN 84 default 5000 ms is
  correct.)
- **DoT magic resist gated on `DmgClass==MAGIC`** instead of school-mask — oracle resists magic-school
  `DmgClass==NONE` DoTs too. Need reachability count of NONE-class magic DoTs.
- **Magic vulnerability (negative resist) not amplifying DoTs** — `roll_partial_resist` returns 0 for
  ≤0% so a vuln debuff doesn't increase tick damage. Needs negative-resist support.

## Low / edge / likely do-not-apply (reported, not fixed)
- MOD_INCREASE_HEALTH_PERCENT (133) additive vs multiplicative (1.21 vs 1.20; rare stack).
- Armor uses flat agility, not the %-stat chain (edge: needs a %agility aura).
- `MOD_RESISTANCE` armor path exact-match vs bitmask (no live vanilla aura combines schools).
- Energy/rage regen integer-vs-float (≤1 only with an active percent aura).
- Done/taken bonus single-vs-two-stage truncation (off-by-one only with both taken flat + taken pct).
- Crit omits MOD_CRIT_PERCENT_VERSUS / SPELLMOD_CRIT_DAMAGE_BONUS (limited auras/talents).
- DoT npc_cutoff always-on; per-tick taken recompute; SPELLMOD_ACTIVATION_TIME tick haste; 0-heal log
  line at full health.

## Batch 2 — SPELL_EFFECT_* land dispatch + control/state auras
**Fabrication class was NOT clean here — three genuine hallucinated constants found and fixed
(oracle-verified):**
- ✅ `SPELL_EFFECT_FEED_PET` 80 → **101** — Feed Pet was entirely broken. Committed.
- ✅ `SPELL_EFFECT_ATTACK_ME` (taunt) 103 → **114** — server-side taunt was dead. Committed.
- ✅ `SPELL_ATTR_EX_NOT_BREAK_STEALTH` → **`SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED`** (value 0x20 correct,
  fabricated name). Committed.

All other effect-id / aura-type / interrupt-flag / unit-flag constants in both slices verified
correct against the headers (30+ checked).

### Batch-2 real findings NOT yet fixed (verified plausible; triaged)
- ✅ **Casting under stun/fear/confuse anti-CC bypass — PORTED.** `spell_cancels_aura_effect` +
  `cast_cancels_cc` wired into the stun/confuse/fear gates (Berserker Rage / PvP Trinket / WotF now
  cast through). Parity-verified PARITY. Committed.
  - ⏭ FOLLOW-UP: silence/pacify cancel-bypass not wired (`CheckSpellCancelsSilence/Pacify`, incl.
    `MOD_PACIFY_SILENCE` 894) — near-empty set in vanilla; ledgered, low priority.
- dispel effect: count hardcoded to 1 + dispel mask/RNG dropped (oracle dispels `damage` auras,
  random) — medium, mostly fine for ≤12 friendly cleanses.
- energize: per-spell level scaling + MAX_POWERS bounds absent (Blood Fury/Burst of Energy off-level)
  — narrow.
- stealth apply doesn't strip `AURA_INTERRUPT_FLAG_STEALTH_INVIS_CANCELS` (0x100000) auras — minor.
- stun doesn't suppress threat refs even when the stun carries the DAMAGE interrupt flag — minor.
- CC cast-gate ordering differs from the oracle `else-if` chain (wrong *error code* only) — cosmetic.

## Batch 3 — targeting + dispel/mechanic constants
Exhaustive constant-verification pass. One more fabrication found and fixed:
- ✅ `TARGET_UNIT` was 6 (= `TARGET_UNIT_ENEMY`) → **25** in the quest-reward giver-cast path
  (world.rs:45505). Committed.

Everything else verified correct against the headers: the 64-entry `TARGET_FILTER` table (entry by
entry), all `MECHANIC_*` (FEAR=5/ROOT=7/SLEEP=10/POLYMORPH=17/BANISH=18/…), the dispel/immunity aura
ids (41/77), and the `SPELL_SCHOOL_MASK_*` values.

## Running fabrication tally (this whole effort)
24 (original hallucination audit) + heal-NONE + leech/funnel + anti-CC + **4 fabricated constants**
(FEED_PET 80→101, ATTACK_ME 103→114, NOT_BREAK_STEALTH→ALLOW_WHILE_STEALTHED, TARGET_UNIT 6→25).
The constant-dense slices (effect ids, attr names, target ids) are where the hallucination class
keeps surfacing — recommend continuing the constant-verification lens on any remaining big enums.

## Batch 4 — constant tables (item/inventory, gameobject/lock, full SPELL_AURA_* set)
- ✅ `GO_FLAG_NO_INTERACT` 0x200 → **0x10** (Sunken Temple flames). Committed.
- ✅ camera `use_camera` cinematic read `data[0]` → **`data[1]`** (GAMEOBJECT_TYPE_CAMERA). Committed.
- **Item/inventory: PARITY** — all 28 EQUIP_ERR codes, slot ranges, INVTYPE/ITEM_CLASS/SUBCLASS,
  quality, bonding, spelltrigger, opcode, buyback field offsets verified correct.
- **Full SPELL_AURA_* aura-type set: PARITY** — ~70 aura-type ids all verified correct.
- (doc-only, not fixed) a test-helper comment in auras.rs says "INVTYPE_WAND bit" (no such constant;
  value only needs to be non-zero) — harmless, no behavioral effect.

## Constant-table lens — coverage so far
Swept and verified: SPELL_EFFECT_* ids, AttributesEx names, TARGET_* ids, item/inventory enums,
gameobject/lock types, full SPELL_AURA_* set. Fabrications found & fixed: FEED_PET, ATTACK_ME,
NOT_BREAK_STEALTH, TARGET_UNIT, GO_FLAG_NO_INTERACT, camera data index. The item and aura-type tables
came back fully clean — the lens is reaching diminishing returns on the spell/item/GO enums.

## Batch 5 — wire-critical tables (unit/movement flags, opcodes, quest enums, chat/emote/faction)
- **Unit/movement/npc/dynamic flags: PARITY** — 40+ bit values all correct, incl. MOVEFLAG_ONTRANSPORT
  (0x02000000, golden-tested) and the BYTES_1 layout. The wire-critical family is clean.
- **Quest enums + opcodes: PARITY** — DIALOG_STATUS_* (the renumber-risk enum), QUEST_STATUS/FLAGS,
  and all 42 hand-rolled SMSG_/CMSG_ opcode numbers verified correct.
- **Chat/language/faction/reputation: PARITY** — all LANG_*, CHAT_MSG/ChatType, TextEmote, rep
  thresholds, faction-template ids correct.
- ✅ **3 fabricated EMOTE_* constants fixed** (content scripts): EMOTE_ONESHOT_CHEER 68→4 (Daphne),
  EMOTE_STATE_STAND 0→26 (Ragnaros), EMOTE_STATE_NONE 0→30 (Yenniku). Committed. (2 further
  `EMOTE_STATE_NONE=0` labels are value-correct "clear" mis-names — left as nits.)

## Fabrication tally (whole sweep): 9 constants fixed
FEED_PET, ATTACK_ME, NOT_BREAK_STEALTH, TARGET_UNIT, GO_FLAG_NO_INTERACT, camera data index,
+ EMOTE ONESHOT_CHEER / STATE_STAND / STATE_NONE. Plus heal-NONE, leech/funnel, anti-CC features.

## Where the vein runs now
The engine constant tables (spell flags/effects/auras/targets, item, GO, unit/movement, opcodes, quest)
are now largely **verified clean** — wire-critical families especially. The remaining fabrications are
clustering in **content-script local constants** (emote ids, and likely faction/spell/creature-entry
ids hand-defined per script across crates/content's hundreds of scripts). That's the next vein, but
it's a large per-script surface with lower per-find impact (a wrong emote/faction in one script).
Diminishing returns on the shared engine enums.

## Threat subsystem — first behavioral (non-constant) sweep beyond the original audit
- ✅ **MAJOR: Priest Fade fixed.** SPELL_AURA_MOD_TOTAL_THREAT (103) was modeled as a per-hit
  threat-GENERATION multiplier; the oracle uses it as a one-shot temporary fade of EXISTING threat
  (`threatTemporaryFade`) at aura apply/remove. Fade now drops the priest's threat on every mob
  targeting them (clamped ≥0) and restores it on expiry. New `threat_temporary_fade` + `threat_fade`
  map; 103 term removed from `add_threat`. Parity-verified PARITY. Committed.
- ⏭ F2 [minor, real]: the spell-threat `(multiplier-1)` extra uses pre-absorb damage while the base
  1:1 uses post-absorb — over-counts by `absorbed × (mult-1)` for a multiplier≠1 spell on an absorb
  shield. Bounded; not yet fixed.
- F3 [acknowledged]: MOD_THREAT (school %) stacks additively vs the oracle's multiplicative product —
  documented; differs only when 2+ same-school MOD_THREAT auras overlap (rare).
- F4/F5 [edge]: guardian pets denied a threat list (CanHaveThreatList grants it); taunt missing the
  "already attacking me" no-op cast-result guard. Both low impact.
- Everything else verified faithful: damage→threat 1:1, heal→threat ×0.5 split, 110%/130% pull rule,
  taunt=highest, handle_threat_spells (flat+AP). Constants all correct.

## Loot + XP/leveling — behavioral sweeps (high-traffic, un-audited)
### XP/leveling
- ✅ **SMSG_LOG_XPGAIN hand-rolled** — the typed vanilla model put the kill-only without-rested +
  group-rate fields under the NON-kill variant (inverted vs the 1.12.1 client / CMaNGOS
  SendLogXPGain), so every kill's XP combat-log packet was mis-laid; also the without-rested value
  was the post-rested total. Fixed (opcode 0x1D0, golden test). XP itself was always correct (update
  fields); this was the combat-log line. Committed.
- F2 [cosmetic]: group-rate float sent as solo 1.0 always (the per-group bonus 1.166/1.3/… not
  threaded into grant_xp) — combat-log annotation only.
- F3 [tiny]: damage-fraction XP keeps f32 precision vs the oracle's intermediate uint32 truncation
  (≤1 XP, only when another attacker contributed). 
- Everything else verified faithful: gray-level brackets, ZeroDifference table, BaseGain/Gain,
  elite ×2/×2.5, group split (sum-level share, full/half), rested accrual + 1.5-level cap + draw.

### Loot generation — 8 findings (5 major), most DORMANT at default rates
- F3 [major, FIXED]: openable items (lockboxes, coin pouches) generated **no money**. The item's
  `item_template.min/maxmoneyloot` is now loaded into `ItemInfo`, `roll_item` rolls coin from it via
  `roll_gold` (the `GenerateMoneyLoot` banding), and `open_item_loot` no longer returns early when a
  container holds only coin. Correction to the original report: GO **chests** correctly stay
  money-less — vanilla never populates `GameObjectInfo::Min/MaxMoneyLoot` from `gameobject_template`
  (a later-expansion field), so `GenerateMoneyLoot(0,0)` is a no-op there. Money lives on the item.
- F4 [major, FIXED `ab2dffcc`]: quest items inside a loot **group** never dropped (`roll_group`
  filtered quest entries; oracle LootGroup::Roll does not — visibility is gated later in
  AllowedForPlayer). Now the group roll keeps quest entries and the caller gates the winning quest
  item per-player.
- F5 [major, FIXED `ab2dffcc`]: conditional entries inside a group were always discarded even when
  the condition was satisfied (`roll_group` filtered condition≠0); now it filters only
  condition-*failed* entries, matching the non-grouped path.
- F1/F2/F6/F7 [major/minor, FIXED `0991fd25`]: `LootStore::entry_rolls` now keys the rate to the
  entry kind (Rate.Drop.Item.Referenced / .Quest / per-quality) and short-circuits a base-100% entry
  before any rate; `roll_gold`/`scale_money` fold Rate.Drop.Money in with truncation per banding
  branch and apply it to pickpocket coin. All inert at the default (every rate 1.0) — faithful only
  for non-default rates.
- F8 [minor, FIXED `0991fd25`]: equal-chanced group now shuffles and gives an already-looted pick a
  50% reroll (the `IsItemAlreadyIn` dedup), replacing the flat uniform `choose`.
- Verified clean: LootMethod 0–4, RollVoteMask, MAX_NR_LOOT_ITEMS=16, threshold UNCOMMON=2, the
  drop-chance roll boundary, group "exactly one", money banding, need>greed>pass winner.
