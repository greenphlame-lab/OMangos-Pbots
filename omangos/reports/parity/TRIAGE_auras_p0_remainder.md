---
area: auras — P0 triage remainder
slice: triage of the residual P0 aura findings
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them)
checked: 2026-08-03
---

# Triage — DISPATCH_COVERAGE_AURAS P0 remainder (28 findings)

- Date: 2026-08-01
- Oracle: `../mangos-classic` @ `2137d9922` (verified)
- Port HEAD: `8cf6403a` (tree dirty — other agents mid-edit in `world.rs`/`update/`; read as-is)
- Reachability oracle: live `postgres://mangos@127.0.0.1:5432/mangos`, schema `vanilla`.
  Two counts are given per finding:
  - **carriers** = `spell_template` rows whose `effectapplyauraname1..3` contain the aura id
  - **held** = `character_spell` rows for the notable carrier(s) — i.e. how many characters on this
    realm already know the spell. This is a *measured* reachability signal, not an estimate.
- Every aura id below was re-checked against `src/game/Spells/SpellAuraDefines.h` at the pinned
  oracle revision. Only one constant in the port was mis-numbered, and it has since been corrected
  (F54).

**No ACK verdicts.** `docs/porting/M4I_AUDIT.md` lists aura 68 and aura 155 in its *M4.i coverage
table* with a `◌` status ("minimap marker, client-side" / "no drowning yet"), but that table is a
2026-06-11 level-≤12 inventory, not a decision. The same file states directly, above its
"Intentional divergences" section: *"Anything not listed here is a bug, not a choice — the port is
faithful by default, and reachability arguments do not retire work."* Neither aura appears in that
section, and `grep`ping every `Missing — owners` cell in `docs/porting/UPSTREAM_SYNC.md` for these
aura names returns nothing. So all 27 unfixed findings stay `open`.

Note also that the aura-155 audit reason ("no drowning yet") is **stale**: drowning is now modelled
(`crates/world-core/src/environment.rs`, `MirrorTimer::Breath`), which is exactly what makes F17/F45
observable today.

---

## Summary table

| id | aura | verdict | carriers | held (notable) | fix lands in |
|---|---|---|---|---|---|
| F7 | 43 PROC_TRIGGER_DAMAGE | open | 47 | 56/53/39/26 Bless. of Sanctuary; 42/39/26 Holy Shield | `world.rs` + `auras.rs` |
| F17 | 82 WATER_BREATHING | open | 14 | 224 Unending Breath; 135 Water Breathing | `environment.rs` + `aura_state.rs` |
| F18 | 68 MOD_STALKED | open (partial) | 7 | 335 Hunter's Mark r1; 241 Mind Vision | `world.rs` |
| F19 | 58 MOD_INCREASE_SWIM_SPEED | open | 15 | Ghost 8326 (every dead player) | `world.rs` |
| F21 | 97 MANA_SHIELD | open | 10 | 202 Mana Shield r1; 173 r2 | `auras.rs` + `world.rs` |
| F26 | 60 MOD_PACIFY_SILENCE | open | 13 | 0 (NPC/raid only; Web Wrap, Gift of Stone) | `world.rs` + `cast_state.rs` |
| F29 | 37 EFFECT_IMMUNITY | open | 11 | 0 (WSG flags, boss taunt-immunity) | **`spell_math.rs` only** |
| F30 | 104 WATER_WALK | open | 6 | 190 Levitate; 115 Water Walking | `world.rs` |
| F31 | 144 SAFE_FALL | open | 5 | 226 Safe Fall; 62 Feline Grace | `world.rs` + `combat_math.rs` |
| F33 | 73 MOD_POWER_COST_SCHOOL | open | 20 | 0 (item suffix/trinket) | **`spells.rs` + `cast_state.rs`** |
| F34 | 129 MOD_SPEED_ALWAYS | open | 5 | 0 (creature-only) | `world.rs` |
| F35 | 93 MOD_UNATTACKABLE | open | 3 | 66 Divine Intervention (talent 19752) | `world.rs` |
| F36 | 172 MOD_MOUNTED_SPEED_NOT_STACK | open | 3 | 11 Pursuit of Justice | `world.rs` |
| F40 | 72 MOD_POWER_COST_SCHOOL_PCT | open | 5 | 0 (Lucifron's Curse, MC) | **`spells.rs` + `cast_state.rs`** |
| F41 | 130 MOD_MOUNTED_SPEED_ALWAYS | open | 4 | 0 (Mithril Spurs enchant) | `world.rs` |
| F42 | 95 GHOST | open (partial) | 3 | Ghost 8326 (every dead player) | `world.rs` + `resurrect_ops.rs` |
| F43 | 100 AURAS_VISIBLE | open | 2 | 215 Detect Magic | `world.rs` |
| F44 | 120 UNTRACKABLE | open | 2 | 221 Aspect of the Beast | `world.rs` |
| F45 | 155 MOD_WATER_BREATHING | open | 2 | **2724 Underwater Breathing (NElf racial)** | `environment.rs` + `aura_state.rs` |
| F46 | 96 SPELL_MAGNET | open | 1 | 113 Grounding Totem (8177) | `world.rs` |
| F47 | 151 TRACK_STEALTHED | open | 1 | 253 Track Hidden | `world.rs` |
| F48 | 182 MOD_RESISTANCE_OF_STAT_PERCENT | open | 1 | **14 Arcane Resilience** (report said 0) | `world.rs` + `aura_state.rs` |
| F49 | 83 MOD_BASE_RESISTANCE | open | 12 | 0 | `spell_math.rs` + `world.rs` |
| F50 | 191 USE_NORMAL_MOVEMENT_SPEED | open | 3 | 0 | `world.rs` |
| F51 | 183 MOD_CRITICAL_THREAT | open | 2 | 0 | **`world/threat_state.rs`** |
| F52 | 147 MECHANIC_IMMUNITY_MASK | open | 1 | 0 | **`spell_math.rs` only** |
| F54 | 152 MOD_DETECTED_RANGE | **fixed** | 0 | — | — |
| F55 | 167 MOD_RANGED_ATTACK_POWER_PCT | open | **0** | 0 | `world.rs` |
| F56 | 171 MOD_SPEED_NOT_STACK | open | **0** | 0 | `world.rs` |

---

## F54 — aura 152 `SPELL_AURA_MOD_DETECTED_RANGE` — **FIXED**

The only finding in this batch that is no longer true. The report's core claim was a **mis-numbered
constant** (`= 135`, which is `MOD_HEALING_DONE`, so the aggro scan added the player's +healing to
the creature aggro radius). At HEAD:

- `crates/world-core/src/auras.rs:117` — `pub const AURA_MOD_DETECTED_RANGE: u32 = 152;`
  Matches `SpellAuraDefines.h:287 SPELL_AURA_MOD_DETECTED_RANGE = 152`.
- `crates/world-core/src/world.rs:21606` — the live read, inside `MapState::acquire_targets`'s
  per-player `AggroScanFacts` hoist:
  `let detected_mod = self.sim.aura.book.modifier_total(player, auras::AURA_MOD_DETECTED_RANGE, 0);`
  which is upstream's `Creature::GetAttackDistance` `+= target->GetTotalAuraModifier(SPELL_AURA_MOD_DETECTED_RANGE)`.
- A regression test pins both halves: `crates/world-core/src/auras.rs:1284`
  `aura_constants_match_the_upstream_enum_ids` asserts `AURA_MOD_DETECTED_RANGE == 152` **and**
  `!= 135` with the comment "135 is MOD_HEALING_DONE — reading it here adds +healing to the aggro
  radius".

Upstream shape: `HandleNoImmediateEffect` — behaviour lives at the point of use, which is exactly
how the port does it (no handler, a read in the aggro scan). Measured carriers: **0** rows in
`vanilla.spell_template` carry aura 152, so this was pure hygiene — but the mis-numbered constant was
a live *wrong* read, so fixing it mattered regardless of carrier count.

---

## Player-reachable, sizeable behaviour (fix these first)

### F45 — aura 155 `SPELL_AURA_MOD_WATER_BREATHING` — open
- C++: `SpellAuras.cpp:1701 Aura::HandleModWaterBreathing` — a real apply/remove side effect:
  `Player::SetWaterBreathingIntervalMultiplier(GetTotalAuraMultiplier(SPELL_AURA_MOD_WATER_BREATHING))`.
- Rust: `crates/world-core/src/environment.rs:293` holds `breathing_multiplier: f32`, initialised to
  `1.0` at `:301` and consumed by `breathing_interval` at `:314-322` and the drain gate at `:353`/`:425`.
  **It has no setter and no writer anywhere in the workspace** (`rg breathing_multiplier crates/` →
  5 hits, all inside `environment.rs`, all reads/init). So the racial is inert.
- Reachability: 2 carriers; **Underwater Breathing (5227) is held by 2724 characters** — the Night
  Elf racial passive, i.e. every night elf on the realm. This is the single most-held spell in the
  whole batch and the report's "1 reachable of 2" badly undersells it.
- Fix lands in: `crates/world-core/src/environment.rs` (add the setter) + the aura apply/remove hook
  (`crates/world-core/src/world/aura_state.rs`). **Does not need `world.rs`** if the hook is placed
  in `aura_state.rs` alongside `refresh_aura_modifiers`.

### F17 — aura 82 `SPELL_AURA_WATER_BREATHING` — open
- C++: `SpellAuras.cpp:1688 Aura::HandleWaterBreathing` — sets the multiplier to **0** (unlimited
  breath) on apply, and on remove falls back to the aura-155 multiplier if no other aura-82 holds.
  Note the ordering: 82 wins over 155; both write the same field.
- Rust: same site as F45 — `breathing_multiplier` never written. The `> 0.0` guards at
  `environment.rs:353` and `:425` already implement the "0 = never drains" semantics, so the
  infrastructure is present and only the writer is missing.
- Reachability: 14 carriers. Held: **Unending Breath (5697) 224 chars** (warlock, level 16),
  **Water Breathing (131) 135 chars** (shaman), Aquatic Form Passive (5421), Greater Water
  Breathing (22807, 1 item), Noggenfogger Elixir (16591), Hallow's End Candy (24925).
- Fix lands in: same files as F45. **Do these two together** — they share one field and upstream's
  remove path for 82 explicitly reads 155.

### F18 — aura 68 `SPELL_AURA_MOD_STALKED` — open (partial)
- C++: `SpellAuras.cpp:3079 Aura::HandleAuraModStalked` — pure flag:
  `SetFlag(UNIT_DYNAMIC_FLAGS, UNIT_DYNFLAG_TRACK_UNIT)` / `RemoveFlag`.
  `UNIT_DYNFLAG_TRACK_UNIT = 0x0002` (`src/game/Globals/SharedDefines.h:1478`).
- Rust ported half: `crates/world-core/src/spells.rs:2788` declares `const SPELL_AURA_MOD_STALKED: u32 = 68;`
  (id correct) and `:2801` uses it in `is_hunters_mark`-style single-target tracking. That is a
  *predicate*, not the aura's effect.
- Rust missing half: nothing in the workspace writes `UNIT_DYNFLAG_TRACK_UNIT`. `rg "TRACK_UNIT"
  crates/` returns 0 hits; the only dynflag the aura dispatch writes is `UNIT_DYNFLAG_SPECIALINFO`
  (`world/math.rs:265`, Beast Lore). The marked target never lights up on the caster's minimap.
- Reachability: 7 carriers. Held: **Hunter's Mark 1130 = 335 chars**, 14323 = 260, 14324/14325;
  **Mind Vision 2096 = 241 chars**, 10909.
- Fix lands in: `crates/world-core/src/world.rs` — the `aura_side_effects` dispatch at `world.rs:55577`,
  reusing the `broadcast_dynamic_flags` helper the Empathy arm already uses.

### F47 — aura 151 `SPELL_AURA_TRACK_STEALTHED` — open
- C++: `SpellAuras.cpp:2174 Aura::HandleAuraTrackStealthed` — pure flag, player-only:
  `ApplyModByteFlag(PLAYER_FIELD_BYTES, 0, PLAYER_FIELD_BYTE_TRACK_STEALTHED, apply)` with
  `PLAYER_FIELD_BYTE_TRACK_STEALTHED = 0x02` (`Player.h:393`).
- Rust: unreferenced. `PLAYER_FIELD_BYTES` byte 0 *is* already written from live state —
  `crates/world-core/src/update/misc_updates.rs:168` composes the whole word — so the wire path
  exists; only the aura-driven bit is absent.
- Reachability: 1 carrier, **Track Hidden (19885) held by 253 characters** (rogue, level 24).
- Fix lands in: `world.rs:55577 aura_side_effects` (set the bit + re-emit via `misc_updates.rs`).

### F44 — aura 120 `SPELL_AURA_UNTRACKABLE` — open
- C++: `SpellAuras.cpp:4374 Aura::HandleAuraUntrackable` — pure flag:
  `SetVisFlags(UNIT_VIS_FLAG_UNTRACKABLE)` / `RemoveVisFlags`, value `0x04` (`Unit.h:125`).
- Rust: `Player.vis_flags` exists (`crates/world-core/src/entities.rs:250`, `UNIT_FIELD_BYTES_1`
  byte 3) and is emitted in the create block (`update/player_create.rs:554-559`); the stealth creep
  bit `0x02` is already driven from `aura_side_effects` (`world.rs:55583 VIS_FLAG_CREEP`). Nothing
  sets `0x04`.
- Reachability: 2 carriers. **Aspect of the Beast (13161) held by 221 characters** (hunter, level 30).
- Fix lands in: `world.rs:55577 aura_side_effects` — a two-line sibling of the existing creep-bit arm.

### F43 — aura 100 `SPELL_AURA_AURAS_VISIBLE` — open
- C++: `SpellAuras.cpp:3383 Aura::HandleAurasVisible` — pure flag:
  `ApplyModFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_AURAS_VISIBLE, apply)`, value `0x08000000`
  (`Unit.h:492`, commented "magic detect").
- Rust: unreferenced; `rg AURAS_VISIBLE crates/` → 0 hits.
- Reachability: 2 carriers. **Detect Magic (2855) held by 215 characters** (mage, level 16);
  Silenced (1852).
- Fix lands in: `world.rs:55577 aura_side_effects` + the `UNIT_FIELD_FLAGS` write path already used
  by `refresh_cc_state` (`world.rs:56361`).

### F30 — aura 104 `SPELL_AURA_WATER_WALK` — open
- C++: `SpellAuras.cpp:1661 Aura::HandleAuraWaterWalk` — apply/remove side effect,
  `GetTarget()->SetWaterWalk(apply)` (guarded on `Real`).
- Rust: the aura id is present *only* in the shapeshift purge list —
  `crates/world-core/src/world.rs:56222` `const AURA_WATER_WALK: u32 = 104;` inside
  `purge_shapeshift_movement_auras`, where it names spells to remove. The two actual water-walk
  emitters are the GM command (`world/gm_state.rs:47 gm_set_water_walk`) and a summon script
  (`world.rs:5706 set_summon_water_walk` ← `content/src/world_scripts/item_scripts.rs:403`).
  No aura application reaches either.
- Reachability: 6 carriers. Held: **Levitate (1706) 190 chars** (priest, 34), **Water Walking (546)
  115 chars** (shaman, 28), Water Walking 11319 (1 item), Hallow's End Candy 24927, Levitate 27986.
- Fix lands in: `world.rs:55577 aura_side_effects`, calling the existing
  `creature_set_water_walk` (`world.rs:34071`) / the player `SMSG_MOVE_WATER_WALK` half of
  `gm_state.rs:47`. Interlocks with F42 (upstream's ghost handler also toggles water-walk, gated on
  `!HasAuraType(SPELL_AURA_WATER_WALK)`).

### F31 — aura 144 `SPELL_AURA_SAFE_FALL` — open
- C++: `Aura::HandleAuraSafeFall` (`SpellAuras.cpp:5649`) is an **empty no-op** — the aura's whole
  behaviour lives at the point of use, `Player::HandleFall` (`Entities/Player.cpp:19751`):
  `int32 safe_fall = GetTotalAuraModifier(SPELL_AURA_SAFE_FALL);`
  `float damageperc = 0.018f * (z_diff - safe_fall) - 0.2426f;`
  Note bug-for-bug detail: the `z_diff >= 14.57f` *entry gate* uses the **raw** z_diff; only the
  damage percentage subtracts `safe_fall`.
- Rust: `crates/world-core/src/world.rs:59766 handle_fall` reads only aura 105 (`FEATHER_FALL`) and
  106 (`HOVER`), then calls `fall_damage(z_diff, max_health, rate)`. `world.rs:59771` says so in
  line: `// Safe Fall (144) height reduction is not modeled (no ≤12 aura applies it).` — the "≤12"
  reason is a stale M4.i artifact.
- The floor lives inside the helper (`world/combat_math.rs:390-392`, `if z_diff < 14.57 { return 0 }`),
  so a faithful fix must add a `safe_fall` parameter rather than pre-subtracting at the call site.
- Reachability: 5 carriers. Held: **Safe Fall (1860) 226 chars** (rogue talent), **Feline Grace
  (20719) 62 chars** (druid), Safe Fall 18443/24350, Soft Landin' 23409.
- Fix lands in: `crates/world-core/src/world/combat_math.rs` (signature) **and**
  `crates/world-core/src/world.rs:59766` (the read + call). Needs `world.rs`.
- Resolution: the raw-`z_diff` entry gate above is not an upstream bug. Below `safe_fall + 13.5`
  yards the damage percentage is negative and nothing is dealt, so the gate's reading changes no
  outcome; the port keeps it, pinned by `safe_fall_shortens_the_curve_without_lowering_the_entry_gate`.
  No UPSTREAM_BUGS entry.

### F21 — aura 97 `SPELL_AURA_MANA_SHIELD` — open
- C++: `SpellAuras.cpp:5063 Aura::HandleManaShield` — apply-time side effect (folds the caster's
  +spelldamage benefit into `m_modifier.m_amount`, mage-family gated on family flag `0x8000`); the
  *absorb* itself is consumed in `Unit::CalculateDamageAbsorbAndResist`, where the soak is paid out
  of the holder's **mana** at the effect's mana-per-point ratio, not out of a flat pool.
- Rust: `crates/world-core/src/auras.rs:814 AuraBook::absorb` hard-codes
  `const SCHOOL_ABSORB: u32 = 69;` and skips every other kind (`if kind != SCHOOL_ABSORB … continue`).
  There is no aura-97 arm and no mana-drain path. `rg "MANA_SHIELD" crates/world-core/src` → 0 hits.
- Reachability: 10 carriers. Held: **Mana Shield 1463 = 202 chars**, 8494 = 173, 10193 = 40, plus
  8495/10191/10192 and the two talent-modified 17740/17741.
- Fix lands in: `crates/world-core/src/auras.rs` (a second pool kind in `absorb`) **and**
  `crates/world-core/src/world.rs` (the mana debit + the `SpellBaseDamageBonusDone * 0.5` apply-time
  benefit). Needs `world.rs`.

### F7 — aura 43 `SPELL_AURA_PROC_TRIGGER_DAMAGE` — open
- C++: `HandleNoImmediateEffect` — the behaviour is in `Unit::ProcDamageAndSpellFor` /
  `Unit::HandleProcTriggerDamageAuraProc`, which deals the modifier's flat amount back at the
  attacker as spell damage of the aura's school.
- Rust: `crates/world-core/src/auras.rs:741 proc_trigger_auras` filters `kind == AURA_PROC_TRIGGER_SPELL`
  (42) only; `world.rs:36678` walks that list. The sibling aura 15 `DAMAGE_SHIELD` *is* ported
  (`world.rs:36654 const DAMAGE_SHIELD: u32 = 15;` → `reflect_damage_shields` at `world.rs:36652`),
  which is why Lightning Shield partly works — but aura 43 has no arm anywhere.
- Reachability: **47 carriers** — the largest in this batch, and the report's "example spell 8788
  Lightning Shield" understates it (8788 is held by 0 characters; it is a creature-template spell).
  The player-held carriers are Paladin trainer/talent abilities:
  **Blessing of Sanctuary 20911/20912/20913/20914 = 56/53/39/26 chars**, Greater Blessing of
  Sanctuary 25899 = 27, **Holy Shield 20925/20927/20928 = 42/39/26 chars**. Plus Flameblade
  7806-7808 (shaman weapon buff) and the craftable shield spikes (9782, 9784, 12099, 12782, 16624,
  16550, 27688). ~25 of the 47 are `zzOLD` deprecates.
- Fix lands in: `crates/world-core/src/auras.rs` (expose the aura-43 modifiers) + **`world.rs`**
  (the proc walk at `world.rs:36678` and the damage emission).

### F42 — aura 95 `SPELL_AURA_GHOST` — open (partial)
- C++: `SpellAuras.cpp:4396 Aura::HandleAuraGhost` — three side effects on apply:
  `SetVisFlags(UNIT_VIS_FLAG_GHOST)` (0x01, `Unit.h:123`), `SetFlag(PLAYER_FLAGS, PLAYER_FLAGS_GHOST)`,
  and `if (!player->HasAuraType(SPELL_AURA_WATER_WALK)) player->SetWaterWalk(true)`; symmetric on remove.
- Rust ported half: `crates/world-core/src/world/resurrect_ops.rs:127` sets
  `player.player_flags |= PLAYER_FLAGS_GHOST` on repop and `:222`/`:368`/`:609`/`:659` (plus
  `world/battlegrounds.rs:867`) clear it.
- Rust missing half: the flag is driven by the repop/resurrect paths *directly*, never derived from
  the aura, so an aura-95 application from any other source is a no-op. Neither `UNIT_VIS_FLAG_GHOST`
  (`vis_flags` bit 0x01) nor the water-walk toggle is wired. `rg VIS_FLAG_GHOST crates/` → 0 hits.
- Reachability: 3 carriers — Ghost 8326 (the corpse-run aura the port applies at `world.rs:876`,
  so effectively every dead player), Ghost 9036, Into the Rift 10454.
- Fix lands in: `world.rs:55577 aura_side_effects` + `world/resurrect_ops.rs`. Couple with F30
  (the water-walk arm) and F19 (8326 also carries aura 58).

### F19 — aura 58 `SPELL_AURA_MOD_INCREASE_SWIM_SPEED` — open
- C++: `SpellAuras.cpp:2898 Aura::HandleAuraModIncreaseSwimSpeed` → `UpdateSpeed(MOVE_SWIM, true)`;
  the value is folded in `Unit::UpdateSpeed`'s `MOVE_SWIM` arm as a max-positive modifier.
- Rust: swim speed is never derived. `crates/world-core/src/world.rs:57329 live_speeds` sets
  `run` only and takes every other speed from the `update::PLAYER_SPEEDS` constant;
  `run_speed_rate` (`world.rs:57150`) folds only 31 / 32 / 33.
- Reachability: 15 carriers. Notable: **Ghost 8326** (the corpse-run aura — "+25% run & swim speed"
  per the port's own comment at `world.rs:876`, so every corpse run is currently 25% slower in water
  than upstream), Aquatic Form Passive 5421 (druid), Master Angler 24347, Swim Speed 7840,
  Swimming Speed 8747, plus creature debuffs (Slime, Aquatic Miasma, Siren's Song).
- Fix lands in: **`world.rs`** — `run_speed_rate`/`live_speeds` need a swim sibling plus an
  `SMSG_FORCE_SWIM_SPEED_CHANGE` emitter.

### F46 — aura 96 `SPELL_AURA_SPELL_MAGNET` — open
- C++: `HandleNoImmediateEffect` — behaviour is at the point of use, `Unit::SelectMagnetTarget`,
  which redirects a single-target spell onto the magnet holder and consumes a charge.
- Rust: no magnet selection exists — `rg -i magnet crates/world-core/src` → 0 hits.
- Reachability: 1 carrier, Grounding Totem Effect (8178), applied by the totem passive 8179 which
  sits on creature_template 5925 "Grounding Totem", summoned by **Grounding Totem (8177), held by
  113 characters** (shaman, level 30). The report's "1 reachable of 1" is right but reads
  low-priority; it is a real, commonly-slotted shaman PvP cooldown.
- Fix lands in: **`world.rs`** — the single-target acquisition step of the cast pipeline.

### F35 — aura 93 `SPELL_AURA_MOD_UNATTACKABLE` — open
- C++: `SpellAuras.cpp:4454 Aura::HandleModUnattackable` — apply-side effect **plus** a flag:
  `if (Real && Apply) GetTarget()->CombatStop();` then
  `ApplyModFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNTARGETABLE, Apply)` (`0x00010000`, `Unit.h:482`).
- Rust: no reference. `UNIT_FLAG_UNTARGETABLE` appears at `world.rs:26599` and `world.rs:45573` but
  only as part of unrelated static flag masks, never from an aura.
- Reachability: 3 carriers. **Divine Intervention (19753) is triggered by talent spell 19752, held
  by 66 characters** (paladin); Phase Shift (4511) is triggered by 4630/20329 (warlock Imp);
  Spirit of Redemption (27792) — the port already models the SoR form (`auras.rs`
  `AURA_SPIRIT_OF_REDEMPTION`), so its untargetability is a live gap in ported content.
- Fix lands in: `world.rs:55577 aura_side_effects` (flag + `combat_stop`).

### F26 — aura 60 `SPELL_AURA_MOD_PACIFY_SILENCE` — open
- C++: `SpellAuras.cpp:4390 Aura::HandleAuraModPacifyAndSilence` — literally
  `HandleAuraModPacify(apply, Real); HandleAuraModSilence(apply, Real);` i.e. it sets both
  `UNIT_FLAG_PACIFIED` and `UNIT_FLAG_SILENCED` and runs silence's cast/channel interrupt.
- Rust: every CC gate keys on 25 and 27 separately and none on 60 —
  `world.rs:55575-55576` (the `aura_side_effects` match arms), `world.rs:56381`/`:56384`
  (`refresh_cc_state`'s flag composition), `world/cast_state.rs:610`/`:615` (the cast gates), and
  `world.rs:22073` (the melee gate). Aura 60 applies and does nothing.
- Reachability: 13 carriers, **0 held by any character**. The reachable content is NPC/raid-side:
  Web Wrap 28618-28621 (Maexxna, Naxxramas), Gift of Stone 16470 (1 item), The Black Sleep 17446,
  Tendrils of Air 23010, Left for Dead 8359. The report's "example spell 851 Polymorph: Sheep"
  is misleading — 851 is an NPC-cast sheep, not the player Polymorph (118), and is held by nobody.
- Fix lands in: `world.rs` (`aura_side_effects` + `refresh_cc_state`) **and**
  `world/cast_state.rs`. Cheapest possible shape: a shared `is_pacified` / `is_silenced` predicate
  that ORs 25|60 and 27|60, so the five call sites each change by one word.

---

## Real but low-reachability (correct under the faithful-port rule; rank later)

### F29 — aura 37 `SPELL_AURA_EFFECT_IMMUNITY` — open — **no `world.rs`**
- C++: `SpellAuras.cpp:2962 Aura::HandleAuraModEffectImmunity` —
  `ApplySpellImmune(this, IMMUNITY_EFFECT, m_modifier.m_miscvalue, apply)` where the misc value is a
  **`SpellEffects` effect id**; plus, on a positive apply, `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_INVULNERABILITY_BUFF_CANCELS)`.
  Consulted by `Unit::IsImmuneToSpellEffect`.
- Rust: `crates/world-core/src/world/spell_math.rs:851 effect_immune_mask` implements exactly the
  sibling arms — aura 77 `MECHANIC_IMMUNITY` (`:558`) and aura 38 `STATE_IMMUNITY` (`aura_state_immune`) —
  and *not* the effect-id arm. The `ai.rs:205 immunity::EFFECT` constant is the DB-driven
  `creature_immunities` path, unrelated to the aura. There is no `= 37` aura constant in the workspace.
- Reachability: **11** carriers (report said 13), 0 held. Carriers: Warsong Flag 23333 / Silverwing
  Flag 23335 (WSG carriers' effect immunity), Silithyst 29519, Immune Effect: Taunt 20027 and
  Immune Effect: Taunt & AttackMe 26602 (boss taunt immunity — note 26602 *also* carries aura 38,
  which the port already handles, so the 37 half is the residual), Veil of Darkness 28350,
  Periodic Knock Away 21737, Ryson's All Seeing Eye 21546, Healer Champion 21561,
  Using Control Console 24937, zzOLDPlayer Immunities 8597.
- Fix lands in: **`crates/world-core/src/world/spell_math.rs` alone** — add an `aura_effect_immune`
  next to `aura_mechanic_immune` and OR it into `effect_immune_mask`. Fully parallel-safe.

### F52 — aura 147 `SPELL_AURA_MECHANIC_IMMUNITY_MASK` — open — **no `world.rs`**
- C++: `SpellAuras.cpp:2951 Aura::HandleModMechanicImmunityMask` — the handler body only does the
  `SPELL_ATTR_EX_IMMUNITY_PURGES_EFFECT` purge (`RemoveAurasAtMechanicImmunity(mechanic, GetId())`)
  and ends with the comment *"check implemented in Unit::IsImmuneToSpell and Unit::IsImmuneToSpellEffect"* —
  i.e. it is the mask form of aura 77, misc value being a **bitmask** of mechanics, not one id.
- Rust: `rg "\b147\b" crates/world-core/src` returns only `UNIT_NPC_FLAGS` field-index hits. The
  scalar sibling is at `spell_math.rs:556 aura_mechanic_immune` / `:573 spell_mechanic_immune`.
- Reachability: **1** carrier, Blue Dragon Immunity (PT) 18747, 0 held, no trainer/item/creature
  row. Genuinely last-ranked — but a faithful port still owes the arm.
- Fix lands in: **`spell_math.rs` alone**, as a mask branch inside `aura_mechanic_immune`.
  Parallel-safe; bundle with F29.

### F33 — aura 73 `SPELL_AURA_MOD_POWER_COST_SCHOOL` — open — **no `world.rs`**
- C++: `SpellAuras.cpp:4208 Aura::HandleModPowerCost` — a flat per-school field:
  `ApplyModInt32Value(UNIT_FIELD_POWER_COST_MODIFIER + i, m_modifier.m_amount, apply)` for every
  school bit in the misc mask; consumed by `Spell::CalculatePowerCost`.
- Rust: `crates/world-core/src/spells.rs:2143 power_cost(player, spell)` computes
  `spell.mana_cost + percent` and **reads no auras at all** — its signature does not even take the
  aura book. Its only live caller is `crates/world-core/src/world/cast_state.rs:569`.
- Reachability: 20 carriers, 0 held on any character. The Focus lines (Nature/Fire/Frost/Holy Focus
  5816-5929, `spelllevel = 1`) are item random-suffix auras; Burst of Knowledge 15646 and Insight
  18820 each sit on 1 item; Reduced Frost Cost 20376. Real but rare gear.
- Fix lands in: **`crates/world-core/src/spells.rs` + `crates/world-core/src/world/cast_state.rs`**.
  Parallel-safe against `world.rs`.

### F40 — aura 72 `SPELL_AURA_MOD_POWER_COST_SCHOOL_PCT` — open — **no `world.rs`**
- C++: `SpellAuras.cpp:4190 Aura::HandleModPowerCostPCT` — the percent sibling,
  `ApplyModSignedFloatValue(UNIT_FIELD_POWER_COST_MULTIPLIER + i, amount/100, apply)`. Order matters
  in `CalculatePowerCost`: the flat modifier (aura 73) is added *before* the multiplier is applied.
- Rust: same site as F33, same total absence.
- Reachability: 5 carriers, 0 held. **Lucifron's Curse (19703)** is a live Molten Core mechanic
  (+100% spell cost); Spirit of Redemption 27792, Mana Reduction 3% 27514, Shadow Cost Reduction
  23553, Nature Aligned 23734.
- Fix lands in: same two files as F33. **Do F33 and F40 as one change** — they share
  `CalculatePowerCost`'s ordering and would otherwise conflict.

### F36 / F41 / F34 / F56 / F50 — the speed family — open — all in `world.rs`
All five funnel into one function, `MapState::run_speed_rate` at
`crates/world-core/src/world.rs:57150`, which folds exactly three kinds:
`auras::AURA_MOD_DECREASE_SPEED` (33, min), `auras::AURA_MOD_INCREASE_SPEED` (31, max) and
`auras::AURA_MOD_INCREASE_MOUNTED_SPEED` (32, max, selected by mount state).

- **F36 (172 `MOD_MOUNTED_SPEED_NOT_STACK`)** — C++ `SpellAuras.cpp:2889 HandleAuraModIncreaseMountedSpeed`
  → `UpdateSpeed(MOVE_RUN, true)`; folded in `UpdateSpeed` as a **non-stacking max** alongside 32.
  3 carriers; **Pursuit of Justice 26022 held by 11 characters** (paladin talent), 26023,
  Mount Speed+++ DND 27882.
- **F41 (130 `MOD_MOUNTED_SPEED_ALWAYS`)** — same C++ handler; the "always" variant applies whether
  or not mounted. 4 carriers, 0 held: **Mithril Spurs 7215** (engineering boot enchant),
  Mount Speed 13587 (1 item), Minor Mount Speed 13927, Mount Speed+ DND 27879.
- **F34 (129 `MOD_SPEED_ALWAYS`)** — C++ `SpellAuras.cpp:2880 HandleAuraModIncreaseSpeed`; the
  ground "always" variant. 5 carriers, 0 held: Full Speed 1557 (1 creature_template_spells row +
  1 creature_template_addon aura), Gathering Speed 1834, Debilitating Charge 1906,
  True Fulfillment 2313, Feral Move Speed Increase 23218.
- **F56 (171 `MOD_SPEED_NOT_STACK`)** — same C++ handler. **0 carriers measured** — confirms the
  report. Pure fidelity work, ranks last.
- **F50 (191 `USE_NORMAL_MOVEMENT_SPEED`)** — C++ `SpellAuras.cpp:2920 HandleAuraModUseNormalSpeed`
  → `UpdateSpeed(MOVE_RUN)` **and** `UpdateSpeed(MOVE_SWIM)`; in `UpdateSpeed` it *forces* the base
  rate, overriding every boost. 3 carriers, 0 held: Sillithus Flag 29894/29895, "I can't drive 55"
  31565; no `gameobject_template` row references 29894, so the Silithyst objective is not in this
  dataset. Note this one also needs the swim path (see F19).

All five are a single `world.rs` edit and should be batched into one dispatch.

### F48 — aura 182 `MOD_RESISTANCE_OF_STAT_PERCENT` — open — **the report's reachability was wrong**
- C++: `SpellAuras.cpp:3570 Aura::HandleAuraModResistenceOfStatPercent` — a real apply/remove that
  only calls `UpdateArmor()`; the maths lives in `Player::UpdateArmor`
  (`Entities/StatSystem.cpp:141`): for each such aura whose misc covers `SPELL_SCHOOL_MASK_NORMAL`,
  `dynamic += GetStat(STAT_INTELLECT) * (m_amount * 0.01f)` folded into `UNIT_MOD_ARMOR[TOTAL_VALUE]`.
  Non-armor schools are explicitly unsupported upstream and log an error — **the port should match
  that**, i.e. handle the normal-school mask only.
- Rust: unreferenced. The armor chain is `crates/world-core/src/world/spell_math.rs:361 armor_value`
  (`base`, `base_pct`, `agility*2`, `resistance_pool`, `total_pct`), assembled in
  `crates/world-core/src/world.rs:59161 victim_armor` (call at `:59221`) and mirrored for the
  update-block at `crates/world-core/src/world/aura_state.rs:806`.
- Reachability: 1 carrier, **Arcane Resilience (28574) held by 14 characters**. The report claimed
  "0 reachable of 1" — that is **refuted by measurement**; the finding itself stands.
- Fix lands in: `spell_math.rs` (a new `dynamic` term) **+ `world.rs:59161`** (it must pass
  intellect) + `aura_state.rs:806`. Needs `world.rs`.

### F49 — aura 83 `SPELL_AURA_MOD_BASE_RESISTANCE` — open
- C++: `SpellAuras.cpp:3411 Aura::HandleModBaseResistance` — per school bit in the misc mask,
  `HandleStatModifier(UNIT_MOD_RESISTANCE_START + i, BASE_VALUE, amount, apply)`. This is the
  **`BASE_VALUE` slot**, so unlike aura 22 it *is* scaled by aura 142's `BASE_PCT`.
- Rust: the four-slot chain is fully modelled — `spell_math.rs:325 resistance_chain(base, base_pct,
  total_value, total_pct)` with `base_pct` = aura 142 (`:309`), `total_value` = aura 22, `total_pct`
  = aura 101 (`world/aura_state.rs:716` folds 22/101/142). But `base` is always the gear/template
  value; no aura contributes to it. The report's "22, 101 and 143" is a typo for 142.
- Reachability: 12 carriers, **0 reachable** — confirmed. Toughness 819/4527-4533 is only reachable
  via 1163 "Toughness" (0 chars, 0 trainer, 0 item); Demonic Ally 21740/21921 and Nature's Ally
  21925/21927 only via 21926 (0 everywhere).
- Fix lands in: `spell_math.rs` (a `base_resistance_flat` helper) **+ `world.rs:59161 victim_armor`
  / `world.rs:28465 victim_resistance`** + `aura_state.rs:806`. Needs `world.rs`. **Bundle with F48**
  — same three call sites, same chain.

### F55 — aura 167 `MOD_RANGED_ATTACK_POWER_PCT` — open — 0 carriers
- C++: `SpellAuras.cpp:4012 Aura::HandleAuraModRangedAttackPowerPercent` — early-returns for
  `CLASSMASK_WAND_USERS`, then `HandleStatModifier(UNIT_MOD_ATTACK_POWER_RANGED, TOTAL_PCT, amount, apply)`.
- Rust: `crates/world-core/src/update/player_create.rs:260 ranged_attack_power` is a pure class
  formula with no percent slot; the runtime total is `world.rs:59013 total_ranged_attack_power`,
  which folds the flat aura 124 and the situational 127/131 (`spell_math.rs:761`, `:779`) but no
  `TOTAL_PCT`.
- Reachability: **0 carriers measured** in `vanilla.spell_template` across all three aura slots —
  the report is correct. Faithful-port fidelity only.
- Fix lands in: `world.rs:59013`. Ranks last.

### F51 — aura 183 `MOD_CRITICAL_THREAT` — open — **no `world.rs`**
- C++: `HandleNoImmediateEffect` — behaviour at the point of use,
  `ThreatCalcHelper::CalcThreat` (`src/game/Combat/ThreatManager.cpp`):
  `if (crit) threat *= hatedUnit->GetTotalAuraMultiplierByMiscMask(SPELL_AURA_MOD_CRITICAL_THREAT, schoolMask);`
- Rust: `crates/world-core/src/auras.rs:82` declares `pub const AURA_MOD_CRITICAL_THREAT: u32 = 183;`
  with the **correct** id and a 15-line doc comment arguing it is deliberately inert. The constant is
  never read on any path (`rg AURA_MOD_CRITICAL_THREAT crates/` → the declaration only). The threat
  generation path is `crates/world-core/src/world/threat_state.rs:225`.
- Reachability: 2 carriers, 0 held: zzOLDArcane Subtlety 12593 (deprecated), Plagueheart 28746 (TBC).
  The argument in the doc comment is almost certainly *right* — but per the triage contract a
  self-authored code comment is not a recorded decision, and neither `M4I_AUDIT.md`'s "Intentional
  divergences" nor any `UPSTREAM_SYNC.md` "Missing — owners" cell mentions it. **Recommendation to a
  human: this is the one finding in the batch worth formally ACKing** — add a row to
  `M4I_AUDIT.md`'s "Intentional divergences" and it can be closed without code. Until then it stays
  `open`.
- Fix (if ported anyway) lands in: **`crates/world-core/src/world/threat_state.rs`** — parallel-safe.

---

## Batches

Grouped by the Rust file a fix mutates, because `crates/world-core/src/world.rs` admits only one
editor at a time. Batches A-C are mutually disjoint from `world.rs` and from each other, so they can
run **fully in parallel** with the `world.rs` train (D/E/F). Order within the `world.rs` train is
cheapest-and-most-reachable first.

### Batch A — `world/spell_math.rs` only (parallel-safe) — F29, F52
The immunity file already hosts the two sibling arms (aura 38 `aura_state_immune`, aura 77
`aura_mechanic_immune`); both findings add a third and a mask branch next to them, inside
`effect_immune_mask` (`spell_math.rs:851`). No other file changes. Cheapest batch in the set.
**Reachability: 11 + 1 carriers, 0 held** — low priority by reach, but near-zero cost and zero
contention, so it is the ideal parallel filler.

### Batch B — `spells.rs` + `world/cast_state.rs` (parallel-safe) — F33, F40
One change: give `spells::power_cost` (`spells.rs:2143`) access to the caster's auras and fold the
flat aura-73 modifier then the aura-72 multiplier, in that order (upstream `CalculatePowerCost`);
update the single live caller at `cast_state.rs:569` and the three unit tests at `spells.rs:4358/4375/4393`.
Must be one dispatch, not two — the two auras compose.
**Reachability: 25 carriers, 0 held** (item suffixes + Lucifron's Curse).

### Batch C — `environment.rs` + `world/aura_state.rs` (parallel-safe) — F17, F45
Add `EnvironmentState::set_breathing_multiplier` and drive it from the aura apply/remove hook:
aura 82 forces `0.0` (unlimited), aura 155 sets `GetTotalAuraMultiplier`, and aura 82's *removal*
falls back to the aura-155 total (upstream `HandleWaterBreathing`'s else-branch). The consuming
guards at `environment.rs:322/353/425` already exist, so this is a writer-only change.
**Reachability: highest in the whole triage — Underwater Breathing (5227) is held by 2724
characters, Unending Breath (5697) by 224, Water Breathing (131) by 135.** If only one batch runs
today, run this one.

### Batch D — `world.rs` train, pass 1: the flag/vis-flag auras — F18, F44, F47, F43, F35, F30, F42
All seven are arms of the single dispatch `MapState::aura_side_effects` (`world.rs:55577`), each a
`SetFlag`/`RemoveFlag` pair upstream, each with the emitter already present in the port:
- F18 → `UNIT_DYNAMIC_FLAGS` bit `0x0002`, via the existing `broadcast_dynamic_flags`
- F44 → `vis_flags` bit `0x04`, next to the existing creep-bit arm at `world.rs:55583`
- F47 → `PLAYER_FIELD_BYTES` byte 0 bit `0x02`, via `update/misc_updates.rs:168`
- F43 → `UNIT_FIELD_FLAGS` bit `0x08000000`, via the `refresh_cc_state` write path
- F35 → `UNIT_FIELD_FLAGS` bit `0x00010000` + `combat_stop` on apply
- F30 → the existing `creature_set_water_walk` (`world.rs:34071`) / `SMSG_MOVE_WATER_WALK`
- F42 → `vis_flags` bit `0x01` + deriving `PLAYER_FLAGS_GHOST` from the aura (`resurrect_ops.rs`)

Do F30 and F42 in the same pass: upstream's ghost handler toggles water-walk gated on
`!HasAuraType(SPELL_AURA_WATER_WALK)`, so splitting them produces a wrong intermediate.
**Reachability: 335 + 253 + 241 + 221 + 215 + 190 + 115 + 66 characters across the seven.** Highest
combined reach of any `world.rs` batch — run it first in the train.

### Batch E — `world.rs` train, pass 2: `run_speed_rate` — F36, F41, F34, F56, F50, F19
One function, `world.rs:57150`. Add the two mounted variants (172, 130) to the mounted max, the two
ground variants (129, 171) to the ground max, the 191 force-to-base override, and a swim-speed
sibling (58) with its `live_speeds` (`world.rs:57329`) and `SMSG_FORCE_SWIM_SPEED_CHANGE` emitter.
Six findings, one rewrite — splitting them would mean six conflicting edits to the same 40 lines.
**Reachability: 11 held (Pursuit of Justice) + the Ghost 8326 swim term that every corpse run uses.**

### Batch F — `world.rs` train, pass 3: the maths — F7, F21, F31, F26, F46, F48, F49, F55
The residue, each touching a distinct part of `world.rs`; order within the pass:
1. **F7** (proc walk, `world.rs:36678` + `auras.rs:741`) — 47 carriers, Blessing of Sanctuary and
   Holy Shield held by ~240 character-rows combined. Biggest single behavioural gap left.
2. **F21** (`auras.rs:814 absorb` + the mana debit) — Mana Shield held by 415 character-rows.
3. **F31** (`combat_math.rs:390` signature + `world.rs:59766`) — Safe Fall 226, Feline Grace 62.
4. **F26** (`world.rs:55577`/`:56361` + `cast_state.rs:610`) — best done as a shared
   `is_pacified`/`is_silenced` predicate so 25|60 and 27|60 are folded once.
5. **F46** (magnet target selection in the cast pipeline) — Grounding Totem held by 113.
6. **F48 + F49** together (`spell_math.rs` + `world.rs:59161`/`:28465` + `aura_state.rs:806`) —
   same resistance chain, same three call sites. F48 has 14 holders, F49 zero.
7. **F55** (`world.rs:59013`) — 0 carriers, fidelity only, last.

### Batch G — `world/threat_state.rs` (parallel-safe) — F51
0 carriers reachable. Either port the crit-threat multiplier into `threat_state.rs:225`, or — the
better use of a human's time — record the divergence in `docs/porting/M4I_AUDIT.md`'s "Intentional
divergences" section, which would let it close as `ack` without code. Ranks last either way.

### Suggested order
1. **C** (breathing) — parallel, highest measured reach in the batch
2. **D** (world.rs flag pass) — starts the `world.rs` train
3. **A** and **B** — parallel, cheap, zero contention; run alongside D
4. **E** (world.rs speed pass)
5. **F** (world.rs maths pass, internal order as listed)
6. **G** — or a doc decision instead

---

```
DISPATCH_COVERAGE_AURAS#F7	open	world.rs:36678 proc walk + auras.rs:741 proc_trigger_auras filter only kind 42; aura 15 DAMAGE_SHIELD is ported at world.rs:36654 but no arm reads 43. 47 carriers measured; held: Blessing of Sanctuary 20911-14 = 56/53/39/26 chars, GBoS 25899 = 27, Holy Shield 20925/27/28 = 42/39/26. Remaining scope: HandleNoImmediateEffect (Unit::ProcDamageAndSpellFor) holder-side flat-damage proc + its school. Lands in world.rs + auras.rs.	Report's example 8788 Lightning Shield is held by 0 chars; the real player carriers are Paladin BoS/Holy Shield. Batch F item 1.
DISPATCH_COVERAGE_AURAS#F17	open	environment.rs:293 breathing_multiplier has no writer anywhere in the workspace (rg -> 5 hits, all reads/init in environment.rs). C++ SpellAuras.cpp:1688 HandleWaterBreathing sets the multiplier to 0 and on remove falls back to the aura-155 total. 14 carriers; held: Unending Breath 5697 = 224 chars, Water Breathing 131 = 135. Remaining scope: the setter + the aura apply/remove hook.	Fixable WITHOUT world.rs (environment.rs + world/aura_state.rs). Pair with F45 - same field, and upstream's 82-remove reads 155. M4I_AUDIT's stale reason "no drowning yet" no longer holds: environment.rs models the Breath mirror timer.
DISPATCH_COVERAGE_AURAS#F18	open	PARTIAL. Ported: spells.rs:2788 const SPELL_AURA_MOD_STALKED = 68 (id correct) used at :2801 as a single-target tracking predicate. Missing: nothing writes UNIT_DYNFLAG_TRACK_UNIT (0x0002, SharedDefines.h:1478) - rg TRACK_UNIT crates/ = 0 hits; the only dynflag the dispatch writes is SPECIALINFO (world/math.rs:265). 7 carriers; held: Hunter's Mark 1130 = 335 chars, 14323 = 260, Mind Vision 2096 = 241.	Pure flag aura. Lands in world.rs:55577 aura_side_effects via the existing broadcast_dynamic_flags. M4I_AUDIT.md:107 lists it with a coding-status marker, NOT under Intentional divergences - not an ack. Batch D.
DISPATCH_COVERAGE_AURAS#F19	open	world.rs:57150 run_speed_rate folds only 33/31/32; world.rs:57329 live_speeds sets run only and takes swim from the update::PLAYER_SPEEDS constant. C++ SpellAuras.cpp:2898 HandleAuraModIncreaseSwimSpeed -> UpdateSpeed(MOVE_SWIM). 15 carriers; notable Ghost 8326 (the corpse-run aura the port applies at world.rs:876, "+25% run & swim"), Aquatic Form 5421, Master Angler 24347. Remaining scope: a swim-speed derivation + SMSG_FORCE_SWIM_SPEED_CHANGE.	Needs world.rs. Every corpse run is currently 25% slow in water. Batch E with the other speed auras - one function rewrite.
DISPATCH_COVERAGE_AURAS#F21	open	auras.rs:814 AuraBook::absorb hard-codes const SCHOOL_ABSORB = 69 and skips every other kind; rg MANA_SHIELD crates/world-core/src = 0 hits. C++ SpellAuras.cpp:5063 HandleManaShield folds SpellBaseDamageBonusDone*0.5 into m_amount at apply (mage family flag 0x8000); the soak is paid from MANA in CalculateDamageAbsorbAndResist. 10 carriers; held: Mana Shield 1463 = 202 chars, 8494 = 173, 10193 = 40. Remaining scope: the second pool kind + the mana debit + the apply-time spelldamage benefit.	Needs world.rs (mana debit) + auras.rs. Batch F item 2.
DISPATCH_COVERAGE_AURAS#F26	open	Every CC gate keys on 25/27 separately, none on 60: world.rs:55575-55576 (aura_side_effects arms), world.rs:56381/56384 (refresh_cc_state flag composition), world/cast_state.rs:610/615 (cast gates), world.rs:22073 (melee gate). C++ SpellAuras.cpp:4390 HandleAuraModPacifyAndSilence just calls both halves. 13 carriers, 0 held by any character; reachable content is NPC/raid: Web Wrap 28618-21 (Maexxna), Gift of Stone 16470, The Black Sleep 17446, Left for Dead 8359.	Report's example "851 Polymorph: Sheep" is misleading - 851 is an NPC sheep, not player Polymorph (118), 0 chars. Cheapest shape: shared is_pacified/is_silenced predicates OR-ing 25|60 and 27|60. Needs world.rs + cast_state.rs. Batch F item 4.
DISPATCH_COVERAGE_AURAS#F29	open	spell_math.rs:851 effect_immune_mask implements only the aura-77 mechanic arm (:558) and the aura-38 state arm; there is no effect-id arm and no "= 37" aura constant in the workspace (ai.rs:205 immunity::EFFECT is the DB creature_immunities path, unrelated). C++ SpellAuras.cpp:2962 HandleAuraModEffectImmunity = ApplySpellImmune(IMMUNITY_EFFECT, misc=SpellEffects id) + the positive-apply invulnerability-buff purge. 11 carriers measured (report said 13), 0 held: WSG flags 23333/23335, Silithyst 29519, Immune Effect: Taunt 20027/26602, Veil of Darkness 28350.	FIXABLE WITHOUT world.rs - crates/world-core/src/world/spell_math.rs alone. Batch A. 26602 also carries aura 38 which IS ported, so the 37 half is the residual.
DISPATCH_COVERAGE_AURAS#F30	open	Aura 104 appears only in the shapeshift purge list - world.rs:56222 const AURA_WATER_WALK = 104 inside purge_shapeshift_movement_auras, naming spells to REMOVE. The two real emitters are the GM command (world/gm_state.rs:47 gm_set_water_walk) and a summon script (world.rs:5706). No aura application reaches either. C++ SpellAuras.cpp:1661 HandleAuraWaterWalk -> SetWaterWalk(apply), Real-gated. 6 carriers; held: Levitate 1706 = 190 chars, Water Walking 546 = 115, 11319 on 1 item, Hallow's End Candy 24927.	Needs world.rs:55577 aura_side_effects; the emitters (world.rs:34071 creature_set_water_walk, SMSG_MOVE_WATER_WALK) already exist. Do WITH F42 - upstream's ghost handler toggles water-walk gated on !HasAuraType(SPELL_AURA_WATER_WALK). Batch D.
DISPATCH_COVERAGE_AURAS#F31	open	world.rs:59766 handle_fall reads only aura 105 FEATHER_FALL and 106 HOVER, then calls fall_damage(z_diff, max_health, rate); world.rs:59771 admits it in line. C++ Aura::HandleAuraSafeFall (SpellAuras.cpp:5649) is an empty no-op - behaviour is at Player::HandleFall (Player.cpp:19751): safe_fall = GetTotalAuraModifier(144); damageperc = 0.018*(z_diff - safe_fall) - 0.2426. 5 carriers; held: Safe Fall 1860 = 226 chars (rogue talent), Feline Grace 20719 = 62. Remaining scope: a safe_fall parameter on fall_damage + the read.	BUG-FOR-BUG DETAIL: the z_diff >= 14.57 entry gate uses the RAW z_diff; only damageperc subtracts safe_fall. The 14.57 floor currently lives INSIDE combat_math.rs:390-392, so pre-subtracting at the call site would be wrong - the helper needs the extra parameter. Needs world.rs + combat_math.rs. Batch F item 3.
DISPATCH_COVERAGE_AURAS#F33	open	spells.rs:2143 power_cost(player, spell) returns spell.mana_cost + percent and reads NO auras - its signature does not even take the aura book; only live caller is world/cast_state.rs:569. C++ SpellAuras.cpp:4208 HandleModPowerCost = ApplyModInt32Value(UNIT_FIELD_POWER_COST_MODIFIER + i, amount, apply) per school bit, consumed by Spell::CalculatePowerCost. 20 carriers, 0 held: the Focus lines 5816-5929 are item random-suffix auras, Burst of Knowledge 15646 and Insight 18820 sit on 1 item each, Reduced Frost Cost 20376.	FIXABLE WITHOUT world.rs - spells.rs + world/cast_state.rs. MUST ship with F40 in one dispatch: the flat modifier is added BEFORE the F40 multiplier in CalculatePowerCost. Batch B.
DISPATCH_COVERAGE_AURAS#F34	open	world.rs:57150 run_speed_rate folds only 33/31/32. C++ SpellAuras.cpp:2880 HandleAuraModIncreaseSpeed -> UpdateSpeed(MOVE_RUN, true); 129 is the ground "always" variant that ignores the mounted/unmounted split. 5 carriers, 0 held by any character: Full Speed 1557 (1 creature_template_spells row + 1 creature_template_addon aura), Gathering Speed 1834, Debilitating Charge 1906, True Fulfillment 2313, Feral Move Speed Increase 23218.	Needs world.rs. Batch E - one rewrite of run_speed_rate covers F34/F36/F41/F50/F56/F19; splitting means six conflicting edits to the same 40 lines.
DISPATCH_COVERAGE_AURAS#F35	open	No reference to the aura anywhere; UNIT_FLAG_UNTARGETABLE (0x00010000, Unit.h:482) appears at world.rs:26599 and world.rs:45573 only inside unrelated static flag masks, never aura-driven. C++ SpellAuras.cpp:4454 HandleModUnattackable = CombatStop() on Real+Apply, then ApplyModFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNTARGETABLE). 3 carriers; Divine Intervention 19753 is triggered by talent spell 19752 held by 66 characters; Phase Shift 4511 via 4630/20329 (warlock Imp); Spirit of Redemption 27792 - and the port already models the SoR form (auras.rs AURA_SPIRIT_OF_REDEMPTION), so its untargetability is a live gap in ported content.	Needs world.rs:55577 aura_side_effects. Batch D.
DISPATCH_COVERAGE_AURAS#F36	open	world.rs:57150 run_speed_rate folds only auras::AURA_MOD_INCREASE_MOUNTED_SPEED (32); 172 is absent. C++ SpellAuras.cpp:2889 HandleAuraModIncreaseMountedSpeed -> UpdateSpeed(MOVE_RUN, true), folded as a non-stacking max alongside 32. 3 carriers; Pursuit of Justice 26022 held by 11 characters (paladin talent), 26023, Mount Speed+++ DND 27882.	Needs world.rs. Highest-reach member of Batch E.
DISPATCH_COVERAGE_AURAS#F40	open	Same site as F33: spells.rs:2143 power_cost applies no aura; caller world/cast_state.rs:569. C++ SpellAuras.cpp:4190 HandleModPowerCostPCT = ApplyModSignedFloatValue(UNIT_FIELD_POWER_COST_MULTIPLIER + i, amount/100, apply) per school bit. 5 carriers, 0 held: Lucifron's Curse 19703 (a live Molten Core mechanic), Spirit of Redemption 27792, Mana Reduction 3% 27514, Shadow Cost Reduction 23553, Nature Aligned 23734.	FIXABLE WITHOUT world.rs. Ship as ONE change with F33 - CalculatePowerCost adds the flat 73 modifier then applies the 72 multiplier, so they compose and cannot be split. Batch B.
DISPATCH_COVERAGE_AURAS#F41	open	world.rs:57150 run_speed_rate reads only 32. C++ SpellAuras.cpp:2889 HandleAuraModIncreaseMountedSpeed; 130 is the "always" variant applying whether or not mounted. 4 carriers, 0 held: Mithril Spurs 7215 (engineering boot enchant), Mount Speed 13587 (on 1 item), Minor Mount Speed 13927, Mount Speed+ DND 27879.	Needs world.rs. Batch E.
DISPATCH_COVERAGE_AURAS#F42	open	PARTIAL. Ported: world/resurrect_ops.rs:127 sets player.player_flags |= PLAYER_FLAGS_GHOST on repop; :222/:368/:609/:659 and world/battlegrounds.rs:867 clear it. Missing: the flag is set by the repop/resurrect paths directly, never derived from aura 95, so an aura-95 application from any other source is a no-op; and neither UNIT_VIS_FLAG_GHOST (vis_flags 0x01, Unit.h:123) nor the water-walk toggle is wired - rg VIS_FLAG_GHOST crates/ = 0 hits. C++ SpellAuras.cpp:4396 HandleAuraGhost does all three. 3 carriers: Ghost 8326 (applied by the port at world.rs:876, i.e. every dead player), Ghost 9036, Into the Rift 10454.	Needs world.rs:55577 + resurrect_ops.rs. Do WITH F30 (the water-walk arm is gated on !HasAuraType(SPELL_AURA_WATER_WALK)) and note 8326 also carries aura 58 (F19). Batch D.
DISPATCH_COVERAGE_AURAS#F43	open	Unreferenced - rg AURAS_VISIBLE crates/ = 0 hits. C++ SpellAuras.cpp:3383 HandleAurasVisible = ApplyModFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_AURAS_VISIBLE, apply), value 0x08000000 (Unit.h:492, "magic detect"). Pure flag. 2 carriers; Detect Magic 2855 held by 215 characters (mage, level 16), Silenced 1852.	Needs world.rs:55577 aura_side_effects; the UNIT_FIELD_FLAGS write path already exists in refresh_cc_state (world.rs:56361). Batch D.
DISPATCH_COVERAGE_AURAS#F44	open	Unreferenced. C++ SpellAuras.cpp:4374 HandleAuraUntrackable = SetVisFlags(UNIT_VIS_FLAG_UNTRACKABLE) / RemoveVisFlags, value 0x04 (Unit.h:125). Pure flag. The field EXISTS - entities.rs:250 Player.vis_flags (UNIT_FIELD_BYTES_1 byte 3), emitted in the create block at update/player_create.rs:554-559, and the sibling creep bit 0x02 is already aura-driven at world.rs:55583. Nothing sets 0x04. 2 carriers; Aspect of the Beast 13161 held by 221 characters (hunter, level 30), Untrackable 28559.	Two-line sibling of the existing creep-bit arm in world.rs:55577. Batch D - cheapest item in that batch.
DISPATCH_COVERAGE_AURAS#F45	open	Same site as F17: environment.rs:293 breathing_multiplier is a private field with no setter and no writer anywhere. C++ SpellAuras.cpp:1701 HandleModWaterBreathing = Player::SetWaterBreathingIntervalMultiplier(GetTotalAuraMultiplier(155)). 2 carriers; Underwater Breathing 5227 held by 2724 characters - the Night Elf racial passive, the single most-held spell in this entire triage. Test Mod Water Breathing 20624.	FIXABLE WITHOUT world.rs (environment.rs + world/aura_state.rs). HIGHEST measured reachability in the batch - run Batch C first. M4I_AUDIT.md:117 lists it with the status marker "no drowning yet", which is now STALE (environment.rs models the Breath mirror timer) and is in the coverage table, not under Intentional divergences - not an ack.
DISPATCH_COVERAGE_AURAS#F46	open	No magnet selection exists - rg -i magnet crates/world-core/src = 0 hits. C++ is HandleNoImmediateEffect, so behaviour lives at the point of use in Unit::SelectMagnetTarget (redirects a single-target spell onto the holder and spends a charge). 1 carrier, Grounding Totem Effect 8178, applied by passive 8179 on creature_template 5925 "Grounding Totem", summoned by Grounding Totem 8177 which is held by 113 characters (shaman, level 30).	Report's "1 reachable of 1" reads low-priority but this is a commonly-slotted shaman PvP cooldown. Needs world.rs (single-target acquisition in the cast pipeline). Batch F item 5.
DISPATCH_COVERAGE_AURAS#F47	open	Unreferenced. C++ SpellAuras.cpp:2174 HandleAuraTrackStealthed = ApplyModByteFlag(PLAYER_FIELD_BYTES, 0, PLAYER_FIELD_BYTE_TRACK_STEALTHED, apply), bit 0x02 (Player.h:393), player-only. Pure flag. The wire path exists - update/misc_updates.rs:168 already composes the whole PLAYER_FIELD_BYTES word from live state. 1 carrier, Track Hidden 19885 held by 253 characters (rogue, level 24).	Needs world.rs:55577 aura_side_effects + a re-emit through misc_updates.rs. Batch D.
DISPATCH_COVERAGE_AURAS#F48	open	Unreferenced. C++ SpellAuras.cpp:3570 HandleAuraModResistenceOfStatPercent only calls UpdateArmor(); the maths is Player::UpdateArmor (StatSystem.cpp:141): dynamic += GetStat(STAT_INTELLECT) * (m_amount * 0.01f) folded into UNIT_MOD_ARMOR[TOTAL_VALUE], normal-school mask only (upstream logs an error for other schools - the port should match). Rust chain: spell_math.rs:361 armor_value, assembled at world.rs:59161 victim_armor (:59221) and world/aura_state.rs:806. REACHABILITY CORRECTION: Arcane Resilience 28574 is held by 14 characters, not 0 as the report claimed.	The report's "0 reachable" claim is refuted by measurement; the finding itself stands. Needs world.rs (victim_armor must pass intellect) + spell_math.rs + aura_state.rs. Bundle with F49 - same chain, same three call sites. Batch F item 6.
DISPATCH_COVERAGE_AURAS#F49	open	The four-slot chain is modelled but nothing feeds BASE_VALUE from an aura: spell_math.rs:325 resistance_chain(base, base_pct, total_value, total_pct) with base_pct = aura 142 (:309), total_value = aura 22, total_pct = aura 101; world/aura_state.rs:716 folds 22/101/142 only. C++ SpellAuras.cpp:3411 HandleModBaseResistance = HandleStatModifier(UNIT_MOD_RESISTANCE_START+i, BASE_VALUE, amount, apply) per school bit - the BASE_VALUE slot, so unlike aura 22 it IS scaled by aura 142. 12 carriers, 0 reachable confirmed: Toughness 819/4527-4533 only via 1163 (0 chars/trainer/item), Demonic/Nature's Ally only via 21926 (0 everywhere).	Report says "22, 101 and 143" - 143 is a typo for 142. Needs world.rs (victim_armor :59161, victim_resistance :28465) + spell_math.rs + aura_state.rs:806. Bundle with F48. Batch F item 6.
DISPATCH_COVERAGE_AURAS#F50	open	Unreferenced; world.rs:57150 run_speed_rate has no force-to-base override. C++ SpellAuras.cpp:2920 HandleAuraModUseNormalSpeed -> UpdateSpeed(MOVE_RUN) AND UpdateSpeed(MOVE_SWIM), where it forces the base rate over every boost. 3 carriers, 0 held: Sillithus Flag 29894/29895, "I can't drive 55" 31565; no gameobject_template row references 29894, so the Silithyst objective is absent from this dataset.	Needs world.rs, and also the swim path (see F19). Batch E.
DISPATCH_COVERAGE_AURAS#F51	open	auras.rs:82 declares pub const AURA_MOD_CRITICAL_THREAT: u32 = 183 with the CORRECT id and a 15-line doc comment arguing it is deliberately inert - but the constant is never read on any path (rg AURA_MOD_CRITICAL_THREAT crates/ returns the declaration only). C++ is HandleNoImmediateEffect; behaviour is at ThreatCalcHelper::CalcThreat: if (crit) threat *= GetTotalAuraMultiplierByMiscMask(183, schoolMask). Port's threat generation is world/threat_state.rs:225. 2 carriers, 0 held: zzOLDArcane Subtlety 12593 (deprecated), Plagueheart 28746 (TBC).	The doc comment's argument is almost certainly correct, but a self-authored code comment is not a recorded decision - neither M4I_AUDIT.md's Intentional divergences section nor any UPSTREAM_SYNC.md "Missing - owners" cell mentions it. RECOMMENDATION FOR A HUMAN: this is the one finding here worth formally ACKing via a row in M4I_AUDIT.md. If ported instead, it lands in world/threat_state.rs - parallel-safe, no world.rs. Batch G.
DISPATCH_COVERAGE_AURAS#F52	open	rg "\b147\b" crates/world-core/src returns only UNIT_NPC_FLAGS field-index hits - the aura is unreferenced. The scalar sibling IS ported at spell_math.rs:556 aura_mechanic_immune / :573 spell_mechanic_immune (aura 77). C++ SpellAuras.cpp:2951 HandleModMechanicImmunityMask does only the IMMUNITY_PURGES_EFFECT purge and ends with "check implemented in Unit::IsImmuneToSpell and Unit::IsImmuneToSpellEffect" - it is the BITMASK form of aura 77. 1 carrier, Blue Dragon Immunity (PT) 18747, 0 held, no trainer/item/creature row.	FIXABLE WITHOUT world.rs - a mask branch inside spell_math.rs:556. Lowest reachability in the batch but near-zero cost; bundle with F29 as Batch A.
DISPATCH_COVERAGE_AURAS#F54	fixed	auras.rs:117 pub const AURA_MOD_DETECTED_RANGE: u32 = 152 (matches SpellAuraDefines.h:287), read on the live aggro path at world.rs:21606 inside MapState::acquire_targets' AggroScanFacts hoist: self.sim.aura.book.modifier_total(player, auras::AURA_MOD_DETECTED_RANGE, 0) - upstream Creature::GetAttackDistance's += GetTotalAuraModifier(SPELL_AURA_MOD_DETECTED_RANGE). Pinned by the regression test auras.rs:1284 aura_constants_match_the_upstream_enum_ids, which asserts == 152 AND != 135 with the comment "135 is MOD_HEALING_DONE - reading it here adds +healing to the aggro radius". 0 carriers measured in vanilla.spell_template.	The reported defect was the mis-numbered constant (135 = MOD_HEALING_DONE), which made the aggro scan add the player's +healing to the creature aggro radius. Both the number and the test are in place at HEAD.
DISPATCH_COVERAGE_AURAS#F55	open	update/player_create.rs:260 ranged_attack_power is a pure class formula with no percent slot; the runtime total world.rs:59013 total_ranged_attack_power folds the flat aura 124 and the situational 127 (spell_math.rs:761) / 131 (:779) but no TOTAL_PCT. C++ SpellAuras.cpp:4012 HandleAuraModRangedAttackPowerPercent early-returns for CLASSMASK_WAND_USERS then HandleStatModifier(UNIT_MOD_ATTACK_POWER_RANGED, TOTAL_PCT, amount, apply). 0 CARRIERS measured across effectapplyauraname1..3 - the report's zero is correct.	Needs world.rs:59013. Pure fidelity work, zero reach - ranks last within Batch F.
DISPATCH_COVERAGE_AURAS#F56	open	world.rs:57150 run_speed_rate folds only auras::AURA_MOD_INCREASE_SPEED (31) for the ground boost. C++ SpellAuras.cpp:2880 HandleAuraModIncreaseSpeed -> UpdateSpeed(MOVE_RUN, true); 171 is the non-stacking ground variant. 0 CARRIERS measured - the report's zero is correct.	Needs world.rs. Free to include in Batch E's single run_speed_rate rewrite; not worth a dispatch on its own.
```
