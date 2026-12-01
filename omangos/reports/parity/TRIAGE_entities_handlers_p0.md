---
area: triage of 20 still-OPEN P0 findings (entities__* / handlers__*)
cpp_root: ../mangos-classic
cpp_head: 2137d9922 (verified)
rust_head: 8cf6403a (main, ahead 69; only crates/world-core/src/world/spell_math.rs dirty)
oracles: data/dbc/*.dbc (1.12 client), postgres vanilla schema @127.0.0.1:5432
checked: 2026-08-01
result: 1 FIXED, 7 PARTIAL (stay open), 1 REFUTED, 11 still OPEN
---

# Method notes

- Every Rust location below was found by symbol, not by the report's line number. Several
  reports' line numbers are stale by 4-6k lines (world.rs is 64,726 lines at this HEAD).
- Reachability numbers are measured against the live DB / client DBCs, never estimated.
  Where a count contradicts the report's own severity estimate it is called out.
- Tree state: clean apart from `crates/world-core/src/world/spell_math.rs`. Nothing read below
  looked half-applied.

---

## entities__Creature#F3 — morph does not re-append live combat UNIT_FLAGS — **OPEN**

- **C++ read:** `Creature.cpp:577-591` (`Creature::UpdateEntry`): `uint32 unitFlags =
  GetCreatureInfo()->UnitFlags;` then four `if (HasFlag(UNIT_FIELD_FLAGS, X)) unitFlags |= X;`
  for `UNIT_FLAG_IN_COMBAT`, `PET_IN_COMBAT`, `PLAYER_CONTROLLED`, `POSSESSED`, plus a
  `MOVEFLAG_SWIMMING → UNIT_FLAG_SWIMMING` append and a "preserve all current dynamic flags"
  step for `UNIT_DYNAMIC_FLAGS`, before `SetUInt32Value(UNIT_FIELD_FLAGS, unitFlags)`.
- **Rust at HEAD:** `finish_morph`, `crates/world-core/src/world.rs:33705-33748`. It preserves
  the guid, position and health fraction only; `fields` (the freshly loaded template) is added to
  the map verbatim — `self.sim.map.remove(original); self.sim.map.add(Entity::Creature(fields));`
  — so `unit_flags` and the dynamic flags are the template's, not the live object's.
- The port *does* model the bit: `Creature.unit_flags` carries `UNIT_FLAG_IN_COMBAT`
  (`refresh_combat_flag`, world.rs:27223, `const UNIT_FLAG_IN_COMBAT: u32 = 0x0008_0000`).
  `refresh_combat_flag` only runs on a combat *transition*, so a mid-combat morph leaves the bit
  cleared on the wire until the creature leaves combat.
- **Reachability (measured):** morph entry points = `vanilla.creature_ai_scripts`
  `ACTION_T_UPDATE_TEMPLATE`(36) **21 rows**, dbscripts `SCRIPT_COMMAND_UPDATE_TEMPLATE`(44)
  **4 rows**, plus 3 native content scripts (stormwind_city.rs:1032, searing_gorge.rs:143,
  dire_maul.rs:444). The report claims "the only morph callers are out-of-combat wildlife" —
  **that is wrong**: of the 21 EventAI rows, **14 are driven by `EVENT_T_SPELLHIT`(8)** and 1 by
  `EVENT_T_RECEIVE_AI_EVENT`(30), i.e. they fire while the creature is engaged. 5 are
  `EVENT_T_TIMER_OOC`, 1 `EVENT_T_OOC_LOS`.
- **Fix lands in:** `crates/world-core/src/world.rs` **only** (`finish_morph`). No server.rs, no wire.

## entities__Player_repop_graveyard#F1 — graveyard selection ignores zone links — **OPEN (partial)**

- **C++ read:** `GraveyardManager.cpp:132-171` (`GetClosestGraveYard`) resolves `zoneId`/`areaId`
  from the death position, then searches three *disjoint candidate sets* in order:
  `equal_range(GraveyardLinkKey(areaId, GRAVEYARD_AREALINK))`, then
  `(zoneId, GRAVEYARD_AREALINK)`, then `(mapId, GRAVEYARD_MAPLINK)`; if all three miss it logs
  "Table `game_graveyard_zone` incomplete" and returns safe-loc **4** (A) / **10** (H).
  `GetClosestGraveyardHelper` (`:27-124`) ranks same-map candidates by **3D** `dist2`
  (`(x)²+(y)²+(z)²`). `GRAVEYARD_AREALINK 0` / `GRAVEYARD_MAPLINK 1` — `GraveyardManager.h:41-42`.
- **Rust at HEAD (report's location is stale — the code moved out of entities.rs):**
  `crates/world-core/src/entities/graveyard_db.rs:24-67` `nearest_graveyard`. It now takes a
  `zone` parameter and the SQL is
  `... JOIN vanilla.game_graveyard_zone g ON g.id = l.id WHERE l.map = $1 AND (g.faction = 0 OR
  g.faction = $2) AND g.id <> $5 ORDER BY (g.ghost_loc = $6) DESC, (l.x-$3)²+(l.y-$4)² LIMIT 1`.
  Callers pass a real zone: `crates/world-core/src/world/resurrect_ops.rs:78` (`died_at.zone`)
  and `:291` (`ghost_at.zone`). A cross-map dungeon fallback exists too
  (`entrance_graveyard`, graveyard_db.rs:81, `WHERE g.ghost_loc = $1`) and a
  `default_graveyard` (`:113`, safe-loc 4/10).
- **So the headline claim is stale** — `ghost_loc` is read and the zone link outranks a merely
  closer graveyard. What is still divergent:
  1. **No area tier.** `Position.zone` (entities.rs:128) is always the *zone*: it is written
     from `zone_update` (world.rs:50010) and from the teleport path as
     `dbc.area_zone(dest_area)` (world.rs:38757) — the parent zone, never the sub-area.
     Measured: **17 distinct `ghost_loc` values are sub-areas** (parent_area != 0 in
     AreaTable.dbc), namely 186, 188, 256-266, 478, 702, 736, 2322 — the Tirisfal/Deathknell
     starting cluster among them. Those 17 area links can never win in the Rust query.
  2. **The candidate set is not restricted.** When the death zone has no link row, Rust falls
     back to "nearest faction-valid graveyard on the map"; upstream falls back to the MAPLINK set
     and then to safe-loc 4/10. Measured: `SELECT link_kind, count(*) FROM
     vanilla.game_graveyard_zone GROUP BY 1` → **`0 | 190`** — every one of the 190 rows is
     AREALINK, **zero MAPLINK rows exist**, so upstream's third tier is empty and the true
     upstream fallback is the default team graveyard. Measured: **39 of the 122 top-level zones
     in AreaTable.dbc have no `game_graveyard_zone` row at all**, and in every one of those the
     Rust answer (nearest on map) differs from upstream's (Northshire / Razor Hill).
  3. `link_kind` is not in the WHERE clause (no live effect today: 190/190 rows are 0).
  4. Distance is 2D in Rust, 3D in C++ for the same-map arm.
- **Fix lands in:** `crates/world-core/src/entities/graveyard_db.rs` +
  `crates/world-core/src/world/resurrect_ops.rs`. **No world.rs.** Item 1 additionally needs the
  death *area* id — `MapData` already resolves one (`self.sim.height.area_at(x, y)`, used at
  world.rs:38753), so the area tier is available without new infrastructure.

## entities__Player_repop_graveyard#F2 — ghost form omits aura 8326 / nelf 20584 — **OPEN (partial)**

- **C++ read:** `Player.cpp` `BuildPlayerRepop` casts 8326 (+20584 for `RACE_NIGHTELF`).
  `SpellAuras.cpp:4396` `Aura::HandleAuraGhost`: `target->SetVisFlags(UNIT_VIS_FLAG_GHOST);` and,
  for a player, `SetFlag(PLAYER_FLAGS, PLAYER_FLAGS_GHOST)` **and
  `if (!player->HasAuraType(SPELL_AURA_WATER_WALK)) player->SetWaterWalk(true);`**.
- **Rust at HEAD:** `become_ghost`, `crates/world-core/src/world.rs:38140-38168` — applies
  `SPELL_GHOST` (`const SPELL_GHOST: u32 = 8326`, world.rs:876) via
  `aura_state::apply_spell_auras(..., spells::ALL_EFFECTS)`, then `if race == 4` applies
  `SPELL_NELF_GHOST_WISP` (`= 20584`, world.rs:885), then `self.refresh_run_speed(player_guid)`.
  Called from `crates/world-core/src/world/resurrect_ops.rs:140`; `end_ghost`
  (world.rs:38173) removes both on every resurrect path (resurrect_ops.rs:245/398/630/689,
  battlegrounds.rs:888, world.rs:49738).
- Spell data verified: `spell_template` 8326 = auras (95 GHOST, 31 MOD_INCREASE_SPEED +24,
  58 MOD_INCREASE_SWIM_SPEED +24); 20584 = (31 +49, 58 +49, 56 TRANSFORM). **Ghost run speed,
  swim speed and the nelf wisp transform are all now correct.**
- **Remaining scope:** the water-walk arm. There is no `AURA_GHOST`(95) or `AURA_WATER_WALK`(104)
  constant in `crates/world-core/src/auras.rs` (the file has 91, 92, 98, 103, 107, 108, 109 but
  not 95/104), and `rg water_walk` finds only the GM command path
  (`crates/world-core/src/world/gm_state.rs:47 gm_set_water_walk`) and
  `creature_set_water_walk` (world.rs:34073) — nothing on the ghost path. A ghost still sinks
  into every lake. (`UNIT_VIS_FLAG_GHOST` on BYTES_1 is likewise unset, but that overlaps the
  separately-tracked F4 visibility item.)
- **Fix lands in:** `crates/world-core/src/world.rs` (`become_ghost`/`end_ghost` calling the
  existing `SMSG_MOVE_WATER_WALK` sender in `gm_state.rs`). Small.

## entities__Player_item_bonuses#F3 — ITEM_ENCHANTMENT_TYPE_TOTEM unmodeled — **REFUTED**

- **C++ read:** `Player.cpp:11508-11524` — `case ITEM_ENCHANTMENT_TYPE_TOTEM:` gated on
  `getClass() == CLASS_SHAMAN`, `addValue = enchant_amount * proto->Delay / 1000.0f` into
  `UNIT_MOD_DAMAGE_MAINHAND`/`_OFFHAND`. The branch exists exactly as described.
- **Measurement that refutes the finding:** parsed `data/dbc/SpellItemEnchantment.dbc`
  (WDBC, 1460 records, 24 fields, 96-byte rows; layout per `DBCStructure.h:927-938`:
  `ID(0), type[3]=1..3, amount[3]=4..6`). Histogram of all 4380 `type` slots:
  `{0: 2858, 1: 67, 2: 33, 3: 1391, 4: 31}` — **`ITEM_ENCHANTMENT_TYPE_TOTEM` (6) appears in
  zero rows.**
- Rockbiter itself is **type 3 (`ITEM_ENCHANTMENT_TYPE_EQUIP_SPELL`)**, not 6 and not 2:
  enchant 29 "Rockbiter 1" → `types (3,0,0)`, `spellid (10400,0,0)`; ranks 2-7 are
  6/1/503/1663/683/1664 → spells 15567/15568/15569/16311/16312/16313. The finding's premise
  ("if any 1.12 row drives Rockbiter via type 6") is false in both directions.
- Adjacent, **not** this finding: the Rust doc comment at the weapon-damage rider claims
  Rockbiter is a `TYPE_DAMAGE`(2) enchant. It is type 3. `crates/dbc/src/lib.rs:752
  enchant_damage` filters on `const TYPE_DAMAGE: i32 = 2` and is correct for what it does;
  whether type-3 equip-spell enchants are applied is the scope of the item-enchant sweep, not
  this row. Worth a one-line comment correction whenever someone is next in that file.
- **Fix lands in:** nothing. Close.

## entities__Player_item_use#F2 — on-use gate does not reject an unequipped equippable — **OPEN**

- **C++ read:** `SpellHandler.cpp:68-73`:
  `if (proto->InventoryType != INVTYPE_NON_EQUIP && !pItem->IsEquipped()) { ...
  pUser->SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND, pItem, nullptr); return; }` — it sits between
  the null-proto check and `CanUseItem`.
- **Rust at HEAD:** `use_item`, `crates/world-core/src/world.rs:54950-55063`. The gates present
  are: item found by (bag, slot) → `inventory::usable_by` (inventory.rs:183, class/race/skill/
  req-spell/level/proficiency = `CanUseItem`), the `IsInTrade` refusal, bind-on-use,
  `item_required_target`, then `cast_state::begin_cast`. **There is no
  `inventory_type != 0 && !equipped` branch anywhere in the function.**
- **Reachability (measured):** `SELECT count(*) FROM vanilla.item_template WHERE inventorytype<>0
  AND (spelltrigger_1=0 AND spellid_1>0 OR spelltrigger_2=0 AND spellid_2>0 OR spelltrigger_3=0
  AND spellid_3>0)` → **269** items. On-use trinkets and on-use weapons can be fired from the
  bags. Not client-offered, so it is a crafted-packet exploit rather than an accident.
- **Fix lands in:** `crates/world-core/src/world.rs` (`use_item`; bag/slot are already in hand,
  so `IsEquipped` is `bag == BUILTIN_BAG && slot < EQUIPMENT_SLOT_END`).

## entities__Player_item_use#F3 — per-instance item charges not persisted — **OPEN**

- **C++ read:** `Spell::TakeCastItem` decrements `ITEM_FIELD_SPELL_CHARGES` toward zero and
  `SetSpellCharges` writes it on the item instance, which is saved.
- **Rust at HEAD:** `consume_item`, `crates/world-core/src/world.rs:55352-55404`. The multi-charge
  arm is `if item.spell_charges < -1 { item.spell_charges += 1; ... send
  update::spell_charges_update(item_guid, charges); return; }` — **in-memory only, no
  `entities::save_*` call**, unlike the stack arm three lines below which does
  `crate::persist::submit(... entities::save_stack_count(...))`. On load,
  `crates/world-core/src/entities/item.rs:362` seeds `spell_charges: template.spell_charges`
  from `item_template.spellcharges_1`, identically for every instance.
- **Schema:** `\d vanilla.item_instance` has **no charges column** (item_guid, owner_guid, entry,
  stack_count, durability, temp_enchant_id/expires_at, perm_enchant_id, randomprop_id, duration,
  dyn_flags, creator_guid, item_text_id). A migration is required — but migrations are routine
  here (`crates/db/migrations/characters/` is at 0069), so this is OPEN, not BLOCKED.
- **Reachability (measured):** `spellcharges_1 < -1 OR > 0` → **85 templates** (62 multi-charge
  expendables, 23 non-expendable). Named examples: Manual Crowd Pummeler (3), Rune of Recall
  (-20), Minor/Major Recombobulator (-10), Mechanical Yeti (-3), Staff of the Purifier (3).
- **Adjacent defect found while reading (file it separately if wanted):** `use_item` sets
  `ItemCast { consumes: use_spell.charges < 0, .. }` (world.rs:55053), so a **positive**-charge
  item never reaches `consume_item` at all and its charges never decrement. Upstream
  `TakeCastItem` decrements positive charges too (`if (charges > 0) --charges;`). That is 23
  templates and is *not* covered by this finding's wording.
- **Fix lands in:** `crates/db/migrations/characters/00NN_item_spell_charges.sql` +
  `crates/world-core/src/entities/item.rs` (load + a `save_spell_charges`) + one
  `persist::submit` call in `crates/world-core/src/world.rs` `consume_item`.

## entities__Player_item_use#F4 — no used-in-spell guard during a timed item cast — **OPEN**

- **C++ read:** `Player.cpp:7585` `item->SetUsedInSpell(true);` immediately after
  `spell->SetCastItem(item)` in `CastItemUseSpell`.
- **Rust at HEAD:** `rg 'used_in_spell|UsedInSpell'` over `crates/` and `bin/` → **no hits**.
  The cast carries `ItemCast { item: item_guid, .. }` and `consume_item` re-resolves by guid at
  completion, so there is no unsafety, only the behavioural hole.
- **Reachability (measured):** items whose on-use spell has a non-instant cast time —
  `SELECT count(DISTINCT i.entry) FROM vanilla.item_template i JOIN vanilla.spell_template s ON
  s.id=i.spellid_1 WHERE i.spelltrigger_1=0 AND s.castingtimeindex NOT IN (1,191)` → **2505**
  (indices 1 and 191 are the only zero-duration rows in `data/dbc/SpellCastTimes.dbc`).
  Exploiting it needs a deliberate mid-cast bag move.
- **Fix lands in:** `crates/world-core/src/world.rs` + `crates/world-core/src/inventory.rs`
  (a per-item in-use marker consulted by the move/destroy/sell paths).

## entities__Player_save_load#F4 — ammo id not persisted — **OPEN (partial)**

- **C++ read:** `Player.cpp:9960 SetUInt32Value(PLAYER_AMMO_ID, item)` in `SetAmmo`,
  `:14280` load (`fields[53]`), `:15895` save, `:7693` read for `GetAmmoDPS`.
- **Rust at HEAD:** the report says "not modeled on the live Player at all" — **that half is
  stale.** `MapData::selected_ammo: HashMap<ObjectGuid, u32>` exists (world.rs:16635), is written
  by `MapCommand::SetAmmo` (world.rs:15380-15385) from `CMSG_SET_AMMO`
  (bin/vanilla-world/src/server.rs:3040), and is consumed by the ranged damage math
  (`ammo_damage_per_shot`, world.rs:59657).
- **Still true:** the field is documented "Transient" (world.rs:16632) — there is no load, no
  save, and no `PLAYER_AMMO_ID` write in `crates/world-core/src/update/player_create.rs` or
  `update.rs` (`rg PLAYER_AMMO` → 0 hits outside the C++). A relogging hunter loses their ammo
  selection and the client never sees the field. The stale doc comment at world.rs:25678-25680
  ("loaded ammo is not modeled on the live `Player`") should go with the fix.
- **Fix lands in:** migration + `crates/world-core/src/entities` (player row load/save) +
  `crates/world-core/src/world.rs` (populate on login, read on save) +
  `crates/world-core/src/update/player_create.rs` (the update field).

## entities__Player_teleport#F4 — no HasCharmer pre-check on teleport — **OPEN (partial)**

- **C++ read:** `Player.cpp:1930-1932` — `// do not let charmed players/creatures teleport` /
  `if (HasCharmer()) return false;`, inside `Player::TeleportTo`, i.e. **before** the near/far
  split, so it guards both arms.
- **Rust at HEAD:** the near arm is **done** — `teleport_player`, world.rs:38728-38737:
  ```rust
  // A charmed / possessed player cannot teleport. upstream: Player::TeleportTo's HasCharmer guard.
  if self.sim.controlled.get(player_guid).is_some_and(pets::Controlled::is_charmed) { return; }
  ```
- **Remaining scope:** the far arm has no such guard — `teleport_player_far`
  (world.rs:61372-61390) goes straight to `SMSG_TRANSFER_PENDING`, and `gm_teleport`
  (`crates/world-core/src/world/gm_state.rs:740-751`) posts `MapCommand::TeleportFar` directly
  for `map != self.sim.map_id`, bypassing `teleport_player` entirely.
- **Fix lands in:** `crates/world-core/src/world.rs` (`teleport_player_far`), one guard.

## entities__WorldObject_spatial#F1 — GetRandomPoint minDist never honoured — **FIXED**

- **C++ read:** `Object.cpp:1646-1650`:
  `if (minDist == 0.0f) new_dist = rand_norm_f() * distance; else new_dist = minDist +
  rand_norm_f() * (distance - minDist);`
- **Rust at HEAD:** `move_dynamic_xy`, `crates/world-core/src/world/movement_math.rs:238-246`:
  ```rust
  let span = max_dist - min_dist;
  let new_dist = if min_dist == 0.0 { rng.random_range(0.0..max_dist) }
                 else if span > 0.0 { min_dist + rng.random_range(0.0..span) }
                 else { min_dist };
  ```
  where `let [max_dist, min_dist, fixed_dist] = dists;` (:220). That is the annulus draw.
- **Upstream callers with `minDist != 0` (measured, `rg 'GetRandomPoint\('` over the whole
  oracle):** exactly two — `DBScripts/ScriptMgr.cpp:2820` (`SCRIPT_COMMAND_MOVE_DYNAMIC`,
  `moveDynamic.minDist`), which `move_dynamic_xy` implements, and
  `AI/BaseAI/CreatureAI.cpp:360` (`HandleSpawnGuard`, minDist 20 / dist 30), which is **not
  ported at all** (no `guardEntry` zone table anywhere in `crates/`) and is therefore a
  different, unfiled gap rather than this one. Every other of the ~20 call sites passes the
  default 0.
- The two live full-disc draws (`pick_wander_point`, movement_math.rs:195-199, called from
  world.rs:56596 and :60324) emulate `RandomMovementGenerator::_setRandomLocation` and the
  wild/guardian scatter, all of which pass `minDist = 0` upstream — no divergence.
- **Reachability footnote:** `SCRIPT_COMMAND_MOVE_DYNAMIC` (command 56) has **0 rows** across all
  ten `vanilla.dbscripts_on_*` tables, so the annulus code is currently unexercised by data.
  That lowers its value; it does not reopen the finding.

## entities__WorldObject_spatial#F2 — no NormalizeMapCoord clamp — **OPEN**

- **C++ read:** `GridDefines.h:169` `NormalizeMapCoord`, applied at `Object.cpp:1656-1657`
  (tail of `GetRandomPoint`), and per the report also in `MovePositionToFirstCollision` and
  `GetNearPoint2dAt`.
- **Rust at HEAD:** `rg 'normalize_map_coord|NormalizeMapCoord|MAP_HALFSIZE|17066'` over
  `crates/` and `bin/` → **no hits**. `pick_wander_point` and `move_dynamic_xy` both return the
  raw projected x/y.
- **Reachability:** genuinely latent — every generated point starts from an in-world creature or
  caster position, so ±17066 yd is unreachable without a corrupt spawn. Record it, order it last;
  reachability sets priority, not existence.
- **Fix lands in:** `crates/world-core/src/world/movement_math.rs` (a `normalize_map_coord`
  helper applied at the two draw tails). **No world.rs** if the helper is applied inside
  movement_math; world.rs only if the `heel_point`/`reachable_point` sites are also covered.

## entities__WorldObject_summon#F3 — death-corpse linger flat 60s — **OPEN (and worse than filed)**

- **C++ read:** `Creature.cpp:482-508` (`InitEntry`): `if (cinfo->CorpseDelay)
  SetCorpseDelay(cinfo->CorpseDelay); else if (IsEncounter(...)) m_corpseDelay = 3600; else
  switch (cinfo->Rank) { RARE→CONFIG_UINT32_CORPSE_DECAY_RARE, ELITE→..._ELITE,
  RAREELITE→..._RAREELITE, WORLDBOSS→..._WORLDBOSS, default→..._NORMAL }`. Defaults,
  `World.cpp:695-699`: **NORMAL 300, RARE 900, ELITE 600, RAREELITE 1200, WORLDBOSS 3600**.
- **Rust at HEAD:** `crates/world-core/src/world.rs:39733-39735` —
  `if let Some(state) = self.sim.summons.temp.get_mut(&creature) { state.expires_at =
  Some(now + Duration::from_mins(1)); ... return; }` — plus the dead non-hunter pet arm at
  `:39712` (`expires_at: Some(now + Duration::from_mins(1))`). Flat 60 s, and the `return`
  bypasses the normal corpse-decay handling below.
- **The report's own baseline is wrong:** it says the flat 60 s "matches upstream for an
  unlooted normal creature (60s)", citing the `m_corpseDelay` member default at
  `Creature.cpp:143`. `InitEntry` overwrites that with `CONFIG_UINT32_CORPSE_DECAY_NORMAL =
  300`. So the flat 60 s diverges even in the common case — 60 s vs 300 s.
- The infrastructure to fix it already exists and is already correct for non-summons:
  `crates/world-core/src/config.rs` has `Corpse::decay_for_rank` with a test pinning
  `0→300, 1→600, 2→1200, 3→3600, 4→900` (config.rs:1305-1318), and
  `crates/world-core/src/world/corpse_state.rs:70 accelerate_corpse_decay` implements the
  looted-corpse shortening (called from loot_state.rs:1486). The temp-summon branch simply does
  not use them.
- **Reachability (measured):** rank distribution of `vanilla.creature_template` is
  `0:7763, 1:2059, 2:137, 3:153, 4:272`; `corpsedecay` is non-zero for only 16 templates
  (5, 10, 300, 30, 1). EventAI summon actions (`ACTION_T_SPAWN`(12) / `ACTION_T_SUMMON_ID`(32))
  → **29 rows across 18 creatures**; spell-driven temp summons are the far larger population.
- **Fix lands in:** `crates/world-core/src/world.rs` (the two `Duration::from_mins(1)` sites),
  reusing `Corpse::decay_for_rank` + `accelerate_corpse_decay`. Small.

## handlers__CombatHandler#F3 — SetSheath does not update virtual item slots — **OPEN**

- **C++ read:** `Player.cpp:7916-7943` `Player::SetSheath` — `SHEATH_STATE_UNARMED` nulls slots
  0/1/2; `MELEE` sets 0=`GetWeaponForAttack(BASE_ATTACK,true,true)`,
  1=`OFF_ATTACK`, 2=null; `RANGED` sets 0/1 null and 2=`RANGED_ATTACK`; then
  `Unit::SetSheath(sheathed)` writes the byte, with the comment "this must visualize Sheath
  changing for other players".
- **Rust at HEAD:** `set_sheathed`, `crates/world-core/src/world.rs:54162-54179`. It range-checks
  against `MAX_SHEATH_STATE = 3`, sets `player.sheath_state = sheath`, and broadcasts
  `&[(UNIT_FIELD_BYTES_2, u32::from(sheath))]`. No virtual-item write.
- **Wider than filed:** players never get virtual-item slots *at all* —
  `rg 'VIRTUAL_ITEM|virtual_item'` in `crates/world-core/src/update/player_create.rs` and
  `update.rs` finds only the *creature* golden test
  (`creature_extra_fields_index_the_virtual_item_words`, update.rs:876). The creature-side
  writer exists (`set_creature_virtual_item`, world.rs:33757, indices 37/40), so the field math
  is already pinned; a faithful fix must seed the slots on equip/create as well as on sheath.
- **Reachability:** every player, every combat entry/exit (`CMSG_SETSHEATHED`). Observer-side
  cosmetic only.
- **Fix lands in:** `crates/world-core/src/world.rs` (`set_sheathed`) +
  `crates/world-core/src/update/player_create.rs` (initial slots). No wire change — the raw
  field lane already exists.

## handlers__LootHandler#F3 — HandleAutostoreLootItem error branches silent — **OPEN (partial)**

- **C++ read:** `Loot/LootHandler.cpp:48-64`. Missing slot →
  `_player->SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND, nullptr, nullptr); loot->Release(_player);
  return;`. Blocked / `LOOT_SLOT_VIEW|REQS|MAX` → `sLog.outError(...); loot->Release(_player);
  return;` (no equip error on this arm).
- **Rust at HEAD (moved out of world.rs):** `store_loot_item`,
  `crates/world-core/src/world/loot_state.rs:749-816`.
  - The **not-found arm is now fixed**: the `else` of the slot lookup calls
    `world.inventory_fail(player_guid, inventory::fail::NOT_FOUND);` (loot_state.rs:769) with an
    upstream-citing comment.
  - **Still missing:** neither arm calls `Loot::Release`. And the no-right arm is still a bare
    return: `if loot_view(...).and_then(|view| view.slot_type(&slot)) !=
    Some(loot::slot_type::NORMAL) { return; }` (loot_state.rs:776-779) — no log, no release.
- The helper the fix needs already exists in the same file: `release_loot`
  (loot_state.rs:1409) sends `SMSG_LOOT_RELEASE_RESPONSE`.
- **Fix lands in:** `crates/world-core/src/world/loot_state.rs` **only**. Two call sites.

## handlers__MiscHandler#F1 — logout always instant — **OPEN (one arm left)**

- **C++ read:** `Entities/MiscHandler.cpp:279-310` (note: the report's path
  `src/game/Entities/MiscHandler.cpp` is right; there is no `Server/MiscHandler.cpp`):
  ```cpp
  bool cantLogout = GetPlayer()->IsInCombat() || GetPlayer()->duel ||
      GetPlayer()->m_movementInfo.HasMovementFlag(MovementFlags(MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR));
  bool instLogout = HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_RESTING) || IsTaxiFlying() ||
      GetSecurity() >= sWorld.getConfig(CONFIG_UINT32_INSTANT_LOGOUT);
  data << uint32(cantLogout ? 1 : 0); data << uint8(instLogout && !cantLogout ? 1 : 0);
  if (cantLogout) LogoutRequest(0);
  else if (instLogout) LogoutPlayer();
  else { LogoutRequest(time(nullptr)); GetPlayer()->SetStunnedByLogout(true); }
  ```
- **Rust at HEAD — the body of this finding is implemented.**
  `bin/vanilla-world/src/server.rs:1147-1183`: `let (cant_logout, instant) =
  map.logout_state(player_guid).await;` → `result = if cant_logout {
  LogoutResult::FailureInCombat } else { LogoutResult::Success }`, `speed = if instant &&
  !cant_logout { Instant } else { Delayed }`, then the three-way branch: denied → stay in world;
  instant → `SMSG_LOGOUT_COMPLETE` + exit; otherwise `map.set_logout_stun(player_guid, true)` and
  `logout_timer.as_mut().reset(now + Duration::from_secs(20))`, with the countdown arm at
  server.rs:874-881 and `CMSG_LOGOUT_CANCEL` + `SMSG_LOGOUT_CANCEL_ACK` at :1184-1193.
  `logout_state` is world.rs:26886-26899: `let cant = self.player_in_combat(player) ||
  self.duel_of(player).is_some();` and `instant = taxi_flights.contains_key || RESTING ||
  gm_level >= config.server.instant_logout`.
- **Remaining scope — one arm:** `MOVEFLAG_JUMPING | MOVEFLAG_FALLINGFAR` is not in `cant`.
  The map does not store per-player movement flags (`rg 'move_flags|movement_flags'` over
  `crates/` and `bin/` → nothing), but the session already receives them:
  `wire::ClientMessage.movement_bytes` flows through server.rs:884 and
  `crates/wire/src/lib.rs:105 read_movement_info` parses the flag word. Secondary nit:
  upstream's `LogoutRequest(0)` on a denied request also cancels any pending countdown; the Rust
  `cant_logout` branch leaves `logout_pending` as it was.
- **Fix lands in:** `bin/vanilla-world/src/server.rs` **only** (track the last-seen jumping/
  falling-far bits in the session and OR them into `cant_logout`). No world.rs.

## handlers__SpellHandler#F3 — HasMissingTargetFromClient fill-in missing — **OPEN (major, most reachable in this batch)**

- **C++ read:** `SpellHandler.cpp:396-397` in `HandleCastSpellOpcode`
  (`if (HasMissingTargetFromClient(spellInfo)) targets.setUnitTarget(mover->GetTarget());`) and
  the same call in `Player::CastItemUseSpell` (`Player.cpp:7580-7581`).
  `SpellMgr.h:1030-1043` `HasMissingTargetFromClient`: false if effect-0 target-A is a unit
  target; true if any of effect-1/2 target-A or any of the three target-B are.
  `IsUnitTargetTarget` (`SpellMgr.h:1012-1027`) accepts
  `TARGET_UNIT_ENEMY 6, TARGET_UNIT_FRIEND 21, TARGET_UNIT 25, TARGET_UNIT_PARTY 35,
  TARGET_UNIT_FRIEND_AND_PARTY 37, TARGET_UNIT_FRIEND_CHAIN_HEAL 45,
  TARGET_LOCATION_CASTER_TARGET_POSITION 53, TARGET_UNIT_RAID 57`
  (values from `SpellTargetDefines.h:30/45/49/59/61/69/77/81`).
- **Rust at HEAD:** `rg 'HasMissingTargetFromClient|missing_target'` over `crates/` and `bin/`
  → **no hits**. The dispatch (`bin/vanilla-world/src/server.rs:2990-3022`) forwards only the
  unit / gameobject / item guid the client packed, and `use_item` (world.rs:54955) does the same.
- **Reachability (measured against the live DB, confirming the report's re-grade):**
  ```sql
  WITH u AS (SELECT unnest(ARRAY[6,21,25,35,37,45,53,57]) t)
  SELECT count(*) FROM vanilla.spell_template s
  WHERE s.effectimplicittargeta1 NOT IN (SELECT t FROM u)
    AND (s.effectimplicittargeta2 IN (SELECT t FROM u) OR s.effectimplicittargeta3 IN (SELECT t FROM u)
      OR s.effectimplicittargetb1 IN (SELECT t FROM u) OR s.effectimplicittargetb2 IN (SELECT t FROM u)
      OR s.effectimplicittargetb3 IN (SELECT t FROM u));
  ```
  → **36 rows**, and they include **Arcane Missiles ranks 1-8** (5143, 5144, 5145, 8416, 8417,
  10211, 10212, 25345 — all `targetA1 = 1 (TARGET_UNIT_CASTER)`, `targetA2 = 6
  (TARGET_UNIT_ENEMY)`), plus Hex of Ravenclaw (7655), Gnomish Death Ray (13278), Soul Shatter
  (10771), Elune's Blessing (26393), Maypole (29134). A levelling mage's core nuke.
- **Fix lands in:** `crates/world-core/src/world/cast_state.rs` (`begin_cast`, :296) — the spell
  template already carries `implicit_target_a`/`implicit_target_b: [u32; 3]`
  (`crates/world-core/src/spells.rs:338/348`) and the caster's selection is on `MapData` as
  `selections: HashMap<ObjectGuid, ObjectGuid>` (world.rs:16880). **No world.rs edit needed,
  no server.rs, no wire.** This is the single best value-per-conflict item in the batch.

## handlers__SpellHandler#F4 — cancel-aura channel interrupt + area-aura refusal — **OPEN (partial)**

- **C++ read:** `SpellHandler.cpp:425-489` `HandleCancelAuraOpcode`, in order:
  `NO_AURA_CANCEL` → `EX_NO_AURA_ICON` → `IsPassiveSpell` → holder lookup →
  `if (_player->HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_POSSESSED) || _player->HasCharmer()) return;`
  → the `!IsPositive()` block → `if (IsChanneledSpell(spellInfo)) { if (curSpell ... == spellId)
  InterruptSpell(CURRENT_CHANNELED_SPELL); return; }` (**note the `return` is unconditional for
  a channeled spell**) → `if (holder->GetCasterGuid() != _player->GetObjectGuid() &&
  HasAreaAuraEffect(holder->GetSpellProto())) return;` → `RemoveAurasDueToSpellByCancel`.
- **Rust at HEAD (moved out of world.rs):** `cancel_aura`,
  `crates/world-core/src/world/aura_state.rs:1386-1427`. The **channel arm is now implemented**:
  ```rust
  if world.sim.cast.channels.get(&player_guid).is_some_and(|channel| channel.spell == spell) {
      world.stop_spell_channel(player_guid);
      return;
  }
  ```
- **Remaining scope, three items:**
  1. No non-own area-aura refusal. `ActiveAura` already carries `caster: ObjectGuid`
     (`crates/world-core/src/auras.rs:273`), so the guard is cheap once a `HasAreaAuraEffect`
     equivalent exists.
  2. The channeled-spell return is conditional in Rust. For a channeled spell the player is *not*
     currently channeling, upstream returns without removing; Rust falls through to `remove_aura`.
  3. No possessed/charmed guard. The report calls this "moot" because possession is unmodeled —
     that is now stale: charmed players are modeled (`sim.controlled`, `drive_charmed_players`,
     world.rs:32569) and `teleport_player` already consults `Controlled::is_charmed`.
- **Reachability (measured):** spells carrying an area-aura effect — `SELECT count(*) FROM
  vanilla.spell_template WHERE 35 IN (effect1,effect2,effect3)` → **161**; spells with the
  companion aura 27 → 50. Right-clicking someone else's party aura off is an ordinary action.
- **Fix lands in:** `crates/world-core/src/world/aura_state.rs` **only**.

## handlers__SpellHandler#F5 — CMSG_SELF_RES unhandled — **OPEN**

- **C++ read:** `SpellHandler.cpp:553-565` `HandleSelfResOpcode` — reads
  `PLAYER_SELF_RES_SPELL`, casts it on self, clears the field.
- **Rust at HEAD:** `rg 'SELF_RES'` over `bin/vanilla-world/src/server.rs` and `crates/wire`
  → **no hits**; the opcode falls to the unhandled-opcode warn arm. There is no
  `PLAYER_SELF_RES_SPELL` write anywhere.
- **Half of the subsystem *is* there**, which narrows the fix: the effect itself is ported —
  `SPELL_EFFECT_SELF_RESURRECT` (`const SELF_RESURRECT: i32 = 94`, world.rs:22315, dispatched at
  world.rs:22623) into `crates/world-core/src/world/resurrect_ops.rs:646 self_resurrect`, with
  the vitals math in `corpse_state.rs:149 self_resurrect_vitals`. What is missing is the
  *field* (set it when the soulstone/reincarnation aura is live and the player dies) and the
  *opcode*.
- **Reachability (measured):** `SELECT id, spellname FROM vanilla.spell_template WHERE 94 IN
  (effect1,effect2,effect3)` → **11 rows**, of which the player-facing ones are
  **Use Soulstone ranks 1-5 (3026, 20758, 20759, 20760, 20761)** and **Reincarnation
  (21169, 27740)**, plus Twisting Nether (23700). Every warlock soulstone and every shaman
  Ankh res is dead today.
- **Fix lands in:** `bin/vanilla-world/src/server.rs` (opcode arm) +
  `crates/world-core/src/world.rs` (set/clear the field on the death path) +
  `crates/world-core/src/update/player_create.rs` (`PLAYER_SELF_RES_SPELL` in the create block).

## handlers__SpellHandler#F8 — CANCEL_CAST ignores the spell id — **OPEN (one sub-claim refuted)**

- **C++ read:** `SpellHandler.cpp:404-420` `HandleCancelCastOpcode` reads `spellId` and calls
  `InterruptNonMeleeSpells(false, spellId)`; `:541-551` `HandleCancelChanneling` does
  `read_skip<uint32>()` and calls `InterruptSpell(CURRENT_CHANNELED_SPELL)`.
  `Unit.cpp:4398-4411 InterruptNonMeleeSpells` interrupts **three** slots, each gated on
  `(!spell_id || slot->m_spellInfo->Id == spell_id)`: `CURRENT_GENERIC_SPELL`,
  `CURRENT_AUTOREPEAT_SPELL`, `CURRENT_CHANNELED_SPELL`.
- **Rust at HEAD:** `bin/vanilla-world/src/server.rs:3027-3031` —
  `ClientOpcodeMessage::CMSG_CANCEL_CAST(_) | ClientOpcodeMessage::CMSG_CANCEL_CHANNELLING(_) =>
  { map.cancel_cast(player_guid); return false; }` (the spell id is discarded at the pattern).
  Handler: world.rs:15369-15376 — `if task.sim.cast.pending.remove(&caster).is_some() {
  task.sim.cooldown_state.gcd_ready.remove(&caster); } task.stop_spell_channel(caster);`
- **Remaining scope:** (a) no spell-id scoping on CANCEL_CAST; (b) CANCEL_CAST does not touch
  auto-repeat, which upstream *does* interrupt when the id matches; (c) CANCEL_CHANNELLING
  should not tear down a pending cast.
- **Sub-claim REFUTED:** the report calls the GCD reset "an extra not in the C++". It is
  faithful — `Spell::cancel` (`Spell.cpp:3018-3023`) does `m_caster->ResetGCD(m_spellInfo)` for
  the `SPELL_STATE_CREATED/TARGETING/CASTING` arm, which is exactly the cancelled-cast case.
  Leave the GCD reset alone.
- **Fix lands in:** `bin/vanilla-world/src/server.rs` (carry the id) +
  `crates/world-core/src/world.rs` (split the command; the auto-repeat map is
  `sim.melee.auto_repeat`, already local to that file).

## handlers__SpellHandler#F9 — auto-repeat cancel broadcast instead of unicast — **OPEN**

- **C++ read:** `Player.cpp:16582-16586` `Player::SendAutoRepeatCancel` —
  `WorldPacket data(SMSG_CANCEL_AUTO_REPEAT, 0); GetSession()->SendPacket(data);` — the
  shooter's own session, nobody else. Called from `Unit.cpp:4319-4323`
  (`Unit::InterruptSpell`), gated on `if (GetTypeId() == TYPEID_PLAYER)`.
- **Rust at HEAD:** `cancel_auto_repeat`, `crates/world-core/src/world.rs:60244-60251`:
  ```rust
  if self.sim.melee.auto_repeat.remove(&shooter).is_none() { return; }
  let cancel = ServerOpcodeMessage::from(SMSG_CANCEL_AUTO_REPEAT {});
  self.broadcast_near(shooter, &cancel);
  ```
  `SMSG_CANCEL_AUTO_REPEAT` has an empty body — no guid — so every nearby client reads it as
  "*your* auto-repeat stopped" and un-latches its own Auto Shot button while the server keeps
  firing. That makes this a client-desync, not merely surplus traffic; rank it above the
  "minor" it was filed as.
- The creature arm also needs the `TYPEID_PLAYER` gate: `cancel_auto_repeat` is reached for any
  shooter guid.
- **Not a duplicate of `reports/parity/AUTOREPEAT_SHOT_LOOP.md`** (read): its F1 is the missing
  per-tick re-read of `GetTargetGuid()` in `update_auto_repeat`, F2 is the missing `CanAttack`
  and min-range checks in `valid_auto_repeat_target`, F3 is an e2e test defect. All three are in
  different functions from `cancel_auto_repeat`; the recipient set is untouched by them. A fixer
  taking all four at once would be efficient (one world.rs dispatch) but they are independent.
- **Reachability:** every hunter and wand user, every auto-shot stop.
- **Fix lands in:** `crates/world-core/src/world.rs` — one line (`self.send(shooter, cancel)`)
  plus an `is_player()` gate.

---

# Batches

Grouped by owning file, cheapest-and-most-reachable first. The binding constraint is that only
one agent may hold `crates/world-core/src/world.rs` at a time, so batches 1 and 2 can run
**concurrently with each other and with the world.rs batches**.

### Batch 1 — no world.rs, high reachability (run first, in parallel with everything)

Four files, four independent agents possible.

| order | finding | file | why first |
|---|---|---|---|
| 1 | `handlers__SpellHandler#F3` | `crates/world-core/src/world/cast_state.rs` | 36 spells incl. Arcane Missiles r1-8; both inputs (`implicit_target_a/b`, `sim.selections`) already exist |
| 2 | `handlers__SpellHandler#F4` | `crates/world-core/src/world/aura_state.rs` | 161 area-aura spells; `ActiveAura.caster` already there; channel arm already done |
| 3 | `handlers__LootHandler#F3` | `crates/world-core/src/world/loot_state.rs` | two call sites, helper `release_loot` in the same file |
| 4 | `entities__Player_repop_graveyard#F1` | `crates/world-core/src/entities/graveyard_db.rs` + `world/resurrect_ops.rs` | every death; 39 unlinked zones + 17 unreachable area links measured |

### Batch 2 — session only (`bin/vanilla-world/src/server.rs`)

| order | finding | note |
|---|---|---|
| 5 | `handlers__MiscHandler#F1` | only the `MOVEFLAG_JUMPING\|FALLINGFAR` arm remains; `movement_bytes` already flows through the session |

### Batch 3 — world.rs, small and surgical (one agent, one dispatch, ~half a day)

Take these together — they are all short edits in different functions of world.rs.

| order | finding | function |
|---|---|---|
| 6 | `handlers__SpellHandler#F9` | `cancel_auto_repeat` (60244) — one line + `is_player()` gate |
| 7 | `entities__WorldObject_summon#F3` | the two `Duration::from_mins(1)` sites (39712, 39733) → `Corpse::decay_for_rank` |
| 8 | `entities__Creature#F3` | `finish_morph` (33705) — OR the four live flags + dyn flags back |
| 9 | `entities__Player_item_use#F2` | `use_item` (54950) — `inventory_type != 0 && !equipped` → NOT_FOUND |
| 10 | `entities__Player_teleport#F4` | `teleport_player_far` (61372) — mirror the guard already in `teleport_player` |
| 11 | `entities__Player_repop_graveyard#F2` | `become_ghost`/`end_ghost` (38140/38173) — water-walk arm |
| 12 | `handlers__CombatHandler#F3` | `set_sheathed` (54162) + `update/player_create.rs` — needs the player virtual-item slots seeded first |

*If batch 3 must be split, 6-8 are the cheapest and 9-11 the next; 12 is the largest because
players have no virtual-item slots at all today.*

### Batch 4 — cross-cutting (migration + entities + world.rs + update fields)

Each of these needs a schema or update-field change as well as world.rs, so they cannot ride
batch 3's single dispatch.

| order | finding | span |
|---|---|---|
| 13 | `handlers__SpellHandler#F5` | server.rs opcode + world.rs field + `update/player_create.rs`; 7 player-facing spells (soulstone/reincarnation) |
| 14 | `handlers__SpellHandler#F8` | server.rs (carry the id) + world.rs (split the command) |
| 15 | `entities__Player_item_use#F3` | migration + `entities/item.rs` + world.rs `consume_item`; 85 templates. Consider folding in the positive-charge decrement noted above |
| 16 | `entities__Player_save_load#F4` | migration + player load/save + `PLAYER_AMMO_ID` create field; live model already exists |

### Batch 5 — latent, order last

| order | finding | note |
|---|---|---|
| 17 | `entities__Player_item_use#F4` | 2505 timed on-use items but needs a deliberate mid-cast move; wants an in-use marker across `inventory.rs` |
| 18 | `entities__WorldObject_spatial#F2` | unreachable without a corrupt spawn; `movement_math.rs` helper |

### Closed by this triage

- `entities__WorldObject_spatial#F1` → **fixed** (`movement_math.rs:238-246`).
- `entities__Player_item_bonuses#F3` → **refuted** (0/1460 DBC rows use enchant type 6).

---

```
entities__Creature#F3	open	world.rs:33705 finish_morph adopts the new template's unit_flags wholesale (self.sim.map.remove/add of `fields`); C++ Creature.cpp:577-591 ORs back IN_COMBAT/PET_IN_COMBAT/PLAYER_CONTROLLED/POSSESSED (+SWIMMING, + preserves UNIT_DYNAMIC_FLAGS). Port models the bit (world.rs:27224 UNIT_FLAG_IN_COMBAT 0x00080000) and refresh_combat_flag only runs on transitions, so the bit stays wrong for the rest of the fight.	Reachability CORRECTED UPWARD vs the report: 21 EventAI ACTION_T_UPDATE_TEMPLATE(36) rows, of which 14 fire on EVENT_T_SPELLHIT(8) i.e. in combat; + 4 dbscripts command 44 + 3 content sites. Not "out-of-combat wildlife only". Fix is world.rs only.
entities__Player_repop_graveyard#F1	open	PARTIAL. Rust moved to crates/world-core/src/entities/graveyard_db.rs:24-67 nearest_graveyard, which now takes a zone and does ORDER BY (g.ghost_loc = $6) DESC, dist2d — the ghost_loc claim is stale. Remaining: (a) no area tier (Position.zone is always the parent zone, world.rs:50010 / 38757), 17 ghost_loc values are sub-areas (186,188,256-266,478,702,736,2322) and can never match; (b) candidate set unrestricted — 39 of 122 top-level zones have no link row, where upstream falls to safe-loc 4/10 (GraveyardManager.cpp:160-168) and Rust picks nearest-on-map; (c) link_kind unfiltered (190/190 rows are 0=AREALINK, 0 MAPLINK rows); (d) 2D vs C++ 3D distance.	Fix lands in graveyard_db.rs + world/resurrect_ops.rs — NO world.rs. The death area id is already available via self.sim.height.area_at (world.rs:38753).
entities__Player_repop_graveyard#F2	open	PARTIAL. become_ghost (world.rs:38140-38168) now applies SPELL_GHOST=8326 (world.rs:876) and, for race 4, SPELL_NELF_GHOST_WISP=20584 (world.rs:885) via aura_state::apply_spell_auras, then refresh_run_speed; end_ghost (38173) removes both on all 7 resurrect paths. DB-verified 8326 = auras 95/31(+24)/58(+24), 20584 = 31(+49)/58(+49)/56. Ghost speed, swim speed and wisp are FIXED. Remaining: the water-walk arm of C++ SpellAuras.cpp:4396 HandleAuraGhost (`if (!player->HasAuraType(SPELL_AURA_WATER_WALK)) player->SetWaterWalk(true)`) — no AURA 95/104 constant in crates/world-core/src/auras.rs and no ghost-path water-walk call.	Fix in world.rs become_ghost/end_ghost, reusing the SMSG_MOVE_WATER_WALK sender in world/gm_state.rs:47.
entities__Player_item_bonuses#F3	refuted	data/dbc/SpellItemEnchantment.dbc (WDBC, 1460 records, 24 fields, layout per DBCStructure.h:927-938 ID(0)/type[3]=1..3/amount[3]=4..6): histogram of all 4380 type slots = {0:2858, 1:67, 2:33, 3:1391, 4:31}. ITEM_ENCHANTMENT_TYPE_TOTEM (6) appears in ZERO rows. Rockbiter ranks 1-7 are enchants 29/6/1/503/1663/683/1664, all type 3 (EQUIP_SPELL) with spellids 10400/15567/15568/15569/16311/16312/16313 — neither type 6 nor type 2.	The C++ arm at Player.cpp:11508-11524 exists but has no 1.12 data. Adjacent nit for whoever is next in that file: the Rust comment calling Rockbiter a TYPE_DAMAGE(2) enchant is wrong (it is type 3); crates/dbc/src/lib.rs:752 enchant_damage itself is correct.
entities__Player_item_use#F2	open	world.rs:54950-55063 use_item gates on item lookup, inventory::usable_by (inventory.rs:183 = CanUseItem), IsInTrade, bonding, item_required_target, then begin_cast — there is no `proto->InventoryType != INVTYPE_NON_EQUIP && !pItem->IsEquipped()` branch (C++ SpellHandler.cpp:68-73 sends EQUIP_ERR_ITEM_NOT_FOUND).	Reachability: 269 rows in vanilla.item_template with inventorytype<>0 and an ON_USE spell (spelltrigger=0). Crafted-packet exploit only (the client never offers it). Fix is world.rs use_item; bag/slot are already in hand.
entities__Player_item_use#F3	open	world.rs:55367-55374 consume_item's `if item.spell_charges < -1 { item.spell_charges += 1; ... }` arm sends the update but never persists (the stack arm three lines below does call persist::submit(save_stack_count)). entities/item.rs:362 seeds spell_charges from item_template.spellcharges_1 per instance. vanilla.item_instance has NO charges column — a migration is needed (routine: crates/db/migrations/characters is at 0069), so open not blocked.	85 charged templates (62 multi-charge expendable, 23 non-expendable: Manual Crowd Pummeler 3, Rune of Recall -20, Minor/Major Recombobulator -10). ADJACENT DEFECT worth folding in: use_item sets ItemCast{consumes: use_spell.charges < 0} (world.rs:55053), so positive-charge items never reach consume_item and never decrement at all; C++ TakeCastItem decrements positive charges too. Fix spans migration + entities/item.rs + one persist call in world.rs.
entities__Player_item_use#F4	open	rg 'used_in_spell|UsedInSpell|in_use' over crates/ and bin/ returns nothing; C++ Player.cpp:7585 sets item->SetUsedInSpell(true) right after spell->SetCastItem(item) in CastItemUseSpell. The cast carries only ItemCast{item: guid} and consume_item re-resolves at completion, so the hole is behavioural (move/destroy mid-cast, no consume) not unsafe.	Reachability 2505 distinct item_template entries whose ON_USE spell has a non-instant castingtimeindex (instant indices are 1 and 191 per data/dbc/SpellCastTimes.dbc). Needs a deliberate mid-cast bag move. Fix spans world.rs + crates/world-core/src/inventory.rs.
entities__Player_save_load#F4	open	PARTIAL. The report's "not modeled on the live Player at all" is STALE: MapData::selected_ammo (world.rs:16635) is written by MapCommand::SetAmmo (world.rs:15380-15385) from CMSG_SET_AMMO (server.rs:3040) and consumed by ammo_damage_per_shot (world.rs:59657). Still missing: it is documented Transient (world.rs:16632) — no load, no save, and no PLAYER_AMMO_ID write in update/player_create.rs or update.rs (rg PLAYER_AMMO finds zero Rust hits). C++ Player.cpp:9960 SetUInt32Value, :14280 load fields[53], :15895 save.	Relogging hunter loses ammo selection and the client never sees the field. Fix spans migration + entities player load/save + world.rs (login populate / save read) + update/player_create.rs. Also delete the now-false comment at world.rs:25678-25680.
entities__Player_teleport#F4	open	PARTIAL. The near arm is DONE: world.rs:38729-38737 teleport_player early-returns on `self.sim.controlled.get(player_guid).is_some_and(pets::Controlled::is_charmed)` with the upstream tag. Remaining: teleport_player_far (world.rs:61372-61390) has no guard, and world/gm_state.rs:740-751 gm_teleport posts MapCommand::TeleportFar directly for a cross-map target, bypassing teleport_player. C++ Player.cpp:1930-1932 guards inside TeleportTo, i.e. both arms.	One guard in world.rs teleport_player_far closes it.
entities__WorldObject_spatial#F1	fixed	crates/world-core/src/world/movement_math.rs:238-246 implements the annulus draw for the MOVE_DYNAMIC path: `let span = max_dist - min_dist; let new_dist = if min_dist == 0.0 { rng.random_range(0.0..max_dist) } else if span > 0.0 { min_dist + rng.random_range(0.0..span) } else { min_dist };` with `let [max_dist, min_dist, fixed_dist] = dists;` at :220 — matching Object.cpp:1646-1650.	Measured upstream callers of GetRandomPoint with minDist != 0: exactly two — DBScripts/ScriptMgr.cpp:2820 (SCRIPT_COMMAND_MOVE_DYNAMIC, honoured above) and AI/BaseAI/CreatureAI.cpp:360 (HandleSpawnGuard, minDist 20) which is not ported at all and is a separate unfiled gap. The two live full-disc draws (pick_wander_point, movement_math.rs:195) emulate callers that pass 0. Footnote: dbscripts command 56 has 0 rows across all ten vanilla.dbscripts_on_* tables, so the annulus code is data-unexercised today.
entities__WorldObject_spatial#F2	open	rg 'normalize_map_coord|NormalizeMapCoord|MAP_HALFSIZE|17066' over crates/ and bin/ returns nothing. C++ GridDefines.h:169 clamps to +/-(MAP_HALFSIZE-0.5) at the tail of GetRandomPoint (Object.cpp:1656-1657), MovePositionToFirstCollision and GetNearPoint2dAt. pick_wander_point (movement_math.rs:195-199) and move_dynamic_xy return raw projected x/y.	Genuinely latent — origins are always in-world positions. Order last. Fix is a helper in world/movement_math.rs applied at the two draw tails; world.rs only if heel_point/reachable_point are also covered.
entities__WorldObject_summon#F3	open	world.rs:39733-39735 sets `state.expires_at = Some(now + Duration::from_mins(1))` for every dead temp summon and returns, bypassing the corpse-decay path; the dead non-hunter pet arm at :39712 does the same. C++ Creature.cpp:482-508 InitEntry resolves the delay from creature_template.CorpseDelay, else 3600 for encounter bosses, else per rank from config.	THE REPORT'S BASELINE IS WRONG: it claims 60s matches upstream for a normal creature, citing the m_corpseDelay member default. InitEntry overwrites it with CONFIG_UINT32_CORPSE_DECAY_NORMAL = 300 (World.cpp:695-699: NORMAL 300 / RARE 900 / ELITE 600 / RAREELITE 1200 / WORLDBOSS 3600). So 60s diverges in the COMMON case too. The machinery already exists and is correct for non-summons: config.rs Corpse::decay_for_rank (test at config.rs:1305) and world/corpse_state.rs:70 accelerate_corpse_decay. Ranks in DB: 0:7763 1:2059 2:137 3:153 4:272; corpsedecay non-zero for only 16 templates. Fix is world.rs only.
handlers__CombatHandler#F3	open	world.rs:54162-54179 set_sheathed range-checks against MAX_SHEATH_STATE=3, writes player.sheath_state, and broadcasts only &[(UNIT_FIELD_BYTES_2=164, sheath)]. C++ Player.cpp:7916-7943 sets the three UNIT_VIRTUAL_ITEM_SLOT fields per state before Unit::SetSheath.	WIDER THAN FILED: players never get virtual-item slots at all — rg VIRTUAL_ITEM in update/player_create.rs and update.rs finds only the creature golden test (update.rs:876). The creature-side writer exists (world.rs:33757 set_creature_virtual_item, indices 37/40) so the field math is pinned. Reachable on every combat entry/exit but observer-cosmetic. Fix spans world.rs + update/player_create.rs; no wire change.
handlers__LootHandler#F3	open	PARTIAL. Moved to crates/world-core/src/world/loot_state.rs:749-816 store_loot_item. The not-found arm is now FIXED: loot_state.rs:769 calls `world.inventory_fail(player_guid, inventory::fail::NOT_FOUND)`. Remaining: neither arm calls the Loot::Release analogue, and the no-right arm is still a bare return — `if loot_view(...).and_then(|view| view.slot_type(&slot)) != Some(loot::slot_type::NORMAL) { return; }` (loot_state.rs:776-779). C++ LootHandler.cpp:48-64 does SendEquipError + Release on the first and outError + Release on the second.	The helper is already in the same file: release_loot (loot_state.rs:1409) sends SMSG_LOOT_RELEASE_RESPONSE. Fix is loot_state.rs only, two call sites.
handlers__MiscHandler#F1	open	PARTIAL — nearly closed. bin/vanilla-world/src/server.rs:1147-1183 now implements the whole shape: `let (cant_logout, instant) = map.logout_state(player_guid).await;` -> result FailureInCombat/Success, speed Instant only when `instant && !cant_logout`, then deny / instant-complete / `map.set_logout_stun(true)` + `logout_timer.reset(now + Duration::from_secs(20))`, with the countdown arm at server.rs:874-881 and LOGOUT_CANCEL + SMSG_LOGOUT_CANCEL_ACK at :1184-1193. world.rs:26886-26899 logout_state = `player_in_combat || duel_of(..).is_some()` and instant = taxi || PLAYER_FLAGS_RESTING || gm_level >= config.server.instant_logout. Remaining scope: the MOVEFLAG_JUMPING|MOVEFLAG_FALLINGFAR arm of cantLogout (C++ Entities/MiscHandler.cpp:282-283) is absent — the map stores no per-player movement flags.	Secondary nit: upstream's LogoutRequest(0) on a denied request also cancels a pending countdown; the Rust deny branch leaves logout_pending alone. Fix is bin/vanilla-world/src/server.rs ONLY — movement_bytes already flows through the session (server.rs:884) and crates/wire/src/lib.rs:105 read_movement_info parses the flag word. Note the C++ path is src/game/Entities/MiscHandler.cpp, not Server/.
handlers__SpellHandler#F3	open	rg 'HasMissingTargetFromClient|missing_target' over crates/ and bin/ returns NOTHING. C++ SpellHandler.cpp:396-397 (HandleCastSpellOpcode) and Player.cpp:7580-7581 (CastItemUseSpell) both do `if (HasMissingTargetFromClient(spellInfo)) targets.setUnitTarget(mover->GetTarget());`; SpellMgr.h:1030-1043 + IsUnitTargetTarget at :1012-1027 (targets 6/21/25/35/37/45/53/57 per SpellTargetDefines.h:30/45/49/59/61/69/77/81). Rust dispatch (server.rs:2990-3022) forwards only the packed unit/GO/item guid.	MOST REACHABLE ITEM IN THE BATCH. Measured 36 spell_template rows satisfy HasMissingTargetFromClient, including Arcane Missiles ranks 1-8 (5143/5144/5145/8416/8417/10211/10212/25345, all targetA1=1 targetA2=6), Hex of Ravenclaw 7655, Gnomish Death Ray 13278, Soul Shatter 10771, Elune's Blessing 26393, Maypole 29134. FIX NEEDS NO world.rs: land it in crates/world-core/src/world/cast_state.rs begin_cast (:296) — spells.rs:338/348 already carry implicit_target_a/implicit_target_b and the selection map is MapData::selections (world.rs:16880).
handlers__SpellHandler#F4	open	PARTIAL. Moved to crates/world-core/src/world/aura_state.rs:1386-1427 cancel_aura. The channeled arm is now DONE: `if world.sim.cast.channels.get(&player_guid).is_some_and(|channel| channel.spell == spell) { world.stop_spell_channel(player_guid); return; }`. Remaining three: (a) no non-own area-aura refusal (C++ SpellHandler.cpp:484-486 `holder->GetCasterGuid() != _player->GetObjectGuid() && HasAreaAuraEffect(...)`); (b) upstream returns UNCONDITIONALLY for a channeled spell (SpellHandler.cpp:474-481) while Rust falls through to remove_aura when the player is not channeling it; (c) no possessed/HasCharmer guard (SpellHandler.cpp:445-447).	The report calls (c) moot for lack of possession — STALE: charmed players are modeled (sim.controlled, drive_charmed_players world.rs:32569) and teleport_player already consults Controlled::is_charmed. ActiveAura.caster exists (auras.rs:273) so (a) is cheap. Reachability: 161 spell_template rows carry an area-aura effect(35). Fix is aura_state.rs only.
handlers__SpellHandler#F5	open	rg SELF_RES over bin/vanilla-world/src/server.rs and crates/wire returns nothing — the opcode falls to the unhandled warn arm, and PLAYER_SELF_RES_SPELL is never written. C++ SpellHandler.cpp:553-565 casts the field on self and clears it. HALF THE SUBSYSTEM IS PRESENT: SPELL_EFFECT_SELF_RESURRECT (const SELF_RESURRECT: i32 = 94, world.rs:22315, dispatched world.rs:22623) is ported into world/resurrect_ops.rs:646 self_resurrect with vitals in world/corpse_state.rs:149.	Reachability measured: 11 spell_template rows have effect 94, of which the player-facing ones are Use Soulstone ranks 1-5 (3026, 20758-20761) and Reincarnation (21169, 27740), plus Twisting Nether 23700. Every warlock soulstone and shaman Ankh res is dead today. Fix spans server.rs (opcode arm) + world.rs (set/clear the field on death) + update/player_create.rs (PLAYER_SELF_RES_SPELL).
handlers__SpellHandler#F8	open	bin/vanilla-world/src/server.rs:3027-3031 still routes `CMSG_CANCEL_CAST(_) | CMSG_CANCEL_CHANNELLING(_) => map.cancel_cast(player_guid)`, discarding the spell id at the pattern; the handler at world.rs:15369-15376 removes any pending cast, frees the GCD and stop_spell_channel. C++ SpellHandler.cpp:404-420 scopes to spellId via InterruptNonMeleeSpells(false, spellId), which (Unit.cpp:4398-4411) gates THREE slots on `(!spell_id || slot->m_spellInfo->Id == spell_id)`: GENERIC, AUTOREPEAT, CHANNELED; :541-551 CancelChanneling discards the id and touches only the channel.	SUB-CLAIM REFUTED: the report calls the GCD reset an extra not in the C++. It is faithful — Spell::cancel (Spell.cpp:3018-3023) does m_caster->ResetGCD(m_spellInfo) for the CREATED/TARGETING/CASTING arm. Leave it. Remaining: id scoping, the missing auto-repeat interrupt on CANCEL_CAST, and CANCEL_CHANNELLING not tearing down a pending cast. Fix spans server.rs + world.rs.
handlers__SpellHandler#F9	open	world.rs:60244-60251 cancel_auto_repeat ends `let cancel = ServerOpcodeMessage::from(SMSG_CANCEL_AUTO_REPEAT {}); self.broadcast_near(shooter, &cancel);`. C++ Player.cpp:16582-16586 SendAutoRepeatCancel does GetSession()->SendPacket(data) — the shooter's own session only — called from Unit.cpp:4319-4323 InterruptSpell under `if (GetTypeId() == TYPEID_PLAYER)`.	RANK ABOVE "minor": SMSG_CANCEL_AUTO_REPEAT has an empty body (no guid), so every nearby client reads it as "your auto-repeat stopped" and un-latches its own Auto Shot while the server keeps firing — a client desync, not just surplus traffic. Reachability: every hunter and wand user, every stop. Fix is ONE LINE in world.rs (self.send(shooter, cancel)) plus an is_player() gate. NOT a duplicate of reports/parity/AUTOREPEAT_SHOT_LOOP.md F1/F2/F3 (target re-read in update_auto_repeat, CanAttack+min-range in valid_auto_repeat_target, e2e test defect) — different functions, but a fixer could take all four in one world.rs dispatch.
```
