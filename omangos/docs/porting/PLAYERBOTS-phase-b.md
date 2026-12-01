# Playerbots Phase B — design note

**Goal (PLAYERBOTS.md Phase B):** get one static bot character into the live world as a real,
visible session, with clean despawn — *not* the in-map AI tick (that is Phase C; the `BotHost`
hook stays a no-op in B).

This note records the two architectural decisions Phase B forced, both of which the design doc
left open (the exact `BotHost` trait surface and how the host mints a session — PLAYERBOTS.md
"open questions"). Decided 2026-06-19.

## Context: how the world already logs a player in

`world-core` exposes (`crates/world-core/src/world.rs`):

- `WorldHandle::login(player: Player, session: SessionSender) -> Option<MapHandle>` — **async**,
  runs *outside* the world task. `SessionSender = mpsc::UnboundedSender<Outgoing>` is the player's
  outbound packet channel.
- `WorldHandle::logout(guid)` — drops the player from its map.

The real client path (`bin/vanilla-world::enter_world`) is:

```text
player = entities::load(pool, account_id, low_guid, rest).await   // async DB load
(session_tx, session_rx) = mpsc::unbounded_channel::<Outgoing>()
map = world.login(player, session_tx).await
run_in_world(...)   // pumps session_rx -> socket, reads inbound -> world
```

A **bot** has no socket: it logs in the same way but, instead of `run_in_world`, simply **drains
and drops `session_rx`** — the "sink session". Outbound packets the world produces for the bot are
discarded cheaply.

## Decision 1 — reuse the ported `LoginWorld` seam (not new `WorldCommand`s)

The A5 port already brought over PlayerBots' `PlayerBotLoginMgr` as `crates/playerbot/src/login/*`,
driven against the **`playerbot_world::LoginWorld`** seam, which already defines the spawn/despawn
surface:

- `perform_login(guid) -> bool` / `perform_logout(guid) -> bool` — dispatch the actual login/logout.
- `send_holder(account, guid)` / `holder_state(guid)` / `clear_holder(guid)` — the async
  `DelayQueryHolder` character pre-load.
- `query_candidates(account_prefix)` — enumerate bot characters.

PLAYERBOTS.md Phase B's literal *"feature-gated `WorldCommand::SpawnBot/DespawnBot`"* predates that
port landing; adding it now would create a **second, parallel spawn path** duplicating
`LoginWorld::perform_login/perform_logout`.

**Chosen:** `playerbot-host` *implements `LoginWorld`* natively; `perform_login` mints the sink
session and calls `WorldHandle::login`. No new `WorldCommand` variants. The doc's
`SpawnBot/DespawnBot` sketch is **superseded** by the ported seam. (A thin GM `.bot` command or
admin trigger over `perform_login` can be added later for operator ergonomics — single underlying
path.)

*Tradeoff:* we follow the ported manager rather than the doc's literal wording; in exchange we
avoid a duplicate spawn path and keep the PlayerBots manager logic (already ported + MockWorld-tested)
authoritative.

## Decision 2 — bridge the sync seam to async login via `block_on` on the manager thread

`LoginWorld::perform_login` is **sync** (`-> bool`), but `WorldHandle::login` is **async**.

**Chosen:** the bot manager runs on its **own dedicated thread** (not a tokio worker), holding a
`tokio::runtime::Handle`. `perform_login` does `handle.block_on(async { entities::load(...).await;
world.login(...).await })`. Login is infrequent and the manager thread is allowed to block, so this
is simple and preserves the ported sync seam contract (the `bool` reflects real success).

*Why not the alternatives:* fire-and-forget `tokio::spawn` would make the `bool` meaningless and
push errors out-of-band; making the seam `async fn` would diverge from the ported sync manager and
ripple through the worker. Blocking on a dedicated thread is the least-surprising fit.

**Constraint:** `block_on` panics if called from inside a tokio worker, so the manager worker
**must not** be a `tokio::spawn`ed task — it runs on a `std::thread` (or `spawn_blocking`) that owns
a runtime `Handle` cloned from the server's runtime.

## Resulting Phase-B shape

- `playerbot-host`:
  - `struct HostLoginWorld { world: WorldHandle, pool: PgPool, dbc: Arc<Dbc>, rt: runtime::Handle,
    live: Mutex<HashMap<guid, LiveBot>> }` implementing `LoginWorld`.
  - `LiveBot { map: MapHandle, sink: JoinHandle<()> }` — the sink task is
    `rt.spawn(async move { while session_rx.recv().await.is_some() {} })`.
  - `perform_login(guid)`: resolve `(account_id, low_guid)`, `rt.block_on(load + login)`, start the
    sink, record `LiveBot`. `perform_logout(guid)`: `world.logout(guid)`, drop/await the sink.
  - holder DB-load + `query_candidates` over `realm.account.kind = 'bot'` characters.
- `world-core`: the `BotHost` trait (already added in A6) stays the **Phase-C** in-map tick hook;
  it is threaded into `world::spawn` like `ScriptRegistry`, installed as a no-op in B. No
  `WorldCommand` change.
- `bin/vanilla-world`: build the `HostLoginWorld`, run the manager thread, drive one
  `perform_login` for a single static bot character (config-gated). Feature-off path unchanged.

## Verify

e2e (`bin/vanilla-world/src/e2e.rs`): spawn the bot → a real test client sees it in its
visibility set → despawn removes it cleanly. DB-gated (`#[ignore]`, needs Postgres); written even
when the sandbox DB is unreachable, run by a maintainer with the DB up.

## Out of scope (later phases)

- In-map BT tick + native `World` impl over live map state — **Phase C**.
- Encounter phase read (`instance_data`) — **D.enc / D11**.
- Factory/re-roll, DB-backed reference stores, global population policy — **E–G**.
