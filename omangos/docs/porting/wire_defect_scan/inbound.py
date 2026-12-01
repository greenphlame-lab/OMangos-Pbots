"""The inbound half of the shape scan: gtker's read widths vs the C++ `recv_data >>` sequence.

Inbound is the more dangerous direction. An outbound mismatch sends a malformed packet; an
inbound one means the frame does not decode at all, so the opcode is silently dropped before
dispatch and the feature simply does nothing (exactly how the 13 text emotes died).
"""
import pathlib, re, collections

GTKER = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/wow_world_messages-0.3.0/src/world/vanilla")
CPP = pathlib.Path("/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game")

READ_W = [
    (r"vanilla_tbc_wrath_vector3d_read", -3), (r"vanilla_tbc_wrath_vector2d_read", -2),
    (r"read_packed_guid", 0), (r"read_sized_c_string_to_vec", 0),
    (r"read_u8_le", 1), (r"read_u16_le", 2), (r"read_u32_le", 4), (r"read_u64_le", 8),
    (r"read_f32_le", 4), (r"read_i32_le", 4), (r"read_u16_be", 2), (r"read_u32_be", 4),
    (r"read_guid", 8), (r"read_c_string_to_vec", 0), (r"read_u8_le_vec", 0),
]
READ_RE = re.compile("|".join("(?P<w{}>{})".format(i, p) for i, (p, _) in enumerate(READ_W)))
WIDTH_OF = {"w{}".format(i): w for i, (_, w) in enumerate(READ_W)}


SHARED = GTKER.parent / "shared"


def shared_files(prefixes):
    """Shared-expansion models that apply to vanilla."""
    if not SHARED.is_dir():
        return []
    return [f for f in SHARED.glob("*.rs")
            if "vanilla" in f.name and any(f.name.startswith(p) for p in prefixes)]

gtker = {}
for f in (list(GTKER.glob("cmsg_*.rs")) + list(GTKER.glob("msg_*.rs"))
          + shared_files(("cmsg_", "msg_"))):
    text = f.read_text(errors="ignore")
    names = re.findall(r"pub struct ((?:CMSG|MSG)_[A-Za-z0-9_]+)", text)
    if not names:
        continue
    # prefer the _Client half of a bidirectional MSG_; a bare name is already client-side
    client = [x for x in names if x.endswith("_Client")] or [x for x in names if "_Server" not in x]
    if not client:
        continue
    n = re.match(r"(.*)", client[0])
    m = re.search(r"fn read_inner\(.*?\n    \}\n", text, re.S)
    if not m:
        continue
    shape = []
    for mm in READ_RE.finditer(m.group(0)):
        w = WIDTH_OF[mm.lastgroup]
        # negative = a composite of |w| f32s, which the C++ writes as separate fields
        shape.extend([4] * -w if w < 0 else [w])
    gtker[re.sub(r"_(Client|Server)$", "", n.group(1))] = shape

# ---- the declared C++ locals, so `recv_data >> x` can be sized ------------------------------
TYPE_W = {
    "uint8": 1, "int8": 1, "uint8_t": 1, "bool": 1,
    "uint16": 2, "int16": 2,
    "uint32": 4, "int32": 4, "float": 4,
    "uint64": 8, "int64": 8, "ObjectGuid": 8,
}


def handler_bodies():
    """Yield (handler, body, packet-parameter name, site) for every WorldSession::HandleXxx.

    The parameter name is captured rather than assumed: handlers spell it `recv_data`,
    `recvPacket`, `recvData` and others, and hardcoding one made the rest look like they read
    nothing. A commented-out name (`WorldPacket& /*recv_data*/`) yields None — that handler
    genuinely ignores the body.
    """
    sig = re.compile(
        r"^void WorldSession::(Handle\w+)\s*\(\s*WorldPacket\s*&\s*(?:/\*\s*(\w+)\s*\*/|(\w+))\s*\)"
        r"\s*\n\{(.*?)^\}", re.S | re.M)
    for f in CPP.rglob("*.cpp"):
        try:
            text = f.read_text(errors="ignore")
        except OSError:
            continue
        for m in sig.finditer(text):
            commented, live = m.group(2), m.group(3)
            yield (m.group(1), m.group(4), live,
                   "{}:{}".format(f.relative_to(CPP), text[:m.start()].count("\n") + 1))


cpp = {}
for name, body, packet, site in handler_bodies():
    # a commented-out read consumes nothing: `// recv_data.read_skip<uint8>(); client crash`
    body = re.sub(r"//[^\n]*", "", body)
    locals_ = {}
    for m in re.finditer(r"^\s*(\w+)\s+([\w\s,]+);", body, re.M):
        ty = m.group(1)
        if ty not in TYPE_W:
            continue
        for var in m.group(2).split(","):
            var = var.strip()
            if var.isidentifier():
                locals_[var] = TYPE_W[ty]
    shape, unknown = [], False
    # walk reads in source order, whether they bind a value or skip it
    reads = re.compile(
        re.escape(packet) + r"\s*(?:>>\s*(?P<into>.+?)"
        r"|\.read_skip\s*<\s*(?P<skip>\w+)\s*>\s*\(\s*\));") if packet else None
    for m in (reads.finditer(body) if reads else []):
        if m.group("skip"):
            w = TYPE_W.get(m.group("skip"))
            if w is None:
                unknown = True
            else:
                shape.append(w)
            continue
        for part in re.split(r">>", m.group("into")):
            part = part.strip()
            if not part:
                continue
            if part in locals_:
                shape.append(locals_[part])
            elif re.search(r"std::string|\bname\b|\bmsg\b|\btext\b|\bchannel\b", part):
                shape.append(0)
            else:
                unknown = True
    # An EMPTY shape is a real datum, not a miss: an opcode whose handler reads nothing must have
    # an empty body, and a crate that demands fields for it rejects every frame. Recording only
    # non-empty shapes counted 84 of these as "handler not found" and skipped the comparison.
    cpp[name] = (shape, unknown, site)

# `Opcodes.cpp`'s table names the handler for every opcode; the ledger's column is fuzzy-matched
# and misses many, which is what capped this scan's coverage at under half.
OPCODES_CPP = (CPP / "Server" / "Opcodes.cpp").read_text(errors="ignore")
handler_by_opcode = dict(re.findall(
    r'\{\s*"([A-Z_0-9]+)"\s*,[^}]*&WorldSession::(\w+)\s*\}', OPCODES_CPP))

ledger = pathlib.Path("docs/porting/WIRE_MIGRATION.tsv").read_text().splitlines()[1:]
rows = [r.split("\t") for r in ledger]
legacy = {}
for r in rows:
    if r[5] != "legacy" or r[1] != "inbound":
        continue
    # prefer the authoritative table; fall back to the ledger's own column
    legacy[r[3]] = handler_by_opcode.get(r[3], "") or r[4]

print("{:<38} {:<20} {:<20} {}".format("opcode", "typed crate reads", "the C++ reads", "handler"))
hits = compared = 0
skipped = {"no gtker model": 0, "no handler named": 0, "handler not found": 0, "unsizeable": 0}
for op, handler_ref in sorted(legacy.items()):
    if op not in gtker:
        skipped["no gtker model"] += 1
        continue
    if not handler_ref:
        skipped["no handler named"] += 1
        continue
    handler = handler_ref.split("::")[-1]
    if handler in {"Handle_ServerSide", "Handle_NULL", "Handle_Deprecated", "Handle_EarlyProccess"}:
        skipped["no real handler"] = skipped.get("no real handler", 0) + 1
        continue
    if handler not in cpp:
        skipped["handler not found"] += 1
        continue
    c, unknown, site = cpp[handler]
    if unknown:
        skipped["unsizeable"] += 1
        continue
    compared += 1
    g = gtker[op]
    if g == c:
        continue
    hits += 1
    print("{:<38} {:<20} {:<20} {}".format(
        op, "".join(map(str, g))[:20], "".join(map(str, c))[:20], site))

print("\n{} differ, out of {} actually compared (of {} still-legacy inbound)".format(
    hits, compared, len(legacy)))
print("NOT compared: " + ", ".join("{} {}".format(v, k) for k, v in skipped.items() if v))
print("(0 = variable width. Each hit needs the C++ read before acting.)")
