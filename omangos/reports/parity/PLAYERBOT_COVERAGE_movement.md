# Playerbot Coverage — Movement & Locomotion

**Slice:** Movement & locomotion (the #1-priority slice).
**Method:** behaviour-presence mapping (C++ PlayerBots → Rust re-architecture), four gates per
behaviour before logging a gap, default-to-covered. "Faithful = functional, not literal."

## Headline

| Bucket | Count |
|---|---|
| COVERED | 19 |
| PARTIAL | 5 |
| GAP | 2 |
| DIFFERENT-BY-DESIGN | 2 |

**Movement coverage is strong.** Every load-bearing locomotion behaviour is present and
wired: follow-with-formations (all 11 PlayerBots formations ported as pure math), combat flee /
panic flee with an enemy-aware escape solver, kite, runaway, ranged distance-keeping,
melee-behind/flank positioning, AoE spread, hazard egress, reach/chase with LoS-aware
walking, corpse run, travel/RPG move-to, mob-pack route avoidance, facing, and an
anti-deadlock stuck watchdog. The genuine shortfalls are narrow: the generic
`ReturnStrategy` (return to a marked stay/return anchor) is flagged-but-not-yet-wired, the
flee-position solver is a coarser sampler than PlayerBots' `FleeManager` grid, and PlayerBots'
`JumpAction` terrain-shortcut subsystem is intentionally absent (nav pathing substitutes).

## Behaviour table

| C++ behaviour | C++ source | Rust equivalent (file) | Status | Notes |
|---|---|---|---|---|
| Follow master (distance/angle) | `FollowActions.*`, `FollowMasterStrategy.*` | `engine/bt.rs::tick_follow` / `pick_follow_target`; `follow_distance` in `bot/settings.rs` | COVERED | Tank→master→peer priority; chase-vs-position formations; refollow throttle to kill spline stutter. |
| Group formations (melee/queue/chaos/circle/line/shield/arrow/near/far/raid/custom) | `strategy/values/Formations.cpp` | `bot/formation.rs::resolve_formation` (+ `apply_formation_follow`) | COVERED | All 11 ported as pure, unit-tested geometry incl. PlayerBots' exact roster-ordering follow-angle. Only `custom` offset plumbing is stubbed (falls back to `near`). |
| Combat flee / panic / outnumbered | `FleeStrategy.cpp`, `MovementActions FleeAction` | `combat/reactive.rs::flee_subtree`, `Bt::ShouldFlee` + `FleeToSafe` (`engine/bt.rs`) | COVERED | `ShouldFlee` reads live `flee_hp_pct` + `FLEE` flag; cancels own cast before running. |
| Flee escape-position search (avoid mobs / LoS / edges) | `FleeManager.cpp` (`CalculateDestination`, `calculatePossibleDestinations`, `selectOptimalDestination`) | `world-core/src/world.rs::bot_flee_position` (via `get_flee_position`) | PARTIAL | Samples 12 nav-walkable points, scores by summed 2D distance to LoS-filtered hostiles, picks max — captures "run away from the pack". Lacks PlayerBots' angle-vs-enemy arc rejection and the requirement that the new point keep the *current target* in LoS; water/edge rejection is implicit via nav-walkability rather than explicit `CheckForEdges`/`IsInWater`. Behaviourally adequate, not a literal port. |
| Flee from AoE / ground hazard | `HazardsValue.*`, `SetAvoidAreaAction` | `engine/hazards.rs`; `Bt::RegisterGoHazards`/`MoveAwayFromHazard`/`MoveToSafeZone` (`engine/bt.rs`) | COVERED | Caches GO hazards, steps out of the ring of candidate escape directions; encounter FSMs own safe-zone coords (Heigan/Thaddius). |
| Runaway (enemy-too-close / low-HP disengage) | `RunawayStrategy.cpp`, `RunAwayAction` | `Bt::MaintainRange`/`MaintainRangeBand`, `move_to_safe`, kite path | COVERED | Retreats toward master when same-side of target, else direct backpedal (`retreat_dest`). |
| Kite (ranged keep distance from melee chaser) | `KiteStrategy.cpp` | `strategies/kite.rs`, `combat/reactive.rs::kite_subtree`, `Bt::KiteFromTarget` (`tick_kite_from_target`) | COVERED | Fires when attacker < 8y; retreats to 2× distance. |
| Stay (hold position) | `StayActions.*`, `StayStrategy.cpp` | `strategies/stay.rs`, `world/stay.rs` (`StopMoving` when not in combat) | COVERED | Holds; fights if attacked. |
| Return to stay/return anchor after displacement | `ReturnStrategy`, `PositionAction ReturnToStayPositionAction`, `SetReturnPositionAction` | `StrategyFlags::RETURN` (bit 14) in `bot/settings.rs` — default-on but **no consumer node** | GAP | Flag parses for `nc ?`/chat-filter byte-correctness; comment states "BT leaves that consume this flag land later." Stay/encounter bots do not walk back to their marked spot after being chased off it. (Guard via `GuardReturn` and pull via `PullBack` ARE wired.) |
| Reach / chase current target | `ReachTargetActions.*` (ReachMelee/Spell/Pull) | `Bt::CloseToTarget` (`tick_close_to_target`) | COVERED | LoS-aware: walks (pathfinder) when no LoS, chases when in LoS; honours `move style wait`. |
| Melee-behind positioning | `MovementActions SetBehindTargetAction` | `Bt::MoveBehind` (`engine/bt.rs`), `get_behind_position`/`behind_position` (`world-core`) | COVERED | Validates behind-point pathability (dungeon walls) before chasing at π; falls back to front. |
| Melee flank (cleave/tail avoidance) | (boss-positioning; PlayerBots via behind+facing) | `Bt::MoveToFlank` (chase at π/2) | COVERED | Rust adds a consistent-flank stack for breath/tail arcs. |
| Ranged distance-keeping | `RangeValues.*`, MoveStyle | `strategies/ranged.rs`, `combat/reactive.rs::ranged_subtree`, `Bt::MaintainRange` | COVERED | Deliberately does NOT back-pedal mid-cast (documented cast-cancel trap). |
| Spread for AoE | (PlayerBots spacing values) | `get_spread_position`/`spread_position` (`world-core/src/world.rs`) | COVERED | Index/total ring spacing; consumed by encounter FSMs. |
| Move to position | `MovementActions MoveTo`, `MoveToPositionAction` | `Bt::*` → `interface.move_to` | COVERED | Bottoms out in `world.rs::move_to`. |
| Move to gameobject / loot container | `MoveToLootAction`, `GoAction` | `world/loot.rs`, `world/gather.rs`; `Bt` loot-container walk | COVERED | |
| Move to corpse (corpse run) | (death/release path) | `world/death.rs`, `Bt::CorpseRun`/`ReclaimCorpse` | COVERED | Ghost paths to body, reclaims when standing on it; spirit-healer fallback. |
| Move to travel destination | `MoveToTravelTargetAction`, `TravelStrategy` | `strategies/travel.rs`, `travel/*`, `Bt::TravelToBlackboard`/`ChooseTravelTarget` | COVERED | Cross-continent boats + taxi + walk; 12s no-progress blacklist+replan. |
| Move to RPG target | `MoveToRpgTargetAction`, `RpgStrategy` | `strategies/rpg.rs`, `strategies/wander.rs`, `Bt::RpgWander`/`RpgInteractNpc` | COVERED | |
| Stuck detection + unstuck | `StuckTriggers.*`, `StuckValues.*`, `UnstuckAction.cpp` | `bot/tick.rs::anti_deadlock_watchdog`; travel no-progress watchdog (`engine/bt.rs`) | PARTIAL | 12s-no-progress watchdog clears focus/engage/travel state → falls to wander; travel leg blacklists unreachable dests. Missing PlayerBots' escalation *tier* of hearthstone/repop teleport-home (the teleport rescue was **deliberately removed** — see tick.rs note; bots walk everywhere now). |
| Move-style "wait for enemy" | `MoveStyleAction`, `MoveStyleValue::WaitForEnemy` | `settings.move_style_wait` consumed in `tick_close_to_target` + `ReachTarget` parity | COVERED | `move style wait` parsed in `commands.rs`; holds vs a head-on approaching mob. |
| Move-style run/walk/swim toggles | `MoveStyleAction` (run/walk styles) | — | PARTIAL | Only the `wait` style is ported; run/walk/swim toggles are server-driven and not surfaced as bot settings. Cosmetic. |
| Facing target / face-away | `SetFacingTargetAction` | `Bt::FaceTarget` → `interface.set_facing` (`engine/bt.rs`) | COVERED | Pure orientation heartbeat — never interrupts a cast (documented Fireball-chase fix); face-away variant for fear/retreat. |
| Avoid-area / route around mob packs | `SetAvoidAreaAction`, `AvoidMobsStrategy.*` | `StrategyFlags::AVOID_MOBS` → `move_to_avoiding_mobs` (travel leg, `engine/bt.rs`) | COVERED | Wired into the travel walk leg + `world.rs::bot_move_avoiding_mobs`. |
| Pull-and-reposition / return to pull spot | `PullStrategy`, `ReturnToPullPositionAction` | `strategies/pull.rs`, `combat/reactive.rs::pull_phase_subtree`, `Bt::PullBack` | COVERED | `PULL_BACK` flag returns to pre-pull anchor before retrying ranged pull. |
| Return to master after combat | `ReturnStrategy` (implicit via follow) | FSM: Combat→World→Follow (`bot/tick.rs`) | COVERED | Combat exit drops back into the Follow subtree, which re-converges on master. |
| Out-of-contact / out-of-collision step | `MoveOutOfEnemyContactAction`, `MoveOutOfCollisionAction`, `InsideTargetValue` | `Bt::MoveOutOfContact`, `Bt::MoveOutOfCollision` (`engine/bt.rs`) | COVERED | Steps to the model edge when inside the mob's bounding radius. |
| Dead-follow (ghost trails master awaiting rez) | `FollowAction::CanDeadFollow` | death FSM waits 30s as `Noop`, then corpse-runs | GAP (minor) | A grouped ghost stands and waits rather than following the master around. Niche. |
| Flee with pet | `FleeWithPetAction` | bot flee + pet follows owner | PARTIAL | Bot flees; no explicit "command pet to disengage and flee too" leaf. Pet trails via core follow. |
| Jump / terrain-shortcut traversal | `JumpAction` (the whole jump-pathing subsystem in `MovementActions.h`) | — (only encounter teleport-swaps) | DIFFERENT-BY-DESIGN | PlayerBots jumps gaps/ledges to shorten nav paths; the Rust port relies on namigator nav routing instead. Not a behavioural regression for normal play. |
| Value-tree movement state (`IsMoving`/`Distance`/`IsBehind`/`IsFacing`/`LastMovement`) | `strategy/values/*Value.*` | live `interface.*` reads (`unit_distance`, `unit_is_moving`, `bot_is_behind`, `bot_is_at_flank`) | DIFFERENT-BY-DESIGN | PlayerBots' cached value tree is replaced by direct per-tick World-seam reads; behaviourally equivalent, no separate value cache. |

## Verified-covered (concrete)

I read both sides end to end, not just names. **Formations** (`bot/formation.rs`) is a faithful,
unit-tested port of all eleven PlayerBots formations including the exact DPS-center / healer-center /
tank-alternating roster ordering from `Formation::GetFollowAngle`, dispatched from
`engine/bt.rs::apply_formation_follow`. **Flee** chains correctly: `ShouldFlee` (live HP/flag) →
`FleeToSafe` → `move_to_safe`, which calls `get_flee_position` (the enemy-aware sampler in
`world-core/src/world.rs::bot_flee_position`, tagged `upstream: FleeManager::CalculateDestination`)
and falls back to `get_safe_position`. **Kite/runaway/ranged** all bottom out in `retreat_dest`,
which correctly retreats *toward* the master when same-side of the target to avoid pulling extra
packs — a real PlayerBots behaviour. **Behind/flank** validate pathability before issuing the π / π/2
chase. **Reach/close** is LoS-aware (walks the pathfinder when blind, chases when visible) and
honours `move style wait`. **Hazard egress**, **AoE spread**, **corpse run**, **mob-pack route
avoidance** (`AVOID_MOBS` → `move_to_avoiding_mobs`), **facing** (cast-safe `set_facing`), and the
**anti-deadlock watchdog** are all present and wired into the tick.

## Genuine gaps / partials (for the parent)

1. **`ReturnStrategy` not wired (GAP)** — `StrategyFlags::RETURN` is default-on and parses, but no
   BT leaf consumes it; a stay/encounter bot won't walk back to its marked anchor after being
   displaced. Self-documented as "lands later" in `bot/settings.rs:121-128`. Guard/pull returns
   exist; the generic one does not. *(looked in `strategies/stay.rs`, `world/stay.rs`,
   `bot/init.rs`, grep of `RETURN`.)*
2. **Flee solver fidelity (PARTIAL)** — `bot_flee_position` (`world-core/src/world.rs:29918`) is a
   12-sample nav scorer vs PlayerBots' `FleeManager` angle/distance grid; it omits the keep-current-target-
   in-LoS constraint and explicit enemy-arc rejection (water/edges covered implicitly by nav
   walkability). Adequate, not literal. *(read `FleeManager.cpp` + `bot_flee_position`.)*
3. **Unstuck escalation tier (PARTIAL/by-design)** — the 12s anti-deadlock watchdog + travel
   blacklist replace PlayerBots' `UnstuckAction` reset tier, but the hearthstone/repop "teleport home when
   long-stuck" escalation is intentionally dropped (teleport rescue removed, `bot/tick.rs:641-678`).
4. **Dead-follow (GAP, minor)** — a grouped ghost waits in place instead of trailing the master
   (`FollowAction::CanDeadFollow`). *(read `world/death.rs`, `FollowActions.h`.)*
5. **`JumpAction` (DIFFERENT-BY-DESIGN)** — PlayerBots' jump-to-shortcut-terrain subsystem is absent; nav
   routing substitutes. Only encounter teleport-swaps use anything jump-like. *(grep `jump` across
   the crate.)*
6. **Move-style run/walk/swim + flee-with-pet (PARTIAL, cosmetic)** — only `move style wait` is
   surfaced; pet does not get an explicit disengage-and-flee command.
