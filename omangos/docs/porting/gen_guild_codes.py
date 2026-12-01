"""Generate `crates/world-core/src/guilds/codes.rs` from the reference header.

    python3 docs/porting/gen_guild_codes.py             # from the repo root

Reads `Typecommand`, `CommandErrors` and `GuildEvents` out of `Guild.h`, and cross-checks the
shared names against `wow_world_base`'s independent transcription of the same 1.12 tables before
writing. An analysis aid, not part of the build.

The hand-written goldens live beside the output in `codes_tests.rs`, NOT in it: this file is
overwritten by every run, and a golden the generator emits cannot disagree with the generator.
"""
import pathlib
import re

REF = pathlib.Path(
    "/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game/Guilds/Guild.h"
).read_text()


def enum_rows(name):
    body = REF[REF.index("enum {}\n".format(name)) :]
    body = body[: body.index("};")]
    rows = []
    for line in body.splitlines():
        m = re.match(r"\s+([A-Z0-9_]+)\s+=\s+(0x[0-9A-Fa-f]+),?\s*(?://\s*(.*))?$", line)
        if m:
            rows.append((m.group(1), int(m.group(2), 16), (m.group(3) or "").strip()))
    return rows

COMMANDS = enum_rows("Typecommand")
ERRORS = enum_rows("CommandErrors")
EVENTS = enum_rows("GuildEvents")
assert COMMANDS and ERRORS and EVENTS

# --- cross-check the shared names against the dependency's own transcription ----------------------
GTKER = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/"
    "wow_world_base-0.3.0/src/inner/vanilla/"
)
def gtker_table(stem):
    text = (GTKER / stem).read_text()
    return {
        m.group(1): int(m.group(2), 0)
        for m in re.finditer(r"^///\s+([A-Z0-9_]+)\s+=\s+((?:0x)?[0-9A-Fa-f]+);", text, re.M)
    }

checked = 0
for stem, rows, strip in [
    ("guild_command_result.rs", ERRORS, "ERR_"),
    ("guild_event.rs", EVENTS, "GE_"),
]:
    theirs = gtker_table(stem)
    assert theirs, "{} did not parse".format(stem)
    for name, value, _ in rows:
        short = name.removeprefix(strip)
        # The dependency renames the two 0x08 aliases into one.
        if short in ("GUILD_LEADER_LEAVE", "GUILD_PERMISSIONS"):
            short = "GUILD_PERMISSIONS_OR_LEADER"
        if short not in theirs:
            continue
        checked += 1
        assert theirs[short] == value, "{}: reference {:#04X}, dependency {:#04X}".format(
            short, value, theirs[short]
        )
print("cross-checked {} shared names against the dependency".format(checked))


def emit(struct, doc, rows, strip, skip=()):
    out = [
        "/// {}".format(doc),
        "///",
        "/// upstream: classic/src/game/Guilds/Guild.h",
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]",
        "pub struct {}(u8);".format(struct),
        "",
        "impl {} {{".format(struct),
        "    /// The raw wire byte. The two command fields are `u32` on the wire; the caller widens.",
        "    #[must_use]",
        "    pub const fn get(self) -> u8 {",
        "        self.0",
        "    }",
        "",
        "    /// A code the reference's table does not name.",
        "    #[must_use]",
        "    pub const fn from_raw(value: u8) -> Self {",
        "        Self(value)",
        "    }",
        "}",
        "",
        "impl {} {{".format(struct),
    ]
    for name, value, comment in rows:
        short = name.removeprefix(strip)
        if short in skip:
            continue
        line = "    /// `{}`".format(name)
        if comment:
            # The reference's own comments name client constants; backtick them so rustdoc (and
            # clippy's doc_markdown) read them as code rather than prose.
            quoted = re.sub(r"\b([A-Z][A-Z0-9_]{3,})\b", r"`\1`", comment)
            line += " — {}".format(quoted)
        out.append(line)
        out.append("    pub const {}: Self = Self(0x{:02X});".format(short, value))
    out.append("}")
    return "\n".join(out)


header = '''//! The three guild wire codes: what a guild command was, why it failed, and what the roster event
//! log is being told.
//!
//! Newtypes over the wire word rather than closed enums, for the reason the `crates/wire` migration
//! exists — and here the reference itself makes the point twice: `ERR_GUILD_LEADER_LEAVE` and
//! `ERR_GUILD_PERMISSIONS` are the SAME number (`0x08`), and `Typecommand` has gaps at 0x02 and
//! 0x04-0x0D that the client still renders.
//!
//! Generated from `Guild.h` by `docs/porting/gen_guild_codes.py`, which cross-checks the shared
//! names against `wow_world_base`'s own transcription before writing. The hand-written goldens live
//! next door in `codes_tests.rs`, NOT here: this file is overwritten by every generator run.
//!
//! upstream: classic/src/game/Guilds/Guild.h `Typecommand` (:65-74), `CommandErrors` (:76-98),
//! `GuildEvents` (:100-116)

'''

parts = [
    header,
    emit(
        "GuildCommand",
        "Which guild command a `SMSG_GUILD_COMMAND_RESULT` is answering.",
        COMMANDS,
        "GUILD_",
    ),
    "",
    emit(
        "GuildCommandResult",
        "Why a guild command was refused (or `PLAYER_NO_MORE_IN_GUILD`, which is the success arm \\\n/// the client renders as a departure).",
        ERRORS,
        "ERR_",
        skip=("GUILD_LEADER_LEAVE",),
    ),
    "",
    emit(
        "GuildEvent",
        "What the guild roster's event feed is being told.",
        EVENTS,
        "GE_",
    ),
    "",
]
pathlib.Path("crates/world-core/src/guilds/codes.rs").parent.mkdir(parents=True, exist_ok=True)
pathlib.Path("crates/world-core/src/guilds/codes.rs").write_text("\n".join(parts))
print(
    "emitted {} commands, {} results, {} events".format(
        len(COMMANDS), len(ERRORS) - 1, len(EVENTS)
    )
)
