# omangos-mcp

An MCP server that exposes the world server's read-only `WorldInspectService` (loopback gRPC,
`:50052`) as tools, so an LLM can inspect maps, entities, and player-bot brains during development.

Quick start:

```sh
cargo build -p omangos-mcp
claude mcp add omangos -- /abs/path/to/target/debug/omangos-mcp
```

Endpoint: `OMANGOS_INSPECT_ENDPOINT` env var or `--endpoint` (default `http://127.0.0.1:50052`).

Full guide — tools, the `sections` detail mask, and the companion `bot-inspector` egui app — is in
[`docs/inspection.md`](../../docs/inspection.md).
