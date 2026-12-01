---
area: handlers — opcode dispatch coverage
slice: Opcodes.cpp opcode table (handler dispatch coverage)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (frontmatter added 2026-08-03 — this report declared findings with no frontmatter, so neither status check could ever fire on it; the status is derived from its own findings, re-derive if you touch them. 2026-08-06: F23 FIXED — `0x274 CMSG_STABLE_REVIVE_PET` is declared in `crates/wire/src/opcodes.rs` and consumed by `read_client_message`, so no client-sendable opcode reaches the unhandled fallthrough)
checked: 2026-08-03
---

# Dispatch coverage — client opcodes (closed-table audit)

2026-08-01. Every row of upstream's closed dispatch table `OpcodeHandler opcodeTable[NUM_MSG_TYPES]`
(`classic/src/game/Server/Opcodes.cpp:25-853`) checked against this port. Third and last of the
closed-table audits, after `DISPATCH_COVERAGE_EFFECTS.md` and `DISPATCH_COVERAGE_AURAS.md`.

Unlike effects and auras, an unhandled opcode here is *not* silent: it reaches the fallthrough at
`bin/vanilla-world/src/server.rs:3296` and logs `unhandled in-world opcode` (or
`server.rs:439 unhandled opcode` at char-select). So dispatch coverage alone is checkable from the
logs. What is **not** checkable that way is the second axis this report adds: an opcode can be
dispatched and still be **wrong on the wire**, because the port deliberately keeps `crates/wire`
against the gtker `wow_world_messages` typed crate, whose 1.12 models have diverged from
cmangos-classic in several places.

Oracle: `../mangos-classic`.
Typed crate under audit: `wow_world_messages-0.3.0` (`~/.cargo/registry/src/index.crates.io-*/`).

**Fix pass 5 2026-08-02 — status: PARTIAL (the four world.rs-blocked opcodes closed; F20 re-aimed).**
A pass owning `crates/world-core/src/{world.rs,entities.rs,world/questgiver_ops.rs}` +
`bin/vanilla-world/src/server.rs` worked F4, F5, F6, F8 and F20. **F4, F5, F6 and F8 are FIXED** —
the four rows fix pass 4 correctly re-verified as blocked on world.rs. Only `0x274` (F23, blocked on
`crates/wire`) is still unhandled, so this table's dispatch axis is **297 / 298**. Three claims were
corrected or extended while fixing: (a) F5's missing divider is written in **two** upstream places,
not one — `HandleQuestgiverAcceptQuestOpcode`'s `PARTY_ACCEPT` arm (`QuestHandler.cpp:176`) is the
one that actually raises the box `CMSG_QUEST_CONFIRM_ACCEPT` answers, and the port had neither it nor
the `QUEST_PARTY_MSG_ACCEPT_QUEST` report-back at `:153`; (b) **F20's "it lives in world.rs" is
wrong** — `send_offer_reward` cannot fill `emotes` because `QuestTemplate` has no
`offerrewardemote*` columns, so the fix needs `crates/world-core/src/quests.rs` plus regenerated
`.sqlx/` data, and it would close F19's behavioural half at the same time; (c)
`UpdateFields.cpp`'s third column is a field **index** in hex, not a byte offset — the first draft of
the `PLAYER_SELF_RES_SPELL` golden test asserted `1224 * 4 == 0x4C8` and failed. **Two new findings**:
**F24** (the typed inbound `MSG_QUEST_PUSH_RESULT` rejects a byte upstream relays verbatim, blocked on
`crates/wire`) and **F25** (a suspected upstream bug in `GetResurrectionSpellId`'s priority guard,
replicated bug-for-bug). A **bot regression was caught inside the F5 change** and fixed with it: a
divider handed to a server-side bot would never clear, BUSY-locking every later share to it — the
reference's playerbot build splits on exactly this, so a bot recipient now accepts immediately
instead. Verification ran against a pristine `git archive HEAD` tree carrying only this pass's files,
because concurrent passes left `crates/world-core/src/spells.rs` non-compiling in the shared tree
(`spells::stacks_across_casters` referenced but absent): clean `cargo fmt --check`, clean
`clippy -p world-core -p vanilla-world --all-targets -- -D warnings`, `1228 tests run: 1228 passed`
for world-core (HEAD baseline 1223 + this pass's 5) and `67 tests run: 67 passed` for vanilla-world.
Resolution: F25's guard is no longer replicated (U136, fixed in 497e445a), and F24's relayed byte is
kept as both oracles have it (see F24's resolution).

**Fix pass 4 2026-08-01 — status: PARTIAL (3 more opcodes closed, 4 findings re-verified as BLOCKED).**
A pass owning only `bin/vanilla-world/src/{server,gmticket,query}.rs` worked F4, F5, F6, F8, F16, F20.
**F16 is FIXED** — and its own "one-line wire-up to `gossip_state::close_gossip`" suggestion turned
out to be *wrong*: `PlayerMenu::CloseGossip` sends `SMSG_GOSSIP_COMPLETE` and does **not** clear the
menu (`ClearMenus` runs only from `~PlayerMenu`), so routing it through the port's menu-clearing
helper would have introduced a new divergence; the faithful port is an empty-bodied packet written
straight to the session, which needs no world.rs at all. **Two new findings** fell out of
re-walking the "Unhandled" table against HEAD (verification note: concurrent passes left
`crates/world-core` and `crates/content` non-compiling in the shared tree partway through, so the
final `cargo clippy -p vanilla-world --all-targets -- -D warnings` and `cargo nextest run -p
vanilla-world` were re-run against a pristine `git archive HEAD` tree carrying only this pass's two
edited files — clean, and `66 tests run: 66 passed`): **F22 is FIXED** (`0x187` and `0x29B`, the two no-op
handlers, were still reaching the `unhandled in-world opcode` warning — the F18 precedent says
consuming them *is* the port), and **F23 is BLOCKED** on `crates/wire` (`0x274` has no typed variant
at all). **F4, F5, F6 and F8 are re-confirmed BLOCKED on `crates/world-core/src/world.rs`**, this
time by checking rather than inheriting the claim: F4 needs the `PLAYER_SELF_RES_SPELL` update field
(`UpdateFields.h:246`) that the port does not have; F5 and F6 both need the divider guid (`rg divider
crates/world-core/src` = 0 hits) and F6 additionally needs the cross-session route F9 built; F8 needs
a quest-slot swap over `Player::quest_log`. **F20 is not a code finding in this layer**: its layout
half is a refutation, and its behavioural half (`send_offer_reward`'s empty `emotes`) is world.rs.

**Fix pass 3 2026-08-01 — status: PARTIAL (1 more closed, 2 half-closed).** A pass owning
`crates/wire/` + `bin/vanilla-world/src/server.rs` worked the three `MovementInfo`-bearing movement
opcodes. **F11 is FIXED** end to end: `flag_ack!` decode in `read_movement_ack` plus the three
`MSG_MOVE_HOVER`/`MSG_MOVE_FEATHER_FALL`/`MSG_MOVE_WATER_WALK` relay rows, with golden byte tests
pinning both the ACK bodies and the relay frame. **F12 and F13 are PARTIAL**: their decodes landed in
`crates/wire` (`0x02CA` joins `is_movement_opcode`/`movement_message`; `0x02D1` gets a plain-guid +
`MovementInfo` arm), so both frames now parse with the corrected 1.12 `ONTRANSPORT` layout instead of
the gtker model — but the *behaviour* halves need `crates/world-core/src/world.rs`, which this pass
did not own: F12 needs `MapCommand::Move.relay` to become `Option<(u16, Vec<u8>)>` (upstream runs the
position update and then `return`s before the broadcast, which the mandatory relay tuple cannot
express), and F13 needs a `MoveNotActiveMover` command using the existing `MapState::client_mover`
plus the taxi-flight gate. All five opcode numbers were re-read from `Opcodes.h` before editing and
all five were correct. **One new finding (F21)** fell out of the byte-verification: `fallTime` is a
`uint32` upstream and an `f32` in the dependency's `MovementInfo` — byte-identical on today's
traffic, uninterpretable as a value.

**Fix pass 2 2026-08-01 — status: PARTIAL (7 more findings closed).** A second pass owning
`crates/world-core/src/world.rs` *and* `bin/vanilla-world/src/server.rs` unblocked and **FIXED**
F3, F7, F9, F10, F14, F15 and F17 — the seven that pass 1 could only spec. Each got a `MapCommand`
+ `MapHandle` method + map-task handler in world.rs and a one-arm dispatch in server.rs; F9 also got
a `WorldCommand` because its packet goes to another player's session. F11, F12 and F13 remain
**BLOCKED** on `crates/wire/src/lib.rs` (all three carry a `MovementInfo`, which this port never lets
the gtker model decode) — their specs are unchanged and were re-verified against `Opcodes.h`.
**Three more claims corrected while fixing** (see the individual findings): F15's "to the set,
*self included*" (refuted — `Player::SendMessageToSet` overrides the base and excludes self on
`false`), F9's `CHAT_MSG_IGNORED` value and packet shape (`0x16`, and the ignoring player's *name*
rides `BuildChatPacket`'s `message` slot), and F3's timestamp accumulate (stock-build dead state).
Fixing F17 also exposed a live bug in the code it wires up — see its Resolution.

**Fix pass 1 2026-08-01 — status: PARTIAL (dispatch layer only).** A pass scoped to
`bin/vanilla-world/src/server.rs` worked F3, F7, F9, F10, F11, F12, F13, F14, F15, F17, F18.
**F18 is FIXED**; the other ten are **BLOCKED** on shared files (`crates/world-core/src/world.rs`
for a `MapCommand` + `MapHandle` method, `crates/wire/src/lib.rs` for the three `MovementInfo`
bodies) and each now carries the exact change required, written against the re-read C++. The
structural reason is uniform: this dispatch layer can only translate a decoded opcode into an
existing `MapHandle` call, and `impl MapHandle` (world.rs:6938-8435) exposes **no** command for any
of these opcodes and no generic "broadcast to the set" or "send to another player's session" entry
point — so anything expressible here would have been a stub, which this repo bans. Two audit claims
were corrected in passing: F17's "only upstream path that makes a faction visible" (refuted —
`HandleSetSelectionOpcode` does the same) and F18's "reaches the anticheat module" (refuted for the
stock build — it reaches a no-op).

## Headline

| | count |
|---|---|
| Table rows (`NUM_MSG_TYPES`) | 828 |
| Excluded — `Handle_ServerSide` | 360 |
| Excluded — `Handle_NULL` | 167 |
| Excluded — `Handle_Deprecated` | 1 |
| Excluded — `STATUS_NEVER` with a real handler (`Handle_EarlyProccess`) | 2 |
| **Total excluded** | **530** |
| **Real client-sendable** | **298** |
| handled (at audit time) | **276** |
| unhandled (at audit time) | **22** |
| handled after fix pass 1 (F18) | **277** |
| handled after fix pass 2 (F3, F7, F9, F10, F14, F15, F17) | **284** |
| handled after fix pass 3 (F11 ×3, F12, F13) | **289** |
| handled after fix pass 4 (F16, F22 ×2) | **292** |
| handled outside this report (`0x04A`, via `handlers__MiscHandler#F8`) | **293** |
| handled after fix pass 5 (F4, F5, F6, F8) | **297** |
| handled after fix pass 6 (F23) | **298** |
| **unhandled after fix pass 6** | **0** |
| handled but with a proven wire-layout defect | 3 (1 unmitigated, 2 already routed around) |

`not-applicable`: **zero**. Nothing below is excused on rarity. `docs/porting/M4I_AUDIT.md` and
`docs/porting/UPSTREAM_SYNC.md` were both searched for a recorded divergence covering any of the 22
unhandled opcodes (including Warden / anticheat) and **none exists** — there is no "Missing — owners"
row and no "Intentional divergences" entry for any opcode in this table.

### What the exclusion filter removes, and why

- `Handle_ServerSide` (360) — the row is an `SMSG_*` the server *emits*; the client never sends it.
- `Handle_NULL` (167) — no handler at all in 1.12: debug/GM/obsolete opcodes (`CMSG_BOOTME`,
  `CMSG_CREATEMONSTER`, `CMSG_FORCEACTION`, the `*_OBSOLETE` family, …). 165 of them are also
  `STATUS_NEVER`; the two that are not are listed below.
- `Handle_Deprecated` (1) — `0x126 CMSG_SET_FACTION_CHEAT` (`STATUS_NEVER`, `Opcodes.cpp:322`).
- Two rows carry `STATUS_NEVER` *and* a real handler because they are consumed by `WorldSocket`
  before the table is ever indexed: `0x1DC CMSG_PING` and `0x1ED CMSG_AUTH_SESSION`, both
  `Handle_EarlyProccess`. **Both are in fact handled by this port** (`server.rs:393` ping +
  over-speed guard, `server.rs:204 authenticate`), so counting them back in gives 278 / 300.

Two rows are excluded by handler while still `STATUS_LOGGEDIN` — a client *can* send them, upstream
just does nothing with them, so porting them means porting nothing:

| opcode | name | why |
|---|---|---|
| `0x009` | `CMSG_TELEPORT_TO_UNIT` | `Handle_NULL` in 1.12 |
| `0x070` | `CMSG_GROUP_CANCEL` | `Handle_NULL` in 1.12 |

## Unhandled — every one of the 22

Ordered by consequence. "C++" is the handler body as read, not inferred from the name. **As of fix
pass 5 exactly one row of this table is still unhandled** — `0x274` (F23), which has no typed variant
at all and is blocked on `crates/wire`. Fix pass 4 left five; pass 5 closed `0x2B3` (F4), `0x19B`
(F5), `0x276` (F6) and `0x193` (F8). The table is kept as filed, with the per-row verdicts living in
the findings below.

| opcode | name | C++ handler | what upstream does | why it matters |
|---|---|---|---|---|
| `0x2CE` | `CMSG_MOVE_TIME_SKIPPED` | `HandleMoveTimeSkippedOpcode` (`MovementHandler.cpp:777`) | Reads `guid + u32 timeSkipped`, adds it to the mover's `m_movementInfo.stime`/`ctime`, feeds `m_anticheat->TimeSkipped`, then relays `MSG_MOVE_TIME_SKIPPED` (packed guid + delta) to everyone except the sender. | The client sends this whenever its own clock jumps (alt-tab, load stall, lag spike). Without it the server's copy of the mover's movement timestamps drifts permanently against the client's, which is the input to every subsequent movement-timestamp comparison. Already filed as `MOVEMENT_SWEEP#F1` / `movement__MovementHandler#F3` — still ACTIVE at HEAD (`rg TIME_SKIPPED bin crates` = 0 hits). |
| `0x2B3` | `CMSG_SELF_RES` | `HandleSelfResOpcode` (`SpellHandler.cpp:554`) | If `PLAYER_SELF_RES_SPELL` is set, casts that spell on self and clears the field. | This is the "Accept" button on the Soulstone / Reincarnation / Ankh release popup. The port implements the *effect* (`SPELL_EFFECT_SELF_RESURRECT` 94 → `resurrect_ops::self_resurrect`, `world.rs:22493`) but has **no `PLAYER_SELF_RES_SPELL` field at all** (`rg SELF_RES_SPELL crates bin` = 0 hits) and no opcode arm, so the whole player-facing self-res flow is unreachable: a dead warlock with a soulstone gets no popup and, if the client sends the opcode anyway, nothing happens. |
| `0x19B` | `CMSG_QUEST_CONFIRM_ACCEPT` | `HandleQuestConfirmAccept` (`QuestHandler.cpp:466`) | For a `QUEST_FLAGS_PARTY_ACCEPT` quest: resolves `GetDividerGuid()` to the sharer, checks party (or raid, if `IsAllowedInRaid`) membership, `CanAddQuest` → `AddQuest(pQuest, nullptr)` (nullptr so the DB script does not double-run), then clears the divider. | Group/escort quests flagged `PARTY_ACCEPT` cannot be accepted at all. The port has no divider-guid model: `push_quest_to_party` (`world.rs:49573`) routes accept through `questgiver_accept_quest` giver-agnostically and never sets a divider, so the confirm round-trip has nothing to answer. |
| `0x276` | `MSG_QUEST_PUSH_RESULT` | `HandleQuestPushResult` (`QuestHandler.cpp:613`) | Reads `guid + u8 msg` from the *sharee*, forwards `MSG_QUEST_PUSH_RESULT{guid, msg}` to the divider (the sharer), clears the divider. | The port **sends** this opcode (`world.rs:49633`) but never receives it, so quest sharing is one-way: the sharer sees the server's own eligibility verdict and never sees the groupmate's actual accept/decline. |
| `0x102` | `CMSG_EMOTE` | `HandleEmoteOpcode` (`ChatHandler.cpp:789`) | Reads `u32 emote`; drops it if dead or `UNIT_FLAG_PREVENT_ANIM`; restricts to `EMOTE_ONESHOT_NONE` / `EMOTE_ONESHOT_WAVE`; `InterruptSpellsAndAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ANIM_CANCELS)`; `HandleEmoteCommand`. | Distinct from the handled `CMSG_TEXT_EMOTE` (`server.rs:2705`). This is the client's hardcoded wave/none animation path *and* the only place `AURA_INTERRUPT_FLAG_ANIM_CANCELS` fires from an emote — so an aura that should break on an animation never breaks. |
| `0x193` | `CMSG_QUESTLOG_SWAP_QUEST` | `HandleQuestLogSwapQuest` (`QuestHandler.cpp:421`) | Reads two `u8` slots, validates `!=` and `< MAX_QUEST_LOG_SIZE`, `Player::SwapQuestSlot`. | Dragging a quest to reorder the quest log does nothing, and the reorder is persisted state (the slot index is what the client's tracker keys on). No `SwapQuestSlot` equivalent exists in the port. |
| `0x225` | `CMSG_CHAT_IGNORED` | `HandleChatIgnoredOpcode` (`ChatHandler.cpp:900`) | Reads the ignorer's guid, builds a `CHAT_MSG_IGNORED` chat packet naming the sender and sends it back to *the player who was ignored's* session. | The "You are being ignored" feedback never reaches a whisperer. The port implements the ignore list itself (`CMSG_ADD_IGNORE` at `server.rs:2445`) but not the client-driven notification half. |
| `0x1F2` | `MSG_TABARDVENDOR_ACTIVATE` | `HandleTabardVendorActivateOpcode` (`NPCHandler.cpp:52`) | `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TABARDDESIGNER)` then `SendTabardVendorActivate(guid)`. | The port only ever *emits* this opcode, from the gossip option (`gossip_state.rs:962`). A client that sends the request directly — which it does when re-opening the designer without re-running gossip — gets no panel. |
| `0x2D1` | `CMSG_MOVE_NOT_ACTIVE_MOVER` | `HandleMoveNotActiveMoverOpcode` (`MovementHandler.cpp:491`) | Reads `old_mover_guid + MovementInfo`; errors if the player is still client-controlled and the mover matches; otherwise, if not taxi-flying, adopts the `MovementInfo` as the player's own. | The mover hand-back at the end of a charm/possess/vehicle-like control. The port never adopts the returned `MovementInfo`, so the player's server-side position after relinquishing control is whatever it was before the control started. Note this body carries a `MovementInfo` and `crates/wire` does **not** claim it, so the gtker `ONTRANSPORT` mis-model would apply if it were dispatched — see the wire table. |
| `0x26A` | `CMSG_SET_ACTIVE_MOVER` | `HandleSetActiveMoverOpcode` (`MovementHandler.cpp:475`) | Reads a guid, feeds the anticheat, and `sLog.outError`s if it disagrees with `GetMover()`. | Behaviourally a validation-only handler upstream, so the live cost is nil — but it is the client's half of the mover handshake, and its absence means the port has no mover-agreement check at all. |
| `0x0F6` | `CMSG_MOVE_HOVER_ACK` | `HandleMoveFlagChangeOpcode` (`MovementHandler.cpp:597`) | `guid + counter + MovementInfo + u32 isApplied`; `OrderAck`, `ProcessMovementInfo`, then relays `MSG_MOVE_HOVER` (packed guid + MovementInfo) to observers except the sender. | The ack for a server-applied hover. Unacked means observers never see the state change and the movement counter ordering is never validated. |
| `0x2CF` | `CMSG_MOVE_FEATHER_FALL_ACK` | `HandleMoveFlagChangeOpcode` (same) | Same shape; relays `MSG_MOVE_FEATHER_FALL`. | Same. Slow Fall / Levitate: the port has feather-fall senders but no ack path. |
| `0x2D0` | `CMSG_MOVE_WATER_WALK_ACK` | `HandleMoveFlagChangeOpcode` (same) | Same shape; relays `MSG_MOVE_WATER_WALK`. | Same. `gm_set_water_walk` / `creature_set_water_walk` send the state; nothing consumes the ack. |
| `0x2CA` | `CMSG_MOVE_FALL_RESET` | `HandleMovementOpcodes` (`MovementHandler.cpp:361`) | Parses the `MovementInfo` and runs the full `ProcessMovementInfo` position update, then **deliberately does not relay** ("CMSG opcode has no handler in client"). | Sent when a jump clips something on the way up. Upstream still takes the position update from it; the port drops the packet, so a jump-interrupt's corrected position is never applied. Note it is a movement opcode that `crates/wire`'s `is_movement_opcode` (`wire/src/lib.rs:819`) does **not** cover. |
| `0x171` | `CMSG_MOUNTSPECIAL_ANIM` | `HandleMountSpecialAnimOpcode` (`MovementHandler.cpp:516`) | Broadcasts `SMSG_MOUNTSPECIAL_ANIM{guid}` to the set (self included). | The mount-special key does nothing for a real player. Bots already have the emit path (`bot_ops.rs:2052`), so this is the player-side half of an already-ported behaviour. |
| `0x190` | `CMSG_QUESTGIVER_CANCEL` | `HandleQuestgiverCancel` (`QuestHandler.cpp:414`) | `CloseGossip()`. | Escaping out of a quest dialog leaves the server's gossip/menu state open. The port has `close_gossip` already (`gossip_state.rs`), so this is a one-line wire-up. |
| `0x13E` | `CMSG_SET_TARGET_OBSOLETE` | `HandleSetTargetOpcode` (`MiscHandler.cpp:367`) | `SetTargetGuid(guid)`, then `ReputationMgr::SetVisible(factionTemplateEntry)` for the target's faction. | Named `_OBSOLETE` but still `STATUS_LOGGEDIN` with a live handler in 1.12, and it is the **only** upstream path that makes a faction *visible* on target. Without it a faction the player has met only by targeting never appears in the reputation pane. |
| `0x04A` | `CMSG_PLAYER_LOGOUT` | `HandlePlayerLogoutOpcode` (`MiscHandler.cpp:313`) | Body is a bare `DEBUG_LOG` — upstream does nothing. | No-op parity. Listed for completeness; porting it means porting nothing. The real logout flow (`CMSG_LOGOUT_REQUEST` / `_CANCEL`) is handled at `server.rs:1141` / `:1178`. |
| `0x187` | `CMSG_QUESTGIVER_QUEST_AUTOLAUNCH` | `HandleQuestgiverQuestAutoLaunch` (`QuestHandler.cpp:527`) | Bare `DEBUG_LOG`. | No-op parity. |
| `0x29B` | `CMSG_CANCEL_GROWTH_AURA` | `HandleCancelGrowthAuraOpcode` (`SpellHandler.cpp:530`) | Body is literally `// nothing do`. | No-op parity. |
| `0x274` | `CMSG_STABLE_REVIVE_PET` | `HandleStableRevivePet` (`NPCHandler.cpp:912`) | `DEBUG_LOG("HandleStableRevivePet: Not implemented")`. | Upstream's own handler is a stub. Also the only real opcode in this table with **no typed variant** in `wow_world_messages` at all, so dispatching it would need a wire-crate decode. |
| `0x2E7` | `CMSG_WARDEN_DATA` | `HandleWardenDataOpcode` (`WorldSession.cpp:1330`) | `m_anticheat->WardenPacket(recv_data)` → `SessionAnticheat::WardenPacket` → `_warden->HandlePacket` (`game/Anticheat/module/libanticheat.cpp:1012`). | **Now dispatched — see F18** (the stock build routes it to a no-op, so consuming it is the port). Originally read as a whole subsystem (the anticheat module), not a handler. Reachability here is zero — the client only sends it in reply to a server Warden challenge the port never issues — but no porting doc records dropping it, so it is a gap by the faithful-port rule, not an exemption. |

### The three that matter most

1. **`0x2B3 CMSG_SELF_RES`** — with `PLAYER_SELF_RES_SPELL` absent from the port entirely, the
   Soulstone / Reincarnation / Ankh self-resurrect is unreachable from the client even though the
   spell effect behind it is fully ported.
2. **`0x19B CMSG_QUEST_CONFIRM_ACCEPT` + `0x276 MSG_QUEST_PUSH_RESULT`** — quest sharing is a
   half-circuit: the server offers and reports its own verdict, but a `PARTY_ACCEPT` quest can never
   be confirmed and the sharer never learns what the groupmate actually did.
3. **`0x2CE CMSG_MOVE_TIME_SKIPPED`** — the only movement opcode whose absence *accumulates*: every
   client clock jump permanently desynchronises the server's movement timestamps, and it is already
   on the ledger as ACTIVE.

## Wire-layout defects among the *handled* opcodes

This is the axis a dispatch-only check cannot see. Method: for all 298 real rows, the C++ handler's
`recv_data >> …` / `read_skip<T>` sequence was parsed into a byte width (comments stripped) and
compared against the gtker model's `read_inner` fixed-size assertion and field list. Three fixed-size
disagreements survived manual verification; every other row either agreed or was variable-length on
both sides.

| opcode | lane | the divergence | C++ proof | status |
|---|---|---|---|---|
| `0x318 CMSG_SET_WATCHED_FACTION` | **typed** (`server.rs:2038`) | C++ reads **`int32 repId`** — a signed reputation *list index*, `-1` = none. gtker reads a **`u16 Faction` enum** and asserts `body_size != 2` (`cmsg_set_watched_faction.rs:19-24`). The client's 4-byte body therefore fails `InvalidSize` on **every** send, so the dispatch arm at `server.rs:2038` is dead code. Wrong width (2 vs 4), wrong signedness, and wrong value space (a `Faction.dbc` id vs a rep-list index). | `CharacterHandler.cpp:1159-1164`: `int32 repId; recv_data >> repId; SetInt32Value(PLAYER_FIELD_WATCHED_FACTION_INDEX, repId);` | **UNMITIGATED** — see F1 |
| `0x125 CMSG_SET_FACTION_ATWAR` | **wire native** (`wire/src/lib.rs:886`, `read_faction_toggle:945`) | Same class: gtker reads `u16 Faction` + `u8 FactionFlag` (3 bytes); the wire is `u32 repListID` + `u8 flag` (5 bytes). | `CharacterHandler.cpp:1115-1122` | already routed around |
| `0x317 CMSG_SET_FACTION_INACTIVE` | **wire native** (`wire/src/lib.rs:889`) | Same: gtker 3 bytes vs the wire's `u32 replistid` + `u8 inactive` = 5. | `CharacterHandler.cpp:1168-1175` | already routed around |

Three further defects are real but are *robustness* rather than layout, and one is an outbound model
that the port already bypasses:

| opcode | lane | the divergence | status |
|---|---|---|---|
| `0x253 CMSG_TOGGLE_PVP` (+ `0x28F CMSG_GROUP_ASSISTANT_LEADER`, `0x2F3 CMSG_PET_SPELL_AUTOCAST`, `0x2EE CMSG_BATTLEMASTER_JOIN`) | typed | gtker decodes these bytes with `read_bool_u8`, which **`panic!`s** on any value that is not 0 or 1 (`wow_world_messages-0.3.0/src/util/functions/base.rs:36-43`). C++ reads a plain `uint8`/`bool` and treats any non-zero as true (`HandleGroupAssistantLeaderOpcode`: `group->SetAssistant(guid, (flag != 0))`). A crafted byte therefore aborts the connection task instead of parsing. `CMSG_TOGGLE_PVP` additionally rejects `body_size > 1` where `HandleTogglePvP` (`MiscHandler.cpp`) explicitly *toggles* on any size other than 1. | UNMITIGATED — see F2 |
| `0x20B CMSG_UPDATE_ACCOUNT_DATA` | wire native | gtker inflates the zlib blob *during parsing* with a `read_to_end(...).unwrap()` — a remote panic on a malformed blob. | already routed around (`wire/src/lib.rs:890-895`) |
| `0x258 CMSG_AUCTION_LIST_ITEMS` | wire native | gtker models `auction_quality` as an `ItemQuality` enum parsed with `(u32 as u8).try_into()?`, which fails the client's `0xFFFFFFFF` "any" sentinel — i.e. the **default, unfiltered** AH search. | already routed around (`wire/src/lib.rs:896-902`) |
| the 21 `MSG_MOVE_*` opcodes + the 9 `*_ACK`s | wire decode | gtker puts `MOVEFLAG_ONTRANSPORT` at `0x200`; the real 1.12 bit is `0x0200_0000`, so the typed reader never sees a vanilla client's transport block. | already routed around (`wire/src/lib.rs:35-40, 819-828, 1074`) |
| `0x188 SMSG_QUESTGIVER_QUEST_DETAILS` — the reply to handled `CMSG_QUESTGIVER_QUERY_QUEST` / `CMSG_QUESTGIVER_HELLO` | raw reply (`quests.rs:855 quest_details_body`) | gtker's `QuestItemReward` is `(item, item_count)` = **8 bytes**; the 1.12 wire and `PlayerMenu::SendQuestGiverQuestDetails` write `(id, count, DisplayInfoID)` = **12 bytes** (`GossipDef.cpp`, the `data << uint32(IProto->DisplayInfoID)` in both reward loops). Every field after the first reward shifts by 4 bytes per reward. | port emits correctly on the raw lane; the typed model stays unusable for **reading** — this is what a gtker-based reader (including the e2e harness) trips on |

### On `quests__QuestHandler#F5` (the calibration case)

`SMSG_QUESTGIVER_OFFER_REWARD` was checked field-by-field against
`PlayerMenu::SendQuestGiverOfferReward` (`GossipDef.cpp:432-505`):
`Guid npc, u32 quest_id, CString title, CString offer_reward_text, Bool32 auto_finish,
u32 emote_count + (delay, emote) pairs, u32 choice_count + (id,count,display) triplets,
u32 item_count + triplets, Gold money, u32 reward_spell, u32 reward_spell_cast`. The gtker vanilla
model (`smsg_questgiver_offer_reward.rs:11-27`) matches this **exactly**, including the 12-byte
`QuestItemRequirement` triplet and the `Bool32`. **So the "field order or widths do not match" hypothesis
in F5 is refuted for this specific message.** Two things are nevertheless true and were found here:

- The panic mechanism is a gtker defect in its own right — `read_bool_u32` `panic!`s rather than
  returning a parse error (`util/functions/base.rs:57-65`), so any drift upstream of the `Bool32`
  becomes a crash instead of an error.
- The *neighbouring* quest packet's model **is** wrong (`QuestItemReward` pairs vs the wire's
  triplets, above), which is exactly the shape of desync that lands garbage on a later `Bool32`.

I could not close F5 without running the e2e (out of scope for this read-only pass) — see
"Could not determine".

## Handled — all 276, with lanes and line references

Lane key: `typed` = decoded by the gtker `ClientOpcodeMessage`; `wire decode` / `wire native` =
parsed by `crates/wire` because the typed model is wrong; `raw reply` = the *response* is
hand-serialized rather than built from a typed model.

| opcode | name | C++ handler | lane | Rust |
|---|---|---|---|---|
| `0x008` | `CMSG_WORLD_TELEPORT` | `HandleWorldTeleportOpcode` | typed | server.rs:2175 |
| `0x036` | `CMSG_CHAR_CREATE` | `HandleCharCreateOpcode` | typed | server.rs:36, server.rs:416 |
| `0x037` | `CMSG_CHAR_ENUM` | `HandleCharEnumOpcode` | typed | server.rs:413 |
| `0x038` | `CMSG_CHAR_DELETE` | `HandleCharDeleteOpcode` | typed | server.rs:429 |
| `0x03D` | `CMSG_PLAYER_LOGIN` | `HandlePlayerLoginOpcode` | typed | server.rs:435 |
| `0x04B` | `CMSG_LOGOUT_REQUEST` | `HandleLogoutRequestOpcode` | typed | server.rs:1141 |
| `0x04E` | `CMSG_LOGOUT_CANCEL` | `HandleLogoutCancelOpcode` | typed | server.rs:1178 |
| `0x050` | `CMSG_NAME_QUERY` | `HandleNameQueryOpcode` | typed; raw reply (query.rs) | server.rs:1388 |
| `0x052` | `CMSG_PET_NAME_QUERY` | `HandlePetNameQueryOpcode` | typed | server.rs:3071 |
| `0x054` | `CMSG_GUILD_QUERY` | `HandleGuildQueryOpcode` | typed | server.rs:2269 |
| `0x056` | `CMSG_ITEM_QUERY_SINGLE` | `HandleItemQuerySingleOpcode` | typed; raw reply (query.rs) | server.rs:1125 |
| `0x05A` | `CMSG_PAGE_TEXT_QUERY` | `HandlePageTextQueryOpcode` | typed; raw reply (query.rs) | server.rs:978 |
| `0x05C` | `CMSG_QUEST_QUERY` | `HandleQuestQueryOpcode` | typed; raw reply (query.rs) | server.rs:961 |
| `0x05E` | `CMSG_GAMEOBJECT_QUERY` | `HandleGameObjectQueryOpcode` | typed; raw reply (query.rs) | server.rs:970 |
| `0x060` | `CMSG_CREATURE_QUERY` | `HandleCreatureQueryOpcode` | typed; raw reply (query.rs) | server.rs:1393 |
| `0x062` | `CMSG_WHO` | `HandleWhoOpcode` | typed | server.rs:2114 |
| `0x064` | `CMSG_WHOIS` | `HandleWhoisOpcode` | typed | server.rs:1114 |
| `0x066` | `CMSG_FRIEND_LIST` | `HandleFriendListOpcode` | typed | server.rs:2423 |
| `0x069` | `CMSG_ADD_FRIEND` | `HandleAddFriendOpcode` | typed | server.rs:2427 |
| `0x06A` | `CMSG_DEL_FRIEND` | `HandleDelFriendOpcode` | typed | server.rs:2436 |
| `0x06C` | `CMSG_ADD_IGNORE` | `HandleAddIgnoreOpcode` | typed | server.rs:2445 |
| `0x06D` | `CMSG_DEL_IGNORE` | `HandleDelIgnoreOpcode` | typed | server.rs:2454 |
| `0x06E` | `CMSG_GROUP_INVITE` | `HandleGroupInviteOpcode` | typed | server.rs:2044 |
| `0x072` | `CMSG_GROUP_ACCEPT` | `HandleGroupAcceptOpcode` | typed | server.rs:2053 |
| `0x073` | `CMSG_GROUP_DECLINE` | `HandleGroupDeclineOpcode` | typed | server.rs:2057 |
| `0x075` | `CMSG_GROUP_UNINVITE` | `HandleGroupUninviteOpcode` | typed | server.rs:2074 |
| `0x076` | `CMSG_GROUP_UNINVITE_GUID` | `HandleGroupUninviteGuidOpcode` | typed | server.rs:2083 |
| `0x078` | `CMSG_GROUP_SET_LEADER` | `HandleGroupSetLeaderOpcode` | typed | server.rs:2065 |
| `0x07A` | `CMSG_LOOT_METHOD` | `HandleLootMethodOpcode` | typed | server.rs:2103 |
| `0x07B` | `CMSG_GROUP_DISBAND` | `HandleGroupDisbandOpcode` | typed | server.rs:2061 |
| `0x081` | `CMSG_GUILD_CREATE` | `HandleGuildCreateOpcode` | typed | server.rs:2260 |
| `0x082` | `CMSG_GUILD_INVITE` | `HandleGuildInviteOpcode` | typed | server.rs:2278 |
| `0x084` | `CMSG_GUILD_ACCEPT` | `HandleGuildAcceptOpcode` | typed | server.rs:2287 |
| `0x085` | `CMSG_GUILD_DECLINE` | `HandleGuildDeclineOpcode` | typed | server.rs:2291 |
| `0x087` | `CMSG_GUILD_INFO` | `HandleGuildInfoOpcode` | typed | server.rs:2295 |
| `0x089` | `CMSG_GUILD_ROSTER` | `HandleGuildRosterOpcode` | typed | server.rs:2299 |
| `0x08B` | `CMSG_GUILD_PROMOTE` | `HandleGuildPromoteOpcode` | typed | server.rs:2303 |
| `0x08C` | `CMSG_GUILD_DEMOTE` | `HandleGuildDemoteOpcode` | typed | server.rs:2312 |
| `0x08D` | `CMSG_GUILD_LEAVE` | `HandleGuildLeaveOpcode` | typed | server.rs:2341 |
| `0x08E` | `CMSG_GUILD_REMOVE` | `HandleGuildRemoveOpcode` | typed | server.rs:2345 |
| `0x08F` | `CMSG_GUILD_DISBAND` | `HandleGuildDisbandOpcode` | typed | server.rs:2354 |
| `0x090` | `CMSG_GUILD_LEADER` | `HandleGuildLeaderOpcode` | typed | server.rs:2358 |
| `0x091` | `CMSG_GUILD_MOTD` | `HandleGuildMOTDOpcode` | typed | server.rs:2367 |
| `0x095` | `CMSG_MESSAGECHAT` | `HandleMessagechatOpcode` | typed | server.rs:731, server.rs:2546 |
| `0x097` | `CMSG_JOIN_CHANNEL` | `HandleJoinChannelOpcode` | typed | server.rs:1658 |
| `0x098` | `CMSG_LEAVE_CHANNEL` | `HandleLeaveChannelOpcode` | typed | server.rs:1668 |
| `0x09A` | `CMSG_CHANNEL_LIST` | `HandleChannelListOpcode` | typed | server.rs:1677 |
| `0x09C` | `CMSG_CHANNEL_PASSWORD` | `HandleChannelPasswordOpcode` | typed | server.rs:1686 |
| `0x09D` | `CMSG_CHANNEL_SET_OWNER` | `HandleChannelSetOwnerOpcode` | typed | server.rs:1696 |
| `0x09E` | `CMSG_CHANNEL_OWNER` | `HandleChannelOwnerOpcode` | typed | server.rs:1706 |
| `0x09F` | `CMSG_CHANNEL_MODERATOR` | `HandleChannelModeratorOpcode` | typed | server.rs:1715 |
| `0x0A0` | `CMSG_CHANNEL_UNMODERATOR` | `HandleChannelUnmoderatorOpcode` | typed | server.rs:1727 |
| `0x0A1` | `CMSG_CHANNEL_MUTE` | `HandleChannelMuteOpcode` | typed | server.rs:1739 |
| `0x0A2` | `CMSG_CHANNEL_UNMUTE` | `HandleChannelUnmuteOpcode` | typed | server.rs:1751 |
| `0x0A3` | `CMSG_CHANNEL_INVITE` | `HandleChannelInviteOpcode` | typed | server.rs:1763 |
| `0x0A4` | `CMSG_CHANNEL_KICK` | `HandleChannelKickOpcode` | typed | server.rs:1773 |
| `0x0A5` | `CMSG_CHANNEL_BAN` | `HandleChannelBanOpcode` | typed | server.rs:1784 |
| `0x0A6` | `CMSG_CHANNEL_UNBAN` | `HandleChannelUnbanOpcode` | typed | server.rs:1795 |
| `0x0A7` | `CMSG_CHANNEL_ANNOUNCEMENTS` | `HandleChannelAnnouncementsOpcode` | typed | server.rs:1805 |
| `0x0A8` | `CMSG_CHANNEL_MODERATE` | `HandleChannelModerateOpcode` | typed | server.rs:1814 |
| `0x0AB` | `CMSG_USE_ITEM` | `HandleUseItemOpcode` | typed; raw reply (wire (SMSG_CAST_RESULT)) | server.rs:2732 |
| `0x0AC` | `CMSG_OPEN_ITEM` | `HandleOpenItemOpcode` | typed | server.rs:2776 |
| `0x0AD` | `CMSG_READ_ITEM` | `HandleReadItemOpcode` | typed | server.rs:2781 |
| `0x0B1` | `CMSG_GAMEOBJ_USE` | `HandleGameObjectUseOpcode` | typed | server.rs:1924 |
| `0x0B4` | `CMSG_AREATRIGGER` | `HandleAreaTriggerOpcode` | typed | server.rs:1827 |
| `0x0B5` | `MSG_MOVE_START_FORWARD` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3347; wire:843 |
| `0x0B6` | `MSG_MOVE_START_BACKWARD` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3348; wire:844 |
| `0x0B7` | `MSG_MOVE_STOP` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3349; wire:845 |
| `0x0B8` | `MSG_MOVE_START_STRAFE_LEFT` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3350; wire:846 |
| `0x0B9` | `MSG_MOVE_START_STRAFE_RIGHT` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3351; wire:847 |
| `0x0BA` | `MSG_MOVE_STOP_STRAFE` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3352; wire:848 |
| `0x0BB` | `MSG_MOVE_JUMP` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3353; wire:849 |
| `0x0BC` | `MSG_MOVE_START_TURN_LEFT` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3354; wire:850 |
| `0x0BD` | `MSG_MOVE_START_TURN_RIGHT` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3355; wire:851 |
| `0x0BE` | `MSG_MOVE_STOP_TURN` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3356; wire:852 |
| `0x0BF` | `MSG_MOVE_START_PITCH_UP` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3357; wire:853 |
| `0x0C0` | `MSG_MOVE_START_PITCH_DOWN` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3358; wire:854 |
| `0x0C1` | `MSG_MOVE_STOP_PITCH` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3359; wire:855 |
| `0x0C2` | `MSG_MOVE_SET_RUN_MODE` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3360; wire:856 |
| `0x0C3` | `MSG_MOVE_SET_WALK_MODE` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3361; wire:857 |
| `0x0C7` | `MSG_MOVE_TELEPORT_ACK` | `HandleMoveTeleportAckOpcode` | typed | server.rs:1998 |
| `0x0C9` | `MSG_MOVE_FALL_LAND` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3362; wire:858 |
| `0x0CA` | `MSG_MOVE_START_SWIM` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3363; wire:859 |
| `0x0CB` | `MSG_MOVE_STOP_SWIM` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3364; wire:860 |
| `0x0DA` | `MSG_MOVE_SET_FACING` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3365; wire:861 |
| `0x0DB` | `MSG_MOVE_SET_PITCH` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3366; wire:862 |
| `0x0DC` | `MSG_MOVE_WORLDPORT_ACK` | `HandleMoveWorldportAckOpcode` | typed | server.rs:943 |
| `0x0E3` | `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` | `HandleForceSpeedChangeAckOpcodes` | wire decode | server.rs:1613; wire:1132 |
| `0x0E5` | `CMSG_FORCE_RUN_BACK_SPEED_CHANGE_ACK` | `HandleForceSpeedChangeAckOpcodes` | wire decode | wire:1134 |
| `0x0E7` | `CMSG_FORCE_SWIM_SPEED_CHANGE_ACK` | `HandleForceSpeedChangeAckOpcodes` | wire decode | wire:1136 |
| `0x0E9` | `CMSG_FORCE_MOVE_ROOT_ACK` | `HandleMoveRootAck` | wire decode | wire:1142 |
| `0x0EB` | `CMSG_FORCE_MOVE_UNROOT_ACK` | `HandleMoveRootAck` | wire decode | wire:1143 |
| `0x0EE` | `MSG_MOVE_HEARTBEAT` | `HandleMovementOpcodes` | wire decode + typed relay | server.rs:3367; wire:863 |
| `0x0F0` | `CMSG_MOVE_KNOCK_BACK_ACK` | `HandleMoveKnockBackAck` | wire decode | wire:1144 |
| `0x0FB` | `CMSG_NEXT_CINEMATIC_CAMERA` | `HandleNextCinematicCamera` | typed | server.rs:3248 |
| `0x0FC` | `CMSG_COMPLETE_CINEMATIC` | `HandleCompleteCinematic` | typed | server.rs:3249 |
| `0x0FE` | `CMSG_TUTORIAL_FLAG` | `HandleTutorialFlagOpcode` | typed | server.rs:1443 |
| `0x0FF` | `CMSG_TUTORIAL_CLEAR` | `HandleTutorialClearOpcode` | typed | server.rs:1451 |
| `0x100` | `CMSG_TUTORIAL_RESET` | `HandleTutorialResetOpcode` | typed | server.rs:1455 |
| `0x101` | `CMSG_STANDSTATECHANGE` | `HandleStandStateChangeOpcode` | typed | server.rs:1986 |
| `0x104` | `CMSG_TEXT_EMOTE` | `HandleTextEmoteOpcode` | typed | server.rs:2705 |
| `0x108` | `CMSG_AUTOSTORE_LOOT_ITEM` | `HandleAutostoreLootItemOpcode` | typed | server.rs:2789 |
| `0x10A` | `CMSG_AUTOEQUIP_ITEM` | `HandleAutoEquipItemOpcode` | typed | server.rs:1522 |
| `0x10B` | `CMSG_AUTOSTORE_BAG_ITEM` | `HandleAutoStoreBagItemOpcode` | typed | server.rs:1526 |
| `0x10C` | `CMSG_SWAP_ITEM` | `HandleSwapItem` | typed | server.rs:1504 |
| `0x10D` | `CMSG_SWAP_INV_ITEM` | `HandleSwapInvItemOpcode` | typed | server.rs:1496 |
| `0x10E` | `CMSG_SPLIT_ITEM` | `HandleSplitItemOpcode` | typed | server.rs:1513 |
| `0x10F` | `CMSG_AUTOEQUIP_ITEM_SLOT` | `HandleAutoEquipItemSlotOpcode` | typed | server.rs:2160 |
| `0x111` | `CMSG_DESTROYITEM` | `HandleDestroyItemOpcode` | typed | server.rs:1535 |
| `0x114` | `CMSG_INSPECT` | `HandleInspectOpcode` | typed | server.rs:2130 |
| `0x116` | `CMSG_INITIATE_TRADE` | `HandleInitiateTradeOpcode` | typed | server.rs:2196 |
| `0x117` | `CMSG_BEGIN_TRADE` | `HandleBeginTradeOpcode` | typed | server.rs:2203 |
| `0x118` | `CMSG_BUSY_TRADE` | `HandleBusyTradeOpcode` | typed | server.rs:2207 |
| `0x119` | `CMSG_IGNORE_TRADE` | `HandleIgnoreTradeOpcode` | typed | server.rs:2211 |
| `0x11A` | `CMSG_ACCEPT_TRADE` | `HandleAcceptTradeOpcode` | typed | server.rs:2227 |
| `0x11B` | `CMSG_UNACCEPT_TRADE` | `HandleUnacceptTradeOpcode` | typed | server.rs:2231 |
| `0x11C` | `CMSG_CANCEL_TRADE` | `HandleCancelTradeOpcode` | typed | server.rs:2235 |
| `0x11D` | `CMSG_SET_TRADE_ITEM` | `HandleSetTradeItemOpcode` | typed | server.rs:2215 |
| `0x11E` | `CMSG_CLEAR_TRADE_ITEM` | `HandleClearTradeItemOpcode` | typed | server.rs:2219 |
| `0x11F` | `CMSG_SET_TRADE_GOLD` | `HandleSetTradeGoldOpcode` | typed | server.rs:2223 |
| `0x125` | `CMSG_SET_FACTION_ATWAR` | `HandleSetFactionAtWarOpcode` | wire native | — |
| `0x128` | `CMSG_SET_ACTION_BUTTON` | `HandleSetActionButtonOpcode` | typed | server.rs:1606 |
| `0x12E` | `CMSG_CAST_SPELL` | `HandleCastSpellOpcode` | typed; raw reply (wire (SMSG_CAST_RESULT)) | server.rs:2988 |
| `0x12F` | `CMSG_CANCEL_CAST` | `HandleCancelCastOpcode` | typed | server.rs:3025 |
| `0x136` | `CMSG_CANCEL_AURA` | `HandleCancelAuraOpcode` | typed | server.rs:1831 |
| `0x13B` | `CMSG_CANCEL_CHANNELLING` | `HandleCancelChanneling` | typed | server.rs:3026 |
| `0x13D` | `CMSG_SET_SELECTION` | `HandleSetSelectionOpcode` | typed | server.rs:2714 |
| `0x141` | `CMSG_ATTACKSWING` | `HandleAttackSwingOpcode` | typed | server.rs:1488 |
| `0x142` | `CMSG_ATTACKSTOP` | `HandleAttackStopOpcode` | typed | server.rs:1492 |
| `0x15A` | `CMSG_REPOP_REQUEST` | `HandleRepopRequestOpcode` | typed | server.rs:3199 |
| `0x15C` | `CMSG_RESURRECT_RESPONSE` | `HandleResurrectResponseOpcode` | typed | server.rs:1990 |
| `0x15D` | `CMSG_LOOT` | `HandleLootOpcode` | typed; raw reply (loot.rs) | server.rs:2785 |
| `0x15E` | `CMSG_LOOT_MONEY` | `HandleLootMoneyOpcode` | typed | server.rs:2811 |
| `0x15F` | `CMSG_LOOT_RELEASE` | `HandleLootReleaseOpcode` | typed | server.rs:2815 |
| `0x16C` | `CMSG_DUEL_ACCEPTED` | `HandleDuelAcceptedOpcode` | typed | server.rs:2245 |
| `0x16D` | `CMSG_DUEL_CANCELLED` | `HandleDuelCancelledOpcode` | typed | server.rs:2249 |
| `0x174` | `CMSG_PET_SET_ACTION` | `HandlePetSetAction` | typed | server.rs:3187 |
| `0x175` | `CMSG_PET_ACTION` | `HandlePetAction` | typed | server.rs:3061 |
| `0x176` | `CMSG_PET_ABANDON` | `HandlePetAbandon` | typed | server.rs:3085 |
| `0x177` | `CMSG_PET_RENAME` | `HandlePetRename` | typed | server.rs:3143 |
| `0x17B` | `CMSG_GOSSIP_HELLO` | `HandleGossipHelloOpcode` | typed | server.rs:1566 |
| `0x17C` | `CMSG_GOSSIP_SELECT_OPTION` | `HandleGossipSelectOptionOpcode` | typed | server.rs:1863 |
| `0x17F` | `CMSG_NPC_TEXT_QUERY` | `HandleNpcTextQueryOpcode` | typed; raw reply (query.rs) | server.rs:1398 |
| `0x182` | `CMSG_QUESTGIVER_STATUS_QUERY` | `HandleQuestgiverStatusQueryOpcode` | typed | server.rs:1555 |
| `0x184` | `CMSG_QUESTGIVER_HELLO` | `HandleQuestgiverHelloOpcode` | typed; raw reply (quests.rs (details body)) | server.rs:1562 |
| `0x186` | `CMSG_QUESTGIVER_QUERY_QUEST` | `HandleQuestgiverQueryQuestOpcode` | typed; raw reply (quests.rs (details body)) | server.rs:1874 |
| `0x189` | `CMSG_QUESTGIVER_ACCEPT_QUEST` | `HandleQuestgiverAcceptQuestOpcode` | typed | server.rs:1882 |
| `0x18A` | `CMSG_QUESTGIVER_COMPLETE_QUEST` | `HandleQuestgiverCompleteQuest` | typed | server.rs:1895 |
| `0x18C` | `CMSG_QUESTGIVER_REQUEST_REWARD` | `HandleQuestgiverRequestRewardOpcode` | typed | server.rs:1903 |
| `0x18E` | `CMSG_QUESTGIVER_CHOOSE_REWARD` | `HandleQuestgiverChooseRewardOpcode` | typed | server.rs:1911 |
| `0x194` | `CMSG_QUESTLOG_REMOVE_QUEST` | `HandleQuestLogRemoveQuest` | typed | server.rs:1920 |
| `0x19D` | `CMSG_PUSHQUESTTOPARTY` | `HandlePushQuestToParty` | typed | server.rs:1891 |
| `0x19E` | `CMSG_LIST_INVENTORY` | `HandleListInventoryOpcode` | typed | server.rs:1570 |
| `0x1A0` | `CMSG_SELL_ITEM` | `HandleSellItemOpcode` | typed | server.rs:1597 |
| `0x1A2` | `CMSG_BUY_ITEM` | `HandleBuyItemOpcode` | typed | server.rs:1574 |
| `0x1A3` | `CMSG_BUY_ITEM_IN_SLOT` | `HandleBuyItemInSlotOpcode` | typed | server.rs:1584 |
| `0x1AA` | `CMSG_TAXINODE_STATUS_QUERY` | `HandleTaxiNodeStatusQueryOpcode` | typed; raw reply (wire (taxi bodies)) | server.rs:3214 |
| `0x1AC` | `CMSG_TAXIQUERYAVAILABLENODES` | `HandleTaxiQueryAvailableNodes` | typed; raw reply (wire (taxi bodies)) | server.rs:3218 |
| `0x1AD` | `CMSG_ACTIVATETAXI` | `HandleActivateTaxiOpcode` | typed; raw reply (wire (taxi bodies)) | server.rs:3222 |
| `0x1B0` | `CMSG_TRAINER_LIST` | `HandleTrainerListOpcode` | typed | server.rs:1851 |
| `0x1B2` | `CMSG_TRAINER_BUY_SPELL` | `HandleTrainerBuySpellOpcode` | typed | server.rs:1855 |
| `0x1B5` | `CMSG_BINDER_ACTIVATE` | `HandleBinderActivateOpcode` | typed | server.rs:1823 |
| `0x1B7` | `CMSG_BANKER_ACTIVATE` | `HandleBankerActivateOpcode` | typed | server.rs:1539 |
| `0x1B9` | `CMSG_BUY_BANK_SLOT` | `HandleBuyBankSlotOpcode` | typed | server.rs:1543 |
| `0x1BB` | `CMSG_PETITION_SHOWLIST` | `HandlePetitionShowListOpcode` | typed | server.rs:2925 |
| `0x1BD` | `CMSG_PETITION_BUY` | `HandlePetitionBuyOpcode` | typed | server.rs:2929 |
| `0x1BE` | `CMSG_PETITION_SHOW_SIGNATURES` | `HandlePetitionShowSignOpcode` | typed | server.rs:2944 |
| `0x1C0` | `CMSG_PETITION_SIGN` | `HandlePetitionSignOpcode` | typed | server.rs:2967 |
| `0x1C2` | `MSG_PETITION_DECLINE` | `HandlePetitionDeclineOpcode` | typed | server.rs:2974 |
| `0x1C3` | `CMSG_OFFER_PETITION` | `HandleOfferPetitionOpcode` | typed | server.rs:2959 |
| `0x1C4` | `CMSG_TURN_IN_PETITION` | `HandleTurnInPetitionOpcode` | typed | server.rs:2981 |
| `0x1C6` | `CMSG_PETITION_QUERY` | `HandlePetitionQueryOpcode` | typed | server.rs:2937 |
| `0x1CA` | `CMSG_BUG` | `HandleBugOpcode` | typed | server.rs:2187 |
| `0x1CC` | `CMSG_PLAYED_TIME` | `HandlePlayedTime` | typed | server.rs:2010 |
| `0x1CE` | `CMSG_QUERY_TIME` | `HandleQueryTimeOpcode` | typed | server.rs:2727 |
| `0x1D2` | `CMSG_RECLAIM_CORPSE` | `HandleReclaimCorpseOpcode` | typed | server.rs:3203 |
| `0x1D3` | `CMSG_WRAP_ITEM` | `HandleWrapItemOpcode` | typed | server.rs:2765 |
| `0x1D5` | `MSG_MINIMAP_PING` | `HandleMinimapPingOpcode` | typed | server.rs:2536 |
| `0x1E0` | `CMSG_SETSHEATHED` | `HandleSetSheathedOpcode` | typed | server.rs:2002 |
| `0x1F0` | `CMSG_PET_CAST_SPELL` | `HandlePetCastSpellOpcode` | typed; raw reply (wire (SMSG_CAST_RESULT)) | server.rs:3170 |
| `0x1F1` | `MSG_SAVE_GUILD_EMBLEM` | `HandleSaveGuildEmblemOpcode` | typed | server.rs:2409 |
| `0x1F4` | `CMSG_ZONEUPDATE` | `HandleZoneUpdateOpcode` | typed | server.rs:2721 |
| `0x1FB` | `MSG_RANDOM_ROLL` | `HandleRandomRollOpcode` | typed | server.rs:2525 |
| `0x202` | `CMSG_UNLEARN_SKILL` | `HandleUnlearnSkillOpcode` | typed | server.rs:3056 |
| `0x205` | `CMSG_GMTICKET_CREATE` | `HandleGMTicketCreateOpcode` | typed; raw reply (gmticket.rs) | server.rs:1019 |
| `0x207` | `CMSG_GMTICKET_UPDATETEXT` | `HandleGMTicketUpdateTextOpcode` | typed; raw reply (gmticket.rs) | server.rs:1068 |
| `0x20A` | `CMSG_REQUEST_ACCOUNT_DATA` | `HandleRequestAccountData` | typed; raw reply (accountdata.rs) | server.rs:927 |
| `0x20B` | `CMSG_UPDATE_ACCOUNT_DATA` | `HandleUpdateAccountData` | wire native | — |
| `0x211` | `CMSG_GMTICKET_GETTICKET` | `HandleGMTicketGetTicketOpcode` | typed; raw reply (gmticket.rs) | server.rs:1007 |
| `0x216` | `MSG_CORPSE_QUERY` | `HandleCorpseQueryOpcode` | typed | server.rs:1982 |
| `0x217` | `CMSG_GMTICKET_DELETETICKET` | `HandleGMTicketDeleteTicketOpcode` | typed; raw reply (gmticket.rs) | server.rs:1097 |
| `0x21A` | `CMSG_GMTICKET_SYSTEMSTATUS` | `HandleGMTicketSystemStatusOpcode` | typed; raw reply (gmticket.rs) | server.rs:996 |
| `0x21C` | `CMSG_SPIRIT_HEALER_ACTIVATE` | `HandleSpiritHealerActivateOpcode` | typed | server.rs:3207 |
| `0x231` | `CMSG_GUILD_RANK` | `HandleGuildRankOpcode` | typed | server.rs:2385 |
| `0x232` | `CMSG_GUILD_ADD_RANK` | `HandleGuildAddRankOpcode` | typed | server.rs:2396 |
| `0x233` | `CMSG_GUILD_DEL_RANK` | `HandleGuildDelRankOpcode` | typed | server.rs:2405 |
| `0x234` | `CMSG_GUILD_SET_PUBLIC_NOTE` | `HandleGuildSetPublicNoteOpcode` | typed | server.rs:2321 |
| `0x235` | `CMSG_GUILD_SET_OFFICER_NOTE` | `HandleGuildSetOfficerNoteOpcode` | typed | server.rs:2331 |
| `0x238` | `CMSG_SEND_MAIL` | `HandleSendMail` | typed | server.rs:2822 |
| `0x23A` | `CMSG_GET_MAIL_LIST` | `HandleGetMailList` | typed | server.rs:2835 |
| `0x23C` | `CMSG_BATTLEFIELD_LIST` | `HandleBattlefieldListOpcode` | typed | server.rs:2022 |
| `0x243` | `CMSG_ITEM_TEXT_QUERY` | `HandleItemTextQuery` | typed | server.rs:2870 |
| `0x245` | `CMSG_MAIL_TAKE_MONEY` | `HandleMailTakeMoney` | typed | server.rs:2846 |
| `0x246` | `CMSG_MAIL_TAKE_ITEM` | `HandleMailTakeItem` | typed | server.rs:2850 |
| `0x247` | `CMSG_MAIL_MARK_AS_READ` | `HandleMailMarkAsRead` | typed | server.rs:2842 |
| `0x248` | `CMSG_MAIL_RETURN_TO_SENDER` | `HandleMailReturnToSender` | typed | server.rs:2858 |
| `0x249` | `CMSG_MAIL_DELETE` | `HandleMailDelete` | typed | server.rs:2854 |
| `0x24A` | `CMSG_MAIL_CREATE_TEXT_ITEM` | `HandleMailCreateTextItem` | typed | server.rs:2862 |
| `0x251` | `CMSG_LEARN_TALENT` | `HandleLearnTalentOpcode` | typed | server.rs:3043 |
| `0x253` | `CMSG_TOGGLE_PVP` | `HandleTogglePvP` | typed | server.rs:2006 |
| `0x255` | `MSG_AUCTION_HELLO` | `HandleAuctionHelloOpcode` | typed | server.rs:2874 |
| `0x256` | `CMSG_AUCTION_SELL_ITEM` | `HandleAuctionSellItem` | typed | server.rs:2881 |
| `0x257` | `CMSG_AUCTION_REMOVE_ITEM` | `HandleAuctionRemoveItem` | typed | server.rs:2901 |
| `0x258` | `CMSG_AUCTION_LIST_ITEMS` | `HandleAuctionListItems` | wire native | — |
| `0x259` | `CMSG_AUCTION_LIST_OWNER_ITEMS` | `HandleAuctionListOwnerItems` | typed | server.rs:2911 |
| `0x25A` | `CMSG_AUCTION_PLACE_BID` | `HandleAuctionPlaceBid` | typed | server.rs:2892 |
| `0x264` | `CMSG_AUCTION_LIST_BIDDER_ITEMS` | `HandleAuctionListBidderItems` | typed | server.rs:2918 |
| `0x268` | `CMSG_SET_AMMO` | `HandleSetAmmoOpcode` | typed | server.rs:3038 |
| `0x26B` | `CMSG_PET_CANCEL_AURA` | `HandlePetCancelAuraOpcode` | typed | server.rs:3098 |
| `0x26D` | `CMSG_CANCEL_AUTO_REPEAT_SPELL` | `HandleCancelAutoRepeatSpellOpcode` | typed | server.rs:3032 |
| `0x26F` | `MSG_LIST_STABLED_PETS` | `HandleListStabledPetsOpcode` | typed | server.rs:3107 |
| `0x270` | `CMSG_STABLE_PET` | `HandleStablePet` | typed | server.rs:3112 |
| `0x271` | `CMSG_UNSTABLE_PET` | `HandleUnstablePet` | typed | server.rs:3120 |
| `0x272` | `CMSG_BUY_STABLE_SLOT` | `HandleBuyStableSlot` | typed | server.rs:3129 |
| `0x275` | `CMSG_STABLE_SWAP_PET` | `HandleStableSwapPet` | typed | server.rs:3134 |
| `0x279` | `CMSG_REQUEST_PET_INFO` | `HandleRequestPetInfoOpcode` | typed | server.rs:3093 |
| `0x27A` | `CMSG_FAR_SIGHT` | `HandleFarSightOpcode` | typed | server.rs:2239 |
| `0x27E` | `CMSG_GROUP_CHANGE_SUB_GROUP` | `HandleGroupChangeSubGroupOpcode` | typed | server.rs:2463 |
| `0x27F` | `CMSG_REQUEST_PARTY_MEMBER_STATS` | `HandleRequestPartyMemberStatsOpcode` | typed | server.rs:2092 |
| `0x280` | `CMSG_GROUP_SWAP_SUB_GROUP` | `HandleGroupSwapSubGroupOpcode` | typed | server.rs:2514 |
| `0x282` | `CMSG_AUTOSTORE_BANK_ITEM` | `HandleAutoStoreBankItemOpcode` | typed | server.rs:1551 |
| `0x283` | `CMSG_AUTOBANK_ITEM` | `HandleAutoBankItemOpcode` | typed | server.rs:1547 |
| `0x284` | `MSG_QUERY_NEXT_MAIL_TIME` | `HandleQueryNextMailTime` | typed | server.rs:2866 |
| `0x28E` | `CMSG_GROUP_RAID_CONVERT` | `HandleGroupRaidConvertOpcode` | typed | server.rs:2099 |
| `0x28F` | `CMSG_GROUP_ASSISTANT_LEADER` | `HandleGroupAssistantLeaderOpcode` | typed | server.rs:2503 |
| `0x290` | `CMSG_BUYBACK_ITEM` | `HandleBuybackItem` | typed | server.rs:1843 |
| `0x292` | `CMSG_MEETINGSTONE_JOIN` | `HandleMeetingStoneJoinOpcode` | typed | server.rs:1933 |
| `0x293` | `CMSG_MEETINGSTONE_LEAVE` | `HandleMeetingStoneLeaveOpcode` | typed | server.rs:1937 |
| `0x296` | `CMSG_MEETINGSTONE_INFO` | `HandleMeetingStoneInfoOpcode` | typed | server.rs:1941 |
| `0x2A0` | `CMSG_LOOT_ROLL` | `HandleLootRoll` | typed | server.rs:2793 |
| `0x2A3` | `CMSG_LOOT_MASTER_GIVE` | `HandleLootMasterGiveOpcode` | typed | server.rs:2802 |
| `0x2A8` | `CMSG_REPAIR_ITEM` | `HandleRepairItemOpcode` | typed | server.rs:1835 |
| `0x2AA` | `MSG_TALENT_WIPE_CONFIRM` | `HandleTalentWipeConfirmOpcode` | typed | server.rs:3048 |
| `0x2AC` | `CMSG_SUMMON_RESPONSE` | `HandleSummonResponseOpcode` | typed | server.rs:2253 |
| `0x2B9` | `CMSG_TOGGLE_HELM` | `HandleShowingHelmOpcode` | typed | server.rs:2152 |
| `0x2BA` | `CMSG_TOGGLE_CLOAK` | `HandleShowingCloakOpcode` | typed | server.rs:2156 |
| `0x2BF` | `CMSG_SET_ACTIONBAR_TOGGLES` | `HandleSetActionBarTogglesOpcode` | typed | server.rs:2144 |
| `0x2C1` | `MSG_PETITION_RENAME` | `HandlePetitionRenameOpcode` | typed | server.rs:2951 |
| `0x2C4` | `CMSG_ITEM_NAME_QUERY` | `HandleItemNameQueryOpcode` | typed; raw reply (query.rs) | server.rs:986 |
| `0x2C7` | `CMSG_CHAR_RENAME` | `HandleCharRenameOpcode` | typed | server.rs:432, server.rs:3698 |
| `0x2C9` | `CMSG_MOVE_SPLINE_DONE` | `HandleMoveSplineDoneOpcode` | typed | server.rs:3247 |
| `0x2CD` | `CMSG_REQUEST_RAID_INFO` | `HandleRequestRaidInfoOpcode` | typed | server.rs:2148 |
| `0x2D3` | `CMSG_BATTLEFIELD_STATUS` | `HandleBattlefieldStatusOpcode` | typed | server.rs:1964 |
| `0x2D5` | `CMSG_BATTLEFIELD_PORT` | `HandleBattlefieldPortOpcode` | typed | server.rs:1231, server.rs:1968 |
| `0x2D6` | `MSG_INSPECT_HONOR_STATS` | `HandleInspectHonorStatsOpcode` | typed | server.rs:2137 |
| `0x2D7` | `CMSG_BATTLEMASTER_HELLO` | `HandleBattlemasterHelloOpcode` | typed | server.rs:2018 |
| `0x2DB` | `CMSG_FORCE_WALK_SPEED_CHANGE_ACK` | `HandleForceSpeedChangeAckOpcodes` | wire decode | wire:1137 |
| `0x2DD` | `CMSG_FORCE_SWIM_BACK_SPEED_CHANGE_ACK` | `HandleForceSpeedChangeAckOpcodes` | wire decode | wire:1139 |
| `0x2DF` | `CMSG_FORCE_TURN_RATE_CHANGE_ACK` | `HandleForceSpeedChangeAckOpcodes` | wire decode | wire:1141 |
| `0x2E0` | `MSG_PVP_LOG_DATA` | `HandlePVPLogDataOpcode` | typed | server.rs:2014 |
| `0x2E1` | `CMSG_LEAVE_BATTLEFIELD` | `HandleLeaveBattlefieldOpcode` | typed | server.rs:1960 |
| `0x2E2` | `CMSG_AREA_SPIRIT_HEALER_QUERY` | `HandleAreaSpiritHealerQueryOpcode` | typed | server.rs:2030 |
| `0x2E3` | `CMSG_AREA_SPIRIT_HEALER_QUEUE` | `HandleAreaSpiritHealerQueueOpcode` | typed | server.rs:2034 |
| `0x2E9` | `MSG_BATTLEGROUND_PLAYER_POSITIONS` | `HandleBattleGroundPlayerPositionsOpcode` | typed | server.rs:2026 |
| `0x2EA` | `CMSG_PET_STOP_ATTACK` | `HandlePetStopAttack` | typed | server.rs:3080 |
| `0x2EE` | `CMSG_BATTLEMASTER_JOIN` | `HandleBattlemasterJoinOpcode` | typed | server.rs:1230, server.rs:1947 |
| `0x2F0` | `CMSG_PET_UNLEARN` | `HandlePetUnlearnOpcode` | typed | server.rs:3152 |
| `0x2F3` | `CMSG_PET_SPELL_AUTOCAST` | `HandlePetSpellAutocastOpcode` | typed | server.rs:3160 |
| `0x2FC` | `CMSG_GUILD_INFO_TEXT` | `HandleGuildChangeInfoTextOpcode` | typed | server.rs:2376 |
| `0x312` | `CMSG_ACTIVATETAXIEXPRESS` | `HandleActivateTaxiExpressOpcode` | typed; raw reply (wire (taxi bodies)) | server.rs:3230 |
| `0x317` | `CMSG_SET_FACTION_INACTIVE` | `HandleSetFactionInactiveOpcode` | wire native | — |
| `0x318` | `CMSG_SET_WATCHED_FACTION` | `HandleSetWatchedFactionOpcode` | typed | server.rs:2038 |
| `0x31D` | `CMSG_RESET_INSTANCES` | `HandleResetInstancesOpcode` | typed | server.rs:2168 |
| `0x321` | `MSG_RAID_TARGET_UPDATE` | `HandleRaidTargetUpdateOpcode` | typed | server.rs:2482 |
| `0x322` | `MSG_RAID_READY_CHECK` | `HandleRaidReadyCheckOpcode` | typed | server.rs:2473 |
| `0x32A` | `CMSG_GMSURVEY_SUBMIT` | `HandleGMSurveySubmitOpcode` | typed | server.rs:3250 |

### Dispatched but deliberately no-op

Four handled opcodes reach a shared arm at `server.rs:3247-3252` that returns without acting, each
with a written rationale in the comment block above it (`server.rs:3231-3246`):
`CMSG_MOVE_SPLINE_DONE` (upstream reads it and does nothing), `CMSG_NEXT_CINEMATIC_CAMERA` /
`CMSG_COMPLETE_CINEMATIC` (the reference's `CinematicMgr` camera-path follow needs client M2
cinematic-camera data that is not extracted), `CMSG_GMSURVEY_SUBMIT` (only shown after a GM closes a
ticket; the admin side is not implemented). They are counted as handled, not as gaps.

## How I verified

1. **Table extraction** — `Opcodes.cpp` parsed with a regex over
   `/*0xNNN*/ { "NAME", STATUS_*, PROCESS_*, &WorldSession::Handler }`: **828** rows, matching
   `NUM_MSG_TYPES`. Filtered to 298 by dropping `Handle_NULL` / `Handle_ServerSide` /
   `Handle_Deprecated` and `STATUS_NEVER`; both exclusion axes were counted separately and their
   four-row disagreement enumerated above rather than glossed.
2. **Rust dispatch located by *identifier*, not by match arm.** A first pass over
   `^\s*ClientOpcodeMessage::` arms gave a false 69-opcode gap because the port dispatches through
   several shapes: `if let` (`server.rs:1114`, `:1125`, `:1141`), a `match &message` block
   (`:995-1109`), macro expansions (`movement_relay!` at `:3338`, `speed_ack!`/`plain_ack!` at
   `wire/src/lib.rs:1132-1144`) and wire-native structs with no `ClientOpcodeMessage` variant at all
   (`faction_toggle`, `account_data_update`, `auction_search`, consumed at `server.rs:887/901/908`).
   The final sweep matched each opcode name as a word in **non-comment** code across
   `bin/vanilla-world/src/server.rs` and `crates/wire/src/lib.rs`, then re-checked comment-only hits
   by hand (the four wire-native opcodes were the only ones).
3. **Single dispatch confirmed** — `rg -l ClientOpcodeMessage --include '*.rs'` over the whole tree
   returns exactly `bin/vanilla-world/src/server.rs` and `crates/wire/src/lib.rs` (plus a stale
   `.claude/worktrees/` copy, excluded). There is no second opcode dispatch hiding in a crate.
4. **Every unhandled handler's body was read**, not inferred from its name — which is how the four
   no-op-parity rows (`CMSG_PLAYER_LOGOUT`, `CMSG_QUESTGIVER_QUEST_AUTOLAUNCH`,
   `CMSG_CANCEL_GROWTH_AURA`, `CMSG_STABLE_REVIVE_PET`) were separated from the eighteen real ones,
   and how `CMSG_MOVE_FALL_RESET` was found to still carry a position update upstream despite not
   being relayed.
5. **Wire axis, automated then verified.** All 318 `void WorldSession::Handle*` bodies were brace-
   matched out of the C++ tree, C/C++ comments stripped, and their `recv_data >> x` / `read_skip<T>`
   sequences turned into a byte width; the gtker side was read from each message's `read_inner`
   (`if body_size != N` plus the generated `// field: Type` comments). Comment-stripping mattered:
   an un-stripped first pass produced six false positives, five of them `read_skip<T>` lines and one
   the commented-out `// recv_data.read_skip<uint8>(); client crash` in `HandleRepopRequestOpcode`.
   Every surviving disagreement was then read by hand in both sources; the three in the table are
   what remained.
6. **Porting docs checked for a recorded exemption** — `docs/porting/M4I_AUDIT.md` ("Intentional
   divergences") and `docs/porting/UPSTREAM_SYNC.md` ("Missing — owners") contain **no** row covering
   any opcode in this table; `rg -i warden` over `docs/porting/` returns a single unrelated hit (a
   Uldaman "stoned warden" script note). Nothing was marked not-applicable.
7. **Ledger cross-check** — `reports/parity/BURNDOWN.tsv` was read for existing opcode rows. Several
   are **stale**: `handlers__GroupHandler#F2` (CMSG_GROUP_ASSISTANT_LEADER, now `server.rs:2503`),
   `#F4` (CMSG_GROUP_SWAP_SUB_GROUP, `:2514`), `handlers__PetHandler#F1/F2/F6/F7/F8`
   (PET_STOP_ATTACK `:3080`, PET_ABANDON `:3085`, PET_RENAME `:3143`, REQUEST_PET_INFO `:3093`,
   PET_CANCEL_AURA `:3098`) all claim "unhandled" but are dispatched at HEAD. `MOVEMENT_SWEEP#F1`
   (CMSG_MOVE_TIME_SKIPPED) is the one that is still real, and this audit confirms it.

## Could not determine

- **`quests__QuestHandler#F5`.** I refuted the stated cause (the `SMSG_QUESTGIVER_OFFER_REWARD`
  gtker model is byte-for-byte the C++ layout) and found the adjacent
  `SMSG_QUESTGIVER_QUEST_DETAILS` mis-model that has the right shape to produce the symptom, but
  reproducing the panic needs the `-p vanilla-world` e2e, which this pass was scoped out of.
  The finding below records what is proven; the e2e-side confirmation is still open.
- **Outbound `SMSG_*` layouts generally.** This audit's wire axis is complete on the **inbound**
  side (all 298 handlers vs all 296 gtker client models). The outbound side was checked only where a
  handled opcode's reply was already flagged in the tree; a systematic `SMSG` sweep is
  `reports/parity/WIRE_LAYOUT_AUDIT.md`'s job and was not repeated here.
- **Variable-length inbound bodies.** 22 rows are variable on the C++ side (strings, count-prefixed
  arrays) and were compared field-name-by-field-name rather than by width, so a same-arity reorder
  inside one of them would not have been caught. None looked reordered.
- **Live reachability counts.** Unlike the effects/auras audits there is no DB table that says how
  often a client sends an opcode, so the "why it matters" column is derived from the C++ behaviour
  and the client UI that emits it, not measured.

# Findings

## F1: `CMSG_SET_WATCHED_FACTION` is dispatched but can never parse (typed model is 2 bytes, the wire is 4) [severity: major]
- C++: src/game/Entities/CharacterHandler.cpp:1159-1164 `HandleSetWatchedFactionOpcode` — `int32 repId; recv_data >> repId; GetPlayer()->SetInt32Value(PLAYER_FIELD_WATCHED_FACTION_INDEX, repId);`. A signed 4-byte reputation **list index**, where `-1` means "watch nothing".
- Rust: dispatched at bin/vanilla-world/src/server.rs:2038 `ClientOpcodeMessage::CMSG_SET_WATCHED_FACTION(watch) => map.set_watched_faction(player_guid, i32::from(watch.faction.as_int()))`. The decode is the gtker typed model, which asserts `if body_size != 2 { return Err(InvalidSize) }` and then reads a `u16` `Faction` enum (`wow_world_messages-0.3.0/src/world/vanilla/cmsg_set_watched_faction.rs:19-25`).
- Difference: the client's 4-byte body fails `InvalidSize` on every single send, so `read_client_message`'s fallback (crates/wire/src/lib.rs:1235 `ClientOpcodeMessage::tokio_read_unencrypted`) returns a parse error and server.rs:386 logs `skipping unparsable client packet`. The arm at server.rs:2038 is dead code. Three separate errors: wrong width (2 vs 4), wrong signedness (so `-1` = "clear" is unrepresentable), and wrong value space (a `Faction.dbc` id vs a reputation-list index — the same mismodelling `crates/wire` already documents for `CMSG_SET_FACTION_ATWAR` at wire/src/lib.rs:882-886).
- Reachability: every click on a reputation's "show as experience bar" in the client's reputation pane. The port's `set_watched_faction` has never once been reached from a real client.
- Suggested fix: migrate `0x0318` into `crates/wire` next to the two `CMSG_SET_FACTION_*` toggles it is a sibling of — `read_u32` as `i32`, surfaced as a wire-native command like `FactionToggle`, with a golden byte test. Then delete the dead typed arm.
- Resolution: FIXED. `0x0318` migrated into `crates/wire` alongside its `CMSG_SET_FACTION_*` siblings — new `SET_WATCHED_FACTION` const (crates/wire/src/lib.rs:890-894), new `FactionToggle::Watched { list_index: i32 }` variant reading a lone `int32` via `read_u32(..).cast_signed()` in `read_faction_toggle` (crates/wire/src/lib.rs:947-975), and `0x0318` added to the wire-native dispatch branch in `read_client_message` (crates/wire/src/lib.rs:1192-1196). The dead typed arm at bin/vanilla-world/src/server.rs was deleted and replaced by a `FactionToggle::Watched` arm routing to the same `map.set_watched_faction` (bin/vanilla-world/src/server.rs:893-899). Byte tests: `set_watched_faction_reads_a_signed_i32_list_index` (pinned index + the `-1` clear sentinel) and `typed_crate_rejects_the_real_set_watched_faction_frame` (pins *why* the opcode is migrated).

## F2: gtker's `read_bool_u8`/`read_bool_u32` panic on the network path [severity: major]
- C++: the reference reads these fields as plain integers and compares against zero — src/game/Groups/GroupHandler.cpp `HandleGroupAssistantLeaderOpcode`: `uint8 flag; recv_data >> flag; group->SetAssistant(guid, (flag != 0));`; src/game/Entities/MiscHandler.cpp `HandleTogglePvP`: `if (recv_data.size() == 1) { bool newPvPStatus; recv_data >> newPvPStatus; ... } else { ToggleFlag(...); }`; src/game/Entities/PetHandler.cpp `HandlePetSpellAutocastOpcode`: `uint8 state;`. No value is rejected.
- Rust: these opcodes stay on the typed lane (server.rs:2006 TOGGLE_PVP, :2503 GROUP_ASSISTANT_LEADER, :3160 PET_SPELL_AUTOCAST, :1230/:1947 BATTLEMASTER_JOIN) and gtker decodes the byte with `read_bool_u8`, whose body is `match v { 0 => false, 1 => true, v => panic!("invalid integer for bool: {v}") }` (wow_world_messages-0.3.0/src/util/functions/base.rs:36-43; the u32 form at :57-65 is the one that produces the `invalid integer for bool: 1684105299` in quests__QuestHandler#F5).
- Difference: a byte the reference would accept aborts the connection's tokio task instead. `CMSG_TOGGLE_PVP` has a second divergence in the same model: gtker rejects `body_size > 1` (cmsg_toggle_pvp_vanilla_tbc_wrath.rs:20) where upstream explicitly treats any size other than 1 as the *toggle* form, so the client's no-argument PvP toggle is dropped rather than toggling.
- Reachability: reachable from any modified or malfunctioning client with a single byte; the `CMSG_TOGGLE_PVP` size arm is reachable from the stock client's `/pvp` toggle.
- Suggested fix: migrate the four opcodes into `crates/wire` with `!= 0` semantics and the size-based toggle branch for `CMSG_TOGGLE_PVP`, matching the reference. The repo already treats "the typed parser panics on network input" as a migration trigger (wire/src/lib.rs:890-895 for `CMSG_UPDATE_ACCOUNT_DATA`).
- Resolution: FIXED — the four flag-byte opcodes were migrated off the panicking gtker models into `crates/wire`. `read_bool_flag_message` in `crates/wire/src/lib.rs` decodes `TOGGLE_PVP` (0x0253), `GROUP_ASSISTANT_LEADER` (0x028F), `BATTLEMASTER_JOIN` (0x02EE) and `PET_SPELL_AUTOCAST` (0x02F3) — all four ids checked BY NUMBER against `Opcodes.h:633/693/788/793` — with `!= 0` semantics, and `CMSG_TOGGLE_PVP` discriminates on BODY SIZE (`[status]` sets explicitly, every other length including the stock client's empty body toggles) per `if (recv_data.size() == 1)` in `WorldSession::HandleTogglePvP` (MiscHandler.cpp:332-348). The three remaining layouts match their handlers field for field: `HandleGroupAssistantLeaderOpcode` (guid + `uint8 flag`, GroupHandler.cpp:536-541), `HandlePetSpellAutocastOpcode` (guid + `uint32 spellid` + `uint8 state`, PetHandler.cpp:713-720) and `HandleBattlemasterJoinOpcode` (guid + `uint32 mapId` + `uint32 instanceId` + `uint8 joinAsGroup`, BattleGroundHandler.cpp:91-104). It is wired into `ClientOpcodeMessage` reading ahead of the typed fallback and rebuilds the typed variants, so the `server.rs` dispatch arms are untouched. Pinned by `group_assistant_leader_accepts_any_nonzero_flag_byte`, `pet_spell_autocast_and_battlemaster_join_read_plain_flag_bytes`, `toggle_pvp_uses_the_body_size_as_its_discriminant` and the `#[should_panic(expected = "invalid integer for bool: 2")]` `typed_crate_panics_on_a_flag_byte_the_reference_accepts` (`cargo nextest run -p wire` 4/4 green 2026-08-03). Swept 2026-08-03 for anything left on a panicking reader: in `wow_world_messages-0.3.0` the only vanilla CMSG models using `read_bool_u8` are `cmsg_battlemaster_join` (migrated here) and `cmsg_set_faction_inactive` (already on the pre-existing `read_faction_toggle` lane), and `read_bool_u32` appears only in SMSG models plus `trade_slot`, none of which the server ever decodes — so the inbound network path is clear.

## F3: opcode 0x2CE `CMSG_MOVE_TIME_SKIPPED` is not dispatched [severity: major]
- C++: src/game/MotionGenerators/MovementHandler.cpp:777 `HandleMoveTimeSkippedOpcode` — reads `guid + u32 timeSkipped`, verifies the guid is the current mover, adds the delta to `mover->m_movementInfo.stime` and `.ctime`, feeds `m_anticheat->TimeSkipped`, then relays `MSG_MOVE_TIME_SKIPPED` (packed guid + delta) to the set except the sender.
- Rust: absent. `rg -n "TIME_SKIPPED|time_skipped" bin crates` returns zero hits; `movement_relay` (bin/vanilla-world/src/server.rs:3335) has no arm, and `crates/wire`'s `is_movement_opcode` (wire/src/lib.rs:819-828) does not cover `0x2CA`/`0x2CE`. The packet reaches the fallthrough at server.rs:3296 and is logged as an unhandled in-world opcode.
- Difference: the client sends this whenever its own clock jumps (alt-tab, zone load, lag spike). The server's copy of the mover's movement timestamps never absorbs the jump, so the drift is permanent and cumulative, and observers never receive the relay.
- Reachability: routine — every client stall emits one.
- Suggested fix: dispatch it, add the delta to the tracked movement timestamps, and relay the packed-guid form to nearby players. Canonical ledger carrier: `MOVEMENT_SWEEP#F1` / `movement__MovementHandler#F3`, both still OPEN and confirmed active by this audit.
- Resolution: FIXED. `MapCommand::MoveTimeSkipped { player, mover, skipped }` (world.rs:5942) → `MapHandle::move_time_skipped` (world.rs:7529) → map-loop arm (world.rs:14985) → `MapState::move_time_skipped` (world.rs:55252). It reproduces the two observable halves: the "ignore updates not for current player" gate against the new `client_mover` (world.rs:55289), and the relay of `MSG_MOVE_TIME_SKIPPED` — **opcode `0x0319`** (world.rs:420, read from `Opcodes.h:831`; `0x02CE` is the inbound CMSG, `Opcodes.h:756`) — with body `packed_guid(mover) + u32 skipped` (`time_skipped_relay_body`, world.rs:444) to `players_near_pos_except(mover, player)` (world.rs:55307), the port of `SendMessageToSetExcept` whose broadcast centre is the **mover**, not the sender. Dispatch arm at bin/vanilla-world/src/server.rs:2765 (the gtker `CMSG_MOVE_TIME_SKIPPED` is `Guid + u32 lag`, a plain 8-byte guid matching `recv_data >> guid >> timeSkipped`, so no `crates/wire` work was needed inbound).
- **Correction found while fixing — the `stime`/`ctime` accumulate is stock-build dead state.** `mover->m_movementInfo.stime += timeSkipped; .ctime += timeSkipped;` writes two fields that **nothing in the stock build reads**: `rg 'stime|ctime'` over the whole reference tree returns only the `MovementInfo` declaration (`Object.h:875-876`), this write site, and `src/game/Anticheat/module/…` — the optional closed module compiled only under `USE_ANTICHEAT`. The adjacent `m_anticheat->TimeSkipped(guid, ms)` is likewise `NullSessionAnticheat::TimeSkipped`, whose body is `{}` (`Anticheat.hpp:272`). Carrying per-unit timestamps in this port would therefore be unread state, so the relay + mover gate is the whole of the default behaviour; the ledger entries `MOVEMENT_SWEEP#F1` / `movement__MovementHandler#F3` should be closed on that basis, not on "timestamps now tracked".
  - RED: `FAIL [   0.012s] (27/42) vanilla-world server::tests::move_time_skipped_is_dispatched`, plus the relay-layout test failing to build: `error[E0425]: cannot find value MSG_MOVE_TIME_SKIPPED in this scope --> crates/world-core/src/world.rs:62785:13`.
  - GREEN: `PASS vanilla-world server::tests::move_time_skipped_is_dispatched` and
    `PASS [   0.003s] (4/4) world-core world::tests::time_skipped_relay_is_a_packed_guid_and_the_delta` — a golden byte test pinning `[0b0000_0011, 0x07, 0x01, 0xFA, 0x00, 0x00, 0x00]` for guid `0x107` + 250 ms, and the `0x0319` opcode.
- Pass 1's blocking note, kept for the record (its two required changes are what pass 2 implemented):
  1. `crates/world-core/src/world.rs` — the port keeps **no** server-side copy of the mover's `MovementInfo` timestamps (`stime`/`ctime`): `MapCommand::MoveTo` carries only a `Position` plus the verbatim client bytes it relays, so there is nothing for the delta to be added to. Required: carry `ctime`/`stime` per unit (next to the existing motion state), a `MapCommand::MoveTimeSkipped { player, mover, skipped: u32 }` + `MapHandle::move_time_skipped`, and a handler that (a) returns unless `mover == GetMover()` (the port's mover is the player unless a possess is active — see `send_client_control`, world.rs:38794), (b) adds `skipped` to both timestamps, (c) broadcasts `MSG_MOVE_TIME_SKIPPED` — **opcode `0x0319`** (`Opcodes.h:831`; `0x02CE` is the inbound `CMSG_MOVE_TIME_SKIPPED`) — with body `packed_guid(mover) + u32 skipped` to the set **except** the sender (`SendMessageToSetExcept`).
  2. `bin/vanilla-world/src/server.rs` — then one arm: `ClientOpcodeMessage::CMSG_MOVE_TIME_SKIPPED(skip) => map.move_time_skipped(player_guid, ObjectGuid::from_raw(skip.guid.guid()), skip.time)`. The gtker model (`cmsg_move_time_skipped`, `guid: Guid` + `time: u32`) matches the C++ `recv_data >> guid >> timeSkipped` (a full 8-byte guid, not packed), so **no `crates/wire` work is needed for the inbound side**; only the outbound relay body needs `wire::write_packed_guid`.
  Verified while blocked: `MapHandle` (world.rs:6938-8435) exposes no command that could carry this, and no generic "broadcast to the set" entry point exists, so no faithful partial is expressible in the allowed file.

## F4: opcode 0x2B3 `CMSG_SELF_RES` is not dispatched (and `PLAYER_SELF_RES_SPELL` does not exist) [severity: major]
- C++: src/game/Spells/SpellHandler.cpp:554 `HandleSelfResOpcode` — if `PLAYER_SELF_RES_SPELL` is non-zero, look the spell up and `CastSpell(_player, spellInfo, TRIGGERED_NONE)`, then clear the field.
- Rust: absent from the dispatch. The *effect* behind it is ported (`SPELL_EFFECT_SELF_RESURRECT` 94 → `resurrect_ops::self_resurrect`, crates/world-core/src/world.rs:22493), but `rg -n "SELF_RES_SPELL|self_res_spell" crates bin` returns zero hits — the player field that arms the popup is not modelled at all.
- Difference: the Soulstone / Reincarnation / Ankh "Accept" button is unreachable. A warlock who soulstones and dies gets no self-res prompt, and even a hand-sent opcode would do nothing because the field it reads does not exist.
- Reachability: every soulstoned death, every shaman Reincarnation and Ankh.
- Suggested fix: add `PLAYER_SELF_RES_SPELL` to the player update fields (set by the soulstone/reincarnation aura on death, cleared on use), then dispatch `CMSG_SELF_RES` to cast it.
- **STILL OPEN — BLOCKED on `crates/world-core/src/world.rs`, re-verified 2026-08-01 rather than
  assumed.** The C++ was re-read in full (`Spells/SpellHandler.cpp:553-566`): the whole handler is
  `if (GetUInt32Value(PLAYER_SELF_RES_SPELL)) { LookupEntry(that value); if (spellInfo)
  CastSpell(_player, spellInfo, TRIGGERED_NONE); SetUInt32Value(PLAYER_SELF_RES_SPELL, 0); }` — i.e.
  the *entire* behaviour is a read-cast-clear of one player update field, `PLAYER_SELF_RES_SPELL =
  0x40C + UNIT_END` (`Entities/UpdateFields.h:246`), and the opcode body is empty. The dispatch
  layer cannot express any of it: `rg -n 'SELF_RES_SPELL|self_res_spell' crates bin` is still 0
  hits, so the field does not exist to read, `MapHandle` (world.rs) exposes no accessor for it, and
  `map.cast_spell` would need a spell id the session cannot know. Dispatching the opcode to nothing
  would be a stub, which this repo bans. Required in `crates/world-core/src/world.rs`: the player
  field itself (armed by the Soulstone / Reincarnation / Ankh aura when the player dies, per
  `Player::KillPlayer`'s self-res arm), plus a `MapCommand::SelfRes { player }` +
  `MapHandle::self_res` whose handler casts the stored spell on the caster with the port's
  `TRIGGERED_NONE` equivalent and then zeroes the field. Only then is the one-line arm here
  (`ClientOpcodeMessage::CMSG_SELF_RES => map.self_res(player_guid)`) meaningful. Opcode re-checked
  by number: `CMSG_SELF_RES = 0x2B3` (`Opcodes.h:729`).
- Resolution: FIXED, both halves — the field is armed *and* read, so no dead column.
  **Write side.** `MapData::self_res_spells` (crates/world-core/src/world.rs:17714) holds the armed
  spell and `MapState::set_self_res_spell` (world.rs:51311) mirrors it into the private
  `PLAYER_SELF_RES_SPELL` word so the client's release popup appears at all; it early-returns on an
  unchanged value, as `Object::SetUInt32Value` does. `MapState::resurrection_spell_id`
  (world.rs:51334) is `Player::GetResurrectionSpellId` verbatim: the Soulstone dummies are matched
  by *shape* (`SpellVisual == 99 && SpellIconID == 92`) and mapped 20707→3026, 20762→20758,
  20763→20759, 20764→20760, 20765→20761, 27239→27240; then Twisting Nether 23701 on a
  `roll_chance_i(10)` → 23700; then Reincarnation (`HasSpell(20608)` + `IsSpellReady(21169)` +
  an Ankh 17030), in that order. `kill_player` (world.rs:38993) resolves it **before** the aura wipe
  — the Soulstone dummy is one of the auras death sheds — and writes it back after
  `apply_known_passives` (world.rs:39054), exactly where `Player::SetDeathState` does. The
  Spirit-of-Redemption arm gets the same save/restore (`enter_spirit_of_redemption`,
  world.rs:38878/38893), which is the one case the reference's "carry the already-armed value" branch
  exists for. `end_ghost` (world.rs:39366) clears it: that is this port's single back-to-life funnel
  (all six resurrect paths call it — spirit healer, corpse reclaim, accepted resurrect, self-res, BG
  revive, GM `.revive`), so it is the exact counterpart of
  `if (IsAlive() && !cur) SetUInt32Value(PLAYER_SELF_RES_SPELL, 0)`. Without that clear one Soulstone
  would re-arm on every later death.
  **Read side.** `MapCommand::SelfRes` (world.rs:6927) → `MapHandle::self_res` (world.rs:8779) →
  map-loop arm (world.rs:16140) → `MapState::self_res` (world.rs:51290): read, look the spell up,
  cast, clear. The cast goes through `cast_state::execute_cast(…, triggered = false)` rather than
  `begin_cast`, because `begin_cast` is the port of `HandleCastSpellOpcode` and carries its
  spellbook gate (`!player.spells.contains(&spell_id)` → silent drop) — and none of 3026 / 20758-61
  / 23700 / 21169 is a spellbook entry. The reference's `_player->CastSpell(…, TRIGGERED_NONE)` is
  `Unit::CastSpell`, which does not consult the spellbook either; `execute_cast` with
  `triggered = false` still takes reagents (the Ankh) and starts the cooldown, which is what makes
  Reincarnation cost anything. Dispatch arm at bin/vanilla-world/src/server.rs:2120.
  **Constants checked by number, and one was not what its name said**: `CMSG_SELF_RES = 0x2B3`
  (`Opcodes.h:729`); `PLAYER_SELF_RES_SPELL = 0x40C + UNIT_END(188) = 1224`, which
  `UpdateFields.cpp:300` reports as `0x4C8` — that column *looks* like a byte offset and is not
  (1224 × 4 = 0x1320); the first draft of the golden test asserted the byte reading and failed.
  1224 also agrees with the typed crate's `set_player_self_res_spell` → `set_int(1224, …)`.
  Live DB check of the spell shapes the lookup depends on: 20707/20762-65 all read
  `spellvisual = 99, spelliconid = 92, effectapplyauraname1 = 4`; 23701 reads visual **0**, icon 92
  (so it correctly misses the Soulstone arm and lands on its own); 27239 is absent from
  `vanilla.spell_template`, as expected for a TBC rank; 3026/20758-61/23700/21169 all carry
  `attributes = 0x800000` (`SPELL_ATTR_ALLOW_CAST_WHILE_DEAD`) and effect 94.
  - RED: `error[E0425]: cannot find value `PLAYER_SELF_RES_SPELL` in this scope` (the pinning test
    against a pristine `git archive HEAD` tree), and
    `FAIL vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched` —
    "CMSG_SELF_RES has no arm in handle_in_world, so the Soulstone / Reincarnation Accept button
    does nothing".
  - GREEN: `PASS world-core world::tests::the_self_res_field_lands_on_word_1224` (a golden byte test
    pinning mask word 38 / bit 8 and the value block) and
    `PASS vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched`.
  - No harness for the `MapState` halves (`kill_player` / `self_res` / `end_ghost`): every one needs
    a live `MapState`, which needs a live `PgPool`. The pure pieces are pinned; the wiring is not.

## F5: opcode 0x19B `CMSG_QUEST_CONFIRM_ACCEPT` is not dispatched [severity: major]
- C++: src/game/Quests/QuestHandler.cpp:466 `HandleQuestConfirmAccept` — reads `u32 quest`, requires `QUEST_FLAGS_PARTY_ACCEPT`, resolves `_player->GetDividerGuid()` to the sharer, requires group membership (raid if `IsAllowedInRaid`, party otherwise), then `CanAddQuest(pQuest, true)` → `AddQuest(pQuest, nullptr)` (the nullptr giver is deliberate — it stops the DB script double-running) and `ClearDividerGuid()`.
- Rust: absent from the dispatch. The port has no divider-guid model at all: `push_quest_to_party` (crates/world-core/src/world.rs:49573) routes every acceptance through the giver-agnostic `questgiver_ops::questgiver_query_quest`, and no code sets or reads a divider.
- Difference: a quest flagged `QUEST_FLAGS_PARTY_ACCEPT` — the confirm-dialog class used by group/escort quests — can never be accepted through the share path.
- Reachability: every shared `PARTY_ACCEPT` quest.
- Suggested fix: add a divider guid to the player state (set when `push_quest_to_party` offers, cleared on confirm/decline) and dispatch `CMSG_QUEST_CONFIRM_ACCEPT` against it with the raid/party membership gate.
- **STILL OPEN — BLOCKED on `crates/world-core/src/world.rs`, re-verified 2026-08-01.** C++ re-read
  at `Quests/QuestHandler.cpp:465-498`; the finding's reading is exact, including the deliberate
  `AddQuest(pQuest, nullptr)`. Every input the handler needs is world state the dispatch layer
  cannot reach: the quest template's `QUEST_FLAGS_PARTY_ACCEPT`, the *divider guid*, and
  `IsInGroup`/`IsInParty`. `rg -n 'divider|Divider' crates/world-core/src` is **0 hits** — the
  divider is not modelled anywhere, and it is written by the *other* side of the circuit
  (`HandlePushQuestToParty` sets `pPlayer->SetDividerGuid(_player->GetObjectGuid())` at
  `QuestHandler.cpp:596`, inside the port's `push_quest_to_party`, world.rs). Required in
  `crates/world-core/src/world.rs`: a per-player divider guid set by `push_quest_to_party` and
  cleared on confirm/decline/logout, plus `MapCommand::QuestConfirmAccept { player, quest }` +
  `MapHandle::quest_confirm_accept` running the flag test, the group/party gate and
  `CanAddQuest`/`AddQuest` with no quest-giver. Opcode re-checked by number:
  `CMSG_QUEST_CONFIRM_ACCEPT = 0x19B` (`Opcodes.h:449`).
- Resolution: FIXED, and the missing piece turned out to be **larger than the finding said**: the
  divider is written in *two* places upstream, not one. `HandlePushQuestToParty` sets it
  (`QuestHandler.cpp:596`), but so does `HandleQuestgiverAcceptQuestOpcode`'s `PARTY_ACCEPT` arm
  (`QuestHandler.cpp:176`) — and that second one is the arm that actually raises the confirmation
  box this opcode answers. Without it the port could have grown a divider that nothing on the
  `PARTY_ACCEPT` path ever set.
  **The divider.** `MapData::quest_dividers` (crates/world-core/src/world.rs:17707), a per-player
  guid held map-side like `selections`/`resurrect_requests`: an offer and its answer are seconds
  apart and the share only reaches groupmates inside ten yards. Dropped in `drop_session_state`
  (world.rs:63178).
  **Producers.** `push_quest_to_party` (world.rs:51160) sets it alongside the details packet and now
  also runs the `QUEST_PARTY_MSG_BUSY` gate the port never had (`if (pPlayer->GetDividerGuid())`,
  `QuestHandler.cpp:587`) — last, so it can only downgrade an otherwise-eligible member.
  `questgiver_ops::raise_party_accept_confirmations` (crates/world-core/src/world/questgiver_ops.rs:248)
  is the `PARTY_ACCEPT` fan-out: every groupmate who passes `CanTakeQuest` gets the accepter as
  divider, an empty `SMSG_GOSSIP_COMPLETE` and `SMSG_QUEST_CONFIRM_ACCEPT{quest_id, title, guid}`
  (the typed model's field order was checked against `Player::SendQuestConfirmAccept` and agrees).
  The `CloseGossip` is written as the bare packet, **not** through the port's `close_gossip`, because
  `PlayerMenu::CloseGossip` does not clear the menu — the same trap F16 recorded.
  **Consumers.** `MapState::quest_confirm_accept` (world.rs:51193) runs the reference's gates in
  order: `QUEST_FLAGS_PARTY_ACCEPT` (0x2, read from `QuestDef.h:134`), the divider resolving to a
  live player, then `IsInGroup` for an `IsAllowedInRaid` quest versus `IsInParty` otherwise — the
  new `MapState::in_same_party` (world.rs:53200) is `in_same_group` plus a subgroup match, which is
  what `Group::SameSubGroup` means and what the existing `in_same_group` alone did not express.
  `IsAllowedInRaid` reuses the already-ported `QuestTemplate::is_allowed_in_raid_cfg` with
  `config.quests.ignore_raid`. Then `add_quest_to_log(player, ObjectGuid::default(), quest)` — the
  **null giver is load-bearing**, it is what stops the quest's DB start script running a second
  time — and the divider is cleared. Dispatch arm at bin/vanilla-world/src/server.rs:2102.
  **Bot regression caught inside this change (rule 3).** Setting a divider on every share recipient
  would have bricked quest sharing to server-side bots: a bot has no client to answer the dialog, so
  its divider would never clear and every later share would come back BUSY. The reference has the
  same split — `HandlePushQuestToParty`'s `BUILD_DEPRECATED_PLAYERBOT` arm hands a bot straight to
  `PlayerbotAI::AcceptQuest` and sets **no** divider (`QuestHandler.cpp:598-606`) — so
  `push_quest_to_party` (world.rs:51152) now branches on `is_bot` and accepts immediately for a bot.
  Side effect, and an improvement: bots previously ignored shared quests entirely (they only ever
  accepted from an NPC/GO giver, `bot_ops.rs:2252/2268/2324`).
  **Measured against the live DB** (`vanilla.quest_template`, 4245 rows): **170** quests carry
  `QUEST_FLAGS_PARTY_ACCEPT`, 2566 carry `SHARABLE`, 40 carry both, 304 are `type = 62`
  (`QUEST_TYPE_RAID`, the only column `IsAllowedInRaid` reads). So this is not a rare path.
  - RED: `FAIL [   0.003s] (1/1) vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched`
    — "CMSG_QUEST_CONFIRM_ACCEPT has no arm in handle_in_world, so a QUEST_FLAGS_PARTY_ACCEPT quest
    can never be confirmed" (run against a pristine `git archive HEAD` tree carrying only the test),
    plus `error[E0425]: cannot find value `QUEST_FLAGS_PARTY_ACCEPT` in this scope`.
  - GREEN: `PASS vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched`;
    `PASS world-core world::tests::the_self_res_field_lands_on_word_1224` also asserts
    `QUEST_FLAGS_PARTY_ACCEPT == 0x2` by number.
  - No harness for the gate itself: `quest_confirm_accept`, `in_same_party` and the fan-out all read
    `MapState`, which needs a live `PgPool`. Stated rather than papered over.

## F6: opcode 0x276 `MSG_QUEST_PUSH_RESULT` is not dispatched (quest sharing is one-way) [severity: major]
- C++: src/game/Quests/QuestHandler.cpp:613 `HandleQuestPushResult` — reads `guid + u8 msg` from the *sharee*, finds the divider (the sharer), sends `MSG_QUEST_PUSH_RESULT{guid, msg}` to that session, and clears the divider.
- Rust: the port **sends** the opcode (crates/world-core/src/world.rs:49633, inside `push_quest_to_party`) but never receives it — no arm in server.rs.
- Difference: the sharer only ever sees the server's own eligibility verdict computed at offer time (`HaveQuest` / `LogFull` / `TooFar` / `SharingQuest` / …). The groupmate's actual accept or decline never reaches them, so the "X declined your quest" / accept confirmation is missing.
- Reachability: every quest share to an eligible groupmate.
- Suggested fix: dispatch it alongside the divider-guid work in F5 and relay the sharee's byte to the sharer verbatim.
- **STILL OPEN — BLOCKED on `crates/world-core/src/world.rs`, re-verified 2026-08-01.** C++ re-read
  at `Quests/QuestHandler.cpp:612-628`: `recvPacket >> guid >> msg;` then
  `if (Player* pPlayer = ObjectAccessor::FindPlayer(_player->GetDividerGuid()))` →
  `MSG_QUEST_PUSH_RESULT{guid, msg}` to **that** player's session → `ClearDividerGuid()`. Note the
  guid the relay carries is the one out of the *body*, not the divider. Two things put this out of
  the dispatch layer's reach and both were checked, not assumed: (a) the divider guid does not exist
  in the port at all (`rg divider crates/world-core/src` = 0 hits) — see F5; (b) the packet is
  delivered to a **different** player's session, which in this port is the two-hop
  `MapCommand` → `WorldCommand` route that F9 had to build for `CHAT_MSG_IGNORED`
  (world.rs:8887 / :11548). The dispatch layer can only write to its own socket. Required in
  `crates/world-core/src/world.rs`: `MapCommand::QuestPushResult { player, subject, msg }` +
  `MapHandle::quest_push_result`, resolving the divider through the online registry the way
  `MapState::chat_ignored` does, sending the 9-byte body `Guid subject + u8 msg` under
  `MSG_QUEST_PUSH_RESULT`, then clearing the divider. Opcode re-checked by number:
  `MSG_QUEST_PUSH_RESULT = 0x276` (`Opcodes.h:668`) — the same opcode the port already *emits* at
  world.rs, so it is a genuinely bidirectional MSG_.
- Resolution: FIXED, on the two-hop route F9 built, as the finding required. `MapCommand::QuestPushResult
  { player, subject, message }` (crates/world-core/src/world.rs:6917) → `MapHandle::quest_push_result`
  (world.rs:8765) → map-loop arm (world.rs:16131) → `MapState::quest_push_result` (world.rs:51241),
  which resolves the divider and returns `WorldCommand::QuestPushResult { sharer, subject, message }`
  (world.rs:9435); the world loop (world.rs:12129) looks the sharer up in the online registry — the
  same guid-keyed registry `chat_ignored` uses — and writes the packet to their session, silently
  dropping it when they are gone. Dispatch arm at bin/vanilla-world/src/server.rs:2109.
  Two details the finding flagged are honoured literally: the relayed guid is the one out of the
  **body** (`subject`), not the divider's; and the whole body including `ClearDividerGuid()` lives
  inside `if (Player* pPlayer = FindPlayer(divider))`, so **no divider means nothing happens and the
  divider is not cleared** — `quest_push_result` returns `None` before touching the map.
  The sibling emitter `MapState::send_push_to_party_response` (world.rs:51170) is now the single
  spelling of `Player::SendPushToPartyResponse` and is used by `push_quest_to_party` and by the
  accept path's `QUEST_PARTY_MSG_ACCEPT_QUEST` notice. That leaves two emitters of this opcode in
  the port (the map-local helper and the world-loop relay) — which mirrors the oracle, where
  `Player::SendPushToPartyResponse` and `HandleQuestPushResult`'s inline `WorldPacket` are also two
  separate builders.
  **The other half of the circuit, which the finding did not name.** `HandleQuestgiverAcceptQuestOpcode`
  also reports back: `if (Player* pPlayer = FindPlayer(GetDividerGuid())) { pPlayer->SendPushToPartyResponse(
  _player, QUEST_PARTY_MSG_ACCEPT_QUEST); ClearDividerGuid(); }` (`QuestHandler.cpp:153-157`). That is
  now at crates/world-core/src/world/questgiver_ops.rs:177, and the handler's reject arms
  clear the divider too (:150, :160, :168) — the port previously cleared nothing anywhere.
  - RED: `FAIL vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched` —
    "MSG_QUEST_PUSH_RESULT has no INBOUND arm in handle_in_world, so quest sharing is one-way: the
    sharer never learns what the groupmate did".
  - GREEN: `PASS vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched`.
  - No harness for the map/world hop: both ends need a live `MapState`/world loop, i.e. a `PgPool`.
  - **Wire-lane caveat, filed as F24**: the typed inbound model parses the byte through
    `QuestPartyMessage::try_from`, which errors on anything above 8; upstream reads a plain `uint8`
    and relays it verbatim. Every byte a real client sends (2 accept / 3 decline) round-trips
    exactly; a crafted byte is dropped at decode rather than relayed.

## F7: opcode 0x102 `CMSG_EMOTE` is not dispatched [severity: minor]
- C++: src/game/Chat/ChatHandler.cpp:789 `HandleEmoteOpcode` — reads `u32 emote`; returns if dead or `UNIT_FLAG_PREVENT_ANIM`; restricts to `EMOTE_ONESHOT_NONE` / `EMOTE_ONESHOT_WAVE` ("the only emotes hardcoded in client"); then `InterruptSpellsAndAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ANIM_CANCELS)` and `HandleEmoteCommand(emote)`.
- Rust: absent. `CMSG_TEXT_EMOTE` (0x104) is handled at bin/vanilla-world/src/server.rs:2705, but that is the slash-command path and a different opcode.
- Difference: the client's hardcoded wave/none animation never plays, and — the part that is not cosmetic — `AURA_INTERRUPT_FLAG_ANIM_CANCELS` never fires from an emote, so auras that upstream would break on an animation survive.
- Reachability: any client-side emote animation.
- Suggested fix: dispatch it with the alive / `PREVENT_ANIM` gate, the two-value whitelist, and the anim-cancel aura interrupt.
- Resolution: FIXED, exactly as pass 1 specced. `MapCommand::Emote { player, emote }` (world.rs:5926) → `MapHandle::emote` (world.rs:7512) → map-loop arm (world.rs:14980) → `MapState::client_emote` (world.rs:55177). The gate is the pure `client_emote_admitted(alive, unit_flags, emote)` (world.rs:428) — alive, no `UNIT_FLAG_PREVENT_ANIM` (`0x2000_0000`, world.rs:424, read from `Unit.h:494` not from a name), and `emote ∈ {EMOTE_ONESHOT_NONE 0, EMOTE_ONESHOT_WAVE 3}` (`SharedDefines.h:749,752`). It gates *before* interrupting, as the reference does. `InterruptSpellsAndAurasWithInterruptFlags` is ported as its two halves (`Unit.cpp:4419-4423`): `break_spell_channel(ANIM_CANCELS)` = `InterruptSpellsWithChannelFlags`, then `aura_state::interrupt_auras(ANIM_CANCELS)` = `RemoveAurasWithInterruptFlags`. (The sibling `client_stand_state_change`, world.rs:55089, runs only the aura half for the same flag — a pre-existing narrower port, left alone.) `HandleEmoteCommand` then broadcasts `SMSG_EMOTE` via `broadcast_near`, which includes the sender — correct here, because `HandleEmoteCommand` passes `SendMessageToSet(data, **true**)` (`Unit.cpp:2325-2331`), unlike F15's `false`. Dispatch arm at bin/vanilla-world/src/server.rs:2726; `map.text_emote` was not reused, per the spec.
  - RED: `FAIL [   0.012s] (21/42) vanilla-world server::tests::emote_is_dispatched`, plus the world-core gate test failing to build against the missing helper:
    ```
    error[E0425]: cannot find function `client_emote_admitted` in this scope
         --> crates/world-core/src/world.rs:62729:17
    error[E0425]: cannot find value `UNIT_FLAG_PREVENT_ANIM` in this scope
         --> crates/world-core/src/world.rs:62737:47
    ```
  - GREEN: `PASS vanilla-world server::tests::emote_is_dispatched` and
    `PASS [   0.003s] (3/4) world-core world::tests::client_emote_admits_only_the_two_hardcoded_animations`

## F8: opcode 0x193 `CMSG_QUESTLOG_SWAP_QUEST` is not dispatched [severity: minor]
- C++: src/game/Quests/QuestHandler.cpp:421 `HandleQuestLogSwapQuest` — reads two `u8` slots, rejects equal slots and anything `>= MAX_QUEST_LOG_SIZE`, then `Player::SwapQuestSlot(slot1, slot2)`.
- Rust: absent; no `SwapQuestSlot` equivalent exists (`rg -n "swap_quest|SwapQuestSlot" crates bin` = 0 hits). The port owns the slot layout (`quests::full_log_fields`, `log_slot_fields`), so the state to swap exists.
- Difference: dragging a quest to reorder the log does nothing, and the ordering is persisted state the client's tracker keys on, so the divergence survives relog.
- Reachability: any quest-log reorder.
- Suggested fix: dispatch it and swap the two `QuestSlot` entries, re-emitting the affected `log_slot_fields`.
- **STILL OPEN — BLOCKED on `crates/world-core/src/world.rs` (+ `crates/world-core/src/entities.rs`),
  re-verified 2026-08-01.** Both halves of the C++ were re-read: the handler
  (`Quests/QuestHandler.cpp:420-431`) is `recv_data >> slot1 >> slot2;` with the
  `slot1 == slot2 || slot1 >= MAX_QUEST_LOG_SIZE || slot2 >= MAX_QUEST_LOG_SIZE` rejection, and
  `Player::SwapQuestSlot` (`Entities/Player.h:1295-1305`) is a raw word-for-word exchange of the two
  `MAX_QUEST_OFFSET`-word blocks at `PLAYER_QUEST_LOG_1_1 + MAX_QUEST_OFFSET * slot` — i.e. it
  operates directly on the player's update fields, which this port models as
  `Player::quest_log: Vec<QuestSlot>` (crates/world-core/src/entities.rs) rendered through
  `quests::log_slot_fields` / `full_log_fields`. `rg -n 'swap_quest|SwapQuestSlot' crates bin` is
  still 0 hits and `MapHandle` exposes only `questlog_remove_quest`, so there is no command to route
  to. The gate itself (`slot1 != slot2`, both `< MAX_QUEST_LOG_SIZE = 20`) is expressible here, but a
  gate in front of nothing is a stub. Required in `crates/world-core/src/world.rs`:
  `MapCommand::QuestlogSwapQuest { player, slot1, slot2 }` + `MapHandle::questlog_swap_quest` whose
  handler swaps the two `quest_log` entries **by slot index** (the port's log is a `Vec` whose order
  *is* the slot order, so a `swap` is the exact analogue of the field-block exchange) and re-emits
  both slots' `log_slot_fields`. Opcode re-checked by number: `CMSG_QUESTLOG_SWAP_QUEST = 0x193`
  (`Opcodes.h:441`).
- Resolution: FIXED. `MapCommand::QuestlogSwapQuest` (crates/world-core/src/world.rs:6909) →
  `MapHandle::questlog_swap_quest` (world.rs:8750) → map-loop arm (world.rs:16123) →
  `MapState::questlog_swap_quest` (world.rs:51265). The gate is the pure
  `questlog_swap_admitted(slot1, slot2)` (world.rs:498) — distinct slots, both under
  `MAX_QUEST_LOG_SIZE` (20) — and it lives beside the swap it guards rather than in the session arm,
  so the reference's `return` sits in front of the same state. The swap itself is
  `player.quest_log.swap(a, b)` plus a re-emit of `quests::full_log_fields`, which is the exact
  analogue of `Player::SwapQuestSlot`'s word-for-word exchange of the two `MAX_QUEST_OFFSET` blocks
  because this port's log is a `Vec<QuestSlot>` whose order *is* the slot order. Dispatch arm at
  bin/vanilla-world/src/server.rs:2095.
  One recorded narrowing: the reference swaps raw update-field words, so a slot past the end of a
  dense log is a legal *empty* block and the exchange moves the quest into it. This port cannot hold
  a hole (`questlog_remove_quest` compacts with `Vec::remove`), so a pair naming a slot at or past
  `quest_log.len()` is left alone. The 1.12 quest-log UI only ever drags between two occupied rows,
  so no client-reachable case differs; noted rather than hidden.
  - RED: `FAIL vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched` —
    "CMSG_QUESTLOG_SWAP_QUEST has no arm in handle_in_world, so dragging a quest to reorder the log
    does nothing"; plus `error[E0425]: cannot find function `questlog_swap_admitted` in this scope`.
  - GREEN: `PASS world-core world::tests::questlog_swap_rejects_equal_and_out_of_range_slots` and
    `PASS vanilla-world server::tests::quest_sharing_and_self_res_are_dispatched`.

## F9: opcode 0x225 `CMSG_CHAT_IGNORED` is not dispatched [severity: minor]
- C++: src/game/Chat/ChatHandler.cpp:900 `HandleChatIgnoredOpcode` — reads the ignoring player's guid, builds a `CHAT_MSG_IGNORED` packet naming the sender via `ChatHandler::BuildChatPacket`, and sends it to that player's session.
- Rust: absent. The ignore list itself is ported (`CMSG_ADD_IGNORE` at bin/vanilla-world/src/server.rs:2445, `CMSG_DEL_IGNORE` at :2454) but not the client-driven notification.
- Difference: whispering someone who has ignored you produces no "You are being ignored" reply — the whisper simply vanishes.
- Reachability: every whisper to an ignoring player.
- Suggested fix: dispatch it and emit the `CHAT_MSG_IGNORED` chat packet back to the whisperer.
- Resolution: FIXED. Two hops, because the recipient is another player's session and may be on another map: `MapCommand::ChatIgnored { player, whisperer }` (world.rs:5953) → `MapHandle::chat_ignored` (world.rs:7544) → map-loop arm (world.rs:14991) → `MapState::chat_ignored` (world.rs:55323), which resolves the ignoring player's *name* on their own map and returns `WorldCommand::ChatIgnored { ignorer, ignorer_name, whisperer }` (world.rs:8887); the world loop (world.rs:11548) looks the whisperer up in the online registry — the same guid-keyed registry `route_whisper` uses, and the equivalent of `sObjectMgr.GetPlayer(iguid)` — and sends the notice to their session, silently dropping it when they are gone. Dispatch arm at bin/vanilla-world/src/server.rs:2784.
- **Corrections found while fixing.** Pass 1 got the *direction* right (the body guid is the whisperer; the notice names the opcode's sender) but two details of the packet were wrong: (a) `CHAT_MSG_IGNORED` is **`0x16`**, not `0x09` (`SharedDefines.h:1532`); (b) the ignoring player's name is not a `senderName` field — `BuildChatPacket(data, CHAT_MSG_IGNORED, _player->GetName(), LANG_UNIVERSAL, CHAT_TAG_NONE, _player->GetObjectGuid())` passes it in the **`message`** parameter (`Chat.cpp:3614-3617` signature), and `CHAT_MSG_IGNORED` takes the `default:` case, which writes only `senderGuid`. Wire order is therefore `u8 0x16, u32 0, Guid ignorer, u32 strlen+1, name, u8 0`. `chat_ignored_notice` (world.rs:456) builds exactly that; the gtker `SMSG_MESSAGECHAT_ChatType::Ignored { sender2 }` variant was checked field-by-field against the C++ and agrees, so the typed lane is safe here.
  - RED: `FAIL [   0.013s] (23/42) vanilla-world server::tests::chat_ignored_is_dispatched`, plus the frame test failing to build against the missing `chat_ignored_notice`.
  - GREEN: `PASS vanilla-world server::tests::chat_ignored_is_dispatched` and
    `PASS [   0.002s] (1/4) world-core world::tests::the_ignored_notice_names_the_ignoring_player_in_the_message_slot` — a golden byte test pinning the six fields above, which is what catches both corrections.
- Pass 1's blocking note, kept for the record: the packet must be delivered to a **different** player's session (`player->GetSession()->SendPacket(data)`), and session routing by guid lives in world-core; the dispatch layer can only write to its own socket. Exact reference body re-read while blocking (`ChatHandler.cpp:899-914`): `ObjectGuid iguid; recv_data >> iguid; Player* player = sObjectMgr.GetPlayer(iguid); if (!player || !player->GetSession()) return; BuildChatPacket(data, CHAT_MSG_IGNORED, _player->GetName(), LANG_UNIVERSAL, CHAT_TAG_NONE, _player->GetObjectGuid()); player->GetSession()->SendPacket(data);` — note the direction, which the table row above states backwards: the guid **in the body is the whisperer** (the notice's recipient), and the packet names `_player`, the session that sent the opcode, i.e. the player doing the ignoring. Required change in `crates/world-core/src/world.rs`: `MapCommand::ChatIgnored { player, whisperer }` + `MapHandle::chat_ignored`, resolving `whisperer` through the world's online-player registry (the same route `MapHandle::whisper` already uses for cross-map delivery) and sending `SMSG_MESSAGECHAT` with `CHAT_MSG_IGNORED (0x09)`, `LANG_UNIVERSAL (0)`, the ignoring player's guid and name, `CHAT_TAG_NONE`. Then one arm here: `ClientOpcodeMessage::CMSG_CHAT_IGNORED(msg) => map.chat_ignored(player_guid, ObjectGuid::from_raw(msg.guid.guid()))`.

## F10: opcode 0x1F2 `MSG_TABARDVENDOR_ACTIVATE` is not dispatched inbound [severity: minor]
- C++: src/game/Entities/NPCHandler.cpp:52 `HandleTabardVendorActivateOpcode` — `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TABARDDESIGNER)`, then `SendTabardVendorActivate(guid)`.
- Rust: the port only ever emits this opcode, from the gossip option (crates/world-core/src/world/gossip_state.rs:962 `npc::option::TABARDDESIGNER => world.send(... MSG_TABARDVENDOR_ACTIVATE { guid })`). There is no inbound arm.
- Difference: the client sends the request directly when re-opening the designer without re-running gossip; that path yields no panel. The follow-up `MSG_SAVE_GUILD_EMBLEM` is already serviced (server.rs:2409), so only the entry point is missing.
- Reachability: guild tabard design, re-opened.
- Suggested fix: dispatch it with the `UNIT_NPC_FLAG_TABARDDESIGNER` interact check and reuse the existing send.
- Resolution: FIXED. `MapCommand::TabardVendorActivate { player, npc }` (world.rs:5938) → `MapHandle::tabard_vendor_activate` (world.rs:7523) → map-loop arm (world.rs:14982) → `MapState::tabard_vendor_activate` (world.rs:55216): the creature must exist, carry `npcflag::TABARDDESIGNER` (`0x0400`, re-checked against `Unit.h:520` — every other constant in the port's `npcflag` module was re-checked against `Unit.h:509-525` at the same time and all agree), and be within `INTERACTION_DISTANCE` (5.0) of the player; only then does it echo `MSG_TABARDVENDOR_ACTIVATE { guid }` back, the same packet the gossip option already emits. The gate is written the way the port's existing `GetNPCIfCanInteractWith` ports are (`valid_petitioner`, `world/petition_ops.rs:18`; `save_guild_emblem`'s tabard-vendor check, world.rs:19918) rather than inventing a new shape. Dispatch arm at bin/vanilla-world/src/server.rs:2753.
  - RED: `FAIL [   0.006s] (39/42) vanilla-world server::tests::tabardvendor_activate_is_dispatched_inbound` — "MSG_TABARDVENDOR_ACTIVATE has no inbound arm in handle_in_world, so re-opening the designer yields no panel".
  - GREEN: `PASS [   0.006s] (4/8) vanilla-world server::tests::tabardvendor_activate_is_dispatched_inbound`
  - Not ported from `GetNPCIfCanInteractWith` (no counterpart in this port, same as its sibling gates): the `IsTaxiFlying` / `UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL` / `isInvisibleForAlive` arms.
- Pass 1's blocking note, kept for the record: the reply itself is trivial (`MSG_TABARDVENDOR_ACTIVATE`, body = the 8-byte npc guid, to the requesting session), but the gate in front of it is `GetPlayer()->GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TABARDDESIGNER)` (`NPCHandler.cpp:51-64`), which needs the creature's npc flags, alive/hostility state and interaction distance — all map state. Emitting the panel unconditionally from the dispatch layer would be a *more* divergent port than dropping the packet, so nothing faithful is expressible here. Required change in `crates/world-core/src/world.rs`: `MapCommand::TabardVendorActivate { player, npc }` + `MapHandle::tabard_vendor_activate`, running the port's existing "can interact with npc flag" helper (the one behind `MapCommand::BinderActivate` / `ListInventory`) with `UNIT_NPC_FLAG_TABARDDESIGNER = 0x00000400` (`Unit.h:520`) and then the send that `world/gossip_state.rs:962` already performs for the gossip option. Then one arm here: `ClientOpcodeMessage::MSG_TABARDVENDOR_ACTIVATE(req) => map.tabard_vendor_activate(player_guid, ObjectGuid::from_raw(req.guid.guid()))`.

## F11: the three `HandleMoveFlagChangeOpcode` ACKs are not dispatched [severity: minor]
- C++: src/game/MotionGenerators/MovementHandler.cpp:597 `HandleMoveFlagChangeOpcode` serves `CMSG_MOVE_HOVER_ACK` (0x0F6), `CMSG_MOVE_FEATHER_FALL_ACK` (0x2CF) and `CMSG_MOVE_WATER_WALK_ACK` (0x2D0): reads `guid + u32 counter + MovementInfo + u32 isApplied`, calls `m_anticheat->OrderAck`, runs `ProcessMovementInfo`, then relays the matching `MSG_MOVE_HOVER` / `MSG_MOVE_FEATHER_FALL` / `MSG_MOVE_WATER_WALK` (packed guid + MovementInfo) to the set except the sender.
- Rust: none of the three is dispatched. The sibling ACK family *is* handled and even wire-migrated (`speed_ack!`/`plain_ack!`, crates/wire/src/lib.rs:1132-1144) — these three were simply not included.
- Difference: observers never see a hover / slow-fall / water-walk state change on another player, the movement counter ordering is never validated for them, and the `MovementInfo` they carry (a real position update upstream) is discarded. Note the port *does* apply water-walk (`gm_set_water_walk`, `creature_set_water_walk`) and feather-fall, so the state exists and only the acknowledgement is missing.
- Reachability: every Slow Fall / Levitate / water-walking effect on a player.
- Suggested fix: add the three opcodes to `read_movement_ack` in `crates/wire` (they share the ACK prefix, with a trailing `u32 isApplied` instead of the speed `f32`) and relay the matching `MSG_MOVE_*`.
- Resolution: BLOCKED — needs `crates/wire/src/lib.rs`, which this pass may not edit. These three bodies carry a `MovementInfo`, and this port's standing rule (wire/src/lib.rs:35-40, 819-828) is that **no** `MovementInfo` is decoded by the gtker model, because it puts `MOVEFLAG_ONTRANSPORT` at `0x200` where 1.12 uses `0x0200_0000` (`Object.h`): dispatching the typed variant would mis-read every packet sent from a boat/zeppelin and could hand `map.move_to` a garbage position — worse than the current drop. Required change in `crates/wire/src/lib.rs`: a third macro next to `speed_ack!`/`plain_ack!` in `read_movement_ack` — `flag_ack!` = the shared `guid: u64 + counter: u32 + MovementInfo` prefix plus a trailing `u32 isApplied` — wired to `MOVE_HOVER_ACK (0x00F6)`, `MOVE_FEATHER_FALL_ACK (0x02CF)`, `MOVE_WATER_WALK_ACK (0x02D0)`, returning the verbatim `MovementInfo` bytes like the others do. Then in `bin/vanilla-world/src/server.rs`, three arms modelled exactly on the existing `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` arm (server.rs:1619-1662): `transport_offset_is_sane` gate, `map.move_to(...)` with the position/flags from `ack.info`, and the relay opcode set to `MSG_MOVE_HOVER (0x00F7)` / `MSG_MOVE_FEATHER_FALL (0x02B0)` / `MSG_MOVE_WATER_WALK (0x02B1)` (`Opcodes.h:285,726,727` — note these are *not* adjacent to their ACKs) with `wire::movement_relay_body(player_guid.raw(), movement_bytes)` — the reference's `data << guid.WriteAsPacked(); data << movementInfo;` to the set except the sender. The `m_anticheat->OrderAck(opcode, counter)` half has no counterpart in this port (no anticheat; the stock reference build's is `NullSessionAnticheat`, a no-op) and needs nothing.


- Pass 2 re-verification: still BLOCKED on `crates/wire/src/lib.rs`. The three relay opcodes were re-read from `Opcodes.h`: `MSG_MOVE_HOVER = 0x0F7` (:285), `MSG_MOVE_FEATHER_FALL = 0x2B0` (:726), `MSG_MOVE_WATER_WALK = 0x2B1` (:727) — pass 1's numbers are correct, and none is adjacent to its ACK. The world-core half is small once the decode lands: three `map.move_to` calls modelled on the existing `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` arm.

- Pass 3 (wire dispatch): **FIXED.** All five opcode numbers re-read from `Opcodes.h` before editing and confirmed: ACKs `0x0F6` (:284), `0x2CF` (:757), `0x2D0` (:758); relays `MSG_MOVE_HOVER = 0x0F7` (:285), `MSG_MOVE_FEATHER_FALL = 0x2B0` (:726), `MSG_MOVE_WATER_WALK = 0x2B1` (:727). Reference re-read at `MovementHandler.cpp:590-640`; the trailing `uint32 isApplied` is read and **never inspected again** (only the `MovementInfo` and the relay matter), and `m_anticheat->OrderAck` is `NullSessionAnticheat`'s no-op in the stock build, so it needs no counterpart.
  - Decode: `flag_ack!` added next to `speed_ack!`/`plain_ack!` in `read_movement_ack` (crates/wire/src/lib.rs:1189-1207) — the shared `guid: u64 + counter: u32 + MovementInfo` prefix plus the trailing `u32`, returning the verbatim `MovementInfo` byte slice like its siblings. Constants `MOVE_HOVER_ACK`/`MOVE_FEATHER_FALL_ACK`/`MOVE_WATER_WALK_ACK` at crates/wire/src/lib.rs:882-897; arms at crates/wire/src/lib.rs:1220-1224. The gtker field names differ per struct (`counter`/`is_applied` for hover, `movement_counter`/`apply` for the other two), so the macro takes both names.
  - Relay + position update: the three ACK variants joined `movement_relay` (bin/vanilla-world/src/server.rs:3557-3568), which is exactly the reference's contract — `ProcessMovementInfo`'s position update via the shared `map.move_to` tail (with the `transport_offset_is_sane` gate) and then `data << guid.WriteAsPacked(); data << movementInfo;` to the set except the sender via `wire::movement_relay_body`. They therefore also join `reported_jump_or_fall`, mirroring `plMover->m_movementInfo = movementInfo`.
  - Fail-first transcript (RED, before the fix):
    ```
    FAIL wire tests::move_flag_change_acks_parse_the_reference_layout
      panicked at crates/wire/src/lib.rs:2141: opcode 0x00F6 must be parsed by the wire layer
    FAIL wire tests::move_flag_change_relay_body_matches_the_reference_layout
      panicked at crates/wire/src/lib.rs:2240: claimed by the wire layer
    FAIL vanilla-world server::tests::move_flag_change_acks_relay_their_msg_move_counterparts
      panicked at bin/vanilla-world/src/server.rs:4588: assertion `left == right` failed:
        the ack must relay MSG_MOVE_HOVER (0x00F7); observers otherwise never see the hover /
        slow-fall / water-walk state change
        left: None   right: Some(247)
    ```
  - Green: `cargo nextest run -p wire` 35/35, `cargo nextest run -p vanilla-world` 54/54.
  - Golden byte tests: `move_flag_change_acks_parse_the_reference_layout` (all three bodies built by hand with a live `ONTRANSPORT` block, pinning guid/counter/isApplied and the raw transport guid), `move_flag_change_relay_body_matches_the_reference_layout` (the relay frame byte-for-byte: packed guid `0x01 0x2A` then the `MovementInfo` verbatim), `move_flag_change_acks_relay_their_msg_move_counterparts` (pins the three relay opcode numbers).
- Resolution: FIXED — `flag_ack!` decode at crates/wire/src/lib.rs:1189-1207 + opcode constants at crates/wire/src/lib.rs:882-897 + arms at crates/wire/src/lib.rs:1220-1224; relay/position-update at bin/vanilla-world/src/server.rs:3557-3568.

## F12: opcode 0x2CA `CMSG_MOVE_FALL_RESET` is not dispatched [severity: minor]
- C++: src/game/MotionGenerators/MovementHandler.cpp:361 `HandleMovementOpcodes` — parses the `MovementInfo` and runs the full `ProcessMovementInfo` position update like every other movement opcode, then returns *before* the relay with the comment "CMSG opcode has no handler in client, should not be sent to others. It is sent by client when you jump and hit something on the way up".
- Rust: absent from both `crates/wire`'s `is_movement_opcode` (wire/src/lib.rs:819-828, which stops at 0x00EE) and `movement_relay` (bin/vanilla-world/src/server.rs:3335), so the packet is dropped at the fallthrough.
- Difference: upstream still takes the corrected position from a clipped jump; the port ignores it, so the server's idea of where the player is after a jump-interrupt is stale until the next heartbeat.
- Reachability: any jump that hits geometry on the way up.
- Suggested fix: add 0x2CA to the wire movement decode and apply the position without relaying it.
- Resolution: BLOCKED — needs `crates/wire/src/lib.rs` (same reason as F11: the body is a bare `MovementInfo`, and the gtker model's `ONTRANSPORT` bit is wrong, so the typed lane cannot be used). Required change in `crates/wire/src/lib.rs`: extend `is_movement_opcode` (lib.rs:819-828) with `0x02CA` and give `movement_message` a `0x02CA => CMSG_MOVE_FALL_RESET(CMSG_MOVE_FALL_RESET)` arm, so the frame arrives as a typed variant carrying a correctly-parsed `MovementInfo` plus its verbatim bytes. Then in `bin/vanilla-world/src/server.rs` it must **not** join `movement_relay` (the reference returns before the relay: "CMSG opcode has no handler in client, should not be sent to others"); it needs its own arm that runs the same `transport_offset_is_sane` gate and `map.move_to` position update as the relayed movement path, with a relay opcode of `MSG_MOVE_HEARTBEAT (0x00EE)` only if a relay is wanted — strictly faithful is *no* broadcast, which `MapCommand::MoveTo` cannot currently express (its relay tuple is not optional), so a second small world-core change is required: make `MapHandle::move_to`'s relay `Option<(u16, Vec<u8>)>`.


- Pass 2 re-verification: still BLOCKED on `crates/wire/src/lib.rs` for the decode. `CMSG_MOVE_FALL_RESET = 0x2CA` confirmed (`Opcodes.h:752`). The world-core half — making `MapCommand::Move`'s `relay: (u16, Vec<u8>)` an `Option` so the position update can run without a broadcast — was deliberately **not** done in pass 2: with no decode there would be no caller, i.e. dead code, and the smallest correct diff is to land both together.

- Pass 3 (wire dispatch): **PARTIAL — decode landed, position update still blocked on `crates/world-core/src/world.rs`.** `CMSG_MOVE_FALL_RESET = 0x2CA` re-read from `Opcodes.h:752` and confirmed; reference re-read at `MovementHandler.cpp:361-390` — the relay suppression is `if (opcode == CMSG_MOVE_FALL_RESET) return;` placed *after* `ProcessMovementInfo` and *before* `WorldPacket data(opcode, …)`, so the position update runs and the broadcast does not.
  - Done: `0x02CA` added to `is_movement_opcode` (crates/wire/src/lib.rs:827) and `movement_message` (crates/wire/src/lib.rs:867), so the frame now arrives as a typed `CMSG_MOVE_FALL_RESET` carrying a **correctly** parsed `MovementInfo` (1.12 `ONTRANSPORT` at `0x0200_0000`, raw u64 transport guid, no phantom timestamp) plus its verbatim bytes, instead of going to the dependency's mis-modelled parser. Deliberately **not** added to `movement_relay` — the guard test `fall_reset_is_never_relayed_to_observers` (bin/vanilla-world/src/server.rs) pins that.
  - Fail-first transcript (RED, before the fix):
    ```
    FAIL wire tests::fall_reset_is_a_wire_parsed_movement_opcode
      panicked at crates/wire/src/lib.rs:2184: 0x02CA must be parsed by this crate: its
        MovementInfo carries the ONTRANSPORT block the dependency mis-reads
    ```
    (`fall_reset_is_never_relayed_to_observers` passed on unfixed code by construction — it is the
    regression guard that keeps `0x02CA` *out* of the relay table once it is dispatched, so it has no
    RED phase; recorded as such rather than presented as evidence.)
  - Still blocked: the `map.move_to` position update. `MapCommand::Move` / `MapHandle::move_to` (crates/world-core/src/world.rs:6074-6089, :7346-7365) take `relay: (u16, Vec<u8>)` **unconditionally**, and the map loop both broadcasts it (`send_raw(observer, relay.0, relay.1.clone())`, world.rs:61666) and uses `relay.0` as the FALL_LAND discriminator for `apply_fall_effects` (world.rs:61652). There is no opcode value meaning "send nothing", and fabricating a `MSG_MOVE_HEARTBEAT` relay (what the `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` arm legitimately does, because *there* the reference does broadcast) would invent a packet the reference never sends. Required world-core change, unchanged from pass 2: `relay: Option<(u16, Vec<u8>)>` on `MapCommand::Move` + `MapHandle::move_to`, `None` skipping the broadcast loop and passing `0` (no opcode) to `apply_fall_effects`. Then one arm in bin/vanilla-world/src/server.rs modelled on the shared movement tail: `transport_offset_is_sane` gate, `map.move_to(..., None)`.
- Pass 4 (world-core): **not landed — the change is atomic across two crates and cannot be split.**
  Confirmed by inspection rather than assumed: `bin/vanilla-world/src/server.rs:3449-3464` is the
  ONLY producer of `MapCommand::Move` (plus `:1720`), and it passes the relay tuple positionally.
  Turning `MapCommand::Move.relay` / `MapHandle::move_to`'s parameter into
  `Option<(u16, Vec<u8>)>` therefore breaks `bin/vanilla-world` compilation in the same edit, and
  landing only the world-core side would leave the live-server checkout non-building; landing it
  with no `None` caller would be dead code, which pass 2 already refused for this exact finding.
  - Also confirmed: `movement_relay` (server.rs:3524-3570) returns `None` for
    `CMSG_MOVE_FALL_RESET`, so today the packet reaches the `else` branch and only logs
    `unhandled in-world opcode` — the position update never runs at all, which is the whole of the
    remaining divergence.
  - A signature-compatible dodge (`relay: impl Into<Option<(u16, Vec<u8>)>>`) was considered and
    rejected: it hides an `Option` behind inference at a hot API for no reason other than file
    ownership.
  - Exact remaining diff, unchanged and ready to apply once `bin/vanilla-world/src/server.rs` is
    in the file set: `relay: Option<(u16, Vec<u8>)>` on `MapCommand::Move` (world.rs:6131-6133)
    and `MapHandle::move_to` (world.rs:7416); the map-loop arm passes `relay.as_ref()`;
    `MapState::move_player` takes `relay: Option<&(u16, Vec<u8>)>`, feeds
    `relay.map_or(0, |r| r.0)` to `apply_fall_effects` (world.rs:61958) and wraps the
    `send_raw(observer, relay.0, relay.1.clone())` loop (world.rs:61972) in `if let Some(relay)`;
    then a `CMSG_MOVE_FALL_RESET` arm in server.rs running the same `transport_offset_is_sane`
    gate and calling `map.move_to(..., None)`.
- Pass 5 (world.rs + server.rs owned together): **the atomic half landed.** Reference re-read at
  `MovementHandler.cpp:361-390` before editing; `CMSG_MOVE_FALL_RESET = 0x2CA` re-checked by number
  at `Opcodes.h:752`. `VerifyMovementInfo` (`MovementHandler.cpp:684-713`) confirmed reachable only
  from `ProcessMovementInfo`, so the transport-offset gate does apply to this opcode (it goes
  through `ProcessMovementInfo`) — kept.
  - Fail-first transcript (RED, against unfixed code):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(fall_reset)'
    FAIL vanilla-world server::tests::fall_reset_runs_the_position_update_without_a_relay
      panicked at bin/vanilla-world/src/server.rs:4653:9:
      assertion `left == right` failed: CMSG_MOVE_FALL_RESET carries fresh movement info; the
        reference applies it before the relay suppression
        left: None
       right: Some(false)
    ```
  - GREEN:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(fall_reset) or test(shadow)'
        PASS server::tests::fall_reset_runs_the_position_update_without_a_relay
        PASS server::tests::fall_reset_is_never_relayed_to_observers
        PASS server::tests::no_early_dispatch_layer_shadows_an_in_world_handler
    ```
- Resolution: FIXED — decode at crates/wire/src/lib.rs:827 and :867 (pass 3); the relay is now
  `Option<(u16, Vec<u8>)>` on `MapCommand::Move` (crates/world-core/src/world.rs:6167),
  `MapHandle::move_to` (world.rs:7456) and `MapState::move_player` (world.rs:61952), with `None`
  skipping the `send_raw` observer loop (world.rs:62050) and feeding opcode `0` to
  `apply_fall_effects` (world.rs:62036); `movement_update` (bin/vanilla-world/src/server.rs:3538)
  routes `0x2CA` into the same position update with `relayed = false`, and the
  `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` producer at server.rs:1770 now passes `Some((0x00EE, …))`.
  Test: `fall_reset_runs_the_position_update_without_a_relay` (bin/vanilla-world/src/server.rs).

## F13: opcode 0x2D1 `CMSG_MOVE_NOT_ACTIVE_MOVER` is not dispatched [severity: minor]
- C++: src/game/MotionGenerators/MovementHandler.cpp:491 `HandleMoveNotActiveMoverOpcode` — reads `old_mover_guid + MovementInfo`; logs an error and bails if the player is still client-controlled with that mover; otherwise, when not taxi-flying, adopts the `MovementInfo` as `_player->m_movementInfo`.
- Rust: absent. Also note the body carries a `MovementInfo` and `crates/wire` does not claim this opcode, so a naive typed dispatch would hit the gtker `MOVEFLAG_ONTRANSPORT` mis-model documented at wire/src/lib.rs:35-40.
- Difference: the mover hand-back at the end of a charm/possess is never absorbed, so the player's server-side movement state after relinquishing control is whatever it was before.
- Reachability: every charm/possess/mind-control release.
- Suggested fix: decode it in `crates/wire` (guid + `read_movement_info`) and adopt the info when the player is not taxi-flying.
- Resolution: BLOCKED — needs `crates/wire/src/lib.rs` for the decode and `crates/world-core/src/world.rs` for the taxi-flying gate. Reference re-read while blocking (`MovementHandler.cpp:490-512`): `recv_data >> old_mover_guid; recv_data >> mi; if (_player->IsClientControlled() && _player->GetMover() && _player->GetMover()->GetObjectGuid() == old_mover_guid) { sLog.outError(...); return; } if (!_player->IsTaxiFlying()) _player->m_movementInfo = mi;` — note the guid is a **plain 8-byte** guid, not packed, and the error branch is an early-out, not a fallthrough. Required: (1) `crates/wire` — a `read_not_active_mover` reading `u64 guid + read_movement_info`, rebuilt into the typed `CMSG_MOVE_NOT_ACTIVE_MOVER` (the gtker model exists but must not do the parsing); (2) `crates/world-core/src/world.rs` — `MapCommand::MoveNotActiveMover { player, old_mover, position/flags }` + handler that skips the update while the player is on a taxi flight and while the player still client-controls `old_mover` (the port's charm/possess state, world.rs:39029-39045). No faithful partial is expressible in the dispatch layer alone: it knows neither the taxi state nor the mover.


- Pass 2 re-verification: still BLOCKED on `crates/wire/src/lib.rs` for the decode. `CMSG_MOVE_NOT_ACTIVE_MOVER = 0x2D1` confirmed (`Opcodes.h:759`), and the reference body was re-read (`MovementHandler.cpp:490-512`): plain 8-byte guid, the client-controlled branch is an early-out, then `if (!IsTaxiFlying()) m_movementInfo = mi`. The world-core half is now half-built: `MapState::client_mover` (world.rs:55289), added for F14, is exactly the possess-state lookup the `IsClientControlled() && GetMover() == old_mover_guid` arm needs.

- Pass 3 (wire dispatch): **PARTIAL — decode landed, the adoption is still blocked on `crates/world-core/src/world.rs`.** `CMSG_MOVE_NOT_ACTIVE_MOVER = 0x2D1` re-read from `Opcodes.h:759` and confirmed; reference re-read at `MovementHandler.cpp:490-512` — the guid is a **plain 8-byte** `ObjectGuid` (not packed: `recv_data >> old_mover_guid` is `ByteBuffer`'s raw-u64 read, unlike the `WriteAsPacked()` used on the way out), there is no counter, and the client-controlled branch is an early `return`, not a fallthrough.
  - Done: `MOVE_NOT_ACTIVE_MOVER` const (crates/wire/src/lib.rs:894-897) plus its own arm in `read_movement_ack` (crates/wire/src/lib.rs:1225-1241) reading `u64 old_mover + read_movement_info` and rebuilding the typed `CMSG_MOVE_NOT_ACTIVE_MOVER`, capturing the exact `MovementInfo` byte slice. The gtker model exists but does the parsing with the wrong `ONTRANSPORT` bit, so it must not.
  - Fail-first transcript (RED, before the fix):
    ```
    FAIL wire tests::not_active_mover_parses_a_plain_guid_then_movement_info
      panicked at crates/wire/src/lib.rs:2212: 0x02D1 must be parsed by the wire layer,
        not the dependency
    ```
  - Green: `cargo nextest run -p wire` 35/35.
  - Still blocked: the two gates and the adoption all live in map state, none of it reachable from the dispatch layer. Required world-core change: `MapCommand::MoveNotActiveMover { player, old_mover, moving, walking, falling, aboard }` + `MapHandle` method + a `MapState` handler that (1) early-returns with a `tracing::error!` when `client_mover(player) == old_mover` (world.rs:55474 is exactly `IsClientControlled() && GetMover()->GetObjectGuid() == old_mover_guid`), and (2) otherwise, **when the player is not taxi-flying**, adopts the info — i.e. writes `sim.player_moving` / `sim.player_walking` and `track_aboard`, which are this port's stand-in for `Player::m_movementInfo`. It must **not** call `move_player`: the reference's `m_movementInfo = mi` does not relocate the entity (relocation is `HandleMoverRelocation`, which this handler never calls), so reusing `map.move_to` would fire aura interrupts, exploration checks and a relay the reference does not.
- Pass 4 (world-core): **the map-state half is now landed; only the session dispatch arm is left.**
  Reference re-read before writing (`MovementHandler.cpp:490-513`) and the opcode re-checked by
  number (`Opcodes.h:759`, `CMSG_MOVE_NOT_ACTIVE_MOVER = 0x2D1`).
  - `MapCommand::MoveNotActiveMover { player, old_mover, moving, walking, aboard }`
    (crates/world-core/src/world.rs:6135-6152), `MapHandle::move_not_active_mover`
    (world.rs:7446-7469), the map-loop arm (world.rs:15214-15216) and the handler
    `MapState::move_not_active_mover` (world.rs:61860-61913).
  - The decision is the pure `not_active_mover_action(active_mover, old_mover, taxi_flying)` →
    `NotActiveMoverAction::{Reject, Skip, Record}` (world.rs:569-604), mirroring the file's
    existing `cancel_aura_action` idiom. `Reject` logs `tracing::error!` and drops the packet
    exactly as upstream's `sLog.outError` + `return`; `Skip` is `if (!IsTaxiFlying())`; `Record`
    writes `sim.player_moving` / `sim.player_walking` + `track_aboard` — this port's stand-in for
    `_player->m_movementInfo = mi`.
  - It does **not** call `move_player`. Upstream's assignment is not a relocation, so running the
    movement pipeline would fire aura interrupts, exploration checks, fall effects and an observer
    relay the reference never sends for this opcode.
  - `IsClientControlled()` is folded into `MapState::client_mover` (world.rs:55597), which returns
    the player itself when nothing possesses them — so an unpossessed player naming their own guid
    is rejected, matching `GetMover() == old_mover_guid`.
  - **Deliberate deviation from the specified field list:** no `falling` field. The port keeps no
    per-player falling flag anywhere (that absence is `handlers__MiscHandler.md` F1's open item);
    carrying one through the command would be a field nothing reads, which is precisely the
    dead-state smell this campaign keeps paying for. When MiscHandler F1 adds the flag, this
    variant gains it and the handler writes it in the `Record` arm.
  - Test: `world.rs` `not_active_mover_records_only_for_a_mover_the_session_really_dropped`.
  - RED (before the fix):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core not_active_mover_records
    error[E0425]: cannot find function `not_active_mover_action` in this scope
         --> crates/world-core/src/world.rs:64985:13
    error[E0433]: cannot find type `NotActiveMoverAction` in this scope
    error: could not compile `world-core` (lib test) due to 8 previous errors
    ```
  - GREEN (after):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core not_active_mover_records
        PASS [   0.002s] (1/1) world-core world::tests::not_active_mover_records_only_for_a_mover_the_session_really_dropped
         Summary [   0.003s] 1 test run: 1 passed, 1142 skipped
    ```
  - Remaining: one arm in `bin/vanilla-world/src/server.rs` routing the decoded
    `CMSG_MOVE_NOT_ACTIVE_MOVER` to `map.move_not_active_mover(player_guid, old_mover,
    moving_or_turning(info), info.flags.get_walk_mode(), aboard)`. That file is outside this
    dispatch's set; escalated, not parked.
- Pass 5 (server.rs owned): **the dispatch arm landed.** Reference re-read at
  `MovementHandler.cpp:490-513` before editing; opcode re-checked by number (`Opcodes.h:759`,
  `CMSG_MOVE_NOT_ACTIVE_MOVER = 0x2D1`). One correction to the specified diff: **no
  `transport_offset_is_sane` gate.** That gate is `VerifyMovementInfo`
  (`MovementHandler.cpp:684-713`), reached only from `ProcessMovementInfo`, which this handler
  never calls — the assignment is unconditional apart from the two gates already in map state, so
  adding the gate here would have invented a drop the reference does not make.
  - Fail-first transcript (RED, against unfixed code):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(move_not_active_mover_is_dispatched)'
    FAIL vanilla-world server::tests::move_not_active_mover_is_dispatched
      panicked at bin/vanilla-world/src/server.rs:4493:9:
      CMSG_MOVE_NOT_ACTIVE_MOVER has no arm in handle_in_world, so the mover hand-back at the end
        of a possess is never absorbed
    ```
  - GREEN:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(move_not_active_mover)'
        PASS server::tests::move_not_active_mover_is_dispatched
    ```
- Resolution: FIXED — decode at crates/wire/src/lib.rs:894-897 and :1225-1241 (pass 3); the
  map-state adoption at crates/world-core/src/world.rs (`MapCommand::MoveNotActiveMover`,
  `MapHandle::move_not_active_mover` :7482, the map-loop arm, `MapState::move_not_active_mover`
  :61925, pure `not_active_mover_action` :625); the session dispatch arm at
  bin/vanilla-world/src/server.rs:1708-1737. Test:
  `move_not_active_mover_is_dispatched` (server.rs) +
  `not_active_mover_records_only_for_a_mover_the_session_really_dropped` (world.rs).

## F14: opcode 0x26A `CMSG_SET_ACTIVE_MOVER` is not dispatched [severity: minor]
- C++: src/game/MotionGenerators/MovementHandler.cpp:475 `HandleSetActiveMoverOpcode` — reads a guid, feeds `m_anticheat->Movement`, and `sLog.outError`s when it disagrees with `GetMover()`.
- Rust: absent.
- Difference: upstream's handler is validation-only, so there is no direct gameplay break — but it is the client's half of the mover handshake, and without it the port has no mover-agreement check whatsoever.
- Reachability: sent by the client on login and on every mover change.
- Suggested fix: dispatch it and warn on a mover mismatch, matching the reference's error branch.
- Resolution: FIXED, and pass 1 was right to refuse the dispatch-layer shortcut. `MapCommand::SetActiveMover { player, mover }` (world.rs:5948) → `MapHandle::set_active_mover` (world.rs:7538) → map-loop arm (world.rs:14988) → `MapState::set_active_mover` (world.rs:55271), which compares the claimed guid against `client_mover` (world.rs:55289) and `tracing::error!`s on disagreement, mirroring `sLog.outError("HandleSetActiveMoverOpcode: incorrect mover guid: …")`. `client_mover` resolves the port's real mover: the unit the player **possesses** (`pets::Aspect::Charmed { possess: true }` owned by the player — possession is what sends `SMSG_CLIENT_CONTROL_UPDATE(charmed, true)` at world.rs:39221), else the player itself. A plain charm or a pet deliberately does **not** move the mover: `handle_charm` only hands the client away on the `possess` arm (world.rs:39174-39183), so a hunter with a pet still drives their own body — which is why the naive `guid != player_guid` check would have fired on every Razorgore-class possess and *only* there. Dispatch arm at bin/vanilla-world/src/server.rs:2777.
  - RED: `FAIL [   0.006s] (38/42) vanilla-world server::tests::set_active_mover_is_dispatched` — "CMSG_SET_ACTIVE_MOVER has no arm in handle_in_world, so the port runs no mover-agreement check at all".
  - GREEN: `PASS [   0.007s] (5/8) vanilla-world server::tests::set_active_mover_is_dispatched`
  - Not ported: `m_anticheat->Movement(...)`, which is `NullSessionAnticheat::Movement` in the stock build (`Anticheat.hpp:265-271`) and only clears an in-knockback flag on `MSG_MOVE_FALL_LAND` — nothing this opcode can reach.
- Pass 1's blocking note, kept for the record — the "just warn from the dispatch layer" shortcut is **wrong**: The reference compares the claimed guid against `_player->GetMover()`, and this port *does* hand the client a non-player mover: `send_client_control(master, charmed, true)` on possess (`crates/world-core/src/world.rs:39029-39045`, `SMSG_CLIENT_CONTROL_UPDATE` at :38794). The session layer has no copy of that state, so a `guid != player_guid` check written in `bin/vanilla-world/src/server.rs` would log a spurious error for every possess (Razorgore-class encounters) — a new divergence in place of a missing one. Swallowing the packet silently is equally unfaithful: the reference's stock build does exactly one thing with it (the anticheat feed is `NullSessionAnticheat::Movement`, a no-op), and that one thing is the mismatch diagnostic. Required change in `crates/world-core/src/world.rs`: `MapCommand::SetActiveMover { player, mover }` + `MapHandle::set_active_mover`, whose handler resolves the port's real mover (the possessed unit from `sim.controlled` when the player possesses one, else the player) and `tracing::error!`s on disagreement, mirroring `sLog.outError("HandleSetActiveMoverOpcode: incorrect mover guid: mover is %s and should be %s")`. Then one arm here: `ClientOpcodeMessage::CMSG_SET_ACTIVE_MOVER(m) => map.set_active_mover(player_guid, ObjectGuid::from_raw(m.guid.guid()))`.

## F15: opcode 0x171 `CMSG_MOUNTSPECIAL_ANIM` is not dispatched [severity: minor]
- C++: src/game/MotionGenerators/MovementHandler.cpp:516 `HandleMountSpecialAnimOpcode` — `SMSG_MOUNTSPECIAL_ANIM{GetObjectGuid()}` to the set (`SendMessageToSet(data, false)`).
- Rust: absent for players. The emit side already exists for bots (crates/world-core/src/world/bot_ops.rs:2052-2056, tagged `upstream HandleMountSpecialAnimOpcode`), so only the player opcode arm is missing.
- Difference: a mounted player pressing the mount-special key produces nothing, for themselves or observers.
- Reachability: any mounted player.
- Suggested fix: dispatch it and reuse the existing `SMSG_MOUNTSPECIAL_ANIM` broadcast.
- **Correction found while fixing:** pass 1's spec said the broadcast includes the sender ("`SendMessageToSet(…, false)`, i.e. a broadcast to every observer **including** the sender"). **Refuted.** `Player::SendMessageToSet` *overrides* `WorldObject::SendMessageToSet` (`Player.h:1681` `… const override`), and its body is `if (IsInWorld()) GetMap()->MessageBroadcast(this, data, false); if (self) GetSession()->SendPacket(data);` (`Player.cpp:6154-6163`). The `to_self=false` argument makes `MessageDeliverer` skip the sender, and the `self` parameter is `false` here, so the presser receives **nothing** server-sent — their client animates locally. The existing bot path already had this right (`world/bot_ops.rs:2052-2056` comment: "to the set, not self").
- Resolution: FIXED. `MapCommand::MountSpecialAnim { player }` (crates/world-core/src/world.rs:5922) → `MapHandle::mount_special_anim` (world.rs:7507) → map-loop arm (world.rs:14979) → `MapState::mount_special_anim` (world.rs:55161), which sends `SMSG_MOUNTSPECIAL_ANIM { guid }` (opcode `0x0172`, verified against `Opcodes.h:408`) to `players_near(player)` — the audience helper that already excludes the subject, matching the refutation above. Dispatch arm `ClientOpcodeMessage::CMSG_MOUNTSPECIAL_ANIM` (the gtker variant is fieldless, like the reference's ignored body) at bin/vanilla-world/src/server.rs:2745.
  - RED (`mountspecial_anim_is_dispatched`, written first, run against the unfixed dispatch):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world
        FAIL [   0.010s] (27/42) vanilla-world server::tests::mountspecial_anim_is_dispatched
      stderr ───
        thread 'server::tests::mountspecial_anim_is_dispatched' panicked at bin/vanilla-world/src/server.rs:4062:9:
        CMSG_MOUNTSPECIAL_ANIM has no arm in handle_in_world, so the mount-special key does nothing for a real player
    ```
  - GREEN: `PASS [   0.006s] (3/8) vanilla-world server::tests::mountspecial_anim_is_dispatched`

## F16: opcode 0x190 `CMSG_QUESTGIVER_CANCEL` is not dispatched [severity: minor]
- C++: src/game/Quests/QuestHandler.cpp:414 `HandleQuestgiverCancel` — `_player->GetPlayerMenu()->CloseGossip()`.
- Rust: absent.
- Difference: escaping out of a quest dialog leaves the server's gossip/menu state open, so the next interaction can resume a stale menu.
- Reachability: every escaped quest dialog.
- Suggested fix: one-line wire-up to the existing `gossip_state::close_gossip`.
- Resolution: FIXED, but **not** through `gossip_state::close_gossip`, and the suggested fix above is
  wrong on that point. `PlayerMenu::CloseGossip` (`Entities/GossipDef.cpp:205-211`) is *only*
  `WorldPacket data(SMSG_GOSSIP_COMPLETE, 0); GetMenuSession()->SendPacket(data);` — it does **not**
  clear the menu. `PlayerMenu::ClearMenus` (`GossipDef.cpp:145-149`) is called from exactly one
  place, `~PlayerMenu` (`:140-143`), so upstream keeps the stale `mGossipMenu` after an escaped
  dialog. The port's `gossip_state::close_gossip` (crates/world-core/src/world/gossip_state.rs:979)
  additionally runs `sim.gossip.close(player)`, which upstream does not; routing 0x0190 through it
  would have been a *new* divergence dressed as a fix. The faithful port is one empty-bodied
  `SMSG_GOSSIP_COMPLETE` written straight to the requesting session, which needs no map state at
  all — so, contrary to the "several of these need world.rs" working assumption, this one lands
  entirely in the dispatch layer. Arm at bin/vanilla-world/src/server.rs:1115-1125, inside
  `run_in_world` (the async half that owns the socket) next to the sibling raw-reply lanes;
  `SMSG_GOSSIP_COMPLETE = 0x017E` re-read from `Opcodes.h:420` and declared at
  bin/vanilla-world/src/server.rs:54-57, with the test asserting the constant by number so a
  transposed value fails.
  - Test-side note: the guard needed a second source partition. `in_world_dispatch_body()` covers
    only `fn handle_in_world` (the sync, `MapHandle`-driven dispatch); opcodes answered straight to
    the socket live in `async fn run_in_world`. `function_body(signature)` +
    `run_in_world_body()` (bin/vanilla-world/src/server.rs:4645-4671) generalise the existing helper
    rather than duplicating it, and `questgiver_cancel_is_dispatched` asserts the arm is in exactly
    one of the two bodies.
  - RED:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(questgiver_cancel)'
        FAIL [   0.006s] vanilla-world server::tests::questgiver_cancel_is_dispatched
      thread '...' panicked at bin/vanilla-world/src/server.rs:4808:9:
      CMSG_QUESTGIVER_CANCEL has no arm in handle_in_world, so escaping out of a quest dialog never
      closes the client's gossip window
    ```
  - GREEN: `PASS vanilla-world server::tests::questgiver_cancel_is_dispatched`; package-wide
    `65 tests run: 65 passed, 50 skipped`.
  - Opcode checked by number, not by name: `CMSG_QUESTGIVER_CANCEL = 0x190` (`Opcodes.h:438`), and
    the typed crate's variant is the empty-bodied `ClientOpcodeMessage::CMSG_QUESTGIVER_CANCEL`
    dispatched from `0x0190` (`wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:489`) — the two
    agree, so no `crates/wire` work was needed.

## F17: opcode 0x13E `CMSG_SET_TARGET_OBSOLETE` is not dispatched [severity: minor]
- C++: src/game/Entities/MiscHandler.cpp:367 `HandleSetTargetOpcode` — `_player->SetTargetGuid(guid)`, then looks the unit's `FactionTemplateEntry` up and calls `GetReputationMgr().SetVisible(factionTemplateEntry)`.
- Rust: absent. The port reads selection from `CMSG_SET_SELECTION` (bin/vanilla-world/src/server.rs:2714), which is a different opcode and does no reputation work.
- Difference: despite the `_OBSOLETE` name the row is `STATUS_LOGGEDIN` with a live handler in 1.12, and it is the **only** upstream path that makes a faction visible on target. A faction the player has only ever targeted never appears in the reputation pane.
- Reachability: first contact with any faction met by targeting rather than by a reputation gain.
- Suggested fix: dispatch it, set the target guid, and mark the target's faction visible in the reputation state.
- Resolution: FIXED. `MapCommand::SetTarget { player, target }` (world.rs:5930) → `MapHandle::set_target` (world.rs:7518) → map-loop arm (world.rs:14981) → `MapState::set_target` (world.rs:55205), which calls **only** `broadcast_target_field` (the port's `SetTargetGuid`) and then the new `reveal_faction_of` (world.rs:46274) — it does not touch `sim.selections`, so an 0x13E can no longer overwrite the selection that drives spell targeting. `reveal_faction_of` reproduces the reference's chain exactly: unit-only lookup (`ObjectAccessor::GetUnit`), `unit_faction` (the faction *template*) → `faction_template_faction` (`FactionTemplateEntry::faction`, skipped when `0`, matching `SetVisible`'s first guard) → `set_faction_visible`. The same call was appended to the existing `SetSelection` arm (world.rs:15428) so the handled 0x13D matches `HandleSetSelectionOpcode`'s identical tail. Dispatch arm at bin/vanilla-world/src/server.rs:2734.
- **Second bug found while fixing (rule: fixing something makes dead code live).** Wiring this up made `set_faction_visible` (world.rs:46248) reachable from *every unit on the map*, and it was missing the reference's `FactionEntry::HasReputation()` gate: it stored **and persisted** `FACTION_FLAG_VISIBLE` before checking whether the faction has a reputation-list index at all, only skipping the packet afterwards. `ReputationMgr::SetVisible(FactionEntry const*)` (`ReputationMgr.cpp:368-371`) returns on `!factionEntry->HasReputation()` **before** any write. Left as-is, targeting an ordinary critter would have written a `character_reputation`-flags row and fired a DB persist per faction. Fixed by hoisting the list-index lookup ahead of the store (world.rs:46252-46262) and extracting the whole decision into the pure `faction_becomes_visible(has_reputation, flags)` (world.rs:487). The pre-existing caller (the reputation-gain path, world.rs:46061) already checked the index itself, so its behaviour is unchanged.
- **One claim in the row above is refuted** (found in pass 1, re-verified here): `HandleSetTargetOpcode` is *not* the only path that makes a faction visible. `HandleSetSelectionOpcode` (`MiscHandler.cpp:383-401`, the handled `CMSG_SET_SELECTION`) ends with the identical `ObjectAccessor::GetUnit` → `sFactionTemplateStore.LookupEntry(unit->GetFaction())` → `GetReputationMgr().SetVisible(factionTemplateEntry)` block. The real gap was therefore narrower than the row states: the port already had the mechanism (`set_faction_visible`, live from the reputation-gain path — *not* dead code, contrary to the working assumption), it was simply never called on target or selection, and 0x13E was undispatched. Both halves are now closed.
  - RED: `FAIL [   0.005s] (35/42) vanilla-world server::tests::set_target_obsolete_is_dispatched`, plus the `HasReputation()` gate test failing to build:
    ```
    error[E0425]: cannot find function `faction_becomes_visible` in this scope
         --> crates/world-core/src/world.rs:62751:17
    ```
  - GREEN: `PASS vanilla-world server::tests::set_target_obsolete_is_dispatched` and
    `PASS [   0.002s] (2/4) world-core world::tests::a_faction_becomes_visible_only_when_tracked_hideable_and_not_already_shown`
  - Not ported (out of this finding's scope, and pre-existing): `HandleSetSelectionOpcode` also mirrors the selection onto a non-player mover (`if (mover != _player) mover->SetSelectionGuid(guid)`), which the port's `SetSelection` does not do.
  - Known narrowing: the reference's `ObjectAccessor::GetUnit` can resolve a group member on another map ("can select group members at diff maps"); `reveal_faction_of` resolves on the owning map only, consistent with this port's map-owned entity model.

## F18: opcode 0x2E7 `CMSG_WARDEN_DATA` is not dispatched [severity: minor]
- C++: src/game/Server/WorldSession.cpp:1330 `HandleWardenDataOpcode` — `m_anticheat->WardenPacket(recv_data)`, which reaches `SessionAnticheat::WardenPacket` → `_warden->HandlePacket(packet)` (src/game/Anticheat/module/libanticheat.cpp:1012).
- Rust: absent, and so is the whole anticheat/Warden subsystem.
- Difference: no client integrity checking. Reachability is effectively zero — the 1.12 client only sends this in reply to a server Warden challenge that the port never issues — but this is a subsystem gap, not a handler gap, and **no porting doc records dropping it** (`rg -i warden docs/porting/` has one unrelated hit; there is no `UPSTREAM_SYNC.md` "Missing — owners" row and no `M4I_AUDIT.md` "Intentional divergences" entry for it).
- Reachability: zero as shipped; unlocked the moment a Warden challenge is sent.
- Suggested fix: record it as an owned gap in `docs/porting/UPSTREAM_SYNC.md` if the anticheat module is deliberately out of scope; otherwise port the module.
- **Correction found while fixing:** the finding assumed `HandleWardenDataOpcode` always reaches the anticheat module. It does not. `m_anticheat` is whatever `GetAnticheatLib()->NewSession()` returned, and in the **stock build** — the one this port tracks, where `USE_ANTICHEAT` is undefined and `src/game/Anticheat/Anticheat.cpp` installs `NullAnticheatLib` — the session is a `NullSessionAnticheat` whose `WardenPacket` body is literally `virtual void WardenPacket(WorldPacket &) override {}` (`src/game/Anticheat/Anticheat.hpp:284`). `src/game/Anticheat/module/libanticheat.cpp` is the *optional closed module*, compiled only under `USE_ANTICHEAT` (that file even `#error`s if both are present). So the reference's default behaviour for 0x02E7 is: read the frame, drop it. Consuming the opcode is therefore a faithful port, not a placeholder — porting the module is a separate, opt-in subsystem decision, and no doc entry is needed to justify parity with the default build.
- Resolution: FIXED. Added `ClientOpcodeMessage::CMSG_WARDEN_DATA(_)` to the read-and-acknowledge dispatch group in `handle_in_world`, with the provenance comment naming both the handler and the null implementation that gives it its behaviour — `bin/vanilla-world/src/server.rs:3249-3259`. The packet is now consumed by a handler instead of reaching the `unhandled in-world opcode` fallthrough at server.rs:3306. Guard test `warden_data_is_dispatched_rather_than_reaching_the_unhandled_fallthrough` (`bin/vanilla-world/src/server.rs:4037-4053`) plus the shared `in_world_dispatch_body()` helper (server.rs:4021-4035) pin the dispatch, using the same source-partition technique as the existing `no_early_dispatch_layer_shadows_an_in_world_handler` guard.
  - RED (test written first, run against the unfixed dispatch):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(warden_data_is_dispatched)'
        Starting 1 test across 2 binaries (83 tests skipped)
            FAIL [   0.003s] (1/1) vanilla-world server::tests::warden_data_is_dispatched_rather_than_reaching_the_unhandled_fallthrough
      stderr ───
        thread '...' panicked at bin/vanilla-world/src/server.rs:4040:9:
        CMSG_WARDEN_DATA has no arm in handle_in_world, so it is logged as an unhandled in-world opcode; the reference's stock build reads and drops it
         Summary [   0.004s] 1 test run: 0 passed, 1 failed, 83 skipped
    error: test run failed
    ```
  - GREEN (after adding the arm):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(warden_data_is_dispatched)'
        Starting 1 test across 2 binaries (83 tests skipped)
            PASS [   0.004s] (1/1) vanilla-world server::tests::warden_data_is_dispatched_rather_than_reaching_the_unhandled_fallthrough
         Summary [   0.004s] 1 test run: 1 passed, 83 skipped

    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world
         Summary [   0.049s] 35 tests run: 35 passed, 49 skipped
    $ SQLX_OFFLINE=true cargo clippy -p vanilla-world --all-targets -- -D warnings
        Finished `dev` profile [unoptimized + debuginfo] target(s) in 19.61s
    ```

## F19: `SMSG_QUESTGIVER_QUEST_DETAILS` — the gtker model writes 8-byte reward pairs where the wire carries 12-byte triplets [severity: minor]
- C++: src/game/Entities/GossipDef.cpp `PlayerMenu::SendQuestGiverQuestDetails` writes each reward as three words — `data << uint32(RewChoiceItemId[i]); data << uint32(RewChoiceItemCount[i]);` then `data << uint32(IProto->DisplayInfoID)` (or `uint32(0x00)` when the prototype is missing) — in both the choice-reward and item-reward loops.
- Rust: the port emits this correctly on the **raw lane** (crates/world-core/src/quests.rs:855 `quest_details_body`, whose own doc comment at :844-846 records exactly this defect). The gtker model it bypasses is `QuestItemReward { item, item_count }` — 8 bytes (wow_world_messages-0.3.0/src/world/shared/quest_item_reward_vanilla_tbc_wrath.rs), used by `SMSG_QUESTGIVER_QUEST_DETAILS`. Note the *sibling* `QuestItemRequirement` used by `SMSG_QUESTGIVER_OFFER_REWARD` and `SMSG_QUESTGIVER_REQUEST_ITEMS` **is** the correct 12-byte triplet.
- Difference: the server output is right; the typed model is wrong for reading, so anything decoding with it — notably the e2e harness — desyncs by 4 bytes per reward. This is the failure shape behind `quests__QuestHandler#F5`'s `invalid integer for bool` panic, though I could not confirm it on the exact frame without running the e2e. Separately, `quest_details_body` writes a hardcoded `0u32` details-emote count where the C++ writes `GetDetailsEmoteCount()` and the `(emote, delay)` pairs — a behavioural omission the code comments as "not modelled yet".
- Reachability: every quest dialog opened; every e2e that reads one.
- Suggested fix: keep the raw emitter, add a golden byte test pinning the triplet layout, and give `crates/wire` a matching *reader* so the harness stops using the broken typed model. Port the details emotes while there.
- Resolution: FIXED — no emitter change was warranted for the layout half, and the behavioural half (the hardcoded `0u32` details-emote count) was closed under F20. Byte-verified 2026-08-03: `quests::quest_details_body` in `crates/world-core/src/quests.rs` matches `PlayerMenu::SendQuestGiverQuestDetails` (GossipDef.cpp:344-427) field for field — guid, quest id, the three cstrings, the auto-finish word, the `QUEST_FLAGS_HIDDEN_REWARDS` (0x0200) three-zero branch, then the choice-reward and item-reward `(id, count, display_id)` 12-byte TRIPLETS with `display_of` standing in for `IProto->DisplayInfoID` / `uint32(0x00)`, money, reward spell, and finally the details-emote count plus `(emote, delay)` pairs (emote first — the reverse of the offer-reward panel), where `QuestTemplate::details_emote_count` implements `m_detailsemotecount = i + 1` for the LAST non-zero slot (QuestDef.cpp:114-120) rather than the offer panel's stop-at-first-zero rule. Opcode `SMSG_QUESTGIVER_QUEST_DETAILS = 0x0188` checked against `Opcodes.h:430`. gtker's `QuestItemReward` is still an 8-byte pair, but nothing in the server reads that frame typed and `bin/vanilla-world/src/e2e.rs` parses opcode 0x0188 raw. Pinned by `the_details_dialog_carries_the_quests_details_emotes` and `the_two_emote_counts_are_not_the_same_rule` (`cargo nextest run -p world-core` green 2026-08-03). One narrowing measured against the live DB: the port writes the FILTERED non-zero reward list where upstream writes raw indices `0..GetRewChoiceItemsCount()`, which would differ only on a gapped reward array — `vanilla.quest_template` has 0 such rows across both `rewchoiceitemid1..6` and `rewitemid1..4`.

## F20: `quests__QuestHandler#F5`'s stated cause is refuted for `SMSG_QUESTGIVER_OFFER_REWARD` [severity: minor]
- C++: src/game/Entities/GossipDef.cpp:432-505 `PlayerMenu::SendQuestGiverOfferReward` writes `ObjectGuid npc, uint32 questId, Title, OfferRewardText, uint32 EnableNext, uint32 EmoteCount + (delay, emote) pairs, uint32 choiceCount + (id, count, displayId) triplets, uint32 itemCount + triplets, uint32 money, uint32 RewSpell, uint32 RewSpellCast`.
- Rust: sent via the typed model at crates/world-core/src/world.rs:51262 `send_offer_reward`. The gtker model (wow_world_messages-0.3.0/src/world/vanilla/smsg_questgiver_offer_reward.rs:11-27) declares exactly that sequence, with the 12-byte `QuestItemRequirement` and `NpcTextUpdateEmote { delay, emote }` in the C++ order.
- Difference: **none in layout** — so F5's hypothesis ("the typed model's field order or widths do not match the frame") does not hold for this message. Two real defects remain in its neighbourhood: the panic itself is gtker's `read_bool_u32` refusing to return an error (F2), and the genuinely mis-modelled quest packet is `SMSG_QUESTGIVER_QUEST_DETAILS` (F19). A third, behavioural: `send_offer_reward` hardcodes `emotes: Vec::new()` where upstream writes the quest's `OfferRewardEmote`/`OfferRewardEmoteDelay` entries.
- Reachability: every quest turn-in that reaches the reward panel.
- Suggested fix: re-run the failing e2e with a byte dump of the 0x018D frame before changing either side; then close or re-aim F5 on that evidence. Port the offer-reward emotes regardless.
- **STILL OPEN — both halves are out of a dispatch-layer pass's reach, checked 2026-08-01.** The
  layout refutation stands (re-read `Entities/GossipDef.cpp` `PlayerMenu::SendQuestGiverOfferReward`
  against `smsg_questgiver_offer_reward.rs:11-27`; they agree field-for-field), so nothing here is a
  code change on the *emitting* side. The two actionable residues are: (1) re-running the failing
  e2e with a byte dump, which the orchestrator runs on its own and a fixer pass must not; and (2)
  the behavioural omission — `send_offer_reward` hardcodes `emotes: Vec::new()` where upstream
  writes the quest's `OfferRewardEmote[4]` / `OfferRewardEmoteDelay[4]` pairs — which lives in
  `crates/world-core/src/world.rs:51262`. Required in `crates/world-core/src/world.rs`: fill the
  `emotes` vector from the quest template's four `(delay, emote)` pairs, stopping at the first zero
  emote id, exactly as the `EmoteCount` loop does. Nothing in this finding lands in
  `bin/vanilla-world/src/`.
- **STILL OPEN after fix pass 5 — and the "it lives in world.rs" claim above is WRONG, checked by
  reading rather than inherited.** `send_offer_reward` (now crates/world-core/src/world.rs:52629 →
  `offer_reward_message`, world.rs:17880) cannot fill `emotes` because `QuestTemplate` has no
  `offerrewardemote*` fields to fill them *from*: `rg -n 'offer_reward_emote|offerrewardemote' crates`
  is 0 hits outside the KNOWN-GAP comment at world.rs:17903. The columns do exist in the live DB —
  `\d vanilla.quest_template` lists `offerrewardemote1..4`, `offerrewardemotedelay1..4`,
  `detailsemote1..4`, `detailsemotedelay1..4`, `incompleteemote`, `completeemote` — so the fix is
  four `[u32; 4]` pairs on `QuestTemplate`, eight more columns in the `sqlx::query!` at
  `crates/world-core/src/quests.rs:411`, and the emote loop at the two emitters. That means
  **`crates/world-core/src/quests.rs` plus regenerated `.sqlx/` offline data**, neither of which fix
  pass 5 owned (its `ALLOWED_FILES` were world.rs, entities.rs, world/questgiver_ops.rs, server.rs).
  Doing it here would also close F19's behavioural half (`quest_details_body`'s hardcoded zero
  details-emote count) in the same edit, since both read the same four column pairs. Recorded, not
  parked: this is an owner request for `crates/world-core/src/quests.rs`, not a design question.
- Resolution: FIXED — **and this also closes `#F19`'s details-emote half.** Four `[u32; 4]` fields on
  `QuestTemplate`, eight columns added to the `quest_template` query, and the loop at both emitters.
  The finding did not say that the two counts follow DIFFERENT rules upstream, and they do:
  `SendQuestGiverOfferReward` (`GossipDef.cpp:458-470`) writes the run BEFORE THE FIRST ZERO as
  `(delay, emote)`; `SendQuestGiverQuestDetails` (`:419-425`) uses `GetDetailsEmoteCount()`, which
  `QuestDef.cpp:114-119` computes as the LAST NON-ZERO INDEX + 1, written `(emote, delay)` — the
  reverse order. So a `[0,5,0,0]` row sends 2 details emotes and 0 offer-reward emotes. Implemented as
  two separately documented helpers rather than one shared count.
  RED, details half: `the details emotes close SMSG_QUESTGIVER_QUEST_DETAILS, emote before delay`.
  RED, offer-reward half: `left: [] / right: [(10, 1), (20, 2)]`.
  This finding's text records TWO successive wrong scopings, each corrected by the next reader; the
  third (`quests.rs` + `.sqlx`) was the accurate one.

## F21: `MovementInfo::fallTime` is a `uint32` upstream but an `f32` throughout the port [severity: minor]
- C++: src/game/Entities/Object.h:885 declares `uint32 fallTime;` and `MovementInfo::Read`/`Write` (src/game/Entities/Unit.cpp:249, :283) move it with the plain `data >> fallTime` / `data << fallTime` — a 4-byte **integer** millisecond counter. It is read back as an integer by `Player::HandleFall` / `UpdateFallInformationIfNeed` (`GetFallTime()`, Object.h:859).
- Rust: `crates/wire/src/lib.rs:130` reads the slot with `read_f32` and `:181` writes it with `f32::to_le_bytes`, because the gtker `MovementInfo` models the field as `f32` (wow_world_messages-0.3.0/src/world/vanilla/movement_info.rs:39). Found while byte-verifying the `MovementInfo` layout for F11–F13.
- Difference: **none on the wire today**, and this is why it is minor rather than major. Inbound relays forward the captured `MovementInfo` byte slice verbatim (never re-serialized), `f32::from_le_bytes` → `to_le_bytes` is bit-preserving in Rust for every pattern including NaN (no arithmetic is performed on it), and every outbound `MovementInfo` the port builds sets `fall_time: 0.0`, whose bit pattern is `0x0000_0000` = the integer `0` the reference would send. So all current traffic is byte-identical. The defect is that the *value* is uninterpretable: any future code reading `info.fall_time` gets a denormal/NaN float instead of a millisecond count, which is exactly the field `HandleFall` uses to size fall damage. The port currently computes fall damage from its own apex tracking (`apply_fall_effects`) and reads this field nowhere, so nothing is wrong at HEAD.
- Reachability: every movement packet carries the field; zero consumers read its value today.
- Suggested fix: when `crates/wire` grows its own `MovementInfo` type (the module doc already plans the dependency's removal), type the slot `u32` and read/write it as such. Partially done in this pass: the warning note is now at crates/wire/src/lib.rs:130-133 ("a bit-pattern carry, NOT a duration"). The type change itself is not fixed here: the field's type lives in the dependency's struct, so correcting it means owning the whole `MovementInfo`, which is far beyond this report's smallest-diff scope.
- Resolution: FIXED at the wire boundary. `crates/wire/src/lib.rs` now reads `read_u32` and writes
  `fall_time_millis().to_le_bytes()`, with `fall_time_millis` / `fall_time_slot` as the documented
  bit-pattern carry — the dependency's struct still types the slot `f32`, and owning that struct
  would ripple into `world-core`. Upstream is `uint32 fallTime` moved by `data >> fallTime`.
  The pre-existing round-trip test wrote `100_f32` into the slot — i.e. it too read fallTime as a
  float — and was corrected to `100_u32`.
- Honest note on the evidence: the RED here is a COMPILE failure, not a behavioural one. The bytes
  were already identical (`from_le_bytes` -> `to_le_bytes` is bit-preserving), exactly as the finding
  says; the defect was that the value was uninterpretable, so the only possible red is "there was no
  way to ask for the milliseconds". Green is a golden test: 3,000,000 ms encodes `c0 c6 2d 00` and
  round-trips byte-for-byte.
- A SECOND divergence was found behind this one and is filed separately as `#F26` rather than folded
  in, because it is a missing data propagation and not a type error.

## F22: the two no-op handlers `0x187` / `0x29B` reached the unhandled-opcode fallthrough [severity: minor]
- C++: `Quests/QuestHandler.cpp:526-529` `HandleQuestgiverQuestAutoLaunch` — the whole body is one
  `DEBUG_LOG`; `Spells/SpellHandler.cpp:529-532` `HandleCancelGrowthAuraOpcode` — the whole body is
  the comment `// nothing do`. Both rows are `STATUS_LOGGEDIN` with a real handler
  (`Opcodes.cpp:419`, `:695`), so a client can send them and upstream consumes them silently.
- Rust (before this pass): neither opcode had an arm — `rg CMSG_QUESTGIVER_QUEST_AUTOLAUNCH bin
  crates` and `rg CMSG_CANCEL_GROWTH_AURA bin crates` were both 0 hits — so both reached
  `handle_in_world`'s `unhandled in-world opcode` warning. This is the **same class as F18**
  (`CMSG_WARDEN_DATA`): the reference's behaviour is "read the frame, drop it", and the port's
  behaviour was "read the frame, drop it **and log a warning that a handler is missing**". Filed
  separately because the table row above dismissed them as "porting it means porting nothing", which
  F18 already established is the wrong test — the log line is itself the divergence.
- Difference: two spurious `unhandled in-world opcode` warnings whenever a client sends either, and
  two rows the dispatch-coverage audit cannot distinguish from a genuinely missing handler.
- Reachability: `0x29B` on the client's growth-aura cancel; `0x187` on a quest-giver auto-launch.
  Neither was measured against live traffic — the rate is not the point, the log line is.
- Resolution: FIXED. Both added to the read-and-acknowledge dispatch group next to `CMSG_WARDEN_DATA`
  and `CMSG_PLAYER_LOGOUT`, with the provenance comments naming the handler *and* the body that gives
  it its behaviour — bin/vanilla-world/src/server.rs:3470-3510. Both are empty-bodied unit variants in
  the typed crate (`opcodes.rs:484` `0x0187`, `:586` `0x029B`, each via `assert_empty`), which agrees
  with the reference's `WorldPacket& /*recvPacket*/`, so no `crates/wire` work was needed. Opcode
  numbers re-read from `Opcodes.cpp` rather than trusted from the table above: `0x187`, `0x29B`.
  - RED:
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p vanilla-world -E 'test(the_no_op_handlers_are_dispatched)'
        FAIL [   0.003s] (1/1) vanilla-world server::tests::the_no_op_handlers_are_dispatched_rather_than_reaching_the_unhandled_fallthrough
      thread '...' panicked at bin/vanilla-world/src/server.rs:4858:9:
      CMSG_QUESTGIVER_QUEST_AUTOLAUNCH has no arm in handle_in_world, so it is logged as an
      unhandled in-world opcode; the reference reads and drops it
    ```
  - GREEN: `PASS vanilla-world
    server::tests::the_no_op_handlers_are_dispatched_rather_than_reaching_the_unhandled_fallthrough`;
    package-wide `66 tests run: 66 passed, 50 skipped`.

## F23: `0x274 CMSG_STABLE_REVIVE_PET` has no typed variant, so it cannot be dispatched here [severity: minor]
- Resolution: FIXED: CMSG_STABLE_REVIVE_PET = 0x0274 declared in crates/wire/src/opcodes.rs (registered in DECLARED; the uniqueness and ascending-order tests hold, and the_stable_revive_opcode_is_the_oracle_number transcribes the number a second time from Opcodes.h:666, cross-witnessed against Opcodes.cpp:656). read_client_message (crates/wire/src/lib.rs) now recognises the opcode and returns an all-None ClientMessage, so the in-world loop's `let Some(message) = message else { continue }` consumes it. Before this the frame fell through to wow_world_messages' parser, which has no 0x0274 arm, and every click of the stable UI's revive button logged `skipping unparsable in-world packet`. Round-tripped through the real client-encrypt / server-decrypt header path by a_stable_revive_pet_frame_is_read_and_dropped.
- C++: `Entities/NPCHandler.cpp:911-914` `HandleStableRevivePet` — the whole body is
  `DEBUG_LOG("HandleStableRevivePet: Not implemented")`. `Opcodes.cpp:656` is `STATUS_LOGGEDIN` with
  that handler, so the row is client-sendable and upstream reads-and-drops it. **Upstream's own
  handler is a stub**, which is why this is a fallthrough-warning gap and nothing more.
- Rust: absent. Unlike its two siblings in F22 it cannot simply join the read-and-acknowledge group:
  `wow_world_messages-0.3.0`'s vanilla `ClientOpcodeMessage` has **no `0x0274` arm at all** (`rg
  '0x0274 =>' opcodes.rs` = 0 hits), so the frame never becomes a `ClientOpcodeMessage` and there is
  nothing to match on. It is the only real row in this whole table with that property.
- Difference: one spurious `unhandled in-world opcode` warning if a client ever sends it. No
  behavioural difference — upstream does nothing either.
- Reachability: the stable UI's revive button; effectively never, since the port has no stable revive
  to invoke.
- **BLOCKED on `crates/wire/src/lib.rs`**, which this pass may not edit. Required there: a `0x0274`
  entry in the wire-native branch of `read_client_message` that reads and drops the body (the same
  shape the crate already uses for `CMSG_UPDATE_ACCOUNT_DATA`), surfaced as a variant the dispatch
  can absorb. Recorded rather than silently left, because `docs/porting/M4I_AUDIT.md` has no
  "Intentional divergences" entry covering it.

## F24: inbound `MSG_QUEST_PUSH_RESULT` rejects a message byte upstream relays verbatim [severity: minor]
Filed 2026-08-02 while closing F6.
- C++: `Quests/QuestHandler.cpp:613-628` `HandleQuestPushResult` — `recvPacket >> guid >> msg;` where
  `msg` is a plain `uint8`. It is never validated: whatever byte arrives is written straight back out
  as `data << uint8(msg)` to the divider's session. `QuestShareMessages` (`QuestDef.h:58-69`) runs
  0..8, but nothing in the handler constrains the wire byte to that range.
- Rust: the port reads the frame through the gtker typed model
  (`wow_world_messages-0.3.0/src/world/shared/msg_quest_push_result_vanilla_tbc.rs:30`), whose
  `message` field is `crate::util::read_u8_le(&mut r)?.try_into()?` into the `QuestPartyMessage`
  enum. `QuestPartyMessage::try_from` (`wow_world_base-0.2.0/.../quest_party_message_vanilla_tbc.rs`)
  has arms for `0x0..=0x8` only, so any other byte is a `ParseError` and the frame is dropped before
  `bin/vanilla-world/src/server.rs:2110` ever sees it. The model's *layout* is right — `Guid` +
  `u8`, `body_size != 9` rejected — and both directions round-trip 0..=8 exactly; only the
  out-of-range passthrough differs.
- Difference: none on real traffic. The 1.12 client only ever sends `QUEST_PARTY_MSG_ACCEPT_QUEST`
  (2) or `QUEST_PARTY_MSG_DECLINE_QUEST` (3) here. A crafted byte ≥ 9 is dropped at decode where
  upstream would relay it to the sharer's client (which would then index its own string table with
  it). Arguably the safer behaviour, but it is a divergence and no porting doc records it.
- Reachability: crafted packets only.
- Suggested fix: if the passthrough is wanted, `crates/wire` needs a `0x0276` arm reading
  `guid + raw u8` the way it already does for the other opcodes whose gtker model over-constrains a
  value (`CMSG_AUCTION_LIST_ITEMS`' `0xFFFFFFFF` quality sentinel, `wire/src/lib.rs:896-902`), plus
  a raw-byte `MapCommand`. Out of reach of a pass that does not own `crates/wire/src/lib.rs`.
- Resolution: FIXED — and the port was doing something worse than the finding described. There was no
  `0x0276` arm in `crates/wire` at all, so the frame fell through to the typed parser, whose
  `QuestPartyMessage::from_int` has arms for `0..=8` only; byte 9 produced a `ParseError` and **the
  entire frame was dropped before dispatch**, not merely the byte rejected.
  Upstream `HandleQuestPushResult` (`QuestHandler.cpp:612-628`) is `recvPacket >> guid >> msg;` then
  `data << ObjectGuid(guid); data << uint8(msg);` — no validation, clamp or range test between read and
  write. Opcode confirmed independently of the crate constant: `Opcodes.h:668` `MSG_QUEST_PUSH_RESULT
  = 0x276`. Field widths by number from `ObjectGuid.cpp:74-78`: the guid is an **unpacked** 8-byte LE
  value, not a packed guid, so the body is 9 bytes — matching `WorldPacket(MSG_QUEST_PUSH_RESULT, 8+1)`.
  New wire lane reads guid + raw `u8` ahead of the typed fallback and **ignores a trailing tail**,
  because upstream's `ByteBuffer` only `LogUnprocessedTail`s one where gtker hard-rejected any body
  that is not exactly 9 bytes. Short bodies stay an error — upstream throws there too.
  The `world.rs` half widens `MapCommand::QuestPushResult`, `MapHandle::quest_push_result`,
  `WorldCommand::QuestPushResult` and the map-task handler from `QuestPartyMessage` to `u8`, and the
  relay hand-assembles via `Outgoing::Raw` since the typed model cannot represent an out-of-range byte.
  `send_push_to_party_response` stays TYPED on purpose — it is server-generated and always in range —
  so `questgiver_ops.rs` needed no change and the `run_quest_share` e2e stays valid.
- Evidence: RED on `quest_push_result_relays_any_message_byte` ("upstream relays this byte verbatim;
  the port must not drop the frame"), plus a golden byte test pinning
  `[0x2B,0x2A,0,0,0,0,0,0,0x09]` and the opcode number, and a companion test documenting why the typed
  crate cannot carry it.
- Suspected upstream bug, replicated bug-for-bug: `HandleQuestPushResult` relays an unvalidated
  `uint8` into a client string-table lookup where `QuestShareMessages` is 0..8.
- Resolution: kept, no code change; not shown to be a bug. The server attaches no meaning to the
  byte, both oracles relay it verbatim (CMaNGOS `QuestHandler.cpp:604-620`, vMaNGOS
  `HandleQuestPushResult` likewise), a 1.12 client only ever sends 0..8, and what the receiving
  client does with an out-of-range value is not established, so dropping or clamping it would be
  inventing behaviour. Pinned as is by `quest_push_result_relays_any_message_byte`.
- Bot hazard: none. The opcode and `QuestPartyMessage` appear nowhere under `crates/playerbot*` or
  `world/bot_*.rs`. No bot emits `CMSG_PUSHQUESTTOPARTY` or replies with a push result, so the relayed
  byte can only reach a real client's session.

## F25: `Player::GetResurrectionSpellId`'s Soulstone arm is guarded by a priority it can never satisfy [severity: minor]
Filed 2026-08-02 while porting F4. **Replicated bug-for-bug**; recorded, not corrected.
- C++: `Entities/Player.cpp:18891-18929` `Player::GetResurrectionSpellId` walks the dummy auras with
  `uint32 prio = 0` and two arms:
  ```cpp
  // Soulstone Resurrection                           // prio: 3 (max, non death persistent)
  if (prio < 2 && dummyAura->GetSpellProto()->SpellVisual == 99 && ...SpellIconID == 92) { ...; prio = 3; }
  // Twisting Nether                                  // prio: 2 (max)
  else if (dummyAura->GetId() == 23701 && roll_chance_i(10)) { prio = 2; spell_id = 23700; }
  ```
  The Soulstone arm is annotated "prio: 3 (max)" and sets `prio = 3`, but its own guard is
  `prio < 2`. So if the Twisting Nether arm fires first for a warlock who is *both* soulstoned and
  wearing the tier-2 eight-piece, `prio` becomes 2 and the higher-priority Soulstone is skipped for
  the rest of the walk — the aura list's iteration order decides which resurrect the player gets.
  Every other priority guard in the function reads `prio < <its own value>`; this one reads one less
  than the value it assigns.
- Rust: replicated verbatim at `crates/world-core/src/world.rs:51334`
  (`MapState::resurrection_spell_id`), guard included, with the divergence noted in the doc comment.
- Reachability: a warlock holding a Soulstone Resurrection dummy AND the Nemesis 8-set bonus 23701,
  on the 10% roll — vanishingly rare, and self-correcting on the next death.
- Not fixed: bug-for-bug first. Changing the guard to `prio < 3` is an intentional divergence, which
  is a human decision for `docs/porting/M4I_AUDIT.md`, not a fixer's.
- Resolution: REFUTED as a divergence — re-verified 2026-08-02 at `43d25915`. This is not a parity
  gap at all, so there is nothing for a fixer to do AND nothing to ACK. `MapState::resurrection_spell_id`
  (`world.rs:51535-51578`) is character-for-character the oracle (`Player.cpp:18891-18928`): the
  Soulstone arm's guard is `prio < 2 && spell_visual == 99 && icon_id == 92` against upstream's
  `prio < 2 && ...SpellVisual == 99 && ...SpellIconID == 92`; the six-rank switch maps the same ids
  (20707->3026, 20762->20758, 20763->20759, 20764->20760, 20765->20761, 27239->27240) with the same
  `default: continue` after an error log; it sets the same `prio = 3`; the Twisting Nether else-arm
  is the same `id == 23701 && roll_chance_i(10)` -> `prio = 2; spell_id = 23700`; and the
  Reincarnation tail tests the same `prio < 1 && HasSpell(20608) && IsSpellReady(21169) &&
  HasItemCount(17030, ...)` in the same order.
  The finding documents an UPSTREAM quirk (an arm annotated "prio: 3" guarded by `prio < 2`) which
  this port reproduces deliberately. A faithful port replicating upstream's bug is correct
  behaviour, not a divergence — `M4I_AUDIT.md`'s "Intentional divergences" section exists for places
  we deliberately DIFFER from upstream, and we do not differ here. The finding remains valuable as a
  record of the quirk; it is simply not actionable work. Filing it as open overstated the backlog.
- Resolution: the guard is no longer replicated. The Soulstone arm is guarded by `prio < 3` and
  Twisting Nether by `prio < 2`, so a Twisting Nether roll no longer beats a Soulstone. Upstream bug
  filed as U136 in `docs/porting/UPSTREAM_BUGS.md`; fixed in 497e445a.

## F26: the observer create block hardcodes `fallTime` to 0 instead of the tracked value [severity: minor]
Filed 2026-08-02 while fixing `#F21`, and **materially corrected the same day** — the original text
named five sites and a fall-damage impact; verification refuted three of the sites and the impact.
Split from `#F21` deliberately: that was a TYPE error at the wire boundary (an `f32` where upstream
has a `uint32`) and is fixed; this is a missing data propagation that correcting the type would not
have fixed.
- C++: `Objects/Object.cpp:337` — `*data << unit->m_movementInfo` inside the `UPDATEFLAG_LIVING` arm.
  `Entities/Unit.cpp:270` `MovementInfo::Write` emits `fallTime` unconditionally (after the swim
  pitch, before the jump block); `Object.h:885` types it `uint32`. The value is maintained by
  `MotionGenerators/MovementHandler.cpp:723`, `plMover->m_movementInfo = movementInfo` — the whole
  struct, fall time included.
- Rust: `crates/world-core/src/update/player_create.rs:759` hardcodes the slot to zero, and the port
  keeps no per-unit fall-time field to read from. This is a state gap, not merely a literal.
- Reachability, MEASURED 2026-08-02: **one** reachable carrier. Player create blocks have exactly two
  production emitters — `world.rs:63025`, the login self-create, is NOT a divergence (upstream's
  `m_movementInfo` is freshly constructed at login, `Object.h:806` ctor sets `fallTime(0)`, so
  upstream sends 0 there too), leaving `world.rs:64446`, the observer create on visibility gain. It
  fires whenever an observer gains sight of a HUMAN player who is mid-jump or mid-fall. Server-side
  bots are structurally excluded: they send no movement packets, so their tracked fall time is always
  0 and their create block is byte-identical either way. No live frequency sample was obtainable (no
  server listening at the time); the bound is analytic, not measured — cosmetic, low, non-zero.
- Difference: an observer re-sighting a mid-fall unit is told it has been falling for 0 ms, so the
  client restarts the fall animation. **Cosmetic only.** An earlier version of this finding claimed
  the client also uses `fallTime` for fall-damage prediction — that is REFUTED: classic computes fall
  damage server-side from `z_diff = m_lastFallZ - position.z` (`Player.cpp:19737 HandleFall`), and
  `fallTime` is never read for damage anywhere in `src/` (only by the anticheat module,
  `movement.cpp:974`).
- Sites REFUTED as divergences, recorded so they are not "fixed" into regressions:
  `update.rs:343` (`living_movement`) — its only production caller is the CREATURE create
  (`object_create.rs:433`), and a creature never receives a movement packet, so upstream's creature
  `m_movementInfo.fallTime` is permanently 0. Hardcoding 0 there IS parity.
  `update.rs:1455` — not a site at all; a `MovementInfo` fixture inside a test.
  `world/bot_ops.rs:2040` — a synthesized `MSG_MOVE_JUMP` relay for a bot's cosmetic hop; a real
  client's `MSG_MOVE_JUMP` carries `fallTime == 0` at jump start, so 0 is correct and changing it
  would be a regression.
- Suggested fix: the port already has the per-unit fall store — `Simulation.fall_apex`
  (`world.rs:17860`, written by `apply_fall_effects` at `world.rs:62114-62149` alongside
  `player_moving`/`player_walking`). `fall_time` belongs beside `fall_apex`, NOT in a second store.
  The inbound value must be read in `bin/vanilla-world/src/server.rs` (`:1794`, `:3565`), which today
  takes discrete `bool`s out of the movement packet and discards the rest — `wire::fall_time_millis`
  is the accessor. Then read it at the `create_player` call at `world.rs:64446`.
  Note that adding a `Simulation` field also breaks the `TestMap` literal at `world/harness.rs:288`.
- Owner slice: `crates/world-core/src/world.rs` + `bin/vanilla-world/src/server.rs` +
  `crates/world-core/src/update/player_create.rs`. Atomic across all three.
- Resolution: FIXED alongside `#F27`, which carries the shared `MovementSnapshot` state. The observer
  create block now reads the tracked fall time from that snapshot.
  **The three REFUTED sites were left alone**, as the corrected finding requires: `update.rs:343` (the
  creature create — a creature never receives a movement packet, so upstream's value is permanently 0
  and hardcoding 0 IS parity), `update.rs:1455` (a test fixture, not a site), and `world/bot_ops.rs:2040`
  (a synthesized MSG_MOVE_JUMP, where a real client carries 0). The login self-create passes a literal
  0 with a comment naming `Object.h:806`.
  RED: `the create block must carry the tracked fall time — it was hardcoded to 0 before`.
- Harness seam added and proven load-bearing: `Dbc::push_race`. An empty store answers `None` from
  `race_display_and_faction`, so a player create FAILS TO BUILD and this test was literally unwritable
  without it — the same class of trap as `Dbc::empty()` and the default `NpcStore`.

## F27: `MSG_MOVE_TELEPORT_ACK` rebuilds MovementInfo from scratch, dropping the whole moveFlags word [severity: minor]
Filed 2026-08-02 while verifying `#F26`. Found because `misc_updates.rs:240` was on that finding's
site list; the fall time there is real but is the SMALLER half of what this packet gets wrong.
- C++: `Entities/Unit.cpp:10959` `Unit::SendTeleportPacket` does
  `MovementInfo teleportMovementInfo = m_movementInfo;` and then only `ChangePosition(...)` on the
  copy — so the acknowledgement preserves the unit's ENTIRE movement state: the `moveFlags` word,
  `fallTime`, the swim pitch, the transport block, everything except the position it is rewriting.
- Rust: `crates/world-core/src/update/misc_updates.rs:240` (`teleport_ack`) constructs a fresh
  `MovementInfo` with `MovementInfo_MovementFlags::empty()` and `fall_time: 0.0`.
- Difference: every teleport acknowledgement tells the client the unit has no movement flags at all.
  A player teleported while swimming, falling, walking-mode, or on a transport is acknowledged as
  doing none of those. The dropped `moveFlags` word is a strictly larger divergence than the fall
  time — `MOVEFLAG_SWIMMING`, `MOVEFLAG_FALLINGFAR`, `MOVEFLAG_WALK_MODE` and the transport bit all
  ride in it, and the client uses them to pick the animation and physics state it resumes in.
- Reachability: not yet measured, but structurally every teleport that goes through the ack path —
  which is the ordinary near-teleport route, not an edge case. Worth measuring before prioritising.
- Note the standing hazard when porting this: gtker's `wow_world_messages` mis-encodes some 1.12
  movement layouts (`MOVEFLAG_ONTRANSPORT` at 0x200 vs 0x0200_0000) and hides what is needed behind
  `pub(crate)`; byte-verify against the oracle rather than trusting the crate, and hand-assemble in
  `crates/wire` if needed.
- Suggested fix: carry the unit's live movement state into `teleport_ack` and rewrite only the
  position, mirroring `SendTeleportPacket`'s copy-then-mutate. Depends on the same per-unit movement
  state `#F26` needs, so the two should land together.
- Owner slice: `crates/world-core/src/update/misc_updates.rs` + whatever holds the movement state.
- Resolution: FIXED, landed together with `#F26` because they share state.
  `Unit::SendTeleportPacket` (`Unit.cpp:10959`) does `MovementInfo t = m_movementInfo;` then only
  `ChangePosition`, so the ack preserves the whole moveFlags word. New
  `world::MovementSnapshot { raw_flags, info }` on `Simulation.movement_info`, written by `move_player`
  and by the `MOVE_NOT_ACTIVE_MOVER` Record arm — upstream's two store sites — and fed from
  `server.rs` through a new `movement_snapshot` helper at all three call sites.
  Placement verified exact: `HandleMoverRelocation` (`MovementHandler.cpp:723`) stores the whole struct
  AFTER the `IsBeingTeleported` early-out at `ProcessMovementInfo:805`, which is where the port's
  `pending_teleports` guard already sits.
  RED: `the whole moveFlags word survives the teleport / left: 0 / right: 2097152`.
- The ack is NOT sent through gtker, per the standing wire hazard: `crates/wire` grew
  `teleport_ack_body()` + `MSG_MOVE_TELEPORT_ACK = 0x00C7` (`Opcodes.h:237`, by number) +
  `raw_movement_flags()`, assembled with the crate's already-golden `write_movement_info` and pinned by
  a golden byte test, verified byte-identical to the old gtker output for the empty-flags case.
  `update::teleport_ack` deleted.
