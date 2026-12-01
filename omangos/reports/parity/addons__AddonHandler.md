---
area: addons
slice: AddonHandler — SMSG_ADDON_INFO reply
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F1/F3 resolved and re-verified 2026-08-03; F2 is marked REFUTED in the ledger but carries no in-body Resolution)
checked: 2026-06-16
---

# addons__AddonHandler | baseline 2137d99 | DIVERGENT

# Summary
The decompression, response byte layout, opcode (0x2EF), and the 256-byte
public-key blob are all faithful and byte-correct. But the port pins the
**wrong standard-addon CRC constant** (`0x1c776d01`), copied verbatim from the
legacy/commented-out `AddonHandler::BuildAddonPacket`. That legacy constant is
an artifact of the legacy reader's wrong field order; the live cmangos path
(Anticheat module) and the typed `wow_world_messages` decoder both agree the
real 1.12 client value for a stock Blizzard addon is `0x4C1C776D`. Because the
port reads the *correctly-aligned* `addon_crc` from the typed crate and then
compares it against the *misaligned* legacy constant, the comparison never
matches — so every stock Blizzard addon is treated as "modified" and gets a
spurious 256-byte public key appended. The reply is still accepted by the
client (it ignores the server key in 1.12), but the wire bytes diverge from
the C++ for every normal client. There is also no golden byte test pinning the
hand-serialized layout, and the existing unit test pins the wrong constant.

# Findings

## F1: Wrong standard-addon CRC constant — every stock addon flagged modified [severity: major]
- C++: `src/game/Anticheat/module/AddonHandler.cpp:128` (`correctModulusCRC = 0x4C1C776D`) and `:259` (`addon.moduluscrc == correctModulusCRC ? 0 : 1`). This is the live path (`WorldSocket.cpp:535/563` → `anticheat->ReadAddonInfo`). The 24 standard-addon test vectors in `wow_world_messages-0.3.0/src/world/shared/cmsg_auth_session_vanilla_tbc.rs:470+` all carry `addon_crc: 0x4C1C776D`.
- Rust: `bin/vanilla-world-server/src/addons.rs:25` (`const STANDARD_ADDON_CRC: u32 = 0x1c77_6d01;`) compared at `:63` (`addon.addon_crc != STANDARD_ADDON_CRC`).
- Difference: The port consumes the typed crate's `AddonInfo`, whose reader (`addon_info_vanilla_tbc_wrath.rs`) parses the wire tail as `u8 addon_has_signature, u32 addon_crc, u32 addon_extra_crc` — the correct 1.12 layout, identical to the Anticheat module's `info.flags >> info.moduluscrc >> info.urlcrc`. So `addon.addon_crc` holds the properly-aligned value `0x4C1C776D` for a stock addon. The port then compares it to `0x1c776d01`, which never matches. Concrete divergence: a real client sending `Blizzard_AuctionUI` with `has_signature=1, crc=0x4C1C776D` yields, in C++, an 8-byte block `02 01 00 00000000 00`; the Rust port emits `02 01 01 <256-byte key> 00000000 00` (264 bytes). This happens for *every* default Blizzard addon — i.e. on every normal login.
  - Root cause of the bad constant: the legacy `BuildAddonPacket` (`src/game/Addons/AddonHandler.cpp`, the symbol the tag points at) reads the tail in the wrong order — `crc(u32) >> unk7(u32) >> unk6(u8)` — so its u32 `crc` consumes bytes `01 6D 77 1C` = `0x1C776D01`, the same bytes as `01`(sig)+`6D 77 1C`(low 3 of crc) misaligned by one. The port faithfully copied the constant but reads with the *correct* alignment, so the two no longer line up.
- Suggested fix: change `STANDARD_ADDON_CRC` to `0x4C1C_776D` and fix the test in `a_standard_addon_needs_no_public_key` to assert the standard path with that value. Do NOT apply.
- Resolution: `STANDARD_ADDON_CRC` was the legacy misaligned artifact `0x1c776d01`, so a stock addon - read correctly aligned by the typed `CMSG_AUTH_SESSION` decoder - never matched and every default Blizzard addon was handed a spurious 256-byte key. It is now `const STANDARD_ADDON_CRC: u32 = 0x4C1C_776D` in `bin/vanilla-world/src/addons.rs`, compared in `fn build_addon_info`; that is the correctly aligned 1.12 value, confirmed by all 24 stock-addon vectors in `wow_world_messages-0.3.0/src/world/shared/cmsg_auth_session_vanilla_tbc.rs` carrying `addon_crc: 0x4C1C776D` and by `addon_info_vanilla_tbc_wrath.rs` reading the tail as `u8 addon_has_signature, u32 addon_crc, u32 addon_extra_crc`. This is behaviourally identical to the in-tree oracle rather than a departure from it: the default (non-USE_ANTICHEAT) reader at `Anticheat/Anticheat.hpp:220-230`, byte identical to the legacy `AddonHandler::BuildAddonPacket` (`Addons/AddonHandler.cpp:93-108`), consumes the same nine bytes as `crc(u32) >> unk7(u32) >> unk6(u8)`, so for a stock addon's wire bytes `01 6D 77 1C 4C 00 00 00 00` its `crc` is `0x1C776D01` and it too returns the "standard" verdict. Report path `bin/vanilla-world-server/` is dead; the code lives at `bin/vanilla-world/`. Pinned by `the_real_client_stock_crc_is_treated_as_standard` (`cargo nextest run -p vanilla-world -E 'test(/the_real_client_stock_crc_is_treated_as_standard/)'` green 2026-08-03).

## F2: "Uses-CRC" byte hardcoded to 1 instead of echoing the client's has_signature flag [severity: minor]
- C++: `src/game/Anticheat/module/AddonHandler.cpp:253` writes `out << addon.flags;` (the client's `addon_has_signature`), and only writes the modulus/sendData sub-block `if (!!addon.flags)`. The legacy `AddonHandler.cpp` hardcodes `unk1 = 1` (matching the port), but the live/correct path echoes the client flag.
- Rust: `bin/vanilla-world-server/src/addons.rs:60` unconditionally `out.push(1);` for the second byte and always emits the info-block.
- Difference: For all real Blizzard addons `has_signature == 1`, so the bytes match in practice. A client (or modified addon) sending `flags == 0` would, in correct cmangos, get `02 00 00` (3 bytes, info-block absent); the port emits `02 01 00 00000000 00`. Observable only for an addon with no signature block, which the stock client does not send. Defensible against the legacy symbol the tag cites, but divergent from the live path.
- Suggested fix: emit `addon.addon_has_signature` for the second byte and gate the CRC/key/u32 sub-block on it being non-zero, matching the Anticheat module. Do NOT apply.

## F3: No golden byte test for the hand-serialized SMSG_ADDON_INFO layout [severity: minor]
- C++: n/a — the layout is the parity-bearing artifact (hand-serialized because the typed `Addon` response model omits nothing but is not used here).
- Rust: `bin/vanilla-world-server/src/addons.rs` tests pin lengths and the key offset, but the standard-addon test feeds `STANDARD_ADDON_CRC` (the wrong constant) so it never exercises a real client CRC, and no test pins the full byte sequence of a multi-addon reply against a captured/known-good frame.
- Difference: MAPPING.md classifies hand-serialized wire as requiring a golden test for the migrated opcode; the current tests would stay green even though F1 makes every real reply wrong.
- Suggested fix: add a golden test asserting the exact bytes for a stock addon (`02 01 00 00 00 00 00 00`) using the real `0x4C1C776D`, plus one modified addon with the 256-byte key. Do NOT apply.
- Resolution: the golden pair the finding asked for now exists in `bin/vanilla-world/src/addons.rs`. `the_real_client_stock_crc_is_treated_as_standard` feeds the real client CRC `0x4C1C_776D` literally - not the constant under test, which is what made the old `a_standard_addon_needs_no_public_key` self-confirming - and asserts the exact eight bytes `vec![2, 1, 0, 0, 0, 0, 0, 0]`; `a_modified_addon_gets_the_public_key` pins the modified-addon layout as 3 + 256 + 5 bytes with the first three bytes `[2, 1, 1]` and bytes 3..259 equal to `ADDON_PUBLIC_KEY`, which was re-verified whole against the oracle `tdata` blob (`Addons/AddonHandler.cpp:44-61`) - all sixteen rows identical. `each_addon_emits_one_block` pins the two-addon length and `no_addons_yields_no_packet` the empty-list case, and `SMSG_ADDON_INFO` = 0x02EF matches Opcodes.h:789. Green 2026-08-03 (`cargo nextest run -p vanilla-world -E 'test(/the_real_client_stock_crc_is_treated_as_standard/)'`).

# Acknowledged divergences
- Decompression: KNOWN says the compressed CMSG addon blob is decompressed and
  parsed by the typed `CMSG_AUTH_SESSION`. Confirmed: `cmsg_auth_session_vanilla_tbc.rs:61-81`
  reads the u32 decompressed size then a `ZlibDecoder`, parsing each `AddonInfo`.
  The C++ `uncompress()` + `>> TempValue` size prefix is faithfully mirrored. The
  port reads the **real client addon list**, not a fixed blob — correct.
- 256-byte public key: `ADDON_PUBLIC_KEY` in `addons.rs:28-45` matches the C++
  `tdata` (legacy) and `modulus` (Anticheat) blobs byte-for-byte (verified first
  and last rows). Hand-serialization is justified per KNOWN/MAPPING.
- Opcode `SMSG_ADDON_INFO = 0x2EF` matches `Opcodes.h:789`.
- Empty-list → no packet: C++ `BuildAddonPacket` returns false on empty/`!TempValue`;
  port returns an empty `Vec` and `server.rs:231` skips the send. Same observable
  outcome.
- Response per-addon shape `u8(2), u8, [u8 + key], u32(0), u8(0)` matches the C++
  field-by-field (modulo F1/F2).
- Banned-addon / URL field: C++ writes a trailing `u8(0)` ("never update the url",
  `unk3 = 0`); port writes the same trailing `0`. The URL/banned-list branch is
  never taken on either side — faithful.

# Deferred (tracked)
None. (LEDGER_STATUS=ported; this is an implemented-surface audit.)

# Ledger & tag discrepancies
- Provenance tag: `addons.rs` tags the constant and key as
  `upstream: ... AddonHandler.cpp [AddonHandler::BuildAddonPacket]` and the CRC
  test as "the `crc != 0x1c776d01` test". The tag correctly points at the symbol
  it was copied from, but that symbol is the **legacy, commented-out/wrong-field-order**
  reader. The authoritative 1.12 value lives in the Anticheat module
  (`correctModulusCRC = 0x4C1C776D`), which MAPPING.md lists as do-not-port. The
  constant should be sourced from the typed crate's documented wire value, not the
  legacy symbol. This is the documented "constant copied from a tag without opening
  the line" failure mode (F1).
- UPSTREAM_SYNC.md marks Addons "ported … per-addon CRC check". The CRC check is
  present but incorrect (F1); the ledger overstates correctness.

# Out of scope
- `src/game/Anticheat/module/AddonHandler.cpp` (fingerprint generation, banned-addon
  state) — Anticheat is on MAPPING.md's "Do NOT port" list. Used here only as the
  authoritative oracle for the CRC constant and response layout, not as a port target.

# Coverage
- C++ symbols in slice: `AddonHandler::BuildAddonPacket` (legacy, tagged) +
  `WorldSocket::HandleAuthSession` call site + Anticheat `ReadAddonInfo` (oracle).
  Mapped via tag: 1. Missing: none.
- Delegated (wow_world_messages): `CMSG_AUTH_SESSION` decompression + `AddonInfo`
  parse — verified the call site uses `session.addon_info` as MAPPING prescribes;
  decoder reads zlib + correct `u8,u32,u32` layout. Golden test status: the typed
  crate ships round-trip tests; the **port's** hand-serialized SMSG_ADDON_INFO has
  no golden test pinning real-client bytes (F3).
- Tests run: none (no TEST_CMD provided). Existing `addons.rs` unit tests reviewed
  statically; `a_standard_addon_needs_no_public_key` passes only because it feeds
  the wrong constant to itself.
