# Phase B, step 1: what upstream `dbtool migrate-players` does with Silvermoon's data

Read Dec 1, 2026 against `omangos/tools/dbtool/src/migrate.rs` and `migrate/*.rs` at the pinned 5f73e373 (4,658 lines).
Nothing was run. The tool was written for a different realm (9 human accounts, 31 characters), so several of its
policies are the opposite of what Silvermoon needs.

## How it works
Stages: scope -> pre-flight -> typed confirm -> optional `--truncate` -> evict bots holding incoming names -> accounts ->
characters -> items -> mail -> guilds -> auctions -> reconcile. Everything after pre-flight runs in **one Postgres
transaction**; reconcile re-counts both sides per character and rolls back on any unexplained delta. `--dry-run` writes
nothing and prints the plan. A markdown report (`migration-report.md`) lists every drop, rewrite and the old->new id map.

**Every id is renumbered.** Character guids come from an identity column; item, mail, guild, pet and auction ids are
minted above the target's current max. The old->new map only exists inside the run (and as markdown in the report).

## What it carries
| Source (CMaNGOS) | Target | Notes |
| --- | --- | --- |
| `realmd.account` (+ latest `account_logons`) | `realm.account` | Passwords keep working (SRP6 v/s converted BE hex -> LE bytes). Always written as `kind = 'player'`. |
| `characters` | `vanilla.character` | Level, XP, money, position, appearance, taxi mask, explored zones, honor fields, drunk, health, ammo, action bars, delete info. |
| `character_homebind` | columns on `character` | |
| `stable_slots` | `character_stable` | |
| `character_pet`, `pet_spell` | `character_pet`, `pet_spell` | |
| `character_spell`, `character_skills`, `character_action`, `character_reputation` | same-named tables | Spells missing from target content dropped (reported). |
| `character_queststatus` | `character_quest` | Quests missing from target dropped; timed-quest handling. |
| `character_aura`, `character_spell_cooldown`, `character_social`, `character_honor_cp` | same-named tables | Social entries pointing at non-migrated chars dropped. |
| `character_account_data`, `account_data` | UI data tables | Unreadable blobs skipped. |
| `character_tutorial` | `account_tutorial` | Per character -> per account (first character wins). |
| `item_instance`, `character_inventory`, gift wrappers | item tables, `character_gifts` | `bag` rewritten from container guid to container slot; enchant blob -> typed columns (random-property slots regenerated from `randomprop_id`). |
| `mail`, `mail_items`, `item_text` | `vanilla.mail` | Body inlined; >1 attachment re-sent as extra mails. |
| `guild`, `guild_member`, `guild_rank` | guild tables | Only guilds with an in-scope member; bot leaders replaced by the top surviving rank. |
| `auction` | `vanilla.auction` | Only listings owned by migrated characters; top bids on dropped auctions are mailed back. |

## Lossy (reported, not fatal)
- `power1..5` -> one `power` column (class's active pool only).
- `pet_aura` not persisted; aura `item_guid`, `periodictime0..2`, `maxduration`, `effIndexMask` dropped; auras collapsed by (spell, caster).
- `character_queststatus.itemcount1..4` dropped (target derives from bags).
- Spell cooldowns lose their item link; item `charges` slots 2-5 dropped.
- `honor_standing` is copied into `last_week_standing` (upstream stores current standing). Check this against Silvermoon's honor-weekly patch (1.6.19) before trusting PvP ranks.

## Not carried at all
- Petitions (pre-flight refuses if an in-scope character owns or signed one).
- `character_instance` (raid/dungeon binds), `character_battleground_data`, `character_stats`, `corpse`, groups, bans, GM tickets.
- **All `ai_playerbot_*` tables** (random_bots state, equip/tele caches, names).
- **All `silvermoon_*` tables.**

## Gaps for Silvermoon (each needs a change in our fork or a stage of our own)
1. **Bots are out of scope.** Scope = accounts with at least one `realmd.account_logons` row. Silvermoon's bot
   accounts never log in through realmd, so only S's account(s) would come across and ~1,850 bots would be left
   behind. The plan says bots keep their names and gear. Fix: a `--include-bots` mode that also takes accounts matching
   the bot pattern (`RNDBOT<n>`, cross-checked against `ai_playerbot_random_bots`) and writes them as
   `kind = 'bot'`. OMaNGOS picks random bots by `kind = 'bot'` **and** username prefix `rndbot` (case-insensitive,
   `[playerbots.behavior] account_prefix`), so keeping the usernames is enough for its login manager to drive them.
2. **Sandbox already has ~554 generated bots.** Migrate with `--truncate` into the sandbox, or name collisions evict
   generated bots one by one. Also stop the factory topping the pool back up (account_count / creation settings) so
   the migrated 1,850 are the population.
3. **Scale.** One transaction was sized for 31 characters; Silvermoon is 1,859 characters, 58,935 items, 229 mail,
   72 guilds, 451 auctions. Probably fine for Postgres, but the source reads go through the `mariadb` CLI one query
   per table per stage; time a dry run on the dump before relying on it.
4. **Guilds and auctions follow scope.** With bots in scope, bot guilds and bot auctions come across (Silvermoon has no
   AHBot, so its auctions are real bot listings and should be kept).
5. **Id renumbering breaks Silvermoon tables.** `silvermoon_policy`, `_auto`, `_char_order`, `_action_queue`,
   `_bot_memory`, `_guild_wish`, `_awaylog` key by character guid (some by item id). They must be translated through
   the run's id map. Fix: have migrate-players write the map as a machine-readable file (TSV per kind) next to the
   report, then a separate `silvermoon-migrate` step creates the tables in Postgres and loads them through the map.
6. **Playerbot state.** Decide per table: `ai_playerbot_random_bots` (bot event timers) can probably be regenerated;
   names and equip/tele caches are rebuilt by OMaNGOS. Nothing here is player-visible except bot identity, which (1) covers.
7. **Raid/dungeon binds and corpses** are dropped. Fine for a cut-over (players log in alive and unbound), but say so.
8. **Honor.** Verify standing/rank fields against Silvermoon's weekly honor logic (item above).

## Next steps
1. ~~Fork change for (1) and (5)~~ Done Dec 1: `migrate-players --include-bots` and `--id-map <file>` (dbtool tests and clippy pass).
2. Load `Silvermoon\backups\silvermoon-characters-2026-11-30.sql.gz` and the realmd dump into the **sandbox** MariaDB
   (never the live database), then `migrate-players --dry-run` and read the report. Needs S's go-ahead: it starts the
   sandbox DB containers and builds the dbtool image.
3. Verification script: per-character counts and checksums (items, money, skills, quests, mail), source vs target.

## Dry run results (Dec 1, 2026, Nov 30 dumps, sandbox MariaDB `smoon_characters` / `smoon_realmd`)
- Source rows: characters 1,859, item_instance 59,174, mail 246, guild 74, auction 448, realmd accounts 205.
- `--dry-run --include-bots`: 201 of 205 accounts in scope (200 RNDBOT accounts as bots, plus S's account `POG`,
  id 205, arriving with security_level 3); 1,859 of 1,859 characters. Pre-flight passed in 1.3 s.
  ContentDrift 0, Unrepresentable 0, Notes 0.
- Without `--truncate` it would evict 110: the sandbox's 100 generated `rndbot0..99` accounts (their usernames collide
  with the incoming RNDBOT accounts) and 10 generated bot characters whose names collide.
- With `--truncate`: no evictions (everything in the target is cleared first, including the throwaway SANDBOXGM).
- A dry run stops after pre-flight, so the write path (stages 3-11) and reconciliation are not exercised yet.

## First full sandbox migration (Dec 1, 2026, 8:45 PM CST, commit 2521c64)
Two earlier real runs rolled back cleanly and led to fixes: `RNDBOT127`'s 62-digit verifier (short bot credentials
are now zero-padded) and `Hiccup` holding two items in backpack slot 23 (the second now moves to a free slot).
- `migrate-players --include-bots --truncate --yes`: 78 s, committed. 201 accounts (200 bots + POG), 1,859 characters,
  59,174 items, 246 mails, 74 guilds, 448 auctions. Reconciliation passed 8,472 checks, every delta 0.
- Independent `silvermoon/verify-migration.sh`: 1,859 vs 1,859 characters, 0 differences in level, XP, money, inventory
  count, item / equipment / spell / skill / quest / reputation checksums.
- Report notes: 617 honor-standing carries (see item 8 above), 132 mails whose sender wasn't migrated (sender stubbed,
  contents intact), 18+2 unreadable UI data blobs skipped, 273 pets lose logout auras, 461 cooldowns lose item links.
- POG's characters arrived: God 37, Sayrena 33, Kojimbo 27, Guile 25, Mommy 23, Chino 16, Goth 7.
- Follow-ups fixed after the run: the per-guild "kept N of its members" note fired for every guild even when none were
  dropped (now only when some were); `.gitattributes` keeps `*.sh` LF so the verify script runs from a Windows checkout.
- Still to do in Phase B: the `silvermoon_*` tables through the id map, playerbot state decisions, honor standing check.
