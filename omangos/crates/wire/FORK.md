# `crates/wire` — the vendored benilla message layer

Part of `crates/wire` is a fork of a third-party crate. This file records what was taken, what was
left behind, and how to carry a later upstream change across. Keep it accurate: it is the only
route back to upstream.

## Upstream

| | |
|---|---|
| Project | **benilla** — a from-scratch WoW 1.12.1 (build 5875) client in Rust/Bevy |
| Source | `https://github.com/samwhosung/benilla` |
| Mirror | `https://forgejo.in.xwl.se/wowemulation-dev/benilla` (exact, identical at the forked rev) |
| Crate | `crates/benilla-protocol` |
| **Forked rev** | **`d88aa932fea18faf66233a3d4454c789deb5e1eb`** |
| Licence | MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE` alongside this file) |
| Author | sam `<samuv.eth@gmail.com>` |

**The fork is one-way.** Upstream is a solo project developed in a private tree and published as
*squashed snapshots*, with issues and pull requests closed on the repo (it points contributors at
its Discord). There is no commit history to cherry-pick from and no channel to push fixes back
through. Carrying a later upstream change means diffing snapshot trees against the rev above — so
that rev must stay correct.

## Why we forked rather than depended

`wow_world_messages` models closed Rust enums over open wire fields, so the 1.12 client's real
values are rejected or panic on the network path (the transport-block flag at the TBC+ `0x200`,
`ItemQuality` unable to hold the `0xFFFFFFFF` "any" sentinel, `Race`/`Gender`/`Class` with no `0`
discriminant, `read_bool_u8` panicking on anything but 0/1). Its traits are sealed, so none of it
is fixable from outside.

benilla's message layer is an independent hand-written replacement for the same crate ("decision
0021"), byte-proven against it during that migration, and it fixed the same defects on its own —
`MOVEFLAG_ON_TRANSPORT = 0x0200_0000`, `fall_time: u32`, `race/gender/class: u32`, and 206 raw
integer fields against only 8 enums (all genuinely closed protocol sets: `SpeedKind`, `MoveMode`,
`TradeStatus`, `CastOutcome`, `MonsterMoveFacing`, `TaxiMask`). Zero `unwrap`/`panic!` on any
parse path. Unknown opcodes fall through to `ServerPacket::Other { opcode }` rather than erroring.

**benilla is a client, so it is the mirror of what a server needs**: it *parses* SMSG and *builds*
CMSG. `crates/wire` adds the other half — SMSG builders and CMSG parsers. The client direction is
not dead weight: the `bin/vanilla-world` e2e harness *is* a client, so it decodes our SMSG output
with benilla's `parse_server` and sends CMSG with benilla's builders. We encode, they decode —
independently written code from the same spec, which is a real round-trip check rather than the
tautology of decoding our own output with our own encoder.

That property is now the ONLY cross-check, because `wow_world_messages` and `wow_login_messages`
have left the workspace entirely. It is weaker than it was: benilla's client half and our server
half both live here, so a layout wrong in both the same way passes. Two things stand against that.
Every builder carries a golden test written from **independently transcribed** expected bytes —
never round-tripped through our own reader — and mutation-checked. And where the dependency's
bytes were worth keeping, they were **pinned** rather than re-generated: `auth_session`'s
`the_dependency_client_writer_round_trips` holds a captured `CMSG_AUTH_SESSION` frame verbatim,
so the first packet of every connection is still checked against a foreign encoder.

The real answer is a live 1.12.1 client, which nothing here has yet had.

## What was taken

| Upstream path | Here | Notes |
|---|---|---|
| `src/messages/` | `src/messages/` | 191-variant `ServerPacket`, `parse_server`, CMSG builders, `MovementInfo`, `update_object` field vocabulary, 421 opcode consts |
| `src/wire.rs` | `src/primitives.rs` | LE read/write helpers, packed guid, `Vector3d` |
| `tests/` | `tests/` | golden/fixture suite, minus the parts noted below |
| `LICENSE-MIT`, `LICENSE-APACHE` | same | required by the licence |

**Not taken** — benilla's own client, with no server-side job:

`src/bin/` (their auth CLI, 5,052 LOC) · `src/world/` (client session/state machine, 3,671) ·
`src/events.rs` + `src/events/` (renderer event layer, 2,152) · `src/guid.rs` (219 — we use
`shared::ObjectGuid`) · `src/auth.rs` (374 — client-side SRP logon; kept out of tree. The realm
protocol's client half is first-party instead: `wire::login::client` writes the three client
commands and reads the three server responses, and `bin/realmd`'s e2e drives it. `wow_srp` still
does the SRP6 math on both sides — it is arithmetic, not a message model).

## Changes made on import

Deliberately minimal, so a future snapshot diff stays readable:

1. `crate::wire::` → `crate::primitives::` (46 sites) — the module was renamed to free the name
   `wire` for this crate itself.
2. Doc-links to modules we did not take (`crate::guid`, `crate::world`, `crate::events`,
   `crate::ui_mirror` — 9 sites, all in comments, no code depended on them) rewritten to name the
   omangos equivalent or plain prose.
3. `mod.rs` files renamed to the 2018 path style (`messages/mod.rs` → `messages.rs`, and likewise
   for `quest`, `update_object`, `update_object/fields`) — the workspace lints `mod_module_files`.
4. `.unwrap()` → `.expect(...)` (95 in the library's inline tests, 35 in the integration tests).
   `clippy.toml` bans `unwrap` via `disallowed-methods`, which `allow-unwrap-in-tests` does not
   cover; the first-party tree has 1 `.unwrap()` against 699 `.expect(`.
5. Three placeholder bindings named `e` renamed (`disallowed-names`).
6. Integration tests: the 76 `#[test]` fns asserting on benilla's `SessionEvent` layer were
   dropped (that layer was not taken); the 223 `parse_server` / CMSG-builder assertions were kept.
   `tests/auth.rs` and `tests/handshake.rs` cover their auth + world framing and were not taken.
7. `flate2` added as a dependency (already a workspace dep) for the compressed
   `SMSG_UPDATE_OBJECT` twin.

8. `cargo fmt` was run over the whole tree. This workspace's `rustfmt.toml` differs from
   benilla's, so **the vendored files are reformatted relative to upstream** — mostly edition-2024
   import ordering and line breaks. It is the single biggest source of noise in a future
   snapshot diff: when comparing against a later upstream tree, run their formatter (or `git diff
   -w` plus a rustfmt pass on both sides) before reading the result, or the real changes drown.

No packet layout was changed. Edition 2021 → 2024 needed **no** source changes — it compiled as-is.

### Lint debt

The vendored tree carries `#![allow(clippy::indexing_slicing, clippy::pedantic)]`, declared on the
`messages` and `primitives` module declarations in `src/lib.rs` and at the top of each vendored
test file. This is the imported code's debt against this workspace's lint set, **not** a workspace
relaxation — it must never be widened beyond the vendored modules, and it is cleared per opcode
family as each one is migrated.

## Cross-validation at the fork

Two facts worth keeping, both machine-checked:

- **The two opcode tables agree exactly.** `src/opcodes.rs` (161 consts, read by line from CMaNGOS
  `Opcodes.h`) and `src/messages/opcode.rs` (421 consts, from vmangos) share 91 names and disagree
  on **none** of them, with no number claimed by two different names. Two independently derived
  tables agreeing is an independent validation of both. `opcodes::tests::the_two_opcode_tables_never_disagree`
  holds this until the tables are merged; it is mutation-checked.
- **The legacy read path is measurably slower than the migrated one.** `benches/read_client_message.rs`
  at the fork: `MSG_MOVE_HEARTBEAT` (migrated, 32-byte body) **176.7 ns**, `CMSG_NAME_QUERY`
  (legacy, 8-byte body) **200.7 ns**, `monster_move_linear` build **39.0 ns**. The legacy path is
  ~14% slower on a body four times smaller, because it rebuilds a second complete frame `Vec` and
  re-parses it through the typed crate. Migrating an opcode deletes that work.

## Where the layouts came from, and who wins

benilla's provenance comments say `VERIFIED vs vmangos`. This port's spec is **CMaNGOS**
(`AGENTS.md`, `CLAUDE.md`): where the two disagree, the C++ reference wins, the divergence is
recorded here, and the migrated layout carries its own `// upstream: classic/src/game/...` tag
beside benilla's retained note. benilla is verified, not authoritative.

### Divergences found so far

- **`SMSG_PET_SPELLS`'s trailing cooldown block** (`crates/wire/src/server/pet.rs`). CMaNGOS's
  `Unit::CharmCooldownInitialize` (`Entities/Unit.cpp:12522-12551`) writes `u8` count then, per
  entry, `u16 spellId, u16 category, u32 spellCdMs, u32 catCdMs` (12 bytes) — the layout the real
  1.12 client's own parser expects. vmangos's `Unit::WritePetSpellsCooldown` writes `u16` count
  then `u32 spellId, u16 category, u32, u32` (14 bytes) instead: the later-expansion shape, which
  a real 1.12 client mis-parses. benilla follows vmangos (`crate::messages::pet::read_cooldown_block`,
  which resolves the ambiguity between the two candidate lengths by measuring the tail rather than
  picking a side — see its own comment). CMaNGOS wins per this file's rule above: the migrated
  `crates/wire/src/server/pet::pet_spells` builder writes the 12-byte client-correct form, and
  benilla's parser is only reachable here through the same measuring trick, not because it agrees
  with the reference layout.

- **`SMSG_QUESTGIVER_OFFER_REWARD`'s trailing three words** (`crates/wire/src/server/quest_giver.rs`).
  CMaNGOS's `PlayerMenu::SendQuestGiverOfferReward` (`Entities/GossipDef.cpp:502-505`) ends the
  packet `uint32 GetRewOrReqMoney()`, `uint32 GetRewSpell()`, `uint32 GetRewSpellCast()`. benilla's
  `read_questgiver_offer_reward` reads the same three words as `money`, `quest_flags`,
  `reward_spell`, following vmangos. **Nothing desynchronises** — both are twelve bytes at the same
  offset, so the packet still parses to its end either way — but the middle word means different
  things, and a consumer acting on benilla's `quest_flags` would be reading a spell id. The typed
  `wow_world_messages` model agrees with CMaNGOS (`reward_spell` + `reward_spell_cast`), and its own
  comment records the same argument: "mangoszero and cmangos disagree about which field is _cast".
  CMaNGOS wins per this file's rule: `server::quest_giver::offer_reward` writes
  `money, reward_spell, reward_spell_cast`.

- **`CMSG_GMTICKET_UPDATETEXT`'s leading category byte** (`crates/wire/src/server/gm_ticket.rs`).
  Not a benilla divergence — benilla is a client and never builds this packet — but the same class
  of disagreement, against `wow_world_messages` instead. CMaNGOS's
  `WorldSession::HandleGMTicketUpdateTextOpcode` (`GMTickets/GMTicketHandler.cpp:160-161`) reads
  **one C-string and nothing else**: `std::string message; recv_data >> message;`. The typed model
  reads a `GmTicketType` byte in front of it and records the disagreement in its own field comment:
  *"cmangos does not have this field, vmangos does."*

  **This one is OPEN, not settled, and it is not cosmetic.** The disputed field is last either way,
  so neither reading desynchronises and no downstream length gives it away. If the client sends the
  byte, the CMaNGOS reading prepends its value to the stored ticket text; if it does not, the
  vmangos reading eats the message's first character. This port previously took the typed (vmangos)
  shape by default rather than by decision; it now takes the CMaNGOS shape by decision, because
  that is this file's rule and a rule has to be followed to mean anything.

  **But the rule is a weaker argument here than it is for an outbound packet, and saying otherwise
  would be overclaiming.** "CMaNGOS wins" answers *what should this server write*. An inbound layout
  asks a different question — *what does the client actually send* — and on that question this
  project's recorded experience (see "Where the layouts came from, and who wins" above, and
  `docs/porting/WIRE_MIGRATION.md`'s note that the dependency "silently REJECTS valid inbound frames
  MaNGOS reads leniently") is that vmangos is the better oracle. So the current reading is the
  procedurally correct default, not a finding.

  **Resolution path: one real 1.12.1 client editing one ticket.** Watch `CMSG_GMTICKET_UPDATETEXT`'s
  body length against the text typed: `len + 1` means CMaNGOS is right, `len + 2` means vmangos is.
  Nothing here has done that, and this belongs on the live-verification list rather than in the
  closed column.
