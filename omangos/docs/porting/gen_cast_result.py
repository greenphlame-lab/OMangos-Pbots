"""Generate `crates/world-core/src/spells/cast_result.rs` from the reference header.

    python3 docs/porting/gen_cast_result.py            # from the repo root

Transcribing 147 constants by hand is how a wrong number ships past a green suite, so the table is
read out of `SpellDefines.h` itself — name, value and the client string in its trailing comment.
Re-run it after a `/port-upstream` that touches `SpellCastResult`, then
`docs/porting/crosscheck_cast_result.py` to compare the result against `wow_world_base`'s
independent transcription of the same table.

An analysis aid, not part of the build: nothing in the workspace runs it, and it needs only python3
and the CMaNGOS reference checkout.
"""
import pathlib
import re

HEADER = pathlib.Path(
    "/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game/Spells/SpellDefines.h"
)
text = HEADER.read_text()
body = text[text.index("enum SpellCastResult : uint32") : text.index("enum SpellInterruptFlags")]

rows = []
for line in body.splitlines():
    m = re.match(
        r"\s+(SPELL_(?:FAILED|CAST|NOT)_[A-Z0-9_]+)\s+=\s+(0x[0-9A-Fa-f]+),\s*(?://\s*(.*))?$", line
    )
    if not m:
        continue
    name, value, comment = m.group(1), int(m.group(2), 16), (m.group(3) or "").strip()
    rows.append((name, value, comment))

assert len(rows) >= 146, "only {} rows parsed".format(len(rows))
seen = {}
for name, value, _ in rows:
    assert value not in seen, "{} and {} share {:#04X}".format(seen[value], name, value)
    seen[value] = name

out = ['''//! `SpellCastResult` — the one-byte reason a cast was refused, as `SMSG_CAST_RESULT` carries it.
//!
//! A newtype over the byte rather than a Rust `enum`, for the reason the whole `crates/wire`
//! migration exists: the wire field is an integer with an open value space, and a closed enum over
//! it can only express the values it happens to name. The reference's own table ends with
//! `SPELL_FAILED_UNKNOWN` — "Generic out of bounds response" — which is the client admitting the
//! same thing.
//!
//! The constants are generated from the reference header by `docs/porting/gen_cast_result.py`,
//! not transcribed: 147 hand-copied numbers is how a wrong one ships past a green suite. Each
//! carries the client-side string the reference's comment names, because that string is the
//! observable behaviour — picking the wrong constant shows the player the wrong sentence, and
//! nothing else fails.
//!
//! `SPELL_CAST_OK` (`0xFF`) has no constant here: it is the reference's own custom sentinel for
//! "no failure", explicitly *"don't must be send to client"*, and the absence of a failure is
//! `Option::None` in this port.
//!
//! The hand-written goldens live next door in `cast_result_tests.rs`, NOT here: this file is
//! overwritten by every generator run, and a golden the generator emits cannot disagree with it.
//!
//! upstream: classic/src/game/Spells/SpellDefines.h `SpellCastResult`

/// The reason a cast was refused, as the byte `SMSG_CAST_RESULT` carries.
///
/// upstream: classic/src/game/Spells/SpellDefines.h `SpellCastResult`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CastFailure(u8);

impl CastFailure {
    /// The raw byte, for the packet builder.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// A reason the reference's table does not name — an out-of-range value from content or a
    /// script. The client answers it with `SPELL_FAILED_UNKNOWN`'s "Unknown reason".
    #[must_use]
    pub const fn from_raw(value: u8) -> Self {
        Self(value)
    }
}

impl CastFailure {''']

for name, value, comment in rows:
    short = name.removeprefix("SPELL_FAILED_")
    if name in ("SPELL_CAST_OK", "SPELL_NOT_FOUND"):
        short = name.removeprefix("SPELL_")
    doc = "`{}`".format(name)
    if comment and comment not in ("", "//"):
        doc += " — {}".format(comment.rstrip())
    out.append("    /// {}".format(doc))
    out.append("    pub const {}: Self = Self(0x{:02X});".format(short, value))

out.append("}")
out.append("")

pathlib.Path("crates/world-core/src/spells/cast_result.rs").parent.mkdir(
    parents=True, exist_ok=True
)
pathlib.Path("crates/world-core/src/spells/cast_result.rs").write_text("\n".join(out))
print("generated {} constants".format(len(rows)))
