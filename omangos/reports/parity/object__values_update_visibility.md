---
area: entities
slice: Object value-update field machinery + per-target field VISIBILITY filtering
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: FIXED (sole finding F1 resolved and re-verified 2026-08-03 — the PRIVATE/OWNER_ONLY set is gated on `controlled`, every index checked against UpdateFields.cpp)
---

# Summary
The per-target field visibility filter that gates which UpdateFields an observer
receives is only **partially** replicated. The incremental values lane
(`crates/world-core/src/raw.rs::values_update` driven through
`send_raw_update`/`broadcast_raw_near`) is faithful: PRIVATE field updates
(coinage, rest XP, buyback, watched faction, PLAYER_BYTES2…) are pushed only to
the owning player's own session, never broadcast to observers. The
**create-object block** for a *foreign* player, however, leaks a large set of
PRIVATE / OWNER_ONLY scalar fields. `update::create_player(player, …,
controlled=false, …)` (the observer path, `world.rs::build_create` line 40751)
gates only the inventory-slot guids, skills, profession points and the carried
item sub-blocks behind `controlled`; every other field — including
PLAYER_FIELD_COINAGE (gold), PLAYER_XP, PLAYER_NEXT_LEVEL_XP,
PLAYER_REST_STATE_EXPERIENCE, the full PvP honor block, PLAYER_FIELD_WATCHED_FACTION_INDEX,
PLAYER_FIELD_BYTES2, the primary stats, resistances, attack power and min/max
damage — is set unconditionally and therefore shipped to every nearby observer.
In CMaNGOS these are gated by UF_FLAG_PRIVATE / UF_FLAG_OWNER_ONLY in
`_SetCreateBits`, so observers never receive them. This is both a privacy bug
(any nearby player learns your exact gold and honor totals) and a wire-size
regression on every player create.

# Findings

## F1: foreign-player create-block leaks PRIVATE / OWNER_ONLY fields [severity: major]
- C++: `src/game/Entities/Object.cpp:841` (`Object::_SetCreateBits`) +
  `:752` (`GetUpdateFieldFlagsForTarget`) + `:171`/`:216`
  (`BuildCreateUpdateBlockForPlayer`). For a foreign target `visibleFlag =
  UF_FLAG_PUBLIC | UF_FLAG_DYNAMIC` (PRIVATE added only when `target == this`,
  OWNER_ONLY only for the master/owner). `_SetCreateBits` sets a field's mask
  bit only when `GetUInt32Value(index) != 0 && (flags[index] & visibleFlag)`.
  Per `src/game/Entities/UpdateFields.cpp` the following carry
  UF_FLAG_PRIVATE (and several also OWNER_ONLY), i.e. are **never** sent to a
  foreign observer:
    - PLAYER_FIELD_COINAGE (line 282) — gold
    - PLAYER_XP (268), PLAYER_NEXT_LEVEL_XP (269)
    - PLAYER_REST_STATE_EXPERIENCE (281)
    - PLAYER_CHARACTER_POINTS2 (272)
    - PLAYER_FIELD_WATCHED_FACTION_INDEX (315)
    - PLAYER_FIELD_BYTES2 (314)
    - PLAYER_FIELD_SESSION_KILLS / YESTERDAY / LAST_WEEK / THIS_WEEK kills +
      *_CONTRIBUTION + LIFETIME_HONORBALE/DISHONORBALE_KILLS (304–313)
    - UNIT_FIELD_STAT0..4 (113–117), UNIT_FIELD_RESISTANCES (118, except the
      normal/armor row which is sent as armor), UNIT_FIELD_BASE_MANA (119),
      UNIT_FIELD_BASE_HEALTH (120), UNIT_FIELD_ATTACK_POWER (122),
      UNIT_FIELD_MINDAMAGE/MAXDAMAGE (97/98), UNIT_FIELD_RANGEDATTACKTIME (91)
      — all PRIVATE (+ OWNER_ONLY / SPECIAL_INFO).
  (PLAYER_GUILDID/RANK 137/138, PLAYER_BYTES_2/_3 140/141 are PUBLIC and
  correctly sent to everyone.)
- Rust: `crates/world-core/src/update.rs::create_player` (lines 263–487).
  Tag: `// upstream: classic/src/game/Entities/Object.cpp` (the file-level raw.rs
  doc + the create-block comments). The `controlled` parameter (observer path
  passes `false`, `world.rs:40751`) gates **only**:
    - profession points `set_player_character_points2` (line 449)
    - inventory-slot guids `set_player_field_inv` (line 457)
    - skills `set_player_skill_info` (line 465)
    - the carried-item sub-blocks (line 529)
  Everything else is set before the `if controlled` block and ships to the
  observer, including `set_player_field_coinage` (320), `set_player_xp` (318),
  `set_player_next_level_xp` (319), `set_player_rest_state_experience` (324),
  the honor block `set_player_field_session_kills`…`set_player_field_bytes2`
  (360–373), `set_player_field_watched_faction_index` (323), the primary
  stats/resistances (298–309), `set_unit_base_health`/`set_unit_base_mana`
  (316/396), `set_unit_attack_power`/`set_unit_mindamage`/`set_unit_maxdamage`
  (415–417), `set_unit_rangedattacktime` (314).
- Difference: Two players standing next to each other. Observer B's
  SMSG_UPDATE_OBJECT create-block for player A contains A's exact gold
  (PLAYER_FIELD_COINAGE), current/next-level XP, rested-XP pool, every honor
  total, watched-faction index, primary stats, resistances and attack
  power/damage. Upstream B's create-block for A omits all of these (the mask
  bit is never set). Concrete: log in two characters in the same zone; A has
  1234 copper — B's client receives index PLAYER_FIELD_COINAGE = 1234 in the
  create values block; upstream sends nothing for that index.
- Suggested fix: thread the `controlled` (self/owner) distinction through the
  whole field set, not just the four tail items — only set PRIVATE/OWNER_ONLY
  fields when `controlled`, mirroring `_SetCreateBits`' `flags[index] &
  visibleFlag` gate. A small per-field "private" predicate keyed to the
  UpdateFields.cpp flag column would make this exhaustive rather than the
  current hand-picked tail. (Do NOT apply.)
- Resolution: the foreign-observer create-block shipped every PRIVATE / OWNER_ONLY field. `create_player` in `crates/world-core/src/update/player_create.rs` now wraps them in two `if controlled` blocks: the first covers UNIT_FIELD_STAT0..4, PLAYER_FIELD_POSSTAT0..4 / NEGSTAT0..4, PLAYER_FIELD_MOD_DAMAGE_DONE_PCT, the crit/ranged-crit/dodge/parry/block percentages, the whole UNIT_FIELD_RESISTANCES row including index 0 (armor), UNIT_FIELD_RANGEDATTACKTIME, UNIT_FIELD_BASE_HEALTH, UNIT_FIELD_BASE_MANA, PLAYER_XP, PLAYER_NEXT_LEVEL_XP, PLAYER_FIELD_COINAGE, PLAYER_FIELD_WATCHED_FACTION_INDEX, PLAYER_AMMO_ID, PLAYER_REST_STATE_EXPERIENCE, the full honor block, PLAYER_FIELD_BYTES2 and PLAYER_FIELD_BYTES; the second covers UNIT_FIELD_ATTACK_POWER / MINDAMAGE / MAXDAMAGE plus the ranged and off-hand trios. Every gated index was checked by number against `src/game/Entities/UpdateFields.cpp` on 2026-08-03 and each carries UF_FLAG_PRIVATE (several also OWNER_ONLY / SPECIAL_INFO) - including UNIT_FIELD_RESISTANCES (line 118, PRIVATE + OWNER_ONLY + SPECIAL_INFO, so gating armor is faithful and not over-gating) - while the fields deliberately left ungated are PUBLIC (UNIT_FIELD_BYTES_2 line 121, PLAYER_GUILDID / GUILDRANK, UNIT_FIELD_MOUNTDISPLAYID, the PLAYER_VISIBLE_ITEM_* row), i.e. exactly `Object::_SetCreateBits`' `flags[index] & visibleFlag` with visibleFlag = PUBLIC|DYNAMIC for a foreign target. PLAYER_CHARACTER_POINTS2, the inventory-slot guids and the skill block stay gated further down, and the UF_FLAG_SPECIAL_INFO (Beast Lore) exception is documented as unmodelled and outside this finding. No test pins the foreign/self split; verified field-by-field against the oracle 2026-08-03.

# Acknowledged divergences
- KNOWN states Player creates are wire-assembled in `crates/wire` and Values
  blocks come from the typed builders via `values_block_bytes` (verified:
  `update.rs:194`, `:550`; `wire/src/lib.rs::create_object_block:291`). The
  byte-identity unit test for the no-transport assembly is present
  (`raw.rs` tests + `update.rs:2803`). Faithful.
- The incremental values lane is faithful: PRIVATE single-field updates
  (coinage/buyback `world.rs:6847`, rest XP + BYTES2 `:32050`,
  PLAYER_CHARACTER_POINTS1 `:19252`, PLAYER_BYTES_2 `:27838`, etc.) all go
  through `send_raw_update(player_guid, …)` → `send_raw` → the player's *own*
  session (`world.rs:40801–40812`), never `broadcast_raw_near`. The
  `broadcast_raw_near` call sites carry only PUBLIC/DYNAMIC fields
  (UNIT_NPC_FLAGS, UNIT_FIELD_FLAGS, UNIT_FIELD_HEALTH, UNIT_FACTION,
  UNIT_DYNAMIC_FLAGS, UNIT_BYTES_1, display id, scale, etc.). No PRIVATE field
  is broadcast.
- `values_update` (raw.rs:40) is a faithful hand-serialization of
  `UpdateData::BuildPacket` + `BuildValuesUpdateBlockForPlayer`; visibility is
  (correctly) the caller's responsibility, and the callers respect it. Not a
  finding.

# Deferred (tracked)
None. The KNOWN note explicitly asks whether per-target visibility filtering
exists and which private fields leak; the leak in F1 is not listed under any
"Missing — owners" entry, so it is a live finding, not a tracked deferral.

# Ledger & tag discrepancies
- The KNOWN note frames the open question as "does the *typed crate* already
  emit only PUBLIC fields for a foreign target." It does not — the typed
  `UpdatePlayer` builder is a flat field setter with no notion of target
  visibility; whatever the caller sets is serialized. The visibility filter is
  the *caller's* job (mirroring `_SetCreateBits`), and `create_player` only
  half-implements it (the four `controlled`-gated tail items). The faithful-
  /divergent boundary the note describes therefore lands on DIVERGENT.
- No provenance-tag *value* errors found in this slice (this is a logic/gating
  gap, not a mistagged constant). The UF_FLAG bit values were not copied into
  Rust at all — there is no flags table — which is the root of the gap.

# Out of scope
None encountered.

# Coverage
- C++ symbols in slice: BuildValuesUpdate, BuildValuesUpdateBlockForPlayer(+WithFlags),
  BuildForcedValuesUpdateBlockForPlayer, _SetUpdateBits, _SetCreateBits,
  MarkUpdateFieldsWithFlagForUpdate, GetUpdateFieldFlagsForTarget,
  BuildCreateUpdateBlockForPlayer, UpdateFields.h/.cpp flag table — all read.
  Mapped: the create-block field-set in `update.rs::create_player`, the raw
  values lane in `raw.rs::values_update`, the observer/self call sites in
  `world.rs::build_create` (40735) and the self-init path (40083), and the
  `send_raw_update` vs `broadcast_raw_near` split.
- Delegated (wow_world_messages typed `UpdatePlayer`): the typed builder carries
  the full field set with no visibility awareness — confirmed; delegation is
  correct *only if* the caller applies the per-target filter, which is the gap
  in F1. No golden test pins foreign-target field omission.
- Tests run: none (read-only audit; `cargo check` not required for a logic
  finding). The existing `values_update_matches_the_typed_crate` test
  (raw.rs:126) covers byte-format parity, not visibility.
