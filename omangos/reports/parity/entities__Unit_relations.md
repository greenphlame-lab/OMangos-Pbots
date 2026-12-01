---
area: entities (Unit relations — faction reaction, enemy/friend, attack/assist, civilian/trivial)
slice: GetReactionTo (Unit+Corpse), IsEnemy, IsFriend, CanAttack, CanAttackNow, CanAssist, CanCooperate, CanInteract, IsTrivialForTarget, IsCivilianForTarget, IsInGroup, FactionTemplateEntry::IsHostileTo/IsFriendlyTo
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (deep-check majors batch 1, 2026-10-20)
checked: 2026-06-16
---

# Summary
The faction-template *mask/list* primitive is a faithful port: `dbc::is_hostile` / `dbc::is_friendly`
(crates/dbc/src/lib.rs:1260-1308) reproduce `FactionTemplateEntry::IsHostileTo` /
`IsFriendlyTo` (DBCStructure.h:414-439) exactly — friend-list / enemy-list precedence over the group
mask, full `[u32;4]` enemy/friend arrays, and the unknown-template fail-open. The creature aggro-
initiation flag gate (`can_initiate_attack`, world.rs:7157) correctly mirrors
`Creature::CanInitiateAttack` (Creature.cpp:2265), and the civilian/trivial classification
(world.rs:31033-31046, combat.rs:608) matches `IsCivilianForTarget` / `IsTrivialLevelDifference`.

The divergence is architectural and consistent across the whole subsystem: **the port has no
unit-to-unit `GetReactionTo` — every hostility/friendliness decision routes through the raw
faction-template `is_hostile`/`is_friendly`, with no reputation / At-War / forced-reaction /
contested-PvP overlay applied at the decision point.** The At-War flag is stored and auto-toggled
(world.rs:28700) but is never consulted by any attack/aggro path. This produces concrete wrong
outcomes: an At-War player is not attacked by the faction's guards, a forced-FRIENDLY reputation
override does not stop a hostile-by-mask creature from aggroing, and a contested-guard does not turn
hostile to a contested-PvP player. Two smaller gaps: the player-initiated attack gate omits the
`CanAttack` unit-flag mask and FFA-PvP, and there is no FFA modelling at all. None of these are
listed in any "Missing — owners" ledger note, so they are untracked gaps.

# Findings

## F1: Hostility decisions ignore the reputation / At-War / forced-reaction overlay [severity: major] — FIXED
- FIXED (commits 3d32b0b creature→player aggro; 3e41cd2 player→creature At-War). New
  `MapTask::creature_hostile_to_player` ports the rank branch of `GetReactionTo`: for a
  reputation-tracked creature faction (`dbc::faction_list_index` Some == upstream `HasReputation`),
  the player's standing rank decides (`rank <= REP_HOSTILE`), so KOS factions aggro; ordinary
  non-reputation creatures and non-player targets keep the static mask. Routed the proximity-aggro
  and EventAI `can_attack_source` paths through it. The player-POV At-War half is folded into
  `can_player_attack` (a friendly-by-mask creature whose tracked faction the player is At-War with
  becomes attackable). Forced-reaction (disguise auras) and contested-guard remain unmodelled
  (documented).

- C++: Relations.cpp:197-268 (`Unit::GetReactionTo`) and Relations.cpp:154-188 (`GetFactionReaction(template, unit)`).
  When the *target* of a reaction is player-controlled, the reaction is computed from that player's
  reputation: `GetForcedRankIfAny` (forced reaction) → `PLAYER_FLAGS_CONTESTED_PVP &&
  IsContestedGuardFaction()` → `REP_HOSTILE` → `IsAtWar(factionEntry) ? REP_HOSTILE : REP_FRIENDLY`.
  `IsEnemy`/`IsFriend` (Relations.cpp:326,338) are defined on top of `GetReactionTo`, so all attack/
  aggro logic inherits the overlay.
- Rust: the unit-to-unit reaction does not exist. Aggro acquisition (world.rs:15069),
  `can_attack_source` (world.rs:412), `nearest_attackable_creature` (world.rs:39034), pet aggro
  (world.rs:20806), spell hostile-target gating (world.rs:16355, 16401, 22435, 26280), and threat
  selection all call `self.dbc.is_hostile(creature_faction, player_faction)` — a pure
  `FactionTemplateEntry::IsHostileTo` mask/list check with no rep lookup. `player_faction`
  (world.rs:39556) returns only the race's base faction template. The At-War bit
  (`FACTION_FLAG_AT_WAR`, world.rs:122) is stored and auto-toggled (world.rs:28700-28722) but has
  zero consumers in any hostility path (only writers: 28717/28720).
- Difference: A player who declares war (At-War) on a reputation faction — e.g. Booty Bay /
  Steamwheedle, or any faction a player has dropped to Hostile by quest — is NOT attacked by that
  faction's guards/creatures in the port; upstream they aggro on sight. Symmetrically, a forced-
  FRIENDLY reaction (`GetForcedRankIfAny`, used for disguise/quest auras) does NOT suppress aggro
  from a mask-hostile creature in the port. Concrete case: Alliance player, At-War with Gadgetzan
  (Steamwheedle Cartel, faction 471), standing in Gadgetzan — `is_hostile(goblin_bruiser_faction,
  alliance_base)` is false by mask, so no aggro; upstream `GetReactionTo` returns `REP_HOSTILE`
  via `IsAtWar` and the bruiser attacks.
- Suggested fix: Introduce a `reaction_to(observer, target)` that, when the target is player-
  controlled and the observer's faction has a reputation entry, applies forced-rank → contested →
  At-War on top of the base mask, and route the aggro/attack call sites through it instead of raw
  `is_hostile`.
- Resolution: there was no unit-to-unit reaction at all — every hostility decision called raw `dbc::is_hostile`, so At-War / forced-reaction / contested-guard were invisible to aggro. `reaction_to(observer, target) -> entities::ReputationRank` in `crates/world-core/src/world.rs` is now a structural port of `Unit::GetReactionTo` (`classic/src/game/Entities/Relations.cpp:196-268`): self → Friendly; the player-controlled pair arm in upstream's order (same controlling player → Friendly, then the `(PLAYER_DUEL_ARBITER, PLAYER_DUEL_TEAM)` pair via `duel_identity`, then `in_same_group` → Friendly, then both-FFA → Hostile); then the player-observer arm — `player.forced_reactions.get(&faction)` → `rank_from_u8` (upstream `GetForcedRankIfAny`), the `PLAYER_FLAGS_CONTESTED_PVP && Dbc::is_contested_guard_faction` short-circuit (Relations.cpp:246, which the ledger row still lists as a residual and has since landed), then `faction_live_flags(observer, faction) & FACTION_FLAG_AT_WAR != 0 ? Hostile : Friendly`, all gated on `dbc.faction_list_index(faction).is_some()` = upstream's `FactionEntry::HasReputation()`; then the faction-to-unit fallback with the creature-toward-player overlay `creature_hostile_to_player` (`crates/world-core/src/world/map_data_reads.rs`, a port of `GetFactionReaction(thisTemplate, unit)` — contested-guard, then forced rank, then `reputation_rank(target, faction) <= REP_HOSTILE` with `REP_HOSTILE = 1` matching `SharedDefines.h:107`). `is_enemy`/`is_friend` are defined on top of it (`ReputationRank::is_enemy` = Hostile, `is_friend` = Friendly — the 4-variant enum collapses HATED into Hostile and HONORED..EXALTED into Friendly, so they agree with upstream's `< REP_UNFRIENDLY` / `> REP_NEUTRAL`), and the hostility call sites route through them: `can_attack`, `can_attack_spell`, `can_assist_spell`, `can_interact` (`reaction_to(a,b) > Unfriendly && reaction_to(b,a) > Unfriendly`), the aggro scan and pet aggro. Pinned by `a_contested_player_and_a_contested_guard_faction_read_hostile_both_ways` and `a_duel_only_turns_its_two_players_hostile_once_the_countdown_has_finished`, both asserting on `reaction_to` directly. The remaining `GetReactionTo` arm still unported is persuasion (`UNIT_FLAG_PERSUADED`), conceded in the doc comment at `reaction_to`.

## F2: Player-initiated attack gate omits the `CanAttack` flag mask and immune cross-checks [severity: major] — FIXED
- FIXED (commit 3e41cd2). `can_player_attack` now rejects the target on the no-attack mask
  (SPAWNING|NOT_ATTACKABLE_1|UNTARGETABLE|TAXI_FLIGHT|UNINTERACTIBLE, vanilla 1.12 values verified
  against the oracle's Unit.h) before the duel allow, plus the immune-to-player / immune-to-npc
  cross-checks. New `Entity::unit_flags()` accessor reads the target's `UNIT_FIELD_FLAGS`.

- C++: Relations.cpp:351-417 (`Unit::CanAttack`). Before the friend/enemy test it rejects on
  `UNIT_FLAG_SPAWNING | UNIT_FLAG_NOT_ATTACKABLE_1 (0x80) | UNIT_FLAG_UNTARGETABLE (0x10000) |
  UNIT_FLAG_TAXI_FLIGHT (0x100000) | UNIT_FLAG_UNINTERACTIBLE (0x2000000)` on the target
  (Relations.cpp:365-367), and on the `UNIT_FLAG_IMMUNE_TO_PLAYER`/`IMMUNE_TO_NPC` cross-checks
  (Relations.cpp:370-386). `CanAttackNow` (Relations.cpp:428) adds alive/!mounted/target-alive.
- Rust: `can_player_attack` (world.rs:17522-17532) only checks `attacker == target`, duel, and
  `!is_friendly`. None of the five no-attack flags or the immune cross-checks are tested on the
  player-initiated swing path. (The creature *aggro* path does test SPAWNING|UNINTERACTIBLE via
  `can_initiate_attack`, but not NOT_ATTACKABLE_1 / UNTARGETABLE / TAXI_FLIGHT, and the player swing
  path tests none.)
- Difference: A player can begin an auto-attack on a unit flagged `UNIT_FLAG_UNTARGETABLE`,
  `NOT_ATTACKABLE_1`, on a taxi, or `IMMUNE_TO_PLAYER`, which upstream rejects with
  `SendMeleeAttackStop`. Most exploitable with creatures that toggle UNTARGETABLE/IMMUNE during
  scripted phases (the swing should be refused, not connect once the flag clears).
- Suggested fix: In `can_player_attack`, reject on the C++ flag mask on the target and the
  immune-to-player / immune-to-npc cross-checks before the `is_friendly` test, and gate the swing-
  initiation on alive/!mounted (the `CanAttackNow` layer).
- Resolution: neither the flag mask nor the immune cross-checks were tested on any attack path. Both now exist, in two symbols in `crates/world-core/src/world.rs`: `can_attack` (the generic `Unit::CanAttack` port behind every harmful-spell target test) and `can_player_attack` (the `CMSG_ATTACKSWING` melee gate), each opening with `const NO_ATTACK_MASK: u32 = 0x0000_0002 | 0x0000_0080 | 0x0001_0000 | 0x0010_0000 | 0x0200_0000` and `UNIT_FLAG_IMMUNE_TO_PLAYER = 0x0000_0100` / `UNIT_FLAG_IMMUNE_TO_NPC = 0x0000_0200`, rejecting on `Entity::unit_flags()` before the friend test. Every value re-checked BY NUMBER against the oracle's `classic/src/game/Entities/Unit.h`: `UNIT_FLAG_SPAWNING = 0x00000002` (:470), `UNIT_FLAG_NOT_ATTACKABLE_1 = 0x00000080` (:499), `UNIT_FLAG_UNTARGETABLE = 0x00010000` (:482), `UNIT_FLAG_TAXI_FLIGHT = 0x00100000` (:486), `UNIT_FLAG_UNINTERACTIBLE = 0x02000000` (:490), `UNIT_FLAG_IMMUNE_TO_PLAYER = 0x00000100` (:476), `UNIT_FLAG_IMMUNE_TO_NPC = 0x00000200` (:477) — the same set `Relations.cpp:365-386` builds. `can_attack` also reproduces upstream's two-directional immune cross-check (`immune(attacker_pc, target_flags) || immune(target_pc, attacker_flags)`) and the three-way tail (both player-controlled → `is_friend` reject then `pvp_attack_admits`; mixed → `!is_friend`; two NPCs → mutual `is_enemy`). The `CanAttackNow` layer rides on top: `can_player_attack` refuses a dead/ghost target and the swing handler refuses a mounted attacker (`aura.book.has_kind(attacker, auras::AURA_MOUNTED)` → `SMSG_ATTACKSTOP`). `can_initiate_attack` deliberately keeps its narrower SPAWNING|UNINTERACTIBLE mask, matching `Creature::CanInitiateAttack`.
- Reopened: DEEP_W0b 2026-10-19 — The reverse immune cross-check in can_player_attack keys on Entity::Player instead of UNIT_FLAG_PLAYER_CONTROLLED. For a pet or totem target, Rust tests the attacker's IMMUNE_TO_NPC where upstream tests IMMUNE_TO_PLAYER. The difference is real but needs a player that carries an IMMUNE flag. The only way that happens is a dbscript FLAG_SET writing UNIT_FIELD_FLAGS on a player (world.rs:40775-40777), so reachability depends on data and is unmeasured with the DB down. Damage is blocked per swing anyway. The fix is the same as for CombatHandler#F1. Proof: `reports/parity/deep_proofs/w0/entities__Unit_relations_F2.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): can_player_attack now delegates to the faithful can_attack, which keys on the controlling player (player-controlled), after the CanAttackNow target checks. Red confirmed by splicing the HEAD body back in. Test: world-core world::tests::an_immune_to_player_attacker_cannot_swing_at_a_player_controlled_totem (RED before, GREEN after).

## F3: No FFA-PvP — same-faction FFA players cannot attack each other [severity: minor] — FIXED
- FIXED (commit 41c91e2). `Dbc::area_is_arena` reads `AREA_FLAG_ARENA` (0x80); `update_ffa_pvp`
  toggles `PLAYER_FLAGS_FFA_PVP` (0x80) to match whether the player stands in an arena area
  (Gurubashi), broadcasting the flag on the throttled per-move area check; `can_player_attack` gains
  the both-FFA escape mirroring `CanAttack`'s `IsPvPFreeForAll()` both-sides test.

- C++: `CanAttack` allows same-faction attack when `thisPlayer->IsPvPFreeForAll() &&
  unitPlayer->IsPvPFreeForAll()` (Relations.cpp:409-410); `GetReactionTo` returns `REP_HOSTILE`
  for two FFA players (Relations.cpp:229-230).
- Rust: there is no FFA-PvP state (grep for FreeForAll/FFA finds only loot-method FFA,
  world.rs:3944). `can_player_attack` rejects two same-faction players as friendly
  (world.rs:17531) with no FFA escape.
- Difference: In an FFA sub-zone (Gurubashi Arena, the dueling rings are duel-modelled but the
  arena chest area is FFA) two same-faction players cannot attack each other in the port.
  Low-frequency in Classic content.
- Suggested fix: model `PLAYER_FLAGS` FFA / FFA area flag and add the both-FFA escape to
  `can_player_attack` and to the reaction. (Note in KNOWN — "FFA-PvP areas may or may not be
  modelled": this confirms NOT modelled.)
- Resolution: FFA-PvP had no state at all. It exists end to end now, and both constants check out by number: `Dbc::area_is_arena` in `crates/dbc/src/lib.rs` tests `AreaTable.dbc` `flags & 0x0080` against the oracle's `AREA_FLAG_ARENA = 0x00000080` (`classic/src/game/Server/DBCEnums.h`), and `entities::PLAYER_FLAGS_FFA_PVP = 0x0000_0080` matches `PLAYER_FLAGS_FFA_PVP = 0x00000080` (`classic/src/game/Entities/Player.h:376`). `update_ffa_pvp` in `crates/world-core/src/world.rs` sets/clears the flag from `sim.height.area_at(x, y)` + `area_is_arena`, broadcasting `player_flags_update` only on change — the port of `Player::UpdateArea`'s `if (area && (area->flags & AREA_FLAG_ARENA)) SetPvPFreeForAll(true); else …` block (`Player.cpp:6869`) — and is driven from the throttled per-move area check in the same file. `is_ffa_pvp` resolves through `controlling_player`, matching `Player::IsPvPFreeForAll`. The both-FFA arms are in all three places upstream has them: `reaction_to` returns Hostile for two FFA players (`Relations.cpp:229-230`), `can_attack` and `can_player_attack` pass `both_ffa` into the shared `pvp_attack_admits(duel, flagged, both_ffa)` in `crates/world-core/src/world/combat_math.rs` (`Relations.cpp:409-410`), and `can_assist_spell` refuses a non-FFA caster assisting an FFA target. `aoe_pvp_spare_admits` carries the same escape for the harmful-AoE spare. Deviation worth recording: upstream skips the flag for a GM (`if (!IsGameMaster()) SetPvPFreeForAll(true)`); `update_ffa_pvp` has no GM exemption.

## F4: `CanInteract` has no port, and `CanAssist`'s duel gate is narrower than upstream [severity: minor]
- Re-verified 2026-08-02 at `731a9e29`, and BOTH the heading and the `Rust:` line below were wrong.
  Two of the three symbols DO have ports today: `can_assist_spell` (**world.rs:47152**) implements
  `Relations.cpp:458-511` arm for arm — the `UNIT_FLAG_UNINTERACTIBLE` (0x02000000) reject, the
  `!is_friend` stand-in for `GetReactionTo < REP_FRIENDLY`, the duel + `IsPvPFreeForAll`
  player-controlled block, and the `isPvPUI` NPC tail — and `can_cooperate` (**world.rs:53556**)
  exists, reduced to same-team, which is faithful for 1.12 where cross-faction cooperation does not
  exist. So "no symbol routes friendly-target spell gating through a `CanAssist` equivalent" is false.
  A triage pass in this session claimed `rg` finds no such function anywhere; that claim is REFUTED —
  it missed `can_assist_spell` because it searched for the bare symbol names.
  **The two things that genuinely remain**, and this is the whole finding now:
  (1) `CanInteract` (`Relations.cpp:586-608`) still exists only piecemeal in the gossip/vendor/mail/
  petition/stable handlers, never as the unified predicate — missing the `UNIT_NPC_FLAGS` test, the
  ghost / `VISIBLE_TO_GHOSTS` gate, and the SYMMETRIC `GetReactionTo > REP_UNFRIENDLY` check in both
  directions.
  (2) `can_assist_spell`'s duel gate is NARROWER than upstream's. The port refuses only
  `in_duel_with(a, b)` — the opponent — where upstream (`Relations.cpp:491-494`) refuses whenever
  `duelArbiter` or `duelTeam` differ, which ALSO refuses an uninvolved bystander from healing either
  duellist. Reachable by any player standing near a duel, and not covered by this finding's original
  text, which predates the predicate existing.
  The `BOUNDED (by design)` marker has been removed from the heading and the self-authored
  "RESOLUTION (no code change)" block below is retained only for the record. Per
  `docs/porting/M4I_AUDIT.md:121-136`, a resolution written by the report that raised the finding is
  not a decision; the only permitted skips are that file's "Intentional divergences" section, which
  has exactly one entry. A YAGNI argument is not one of them.
- Original text, retained for the record — RESOLUTION (no code change): the concrete sub-gap — a beneficial spell landing on an enemy — is
  the spell-targeting slice's domain, where it is already gated by the symmetric `is_hostile` /
  `is_friendly` faction test that stands in for `CanAttackSpell`/`CanAssistSpell` (see
  `spells__Spell_FillTargetMap.md` F-notes and `spells__Spell_targeting.md`). The residue unique to
  this finding — a unified `CanAssist`/`CanCooperate`/`CanInteract` predicate refusing assist on an
  At-War or duel-team-mismatched *friendly* target — is a set of marginal duel/cross-faction-flag
  edge cases. Introducing a unified assist abstraction for those edges would be a speculative
  single-use abstraction (YAGNI / "prefer the concrete"); the common heal-a-groupmate / can't-heal-
  an-enemy path is already correct. Deliberately left as a documented bounded minor, not deferred
  work — reopen only if a concrete assist-on-an-enemy case surfaces that the targeting gate misses.

- C++: Relations.cpp:458-511 (`CanAssist`: rejects unselectable, `GetReactionTo < REP_FRIENDLY`,
  duel-arbiter/team and FFA cross-checks), 533-557 (`CanCooperate`), 586-608 (`CanInteract`).
- Rust: no symbol routes friendly-target spell gating through a `CanAssist` equivalent; beneficial-
  spell target selection (e.g. `lowest_hp_friendly`, world.rs:825) uses ad-hoc friendliness rather
  than the `GetReactionTo < REP_FRIENDLY` + PvP-flag-parity rules. `CanInteract`'s NPC-flag /
  ghost / reaction gate is partially reproduced in gossip/vendor handlers but not as the unified
  reaction-based check.
- Difference: A player could assist (heal/buff) a friendly-by-mask but At-War/duel-mismatched
  target that upstream `CanAssist` would refuse (the `duelArbiter`/`duelTeam` and one-sided-FFA
  rejections). Observable mainly in cross-faction-flagged and duel edge cases; the common PvE
  heal-a-groupmate case is correct.
- Suggested fix: when the reaction overlay from F1 lands, add a `can_assist` that mirrors the
  `< REP_FRIENDLY` + duel/FFA-parity gate and route friendly-target spell filters through it.
- Status 2026-08-02: **the duel gate is FIXED; `CanInteract` is not attempted and needs its own dispatch.**
  The duel half turned out richer than filed. `Relations.cpp:492-493` compares the PAIR and refuses on
  any mismatch, and reading the write sites is what determined the fix: `PLAYER_DUEL_ARBITER` is set on
  BOTH players at flag-plant (`SpellEffects.cpp:4309-4310`), while `PLAYER_DUEL_TEAM` (1/2) is set only
  when the duel goes LIVE (`Player.cpp:16698`, `UpdateDuelFlag`). So the pair refuses three cases and
  admits one: bystander-to-duellist in both directions (the arm that was missing), the two live
  duellists, but NOT the two duellists during the pre-start countdown, when both are `(arbiter, 0)`.
  `duel_identity(player) -> (ObjectGuid, u32)` replaces the `in_duel_with` refusal in `can_assist_spell`.
  RED via mutation back to `in_duel_with`: `a bystander must not heal a duellist`.
  `CanInteract` (`Relations.cpp:586-608`) remains: one predicate whose three parts — the
  `UNIT_NPC_FLAGS` test, the ghost / `VISIBLE_TO_GHOSTS` gate, and the SYMMETRIC
  `GetReactionTo > REP_UNFRIENDLY` check both ways — are spread across the gossip, vendor, mail,
  petition and stable handlers. Consolidating means touching every one of them in a single commit and
  re-deriving each ad-hoc gate against the shared predicate; a half-landed version would silently change
  who can talk to whom. It wants a dedicated dispatch with the handler list enumerated up front.

- Status 2026-08-02, second attempt: **`CanInteract` is now a single ported predicate and four of the
  five named handlers route through it; the fifth call site in the dispatch list is REFUTED.**
  `MapState::can_interact(unit, target)` (crates/world-core/src/world.rs, beside `can_assist_spell`)
  ports `Relations.cpp:586-608` in upstream's order: `UNIT_FLAG_UNINTERACTIBLE` (0x02000000) reject,
  `UNIT_NPC_FLAGS != 0` (creature-only — nothing else carries the field), the ghost /
  `CreatureTypeFlags::VISIBLE_TO_GHOSTS` (0x2) gate, then `GetReactionTo > REP_UNFRIENDLY` in BOTH
  directions. The per-service flag mask, the interaction distance and the alive/taxi/charm/shapeshift
  gates stay with each handler — they belong to `GetNPCIfCanInteractWith` / `CanInteractNow`, which
  this finding puts out of scope.

  **Handler table — each site's gate BEFORE, and what it gained.** (Enumerated before any edit, as
  the dispatch required.)

  | site | upstream entry point | gate before | gained |
  | --- | --- | --- | --- |
  | `pet_stable.rs::is_stable_master` | `HandleStableXOpcode` → `GetNPCIfCanInteractWith(STABLEMASTER)` | player alive + creature carries `STABLEMASTER` | `can_interact` |
  | `petition_ops.rs::valid_petitioner` | `HandlePetitionBuy/ShowList` → `GetNPCIfCanInteractWith(PETITIONER)` | creature carries `PETITIONER` + ≤ 5 yd | `can_interact` |
  | `world.rs::send_vendor_list` / `buy_item` / `sell_item` | `ItemHandler.cpp:482/602/704` → `GetNPCIfCanInteractWith(VENDOR)` | creature carries `VENDOR` (+ alive player on the list path) | `can_interact` on all three |
  | `gossip_state.rs::gossip_hello` | `NPCHandler.cpp:334` → `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_NONE)` | **none at all** — no flag test, no reaction test | `can_interact`, for a UNIT giver only (a gameobject giver is the other `CanInteract` overload and takes the GO-use path) |
  | `bot_ops.rs::bot_nearest_npc_with_flag` | `PlayerbotAI`'s own `GetNPCIfCanInteractWith` | nearest live creature with the flag within 5 yd | `can_interact` applied to the chosen candidate, matching upstream's "pick one, then ask" shape (it gives up rather than falling through to the next-nearest) |

  **REFUTED — `mail_ops.rs:27` (`valid_mailbox`) is not a `CanInteract` site.** A mailbox is a
  GAMEOBJECT, and `WorldSession::CheckMailBox` (`MailHandler.cpp:47-56`) goes through
  `Player::GetGameObjectIfCanInteractWith` (`Player.cpp:2467-2490`), which runs guid / `IsInWorld` /
  `IsTaxiFlying` / `UNIT_STAT_CAN_NOT_REACT_OR_LOST_CONTROL`, the type match, the distance and
  `IsSpawned` — and **never calls `CanInteract` at all**. Grepping the whole tree, `Unit::CanInteract`
  has exactly two direct callers, both in `QuestHandler.cpp` (`:62` unit questgiver, `:75` GO
  questgiver, for the quest-status query); every other path reaches it through `CanInteractNow`. So
  `valid_mailbox` was left untouched, and the `CanInteract(GameObject*)` overload
  (`Relations.cpp:566-577`) stays unported — it is reachable only from `HandleQuestgiverStatusQuery`,
  which is not in this slice.

  Tests (crates/world-core/src/world.rs):
  `interaction_needs_service_flags_a_living_body_and_a_reaction_that_is_mutual` pins all three parts
  — including a DELIBERATELY asymmetric faction pair (the NPC's enemy group covers the player's
  faction group, the player's enemy group is empty), which only the symmetric test can see — and
  `every_npc_service_handler_refuses_an_npc_that_is_hostile_to_the_player` walks the five handlers.
  RED, verbatim, with the second `reaction_to` conjunct deleted (i.e. the one-directional test the
  ad-hoc gates would have been given):
  ```
  FAIL world::tests::interaction_needs_service_flags_a_living_body_and_a_reaction_that_is_mutual
  FAIL world::tests::every_npc_service_handler_refuses_an_npc_that_is_hostile_to_the_player
  Summary 2 tests run: 0 passed, 2 failed
  ```
  GREEN with it restored.
  New harness seam this needed: `Dbc::push_faction_template(template, faction, faction_group,
  friend_group, enemy_group)` (crates/dbc/src/lib.rs) — an `empty()` store has no templates, and both
  `is_hostile`/`is_friendly` answer "unknown template = neither", so every faction relation read
  NEUTRAL and no test could tell a reaction gate from its absence. Precedent: `push_race`,
  `push_talent_tab`.
- Resolution: FIXED — `MapState::can_interact` ports `Relations.cpp:586-608` in order, and all five
  ad-hoc gates now route through it. The handler table was enumerated BEFORE editing, because a
  half-landed version silently changes who can talk to whom:
  `pet_stable.rs::is_stable_master` (was: alive + STABLEMASTER flag), `petition_ops.rs::valid_petitioner`
  (was: PETITIONER flag + 5 yd), `world.rs`'s `send_vendor_list`/`buy_item`/`sell_item` (was: VENDOR flag),
  `gossip_state.rs::gossip_hello` (was: **no gate at all**), and `bot_ops.rs::bot_nearest_npc_with_flag`
  (was: nearest live flagged creature within 5 yd).
- **One site REFUTED: `mail_ops.rs:27` is not a `CanInteract` site at all.** `CheckMailBox` goes through
  `GetGameObjectIfCanInteractWith` (`Player.cpp:2467-2490`), which never calls `CanInteract`. Tree-wide,
  `Unit::CanInteract` has exactly two direct callers, both in `QuestHandler.cpp` (`:62`, `:75`). Left
  untouched — routing it through the predicate would have been a divergence introduced by the fix.
  RED (the second `reaction_to` direction deleted — the SYMMETRIC check is the part most easily lost):
  both new tests fail.
- New seam: `Dbc::push_faction_template(...)`. An `empty()` store made every faction relation read
  NEUTRAL, so the predicate was untestable.

## F5: `reaction_to`'s duel arm reads a countdown duel as hostile [severity: minor]
Filed 2026-08-02 while testing `#F4`'s duel-gate fix. Adjacent to it but a separate predicate.
- C++: `Relations.cpp:221-222` requires **both duel teams non-zero AND a shared arbiter** before the
  duel makes two players hostile to each other.
- Rust: `reaction_to`'s duel arm returns `Hostile` from `in_duel_with` alone.
- Difference: `PLAYER_DUEL_TEAM` is only set when the duel goes LIVE (`Player.cpp:16698`), so during the
  pre-start countdown both duellists are `(arbiter, 0)`. The port reads them as hostile to each other
  where upstream reads the plain faction reaction — which affects everything keyed on reaction, not just
  assist.
- Reachability: every duel, for the length of the countdown.
- Suggested fix: require both teams non-zero and a shared arbiter, mirroring the `duel_identity` pair
  that `#F4`'s fix introduced.
- Owner slice: `crates/world-core/src/world.rs`.

- Status 2026-08-02: **fixed.** `reaction_to`'s duel arm now reads the
  `(PLAYER_DUEL_ARBITER, PLAYER_DUEL_TEAM)` PAIR through the existing `duel_identity`, exactly as
  `Relations.cpp:221-222` does: both teams must be non-zero AND the arbiters must match before the
  duel decides anything, and a shared arbiter with EQUAL teams reads `Friendly` (upstream's
  `thisTeam != unitTeam ? REP_HOSTILE : REP_FRIENDLY`, ported in full rather than collapsed to the
  hostile half). During the countdown both duellists are `(arbiter, 0)`, so the arm does not fire and
  the plain faction reaction stands.
  Test: `world::tests::a_duel_only_turns_its_two_players_hostile_once_the_countdown_has_finished`.
  RED, verbatim, with the arm mutated back to `in_duel_with`:
  ```
  thread 'world::tests::a_duel_only_turns_its_two_players_hostile_once_the_countdown_has_finished'
  panicked at crates/world-core/src/world.rs:72969:9:
  assertion `left == right` failed: during the countdown the duel is invisible to the reaction,
  which falls through to faction
    left: Hostile
   right: Neutral
  ```
  GREEN with the pair test in place; the live-duel half (teams 1 and 2, symmetric) is asserted too.
- Resolution: FIXED — `reaction_to`'s duel arm now reads the `(arbiter, team)` pair via the
  `duel_identity` helper `#F4` introduced, including upstream's `Friendly` branch for equal teams
  (`Relations.cpp:221-222`).
  RED: `left: Hostile / right: Neutral` — during the countdown the duel is invisible to the reaction,
  because `PLAYER_DUEL_TEAM` is only set when the duel goes live.

# Acknowledged divergences
- `dbc::is_hostile` / `is_friendly` (crates/dbc/src/lib.rs:1260-1308) faithfully port
  `FactionTemplateEntry::IsHostileTo` / `IsFriendlyTo` (DBCStructure.h:414-439): friend-list →
  enemy-list → group-mask precedence, full `[u32;4]` enemy/friend arrays (wow_dbc
  FactionTemplateRow.enemies/friends), and unknown-template = non-hostile / non-friendly. Provenance
  tags are accurate.
- `can_initiate_attack` (world.rs:7157) mirrors `Creature::CanInitiateAttack`'s
  `SPAWNING | UNINTERACTIBLE` flag mask (Creature.cpp:2270); the constants 0x2 / 0x02000000 were
  checked against Unit.h:470,490 and are correct. (The STUNNED/FEIGN_DEATH and CanAggro arms are
  handled by react-state / feign-death elsewhere in the aggro path.)
- Civilian/dishonor classification (world.rs:31033-31046) ports `IsCivilianForTarget` =
  `IsTrivialForTarget && IsEnemy` (Relations.cpp:692-703); `is_trivial_level` (combat.rs:608-622)
  reproduces `IsTrivialLevelDifference` (Formulas.h:240-269) bracket-for-bracket. Minor: the C++
  also gates on `IsPvP()` on the creature (Relations.cpp:699) and uses `GetLevelForTarget` for both
  level args; the Rust uses the template `civilian` flag and raw levels — behaviour-equivalent for
  real civilian NPCs (always PvP-flagged, fixed level).
- Same-faction inspect/trade gating via base `is_hostile` (world.rs:13396, 13553) is correct — those
  hinge on the team faction-group, which carries no reputation overlay.
- At-War core + auto-toggle shipped (migration 0030, world.rs:28700) — matches KNOWN.

# Deferred (tracked)
None. No "Missing — owners" note covers faction relations; faction relations are not a distinct
ledger row. The F1-F4 gaps are therefore untracked, not deferred.

# Out of scope
- `GameObject::GetReactionTo` (Relations.cpp:301), `DynamicObject`/`WorldObject` reaction overloads
  — not ported (GO owner-faction path used ad-hoc); per instructions, recorded not filed.
- `CanInteractNow` (Relations.cpp:617), `CanAttackSpell`/`CanAssistSpell` AOE gating, and the
  FogOfWar stealth/health/stats visibility helpers — not in slice / likely unported; acknowledged.
- `Unit::GetControllingPlayer` (Relations.cpp:72) — the charm/master PoV resolver is reproduced
  ad-hoc by `controlling_player`/`unit_faction`; not separately audited.

# Ledger & tag discrepancies
- Faction relations have no ledger row in UPSTREAM_SYNC.md and the reaction primitives carry no
  "ported"/"partial" completeness claim, yet the unit-to-unit `GetReactionTo` reputation overlay
  (F1) is materially absent. Recommend adding a ledger note that the reaction layer is mask-only
  (no At-War/forced-reaction/contested overlay) so F1 is tracked rather than silently assumed done.
- crates/dbc/src/lib.rs `is_friendly`/`is_hostile` provenance tags pointed at `Entities/Object.cpp`
  and `Globals/ObjectMgr`; the methods live in `Server/DBCStructure.h`. FIXED (both tags repointed
  to `Server/DBCStructure.h`).

# Coverage
- C++ symbols in slice: 13 (GetReactionTo×2, IsEnemy, IsFriend, CanAttack, CanAttackNow, CanAssist×2,
  CanCooperate, CanInteract, IsTrivialForTarget, IsCivilianForTarget, IsInGroup, + IsHostileTo/
  IsFriendlyTo, + GetFactionReaction×2). Mapped via tags/behaviour: IsHostileTo→dbc::is_hostile,
  IsFriendlyTo→dbc::is_friendly, CanAttack(partial)→can_player_attack+can_initiate_attack,
  IsCivilianForTarget→award_creature_kill_honor branch, IsTrivialForTarget→is_trivial_level,
  IsInGroup→group_rosters (not separately audited). No port: unit-to-unit GetReactionTo (with rep
  overlay), IsEnemy/IsFriend as named predicates, CanAttackNow flag layer, CanAssist, CanCooperate,
  CanInteract as unified reaction checks, FFA paths. CanAttackOnSight/InCombat/Serverside: not
  reachable as named symbols (folded into acquire_targets).
- Delegated (wow_srp/gtker): none — faction logic is hand-ported; the FactionTemplate row model is
  gtker wow_dbc (verified enemies/friends are [u32;4], faction_group/friend_group/enemy_group are
  FactionGroupKey).
- Tests run: `cargo test -p dbc` → 1 passed, 11 ignored (DBC-data-gated, incl. the only hostility
  test `a_faction_is_not_hostile_to_itself`, lib.rs:1477 — needs MANGOS_DATA_DIR). `cargo test
  -p world-core faction` → 2 passed (vendor-rep gate + a channel test; neither exercises
  hostility/reaction). No dedicated reaction/At-War/CanAttack-flag/civilian unit test exists in
  world-core — recommend adding mask-vs-At-War and CanAttack-flag-mask tests once F1/F2 land.
