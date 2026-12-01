"""Generate `crates/world-core/src/inventory/equip_err.rs` from the reference header.

    python3 docs/porting/gen_equip_err.py               # from the repo root

`InventoryResult` is the `EQUIP_ERR_*` table `SMSG_INVENTORY_CHANGE_FAILURE` and the trade-status
packet carry. Read out of `Item.h` rather than transcribed, and cross-checked against
`wow_world_base`'s own transcription before writing. An analysis aid, not part of the build.

The hand-written goldens live beside the output in `equip_err_tests.rs`, NOT in it: this file is
overwritten by every run.
"""
import pathlib
import re

HEADER = pathlib.Path(
    "/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game/Entities/Item.h"
).read_text()
body = HEADER[HEADER.index("enum InventoryResult") :]
body = body[: body.index("};")]

rows = []
for line in body.splitlines():
    m = re.match(r"\s+(EQUIP_ERR_[A-Z0-9_]+)\s+=\s+(\d+),?\s*(?://\s*(.*))?$", line)
    if m:
        rows.append((m.group(1), int(m.group(2)), (m.group(3) or "").strip()))
assert len(rows) > 50, "only {} rows parsed".format(len(rows))

# --- cross-check against the dependency's own transcription ---------------------------------------
GTKER = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/"
    "wow_world_base-0.3.0/src/inner/vanilla/inventory_result.rs"
)
theirs = {
    m.group(1): int(m.group(2), 0)
    for m in re.finditer(
        r"^///\s+([A-Z0-9_]+)\s+=\s+((?:0x)?[0-9A-Fa-f]+);", GTKER.read_text(), re.M
    )
}
assert theirs, "the dependency's table did not parse"
checked = 0
for name, value, _ in rows:
    short = name.removeprefix("EQUIP_ERR_")
    if short not in theirs:
        continue
    checked += 1
    assert theirs[short] == value, "{}: reference {}, dependency {}".format(
        short, value, theirs[short]
    )
print("cross-checked {} shared names against the dependency".format(checked))

out = ['''//! `InventoryResult` — the `EQUIP_ERR_*` code that says why an item could not be moved, equipped,
//! bought or traded.
//!
//! A newtype over the wire byte rather than a closed enum, for the reason the `crates/wire`
//! migration exists: the field is an integer with an open value space.
//!
//! Generated from `Item.h` by `docs/porting/gen_equip_err.py`, which cross-checks the shared names
//! against `wow_world_base`'s own transcription before writing. The hand-written goldens live next
//! door in `equip_err_tests.rs`, NOT here: this file is overwritten by every generator run.
//!
//! upstream: classic/src/game/Entities/Item.h `enum InventoryResult`

/// Why an item operation was refused. `OK` (0) is the success arm.
///
/// upstream: classic/src/game/Entities/Item.h `enum InventoryResult`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InventoryResult(u8);

impl InventoryResult {
    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A code the reference's table does not name.
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl InventoryResult {''']

for name, value, comment in rows:
    short = name.removeprefix("EQUIP_ERR_")
    doc = "`{}`".format(name)
    if comment:
        doc += " — {}".format(re.sub(r"\b([A-Z][A-Z0-9_]{3,})\b", r"`\1`", comment))
    out.append("    /// {}".format(doc))
    out.append("    pub const {}: Self = Self({});".format(short, value))
out.append("}")
out.append("")

pathlib.Path("crates/world-core/src/inventory").mkdir(parents=True, exist_ok=True)
pathlib.Path("crates/world-core/src/inventory/equip_err.rs").write_text("\n".join(out))
print("generated {} constants".format(len(rows)))
