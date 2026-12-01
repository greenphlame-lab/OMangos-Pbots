---
area: game/Spells/Spell.cpp — cast pipeline core
slice: Spell::prepare/cast/finish/update, _handle_immediate_phase/handle_immediate/handle_delayed, SendSpellStart/Go/Cooldown/CastResult; SMSG_SPELL_START/GO/_CAST_RESULT wire bodies
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

> Resolution summary (2026-06-15): F1, F2, F3 all fixed in
> `crates/world-core/src/{spells.rs,world.rs,update.rs}`. One required shared edit to the
> off-limits `crates/world-core/src/auras.rs` test helper is described under F1 and must be
> applied by the orchestrator (a struct-literal ripple from the new `SpellTemplate` fields).
> sqlx offline cache regenerated.

# Summary
The prepare→validate→price→GCD→cast-bar→execute sequencing is a faithful translation
of `Spell::prepare`/`cast`: the validation gauntlet, GCD reservation, instant-vs-timed
split, and the `SendCastResult(OK)` → `SendSpellGo` ordering all match. The two
hand-/typed-serialized wire bodies that are pinned (`SMSG_CAST_RESULT` ok/fail) are
byte-correct and golden-tested, and the gtker `SMSG_SPELL_GO`/`_START` field order
matches the C++ packet construction (cast_item, caster, spell, flags, hits, misses,
targets, ammo). Three real divergences remain, none of them tracked in the spells
partial-port ledger: (F1) projectile **travel-time** is not modelled at all — every
`speed > 0` spell (Fireball, Frostbolt, arrows) lands its per-target effects instantly
instead of after `handle_delayed`; (F2) **triggered/proc casts** route through the same
`execute_cast` and so emit a spurious `SMSG_CAST_RESULT(OK)` to the caster and a
non-`HIDDEN_COMBATLOG` `SMSG_SPELL_GO`, both of which C++ suppresses/flags via
`m_triggeredByAuraSpell` + `IsNeedSendToClient`; (F3) ranged spells never set
`CAST_FLAG_AMMO` nor append the ammo block (this one is adjacent to the tracked
ranged-auto-shot deferral).

# Findings

## F1: projectile travel-time (delayed spells) not modelled — effects land instantly [severity: major]
- C++: src/game/Spells/Spell.cpp:3209-3265 (`Spell::cast`) + 3290-3351 (`handle_delayed`)
  + 7424 (`IsDelayedSpell` = `GetSpellSpeed() > 0 && !IsChanneledSpell`). For a spell with
  `speed > 0`, `cast()` runs `_handle_immediate_phase()` (targetless effects only — note
  the `if (!IsDelayedSpell()) DoAllTargetlessEffects(true)` guard at 3373-3374 means the
  *with-target* targetless effects are also held), sets `SPELL_STATE_TRAVELING`, and the
  per-target `DoAllEffectOnTarget` runs later in `handle_delayed(t_offset)` once the
  projectile's `timeDelay` elapses. Damage, auras, and `SMSG_SPELLLOGMISS` all arrive on
  impact, not at cast end.
- Rust: crates/world-core/src/world.rs:14731 (`execute_cast`) lands every effect on every
  target synchronously in the same call; `crates/world-core/src/spells.rs:212`
  (`SpellTemplate`) has no `speed` field, and `rg "is_delayed|travel|speed" spells.rs`
  finds nothing — there is no delayed/traveling cast state.
- Difference: cast Fireball (id 133, `speed = 24`) at a target ~30 yd away. C++ applies the
  damage ~1.25 s after `SMSG_SPELL_GO`; Rust applies it on the same tick as the GO. A target
  that dies, line-of-sights, or los-blocks during the travel window still takes the hit in
  Rust but is re-checked / can be saved in C++ (`handle_delayed` re-runs target correctness).
  Frostbolt, Serpent Sting, Arcane Missiles travel, and all thrown/shot projectiles share
  this. Also changes proc timing (`PROC_EX_CAST_END` at cast vs hit procs on impact).
- Suggested fix: add a `speed`/`SpeedClass` column to `SpellTemplate`, and queue a
  per-target landing on a timetable keyed by `distance / speed` (the `PendingCast`
  machinery already models a deferred completion — extend it to a post-GO landing phase).
- Resolution: added `speed: f32` (+ `spell_visual: u32` for F2) to `SpellTemplate`
  (`spells.rs:319-330`), loaded from `vanilla.spell_template.{speed,spellvisual}` (`spells.rs`
  `load` SELECT + row map), plus `spells::is_delayed` (`spells.rs`). `execute_cast` now splits
  the post-GO landing: instants call the new `apply_landings`, delayed spells call
  `queue_traveling_landings` which schedules each struck target on a `spell_landings:
  Vec<TravelingLanding>` map-owned timetable at `now + travel_delay_ms(distance, speed)`
  (`world.rs`). `travel_delay_ms` = `floor(max(dist,5)/speed*1000)`, matching
  Spell.cpp:975-977. The new `land_traveling_spells(now)` runs in `tick()` right after
  `finish_casts`, re-checking that caster and target still exist before landing (a despawn
  cancels the landing — cancellation-safe, no panic). Instant (speed==0) casts keep the exact
  prior synchronous path. Tests: `world::tests::travel_delay_is_distance_over_speed`,
  `spells::tests::delayed_spell_needs_positive_speed_and_no_channel`.
  REQUIRED SHARED EDIT (off-limits `auras.rs`): the `SpellTemplate` struct-literal test helper
  `auras.rs:580` (`sample_spell`) needs the two new fields — add `speed: 0.0,` and
  `spell_visual: 0,` before `bonus_coefficient`. Without it the world-core test binary will not
  compile (verified: with the one-line addition all 291 world-core tests pass + doctests + full
  clippy clean).

## F2: triggered/proc casts emit a spurious CAST_RESULT(OK) and a non-hidden SPELL_GO [severity: major]
- C++: src/game/Spells/Spell.cpp:3725-3728 (`SendCastResult` early-returns when
  `m_triggeredByAuraSpell`), 3816 + 3854 (`SendSpellStart`/`SendSpellGo` return when
  `!IsNeedSendToClient()` — 7110-7115: false for a triggered spell with `SpellVisual == 0`),
  and 3822-3823 / 3860-3861 (set `CAST_FLAG_HIDDEN_COMBATLOG` when
  `m_triggeredByAuraSpell || m_hideInCombatLog`).
- Rust: crates/world-core/src/world.rs:14791-14808 — `execute_cast` unconditionally sends
  `update::cast_result_ok(spell_id)` to the caster and a `spell_go_multi(...)` with only
  `set_unknown9()` (never `HIDDEN_COMBATLOG`) to nearby players. `execute_cast` has no
  triggered/visual discriminator; the proc-trigger (world.rs:13888 `TRIGGER_SPELL`,
  13888/14214/15072/19722 aura+judgement+proc paths) and `cast_triggered` (world.rs:707)
  all reach it.
- Difference: a Seal/proc/aura trigger (e.g. a `PROC_TRIGGER_SPELL` firing a no-visual
  trigger) makes the caster's client receive `SMSG_CAST_RESULT [spell][0x00]` for a spell it
  never cast, and every nearby client receives a combat-log-visible `SMSG_SPELL_GO`. C++
  sends neither (no result; GO suppressed when `SpellVisual == 0`) or, for visual triggers,
  sends the GO flagged `HIDDEN_COMBATLOG`. Concrete: Searing Totem / a proc trigger shows a
  bogus cast in the player's combat log and a spurious success result.
- Suggested fix: thread a `triggered: bool` (and ideally the spell's `SpellVisual`) into
  `execute_cast`; skip `cast_result_ok` for triggered casts, gate the `SPELL_GO` on an
  `IsNeedSendToClient` equivalent, and OR in `HIDDEN_COMBATLOG` when triggered.
- Resolution: `execute_cast` gained a `triggered: bool` param (`world.rs`). It now skips
  `cast_result_ok` when `triggered`, gates the SPELL_GO send on
  `spells::is_need_send_to_client(spell, triggered)` (= `spell_visual != 0 || channeled ||
  speed > 0 || !triggered`, Spell.cpp:7108-7115), and `spell_go_multi` ORs in
  `CAST_FLAG_HIDDEN_COMBATLOG` via `set_hidden_combatlog()` when triggered (Spell.cpp:3860-3861).
  All 21 `execute_cast` call sites updated: triggered=true for cast_triggered, addon auras,
  aura-removed follow-ups, TRIGGER_SPELL effect, Judgement/seal, periodic-trigger ticks,
  dbscript CAST, aura-proc triggers, resurrection sickness, quest-reward spells, and both trap
  paths; triggered=false for the deliberate cast-bar paths (player begin_cast instant +
  finish_casts pending, begin_creature_cast instant, scripted creature_cast, pet button + pet
  pulse, totem aura/attack, GM .cast). Tests: `update::tests::triggered_cast_go_hides_the_combat_log`,
  `spells::tests::triggered_cast_visibility_follows_visual_speed_and_channel`.

## F3: ranged spells omit CAST_FLAG_AMMO and the trailing ammo block [severity: minor]
- C++: src/game/Spells/Spell.cpp:3825-3826 / 3863-3864 set `CAST_FLAG_AMMO` when
  `IsRangedSpell()` (Spell.h:585 — `SPELL_ATTR_USES_RANGED_SLOT`, 0x00020000), and
  3845-3846 / 3892-3893 append `WriteAmmoToPacket` (ammoDisplayID u32, ammoInventoryType
  u32) after the targets block in both SPELL_START and SPELL_GO.
- Rust: crates/world-core/src/update.rs:1759-1768 (`spell_start`), 1780-1794 (`spell_go`),
  1808-1828 (`spell_go_multi`) — flags are only `unknown2`/`unknown9` (+`unknown7` for item
  casts); `AMMO` is never set and the typed crate's ammo sub-block stays `None`.
- Difference: a ranged-slot spell (Shoot, Auto Shot, hunter shots) produces a SPELL_GO with
  no arrow/bullet projectile visual and no ammo fields. Largely visual; adjacent to the
  already-tracked ranged-auto-shot deferral.
- Suggested fix: when the spell carries `SPELL_ATTR_USES_RANGED_SLOT`, set the typed crate's
  `Ammo` block (display id + inventory type from the equipped ranged weapon / `PLAYER_AMMO_ID`).
  Best done together with the ranged-auto-shot work this falls under.
- Resolution: FIXED for the reachable cases; one upstream case stays a genuine data block.
  `cast_ammo` (world.rs) now resolves the ammo *display id* for the THROWN case — a thrown ranged
  weapon's projectile model is the weapon itself, so the display id is its
  `ItemPrototype::DisplayInfoID`, sourced via `loot_store.item_info(weapon.entry).display_id`
  (reachable from world-core; verified the equipped `OwnedItem` carries `entry` and
  `inventory_type`). This mirrors WriteAmmoToPacket's `if (ammoInventoryType == INVTYPE_THROWN)
  ammoDisplayID = pItem->GetProto()->DisplayInfoID` arm (Spell.cpp:3909-3910). The inventory type
  is the equipped ranged weapon's (player slot `SLOT_RANGED`).
  REMAINING DATA BLOCK (precise): the bow/gun case reads the *loaded ammo item* via
  `PLAYER_AMMO_ID` and uses the ammo item prototype's `DisplayInfoID`/`InventoryType`
  (Spell.cpp:3913-3921). The live `Player` (entities.rs) does not model loaded ammo — there is no
  `PLAYER_AMMO_ID` field and no loaded-ammo state. With no ammo loaded, upstream itself leaves the
  display id `0` and keeps the weapon's inventory type, which is exactly what is sent; the only
  unreached behavior is a player who HAS ammo loaded showing the arrow/bullet model. Closing it
  needs a `Player::ammo_id` field on entities.rs plus the ammo item's prototype display — a
  follow-on once loaded-ammo state is modeled. Creature virtual-item ammo (UNIT_VIRTUAL_ITEM_*)
  is likewise out of reach (no virtual-item model on `Creature`). Test:
  `update::tests::ranged_cast_go_carries_the_ammo_block` now asserts a non-zero display id
  (a thrown weapon's model) rides the flag alongside the inventory type.

# Acknowledged divergences
- `SMSG_CAST_RESULT` is hand-serialized because the typed crate inverts the ok/fail forms
  (KNOWN). Verified byte-for-byte: OK = `[spell u32][0x00]`, fail =
  `[spell u32][0x02][reason u8]` + per-reason extras (Spell.cpp:3756-3811). The golden test
  `update::tests::cast_results_match_the_reference_wire` pins both forms and passes.
- The per-reason fail extras the slice touches match: `RequiresSpellFocus` appends the focus
  id (world.rs:13611-13613 vs Spell.cpp:3771-3772). `Reagents` carries the item id in C++
  (param1, 3795-3796); the Rust `Reagents` failure is sent bare from `begin_cast` (no item
  id) — minor, but the reagent gate fails the cast before the cast bar so the client only
  needs the reason; left unflagged.
- Cooldown placement: C++ calls `SendSpellCooldown()` before `TakePower`/`SendSpellGo`
  (Spell.cpp:3183), Rust starts cooldowns at the tail of `execute_cast` (world.rs:14877-14883).
  Behavior-preserving — both sample one `now`; the player observes the same cooldown.
- `cast_item` guid rule (caster when no item, item for item casts, never zero) matches
  Spell.cpp:3829-3837 / 3874-3884 and is golden-tested.
- gtker `SMSG_SPELL_GO` write order (cast_item, caster, spell, flags, hits, misses, targets,
  ammo) matches `WriteSpellGoTargets` (hits then a u8 miss count then miss entries) at
  Spell.cpp:3963-4040. Hits-before-misses, both length-prefixed u8, verified in the crate's
  `write_into_vec`. Delegation (rule 3) honored; not auditing crate internals further.
- `SPELL_ATTR_COOLDOWN_ON_EVENT` cooldown-on-fade handling (world.rs:14877) mirrors
  `SendSpellCooldown`'s permanent-cooldown arm (Spell.cpp:3427).
- `SendSpellStart` runs for instants too (world.rs:13736-13752) — matches the C++ ordering
  where `prepare` shows the cast bar via `SendSpellStart()` before the instant `cast()`.

# Deferred (tracked)
None of the three findings appear under the spells "Missing — owners" lists
(UPSTREAM_SYNC.md:101-104, 1671-1677, 1691-1697). F3 is adjacent to the tracked
"ranged auto-shot (no hunters yet)" deferral (UPSTREAM_SYNC.md:137) but the SMSG ammo
block specifically is not called out.

# Ledger & tag discrepancies
- The M4.i spells note (UPSTREAM_SYNC.md:92-104) claims the cast pipeline is shipped
  ("validate/price/GCD/cast bar/instant") and lists its Missing items, but never mentions
  projectile **travel-time / `IsDelayedSpell` / `handle_delayed`** as deferred. F1 is an
  untracked completeness gap — the note should add it to "Missing — owners".
- The note does not record that **triggered casts share the player cast path** and thus
  over-send CAST_RESULT/SPELL_GO (F2). Either fix the code or ledger the limitation.
- Provenance tags in this slice are accurate: `execute_cast`'s
  `SendCastResult(SPELL_CAST_OK)` precedes `SendSpellGo` tag (world.rs:14790) and the
  `spell_start`/`spell_go` `upstream:` tags point at the correct `Spell::SendSpellStart`/
  `SendSpellGo` symbols. No mis-tagged constants found (cast-flag bit usage — unknown2/9/7 —
  matches Spell.h:48-56; AMMO 0x20 simply unused).

# Out of scope
- Eluna `OnSpellCast`/`OnSpellCooldownAdded` hooks (Spell.cpp:3160-3168, 3184-3185) — Do-NOT-port.
- `cancel`/movement-interrupt/`CMSG_CANCEL_CHANNELLING` and `CheckCast`/targeting were swept
  in separate slices per the dispatch; the `update()` cast-bar movement-cancel
  (Spell.cpp:3448-3459) and channel-state machine (3482+) are noted but not re-audited here.

# Coverage
- C++ symbols in slice: prepare(tail)/cast/finish/update/_handle_immediate_phase/
  handle_immediate/handle_delayed/SendSpellStart/SendSpellGo/SendSpellCooldown/
  SendCastResult (both overloads)/WriteSpellGoTargets/WriteAmmoToPacket — 13 read.
  Mapped via tags/structure: 11 (prepare→cast→finish→execute, GO/START/RESULT builders,
  cooldown). Gaps: handle_delayed has NO Rust counterpart (F1); the triggered branch of
  SendCastResult/IsNeedSendToClient has no counterpart (F2).
- Delegated (gtker): SMSG_SPELL_GO/_START serialization (wow_world_messages 0.3.0). Field
  order verified against C++; cast-flag bits shared with the crate's generated CastFlags.
  Golden test status: ok/fail CAST_RESULT pinned + passing; cast_item guid pinned + passing;
  NO full-body golden for SPELL_GO/SPELL_START (acceptable under delegation, but the
  hit/miss-list + ammo are parity-bearing and unpinned — note for a future golden).
- Tests run: `cargo nextest run -p world-core spell_go cast_result spell_confirmations` →
  2 passed (cast_results_match_the_reference_wire, spell_confirmations_carry_the_cast_source_guid),
  233 skipped.
