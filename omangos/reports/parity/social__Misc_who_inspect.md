---
area: social
slice: social__Misc_who_inspect (HandleWho, HandleInspect, HandlePlayedTime, HandleSetActionButton, HandleStandStateChange, HandleSetSelection, HandleTogglePvP, HandleSetSheathed, HandleAreaTrigger non-quest, HandleRepopRequest)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1/F5/F6/F7/F8/F9 verified resolved 2026-08-03, F2/F4/F10/F11 earlier; F3 RE-OPENED —
  its PREVENT_ANIM arm is unimplemented and its "moot for players" note is wrong; F12 filed for the
  root cause, SPELL_ATTR_EX_PREVENTS_ANIM unmodelled. NOTE: two distinct findings are both numbered F11)
checked: 2026-08-03
---

# Summary
The two implemented headline features — `/who` and inspect — are faithful in their
core behavior (same-faction gate, level range, name substring, 49-row cap; inspect's
28.0 distance gate, hostility gate, GUID-only `SMSG_INSPECT`). The surrounding misc
handlers are a mix of faithful (stand-state field/aura sweep, area-trigger volume
check + tavern rest, action-button persist, repop) and partial. The findings are: a
gtker `WhoPlayer` model that appends a `party_status` u32 the 1.12 CMaNGOS handler
never writes (wire-layout risk, no golden test); `/who` silently drops the guild-name,
race/class-mask, zone, and search-string filters and the GM-visibility gate; the
stand-state and sheath handlers skip the upstream input validation, the `PREVENT_ANIM`
gate, the `ANIM_CANCELS` interrupt, and (sheath) write the whole `BYTES_2` word instead
of byte 0; selection does not refresh reputation visibility; and `CMSG_PLAYED_TIME` and
`CMSG_TOGGLE_PVP` are unimplemented and untracked. None corrupt the world state
catastrophically, but the `SMSG_WHO` row layout and the dropped `/who` filters are the
ones a player would notice.

# Findings

## F1: gtker `WhoPlayer` appends a `party_status` u32 absent from the 1.12 wire row [severity: major]
- C++: src/game/Entities/MiscHandler.cpp:261-266 (`HandleWhoOpcode`) — each matched
  player writes exactly six fields: name (CString), guild (CString), level (u32),
  class (u32), race (u32), zoneid (u32). There is no seventh field.
- Rust: crates/world-core/src/world.rs:7449-7457 builds
  `wow_world_messages::vanilla::WhoPlayer` which (per the gtker model,
  who_player.rs) serializes a trailing `party_status: u32` after `area`. Rust sets it
  to `0`.
- Difference: the gtker vanilla `WhoPlayer` row is 4 bytes longer than what the
  designated 1.12.1 gameplay oracle (CMaNGOS classic) emits. If the 1.12.1 client
  reads six fields per row, every row after the first is misaligned and the `/who`
  panel is garbled; if the client genuinely reads seven, CMaNGOS classic itself would
  be wrong. The two oracles disagree and nothing in-repo pins the answer — there is no
  golden byte test for `SMSG_WHO`, and the wire layout is delegated to gtker.
- Suggested fix: add a golden byte test for `SMSG_WHO` driven by a real 1.12.1 client
  capture (or the client harness) to settle which row width the client expects; if it
  is six, hand-serialize the row (raw lane) the way the repo already does for other
  gtker-model mismatches.
- Resolution: `SMSG_WHO` no longer rides the gtker `WhoPlayer` model. `respond_who` (`crates/world-core/src/world/social_state.rs:284`) hand-serializes the body on the raw lane under `const SMSG_WHO_OPCODE: u16 = 0x0063` -- checked BY NUMBER against `SMSG_WHO = 0x063` (Opcodes.h:137) -- writing `u32 displaycount | u32 matchcount` then, per row, exactly the six fields `HandleWhoOpcode` emits (MiscHandler.cpp:261-266): name CString, guild CString, u32 level, u32 class, u32 race, u32 zone, and nothing after them. The 7th `party_status` u32 is gone: `rg 'WhoPlayer|party_status' crates/ bin/` returns a single hit, the comment at social_state.rs:324 recording why. The oracle disagreement the finding flagged is settled in CMaNGOS's favour.

## F2: `/who` drops the guild-name, race/class, zone, and search-string filters and the GM gate [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:80-267 parses and applies level range,
  player-name substring, guild-name substring (224-231), race mask (194-197), class
  mask (189-192), up-to-10 zone ids (199-213), up-to-4 free-text search strings matched
  against guild/player/area name (237-253), the same-team gate, and the
  `GetSecurity() > gmLevelInWhoList` GM-visibility gate (165-174).
- Rust: server.rs:1310-1316 forwards only `minimum_level`, `maximum_level`, and
  `player_name`; world.rs:7420-7461 (`respond_who`) applies only same-faction, level
  range, and name substring. Guild name appears in the *output* (7446-7448) but is not
  used as a *filter*; race/class/zone/string filters and the GM gate are absent.
- Difference: a client `/who Stormwind` (zone filter) or `/who -<guildname>` or a
  class/race filtered query returns the unfiltered same-faction + level + name set
  instead of the narrowed set; a query that should hide GMs shows them. Concrete:
  `/who 60 60 r-paladin` (class filter for Paladin) returns all level-60 same-faction
  players, not just paladins. The KNOWN note advertises "/who [now with guild name]",
  which is true for the *display* but not the guild *filter*; the other filters are
  unmentioned and thus untracked.
- Suggested fix: thread the race/class masks, zone ids, guild-name, and search strings
  from `CMSG_WHO` into `WorldCommand::Who` and apply them in `respond_who`; add the
  GM-visibility gate.
- Resolution (2026-08-01): all of the filters named here are now threaded and applied —
  guild-name substring, up-to-10 zone ids, the race and class masks, the free-text
  strings, the same-team gate and the `GM.InWhoList.Level` visibility gate
  (`crates/world-core/src/world/social_state.rs:280-320`, fed by `WhoFilters` from
  `server.rs:2245`). Two of them were **wrong** when this pass re-read them against the
  oracle — the mask bit index and the AND/OR of the search strings — so those are
  written up and fixed as **F9** below. The one arm still missing is the area-name
  match inside the search-string loop: **F10**, blocked on a shared-file edit.
- Resolution: ALREADY RESOLVED — no code change, and the specifically-flagged arm re-verified as
  CORRECT. A prior session had found `/who` indexing race masks as `1 << (id-1)` and answering the
  adjacent race; that is fixed. `mask_admits` (`social_state.rs:211`) is `1 << id` on the RAW id,
  matching `classmask & (1 << class_)` / `racemask & (1 << race)` (`MiscHandler.cpp:189-197`) with no
  "0 means any" escape, and is now pinned by
  `the_who_race_and_class_masks_are_indexed_by_the_raw_id`.
  Also re-checked against the oracle and found faithful: the zone `z_show` loop, the guild substring,
  the player substring, the `MaxWhoListReturns` clamp, and the GM gate — `OnlinePlayer::is_gm()` is
  `gm_level > 0`, i.e. upstream's `security != SEC_PLAYER`, NOT the `.gm on` toggle, which is the easy
  thing to get wrong here. `#F10` was the only genuinely open arm.

## F3: `HandleStandStateChangeOpcode` skips input validation, the PREVENT_ANIM gate, and the ANIM_CANCELS interrupt [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:403-425 rejects any animstate other than
  STAND/SIT/SLEEP/KNEEL (0/1/3/2), returns early if
  `UNIT_FLAG_PREVENT_ANIM` (0x20000000) is set, then fires
  `InterruptSpellsAndAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ANIM_CANCELS)` (0x20)
  on *every* change before `SetStandState`.
- Rust: world.rs:9131-9134 forwards the raw `state` to `set_stand_state`
  (29098-29123) with no allowed-value check, no `PREVENT_ANIM` gate, and no
  `ANIM_CANCELS` interrupt. (The `STANDING_CANCELS` 0x40000 sweep on STAND|SLEEP at
  29120 correctly mirrors `Unit::SetStandState`'s `!IsSeatedState()` arm — that part is
  faithful.)
- Difference: a client (or crafted packet) sending state 4-7 (e.g. dead-lying 7) has it
  stored and broadcast in `UNIT_FIELD_BYTES_1`; a polymorphed/feigned player whose unit
  carries `PREVENT_ANIM` can still flip stand state; and an aura with the
  `ANIM_CANCELS` (0x20) interrupt flag is not broken on sit/kneel transitions. Low
  real-world impact (the retail client only sends valid states and PREVENT_ANIM is
  rare), but it is a faithfulness gap.
- Suggested fix: validate the state against {0,1,2,3}, return early on the
  0x20000000 unit flag, and run the 0x20 interrupt before mutating.
- Status 2026-08-03: PARTIAL, NOT resolved -- two of the three arms hold, the third does not, so no Resolution bullet is written. Verified present and faithful in `client_stand_state_change` (`crates/world-core/src/world.rs:61032`): (1) the animstate validation, `if !matches!(state, STAND | SIT | SLEEP | KNEEL) { return; }` with `STAND 0 / SIT 1 / SLEEP 3 / KNEEL 8` -- checked BY NUMBER against `UNIT_STAND_STATE_STAND 0 / _SIT 1 / _SLEEP 3 / _KNEEL 8` (Unit.h:97-105); note this finding's own text claimed KNEEL was 2, which is `UNIT_STAND_STATE_SIT_CHAIR`, so the code is right and the report text was wrong; and (2) `aura_state::interrupt_auras(self, player_guid, ANIM_CANCELS)` with `const ANIM_CANCELS: u32 = 0x0000_0020`, matching `AURA_INTERRUPT_FLAG_ANIM_CANCELS = 0x00000020` (SpellDefines.h:367), fired before the state is applied and only on the client path (the internal `set_stand_state(.., acknowledge)` does not break auras), matching MiscHandler.cpp:403-424. STILL MISSING: the `UNIT_FLAG_PREVENT_ANIM` early return (MiscHandler.cpp:419-420). Its in-code justification -- "the PREVENT_ANIM unit-flag gate the C++ also applies is moot here -- players carry no such field in this port" -- is not a recorded decision and does not hold: `const UNIT_FLAG_PREVENT_ANIM: u32 = 0x2000_0000` IS modelled (`crates/world-core/src/world.rs:431`, checked BY NUMBER against Unit.h:494) and is already read by `client_emote_admitted` (`world.rs:436-444`); it is simply never SET, because `SPELL_ATTR_EX_PREVENTS_ANIM` (0x00040000, SpellDefines.h:84) -- the attribute that sets the flag at `Aura::ApplyModifier` (SpellAuras.cpp:5289-5290) and clears it at :5377-5379 -- is unmodelled (`rg 'PREVENTS_ANIM' crates/` is empty). Measured against the live DB: 99 `vanilla.spell_template` rows carry `attributesex & 0x40000`, including Polymorph (118), Sap (2070, 6770), Gouge (1776, 1777), Kidney Shot (408), Cheap Shot (1833), Hammer of Justice (853, 5588, 5589) and Feign Death (5384) -- so upstream refuses a stand-state change from any stunned, sapped, polymorphed or feigning player and this port accepts it. Root cause filed as #F12.
- Resolution: FIXED — the third arm landed with `#F12`'s root cause, so all three are now present in
  `client_stand_state_change`. Verified at HEAD by context rather than by line number (`world.rs` was
  being edited concurrently, and the 2026-08-03 note's own citations had already gone stale —
  `world.rs:61032` is now `:63871`):
  (1) the animstate whitelist, STAND 0 / SIT 1 / SLEEP 3 / KNEEL 8 checked by number against
  `Unit.h:97-105` — note this finding's own text said KNEEL was 2, which is `UNIT_STAND_STATE_SIT_CHAIR`,
  so the code was right and the report was wrong;
  (2) the `UNIT_FLAG_PREVENT_ANIM` (0x2000_0000) early return, `is_some_and(|entity| entity.unit_flags()
  & UNIT_FLAG_PREVENT_ANIM != 0) { return; }`, tagged to `MiscHandler.cpp:419`;
  (3) `interrupt_auras(self, player_guid, ANIM_CANCELS)` (0x20, `SpellDefines.h:367`) fired before
  `set_stand_state`, and only on the client path — the internal stand-state changes that also route
  through `set_stand_state` do not break auras, matching `MiscHandler.cpp:403-424`.
  **The flag is no longer merely modelled-but-never-set**, which was the substance of the gap:
  `spells.rs:181` defines `SPELL_ATTR_EX_PREVENTS_ANIM = 0x0004_0000` (`SpellDefines.h:84`) and
  `refresh_cc_state` ORs `UNIT_FLAG_PREVENT_ANIM` into the persisted flag word for any holder aura whose
  spell carries it, recomputing from the aura book so it clears only when the last holder goes — upstream's
  `Aura::ApplyModifier` (`SpellAuras.cpp:5289`) plus the `HasAuraWithCondition`-guarded clear (`:5377`).
  Re-measured live at 99 `vanilla.spell_template` rows carrying `attributesex & 0x40000`, and the ids
  this report named are confirmed present in that set: 118, 853, 1604, 1776, 1777, 5384. Commit `ad6911e1`.

## F4: `HandleSetSheathedOpcode` skips MAX_SHEATH_STATE validation and writes the whole BYTES_2 word [severity: minor]
- C++: src/game/Combat/CombatHandler.cpp:64-78 rejects `sheathed >= MAX_SHEATH_STATE`
  (3) then `SetSheath` → `SetByteValue(UNIT_FIELD_BYTES_2, UNIT_BYTES_2_OFFSET_SHEATH_STATE=0, sheathed)`,
  i.e. byte 0 only, preserving byte 1 (misc/PvP flags), byte 2 (pet flags), byte 3.
- Rust: world.rs:28730-28738 stores any `sheath: u8` with no range check and broadcasts
  `(UNIT_FIELD_BYTES_2=164, u32::from(sheath))` — a full 32-bit field write that zeroes
  bytes 1-3 in nearby observers' view.
- Difference: an out-of-range sheath value is accepted; and each sheath toggle clears
  the other `BYTES_2` bytes for observers. In this port byte 1/2 are not otherwise
  populated for players (PvP toggle lives in `PLAYER_FLAGS`, not this unit byte), so the
  clobber is currently latent rather than observable, but it becomes a real bug the
  moment any `BYTES_2` sub-byte is modeled.
- Suggested fix: reject `sheath >= 3`, and write byte 0 with a read-modify-write that
  preserves the rest of the word (or pack the full byte set the player already tracks).
- Resolution: FIXED, in the same commit as `#F11` and necessarily so — `set_sheathed` now broadcasts
  `sheath | (0x28 << 8)` rather than the whole word, so a weapon draw no longer clobbers byte 1 back to
  zero for observers. Fixing either alone would have been wrong.
  RED (with the whole-word write restored): `left: [1] / right: [10241]`.
  The `MAX_SHEATH_STATE = 3` validation (`Unit.h:137`) was already present and is now pinned too.

## F5: `HandleSetSelectionOpcode` does not refresh reputation visibility (or broadcast the target field) [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:383-401 sets `SetSelectionGuid` (updates the
  visible `UNIT_FIELD_TARGET`), propagates to the mover, and — when the selected unit
  has a faction template — calls `GetReputationMgr().SetVisible(...)` so the faction
  appears in the reputation pane.
- Rust: world.rs:9215-9221 only stores the guid in `task.selections`; there is no
  reputation `SetVisible` and no `UNIT_FIELD_TARGET` broadcast to nearby observers.
- Difference: targeting a faction NPC for the first time does not reveal that faction in
  the reputation window (C++ does); other players do not see your target frame update.
  KNOWN scopes this opcode to "target stored", so the storage is acknowledged-minimal;
  the reputation-visibility omission is the substantive gap.
- Suggested fix: on selection of a unit with a faction template, mark that faction
  visible in the player's reputation list.
- Resolution: the arm stored the guid and did nothing else. The `MapCommand::SetSelection` arm (`crates/world-core/src/world.rs:17094`) now stores or clears the selection, then calls `broadcast_target_field(player, target)` so nearby observers see `UNIT_FIELD_TARGET` move (and again for the mover when a possess is in effect, reproducing `if (Unit* mover = _player->GetMover()) if (mover != _player) mover->SetSelectionGuid(guid)`), then `reveal_faction_of(player, target)` (`world.rs:50797`), which returns early for a non-unit target, resolves the unit's faction template to its `faction`, returns early on `faction == 0` and otherwise calls `set_faction_visible` -- exactly `HandleSetSelectionOpcode`'s trailing `sFactionTemplateStore.LookupEntry(unit->GetFaction())` -> `GetReputationMgr().SetVisible(factionTemplateEntry)` and `SetVisible`'s own `!factionTemplateEntry->faction` guard (MiscHandler.cpp:383-401, ReputationMgr.cpp:359-366). Both halves the finding named are present.

## F6: `CMSG_PLAYED_TIME` (`SMSG_PLAYED_TIME`) unimplemented and untracked [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:921-927 (`HandlePlayedTime`) replies with
  `SMSG_PLAYED_TIME` { total played (u32), level played (u32) }.
- Rust: MISSING. No `SMSG_PLAYED_TIME`/`played_time` handler in world-core or the
  server opcode dispatch (tags searched: `upstream:.*HandlePlayedTime`,
  `SMSG_PLAYED_TIME`, `played_time` — all empty).
- Difference: `/played` returns nothing to the client. KNOWN does not name this opcode,
  so it is an untracked gap rather than a deferral.
- Suggested fix: implement the handler from the player's tracked total/level played
  time; the values are already stored for the XP/rested systems.
- Resolution: the opcode reaches a handler now. `bin/vanilla-world/src/server.rs:2231` dispatches `ClientOpcodeMessage::CMSG_PLAYED_TIME` (`0x1CC`, Opcodes.h:498) to `MapHandle::played_time`, whose `MapCommand::PlayedTime` arm runs `send_played_time` (`crates/world-core/src/world.rs:29863`) -- it folds the running session into the totals with `fold_played_time` and replies `SMSG_PLAYED_TIME { total_played_time, level_played_time }`, the same two u32s as `WorldSession::HandlePlayedTime` (MiscHandler.cpp:921-927).

## F7: `CMSG_TOGGLE_PVP` unimplemented and untracked [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:332-348 (`HandleTogglePvP`) toggles or sets
  `PLAYER_FLAGS_PVP_DESIRED` and calls `UpdatePvP(true)` when desired.
- Rust: MISSING (tags searched: `TOGGLE_PVP`, `toggle_pvp`, `PVP_DESIRED`,
  `UpdatePvP` — all empty; not in the server dispatch).
- Difference: the player cannot flag/unflag for PvP via the standard opcode. KNOWN does
  not name it, so untracked.
- Suggested fix: handle the 0/1-byte toggle/explicit form against the player PvP-desired
  flag.
- Resolution: `CMSG_TOGGLE_PVP` is decoded and handled. `crates/wire/src/lib.rs` reads both wire forms under `const TOGGLE_PVP: u32 = 0x0253` -- checked BY NUMBER against `CMSG_TOGGLE_PVP = 0x253` (Opcodes.h:633) -- the 1-byte explicit `set` body and the empty toggle body; `bin/vanilla-world/src/server.rs:2227` forwards `toggle.set.as_ref().map(|set| set.enable_pvp)`; and `set_pvp_desired` (`crates/world-core/src/world.rs:30031`) applies `enable.unwrap_or(!current)` to `entities::PLAYER_FLAGS_PVP_DESIRED`, broadcasts the `PLAYER_FLAGS` field update, and calls `update_pvp(player, true, false)` only when the resulting state is desired -- the `ApplyModFlag` / `ToggleFlag` / `if (HasFlag(...)) UpdatePvP(true)` shape of `HandleTogglePvP` (MiscHandler.cpp:332-348).

## F8: `HandleAreaTriggerOpcode` does not skip triggers while taxi-flying [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:679-683 returns immediately if
  `player->IsTaxiFlying()`, before the DBC lookup and any quest/rest side effects.
- Rust: world.rs:27573-27609 (`area_trigger`) has no taxi-flying guard; it runs the
  volume check and quest/tavern logic regardless.
- Difference: a player flying a taxi path that clips an area-trigger volume can receive
  exploration quest credit / tavern-rest that the reference suppresses. Low frequency
  but a real divergence.
- Suggested fix: early-return when the player is on a taxi flight.
- Resolution: `area_trigger` (`crates/world-core/src/world.rs:56844`) now opens with `if self.sim.transport.taxi_flights.contains_key(&player_guid) { return; }`, ahead of the DBC lookup, the volume check and every quest/exploration/tavern-rest side effect -- the position and effect of `HandleAreaTriggerOpcode`'s `if (player->IsTaxiFlying()) return;` (MiscHandler.cpp:678-683).

## F9: the `/who` free-text strings were AND-matched, and the race/class bits were shifted by one [severity: major]
- C++: `MiscHandler.cpp:189-197` gates with `classmask & (1 << class_)` and
  `racemask & (1 << race)` — the bit index is the **raw** id, and there is no "0 means
  any" escape hatch. `:237-253` then runs the `s_show` loop, which **breaks on the
  first string that hits** the guild name, the player name or the area name: the
  strings are OR'd, and only a non-empty miss can clear the flag.
- Rust (before this pass, `social_state.rs` `respond_who`): `filters.race_mask != 0 &&
  filters.race_mask & (1 << (race - 1)) == 0` (and the same for class), plus
  `search.iter().all(|s| lname.contains(s) || lguild.contains(s))` — an AND.
- Difference (measured against the live DB, all 21,811 characters): every race 1..8 and
  class 1..11 is populated, so **every race/class-filtered `/who` was answered with the
  wrong bucket**. `/who r-human` (client mask `1 << 1` = 2) matched race **2 (Orc,
  2,756 characters)** instead of race 1 (Human, 3,323) — and, since the faction gate
  then drops the Orcs, returned an empty list; `/who r-troll` (mask `1 << 8` = 256)
  matched a race 9 that does not exist, i.e. nobody, for all 3,229 trolls. The
  `mask != 0` shortcut additionally made a genuinely empty mask mean "everyone". The
  AND on search strings dropped every multi-word `/who` the client sends.
- Note on the neighbouring convention (this is the trap): `1 << (id - 1)` **is**
  correct for the DBC `ChrRaces`/`ChrClasses` requirement masks (`dbc/lib.rs:55`,
  `860`, `916`, `966`) — vanilla uses both conventions, and the `CMSG_WHO` packet is
  the raw-id one. Both spellings survive because both are right in their own place;
  nothing was left dead.
- Resolution (2026-08-01): two pure predicates,
  `mask_admits(mask, id)` (`crates/world-core/src/world/social_state.rs:211`, raw-id
  bit, `checked_shl` so an out-of-range id admits nothing instead of panicking on the
  shift) and `search_admits(search, player_name, guild_name)` (`:222`, upstream's
  `s_show` loop verbatim), used at `:293`, `:296` and `:316`. The `WhoFilters` doc
  comments that documented the wrong convention are corrected. `CMSG_WHO` is the only
  producer of these masks (`server.rs:2245`), so the change cannot reach any other
  caller.
- Fail-first transcript (`cargo nextest run -p world-core -E 'test(social_state)'`,
  the tests drive the real `respond_who` end to end and decode its `SMSG_WHO` body):

  ```
  FAIL [0.003s] (1/3) world::social_state::tests::an_empty_who_race_mask_matches_nobody
  FAIL [0.003s] (2/3) world::social_state::tests::the_who_race_and_class_masks_are_indexed_by_the_raw_id
  FAIL [0.003s] (3/3) world::social_state::tests::the_who_search_strings_are_or_matched
  thread '…the_who_race_and_class_masks_are_indexed_by_the_raw_id' panicked at
    crates/world-core/src/world/social_state.rs:807:9: assertion `left == right` failed:
    only the dwarf answers a dwarf-only /who  left: 0  right: 1
  thread '…the_who_search_strings_are_or_matched' panicked at
    crates/world-core/src/world/social_state.rs:843:9: assertion `left == right` failed:
    one matching string is enough  left: 0  right: 1
  Summary [0.005s] 3 tests run: 0 passed, 3 failed, 1156 skipped
  ```

  After the fix:

  ```
  PASS [0.002s] (1/3) world::social_state::tests::the_who_search_strings_are_or_matched
  PASS [0.002s] (2/3) world::social_state::tests::an_empty_who_race_mask_matches_nobody
  PASS [0.003s] (3/3) world::social_state::tests::the_who_race_and_class_masks_are_indexed_by_the_raw_id
  Summary [0.004s] 3 tests run: 3 passed, 1160 skipped
  ```
## F10: the `/who` search strings still never match an area name — blocked on a shared file [severity: minor]
- C++: `MiscHandler.cpp:233-253` resolves the candidate's zone through
  `GetAreaEntryByAreaID(pzoneid)` and adds `Utf8FitTo(aname, str[i])` as the third arm
  of the `s_show` OR, which is what makes `/who stormwind` (or any zone name typed as
  free text) work.
- Rust: `respond_who` (`crates/world-core/src/world/social_state.rs:229`) matches the
  strings against the player and guild names only. It has no `Dbc` handle — the online
  directory carries `party_stats.zone` (the area id) but no name, and
  `Dbc::area_name(area)` (`crates/dbc/src/lib.rs:616`) is the only resolver.
- Difference: `/who <zone name>` returns the level/name-filtered set unnarrowed instead
  of the players in that zone. Reachable by any player at any time.
- **Blocked — needs one shared-file edit I do not own** (`crates/world-core/src/world.rs`):
  `respond_who` must take a `dbc: &Dbc` parameter and its single call site
  (`world.rs:12035`, inside `run_world`, where `dbc: Arc<Dbc>` is already in scope
  since `world.rs:10852`) must pass `&dbc`. With that one argument threaded, the arm is
  three lines inside `search_admits`: resolve `dbc.area_name(zone)`, lower-case it, and
  add `area_name.contains(needle)` to the OR. Nothing else changes.
- Recorded here rather than silently deferred: the fixer for Batch B held only the five
  `world/*.rs` sub-modules.
- Resolution: FIXED — **and the "blocked on a shared file" is dissolved rather than escalated.**
  `MiscHandler.cpp:233-253` ORs a third arm into `s_show`:
  `Utf8FitTo(GetAreaEntryByAreaID(pzoneid)->area_name, str[i])`, and `Utf8FitTo` (`Util.cpp:523-534`)
  is a lower-cased substring test.
  The report proposed threading `&Dbc` into `respond_who` (which is `world.rs:12564`, a shared file).
  Instead the test was inverted at the PACKET EDGE, which already holds the `Dbc`: `WhoFilters` gains
  `search_areas: Vec<Vec<u32>>` plus `resolve_search_areas(&Dbc)`, the `CMSG_WHO` arm calls it, and
  `search_admits` gains an `areas.contains(&zone)` arm. Membership is exactly equivalent — both sides
  lower-case, both substring, and an area absent from the DBC yields the empty name upstream, which no
  non-empty needle matches either.
  The new tests drive the REAL resolver over a synthetic `Dbc`, so the DBC-lookup half is covered
  rather than stubbed.
  RED: `the dwarf in Ironforge (zone 1537) answers / left: 0 / right: 1`.
- Reachability measured: 21,812 characters occupy 45 distinct zones, 44 of which resolve to an
  `AreaTable` name (only zone 0 does not, 4 characters). So **21,808 of 21,812 — 99.98% — were
  invisible to `/who <zone name>`** before this.

## F13: the player create block never initialises `UNIT_FIELD_BYTES_2`, so every player ships 0 [severity: minor]
Filed 2026-08-02 while verifying `#F4`, and it explains WHY `#F4`'s whole-word write is currently
latent — the two must land together or fixing either alone is wrong.
- C++: `Player::Create` (`Player.cpp:806`) AND `Player::LoadFromDB` (`Player.cpp:14256`) both set
  `SetByteValue(UNIT_FIELD_BYTES_2, UNIT_BYTES_2_OFFSET_MISC_FLAGS,
  UNIT_BYTE2_FLAG_SUPPORTABLE | UNIT_BYTE2_FLAG_UNK5)` — `0x08 | 0x20 = 0x28` in byte 1, for EVERY
  player. `UNIT_BYTE2_FLAG_SUPPORTABLE` is documented at `Unit.h:145` as "allows for being targeted for
  healing/bandaging by friendlies".
- Rust: the player create block never writes `UNIT_FIELD_BYTES_2` at all — the single
  `set_unit_bytes_2` call in the tree (`update/object_create.rs:428`) is the creature path. So every
  player ships `BYTES_2 = 0`.
- Difference: 100% of players are missing the supportable flag observers use to decide whether a
  friendly can be healed or bandaged.
- Reachability: every character, 21,812 of 21,812.
- **Interaction with `#F4`, and why order matters:** `set_sheathed` writes the WHOLE
  `UNIT_FIELD_BYTES_2` word (`(164, u32::from(sheath))`). That is harmless today only because byte 1 is
  already 0. The moment this finding is fixed, every weapon draw or stow would clobber byte 1 back to 0
  for observers. **Fix both in one commit**: set byte 1 to 0x28 in `update/player_create.rs`, and make
  `set_sheathed` a read-modify-write of byte 0 only.
- Owner slice: `crates/world-core/src/update/player_create.rs` + `crates/world-core/src/world.rs`.
- Resolution: FIXED, landed in one commit with `#F4` as required.
  `PLAYER_UNIT_BYTES_2_MISC_FLAGS = 0x08 | 0x20` in `update.rs`; the player create block now emits
  `set_unit_bytes_2(sheath, 0x28, 0, 0)`.
  RED: `left: Some(None) / right: Some(Some((1, 40, 0, 0)))` — the field was never written at all.
  Reachability: all 21,812 characters.

## F11: `SMSG_WHO`'s match count reported only the displayed rows, and `MaxWhoListReturns` was dead config [severity: minor]
- C++: `MiscHandler.cpp:255-273` — `if (++matchcount > 49) continue;` keeps **counting**
  past the display cap (only `displaycount` stops at 49), then clamps `matchcount` by
  `CONFIG_UINT32_MAX_WHOLIST_RETURNS` and writes `put(0, displaycount)`,
  `put(4, matchcount)`.
- Rust (before this pass): the loop `break`s at 49 and both leading words were written
  from the same `players.len()`; `ServerConfig::server.max_who_list_returns`
  (`config.rs:168`, default 49) had **zero readers in the whole workspace**.
- Difference: the client's "N players total" line under-reported (49 instead of the real
  total) as soon as a query matched more than 49 characters, and a shard that raised or
  disabled `MaxWhoListReturns` got no effect at all. Under the shipped default the two
  behaviours coincide, which is why it hid.
- Resolution (2026-08-01): the scan now counts every match and only stops *pushing* rows
  at 49, the config clamp is applied, and the two words are written separately
  (`crates/world-core/src/world/social_state.rs:320-338`). `max_who_list_returns` has a
  reader for the first time. Pinned by
  `the_who_body_reports_every_match_not_just_the_displayed_rows` (120 matches, clamp
  disabled → `(49, 120)`) and
  `the_max_who_list_returns_config_clamps_the_reported_match_count` (60 matches, default
  config → `(49, 49)`).
- Fail-first transcript (`matchcount` forced back to the row count):

  ```
  FAIL [0.003s] (3/5) world::social_state::tests::the_who_body_reports_every_match_not_just_the_displayed_rows
  thread '…' panicked at crates/world-core/src/world/social_state.rs:885:9:
    assertion `left == right` failed: 49 rows displayed, 120 matched
      left: (49, 49)   right: (49, 120)
  Summary [0.005s] 5 tests run: 4 passed, 1 failed, 1187 skipped
  ```

  After the fix:

  ```
  PASS [0.003s] (1/5) world::social_state::tests::the_max_who_list_returns_config_clamps_the_reported_match_count
  PASS [0.003s] (2/5) world::social_state::tests::the_who_race_and_class_masks_are_indexed_by_the_raw_id
  PASS [0.003s] (3/5) world::social_state::tests::an_empty_who_race_mask_matches_nobody
  PASS [0.003s] (4/5) world::social_state::tests::the_who_search_strings_are_or_matched
  PASS [0.003s] (5/5) world::social_state::tests::the_who_body_reports_every_match_not_just_the_displayed_rows
  Summary [0.004s] 5 tests run: 5 passed, 1187 skipped
  ```

## F12: `SPELL_ATTR_EX_PREVENTS_ANIM` is unmodelled, so `UNIT_FLAG_PREVENT_ANIM` is never set and both of its gates are dead [severity: minor]
Filed 2026-08-03 while verifying `#F3`. It is the root cause of `#F3`'s one unimplemented arm and it
also silently disables an already-written gate in the emote handler, so it is broader than `#F3`.
- C++: the flag is not owned by any one spell — `Aura::ApplyModifier` sets it for **any** aura whose
  spell carries `SPELL_ATTR_EX_PREVENTS_ANIM` (`0x00040000`, `SpellDefines.h:84`):
  `if (m_spellProto->HasAttribute(SPELL_ATTR_EX_PREVENTS_ANIM)) m_target->SetFlag(UNIT_FIELD_FLAGS,
  UNIT_FLAG_PREVENT_ANIM)` (`SpellAuras.cpp:5289-5290`), and clears it on removal only when no other
  such aura remains (`SpellAuras.cpp:5377-5379`). `Player::LoadFromDB` scrubs it with the rest of the
  aura-derived unit flags (`Player.cpp:2981`). Two handlers read it: `HandleStandStateChangeOpcode`
  returns early on it (`MiscHandler.cpp:419-420`) and `HandleEmoteOpcode` /
  `HandleTextEmoteOpcode` do the same (`ChatHandler.cpp:798`, `:850`).
- Rust: `const UNIT_FLAG_PREVENT_ANIM: u32 = 0x2000_0000` exists and is correct
  (`crates/world-core/src/world.rs:431`, matching `Unit.h:494`), and `client_emote_admitted`
  (`world.rs:436-444`) already gates on it — but **nothing ever sets it**. `rg 'PREVENTS_ANIM'
  crates/ bin/` returns nothing: the `AttributesEx` bit is not read anywhere, and the port models
  Feign Death through a separate `threat_state.feigning` set plus `UNIT_DYNFLAG_DEAD` instead
  (`handle_feign_death`, `world.rs:43332`). So `client_emote_admitted`'s PREVENT_ANIM arm can never
  fire, and `client_stand_state_change` (`world.rs:61032`) omits the gate entirely with a comment
  calling it "moot … players carry no such field in this port".
- Difference: while stunned, sapped, gouged, polymorphed or feigning, upstream refuses both a
  stand-state change and an emote; this port performs both.
- Reachability (measured against the live DB 2026-08-03): 99 `vanilla.spell_template` rows carry
  `attributesex & 0x40000`, and they are the common crowd-control set, not an exotic tail —
  Polymorph (118), Sap (2070, 6770), Gouge (1776, 1777), Kidney Shot (408), Cheap Shot (1833),
  Hammer of Justice (853, 5588, 5589), Bash (5211), Freezing Trap Effect (3355), Hibernate (2637),
  Feign Death (5384).
- Suggested fix: set/clear `UNIT_FLAG_PREVENT_ANIM` on the holder from the aura apply/remove path
  when `spell.attributes_ex & 0x0004_0000 != 0` (with the "no other such aura remains" guard on
  removal), then add the `if unit_flags & UNIT_FLAG_PREVENT_ANIM != 0 { return; }` early return to
  `client_stand_state_change`, which closes `#F3`'s remaining arm at the same time.
- Resolution: fixed, and it is a deliberate wake. `SPELL_ATTR_EX_PREVENTS_ANIM` (0x40000) now sets
  `UNIT_FLAG_PREVENT_ANIM`, derived by recomputing from the aura book in `refresh_cc_state` — which
  gives upstream's "clear only when no other such aura remains" (`SpellAuras.cpp:5377`) for free, since
  a removed aura has already left the book. Seeded from the spell ATTRIBUTE rather than an aura kind,
  because **Dazed (1604) carries it on a plain movement slow** that no per-aura-kind arm would notice.
- **What starts happening:** 99 live `spell_template` rows carry the bit. A player who is polymorphed,
  sapped, gouged, kidney-shotted, cheap-shotted, hammered, bashed, trapped, hibernated, **dazed** or
  feigning can no longer sit/stand or emote — `client_stand_state_change` was previously not gated at
  all and `client_emote_admitted` was reachable-never. Dazed is the one every melee player meets
  several times a fight, so this is the loudest behavioural change of the batch. Upstream gate-for-gate
  (`MiscHandler.cpp:419`, `ChatHandler.cpp:798`/`:850`).
- **A live bug found while wiring it:** `refresh_cc_state` built a player's flag word from a bare
  `UNIT_FLAG_PLAYER_CONTROLLED`, so **every stun, fear or silence broadcast clobbered
  `UNIT_FLAG_PVP`** on the wire. Base is now `player.unit_flags | UNIT_FLAG_PLAYER_CONTROLLED`,
  matching upstream's read-modify-write `ApplyModFlag`.
- Safe to add the bit to `UNIT_CC_FLAGS` (needed so the clear actually strips): 0 `creature_template`
  rows carry 0x20000000 in `unitflags`, so nothing is discarded from spawn templates.
- Filed as `#F13`: creature aura removals never reach `aura_side_effects`
  (`if !holder.is_player() { return; }`), so a creature keeps `UNIT_FLAG_STUNNED`/`PREVENT_ANIM` in its
  published flag word after the aura fades. Pre-existing and much wider than this finding; PREVENT_ANIM
  is unobservable there because both its readers are player-session handlers.

## F14: creature aura removals never reach `aura_side_effects` [severity: minor]
Filed 2026-08-03 while landing `#F12`. Pre-existing and much wider than that finding.
- Rust: `aura_state.rs`'s remove-side dispatch opens `if !holder.is_player() { return; }`, so
  `refresh_cc_state` never runs for a creature and it keeps `UNIT_FLAG_STUNNED` / `UNIT_FLAG_PREVENT_ANIM`
  in its published flag word after the aura fades.
- C++: `SpellAuraHolder`'s removal path makes no player/creature distinction.
- Difference: a creature that was stunned or feared broadcasts the flag indefinitely. Unobservable for
  `PREVENT_ANIM` specifically — both its readers are player-session handlers — but `UNIT_FLAG_STUNNED`
  is on the wire for every observer.
- Note: `auras__SpellAuras_charm_possess_fear#F5` had to work around this same gate today by moving its
  un-suppress ahead of it, which is the second fix to route around it rather than fix it.
- Owner slice: `crates/world-core/src/world/aura_state.rs`.
- Resolution: fixed. The `if !holder.is_player() { return; }` gate moved from above
  `aura_side_effects` to above the cooldown block. **The apply side was already ungated for creatures**
  (`aura_state.rs:633`, `:712`) — the asymmetry was the whole bug.
- Dead code woken, enumerated with live carrier counts: the CC set 5/7/12/25/26/27/60/92 →
  `refresh_cc_state` + `AURA_STATE_FROZEN` (**755** spells); speed refresh 31/32/33/58/129/130/171/172/191
  (**547**); `AURA_TRANSFORM` 56 → morph revert (**219**); `MOUNTED` 78 (**126**); `MOD_SCALE` 61
  (**111**); `SCHOOL_IMMUNITY` 39 (**67**); the charm set 2/6/128/177 → `uncharm` (**66**);
  `MOD_DISARM` 67 (**22**); `WATER_WALK`/`FEATHER_FALL` (**17**); `FORCE_REACTION` 139 (**16**);
  `DAMAGE_IMMUNITY` 40 (**16**); `BIND`/`FAR_SIGHT` (**7**); `FEIGN_DEATH` 66 (**6**);
  `MOD_UNATTACKABLE` 93 (**3**); `AURAS_VISIBLE` 100 (**2**).
  **The charm arm is the one to watch on deploy** — it now uncharms unconditionally where
  `revert_charm_if_ended` used to check whether a second charm aura still held. The unconditional form
  is upstream's (`SpellAuras.cpp:2328`) and both paths are guarded against double-firing.
- Deliberately NOT widened: the `SPELL_ATTR_COOLDOWN_ON_EVENT` block (79 carriers) stays player-holder
  only, because upstream starts that cooldown on the aura's **caster** (`SpellAuras.cpp:5382`) — which
  this function is not given — and the port keys it on the holder, exact for the self-buff shape every
  1.12 carrier has. Widening it would start a cooldown on the wrong unit.
- The four hoisted workarounds that had routed around this gate (bind-sight, Beast Lore, Hunter's Mark,
  and `charm_possess_fear#F5`'s un-suppress) are kept — each guarded and idempotent — but their
  comments claimed the gate skipped creatures, so all four were corrected.
- RED: *"a creature's fade side effects run too: no flag outlives its aura"*, `left: 327680`
  (`UNIT_FLAG_STUNNED | UNIT_FLAG_UNTARGETABLE`), `right: 0`.

# Acknowledged divergences
- Inspect (world.rs:11939-11960) is faithful: `INSPECT_DISTANCE` = 28.0 (matches
  ObjectDefines.h), hostility gate (C++ `CanAttack`, Rust `is_hostile` — close enough
  for the gate), GUID-only `SMSG_INSPECT`. Classic 1.12 `HandleInspectOpcode` sends only
  the guid (no talent/item payload), so the Rust port is complete for this version; the
  slice's "talent+item inspection" phrasing reflects later expansions, not 1.12.
- Stand-state seated-only aura sweep (`STANDING_CANCELS` on STAND|SLEEP) faithfully
  mirrors `Unit::SetStandState`'s `!IsSeatedState()` arm (IsSeatedState excludes STAND
  and SLEEP — verified Unit.cpp:10494-10498).
- Tavern rest arm: city rest (`rest_source == 2` = REST_TYPE_IN_CITY) is not overwritten,
  tavern sets type 1 — matches MiscHandler.cpp:719-726 and the REST_TYPE enum.
- Action-button persistence (world.rs:29248-29271): `MAX_ACTION_BUTTONS` = 120 matches
  Player.h; zero-packet clears the slot. (Minor: C++ also rejects unknown action *type*
  before adding (MiscHandler.cpp:871-886); Rust does not validate `kind`, but the client
  only sends valid types — noted, not separately filed.)
- Repop (world.rs:21095) present and tagged to `BuildPlayerRepop` + `RepopAtGraveyard`.
- Idiom translations (manager singletons → owned map/world tasks + channels, ByteBuffer
  → wow_world_messages, GUID u64 → ObjectGuid, log-and-return → early-return) are
  behavior-preserving here.

# Deferred (tracked)
- Area-trigger teleport/instance-portal triggers: the Rust handler comment
  ("Teleport triggers wait on instances", world.rs:27608) and the GM-commands memory
  note ("cross-map tele blocked on transfer machinery") cover the deferred teleport arm
  of `HandleAreaTriggerOpcode`. Not a finding.

# Ledger & tag discrepancies
- KNOWN says "/who [now with guild name]" — accurate for the result *display* but the
  guild-name *filter* (and race/class/zone/string filters, GM gate) are not applied
  (F2). The note reads as if `/who` is complete; it is partial. Recommend tightening the
  ledger wording.
- The `respond_who` doc comment (world.rs:7417-7419) claims the answer is matched by
  "level ... and ... name", which is honest, but the function's `upstream:
  HandleWhoOpcode` tag implies full parity with a handler that does far more filtering.
- KNOWN does not list `CMSG_PLAYED_TIME` or `CMSG_TOGGLE_PVP`; both are unimplemented
  (F6, F7) and should either be implemented or added to the partial-port "Missing —
  owners" list so they become tracked rather than untracked gaps.
- No provenance-tag/constant value mismatches found in this slice: INSPECT_DISTANCE 28.0,
  MAX_ACTION_BUTTONS 120, REST_TYPE_IN_CITY 2, the 49 who-cap, STANDING_CANCELS 0x40000,
  and PREVENT_ANIM 0x20000000 (referenced in F3) all match their upstream headers.

# Out of scope
- ScriptDevAI `OnAreaTrigger` hook (MiscHandler.cpp:705) — scripting layer, handled by
  the content crate, not this slice.
- GM-ticket `/who` hook (`HookGMTicketWhoQuery`, MiscHandler.cpp:103) — GM ticket
  subsystem.
- BattleGround / OutdoorPvP area-trigger arms (MiscHandler.cpp:728-737) — separate
  subsystems not in this slice and not in the implemented surface.

# Coverage
- C++ symbols in slice: 10 (HandleWho, HandleInspect, HandlePlayedTime,
  HandleSetActionButton, HandleStandStateChange, HandleSetSelection, HandleTogglePvP,
  HandleSetSheathed, HandleAreaTrigger non-quest, HandleRepopRequest). Mapped via tags:
  8 (who, inspect, set_action_button, stand_state, set_selection, set_sheathed,
  area_trigger, repop). Missing: HandlePlayedTime (F6), HandleTogglePvP (F7).
- Delegated (gtker): `SMSG_WHO` / `WhoPlayer` and `SMSG_INSPECT` (wow_world_messages
  vanilla). `WhoPlayer` carries an extra `party_status` u32 vs the 1.12 CMaNGOS row
  (F1). Golden test status: NONE for `SMSG_WHO` — recommend adding one to resolve F1.
- Tests run: `cargo nextest run -p world-core --no-run` — built clean (Finished test
  profile). No who/inspect-specific unit or golden tests exist.
