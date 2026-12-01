#!/bin/bash
# Phase B verification: compare every character between the Silvermoon source (sandbox MariaDB copy) and the
# migrated sandbox Postgres, keyed by character NAME (names survive the move; guids are renumbered).
# Independent of dbtool's own reconcile stage: it compares content (checksums), not just row counts.
#
# Read-only on both sides. Run inside the dbtool image on the sandbox network, e.g. from the repo root:
#   docker run --rm --network omangos-sandbox-net --entrypoint bash \
#     -e MYSQL_PWD=<mariadb root pw> -e PGPASSWORD=sandbox-only-change-me \
#     -v "%CD%\sandbox:/scripts:ro" -v "C:\Users\pogfather\Documents\Smoon Rust\migration-runs:/out" \
#     omangos-sandbox-dbtool:phase-b /scripts/verify-migration.sh
#
# Env overrides: SRC_HOST (mariadb) SRC_USER (root) SRC_DB (smoon_characters) PG_HOST (postgres) PG_USER (mangos)
#                PG_DB (mangos) OUT (/out)
# Output: $OUT/verify-source.tsv, $OUT/verify-target.tsv, $OUT/verify-diff.tsv, and a summary on stdout.
# Exit code: 0 if every character matches on every column, 1 otherwise.
set -euo pipefail

SRC_HOST=${SRC_HOST:-mariadb}; SRC_USER=${SRC_USER:-root}; SRC_DB=${SRC_DB:-smoon_characters}
PG_HOST=${PG_HOST:-postgres}; PG_USER=${PG_USER:-mangos}; PG_DB=${PG_DB:-mangos}; OUT=${OUT:-/out}
COLS="name level xp money items items_md5 equipped_md5 spells_md5 skills_md5 quests_md5 rep_md5"

# Items = everything placed in character_inventory (bags, equipment, bank), as entry:stack multisets.
# Equipped = slots 0-18 of the backpack-level container (source bag 0, target bag 255).
mariadb -h "$SRC_HOST" -u "$SRC_USER" -N -B "$SRC_DB" > "$OUT/verify-source.tsv" <<'SQL'
SET SESSION group_concat_max_len = 1048576;
SELECT c.name, c.level, c.xp, c.money,
  (SELECT COUNT(*) FROM character_inventory ci WHERE ci.guid = c.guid),
  MD5(COALESCE((SELECT GROUP_CONCAT(CONCAT(ii.itemEntry, ':', ii.count) ORDER BY ii.itemEntry, ii.count SEPARATOR ',')
     FROM character_inventory ci JOIN item_instance ii ON ii.guid = ci.item WHERE ci.guid = c.guid), '')),
  MD5(COALESCE((SELECT GROUP_CONCAT(CONCAT(ci.slot, ':', ii.itemEntry) ORDER BY ci.slot SEPARATOR ',')
     FROM character_inventory ci JOIN item_instance ii ON ii.guid = ci.item
     WHERE ci.guid = c.guid AND ci.bag = 0 AND ci.slot < 19), '')),
  MD5(COALESCE((SELECT GROUP_CONCAT(s.spell ORDER BY s.spell SEPARATOR ',') FROM character_spell s WHERE s.guid = c.guid), '')),
  MD5(COALESCE((SELECT GROUP_CONCAT(CONCAT(k.skill, ':', k.value, ':', k.max) ORDER BY k.skill SEPARATOR ',')
     FROM character_skills k WHERE k.guid = c.guid), '')),
  MD5(COALESCE((SELECT GROUP_CONCAT(CONCAT(q.quest, ':', IF(q.rewarded <> 0, 1, 0)) ORDER BY q.quest SEPARATOR ',')
     FROM character_queststatus q WHERE q.guid = c.guid), '')),
  MD5(COALESCE((SELECT GROUP_CONCAT(CONCAT(r.faction, ':', r.standing) ORDER BY r.faction SEPARATOR ',')
     FROM character_reputation r WHERE r.guid = c.guid), ''))
FROM characters c ORDER BY c.name;
SQL

psql -h "$PG_HOST" -U "$PG_USER" -d "$PG_DB" -At -F $'\t' -v ON_ERROR_STOP=1 > "$OUT/verify-target.tsv" <<'SQL'
SELECT c.name, c.level, c.xp, c.money,
  (SELECT COUNT(*) FROM vanilla.character_inventory ci WHERE ci.owner_guid = c.guid),
  md5(COALESCE((SELECT string_agg(ii.entry || ':' || ii.stack_count, ',' ORDER BY ii.entry, ii.stack_count)
     FROM vanilla.character_inventory ci JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid
     WHERE ci.owner_guid = c.guid), '')),
  md5(COALESCE((SELECT string_agg(ci.slot || ':' || ii.entry, ',' ORDER BY ci.slot)
     FROM vanilla.character_inventory ci JOIN vanilla.item_instance ii ON ii.item_guid = ci.item_guid
     WHERE ci.owner_guid = c.guid AND ci.bag = 255 AND ci.slot < 19), '')),
  md5(COALESCE((SELECT string_agg(s.spell::text, ',' ORDER BY s.spell) FROM vanilla.character_spell s
     WHERE s.character_guid = c.guid), '')),
  md5(COALESCE((SELECT string_agg(k.skill || ':' || k.value || ':' || k.max, ',' ORDER BY k.skill)
     FROM vanilla.character_skill k WHERE k.character_guid = c.guid), '')),
  md5(COALESCE((SELECT string_agg(q.quest || ':' || (CASE WHEN q.rewarded THEN 1 ELSE 0 END), ',' ORDER BY q.quest)
     FROM vanilla.character_quest q WHERE q.character_guid = c.guid), '')),
  md5(COALESCE((SELECT string_agg(r.faction || ':' || r.standing, ',' ORDER BY r.faction)
     FROM vanilla.character_reputation r WHERE r.character_guid = c.guid), ''))
FROM vanilla.character c ORDER BY c.name;
SQL

# Join on name and list every mismatching column.
awk -F'\t' -v cols="$COLS" '
  BEGIN { n = split(cols, name, " "); OFS = "\t"; print "character", "column", "source", "target" }
  FNR == NR { src[$1] = $0; next }
  {
    seen[$1] = 1
    if (!($1 in src)) { print $1, "missing_in_source", "", ""; bad++; next }
    split(src[$1], s, "\t"); split($0, t, "\t")
    for (i = 2; i <= n; i++) if (s[i] != t[i]) { print $1, name[i], s[i], t[i]; diffs[name[i]]++; badchar[$1] = 1 }
  }
  END {
    for (k in src) if (!(k in seen)) { print k, "missing_in_target", "", ""; bad++ }
    nb = 0; for (k in badchar) nb++
    printf "SUMMARY: source=%d target=%d missing=%d characters_with_diffs=%d\n", length(src), length(seen), bad, nb > "/dev/stderr"
    for (c in diffs) printf "  %s: %d character(s) differ\n", c, diffs[c] > "/dev/stderr"
    exit (bad + nb > 0)
  }' "$OUT/verify-source.tsv" "$OUT/verify-target.tsv" > "$OUT/verify-diff.tsv"
