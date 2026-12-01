# Server inspection: `omangos-mcp` and `bot-inspector`

The world server exposes a **read-only** gRPC inspection service (`WorldInspectService`) for
inspecting the whole server, its worlds/entities, and player-bot "brains" at runtime. Two clients
ship with the repo:

- **`omangos-mcp`** — an MCP server so an LLM (e.g. Claude Code) can query the inspection surface as
  tools while you develop.
- **`bot-inspector`** — a minimal egui app that renders one bot's brain live.
- **`nav-viewer --live`** — the 3D navmesh viewer with a live overlay of the bots' spatial intent
  (§4).

The service is the single source of truth; both clients are thin gRPC consumers, so anything you can
do from the MCP you can also do from the egui tool (and vice-versa).

> **Trust boundary:** the inspection service is loopback-only (`127.0.0.1:50052`) and
> **unauthenticated** — it shares the admin gRPC plane. Keep it on a dev box; do not expose `:50052`.

## 1. Enable it on the world server

The `inspect` cargo feature is **on by default**, so a normal build already compiles the service in.
At runtime it is further gated by config:

```toml
# world.toml
[inspect]
enabled = true   # default; set false to disable the service without recompiling
```

Build a lean server with **no** inspection surface at all:

```sh
cargo run -p vanilla-world --no-default-features -- --config world.toml
```

Start the server normally and it listens on `127.0.0.1:50052` (same port as the admin plane).

### Bot brains need `bot-debug` (default OFF)

Everything that captures what a bot *thinks* — the per-tick decision trace, the movement-arbiter log,
the why line, the SPATIAL overlay lease, BT_TRACE and utility-score capture, traced-bot debug chat —
is compiled only with the **`bot-debug`** cargo feature, which is **off by default**. A plain
`cargo build -p vanilla-world` (and the production image) compiles none of it, so production bots pay
nothing per tick for debug capture. The trade-off: a production server's bot brains cannot be
inspected.

A dev server opts in — `just world` already does:

```sh
cargo run --release -p vanilla-world --features bot-debug -- --config world.toml
```

What a build **without** `bot-debug` still serves, and what it answers instead:

| Surface | Without `bot-debug` |
| --- | --- |
| `ListMaps`, `GetMapDetail`, `InspectEntity`, `EntitiesNear` (and their MCP tools) | unchanged — map census (bot counts included), entity views |
| `ListBots`, `InspectBotBrain`, `WatchBotBrain` | gRPC `FAILED_PRECONDITION`, message starting `built without bot-debug` |
| `omangos-mcp` `list_bots` / `inspect_bot_brain` / `capture_bot_brain` | a tool error saying the server was built without bot-debug |
| `bot-inspector` | "Bot brains are not available" in place of the bot list, with the server's message |
| `nav-viewer --live` | status line `server built without bot-debug — no live bot overlay` |
| in-game `why` and `debug bt` whispers | `debug info not available on this server (built without bot-debug)` |

The clients need no feature of their own: they detect the status with
`admin_proto::is_bot_debug_unavailable`.

## 2. `omangos-mcp` — drive inspection from an LLM

Build it, then register it with Claude Code. It speaks MCP over **stdio** and dials the world server
over gRPC.

```sh
cargo build -p omangos-mcp                       # produces target/debug/omangos-mcp

# Register with Claude Code (point it at the built binary):
claude mcp add omangos -- /abs/path/to/target/debug/omangos-mcp

# Override the world-server endpoint (default http://127.0.0.1:50052):
claude mcp add omangos --env OMANGOS_INSPECT_ENDPOINT=http://127.0.0.1:50052 \
  -- /abs/path/to/target/debug/omangos-mcp
```

The endpoint is read from the `OMANGOS_INSPECT_ENDPOINT` env var or the `--endpoint` flag.

### Tools

| Tool | What it returns |
| --- | --- |
| `list_maps` | Every live map + its entity census and tick health. |
| `get_map_detail {map_id, instance_id}` | Entity counts by kind, tick p50/p99/max, command-queue depth. |
| `inspect_entity {guid}` | Full state of one entity: vitals, position, auras, threat, current cast. |
| `entities_near {guid, radius}` | Spatial query — what is around a unit. |
| `list_bots` | Every player-bot with map, class, role, current FSM state and its **why line**. |
| `inspect_bot_brain {guid, sections}` | One bot's brain at the requested detail (see mask below), with its why line. With `BT_TRACE` it briefly subscribes so the reply carries a freshly traced tick's decision trace + arbiter log. |
| `capture_bot_brain {guid, duration_ms, sections}` | Opens the live stream, collects a window of frames, returns the sequence — "watch it think". |

### The `sections` detail mask

`inspect_bot_brain` / `capture_bot_brain` take a `sections` bitmask. Add the bits you want:

| Bit | Value | Section |
| --- | --- | --- |
| FSM | 1 | macro-FSM state + world sub-state |
| BDI | 2 | beliefs / active desire / intention |
| GOAP | 4 | current plan step + length |
| BLACKBOARD | 8 | the ~100-key decision blackboard (string map) |
| BT_TRACE | 16 | live behavior-tree active path, diagnostic lines, the **decision trace** and the **movement arbiter log** |
| THREAT | 32 | per-target threat table |
| ENCOUNTER | 64 | boss-encounter FSM phase |
| GROUP | 128 | group/raid coordination state |
| VITALS | 256 | health/power/position |
| SPATIAL | 2048 | spatial overlay view: targets, paths, leash, formation slot, hostiles (see §4) |

Presets: **CORE = 257** (`FSM | VITALS`, the cheap default for streaming), **ALL = 2559** (511 plus
SPATIAL). The MCP passes SPATIAL through to the server but does not render the section yet; it is
consumed by `nav-viewer --live` (§4).
Requesting `BT_TRACE` turns on per-bot trace capture for the duration of the subscription only — it
is near-free when nobody is watching, and compiled out entirely without `bot-debug` (§1).

### Seeing why a bot did what it did

Every brain frame and every `list_bots` row carries a **why line** (`bot-debug` builds, §1) — one
plain sentence, current for every bot whether or not it is traced:

> `Following Mira (12y) — DPS gate shut on Defias Thug; holding behind the tank (Tankbot)`

It is gathered each tick from cheap facts (FSM / sub-state, master and target, the dungeon
coordinator's hold on the target, the pull phase, the movement the bot is committed to, which branch
of the engagement policy picked its target) and, for a traced bot, adds the winning leaf and the
first gate that refused (`via Follow: formation slot (Near, leader 4y); Loot refused: no corpse in
15y`). In game, whisper the bot **`why`** and it replies with the same line (on a server built
without `bot-debug` it replies that the debug info is not available).

With `BT_TRACE` on, `bt_trace` additionally carries, for the last traced tick:

- **`decisions`** — every behaviour-tree node the tick visited, in visit order (`depth` nests them):
  composites, gates, conditions and leaves, each with its `result` (success / failure / running), the
  `reason` it stated (`"no corpse in 15y"`, `"threat gate shut on 0x…"`, `"refused cast: Shoot Gun
  on 0x… (server refused it) — retrying"`, `"no flee trigger (hp 80%, in dungeon …)"`) and `on_path`
  for the winning path. The roots are the engagement policy's decision, then each tree the tick ran
  (primary, encounter overlay, maintenance). `traced_at_ms` stamps the tick; `decisions_truncated`
  flags a tick that visited more than 1024 nodes.
- **`arbiter`** — the movement arbiter's log: every movement request offered that tick, its class,
  goal and the node that asked (`source`), and its `outcome` — `applied`, `already in effect`, `held
  by commitment` (detail: which goal holds and for how long), `outranked` (detail: by which class) or
  `superseded` (a later request of the same class won). `won` flags the winner.

A leaf states its reason with `ctx.why(format_args!(..))` / `ctx.fail_why(..)` (formatted only while
traced); a leaf that only narrates through `ctx.monitor(..)` gets that line as its reason.

Example asks to the LLM: *"List the bots, then show me bot &lt;guid&gt;'s brain with FSM, BDI, GOAP and
BT_TRACE (sections 23)."* — *"Capture 3 seconds of bot &lt;guid&gt;'s core brain and tell me why it
stopped healing."*

## 3. `bot-inspector` — live egui view

```sh
cargo run -p bot-inspector            # default endpoint http://127.0.0.1:50052
cargo run -p bot-inspector -- --endpoint http://127.0.0.1:50052
```

Filter the list with the **search box** (matches bot name), then pick a bot; it opens the
`WatchBotBrain` stream and renders the FSM, BDI intention, GOAP step, current target, active BT leaf
and vitals, updating every tick. **BT trace streams on by default** (rendered as an indented tree)
since it turns over too fast to enable by hand; toggles add the other heavier sections (BLACKBOARD,
THREAT).

**Timeline scrubber.** Each bot's frames are kept in an in-memory ring (reset when you switch bots),
so you can **pause and step back a few seconds** to read behaviour that streamed past. Use the
Pause/Resume button, the ◀ ▶ step buttons, or the position slider — or the keyboard: **Space**
toggles pause, **←/→** step a frame. While paused the header shows how far behind live you are
(`PAUSED −2.3s`); frames keep buffering, so Resume snaps back to the newest.

**Event track.** A colour-coded strip under the scrubber marks every state change (FSM, combat
enter/exit, death, active-leaf, intention, target). Click it to seek to the nearest frame, or use
**⏮ prev / next ⏭ event** to jump between changes.

**Break when…** Conditional auto-pause: the live view freezes the instant a condition fires (death,
enter/leave combat, `FSM becomes`, `HP below %`, active-leaf substring, intention/target change), so
you can leave it running and catch the moment without watching. A banner shows what broke.

**Blackboard diff.** While the BLACKBOARD section is on, keys whose value changed (or are newly
present) since the previous frame are highlighted amber with a `Δ` — churn is obvious as you scrub.

**Why line.** The bot list shows each bot's why line under its name, and the brain view leads with
it — the one sentence to read first.

**Decision trace.** With BT trace on, the **Decision trace** section renders the frame under the
scrubber as a collapsible tree: the winning path green and expanded, gates that refused with a reason
amber, silent failures dimmed; "path + reasons" hides the silent branches. Below it, **Movement
arbiter** lists every movement request of that tick, which node asked, and why it won or lost. Both
follow the timeline — pause and step back to read the tick where the bot went wrong.

**Decision rationale.** The BDI and GOAP sections show the *losing* options, not just the winner:
**Desire scores** lists every candidate desire and its score (chosen one flagged), and **Plan** shows
the full ordered GOAP plan with the active step highlighted. The BT-trace section shows
`UtilitySelector` child scores when any are on the active path. (These also flow through the MCP — the
`candidates`, `steps`, and `utility_scores` fields on `inspect_bot_brain`.)

### Driving the inspector from an LLM during development (egui_mcp)

`bot-inspector` is built with `eframe`'s `inspection` feature, so the generic
[`egui_mcp`](https://github.com/rerun-io/kittest_inspector) tool can see and drive the window —
useful for having an agent reproduce a UI bug or verify a change to the inspector itself. This is a
**development aid for the inspector's own UI**, not a way to read bot data (use `omangos-mcp` for
that — it returns structured brain state, not screenshots).

```sh
cargo install --git https://github.com/rerun-io/kittest_inspector egui_mcp
claude mcp add egui egui-mcp
EGUI_INSPECTION=1 cargo run -p bot-inspector   # app then listens for egui_mcp on :5719
```

## 4. `nav-viewer --live` — the 3D bot overlay

`nav-viewer` (the offline navmesh inspector) has a live mode that polls the inspection service and
draws what the picked bots are *trying to do in space* on top of the navmesh (design D32):

```sh
# Server built with bot-debug (`just world`) and [inspect].enabled = true; nav artifacts from the
# main checkout's data/nav.
cargo run -p nav-viewer --release -- --live                       # 127.0.0.1:50052
cargo run -p nav-viewer --release -- --live 127.0.0.1:50052 --nav-dir data/nav --poll-ms 500 --adt-radius 1
```

No map argument is needed: pick bots in the **Live bots** panel — ☑ adds a bot to the overlay, ◉
follows it. Following loads the navmesh of the bot's map (the live map name is matched
case-insensitively against `<nav-dir>/rnav/<Map>`; an instance loads whole, a continent loads an
`--adt-radius` window that re-centres when the bot walks off it) and keeps the camera on it — scroll
zooms the follow distance; untick *camera follows* to fly freely again. *All bots on this map*
overlays every bot on the loaded map (capped at 64). Every poll is one unary `InspectBotBrain` per
watched bot asking for `FSM | VITALS | SPATIAL`.

What is drawn (the **Legend** section in the panel names each colour):

| Layer | Meaning |
| --- | --- |
| white dot + yellow tick | the bot and its facing |
| red line | current attack target |
| green line | master |
| magenta line | group focus (the coordinator's main-assist target) |
| orange line, **R** | pull target; the pull's return spot and phase |
| cyan **G** | the movement arbiter's winning goal (class + op), with the heel point for follow/chase |
| blue polyline | the remaining waypoints of the in-flight spline |
| purple polyline, **D** | the core travel route (one point per remaining leg) and its destination |
| green rings | the combat leash around the master (`max_combat_range`) and the half-leash return radius; thicker while returning |
| light-green **slot** | the formation slot the bot is following into |
| pink **flee** | the committed flee destination (only while a Flee-class goal is winning) |
| teal **hold** | the coordinator's hold-behind-the-tank spot |
| small red dots | nearby hostiles (40 y, nearest 24) with the bot's threat; a red ring = it targets the bot |

**Capture lease.** The spatial view needs live map reads, so the server captures it during the bot's
tick — but only while someone asks: each SPATIAL request renews a 25-tick lease. The first answer
after a pause says *capturing…* (`captured = false`); the next tick fills it in. Nothing is paid for
bots nobody is looking at.

**Fixtures and the headless check.** *Save fixture* writes the drawn snapshots to `--record`
(default `nav-viewer-fixture.pb`, length-delimited `BotBrainSnapshot` frames). Render one overlay
frame from a fixture without a server, window or GPU — it fails if nothing draws:

```sh
cargo run -p nav-viewer -- --headless --fixture tools/nav-viewer/fixtures/live-overlay.pb
```
