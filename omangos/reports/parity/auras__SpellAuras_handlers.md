---
area: auras (non-periodic aura modifier handlers)
slice: SpellAuras.cpp — HandleAura* MODIFIER handlers (excl. periodic ticks): ModStat, ModDamageDone/Taken, ModResistance/Exclusive, ModBaseResistance, ModIncreaseHealth/Energy, ModTotalThreat, ModStealth, ModShapeshift/Transform, ModIncrease/DecreaseSpeed, ModState/School/MechanicImmunity, the CC flags (Silence/Pacify/Root/Stun/Fear/Confuse), ModCrit/HitChance/Haste, ModSpellDamagePercentFromStat
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F5 all closed — F3 REFUTED, the rest resolved; F1 re-verified against HEAD and the live DB 2026-08-03)
checked: 2026-06-14
---

# Summary
HEAD matches BASELINE. The implemented surface the M4.i audit claims for the ≤level-12
content tier is largely faithful: MOD_STAT (29) with the −2 all-stats sentinel, MOD_RESISTANCE
(22) and its percent kin (101) via the masked sum, MOD_ATTACK_POWER (99), the flat/percent
stat recompute and the stamina/intellect→vitals derive, MOD_DAMAGE_DONE/TAKEN (13/14) folded
into the spell-damage path by school mask, the shapeshift form byte, the creature TRANSFORM
display swap, MOD_STEALTH (16) creep flag + visibility re-derive, the run-speed re-derive for
INCREASE/DECREASE_SPEED (31/33), the SCHOOL_IMMUNITY (39) damage gate, the haste swing-timer
(9/138), and the CC-flag word + root packet for STUN/ROOT/SILENCE/PACIFY/CONFUSE/FEAR. The
silence/pacify cast gates correctly key off PreventionType, not damage. One genuine behavioral
divergence: MOD_TOTAL_THREAT (103) is modelled as an additive percent on newly-generated
threat, but upstream it is a temporary *flat fadeout reduction* applied across all of the
holder's existing threat references — a different mechanic (low ≤12 reachability, n=1). A
cluster of handlers the slice names but which have **no ≤12 spell in the audit table** —
MOD_CRIT_PERCENT (52), MOD_HIT_CHANCE (54), MOD_INCREASE_HEALTH (34), MOD_INCREASE_ENERGY
(35), MOD_SPELL_DAMAGE_OF_STAT_PERCENT (174) — are unread; these are EXPECTED-MISSING for the
audited tier, not findings. Several apply-time side effects of the immunity/stun handlers
(UNIT_FLAG_IMMUNE, on-apply negative-aura purge, AURA_STATE_FROZEN, swim/run-back speed) are
latent at ≤12 and recorded as ledger notes.

Update 2026-08-01: F3 (INTERRUPT_REGEN 94's combat arm, filed by triage against druid Enrage 5229)
was re-verified line by line in CPP_ROOT and **refuted** — `m_dummyCombatState` has no reader in the
classic tree, Enrage arms neither a combat timer nor forced combat, and the flag it raises is
cleared by `CombatManager::Update` inside the same `Unit::Update` before the map flushes its update
block, so it never reaches the client. The suggested `force_combat_for_aura(5229)` would have pinned
125 live druids in combat for 10 s. The residual engine-model gap the re-read exposed (no
hostile-ref-empty combat exit, and no `AttackStop` on combat exit) is filed as F4.

# Findings

## F1: MOD_TOTAL_THREAT (103) modelled as a generated-threat percent, not a flat fadeout [severity: major] [reachability: low — audit lists n=1 at ≤12]
- C++: SpellAuras.cpp:2841 `HandleAuraModTotalThreat` → HostileRefManager.cpp:82
  `threatTemporaryFade`. On apply it walks every existing `HostileReference` for the holder and
  sets a per-reference fadeout reduction of `max(-curThreat, m_amount)`; on remove it resets it.
  It is a one-shot, flat, temporary reduction of *already-accrued* threat (and gated on the
  holder being a player whose caster is alive).
- Rust: crates/world-core/src/world.rs:20171,20183 — `add_threat` treats kind 103 as an additive
  percentage, summed with the genuine percent kind MOD_THREAT (10) and applied to each *new*
  threat event: `amount * (100 + pct).max(0) / 100`.
- Difference: a 103 aura whose amount is, say, −280 (a flat threat drop) is interpreted in Rust
  as −280% on every subsequent threat tick (clamped to 0 → the holder generates *no* threat
  while active), and existing threat is untouched; upstream instead subtracts a flat 280 from
  the holder's current threat on every mob and otherwise leaves generation at 100%. Observable:
  wrong threat ordering after the aura applies/expires for the one ≤12 spell that carries 103.
- Suggested fix: split kind 103 out of `add_threat`; on aura apply/remove, walk the holder's
  threat references and add/undo a flat `m_amount` fadeout (clamped at `-curThreat`), mirroring
  `threatTemporaryFade`. Keep MOD_THREAT (10) as the only percent term.
- Resolution: kind 103 was summed with `MOD_THREAT` as an additive percent on newly generated threat. `threat_state::add_threat` (`crates/world-core/src/world/threat_state.rs`) now reads ONLY `MOD_THREAT` (10) for generation — with the comment stating that 103 is not a generation modifier — and the new `threat_temporary_fade` in the same module applies the flat one-shot fade across the holder's existing references: `(-*threat).max(amount)` per creature, the exact reduction remembered in `ThreatState::fade` and added back on remove. That is `HostileRefManager::threatTemporaryFade` -> `HostileReference::setFadeoutThreatReduction` (`addThreat(value)`) / `resetFadeoutThreatReduction` (`addThreat(-value)`), read out of `ThreatManager.cpp:693-702`. It is dispatched from the `auras::AURA_MOD_TOTAL_THREAT if holder.is_player()` arm of `aura_side_effects` (`crates/world-core/src/world.rs`), mirroring the handler's `GetTypeId() != TYPEID_PLAYER` refusal; aura id 103 confirmed by number against `SpellAuraDefines.h:238`. Live DB 2026-08-03 corrects the audit's n=1 reachability: 10 spells carry aura 103, six of them the priest Fade ranks (586 at `spelllevel` 8, 9578, 9579, 9592, 10941, 10942), known by 299 of 21,813 characters — a core levelling ability, so this ordered work rather than deferring it.

## F2: SCHOOL_IMMUNITY (39) apply-time side effects not modelled [severity: minor] [reachability: latent — ≤12 school-immunity spells are level 30+ in practice]
- C++: SpellAuras.cpp:2992 `HandleAuraModSchoolImmunity` — besides the damage gate it (a) sets
  UNIT_FLAG_IMMUNE on apply / clears it when the last school-immunity aura leaves, (b) for a
  positive immunity with SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT, removes all negative auras whose
  school is in the mask, (c) on MECHANIC_BANISH toggles UNIT_STAT_ISOLATED, (d) suppresses
  hostile refs.
- Rust: crates/world-core/src/world.rs:28983 `school_immune` reads the kind-39 modifier only at
  damage time (world.rs:13627, :18633). None of (a)–(d) is performed on apply/remove.
- Difference: a school-immunity buff mitigates the named school's damage (the claimed "★ damage
  gate"), but the client never sees UNIT_FLAG_IMMUNE, and a negative aura of that school is not
  stripped on apply. No ≤12 spell exercises (a)–(d); latent.
- Suggested fix: when applying/removing a kind-39 aura, set/clear UNIT_FLAG_IMMUNE (refresh_cc_state
  already owns the flag word) and, for purging immunities, drop negative auras whose school
  intersects the mask. Defer banish/isolation with the rest of M7.
- Resolution: FIXED for (b) and (c); (a) the `UNIT_FLAG_IMMUNE` half was already correct and was left
  untouched, as verified earlier.
  `SpellAuras.cpp:2992-3043` runs the flag-aura purge, then a SECOND and distinct purge (`:3002-3024`)
  — positive plus `IMMUNITY_PURGES_EFFECT` only — then the `MECHANIC_BANISH` (`SharedDefines.h:371` =
  18, by number) `UNIT_STAT_ISOLATED` toggle.
  (b) the school-mask sweep with all four upstream conditions (`GetSpellSchoolMask & mask`,
  `!SPELL_ATTR_NO_IMMUNITIES` = 0x20000000, `!IsPositive()`, `id != self`), placed after the first purge.
  RED: `left: [80001,80002,80003,80004,80005] / right: [80002,80003,80004,80005]`.
  (c) `AuraState.isolated` gating both `APPLY_AREA_AURA_PARTY` and `_PET` recipient collection.
  RED: `UNIT_STAT_ISOLATED stops the area aura reaching anyone else`.
- Suspected upstream bug, replicated and documented: the isolation is a RAW BIT, not a refcount, so a
  second banish expiring clears it while the first still holds.
- `AreaAura::Update:597`'s per-tick "caster went isolated -> drop the copy" arm is unreachable in this
  port, since area auras are collected once at cast — an already-documented faithful-lite translation.
  Noted rather than faked.
- Resolution: the raw-bit isolation is no longer replicated. Isolation is cleared only when no
  banish school-immunity aura is left, so the first of two banishes to end no longer frees the unit.
  Upstream bug filed as U141 in `docs/porting/UPSTREAM_BUGS.md`; fixed in 497e445a.

## F3: HandleInterruptRegen's forced-combat arm is ported for Bloodrage but not Enrage (5229) [severity: minor] [reachability: 125 characters] [VERDICT: REFUTED — the arm is self-reverting upstream; the suggested fix would be a regression]
- C++ (as filed): `Aura::HandleInterruptRegen` (Spells/SpellAuras.cpp:5109-5118) is spell-id-gated
  `if (GetSpellProto()->Id != 5229 && GetSpellProto()->Id != 29131) return;` then
  `GetTarget()->SetInDummyCombatState(apply)`; `Unit::SetInDummyCombatState`
  (Entities/Unit.cpp:8173-8182) sets `m_dummyCombatState` and calls `SetInCombatState(false)` on
  apply. Verified verbatim in CPP_ROOT.
- C++ (what the filing missed, re-read for this dispatch):
  1. `m_dummyCombatState` is **write-only in the whole classic tree** — `grep -rn
     "dummyCombatState\|DummyCombatState" .` returns only Unit.h:1634/2634 (decl/field),
     Unit.cpp:425/8173/8177/8181 (ctor + the two writes) and SpellAuras.cpp:5117 (the call). No
     reader. It cannot hold combat.
  2. `Unit::SetInCombatState(false, nullptr)` on a **player** arms **no** combat timer: the
     `if (PvP || creatureNotInCombat) GetCombatManager().TriggerCombatTimer(PvP)` gate
     (Unit.cpp:8193-8195) is false on both arms for a player (PvP=false, `creatureNotInCombat`
     needs `TYPEID_UNIT`). It sets `UNIT_FLAG_IN_COMBAT`, interrupts delayed non-combat casts, and
     calls `GetCombatManager().OnCombatStart()`, which sets `m_combatTick = COMBAT_MANAGER_TICK`
     (Combat/CombatManager.cpp:179-182) — i.e. the *next* `Update` runs the exit check.
  3. **Forced combat is Bloodrage-only.** `grep -rn "SetForcedCombat" src/` → CombatManager.h:61
     (the setter) and ClassScripts/Warrior.cpp:47 (`Bloodrage::OnApply`). Enrage never reaches it.
  4. So `CombatManager::Update` (CombatManager.cpp:74-105), reached later in the **same**
     `Unit::Update` (Unit.cpp:535) that the world tick runs after `World::UpdateSessions`
     (World.cpp:1729 before World.cpp:1746 `sMapMgr.Update`), finds `!m_combatTimer &&
     !m_forcedCombat`, `!HasMaster()`, `UNIT_FLAG_PLAYER_CONTROLLED`, and
     `getHostileRefManager().getSize() == 0` → `HandleExitCombat(false, true)` (Unit.cpp:8340) →
     `CombatStop(false, false)` (Unit.cpp:6616-6637) → `ClearInCombat()`. The flag is set and
     cleared inside one tick, before `Map::SendObjectUpdates` (Maps/Map.cpp:1119) builds the tick's
     update block from the *current* field values (Object.cpp:253-262) — the client never sees it.
  5. The rage-decay hold the aura exists for is the separate `HasAuraType(SPELL_AURA_INTERRUPT_REGEN)`
     test in `Player::RegenerateAll` (Entities/Player.cpp:2312-2314) — already ported.
- Rust: confirmed the port binds nothing to 5229 (RED transcript below). `force_combat_for_aura`
  (world.rs:57727) arms `player_combat_until` to the aura's **full remaining duration** — the right
  model for Bloodrage's `SetForcedCombat(true)`, the wrong one for Enrage.
- Difference: **none observable.** The filing's "upstream flags him in combat for the buff" is
  wrong: upstream flags him for less than one map tick and the flag never reaches the wire. Applying
  the suggested fix would pin a druid in combat for Enrage's full 10 s (spell_template durationindex
  1), blocking eat/drink/mount/regen for 125 live characters — a new divergence, not a fix.
- Oracle checks (live DB, schema `vanilla`): `spell_template` — 5229 Enrage carries aura 94 on
  effect 3 (a1=24, a3=94, spellfamilyname=7), 29131 Bloodrage on effect 2, 17057 Furor and 27795
  Spirit of Redemption carry 94 but are outside upstream's id gate; those are the only four rows
  with aura 94. `spell_scripts` — the only class-script row among {5229, 18562, 29131} is
  `29131 → spell_bloodrage`; upstream `sql/scriptdev2/spell.sql` likewise has **no 5229 row**
  (it names 18562 swiftmend, 8936/8938/8939/8940/8941/9750/9856/9857/9858 regrowth,
  1178/3025/9635/24905 form-scaling — all four lists match `druid::register` exactly). No NPC casts
  Enrage: zero rows in `creature_spell_list` for 5229/29131 and zero `creature_ai_scripts` rows
  with 5229 as an action param, so the creature arm of `SetInCombatState` (which *would* arm
  `GetPursuit()`) is unreachable.
- Suspected upstream bug: because that same-tick exit runs `CombatStop` → `AttackStop(true, …)`, a
  druid who has an auto-attack target selected but no hostile reference yet (pre-pull, first swing
  still pending) has his auto-attack cancelled by pressing Enrage. Recorded, not replicated — see F4.
- Resolution: not replicated, no code change. The port binds nothing to Enrage (pinned by
  `enrage_carries_no_forced_combat_script`), so pressing it never enters combat and F4's
  `combat_exit_check` never fires for it; the swing survives. Upstream bug filed in
  `docs/porting/UPSTREAM_BUGS.md` (Enrage cancels a pending auto-attack).
- Resolution: REFUTED, no behavioral change. `crates/content/src/spells/druid.rs:164-178` now
  documents why Enrage binds nothing (the upstream trace above, tagged
  `upstream: classic/src/game/Spells/SpellAuras.cpp \`Aura::HandleInterruptRegen\``) and
  `crates/content/src/spells/druid.rs:214-229` (`enrage_carries_no_forced_combat_script`) pins it
  with a regression guard so the "fix" is not re-applied by a later dispatch. Also re-verified while
  in the file: `druid::register`'s three bindings match upstream `sql/scriptdev2/spell.sql:386-402`
  id for id, and the Swiftmend bonus doc at druid.rs:20-23 now states the C++ rule exactly (per-tick
  heal × the spell's **full** `GetSpellDuration / EffectAmplitude` tick count, not the remaining
  ticks — `swiftmend_consumed_aura`, world.rs:5408-5453, already computes it that way).
  - RED (the finding's own assertion, `registry.aura_script(5229).is_some()`, against unfixed code —
    proves the port state the filing describes):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p content -E 'test(druid)'
            PASS [   0.004s] (3/4) content spells::druid::tests::no_predatory_strikes_talent_adds_nothing
            FAIL [   0.004s] (4/4) content spells::druid::tests::enrage_binds_a_forced_combat_aura_script
      stderr ───
        thread 'spells::druid::tests::enrage_binds_a_forced_combat_aura_script' panicked at
        crates/content/src/spells/druid.rs:201:9:
        assertion failed: registry.aura_script(5229).is_some()
         Summary [   0.006s] 4 tests run: 3 passed, 1 failed, 514 skipped
    error: test run failed
    ```
  - GREEN (the guard that pins the refuted behavior, plus the full crate):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p content -E 'test(druid)'
            PASS [   0.003s] (1/4) content spells::druid::tests::predatory_strikes_adds_level_scaled_percent_of_the_best_rank
            PASS [   0.003s] (2/4) content spells::druid::tests::predatory_strikes_prefers_the_highest_learned_rank
            PASS [   0.003s] (3/4) content spells::druid::tests::no_predatory_strikes_talent_adds_nothing
            PASS [   0.003s] (4/4) content spells::druid::tests::enrage_carries_no_forced_combat_script
         Summary [   0.004s] 4 tests run: 4 passed, 514 skipped

    $ SQLX_OFFLINE=true cargo nextest run -p content
         Summary [   0.156s] 518 tests run: 518 passed, 0 skipped

    $ SQLX_OFFLINE=true cargo clippy -p content --all-targets -- -D warnings
        Finished `dev` profile [unoptimized + debuginfo] target(s) in 23.31s
    ```

## F4: no hostile-ref-empty combat exit for players — an aura-forced combat state is never dropped, and combat exit never stops the player's swing [severity: minor] [reachability: the Enrage/Bloodrage combat arms; currently unreachable in the port] [owner slice: combat__Unit_target_selection]
- C++: `CombatManager::Update` (Combat/CombatManager.cpp:74-105) — every `COMBAT_MANAGER_TICK`
  (1200 ms, preloaded to a full tick by `OnCombatStart`) a combat-flagged, player-controlled owner
  with a lapsed `m_combatTimer`, `m_forcedCombat == false`, no master and
  `getHostileRefManager().getSize() == 0` is passed to `Unit::HandleExitCombat(false, IsPlayer())`
  (Unit.cpp:8340-8357) → `CombatStop(false, false)` (Unit.cpp:6616-6637), which does
  `AttackStop(true, false, false)`, `RemoveAllAttackers()`, `DeleteThreatList()`,
  `StopCombatTimer()` and `ClearInCombat()`. Combat entered without anyone holding a hostile
  reference is therefore self-reverting *and* cancels the player's melee auto-attack.
- Rust: `MapState::player_in_combat` (crates/world-core/src/world.rs:27516) derives a player's
  combat purely from `melee.state` membership plus the `player_combat_until` deadline;
  `refresh_combat_flag` (world.rs:27540) only writes `UNIT_FLAG_IN_COMBAT` from that predicate.
  There is no hostile-reference notion, no periodic "flagged but nobody is on me → exit" check, and
  no `AttackStop` on combat exit.
- Difference: a player put into combat by an aura arm rather than by an attacker stays in combat for
  the whole armed window in the port; upstream drops him at the next combat tick unless
  `SetForcedCombat` is on. `force_combat_for_aura` (world.rs:57727) happens to be armed only from
  Bloodrage, whose upstream script *does* set forced combat, so today the two agree — the divergence
  is latent and becomes live the moment any other spell arms combat without forced combat. The
  auto-attack cancel (upstream's `AttackStop` on exit) is unreplicated in every case.
- Suggested fix: model the hostile-reference emptiness test in the player combat predicate (a player
  flagged in combat with no attacker and no live timer exits combat) and route that exit through the
  existing `end_attack`, so `CombatStop`'s `AttackStop` arm is honoured. Lands in
  crates/world-core/src/world.rs; belongs to the `combat__Unit_target_selection` slice, which already
  owns `SetInDummyCombatState`/`HandleExitCombat`/`CombatStop` in its coverage list.
- Resolution: FIXED, and the regression fence was honoured — **the EXIT only; the entry predicate is
  untouched.** Sibling `#F3` was REFUTED and reverted (`805c0307`) for widening the combat predicate.
  `combat_exit_check(player)` on the player regen beat, porting `CombatManager.cpp:88-101` ->
  `Unit::HandleExitCombat:8340` -> `CombatStop:6616`.
  Two upstream details shaped it: `HandleExitCombat(false, IsPlayer())` -> `CombatStop(false, !pvpCombat)`
  means `includingCombo = false`, so combo points survive; and the gate is "an entry EXISTS and has
  EXPIRED", not `player_in_combat`. The port flags combat from `melee.state` alone, so keying on that
  would have cancelled an auto-attack armed but never connected — which upstream excludes, because
  `Unit::Attack` never calls `SetInCombatState`. Pinned by a second test,
  `an_armed_but_never_engaged_auto_attack_is_not_cancelled_by_the_exit_check`.
  `holds_hostile_reference` is the port's spelling of `getHostileRefManager().getSize()` and is the LAST
  conjunct, so the scan only runs once the cheap gates pass.
  RED via mutation: `CombatStop's AttackStop arm must stop the melee swing on exit`.

## F5: the school-immunity flag push CLOBBERS a player's whole `UNIT_FIELD_FLAGS` word [severity: major] [reachability: 2,833 Stoneform + every Divine Shield / Ice Block / Blessing of Protection holder]

Filed 2026-08-02 by the P0 re-triage, while confirming F2's `UNIT_FLAG_IMMUNE` half had landed.
This is a **regression introduced by the fix**, not a pre-existing gap: it became wrong the moment
`Player` grew a real `unit_flags` word.

- C++: `Aura::HandleAuraModSchoolImmunity` reaches `Unit::SetFlag(UNIT_FIELD_FLAGS,
  UNIT_FLAG_IMMUNE)` / `RemoveFlag(...)` — a read-modify-write of ONE bit in the live word. Every
  other bit (`UNIT_FLAG_PLAYER_CONTROLLED` 0x8, `UNIT_FLAG_IN_COMBAT` 0x0008_0000, the PvP bits)
  survives untouched.
- Rust: `crates/world-core/src/world.rs:57781-57801`
  (`MapState::handle_school_immunity_side_effects`). The **creature** arm is correct — it does
  `creature.unit_flags |= UNIT_FLAG_IMMUNE` / `&= !UNIT_FLAG_IMMUNE` and pushes the resulting word.
  The **player** arm is not:
  ```rust
  // A player's flag word is derived (no persistent field): push only the immune bit set,
  // mirroring the reference's single-bit SetFlag/RemoveFlag on UNIT_FIELD_FLAGS.
  Some(Entity::Player(_)) => {
      if apply { UNIT_FLAG_IMMUNE } else { 0 }
  }
  ```
  It then `raw::values_update(holder, &[(UNIT_FIELD_FLAGS, flags)])`s that bare constant to every
  nearby observer.
- The comment's premise is stale. `Player::unit_flags` **is** a persistent field
  (`crates/world-core/src/entities.rs:206-209`, doc: *"always carries `UNIT_FLAG_PLAYER_CONTROLLED`;
  gains/loses `UNIT_FLAG_IN_COMBAT` and other runtime bits"*), it rides the create block
  (`crates/world-core/src/update/player_create.rs:370` `.set_unit_flags(...)`), and two other sites
  already read-modify-write it: `refresh_combat_flag` (`world.rs:28250`) and the PvP flag path
  (`world.rs:39949`).
- Difference: bubbling a paladin (or Ice Blocking, or using Stoneform) tells every observer the
  player's `UNIT_FIELD_FLAGS` is `0x8000_0000` — dropping `UNIT_FLAG_PLAYER_CONTROLLED` and any
  `UNIT_FLAG_IN_COMBAT` the combat-flag work had just set. Dropping the immunity pushes `0`, which
  clears the immune bit *and* everything else, until the next unrelated writer happens to repair the
  word. The server-side `player.unit_flags` is never updated either, so the create block and the
  live pushes disagree.
- Suggested fix: give the player arm the same read-modify-write the creature arm has —
  `player.unit_flags |= / &= !UNIT_FLAG_IMMUNE`, then push `player.unit_flags` — and delete the
  stale "no persistent field" comment. One arm, same file.
- Resolution: FIXED, and **the same bug was sitting in a second handler**: `handle_disarm_side_effects`
  (`world.rs`, `SPELL_AURA_MOD_DISARM`) carried a byte-for-byte copy of the player arm, with the same
  stale "a player's flag word is derived" comment — so a disarmed player was told its whole
  `UNIT_FIELD_FLAGS` was `0x0020_0000` and, on removal, `0`. `rg UNIT_FIELD_FLAGS` over
  `crates/world-core/src/world*` found no third instance.
  Rather than repair two arms, both handlers now delegate to the read-modify-write the file **already
  had**: `MapState::set_unit_flag_bit` (crates/world-core/src/world.rs:39969), which takes
  `&mut creature.unit_flags` / `&mut player.unit_flags` uniformly and was already the spelling used by
  the PvP flag, the charm/possess flags, `UNIT_FLAG_SKINNABLE`, and the battleground control-lost
  bits (14 call sites). So this pass added **no** new spelling — it deleted two. Its arithmetic is now
  the pure `unit_flag_word(current, bit, apply)` (world.rs:480), which is what the test pins.
  - crates/world-core/src/world.rs:57903 (`handle_school_immunity_side_effects` →
    `self.set_unit_flag_bit(holder, UNIT_FLAG_IMMUNE, apply)`)
  - crates/world-core/src/world.rs:57927 (`handle_disarm_side_effects` →
    `self.set_unit_flag_bit(holder, UNIT_FLAG_DISARMED, apply)`)
  - crates/world-core/src/world.rs:34868 (`creature_unit_flag`, the creature-only script narrowing,
    also delegates now instead of keeping its own copy — same behaviour, one implementation)
  Constants re-read from `Unit.h`'s `UnitFlags` rather than trusted: `UNIT_FLAG_PLAYER_CONTROLLED
  0x00000008`, `UNIT_FLAG_IN_COMBAT 0x00080000`, `UNIT_FLAG_DISARMED 0x00200000`, `UNIT_FLAG_IMMUNE
  0x80000000` — all four as the finding states.
  - RED (against a pristine `git archive HEAD` tree carrying only the new test):
    ```
    error[E0425]: cannot find function `unit_flag_word` in this scope
         --> crates/world-core/src/world.rs:65131:26
    ```
    — HEAD has no shared spelling of the flag word for the aura handlers to reach for, which is the
    whole of the regression: each handler open-coded its own, and the player arm of both open-codings
    was wrong.
  - GREEN: `PASS [   0.003s] (1058/1228) world-core
    world::tests::a_single_flag_bit_never_clobbers_the_rest_of_the_word` — it pins a live word of
    `PLAYER_CONTROLLED | IN_COMBAT` surviving an immune bit going on **and** off, and asserts
    explicitly that the published word is neither the bare bit nor `0`. Package total 1228 passed
    (HEAD baseline 1223 + this pass's 5 new tests), 0 failed.
  - No harness for the handler wiring itself: `handle_school_immunity_side_effects` /
    `handle_disarm_side_effects` are `MapState` methods and `MapState` needs a live `PgPool`. The
    evidence that they route through the shared writer is the diff, not a test.


# Acknowledged divergences
- MOD_STAT (29) misc −1/−2 all-stats: `modifier_total` matches `m < 0` (auras.rs:492), faithful
  to `HandleAuraModStat`'s `m_miscvalue < 0`; the upstream `< -2 || > 4` validity warning is a
  log-and-return that never reaches a real ≤12 spell.
- MOD_RESISTANCE (22) / MOD_RESISTANCE_PCT (101) recompute via `modifier_total_masked`
  (world.rs:13971,13976), matching `HandleAuraModResistance`/`HandleModResistancePercent`'s
  `misc & (1<<i)` loop across schools.
- MOD_DAMAGE_DONE (13) / MOD_DAMAGE_TAKEN (14) read by school bit in the spell-damage path
  (world.rs:13303-13317, 13514-13525), matching the bitmask intent of `HandleModDamageDone`; the
  client-side PLAYER_FIELD_MOD_DAMAGE_DONE_* fields and weapon-dependent split are cosmetic and
  not claimed.
- TRANSFORM (56): creature display swap + restore (world.rs:26406 `transform_unit`); player
  morph waits on native-display tracking, as the M4I row notes ("Polymorph display swap +
  wander"). Faithful for the creature case; player-self transform is the documented gap.
- MOD_SHAPESHIFT (36): the form byte is written to UNIT_FIELD_BYTES_1 (world.rs:26240); the
  C++ display-id/power-type/stat boosts of `HandleShapeshiftBoosts` are higher-tier (druid forms
  are level 10+ and the boost table is class content), not part of the ≤12 claim.
- MOD_STEALTH (16): creep vis flag + PLAYER_FIELD_BYTES2 stealth bit + observer view re-derive
  + "another stealth aura still holds it" guard (world.rs:26264), matching `HandleModStealth`'s
  last-aura logic; the GM-invisibility (VISIBILITY_OFF) branch is N/A.
- INCREASE_SPEED (31) / DECREASE_SPEED (33): `refresh_run_speed` takes the strongest boost and
  the non-stacking minimum slow (world.rs:26555), matching `Unit::UpdateSpeed` for the
  non-mounted run speed.
- Silence/Pacify cast gates key off PreventionType (world.rs:12588-12597), faithful to
  `Spell::CheckCasterAuras` / `HandleAuraModSilence`'s `PreventionType == SILENCE` interrupt; the
  recently-fixed MOD_SILENCE (27) flag is present in `refresh_cc_state`.
- CONFUSE (5) / FEAR (7): creature targets wander/flee, player targets are rooted via the CC
  flag word (world.rs:26366-26371) — the documented ≤12 simplification ("full client confuse →
  #M7").
- Haste (MOD_ATTACKSPEED 9 / MOD_MELEE_HASTE 138) shortens the swing interval with the
  clamp(-50,200) bound (world.rs:29295), matching `ApplyAttackTimePercentMod`.
- HandleAuraModResistanceExclusive (143) and HandleModBaseResistance (83) are higher-tier and
  carry no ≤12 spell — EXPECTED-MISSING (note: the dispatch slice text mislabels BaseResistance
  as kind 234; SpellAuraDefines.h:218 has it at 83).
- Manager-singleton → owned `AuraBook`, GUID u64 → `ObjectGuid`, indexed fields via `crate::raw`
  are the prescribed idioms; behavior preserved.

# Deferred (tracked)
- MECHANIC_IMMUNITY (77): M4I_AUDIT marks it "◌-log until mechanics tagged"; `RemoveAurasAtMechanicImmunity`
  + IMMUNITY_MECHANIC gating wait on mechanic tagging. Not a finding.
- ADD_FLAT/PCT_MODIFIER (107/108) talents/spellmods — task #51 (M4.q).
- Area auras beyond self / full client confuse-fear — M7 (groups).

# Ledger & tag discrepancies
- M4I_AUDIT row "10/103 MOD_THREAT/TOTAL_THREAT … ★ threat multipliers" over-claims kind 103:
  103 is a flat threat fadeout, not a multiplier, and is implemented as a percent (F1). The row
  should split 103 out and describe it as a temporary flat fade.
- The dispatch slice names a handler "HandleModStateImmunityMask"; no such symbol exists. The
  upstream functions are `HandleAuraModStateImmunity` (kind MOD_STATE_IMMUNITY) and
  `HandleModMechanicImmunityMask` (147). Neither has a ≤12 spell; no Rust counterpart, which is
  consistent with the audit (state/effect immunity not listed).
- The dispatch slice / KNOWN list "crit/haste" as implemented. Haste (9/138) is implemented;
  there is **no crit aura (MOD_CRIT_PERCENT 52) in the ≤12 audit table**, so "crit" is not part
  of the implemented surface — `melee_side` (world.rs:28915) derives crit from agility only and
  reads no kind-52 modifier. This is correct for the tier but the KNOWN wording over-implies a
  crit-aura path exists.
- AURA_STATE_FROZEN: `HandleAuraModStun`/`HandleAuraModRoot` set it for frost spells
  (SpellAuras.cpp:2463,2738); the Rust CC path (world.rs:26341 `refresh_cc_state`) never sets the
  FROZEN aura-state bit. No ≤12 consumer (Shatter is level 30+); latent, recorded for when frost
  reactive talents land.
- `refresh_run_speed` (world.rs:26543) pushes only RUN speed; `HandleAuraModDecreaseSpeed`
  (SpellAuras.cpp:2907) also updates RUN_BACK and SWIM. Latent: a swim/walk-back slow is not
  reflected. Minor; no ≤12 spell depends on the swim slow being client-visible.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: HandleAuraModStat, HandleModDamageDone, HandleModDamage(Taken via the
  combat path), HandleAuraModResistance, HandleModResistancePercent, HandleAuraModResistanceExclusive,
  HandleModBaseResistance, HandleAuraModIncreaseHealth/Energy/HealthPercent, HandleAuraModTotalThreat,
  HandleModStealth, HandleAuraModShapeshift, HandleAuraTransform, HandleAuraModIncreaseSpeed,
  HandleAuraModDecreaseSpeed, HandleModMechanicImmunity, HandleAuraModStateImmunity,
  HandleAuraModSchoolImmunity, HandleAuraModSilence/Pacify(+AndSilence)/Root/Stun/Fear/Confuse,
  HandleAuraModCritPercent, HandleModHitChance, the haste handlers, HandleModSpellDamagePercentFromStat —
  all read in CPP_ROOT and matched against the tagged Rust counterparts in world.rs/auras.rs.
- Mapped (faithful for ≤12): 29, 22, 101, 99, 13/14, 56 (creature), 36 (form byte), 16, 31/33,
  39 (damage gate), 9/138, the CC flags 5/7/12/25/26/27, the silence/pacify cast gates.
- Findings: 103 (F1), 39 apply-time side effects (F2), 94 INTERRUPT_REGEN's combat arm (F3 —
  re-verified 2026-08-01 and REFUTED), the player combat-exit model it exposed (F4, new).
- EXPECTED-MISSING (no ≤12 spell in the audit table, not findings): 52 MOD_CRIT_PERCENT,
  54 MOD_HIT_CHANCE, 34 MOD_INCREASE_HEALTH, 35 MOD_INCREASE_ENERGY, 174 MOD_SPELL_DAMAGE_OF_STAT_PERCENT,
  143 MOD_RESISTANCE_EXCLUSIVE, 83 MOD_BASE_RESISTANCE, state/effect/mechanic-mask immunity.
- Constants verified against headers: aura kind numbers vs SpellAuraDefines.h (13/14/22/29/34/35/
  39/52/54/77/83/103/143/147/174), UNIT_FLAG bits vs the CC flag word, all confirmed.
- Delegated (wow_srp/gtker): none — aura modifier state is hand-rolled engine state; the only
  wire surface (field writes) goes through crate::raw, outside this slice.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib auras::` — 7 passed, 0 failed.
- Tests run (2026-08-01, F3 dispatch): `SQLX_OFFLINE=true cargo nextest run -p content` — 518
  passed, 0 failed; `SQLX_OFFLINE=true cargo clippy -p content --all-targets -- -D warnings` clean;
  `rustfmt --check crates/content/src/spells/druid.rs` clean.

(F3 was appended here as a fenced block by triage on 2026-08-01; it is now a first-class finding in
the Findings section above, re-verified against CPP_ROOT and refuted, with F4 filed for the residual
engine-model gap it exposed.)

---
