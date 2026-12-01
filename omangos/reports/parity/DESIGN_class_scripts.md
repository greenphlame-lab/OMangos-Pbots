---
status: PROPOSED design — for decision before implementation
date: 2026-06-24
scope: the three ★ design-first coverage items (task #12)
  1. Spell class-scripts (SpellScript/AuraScript hooks) → ~44 unported spells
  2. EventAI event/action dispatch fill (DB-confirmed content-used types)
  3. DynamicObject ground-AoE periodic tick (effect 27)
source: COVERAGE_GRANULAR.md (B4/B5/B1) + COVERAGE_VERIFICATION.md + 3 architecture-mapping agents
---

# Design: class-scripts + EventAI fill + ground-AoE

## ★ Reframe (corrects the B4 "missing infra" framing)
The B4 finding called the class-scripts layer "blocked by missing hook infrastructure." Verification
already corrected one half (`check_cast`/`OnCheckCast` exists). The architecture map confirms the
rest: **three of the most-used hooks already exist** on the current traits and are dispatched:
- `SpellScript::on_effect` == C++ `OnEffectExecute` (13 spells) — `world.rs:31520`
- `SpellScript::check_cast` == C++ `OnCheckCast` (7 spells) — `world.rs:30511`
- `AuraScript::on_apply` == C++ `OnApply` (7 spells) — `world.rs:32073`

So **~25 of the 44 spells can be written with the EXISTING traits** — they were simply never
ported (only Judgement, Life Tap-base, Tame Beast are). No new engine work; just author the Rust
content scripts and register them by spell id (the registry + `registry.clone()` dispatch idiom is
already used ~10×). This is a large, low-risk, immediate-value slice.

The genuinely-missing hooks, ranked by the seam difficulty the agent found:

| New hook | C++ name | Seam (file:line) | Difficulty | Spells |
|---|---|---|---|---|
| `on_hit` | OnHit | land_spell ~`world.rs:32599` (`&mut outcome` local) | **clean** | Execute-dmg, Sap |
| `check_proc` | OnCheckProc | proc loop `42460` (`ProcInfo` built) | **clean** | Arcane Concentration, Stealth, Setup, Blackout |
| `calc_crit_chance` | OnCritChanceCalculate | roll_spell_crit ~`65075` (`chance` local) | **clean** | Shatter |
| `on_cast` | OnCast | after check_cast ~`30518` or top of land_spell | moderate (no override channel) | Execute, Vanish |
| `calc_aura_amount` | OnAuraValueCalculate | aura-apply loop `31847-31898` (`&mut rolled`) | moderate | Fire/Frost Ward, Windfury Totem, Predatory Strikes |
| `calc_damage` | OnDamageCalculate | land_spell done/taken chain ~`32549` (out side) | clean (out) / invasive (in) | Blessing of Light, Healing Way |
| `calc_periodic_amount` | OnPeriodicCalculateAmount | apply `31859` (cheap) **or** tick `33664` (invasive) | moderate | Curse of Agony |
| (minor: on_init, on_radius, on_summon, on_periodic_trigger, on_successful_finish) | — | various | small each | 1–2 spells each |

### The one genuinely-novel piece: the scripted-location registry
Three spells modify the pipeline of **other** spells, keyed not by their own id but by a *location*:
- **Shatter** adds crit% to the *caster's* spells vs a frozen target (CRIT_CHANCE location).
- **Blessing of Light / Healing Way** add benefit to *incoming heals* on the aura holder (HEALING_TAKEN location).
This is C++'s `RegisterScriptedLocationAura(SCRIPT_LOCATION_*)`. It needs a per-unit registry of
"active scripted modifiers" that `roll_spell_crit` / the heal path consult. **This is the main
design question** — everything else is a hook on the spell's own id.

---

## Approach options (Spell class-scripts)

### A — Incremental slices, Rust-idiomatic hooks (RECOMMENDED)
Continue the port's existing adaptation (hooks keyed by spell id, registered in code, no
`spell_scripts`-table-by-name indirection). Three slices, each shippable + gated independently:
- **Slice 1 — existing hooks (no new infra):** author the ~25 OnEffectExecute/OnCheckCast/OnApply
  spells. Unblocks the **whole Paladin Judgement system**, Rogue Preparation, Priest Shadowguard /
  Spirit of Redemption, Warlock Demonic Sacrifice / Healthstone / Devour Magic / Curse of Doom,
  Druid Swiftmend, Priest Power Infusion, Paladin Divine Intervention, Warrior Bloodrage, Paladin
  Seal of the Crusader. ~half the matrix, zero engine risk.
- **Slice 2 — the 3 clean hooks:** add `on_hit`, `check_proc`, `calc_crit_chance` (all clean
  chokepoints + default impls). Unblocks **Warrior Execute** (on_cast+on_hit), **Mage Shatter**
  (on_apply+calc_crit_chance via the location registry), Rogue Sap/Vanish, Arcane Concentration,
  Stealth/Setup, Blackout, Retaliation. (on_cast is moderate — Execute needs a per-cast base-points
  override channel; small.)
- **Slice 3 — the calc hooks + location registry:** `calc_aura_amount`, `calc_damage`,
  `calc_periodic_amount`, the scripted-location registry, script-value storage. Unblocks the wards,
  Blessing of Light, Healing Way, Curse of Agony ramp, Predatory Strikes, full Life Tap.
- **Pro:** value from day one; the risky infra (location registry, per-tick recompute) is last and
  isolated; each slice is small + gated; matches the codebase's existing idiom.
- **Con:** the trait grows method-by-method (but default impls = non-breaking, crate-internal).

### B — Infra-first
Build all hook infrastructure (AuraCalcData carrier, scripted-location registry, ProcExecutionData,
script-value storage, all trait methods) up front, then port all 44 spells.
- **Pro:** cleaner single end-state; no trait churn.
- **Con:** large upfront infra with **no shippable value until late**; the location-registry design
  is decided before the simple spells validate the approach; higher risk of wrong abstraction.

### C — Full C++-faithful framework
Mirror the C++ SpellScript framework verbatim: every hook, `RegisterSpellScript<T>("name")` by name,
a `spell_scripts` DB table binding names→ids, multi-inheritance base structs.
- **Pro:** most faithful; future upstream SpellScript changes map 1:1.
- **Con:** re-imports the name-indirection the port **deliberately dropped**; heaviest; the DB table
  is content the deployment doesn't have. Over-built for a closed, known 44-spell set.

**Recommendation: A.** It fits the port's grain (the registry already keys by id, hooks are
Rust-idiomatic), ships value immediately, and defers the one real design risk (the location registry)
until the simple spells have proven the pattern.

---

## EventAI dispatch fill (sub-item 2) — low risk, all wiring
All 8 content-used events (RECEIVE_EMOTE 22, TARGET_AURA 24, TARGET_MISSING_AURA 28, FACING_TARGET 33,
MANA 3, TARGET_MANA 18, FRIENDLY_MISSING_BUFF 16, TIMER_GENERIC 29, REACHED_HOME 21) and 8 actions
(COMBAT_MOVEMENT 21, UPDATE_TEMPLATE 36, SET_FACTION 2, ZONE_COMBAT_PULSE 38, DIE 37, RANDOM_PHASE 31,
QUEST_EVENT 15, EVADE 24) are **WIRING** — every underlying World capability already exists
(`morph_creature`, `set_creature_faction`, `kill_creature`, `evade`, `complete_quest_event`,
`add_threat`, the phase/hold-range mechanisms; auras/power/facing reads). ~16 small arms in the two
dispatch matches (`world.rs:46272` polled events, `46812` actions) + a `pub const` each in `ai.rs`.
RECEIVE_EMOTE + REACHED_HOME touch their trigger site (1–3 lines); TIMER_GENERIC touches the `ai.rs`
scheduler. **Effort ~1–1.5 days, dominated by tests.** No design choice — just do it (a wiring fleet).

## DynamicObject ground-AoE (sub-item 3) — one design choice
Effect 27 has no handler → Blizzard/Rain of Fire/Hurricane/Volley/Flare deal no periodic damage.
**Design choice:** (a) a new `Entity::DynamicObject` variant (full visibility/update-field plumbing —
**over-built**, the anchor is just position+radius+duration), (b) overload `SpellChannel` (channels are
single-target by definition — **muddies the concern**), or (c) **a sibling `persistent_areas:
HashMap<caster, PersistentArea>` map** ticked from `tick_spell_channels`, reusing the existing
radius/LoS/hostility/aura primitives (the OOC_LOS arm at `world.rs:46363` is the proven in-file
pattern). **Recommend (c).** ~2–3 days; the per-tick re-collect+apply+`affected`-set loop (mirroring
C++ `DynamicObjectUpdater::VisitHelper`) is the bulk; lifecycle is free from the channel tick.

---

## Proposed sequencing
1. **Slice 1** (existing-hooks spells — ~25, no engine risk) — biggest value/risk ratio, start here.
2. **EventAI wiring fleet** (parallel, independent file regions) — easy, high content coverage.
3. **Slice 2** (3 clean hooks → Execute/Shatter/Vanish/Sap/proc-filters).
4. **DynObject ground-AoE** (sibling map).
5. **Slice 3** (calc hooks + scripted-location registry) — the one real infra design, last.

---

# Slice-1 OUTCOME + Slice 2/3 scope (2026-06-24, fleet wgzlpjpjt)

Slice 1 landed: **4 class spells** (Warlock CurseOfDoom/DemonicSacrifice/CreateHealthstone, Paladin DivineIntervention) + **17 EventAI arms** + the **DynObject ground-AoE** subsystem — all green (2260 tests). The class-spell stream's main yield was the precise **verb/hook surface** slices 2/3 must build (the existing hooks exist; the ScriptCtx **verbs** mostly don't). Captured below.

**Deferred to slices 2/3 (40) — the verb/hook surface to build:**

### Warlock
- **CurseOfAgony (AuraScript)** — OnPeriodicCalculateAmount hook (scales tick damage by tick index 1-4 / 9-12)
- **InfernoWarlockSummon (1122)** — OnSummon hook (cast spells on/aggro the summoned infernal)
- **LifeTap (1454)** — OnInit hook (computes SpellDamageBonusDone/Taken into a script value the OnCheckCast/OnEffectExecute consume) — plus OnCheckCast SPELL_FAILED_FIZZLE has no CastDenied variant and no SetPowerCost/SetScriptValue verb
- **CurseOfDoom AuraScript half (603)** — on_remove with the aura remove-mode (AURA_REMOVE_BY_DEATH) — current on_remove(_, _, dispelled) does not surface remove-mode; also needs an aura GetCaster() casting the 18662 Doomguard summon
- **CurseOfDoomEffect** — OnSummon hook (summoned Doomguard casts 42010)
- **SoulLink (AuraScript)** — OnAuraInit hook (rewrites the aura's m_auraname to MOD_DAMAGE_PERCENT_DONE)
- **DevourMagic (19505)** — OnCheckCast that introspects the target's aura holders for a dispellable DISPEL_MAGIC aura (positive/negative by CanAssist, non-passive) — no ScriptCtx verb to enumerate a unit's auras with dispel type / positivity / passive flags; SPELL_FAILED_NOTHING_TO_DISPEL also has no CastDenied variant

### paladin
- **SealOfTheCrusader (AuraScript on the SotC seal, OnApply)** — the existing on_apply hook can't see the aura's effect index (it gates on EFFECT_INDEX_1) nor the modifier amount, and there is no ScriptCtx verb to apply a UNIT_MOD_DAMAGE_MAINHAND TOTAL_PCT stat modifier. Needs an effect-index-aware apply hook + a stat-modifier verb (HandleStatModifier).
- **5373 Judgement of Light Intermediate (JudgementOfLightIntermediate, SpellScript::OnEffectExecute)** — GetTriggeredByAuraSpellInfo() — a 'which aura/spell triggered this cast' accessor on the spell context (to map the seal rank 20185/20344/20345/20346 to the heal 20267/20341/20342/20343) plus a unit-target triggered-cast verb. Neither exists.
- **1826 Judgement of Wisdom Intermediate (JudgementOfWisdomIntermediate, SpellScript::OnEffectExecute)** — same triggered-by-aura-spell-info accessor (seal rank 20186/20354/20355 -> 20268/20352/20353) plus a unit-target triggered-cast verb.
- **spell_judgement (SpellScript::OnEffectExecute)** — iterate the caster's SPELL_AURA_DUMMY aura list, IsSealSpell() detection, the seal aura's effect index, and CalculateSimpleValue(EFFECT_INDEX_2) to read the judgement spell id from the seal — none of these (caster aura-list iteration / seal classification / simple-value calc) are exposed as ScriptCtx verbs.
- **19977 Blessing of Light (BlessingOfLight, AuraScript)** — OnDamageCalculate hook (the real logic — adjusting advertisedBenefit/totalMod, plus Improved BoL 38320) and RegisterScriptedLocationAura(SCRIPT_LOCATION_SPELL_HEALING_TAKEN). OnDamageCalculate is a Slice-2/3 hook; not in the existing set.
- **20467/20963/20964/20965/20966/27171 Judgement of Command (JudgementOfCommand, SpellScript::OnEffectExecute)** — the spell's in-flight damage get/set (GetDamage/SetDamage) and an is_stunned check on the target — the existing on_effect hook exposes neither a damage accessor nor a stun query.

### priest
- **SpiritOfRedemptionHeal (spell_spirit_of_redemption_heal, 27827 effect 0)** — ScriptCtx verb to override the in-flight spell's damage/heal amount (a `set_spell_damage` verb). on_effect hook exists, but its ScriptCtx has no handle to the Spell to call SetDamage(GetCaster()->GetMaxHealth()).
- **PowerInfusion (spell_power_infusion, 10060)** — CastDenied::AuraBounced variant. The check_cast hook + unit_has_aura(target, 12042) verb both exist, but CastDenied only has BadTargets/CasterAuraState; the C++ returns SPELL_FAILED_AURA_BOUNCED and substituting either existing variant would send the wrong 1.12.1 cast-failure reason.
- **Blackout (spell_blackout)** — AuraScript::OnCheckProc hook (gate the proc on heal / non-periodic-damage spells via ProcExecutionData). Not in the Slice-1 hook set.
- **Shadowguard (spell_shadowguard, 18137/19308-19312)** — ScriptCtx accessor for the aura spell that triggered this cast (a `triggered_by_aura_spell` verb), to map rank->retaliation spell (28377-28382). on_effect hook exists but exposes no GetTriggeredByAuraSpellInfo()->Id.
- **DispelMagicPriest (spell_dispel_magic_priest, 527/988)** — SpellScript::OnInit hook to call SetHelpfulThreatCoefficient(0.5f). Not in the Slice-1 hook set.

### Rogue
- **14185 Preparation** — ScriptCtx verb to remove a caster's cooldowns filtered by spell family (RemoveSomeCooldown predicate: SpellFamilyName==SPELLFAMILY_ROGUE && Id!=14185). Hook on_effect (OnEffectExecute) already exists, but the cooldown-clear action + caster-is-player check have no ScriptCtx verb; engine cooldown map is not reachable through ScriptCtx.
- **1784 Stealth (also Prowl)** — OnCheckProc hook (slice 2/3) — returns false to suppress the stealth-break proc for Earthbind 3600 / Distract 1725.
- **1856 Vanish** — OnCast hook (slice 2/3) — re-cast highest learned Stealth rank (reset its cooldown) + if aura 23582 up, trigger 23583. Also needs verbs: lookup-highest-learned-rank, reset-spell-cooldown, has-aura, cast-by-caster.
- **6770 Sap** — OnHit hook (slice 2/3) — on SPELL_MISS_NONE, remove SPELL_AURA_MOD_STEALTH from the unit target (verb: remove auras causing a given aura type).
- **14076 Improved Sap** — OnSuccessfulFinish hook (slice 2/3) — re-cast highest learned Stealth rank (same verbs as Vanish's CastHighestStealthRank).
- **13983 Setup** — OnCheckProc hook (slice 2/3) — proc only when victim.GetTarget() == attacker (verb: read a unit's current target/victim guid in the proc context).

### druid-spells
- **Swiftmend (18562)** — check_cast hook EXISTS, but no ScriptCtx verb to test whether the target carries any periodic-heal aura in SPELLFAMILY_DRUID with family-mask 0x50 (Rejuv/Regrowth). Existing has_aura/unit_has_aura only match an exact spell id; spell_in_family tests a spell template, not a unit's aura set. Needs a verb like unit_has_aura_in_family(who, family, mask, aura_type).
- **Regrowth (HoT aura)** — on_periodic_tick_end hook EXISTS but takes no caster; the body needs the aura's caster AND a has_override_script(4537) verb (Blessing of the Claw) before casting 28750. Needs caster passed to on_periodic_tick_end + a has_override_script verb.
- **FormScalingAttackPowerAuras (Predatory Strikes AP scaling)** — OnAuraValueCalculate hook (not in the Slice-1 set; slices 2/3).

### warrior
- **spell_warrior_execute (ids 5308, 20658, 20660, 20661, 20662)** — SpellScript OnCast hook (Slice 2/3). C++ WarriorExecute::OnCast recomputes effect[0] basePoints += rage*DmgMultiplier[0] and CastCustomSpell(target, 20647, &basePoints0, TRIGGERED_IGNORE_CURRENT_CASTED_SPELL). No on_cast hook in the existing SpellScript trait (check_cast/check_target/on_effect only); also needs verbs to read POWER_RAGE and cast a custom-basepoints triggered spell.
- **spell_warrior_execute_damage (id 20647)** — SpellScript OnHit hook (Slice 2/3). C++ WarriorExecuteDamage::OnHit, on SPELL_MISS_NONE, does caster->SetPower(POWER_RAGE, 0). No on_hit hook exists; also needs a set-power verb.
- **spell_bloodrage (id 29131)** — A ScriptCtx forced-combat verb. The on_apply AuraScript hook DOES exist, but the C++ Bloodrage::OnApply calls target->SetInCombatState(false) + target->GetCombatManager().SetForcedCombat(apply); no ScriptCtx verb exposes setting in-combat state / toggling forced-combat on the holder (stop_combat / set_in_combat_with_zone are not equivalent).
- **spell_retaliation_warrior (id 20230)** — A ScriptCtx facing-back check verb. The on_proc AuraScript hook DOES exist and cast_triggered(other, 20240) covers the cast, but the C++ RetaliationWarrior::OnProc first guards on procData.victim->IsFacingTargetsBack(procData.attacker) (attacker-behind-holder check). The engine has a private MapState::attacker_behind, but no public ScriptCtx verb exposes a facing-back/behind check between the holder and `other`.

### Mage
- **11213 Arcane Concentration (ArcaneConcentration, AuraScript)** — OnCheckProc hook (not in Slice 1) — vetoes procs from channeled spells and dedups via Spell::IsAuraProcced/RegisterAuraProc on the active channel.
- **11170 Shatter (ShatterMage, AuraScript)** — OnCritChanceCalculate hook + OnApply RegisterScriptedLocationAura(SCRIPT_LOCATION_CRIT_CHANCE) + an isFrozen()/crit-chance verb. None exist in Slice 1.
- **543 Fire Ward (FireWardMage, AuraScript)** — OnAuraValueCalculate hook to add the Molten Shields (13043/11094) bonus to the absorb value.
- **6143 Frost Ward (FrostWardMage, AuraScript)** — OnAuraValueCalculate hook to add the Frost Warding (11189/28332) bonus to the absorb value.
- **10 Blizzard (Blizzard, AuraScript)** — on_periodic_tick_end exists, but the body needs the aura CASTER (aura->GetCaster(), not exposed — ctx.me is the holder) AND a has_override_script(836/988/989) verb for the Improved Blizzard talent ranks, then a caster-casts-snare-on-target. Blocked on an aura-caster accessor in the tick-end context + a has_override_script verb.

### Shaman
- **Sentry Totem (spell_sentry_totem, aura 6495)** — Hooks OnRadiusCalculate + OnSummon (not in Slice 1), plus a ScriptCtx camera-view verb for OnApply (player->GetCamera().SetView(totem)). None exist.
- **Healing Way (spell_healing_way, 29203)** — Hook OnDamageCalculate (scales outgoing healing by aura amount), plus OnApply scripted-location-aura registration (RegisterScriptedLocationAura / SCRIPT_LOCATION_SPELL_HEALING_TAKEN). Neither is in Slice 1.
- **Windfury Totem (spell_windfury_totem_aura, 8516)** — Hook OnAuraValueCalculate (adds cast-item enchantment modifier to the aura value). Not in Slice 1.
- **Rockbiter Weapon selector (spell_rockbiter_weapon_selector, 8017/8018/8019/10399/16314/16315/16316/25479/25485)** — An effect-index-aware on_effect (script gates on EFFECT_INDEX_1; current on_effect hook carries no effIdx), AND a ScriptCtx verb to iterate the caster's weapons, filter by IsFitToSpellRequirements, and cast an item-targeted triggered spell (player_cast_spell passes item_target: None). Neither exists.

---

# Slice-2 OUTCOME (2026-06-24)

Slice 2 landed the 3 clean hooks + the `check_proc` veto + `CastDenied::AuraBounced`, and ported the
spells they unblock. All green (`world-core` 563 lib tests, `content` spell tests, clippy `-D warnings`).

**Hooks added** (default-impl, dispatched at the design's chokepoints):
- `SpellScript::on_cast` — committed-cast seam in `execute_cast` (after GO, before landing).
- `SpellScript::on_hit` — per struck (hit) target at the end of `land_spell` (only `SPELL_MISS_NONE`).
- `SpellScript::on_successful_finish` — end of `execute_cast`.
- `AuraScript::check_proc` — proc dispatch (`trigger_procs`), gating **both** the data-driven trigger
  procs **and** the native-script procs before they fire. `ProcInfo` extended (read-only) with
  `is_heal` / `dealt_damage` / `trigger_is_channeled` / `trigger_has_periodic_damage`.

**Verbs added** to `ScriptCtx`: `unit_power`, `set_unit_power`, `spell_base_value`,
`spell_dmg_multiplier`, `cast_custom_triggered`, `remove_unit_auras_of_type`,
`remove_player_family_cooldowns`, `unit_target`, `is_behind`, `force_combat_for_aura`,
`cast_highest_known_rank`. Also loaded `SpellTemplate.dmg_multiplier` (the `DmgMultiplier1..3`
columns) for Execute's rage scaling.

**Spells ported:**
- Warrior: Execute (5308/20658/20660/20661/20662, on_cast child-cast 20647 += rage×DmgMultiplier),
  Execute-damage (20647, on_hit zero rage), Bloodrage (29131, on_apply force-combat),
  Retaliation (20230, check_proc facing-back veto + on_proc 20240).
- Rogue: Preparation (14185), Stealth (1784, check_proc Earthbind veto), Sap (6770, on_hit strip
  MOD_STEALTH), Setup (13983, check_proc victim-target gate), **Vanish (1856)** and **Improved Sap
  (14076)** — the highest-known-rank verb was cleanly buildable (the rank chain is reachable via the
  existing `highest_known_rank`), so these are NOT deferred.
- Mage: Arcane Concentration (11213, check_proc channeled-spell veto). The per-channel
  `IsAuraProcced`/`RegisterAuraProc` dedup is not surfaceable through the stateless `check_proc`
  context; the primary "no proc from channeled spells" behaviour is ported faithfully.
- Priest: Power Infusion (10060, check_cast → AuraBounced vs 12042), Blackout (15326, check_proc no
  heal / no no-damage-non-DoT).

**Still Slice-3** (calc hooks + scripted-location registry): Shatter, the wards (Fire/Frost Ward),
Healing Way, Blessing of Light, Curse of Agony ramp, Predatory Strikes, Windfury Totem, plus the
deferred-by-other-hooks items listed in the Slice 2/3 scope above.

# Slice-3a OUTCOME (2026-06-24)

Slice 3a built the scripted-location registry + the four `calc_*` `AuraScript` hooks and ported the
calc-driven class spells. All green (`world-core` 567 lib tests, `content` 157 lib tests, clippy
`-D warnings`, fmt). No new sqlx queries (the heal-gate reuses `SpellStore::affect_mask`, the aura
amount reads reuse the in-memory aura book).

**Registry (the one novel piece):** `enum ScriptLocation { CritChance, SpellHealingTaken }` +
`AuraScript::scripted_locations(&self) -> &'static [ScriptLocation]` (default `&[]`). The engine
auto-registers/unregisters the holder at the existing `on_apply` dispatch and the `on_aura_removed`
chokepoint (covers expiry/dispel/cancel/replace; also wiped on death), maintaining
`MapState::scripted_location_auras: HashMap<ObjectGuid, Vec<(ScriptLocation, u32)>>`. No script calls
a register verb. Maintenance extracted to `register_scripted_locations` / `unregister_scripted_locations`
free fns (unit-tested).

**Hooks added** (default no-op/identity on `AuraScript`):
- `calc_crit_chance(&ctx, caster, target, spell_id, &mut f32)` — consulted for the CASTER at
  `roll_spell_crit` (now `&mut self`) via the `CritChance` location.
- `calc_damage(&ctx, caster, target, aura_spell, heal_spell, eff_index, &mut i32 benefit, &mut f64 mult)`
  — consulted for the heal TARGET in `land_spell`'s heal-bonus branch via the `SpellHealingTaken`
  location, engine-gated by a faithful `isAffectedOnSpell` (family-name + `affect_mask` per effect).
  `aura_spell`+`eff_index` added (the C++ hook has the `Aura*`); `total_mod` is `f64` to match the
  port's heal-mult precision.
- `calc_amount(&ctx, caster, eff_index, &mut i32)` — `OnAuraValueCalculate`, called per effect at
  aura apply on the base-rolled value (before the spellmod fold), keyed by the aura's own spell id.
- `calc_periodic_amount(&ctx, tick_index, &mut i32)` — `OnPeriodicCalculateAmount`; `due_ticks` now
  surfaces the 1-based `tick_count` (== `GetAuraTicks`) so the ramp recomputes per tick.

**Verbs added** to `ScriptCtx`: `unit_is_frozen` (AURA_STATE_FROZEN), `unit_aura_modifier_amount`
(reads one aura's effect amount — new `AuraBook::aura_modifier_amount`), `spell_effect_misc_value`
(Shatter's rank tag), `unit_knows_spell` (Molten Shields' `HasSpell`).

**Spells ported:**
- Mage: Shatter (11170/12982-12985, `calc_crit_chance` +10/20/30/40/50 vs a frozen target by rank
  misc 849/910/911/912/913), Fire Ward (543/8457/8458/10223/10225, `calc_amount` + Molten Shields
  13043/11094 effect-0 value), Frost Ward (6143/8461/8462/10177, `calc_amount` + Frost Warding
  11189/28332 effect-1 value).
- Paladin: Blessing of Light (19977/19978/19979, `calc_damage` adds the matched-effect benefit
  Holy-Light-full/Flash-half + Improved BoL 38320 — a TBC spell absent from vanilla, so that branch
  is inert here, faithful to the C++ `GetAura(38320)` null).
- Shaman: Healing Way (29203, `calc_damage` scales the incoming heal by `(amount+100)%` from the
  stack-scaled aura amount).
- Warlock: Curse of Agony (980/1014/6217/11711/11712/11713, `calc_periodic_amount` ramp 1-4 half /
  5-8 normal / 9-12 +50%).

**Deferred to 3b (precise notes):**
- **Druid Predatory Strikes** (`FormScalingAttackPowerAuras`, form auras 1178/3025/9635/24905): the
  `OnAuraValueCalculate` must gate on the effect being `SPELL_AURA_MOD_ATTACK_POWER`, which sits at a
  different index per form aura (eff 2 Bear/Dire-Bear, eff 0 Cat/24905). `calc_amount` surfaces
  neither the aura's own spell id nor the effect's aura kind. Needs the aura spell id passed to
  `calc_amount` + a `spell_effect_aura_kind(spell, eff_index)` verb (+ a `unit_level` verb).
- **Shaman Windfury Totem** (8516, `OnAuraValueCalculate`): adds the cast-item enchantment modifier
  to the aura value; the cast-item context is not reachable through `ScriptCtx` (no cast-item handle).
- **Mage Blizzard** (10 + ranks, `OnPeriodicTickEnd`): Blizzard runs through the `persistent_areas`
  ground-AoE tick, NOT the per-holder aura-tick path the `on_periodic_tick_end` hook fires from. The
  C++ casts Improved Blizzard's slow on each affected unit per dynobject Update, needing a new
  per-affected-unit hook dispatched from `tick_persistent_areas`/`apply_persistent_area_hit` carrying
  the aura caster + a `has_override_script(836/988/989)` verb — a different chokepoint than this slice.
