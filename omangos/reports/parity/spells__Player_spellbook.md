---
area: spells (Player spellbook)
slice: Player::addSpell / learnSpell / removeSpell / SendInitialSpells / _addSpell, SMSG_SUPERCEDED_SPELL, SMSG_INITIAL_SPELLS, character_spell persistence
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-06-16
status: PARTIAL (F1-F4 verified resolved 2026-08-03 — the disabled-spell state, the removeSpell cascade and the persistence all landed; F5 filed open that pass — addSpell's other supersede arm, learning a lower rank while a higher one is known)
---

# Summary
The wire layouts and the happy-path learn flow are faithful: SMSG_INITIAL_SPELLS
(u8/ u16 count / [u16 id, u16 0] / u16 cd count / cooldowns) matches
`Player::SendInitialSpells` byte-for-byte, SMSG_SUPERCEDED_SPELL is hand-written
as `old << new` (correctly working around the swapped typed-crate field names),
SMSG_LEARNED_SPELL / SMSG_REMOVED_SPELL match, and prev-rank back-fill, passive
auto-cast on learn, and dependent skill-line grant are present and ordered like
the reference. The divergence is structural: the Rust player model represents the
spellbook as a bare `Vec<u32>` with no per-spell `active`/`disabled` state, so the
"superceded low rank becomes a disabled, non-sent spell" half of `addSpell` is not
implemented. A superseded lower rank stays in the book, is re-sent in
SMSG_INITIAL_SPELLS on every login, and is persisted as `active=true`. The
corresponding `removeSpell` reactivation/recursion logic is also absent. These are
not on the KNOWN "Missing — owners" list; KNOWN explicitly claims the supersede /
disabled-spell handling is shipped, so they are untracked gaps and a ledger
overclaim.

# Findings

## F1: superseded lower rank is never deactivated [severity: major]
- C++: `src/game/Entities/Player.cpp:3375-3420` (`Player::addSpell`) — when a
  higher rank is learned and a known lower rank has `GetSpellBookSuccessorSpellId`
  pointing at it, the lower `PlayerSpell` is set `active=false` (state CHANGED).
  `SendInitialSpells` (`:3025`) then skips `!active || disabled` spells, so only
  the highest active rank is ever sent to the client or counted.
- Rust: `crates/world-core/src/world.rs:28593-28631` (`learn_spell`) +
  `crates/world-core/src/session.rs:137-151` (SMSG_INITIAL_SPELLS builder).
  `player.spells` is `Vec<u32>` (`crates/world-core/src/entities.rs:381`) with no
  active/disabled flag. On supersede, `learn_spell` pushes the new rank and sends
  SMSG_SUPERCEDED_SPELL but leaves `prev` in the vec. The SMSG_INITIAL_SPELLS
  builder emits every entry of `player.spells` unconditionally.
- Difference: learn Frostbolt R1 then R2. C++: book holds R1(inactive)+R2(active),
  login sends only R2. Rust: book holds R1+R2, login sends BOTH as active spells.
  The client shows two ranks of the same spell in the spellbook on relog and on
  any `SMSG_INITIAL_SPELLS` resend, and the action bar may bind the stale rank.
  Persistence compounds it (F4). The trainer "Gray/known" check
  (`trainer_spell_state`, `:28476`) also keeps treating the lower rank as a live
  learned spell.
- Suggested fix: give the spellbook entry an `active`/`disabled` state (replace the
  `Vec<u32>` with a small struct or a map keyed by spell id), deactivate the prev
  rank on supersede, and filter `!active` in the SMSG_INITIAL_SPELLS builder, as
  `SendInitialSpells` does.
- Resolution: the book was a bare `Vec<u32>` with no active flag, so a superseded rank stayed active and was re-sent on every login. `Player.disabled_spells` (`crates/world-core/src/entities.rs`) now carries that state: `learn_spell` (`crates/world-core/src/world.rs`) computes `book_prev` as the known, still-active spell whose `dbc.spellbook_successor` names the spell being learned — upstream's `GetSpellBookSuccessorSpellId(m_spell.first) == spell_id` sweep, deliberately NOT the chain, since `chain.prev` also carries talent ranks — pushes it onto `disabled_spells`, sends `SMSG_SUPERCEDED_SPELL(old, new)` through `wire::superceded_spell_body`, and suppresses `SMSG_LEARNED_SPELL` on the rank-up exactly as `addSpell`'s `superceded_old` return does. The `SMSG_INITIAL_SPELLS` builder in `crates/world-core/src/session.rs` and the inspection reader in `crates/world-core/src/world/map_data_reads.rs` both filter `!player.disabled_spells.contains(spell)`, matching `SendInitialSpells`' `!active || disabled` skip. Live DB 2026-08-03: `vanilla.character_spell` holds 145,126 `active = false` rows against 1,384,697 active over 21,813 characters — the deactivation is running in production, not just in theory.

## F2: removeSpell does not reactivate the lower rank or unlearn higher ranks [severity: major]
- C++: `src/game/Entities/Player.cpp:3538-3669` (`Player::removeSpell`). Two
  behaviors absent in Rust: (a) `:3562-3565` recursively unlearns non-talent
  higher ranks via `GetSpellChainNext`; (b) `:3626-3664` when the removed spell was
  the active top rank, it re-activates the previous rank (`addSpell(prev_id,
  true, ...)`), copies the dependent flag, and sends `SMSG_SUPERCEDED_SPELL(spell,
  prev)` to downgrade the book/action bar. Only when no lower rank takes its place
  does it send `SendRemovedSpell` (`:3667`).
- Rust: `crates/world-core/src/world.rs:28771-28801` (`unlearn_spell`). Removes the
  single requested spell, always sends SMSG_REMOVED_SPELL, deletes its row, drops a
  passive aura. No higher-rank recursion, no lower-rank reactivation, no downgrade
  supersede.
- Difference: a player with Frostbolt R1+R2 who unlearns R1 (e.g. a talent reset or
  GM `.unlearn`) in C++ also loses R2 (higher ranks cascade). In Rust R2 survives
  with its prerequisite gone. Conversely, unlearning the top rank in C++ leaves the
  player with the working lower rank re-activated; in Rust the player is left with
  the (currently still-active per F1) lower rank but no downgrade packet, so client
  state can desync. Combined with F1 the two bugs partly mask each other but leave
  the spellbook in states the client never sees in retail.
- Suggested fix: port the `GetSpellChainNext` higher-rank recursion and the
  prev-rank reactivation/downgrade-supersede tail once the active/disabled state
  from F1 exists.
- Resolution: `unlearn_spell` (`crates/world-core/src/world.rs`) now runs both absent halves of `Player::removeSpell`. (a) `higher_ranks` — every known spell whose `chain_node(s).prev == spell` — is unlearned recursively before the removal, upstream's `GetSpellChainNext` loop, and the `spell_learn_spell` dependents are removed first via `spell_store.learned_spells(spell)`, matching removeSpell's ordering. (b) When the removed spell was active (`was_active`, i.e. not in `disabled_spells`) and its `chain.prev` is sitting disabled, the prev rank is re-activated (`disabled_spells.retain` + `entities::set_spell_active(prev, true)`) and the client gets the downgrade `wire::superceded_spell_body(spell, prev)` instead of `SMSG_REMOVED_SPELL` — upstream's `cur_active && nextId == spell_id` arm and its `if (!prev_activate) SendRemovedSpell` tail. Not modelled, no observable effect on book contents: the `PlayerSpell::dependent` flag copy, and upstream's talent branch re-learning the lower talent rank via `learn_low_rank`.

## F3: addSpell does not learn dependent spells (SpellLearnSpell map) [severity: minor]
- C++: `src/game/Entities/Player.cpp:3464-3477` (`Player::addSpell`) — after a
  learn, iterates `GetSpellLearnSpellMapBounds` and learns each non-autoLearned
  dependent spell (`learnSpell`/`addSpell`). `removeSpell` (`:3545-3547`) removes
  them symmetrically.
- Rust: `crates/world-core/src/world.rs:28593-28656` (`learn_spell`) handles
  prev-rank back-fill, passive cast, and skill grant, but has no equivalent of the
  SpellLearnSpell dependent-spell loop; `unlearn_spell` has no dependent removal.
- Difference: spells whose learning teaches an additional separate spell via the
  spell_learn_spell relation (not the rank chain, not a SPELL_EFFECT_LEARN_SPELL
  cast) will not grant/remove the dependent. Concrete impact in 1.12 is limited
  (most are covered by SPELL_EFFECT_LEARN_SPELL casts which the spell-effect path
  handles, or by skill-trained spells), so severity is minor, but it is a real gap
  vs the reference and is not tracked.
- Suggested fix: port the SpellLearnSpell map iteration in both learn and unlearn
  once a spell_learn_spell data source exists; if the data is genuinely absent,
  this should be ledgered as a tracked gap rather than silently omitted.
- Resolution: `learn_spell` (`crates/world-core/src/world.rs`) now iterates `self.sim.spell_store.learned_spells(spell)` after the learn — upstream addSpell's `GetSpellLearnSpellMapBounds` loop over the non-`autoLearned` nodes — calling `learn_spell` for `active` nodes and `learn_spell_disabled` for inactive ones, and `unlearn_spell` removes the same set before the parent, matching removeSpell's leading dependent sweep. The data half landed under `spells__SpellMgr_chains_groups#F2`; live DB 2026-08-03 `vanilla.spell_learn_spell` holds 9 rows, two of them `active = 0` (17002->24867, 24866->24864), so the disabled arm is reachable and not dead code.

## F4: superseded lower rank is persisted as active=true [severity: minor]
- C++: superseded lower rank is saved with `active=0` (the PlayerSpell active flag
  is part of `_SaveSpells`), so it survives relog as inactive and is filtered out of
  SendInitialSpells.
- Rust: `crates/world-core/src/entities.rs:2869-2889` (`save_spell`) always inserts
  `active = true`; `load_spells` (`:2180-2190`) selects `WHERE ... AND active`. The
  schema has an `active` column but the supersede path never sets it false (no code
  path writes `active=false`).
- Difference: a direct consequence of F1 at the persistence layer — every rank a
  player ever learned is reloaded as active. Resolving F1 should also write
  `active=false` for the deactivated rank here.
- Suggested fix: once F1 tracks active state, plumb it into `save_spell` (and an
  update on supersede) instead of the hardcoded `true`.
- Resolution: `save_spell` still inserts `active = true`, which is correct — `_SaveSpells` writes the flag independently — and the supersede path now flips it. `learn_spell` submits `entities::set_spell_active(&pool, counter, book_prev, false)` on the superseded rank and `unlearn_spell` re-sets it `true` on reactivation; both land in `set_spell_active` (`crates/world-core/src/entities/player/spells.rs`, `UPDATE vanilla.character_spell SET active = $3 WHERE character_guid = $1 AND spell = $2`). The load side changed with it: `load_spells` no longer filters `WHERE ... AND active` but returns `(all, disabled)`, pushing `!row.active` rows into the disabled list, so an inactive rank survives relog in the book and is merely excluded from `SMSG_INITIAL_SPELLS` — `_LoadSpells`' behaviour. Live DB 2026-08-03: 145,126 persisted `active = false` rows.

## F5: learning a LOWER rank while a higher rank is known adds it ACTIVE [severity: minor]
Filed 2026-08-03 while auditing `#F1`. `#F1` closed the forward direction of `addSpell`'s supersede
sweep (a new higher rank deactivates the known lower one); this is the sweep's other arm, which was
never ported.
- C++: `Player::addSpell` (`Entities/Player.cpp:3384-3417`) walks the book comparing
  `GetSpellBookSuccessorSpellId(m_spell.first)` against the spell being learned. Besides
  `nextId == spell_id` (the ported arm), it has `else if (m_spell.first == spell_id)`: the spell
  being learned is the SUCCESSOR-of-nothing lower rank of an already-known higher rank, so the NEW
  entry is stored with `active = false`, the known higher rank is un-`disabled`, and
  `SendSupercededSpell(spell_id, m_spell.first)` tells the client the lower rank is represented by
  the higher one. It is the reason `addSpell` can return `false` for a spell it did add.
- Rust: `learn_spell` (`crates/world-core/src/world.rs`) computes only
  `book_prev = known spell whose dbc.spellbook_successor(known) == spell`. There is no lookup in the
  other direction (`spellbook_successor(spell)` is never called — `rg spellbook_successor crates/`
  has exactly one consumer), so the lower rank is pushed active, announced with
  `SMSG_LEARNED_SPELL`, and persisted `active = true`.
- Difference: a player who knows Frostbolt R2 and is then granted R1 directly (a GM `.learn`, a
  quest/level reward that skips the trainer, a `spell_learn_spell` dependent, or the prev-rank
  back-fill running for a rank the successor sweep does not cover) ends up with both ranks active,
  both sent in `SMSG_INITIAL_SPELLS`, and two ranks of one spell in the client spellbook — the exact
  symptom `#F1` fixed, reached from the other side.
- Reachability: NOT measured. It needs the set of grants that hand out a rank below one already
  known; the trainer path cannot reach it (`trainer_spell_state` greys a rank whose successor is
  known), so it is `.learn`, quest/level rewards and dependent grants only.
- Suggested fix: in `learn_spell`, when `dbc.spellbook_successor(spell)` names a spell the player
  already knows and has active, push the new spell straight onto `disabled_spells`, persist it
  `active = false`, and send `wire::superceded_spell_body(spell, higher)` instead of
  `SMSG_LEARNED_SPELL`.
- Owner slice: `crates/world-core/src/world.rs` (`learn_spell`).
- Resolution: **REFUTED — the port is faithful and no code changed.** This finding read
  `addSpell`'s `else if (m_spell.first == spell_id)` arm (`Player.cpp:3402-3416`) as "the spell being
  learned is the lower rank of an already-known higher rank". It is not. `m_spell.first` is the **map
  key of the entry being iterated**, and `m_spells[spell_id] = newspell` runs at `:3422` — *after* the
  sweep. So that arm can only trip when `spell_id` is ALREADY in `m_spells`, which the enclosing
  `!disabled_case` branch has excluded. The sweep is one-directional by construction: it asks
  `GetSpellBookSuccessorSpellId(known) == spell_id`; the reverse is never asked.
  **Upstream stores a fresh lower rank ACTIVE and returns `true` → `SMSG_LEARNED_SPELL`, exactly as
  this port does.**
- Measured against the live DB rather than argued: of 21,812 characters, `character_spell ⋈
  spell_chain` finds **41** holding two active ranks of one chain — all 41 on the same pair
  (27681/27841), which carry no `SupercededBySpell` link between them. **Zero** characters hold two
  active ranks of a forward-linked chain. The 9 `spell_learn_spell` rows, the only re-entry that could
  make `m_spell.first == spell_id` reachable, contain no rank-chain step.
- The refutation is pinned rather than merely asserted:
  `a_lower_rank_learned_under_a_known_higher_one_stays_active`. **And it was proved non-vacuous** by
  temporarily applying this finding's own suggested fix, which fails it — *"neither rank is
  deactivated: the sweep only looks forward"*. The test deliberately seeds
  `spellbook_successor(116) = 205`; with the empty index it would have passed while asserting nothing,
  which is exactly the trap two other green tests fell into today.
- Talent-counter check, because this is the machinery behind `entities__Player_talents#F4`:
  `learn_spell` routes talent ranks through `talent_lower_ranks` → `unlearn_spell` (upstream's
  `if (talentPos)` branch), so the supersede path is never reached for a talent and
  `spent_talent_points` cannot drift. Nothing changed, so `5e6dcd2d` is unaffected.

# Acknowledged divergences
- SMSG_SUPERCEDED_SPELL hand-written body (`crates/wire/src/lib.rs:398-410`,
  `old << new`) is the parity-bearing artifact replacing the swapped-field typed
  model; verified byte-for-byte against `Player::SendSupercededSpell`
  (`Player.cpp:3080-3086`). Call site (`world.rs:28620`) correctly routes through it.
- SMSG_INITIAL_SPELLS / InitialSpell typed model (wow_world_messages 0.3.0) layout
  matches `SendInitialSpells` exactly (verified the generated writer). Delegation to
  the typed crate is as MAPPING prescribes.
- manager-singleton -> owned service, GUID u64 -> ObjectGuid, log+continue ->
  early-return idioms present and behavior-preserving in the learn/skill paths.
- Passive auras are re-applied at login from the loaded spellbook
  (`world.rs:18768-18789`), matching the cast-passive-on-known behavior.
- prev-rank back-fill on a skipped-rank grant (`world.rs:28599-28610`) matches
  `addSpell`'s `GetPrevSpellInChain` recursion for the common case.

# Deferred (tracked)
- SMSG_INITIAL_SPELLS cooldown block is sent empty
  (`session.rs:149 cooldowns: Vec::new()`) whereas `SendInitialSpells:3036-3073`
  fills it from `m_cooldownMap`. The cooldown subsystem is a separate slice; this is
  the login snapshot of it. Noted as a known boundary of this slice rather than a
  spellbook finding — but it is NOT explicitly in the KNOWN "Missing — owners" list
  for the spellbook, so it should be confirmed as tracked under the cooldown owner.

# Ledger & tag discrepancies
- KNOWN claims "the lower-rank supersede (disabled spell)" is handled by addSpell
  and that supersede rank upgrades are shipped. The *upgrade announcement*
  (SMSG_SUPERCEDED_SPELL on learn) is shipped, but the *disabled-spell* half (mark
  lower rank inactive, exclude from SendInitialSpells, persist inactive) is NOT —
  see F1/F4. The ledger overclaims; recommend narrowing the note to
  "supersede announcement shipped; lower-rank deactivation pending".
- KNOWN does not mention `removeSpell`'s higher-rank cascade / lower-rank
  reactivation (F2) or the SpellLearnSpell dependent map (F3); these are untracked
  gaps, not deferrals.
- Provenance tag on `learn_spell` (`world.rs:28592 upstream: Player::learnSpell`) is
  imprecise: the function is a merge of `learnSpell` + most of `addSpell`. Not a
  wrong-file tag, but the body implements `addSpell` and should cite it too.

# Out of scope
- Eluna `OnLearnSpell` hook (`Player.cpp:3519-3522`) — Do-NOT-port (Eluna).

# Coverage
- C++ symbols in slice: SendInitialSpells, SendSupercededSpell, SendRemovedSpell,
  addSpell, learnSpell, removeSpell, IsNeedCastPassiveLikeSpellAtLearn (7).
  Mapped via Rust counterparts: SendInitialSpells -> session.rs builder;
  SendSuperceded/Removed -> wire + world.rs; addSpell+learnSpell -> learn_spell;
  removeSpell -> unlearn_spell; passive-on-learn -> learn_spell passive block.
  Not separately mapped: `_addSpell` (no such split in 1.12 here; addSpell is the
  unit). No unmapped/missing top-level symbol.
- Constants verified against upstream lines: SMSG_SUPERCEDED_SPELL 0x012C, SMSG_
  INITIAL_SPELLS 0x012A (typed OPCODE), SMSG_REMOVED_SPELL 0x0203, InitialSpell slot
  word = 0 (`Player.cpp:3029` "not slot id"). All match.
- Delegated (wow_world_messages): SMSG_INITIAL_SPELLS / InitialSpell — layout
  verified against generated writer; no dedicated golden byte test found for the
  spellbook opcodes (the supersede body has an inline rationale but no pinned test).
  Missing golden test for these migrated opcodes is a minor gap (not movement/auth).
- Tests run: `cargo test -p world-core spell` — 31 passed, 4 ignored (need
  Postgres), 0 failed. None exercise the spellbook supersede / SMSG_INITIAL_SPELLS
  layout / removeSpell paths above.
