# Ledger & tag drift (batch 1) — proposed doc/tag edits for human review

Collected from the batch-1 verifier reports. These are proposals — do not apply blind; each is a
fix to `docs/porting/UPSTREAM_SYNC.md` / `MAPPING.md` / `M4I_AUDIT.md` or a provenance tag, not a
behaviour fix (those live in the per-unit reports → /parity-fix).

## UPSTREAM_SYNC.md
1. **Stale table row** `| Mail / auction / trade | (future) | … | not started |` (line ~57): mail
   (migration 0025) and auction (0026) are implemented; trade was already done. Split into
   `Mail` *ported*, `Auction house` *ported*, and fold trade into the Social row. (flagged by
   `mail__MailHandler`, `auction__AuctionHouseMgr`.)
2. **ScriptDevAI content** row reads `not started` but ~12k loc is in `crates/content` → `partial`.
   (from COVERAGE.md.)
3. **XP / leveling** row (line ~51) is `ported` with no caveats, but `MaNGOS::XP::Gain` is only
   partially reproduced. Either land the missing terms or downgrade to `partial` + Missing-owners:
   trivial-difference gate, ExperienceMultiplier rate, damage-dealt-by-others split, 2.5× dungeon
   elite, `nearbyint` rounding, totem/pet/critter/no-XP-flag exclusions. (from `combat__Formulas_xp`.)
4. **Conditions** note (line ~226) lists "reputation ranks" under **Missing**, but
   CONDITION_REPUTATION_RANK_MIN/MAX are implemented (conditions.rs:140-141 + World::reputation_rank).
   Move reputation ranks → implemented. (from `conditions__Conditions`.)
5. **Threat** note over-claims "per-creature lists, who hurt them" — threat is restricted to PLAYER
   attackers; pet/guardian threat is dropped. Record as a known limitation (pets ship in M4.s).
   (from `combat__ThreatManager`.)
6. **Combat** note + `combat.rs:40-41` doc-comment call the glancing blow "~0.7 (0.6–0.9 midpoint)";
   the real 1.12 melee band is 0.91–0.99 at equal skill. Correct doc + code comment when fixed.
   (from `combat__Unit_CalculateMeleeDamage`.)
7. **Group loot** notes: "SMSG_LOOT_ALL_PASSED leaves the item free-for-all" is inaccurate (the slot
   stays round-robin-gated); and the start-roll path goes through the gtker vanilla model and drops
   the NBG need-gate / vote-mask byte. Note these as known gaps (or fix per the loot report).
   (from `loot__LootMgr_shared`.)

## M4I_AUDIT.md
8. Rows 101 / 137 / 133 are marked ★ "stat math implemented", but those auras are not read by
   `refresh_aura_modifiers` / `recompute_max_vitals`. The audit over-claims; mark them as
   apply-only-not-recomputed until fixed. (from `auras__SpellAuras_periodic`.)

## Provenance tags / code constants
9. `crates/world-core/src/auras.rs:70-72` `AURA_POWER_BURN_MANA = 64` is **mislabeled**: upstream
   `SPELL_AURA_POWER_BURN_MANA = 162`; value 64 is `SPELL_AURA_PERIODIC_MANA_LEECH`. The data row it
   targets (21056 Mark of Kazzak) does carry aura 64, so the number matches the data, but the
   name/const is wrong — rename to reflect aura 64 or re-point. (from `auras__SpellAuras_periodic`.)
10. `crates/world-core/src/combat.rs:417` `roll_partial_resist` doc says "quarters … (0–4)" — this
    naming encodes the /4-vs-/5 bug (the index is a 5-state outcome ÷5, not quarters). Fix doc with
    the code. (from `spells__Unit_SpellHitResult`.)
11. Stale test names/comments: `loot.rs:758 quest_entries_never_drop_without_a_quest_system` and
    `conditions.rs:337 unported_kind_fails_closed` (kind 5 IS now ported) — rename/refresh.

All provenance tags spot-checked in the audited slices were otherwise correct (combat agility
coeffs, auction/mail constants, spell-hit symbols).

# Ledger & tag drift (batch 2, 2026-06-14) — un-swept core gameplay

## UPSTREAM_SYNC.md — Combat note
- Over-claims "swing timing shipped": player swing interval is a fixed 2000 ms (ignores weapon
  speed) — `combat__Unit_AttackerStateUpdate` F2. Itemise as a tracked gap or fix.
- "facing shipped" is true only for the defensive roll table; the attacker-side front-arc swing
  gate (`HasInArc`) + BAD_FACING feedback are absent (AttackerStateUpdate F7).
- "Absorb pools shipped" — absorb is school-agnostic (no SCHOOL_ABSORB mask gate) — DealDamage F5.
- Durability: on-death loss implemented but applies to PvP deaths (DealDamage F1); per-hit + env
  durability missing (F3). Update note accordingly.
- `EnvironmentalDamage` (fall/drown/lava/fatigue) wholly absent (DealDamage F2) and unmentioned —
  add as a tracked gap.
- Rage generation from damage dealt/taken missing (DealDamage F4) — not in the note.

## UPSTREAM_SYNC.md — Movement note
- The "Missing" list omits fall damage (`Player::HandleFall`, F1), under-map void death (z<-500, F2),
  and `CMSG_MOVE_TIME_SKIPPED` handling (F3). Add them.

## UPSTREAM_SYNC.md — Entities / stat-derivation note
- HP/mana regen reads BASE spirit, not effective (gear/buff) spirit (`entities__Player_UpdateStats`
  F1) — untracked; record until fixed.

## M4I_AUDIT.md
- Row "10/103 MOD_THREAT/TOTAL_THREAT ★ threat multipliers" over-claims kind 103: it is a flat
  threat fadeout, not a multiplier, and is implemented as a percent (`auras__SpellAuras_handlers` F1).
- "crit/haste" wording over-implies a crit-aura path: MOD_CRIT_PERCENT (52) is not in the ≤12 table;
  crit derives from agility only. Haste (9/138) is implemented.

## Provenance tags (mis-labelled, harmless)
- `world.rs:13013` SKILL arm cites `Spell::EffectLearnSkill` but uses constant 118 (`EffectSkill`,
  a no-op); SKILL_STEP (44) unported (`spells__SpellEffects_misc` F1).
- `update.rs:1170` cites `game/Objects/Unit.cpp` for `SendAttackStateUpdate`; symbol is at
  `game/Entities/Unit.cpp:6105` (path drift).
- `world.rs:18171` comment says "RemoveSpellsCausingAura MOD_STEALTH"; reference is the broader
  `RemoveAurasWithInterruptFlags(AURA_INTERRUPT_FLAG_ATTACKING)`.

# Ledger & tag drift (batch 3, 2026-06-14) — targeting/lifecycle/environmental/inventory/quests

## UPSTREAM_SYNC.md — Combat / Movement
- The breath/fatigue/lava/slime **mirror-timer survival subsystem** (`Player::EnvironmentalDamage`
  drivers) has no owner/task anywhere. Add a "Missing — owners" line. Note the data limitation: the
  extractor folds client magma (0x10) and slime (0x20) MCNK bits into one `LIQUID_MAGMA`
  (bin/extractor/src/main.rs ~435-447; crates/terrain LIQUID_MAGMA "Magma and slime"), so slime and
  magma are indistinguishable — a re-extract is needed before slime damage can differ from lava.

## UPSTREAM_SYNC.md — Inventory
- "Equipped bags render as Containers but cannot store items yet" (lines ~90-91) is STALE — storing
  into equipped bags is fully supported now. Drop the clause.
- The inventory note does not flag the absent equip/limit gates (unique-equipped, MaxCount,
  BagFamily, RequiredSkillRank/Spell/Reputation, player dual-wield) — untracked, not deferred.

## UPSTREAM_SYNC.md — Quests
- Reputation rewards are claimed "shipped (M4.h)" but apply the RAW value (no level decline, rate
  config, or spillover) — the claim overstates fidelity. `QuestTemplate` omits maxlevel,
  requiredskillvalue, repobjective*, requiredmin/maxrep*, exclusivegroup, reputationspillovermask
  columns, so the SatisfyQuest skill/rep/exclusive-group gates and money/rep-objective completion
  preconditions are unimplemented (quests__Player_quest F1–F5).

## Provenance tags (mis-labelled, harmless)
- Several spell tags cite `Spell::prepare`; this build's entry is `Spell::SpellStart` → `Spell::Prepare`.
- `quests.rs` module doc tags `Player::*Quest*` wholesale but several SatisfyQuest gates are absent.

## spells__Spell_targeting
- world.rs cap comment ("nearest first, capped by MaxAffectedTargets") should note it intentionally
  departs from upstream `SCHEME_RANDOM` (F1).

---

# Batch 4 (2026-06-15) — un-swept core subsystems

These are proposed edits to UPSTREAM_SYNC.md / MAPPING.md / provenance tags, collected from the
batch-4 reports' "Ledger & tag discrepancies" sections. Human review before applying.

## gameobject__GameObject_Use
- KNOWN says start-open state is "honoured" under UseDoorOrButton; true on spawn/render only — the
  *use* path (F1) does not toggle a start-open door closed and implements only the open direction.
  Narrow the note until F1 is fixed.
- All audited constants/data-indices verified correct (GO_FLAG_IN_USE=0x01, door/trap/goober/chest/
  chair data indices match GameObject.h). No tag mismatch.

## ai__CreatureEventAI
- KNOWN claims the event surface is "0/1/2/4/6/9/11"; the runtime also implements 5/8/10/12/13/14/27/30.
  The partial-port note UNDER-reports the surface (F2/F3 concern events the note doesn't even claim).
- KNOWN says summons (32/56) are deferred "subsystem does not exist yet"; ACTION_T_SPAWN(12),
  SUMMON_ID(32), DESPAWN_GUARDIANS(56) are fully implemented. Deferral note is STALE.
- Module doc `ai.rs:9-10` lists 4 implemented actions; the switch implements ~22. Doc under-reports.
- All event/action constants verified against CreatureEventAI.h. No mismatch.

## ai__ScriptMgr_dbscripts
- "24 commands" claim is accurate (24 arms). But F1–F3 (inverted MODIFY_NPC_FLAGS, collapsed door
  open/close, DESPAWN_GO guid misread) are untracked divergences — the M4.n "24 commands [done]"
  overstates fidelity for those three arms.
- TAG: the parity-bearing execution lives untagged in `world.rs::run_script_step` (@15704) with only
  a prose comment; the real upstream symbol is `ScriptAction::ExecuteDbscriptCommand`
  (DBScripts/ScriptMgr.cpp). Add the symbol to the tag. `dbscripts.rs` carries the store-only tag.

## linking__CreatureLinkingMgr
- KNOWN "FLAG_FOLLOW NOW IMPLEMENTED ... closes that deferral" overstates: forward master-respawn
  follow is wired, but slave-own-respawn reverse follow (F1) and formation geometry (F2) are not.
- TAG/comment: `linking.rs:36` still says FOLLOW is "deferred to the pathfinding slice" — stale,
  contradicts the wired forward path.
- All `flag::*` constants match CreatureLinkingMgr.h bit-for-bit. LINKING_FLAG_INVALID=0x8000
  intentionally unported (validation only, F5).

## pools__PoolManager
- No discrepancies. Map-locality is a documented architecture translation (ADR 0001); the C++
  cross-map Despawn/ReSpawn branch collapses away losslessly under the per-map model. `top_pool`
  tag (IsPartOfTopPool) correct. Load-time warnings have tracing::warn! equivalents. PARITY.

## game_events__GameEventMgr
- Four observable ApplyNewEvent/UnApplyEvent side-effects are unported AND unmentioned in KNOWN —
  add to "Missing — owners": (1) event 987 weekly-restart special-case (triggers ShutdownServ RESTART);
  (2) event-announce world text (SendWorldText LANG_EVENTMESSAGE under EVENT_ANNOUNCE); (3)
  IsActiveHoliday/IsHolidayActive (the `holiday` column is not loaded); (4) OnEventHappened instance-data
  hook. (1) is the only behaviorally notable one if a row 987 ever exists.
- All provenance tags + schedule_type constants verified. No mis-tag.

## world_state__WorldState
- KNOWN says SI is "complete end-to-end + persistent"; F1 (worldstate values never broadcast to the
  client — CRITICAL) contradicts "end-to-end", and F3 (in-progress attacks not persisted) contradicts
  "persistent". Migration 0019 header documents a `phase2Tier` persistence field that does not exist in
  the AQ model (F2) — comment overstates what is stored.
- KNOWN says AQ War Effort is "complete + persistent"; the stage logic is, but the caravan GO machinery
  (F2) and client UI (F1) are not. Qualify "complete" to the state machine, not the full event.
- All tags + constant values verified against WorldState.h / WorldStateDefines.h / scourge_invasion.h.

## chat__ChatHandler
- KNOWN lists party/raid/guild/officer chat under "Missing"; they are IMPLEMENTED (KNOWN already hedged
  "verify"). Drop from Missing.
- KNOWN lists "AFK/DND flags" as Missing; the toggle + auto-reply ARE implemented (set_away,
  world.rs:19275). Only the chat-line tag (F3) and update-vs-toggle branch (F2) are incomplete. Update
  to "partial".
- "GM tags" confirmed still Missing (F3).
- All chat.rs/world.rs upstream tags + opcode constants verified. No mis-tag.

## npc__NPCHandler
- KNOWN "buyback timestamps a constant 30h" is STALE — now computed `now - login + 30h`
  (world.rs:5817-5829). Update.
- KNOWN's hedge on vendor restock + POI/script gossip actions — confirmed DONE; drop the hedge.
- TAG GAP: no source file in the slice carries a `// upstream: .../NPCHandler.cpp [Symbol]` tag;
  provenance is prose-only (e.g. `upstream: Player::PrepareGossipMenu`). `rg "upstream:.*NPCHandler"`
  returns nothing — the path-fragment locator form is absent for this subsystem. Consider adding it.

## groups__Group
- UPSTREAM_SYNC:52 lists markers under "complete"; markers are NOT persisted (groups.rs:420-421
  "Transient") whereas C++ persists icon1..icon8 (Group.cpp:159). Add a one-line qualifier: markers
  don't survive restart. (Minor, intentional.)
- Loot-roll/round-robin/gold-split live in world.rs/loot.rs not groups.rs; ledger already maps
  LootMgr.cpp for this row, so no tag is wrong. Recorded for navigability.
- All constants spot-checked correct.

## guilds__Guild
- UPSTREAM_SYNC:52 "complete bar the event log" + explicitly "guild+officer chat done": F1 (cross-faction
  invite gate) and F2 (ignore suppression on guild/officer chat) are real upstream behaviors that are
  ABSENT and listed nowhere as deferred — untracked gaps in a "complete" claim. UPSTREAM_SYNC:743 added
  ignore suppression for whisper/who but didn't extend to guild chat. Implement or note as partial.
- All provenance tags + rank-rights constants verified.

## trade__TradeHandler
- Marked `ported`, but `Item::CanBeTraded` enforcement (F1 — a core anti-cheat gate) is ABSENT and the
  `initiate_trade` state guards (F2) are incomplete. Add a "Missing — item tradeability gate + initiate
  state guards" sub-note, or close the findings before the claim stands.
- All tags + constants (TRADE_DISTANCE=11.11, slot counts, status codes) verified correct.

## petition__PetitionsHandler
- Marked `ported`, but the turn-in result-code bug (F1 — CRITICAL, wrong wire codes) and the showlist
  field gap (F2) mean the wire surface is not byte-faithful. Don't claim unqualified "ported" while
  turn-in codes are wrong.
- The in-source comment world.rs:29155-29156 documents the WRONG remapping (Ok=0/AlreadySigned=1/
  AlreadyInGuild=2); C++ PetitionTurns is 0/2/4. Correct alongside the F1 fix.
- Petition constants (GUILD_CHARTER=5863, COST=1000, DISPLAY_ID=16161, MIN_SIGNATURES=9) verified.

## auth__AuthSocket
- UPSTREAM_SYNC:28 marks Auth `ported` with NO partial-port note, but reconnect (F1), ban enforcement
  (F2), version gating (F4), the crc_salt constant (F3), realm security filtering / character counts
  (F5), and the connection timeout (F6) are all absent. Downgrade to `partial` with a Missing-owners
  list, or close the gaps.
- DB columns `account.locked`, `account.failed_logins`, `realm.character_count`,
  `allowed_security_level` exist but are dead (only `failed_logins=0` reset). No ip/account ban tables.
- TAG: srp.rs:3 tags the SRP adapter correctly, but the wire-assembly + dropped handlers in
  bin/realmd/src/server.rs are file-tagged only (server.rs:3); the missing symbols have no
  negative-space marker.

## character__CharacterHandler
- UPSTREAM_SYNC:34 `ported` is mostly accurate for enum/create/delete happy-path, but: (a) BuildEnumData
  equipment block is 5 bytes short per char (F1); (b) rename is unported and unmentioned (F8); (c)
  several create-time validations (min-name, faction, disabled-by-faction, appearance) + delete guards
  (guild-leader, loaded) are unported (F3-F7). Narrow the note to "enum/create/delete happy path" or
  downgrade to `partial` with a Missing-owners list.
- character.rs:3-9 / :351 tags verified accurate. AT_LOGIN_*/PLAYER_FLAGS_GHOST/HIDE_* constants match
  headers. The F2 wire-byte mismatch lives in the gtker crate's WorldResult enum, not a repo-local tag.

---

# Batch 5 (2026-06-15) — remaining spell/aura/combat math

Collected "Ledger & tag discrepancies" sections (proposed UPSTREAM_SYNC/MAPPING/tag edits — human review).

## combat__Unit_SpellDamageBonus
- M4I_AUDIT.md table row "| 22 | MOD_RESISTANCE | 12 | ✔ |" — id 22 is indeed MOD_RESISTANCE
  in 1.12; correct. But the spell-bonus percent auras (79 MOD_DAMAGE_PERCENT_DONE,
  87 MOD_DAMAGE_PERCENT_TAKEN, 136 MOD_HEALING_DONE_PERCENT, 118 MOD_HEALING_PCT) do not
  appear as their own rows; they are not classified anywhere, so F2's gap is untracked.
- world.rs:14301 / :14523 doc comment and the constant name `MOD_HEALING = 115` claim this
  is the heal-done benefit "upstream: Unit::SpellHealingBonusDone". The tag points at the
  Done function but the constant is the value the *Taken* function uses (115); the Done
  function uses 135. Tag/constant mismatch (the F1 defect).
- spells.rs:310-314 doc tags `bonus_coefficient` as `upstream: SpellEntry`
  (`effectBonusCoefficient`), but the value is computed by formula, not read from that field.
  The tag overstates fidelity (F3). The 1.12 `effectBonusCoefficient` lives in the world DB
  `spell_dbc` table, not the client DBC the comment implies.
- Constants verified against CPP_ROOT: aura ids 13/14/115/118/135/136/79/87/168/174/180 all
  read from SpellAuraDefines.h at baseline; `0.0375` level-penalty constant and the
  `3500`/`15000`/`1500..7000`/`0.95`/`30000` formula constants verified against Unit.cpp:2821
  and SpellMgr.cpp:174-331. The only value-level defect found is the 115-vs-135 aura id (F1)
  and the missing 30000 cap (F4).


## combat__Unit_MeleeDamageBonus
- UPSTREAM_SYNC.md Combat note (line ~126-129) lists "weapon damage with AP"
  as shipped but does not enumerate the melee bonus-aura arms as either done or
  "Missing - owners". F1-F3 are therefore *untracked gaps*: the white-swing
  bonus path is a reduced subset of `MeleeDamageBonusDone/Taken` and the ledger
  neither claims those arms nor defers them.
- M4I_AUDIT.md:72 marks `MOD_ATTACK_POWER` (99) done with a check. The aura
  *handler* exists and feeds the paperdoll (world.rs:14994), but the swing
  damage path bypasses it (F2). The audit's "done" is true for the character
  sheet, misleading for actual damage.
- Tag attribution (minor): the off-hand halving at world.rs:19390 is tagged
  "the OFF_ATTACK halving in Unit::MeleeDamageBonusDone". Upstream does the
  off-hand 0.5 via `UNIT_MOD_DAMAGE_OFFHAND` (TOTAL_PCT) in CalculateMinMaxDamage
  / GetModifierValue, not inside MeleeDamageBonusDone (which only does the
  OFF_ATTACK pct for *non*-weapon-based spells, :7787-7788). Behavior is
  correct; the citation points at the wrong function.


## combat__Unit_SpellCrit
- **Untracked gap (feeds doc update).** Neither the Spells/auras note
  (UPSTREAM_SYNC.md:95-104) nor the Combat note (lines 126-138) lists "spell
  crit roll / ×1.5 spell crit multiplier / crit-chance auras" under
  "Missing — owners". The Combat note's only crit-adjacent "Missing" entry is
  "weapon-skill crit/cap refinements" (line 138), which is melee. M4.p
  (UPSTREAM_SYNC.md:102, the hit/resist + procEx slice) is described as
  shipped, and the procEx machinery it added does drive
  `PROC_EX_CRITICAL_HIT` from melee — but the spell-cast proc sites still pass
  `PROC_EX_NORMAL_HIT` unconditionally, so the procEx gate can never observe a
  spell crit. Recommend adding an explicit "Missing — owner" entry for spell
  crit to the Spells/auras ledger note.
- No provenance tags point at the spell-crit C++ symbols (correctly — nothing
  is ported), so there are no mis-tagged constants to report for this slice.
  All five crit-aura ids and `SPELL_HIT_TYPE_CRIT = 0x02` were value-verified
  against `SpellAuraDefines.h:187/192/206/298/314` and
  `SharedDefines.h:464` per the constant-distrust rule.


## combat__Unit_stat_modifiers
- UPSTREAM_SYNC Combat note "player armor = agility×2 + worn gear" is accurate (verified
  `victim_armor`/`UpdateArmor`).
- The KNOWN claim that "the BASE/TOTAL stat modifier slots are shipped" is accurate for the **displayed**
  stat/armor/resistance fields and for the **flat** AP/damage feed, but the percent slots are additive not
  multiplicative (F2), the `UNIT_MOD_DAMAGE_* TOTAL_PCT` and `MOD_ATTACK_POWER_PCT` slots are absent (F3),
  and the `UNIT_MOD_ATTACK_POWER TOTAL_VALUE` slot does not reach the server-side damage roll (F1). These
  are untracked completeness gaps under the "partial" ledger surface, not documented deferrals.
- No provenance-tag/constant mismatches found. AP per-class formulas, the `/14.0`, agility×2, and the
  stat-index→`UnitMods` mapping (0 str … 4 spi) all match the upstream values at the cited lines.


## spells__SpellEffects_summon_teleport
- M4I_AUDIT.md line 61: `| 5 | TELEPORT_UNITS | — | ✔ |` overstates coverage — only the `TARGET_HOME_BIND` subset is implemented (F2). Recommend downgrading to a partial note scoped to hearthstone/home teleports.
- M4I_AUDIT lists effects 28/29/41/98 nowhere (expected — the audit is scoped to ≤12 class spells, which don't use them). But because LEDGER_STATUS=partial and these handlers are named in the audited slice yet undispatched, they are untracked gaps (F3); UPSTREAM_SYNC.md should name an owner/task or the audit scope note should explicitly exclude them.
- Provenance tags in scope are accurate: `summon_guardian`/`summon_totem`/`charge_to`/SendEvent arms point at the correct C++ symbols. BASE_CHARGE_SPEED tag (update.rs 2109) verified against Unit.h semantics (27 yd/s).


## spells__SpellEffects_item_enchant
- EffectProspecting does not exist in the Classic reference (no symbol in
  SpellEffects.cpp). The slice listing it is spurious; nothing to port.
- EffectEnchantHeldItem (92), EffectDisEnchant (99), EffectFeedPet (101),
  EffectSummonChangeItem (34) are present in the C++ but unimplemented in the
  port and **not** claimed shipped by KNOWN. They are outside the partial
  port's audited surface (none is exercised by the level-≤12 spell set the
  M4.i audit scopes), so they are absences rather than divergences. Flag for
  the ledger only: these four item-side effects have no provenance tag and no
  named owner/task; if any future content needs them (e.g. disenchant/feed-pet
  professions, conjured-item refresh) they should be tracked explicitly rather
  than relying on the M4.i scope note.
- All provenance tags inspected in this slice point at the correct C++ symbol
  (EffectCreateItem, EffectEnchantItemPerm/Tmp, EffectDuel, EffectOpenLock,
  SendItemEnchantTimeUpdate). No mis-tagged constants found; every constant
  (22, 25, 0x40, 0x1EB, slot indices) was checked against the upstream header
  line and matches.


## spells__SpellEffects_dispel_threat
- EffectDispel ignores the dispel-type mask: ALREADY FILED as F2 in
  `reports/parity/spells__SpellEffects_misc.md` (`world.rs` `dispel()`, `let _ = dispel_type`).
  Re-confirmed still present at `world.rs:14234-14236`: `dispel_type` is discarded and candidates are
  filtered by polarity only. The per-aura `Dispel` type needed to build the mask
  (`GetDispellMask`/`IsDispellableByMask`, `SpellMgr.h:1508` / `SpellAuras.cpp:5810`) is NOT stored on
  `ActiveAura` (`auras.rs:84-103` has no dispel field), so a fix requires adding it. NOT re-counted
  here — pointer only.
- EffectInterruptCast school-lockout absent: filed as batch-2 F3; pointer only.
- The threat-effect arm is tagged `upstream: Spell::EffectThreat`; the dummy/script dispatch arms cite
  the right handlers. No mis-tags found in this slice. (Contrast batch-2 F1's SKILL mis-tag, which is
  outside this slice.)


## auras__SpellAuras_stat_mods
- M4I_AUDIT.md row "124/127 RANGED_AP variants | ★ with ranged attacks": no ranged
  auto-attack / auto-shot damage routine exists, and nothing consumes the ranged
  attack-power field. `HandleAuraModRangedAttackPower`(124) writes
  `UNIT_MOD_ATTACK_POWER_RANGED TOTAL_VALUE` in C++ (Unit.cpp:3994) with a wand-user gate;
  the port has no `UNIT_MOD_ATTACK_POWER_RANGED` consumer (ranged abilities reuse the melee
  AP path). The ★ "implemented" claim overstates the surface — effectively a no-op aura
  today. Low impact; flag for the ledger, not a code fix.
- Kinds 79 (`MOD_DAMAGE_PERCENT_DONE`) and 87 (`MOD_DAMAGE_PERCENT_TAKEN`) are real C++
  multipliers in `SpellDamageBonusDone`/`MeleeDamageBonusDone` (Unit.cpp:7320/7775) but
  appear in neither the M4.i audit table nor the consumption paths. Outside the ≤12 set, so
  untracked gaps rather than divergences of implemented behavior — note for ledger
  completeness.
- Kind 80 (`MOD_PERCENT_STAT`, BASE_PCT) and the BASE_PCT slot generally are not modeled in
  the stat recompute (only TOTAL_VALUE via 29 and TOTAL_PCT via 137). Not in the ≤12 set;
  untracked. If a BASE_PCT stat aura is ever ported, the recompute's flat-then-pct telescope
  (world.rs:14962) would need the base-pct factor inserted before TOTAL_VALUE to match
  `GetTotalStatValue` (Unit.cpp:9395-9398).


## auras__SpellAuras_control
- M4I_AUDIT.md rows MOD_CONFUSE (5) "creature targets wander" and MOD_FEAR (7) "creature targets flee" overstate the implementation: creatures receive no CC movement at all (F1). The row text should be corrected or the behavior implemented.
- M4I_AUDIT.md / UPSTREAM_SYNC.md mark MOD_SHAPESHIFT (36) "✔ (M4.g)"; the implementation is visual-stance-only (F3). Either downgrade the claim or finish the handler.
- M4I_AUDIT.md does not flag the AURA_STATE_FROZEN coupling of frost stun/root (F2); the FROZEN aura-state is simply absent though `caster_aura_state` gating exists.
- Aura-kind constants in crates/world-core/src/auras.rs are tagged `upstream: SpellAuraDefines.h`; values spot-checked against the upstream dispatch table (SpellAuras.cpp:63-252): CONFUSE 5, FEAR 7, STUN 12, PACIFY 25, ROOT 26, SILENCE 27, DECREASE_SPEED 33, SHAPESHIFT 36, TRANSFORM 56 — all correct. UNIT_FLAG bits in `refresh_cc_state` (STUNNED 0x40000, CONFUSED 0x400000, FLEEING 0x800000, SILENCED 0x2000, PACIFIED 0x20000) match Unit.h.


## auras__SpellAuras_immunity_misc
- `HandleAuraModSchoolMaskDamageFromCaster` and `HandleSpellMagnet` named in the
  dispatch prompt's slice **do not exist as handlers in this 1.12 branch**:
  `SPELL_AURA_SPELL_MAGNET` (96) dispatches to `HandleNoImmediateEffect`
  (`SpellAuras.cpp:157`, implemented in `Unit::SelectMagnetTarget`), and the
  SchoolMask-damage-from-caster aura is a later-expansion addition with no 1.12
  handler. Not a code finding — slice-definition drift only. Neither is
  implemented in Rust, which is correct for 1.12.
- `HandleModPossessPet` (:2258), `HandleAuraModDmgImmunity` (:3046),
  `HandleAuraModScale` (:2182), `HandleFeignDeath` (:2382), `HandleInvisibility`
  (:2626), `HandleModStealthDetect` (:2616), `HandleModSpellDamagePercentFromStat`
  (:3508): none have an `upstream:` tag anywhere in `crates/`/`bin/` and none are
  implemented. All are absent from the M4.i ≤12-spell aura table (kinds 40/61/66/
  128/18/17/174 do not appear), so the ledger is internally consistent — these
  are genuinely out of the implemented surface, not untracked gaps. No ledger
  fix required; recorded so the next milestone that adds e.g. Feign Death (Hunter,
  level 30) knows these handlers are greenfield.
- `school_immune` (`world.rs:30892`) tag `upstream: Unit::IsImmuneToDamage` is
  accurate for the *query* but the C++ apply-side side effects
  (`HandleAuraModSchoolImmunity`) are not tagged anywhere — see F2/F3.


## spells__Spell_cast_cost
- `vanilla.spell_threat` load (spells.rs:630) silently drops the `ap_bonus` column present in
  the upstream `SpellThreatEntry` (SpellMgr.h:1757-1762); the `ThreatMod` model has no
  ap_bonus field. Feeds F3 and a schema-vs-model doc note.
- M4.i ledger ("per-spell + category cooldowns with item overrides", UPSTREAM_SYNC.md:92-94)
  is accurate for the insertion mechanics but does not flag that SPELLMOD_COOLDOWN /
  SPELLMOD_GLOBAL_COOLDOWN are not applied to cooldowns/GCD even though M4.q ships
  talents/spellmods — F1/F2 are untracked gaps relative to that claim.
- The named cost symbols carry almost no provenance tags: only spells.rs:857 tags
  CalculatePowerCost. TakePower/CheckPower/TakeReagents/TakeCastItem/AddCooldown/AddGCD are
  mapped by inline `upstream:` comments at the call sites, not symbol tags — locating them
  required call-site search, not `rg "upstream:.*Symbol"`. Not a behavioral finding but worth
  a tagging pass.


## spells__Spell_prepare_finish
- The M4.i spells note (UPSTREAM_SYNC.md:92-104) claims the cast pipeline is shipped
  ("validate/price/GCD/cast bar/instant") and lists its Missing items, but never mentions
  projectile **travel-time / `IsDelayedSpell` / `handle_delayed`** as deferred. F1 is an
  untracked completeness gap — the note should add it to "Missing — owners".
- The note does not record that **triggered casts share the player cast path** and thus
  over-send CAST_RESULT/SPELL_GO (F2). Either fix the code or ledger the limitation.
- Provenance tags in this slice are accurate: `execute_cast`'s
  `SendCastResult(SPELL_CAST_OK)` precedes `SendSpellGo` tag (world.rs:14790) and the
  `spell_start`/`spell_go` `upstream:` tags point at the correct `Spell::SendSpellStart`/
  `SendSpellGo` symbols. No mis-tagged constants found (cast-flag bit usage — unknown2/9/7 —
  matches Spell.h:48-56; AMMO 0x20 simply unused).


## spells__SpellMgr_bonus_coeff
- KNOWN / `[[parity-remaining-slices]]` records "spell-power coeffs computed not imported …
  computed from the cast-time formula rather than the spell_bonus_data table" as if it were a
  faithful choice. It is not faithful for *this* baseline: classic dropped `spell_bonus_data`
  and moved to the imported `spell_template.EffectBonusCoefficient1..3` columns
  (`z2817_01_mangos_spell_template.sql`), and the live path uses the column with a hard
  `coeff == 0 ⇒ no benefit` rule. The note should be reclassified from "intentional
  translation" to "open divergence" (F1).
- The transpiled `vanilla.spell_template` schema is missing the
  `effectbonuscoefficient1..3` and `effectbonuscoefficientfromap1..3` columns that exist in
  the upstream table; the 1:1 schema transpile is incomplete for this table.
- `is_offensive`'s doc comment does not claim to be `IsPositiveSpell`, but two call sites use
  it where the reference would call `IsPositiveSpell`/`IsPositiveEffect` for the buff/debuff
  split. Worth a comment cross-referencing the simplification so a future reader does not
  treat it as a faithful positivity oracle.
- The `is_binary` doc tags `upstream: IsBinarySpell` and `IsSpellEffectDummy` /
  `IsSpellEffectTriggerSpell`; all three tags point at the correct `SpellMgr.h` symbols
  (verified). No tag-value mismatches found in this slice (the AoE target id set and the
  damage-effect id set were value-checked against `SpellTargetDefines.h` /
  `SpellEffectDefines.h`).


## entities__Creature_stats
- UPSTREAM_SYNC.md:79-81 (Entities note) states "creature combat stats, loot ids,
  ranks" are live without carving out that creature **health, mana, and armor**
  still use the legacy template columns rather than the class-level-stats path the
  C++ default takes. The note overstates completeness for the stat slice. Suggest
  amending to: "creature melee damage + strength derive from
  creature_template_classlevelstats; health/mana/armor and level randomization
  still pending (see F1–F4)."
- Provenance tags on `resolve_creature_stats` / `class_level_melee_damage` cite
  `Creature::SelectLevel` accurately for the damage path. No mis-pointed tags
  found. The struct doc on `ClassLevelStats` (`entities.rs:474-478`) is honest
  that only the damage fallback is modelled, but the surrounding loader does not
  surface that health/mana/armor never consult the class table.
- The schema (`crates/db/migrations/vanilla/0001_initial_schema.sql:642-657`)
  already carries `basehealthexp0`, `basemana`, `basearmor` and
  `creature_template.healthmultiplier/powermultiplier` (lines 491-492). The data
  is present and loadable; only the Rust derivation is missing — fixable without a
  migration.


## spells__UnitAuraProcHandler
- **Cooldown set on roll-pass vs on proc-success.** C++ applies `spellProcEvent->cooldown` to the
  holder only after the proc actually fired and succeeded (`ProcDamageAndSpellFor` cpp 503-504,
  and `TriggerProccedSpell` cpp 722-723). Rust inserts the cooldown immediately after the chance
  roll passes (world.rs:19696-19703), before the cast. For the implemented kind-42 trigger-spell
  auras the cast cannot return FAILED (no per-spell FAILED conditions are modelled for them), so
  the two orderings coincide; flagging only so a future port of the FAILED-returning dummy arms
  re-checks placement. Not a code-fix today; a note for when those handlers land.
- **`HandleRemoveByDamageChanceProc` rows in the proc table (aura 7/26/60) are auras the M4I
  ledger marks implemented as state auras** (root/fear), but their *break-on-damage proc* is not
  modelled. M4I rows 7 "MOD_FEAR ★ creature targets flee" and 26 "MOD_ROOT ★ root state" describe
  the apply side only; the proc/break side is silently absent. Suggest the ledger note for
  fear/root mention the missing damage-break proc so it is not mistaken for complete.
- Provenance tags spot-checked and correct: world.rs:19605 `Unit::ProcDamageAndSpellFor`,
  world.rs:15868 `createProcExtendMask`, world.rs:15627 `Unit::ProcSkillsAndReactives`,
  world.rs:19773 `HandleDummyAuraProc` SoR arm, auras.rs:60 `HandleProcTriggerSpellAuraProc`,
  auras.rs:390 `Aura::DropAuraCharge`. All point at the right symbol/file.


---

# Batch 6 (2026-06-15) — proposed UPSTREAM_SYNC / note edits (NOT applied)

- **Combat row**: add to "Missing — owners" that (a) **DoT/periodic magic damage does not roll partial
  resist** (only direct school damage does) — `combat__Unit_CalcAbsorbResist` F1; and (b) the
  **`SMSG_SPELLNONMELEEDAMAGELOG` combat-log is built pre-absorb with `absorbed_damage` hardcoded 0**
  (health change correct, displayed number wrong) — F2. Both currently untracked.
- **Inventory/Entities row (STALE correction)**: the batch-2 note "combat-attrition durability loss
  noted as not-yet (only death loss)" is **stale** — per-hit durability loss IS implemented
  (`world.rs:20268-20277`, 0.5% roll over equip slots 0..=18). Mark per-hit durability done.
- **Item dynamic fields**: add a "Missing — owners" entry for **`Item::UpdateDuration`** (temporary/
  conjured items never expire) and note that per-instance **soulbound flag** and **spell-charge
  persistence** are blocked on three `vanilla.item_instance` columns: `flags`, `charges`, `duration`.
- **Maps/visibility row**: add that `MapState::refresh` latches the per-observer visible-set from the
  raw candidate list without confirming each create packet was actually emitted, and the
  `!previously.contains` guard then suppresses retries — the candidate root cause for the reported
  asymmetric non-stealthed-player visibility bug (memory: server-visibility-bug-menethil).
- **Provenance tag**: `auras.rs:450` / `world.rs:20676` tag reads `Unit::CalculateAbsorbAndResist`;
  the 1.12 symbol is `Unit::CalculateDamageAbsorbAndResist` — correct the tag text.
- Per-unit reports carry their own detailed "Ledger & tag discrepancies" sections; the above are the
  cross-cutting doc edits for human review.

# Batch 10 (2026-06-15) — proposed UPSTREAM_SYNC edits (NOT applied)

- **New row: open-world PvP flagging** — UPSTREAM_SYNC has no PvP row (the
  `entities__Player_pvp_flagging` audit was an untracked gap). Add a row, status now
  **ported**: `crates/world-core::{entities,world}` ← `Player::UpdatePvP/UpdatePvPContested`,
  `Unit::SetPvP/SetPvPContested`. Scope: `PvpInfo` state, the 5-min PvP + 30-s contested drop
  timers (PvP timer freezes on combat/enemy-area/PVP-desired; contested freezes on combat only),
  `UNIT_FLAG_PVP` / `PLAYER_FLAGS_CONTESTED_PVP` / `PVP_DESIRED`, and the edges: PvP combat-engage,
  `CMSG_TOGGLE_PVP`, enemy-capital zone, teleport/GM clear, and login re-apply from PVP_DESIRED.
  Out of scope (note as Missing — owners): the honor/RP weekly-decay economy, FFA-PvP
  (`PLAYER_FLAGS_FFA_PVP`), and BattleGround capture-point / flag-carrier hooks (the two BG bools
  are intentionally omitted from the freeze rather than kept always-false).
- **MiscHandler row**: `CMSG_TOGGLE_PVP` (F3) is now handled (routed through the PvP subsystem);
  the still-open MiscHandler items are F1 logout 20s timer, F2 resurrect-response, F5 logout-cancel.

---

# Batch 13 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md edits

These are proposals for human review; the porting docs are not edited directly.

- **Weather row** (`UPSTREAM_SYNC.md`): the note said "ported" but omitted the SetWeather /
  permanent-weather / `.wchange` gap (weather__Weather F1). Now implemented (commit fde161c) — the
  note can be updated to mention "+ forced/permanent weather via SetWeather and the .wchange GM
  command". The script-driven storm weather (Ossirian, scourge necropolis) remains a tracked omission
  under the **WorldState** row, now unblocked by this fix.

- **Addons row** (`UPSTREAM_SYNC.md`): the note said "per-addon CRC check" but the check used the
  misaligned legacy constant 0x1c776d01 and so mismatched every stock addon (addons__AddonHandler F1,
  fixed 8fe1aa2 → 0x4C1C776D). The provenance tag pointed at the legacy `BuildAddonPacket` symbol,
  whose reader is field-misaligned; the authoritative 1.12 value is the Anticheat module's
  `correctModulusCRC` (MAPPING.md do-not-port) / the typed crate's documented wire value. Tag/comment
  now explain the alignment so the constant is not "corrected" back.

- **GM tickets row** (`UPSTREAM_SYNC.md`): the "partial" note is accurate; gmticket__GMTicketHandler
  was PARITY on wire/scope with only behavioral gaps (squelch, queue-stat floats, length guard), all
  fixed (11fb461). No ledger edit needed beyond noting the squelch + length validation are now present.

# Batch 14 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md edits

These are proposals for human review; the porting docs are not edited directly.

- **PvP honor row** (`UPSTREAM_SYNC.md`): the note claimed the subsystem complete bar the (now
  closed) repeat-kill divergence. The sweep found the weekly maintenance ignored the `MinHonorKills`
  standing threshold (honor__Formulas F1, fixed 282c724) — sub-threshold characters skewed the RP
  breakpoints and wrongly earned RP. Also surfaced a latent **lifetime_hk double-count**: `save_honor`
  persists the live-incremented `lifetime_hk` and the maintenance adds `this_week_kills` again. Left
  unchanged (no report, unaudited) — proposed as a future sweep target. The maintenance-source hint in
  MAPPING/UPSTREAM (`Tools/HonorMaintenancer.*`) is stale for baseline 2137d99: the weekly maintenance
  lives in `ObjectMgr.cpp` (`LoadStandingList`/`DistributeRankPoints`); `Formulas.h` holds the math.

- **Outdoor PvP row** (`UPSTREAM_SYNC.md`): the note called the honor-CP reward "the ONLY remaining
  gap." The sweep found three more (outdoor_pvp__OutdoorPvP, fixed 17bc7d7): the capture-point filter
  ignored `CanUseCapturePoint` (F1), the EP DB event-script ran without the `eventHandled` gate (F2),
  and the EP per-tower defense message was never broadcast (F3) — plus SI not excluding GMs (F4). NOTE
  the report's F2 "concrete" Eastwall example was INVERTED: upstream summons the soldiers when
  Northpass is NOT held (`eventHandled = false`); the fix matches `ProcessCaptureEvent`, not the
  report's prose. Ledger note can drop "ONLY remaining gap."

- **Groups row** (`UPSTREAM_SYNC.md`): "raid-convert+subgroups" was listed complete, but the
  subgroup-change path lacked the 5-cap gate and was leader-only (groups__Group F1/F2, fixed 8831280;
  also added first-free-subgroup placement on add). Still UNTRACKED and unimplemented (not numbered
  findings, no fix this batch): main-tank / main-assistant designation (`SetMainTank`/`SetMainAssistant`,
  the `groups.mainTank/mainAssistant` columns) and target-icon (raid marker) **persistence** — the
  markers are transient. Proposed as a "Missing — owners" note on the row or a follow-up task.

- **Guilds row** (`UPSTREAM_SYNC.md`): "complete bar the vanilla-absent event log" was qualified by
  two real gaps (guilds__Guild F1/F2, fixed d735cde): SMSG_GUILD_EVENT dropped the trailing actor guid
  for join/leave/sign-on/off (the gtker typed model omits it; CMaNGOS — our oracle — emits it, so it
  is now hand-serialized on the raw lane), and the load path skipped `CheckGuildStructure`'s leader
  repair. Both now closed; the "complete" claim holds again.

# Batch 15 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md edits

These are proposals for human review; the porting docs are not edited directly.

- **Entities (skills)**: the M4.j note claimed skill granting complete, but two combat-skill values
  were wrong (fist 473→162, spear 297→253, fixed f39600f) and `UpdateSkillsForLevel` was never run on
  level-up (stored caps stayed stale). Both closed. The ledger's "fishing practices on every reel-in"
  is now the faithful special-skillup step counter (was a gather band) — note can drop the caveat.

- **Entities (talents/spellmods)**: M4.q note accurate; three minor gates were missing
  (IGNORE_CASTER_MODIFIERS, SPELLMOD_DURATION-on-infinite, the over-spend free reset), all closed
  (1cdf5c2). `PLAYER_CHARACTER_POINTS1 = 1102` still wants a 1.12 UpdateFields cross-check (the
  verifier could not open a 1.12 header by that name) — flagged for a constants pass, not a finding.

- **Entities (gear/enchant)**: the stat→vitals note was silent on flat `ITEM_MOD_HEALTH`/`MANA` item +
  enchant stats and arg-0 (armor) resistance enchants — all dropped, now applied via the new
  `GearBonus` (a07698a). `ITEM_ENCHANTMENT_TYPE_TOTEM` (6, Rockbiter) is intentionally a no-consumer:
  1.12 weapon imbues ride `TYPE_DAMAGE` (2) through the weapon-damage rider. Propose adding the flat
  health/mana/armor coverage to the gear row.

- **Spells (spellbook)**: KNOWN overclaimed the "lower-rank supersede (disabled spell)" as shipped —
  only the upgrade *announcement* was, not the deactivation. Now closed (42373ed): a `disabled_spells`
  set marks superseded ranks inactive (filtered from SMSG_INITIAL_SPELLS, persisted active=false),
  plus the removeSpell higher-rank cascade + prev-rank reactivation. Propose narrowing the note.
  **CORRECTION (2026-06-16)**: the `SpellLearnSpell` dependent-spell map is now PORTED (cb3b400). The
  earlier "data-absent" claim was WRONG: `vanilla.spell_learn_spell` exists and classic-db ships 9
  rows — the server simply never loaded the table. `SpellStore` now loads it; learn/unlearn apply the
  dependents (active → shown, inactive → disabled). No ledger gap remains for the spellbook.
  Also: SMSG_INITIAL_SPELLS still sends an empty cooldown block (the login snapshot of the cooldown
  subsystem) — confirm tracked under the cooldown owner.

- **Entities (money)**: money was "live" but every add site capped at `u32::MAX`, not
  `MAX_MONEY_AMOUNT` (0x7FFFFFFE) — over-cap balances broke the signed coinage wire field. Closed via
  `entities::modify_money` (3fcee12). The cap constant now exists; no further ledger change needed.

# Batch 16 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md edits

These are proposals for human review; the porting docs are not edited directly.

- **Spells (weapon-spell damage)**: the ledger implies the melee pipeline (audited PARITY for the
  auto-attack swing) covers weapon abilities, but the weapon-*spell-effect* path (land_spell) bypassed
  armor reduction (F1) and MeleeDamageBonusDone/Taken (F2) — both now fixed (a43fb45). REMAINING
  minor/latent: F3 off-hand/ranged weapon selection (always main-hand; ranged needs ranged-weapon
  damage modeling), F4 Ambush 250% flat bonus, F5 TOTAL_PCT applied to the flat bonus, F6 DmgClass
  gate + per-effect DamageMultiplier — propose a "Missing — owners" note on the spells row.

- **Spells (trigger/script effects)**: the "every effect the ≤12 set exercises is implemented or
  no-op'd with a recorded reason" claim held for the ≤12 set but TRIGGER_MISSILE(32) (F1) and the
  EffectDummy DB-script tail (F2) had no recorded reason — both now ported (3dcd72f). F3 (TRIGGER_SPELL
  forwards the parent target unconditionally instead of gating on IsSpellRequireTarget) is latent —
  needs the IsUnitTargetTarget target-type classifier; no implemented content hits it.

- **NPC (gossip/trainer)**: KNOWN's "questgiver greetings"/flight-master handling omitted the
  just-discovered-node window suppression (F2, fixed 52b6e56). REMAINING minor: F1 the rep-discount
  PvP-rank second tier (dormant while honor visualRank reads 0 — also flagged by the vendor report);
  F3 the GM "(GM ON)" condition-bypass (GM-only). Also: gossip menu-text-level script_id is not loaded
  (npc.rs selects only entry/text_id/condition_id), so the menu-text ScriptsStart never fires — same
  deferred dbscripts umbrella.

- **NPC (vendor)**: vendor economy is otherwise PARITY; the stale M4.g note lists four "Missing" items,
  three of which M4.l already CLOSED (limited-stock depletion+restock, login-relative buyback stamps,
  in-slot backpack placement) — the M4.g paragraph should be reconciled. REMAINING: F1 the item
  spell-charges sell-price multiplier (a part-used charged item should sell prorated; needs the proto
  Spells[] SpellId+SpellCharges loaded into ItemInfo) — untracked gap; F2 in-slot buy into an equipped
  bag / equip-on-buy (container-storage scoped, already tracked).

- **Entities (teleport)**: the GM-commands memory note "cross-map tele blocked on transfer machinery"
  is STALE — general player cross-map teleport is fully wired (gm_teleport + spell-teleport dispatch
  TeleportFar). The far-teleport aura wipe (F1), near-teleport no-combat-stop (F2) and no-observer-blink
  (F3), and the missing HasCharmer gate (F4) are all now fixed (197b4e3). Propose updating the
  movement/teleport row to note cross-map teleport works (the anticheat order-counter on
  MSG_MOVE_TELEPORT_ACK remains the only deferred teleport item, per the Movement Missing note).

# Batch 17 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md edits

These are proposals for human review; the porting docs are not edited directly.

- **Combat (Unit/Player per-tick update driver)**: PARITY — the 500ms map-task tick drives aura
  expiry/periodic ticks, swing timers, power regen (2s mana/energy + 5s rule), creature OOC regen
  (5s), the combat OOC reset (15s PvE / 5s PvP), and reactives, all on absolute Instant deadlines
  (faithful within one tick). The only acknowledged divergence is the in-combat *flag* refreshing on
  the 2s regen beat rather than every tick (cosmetic; the regen gate reads the live timer). No ledger
  change beyond confirming the "spread across the map-task tick" claim is accurate.

- **Entities (Player persistence)**: the ledger lists the persisted set positively but did not flag
  the SaveToDB columns that reset on relog. F1 (spell cooldowns) was the exploit — now persisted
  (247cd93, migration 0037). REMAINING untracked drops that should get a "not persisted (resets on
  relog)" ledger line: F2 totaltime/leveltime (and the unimplemented /played command), F3
  watchedFaction, F7 death_expire_time — each a small column + save/load. F4 ammoId, F5 drunk, F6
  stable_slots are gated on unmodeled subsystems (ammo model, inebriation visuals, the M7 stable) and
  should be named under those owners. Also noted: character_queststatus_weekly has no counterpart but
  classic has no weekly-reset quests, so it is negligible.

# Batch 18 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md edits

- **Quests (reward math)**: PARITY — Quest::XPValue (the RewMoneyMaxLevel-derived banded/tapered
  formula), the at-cap XP→money substitution + its QUEST_FLAGS_NO_MONEY_FROM_XP suppression, the
  reputation reward, and RewSpellCast/RewSpell selection are all faithful. F1 (required money not
  re-checked at turn-in) fixed (37bc224). REMAINING minor: F2 the bag-space pre-check counts free
  slots rather than CanStoreNewItem stacking (a stackable reward can be wrongly rejected with a
  near-full bag). NOTE: the dispatch's "Quest::CalculateRewardHonor" and "QuestXP.dbc/RewXPId" are
  WotLK+ — classic has neither (no honor reward on quest turn-in, XP is purely the XPValue formula);
  the port is correct. Also: the quest XP/money rate config multipliers (CONFIG_FLOAT_RATE_XP_QUEST,
  RATE_DROP_MONEY) are unmodeled (default 1.0) — a server with non-default rates would diverge;
  worth a ledger note under the config surface.

# Batch 19 ledger/tag discrepancies (2026-06-16) — proposed UPSTREAM_SYNC.md / tag edits

- **Faction relations (NEW ledger row recommended)**: `Relations.cpp` had no ledger row and no
  report, yet the unit-to-unit `GetReactionTo` reputation overlay was materially absent (mask-only
  aggro). Now FIXED for the player-target aggro/attack paths (reputation-rank hostility + At-War +
  the CanAttack flag mask + FFA arenas). RECOMMEND adding a ledger note under Combat/Entities that
  the reaction layer applies the rep/At-War overlay for player targets via
  `creature_hostile_to_player` + `can_player_attack`, but the forced-reaction (disguise auras) and
  contested-guard branches remain unmodelled, and the GameObject/DynamicObject reaction overloads +
  `CanAttackSpell`/`CanAssistSpell` AOE gating + the FogOfWar visibility helpers are out of scope.
- **Tag fix APPLIED**: `crates/dbc/src/lib.rs` `is_hostile`/`is_friendly` provenance tags pointed at
  `Globals/ObjectMgr` and `Entities/Object.cpp`; the `FactionTemplateEntry::IsHostileTo/IsFriendlyTo`
  methods live in `Server/DBCStructure.h`. Both repointed (commit with this batch).
- **Spawn groups**: PARITY. Only divergence is the per-member `chance` re-rolling each cycle instead
  of caching to a full-wipe (`m_chosenSpawns`); DORMANT — the `chance` column is 0 across all classic
  data, so the port's output is byte-identical. No ledger change needed.

---

## Batch 25 (2026-06-18) — BattleGrounds + instancing (first-ever audit of these `ported` rows)

**Headline: the BattleGrounds ledger note's "Missing — owners: nothing material" is contradicted by
6 of 7 BG units.** Proposed edits below are for human review — porting docs not edited here.

### UPSTREAM_SYNC.md — BattleGrounds row (line 57): downgrade the completeness claim
The row says `ported` / "Missing — owners: nothing material". Across the BG units these are real,
player-observable gaps that should be enumerated under "Missing — owners" (or fixed):
- **BG queue**: invite-expiry/timeout (`BgQueueRemoveEvent`, ~80 s) not ported; the team-fill /
  free-slot-refill balancing (`FillPlayersToBG`) not ported; bracket function diverges for AV
  (upstream `(level - bg->GetMinLevel())/10` clamp 5, port `level/10` clamp 6).
- **BG mgr**: `SMSG_BATTLEFIELD_STATUS` wire defects (status_id / cleared-form), `SMSG_BATTLEFIELD_LIST`
  absent, invite-timeout missing.
- **BG handlers**: `MSG_PVP_LOG_DATA` scoreboard, battlemaster-hello list, battlefield list, status
  poll, player-positions, the **deserter gate**, and group-join are all absent (6 major).
- **BG base**: start-delay countdown (2m/1m/30s/15s announcements), deserter/offline removal,
  per-player score + `SMSG_PVP_LOG_DATA`, mark/quest rewards, premature-finish, end sound/message
  cleanup — not implemented (4 major).
- **WSG**: stuck flag on carrier-leave, the 23 s post-capture flag respawn (`BG_WS_FLAG_RESPAWN_TIME`,
  not 30 s), capture reputation — absent. Flag-icon worldstate values (F1) invented, not mirrored.
- **AV**: mine-ownership HUD icons (world states 1355–1360), tower-destruction honor/rep reward
  (only the −75 reinforcements apply), per-player AV stats — absent. Suggest dropping AV to
  "partial (mine HUD icons + tower-destruction reward + PvP-log stats pending)".
- **Cross-BG**: there is **no `SMSG_PVP_LOG_DATA` infrastructure for any battleground** — the
  end-of-match scoreboard + honor-mark auras (24955/24954, per-BG marks) are unimplemented globally.
  AB itself is **PARITY** (only a stale doc comment at `world.rs:38798-38801` under-claiming what it does).

### Provenance-tag fixes (BG)
- `crates/world-core/src/bg.rs:165` tag `GetBattleGroundBracketIdFromLevel (level / 10)` is **wrong
  about the value** — upstream is BG-relative `(playerLevel - GetMinLevel())/10` clamp 5. Fix tag + impl.
- No `upstream:` tag points at `BattleGroundHandler` anywhere (`rg upstream:.*BattleGroundHandler` →
  none); JOIN/LEAVE/PORT are only prose-tagged at `world.rs:10377`. Add per-symbol tags.
- **MAPPING/RUST_HINT doc-locator drift**: `bg.rs` is *only* the queue half (tagged
  `BattleGroundQueue.cpp + BattleGroundMgr.cpp`); the runtime BG state machine (rosters/status/score/
  start-end) lives inline in `world.rs` per-BG, not in `bg.rs`. The ledger's Rust-location column
  (`crates/world-core::{bg,bg_wsg,bg_ab,bg_av,world}`) is correct only because of the trailing `world`.

### Instancing — minor, the core is faithful
- **Instancing row over-claims "relog-inside relocation to home"**: Map.cpp instance slice (F3) shows
  the relog relocation is done **only for transports**, never for instances (`ghost_entrance`
  dead-loaded). Reword.
- Map.cpp instance-enter gates: the **player cap** and **raid-group lock** siblings of the
  (ported) per-hour throttle are not ported — they come from the same `Player::CanEnterNewInstance`
  function, so list them under "Missing — owners".
- **InstanceData/encounters**: ledger says cast-spell credit's "only vanilla rows are two Naxx
  encounters" — **stronger truth**: *no* classic `instance_encounters` row uses cast-spell credit
  (all 32 `creditType=1` rows are WotLK+). Reword to "no classic row uses cast-spell credit".
- **Onyxia persistence deviation**: ledger lists Onyxia among saved raids that persist their slot, but
  upstream `instance_onyxias_lair.cpp` does NOT save ("Currently no reason to save anything"). If the
  Rust Onyxia `persisted_state` returns `Some(..)`, it persists state C++ doesn't — harmless/arguably
  better, but note it as a deliberate divergence or align.
- **MapManager tag**: `InstanceManager` (world.rs:6496) is tagged at `MapPersistentStateManager` +
  `Map::Add`; the monotonic instance-id counter actually lives in `MapManager::GenerateInstanceId`
  (MapManager.cpp:274). Repoint the counter tag. (Most of MapManager is the multi-thread grid →
  map-tasks idiom, correctly MAPPED.)
- **Migration-number nit (RUST_HINT only, not a doc)**: encounters mask is `0047`, `instance.data` is
  `0046` — both exist and wired.

### Process note (not a doc edit)
Every Batch-25 verifier flagged that the dispatched `BASELINE 2137d99` is not a OMaNGOS commit
(working HEAD is `e0811ab`). That is correct and expected — `2137d99` is the **upstream CMaNGOS**
reference SHA (CPP_ROOT HEAD, verified), the oracle for the audit, not a OMaNGOS commit. The
parity-verifier agent prompt should clarify this so future runs don't spend a step on it.

---

## Batch 25 — /parity-fix dispositions for the residual tail (2026-06-19)

After fixing every substantive DIVERGENT finding, four items remain. Dispositions for human review:

- **`instancing__MapManager` F1 (normal-dungeon instance-id persistence) — ACCEPTED DIVERGENCE,
  not built.** The Rust soft-dungeon model is deliberately ephemeral: a soft 5-man is an in-memory
  binding (`instance_bindings`) that resets when its empty map-task unloads; only saved raids persist
  (migration 0042 `instance`/`character_instance`, already done). The instance-id *counter* IS
  persisted (`load_max_instance_id` → no reuse after restart). Persisting throwaway `instance` rows
  for soft dungeons that are discarded on unload would add complexity against the architecture for no
  behavioural gain (nothing reads them — soft dungeons have no saved state). This is a more-correct
  adaptation, not a bug. RECOMMEND a ledger note that soft-dungeon ids are intentionally non-persisted
  (the C++ row exists only for its binding/reset model, which the Rust replaces with in-memory soft
  bindings + the saved-raid tables).

- **`bg__BattleGroundMgr` F5 (client-instance-id) — FIXED for the invite path; minor cosmetic
  remainder.** `form_and_invite_battlegrounds` now hands out the low per-`(type,bracket)`
  client-visible number (`BgMatch.client_instance_id`) on `SMSG_BATTLEFIELD_STATUS` invites. The
  STATUS_IN_PROGRESS-on-entry (Handler F8) and the status-poll (F4) still label with the server
  instance id because the map-task doesn't hold the client number (threading a cosmetic UI label
  cross-task isn't worth the plumbing). Documented minor.

- **`bg__BattleGroundQueue` F4 (matcher fill-balance / running-BG refill) — OPEN (optimization).**
  The matcher forms balanced teams and works for the common case; `FillPlayersToBg`'s selection-pool
  balancing + the leaver-refill of a running match are a refinement, not a correctness gap. Low value;
  left as a tracked enhancement.

- **`bg__BattleGroundAV` F5 (start-of-match mine yells) — DATA-BLOCKED.** `YELL_MORLOCH_MINE` /
  `YELL_SNIVVLE_MINE` are `mangos_string` 10024/10025, which the server does not load (the same
  blocker as the broader AV announcement strings). Genuine data block, not a port gap.
