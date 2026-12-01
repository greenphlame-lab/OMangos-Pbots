---
area: entities
slice: entities__Creature — Update lifecycle/respawn, UpdateEntry/morph, CanInitiateAttack, IsVisibleInGridForPlayer, npcflag/UNIT_FLAG handling, SetVirtualItem, LoadCreatureAddon, GetReputationOnKillRange, IsRegeneratingHealth (stat-scaling excluded)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F3 all resolved; F1/F2 verified and book-keeping caught up 2026-08-03)
checked: 2026-06-15
---

# Summary
The implemented Creature non-stat surface is largely faithful. Every wire constant
in the slice was opened against the upstream headers and matches byte-for-byte:
UNIT_VIRTUAL_ITEM_SLOT_DISPLAY=37 and UNIT_VIRTUAL_ITEM_INFO=40 (0x1F/0x22 + OBJECT_END=6),
the virtual-item info-word byte offsets (class/subclass/material/invtype = 0/1/2/3, sheath
word1 byte0), UNIT_FLAG_SPAWNING=0x02 and UNIT_FLAG_UNINTERACTIBLE=0x02000000, UNIT_FLAG_SKINNABLE=0x04000000,
and CREATURE_EXTRA_FLAG_DUAL_WIELD_FORCED=0x00800000. The virtual-item raw lane has a golden
test pinning all six off-typed-builder field indices; it is correct. LoadCreatureAddon
(mount/stand/sheath/emote/triggered self-cast auras with skip-if-present), the morph-as-UpdateEntry
path (guid-preserving, health-fraction-preserving, destroy+recreate, first-morph-wins revert on
respawn), the corpse/respawn lifecycle (pools, linking gates, groups, random-entry re-roll, skinnable
clear), and the CanInitiateAttack flag gate all match. Two named slice behaviors are not modeled at
all and are untracked gaps: IsRegeneratingHealth (the RegenerateStats/REGEN_FLAG_HEALTH column is never
loaded, so creatures always heal) and the IsInvisible() leg of IsVisibleInGridForPlayer
(CREATURE_EXTRA_FLAG_INVISIBLE 0x80 is never read). All 298 world-core tests pass.

# Findings

## F1: IsRegeneratingHealth is unmodeled — creatures always heal on evade [severity: minor]
- C++: Creature.h:835 (`IsRegeneratingHealth`) gates `Creature::RegenerateHealth`
  (Creature.cpp:876-891) on `(GetCreatureInfo()->RegenerateStats & REGEN_FLAG_HEALTH) != 0`
  (REGEN_FLAG_HEALTH=0x002, Creature.h:426) and not `ALLOW_INTERACTION_WHILE_IN_COMBAT`.
  A creature whose `creature_template.regenerate_health` clears that bit does not heal —
  including the evade-regen path (`RegenerateAll` → `IsEvadeRegen()` → `RegenerateHealth`).
- Rust: `evade` snaps the creature to full health unconditionally
  (crates/world-core/src/world.rs:22371-22374: `entity.set_health(full)`); respawn likewise.
  The `RegenerateStats` column is never SELECTed (creature_template loads in
  crates/world-core/src/entities.rs:874, 4008, 4196 omit it) and the `Creature` struct
  (entities.rs:1278) has no regen-flag field. Tag searched: `upstream:.*IsRegeneratingHealth` — none.
- Difference: a creature with `regenerate_health = 0` (mobs/bosses meant to keep their HP when
  the raid resets, or escort/event NPCs) leashes back to FULL health in the Rust port; C++ keeps
  it at its current health. Concrete: any creature_template row with `RegenerateStats & 0x2 == 0`.
- Suggested fix: load the `regenerate_health` column into `Creature`, gate the evade/idle heal on it.
- Resolution: `creature_template.regeneratestats` was never loaded, so `evade` snapped every creature to full health. `Creature.regenerates_health` (`crates/world-core/src/entities.rs:985`) is now filled by `regenerates_health(regenerate_stats, type_flags)` (`crates/world-core/src/entities/creature_stats.rs:1137`), which is `REGEN_FLAG_HEALTH 0x002` set AND `CreatureTypeFlags::ALLOW_INTERACTION_WHILE_IN_COMBAT 0x0004_0000` clear — byte-for-byte `Creature::IsRegeneratingHealth` (Creature.h:835, flag Creature.h:426) — loaded at `creature_stats.rs:1076` and `entities/world_load.rs:429`/`:839`, and consulted at the evade heal (`evade`, `crates/world-core/src/world.rs:43637-43647`) and the out-of-combat tick `regenerate_creatures` (`world.rs:22576`). Pinned by `regenerating_health_is_vetoed_by_allow_interaction_while_in_combat` (`cargo nextest run -p world-core -E 'test(/regenerating_health_is_vetoed_by_allow_interaction_while_in_combat/)'` green 2026-08-03). Live: 30 `vanilla.creature_template` rows have `regeneratestats & 2 = 0` (and 0 rows are vetoed by the type flag instead).

## F2: IsVisibleInGridForPlayer's IsInvisible() leg is unmodeled [severity: minor]
- C++: Creature.cpp:2152-2185 (`IsVisibleInGridForPlayer`) returns false immediately when
  `IsInvisible()`, which is set in InitEntry from `GetCreatureInfo()->ExtraFlags &
  CREATURE_EXTRA_FLAG_INVISIBLE` (Creature.cpp:605; flag = 0x80, Creature.h:56) — the standard
  way trigger creatures stay hidden from players regardless of model.
- Rust: `extraflags` is only consulted for the dual-wield bit (entities.rs:961, 4129, 4309);
  0x80 is never read. The only invisibility mechanism is a stored scale of 0
  (entities.rs:4098-4101). Tag searched: `upstream:.*IsVisibleInGridForPlayer` /
  `CREATURE_EXTRA_FLAG_INVISIBLE` — none.
- Difference: a trigger creature flagged INVISIBLE but with a non-zero model/scale renders to
  players in the Rust port; C++ hides it. (Many such triggers also have scale 0, masking the gap.)
- Suggested fix: read extraflags & 0x80 into the creature and skip its create for non-GM players.
- Resolution: `CREATURE_EXTRA_FLAG_INVISIBLE` (0x0080) was never read. `Creature.invisible` (`crates/world-core/src/entities.rs:995`) is now loaded from `row.extraflags & 0x0080` (`crates/world-core/src/entities/creature_stats.rs:1079`, plus the `entities/world_load.rs` siblings), and `visible_in_grid_for_player` (`crates/world-core/src/world.rs:63601`) returns false for an invisible creature before any dead/alive work — matching `Creature::IsVisibleInGridForPlayer`'s `if (IsInvisible()) return false;` (Creature.cpp:2152-2185). The reference's `pl->IsGameMaster()` early-out is hoisted one level up into the caller `hidden_from` (`world.rs:63484`), so a GM still sees them. Scripts toggle it live through `creature_invisible` (`world.rs:37509`) and it is cleared on respawn (`world.rs:43592`). Live: 6 `vanilla.creature_template` rows carry `extraflags & 128`.

## F3: morph (live UpdateEntry) does not re-append live combat UNIT_FLAGS [severity: minor] — FIXED 2026-08-01
- C++: Creature.cpp:578-592 (`UpdateEntry`) starts from the new template's UnitFlags then
  ORs back IN_COMBAT / PET_IN_COMBAT / PLAYER_CONTROLLED / POSSESSED from the live object before
  `SetUInt32Value(UNIT_FIELD_FLAGS, ...)`.
- Rust: `finish_morph` (crates/world-core/src/world.rs:19402-19447) adopts the new template's
  `unit_flags` wholesale via `load_summon_template`; the live object's combat/control flags are
  not OR-ed back in.
- Difference: morphing a creature mid-combat would drop its IN_COMBAT bit on the wire. In practice
  the only morph callers are out-of-combat wildlife (bear/kodo), so this is currently unobservable,
  but it is a faithful-divergence from UpdateEntry's flag-append.
- Suggested fix: when the pre-morph self carries the combat/control flags, OR them onto the new
  template's unit_flags before the destroy+recreate.
- RE-DERIVED 2026-08-01 against cpp_root `../mangos-classic`
  @2137d9922 (the `forgejo` path in this report's front matter is dead). `Creature::UpdateEntry`
  is `src/game/Entities/Creature.cpp:573-596`; the exact sequence is
  `uint32 unitFlags = GetCreatureInfo()->UnitFlags;` (plus a `spawnTemplate->unitFlags != -1`
  override), then four appends — `UNIT_FLAG_IN_COMBAT` (0x00080000), `UNIT_FLAG_PET_IN_COMBAT`
  (0x00000800), `UNIT_FLAG_PLAYER_CONTROLLED` (0x00000008), `UNIT_FLAG_POSSESSED` (0x01000000),
  values read from `src/game/Entities/Unit.h:472/481/485/489/501` — then a
  `MOVEFLAG_SWIMMING → UNIT_FLAG_SWIMMING` append, `SetUInt32Value(UNIT_FIELD_FLAGS, unitFlags)`,
  and finally `uint32 dynFlags = GetUInt32Value(UNIT_DYNAMIC_FLAGS);
  SetUInt32Value(UNIT_DYNAMIC_FLAGS, dynFlags ? dynFlags : GetCreatureInfo()->DynamicFlags);`
- The finding's severity note is wrong and was corrected by TRIAGE_entities_handlers_p0.md:
  "the only morph callers are out-of-combat wildlife" is false — of the 21
  `vanilla.creature_ai_scripts` `ACTION_T_UPDATE_TEMPLATE`(36) rows, **14 fire on
  `EVENT_T_SPELLHIT`(8)** and 1 on `EVENT_T_RECEIVE_AI_EVENT`(30), i.e. mid-fight, plus 4
  `dbscripts` command 44 rows and 3 native content sites. A mid-combat morph is the common case.
- Resolution: **FIXED** — `finish_morph` now re-appends the four runtime `UNIT_FIELD_FLAGS` bits
  and preserves the live `UNIT_DYNAMIC_FLAGS` word. Two new pure helpers,
  `morphed_unit_flags(live, template_flags)` (`crates/world-core/src/world.rs:546`, over
  `MORPH_PRESERVED_UNIT_FLAGS` at :535) and `morphed_dynamic_flags(live, template_flags)`
  (`crates/world-core/src/world.rs:553`), applied in `finish_morph` at
  `crates/world-core/src/world.rs:34061-34068` — right after the guid/position/health carry-over
  and before `self.sim.map.add(Entity::Creature(fields))`, so the destroy+recreate that follows
  ships the corrected words. Regression test:
  `a_live_morph_re_appends_the_runtime_unit_flags_and_keeps_the_dynamic_ones` (world.rs tests).
  - Fail-first transcript:
    ```
    $ cargo nextest run -p world-core a_live_morph
    error[E0425]: cannot find value `UNIT_FLAG_IN_COMBAT` in this scope
    error[E0425]: cannot find value `UNIT_FLAG_PET_IN_COMBAT` in this scope
    error[E0425]: cannot find value `UNIT_FLAG_POSSESSED` in this scope
    error[E0425]: cannot find function `morphed_unit_flags` in this scope      (x3)
    error[E0425]: cannot find function `morphed_dynamic_flags` in this scope   (x2)
    error: could not compile `world-core` (lib test) due to 9 previous errors
    ```
    (world-core has no `MapData` test harness — every test in the crate is a pure-helper test, so
    the fail-first form is "the decision cannot be expressed against the unfixed code".)
  - Green transcript:
    ```
    $ cargo nextest run -p world-core a_live_morph
        PASS [   0.002s] (1/1) world-core
          world::tests::a_live_morph_re_appends_the_runtime_unit_flags_and_keeps_the_dynamic_ones
         Summary [   0.003s] 1 test run: 1 passed, 1110 skipped
    ```
- Residual (not fixable here): the `MOVEFLAG_SWIMMING → UNIT_FLAG_SWIMMING` append is not ported.
  `rg 'move_flags|movement_flags'` over `crates/` and `bin/` finds no per-unit movement-flag word
  to read — the same gap `handlers__MiscHandler#F1` records for the logout jump/fall check. Noted
  in the `morphed_unit_flags` doc comment.
- Newly-reachable path check (post-fix): a morphed creature can now arrive carrying
  `UNIT_FLAG_POSSESSED` / `UNIT_FLAG_PLAYER_CONTROLLED` and a non-zero `UNIT_DYNAMIC_FLAGS`.
  Checked the consumers — `refresh_combat_flag` (world.rs:27494) only flips on a transition and now
  agrees with the wire instead of contradicting it; the morph revert path stores the *pre*-morph
  clone in `morph_origins` before any of this runs, so a respawn still reverts to the true
  original; `update::creature_extra_fields` re-sends the words on the recreate.

# Acknowledged divergences
- CanInitiateAttack: the SPAWNING|UNINTERACTIBLE flag gate is faithful and golden-tested
  (`uninteractible_and_spawning_markers_never_initiate_attack`). The other C++ legs
  (UNIT_STAT_STUNNED|FEIGN_DEATH, m_forceAttackingCapability, CanAggro) live in the aggro-scan's
  separate react-state/combat gating (world.rs:13800-13818) — outside this narrow flag-gate helper.
- Morph health-fraction uses an f64 fraction + round (world.rs:19412-19422) vs C++ integer-percent
  GetHealthPercent/SetHealthPercent; observably equivalent (≤1 HP rounding).
- Addon auras: triggered self-cast per id with skip-if-already-present (world.rs:11447-11463)
  matches `CastSpell(this, aura, TRIGGERED_OLD_TRIGGERED)`; moveflags intentionally not applied
  (reference ignores them too — confirmed Creature.cpp LoadCreatureAddon has no moveflag write).
- No-addon sheath default = SHEATH_STATE_MELEE (1), matching Creature::Create's SetSheath; live
  stand-state overrides the addon's (world.rs:906-912) so a scripted laid-down spawn renders prone.
- Skinnable bit (0x04000000) cleared on respawn (world.rs:13750) — equivalent to UpdateEntry
  rebuilding unit_flags from template.

# Deferred (tracked)
None — the slice's gaps (F1, F2) are not listed in the KNOWN partial-port note.

# Ledger & tag discrepancies
- GetReputationOnKillRange (named in the slice) is not a symbol in this CMaNGOS fork; the
  rep-on-kill data lives in ObjectMgr's `nEntry`/`GetnEntry` consumed by Player.cpp, and the only
  "range" is the 20+25 aggro distance inside IsVisibleInGridForPlayer (Creature.cpp:2174). No
  Creature-side rep-on-kill range method exists upstream; nothing to port here.
- KNOWN does not mention IsRegeneratingHealth or the IsInvisible visibility leg though the
  ledger lists the Creature subsystem as covering these behaviors — F1/F2 should be added to the
  partial-port note's "Missing — owners" list (currently untracked gaps).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage
- C++ symbols in slice: UpdateEntry, InitEntry (model/equip/faction/flags portion), Update,
  RegenerateAll/RegenerateHealth, IsVisibleInGridForPlayer, CanInitiateAttack, LoadCreatureAddon,
  GetCreatureAddon, SetVirtualItem, IsRegeneratingHealth (=10 reviewed). Mapped via tags: 7
  (UpdateEntry→morph_creature/finish_morph; Update→respawn machinery; CanInitiateAttack→
  can_initiate_attack; LoadCreatureAddon→load_creature_addons+apply_addon_auras; SetVirtualItem→
  creature_extra_fields/set_creature_virtual_item; visibility split→hidden_from). Missing/unmodeled:
  IsRegeneratingHealth (F1), IsInvisible leg of IsVisibleInGridForPlayer (F2). GetReputationOnKillRange:
  no upstream symbol.
- Delegated (wow_srp/gtker): virtual-item raw lane hand-written (typed builder only reaches slot 0
  display + info-0); golden test `creature_extra_fields_index_the_virtual_item_words` (update.rs:2345)
  pins fields 41/38/42/43/39/44/45 — verified against UpdateFields.h math, PASS.
- Tests run: `cargo nextest run -p world-core` → 298 passed, 8 skipped.
