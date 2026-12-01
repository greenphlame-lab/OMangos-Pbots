---
area: sweep
slice: "two paths compute the same quantity differently" — round 3
cpp_root: ../mangos-classic
baseline: 5b05f5d8
status: PARITY (F1-F5 resolved 2026-08-05)
generated: 2026-08-05
---

# Summary

A third pass of the pattern that produced this campaign's highest-reach findings: **where two code
paths in this port compute the same quantity differently, one of them is a defect.** Rounds one and
two produced the `MELEE_LEEWAY` predicate, the creature speed multiplier, the energize power byte,
the raid-bind duplication, `CallAssistance`-by-family, `is_friendly`, and the visibility-distance
pair.

**Round three is thin, and the thinness is the result.** Five mechanical detectors were run over the
whole tree — all 9,741 Rust constants cross-compared for same-name/different-value; every Rust
integer constant compared **by number** against 11,879 oracle enum and `#define` values; a
percent-scale audit of every `health_pct` comparison in `crates/content`; the armor, XP, resistance
and skill-cap formulas checked for a second computation; and the creature-construction paths
compared against each other. What survived is one latent classifier bug, one config surface applied
by one of three construction paths, and three wrong-by-number constants. The high-reach seams really
do look worked out.

Four candidates were **refuted** and are recorded at the bottom so the next round does not re-spend
them.

Every finding below was re-verified against the oracle header by number and re-measured against the
live DB by the implementer before it was fixed; none was taken on the sweep's word.

# Findings

## F1: the bot item classifier tests `ITEM_FLAG_PETITION` where it means `ITEM_FLAG_NO_DISENCHANT` [severity: minor]
- C++: `ItemPrototype.h:82-84` — `ITEM_FLAG_PETITION = 0x00002000`, `ITEM_FLAG_HAS_TEXT = 0x00004000`,
  `ITEM_FLAG_NO_DISENCHANT = 0x00008000`. `RandomItemMgr.cpp:1136` classifies
  `proto->Flags & ITEM_FLAG_NO_DISENCHANT` as `ITEM_SOURCE_PVP`.
- Rust: `crates/playerbot/src/itempool/item_info.rs` declared
  `const ITEM_FLAG_NO_DISENCHANT: u32 = 0x0000_2000` — the bit the same oracle enum gives to
  `ITEM_FLAG_PETITION`. The name and the value disagreed.
- The second path that proves it is the port's own data: `vanilla.item_template` holds **exactly one**
  row with `0x2000` set — entry `5863`, "Guild Charter" — against **942** rows carrying `0x8000`.
- Difference, measured:
  ```sql
  WITH flagged AS (SELECT entry FROM vanilla.item_template WHERE (flags & 32768) <> 0),
  qrew AS (SELECT unnest(ARRAY[rewitemid1,rewitemid2,rewitemid3,rewitemid4,rewchoiceitemid1,
                               rewchoiceitemid2,rewchoiceitemid3,rewchoiceitemid4,
                               rewchoiceitemid5,rewchoiceitemid6]) AS item FROM vanilla.quest_template),
  vend AS (SELECT item FROM vanilla.npc_vendor)
  SELECT count(*) FROM flagged f
  WHERE NOT EXISTS (SELECT 1 FROM qrew q WHERE q.item=f.entry)
    AND NOT EXISTS (SELECT 1 FROM vend v WHERE v.item=f.entry);
  -- 298
  ```
  298 items took `ItemSource::Drop`/`None` where upstream gives `Pvp`; the guild charter took `Pvp`.
- Reachability: **latent, not live** — and this is the honest half. Both consumers
  (`itempool/manager.rs:629` and `:740`) branch only on `== ItemSource::Quest`, and the Quest arm
  accepts `None | Pvp` alike, so no bot decision changed. It fires the moment anything branches on
  `Pvp`, and the 298 also carry spurious drop-source creature entries the correct classification
  would leave empty.
- Owner slice: `crates/playerbot/src/itempool/item_info.rs`.
- Resolution (2026-08-05): FIXED — `0x0000_8000`, with the oracle line and the guild-charter
  measurement in the doc. The pin was the interesting part: `classify_source_pvp_flag_wins` wrote
  `flags: ITEM_FLAG_NO_DISENCHANT`, i.e. it agreed with whatever value the constant held, which is
  how it stayed green for the whole time the constant was wrong. Rewritten to pass the literal
  `0x8000`, plus a second case asserting `0x2000` (the guild charter, and nothing else in the live
  table) does **not** classify as PvP. Mutation-checked: restoring `0x2000` fails that test alone.
  The four source arms' order and their `matches!(None | Pvp)` fallthrough were deliberately left
  alone — that shape is upstream's, and changing it while fixing the constant would move the same
  298 items a second way.

## F2: `Rate.Creature.<rank>.{HP,Damage}` was applied by one of the three creature-construction paths [severity: minor]
- C++: both mods live inside `Creature::SelectLevel` — `float damageMod = _GetDamageMod(rank)`
  folded into `damageMulti` (`Creature.cpp:1352`) and
  `health *= _GetHealthMod(rank); if (health < 1) health = 1;` (`:1451`). `SelectLevel` is the one
  routine every construction path funnels through, so DB spawns, event entry-swaps and summons get
  them identically. Its only exemption is `uint32 rank = IsPet() ? 0 : cinfo->Rank` (`:1315`).
- Rust: `world_load.rs`'s ordinary spawn loader applied both inline. `load_event_creature_variants`
  and `creature_stats.rs`'s summon/pet loader called `resolve_creature_stats` +
  `resolve_creature_vitals` and built the `Creature` with no rate multiply anywhere.
- Difference: an event-swapped or summoned creature keeps unscaled HP and melee where a DB spawn of
  the same template is scaled.
- Reachability: **ZERO at the shipped configuration** — all five slots of both `CreatureRankRates`
  default to `1.0` (`config.rs`) and nothing under `config/` sets a `Rate.Creature.*` value. The
  population that diverges the instant an operator raises one:
  ```sql
  SELECT count(*) AS event_variants, count(*) FILTER (WHERE t.rank>0) AS rank_gt0
  FROM vanilla.game_event_creature_data d
  JOIN vanilla.creature c          ON c.guid  = d.guid
  JOIN vanilla.creature_template t ON t.entry = d.entry_id
  WHERE d.entry_id <> 0;
  -- 156 | 53
  ```
  156 event-swap variants, 53 of them elite or better, plus every script and spell summon, which the
  DB cannot count because a summon has no `vanilla.creature` row.
- Owner slice: `crates/world-core/src/entities/creature_stats.rs`,
  `crates/world-core/src/entities/world_load.rs`, `crates/world-core/src/world.rs`.
- Resolution (2026-08-05): FIXED by giving the port the single funnel upstream has.
  `apply_creature_rank_rates(rates, rank, is_pet, health, min, max)` is the one place both mods land,
  and all three construction paths now call it. Two things were checked before writing it:
  **the placement is algebraically upstream's** — every damage arm, the class-stats arm and the
  legacy `MinMeleeDmg * damageMulti` fallback alike, is exactly linear in `damageMod`, so scaling the
  resolved swing afterwards is the same number as folding the rate into `DamageMultiplier` first;
  and **the pet exemption is load-bearing**, so `is_pet` is a parameter rather than an assumption —
  a player pet's swing is rebuilt by `Pet::InitStatsForLevel` afterwards, so the rate must land on
  the `SelectLevel` numbers and let the rebuild overwrite them, which is exactly upstream's order.
  Plumbing the rates into the summon loader pushed it past clippy's argument limit, so its
  environment parameters are grouped as `SummonContext { pool, dbc, rates }`, this codebase's
  existing idiom. `resolve_creature_vitals`' doc comment claimed "no creature-rate config surface
  exists yet"; it was stale and is corrected.
  `the_rank_rates_scale_vitals_and_swing_and_a_pet_is_always_rank_zero` pins all four axes. Its
  fixture deliberately sets **distinct** rates on every slot: the defaults are all `1.0`, which makes
  this helper indistinguishable from the identity function — the zeroed-default trap for this
  quantity. Three mutations (drop the `is_pet` clamp, read `damage` from the `hp` table, drop the
  `.max(1.0)` floor) each fail it and nothing else.

## F3: `EMOTE_ONESHOT_BEG` is 17 in one content file and 20 in the two others; 17 is `EMOTE_ONESHOT_KISS` [severity: trivial]
- C++: `SharedDefines.h:764` `EMOTE_ONESHOT_KISS = 17`, `:767` `EMOTE_ONESHOT_BEG = 20`.
- Rust: `crates/content/src/eastern_kingdoms/battle_of_darrowshire.rs:40` declared
  `EMOTE_ONESHOT_BEG = 17` while `kalimdor/wailing_caverns.rs:227` and `kalimdor/silithus.rs` both
  declare the same name as `20`.
- Difference: Joseph Redpath plays a kiss where upstream plays a beg, once, during
  *The Battle of Darrowshire*. Cosmetic.
- Reachability: no DB rows to count — a hardcoded script constant. Every player who runs the event.
- Owner slice: `crates/content/src/eastern_kingdoms/battle_of_darrowshire.rs`.
- Resolution (2026-08-05): FIXED — `20`, with the oracle line and the name of the emote it actually
  carried in the doc. No test: a bare `assert_eq!(EMOTE_ONESHOT_BEG, 20)` restates the constant and
  pins nothing a reader of the line does not already see.

## F4: `EMOTE_ONESHOT_YES` is 21; the oracle value is 273 and 21 is `EMOTE_ONESHOT_APPLAUD` [severity: trivial]
- C++: `SharedDefines.h:768` `EMOTE_ONESHOT_APPLAUD = 21`, `:816` `EMOTE_ONESHOT_YES = 273`.
- Rust: `crates/content/src/kalimdor/silithus.rs:328` declared `EMOTE_ONESHOT_YES = 21`, used at
  `:1623` for Arygos's nod in the AQ gate event. Every other constant in the same doc block is
  correct against `SharedDefines.h`.
- Corroborated by the port's own data: `dbscripts_on_relay` rows 7464 and 7466 carry `datalong = 21`
  with the comment "Emote OneShotApplaud"; row 30005 carries 273.
- Difference: Arygos applauds where upstream nods. Cosmetic, one beat of the AQ gate cinematic.
- Owner slice: `crates/content/src/kalimdor/silithus.rs`.
- Resolution (2026-08-05): FIXED — `273`. `EMOTE_ONESHOT_BEG = 20` two lines below was already
  correct and is untouched.

## F5: two bot encounter spell ids are one higher than the content scripts they mirror [severity: trivial]
- C++: `boss_golemagg.cpp:32` `SPELL_MAGMA_SPLASH = 13879`; `boss_grobbulus.cpp:41`
  `SPELL_SLIME_SPRAY = 28157`.
- Rust: `crates/playerbot/src/encounters/molten_core/golemagg.rs:16` declared `13880` and
  `crates/playerbot/src/encounters/naxxramas/grobbulus.rs:19` declared `28158`, while
  `crates/content/src/eastern_kingdoms/molten_core.rs:665` and
  `crates/content/src/eastern_kingdoms/naxxramas.rs:562` carry the oracle values and are the ones the
  server actually casts and reacts to. Both bot-side doc comments repeated the wrong number in prose.
- Difference: none today. **Both constants are dead** — `pub`, and referenced nowhere in `crates/`,
  `bin/` or `tools/` outside their own definitions.
- Reachability: **zero**, stated as zero.
- Owner slice: `crates/playerbot/src/encounters/`.
- Resolution (2026-08-05): FIXED — corrected to the oracle values, with provenance tags naming the
  oracle line and the content-side site that agrees, and the two prose numbers corrected with them.
  Deliberately NOT wired into the bot behaviour trees: that would be new behaviour, not a correction.
  They are kept rather than deleted because each sits in a module that is a declared table of its
  encounter's spells, and the neighbouring entries are live.

# Refuted — do not re-spend these

- **`resolve_creature_stats`' fallback drops `DamageMultiplier`.** A real difference in the code, but
  **0 templates** reach that arm on this database.
- **`summon_pet_melee_damage` vs `class_level_melee_damage`.** Not one quantity computed twice:
  `Pet::InitStatsForLevel` (`Pet.cpp:1312`) genuinely computes a pet's swing differently from
  `Creature::SelectLevel`, and both sides are faithful to their own oracle.
- **`SPELL_WINDSOR_INSPIRATION` 20275 vs 20273.** Two different spells:
  `crates/content/src/base/guard.rs:108` is `SPELL_WINDSOR_INSPIRATION_EFFECT` (`guards.cpp:91`) and
  `crates/content/src/eastern_kingdoms/stormwind_city.rs:571` is `SPELL_WINDSOR_INSPIRATION`
  (`stormwind_city.cpp:519`). Both correct.
- **Bot Nefarian 22% vs content 20%.** An invented tactical margin in the bot's model, not a second
  computation of the encounter's threshold.

# What was swept clean, so the next round can skip it

1. All same-named `const`s across the tree with differing values — 9,741 constants, 1,323 collision
   lines triaged. Everything above the noise floor was a genuine different-enum collision or already
   reported in round 2.
2. Every Rust integer `const` compared **by number** against the oracle's explicitly-assigned enum
   and `#define` values — 11,879 oracle symbols, 108 raw hits, all triaged.
3. Percent scale (0.0-1.0 fraction vs 0-100 integer) across all content scripts: every
   `health_pct` comparison resolved through its named constant, **zero** comparing against a value
   > 1.0. Bot-side `boss_hp_pct` is 0-1 at its producer and at every consumer.
4. The armor, XP, resistance and skill-cap formulas: single-sourced, no second computation.

Three variants of the detector that actually worked are **not** yet swept and are the place to start
a round four: match-arm tables (as opposed to constants), enum discriminants and bitflag sets, and
float constants.
