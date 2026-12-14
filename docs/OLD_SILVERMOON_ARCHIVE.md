# Old Silvermoon (CMaNGOS) archive

Silvermoon ran on CMaNGOS Classic in `C:\Users\pogfather\Documents\Silvermoon\cmangos-deploy-master` until
Nov 30, 2026. Its world server was last up at 7:04 PM CST that day. The realm now runs on OMaNGOS from this repo.

The old folder was never a git repo. On Dec 14, 2026, everything from it that the Rust setup doesn't already have
was copied to the machine (it is too big for git). If you need something from the old server, look here first:

**`C:\Users\pogfather\Documents\Smoon Rust\backups\old-silvermoon\`** (about 930 MB)

| What | Where in the archive |
|---|---|
| Final dumps of every old database, taken Dec 14 (`characters`, `realmd`, `mangos` world, `logs`, `maintenance`) | `db\final-*-2026-12-14.sql.gz` |
| The Nov 30 dumps that the migration was run from (`characters`, `realmd`) | `nov30-dumps\` |
| Server and bot configs: `aiplayerbot.conf`, `mangosd.conf`, `realmd.conf`, `ahbot.conf`, LLM `llm_personalities_custom.txt` and `llm_character_card.txt` | `cmangos-deploy-master\config\classic\` |
| Core patches (auto-loot, auto-esc, auto-logout, char-order, dashel, deaths, dungeon-kills, honor-weekly, high-res extract) and the server Dockerfile | `cmangos-deploy-master\docker\` |
| World DB custom SQL 50 to 61 (including `silvermoon_hubs`, quest index, progression, innkeepers, ledger, Defias patrol) | `cmangos-deploy-master\storage\classic\database\custom-sql\` |
| Patch notes 1.0.0 to 1.8.28: the spec of every old Silvermoon behaviour | `cmangos-deploy-master\PATCHNOTES.md` |
| Old dashboard code, and its storage (history.sqlite, diaries, fan art, bot-ramp, rename logs) | `cmangos-deploy-master\dashboard\`, `cmangos-deploy-master\storage\dashboard\` |
| Old compose file, CLAUDE.md, start scripts | `cmangos-deploy-master\` |
| mangosd logs and crash files | `cmangos-deploy-master\storage\classic\mangosd\logs\` |
| Planning docs (handoff guide PDF, brain spec, phase briefs) | `docs\` |
| Ollama model file `twinmoore-gm.Modelfile` | `ollama\` |

Not archived, on purpose:

- WoW client data and extracted maps (7.8 GB). The Rust realm has its own copy in `Smoon Rust\data`.
- The playerbots fork. It lives on GitHub: `greenphlame-lab/Greenbots`, branch `silvermoon`.

## The dashboard's static files

The Rust dashboard container (`silvermoon-dashboard`) used to mount the old folder's `dashboard\static` (maps and art).
Since Dec 14 it mounts `C:\Users\pogfather\Documents\Smoon Rust\dashboard-static` instead, so it no longer
depends on the old folder. Recreate it with:

```
docker create --name silvermoon-dashboard --network silvermoon-net -p 127.0.0.1:8091:8090 --restart unless-stopped ^
  -e TZ=America/Chicago -e "PG_DSN=host=postgres port=5432 dbname=mangos user=mangos password=<pg password>" ^
  -e HISTORY_DB=/data/history.sqlite -e DIARY_DIR=/data/diaries -e WORLD_GRPC=vanilla:50052 -e PYTHONUNBUFFERED=1 ^
  -v "C:\Users\pogfather\Documents\Smoon Rust\dashboard-data:/data" ^
  -v "C:\Users\pogfather\Documents\Smoon Rust\dashboard-static:/app/static:ro" ^
  silvermoon-dashboard:dev python app.py
```

A few one-off dashboard scripts (`extract_art.py`, `extract_credits_art.py`, `questtrack.py`) still name old paths
in their headers. Point them at the archive or at `dashboard-static` if you ever run them again.

## Restoring an old database

The dumps are plain `mariadb-dump --databases` output. Load one into any MariaDB 11 with
`gunzip -c final-characters-2026-12-14.sql.gz | mariadb -uroot -p`. Never load one into the Rust Postgres. Use
`dbtool` (see `silvermoon/HANDOFF.md`) to carry data across.
