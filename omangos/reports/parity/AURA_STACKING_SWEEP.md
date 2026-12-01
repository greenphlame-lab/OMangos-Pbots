---
area: game/Spells (aura stacking)
slice: SpellStacker (SpellStacking.cpp/.h) + Unit::AddSpellAuraHolder / RemoveNoStackAurasDueToAuraHolder / ModStackAmount + single-target tracking
cpp_root: ../mangos-classic
baseline: 2137d99 (game/Spells subsystem)
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-21
---

# Summary
Our aura engine (`crates/world-core/src/auras.rs` + `apply_spell_auras` in `world.rs`) faithfully
models a single, self-stacking dimension: re-applying the SAME spell id refreshes-and-stacks with the
correct `m_stackAmount` cap and per-stack magnitude scaling, charges reset on re-apply, the
positive/negative slot split is correct, and the single-target tracking (one Polymorph/Fear/Hunter's
Mark per caster) is enforced on apply. What is entirely absent is the WHOLE no-stack conflict engine the
oracle runs on every apply: `Unit::RemoveNoStackAurasDueToAuraHolder`. As a result none of the
cross-spell stacking rules exist — different ranks of one chain coexist instead of replacing, the
`SpellStacker::IsStackableAuraEffect` rule table (no two of the same stat/AP/resistance buff, scroll vs
player-buff exclusivity, etc.) is not consulted at all, per-caster vs same-caster behaviour is not
distinguished, and the `spell_group` / `spell_group_spell` exclusivity groups are unmodelled even though
both DB tables are populated (19 groups / 325 rows). Two further divergences: a same-spell re-apply is
matched caster-agnostically (a second caster's cast steals the holder rather than coexisting/stacking),
and a full slot range REJECTS the aura outright where the oracle still applies it invisibly.

# Findings

## F1: No cross-spell no-stack engine — different ranks and conflicting buffs all coexist [severity: High]
- C++: src/game/Entities/Unit.cpp:4793-4799 calls `RemoveNoStackAurasDueToAuraHolder` on EVERY non-passive
  apply; src/game/Entities/Unit.cpp:4935-5061 walks all existing holders, and for any pair that is
  `unique` or `!stackable` (per `SpellStacker::IsSpellStackableWithSpell`) removes the existing aura
  (`RemoveAurasDueToSpell` / `RemoveAurasByCasterSpell`). This is the mechanism by which Renew R1 is
  removed when Renew R2 lands, two different Strength buffs of the same `MOD_STAT` misc do not stack
  (SpellStacking.cpp:249-283), scrolls don't stack with player buffs, etc.
- Rust: `apply_spell_auras` (world.rs:21691-21872) and `AuraBook::apply` (auras.rs:306-385) do single-
  target eviction + same-spell-id refresh ONLY. There is no port of `RemoveNoStackAurasDueToAuraHolder`,
  no call into anything resembling `SpellStacker::IsStackableAuraEffect`/`IsSpellStackableWithSpell`
  (the entire `SpellStacking.cpp` rule table is unported — confirmed `rg` for `IsStackable`/`SpellStack`
  finds nothing in crates/world-core). Two different spell ids land in two different slots and both
  contribute their modifiers (`modifier_total` sums across all auras, auras.rs:692-701).
- Difference: cast Renew R1 (spell 139) then Renew R2 (spell 6074) on the same target → oracle keeps only
  R2; ours keeps both, double-healing. Same for Power Word: Fortitude ranks, Mark of the Wild ranks, two
  +Strength scrolls, Curse of Weakness vs Demoralizing Shout (SpellStacking.cpp:210-214), etc.
- Suggested fix: port `SpellStacker::IsStackableAuraEffect`/`IsStackableSpell`/`IsSpellStackableWithSpell`
  and a `RemoveNoStackAurasDueToAuraHolder` pass invoked from `apply_spell_auras` before `auras.apply`.
- Resolution: ported whole, exactly the suggested shape.
  `SpellStacking.cpp:120-406` is now `crates/world-core/src/spells.rs:3039-3271` — a free
  `stackable_aura_effect` (the rule table, arm for arm, with the reference's own switch grouping kept
  as documentation under an explicit `#[allow(clippy::match_same_arms)]`), `stackable_spell:3273`,
  `spell_stackable_with_spell:3293`, `spell_stackable_with_spell_for_different_casters:3322`, plus
  `SpellMgr.h`'s `IsSimilarAuraEffect` (`spells.rs:2952`),
  `IsPassiveSpellStackableWithRanks` (`:2972`) and `IsSpellWithCasterSourceTargetsOnly` (`:2988`).
  The aura kinds and the five spell attributes are declared by number in `mod stack_aura`
  (`spells.rs:2820`) and pinned by
  `spells::tests::the_stacking_constants_match_the_upstream_enums`.
  The Well Fed carve-out needs `spell_group` data, so the store-bound wrappers
  `SpellStore::{well_fed_exempt, is_stackable_aura_effect, is_stackable_spell,
  is_spell_stackable_with_spell, is_spell_stackable_with_spell_for_different_casters,
  is_spell_another_rank_of_spell}` (`spells.rs:1816-1911`) resolve it and delegate; the rule table
  itself stays a pure function of two templates.
  `Unit::RemoveNoStackAurasDueToAuraHolder` is `no_stack_removals`
  (`crates/world-core/src/world/aura_state.rs:756-911`), a pure function over the target's holders
  returning `{removals, blocked}`, called from `apply_spell_auras`
  (`aura_state.rs:558-597`) where it REPLACES the two hand-rolled arms (same-caster rank collapse and
  the `spell_group` branch) — those are now the `unique`/`!stackable` verdicts of the one loop, so
  there is a single spelling. `RemoveAurasDueToSpell` / `RemoveAurasByCasterSpell` are
  `remove_all_auras_of_spell` / `remove_caster_aura` (`aura_state.rs:930-963`) over a new
  `AuraBook::remove_caster_spell` (`crates/world-core/src/auras.rs:869-884`).
  Rule 5 (no second spelling): the old approximation `spells::stacks_across_casters(spell,
  target_is_player)` — a one-spell whitelist of always-stack aura kinds — is DELETED and the name now
  resolves to `spell_stackable_with_spell_for_different_casters(spell, spell, true, …)`
  (`spells.rs:3357`), i.e. the reference's own same-spell-id arm of `AddSpellAuraHolder`. Its three
  call sites keep their signature. The target flag it takes is now
  `UNIT_FLAG_PLAYER_CONTROLLED` (0x08) read off the entity, not `guid.is_player()`
  (`aura_state.rs:562-568`), matching `target->HasFlag(UNIT_FIELD_FLAGS, …)`.
  MEASURED (live `vanilla`, 2026-08-02; `psql` script in the transcript below). BEFORE: the table was
  unported, so **0** pairs were separated by it. AFTER: **16,551** distinct spell pairs are separated,
  **16,478** of them not already separated by rank collapse, across **764** distinct spells. Of those,
  **6,232** pairs have BOTH sides inside the 6,576-spell set a levelling player can reach
  (`npc_trainer` + `npc_trainer_template` + `item_template.spellid_1..5` + `spell_learn_spell` +
  `spell_chain` + `playercreateinfo_spell`), split
  `never-stacking aura kind` 5,891 / `MOD_RESISTANCE` scrolls 137 / `MOD_STAT` scroll-vs-scroll 91 /
  `MOD_STAT` scroll-vs-class-buff 89 / `MOD_RESISTANCE` debuffs 16 / `MOD_STAT` debuffs 7 /
  `MOD_ATTACK_POWER` debuffs 1. Named reachable examples the query returned: Scroll of Stamina 8101 vs
  Power Word: Fortitude 1243, Scroll of Intellect 8096 vs Arcane Intellect 10157, Scroll of Armor 8095
  vs Demon Armor 1086, Demon Skin 687 vs Crystal Ward 15233, Scroll of Agility 8116 vs 12174. Two of
  them are pinned as tests against their real `spell_template` columns
  (`aura_state::tests::arcane_intellect_displaces_a_scroll_of_intellect`,
  `::a_second_horse_unseats_the_first`). The SQL's positivity is a proxy for the port's
  `is_positive_effect` (the implicit-target filter plus `SPELL_ATTR_AURA_IS_DEBUFF`), so treat the
  per-arm counts as accurate to that proxy.
  Not closed here, and left open under `auras__SpellAuraHolder#F6`: the two `GetTriggeredBy` guards
  and the `IsSpellCanAffectSpell` talent skip (this port carries no `m_triggeredBy` on a holder) and
  the diminishing-returns uniqueness arm (1.12 has no DR system). Both are marked `NOT PORTED` at
  their exact place in the loop. F6's other four arms DID land and are noted in its own report row.
  New gaps this made reachable are filed below as F7-F9.

## F2: Different ranks of one chain are not collapsed [severity: High]
- C++: SpellStacking.cpp:159-160,352-353 (`multirank` ⇒ positive multi-rank spells do not stack) feeding
  RemoveNoStackAurasDueToAuraHolder (Unit.cpp:5017,5045-5046 use `IsSpellAnotherRankOfSpell` /
  `IsSpellHigherRankOfSpell` to keep the higher rank and drop the lower). `Unit::RemoveRankAurasDueToSpell`
  (Unit.cpp:4891-4914) is the dedicated rank-collapse helper.
- Rust: we HAVE the chain infrastructure (`SpellStore::chain_node`, `first_spell_in_chain`,
  spells.rs:1194-1211, loaded from `vanilla.spell_chain`) but it is used only for single-target eviction
  (spells.rs:1226) and learn logic — never for aura rank collapse. No `RemoveRankAuras` equivalent exists.
- Difference: as F1's Renew example — two ranks of a buff/HoT coexist; also a lower rank cast after a
  higher rank is NOT rejected (oracle returns false at Unit.cpp:5046 and refuses to overwrite the
  stronger rank).
- Suggested fix: in the no-stack pass, when `first_spell_in_chain` matches and the spell is positive,
  remove the other rank (and reject if the existing rank is strictly higher, per
  `IsSimilarExistingAuraStronger`).
- Resolution: done as suggested, and since folded into the whole-file port under F1, so the rank
  collapse now lives in the one holder-walk rather than a hand-rolled arm. `no_stack_removals`
  (`crates/world-core/src/world/aura_state.rs:816`) asks
  `store.is_spell_another_rank_of_spell(spell.id, existing_spell_id)`; `aura_state.rs:867-876`
  ("remove only own auras when multiranking") turns a same-caster rank pair into
  `unique = true; personal = true`, having first let two different cast items past
  (`if let Some(item) = cast_item && holder.cast_item != Some(item) { continue }`, the
  two-weapon-enchant carve-out); and `aura_state.rs:892-898`
  `if !diminished && another_rank && rank_depth(existing_spell_id) > rank_depth(spell.id) {
  out.blocked = true; return out; }` refuses the downrank outright. The removals it returns are
  applied by `apply_spell_auras` at `aura_state.rs:588-593`, per caster (`remove_caster_aura`) or
  spell-wide (`remove_all_auras_of_spell`). `rank_depth` is `MapState::chain_rank_depth`, threaded
  in at `aura_state.rs:576` so the pass stays pure. Ports the multirank branch of
  `Unit::RemoveNoStackAurasDueToAuraHolder` (Unit.cpp:5017, 5045-5046). Pinned by
  `world::aura_state::tests::a_higher_rank_removes_the_lower_rank_already_up`
  (`aura_state.rs:2415`) and `::a_downrank_is_refused_while_the_higher_rank_holds`
  (`aura_state.rs:2455`). HISTORY: first landed in `3805d621` as a `first_spell_in_chain` scan
  written straight into `apply_spell_auras`; that arm was DELETED by the F1 port, which is why the
  2026-06-22 note at the foot of this report no longer describes the live code.

## F3: Same-spell match is caster-agnostic — a second caster steals the holder [severity: Med]
- C++: Unit.cpp:4727-4789 — the same-spellId loop only stacks/replaces when
  `foundHolder->GetCasterGuid() == holder->GetCasterGuid()` (line 4730). For a DIFFERENT caster it falls
  to line 4774-4787: if the spell is stackable across casters it coexists (a separate holder), otherwise
  ModStackAmount/replace per `IsSpellStackableWithSpellForDifferentCasters`. So e.g. two warlocks' Corruption
  (a DOT-stacking-rule spell) coexist as two holders.
- Rust: `AuraBook::apply` (auras.rs:329) finds the existing aura by `aura.spell == spell.id` with NO caster
  check, then overwrites `existing.caster = caster` (auras.rs:336). The second caster's cast adopts/steals
  the first caster's holder rather than creating a coexisting one or honouring the different-caster
  stackability rule.
- Difference: caster A and caster B both cast the same (cross-caster stackable) DOT on one target →
  oracle: two ticking holders; ours: one holder, re-attributed to B, A's contribution lost.
- Suggested fix: match the existing holder by (spell id AND caster) for the refresh/self-stack path; route
  a different-caster collision through the (to-be-ported) `IsSpellStackableWithSpellForDifferentCasters`.
- Resolution: done as suggested. `AuraBook::apply` matches on
  `aura.spell == spell.id && (!stacks_across_casters || aura.caster == caster)`
  (`crates/world-core/src/auras.rs:551-553`), so a cross-caster-stackable spell only ever takes over
  the SAME caster's holder and a second caster falls through to the fresh-holder push at
  `auras.rs:601`; two warlocks' DoTs then tick independently off their own `next_tick_at`. The flag
  is threaded as `auras::Application::stacks_across_casters` (`auras.rs:464`) from
  `apply_spell_auras` (`aura_state.rs:606`). CAUTION — the mechanism the 2026-06-22 note at the foot
  of this report describes is GONE: `spells::stacks_across_casters` is no longer a five-kind
  always-stack whitelist. Since the F1 port it is one line
  (`crates/world-core/src/spells.rs:3357-3365`) delegating to
  `spell_stackable_with_spell_for_different_casters(spell, spell, true, target_player_controlled,
  false)`, i.e. the reference's own same-spell-id arm, and the boolean it takes is now
  `UNIT_FLAG_PLAYER_CONTROLLED` off the target entity (`aura_state.rs:564-568`), not
  `guid.is_player()`. Two consequences, both what upstream says: a spell mixing an always-stack kind
  with a `nonmui` kind is now correctly NOT cross-caster-stackable, and an uncategorized
  (`SpellFamilyName == 0`) aura with no rule-table arm now IS — the second is what makes F7
  reachable. Pinned by `spells::tests::cross_caster_stacking_follows_the_aura_kind`
  (`spells.rs:3956`) and `::the_dot_stacking_attribute_forces_per_caster_holders`
  (`spells.rs:4041`).

## F4: No spell_group exclusivity (UNIQUE / UNIQUE_PER_CASTER) [severity: Med — NEEDS-DATA resolved: data present]
- C++: SpellStacking.cpp:32-118 loads `spell_group`/`spell_group_spell` into a per-spell bitmask + rule;
  Unit.cpp:5000-5004 treats two auras whose group masks intersect as `unique` (rule UNIQUE) or `personal`
  (rule UNIQUE_PER_CASTER), removing the existing one. This is how e.g. food "Well Fed" buffs and other
  mutually-exclusive consumable groups are enforced.
- Rust: no `SpellGroup`/`SpellGroupSpellData` type, no load of these tables (rg finds none); the special
  WELL_FED carve-out (SpellStacking.cpp:144-152) is likewise absent.
- DB check: `vanilla.spell_group` = 19 rows, `vanilla.spell_group_spell` = 325 rows — the data IS present
  and populated, so this is a code gap, not a data gap.
- Difference: two buffs in the same UNIQUE group both apply in ours; mutually-exclusive consumables stack.
- Suggested fix: load both tables into a `spellId -> (mask, rule)` map and consult it in the no-stack pass.
- Resolution: done as suggested. `SpellStore` loads `vanilla.spell_group` + `vanilla.spell_group_spell`
  into a per-spell `SpellGroupData { mask, rule }` (mask = OR of `1 << (id - 1)`, rule taken from the
  lowest group id), read back through `SpellStore::spell_group`
  (`crates/world-core/src/spells.rs`, `LoadSpellGroups`). The consult is inside the one holder-walk:
  `no_stack_removals` reads the incoming spell's data at
  `crates/world-core/src/world/aura_state.rs:789` and each holder's at `:814`, then
  `aura_state.rs:843-848`
  `if let (Some(data), Some(existing_data)) = (data, existing_data) && data.mask & existing_data.mask
  != 0 { personal = matches!(data.rule, SpellGroupRule::UniquePerCaster); unique = personal ||
  matches!(data.rule, SpellGroupRule::Unique); }` — matching Unit.cpp:5000-5004. `UNIQUE` clears the
  group whoever cast it (`caster: None` at `aura_state.rs:900-903`), `UNIQUE_PER_CASTER` only the
  same caster's (`(personal && stackable).then_some(caster)`), and `similar_existing_stronger`
  (`aura_state.rs:888`) keeps a stronger similar member instead, per the IsSimilarExistingAuraStronger
  guard at Unit.cpp:5043. Pinned by
  `world::aura_state::tests::a_unique_group_member_displaces_another_casters_member`
  (`aura_state.rs:2489`), `::a_unique_per_caster_group_leaves_another_casters_member`
  (`aura_state.rs:2531`) and `::a_stronger_group_member_refuses_the_weaker_newcomer`
  (`aura_state.rs:2604`). CAUTION — the 2026-06-22 note at the foot of this report claims the group
  branch does not need `IsStackableAuraEffect`; that reasoning is now moot, because the F1 port
  landed the whole rule table and `stackable` (`aura_state.rs:855-864`) is computed for every pair,
  group members included, and it is what decides the removal SCOPE at `:902`.

## F5: A full slot range REJECTS the aura; oracle applies it invisibly [severity: Med]
- C++: SpellAuras.cpp:5234-5279 — `_AddSpellAuraHolder` searches for a free visible slot; if none is found
  `slot` stays `NULL_AURA_SLOT` (>= MAX_AURAS) and the field-update block (line 5268 `if (slot < MAX_AURAS)`)
  is simply skipped. The holder is STILL inserted and `ApplyAuraModifiers(true,true)` still runs
  (Unit.cpp:4861-4869) — the aura's effects are fully active, just not shown in a buff slot.
- Rust: `AuraBook::apply` (auras.rs:363-365) does `range.find(...)?` — a full positive/negative range makes
  `apply` return `None`, so `apply_spell_auras` (world.rs:21830) silently drops the aura entirely: no
  modifiers, no side effects, no persistence.
- Difference: with 32 positive auras already up, a 33rd buff has no gameplay effect in ours; in the oracle
  its stat/proc modifiers still work (it just lacks a visible icon). Unlikely in normal play but a real
  behavioural divergence under heavy buffing.
- Suggested fix: allocate a `PASSIVE_SLOT`-style invisible slot (or an "overflow" sentinel) when the
  visible range is full, instead of returning `None`.
- Resolution: done as suggested. `AuraBook::apply` ends the slot search with
  `.unwrap_or(PASSIVE_SLOT)` (`crates/world-core/src/auras.rs:592-598`; `PASSIVE_SLOT` is the
  sentinel `0xFF`, declared `auras.rs:341`), so the holder is pushed and its modifiers and periodic
  ticks run with no buff-bar icon instead of `apply` returning `None`. The caller skips the client
  duration packet for that slot — `if applied.slot != auras::PASSIVE_SLOT { send_aura_duration(...) }`
  (`crates/world-core/src/world/aura_state.rs:624-626`) — mirroring the oracle's
  `if (slot < MAX_AURAS) UpdateAuraDuration()`, and `slot_fields` returns nothing for it
  (`auras.rs:1168`). Ports the `NULL_AURA_SLOT` path of `SpellAuraHolder::_AddSpellAuraHolder`
  (SpellAuras.cpp:5234-5279). Pinned by
  `auras::tests::a_buff_past_the_full_visible_range_applies_in_a_hidden_slot` (`auras.rs:2146`,
  asserting `applied.slot == PASSIVE_SLOT`). Known residual, documented in the code at
  `auras.rs:589-591`: a hidden-slot POSITIVE buff reports `is_positive() == false` because that
  predicate is slot-derived, which changes only the dispel/duel-strip polarity of a 33rd+ buff.

## F6: Charges on re-apply — MATCH [severity: Faithful-divergence (none)]
- C++: a same-caster same-spell re-apply runs `RemoveSpellAuraHolder(AURA_REMOVE_BY_STACK)` then re-adds a
  fresh holder (Unit.cpp:4771), so `m_procCharges` is reset to the spell's proc charges; the visible
  applications field is `m_procCharges * m_stackAmount` (SpellAuras.cpp:5960).
- Rust: re-apply sets `existing.charges = spell.proc_charges` (auras.rs:347); the applications word is
  `charges * stacks` when charges > 0 else `stacks`, stored as count-1 (auras.rs:774-779), matching
  `UpdateAuraApplication`.
- VERDICT: MATCH.
- Resolution: no code change needed — re-verified 2026-08-02 against today's tree and it is still a
  match (the line numbers in the `- Rust:` bullet above have moved; the behaviour has not). Re-apply
  sets `existing.charges = spell.proc_charges` (`crates/world-core/src/auras.rs:575`), the same value
  a first application takes (`auras.rs:614`), so a same-caster re-apply resets the charge count
  exactly as the oracle's remove-and-re-add does; and `slot_fields` writes
  `let count = if aura.charges > 0 { aura.charges * aura.stacks } else { aura.stacks }`
  (`auras.rs:1212-1213`) less one, matching `UpdateAuraApplication`'s
  `m_procCharges * m_stackAmount`. Ledger state stays REFUTED, not FIXED: there was never a
  divergence here.

## F7: two holders of one spell id collapse to one persisted `character_aura` row [severity: minor]
- C++: `Player::_SaveAuras` writes one `character_aura` row per `SpellAuraHolder`, so a player
  carrying two casters' copies of a cross-caster-stackable spell gets two rows back on login.
- Rust: `crates/world-core/src/entities/player/auras.rs:50-54` upserts
  `ON CONFLICT (character_guid, spell)`, and `forget_saved_aura` (`aura_state.rs:1956`) deletes by
  `(character_guid, spell)`. One row per spell, whoever cast it.
- Difference: the second caster's holder is not persisted, and removing EITHER holder deletes the
  single row for BOTH. Latent before this dispatch (the old `stacks_across_casters` whitelisted only
  five always-stack aura kinds, of which none are `IsSaveToDbHolder`); now reachable because the
  faithful predicate also lets an uncategorized (`SpellFamilyName == 0`) buff or debuff hold one
  holder per caster, and some of those DO persist.
- Suggested fix: key `character_aura` on `(character_guid, spell, caster_guid)` — a schema change,
  so out of this dispatch's files.
- Resolution: FIXED — migration `0078_character_aura_per_caster.sql` repoints the primary key to
  `(character_guid, spell, caster_guid)`; `save_aura` upserts on that target (dropping the
  now-redundant `caster_guid` from the SET), `delete_aura` and `save_aura_remaining` gained a caster
  term, and `forget_saved_aura` a `caster` parameter passed at all nine call sites. `load_stored_auras`
  and the login re-apply path needed no change — `StoredAura` already carries `caster` and
  `reapply_stored_auras` already rebuilds one holder per caster.
  The premise was confirmed to be WORSE than filed: the upsert's `DO UPDATE SET caster_guid = $3`
  did not merely fail to persist the second holder, it CLOBBERED the first caster's row (caster, all
  three rolled values, remaining time).
  Faithful shape confirmed against the oracle: `sql/base/characters.sql:203` keys on
  `(guid, caster_guid, item_guid, spell)`, but `item_guid` only ever separates PASSIVE holders and
  `IsSaveToDbHolder` rejects passives, so the effective identity of every row ever written is
  `(guid, caster_guid, spell)`. No `item_guid` column was added; the migration comment records why.
  Upstream's delete-all-then-reinsert-per-character write cadence (`Player.cpp:15997`) was
  deliberately NOT adopted — this port persists eagerly at apply/remove so a crash cannot lose buffs,
  an adaptation already made everywhere else. The oracle's KEY carries the parity requirement.
  No de-duplication and no data loss: measured on the live DB, all 1,107 existing rows are already
  distinct on the wider key, which is a strict superset of the old one.
- Reachability, measured 2026-08-02 (real `stacks_across_casters` + `is_save_to_db_holder` run over
  all 22,374 live templates, not estimated): 3,083 spells qualify and actually apply an aura — 172
  Corruption, 348 Immolate, 589 Shadow Word: Pain, 772 Rend, 980 Curse of Agony, 122 Frost Nova,
  6788 Weakened Soul among them. 253 are player-learnable and all 21,811 characters know at least
  one. **257 of the 1,107 live `character_aura` rows are in the set today**, across 166 characters —
  214 self-cast, 41 creature-cast, 2 cast by another player. `744 Poison` x4, `745 Web` x2 and
  `13443 Rend` x2 already sit in the table: exactly the multi-mob-pack shape that collides.
- Evidence: RED/GREEN driven at SQL level against the live DB, since these are async `sqlx` calls
  with no in-crate harness. RED on the old key — after two warlocks' Corruption holders, `rows=1`
  with warlock A's row overwritten; after one holder ended, `rows=0`, the survivor's row deleted too.
  GREEN on the new key — two rows, a refresh touching only its own caster's row, the duration
  snapshot landing per holder, and one holder ending while the other keeps ticking.

## F8: `IsSimilarExistingAuraStronger` compares aura kind, not `IsSimilarAuraEffect` [severity: minor]
- C++: `SpellMgr.h:1566-1601` pairs effects with `IsSimilarAuraEffect` (same `Effect`, same
  `EffectApplyAuraName`, same `IsPositiveEffect`), consumes each side's effect index at most once
  via `effectmask1`/`effectmask2`, and compares `aura->GetModifier()->m_amount / GetStackAmount()`.
- Rust: `crates/world-core/src/world/spell_math.rs:1192-1200` matches on `(aura kind, sign of the
  amount)` over a flattened modifier+periodic list, with no effect-slot bookkeeping and no `Effect`
  comparison. `holder_effects` (`aura_state.rs:913`) builds that list.
- Difference: a pair whose aura kinds match but whose `Effect` differs (an `APPLY_AURA` vs an
  `APPLY_AREA_AURA_FRIEND` carrying the same aura) is compared upstream-never and here-always; and a
  spell with the same aura kind on two slots can be matched twice. Not reached by any measured 1.12
  pair — but it was consulted only for `spell_group` members before this dispatch and is now
  consulted for EVERY conflicting pair, so its blast radius grew with F1.
- Suggested fix: rebuild it over `(effect, aura kind, positivity, slot)` tuples with the two consumed
  masks; needs `spell_math.rs`, outside this dispatch's files.
- Resolution: FIXED — new `SimilarAuraHolder { spell, amounts: [i32; 3] }` and a rewritten
  `similar_existing_stronger` (`world/spell_math.rs:1186-1242`) that is a line-for-line port of
  `SpellMgr.h:1566-1601`: nested `e`/`e2` loops over the three effect slots, pairing through the
  already-ported `spells::is_similar_aura_effect`, both `effectmask1`/`effectmask2` consumption
  masks, and the amount comparison. `holder_effects`'s flattened list was replaced by
  `holder_effect_amounts(proto, aura) -> [i32; 3]`, which recovers the effect SLOT each stored amount
  came from by walking `proto.apply_aura` (unambiguous, because `parse_aura_effects` routes a kind to
  exactly one list).
  A THIRD divergence was found that the finding did not name: the oracle takes absolute values ONLY
  in the both-negative arm (`if (value < 0 && value2 < 0) { value = abs(value); value2 = abs(value2); }`
  then `if (value2 > value) return true;`). The port required `(existing < 0) == (incoming < 0)`
  before comparing magnitudes, so a POSITIVE existing effect could never outrank a negative incoming
  one — upstream says `20 > -30` is true. The old test at `spell_math.rs:1663` had encoded that bug
  as intended behaviour; it is now inverted and documented.
- Evidence: two RED transcripts against unfixed code — `similar_existing_stronger_pairs_effect_slots_not_aura_kinds`
  and `a_positive_existing_effect_outranks_a_negative_incoming_one`, both asserting the opposite of
  today's behaviour and both failing. Green after. All 20 pre-existing `no_stack_removals` tests pass
  unchanged, consistent with the measured "0 affected spell pairs today" — no live-impact claim is made.
- Suspected upstream bug, replicated not fixed: outside the both-negative branch `value2 > value`
  means a +0 existing effect beats a -30 incoming one — an aura that does nothing refuses one that does.
- Resolution: no longer replicated. `similar_existing_stronger` compares magnitudes when neither
  amount is positive (`<= 0`), so a 0 existing effect no longer refuses a -30 reduction and a 0
  newcomer no longer replaces one; a positive existing effect still outranks a negative incoming one.
  Upstream bug filed in `docs/porting/UPSTREAM_BUGS.md` (A zero-strength aura outranks a real
  reduction); test `a_zero_existing_effect_does_not_outrank_a_negative_incoming_one`.

## F9: single-target eviction runs before the no-stack pass, upstream runs it after [severity: minor]
- C++: `Unit::AddSpellAuraHolder` orders the same-spell-id dedup, then
  `RemoveNoStackAurasDueToAuraHolder`, then the `TrackedAuraType` (single-target) scan, then
  `_AddSpellAuraHolder`.
- Rust: `apply_spell_auras` calls `evict_prior_single_target_aura` (`aura_state.rs:557`) BEFORE the
  no-stack pass.
- Difference: when the no-stack pass refuses the application (`blocked`), our port has already broken
  the caster's previous single-target aura off its old victim; upstream leaves it standing, because
  it never reaches the tracking scan. Reachable only for a single-target spell that is also refused
  by a stronger existing aura — e.g. downranking Polymorph onto a target that already holds the
  higher rank while the caster has another sheep out.
- Status 2026-08-02: the code change HAS LANDED — `evict_prior_single_target_aura` now runs below the
  `if outcome.blocked { return; }` guard (`world/aura_state.rs:590-598`), matching
  `Unit::AddSpellAuraHolder` (`Unit.cpp:4791-4800`), which runs the same-spell dedup, then
  `RemoveNoStackAurasDueToAuraHolder`, and only then opens the `GetTrackedAuraType` scan. Premise
  confirmed against the oracle.
  This finding is deliberately still OPEN because it has **no red-then-green transcript**. The change
  is statement order inside `apply_spell_auras(world: &mut MapState, ...)`, and at the time of the fix
  `MapState` had no constructor reachable from a unit test — any in-crate test could only have
  restated the moved statement. The `TestMap` harness landed later the same day and makes this
  pinnable; it closes when a test drives a refused application and asserts the caster's prior
  single-target aura is still standing. Not closing it on the fix alone: FAIL-first is the rule that
  caught the regressions this campaign exists to prevent.
- Suggested fix: move the `evict_prior_single_target_aura` call below the no-stack block. One line,
  in this dispatch's files, but it changes CC behaviour and is not what F1 asked for; filed rather
  than done.
- Resolution: FIXED and now PINNED. The reorder landed earlier (eviction runs below the
  `if outcome.blocked { return; }` guard, `world/aura_state.rs:590-598`), matching
  `Unit::AddSpellAuraHolder` (`Unit.cpp:4792-4801`), which runs `RemoveNoStackAurasDueToAuraHolder`
  and returns false on refusal BEFORE opening the `TRACK_AURA_TYPE_SINGLE_TARGET` scan. It was held
  open deliberately until it had a red-then-green transcript.
  It now has one, using the `TestMap` harness that landed in `b59b5f6f` — this is the harness's first
  payout on a finding that was previously untestable. New test
  `a_refused_application_does_not_break_the_casters_other_single_target_aura`: a mage with Polymorph
  out on one target downranks onto a second target already holding the higher rank from a rival; the
  no-stack pass refuses, and the mage's original sheep must survive.
  RED captured in a `git archive HEAD` scratch tree carrying the sources with ONLY the eviction moved
  back above the no-stack block — the working tree was never touched:
  `assertion left == right failed: a refused application never reaches the single-target tracking scan
  / left: [] / right: [12824]`. Green in the working tree.
- Two harness gaps found while writing it, for future work: `Dbc`'s derived indexes
  (`spellbook_successors`, `talent_rank_weights`) are private and are NOT rebuilt by `with_dbc`, so
  successor and talent-cost paths are unreachable from a harness test; and `LootStore` items cannot be
  seeded. `SpellStore` chain seeding was worked around in-test via
  `SpellStore::from_templates(...).augment_chains(...)`.

# Acknowledged divergences (idiom, fine)
- `TrackedAuraTargetMap` modelled as a derived query (`auras_cast_by`, auras.rs:714-724) over live aura
  state rather than a cached map — documented and observably equivalent for single-target eviction.
- Manager singleton `sSpellStacker` would map to an owned service; not yet ported (see F1/F4).

# Deferred (tracked)
None — the subsystem's ledger note carries no "Missing — owners" entry for spell stacking, so the gaps
above (F1–F5) are UNTRACKED, not deferred.

# Ledger & tag discrepancies
- `crates/world-core/src/auras.rs:1-8` and `apply_spell_auras` (world.rs:21686) tag `SpellAuras.cpp`
  faithfully for slot management and the self-stack path, but neither code nor any provenance tag
  references `SpellStacking.cpp` / `SpellStacker` / `RemoveNoStackAurasDueToAuraHolder` — the entire
  cross-spell stacking file is unported and unmentioned in UPSTREAM_SYNC.md. Recommend a ledger note
  recording the no-stack engine + spell_group as an open gap under game/Spells.

# Out of scope
None encountered (no Eluna/PlayerBot/etc. symbols in this slice).

# Coverage
- C++ symbols in slice: SpellStacker::{LoadSpellGroups, IsStackableAuraEffect, IsStackableSpell,
  IsSpellStackableWithSpell, IsSpellStackableWithSpellForDifferentCasters, GetSpellGroupDataForSpell} (6);
  Unit::{AddSpellAuraHolder, RemoveNoStackAurasDueToAuraHolder, RemoveRankAurasDueToSpell}; SpellAuraHolder::
  {ModStackAmount, SetStackAmount, _AddSpellAuraHolder, UpdateAuraApplication}. Mapped via tags: the
  self-stack / slot half only (AddSpellAuraHolder same-caster path, ModStackAmount, _AddSpellAuraHolder).
  Unmapped/MISSING: all 6 SpellStacker methods, RemoveNoStackAurasDueToAuraHolder, RemoveRankAurasDueToSpell,
  the different-caster branch of AddSpellAuraHolder, the slot-overflow path.
- Delegated (wow_srp/gtker): none (aura state is hand-rolled).
- Tests run: none (read-only audit). DB row counts verified: vanilla.spell_group=19, spell_group_spell=325.

# Counts
4 diverge (F1, F2, F3, F5; F4 is a diverge with data confirmed present), 1 match (F6), 0 needs-data.

---

## Fix history (2026-06-22, re-verified against oracle, all on `main`)

HISTORICAL — kept for its DB re-check and its record of what each pass did. Do NOT read the F2/F3/F4
paragraphs below as a description of today's code: the F1 port (2026-08-02) deleted the hand-rolled
arms they describe and replaced them with `no_stack_removals`. Each finding's own
`- Resolution:` bullet above cites the live code and says where this note went stale.

Re-verified against `Unit::RemoveNoStackAurasDueToAuraHolder`, `Unit::AddSpellAuraHolder`,
`SpellAuraHolder::_AddSpellAuraHolder`, and `SpellStacker` directly, plus the live DB.

**DB re-check (agent over-claim corrected):** the table is `spell_group` (19 rows; `rule` 1 =
`UNIQUE`, 2 = `UNIQUE_PER_CASTER`) + `spell_group_spell` (325 membership rows). There is **no**
`spell_group_stacking` table — that name in the agent's summary was wrong; the report body's table
names were already correct. F4 is a code gap with data present, confirmed.

- **F2 different ranks of one chain — FIXED** (`3805d621`, same-caster scope). `apply_spell_auras`
  now scans the target for same-caster holders in the incoming spell's rank chain
  (`first_spell_in_chain`): a strictly higher existing rank rejects the new application; otherwise
  the lower rank(s) are removed. Ports the multirank branch of `RemoveNoStackAurasDueToAuraHolder`.
- **F6 charges on re-apply — MATCH** (confirmed, no action).
- **F4 — spell-group exclusivity — FIXED** (`0b2cb2c8` data load + `b4aef828` apply wiring).
  `SpellStore` now loads `spell_group` / `spell_group_spell` into per-spell `{mask, rule}`
  (`LoadSpellGroups`), and `apply_spell_auras` displaces conflicting group members: `UNIQUE`
  (Food/Drink/Well Fed/Flask/Seal) clears the group regardless of caster, `UNIQUE_PER_CASTER`
  (Judgement/Blessing/Aura) only the same caster's, with the `IsSimilarExistingAuraStronger` guard
  (keep a stronger similar member). Because our book holds one holder per spell id, the oracle's
  per-caster-vs-global *removal scope* collapses, so the giant `IsStackableAuraEffect` is not needed
  for the group branch (it only flips removal scope there, never group eligibility).
- **F1 — wider no-stack engine — DONE for vanilla.** Same-caster rank collapse (F2), spell groups
  (F4), and cross-caster stacking (F3) are all ported. DR-group dedup is **not applicable** — vanilla
  1.12 has no diminishing-returns system to port (per project decision); the oracle's `drGroup`
  branch is a later-expansion mechanic carried in the classic codebase but inert for 1.12.
- **F3 cross-caster stacking — FIXED** (`3640112b`). `AuraBook::apply` now matches an existing holder
  by `(spell, caster)` when the spell is cross-caster-stackable (the always-stack aura kinds —
  periodic damage/percent, OBS_MOD_HEALTH/MANA, power-burn; periodic leech only vs a non-player
  target), so two casters' DoTs each keep their own holder and tick independently. Every other aura
  still reuses the single holder (latest caster wins), matching the `multirank`-positive guard.
  Threaded as `Application::stacks_across_casters` from the pure `spells::stacks_across_casters`.
- **F5 slot-overflow invisible apply — FIXED** (`2ba69988`). `AuraBook::apply` now falls back to the
  hidden slot (0xFF) when the visible range is full instead of returning `None`, so the aura's
  modifiers/periodic still run (the caller skips the client duration packet for a hidden slot, like
  the oracle's `if (slot < MAX_AURAS) UpdateAuraDuration`). NOTE: a hidden-slot *positive* buff
  reports `is_positive() == false` (slot-derived), affecting only the dispel polarity of a 33rd+
  buff — documented in code, astronomically rare.

Status: RESOLVED. All findings fixed (F2 rank collapse, F4 spell groups, F3 cross-caster holders,
F5 slot overflow; F6 charges already matched). DR-group dedup is not applicable to vanilla 1.12.
The aura-stacking subsystem is at parity for vanilla.

---

## Resolution (F1) — 2026-08-02, the `SpellStacker` rule table

### Suspected upstream bug

1. **`RemoveNoStackAurasDueToAuraHolder` removes, THEN refuses.** `Unit.cpp:5031-5060` pushes each
   conflicting holder off the target as it walks, and only later may hit
   `IsSimilarExistingAuraStronger` / `IsSpellHigherRankOfSpell` and `return false`. The auras removed
   before that point stay removed even though the incoming aura is never applied, so a refused
   downrank can still have stripped unrelated conflicting buffs. Replicated bug-for-bug:
   `NoStackOutcome` carries `removals` alongside `blocked`, and `apply_spell_auras` performs the
   removals before honouring `blocked` (`aura_state.rs:588-596`), with the reason spelled out on the
   struct's doc comment.
2. **`IsStackableAuraEffect` computes `visual` and never reads it** (`SpellStacking.cpp:162`). Dead
   local; not ported, called out in a code comment beside the `icon` alias that IS read.
3. **A TBC-only whitelist in a classic file.** `SpellStacking.cpp:309-310` gates
   `MOD_SPELL_CRIT_CHANCE` / `MOD_SPELL_HIT_CHANCE` on "TBC: Party auras whitelist for Totem of
   Wrath", a spell that does not exist in 1.12. Ported verbatim (it is inert on 1.12 data — no 1.12
   spell is a passive party aura with those aura kinds).
4. **`SPELL_ATTR_EX3_DOT_STACKING_RULE` is asymmetric in the same-spell arm.**
   `IsSpellStackableWithSpellForDifferentCasters` reads `entry1`'s attribute only when
   `entry1 == entry2`, but checks BOTH spells' attributes on the same-chain arm. Harmless when the
   two are the same pointer; ported as written.

Resolution: item 1 is no longer replicated. A refused holder now displaces nothing:
`no_stack_removals` returns `NoStackOutcome::refused()` with no removals, so a refused downrank no
longer strips the buffs walked before the blocking aura. Upstream bug filed in
`docs/porting/UPSTREAM_BUGS.md` (A refused aura still strips the auras it would have replaced); test
`a_refused_holder_removes_none_of_the_holders_it_would_displace`. Items 2-4 change no behaviour on
1.12 data (a dead local, a whitelist no 1.12 spell reaches, an asymmetry that cannot differ when the
two spells are the same), so no code changed for them.

### Fail-first transcript (RED, before the rule table)

`no_stack_removals` was first landed carrying only the two arms the port already had (same-caster
rank collapse + `spell_group`), and the full test set run against it:

```
$ SQLX_OFFLINE=true cargo test -p world-core --lib aura_state::tests
test world::aura_state::tests::a_higher_rank_removes_the_lower_rank_already_up ... ok
test world::aura_state::tests::a_downrank_is_refused_while_the_higher_rank_holds ... ok
test world::aura_state::tests::a_unique_group_member_displaces_another_casters_member ... ok
test world::aura_state::tests::a_unique_per_caster_group_leaves_another_casters_member ... ok
test world::aura_state::tests::a_stronger_group_member_refuses_the_weaker_newcomer ... ok
test world::aura_state::tests::two_unrelated_buffs_are_left_alone ... ok
test world::aura_state::tests::two_dots_of_different_spells_still_stack ... ok
test world::aura_state::tests::two_positive_haste_buffs_stack ... ok
test world::aura_state::tests::two_uncategorized_attack_power_debuffs_stack ... ok
test world::aura_state::tests::a_passive_and_an_active_of_the_same_shape_coexist ... ok
test world::aura_state::tests::a_well_fed_buff_is_exempt_from_the_stat_rules ... ok
test world::aura_state::tests::a_second_mount_replaces_the_first ... FAILED
test world::aura_state::tests::a_scroll_does_not_stack_with_the_class_buff_for_the_same_stat ... FAILED
test world::aura_state::tests::a_second_shapeshift_form_replaces_the_first ... FAILED
test world::aura_state::tests::a_unique_per_caster_group_displaces_the_same_casters_member ... FAILED
test world::aura_state::tests::two_attack_power_debuffs_of_different_families_do_not_stack ... FAILED
test world::aura_state::tests::two_healing_reduction_debuffs_with_different_misc_do_not_stack ... FAILED
test world::aura_state::tests::two_strength_scrolls_do_not_stack ... FAILED

test result: FAILED. 32 passed; 7 failed; 0 ignored; 0 measured; 1225 filtered out
```

Representative failure bodies:

```
---- a_scroll_does_not_stack_with_the_class_buff_for_the_same_stat ----
assertion `left == right` failed
  left: []
 right: [NoStackRemoval { spell: 8091, caster: None }]

---- a_second_mount_replaces_the_first ----
assertion `left == right` failed
  left: []
 right: [NoStackRemoval { spell: 458, caster: None }]

---- a_unique_per_caster_group_displaces_the_same_casters_member ----
assertion `left == right` failed
  left: [NoStackRemoval { spell: 19740, caster: None }]
 right: [NoStackRemoval { spell: 19740, caster: Some(ObjectGuid(1)) }]

---- two_attack_power_debuffs_of_different_families_do_not_stack ----
panicked at 'the stronger existing debuff holds'
```

The eleven pins that passed in RED are the guard RULE 4 asks for: they were correct before the fix
and had to stay correct after a removal engine widened.

### Green transcript (AFTER)

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core \
    -E 'test(/aura_state::tests/) or test(/spells::tests::(cross_caster|the_stacking|the_dot_stacking|spells_with_no_similar|a_potion)/)'
        PASS  world-core spells::tests::the_stacking_constants_match_the_upstream_enums
        PASS  world-core spells::tests::cross_caster_stacking_follows_the_aura_kind
        PASS  world-core spells::tests::the_dot_stacking_attribute_forces_per_caster_holders
        PASS  world-core spells::tests::spells_with_no_similar_aura_effect_always_stack
        PASS  world-core spells::tests::a_potion_stacks_with_everything
        PASS  world-core world::aura_state::tests::a_higher_rank_removes_the_lower_rank_already_up
        PASS  world-core world::aura_state::tests::a_downrank_is_refused_while_the_higher_rank_holds
        PASS  world-core world::aura_state::tests::a_unique_group_member_displaces_another_casters_member
        PASS  world-core world::aura_state::tests::a_unique_per_caster_group_leaves_another_casters_member
        PASS  world-core world::aura_state::tests::a_unique_per_caster_group_displaces_the_same_casters_member
        PASS  world-core world::aura_state::tests::a_stronger_group_member_refuses_the_weaker_newcomer
        PASS  world-core world::aura_state::tests::two_unrelated_buffs_are_left_alone
        PASS  world-core world::aura_state::tests::two_dots_of_different_spells_still_stack
        PASS  world-core world::aura_state::tests::two_strength_scrolls_do_not_stack
        PASS  world-core world::aura_state::tests::a_scroll_does_not_stack_with_the_class_buff_for_the_same_stat
        PASS  world-core world::aura_state::tests::two_attack_power_debuffs_of_different_families_do_not_stack
        PASS  world-core world::aura_state::tests::two_uncategorized_attack_power_debuffs_stack
        PASS  world-core world::aura_state::tests::two_healing_reduction_debuffs_with_different_misc_do_not_stack
        PASS  world-core world::aura_state::tests::two_positive_haste_buffs_stack
        PASS  world-core world::aura_state::tests::a_second_mount_replaces_the_first
        PASS  world-core world::aura_state::tests::a_second_shapeshift_form_replaces_the_first
        PASS  world-core world::aura_state::tests::a_second_horse_unseats_the_first
        PASS  world-core world::aura_state::tests::arcane_intellect_displaces_a_scroll_of_intellect
        PASS  world-core world::aura_state::tests::a_passive_and_an_active_of_the_same_shape_coexist
        PASS  world-core world::aura_state::tests::a_well_fed_buff_is_exempt_from_the_stat_rules
     Summary  46 tests run: 46 passed, 1227 skipped
```

Full gate, run in a pristine `git archive HEAD` tree carrying only the three edited files (the shared
checkout has an unrelated in-flight `dead_code` error in another agent's `world.rs:57865`
`handle_school_immunity_side_effects`):

```
$ cargo clippy -p world-core --all-targets -- -D warnings   ->  Finished, 0 warnings
$ cargo nextest run -p world-core --no-fail-fast            ->  1252 passed, 15 skipped
$ cargo nextest run -p content   --no-fail-fast             ->   527 passed, 0 skipped
$ rustfmt --edition 2024 --check <the three files>          ->  clean
$ typos <the three files>                                   ->  clean
```

### Measurement transcript

```
$ PGPASSWORD=mangos psql -X -q -h 127.0.0.1 -U mangos -d mangos -f measure.sql
=== total distinct spell pairs the new table separates (different spell ids) ===
 16551
=== per-arm breakdown ===
             arm              | pairs | spell_ends
------------------------------+-------+------------
 never-stacking aura kind     | 12529 |        697
 MOD_RESISTANCE scrolls       |  1979 |        172
 MOD_STAT scroll-vs-scroll    |   611 |        150
 MOD_RESISTANCE debuff        |   552 |        120
 MOD_STAT scroll-vs-classbuff |   439 |        128
 healing-reduction debuffs    |   156 |         62
 MOD_STAT debuff              |   152 |         89
 MOD_ATTACK_POWER debuffs     |    66 |         34
 MOD_RESISTANCE_PCT           |    66 |         22
 attacker-AP-bonus siblings   |     6 |          6
 MOD_STAT cozy-fire           |     1 |          2
=== distinct spells that lose a coexistence somewhere ===
   764
=== excluding pairs already separated by rank collapse (same spell chain) ===
 16478
=== reachable-by-a-levelling-player set size ===
  6576
=== pairs where BOTH sides are reachable, and not the same chain ===
  6232
=== per-arm, both sides reachable, different chains ===
 never-stacking aura kind     |  5891
 MOD_RESISTANCE scrolls       |   137
 MOD_STAT scroll-vs-scroll    |    91
 MOD_STAT scroll-vs-classbuff |    89
 MOD_RESISTANCE debuff        |    16
 MOD_STAT debuff              |     7
 MOD_ATTACK_POWER debuffs     |     1
=== sample reachable separated pairs ===
   687 | Demon Skin            | 11733 | Demon Armor           | MOD_RESISTANCE scrolls
  8112 | Spirit                | 27841 | Divine Spirit         | MOD_STAT scroll-vs-classbuff
  8100 | Stamina               | 10937 | Power Word: Fortitude | MOD_STAT scroll-vs-classbuff
  8096 | Intellect             | 10157 | Arcane Intellect      | MOD_STAT scroll-vs-classbuff
  8116 | Agility               | 12174 | Agility               | MOD_STAT scroll-vs-scroll
  1086 | Demon Armor           |  8095 | Armor                 | MOD_RESISTANCE scrolls
  1243 | Power Word: Fortitude |  8101 | Stamina               | MOD_STAT scroll-vs-classbuff
  8100 | Stamina               | 21562 | Prayer of Fortitude   | MOD_STAT scroll-vs-classbuff
```

Supporting DB facts checked BY NUMBER rather than by name (RULE 2):

- `vanilla.spell_group` id **3** is `Well Fed`, rule 1 (`UNIQUE`) — the id
  `SpellStacking.h SpellGroupId::WELL_FED` hardcodes. 19 groups, ids 1-16/19/21/23.
- `SPELL_ATTR_EX3_DOT_STACKING_RULE` (0x80) is carried by exactly **8** rows: the five Curse of Agony
  ranks (980/1014/6217/11711/11712/11713 — six), plus `Debuff` 6558 and `Test Curse of Agony` 28608.
  All are `SPELL_AURA_PERIODIC_DAMAGE`, which the rule table already always-stacks, so the attribute
  adds only the two-ranks-of-one-chain-from-two-warlocks case.
- Real columns pinned into tests: 1243 Power Word: Fortitude (fam 6, flags 8, dispel 1, aura 29,
  misc 2, bp 2), 8101 Scroll of Stamina (fam 0, dispel 1, aura 29, misc 2, bp 11), 10157 Arcane
  Intellect (fam 3, flags 1024, dispel 1, aura 29, misc 3, bp 30), 8096 Scroll of Intellect (fam 0,
  dispel 1, aura 29, misc 3, bp 3), 458 Brown Horse / 6648 Chestnut Mare (attributes 269582608,
  aura 78, target-A 1).

### Behaviour changes worth watching on the live server (RULE 3 / RULE 4)

- **The cross-caster predicate widened.** `stacks_across_casters` used to answer "does any effect slot
  carry one of five always-stack aura kinds"; it now answers the reference's question. Two effects:
  (a) a spell whose slots mix an always-stack kind with a `nonmui` kind is now correctly NOT
  cross-caster-stackable (it used to be), and (b) an uncategorized (`SpellFamilyName == 0`) aura with
  no rule-table arm now IS, so two mobs' generic debuffs get a holder each. Both are what
  `IsSpellStackableWithSpellForDifferentCasters` says. (b) is what makes F7 reachable.
- **Removal paths that had never run now run.** Every `unique || !stackable` verdict goes through
  `remove_aura`, so `on_aura_removed` (scripted-location unregister, per-aura script storage, Wyvern
  Sting's paired DoT, viewpoint detach, Beast Lore's special-info bit, charm/scale revert) and
  `forget_saved_aura` (a `character_aura` DELETE) now fire on ordinary buff replacement — mounting a
  second horse, re-buffing over a scroll. The suite covers each of those helpers; nothing regressed.
  Bots buff constantly, so this is the path with the most live traffic.
- **`blocked` fires far more often.** It used to be reachable only inside a `spell_group`; it is now
  consulted for every conflicting pair. A weaker scroll cast over a stronger class buff, or a downrank
  over a higher rank, now lands as a cast with no aura — which is the oracle's behaviour, and which
  the two "refuses the weaker newcomer" tests pin.
- **The refresh path is deliberately excluded from the pass.** The reference's own same-spell-id loop
  runs BEFORE `RemoveNoStackAurasDueToAuraHolder` and has already removed (or stack-bumped) the holder
  `AuraBook::apply_holder` is about to reuse. Without that exclusion the rule table would call a buff
  unstackable with itself (`multirank` + positive) and evict the holder the refresh needs — a silent
  loss of stacks and a spurious `on_aura_removed`. `no_stack_removals` skips exactly
  `apply_holder`'s match predicate, and returns early for the `StackAmount != 0` same-caster re-apply
  that makes upstream `return false` from `AddSpellAuraHolder` before the pass ever runs.
