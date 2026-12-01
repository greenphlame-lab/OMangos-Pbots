# GM commands

_Auto-generated from `crates/world-core/src/commands.rs` by `cargo run -p docgen`. Do not edit by hand — change the doc comments on `GmCommand` instead._

GM commands are dot-prefixed chat messages (e.g. `.additem 2589 20`) a flagged account issues in-world. Each command lists the security tier it requires (`realm.account.security_level`), what it does, and its arguments. Account and server administration are deliberately out of scope.

## Player (`security_level` 0)

### `.combat list`

(selection or self) — lists who the target is in combat with.

### `.commands`

lists every command available at the caller's tier.

### `.dismount`

removes the mount.

### `.help [command]`

the help line for one command, or (with no argument) the same list `.commands` prints. The port's command table is flat (first-level rows only), so a named parent reports "no help" rather than listing its sub-commands.

**Arguments:**

- `topic` — The command name asked about, or `None` for the bare `.help`.

### `.save`

persists the caster's live state. A GM is saved at once and gets a confirmation. A plain player is saved silently, and only when the periodic save (`PlayerSave.Interval`) is off, or is longer than 20 seconds (the logout delay) and the player's last save is at least that old; otherwise the periodic save does the work. No message says which happened, so the command cannot be used to plan around a save.

### `.server corpses`

runs the stale-corpse sweep now instead of waiting for its timer: every unreclaimed body whose owner is offline and past the resurrectable lifetime decays to bones.

_Some forms of this command require a higher security tier (see arguments)._

### `.server info`

the build banner, world-DB version, connected/peak player counts and uptime.

_Some forms of this command require a higher security tier (see arguments)._

### `.server motd`

the live message of the day.

_Some forms of this command require a higher security tier (see arguments)._

### `.start`

casts Stuck (spell 7355), which ports the caster to their home inn. Refused while taxi-flying or in combat.

### `.wr <on|off>`

toggles the caller's whisper restriction (only friends/group/guild may whisper).

**Arguments:**

- `on` — `true` to restrict incoming whispers.

## Moderator (`security_level` 1)

### `.announce <text>`

a system line to every online player.

**Arguments:**

- `text` — The broadcast text.

### `.appear <name>`

(alias `.goname`) — takes the GM to the player.

**Arguments:**

- `name` — The target character's name.

### `.channel list [max] [static]`

the custom channels on the caller's faction side, busiest first, capped at `max` (default 10). The `static` literal flips the filter from ordinary custom channels to converted ones; built-ins are never listed either way.

**Arguments:**

- `max` — Row cap (default 10).
- `statics` — List STATIC channels instead of ordinary custom ones.

### `.channel static <name> <on|off>`

converts a custom channel to or from static: nobody owns it, joining and leaving stop reassigning an owner, moderation and announcements are switched off, and it outlives its last member. Refused while the channel has a password.

**Arguments:**

- `name` — The channel name (case-insensitive).
- `state` — `on` converts to static, `off` back.

### `.debug bg`

toggles battleground debug mode realm-wide: matches form at one player per team (and even 1v0), and the premature-finish countdown stops running so a debug match is never ended out from under you. Announced to every online player, both ways.

_Some forms of this command require a higher security tier (see arguments)._

### `.debug play petdismiss <soundid>`

plays a pet's dismissal sound at your feet, for you and everyone around you. The id is not checked against `SoundEntries.dbc`.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `sound` — The `SoundEntries.dbc` id to play.

### `.go creature <guid>`

/ `.go object <guid>` — teleport to a spawn's location.

**Arguments:**

- `object` — `true` = a gameobject spawn, `false` = a creature spawn.
- `guid` — The spawn's low guid.

### `.go graveyard <id>`

teleport to a `world_safe_locs` row.

**Arguments:**

- `id` — The `world_safe_locs` id.

### `.go grid <gx> <gy>`

teleport to the centre of a map grid cell on the current map.

**Arguments:**

- `gx` — Grid x coordinate.
- `gy` — Grid y coordinate.

### `.go taxinode <id>`

teleport to a flight master's node position.

**Arguments:**

- `node` — `TaxiNodes.dbc` id.

### `.go trigger <id>`

teleport to an area trigger's location.

**Arguments:**

- `id` — `AreaTrigger.dbc` id.

### `.go warp <x|y|z|o> <value>`

nudge the caster relative to their current position/facing.

**Arguments:**

- `axis` — Which axis to nudge.
- `value` — The signed distance (or, for `o`, degrees).

### `.go xy <x> <y> [mapid]`

as `.go xyz` but with no z: the caster lands on the destination's ground (or water) level.

**Arguments:**

- `x` — Destination x.
- `y` — Destination y.
- `map` — Destination map (`None` = the caster's current map).

### `.go xyz <x> <y> <z> [mapid]`

(and the bare `.go <x> <y> <z> [mapid]`) — z is REQUIRED and the optional map id defaults to the caster's; a battleground map id is refused.

**Arguments:**

- `x` — Destination x.
- `y` — Destination y.
- `z` — Destination z.
- `map` — Destination map (`None` = the caster's current map).

### `.go zonexy <x> <y> [areaid]`

the two 0..100 client-map coordinates of a zone, converted to world coordinates by that zone's `WorldMapArea.dbc` box. The area defaults to the caster's current zone.

**Arguments:**

- `x` — The zone-local x, 0..100.
- `y` — The zone-local y, 0..100.
- `area` — `AreaTable.dbc` area id (`None` = the caster's current zone).

### `.gps`

position/zone readout.

### `.groupgo <name>`

summon every member of the named player's group to the caller's position.

**Arguments:**

- `name` — A character on the group to summon.

### `.learn all`

every spell reachable through a `SPELL_EFFECT_LEARN_SPELL` effect with no implicit target, skipping talents and their ranks.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_crafts`

every profession / secondary-skill recipe spell.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_default`

the caller's default skills + default spells + quest-reward spells.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_gm`

the fixed GM utility spell list.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_lang`

every player language.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_myclass`

`all_myspells` + `all_mytalents`.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_myspells`

every class-family spell fit for the caster's race/class.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_mytalents`

the highest rank of every talent for the caster's class.

_Some forms of this command require a higher security tier (see arguments)._

### `.learn all_recipes <profession>`

every recipe of one named profession, then max its skill.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `skill` — The profession/secondary-skill name fragment (case-insensitive).

### `.lookup <kind> <text>`

content searches.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `kind` — What to search.
- `query` — Case-insensitive name fragment.

### `.modify <stat> <amount>`

one of the 23 stat / resistance / combat-rating leaves (`strength`, `agility`, `stamina`, `intellect`, `spirit`, `armor`, `holyresist`, `fireresist`, `natureresist`, `frostresist`, `shadowresist`, `arcaneresist`, `ap`, `rangeap`, `spellpower`, `crit`, `spellcrit`, `meleehaste`, `rangehaste`, `spellhaste`, `block`, `dodge`, `parry`). Each strips its QA spell's aura and re-casts it with `amount` as the base points; an `amount` of `0` only strips.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `stat` — Which leaf, and so which `ModSpells` spell.
- `amount` — The aura amount. `0` removes the aura instead of applying one.

### `.modify aspeed <rate>`

(0.1–10.0) — sets walk, run, swim and back-walk at once.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `rate` — The all-speeds multiplier.

### `.modify bwalk <rate>`

(0.1–10.0) — back-walk speed.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `rate` — Back-walk-speed multiplier.

### `.modify drunk <0-100>`

inebriation level.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `value` — 0–100 drunkenness.

### `.modify energy <value>`

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `value` — New current and maximum energy.

### `.modify faction <template>`

the unit's faction template.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `template` — `FactionTemplate.dbc` id.

### `.modify gender <male|female>`

swaps the player's gender byte and native display model.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `female` — `true` for female, `false` for male.

### `.modify honor <amount>`

grants honor points.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `amount` — Honor points to add (negative removes).

### `.modify hp <value>`

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `value` — New current and maximum health.

### `.modify mana <value>`

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `value` — New current and maximum mana.

### `.modify money <delta>`

(copper; negative takes)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `delta` — Copper to add (or remove when negative).

### `.modify morph <display>`

overrides the selected unit's model. `.morph <display>` is the same command under a shorter name.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `display` — `CreatureDisplayInfo.dbc` id.

### `.modify mount [fast|slow]`

casts a random unusual mount on the selected player (yourself when nothing is selected). The pool is the mounts of the asked speed — by default the fastest the target's level rides, `fast` from 60 and `slow` from 40, else a slow novelty one — for their faction, rarer the higher your security level.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `speed` — Which speed of mount the pool holds.

### `.modify rage <value>`

(rage ×10 raw)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `value` — New current and maximum rage (display value; stored ×10).

### `.modify rep <faction> <standing>`

sets the standing toward a faction.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `faction` — Faction id.
- `standing` — Absolute standing to set.

### `.modify scale <scale>`

(0.1–10.0)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `scale` — Model scale.

### `.modify speed <rate>`

(0.1–10.0)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `rate` — Run-speed multiplier.

### `.modify standstate <id>`

the stand state byte.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `state` — `UnitStandStateType` value.

### `.modify swim <rate>`

(0.1–10.0)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `rate` — Swim-speed multiplier.

### `.modify tp <points>`

free talent points.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `points` — The free-talent-point count.

### `.mount <display>`

mounts the GM on a creature model; `0` mounts nothing. Getting on cancels the auras that end on mounting. A shorthand for `.gm mountup <displayid>` that skips its display-id check.

**Arguments:**

- `display` — `CreatureDisplayInfo.dbc` id.

### `.mute <player> <minutes>`

mutes the target's account for `minutes`.

**Arguments:**

- `name` — A character name on the account to mute.
- `minutes` — Mute duration in minutes.

### `.notify <text>`

a red center-screen notice to every online player.

**Arguments:**

- `text` — The notice text.

### `.npc add <entry>`

spawns and persists.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `entry` — `creature_template` entry.

### `.npc additem <item> [maxcount] [incrtime]`

(selection) — adds a row to the selected creature's `npc_vendor` list, live and on disk.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `item` — `item_template` entry (a bare id or a chat item link).
- `max_count` — Limited stock (`0` = unlimited); requires a non-zero `incrtime`.
- `incr_time` — Seconds per restock step (`0` = never restocks); requires a non-zero `maxcount`.

### `.npc addweapon`

a faithful no-op: classic's handler is commented out and returns true.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc aiinfo`

(selection) — prints the creature's script name and spell-list id.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc allowmove`

toggles the server-wide creature-movement switch.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc changeentry <entry>`

(selection) — re-templates the creature in place, keeping its guid.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `entry` — The `creature_template` entry to become.

### `.npc changelevel <level>`

(selection)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `level` — New level.

### `.npc delete`

(selection) — despawns and removes the spawn row.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc delitem <item>`

(selection) — removes a row from the selected vendor's `npc_vendor` list, live and on disk.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `item` — `item_template` entry (a bare id or a chat item link).

### `.npc despawn`

(selection) — despawns the creature.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc evade`

(selection) — forces the creature to evade home.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc factionid <id>`

(selection) — sets the creature's faction template.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `faction` — `FactionTemplate.dbc` id.

### `.npc flag <flags>`

(selection) — sets `npcflags`.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `flags` — The `npcflags` bitmask.

### `.npc follow`

(selection) — the creature follows the GM.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc formation info`

(selection) — the formation the selected creature stands in: current shape, spread, master movement, options, comment and the slot map.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc formation reset`

(selection) — puts the formation's shape back to its `spawn_group_formation` template.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc formation switch <shape>`

(selection) — re-shapes the live formation.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `shape` — `SpawnGroupFormationType`: 0 random … 6 circle the leader.

### `.npc group info`

(selection) — the selected creature's spawn group: id, name, whether the creature holds the formation master slot, and the group's live membership.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc info`

(selection)

_Some forms of this command require a higher security tier (see arguments)._

### `.npc move`

(selection) — relocates the spawn to the GM's position.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc name`

a faithful no-op: classic's handler is commented out.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc playemote <emote>`

(selection) — plays a one-shot emote.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `emote` — The `Emote.dbc` id.

### `.npc say <text>`

(selection)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `text` — The line to speak.

### `.npc setmodel <display>`

(selection)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `display` — `CreatureDisplayInfo.dbc` id.

### `.npc setmovetype <0|1|2>`

(selection) — idle / random / waypoint.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `kind` — `MovementGeneratorType`: 0 idle, 1 random, 2 waypoint.

### `.npc showloot`

(selection) — prints the creature's current loot.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc spawndist <dist>`

(selection) — the wander radius.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `dist` — Wander radius in yards.

### `.npc spawntime <secs>`

(selection) — the respawn delay.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `secs` — Respawn delay in seconds.

### `.npc spelllist`

(selection) — prints the creature's data-driven spell list.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc subname`

a faithful no-op: classic's handler is commented out.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc tame`

(selection) — tames the selected beast as the GM's pet.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc tempspawn <entry> <secs>`

summons a timed creature at the GM.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `entry` — `creature_template` entry.
- `secs` — Despawn timer in seconds.

### `.npc textemote <text>`

(selection)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `text` — The emote line.

### `.npc threat`

(selection) — prints the creature's threat list.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc unfollow`

(selection) — stops the creature following.

_Some forms of this command require a higher security tier (see arguments)._

### `.npc whisper <player> <text>`

(selection) — the creature whispers to a named player.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `player` — The recipient player's name.
- `text` — The whispered line.

### `.npc yell <text>`

(selection)

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `text` — The line to yell.

### `.recall`

teleports the caller back to their pre-teleport position.

### `.saveall`

persists every online player on every map. World-routed.

### `.send items <player> "subject" "body" <item>[:<count>]`

mails a character a freshly created stack. Classic's `MAX_MAIL_ITEMS` is 1, so exactly one item may be attached and a count over the item's stack size is refused rather than split.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `player` — The receiving character's name.
- `subject` — The mail subject (quoted on the command line).
- `body` — The mail body (quoted on the command line).
- `entry` — The `item_template` entry to create.
- `count` — How many to put in the stack.

### `.send mail <player> "subject" "body"`

posts a bodied GM letter to a character, online or offline.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `player` — The receiving character's name.
- `subject` — The mail subject (quoted on the command line).
- `body` — The mail body (quoted on the command line).

### `.send mass items <racemask> "subject" "body" <item>[:<count>]`

mails a freshly created stack to every character of the named races. As with `.send items`, classic's `MAX_MAIL_ITEMS` is 1, so exactly one item may be attached.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `race_mask` — The `1 << (race - 1)` bit mask of receiving races.
- `mask_name` — What the mask was typed as, echoed in the confirmation.
- `subject` — The mail subject (quoted on the command line).
- `body` — The mail body (quoted on the command line).
- `entry` — The `item_template` entry to create.
- `count` — How many to put in the stack.

### `.send mass mail <racemask> "subject" "body"`

queues the same letter to every character of the named races, online or offline. `racemask` is one of `human`, `orc`, `dwarf`, `nightelf`, `undead`, `tauren`, `gnome`, `troll`, `alliance`, `horde`, `all`, or a raw numeric mask. The send is paced by `MassMailer.SendPerTick`, so a realm-wide mailing lands over several seconds rather than in one tick.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `race_mask` — The `1 << (race - 1)` bit mask of receiving races.
- `mask_name` — What the mask was typed as, echoed in the confirmation.
- `subject` — The mail subject (quoted on the command line).
- `body` — The mail body (quoted on the command line).

### `.send mass money <racemask> "subject" "body" <copper>`

mails the given copper to every character of the named races.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `race_mask` — The `1 << (race - 1)` bit mask of receiving races.
- `mask_name` — What the mask was typed as, echoed in the confirmation.
- `subject` — The mail subject (quoted on the command line).
- `body` — The mail body (quoted on the command line).
- `money` — How much copper to attach; must be positive.

### `.send message <player> <text>`

pops the text on an online character's screen as an area-trigger message, followed by the red administrator banner.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `player` — The receiving character's name.
- `text` — The message text.

### `.send money <player> "subject" "body" <copper>`

mails a character the given copper.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `player` — The receiving character's name.
- `subject` — The mail subject (quoted on the command line).
- `body` — The mail body (quoted on the command line).
- `money` — How much copper to attach; must be positive.

### `.summon <name>`

(alias `.namego`) — brings the player to the GM.

**Arguments:**

- `name` — The target character's name.

### `.taxicheat <on|off>`

offers every flight path for the rest of the session without learning any of them; `off` only lifts the override and leaves the character's discovered nodes untouched.

**Arguments:**

- `on` — `true` offers every node.

### `.tele <name>`

a `game_tele` location.

**Arguments:**

- `name` — The location name (case-insensitive).

### `.tele group <name>`

teleport every member of the caller's group to a `game_tele` location.

**Arguments:**

- `name` — The location name (case-insensitive).

### `.tele name [player] <location>`

teleports another character, online or offline, to a `game_tele` location. An offline character's saved position is rewritten in place.

**Arguments:**

- `player` — The character to move; `None` moves the caller's selection (or the caller).
- `name` — The location name (case-insensitive).

### `.unmute <player>`

clears the target account's mute.

**Arguments:**

- `name` — A character name on the account to unmute.

### `.whispers <on|off>`

toggles whether the caller accepts whispers from non-GMs.

**Arguments:**

- `on` — `true` to accept whispers, `false` to block them.

## Game Master (`security_level` 2)

### `.bags`

grants the four standard bags to the caller.

### `.bg start`

ends the warmup immediately so the match begins.

### `.bg stop`

force-ends the match with no winner.

### `.bot <op> <name>`

run one operator factory action (gear/equip/upgrade/train/food/drink/ potions/consumables/reagents/prepare/enchants/ammo/pet/levelup, and their quality variants) on the named online bot.

**Arguments:**

- `op` — Which factory action to run.
- `name` — The bot character's name (resolved to a guid on the manager thread).

### `.bot add <name>`

log the named bot into the world on demand.

### `.bot ahbot <stats|update|expire|<itemId>>`

drive the server-side AuctionHouseBot. The raw subcommand tail travels to the manager thread, which owns the AHbot state/store.

### `.bot always <name>`

toggle "offline player ai" on the named character: it stays logged in as a bot regardless of the population target, persisted across restarts. A player's own character plays as a bot whenever its owner is not playing it, and steps aside when they log it in.

**Arguments:**

- `name` — The character's name (resolved on the manager thread).

### `.bot init <name>`

/ `.bot random <name>` — trigger a full gear/spell factory re-roll on the named online bot (the manager's `Randomize`).

### `.bot list`

list the currently-online bots back to the commander.

### `.bot remove <name>`

log the named online bot out.

### `.bot self`

(and `.bot self login`) — toggle bot AI on the commander's own live character. Unlike the other sub-commands it targets the issuing player (not a named server bot) and is handled in-map by the bot host. `persist` (the `login` suffix) also stores the choice so the AI re-attaches automatically the next time the player logs in.

**Arguments:**

- `persist` — `.bot self login` — persist the self-bot so it re-attaches on the next login.

### `.character rename [$name]`

flags the selected or named character for a forced rename, so the character screen offers them a new name at their next login. Works on an offline name.  With no name the target is the current selection (the issuer when nothing is selected)

**Arguments:**

- `name` — The character to flag. Omit to act on the current selection.

### `.character reputation [$name]`

dumps every faction the target has a standing with: the faction id and name, the visible/at-war/hidden flags it carries, and the current rank plus the raw standing. With no name the target is the current selection, falling back to the issuer. The target must be online — the standings live on the in-memory character.

**Arguments:**

- `name` — The character to dump. Omit to act on the current selection.

### `.combat stop`

(selection or self) — drops combat.

### `.demorph`

(selection or self) — restores the native model.

### `.event <id>`

details of one game event (description, active state, occurrence/length).

**Arguments:**

- `id` — The `game_event` id.

### `.event list [all]`

lists the currently active game events, or with `all` every valid event with its active/inactive state.

**Arguments:**

- `all` — Pass the literal `all` to list inactive events too, not just the running ones.

### `.event start <id>`

force-starts a game event server-wide.

**Arguments:**

- `id` — The `game_event` id.

### `.event stop <id>`

force-stops a game event server-wide.

**Arguments:**

- `id` — The `game_event` id.

### `.gobject activate <guid>`

toggles the object's state (open/close, on/off).

**Arguments:**

- `guid` — The spawn's low guid.

### `.gobject add <entry>`

spawns and persists.

**Arguments:**

- `entry` — `gameobject_template` entry.

### `.gobject delete <guid>`

**Arguments:**

- `guid` — The spawn's low guid.

### `.gobject despawn <guid>`

removes the object from the map without deleting its spawn row (it returns on the next reload).

**Arguments:**

- `guid` — The spawn's low guid.

### `.gobject move <guid> [x y z]`

repositions the object (to the GM if no coords given).

**Arguments:**

- `guid` — The spawn's low guid.
- `pos` — The destination, or `None` to use the GM's position.

### `.gobject near [dist]`

lists the *spawn table* rows within `dist` yards of the GM (default 10), nearest first, each with its spawn-group id and whether it is in the world right now. A row marked not spawned exists in the database but is despawned or waiting out a respawn timer, which is exactly what `.gobject nearspawned` cannot show you.

**Arguments:**

- `distance` — Search radius in yards.

### `.gobject nearspawned [dist]`

lists the game objects actually *in the world* within `dist` yards of the GM (default 10), each with its spawn-group id. The difference from `.gobject near` is the source: this one walks the grid, so a database spawn that is despawned right now does not appear.

**Arguments:**

- `distance` — Search radius in yards.

### `.gobject respawn <guid> [seconds]`

raises a despawned object. An already-spawned object is left alone; a spawned-by-default one comes straight back; a script-spawned one is refused without the `seconds` up-time.

**Arguments:**

- `guid` — The spawn's low guid.
- `despawn_secs` — The up-time for a script-spawned object, in seconds.

### `.gobject target [entry]`

details of the nearest loaded object (optionally filtered by entry).

**Arguments:**

- `entry` — Restrict to this `gameobject_template` entry, if given.

### `.gobject turn <guid> [orientation]`

reorients the object (to the GM's facing if omitted).

**Arguments:**

- `guid` — The spawn's low guid.
- `orientation` — The new orientation in radians, or `None` to use the GM's facing.

### `.guid`

(selection) — the selected unit's guid.

### `.guild create [$player] "guildname"`

found a guild led by the target.

**Arguments:**

- `player` — The character who becomes its guild master; omitted means your selection, else yourself.
- `guild` — The new guild's name, in quotes.

### `.guild delete "guildname"`

disband the named guild.

**Arguments:**

- `guild` — The guild to disband, in quotes.

### `.guild invite [$player] "guildname"`

add a character to the named guild.

**Arguments:**

- `player` — The character to add; omitted means your selection, else yourself.
- `guild` — The guild to add them to, in quotes.

### `.guild rank [$player] <rank>`

set a character's rank in their own guild.

**Arguments:**

- `player` — The character whose rank changes; omitted means your selection, else yourself.
- `rank` — The new rank index; `0` is guild master and hands leadership over, demoting the old master to officer.

### `.guild uninvite [$player]`

remove a character from whichever guild they belong to.

**Arguments:**

- `player` — The character to remove; omitted means your selection, else yourself.

### `.honor add <amount>`

adds `amount` rank points to the selected player's stored honor and recomputes their standing.

**Arguments:**

- `amount` — Rank points to add (negative removes).

### `.honor addkill`

the caster is rewarded as if they alone had killed the selected unit: an enemy player not trivial to the caster's level is an honorable kill, a racial leader pays its fixed honor, an enemy civilian is a dishonorable kill, and anything else (a same-team player, an Honorless Target) pays nothing. The caster's group gets nothing.

### `.honor show`

(selection or self) — prints the target's honor standing.

### `.honor update`

recomputes the selected player's yesterday/last-week honor from the dated log.

### `.itemmove <src> <dst>`

moves an item between two backpack slots.

**Arguments:**

- `src` — Source slot in the backpack.
- `dst` — Destination slot in the backpack.

### `.kick <player>`

disconnects an online player.

**Arguments:**

- `name` — The character name to kick.

### `.lookup account <email|ip|name> <pattern> [limit]`

the accounts whose email, last logon IP or username contains `pattern`, newest logon first, each with its in-world character (or `[OFFLINE]`); `.lookup account all` lists every account that ever logged on, up to 1000.

**Arguments:**

- `by` — Which account field `pattern` is matched against.
- `pattern` — The fragment (empty for `all`); an account name is already upper-cased.
- `limit` — At most this many accounts (`100` unless given, `1000` for `all`).

### `.lookup player <account|email|ip> <pattern> [limit]`

every character of the accounts whose username, email or last logon IP contains `pattern`, at most `limit` characters in all.

**Arguments:**

- `by` — Which account field `pattern` is matched against.
- `pattern` — The fragment; an account name is already upper-cased.
- `limit` — At most this many characters (`100` unless given).

### `.loot stats [<store> <id>] [rolls]`

rolls a loot table `rolls` times (default 100000) and reports how often each item dropped. With a creature selected the store and id come from that creature's `LootId`; otherwise both are required.

**Arguments:**

- `store` — Which loot store to roll, `None` to take the selected creature's creature-loot id.
- `id` — The loot template id, `None` to take the selected creature's `LootId`.
- `rolls` — How many simulated rolls to run.

### `.morph <display>`

(selection or self) — overrides the model.

**Arguments:**

- `display` — `CreatureDisplayInfo.dbc` id.

### `.pet levelloyalty [count]`

raises the caller's active hunter pet `count` loyalty ranks (default 1), stopping at Best Friend.

**Arguments:**

- `count` — How many loyalty ranks to grant.

### `.pinfo [name]`

account/level/zone readout for the selected or named player.

**Arguments:**

- `name` — An optional character name (defaults to the selection / self).

### `.pool <id>`

one pool in full: its limit, its mother pool if it is nested, and every member (creature and game object) with its roll chance and whether it is spawned right now.

**Arguments:**

- `id` — The `pool_template` id.

### `.pool list`

lists the map's pools with their limit and spawned count.

### `.pool spawns <id>`

lists the currently spawned members of a pool.

**Arguments:**

- `id` — The `pool_template` id.

### `.repairitems`

### `.trigger [<id>]`

prints one `AreaTrigger.dbc` volume: where it is, how far away, its tavern/quest flags, and — when `areatrigger_teleport` has a row for it — the destination and every level/item/quest requirement it gates on. With no id it picks the nearest trigger on the caller's map.

**Arguments:**

- `id` — `AreaTrigger.dbc` id, or `None` for "the nearest one on this map".

### `.trigger active`

every area-trigger volume the caller is standing inside, geometry and all.

### `.trigger near [distance]`

the area triggers, and the teleport *destinations* of area triggers, within `distance` yards (2D) of the caller on this map.

**Arguments:**

- `distance` — Search radius in yards (default 10).

### `.waterwalk <on|off>`

(selection or self) — toggles water walking on the unit.

**Arguments:**

- `on` — `true` to walk on water, `false` to stop.

### `.wp`

(selection) — the creature's waypoint path readout (inspection only).

### `.wp add [dbGuid [pathId [origin]]]`

inserts a node after the selected marker, or appends to the named path when nothing is selected.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `db_guid` — The spawn whose path to append to, when no marker is selected.
- `path_id` — The path id (entry origin only).
- `origin` — The path origin: `1` guid, `2` entry. Anything else is refused.

### `.wp export <file> [dbGuid [pathId [origin]]]`

writes the path out as SQL.

_Some forms of this command require a higher security tier (see arguments)._

**Arguments:**

- `file` — The destination file NAME. Resolved inside the configured export directory; a name with a separator, a `..` or an absolute path is refused.
- `db_guid` — The spawn whose path to export, when no marker is selected.
- `path_id` — The path id (entry origin only).
- `origin` — The path origin: `1` guid, `2` entry.

### `.wp modify <sub>`

edits the node under the selected marker.

_Some forms of this command require a higher security tier (see arguments)._

### `.wp show first`

one marker at the path's first node. Deliberately does NOT clear the existing set, unlike `on`: it adds a marker to markers already standing.

### `.wp show info`

prints the selected MARKER's own node: its path, node id, wait time, script id and facing. Requires a marker selected, not a creature.

### `.wp show last`

one marker at the path's last node. Same non-clearing behaviour as `first`.

### `.wp show off`

clears the selected creature's markers.

### `.wp show on`

a marker on every node of the selected creature's path, replacing any already standing. The markers are what the editing leaves select against.

## Administrator (`security_level` 3)

### `.additem <entry|[link]> [count]`

**Arguments:**

- `entry` — `item_template` entry.
- `count` — Stack count (default 1); negative removes rather than adds.

### `.additemset <id>`

grants every item belonging to an item set.

**Arguments:**

- `set_id` — The `item_template.itemset` id.

### `.auction`

opens the auction window on the caller's OWN faction house with no auctioneer NPC present, and clears any `.auction alliance|horde|goblin` override.  The reference spells this as the `""`-named row of `auctionCommandTable`: a real leaf whose name is the empty string, reached by the bare command.

### `.auction alliance`

view the Alliance house: access mode `-1` (enemy) for a Horde caller, `0` (own) for an Alliance one, then the self-addressed window.

### `.auction goblin`

access mode `1` (neutral), which resolves to house 7 for either faction.

### `.auction horde`

the mirror of `Self::Alliance`.

### `.auction item (alliance|horde|goblin) item[:count] price [buyout] [short|long|verylong]`

posts a **sellerless** listing conjured from nothing, split into as many auctions as the stack size needs.

**Arguments:**

- `house` — Which house the listing goes to.
- `entry` — The `item_template` entry to conjure.
- `count` — How many units to list in total (split into max-stack lots).
- `price` — The starting bid for each lot.
- `buyout` — The buyout for each lot (`0` = none).
- `etime_secs` — The listing lifetime in seconds — `MIN_AUCTION_TIME` (2 h) times 1 (`short`), 2 (`long`) or 4 (`verylong`, and the default).

### `.aura <spell>`

(selection or self)

**Arguments:**

- `spell` — Spell whose aura effects apply.

### `.bank`

opens the caller's own bank window.

### `.cast <spell> [triggered]`

you cast the spell at the current selection (yourself if none): a full cast with its checks, cast bar and cost, unless `triggered`.

**Arguments:**

- `spell` — The spell id to cast.
- `triggered` — The literal `triggered` suffix: cast with no cost, cast time or requirement checks.

### `.cast back <spell> [triggered]`

the SELECTED CREATURE turns to face you and casts the spell AT you.

**Arguments:**

- `spell` — The spell id the creature casts.
- `triggered` — The literal `triggered` suffix: cast with no cost, cast time or requirement checks.

### `.cast dist <spell> <dist> [triggered]`

you cast the spell at a ground point `dist` yards straight ahead.

**Arguments:**

- `spell` — The spell id to cast.
- `distance` — How far ahead the ground point sits.
- `triggered` — The literal `triggered` suffix: cast with no cost, cast time or requirement checks.

### `.cast self <spell> [triggered]`

the SELECTED UNIT casts the spell on ITSELF (you, when nothing is selected).

**Arguments:**

- `spell` — The spell id the selected unit casts on itself.
- `triggered` — The literal `triggered` suffix: cast with no cost, cast time or requirement checks.

### `.cast target <spell> [triggered]`

the SELECTED CREATURE turns to face you and casts the spell at its OWN current victim.

**Arguments:**

- `spell` — The spell id the creature casts at its victim.
- `triggered` — The literal `triggered` suffix: cast with no cost, cast time or requirement checks.

### `.character deleted delete <$search>`

removes the matching soft-deleted characters from the database for good; there is no undo. `search` is a guid or part of the deleted name, and unlike `list` it is required, so a bare command cannot wipe every deleted character.  Operator-only (`SEC_CONSOLE`): run it through `mangos-admin`, not from chat.

**Arguments:**

- `search` — A guid, or a substring of the deleted name.

### `.character deleted list [$search]`

lists the soft-deleted characters (`CharDelete.Method = 1`) still sitting in the database, with the guid, the name they had, the account that owned it and when it was deleted. `search` is either a guid or part of the deleted name; with no search every deleted character is listed. Over 100 matches is refused rather than listed.  Operator-only (`SEC_CONSOLE`): run it through `mangos-admin`, not from chat.

**Arguments:**

- `search` — A guid, or a substring of the deleted name. Omit to list every deleted character.

### `.character deleted old [$days]`

runs the `CharDelete.KeepDays` sweep now, removing every character soft-deleted more than `days` ago. Omitted, `days` is the configured `KeepDays`; `0` removes every soft-deleted character regardless of age.  Operator-only (`SEC_CONSOLE`): run it through `mangos-admin`, not from chat.

**Arguments:**

- `days` — How many days of soft-deleted characters to keep. `None` uses `CharDelete.KeepDays`.

### `.character deleted restore <$search> [$newname [$newaccount]]`

puts soft-deleted characters back. With only a search string every match is restored under its original name and account; a `newname` (and optionally a `newaccount`) may be given only when the search matched exactly one character. A restore is skipped when the destination account already has ten characters or the name is taken in the meantime.

**Arguments:**

- `search` — A guid, or a substring of the deleted name.
- `new_name` — Restore under this name instead of the original. Only legal for a single match.
- `new_account` — Restore onto this account instead of the original. Only legal with `new_name`.

### `.cometome`

the selected creature walks to the GM (a movement, not a teleport).

### `.cooldown [spell]`

clears one or all.

**Arguments:**

- `spell` — A single spell to clear (`None` = all).

### `.cooldown clearclientside`

re-sends the selected PLAYER's cooldown clears to their client WITHOUT touching the server's own timers, so a client that has drifted out of step is resynchronised.

### `.cooldown list`

dumps the selected unit's live cooldowns (global, per-spell and per-category) with the time left on each.

### `.damage <amount>`

(selection) — deals raw damage.

**Arguments:**

- `amount` — Damage to deal.

### `.die`

(selection or self)

### `.distance`

(selection) — reports the distance to the selected unit.

### `.explorecheat <on|off>`

reveals or hides the whole map.

**Arguments:**

- `on` — `true` reveals every area.

### `.gm [on|off]`

toggles GM mode (invulnerable, ignored by aggro, cannot enter combat); bare `.gm` reports the current state.

**Arguments:**

- `on` — `Some(state)` to set, `None` to report.

### `.gm chat [on|off]`

the `<GM>` chat badge (`PLAYER_EXTRA_GM_CHAT`). Distinct from `.gm` mode: it changes nothing but how the caster's chat lines are tagged. Bare reports the current state.

**Arguments:**

- `on` — `Some(state)` to set, `None` to report.

### `.gm fly [on|off]`

flight. Vanilla 1.12 has no flight opcode, so this is a faithful no-op that reports it is unavailable (classic's own handler is a `[-ZERO]` stub).

**Arguments:**

- `on` — The requested state (ignored — flight is unsupported on the 1.12 wire).

### `.gm ingame`

lists the GMs currently online.

### `.gm list`

lists every account with a GM security level.

### `.gm mountup [<displayid>|target|fast|slow]`

mounts the GM: on an explicit display id (one `CreatureDisplayInfo.dbc` knows, else "Incorrect values."), on the selected creature's model (else "No creatures found!"), or — bare, `fast` or `slow` — on a random unusual mount, as `.modify mount` does for a selected player.

**Arguments:**

- `source` — Where the mount display id comes from.

### `.gm setview`

binds the GM's camera to the selected unit (self if nothing is selected resolves to an error).

### `.gm unkillable [on|off]`

death prevention: the caster still fights and takes damage, but no blow can drop them below 1 HP (an INSTAKILL still kills them). Distinct from `.gm` mode, which removes the GM from combat entirely. Bare reports the current state.

**Arguments:**

- `on` — `Some(state)` to set, `None` to report.

### `.gm visible [on|off]`

hides the GM from ordinary players (they get an object-destroy); other GMs still see them, and hiding forces GM mode on. Bare reports the current state.

**Arguments:**

- `on` — `Some(true)` to be visible, `Some(false)` to hide, `None` to report.

### `.go next [<guid> <isgo>]`

teleport to the next spawn by db guid. With no args it continues from the caller's last `.go creature`/`.go object`/`.go next` cursor; with `<guid> <isgo>` it seeds the cursor (`isgo` non-zero = a game object) and scans from there.

**Arguments:**

- `cursor` — `Some((guid, is_gameobject))` to seed the cursor, `None` to continue from the last one.

### `.hidearea <area>`

clears an area's exploration bit for the caller.

**Arguments:**

- `area` — `AreaTable.dbc` id.

### `.instance listbinds`

the selected player's (else the caller's) instance binds, their own section then their group's, each followed by its count.

### `.instance savedata`

writes the caller's map's instance-script state to the database now.

### `.instance stats`

the five realm-wide instance counters.

### `.instance unbind <all|mapid>`

drops the selected player's (else the caller's) own binds, never the copy they are standing in.

**Arguments:**

- `map` — The map id to unbind from, e.g. `.instance unbind 33`. `None` is the `all` form, which `all` selects — as do its prefixes `a` and `al`.

### `.kill`

(selection) — kills the selected unit outright.

### `.learn <spell>`

**Arguments:**

- `spell` — Spell id to teach.

### `.levelup [levels]`

**Arguments:**

- `levels` — Levels to add (default 1); negative lowers the level.

### `.link add <master_guid> <flag>`

links the selection to `master`, if no link exists yet.

**Arguments:**

- `master` — The master spawn's `creature.guid`.
- `flags` — The `CreatureLinkingFlags` mask to store.

### `.link check <master_guid>`

prints the link in BOTH directions, read-only.

**Arguments:**

- `master` — The other spawn's `creature.guid`.

### `.link edit <master_guid> <flag>`

ORs `flag` into an existing link, deletes the link when `flag` is 0, or inserts one when none existed.

**Arguments:**

- `master` — The master spawn's `creature.guid`.
- `flags` — The flag mask to OR in; `0` deletes the link.

### `.link remove <master_guid>`

drops the selection's link to `master`.

**Arguments:**

- `master` — The master spawn's `creature.guid`.

### `.link toggle <master_guid> <flag> <toggle>`

adds (`toggle = 0`) or removes (`toggle` non-zero) `flag` on an existing link.

**Arguments:**

- `master` — The master spawn's `creature.guid`.
- `flags` — The flag mask to add or remove.
- `remove` — `0` adds the flags, anything else removes them.

### `.linkgrave <id> [alliance|horde]`

links a graveyard to the caller's current zone.

**Arguments:**

- `loc_id` — The `world_safe_locs` id to link.
- `faction` — Faction restriction: `0` any, `469` alliance, `67` horde.

### `.list areatriggers`

every area trigger in the caller's area (on a continent) or on the caller's map (anywhere else).

### `.list auras [type]`

the selected unit's auras. With no argument it prints every holder effect and then the by-type index; with one, only that aura type's list.

**Arguments:**

- `aura_type` — `SPELL_AURA_*` type, or `0` for "all of them".

### `.list creature <id> [scope] [count]`

where a creature entry is spawned, nearest first, with per-scope totals.

**Arguments:**

- `id` — `creature_template` entry.
- `scope` — How far out to report.
- `count` — Maximum rows printed (default 200).

### `.list item <id> [count]`

who owns an item entry: in bags, in the mail, and on the auction house.

**Arguments:**

- `id` — `item_template` entry.
- `count` — Maximum rows printed across the three sources (default 10).

### `.list object <id> [scope] [count]`

the gameobject twin of `Creature`(Self::Creature).

**Arguments:**

- `id` — `gameobject_template` entry.
- `scope` — How far out to report.
- `count` — Maximum rows printed (default 200).

### `.list talents`

the selected player's known talent-rank spells and the points they cost.

### `.los`

(selection) — reports whether the caster has line of sight to the selected unit.

### `.maxskill`

raises every known skill to its cap for the level.

### `.neargrave`

reports the nearest linked graveyard to the caller.

### `.quest add <id>`

**Arguments:**

- `quest` — Quest id.

### `.quest complete <id>`

**Arguments:**

- `quest` — Quest id.

### `.quest remove <id>`

**Arguments:**

- `quest` — Quest id.

### `.quest start <id>`

adds the quest AND fires the accept script on the selected giver, the way a live accept does. A test affordance with no reference counterpart (`.quest add` passes a null giver), for exercising quest-accept scripts through the headless client harness.

**Arguments:**

- `quest` — Quest id.

### `.reset all <spells|talents>`

arms that reset for EVERY character on the realm, online or not, to be paid at their next login.

**Arguments:**

- `case` — `spells` or `talents`, spelled in full — the reference refuses abbreviations on purpose ("Command specially created as single command to prevent using short case names") and names what was typed back in its refusal, so the case reaches the handler unvalidated.

### `.reset honor [player name]`

clears all honor progress and the dated log.

**Arguments:**

- `name` — The character to reset; must be online. Omitted, it is the selected player.

### `.reset level [player name]`

sets the character back to the configured start level.

**Arguments:**

- `name` — The character to reset; must be online. Omitted, it is the selected player.

### `.reset mods`

strips every `.modify` QA stat aura from the selected unit (a creature counts).

### `.reset spells [player name]`

unlearns the whole spellbook and relearns the class/race defaults plus the quest-rewarded spells.

**Arguments:**

- `name` — The character to reset. Omitted, it is the selected player (the issuer when nothing is selected); offline, the relearn is deferred to their next login.

### `.reset stats [player name]`

re-initialises stats for the current level.

**Arguments:**

- `name` — The character to reset; must be online. Omitted, it is the selected player.

### `.reset talents [player name]`

wipes talents and refunds the points.

**Arguments:**

- `name` — The character to reset. Omitted, it is the selected player (the issuer when nothing is selected); offline, the wipe is deferred to their next login.

### `.reset taxinodes [player name]`

throws the discovered flight map away and re-seeds the race's starting nodes.

**Arguments:**

- `name` — The character to reset. Omitted, it is the selected player (the issuer when nothing is selected); offline, the re-seed is deferred to their next login.

### `.respawn`

respawns nearby dead creatures.

### `.revive`

### `.scourge <on|off>`

arms or stops the Scourge Invasion world event (the six zone attack timers + the Mouth of Kel'Thuzad orchestration).

**Arguments:**

- `on` — `true` to start the invasion, `false` to stop it.

### `.setskill <skill> <value> [max]`

**Arguments:**

- `skill` — Skill line id.
- `value` — New current value.
- `max` — New cap (defaults to the current one).

### `.showarea <area>`

lights an area's exploration bit for the caller.

**Arguments:**

- `area` — `AreaTable.dbc` id.

### `.stable`

opens the caller's own stable window.

### `.tele add <name>`

records the caller's exact position as a new `game_tele` row under `name`. Writes to the content database.

**Arguments:**

- `name` — The new location's name (refused if a location already matches it).

### `.tele del <name>`

deletes the `game_tele` row whose name matches exactly (no prefix match, unlike the lookup). Writes to the content database.

**Arguments:**

- `name` — The location name (case-insensitive, but exact).

### `.tickets queue <on|off>`

opens or closes the in-game help-ticket queue. While closed the client's help window reports the queue unavailable and every create/update/read/abandon is refused; the switch is broadcast to everyone online the moment it flips.

**Arguments:**

- `on` — `true` opens the queue, `false` closes it.

### `.unaura <spell>`

(selection or self)

**Arguments:**

- `spell` — Spell whose aura is removed.

### `.unlearn <spell>`

**Arguments:**

- `spell` — Spell id to remove.

### `.wchange <type> <grade>`

forces the caster's zone weather. `type` is a `WeatherType` (0 fine, 1 rain, 2 snow, 3 storm); `grade` is the 0..1 intensity.

**Arguments:**

- `weather_type` — The `WeatherType` value (`0..=3`).
- `grade` — The intensity, clamped to `0.0..=1.0`.

### `.worldstate scourgeinvasion battleswon <count>`

adds `count` (signed) to the defended-zone tally.

**Arguments:**

- `count` — The signed delta; `ExtractInt32`, so negatives are accepted.

### `.worldstate scourgeinvasion show`

prints nothing at all; the reference handler's body is empty.

### `.worldstate scourgeinvasion startzone <id>`

opens an invasion (or capital raid) in the `SIZoneIds` slot right now. The id is signed and is NOT range-checked: the reference's `StartZoneEvent` switch carries its `default:` label on the Azshara case, so anything outside 0-7 invades Azshara.

**Arguments:**

- `zone` — The `SIZoneIds` slot; any value outside 0-7 lands on the `default:` (Azshara) arm.

### `.worldstate scourgeinvasion state <value>`

sets the invasion state (0 disabled, 1 enabled, 2 debug).

**Arguments:**

- `value` — The `SIState` ordinal (`< SI_STATE_MAX`).

### `.worldstate set <id> <value>`

writes one of this map's world-state variables. Both arguments are `ExtractInt32`, so both may be negative.

**Arguments:**

- `id` — The world-state variable id.
- `value` — The value to store.

### `.worldstate variables`

every world-state variable this map holds, id/value/name.

### `.worldstate wareffort counter <index> <value>`

credits `value` turn-ins to War Effort resource `index`.

**Arguments:**

- `index` — The `AQResources` index (`< RESOURCE_MAX`).
- `value` — How many turn-ins to credit.

### `.worldstate wareffort phase [n]`

jumps the War Effort to phase `n`. A missing or non-numeric argument prints the same readout `show` does and stops; it is not a usage refusal.

**Arguments:**

- `phase` — The phase to jump to, or `None` for the readout-only form.

### `.worldstate wareffort show`

the War Effort phase, its countdown in milliseconds and every resource counter.

