# MaNGOS RS — Player Portal

The player-facing web portal for the MaNGOS RS server. Handles account registration,
authentication (vanilla SRP6), password management, and real-time server-status monitoring.

It is a member of the OMaNGOS workspace (`bin/portal`) and talks to the **same PostgreSQL database**
the realm and world servers use.

## Stack

- **[Leptos](https://github.com/leptos-rs/leptos) 0.8** — full-stack Rust (SSR + WASM islands)
- **[Axum](https://github.com/tokio-rs/axum) 0.8** — HTTP server
- **PostgreSQL** via [sqlx](https://github.com/launchbadge/sqlx) — reads `realm.account` / `realm.list`,
  owns its own `portal` schema (sessions + the registration switch)
- **`auth`** (workspace crate) — shared SRP6, so credentials the portal writes are byte-compatible
  with what realmd authenticates (salt/verifier as little-endian `bytea`)
- **Tailwind CSS v4 + SCSS**, **[singlestage](https://github.com/singlestage/singlestage)** UI components

## Prerequisites

- The workspace toolchain (`rust-toolchain.toml`: Rust 1.96.0 with the `wasm32-unknown-unknown` target)
- [cargo-leptos](https://github.com/leptos-rs/cargo-leptos): `cargo install cargo-leptos --locked`
- A reachable OMaNGOS PostgreSQL database. Apply the realm migrations first (run `realmd` once, or
  `dbtool`) so `realm.*` and `portal.settings` exist.

## Development

Run from `bin/portal/`:

```bash
# Dev server with hot-reload at 127.0.0.1:3000
DATABASE_URL=postgres://mangos:mangos@127.0.0.1:5432/mangos cargo leptos watch
```

### Environment variables

| Variable                     | Default                                          | Description                                          |
|------------------------------|--------------------------------------------------|------------------------------------------------------|
| `DATABASE_URL`               | `postgres://mangos:mangos@127.0.0.1:5432/mangos` | Postgres connection string                           |
| `PORTAL_SITE_NAME`           | `MaNGOS RS`                                       | Brand name in the title and card headings            |
| `PORTAL_LOGO_URL`            | `/logo_small.png`                                | Logo shown above the cards                           |
| `PORTAL_ACCOUNT_SERVER`      | *(unset)*                                         | `host:port` probed in the status panel; unset = hidden |
| `PORTAL_HIRE_A_BOT`          | *(unset)*                                         | Enables the player "Hire a Bot" page + API; off (`1`/`true`/`yes`/`on` to enable) |

The `PORTAL_*` values are read once at startup, so operators can rebrand the portal without code
changes. The portal puts `portal` first on the connection `search_path`, so its session table lands in
the `portal` schema; the game tables it reads are schema-qualified (`realm.*`).

## Registration switch

New-account registration can be opened or closed at runtime — without redeploying — from the realmd
control plane:

```bash
mangos-admin portal registration open|close|status
```

This flips `portal.settings.registration_open`, which the portal reads to gate the signup form and
reject registrations when closed.

## Downloads

The home page's **Downloads** card lists the files a realm offers its players — game clients, addon
packs, tools, patches. They live in `portal.download` and, like the registration switch, are written
only through the realmd control plane; the portal reads them.

```bash
# Attach a file to a realm (id or name)
mangos-admin download add --realm Karazhan \
    --label "Windows Client" --url https://example.com/client-win.zip \
    --kind client --platform windows --note "1.12.1"

# Omit --realm for a file every realm shares (its own section on the card)
mangos-admin download add --label "Addon Pack" --url https://example.com/addons.zip --kind addons

mangos-admin download list [--realm <id|name> | --site]
mangos-admin download edit <id> [--label ...] [--url ...] [--kind ...] [--platform ...]
mangos-admin download rm <id>
mangos-admin download move <id> up|down
```

In the interactive console, `download` opens an editor for the targeted realm and `download site`
for the shared set (↑/↓ to move, `a` add, Enter edit, `d` delete, `K`/`J` reorder). Typing the
flag form there works too, and quote a value containing a space exactly as you would in a shell —
`download add --label "Windows Client" ...` — since the console does its own quote-aware splitting.

| Field      | Values                                    | What it does                                        |
|------------|-------------------------------------------|-----------------------------------------------------|
| `label`    | free text                                 | The link text                                        |
| `url`      | `http://` or `https://` only              | Where the file lives (off-site; the portal only links to it) |
| `kind`     | `client`, `addons`, `tools`, `patch`      | Which section it appears under                       |
| `platform` | `any`, `windows`, `macos`, `linux`        | Which icon the row gets (`any` = platform-neutral)   |
| `note`     | free text                                 | A short badge beside the label, e.g. "experimental"  |

Order is the operator's: `move` (or `K`/`J` in the console) rewrites a whole scope's order in one
call. The card omits a heading whenever it would carry no information — a realm shipping only clients
gets no kind headings, and a card holding nothing but shared files does not label them — and does not
render at all when nothing is configured. A realm's files always carry the realm's name, so a list
configured for one of several realms cannot read as applying to all of them.

Non-`http(s)` URLs are refused on write and dropped on read: these are rendered into an `href`, where
a `javascript:` URL would execute regardless of escaping.

Deleting a realm deletes its downloads; the site-wide ones are unaffected.

## Production build

```bash
cargo leptos build --release
```

Output: the `portal` server binary and the hashed assets under `target/site/`.

## Docker

```bash
docker compose up   # builds the app image; point DATABASE_URL at the host Postgres
```

The image no longer bundles a database — it connects to the OMaNGOS Postgres
(`host.docker.internal:5432` by default; see `docker-compose.yml`).

## Deployment

Copy the `portal` binary and `target/site/` to the host, then set and run:

```sh
export LEPTOS_OUTPUT_NAME="portal"
export LEPTOS_SITE_ROOT="site"
export LEPTOS_SITE_PKG_DIR="pkg"
export LEPTOS_SITE_ADDR="127.0.0.1:3000"
export LEPTOS_RELOAD_PORT="3001"
export DATABASE_URL="postgres://mangos:mangos@127.0.0.1:5432/mangos"
```
