"""Add one opcode to `crates/wire/src/opcodes.rs`, in its ascending position, with provenance.

    python3 docs/porting/wire_defect_scan/add_opcode.py NAME 0xNNNN <Opcodes.h line> "<blurb>"

The table is kept in ascending numeric order (the order `Opcodes.h` declares them in) and its
tests hold that ordering and the uniqueness of every number, so inserting by hand means finding
three separate places: the constant, the `declared!` list, and — indirectly — the cross-check
list. Doing it by eye is how a misfiled number gets in.

`SMSG_*` and `MSG_*` become `ServerOpcode`; `CMSG_*` becomes `ClientOpcode`, which is what stops a
client opcode reaching a send.

**Verify the number and the line against `Opcodes.h` yourself before running this.** A wrong
citation is worse than no citation: it looks checked.

After adding opcodes, re-run `regen_crosscheck.py` so the two-table agreement test covers them.
"""
import pathlib, re, sys

if len(sys.argv) != 5:
    print(__doc__)
    raise SystemExit(2)

name, value_s, line, blurb = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
value = int(value_s, 16)
kind = "ClientOpcode" if name.startswith("CMSG_") else "ServerOpcode"

p = pathlib.Path("crates/wire/src/opcodes.rs")
s = p.read_text()
if "pub const {}:".format(name) in s:
    print("{} already declared".format(name))
    raise SystemExit(0)

block = (
    "/// {}\n"
    "/// upstream: classic/src/game/Server/Opcodes.h:{} (`0x{:03X}`).\n"
    "pub const {}: {} = {}::new(0x{:04X});\n\n"
).format(blurb, line, value, name, kind, kind, value)

const_re = re.compile(
    r"^pub const ([A-Z0-9_]+): (ServerOpcode|ClientOpcode) = \2::new\((0x[0-9A-Fa-f]{4})\);$", re.M)

target = next(m for m in const_re.finditer(s) if int(m.group(3), 16) > value)
# Rewind over the doc comment and attributes belonging to THAT constant, so the insertion lands
# above its docs rather than between them and the item.
lines = s[:target.start()].splitlines(keepends=True)
while lines and (lines[-1].lstrip().startswith("///") or lines[-1].lstrip().startswith("#[")):
    lines.pop()
at = len("".join(lines))
s = s[:at] + block + s[at:]

entries = re.search(r"(const DECLARED: &\[\(u16, &str\)\] = declared!\[\n)(.*?)(\n    \];)", s, re.S)
names = [ln.strip().rstrip(",") for ln in entries.group(2).splitlines()]
vals = {m.group(1): int(m.group(3), 16) for m in const_re.finditer(s)}
idx = next((i for i, n in enumerate(names) if vals.get(n, 0) > value), len(names))
names.insert(idx, name)
s = s[:entries.start(2)] + "\n".join("        {},".format(n) for n in names) + s[entries.end(2):]

p.write_text(s)
print("added {} = 0x{:04X} ({})".format(name, value, kind))
