---
area: spells
slice: SMSG_SPELL_GO target list + cast flags, channel start/update, play-spell-visual
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F1-F8 all FIXED — F1/F2/F3/F4/F5/F7/F8 re-verified against today's source, the
  oracle and a green test run 2026-08-03; F9 OPEN — the port emits no SMSG_SPELL_START for a triggered
  cast at all, which is what leaves F6's flag unreachable. F9 was filed as a SECOND `## F7:` and is
  renumbered here so the id is unique)
checked: 2026-06-16
rechecked: 2026-08-01 (combat_wire.rs + cast_state.rs + aura_state.rs + world.rs pass: the
  hand-serialized SPELL_GO landed, the reflect byte with it, and both channel-cancel sites)
swept: 2026-08-01 (whole of crates/world-core/src/update/combat_wire.rs vs the oracle's combat-log writers)
---

# Summary
The core question — "does SMSG_SPELL_GO carry the full hit AND miss target lists with
per-target miss reasons?" — answers YES. `spell_go_multi` (crates/world-core/src/update.rs:1949)
builds both the hit-guid array and the miss array (`SpellMiss { target, miss_info }`), and the
call site (world.rs:17043) feeds it the real `hit_targets` and `missed` vectors assembled by the
resolver. The wire layout is delegated to wow_world_messages' typed `SMSG_SPELL_GO`, whose body
order (packed cast_item, packed caster, spell, u16 flags, u8 hit-count, hit guids, u8 miss-count,
miss entries, SpellCastTargets) matches `Spell::SendSpellGo`/`WriteSpellGoTargets` exactly, as do
the channel messages (MSG_CHANNEL_START spell+duration / MSG_CHANNEL_UPDATE time; opcodes
0x139/0x13A) and UNIT_CHANNEL_SPELL=144. Three real divergences remain: a missing observer-facing
interrupt packet (SMSG_SPELL_FAILURE), an unset `CAST_FLAG_PERSISTENT_AA` bit on persistent-area
casts, and a missing reflect-result byte in the typed SpellMiss model (latent — never exercised
because the resolver never emits a REFLECT miss in this slice).

**2026-08-01 recheck.** F2 is FIXED (overtaken; re-verified bit-for-bit). F1 is PARTIAL — the
timed-cast arm now broadcasts SMSG_SPELL_FAILURE/SMSG_SPELL_FAILED_OTHER, but the channel-cancel arm
of `Spell::cancel` still does not; that arm is a `world.rs` edit. F3's "latent" qualifier is
**REFUTED**: `execute_cast_inner` *does* push `SpellMissInfo::Reflect` into the miss list
(`cast_state.rs:1099-1102`) and 8 creature entries / 47 live spawns carry reflect auras, so every
reflected cast emits a SPELL_GO one byte short today. Severity raised to major; the fix is in
`crates/update/combat_wire.rs`, outside that dispatch's ALLOWED_FILES.

**2026-08-01 sweep (this dispatch).** F3's short frame is now *measured*, not inferred — 28 bytes
where upstream writes 29, transcript under F3 — but it still cannot land: the byte can only come
from a hand-serialized body, and the three SPELL_GO **send** sites that would have to switch to one
(`world/cast_state.rs:1162`, `world/cast_state.rs:1354`, `world.rs:29238`) are in files held by
other agents. Exact relay diff at the end of F3. Sweeping the rest of `combat_wire.rs` against the
oracle — the whole point being that a byte-count bug in this file is invisible until something
desyncs — turned up **two more** defects, both fixed and pinned here: every melee swing was tagged
Holy (**F4**, the school mask written where the wire wants the school index) and a >255-target
SMSG_SPELL_GO wrapped its count byte instead of clamping (**F5**, 300 hits announced 44). Two
flag-level gaps found in the same pass are blocked on the same held files (**F6**, **F7**).

# Findings

## F1: SendInterrupted (SMSG_SPELL_FAILURE) not broadcast on cancel/interrupt [severity: major]
- C++: src/game/Spells/Spell.cpp:3025-3027 and 3045-3048 (`Spell::cancel`) — on every cancel path
  the server sends BOTH `SendInterrupted(SPELL_FAILED_INTERRUPTED)` (Spell.cpp:4042 — a
  `SMSG_SPELL_FAILURE` packed-guid+spellId+u8 result, then `SMSG_SPELL_FAILED_OTHER`, both via
  `SendMessageToSet(data, true)` i.e. to ALL nearby observers) AND, only when `sendInterrupt`,
  `SendCastResult` (to the caster alone).
- Rust: crates/world-core/src/world.rs:18333 `interrupt_cast` — sends only
  `SMSG_CAST_RESULT` fail to the caster (cast_result_fail / CastFailureReason::Interrupted).
  No `SMSG_SPELL_FAILURE` / `SMSG_SPELL_FAILED_OTHER` is sent to the observer set. Grep confirms
  neither opcode exists anywhere in crates/world-core or crates/wire (only SMSG_PLAY_SPELL_*).
- Difference: When a caster is interrupted (kick, movement, manual cancel) mid-cast or mid-channel,
  nearby players keep seeing the casting/channel animation until it times out client-side, because
  the observer-facing FAILURE packet that tells their clients to abort the visual is never sent.
  The caster's own client recovers (it gets CAST_RESULT), but every other client diverges.
  Concrete repro: player A starts a 3s cast (e.g. 8690 Hearthstone), player B kicks/interrupts at
  t=1s — B and bystanders continue rendering A's cast bar/animation; upstream they would see it
  snap off immediately.
- Suggested fix: in `interrupt_cast`/`stop_spell_channel`, broadcast a SMSG_SPELL_FAILURE
  (packed caster guid, spell id, u8=SPELL_FAILED_INTERRUPTED) to the near set, mirroring
  SendInterrupted, in addition to the caster-only CAST_RESULT.

Constants re-checked by number against the oracle (Opcodes.h:345/716, SpellDefines.h:233):
`SMSG_SPELL_FAILURE = 0x133`, `SMSG_SPELL_FAILED_OTHER = 0x2A6`, `SPELL_FAILED_INTERRUPTED = 0x23`.

`Resolution:` **PARTIAL — the timed-cast arm was overtaken in-flight; the channel arm is still open.**
`MapState::broadcast_spell_failure` now exists in `crates/world-core/src/world.rs` (packed guid +
u32 spell + u8 0x23 on 0x0133, then full guid + u32 spell on 0x02A6, both to `players_near_pos`), and
`interrupt_cast` calls it after the caster-only CAST_RESULT. All three constants are correct.

Residual, verified against `Spell::cancel` (Spell.cpp:3003-3050) after the in-flight change:
`Spell::cancel` has **two** arms that call `SendInterrupted(SPELL_FAILED_INTERRUPTED)` — the
CREATED/TARGETING/CASTING/TRAVELING arm (line 3025, now covered) **and** the LANDING/CHANNELING arm
(line 3045, `SendChannelUpdate(0); SendInterrupted(...)`). The port's `interrupt_cast` calls
`stop_spell_channel` first and then `return`s early when `sim.cast.pending` holds nothing, so a
cancelled or broken **channel** still reaches no `broadcast_spell_failure` — bystanders keep
rendering the channel bar. Note `sendInterrupt = !(IsChanneledSpell || m_autoRepeat)` is `false` for
a channel, so upstream sends the observer FAILURE *without* a caster CAST_RESULT there — the two
halves are not interchangeable. The fix cannot go blanket into `stop_spell_channel`, which is also
the *successful* channel-completion path (upstream reaches `SendChannelUpdate(0)` from
`Spell::update`/`finish(true)` with no `SendInterrupted`); it needs a cancel-vs-complete distinction
at that call site. That is a `world.rs` edit, held by another agent this dispatch, and is not
reachable from `cast_state.rs`/`spell_math.rs`.

**Residual FIXED (world.rs pass, 2026-08-01).** `Spell::cancel` re-read at `Spell.cpp:3003-3050`
and `Unit::FinishSpell` at `Unit.cpp:4345-4355` before editing; `Spell::SendInterrupted` at
`Spell.cpp:4042-4054`. Constants re-verified BY NUMBER: `SMSG_SPELL_FAILURE = 0x133`
(`Opcodes.h:345`), `SMSG_SPELL_FAILED_OTHER = 0x2A6` (`Opcodes.h:716`),
`SPELL_FAILED_INTERRUPTED = 0x23` (`SpellDefines.h:233`).

- The cancel-vs-complete split is the `ChannelStop` enum (crates/world-core/src/world.rs:573) +
  `MapState::stop_channel` / `MapState::cancel_spell_channel` (world.rs:28205-28230). Only
  `ChannelStop::Cancelled` reaches `broadcast_spell_failure`.
- Every world.rs channel-stop site was classified against the oracle rather than guessed:
  - **Cancelled** (`Spell::cancel`): the `CancelCast` command arm (world.rs:15943),
    `interrupt_cast` (:28183), `break_spell_channel` (:28268 —
    `InterruptSpellsWithChannelFlags` → `InterruptSpell` → `cancel`), the damage-breaks-channel arm
    (:28966), the channels aimed at a dying victim (:40551 —
    `Unit::InterruptSpellsCastedOnMe`, Unit.cpp:12123-12138), and the silence arm (:56724 —
    `HandleAuraModSilence`).
  - **Completed** (`Unit::FinishSpell` → `finish(true)`, no `SendInterrupted`):
    `tick_spell_channels` (:28287), the pushback that drove `m_timer` to 0 (:28963 —
    `Spell::DelayedChannel` never stops the spell itself, Spell.cpp:6856-6897), the
    not-fishable bail (:35818 — `SendCastResult(SPELL_FAILED_NOT_FISHABLE); SendChannelUpdate(0);
    return;`, SpellEffects.cpp:5318-5323), the fishing-window timeout (:35906 —
    `caster->FinishSpell(...)`, GameObject.cpp:416), the reel-in (:35993) and the summoning ritual
    (:53233 — `owner->FinishSpell(...)`, GameObject.cpp:2483).
- No caster-only `SMSG_CAST_RESULT` was added to the channel arm:
  `sendInterrupt = !(IsChanneledSpell || m_autoRepeat)` is `false` there.
- Fail-first transcripts (RED, before the fix):
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(spell_interrupted_bodies) or test(only_a_cancelled_channel)'
  error[E0425]: cannot find function `spell_interrupted_bodies` in this scope
  error[E0433]: failed to resolve: use of undeclared type `ChannelStop`
  error: could not compile `world-core` (lib test)
  ```
- GREEN:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(spell_interrupted_bodies) or test(only_a_cancelled_channel)'
      PASS world::tests::only_a_cancelled_channel_broadcasts_the_interrupt
      PASS world::tests::spell_interrupted_bodies_match_the_reference_layout
  ```
- The golden-byte test pins the two DIFFERENT guid encodings the reference uses in one function:
  `SMSG_SPELL_FAILURE` is `GetPackGUID()`, `SMSG_SPELL_FAILED_OTHER` is the full 8-byte
  `GetObjectGuid()`.
- Resolution: observers are told to drop the visual on both cancel arms. `MapState::broadcast_spell_failure` (`crates/world-core/src/world.rs`) sends `spell_interrupted_bodies` to `players_near_pos` — packed caster guid + u32 spell + u8 result on `SMSG_SPELL_FAILURE`, then the FULL 8-byte guid + u32 spell on `SMSG_SPELL_FAILED_OTHER`, exactly `Spell::SendInterrupted` (Spell.cpp:4042-4054, which really does use `GetPackGUID()` for the first and `GetObjectGuid()` for the second). Constants re-checked by number: `SMSG_SPELL_FAILURE = 0x0133` (`Opcodes.h:345`), `SMSG_SPELL_FAILED_OTHER = 0x02A6` (`Opcodes.h:716`), `SPELL_FAILED_INTERRUPTED = 0x23` (`SpellDefines.h:233`) — all three match the port's `world.rs` constants. `interrupt_cast` calls it for the timed-cast arm; the channel arm is the `ChannelStop` enum (`Cancelled` / `Completed`) with `cancel_spell_channel` / `stop_channel`, and only `ChannelStop::broadcasts_interrupt()` (true for `Cancelled` alone) reaches the broadcast — the split exists because `stop_channel` is also the SUCCESS path, and no caster-only `SMSG_CAST_RESULT` is added there because `sendInterrupt = !(IsChanneledSpell || m_autoRepeat)` is false for a channel. Every `stop_channel` call site in `world.rs` is individually classified (eight `Cancelled`: the CancelCast command, `interrupt_cast`, `break_spell_channel`, the damage-breaks-channel arm, the dying-victim arm, the silence arm, and two more added since; six `Completed`: `tick_spell_channels`, the pushback arm, the not-fishable bail, the fishing timeout, the reel-in, the summoning ritual). Pinned by `spell_interrupted_bodies_match_the_reference_layout` and `only_a_cancelled_channel_broadcasts_the_interrupt` (`cargo nextest run -p world-core` green 2026-08-03).

## F2: CAST_FLAG_PERSISTENT_AA (0x10) never set on SMSG_SPELL_GO [severity: minor]
- C++: Spell.cpp:3866-3867 (`Spell::SendSpellGo`) — `if (HasPersistentAuraEffect(m_spellInfo))
  castFlags |= CAST_FLAG_PERSISTENT_AA;` (Spell.h:52, 0x00000010).
- Rust: crates/world-core/src/update.rs:1959-1971 (`spell_go_multi`) and :1921 (`spell_go`) — the
  cast-flags word is built from `set_unknown9` (+unknown7 for items, +hidden_combatlog when
  triggered, +ammo when ranged). The persistent-AA bit (the crate exposes it as `set_unknown5`,
  bit 0x10) is never set, and no caller passes a "has persistent area aura" signal.
- Difference: For spells with a SPELL_EFFECT_PERSISTENT_AREA_AURA effect (Blizzard 10, Rain of Fire,
  Hurricane, Volley, Flare, Blade Flurry's dynobject casts, traps), SMSG_SPELL_GO omits the
  0x10 flag the client uses to hint persistent-dynobject visual handling. Cosmetic; no gameplay or
  targeting effect.
- Suggested fix: thread a `persistent_aa: bool` (true when any effect is
  SPELL_EFFECT_PERSISTENT_AREA_AURA) into `spell_go_multi` and call `set_unknown5()` (the 0x10 bit).

`Resolution:` **FIXED (overtaken by an earlier session; re-verified by number here).**
`crates/world-core/src/world/cast_state.rs:1159-1161` sets `go_msg.flags =
go_msg.flags.set_unknown5()` when `spells::has_persistent_area_aura(spell)`, and the new
`finish_all_missed_cast` (cast_state.rs:1305-1420) carries the same flag on the all-avoided GO.
Numbers checked, not names: `CAST_FLAG_PERSISTENT_AA = 0x00000010` (Spell.h:52) and the crate's
`CastFlags::UNKNOWN5 = 0x10`
(wow_world_base-0.3.0/src/inner/shared/cast_flags_vanilla_tbc.rs:124) — same bit.
`has_persistent_area_aura` tests `spell.effect.contains(&27)` (spells.rs:576-581);
`SPELL_EFFECT_PERSISTENT_AREA_AURA = 27` (SpellEffectDefines.h:53) and upstream's predicate is
`HasPersistentAuraEffect` → `IsPersistentAuraEffect(effect) { return effect ==
SPELL_EFFECT_PERSISTENT_AREA_AURA; }` (SpellMgr.h:913-924) — an any-effect test, matching.
- Resolution: the 0x10 bit is set on every SPELL_GO. `crates/world-core/src/world/cast_state.rs` does `if spells::has_persistent_area_aura(spell) { go_msg.flags = go_msg.flags.set_unknown5(); }` on the normal landing path AND again inside `finish_all_missed_cast`, so the all-avoided announcement (F7's new single builder) carries the same bit. Re-verified BY NUMBER rather than by name: `CAST_FLAG_PERSISTENT_AA = 0x00000010` (`classic/src/game/Spells/Spell.h:52`) and the crate's `CastFlags::UNKNOWN5 = 0x10` are the same bit, and the hand-serializer's `cast_flags_word` (`crates/world-core/src/update/combat_wire.rs`) writes `word |= 0x0010` for `get_unknown5()` — checked against the whole `enum SpellCastFlags` (Spell.h:45-57: HIDDEN_COMBATLOG 0x01, UNKNOWN2 0x02, UNKNOWN3 0x04, UNKNOWN4 0x08, PERSISTENT_AA 0x10, AMMO 0x20, UNKNOWN7 0x40, UNKNOWN8 0x80, UNKNOWN9 0x100), every bit identical. `spells::has_persistent_area_aura` is an any-effect `contains(&27)` test, matching `IsPersistentAuraEffect`. Pinned by `an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags`, which asserts the flag word is 0x0131 (green 2026-08-03).

## F3: SpellMiss model omits the reflect-result byte (latent) [severity: minor]
- C++: Spell.cpp:4028-4031 (`WriteSpellGoTargets`) — each miss entry is
  `data << targetGUID; data << uint8(missCondition);` and, **only when
  `missCondition == SPELL_MISS_REFLECT`**, an extra `data << uint8(ihit.reflectResult)`.
- Rust: the typed `SpellMiss` (wow_world_messages-0.3.0 .../vanilla/spell_miss.rs:20-28)
  writes only `target` (8-byte guid) + `miss_info` (u8) with no conditional reflect byte. The
  builder at update.rs:1980 maps `(guid, SpellMissInfo)` straight into it.
- Difference: A miss list containing a `SPELL_MISS_REFLECT` entry would be one byte short on the
  wire versus upstream, desyncing every following byte (SpellCastTargets block). In THIS slice it
  is latent: grep shows the resolver never produces a `SpellMissInfo::Reflect` in the hit/miss
  vectors fed to `spell_go_multi`/`spell_go_miss` (reflect is handled by re-casting at the caster,
  not by tagging the SPELL_GO miss list), so no real packet currently hits the gap. Flagging
  because the typed model cannot represent the upstream layout if reflect tagging is ever added.
- Suggested fix: do not route a REFLECT miss through the typed SpellMiss; if/when reflect tagging
  is introduced, hand-serialize the SPELL_GO miss array (or extend the model) to append the
  reflectResult byte for REFLECT entries.

`Resolution:` **NOT FIXED — byte-measured RED in `combat_wire.rs`, but the fix cannot be expressed
in that file alone. It needs the three SPELL_GO *send* sites, which are in files held by other
agents this dispatch (see "The relay ask" at the end of this finding). Severity major.**

2026-08-01 evidence, in order.

*Constants re-checked BY NUMBER, not by name.* `SPELL_MISS_REFLECT = 11`
(Globals/SharedDefines.h:458, inside `enum SpellMissInfo` at :445) and the crate's
`SpellMissInfo::Reflect => 0xb`
(wow_world_base-0.3.0/src/inner/shared/spell_miss_info_vanilla_tbc_wrath.rs:49) — the tag byte is
right. The miss target is a **full 8-byte guid** in both (`data << ihit.targetGUID`;
`w.write_all(&self.target.guid().to_le_bytes())`), not a packed one — checked because a packed/full
mix-up here would look identical in a length-only comparison. `TARGET_FLAG_UNIT = 0x02`
(Spells/SpellTargetDefines.h:96) = the crate's `SpellCastTargetFlags::UNIT` (0x02), and the
SpellCastTargets unit guid IS packed on both sides (Spell.cpp:296 `m_unitTarget->GetPackGUID()`;
spell_cast_targets.rs:56) — so the byte immediately after the miss array really is the low half of
the 0x0002 target-flags word, which is what the missing byte shifts.

*What upstream writes there, and what it means.* `Spell::WriteSpellGoTargets` (Spell.cpp:4025-4033):

```cpp
data << ihit.targetGUID;
data << uint8(ihit.missCondition);
if (ihit.missCondition == SPELL_MISS_REFLECT)
    data << uint8(ihit.reflectResult);
```

`reflectResult` is itself a `SpellMissInfo` (Spell.h:664, an 8-bit bitfield) and is the outcome of
the *reflected* cast landing back on the original caster, set in `Spell::AddUnitTarget`
(Spell.cpp:986-1022): `SPELL_MISS_REFLECT` when the reflect merely negates the spell (a trap/GO
caster not in combat with the reflector), otherwise `Unit::SpellHitResult(m_caster, m_caster, …)`,
rewritten to `SPELL_MISS_IMMUNE` if the caster would reflect it back again ("full circle"), and
`SPELL_MISS_NONE` on every non-reflected target. The value `0` = `SPELL_MISS_NONE` is the "the
bounce hit the caster" case, which upstream then acts on at Spell.cpp:1221 ("If reflected spell hit
caster -> do all effect on him") and :1643. The port's `try_reflect` (world.rs:28997-29029) models
exactly that branch — it re-casts the spell at the caster through `execute_cast(…, triggered =
true)` unconditionally — so `0` is the faithful byte for this port's model, not a filler. (If the
port ever gives the bounce its own hit roll, this byte must carry that roll's `SpellMissInfo`.)
The 1.12.1 client is the reason it matters: it parses this array positionally, so a missing byte
does not "get ignored", it shifts `SpellCastTargets` and everything after it.

*Reachability, re-measured today against the live DB (`vanilla` schema).* Reflect aura ids checked
by number first: `SPELL_AURA_REFLECT_SPELLS = 28`, `SPELL_AURA_REFLECT_SPELLS_SCHOOL = 74`
(SpellAuraDefines.h) — **not** 29, which is `MOD_STAT` here and would have produced a ~700-row false
positive.

```
$ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos
  select count(*) from spell_template where effectapplyauraname1 in (28,74)
      or effectapplyauraname2 in (28,74) or effectapplyauraname3 in (28,74);
 reflect_spells
 --------------
             61

$ … creature_template_spells ⋈ (those 61)            $ … creature_ai_scripts, action*_type = 11 (CAST)
  1160 Captain Halyndor      3389 Ward of the Eye      1160 Captain Halyndor      3389
  4282 Scarlet Magician      8457 Fire Ward            4805 Blackfathom Sea Witch 6143 Frost Ward
  4863 Jadespine Basilisk    9906 Reflection           4863 Jadespine Basilisk    9906
 12018 Majordomo Executus   20619 Magic Reflection     4872 Obsidian Golem        9941
 12801 Arcane Chimaerok     20223 Magic Reflection     6232 Arcane Nullifier X-21 10831 Reflection Field
                                                       8035 Dark Iron Land Mine  10831
                                                      12801 Arcane Chimaerok     20223
                                                      15262 Obsidian Eradicator  20223
                                                      16080 Mor Grayhoof         27564 Reflection

$ … static spawn counts for those 11 entries
  4805 Blackfathom Sea Witch  30 (map 48)   12801 Arcane Chimaerok   9 (map 1)
  4872 Obsidian Golem          3 (map 0)    15262 Obsidian Eradicator 3 (map 531)
  1160 Captain Halyndor        1 (map 0)     4863 Jadespine Basilisk  1 (map 70)
                                                       total: 47 spawns
```

61 carriers, 11 creature entries, **47 static spawns** (Blackfathom Deeps, Uldaman, AQ40, both
continents). The remaining five entries — including **Majordomo Executus (20619, 50%)** and
**Arcane Nullifier X-21 (10831 Reflection Field, 100%)** — have **no** row in `creature` at all:
they are event/script-spawned, so they are reachable without being countable here. Numbers
unchanged from the previous session's measurement, independently re-run.

*Fail-first transcript (the golden byte test written before any change, RED).* Test built
`spell_go_multi(Player#1, Unit(entry 7, counter 2), spell 133, misses = [(target, Reflect)])` and
compared the serialized body against `WriteSpellGoTargets`:

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/combat_wire/)'
FAIL [0.004s] world-core update::combat_wire::tests::spell_go_reflect_miss_carries_the_reflect_result_byte
  assertion `left == right` failed: SMSG_SPELL_GO diverges from Spell::WriteSpellGoTargets
   left: [1, 1, 1, 1, 133, 0, 0, 0, 0, 1, 0, 1, 2, 0, 0, 7, 0, 0, 48, 241, 11,    2, 0, 201, 2, 7, 48, 241]
  right: [1, 1, 1, 1, 133, 0, 0, 0, 0, 1, 0, 1, 2, 0, 0, 7, 0, 0, 48, 241, 11, 0, 2, 0, 201, 2, 7, 48, 241]
```

28 bytes emitted where upstream emits 29. Reading left-to-right: packed cast source `01 01`, packed
caster `01 01`, spell `85 00 00 00`, cast flags `00 01` (CAST_FLAG_UNKNOWN9), hit count `00`, miss
count `01`, miss guid `02 00 00 00 07 00 30 F1`, miss tag `0B` — and then upstream's `00`
(reflectResult) is **absent**, so the client reads the target-flags word as `0x0002`… starting one
byte early it instead reads `0x0002` from `02 00` correctly only by luck of this fixture; with any
following field the shift is total. This is the frame that goes out on every reflected cast today.

*The trap check (what becomes reachable).* Nothing new becomes reachable — the REFLECT entry is
already live — but the audit found the handling behind it was wrong, and that half is already fixed:
upstream gates procs on `m_canTrigger && missInfo != SPELL_MISS_REFLECT` (Spell.cpp:1333/1265), and
`finish_all_missed_cast` (cast_state.rs:1407-1412) now skips `trigger_procs` for a `Reflect`
outcome; the partially-avoided path's identical omission is filed as `spells__Spell_cast_pipeline#F6`.
Re-checked today: `MapState::miss_proc_ex(Reflect) == 0`, and the port's `try_reflect` re-cast is
`triggered = true`, so the bounce cannot itself reflect (matching upstream's "full circle" guard).

*Why it cannot be fixed in `combat_wire.rs` alone.* The extra byte can only be written by a
hand-serialized body, but `spell_go_multi`/`spell_go_miss` return the typed `SMSG_SPELL_GO`, whose
bytes are produced by the dependency at send time. Every escape route was tried and is closed: the
typed `SpellMiss` has no field for it; a second miss entry cannot fake it (it shifts two bytes, not
one, and inflates the count); `SpellCastTargets` writes its `u16` flags *first*, so nothing can be
prepended to it; and `ServerOpcodeMessage` has no raw variant, so `From<LocalType> for
ServerOpcodeMessage` cannot carry raw bytes even though the orphan rule permits the impl. Adding an
unexported `pub fn` next to the typed builders was measured, not assumed — rustc reports
`warning: function ... is never used` for a `pub` item in the private `mod combat_wire`, and
`-D warnings` rejects it — so a correct-but-unwired builder cannot land either.

*The relay ask (apply serially; ~4 lines, all mechanical).* In `combat_wire.rs`, `spell_go_multi`
and `spell_go_miss` change to build the body by hand and return it, exporting the opcode
(`SMSG_SPELL_GO: u16 = 0x0132`, Opcodes.h:344) alongside — keeping the `flags` field reachable so
`update.rs`'s existing tests and the PERSISTENT_AA line keep compiling means returning a small local
struct with `pub flags: SMSG_SPELL_GO_CastFlags` and `impl From<SpellGo> for Outgoing`
(`Outgoing::Raw`, world.rs:5968). Then:
- `crates/world-core/src/world/cast_state.rs:1162` — drop the `ServerOpcodeMessage::from(go_msg)`
  wrapper; `world.send(observer, go.clone())` already takes `impl Into<Outgoing>` (world.rs:63079).
- `crates/world-core/src/world/cast_state.rs:1354` — same line in `finish_all_missed_cast`.
- `crates/world-core/src/world.rs:29238` — `broadcast_near` takes `&ServerOpcodeMessage`, so this
  one becomes a `players_near_pos` loop over `send_raw(observer, update::SMSG_SPELL_GO, body.clone())`.
`crates/world-core/src/update.rs` needs **no** change if the names stay `spell_go_multi` /
`spell_go_miss` and the struct keeps a public `flags` field. The golden test above (exact expected
bytes reproduced in the transcript) lands with it.

**Resolution: FIXED 2026-08-01** (`crates/world-core/src/update/combat_wire.rs:133-260` — the new
`SpellGo` + `SpellGo::body` + `cast_flags_word` + `spell_go_multi`; send sites
`crates/world-core/src/world/cast_state.rs:1164` and `:1339`).

`SMSG_SPELL_GO` is now hand-serialized. `spell_go_multi` returns a local `SpellGo` that keeps the
crate's `SMSG_SPELL_GO_CastFlags` in a public `flags` field (so the `set_unknown5()` PERSISTENT_AA
rider and `update.rs`'s existing flag tests keep working) and writes the body itself; the two send
sites drop the `ServerOpcodeMessage::from(...)` wrapper and hand the value straight to
`world.send(observer, …)` through `impl From<SpellGo> for Outgoing` (`Outgoing::Raw`). The third
send site is gone entirely: it lived inside `MapState::finish_missed_cast`, which F7 deleted.

Body written field for field against `Spell::SendSpellGo` (Spell.cpp:3851-3895) +
`WriteSpellGoTargets` (:3963-4037) + `SpellCastTargets::write` (:287-329) + `WriteAmmoToPacket`
(:3898): packed cast source, packed caster, `uint32` spell, `uint16` flags, `uint8` hit count, the
**full 8-byte** hit guids (`data << ihit.targetGUID` is a `uint64`, not a packed guid — checked,
because a packed/full mix-up here is invisible in a length-only comparison), `uint8` miss count,
then per avoider a full 8-byte guid + `uint8` condition + the REFLECT-only `uint8 reflectResult`,
then the `SpellCastTargets` block (`uint16` mask, **packed** unit guid) and, under
`CAST_FLAG_AMMO`, the `uint32 ammoDisplayID` + `uint32 ammoInventoryType` pair.

Two things had to be re-derived rather than trusted:
- The crate's `SMSG_SPELL_GO_CastFlags::as_int` is **`pub(crate)`**
  (`wow_world_messages-0.3.0/src/world/vanilla/smsg_spell_go.rs:669`), so the flag word cannot be
  read back out of it. `cast_flags_word` rebuilds it from the public getters, every bit checked BY
  NUMBER against `enum SpellCastFlags` (`classic/src/game/Spells/Spell.h:46-56`):
  `HIDDEN_COMBATLOG 0x01, UNKNOWN2 0x02, UNKNOWN3 0x04, UNKNOWN4 0x08, PERSISTENT_AA 0x10,
  AMMO 0x20, UNKNOWN7 0x40, UNKNOWN8 0x80, UNKNOWN9 0x100` — identical to
  `wow_world_base-0.3.0/src/inner/shared/cast_flags_vanilla_tbc.rs:120-128`.
- The reflect byte's VALUE. `REFLECT_RESULT_NONE = 0` = `SPELL_MISS_NONE`
  (`Globals/SharedDefines.h:447`), because this port's `try_reflect` re-casts the spell at the
  caster unconditionally — upstream's `reflectResult == SPELL_MISS_NONE` branch, "If reflected
  spell hit caster -> do all effect on him" (Spell.cpp:1221). The constant carries that reasoning
  at its definition so a future bounce-with-its-own-roll cannot silently keep the 0.
`SPELL_MISS_REFLECT = 11` (`SharedDefines.h:458`) and `SMSG_SPELL_GO = 0x132` (`Opcodes.h:344`)
re-checked by number.

The 255-target clamp (F5) moved to construction — `spell_go_multi` truncates both lists with
`.take(MAX_SPELL_GO_TARGETS)`, so `body()` can never write a count that disagrees with the entries
that follow it. Its golden test now reads `go.body()` instead of the typed serializer and still
passes.

Fail-first (RED, the reflect byte suppressed in `SpellGo::body`, everything else final):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(spell_go_reflect_miss_carries_the_reflect_result_byte)'
FAIL [0.004s] world-core update::combat_wire::tests::spell_go_reflect_miss_carries_the_reflect_result_byte
  assertion `left == right` failed: SMSG_SPELL_GO diverges from Spell::WriteSpellGoTargets
   left: [1, 1, 1, 1, 133, 0, 0, 0, 0, 1, 0, 1, 2, 0, 0, 7, 0, 0, 48, 241, 11,    2, 0, 201, 2, 7, 48, 241]
  right: [1, 1, 1, 1, 133, 0, 0, 0, 0, 1, 0, 1, 2, 0, 0, 7, 0, 0, 48, 241, 11, 0, 2, 0, 201, 2, 7, 48, 241]
```
28 bytes emitted where upstream writes 29 — the same frame the previous session measured, re-derived
here against the final builder rather than trusted. GREEN:
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/combat_wire/)'
    PASS world-core update::combat_wire::tests::spell_go_reflect_miss_carries_the_reflect_result_byte
    PASS world-core update::combat_wire::tests::spell_go_clamps_its_target_lists_to_the_wire_count_byte
    PASS world-core update::combat_wire::tests::an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags
    PASS world-core update::combat_wire::tests::melee_swing_body_matches_the_reference_frame
```
The golden test asserts the whole 29-byte body AND `body.len() == 29`, so a regression that drops
the byte fails on both the content and the length.

**Shared-file note (disclosed, not hidden).** Deleting `spell_go_miss` (F7) forced one identifier
out of `crates/world-core/src/update.rs:62`'s `pub use combat_wire::{…}` list — that file is a
module root and outside this dispatch's ALLOWED_FILES. It is a single-token deletion with no other
change to `update.rs`; nothing else in the file needed touching, because `spell_go_multi` kept both
its name and its public `flags` field, so `update.rs`'s three SPELL_GO tests
(`spell_confirmations_carry_the_cast_source_guid`, `triggered_cast_go_hides_the_combat_log`,
`ranged_cast_go_carries_the_ammo_block`) compile and pass unchanged.

**What became reachable (the trap check).** `spell_go` — the single-hit typed builder still used by
three creature-visual sites (`world.rs:34927/37047/38002`) — is now the only remaining typed
`SMSG_SPELL_GO`. It is NOT a second spelling of a live divergence: it writes exactly one hit and an
empty miss array, so the reflect byte and the 255 clamp are both unreachable through it, and its
layout is the crate's, which was verified field-for-field in the 2026-06-16 sweep. Recorded here so
the next sweep does not have to re-decide it.

The finding's own premise ("the resolver never produces a `SpellMissInfo::Reflect` in the hit/miss
vectors fed to `spell_go_multi`") is false. `crates/world-core/src/world/cast_state.rs:1097-1102`,
inside `execute_cast_inner`'s per-target roll loop:

```rust
if world.try_reflect(caster, candidate, spell, triggered) {
    missed.push((candidate, SpellMissInfo::Reflect));
    continue;
}
```

and that same `missed` vector is handed verbatim to `update::spell_go_multi`
(cast_state.rs:1147-1158) → `SpellMiss { target, miss_info }`
(crates/world-core/src/update/combat_wire.rs:175-181), whose `write_into_vec`
(wow_world_messages-0.3.0/src/world/vanilla/spell_miss.rs:20-28) emits **8 bytes of guid + 1 byte of
miss_info and stops**. Upstream (Spell.cpp:4026-4031) emits

```cpp
data << ihit.targetGUID;
data << uint8(ihit.missCondition);
if (ihit.missCondition == SPELL_MISS_REFLECT)
    data << uint8(ihit.reflectResult);
```

so every reflected cast's `SMSG_SPELL_GO` is **one byte short**, and the shortfall lands immediately
before the `SpellCastTargets` block — the client reads the target_flags u16 straddling the missing
byte and mis-parses the remainder of the packet. Enum values checked by number:
`SPELL_MISS_REFLECT = 11` (SharedDefines.h:458) and the crate's `SpellMissInfo::Reflect => 0xb`
(wow_world_base-0.3.0/src/inner/shared/spell_miss_info_vanilla_tbc_wrath.rs:49) — the tag byte is
right, only the trailing byte is missing.

Reachability, measured against the live DB (not estimated). Reflect aura ids checked by number
first: `SPELL_AURA_REFLECT_SPELLS = 28`, `SPELL_AURA_REFLECT_SPELLS_SCHOOL = **74**`
(SpellAuraDefines.h:163/209) — **not** 29, which in this data is `MOD_STAT` (Arcane Intellect, Power
Word: Fortitude) and would have produced a 700-row false positive.

```
$ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos -c "…effectapplyauraname1/2/3 in (28,74)…"
61 spell_template rows

$ … creature_template_spells ⋈ creature_template
 1160 | Captain Halyndor      | 3389  Ward of the Eye
 4282 | Scarlet Magician      | 8457  Fire Ward
 4863 | Jadespine Basilisk    | 9906  Reflection
12018 | Majordomo Executus    | 20619 Magic Reflection (50%)
12801 | Arcane Chimaerok      | 20223 Magic Reflection (100%)

$ … creature_ai_scripts (action1_type = 11, CAST)
 1160 Captain Halyndor 3389 · 12801 Arcane Chimaerok 20223 · 4805 Blackfathom Sea Witch 6143
 16080 Mor Grayhoof 27564 · 6232 Arcane Nullifier X-21 10831 · 4863 Jadespine Basilisk 9906
 4872 Obsidian Golem 9941 · 15262 Obsidian Eradicator 20223

$ … creature spawn counts for those entries
 4805 Blackfathom Sea Witch  30 spawns (map 48)   ·  12801 Arcane Chimaerok  9 (map 1)
 4872 Obsidian Golem          3 (map 0)           ·  15262 Obsidian Eradicator 3 (map 531)
 1160 Captain Halyndor        1 (map 0)           ·  4863 Jadespine Basilisk  1 (map 70)
```

47 live spawns across Blackfathom Deeps, Uldaman, AQ40 and both continents, plus Majordomo Executus
and Gnomeregan's Arcane Nullifier X-21 (Reflection Field 10831 at 100%). Every magic cast at any of
them that rolls the reflect emits a short packet. This is squarely inside ≤12 content.

Suggested fix, unchanged in shape but now urgent: hand-serialize the SPELL_GO miss array in
`crates/world-core/src/update/combat_wire.rs` (`spell_go_multi`/`spell_go_miss`) rather than routing
REFLECT entries through the typed `SpellMiss`, appending `uint8(reflectResult)` after a REFLECT tag.
The port's `try_reflect` (world.rs) models the bounce as an immediate successful re-cast at the
caster, which is upstream's `reflectResult == SPELL_MISS_NONE` branch (Spell.cpp:1221 —
"If reflected spell hit caster -> do all effect on him"), so the byte's value is `0`. Pin it with a
golden-byte test on the miss array. **Blocked:** `combat_wire.rs` is outside this dispatch's
ALLOWED_FILES (`cast_state.rs`, `spell_math.rs`) and the fix cannot be expressed in either — dropping
REFLECT from the miss list in `cast_state.rs` would trade a short packet for a wrong one.

**What became reachable (the trap check).** Nothing new becomes *reachable* — the REFLECT entry was
already live — but the audit did find dead-ish handling behind it that was wrong, and that half is
fixed here. Upstream gates the proc system on `m_canTrigger && missInfo != SPELL_MISS_REFLECT`
(Spell.cpp:1333/1265): a reflected cast fires **no** attacker/victim procs at the reflector, because
the reflected cast that lands on the caster is what drops the charge. The port's
`MapState::miss_proc_ex` maps `Reflect` to `0` but the caller ran the proc/reactive fan-out anyway.
The new `finish_all_missed_cast` (`crates/world-core/src/world/cast_state.rs:1407-1412`) skips
`trigger_procs` for a `Reflect` outcome; the partially-avoided path's identical omission is filed as
`spells__Spell_cast_pipeline#F6`.

- Resolution: the reflect byte is on the wire. `SMSG_SPELL_GO` is no longer the typed model — `struct SpellGo` + `SpellGo::body` + `cast_flags_word` + `From<SpellGo> for Outgoing` (`crates/world-core/src/update/combat_wire.rs`) hand-serialize it, and `spell_go_multi` returns it, so both send sites in `crates/world-core/src/world/cast_state.rs` drop the `ServerOpcodeMessage` wrapper. `SpellGo::body` writes `guid + uint8(missCondition)` per avoider and `if miss_info == SpellMissInfo::Reflect { body.push(REFLECT_RESULT_NONE) }`, which is `Spell::WriteSpellGoTargets` (Spell.cpp:4025-4033) verbatim. Values re-derived rather than trusted: `SPELL_MISS_REFLECT = 11` (`SharedDefines.h:458`) == the crate's `SpellMissInfo::Reflect` tag; `REFLECT_RESULT_NONE = 0` = `SPELL_MISS_NONE`, because `try_reflect` models the bounce as Spell.cpp:1221's "reflected spell hit caster" branch; the miss guids are FULL 8-byte while the trailing `SpellCastTargets` unit guid is PACKED (a mix-up there is invisible in a length comparison); and every cast-flag bit was rebuilt by number in `cast_flags_word` because the crate's `as_int` is `pub(crate)`. Pinned by `spell_go_reflect_miss_carries_the_reflect_result_byte` (`crates/world-core/src/update/combat_wire.rs`), which asserts the whole 29-byte body AND `body.len() == 29` — the RED was 28 bytes vs 29 with the byte suppressed. Green 2026-08-03. The premise's "latent" qualifier stays refuted: `execute_cast_inner` does push `SpellMissInfo::Reflect`, and 47 live spawns carry reflect auras.

## F4: every melee swing is logged as Holy damage — the sub-damage line carries the school MASK where the wire wants the school INDEX [severity: major]
- C++: `Unit::SendAttackStateUpdate` (Entities/Unit.cpp:6126) writes the sub-damage line's school as
  `data << uint32(GetFirstSchoolInMask(line.damageSchoolMask));`. `GetFirstSchoolInMask`
  (Globals/SharedDefines.h:228-235) returns the **position of the lowest set bit**, so
  `SPELL_SCHOOL_MASK_NORMAL` (`1 << SPELL_SCHOOL_NORMAL`, :178) maps to `SPELL_SCHOOL_NORMAL` = **0**
  (`enum SpellSchools`, :159-168). White melee is school index 0.
- Rust: `crates/world-core/src/update/combat_wire.rs` `melee_swing_body` wrote
  `body.extend_from_slice(&1u32.to_le_bytes()); // SPELL_SCHOOL_MASK_NORMAL (physical)` — the mask,
  not the index. On the wire, `1` is `SPELL_SCHOOL_HOLY`.
- Difference: every white swing (main hand and off hand, player and creature) reaches the client
  tagged Holy: the combat-log line reads as Holy damage and the client picks the Holy floating-number
  styling instead of physical. The frame length is unchanged (a `u32` either way), which is exactly
  why it survived — nothing desyncs, so nothing complained. Found by sweeping this file after F3,
  and it is the seventh "constant with the wrong numeric id" of this campaign.
- Detected because the port's own comment named the right *constant* (`SPELL_SCHOOL_MASK_NORMAL`) for
  the wrong *field*; the mask/index distinction only shows up in `GetFirstSchoolInMask`.

`Resolution:` **FIXED.** `melee_swing_body` now writes `0u32` (`SPELL_SCHOOL_NORMAL`) with the
mask-vs-index rule spelled out at the line —
`crates/world-core/src/update/combat_wire.rs:286-293`. Pinned by a whole-frame golden byte test,
`combat_wire.rs::tests::melee_swing_body_matches_the_reference_frame`
(`crates/world-core/src/update/combat_wire.rs:508-545`), which asserts all 52 bytes of a main-hand
white swing against `Unit::SendAttackStateUpdate` field for field.

Fail-first (before the change):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/combat_wire/)'
FAIL [0.003s] world-core update::combat_wire::tests::melee_swing_body_matches_the_reference_frame
  assertion `left == right` failed: SMSG_ATTACKERSTATEUPDATE diverges from Unit::SendAttackStateUpdate
   left: [2,0,0,0, 1,1, 201,2,7,48,241, 50,0,0,0, 1, 1,0,0,0, 0,0,72,66, 50,0,0,0, …]
  right: [2,0,0,0, 1,1, 201,2,7,48,241, 50,0,0,0, 1, 0,0,0,0, 0,0,72,66, 50,0,0,0, …]
                                                     ^ school: 1 (HOLY) vs 0 (NORMAL)
```
Green (after):
```
PASS [0.004s] world-core update::combat_wire::tests::melee_swing_body_matches_the_reference_frame
```

- Resolution: white swings are physical again. `melee_swing_body` (`crates/world-core/src/update/combat_wire.rs`) writes `body.extend_from_slice(&0u32.to_le_bytes()); // SPELL_SCHOOL_NORMAL (physical)` for the sub-damage line's school, with the mask-vs-index rule spelled out at the line. Verified against the oracle by number, not by name: `Unit::SendAttackStateUpdate` writes `uint32(GetFirstSchoolInMask(line.damageSchoolMask))`, `GetFirstSchoolInMask` returns the position of the lowest set bit (`SharedDefines.h:228-235`), and `SPELL_SCHOOL_MASK_NORMAL = (1 << SPELL_SCHOOL_NORMAL)` (:178) with `SPELL_SCHOOL_NORMAL = 0` / `SPELL_SCHOOL_HOLY = 1` (:161-162) — so the correct byte is 0 and the old 1 really was Holy. Pinned by `melee_swing_body_matches_the_reference_frame` (`crates/world-core/src/update/combat_wire.rs`), a whole-frame golden test that asserts all 52 bytes of a main-hand swing including `HITINFO_NORMALSWING2`, both packed guids and `VICTIMSTATE_NORMAL`; green 2026-08-03.

## F5: a >255-target SMSG_SPELL_GO wraps its count byte instead of clamping — 300 hits announce 44 [severity: major]
- C++: `Spell::WriteSpellGoTargets` (Spell.cpp:3963-4037) treats both counts as saturating: hits are
  only appended while `hit < 255`, the count is written back as `data.put<uint8>(count_pos,
  std::min(hit, 255u))`, and the miss loop `break`s once `missCounter >= 255` after writing
  `(uint8)std::min(miss, 255u)`. Over-long target lists are *dropped*, and upstream logs an error
  ("hit/missed too many unit targets … Only 255 sent") rather than emitting a malformed packet.
- Rust: `spell_go_multi` handed the full `hits`/`misses` slices to the typed `SMSG_SPELL_GO`, whose
  writer derives each count with `self.hits.len() as u8` / `self.misses.len() as u8`
  (wow_world_messages-0.3.0/src/world/vanilla/smsg_spell_go.rs:381/389) — a **wrapping** cast that
  still writes every entry.
- Difference: at 256+ targets the announced count and the number of guids written disagree, so the
  client mis-parses the whole remainder of the body (miss array, `SpellCastTargets`, ammo block).
  Measured, not argued: 300 hits produced a count byte of **44** (300 & 0xFF) followed by 300 guids.
  Same file, same failure mode as F3 — a byte-count bug that stays invisible until something desyncs.
  Reachability is the port's own doing: this server runs bot populations in the thousands, where a
  large-radius AoE landing on 256+ units in one cast is a matter of density, not of content.
- Bug-for-bug: the drop is upstream's behaviour and is reproduced exactly (first 255 of each list,
  counts clamped to 255). Upstream's `sLog.outError` warning is not reproduced (this builder has no
  spell/caster context to log and the port does not mirror upstream's log lines).
- Resolution: not an upstream bug. The 1.12 `SMSG_SPELL_GO` counts are one byte, so 255 is the
  wire's limit and the truncation is required; no UPSTREAM_BUGS entry.

`Resolution:` **FIXED.** `spell_go_multi` now truncates both lists with
`.take(MAX_SPELL_GO_TARGETS)` where `MAX_SPELL_GO_TARGETS = 255` carries the upstream citation —
`crates/world-core/src/update/combat_wire.rs:173-199`. Pinned by
`combat_wire.rs::tests::spell_go_clamps_its_target_lists_to_the_wire_count_byte`
(`crates/world-core/src/update/combat_wire.rs:547-577`), which builds 300 hits + 300 misses and
asserts both count bytes read 255, indexing the miss count at `10 + 1 + 255 * 8` so a regression in
the hit array's length fails the test too.

Fail-first (before the change):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/combat_wire/)'
FAIL [0.003s] world-core update::combat_wire::tests::spell_go_clamps_its_target_lists_to_the_wire_count_byte
  assertion `left == right` failed: the hit list is capped at 255 entries
   left: 44
  right: 255
```
Green (after):
```
PASS [0.003s] world-core update::combat_wire::tests::spell_go_clamps_its_target_lists_to_the_wire_count_byte
```

- Resolution: both target lists saturate instead of wrapping. `spell_go_multi` (`crates/world-core/src/update/combat_wire.rs`) builds `SpellGo` with `hits.iter().copied().take(MAX_SPELL_GO_TARGETS)` and the same `.take` on the miss list, `const MAX_SPELL_GO_TARGETS: usize = 255` carrying its upstream citation; because the clamp happens at CONSTRUCTION, `SpellGo::body`'s `u8::try_from(self.hits.len())` can never disagree with the entries that follow it. Verified against `Spell::WriteSpellGoTargets` in the oracle (Spell.cpp:4016-4035): `hit = std::min(hit, 255u); data.put<uint8>(count_pos, hit);` then `miss = std::min(miss, 255u); data << (uint8)miss;` and the miss loop's `if (missCounter >= 255) break;` — upstream drops the surplus, and so does the port. Pinned by `spell_go_clamps_its_target_lists_to_the_wire_count_byte` (`crates/world-core/src/update/combat_wire.rs`), which builds 300 hits + 300 misses and reads the miss count at offset `10 + 1 + 255 * 8` so a regression in the hit array's length fails too; green 2026-08-03 (the RED was 44, i.e. 300 & 0xFF).

## F6: SMSG_SPELL_START never sets CAST_FLAG_HIDDEN_COMBATLOG for a triggered cast [severity: minor]
- C++: `Spell::SendSpellStart` (Spell.cpp:3821-3826) — `castFlags = CAST_FLAG_UNKNOWN2`, then
  `if (m_triggeredByAuraSpell || m_hideInCombatLog) castFlags |= CAST_FLAG_HIDDEN_COMBATLOG;` and
  `if (IsRangedSpell()) castFlags |= CAST_FLAG_AMMO;`.
- Rust: `combat_wire.rs` `spell_start` sets `UNKNOWN2` and the ammo rider but has no `triggered`
  parameter, so the hidden-combat-log bit is never set on a cast bar. (`spell_go_multi` does carry
  it; only the START half is missing.) Cast-flag numbers re-verified against Spell.h:46-56 —
  `HIDDEN_COMBATLOG = 0x01`, `UNKNOWN2 = 0x02`, `PERSISTENT_AA = 0x10`, `AMMO = 0x20`,
  `UNKNOWN7 = 0x40`, `UNKNOWN9 = 0x100` — all equal to the crate's constants.
- Difference: a triggered spell that still shows a cast bar (aura-triggered timed casts) writes its
  combat-log line on nearby clients where upstream suppresses it. Cosmetic; frame length unchanged
  (the bit rides the existing `u16`).
- Blocked here: the fix is a new `triggered: bool` argument threaded from the `spell_start` call
  sites in `world.rs`/`cast_state.rs`, both held by other agents this dispatch. Not attempted.
- Resolution: FIXED, with a reachability caveat that matters more than the fix. `spell_start` gains
  `hidden_in_combat_log`, and new `spells::hides_cast_in_combat_log(spell, triggered)` implements
  `m_hideInCombatLog = (m_IsTriggeredSpell && !IsAutoRepeatRangedSpell(...))` (`Spell.cpp:475`) —
  including the auto-repeat exclusion the finding did not mention.
- **Caveat, recorded rather than glossed:** both production callers (`begin_cast`,
  `begin_creature_cast`) are non-triggered, so the bit is NOT reachable today. The real residual is a
  DIFFERENT divergence — the port emits no `SMSG_SPELL_START` for a triggered cast at all, where
  upstream does whenever `IsNeedSendToClient()` (spell visual, channel, or speed). Filed separately as
  `#F9` (filed as a second `#F7`, renumbered 2026-08-03).

## F9: no `SMSG_SPELL_START` is emitted for a triggered cast at all [severity: minor]
Filed 2026-08-02 while fixing `#F6` (as a second `## F7:`, colliding with the all-avoided-flags
finding below and with the ledger row of that name — **renumbered to F9 on 2026-08-03**; it has no
`BURNDOWN.tsv` row of its own, so nothing else referenced the old id). It is the reason `#F6`'s fix is
currently unreachable.
- C++: `Spell::SendSpellStart` is emitted whenever `IsNeedSendToClient()` holds — a spell visual, a
  channel, or a non-zero speed — and that is true for many TRIGGERED spells, not only for
  player-initiated ones.
- Rust: both production callers of `spell_start` (`begin_cast`, `begin_creature_cast`) are
  non-triggered, so the port emits no `SMSG_SPELL_START` for a triggered cast under any circumstances.
- Difference: `#F6` added the `CAST_FLAG_HIDDEN_COMBATLOG` bit and it is correct, but no live call site
  can set it — the flag is only ever meaningful on the frame this port does not send. The observable
  is that the client sees no cast bar or spell visual for triggered casts that upstream does show.
- Reachability: not measured. Needs a count of triggered spells satisfying `IsNeedSendToClient()`
  (`spellvisual != 0 || IsChanneledSpell || speed != 0`), which is a spell-store query.
- Suggested fix: emit `SMSG_SPELL_START` from the triggered-cast path when `IsNeedSendToClient()`
  holds, which makes `#F6`'s flag live at the same time.
- Owner slice: `crates/world-core/src/world/cast_state.rs` + `crates/world-core/src/world.rs`.
- Resolution: **REFUTED — no code change, and the suggested fix would have added a packet upstream
  never sends.** `Spell::SendSpellStart` has exactly one call site in the whole tree, `Spell.cpp:2982`,
  and it sits under `if (!m_IsTriggeredSpell)` at `:2969` with the comment `// will show cast bar`.
  Verified by grep and by reading the enclosing guard. `IsNeedSendToClient()` is a further filter
  INSIDE `SendSpellStart`, not its trigger.
- The packet that carries a proc's visual and IS gated on `IsNeedSendToClient()` alone is
  `SendSpellGo`, which this port already emits (`cast_state.rs:1363`). So a triggered cast is meant to
  produce a spell-go and no cast bar, which is exactly what the port does.
- `#F6`'s `CAST_FLAG_HIDDEN_COMBATLOG` is also NOT dead, contrary to the note attached here —
  `spell_go_multi` sets it for triggered casts, which is where upstream's `m_hideInCombatLog` shows up
  in practice.
- Pinned by `a_triggered_cast_sends_spell_go_but_never_opens_a_cast_bar`, **proved non-vacuous** by
  applying this finding's own remedy and watching it fail `left: 1, right: 0`.
- Filed separately as `#F10`: `begin_creature_cast`'s instant path emits no `SMSG_SPELL_START` at all.
  Upstream's `prepare` sends it for every NON-triggered cast, instants included — a different finding
  from this one, and one that adds a broadcast packet per instant creature ability on a live server.

## F7: the all-avoided `spell_go_miss` path drops the triggered / ammo / persistent-AA cast flags [severity: minor]
- C++: `Spell::SendSpellGo` (Spell.cpp:3859-3870) computes one flag word for the packet regardless of
  whether every target avoided the cast — HIDDEN_COMBATLOG when triggered, AMMO when ranged,
  PERSISTENT_AA when the spell has a persistent-area-aura effect, UNKNOWN7 for item casts.
- Rust: `combat_wire.rs` `spell_go_miss` hardcodes `CastFlags::empty().set_unknown9()` and the cast
  source to the caster, so a fully-avoided *ranged* cast loses its projectile block and a
  fully-avoided triggered cast loses the hidden-combat-log bit. (`cast_state.rs`'s newer
  `finish_all_missed_cast` goes through `spell_go_multi` and does carry them — `spell_go_miss` is the
  older second all-missed path, still live at `world.rs:29238`.)
- Difference: on that one path the client draws an arrow-less ranged miss and writes a combat-log
  line upstream suppresses. Well-formed frame; no desync.
- Blocked here: correcting it means passing the same riders `spell_go_multi` takes, which changes the
  call at `world.rs:29238` — held by another agent this dispatch. Not attempted. (Simplest landing:
  delete `spell_go_miss` and route `world.rs:29238` through `spell_go_multi` with an empty hit list,
  which is what `finish_all_missed_cast` already does.)
- **2026-08-01 (world.rs pass): STILL BLOCKED — the recommended landing is not a `world.rs`-only
  edit.** Verified with world.rs in hand: the surviving call is inside
  `MapState::finish_missed_cast` (crates/world-core/src/world.rs:29413), whose ONLY caller is
  `crates/world-core/src/world/cast_state.rs:1316` behind the
  `!triggered && lone_avoider(missed)` guard. Deleting `spell_go_miss` means deleting
  `finish_missed_cast` (that is `spells__Spell_cast_pipeline` F7, whose payload also removes the
  forged `CAST_RESULT(OK)` and the ungated `begin_attack`), which means removing that guard,
  `lone_avoider` (cast_state.rs:1282) and its test (:1671), and finally `spell_go_miss` itself
  (`crates/world-core/src/update/combat_wire.rs:206`). Landing only the world.rs slice leaves the
  checkout non-building. **Escalated for `crates/world-core/src/world/cast_state.rs` and
  `crates/world-core/src/update/combat_wire.rs`; one edit with cast_pipeline F7 and with F3's
  hand-serialized SPELL_GO relay, which touches the same three send sites.**

`Resolution:` **FIXED 2026-08-01, as one edit with `spells__Spell_cast_pipeline#F7` and F3.**
`spell_go_miss` is deleted (`crates/world-core/src/update/combat_wire.rs`), and with it
`MapState::finish_missed_cast` (`crates/world-core/src/world.rs`), the
`!triggered && lone_avoider(missed)` delegation guard, `lone_avoider` itself and its test
(`crates/world-core/src/world/cast_state.rs`). Every zero-hit cast now goes through
`finish_all_missed_cast` → `spell_go_multi(caster, target, spell, item, &[], missed, triggered,
ammo)`, i.e. the same builder with an empty hit list, so the all-avoided announcement carries the
identical flag word to any other: HIDDEN_COMBATLOG when triggered, AMMO plus its projectile pair
when ranged, PERSISTENT_AA for a persistent-area-aura spell, UNKNOWN7 for an item cast.

Flag bits re-checked BY NUMBER against `enum SpellCastFlags` (`classic/src/game/Spells/Spell.h:46-56`)
and against the crate's constants — see F3's Resolution for the full table.

Fail-first (RED, with the retired `spell_go_miss` restored verbatim and the new test pointed at it):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags)'
FAIL [0.003s] world-core update::combat_wire::tests::an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags
  assertion `left == right` failed: an all-avoided cast keeps every cast-flag rider
   left: 272        (0x0110 — UNKNOWN9 | PERSISTENT_AA; the triggered and ammo bits are simply absent)
  right: 305        (0x0131 — HIDDEN_COMBATLOG | PERSISTENT_AA | AMMO | UNKNOWN9)
```
GREEN:
```
    PASS world-core update::combat_wire::tests::an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags
```
The test also asserts the trailing `uint32 ammoDisplayID` + `uint32 ammoInventoryType` pair really
lands after the `SpellCastTargets` block, which the old builder could not emit at all (no AMMO bit,
so nothing to trail).

- Resolution: there is one SPELL_GO builder now. `spell_go_miss` is deleted — it survives only as prose in a doc comment, with no definition or call site anywhere under `crates/` — and with it `MapState::finish_missed_cast`, the `!triggered && lone_avoider(missed)` delegation guard and `lone_avoider` itself. Every zero-hit cast goes through `finish_all_missed_cast` (`crates/world-core/src/world/cast_state.rs`) -> `spell_go_multi(caster, target, spell.id, item, &[], missed, triggered, world.cast_ammo(caster, spell))` plus the `set_unknown5()` persistent-AA rider, i.e. the identical flag word any other landing gets: HIDDEN_COMBATLOG when triggered, AMMO with its projectile pair when ranged, PERSISTENT_AA, UNKNOWN7 for an item cast — which is `Spell::SendSpellGo` computing one `castFlags` regardless of whether anything was struck. Pinned by `an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags` (`crates/world-core/src/update/combat_wire.rs`), asserting flag word 0x0131 and the trailing ammo pair; green 2026-08-03 (RED was 0x0110 against the restored builder).

## F8: two channel-cancel sites outside world.rs still use the completion teardown [severity: minor]
- C++: `Spell::cancel` (Spell.cpp:3032-3048) — both of these reach it, so both must broadcast
  `SendInterrupted(SPELL_FAILED_INTERRUPTED)`.
- Rust: `crates/world-core/src/world/cast_state.rs:792` (a fresh cast displacing a running channel —
  upstream `Unit::SetCurrentCastedSpell` → `InterruptSpell(CURRENT_CHANNELED_SPELL)` → `cancel`) and
  `crates/world-core/src/world/aura_state.rs:1673` (`CancelAuraAction::InterruptChannel`, the
  client cancelling a channel's own aura → `InterruptSpell` → `cancel`) both still call
  `MapState::stop_spell_channel`, which is the completion teardown.
- Difference: observers keep rendering the channel bar in exactly the two cases F1 was filed about,
  for casts cancelled through those two paths.
- Reachability: every cast started while a channel is running, and every client-side channel cancel
  via `CMSG_CANCEL_AURA`.
- Fix: one-token change at each site — `world.stop_spell_channel(x)` →
  `world.cancel_spell_channel(x)` (crates/world-core/src/world.rs:28205, already in place).
  **Blocked on `crates/world-core/src/world/cast_state.rs` and
  `crates/world-core/src/world/aura_state.rs`, neither in this dispatch's file set — escalated.**

`Resolution:` **FIXED 2026-08-01** (`crates/world-core/src/world/cast_state.rs:792` and
`crates/world-core/src/world/aura_state.rs:1675`, both now `cancel_spell_channel`).

Both call chains were re-read in the oracle before the change rather than taken from the finding:
- **cast_state.rs:792** (a fresh cast displacing a running channel) — `Unit::SetCurrentCastedSpell`
  (`Entities/Unit.cpp:4245-4253`): the `CURRENT_GENERIC_SPELL` arm calls
  `InterruptSpell(CURRENT_CHANNELED_SPELL, false)`, and `Unit::InterruptSpell`
  (`Unit.cpp:4316-4341`) calls `m_currentSpells[spellType]->cancel()`. `Spell::cancel`'s
  `SPELL_STATE_CHANNELING` arm (Spell.cpp:3045-3046) is `SendChannelUpdate(0);
  SendInterrupted(SPELL_FAILED_INTERRUPTED);` — so the displaced channel DOES broadcast the
  interrupt.
- **aura_state.rs:1675** (`CancelAuraAction::InterruptChannel`) —
  `WorldSession::HandleCancelAuraOpcode` (`Spells/SpellHandler.cpp:474-479`), the "channeled spell
  case": `_player->InterruptSpell(CURRENT_CHANNELED_SPELL);` → the same `cancel()`.
No caster-only `SMSG_CAST_RESULT` is added at either site:
`sendInterrupt = !(IsChanneledSpell || m_autoRepeat)` is `false` for a channel, so upstream sends
the observer FAILURE without a caster CAST_RESULT there.

Fail-first: this pair has no behavioural unit-test seam — `MapState` cannot be constructed without a
live `PgPool`, which is why `crates/world-core` has no `MapState` harness and every test in this
family pins a pure function instead. The classification itself IS pinned, by the pre-existing
`world::tests::only_a_cancelled_channel_broadcasts_the_interrupt`
(`ChannelStop::Cancelled.broadcasts_interrupt()` true, `Completed` false); what changed here is
which of the two constructors each site names, and that is a source fact:
```
$ grep -n "stop_spell_channel\|cancel_spell_channel" crates/world-core/src/world/{cast_state,aura_state}.rs
  (before)  cast_state.rs:792   world.stop_spell_channel(caster);
            aura_state.rs:1673  world.stop_spell_channel(player_guid);
  (after)   cast_state.rs:792   world.cancel_spell_channel(caster);
            aura_state.rs:1675  world.cancel_spell_channel(player_guid);
```
Recorded plainly rather than dressed up: the evidence here is the oracle read plus the source
diff, not a red test.

- Resolution: both out-of-`world.rs` sites now take the cancel teardown. `crates/world-core/src/world/cast_state.rs` calls `world.cancel_spell_channel(caster)` where a fresh cast displaces a running channel, and `crates/world-core/src/world/aura_state.rs` calls `world.cancel_spell_channel(player_guid)` on `CancelAuraAction::InterruptChannel`; neither file contains a `stop_spell_channel`/`stop_channel(..., Completed)` call on those paths any more. Both chains were re-read in the oracle: `Unit::SetCurrentCastedSpell` (Unit.cpp:4245-4253) -> `Unit::InterruptSpell` (:4316-4341) -> `Spell::cancel`'s channeling arm (Spell.cpp:3045-3046, `SendChannelUpdate(0); SendInterrupted(SPELL_FAILED_INTERRUPTED);`), and `WorldSession::HandleCancelAuraOpcode`'s channeled case (SpellHandler.cpp:474-479) -> the same `cancel()`. No caster-only `SMSG_CAST_RESULT` was added at either site because `sendInterrupt = !(IsChanneledSpell || m_autoRepeat)` is false for a channel. The Cancelled/Completed classification itself stays pinned by `only_a_cancelled_channel_broadcasts_the_interrupt` (green 2026-08-03); the site change is a source fact, recorded as such.

## F10: `begin_creature_cast`'s instant path emits no `SMSG_SPELL_START` [severity: minor]
Filed 2026-08-03 while refuting `#F9`. A different case: NON-triggered, not triggered.
- C++: `Spell::prepare` calls `SendSpellStart()` for every non-triggered cast under
  `if (!m_IsTriggeredSpell)` (`Spell.cpp:2969-2982`) — instants included, before the
  `if (m_timer == 0)` immediate-execute arm.
- Rust: `begin_creature_cast` short-circuits (`if cast_ms == 0 { execute_cast(..); return true; }`)
  and never sends the start. The port's own `begin_cast` comment argues this correctly for the PLAYER
  path; the creature path has the same gap.
- Difference: no cast bar and no start packet for an instant creature ability.
- Note: fixing this adds a broadcast packet per instant creature ability on a live server, which is
  why it is filed rather than folded into `#F9`.
- Owner slice: `crates/world-core/src/world.rs`.
- Resolution: fixed. The `spell_start` build and broadcast moved above the `cast_ms == 0`
  short-circuit, matching `Spell::Prepare` (`Spell.cpp:2969-2982`); `IsNeedSendToClient` (`:7108`) is
  unconditionally true for a non-triggered cast, so nothing filters it out.
- **Packet cost measured before landing, as instructed, because this adds a broadcast per instant
  creature ability.** 5,451 of 7,330 `ACTION_T_CAST` actions and 907 of 1,808 `creature_spell_list`
  rows are `castingtimeindex = 1`; **32,017 of 66,436** spawns belong to an entry with at least one
  instant EventAI cast. Summing `spawns / mean_repeat_seconds` over every (spawn, instant repeating
  row) pair gives **3,430 SPELL_STARTs/second as a hard ceiling** — that is every one of the 66,436
  spawns simultaneously in combat, ~1,715 per 500 ms tick. Per in-combat creature it is **0.054 per
  tick**, one packet every 9.3 s; at 200 creatures fighting, ~10.7/s. Each is one build plus one send
  per player in `players_near_pos`, so zero sends where nobody is watching.
- RED: *"an instant creature ability announces itself with exactly one SMSG_SPELL_START; observers saw
  []"*, pinned on golden bytes.

# Acknowledged divergences
- KNOWN: SMSG_CAST_RESULT ok/fail hand-serialized (typed crate inverted) — confirmed; the
  cast-result builders are out of this slice's emitter set and behave per KNOWN.
- KNOWN: channeled casts + pushback + aura-86 + channelinterruptflags + UNIT_CHANNEL_SPELL=144 —
  confirmed faithful. `start_spell_channel` (world.rs:18285) sets UNIT_FIELD_CHANNEL_OBJECT (20/21
  guid split) + UNIT_CHANNEL_SPELL (144) and sends MSG_CHANNEL_START{spell,duration}; the duration
  comes from SpellDuration.dbc, matching SendChannelStart's `duration`. `stop_spell_channel`
  (18352) clears the same fields and sends MSG_CHANNEL_UPDATE{time:0}, matching
  SendChannelUpdate(0). Pushback (18472) shortens ends_at and sends MSG_CHANNEL_UPDATE{remaining}.
- SMSG_SPELL_GO cooldown: in 1.12 there is NO cooldown bit in the cast-flags word; cooldown is
  applied via `Spell::SendSpellCooldown`→`AddCooldown` (Spell.cpp:3421) and computed client-side
  from spell info. Nothing in the SPELL_GO body to mismatch. (Cooldown math itself out of scope per
  KNOWN.)
- Idiom: cast-source guid rule (`m_CastItem ? item : caster`) preserved in both spell_start and
  spell_go (update.rs:1901/1926); CAST_FLAG_UNKNOWN9 always-on and CAST_FLAG_UNKNOWN7 for items
  preserved.
- Cast-flag values verified against Spell.h:48-56: HIDDEN_COMBATLOG=0x01, PERSISTENT_AA=0x10,
  AMMO=0x20, UNKNOWN7=0x40, UNKNOWN9=0x100 — the crate's set_hidden_combatlog/set_ammo/set_unknown7/
  set_unknown9 map to the correct bits.

# Deferred (tracked)
None — these gaps are not on the Spells/auras "Missing — owners" list in KNOWN.

# Ledger & tag discrepancies
- world.rs:18351 comments `stop_spell_channel` as "upstream: Spell::SendChannelUpdate(0)" — correct,
  but it does NOT also emit the SendInterrupted half that `Spell::cancel` pairs with
  SendChannelUpdate(0) at Spell.cpp:3045-3046 (see F1). The provenance tag is accurate for the
  channel-update half only.
- The `spell_go*` doc tags ("upstream: Spell::SendSpellGo") are accurate for the body layout, but
  do not note the unset PERSISTENT_AA flag (F2). Doc-only.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: 6 (SendSpellGo, WriteSpellGoTargets, WriteAmmoToPacket, SendChannelStart,
  SendChannelUpdate, SendSpellCooldown, SendInterrupted). Mapped via Rust counterparts: 5
  (SendSpellGo→spell_go/_multi/_miss; WriteSpellGoTargets→hit/miss vecs; WriteAmmoToPacket→
  cast_ammo+ammo flag; SendChannelStart→start_spell_channel; SendChannelUpdate→stop_spell_channel/
  pushback; SendSpellCooldown→AddCooldown path, out of audit per KNOWN). Missing: SendInterrupted
  (F1).
- Delegated (wow_world_messages): SMSG_SPELL_GO, MSG_CHANNEL_START_Server, MSG_CHANNEL_UPDATE_Server
  body layouts — verified field order against C++. Golden-byte status: no dedicated golden test in
  crates/world-core for these opcodes; coverage is the crate's own round-trip tests plus
  field-level unit tests (update.rs:2593-2677 check cast-source guid, hidden-combatlog flag, ammo
  block). Per the delegation rule this is acceptable for a typed-crate opcode; SpellMiss reflect
  gap noted as F3.
- Tests run (2026-08-01): `cargo fmt`, `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets
  -- -D warnings`, `SQLX_OFFLINE=true cargo nextest run -p world-core`. Two new golden byte tests in
  `crates/world-core/src/update/combat_wire.rs` (`melee_swing_body_matches_the_reference_frame`,
  `spell_go_clamps_its_target_lists_to_the_wire_count_byte`), both written RED before the fix.

## 2026-08-01 sweep of `crates/world-core/src/update/combat_wire.rs`
Every builder in the file was compared against the oracle's writer, byte order and field width, and
every opcode and enum constant was checked **by number** against the C++ (not by name). Result:
2 new byte-level defects (F4, F5), 2 new flag-level gaps blocked on held files (F6, F7).

| builder | oracle | verdict |
| --- | --- | --- |
| `attack_start` | `Unit::SendMeleeAttackStart` (Unit.cpp:2824) | OK — full 8-byte guids on both sides; opcode 0x0143 |
| `attack_stop` | `Unit::SendMeleeAttackStop` (Unit.cpp:2834) | OK — **packed** guids + `uint32(IsDead())`; the typed model is `PackedGuid`, checked because ATTACKSTART and ATTACKSTOP differ |
| `cast_result_ok` / `cast_result_fail` | `Spell::SendCastResult` (Spell.cpp:3756) | OK — spell id, `uint8(0)` ok / `uint8(2)+reason` fail, per-reason extras appended by callers; opcode 0x0130 (Opcodes.h:342) |
| `spell_start` | `Spell::SendSpellStart` (Spell.cpp:3814) | layout OK (packed cast source, packed caster, u32 spell, u16 flags, u32 timer, targets, ammo **after** targets); flag gap → **F6** |
| `spell_go` | `Spell::SendSpellGo` (Spell.cpp:3851) | OK for its single-hit use (creature visual casts) |
| `spell_go_multi` | `Spell::SendSpellGo` + `WriteSpellGoTargets` | reflect byte → **F3**; count-byte wrap → **F5** (fixed) |
| `spell_go_miss` | same | flag gap → **F7** |
| `unit_targets` | `SpellCastTargets::write` (Spell.cpp:287) | OK — `u16` mask then the unit's **packed** guid; `TARGET_FLAG_UNIT = 0x02` on both sides |
| `melee_swing_body` | `Unit::SendAttackStateUpdate` (Unit.cpp:6105) | school index vs mask → **F4** (fixed). Order, widths, `HitInfo` bits (0x2/0x4/0x10/0x80/0x800/0x4000/0x8000, Unit.h:174) and `VictimState` values (0/2/3/5 + full-block rule, Unit.h:161) all match |
| `spell_damage_log` | `Unit::SendSpellNonMeleeDamageLog` (Unit.cpp:5860) | OK — school is `uint8` here (unlike the periodic log), `HitInfo` is the `u32` SPELL_HIT_TYPE word, and the trailing `uint8(0)` debug switch is the model's `extend_flag`. Crit/split ride `hit_info`, which callers overwrite (world.rs:25457) |
| `periodic_aura_log` | `Unit::SendPeriodicAuraLog` (Unit.cpp:5926) | OK — heal/energize/leech arms; `misc_value` (power type) is written **before** the amount in both |
| `periodic_damage_log_body` | same, DAMAGE arm | OK — the documented hand-roll: `uint32` school where the typed model writes `u8`; field order matches :5941-5944 |
| `spell_heal_log` | `Unit::SendHealSpellLog` (Unit.cpp:7201) | OK — packed victim, packed caster, spell, damage, `uint8 critical` (callers set it, world.rs:25587) |
| `spell_energize_log` | `Unit::SendEnergizeSpellLog` (Unit.cpp:7212) | OK — power written as `uint32`; `Powers` values 0/1/2/3/4 match the crate |
| `log_xpgain_body` | `Player::SendLogXPGain` (Player.cpp:2686) | OK — full guid, `uint32(given+rested)`, `uint8(kill?0:1)`, kill-only `uint32`+`float` |
| `combo_update` | `Player::SendComboPoints` (Player.cpp:18174) | OK — a values update of `PLAYER_FIELD_COMBO_TARGET` + `PLAYER_FIELD_BYTES` byte 1 |

Opcodes verified by number against Opcodes.h: `SMSG_ATTACKERSTATEUPDATE = 0x14A` (:368),
`SMSG_LOG_XPGAIN = 0x1D0` (:502), `SMSG_PERIODICAURALOG = 0x24E` (:628), `SMSG_CAST_RESULT = 0x130`
(:342), `SMSG_SPELL_GO = 0x132` (:344).

Not fixable in this file, noted for the owning slices: the port's `MeleeOutcome` has no `Evade`
variant, so upstream's `MELEE_HIT_EVADE` frame (`HITINFO_MISS | HITINFO_SWINGNOHITSOUND`,
`VICTIMSTATE_EVADES = 6`, Unit.cpp:1990-2003) cannot be produced — `crates/world-core/src/combat.rs`
owns that enum. And `unit_targets` always writes `TARGET_FLAG_UNIT` + the target guid, where
upstream echoes the client's own `m_targets` (a self-buff carries `TARGET_FLAG_SELF = 0x0000` and no
guid); well-formed either way, so it is recorded here rather than filed.

# Suspected upstream bug
None. `Spell::WriteSpellGoTargets`'s reflect byte, the 255 clamp and `GetFirstSchoolInMask` are all
deliberate and self-consistent upstream; the divergences above are the port's.

Resolution: not an upstream bug; nothing mirrored. No UPSTREAM_BUGS entry.
