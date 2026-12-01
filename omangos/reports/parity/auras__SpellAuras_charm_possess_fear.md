---
area: auras
slice: SpellAuras.cpp charm/possess handlers — HandleModCharm (6), HandleModPossess (2), HandleModPossessPet (128), HandleModConfuse (5), HandleModFear (7), HandleFeignDeath (66); HandleModPacify/PacifyAndSilence cross-checked (covered by control report, skipped)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F4 verified resolved 2026-08-03 — charm/possess, feign death, the confuse/fear threat suppression and the server-driven player flee all landed; F5 filed open that pass — the damage-interruptible-stun leg of HandleSuppressed)
checked: 2026-06-15
---

# Summary
This slice covers the mind-control / forced-movement aura handlers. Charm (6),
Possess (2), Possess-Pet (128), and Feign-Death (66) are **entirely
unimplemented** in the Rust port: there is no aura-kind constant, no dispatch
arm, no `UNIT_FIELD_CHARMEDBY` write, no charm-info action bar, and no
faction/control swap anywhere (grep for charm/possess/feign across the workspace
finds only unrelated content lore and a dormant feign-death mirror-timer slot).
Confuse (5) and Fear (7) **are** implemented and are faithful on the movement
side — the control report's F1 fix drives confused-wander and fear-flee for
creatures, and the CC flag bits/cast-interrupt for both — but both upstream
handlers also call `getHostileRefManager().HandleSuppressed(apply)`, and the
Rust `threat_suppressed` set is fed **only** by school immunity, so a
feared/confused unit is not suppressed as a threat target for other creatures
(the threat-redirect half of these handlers is missing). A feared/confused
*player* additionally keeps full client control (no server-driven MoveFleeing).
Per the KNOWN note, only Fear has a live in-range exerciser (Scourge-Invasion
SPELL_FEAR 12542 cast on players, plus warlock Fear 5782 @ L8); charm/possess/
feign have no current Rust consumer and are recorded with severity, not silently
passed. Verdict: MISSING for the charm/possess/feign half of the slice;
the confuse/fear half is DIVERGENT on threat-suppression only.

# Findings

## F1: Charm / Possess / Possess-Pet auras entirely unimplemented [severity: major]
- C++: SpellAuras.cpp:2188 `HandleModPossess`, :2258 `HandleModPossessPet`,
  :2282 `HandleModCharm`, :2332 `HandleAoECharm` — on apply: `BreakCharmOutgoing`,
  `TakePossessOf`/`TakeCharmOf(target, GetId())`, then an owner-only values
  update pushed to the player caster (`UF_FLAG_OWNER_ONLY`), which carries the
  client `UNIT_FIELD_CHARMEDBY` / charm-info action bar; on remove `Uncharm`.
  TakeCharmOf swaps faction, sets `UNIT_FLAG_POSSESSED`/`PLAYER_CONTROLLED`,
  builds the `CharmInfo` action bar, redirects the victim's combat, and (for
  player casters) sends `SMSG_CLIENT_CONTROL_UPDATE`.
- Rust: MISSING. Tags searched: `upstream:.*HandleModCharm`,
  `upstream:.*HandleModPossess`, `charm`, `possess`, `CHARMEDBY` —
  no aura-kind constant (2/6/128 absent from crates/world-core/src/auras.rs),
  no arm in the aura dispatch loop (world.rs:30242 `match kind`), no
  `UNIT_FIELD_CHARMEDBY` writer (only `UNIT_FIELD_SUMMONEDBY`=12 exists at
  world.rs:18296/19932 for pets). The only "charm" hits are an SQL column and
  a comment.
- Difference: A Mind Control (605), Subjugate, Enslave Demon, or any creature/
  EventAI charm/possess cast lands the aura in the book but produces **no**
  observable effect: no faction swap, the victim keeps attacking its own
  faction's target, the caster gets no control bar, and the client never sees
  `UNIT_FIELD_CHARMEDBY`. Concrete: priest Mind Control (605, @ L10) on a
  creature does nothing; the Scarlet/various EventAI charmers likewise.
- Suggested fix: this is a subsystem (CharmInfo + control-update wire + faction/
  threat redirect), correctly deferred to M7 per the ledger. Recorded as a
  finding for completeness because the M4.i row text and the control report's
  "Out of scope" both treat it as out-of-level-band rather than a tracked gap;
  see Ledger discrepancies. Do NOT implement here.
- Resolution: charm/possess were entirely absent; they are implemented now, so the M7 deferral this finding recommended is moot. `handle_charm` (`crates/world-core/src/world.rs`, tagged `Aura::HandleModCharm` / `Aura::HandleModPossess`) resolves the master from the live aura and calls `take_charm_of` (`Unit::TakeCharmOf`), which does `end_attack`, `interrupt_cast`, `threat_state::clear_threat_for` plus eviction from every other creature's table, the master's faction onto a charmed creature (`set_creature_faction`) or `charm_faction` onto a charmed player, `broadcast_guid_field(charmed, UNIT_FIELD_CHARMEDBY, master)` and `(master, UNIT_FIELD_CHARM, charmed)` — field indices 10 and 6, i.e. `0x04 + OBJECT_END(6)` and `0x00 + OBJECT_END`, checked by number against `UpdateFields.h:68,70` — `UNIT_FLAG_PLAYER_CONTROLLED` (0x8) and `UNIT_FLAG_POSSESSED` (0x01000000) via the read-modify-write `set_unit_flag_bit`, the possess action bar through `possess_bar_spells` (`CharmInfo::InitPossessCreateSpells`), and `send_client_control` hand-serializing `SMSG_CLIENT_CONTROL_UPDATE` (0x159, `Opcodes.h:383`). Removal runs through `uncharm`, with `revert_charm_if_ended` covering the creature case that `on_aura_removed`'s player-only gate would otherwise strand. The dispatch arm covers all four kinds — `AURA_MOD_CHARM` 6, `AURA_AOE_CHARM` 177, `AURA_MOD_POSSESS` 2, `AURA_MOD_POSSESS_PET` 128, each matching `SpellAuraDefines.h:61,312,44,263`. Pinned by `possess_action_bar_carries_the_charm_spells` (`cargo nextest run -p world-core` green 2026-08-03). Live DB 2026-08-03: 66 spells carry one of the four charm auras.

## F2: Feign Death aura unimplemented [severity: minor]
- C++: SpellAuras.cpp:2382 `HandleFeignDeath` — on apply, for player-controlled
  targets rolls a per-attacker resist (`CalculateSpellMissChance`), on success
  `InterruptSpellsCastedOnMe()`, then `SetFeignDeath(true, …)`: sets
  `UNIT_FLAG2_FEIGN_DEATH` (and dynflag dead), drops the unit off every
  attacker's target via `IsOfflineTarget`/`IsFeigningDeathSuccessfully`, and
  stops combat; on remove `SetFeignDeath(false)`.
- Rust: MISSING. Tags searched: `upstream:.*HandleFeignDeath`, `feign` —
  the only matches are environment.rs (a **dormant** `TimerType::FeignDeath`
  mirror-timer slot, explicitly "feign death is not modelled", env.rs:93/427)
  and two world.rs comments (33867 sitting/feign melee-crit note; 34713 "feign
  death is not modelled"). No aura kind 66, no dispatch arm, no
  `IsFeigningDeathSuccessfully` equivalent in threat selection.
- Difference: A hunter's Feign Death (5384) or a creature feign (many mobs use
  it to drop combat) leaves the caster fully in combat — attackers keep
  targeting it, casts on it are not interrupted, and it is never dropped as an
  offline target. The threat loop (world.rs:23256) has no offline/feign branch.
- Suggested fix: model `SetFeignDeath` (UNIT_FLAG2 + a `feigning` set consulted
  in `select_threat_targets` like `threat_suppressed`, plus
  `InterruptSpellsCastedOnMe`). No in-range player exerciser at ≤12; record
  severity minor. Do NOT implement here.
- Resolution: FIXED — **the headline was FALSE and nothing was re-implemented.** `handle_feign_death`
  already did the dynflag, `end_attack`, `interrupt_cast`, the threat wipe and creature re-target. The
  five genuinely-missing items all landed, plus a sixth found in the same function:
  the last-aura guard (`SpellAuras.cpp:2390`); the per-attacker resist roll over NON-player-controlled
  attackers (`:2394-2415` -> `Unit::CalculateSpellMissChance`); `InterruptSpellsCastedOnMe` on success
  (`Unit.cpp:12123` — spells aimed AT the feigner, the opposite direction from the `interrupt_cast`
  already present); `SendFeignDeathResisted` + `AttackStop` on failure (`SMSG_FEIGN_DEATH_RESISTED`
  0x2B4, `Opcodes.h:730`); and the NPC arm asymmetry — upstream zeroes threat and takes references
  OFFLINE (recoverable) where the port WIPED the table, which also meant `!apply` restored nothing.
  Sixth item, a NEW divergence in the same function: `handle_feign_death` wrote the WHOLE
  `UNIT_DYNAMIC_FLAGS` word where upstream does `SetFlag`/`RemoveFlag`, so feigning clobbered a
  co-held lootable / tapped / track-unit / specialinfo bit and lifting it zeroed them all — a hunter
  feigning while carrying Hunter's Mark dropped that bit for every observer. Now derived and merged
  per-observer via `stored_dynamic_flags` + `broadcast_dynamic_flags`. Same bug class the
  `set_unit_flag_bit` read-modify-write was introduced for on the `UNIT_FIELD_FLAGS` side.
  Field index 143 confirmed BY NUMBER (`0x89 + OBJECT_END` = absolute `0x8F`), precisely because of
  the two-constants hazard.
  The resist roll required `IsFeigningDeathSuccessfully` to be distinct from "has the aura", since
  upstream sets the dynflag BELOW the success branch — new `ThreatState::feigning` set, and
  `can_attack_on_sight` now reads it instead of the aura, matching `Relations.cpp:1153`. The melee
  auto-crit rule keeps reading the aura, which is correct: that one is `IsFeigningDeath()`.
  `creature_victim_lost` gained a `!suppressed` filter, or a feigning NPC gets re-picked off its own
  zeroed-but-retained reference; upstream's `SelectHostileTarget` walks online references only.
  Completeness verified by measurement rather than assumed: all six aura-66 rows (1864, 5223, 5384,
  8226, 8359, 19822) are `dmgclass 0` with `attributesex3 = 0`, so only the magic branch of
  `CalculateSpellMissChance` is reachable.
  Five tests, each seen RED and each individually mutation-checked — the first red run was itself
  re-verified after `aura_state::add_aura` turned out to silently not apply the aura.
- Recorded, not fixed: an NPC's feign is never LIFTED through this path, because `on_aura_removed`
  gates the whole side-effect dispatch on `holder.is_player()`. Pre-existing and wider than feign.
- Bot hazard: nothing hangs and no new BT state is needed. `tick_threat_dump` returns Success on a
  successful CAST and never inspects the feign state, so a resist is invisible to it; the aura still
  applies (upstream applies it either way), so the leave-combat cleanup still finds and cancels it —
  no hunter stuck lying down. The observable is that threat is not dumped, the mobs keep hitting, and
  the leaf returns Failure on the 30 s cooldown — the same "the dump just didn't work" a live client
  shows. ~4% against an even-level mob. The one behaviour that changes IS correct: a resisted bot is
  no longer hidden from on-sight aggro.

## F3: Confuse/Fear do not suppress the unit's hostile references (threat redirect) [severity: minor]
- C++: SpellAuras.cpp:2365 (`HandleModConfuse`) and :2379 (`HandleModFear`) both
  call `GetTarget()->getHostileRefManager().HandleSuppressed(apply)`
  (HostileRefManager.cpp:214). With `immunity=false` this sets every hostile
  reference *to* the confused/feared unit to `STATE_SUPPRESSED`; on remove it
  un-suppresses only references whose source no longer `IsSuppressedTarget`
  (Unit.cpp:9249 — confused, fear+FLEEING, interruptible-stun, or
  damage-immune). The same `HandleSuppressed(apply)` runs from the stun handler
  for a damage-interruptible stun (SpellAuras.cpp:2478/2506).
- Rust: crates/world-core/src/world.rs — `threat_suppressed`
  (world.rs:10084) is inserted/removed **only** in
  `handle_school_immunity_side_effects` (world.rs:30418/30420). The
  confuse/fear/stun arm of the aura dispatch (world.rs:30257-30309) never
  touches it. `select_threat_targets` (world.rs:23273/23304) honours
  `threat_suppressed` correctly, but confuse/fear never feed it.
- Difference: While unit A is feared/confused, other creatures whose top threat
  is A should temporarily stop selecting A and pick the next victim (or hold).
  In Rust they keep A as their victim. Note: A's *own* aggro is already handled
  separately — `crowd_controlled` (world.rs:30874) stops A swinging and drives
  its flee/wander — so the visible gap is only the *redirect of other
  attackers' threat away from A*. Concrete: two mobs on a player; the player
  Fears mob A — mob B (and anyone with A as top threat) should re-evaluate; in
  Rust their selection is unchanged. Low impact at ≤12 (few multi-mob fear
  scenarios) hence minor.
- Suggested fix: in the confuse/fear (and damage-interruptible-stun) apply/remove
  arm, mirror `HandleSuppressed`: insert/remove the holder in `threat_suppressed`,
  guarding removal with an `IsSuppressedTarget`-equivalent re-check
  (still confused / still FLEEING+fear / still interruptible-stun / still
  damage-immune) so an overlapping CC keeps the suppression.
- Resolution: the confuse/fear half is done. The `AURA_MOD_CONFUSE | AURA_MOD_FEAR` leg of the CC arm in `aura_side_effects` (`crates/world-core/src/world.rs`) inserts the holder into `sim.threat_state.suppressed` on apply and removes it on fade only when `unit_suppresses_threat` — the `Unit::IsSuppressedTarget`-equivalent re-check over school immunity, `AURA_DAMAGE_IMMUNITY` (40), fear and confuse — no longer holds, which is `getHostileRefManager().HandleSuppressed(apply)`; victim selection already honoured the set (`crates/world-core/src/world/threat_state.rs`), and the school/damage-immunity handlers feed the same set. Aura ids 5 and 7 confirmed by number against `SpellAuraDefines.h:60,62`. NOT closed by this bullet and filed separately as `#F5`: the third caller of `HandleSuppressed` — `HandleModStun`'s `AuraInterruptFlags & AURA_INTERRUPT_FLAG_DAMAGE` arm (`SpellAuras.cpp:2478/2506`) — and the matching `UNIT_FLAG_STUNNED && HasDamageInterruptibleStunAura` clause of `IsSuppressedTarget` (`Unit.cpp:9259`) are still missing.

## F4: Feared/confused player retains client control (no server-driven flee) [severity: minor]
- C++: Unit.cpp:10297 `SetFleeing` / :10262 `SetConfused` rebuild the motion
  master (`MoveFleeing`/`MoveConfused`) for any unit including players, taking
  movement control away from the client for the aura's duration.
- Rust: world.rs:30842-30862 — for a player, `refresh_cc_state` only sends the
  FLEEING/CONFUSED flag word (and a MOVE_ROOT/UNROOT for stun/root); the
  creature flee/wander generator (`refresh_creature_cc_movement`,
  world.rs:30871) is reached **only** in the `else` (non-player) branch. A
  feared/confused player is flagged but still fully self-driven.
- Difference: A player hit by Scourge-Invasion Fear (12542) or warlock Fear
  (5782) sees the FLEEING flag but keeps walking wherever they choose, instead
  of being run around by the server. The cast-interrupt and the cast-prevention
  gates (begin_cast, world.rs:13574/14102) still fire, so the player can't cast,
  but they are not displaced. Faithful player-fear needs server-driven movement
  the engine does not yet do for players.
- Suggested fix: drive player flee/confuse movement (the M4 player-CC-movement
  gap). At ≤12 this is observable for Fear specifically; record minor. Likely a
  larger movement-authority change — do NOT implement here.
- Resolution: a feared or confused player is now server-driven. `refresh_cc_state` (`crates/world-core/src/world.rs`) computes `driven = !stunned && !rooted && (confused || self.sim.aura.is_fleeing(unit))` for a player and branches with confusion winning over fear: confusion goes to `motion_state::start_confused_motion` (the fixed-origin random generator), pure fear to the `player_cc` leg loop — `start_player_cc_leg` picks `flee_destination` (~20 yd directly away from the nearest hostile, ground-snapped), sends `update::create_run_move` to the player and every nearby observer, advances the authoritative position and re-arms on the leg's travel time, while `advance_player_cc` drives it leg-to-leg from the tick and stun/root/death/the fear lifting ends it. That is `SetFleeing` / `SetConfused` rebuilding the motion master for any unit, players included, which is exactly what the finding said the engine did not do. The report's cited lines (world.rs:30842-30862) are stale; the creature branch is untouched at `refresh_creature_cc_movement`.

## F5: a damage-interruptible stun does not suppress the holder's hostile references [severity: minor]
Filed 2026-08-03 while auditing `#F3`, which fixed the confuse/fear leg of the same upstream call and
explicitly left this one open (the ledger row for `#F3` records it as "the only residue").
- C++: `Aura::HandleModStun` (`Spells/SpellAuras.cpp:2478` on apply, `:2506` on remove) calls
  `target->getHostileRefManager().HandleSuppressed(apply)` whenever the stun spell carries
  `AURA_INTERRUPT_FLAG_DAMAGE` (`SpellDefines.h:363` = `0x00000002`) — the "breaks on damage" crowd
  control: Sap, Gouge, Sleep, Hibernate, Freezing Trap, Seduction. `Unit::IsSuppressedTarget`
  (`Entities/Unit.cpp:9259`) carries the matching clause,
  `HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_STUNNED) && HasDamageInterruptibleStunAura()`, so the
  suppression survives a fear/confuse fading off the same unit.
- Rust: the CC arm of `aura_side_effects` (`crates/world-core/src/world.rs`) inserts into
  `sim.threat_state.suppressed` only for `AURA_MOD_CONFUSE | AURA_MOD_FEAR`; there is no stun leg,
  and `unit_suppresses_threat` (the port's `IsSuppressedTarget`) tests school immunity,
  `AURA_DAMAGE_IMMUNITY` (40), fear and confuse but not the interruptible stun. `rg` for
  `AURA_INTERRUPT_FLAG_DAMAGE`/`0x0000_0002` in the aura dispatch finds only the damage-interrupt
  purge, not a suppression call.
- Difference: while a mob is Sapped/Gouged/Sheeped, other creatures that had it as their top threat
  keep selecting it, where upstream makes them re-evaluate; and a unit that is BOTH feared and
  interruptibly stunned un-suppresses the moment the fear ends, because the re-check cannot see the
  stun.
- Reachability (live DB 2026-08-03): 73 spells combine `aurainterruptflags & 2` with a
  `SPELL_AURA_MOD_STUN` (12) effect — Sap 2070/6770, Gouge 1776/1777, Sleep 700/1090,
  Hibernate 2637, Freezing Trap Effect 3355, Seduction 6358 among them; 564 of 21,813 characters
  know at least one of that set.
- Suggested fix: add the stun leg to the same dispatch arm, gated on the spell's
  `AURA_INTERRUPT_FLAG_DAMAGE` bit rather than on the aura kind alone, and add the
  `UNIT_FLAG_STUNNED && has a damage-interruptible stun aura` clause to `unit_suppresses_threat` so
  the removal re-check matches `IsSuppressedTarget` term for term.
- Owner slice: `crates/world-core/src/world.rs` (`aura_side_effects`, `unit_suppresses_threat`).
- Resolution: fixed — and the finding's remedy **alone would have made things worse**. The stun leg is
  in, gated on the spell's `AURA_INTERRUPT_FLAG_DAMAGE` rather than the aura kind, and
  `unit_suppresses_threat` carries the `IsSuppressedTarget` clause.
  The trap: `on_aura_removed` (`aura_state.rs:1976`) gates the whole remove-side dispatch on
  `holder.is_player()`. Applying the suggested fix as written would have suppressed a **sapped
  creature** on apply and never un-suppressed it — stranded off every threat list permanently. The
  un-suppress had to move ahead of that gate, using the same idiom as the Beast Lore / Hunter's Mark
  removals already there.
- That vacuity was proved, not reasoned about: the first RED showed the fear-removal assertion passing
  with a creature holder **because no remove-side handler ran at all**.
- Live: **73 spells** combine `aurainterruptflags & 2` with a `MOD_STUN` effect — Sap 6770, Gouge 1776
  (stun on `effectapplyauraname3`), Sleep 700, Hibernate 2637, Freezing Trap 3355, Seduction 6358,
  each verified row by row.
- Non-vacuity probe on the final state: deleting the `IsSuppressedTarget` stun clause fails exactly
  one assertion — *"IsSuppressedTarget still sees the damage-interruptible stun when the fear fades"*.
- Deliberately NOT done: `unit_suppresses_threat`'s fear clause is missing the `UNIT_FLAG_FLEEING`
  conjunct (`AURA_PREVENTS_FLEEING` can clear the flag while the aura holds). Pre-existing, outside
  this finding.

# Acknowledged divergences
- Confuse (5) / Fear (7) creature movement: faithful — `refresh_creature_cc_movement`
  (world.rs:30871) drives confused-wander (radius leg, prior wander saved/restored
  via `confused_wanderers`) and fear-flee (`flee`/`flee_in_place`), confused > fleeing
  priority, matching `MoveConfused`/`MoveFleeing`. (Fixed under control report F1.)
- Confuse/Fear CC flag bits (UNIT_FLAG_CONFUSED 0x400000, FLEEING 0x800000) set via
  `cc_flag_word` and pushed through `raw::values_update` (world.rs:30820-30831) —
  matches the `SetFlag(UNIT_FIELD_FLAGS, …)` in SetConfused/SetFleeing.
- Confuse/Fear interrupt the holder's in-progress cast on apply (world.rs:30277-30293)
  — matches the `CastStop` in SetConfused/SetFleeing.
- Confuse/Fear cast-prevention gates (begin_cast: world.rs:13574 confused,
  14099-14102 confused/feared reasons) — faithful to `CheckCasterAuras`.
- Pacify (25) / PacifyAndSilence (60): covered and confirmed by
  reports/parity/auras__SpellAuras_control.md (composed in `refresh_cc_state`);
  not re-audited here per the slice's de-overlap instruction.
- Idiom translations: GUID u64 → `ObjectGuid`, manager singleton →
  owned `threat`/`combat`/`threat_suppressed` maps, ByteBuffer → `raw::values_update`
  / wow_world_messages — behavior-preserving.

# Deferred (tracked)
- Charm (6), Possess (2), Possess-Pet (128): the charm subsystem (CharmInfo +
  faction/control swap + `SMSG_CLIENT_CONTROL_UPDATE`) is named for **M7** in
  MEMORY (groups-subsystem / "the persistent stable arrives with M7",
  world.rs:10345). F1 is therefore tracked-deferred, not an untracked gap —
  but see the ledger note: the M4.i/control-report text frames it as
  "outside the ≤12 surface", which understates that it is a deliberate M7
  subsystem deferral.

# Ledger & tag discrepancies
- The control report (auras__SpellAuras_control.md, "Deferred"/"Out of scope")
  lists Charm/Possess/Possess-Pet as "unimplemented but outside the level-≤12
  ability set — not findings". That is true for the player ability band, but
  Mind Control (605) is L10 and in band, and EventAI/creature charmers exist;
  the cleaner statement is "deferred to the M7 charm subsystem". Recommend the
  UPSTREAM_SYNC partial-port note for Spells/auras add charm/possess/feign-death
  to its "Missing — owners" list with the M7 owner, so they read as tracked
  deferrals rather than band-exclusions.
- Feign Death (66): not mentioned in M4I_AUDIT or the control report at all,
  yet environment.rs carries a dormant `TimerType::FeignDeath` slot. The ledger
  should note feign-death the aura is unmodelled (only the client mirror-timer
  enum slot exists, inert).
- Aura-kind dispatch values verified against SpellAuras.cpp:63-189:
  POSSESS=2, CONFUSE=5, CHARM=6, FEAR=7, FEIGN_DEATH=66, POSSESS_PET=128.
  The Rust constants present (CONFUSE=5 auras.rs:32, FEAR=7 auras.rs:34) match;
  2/6/66/128 are simply absent (consistent with the handlers being unported).

# Out of scope
- Eluna charm/possess/feign wrappers — do-NOT-port.
- The faction/control-swap and `CharmInfo` action-bar wire belong to the M7
  charm subsystem, not this aura audit.

# Coverage
- C++ symbols in slice: 6 (HandleModPossess, HandleModPossessPet, HandleModCharm,
  HandleModConfuse, HandleModFear, HandleFeignDeath) + HandleAoECharm noted.
  Mapped via implementation: 2 (Confuse, Fear — movement + flags + interrupt,
  minus threat-suppression F3 and player-movement F4). Missing entirely:
  Charm, Possess, Possess-Pet, Feign-Death (F1/F2). Pacify/PacifyAndSilence
  cross-checked to the control report and excluded per de-overlap.
- Delegated (gtker): none new in this slice. SMSG_FORCE_MOVE_ROOT/UNROOT used by
  the stun/root path (not charm/fear) via wow_world_messages; SMSG_CLIENT_CONTROL_UPDATE
  (the charm/possess control hand-off) is not wired — would be needed for F1.
- Tests run: none (read-only). No charm/possess/confuse/fear/feign-named tests
  exist in world-core (consistent with the control report's "0 dedicated CC
  tests"); TEST_CMD not executed.
