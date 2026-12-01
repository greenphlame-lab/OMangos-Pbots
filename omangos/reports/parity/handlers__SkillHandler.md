---
area: handlers / SkillHandler
slice: src/game/Entities/SkillHandler.cpp whole file — HandleLearnTalentOpcode, HandleTalentWipeConfirmOpcode, HandleUnlearnSkillOpcode
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1/F2 resolved and re-verified 2026-08-03; F3 is marked REFUTED in the ledger but carries no in-body Resolution)
checked: 2026-06-16
---

# Summary
SkillHandler.cpp holds exactly three opcode handlers. `HandleLearnTalentOpcode`
(`CMSG_LEARN_TALENT`) is dispatched and its delegate `Player::LearnTalent` is
ported faithfully: the entire validation chain — free-points gate, rank ceiling,
class-tab mask, current-max-rank scan, point-budget check, prerequisite-talent
dependency at `DependsOnRank`, required-spell, per-tree row-point gate, zero/
already-known guards, prior-rank replacement, and the points-counter refresh —
all match the reference value-for-value (`crates/world-core/src/world.rs:17990`).
The other two handlers are not ported. `HandleUnlearnSkillOpcode`
(`CMSG_UNLEARN_SKILL`, the unlearn-profession button) is unhandled: the opcode
parses through the typed crate but reaches the generic "unhandled in-world
opcode" warn-and-drop arm (F1, minor — confirms/expands CombatHandler F5).
`HandleTalentWipeConfirmOpcode` (`MSG_TALENT_WIPE_CONFIRM`, the talent-reset
purchase from a trainer) is likewise unhandled (F2, major — no way to reset
talents in-world). The pet talent-aura refresh after a learn/wipe
(`Pet::CastOwnerTalentAuras`) is also absent (F3, minor; pets are minimal per
m4s). Constants (`MAX_TALENT_RANK = 5`, class mask `1 << (class-1)`, row gate
`Row * MAX_TALENT_RANK`) were opened in the upstream headers and verified.

# Findings

## F1: CMSG_UNLEARN_SKILL is unimplemented (unlearn-profession) [severity: minor]
- C++: src/game/Entities/SkillHandler.cpp:69-81 (`HandleUnlearnSkillOpcode`) —
  reads `skill_id`; if `GetSkillInfo(skill_id, entry.flags & SKILL_FLAG_CAN_UNLEARN)`
  matches (the skill is flagged unlearnable), calls
  `SetSkillStep(uint16(skill_id), 0)` to drop the profession/skill. Otherwise
  returns silently (non-unlearnable skills cannot be dropped).
- Rust: no dispatch arm for `CMSG_UNLEARN_SKILL` (0x0202) in
  bin/vanilla-world-server/src/server.rs. The opcode IS modeled in the vanilla
  typed crate (`ClientOpcodeMessage::CMSG_UNLEARN_SKILL`,
  wow_world_messages-0.3.0/src/world/vanilla/opcodes.rs:216), so the frame
  parses, falls through the in-world `_ => {}` (server.rs:2229), is not a
  movement relay, and lands on
  `tracing::warn!(opcode, "unhandled in-world opcode")` (server.rs:2271). It
  warns and drops — no silent-ignore, but no behavior.
- Difference: a player clicking "unlearn" on a profession (e.g. dropping
  First Aid, skill 129, which carries `SKILL_FLAG_CAN_UNLEARN`) sees nothing;
  the skill line and its spells remain. The CAN_UNLEARN gate is also unenforced
  (would matter once an unlearn path exists — e.g. a class skill without the
  flag must NOT be droppable). No `set_skill_step`/skill-removal engine verb
  exists yet in crates/world-core (grep for `set_skill_step`/`SetSkillStep`
  finds only the SkillTiers bounds lookup in crates/dbc, an unrelated symbol).
- Suggested fix: add a `CMSG_UNLEARN_SKILL` arm that looks up the skill's
  `SkillRaceClassInfo` flags, and only when `CAN_UNLEARN` is set, clears the
  skill line (step 0) and removes its granted spells, mirroring `SetSkillStep(id,0)`.
- Resolution: `CMSG_UNLEARN_SKILL` (0x0202, Opcodes.h:552 == the crate's 0x0202) had no dispatch arm; it now dispatches at `ClientOpcodeMessage::CMSG_UNLEARN_SKILL` in `bin/vanilla-world/src/server.rs` -> `MapHandle::unlearn_skill` -> `fn unlearn_skill` in `crates/world-core/src/world.rs`. The CAN_UNLEARN gate the finding asked for is `Dbc::skill_can_unlearn` (`crates/dbc/src/lib.rs`), which filters `SkillRaceClassInfo` by the player's race and class masks and tests `flags & 0x020` - `SKILL_FLAG_CAN_UNLEARN` = 0x020 verified by number at DBCEnums.h:121 - so a class/weapon skill without the flag is still undroppable, exactly as `GetSkillInfo`'s lambda gates SkillHandler.cpp:76-79. The removal then zeroes the line's three `PLAYER_SKILL_INFO_1_1` words (base 718 = 0x212 + `UNIT_END` 188, UpdateFields.h:216/176/31), unlearns its auto-trained spells via `Dbc::skill_trained_spells`, and deletes the persisted row through `entities::delete_skill` - which is exactly `SetSkillStep(id, 0)` -> `SetSkill(itr, 0, 0)` (Player.cpp:5412-5432: the same three words zeroed, `UpdateSkillTrainedSpells(id, 0)`, row marked SKILL_DELETED). Report path `bin/vanilla-world-server/` is dead; the binary is `bin/vanilla-world/`.

## F2: MSG_TALENT_WIPE_CONFIRM is unimplemented (talent reset at trainer) [severity: major]
- C++: src/game/Entities/SkillHandler.cpp:38-67 (`HandleTalentWipeConfirmOpcode`)
  — reads the trainer `guid`, validates interactable trainer
  (`GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TRAINER)`) and
  `CanTrainAndResetTalentsOf(_player)`; calls `_player->resetTalents()`. On no
  talents it echoes an empty `MSG_TALENT_WIPE_CONFIRM` (uint64 0 + uint32 0);
  on success it casts spell 14867 ("Untalent Visual Effect") on the player and
  refreshes pet talent auras. `resetTalents()` is where the gold cost and
  per-spec reset multiplier live.
- Rust: no dispatch arm for `MSG_TALENT_WIPE_CONFIRM` (0x02AA) in
  bin/vanilla-world-server/src/server.rs (grep `TALENT_WIPE|talent_wipe|
  reset_talents` across crates/+bin/ returns nothing). The opcode is modeled in
  the typed crate (`MSG_TALENT_WIPE_CONFIRM(MSG_TALENT_WIPE_CONFIRM_Client)`,
  opcodes.rs:279) so it parses and reaches the same warn-and-drop arm
  (server.rs:2271).
- Difference: a player who pays a trainer to reset talents gets no reset, no
  gold deduction, no visual, and no acknowledgement packet. Combined with
  `LearnTalent` being one-way (a learned rank can only be replaced by a higher
  rank, never refunded), there is no in-world path to undo talent spending —
  a misclicked talent is permanent. This is the observable gap, not just a
  missing opcode. `Player::resetTalents` itself (cost curve, spec multiplier,
  spell removal sweep) is unported.
- Suggested fix: port `Player::resetTalents` (sweep learned talent-rank spells,
  refund points, apply the escalating reset cost) and add an
  `MSG_TALENT_WIPE_CONFIRM` arm gating on an interactable trainer and echoing
  the empty-on-no-talents response, mirroring lines 38-67.
- Resolution: `MSG_TALENT_WIPE_CONFIRM` (0x02AA, Opcodes.h:720 == the crate's 0x02AA) had no dispatch arm and `Player::resetTalents` was unported, so a misclicked talent was permanent. It now dispatches at `ClientOpcodeMessage::MSG_TALENT_WIPE_CONFIRM` in `bin/vanilla-world/src/server.rs` -> `MapHandle::talent_wipe_confirm` -> `fn talent_wipe_confirm` in `crates/world-core/src/world.rs`, which gates on `creature.npc_flags & npcflag::TRAINER` (0x0010 == `UNIT_NPC_FLAG_TRAINER`, Unit.h:514) plus `talent::can_reset_talents_of` - the `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TRAINER)` + `CanTrainAndResetTalentsOf` pair - then calls `fn reset_talents` and, on success, casts spell 14867 ("Untalent Visual Effect") on the player. `fn reset_talents` ports `Player::resetTalents` (Player.cpp:3798-3856): the talent sweep gated on the tab's ClassMask, `unlearn_spell` per rank spell, `update_free_talent_points`, and the escalating fee through `talent::next_talent_reset_cost` with the `reset_talents_cost`/`reset_talents_time` ramp persisted by `entities::save_talent_reset`. The false-return semantics match by reading: upstream returns false only when `GetMoney() < cost` (a player with no talents takes the `no_cost = true` arm and returns true), and the Rust likewise returns false only on `charge && money < cost`, which is where the empty `MSG_TALENT_WIPE_CONFIRM_Server { wiping_npc: 0, cost_in_copper: 0 }` is sent - so the C++ comment's "you have not any talent" branch is the insufficient-funds branch in both. The cost box itself is `fn send_talent_wipe_confirm` (`Player::SendTalentWipeConfirm`), reached from `crates/world-core/src/world/gossip_state.rs`. The pet-aura refresh half stays tracked as this report's F3.

## F3: pet talent-aura refresh after learn/wipe is absent [severity: minor]
- C++: src/game/Entities/SkillHandler.cpp:33-35 and 65-66 — after both
  `HandleLearnTalentOpcode` and `HandleTalentWipeConfirmOpcode`, if the player
  has a pet, `_player->GetPet()->CastOwnerTalentAuras()` re-applies the
  owner's talent-derived auras (e.g. Beast Mastery / Unleashed Fury scaling)
  to the pet.
- Rust: `learn_talent` (crates/world-core/src/world.rs:17990-18069) ends at
  `update_free_talent_points` with no pet hook; grep for
  `CastOwnerTalentAuras|cast_owner_talent|owner_talent_aura` across crates/+bin/
  returns nothing.
- Difference: a hunter/warlock who learns or resets a pet-scaling talent while
  the pet is summoned does not see the pet's auras update until the pet is
  re-summoned. Minor and partly shadowed by the minimal-pet scope (m4s) — pet
  talent-scaling auras are not modeled at all, so there is nothing to refresh
  today. Flag it so it is not lost when pet talent auras land.
- Suggested fix: once pet owner-talent auras exist, re-apply them after a
  successful learn (and after a future talent wipe).

# Acknowledged divergences
- `HandleLearnTalentOpcode` → `Player::LearnTalent` validation chain is a
  faithful idiom translation (singleton store -> `self.dbc`, `HasSpell` ->
  `player.spells.contains`, error-return -> early `return`). Verified
  step-by-step against C++ src/game/Entities/Player.cpp:19781-19900:
  - free-points gate / `talentRank >= MAX_TALENT_RANK` (cpp 19785-19789 ↔
    rust 17992-17995; `MAX_TALENT_RANK = 5`, DBCStructure.h, opened);
  - class-tab mask `getClassMask() & ClassMask` (cpp 19802 ↔ rust 18002-18005;
    `getClassMask() = 1 << (getClass()-1)`, Unit.h, opened — Rust's extra
    `.min(31)` is a defensive clamp, classes are 1-12, no behavior change);
  - current-max-rank descending scan (cpp 19806-19818 ↔ rust 18007-18019);
  - point-budget `CurTalentPoints < talentRank - curmax + 1` (cpp 19821 ↔
    rust 18020-18022, arithmetic widened to u64 to avoid underflow, same
    boundary);
  - prerequisite talent at `DependsOnRank` (cpp 19825-19840 ↔ rust 18024-18033);
  - required spell `DependsOnSpell` (cpp 19843 ↔ rust 18034-18036);
  - row gate `spentPoints < Row * MAX_TALENT_RANK` summed over the tree
    (cpp 19847-19878 ↔ rust 18038-18053, the `* 5` constant opened/verified);
  - zero-spell and already-known guards (cpp 19881-19890 ↔ rust 18054-18059);
  - prior-rank replacement: C++ `learnSpell(spellid,false,true)` unlearns lower
    ranks internally; Rust does it explicitly by unlearning rank-1 before
    learning the new rank (rust 18060-18067) — same observable spent-point
    accounting.
- `GetFreeTalentPoints` ↔ `free_talent_points` (rust 17954-17972): `level<10 ?
  0 : level-9` minus spent points; counter written to `PLAYER_CHARACTER_POINTS1`
  (1102) — matches m4q memory and the talent-pane field.

# Deferred (tracked)
None. KNOWN flags "LearnTalent is shipped (m4q)" (confirmed faithful) and
"Profession/skill unlearn may be unhandled" (confirmed — F1), but the
UPSTREAM_SYNC.md partial-port note does not list `CMSG_UNLEARN_SKILL` or
`MSG_TALENT_WIPE_CONFIRM` under a named "Missing — owners" task, so both are
untracked gaps (findings), not deferrals.

# Ledger & tag discrepancies
- KNOWN says "Toggle helm/cloak are cosmetic display flags" as if they belong
  to this slice. They do NOT live in SkillHandler.cpp: `CMSG_TOGGLE_HELM`
  (0x2B9) / `CMSG_TOGGLE_CLOAK` (0x2BA) are handled by
  `WorldSession::HandleShowingHelmOpcode`/`HandleShowingCloakOpcode` in
  src/game/Entities/CharacterHandler.cpp (each toggles a `PLAYER_FLAGS` bit).
  Out of scope for this file; not audited here — route to a CharacterHandler
  slice. (Both opcodes are modeled in the typed crate, opcodes.rs:282-283, and
  are not dispatched in server.rs — likely a CharacterHandler-slice finding.)
- `m4q-talents-spellmods` memory and UPSTREAM_SYNC.md describe LearnTalent
  validation as shipped; accurate. Neither mentions that the talent *reset*
  path (`MSG_TALENT_WIPE_CONFIRM` / `Player::resetTalents`) is absent — the
  ledger over-claims talent completeness by omission. Feeds a doc update.
- The `learn_talent` provenance tag (`upstream: Player::LearnTalent`,
  world.rs:17989) points at the correct symbol/file; verified.

# Out of scope
- `CMSG_TOGGLE_HELM` / `CMSG_TOGGLE_CLOAK` — cosmetic PLAYER_FLAGS toggles
  handled in CharacterHandler.cpp, not this file (see Ledger note).

# Coverage
- C++ symbols in slice: 3 (`HandleLearnTalentOpcode`,
  `HandleTalentWipeConfirmOpcode`, `HandleUnlearnSkillOpcode`).
  - mapped via tag/dispatch: 1 (`HandleLearnTalentOpcode` → `learn_talent`,
    faithful).
  - missing: 2 (`HandleUnlearnSkillOpcode` → F1; `HandleTalentWipeConfirmOpcode`
    → F2). Helper `Player::resetTalents` unported.
- Constants verified against upstream headers (opened, not trusted from tags):
  `MAX_TALENT_RANK = 5` (DBCStructure.h), `getClassMask = 1 << (getClass()-1)`
  (Unit.h), row gate `Row * MAX_TALENT_RANK` (Player.cpp:19877), pane field
  `PLAYER_CHARACTER_POINTS1 = 1102`. All match.
- Delegated (wow_srp/gtker): opcode bodies parsed by wow_world_messages
  (`CMSG_LEARN_TALENT` consumed; `CMSG_UNLEARN_SKILL` 0x0202 and
  `MSG_TALENT_WIPE_CONFIRM` 0x02AA modeled but undispatched). No hand-written
  wire here; no golden test required for this slice.
- Tests run: none (no TEST_CMD provided; read-only audit).
