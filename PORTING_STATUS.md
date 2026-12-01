# Porting status

One row per Silvermoon system (MIGRATION_PLAN.md phase C). Status: not started | mapping | porting | sandbox test | parity.

| System | Silvermoon source | Rust location | Status | Parity notes |
| --- | --- | --- | --- | --- |
| Player data sweep (phase B) | characters + realmd dumps | `omangos/tools/dbtool` migrate-players | sandbox test | Dec 1: all 1,859 chars migrated into sandbox, reconcile 8,472/8,472, verify 0 diffs. Open: silvermoon_* tables, honor standing |
| Economy: sell-in-passing, junk trips, greys | SellAction, LootAction, ItemUsageValue | | not started | |
| Economy: AH posting and pricing (1.8.25 rules) | ItemUsageValue.cpp | | not started | |
| Economy: gear budget | BudgetValues | | not started | |
| Economy: unsold-to-vendor, mail in passing | MailAction | | not started | |
| Economy: repair rules, weapon trips | Recovery.cpp, 1.8.28 | | not started | |
| Economy: hourly ledger | silvermoon_ledger | | not started | |
| Professions | Professions.cpp, SilvermoonMgr craft pass | | not started | |
| Brain: hubs, quest index, goals, relocation | ChooseGoalAction, GoalScorer, Hubs, QuestIndex, RelocateGoal | | not started | |
| Survival and death rules | SurviveStrategy, Recovery, SilvermoonMgr | | not started | |
| Auto mode, policies, action queue, mercenaries | AutoActions, Policies, ActionQueue, Mercenary | | not started | |
| Dungeons | .rndbot dungeon | | not started | |
| Addon protocol (SMPROF, SMGO, ...) | SilvermoonBrain.lua, SilvermoonMgr.cpp | | not started | |
| Website queries | dashboard/*.py, questtrack.py | | not started | |
