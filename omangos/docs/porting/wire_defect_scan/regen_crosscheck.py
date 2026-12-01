"""Regenerate `opcodes::tests::the_two_opcode_tables_never_disagree`'s shared-name list.

    python3 docs/porting/wire_defect_scan/regen_crosscheck.py

`crates/wire/src/opcodes.rs` was read by line from CMaNGOS `Opcodes.h`; `crates/wire/src/messages/
opcode.rs` came from benilla, which read vmangos. The two were derived independently, so their
agreement on every shared name is a real cross-validation of both — and a disagreement would be a
live protocol bug in one of them.

That test enumerates the intersection explicitly, so it goes stale the moment an opcode is added:
the count assertion still passes while the new name is simply not covered. Run this after every
`add_opcode.py`.
"""
import pathlib, re, textwrap

ours_path = pathlib.Path("crates/wire/src/opcodes.rs")
ours_src = ours_path.read_text()
theirs_src = pathlib.Path("crates/wire/src/messages/opcode.rs").read_text()

ours = set(re.findall(r"^pub const ([A-Z0-9_]+): (?:Server|Client)Opcode = ", ours_src, re.M))
theirs = set(re.findall(r"^pub const ([A-Z0-9_]+): u16 = ", theirs_src, re.M))
shared = sorted(ours & theirs)

names = textwrap.fill(", ".join(shared), width=92,
                      initial_indent=" " * 12, subsequent_indent=" " * 12)

m = re.search(r"( {8}shared_opcodes!\()(.*?)(\);\n)", ours_src, re.S)
assert m, "shared_opcodes! invocation not found - has the test been renamed?"
s = ours_src[:m.start(2)] + "\n" + names + ",\n        " + ours_src[m.end(2):]

s, n = re.subn(r'assert_eq!\(SHARED, \d+, "the shared-opcode set changed',
               'assert_eq!(SHARED, {}, "the shared-opcode set changed'.format(len(shared)), s)
assert n == 1, "the SHARED count assertion was not found"
s = re.sub(r"all \d+ shared names", "all {} shared names".format(len(shared)), s)

ours_path.write_text(s)
print("cross-check regenerated: {} shared opcodes".format(len(shared)))
