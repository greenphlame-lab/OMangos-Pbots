# Content fixes

MariaDB-dialect SQL patches for **world content data** (creatures, loot, gameobjects, quests, …)
that classic-db gets wrong or is missing, where the correct data is **absent from both oracles**
(cmangos/classic-db *and* vmangos). Anything one of the oracles already has correctly belongs
upstream, not here — carry it through the normal import instead.

## How they run

`dbtool import` consolidates classic-db in the dev-only MariaDB (base dump → `Updates/` in order),
then applies every `*.sql` in this directory (sorted by leading number, like classic-db's own
updates) **last**, so a fix overrides head state. The result is streamed into Postgres by the value
mapper along with the rest of the content — there is no separate Postgres step. Override the
directory with `dbtool import --content-fixes <dir>`; a missing directory is simply skipped.

## Conventions

- **MariaDB dialect, self-contained, idempotent.** Prefer `UPDATE` / `DELETE`-then-`INSERT` so a
  fix can be re-applied and, crucially, **contributed back to cmangos/classic-db verbatim** — that
  is the whole point of keeping these as plain SQL rather than patching the Postgres schema.
- **One concern per file**, named `NNNN_short_slug.sql` with a monotonic leading number.
- **Header comment** stating the quest/creature/GO, what is wrong, why it is missing from *both*
  oracles (so it earns its place here), and the fix.
- Match classic-db's exact table/column names (e.g. `creature_template.LootId`,
  `creature_loot_template(entry,item,ChanceOrQuestChance,groupid,mincountOrRef,maxcount,condition_id,comments)`).

When a fix is accepted upstream, drop the file here on the next classic-db bump.
