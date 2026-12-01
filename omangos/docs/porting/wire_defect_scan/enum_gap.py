"""For every closed enum the typed crate uses on a still-legacy opcode, does it accept every value
the C++ enum defines?

Same method that settled Area/Map: extract both value sets and diff them. A gtker enum missing a
value the reference can produce is a packet that cannot be sent (outbound) or a frame that is
dropped (inbound).
"""
import pathlib, re, collections

BASE = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wow_world_base-0.3.0/src/inner/vanilla")
GTKER = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wow_world_messages-0.3.0/src/world/vanilla")
CPP = pathlib.Path("/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game")

# ---- gtker: enum -> accepted integer values (from its `from_int` match) --------------------
gtker_vals = {}
for f in list(BASE.rglob("*.rs")) + list(GTKER.rglob("*.rs")):
    text = f.read_text(errors="ignore")
    for m in re.finditer(r"pub enum ([A-Za-z0-9_]+)\s*\{", text):
        name = m.group(1)
        seg = text[m.end():]
        fi = seg.find("fn from_int(")
        if fi < 0:
            continue
        body = seg[fi:fi + 20000]
        vals = {int(v) for v in re.findall(r"^\s+(\d+) => Ok\(", body, re.M)}
        if vals:
            gtker_vals.setdefault(name, set()).update(vals)

# ---- C++: enum -> defined values (explicit `= N` members only) -----------------------------
cpp_vals = collections.defaultdict(set)
enum_re = re.compile(r"enum\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?::[^\{]+)?\{(.*?)\}", re.S)
for f in list(CPP.rglob("*.h")) + list(CPP.rglob("*.cpp")):
    try:
        text = f.read_text(errors="ignore")
    except OSError:
        continue
    for m in enum_re.finditer(text):
        name, body = m.group(1), m.group(2)
        for mm in re.finditer(r"^\s*([A-Z][A-Z0-9_]*)\s*=\s*(0x[0-9A-Fa-f]+|\d+)\s*,?", body, re.M):
            try:
                cpp_vals[name].add(int(mm.group(2), 0))
            except ValueError:
                pass


def cpp_match(gname):
    """Find the C++ enum that most plausibly corresponds, by name."""
    cands = []
    norm = gname.lower().rstrip("s")
    for cname in cpp_vals:
        if cname.lower().rstrip("s") == norm:
            cands.append(cname)
    return cands


ledger = pathlib.Path("docs/porting/WIRE_MIGRATION.tsv").read_text().splitlines()[1:]
legacy = {r.split("\t")[3] for r in ledger if r.split("\t")[5] == "legacy"}

# ---- which enums are actually used by a still-legacy message -------------------------------
used = collections.defaultdict(set)
for f in GTKER.glob("*msg_*.rs"):
    text = f.read_text(errors="ignore")
    m = re.search(r"pub struct ((?:SMSG|CMSG|MSG)_[A-Za-z0-9_]+)", text)
    if not m:
        continue
    op = re.sub(r"_(Client|Server)$", "", m.group(1))
    if op not in legacy:
        continue
    st = re.search(r"pub struct [A-Za-z0-9_]+\s*\{(.*?)^\}", text, re.S | re.M)
    if not st:
        continue
    for fname, ftype in re.findall(r"^\s*pub ([a-z_0-9]+): ([^,]+),$", st.group(1), re.M):
        ftype = ftype.strip()
        if ftype in gtker_vals:
            used[ftype].add("{}.{}".format(op, fname))

print("{:<26} {:>6} {:>6} {:>7}  {}".format("gtker enum", "gtker", "c++", "MISSING", "used by"))
gaps = []
for gname in sorted(used):
    gvals = gtker_vals[gname]
    cands = cpp_match(gname)
    if not cands:
        print("{:<26} {:>6} {:>6} {:>7}  {}".format(gname, len(gvals), "-", "?", "no C++ enum by that name"))
        continue
    cvals = set()
    for c in cands:
        cvals |= cpp_vals[c]
    missing = sorted(cvals - gvals)
    flag = str(len(missing)) if missing else "0"
    print("{:<26} {:>6} {:>6} {:>7}  {}".format(gname, len(gvals), len(cvals), flag,
                                                ", ".join(sorted(used[gname]))[:60]))
    if missing:
        gaps.append((gname, cands, missing, sorted(used[gname])))

print()
for gname, cands, missing, sites in gaps:
    print("GAP {} (C++ {}): cannot represent {}".format(gname, "/".join(cands), missing[:12]))
    print("    used by: {}".format(", ".join(sites)))
