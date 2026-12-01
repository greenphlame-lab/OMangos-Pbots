---
area: game/Spells (effect 119 APPLY_AREA_AURA_PET, aura 92 PREVENTS_FLEEING, aura 91 MOD_DETECT_RANGE)
slice: spell effect 119 + auras 91/92 from commit 9688a328
cpp_root: ../mangos-classic/src
baseline: 9688a328
checked: 2026-06-25
status: FIXED (F1-F3 all resolved; re-verified by symbol against Unit.cpp `SetFleeing`/`GetAttackDistance` and SpellAuras.cpp `HandlePreventFleeing` 2026-08-03)
---

# Summary
All three auras are implemented and the wire/aura data was verified against
`data/dbc/Spell.dbc` (Spell.dbc 1.12 layout, 173 cols: Effect@61-63,
ImplicitTargetA@82-84, EffectApplyAuraName@91-93, BasePoints@76-78). The
`MOD_DETECT_RANGE` sign and the `PREVENTS_FLEEING` spell-fear gate are
faithful. Two real divergences exist on `PREVENTS_FLEEING`: the
low-health / assistance / panic flee path (`FLEE_FOR_ASSIST`, the `flee`
verb) does **not** consult the aura, even though upstream blocks it in
`Unit::SetFleeing`; and applying the aura to an already-fleeing unit does
not stop it because aura 92 never sets `cc_changed`. `APPLY_AREA_AURA_PET`
is faithful-lite (matches the accepted PARTY arm). `MOD_DETECT_RANGE`'s
minimum-distance clamp differs (0 vs upstream's 5) but is latent.

# Findings

## F1: low-health/panic flee ignores PREVENTS_FLEEING [severity: minor]
- C++: `game/Entities/Unit.cpp:10297` `Unit::SetFleeing` — the very first
  apply guard is `if (HasAuraType(SPELL_AURA_PREVENTS_FLEEING)) return false;`.
  Both creature low-health flee paths funnel through it:
  `Creature::DoFleeToGetAssistance` (`game/Entities/Creature.cpp:914`, the
  "no assistant found" branch calls `SetFleeing(true,...)`) and
  `UnitAI::DoFlee` → `SetInPanic` → `SetFleeing(true, self,...)`
  (`game/AI/BaseAI/UnitAI.cpp:834`). So Curse of Recklessness (704) /
  Judgement of Justice (20184) on a mob stops it running at low health —
  the aura's primary PvE purpose.
- Rust: `crates/world-core/src/world.rs:54800`
  (`ai::action::FLEE_FOR_ASSIST => self.flee(creature, now)`) and the `flee`
  body at `crates/world-core/src/world.rs:56324` set `fleeing_until` and move
  unconditionally; neither checks `auras::AURA_PREVENTS_FLEEING`. The
  ScriptCtx flee verb at `world.rs:4049` is likewise ungated. Only the
  spell-fear path (`refresh_creature_cc_movement`, `world.rs:71193`) honours
  the aura.
- Difference: cast 704 or 20184 on a humanoid/beast, bring it below its flee
  threshold while it is alone (no nearby same-faction assistant). Upstream:
  the creature keeps fighting. Rust: it runs away. Concrete: any solo-pull
  caster relying on Curse of Recklessness to stop a runner sees the runner
  flee.
- Suggested fix: gate `flee` (and the `FLEE_FOR_ASSIST` action / flee verb)
  on `!self.auras.has_kind(creature, auras::AURA_PREVENTS_FLEEING)` for the
  flee-away branch, mirroring `SetFleeing`'s early return (the seek-assistant
  branch, which upstream routes through `MoveSeekAssistance` not `SetFleeing`,
  stays ungated).
- Resolution: FIXED — every flee entry point was ungated where upstream refuses to enter the fleeing state at all. `MapState::flee` in `crates/world-core/src/world.rs` now opens with `if self.sim.aura.book.has_kind(creature, auras::AURA_PREVENTS_FLEEING) { return; }`, mirroring `Unit::SetFleeing`'s `if (HasAuraType(SPELL_AURA_PREVENTS_FLEEING)) return false;` (Unit.cpp:10305), which covers the EventAI arm `ai::action::FLEE_FOR_ASSIST => self.flee(creature, now)` and the ScriptCtx `flee` verb (which delegates to `self.task.flee`); the fear-driven entry inside `refresh_creature_cc_movement` gates on the same aura via `AuraState::is_fleeing`. The report's cited lines (world.rs:54800/56324/4049) are stale — re-located by symbol 2026-08-03. No named test pins this (the ledger row cites none).

## F2: applying PREVENTS_FLEEING to an already-fleeing unit does not stop it [severity: minor]
- C++: `game/Spells/SpellAuras.cpp:5047` `Aura::HandlePreventFleeing` — on
  apply, if the target currently holds a `SPELL_AURA_MOD_FEAR` aura it calls
  `SetFleeing(false)` immediately (and `SetFleeing(true, fearCaster, fearId)`
  on remove). The fear aura is kept; only the flee movement toggles.
- Rust: `crates/world-core/src/world.rs:70230-70236` — `cc_changed` is set
  only for STUN/ROOT/PACIFY/SILENCE/CONFUSE/FEAR, never for aura 92, so
  `refresh_cc_state` (→ `refresh_creature_cc_movement`, which evaluates
  `FEAR && !PREVENTS_FLEEING` at `world.rs:71193`) is not re-run when the
  curse is applied/removed.
- Difference: fear a creature first, then cast Curse of Recklessness — the
  creature keeps fleeing until the next unrelated CC change re-runs
  `refresh_cc_state`. Curse-then-fear (the common order) works, because the
  fear apply sets `cc_changed`. Order-dependent edge.
- Suggested fix: add `auras::AURA_PREVENTS_FLEEING` to the `cc_changed` arm so
  apply/remove of the aura re-drives `refresh_cc_state`.
- Resolution: FIXED — aura 92 never set `cc_changed`, so cursing an already-feared unit left the flee running until an unrelated CC change re-ran the refresh. `auras::AURA_PREVENTS_FLEEING` now joins the `AURA_MOD_STUN | AURA_MOD_ROOT | AURA_MOD_PACIFY | AURA_MOD_SILENCE | AURA_MOD_PACIFY_SILENCE | AURA_MOD_CONFUSE | AURA_MOD_FEAR` arm that sets `cc_changed = true` in the aura side-effect match of `crates/world-core/src/world.rs` (the inner `matches!` guards all exclude 92, so it only triggers the refresh), and the derivation it re-drives is `AuraState::is_fleeing` in `crates/world-core/src/world/aura_state.rs` (`FEAR && !PREVENTS_FLEEING`) — matching `Aura::HandlePreventFleeing`'s immediate `SetFleeing(false)` on apply. Report cited world.rs:70230/71193, both stale. Re-verified 2026-08-03; no named test pins it.

## F3: MOD_DETECT_RANGE minimum-distance clamp is 0, upstream is 5 [severity: minor]
- C++: `game/Entities/Unit.cpp:12108` adds the aura
  (`attackDistance += GetTotalAuraModifier(SPELL_AURA_MOD_DETECT_RANGE)`),
  then `game/Entities/Unit.cpp:12114` `if (attackDistance < 5) attackDistance = 5;`
  (minimum aggro radius = combat range).
- Rust: `crates/world-core/src/world.rs:200` `aggro_radius_with` floors the
  folded value at `0.0`, used at `world.rs:33529`.
- Difference: latent. The only `MOD_DETECT_RANGE` spells (Mind Soothe 453/
  8192/10953, Soothe Animal 2908/8955/9901) all carry amount −10 (BasePoints
  −11 + DieSides 1), and the aura never stacks (`SpellStacking.cpp:344`).
  18 + (−10) = 8, which never reaches either floor, so 0-vs-5 is unobservable
  with shipped data. It is also entangled with the pre-existing "level-scaled
  aggro is a refinement" simplification (`world.rs:186`) which already omits
  the `leveldif`, `*0.65` pet, and `*aggroRate` terms of `GetAttackDistance`.
- Suggested fix: none required for parity with current data; if the aggro
  radius is ever made level-scaled, clamp at 5.0 not 0.0.
- Resolution: FIXED — the fold was floored at `0.0` where upstream floors at 5. `aggro_radius_with` in `crates/world-core/src/world.rs` is now `(AGGRO_RADIUS - leveldif as f32 + detect_mod as f32).max(5.0)` with `leveldif = (i32::from(player_level) - i32::from(creature_level)).max(-25)` and `AGGRO_RADIUS = 18.0`, checked term by term against `Unit::GetAttackDistance` (Unit.cpp:12092-12115: the `leveldif < -25` cap, `attackDistance -= leveldif`, `+= MOD_DETECT_RANGE`, `+= target's MOD_DETECTED_RANGE`, then `if (attackDistance < 5) attackDistance = 5`) — so the level-scaling term the finding also flagged as omitted is present too, and only the creature-pet `0.65x` and the `Rate.Creature.Aggro` multiplier remain documented omissions. Still latent with shipped data (Mind Soothe / Soothe Animal amount -10 gives 18-0-10 = 8, crossing neither floor). Re-verified 2026-08-03; no named test pins it.

# Acknowledged divergences
- `APPLY_AREA_AURA_PET` (`world.rs:34930`) is faithful-lite and mirrors the
  accepted `APPLY_AREA_AURA_PARTY` arm: the aura is applied once at cast time
  to the caster's controlled pet (the caster keeps it via `land_spell`),
  rather than re-collected each tick by a persistent AreaAura. Verified:
  it applies ONLY to the controlled pet (not the party), gated on the pet
  being alive and within the effect radius, on the first slot carrying the
  effect. Direction note: upstream's `AreaAura::Update`
  (`SpellAuras.cpp:479`) propagates from the holder to its *master*
  (`owner = caster->GetMaster()`), i.e. pet→owner, whereas the Rust models
  owner→pet; both end with caster and pet holding the aura, so the steady
  state is observationally equivalent given the trigger casts as the
  player-owner (all slice spells have ImplicitTargetA=1/caster per DBC:
  Spirit Bond 19579/24529, Soul Link 25228 dual-119, aspect 23759-23844).
- `MOD_DETECT_RANGE` sign is faithful: additive with a negative amount
  (verified −10), shrinking the radius — matches `attackDistance += modifier`.
- `PREVENTS_FLEEING` spell-fear gate (`world.rs:71193-71194`) keeps the FEAR
  aura but suppresses flee movement — matches `HandlePreventFleeing` /
  `SetFleeing`'s "return false" (the aura is not removed).

# Deferred (tracked)
None in scope.

# Ledger & tag discrepancies
- Re-collection limitation of `APPLY_AREA_AURA_PET` (no mid-duration
  pet despawn/resummon re-evaluation) is documented in the arm's own comment
  but not separately called out; it is consistent with the PARTY arm.

# Out of scope
- `SPELL_AURA_MOD_DETECTED_RANGE` (aura 47) which upstream also folds into
  `GetAttackDistance` via `target->GetTotalAuraModifier` (`Unit.cpp:12111`) —
  a different aura, not in this slice.

# Coverage
- C++ symbols in slice: EffectApplyAreaAura, AreaAura::Update (AREA_AURA_PET),
  HandlePreventFleeing, SetFleeing, DoFleeToGetAssistance, UnitAI::DoFlee,
  GetAttackDistance — 7; all mapped to Rust counterparts via behavior +
  `upstream:` comments.
- DBC verified: 19578/19579/24529/25228/23759-23844 (Effect 119,
  ImplTgtA=1), 704/20184 (aura 92), 453/2908/8192/8955/9901/10953 (aura 91,
  BasePoints −11 → amount −10).
- Delegated (wow_srp/gtker): none.
- Tests run: none available (no TEST_CMD supplied); findings derived from
  source + DBC inspection.
