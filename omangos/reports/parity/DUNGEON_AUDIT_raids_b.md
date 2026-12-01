---
area: Zul'Gurub (map 309) + Ruins of Ahn'Qiraj (map 509)
slice: raid mechanics per HANDOFF_dungeon_mechanics_audit.md (7 categories, 6 root-cause patterns)
cpp_root: ../mangos-classic
baseline: UPSTREAM_SYNC.md ledger (ZG/AQ20 content = ported)
status: PARTIAL (RB-1/RB-2/RB-3/RB-5/RB-6/RB-7 fixed 2026-07-02; RB-8/RB-9/RB-10 verified against the oracle and resolved 2026-08-03; RB-4 resolved 2026-08-04 — the `!script_consumed` gate was removed and upstream's 3 s `GO_FLAG_IN_USE` lockout ported in its place)
checked: 2026-07-02
---

# Summary

Both raid instances are structurally well-ported (all 8 ZG boss scripts + instance, all 6 AQ20
boss surfaces + wave event + instance, correct encounter slots, persistence with the upstream
IN_PROGRESS->NOT_STARTED clamp). The divergences cluster in one root cause the fleet has hit
before: **upstream C++ SpellScripts / hardcoded SpellEffects.cpp cases that were never ported**,
leaving data-driven casts inert (Jin'do's Shade, Moam's Mana Fiends, Kurinnaxx's Sand Trap,
Hazza'rah's triple illusion, trash Wyvern Sting), plus two instance-lifecycle gaps (Gong of
Bethekk re-ring, Andorov re-spawn on player enter) and two content collapses that dropped real
combat math (Ossirian weakness debuff, Buru phase-2 egg hatch).
**10 CONFIRMED** (5 broken-visible / 5 broken-subtle), **6 flagged**. The Edge of Madness chain
(brazier + rotation + summons) and the Gahz'ranka lure chain — both called out as P3/P1 risks in
the dispatch — verified FAITHFUL end-to-end against DB + DBC + engine code.

# Findings (CONFIRMED-DIVERGENCE)

## RB-1: Jin'do the Hexxer — no Shade of Jin'do is ever summoned [broken-visible]
- Raid: Zul'Gurub. Category: 4 (boss encounter). Pattern: new (unported SpellScript pair).
- C++: `.../eastern_kingdoms/zulgurub/zulgurubScripts.cpp:160-176` — `DelusionsOfJindo` (bound to
  24306 in `sql/scriptdev2/spell.sql:99`): OnHit the caster casts 24308; `SummonShadeOfJindo`
  (bound to 24308, spell.sql:100): the summoned Shade casts 24307 + 23878 + 24313. Spell.dbc:
  24306 = aura only, 24308 = effect 41 SUMMON_WILD misc 14986 — the shade summon exists ONLY in
  the script.
- Rust: MISSING. `rg "24_306|24_308|jindo" crates/content crates/world-core` — no hits outside
  playerbot encounter data. Jin'do himself is DB-driven (EventAI + spelllist 1138001, row 0 casts
  24306 "Delusions of Jindo on Random non tank") and works, but the curse lands with no follow-up.
- Difference: upstream every Delusions cast spawns a Shade of Jin'do (14986) that opens with the
  random-aggro million-threat 23878 (the Rust engine already registers `RandomAggro1000000` for
  23878, so it would work once the summon exists) and its passive 24307/24313. In the port the
  Delusions debuff applies and nothing else happens — the signature Jin'do mechanic is inert.
- Reachability: creature_template 11380 spelllist row position 0 (always in rotation); Shade
  14986 has EventAI rows 1498601/1498602 in vanilla DB ready to run.
- Fix: port the two SpellScripts into `zulgurub.rs` (a `SpellScript` on 24306's hit casting 24308,
  and an on-summon hook for 14986 casting 24307/23878/24313 — the 24307 spawn cast is already
  duplicated by EventAI row 1498601, keep one).
- Resolution: FIXED 2026-07-02. `DelusionsOfJindo` SpellScript
  (crates/content/src/eastern_kingdoms/zulgurub.rs:808) casts 24308 on the `on_cast` seam —
  upstream's `OnHit` ignores `missInfo` (Spell.cpp:1248/1290/1328 pass every landing outcome), so
  a *resisted* curse still summons the Shade; the port's `on_hit` fires only on real hits, and the
  once-per-cast `on_cast` matches upstream for this single-target spell. The Shade's opener casts
  (23878 million-threat random aggro — the engine's `RandomAggro1000000` already binds it — and
  24313 shade visual) ported as `ShadeOfJindoAi`, the summon's own entry-bound AI
  (zulgurub.rs:831; the wild-summon path has no `on_summon` seam — the Umi's Yeti precedent);
  24307 stays with EventAI row 1498601 per the keep-one note. Bindings: lib.rs spells 24_306
  (+comment) and creatures_by_entry 14_986. Registration test
  `delusions_of_jindo_shade_pipeline_is_bound` (zulgurub.rs tests).

## RB-2: Hazza'rah summons 1 Nightmare Illusion instead of 3 [broken-subtle]
- Raid: Zul'Gurub (Edge of Madness). Category: 4. Pattern: new (unported SpellScript).
- C++: `zulgurubScripts.cpp:146-158` `SummonNightmareIllusion` (bound to 24728, spell.sql:107) —
  on the summon effect the caster additionally casts 24681 + 24729. Spell.dbc: all three are
  effect 42 SUMMON_GUARDIAN misc 15163.
- Rust: MISSING (`rg 24_728` — no content hit). Hazza'rah runs spelllist 1508301 whose position 3
  casts 24728; the engine's generic effect-42 handler summons the one illusion the spell itself
  carries.
- Difference: 1 add per Sleep phase instead of 3. Concrete: engage Hazza'rah (15083) during game
  event 30; each Summon Illusion produces one 15163 instead of three.
- Reachability: game_event 30 window valid until 2030-12-31 (game_event_time), condition chain
  live (see verified list).
- Fix: register a spell script on 24728 that fans out 24681/24729 (mirror of `ThousandBlades`).
- Resolution: FIXED 2026-07-02. `SummonNightmareIllusion` SpellScript
  (crates/content/src/eastern_kingdoms/zulgurub.rs:787) — 24728's effect 1 is a script effect
  (Spell.dbc: effects [42, 77], the engine dispatches `on_effect` for it), and the script casts
  24681 + 24729 triggered from the caster, exactly the upstream `OnEffectExecute` at
  `EFFECT_INDEX_1`. 24728's own effect-42 guardian plus the two fan-out summons = three 15163
  per Sleep phase. Binding: lib.rs spells 24_728. Registration test
  `hazzarah_illusion_fanout_is_bound`.

## RB-3: Wyvern Sting (24335) end-of-sleep DoT never fires [broken-subtle]
- Raid: Zul'Gurub trash. Category: 4. Pattern: new (unported AuraScript).
- C++: `zulgurubScripts.cpp:178-186` `WyvernStingAura` (bound 24335, spell.sql:97): on
  AURA_REMOVE_BY_EXPIRE the caster casts 24336 (the damage DoT) on the target.
- Rust: MISSING for 24335. The identical mechanic IS ported for AQ40 Huhuran (26180 →
  `kalimdor::temple_of_ahnqiraj::WyvernSting`, lib.rs:900) — the ZG binding was skipped.
- Reachability: Hakkari Shadow Hunter 11339 EventAI row 1133903 casts 24335 (vanilla DB).
- Fix: register the existing WyvernSting-style aura script for 24335 → 24336 (one lib.rs line +
  a small struct or a generalisation of the Huhuran one; damage values differ — read 24336).
- Resolution: FIXED 2026-07-02. New `zulgurub::WyvernSting` AuraScript
  (crates/content/src/eastern_kingdoms/zulgurub.rs:850) — NOT a rebind of the Huhuran one: the
  C++ twins differ (Huhuran deals 500/3000 custom nature damage via 26233 with a dispel branch;
  the ZG script casts the real 24336 periodic-damage DoT, gated on `AURA_REMOVE_BY_EXPIRE`
  only). The port casts 24336 triggered from the aura's caster on the holder when
  `AuraRemoveMode::Expire`; dispel/death hand over nothing, per upstream. Binding: lib.rs auras
  24_335 (next to the 26_180 twin). Registration test `wyvern_sting_expiry_hands_over_the_dot`.

## RB-4: Gong of Bethekk stays in world and re-rings summon duplicate Arlokks [broken-visible]
- Raid: Zul'Gurub. Category: 2 (gongs). Pattern: 1-adjacent (goober lifecycle vs delayed script).
- C++: `GameObject.cpp:1598-1663` — goober `eventId` (9066) fires on every use *regardless* of
  the GOUse script's return, but upstream the used gong goes GO_JUST_DEACTIVATED and despawns
  (respawn 600s per gameobject.guid 3090272; instance FAIL force-respawns it), so a second ring
  while Arlokk is up is physically impossible for 10 minutes.
- Rust: `world.rs use_goober` (~72905): fires `data[2]` event 9066 unconditionally, and commit
  37b6bc62 deliberately keeps non-consumable goobers (gong data5=0) alive and "back to ready".
  `zulgurub.rs:1909 GongOfBethekk::on_use` returns `true` for IN_PROGRESS/DONE intending "do not
  re-summon" — but consumed only suppresses the goober spell + guid dbscript, NOT the data2 event.
- Difference: ring the gong; 10s later Arlokk (14515) spawns (dbscripts_on_event 9066, cmd 10).
  Ring it again immediately (it is still there and ready): a second Arlokk spawns. Ring it after
  she is DONE: she is re-summoned post-kill. Could not refute: I traced `gameobject_use` →
  `use_goober` — the `if event != 0 { start_dbscript(Event, ...) }` has no `script_consumed` gate.
- Reachability: the only summon path for Arlokk; every raid uses it.
- Fix: honour the intent of the on_use guard — either gate the goober event on
  `!script_consumed` (safe: upstream's unconditional order is only reachable because the GO
  despawns) or despawn the gong on use and rely on the existing FAIL `RespawnGameObject`.
  Audit the same combination for other GoUseScripts returning true on goobers with data2 != 0.
- Status 2026-08-03: ESCALATED, do not close. The described change IS in the tree — `use_goober` in `crates/world-core/src/world.rs` gates the goober event on `if event != 0 && !script_consumed`, and `GongOfBethekk` in `crates/content/src/eastern_kingdoms/zulgurub.rs` (bound at `crates/content/src/lib.rs` `180_526 =>`) returns `true` for ENCOUNTER_DONE|ENCOUNTER_IN_PROGRESS — but the upstream premise it rests on is FALSE, so the gate is a NEW divergence rather than a repair. (1) Upstream does NOT despawn the used gong: `GameObject::Update`'s GO_JUST_DEACTIVATED arm returns early at `if ((GetGoType() == GAMEOBJECT_TYPE_CHEST || GetGoType() == GAMEOBJECT_TYPE_GOOBER) && !GetGOInfo()->IsDespawnAtAction() && !m_forcedDespawn) return;` (GameObject.cpp:692-694, comment `// non-consumable chests and goobers should never despawn`), and `GameObjectInfo::IsDespawnAtAction()` is `goober.consumable != 0` (GameObject.h:377-385). Live DB 2026-08-03: `gameobject_template` 180526 has `data5 = 0`, i.e. non-consumable — so upstream keeps the gong in the world exactly as this port does, and the comment written into `use_goober` ("safe there only because a used gong goes GO_JUST_DEACTIVATED before it can be rung again") is factually wrong, as is the finding's "respawn 600s per gameobject.guid 3090272" claim. (2) Upstream's re-ring window is ~3 s, not 10 minutes: `data3 = 196608` / 0x10000 = 3 s autoclose, `GO_FLAG_IN_USE` blocks `CMSG_GAMEOBJ_USE` (SpellHandler.cpp:300) only until the GOOBER arm of `GameObject::Update` clears it (GameObject.cpp:570-577). (3) After that window upstream WOULD fire event 9066 a second time: `StartEvents_Event(GetMap(), info->goober.eventId, player, this)` sits ABOVE the `if (!scriptReturnValue)` gate inside the GOOBER arm (GameObject.cpp:1640-1660), so `GOUse_go_gong_of_bethekk` returning true (boss_arlokk.cpp:260-271) does not suppress it upstream. The duplicate Arlokk the finding describes is therefore UPSTREAM BEHAVIOUR, and the port now diverges from `GameObject::Use` for every goober whose GoUseScript consumes the use. Blast radius measured 2026-08-03 across the port's bound `GoUseScript` entries joined against type-10 templates with `data2 != 0`: exactly two — 148917 Gong of Tutenkash (whose `GongOfTutenkash::on_use` always returns `false`, so it is unaffected) and 180526 Gong of Bethekk. Needs a decision, not a resolution: either replicate upstream bug-for-bug (fire the event regardless of `script_consumed`) or record this as a sanctioned entry under "Intentional divergences" in `docs/porting/M4I_AUDIT.md`, which is the only place the corpus permits one — a self-declared "Intentional divergence" in a code comment is not that decision.

- Resolution (2026-08-04): **the gate is a real divergence and is removed; the throttle it was
  standing in for is ported instead.** Both premises its in-code comment rested on are false, and so
  is the finding's own title.
  **Premise 1 — "a used gong goes `GO_JUST_DEACTIVATED` before it can be rung again" — false.** For a
  non-consumable goober that state ends at `SetLootState(GO_READY)` and returns early
  (`GameObject.cpp`: "non-consumable chests and goobers should never despawn"), so the object is
  READY again immediately. It throttles nothing. The real and only throttle is `GO_FLAG_IN_USE`,
  held for `autoCloseTime / 0x10000` seconds — **measured, `data3 = 196608` on all three live
  candidates (148917 Gong, 179910 Lard's Picnic Basket, 180526 Gong of Bethekk), i.e. exactly 3
  seconds** — and refused by `WorldSession::HandleGameObjectUseOpcode` (`SpellHandler.cpp:300`).
  **Premise 2 — "this port keeps a non-consumable goober alive [where upstream does not]" — false.**
  Upstream keeps it too, by the same early return. The keep-alive was never a divergence, so there
  was nothing for the gate to be "paired with".
  **The finding's title is also wrong**: "the gong stays in world" is correct parity, not the defect.
  And `StartEvents_Event` sits ABOVE `if (!scriptReturnValue) … else return;` (`GameObject.cpp:1645`
  vs `:1660`), so **a duplicate Arlokk on a re-ring IS upstream behaviour** — upstream simply makes
  you wait 3 seconds for it.
  It does not meet the `M4I_AUDIT.md` bar either: that file has exactly two `###` entries (fire
  absorb, AI beat) and neither is this, and the bar is a *measured* unsafety or a *missing*
  prerequisite. The prerequisite was not missing — `door_resets`, `set_gameobject_flag`,
  `set_gameobject_state` and the `/0x10000` idiom all already existed. **Worse, the gate removed
  upstream's only recovery** when `TYPE_ARLOKK` is stuck at IN_PROGRESS with no later FAIL: it can
  brick the boss for a whole lockout.
  Landed: `goober_auto_close` + `due_goober_resets` beside their door twins (never `Option`, unlike a
  door's — the goober arm of `GameObject::Update` has no `GetAutoCloseTime() != 0` guard, so a
  `data3`-0 goober is free on the next tick rather than latched); a `goober_resets` queue drained in
  the world tick; `use_goober` arms `GO_FLAG_IN_USE` + `GO_STATE_ACTIVE` (extraflags 2, so not
  CUSTOM_ANIM_ON_USE — the `SetGoState` arm is the right one) and no longer vetoes the event; and
  `gameobject_use` splits into a gated client entry plus `gameobject_use_unchecked` for the
  `OPEN_LOCK` route, which upstream reaches through `Spell::SendLoot` without passing the handler.
  Blast radius, measured over the 89 entries the port binds a go-use script to: **3 candidates, 1
  observable** — only `GongOfBethekk::on_use` ever returns `true`, and event 3130 has no script rows.
  `GongOfBethekk::on_use` itself is unchanged; it still returns `true` for
  `ENCOUNTER_DONE|IN_PROGRESS`, matching `boss_arlokk.cpp:263-264`, which suppresses the goober spell
  and the two GAMEOBJECT dbscripts — exactly what `scriptReturnValue` governs.
  Pinned by `a_goobers_lockout_is_its_only_throttle_and_is_never_absent`, which asserts the 3-second
  window refuses a re-ring at 2 s and permits it at 3 s, and contrasts a goober's zero with a door's.
  Mutation-checked: giving the goober a door's latch-on-zero semantics fails it. Workspace 4,139
  passing.
  **NOT LIVE-VERIFIED**: the observable is that ringing the gong twice inside 3 seconds does nothing
  the second time, and that ringing it again after 3 seconds does summon a second Arlokk.

## RB-5: Kurinnaxx Sand Traps never appear or detonate [broken-visible]
- Raid: AQ20. Category: 7 (traps). Pattern: new (hardcoded server-side spell + GO-summon AI hook).
- C++: `SpellEffects.cpp:3995-3998` — script effect of 26524 makes the *target* cast 25648
  (effect 76 SUMMON_OBJECT_WILD misc GO 180647, caster credited to Kurinnaxx); then
  `boss_kurinnaxx.cpp:68-82` `JustSummoned(GameObject*)` arms a 4s timer and calls `trap->Use()`
  — necessary because GO 180647 is a type-6 trap with radius 0 (data2=0, spell data3=25656): it
  only fires on explicit Use.
- Rust: `ruins_of_ahnqiraj.rs:99-108` casts 26524 on the tank; module doc line 8 admits the
  forced trigger is deferred — but the gap is total: `rg 26524|25648|25656` finds no engine
  handler for 26524's script effect, so not even the trap GO is summoned. The whole ability is a
  no-op cast.
- Reachability: first boss of AQ20, cast every 10-15s.
- Fix: two pieces — (a) the 26524→25648 chain (a content SpellScript on 26524 summoning GO
  180647 at the target is the cheapest faithful shape), (b) a delayed forced trap fire (cast
  25656 at the trap position 4s later; if `CreatureScript` cannot hear GO summons, fold the 4s
  delay + 25656 AoE into the same spell script).
- Resolution: FIXED 2026-07-02 — the "may be blocked" engine half was NOT blocked; existing
  hooks express the whole chain. (a) `SandTrap` SpellScript
  (crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:144): 26524's script effect makes the struck
  target cast 25648 on themselves (upstream SpellEffects.cpp:3995 literally; the engine's generic
  effect-76 handler drops GO 180647 at the target, and 26524's own targeting — enemy-AoE capped
  at `maxaffectedtargets=1` — already picks the one random raider). (b) `GoSandTrap`
  GameObjectScript (ruins_of_ahnqiraj.rs:161): wild-summoned GOs DO dispatch `on_spawn` (world.rs
  TempObjectArrived → dispatch_gameobject_spawn — the Darrowshire lib.rs note is stale), so the
  trap arms a 4 s scratchpad timer and force-fires `cast_trap_spell()` (data3=25656, the GO-cast
  AoE) exactly once — upstream `JustSummoned(GameObject*)` + `TriggerTrap` → `GameObject::Use`.
  Bindings: lib.rs spells 26_524 (lib.rs:902) + gameobjects 180_647 (lib.rs:1324). Test
  `kurinnaxx_sand_trap_chain_is_bound`. Residual (engine, minor): upstream casts 25656 with
  `caster = GO owner` (Kurinnaxx, via original-caster guid); this engine's GO casts resolve
  friend/foe from the GO's own faction (180647 = faction 14), so the blast could also clip
  Kurinnaxx if faction 14 is hostile to 310 — engine-wide trap behavior, not special-cased here.

## RB-6: Moam summons zero Mana Fiends [broken-visible]
- Raid: AQ20. Category: 4. Pattern: new (unported SpellScript).
- C++: `boss_moam.cpp:176-183` `SummonManaFiends` (bound to 25684, spell.sql `(25684,'spell_summon_mana_fiends_moam')`)
  — on the script effect the caster casts 25681/25682/25683 (each effect 42 summon 15527).
- Rust: `ruins_of_ahnqiraj.rs:261-267` casts 25684 on schedule, but Spell.dbc 25684 is effect 77
  SCRIPT_EFFECT only — with no registered script the cast does nothing. `on_summoned`/
  `on_summon_died` fiend accounting is dead code; the Energize phase can only ever time out.
- Reachability: every Moam pull (90s in).
- Fix: register a spell script on 25684 casting the three summon spells (exact mirror of RB-2's
  shape).
- Resolution: FIXED 2026-07-02. `SummonManaFiendsMoam` SpellScript
  (crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:350) — 25684's script effect fans out
  25681/25682/25683 triggered from the caster (upstream `OnEffectExecute` verbatim); each is a
  generic effect-42 guardian summon of Mana Fiend 15527, whose arrival reaches
  `MoamAi::on_summoned`, reviving the fiend counter / early-Energize-cancel accounting. The
  upstream `JustSummoned` pinning also ported (ruins_of_ahnqiraj.rs:249): each fresh fiend gets
  100 000 threat toward a random player attacker (`add_threat_from`) + `AttackStart`.
  `SetInCombatWithZone` is subsumed by the attack; `SetCorpseDelay(2)` (corpse cleanup cosmetics)
  has no verb and is skipped. Binding: lib.rs spells 25_684 (lib.rs:905). Test
  `moam_mana_fiend_fanout_is_bound`.

## RB-7: Ossirian crystals strip Supreme but never apply the school-weakness debuff [broken-subtle]
- Raid: AQ20. Category: 4 + 2. Pattern: new (scripted chain collapsed past its combat math).
- C++: `boss_ossirian.cpp:317-323` `GOUse_go_ossirian_crystal` — the nearest trigger NPC casts a
  RANDOM weakness spell (25177 fire / 25178 frost / 25180 nature / 25181 arcane / 25183 shadow)
  at Ossirian; `SpellHit` (221-243) then strips Supreme, resets its 45s clock, blooms the next
  crystal, despawns the used GO+trigger. Spell.dbc: each weakness = aura 142 (MOD_BASE_RESISTANCE_PCT,
  school mask) + aura 87 (MOD_DAMAGE_PERCENT_TAKEN, school mask) — a genuine damage-taken
  vulnerability window, not a visual.
- Rust: `ruins_of_ahnqiraj.rs:979-991` + `on_notify` (904-911): the GO-use notifies Ossirian who
  sheds Supreme and blooms one crystal. The module doc (740-745) calls the weakness debuff "the
  cosmetic half" — it is not; the raid's burn window (stack the matching school) is missing.
- Reachability: core loop of the Ossirian fight, every crystal click.
- Fix: in `OssirianCrystalGoUse`, have the nearest trigger (or Ossirian's notify handler) cast a
  random spell of the five at Ossirian; keep the strip/clock/bloom as the SpellHit consequence so
  resist/immunity edge cases stay shared. (Also note the memory rule: don't label unported
  behavior cosmetic — the module doc needs the same correction.)
- Resolution: FIXED 2026-07-02. The notify shortcut is gone; the real chain is ported.
  `OssirianCrystalGoUse::on_use` (crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:1100) has the
  nearest trigger (15590, 10 yd — anchored on the using player, who stands at the crystal; the
  upstream anchor is the GO) cast one RANDOM weakness of `OSSIRIAN_WEAKNESS_SPELLS`
  (25177/25178/25180/25181/25183, ruins_of_ahnqiraj.rs:893). The weakness resolves Ossirian via
  its own script-target AoE (spell_script_target 15339, 30-yd radius at the trigger — so the raid
  must drag him to the crystal, previously lost by the 200-yd notify), and
  `OssirianAi::spell_hit` (ruins_of_ahnqiraj.rs:1013) — gated on the trigger caster + the
  weakness list like upstream `SpellHit` — sheds Supreme, resets the 45 s clock, blooms 1 crystal.
  A resisted weakness never reaches `spell_hit`, so Supreme stays (upstream-faithful). The used
  crystal GO is a consumable goober (data5=1) the engine already retires on use. Module doc
  corrected (the weakness is −100% base resist + +100% school damage taken, not cosmetic).
  Test `ossirian_crystal_weakness_chain_is_bound`. Residuals: (1) engine — aura 87
  (MOD_DAMAGE_PERCENT_TAKEN) is live but aura 142 (MOD_BASE_RESISTANCE_PCT) has no handler, so
  the resist-strip half of the debuff is inert; (2) the trigger-respawn lifecycle stays collapsed
  (triggers stay alive as spawn anchors; upstream force-despawns the used crystal's trigger for
  2 h and blooms by respawning dead triggers — see the flagged "pre-pull first crystal" item), so
  the next bloom may re-pick the just-used spot; (3) upstream casts the weakness TRIGGERED_NONE,
  the EventCtx verb is triggered-only — hit rolls still apply either way, only client cast-result
  cosmetics differ; on a *resist* upstream keeps the crystal clickable while the engine's
  consumable-goober retire consumes it (edge case, engine-side); (4) the
  `SendGameObjectCustomAnim` flash on click has no EventCtx verb (visual only).

## RB-8: Rajaxx event permanently unreachable if Andorov dies or the raid re-enters [broken-visible]
- Raid: AQ20. Category: 4 + 6 (event lifecycle across save/re-entry). Pattern: new.
- C++: `ruins_of_ahnqiraj.cpp:53-58` `OnPlayerEnter` → `DoSpawnAndorovIfCan()` whenever
  TYPE_KURINNAXX == DONE and no live Andorov is in the map — covers (a) a saved raid re-entered
  after restart, (b) Andorov despawned dead (TEMPSPAWN_DEAD_DESPAWN) before the event started.
- Rust: `ruins_of_ahnqiraj.rs:1614-1638` `spawn_andorov` is called only from
  `set_data(TYPE_KURINNAXX, DONE)` and latched by the non-persisted `andorov_spawned` bool. The
  `MapScript::on_player_enter` hook EXISTS (scripts.rs:1167) but is not implemented here. After a
  server restart with Kurinnaxx DONE (restore_state), or after Andorov dies pre-event, no code
  path ever summons him again — Rajaxx (and his 7 waves) cannot be started for that raid id.
- Reachability: any raid that kills Kurinnaxx and logs out / wipes Andorov.
- Fix: implement `on_player_enter`: if slot 0 == DONE and no live Andorov guid, queue the summon
  effects (drop the latch or key it on "Andorov currently alive on map" via `on_creature_create`/
  `on_creature_death` bookkeeping).
- Resolution: `spawn_andorov` was reachable only from `set_data(TYPE_KURINNAXX, DONE)` behind a non-persisted `andorov_spawned` latch, so a restart with Kurinnaxx down, or an Andorov killed before the event, left Rajaxx permanently unreachable. `InstanceRuinsOfAhnqiraj::on_player_enter` in `crates/content/src/kalimdor/ruins_of_ahnqiraj.rs` calls `self.spawn_andorov()` whenever `self.get_data(TYPE_KURINNAXX) == ENCOUNTER_DONE` — the exact shape of `instance_ruins_of_ahnqiraj::OnPlayerEnter` (ruins_of_ahnqiraj.cpp:51-56, `if (GetData(TYPE_KURINNAXX) == DONE) DoSpawnAndorovIfCan();`) — and the `andorov_present` latch is cleared in `on_creature_death` for `NPC_GENERAL_ANDOROV`, standing in for upstream's `GetSingleCreatureFromStorage` liveness guard on a `TEMPSPAWN_DEAD_DESPAWN` summon. Pinned by `a_restarted_raid_re_fields_andorov_on_the_next_player_entry` and `andorov_is_not_duplicated_while_he_stands_but_returns_after_he_dies` (`cargo nextest run -p content` green 2026-08-03).

## RB-9: killing the last army wave does not send Rajaxx immediately [broken-subtle]
- Raid: AQ20. Category: 4. Pattern: new (stale "engine lacks the hook" deferral).
- C++: `ruins_of_ahnqiraj.cpp:186-196` `OnCreatureGroupDespawn` — when the AQ20_ZERRAN spawn
  group (5090011) empties mid-event, `m_armyDelayTimer = 1` → Rajaxx charges at once.
- Rust: `ruins_of_ahnqiraj.rs:1419-1421` comments "that early trigger needs a group-despawn hook
  the engine lacks, so the timer is the floor" — but `MapScript::on_creature_group_despawn`
  exists (scripts.rs:1228, used by the STV Bloodscalp rotation). The raid waits up to 3 minutes
  staring at an empty field.
- Fix: implement `on_creature_group_despawn` for group 5090011: if TYPE_RAJAXX == IN_PROGRESS,
  set `army_delay_ms = 1`.
- Resolution: the 3-minute wave clock was the only trigger, behind a stale 'the engine lacks the hook' comment. `InstanceRuinsOfAhnqiraj::on_creature_group_despawn` in `crates/content/src/kalimdor/ruins_of_ahnqiraj.rs` sets `self.army_delay_ms = 1` when `group_id == AQ20_ZERRAN_GROUP` (5_090_011) and `self.get_data(TYPE_RAJAXX) == ENCOUNTER_IN_PROGRESS` — the same two conditions and the same `m_armyDelayTimer = 1` as `instance_ruins_of_ahnqiraj::OnCreatureGroupDespawn` (ruins_of_ahnqiraj.cpp:183-193, keyed on the `AQ20_ZERRAN` string id and gated on `GetData(TYPE_RAJAXX) != IN_PROGRESS -> return`). Pinned by `wiping_the_last_wave_sends_rajaxx_immediately` (green 2026-08-03).

## RB-10: Buru's remaining eggs do not hatch at his 20% transform [broken-subtle]
- Raid: AQ20. Category: 4. Pattern: new.
- C++: `boss_buru.cpp:286-291` — `npc_buru_eggAI::SpellHit(SPELL_BURU_TRANSFORM 24721)` → each
  still-living egg casts SPELL_SUMMON_HATCHLING; Buru casts the transform as an area spell
  (`DoCastSpellIfCan(nullptr, ...)`) precisely so the eggs hear it.
- Rust: `ruins_of_ahnqiraj.rs:388-394` Buru self-casts 24721 triggered; `BuruEggAi` (439-482)
  has no spell-hit hook — eggs only hatch on death. Phase 2 loses its hatchling swarm.
- Fix: either notify all live eggs from Buru's transform branch (the codebase's notify idiom) or
  give BuruEggAi a `spell_hit` on 24721 casting 1881.
- Resolution: the eggs hatched only on death, because Buru's 20% transform was an area cast no egg could hear. `BuruAi::update` in `crates/content/src/kalimdor/ruins_of_ahnqiraj.rs` raises `DATA_BURU_TRANSFORMED` (6 — outside the `AQ20_MAX_ENCOUNTER = 6` slot array, so `set_data`'s `encounter.get_mut(kind)` is a no-op on it, matching upstream `MAX_ENCOUNTER = 6`), the instance relays `EVENT_BURU_EGG_HATCH` to every guid in `buru_eggs` (pruned in `on_creature_death`), and `BuruEggAi::on_notify` casts `SPELL_SUMMON_HATCHLING` then `ctx.despawn()`. Constants re-checked by number against boss_buru.cpp:40/44 — `SPELL_BURU_TRANSFORM = 24721`, `SPELL_SUMMON_HATCHLING = 1881` — and the behaviour against `npc_buru_eggAI::SpellHit` (boss_buru.cpp:284-291), which does `DoCastSpellIfCan(nullptr, SPELL_SUMMON_HATCHLING, CAST_TRIGGERED)` + `ForcedDespawn()` with no explosion, exactly as the notify path does. Pinned by `burus_transform_hatches_only_the_remaining_eggs` (green 2026-08-03).

# Flagged (needs judgment)

- **Rajaxx event has no FAIL path in the port**: upstream any captain/Rajaxx evade sets
  TYPE_RAJAXX=FAIL, which stops `DoSendNextArmyWave` (early return). Rust keeps IN_PROGRESS and
  the 3-min clock keeps loosing waves into an empty room after a wipe. Neither side can *restart*
  the event (upstream SD comment: "not clear if the Rajaxx event should reset"), so the fix shape
  (mirror the FAIL-stop only, or add a reset) is a judgment call.
- **Ossirian crystal cleanup on wipe mirrors an upstream bug**: `ruins_of_ahnqiraj.cpp:230-244`
  gates the crystal-GO despawn on `type == FAIL` (always-true exactly for TYPE_MOAM==2), not
  `data == FAIL`. Rust omits the cleanup entirely; leftover wild-summon crystals expire on spell
  duration. Decide: implement the *intended* behavior (despawn spawned crystals on Ossirian
  FAIL, keep the first), or mirror the bug.
  Resolution: the intended behaviour is ported, not the bug. An Ossirian FAIL now sweeps the
  crystals (`MapEffect::DespawnGameObject`, `ruins_of_ahnqiraj.rs` `set_data`); all of them go,
  because the port blooms every crystal in combat and has no pre-pull first crystal to keep (that
  model gap is the next bullet). Upstream bug filed in `docs/porting/UPSTREAM_BUGS.md` (An Ossirian
  wipe never clears his crystals); test `an_ossirian_wipe_sweeps_his_crystals`.
- **Ossirian pre-pull first crystal + trigger-respawn model**: upstream keeps crystal #1 (lowest
  spawn counter) up before the pull (`RespawnFirstCrystal` on Reset) and blooms by respawning
  DB-spawned dead trigger NPCs; Rust blooms 5 crystals 10s into combat from always-alive
  triggers. Cost of the faithful model is the dead-spawn/respawn machinery; gameplay delta is the
  missing pre-pull crystal.
- **Ossirian aggro storm weather** (`SetWeather(3429, STORM)`) not ported — observable ambience,
  needs the weather channel from a map script.
- **Hakkar's Aspect-of-priest casts fail closed — on both sides**: spelllist 1483401 rows 5-9
  are gated by combat_condition 1005-1009 → worldstate expressions 2982-2986 → worldstates
  1967-1971 ("priest alive"), and NOTHING in the oracle checkout (code or DB: no SetVariable, no
  spawn_group worldstate rows, no dbscripts) ever sets them. The Rust engine's
  `combat_condition_met` (world.rs:57628) evaluates the same gate to false. Faithful-to-baseline
  inertness; revisit when upstream wires the worldstates. The zulgurub.rs module doc line 38-39
  ("combat_condition ... not yet built") is stale — the engine has it.
- **Moam `SetPower(MANA, 0)` reset bookkeeping** — documented deferral in the module doc; with
  Arcane Eruption on a flat 5s re-cast rather than mana-driven, both sides approximate; verify
  against a live client whether Moam's mana bar behaves plausibly.

# P5 — items that start quests (list only; engine gap tracked separately)

- ZG: `Heart of Hakkar` (item 19802, drops from Hakkar 14834) → startquest 8183.
- AQ20: `Head of Ossirian the Unscarred` (item 21220, drops from Ossirian 15339) → startquest 8791.
- No other startquest items drop from creatures on maps 309/509 (DB join over creature_loot_template).

# Verified-faithful (checked, holds)

- **Edge of Madness chain (dispatch flagged P3/P1 — clean)**: Brazier of Madness 180327 is a
  BUTTON (lock 1619 = key item 19931 Gurubashi Mojo Madness); Rust `gameobject_use` runs
  `dbscripts_on_go_template_use` for buttons, and `open_lock` routes DOOR/BUTTON/GOOBER back to
  `gameobject_use` (P4 covered for the Opening-spell path). The 4 summon rows (cmd 10, 5s delay,
  conditions 6029-6032 = CONDITION_ACTIVE_GAME_EVENT 29-32) are engine-supported (conditions.rs
  handles type 12 without a player); game_event 29-32 windows are valid (2020→2030, 60d cycle,
  15d length, staggered = exactly one boss per fortnight). Buttons don't despawn → the 5s-delayed
  summon's source survives (no P1). Boss AIs: Renataki scripted+registered, Gri'lek/Wushoolay
  EventAI, Hazza'rah spelllist (bar RB-2).
- **Gahz'ranka chain (flagged P3 — clean)**: Mudskunk Lure 19974 → spell 24325 (Spell.dbc effect
  61 SEND_EVENT misc 9104) → engine SEND_EVENT handler (world.rs:38357) → dbscripts_on_event 9104
  cmd 10 summons 15114 at explicit coords (player source irrelevant); Gahz'ranka fights via
  EventAI rows 1511401-03 (incl. the Massive Geyser threat reset, action 14).
- **ZG instance parity**: SetData branches (priest DONE → Hakkar Power Down cast; Thekal DONE →
  Zealot despawns; Mar'li FAIL → egg respawn; Arlokk forcefield close/open + gong respawn on
  FAIL; OHGAN SPECIAL → Mandokir walk) all match zulgurub.cpp, unit-tested in-module. Vilebranch
  Speaker EventAI row 1139104 action 34 SET_INST_DATA(5, SPECIAL) is engine-supported
  (world.rs:58188) and Mandokir's movement-inform drops immunity+pulls. Panther trigger L/R split
  at Y -1626 exact.
- **Persistence**: `persisted_state`/`restore_state` on both instances; engine
  `decode_instance_data` clamps IN_PROGRESS→NOT_STARTED exactly like `Load()`; saves on every
  set_data (superset of upstream's save-on-DONE — observably equivalent or better).
- **Thekal trio**: feign/1-HP clamp via `just_prevented_death`, SPECIAL slots, 10s/1s resurrect
  windows, all-three-down → 5s visual → Tiger list + death-prevention off, 11% enrage — matches
  boss_thekal.cpp branch-for-branch.
- **Mandokir**: gaze apply/remove threat-memory punish (charge + out-of-LoS SUMMON_PLAYER), 3-kill
  level-up + Jin'do cheer, Chained Spirit ring + revive (24341 = effect 18 RESURRECT, engine
  handles EFFECT_RESURRECT at world.rs:66862), Ohgan death enrage.
- **Arlokk**: gong→IN_PROGRESS→forcefield seal, prowler-summon aura planted on one trigger per
  side via `map_select_guid`, 30s/120s form toggle with HATE_TO_ZERO, vanish inline of the
  ArlokkVanish SpellScript (teleport+super-invis+10s pick/50s return), evade despawn + gong
  re-arm. (Bar RB-4's re-ring hole, which is the goober lifecycle, not her script.)
- **Venoxis/Mar'li/Jeklik/Renataki/Soulflayer**: thresholds, list swaps, threat resets, egg-hatch
  on aggro, bat-rider pair (delayed 15s Liquid Fire), Thousand Blades 9-target fan-out — all
  match the oracle enums/branches (Mar'li's list ids correctly use 1451001/2, dodging the C++
  copy-paste enum bug — good catch preserved in a comment).
- **AQ20 wave engine**: 7 spawn groups in oracle order + Rajaxx group, first-two-silent yells,
  3-min cadence, Rajaxx-death → Andorov CUSTOM_A → vendor+GOSSIP flags + 135s withdraw; Rajaxx
  himself correctly delegated to EventAI 1534101-07 + spelllist 1534100 (no C++ AI upstream).
- **Ayamiss**: air phase (fly-to-point, no melee), 70% land + threat reset, 20% frenzy, paralyze
  + larva-feeds-on-victim (25721 on reach), swarmer wall teleports (5 spells) + 60s mass attack —
  matches boss_ayamiss.cpp timers/thresholds.
- **Anubisath Guardian**: 5 coin-flip loadout slots, 4-add cap, Enrage-latches/Explode-repeats
  asymmetry below 10% preserved.
- **Ossirian crystal GO lifecycle**: 180619 is a consumable goober (data5=1) → Rust despawns it
  on use; the infinite-Supreme-strip exploit I suspected does NOT exist (refuted). Consumed
  script also correctly skips the goober spell 25186, like upstream's early return.
- **Area triggers 3958/3960**: one-shot Hakkar yells via `on_area_trigger`, alive-gated in the
  engine dispatch (world.rs:71131).
- **Graveyards (category 6)**: no world_safe_locs on 309/509 by design; game_graveyard_zone links
  389 (ghost zone 1977 → STV, map 0) and 913 (zones 3428/3429 → Silithus Scarab Wall) present —
  the cross-map release path is data-complete (engine resolution fixed in 8650ea34 per handoff;
  live-verify only).
- **Doors (category 1)**: ZG has only the Gates of Zul'Gurub (180323, plain door) and Arlokk's
  Forcefield (180497, data0=1 start-open, toggled by the instance) — both covered; AQ20 spawns no
  doors at all (single Scarab Coffer chest, lootable herb-node type, no data6 event).
- **dbscripts command coverage**: every dbscripts row touching these maps (9066, 9104, 180327 x4)
  uses command 10 — in the implemented set; no foreign command ids found.

# Acknowledged divergences

- Jeklik's Bat Rider bombing path authored in migration 0072 (entry 14750 has no upstream
  creature_movement_template) — documented data authorship, behavior preserved.
- Mandokir's DESPAWN_CHAINED_SPIRITS dummy spell (24342) collapsed to `despawn_summons()`;
  Renataki's vanish-teleport SpellScript inlined into his AI — idiom translations, same effects.
- AQ20 army "wave dies early → next wave immediately" for waves 1-6: upstream only fast-forwards
  the LAST (Zerran) group (RB-9); the intermediate waves run on the same 3-min clock both sides.
- ZG saves on every set_data vs upstream save-on-DONE — superset, same restore semantics.

# Deferred (tracked)

- Item-startquest engine gap (P5): Heart of Hakkar / Head of Ossirian listed above — handoff says
  design is owned separately.
- Moam `SetPower(MANA, 0)` bookkeeping — module-doc-declared deferral (also flagged above for a
  live check).

# Ledger & tag discrepancies

- `zulgurub.rs:38-39` module doc claims `combat_condition` is "an ADR 0009 selector not yet
  built" — world.rs:57628 (`combat_condition_met`) has since been built; the Aspect casts stay
  closed for a *data* reason (worldstates 1967-1971 never set upstream either). Doc should be
  corrected so nobody "fixes" the wrong layer.
- `ruins_of_ahnqiraj.rs:1419-1421` claims the engine lacks a group-despawn hook —
  `MapScript::on_creature_group_despawn` exists (scripts.rs:1228). Stale comment = RB-9.
- `ruins_of_ahnqiraj.rs:740-745` labels the Ossirian weakness debuff "cosmetic" — it is combat
  math (RB-7); doc needs the correction per the no-polish-label rule.
- `ruins_of_ahnqiraj.rs:8-10` describes the Sand Trap gap as only the "forced trigger" being
  deferred while "the Sand Trap spell is still cast, summoning the trap" — false: 26524's summon
  chain is a hardcoded upstream SpellEffects.cpp case the port lacks entirely (RB-5).

# Out of scope

- None encountered (no Eluna/PlayerBot/SOAP surfaces in this slice; playerbot ZG encounter data
  under crates/playerbot ignored per mapping).

# Coverage

- ZG: all 11 oracle script files read; all registered Rust counterparts read (zulgurub.rs 2140
  lines complete); DB-driven bosses (Jin'do, Gahz'ranka, Gri'lek, Wushoolay, Hazza'rah, Rajaxx-
  style delegation) verified against creature_template/creature_ai_scripts/creature_spell_list.
- AQ20: all 9 oracle files read (kurinnaxx/moam/buru/ayamiss/ossirian/rajaxx full or skimmed to
  the mechanic level, instance + Scripts full); ruins_of_ahnqiraj.rs 1843 lines complete.
- Engine spot-checks: gameobject_use/use_goober/open_lock/use_chest, SEND_EVENT + SUMMON_OBJECT_WILD
  effects, EventAI action 34, decode/persist instance data, MapScript trait surface, game-event
  scheduler, condition 12, area-trigger dispatch.
- Not deep-verified (live-verify list): cross-map ghost-release teleport for 309/509 in practice;
  Moam mana bar behavior; Mandokir level-up aura 24312 visual effect; Chained Spirit rez offer UX
  on a real client.
- Tests run: none (read-only audit; TEST_CMD not provided). In-module unit tests for both
  instances read and consistent with the oracle.
