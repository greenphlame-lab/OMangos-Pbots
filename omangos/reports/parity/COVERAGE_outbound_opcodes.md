---
area: coverage
slice: SMSG opcodes upstream constructs that this port never names
cpp_root: ../mangos-classic
baseline: ead2f062 (2026-08-04)
status: FIXED (deep-check majors batch 6, 2026-10-21)
generated: 2026-08-05
---

# Summary

Prompted by a question with a sharp edge: *"Are we missing opcodes? Why don't we implement
`SMSG_SPELL_UPDATE_CHAIN_TARGETS`?"* The answer is yes, and the honest count is **37**.

Upstream's `src/game` names 376 distinct `SMSG_*` and **constructs** 256 of them (a
`WorldPacket data(SMSG_…)` or `data.Initialize(SMSG_…)`). This port names 281. **133 upstream names
appear nowhere in `crates/` or `bin/`; of those, 37 are opcodes upstream actually builds and
sends.** The other 96 are enum entries never constructed in 1.12 — obsolete slots, warden, debug,
billing/minigame — and are correctly absent.

**Why the campaign did not find this.** The handler-dispatch sweep (batches 4/10/11/12) is
explicitly complete over "every opcode-handler file with real surface" — that is the **inbound**
`CMSG` side. An outbound `SMSG` the server never sends leaves **no handler to audit and no divergent
line of code**: it is an absence, and absences are invisible to a sweep that reads what exists. The
file-level coverage measured earlier today (`COVERAGE_upstream_tree_2026-08-05.md`) could not see it
either — the sending code lives in files that *are* ported and *are* referenced. It needed a
detector at opcode granularity, which is what this report is.

# Findings

## F1: 37 outbound opcodes upstream sends are never sent by this port [severity: major]

Grouped by what a player loses. All 37 verified as constructed upstream, not merely enumerated.

**Combat feedback the client renders as an error (3).** `SMSG_ATTACKSWING_CANT_ATTACK`,
`SMSG_ATTACKSWING_DEADTARGET`, `SMSG_ATTACKSWING_NOTSTANDING`. Upstream tells the client *why* a
swing was refused; this port refuses in silence, so the client shows nothing.

**Pet feedback (6).** `SMSG_PET_BROKEN`, `SMSG_PET_CAST_FAILED`, `SMSG_PET_DISMISS_SOUND`,
`SMSG_PET_MODE`, `SMSG_PET_NAME_INVALID`, `SMSG_PET_TAME_FAILURE`. Note the campaign already found
`CMSG_PET_CAST_SPELL` bypassing cooldowns entirely; the failure reply is the other half.

**Quest refusals (3).** `SMSG_QUESTGIVER_QUEST_FAILED`, `SMSG_QUESTGIVER_QUEST_INVALID`,
`SMSG_QUESTLOG_FULL`.

**Combat-log lines (4).** `SMSG_PARTYKILLLOG`, `SMSG_ENCHANTMENTLOG`, `SMSG_SPELLINSTAKILLLOG`,
`SMSG_SPELLORDAMAGE_IMMUNE`.

**Instancing (3).** `SMSG_RAID_INSTANCE_MESSAGE`, `SMSG_UPDATE_INSTANCE_OWNERSHIP`,
`SMSG_UPDATE_LAST_INSTANCE`. **Directly adjacent to the instancing arc that just landed**
(`instancing__MapPersistentStateMgr#F3/#F5/#F7`) — a party now gets a real shared binding but is
never told about it.

**Group / party (3).** `SMSG_GROUP_UNINVITE`, `SMSG_PARTY_MEMBER_STATS_FULL`,
`SMSG_INVALIDATE_PLAYER`.

**The rest (15).** `SMSG_SPELL_UPDATE_CHAIN_TARGETS` (the question that started this — 247 live
spells carry the `0x04` attribute that gates it), `SMSG_OPEN_CONTAINER` (which upstream commit
`cf92f1748` implements, so it is also a pending carry), `SMSG_SPIRIT_HEALER_CONFIRM`,
`SMSG_DISPEL_FAILED`, `SMSG_FISH_ESCAPED`, `SMSG_AUCTION_REMOVED_NOTIFICATION`,
`SMSG_BATTLEGROUND_PLAYER_JOINED`, `SMSG_BATTLEGROUND_PLAYER_LEFT`, `SMSG_CHAT_RESTRICTED`,
`SMSG_CHARACTER_LOGIN_FAILED`, `SMSG_ITEM_TIME_UPDATE`, `SMSG_RAID_GROUP_ONLY`,
`SMSG_EXPECTED_SPAM_RECORDS`, plus `SMSG_WARDEN_DATA` and
`SMSG_GAMEOBJECT_SPAWN_ANIM_OBSOLETE` which are **correctly absent** (do-not-port and obsolete).

So the actionable set is **35**.

- Reachability: not measured per opcode. Each needs its own count before it is worth scheduling —
  `SMSG_SPELL_UPDATE_CHAIN_TARGETS` has 247 gating spells (measured); the others do not yet.
- Suggested approach: these are **not** one batch. Each is a small independent build with a known
  layout, and several already have an owning report (pets, quests, instancing, battlegrounds).
  File them against those reports rather than as one omnibus.
- Owner slice: `crates/world-core/src/world.rs` (the port's convention is a pure
  `fn …_body() -> Vec<u8>` plus a file-local `const SMSG_*: u16` and `send_raw`).
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-opcodes @6b4208caa, merged to main): Re-measured at this HEAD: of the 37, only 7 were still never sent (everything else was built by earlier batches or is dead upstream). Six are now built. (1) SMSG_SPELL_UPDATE_CHAIN_TARGETS is sent from start_spell_channel (commit 0e3d8904). (2) SMSG_SPIRIT_HEALER_CONFIRM: the gossip SPIRITHEALER arm now has the healer cast 17251 for the ghost, and its dummy arm asks the ghost to confirm. Before, the click resurrected straight away (c7ce7dfb). (3) SMSG_AUCTION_REMOVED_NOTIFICATION goes to an online high bidder when the seller cancels (9f31bc47). (4) SMSG_ITEM_TIME_UPDATE is sent at login and when a fresh timed item is stored (e0acfb8b). (5) SMSG_CHARACTER_LOGIN_FAILED: NO_CHARACTER plus a kick when the character cannot be loaded, and FAILED/DUPLICATE for a login sent from in-world; adds WorldHandle::is_online (985951f9). (6) SMSG_PET_DISMISS_SOUND through the new SEC_MODERATOR command .debug play petdismiss (baf8c736). The seventh, SMSG_CHAT_RESTRICTED, is listed under not_fixed. The login-failed glue in server.rs is covered only through its wire builder and decision function. The e2e harness is #[ignore]d. Test: world::tests::a_targeted_is_channeled_spell_announces_its_chain_targets, world::tests::an_untargeted_channel_announces_no_chain_targets, wire server::cooldowns::tests::the_chain_target_list_is_full_width_counted_and_capped_at_32, world::gossip_state::tests::the_spirit_healer_option_asks_the_ghost_to_confirm, world::auction_state::tests::a_cancel_tells_the_online_high_bidder_the_auction_was_removed, world::tests::logging_in_sends_each_timed_items_countdown, world::tests::a_stored_timed_item_sends_its_countdown, wire server::login_session::tests::a_refused_login_names_its_reason, world::tests::debug_play_petdismiss_plays_the_sound_where_the_gm_stands, commands::tests::debug_leaves_parse_at_administrator.

## F2: `TalkedToCreature` is unported, so a gossip row that should credit a quest does not [severity: minor]
- Resolution: questgiver_ops::talked_to_creature ports Player::TalkedToCreature; the engine caller is gossip_state::gossip_select's action_menu_id < 0 arm, and ScriptCtx::talked_to_creature replaced the kill_credit stand-in in desolace.rs (Kodo Roundup) and garments.rs. Test: a_conversation_ending_gossip_row_credits_the_creature_it_was_read_from.

Filed 2026-08-05 while closing `#F1`'s findings #4 and #6. Found by asking whether the unported
`npc_innkeeper` script mattered; it does not, but the mechanism behind it does.

- C++: talk-credit is **data-driven, not script-driven**. `Player::OnGossipSelect`'s
  `GOSSIP_OPTION_GOSSIP` arm answers a **negative** `action_menu_id` with two calls —
  `m_playerMenu->CloseGossip()` *and* `TalkedToCreature(pSource->GetEntry(), pSource->GetObjectGuid())`
  (classic/src/game/Entities/Player.cpp:11829-11833). `TalkedToCreature` (:13670) walks the quest log
  and advances any `QUEST_SPECIAL_FLAG_KILL_OR_CAST | QUEST_SPECIAL_FLAG_SPEAKTO` objective whose
  `ReqCreatureOrGOId[j]` matches the creature, sending `SendQuestUpdateAddCreatureOrGo` and
  completing the quest when it fills.
- Rust: `gossip_state::gossip_select`'s matching arm calls `close_gossip` and stops. There is no
  `TalkedToCreature` equivalent anywhere in the port — `rg 'TalkedToCreature|talk_credit'` over
  `crates/` and `bin/` returns nothing.
- Difference: a gossip row that upstream treats as "you have now spoken to me, quest objective
  advanced" closes the window here and credits nothing.
- Reachability, measured 2026-08-05 against the live database:
  ```sql
  -- rows carrying the negative action, and the creatures that can reach one
  SELECT count(*) FROM vanilla.gossip_menu_option WHERE action_menu_id < 0;             -- 201
  -- transitively, walking the menu graph from each creature's top-level menu
  WITH RECURSIVE reach(entry, menu) AS (
      SELECT entry, gossipmenuid FROM vanilla.creature_template WHERE gossipmenuid <> 0
    UNION
      SELECT r.entry, o.action_menu_id::int FROM reach r
      JOIN vanilla.gossip_menu_option o ON o.menu_id = r.menu WHERE o.action_menu_id > 0)
  SELECT count(DISTINCT r.entry) FROM reach r
    JOIN vanilla.gossip_menu_option o ON o.menu_id = r.menu WHERE o.action_menu_id < 0;  -- 146
  ```
  **201 rows, 146 creatures — and ZERO quests.** No quest objective (`reqcreatureorgoid > 0`) names
  any of those 146 creatures, even transitively. So the defect is real but currently unreachable:
  it is a latent hole that a single content row would open, not a live one.
- Not to be confused with `npc_innkeeper` being unported, which is what led here and is a non-issue:
  **0** `creature_template` rows carry `scriptname = 'npc_innkeeper'`, out of 398 that name any
  script at all. The script's other two contributions (Hallow's End trick-or-treat, the "what can I
  do at an inn?" flavour row) are equally unreachable for the same reason.
- Owner slice: `crates/world-core/src/world/gossip_state.rs` (the call) +
  `crates/world-core/src/quests.rs` (the credit walk).
- Suggested fix — verify the premise first: the objective match is on the SPEAKTO/KILL_OR_CAST
  special flags, which upstream computes internally rather than reading from a column, so porting
  this means porting that derivation too. Do not assume `reqcreatureorgoid > 0` alone is the gate.

## F3: A name-diff on WorldPacket construction misses every table-driven and ternary-picked send; 4 of the server-driven movement opcodes it hid are now sent [severity: major]

Restored from the ledger row; this heading was lost when the report was rewritten.

- Evidence: Re-derived 2026-08-06 from f8efc705 by TWO enumerations, not one. Constructed-site grep (`WorldPacket x(SMSG_`/`Initialize(`/`SetOpcode(`) over src/{game,shared,mangosd,realmd,framework} gives 261 and reproduces F1's answer; grep for ANY SMSG_ reference outside Opcodes.h/.cpp gives 313. The 52-name difference is the blind spot: opcodes chosen from a TABLE (`Unit.h`'s SetSpeed2Opc_table) or a TERNARY (`state ? SMSG_SPLINE_MOVE_ROOT : SMSG_SPLINE_MOVE_UNROOT`) are never syntactically constructed. F1's `modules/` inclusion was also unsound: SMSG_SPLINE_MOVE_SET_FLYING/UNSET_FLYING are constructed ONLY in modules/PlayerBots/playerbot (a third-party module, and 1.12 has no flight), so they are not core gaps. Reverse checks both ran clean: zero wire::opcodes constants are declared-but-unreferenced, and all 22 port-only SMSG_ tokens are prefix artifacts of typed-crate submodule names (SMSG_*_OPCODE, SMSG_SPELL_GO_C), not wrong-opcode bugs. One raw hex opcode literal survives, `0x00EE` (MSG_MOVE_HEARTBEAT) at bin/vanilla-world/src/server.rs in the speed-ack relay -- same shape as F1's 0x269, not yet moved into wire::opcodes. Built (4 opcodes, all hand-assembled -- wow_world_messages has NO vanilla message for any of them, only opcode_to_name rows): SMSG_FORCE_RUN_BACK_SPEED_CHANGE 0x0E4 + SMSG_SPLINE_SET_RUN_BACK_SPEED 0x2FF (Aura::HandleAuraModDecreaseSpeed refreshes MOVE_RUN + MOVE_RUN_BACK + MOVE_SWIM; the port had only two of the three, so a snared target backpedalled at the full 4.5 yd/s -- 275 live slow spells), and SMSG_SPLINE_MOVE_ROOT 0x31A + SMSG_SPLINE_MOVE_UNROOT 0x304 (Unit::SetRoot's !IsClientControlled arm; the port's root broadcast was gated behind `if unit.is_player()` with no else, so a rooted creature told nobody -- 147 live root spells). The port had TALKED ITSELF OUT of the run-back arm in a comment at the aura dispatch: 'MOVE_RUN_BACK takes no aura arm in UpdateSpeed at all, so its rate never moves'. True of the switch, false of the function -- the slow is applied AFTER the switch closes, to whichever move type was asked for. Also fixed while here: the 191 USE_NORMAL_MOVEMENT_SPEED cap is a MOVE_RUN/MOVE_SWIM-only arm of UpdateSpeed's second switch, so it is now gated by move type (live spell 31565 carries it at +2 = a 3 yd/s ceiling, which would have capped a backpedal to 0.667). speed_aura_kinds' primary became Option<u32> so RUN_BACK can fold nothing -- a `0` primary would have matched every UNUSED effect slot, which also reads 0. 11 mutations, zero survivors.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b6-opcodes @6b4208caa, merged to main): Re-ran the any-reference diff. The movement opcodes the name diff hid and that are still unsent are: the walk half of SetSpeed2Opc_table, swim-back and turn-rate, SPLINE_MOVE_SET_WALK_MODE/RUN_MODE, START/STOP_SWIM, and MONSTER_MOVE_TRANSPORT. Built: (a) The walk-speed pair. `.modify aspeed` now moves walk, run and swim, `.modify swim` only swim, and `.modify bwalk` only the backpedal (upstream Level1.cpp). The port had pointed all three at the run multiplier. refresh_walk_speed sends SMSG_FORCE_WALK_SPEED_CHANGE and SMSG_SPLINE_SET_WALK_SPEED (bd3f6226). (b) Creature::SetWalk walk/run-mode broadcasts. MotionMaster now tracks MOVEFLAG_WALK_MODE, written by spline launches and by SetWalk. Every SetWalk path goes through set_creature_ooc_run, which broadcasts SET_WALK_MODE/SET_RUN_MODE only on a real flip (f54a0d47). The other opcodes are listed under not_fixed. Test: world::tests::each_modify_speed_command_moves_its_own_move_types, world::tests::set_walk_announces_only_a_real_flip_of_the_walk_flag.

## Corrections from the specs, 2026-08-05 — the 35 is an OVERCOUNT

Four spec passes over these opcodes returned corrections that change the list materially. Recorded
before anyone schedules from the table above.

**Two are not absences at all — they are WRONG OPCODES already live:**

1. **Quest failure sent the timer packet on both arms.** `fail_player_quest` sent
   `SMSG_QUESTUPDATE_FAILEDTIMER` (0x197) unconditionally; upstream's `Player::FailQuest` forks on
   `QUEST_SPECIAL_FLAG_TIMED` and sends `SMSG_QUESTGIVER_QUEST_FAILED` (0x192) otherwise. Every
   script-failable quest on this data carries `limittime = 0`, so it was wrong 100% of the time.
   **FIXED 2026-08-05.**
2. **`CMSG_REQUEST_PARTY_MEMBER_STATS` is answered with 0x07E where upstream sends 0x2F2**
   (`SMSG_PARTY_MEMBER_STATS_FULL`), with a mask-driven body where upstream writes fields
   unconditionally, and the offline arm dropped entirely.

**Five should NOT be built:**

- `SMSG_PET_CAST_FAILED` (0x138) — **dead code upstream**: `Unit::SendPetCastFail` has zero callers.
  1.12 routes pet cast failures through `SMSG_CAST_RESULT`, which this port already models. The real
  gap is that five pet-cast rejection branches send no cast result at all.
- `SMSG_ATTACKSWING_NOTSTANDING` (0x147) — **dead code upstream**: `SendAttackSwingNotStanding` has
  zero callers and `enum SwingErrors` has no such member. Reach zero.
- `SMSG_ATTACKSWING_DEADTARGET` (0x148) — **unreachable upstream** by construction
  (`SetDeathState` → `CombatStop`, and `CanAttackNow` refuses a corpse). It is reachable in the PORT
  only because death teardown runs on a 500 ms beat while swings run at 50 ms — a scheduling
  divergence, not a missing packet.
- `SMSG_INVALIDATE_PLAYER` — needs `AT_LOGIN_RENAME`, which nothing sets. 0 of 21,813.
- `SMSG_PET_TAME_FAILURE` — blocked: no cast-time gate exists, and a send inside `tame_creature` is
  unreachable by construction because that function runs only after the tame is approved.

**Three have zero reach today** and should not be scheduled on impact: `SMSG_QUESTLOG_FULL` (max
quests held is 13), `SMSG_PET_BROKEN` (all 312 live pets sit at loyalty 6), and the `reserved_name`
/ `character_stable` arms (both tables empty).

**And my framing of the instancing three was simply wrong.** They are not "the client-facing half of
the binding" — the port already sends `SMSG_INSTANCE_SAVE_CREATED` and `SMSG_RAID_INSTANCE_INFO`,
and the three filter on `perm`, so they say nothing about the group or soft-5-man binds `#F3`/`#F5`
created. `SMSG_RAID_INSTANCE_MESSAGE` is the pre-reset warning ladder and needs new edge-triggered
crossing state, not a send.

**Three of these are behaviour gaps wearing a packet's clothes**, and are the higher-value work:
`SMSG_ATTACKSWING_CANT_ATTACK` is really "`try_melee_swing` never calls `can_attack`, so a target
that turns friendly mid-fight keeps taking damage"; `SMSG_SPELLORDAMAGE_IMMUNE` is really "six
periodic/leech/energize/heal/power-burn paths have no immunity check at all"; and
`SMSG_PARTY_MEMBER_STATS_FULL` is the wrong-opcode bug above.

Two same-name/different-value traps found in passing: `CMSG_GROUP_UNINVITE` is `0x075` while
`SMSG_GROUP_UNINVITE` is `0x077`; and `CreatureStaticFlags::TAMEABLE` is `0x10` while
`CreatureTypeFlags::TAMEABLE` is `0x1` — picking the wrong one gives 0 reach instead of 597.

# Method, reproducible

```sh
# upstream: named, and actually constructed
rg -o 'SMSG_[A-Z0-9_]+' src/game --no-filename | sort -u                       # 376
rg -o 'WorldPacket\s+\w+\(\s*(SMSG_[A-Z0-9_]+)|data\.Initialize\(\s*(SMSG_[A-Z0-9_]+)' \
   -r '$1$2' src/game --no-filename | sort -u                                   # 256
# port
rg -o 'SMSG_[A-Z0-9_]+' crates/ bin/ --no-filename | sort -u                    # 281
```
Then `comm -23` the upstream names against the port names, and intersect with the constructed set.

**Two traps, both hit while producing this.** A `cd` into the oracle left the second `rg` running
there, so the port's set came back as 0 and the gap looked like 376 — a result that extreme is a
bug in the measurement, not a discovery. And "named" is not "sent": the first pass reported 133,
which overstates the real gap by 3.6x. Always intersect with the constructed set.
