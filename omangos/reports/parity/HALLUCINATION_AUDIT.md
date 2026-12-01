# Parity Hallucination Audit — Confirmed Bugs Worklist

Multi-agent sweep (2026-06-21): 10 high-traffic subsystems, each audited by a `parity-verifier`
against the CMaNGOS oracle for fabricated mechanics / false `upstream:` tags / wrong packets /
wrong constants, then every finding adversarially re-verified. 24 distinct confirmed bugs.

**CAVEAT:** sub-agents over-claim. Each item below must be re-checked in our code + the oracle
before fixing. The cooldown SMSG finding in particular interacts with the verified mount-cooldown
fix (`e342a8f7`) and needs careful reconciliation.

Count by severity: **1 high, 6 medium, 17 low.**

## Progress
- ✅ DONE `dca95465` — [HIGH] corpse-reclaim ms, [MEDIUM] proc-cooldown ms (the two seconds-vs-ms unit bugs).
- ✅ DONE — [MEDIUM] set_stand_state ANIM_CANCELS: relocated ANIM_CANCELS + input validation to a new `client_stand_state_change` (CMSG_STANDSTATECHANGE-only); `set_stand_state` now mirrors `Unit::SetStandState`. Verifier also caught the validation was a `>3` range — corrected to the oracle's discrete set {0,1,3,8}; this also un-broke chairs (states 4–6 were silently dropped by the old guard, regression from 5412dfac). False upstream tag fixed.
- ✅ DONE — [MEDIUM] aura-apply UNIT_AURAAPPLICATIONS proc charges: now `(charges>0 ? charges*stacks : stacks) - 1` capped at 254.
- ✅ DONE — [MEDIUM] melee block VictimState: full block → 5 (BLOCKS), partial block → 1 (NORMAL); gated on post-block `blocked>0 && damage==0`. Test added; parity-verified.
- ✅ ALREADY-DONE — [MEDIUM] proc-system `spell_proc_event.cooldown` seconds-vs-ms: this is the same item fixed in `dca95465` (from_millis at world.rs ~30714). No further action.
- ✅ DONE (LIVE-VERIFIED) — [MEDIUM] cooldowns `start_cast_cooldowns` SMSG_SPELL_COOLDOWN on a fresh cast. Finding confirmed real (`Player::AddCooldown` sends nothing on a fresh cast; SMSG_COOLDOWN_EVENT only on a `haveToSendEvent` replace, which begin_cast's cooldown gate already excludes). Verified live on the real 1.12.1 client (headless, no-send build, 2026-06-21): casting Frost Nova (122, 25 s category CD) still shows the full 25 s cooldown client-side (GetSpellCooldown dur=25 past the GCD) with mana dropping by its cost — the packet was pure redundancy. Removed the send + unused imports; cannot reintroduce the mount 30 s (that was SMSG_ITEM_COOLDOWN, still unsent). begin_cast freshness gate means the replace/SMSG_COOLDOWN_EVENT case never applies here (stealth/aura-fade handled in on_aura_removed). Applied.
- ✅ DONE — all 17 LOW items (severity-ordered), each its own commit:
  - aura-apply: permanent auras now get SMSG_UPDATE_AURA_DURATION (-1 sentinel, via a shared `send_aura_duration`); casterless aura level = config max_player_level (60), not 1.
  - melee: miss VictimState = 0 (UNAFFECTED), not 1.
  - movement: move auto-stand only on sit-states + echoes the stand update; channels cancel only on positional move with the MOVING flag (turn never cancels); fall damage folds the rate into one truncation then clamps; run speed selects mount vs ground boost by mount state.
  - cooldowns: GCD haste scale truncates, not rounds.
  - proc-system: full block carries only PROC_EX_BLOCK (NORMAL_HIT partial-only); procs-from-procs is a per-aura CAN_PROC_FROM_PROCS / NOT_A_PROC decision (in_proc now save/restored), not a blanket block — parity-verified for loop safety.
  - cast-gating: unknown-id + un-learned casts drop silently (HandleCastSpellOpcode); dropped the invented MELEE_RANGE floor on max cast range; cooldown + GCD checked before dead/mounted/reagents (parity-verified; CC/standing/combat ordering vs CheckCasterAuras left as a pre-existing, unflagged divergence).
- ALL 24 CONFIRMED ITEMS RESOLVED & FIXED: 23 fixed across focused commits + the cooldown-SMSG MEDIUM live-verified on the real client and applied.
- PROCESS for the resumer: verify BOTH sides against the oracle before each fix; keep cargo check + clippy --lib -D warnings + nextest green per commit; one focused commit per fix; do NOT `--amend` across unrelated commits; for behavioral (non-unit) fixes, run a parity-verifier on the diff before committing.

## Re-verification sweep + follow-up fixes (2026-06-22)
Independent re-audit of the 24 committed fixes (prior session distrusted), plus the residuals it surfaced. All pushed; each behavioral change parity-verified against the oracle, green per commit (check / clippy -D warnings / nextest 497).
- ✅ RE-VERIFIED — all 24 committed items independently re-checked against the oracle by per-subsystem `parity-verifier`s (aura-apply ×3, melee ×2, movement/mount ×6, proc-system ×3, cast-gating ×4, cooldowns GCD-haste) + manual re-check of the HIGH corpse-reclaim and the flagged cooldown-SMSG. **Every one confirmed faithful** — the prior session did not over-claim. Only non-actionable notes: two unreachable degenerate corners (zero-damage block; 0-vs-permanent aura-duration conflation).
- ✅ FIXED `ba793ac3` — pet COMMAND_ATTACK no-path feedback. A follow-on diff (uncommitted from an earlier context) had sent `PetFeedback::NoPathTo` (wire value 4) on the no-path branch — a hallucination: vanilla's `ActionFeedback` enum has only 1–3, and `SendNoPathToOwner` sends `FEEDBACK_CANT_ATT_TARGET` (NO_PATH_TO is a WotLK addition). Corrected to `CantAttackTarget`. upstream: PetHandler.cpp HandlePetAction / SendNoPathToOwner; Pet.h.
- ✅ FIXED `f73e7dbc` — `pet_has_path_to` now does the per-segment line-of-sight walk over the navmesh path (CheckPathToTarget), endpoints lifted by `DEFAULT_COLLISION_HEIGHT` (2.03128); doodads ignored (namigator `doodads=0` = `ignoreM2Model=true`). `149d945c` corrected the nav `line_of_sight` doc that wrongly claimed doodads block.
- ✅ FIXED `3a7b7ad8` — the imp (summon spell 688) fights at range with melee disabled: `pet_attack_distance` (25 for the imp, else 0) drives a CombatState `hold_range`, the melee-swing skip, and the `pet_has_path_to` near-point. upstream: PetAI::Reset case 688 (m_attackDistance=25, m_meleeEnabled=false).
- ✅ FIXED `10d6fe9e` + `50b49d74` — **the begin_cast ordering divergence the LOW cast-gating note left open is now closed.** First moved NOT_STANDING / AFFECTING_COMBAT early and REQUIRES_SPELL_FOCUS before power (`10d6fe9e`); then hoisted the whole target cluster — combo, target-validity/BAD_TARGETS, line-of-sight (early), range+facing (CheckRange slot) — ahead of power/CC (`50b49d74`). begin_cast now follows `Spell::CheckCast`'s gate order end to end (4640/4751/4756/5020/5026/5040/5050/5058/5063). Combo now precedes target resolution (no-target combo → NO_COMBO_POINTS, not BAD_TARGETS); verified equivalent to the oracle GUID check (our combo map never persists a 0-point entry, mirroring the oracle's ClearComboPoints/AddComboPoints invariant).
- ✅ FIXED `71ffbb98` — CASTER_DEAD now exempts `SPELL_ATTR_ALLOW_CAST_WHILE_DEAD` (0x00800000), so corpse/ghost-castable spells aren't wrongly refused. upstream: Spell::CheckCast 4599.
- REMAINING (pre-existing, out of audit scope, documented not dropped): `CheckRange` LoS for DEST/SOURCE-location (self-area/ground) casts not split out the way unit-target LoS is; `SPELL_ATTR_EX2_IGNORE_LINE_OF_SIGHT` / IsIgnoreLosSpell not modeled; the combo gate's `points>0` is belt-and-suspenders (equivalent to the oracle, not a divergence).

## death-resurrect
### [HIGH] SMSG_CORPSE_RECLAIM_DELAY sent in seconds, not milliseconds
- Site: `world.rs:repop` (~31586) + load-time `corpse_reclaim_delay` (~31199)
- Bug: field carries 30/60/120 (s) where client wants 30000/60000/120000 (ms) — 1000× under.
- Oracle: `Player::SendCorpseReclaimDelay` sends `delay * IN_MILLISECONDS` — Player.cpp:19192.
- Fix: send ms (gtker model mislabels the field as Seconds). Sibling `bg_spirit_healer_query` (43723) is already ms.

## aura-apply
### [MEDIUM] UNIT_AURAAPPLICATIONS ignores proc charges
- Site: `auras.rs:packed_aura_words` (751)
- Bug: app byte = `stacks - 1`, omits proc charges; charge auras (Lightning Shield ×3) show 1/blank.
- Oracle: `(m_procCharges>0 ? m_procCharges*m_stackAmount : m_stackAmount) - 1` — SpellAuras.cpp:5960.
- Fix: `(charges>0 ? charges*stacks : stacks) - 1`; `charges` already on `ActiveAura`.

### [LOW] Permanent player auras suppress SMSG_UPDATE_AURA_DURATION
- Site: `world.rs:apply_spell_auras` (21683); `duration_ms > 0` gate skips permanent (-1→0) auras. Oracle sends unconditionally with -1. Cosmetic.

### [LOW] Casterless aura level fallback is 1, not 60
- Site: `world.rs:apply_spell_auras` (21662, `Some(GameObject)|None` arm). Oracle uses max player level (60) — SpellAuras.cpp:5272.

## melee-combat
### [MEDIUM] Block TargetState always 5 (full block) even on partial block
- Site: `update.rs:melee_swing_body` (`O::Block => 5`). Oracle: 1 (NORMAL) default, 5 only when block ≥ damage — Unit.cpp:2059. Needs full/partial threaded through `MeleeOutcome`.

### [LOW] Miss TargetState 1, not 0
- Site: `update.rs:melee_swing_body` (`_ => 1` covers Miss). Oracle: VICTIMSTATE_UNAFFECTED (0) — Unit.cpp:2007.

## movement-interrupts / mount-shapeshift
### [MEDIUM] set_stand_state strips ANIM_CANCELS on every stand-state change
- Site: `world.rs:set_stand_state` (47317). The single sink for ALL stand changes (movement auto-stand, chairs, forced-sit auras, logout-stun, scripts) wrongly cancels ANIM_CANCELS (0x20) food/drink auras. `upstream:` tag false.
- Oracle: `Unit::SetStandState` removes only STANDING_CANCELS when `!IsSeatedState` — Unit.cpp:10507. ANIM_CANCELS lives ONLY in the client-initiated `HandleStandStateChangeOpcode` — MiscHandler.cpp:422.
- Fix: drop ANIM_CANCELS from `set_stand_state`; move it to the CMSG_STANDSTATECHANGE path. Fix the tag.

### [LOW] move_player auto-stands non-sit states (KNEEL/SLEEP/DEAD/CUSTOM)
- Site: `world.rs:move_player` (54058). Oracle gates on `IsSitState()` (SIT/SIT_*_CHAIR only) — MovementHandler.cpp:823.

### [LOW] move_player suppresses SMSG_STANDSTATE_UPDATE self-echo
- Site: `world.rs:move_player` (54062) passes acknowledge=true. Oracle echoes (acknowledge=false). Minor.

### [LOW] Channel-break on move masks MOVING|TURNING, not MOVING only
- Site: `world.rs:move_player` (54073). Oracle: positional-move break gated on MOVING (0x8) only — Spell.cpp:3454.

### [LOW] Fall damage: rate applied after trunc+clamp, then rounded
- Site: `world.rs:handle_fall` (53146)/`fall_damage` (55607). Oracle: single trunc of `damageperc*maxhp*rate`, clamp after — Player.cpp:19757. Default rate 1.0 masks it.

### [LOW] run_speed boost unions mounted/ground speed by max() instead of mount-state select
- Site: `world.rs:run_speed_rate` (49158). Oracle selects aura 31 vs 32 by `IsMounted()` — Unit.cpp:8671.

## cooldowns
### [MEDIUM] start_cast_cooldowns emits SMSG_SPELL_COOLDOWN on a fresh normal cast — NEEDS SCRUTINY
- Site: `world.rs:start_cast_cooldowns` (47908). Claim: oracle sends NO packet on a fresh cast (client derives from Spell.dbc); only SMSG_COOLDOWN_EVENT when an existing cooldown was erased — Player.cpp:20352.
- ⚠ This is exactly the code the mount fix (`e342a8f7`) touched. Reconcile carefully: removing the send must not reintroduce the mount 30s. Verify against the live client before changing.

### [LOW] GCD haste-scale rounds instead of truncating
- Site: `world.rs:gcd_haste_clamp` (55140). Oracle truncates (`int32` cast) — Player.cpp:20319. Latent (mult==1.0 today).

## proc-system
### [MEDIUM] spell_proc_event.cooldown applied as seconds, not milliseconds
- Site: `world.rs:30715` / `spells.rs:625,978`. `Duration::from_secs` on a ms column — 1000× (45000→12.5h), procs effectively one-shot.
- Oracle: `SetProcCooldown(milliseconds(cooldown))` — UnitAuraProcHandler.cpp:504; migration `z2829_01` `cooldown*1000` confirms ms.
- Fix: `Duration::from_millis`; fix the doc comment.

### [LOW] Full-block sets PROC_EX_NORMAL_HIT (should be partial-only)
- Site: `world.rs:30516`. Oracle adds NORMAL_HIT only in the partial-block branch — Unit.cpp:2072. `event_ex==0` procs wrongly fire on full block.

### [LOW] Global in_proc guard over-suppresses procs-from-procs
- Site: `world.rs:30634`. Oracle gates per-aura on EX3_CAN_PROC_FROM_PROCS / NOT_A_PROC — UnitAuraProcHandler.cpp:609.

## cast-gating
### [LOW] begin_cast gate ordering reports wrong fail reason
- Site: `world.rs:begin_cast` (20432). Oracle checks per-spell cooldown + GCD before dead/mounted/reagents — Spell.cpp:4584. Wrong reason byte when also on cooldown.

### [LOW] Unknown-spell-id cast emits SMSG_CAST_RESULT instead of silent drop
- Site: `world.rs:begin_cast` (20427). Oracle silently drops — SpellHandler.cpp:342.

### [LOW] Un-learned direct cast emits SMSG_CAST_RESULT instead of silent drop
- Site: `world.rs:begin_cast` (20436). Oracle silently drops (HasActiveSpell) — SpellHandler.cpp:353. Adjacent passive branch already drops.

### [LOW] Invented MELEE_RANGE floor on max cast range
- Site: `world.rs:begin_cast` (20615). `.max(MELEE_RANGE=5.0)` has no oracle basis — Spell.cpp:6199. A <5yd-range spell accepts targets the oracle rejects.
