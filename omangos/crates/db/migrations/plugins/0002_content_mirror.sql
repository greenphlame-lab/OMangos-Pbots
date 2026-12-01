-- Content-mirror tables: where the installer writes plugin-authored content, in the dedicated
-- `plugins` schema. The world loader UNION-joins these with the matching `vanilla` tables, so
-- plugin-authored creatures/spawns/menus load alongside the faithful content.
--
-- `LIKE vanilla.<table> INCLUDING ALL` copies the exact column set, defaults, CHECK constraints
-- AND the primary-key / unique indexes (plain `INCLUDING CONSTRAINTS` omits indexes, leaving the
-- mirror without the `entry` / `guid` keys the installer's idempotent upsert relies on for
-- `ON CONFLICT`). It does NOT copy foreign keys (`LIKE` never does), so the mirror has no live
-- dependency on `vanilla`. The copy is a one-time structural snapshot: re-running `dbtool
-- import`/`schema` (which rebuilds the `vanilla` tables) leaves these `plugins` tables — and the
-- mod data in them — untouched. Plugin ids live in the host-reserved ranges (see
-- `plugins.id_cursor`), far above classic-db's, so a UNION never collides.

CREATE TABLE plugins.creature_template
    (LIKE vanilla.creature_template INCLUDING ALL);

CREATE TABLE plugins.creature
    (LIKE vanilla.creature INCLUDING ALL);

CREATE TABLE plugins.gossip_menu
    (LIKE vanilla.gossip_menu INCLUDING ALL);
