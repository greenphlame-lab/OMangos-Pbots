# Bot Role & Raid Coordination — Design

> Status: **design, not yet built.** Captures the architecture agreed in session on 2026-07-10/11.
> Nothing here is implemented until it is **watched working live**, primitive by primitive. This
> document is the spec the next sessions build up toward.

## 1. Purpose

Player-bots exist for **one reason: to let humans enjoy the game.** Concretely:

- **Ambient life** — make the world feel alive when a human is nearby (overworld only, and only near
  humans; a bot no one can see should cost ~nothing).
- **Group/instance play** — let a human — *including someone who has never played WoW Vanilla* — level
  a character and clear **all** content (dungeons, BGs, raids) by grouping with bots, without knowing
  the content themselves. Bots fill the party, know their jobs, and make the human look good.

This is the whole product. Everything else is out of scope (see §2).

## 2. Scope & non-goals

**In scope**
- A **role system** (assignable, class-flexible) that drives behavior, targeting, gear, coordination,
  and chat.
- A **Game Master (GM) + hive-mind** that assigns roles→slots→targets and coordinates collision-free.
- **Per-boss FSM scripts** in Rust (compiled in, part of the behaviour tree) that encode the tactics.
- **Reliable command primitives** (attack, follow, stay, …) as the verbs everything is built on.
- **Humans as first-class role-holders** — a human can fill any slot; the bots coordinate around them.
- **Narration** — bots announce the plan / assignments / go-signals in chat, and mark targets, so it
  reads like real players.

**Explicitly NOT in scope** (these were built breadth-first, never worked live, and are not wanted):
- Autonomous economy, gathering-to-completion, questing, crafting, AH play.
- Bots running dungeons/raids/BGs **with no human present** — that is pure wasted CPU. Bots are for
  humans; an empty instance gets **zero** bot activity.
- Deep autonomous "player emulation." The intelligence lives in **scripts + the GM**, not in each bot
  trying to think like a person.

**Autonomous overworld** is therefore reduced to: be cheap and plausible near a human, idle otherwise.
It is a separate, low-priority track from the group/raid product below.

## 3. Layered architecture

```
        ┌─────────────────────────────────────────────────────────────┐
        │  Command primitives  (attack, follow, stay, come, pull,      │  the VERBS —
        │  runaway, cast, set-role, mark, …)  — must fire RELIABLY      │  must work first
        └─────────────────────────────────────────────────────────────┘
                                  ▲ executed by
        ┌─────────────────────────────────────────────────────────────┐
        │  Boss FSMs  (Rust, compiled, part of the BT)                 │  the TACTICS —
        │  slot-keyed: LucifronFsm knows what OT1 does & where         │  I author (per your direction)
        └─────────────────────────────────────────────────────────────┘
                                  ▲ reads slot from
        ┌─────────────────────────────────────────────────────────────┐
        │  Hive mind  (shared memory, per raid)                        │  the STATE
        │  slot bindings · target assignments · threat · go-signals ·  │
        │  utility/debuff coverage · heal coverage                     │
        └─────────────────────────────────────────────────────────────┘
                                  ▲ written by
        ┌─────────────────────────────────────────────────────────────┐
        │  Game Master  (per-encounter authority)                      │  the ASSIGNER
        │  binds role-slots→party members by raid order, assigns       │
        │  targets, gates phases/threat                                │
        └─────────────────────────────────────────────────────────────┘
```

Data flow per bot each tick: **read my slot from the hive mind → the boss FSM tells me what that slot
does here → swap to the active-duty gear → execute the primitive(s) → mark/announce as appropriate.**

## 4. Role model

A role is **assigned**, not derived from class. A warrior can be MT, OT, DPS, or DPS+OT.

Roles:
- **Main Tank (MT)** — exactly **one** per raid.
- **Off Tank (OT)** — many.
- **DPS**, **Healer**, and caster specializations (e.g. warlock/mage with utility duties).

Two distinct layers:
- **Capability** — assigned once for the raid ("this bot *can* off-tank"). Stable.
- **Active duty per boss** — decided by the boss script + GM ("on *this* fight, is this OT actually on
  a mob?"). If **yes** → tank gear + tank behavior for the fight/phase. If **no** → the default: **DPS
  gear + DPS behavior.** So the MT is ~always tanking; OTs **float** (tank when the fight needs it, DPS
  otherwise).

**Player-agnostic.** A slot doesn't care whether a **bot or a human** fills it:
- **Bot in a slot** → the FSM drives it automatically.
- **Human in a slot** → the raid-leader bot **tells them their job in chat** ("you're OT1 — tank the
  adds by the wall"); the human executes it themselves; bots coordinate around them.

**Raid leader is itself a role that moves.** If a human main-tanks, a bot (probably the first OT)
becomes leader: it narrates the plan, runs the ready check, and calls "Start DPS." A first-timer can
walk into Molten Core as the tank, be told exactly what to do each pull, and clear it.

## 5. Game Master & slot binding

The boss script declares **role-slot requirements**, roster-agnostic — it never names a player/bot:

- Lucifron: `1 MT + 1 OT`.
- Garr: `1 MT + 8 OT (one add each) + 3 caster (banish)`.

The GM **binds slots to party members by raid order**:
- MT → the assigned main tank (typically group 1).
- The first *N* off-tanks (by raid position) → the *N* tank slots.
- The first *M* casters → the banish slots.
- **Surplus** beyond a requirement → falls to default (DPS/heal).
- **Shortfall** → fewer slots filled; the leader announces the gap ("only 5 of 8 adds covered").

Because the GM assigns **authoritatively** and writes bindings to the hive mind, bots **read** their
orders — they do **not** compete for them. Assignment is therefore **collision-free by construction**
(no claim races for tank targets or banish targets).

## 6. Hive mind (shared memory, per raid)

A shared coordination block the GM writes and bots read. Holds:
- **Slot bindings** — bot/player ↔ slot (MT, OT1…OTn, caster1…, healer1…).
- **Target assignments** — tank→mob, caster→banish-target.
- **Threat state** — per tank, so DPS can gate on "threat established."
- **Go-signals** — e.g. "Start DPS".
- **Utility/debuff coverage** — which rogue runs which poison, which warlock takes Curse of
  Elements vs Shadow, interrupt rotation order. Auto-assigned so coverage is complete and non-
  overlapping.
- **Heal coverage** — extends the existing heal-target **claim** system (`try_claim_heal` /
  `is_heal_claimed_by_other`) into full assignment + narration.

## 7. Boss FSMs (Rust, slot-keyed)

The tactics live in **compiled Rust FSMs**, per boss, in the existing encounter-FSM system (see the
Naxxramas FSMs for the pattern). They are **slot-keyed**: a bot bound to `OT1` on `LucifronFsm` gets
OT1's exact behavior and **exact positioning** ("tank the adds at coord X") from the FSM itself — the
hive mind only tells it *which slot it is*. Assignment (dynamic, per-roster) and tactics (static, in
the FSM) stay cleanly separated.

FSM responsibilities: per-slot movement/positioning, target acquisition for its slot, phase logic,
threat gating, and emitting the narration/ready-check/mark events (§8).

## 8. Narration, threat & marking protocol

Bots make it *read* like a real raid:
- **Plan announcement.** The raid leader announces the GM's plan as if it were their own call:
  *"X tanks the adds against the wall while I take Lucifron — nuke Lucifron, then adds."*
- **Ready check** before a pull; pull only once every human has confirmed ready.
- **Threat gating.** DPS wait on the tank's threat signal in the hive mind; when the MT has a safe
  lead it calls **"Start DPS"** and they open up. Nobody pulls aggro because the go-signal is
  **shared, not guessed**.
- **Raid marks.** Tanks mark their assigned target with their raid icon; kill order follows the marks.
- Healers / casters announce their coordinated assignments ("healing MT", "CoE on the boss").

## 9. Gear (role-driven auto-swap)

A role is also the bot's **kit**. A dual-role bot (e.g. OT warrior) is **built by the factory with two
stable sets** — a tank set and a DPS set — and **auto-swaps to the active-duty set** on engage /
disengage (tank gear while actively tanking, DPS gear otherwise), like a real player's equipment
manager. This is deliberate set-swapping, **not** the periodic gear re-roll thrash (which is unwanted;
sets are stable, only the *active* set changes).

## 10. Addons

The server already speaks both addon protocols (the `PB:v1` handler in `commands/preprocess.rs`).

- **Mangosbot** (`PB:v1` over `SendAddonMessage`, plus legacy `BOT\t` whisper) — per-bot roster/login
  + ad-hoc control. Its home is **light/unscripted content** — group quests, easy dungeons — where
  scripting is overkill and the human just wants to hand-direct a bot or two.
- **RaidControl** — the raid-control surface (role assignment, boss buttons, combat-log triggers). For
  **scripted** content the GM + hive-mind do most of the work (roles, targets, poisons, curses,
  threat), so the addon is secondary there.

Both sit on the same command primitives.

## 11. Existing substrate to build on

- **Formations** (`crates/playerbot/src/bot/formation.rs`) — a direct port of PlayerBots' `Formations.cpp`,
  **11 formations** wired into `tick_follow` + `SetFormation`/`QueryFormation` + the Mangosbot addon:
  `near`, `melee`, `queue`, `chaos`, `circle`, `line`, **`shield`** (tanks front / DPS+healers back),
  **`arrow`** (V-wedge), **`raid`** (blocks of 5), `far`, `custom`. Already **role-aware** where it
  matters (`shield`, `raid`) — this is the movement layer for grouped/instance following, and the GM
  can pick the formation per boss/phase. Ported but **not yet live-verified** (same caveat as §12).
- **Encounter FSMs** (`crates/playerbot/src/encounters/**`, e.g. Naxxramas) — the boss-FSM pattern.
- **GroupCoordination** — `tank_order`, `main_tank`, `active_tank` (the seed of role binding).
- **Claim system** — `try_claim_heal` / `is_heal_claimed_by_other` (the seed of the hive mind).
- **Command primitives + `PB:v1`** — parser, `BotCommand` enum + handlers, whisper/party → bot
  `pending_commands` routing.

The role/GM/hive-mind work **extends** these, not from scratch.

## 12. The hard prerequisite (and the honest caveat)

**The command primitives must fire reliably, verified by watching a live bot — not by green unit
tests.** Today `attack` does not visibly work. This is the first brick and everything above stands on
it.

Honest history: much of the existing bot brain was built breadth-first, unit-tested against a **mock**
world, marked "done" — and **never live-verified.** Green tests proved the code *ran*; they never
proved a bot *behaved*. That is why the bots have never worked in the live world despite the volume of
code. **This design is only real when each piece is watched working live**, primitive by primitive.
No step counts as done on a green checkmark.

## 13. Build order (future sessions)

0. **Live-verify + fix the command primitives** — `attack`, then `follow`, `stay`, `come`, `pull`,
   `cast`, `set-role`, `mark`. Watch each one obey. (Requires a live world to drive — prod tunnel or a
   local `vanilla-world` + the `wow` MCP.)
1. **Role model** — capability vs active-duty, player-agnostic slots; **gear auto-swap**.
2. **GM + hive-mind + slot binding** by raid order (collision-free assignment).
3. **One boss end-to-end** — `LucifronFsm`: MT + OT, threat gating, ready check, narration, marks,
   with a **human able to fill a slot**. Prove the whole stack on one fight.
4. **Expand** — more bosses/raids; utility coordination (poisons, curses, interrupts); full healer/DPS
   coordination.
5. **Automated raid scenarios** (§14) — LFG advertise (human-gated) + pre-assembled raid + drop-in by
   same-class bot replacement + the minimal role-select addon. Layered on top once a full raid runs
   manually.

Autonomous overworld ambient-liveliness is a separate track, specified in §16 (2026-10-22): it is now
co-equal with group play, because the world around a human is what the human sees first.

## 14. Automated raid scenarios (LFG drop-in) — optional shortcut

For a human who doesn't want to assemble a raid or assign roles, a **scripted raid scenario** lets them
just drop in. **Only runs when humans are online — bots never raid without humans (§2).**

- **Config-driven schedule + advert text.** Settings that drive the whole thing:
  - `enable_pugs` (bool) — master toggle; when off, no advertising or auto-assembly ever happens.
  - `pug_advertise_text` — the default **LFG line template**; `{raids}` and `{time}` are substituted.
    A schedule entry can override it with its own `advert`.
  - `pug_schedule` — a table of `(weekday, time, raids)` entries.

  ```toml
  enable_pugs = true
  pug_advertise_text = "{raids} {time} — need all, whisper for inv!"

  [[pug_schedule]]
  day = "wednesday"; time = "20:00"; raids = ["Onyxia", "MoltenCore", "BlackwingLair"]
  advert = "Onyxia / MC / BWL clear {time} — all welcome, whisper me!"   # per-entry override
  [[pug_schedule]]
  day = "thursday";  time = "20:00"; raids = ["AQ40"]                    # uses pug_advertise_text
  [[pug_schedule]]
  day = "friday";    time = "20:00"; raids = ["Naxxramas"]
  ```
- **Advertise.** When a scheduled window opens *and humans are online*, a leader bot posts the entry's
  advert line (its `advert`, else `pug_advertise_text`) in **LFG**. (No humans online → nothing fires.)
- **Pre-assembled raid.** A correctly-composed bot raid (right class/role distribution for the content)
  is assembled with roles pre-bound by the GM — a normal GM-run raid (§5) that happens to be all bots.
- **Human drop-in by replacement.** A human whispers for an invite → is invited → **a bot of the same
  class (optionally same race) is kicked to free the slot**, and the human **inherits that role-slot.**
  Composition stays valid; every human that joins replaces one bot.
- **Simple addon.** A minimal addon lets the joining human pick their **role** (+ a few minor prefs);
  the bots coordinate everything else — they already know their roles via the GM/hive-mind.
- **Not fancy.** A scripted scenario, not a matchmaker.

**Almost no new machinery:** a drop-in is exactly the player-agnostic slot model of §4 — re-binding one
already-bound role-slot from a bot to a human. The manual path (§4–§5: assemble + assign roles/leader
yourself, or a human leads) still exists; this is just the "organize nothing" shortcut on top of it.

## 15. Resolved design decisions (grill session, 2026-07-11)

These refine and, where they conflict, supersede the high-level sketch in §1–§14.

### Coordinator architecture
- **D1 — GM is an INPUT layer, not a puppeteer.** In a GM-run encounter the bot's own BT/policy still
  runs and executes; the GM writes shared assignments the bot *reads* (extends the existing
  `GroupCoordination` + `forced_intention` + claims pattern). Reactive self-preservation stays live. No
  second execution engine.
- **D2 — Coordinator lives per-map, typed by `MapKind`** (refined 2026-07-11; supersedes the earlier
  "per-instance entity in `MapBotHost`" wording). Every map has a coordinator whose **type and policy are
  its `MapKind`** — this doc's raid/dungeon puppet-master is the `MapKind::Raid`/`::Dungeon` variant.
  `MapBotHost` (per-`(map,instance)`) still **owns and ticks** the bots and hands the coordinator the
  roster each tick; the coordinator reads MapData + roster and **emits assignment events** the per-bot
  event-brain consumes (see [`bot-event-driven-brain.md`](./bot-event-driven-brain.md) §"Coordinator
  layer"). The instance coordinator **precomputes the whole-raid plan at entry** (it has the roster),
  **reconfigures on roster change**; boss FSMs execute against the plan. Replaces today's emergent tank
  self-election (`tick.rs:867`), disabled while a GM owns the encounter.
  - **Boundary — coordinator vs population manager:** the **global population manager** owns *who and
    where* (logins, the online pool, refill, spreading bots across the world) — pure membership, no
    behavior. The **per-map `MapKind` coordinator** owns *what present bots do*. They stay orthogonal:
    the population manager drops bots onto a map, the map's coordinator directs whoever is there.
  - **Autonomy spectrum across kinds** (same coordinator slot, different policy + bot-autonomy dial):
    **Continent** = light *director* (purpose distribution / anti-clumping, only near humans; bots
    mostly autonomous), **Dungeon/Raid** = authoritative *puppet-master* (scripted, bot autonomy ≈ 0
    outside its tactic), **Battleground** = *commander* (assigns objectives + target-priority; the PVP
    fight itself is left to the bot — strategy coordinated, tactics autonomous).
- **D3 — Static vs dynamic split.** Static (precomputed): bot↔slot↔role↔position↔gear. Dynamic
  (runtime, coordinator-authoritative): slot→actual mob GUID, threat gates, death-reassign.
  **Mob→slot ordering: fixed by the boss script (known spawn points), spawn-order fallback.**

### Roles & builds
- **D4 — Role capability is ASSIGNED, not derived from spec.** Class defines *possible* roles; each bot
  is assigned one raid-role (MT/OT/DPS/Healer/Caster); the **factory builds to it** (OT gets a DPS set
  *and* a defensive kit). Active duty per boss picks the live capability. Assignment comes from the
  coordinator (PUG) or the human (manual).
  - **Warriors:** MT is **gear-gated** — deep **Prot** undergeared, **Fury-tank** once well-geared
    (respecs Prot→Fury **at a trainer, between raids**). OT/DPS always **Fury**; role-swap is **gear +
    stance only**. **OT = DPS-in-defensive-kit** (focused kit + Defensive Stance, enough for *adds*);
    **MT = true tank** (full set). Feral druids = same one-build/form-swapped pattern; paladin/priest
    stay spec-per-role.
- **D-respec — NO talent respec inside a raid/instance, ever** (cheating). Respec only at a trainer,
  between content, with the gold cost. Gear/stance swaps are fine anytime (equipment, not talents).

### Runtime combat coordination
- **D5 — Threat is two-layer.** Coordinator flips shared `dps_open` when the MT has a safe lead (leader
  calls "Start DPS"); each DPS then **self-throttles** to **110% (melee) / 130% (ranged)** of the
  *active* tank's threat (follows tank-swaps); coordinator **backstops** with "back off, {name}!".
- **D6 — Death → raid-order promotion, promote-and-keep.** MT dies → first OT taunts + promotes (swaps
  to Defensive Stance + best tank set, **no mid-fight respec**; its add cascades). **Keep** the new
  tank (rez'd member re-slots as OT/DPS). Shortfall → leader calls the emergency.
- **D10 — Utility is coordinator-authoritative in scripted fights** (CC/banish/debuff-coverage/
  interrupt-rotation assigned by slot, collision-free); **competitive-claim/reactive fallback for
  unscripted**. Poisons/weapon-buffs = pre-fight per-bot config.

### Boss authoring & positioning
- **D7 — Boss script = data-declaration-first, per phase** (slot requirements, positions, target rules,
  marks, narration, reactive triggers), driven by the generic coordinator, with the existing
  **`phase_bt()` imperative escape hatch** for unusual mechanics. A normal boss = fill a struct.
- **D8 — Positioning: three kinds (boss-relative / coordinator-assigned spread / fixed), authored as
  HARD-CODED absolute coords** (Vanilla bosses tanked at a known spot → no realtime relative math; the
  MT establishes the boss at the scripted coord). Humans **told, not moved**. Mobile/knockback bosses
  use the `phase_bt` escape hatch.

### Gear
- **D9 — Real gear sets (visible → no stat-cheat).** Factory builds role sets from **config-authored
  templates** (per class+role stat weights/prefs): OT = worn DPS set + **focused defensive kit** in
  bags; MT = full tank set. Runtime swap = a **bulk equip-set op**, which requires implementing the
  currently-stubbed `equip_item`; paired with the existing stance swap.

### Loot
- **D11 — Absolute human loot priority.** A bot never needs against a human; bots take only **surplus,
  upgrade-only** (else greed→DE), slowly gearing the raid (feeds D4's Prot→Fury). Config:
  `enable_need_greed` + `bot_loot_policy` = `humans_first` (default) | `competitive` (bots roll like
  players on usable upgrades — humans *can* lose) | `greed_only` | `never`. Bot-led PUG → leader
  master-loots human-first.

### Communication & the human
- **D12 — Leader-as-voice.** Leader emits the script's narration on coordinator events; **raid-warning**
  for critical calls; **ready-check before every pull** (exists); **event-driven + throttled**;
  **configurable verbosity**; role self-announce only at high verbosity.
- **D13 — Human-in-a-slot: monitor, don't drive.** Coordinator watches the slot's *outcome* and on
  failure **compensates with bots to prevent a wipe** (after a **grace window**) *and* **warns** via the
  leader — never forces the human. One config **"forgiveness" axis** unifies compensation grace, loot
  competitiveness, and narration verbosity (beginner ↔ authentic).

### Content spectrum & the raid loop
- **D14 — Trash is ad-hoc + generic** (auto kill-order marking, auto-CC of dangerous mobs, threat
  rules); **light-scripted only for nasty packs**; leader-paced pulls.
- **D15 — Raid maintenance.** Coordinator-managed **full-coverage buffs** (blessings/totems/shouts
  distributed) + `bot_consumables = none|food|full`. **Wipe recovery:** battle-rez / corpse-run →
  regroup → rebuff → ready-check → **wait for the pull** (auto-retry optional on the forgiveness axis).
- **D17 — One scaling spectrum, not three systems.** Leveling/open-world = ad-hoc commands + generic
  coordination (no scripts); 5-man dungeons = same machinery, 5-slot template + scripted bosses; raids
  = scripted 40-man. Same coordinator/roles/threat/gear/loot/narration throughout; only comp size and
  scripting density change.

### PUG entry (refines §14)
- **Comp = config-defined template per raid** (MT + N OTs, M healers, DPS, required utility classes,
  incl. a **warlock** for summons + banish). Bots **pre-assemble and stage at the raid entrance /
  summoning stone.**
- **Human flow (configurable keywords):** whisper an invite keyword (`pug_invite_keywords =
  ["invite","inv",…]`) → auto-invited; type **"123"** → **summoned** to the entrance (warlock ritual;
  **teleport fallback** if no warlock). Whole noob UX: *whisper "inv" → type "123" → you're at the raid.*
- **Replacement:** same-class-kick happy path; **recompute** (D2) fallback when the class isn't in comp
  / a key slot would break. Human picks role via the minimal addon. **Disband when humans leave.**
- **Give up on a gear wall:** after `pug_wipe_giveup` wipes on one boss **without progress** (best
  boss-HP% not improving), the leader calls it — bank cleared loot, disband, gear up, return.

### Guild raids (D18)
- **Same PUG machinery, sourced from the guild** (guild bots + human members + their alts), announced
  in **guild chat** ("Raid forming — whisper `inv`, then `123`"); same coordinator/roles/comp/human-flow
  (D1–D17). **LFG gap-fill:** if the guild can't field a valid comp, the leader advertises the *missing
  slots* in LFG → a hybrid guild+PUG raid, so a few friends + bots still run 40-mans.
- **Scheduling is GUILD-controlled, in-game, with NO server config** (an admin must not manage guild
  schedules):
  - **Guild Information (GINFO)** — the persistent weekly board: officers add `Raid: <raids> <day>
    <time>` lines. Extends the existing GINFO section-parsing (`Share:`) + the `parse_meeting` MOTD
    parser; both `bot_guild_info()` / `bot_guild_motd()` already exist.
  - **Guild MOTD** — spontaneous / today's raid: `Raid: MC/Onyxia 20:00`.
  Bots parse `Raid:` lines from both; officers run everything by editing GINFO/MOTD in-game. (The
  server-wide `pug_schedule` config stays for the owner's *open* PUG scenarios; guilds run themselves.)

### Still the first brick
None of this is real until the **command primitives** (`attack`/`follow`/…) are **watched working
live** — `attack` is currently broken live. That remains build step zero (needs a live world to drive).

## 16. Population, ambient life, group carry and DX (grill session, 2026-10-22)

These refine §1–§15. Where §2's "ambient life is low-priority" conflicts, this section wins: ambient
life near humans is a first-class goal alongside group play, and **bot-behaviour developer
experience** is a first-class goal too. "Actual behaviour around humans in the world" is the bar.

### Population
- **D19 — Empty realm = zero bots.** When the last human logs out, every random bot logs out after a
  grace period (~5–10 min); they log back in when a human logs in. Bot characters persist; only their
  online presence goes away.
- **D20 — Count scales per human.** Target = *N* bots per online human (default ~40) under a server
  cap (e.g. 500); the per-human share shrinks as humans grow (the §12-era "sliding composition" of
  ~2500 total).
- **D21 — Zone-appropriate levels.** In the wild a bot's level fits the zone; towns and capitals are
  mixed. A bot that does not fit is placed elsewhere, never re-levelled to fit.
- **D22 — Spawn near, never in sight.** Bots log in / relocate into the human's zone — towns, quest
  areas, roads — always > 175 y away and out of view (upstream's teleport-near-player for zones with
  players, made the default). Bots far from every human drift offline. Near a human they arrive and
  leave on foot, mount or flight, never pop in. No bot stands on, or is routed onto, the other
  side's land (the `AreaTable` team of the zone) at any level — stricter than upstream's level-21
  cut. The wild round a human on the other side's land is that land's own side (a Horde human in
  Westfall meets Alliance bots); everywhere else, and for town bots and get-a-group needs, bots are
  the human's side.
- *Implemented (Phase 3):* `crates/playerbot/src/login/population.rs`, run by the login manager —
  the single owner of every random-bot login and logout — and tuned by `[playerbots.population]`.
  A bot logs in at its spot (placed before it enters the world); bots left behind by their human
  follow them out of sight, or after `drift_after_secs` move to whoever needs them or log out
  unseen. Humans' groupmates, operator-pinned bots and battleground bots are never touched. The
  `OMANGOS_HUMAN_GRAVITY_PCT` relocation bias and the random-bot manager's own timed logout are
  gone.

### Ambient life
- **D23 — Wild bots imitate questing.** Fight zone mobs at quest hubs and objectives, loot, gather a
  node, sit and eat, move on, return to town. No real quest-log progression (the autonomous questing
  of §2 stays out of scope).
- *Implemented (Phase 4A):* purposes `QuestHub` / `Gather` / `Travel` / `Town`
  (`crates/playerbot/src/bot/purpose.rs`) with an idle clock reset by any meaningful activity; the
  `quest_hub` behaviour (`behaviours/free_time/quest_hub.rs`) working quest spots from the travel
  index's quest objectives and givers, gated host-side to quests a lone bot of its level and side
  would be on (`crates/playerbot-host/src/travel.rs`); safe pulls for an ungrouped bot — green /
  yellow con at or below its level, never elite or rare, never a linked or close pack — plus
  rest-before-pull and back-off (`crates/playerbot/src/world/wild.rs`); and quiet death recovery
  (`behaviours/death_recovery/quiet_recovery.rs`): release, run back and reclaim the corpse
  (upstream's `ShouldSpiritHealerValue` preference — no Resurrection Sickness) where no human within
  175 y can see it, the spirit healer only when that is the better call (already sick, gear broken,
  corpse too far or the run stuck, mobs camping it) or the corpse is in view, else ask the
  population model to log it out unseen (`login/retire.rs`). A bot carrying Resurrection Sickness
  pulls nothing until it is gone: it waits it out in town (`purpose::Town`) or, too young for town,
  sits it out (`behaviours/world/wild_rest.rs`). Travel and quest-spot legs route around hostile mobs' aggro
  (`SetAvoidAreaAction`'s two zones per mob, re-planned every 20 yards walked), and a bot jumped
  on a leg stops walking it. Tuned by `[playerbots.wild]`; checked live by the fakehuman
  `wild-questing` scenario.
- **D24 — Town life.** Visible errands (AH, bank, mailbox, vendor, trainer, repair, flight master),
  idle social (sit, emote, wave at a passing human, occasional /say), rate-limited channel chatter
  (General / Trade / LFG, only while humans are online), and arrival/departure so faces turn over.
- *Implemented (Phase 4B):* `crates/playerbot/src/town_life.rs` (the shared state, the per-zone
  chatter limiter, the departures hand-off) and the registry modules `free_time::rpg` (the errand
  loop `Bt::RpgTownChore` over seven counters with dismount + jittered dwell, and `rpg_town`'s
  loiter: sit / emote / stand between rounds), `free_time::rpg_depart` (after a few errands: a
  flight to a friendly capital, or mount up and ride out until no human sees it, then handed to the
  population model, which logs it out and lets a different face arrive), `maintenance::{
  greet_nearby_player, general_chatter, stand_up_after_loiter}`. Lines come from the imported
  `ai_playerbot_texts` via the ported `PlayerbotTextMgr` (`text_mgr.rs`). Chatter goes out only in a
  zone a human stands in and at most once per channel per zone per interval; suggestions post in
  General / Trade / LFG only (upstream's say / yell / guild / world routes post nothing). Tuned by
  `[playerbots.town_life]`. Arrival is a bot logging in at its town spot out of sight and riding in
  to its first errand; arriving *by flight* is not built.
- **D25 — Unused autonomy is deleted.** Real autonomous questing, economy beyond the visible errands,
  guild chores and the random-manager re-randomize / change-strategy cycle are removed (itemised and
  approved first, in their own commits).

### Group carry
- **D26 — Get a group: LFG + keyword.** One role/level matcher behind two doors: the meeting-stone /
  LFG queue fills missing roles with level-appropriate bots who travel or are summoned to the stone;
  and a whisper or /say keyword ("inv", "need tank", "need healer for Deadmines") to any nearby bot.
  Both work for normal players, not only GMs.
- *Implemented (Phase 5):* the role math is `shared::lfg_roles` (one copy for the core queue and
  the bots); the bot side is `crates/playerbot/src/lfg.rs`. **The queue:** the manager's
  `CheckLfgQueue` reads the registry's meeting-stone queue (`WorldCommand::LfgQueueSnapshot`) and
  publishes, per side, the dungeons humans wait for and who is queued (`lfg::board`); each free bot's
  own `LfgJoinAction` (`behaviours/maintenance/lfg_join.rs`) queues it remotely for a stone its level
  fits, and `lfg_leave` gives up after five minutes; humans queue with priority, bots without. **The
  words:** `PlayerbotSecurity` is ported (`commands/security.rs`: the five tiers, every deny reason
  and its line, whispered only, throttled); `invite`/`inv`/`invite me`, `join`, `lfg [size]` and
  `need tank|healer|dps [for <dungeon>]` are open to anyone and weigh the speaker themselves
  (`commands/group_finder.rs`, `LfgAction`'s level ±4 and role slots); a said `lfg` / any `need`
  goes through the map's broker (`playerbot-host/src/group_broker.rs`), which hands one bot per open
  role the command ("Joining as tank, 1 tank spots left."). **On demand:** a role no bot here fits
  becomes a `GroupNeed` the population planner serves with an offline bot of that spec and level,
  logged in out of sight near the human, which then answers it. **Meet-up:** a bot grouped with a
  human for a dungeon walks to its meeting stone (`follow_mode/meet_at_meeting_stone.rs`); after
  `[playerbots.get_a_group] summon_after_secs` the lowest-guid bot at the stone summons the missing
  members with it (humans first, the summonee held selected until the portal opens, refusals retried,
  a warlock's Ritual of Summoning as the fallback) and another member there clicks the portal
  (`maintenance/help_summoning_ritual.rs`); a groupmate's summon is accepted during a meet-up. Tuned
  by `[playerbots.get_a_group]`; checked live by the fakehuman `lfg-keyword` and `meeting-stone-fill`
  scenarios.
- **D27 — The bot tank offers to lead.** On entering a dungeon the bot tank asks "Want me to lead?".
  Yes → it walks the dungeon route pack by pack and pulls when the group is ready (`wait` / `stop`
  any time). No, or a human tank → the human drives; bots follow and assist.
- **D28 — Routes are generated + authored.** A tool clusters a dungeon's creature spawns into packs
  and orders them along the navmesh from the entrance to each boss; the dungeon's script file
  overrides it (skip a pack, wait for a patrol, safe pull spot, event steps such as the UBRS altar or
  the Stratholme gates).
- **D29 — Quest help.** Grouped bots prefer mobs that count for the master's active objectives
  (inside the leash; `help quest` to pull near ones), loot / click quest items and objects the master
  needs, defend escort NPCs, and answer `quest?` from quest data.
- **D30 — Encounters are declarative Rust per phase** (D7 made concrete): a typed struct per phase —
  slots, fixed positions, target / mark rules, triggers (aura, spawn, boss HP, timer), object steps
  (use a GO, carry an item, douse a rune), narration — run by a generic coordinator, slot-keyed via the
  coordinator, with `phase_bt` as the escape hatch. A typical boss is tens of lines of data.

### Developer experience
- **D31 — One Rust module per behaviour.** Each behaviour declares its gate, priority tier, movement
  class and leaf, and registers itself in one place; trees are assembled from the registry. The
  `engine/bt.rs` monolith is broken up along those lines. Still compiled and type-checked (§15 D7).
- **D32 — See why.** A per-tick decision trace (every behaviour considered, its gate result and skip
  reason, the winner; the movement arbiter's requests won and dropped) on the inspector timeline; a
  plain-language "why" line per bot (inspector list, MCP, in-game `why` whisper); and a 3D overlay of
  targets, paths, leash and formation slots.
- **D33 — Live proof is driven, not hoped for.** Each step is verified on a local world with a
  headless client as the human, read through the decision trace, then spot-checked by the owner.
- **D40 — A fleeing mob is stopped before it fetches help.** In a coordinated fight a mob running
  away at low health goes to the head of the kill order (skull), ahead of the tank's mob, and the
  leader says so; the dps finish it by the mark. Every class has a way to stop the run: upstream's
  snare triggers (Concussive Shot, Entangling Roots, Hammer of Justice, Frost Shock), Curse of
  Exhaustion, and for the classes upstream leaves out Hamstring, Frostbolt, Gouge and Mind Flay.
  Upstream's bots have no such priority (its threat value only stops counting a fleeing mob).

### Build order (supersedes §13 for this track)
Observability → behaviour modules → population → ambient life → get-a-group → 5-man driving →
declarative encounters → quest help. The working plan lives in the owner's plan file
(`we-have-some-issues-piped-milner.md`).
