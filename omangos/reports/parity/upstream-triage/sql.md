# sql — upstream triage

counted: 19 of 19

## How this slice was measured

Two facts decide almost every row below, so they are stated once:

1. **The port never imports `mangos-server/sql/`.** `dbtool import` (`tools/dbtool/src/import.rs:392`
   `consolidate()`) applies exactly three things to the dev MariaDB, in order:
   `<classic-db>/Full_DB/<one dump>` → `<classic-db>/Updates/*.sql` (+ `Updates/Instances`) →
   `content-fixes/*.sql`. It never reads `sql/base/mangos.sql`, `sql/updates/mangos/*`,
   `sql/scriptdev2/*` or `sql/base/dbc/cmangos_fixes/*`. Those files reach this server only
   indirectly, when cmangos regenerates a classic-db `Full_DB` dump or lands a classic-db `Updates/`
   file.
2. **The oracle for the live DB is `../classic-db` at
   `88add820`** — base `Full_DB/ClassicDB_1_12_1_z2815.sql.gz`, updates through
   `4835_charm_cls.sql`. `Updates/4833_cls_rework.sql` bundles the *entire* core update chain
   z2830→z2836 (its `db_version` ALTERs run at lines 10/24/28/32/44), which is why six of these
   commits are already on the live DB despite `db_version.version` still reading
   `Classic DB version 1.12.1 "Melting Pot v2". For Classic core z2815.`

Consequence: for the six z2831–z2836 commits, a re-import changes nothing because classic-db already
carries them. For the eleven `sql/scriptdev2/spell.sql` commits, a re-import changes nothing because
the port does not read the `spell_scripts` table at all (see that section). For the two
`cmangos_fixes/Spell.sql` commits the live rows genuinely differ — but a re-import of *today's*
classic-db would not fix them either; they need a classic-db `Full_DB` bump or a new `content-fixes/`
file. They are listed as owed because the divergence is real and player-visible.

Connection used throughout: `psql -X -t -A "postgres://mangos:mangos@127.0.0.1:5432/mangos"`, schema
`vanilla`. Every query below was run; no INSERT/UPDATE/DELETE/DDL was issued.

## DATA — owed (a re-import changes behaviour)

| SHA | Subject | Table | Live rows affected | What a player notices |
|---|---|---|---|---|
| `95f416324` | Make s.15971 not stack | `vanilla.spell_template` | 1 row diverges (`id=15971`) | Demoralizing Roar (rank 5, 15971) is missing `SPELL_ATTR_EX_AURA_UNIQUE`. Two druids roaring the same target — or one druid re-roaring — stack the attack-power debuff instead of the second refreshing the first. |
| `447297886` | Add spell s.14108 change to fix selfapply for proc | `vanilla.spell_template` | 1 row diverges (`id=14108`) | Venomhide Poison (14108) is `Dispel=4` (Poison), and its source creature is poison-immune, so the proc cannot apply its own aura — the Venomhide Ravasaur's poison silently never lands. |

Measurements:

```
select id, attributesex, (attributesex & 2048) as bit0x800, dispel
  from vanilla.spell_template where id in (15971,14108);
-- 14108|0|0|4      <- upstream wants dispel = 0
-- 15971|0|0|0      <- upstream wants attributesex |= 0x800
```

Both attributes are live-read by the port, so the divergence is not theoretical:
- `crates/world-core/src/spells.rs:3579` `pub const SPELL_ATTR_EX_AURA_UNIQUE: u32 = 0x0000_0800;`
  and its use at `crates/world-core/src/spells.rs:3938`
  (`entry1.id == entry2.id && entry1.attributes_ex & SPELL_ATTR_EX_AURA_UNIQUE != 0`).
- `crates/world-core/src/spells.rs:554` `pub dispel: u32,`.

**Delivery vector:** neither is in `classic-db` at `88add820` — I grepped
`Updates/*.sql` + `Updates/Instances/*.sql` for `spell_template`; the only hits are
`4613_spell_coefficient.sql`, `4618_cls_vanilla.sql`, `4648_TDB-0421_…`, and `4769_core_sync.sql`
(whose `spell_template` mentions are all commented-out generator queries, lines 61–64). So
`just import` today would leave both rows unchanged. Fixing them means a classic-db `Full_DB`
regeneration at a newer core, or two one-line `content-fixes/` `UPDATE`s.

## DATA — already applied

All six of these landed via `classic-db Updates/4833_cls_rework.sql` (which carries the whole
z2830→z2836 chain) plus `4834`/`4835`.

| SHA | Subject | Evidence it is already on the live DB |
|---|---|---|
| `b080fb69b` | [z2831] wmogroupid alongside zone/area | Column exists: `select table_name,column_name from information_schema.columns where table_schema='vanilla' and table_name in ('creature_zone','gameobject_zone') and lower(column_name) like 'wmo%'` → `creature_zone\|wmogroupid`, `gameobject_zone\|wmogroupid`. Also `classic-db Updates/4833_cls_rework.sql:7-8` is the identical `ALTER`. **Data-inert:** both tables hold zero rows (`select count(*) from vanilla.creature_zone` → `0`; `gameobject_zone` → `0`) — they are core-generated caches, and the port does not read them (`grep -rn creature_zone crates/ --include='*.rs'` → no hits). |
| `3fd1087c5` | [z2832] Move travel speed to joint speed field | The ten `UPDATE … SET speed=datalong2/100, datalong2=0 WHERE datalong2>0 AND command=3` statements are verbatim `classic-db Updates/4833_cls_rework.sql:13-22`. Post-state verified on all ten tables: `select count(*) from vanilla.<t> where command=3 and datalong2>0` → `0` for `dbscripts_on_event`, `_creature_death`, `_creature_movement`, `_go_template_use`, `_go_use`, `_gossip`, `_quest_end`, `_quest_start`, `_relay`, `_spell`. The `speed` column loads normally (`dbscripts_on_quest_end` has 9 rows with `speed<>0`, `dbscripts_on_quest_start` 5), so the zero is a real post-migration state, not an unloaded column. |
| `4fa5e7726` | [z2833] effect inverse mask for spell_threat | Column exists: `information_schema.columns` shows `spell_threat\|inverseeffectmask\|bigint`; same `ALTER` at `classic-db Updates/4833_cls_rework.sql:26`. **Data-inert:** `select count(*) filter (where inverseeffectmask<>0), count(*) from vanilla.spell_threat` → `0\|111`. Upstream's own `sql/base/mangos.sql` also ships every `spell_threat` row with mask `0` (the 147-line diff is column-padding only). The port does not read this column either — its `inverse_effect_mask` (`crates/world-core/src/spells.rs:1603`) belongs to `spell_script_target`. |
| `fae655c8a` | [z2834] Add column rename from wotlk work | `quest_template.ReputationSpilloverMask` → `RewFactionFlags` is `classic-db Updates/4833_cls_rework.sql:30`. Live: `select column_name from information_schema.columns where table_schema='vanilla' and table_name='quest_template' and lower(column_name) in ('reputationspillovermask','rewfactionflags',…)` returns **only** `rewfactionflags\|smallint` — the old name is gone, and `RewMaxRepValue*`/`RewHonorableKills` (the wotlk arm of the merge-conflicted hunk) were correctly not taken. Data unchanged by a rename; `select count(*) from vanilla.quest_template where rewfactionflags<>0` → `0`. |
| `f8ce5c311` | [z2835] Refactor PetAI | `pet_autocast_spell_list` is created at `classic-db Updates/4833_cls_rework.sql:34-35` and exists live with the exact upstream shape (`creatureentry, spellid, combatcondition, targetid, comments`). **Data-inert:** `select count(*) from vanilla.pet_autocast_spell_list` → `0`; upstream's SQL only creates the table (no `INSERT`), and `grep -n pet_autocast_spell_list Updates/4833_cls_rework.sql` returns only the `DROP`/`CREATE`. |
| `101a87e2a` | [z2836] Rework CLS formulae | Both new columns exist live (`creature_template.damagemultiplierold`, `damagevarianceold`, `creature_template_classlevelstats.basedamageexp0old`). More than schema — the *data* rework landed too: `select entry,damagemultiplier,damagevariance,damagemultiplierold,damagevarianceold from vanilla.creature_template where entry in (1,2,3,6,30,36)` → `1\|1.70773\|0.4\|1\|1`, `2\|1.53696\|0.4\|1\|1`, `3\|2\|0.4\|1\|1`, `6\|0.8\|0.4\|1\|1`. Entries 1/2/3 match `Updates/4833_cls_rework.sql:336-338` exactly, and entry 6 (`0.8`) matches the *later* override at `Updates/4835_charm_cls.sql:79` — proving the checkout is applied through 4835, not just 4833. Bulk: `select count(*) from vanilla.creature_template where damagevariance=0.4::real` → `9972` of `10384`; `damagemultiplierold<>damagemultiplier` on `10331` rows. |

## DATA — inert here

All eleven touch `sql/scriptdev2/spell.sql`, which populates the `spell_scripts` table
(`Id`, `ScriptName`). Two independent reasons make them inert on this server:

**(a) The port never reads the table.** `spell_scripts` exists in the schema
(`crates/db/migrations/vanilla/0001_initial_schema.sql:2722`) and the importer fills it, but nothing
queries it: `grep -rni spell_script crates/db/src/` → **no hits**, and every `.rs` hit for
`spell_scripts` is either the module `crates/content/src/world_scripts/spell_scripts.rs` or a
`spell_scripts.cpp` provenance comment. The spell-id → script binding is a **compile-time** registry
in `crates/content/src/lib.rs` (e.g. `15_712 => world_scripts::spell_item_vmangos::LinkensBoomerang,`
at line 907). So changing the table changes nothing at runtime.

**(b) A re-import would not move the rows anyway.** `grep -ln "spell_scripts" Updates/*.sql
Updates/Instances/*.sql` in classic-db `88add820` → no file mentions it. The live 447 rows come
solely from the z2815 `Full_DB` dump.

Live state (`select id,scriptname from vanilla.spell_scripts where id in (…)`):

| SHA | Subject | Ids | Live DB | Port registry (`crates/content/src/lib.rs`) |
|---|---|---|---|---|
| `6b2f8e13e` | Implement script for linkens boomerang return | 15712 | absent | already bound: `907: 15_712 => …LinkensBoomerang` |
| `c0279d379` | Port spell_summon_water_elemental from wotlk | 17162 | absent | not bound |
| `cf284a158` | Also remove 27978 from shroud of death | 27978 | **already absent** (`select count(*) … where id=27978` → `0`), so the DELETE is a no-op here | still bound: `1013: 27_978 => …ShroudOfDeath` — a code-side removal, not a DB one |
| `719e7fe9b` | Add Greater Blessing of Light to BlessingOfLight | 25890 | absent (19977/19978/19979 present) | not bound |
| `0952fb28d` | [Hunter] Fix 'Taming the Beast' issues | 19597, 19676–19686 | all absent (1515/13535 present) | not bound |
| `91de3f826` | Rename GreaterInvisibilityMob → DetectThroughInvisibilityMob | 16380 | present under the **old** name `spell_greater_invisibility_mob` | bound as `1035: 16_380 => …GreaterInvisibilityMob` — pure rename, no behaviour |
| `20cbeb408` | Mage: Remove redundant arcane concentration impl | 11213, 12574–12577 | **all five present** as `spell_arcane_concentration` | none bound in the port, so the stale rows drive nothing |
| `5e645778b` | Warrior: intimidating shout → spell script | 5246, 19134 | absent | not bound |
| `54327c8fa` | Script more on death avenger spells | 15782 | absent | not bound |
| `c2d43df41` | Reimplement Mend Pet using spell script | 19572, 19573 | absent (the 8017–16316 rockbiter block is also absent — the live snapshot predates it) | not bound |

`select count(*) from vanilla.spell_scripts` → `447`, versus `577` id lines in upstream's current
`sql/scriptdev2/spell.sql` (which also spans the TBC/WotLK sections), confirming the live snapshot is
a materially older generation of the same file.

These eleven still matter as **code-parity signals** — they say which spell ids upstream now binds to
which script — but that belongs to the C++ slices, not to this one. Nothing here is owed to the DB.

## OUT-OF-SCOPE

| SHA | Subject | Why |
|---|---|---|
| `7ad1d8656` | Fix db build due to mistake in process | Migration scaffolding only. It repairs the `ALTER TABLE db_version CHANGE COLUMN <prev> …` chain in `sql/updates/mangos/z2832_01_mangos_dbscript_breaking_change.sql` (`required_z2832_01_mangos_spell_threat_mask` → `required_z2831_01_mangos_wmogroupgen`). The port has no `db_version` bit-column chain — `select * from vanilla.db_version` returns only `version` / `creature_ai_version` text — and classic-db `Updates/4833_cls_rework.sql:10` already carries the corrected form. Zero content rows. |

## content-fixes that may now be redundant

**None of the five conflict with, or are superseded by, any of these 19 commits.** The tables each
fix touches, extracted from the files:

| File | Tables |
|---|---|
| `0001_q2381_plundering_the_plunderers_polly_jr_loot.sql` | `creature_loot_template`, `creature_template` |
| `0002_naxx_wing_portal_return_below_frostwyrm_trigger.sql` | `spell_target_position` |
| `0003_q8183_heart_of_hakkar_ritual_visual_relay.sql` | `dbscripts_on_quest_end` |
| `0004_majordomo_ragnaros_summon_gossip_text.sql` | `broadcast_text`, `npc_text`, `npc_text_broadcast_text` |
| `0005_lady_prestor_gossip_texts.sql` | `gossip_texts` |

The 19 commits touch `spell_template`, `spell_scripts`, `spell_threat`, `creature_template`
(`DamageMultiplier`/`DamageVariance` only), `creature_template_classlevelstats`, `quest_template`,
`creature_zone`, `gameobject_zone`, `pet_autocast_spell_list` and the ten `dbscripts_*` tables. The
only two overlaps are non-collisions:

- **`0001` ↔ `101a87e2a` (z2836 CLS)** — both write `creature_template`, but `0001` sets `LootId`
  and z2836 writes `DamageMultiplier`/`DamageVariance`/the new `*OLD` columns. Disjoint columns, and
  content-fixes run *after* classic-db regardless.
- **`0003` ↔ `3fd1087c5` (z2832 dbscript speed)** — both write `dbscripts_on_quest_end`, but `0003`
  inserts a single `command = 45` (START_RELAY_SCRIPT) row with no `datalong2` and no `speed`, while
  z2832 rewrites only `command = 3` rows. The z2832 semantic break (datalong2 → speed) does **not**
  apply to `0003`'s row, so the fix is still correct under the new schema and needs no rewrite.

Two caveats worth carrying forward, neither actionable from this slice:

- If either **owed** `spell_template` fix (15971, 14108) is delivered as a `content-fixes/` file
  rather than by waiting for a classic-db bump, that new file must be retired the moment classic-db
  ships a `Full_DB` newer than the fix — the same rule `content-fixes/README.md` already states.
- Whether `0001`–`0005` are individually superseded by classic-db updates `4818`–`4835` was **not**
  checked; that is a classic-db-bump question, orthogonal to these 19 mangos-server commits, and I
  did not want to assert it without measuring each one.

## Not read

Nothing was skipped. All 19 diffs were read via `git -C <oracle> show <sha> -- sql` and every
classification above is backed by a query whose text and result are quoted.

Two things I deliberately did **not** measure, stated so they are not mistaken for cleared:

1. **Whether the z2832 `datalong2 → speed` migration actually moved any rows on this data set.** The
   post-state is unambiguous (0 rows with `command=3 AND datalong2>0`, and 0 with `command=3 AND
   speed>0` in `dbscripts_on_creature_movement`, which has 142 `command=3` rows total). I did not
   decompress the 1.12 `Full_DB` dump to prove whether those 142 rows ever carried a non-zero
   `datalong2`. It does not change the verdict — the current classic-db already contains the
   statement, so a re-import reproduces exactly today's state either way.
2. **Whether content-fixes `0001`–`0005` are superseded by classic-db updates `4818`–`4835`.** Out of
   this slice's scope, and I did not want to guess. See the caveat above.
