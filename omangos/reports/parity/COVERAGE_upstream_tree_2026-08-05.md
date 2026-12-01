---
area: coverage
slice: every upstream `.cpp` vs everything this project references
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY (no findings — a measurement, not an audit)
generated: 2026-08-05
---

# Summary

The divergence backlog reached 0 open / 1024 fixed. That measures the behaviour of code **already
ported**; it says nothing about upstream code nobody has looked at. This is that second measurement.

**442 upstream `.cpp` files. 77 are referenced nowhere** — not in any report, not in `MAPPING.md` or
`UPSTREAM_SYNC.md`, and not by any `upstream:` provenance tag in `crates/`, `bin/` or `plugins/`.
**55 of those are absent by design. 22 are genuinely untracked, and none of them is a subsystem.**

There is no large unported area hiding behind the empty backlog. That is the result.

# Method, and the two false readings it produced first

Corpus: every `reports/parity/*.md`, `MAPPING.md`, `UPSTREAM_SYNC.md`, and every line containing
`upstream:` in `crates/`, `bin/`, `plugins/`. A file counts as referenced if either its filename or
its stem appears.

**Two earlier versions of this measurement were wrong, in opposite directions, and both looked
plausible.** Recorded because the next person will write the same detector:

1. `cat reports/parity/*.md` under `zsh` with `nomatch` **failed the whole command**, leaving an
   almost-empty corpus, and the script cheerfully reported **443 of 443 unreferenced** — a 100% gap.
   A result that extreme is a bug in the measurement, never a discovery.
2. Matching on the **filename only** reported 127 unreferenced including 18 boss scripts. Every one
   of those bosses is fully ported: content scripts cite the **symbol** (`boss_lucifronAI`), not the
   file. Matching stems too dropped it to 96, and adding the provenance-line text dropped it to 77.

# The 55 absent by design

| group | n | why |
|---|---|---|
| Eluna / Lua (`Eluna*`, `LuaValue`, `lmarshal`) | 10 | this port has WASM plugins instead |
| `*Hooks.cpp` | 13 | Eluna plumbing for the above |
| warden / anticheat / antispam | 9 | not ported, deliberately |
| legacy `Playerbot*AI` class files | 10 | this port has its own bot stack |
| vmap internals (`BIH`, `ModelInstance`, `VMapFactory`, `VMapManager2`, `M2Stores`) | 5 | replaced by the all-Rust nav stack (ADR 0013) |
| `example_*`, `pchdef`, `ScriptLoader`, `CreatureAIRegistry` | 7 | samples and registration glue |
| `TicketCommands.cpp` | 1 | `.ticket*` is explicitly out of scope in `gm__commands.md` |

# The 22 genuinely untracked — and why none is a gap worth a batch

Sized against the oracle. Almost all are registration stubs left behind by upstream's ScriptDevAI
refactor, or engine plumbing this port replaced architecturally:

- **~33-line registration stubs, no behaviour**: `alterac_mountains`, `dun_morogh`, `ironforge`,
  `thunder_bluff`, `world_map_scripts`, `Locales` (35), `NpcCommands` (38), `PetCommands` (45). The
  leaves these register live in `Level1/2/3.cpp`, which the GM-command arc audited in full.
- **Grid / threading plumbing the map-task model replaces**: `EntitiesMgr`, `GridStates`,
  `ObjectGridLoader`, `MapUpdater`, `FollowerReference`, `GroupReference`, `PacketLog`. This port is
  one task per map with channels, not a shared grid with reference lists (ADR 0013 / the
  `world.rs` map-task design), so these have no counterpart to diverge from.
- **AI base classes with a real surface — the only ones worth a verifier pass**: `NullCreatureAI`,
  `PossessedAI`, `pet_ai`, `mob_generic_creature`, `sc_grid_searchers`,
  `WrapperMovementGenerator`.
- **`MassMailMgr` (136 lines)** — the largest untracked file. Its only command surface, `.send mass`,
  is out of scope with the rest of the admin family.

# Superseded in part, same day: the oracle changed

Hours after this was written the behavioural oracle was switched from the Eluna fork to upstream
`cmangos/mangos-classic` (see `docs/porting/UPSTREAM_SYNC.md`). Two of the numbers above are now
historical rather than wrong:

- **23 of the 77 unreferenced files were Eluna and its `*Hooks.cpp` plumbing. Those files do not
  exist in the new oracle at all**, so the unreferenced count against a pure CMaNGOS tree is
  roughly 54, and the "absent by design" column shrinks accordingly.
- The `TicketCommands.cpp` and legacy `Playerbot*AI` rows are unaffected; both exist upstream.

The conclusion is unchanged and is in fact strengthened: **no unported subsystem is hiding behind
the empty backlog.** The re-measurement against the new tree is cheap and is left to whoever next
needs the number.

# What this does and does not license

It licenses saying the port has **no unported subsystem** — the empty backlog is not hiding one.

It does **not** license "upstream is fully covered". Two limits, stated rather than glossed:

1. Reference is not audit. A file named once in a provenance tag counts here; that is a far weaker
   claim than the behavioural sweeps, which is exactly why this is a separate report.
2. **RESOLVED the same day, and the answer was worse than feared.** The fetch happened: the fork
   showed 9 new commits (6 of them Eluna/mods/CI), which looked like "upstream has barely moved".
   Against real `cmangos/mangos-classic` the figure is **136 commits**. The fork's apparent
   freshness was an artefact of it rebasing its own mod commits on top of an old CMaNGOS base.
   Those 136 are now the campaign's queue — see `UPSTREAM_SYNC.md`.
