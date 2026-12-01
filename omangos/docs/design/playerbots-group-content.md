# Group-content autonomy — bots that raid like a real team

> **Design vision captured 2026-06-18.** The north star for **pillar 2** of the playerbots
> mission (group content), the companion to `LIVING_WORLD.md` (pillar 1, open-world life). Not
> yet implemented beyond the `encounters/` BT modules; this doc exists so the vision isn't lost
> and can drive future work. The mission home is
> [`docs/porting/PLAYERBOTS.md` → Mission & vision](../porting/PLAYERBOTS.md). (`LIVING_WORLD.md`
> currently lives in the playerbots port; the two pillar docs should be colocated once the bots
> are vendored into OMaNGOS.)

## North star

A party or raid of bots should clear dungeons and raids the way a competent pug does — **a
leader calls the shots, marks targets, assigns roles, announces tactics in chat, the team
executes and recovers from mistakes** — needing no human at the controls. As in pillar 1, the
bar is the **impression of competent coordination**, not world-first execution: callouts at the
right moment, sensible pull pacing, reacting to the *real* boss mechanics, recovering from a
wipe. A human *watching* should think "that's a real raid"; a human *joining* should be able to
just play along — and because the leader **explains its tactics in chat**, that human **doesn't
need to know the fights**. A bot-led raid doubles as a way for **inexperienced players to clear
and learn content** they couldn't otherwise do (see
[Chat tactics](#chat-tactics-coaching-the-human-followers)).

### The moonshot

**A full raid — Molten Core, Blackwing Lair — cleared start to finish with no human at the
controls.** The user designates a raid leader (default: the main tank); that bot then drives the
run autonomously with its fellow bots, **writing tactics in raid chat** as it goes. The only
human touch is the initial designation (and even that can default/auto-promote) — everything
after is the bots' own.

This is deliberately aspirational. See [Moonshot decomposition](#moonshot-decomposition) for how
it breaks into achievable increments instead of an all-or-nothing leap.

## The autonomy model: a leader brain + reactive followers

In the in-map architecture ([PLAYERBOTS.md D1](../porting/PLAYERBOTS.md)) every bot ticks its own
behaviour tree independently — there is **no central controller object** that "plays the raid."
So coordination is **distributed**:

- **The designated leader** (default main tank) runs a *coordinator* layer on top of its normal
  role BT. It decides: pull order and pacing, raid marks, role/duty assignments, the per-boss
  tactic, and wipe/recovery calls.
- The leader **publishes** each decision to two places:
  1. a **structured, per-instance bot-coordination blackboard** (authoritative; host-owned — see
     [Coordination primitives](#coordination-primitives)), and
  2. **raid/party chat** (the human-readable narration of that decision).
- **Followers** read the blackboard plus their own role + encounter logic and execute. They do
  **not** parse free-text chat for control — that is fragile and a "looks dumb" failure waiting
  to happen. **Chat is narration, not the control channel.** The structured blackboard is the
  truth; chat is generated *from* it, so the two never diverge.
- The leader role is **composition-agnostic**: it can be a bot or a human. Followers obey a human
  leader's marks/assignments/commands the same way they obey a bot leader (see
  [Mixed parties](#mixed-parties)).
- **Promotion/fallback:** if the leader dies, disconnects, or leaves, the role promotes
  deterministically — next tank → healer → highest level — and the new leader adopts the existing
  blackboard state.

## Chat tactics: coaching the human followers

The bots themselves need none of this — they coordinate **silently through the structured
blackboard**. The tactics in chat exist **for the *human* members of the raid, especially
inexperienced ones.** This is a real capability, not just flavour: a bot-led raid becomes a way
to *experience and learn* content. A player who has never done MC/BWL can join, be slotted into a
role, and be **guided through the fight by a competent leader that explains what to do** — content
they could not otherwise clear becomes accessible.

So the callouts are **instructional, not terse RL shorthand** — enough that a new player knows the
*what* and the *why*:

- Pull: *"Pulling now — wait for me to build threat before you open up."*
- Marks / kill order: *"Kill skull first, then cross. Leave the sheep (square) alone — it's
  CC'd."*
- Mechanic, fired on the real scripted phase ([D11](../porting/PLAYERBOTS.md)): *"He's about to
  fear — get behind the pillar."* / *"Spread out so the chain lightning doesn't bounce."*
- Cooldowns: *"Pop Bloodlust — burn him."*
- Recovery: *"Wiped — run back to your corpse, rebuff, we retry in 30s."*

**Scale the chat to the audience.** When (inexperienced) humans are present the leader is verbose
and explanatory — it is teaching. In an **all-bot run there is no one to coach**, so chat drops to
minimal flavour (a watching spectator may still enjoy it, but it isn't the point — the bots are
already coordinating on the blackboard). The callouts are still generated from that blackboard, so
they never lie about what the bots are doing, and they're **paced** — guidance at decision points,
not a wall of text.

## Roles & assignments

Behaviour is a function of **`(assigned duty, class, race, boss, phase)`**. The bot's class+spec
sets what it *can* do; the leader assigns what it *should* do for this fight; the encounter +
phase decide the moment-to-moment subtree; class drives the rotation; race drives racial mechanic
handling. Two distinct layers — do not conflate them:

- **Base role (capability)** — derived from class/spec. A protection or fury warrior is
  *tank-capable*; a holy priest is a *healer*; a mage is *ranged DPS*. This is stable.
- **Effective duty (per encounter, sometimes per phase)** — what the leader actually assigns,
  computed from the **boss's requirements** (how many tanks / healers / interrupters / CC /
  add-tanks it needs, and how that changes by phase) fitted against the **actual party
  composition**. Tank-capable bots **flex**: they DPS on fights that need few tanks and off-tank
  on fights that need many.

  > **Example.** A fury warrior carries the tank *role* (capability), but on **Lucifron** — which
  > only needs two tanks — the leader assigns him **DPS**, while on **Garr** (Garr + 8 Firesworn
  > adds) the same warrior is assigned **off-tank**. Same bot, different effective duty, decided
  > by what the encounter demands.

The model:

- **Composition target:** 1 main tank, *X* off-tanks, *X* healers, *X* DPS — where each *X* is
  set by the boss, not fixed. The leader solves a small **assignment** (capable bots → required
  duties) per encounter, and **re-solves on phase transitions and on deaths** so coverage holds.
- **Duty drives subtree selection.** The per-boss encounter module already selects a subtree by
  phase (`phase_bt(phase)`); extend that to `(phase × duty)` — an off-tank, a DPS, and the
  interrupter run different subtrees in the same phase.
- **Class parameterizes execution** (the rotation/abilities inside the chosen subtree);
  **race parameterizes mechanic handling** — the leader can hand racial-specific duties to the
  bot that has the tool: an **undead** (Will of the Forsaken) as the **fear-breaker**, a
  **dwarf** (Stoneform) to self-cleanse a poison/bleed, a **gnome** (Escape Artist) as the
  designated root-breaker.
- **Special duties** layered on the core role: interrupter (rotation on a caster boss),
  dispeller/decurser, kiter, crowd control (sap / sheep / trap / banish), add-tank,
  soaker/runner for a mechanic.
- **Where it lives:** the boss's role requirements come from the **encounter module's role plan**
  (tank/heal/interrupt/CC counts + per-phase changes + which adds need tanking); the leader reads
  it, fits the comp, and publishes the resulting per-bot duties to the **blackboard**, surfaced
  via **raid marks** + chat. Duties are **sticky** (re-assigned on death / phase change), so the
  raid isn't re-deciding every tick.

### Worked example: a Molten Core role plan

What a per-encounter role plan looks like across a real instance. The point isn't the exact
numbers (those are approximate strat) — it's the **swing in tank demand**, which is precisely
what makes tank-capable bots flex between DPS and off-tank, and on Ragnaros *within* a single
fight:

| Boss | Tanks | Key special duties | Phase / flex notes |
|---|---|---|---|
| **Lucifron** | ~3 | decurse (Lucifron's Curse, Impending Doom) | MT + 2 off-tanks on the Flamewaker Protectors |
| **Magmadar** | **1** | Hunter **Tranquilizing Shot** (removes Frenzy); fear cover — Tremor Totem / Fear Ward / undead **WotF** | single target → spare tank-capable bots **DPS**; ranged stay back (Lava Bomb) |
| **Gehennas** | ~3 | decurse (Gehennas' Curse — 75% healing cut) | MT + off-tank/kill the 2 Hounds |
| **Garr** | **~8** | warlock **Banish**; staggered kills (Firesworn **Eruption** on death) | MT on Garr, **every tank-capable bot off-tanks a Firesworn** |
| **Baron Geddon** | **1** | spread; **Living Bomb** run-out; Inferno melee-back | single target → spare tank-capable bots **DPS** |
| **Shazzrah** | **1** | threat reset on **Blink**; decurse | single target; raid pauses on Blink so the MT regains aggro |
| **Sulfuron Harbinger** | ~5 | **interrupt** Flamewaker Priest heals | MT + off-tank/kill the 4 healing priests |
| **Golemagg** | **3** | sustained add-tanking; **Mangle** tank-swap | MT + 2 add-tanks hold the Core Ragers the *whole* fight |
| **Majordomo** | many | **interrupt/kill healers first**; CC/tank the 8 adds | Domo is unkillable — clear 4 Flamewaker Healers + 4 Elites |
| **Ragnaros** | **1 → spike** | P1 melee positioning (Wrath knockback); submerge: kill **8 Sons of Flame** | **per-phase:** P1 = 1 tank + DPS; **submerge = all-on-adds**, then revert |

Reading it: **Magmadar / Baron Geddon / Shazzrah** need *one* tank, so the leader assigns the
spare tank-capable bots (the fury warrior of the earlier example) to **DPS**; **Garr / Sulfuron /
Golemagg / Majordomo** need *many*, so those same bots **off-tank**; and **Ragnaros flips within
the fight** — DPS in phase 1, everyone onto the Sons of Flame at each submerge, then back. The
leader **re-solves the assignment at each of those boundaries** (and on deaths) and re-publishes
duties to the blackboard — driven by the boss's real phase via [D11](../porting/PLAYERBOTS.md).

The same per-encounter role plan for **every other vanilla raid** — Blackwing Lair, Onyxia's
Lair, Zul'Gurub, AQ20, AQ40, Naxxramas — is in the
[appendix](#appendix-vanilla-raid-role-plans).

## The run, phase by phase

The behaviour archetypes of a clear — pillar 2's analog to pillar 1's profession archetypes:

1. **Form-up & readiness.** Build the group/raid, travel or summon to the instance, repair,
   buff, distribute/consume reagents and consumables, run a ready check.
2. **Travel & trash.** Navigate the instance, pull trash in **controlled packs at the leader's
   pace**, apply CC assignments, avoid overpulls, loot between packs. (Pacing is the difference
   between "a raid" and "a chain-wipe.")
3. **Boss encounters.** Leader calls the pull, sets marks, posts the tactic; bots execute their
   role and **react to the actual scripted mechanics** via the D11 phase read — positioning
   (stack / spread / move out of fire), interrupts, dispels, target swaps, cooldown timing,
   enrage handling.
4. **Recovery.** On a wipe: release, run back, regroup, rebuff, retry — under a **retry/abandon
   policy** so the raid doesn't infinitely throw itself at the same boss.
5. **Progression.** Know the boss order and instance layout; advance; recognize when the
   instance is "done."

## Coordination primitives (engine support needed)

- **Per-instance bot-coordination blackboard** — host-owned (in `playerbot-host`), **separate
  from** the content-owned boss `InstanceData` of D11. Note the direction of each: bots *read*
  the boss's `InstanceData` for ground-truth **phase** (D11); bots *write and read* this
  blackboard for their **own plan** (marks, assignments, pull state, kill order). In-map ticking
  makes leader-write / follower-read synchronous and exact within a tick — no snapshot lag.
- **Raid target markers** (skull/cross/…): the leader sets them through the normal raid-leader
  path; followers key targeting off the marks.
- **Chat narration system**: templated callouts generated from the blackboard, sent over the
  existing chat path ([D4](../porting/PLAYERBOTS.md) + `WorldHandle` social), rate-limited.
- **Ready check, pull timer, assignment table** — small structured state on the blackboard.
- **Instance navigation**: boss order + nav to each pull, reusing the server's nav.

## What "good" looks like

Impression of competent coordination **>** perfect parses. The win condition is: right callouts
at the right moments, sensible marks and pull pacing, correct reactions to mechanics, and clean
wipe recovery. A watching human reads it as a real raid; a joining human can play along under the
bot leader — or take the leader role themselves.

## Anti-patterns to design against ("looks dumb" failures)

The pillar-1 doc lists world-behaviour failures to avoid; the group-content equivalents:

- **Overpulling** into a chain-wipe with no adjustment.
- **Standing in fire** / not moving for a telegraphed mechanic.
- **Tunnel-DPS** on one target while adds rampage; ignoring kill order/CC.
- **Healers going OOM** from overhealing; no triage.
- **Ignoring interrupts/dispels** that are assigned.
- **Chat spam** — callouts every second instead of at decision points.
- **Looting mid-combat**; pulling the next pack before the current fight ends.
- **Infinite wipe-rerun** on a boss the comp can't beat (no abandon policy).

## Mixed parties

The leader role is composition-agnostic, which makes bots good company for humans:

- A **human can lead a bot raid** — bots follow the human's marks, assignments, and chat/command
  directives.
- A **bot can lead a party that includes humans** — its callouts double as guidance for the human
  ("hold DPS," "spread for P2").
- A bot raid a human **joins mid-run** slots into an open role and follows along.

## Moonshot decomposition

So the full-clear north star is a destination, not an all-or-nothing gate — increment along three
axes, leaning on what already exists:

- **By group size:** 5-man dungeon → 10/20-man → 40-man raid.
- **By autonomy:** follow-and-assist a human leader → autonomous trash packs → autonomous
  per-boss → full autonomous clear.
- **By difficulty:** the encounters with the simplest coordination first (the `encounters/`
  modules already encode many), the coordination-heavy ones last (Four Horsemen, Vael, C'Thun).
- **Leverage what exists:** the `encounters/` BT modules + D11 phase reads are the *per-boss
  execution*. The genuinely new layer is the **leader/coordinator + chat narration + form-up /
  travel / recovery orchestration**.

## Moonshot readiness & required work

**Does the moonshot need core refactoring? Essentially no — beyond the playerbots integration
itself.** Assessed against `crates/world-core` (2026-06-18):

- **The raid-coordination substrate already exists in the core.** Raid groups + party→raid
  convert + 8×5 subgroups (`groups.rs:114,127-155,757-771`), leader/assistant + promotion
  (`groups.rs:221,362-369,790-805`), all 5 loot methods + master loot + rolls
  (`groups.rs:159-196`, `loot.rs`), **ready check** (`world.rs:8953-8978`), **raid target
  markers** (`groups.rs:471,620-645`, `world.rs:8980-9032`), party **and** raid chat fan-out
  (`world.rs:9116-9154`), group instance binding + navmesh (`world.rs:7010-7030`, `crates/nav`).
  Leadership, marks, ready checks, raid chat, loot, instance entry, and navigation are *there*.

- **The foundational refactor is the playerbots integration already planned**
  ([PLAYERBOTS.md](../porting/PLAYERBOTS.md): in-map ticking, `World`→`&mut self`, generic `W`,
  vendoring, `BotHost`, `MapState`). The moonshot **builds on** it; it does **not** require
  restructuring world-core's group/chat/instance subsystems.

- **What the moonshot still needs is *new additive code*, not refactoring:** the
  leader/coordinator layer, the per-instance coordination blackboard, the chat-narration tactics
  system, role/duty assignment, form-up/travel/recovery orchestration, and boss-order knowledge
  — all in `playerbot`/`playerbot-host` — plus growing the `World` seam with the
  group/marker/chat/loot methods the leader issues (mostly already in the trait; the host wires
  them to existing core handlers — verify coverage at implementation).

- **One small additive core gap that directly serves the coaching feature:**
  `CHAT_MSG_RAID_WARNING` has **no handler** yet (only a config gate, `config.rs:916-917`; no
  `chat.rs` raid-warning kind). Raid warnings — the yellow on-screen flash — are the right
  channel for *tactics aimed at inexperienced humans*, so this small handler is a moonshot
  dependency. Not a refactor.

- **Not required:** boss-progression *gating* (must-kill-A-before-B) is missing but unneeded —
  bots clear in order from their own boss-order knowledge; gating is a separable
  content-faithfulness nicety.

**The one architectural pressure the moonshot creates:** 40 bots tick in-map on a *single*
raid-instance map-task (one thread) — the concrete form of the tick-budget risk the integration
deferred. It is the *measurement scenario*, not an upfront task: keep in-map ticking (static
dispatch inlining + allocation-free ticks + ~200 ms cadence are the mitigations), profile at raid
scale, and add the deferred parallel-decider **only if** bot CPU demonstrably starves
player-serving.

## Current state (honest)

**Exists today** (in `crates/playerbot`): per-encounter BT modules with phase logic
(`encounters/{molten_core, blackwing_lair, aq20, aq40, naxxramas, onyxias_lair, zul_gurub,
karazhan, bg}`), each with `phase_id()` → `phase_bt()`; class role strategies (tank/heal/dps);
combat targeting + reactive subtrees. Phase is currently **inferred** from health/timers — to be
fed ground-truth by D11.

**Not built yet:** the leader/coordinator layer; the per-instance coordination blackboard; the
chat-narration tactics system; the **per-encounter role plan** (each boss module declaring its
tank/heal/interrupt/CC/add-tank requirements + how they change by phase) and the leader's
**assignment solver** (capable bots → required duties, re-solved on phase change / death, with
the tank-flex behaviour from [Roles & assignments](#roles--assignments)); autonomous group
formation, instance travel, and ready/pull orchestration; leader-driven raid marks; wipe-recovery
orchestration; boss-order/progression knowledge. This doc is the north star for all of that.

## Relationship to the architecture

- **In-map synchronous ticking** (D1): bots tick independently → coordination is *distributed*
  (shared blackboard + chat), not a central controller. The blackboard is in-process, so
  leader-write/follower-read is exact.
- **Ground-truth phase** (D11): encounter reactions key off the real scripted phase, so the
  leader's "P2 — spread" fires on the *actual* transition, not a guess.
- **Normal social path** (D4 + `WorldHandle`): group/raid management, chat narration, and raid
  marks all flow through the same machinery real players use — faithful by construction, and the
  reason a human can lead or join seamlessly.

## Appendix: vanilla raid role plans

The per-encounter role plan for the rest of the vanilla raids, in the same format as the
[Molten Core example](#worked-example-a-molten-core-role-plan). Numbers are approximate strat —
the point is the **role-demand shape** each fight imposes (tank swing, per-phase shifts,
class/race duties), which is what the encounter module declares and the leader's assignment
solver fits to the actual comp.

### Blackwing Lair (40)

| Boss | Tanks | Key special duties | Phase / flex notes |
|---|---|---|---|
| **Razorgore the Untamed** | P1 **many** → P2 **1** | orb-controller mind-controls Razorgore to destroy eggs; raid AoE/off-tanks the add waves | **per-phase:** P1 = controller + mass add-tank/AoE; P2 = 1 MT + DPS on Razorgore |
| **Vaelastrasz** | ~2 | **Burning Adrenaline** run-out; taunt-swap when the MT gets it (and dies) | Essence of the Red = infinite resources → hard DPS burn |
| **Broodlord Lashlayer** | **1** | melee back off on **Blast Wave**; re-threat after Knock Away | single target |
| **Firemaw / Ebonroc / Flamegor** | 1–2 | **Ebonroc:** tank-swap for Shadow of Ebonroc; **Flamegor:** Hunter **Tranq Shot**; face boss away (Shadow Flame) | Ebonroc needs the 2nd tank for the heal-steal debuff |
| **Chromaggus** | **1** | **dispel/decurse rotation** (Brood Affliction — all 5 = Chromatic Mutation = wipe); Tranq (Frenzy) | heaviest dispel duty in BWL |
| **Nefarian** | 2–3 | off-tank Drakonid (P1) + Bone Constructs (P2); fear cover (**Bellowing Roar**); **class-call reactions** | **per-phase:** P2 (20%) Class Calls debuff each class |

### Onyxia's Lair (40) — single boss, three phases

| Phase | Tanks | Key special duties | Notes |
|---|---|---|---|
| **P1 ground (100–65%)** | **1** | MT faces Ony **away** (Cleave/Tail Sweep); re-threat after **Wing Buffet** | melee on, ranged behind |
| **P2 air (65–40%)** | whelp **add-tanks** | off-tank/AoE **Whelps** at the entrances; **avoid Deep Breath**; ranged DPS Ony | spare tank-capable bots flex to whelp duty |
| **P3 ground (40–0%)** | **1** | fear cover for **Bellowing Roar** (Tremor Totem / Fear Ward / undead WotF) | back to MT + burn |

> Onyxia is the compact within-fight flex example: tank-capable bots **DPS in P1/P3, add-tank
> whelps in P2.**

### Zul'Gurub (20)

| Boss | Tanks | Key special duties | Phase / flex notes |
|---|---|---|---|
| **High Priestess Jeklik** | **1** | **interrupt** Greater Heal; bats in air phase | P1 air (ranged) → P2 ground |
| **High Priest Venoxis** | **1** | interrupt/dispel; poison cloud in snake form | single |
| **High Priestess Mar'li** | 1–2 | add-control (spiderlings); dispel poison | spider form spawns adds |
| **High Priest Thekal** | ~3 | **interrupt heals**; kill **Thekal + 2 Zealots within seconds** (else he resurrects) | coordinated triple-kill, then Tiger form |
| **High Priestess Arlokk** | 1–2 | add-control (panthers); handle vanish/mark | — |
| **Bloodlord Mandokir** | 1–2 | **"Watch" awareness** (stop acting when Watched); kill Ohgan; Tranq the frenzy | revives killed players as zombies |
| **Jin'do the Hexxer** | 1–2 | kill **Healing Ward** + skeletons; dispel Brainwash (MC) | totems + adds |
| **Hakkar** | 1–2 | dispel; handle **Cause Insanity** (CC/wait); kill the High Priests first to deny Aspects | the Corrupted Blood boss |

> ZG (20-man) is **interrupt-heavy** (priests heal) + add-control, not tank swing.

### Ruins of Ahn'Qiraj — AQ20 (20)

| Boss | Tanks | Key special duties | Phase / flex notes |
|---|---|---|---|
| **Kurinnaxx** | 1–2 | tank-swap on **Mortal Wound** stacks; avoid Sand Trap | — |
| **General Rajaxx** | **many → 1** | off-tank the **add waves** (captains), then 1 MT on Rajaxx | wave phase = high tank demand, then single |
| **Moam** | 1–2 | mana management (kill before **Energize**/stone); kill Mana Fiends | drain/DPS race |
| **Buru the Gorger** | P1 **kite** → P2 **1** | P1 he fixates — **kite + pop Eggs** near him; P2 tank the hatched form | **per-phase:** no tank in P1 |
| **Ayamiss the Hunter** | P1 **0 (ranged)** → P2 **1** | P1 airborne (ranged only) — **rescue the sacrificed player**; P2 tank | **per-phase:** ranged-only P1 |
| **Ossirian the Unscarred** | **1** | MT drags Ossirian to **Crystals** (positioning duty); avoid tornadoes | crystal-trigger team |

### Temple of Ahn'Qiraj — AQ40 (40)

| Boss | Tanks | Key special duties | Phase / flex notes |
|---|---|---|---|
| **The Prophet Skeram** | **multi** | tank the **images** (raid splits to handle copies); interrupt Earth Shock; dispel **True Fulfillment** (MC) | splits at 75/50/25% |
| **Bug Trio (Kri/Vem/Yauj)** | **3** | one tank per bug; **interrupt Yauj's heals**; correct **kill order** (death effects) | — |
| **Battleguard Sartura** | 2–3 | off-tank **Royal Guards**; re-threat after **Whirlwind** | whirlwind drops aggro |
| **Fankriss the Unyielding** | 1–2 | off-tank/AoE adds; Mortal Wound swap | teleports players to worm spawns |
| **Princess Huhuran** | **1** | **Hunter Tranq rotation** (Frenzy — multiple hunters); **Nature Resist** gear; dispel poison | Berserk at 30% |
| **Twin Emperors** | **2** | one MT per twin, **tanked >60yd apart** (else they heal); handle teleport-swaps; **kill within seconds** | split raid; Vek'lor caster / Vek'nilash melee |
| **Ouro** | **1** + submerge | MT eats **Sand Blast** (cooldowns); add-tank in submerge; kite during burrow | **per-phase:** submerge add waves |
| **C'Thun** | **spread, ~0 on Eye** | **heavy spread** (Eye Beam chains); move with **Dark Glare**; tentacle-DPS assignments; **Stomach team**; P2 tank the Giant tentacle | minimal traditional tanking; most coordination-heavy vanilla fight |

### Naxxramas (40)

| Boss | Tanks | Key special duties | Phase / flex notes |
|---|---|---|---|
| **Anub'Rekhan** | 1–2 | MT **kites** during Locust Swarm; off-tank Crypt Guard | — |
| **Grand Widow Faerlina** | 1–2 | priest **mind-controls a Worshipper** to remove Frenzy; add control | — |
| **Maexxna** | **1** | **free Web-Wrapped players** (DPS assignment); heal through Web Spray stun; dispel | Frenzy at 30% |
| **Noth the Plaguebringer** | 1–2 | **decurse**; off-tank Skeletons; re-threat after Blink | balcony/teleport phases |
| **Heigan the Unclean** | **1** | **everyone runs the "dance"** (Eruption safe-zones); dispel Decrepit Fever | the movement fight |
| **Loatheb** | **1** | **healing-window discipline** (Necrotic Aura); spore management | heal-timing DPS race |
| **Patchwerk** | **~4** | MT + several high-HP **Hateful Strike soakers** in melee | pure DPS race |
| **Grobbulus** | 1–2 | MT **kites** Grobbulus; **run Mutating Injection out**; off-tank Fallout Slimes | poison-cloud positioning |
| **Gluth** | **2** + kiter | tank-swap **Mortal Wound**; **Zombie Chow kiter** + AoE (Decimate); Tranq Frenzy | zombies heal Gluth if they reach him |
| **Thaddius** | **2 → positioning** | P1 tank **Stalagg + Feugen** apart, kill within ~5s; P2 **Polarity Shift** (+/- side-swap) | **per-phase:** charges |
| **Instructor Razuvious** | **MC-tanks** | priests **mind-control Understudies** to tank him (one-shots normal tanks) | unconventional tanking |
| **Gothik the Harvester** | **split + many** | **split raid** (living/spectral); off-tank/AoE add waves both sides; then tank Gothik | — |
| **The Four Horsemen** | **many (≈8)** | **corner rotation** + tank swaps as **Marks** stack across the 4 bosses | most tank-intensive vanilla fight |
| **Sapphiron** | **1** | **Frost Resist** gear; **LoS behind Ice Blocks** vs Frost Breath; dispel | air-phase positioning |
| **Kel'Thuzad** | P1 adds → P2 **1** → P3 off-tank | P1 add-tank/AoE waves; P2 MT + **Mind Control** management + decurse; P3 off-tank **Guardians** | **per-phase:** the `KtPhase` example (kel_thuzad.rs) |

### World bosses (outdoor raid encounters)

The roaming/outdoor raid bosses. Lower tank demand than instanced raids (mostly **1**), but each
gates on a **dispel / add-control / positioning** duty rather than raw tanking:

| Boss | Tanks | Key special duties | Notes |
|---|---|---|---|
| **Lord Kazzak** (Blasted Lands) | **1** | dispel **Mark of Kazzak** (mana→damage); manage **Twisted Reflection** (heal-steal — out-heal / tank-swap); **keep pets & adds alive near him** — every nearby death heals him (**Capture Soul**) | enrage → DPS race |
| **Azuregos** (Azshara) | **1** | watch **Reflect** (stop casting the reflected school); **Frost Resist** helps; **Mark of Frost** awareness; Manastorm (mana burn) | teleports aggro periodically |
| **Ysondre** | 1–2 | add-control the **Demented Druids**; dispel; Sleep / Lightning Wave | a Dragon of Nightmare (roaming) |
| **Lethon** | **1** | **kill the Spirit Shades** before they reach him (they heal him); Shadow Bolt Whirl | roaming |
| **Emeriss** | **1** | **dispel Volatile Infection** (spreads); heal through **Corruption of the Earth** (% HP) | heaviest dispel/heal of the four |
| **Taerar** | 1–2 | **kill the 3 Shades** when he splits (invuln while shaded); Arcane Blast | roaming |

> The four Emerald dragons share **Sleep / Dream Fog** (move out of the fog), a periodic aura, and
> **Tail Sweep / Noxious Breath** — so the shared duties are *positioning* (tank faces away, melee
> mind the tail) + *dispel/sleep cover*; the per-dragon line is the add/shade twist.

### 5-man dungeons

Dungeons use a **fixed** plan — 1 tank, 1 healer, 3 DPS, with the occasional CC (sap / sheep /
trap) or interrupt on a caster pull — so there's **no per-boss flex table to declare**: the role
plan is static, and the interesting bot work is pull pacing, CC assignment, and LoS/positioning,
not tank-count solving.

### The pattern, and the scope

Across the **raids** the pattern repeats: a few fights pin tank demand at **1** (spare
tank-capable bots DPS), a few spike it to **many** (they off-tank), and several **swing it by
phase** (Razorgore, Onyxia, Buru, Ayamiss, Ouro, Thaddius, Kel'Thuzad) — which is why the leader
re-solves the assignment on every phase boundary off the real D11 phase, and why each boss module
needs a **declared, phase-aware role plan**, not a static one. **World bosses** lean on
dispel/add-control/positioning duties over tank count; **dungeons** are a fixed plan. Together
with pillar 1 (open-world life, `LIVING_WORLD.md`) and PvP/BGs, these role plans complete the
goal — **bots can do *all* of vanilla's content**: leveling and professions in the world, every
5-man, every raid, the world bosses, and the battlegrounds.
