# Wire field-population parity audit

A specialized, looping audit for the blind spot the file-by-file `/parity-sweep` misses:
**descriptor (UpdateFields) population** — every `UNIT_FIELD_*` / `PLAYER_FIELD_*` / item / gameobject
slot a client reads. The generic sweep is file-local; these fields are set across many oracle
functions, so completeness and Set*Value **type** fall through the cracks. Server-to-server code
comparison also can't see int-vs-float encoding or "client divides by it → `#INF`" semantics — those
need a **live client field-dump** (`cd ../mangos-tools && cargo run -p probe -- dump --count N`).

Oracle baseline: `2137d9922` (CMaNGOS classic). Field index → the wow_world_messages `set_*` bit
(grep `helper/vanilla/update_mask/impls.rs` for `set_int(N`/`set_float(N`).

**Severity policy:** there is no "trivial" or "cosmetic" divergence. A faithful port sets every
field the oracle sets, with the right type and value. "The default client UI may not show it" is not
a reason to skip a fix — it is a real port gap until closed. The only legitimate non-fix outcomes are
(a) verified NON-bug (the oracle does not set it either — record the verification) or (b) a genuine
data-block (the value needs data we do not yet load — record exactly what data).

## Method (per unit)

1. Map the Rust builder (`crates/world-core/src/update.rs` fn, or `crates/wire`) to the oracle code
   that populates the same descriptor (Object.cpp `BuildCreateUpdateBlock*`, StatSystem.cpp,
   `Player::InitStatsForLevel`/`UpdateAllStats`/`Update*Percentage`/`UpdateAttackPowerAndDamage`,
   the `Set*Value` calls).
2. Enumerate EVERY field the oracle sets. For each: do we set it? Right `Set*Value` flavour
   (UInt32→`set_int` plain / Float→`set_int` of float bits via `float_field` or an `f32` setter /
   Byte→`set_bytes`)? Right value?
3. Record divergences below (field, severity, oracle ref, fix). Confirm type/INF bugs with a live
   `probe dump` when the harness is up.
4. Fix unambiguous bugs in `update.rs` / `crates/wire` ONLY (never `world.rs`/`auras.rs` — parallel
   work in flight). Keep `cargo check -p world-core` + `clippy --lib` green.

## Worklist

| unit | rust builder | oracle | status |
|---|---|---|---|
| player-create | `update::create_player` | BuildCreateUpdateBlockForPlayer + InitStatsForLevel + Update*Percentage + SetVisibleItemSlot | done (paperdoll/attack/stats/percentages/offhand/bytes/visible-items; F-pbytes-2 data-block) |
| stat-update | `update::stat_update` | UpdateStats stat/resist/AP | done (F-stat-1 fixed; rest parity) |
| weapon-stats | `update::weapon_stats_update` | UpdateAttackPowerAndDamage + CalculateMinMaxDamage | done (melee+ranged) |
| creature-create | `update::create_creature` | Creature.cpp field init | fixed (F-cre-1/F-cre-2; gender=F-cre-3 data-block) |
| vitals | `update::max_vitals_update`/`health_update`/`power_update` | UpdateMaxHealth/MaxPower/SetHealth/SetPower | fixed (F-vit-1/F-vit-2) |
| level-up | `update::level_up_update` + apply_level_up | Player::GiveLevel | done (F-lvl-1 fixed) |
| item-create | `update::item_block` + item_mask | Item::Create field init | done (F-item-2 fixed; F-item-1/3 data-block) |
| gameobject-create | `update::create_gameobject` + create_transport | GameObject::Create | done (F-go-1 fixed; rest parity) |
| honor/xp/coinage | honor_update/xp_update/coinage_update | the matching SetX | parity |

## Findings

### FIXED 2026-06-20 (player-create paperdoll; see [[paperdoll-stat-bugs-2026-06-20]])
- `UNIT_FIELD_BASEATTACKTIME`/`RANGEDATTACKTIME` — integer ms, was written as float-bits. (`b413e1dc`)
- `PLAYER_FIELD_POSSTAT0..4`/`NEGSTAT0..4` — never sent (no gear-contribution breakdown). (`5e28d3d7`)
- `PLAYER_FIELD_MOD_DAMAGE_DONE_PCT` school 0 — never sent → weapon Damage `#INF`. (`3f26cd19`)
- `PLAYER_CRIT/RANGED_CRIT/DODGE/PARRY/BLOCK_PERCENTAGE` — never sent → 0%. (`6a3a7809`)
- ranged AP/min/max/attacktime not recomputed on equip (only at login). (`c432708c`)

### FIXED 2026-06-20 (enabler `bfcd367d`)
- **F-open-1 (casters):** `PLAYER_FIELD_MOD_DAMAGE_DONE_PCT` schools 1-6 (idx 1216-1221) now patched
  to `1.0` in the create block. Was 0 → caster spell-damage tooltip `#INF`. (`bfcd367d`)
- **F-open-2 (dual-wielders):** off-hand swing time (idx 127) now patched (base 2000 / off-hand
  weapon delay) + off-hand damage range via the named setters when dual-wielding. Was 0 → off-hand
  DPS `#INF`. (`bfcd367d`)

ENABLER built: `wire::patch_values_block(block, &[(index, raw_u32)])` — merges arbitrary descriptor
slots the typed builder can't name into a serialized values block (round-trip tested). Reuse for any
future array/unnamed-field gaps the audit turns up.

### FIXED 2026-06-20 (`959687f7`)
- **F-vit-1:** `UNIT_FIELD_BASE_HEALTH` was sent as `max_health`; now `player.base_health` (the
  stamina-free class create-health). upstream: Player.cpp 2787 `SetCreateHealth`.
- **F-vit-2:** a druid's form-only rage (1000 raw) and energy (100) pools are now pre-sized at
  create, like `SetMaxPower` over every power; other classes have a single power so the rest stay 0.
  upstream: Player.cpp 2966.
- **F-cre-1:** `UNIT_FIELD_BYTES_0` (class + power type) now set via the `creature_extra_fields` raw
  lane (idx 36) — a creature's target power bar reads the right kind instead of always mana. upstream:
  Creature.cpp 354-394 + SetPowerType.
- **F-cre-2:** `UNIT_FIELD_BYTES_2` misc-flags byte now carries `UNIT_BYTE2_FLAG_AURAS` (0x10) so a
  creature's auras show as positive and are dispellable. upstream: Creature.cpp 526. (This is a
  create-block static byte, not the aura runtime — no overlap with the parallel aura work.)

### item-create (2026-06-20)
- **F-item-2 FIXED (`75a0ad24`):** temporary enchant (`ITEM_FIELD_ENCHANTMENT` slot 1, idx 25/26/27)
  was never sent — the typed builder only names slot 0 (permanent). Relog dropped a weapon's
  sharpening stone / poison / shaman buff from the item. Now patched via the raw lane (remaining
  duration from `expires_at`). upstream: Item::Create / SetEnchantment.
- **F-item-1 (data-block):** `ITEM_FIELD_CREATOR` (the "Crafted by …" line) is never set — `OwnedItem`
  does not load `item_instance.creatorGuid`. Named data-block: load the creator guid onto the item,
  then `set_item_creator`.
- **F-item-3 (verified for property items; data-block for suffix):** `ITEM_FIELD_PROPERTY_SEED` stays
  0. For random-PROPERTY items (positive id, which is all we model — `random_prop` is `u32`) the seed
  is unused, so 0 is correct. Random-SUFFIX items (negative id, seed-rolled values) are not modelled
  at all — a data-block (store a signed property id + seed) if suffix support is wanted.

### gameobject-create (2026-06-20)
- **F-go-1 FIXED (`582b5a0b`):** `GAMEOBJECT_LEVEL` was unset for `GAMEOBJECT_TYPE_TRANSPORT`
  (elevators/trams); oracle sets it to the stop pause (`transport.pause` = `data[0]`) so the client
  times the route pauses. Now set for that type only. upstream: GameObject::Create TYPE_TRANSPORT.
- The rest of `create_gameobject` is PARITY: dyn-flags type→sparkle mapping matches exactly
  (GENERIC/SPELL_FOCUS/GOOBER/CHEST → ACTIVATE|SPARKLE, QUESTGIVER → ACTIVATE; GameObject.cpp
  278-286), rotation 0-3 via the raw lane + facing, faction/flags/state/type-id/animprogress all set.
- VERIFIED NON-BUG: MO_TRANSPORT (`create_transport`, zeppelins/boats) omits `GAMEOBJECT_LEVEL` —
  Transports.cpp never sets it (only the TYPE_TRANSPORT path in GameObject::Create does).

### level-up (2026-06-20)
- PARITY for all visible/functional fields: `apply_level_up` sends `SMSG_LEVELUP_INFO` (the ding popup
  with health/power/5-stat diffs), `level_up_update` (level/xp/next-xp/health/maxhealth/active
  maxpower), `power_update`, then `refresh_aura_modifiers` (new stats + posstat/negstat + armor +
  resistances + AP + the combat percentages), `update_skills_for_level`, `update_free_talent_points`.
- **F-lvl-1 (divergence; fix is in world.rs — parallel-agent file):** `UNIT_FIELD_BASE_HEALTH` /
  `UNIT_FIELD_BASE_MANA` are not re-sent on level-up (they grow per level; the oracle's GiveLevel
  re-runs SetCreateHealth/Mana). Stale until relog. Invisible (the bar reads HEALTH/MAXHEALTH, both
  refreshed) but a real divergence. Fix: thread `base_health`/`base_mana` into `level_up_update` and
  set `UNIT_FIELD_BASE_HEALTH`/`BASE_MANA`. **FIXED (`3a169dd8`)** — world.rs was clear (parallel work
  committed), so `level_up_update` now takes `base_health`/`base_mana` and re-sends both.

### stat-update + honor/xp/coinage (2026-06-20)
- **F-stat-1 FIXED (`3a169dd8`):** `stat_update` re-sent melee AP but not `UNIT_FIELD_RANGED_ATTACK_POWER`,
  so a hunter's ranged AP went stale under an agility buff (gear changes already refresh it via
  `weapon_stats_update`). Now computed from effective agility + flat MOD_RANGED_ATTACK_POWER auras via
  the new `Self::total_ranged_attack_power`. The rest of `stat_update` (stats, posstat/negstat, armor,
  6 resistances, melee AP) is PARITY.
- PARITY: `xp_update` (PLAYER_XP only — next-level-xp changes only on ding, handled by level_up_update);
  `coinage_update` (PLAYER_FIELD_COINAGE); `honor_update` (session/this-week/yesterday/last-week
  kills+contribution, lifetime honorable/dishonorable, PLAYER_BYTES_3 rank, PLAYER_FIELD_BYTES2 rank
  bar — all set).

## FINAL SUMMARY (2026-06-20)
All worklist units swept. **15 descriptor-field bugs fixed** across the player/creature/item/gameobject
create blocks and the runtime update paths:
attack-time int-encoding, POSSTAT/NEGSTAT, MOD_DAMAGE_DONE_PCT (physical + 6 magic schools), the five
combat percentages, ranged-on-equip, off-hand swing/damage, base-health, druid form powers, creature
power-type + AURAS flag, item temp-enchant, gameobject transport LEVEL, visible-item random property,
level-up base-health/mana re-send, stat-change ranged AP. Built the reusable `wire::patch_values_block`
enabler for unnamed descriptor slots.
- VERIFIED NON-BUGS: player AURAS flag; MO_TRANSPORT LEVEL; item property-seed for property items;
  xp/coinage/honor field sets.
- DATA-BLOCKS (need data we don't load): item/visible-item CREATOR (`item_instance.creatorGuid`);
  random-SUFFIX items (signed property id + seed); creature gender byte (`CreatureModelInfo.dbc`).
- Live-verified on Fern (warrior): attack speed 2.00, gear stat breakdown (+45/+87 str), damage no
  longer #INF, crit/dodge/parry/block 4.2/4.2/5.0, block 5.0 with shield, ranged 4.55 + AP 141 with
  crossbow, offhand idx 127 and damage-pct schools awaiting a relog dump.

### player-create tail: PLAYER_BYTES + visible items (2026-06-20)
- **F-pbytes-1 FIXED (`44de1613`):** `PLAYER_VISIBLE_ITEM_*_PROPERTIES` random-property id was hard-0;
  now `item.random_prop`, so an inspecting player sees a worn item's "of the …" suffix. upstream:
  SetVisibleItemSlot.
- **F-pbytes-2 (data-block, = F-item-1):** visible-item CREATOR guid is 0 — the item's creator is not
  loaded. Same `item_instance.creatorGuid` data-block.
- PARITY: `PLAYER_BYTES` (skin/face/hair/hair-colour via set_player_features), `PLAYER_BYTES_2`
  (facial hair, bank bag slots, rest state), `PLAYER_BYTES_3` (gender+drunk low word, honor rank byte)
  all set and match. Visible-item entry + perm/temp enchants set. `item_suffix_factor` 0 = correct
  (random-suffix items unmodeled).

### VERIFIED NON-BUG
- Player `UNIT_BYTE2_FLAG_AURAS`: the oracle sets it only for pets/creatures, never players
  (grep: Pet.cpp 272/1189, Creature.cpp 526; absent in Player.cpp/Unit.cpp). `create_player`
  correctly omits `UNIT_FIELD_BYTES_2`.

### OPEN — genuine data-block
- **F-cre-3:** creature `UNIT_FIELD_BYTES_0` gender byte (2) stays 0 — the oracle reads it from
  `CreatureModelInfo` (per display id), which the live `Creature` does not load. Needs the
  `CreatureModelInfo.dbc` gender threaded onto the creature (affects sound/voice gender). Real
  data-loading work, not a wire gap.

## Worklist progress
- player-create: attack-time/AP/stats/percentages/posstat/dmg-pct/offhand/base-health/druid-powers
  all swept + fixed. Remaining: visible-item slots, PLAYER_BYTES appearance, honor (lower risk).
- creature-create: bytes_0/bytes_2 fixed; gender = F-cre-3 data-block.

### honor/xp/coinage unit (2026-06-20)
- xp_update (PLAYER_XP only) and coinage_update (PLAYER_FIELD_COINAGE only) — PARITY. XP-within-level
  and money are each a single SetX; next-level-xp is set on create/level-up, not on XP gain. Verified.
- honor_update — sets session/this-week/yesterday/last-week kills + contributions, lifetime HK/DK,
  PLAYER_BYTES_3 byte 3 = current rank, PLAYER_FIELD_BYTES2 byte 0 = RP bar. All match
  Player.cpp:UpdateHonor (6612/6614) and SetByteValue placements. **One gap:**
- **F-honor-1 FIXED (`a38b4af7`):** the oracle sets `PLAYER_FIELD_BYTES` byte 3 =
  `GetHonorHighestRankInfo().rank` (Player.cpp:6634) — the *highest* rank ever reached (distinct from
  the current rank, since weekly maintenance/dishonor can lower current below the peak). We never set
  it. Implemented: (1) `vanilla.character.highest_honor_rank` column (characters/0048) loaded/saved;
  (2) `HonorState.highest_rank` + `raise_highest()`/`highest_rank_info()`, raised (never lowered) in
  award(), set_player_honor (maintenance), and on login enter() to reconcile an offline char promoted
  while logged out; (3) a unified `PLAYER_FIELD_BYTES` composer — `player_field_bytes_update` +
  `combo_update` now carry the whole word (byte0 release flag, byte1 combo, byte3 highest rank) and a
  `send_combo_update` helper feeds the shared bytes at every combo site, so adding byte 3 no longer
  clobbers the release-timer/combo bytes (it also closes the pre-existing latent byte0/byte1 clobber).
  create_player sets the field in the owner-only block. byte1 (combo) confirmed correct per oracle
  (18180); profession points correctly use PLAYER_CHARACTER_POINTS2 (no F-prof-1 bug — initial
  suspicion was a misread).

## Constant-inparity sweep (2026-06-20)
Cross-cutting audit of every hand-typed magic-number constant against the oracle enums (not just
wire fields). Method: extract the oracle enum (SpellAuraDefines.h, SpellEffectDefines.h,
UpdateFields.h, Unit.h UnitFlags/UnitNPCFlags/PlayerFlags, SpellDefines.h SpellAttributes*,
SharedDefines.h schools/sheath/stand-states/powers, Opcodes.h) and diff our `const NAME: uXX = …`
values by symbol name + bit/word. **9 real bugs fixed:**

- `MOD_MANA_REGEN_INTERRUPT` 144→134, `MOD_RANGED_ATTACK_POWER` 100→124, `MOD_RANGED_HASTE` 131→140
  (`fcd91347`) — three inline aura-type constants in world.rs read the wrong aura.
- `PLAYER_SKILL_INFO_1_1` 734→718 (`33188334`) — unlearn_skill zeroed the wrong descriptor words.
- `UNIT_FLAG_UNINTERACTIBLE` 0x2→0x02000000 (triage) + `UNIT_FLAG_IMMUNE` 0x40000000→0x80000000
  (school immunity) (`bf4de1c3`).
- `UNIT_NPC_FLAG_VENDOR` 0x80→0x04 (`f8d17319`) — AQ20 Andorov got INNKEEPER instead of VENDOR.
- `SPELL_ATTR_EX3_NO_RES_TIMER` 0x2000→0x10 (`6d430295`) — was HIDE_CHANNEL_BAR's bit; broke
  instant-resurrect reclaim-timer suppression.
- `STAND_STATE_SLEEP` 1→3 (`6ecfb054`) — Un'Goro sleeping NPC sat instead.

CLEAN (verified, no divergence): all `auras.rs` aura types; spell-effect numbers; plain descriptor
field indices (UNIT_FIELD_*/PLAYER_FIELD_*, incl. EXPLORED_ZONES/REST_STATE relative exprs); the
rest of UnitFlags/PlayerFlags/UnitDynFlags; movement flags (only MOVEFLAG_ONTRANSPORT inline);
SpellSchools/SpellSchoolMask; SheathTypes/SheathState; ItemQualities; CharacterSlot; the remaining
stand states; Powers; all four SpellAttributes* words (other bits); 63 inline opcode numbers;
proc/interrupt flags (PROC_FLAG/PROC_EX/AURA_INTERRUPT/CHANNEL_INTERRUPT); item class/subclass/
INVTYPE; reputation ranks (REP_*); creature type/family; quest status.

**SWEEP COMPLETE (2026-06-20).** Every class where the port hand-types a magic-number enum value
has been diffed against the oracle. Shapeshift forms (FORM_*), spell family names (SPELLFAMILY_*)
and gossip icons are not hand-typed as named consts (they come from spell/DBC/menu data), so they
carry no constant-transcription risk. Net: 9 wrong-value bugs found and fixed; all other classes
clean. Remaining inparity risk is in numeric *literals* (not named consts), which this name-keyed
diff cannot reach — see [[parity-sweep-wire-field-blindspot]] for the live field-dump detector.

## FINAL SUMMARY (2026-06-20) — worklist complete
Every worklist unit audited (player-create, stat-update, weapon-stats, creature-create, vitals,
level-up, item-create, gameobject-create, honor/xp/coinage). Totals:
- **Wire-field fixes:** player-create paperdoll batch (BASEATTACKTIME/RANGEDATTACKTIME int-not-float,
  POSSTAT/NEGSTAT, MOD_DAMAGE_DONE_PCT school0 → fixed weapon `#INF`, crit/dodge/parry/block %,
  ranged-AP-on-equip), F-stat-1, F-cre-1, F-cre-2, F-vit-1, F-vit-2, F-lvl-1, F-item-2, F-go-1,
  F-pbytes-1.
- **Data-blocks (need data we don't load):** F-item-1/F-pbytes-2 (item creatorGuid), F-item-3
  (random-suffix items), F-cre-3 (creature gender from CreatureModelInfo.dbc). (F-honor-1 — highest
  honor rank — was here; now FIXED in `a38b4af7`: added the column + tracking + the composer.)
- **Verified non-bugs:** player UNIT_BYTE2_FLAG_AURAS (oracle sets it only for pets/creatures).
- **Constant-inparity sweep:** 9 fixes (see section above); every hand-typed enum class verified.

Wire-field worklist is COMPLETE. Remaining items are all genuine data-blocks (recorded with the exact
missing data) — none are silent skips. Live-verified on character Doctaler 2026-06-20: paperdoll
(attack speed 2.0s, dmg 163.8–233.8), mount display (field 133=mount, 132=native intact), and the
skill-block base = 718 (the unlearn fix) all confirmed against client memory.
