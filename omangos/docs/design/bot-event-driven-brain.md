# Bot Event-Driven Brain

**Status:** **Round 1 shipped + live-verified 2026-07-11** (commit `e90365a0`); Rounds 2–3 not built. This
is the **top priority** and a **hard prerequisite** for the scripted raid/group/combat work in
[`bot-role-and-raid-coordination.md`](./bot-role-and-raid-coordination.md) — that tower cannot stand on a
brain that oscillates and churns CPU. Build this first. See §8 for the round-by-round status.

**Owner-decided (2026-07-11, live-debugging session).** Everything here was ironed out with the owner; the
constraints marked **LAW** are non-negotiable.

---

## 1. The problem: the brain polls

The bot brain is **poll-driven**. Every behaviour-tree tick re-decides work that nothing changed:
`AutoEquipUpgrades` re-scans bags for upgrades every 5 s, the gather/skin subtrees re-scan for nodes every
tick, vendor/repair/mail/LFG all re-evaluate constantly. That constant re-deciding **is** the long-standing
"bots oscillate like hell / never felt like real players" bug, and it is a real CPU cost at ~200 bots.

Watched live this session on a grouped priest (Eranord):

- It ping-ponged its weapon **skinning-knife ↔ Staff of Jordan** forever: the gather/skin subtree equipped a
  skinning knife to skin a corpse, the next `AutoEquipUpgrades` poll re-equipped the staff as an "upgrade,"
  and the gather poll re-equipped the knife — endlessly.
- Separately, `AutoEquipUpgrades` swapped **dagger ↔ staff** because its slot targeting disagreed with the
  actual equip path (fixed at the symptom in commit `7a4dc8ee`, but the *polling* is the real disease).

The historical villain is the same root: `factory::randomize` re-rolling **spec and gear** on a
timer / on level-up — it gave bots a different spec every time and **downgraded pre-raid BiS to quest
greens/whites.** The owner hated this. We delete it.

## 2. The core principle

> **"Polling for work" is the bug. "Reacting to state" is fine.**

- **Polling for work** = re-scanning bags for upgrades every tick, hunting for gather nodes every tick. Kill
  it. These behaviours have an *event* trigger (I received an item, I dinged) and should fire once, on that
  event — never on a timer.
- **Reacting to state** = the combat rotation reacting to the target's HP / my resources / cooldowns;
  follow reacting to the master moving. This is legitimate and stays in the BT. It is cheap when gated
  (don't run the combat tree out of combat; don't re-follow if the master hasn't moved).

The test: **if a behaviour's trigger is an event, it belongs in the event layer, not as a BT leaf that
re-checks every tick.**

## 3. Architecture: event layer + reactive BT

Two layers, one intent pipeline.

- **Event layer (one-shot, push-driven).** Something *happens to* the bot → handle once → done. Handlers can
  **both**:
  - **act directly** — emit an `EquipItem` intent, say `"Equipped [Staff of Jordan]!"`, learn a spell; and
  - **set brain state the BT reads** — `mode`, `focus_target`, forced intention.

  Mutations still flow through the existing **`BotIntent` decide/apply pipeline** (decide reads the MapData
  snapshot off-thread, apply mutates the live map on the map thread). So "the event system equips an item"
  concretely means "the handler records an intent that apply replays." No new machinery, no `unsafe`, fits
  Model A cognition.

- **Reactive layer = the behaviour tree**, kept **only** for continuously-changing state: combat
  rotation/targeting/positioning, follow, flee-AoE, heal. Combat *detection* stays in the FSM/BT.

### Do not build a parallel system — generalize the command system

The command system is **already a proto-event-system**:

- a chat command lands in `BotState::pending_commands` (a `Mutex<VecDeque<PendingCommand>>`,
  `crates/playerbot/src/bot/state.rs`),
- delivered by the host's `deliver_chat` (`crates/playerbot-host/src/lib.rs`),
- drained every tick by `process_commands` (`crates/playerbot/src/commands.rs`, ~L925) and applied.

That is an event queue and an event dispatcher hardwired to one event type. **Generalize it:**
`pending_commands` → a general event queue, `process_commands` → the event dispatcher, and `ChatCommand`
becomes **one event variant** beside `ItemReceived`, `BagReceived`, `LeveledUp`, `LootRoll`, `GroupInvite`.
Commands, world-events, and reactions all flow through one drain-and-handle loop. This is *less* code than a
second system and is the honest version of "the event system controls the brain; the BT reacts on world and
brain."

**Scouted 2026-07-11 — the event seed already exists (dormant).** There is already a purpose-built world-
event pipeline, just with no producers wired since the all-Rust port:
- `enum BotEvent` (`crates/playerbot/src/bot/events.rs`) — currently `UnitSpellCast`, `AuraChanged`,
  `UnitDied`, `DamageTaken`, `PacketIn/Out`.
- `BotState::events: Mutex<VecDeque<BotEvent>>` (`crates/playerbot/src/bot/state.rs`) — the queue.
- `process_events(bot, now_ms)` (`crates/playerbot/src/bot/tick.rs`) — the dispatcher, already called
  each tick at the top of the bot tick (right before `process_commands`).
The old C++ `playerbot_*` push-export producers are gone, so the queue is empty today. **World events
(`ItemReceived`/`BagReceived`/`LeveledUp`) belong on THIS queue** — extend the enum, handle in
`process_events`, wire producers. Chat commands stay on the separate `pending_commands` queue (they can
converge later, but the `BotEvent` seed is the right home for world events — don't rebuild it).

### Coordinator layer (the brain above the brains)

Above the per-bot event-brain sits a **coordinator** — the thing that decides "you're OT1 / defend
Blacksmith / you're a gatherer here." It is **just another event producer**: it reads MapData + the map's
bot roster, decides assignments, and **emits assignment events** the per-bot event-brains consume. So the
bot side is identical everywhere; only the coordinator's policy differs.

- **One coordinator per map, typed by `MapKind`.** Its type *and* policy are the map kind. `MapBotHost`
  (per-`(map,instance)`) owns and ticks the bots and hands the coordinator the roster each tick; the
  coordinator lives with the `MapKind`. (Exact shape — enum-variant payload vs a `MapBotHost` field
  selected by `MapKind` — is decided against the real `MapKind` definition when building, not assumed.)
- **Boundary vs the population manager.** Two orthogonal concerns that must never tangle:
  - **Population manager (global):** *who and where* — logins, the online pool, refill, spreading bots
    across the world, logout/rejoin. Pure membership, no behavior.
  - **`MapKind` coordinator (per-map):** *what present bots do.* The population manager drops bots onto a
    map; the map's coordinator directs whoever is there.
- **Authority / autonomy spectrum** (same slot, different policy + bot-autonomy dial):

  | Map kind | Coordinator is a… | Bot autonomy | Pushes down |
  |---|---|---|---|
  | **Continent** | **Director** (light) | High — ambient life | purpose distribution / anti-clumping, only near humans |
  | **Dungeon / Raid** | **Puppet-master** (scripted) | ≈0 outside its tactic | role-slots, per-boss position/target, ready-check, phase orders |
  | **Battleground** | **Commander** (objectives) | Medium — self-drives PVP | objectives (defend node, escort, kill flag carrier), target-priority |

  The continent director is deliberately **thin** — a variety/anti-clumping layer over the existing per-bot
  purpose autonomy (`bot::purpose`), active only for bots near a human. The heavyweight coordinators are the
  instance ones (raid/dungeon/BG). This is the same substrate as the scripted raid system — see
  [`bot-role-and-raid-coordination.md`](./bot-role-and-raid-coordination.md) D1–D3 (D2 refined to this
  `MapKind` split).

## 4. Event taxonomy (first cut)

| Event | Handler does (one-shot) |
|---|---|
| `ChatCommand(cmd)` | existing command handling (attack/follow/stay/…): act + set BT state |
| `ItemReceived(item)` | score vs worn for the slot; **equip iff strict upgrade** (§5); announce |
| `BagReceived(bag)` | equip iff more slots than an equipped bag / a bag slot is empty (always upgrade) |
| `LeveledUp(level)` | train class spells for the level **+ apply the next talents of the fixed spec build** — **never touches gear** (LAW, §7) |
| `LootRoll(item)` | vote per policy |
| `GroupInvite`, `TradeRequest`, `ResurrectOffer`, `DuelRequest`, `BgInvite` | accept/decline per policy |

Combat entry / incoming damage stays in the reactive BT/FSM (owner: "combat detection can be handled by
BT yes").

## 5. Gear / BiS event flow

Trigger: **`ItemReceived(item)`** — never a poll.

```
score(item) =
    item ∈ BiS[class][spec] ?  BIS_FLOOR + phase * PHASE_WEIGHT   // newer-phase BiS > older-phase BiS
                            :  stat_score(item, stat_weights)     // always < BIS_FLOOR
```

Equip rule on the event: for the item's slot, **equip iff `score(new) > score(worn)`.** Because it is
event-driven and the score is a strict total order:

- **no re-poll ⇒ no ping-pong.** A skinning knife (non-BiS, low) never displaces the staff. A phase-1 BiS
  never displaces a phase-3 BiS (no downgrade).
- Non-BiS upgrades allowed only when `bot_auto_upgrade` config is on; BiS always outranks non-BiS.

**Bags:** on `BagReceived`, equip if it has more slots than an equipped bag, or a bag slot is empty. Always
an upgrade — no scoring.

## 6. Spec = named config profile

A spec is a **named config profile** keyed by `(class, spec-name)` — e.g. `"frost pve"`, `"frost pvp"`,
`"fire pve"`. The profile **owns the whole loadout**:

```
spec "frost pve" (mage):
    talents:       <build>            # what the factory applies + LeveledUp advances along
    stat_weights:  <…>                # scoring non-BiS upgrades
    bis:           [ {item, phase, slot}, … ]   # phase-tagged array
    # later: rotation prefs, consumables
```

`ItemReceived` scores against `bis["frost pve"]` first, `stat_weights` second. `"frost pve"` and
`"frost pvp"` are fully distinct loadouts even though they share the frost tree.

The old talent-derived `PlayerSpec` enum (`MageFrost`) is *coarser* than these named profiles; the **named
config spec becomes the source of truth** (it defines the talents), and the enum degrades to a coarse label
or retires.

## 7. Hard laws (the things the old system got wrong)

1. **Gear NEVER downgrades.** A bot with pre-raid BiS stays in BiS until it loots something *strictly
   better*. Gear changes **only** via the `ItemReceived` event path. Nothing else ever touches equipped gear.
2. **Spec is assigned once and stable.** Random spec at creation, **persisted**, stable forever. Changed
   **only** by an explicit `spec …` master command or the **GM/raid-coordinator code**. No background
   resync/re-randomize ever flips it.
3. **Level-up touches spells + talents only — never gear.**
4. **No periodic factory re-roll.** `factory::randomize` (the `FactoryOp::Init` / `FactoryOp::LevelUp`
   paths in `crates/playerbot-host/src/lib.rs`) must be **neutered as a recurring thing** — kept only as an
   explicit `.bot init` operator override, never automatic.

The owner feels *strongly* about this — it is the single most-repeated piece of bot feedback.

## 8. Build sequencing (incremental, each watched LIVE)

The owner's rule: **nothing counts as done on a green unit test — every step is watched working live.** No
more breadth-first "green but never worked."

- **Round 1 — DONE + LIVE-VERIFIED 2026-07-11 (commit `e90365a0`).** Revived the dormant `BotEvent` queue
  for gear. What shipped vs the plan below: `ItemReceived { item: ItemId }` added; **`BagReceived` dropped**
  as speculative (a bag is just a container item — already covered by `ItemReceived`; a distinct variant
  only earns its place once a bag-specific handler exists, Round 3). The producer hooks the two real receipt
  chokes — `finish_loot_store` (loot/quest/vendor/roll/mail/item-conversion) and the direct trade-receiver
  push — **not** `give_item_at`'s returns (`finish_loot_store` is the better single choke; `give_item_at`
  routes new items through it via `persist_new_item`, and gear never takes the stack-onto branch). The
  handler triggers `auto_equip_upgrades()` **and** `factory_enchant_all_equipment()` (preserving the old
  equip→enchant coupling, now event-driven). Verified live on the reported bot **Eranord**: weapons
  rock-stable for 2 min (1 state), and a Skinning Knife sitting *in its bags* was never equipped (grouped ⇒
  gather/skin gated). Equip-on-receipt confirmed at population scale (empty-slot→item fills that can only
  come from `ItemReceived`, since the poll is gone). A clean single controlled equip was blocked by a
  pre-existing human→bot trade-accept bug (separate from this work) — the loot / `.additem`-to-selection
  paths deliver items to a bot without it. Original plan (for reference):
  1. add `BotEvent::ItemReceived { item }` + `BagReceived { bag }` to the enum;
  2. **producer:** bump a per-bot `inventory_version` (or push the received item) at the item-add sites —
     primarily `give_item_at` (the near-choke-point: loot / quest reward / vendor / loot-roll all route
     through it), plus the known stragglers (trade `trade_ops.rs`, mail-take `mail_ops.rs`, the direct
     loot push `loot_state.rs`);
  3. **bridge:** the add happens in world-core (map thread) but `BotState::events` is host-side — carry
     the signal on MapData (a per-bot version/flag on the `Player` entity, or a per-map received-items
     list) that the host reads each tick and turns into the `BotEvent`, OR that the bot's decide reads
     directly (mirrors how perception already crosses the boundary);
  4. **handler:** in `process_events`, on `ItemReceived`, call the existing
     `interface.auto_equip_upgrades()` (already routes decide→`BotIntent::BotAutoEquipUpgrades`→apply,
     with the 2026-07-11 targeting fix) — strict-upgrade equip, stat-weights only (no BiS yet);
  5. **delete the 5 s poll** of `AutoEquipUpgrades` from `maintenance_subtree`;
  6. **gather-gate** (added to Round 1): gate `gather_subtree` + `skin_subtree` (`init.rs` ~907–908)
     behind `Bt::HasMaster.not()` so a commanded/grouped bot never equips a skinning knife to gather —
     this kills the *other* half of the skinning-knife oscillation (Round 1 equip-events kill the
     auto-equip-re-equips-staff half; this kills the gather-equips-knife half). Matches the pivot
     (commanded bots do no autonomous economy).

  → kills the poll + BOTH halves of the skinning-knife thrash + the dagger↔staff swap. **Verify live.**
  (Note: factory spawn-gear is equipped directly by the factory, not via `give_item_at`, so no separate
  login/spawn bag-eval is needed for it; the event path is purely for items *received* after spawn.)
- **Round 2** — three sub-increments (owner chose to build the `LeveledUp` handler first):
  - **`LeveledUp` handler — DONE + LIVE-VERIFIED (commit `ba3c6702`).** `BotEvent::LeveledUp { level }` is
    emitted at the host's existing level-up detection (`prepare_bot`) and handled in `process_events` →
    `bot_learn_class_level_spells(true)` + `factory::talents::init_talents_tree_in(incremental)` (self-gating,
    intent-based, never gear per law §7.3); the two 60 s `LearnTrainerSpells`/`ApplyTalentBuild` polls are
    deleted. Verified live: with the polls gone, dinged bots learned spells only via the event, and a L25
    priest advanced its Discipline talents (Unbreakable Will, Improved Power Word: Shield) on the ding.
  - **BiS config + named spec profiles — machinery DONE + LIVE-VERIFIED (BiS *data* deferred).** The
    `ItemReceived` equip is now spec-aware: the host derives the bot's stable spec once and scores every
    carried + equipped gear entry BiS-first / stat-weight-second (`playerbot::itempool::bis::equip_score`
    → `bis_score` (BiS table, **empty today**) `.unwrap_or` `host::live_stat_weight`), passing the
    `(entry, score)` table into world-core via `BotIntent::BotAutoEquipUpgrades { scores }`. `world-core`
    (which owns the equip decision but cannot depend on the itempool scorer — crate boundary) now orders
    candidates by the lexicographic tuple **`(stat_weight, quality, item level)`** instead of
    `(quality, item level)` only, with strict `>` per slot ⇒ never downgrades. An entry the host did not
    score (stat-less item, or a bot with no derivable spec) gets weight `0` and orders purely by
    quality/item-level — the pre-spec behaviour, so no-stat items and unspec'd bots never regress. BiS
    lists are net-new content data (`BIS_TABLE`, a real but currently empty lookup) populated later; until
    then every item falls through to spec-aware stat weights. **Verified live** on a speced L53 priest: it
    equipped a q3/ilvl54 **intellect** neck over a **q4 epic ilvl74 agility** neck (and an ilvl56 strength
    neck) — the old `(quality, itemlevel)` code would have grabbed the epic; and a talentless L17 hunter
    (no spec → weight 0) correctly fell back to quality/item-level, unchanged.
  - **Neuter `factory::randomize` recurrence — DONE + LIVE-VERIFIED (commit `6f79ef45`).** The actual
    periodic re-roll is the random-mgr's `dispatch_randomize` (host `random_mgr_world.rs`), fired when a bot's
    persisted `randomize` event expires (~6–24 h live). Fresh bots (≤ starting level) still get a full first
    roll; *established* bots previously took `factory::randomize(incremental=true)` (UpdateGearSpells —
    re-gear + re-roll talents = the churn), now changed to spells-only `FactoryOp::Train` (matching the
    pre-existing max-level exemption), since the event brain owns their gear (`ItemReceived`) and
    spells/talents (`LeveledUp`). `.bot init` (`dispatch_randomize_first`) is unchanged. Verified live:
    forcing a periodic re-roll on an established L40 rogue left all 17 gear slots byte-identical and spells
    unchanged. (Note: the `prepare_bot` first-entry path is not observably wiping — the guilded/mastered
    majority is `is_random_bot=false` — so it was left as-is.)
  **Verify each live.**
- **Round 3+** — migrate the rest of the chore-belt off polling one behaviour at a time (gather/skin,
  vendor, repair, mail, LFG), each verified live.

## 9. Plumbing map (SCOUTED 2026-07-11 — verify line numbers, code moves)

The scouting is done; these are the concrete sites for Round 1.

- **Event infrastructure (reuse, don't build):** `BotEvent` enum + `BotState::events` queue +
  `process_events` dispatcher already exist and are wired into the tick — see §3 "Scouted". Extend the
  enum + `process_events`; wire producers.
- **Item-add producer (near-choke-point):** `give_item_at` (`crates/world-core/src/world.rs`, ~L52436) is
  the single grant path for **loot pickup, loot-roll awards, quest rewards, vendor buys** (they all call
  `world.give_item(...)` → `give_item_at`; see `loot_state.rs` L805/L1008/L1255, `questgiver_ops.rs`
  L376). **Stragglers that push directly:** trade (`trade_ops.rs` ~L707), mail-take (`mail_ops.rs`
  ~L392/L506), and one direct loot push (`loot_state.rs` ~L1303). Hook `give_item_at` + those three and
  you cover every add path. Emit only when the recipient is a bot.
- **Cross-boundary bridge:** item-adds run in world-core (map thread); `BotState::events` is host-side.
  Carry the signal on **MapData** (a per-bot `inventory_version`/flag on the `Player` entity, or a
  per-map received list) that the host reads each tick → `BotEvent::ItemReceived`. A monotonic
  `inventory_version` bumped at the add sites is the minimal form (change-detect, not a re-scan).
- **Equip path (reuse):** `interface.auto_equip_upgrades()` already flows decide→`BotIntent::
  BotAutoEquipUpgrades`→apply (`bot_decide.rs` L2003/L2750 → `bot_ops.rs::bot_auto_equip_upgrades`, which
  carries the 2026-07-11 targeting fix). `BotIntent::BotEquipNewItemInSlot` exists for a scoped single-
  item equip if we want to score just the received item.
- **Poll to delete:** the `AutoEquipUpgrades` 5 s throttle in `maintenance_subtree`
  (`crates/playerbot/src/bot/init.rs`, the `Seq!(InCombat.not(), throttle(5_000, AutoEquipUpgrades),
  EnchantEquipment)` block).
- **Gather-gate (Round 1):** `gather_subtree` + `skin_subtree` (`init.rs` ~L907–908) → wrap in
  `Seq!(Bt::HasMaster.not(), …)`.
- **Tick phase (confirmed):** `process_events`/`process_commands` run at `bot/tick.rs` L277/L291 in the
  **decide phase** (off-thread, read-only vs the `Sync` snapshot); mutations become `BotIntent`s applied
  on the map thread. So event handlers that equip **emit intents** — consistent with everything else. No
  new unsafe.
- **Round 2 — `factory::randomize` to neuter:** `FactoryOp::Init` / `FactoryOp::LevelUp` in
  `crates/playerbot-host/src/lib.rs` (~L894–903); keep as explicit `.bot init` override only.

## 10. Why this blocks the raid/group work

The scripted role/raid system assigns bots to slots, gear-swaps them to active duty, and coordinates them
per-boss. All of that assumes a bot that **holds a stable spec and stable gear and reacts predictably to
events** (assigned to OT → swap to the OT set; boss phase change → react). A brain that re-rolls gear,
oscillates, and burns CPU on polling cannot carry that. Fix the brain, then build the raids.

---

### Live fixes already shipped this session (symptom-level, separate from this refactor)

Commit `7a4dc8ee` — four movers that made *stationary* bots twitch/drift/swap weapons:
`stop_creature_movement` idempotency (Stay-twitch, live-verified zero drift), maintenance Follow-fallback
gated off in Stay/Passive (live-verified), `MoveOutOfCollision` gated to moving-only, and the
`bot_auto_equip_upgrades` slot-targeting fix (dagger↔staff). These stop the visible oscillation; **this
document is the root-cause fix** that makes them unnecessary and deletes the churn for good.

The `attack` command's delivery path is **proven working live** (a `stay` command landed and the bot
held); its only remaining gap is target-resolution (reading the human master's client-side selection) —
pick that up after the brain refactor.
