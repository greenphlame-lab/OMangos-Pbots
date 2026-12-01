# Upstream pins

| What | Source | Pinned commit | Date | Where |
| --- | --- | --- | --- | --- |
| OMaNGOS | https://tangled.org/carl.tngl.sh/OMaNGOS | `5f73e373406a83dc6d7374afcda120db4e7cbd59` | 2026-11-04 | `omangos/` (squashed subtree, imported Dec 1, 2026) |
| cmangos classic-db | https://github.com/cmangos/classic-db | `13e933726f386399d9820138fbd1123e7cda86c8` | 2026-11-21 | not vendored; checkout at `Smoon Rust\classic-db` |

## Why classic-db is held at 13e9337
Newer classic-db commits add core revisions z2837/z2839 (`creature_template.immunityflags`), which the pinned OMaNGOS
schema doesn't have. Keep this pin while OMaNGOS stays on 5f73e373; move both together.

## How the subtree was made
`omangos/` holds the upstream tree at 5f73e373 exactly (fetched with `--depth 1` from the local checkout and added with
`git read-tree --prefix=omangos/`), no upstream history. The import commit carries `git-subtree-dir: omangos` and
`git-subtree-split: 5f73e373...` trailers, so `git subtree pull --prefix=omangos --squash <upstream> <commit>` works later.

## Local changes inside omangos/ (keep this list complete)
| File | Why |
| --- | --- |
| `omangos/utf8mb4.cnf` (added) | dbtool image needs a utf8mb4 MariaDB client config, or locale text fails as invalid UTF-8 |
| `omangos/tools/dbtool/src/migrate.rs`, `migrate/{scope,accounts,idmap,report}.rs` | `migrate-players --include-bots` (RNDBOT pool migrates as `kind = 'bot'`) and `--id-map <file>` (old->new ids as TSV). Default behaviour unchanged. |
| `omangos/tools/dbtool/src/migrate/chars.rs`, `migrate.rs` (PLAYER_TABLES) | migrated bot characters get a never-expiring `randomize` event so the random-bot manager does not re-roll their level and gear; `--truncate` also empties `vanilla.ai_playerbot_random_bots` (guid-keyed, so stale rows would hit renumbered characters). |
| `omangos/crates/world-core/src/world/trainer_ops.rs` | brief bug: learn glow (play the learn-wrapper spell go to the buyer) |
| `omangos/crates/world-core/src/world.rs` | brief bug: creatures publish `UNIT_FIELD_TARGET` so mobs face their target; `tap_view` passes `&self.sim` to `can_loot` |
| `omangos/crates/world-core/src/world/loot_state.rs` | `can_loot` takes `&MapData` so bot reads can call it |
| `omangos/crates/world-core/src/world/map_data_reads.rs` | brief bug: bots skip corpses they have no loot right on ("no credential" spam) |
| `omangos/crates/playerbot/src/host_lock.rs` (added), `random_mgr/host.rs`, `itempool/host.rs`, `lib.rs`, `Cargo.toml` | host singleton locks wait inside `block_in_place` when contended, so map workers stuck on them cannot starve the runtime while the holder waits on a DB read (sandbox freeze during the bot login burst) |
| `omangos/bin/vanilla-world/{Cargo.toml,src/main.rs,Dockerfile}` (sandbox-next only) | diagnosis: parking_lot `deadlock_detection` + a `deadlock-watch` thread logging lock cycles; image built with the `profiling` profile so backtraces have symbols |
| `omangos/crates/playerbot-host/src/item_world.rs`, `omangos/crates/playerbot/src/itempool/equip_cache.rs` | item pool reads each vendor row's condition as a reputation gate (quartermaster PvP/rep rewards like Sentinel's Medallion were handed to every bot); equip cache builder version 2 |
| `omangos/crates/playerbot/src/config/toml.rs`, `factory.rs`, `bot/tick.rs`, `random_mgr/{process,update_loop}.rs`, `playerbot-host/src/lib.rs`, `docs/config/world.example.toml` | no free items: the `item` cheat is off by default, and the login gear fill, the ammo restock and the first-login re-roll need it; the free login repair needs the `repair` cheat |
| `omangos/crates/playerbot-host/src/item_world.rs`, `omangos/crates/playerbot/src/itempool/equip_cache.rs` | item pool drop sources only count creatures with a non-event spawn (Scorn's Icy Choker came from the Scourge Invasion boss); equip cache builder version 3 |
| `omangos/crates/playerbot/src/bot/recovery.rs` (added), `bot.rs`, `bot/state.rs`, `bot/tick.rs`, `engine/blackboard.rs`, `engine/bt.rs`, `engine/bt/travel_select.rs`, `behaviours/free_time/quest_hub.rs`, `playerbot-world/src/world.rs`, `playerbot-host/src/native_world.rs` (phase-c-brain) | Silvermoon Brain slice 1: death-loop / struggling recovery; struggling bots pick travel and quest spots 4 levels lower |
| `omangos/crates/playerbot/src/behaviours/maintenance/restock_supplies.rs` (added), `behaviours.rs`, `engine/blackboard.rs`, `playerbot-world/src/{world,mock}.rs`, `playerbot-host/src/native_world.rs`, `world-core/src/{bot_host.rs,world/bot_ops.rs,world/bot_decide.rs,world/map_data_reads.rs}`, tree goldens | Silvermoon Brain slice 2: bots buy their own food and water at vendors (no free consumables) |
| `omangos/crates/playerbot/src/behaviours/maintenance/cash_out.rs` (added), `behaviours.rs`, tree goldens | Silvermoon Brain slice 3: broke bots with broken gear sell spare loot so they can repair |
| `omangos/crates/playerbot/src/behaviours/maintenance/struggle_hearth.rs` (added), `behaviours.rs`, `bot/tick.rs`, `engine/blackboard.rs`, tree goldens | Silvermoon recovery: a struggling bot hearths home out of its death loop |
| `omangos/crates/playerbot-host/src/item_world.rs` | vendor-condition loader widens `conditions.type` (smallint) to int4 so it decodes (it loaded nothing) |
| `omangos/crates/playerbot/src/bot/{recovery,tick}.rs`, `engine/blackboard.rs`, `engine/bt/travel_select.rs`, `behaviours/maintenance/struggle_hearth.rs`, `playerbot-world/src/world.rs`, `playerbot-host/src/native_world.rs`, `world-core/src/{bot_host.rs,world/bot_ops.rs,world/bot_decide.rs,world/map_data_reads.rs}` | Silvermoon world PvP avoidance: two deaths to players in a zone within 30 minutes → avoid it for an hour (hearth out, skip destinations near the deaths) |
| `omangos/crates/playerbot/src/behaviours/maintenance/train_class.rs` (added), `behaviours.rs`, `bot/tick.rs`, `config/toml.rs`, `engine/blackboard.rs`, `engine/bt/rpg_behavior.rs`, `playerbot-world/src/world.rs`, `playerbot-host/src/{lib,native_world}.rs`, `world-core/src/{bot_host.rs,world/bot_ops.rs,world/bot_decide.rs,world/map_data_reads.rs,world/trainer_ops.rs}`, `docs/config/world.example.toml`, tree goldens | Silvermoon Brain slice 6: bots pay their trainers. No free trainer spells on level-up or login unless `auto_learn_trainer_spells` (class-quest spells stay free); bots buy at their class trainer within 60 yards, damage spells first, keeping repair money; the RPG trainer visit buys recipes instead of learning them free |
| `omangos/crates/playerbot/src/engine/bt/guards.rs`, `world/wild.rs` | Silvermoon Brain slice 7: disengage. A wild solo bot in the open world flees three attackers, two under 35% health, or a mob four or more levels up under half health, even without the flee strategy |
| `omangos/crates/playerbot/src/behaviours/maintenance/{sell_in_passing.rs (added),repair.rs}`, `behaviours.rs`, `engine/bt/town.rs`, `item_usage.rs`, `world-core/src/world/bot_ops.rs`, tree goldens | Silvermoon Brain slice 8: sell in passing (spare loot sold at a vendor within 30 yards, 150 when short of money or bags 3/4 full); repair in passing within 60 yards, greys sold to the repairer first, weapons and main armour repaired first when money is short |
| `omangos/crates/playerbot/src/factory/talents.rs`, `playerbot-host/src/{lib,native_world}.rs`, `playerbot-world/src/world.rs`, `world-core/src/{bot_host.rs,world/bot_ops.rs,world/bot_decide.rs}` | fix: a level-up in the decide phase spent talent points from a snapshot that never went down, so bots learned whole talent trees at max rank; the budget is now counted locally, held ranks are skipped, and at login a bot over its talent budget has its talents wiped and re-spent |
| `omangos/crates/playerbot/src/behaviours/death_recovery/struggle_ghost_hearth.rs` (added), `behaviours.rs`, `behaviours/maintenance/struggle_hearth.rs`, `playerbot-world/src/world.rs`, `playerbot-host/src/native_world.rs`, `world-core/src/{bot_host.rs,world/bot_ops.rs,world/bot_decide.rs}`, tree goldens | Silvermoon recovery: a struggling bot that dies at a graveyard among mobs uses its hearthstone as a ghost (stone must be ready; its cooldown starts) and revives at the graveyard nearest home |
| `omangos/bin/vanilla-world/src/{playerbots,server,config}.rs`, `playerbot/src/{login/worker.rs,config/toml.rs}`, `playerbot-host/src/{login,random_mgr_world}.rs`, `world-core/src/{world.rs,persist.rs,commands.rs}`, generated docs | Silvermoon always-online characters: a player character named in `toggle_always_online_chars` (or its account in `toggle_always_online_accounts`, or switched on with `.bot always`) plays as a bot whenever its owner is not playing it, beside the owner on the same account (bots are no longer kicked by, and never kick, their account's player session); its owner logging that character in logs the bot out and waits for its save before loading it; the random-bot manager no longer processes (re-rolls) characters on player accounts |
| `omangos/crates/world-core/src/{entities.rs,bot_host.rs,world/map_data_reads.rs}` (+ `owned_character` in Player literals), `playerbot-world/src/world.rs`, `playerbot-host/src/{lib,login,native_world}.rs`, `playerbot/src/bot/tick.rs` | Silvermoon: a player's always-online character never has its talents spent or reset by the bot (S: "leave talents to me"); the login marks a bot from a player account `owned_character` |
| `omangos/crates/playerbot/src/behaviours/maintenance/mail_in_passing.rs` (added), `behaviours.rs`, tree goldens | Silvermoon Brain slice 9: mail in passing (a bot with money or items in its mail walks to a mailbox within 40 yards and takes them, once a minute) |
| `omangos/crates/playerbot/src/behaviours/maintenance/buy_bag.rs` (added), `behaviours.rs`, `playerbot-world/src/world.rs`, `playerbot-host/src/native_world.rs`, `world-core/src/{bot_host.rs,world/map_data_reads.rs}`, tree goldens | Silvermoon Brain slice 10: buy bigger bags (a random bot with an empty bag slot buys the biggest 10/8/6-slot vendor bag it can afford with half its money above a full repair, from a vendor within 30 yards) |

Our own code goes in separate crates (`omangos/crates/silvermoon-*`) so upstream merges stay mechanical.

## Updating upstream (deliberate, reviewed)
1. Pick the new commit and read its changes (upstream is unreviewed: see MIGRATION_PLAN.md section 0).
2. `git subtree pull --prefix=omangos --squash https://tangled.org/carl.tngl.sh/OMaNGOS <commit>`
3. Re-check the classic-db pin, rebuild sandbox images in Docker, run `just check` in a container.
4. Update this table.
