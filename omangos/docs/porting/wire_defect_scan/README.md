# Wire-defect scans

Three static detectors for the same defect class: places where `wow_world_messages` disagrees with
the 1.12 C++ reference about what goes on the wire. They exist because that disagreement has
produced live, user-visible bugs (see `crates/wire/FORK.md`), and because reading 389 opcodes by
hand is not a plan.

Analysis aids, not part of the build or the check gate. Run from the repo root; each needs only
`python3`, the CMaNGOS reference checkout, and the `wow_world_messages` / `wow_world_base` sources
in the cargo registry.

```
python3 docs/porting/wire_defect_scan/enum_gap.py     # closed enum vs the C++ enum's values
python3 docs/porting/wire_defect_scan/outbound.py     # SMSG field widths vs the `data <<` sequence
python3 docs/porting/wire_defect_scan/inbound.py      # CMSG field widths vs `recv_data >>`
```

They read `docs/porting/WIRE_MIGRATION.tsv` for the still-legacy work list, so regenerate that
first (`python3 docs/porting/wire_migration_ledger.py`) after migrating a family.

## What each one found

| detector | candidates | real | fixed in |
|---|---|---|---|
| `enum_gap` | 1 of 38 enum-typed fields | `TextEmote` short by 13 ids | `26034895` |
| `outbound` | 4 of 232 | `SMSG_LIST_INVENTORY` empty-list byte | `8083ecc9` |
| `inbound` | 1 of 116 | none (grouping only) | — |

Two earlier one-off scans, now folded into `outbound`, found `SMSG_TRANSFER_ABORTED` (6 bytes vs 1,
`fdbeff54`) and `SMSG_LOOT_ROLL` (34 vs 35, `09498704`).

## Read this before trusting a hit

**Every hit is a candidate, never a verdict.** Each of these produced false positives that looked
completely convincing until the C++ was actually read, and each blind spot below was found by
chasing one:

- `read_guid` / `vanilla_tbc_wrath_vector3d_read` are composite reads. Missing them made
  `SMSG_QUESTGIVER_STATUS` look like it had lost a guid and `CMSG_WORLD_TELEPORT` like it was three
  fields short. Both were fine.
- Upstream chains writes on one line — `data << uint8(a) << uint32(b);`. Taking only the first
  made `SMSG_SET_PROFICIENCY` look wrong.
- `recv_data.read_skip<T>()` consumes bytes without binding them. Missing it made
  `CMSG_ITEM_NAME_QUERY` and `CMSG_MAIL_CREATE_TEXT_ITEM` look short.
- A **commented-out** read consumes nothing. `// recv_data.read_skip<uint8>(); client crash` in
  `HandleRepopRequestOpcode` made release-spirit look broken. It is not.
- Grouping is not layout. `CMSG_SET_ACTION_BUTTON` reads `u8 + u32` upstream and
  `u8 + u16 + u8 + u8` in the crate: the same five bytes, decomposed differently.
- `WorldPacket data(OPCODE, N)` is a **reserve hint**, not a body size. Upstream sometimes reserves
  4 and writes 8.
- An empty C-string and a bare `uint8(0)` are the same byte. That is why
  `SMSG_PETITION_QUERY_RESPONSE` shows a difference and has none.

## What they do not cover

State this honestly rather than reading a clean run as a clean protocol:

- **Semantics.** A field with the right width and the wrong *meaning* is invisible here. The loot
  pass placeholder (`128` folded to `0`, so Pass rendered as Need, `09498704`) was found by reading
  the C++, not by any scan.
- **Packets built through helpers.** `SMSG_PET_SPELLS` delegates to `BuildActionBar()` and
  `CharmCooldownInitialize()`; the scanner sees only the fields written inline.
- **Loop-built packets.** `SMSG_CREATURE_QUERY_RESPONSE`, `SMSG_ITEM_QUERY_SINGLE_RESPONSE` (both
  already hand-serialized in this port).
- **Conditional tails.** A shape that varies by branch is skipped rather than guessed at.
- **Coverage is partial and the scans report it.** Trust the printed coverage line, not the
  absence of hits. The inbound run now compares ~132 of 177 still-legacy inbound opcodes; what it
  skips is bodies the sizer cannot evaluate, and it says so by count.

  Two extraction bugs used to cap that number and, worse, manufacture hits — both found by
  chasing a false positive rather than by reading the scan:

  * the packet parameter's name was hardcoded as `recv_data`. Handlers that spell it `recvPacket`
    read as if they read nothing, which produced 37 "differences" with a blank C++ column.
  * a handler whose body reads nothing was counted as "handler not found" and skipped. That is a
    real datum, not a miss: an opcode the reference reads no fields for must have an empty body,
    and a crate demanding fields for it rejects every frame.
