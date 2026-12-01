# bot-inspector

A minimal egui app that renders one server-side player-bot's brain live over the world server's
read-only `WatchBotBrain` gRPC stream (loopback `:50052`).

```sh
cargo run -p bot-inspector            # default endpoint http://127.0.0.1:50052
cargo run -p bot-inspector -- --endpoint http://127.0.0.1:50052
```

Filter the list with the search box, then pick a bot; it streams the FSM, BDI intention, GOAP step,
current target, active BT leaf and vitals each tick (BT trace on by default, as an indented tree),
with toggles for the other heavier sections (BLACKBOARD, THREAT). A timeline scrubber lets you pause
and step back a few seconds (Space = pause, ←/→ = step) to read behaviour that went by too fast.

Built with `eframe`'s `inspection` feature so [`egui_mcp`](https://github.com/rerun-io/kittest_inspector)
can drive the window during development. Full guide: [`docs/inspection.md`](../../docs/inspection.md).
