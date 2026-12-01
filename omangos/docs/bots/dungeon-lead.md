# The bot-led dungeon run

A bot tank that leads a 5-man pack by pack: design
[§16 D27](../design/bot-role-and-raid-coordination.md) (the offer and the lead), D28 (the routes it
walks), D9 (its tank set) and D32 (seeing why). The companion guide on writing a route for a new
dungeon is agent 6A's "adding a dungeon"; this one covers what happens once a route exists.

## What the players see

1. A group with a bot tank and at least one human zones into a dungeon that has a route. The bot
   tank asks once, in party chat: **"Want me to lead? Say yes or no."**
   - A human in a tanking posture (Defensive Stance, Bear Form, Righteous Fury) is never asked: the
     human drives and the bots follow and assist, as before.
   - A bot-only group is led without asking.
   - `[playerbots.dungeon] lead_offer = false` stops the question; `lead` still works.
2. **yes** (or `lead`): the tank says "I'll lead." and walks to the first pack's pull spot. The
   others gather in a line behind it, not behind their human master — on the side away from the
   pack it heads for, whichever way the tank happens to face.
3. At each pull spot the tank waits until the group is ready, then pulls. Ready means:
   - everyone alive, in the instance, and within `pull_regroup_range` of the tank;
   - everyone at `almostFullHealth`, every bot healer above `pull_min_healer_mana_pct` mana
     (upstream's ready-check `MediumHealth`, 70%);
   - nobody sitting (eating or drinking);
   - nobody carrying Resurrection Sickness (a spirit-healer revive fights on a quarter of its
     health): the tank says "Waiting out Mira's resurrection sickness." and waits it out;
   - nobody still in combat (a mob walking home, a straggler out of sight);
   - the pack's authored wait (a patrol to let pass) is over;
   - a ready check passed, when the tank is the group's leader (only a leader can start one; under
     a human leader the human's yes is the consent, and `wait` holds the run).
   Before the pull spot, a step's authored way in (`dungeon_route/<dungeon>.rs`): each
   `UseObject` is walked up to and used once the group is ready (a Heavy Door clicked open, the
   Defias Cannon fired; a door that stays shut is used again after 5 s), then each `AwaitDoor`
   must stand open (a boss's door opens as the boss dies) — the tank holds until it does. At the
   pull spot a patrol holds the pull: a walking hostile of a patrolling pack, or of no route pack
   at all (the scripted post-boss waves), within 20 yards of the target or the tank. A patrolling
   pack is pulled once a member comes within 30 yards. Patrol waits give up after two minutes at
   one pack, so a loop that never clears cannot stall the run.
   A tank with no ranged weapon to shoot or throw body-pulls: it walks in and opens on the mob.
4. The fight is the bots' own (threat gate, kill order, crowd control: the existing dungeon
   tactics). Nothing else is pulled while anyone is fighting. A follower that is no tank never
   steps forward for range or sight of its target if the step would take it into the reach of a
   pack nobody pulled; it casts from where it stands, or waits.

While a bot leads, the leader is every other bot's one master, in every phase (the walk, the
fight, the loot window): nobody follows the human then. A leader that is dead or out of the
instance is waited for where each bot stands. The leader itself follows nobody between orders.

Every wait the leader stands for is said in party chat, once when it starts and again only when it
changes (another reason, or another member), never the same wait twice within half a minute:
"Waiting for Mira to catch up.", "Waiting for Mira's mana (35%).", "Waiting for Mira to heal up
(60% health).", "Waiting for Mira to finish eating and drinking.", "Waiting for the door to open.",
"Loot up, then we move on.", "Rebuff before we go on.", "Ready check — waiting for everyone to
answer.", "Patrol — waiting for X to pass.", and before the offer, "Waiting for Mira to arrive."
for a member still on its way into the instance.
5. After the fight a loot window (`lead_loot_ms`) frees everyone to loot; then on to the next pack.
6. At the end of the route the tank says the route is cleared and the bots follow their master
   again.

The words, said in party chat or whispered to any bot of the group, by any human in it with
the bots' trust (the group's leader):

| Word | Effect |
|---|---|
| `yes` / `no` | answer the offer (only while it is out; any other time they are plain chat) |
| `lead` (`lead us`, `lead the way`) | the tank leads from now on |
| `stop leading` | the human drives again |
| `wait` (`hold on`, `hold up`), or a bare `stop` | the tank holds where it stands and pulls nothing |
| `go` | carry on after a `wait`, and skip the authored wait at the current pack |

On a map without a route these words reach the bot as plain commands and it answers "I'm not
leading a dungeon run here." (`go x y z` stays the move command.)

## Death and wipes

- A dead bot with a priest, paladin or shaman of the group alive waits as a corpse for the rez, for
  up to `lead_rez_wait_ms` after the fight. With nobody to rez it, it releases.
- The released ghost stands at the graveyard outside, on the continent, while its body lies inside.
  It travels back to the dungeon's door (the core travel executor), and the door revives it on the
  way in (`Player::CheckAndRevivePlayerOnDungeonEnter`): it comes back alive at the entrance.
- While anyone is dead or out of the instance, the tank holds at the **last cleared pack's** pull
  spot (the entrance before the first) and pulls nothing.
- A member out of the instance for ten minutes (it keeps dying on the way back, logged out, or is
  stuck) is gone on without: the tank says "Going on without Mira — catch us up." once and walks on.
  It is waited for again the next time it comes in and leaves.
- Once everyone is back, the group gets `lead_rebuff_ms` to rebuff, then the tank walks on to the
  **first uncleared pack**. A full wipe is the same path with everyone running back; a bot-led
  group also runs a fresh ready check.

## How it is built

The decisions live in the dungeon coordinator, the bots only carry them out (D1).

| Piece | Where |
|---|---|
| The route contract (`route_for_map`, `plan`, overrides) | `crates/playerbot/src/dungeon_route.rs` |
| The lead loop: offer, words, pack loop, deaths, wipes | `crates/playerbot-host/src/coordinator/dungeon/lead.rs` |
| Its place in the tactics' plan; the followers' hold | `crates/playerbot-host/src/coordinator/dungeon.rs` (`DungeonTactics::plan`, `standing_orders`) |
| Route lookup per map, the words' routing | `crates/playerbot-host/src/coordinator.rs` (`hear_lead_word`, `lead_offer_pending`), `crates/playerbot-host/src/lib.rs` (`deliver_chat`) |
| The orders a bot holds | `crates/playerbot/src/bot/coordination.rs` (`LeadOrder`, `LeadWait`, `DeathOrder`) |
| The leader walks and holds its spot | `behaviours/world/lead_the_way.rs` → `Bt::LeadTheWay` |
| A dead bot releases or waits | `behaviours/death_recovery/dungeon_death_order.rs` → `Bt::DungeonDeathOrder` |
| A ghost runs back to a body inside | `behaviours/death_recovery/run_back_to_corpse.rs` → `Bt::RunBackToCorpse` |
| The words | `crates/playerbot/src/commands/parser.rs` (`lead`, `stop leading`, `wait`, bare `go`, `parse_lead_answer`) |
| The map reads | `crates/world-core/src/world/bot_lead_reads.rs` (`creature_for_spawn`, `unit_is_sitting`, `player_corpse_location`) |
| The tank set (D9) | `crates/playerbot/src/factory/equipment.rs` (`store_tank_set`), `crates/playerbot/src/commands/outfit.rs`, the `ItemReceived` / `GearSetSwap` handlers in `bot/tick.rs` |

Each plan the coordinator walks the route's packs, marks a pack cleared once every spawn of it is
dead or gone (whoever killed it), and gives the tank one `LeadOrder`: a spot (the next pull spot,
or the regroup spot) and what it waits for there. When nothing is left to wait for it sends the
existing `PullOrder` for the pack's nearest living member, with the existing pre-pull Sap. The
`LeadOrder` is coordinator-class movement, so the arbiter puts it above the follow that would pull
the tank back to its human master. The order only changes when the reason does (no countdowns in
it), so the bots are not sent an `OrdersAssigned` every tick.

The tank set: a protection warrior's or paladin's factory gear is stored as its `tank` outfit, and
the combat-edge `GearSetSwap` puts it back on (an MT has no `dps` set and never swaps away). The
tick after the bot's own upgrade pass, the stored set is re-saved from what it wears, so a swap
never undoes an upgrade. Armour cannot be changed in combat; what the swap restores in a fight is
the shield and one-hander.

Config (`[playerbots.dungeon]`, see `docs/config/world.example.toml`): `lead_offer`, `lead_loot_ms`,
`lead_rebuff_ms`, `lead_rez_wait_ms`, `lead_max_spread`, plus the pull keys the lead shares with the
old pacer (`pull_regroup_range`, `pull_min_healer_mana_pct`, `pull_retry_ms`,
`ready_check_timeout_ms`).

## Seeing why (D32)

Everything below needs a world built with `bot-debug` (`just world`); see
[`docs/inspection.md`](../inspection.md).

- **The tank's why line** names the pack and what it waits for:
  `Leading the run to pack 3 — waiting for Mira's mana`. The reasons: walking to the pull spot,
  waiting for a member to catch up, waiting for someone dead or to come back in, health, mana,
  eating/drinking, resurrection sickness, the rebuff, the route's wait, the ready check, the sap,
  held (`wait`), pulling.
- **A dead bot's why line** says what it was told: `Dead — waiting for a groupmate's rez (led run)`
  or `Dead — releasing to run back in (led run)`; a ghost on its way: `running back to the corpse
  as a ghost`.
- **The decision trace** of the tank shows `lead_the_way` with the same reason ("leading: at pack 3
  — waiting for 0x… mana"); of a ghost, `run_back_to_corpse` ("ghost: running back to my body on
  map 36").
- **The world log** (info): `dungeon lead: who drives` on every change of who leads,
  `dungeon lead: pulling the next pack` with the pack id and target, `dungeon lead: route cleared`.
  At debug, `dungeon lead: pack cleared`.
- **In game**, whisper `why` to the tank.

## Verifying a dungeon live

The `dungeon-lead` fakehuman scenario drives it end to end (see `tools/fakehuman/README.md` for the
local world it needs):

```sh
FAKEHUMAN_ACCOUNT=FAKEGM FAKEHUMAN_PASSWORD=… just fakehuman run dungeon-lead
```

It levels the human to 20 (back down at the end), stages it at the Deadmines entrance, brings a
tank, a healer and two DPS with `need tank` / `need healer` / `need dps` / `need dps`, waits for
them to gather, walks through the entrance trigger, waits for the bots to follow, answers the
tank's "Want me to lead?" with a party-chat `yes`, then follows the tank (in GM mode, so it is never
hit but still counts as a member who must be near). It fails on:

- a member leaving the group mid-run;
- a follower following the human (its why line) once the tank leads;
- a member but the tank starting a fight while nobody else fights (a ninja pull);
- a wait over 20 s with no word from the leader in party chat;
- a member dying with the healer alive, within 40 yd and above 20% mana;
- at the goal: fewer than 3 heals from the healer, or a death it was up for left unrezzed;
- a chained pull: a "Pulling …" said while anyone in the group is in combat;
- the tank going back to a pack it already left (the why line's pack number must only move
  forward along the route);
- not enough pulls in the run time.

It passes when the tank says the route is cleared, or after `--expect-objective-kills` pulls
(at least three). On a failure it logs every bot's why line. For another dungeon, change the
entrance trigger and `game_tele` spot at the top of
`tools/fakehuman/src/scenario/dungeon_lead.rs`.

What to watch by hand, with the inspector open on the tank: the why line stepping through the
reasons above; the followers' hold-behind lines while the tank walks; a death (`.die` on a bot as
GM) showing the death order, the ghost's run back, and the tank holding at the last cleared pack
until it is back.

It ends with a tally in its log — seconds standing per pack and what for, heals, rezzes, deaths,
pulls, the time to each boss pull — and says in party chat that the run is over and why before the
human logs out (the group disbands with it).
