# OMangos-Pbots

Silvermoon on OMaNGOS (Rust CMaNGOS Classic port): our fork and migration workspace.

Start with [docs/MIGRATION_PLAN.md](docs/MIGRATION_PLAN.md). The live Silvermoon realm (CMaNGOS + Greenbots) is never touched by work here.

## Layout
- `omangos/`: upstream OMaNGOS, pinned (see [UPSTREAM.md](UPSTREAM.md)). Our crates go in `omangos/crates/silvermoon-*`.
- `compose.silvermoon.yaml`: the locked-down sandbox (127.0.0.1 only, auth 3725, world 8086). Never use upstream's compose file.
- `sandbox/`: dbtool and extractor Dockerfiles, and [HANDOFF.md](silvermoon/HANDOFF.md) (sandbox log).
- [PORTING_STATUS.md](PORTING_STATUS.md): one row per Silvermoon system.
- Client data, backups, classic-db and the sandbox client live beside this repo in `Smoon Rust\`, not in it.
