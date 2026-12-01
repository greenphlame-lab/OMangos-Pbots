# Auras: one realm, several ways to play

A character settles on one **track**, once, and plays under it for its whole life.

| Track | What it is |
|---|---|
| *(play normally)* | **Not an Aura.** The realm's own configured rates, and this plugin does nothing at all for the character |
| **XP Boost** | An Aura: every reward multiplied by the realm's configured rate |
| **Boost** | **Not an Aura.** Jump to max level with the full kit; afterwards the character carries no Aura |

**Normal is not an Aura.** It is the absence of one, and the record holds an `Option<Aura>` so that "no
Aura" is unrepresentable *as* an Aura — no code path can treat the ordinary case as a special one. Normal
rules mean whatever the server is configured to: the hooks receive each amount with the realm's own
`Rate.*` already applied, and the plugin hands it straight back.

It follows that **XP Boost composes with your rates rather than replacing them**. On a realm running
`Rate.XP.Kill = 2` with `xp_boost.rate` at its default `2.0`, a boosted character earns 4× retail vanilla.
That is the intended reading — "twice what everyone else *here* gets".

The whole feature is a **plugin** (`plugins/ruleset`). Nothing in `world-core` knows what an Aura is; it
only knows that a plugin may change a reward's amount.

## One rate, every category

The XP Boost Aura scales **everything the plugin is handed**, at the same rate:

| Category | Hook |
|---|---|
| Kill, quest and exploration experience | `on_give_xp` |
| Quest money and looted coin | `on_modify_money` |
| Profession, weapon and defense skill-ups | `on_modify_skill_gain` |
| Reputation **gains** | `on_modify_reputation` |

There is deliberately no per-category exception. The categories were split once — experience and quest
gold scaled, weapon skill and reputation and looted coin left alone — and the result was an Aura sold as
"faster" that still made a boosted character grind exactly the same walls, just not the experience bar. A
level is not the only thing a character waits on. One rate over everything is also the only version a
player can predict without reading the source.

A reputation **loss** never scales, and that is the one asymmetry. Standing is the only reward that can
be negative: an Argent Dawn turn-in costs Scourge standing, and killing the wrong faction's guards costs
theirs. Multiplying that would turn a chosen speed-up into a punishment.

Vendor sales are untouched, because the contract never fires `on_modify_money` for one — the enum has
only `loot-coin` and `quest-reward`.

Honor is **not** scaled, though the hook exists (`on_modify_honor`). Vanilla's honor standings are
relative to every other player on the realm, so doubling one character's contribution points is an
advantage taken *from* other players rather than a personal pace. Say so if that is the wrong call for
your realm — it is a one-line hook.

## Running it

```sh
just plugin-deploy ruleset-plugin ruleset_plugin   # build + stage the component
just plugin-install ruleset_plugin                 # register it and hot-reload the running server
```

`plugin-deploy` stages into `data/plugins`, which is where `[plugins] dir` points by default and where the
container image mounts `/data/plugins` — so the same two commands work locally and in a deployment. If a
server has `dir` pointed somewhere else, `plugin-install` loads the component from *there*, and a deploy
looks like it did nothing: the install succeeds against whatever stale `.wasm` that directory holds.

The plugin layer must be enabled in the world config (`[plugins] enabled = true`). Uninstalling drops the
plugin's registry row, which cascades away every character's stored track — so every boosted character
reverts to the realm's own rates and can be offered the choice again. That is deliberate (the alternative
is orphaned state nothing can read), but it is not reversible.

## The menu

**On login at level 1** — i.e. when you create a character — you get the menu. If you close it, the
**boost NPC in each start zone** is the way back to it, and `.ruleset` opens it too. It is not re-offered
on every login: a player who closed it and levelled on is not nagged, and the first thing they earn
settles them with no Aura anyway.

### The rows come from the character, not from who opened the menu

What a menu contains is read from the character's own state, so `.boost` and the login menu show the same
thing for the same character:

| Character | Rows |
|---|---|
| **Fresh** — level 1, nothing earned | Every enabled track: play normally, XP Boost, Boost |
| **Underway** — levelled | XP Boost and Boost to max level |
| **At the level cap** | The BiS and teleport menu — there is no pace left to change and no level left to skip |

Note that experience alone does not identify a fresh character — it counts toward the *next* level and
resets on every level-up, so a level-40 character that just levelled reads as zero earned. The level is
what tells the two apart.

Declining is a fresh-character row only: an unchosen character is *already* playing normally, so there is
nothing for a levelled one to decide.

### Choosing Boost is what unlocks BiS and the teleports

The boost's follow-ups — pre-raid BiS sets, capital and class-trainer teleports — belong to the **Boost
track**. A character that levelled to the cap on its own does not get them by asking: it did not ask to be
handed gear, and offering it to everyone at max level would make every track the boost track in the end.

A **GM** opening `.boost` on a max-level character is the single exception, because it is the only thing
left to grant such a character. That grant is written to the character's record rather than inferred,
since the click that redeems a BiS set arrives as an ordinary gossip select from the character and carries
nothing a re-check could trust. It also bumps the override counter, so it is auditable.

### `.boost` — the GM grant

A GM opens the menu for a character with `.boost`: their **selection** if it is a player, otherwise
themselves. Nothing selected and a creature selected both fall back the same way — a GM with a wolf
targeted means their own character, not the wolf. That is the core's own GM-target convention.

The grant differs from the player's menu in exactly one way: **a settled character is not turned away.**
That is the whole point of the verb. What it *offers* is the same state-derived list above — a GM grant
built from its own track list meant a GM was offered less than the character could actually take.

## Choosing what your realm offers

```sh
mangos-admin plugins config list ruleset_plugin
mangos-admin plugins config set  ruleset_plugin offer.boost false
mangos-admin plugins config set  ruleset_plugin xp_boost.rate 2.5
```

| Setting | Default | What it does |
|---|---|---|
| `offer.xp_boost` | on | Whether the XP Boost Aura is on the menu |
| `offer.boost` | on | Offer the boost — the whole feature |
| `xp_boost.rate` | 2.0 | What XP Boost multiplies by. `1.0` = no change, `2.0` = double, `0.3` = 30% |

There is no setting for playing normally: an operator cannot switch off "play the game as configured".

**`offer.boost` is one switch for the whole boost**, not one per piece — instant max level, the gear, the
maxed skills and reputations, the mount, and the follow-up BiS/teleport menu. Splitting it would invite
configurations nobody wants (a boost that grants max level but makes you grind a profession from 1), and
every combination would be a support question.

Every offer defaults **on**, the boost included. Installing a plugin whose whole purpose is to offer these
tracks is the operator asking for them; shipping one of them off meant a fresh install silently withheld
it, which reads as a broken menu rather than as a policy. An operator who does not want a track switches
it off. A change takes effect immediately (the set hot-reloads every map), and turning every option off
makes the NPC say so rather than showing a blank menu.

## The withdrawn Auras, and what happened to the characters on them

This plugin used to offer **Hardcore** (one life, every resurrection path refused, login blocked) and
**Hardcore Self-Found** (that plus no auction house, trade, or mail carrying gold or items). Both are
gone, along with the permadeath latch, the death announcements and the self-found gates.

A character that took one of them keeps a record naming an Aura this build no longer has a case for, so
the token lands on `Aura::Unknown` via `#[serde(other)]`. That character is therefore:

- **still settled** — never re-offered the choice, because it did choose something,
- **played at the realm's own rates**, since this build will not guess at what its Aura did,
- **alive and able to log in**, because the latch that stopped it is no longer read, and
- **never handed levels or gear** by the boost (`boost::may_boost`), which is the one grant here that
  cannot be taken back. That token may have belonged to an Aura whose entire point was that it must not
  be — so this is the one place to fail closed.

A GM can put such a character on a known Aura with `.ruleset set boosted`, or clear it entirely with
`.ruleset unclaim`, so it is a locked door with a key rather than a dead end. `.ruleset set hardcore` is
**not** accepted: the tracks are gone, not hidden.

Records written under the old shape carry `dead` and `death` fields. Serde ignores them, which matters
more than it looks: a record that stopped parsing would leave its character claimed-but-unreadable, and
that is exactly the state the sentinel exists to keep from becoming a fresh choice.

## The absorbed boost NPC

The boost used to be a separate `boost` plugin, and could not be made safe there: it could be asked to
hand max level and full pre-raid BiS to a character whose whole Aura was that it must not be given
anything. Neither plugin could prevent it — a plugin's KV is scoped to that plugin, so the boost had no
way to ask what Aura a character was on.

It now lives inside this plugin (`plugins/ruleset/src/boost.rs`), which makes that a one-line check. What
the boost *does* is unchanged: the max-level grant, the BiS sets, class spells and proficiencies, maxed
reputations and secondary skills, riding and the racial mount, flavour and attunement quests, the
teleports, and maxing a profession the moment it is learned, and **`.ruleset` and `.boost` are the same
menu**.

### The NPC does not migrate — it is re-created

The ownership ledger is keyed by `(plugin_id, id_kind, logical_name)`, so reusing the logical name
`shroomie` does **not** inherit the old plugin's creature entry: this plugin allocates a fresh one, and
uninstalling `boost_plugin` sweeps the old template out from under anything already placed.

So the migration is: install this plugin, then uninstall `boost_plugin`, then delete any Shroomie placed
by hand against the old entry. Nothing carries over, and nothing needs to — this plugin places its own.

`on_install` spawns one at each of the six character-create positions, which is what makes the plugin
self-sufficient: the menu opens on login, and if a player closes it there is always an NPC standing
where they woke up. The coordinates come from `vanilla.playercreateinfo` rather than being chosen by
hand, because a plugin cannot check terrain and a hand-picked offset can land inside a rock. Six cover
all eight races (gnomes start with dwarves, trolls with orcs). They are ordinary owned spawns: a GM can
move or delete them, and uninstalling removes them.

## The client addon

`client-addons/Ruleset` is **cosmetic only** — a badge naming the character's Aura, and a local `/aura`
readout. Every rule works identically without it.

The server pushes nothing to a client that has not handshaked, so a player without the addon receives
no addon traffic at all.

## How it is enforced

See [`plugins.md`](plugins.md), "Bidirectional hooks", for the mechanism. In short: the amount hooks
(`on_give_xp`, `on_modify_money`, `on_modify_skill_gain`, `on_modify_reputation`) return the value to
grant and chain across plugins in load order. With no ruleset plugin loaded, every one of those paths is
byte-for-byte what it was before the feature existed.

## Verifying a change to this

Unit tests cover the whole rule set (`cd plugins && cargo test -p ruleset-plugin`), and a host-side
`#[ignore]`d test loads the real component and asserts every hook it needs is registered. Neither is
sufficient on its own: a registration that silently stopped means that whole category quietly pays out at
the realm's own rate, and nothing looks broken. The live checks that matter:

1. Escape the first-login menu, relog: the menu comes back and the character is still unchosen (`.ruleset`
   confirms). Then kill a mob: **normal XP**, a message saying the Aura is now permanently Normal, and
   `.ruleset` agrees. Re-open the menu: refused. This is the check that the window closes on the *earn*
   and not on the login.
2. A Normal and a Boosted character side by side, on the same mob, quest, coin pile, craft, weapon swing
   and reputation turn-in: exactly `xp_boost.rate` on every one of them — and **the quest-completion
   window must match the credited amount**. Then a reputation *loss* (an Argent Dawn turn-in): identical
   for both.
3. `.boost` as a GM at level 40: **both** XP Boost and Boost to max level are offered. On a fresh level-1
   character: every enabled track. On a max-level character: the BiS and teleport menu.
4. A character whose record names a withdrawn Aura (`hardcore`): logs in, plays at the realm's own rates,
   is not re-offered the menu, and `.boost` refuses to hand it anything.
5. Restart the server: every record intact. Choose in Elwynn, teleport to Orgrimmar (a different map
   task), same Aura in force with no restart.
