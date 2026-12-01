# Pet Command Handling & Pet AI — Parity Sweep

Summary: The pet-command opcode dispatch (`HandlePetAction`, `HandlePetSetAction`, `HandlePetRename`, `HandlePetAbandon`, `HandlePetSpellAutocastOpcode`, `HandlePetCastSpellOpcode`) is ported faithfully in `crates/world-core/src/world.rs`, including the dead-pet guard, master/GUID validation, the known-spell gate, autocast toggling, and the rename one-time/length rules. The core react-state and follow/stay command semantics MATCH at the high level. Real divergences cluster in the **PetAI autocast pipeline** (we beat only the single first autocast spell, never the full positive/buff/ally-targeted autocast volley), in **command-state persistence** (FOLLOW/STAY is not saved across relog — only react is), and in several **lower-severity validation/feedback details** (no pathfinding/LOS/accessibility/arc gates, no pet feedback packets, possessed/charm branch differences, missing `IsAutocastable`/`IsPositiveSpell` filtering). Nothing in this slice is fully UNPORTED at the subsystem level; the gaps are behavioral or partial.

Oracle root: ../mangos-classic
Ours: ./crates/world-core/src/{world.rs,pets.rs,ai.rs}

---

## 1. COMMAND_STAY / COMMAND_FOLLOW / COMMAND_ATTACK semantics
- SEVERITY: low (semantics MATCH; one detail differs)
- ORACLE: PetHandler.cpp:170-248 (ACT_COMMAND switch); PetAI.cpp:372-405 (stay/follow movement)
- OURS: world.rs:27846-27871 (pet_action ACT_COMMAND); world.rs:28466-28475 (heel during tick)
- VERDICT: MATCH (with note)
  - STAY: oracle `AttackStop(true,true)` + `SetCommandState(STAY)`. Ours `end_attack(pet)` + `command = COMMAND_STAY`. Equivalent.
  - FOLLOW: oracle `SetIsRetreating(true)` + `AttackStop` + `SetCommandState(FOLLOW)`. Ours `end_attack` + `command = COMMAND_FOLLOW` + `next_follow_at = now`. Equivalent observable (heel begins immediately).
  - ATTACK: oracle does target-exists / self / `CanAttack` checks, then `AttackStart`. Ours checks `target exists && target != pet && target != player`, then `begin_attack`. The `target != player` test is a stand-in for `CanAttack`; faithful enough for the owned-pet case. The richer possessed branch (`AttackStop` then `Attack`) is not separately modelled — see Finding 7.
  - NOTE: oracle anchors STAY at the pet's *current* position via `UpdateStayPosition()`/`MoveStay` (PetAI.cpp:394-401); we have no stay-position anchor — a staying pet simply does not heel. See Finding 4.

## 2. REACT_PASSIVE / DEFENSIVE / AGGRESSIVE target acquisition
- SEVERITY: low (MATCH)
- ORACLE: PetHandler.cpp:274-289 (ACT_REACTION → SetReactState); PetAI.cpp:75-94 (MoveInLineOfSight, REACT_AGGRESSIVE); PetAI.cpp:380-387 (assist owner unless PASSIVE)
- OURS: world.rs:27872-27882 (ACT_REACTION); world.rs:28432-28452 (tick: react>=1 retaliate, react==2 acquire on sight)
- VERDICT: MATCH
  - PASSIVE: never auto-acquires; switching to PASSIVE mid-fight calls `end_attack` (world.rs:27876-27878), mirroring the oracle's fallthrough `AttackStop` in the REACT_PASSIVE case. Good.
  - DEFENSIVE (`react >= 1`): retaliates on an attacker of owner OR self (world.rs:28432-28441), matching `getAttackerForHelper` + AttackedBy. Good.
  - AGGRESSIVE (`react == 2`): charges the nearest attackable hostile (world.rs:28445-28452), matching MoveInLineOfSight. The oracle additionally pulls the owner into combat (`owner->SetInCombatState`); ours relies on begin_attack's own combat propagation — observable parity for the player, MATCH.

## 3. Autocast toggle + autocast execution in PetAI
- SEVERITY: major
- ORACLE toggle: PetHandler.cpp:557-573 (SetAction ACT_ENABLED/ACT_DISABLED), 713-750 (HandlePetSpellAutocastOpcode); ORACLE execution: PetAI.cpp:235-342 (the full autocast volley)
- OURS toggle: world.rs:28047-28086 (pet_spell_autocast), 28142-28143 (set_action); OURS execution: world.rs:28453-28465 (single pulse beat)
- VERDICT: DIVERGE
  - Toggle: MATCH. `pet_spell_autocast` validates the spell is known, adds/removes it from the autocast list keeping spell-book order, and refreshes the bar — faithful to `ToggleAutocast`. (We do NOT enforce `IsAutocastable` from HandlePetSpellAutocastOpcode:733 — a known non-autocastable spell could be toggled on. Minor.)
  - Execution: DIVERGE. The oracle iterates EVERY autocast slot (`GetPetAutoSpellOnPos`), and per spell: filters non-combat vs combat appropriately, runs `CanAutoCast`, supports self-only spells (cast on the pet), ally-buff spells (cast on a member of `m_AllySet` in combat), and enemy spells (cast on the victim), then picks ONE at random from the eligible set and casts it. Ours only ever casts `pulse_spell()` = `autocast.first()` at the pet's victim every 2s (world.rs:28453-28465, pets.rs:964-968). Consequences: (a) only the first autocast spell is ever used; a pet with multiple autocast spells (e.g. a Felhunter with Devour Magic + Spell Lock both enabled) only ever casts the first; (b) NO positive/buff autocast (e.g. a pet self-buff, or buffing an ally) is ever cast — only an enemy-targeted beat; (c) the random selection across eligible spells is replaced by a fixed first-spell choice. This is the largest behavioral gap in the slice. Also missing: the `SpellOpener` mechanism (PetAI.cpp:210-233) that re-fires a queued out-of-range cast once the pet closes — we drop the cast silently if out of range.

## 4. Attack/return-to-owner distance + stay-position anchoring
- SEVERITY: minor
- ORACLE: PetAI.cpp:188-198 (retreating: MoveFollow while owner farther than PET_FOLLOW_DIST*2); PetAI.cpp:394-401 (stay anchored at current pos via UpdateStayPosition/MoveStay)
- OURS: world.rs:28466-28475 (heel via step_follow when COMMAND_FOLLOW); no stay anchoring
- VERDICT: DIVERGE (minor)
  - FOLLOW return: ours heels via `step_follow(pet, owner, PET_FOLLOW_DIST, PET_FOLLOW_ANGLE)` on the `next_follow_at` cadence. Reasonable analog of MoveFollow. The oracle's `IsRetreating` two-phase (retreat to within `PET_FOLLOW_DIST*2` then clear) is collapsed to a continuous heel — observable result is similar.
  - STAY: the oracle establishes a fixed stay position at the pet's location and holds it (`MoveStay`). Ours has no stay-position field and no MoveStay equivalent; a staying pet simply does not run the heel branch (gated on `command == COMMAND_FOLLOW`), so it stops where it is. In practice this yields the right *observable* (the pet does not move while STAY), but there is no re-anchor / orientation set, and a STAY pet bumped by a path will not return to its anchor. Acceptable approximation; flag as minor DIVERGE.

## 5. Abandon / dismiss / rename validation + effects
- SEVERITY: minor
- ORACLE: PetHandler.cpp:249-269 (COMMAND_DISMISS), 578-621 (HandlePetRename), 623-654 (HandlePetAbandon)
- OURS: world.rs:27868-27869 + 27443-27452 (dismiss_pet), 27971-28007 (pet_rename), 27920-27928 (pet_abandon)
- VERDICT: MATCH (with notes)
  - Dismiss: oracle distinguishes hunter (no-op on the dismiss button), summon (`ForcedDespawn`), temporary-summon creature, and charm (`BreakCharmOutgoing`), and calls `ResetStayPosition`. Ours funnels everything through `dismiss_pet` (remove from registry + despawn). The hunter "dismiss button is a no-op" nuance is not reproduced (ours dismisses any active pet), and `PlayDismissSound`/`ResetStayPosition` are absent. Minor.
  - Rename: MATCH on the important rules — must be the owner's live hunter pet, not already renamed, length-bounded, sets `renamed`, persists. The full `ObjectMgr::CheckPetName` profanity/charset mask and `IsReservedName` are not modelled (documented in the code comment). The `UNIT_FLAG_PET_RENAME` flag clearing and `GROUP_UPDATE_FLAG_PET_NAME` group-update are not sent. Minor.
  - Abandon: oracle hunter → `Unsummon(PET_SAVE_AS_DELETED)` (deletes the row); summon → `SetDeathState(CORPSE)`; charm → break. Ours always calls `dismiss_pet`, which removes the live entity but does NOT delete the `character_pet` row for a hunter pet. VERDICT for the DB half: DIVERGE (minor) — an "abandoned" hunter pet's stable row is not deleted, so it could be reloaded later. (Contrast pet_rebels at world.rs:28584-28588 which DOES call `pets::delete_pet` on the abandon branch — the player-driven abandon path lacks this.)

## 6. Command/react state persistence to character_pet
- SEVERITY: major
- ORACLE: Pet.cpp:478-502 (SavePetToDB writes `abdata` = the action bar, whose first 3 slots carry the command stance) + `Reactstate` column; Pet.cpp:313 LoadPetActionBar restores it
- OURS: pets.rs:976-1041 (to_row: `react_state: self.react` persisted, `action_bar: String::new()`); world.rs:27216,27232,27240 (restore always COMMAND_FOLLOW)
- VERDICT: DIVERGE
  - REACT: persisted (own `react_state` column) and restored — MATCH.
  - COMMAND (STAY/FOLLOW): NOT persisted. `to_row` writes an empty `action_bar`, and `finish_pet_arrival` (world.rs:27216/27232/27240) always restores `command = COMMAND_FOLLOW`. Upstream the command stance lives in the action bar (`abdata`) and survives relog. Concrete divergence: tell a pet to STAY, log out and back in → upstream the pet still STAYs; ours the pet reverts to FOLLOW and heels to the owner. The autocast set is likewise not serialized into `action_bar` (it is reconstructed from the entry's create-spells, so manual autocast on/off toggles are also lost across relog).

## 7. Validation the oracle does that we skip (charm vs pet, dead pet, GUID, path/LOS/arc)
- SEVERITY: minor (several small gaps; none is a full omission of a critical guard)
- ORACLE: PetHandler.cpp:77-117 (unit-exists, MasterGuid, IsAlive→FEEDBACK_PET_DEAD, CharmInfo, PET_MODE_DISABLE_ACTIONS), 119-166 (possessed branch), 229-244 (accessible-place / evading-home / CheckPathToTarget / SendNoPath), 314-365 (AoE-target refusal, range/LOS → SpellOpener)
- OURS: world.rs:27828-27842 (active_pet_of + guid match + dead-pet guard), per-handler `active_pet_of` ownership checks
- VERDICT: MATCH on the core guards; DIVERGE (minor) on the periphery
  - Present & faithful: GUID match (`pet_guid != pet → return`), ownership via `active_pet_of(player)`, dead-pet guard (`health()==0 → return`, world.rs:27840), known-spell gate before casting an arbitrary spell (world.rs:27887-27890), `IsPassiveSpell`/`HasSpell` equivalent via `knows`.
  - Missing/skipped (all minor): (a) no pet-action FEEDBACK packets — `FEEDBACK_PET_DEAD`, `FEEDBACK_NOTHING_TO_ATT`, `FEEDBACK_CANT_ATT_TARGET`, no-path feedback — we silently `return`/no-op where the oracle informs the client; (b) no `CheckPathToTarget` / LOS / `isInAccessablePlaceFor` / `IsEvadingHome` gating on the attack command; (c) no AoE-target refusal (PetHandler.cpp:314-320) for a self-area pet spell cast via the bar; (d) `PET_MODE_DISABLE_ACTIONS` mode-flag gating is not modelled (no PvP-disable-actions state on pets here); (e) the possessed/UNIT_STAT_POSSESSED branch (PetHandler.cpp:119-166, 209-213) is not separately handled — our charm/possess path routes through the same owned-pet handler; (f) the special warlock-pet attack/spell talk (`SendPetTalk`, 10% roll) and `SendPetAIReaction` acknowledgements are not sent.

---

Counts: 7 findings — DIVERGE: 4 (#3 major autocast volley, #6 major command persistence, #4 minor stay anchor, #7 minor periphery validation) + partial DIVERGE on #5 (minor, hunter-abandon row deletion); MATCH: 2 (#1 command semantics, #2 react states). Severity: major 2, minor 4, low 1. Fully UNPORTED: none (all behaviors exist; gaps are partial/behavioral). NEEDS-DATA: 0.

---

## Resolution (2026-06-22, re-verified against oracle, all on `main`)

Re-verified `HandlePetAction`/`HandlePetAbandon`, `PetAI::UpdateAI` (autocast), and the dismiss path
against `world.rs`.

- **F6 command-state persistence — FIXED** (`f2376851`). The STAY/FOLLOW stance now has its own
  `character_pet.command_state` column (migration 0046), round-trips through `PetRow`/`to_row`/save/
  load, and is restored on resummon — a pet told to STAY no longer reverts to FOLLOW after a relog.
- **F5 hunter-abandon row deletion — FIXED** (`3f022d33`). `pet_abandon` now deletes the saved
  `character_pet` row (`PET_SAVE_AS_DELETED`) before dismissing, so an abandoned pet does not reload
  next login. (Dismiss still keeps the row for resummon.)
- **F1/F2 command + react semantics — MATCH** (confirmed, no action).
- **F3 autocast volley — FIXED** (`88b88b18`). Ported `PetAI::UpdateAI`'s autocast loop in
  `pick_pet_autocast` / `pet_can_auto_cast`: every enabled autocast spell is filtered by IsSpellReady
  (per-spell + category cooldowns), combat/peaceful gating (out of combat only positive spells, and a
  combat spell whose cooldown outlasts its effect is skipped; in combat peaceful-only spells skipped),
  and `CanAutoCast` (target doesn't already hold the aura at max stacks + a hunter pet can afford the
  focus cost); target selection takes the victim in combat (self-only spells resolve to the pet), else
  self-casts a no-target spell or buffs the owner; one survivor is chosen at random and fired, starting
  its cooldown. Drives multi-ability pets (Felhunter Spell Lock + Devour, hunter specials) and
  self/owner buffs without casting buffs at the enemy.
  - `m_AllySet` party-buff targeting — VERIFIED NO VANILLA CALLER. The require-target ally-buff branch
    only fires for a positive, unit-targeted pet spell; no vanilla pet autocast spell is one
    (Imp/Voidwalker/Succubus/Felhunter/hunter buffs are all self/area or enemy-targeted), so the owner
    fallback is functionally complete. Full group targeting would need the group roster plumbed into
    the map task (groups live in the world registry) for a path nothing in 1.12 exercises — recorded,
    not skipped.
- **F4 stay-position anchoring — FIXED** (`683ee595`). STAY records the pet's position as its stay
  point (cleared on FOLLOW); the pet tick walks it back there once out of combat and past
  `PET_STAY_RETURN_DIST`, matching PetAI's MoveStay.
- **F7 feedback + attack gate — FIXED** (`59b0fa09`). A command to a dead pet replies
  FEEDBACK_PET_DEAD; an attack with no target / on a non-attackable target replies
  NOTHING_TO_ATTACK / CANT_ATTACK_TARGET, and the attack now gates on `pet_can_attack` (CanAttack:
  live, non-GM, not friendly). **Remaining F7 sub-items (real, not polish — scoped for a next batch):**
  (a) the CheckPathToTarget / LOS / accessibility gate on the attack (needs pet nav/LOS); (b) the
  separate UNIT_STAT_POSSESSED branch (possess currently routes through the owned-pet handler);
  (c) SendPetTalk (warlock pet 10% attack/spell chatter — may be data-dependent on pet-talk text) and
  SendPetAIReaction (SMSG_AI_REACTION on target acquisition).

Status: command/react semantics, command + abandon persistence, the autocast engine (F3), stay
anchoring (F4), and pet-action feedback + the CanAttack gate (F7 core) all fixed. `m_AllySet` verified
as a no-vanilla-caller path. Remaining: the three F7 sub-items above (nav/possess/chatter), each a
distinct port task.
