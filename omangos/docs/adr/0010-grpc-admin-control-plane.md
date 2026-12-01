# ADR 0010 — gRPC admin control plane

- Status: accepted
- Date: 2026-06-19

## Context

The servers are headless daemons (AGENTS.md non-negotiable: no in-process console, stdin unread,
all runtime control out-of-band). CMaNGOS reaches account and server administration through the
in-process console, `RA` (remote-access socket), and `SOAP` — all of which MAPPING.md retires as
"omitted entirely; future REST/gRPC admin API replaces it." ADR 0006 lists the "REST/gRPC admin
surface" as deferred-by-design, and ADR 0007 / `docs/design/plugins.md` already assume a gRPC
control plane for the plugin lifecycle.

`game/Accounts` (`AccountMgr`) is where this first bites. Its **auth-read** half
(`CheckPassword`/`GetSecurity`/`GetId`/character counts) is already covered by realmd's SRP6 login
path and the world server's `load_account`. Its **mutation** half
(`CreateAccount`/`DeleteAccount`/`ChangePassword`/`SetGmLevel`/`SetAddon`/ban/lock) is a
**server-maintainer** operation, not an in-game GM command in this port — in CMaNGOS those
`.account` entries are `SEC_CONSOLE`/`SEC_ADMINISTRATOR` and run from the console/RA, which we do
not have. They belong to the admin control plane.

**Amendment, 2026-10-19 (maintainer).** Not every upstream `.account` entry is console-only:
`.account`, `.account password` and `.account lock` are `SEC_PLAYER`
(`classic/src/game/Chat/Chat.cpp:85,87,88`). They are still **not ported**, and on purpose. Account
management in this project belongs to the server maintainer, through `mangos-admin`, and players do
not manage their accounts in-game. The deep parity check (`reports/parity/DEEP_W0_upstream_delta.md`)
surfaced the gap, and this records it as a decision rather than a missing port.

## Decision

A **gRPC control plane**, served by the daemons and driven by a standalone server-maintainer
client (a future CLI/TUI). The contract lives in a shared, proto-only crate, `crates/admin-proto`
(package `mangos.admin.v1`, generated with `tonic-prost-build`), so realmd, the world server, and
the client all consume one definition without coupling to each other's internals.

**Phasing.**

- **Phase A (this ADR's implementation).** realmd serves an `AdminService`: account CRUD
  (`CreateAccount`/`DeleteAccount`/`GetAccount`/`SetPassword`/`SetGmLevel`/`SetExpansion`),
  lock/unlock, account + IP ban/unban, a read-only `ListCharacters`, and `ListRealms` (the admin
  view of `realm.list`, which feeds world-server selection). Account secrets are generated with the
  existing `auth::make_credentials` (SRP6 salt + verifier), so a gRPC-created account logs in
  through the unchanged realm protocol.
- **Phase B (follow-up).** The world server serves its own gRPC service: a programmatic GM-command
  dispatch (`RunGmCommand`) plus server-admin commands (`Announce`, `OnlineList`, `Kick`,
  `Shutdown`, `SaveAll`, `GetMotd`/`SetMotd`), and a realm-id identity tying a world server to its
  `realm.list` row. `onlinelist` lives here, not in realmd, because online players live on the world
  server. `SaveAll` fans a non-destructive per-player persist (the not-eagerly-mirrored half of
  `Player::SaveToDB`) out to every map task off the world loop; the MOTD is held in memory (seeded
  from config), sent to each player at login as `CHAT_MSG_SYSTEM` lines split on `@` (1.12.1 has no
  `SMSG_MOTD`), and replaced — in memory only — by `SetMotd`.
- The **client** (CLI/TUI) is a separate effort: connect to realmd → administer accounts / list
  world servers → connect to a selected world server → administer it.

**The control plane outlives the data plane.** The world server stops in two stages: first the game
listener and the samplers, then — only after every map task has drained and every player has been
persisted — the gRPC admin endpoint. The ordering exists so a shutdown can be *reported*: without it
the admin endpoint died alongside the listener, before the graceful work even started, so nothing
could observe that the world had actually come down.

That is what `ShutdownAndWait` is built on. It is the one server-streaming op on
`WorldAdminService` (the only other stream anywhere is the inspect service's `WatchBotBrain`): it
arms a countdown exactly as `Shutdown` does, then mirrors the story — the notices the players are
seeing, the drain, and a terminal `COMPLETE` carrying how many maps drained and how many players
were saved. `mangos-admin shutdown --wait` blocks on it and exits non-zero on anything short of a
completion, so an update script can announce a maintenance window, wait it out, and replace the
build without ever racing a still-saving server. The stream is a pure *observer* of the countdown's
progress channel, which keeps scheduling, cancelling and watching independent: a concurrent
`Shutdown{cancel}` is seen by every waiter, and a waiter hanging up never affects the shutdown.

The gRPC drain is bounded (`GRPC_DRAIN_BUDGET`), so a wedged watcher cannot hold the process open —
the same backstop shape as the drain's own per-map and persistence-flush timeouts.

**Explicit-subject principle.** Every admin RPC names its subject explicitly — account name/id,
character name. The client is a standalone binary with **no session, no "self", and no selected
target**, so anything the in-game path resolves from selection must be a wire argument. On the
realmd side this is natural; it is a hard constraint on Phase B's `RunGmCommand` (targets resolve
by character name, never session selection).

**Security posture.** The endpoint binds **loopback only** by default
(`realmd.grpc_bind = 127.0.0.1:50051`); a remote maintainer reaches it through an SSH tunnel. There
is no transport authentication yet. `grpc_bind` is configurable, and binding a non-loopback address
logs a warning — but doing so safely **requires first adding a bearer-token `tonic` interceptor
(and TLS via rustls)**. That seam is intentional and called out in the field's doc comment.

**Cross-schema reads.** realmd may *read* the world-owned `vanilla.character` for `ListCharacters`
(same Postgres database). It does not *write* world tables except the `DeleteAccount { force }`
escape hatch, which deletes the account's `vanilla.character` rows in one transaction; a plain
delete is refused while the account owns characters (`vanilla.character.account_id` is deliberately
not a foreign key, so there is no DB cascade). Full character teardown remains the world server's
responsibility.

## Consequences

- Account administration works with no GM online and no console — the headless rule holds.
- tonic/prost add the workspace's first build-time `protoc` dependency and `build.rs`.
- The endpoint is **unauthenticated** if misconfigured onto a non-loopback bind; the token/mTLS
  seam must be implemented before any such deployment.
- realmd now reads cross-schema (`vanilla.character`); the two schemas remain otherwise decoupled.
- The proto contract is versioned (`v1`); Phase B and the client extend it without breaking Phase A.
