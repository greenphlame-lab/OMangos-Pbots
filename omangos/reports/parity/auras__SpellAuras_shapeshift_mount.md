---
area: auras
slice: auras__SpellAuras_shapeshift_mount — HandleAuraMounted/HandleAuraWaterBreathing/HandleAuraModStalked + the deeper shapeshift form mechanics (HandleAuraModShapeshift) and the MOD_INCREASE_MOUNTED_SPEED speed aura; stealth/invisibility handlers deferred to the control + immunity_misc reports
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1/F2/F3 verified resolved 2026-08-03, F5 earlier; F4 stays open — it is a duplicate of DISPATCH_COVERAGE_AURAS#F18, where the UNIT_DYNFLAG_TRACK_UNIT work is tracked)
checked: 2026-06-15
---

# Summary
Shapeshift (aura 36, `HandleAuraModShapeshift`) is the strong part of this slice: the
control-batch fix (`reports/parity/auras__SpellAuras_control.md` F3) already rebuilt
`handle_shapeshift`/`handle_shapeshift_boosts`, and re-auditing it against
`SpellAuras.cpp:1709-1977` / `:4223-4332` I confirm the per-form display ids, the
power-type swap, the movement-aura/prior-form purge, the SHAPESHIFTING interrupt,
`RestoreDisplayId`, the druid→mana restore, the 0-on-entry form-power reset, and the
linked boost ids (cat 3025, tree 5420, travel 5419, aqua 5421, bear 1178+21178,
direbear 9635+21178, stances 21156/7376/7381, moonkin 24905) all match. Bear Form
(5487 @ L10) — the one in-range exerciser — is faithful. The three remaining slice
handlers are **entirely absent from the aura side-effect dispatch**: `SPELL_AURA_MOUNTED`
(78), `SPELL_AURA_WATER_BREATHING` (82), and `SPELL_AURA_MOD_STALKED` (68) all fall
through the `_ => {}` arm in `aura_side_effects` (world.rs:30344). The MOUNTED gap also
exposes a coupled gap: the mounted-speed aura `MOD_INCREASE_MOUNTED_SPEED` (32) is not
consulted by `run_speed_rate`. None of the four is in the ≤12 ability set (mounts and
Water Breathing are ≥L20/40; Stalked is a cosmetic minimap blip), so per the partial-port
audit rules they are recorded findings, not regressions of shipped surface — but the
MOUNTED + mounted-speed pair is a real "untracked gap": no named owner exists for it and
the spell-cast mount path is silently inert.

# Findings

## F1: SPELL_AURA_MOUNTED (78) has no handler — spell-cast mounts are inert [severity: major]
- C++: `src/game/Spells/SpellAuras.cpp:1629` (`HandleAuraMounted`) → `Unit::Mount`
  (`src/game/Entities/Unit.cpp:8030`): on apply it resolves the misc creature-template's
  display id (`Creature::ChooseDisplayId` + random-gender model), stores it in
  `m_modifier.m_amount`, `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_MOUNTING)`,
  sets `UNIT_FIELD_MOUNTDISPLAYID`, and (mount-info path) re-derives MOVE_RUN. On remove
  (`Unit::Unmount`, Unit.cpp:8047) it `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_DISMOUNT)`
  and zeroes `UNIT_FIELD_MOUNTDISPLAYID`.
- Rust: MISSING. `aura_side_effects` (crates/world-core/src/world.rs:30242-30345) has no
  `AURA_MOUNTED` arm; there is no `auras::AURA_MOUNTED` constant (crates/world-core/src/auras.rs
  has only `AURA_MOD_SHAPESHIFT = 36`). Tag search `rg "upstream:.*HandleAuraMounted"` →
  empty. The `update::mount_display_update` encoder (crates/world-core/src/update.rs:1147)
  exists but is wired only into the taxi flight path (world.rs:22091, 22227), never the aura.
- Difference: casting a mount spell (level-40 mounts, or any `SPELL_AURA_MOUNTED` item)
  stores the aura (buff icon shows) but sets no `UNIT_FIELD_MOUNTDISPLAYID`, so neither the
  caster nor observers see the mount model, no `AURA_INTERRUPT_FLAG_MOUNTING` auras drop on
  mount, and (with F2) no mount speed applies. Concrete input: a player at L40 casts a mount
  spell → remains on foot at 7.0 yd/s with the mount icon lit.
- Suggested fix: add an `AURA_MOUNTED` arm that resolves the misc creature-template display
  id and routes it through `mount_display_update` to the holder + observers on apply (zero on
  remove), and fire the MOUNTING/DISMOUNT aura-interrupt purges. Pair with F2 for speed.
- **Resolution: FIXED — two of the three halves were already landed; the purge was the gap.**
  Re-verified against the oracle 2026-08-01 before touching anything: an `auras::AURA_MOUNTED = 78`
  constant now exists (`crates/world-core/src/auras.rs:43`) and an `AURA_MOUNTED` arm of
  `aura_side_effects` already resolved the misc creature entry's display id and pushed
  `UNIT_FIELD_MOUNTDISPLAYID` (**133** = `0x7f + OBJECT_END(6)`, `UpdateFields.h:121`, checked by
  number) plus `refresh_run_speed`. So the "MISSING" verdict above was **overtaken** for the model
  and the speed. What was genuinely absent was
  `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_MOUNTING)` / `(…_DISMOUNT)` — `rg MOUNTING
  crates/` returned nothing.
  - Added `mount_interrupt_mask(apply)` (`crates/world-core/src/world.rs:569-583`) and the
    `aura_state::interrupt_auras` call in the `AURA_MOUNTED` arm (`world.rs:56286-56297`),
    placed BEFORE the model write exactly as `Unit::Mount` / `Unit::Unmount` place it.
    Flags read by number from `SpellDefines.h:379` (`MOUNTING = 0x00020000`) and `:368`
    (`DISMOUNT = 0x00000040`) — two different bits, which is why the helper takes `apply`.
  - Also ported `Unit::Mount`'s `if (!displayid) return false;` (with
    `HandleAuraMounted`'s `if (!ci) return;`): an unresolvable mount creature entry now leaves the
    unit on foot and fires no purge, instead of writing a `0` model
    (`world.rs:56286-56292`).
  - Live-DB reachability 2026-08-01 (`vanilla`): **126** spells carry aura 78; characters know
    **49** distinct mount spells across **4,731** `character_spell` rows. The purge is not
    theoretical — the **21** `AURA_INTERRUPT_FLAG_MOUNTING` carriers include Aspect of the Cheetah
    (5118), Aspect of the Pack (13159), Water Walking (546), Levitate (1706), cat Prowl
    (24450/24452/24453), **both Warsong Gulch flags** (23333 / 23335) and Silithyst (29519), so
    mounting now correctly drops the WSG flag and the movement aspects. Exactly **1** spell carries
    `DISMOUNT` (454 Gallop (TEST)). **0** aura-78 spells carry `MOUNTING`, so the unexcepted purge
    cannot cancel the mount it is applying — checked rather than assumed.
  - Test: `world.rs` `mounting_and_dismounting_purge_different_interrupt_masks`.
  - RED (before the fix):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core mounting_and_dismounting
    error[E0425]: cannot find function `mount_interrupt_mask` in this scope
         --> crates/world-core/src/world.rs:64616:13
    64616 |             mount_interrupt_mask(true),
          |             ^^^^^^^^^^^^^^^^^^^^ not found in this scope
    error: could not compile `world-core` (lib test) due to 2 previous errors
    ```
  - GREEN (after):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core mounting_and_dismounting
        PASS [   0.002s] (1/1) world-core world::tests::mounting_and_dismounting_purge_different_interrupt_masks
         Summary [   0.003s] 1 test run: 1 passed, 1134 skipped
    ```
  - Remaining sliver, filed as `DISPATCH_COVERAGE_AURAS.md` **F63**: `Unit::Mount`'s
    "custom mount (taxi/command) overwrites aura mounts" guard needs a *stored*
    `UNIT_FIELD_MOUNTDISPLAYID`; the port derives it from the aura book, so it cannot see a taxi
    mount. That needs `entities.rs`, outside this dispatch's file set.

## F2: MOD_INCREASE_MOUNTED_SPEED (32) is not consulted by run_speed_rate [severity: major]
- C++: `Unit::UpdateSpeed`(`src/game/Entities/Unit.cpp`, `MOVE_RUN` arm) adds the
  strongest `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED` modifier while mounted (the mounted
  speed bonus is what makes a +60%/+100% mount fast). `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED
  = 32` (SpellAuraDefines.h:167).
- Rust: `run_speed_rate` (crates/world-core/src/world.rs:31195-31204) folds only
  `AURA_MOD_DECREASE_SPEED` (33, strongest slow) and `AURA_MOD_INCREASE_SPEED` (31, strongest
  boost). It never inspects kind 32. There is no `AURA_MOD_INCREASE_MOUNTED_SPEED` constant.
- Difference: even if F1 were fixed, a mounted player would move at unmounted run speed —
  the +N% mounted-speed modifier the mount spell carries is dropped. The two findings together
  make the entire mount feature non-functional.
- Suggested fix: in `run_speed_rate`, when the holder carries a `MOUNTED` aura, fold the
  strongest `MOD_INCREASE_MOUNTED_SPEED` (32) modifier into `boost_percent` (mutually
  exclusive with the on-foot MOD_INCREASE_SPEED, matching `UpdateSpeed`'s mounted branch).
- Resolution: kind 32 was never read. The run-speed fold now lives in `move_speed_rate` + the `speed_aura_kinds` table (`crates/world-core/src/world.rs`), which `run_speed_rate` wraps: `IsMounted()` is `active_mount_display(holder) != 0` — upstream's `!!GetMountID()`, deliberately not "holds a mounted-speed aura", so an unmounted Pursuit of Justice cannot masquerade as a mount — and a mounted `MOVE_RUN` selects `(32, 130, 172)` where on foot selects `(31, 129, 171)`, never a union, matching `Unit::UpdateSpeed`'s `if (IsMounted())` branch, followed by the `max(non_stack, stack)` bonus, the 191 cap and the 33 slow. Every id pinned by number against `SpellAuraDefines.h`: 31:166, 32:167, 58:193, 129:264, 130:265, 171:306, 172:307, 191:326. The `AURA_MOUNTED` arm sets `mount_changed`, which fires the single `refresh_run_speed` on mount and dismount. The report's cited lines (world.rs:31195-31204) are stale. Live DB 2026-08-03: 121 spells carry aura 32, and characters know 49 distinct mount spells across 4,731 `character_spell` rows.

## F3: SPELL_AURA_WATER_BREATHING (82) does not feed the breath mirror timer [severity: minor]
- C++: `SpellAuras.cpp:1688` (`HandleWaterBreathing`) →
  `Player::SetWaterBreathingIntervalMultiplier(0)` on apply (and while any WATER_BREATHING
  aura remains), restoring `GetTotalAuraMultiplier(SPELL_AURA_MOD_WATER_BREATHING)` on the
  last-aura removal. Multiplier 0 means the drowning timer never drains.
- Rust: MISSING from the aura side-effect path. `aura_side_effects` has no `AURA_WATER_BREATHING`
  arm. `PlayerEnvironment::breathing_multiplier` (crates/world-core/src/environment.rs:293)
  defaults to 1.0 and is never written by any aura (`rg breathing_multiplier` → only the field
  decl, the Default, and the read at environment.rs:322). The module doc (environment.rs:11)
  already lists `SetWaterBreathingIntervalMultiplier` under "Not modelled (documented gaps)".
- Difference: a Water Breathing buff (e.g. shaman Water Breathing 131 @ L20, the warlock/mage
  underwater-breathing items) does not stop the drowning bar — the player still runs out of
  breath and takes drowning damage. Not in the ≤12 set, hence minor.
- Suggested fix: add an `AURA_WATER_BREATHING` arm that sets the holder's
  `breathing_multiplier` to 0 on apply and re-derives it (1.0, or the MOD_WATER_BREATHING
  multiplier when that aura is modelled) on the last-aura boundary, mirroring the
  `HasAuraType(SPELL_AURA_WATER_BREATHING)` re-check upstream performs.
- Resolution: aura 82 had no handler and `breathing_multiplier` was never written. `water_breathing_multiplier` (`crates/world-core/src/world/aura_state.rs`) returns 0.0 while any `AURA_WATER_BREATHING` (82) is still held — including on the removal pass, which is upstream's `if (apply || target->HasAuraType(SPELL_AURA_WATER_BREATHING))` re-check — otherwise the `(100 + amount) / 100` product over aura 155, matching `GetTotalAuraMultiplier`. `refresh_water_breathing` pushes it through `PlayerEnvironment::set_breathing_multiplier` from the aura side-effect path (player-only, like both upstream handlers), and the drowning timer consumes it in `crates/world-core/src/environment.rs`, where a zero multiplier stops the breath bar draining. Ids 82 and 155 confirmed by number against `SpellAuraDefines.h:217,290` — and a unit test asserts both. Pinned by `an_unlimited_breathing_aura_zeroes_the_interval`, `the_night_elf_racial_quadruples_the_breath_interval`, `stacked_breathing_multipliers_multiply`, `a_player_with_no_breathing_aura_breathes_for_the_configured_time` (`cargo nextest run -p world-core` green 2026-08-03). Live DB 2026-08-03: 14 spells carry aura 82, known by 359 of 21,813 characters.

## F4: SPELL_AURA_MOD_STALKED (68) does not set UNIT_DYNFLAG_TRACK_UNIT [severity: minor]
- C++: `SpellAuras.cpp:3079` (`HandleAuraModStalked`) — on apply
  `SetFlag(UNIT_DYNAMIC_FLAGS, UNIT_DYNFLAG_TRACK_UNIT)`, on remove clears it. Used by
  Hunter's Mark (1130, @ L6 — in range), Mind Vision, Syndicate Tracker.
- Rust: MISSING. No `AURA_MOD_STALKED` arm in `aura_side_effects`; no
  `UNIT_DYNFLAG_TRACK_UNIT` write anywhere (`rg TRACK_UNIT crates/` → empty). The
  `update::dynamic_flags_update` encoder (crates/world-core/src/update.rs:1460) and the
  creature `dynamic_flags` field exist, so the wire path is available; it is simply not driven
  by this aura. The M4I_AUDIT row 68 marks it "◌ minimap marker, client-side".
- Difference: a Hunter's-Marked target does not get the `UNIT_DYNFLAG_TRACK_UNIT` (0x10)
  dynamic-flag bit, so the marked unit's minimap blip / tracking arrow never renders for the
  hunter. Purely cosmetic (no combat/threat effect), hence minor, and the ledger already
  classifies it as an acknowledged ◌ no-op. Note the ledger's "client-side" wording is
  imprecise: the *flag* is server-set; only the rendering is client-side.
- Suggested fix: add a `MOD_STALKED` arm setting/clearing `UNIT_DYNFLAG_TRACK_UNIT` on the
  target's dynamic-flags word (creatures persist it via `creature.dynamic_flags`; players push
  it via `dynamic_flags_update`), if/when the minimap-marker cosmetic is wanted.

## F5: SPELL_AURA_FEATHER_FALL (105) sends no movement packet to the client [severity: minor] [reachability: Slow Fall 130, 225 characters]
- C++: `Aura::HandleAuraFeatherFall` (src/game/Spells/SpellAuras.cpp:1670-1677) calls
  `GetTarget()->SetFeatherFall(apply)`. `Unit::SetFeatherFall` (src/game/Entities/Unit.cpp:12751-12790)
  branches on `IsClientControlled()`: a non-controlled unit toggles `MOVEFLAG_SAFE_FALL` in
  `m_movementInfo`; a client-controlled player is sent `SMSG_MOVE_FEATHER_FALL` /
  `SMSG_MOVE_NORMAL_FALL` carrying the session order counter (registered with the anticheat via
  `OrderSent`), and on disable also gets `SetFallInformation(0, GetPositionZ())`; anything else
  broadcasts `SMSG_SPLINE_MOVE_FEATHER_FALL` / `SMSG_SPLINE_MOVE_NORMAL_FALL` to the observer set.
- Rust: the fall-damage exemption IS ported — crates/world-core/src/world.rs:60352-60365
  `handle_fall` returns early on `has_kind(guid, AURA_FEATHER_FALL /* 105 */) || has_kind(guid,
  AURA_HOVER /* 106 */)`. The movement side is not: the only sender in the tree is
  `MapState::creature_set_feather_fall` (crates/world-core/src/world.rs:34494), which emits the
  *spline* opcodes and is reachable only from a content script
  (crates/content/src/world_scripts/item_scripts.rs:404). No aura apply/remove path calls it, and the
  player-controlled `SMSG_MOVE_FEATHER_FALL` / `SMSG_MOVE_NORMAL_FALL` pair does not exist.
- Difference: a player under Slow Fall / Levitate keeps normal client-side gravity and landing
  prediction; only the server-side damage is suppressed, so the client plays the full-speed descent
  and land. The unset `MOVEFLAG_SAFE_FALL` on non-controlled units also means the flag never reaches
  observers. 14 spells carry aura 105; Slow Fall (130) is a level-12 mage ability — inside the M4.i
  tier — held by 225 live characters, Levitate (1706) by 190.
- Suggested fix: hook aura 105 apply/remove into an aura side-effect that mirrors `Unit::SetFeatherFall`
  — the client-controlled `SMSG_MOVE_FEATHER_FALL`/`SMSG_MOVE_NORMAL_FALL` pair for players (with the
  fall-information reset on disable) and the existing spline pair for everything else — reusing
  `creature_set_feather_fall`'s sender.
```
- Resolution: FIXED — new `set_feather_fall`, the exact sibling of the existing `set_water_walk`:
  `SMSG_MOVE_FEATHER_FALL` / `SMSG_MOVE_NORMAL_FALL` (0x0F2 / 0x0F3, checked by number) for a player,
  the spline pair for anything else, never both. Hooked into `aura_side_effects` for aura 105.
  Measured 225 characters (Slow Fall 130).
  RED: gating the arm off fails `slow_fall_tells_the_client_it_is_drifting`.
- Not modelled, documented: upstream's `SetFallInformation(0, GetPositionZ())` on disable. The port
  re-derives fall distance from client packets.

# Acknowledged divergences
- Shapeshift (aura 36) confirmed faithful end-to-end against SpellAuras.cpp:1709-1977 and
  HandleShapeshiftBoosts (SpellAuras.cpp:4223-4332): per-form display ids, power-type swap,
  movement-aura + prior-form purge, SHAPESHIFTING interrupt, RestoreDisplayId, druid→mana,
  0-on-entry form power, and all boost spell ids match. The C++ guards the power-type swap with
  `if (GetPowerType() != PowerType)`; the Rust unconditionally writes when `power_type != MANA`
  — behavior-identical (idempotent byte write). Bear Form (5487 @ L10) is the in-range case and
  is correct.
- `handle_shapeshift_boosts` omits the C++ `IsNeedCastSpellAtFormApply` form-ability loop,
  Track-Humanoids reactivation (Cat → 5225), Leader of the Pack (17007→24932), Heart of the
  Wild (HotWSpellId), and the Furor proc (17099/17057). All are talent-gated or >L12 — outside
  the ≤12 surface; documented in the existing handler comments, not findings here.
- Idiom translations confirmed behavior-preserving: GUID u64 → `ObjectGuid`, `SetUInt32Value`
  → `raw::values_update`/typed `update::*` encoders, manager singletons → owned `MapTask`.

# Deferred (tracked)
- None of F1-F4 appear under the UPSTREAM_SYNC "Missing — owners" list (channeled casts #49,
  hit/resist #50, talents/spellmods #51, area auras M7); those named tasks do not cover
  mount/water-breathing/stalked. F1+F2 (mounts) are therefore an **untracked gap** with no
  named owner, surfaced here for the ledger.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md partial-port note for Spells/auras claims "every aura kind the level-≤12
  ability set exercises is implemented, no-op'd with a recorded reason, or deferred to a named
  task." `SPELL_AURA_MOD_STALKED` (68, Hunter's Mark @ L6) is in the ≤12 set and is in fact
  no-op'd, and the M4I_AUDIT row 68 records the reason ("◌ minimap marker, client-side") — so
  the claim holds for it, but the "client-side" reason is imprecise (the dynamic flag is
  server-set). MOUNTED (78) and WATER_BREATHING (82) are not in the ≤12 set and have **no**
  M4I_AUDIT row at all — neither implemented nor recorded-no-op'd; the table only lists
  MOD_WATER_BREATHING (155, "◌ no drowning yet"), a different aura kind. Recommend adding
  no-op/deferred rows (with the F1/F2 mount gap given an owner) so the completeness claim is
  honest.
- M4I_AUDIT row 36 MOD_SHAPESHIFT "✔ (M4.g)": now accurate after the control-batch fix (it was
  visual-stance-only when that report was written; re-verified faithful here).
- Aura-kind constants spot-checked against SpellAuraDefines.h: MOUNTED 78 (:213),
  WATER_BREATHING 82 (:217), MOD_STALKED 68 (:203), MOD_SHAPESHIFT 36 (:171),
  MOD_INCREASE_MOUNTED_SPEED 32 (:167) — all correct; the Rust gap is the absence of the
  constants/handlers, not a value mismatch.

# Out of scope
- HandleModStealth (16) / HandleModInvisibility / HandleModInvisibilityDetect / HandleModStealthDetect:
  covered by auras__SpellAuras_control.md and auras__SpellAuras_immunity_misc.md (stealth
  apply/remove, break-on-action, strength derivation) — not re-audited here per the slice
  instruction to cross-check and skip.
- Leader of the Pack / Heart of the Wild / Furor talent procs in HandleShapeshiftBoosts —
  talent system (#51, shipped) / >L12; out of the audited form surface.
- HandleAuraWaterWalk (104), HandleAuraFeatherFall (105), HandleAuraHover — adjacent movement
  cosmetics not named in this slice (FEATHER_FALL already ◌-noted in M4I_AUDIT row 105).

# Coverage
- C++ symbols in slice: 4 named handlers in scope after cross-ref exclusion — HandleAuraMounted
  (78), HandleWaterBreathing (82), HandleAuraModStalked (68), HandleAuraModShapeshift (36) +
  the coupled MOD_INCREASE_MOUNTED_SPEED (32) speed path. Mapped via tags/impl: shapeshift (36)
  — full. Missing: MOUNTED (78), WATER_BREATHING (82), MOD_STALKED (68), MOD_INCREASE_MOUNTED_SPEED
  (32) — F1-F4.
- Delegated (wow_srp/gtker): none in this slice — UNIT_FIELD_MOUNTDISPLAYID / UNIT_DYNAMIC_FLAGS
  / UNIT_FIELD_DISPLAYID all ride the hand-written `update::*` + `raw::values_update` encoders,
  which exist and are used by adjacent systems (taxi mount, creature dynflags).
- Tests run: none (read-only). No mount/water-breathing/stalked tests exist in world-core;
  shapeshift has no dedicated test either (the control report records the same). TEST_CMD not
  invoked — findings are static (missing dispatch arms), confirmed by `rg` over the dispatch.

```markdown
