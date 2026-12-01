"""Cross-check the generated `CastFailure` table against the dependency's own enum.

Two independent transcriptions of the same 1.12 table. Any disagreement is a bug in one of them
and has to be resolved by reading the header, not by trusting either.
"""
import pathlib
import re

GTKER = pathlib.Path(
    "/home/cg/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/"
    "wow_world_base-0.3.0/src/inner/vanilla/cast_failure_reason.rs"
)
text = GTKER.read_text()

# The doc block at the top lists `NAME = 0x..;` for every variant.
gtker = {}
for m in re.finditer(r"^///\s+([A-Z0-9_]+)\s+=\s+(0x[0-9A-Fa-f]+);", text, re.M):
    gtker[m.group(1)] = int(m.group(2), 16)
assert gtker, "the dependency's doc table did not parse"

ours = {}
mine = pathlib.Path("crates/world-core/src/spells/cast_result.rs").read_text()
for m in re.finditer(r"^    pub const ([A-Z0-9_]+): Self = Self\((0x[0-9A-Fa-f]+)\);", mine, re.M):
    ours[m.group(1)] = int(m.group(2), 16)

# The names the port actually uses, mapped from the dependency's CamelCase.
def snake(camel):
    return re.sub(r"(?<!^)(?=[A-Z])", "_", camel).upper()

disagreements = []
checked = 0
for camel, value in gtker.items():
    # The dependency's doc table already uses the header's SCREAMING_SNAKE names.
    name = camel.removeprefix("SPELL_FAILED_").removeprefix("SPELL_")
    if name not in ours:
        continue
    checked += 1
    if ours[name] != value:
        disagreements.append((name, ours[name], value))

print("checked {} shared names against the dependency".format(checked))
for name, mine_value, theirs in disagreements:
    print("  DISAGREE {}: ours {:#04X}, dependency {:#04X}".format(name, mine_value, theirs))
if not disagreements:
    print("no disagreements")
