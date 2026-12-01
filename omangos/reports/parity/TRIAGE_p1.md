---
area: triage of all 53 still-OPEN P1 findings (reports/parity/BURNDOWN.tsv)
cpp_root: ../mangos-classic
cpp_head: 2137d9922 (verified)
rust_head: b630a3d2 (main, ahead 65; dirty: combat.rs, world.rs, world/aura_state.rs, world/cast_state.rs)
oracles: data/dbc/*.dbc (1.12 client), postgres vanilla schema @127.0.0.1:5432 (21,811 live characters)
checked: 2026-08-01
result: 5 FIXED, 12 PARTIAL (stay open), 3 REFUTED, 33 still OPEN
---

# Method notes

- Every Rust location was found by symbol, never by the report's line number. Most P1 reports are
  4–20k lines stale (`world.rs` is ~65k lines at this HEAD; one report cited `world.rs:45700` for
  code now at `world.rs:30651`).
- Reachability is **measured** against the live DB / client DBCs. Five findings' own severity
  estimates were contradicted by the count — three upward, two downward. Those are called out.
- **`ACK` was available to nothing.** `docs/porting/M4I_AUDIT.md` "Intentional divergences" holds
  exactly ONE entry (environmental fire absorb, decided 2026-08-01) and its preamble reads
  "Anything not listed here is a bug, not a choice — the port is faithful by default, and
  reachability arguments do not retire work." `docs/porting/UPSTREAM_SYNC.md:1608-1611` is the only
  "Missing — owners" row touching this tier, and the symbol it names (`GetMapEntranceTrigger`) has
  since been ported. So no row below is `ack`.
- **Tree state:** the four dirty files carry one coherent combat/aura batch (hunks at world.rs
  ~572, ~34500, ~56241, ~56303, ~57707, ~58244, ~62639, tests at ~64863). Nothing read below sits
  inside those hunks and nothing looked half-applied.

## Two loud flags

**(a) A report's own "Resolution" section retired a finding on a claim the data refutes.**
`PET_FORMULAS_SWEEP.md`'s trailing Resolution block marks F3 "ACCEPTED (faithful net effect) … The
total happiness granted is the same". It is not: Feed Pet Effect (1539) has `durationindex 18`
(= 20,000 ms in `SpellDuration.dbc`) and `effectamplitude1 = 2000` → **10 periodic-energize ticks**,
each granting the full `benefit`. The port adds `benefit` **once**. Upstream feeds a pet **10×**
what the port does. That Resolution is not a decision on the record and was wrong on the facts; F3
is `open` and its severity should go up, not down.

**(b) Two implemented fixes introduced fresh divergences, filed as new numbered findings.**
`entities__Pet#F1`'s fix landed `pet_levelstats` but applied `Pet::UpdateMaxHealth`'s stamina bonus
to the pet's **base** stamina, where upstream applies it only to stamina *above* the create stat
(which is 0 at init) — every player pet is 78–200% over-statted. And pet persistence landed without
upstream's two slot-eviction statements, leaving **24,316 `character_pet` rows in slot 0** where
upstream permits 312. Both are now `## F8:` and `## F9:` in `reports/parity/entities__Pet.md`.
A third, smaller one is folded into `social__Misc_who_inspect#F2` below (race/class mask bit index).

---

# Findings

## DELTA_new_content_aqu_hint_scourge#F1 — scourge rare-per-camp guard — **OPEN**

- **C++:** `world/scourge_invasion.cpp` `UncommonMinionspawner` scans 100 yd for a live-or-dead
  `NPC_LUMBERING_HORROR`/`BONE_WITCH`/`SPIRIT_OF_THE_DAMNED` and returns `false` before the
  1-in-217 roll.
- **Rust at HEAD:** `crates/content/src/world_scripts/scourge_invasion.rs:319-330`
  (`CampType::next_minion`) — `if rand::rng().random_range(1..=217) == 1 { self.rare() } else
  { self.common() }`, unconditional. Rare entries 14697/16380/16379 confirmed by value
  (scourge_invasion.rs:270-272).
- **Reachability (measured):** `creature_template` 16995 present with 6 live `creature` spawns; the
  rare pair only diverges when two 1/217 rolls land inside `MAX_CAMP_MINIONS = 5`. Cosmetic.
- **Owning file:** `crates/content/src/world_scripts/scourge_invasion.rs`. **No world.rs.**

## DELTA_new_content_aqu_hint_scourge#F2 — deliberate shard adaptations — **OPEN**

- Three player-facing deviations (invented `MAX_CAMP_MINIONS = 5`, omitted `DamageTaken`
  same-faction immunity, Cultist Engineer placed immediately) at
  `crates/content/src/world_scripts/scourge_invasion.rs:353-435` (`NecroticShardAi`).
- **Not `ack`:** neither `M4I_AUDIT.md`'s single Intentional-divergences entry nor any
  `UPSTREAM_SYNC.md` "Missing — owners" row mentions the necrotic shard. The report's own
  "FLAGGED-NEEDS-JUDGMENT" prose is the same author declining their own finding.
- **Action for a human:** record the (b) deadlock rationale in `M4I_AUDIT.md` and this closes as
  `ack`; until then it is an unrecorded behavioural divergence.
- **Owning file:** `crates/content/src/world_scripts/scourge_invasion.rs` + `docs/porting/M4I_AUDIT.md`.
  **No world.rs.**

## DUNGEON_AUDIT_brd#BRD-11 — Five Fat Finger aura script — **OPEN**

- **C++:** `blackrock_depths.cpp:1906-1937` `FiveFatFingerExplodingHeartTechnique` (AuraScript on
  27673) triggers 27676 at ≥5 stacks with the target ≥5 yd from the application position.
- **Rust at HEAD:** absent. `rg '27673|27676' crates/ bin/` returns only
  `crates/db/migrations/vanilla/0002_spell_template_bonus_coefficients.sql:172` (a bulk
  `effectbonuscoefficient1` UPDATE list) and unrelated `ai_playerbot_named_location` fishing rows —
  **no code hit.**
- **Reachability:** Theldren's gladiator Lefty (16049) via Banner of Provocation; without the script
  aura 27673's `effecttriggerspell1 = 0` makes it a no-op. One boss add in BRD.
- **Owning file:** `crates/content` (BRD) + an aura-script hook. **No world.rs.**

## DUNGEON_AUDIT_low_ek#LE-3 — delayed dbscript step loses a despawned GO source — **OPEN**

- **C++:** `Map::GetGameObject` resolves a consumed DB gameobject (it stays in the object store
  pending respawn), so event 619's 3000 ms step finds its chest.
- **Rust at HEAD (report cited `world.rs:45700`; now `world.rs:30651`):** command `10`
  (`TEMP_SPAWN_CREATURE`) opens with `let Some(at) = self.sim.map.get(source).map(Entity::position)
  else { return; };`. `resolve_script_buddies` (world.rs:30287) *does* special-case despawned GOs —
  but only for `RESPAWN_GAMEOBJECT` (9) and `BUDDY_BY_GUID`; the source seed at cmd 10 never
  consults `self.sim.respawn.dormant_objects` / `respawning_objects`.
- **Reachability (measured):** GO **17155 "Defias Gunpowder"** (Deadmines) is `type 3`, `data3 = 1`
  (consumable), `data6 = 619`; `dbscripts_on_event` id 619 has exactly one row —
  `delay 3000, command 10, datalong 634, datalong2 300000, x -18.44, y -617.46`. So **every**
  Deadmines gunpowder loot that closes within 3 s silently drops the Overseer summon. Across the DB:
  188 event + 6 go_use + 23 go_template_use delayed cmd-10 rows exist; 566 consumable chests.
- **Owning file:** `crates/world-core/src/world.rs` (`run_script_command`). **world.rs REQUIRED.**

## DUNGEON_AUDIT_raids_c#RC-15 — Sapphiron ice-block shelter — **OPEN**

- **C++:** `boss_sapphiron.cpp:266-279` `PeriodicIceBolt` — on the periodic tick it casts
  `SPELL_ICEBOLT_IMMUNITY 31800` *and* rewrites `data.spellInfo` to `SPELL_ICEBLOCK_SUMMON`, i.e.
  the encasement **spawns a physical ice block**; `:290-305` `DespawnIceBlock` (30132) removes
  31800/28522 and casts `SPELL_DESPAWN_ICEBLOCK_GO`. The rest of the raid survives Frost Breath by
  standing in a block's LoS shadow.
- **Rust at HEAD:** `crates/content/src/eastern_kingdoms/naxxramas.rs:1651-1658` —
  `ctx.cast_triggered(target, SPELL_ICEBOLT); ctx.cast_triggered(target, SPELL_ICEBOLT_IMMUNITY);`
  then `ctx.cast_triggered(me, SPELL_FROST_BREATH);`. Constants 28522/31800/28524 verified by value
  at naxxramas.rs:1515-1517. No block GO, no 30132 despawn, no dynamic-GO LoS.
- **Reachability:** Naxxramas Sapphiron, 40-man (`instance_template` map 533 tier). Low player
  count, high per-encounter impact — the shelter *is* the fight.
- **Owning file:** `crates/content/src/eastern_kingdoms/naxxramas.rs` + dynamic-GO LoS in spell
  targeting (engine arc). **No world.rs for the scripted stand-in; world.rs for a real LoS arc.**

## DUNGEON_AUDIT_scholo_strat#SS-14 — Dawn's Gambit re-use — **OPEN**

- **C++ (read at HEAD):** `instance_scholomance.cpp:440-448` `HandleDawnGambitEvent` —
  `if (m_uiGambitTransformTimer == 0) { m_uiGambitTransformTimer = 12 * IN_MILLISECONDS; return; }`
  `m_uiGambitTransformTimer = 0;` then the transform. A second flask mid-fuse fires **immediately**.
- **Rust at HEAD:** `crates/content/src/eastern_kingdoms/scholomance.rs:452-454` —
  `if self.gambit_timer_ms.is_none() { self.gambit_timer_ms = Some(GAMBIT_DELAY_MS); }`; a re-use
  while the fuse ticks is dropped. Pinned by a test
  (`re_using_the_dawn_gambit_flask_does_not_restart_its_fuse`), which would have to change.
- **Reachability:** needs two Dawn's Gambit (12368) in one visit. Rare but legal.
- **Owning file:** `crates/content/src/eastern_kingdoms/scholomance.rs`. **No world.rs.**

## PET_FORMULAS_SWEEP#F3 — feed benefit applied once, not over the aura — **OPEN (severity up)**

- **C++:** `SpellEffects.cpp:4708-4720` `EffectFeedPet` —
  `int32 benefit = pet->GetCurrentFoodBenefitLevel(...); … m_caster->CastCustomSpell(nullptr,
  m_spellInfo->EffectTriggerSpell[eff_idx], &benefit, …)`, i.e. `benefit` becomes the **per-tick**
  base points of the triggered periodic energize.
- **Rust at HEAD (report cited `world.rs:28652`; now `world.rs:33471`):** `feed_pet`, world.rs:33505-33513
  — `hunter.happiness = (hunter.happiness + benefit).min(pets::MAX_HAPPINESS);` — one add.
- **The data the report said it could not get (measured):** `vanilla.spell_template` 1539 "Feed Pet
  Effect" → `durationindex 18`, `effectamplitude1 2000`, `effectapplyauraname1 24`
  (PERIODIC_ENERGIZE), `effectbasepoints1 9999` (overridden by `CastCustomSpell`).
  `data/dbc/SpellDuration.dbc` row 18 = **20000 ms**. 20000/2000 = **10 ticks**.
  → **upstream net = 10 × benefit; the port grants 1 × benefit.** At the top food band
  (`benefit 35000`, pets.rs:184-193) upstream restores 350,000 happiness against
  `HAPPINESS_LEVEL_SIZE 333000`; the port restores 35,000.
- **Reachability (measured):** 2,739 hunters of 21,811 live characters (12.6%); feeding is the only
  way a hunter pet keeps loyalty. This is a live, player-visible under-feed, not cosmetic.
- **Owning file:** `crates/world-core/src/world.rs` (`feed_pet`). **world.rs REQUIRED.**

## ai__TotemAI_PetAI#F2 — zero-range totem self-cast fallback — **REFUTED**

- **C++ that contradicts the finding:** `TotemAI::UpdateAI` (TotemAI.cpp:58-115) opens with
  `if (getTotem().GetTotemType() != TOTEM_ACTIVE) return;`, and `Totem::SetTypeBySummonSpell`
  (Totem.cpp:186-198) sets `TOTEM_ACTIVE` **only** when `GetSpellCastTime(totemSpell)` is non-zero.
  The `maxRange == 0 → victim = m_creature` branch is therefore reachable only for a cast-time
  totem spell whose range row has `maxRange == 0`.
- **Measured:** `data/dbc/SpellRange.dbc` has exactly one row with `maxRange == 0.0` — **index 1**.
  Of the 94 `creaturetype = 11` templates, **every** one of the 8 with a cast-time `spell1`
  (Searing Totem I–VI 22048/6350/6351/6352/10435/10436, Scorching Totem 15037, Flame Buffet Totem
  16168) uses **`rangeindex 3`**, never 1. The 78 totems whose `spell1` has `rangeindex 1` are all
  `effect1 = 6` / `effectapplyauraname1 = 23` (PERIODIC_TRIGGER_SPELL) with cast time 0 → all
  `TOTEM_PASSIVE`, which upstream's `UpdateAI` refuses to touch. **No 1.12 input reaches the
  branch.**
- The port arrives at the same observable place by a different route: `spells::is_offensive`
  (spells.rs:2236) is false for all 78 aura-23 spells, so world.rs:35364-35373 self-casts them once
  at arrival — exactly what `Totem::Summon` does for a passive totem. The classification coincides
  with upstream's ACTIVE/PASSIVE split on all 94 templates.
- **Note for a fixer:** the port has no `TOTEM_ACTIVE`/`TOTEM_PASSIVE` model at all (it substitutes
  `is_offensive`). That is a separate latent gap, not this finding.

## ai__TotemAI_PetAI#F3 — pulse cadence is a fixed timer — **OPEN**

- **C++:** `TotemAI::UpdateAI` runs every map update, throttled only by `IsNonMeleeSpellCasted` and
  `IsSpellReady`; `PetAI::UpdateAI` (PetAI.cpp:143-342) likewise.
- **Rust at HEAD:** totem `PULSE_RETRY = Duration::from_secs(1)` at **world.rs:36085-36087**; pet
  `state.next_pulse_at = now + Duration::from_secs(2)` at **world.rs:33151-33153**. Both are
  standalone constants unrelated to the spell's recovery. (The pet arm *does* now apply
  `start_cast_cooldowns` after each cast, world.rs:33172 — the cooldown half is handled; the fixed
  beat is not.)
- **Reachability (measured):** of the pet spells in `petcreateinfo_spell`, only 5 have both
  `recoverytime` and `categoryrecoverytime` under 2000 ms: 3110 Firebolt, 6873 Foul Chill, 9672
  Frostbolt, 17254 Bite, 25163 Oozeling's Disgusting Aura. Firebolt's cast time is 2000 ms
  (`SpellCastTimes.dbc` index 5) so the imp is masked; **Bite (17254) is `castingtimeindex 1` =
  instant with 0 recovery**, so a hunter pet's Bite fires at 0.5/s where upstream is GCD-bound.
  2,739 hunters + 2,201 warlocks.
- **Owning file:** `crates/world-core/src/world.rs`. **world.rs REQUIRED.**

## ai__TotemAI_PetAI#F7 — pet "stop attacking" guards — **OPEN**

- **C++:** `PetAI.cpp:167-186, 351-358` — drop the victim on `IsEvadingHome`,
  `HasAuraPetShouldAvoidBreaking`, or `!m_unit->CanAttack(victim)`.
- **Rust at HEAD:** `pick_pet_autocast` (world.rs:33233-33310) and `pet_can_auto_cast`
  (world.rs:33311-33351) validate only *alive*, focus affordability, and aura-stack saturation.
  `rg 'HasAuraPetShouldAvoidBreaking|avoid_breaking|is_evading_home'` over `crates/ bin/` hits only
  `crates/playerbot/src/engine/bt/battleground.rs:131` (a bot BT node, not the pet AI).
- **Reachability:** any rogue Sap / mage Poly next to a live pet — 2,739 hunters + 2,201 warlocks
  can break someone's CC.
- **Owning file:** `crates/world-core/src/world.rs`. **world.rs REQUIRED.**

## channels__Channel#F1 — built-in channel name matching — **OPEN**

- **C++:** `DBCStores.cpp:734-774` `GetChatChannelsEntryFor` — strips `%s` and uses
  `wname.find(wpattern) != npos`.
- **Rust at HEAD (report cited `dbc/lib.rs:731`; now `:1243`):** `chat_channel_flags`,
  crates/dbc/src/lib.rs:1256-1262 — `wanted.starts_with(prefix.trim()) &&
  wanted.ends_with(suffix.trim())`. Flag constants GENERAL 0x10 / TRADE 0x04 / NOT_LFG 0x08 /
  CITY 0x20 / LFG 0x40 and the DBC bits 0x08/0x20/0x40000 verified by value against `Channel.h`.
- **Reachability:** only a non-stock client can produce a name with leading garbage. Anchoring alone.
- **Owning file:** `crates/dbc/src/lib.rs`. **No world.rs.**

## channels__Channel#F2 — over-length channel name rejected, not truncated — **OPEN**

- **C++:** `ChannelHandler.cpp:22-56` truncates a >128 name with `utf8limit` and joins; a >128
  password is refused with `CHAT_WRONG_PASSWORD_NOTICE`.
- **Rust at HEAD (report cited `world.rs:6863`; the code moved out of world.rs):**
  `crates/world-core/src/world/chat_state.rs:180-182` — `if name.is_empty() || name.len() > 128
  { return; }`. No password-length check anywhere in the Join arm.
- **Reachability:** non-stock client only. Note `name.len()` is bytes vs upstream's code points.
- **Owning file:** `crates/world-core/src/world/chat_state.rs`. **No world.rs.**

## channels__Channel#F3 — guild-recruitment join gate — **OPEN**

- **C++ (read at HEAD):** `Channel.cpp:94-95` — `if (player->GetGuildId() && (GetFlags() == 0x38))
  return;` (0x38 = GENERAL|NOT_LFG|CITY).
- **Rust at HEAD:** `Channels::join`, crates/world-core/src/channels.rs:293-320 — takes
  `(alliance, name, password, who, dbc_flags)`; no guild id is passed in and no flags gate exists.
  The caller (`chat_state.rs:180-192`) has `online: &HashMap<ObjectGuid, OnlinePlayer>` but the
  guild registry lives on the world task, so this needs a threaded guild id.
- **Reachability:** every guilded player who types `/join GuildRecruitment - <city>`.
- **Owning file:** `crates/world-core/src/channels.rs` + `world/chat_state.rs`. **No world.rs.**

## channels__Channel#F4 — ignore filtering on Say and Invite — **OPEN (partial: Say is done)**

- **Say — FIXED:** `crates/world-core/src/world/chat_state.rs:227-232` —
  `if target.ignores.contains(&player) { continue; }` inside the recipient loop, matching
  `Channel::SendMessage`'s `if (!sender || !plr->GetSocial()->HasIgnore(sender))` (Channel.cpp:740-746).
- **Invite — still OPEN:** `Channel.cpp:717` gates the invite notice on
  `!target->GetSocial()->HasIgnore(guid)`. `Channels::invite` (channels.rs:837-880) and its caller
  (`chat_state.rs:276-278`, `registry.invite(alliance, &name, player, find(&target), &target)`)
  never consult the target's ignore list.
- **Also still open:** the moderator empty-sender bypass (`!sender ||`) is not modelled — the Rust
  filter has no moderator distinction.
- **Owning file:** `crates/world-core/src/channels.rs` + `world/chat_state.rs`. **No world.rs.**

## channels__Channel#F5 — owner inquiry reports the real owner — **OPEN (bug-for-bug)**

- **C++ (read at HEAD):** `Channel::SendChannelOwnerResponse` (Channel.cpp:446-477) computes
  `ownerGuid` with a visibility check and then discards it: line 474 is
  `MakeChannelOwner(data, m_name, guid);` where `guid = player->GetObjectGuid()` (line 448).
  Upstream answers "Channel owner is **&lt;you&gt;**".
- **Rust at HEAD:** `Channels::owner_inquiry`, channels.rs:522-546 — resolves `channel.owner`
  (or "Nobody"/"PLAYER_NOT_FOUND"). More correct, not faithful.
- Per the project's bug-for-bug rule this stays `open`; if the maintainer wants to keep the
  corrected behaviour it needs an entry in `M4I_AUDIT.md` "Intentional divergences" (which today
  has one entry, unrelated).
- **Owning file:** `crates/world-core/src/channels.rs`. **No world.rs.**
- Resolution: decided. The requester-guid answer is an upstream bug, filed as U120 in
  `docs/porting/UPSTREAM_BUGS.md`; `owner_inquiry` names the real owner (f94ad5b5). Not mirrored.

## entities__Pet#F1 — pets scale as creatures — **OPEN (partial: the table landed, the AP/damage math did not)**

- **Landed:** `PetLevelStatsStore` (crates/world-core/src/entities/creature_stats.rs:305-395) loads
  `vanilla.pet_levelstats`; `finish_pet_arrival` (world.rs:31856-31868) keys it
  `let pet_entry = if hunter { 1 } else { creature.entry };` — matching
  `GetPetLevelInfo(1, …)` for HUNTER_PET and `GetPetLevelInfo(cInfo->Entry, …)` for SUMMON_PET.
  Armor and strength come straight off the row (creature_stats.rs:418-420).
- **Still divergent — attack power:** `Pet::UpdateAttackPowerAndDamage` (StatSystem.cpp:903-940)
  sets `val = (GetEntry() == 416) ? GetStat(STR) - 10.0f : 2 * GetStat(STR) - 20.0f` for every
  non-guardian pet, then `UpdateDamagePhysical`. `apply_pet_scaling` (creature_stats.rs:406-421)
  touches only health/mana/armor/strength — melee damage is left on
  `class_level_melee_damage` (creature_stats.rs:102-112, `base_melee_attack_power / 14.0`). Its doc
  comment claims that is "what `Pet::InitStatsForLevel` uses for a SUMMON_PET" — true for the
  *weapon damage* seed, **false** for AP, which `UpdateAttackPowerAndDamage` overrides for both pet
  types.
- **Still divergent — hunter-pet weapon damage:** `InitStatsForLevel`'s HUNTER_PET arm
  (Pet.cpp:1272-1277) is `mDmg = (GetAttackTime(BASE_ATTACK) * petlevel) / 2000;
  min = mDmg - mDmg/4; max = (mDmg - mDmg/4) * 1.5` — the creature class-level path is only correct
  for SUMMON_PET (Pet.cpp:1310-1320).
- **Reachability:** 2,739 hunters + 2,201 warlocks of 21,811.
- **See also the new `entities__Pet#F8`** — the health/mana half of this fix is itself wrong.
- **Owning file:** `crates/world-core/src/entities/creature_stats.rs` (+ a world.rs re-stat hook).
  **world.rs light.**

## entities__Pet#F2 — no pet XP or auto-level — **FIXED**

- `give_pet_xp`, **crates/world-core/src/world.rs:40526-40592**: called from the kill path at
  world.rs:40517-40520 (`if source.is_some() { self.give_pet_xp(killer, xp); }`), gated to
  `pets::Aspect::HunterPet`, scaled by `apply_rate(xp, self.sim.config.rate.xp.pet_kill)` inside the
  `level < owner_level` arm, and looping
  `let threshold = self.sim.pet_levelstats.xp_for_pet_level(level); … experience -= threshold;
  level += 1;` with `if level >= owner_level { experience = 0; }`.
- `GetXPForPetLevel` is `PetLevelStatsStore::xp_for_pet_level`
  (entities/creature_stats.rs:378-385): `self.xp_for_level.get(level) / 4` — matches
  `ObjectMgr.h:776` `GetXPForLevel(level)/4`.
- Level-up re-stats through `relevel_pet` (world.rs:40596+) → `apply_pet_scaling`, and training
  points accrue `levels_gained * (loyalty_level - 1)` (Pet.cpp:1140).

## entities__Pet#F4 — no owner level-sync — **OPEN (and now live, because F6 landed)**

- **C++:** `Pet::SynchronizeLevelWithOwner` (Pet.cpp:2197-2216) forces a SUMMON_PET to the owner's
  exact level and caps a HUNTER_PET down to it. Called from **Pet.cpp:388 (the tail of
  `LoadPetFromDB`)**, Player.cpp:2804 and Player.cpp:3005 (owner level change), Level3.cpp:4465.
- **Rust at HEAD:** absent — `rg 'SynchronizeLevelWithOwner|synchronize_level|sync_pet_level'` over
  `crates/ bin/` returns **nothing**. `restore_saved_pet` (world.rs:31682-31731) explicitly opts
  out: `owner_level: Some(u8::try_from(row.level)…), clamp_to_band: false` with the comment
  "Restore at the pet's saved level and health (**no owner-level clamp**; the saved row is the
  source of truth)".
- **Priority changed:** the report said "none observable today (no persistence)". Persistence has
  since landed (F6), so a warlock who levels while their imp is stabled/dismissed gets a
  **stale-level imp** on resummon, and a hunter pet is never capped down. 24,316 persisted pet rows
  exist in the live DB.
- **Owning file:** `crates/world-core/src/world.rs` (`restore_saved_pet` + the give-level path).
  **world.rs REQUIRED.**

## entities__Pet#F5 — pet spell learn + autocast toggle — **FIXED**

- **Autocast toggle:** `CMSG_PET_SPELL_AUTOCAST` is dispatched at
  **bin/vanilla-world/src/server.rs:3319-3325** → `MapData::pet_spell_autocast`
  (world.rs:7801) → `pet_ops::pet_spell_autocast` (world.rs:15776). The bar reflects it:
  world.rs:32086 `let state = if pet.autocast.contains(&spell) { ACT_ENABLED } else …`.
- **Learn:** `resolve_pet_spells(&self.sim.npc_store.pet_create_spells(entry))`
  (world.rs:31879-31881) builds the book from `petcreateinfo_spell`, and `pet_check_learning`
  (world.rs:32822-32838) implements upstream's teach roll —
  `if !owner.is_player() || !rand::rng().random_bool(0.10) { return; } self.learn_spell(owner, learn);`
  — fired from both the autocast volley (world.rs:33170) and the manual button
  (world/pet_ops.rs:104).
- Persisted per pet via `vanilla.pet_spell` (`crates/db/migrations/characters/0045_pet_spell.sql`).

## entities__Pet#F6 — no pet persistence — **OPEN (partial: the pet row landed, auras/cooldowns did not)**

- **Landed:** `crates/world-core/src/pets.rs` — `load_current_pet` (:326), `load_pet_in_slot`
  (:334), `save_pet` (:394), `save_pet_spells`/`load_pet_spells` (:610, :628), `delete_pet` (:660),
  stable slots `slot::{CURRENT, FIRST_STABLE, LAST_STABLE, NOT_IN_SLOT}` (:57-63) matching
  `PetSaveMode`, plus `vanilla.character_stable` (:476, :491). Migrations
  `0043_character_pet.sql`, `0045_pet_spell.sql`, `0054_character_pet_command.sql`. Login restore
  at world.rs:31734-31745 → `restore_saved_pet` (world.rs:31682).
- **Still missing:** `Pet::_SaveAuras`/`_LoadAuras` and `_SaveSpellCooldowns`/`_LoadSpellCooldowns`.
  Measured: `SELECT table_name FROM information_schema.tables WHERE table_schema='vanilla' AND
  table_name LIKE 'pet%'` returns `pet_familystats, pet_levelstats, pet_levelstats_copy,
  pet_name_generation, pet_spell, petcreateinfo_spell` — **no pet aura or pet cooldown table**. A
  pet's buffs and ability cooldowns reset on every relog.
- **See also the new `entities__Pet#F9`** — the save path is missing upstream's slot eviction and
  has leaked 24,316 rows.
- **Owning file:** `crates/world-core/src/pets.rs` + a new migration. **No world.rs for the schema;
  world.rs for the save/restore hooks.**

## entities__Unit_mount#F2 — mounted-speed aura types 32/130/172 — **OPEN (partial: 32 landed, 130/172 did not)**

- **C++:** `SpellAuras.cpp:2889` `HandleAuraModIncreaseMountedSpeed` is bound for all three of 32
  `MOD_INCREASE_MOUNTED_SPEED`, 130 `MOD_MOUNTED_SPEED_ALWAYS`, 172 `MOD_MOUNTED_SPEED_NOT_STACK`
  (`SpellAuraDefines.h:166-307`, values verified).
- **Rust at HEAD (report cited `world.rs:31188`; now `world.rs:57861`):** `run_speed_rate` matches
  `AURA_MOD_DECREASE_SPEED` (33), `AURA_MOD_INCREASE_SPEED` (31) and — new since the report —
  `AURA_MOD_INCREASE_MOUNTED_SPEED` (32) at world.rs:57882-57885, selecting boost by mount state at
  :57888. **130 and 172 are still silently ignored.**
- **Reachability (measured):** exactly 7 spells in `vanilla.spell_template` carry 130 or 172, and
  they are not junk — `7215 Mithril Spurs` (the boots enchant, aura 130, +bp 3),
  `13587 Mount Speed` (aura 130, granted by item **11122 Carrot on a Stick**),
  `13927 Minor Mount Speed`, and `26022/26023 Pursuit of Justice` (Paladin talent, aura 172
  alongside aura 31). **20 live characters already know 26022/26023** (11 + 9), out of 1,101
  paladins; every player with Mithril Spurs or a Carrot on a Stick is affected. The mount's own
  boost is aura 32 and *is* read, so this is a missing top-up, not a dead mount.
- **Owning file:** `crates/world-core/src/world.rs` (`run_speed_rate`). **world.rs REQUIRED.**

## entities__Unit_mount#F3 — AURA_INTERRUPT_FLAG_MOUNTING / _DISMOUNT — **OPEN (reachability far higher than the report estimated)**

- **C++:** `Unit::Mount` (Unit.cpp:8036) removes auras with `AURA_INTERRUPT_FLAG_MOUNTING`
  (0x00020000, `SpellDefines.h:379`); `Unit::Unmount` (Unit.cpp:8052) removes
  `AURA_INTERRUPT_FLAG_DISMOUNT` (0x00000040, `SpellDefines.h:368`).
- **Rust at HEAD:** the machinery exists (`aura_state::interrupt_auras` /
  `interrupt_auras_except`, crates/world-core/src/world/aura_state.rs:1362-1387) but **no caller
  passes either mask.** Every `interrupt_auras` call site (world.rs:1467, 37787, 55300, 55335,
  55373, 56585, 56832, 61612, 61640) uses PVP_ACTIVE / ANIM / STANDING / SHAPESHIFTING /
  MOVING_TURNING / INVULNERABILITY masks. The mount path never calls it.
- **Reachability (measured — the report said "negligible", it is not):** 21 spells carry
  `aurainterruptflags & 0x20000`, including **5118 Aspect of the Cheetah**, **13159 Aspect of the
  Pack**, **546 Water Walking**, **1706 Levitate**, **24450/24452/24453 Prowl**, and critically
  **23333 Warsong Flag** and **23335 Silverwing Flag** — the WSG flag auras the port itself carries
  (`crates/world-core/src/bg_wsg.rs:18-20`, values 23333/23335 verified). Those two have
  `aurainterruptflags = 3801088` = `0x3A0000`, which includes 0x20000. **A WSG flag carrier can
  mount up and keep the flag.** Population touched: 2,739 hunters, 1,082 druids, 2,679 priests,
  1,607 shamans, plus every WSG participant. Only 1 spell (454 "Gallop (TEST)") carries the
  DISMOUNT bit, so that half really is dormant.
- **Owning file:** `crates/world-core/src/world.rs` (the mount/dismount aura apply-remove) +
  `world/aura_state.rs`. **world.rs REQUIRED.**

## entities__Unit_mount#F4 — mount cast-block conditions — **OPEN (and now live)**

- **C++:** `Spell.cpp:5757` returns `SPELL_FAILED_NO_MOUNTS_ALLOWED` for `SPELL_AURA_MOUNTED` in
  (high) water; `Spell.cpp:5788` `SPELL_FAILED_NOT_HERE` for area/no-fly; `Spell.cpp:4620` gates
  outdoor-only; `Unit::Mount` (Unit.cpp:8033) rejects a re-mount with a different mount id.
- **Rust at HEAD:** `crates/world-core/src/world/cast_state.rs` has the *inverse* gate only —
  cast_state.rs:617-620 refuses a normal cast **while** mounted (`Reason::NotMounted`). There is no
  water / indoor / area gate for the mount cast itself; `rg 'NoMountsAllowed|NO_MOUNTS_ALLOWED'`
  over cast_state.rs returns nothing.
- **Priority changed:** the report said "no live consumer". `AURA_MOUNTED = 78` is now implemented
  (`crates/world-core/src/auras.rs:43`, `world/map_data_reads.rs:659-663`,
  `world/item_helpers.rs:52-66`, `world/bot_ops.rs:2794`), so player mounts ship and every one of
  these gates is live.
- **Owning file:** `crates/world-core/src/world/cast_state.rs`. **No world.rs.**

## gameobject__types#F1 — SPELLCASTER (type 22) Use — **OPEN (partial: the cast landed, the gate and the charges did not)**

- **Landed:** `entities::go_type::SPELLCASTER` is declared as `22`
  (crates/world-core/src/entities.rs:1316-1317 — **value checked against `GameObject.h`, correct**)
  and dispatched at world.rs:52578 → `use_spellcaster` (world.rs:52646-52657), which casts
  `object.data[0]` on the user.
- **Still missing, and the report's index mapping is WRONG — read `GameObject.h:256-266`:**
  `spellcaster { uint32 spellId /*0*/; int32 charges /*1*/; uint32 partyOnly /*2*/;
  uint32 allowMounted /*3*/; uint32 large /*4*/; uint32 conditionID1 /*5*/; }`. The finding (and
  the Rust doc comment at world.rs:52641-52643) both say "partyOnly (data1)" and "charges (data2)" —
  **they are swapped.** A fixer following either would gate on the wrong column.
  Upstream `GameObject::Use` (GameObject.cpp:1853-1882) rejects when `partyOnly` and the user is
  not in the owner's group, then `AddUse()` and `if (charges > 0 && !GetUseCount())
  SetUInt32Value(GAMEOBJECT_FLAGS, GO_FLAG_LOCKED)`.
- **Reachability (measured, and it is real):** 17 type-22 templates. With the *correct* indices:
  the six **Mage city portals** (176296/176497/176498/176499/176500/176501 — `data2 = 1`
  partyOnly, `data1 = 0` charges) are summoned by effect 50 (`TRANS_DOOR`, handled at
  world.rs:23284) from spells **10059/11416/11417/11418/11419/11420 `Portal: <city>`** — every one
  of 2,167 mages, and today **anyone, not just the party, can take the portal**. The three
  **Priest Lightwells** (181102/181105/181106 — `data1 = 5` charges, `data2 = 1` partyOnly, from
  spells 724/27870/27871) are usable by non-party players and **never consume a charge or lock**,
  reaching 2,679 priests. The 6 Shattrath portals are TBC (`data1 = data2 = 0`) and 0 type-22 GOs
  are statically spawned — every one is spell-summoned.
- **Owning file:** `crates/world-core/src/world.rs` (`use_spellcaster` + per-GO use counting).
  **world.rs REQUIRED.**

## handlers__GroupHandler#F8 — invite gates — **OPEN (partial: 4 of 5 landed)**

- **Landed** in `apply_invite`, crates/world-core/src/world/group_state.rs:641-718 (the report's
  `world.rs:7331` is stale — the code moved to `world/group_state.rs`):
  ignore (`:684 if target.ignores.contains(&player)` → `PartyResult::IgnoringYou`);
  GM cross-faction bypass (`:678 let cross_faction_blocked = !config.allow_two_side.interaction_group
  && !inviter.gm_mode;`);
  target-already-grouped (`:690`);
  existing-group leader/assistant (`:696 registry.group_of(player).is_some() &&
  !registry.is_leader_or_assistant(player)` → `NotLeader` with an empty name);
  pending-invite (`crates/world-core/src/groups.rs:562 if self.invites.contains_key(&target) {
  return InviteOutcome::AlreadyPending; }` → `AlreadyInGroup`).
- **Still missing — the cross-instance gate.** `GroupHandler.cpp:89-93`:
  `if (initiator->GetInstanceId() != 0 && recipient->GetInstanceId() != 0 &&
  initiator->GetInstanceId() != recipient->GetInstanceId() &&
  initiator->GetMapId() == recipient->GetMapId())` → `ERR_ALREADY_IN_GROUP_S`. `apply_invite` never
  reads `instance_id`. The report said this is "moot until instances exist" — **instances now
  exist** (`world/instance.rs`, `instance_bindings`, `resolve_raid_instance`), so two parties in
  different copies of the same dungeon can now cross-invite.
- **Owning file:** `crates/world-core/src/world/group_state.rs`. **No world.rs.**

## handlers__PetHandler#F4 — pet action button trusts the client — **OPEN (partial: the exploit is closed)**

- **Landed:** `crates/world-core/src/world/pet_ops.rs:86-92` —
  `if !world.sim.controlled.get(pet).is_some_and(|c| c.knows(action)) { return; }` before
  `execute_cast`. The arbitrary-spell-id surface is gone.
- **Still missing** vs `PetHandler.cpp:290-385`: the `IsPassiveSpell` rejection, the `IsSpellReady`
  cooldown gate, and the enemy-AoE implicit-target refusal
  (`TARGET_ENUM_UNITS_ENEMY_AOE_AT_{SRC,DEST,DYNOBJ}_LOC`). `execute_cast`
  (world/cast_state.rs:990-1022 → `execute_cast_inner` :1029) checks focus cost only — **no
  cooldown check at all**, so a spammed `CMSG_PET_ACTION` fires a known ability off cooldown.
- **Reachability (measured):** only **1** spell reachable through `petcreateinfo_spell` carries
  `attributes & 0x40` (PASSIVE), so the passive arm is nearly dead; the cooldown bypass is the real
  remainder and reaches all 4,940 pet-class characters.
- **Owning file:** `crates/world-core/src/world/pet_ops.rs`. **No world.rs.**

## handlers__QueryHandler#F4 — corpse query instance remap — **OPEN (and now live)**

- **C++:** `QueryHandler.cpp:256-289` — when `corpsemapid != player map`, look up `InstanceTemplate`
  and, if `ghost_entrance_map >= 0`, send `mapid = ghost_entrance_map` with the entrance x/y and a
  terrain z, keeping `corpsemapid` as the instance map.
- **Rust at HEAD (report cited `world.rs:22186`; now `world.rs:38591`):** `corpse_query` builds
  `MSG_CORPSE_QUERY_Server::Found { corpse_map: map, map, position }` where **both** are
  `MapId::try_from(self.sim.map_id)`. No instance-template lookup.
- **Priority changed:** the report said "No instances ship yet, so the impact is latent." Instances
  ship. Measured: **33 `instance_template` rows have `ghostentrancemap >= 0`**, and
  `vanilla.corpse` currently holds 3 rows.
- **Owning file:** `crates/world-core/src/world.rs` (`corpse_query`). **world.rs REQUIRED.**

## handlers__QueryHandler#F5 — name query silence vs "Unknown" — **OPEN**

- **C++:** `QueryHandler.cpp:36-54` `SendNameQueryResponse` always sends the packet, substituting
  `GetMangosString(LANG_NON_EXIST_CHARACTER)`.
- **Rust at HEAD:** `bin/vanilla-world/src/query.rs:30-60` — `SELECT name, race, class, gender FROM
  vanilla.character WHERE guid = $1` → `else { return Ok(None); }` for a missing row, and
  `let (Some(race), Some(class), Some(gender)) = … else { return Ok(None); // corrupt race/class/gender }`.
  The caller maps `None` to "send nothing".
- **Reachability:** a guid with no `vanilla.character` row (deleted character referenced by a stale
  guild/mail/social row). Client shows an unresolved name placeholder forever.
- **Owning file:** `bin/vanilla-world/src/query.rs`. **No world.rs.**

## handlers__QueryHandler#F6 — item query spell fields — **OPEN (partial by data: one of three branches is dead)**

- **C++:** `ItemHandler.cpp:354-391` — (a) db cooldown set → send it; (b) both db cooldowns `< 0` →
  send `spell->RecoveryTime / Category / CategoryRecoveryTime` from Spell.dbc; (c) spell not in
  Spell.dbc → send `0,0,0,uint32(-1),0,uint32(-1)`.
- **Rust at HEAD:** `bin/vanilla-world/src/query.rs:216-266` — the five `ItemSpells` are built
  straight from the stored `spellid_N/spelltrigger_N/spellcharges_N/spellcooldown_N/
  spellcategory_N/spellcategorycooldown_N`, with the comment at :217-218 acknowledging the deferral.
- **Reachability (measured):** branch (b): 4,559 item templates have a spell with both cooldowns
  `< 0`, but only **40** of those spells actually carry a non-zero `recoverytime` or
  `categoryrecoverytime` — e.g. `2686 Thunder Ale` (10 s), `2000 Archeus` (8 s),
  `5951 Moist Towelette` (1 s). Those 40 tooltips show 0 instead of the real cooldown.
  Branch (c) is **dead data**: `SELECT count(*) … WHERE spellid_1 <> 0 AND NOT EXISTS (SELECT 1 FROM
  spell_template WHERE id = spellid_1)` → **0**. Tooltip-only; the server gates cooldowns elsewhere.
- **Owning file:** `bin/vanilla-world/src/query.rs`. **No world.rs.**

## handlers__SkillHandler#F3 — pet talent-aura refresh — **REFUTED**

- **The C++ that contradicts it:** `Pet::CastOwnerTalentAuras` (Pet.cpp:2178-2186) at this pinned
  oracle has an **empty body**:
  `if (!GetOwner() || GetOwner()->GetTypeId() != TYPEID_PLAYER) return; Player* pOwner = …;`
  followed by the comment `// Add below code handling spells cast by pet when owner/player has aura
  from talent`. It applies nothing.
- So the `SkillHandler.cpp:33-35` / `:65-66` calls the finding cites are calls to a no-op. There is
  no upstream behaviour to port and no divergence — the finding asserted the function "re-applies
  the owner's talent-derived auras (e.g. Beast Mastery / Unleashed Fury scaling)", which is not what
  this checkout does.
- **Note:** if a future upstream sync fills that body in, re-open. The other two SkillHandler gaps
  (`HandleUnlearnSkillOpcode`, `MSG_TALENT_WIPE_CONFIRM`) are separate findings, unaffected.

## instancing__MapManager#F1 — normal dungeon instance ids not persisted — **OPEN**

- **C++:** `Map::Map` ctor (Map.cpp:213) calls `AddPersistentState(..., IsDungeon(), false)`;
  `MapPersistentStateMgr.cpp:643-668` constructs a `DungeonPersistentState` for **any**
  `IsDungeon()` and calls `SaveToDB()` immediately, so a fresh normal 5-man writes an `instance`
  row. `InitMaxInstanceId` (`SELECT MAX(id) FROM instance`) then resumes above every id ever issued.
- **Rust at HEAD (report cited `world.rs:7042`; the code moved to `world/instance.rs`):** only the
  saved-raid arm writes a row — `resolve_raid_instance` (world/instance.rs:222-287) calls
  `entities::create_raid_instance(pool, id, map, reset, character)` at :273. The soft-dungeon arm
  (world.rs:11331-11345) is `match instance_bindings.get(&(owner, map_id)) { Some(&bound) if
  maps.contains_key(&(map_id, bound)) => bound, _ => { let fresh = instances.allocate(); … } }` with
  **no DB write**; `entities::load_max_instance_id` therefore reseeds from raid ids only.
- **Reachability:** benign today (nothing restart-surviving is keyed by a soft-dungeon id), latent
  the moment per-instance respawn or script state is persisted. Fixable either way, but the "either
  document it" option needs the doc entry, which does not exist.
- **Owning file:** `crates/world-core/src/world/instance.rs` (+ `docs/porting/UPSTREAM_SYNC.md`).
  **world.rs light.**

## instancing__MapPersistentStateMgr#F1 — throttle over-refuses a held copy at the cap — **OPEN**

- **C++:** `Player::CanEnterNewInstance` (Player.cpp:20591-20600) admits at the cap when
  `m_enteredInstances` already contains the resolved id.
- **Rust at HEAD (report cited `world.rs:39798`; now `world.rs:51796-51817`):** the entrance still
  calls `!player.can_enter_new_instance(entities::FRESH_INSTANCE)`, and the comment at
  world.rs:51789-51793 still reads "a player at the cap is refused even when they would re-enter a
  copy they already hold (a narrow, documented over-refusal)". `FRESH_INSTANCE` is `u32::MAX`, never
  a held id, so the check degrades to the pure count test.
- Constants re-verified: `NEW_INSTANCE_LIMIT_PER_HOUR = 5` == `PLAYER_NEW_INSTANCE_LIMIT_PER_HOUR 5`
  (Player.h:80); throttle gated on `map_instance_type == Some(1)` == `IsNonRaidDungeon`
  (world.rs:11382).
- **Reachability:** a player who ran 5 distinct dungeons within the hour and steps back into one.
- **Owning file:** `crates/world-core/src/world.rs` (`try_areatrigger_teleport`) — needs the
  registry-resolved id threaded to the gate. **world.rs REQUIRED.**

## instancing__Map_instance#F1 — instance player cap — **OPEN (partial: the login path enforces it, the entrance does not)**

- **Landed:** the **login** path enforces the cap at **world.rs:11351-11373** — it counts
  `online.values().filter(|occ| occ.map_id == map_id && occ.instance_id == instance_id &&
  occ.gm_level == 0)` against `template.max_players` and, when full, sets
  `player.position = template.ghost_entrance; instance_id = 0;`.
- **Still missing:** the **area-trigger entrance** — the way players actually walk in —
  `try_areatrigger_teleport` (world.rs:51780-51830) checks raid-group lock and the per-hour
  throttle and then teleports, with **no** occupancy test. `rg max_players` over
  `crates/world-core/src/` returns only `entities/instance_db.rs:26,59` (the loader) and
  world.rs:11354/11364 (the login path) — nothing on the entrance path. Upstream refuses with
  `AREA_LOCKSTATUS_INSTANCE_IS_FULL` (`Player.cpp:20213-20218`); the port has no
  `SMSG_TRANSFER_ABORTED { MaxPlayers }` send.
- **Reachability (measured):** `vanilla.instance_template.maxplayers` — Dire Maul 230 = 5,
  Scholomance 289 = 5, Stratholme 329 = 5, Scarlet Monastery 189 = 10, Deadmines 36 = 10,
  Onyxia 249 = 40, ZG 309 = 20, MC 409 = 40. 33 dungeon rows carry a ghost entrance to bounce to.
- **Owning file:** `crates/world-core/src/world.rs` (`try_areatrigger_teleport`) — needs the
  destination copy's occupancy surfaced to the source map task. **world.rs REQUIRED.**

## instancing__Map_instance#F3 — relog inside an instance does not relocate — **FIXED**

- **crates/world-core/src/world.rs:11215-11290**, inside the Login arm:
  `if !config.instance.disable_relocate { … if let Some(saved) = player.instance_id && saved != 0
  && saved != entities::FRESH_INSTANCE && dbc.map_instance_type(saved_map).is_some_and(|kind| kind != 0)`
  → it resolves whether the binding still stands (`find_bound_raid_instance` for
  `reset_delay > 0`, `soft_bind_survives` otherwise), computes
  `let action = relog_instance_action(bound, offline);` from
  `now_unix().saturating_sub(player.logout_time)`, and on a non-`Stay` action does
  `player.position = entrance;` from `map_entrance_triggers.get(&saved_map)`, additionally setting
  `player.instance_id = Some(entities::FRESH_INSTANCE)` for `RelogInstance::FreshCopyAtEntrance`.
- The `disable_relocate` config gate mirrors `CONFIG_BOOL_DISABLE_INSTANCE_RELOCATE`, and the
  15-minute window lives in `relog_instance_action` (`world/instance.rs:166`).
- The `ghost_entrance` field the report called unconsumed is now read at world.rs:11371 as well.

## inventory__Bank#F1 — BagFamily bank-bag preference — **OPEN (measurably dormant)**

- **C++:** `Player::CanBankItem` (Player.cpp:9799-9811) runs step (4) — free slot in a
  family-matching bank bag, gated on `pProto->BagFamily` — **before** step (5), the free core-bank
  slot (:9813-9819).
- **Rust at HEAD (report cited `world.rs:24965`; now `world.rs:45046`):** `bank_space` order is
  same-entry stack (`:45061-45069`) → first free core slot (`:45076-45079`) → first free bank-bag
  slot (`:45080-45090`). `BagFamily` is never consulted.
- **Reachability (measured — lower than the report implied):** only **5** container templates in
  `vanilla.item_template` carry a non-zero `bagfamily`, and 4 of them are `D'Sak's Sack` /
  `D'Sak's Big Sack` / `D'Sak's Sacktastic` / `D'Sak's Small bag` (family 3) with the fifth being
  `Test Herb Bag` (family 6). **Every real 1.12 special bag has `bagfamily = 0` in this DB** —
  Soul Pouch 21340, Felcloth Bag 21341, Core Felcloth Bag 21342, Small Soul Pouch 22243, Box of
  Souls 22244, Herb Pouch 22250, Cenarion Herb Bag 22251, Satchel of Cenarius 22252, and the three
  enchanting bags 22246/22248/22249. 476 non-container items do carry a family, but with no
  family-matching bag to route them to, step (4) is unreachable on live data. Lowest priority in
  the tier.
- **Owning file:** `crates/world-core/src/world.rs` (`bank_space`, `first_free_slot`).
  **world.rs REQUIRED.**

## inventory__Bank#F2 — multi-slot partial deposit — **OPEN**

- **C++:** `CanBankItem` accumulates an `ItemPosCountVec dest` and `BankItem` applies every entry,
  so one AUTOBANK splits an over-large stack across a merge target and a free slot.
- **Rust at HEAD (report cited `world.rs:25043`; now `world.rs:45190`):** `auto_bank_item` is
  `let Some(dest) = self.bank_space(player_guid, &item) else { … }; self.move_item(player_guid,
  (bag, slot), dest);` — exactly one destination. `auto_store_bank_item` (world.rs:45212) mirrors it.
- **Reachability:** every stack deposit where the existing bank stack cannot absorb the whole
  source. Costs a click, loses nothing.
- **Note for a fixer:** this is the shared `move_item` single-destination idiom, not a bank-local
  bug — fixing it here alone would leave the inventory side inconsistent.
- **Owning file:** `crates/world-core/src/world.rs` (`move_item` idiom). **world.rs REQUIRED.**

## mail__MailHandler#F1 — send-attachment gates — **OPEN**

- **C++:** `MailHandler.cpp:196-212` — after `CanBeTraded()`, reject `ITEM_FLAG_CONJURED`, reject a
  non-zero `ITEM_FIELD_DURATION` (both `MAIL_ERR_MAIL_ATTACHMENT_INVALID`), and reject a wrapped
  attachment when `COD > 0` (`MAIL_ERR_CANT_SEND_WRAPPED_COD`).
- **Rust at HEAD (report cited `world.rs:27306`; the code moved to `world/mail_ops.rs`):**
  `crates/world-core/src/world/mail_ops.rs:106-116` — the whole attachment gate is
  `if item.dyn_flags & ITEM_DYNFLAG_BINDED != 0 || bonding == 1 || bonding == 4 { return
  mail_send_status(world, player_guid, R::ErrMailAttachmentInvalid); }`. No conjured flag, no
  duration, no wrapped-COD check.
- **Reachability (measured):** 64 item templates carry `flags & 2` (CONJURED) and 64 carry a
  non-zero `duration` — conjured mage food/water and timed quest items. Mailing them today
  succeeds; upstream refuses.
- **Owning file:** `crates/world-core/src/world/mail_ops.rs`. **No world.rs.**

## maps__Map_object_management#F1 — GetReachableRandomPosition air/water branches — **OPEN**

- **C++:** `Map.cpp:3040-3100` branches on `isFlying` → `GetRandomPointInTheAir` (:2966) and
  `isSwimming` + liquid status → `GetRandomPointUnderWater` (:2930), else the ground query (:2993).
- **Rust at HEAD (report cited `world.rs:49645`; now `world.rs:61032-61046`):** the wander leg is
  `nav.random_point_around((origin.x, origin.y, origin.z), radius)` with the observed-only /
  1-in-N sampling gate, else `pick_wander_point`. `rg 'GetRandomPointInTheAir|GetRandomPointUnderWater|
  is_flying'` over `crates/world-core/src crates/nav/src` returns nothing.
- **Reachability:** flying/aquatic `MOVEMENT_TYPE_RANDOM` creatures walk the floor.
- **Owning file:** `crates/world-core/src/world.rs` + `crates/nav`. **world.rs REQUIRED.**

## maps__Map_object_management#F2 — Map::Add off-map gate replaced by a clamp — **OPEN**

- **C++:** `Map::Add<T>` (Map.cpp:583-617) and `Map::Remove<T>` (:1213-1218) log an error and
  return early when `p.x_coord >= TOTAL_NUMBER_OF_CELLS_PER_MAP`, leaving the object ungridded.
- **Rust at HEAD:** `crates/world-core/src/maps.rs:96-100` —
  `fn coord(v: f32) -> u32 { … cell.clamp(0.0, f64::from(CELLS_PER_MAP - 1)) as u32 }`; `Map::add`
  then indexes the clamped edge cell unconditionally.
- **Reachability:** defensive only — no reproducible input with well-formed DB spawn data. The
  clamp is arguably safer; upstream's *diagnostic* is what is lost.
- **Owning file:** `crates/world-core/src/maps.rs`. **No world.rs.** Cheapest row in the tier.

## maps__Map_object_management#F3 — GetHitPosition — **OPEN**

- **C++:** `Map::GetHitPosition` (Map.cpp:2825-2847) returns the static-vmap + dynamic-tree wall hit.
- **Rust at HEAD:** absent — `rg 'GetHitPosition|hit_position'` over `crates/` returns nothing.
  `crates/nav` exposes `line_of_sight` but no ray-hit query.
- **Reachability:** no caller today — knockback still delegates to the client
  (`SMSG_MOVE_KNOCK_BACK`) and Charge is not a server-driven move. Genuinely latent, but it is a
  missing symbol, not an accepted divergence.
- **Owning file:** `crates/nav`. **No world.rs.**

## maps__Map_relocation#F1 — respawning creature not relocated to its spawn point — **FIXED**

- `relocate_to_spawn_origin`, **crates/world-core/src/world.rs:21691-21709**:
  `let spawn = self.sim.spawn_origins.get(&guid.counter()).copied()?;` … `creature.position = spawn;`
  with an epsilon short-circuit (`RESPAWN_RELOCATE_EPSILON = 0.1`) and the wander re-seed
  `if let Some(wander) = self.sim.wander.units.get_mut(&guid) { wander.origin = spawn; }`.
- The retained DB coordinate the report said did not exist now does: `spawn_origins:
  HashMap<u32, Position>` (world.rs:17130), seeded at world.rs:17692
  (`self.sim.spawn_origins.insert(counter, creature.position);`).
- Called from the plain branch of `respawn_creature` at **world.rs:21851**
  (`let relocated_from = self.relocate_to_spawn_origin(guid);`) with visibility re-fired at both
  ends via `refresh_relocation` (world.rs:21713, world.rs:21894).

## session__login_packets#F2 — redundant empty SMSG_INIT_WORLD_STATES — **OPEN**

- **C++ (read at HEAD):** `Player::SendInitialPacketsBeforeAddToMap` (Player.cpp:18204-18238) sends
  SET_REST_START, BINDPOINTUPDATE, tutorials, InitialSpells, InitialActionButtons,
  `m_reputationMgr.SendInitialReputations()`, `UpdateHonor()`, LOGIN_SETTIMESPEED — and **no**
  world-states packet. The single populated `SendInitWorldStates` comes from
  `SendInitialPacketsAfterAddToMap` → `UpdateZone` (Player.cpp:18248).
- **Rust at HEAD:** `crates/world-core/src/session.rs:179` — `worldport_packets` still ends with
  `init_world_states_packet(map, area, &[])`, an empty states packet, and world.rs sends a second
  populated one after entry.
- **Also worth fixing while there:** the comment at session.rs:175-179 justifies the packet as
  "upstream: `Player::SendInitialPacketsBeforeAddToMap`'s `WorldState::FillInitialWorldStates`
  call" — that call does not exist in this oracle.
- **Owning file:** `crates/world-core/src/session.rs`. **No world.rs.**

## session__login_packets#F3 — before-add packet order — **OPEN**

- **C++ order (Player.cpp:18206-18234):** SET_REST_START → BINDPOINTUPDATE → tutorials →
  **INITIAL_SPELLS → ACTION_BUTTONS → INITIALIZE_FACTIONS** → LOGIN_SETTIMESPEED (last).
- **Rust order:** `session.rs:57-72` puts LOGIN_VERIFY_WORLD, ACCOUNT_DATA_TIMES,
  **LOGIN_SETTIMESPEED at the head**; then `worldport_packets` (session.rs:111-181) emits
  SET_REST_START → BINDPOINTUPDATE → TUTORIAL_FLAGS → **INITIALIZE_FACTIONS → INITIAL_SPELLS →
  ACTION_BUTTONS** → INIT_WORLD_STATES.
- Two inversions: time-speed head-vs-tail, and factions before spells/buttons.
- **Reachability:** all four packets set independent client state; no observed client bug. Pure
  wire-sequence fidelity. Cheap, and it lands in the same file as F2.
- **Owning file:** `crates/world-core/src/session.rs`. **No world.rs.**

## social__Misc_who_inspect#F2 — `/who` filters — **OPEN (partial: filters landed, the mask bit index is off by one)**

- **Landed** in `respond_who`, **crates/world-core/src/world/social_state.rs:210-315** (the
  report's `world.rs:7420` is stale): guild-name substring (`:278-281`), zone list (`:271-274`),
  up-to-4 search strings against player+guild name (`:284-292`), the same-team gate with the
  `AllowTwoSide.WhoList` / GM bypass (`:240`), and the **GM-visibility gate**
  (`:249 if !asker.is_gm() && u32::from(entry.gm_level) > config.gm.in_who_list_level`).
- **Still divergent — the race/class mask bit index.** Upstream `HandleWhoOpcode`
  (MiscHandler.cpp:189-197) is
  `uint32 class_ = pl->getClass(); if (!(classmask & (1 << class_))) continue;` and
  `uint32 race = pl->getRace(); if (!(racemask & (1 << race))) continue;` — bit index = the **raw
  id**, with no `-1` normalisation anywhere in the handler (I read it from the `recv_data >>
  racemask` at :95 through the loop). The Rust shifts one lower:
  social_state.rs:260-269 `filters.race_mask & (1 << u32::from(entry.race).saturating_sub(1))` and
  `filters.class_mask & (1 << u32::from(entry.class).saturating_sub(1))`. A class-filtered `/who`
  therefore matches the neighbouring class id. The Rust also treats `mask == 0` as "match any"
  where upstream's `!(0 & anything)` matches nobody.
- **Also still divergent:** upstream's search-string loop also matches the **area name**
  (MiscHandler.cpp:237-253); social_state.rs:283 says so in a comment and omits it.
- **Reachability:** every `/who` with a class or race filter, across all 21,811 characters.
- **Owning file:** `crates/world-core/src/world/social_state.rs`. **No world.rs.**

## social__Misc_who_inspect#F4 — SetSheathed — **OPEN (partial: the range check landed)**

- **Landed:** `set_sheathed`, **crates/world-core/src/world.rs:54614-54622** —
  `const MAX_SHEATH_STATE: u8 = 3; if sheath >= MAX_SHEATH_STATE { return; }`, matching
  `CombatHandler.cpp:64-78`.
- **Still divergent:** world.rs:54631 is
  `self.broadcast_raw_near(player_guid, &[(UNIT_FIELD_BYTES_2, u32::from(sheath))])` — a full 32-bit
  write where upstream does `SetByteValue(UNIT_FIELD_BYTES_2, UNIT_BYTES_2_OFFSET_SHEATH_STATE=0,
  sheathed)`. The code's own comment at :54627-54629 concedes it "would need a read-modify-write the
  moment another BYTES_2 sub-byte is tracked". The creature-side path already does track byte 1
  (`creature_sheath_state`, world.rs:34436-34453, builds a full `word`), so the two sides are
  inconsistent.
- **Reachability:** latent for players today (no other player BYTES_2 sub-byte is populated), live
  for creatures the moment a player-side byte 1 lands.
- **Owning file:** `crates/world-core/src/world.rs`. **world.rs REQUIRED.**

## social__Misc_who_inspect#F5 — SetSelection reputation visibility — **FIXED**

- **crates/world-core/src/world.rs:15566-15577**, the `MapCommand::SetSelection` arm:
  `if target.is_empty() { task.sim.selections.remove(&player); } else {
  task.sim.selections.insert(player, target); }` then **`task.broadcast_target_field(player,
  target);`** and **`task.reveal_faction_of(player, target);`**, with the comment citing
  `HandleSetSelectionOpcode`'s trailing `GetReputationMgr().SetVisible(factionTemplateEntry)`.
- Both halves the finding named (the `UNIT_FIELD_TARGET` broadcast to observers and the reputation
  `SetVisible`) are present.

## spawn_groups__SpawnGroup#F1 — per-member chance re-rolls — **OPEN (dormant)**

- **C++:** `SpawnGroup::Spawn` (SpawnGroup.cpp:308-330) caches the roll in `m_chosenSpawns[dbGuid]`
  and reuses it on every later pass, clearing only on a full wipe (:87-99).
- **Rust at HEAD:** `plan_spawns`, crates/world-core/src/spawn_groups.rs:368 —
  `if member.chance != 0 && rng.random_range(1..=100) > u32::from(member.chance) { … }`, rolled
  fresh each call. `rg 'chosen_spawns|m_chosenSpawns|HasChancedSpawns'` over `crates/` returns
  nothing.
- **Reachability (measured):** `SELECT count(*) FILTER (WHERE chance <> 0), count(*) FROM
  vanilla.spawn_group_spawn` → **2 of 4530**. Dormant on shipped content; lowest priority alongside
  `inventory__Bank#F1`.
- **Owning file:** `crates/world-core/src/spawn_groups.rs` + the map-task group state.
  **world.rs light (`plan_group_cycle` call site).**

## taxi__Taxi#F1 — start-node distance / existence guard — **OPEN**

- **C++:** `Player::ActivateTaxiPathTo` (Player.cpp:17293-17321) looks `nodes[0]` up in
  `sTaxiNodesStore` (→ `ERR_TAXINOSUCHPATH`), rejects `ERR_TAXITOOFARAWAY` for another map or
  > `2*INTERACTION_DISTANCE`, and `ERR_TAXIUNSPECIFIEDSERVERERROR` for a position-less node reached
  from a taxi master.
- **Rust at HEAD (report cited `world.rs:21716`; the code moved to `world/taxi_state.rs`):**
  `activate_taxi`, crates/world-core/src/world/taxi_state.rs:275-360 — validates node-known
  (`taxi_known`), fare, alive/combat, not-already-flying, and per-leg route existence, then
  **`let _ = npc; // interact-range checks ride on the client's own menu flow`** (:357).
  `dbc.taxi_node_position` exists (crates/dbc/src/lib.rs:502) and is used elsewhere
  (world.rs:38990, :48560, :62101) — just not here.
- **Reachability:** anti-cheat hardening only; a legitimate client always opens the flight map at
  the node it stands on.
- **Owning file:** `crates/world-core/src/world/taxi_state.rs`. **No world.rs.**

## transports__Transports#F1 — segment length kept in f64 — **OPEN (cosmetic, real)**

- **C++:** `spline.cpp:161-179` `SegLengthCatmullRom` returns `float`; `spline.impl.h:79-89`
  accumulates those f32 results into the f64 `lengths` array — each segment is rounded to f32
  before the sum.
- **Rust at HEAD:** `crates/world-core/src/transports.rs:216-224` — `fn seg_length(&self, index:
  usize) -> f64` with `length += f64::from((next - current).length());` and no f32 narrowing.
- **Reachability:** sub-millimetre at yard scale; `DistFromPrev` is narrowed to f32 in both. Real
  but unobservable. Keep for a numeric-parity sweep, not a dispatch of its own.
- **Owning file:** `crates/world-core/src/transports.rs`. **No world.rs.**

## transports__Transports#F2 — degenerate-path floor — **OPEN (dormant)**

- **C++:** `TransportMgr.cpp:79-126` accepts a taxi path down to the point where the keyframe loop
  `1..size-1` plus `MANGOS_ASSERT(!keyFrames.empty())` survives, i.e. ≥3 nodes (one keyframe).
- **Rust at HEAD:** `crates/world-core/src/transports.rs:341` — `if path.len() < 4 { return None }`.
- **Reachability:** all nine classic `MO_TRANSPORT` routes have far more than 4 nodes; a stricter
  floor with no live input.
- **Owning file:** `crates/world-core/src/transports.rs`. **No world.rs.** Pairs with F1.

## wire__MovementInfo#F1 — relay forwards client ctime — **OPEN**

- **C++ (read at HEAD):** `MovementInfo::Read` (Unit.cpp:224-250) sets
  `stime = sWorld.GetCurrentMSTime();` **first**, then `data >> ctime;` into a separate field;
  `MovementInfo::Write` (Unit.cpp:270-296) emits `data << stime;`. `HandleMovementOpcodes`
  (MovementHandler.cpp:386-389) builds the observer packet as
  `data << mover->GetPackGUID(); movementInfo.Write(data);` — so observers always get **server**
  time.
- **Rust at HEAD (report cited `crates/wire/src/lib.rs:494`; now `:752`):** `movement_relay_body`
  is `write_packed_guid(mover, &mut out); out.extend_from_slice(movement_bytes);` — the inbound
  bytes verbatim, so the time slot carries the sender's `ctime`.
- **Reachability:** every relayed movement packet from every player; manifests as observer-side
  extrapolation error proportional to client clock skew.
- **Note:** `UPSTREAM_SYNC.md:296-298` claims the relay forwards bytes that `HandleMovementOpcodes`
  "re-serializ[es] [with] the identical layout" — layout-identical, not byte-identical. The doc
  should be corrected with the fix.
- **Owning file:** `crates/wire/src/lib.rs` (+ the relay call site in
  `bin/vanilla-world/src/server.rs`). **No world.rs.**

## wire__MovementInfo#F2 — fall_time modeled as f32 — **REFUTED**

- **C++:** `Object.h:885 uint32 fallTime;`, `data >> fallTime` (Unit.cpp:247) / `data << fallTime`
  (Unit.cpp:292) — 4 LE bytes.
- **Rust at HEAD:** `crates/wire/src/lib.rs:130` `let fall_time = read_f32(r)?;` and `:181`
  `out.extend_from_slice(&info.fall_time.to_le_bytes());` — also 4 LE bytes, and
  `f32::{from,to}_le_bytes` are bit-preserving, so the wire is **identical**. The finding's own body
  says "Difference: NONE on the wire".
- **No consumer reads it numerically:** `rg fall_time crates/ bin/` outside the wire crate returns
  only literal `fall_time: 0.0` initialisers (`crates/world-core/src/update.rs:343` and 18 sites in
  `bin/vanilla-world/src/e2e.rs`) plus one `let _fall_time = walk.u32()?;` in an e2e byte walker.
- There is no input that produces divergent behaviour. Keep the note in the report so a future
  consumer treats it as u32 milliseconds; there is nothing for a fixer to change.

## world__ObjectMgr_levelinfo_areatrigger#F2 — GetGoBackTrigger / GetMapEntranceTrigger — **OPEN (partial: the entrance half landed)**

- **`GetMapEntranceTrigger` — DONE.** `entities::map_entrance_triggers`,
  **crates/world-core/src/entities/areatrigger_db.rs:100-130**, including the partial order
  `AreaTriggerTeleport::is_less_or_equal_than` (:76-87 — `required_level <= … && required_item <= …
  && required_item2 <= … && required_quest <= …`, matching `AreaTrigger::IsLessOrEqualThan`) and the
  ascending-id walk that reproduces upstream's `std::map` iteration, with the instanceable /
  open-world most-vs-least-gated split. Built once at world.rs:10885 and consumed by the login
  relocation at world.rs:11274.
- **`GetGoBackTrigger` — still absent.** `rg 'go_back|GoBack'` over
  `crates/world-core/src/entities/areatrigger_db.rs crates/world-core/src/world.rs` returns
  nothing. Upstream (`ObjectMgr.cpp:6643`) picks the trigger leading *out of* a map and is consumed
  by the corpse/repop relocation (`Player.cpp:1950, 4462, 18340`) and hearthstone-type effects
  (`SpellEffects.cpp:4350`, `Spell.cpp:5633`, `MovementHandler.cpp:118`). `AreaTrigger::IsMinimal`
  has no counterpart either.
- **Not `ack`:** `docs/porting/UPSTREAM_SYNC.md:1608-1611` is a genuine "Missing — owners" row, but
  the only symbol it names is `GetMapEntranceTrigger`, which has since shipped; `GetGoBackTrigger`
  appears in no ledger row (`rg 'GetGoBackTrigger' docs/porting/UPSTREAM_SYNC.md` → no hit). The
  row should be re-scoped as part of the fix.
- **Owning file:** `crates/world-core/src/entities/areatrigger_db.rs` + the consumers in
  `crates/world-core/src/world.rs`. **world.rs light.**

---

# Batches

Ordered cheapest-and-most-reachable first, grouped by owning file so the non-`world.rs` batches can
run **in parallel** while the single-owner `world.rs` queue drains serially.

## Batch A — `crates/world-core/src/world.rs` (SERIAL, single owner). Do in this order.

The whole batch is one queue; the ordering is by reachability × cost.

1. **`PET_FORMULAS_SWEEP#F3`** — `feed_pet` (world.rs:33471). Multiply by the tick count or apply
   the real periodic aura. 10× under-feed, 2,739 hunters. Smallest diff, biggest measured error.
2. **`entities__Unit_mount#F3`** — route mount/dismount through
   `aura_state::interrupt_auras(self, unit, 0x0002_0000 / 0x40)`. Closes the **WSG flag-carrier
   mount** hole plus Cheetah/Pack/Prowl/Levitate/Water Walking. 21 spells, BG-affecting.
3. **`entities__Unit_mount#F2`** — `run_speed_rate` (world.rs:57861): fold aura 130 and 172 into
   `boost_mounted`. 7 spells, incl. Mithril Spurs, Carrot on a Stick, Pursuit of Justice (20 chars
   already have it). Three lines beside the existing 32 arm.
4. **`gameobject__types#F1`** — `use_spellcaster` (world.rs:52646): add the `data[2]` partyOnly gate
   and the `data[1]` charge/`GO_FLAG_LOCKED` consume. **Read `GameObject.h:256-266` first — the
   report and the current doc comment have data1/data2 swapped.** Mage portals + Lightwell.
5. **`DUNGEON_AUDIT_low_ek#LE-3`** — script cmd 10 (world.rs:30651): resolve a GO source through
   `dormant_objects`/`respawning_objects` too (or snapshot the position at queue time). Deadmines
   gunpowder, every run.
6. **`ai__TotemAI_PetAI#F7`** — re-validate the pet victim in `pick_pet_autocast` (world.rs:33233):
   attackable, not CC'd-with-avoid-aura, not evading home.
7. **`entities__Pet#F4`** — `SynchronizeLevelWithOwner` on restore (world.rs:31682) and on owner
   level-up. Now live because persistence landed.
8. **`handlers__QueryHandler#F4`** — `corpse_query` (world.rs:38591): remap through the instance
   template's `ghostentrancemap` (33 rows have one).
9. **`instancing__Map_instance#F1`** — enforce `max_players` on the area-trigger entrance
   (world.rs:51780), not just at login (world.rs:11351).
10. **`instancing__MapPersistentStateMgr#F1`** — thread the resolved instance id (or
    `entered_instances` membership) into the same gate. **Do together with 9 — same function.**
11. **`ai__TotemAI_PetAI#F3`** — drive the pet/totem pulse off recovery time + a per-tick retry;
    delete the 2 s (world.rs:33153) and 1 s (world.rs:36085) constants.
12. **`social__Misc_who_inspect#F4`** — read-modify-write byte 0 of `UNIT_FIELD_BYTES_2`
    (world.rs:54631) instead of the whole word.
13. **`maps__Map_object_management#F1`** — air/underwater wander branches (world.rs:61034, needs
    `crates/nav` support first — see Batch F).
14. **`inventory__Bank#F2`** — multi-destination `move_item`. Touches the shared idiom; schedule
    with an inventory-wide pass, not alone.
15. **`inventory__Bank#F1`** — BagFamily preference in `bank_space` (world.rs:45046). **Measurably
    dormant** (every real 1.12 special bag has `bagfamily = 0`); last in the queue.

## Batch B — `crates/world-core/src/world/*.rs` sub-modules (PARALLEL with A and with each other)

Each of these is a distinct file; none needs `world.rs`.

- **B1 `world/social_state.rs`** — `social__Misc_who_inspect#F2`: change
  `1 << (race - 1)` / `1 << (class - 1)` to `1 << race` / `1 << class` (social_state.rs:260-269) to
  match `MiscHandler.cpp:189-197`, drop the `mask != 0` "any" shortcut, and add the area-name arm to
  the search-string loop. Highest-reachability non-world.rs row.
- **B2 `world/pet_ops.rs`** — `handlers__PetHandler#F4`: add the passive + `IsSpellReady` +
  enemy-AoE-target gates before `execute_cast` (pet_ops.rs:86-104).
- **B3 `world/group_state.rs`** — `handlers__GroupHandler#F8`: add the cross-instance same-map gate
  (`GroupHandler.cpp:89-93`) to `apply_invite`.
- **B4 `world/mail_ops.rs`** — `mail__MailHandler#F1`: conjured (64 items) / duration (64 items) /
  wrapped-COD gates at mail_ops.rs:106-116.
- **B5 `world/cast_state.rs`** — `entities__Unit_mount#F4`: the mount `CheckCast` water / indoor /
  area gates. **Coordinate — this file is currently dirty.**
- **B6 `world/taxi_state.rs`** — `taxi__Taxi#F1`: `nodes[0]` existence + `2*INTERACTION_DISTANCE`
  guard using `dbc.taxi_node_position`.
- **B7 `world/instance.rs`** — `instancing__MapManager#F1`: persist (or document) soft-dungeon ids.

## Batch C — channels (PARALLEL) — `crates/world-core/src/channels.rs`, `world/chat_state.rs`, `crates/dbc/src/lib.rs`

One dispatch, four findings, all in the same two-file neighbourhood:
`channels__Channel#F3` (guild gate — needs the guild id threaded into `join`),
`#F4` (invite-side ignore filter + moderator bypass),
`#F2` (truncate at 128 by UTF-8 boundary + password-length refusal, chat_state.rs:180),
`#F1` (`contains(&needle)` instead of `starts_with`/`ends_with`, dbc/lib.rs:1256).
`#F5` (owner inquiry) is a **maintainer decision** — either mirror upstream's requester-guid bug or
add an `M4I_AUDIT.md` "Intentional divergences" entry. Do not silently pick.
Resolution: `#F5` is settled as upstream bug U120 (fixed, not mirrored); see that row above.

## Batch D — pets, non-world.rs (PARALLEL) — `crates/world-core/src/entities/creature_stats.rs`, `crates/world-core/src/pets.rs`

Do these **before** Batch A's pet rows; they are the numeric foundation.
1. **`entities__Pet#F8` (new)** — `apply_pet_scaling` must NOT add the base stamina/intellect
   bonus. Every player pet is 78–200% over-statted today.
2. **`entities__Pet#F9` (new)** — `save_pet` must run upstream's slot-eviction UPDATE and the
   hunter-pet owner-scoped DELETE. 24,316 leaked rows to clean up.
3. **`entities__Pet#F1` (residual)** — the `2*STR-20` / imp-416 `STR-10` attack power and the
   HUNTER_PET `(attackTime*level)/2000` weapon damage.
4. **`entities__Pet#F6` (residual)** — `pet_aura` + pet spell-cooldown tables and their save/load.

## Batch E — session + query + wire (PARALLEL, cheap)

- **E1 `crates/world-core/src/session.rs`** — `session__login_packets#F2` (drop the empty
  INIT_WORLD_STATES at session.rs:179 and fix its comment) **and** `#F3` (reorder: time-speed last,
  factions after action buttons). One dispatch, two rows, no behavioural risk.
- **E2 `bin/vanilla-world/src/query.rs`** — `handlers__QueryHandler#F5` ("Unknown" placeholder) and
  `#F6` (Spell.dbc cooldown fallback for the 40 affected items; the `!spell` zeroing branch is dead
  data and can be a one-line guard). One dispatch, two rows.
- **E3 `crates/wire/src/lib.rs` + `bin/vanilla-world/src/server.rs`** — `wire__MovementInfo#F1`:
  re-stamp bytes 4..8 of `movement_bytes` with server ms time in `movement_relay_body`
  (wire/lib.rs:752). Hot path — measure.

## Batch F — maps / nav / transports / spawn groups (PARALLEL, low reachability)

- **F1 `crates/world-core/src/maps.rs`** — `maps__Map_object_management#F2`: warn-and-reject
  off-map coordinates instead of clamping (maps.rs:96). Cheapest single row in the whole tier.
- **F2 `crates/nav`** — `maps__Map_object_management#F3` (`GetHitPosition`) and the air/underwater
  point generators that unblock Batch A item 13.
- **F3 `crates/world-core/src/transports.rs`** — `transports__Transports#F1` + `#F2` together.
  Both are numeric-parity only; one dispatch or defer both.
- **F4 `crates/world-core/src/spawn_groups.rs`** — `spawn_groups__SpawnGroup#F1`: 2 of 4530 rows
  are chanced. Defer unless a content batch touches the file.

## Batch G — content scripts (PARALLEL) — `crates/content`

- **G1 `crates/content/src/eastern_kingdoms/naxxramas.rs`** — `DUNGEON_AUDIT_raids_c#RC-15`.
  Highest per-encounter impact in the batch. Needs a design call first: dynamic-GO LoS in spell
  targeting (engine arc, would land in world.rs) vs. a scripted proximity stand-in (content-only).
- **G2 `crates/content` (BRD)** — `DUNGEON_AUDIT_brd#BRD-11`: the 27673 aura script. Needs a
  periodic-trigger substitution hook.
- **G3 `crates/content/src/eastern_kingdoms/scholomance.rs`** — `DUNGEON_AUDIT_scholo_strat#SS-14`:
  fire immediately on re-use; the existing test
  `re_using_the_dawn_gambit_flask_does_not_restart_its_fuse` must be inverted.
- **G4 `crates/content/src/world_scripts/scourge_invasion.rs`** — `DELTA_…#F1` (rare-per-camp scan)
  and `#F2` (needs a maintainer decision recorded in `M4I_AUDIT.md`, else port the three
  deviations back). One dispatch.

## Maintainer decisions needed before a fixer can act

Three rows are not engineering questions:
- `channels__Channel#F5` — keep the corrected owner, or mirror the upstream bug?
  Resolution: keep the corrected owner; filed as U120 in `docs/porting/UPSTREAM_BUGS.md`.
- `DELTA_new_content_aqu_hint_scourge#F2` — accept the three shard adaptations, or port them back?
- `instancing__MapManager#F1` — persist soft-dungeon ids, or write down that they are ephemeral?

Each closes as `ack` the moment it is written into `docs/porting/M4I_AUDIT.md` "Intentional
divergences". Until then all three are `open` — that section holds exactly one entry, and its
preamble says anything not listed there is a bug.

---

```
DELTA_new_content_aqu_hint_scourge#F1	open	crates/content/src/world_scripts/scourge_invasion.rs:319-330 CampType::next_minion rolls random_range(1..=217)==1 unconditionally; upstream UncommonMinionspawner scans 100yd for 14697/16380/16379 first. Rare entries verified by value at scourge_invasion.rs:270-272.	Content-only, no world.rs. Cosmetic (1/217 inside MAX_CAMP_MINIONS=5).
DELTA_new_content_aqu_hint_scourge#F2	open	crates/content/src/world_scripts/scourge_invasion.rs:353-435 NecroticShardAi: invented MAX_CAMP_MINIONS=5, omitted DamageTaken same-faction immunity, Cultist Engineer placed immediately. Not in M4I_AUDIT.md Intentional divergences (1 entry, environmental fire absorb) nor any UPSTREAM_SYNC.md Missing-owners row.	MAINTAINER DECISION. Record it in M4I_AUDIT.md to close as ack; the report's own FLAGGED-NEEDS-JUDGMENT prose is not a decision on the record.
DUNGEON_AUDIT_brd#BRD-11	open	rg '27673|27676' crates/ bin/ hits only migrations/vanilla/0002_spell_template_bonus_coefficients.sql:172 (bulk coefficient UPDATE) and ai_playerbot fishing rows - no code. Upstream blackrock_depths.cpp:1906-1937 FiveFatFingerExplodingHeartTechnique.	Content + a periodic-trigger substitution hook. Aura 27673 has effecttriggerspell1=0, so it is a literal no-op today. Theldren/Lefty 16049 only.
DUNGEON_AUDIT_low_ek#LE-3	open	world.rs:30651 script command 10 opens 'let Some(at) = self.sim.map.get(source).map(Entity::position) else { return; }'; resolve_script_buddies (world.rs:30287) only special-cases despawned GOs for RESPAWN_GAMEOBJECT(9)/BUDDY_BY_GUID. Report cited world.rs:45700 - stale.	world.rs REQUIRED. Measured: GO 17155 Defias Gunpowder type=3 data3=1 data6=619; dbscripts_on_event 619 = one row delay 3000 command 10 datalong 634. Every Deadmines gunpowder loot.
DUNGEON_AUDIT_raids_c#RC-15	open	naxxramas.rs:1651-1658 casts 28522+31800 on the five and 28524 on self; upstream boss_sapphiron.cpp:266-279 PeriodicIceBolt rewrites data.spellInfo to SPELL_ICEBLOCK_SUMMON (spawns the block GO) and :290-305 DespawnIceBlock(30132) removes it. No block GO, no LoS shelter in Rust.	Content + (for the faithful version) dynamic-GO LoS in spell targeting. Constants 28522/31800/28524 verified at naxxramas.rs:1515-1517.
DUNGEON_AUDIT_scholo_strat#SS-14	open	instance_scholomance.cpp:440-448 HandleDawnGambitEvent: timer==0 arms 12s and returns, otherwise transforms IMMEDIATELY. scholomance.rs:452-454 'if self.gambit_timer_ms.is_none()' drops the re-use.	Content-only. Test re_using_the_dawn_gambit_flask_does_not_restart_its_fuse pins the wrong behaviour and must be inverted. Needs two item 12368 in one visit.
PET_FORMULAS_SWEEP#F3	open	world.rs:33505-33513 feed_pet adds benefit once. Upstream SpellEffects.cpp:4708-4720 CastCustomSpell passes benefit as the PER-TICK base points of 1539; spell_template 1539 durationindex=18 amplitude=2000, SpellDuration.dbc row 18 = 20000ms => 10 ticks. Port under-feeds 10x.	world.rs REQUIRED. SEVERITY UP: the report's own Resolution block marks this ACCEPTED on the claim 'the total is the same' - the DBC data refutes it. 2739 hunters of 21811 characters.
ai__TotemAI_PetAI#F2	refuted	TotemAI.cpp:59-63 returns unless TOTEM_ACTIVE; Totem.cpp:186-198 SetTypeBySummonSpell sets ACTIVE only for a cast-time totem spell. SpellRange.dbc has exactly one maxRange==0 row (index 1); all 8 cast-time totem spell1 values (22048/6350/6351/6352/10435/10436/15037/16168) use rangeindex 3, and all 78 rangeindex-1 totem spells are effect 6 / aura 23 with cast time 0 (PASSIVE).	No 1.12 input reaches the branch. Separately: the port models no TOTEM_ACTIVE/PASSIVE split (it uses spells::is_offensive, spells.rs:2236), which coincides on all 94 totem templates.
ai__TotemAI_PetAI#F3	open	world.rs:36085-36087 PULSE_RETRY=1s (totem) and world.rs:33151-33153 next_pulse_at = now + 2s (pet) are standalone constants; upstream TotemAI/PetAI UpdateAI run every tick gated only by IsSpellReady. The pet arm does now apply start_cast_cooldowns (world.rs:33172) - that half is handled.	world.rs REQUIRED. Measured: only 5 petcreateinfo spells have both cooldowns <2s; 3110 Firebolt is masked (cast time 2000ms, SpellCastTimes.dbc idx 5) but 17254 Bite is castingtimeindex 1 (instant) with 0 recovery.
ai__TotemAI_PetAI#F7	open	pick_pet_autocast (world.rs:33233-33310) and pet_can_auto_cast (world.rs:33311-33351) validate only alive + focus + aura-stack; no CanAttack, no HasAuraPetShouldAvoidBreaking, no IsEvadingHome. rg over crates/ bin/ hits only playerbot/src/engine/bt/battleground.rs:131.	world.rs REQUIRED. Upstream PetAI.cpp:167-186, 351-358. Pets break Sap/Poly for 4940 pet-class characters.
channels__Channel#F1	open	crates/dbc/src/lib.rs:1256-1262 chat_channel_flags uses wanted.starts_with(prefix.trim()) && wanted.ends_with(suffix.trim()); upstream DBCStores.cpp:734-774 uses wname.find(wpattern). Report cited dbc/lib.rs:731 - stale.	No world.rs. Flag values GENERAL 0x10/TRADE 0x04/NOT_LFG 0x08/CITY 0x20/LFG 0x40 and DBC bits 0x08/0x20/0x40000 re-verified against Channel.h. Non-stock client only.
channels__Channel#F2	open	crates/world-core/src/world/chat_state.rs:180-182 'if name.is_empty() || name.len() > 128 { return; }'; upstream ChannelHandler.cpp:22-56 utf8limit-truncates to 128 and joins, and refuses a >128 password with CHAT_WRONG_PASSWORD_NOTICE (also absent). Report cited world.rs:6863 - the code moved out of world.rs.	No world.rs. Also note name.len() counts bytes vs upstream's code points.
channels__Channel#F3	open	crates/world-core/src/channels.rs:293-320 Channels::join takes (alliance, name, password, who, dbc_flags) - no guild id, no flags gate. Upstream Channel.cpp:94-95 'if (player->GetGuildId() && (GetFlags() == 0x38)) return;'.	No world.rs. Needs the caller (world/chat_state.rs:180-192) to thread the guild id in from the world-task guild registry.
channels__Channel#F4	open	PARTIAL - Say side FIXED at world/chat_state.rs:227-232 ('if target.ignores.contains(&player) { continue; }' == Channel.cpp:740-746). REMAINING: the Invite notice is unfiltered - Channels::invite (channels.rs:837-880) and its caller (chat_state.rs:276-278) never check the target's ignore list (upstream Channel.cpp:717), and the moderator empty-sender bypass ('!sender ||') is not modelled.	No world.rs.
channels__Channel#F5	open	Channel.cpp:474 MakeChannelOwner(data, m_name, guid) passes the REQUESTER's guid (guid = player->GetObjectGuid(), :448); the computed ownerGuid is dead. channels.rs:522-546 owner_inquiry resolves channel.owner instead.	MAINTAINER DECISION. Bug-for-bug rule says match the oracle; keeping the corrected behaviour needs an M4I_AUDIT.md Intentional-divergences entry. No world.rs.
entities__Pet#F1	open	PARTIAL - pet_levelstats landed: PetLevelStatsStore (entities/creature_stats.rs:305-395) + finish_pet_arrival (world.rs:31856-31868, 'let pet_entry = if hunter { 1 } else { creature.entry }'). REMAINING: Pet::UpdateAttackPowerAndDamage (StatSystem.cpp:903-940) '2*STR-20' / entry-416 'STR-10' is not ported - apply_pet_scaling (creature_stats.rs:406-421) leaves melee on class_level_melee_damage (creature_stats.rs:107, base_melee_attack_power/14.0); and the HUNTER_PET weapon damage '(attackTime*petlevel)/2000' (Pet.cpp:1272-1277) is not ported either.	Owning file crates/world-core/src/entities/creature_stats.rs (world.rs light). The doc comment at creature_stats.rs:401-405 claims the class-level path is what InitStatsForLevel uses for SUMMON_PET - true for weapon damage, false for AP. See new F8 for the health/mana half.
entities__Pet#F2	fixed	world.rs:40526-40592 give_pet_xp, called from the kill path at world.rs:40517-40520; GetXPForPetLevel = PetLevelStatsStore::xp_for_pet_level (entities/creature_stats.rs:378-385, 'xp_for_level.get(level)/4' == ObjectMgr.h:776); levels while 'level < owner_level' with 'if level >= owner_level { experience = 0; }'; relevel_pet re-stats and training points accrue levels_gained*(loyalty_level-1) (Pet.cpp:1140).	Rate.Pet.XP.Kill applied inside the below-owner gate as apply_rate(xp, config.rate.xp.pet_kill).
entities__Pet#F4	open	rg 'SynchronizeLevelWithOwner|synchronize_level|sync_pet_level' over crates/ bin/ returns NOTHING. restore_saved_pet (world.rs:31682-31731) sets 'owner_level: Some(row.level), clamp_to_band: false' with the comment 'no owner-level clamp; the saved row is the source of truth'. Upstream calls it at Pet.cpp:388 (LoadPetFromDB tail), Player.cpp:2804 and :3005.	world.rs REQUIRED. PRIORITY UP: the report said 'none observable today (no persistence)' - persistence has since landed (F6) and vanilla.character_pet holds 24316 rows, so stale-level pets are live.
entities__Pet#F5	fixed	CMSG_PET_SPELL_AUTOCAST dispatched at bin/vanilla-world/src/server.rs:3319-3325 -> MapData::pet_spell_autocast (world.rs:7801) -> pet_ops::pet_spell_autocast (world.rs:15776); bar reflects it at world.rs:32086 ('if pet.autocast.contains(&spell)'). Learn: resolve_pet_spells (world.rs:31879) from petcreateinfo_spell + pet_check_learning (world.rs:32822-32838, the 10% teach roll) fired from world.rs:33170 and world/pet_ops.rs:104.	Persisted per pet via vanilla.pet_spell (migrations/characters/0045_pet_spell.sql).
entities__Pet#F6	open	PARTIAL - the pet row landed: crates/world-core/src/pets.rs load_current_pet(:326)/load_pet_in_slot(:334)/save_pet(:394)/save_pet_spells(:610)/delete_pet(:660), PetSaveMode slots (:57-63), vanilla.character_stable (:476,:491), migrations 0043/0045/0054, login restore world.rs:31734 -> restore_saved_pet (world.rs:31682). REMAINING: Pet::_SaveAuras/_LoadAuras and _SaveSpellCooldowns/_LoadSpellCooldowns - 'SELECT table_name FROM information_schema.tables WHERE table_schema=vanilla AND table_name LIKE pet%' returns no pet aura or pet cooldown table.	Owning file crates/world-core/src/pets.rs + a new migration. A pet's buffs and ability cooldowns reset on every relog. See new F9 for the leaked rows.
entities__Unit_mount#F2	open	PARTIAL - aura 32 landed at world.rs:57882-57885 (AURA_MOD_INCREASE_MOUNTED_SPEED, selected by mount state at :57888). REMAINING: 130 MOD_MOUNTED_SPEED_ALWAYS and 172 MOD_MOUNTED_SPEED_NOT_STACK are still ignored, though SpellAuras.cpp:2889 binds all three. Report cited world.rs:31188 - now world.rs:57861.	world.rs REQUIRED. Measured: 7 spells carry 130/172 - 7215 Mithril Spurs (boots enchant), 13587 Mount Speed (item 11122 Carrot on a Stick), 13927, 26022/26023 Pursuit of Justice (paladin talent). 20 live characters already know 26022/26023.
entities__Unit_mount#F3	open	The interrupt machinery exists (world/aura_state.rs:1362-1387 interrupt_auras/_except) but no caller passes MOUNTING 0x20000 or DISMOUNT 0x40 - every call site (world.rs:1467, 37787, 55300, 55335, 55373, 56585, 56832, 61612, 61640) uses other masks. Upstream Unit.cpp:8036/8052.	world.rs REQUIRED. REACHABILITY MUCH HIGHER THAN THE REPORT SAID: 21 spells carry 0x20000, including 23333 Warsong Flag and 23335 Silverwing Flag (aurainterruptflags 3801088 = 0x3A0000) which the port itself carries at bg_wsg.rs:18-20 - a WSG flag carrier can mount and keep the flag. Also 5118/13159 Aspects, 546, 1706, 24450/24452/24453 Prowl. Only spell 454 (TEST) carries DISMOUNT.
entities__Unit_mount#F4	open	world/cast_state.rs:617-620 has only the inverse gate (refuse a normal cast while mounted, Reason::NotMounted). No water/indoor/area gate for the mount cast; rg 'NoMountsAllowed|NO_MOUNTS_ALLOWED' over cast_state.rs returns nothing. Upstream Spell.cpp:5757/5788/4620 + Unit.cpp:8033.	No world.rs (world/cast_state.rs, currently dirty). PRIORITY UP: the report said 'no live consumer' - AURA_MOUNTED 78 is now implemented (auras.rs:43, world/map_data_reads.rs:659-663, world/item_helpers.rs:52-66), so player mounts ship.
gameobject__types#F1	open	PARTIAL - the arm landed: entities.rs:1316-1317 SPELLCASTER=22 (value checked vs GameObject.h) dispatched at world.rs:52578 -> use_spellcaster (world.rs:52646-52657) casting data[0]. REMAINING: partyOnly and the charges/GO_FLAG_LOCKED consume (GameObject.cpp:1853-1882).	world.rs REQUIRED. WARNING: GameObject.h:256-266 is spellId=0, charges=1, partyOnly=2 - BOTH the finding and the current doc comment (world.rs:52641-52643) have data1/data2 SWAPPED. Measured with the correct indices: 6 Mage city portals 176296/176497-176501 are partyOnly=1 (spells 10059/11416-11420, effect 50 handled at world.rs:23284) and 3 Lightwells 181102/181105/181106 are charges=5 partyOnly=1 (spells 724/27870/27871). 2167 mages, 2679 priests.
handlers__GroupHandler#F8	open	PARTIAL - 4 of 5 landed in world/group_state.rs:641-718 (report cited world.rs:7331 - stale): ignore :684, GM cross-faction bypass :678, target-already-grouped :690, leader/assistant :696, pending-invite groups.rs:562. REMAINING: the cross-instance same-map gate, GroupHandler.cpp:89-93 ('initiator->GetInstanceId() != recipient->GetInstanceId() && same map' -> ERR_ALREADY_IN_GROUP_S) - apply_invite never reads instance_id.	No world.rs. The report called this 'moot until instances exist'; instances now exist (world/instance.rs, resolve_raid_instance), so it is live.
handlers__PetHandler#F4	open	PARTIAL - the arbitrary-spell exploit is closed at world/pet_ops.rs:86-92 ('if !world.sim.controlled.get(pet).is_some_and(|c| c.knows(action)) { return; }'). REMAINING vs PetHandler.cpp:290-385: IsPassiveSpell rejection, IsSpellReady cooldown gate, and the enemy-AoE implicit-target refusal. execute_cast (world/cast_state.rs:990 -> :1029) checks focus cost only - no cooldown check at all.	No world.rs. Measured: only 1 spell reachable via petcreateinfo_spell has attributes & 0x40 (passive), so the cooldown bypass is the real remainder - 4940 pet-class characters.
handlers__QueryHandler#F4	open	world.rs:38591-38611 corpse_query builds MSG_CORPSE_QUERY_Server::Found { corpse_map: map, map, position } with BOTH from MapId::try_from(self.sim.map_id); no InstanceTemplate lookup. Upstream QueryHandler.cpp:256-289 sends ghost_entrance_map + entrance x/y when corpsemapid != player map. Report cited world.rs:22186 - stale.	world.rs REQUIRED. PRIORITY UP: report said 'no instances ship yet'. Measured: 33 instance_template rows have ghostentrancemap >= 0; vanilla.corpse holds 3 rows.
handlers__QueryHandler#F5	open	bin/vanilla-world/src/query.rs:30-60 returns Ok(None) both when the vanilla.character row is missing and when race/class/gender fail to parse; the caller maps None to 'send nothing'. Upstream QueryHandler.cpp:36-54 always sends, substituting LANG_NON_EXIST_CHARACTER.	No world.rs. Pairs with F6 in one query.rs dispatch.
handlers__QueryHandler#F6	open	bin/vanilla-world/src/query.rs:216-266 emits the stored spellid/trigger/charges/cooldown/category/category_cooldown verbatim; no Spell.dbc fallback, no !spell zeroing. Upstream ItemHandler.cpp:354-391.	No world.rs. Measured: branch (b) - 4559 templates have both cooldowns <0 but only 40 of those spells carry a non-zero recoverytime/categoryrecoverytime (2686 Thunder Ale 10s, 2000 Archeus 8s, 5951 Moist Towelette 1s). Branch (c) is DEAD DATA - 0 item spells are missing from spell_template. Tooltip only.
handlers__SkillHandler#F3	refuted	Pet::CastOwnerTalentAuras (Pet.cpp:2178-2186) has an EMPTY body at this oracle - 'if (!GetOwner() || GetOwner()->GetTypeId() != TYPEID_PLAYER) return; Player* pOwner = ...;' then the comment '// Add below code handling spells cast by pet when owner/player has aura from talent'. The SkillHandler.cpp:33-35 / :65-66 calls the finding cites are calls to a no-op.	No upstream behaviour to port. Re-open if a future sync fills the body in. The other two SkillHandler gaps (HandleUnlearnSkillOpcode, MSG_TALENT_WIPE_CONFIRM) are separate findings and unaffected.
instancing__MapManager#F1	open	world/instance.rs:222-287 resolve_raid_instance is the only DB writer (create_raid_instance at :273); the soft-dungeon arm at world.rs:11331-11345 calls instances.allocate() with no DB write, so load_max_instance_id reseeds from raid ids only. Upstream Map.cpp:213 + MapPersistentStateMgr.cpp:643-668 SaveToDB() for ANY IsDungeon(). Report cited world.rs:7042 - the code moved to world/instance.rs.	MAINTAINER DECISION (persist, or document as ephemeral in the Instancing ledger). Benign today; latent the moment restart-surviving state is keyed by a soft-dungeon id. world.rs light.
instancing__MapPersistentStateMgr#F1	open	world.rs:51796-51817 still calls !player.can_enter_new_instance(entities::FRESH_INSTANCE) (u32::MAX, never a held id), with the over-refusal still documented in the comment at world.rs:51789-51793. Upstream Player.cpp:20591-20600 short-circuits on find(instanceId). Report cited world.rs:39798 - stale.	world.rs REQUIRED - same function as instancing__Map_instance#F1, do them together. NEW_INSTANCE_LIMIT_PER_HOUR=5 == Player.h:80 re-verified; throttle gated on map_instance_type==Some(1) == IsNonRaidDungeon.
instancing__Map_instance#F1	open	PARTIAL - the LOGIN path enforces the cap at world.rs:11351-11373 (counts non-GM occupants vs template.max_players, relocates to template.ghost_entrance). REMAINING: try_areatrigger_teleport (world.rs:51780-51830) - the way players actually walk in - has NO occupancy test; rg max_players over crates/world-core/src hits only entities/instance_db.rs:26,59 and world.rs:11354/11364. No SMSG_TRANSFER_ABORTED { MaxPlayers } send exists.	world.rs REQUIRED. Measured instance_template.maxplayers: DM 230=5, Scholo 289=5, Strat 329=5, Deadmines 36=10, SM 189=10, Ony 249=40, ZG 309=20, MC 409=40.
instancing__Map_instance#F3	fixed	world.rs:11215-11290 in the Login arm: 'if !config.instance.disable_relocate' + the saved-instance guard, resolves whether the bind survives (find_bound_raid_instance for reset_delay>0, soft_bind_survives otherwise), computes 'let action = relog_instance_action(bound, offline)' from now_unix()-player.logout_time, and on a non-Stay action sets 'player.position = entrance' from map_entrance_triggers.get(&saved_map) (world.rs:11274), plus instance_id = FRESH_INSTANCE for FreshCopyAtEntrance.	The 15-minute window lives in relog_instance_action (world/instance.rs:166); ghost_entrance is also consumed at world.rs:11371.
inventory__Bank#F1	open	world.rs:45046-45092 bank_space order is same-entry stack (:45061) -> first free core slot (:45076) -> first free bank-bag slot (:45080); BagFamily is never consulted. Upstream Player.cpp:9799-9811 runs the family-matching-bag free slot BEFORE the core slot at :9813. Report cited world.rs:24965 - stale.	world.rs REQUIRED but LOWEST PRIORITY - measured: only 5 container templates have bagfamily<>0 and 4 are 'D'Sak's ...' plus 'Test Herb Bag'. Every real 1.12 special bag (21340/21341/21342/22243/22244 soul, 22250/22251/22252 herb, 22246/22248/22249 enchanting) has bagfamily=0, so step (4) is unreachable on live data.
inventory__Bank#F2	open	world.rs:45190-45207 auto_bank_item resolves one dest from bank_space and calls move_item once; auto_store_bank_item (world.rs:45212) mirrors it. Upstream CanBankItem accumulates an ItemPosCountVec and BankItem applies every entry. Report cited world.rs:25043 - stale.	world.rs REQUIRED. This is the shared move_item single-destination idiom, not a bank-local bug - schedule with an inventory-wide pass so the two sides stay consistent.
mail__MailHandler#F1	open	world/mail_ops.rs:106-116 - the whole attachment gate is 'if item.dyn_flags & ITEM_DYNFLAG_BINDED != 0 || bonding == 1 || bonding == 4'. No conjured flag, no ITEM_FIELD_DURATION, no wrapped-COD check (upstream MailHandler.cpp:196-212). Report cited world.rs:27306 - the code moved to world/mail_ops.rs.	No world.rs. Measured: 64 item templates carry flags & 2 (CONJURED) and 64 carry a non-zero duration.
maps__Map_object_management#F1	open	world.rs:61032-61046 the wander leg is nav.random_point_around(origin, radius) with no isFlying/isSwimming dispatch; rg 'GetRandomPointInTheAir|GetRandomPointUnderWater|is_flying' over crates/world-core/src crates/nav/src returns nothing. Upstream Map.cpp:3040-3100. Report cited world.rs:49645 - stale.	world.rs + crates/nav. Blocked on nav point generators (Batch F2) landing first.
maps__Map_object_management#F2	open	crates/world-core/src/maps.rs:96-100 'fn coord(v: f32) -> u32 { ... cell.clamp(0.0, f64::from(CELLS_PER_MAP - 1)) as u32 }' pins off-map objects to a border cell; upstream Map.cpp:583-617 logs an error and does NOT add.	No world.rs - crates/world-core/src/maps.rs only. Cheapest single row in the tier. Defensive: no reproducible input with well-formed spawn data; the lost artefact is upstream's diagnostic.
maps__Map_object_management#F3	open	rg 'GetHitPosition|hit_position' over crates/ returns nothing; crates/nav exposes line_of_sight (lib.rs:94) but no ray-hit query. Upstream Map.cpp:2825-2847.	crates/nav, no world.rs. No caller today (knockback delegates via SMSG_MOVE_KNOCK_BACK, Charge is not server-driven) - a genuinely missing symbol, not an accepted divergence. Unblocks F1's air/water work.
maps__Map_relocation#F1	fixed	relocate_to_spawn_origin (world.rs:21691-21709): 'let spawn = self.sim.spawn_origins.get(&guid.counter()).copied()?;' ... 'creature.position = spawn;' with RESPAWN_RELOCATE_EPSILON=0.1 and the wander re-seed 'wander.origin = spawn'. Backed by spawn_origins: HashMap<u32, Position> (world.rs:17130) seeded at world.rs:17692. Called from the plain respawn branch at world.rs:21851 with refresh_relocation firing visibility at both ends (world.rs:21713, :21894).	The retained DB spawn coordinate the report said did not exist now does.
session__login_packets#F2	open	crates/world-core/src/session.rs:179 worldport_packets still ends with init_world_states_packet(map, area, &[]). Upstream Player::SendInitialPacketsBeforeAddToMap (Player.cpp:18204-18238) sends NO world-states packet - the single populated one comes from SendInitialPacketsAfterAddToMap -> UpdateZone (Player.cpp:18248).	No world.rs. Also fix the comment at session.rs:175-179, which cites a 'WorldState::FillInitialWorldStates call' that does not exist in SendInitialPacketsBeforeAddToMap. Pairs with F3.
session__login_packets#F3	open	session.rs:57-72 emits LOGIN_SETTIMESPEED at the HEAD; worldport_packets (session.rs:111-181) emits INITIALIZE_FACTIONS before INITIAL_SPELLS and ACTION_BUTTONS. Upstream Player.cpp:18206-18234 order is SET_REST_START, BINDPOINTUPDATE, tutorials, INITIAL_SPELLS, ACTION_BUTTONS, SendInitialReputations, then LOGIN_SETTIMESPEED LAST.	No world.rs. Pure wire-sequence fidelity - all four packets set independent client state. Pairs with F2 in one dispatch.
social__Misc_who_inspect#F2	open	PARTIAL - filters landed in world/social_state.rs:210-315 (guild :278, zones :271, search strings :284, GM gate :249, cross-faction :240). REMAINING: the mask BIT INDEX is off by one - social_state.rs:260-269 uses '1 << (race-1)' / '1 << (class-1)' where MiscHandler.cpp:189-197 is '1 << class_' / '1 << race' with no normalisation anywhere in the handler; and mask==0 is treated as 'any' where upstream matches nobody; and the search-string loop omits upstream's area-name arm (MiscHandler.cpp:237-253, conceded in the comment at social_state.rs:283).	No world.rs. Report cited world.rs:7420 - stale. NEW DIVERGENCE INTRODUCED BY THE FIX: a class-filtered /who matches the neighbouring class id, across all 21811 characters.
social__Misc_who_inspect#F4	open	PARTIAL - the range check landed at world.rs:54617-54622 (MAX_SHEATH_STATE=3, reject >=). REMAINING: world.rs:54631 broadcasts (UNIT_FIELD_BYTES_2, u32::from(sheath)) - a full 32-bit write where CombatHandler.cpp:64-78 does SetByteValue(..., offset 0, sheathed). The code's own comment at :54627-54629 concedes it.	world.rs REQUIRED. The creature side already tracks byte 1 (creature_sheath_state, world.rs:34436-34453 builds a full word), so the two paths are inconsistent.
social__Misc_who_inspect#F5	fixed	world.rs:15566-15577 MapCommand::SetSelection arm: stores/clears the selection, then 'task.broadcast_target_field(player, target);' and 'task.reveal_faction_of(player, target);' with the comment citing HandleSetSelectionOpcode's trailing GetReputationMgr().SetVisible(factionTemplateEntry).	Both halves the finding named (UNIT_FIELD_TARGET broadcast + reputation SetVisible) are present.
spawn_groups__SpawnGroup#F1	open	crates/world-core/src/spawn_groups.rs:368 'if member.chance != 0 && rng.random_range(1..=100) > u32::from(member.chance)' rolls fresh on every plan_spawns call; rg 'chosen_spawns|m_chosenSpawns|HasChancedSpawns' over crates/ returns nothing. Upstream SpawnGroup.cpp:308-330 caches in m_chosenSpawns and clears only on a full wipe (:87-99).	world.rs light (plan_group_cycle call site). Measured DORMANT: 'count(*) FILTER (WHERE chance<>0), count(*) FROM vanilla.spawn_group_spawn' = 2 of 4530.
taxi__Taxi#F1	open	world/taxi_state.rs:275-360 activate_taxi validates node-known/fare/alive/combat/not-flying/route, then 'let _ = npc; // interact-range checks ride on the client's own menu flow' (:357). No nodes[0] lookup, no 2*INTERACTION_DISTANCE or cross-map reject. Upstream Player.cpp:17293-17321. Report cited world.rs:21716 - the code moved to world/taxi_state.rs.	No world.rs. dbc.taxi_node_position already exists (crates/dbc/src/lib.rs:502) and is used at world.rs:38990/:48560/:62101. Anti-cheat hardening only.
transports__Transports#F1	open	crates/world-core/src/transports.rs:216-224 'fn seg_length(&self, index: usize) -> f64' accumulates 'f64::from((next - current).length())' with no f32 narrowing; upstream spline.cpp:161-179 SegLengthCatmullRom returns float and spline.impl.h:79-89 sums those f32 results.	No world.rs. Sub-millimetre, unobservable, but a real numeric divergence. Batch with F2 or defer both.
transports__Transports#F2	open	crates/world-core/src/transports.rs:341 'if path.len() < 4 { return None }'; upstream TransportMgr.cpp:79-126 survives on >=3 nodes (one keyframe).	No world.rs. DORMANT: all nine classic MO_TRANSPORT routes have far more than 4 nodes. Batch with F1.
wire__MovementInfo#F1	open	crates/wire/src/lib.rs:752-757 movement_relay_body = write_packed_guid(mover) + movement_bytes verbatim, so the time slot carries the sender's ctime. Upstream MovementInfo::Read (Unit.cpp:224-250) sets stime = sWorld.GetCurrentMSTime() BEFORE reading ctime into a separate field, and Write (Unit.cpp:270-296) emits stime; HandleMovementOpcodes (MovementHandler.cpp:386-389) relays via Write. Report cited wire/lib.rs:494 - stale.	crates/wire + bin/vanilla-world/src/server.rs, no world.rs. Hot path - measure. Also correct UPSTREAM_SYNC.md:296-298, which claims the relayed bytes are what upstream re-serializes.
wire__MovementInfo#F2	refuted	Object.h:885 is uint32 fallTime and crates/wire/src/lib.rs:130/:181 use read_f32 / f32::to_le_bytes - both 4 LE bytes, and f32::{from,to}_le_bytes are bit-preserving, so the relayed wire is identical (pinned by movement_info_round_trips). No consumer reads it numerically: rg fall_time over crates/ bin/ outside the wire crate returns only 'fall_time: 0.0' literals (update.rs:343 + 18 e2e sites) and one 'let _fall_time = walk.u32()?' byte walker.	No input produces divergent behaviour. Keep the note so a future consumer treats it as u32 milliseconds.
world__ObjectMgr_levelinfo_areatrigger#F2	open	PARTIAL - GetMapEntranceTrigger landed: entities/areatrigger_db.rs:100-130 map_entrance_triggers with AreaTrigger::IsLessOrEqualThan ported at :76-87 and the ascending-id walk reproducing upstream's std::map order; built at world.rs:10885, consumed at world.rs:11274. REMAINING: GetGoBackTrigger (ObjectMgr.cpp:6643) and AreaTrigger::IsMinimal - rg 'go_back|GoBack' over areatrigger_db.rs and world.rs returns nothing.	world.rs light. NOT ack: UPSTREAM_SYNC.md:1608-1611 is a real Missing-owners row but the only symbol it names is GetMapEntranceTrigger, now shipped; GetGoBackTrigger appears in no ledger row. Re-scope that row with the fix. Consumers: Player.cpp:1950/4462/18340 corpse-repop, SpellEffects.cpp:4350, Spell.cpp:5633, MovementHandler.cpp:118.
```
