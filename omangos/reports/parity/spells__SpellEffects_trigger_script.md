---
area: spells (game/Spells/SpellEffects.cpp — generic trigger & script/dummy dispatch)
slice: EffectTriggerSpell[64], EffectTriggerMissileSpell[32], EffectScriptEffect[77], EffectDummy[3] dispatch fallthrough; with-value passthrough
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
rechecked: 2026-08-03 (ledger-evidence audit)
status: FIXED (F1-F4 all resolved; F1/F2 re-verified against today's source and the oracle 2026-08-03)
---

# Summary
The generic trigger machinery is mostly faithful: `SPELL_EFFECT_TRIGGER_SPELL` (64) casts the
misc-trigger spell as a triggered cast with no cost (cost=0), no cast bar, no forged
`SMSG_CAST_RESULT`, and the combat-log-hidden `SendSpellGo` gating — matching
`TRIGGERED_OLD_TRIGGERED`. `EffectScriptEffect` (77) falls through to the DB-script engine
(`start_dbscript(Spell, …)`), faithfully mirroring the C++ `ScriptsStart(SCRIPT_TYPE_SPELL, …)`
tail. Three divergences stand out: (1) **`SPELL_EFFECT_TRIGGER_MISSILE` (32) has no executor**
— it falls to `log_unported_effect` and silently no-ops; (2) **`EffectDummy`'s DB-script tail is
missing** — the C++ dummy effect starts `dbscripts_on_spell` just like the script effect, but the
Rust `dummy_effect` only dispatches a native `SpellScript` and otherwise warns, never reaching the
DB-script engine; (3) the trigger arm forwards the parent effect's resolved target
**unconditionally**, where C++ forwards `unitTarget` only when the *triggered* spell
`IsSpellRequireTarget` (has a unit-target effect), letting self/dest/area triggered spells fill
their own target map. Note: the SLICE's `EffectTriggerSpellWithValue` and effect id 152 do not
exist in Classic 1.12 — there is no generic with-value trigger effect; per-spell with-value casts
use `CastCustomSpell` (e.g. `EffectFeedPet`, line 4720), which is out of the generic-machinery scope.

# Findings

## F1: SPELL_EFFECT_TRIGGER_MISSILE (32) has no executor [severity: minor]
- C++: SpellEffects.cpp:1648-1689 (`Spell::EffectTriggerMissileSpell`) — looks up
  `EffectTriggerSpell[idx]`; if unknown, runs `ScriptsStart(SCRIPT_TYPE_SPELL, …)` when a
  `unitTarget` exists, else logs an error; otherwise casts the trigger spell
  `TRIGGERED_OLD_TRIGGERED`, forwarding a unit target, GO target, or dest location.
- Rust: crates/world-core/src/world.rs:15547-15745 (`apply_world_effects`) — effect 32 is NOT a
  match arm. It is recognized in `spells::is_binary` (spells.rs:133,150) but has no handler, so it
  reaches the catch-all `other => Self::log_unported_effect(other)` (world.rs:15741-15744) and is
  skipped with a one-shot `warn`. Tag searched: `upstream:.*EffectTriggerMissileSpell` — none.
- Difference: a spell with a `TRIGGER_MISSILE` effect (e.g. channeled-AoE tick visuals like
  Blizzard/Hurricane/Rain of Fire, and assorted proc/trap landers) never casts its trigger spell;
  in C++ it would. No level-≤12 starter ability uses effect 32, so it is unexercised by the
  currently implemented surface, but it IS generic trigger machinery and the gap is not listed in
  KNOWN / M4I_AUDIT — hence an untracked gap rather than a deferred item.
- Suggested fix: add a `TRIGGER_MISSILE => { if trigger != 0 && trigger != spell.id {
  self.execute_cast(caster, trigger, target, 0, None, None, true) } }` arm (sharing the
  TRIGGER_SPELL path), and ledger the dest/GO-target nuance, or record effect 32 as deferred in
  M4I_AUDIT with an owner.
- Resolution: effect 32 has an executor. `apply_world_effects` (`crates/world-core/src/world.rs`) declares `const TRIGGER_MISSILE: i32 = 32;` (== `SpellEffectDefines.h:58`, alongside `TRIGGER_SPELL = 64` == :90) and dispatches `TRIGGER_SPELL | TRIGGER_MISSILE => { if trigger != 0 && trigger != spell.id { ... cast_state::execute_cast(..., triggered = true) } }`, so 32 no longer falls through to `log_unported_effect`. The self-recursion guard (`trigger != spell.id`) and the cost-free/cast-bar-free triggered cast match `TRIGGERED_OLD_TRIGGERED`. The dest/GO-target nuance the finding asked to "ledger" was not left as a nuance: the arm was subsequently SPLIT so `TRIGGER_MISSILE` runs `Spell::EffectTriggerMissileSpell`'s own rules (caster always the parent's caster, struck unit forwarded whenever the trigger lacks `TARGET_FLAG_DEST_LOCATION` with no `IsSpellRequireTarget` test, dest anchored on the struck unit) — see F4, whose resolution owns that half.

## F2: EffectDummy fallthrough does not start DB scripts [severity: minor]
- C++: SpellEffects.cpp:1519-1534 (`Spell::EffectDummy` tail) — after the spell-specific switch
  and pet-aura check, an unmatched dummy effect with a unit/GO target and
  `CanSpellEffectStartDBScript` runs `ScriptsStart(SCRIPT_TYPE_SPELL, m_spellInfo->Id, …)`. This is
  the SAME tail as `EffectScriptEffect` (SpellEffects.cpp:4181-4196).
- Rust: crates/world-core/src/world.rs:15785-15796 (`dummy_effect` `other` arm) — dispatches a
  native `SpellScript` via `dispatch_spell_effect`, and if none is bound, only emits a one-shot
  `warn` ("dummy spell effect not scripted"). It never calls `start_dbscript`. Contrast
  `script_effect` (world.rs:15937-15945), which correctly calls
  `start_dbscript(ScriptKind::Spell, …)` before warning.
- Difference: a spell whose DUMMY effect drives a `dbscripts_on_spell` row (with no native
  `SpellScript` arm) executes the DB script in C++ but no-ops + warns in Rust. Concrete shape: any
  `spell_id` present in `dbscripts_on_spell` reached through its dummy effect (rather than a script
  effect) silently does nothing. The two C++ tails are byte-identical; the Rust port only ported
  one of them.
- Suggested fix: mirror `script_effect`'s tail in `dummy_effect`'s `other` arm — call
  `start_dbscript(ScriptKind::Spell, other, caster, target, now)` before the warn, so the dummy and
  script effects share the DB-script fallthrough as upstream does.
- Resolution: the DB-script tail is present. `MapState::dummy_effect`'s `other` arm (`crates/world-core/src/world.rs`) now runs `if self.start_dbscript(ScriptKind::Spell, other, caster, target, Instant::now()) { return; }` — carrying the comment "an unmatched dummy effect runs its DB-script row, exactly like the script effect — upstream's `EffectDummy` tail is byte-identical to `EffectScriptEffect`'s `ScriptsStart(SCRIPT_TYPE_SPELL, …)`" — before the once-per-spell `tracing::warn!("dummy spell effect not scripted")`. This is the same tail `MapState::script_effect` already had. Ordering matches the C++: the native `SpellScript` dispatch (`cast_state::dispatch_spell_effect`) still claims the effect first and returns, mirroring upstream's spell-specific `switch` running before `ScriptsStart`.

## F3: TRIGGER_SPELL forwards parent target unconditionally [severity: minor]
- C++: SpellEffects.cpp:1612-1644 (`Spell::EffectTriggerSpell`) — builds fresh `SpellCastTargets`;
  sets the unit target to `unitTarget` ONLY `if (IsSpellRequireTarget(spellInfo))`
  (SpellMgr.h:1045 — true iff the triggered spell has any `TARGET_UNIT_*` effect target);
  separately forwards a dest location when the triggered spell has `TARGET_FLAG_DEST_LOCATION`
  (from the parent's dest, else from `unitTarget`'s position). `TARGET_LOCATION_UNIT_MINION_POSITION`
  forwards nothing.
- Rust: crates/world-core/src/world.rs:15587-15592 (`TRIGGER_SPELL` arm) — calls
  `execute_cast(caster, trigger, target, 0, None, None, true)`, always passing the parent's single
  resolved `target`. `execute_cast` (world.rs:16734-16737) then lets `spell_area_targets` /
  `spell_chain_targets` re-derive the set for area/chain triggered spells (so self/caster-AoE
  triggers are largely re-resolved), but a single-target triggered spell that selects its own unit
  (e.g. one that should hit the caster, or fill via its own implicit target) is forced onto the
  parent's `target`. There is no dest-location forwarding and no `IsSpellRequireTarget` gate.
- Difference: for a parent whose effect resolved a hostile `unitTarget` that triggers a spell whose
  own target rules point elsewhere (self-buff, caster-dest), the Rust port aims the trigger at the
  parent's target instead of letting it self-resolve. In practice the level-≤12 set's triggers are
  self-targeted parents (Bloodrage 2687→2688, Charge 100→stun-on-target) so the resolved `target`
  coincides; the divergence is latent for cross-target trigger pairs and for dest-location
  triggered missiles.
- Suggested fix: gate the forwarded target on the triggered spell's `IsSpellRequireTarget` (only
  pass `target` when the trigger has a unit-target effect, else pass the caster / let it
  self-resolve), and forward a dest location when the trigger carries `TARGET_FLAG_DEST_LOCATION`.
- Status 2026-08-02: PARTIALLY LANDED, and part (a) is largely already parity — the finding's framing
  is misleading and is corrected here.
  Parts (b) and (c) are DONE. (c) was a **reachable live bug**: 6608 "Dropped Weapon" is triggered by
  6607/25852 Lash and 25425 Shockwave, and `is_spell_require_target(6608)` is false (its implicit
  target A is 1, `TARGET_UNIT_CASTER`), so the port cast the disarm **on the mob itself** instead of on
  the player. 11 creature templates cast it — Lashtail Raptor, Highland Lashtail, Thrashtail Basilisk,
  Strider Clutchmother, Sunscale Lashtail, Deviate Stinglash, Bloodfen Lashtail, Scorpid Tail Lasher,
  Bloodpetal Lasher, Avatar of Hakkar, Dredge Crusher. Pinned by
  `a_triggered_cast_honours_the_lash_and_minion_position_exceptions`, seen RED.
  Part (a) — the triage claim that `execute_cast` "has no dest parameter at all" is true but
  misleading: the destination is not a parameter in this port, it is `sim.cast.dests`, keyed BY CASTER
  and held open for the whole scope of the outer `execute_cast` (`cast_state.rs:861-874`, `:908-921`).
  A nested trigger cast by the same caster therefore ALREADY inherits the parent's dest, which is the
  first half of `SpellEffects.cpp:1631-1636`, and the consumers already fall back to the target's
  position, covering most of the `else if (unitTarget)` half.
  **What genuinely blocks closure** is the GATE: upstream keys the whole block on
  `spellInfo->Targets & TARGET_FLAG_DEST_LOCATION` (0x00000040), and the port's `SpellTemplate` does
  not carry the `Targets` mask at all. The `vanilla.spell_template.targets` column EXISTS in the live
  DB but is never loaded. Closing this needs a field plus loader change in
  `crates/world-core/src/spells.rs` (and a regenerated `.sqlx` entry), which was outside the dispatch
  that got this far.
- Resolution: FIXED — the blocker is gone. `SpellTemplate` gained `targets: u32` plus
  `spells::TARGET_FLAG_DEST_LOCATION` (`SpellTargetDefines.h:101` = 0x40, by number), and the column
  was appended to the `spell_template` query and loader. The trigger arm computes `wants_dest` and
  forwards parent dest -> struck-unit position -> nothing, keyed on `trigger_caster` so the Lash 6608
  recast is right, and RESTORES the caster's prior dest after the nested cast.
  `.sqlx` hand-authored (one column appended, ordinal 121); `cargo sqlx prepare` not run.
  RED: `a TARGET_FLAG_DEST_LOCATION trigger anchors on the struck unit, not on its caster /
  left: Some(0.0) / right: Some(30.0)`.
- Two things deliberately NOT done. `TRIGGER_MISSILE` shares the merged arm, but upstream's
  `EffectTriggerMissileSpell` prefers the unitTarget's position over the parent dest and forwards the
  unit target whenever `!DEST_LOCATION` **ignoring `IsSpellRequireTarget`** — the merged arm applies the
  TRIGGER_SPELL rules to both. Filed as a new residue rather than silently widened.
  And upstream's no-flag case leaves `m_targets.m_destPos` at (0,0,0), which `EffectPersistentAA` would
  use literally; unreachable with real data (every persistent-AA row carries 0x40), so the port keeps
  its target-position fallback — recorded, not replicated.
- Resolution: not replicated and not filed. Every persistent area-aura row carries a destination
  target, so upstream never reaches its `(0,0,0)` origin with real data; the port's target-position
  fallback is only a defensive default. No UPSTREAM_BUGS entry.

## F4: `TRIGGER_MISSILE` shares the `TRIGGER_SPELL` arm, but upstream's rules differ [severity: minor]
Filed 2026-08-02 while fixing `#F3`. Deliberately not folded in — it is a different upstream function
with different rules, and widening the merged arm silently would have been the easy wrong move.
- C++: `Spell::EffectTriggerMissileSpell` prefers the **unitTarget's** position over the parent's dest,
  and forwards the unit target whenever `!TARGET_FLAG_DEST_LOCATION` **ignoring `IsSpellRequireTarget`**
  — both differ from `EffectTriggerSpell`, which `#F3` just ported faithfully.
- Rust: `TRIGGER_MISSILE` is dispatched through the same merged arm, so it now gets the TRIGGER_SPELL
  rules.
- Difference: a triggered missile can anchor on the parent's dest where upstream anchors on the struck
  unit, and can be denied a unit target that upstream forwards regardless.
- Reachability: not measured. Needs a count of effect-`TRIGGER_MISSILE` spells whose `Targets` lacks
  0x40 or whose trigger fails `IsSpellRequireTarget`.
- Suggested fix: split the arm, or branch inside it on the effect id.
- Owner slice: `crates/world-core/src/world.rs`.

- Status 2026-08-02: **the arm is split, and the reachability is measured.**
  `apply_world_effects`'s `TRIGGER_SPELL | TRIGGER_MISSILE` arm now branches on the effect id
  (crates/world-core/src/world.rs). The `TRIGGER_MISSILE` branch ports
  `Spell::EffectTriggerMissileSpell` in its own right: the caster is always the parent's caster (no
  `case 6608` Lash recast), the struck unit is forwarded whenever the trigger does NOT carry
  `TARGET_FLAG_DEST_LOCATION` — with no `IsSpellRequireTarget` test and no
  `TARGET_LOCATION_UNIT_MINION_POSITION` exception — and when it DOES carry it, the destination is
  the STRUCK UNIT's own position, never the parent's chosen ground point (`m_targets` is not read by
  that handler at all).
  Two reference arms have no counterpart and are recorded in the code rather than faked: the
  `gameObjTarget` arm and the "no `unitTarget` at all → forward `m_targets.m_destPos` unless the
  parent's `EffectImplicitTargetA[0]` is `TARGET_LOCATION_CASTER_DEST` (18)". This port runs the
  world effects once per unit that was actually hit, so `unitTarget` is non-null by construction
  there.
- **Reachability, measured against `vanilla.spell_template` on 2026-08-02.** The whole shipped
  dataset contains **2** effect-`TRIGGER_MISSILE` effects: spell 30169 "Massive Mortar" (slot 2) and
  31364 "Spice Mortar" (slot 2), both triggering 31362 "Explode the Spice".
  - triggers whose `Targets` lacks `TARGET_FLAG_DEST_LOCATION` (0x40): **2 of 2** (31362's `Targets`
    is 0), so the dest-anchor divergence is 0-reachable — the dest arm never runs.
  - triggers failing `IsSpellRequireTarget`: **0 of 2** (31362's `EffectImplicitTargetA[0]` is 25 =
    `TARGET_UNIT`), so the "forwards a unit target upstream denies" divergence is 0-reachable too.
  - parents whose effect target A is `TARGET_LOCATION_UNIT_MINION_POSITION` (32): **0 of 2** (30169
    has 25, 31364 has 8).
  The only live difference against shipped data is therefore the unmodelled no-`unitTarget` branch.
  The split is landed anyway — the effect is a distinct upstream function and running it through the
  other one's rules is a latent bug against any content that adds a `TRIGGER_MISSILE` row.
  Note the `IsSpellRequireTarget` half has NO observable, here or upstream: the predicate's target
  set is exactly the set of implicit targets that READ the explicit unit target, so forwarding one to
  a spell that fails it changes only the cast's target mask.
- Test: `world::tests::a_trigger_missile_anchors_on_the_struck_unit_and_forwards_it_unconditionally`
  pins the two observable differences (dest anchored on the struck unit against a parent dest 500 yd
  away; the struck unit forwarded from an effect whose own implicit target A is the minion position,
  which `EffectTriggerSpell` answers by forwarding nothing).
  RED, verbatim, with the branch forced back into the shared `TRIGGER_SPELL` rules:
  ```
  thread 'world::tests::a_trigger_missile_anchors_on_the_struck_unit_and_forwards_it_unconditionally'
  panicked at crates/world-core/src/world.rs:74142:9:
  assertion `left == right` failed: a missile trigger anchors on the struck unit, never on the
  parent's chosen dest
    left: Some(500.0)
   right: Some(30.0)
  ```
  GREEN with the split in place.
- Resolution: FIXED — the arm is split, since `EffectTriggerMissileSpell` is a distinct upstream
  function with distinct rules.
- Reachability MEASURED, and it is zero on both counts: exactly **2** effect-`TRIGGER_MISSILE` effects
  exist in all of vanilla (30169 "Massive Mortar" and 31364 "Spice Mortar", both triggering 31362).
  Of those, 2/2 lack `TARGET_FLAG_DEST_LOCATION` on the trigger — so the dest-anchor divergence is
  0-reachable — and 0/2 fail `IsSpellRequireTarget`, so that divergence is 0-reachable too. Neither has
  parent target A = `MINION_POSITION`.
  Split landed regardless: reachability sets priority, never existence. Also found while measuring —
  the `IsSpellRequireTarget` half has no observable HERE OR UPSTREAM, because the predicate's target set
  is exactly the implicit targets that read the explicit unit target.
  RED: `left: Some(500.0) / right: Some(30.0)`.

# Acknowledged divergences
- Triggered-cast flags: cost=0, no cast bar, no `SMSG_CAST_RESULT` forged, `SendSpellGo` gated on
  `is_need_send_to_client(spell, triggered)` with the hidden-combat-log flag — faithful to
  `TRIGGERED_OLD_TRIGGERED` (world.rs:16767-16802; tests
  `triggered_cast_visibility_follows_visual_speed_and_channel`,
  `triggered_cast_go_hides_the_combat_log`). GCD/cast-time are imposed at the cast-request
  validation layer, which the triggered path bypasses entirely — correct.
- `EffectScriptEffect` (77) tail routes to `start_dbscript(Spell, …)` then warns — faithful to the
  C++ `ScriptsStart(SCRIPT_TYPE_SPELL, …)` tail; the extra warn-on-no-DB-script is observably benign
  (C++ silently does nothing).
- Idiom translations checked and fine: manager→service (`script_services.registry`), GUID u64 →
  `ObjectGuid`, the recursion guard `trigger != spell.id`, the one-shot `dummy_skips_logged` /
  `log_unported_effect` de-dup. `dispatch_spell_effect` centering the `ScriptCtx` on `target`
  mirrors `SpellScript::OnEffectExecute`.

# Deferred (tracked)
None in this slice. KNOWN scopes the audit to the generic trigger machinery and notes spell-specific
dummy/script cases live in the native `SpellScript` arm (crates/content); those are out of slice and
not findings. (F1/F2 are NOT on KNOWN's "Missing — owners" list, which is why they are reported as
untracked gaps rather than deferred.)

# Ledger & tag discrepancies
- SLICE/dispatch text references `EffectTriggerSpellWithValue` and effect id 152
  (`SPELL_EFFECT_TRIGGER_MISSILE` = 152). In Classic 1.12 these do not exist: SpellEffectDefines.h
  has DUMMY=3, TRIGGER_MISSILE=32, TRIGGER_SPELL=64, SCRIPT_EFFECT=77, and there is no generic
  with-value trigger effect. The Rust constants (world.rs:15514-15515, spells.rs:132-134) use the
  correct Classic values. The dispatch brief carried WotLK-era ids; no code defect.
- F1 (effect 32) and F2 (dummy DB-script tail) are implemented-surface gaps not recorded in
  M4I_AUDIT.md or UPSTREAM_SYNC.md's spells row; the ledger's "every effect the ≤12 set exercises is
  implemented or no-op'd with a recorded reason" claim holds for the ≤12 set but these two generic
  paths have no recorded reason.

# Out of scope
- Per-spell dummy/script arms handled by native `SpellScript` in crates/content (Judgement 20271,
  Life Tap 1454, Tame Beast 13535, Dismiss Pet 2641) — verified present at the dispatch sites but
  their internals are not part of the generic-machinery audit.
- `EffectFeedPet`'s `CastCustomSpell(... benefit ...)` (SpellEffects.cpp:4720) — a spell-specific
  with-value cast, not generic trigger machinery.

# Coverage
- C++ symbols in slice: 4 (EffectTriggerSpell, EffectTriggerMissileSpell, EffectScriptEffect,
  EffectDummy dispatch tail) + the non-existent EffectTriggerSpellWithValue. Mapped via code:
  TRIGGER_SPELL (world.rs:15587), SCRIPT_EFFECT (world.rs:15661→script_effect:15910), DUMMY
  (world.rs:15643→dummy_effect:15751). Missing executor: TRIGGER_MISSILE (32). N/A: with-value.
- Delegated (wow_srp/gtker): none — trigger/script dispatch is hand-written world-core logic.
- Tests run: `cargo test -p world-core` → 360 passed, 0 failed, 8 ignored. Relevant:
  triggered_cast_visibility_follows_visual_speed_and_channel,
  triggered_cast_go_hides_the_combat_log, proc_trigger_aura_carries_its_trigger_spell — all pass.
  No test exercises TRIGGER_MISSILE or the dummy→DB-script fallthrough (consistent with F1/F2).
