---
area: deep parity W7 — character lifecycle
slice: create/login/logout/save-load, XP and levelling, regen, death/resurrection/graveyards/corpses, environmental damage, teleport/taxi/homebind/zone updates
cpp_root: ../mangos-classic
baseline: 547c55eb9cd6b7795d2951f844d679d3d7f18957
status: FIXED (deep-check minors batch 2, 2026-10-21)
checked: 2026-10-20
---

# Summary

Rust `4481baf0`. Four self-verifying finders, about 0.96M tokens. The orchestrator spot-checked
login-01, logout-01 and travel-01 on both sides, and all three held.

**CONFIRMED: 36** (0 critical, 18 major, 18 minor).

The majors are state that does not survive a relog or a zone change:
- saved mana is clamped to the gear-less maximum at load;
- saved auras lose their charges, stacks and absorb, so every far teleport refills them;
- logging out dead before release comes back dead at the death spot;
- a level-up dings at the naked max, can double-ding, and does not cascade.

Death and environment:
- an unreleased res leaves the client rooted;
- fall damage sends no log and costs no durability;
- falling below -500 is never handled;
- LiquidType auras are missing (Naxx slime).

Travel:
- near teleports end combat;
- pets are left behind;
- mounts are kept in no-mount instances;
- Honorless Target is never applied;
- area-trigger lock rungs are missing;
- flight-start gates are missing.

Raw output: `deep_proofs/w7/w7_results.json`.

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: [Resurrection / movement root] Rezzing a body that was never released leaves the client rooted: no SMSG_FORCE_MOVE_UNROOT from accepted res, Soulstone/Reincarnation/Ankh or GM revive [severity: major]
- Lead id: `death-01`
- Difference: Player::ResurrectPlayer always calls SendMoveRoot(false). KillPlayer roots the body (SendMoveRoot(true)). The port sends the root in kill_player but sends the unroot only on release (repop). Every route that revives a body that was never released (an accepted priest, druid, paladin or shaman res; a Soulstone, Reincarnation or Ankh self-res; .revive) never unroots the client.
- C++: Entities/Player.cpp:4309-4317 ResurrectPlayer: SetDeathState(ALIVE); remove 20584/8326; SendMoveRoot(false). KillPlayer :4418-4420 SendMoveRoot(true). Reached from ResurrectUsingRequestDataFinish (:18925), EffectSelfResurrect (SpellEffects.cpp:4959), HandleReclaimCorpse and SendSpiritResurrect.
- Rust: crates/world-core/src/world.rs:56276-56279 kill_player sends force_move_root. crates/world-core/src/world/resurrect_ops.rs:697 resurrect_response, :777 self_resurrect and world.rs:71686 revive_player send flags, health and power and call end_ghost (world.rs:56585), but none of them sends force_move_unroot. The only unroot sites are resurrect_ops.rs:193 (repop), world.rs:40259 (logout stun) and world.rs:82312 (refresh_cc_state, which runs only when a CC aura changes).
- Example: A warlock with a Soulstone dies to a mob and clicks Accept on the popup without releasing. CMSG_SELF_RES leads to self_resurrect: health and mana are restored, but the client is still under the SMSG_FORCE_MOVE_ROOT from kill_player and cannot move. The same happens when a priest's Resurrection is accepted before release.
- Reachability: Every self-res (Soulstone 20707, Reincarnation, Ankh) and every player res accepted before release. This is the normal group-wipe recovery. Whether the 1.12 client drops the root by itself was not verified live, but both oracles send the unroot explicitly.
- Refutation attempt: Read resurrect_response, self_resurrect, revive_player, end_ghost and aura_state::remove_aura (it returns early when 8326 is absent, so refresh_cc_state never runs) and teleport_player (its teleport_ack copies the live moveFlags, so the root bit is kept). Grepped all force_move_unroot call sites and every test that asserts SMSG_FORCE_MOVE_UNROOT (only world.rs:111248, a CC test). BURNDOWN entities__Player_repop_graveyard#F3 covers the root at death and the unroot at release only. Nothing in M4I_AUDIT or DIVERGENCE_REGISTER covers this.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 825c85e6, from the earlier run. A body revived before release now gets SMSG_FORCE_MOVE_UNROOT. The test is green at HEAD; I did not see it fail in this resumed session. Test: world::lifecycle_tests::a_body_revived_before_release_is_unrooted.

## F2: [Environmental damage / fall] Fall damage sends no SMSG_ENVIRONMENTALDAMAGELOG and a fall death costs no durability [severity: major]
- Lead id: `death-02`
- Difference: HandleFall routes the damage through Player::EnvironmentalDamage(DAMAGE_FALL, …). That function logs the hit to the client and, when the fall kills, applies DurabilityLossAll(0.10) and sends SMSG_DURABILITY_DAMAGE_DEATH (DealDamage skips durability for self-damage). The port's handle_fall calls apply_damage directly. It sends no environmental log, and a fall death costs no durability, because the self-kill reaches kill_player with killed_by_player=true.
- C++: Entities/Player.cpp:19600-19637 HandleFall → EnvironmentalDamage(DAMAGE_FALL, damage). Player.cpp:1031-1043 SendEnvironmentalDamageLog, then DealDamage, then `if (type == DAMAGE_FALL && !IsAlive()) { DurabilityLossAll(0.10f,false); SMSG_DURABILITY_DAMAGE_DEATH }`.
- Rust: crates/world-core/src/world.rs:87247-87278 handle_fall → self.apply_damage(guid, damage, guid, DamageKind::Direct, 1, now). It does not go through environmental_damage (:87404), and `environment::damage_type::FALL` is never referenced anywhere. world.rs:55924 kill_player(target, killer.is_player()=true, …), so the durability gate at :56295 is skipped.
- Example: A level 30 player with 1500 max health falls 60 yd: damage is (0.018*60-0.2426)*1500 = 1256. The client gets no 'You fall and lose 1256 health' line. A 100 yd fall kills: C++ takes 10% off every equipped item and shows the durability-death notice, the port takes nothing.
- Reachability: Every fall over 14.57 yd (log missing) and every fall death (durability missing). Both are common in normal play.
- Refutation attempt: Grepped damage_type::FALL and durability_loss_all( (the only callers are spirit res, kill_player's creature-kill gate and effect 111). Followed apply_damage to kill_player: self-damage passes killer.is_player()==true. The BURNDOWN row combat__Unit_DealDamage#F2 is marked FIXED and says the 'fall-death durability' is implemented. It is not at HEAD, and kill_player's own comment at world.rs:56287 still calls it 'still-unported'. The M4I_AUDIT environmental divergence is about absorbs only.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit c7d478be, from the earlier run. A fall is now EnvironmentalDamage(DAMAGE_FALL): it sends ENVIRONMENTALDAMAGELOG, and a fall death costs durability. Green at HEAD. Test: world::lifecycle_tests::a_fall_is_logged_and_a_fall_death_costs_durability.

## F3: [Environmental damage / falling out of the world] Falling below z=-500 never repops: a ghost that falls through the world is stranded, and a living player is killed without auto-release or a combat log [severity: major]
- Lead id: `death-03`
- Difference: HandleMoverRelocation's z<-500 arm deals EnvironmentalDamage(DAMAGE_FALL_TO_VOID, maxHealth) to a living player. If that kills, it calls KillPlayer() and BuildPlayerRepop(). In every case it then calls RepopAtGraveyard(), which teleports a ghost (or the freshly released player) to the graveyard. The port only calls apply_damage for a non-ghost and does nothing else: no repop, no teleport, no log. For a ghost, apply_damage swallows the hit (unit_is_dead) and the ghost keeps falling in the void.
- C++: MotionGenerators/MovementHandler.cpp:741-766: `if (z < -500) { if (IsAlive()) { EnvironmentalDamage(DAMAGE_FALL_TO_VOID, GetMaxHealth()); if (!IsAlive()) { KillPlayer(); BuildPlayerRepop(); } } RepopAtGraveyard(); }`. Unit.cpp:6962 logs FALL_TO_VOID as DAMAGE_FALL.
- Rust: crates/world-core/src/world.rs:87208-87230 apply_fall_effects: `if position.z < VOID_FLOOR_Z { apply_damage(guid, max_health, guid, Direct, 1, now); return; }`. apply_damage (:55541) returns early for a ghost (is_dead() includes PLAYER_FLAGS_GHOST). It does not repop, release or teleport, and it sends no SMSG_ENVIRONMENTALDAMAGELOG. Physical school immunity (Divine Shield) also swallows the void kill, whereas EnvironmentalDamage does no immunity check for this type.
- Example: A ghost on a corpse run drops through a terrain seam and passes z=-500. In C++ RepopAtGraveyard sends it back to its graveyard. In the port it keeps falling with no spirit healer or corpse in reach, and a relog restores the void position, so it cannot resurrect without a GM.
- Reachability: Rare: falling through world geometry. When it happens to a ghost the character is stuck (rated major rather than critical only because of the rarity). Living players fall in the void too, and the auto-release and graveyard teleport are missing there as well.
- Refutation attempt: Read apply_fall_effects, apply_damage's dead guard (world.rs:55541) and Player::is_dead (entities.rs:959). Grepped for any other under-map, z<-500 or repop trigger: there is none. BattleGround::HandlePlayerUnderMap is only the base-class `return false` in classic, so no BG override is missed. Not in BURNDOWN or the divergence docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit c7d478be, from the earlier run. Falling below z=-500 now kills, logs and releases a living player, and repops a ghost. Green at HEAD. Test: world::lifecycle_tests::falling_out_of_the_world_releases_to_the_graveyard.

## F4: [GraveyardManager / instance release] A ghost released in an instance goes to an arbitrary linked graveyard, not the one nearest the instance entrance: Scholomance ghosts land at Chillwind Camp instead of Caer Darrow [severity: major]
- Lead id: `death-04`
- Difference: GetClosestGraveyardHelper ranks a dungeon's cross-map links by 2D distance from each graveyard to the instance's ghost_entrance and returns the nearest. The port's instance fallback, entrance_graveyard, takes `ORDER BY (g.faction = $team) DESC LIMIT 1` with no distance ranking, so among equal-faction links it returns whatever row PostgreSQL yields first.
- C++: Globals/GraveyardManager.cpp:67-98: for `mapId != entry->map_id` it computes dist2 = (entry.x-ghost_entrance_x)^2+(entry.y-ghost_entrance_y)^2 and keeps the minimum (entryEntr). It applies no faction preference beyond the team filter. GetClosestGraveYard :137-176 walks the area, zone and map tiers.
- Rust: crates/world-core/src/world/instance.rs:1026 instance_graveyard_fallback → crates/world-core/src/entities/graveyard_db.rs entrance_graveyard: `WHERE g.ghost_loc = $1 AND g.link_kind = 0 AND (faction 0 or team) ORDER BY (g.faction = $2) DESC LIMIT 1`. It never reads instance_template.ghostentrancex/y.
- Example: Scholomance (map 289, ghost_loc 2057) has two neutral links: 629 at (908.3,-1520.3) and 869 at (1236.9,-2412.0). The ghost entrance is (1274.8,-2552.6). C++ picks 869 (about 146 yd away). The port's query returns 629 for both teams (verified against the live DB), so every Scholomance release lands at the Western Plaguelands camp, about 1100 yd from the entrance.
- Reachability: Every release inside Scholomance. Shadowfang Keep (209) and Deadmines (1581) also have two links each, but the DB's row order happens to match C++ there. The faction-preference ORDER BY can also pick a farther team link over a nearer neutral one.
- Refutation attempt: Ran the exact entrance_graveyard query for ghost_loc 2057, 209 and 1581 with faction 469 and 67, and computed C++'s choice from instance_template ghost entrances. Read repop: the on-map nearest_graveyard finds nothing on map 289, so the fallback decides. The BURNDOWN row entities__Player_repop_graveyard#F1 (FIXED) covers the continent tier walk only. Not in the divergence docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 5c0740eb, from the earlier run. A dungeon's linked graveyards are now ranked by distance to the instance entrance. Green at HEAD. Test: entities::graveyard_db a_dungeon_ghost_goes_to_the_link_nearest_the_instance_entrance.

## F5: [Environment flags / liquids] LiquidType.dbc SpellId auras are not ported: Naxxramas slime (21 → spell 28801, -90% stats plus a DoT) never applies [severity: major]
- Lead id: `death-05`
- Difference: UpdateTerainEnvironmentFlags casts the liquid's LiquidType.SpellId on a player who is in or under that liquid, removes it on leaving, and suppresses the environmental timer for such liquids. The port's environment module lists this as a 'documented gap' and implements none of it.
- C++: Entities/Player.cpp:19113-19153: `if (liquid && liquid->SpellId) { if (res & (UNDER|IN)) { if (!HasAura) CastSpell(this, SpellId, TRIGGERED) } else RemoveAurasDueToSpell }`, plus removal on leaving the liquid or changing liquid entry. CheckMirrorTimerActivation ENVIRONMENTAL: `!(m_lastLiquid && m_lastLiquid->SpellId)`.
- Rust: crates/world-core/src/environment.rs:9 'Not modelled (documented gaps): the per-liquid LiquidType.dbc SpellId aura'. world.rs update_terrain_environment_flags (~:87313) only calls apply_liquid_status. There is no reference to 28801 anywhere in crates (grep).
- Example: data/dbc/LiquidType.dbc row 21 'Naxxramas - Slime' has SpellId 28801. spell_template 28801 'Slime' is aura 137 MOD_TOTAL_STAT_PERCENTAGE -91 plus aura 3 periodic damage 100. A raider wading through Naxxramas slime takes no penalty in the port.
- Reachability: Naxxramas slime pools (map 533). Row 21 is the only 1.12 liquid with a SpellId. That the Naxx WMO liquids use entry 21 is inferred from the DBC row name; vmaps were not parsed.
- Refutation attempt: Decoded LiquidType.dbc (5 rows: only 21 has SpellId=28801) and queried spell_template 28801. Grepped crates for 28801 (only a fishing-location row) and for LiquidType spell handling. 'Documented gap' appears only in a module doc, not in M4I_AUDIT, UPSTREAM_BUGS (U22 is a different liquid bug) or DIVERGENCE_REGISTER. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 45e5142c, from the earlier run. Ports the LiquidType.dbc SpellId aura (Naxxramas slime 28801). Green at HEAD. Test: environment a_liquid_that_names_a_spell_applies_it_while_in_and_drops_it_on_leaving.

## F6: [GiveLevel / level-up refill] A geared player dings at their naked max health and mana, not full [severity: major]
- Lead id: `level-01`
- Difference: On level-up C++ runs UpdateAllStats and only then sets health and mana to the new maximum, so the player is at full health and mana. Rust instead sets health and mana to the new naked maximum (base plus base stamina or intellect, with no gear or auras). It then recomputes the real maximum, which only clamps current health and mana down and never raises them. Any stamina or intellect gear or buff therefore leaves the player short after the ding.
- C++: Entities/Player.cpp Player::GiveLevel :2751-2759: InitTalentForLevel(); UpdateAllStats(); if (IsAlive()) SetHealth(GetMaxHealth()); SetPower(POWER_MANA, GetMaxPower(POWER_MANA)); SetPower(POWER_ENERGY, GetMaxPower(POWER_ENERGY));
- Rust: crates/world-core/src/world.rs apply_level_up (~59465): player.max_health = base_health + stat_bonus_local(stats.stamina,10); player.health = player.max_health; mana likewise from stats.intellect (stats = player_levelstats base row). Then aura_state::refresh_aura_modifiers -> recompute_max_vitals (world.rs:38790) sets max_health to the geared value but does `player.health = player.health.min(new_max_health)`, which never raises it.
- Example: A level-19 warrior with +40 stamina of gear dings to 20. The naked max is about 300 and the geared max about 700. C++ shows 700/700. Rust shows 300/700, and mana classes are likewise short by their intellect gear.
- Reachability: Every natural level-up (MapCommand::ApplyLevelUp from apply_xp) and every set_player_level call (GM, scripts, bot boost) by a player wearing any stamina or intellect item or holding a stamina or intellect buff. That is nearly every ding after the first few levels.
- Refutation attempt: I read apply_level_up in full, refresh_aura_modifiers (aura_state.rs:1351-1462, which calls recompute_max_vitals at +42), and recompute_max_vitals (world.rs:38790-38860, which only clamps). Nothing after refresh_aura_modifiers in apply_level_up refills health or mana. No test asserts full vitals after a geared ding. This is not the open DEEP_W1_wire#F16, which covers only the SMSG_LEVELUP_INFO health and mana words, not the live pools. It is not listed in the divergence register, M4I or UPSTREAM_BUGS.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 0e093f8f, from the earlier run. A level-up refills to the geared maximum, not the naked one. Green at HEAD. Test: world::lifecycle_tests::a_geared_player_dings_at_full_health_and_mana.

## F7: [GiveXP level loop] Level-up is single-step and async: a second XP award before it applies dings twice to the same level and eats the carry-over XP [severity: major]
- Lead id: `level-02`
- Difference: C++ GiveXP levels synchronously in a while loop: it subtracts each nextLvlXP and calls GiveLevel until the remainder is below the bar. Rust's apply_xp spawns one DB fetch for level+1 whenever total_xp >= next and applies it later as MapCommand::ApplyLevelUp. Player.level is unchanged until then, so a second XP award in the meantime spawns a second ApplyLevelUp for the same level. apply_level_up has no idempotence guard: the second call sets the same level again and subtracts next_level_xp again, this time the new level's larger bar, saturating to 0, so the carried-over XP is lost. It also sends a second SMSG_LEVELUP_INFO with zero deltas. A single award large enough to cross two levels also dings only once, leaving PLAYER_XP above PLAYER_NEXT_LEVEL_XP until the next award.
- C++: Entities/Player.cpp Player::GiveXP :2690-2704: newXP = curXP + xp + rested; while (newXP >= nextLvlXP && level < max) { newXP -= nextLvlXP; GiveLevel(level+1); level = GetLevel(); nextLvlXP = GetUInt32Value(PLAYER_NEXT_LEVEL_XP); } SetUInt32Value(PLAYER_XP, newXP);
- Rust: world.rs apply_xp (~59185-59238): player.xp += total; if next > 0 && total_xp >= next && level < max { let new_level = level + 1; tokio::spawn(level_up_data ...) -> MapCommand::ApplyLevelUp }. world.rs apply_level_up (~59465): no check that `level > player.level`; `player.level = level; player.xp = player.xp.saturating_sub(player.next_level_xp); player.next_level_xp = next_level_xp;`. MapCommand handler world.rs:23483 calls it unconditionally.
- Example: A level-30 mage at 1 XP below the bar AoE-kills three mobs in one tick, each worth about 300 XP. Award 1 crosses the bar and spawns ApplyLevelUp{31}. Awards 2 and 3 also see total_xp >= next(30) and spawn two more ApplyLevelUp{31}. The first apply leaves about 899 carry-over XP. The second subtracts next(31) and floors the XP at 0. C++ keeps the about 899 XP at level 31.
- Reachability: Any two XP awards to one player between the threshold-crossing award and the processing of the async ApplyLevelUp: an AoE multi-kill in one tick, a kill plus an exploration discovery, or a quest turn-in plus a kill. This is normal play around every ding for AoE grinders and groups. Plugin-deferred XP takes the same apply_xp path.
- Refutation attempt: I read apply_xp, the ApplyLevelUp dispatch (world.rs:23483-23500) and apply_level_up, and found no pending-ding flag and no level comparison. set_player_level (world.rs:59436) is synchronous, but only for GM and boost calls, and its doc comment acknowledges the async race for the boost case. I grepped BURNDOWN for ding, level-up and multi-level and found nothing open.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 0e093f8f, from the earlier run. Only one XP ding is in flight at a time (pending_dings), and level-ups cascade without losing carry-over XP. Green at HEAD. Test: world::lifecycle_tests::awards_before_a_ding_lands_neither_double_ding_nor_eat_the_carry_over.

## F8: [Pet kill XP (RewardSinglePlayerAtKill / RewardGroupAtKill_helper)] Hunter pets get kill XP only through the owner's award: no pet XP or loyalty progress when the owner is at max level, dead, or the mob is grey to the owner [severity: major]
- Lead id: `level-03`
- Difference: C++ gives the pet its own award, MaNGOS::XP::Gain(pet, victim), based on the pet's level, separately from the owner's GiveXP, which may return early. Rust calls give_pet_xp(killer, xp) only from the tail of apply_xp, passing the owner's XP. apply_xp returns before that point when the owner is at the level cap or dead, and when the owner's award is 0. In those cases the pet gets no XP, no loyalty-gate XP (UpdateRequireXpForNextLoyaltyLevel) and no KillLoyaltyBonus. When the pet is below the owner, the amount is also the owner's level-based XP, not the pet's.
- C++: Entities/Player.cpp RewardSinglePlayerAtKill :18813-18816: GiveXP(MaNGOS::XP::Gain(this, creatureVictim), creatureVictim); if (Pet* pet = GetPet()) pet->GivePetXP(MaNGOS::XP::Gain(pet, creatureVictim)); GiveXP returns early at max level (:2679), which does not affect the pet call. Groups/Group.cpp RewardGroupAtKill_helper :1511-1516: pet_xp = MaNGOS::XP::Gain(pet, creatureVictim) ... pet->GivePetXP(...). Pet.cpp GivePetXP :1087-1126 runs UpdateRequireXpForNextLoyaltyLevel and KillLoyaltyBonus even when level >= maxlevel.
- Rust: world.rs apply_xp ~59157-59162: `match ... Some(Entity::Player(player)) if !player.is_dead() && player.level < max_player_level => {} _ => return` and `if total == 0 { return; }` both come before `if source.is_some() { self.give_pet_xp(killer, xp); }` (~59239). give_pet_xp has no other caller (rg give_pet_xp).
- Example: A level-60 hunter tames a level-55 beast and kills level-58 mobs. In C++ the pet earns XP toward 60 and loyalty-gate XP each kill. In Rust the pet never levels and its loyalty never advances from kills. Likewise, a level-30 hunter levelling a level-20 pet on level-22 mobs (grey to the hunter) gives the pet nothing in Rust.
- Reachability: Every level-60 hunter levelling or loyalty-raising a newly tamed pet, which is standard endgame play. Also any hunter killing mobs grey to themselves but not to the pet, and any kill landing while the hunter is dead.
- Refutation attempt: I read apply_xp, give_pet_xp (world.rs:59247-59322) and award_kill_xp/award_group_kill_xp, and confirmed the only give_pet_xp call site. The BURNDOWN pet rows (PET_FORMULAS_SWEEP#F2/F5/F6, entities__Pet#F2, DEEP_W2_partial#F138) are FIXED or concern rate rounding. None covers the call site or pet-level gain. UPSTREAM_BUGS and the divergence register have no pet-XP entry. Upstream's group arm applies `rate` twice to pet XP; that is an upstream bug Rust need not mirror, but the pet still needs its own Gain.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 078982eb, from the earlier run. A hunter pet earns its own kill XP (MaNGOS::XP::Gain(pet, victim)) separately from the owner's award. Green at HEAD. Test: world::lifecycle_tests::a_max_level_hunters_pet_still_earns_kill_experience.

## F9: [CheckAreaExploreAndOutdoor] Ghosts and corpses explore areas: the bit is set and the discovery message shows XP that is never granted, so the exploration XP is lost permanently [severity: major]
- Lead id: `level-04`
- Difference: C++ CheckAreaExploreAndOutdoor returns at once if !IsAlive() (and if IsTaxiFlying()), so a ghost discovers nothing and the area stays unexplored for a later alive visit. Rust check_exploration has no alive gate. It sets and persists the PLAYER_EXPLORED_ZONES bit and sends SMSG_EXPLORATION_EXPERIENCE with the computed XP. It then calls grant_xp, and apply_xp drops the award because the player is dead.
- C++: Entities/Player.cpp Player::CheckAreaExploreAndOutdoor :6150-6154: if (!IsAlive()) return; if (IsTaxiFlying()) return;
- Rust: world.rs check_exploration (~73559-73640) has no is_dead or taxi test. Its only caller is move_player (~89077-89085), on the 'recheck' throttle, which also has no dead gate. The bit is persisted via save_explored_zones and exploration_experience(area, xp) is sent. apply_xp then returns on `player.is_dead()` (entities.rs:959: health == 0 || is_ghost).
- Example: A level-20 player dies and the spirit runs from a graveyard through an unexplored sub-zone. Rust shows 'Discovered X: 450 experience gained' but grants 0 XP, and the bit is saved. Alive revisits give nothing, so the 450 XP is lost for good. C++ gives the 450 XP on the first alive visit.
- Reachability: Every corpse run through an unexplored area, which is common when levelling in new zones because graveyards are often in unexplored sub-areas.
- Refutation attempt: I read move_player from the top (teleport gate only) through the exploration block, and check_exploration in full. I grepped rg check_exploration and found one call site. is_dead covers ghosts. Not in BURNDOWN (the DEEP_W6 F28/F29 rows concern quest exploration credit), the divergence register, M4I or UPSTREAM_BUGS.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commits d9b87c75 and 6297a485 (test cleanup), from the earlier run. The dead and taxi passengers no longer discover areas. Green at HEAD. Test: world::lifecycle_tests::a_ghost_explores_nothing.

## F10: [Player::LoadFromDB (saved power)] Saved mana is cut to the naked (gear-less) maximum at load, so a caster relogs with less mana [severity: major]
- Lead id: `login-01`
- Difference: Rust clamps the stored power to max_power while the player is being loaded. At that point max_power is only the class base plus the intellect bonus from player_levelstats, with no gear, enchants, talents or auras. Nothing raises current power afterwards, because clamp_vitals_to_max only clamps down. C++ clamps saved power only after _LoadInventory, _LoadAuras and UpdateAllStats. Health is correctly left unclamped (the Rust comment explains exactly this hazard), but power is not.
- C++: Entities/Player.cpp Player::LoadFromDB: _LoadAuras (:14457), _LoadInventory (:14475), then UpdateAllStats() (~:14553), then `SetPower(Powers(i), savedpower > GetMaxPower(Powers(i)) ? GetMaxPower(Powers(i)) : savedpower)` (~:14561)
- Rust: crates/world-core/src/entities/player/load.rs:332 `power: row.power.map_or(power, |stored| stored.unsigned_abs().min(max_power))`, where max_power = basemana + stat_bonus(levelstats int, 15) (:113-120). crates/world-core/src/world.rs:38769 clamp_vitals_to_max only does `.min(max)`. recompute_max_vitals (:38790) clamps current values down only.
- Example: A level 60 mage has a naked maximum of about 1,500 mana and a geared maximum of about 4,000. They log out at full mana (4,000 saved). On relog they are loaded with 1,500, and the bar shows 1,500/4,000. C++ restores 4,000/4,000.
- Reachability: Every relog of a mana-class character whose saved mana is above the naked maximum. Local DB: 48 of the 104 mana-class characters have a stored `power` above basemana plus the levelstats intellect bonus, and every one of them loses mana on their next login.
- Refutation attempt: Looked for any later restore of the saved power. Searched load.rs: `row.power` is read only at :332. Read world.rs enter, which runs reapply_stored_auras, apply_known_passives, reconcile_equip_auras, item_set::reconcile and then clamp_vitals_to_max (:88375-88390); none of them raise current power. Read clamp_vitals_to_max (:38769-38785): it is a pure min. Not in BURNDOWN (searched for mana together with relog, login and load), not in DIVERGENCE_REGISTER, M4I_AUDIT or UPSTREAM_BUGS.
- Verification: orchestrator: load.rs:330-332 `stored.unsigned_abs().min(max_power)` with a gear-less max_power
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit c2a0179a, from the earlier run. Saved power is no longer cut to the naked maximum at load. Green at HEAD. Test: world::lifecycle_tests::saved_mana_survives_entering_the_world_with_its_bonuses.

## F11: [WorldSession::LogoutPlayer] Logging out dead before releasing does not release the spirit; the character comes back dead at the death spot [severity: major]
- Lead id: `logout-01`
- Difference: C++ LogoutPlayer runs BuildPlayerRepop and RepopAtGraveyard when the player has a running death timer. That timer is set on every death in KillPlayer and cleared only by repop or resurrect. C++ also kills and repops a player in Spirit of Redemption. The Rust logout (MapCommand::Leave, then leave(guid, true)) has no death arm. It saves health 0 without the ghost flag, so the character logs back in lying dead with no corpse, and the 6-minute auto-release timer is lost.
- C++: Server/WorldSession.cpp LogoutPlayer (:646-660): `if (_player->GetDeathTimer()) { deleteReferences(); BuildPlayerRepop(); RepopAtGraveyard(); } else if (HasAuraType(SPELL_AURA_SPIRIT_OF_REDEMPTION)) { ...KillPlayer(); BuildPlayerRepop(); RepopAtGraveyard(); }`. Entities/Player.cpp KillPlayer :4429 `m_deathTimer = 6 * MINUTE * IN_MILLISECONDS` (in instances as well), cleared at RepopAtGraveyard :4716 and ResurrectPlayer :4333.
- Rust: crates/world-core/src/world.rs:22248 MapCommand::Leave calls task.leave(guid, true); leave() (:89530-89830) runs drop_session_state, combat_stop, relocate_ineligible_logout and the saves, with no repop and no death-timer check. death_timers is consulted only by tick_death_timers (:56405) and is armed only in open world at death (:56320-56326).
- Example: A player dies to a mob in Elwynn and logs out (or disconnects) without clicking Release Spirit. C++: on the next login they are a ghost at the Northshire graveyard and their corpse is at the death spot. Rust: they log in lying dead at the death spot with no release timer running.
- Reachability: Any death followed by a logout or disconnect before release. Local DB: 1 of 177 characters is stored at health 0 without PLAYER_FLAGS_GHOST, a state C++ cannot produce on a clean logout.
- Refutation attempt: Searched world.rs and world/*.rs for GetDeathTimer, death_timers and repop on the logout path: death_timers appears only at insert (:56324), tick (:56409) and resurrect_ops.rs:36. Read leave() (:89530-89830) and drop_session_state (:89111-89210): no repop. Read the WorldCommand::Logout arm (:16261+), which handles guild, channels and queues only. Not in BURNDOWN (searched for dead together with logout); handlers__MiscHandler F1/F5/F7/F8 cover the timer, cancel, sit and opcode only.
- Verification: orchestrator: leave() (world.rs:89530-89830) has no repop, death-timer or ghost handling
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit d55f3dda, from the earlier run. Logging out dead before release now releases the spirit and saves a ghost at its graveyard. Green at HEAD. Test: world::lifecycle_tests::logging_out_dead_releases_the_spirit.

## F12: [Player::_SaveAuras / _LoadAuras (and far teleport)] Saved auras lose their charges, stack count and remaining absorb, so a relog or any far teleport refills them [severity: major]
- Lead id: `save-01`
- Difference: C++ saves each holder's stackcount, remaincharges and current per-effect m_amount, and restores them through SetLoadedState. The Rust table character_aura has only (spell, caster, rolled1..3, remaining_ms). rolled is written once, eagerly, at apply time. reapply_stored_auras rebuilds the holder through apply_holder, which sets charges to initial_charges(spell) and stacks to 1. Absorb pools are the live modifier amount, which is decremented in place and never written back. The same load-and-reapply runs on every far teleport (world.rs:89862), not only at login.
- C++: Entities/Player.cpp Player::_SaveAuras (:15856-15923) writes `stackcount`, `remaincharges` (GetAuraCharges) and `basepoints0..2 = aur->GetModifier()->m_amount`. Player::_LoadAuras feeds them back through holder->SetLoadedState(caster, item, stackcount, remaincharges, maxduration, remaintime).
- Rust: crates/world-core/src/entities/player/auras.rs save_aura/load_stored_auras: the columns are spell, caster_guid, rolled1-3 and remaining_ms only. aura_state.rs:891-912 saves the rolled values once at apply. world.rs:59669 reapply_stored_auras calls auras.rs apply_holder, which sets `charges: initial_charges(spell)` and `stacks: 1` (auras.rs:951-952, 1007-1008). auras.rs:1272 absorb() decrements `modifier.2` in memory only. world.rs:89854-89866 (far teleport) reloads character_aura and reapplies it.
- Example: A shaman's Lightning Shield (324, proccharges 3) has 1 charge left. They step through a dungeon portal (a far teleport) and arrive with 3 charges. Likewise, Inner Fire (588, 20 charges) with 5 left comes back with 20. A Power Word: Shield that has absorbed 400 of 500 comes back as a fresh 500 shield after relogging or zoning. A 5-stack debuff on the player comes back as 1 stack.
- Reachability: Every far teleport (instance portals, battlegrounds, cross-continent boats and zeppelins, hearthstone and mage portals across maps) and every relog by a player holding a charged, stacked or absorb aura. Charged buffs found in spell_template include Lightning Shield (3), Inner Fire (20) and Combustion (3).
- Refutation attempt: Checked the schema with `\d vanilla.character_aura`: there is no stack, charges or amount column. Read load_stored_auras and StoredAura (entities.rs:573): no such fields. Read reapply_stored_auras (world.rs:59669-59735): it builds auras::Application with rolled only. Read apply_holder (auras.rs:851-1010): fresh holders take initial_charges and stacks 1. BURNDOWN: auras__SpellAuraHolder#F1 modelled StackAmount live, not its persistence; entities__Player_item_use#F3 covers item charges, not aura charges; nothing open matches. No ADR or divergence entry covers it.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit bccdba6d. Migration 0091 adds nullable stacks, charges and amount1..3 to character_aura; the orchestrator may need to renumber it. These are written at apply, by the periodic save and by the map-leave snapshot (new aura_save_snapshot), and restored on relog and far teleport through ActiveAura::set_loaded_state, with upstream's clamps. Queries are now runtime queries because .sqlx is frozen. The SQL was checked against the live schema inside a rolled-back transaction; no live-DB test was added. dbtool migrate-players now carries stackcount, remaincharges and basepoints into the new columns. Test: world::lifecycle_tests::a_reloaded_aura_keeps_its_charges_stacks_and_shield.

## F13: [Player::TeleportTo near arm / Unit::NearTeleportTo] Same-map teleports within 100 yd, chairs included, always end combat and wipe the player from every threat list [severity: major]
- Lead id: `travel-01`
- Difference: Unit::NearTeleportTo adds TELE_TO_NOT_LEAVE_COMBAT for a player whose destination is closer than 100 yd, so the near arm skips CombatStop(). The port's near teleport (MapState::teleport_player) calls combat_stop unconditionally. combat_stop runs threat_state::clear_threat_for, which removes the player from every creature's threat list and ends every attacker's swing.
- C++: Entities/Unit.cpp:10604-10611 `if (GetDistance(x, y, z, DIST_CALC_NONE) < 100.f * 100.f) options |= TELE_TO_NOT_LEAVE_COMBAT;` then Entities/Player.cpp:2016 `if (!(options & TELE_TO_NOT_LEAVE_COMBAT)) CombatStop();`. The chair arm calls this path: Entities/GameObject.cpp:1629 `user->NearTeleportTo(slotX, slotY, GetPositionZ(), GetOrientation());`. So do same-map spell teleports: Spells/SpellEffects.cpp:1711 `unitTarget->NearTeleportTo(...)`.
- Rust: crates/world-core/src/world.rs:57250 `fn teleport_player` -> :57317 `self.combat_stop(player_guid);` with no distance or option test. crates/world-core/src/world.rs:59822 `combat_stop` -> `combat_stop_with` -> threat_state.rs:742 `clear_threat_for` (removes `unit` from every `table` list and from `attacked_by`). Callers: sit_on_chair (world.rs:78479 -> 78512 `self.teleport_player(player_guid, destination)`), teleport_units for same-map spell teleports (world.rs:57199), and ScriptCtx::teleport_player (world.rs:6793).
- Example: A player in melee with a mob clicks a bench 2 yd away. can_use_now (world.rs:75397) has no combat gate for CHAIR, so sit_on_chair -> teleport_player -> combat_stop. The mob loses its only threat entry and evades home at full health. Upstream: the 2 yd hop keeps combat and the mob keeps attacking. The same happens to a raider moved within 100 yd by a boss teleport spell. Upstream keeps them in combat and on the threat list.
- Reachability: Every chair or bench use while in combat: CHAIR objects are usable with no combat refusal (world.rs:75397-75450). Also every same-map TELEPORT_UNITS spell landing within 100 yd, and every scripted ScriptCtx::teleport_player.
- Refutation attempt: I looked for an options or distance parameter on teleport_player and found none (one signature, world.rs:57250). I looked for a combat gate on chairs in can_use_now and gameobject_use_unchecked: there is none, and C++ CanUseNow has none either. combat_stop really clears threat (threat_state.rs:742-746). This is not in BURNDOWN: grep for teleport/chair gives only entities__Player_teleport#F2 (FIXED, 'does not break combat'), which ADDED the unconditional stop, and DEEP_W1_wire#F5 (order counter). No ADR or divergence entry.
- Verification: orchestrator: teleport_player (world.rs:57250+) calls combat_stop(player_guid) with no distance test; its own comment names TELE_TO_NOT_LEAVE_COMBAT
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 56854269. New near_teleport_player (Unit::NearTeleportTo) treats a hop under 100 yd as TELE_TO_NOT_LEAVE_COMBAT, so combat_stop is skipped. Switched to it: chairs, same-map TELEPORT_UNITS, TeleUnitsFaceCaster, LeapForward, Stuck, .go warp and both ScriptCtx hops (upstream NearTeleportTo). Plain TeleportTo callers are unchanged. Test: world::lifecycle_tests::a_short_near_teleport_keeps_combat.

## F14: [Player::TeleportTo near arm (pet)] A same-map teleport never puts the pet away; after a same-continent hearth the pet is left behind and walks across the continent [severity: major]
- Lead id: `travel-02`
- Difference: In the near arm, upstream calls UnsummonPetTemporaryIfAny() when the pet is more than 50 yd from the destination, and breaks an outgoing charm beyond 100 yd. The pet comes back at the client's MSG_MOVE_TELEPORT_ACK. The port's near teleport has no pet or charm handling. teleport_acknowledged calls resummon_pet_temporary_unsummoned_if_any, but nothing ever stored the pet, so the live pet stays at the old spot and its follow generator walks it toward the owner.
- C++: Entities/Player.cpp:1971-1984 `if (GetMapId() == mapid) { if (Unit* charm = GetCharm()) if (!charm->IsWithinDist3d(x, y, z, 100.f)) BreakCharmOutgoing(charm); if (Pet* pet = GetPet()) if (!pet->IsWithinDist3d(x, y, z, 50.f)) UnsummonPetTemporaryIfAny(); }`. The resummon is MotionGenerators/MovementHandler.cpp:353 `ResummonPetTemporaryUnSummonedIfAny()` at the teleport ack.
- Rust: crates/world-core/src/world.rs:57250-57345 `teleport_player`: clear_spline, update_position, zone_update, teleport_ack, combat_stop, update_pvp_contested, destroy/create. There is no unsummon_pet_temporary_if_any. Its only caller is taxi_state.rs:358. The pet follower never teleports (motion_master.rs:468, 'It NEVER teleports the follower: a far target is always WALKED to'). teleport_acknowledged (world.rs:78520) resummons only what was stored.
- Example: A hunter in Loch Modan (map 0) uses the Hearthstone bound in Ironforge (map 0). teleport_units sees dest.map == map_id and calls teleport_player. The hunter lands in Ironforge with no pet nearby, and the pet starts pathing from Loch Modan toward Ironforge. Upstream: the pet is stored at departure and resummoned beside the hunter on arrival.
- Reachability: Every same-map hearthstone, mage teleport, GM summon or long spell teleport by a hunter or warlock with a pet out. That covers same-continent hearths in all normal play.
- Refutation attempt: I grepped unsummon_pet_temporary_if_any: one non-definition caller (taxi_state.rs:358). I checked tick_pets (world.rs:48731) for a distance-based unsummon or teleport: there is none. Upstream Pet::Update's distance unsummon applies only when the owner charms something else (Pet.cpp:663), so the near-arm unsummon is upstream's only mechanism. Not in BURNDOWN or the divergence register.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 56854269. The near arm of TeleportTo now breaks an outgoing charm left more than 100 yd behind (IsWithinDist3d, which includes combat reach) and temporarily unsummons a pet left more than 50 yd behind. The existing teleport-ack resummon brings the pet back. Test: world::lifecycle_tests::a_same_map_teleport_stores_a_pet_left_behind.

## F15: [WorldSession::HandleMoveWorldportAckOpcode (mount check)] A mount carried through an instance portal is never dismounted on a map that forbids mounts [severity: major]
- Lead id: `travel-03`
- Difference: On worldport ack, upstream runs `if (!map->IsMountAllowed()) RemoveSpellsCausingAura(SPELL_AURA_MOUNTED)`. Mount auras carry no LEAVE_WORLD interrupt flag, so the port persists them across the far teleport and reapplies them on arrival, but no arrival code checks mount_allowed. The indoor outdoor-only strip fires only inside indoor WMO groups, so outdoor parts of no-mount dungeons keep the rider mounted.
- C++: MotionGenerators/MovementHandler.cpp (HandleMoveWorldportAckOpcode lambda) `if (!map->IsMountAllowed()) _player->RemoveSpellsCausingAura(SPELL_AURA_MOUNTED);`. Maps/Map.cpp:2955 IsMountAllowed: non-dungeon true, otherwise instance_template.mountAllowed.
- Rust: Arrival path crates/world-core/src/world.rs:88375 `self.reapply_stored_auras(guid, &stored_auras)` followed by passives, equip and taxi. There is no mount check. `mount_allowed` is read only by the cast refusal (world/cast_state.rs:1414 `map_refuses_mount`). is_save_to_db_holder (aura_state.rs:347) keeps any aura without LEAVE_WORLD (0x80000). Mount spells 458/6648/13819/23214 have aurainterruptflags=128. strip_outdoor_auras_if_indoors (world.rs:88738) needs nav.is_indoors.
- Example: A player rides Summon Charger (23214) through the Stratholme portal. Stratholme (329) has instance_template.mountallowed=0. Upstream dismounts them on arrival. In the port they arrive mounted and keep riding through Stratholme's outdoor streets, where a fresh mount cast is refused.
- Reachability: Entering any of the 28 instance maps with mountallowed=0 (DB: all except 36, 209, 309, 509) while mounted. This is common, because players ride up to portals.
- Refutation attempt: I grepped the enter path (world.rs:88300-88800) for mount, mount_allowed and MOUNTED: nothing besides the indoor strip. I grepped map_refuses_mount: cast_state.rs only. I confirmed from the DB that mount auras lack the LEAVE_WORLD flag, so the stored-aura carry does restore them. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 9235e36b. enter() now runs worldport_arrival for every non-login entry. On a dungeon with mount_allowed=0 it removes SPELL_AURA_MOUNTED (HandleMoveWorldportAckOpcode + Map::IsMountAllowed). A fresh login keeps the mount, as upstream does. Test: world::lifecycle_tests::a_mount_carried_into_a_no_mount_dungeon_comes_off.

## F16: [teleport ack / worldport ack / taxi end (Honorless Target)] Honorless Target (2479) is never applied on arrival in a PvP-enforced area, battlegrounds included [severity: major]
- Lead id: `travel-04`
- Difference: Upstream casts spell 2479 (SPELL_AURA_NO_PVP_CREDIT) on the player after a worldport into a PvP-enforced area, after a near teleport that changes zone into one, and at the end of a taxi flight into one. A battleground counts as enforced on every realm type (AREATEAM_NONE && InBattleGround), so does an enemy capital, and on a PvP realm so does every enemy or contested zone. The port computes in_pvp_enforced_area but never casts 2479 anywhere, so a player killed right after porting in still gives honor.
- C++: MotionGenerators/MovementHandler.cpp:245 (worldport ack) `if (GetPlayer()->pvpInfo.inPvPEnforcedArea) GetPlayer()->CastSpell(GetPlayer(), 2479, TRIGGERED_OLD_TRIGGERED);`. :347-351 (teleport ack, zone changed). Entities/Player.cpp:17276-17277 (OnTaxiFlightEnd). The honor gate is Player.cpp:6637 `if (uVictim->GetAura(2479, EFFECT_INDEX_0))`.
- Rust: `rg 2479` over crates/world-core/src and crates/content/src finds only a doc comment (auras.rs:61) and a test (auras.rs:2022). zone_update (world.rs:72325) sets `player.pvp.in_pvp_enforced_area = enforced` and calls update_pvp but casts nothing. land_taxi (world.rs:57101) and teleport_acknowledged (world.rs:78520) cast nothing either.
- Example: An Alliance player accepts a Warsong Gulch port. On arrival upstream gives them Honorless Target for its duration, and a Horde player who kills them in that window earns no honor. In the port the kill pays full honor.
- Reachability: Every battleground entry on any realm, every arrival in an enemy capital, and on PvP realms (GameType 1/8/16) every teleport, hearth or flight into enemy or contested territory.
- Refutation attempt: I searched for 2479, 2_479 and HONORLESS in core and content: no cast site. auras.rs:61 says it is 'cast on a player who just rezzed at a spirit healer', but no such cast exists, and the upstream spirit healer does not cast it (its only C++ casts are the three teleport sites plus OnTaxiFlightEnd). Not in BURNDOWN or the divergence register.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit 9235e36b. Honorless Target (2479) is now cast in a PvP-enforced area at three points: the worldport arrival, a near-teleport ack that changed zone (new teleport_zone_changed set filled when the teleport is ordered), and land_taxi. Also corrected the AURA_NO_PVP_CREDIT doc comment, which described a spirit-healer cast that does not exist. Test: world::lifecycle_tests::arriving_in_a_pvp_enforced_area_is_honorless.

## F17: [Player::GetAreaTriggerLockStatus via HandleAreaTriggerOpcode/TeleportTo] Area-trigger portals skip the PvP-rank, instance-full, encounter-in-progress and permanent-bind rungs; only the login ladder checks them [severity: major]
- Lead id: `travel-05`
- Difference: Upstream's TeleportTo runs the whole GetAreaTriggerLockStatus ladder for every area-trigger teleport, and the worldport ack runs it again. The port ported the full ladder (world/area_lock.rs) but calls it only at login. The trigger path (try_areatrigger_teleport) checks condition, level, item, quest, raid group and the new-instance throttle only. Gone from the trigger path: the honour-hall rank gate (triggers 2527/2532, visual rank < 6), AREA_LOCKSTATUS_INSTANCE_IS_FULL, AREA_LOCKSTATUS_ZONE_IN_COMBAT and AREA_LOCKSTATUS_HAS_BIND. The instance-cap check used to sit in the arrival resolver and was moved into the login-only ladder.
- C++: Entities/Player.cpp:20041-20043 `if (at->entry == 2532 || at->entry == 2527) if (GetHonorRankInfo().visualRank < ENTER_HALL_RANK) return AREA_LOCKSTATUS_PVP_RANK;`. :20057-20073 instance full (`GetPlayersCountExceptGMs() >= GetMaxPlayers()`), `IsEncounterInProgress()` -> ZONE_IN_COMBAT, perm bind -> HAS_BIND. Called from TeleportTo Player.cpp:1940-1946 and the worldport ack.
- Rust: crates/world-core/src/world.rs:74319 `try_areatrigger_teleport` has no rank, cap, encounter or bind test before begin_far_teleport. The ladder world/area_lock.rs:254 (PvpRank) and :268-280 (instance_refuses_entrant) is reached only through `area_lock::relocate_login_if_locked` (world.rs:15628), gated `if !online.contains_key(&player.guid)` (genuine sign-on only). world.rs:15704 says the cap 'is now one rung of the lock ladder above'. `rg instance_refuses_entrant|encounter_in_progress(` finds no transfer-path caller.
- Example: A rank-1 Alliance player walks into the Champions' Hall door in Stormwind (areatrigger_teleport 2532, target map 449). Upstream refuses with 'You must be a Knight or higher rank...'. The port teleports them in. Likewise a 6th player can enter a 5-man copy, a 41st a 40-man raid, and anyone can zone into Molten Core mid-boss.
- Reachability: Any player at the two honour-hall doors, any portal into a copy at its cap, and any zone-in during an encounter. All normal play.
- Refutation attempt: I checked map_script.veto_area_trigger_teleport: it is an instance-script veto, not a rank check, and `rg 2527|2532` in crates/content finds nothing. I checked the far-teleport arrival arm (world.rs:15600-15720): the ladder is gated to non-online players, and resolve_dungeon_instance does no cap test. BURNDOWN has only instancing__MapManager#F1/F2 (FIXED, unrelated). No divergence entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit aafd6418. The honour-hall rank rung (2527/2532) now runs on the map. A non-GM entering a dungeon or raid asks the registry for the full ladder (WorldCommand::AreaTriggerLock -> area_lock::transfer_lock_status, no forceAllChecks), which covers INSTANCE_IS_FULL, ZONE_IN_COMBAT and HAS_BIND. The answer comes back as MapCommand::AreaTriggerLocked, so the map never blocks on the registry. Refusals are reported as SendTransferAbortedByLockStatus does. Seven existing entrance tests now call the new harness helper admit_dungeon_doors to answer the registry. Test: world::lifecycle_tests::a_dungeon_door_waits_for_the_live_copy_rungs, world::lifecycle_tests::the_champions_hall_refuses_a_low_rank.

## F18: [Player::ActivateTaxiPathTo (taxi-master case)] Taking a flight skips the mounted, shapeshifted, casting, client-control and trade gates; a mounted rider flies with the mount aura on and lands with no mount model [severity: major]
- Lead id: `travel-08`
- Difference: For a flight-master activation, upstream refuses a rider who is mounted (ERR_TAXIPLAYERALREADYMOUNTED), in a disallowed mount form (ERR_TAXIPLAYERSHAPESHIFTED), casting (ERR_TAXIPLAYERBUSY) or logging out, or who has lost client control. On success it also calls CombatStop and TradeCancel. The port's activate_taxi checks only dead/combat, known nodes, an already-running flight, the start node, money and routes. A rider on an aura mount boards with the aura still on. Boarding overwrites the display with the gryphon, and land_taxi then writes a mount display of 0 while the mount aura (and its speed) is still active.
- C++: Entities/Player.cpp:17102-17123 `if (HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)) return false; if (npc) { if (GetMountID()) { SendActivateTaxiReply(ERR_TAXIPLAYERALREADYMOUNTED); return false; } if (IsInDisallowedMountForm()) {...SHAPESHIFTED} if (IsNonMeleeSpellCasted(false)) {...BUSY} }`. Then :17171-17176 `UnsummonPetTemporaryIfAny(); CombatStop(); TradeCancel(true);`
- Rust: crates/world-core/src/world/taxi_state.rs:451-560 activate_taxi: is_dead || player_in_combat, taxi_known, `taxi_flights.contains_key` (the only 'already mounted' test), taxi_start_check, fare and routes. No aura-mount, shapeshift, cast, trade or logout test. begin_taxi_flight (:325) purges only AURA_INTERRUPT_FLAG_MOUNTING auras (mount auras have aurainterruptflags=128). world.rs:57101 land_taxi always sends `mount_display_update(player_guid, 0)`.
- Example: A player on Brown Horse (458) talks to a gryphon master and picks a destination. The port accepts and charges the fare. The gryphon model replaces the horse for the flight. On landing the display is set to 0, so the player looks unmounted while still holding the mount aura and its speed bonus. Upstream answers ERR_TAXIPLAYERALREADYMOUNTED and the flight never starts. A cat-form druid also boards where upstream refuses.
- Reachability: Any mounted or shapeshifted player, and bots: bot_travel_exec.rs:665 and bot_ops.rs:3922 call activate_taxi directly, and bots ride mounts while travelling.
- Refutation attempt: I followed the session arm (server.rs:2029 -> world.rs:10609 -> 23207 -> taxi_state::activate_taxi): no extra gate on the way. I checked whether mount auras carry the MOUNTING interrupt flag that purge_mount_interrupts strips: the DB says 128 for 458/6648/13819/23214. BURNDOWN has taxi__Taxi#F1/F2 (FIXED; start-node guard and display fallback) only.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-lifecycle @bccdba6d, merged to main): Commit a4ab9ce6. A flight-master activation now refuses: logging out (BUSY; the session passes logout.pending through ActivateTaxi), client control lost (silent), mounted (ALREADY_MOUNTED), a disallowed mount form (SHAPESHIFTED), and casting (BUSY). On success it runs CombatStop and TradeCancel. is_in_disallowed_mount_form was moved out of the mount cast check so both share it. Bots now dismount and drop a refused form before using a flight master, as playerbot TaxiAction does. Test: world::lifecycle_tests::a_flight_master_refuses_the_mounted_and_the_shapeshifted.

## F19: [HandleCharCreateOpcode / ObjectMgr::CheckPlayerName] Character-name check accepts any Unicode letter and mixed scripts, and ignores StrictPlayerNames [severity: minor]
- Lead id: `create-01`
- Difference: C++ CheckPlayerName runs isValidString(wname, StrictPlayerNames, false, create). With mask 0, the whole name must be extended Latin, or wholly Cyrillic, or wholly East Asian; otherwise it answers CHAR_NAME_MIXED_LANGUAGES (0x47). Rust normalize_name accepts any `char::is_alphabetic` string and never calls the already-ported names::is_valid_string. So Greek, Arabic and mixed Latin+Cyrillic names pass, and config.strict_player_names is dead. Its doc comment claims the port allows 'ASCII letters only', which the code does not enforce.
- C++: Globals/ObjectMgr.cpp:8204 CheckPlayerName → isValidString (:8128-8162) → CHAR_NAME_MIXED_LANGUAGES. Called from CharacterHandler.cpp:398.
- Rust: bin/vanilla-world/src/server.rs:4352-4380 normalize_name (`letters.iter().all(|c| c.is_alphabetic())` → InvalidCharacter). crates/world-core/src/names.rs:159 is_valid_string exists but is not used for player names. crates/world-core/src/config.rs:256-259 strict_player_names has no reader.
- Example: A create request with the name 'Аrthas', whose first letter is CYRILLIC CAPITAL A followed by Latin letters. C++ rejects it with CHAR_NAME_MIXED_LANGUAGES; Rust creates it, and the name is visually identical to 'Arthas'. 'Ωmega' is also accepted by Rust and rejected by C++. With StrictPlayerNames=1, C++ rejects 'Zoë' while Rust accepts it.
- Reachability: Any character create or rename (server.rs:4473 uses the same function) that has non-Latin or mixed-script letters. Typing them depends on the client or locale, and a crafted packet always can. No live measure of existing names was taken.
- Refutation attempt: Searched for every reader of strict_player_names and every caller of is_valid_string: names.rs is used for pet and charter paths only. Checked BURNDOWN for CheckPlayerName, strict and name: no open row. DIVERGENCE_REGISTER and M4I_AUDIT have no entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 266099a7: create/rename go through check_player_name (title-case, length, names::is_valid_string with StrictPlayerNames/RealmZone, create=true) answering CHAR_NAME_MIXED_LANGUAGES 0x47; whois keeps the plain normalizer. Config doc corrected, example regenerated. Red shown by mutation (is_valid_string clause disabled). Test: vanilla-world server::tests::a_new_name_is_one_script_the_strict_mask_admits.

## F20: [HandleCharCreateOpcode (Player::ValidateAppearance)] Character create never checks the appearance bytes against CharSections or CharacterFacialHairStyles [severity: minor]
- Lead id: `create-02`
- Difference: C++ answers CHAR_CREATE_FAILED when skin, face, hair or facial hair has no CharSections or CharacterFacialHairStyles entry for the race and gender. Rust copies the five request bytes straight into the character row. The CharSections table is loaded in the Rust DBC store (used by the bot factory) but is never consulted on create.
- C++: Entities/CharacterHandler.cpp:383-389 `if (!Player::ValidateAppearance(...)) { data << CHAR_CREATE_FAILED; ... }`; Entities/Player.cpp:714-745 ValidateAppearance.
- Rust: bin/vanilla-world/src/server.rs:4193-4320 create_character validates name, gender, faction, limits and race/class only, then passes request.skin, face, hair_style, hair_color and facial_hair unchecked to character::create (crates/character/src/lib.rs:382-415).
- Example: A crafted CMSG_CHAR_CREATE with skin=200 and face=200 for a Human. C++ answers CHAR_CREATE_FAILED (0x30); Rust creates the character with an appearance the client has no texture for, which is broken or invisible to everyone who sees it.
- Reachability: Packet-crafting clients only; the retail create UI always sends valid indices.
- Refutation attempt: Searched for ValidateAppearance, validate_appearance and char_sections in bin and crates: the only appearance validation reference is a doc comment in crates/wire/src/messages/roster.rs:31; dbc char_sections is read only by the random bot factory. No BURNDOWN row.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): a283659b: ports Player::ValidateAppearance as Dbc::validate_appearance (loads CharacterFacialHairStyles.dbc; skips NPC-only sections; Tauren/female facial-hair exclusion), checked after the race/class row -> CHAR_CREATE_FAILED. Adds push_char_section / push_facial_hair_style seams. Red shown by mutation. Test: dbc tests::an_appearance_must_name_real_sections (+ ignored real-DBC tests::the_default_appearance_is_valid_for_every_playable_race, run green with MANGOS_DATA_DIR).

## F21: [Corpse reclaim] Reclaiming a corpse in a battleground restores 50% instead of 100% [severity: minor]
- Lead id: `death-06`
- Difference: HandleReclaimCorpseOpcode calls ResurrectPlayer(InBattleGround() ? 1.0f : 0.5f). reclaim_corpse always restores half health and half mana.
- C++: Entities/MiscHandler.cpp:631 `GetPlayer()->ResurrectPlayer(GetPlayer()->InBattleGround() ? 1.0f : 0.5f);`
- Rust: crates/world-core/src/world/resurrect_ops.rs:235-268 reclaim_corpse: `player.health = (player.max_health / 2).max(1); power = max_power / 2`, with no battleground branch.
- Example: A WSG player releases, runs back and reclaims their body: C++ gives full health and mana, the port gives 50%.
- Reachability: Any corpse reclaim in WSG, AB or AV. This is less common than the spirit-guide area res, but it is a normal action.
- Refutation attempt: Read reclaim_corpse in full and grepped for current_bg_type / map_is_battleground uses in resurrect_ops.rs: only repop uses them. Not in BURNDOWN (bg rows cover spirit-guide pet restore F179 only).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 7373ffd9: reclaim_corpse restores 100% health/mana inside a battleground map (InBattleGround ? 1.0 : 0.5). Test: world-core world::lifecycle_tests::a_battleground_corpse_reclaim_restores_everything.

## F22: [KillPlayer field writes] The release-timer byte (PLAYER_FIELD_BYTES flag 0x08) is set on every death, including deaths in instances [severity: minor]
- Lead id: `death-07`
- Difference: KillPlayer applies PLAYER_FIELD_BYTE_RELEASE_TIMER only when the map is not instanceable: ApplyModByteFlag(…, !Instanceable()). In instances the flag is cleared because the server never auto-releases there. The port always writes 0x08.
- C++: Entities/Player.cpp:4425 `ApplyModByteFlag(PLAYER_FIELD_BYTES, 0, PLAYER_FIELD_BYTE_RELEASE_TIMER, !sMapStore.LookupEntry(GetMapId())->Instanceable());`
- Rust: crates/world-core/src/world.rs:56262-56274 kill_player: player_field_bytes_update(player, PLAYER_FIELD_BYTE_RELEASE_TIMER, 0, …) runs unconditionally. Its own 6-minute death timer (:56320) is correctly gated on !map_is_instanceable().
- Example: A player dies in Stratholme. The client is told a release countdown is running, but the server never fires it.
- Reachability: Every death in a dungeon, raid or battleground.
- Refutation attempt: Read kill_player's field write and player_field_bytes_update (update/misc_updates.rs:181), which packs the flags byte verbatim. No later instance-gated rewrite found. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): e7ec3f9c: PLAYER_FIELD_BYTE_RELEASE_TIMER only off an instanceable map; kill_player and the dead-arrival re-offer republish through player_field_flags (keeps track-stealthed bit); self create block gated the same way. Test: world-core world::lifecycle_tests::the_release_timer_runs_only_for_an_outdoor_death.

## F23: [Mirror timers / fatigue] A ghost that exhausts the fatigue timer in deep water is not sent to its graveyard [severity: minor]
- Lead id: `death-08`
- Difference: OnMirrorTimerExpirationPulse(FATIGUE) calls RepopAtGraveyard() for a ghost. The port keeps the fatigue timer running for ghosts but explicitly ignores the pulse.
- C++: Entities/Player.cpp:1306-1311 `else if (HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_GHOST)) RepopAtGraveyard();`
- Rust: crates/world-core/src/world.rs:87377-87395 update_mirror_timers: `TimerType::Fatigue if ctx.alive` deals damage; the `_ => {}` arm says 'the graveyard teleport is not modelled, so the timer simply keeps pulsing harmlessly'.
- Example: A ghost swims out into deep ocean: in C++ it is returned to the graveyard after 60 s; in the port it can swim on indefinitely.
- Reachability: A ghost entering high-sea water. Uncommon.
- Refutation attempt: The BURNDOWN row combat__Unit_DealDamage#F2 notes this as a 'residual … not worth its own dispatch', but there is no OPEN row for it, and project policy says unported means port it. Not in the divergence docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 8df860fd: a ghost's fatigue pulse sends MapCommand::RepopAtGraveyard. Test: world-core world::lifecycle_tests::a_ghost_exhausted_in_deep_water_returns_to_its_graveyard.

## F24: [Mirror timers / feign death] The feign-death mirror timer is unported: no countdown bar, and no instakill when Feign Death runs out [severity: minor]
- Lead id: `death-09`
- Difference: While the player is feigning death, UpdateMirrorTimers starts the FEIGNDEATH timer from the feign aura's duration, sends it to the client as mirror timer type 2, and on expiry deals an INSTAKILL ('Vanilla: kill player on feigning death for too long'). The port's FeignDeath timer never activates, although the Feign Death aura itself is now implemented.
- C++: Entities/Player.cpp:1213-1240 (GetMirrorTimerBuff → Start(duration,max,spellId)), :1251 activation IsFeigningDeath(), :1322-1325 expiry → DealDamage(this,this,GetHealth(),INSTAKILL).
- Rust: crates/world-core/src/environment.rs:452-453 `TimerType::FeignDeath => false` ('Feign death is not modelled'). update_mirror_timers has no FeignDeath arm.
- Example: A hunter who stays in Feign Death 5384 for its full 6 minutes: the client never shows the countdown bar, and the port lets the aura simply expire instead of killing.
- Reachability: Every Feign Death cast (missing bar). The kill needs the full duration, which is rare.
- Refutation attempt: Checked the BURNDOWN row auras__SpellAuras_charm_possess_fear#F2 (Feign Death aura FIXED). It does not cover the mirror timer. environment.rs lists it under its module-doc 'documented gaps' only.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 8df860fd: FEIGNDEATH mirror timer is buff-driven (MirrorTimerBuff from the longest AURA_FEIGN_DEATH holder; Start(current,max,spellId), SetRemaining each tick, stop when not feigning), expiry is an instakill. World-level test was red before wiring. Test: world-core world::lifecycle_tests::feigning_death_too_long_kills + environment::tests::the_feign_death_bar_follows_the_aura_and_pulses_before_it_runs_out.

## F25: [SpawnCorpseBones] Accepted res, self-res and GM revive delete a released corpse instead of turning it into bones; a spirit-healer res leaves a cross-map corpse row behind [severity: minor]
- Lead id: `death-10`
- Difference: Every ResurrectPlayer caller follows up with SpawnCorpseBones → ConvertCorpseForPlayer, which leaves bones for an hour when Death.Bones.* is on (default true) and removes the corpse globally. resurrect_response, self_resurrect and revive_player instead remove the corpse outright, with no bones. spirit_resurrect only converts a corpse that is on the local map, so a dungeon corpse's persisted row survives until the stale sweep or a later re-entry.
- C++: Entities/Player.cpp:18941 ResurrectUsingRequestDataFinish → SpawnCorpseBones; SpellEffects.cpp:4966 EffectSelfResurrect → SpawnCorpseBones; NPCHandler.cpp:430 SendSpiritResurrect → SpawnCorpseBones; ObjectAccessor::ConvertCorpseForPlayer is global.
- Rust: resurrect_ops.rs:720-729 resurrect_response: corpses.remove + delete_persisted_corpse. :805-811 self_resurrect: the same. world.rs:71688-71696 revive_player: the same. resurrect_ops.rs:509-515 spirit_resurrect → convert_corpse_to_bones (world.rs:56670), which returns before delete_persisted_corpse when there is no local corpse.
- Example: A player releases, then accepts a priest's res. In C++ the bones stay where the body lay; in the port the body vanishes with no bones.
- Reachability: Res accepted after release (common outdoors); spirit-healer res of a dungeon death.
- Refutation attempt: Compared with reclaim_corpse and revive_ghost_on_dungeon_enter, which do call convert_corpse_to_bones or delete the row. Checked the config defaults bones_world and bones_battleground (true, config.rs:1000-1001). The map-enter cleanup at world.rs:88517 handles the cross-map row only if the player re-enters that instance.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): b149577a: MapState::spawn_corpse_bones used by resurrect_response, self_resurrect, revive_player (GM .revive/bot) and spirit_resurrect: local body -> bones; body on another map -> row deleted + new WorldCommand::ConvertCorpseForPlayer fans convert_stale_corpse_to_bones to every loaded copy of that map. Test: world-core world::lifecycle_tests::a_released_body_turns_to_bones_however_its_owner_returns + a_body_on_another_map_is_converted_there.

## F26: [Corpse reclaim] The corpse reclaim range is a 2D 39 yd check, not upstream's 3D 39 yd plus combat reach [severity: minor]
- Lead id: `death-11`
- Difference: HandleReclaimCorpseOpcode uses corpse->IsWithinDistInMap(player, CORPSE_RECLAIM_RADIUS=39, is3D=true), and _IsWithinDist adds both objects' combat reach (player 1.5). reclaim_corpse compares horizontal_distance against 39.0, ignoring height and reach.
- C++: Entities/MiscHandler.cpp:627 `corpse->IsWithinDistInMap(GetPlayer(), CORPSE_RECLAIM_RADIUS, true)`; Corpse.h:36 `#define CORPSE_RECLAIM_RADIUS 39`; Object.cpp:1361-1367 _IsWithinDist adds GetCombatReach() of both.
- Rust: crates/world-core/src/world/resurrect_ops.rs:238 `const RECLAIM_RADIUS: f32 = 39.0;` and :261 `horizontal_distance(&player.position, &corpse_at) > RECLAIM_RADIUS`.
- Example: A ghost standing on a ledge 60 yd directly above its corpse can reclaim in the port. C++ refuses it (3D distance 60 > 40.5).
- Reachability: Corpses on multi-level terrain (cliffs, Thousand Needles, towers).
- Refutation attempt: Read reclaim_corpse and the C++ _IsWithinDist. Not in BURNDOWN. The death__Player_Corpse rows cover delay and auto-release only.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 7373ffd9: reclaim radius is 3D distance < 39 + player combat reach (corpse reach 0), per _IsWithinDist. Test: world-core world::lifecycle_tests::the_corpse_reclaim_radius_is_three_dimensional_and_reach_padded.

## F27: [GiveLevel power refill] Rogues are not refilled to full energy on a level-up [severity: minor]
- Lead id: `level-05`
- Difference: C++ GiveLevel sets POWER_ENERGY to its maximum (and clamps rage). Rust apply_level_up refills power only when power_kind(class) == Mana, so a rogue keeps its current energy through the ding. C++ also refills health only if IsAlive(); Rust refills it unconditionally, which matters only if the player dies between the award and the async apply.
- C++: Entities/Player.cpp Player::GiveLevel :2756-2760: if (IsAlive()) SetHealth(GetMaxHealth()); SetPower(POWER_MANA, ...); SetPower(POWER_ENERGY, GetMaxPower(POWER_ENERGY)); if (GetPower(POWER_RAGE) > GetMaxPower(POWER_RAGE)) SetPower(POWER_RAGE, ...);
- Rust: world.rs apply_level_up: `player.health = player.max_health; if power_kind(player.class) == PowerKind::Mana { player.max_power = ...; player.power = player.max_power; }`; the energy pool is untouched.
- Example: A rogue at 15/100 energy kills a mob and dings. C++ gives 100/100; Rust leaves 15/100.
- Reachability: Every rogue level-up that happens with less than full energy, which is typical when the ding comes from a kill.
- Refutation attempt: I read apply_level_up in full. recompute_max_vitals only clamps energy down. No other refill site exists on the level-up path.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 026bc934: energy refill was already present at HEAD (refill_vitals_after_level_up, 0e093f8f) and is now pinned; the residual divergence fixed: apply_level_up no longer sets health=max for a dead earner (GiveLevel's IsAlive guard). Red was on the health assertion. Test: world-core world::lifecycle_tests::a_ding_refills_energy_and_leaves_the_dead_dead.

## F28: [SendLogXPGain group rate] SMSG_LOG_XPGAIN always carries group rate 1.0, so the client never shows the group bonus [severity: minor]
- Lead id: `level-06`
- Difference: In a group kill, C++ passes the xp_in_group_rate value (1.166, 1.3, 1.4 or less than 1 for large raids) into GiveXP, and it is written as the float in SMSG_LOG_XPGAIN. Rust's apply_xp hard-codes 1.0. The comment there admits that the per-group bonus is not threaded through.
- C++: Groups/Group.cpp RewardGroupAtKill_helper :1509: pGroupGuy->GiveXP((uint32)std::round(itr_xp), creatureVictim, group_rate); Player.cpp SendLogXPGain :2662: data << float(groupRate);
- Rust: world.rs apply_xp ~59202: update::log_xp_gain(source.unwrap_or_default(), total, xp, source.is_some(), 1.0). award_group_kill_xp computes group_rate (group_state.rs:1211 group_xp_rate) but grant_xp has no parameter for it.
- Example: In a 3-player party kill, C++ sends float 1.166 and the client's combat log adds its group-bonus text. Rust sends 1.0, so no group-bonus line appears.
- Reachability: Every group kill that grants XP with 3 or more members in range.
- Refutation attempt: I read grant_xp, apply_xp, award_group_kill_xp and the log_xp_gain wrapper (update/combat_wire.rs:441). The XP amounts themselves match C++. Only the logged float differs. No register or BURNDOWN entry exists (grep for group rate, groupRate and LOG_XPGAIN found nothing).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 1e124eba: kill source is KillXp{victim, group_rate} through grant_xp/apply_xp/PendingReward::Xp; group kills log the xp_in_group_rate float in SMSG_LOG_XPGAIN. Test: world-core world::lifecycle_tests::a_group_kill_logs_the_group_rate.

## F29: [WorldSession::HandlePlayerLogin (guild MOTD)] The guild message of the day is not sent at login [severity: minor]
- Lead id: `login-02`
- Difference: C++ sends SMSG_GUILD_EVENT {GE_MOTD, 1, motd} to the player while logging in whenever they belong to an existing guild; this is the 'Guild Message of the Day' chat line. Rust broadcasts GE_SIGNED_ON at login but never sends GE_MOTD. GE_MOTD is sent only when an officer changes the MOTD.
- C++: Entities/CharacterHandler.cpp HandlePlayerLogin (:770-785): `data.Initialize(SMSG_GUILD_EVENT, ...); data << uint8(GE_MOTD); data << uint8(1); data << guild->GetMOTD(); SendPacket(data);` then `guild->BroadcastEvent(GE_SIGNED_ON, ...)`.
- Rust: crates/world-core/src/world.rs:16178-16204 (the login tail) sends only GuildEvent::SIGNED_ON. The single GuildEvent::MOTD send is world/guild_state.rs:1674 (the set-MOTD handler). wire::server::guild::event has no other callers (searched crates and bin).
- Example: A guild with MOTD 'Raid at 8' and a member logs in. C++ prints 'Guild Message of the Day: Raid at 8' in chat; Rust prints nothing.
- Reachability: Every login by a guild member. Local DB: 373 guild_member rows.
- Refutation attempt: Searched crates/world-core/src and bin for MOTD, GE_MOTD, GuildMotd and guild::event(: the only hits are the set-MOTD broadcast, the playerbot guild_motd read and a test. Not in BURNDOWN (searched motd).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): acda1126 (+2a2c5d79 gating): guild_state::announce_sign_on sends GE_MOTD (one string, no guid) to the member then broadcasts GE_SIGNED_ON; both now only on a fresh login (a worldport re-ran them). Test: world-core world::guild_state::tests::a_member_logging_in_is_shown_the_guild_motd.

## F30: [WorldSession::HandlePlayerLogin (ShutdownMsg)] A player logging in during a timed shutdown is not told the remaining time [severity: minor]
- Lead id: `login-03`
- Difference: C++ calls sWorld.ShutdownMsg(true, player) at login when a shutdown is pending, so the new player gets the countdown notice at once. In Rust the countdown is an isolated task that broadcasts only on its cadence, and the login path never consults it. A player who logs in mid-countdown waits until the next cadence step, which can be up to 5 minutes away (or 1 hour or 12 hours on long countdowns).
- C++: Entities/CharacterHandler.cpp HandlePlayerLogin: `if (sWorld.IsShutdowning()) sWorld.ShutdownMsg(true, pCurrChar);`
- Rust: crates/world-core/src/shutdown.rs run_countdown and broadcast_notice (:237-340) are the only notice senders. The ShutdownProgress watch is read only by bin/vanilla-world/src/admin.rs. Neither the world.rs Login arm (:15439+) nor server.rs enter_world reads it.
- Example: `.server shutdown 1800` was issued, and 25 minutes remain when a player logs in. C++ immediately shows 'Server shutdown in 25 minutes'; Rust shows nothing until the next 5-minute mark.
- Reachability: Every login during a timed shutdown or restart countdown.
- Refutation attempt: Searched world.rs, server.rs and bin for ShutdownProgress, remaining_secs and is_shutting_down: they are used only in shutdown.rs and admin.rs. No BURNDOWN row mentions shutdown.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 2a2c5d79: run_countdown publishes a ShutdownSchedule to the registry (WorldCommand::SetShutdownSchedule, cleared on cancel); a fresh login gets SMSG_SERVER_MESSAGE with the remaining time (none in idle mode). ServerMessage::packet shared with the broadcast. Red shown by mutation. Test: world-core world::lifecycle_tests::a_login_mid_countdown_is_told_the_time_left.

## F31: [Player::_SaveAuras (IsSaveToDbAura)] Party area auras received from another caster are saved and restored as permanent auras [severity: minor]
- Lead id: `save-02`
- Difference: C++ skips an area-aura effect whose holder caster is not the target (Aura::IsSaveToDbAura), and also skips persistent area auras. A paladin's Devotion Aura or a hunter's Trueshot Aura on a groupmate is therefore never saved. Rust gates only on is_save_to_db_holder (passive, channeled, single-target, LEAVE_WORLD, Echoes). The APPLY_AREA_AURA_PARTY arm applies the aura to each member through apply_spell_auras with caster set to the paladin, so the member's copy is saved with remaining -1. On relog or far teleport it comes back as a permanent foreign aura that nothing re-validates.
- C++: Spells/SpellAuras.cpp:666 Aura::IsSaveToDbAura `if (IsAreaAura() && GetHolder()->GetCasterGuid() != GetTarget()->GetObjectGuid()) return false; if (IsPersistent()) return false;`. Player.cpp _SaveAuras :15891-15902 then skips a holder whose effIndexMask is 0.
- Rust: crates/world-core/src/world/aura_state.rs:347-360 is_save_to_db_holder has no area-aura or foreign-caster test; :891-912 saves every holder that passes. world.rs:33948-34050 (APPLY_AREA_AURA_PARTY) calls aura_state::apply_spell_auras(self, caster, unit, ...) for each groupmate.
- Example: A party member stands in a paladin's Devotion Aura, then logs out and back in. The paladin is gone and the group has disbanded, but the member still has Devotion Aura (caster = that paladin) with no expiry. C++ would drop it, and the paladin's AreaAura would re-apply it only if they were still in range.
- Reachability: Any groupmate inside a paladin aura, Trueshot Aura or Leader of the Pack who relogs or crosses maps. Local DB: character 13 (Theryn) holds Devotion Aura 10290 from caster 1823, who no longer exists, with remaining_ms -1.
- Refutation attempt: Read is_save_to_db_holder and its only call site (aura_state.rs:891). Read the area-aura party arm (world.rs:33948-34050): recipients go through apply_spell_auras, so the save runs. Queried character_aura joined to spell_template effect 35/119 and found one row from a foreign caster. Related to OPEN DEEP_W2_partial#F36 (area auras are never re-collected), but that row is about live upkeep, not persistence, so this is not a duplicate.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 7b8b4992: is_save_to_db_aura skips area-aura effects (35/119/128/129) from a foreign caster and persistent (27) effects; holder saved only if an aura slot survives. DB check: no shipped spell mixes area/persistent with plain APPLY_AURA, so holder-level == upstream per-effect mask. Test: world-core world::aura_state::tests::only_the_casters_own_area_aura_is_saved.

## F32: [WorldSession::HandleZoneUpdateOpcode] CMSG_ZONEUPDATE's zone id is trusted without checking the terrain [severity: minor]
- Lead id: `travel-06`
- Difference: Upstream only records the client's zone (SetDelayedZoneUpdate), then at the next relocation recomputes the zone from the terrain. If they differ it logs 'Client sent invalid zoneId' and uses the terrain zone. The port applies the client's zone id directly through zone_update, which drives capital-city rest (PLAYER_FLAGS_RESTING, which also allows instant logout and rest XP), enforced-PvP flagging, weather, outdoor-PvP enter/leave, zone-limited item removal and zone auras.
- C++: Entities/MiscHandler.cpp:341-355 `GetPlayer()->SetDelayedZoneUpdate(true, newZone);`. Entities/Player.cpp:6054-6065 `if (m_needsZoneUpdate) { GetZoneAndAreaId(newzone, newarea); if (newzone != m_newZone) { sLog.outError("Delayed Zone Update: Client sent invalid zoneId..."); m_newZone = newzone; } UpdateZone(m_newZone, newarea); }`
- Rust: bin/vanilla-world/src/server.rs:3235 `ClientPacket::ZoneUpdate { zone } => map.zone_update(...)` -> world.rs:22821 `task.zone_update(player, zone)` -> world.rs:72325 `fn zone_update` stores `player.position.zone = zone`, calls update_capital_rest(zone) and sets in_pvp_enforced_area from `area_team(zone)`. No terrain check.
- Example: A modified client standing in Stranglethorn sends CMSG_ZONEUPDATE 1519 (Stormwind City). update_capital_rest sets the resting flag, so logout becomes instant and rest XP accrues mid-wilderness. A Horde player in Stormwind sending a neutral zone id clears in_pvp_enforced_area.
- Reachability: Only with a crafted packet. Honest clients send the correct zone. Bots send none.
- Refutation attempt: I checked whether zone_update re-derives the zone: it does not. Only teleport_player derives it from area_at (world.rs:57275-57289). tick_area_updates re-derives only the area, and explicitly leaves the zone opcode-driven (world.rs:72431-72437). Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): ae4242df: CMSG_ZONEUPDATE goes through client_zone_update: terrain zone overrules a contradicting client zone (logged as upstream's 'Client sent invalid zoneId'); client value only where terrain names none. Red shown by mutation. Test: world-core world::lifecycle_tests::a_client_zone_the_terrain_contradicts_is_overruled.

## F33: [HandleAreaTriggerOpcode (battleground triggers)] Battleground area triggers, including the WSG capture, run before the trigger range check [severity: minor]
- Lead id: `travel-07`
- Difference: Upstream's order is: taxi check, DBC lookup, then IsPointInAreaTriggerZone(delta 5) before anything else, and only then the battleground HandleAreaTrigger. The port runs the battleground handling (WSG capture 3646/3647, the faction exit portals) before point_in_area_trigger. A flag carrier can therefore score by sending the capture trigger id from anywhere on the map. try_capture checks only that they carry the enemy flag and their own flag is home.
- C++: Entities/MiscHandler.cpp:685-690 range check `if (!IsPointInAreaTriggerZone(atEntry, ..., delta)) return;` comes before :720-723 `if (BattleGround* bg = player->GetBattleGround()) if (bg->HandleAreaTrigger(player, Trigger_ID)) return;`
- Rust: crates/world-core/src/world.rs:73976 area_trigger: the `bg_handled = self.with_battleground(...)` block (:73995-74029, AT_WSG_CAPTURE_* -> wsg.try_capture) returns before the `point_in_area_trigger(... DELTA)` call at :74036. world/battlegrounds.rs:781 try_capture and bg_wsg.rs:221 have no position test.
- Example: A Horde player picks up the Alliance flag at Silverwing Hold, then sends CMSG_AREATRIGGER 3647 from where they stand. The port scores the capture. Upstream drops the packet as 'too far'.
- Reachability: Crafted packet only. An honest client sends the trigger only inside the volume.
- Refutation attempt: I read world/battlegrounds.rs:781-798 and bg_wsg.rs:221-252: no distance or position check. The C++ BattleGroundWS::HandleAreaTrigger has none either, because it relies on the handler's earlier range gate. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 504baa46: area_trigger does DBC lookup + range gate (delta 5) first, then quest/scripts/tavern (tavern now returns, as upstream), then the BG HandleAreaTrigger. Adds Dbc::push_area_trigger seam. Test: world-core world::lifecycle_tests::a_battleground_trigger_sent_from_afar_is_ignored.

## F34: [Player::CheckAreaExploreAndOutdoor (tavern rest end)] Tavern rest ends on a 5 yd padded sphere and ignores the outdoor gate [severity: minor]
- Lead id: `travel-09`
- Difference: Upstream ends tavern rest only when the player is OUTDOORS and outside the inn trigger, using IsPointInAreaTriggerZone with no slack (delta 0). The port clears rest on any movement re-check where the player is outside the trigger plus 5 yd, indoors or not. So rest lasts 5 yd past the trigger outside the inn, and ends inside the inn building wherever the room extends beyond the trigger volume.
- C++: Entities/Player.cpp:6159-6168 `if (isOutdoor) { if (HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_RESTING) && GetRestType() == REST_TYPE_IN_TAVERN) { ... if (!at || !IsPointInAreaTriggerZone(at, GetMapId(), GetPositionX(), GetPositionY(), GetPositionZ())) SetRestType(REST_TYPE_NO); } }`. Server/DBCStores.h:65 default `delta = 0.0f`.
- Rust: crates/world-core/src/world.rs:89088-89104 `if tavern_trigger != 0 && self.sim.dbc.point_in_area_trigger(tavern_trigger, ..., 5.0) == Some(false) { self.clear_resting(guid); }`. No indoor test.
- Example: Goldshire inn trigger 562 has a 30 yd radius. A player walking out of the inn stays rested until 35 yd from its centre (upstream: 30 yd). A player in a part of an inn building outside its sphere loses rest in the port but keeps it upstream, because they are still indoors.
- Reachability: Every player leaving or moving around a tavern. AreaTrigger.dbc radii run from 5 yd (trigger 178) to 36 yd.
- Refutation attempt: I read the only clear site (world.rs:89088). area_trigger re-entry (world.rs:74088) sets rest again only on a client trigger packet. I found no indoor check near the clear site. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 40dace20: check_tavern_rest_end: only alive, not taxi, OUTDOORS (nav is_indoors); trigger tested with delta 0, missing trigger also ends rest. Test: world-core world::lifecycle_tests::tavern_rest_ends_outdoors_at_the_trigger_edge.

## F35: [Player::OnTaxiFlightEnd] Landing parks the rider at the last path waypoint instead of teleporting to the destination node [severity: minor]
- Lead id: `travel-10`
- Difference: At the final route's end upstream calls TeleportTo(map, destination->x, destination->y, destination->z) (the TaxiNodes position), which moves the server position and sends the client a teleport. The port leaves the authoritative position at the last TaxiPathNode waypoint and sends no teleport.
- C++: Entities/Player.cpp:17270-17274 `if (const TaxiNodesEntry* destination = sTaxiNodesStore.LookupEntry(path->to)) TeleportTo(GetMap()->GetId(), destination->x, destination->y, destination->z, GetOrientation());`
- Rust: crates/world-core/src/world.rs tick_taxi_flights (:57010-57060) parks at `flight.waypoint()`, then land_taxi (:57101) clears flight state and dismounts. Neither calls teleport_player or moves to taxi_node_position(route.to).
- Example: From the 1.12 DBCs: across 286 paths, the last path node is a median 3.4 yd from the destination TaxiNodes position. 61 paths exceed 5 yd and 24 exceed 10 yd. On those the port's landing spot is off by that distance, and there is no snap packet.
- Reachability: Every completed taxi flight.
- Refutation attempt: I checked land_taxi and launch_taxi_spline for a node-position move: none. taxi_node_position is used only at activation, resume and the orphan park. Not in BURNDOWN (taxi__Taxi F1/F2 only).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 5d337d29: tick_taxi_flights resolves the ride's final node and teleport_player()s onto the TaxiNodes position before land_taxi. Test: world-core world::lifecycle_tests::a_landing_rider_is_put_on_the_destination_node.

## F36: [Unit::SendTeleportPacket (observer side)] A same-map teleport sends observers destroy plus create instead of MSG_MOVE_TELEPORT, which drops their target on the mover [severity: minor]
- Lead id: `travel-11`
- Difference: Upstream tells observers about a near teleport with one MSG_MOVE_TELEPORT (packed guid + MovementInfo) via SendMessageToSetExcept. The port destroys the mover for everyone near the old spot and re-creates it for everyone near the new one. The FIXED note for entities__Player_teleport#F3 calls this 'the same observable relocation', but it is not the same: an object destroy clears an observer's target and focus on that player, and in-range observers get a full re-create.
- C++: Entities/Unit.cpp:10661-10664 `WorldPacket moveUpdateTeleport(MSG_MOVE_TELEPORT, 38); moveUpdateTeleport << GetPackGUID(); teleportMovementInfo.Write(moveUpdateTeleport); SendMessageToSetExcept(moveUpdateTeleport, player);`
- Rust: crates/world-core/src/world.rs:57323-57340 `for observer in self.players_near_pos(&old) { ... self.send_destroy(observer, player_guid); }` then `build_create` for players_near. `rg MSG_MOVE_TELEPORT` finds only the opcode name table (wire/src/messages/opcode_names.rs:223).
- Example: A healer targets a tank who sits on a bench 2 yd away (sit_on_chair -> teleport_player). The healer is near both spots, receives SMSG_DESTROY_OBJECT and then a create, and loses the target. Upstream only animates the hop.
- Reachability: Every same-map teleport seen by another player: chairs, same-continent hearths, GM moves, boss teleports.
- Refutation attempt: I read the BURNDOWN row entities__Player_teleport#F3 (FIXED as an intentional idiom change). Its premise of an 'identical observable' does not hold for target state. No ADR or register entry records it.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.

# Coverage

- find:death: 11 checked-faithful items, 11 not covered (raw JSON)
- find:level: 12 checked-faithful items, 9 not covered (raw JSON)
- find:login: 13 checked-faithful items, 11 not covered (raw JSON)
- find:travel: 16 checked-faithful items, 11 not covered (raw JSON)
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b2-lifecycle @0ea84e7c, merged to main): 7e073d02: observers of the old spot get MSG_MOVE_TELEPORT (packed guid + relocated MovementInfo, new wire builder teleport_observed + opcode 0x0C5) instead of destroy+create; visibility refresh handles range changes. Red shown by mutation. Supersedes the BURNDOWN 'identical observable' note on entities__Player_teleport#F3. Test: world-core world::lifecycle_tests::an_onlooker_sees_a_near_teleport_as_a_hop.
