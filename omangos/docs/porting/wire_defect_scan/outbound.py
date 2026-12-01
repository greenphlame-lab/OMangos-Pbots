"""Compare, per outbound opcode, the ORDERED field widths the typed crate reads against the
ordered widths the C++ writes.

The two cheap detectors are spent (closed enums: 1 hit; fixed body length: 2 hits). This one is
stronger: it catches field ORDER, field WIDTH and field COUNT in a single diff, and it works on
variable-length packets too, which the length scan could not see.

gtker's widths come from its generated `read_inner` (the actual `read_uN_le` calls, in order) —
more reliable than its wowm doc comment, because enums hide their wire width there.
The C++ widths come from the `data << ...` sequence at the construction site.

Every hit still needs a human to read the C++. This narrows 389 opcodes to a shortlist.
"""
import pathlib, re, collections

GTKER = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wow_world_messages-0.3.0/src/world/vanilla")
CPP = pathlib.Path("/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game")

# ---- gtker: ordered widths from the generated reader ---------------------------------------
READ_W = [
    (r"vanilla_tbc_wrath_vector3d_read", 12), (r"vanilla_tbc_wrath_vector2d_read", 8),
    (r"read_packed_guid", 0), (r"read_sized_c_string_to_vec", 0),
    (r"read_u8_le", 1), (r"read_u16_le", 2), (r"read_u32_le", 4), (r"read_u64_le", 8),
    (r"read_f32_le", 4), (r"read_i32_le", 4), (r"read_u16_be", 2), (r"read_u32_be", 4),
    (r"read_guid", 8), (r"read_packed_guid", 0), (r"read_c_string_to_vec", 0),
    (r"read_sized_c_string_to_vec", 0), (r"read_u8_le_vec", 0),
]
READ_RE = re.compile("|".join("(?P<w{}>{})".format(i, p) for i, (p, _) in enumerate(READ_W)))
WIDTH_OF = {"w{}".format(i): w for i, (_, w) in enumerate(READ_W)}


def gtker_shape(text):
    m = re.search(r"fn read_inner\(.*?\n    \}\n", text, re.S)
    if not m:
        return None
    out = []
    for mm in READ_RE.finditer(m.group(0)):
        out.append(WIDTH_OF[mm.lastgroup])
    return out



SHARED = GTKER.parent / "shared"


def shared_files(prefixes):
    """Shared-expansion models that apply to vanilla."""
    if not SHARED.is_dir():
        return []
    return [f for f in SHARED.glob("*.rs")
            if "vanilla" in f.name and any(f.name.startswith(p) for p in prefixes)]

gtker = {}
for f in list(GTKER.glob("smsg_*.rs")) + shared_files(("smsg_",)):
    text = f.read_text(errors="ignore")
    n = re.search(r"pub struct (SMSG_[A-Z0-9_]+)", text)
    if not n:
        continue
    shape = gtker_shape(text)
    if shape:
        gtker[n.group(1)] = shape

# ---- C++: ordered widths from the `data << ...` sequence -----------------------------------
def cpp_width(expr):
    e = expr.strip()
    for pat, w in [
        (r"\buint8\b|\bint8\b|\buint8_t\b", 1),
        (r"\buint16\b|\bint16\b", 2),
        (r"\buint32\b|\bint32\b|\bfloat\b", 4),
        (r"\buint64\b|\bint64\b", 8),
        (r"GetPackGUID|PackGUID", 0),
    ]:
        if re.search(pat, e):
            return w
    if re.search(r"ObjectGuid|Guid\(|GetObjectGuid|GetLootGuid|guid\b|Guid\b", e):
        return 8
    if re.search(r'"|std::string|GetName|char const|\bname\b', e):
        return 0
    return None  # unknown - abstain rather than guess


start_re = re.compile(r"(?:WorldPacket\s+(\w+)|(\w+)\.Initialize)\s*\(\s*(SMSG_[A-Z0-9_]+)")
cpp = collections.defaultdict(list)
for f in list(CPP.rglob("*.cpp")) + list(CPP.rglob("*.h")):
    try:
        text = f.read_text(errors="ignore")
    except OSError:
        continue
    lines = text.splitlines()
    for i, line in enumerate(lines):
        m = start_re.search(line)
        if not m:
            continue
        var = m.group(1) or m.group(2)
        op = m.group(3)
        shape, unknown = [], False
        for l in lines[i + 1:i + 80]:
            if re.search(r"\b(SendPacket|SendDirectMessage|SendMessageTo|BroadcastPacket)\b", l):
                break
            if re.search(r"\.Initialize\s*\(", l):
                break
            w = re.match(r"\s*" + re.escape(var) + r"\s*<<\s*(.+?);\s*(?://.*)?$", l)
            if not w:
                if re.match(r"\s*(if|for|while|switch|\}|\{)", l) and shape:
                    unknown = True  # conditional tail - shape is not fixed
                continue
            # upstream chains writes on one line: `data << uint8(a) << uint32(b);`
            bad = False
            for part in re.split(r"<<", w.group(1)):
                if not part.strip():
                    continue
                cw = cpp_width(part)
                if cw is None:
                    bad = True
                    break
                shape.append(cw)
            if bad:
                unknown = True
                break
        if shape:
            cpp[op].append((shape, unknown, "{}:{}".format(f.relative_to(CPP), i + 1)))

ledger = pathlib.Path("docs/porting/WIRE_MIGRATION.tsv").read_text().splitlines()[1:]
legacy = {r.split("\t")[3] for r in ledger if r.split("\t")[5] == "legacy"}

print("{:<40} {:<22} {:<22} {}".format("opcode", "typed crate reads", "the C++ writes", "site"))
hits = 0
for op in sorted(legacy & set(gtker) & set(cpp)):
    g = gtker[op]
    # a packet built at several sites: agreeing with ANY complete one is fine
    matches = [s for s, unk, _ in cpp[op] if not unk and s == g]
    if matches:
        continue
    complete = [(s, site) for s, unk, site in cpp[op] if not unk]
    if not complete:
        continue  # every site had a conditional tail or an expression we could not size
    s, site = complete[0]
    hits += 1
    print("{:<40} {:<22} {:<22} {}".format(
        op, "".join(str(x) for x in g)[:22], "".join(str(x) for x in s)[:22], site))

print("\n{} outbound opcodes whose field-width sequence differs from the reference".format(hits))
print("(0 = variable-width: packed guid or string. Each needs the C++ read before acting.)")
