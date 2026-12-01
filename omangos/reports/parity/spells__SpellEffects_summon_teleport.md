---
area: spells (SpellEffects.cpp summon/teleport/movement family)
slice: EffectSummon/EffectSummonWild/EffectSummonGuardian/EffectSummonTotem/EffectSummonPet, EffectTeleportUnits, EffectLeapForward/EffectCharge, EffectSendEvent, EffectKnockBack (+ EffectPlaySound/EffectPlayMusic — absent in this baseline)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The implemented surface of this family is mostly faithful: the guardian-summon
re-cast/unsummon gate, the totem-slot replacement, the fishing-bobber TransDoor
arm, the wild-gameobject summon (effect 76), the charge spline (BASE_CHARGE_SPEED
= 27 yd/s verified), and the SendEvent fan-out all match the C++ shape. But three
classes of divergence stand out. (1) Summoned creatures — guardians, totems, and
spell-summoned pets — are always created at their creature-template `minlevel`
and `minlevelhealth`; the C++ handlers level them to the caster (and for totems,
override max-health from the effect's base points). (2) `SPELL_EFFECT_TELEPORT_UNITS`
(effect 5) is only implemented for the home-bind (hearthstone) target; the general
DB/dest-location teleport is a no-op, yet the M4I_AUDIT marks effect 5 as fully
done. (3) Several effects in the named slice are not dispatched at all and fall to
`log_unported_effect`: `EffectSummon` (28, generic owner pet), `EffectSummonWild`
(41, creature wild summon), `EffectLeapForward` (29), and `EffectKnockBack` (98) —
the last has no knockback machinery anywhere in world-core. None of these four are
needed by level-≤12 class spells, but they are reachable through creature spell
lists, so they are untracked gaps relative to the "partial" ledger rather than
deferred items.

# Findings

## F1: Summoned guardians/totems/pets keep the template's level & health instead of scaling to the caster [severity: major]
- C++: SpellEffects.cpp
  - `EffectSummonGuardian` 2870-2895, 2957-2958 — `level = max(min(petInvoker->GetLevel(), MaxLevel), MinLevel)` then `InitStatsForLevel(level)`.
  - `EffectSummonTotem` 4542, 4547-4551 — `pTotem->SetLevel(m_caster->GetLevel())` and, when `damage` (effect base points) is non-zero, `SetMaxHealth(damage); SetHealth(damage)`.
  - `EffectSummonPet` 3304-3315, 3322-3323 — pet level = caster level (NPC casters add `EffectMultipleValue`).
- Rust: crates/world-core/src/world.rs `summon_guardian` 17277-17334, `summon_totem` 18601-18631 → `temp_summon_creature` 18471-18514 → `entities::load_summon_template` (crates/world-core/src/entities.rs 610-700). The loaded creature takes `level: row.minlevel`, `health: minlevelhealth.max(1)`; nothing overrides level from the owner or health from the effect value.
- Difference: A shaman's Searing/Stoneclaw Totem and a warlock's/engineer's guardian spawn at the template's minlevel with template HP, not the caster's level / the spell's intended totem HP. Concrete: Searing Totem (spell 3599) carries the totem's HP in its effect base points and the totem should be `SetLevel(caster level)`; in the port it lands at the template floor, changing how fast it dies and the level used in its own cast hit/resist rolls. Guardian level likewise never tracks the owner.
- Suggested fix: thread the owner level (and the effect's base-points health for totems) into `temp_summon_creature`/`load_summon_template`, applying the `max(min(level, MaxLevel), MinLevel)` clamp and the `SetMaxHealth(damage)` override before the create snapshot.
- Resolution: added `entities::SummonScaling { owner_level, clamp_to_band, health_override }` and a pure `resolve_summon_level` helper; `load_summon_template` now resolves the summon level from the owner (clamped into `[minlevel, maxlevel]` for guardians/wild, taken directly for pets/totems) and applies the totem max-health override. `temp_summon_creature` gained a `scaling` arg threaded from `summon_guardian` (caster level, clamped), `summon_player_pet` (caster level, unclamped), and `summon_totem` (caster level + effect-base-points health); all script/EventAI/dbscript/morph callers pass `SummonScaling::default()` (unchanged rolled level). crates/world-core/src/entities.rs:594-656 (`SummonScaling`, `resolve_summon_level`), :776, :792; crates/world-core/src/world.rs `summon_guardian` (~17596), `summon_player_pet` (~17347), `summon_totem` (~18906), the TOTEM_SLOT dispatch arm (~14046).

## F2: EffectTeleportUnits handles only the home-bind target; DB/dest teleports are a no-op [severity: major]
- C++: SpellEffects.cpp `EffectTeleportUnits` 1686-1732 — teleports `unitTarget` to `m_targets.getDestination()` for any DEST_LOCATION spell (DB-table teleports via `spell_target_position`, cross-map quest/dungeon teleports, and the moving-player `+0.5 z` nudge).
- Rust: effect 5 is routed to the no-op arm `2 | 5 | 6 | … => {}` (crates/world-core/src/world.rs 13857). The only teleport applied is `spells::teleports_home` (crates/world-core/src/spells.rs 1207-1217) checked at world.rs 14886-14900, which fires solely for `EFFECT_TELEPORT_UNITS` + `TARGET_HOME_BIND`. No `spell_target_position` table is loaded anywhere (grep found only the home-bind constant).
- Difference: Any effect-5 spell whose destination is a DB-table coordinate or an explicit dest (e.g. the many "Teleport: <city>" mage spells beyond the ≤12 set, GM/quest teleport spells, dungeon-summon spells) silently does nothing — the cast "succeeds" but the unit does not move. The moving-player `position.z += 0.5f` correction is also absent.
- Suggested fix: implement the general dest-location branch (load `spell_target_position`, resolve the dest, near-teleport same-map / far-teleport cross-map) and keep the home-bind case as the `TARGET_HOME_BIND` sub-case. Update M4I_AUDIT's effect-5 row from ✔ to partial.
- Resolution: `SpellStore` now loads `vanilla.spell_target_position` (table present, 353 rows) into a `SpellTargetPosition` map with a `target_position()` getter; added `spells::teleport_dest` classifying each effect-5 slot's dest as `HomeBind` / `Database` / `CasterDest`. New `MapTask::teleport_units` resolves the dest for the spell's unit target (caster for self-casts), near-teleports same-map, and defers cross-map via the existing `MapCommand::TeleportFar`; it replaced the home-bind-only block in `execute_cast`. crates/world-core/src/spells.rs:499-540 (store field + struct), :838-872 (load + getter), :1390-1430 (`TeleportDest`/`teleport_dest`); crates/world-core/src/world.rs `teleport_units` (~21080), `execute_cast` call (~15004). NOTE: the moving-player `position.z += 0.5f` nudge is omitted — entities carry no transient "is moving" state server-side; it is a cosmetic fall-impact mitigation, not a positional divergence. Cross-map teleport routes through `TeleportFar` (the same machinery `EffectStuck`/hearthstone use) for player targets only, matching pre-WotLK (no cross-map creature teleport).

## F3: EffectSummon (28), EffectSummonWild (41 creature), EffectLeapForward (29), EffectKnockBack (98) are undispatched [severity: major for 41/98, minor for 28/29]
- C++: `EffectSummon` 2346, `EffectSummonWild` 2732, `EffectLeapForward` 4904, `EffectKnockBack` 5122 (`KnockBackFrom(m_caster, MiscValue/10, damage/10)`).
- Rust: none of effects 28/29/41/98 appear in the `apply_world_effects` match (crates/world-core/src/world.rs 13854-14024); each falls to `log_unported_effect` (14251). The `28`/`29` arms at world.rs 16945/16951 are dbscript commands (STAND_STATE / MODIFY_NPC_FLAGS), not spell effects. No knockback primitive exists in world-core at all (grep for "knock" is empty).
- Difference: A creature whose spell list casts a `SUMMON_WILD` (41) creature-summon spell, a generic owner-pet `SUMMON` (28), a leap, or any knockback ability produces no effect server-side. EventAI/script-driven temp summons are unaffected (they use the dedicated summon action, not the spell effect), but spell-driven creature summons and all knockbacks are dead. KNOCK_BACK in particular has no supporting movement code.
- Suggested fix: route 41 through the existing `temp_summon_creature` (TEMPSPAWN_DEAD/TIMED-OR-DEAD by `m_duration`, `damage>0?damage:1` count, radius from `EffectRadiusIndex`); route 28 through the pet/guardian path; implement 29 as a near-teleport to dest (mirrors EffectLeapForward); 98 needs a `KnockBackFrom`-style movement primitive. Track these in UPSTREAM_SYNC if they are intentionally deferred.
- Resolution: dispatched all four in `apply_world_effects` (effect ids verified against SharedDefines: SUMMON=28, LEAP=29, SUMMON_WILD=41, KNOCK_BACK=98 — none collide with the dbscript STAND_STATE/MODIFY_NPC_FLAGS arms, which live in a different match).
  - Effect 41 (`summon_wild_creature`): `damage>0?damage:1` count, first at the caster and the rest scattered inside the `EffectRadiusIndex` radius, caster-level-clamped scaling, timed temp summons via `temp_summon_creature`. crates/world-core/src/world.rs ~17642.
  - Effect 28: routed through `summon_guardian` (owner-linked, faction-adopting summon), merged with the SUMMON_GUARDIAN arm. crates/world-core/src/world.rs ~14001.
  - Effect 29 (`leap_forward`): near-teleport of the player target to the front-leap point (radius ahead, ground-snapped), keeping facing. crates/world-core/src/world.rs ~17703.
  - Effect 98 (`knock_back`): mirrors `Unit::KnockBackFrom` — root-immunity check (`AURA_MOD_ROOT`), client-controlled-only gate, angle from caster→target (or `o+PI` for self), `SMSG_MOVE_KNOCK_BACK` (typed `wow_world_messages::vanilla`) with `MiscValue/10` horizontal and `-damage/10` vertical. crates/world-core/src/world.rs ~17730.

## F4: Charge does not initiate auto-attack against a hostile target [severity: minor]
- C++: SpellEffects.cpp `EffectCharge` 5034-5037 — a client-controlled caster that `CanAttackNow`/`CanAttackSpell` the target begins auto-attack after the rush.
- Rust: `charge_to` (crates/world-core/src/world.rs 19046-19086) moves and reorients the caster but never calls `begin_attack`.
- Difference: After Warrior Charge (spell 100), the player does not auto-start melee swinging at the target the way the reference does; the player must issue attack manually. Charge's stun rider (effect 64 trigger) still fires.
- Suggested fix: after the spline + position update, if the target is attackable begin the caster's auto-attack (guarded to client-controlled casters, as upstream).
- Resolution: `charge_to` now calls `begin_attack(caster, target)` after the reposition, gated to a client-controlled caster (`controlling_player(caster).is_player()`) attacking a hostile target (`dbc.is_hostile(unit_faction(caster), unit_faction(target))`). `begin_attack` already enforces the alive/GM/already-fighting guards. crates/world-core/src/world.rs ~19568.

# Acknowledged divergences
- Guardian summon re-cast gate (`FindGuardianWithEntry` loop + the `duration&&category` toggle exception): world.rs 17288-17295 faithfully mirrors C++ 2843-2855.
- Totem-slot replacement on a second cast: `finish_temp_summon` 18528-18534 evicts the old slot occupant — matches `_AddTotem`/`Totem::Summon`. The C++ `angle` local in EffectSummonTotem (SharedDefines.h slots FIRE=0..AIR=3, MAX_TOTEM_SLOT=4) is dead code (totem is placed at the targeted dest), so the Rust 2-yd-ahead placement with a per-slot fan is a cosmetic-only choice, not a behavioral divergence. Effect→slot mapping (87→0..90→3) matches.
- Charge speed: BASE_CHARGE_SPEED 27.0 (world-core update.rs 2110) matches Unit.h; the port ignores `m_spellInfo->speed`, but Warrior Charge has speed 0 in 1.12 so BASE applies — correct for the in-scope spell.
- TransDoor (effect 50) bobber-vs-wild split and the fishing catch-window `lastSec` switch: world.rs 13966-13982 / 18638-18705 match.
- SendEvent (effect 61): world.rs 13959-13965 runs both the dbscript event and the native event script, matching `StartEvents_Event`. Minor target nuance: C++ passes `m_eventTarget`; the port passes the spell `target` — equal for the common self/focus case.
- EffectPlaySound/EffectPlayMusic: not present in this classic baseline (WotLK+ effects); nothing to audit.

# Deferred (tracked)
None of F1–F4 appear in the KNOWN partial-port note or M4I_AUDIT's "deferred" column, so none qualify as tracked deferrals. KNOWN's shipped list ("temp summons + EventAI summon kinds, guardian summon 42/56, wild objects, totems with pulse AI") is consistent with what exists, but does not cover effects 28/41/29/98 or general teleport.

# Ledger & tag discrepancies
- M4I_AUDIT.md line 61: `| 5 | TELEPORT_UNITS | — | ✔ |` overstates coverage — only the `TARGET_HOME_BIND` subset is implemented (F2). Recommend downgrading to a partial note scoped to hearthstone/home teleports.
- M4I_AUDIT lists effects 28/29/41/98 nowhere (expected — the audit is scoped to ≤12 class spells, which don't use them). But because LEDGER_STATUS=partial and these handlers are named in the audited slice yet undispatched, they are untracked gaps (F3); UPSTREAM_SYNC.md should name an owner/task or the audit scope note should explicitly exclude them.
- Provenance tags in scope are accurate: `summon_guardian`/`summon_totem`/`charge_to`/SendEvent arms point at the correct C++ symbols. BASE_CHARGE_SPEED tag (update.rs 2109) verified against Unit.h semantics (27 yd/s).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage
- C++ symbols in slice: 11 named (EffectSummon, EffectSummonWild, EffectSummonGuardian, EffectSummonTotem, EffectSummonPet, EffectTeleportUnits, EffectLeapForward, EffectCharge, EffectSendEvent, EffectKnockBack; EffectPlaySound/EffectPlayMusic absent in baseline). Mapped to Rust handlers: guardian, totem, pet, teleport(home-only), charge, sendevent, transdoor/wild-object. Undispatched: EffectSummon(28), EffectSummonWild(41), EffectLeapForward(29), EffectKnockBack(98), general TeleportUnits(5).
- Delegated (wow_srp/gtker): none — these are server-side gameplay effects, no wire-layout delegation. Charge spline rides SMSG_MONSTER_MOVE (typed crate) but the byte layout was not in this slice's remit.
- Tests run: `cargo nextest run -p world-core -E 'test(summon) or test(teleport) or test(charge) or test(totem) or test(guardian)'` → 1 unrelated test matched (auras proc-charge); there are no dedicated summon/teleport/charge unit tests in world-core. No golden tests cover these effects.
