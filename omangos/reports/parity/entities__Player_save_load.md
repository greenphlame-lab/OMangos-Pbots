---
area: entities (Player persistence — SaveToDB/LoadFromDB/_LoadInventory/_SaveInventory + periodic-save path)
slice: Player save/load completeness — what is SAVED vs LOADED across a relog
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (one finding re-opened 2026-08-03 by the ledger audit — see its `- Status:` bullet)
  landed; F4/F9/F10 were already resolved in-body and F8 is a recorded non-divergence)
checked: 2026-08-02
rechecked: 2026-08-01 (ammo dispatch: F4 FIXED end-to-end — column, Player field, load, save,
  PLAYER_AMMO_ID in the create block, login seed; F9 newly found)
---

# Summary
The piecemeal per-mutation + logout-flush model faithfully persists the bulk of vanilla
character state: position/orientation, level/xp, money, vitals (health/power + dead-stays-dead),
flags, skills, spells (+disabled), action bar (button/action/type, order-preserving), auras (with
rolled basepoints + remaining duration + charges), reputations (standing + flags), quest log +
completed quests, bind/home, taximask, in-flight taxi path, explored zones, durability, temp/perm
enchant + random property, item placement (bag/slot), talent-reset cost/time, honor aggregates +
dated CP log, and rest accrual. However, several pieces of state that the C++ `characters` row and
its sub-tables persist are dropped on logout and reset on relog. The most player-visible are **spell
cooldowns** (a relog wipes every cooldown — the C++ `character_spell_cooldown` table and
`_LoadSpellCooldowns`/`_SaveSpellCooldowns` have no Rust counterpart) and **played time**
(`totaltime`/`leveltime` are neither tracked nor stored, so `/played` is unimplementable and `xp to
level` rest math loses the level timer). Lesser drops: watched-faction index, ammo id, drunk state,
stable slots, death-expire timer, and cinematic-state edge. Corpses are in-memory by KNOWN and
acknowledged.

# Findings

## F1: Spell cooldowns are not persisted — relog clears all cooldowns [severity: major]
- C++: `src/game/Entities/Player.cpp:3736` (`_SaveSpellCooldowns`) writes every non-permanent
  cooldown to `character_spell_cooldown (guid, SpellId, SpellExpireTime, Category,
  CategoryExpireTime, ItemId)`; `Player.cpp:3671` (`_LoadSpellCooldowns`) restores them at login,
  dropping any already expired. Called from `SaveToDB` (`Player.cpp:15911`) on every periodic save
  and at logout.
- Rust: MISSING. Cooldowns live only in memory as `World.cooldowns: HashMap<(ObjectGuid, u32),
  Instant>` and `World.category_cooldowns` (`crates/world-core/src/world.rs:11146-11148`). No
  `character_spell_cooldown` table exists (`crates/db/migrations/characters/` has no such migration),
  no save fn in `entities.rs`, and `World::leave` (`world.rs:39783`) does not flush them. Tag
  searched: `upstream:.*_SaveSpellCooldowns`, `upstream:.*character_spell_cooldown` — none.
- Difference: cast a 30-min cooldown spell (e.g. Hearthstone 8690, or any long-CD trinket/Lay on
  Hands 633 ~1h), log out and back in: the C++ player still has the cooldown ticking; the Rust
  player can cast immediately. This is an exploit surface for long-CD abilities and item cooldowns.
- Suggested fix: add a `character_spell_cooldown` migration + `save_cooldowns`/`load_cooldowns` in
  `entities.rs`, flush in `World::leave` and restore in `Player::load` into the two cooldown maps.
- Resolution: cooldowns lived only in memory, so a relog wiped them. Migration `crates/db/migrations/characters/0037_spell_cooldown.sql` creates `vanilla.character_spell_cooldown(character_guid, spell, category, expire_unix)`; `load_cooldowns` / `save_cooldowns` in `crates/world-core/src/entities/player/cooldowns.rs` (DELETE + re-INSERT in one transaction, tagged `Player::_Save/_LoadSpellCooldowns`) round-trip them; `leave` flushes via `flush_cooldowns` + `save_cooldowns`, `enter` re-arms through `rearm_stored_cooldowns` - which skips rows whose `expire_unix` has passed, like `_LoadSpellCooldowns` dropping expired ones - and `teleport_player_far` re-reads them so a cross-map transfer keeps them too. Live 2026-08-03: `vanilla.character_spell_cooldown` holds 506 rows, 40 of them still un-expired.

## F2: Played time (totaltime / leveltime) is never tracked or persisted [severity: major]
- C++: `Player.cpp:15822-15823` saves `m_Played_time[PLAYED_TIME_TOTAL]` and
  `[PLAYED_TIME_LEVEL]` into `characters.totaltime`/`leveltime`; loaded in `LoadFromDB`. Drives the
  `/played` command (`SMSG_PLAYED_TIME`) and the level-timer reset on ding.
- Rust: MISSING. No `total_played`/`level_time` columns on `vanilla.character`
  (`crates/db/migrations/characters/0001_initial_schema.sql:15`), no accumulator on `Player`, and no
  `SMSG_PLAYED_TIME`/`CMSG_PLAYED_TIME` handling anywhere (grep across `crates/`+`bin/` returns
  nothing).
- Difference: `/played` cannot be answered; total/level time always reset to 0 across a relog. Not
  combat-affecting but it is persistent character state the reference carries.
- Suggested fix: accumulate session seconds on the map tick, add two columns, flush on save; wire
  `CMSG/SMSG_PLAYED_TIME`. (Separate sub-tasks; the persistence is the in-scope part here.)
- Resolution: played time was neither tracked nor stored. Migration `crates/db/migrations/characters/0038_played_time_watched_faction.sql` adds `total_played` / `level_played`; the counters live on `Player` (`total_played`, `level_played`, `last_played_update`), accrue in `fold_played_time` (`crates/world-core/src/world.rs`), reset the level timer on ding (`player.level_played = 0` after a fold in `apply_level_up`, matching `GiveLevel`'s `m_Played_time[PLAYED_TIME_LEVEL] = 0` at Player.cpp:2779) and persist through `persist_played_time` -> `entities::save_played` (`UPDATE vanilla.character SET total_played = $1, level_played = $2`) on logout; `entities/player/load.rs` selects both columns back. The wire half landed too: `CMSG_PLAYED_TIME` in `bin/vanilla-world/src/server.rs` -> `send_played_time`, which folds first and replies `SMSG_PLAYED_TIME`. Live 2026-08-03: 2691 of 21813 characters have `total_played > 0` and 926 have `level_played > 0`.

## F3: Watched-faction index not persisted [severity: minor]
- C++: `Player.cpp:15864` saves `PLAYER_FIELD_WATCHED_FACTION_INDEX` into
  `characters.watchedFaction`, restored on load (the reputation pane's "show as XP bar" pin).
- Rust: MISSING. No `watched_faction` column or field; `update.rs:318` hard-sets the runtime field to
  `-1` (none) at build. A player who pins a faction loses the pin on relog.
- Suggested fix: add a `watched_faction` column + field; default `-1`.
- Resolution: there was no column, no field, and the create block hard-set `-1`. Migration 0038 adds `watched_faction integer NOT NULL DEFAULT -1`, `Player::watched_faction: i32` carries it, `set_watched_faction` (`crates/world-core/src/world.rs`) stores it and persists through `entities::save_watched_faction` (`UPDATE vanilla.character SET watched_faction = $1`), `entities/player/load.rs` selects it back, and `crates/world-core/src/update/player_create.rs` builds the create block with `.set_player_field_watched_faction_index(player.watched_faction)` instead of a literal. The opcode is wire-native (the typed crate mismodels it): `wire::FactionToggle::Watched { list_index }` in `bin/vanilla-world/src/server.rs` -> `map.set_watched_faction`, matching `HandleSetWatchedFactionOpcode`'s `recv_data >> repId; SetInt32Value(PLAYER_FIELD_WATCHED_FACTION_INDEX, repId)` (CharacterHandler.cpp:1159). Live 2026-08-03: all 21813 rows still hold the `-1` default - nobody has pinned a faction yet, which sets priority, not correctness.

## F4: Ammo id not persisted [severity: minor] — FIXED
- C++: `Player.cpp:15895` saves `PLAYER_AMMO_ID`; loaded on relog so the equipped ammo (and its
  ranged-attack DPS contribution) survives.
- Rust: MISSING. Per the comment at `world.rs:17092`, loaded ammo is not modeled on the live `Player`
  at all (`PLAYER_AMMO_ID` is left unset). So this is a live-model gap, not just persistence; a hunter
  relogging must re-select ammo. Acknowledge as a known live-model simplification rather than a pure
  save/load drop.
- Suggested fix: when the ammo model is added, persist `ammo_id` alongside it.
- **Re-check 2026-08-01 (ammo fixer): the finding's premise is half overtaken, and the remainder is
  ESCALATED, not deferred.** The live model *does* exist now: `CMSG_SET_AMMO` lands in
  `MapData::selected_ammo` (`crates/world-core/src/world.rs:17077`, written at `world.rs:15822`) and
  is consumed by the ranged paperdoll (`ammo_damage_per_shot`, `world.rs:60725`), the auto-shot ammo
  spend (`ranged_ammo_to_spend`, `world.rs:61179`) and the bot interface
  (`world/map_data_reads.rs:2708`). So the C++↔Rust gap is exactly two things: the id is never
  persisted, and `PLAYER_AMMO_ID` (field **1223** = `0x40B + UNIT_END`(188), cross-checked against
  `UpdateFields.cpp:299`'s `0x4C7` and against `wow_world_messages`' `set_player_ammo_id →
  set_int(1223)`) never enters the player create block.
- **Resolution: BLOCKED — escalated to the orchestrator, no code written.** The live ammo id lives on
  the *map*, not on the entity, so persistence needs a `Player` field to load into and to build the
  create field from — and `Player` is declared in `crates/world-core/src/entities.rs` (a shared
  module root, alongside `drunk`/`watched_faction`), while the two write points (the `SetAmmo`
  command arm and the login seed of `selected_ammo`) are in `crates/world-core/src/world.rs`. Both
  are outside the fixer's ALLOWED_FILES and `world.rs` is held by another agent, so per the
  shared-file rule nothing was applied — not the migration either, since a lone unused column is
  half a feature. `vanilla.character` confirmed against the live DB to have no `ammo_id` column
  today; the next free character migration number is 0076.
- **2026-08-01 (world.rs pass): STILL BLOCKED, and two of the filed facts are now stale.** Verified
  rather than trusted:
  - `PLAYER_AMMO_ID = 1223` **CONFIRMED by number**, twice: `UpdateFields.h:245` gives
    `0x40B + UNIT_END` with `UNIT_END = 0xb6 + OBJECT_END` (`UpdateFields.h:176`) = 188, so
    `1035 + 188 = 1223`; and `UpdateFields.cpp:299` lists `PLAYER_AMMO_ID` at `0x4C7` = 1223. The
    two agree.
  - `vanilla.character` has **no `ammo_id` column** — confirmed against the live DB.
  - **STALE 1:** the next free character migration is **0077**, not 0076
    (`crates/db/migrations/characters/0076_character_pet_slot_eviction_cleanup.sql` exists).
  - **STALE 2:** the column belongs to `crates/db/migrations/**characters**/`, not
    `crates/db/migrations/vanilla/` — `vanilla.character` is created by
    `crates/db/migrations/characters/0001_initial_schema.sql`, and the comparable
    `watched_faction` column was added by `characters/0038_played_time_watched_faction.sql`.
  - The live model is as described: `MapData::selected_ammo` (crates/world-core/src/world.rs:17243),
    written by the `SetAmmo` command arm (world.rs:15990-15992) and by `bot_ops.rs:3915`, read by
    `ammo_damage_per_shot` (world.rs:60953), `ranged_ammo_to_spend` (world.rs:61412) and
    `map_data_reads.rs:2709`, dropped on logout (world.rs:62625).
- **Why nothing was landed:** the whole feature needs five files and only two are in this dispatch's
  set (`crates/world-core/src/entities.rs` for the `Player` field, `crates/world-core/src/world.rs`
  for the persist + login seed). The missing three:
  1. `crates/world-core/src/entities/player/load.rs` — the `SELECT` at :67 and the `Player`
     construction at :420 (this is where `watched_faction` is loaded).
  2. a saver `save_ammo_id(pool, guid, ammo)` beside `save_watched_faction`
     (`crates/world-core/src/entities/player/reputation.rs:93` is the model) plus its re-export in
     `crates/world-core/src/entities/player.rs:29`. This is a NEW `sqlx::query!`, so `.sqlx/` needs
     one new cached entry copied in individually.
  3. `crates/world-core/src/update/player_create.rs` — the create-block builder (the
     `set_player_field_watched_faction_index` neighbourhood at :496) needs
     `set_player_ammo_id` / field 1223, without which the client never sees the loaded ammo.
  4. `crates/db/migrations/characters/0077_character_ammo_id.sql` (NOT `vanilla/`).
  Landing only the two owned files would be a column nothing reads plus a field nothing sends —
  exactly the half-feature the previous pass refused. **Escalated for
  `crates/world-core/src/entities/player/load.rs`,
  `crates/world-core/src/entities/player/reputation.rs` (or a new sibling),
  `crates/world-core/src/entities/player.rs`,
  `crates/world-core/src/update/player_create.rs` and `crates/db/migrations/characters/`.**

- **Resolution: FIXED 2026-08-01 (ammo dispatch), whole feature, six parts:**
  1. **Migration** `crates/db/migrations/characters/0077_character_ammo_id.sql` — `ALTER TABLE
     vanilla.character ADD COLUMN IF NOT EXISTS ammo_id integer NOT NULL DEFAULT 0`. 0077 confirmed
     as the next free number (`0076_character_pet_slot_eviction_cleanup.sql` is the highest), and
     `characters/` confirmed as the right directory (`vanilla.character` is created by
     `characters/0001_initial_schema.sql`, and `watched_faction` was added by
     `characters/0038_played_time_watched_faction.sql`).
  2. **Entity field** `Player::ammo_id: u32` (`crates/world-core/src/entities.rs:352`), defaulted to
     `0` in every `Player` literal — `entities.rs:774` (`test_dummy`), `session.rs:498`,
     `maps.rs:504`, `update.rs:1111`.
  3. **Load** — `ammo_id` added to the character SELECT
     (`crates/world-core/src/entities/player/load.rs:67`) and mapped at load.rs:421, mirroring
     `LoadFromDB`'s `SetUInt32Value(PLAYER_AMMO_ID, fields[53].GetUInt32())` (Player.cpp:14280).
  4. **Save** — `entities::save_ammo_id` (`crates/world-core/src/entities/player/fields.rs:183`,
     re-exported at `entities/player.rs:20` and `entities.rs:35`), mirroring `SaveToDB`'s
     `uberInsert.addUInt32(GetUInt32Value(PLAYER_AMMO_ID))` (Player.cpp:15895). Written eagerly on
     every change, matching the port's per-mutation persistence model.
  5. **Create block** — `.set_player_ammo_id(field(player.ammo_id, "ammo_id")?)`
     (`crates/world-core/src/update/player_create.rs:500`), beside the watched-faction setter.
  6. **Live wiring** — `MapState::set_ammo` (`crates/world-core/src/world.rs:27602`) now writes the
     entity field, the per-map `selected_ammo` cache AND the DB (the `MapCommand::SetAmmo` arm at
     world.rs:15988 delegates to it, and `bot_ops::bot_set_ammo` was re-pointed at the same method
     so a bot's selection persists identically); `MapState::enter` seeds `selected_ammo` from the
     loaded `ammo_id` (world.rs:61816); the logout comment claiming the id is per-session was
     corrected (world.rs:62651).
- **`PLAYER_AMMO_ID = 1223` confirmed a THIRD and FOURTH way this dispatch**, independently of the
  two prior confirmations: `wow_world_messages-0.3.0`'s
  `helper/vanilla/update_mask/impls.rs:1447` `set_player_ammo_id → self.set_int(1223, v)` (writer)
  and `impls.rs:4064` `player_ammo_id → self.get_int(1223)` (reader). All four agree.
- **Behaviour this makes live (rule 3 check).** Seeding `selected_ammo` at enter re-activates two
  already-live consumers for a relogging hunter: `ammo_damage_per_shot` (the ranged paperdoll's ammo
  DPS, world.rs:60953) and `ranged_ammo_to_spend` (the per-shot ammo consumption, world.rs:61412).
  Both are upstream-correct (`_ApplyAmmoBonuses` runs off the loaded field), and
  `ranged_ammo_to_spend` already guards on the stack still being held, so a persisted id whose stack
  was sold/mailed away is inert rather than wrong. Net effect: a relogged hunter again pays for its
  shots and again gets the ammo DPS, instead of shooting free with an under-reported ranged DPS.
- Fail-first (RED, with the `.set_player_ammo_id(...)` line commented out and everything else in
  place — so the failure is the create-block gap, not a missing symbol):
  ```
  $ MANGOS_DATA_DIR=… cargo nextest run -p world-core --run-ignored all \
      -E 'test(player_create_block_carries_the_loaded_ammo_id)'
      FAIL [   0.030s] (1/1) world-core update::player_create::tests::player_create_block_carries_the_loaded_ammo_id
    thread '…' panicked at crates/world-core/src/update/player_create.rs:1098:9:
    assertion `left == right` failed: PLAYER_AMMO_ID (field 1223) must carry the loaded ammo entry
      left: Some(None)
     right: Some(Some(2512))
       Summary [   0.031s] 1 test run: 0 passed, 1 failed, 1195 skipped
  ```
  GREEN with the setter restored:
  ```
      PASS [   0.024s] (1/1) world-core update::player_create::tests::player_create_block_carries_the_loaded_ammo_id
       Summary [   0.025s] 1 test run: 1 passed, 1199 skipped
  ```
  The test parses the built `SMSG_UPDATE_OBJECT` back through `wow_world_messages` and reads
  `UpdateMask::Player(mask).player_ammo_id()` — a wire-level assertion on field 1223, not on the
  builder call. It carries the crate's existing `#[ignore = "requires extracted DBCs"]` marker
  (`create_player` needs a loaded `Dbc`); the transcripts above were produced with
  `MANGOS_DATA_DIR=<repo>/data`.
- **Untestable seams (stated, not implied):** the migration, `entities::save_ammo_id`,
  `player::load`'s new column and `MapState::{set_ammo, enter}` have no harness in `world-core` —
  the first three need a live `PgPool` and the last needs a `MapState`, which the crate cannot
  construct. They were verified by reading plus `SQLX_OFFLINE=true cargo check -p world-core` over
  a regenerated `.sqlx` cache; no transcript is claimed for them.
- **Out-of-ALLOWED_FILES edits required (four lines, flagged for the orchestrator):** adding a
  `Player` field makes every exhaustive literal fail to compile, so `ammo_id: 0` was added to the
  three `#[cfg(test)]` fixtures outside the set — `crates/world-core/src/session.rs:498`,
  `crates/world-core/src/maps.rs:504`, `crates/world-core/src/update.rs:1111` — and
  `crates/world-core/src/world/bot_ops.rs:3911` (`bot_set_ammo`) was re-pointed at the new
  `MapState::set_ammo`, since its own comment declared it a mirror of the command handler and
  leaving it writing `selected_ammo` directly would have made a bot's ammo the one selection that
  never persisted. No other non-test behaviour in those files was touched.
- **`.sqlx` regeneration:** `cargo sqlx prepare --workspace` produced 6 additions and 5 deletions;
  each of the 5 deletions was diffed against `git show HEAD:<path>` and confirmed to be the
  superseded text of a query changed in this dispatch (the three creature-spawn SELECTs, the summon
  SELECT, and the character SELECT). Nothing unrelated was pruned, and
  `SQLX_OFFLINE=true cargo check -p world-core` passes on the result.

## F5: Drunk state not persisted [severity: minor] — FIXED
- C++: `Player.cpp:15866` saves `uint16(PLAYER_BYTES_3 & 0xFFFE)` into `characters.drunk`; the
  inebriation level survives a relog and decays over time.
- Rust: FIXED (commit c6b081d). The whole inebriation mechanic is now ported, not just the column:
  `SPELL_EFFECT_INEBRIATE` (100) raises the meter (`world.rs` `apply_world_effects`), `set_drunk_value`
  packs the `PLAYER_BYTES_3` low word via `update::drunk_bytes` (shared with the create block and
  `honor_update`), `tick_sobering` sheds one level every 10s, death clears it, and the new `drunk`
  column (migration 0040, `entities::save_drunk`) persists it — with offline sobering re-applied on
  load (15-minute linear decay, `entities::load`). The drunk invisibility-detection mask (the "pink
  elekk" easter egg) rides the unmodelled invisibility subsystem and is documented as not applied.
- Resolution: drunk state was not persisted. Migration `crates/db/migrations/characters/0040_drunk.sql` adds the `drunk` column, `entities::save_drunk` (`UPDATE vanilla.character SET drunk = $1`, `entities/player/fields.rs`, re-exported from `entities.rs`) writes it, and `entities/player/load.rs` selects it back and re-applies the ~15-minute offline sobering before constructing the `Player`. The stored word is upstream's `m_drunk` scale (`SaveToDB` stores `uint16(PLAYER_BYTES_3 & 0xFFFE)`, `LoadFromDB` re-packs it with the gender bit at Player.cpp:14273-14275), not a 0-100 percentage. Live 2026-08-03: 21811 characters at 0 and two carrying real meters (4096 and 25088), i.e. the column round-trips a live non-zero value.

## F6: Stable slot count not persisted [severity: minor]
- C++: `Player.cpp:15846` saves `m_stableSlots` into `characters.stable_slots`.
- Rust: MISSING (pets are session-scoped until the M7 stable per `world.rs:39840`). Deferred-adjacent:
  the stable itself is future work, but the column is part of the row the reference persists.
- Suggested fix: add when the stable lands; not actionable before then.
- Resolution: the blocking subsystem landed, so the "add when the stable lands" condition is satisfied. Migration `crates/db/migrations/characters/0044_character_stable.sql` creates `vanilla.character_stable(owner_guid, slots)`; `pets::stable_slot_count` (SELECT) and `pets::set_stable_slot_count` (INSERT .. ON CONFLICT DO UPDATE) in `crates/world-core/src/pets.rs` round-trip it; `list_stabled_pets`, the stable-put path and `buy_stable_slot` in `crates/world-core/src/world/pet_stable.rs` all read it, and `buy_stable_slot` charges then persists `slots + 1`, reached from `CMSG_BUY_STABLE_SLOT` in `bin/vanilla-world/src/server.rs`. Constants checked BY NUMBER: `MAX_STABLE_SLOTS = 2` == `#define MAX_PET_STABLES 2` (Pet.h:37), and `STABLE_SLOT_PRICES = [500, 50_000]` == the two StableSlotPrices.dbc rows `(1, 500)` / `(2, 50000)` read out of `data/dbc/StableSlotPrices.dbc`, indexed by slots-owned the way `HandleBuyStableSlot`'s `LookupEntry(m_stableSlots + 1)` is. A side table instead of a `character.stable_slots` column is an idiom divergence documented in the migration header. Live 2026-08-03: `vanilla.character_stable` is empty - nobody has bought a slot yet, which sets priority, not correctness.

## F7: Death-expire timer not persisted [severity: minor]
- C++: `Player.cpp:15852` saves `m_deathExpireTime` into `characters.death_expire_time` — the
  escalating resurrection-sickness / spirit-release timer state.
- Rust: MISSING. `save_death_state` (`entities.rs:2654`) persists health/power/flags/corpse but not the
  expire timer; on relog the death-expire escalation resets.
- Suggested fix: add a `death_expire_time` column and include it in `save_death_state`/`load`.
- Resolution: the escalating death-expire window reset on relog. Migration `crates/db/migrations/characters/0039_death_expire_time.sql` adds `death_expire_time bigint`; `update_corpse_reclaim_delay` (`crates/world-core/src/world.rs`) escalates it on each death and persists through `entities::save_death_expire` (`UPDATE vanilla.character SET death_expire_time = $1`), and `entities/player/load.rs` selects it back. Both halves were re-derived BY NUMBER: the escalation `count = (expire - now) / STEP + 1; if count < MAX_DEATH_COUNT { now + (count + 1) * STEP } else { now + MAX_DEATH_COUNT * STEP }` == `Player::UpdateCorpseReclaimDelay` (Player.cpp:19156-19163), and `corpse_reclaim_delay_secs` in `crates/world-core/src/world/corpse_state.rs` returning 30 / 60 / 120 for a count clamped to 0..=2 == `corpseReclaimDelay[MAX_DEATH_COUNT] = {30, 60, 120}` with `DEATH_EXPIRE_STEP (5*MINUTE)` and `MAX_DEATH_COUNT 3` (Player.cpp:138-141) via `getCorpseReclaimDelayHelper`. The port applies it unconditionally where C++ gates on Death.CorpseReclaimDelay.PvP/PvE, both of which default `true` (World.cpp:703-704), so default-config behaviour matches. Live 2026-08-03: 2403 of 21813 characters carry a non-zero `death_expire_time`.

## F8: Cinematic-seen flag has a relog edge but is otherwise fine [severity: minor]
- C++: `Player.cpp:15820` saves `m_cinematic`; once shown it never replays.
- Rust: PARITY in the normal path — `cinematic` column exists, `save_cinematic_shown`
  (`entities.rs:2867`) and `cinematic_shown` load (`entities.rs:2098`) round-trip it. No finding;
  listed only to record it was checked.

## F9: `CMSG_SET_AMMO` skips both of upstream's guards — no dead check, no `CanUseAmmo` [severity: minor] [NEW, filed 2026-08-01]
- C++: `classic/src/game/Entities/ItemHandler.cpp:995` (`WorldSession::HandleSetAmmoOpcode`) refuses
  the opcode outright for a dead player, replying `SendEquipError(EQUIP_ERR_YOU_ARE_DEAD)` before
  reading the item. `Player::SetAmmo` (`Player.cpp:9940`) then runs `CanUseAmmo(item)`
  (`Player.cpp:9913`), which rejects — again with a `SendEquipError` — anything whose
  `InventoryType != INVTYPE_AMMO` (`EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE`), anything `CanUseItem`
  refuses (class/race/level/skill requirements), and an unknown entry
  (`EQUIP_ERR_ITEM_NOT_FOUND`). Only then is `PLAYER_AMMO_ID` written.
- Rust: MISSING both guards. `bin/vanilla-world/src/server.rs:3231` forwards the opcode's `item`
  straight to `MapState::set_ammo` (`crates/world-core/src/world.rs:27602`), which stores whatever
  entry arrives. No death check, no `INVTYPE_AMMO` check, no `CanUseItem`, no `SendEquipError` on
  any of them. (The zero-entry → clear routing IS faithful: upstream's handler sends `0` to
  `RemoveAmmo`, not to `SetAmmo`, which bails on a zero item.)
- Difference: a crafted `CMSG_SET_AMMO` can pin any `item_template` entry — a sword, a level-60
  arrow on a level-1 hunter, a nonexistent id — into `PLAYER_AMMO_ID`, and (since F4) into the
  `ammo_id` column and the next login's create block. The downstream damage path is partially
  self-protecting: `ranged_ammo_to_spend` (`world.rs:61438`) re-checks that a compatible stack is
  actually held before spending, so the exploit does not currently yield free or over-strong shots
  — but `ammo_damage_per_shot` reads the pinned entry's DPS, and the client is shown an ammo id it
  never picked.
- Found while porting F4 (reading `SetAmmo`/`HandleSetAmmoOpcode` for the persistence path). It is
  an input-validation gap in the ammo HANDLER, not in save/load, so it is outside this report's
  slice and was NOT fixed by the ammo dispatch — filed here rather than dropped because this is
  where it was discovered.
- Suggested fix: port `CanUseAmmo` beside `MapState::set_ammo` (the item template is already
  reachable from the map) and add the dead gate + `SMSG_INVENTORY_CHANGE_FAILURE` replies; the
  handler half needs `bin/vanilla-world/src/server.rs`.
- STILL OPEN / escalated 2026-08-01 (deliberately NOT written as a `- Resolution:` bullet, which the
  ledger parser would read as closed). Both guards need `crates/world-core/src/world.rs`, which was
  held by a concurrent dispatch. Verified rather than assumed: `MapHandle` (world.rs:7396) is a bare
  `mpsc::UnboundedSender<MapCommand>`, so `bin/vanilla-world/src/server.rs` has **no** synchronous
  read of alive-state, class/race mask, level, skills or spells — every input `IsAlive()` and
  `CanUseAmmo`→`CanUseItem` needs. `rg "alive|is_dead|health" bin/vanilla-world/src/server.rs`
  returns only doc-comment prose. The guard therefore cannot be expressed in the two allowed files;
  it belongs in `MapState::set_ammo` (world.rs:27624) with a new `MapCommand` for the equip-error
  reply. The building blocks already exist and are NOT held: `inventory::usable_by`
  (`crates/world-core/src/inventory.rs:183`, a faithful `CanUseItem`), `inventory::fail::DEAD` = 38 /
  `NOT_FOUND` = 23 (`inventory.rs:37,47`), `inventory::failure_body` (`inventory.rs:337`) and
  `SMSG_INVENTORY_CHANGE_FAILURE` = 0x0112 (`inventory.rs:10`, re-checked BY NUMBER against
  Opcodes.h:312). Missing pieces: `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE` has no `fail::` constant, and
  `usable_by` takes an `OwnedItem` where `CanUseAmmo` needs a *template* lookup by entry
  (`LootStore::item_template`, `loot.rs:475`) — `CanUseItem(ItemPrototype const*)` (Player.cpp:9873),
  which is what `CanUseAmmo` calls, has no `Item::GetSkill` proficiency arm, so `usable_by`'s
  extra branch (`inventory.rs:209-213`) must NOT be reused verbatim. `INVTYPE_AMMO` = 24
  (ItemPrototype.h:133), `direct_action` defaults to `true` (Player.h:1118), so the
  `RequiredHonorRank` arm is live.
- **Rule-4 check performed, and it fires: this fix WOULD break bot hunters/rogues today.** Bots reach
  the very same `MapState::set_ammo` (`crates/world-core/src/world/bot_ops.rs:3910-3914`
  `bot_set_ammo` → `self.set_ammo(...)`, deliberately "the same path `CMSG_SET_AMMO` takes"), so a
  `CanUseAmmo` gate inside `set_ammo` gates them too — which is faithful, since upstream's
  `Player::SetAmmo` gates its own callers as well. Measured against the live DB, not estimated: the
  arrow/bullet paths are safe (all 39 quality-1 `class = 6` rows have `inventorytype = 24`, and
  `bot_pick_ammo`'s `requiredlevel <= (level-1)/10*10+1` window keeps `CanUseItem`'s level arm
  satisfied), but the **thrown** path is not. See F10.

- Resolution: both guards now live in `MapState::set_ammo` (`crates/world-core/src/world.rs:27701`),
  because `MapHandle` really is a bare `mpsc` sender (re-verified) and `bin/vanilla-world/src/server.rs`
  is held. Shape:
  * new pure `can_use_ammo(alive, proto: Option<AmmoProto>, player)` (`world.rs:64494`) runs
    upstream's order exactly — `!IsAlive()` -> `DEAD` (38); no `item_template` row -> `ITEM_NOT_FOUND`
    (23); `InventoryType != INVTYPE_AMMO` -> `ONLY_AMMO_CAN_GO_HERE` (7); then
    `CanUseItem(ItemPrototype const*)`: class/race mask -> `NEVER_USABLE` (10), `RequiredSkill`
    (`GetSkillValue == 0` -> `PROFICIENCY` 8, else `< RequiredSkillRank` -> `SKILL` 2),
    `RequiredSpell` -> `PROFICIENCY`, `GetLevel() < RequiredLevel` -> `LEVEL` (1). Every code
    re-checked BY NUMBER against `classic/src/game/Entities/Item.h:44-81`; `INVTYPE_AMMO` = 24 and
    `INVTYPE_THROWN` = 25 against `ItemPrototype.h:133-134`.
  * `usable_by`'s extra `required_skill(class, subclass)` branch (`inventory.rs:209-213`) is
    deliberately NOT reused — the prototype overload has no `Item::GetSkill` arm, and reusing it
    would demand the Guns line before a warrior could load a bullet.
  * `RequiredHonorRank` is omitted with measurement, not by oversight: its arm sits *behind* the
    `INVTYPE_AMMO` gate and all 39 live `inventorytype = 24` rows carry `requiredhonorrank = 0`, so
    no reachable input can trip it. The port's cached `ItemTemplate` does not carry the column
    (adding it needs `crates/world-core/src/entities/item.rs`, a shared file).
  * `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE` = 7 had no `inventory::fail` constant; it is defined
    file-locally in `world.rs` with its provenance tag. *Shared-file follow-up:* it belongs in
    `crates/world-core/src/inventory.rs`'s `fail` module beside `DEAD`/`NOT_FOUND`.
  * the refusal replies through the existing `inventory_fail_level` ->
    `SMSG_INVENTORY_CHANGE_FAILURE` (0x0112) path, so **no new `MapCommand` was needed** — the
    report's assumption that one would be is superseded.
  * the handler's `IsAlive()` gate covers the whole opcode including the *unload* (`ammo == 0`)
    path, which `RemoveAmmo` itself does not guard. Recorded divergence: the bot entry point
    (`world/bot_ops.rs:3911 bot_set_ammo`) shares this function, so a dead bot could not clear its
    ammo either — measured to be unreachable, `bot_set_ammo(0)` has no caller anywhere in
    `crates/playerbot`.
- Fail-first transcript (RED, then GREEN). `can_use_ammo` was first introduced carrying the CURRENT
  permissive behaviour (dead + missing-row only) and wired into `set_ammo`; the upstream-correct
  test was then run against it:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(set_ammo_refuses)'
  FAIL [0.002s] world-core world::tests::set_ammo_refuses_anything_that_is_not_usable_ammo
  panicked at crates/world-core/src/world.rs:64596: assertion `left == right` failed
    left: Ok(())
   right: Err(7)
  Summary [0.004s] 1 test run: 0 passed, 1 failed
  ```
  (`Err(7)` = `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE` — the thrown-weapon case.) After the fix:
  ```
  Summary [0.003s] 1 test run: 1 passed, 1236 skipped
  ```
  Test: `world::tests::set_ammo_refuses_anything_that_is_not_usable_ammo`. `MapState::set_ammo`
  itself has **no harness** (it needs a live `PgPool`); it is covered through the pure predicate it
  now delegates to. Said plainly rather than implied.
- Rule-3 (bot) re-check after the gate landed, measured against the live DB rather than assumed:
  all 23 `class = 6 AND quality = 1` rows — the only ones `bot_pick_ammo` can return for markers
  2/3 — carry `inventorytype = 24`, `requiredskill = 0`, `requiredspell = 0` and
  `allowableclass = allowablerace = -1`; and `bot_pick_ammo`'s window
  `requiredlevel <= (level-1)/10*10 + 1` is `<= level` for every level >= 1, so the `LEVEL` arm can
  never fire on a bot pick. Arrow and bullet bots are unaffected. The thrown path is F10.

## F10: bot thrown "ammo" pins an `INVTYPE_THROWN` weapon into `PLAYER_AMMO_ID` (NEW, filed 2026-08-01) [severity: minor]
- C++: `Player::SetAmmo` (`classic/src/game/Entities/Player.cpp:9940`) writes `PLAYER_AMMO_ID` only
  after `CanUseAmmo` (`Player.cpp:9913`) confirms `pProto->InventoryType == INVTYPE_AMMO` (= 24,
  `ItemPrototype.h:133`); anything else is refused with `EQUIP_ERR_ONLY_AMMO_CAN_GO_HERE`. A thrown
  weapon is `INVTYPE_THROWN` (= 25, `ItemPrototype.h:134`) and is consumed from the ranged *equipment*
  slot, never through `PLAYER_AMMO_ID` — upstream has no path that puts one there.
- Rust: `crates/playerbot/src/factory/ammo.rs:47-55` `ammo_for_weapon` maps `WEAPON_THROWN` (16) to
  the marker `AMMO_THROWN` (4) for warriors and rogues; `crates/world-core/src/world/map_data_reads.rs:2779`
  maps marker `4` to `(class 2, subclass 16)` — a thrown WEAPON — and the entry is handed to
  `bot_set_ammo` → `MapState::set_ammo` (`world/bot_ops.rs:3914`), which stores it.
- Difference: warrior/rogue bots carry an item id in `PLAYER_AMMO_ID` that upstream would never
  accept there. It is invisible today only because nothing rejects it — and, since F4, it is
  persisted to `vanilla.character.ammo_id` and replayed into the next login's create block.
- Measured against the live DB (`vanilla.item_template`), 2026-08-01, not estimated:
  `class = 2 AND subclass = 16 AND quality = 1` → 20 rows, **every one** `inventorytype = 25`. So
  `bot_pick_ammo(_, 4)` can only ever return an item `CanUseAmmo` rejects: closing F9 without
  touching this makes every warrior/rogue thrown top-up fail. (Also noted while measuring: entry
  19285 "Fast Test Ammo" is the one `class = 6` row with `inventorytype = 21` rather than 24, so
  upstream would refuse it too — it is not quality 1, so `bot_pick_ammo` never selects it.)
- Fix, when F9 lands: the thrown branch must stop calling `set_ammo` at all (a thrown weapon is
  equipped/restocked, not loaded as ammo), i.e. `ammo_for_weapon` returns `None` for `WEAPON_THROWN`
  and the restock keeps only the `inventory_add_item` half. Files: `crates/playerbot/src/factory/ammo.rs`
  plus its runtime twin `crates/playerbot/src/engine/bt/town.rs:174` / `crates/playerbot/src/bot/tick.rs:720`.
  Not applied here — outside this dispatch's two allowed files, and it must land together with F9 or
  the ordering leaves bots broken in between.

- Resolution: landed in the same change as F9. `crates/playerbot/src/factory/ammo.rs` gains the
  predicate `loads_into_ammo_slot(ammo_subclass)` (`:56`), true only for `AMMO_ARROW` (2) and
  `AMMO_BULLET` (3); `RestockPlan` (`:79`) gains `load_as_ammo`, and all three `bot_set_ammo` call
  sites now honour it: `factory::ammo::init_ammo` (`:176`),
  `engine/bt/town.rs::tick_restock_ammo` (`:191`), and the `BotEvent::RangedAmmoLow` handler in
  `bot/tick.rs` (`:895`, whose event gained a `load_as_ammo` field in `bot/events.rs:103`).
  `engine/bt/town.rs::ammo_restock_plan` now returns the `RestockPlan` rather than an
  `(entry, quantity)` tuple so the flag reaches the leaf.
- Scoped deliberately: `ammo_for_weapon` still returns `Some(AMMO_THROWN)` for a non-hunter thrown
  weapon, so the `inventory_add_item` restock survives and warrior/rogue bots keep getting stacks to
  throw. Only the `bot_set_ammo` half is suppressed. Returning `None` from `ammo_for_weapon`, as the
  first clause of the filed fix reads, would take the `inventory_add_item` half down with it
  (`restock_plan` `?`-propagates at `:99`, `init_ammo` early-returns at `:145`) and leave every
  warrior/rogue thrown bot to run dry — the filed fix's own "keeping only the `inventory_add_item`
  half" clause is the one implemented.
- Suspected upstream bug (read while confirming the reference, and it argues the same way):
  `PlayerbotFactory::InitAmmo` looks the thrown entry up as
  `sRandomItemMgr.GetAmmo(level, ITEM_SUBCLASS_THROWN /* 4 */)` (PlayerbotFactory.cpp:4602 + :4619),
  but `RandomItemMgr::BuildAmmoCache` writes the thrown entry at
  `ammoCache[level/10][ITEM_SUBCLASS_WEAPON_THROWN /* 16 */]` (RandomItemMgr.cpp:3522-3533) and
  fills only indices 2, 3 and 16. Index 4 is never written, so `GetAmmo` answers 0 and `InitAmmo`
  returns at its `if (!entry) return;` — upstream therefore gives a thrown-weapon bot **no stacks
  and no `SetAmmo` at all**. The port now matches upstream exactly on the `SetAmmo` half and is
  deliberately more generous on the stock half (a bot with nothing to throw is a bot that stands
  still — the failure mode already on record for arrows). Recorded here so it is a decision on the
  record rather than an accident.
- Resolution: not mirrored. The thrown-weapon bot is stocked (no code change here); the cache-key
  mismatch is filed in `docs/porting/UPSTREAM_BUGS.md` (A bot with a thrown weapon is never given
  anything to throw).
- Fail-first transcript (RED, then GREEN), on the pre-existing test rewritten to the
  upstream-correct expectation:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p playerbot -E 'test(rogue_with_thrown)'
  FAIL [0.002s] playerbot factory::ammo::tests::rogue_with_thrown_weapon_is_stocked_but_never_loads_it_as_ammo
  panicked at crates/playerbot/src/factory/ammo.rs:311:
  a thrown weapon must never be loaded into PLAYER_AMMO_ID
  Summary [0.004s] 1 test run: 0 passed, 1 failed
  ```
  after the fix, the whole crate:
  ```
  Summary [0.317s] 1413 tests run: 1413 passed, 0 skipped
  ```
  Test: `factory::ammo::tests::rogue_with_thrown_weapon_is_stocked_but_never_loads_it_as_ammo`
  (renamed from `rogue_with_thrown_weapon_gets_thrown_ammo`, which asserted the defect).

# Acknowledged divergences
- Corpses are in-memory only (KNOWN): `corpse_map/x/y/z` are persisted in the character row for the
  release-point return, but the corpse object itself is not a persisted entity. Matches KNOWN.
- The save model is per-mutation spawned writes + a logout flush rather than a periodic monolithic
  `SaveToDB` (KNOWN). Verified: money/xp/level/durability/explored-zones/rest/auras/position/taxi all
  have eager or logout-flush writers, so an unclean crash loses less than one full save interval of
  state for those. This is an intentional architecture translation; observable end-state on a clean
  logout matches `SaveToDB`'s column set for everything except F1–F7.
- Aura persistence: `_SaveAuras` rolled basepoints + periodictime + maxduration + remaintime +
  charges are matched by `save_aura` + `save_aura_remaining` (duration snapshot at leave,
  `world.rs:39810`). Passive/channeled holders are correctly excluded by being applied from the
  spellbook on load rather than stored.
- Action bar order/type: `character_action(button,action,type)` round-trips faithfully
  (`entities.rs:2284`, `save_action`), so the bar layout is preserved — explicitly NOT a finding.
- Reputations: standing + flags both persisted (`character_reputation` + flags migration 0030) and
  loaded (`load_reputations`, `entities.rs:3504`) — NOT a finding.
- Item enchant durations/charges: temp-enchant id + expiry persisted (`item_temp_enchant`, migration
  0013; loaded at `entities.rs:2384`), perm-enchant + random-property persisted (migrations 0023/0024).
  Note the C++ packs ALL enchant slots' charges into the single `item_instance.enchantments` blob; the
  Rust port models temp+perm+randomprop discretely, which covers the slots vanilla actually writes —
  parity for observable enchant state. NOT a finding.
- `today_hk`/`today_dk` reset to 0 on load (`entities.rs:2148`): matches the C++ (today's kills are a
  derived daily counter, not a persisted column). NOT a finding.

# Deferred (tracked)
(2026-08-01: F4 is FIXED — the paragraph below predates it and is kept for the audit trail.)
None of F1–F7 appear in the KNOWN partial-port note's "Missing — owners" list. KNOWN enumerates the
persisted set positively and does not claim cooldowns / played time / watched-faction / ammo / drunk /
stable / death-expire are covered, so these are untracked gaps (see Ledger discrepancies), not
tracked deferrals. F4 (ammo) and F6 (stable) are gated on future live-model/stable work and are
deferred in spirit, but no ledger task names them.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md / KNOWN lists the persisted set but does not flag the SaveToDB columns that are
  dropped. The ledger should add an explicit "not persisted (resets on relog)" line covering: spell
  cooldowns, totaltime/leveltime, watchedFaction, ammoId, drunk, stable_slots, death_expire_time —
  so the partial-port surface is honestly bounded. These are completeness gaps in a `partial`
  subsystem, surfaced as untracked-gap findings F1–F7.
- No provenance-tag value mismatches found in this slice (the save/load functions are SQL, not
  constant tables); the constant-distrust rule had nothing to bite on here.
- `character_queststatus_weekly` (C++ `_SaveWeeklyQuestStatus`, `Player.cpp:16309`) has no Rust
  counterpart, but classic has no weekly-reset quests in practice (TBC+ mechanic); negligible, not
  scored.

# Out of scope
- Eluna `OnSave` hook (`Player.cpp:15750-15755`) — Do-NOT-port (MAPPING.md).
- Pet save (`SavePetToDB`, `Player.cpp:15929`) — pets are session-scoped until the M7 stable; the pet
  persistence subsystem is separate from this Player slice.
- Mail / BG data / instance-id timers / tutorials are saved by `SaveToDB` but belong to their own
  subsystems; mail + tutorials have their own ported writers (migration 0025, `save_tutorials`).

# Coverage
- C++ symbols in slice: SaveToDB, LoadFromDB, _SaveInventory/_LoadInventory, _SaveActions/_LoadActions,
  _SaveAuras/_LoadAuras, _SaveSpellCooldowns/_LoadSpellCooldowns, _SaveSkills/_LoadSkills,
  _SaveSpells/_LoadSpells, ReputationMgr::SaveToDB, _SaveHonorCP, Item::SaveToDB, the `characters`
  column list (60 columns). Mapped via Rust counterparts: all except _SaveSpellCooldowns (F1) and the
  totaltime/leveltime/watchedFaction/ammoId/drunk/stable_slots/death_expire_time columns (F2–F7).
- Delegated (wow_srp/gtker): none in this slice (pure DB persistence).
- Tests run: `cargo test -p world-core` — 363 passed, 0 failed, 8 ignored. No persistence
  round-trip test exists that would have caught F1/F2 (the existing round-trip tests are for
  world_state, not Player cooldowns/played time).
