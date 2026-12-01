"""Regenerate `docs/porting/WIRE_MIGRATION.tsv` — the wire-migration burn-down ledger.

    python3 docs/porting/wire_migration_ledger.py        # from the repo root

An analysis aid, not part of the build or the check gate: nothing in the Rust workspace runs it,
and it needs only python3 and the CMaNGOS reference checkout. The ledger it writes is the work
list for migrating the 1.12.1 protocol off `wow_world_messages` (see `crates/wire/FORK.md` and
the plan it cites); `wire::tests::the_ledger_matches_the_dispatch` holds the two in step.

Nothing here is hand-listed, because a prose dispatch list has silently dropped items in this
repo before. Every row is derived:

  * inbound  - the opcodes `crates/wire/src/lib.rs` reads: `is_movement_opcode`'s numeric ranges,
               every module-level `const NAME: u32 = 0x…;`, and the named `FULLY_WIRE` families.
               The typed dispatch it used to scan no longer exists.
  * outbound - the `SMSG_*` / `MSG_*_Server` structs production code actually constructs.
  * numbers  - `crates/wire/src/opcodes.rs`, then benilla's table, then `Opcodes.h`.
  * family   - benilla's `messages/` module, else the `world-core` module, else the C++ handler
               file. This is the batch boundary.
  * status   - see `status_for`. `legacy` is the count that has to reach zero.
"""

import pathlib, re, collections

ROOT = pathlib.Path(".")

# ---- opcode numbers, from whichever table names them -------------------------------------
numbers = {}
for m in re.finditer(r"^pub const ([A-Z0-9_]+): u16 = (0x[0-9A-Fa-f]+);",
                     (ROOT / "crates/wire/src/messages/opcode.rs").read_text(), re.M):
    numbers[m.group(1)] = int(m.group(2), 16)
for m in re.finditer(r"^pub const ([A-Z0-9_]+): (?:Server|Client)Opcode = \w+::new\((0x[0-9A-Fa-f]+)\);",
                     (ROOT / "crates/wire/src/opcodes.rs").read_text(), re.M):
    numbers[m.group(1)] = int(m.group(2), 16)

# ...and from the C++ reference, which is the spec and names every 1.12 opcode.
OPCODES_H = pathlib.Path(
    "/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game/Server/Opcodes.h")
cpp_numbers = {}
if OPCODES_H.exists():
    for m in re.finditer(r"^\s+((?:SMSG|CMSG|MSG)_[A-Z0-9_]+)\s+= (0x[0-9A-Fa-f]+),",
                         OPCODES_H.read_text(), re.M):
        cpp_numbers[m.group(1)] = int(m.group(2), 16)
for name, value in cpp_numbers.items():
    numbers.setdefault(name, value)

# ---- which benilla module owns each opcode (the batch boundary) ---------------------------
owner = {}
for f in sorted((ROOT / "crates/wire/src/messages").rglob("*.rs")):
    rel = f.relative_to(ROOT / "crates/wire/src/messages").with_suffix("")
    mod = str(rel).replace("/", "::")
    if mod in {"opcode", "opcode_names", "packet", "parse", "mod"}:
        continue
    text = f.read_text()
    for name in re.findall(r"\b((?:SMSG|CMSG|MSG)_[A-Z0-9_]+)\b", text):
        owner.setdefault(name, mod)

# ---- inbound: what the WIRE layer claims --------------------------------------------------
# There is no typed `ClientOpcodeMessage` dispatch left to scan: `read_client_message` answers
# every in-world opcode, and `bin/vanilla-world/src/server.rs` names none of them. Scanning for
# arms would now return the empty set and silently drop seven rows that ARE handled — which is the
# under-count this ledger exists to prevent — so inbound is derived from `wire` instead:
#
#   * `is_movement_opcode`'s numeric ranges. The movement family is dispatched by NUMBER (the
#     bodies are all one `MovementInfo`), so those opcodes appear nowhere in Rust as names and can
#     only be recovered this way.
#   * every module-level `const NAME: u32 = 0x…;` in `crates/wire/src/lib.rs`. Each one is an
#     inbound opcode the reader claims by number — the MovementInfo-bearing ACKs, the faction
#     toggles, the mis-modelled bool-flag family.
#   * `FULLY_WIRE` below, for the families answered through a named table.
#
# Names come back from `Opcodes.h` by number, because that is the only table that names them all.
_WIRE_LIB = (ROOT / "crates/wire/src/lib.rs").read_text()
_inbound_name = {
    value: name
    for name, value in sorted(cpp_numbers.items())
    if name.startswith(("CMSG_", "MSG_"))
}

def _wire_claimed_numbers():
    """The opcode numbers `crates/wire/src/lib.rs` reads by number."""
    claimed = set()
    body = re.search(r"const fn is_movement_opcode.*?\n}", _WIRE_LIB, re.S)
    if body:
        text = "\n".join(line.split("//", 1)[0] for line in body.group(0).splitlines())
        for lo, hi in re.findall(r"(0x[0-9A-Fa-f]+)\s*\.\.=\s*(0x[0-9A-Fa-f]+)", text):
            claimed.update(range(int(lo, 16), int(hi, 16) + 1))
        text = re.sub(r"0x[0-9A-Fa-f]+\s*\.\.=\s*0x[0-9A-Fa-f]+", "", text)
        claimed.update(int(n, 16) for n in re.findall(r"0x[0-9A-Fa-f]+", text))
    for value in re.findall(r"^const [A-Z0-9_]+: u32 = (0x[0-9A-Fa-f]+);", _WIRE_LIB, re.M):
        claimed.add(int(value, 16))
    return claimed

inbound = sorted(
    {_inbound_name[n] for n in _wire_claimed_numbers() if n in _inbound_name}
)

# ---- outbound: what production code actually constructs -----------------------------------
# A typed struct literal — `SMSG_NAME { .. }` — read out of CODE only.
#
# Two things that look identical to a name-then-brace scan are not constructions:
#
#   * a comment. `SMSG_MOUNTSPECIAL_ANIM` stayed `legacy` after both of its sends were migrated,
#     because two doc comments write the packet as `SMSG_MOUNTSPECIAL_ANIM{guid}`.
#   * a QUALIFIED name outside the typed module. `wire::opcodes::` and `world-core`'s `raw::`
#     re-export hold `ServerOpcode` constants, never a struct, so
#     `if *opcode == raw::SMSG_UPDATE_OBJECT => {` and
#     `if opcode != wire::opcodes::SMSG_PARTY_COMMAND_RESULT {` are opcode comparisons whose block
#     opens on the same line.
#
# Counting either sends a genuinely migrated row back to `legacy`.
_CONSTRUCTION = re.compile(r"(\w+(?:::\w+)*::)?\b(SMSG_[A-Z0-9_]+|MSG_[A-Z0-9_]+_Server)\s*\{")
_PROD_FILES = [
    _f
    for _d in ("crates/world-core", "crates/character")
    for _f in (ROOT / _d).rglob("*.rs")
] + [
    ROOT / "bin/vanilla-world/src/lib.rs",
    ROOT / "bin/vanilla-world/src/server.rs",
    ROOT / "bin/vanilla-world/src/query.rs",
]
outbound = set()
for _f in _PROD_FILES:
    if not _f.exists():
        continue
    for _line in _f.read_text(errors="ignore").splitlines():
        for _qualifier, _name in _CONSTRUCTION.findall(_line.split("//", 1)[0]):
            if _qualifier and _qualifier.rstrip(":").rsplit("::", 1)[-1] != "vanilla":
                continue
            outbound.add(_name)
outbound = sorted(outbound)

def code_only(text):
    """`text` with whole-line `//` comments (doc comments included) dropped.

    An opcode NAMED IN PROSE is not an opcode `wire::server` builds, and only the `wire` status
    below is read through this: a module doc naming a packet to say where it lives was being
    counted as a finished builder. Not theoretical — `crates/wire/src/server/taxi.rs`'s own
    header names the four `SMSG_*` taxi replies precisely to record that they are hand-serialized
    ELSEWHERE, and the scan read that sentence as four finished `wire` rows.

    The `handrolled` scan below strips comments too, for the same reason. It did not always: the
    argument was that `SMSG_QUESTGIVER_QUEST_FAILED` / `SMSG_QUESTUPDATE_FAILEDTIMER` had builders
    in `crates/wire/src/lib.rs` — inside `wire`, but outside the `server/` directory this file
    scans — so a prose mention was the only thing keeping their rows alive. Those builders are in
    `wire::server::quest_log` now and `lib.rs` holds no outbound builder at all, so the exception
    expired with the condition that justified it.

    `use` items go too, for the same reason a comment does. `crates/wire/src/server/bg.rs` imports
    every opcode its module might build in one `use crate::opcodes::{...}` list, so an import alone
    kept a builder's opcode counted as `wire` even after the per-builder caller check had excluded
    that builder's body. An import is not a send."""
    text = re.sub(r"^\s*//.*$", "", text, flags=re.M)
    return re.sub(r"^use\s[^;]*;", "", text, flags=re.M | re.S)

# Opcodes production code sends WITHOUT constructing a typed struct — a body hand-rolled into a
# `Vec<u8>`. Neither discovery above sees these, so once a packet was first hand-serialized it
# dropped off the work list entirely. Subtract the typed-struct hits: `SMSG_X { .. }` also
# contains the bare name, and counting those here would relabel real `legacy` rows.
_typed = {re.sub(r"_(Client|Server)$", "", _n) for _n in outbound}
HANDROLLED_SRC = {}
# `e2e.rs` is `#[cfg(test)] mod e2e` — a harness that drives CLIENTS against a live server. The
# packets it names are not this server's sends.
_TEST_HARNESSES = {"bin/vanilla-world/src/e2e.rs"}
for _d in ("crates/world-core/src", "bin/vanilla-world/src", "crates/character/src"):
    for _f in (ROOT / _d).rglob("*.rs"):
        if str(_f.relative_to(ROOT)) in _TEST_HARNESSES:
            continue
        _t = _f.read_text(errors="ignore")
        _cut = _t.find("mod tests")
        _t = _t[:_cut] if _cut != -1 else _t
        # Comments go, as they do in every other scan here: a packet NAMED IN PROSE is not a
        # packet this port sends. `SMSG_GROUP_DESTROYED`, which 1.12 provably never reaches,
        # earned four rows this way — the explanation of why it is never sent, and two tests
        # asserting it is not.
        _t = "\n".join(_line.split("//", 1)[0] for _line in _t.splitlines())
        for _n in set(re.findall(r"\b((?:SMSG|MSG)_[A-Z0-9_]+)\b", _t)):
            _b = re.sub(r"_(Client|Server)$", "", _n)
            if _b not in _typed and _b in numbers:
                HANDROLLED_SRC.setdefault(_n, str(_f.relative_to(ROOT)))
# a "symbol" no table and no C++ header names is a grep artifact (a macro fragment), not
# an opcode — drop it rather than carry a phantom row.
outbound = [n for n in outbound if re.sub(r"_(Client|Server)$", "", n) in numbers]

# ---- where the C++ handler lives -----------------------------------------------------------
CPP = pathlib.Path("/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game")
handler_of = {}
if CPP.exists():
    for f in CPP.rglob("*.cpp"):
        try:
            text = f.read_text(errors="ignore")
        except OSError:
            continue
        for m in re.finditer(r"\bWorldSession::(Handle\w+)", text):
            handler_of.setdefault(m.group(1), str(f.relative_to(CPP)))

def handler_for(opcode):
    """`CMSG_NAME_QUERY` -> the `HandleNameQueryOpcode` the reference declares, if it has one."""
    stem = re.sub(r"^(CMSG|SMSG|MSG)_", "", opcode).replace("_", "").lower()
    for name, path in handler_of.items():
        body = name[len("Handle"):].replace("Opcode", "").lower()
        if body == stem:
            return "{}::{}".format(path, name)
    return ""

# ---- fallback family: the world-core module that handles it (the plan's batch boundary) ---
wc_owner = {}
for f in sorted((ROOT / "crates/world-core/src").rglob("*.rs")):
    mod = f.stem
    if mod in {"world", "lib"}:
        continue
    for name in re.findall(r"\b((?:SMSG|CMSG|MSG)_[A-Z0-9_]+)\b", f.read_text()):
        wc_owner.setdefault(name, "world-core::" + mod)

# ---- status: who actually decodes/encodes the body today ---------------------------------
# `wire`   - this port owns the layout AND the vocabulary
# `native` - this port reads the body from the reference layout, but hands it over in the
#            dependency's typed vocabulary because the dispatch arm still matches that shape
# `legacy` - the dependency owns the body. This is the count that has to reach zero.
def _code_only(text):
    """`text` with `//`-comments dropped and everything from `mod tests` onward cut away.

    A bare opcode name is the only signal available here, so a name that appears solely in prose
    or in a test would otherwise read as a reader. It has happened: a test comment naming
    `CMSG_TUTORIAL_FLAG` (to say why its number must NOT be treated as empty-bodied) moved that
    row from `legacy` to `native` without a line of parsing being written.
    """
    body = text.split("\nmod tests", 1)[0].split("\n#[cfg(test)]", 1)[0]
    return "\n".join(line.split("//", 1)[0] for line in body.splitlines())


WIRE_SRC = _code_only((ROOT / "crates/wire/src/lib.rs").read_text())
# Outbound packets `wire::server` already builds. Derived, not listed: a migrated packet stops
# being constructed as a typed struct, so it would otherwise drop out of the scan entirely and
# shrink the denominator — progress would look like the work never existed.
# Only modules something outside the wire crate actually calls: a layout module with no consumer
# has changed nothing about what goes on the socket, so its opcodes must not count as migrated.
_CONSUMER_SRC = "".join(
    f.read_text(errors="ignore")
    for d in ("crates/world-core/src", "bin/vanilla-world/src", "crates/character/src")
    for f in (ROOT / d).rglob("*.rs")
)
def _builder_chunks(text):
    """`text` split into `(builder fn name or None, source)` pieces.

    A chunk runs from one top-level `pub fn` to the next top-level item, so every opcode name a
    builder mentions travels with the builder rather than with the module. `None` is everything
    outside a builder — consts, structs, the test module — which is judged by the module rule.
    """
    starts = [m.start() for m in re.finditer(r"^pub fn (\w+)", text, re.M)]
    names = re.findall(r"^pub fn (\w+)", text, re.M)
    if not starts:
        return [(None, text)]
    chunks = [(None, text[:starts[0]])]
    bounds = starts + [len(text)]
    for i, name in enumerate(names):
        body = text[bounds[i]:bounds[i + 1]]
        # a builder's chunk ends where the test module starts, whatever follows it
        cut = body.find("\n#[cfg(test)]")
        if cut != -1:
            chunks.append((name, body[:cut]))
            chunks.append((None, body[cut:]))
        else:
            chunks.append((name, body))
    return chunks

def _builder_is_called(stem, name):
    """Does anything outside the wire crate actually call `wire::server::<stem>::<name>`?

    Matching the bare identifier was wrong: `MapState::play_sound` in `world.rs` satisfied
    `sound::play_sound`, so `SMSG_PLAY_SOUND` read `wire` while all six sends still went through
    the typed lane. Matching only the fully qualified path is wrong the other way — consumers
    reach a builder three legitimate ways, so resolve the `use` statements instead:

      * qualified    `wire::server::loot::item_push_result(..)`
      * module alias `use wire::server::group as group_wire;` then `group_wire::group_invite(..)`
                     (`self` inside the braces binds the module under its own name)
      * item import  `use wire::server::social::{friend_list, ignore_list};` then `friend_list(..)`
      * bare module  `use wire::server::monster_move;` then `monster_move::linear_body(..)`
                     (the same binding `{self}` makes, written without the braces)

    A `pub use` re-export counts as reached: the builder is then callable through the re-exporting
    module, whose own callers are outside this scan.
    """
    if re.search(r"\bwire::server::" + stem + r"::" + name + r"\b", _CONSUMER_SRC):
        return True
    if re.search(
        r"\buse\s+wire::server::" + stem + r"\s*;", _CONSUMER_SRC
    ) and re.search(r"\b" + stem + r"::" + name + r"\b", _CONSUMER_SRC):
        return True
    for _alias in re.findall(
        r"\buse\s+wire::server::" + stem + r"\s+as\s+(\w+)\s*;", _CONSUMER_SRC
    ):
        if re.search(r"\b" + _alias + r"::" + name + r"\b", _CONSUMER_SRC):
            return True
    for _use in re.finditer(
        r"\b(pub\s+)?use\s+wire::server::" + stem + r"::(\{[^}]*\}|\w+)", _CONSUMER_SRC
    ):
        _is_reexport, _tail = _use.group(1), _use.group(2)
        _items = [i.strip() for i in _tail[1:-1].split(",")] if _tail.startswith("{") else [_tail]
        for _item in _items:
            if _item == "self":
                if re.search(r"\b" + stem + r"::" + name + r"\b", _CONSUMER_SRC):
                    return True
                continue
            _parts = [_p.strip() for _p in _item.split(" as ")]
            if _parts[0] != name:
                continue
            if _is_reexport or re.search(
                r"(?<![\w:])" + _parts[-1] + r"\s*\(", _CONSUMER_SRC
            ):
                return True
    return False


SERVER_SRC = ""
_unused_modules = []
_unused_builders = []
for _f in sorted((ROOT / "crates/wire/src/server").rglob("*.rs")):
    _text = _f.read_text()
    # The golden tests name every opcode their module builds, so a test kept a retired builder's
    # opcode counted as `wire` even after the builder itself lost its last caller. Judge the
    # module's production code only.
    _cut = _text.find("\n#[cfg(test)]")
    if _cut != -1:
        _text = _text[:_cut]
    # Only outbound builders are judged here. A reader-only module is reached through
    # `ClientPacket`, not `wire::server::<mod>`, so absence of that path proves nothing.
    _builds = "(ServerOpcode, Vec<u8>)" in _text
    if not _builds:
        SERVER_SRC += _text
        continue
    if not re.search(r"\bwire::server::" + _f.stem + r"\b", _CONSUMER_SRC):
        _unused_modules.append(_f.stem)
        continue
    # The module IS called — but per BUILDER, not per module. Writing a new builder into a module
    # that already has consumers used to mark its opcodes migrated on the spot: three of the
    # battleground bodies flipped to `wire` the moment `server/bg.rs` named them, while
    # `world-core` still hand-serialized all three. Judge each builder by its own callers.
    for _name, _chunk in _builder_chunks(_text):
        # Only outbound builders are judged. A `read_*` parser is called from
        # `crates/wire/src/lib.rs`, never from `world-core`, so its absence here proves nothing —
        # and judging it would report every migrated reader in the crate as dead.
        _is_builder = "(ServerOpcode, Vec<u8>)" in _chunk.split("{", 1)[0]
        if _name is None or not _is_builder or _builder_is_called(_f.stem, _name):
            SERVER_SRC += _chunk
        else:
            _unused_builders.append("{}::{}".format(_f.stem, _name))
WIRE_OUTBOUND = set(re.findall(r"\b((?:SMSG|MSG)_[A-Z0-9_]+)\b", code_only(SERVER_SRC)))
# ...plus the opcodes a consumer hands TO a wire builder. One builder can serve several opcodes
# with the caller choosing which — `wire::server::auction::list_result` takes the opcode as its
# first argument and never names one itself — so those three auction pages appear nowhere in the
# builder's own code and would read as unmigrated. Credit whatever a `wire::server::` call site
# passes in.
def _call_args(text, open_paren):
    """The balanced argument list starting at `text[open_paren] == "("`, or `""` if unbalanced."""
    depth = 0
    for i in range(open_paren, len(text)):
        if text[i] == "(":
            depth += 1
        elif text[i] == ")":
            depth -= 1
            if depth == 0:
                return text[open_paren:i]
    return ""

for _call in re.finditer(r"wire::server::\w+::\w+\(", _CONSUMER_SRC):
    _args = _call_args(_CONSUMER_SRC, _call.end() - 1)
    WIRE_OUTBOUND.update(re.findall(r"\b((?:SMSG|MSG)_[A-Z0-9_]+)\b", _args))
FULLY_WIRE = {
    "CMSG_SET_FACTION_ATWAR", "CMSG_SET_FACTION_INACTIVE", "CMSG_SET_WATCHED_FACTION",
    "CMSG_UPDATE_ACCOUNT_DATA", "CMSG_AUCTION_LIST_ITEMS", "MSG_QUEST_PUSH_RESULT",
    "CMSG_PAGE_TEXT_QUERY", "CMSG_STABLE_REVIVE_PET", "CMSG_BINDER_ACTIVATE",
    "CMSG_LOOT_ROLL", "CMSG_TEXT_EMOTE",
    "CMSG_DUEL_ACCEPTED", "CMSG_DUEL_CANCELLED", "CMSG_BANKER_ACTIVATE",
    "CMSG_BUY_BANK_SLOT", "CMSG_AUTOBANK_ITEM", "CMSG_AUTOSTORE_BANK_ITEM",
    "CMSG_INITIATE_TRADE", "CMSG_BEGIN_TRADE", "CMSG_BUSY_TRADE", "CMSG_IGNORE_TRADE",
    "CMSG_ACCEPT_TRADE", "CMSG_UNACCEPT_TRADE", "CMSG_CANCEL_TRADE", "CMSG_SET_TRADE_ITEM",
    "CMSG_CLEAR_TRADE_ITEM", "CMSG_SET_TRADE_GOLD",
    "CMSG_CANCEL_AURA", "CMSG_PET_SET_ACTION", "CMSG_PET_ACTION", "CMSG_PET_ABANDON",
    "CMSG_PET_RENAME", "CMSG_PET_CANCEL_AURA", "CMSG_PET_STOP_ATTACK", "CMSG_PET_UNLEARN",
    "MSG_LIST_STABLED_PETS", "CMSG_STABLE_PET", "CMSG_UNSTABLE_PET", "CMSG_BUY_STABLE_SLOT",
    "CMSG_GOSSIP_HELLO", "CMSG_GOSSIP_SELECT_OPTION", "CMSG_NPC_TEXT_QUERY",
    "CMSG_LIST_INVENTORY", "MSG_SAVE_GUILD_EMBLEM", "MSG_TABARDVENDOR_ACTIVATE",
    "MSG_TALENT_WIPE_CONFIRM",
    "CMSG_SEND_MAIL", "CMSG_GET_MAIL_LIST", "CMSG_ITEM_TEXT_QUERY", "CMSG_MAIL_TAKE_MONEY",
    "CMSG_MAIL_TAKE_ITEM", "CMSG_MAIL_MARK_AS_READ", "CMSG_MAIL_RETURN_TO_SENDER",
    "CMSG_MAIL_DELETE", "CMSG_MAIL_CREATE_TEXT_ITEM", "MSG_QUERY_NEXT_MAIL_TIME",
    "CMSG_SELL_ITEM", "CMSG_BUY_ITEM", "CMSG_BUY_ITEM_IN_SLOT", "CMSG_BUYBACK_ITEM",
    "CMSG_REPAIR_ITEM",
    "CMSG_NAME_QUERY", "CMSG_FRIEND_LIST", "CMSG_ADD_FRIEND", "CMSG_DEL_FRIEND",
    "CMSG_ADD_IGNORE", "CMSG_DEL_IGNORE",
    "CMSG_TRAINER_LIST", "CMSG_TRAINER_BUY_SPELL",
    "CMSG_TAXINODE_STATUS_QUERY", "CMSG_TAXIQUERYAVAILABLENODES", "CMSG_ACTIVATETAXI",
    "CMSG_ACTIVATETAXIEXPRESS",
    "CMSG_RESURRECT_RESPONSE", "CMSG_RECLAIM_CORPSE", "MSG_CORPSE_QUERY",
    "CMSG_SPIRIT_HEALER_ACTIVATE", "CMSG_WHO",
    "CMSG_PETITION_SHOWLIST", "CMSG_PETITION_BUY", "CMSG_PETITION_SHOW_SIGNATURES",
    "CMSG_PETITION_SIGN", "MSG_PETITION_DECLINE", "CMSG_OFFER_PETITION",
    "CMSG_TURN_IN_PETITION", "CMSG_PETITION_QUERY", "MSG_PETITION_RENAME",
    "CMSG_LOGOUT_REQUEST", "CMSG_LOGOUT_CANCEL",
    "CMSG_GUILD_ROSTER",
    "CMSG_GUILD_QUERY", "CMSG_GUILD_CREATE", "CMSG_GUILD_INVITE", "CMSG_GUILD_ACCEPT",
    "CMSG_GUILD_DECLINE", "CMSG_GUILD_INFO", "CMSG_GUILD_PROMOTE", "CMSG_GUILD_DEMOTE",
    "CMSG_GUILD_LEAVE", "CMSG_GUILD_REMOVE", "CMSG_GUILD_DISBAND", "CMSG_GUILD_LEADER",
    "CMSG_GUILD_MOTD", "CMSG_GUILD_INFO_TEXT", "CMSG_GUILD_RANK", "CMSG_GUILD_ADD_RANK",
    "CMSG_GUILD_DEL_RANK", "CMSG_GUILD_SET_PUBLIC_NOTE", "CMSG_GUILD_SET_OFFICER_NOTE",
    "CMSG_JOIN_CHANNEL", "CMSG_LEAVE_CHANNEL", "CMSG_CHANNEL_LIST", "CMSG_CHANNEL_PASSWORD",
    "CMSG_CHANNEL_SET_OWNER", "CMSG_CHANNEL_OWNER", "CMSG_CHANNEL_MODERATOR",
    "CMSG_CHANNEL_UNMODERATOR", "CMSG_CHANNEL_MUTE", "CMSG_CHANNEL_UNMUTE",
    "CMSG_CHANNEL_INVITE", "CMSG_CHANNEL_KICK", "CMSG_CHANNEL_BAN", "CMSG_CHANNEL_UNBAN",
    "CMSG_CHANNEL_ANNOUNCEMENTS", "CMSG_CHANNEL_MODERATE",
    "CMSG_QUERY_TIME", "CMSG_MOVE_SPLINE_DONE", "CMSG_PET_NAME_QUERY",
    "CMSG_CANCEL_CHANNELLING", "CMSG_SET_TARGET_OBSOLETE",
    "CMSG_GROUP_INVITE", "CMSG_GROUP_ACCEPT", "CMSG_GROUP_DECLINE", "CMSG_GROUP_UNINVITE",
    "CMSG_GROUP_UNINVITE_GUID", "CMSG_GROUP_SET_LEADER", "CMSG_LOOT_METHOD",
    "CMSG_GROUP_DISBAND", "CMSG_GROUP_CHANGE_SUB_GROUP", "CMSG_REQUEST_PARTY_MEMBER_STATS",
    "CMSG_GROUP_SWAP_SUB_GROUP", "CMSG_GROUP_RAID_CONVERT", "CMSG_GROUP_ASSISTANT_LEADER",
    "MSG_MINIMAP_PING", "MSG_RANDOM_ROLL", "MSG_RAID_TARGET_UPDATE", "MSG_RAID_READY_CHECK",
    "CMSG_QUESTGIVER_STATUS_QUERY", "CMSG_QUESTGIVER_HELLO", "CMSG_QUESTGIVER_QUERY_QUEST",
    "CMSG_QUESTGIVER_ACCEPT_QUEST", "CMSG_QUESTGIVER_COMPLETE_QUEST",
    "CMSG_QUESTGIVER_REQUEST_REWARD", "CMSG_QUESTGIVER_CHOOSE_REWARD",
    "MSG_AUCTION_HELLO", "CMSG_AUCTION_SELL_ITEM", "CMSG_AUCTION_REMOVE_ITEM",
    "CMSG_AUCTION_LIST_OWNER_ITEMS", "CMSG_AUCTION_PLACE_BID", "CMSG_AUCTION_LIST_BIDDER_ITEMS",
    "CMSG_USE_ITEM", "CMSG_OPEN_ITEM", "CMSG_AUTOEQUIP_ITEM", "CMSG_AUTOSTORE_BAG_ITEM",
    "CMSG_SWAP_ITEM", "CMSG_SWAP_INV_ITEM", "CMSG_SPLIT_ITEM", "CMSG_DESTROYITEM",
    "CMSG_CAST_SPELL", "CMSG_SET_AMMO",
    "CMSG_AUTOSTORE_LOOT_ITEM", "CMSG_LOOT_MONEY", "CMSG_LOOT_RELEASE", "CMSG_LOOT_MASTER_GIVE",
    "CMSG_BATTLEMASTER_HELLO", "CMSG_BATTLEMASTER_JOIN", "CMSG_BATTLEFIELD_LIST",
    "CMSG_BATTLEFIELD_STATUS", "CMSG_BATTLEFIELD_PORT", "CMSG_LEAVE_BATTLEFIELD",
    "MSG_PVP_LOG_DATA", "MSG_BATTLEGROUND_PLAYER_POSITIONS",
    "CMSG_AREA_SPIRIT_HEALER_QUERY", "CMSG_AREA_SPIRIT_HEALER_QUEUE",
    "CMSG_GMTICKET_SYSTEMSTATUS", "CMSG_GMTICKET_GETTICKET", "CMSG_GMTICKET_DELETETICKET",
    "CMSG_GMTICKET_CREATE", "CMSG_GMTICKET_UPDATETEXT", "CMSG_GMSURVEY_SUBMIT",
    "CMSG_QUEST_QUERY", "CMSG_QUESTLOG_SWAP_QUEST", "CMSG_QUESTLOG_REMOVE_QUEST",
    "CMSG_QUEST_CONFIRM_ACCEPT", "CMSG_PUSHQUESTTOPARTY", "CMSG_QUESTGIVER_CANCEL",
    "CMSG_QUESTGIVER_QUEST_AUTOLAUNCH",
    "CMSG_GAMEOBJ_USE", "CMSG_GAMEOBJECT_QUERY",
    # The empty-bodied opcodes: every one reaches a reference handler whose `WorldPacket&`
    # parameter is commented out, so `wire::empty_body_packet` answers them by number alone.
    "CMSG_TUTORIAL_CLEAR", "CMSG_TUTORIAL_RESET", "CMSG_CANCEL_GROWTH_AURA", "CMSG_SELF_RES",
    "CMSG_CANCEL_AUTO_REPEAT_SPELL", "CMSG_MOUNTSPECIAL_ANIM", "CMSG_TOGGLE_HELM",
    "CMSG_TOGGLE_CLOAK", "CMSG_NEXT_CINEMATIC_CAMERA", "CMSG_COMPLETE_CINEMATIC",
    "CMSG_REQUEST_PET_INFO", "CMSG_REQUEST_RAID_INFO", "CMSG_RESET_INSTANCES",
    "CMSG_PLAYED_TIME", "MSG_MOVE_WORLDPORT_ACK",
    "CMSG_MEETINGSTONE_LEAVE", "CMSG_MEETINGSTONE_INFO",
    # …and the single-scalar ones, read by `wire::single_u32_packet` / `_guid_packet` /
    # `_u8_packet`, grouped by the WIDTH of the one field each carries.
    "CMSG_AREATRIGGER", "CMSG_TUTORIAL_FLAG", "CMSG_STANDSTATECHANGE", "CMSG_EMOTE",
    "CMSG_CANCEL_CAST", "CMSG_SETSHEATHED", "CMSG_ZONEUPDATE", "CMSG_UNLEARN_SKILL",
    "CMSG_REQUEST_ACCOUNT_DATA", "CMSG_INSPECT", "CMSG_SET_SELECTION", "CMSG_CHAT_IGNORED",
    "CMSG_MEETINGSTONE_JOIN", "MSG_INSPECT_HONOR_STATS", "CMSG_FAR_SIGHT",
    "CMSG_SET_ACTIONBAR_TOGGLES", "CMSG_LEARN_TALENT",
    # …and the last of the fixed-layout in-world opcodes.
    "CMSG_PLAYER_LOGOUT", "CMSG_REPOP_REQUEST", "CMSG_SET_ACTIVE_MOVER",
    "CMSG_SUMMON_RESPONSE", "MSG_MOVE_TELEPORT_ACK", "CMSG_READ_ITEM", "CMSG_WRAP_ITEM",
    "CMSG_AUTOEQUIP_ITEM_SLOT", "CMSG_SET_ACTION_BUTTON", "CMSG_STABLE_SWAP_PET",
    "CMSG_MOVE_TIME_SKIPPED", "CMSG_ITEM_QUERY_SINGLE", "CMSG_ITEM_NAME_QUERY",
    "CMSG_CREATURE_QUERY", "CMSG_WHOIS", "CMSG_WORLD_TELEPORT",
    # …and the character-select loop, which now reads through `wire::read_client_message`
    # like the in-world one.
    "CMSG_PING", "CMSG_CHAR_ENUM", "CMSG_CHAR_CREATE", "CMSG_CHAR_DELETE",
    "CMSG_CHAR_RENAME", "CMSG_PLAYER_LOGIN",
    "CMSG_BUG", "CMSG_PET_CAST_SPELL", "CMSG_WARDEN_DATA", "CMSG_MESSAGECHAT",
    # …and the two whose trailing flag byte the dependency decoded with a panicking `read_bool_u8`.
    "CMSG_TOGGLE_PVP", "CMSG_PET_SPELL_AUTOCAST", "CMSG_LOOT",
}

# The inbound opcodes `wire` claims by NUMBER, resolved back to their `Opcodes.h` names — the
# movement family and every module-level opcode constant in `crates/wire/src/lib.rs`. They are as
# finished as anything in `FULLY_WIRE`; they are simply dispatched on the number rather than on a
# name, so a name scan cannot see them.
WIRE_BY_NUMBER = {
    _inbound_name[n] for n in _wire_claimed_numbers() if n in _inbound_name
}

def status_for(base, direction):
    if direction == "inbound":
        if base in FULLY_WIRE or base in WIRE_BY_NUMBER:
            return "wire"
        # a family named in the hand-written reader but not yet answered by it
        return "native" if base in WIRE_SRC else "legacy"
    # A LIVE typed construction outranks a finished builder. `wire::server` building the layout
    # is necessary and not sufficient: until the typed construction is deleted the dependency
    # still serializes those sends, and asking "does a builder exist?" first marked the packet
    # done on the strength of the half that was written. `SMSG_UPDATE_OBJECT` read `wire` with
    # forty-nine typed constructions live in `world-core`; `SMSG_MESSAGECHAT` read `wire` with
    # thirteen. Delete the old implementation, or the row stays `legacy`.
    if base in _typed:
        return "legacy"
    if base in WIRE_OUTBOUND:
        return "wire"
    # Hand-rolled into a byte buffer outside `wire::server`: the dependency does not own the body,
    # so it is not `legacy`, but it is not finished either — no golden byte test, and `outbound.py`
    # never compares it, because that scan reads only `legacy` rows.
    if base in HANDROLLED_SRC:
        return "handrolled"
    # anything else here was found as a TYPED struct construction, so by definition the
    # dependency still serializes it
    return "legacy"

rows = []
def add(name, direction):
    base = re.sub(r"_(Client|Server)$", "", name)
    rows.append((
        "0x{:04X}".format(numbers[base]) if base in numbers else "?",
        direction,
        owner.get(base) or wc_owner.get(base)
        or ("cpp::" + handler_for(base).split("/")[-1].split("::")[0].replace(".cpp", "")
            if handler_for(base) else "unassigned"),
        base,
        handler_for(base),
        status_for(base, direction),
    ))

# the opcodes `wire` answers before typed dispatch never appear as a `ClientOpcodeMessage::`
# arm, so they have to be named explicitly or the ledger silently omits the work already done
for n in sorted(set(inbound) | FULLY_WIRE):
    add(n, "inbound")
for n in sorted(set(outbound) | WIRE_OUTBOUND | set(HANDROLLED_SRC)):
    add(n, "outbound")

rows.sort(key=lambda r: (r[2], r[0]))

out = ROOT / "docs/porting/WIRE_MIGRATION.tsv"
with out.open("w") as fh:
    fh.write("opcode\tdirection\tfamily\tsymbol\tcpp_handler\tstatus\n")
    for r in rows:
        fh.write("\t".join(r) + "\n")

print("wrote {} rows ({} inbound, {} outbound)".format(len(rows), len(inbound), len(outbound)))
fams = collections.Counter(r[2] for r in rows)
print("\ntop families:")
for fam, n in fams.most_common(18):
    print("  {:22} {}".format(fam, n))
print("\nunnumbered rows: {}".format(sum(1 for r in rows if r[0] == "?")))
if _unused_modules:
    print("wire::server modules with no caller outside the crate (layouts only, not migrated):")
    print("  " + ", ".join(_unused_modules))
if _unused_builders:
    print("wire::server BUILDERS with no caller outside the crate (written, not wired up):")
    print("  " + ", ".join(_unused_builders))
print("\nstatus:")
for st, n in collections.Counter(r[5] for r in rows).most_common():
    print("  {:8} {}".format(st, n))
