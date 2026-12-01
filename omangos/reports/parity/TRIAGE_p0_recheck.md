# P0 re-triage — 2026-08-02

Scope: every still-`OPEN` `P0` row in `reports/parity/BURNDOWN.tsv` (103 findings).
Oracle: `../mangos-classic` @ `2137d9922` (verified).
Reachability measured against `postgres://mangos@127.0.0.1/mangos`, schema `vanilla`,
**21,811** live characters / **4,245** quest templates. Read-only: no `.rs` file and no
`BURNDOWN.tsv` was edited.

**Result of 103: 10 FIXED, 11 PARTIAL (stay open — 4 of them complete in the uncommitted working
tree), 0 REFUTED outright, 78 still OPEN, 3 BLOCKED, 1 DUP; 4 stale-ledger states.**

## Two things a fixer must read before touching anything

### 1. The working tree is half-applied, and it matters for six findings

`crates/world-core/src/world.rs` (**+492 lines**) and `crates/world-core/src/spells.rs` are dirty
and **absent from HEAD**. Two large pieces of work sit in them with no caller:

- **`SpellStacker` is ported but unwired.** `spells.rs` now carries
  `is_stackable_aura_effect` (`:1840`), `is_stackable_spell` (`:2081`),
  `is_spell_stackable_with_spell` (`:2103`) and
  `is_spell_stackable_with_spell_for_different_casters` — the whole rule table
  `AURA_STACKING_SWEEP#F1` says is unported. **Nothing outside `spells.rs` calls any of them**
  (`rg` over the workspace: only `spells.rs`'s own internal calls). `RemoveNoStackAurasDueToAuraHolder`
  and its call site in `apply_spell_auras` are still missing, so behaviour at HEAD is unchanged.
- **Four opcodes were dispatch-less for most of this triage and completed under me.** When I began,
  `MapCommand::SelfRes` / `QuestConfirmAccept` / `QuestPushResult` / `QuestlogSwapQuest`, the
  `MapHandle` methods, the map handlers, `PLAYER_SELF_RES_SPELL = 1224` (`world.rs:445`),
  `quest_dividers` and `self_res_spells` all existed with **zero callers** and no `server.rs` arm.
  Partway through, `bin/vanilla-world/src/server.rs` gained `+66` lines and the four arms appeared —
  `:2095` `CMSG_QUESTLOG_SWAP_QUEST`, `:2102` `CMSG_QUEST_CONFIRM_ACCEPT`, `:2109`
  `MSG_QUEST_PUSH_RESULT` (relaying the guid out of the **body**, correctly), `:2120` `CMSG_SELF_RES`
  — plus a dispatch-coverage test at `:4888-4916`.

  **`DISPATCH_COVERAGE_OPCODES#F4/#F5/#F6/#F8` are therefore complete end-to-end in the WORKING TREE
  and absent from HEAD.** They stay `open` because this triage's evidence bar is *at HEAD*, and
  because none of it has been through `just check`. The fixer's job on these four is
  **confirm-and-commit, not write** — do not re-implement them.

### 2. One finding's suggested fix is already written and would be a regression if re-derived

`auras__SpellAuras_handlers#F2`'s `UNIT_FLAG_IMMUNE` half landed — and landed **wrong for players**.
Filed as the new `auras__SpellAuras_handlers#F5`
(`reports/parity/auras__SpellAuras_handlers.md:186`): `world.rs:57792-57798` pushes a bare
`UNIT_FIELD_FLAGS = 0x8000_0000` (or `0`) for a player instead of read-modify-writing
`player.unit_flags`, clobbering `UNIT_FLAG_PLAYER_CONTROLLED` and the `UNIT_FLAG_IN_COMBAT` the
combat-flag work sets two lines away at `world.rs:28250`. The creature arm immediately above it is
correct; only the player arm is wrong, and its "a player's flag word is derived (no persistent
field)" comment is stale (`entities.rs:206-209`, `player_create.rs:370`).

## Stale ledger states found (4)

| finding | ledger says | reality | failure mode |
|---|---|---|---|
| `quests__QuestHandler#F3` | OPEN | FIXED at `world.rs:46178-46182` | `## Resolution` section, no `- Resolution:` bullet (mode 1) |
| `conditions__Conditions#F2` | OPEN | FIXED — the requested comment landed | `## Resolution (2026-06-14)` section, no bullet (mode 1) |
| `spells__Spell_lifecycle#F5` | OPEN, "unreachable, no caller" | FIXED **and** the reachability premise inverted — auto-shot now exists and calls it | `## Resolution (2026-06-14)` section, no bullet (mode 1) |
| `conditions__Conditions#F3` | OPEN, resolution says "non-reachable, no permanent skill bonus is modeled anywhere" | that premise is now FALSE — `SkillRank::perm_bonus` exists; the finding is LIVE for 16,430 characters | a resolution retiring a finding on a premise that later changed (mode 4, inverted) |

---

# Per-finding verdicts

## FIXED (10)

### `DISPATCH_COVERAGE_AURAS#F23` — aura 75 `SPELL_AURA_MOD_LANGUAGE` — **FIXED**
`forced_language(auras) -> Option<u32>` at `crates/world-core/src/world/spell_math.rs:480-487`
(`const MOD_LANGUAGE: u32 = 75`, takes the **front** aura's misc like upstream's
`ModLangAuras.front()`), called at `crates/world-core/src/world.rs:44465`
`let spoken = forced_language(self.sim.aura.book.of(player_guid)).unwrap_or(language);` inside the
GM/emote branch of the chat handler — i.e. exactly `HandleMessagechatOpcode`'s override point. Test
`spell_math.rs:2486 a_mod_language_aura_overrides_the_spoken_language`. Owning file:
`crates/world-core/src/world.rs` (already changed).

### `MOVEMENT_SWEEP#F1` — `CMSG_MOVE_TIME_SKIPPED` unhandled — **FIXED**
Arm at `bin/vanilla-world/src/server.rs:2927` `ClientOpcodeMessage::CMSG_MOVE_TIME_SKIPPED(skipped)
=> map.move_time_skipped(...)`; relay body builder `time_skipped_relay_body`
(`crates/world-core/src/world.rs:494-500`) writes the **packed** mover guid + the u32, matching
`HandleMoveTimeSkippedOpcode`'s `data << mover->GetPackGUID(); data << timeSkipped;`. Guarded by
`server.rs:4792 move_time_skipped_is_dispatched`. Owning file: `bin/vanilla-world/src/server.rs`.

### `spells__Spell_lifecycle#F5` — `TakeAmmo` not modeled — **FIXED** (and its "unreachable" premise is dead)
`consume_ranged_ammo` (`crates/world-core/src/world.rs:61842-61865`) reproduces `Spell::TakeAmmo`
(`Spell.cpp:4314-4342`) arm for arm: `RangedShotDraw::Nothing` (wand) → no-op;
`ThrownDurability` → `durability_point_loss_for_slot(shooter, EQUIPMENT_SLOT_RANGED)` (upstream's
`GetMaxStackCount() == 1` branch); `ThrownStack` → `destroy_item(..., 1)`; `Ammo` →
`take_item(shooter, ammo_id, 1)`. Called from `fire_auto_shot` (`world.rs:61751`), which cancels the
loop when it returns false (`SPELL_FAILED_NO_AMMO`). **The finding's "currently unreachable —
ranged auto-attack is not simulated at all" is now false**: the whole auto-repeat loop exists.
REGRESSION NOTE for anyone re-deriving this: the thrown-weapon arms are the ones that matter for the
bot fleet; they are already correct, do not "simplify" them into the ammo arm.

### `auras__SpellAuras_shapeshift_mount#F3` — aura 82 `WATER_BREATHING` — **FIXED**
`water_breathing_multiplier` (`crates/world-core/src/world/aura_state.rs:923-941`) returns `0.0`
while any aura-82 holds and otherwise the `(100+amount)/100` product over aura-155, mirroring
`HandleWaterBreathing` + `GetTotalAuraMultiplier`; `refresh_water_breathing` (`:948-956`) writes it
into `PlayerEnvironment::set_breathing_multiplier`, and it is called from the aura side-effect path
at `aura_state.rs:904`. The drowning timer reads it at `environment.rs:334`/`:459`.

### `combat__Unit_power#F1` — no periodic creature health/power regen — **FIXED**
`regenerate_creatures` (`crates/world-core/src/world.rs:21183-21217`) heals
`(creature.max_health / 3).max(1)` per beat for a `regenerates_health` creature that is neither an
attacker nor anyone's target — *not* a snap to full — on `CREATURE_REGEN_EVERY_TICKS = 10`
(`world.rs:367`, 10 × 500 ms = the 5 s `REGEN_TIME_FULL_UNIT`), driven from `update_tick` at
`world.rs:20099`. The power half is `regenerate_creature_power` (`:21230`), correctly *not* gated on
being out of combat (the split lives in `IsRegeneratingPower`'s `REGEN_FLAG_POWER_IN_COMBAT`).

### `auras__SpellAuras_charm_possess_fear#F3` — confuse/fear do not suppress hostile references — **FIXED**
`crates/world-core/src/world.rs:57435-57440`:
`if matches!(kind, auras::AURA_MOD_CONFUSE | auras::AURA_MOD_FEAR) { if apply {
self.sim.threat_state.suppressed.insert(holder); } else if !self.unit_suppresses_threat(holder) {
self.sim.threat_state.suppressed.remove(&holder); } }` — the insert/remove plus the
`IsSuppressedTarget`-equivalent re-check the finding asked for. `select_next_victim` honours it at
`world/threat_state.rs:444`/`:476` (`isOnline()` false for a suppressed reference).

### `quests__QuestHandler#F3` — repeatable turn-in icon — **FIXED** (stale ledger, mode 1)
`crates/world-core/src/world.rs:46178-46182`:
`if quest.is_repeatable() && quest.method != 2 { quests::dialog::REWARD_REP } else { … REWARD2 }`,
and the involved-branch auto-complete arm now yields `REWARD_REP` at `:46212`. Matches
`QuestHandler.cpp:677-681`. The report carries a `## Resolution` section claiming this since
2026-06-14 with no `- Resolution:` bullet, so the ledger never saw it.

### `handlers__MiscHandler#F4` — `SetSelection` does not publish `UNIT_FIELD_TARGET` — **FIXED**
The finding was held open solely for the possess-mover mirror. That is now
`crates/world-core/src/world.rs:16018-16021`:
`let mover = task.client_mover(player); if mover != player { task.broadcast_target_field(mover,
target); }` — the port of `if (Unit* mover = _player->GetMover()) if (mover != _player)
mover->SetSelectionGuid(guid)`. The other two halves (`broadcast_target_field` at `:16010`,
`reveal_faction_of`) were already closed under `DISPATCH_COVERAGE_OPCODES#F17`.

### `handlers__MiscHandler#F6` — `SetActionButton` accepts unknown types — **FIXED**
`crates/world-core/src/world.rs:57179`
`if (action != 0 || kind != 0) && !action_button_type_admitted(kind) { return; }`, in front of the
store, with the clearing branch deliberately exempt (matching upstream running the type switch only
on the non-clearing branch). `action_button_type_admitted` (`world.rs:458-471`) admits
`{0x00, 0x40, 0x41, 0x80}`; all four verified **by number** against
`classic/src/game/Entities/Player.h:150-154`
(`ACTION_BUTTON_SPELL=0x00`, `C=0x01`, `MACRO=0x40`, `CMACRO=C|MACRO`, `ITEM=0x80`).

### `conditions__Conditions#F2` — `CONDITION_QUESTTAKEN` drops `!rewarded` — **FIXED** (stale ledger, mode 1)
The finding's own verdict was "no reachable divergence today" and its only suggested action was
"add a comment tying the relaxation to the *rewarded leaves the log* invariant". That comment is at
`crates/world-core/src/conditions.rs:305-307`, and the invariant is enforced at
`crates/world-core/src/world/questgiver_ops.rs:594-598` (`player.quest_log.remove(index)` then
`completed_quests.insert(quest)` on a non-repeatable reward). Nothing left to do.

## PARTIAL — real progress landed, finding stays OPEN (11)

### `SPELL_CAST_SWEEP#F2` — fully-absorbed damage — **PARTIAL**
DONE: the aura half. `world.rs:38327-38335` now computes `let landed = damage;` (the reference's
`takenOrAbsorbedDamage`) and runs `aura_state::interrupt_auras(self, target, interrupt_mask)` on
`landed > 0`, **before** the `if damage == 0 { return absorbed; }` bail at `:38373`, with the
`DamageKind::Direct => DAMAGE_INTERRUPT_MASK | NON_PERIODIC_DAMAGE` split.
REMAINING: the **channel break**. Upstream puts `if (Spell* spell =
victim->GetCurrentSpell(CURRENT_CHANNELED_SPELL)) if (ChannelInterruptFlags & actionInterruptFlags)
InterruptSpell(...)` inside the same `takenOrAbsorbedDamage` block (`Unit.cpp:949-952`). The port's
copy lives at `world.rs:29231-29235` inside `spell_pushback`, which is only reached at `:38389` —
after the bail. A fully-absorbed hit still does not break a `DAMAGE`-flagged channel.
Owning file: `crates/world-core/src/world.rs`. **Needs world.rs.**

### `combat__Unit_target_selection#F2` — `UNIT_FLAG_IN_COMBAT` never on the wire — **PARTIAL**
DONE: `refresh_combat_flag` (`world.rs:28068-28092`) sets/clears `0x0008_0000` on
`creature.unit_flags` **and** `player.unit_flags` and broadcasts `UNIT_FIELD_FLAGS` (46) only on the
flip; called from `begin_attack` (`:27456`), `end_attack` (`:27496`), the regen beat (`:21171`) and
the aura path (`:58550`).
REMAINING: `UNIT_FLAG_PET_IN_COMBAT` (0x0000_0800). Upstream `Unit::SetInCombatState`
(`Unit.cpp:8199-8201`) sets it **on the owned/charmed unit itself** when `HasCharmer() ||
!GetOwnerGuid().IsEmpty()`, and `ClearInCombat` (`:8327`) clears it. In the port the constant exists
(`world.rs:543`) but is referenced **only** by `MORPH_PRESERVED_UNIT_FLAGS` — never written on
aggro. Owning file: `crates/world-core/src/world.rs`. **Needs world.rs.**

### `combat__Unit_target_selection#F5` — no attack-swing-cancel on stop — **PARTIAL**
DONE for the `Spell::finish` path: `stop_auto_attack_on_finish` (`world.rs:29873-29876`) sends
`SMSG_CANCEL_COMBAT` to a player caster after `end_attack`.
REMAINING: the `AttackStop` path the finding is actually about. `end_attack`
(`world.rs:27634-27669`) broadcasts `SMSG_ATTACKSTOP` to observers and refreshes the combat flag,
but never sends the player-specific cancel — so a server-initiated stop (victim died, GM despawn)
still leaves the client swinging. Upstream: `Unit.cpp:6603-6604`
`if (!clientInitiated && IsPlayer()) SendAttackSwingCancelAttack()`. **Needs world.rs.**

### `DELTA_conditions_engine#F2` — six `UnitCondition` variables fall to default-0 — **PARTIAL (2 of 6)**
DONE: `MapUnitView::is_casting` (`world.rs:64285`) and `is_channeling` (`:64291`), both reading
`self.task.sim.cast.pending` — and the second correctly reproduces upstream's quirk that
`IS_CHANNELING` also reads `CURRENT_GENERIC_SPELL` (`UnitCondition.cpp:182-183`).
REMAINING (4): `rage_percent`, `combo_points`, `is_aoe_immune` have **no** `MapUnitView` override
and take the trait defaults (`conditions.rs:645`, `:650`, `:676`); `is_interruptible`
(`world.rs:64296-64302`) still hard-returns `false`. DB: 6 rows use variable 53 IS_INTERRUPTIBLE,
7 use 14 RAGE_PERCENT, 1 uses 16 COMBO_POINTS, 1 uses 62. **Needs world.rs.**

### `auras__SpellAuras_handlers#F2` — SCHOOL_IMMUNITY apply-time side effects — **PARTIAL (2 of 4)**
DONE: (a) `UNIT_FLAG_IMMUNE` set/cleared and pushed
(`handle_school_immunity_side_effects`, `world.rs:57737-57810`) — **but see the new `#F5`, the player
arm of that push is a regression**; (d) hostile-ref suppression via
`threat_state.suppressed` with the last-aura early-out (`:57768`) and the overlapping-suppressor
guard (`:57776`).
REMAINING: (b) the **negative-aura school purge**. Upstream `SpellAuras.cpp:3002-3024` walks every
holder and removes any whose `GetSpellSchoolMask(spell) & school_mask` and which is not
`SPELL_ATTR_NO_IMMUNITIES`, not positive, and not the immunity itself. The port only does the
adjacent `RemoveAurasWithInterruptFlags(INVULNERABILITY_BUFF_CANCELS)` arm (`:57763`). (c)
`MECHANIC_BANISH` → `UNIT_STAT_ISOLATED` (`SpellAuras.cpp:3025-3031`) absent. **Needs world.rs.**

### `auras__SpellAuras_charm_possess_fear#F2` — Feign Death unimplemented — **PARTIAL**
DONE, and the finding's headline ("MISSING, no aura kind 66, no dispatch arm") is now false:
`auras::AURA_FEIGN_DEATH = 66`, `handle_feign_death` (`world.rs:40206-40236`) sets
`UNIT_DYNFLAG_DEAD` (0x20 on field 143), runs `end_attack` + `interrupt_cast`, wipes the feigner out
of every `threat_state.table` entry (upstream's `addThreatPercent(-100)`), and re-points every
engaged creature through `creature_victim_lost`; on-sight aggro skips a feigner at `world.rs:6084-6091`.
REMAINING: the **per-attacker resist roll** for player-controlled targets
(`SpellAuras.cpp:2396-2415`: `max(CalculateSpellMissChance)` over non-player-controlled attackers,
`roll_chance_f(resist)`, and on failure `SendFeignDeathResisted()` + `AttackStop` **without** the
state), and `InterruptSpellsCastedOnMe()` — the port's `interrupt_cast(holder)` stops the feigner's
*own* cast, which is the different `Unit.cpp:10461-10464` "prevent interrupt message" arm.
CORRECTION to the report: it names `UNIT_FLAG2_FEIGN_DEATH`; 1.12 has no `UNIT_FIELD_FLAGS_2` here —
upstream uses `addUnitState(UNIT_STAT_FEIGN_DEATH)` + `UNIT_DYNFLAG_DEAD`, which is what the port
does. **Needs world.rs.**

### `combat__Unit_RollMeleeOutcome#F4` — ranged abilities dodge/parry/deflect — **PARTIAL (1 of 3)**
DONE: the parry band is zeroed for a ranged ability — `melee_side(caster, target,
spells::is_ranged(spell))` at `world.rs:29738` feeds `MeleeSide::ranged` (`:60642`) and
`CalculateEffectiveParryChance`'s `RANGED_ATTACK` guard.
REMAINING, all three of the finding's ordered items:
1. **dodge is still always rolled** — `combat::roll_ability_hit` (`combat.rs:692-695`) adds
   `bands.dodge` unconditionally, where `CanDodgeAbility` (`Unit.cpp:3162-3170`) refuses any
   `DmgClass != SPELL_DAMAGE_CLASS_MELEE`. **237** `spell_template` rows are `dmg_class = 3`.
2. **the predicate is wrong** — `spells::is_ranged` is `SPELL_ATTR_USES_RANGED_SLOT`, not
   `dmg_class == 3`; the 57 RANGED-class rows lacking that attribute (Blind 2094, Pulverize 2676,
   Throw Rock 4164/4165, Net 6533 …) still open a **parry** band too.
3. `SpellAvoid` (`combat.rs:661-674`) still has no `Deflect` variant. **Needs world.rs + combat.rs.**

### `spells__SpellEffects_trigger_script#F3` — TRIGGER_SPELL forwards the parent target — **PARTIAL**
DONE: the `IsSpellRequireTarget` gate. `world.rs:23519-23525`:
`let require_target = self.sim.spell_store.get(trigger).is_some_and(spells::is_spell_require_target);
let trigger_target = if require_target { target } else { caster };` — `is_spell_require_target` is at
`spells.rs:659`.
REMAINING: dest-location forwarding. `EffectTriggerSpell` (`SpellEffects.cpp:1612-1644`) also
forwards a dest when the trigger carries `TARGET_FLAG_DEST_LOCATION` (from the parent's dest, else
`unitTarget`'s position); `execute_cast(..., None, None, true)` still passes no dest. **Needs world.rs.**

### `AURA_STACKING_SWEEP#F1` — no cross-spell no-stack engine — **PARTIAL (rule table written, unwired)**
DONE (in the **uncommitted** tree only): `SpellStacker::IsStackableAuraEffect` /
`IsStackableSpell` / `IsSpellStackableWithSpell` / `…ForDifferentCasters` are ported at
`crates/world-core/src/spells.rs:1840` / `:2081` / `:2103` / `:2160`, including the
`SPELL_ATTR_EX_AURA_UNIQUE` same-id rejection and the passive-vs-active always-stack arm.
REMAINING, and this is the whole behaviour: **no caller**. There is no port of
`Unit::RemoveNoStackAurasDueToAuraHolder` (`Unit.cpp:4935-5061`) and no call from
`apply_spell_auras` before `auras.apply`, so the `if (unique || !stackable)` removal driver at
`Unit.cpp:5031` still does not exist. Renew R1 + R2 still coexist at HEAD.
**Needs world.rs (+ `world/aura_state.rs`).** This is now a *much* smaller job than the finding
implies — the table is already written.

### `DISPATCH_COVERAGE_OPCODES#F4 / #F5 / #F6 / #F8` — four undispatched opcodes — **PARTIAL (world-core half written, session arm missing)**
See "the working tree is half-applied" above. Per finding:
- **#F4 `CMSG_SELF_RES` (0x2B3)**: `PLAYER_SELF_RES_SPELL: u16 = 1224` (`world.rs:445` — verified:
  `0x40C + UNIT_END(188) = 1224`), `sim.self_res_spells` map, `MapState::self_res`
  (`world.rs:51260-51268`) reproducing read-cast-clear. Missing: the `server.rs` arm.
- **#F5 `CMSG_QUEST_CONFIRM_ACCEPT` (0x19B)**: `sim.quest_dividers` (`world.rs:15310`),
  `MapHandle::quest_confirm_accept` (`:8739`), handler routed at `:16106`. Missing: the `server.rs` arm.
- **#F6 `MSG_QUEST_PUSH_RESULT` (0x276)**: `MapHandle::quest_push_result` (`:8744`) returning a
  `WorldCommand` for the two-hop cross-session route, handled at `:16114`. Missing: the `server.rs` arm.
- **#F8 `CMSG_QUESTLOG_SWAP_QUEST` (0x193)**: `questlog_swap_admitted(slot1, slot2)`
  (`world.rs:477-481` — `slot1 != slot2 && both < MAX_QUEST_LOG_SIZE`), `MapHandle` at `:8729`,
  handler at `:51235`. Missing: the `server.rs` arm.

Owning file for all four: **`bin/vanilla-world/src/server.rs`** — *not* `world.rs`. Model the arms on
`server.rs:2088` (`CMSG_QUESTLOG_REMOVE_QUEST`).

## Escalated — still OPEN, but the finding's own premise changed (2)

### `conditions__Conditions#F3` — SKILL / SKILL_BELOW compare the stored value — **OPEN, ESCALATED**
The 2026-06-14 resolution retired this as "non-reachable: no permanent skill bonus is modeled
anywhere, so `GetSkillValueBase` reduces to `value`". **That premise is now false.**
`SkillRank` carries `perm_bonus: i16` (`crates/world-core/src/entities/item.rs:59-60`, doc
*"Transient permanent bonus from `SPELL_AURA_MOD_SKILL_TALENT`. upstream: `SKILL_PERM_BONUS`"*)
alongside `temp_bonus`. Upstream `Conditions.cpp:218` / `:384` call
`player->GetSkillValueBase(m_value1)` = `GetSkill(id, true, false)` = **value + perm bonus**
(`Player.h:1725-1727`). The port still compares `rank.value` alone at
`crates/world-core/src/conditions.rs:248-251` (kind 7) and `:300-309` (kind 29).
**Measured:** 60 `vanilla.conditions` rows use type 7 or 29; **16,430 of 21,811** live characters
know at least one aura-98 (`SKILL_PERM_BONUS`) spell. Owning file:
`crates/world-core/src/conditions.rs` — a two-site `+ i32::from(rank.perm_bonus)`.
**Does NOT need world.rs.** Cheapest high-reach fix in the tier.

### `spells__SpellEffects_learn_skill_pet#F3` — effect 57 + LEARN_SPELL pet fallthrough — **OPEN, UNBLOCKED**
Still absent: `LEARN_SPELL` is player-only (`world.rs:23483-23487`
`if trigger != 0 && target.is_player()`), there is no effect-57 arm. But the finding's blocker —
"depends on pet training points, which are pet-subsystem state" — is gone: `PetState::training_points`
exists, is loaded and is saved (`crates/world-core/src/pets.rs:309`, `:392`, `:495`). The work is now
just the two arms. **Needs world.rs.**

## Still OPEN — verified unchanged (82)

### Aura dispatch — `DISPATCH_COVERAGE_AURAS` (20 findings)
All verified absent at HEAD by symbol search across `crates/world-core/src/`
(`mana_shield`, `pacify_silence`, `safe_fall`, `power_cost_school`, `unattackable`,
`spell_magnet`, `track_stealthed`, `untrackable`, `auras_visible`, `resistance_of_stat`,
`use_normal_movement`, `ranged_attack_power_pct`, `proc_trigger_damage` → **0 files each**).
Three mechanisms re-read directly:
- `run_speed_rate` (`world.rs:58670-58697`) still folds **only** auras 31 / 32 / 33 — so
  **F34** (129), **F36** (172), **F41** (130), **F56** (171) have no reader; swim speed is the flat
  constant `SWIM_SPEED` (`update.rs:84`), so **F19** (58) likewise.
- `AuraBook::absorb` (`auras.rs:896-916`) still consumes only `SCHOOL_ABSORB = 69` → **F21** (97).
- `refresh_cc_state` reads only `AURA_MOD_SILENCE` (27) and `AURA_MOD_PACIFY` (25) separately
  (`world.rs:57886`, `:57889`) → **F26** (60).
- The resistance chain (`world/spell_math.rs:295-400`) folds 22 / 143 / 101 / 142 only — no 83 →
  **F49**; no 182 → **F48**.
- `world.rs:61400` still carries the literal comment *"Safe Fall (144) height reduction is not
  modeled"* → **F31**.
- **F51** (183 `MOD_CRITICAL_THREAT`) is declared deliberately inert with a written argument at
  `auras.rs:67-82`. That argument is **not** an ACK: `docs/porting/M4I_AUDIT.md:121-125` says
  outright *"Anything not listed here is a bug, not a choice — the port is faithful by default, and
  reachability arguments do not retire work"*, and its only listed entry is the fire-absorb one.
- **F61** (creature `HandleAuraGhost`) — `vis_flags` is still `Player`-only
  (`entities.rs:253`); `Creature` has no `UNIT_FIELD_BYTES_1`. Needs `entities.rs` + `update/`.
- **F63** (mount `IsMounted()` guard) — the `AURA_MOUNTED` arm (`world.rs:56905-56925`) ports the
  `!displayid` half only; `active_mount_display` (`:58757`) still re-derives from the aura book, so a
  taxi/GM mount is invisible to it. Needs a `mount_display` field on the entities.

Measured live holders (`character_spell` ⋈ `spell_template`): aura **97** → **203**; aura **43** →
**58**; aura **60** → **0**. `F33`/`F40` (power-cost auras 73/72): `spells::power_cost`
(`spells.rs:2143`) applies no aura.
**All 20 need `crates/world-core/src/world.rs`** (+ `world/spell_math.rs`), except F61/F63.

### Effect dispatch — `DISPATCH_COVERAGE_EFFECTS` (6 findings) — all still undispatched
- **F6** effect 123 `SEND_TAXI`: id appears only as positivity metadata (`spells.rs:2356
  const EFFECT_SEND_TAXI: i32 = 123`); `taxi_state::activate_taxi` has no spell-effect caller.
- **F7** effect 102 `DISMISS_PET`: still reached only through the per-id dummy hack
  (`world.rs:24114`, spell 2641).
- **F8** effect 11 `BIND`: the behaviour lives only in `binder_activate` (`world.rs:51757`), reached
  from gossip.
- **F9** effect 57 `LEARN_PET_SPELL`: no arm (see the escalation above).
- **F10** effect 120 `TELEPORT_GRAVEYARD`, **F11** effect 125 `MODIFY_THREAT_PERCENT`: no arms.
All need `crates/world-core/src/world.rs`.

### `DISPATCH_COVERAGE_OPCODES#F20` — offer-reward emotes — **OPEN**
`world.rs:17855-17858` still hardcodes `emotes: Vec::new()` with a `KNOWN GAP` comment saying
`QuestTemplate` does not carry the `offerrewardemote*` columns. The layout refutation in the finding
stands (re-read `GossipDef.cpp` `SendQuestGiverOfferReward` against
`smsg_questgiver_offer_reward.rs:11-27`; they agree field-for-field). Needs `world.rs` + the
`quest_template` load.

### `DISPATCH_COVERAGE_OPCODES#F21` — `fallTime` typed `f32` — **OPEN** (owning file `crates/wire/src/lib.rs`)
`crates/wire/src/lib.rs:134` `let fall_time = read_f32(r)?;` and `:185`
`info.fall_time.to_le_bytes()` unchanged; every outbound sets `fall_time: 0.0` (`:1689`). Still
byte-identical on the wire today; the defect is that the *value* is uninterpretable.

### `DISPATCH_COVERAGE_OPCODES#F23` — `0x274 CMSG_STABLE_REVIVE_PET` — **BLOCKED**
`rg '0x0274|STABLE_REVIVE' crates/ bin/` = 0 hits. The gtker vanilla `ClientOpcodeMessage` still has
no `0x0274` arm, so the frame never becomes a message to match on. Missing infrastructure: a
`0x0274` read-and-drop entry in the wire-native branch of `read_client_message`
(`crates/wire/src/lib.rs`). Upstream's own handler is a stub, so there is no behavioural gap — only
the fallthrough warning.

### `MOVEMENT_SWEEP#F2` — no `IsValidMapCoord` guard — **OPEN**
`rg 'is_valid_map_coord|IsValidMapCoord|is_finite'` over `world.rs` + `server.rs` = 0 hits on the
move path. `move_player` still writes any position via `update_position`; only the transport-offset
50/50/100 gate exists. A NaN from a hostile client is relocated and fanned out. **Needs world.rs**
(or `server.rs`, at `VerifyMovementInfo`'s position).

### `AUTOREPEAT_SHOT_LOOP#F1` — loop never re-reads the shooter's selection — **OPEN**
`update_auto_repeat` (`world.rs:61675-61709`) still fires at `state.target`, written once at cast
time; nothing writes `.target` afterwards. Upstream re-reads `GetTargetGuid()` every tick
(`Unit.cpp:4195-4213`). Every hunter, every wand user. **Needs world.rs.**

### `AUTOREPEAT_SHOT_LOOP#F2` — interrupt is range-and-respawn, not `CanAttack` — **OPEN**
`valid_auto_repeat_target` (`world.rs:61714-61736`) still checks only "not awaiting respawn" and
`horizontal_distance <= spell_range_max + both reaches`. No `CanAttack` arm, no minimum-range
(`SPELL_FAILED_TOO_CLOSE`) check although `spell_range_min` is available. **Needs world.rs.**

### `AUTOREPEAT_SHOT_LOOP#F3` — the e2e asserts three shots against ambient AI — **OPEN**
`58c82bb4` only improved the failure message (the wait now names the opcodes it saw). The harness
still picks *whatever creature the login burst creates first*
(`bin/vanilla-world/src/e2e.rs:5027-5038`, `recv_until(is_creature_create)` → `creature_pos.x + 12.0`)
and demands three uninterrupted `SMSG_SPELL_GO`s. Owning file: **`bin/vanilla-world/src/e2e.rs`**.
The repair is a seeded, non-retaliating creature — not a longer deadline.

### Quests (4 findings) — all `crates/world-core/src/world/questgiver_ops.rs`, **none need world.rs**
- **`quests__Player_quest#F7`** — **OPEN**. `questgiver_ops.rs:524`
  `money_reward: Gold::new(template.rew_or_req_money.max(0).unsigned_abs())`. Upstream
  `Player::SendQuestReward` (`Player.cpp:13988-13996`) branches on level: below the cap `XP` then
  `GetRewOrReqMoney()`; at the cap `0` then
  `GetRewOrReqMoney() + int32(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`. The money actually credited
  IS correct (`:502-514` uses the `max_level_money()` accessor); only the displayed figure diverges.
- **`quests__Player_quest#F8`** — **OPEN**. `questgiver_ops.rs:502`
  `let mut money_delta = i64::from(template.rew_or_req_money);` — the raw field. Upstream
  `Quest::GetRewOrReqMoney()` (`QuestDef.cpp:211-217`, re-read) returns a **non-positive** value
  unscaled and scales a **positive** one by `RATE_DROP_MONEY`. Identity at the stock 1.0, live on any
  tuned realm. Same accessor-read-as-field class as the already-fixed `F6`.
- **`quests__QuestHandler#F5`** — **OPEN, stated cause REFUTED, re-aimed.** The decode panic was a
  **test-client** defect, not a server layout defect: `reports/parity/E2E_BASELINE.md:57-72` traces
  the test going green to two test-side commits (`a27ae5c2` dropped a redundant
  `CMSG_QUESTGIVER_QUERY_QUEST`; `fc3ea7d2` drained the church create burst) and the panic to
  gtker's `read_c_string_to_vec` `CSTRING_LARGEST_ALLOWED = 256` meeting the duplicate frame.
  `DISPATCH_COVERAGE_OPCODES#F20` independently refutes the layout for `OFFER_REWARD`. Three real
  divergences remain in the *other* symbol the finding named, `Player::SendQuestReward`, re-read at
  `Player.cpp:13979-14006` and confirmed present at HEAD:
  (1) `questgiver_ops.rs:522` `unknown: 0` where `Player.cpp:13985` writes `uint32(0x03)` —
  **all 4,245** quests; (2) `:524`'s `.max(0)` clamp where `:13990` reinterprets the signed value —
  **69** quests with `reworreqmoney < 0`; (3) the max-level branch (= `F7`) — **3,493** quests with
  `rewmoneymaxlevel > 0`.
- **`quests__QuestHandler#F3`** — FIXED, see above.

### Conditions (3 remaining)
- **`conditions__Conditions#F1`** — **OPEN**. `conditions.rs:227`
  `1 => ctx.auras.contains(&value1.unsigned_abs())`; `value2` (effect index) still discarded.
  `ConditionContext::auras` carries spell ids only. Needs `conditions.rs` + the context producers.
- **`conditions__Conditions#F3`** — escalated, see above.
- **`conditions__Conditions#F4`** — **OPEN**. `condition_satisfied` (`world.rs:46424`) /
  `condition_satisfied_from` (`:46436`) still take `&Player`; the dbscript `TERMINATE_COND` path
  fails closed with no player. `CanBeUsedWithoutPlayer` (`Conditions.cpp:1003-1021`) unported.
  Of the implemented kinds only `ACTIVE_GAME_EVENT` (12) is reachable player-lessly. **Needs world.rs.**

### Auras — holder & stacking residue
- **`auras__SpellAuraHolder#F6`** — **OPEN**. `world/aura_state.rs` still implements only the
  multirank + spell-group arms of `RemoveNoStackAurasDueToAuraHolder`. No `triggered_by` field on
  `ActiveAura`, no diminishing-returns group, no `SPELL_ATTR_EX_AURA_UNIQUE` same-id arm reachable
  from the removal path, no cast-item guard (`rg 'cast_item' world/aura_state.rs` finds only the
  cast-state plumbing at `:505`/`:656`). Blocked behind the DR model.
- **`auras__SpellAuraHolder#F7`** — **OPEN**. The snapshot at `world.rs:63298-63300` is still
  `aura.expires_at.map_or(0, |at| at.saturating_duration_since(now)…)` — **0 for a permanent holder
  and 0 for an elapsed one** — and the restore feeds it back through `AuraBook::apply`
  (`world.rs:41656 duration_ms: saved.remaining_ms`), whose `permanent = duration_ms == 0` reading
  makes both permanent. The column can hold `-1` (`crates/db/migrations/characters/0006_character_auras.sql:15`,
  `integer NOT NULL DEFAULT 0`). Upstream `Player::_SaveAuras` writes `int32` and `_LoadAuras` keys
  the offline-decay skip on `remaintime != -1`. **Needs world.rs + `entities/player/auras.rs`.**

### Combat & spells (remaining)
- **`combat__Unit_power#F3`** / **`spells__SpellEffects_apply_energize#F2`** — **OPEN** (same defect,
  two reports; keep both or DUP one). `threat_state::threat_assist` is called **only** from the heal
  path (`world.rs:25988`); the energize branch adds power and sends the log with no assist.
  Upstream `EnergizeBySpell` (`Unit.cpp:7234-7241`) always follows `ModifyPower` with
  `threatAssist(this, damage * 0.5f * GetSpellThreatMultiplier(spellInfo), spellInfo)`.
  `combat__Unit_power#F3` additionally covers the four level-scaled specials
  (9512 / 24571 / 24532, 5530 rogue no-op) — still absent. **Needs world.rs.**
- **`combat__Unit_power#F4`** — **OPEN**. `regenerates_health: row.regeneratestats & 0x2 != 0` at
  `entities/world_load.rs:427`, `:836` and `entities/creature_stats.rs:884`, with no
  `ALLOW_INTERACTION_WHILE_IN_COMBAT` exclusion. Verified upstream **by line**:
  `Creature.h:835` `(RegenerateStats & REGEN_FLAG_HEALTH) != 0 &&
  !(GetCreatureInfo()->HasFlag(CreatureTypeFlags::ALLOW_INTERACTION_WHILE_IN_COMBAT))`;
  `REGEN_FLAG_HEALTH = 0x002` (`Creature.h:426`) — the `0x2` is right, the exclusion is missing.
  Now **more** reachable than when filed: it no longer gates only the evade snap, it gates the new
  periodic tick. Owning files: `crates/world-core/src/entities/{world_load,creature_stats}.rs`.
  **Does NOT need world.rs.**
- **`spells__Unit_SpellHitResult#F2`** — **OPEN**. `world.rs:29542-29548` adds only the spell-wide
  `spell.mechanic` term; no loop over `spell.effect_mechanic` (loaded at `spells.rs:311`, used at
  `world/spell_math.rs:544-548`). Upstream `Unit.cpp:4043-4058` adds a second, **max-not-sum**, term
  over the three effects. Surefooted / Concentration Aura / Focused Casting are inert.
- **`spells__SpellEffects_dispel_threat#F4`** — **OPEN**. `dispel_mechanic` (`world.rs:24622-24647`)
  still filters `spell.mechanic == mechanic` only; `SpellAuraHolder::HasMechanic`
  (`SpellAuras.cpp:5788-5797`) also matches `EffectMechanic[i]`. Escape Artist (20589) fails against
  the snares it exists to break; **2,149** holders per the report's measurement. High reach, one-line
  filter widening. **Needs world.rs.**
- **`spells__SpellEffects_misc#F4`** — **OPEN**. `world.rs:23493-23504` uses
  `spells::effect_count(...).max(1)` then `give_item(target, entry, count)` with no clamp to the
  prototype's `Stackable` (`DoCreateItem`, `SpellEffects.cpp:1975-1980`).
- **`spells__SpellEffects_misc#F5`** — **OPEN**. `rg -i 'SET_PROFICIENCY|proficiency'` finds only the
  equip gate (`inventory.rs:177-213`); no effect-60 arm and no packet. 28 spells carry effect 60;
  **21,810 of 21,811** live characters hold 9125 / 2382 / 9078, so every login is short at least
  three `SMSG_SET_PROFICIENCY` frames. **Needs world.rs.**
- **`spells__SpellEffects_item_enchant#F1`** — **OPEN**. `world/duel_ops.rs:50-51` still gates on
  `world.sim.dbc.area_allows_dueling(me.position.zone)`, a zone id, not the AreaTable sub-area id.
  Owning file `crates/world-core/src/world/duel_ops.rs` **plus** the area-id plumbing.
- **`spells__SpellMgr_chains_groups#F4`** — **OPEN**. `ChainNode` is still `{prev, req}`
  (`spells.rs:1228-1233`); `first_spell` / `rank` remain dead columns. No live behavioural break —
  a fidelity/structural gap, lowest priority in the tier.
- **`spells__Spell_go_visual#F6`** — **OPEN**. `spell_start`
  (`crates/world-core/src/update/combat_wire.rs:82-96`) still has no `triggered` parameter and sets
  only `unknown2` + the ammo rider; `CAST_FLAG_HIDDEN_COMBATLOG` (0x01) is never set on a
  `SMSG_SPELL_START`. Owning file `update/combat_wire.rs` **plus** the call sites in `world.rs` /
  `world/cast_state.rs`.
- **`handlers__SpellHandler#F5`** — **DUP of `DISPATCH_COVERAGE_OPCODES#F4`** (same `CMSG_SELF_RES`
  defect, same missing field plumbing; that finding carries the fuller analysis and the
  half-applied-tree note).
- **`handlers__SpellHandler#F8`** — **OPEN**. `bin/vanilla-world/src/server.rs:3289-3292` still routes
  `CMSG_CANCEL_CAST` and `CMSG_CANCEL_CHANNELLING` to a single `map.cancel_cast(player_guid)`, spell
  id dropped. Owning file `bin/vanilla-world/src/server.rs` + `world.rs`.
- **`handlers__CombatHandler#F3`** — **OPEN**. `set_sheathed` still writes only `UNIT_FIELD_BYTES_2`;
  `rg 'VIRTUAL_ITEM'` over `world.rs` = 0 hits. Cosmetic, observer-only. **Needs world.rs.**

### Visibility, movement, entities, AI, deltas (remaining)
- **`maps__visibility#F4`** (living/dead player gate) and **`#F5`** (expired-corpse /
  `VISIBLE_TO_GHOSTS` creature gate) — **OPEN**. `hidden_from` (`world.rs:58717-58800`) handles
  spirit-service NPCs, `CREATURE_EXTRA_FLAG_INVISIBLE`, GM, `UNIT_AURAFLAG_ALIVE_INVISIBLE`,
  fog-of-war, invisibility and stealth — but has **no** alive/dead branch for player targets and no
  expired-corpse / ghost-flag branch for creature targets.
- **`maps__visibility#F6`** (stealth detection ignores LoS) — **OPEN**; the code still says so
  in-line at `world.rs:58794` *"(LoS is not yet folded in.)"*.
- **`death__Player_Corpse#F4`** (a ghost still sees every live creature) — **OPEN**, same
  `hidden_from`; only the spirit-service half is modelled.
  All four need `crates/world-core/src/world.rs`.
- **`movement__ChasePointFollow#F3`** — **OPEN**. `motion/motion_master.rs:510`
  `let recalc_band = Self::RECALCULATE_RANGE + self.dist;` (2.5 + dist), documented in-code as an
  approximation of `GetDynamicTargetDistance(forRangeCheck=true)`. Missing: the bounding-radius terms
  `(2.5 - tBR) + (oBR + tBR)`, the `i_offset > FOLLOW_DIST_GAP_FOR_DIST_FACTOR (1.0)` gate, and the
  wandering-target (`RANDOM_MOTION_TYPE`) doubling. Owning file
  `crates/world-core/src/motion/motion_master.rs`. **Does NOT need world.rs.**
- **`movement__MoveSpline#F2`** — **OPEN**. Three sites (`update/movement.rs:100`, `:127`, `:213`)
  apply `.max(1)` — a **floor**, correctly documented as the `spline.length() < minimal_duration`
  arm. The `+1` **base** is a different thing: `CommonInitializer` seeds `time(minimal_duration)`
  before the accumulate (`MoveSpline.cpp:92-101`), so `Duration() = 1 + Σ`. Every leg is still 1 ms
  short. Sub-frame; lowest priority. Owning file `crates/world-core/src/update/movement.rs`.
- **`movement__MoveSpline#F3`** — **OPEN**. `taxi_flight_move` (`update/movement.rs:188`) still does
  one `length_between(first,last) / 32.0 * 1000.0` divide and a single `as u32`, where upstream
  accumulates `int32 time += SegLength(i)*velocityInv` per segment. Not player-observable.
- **`movement__RandomWaypointFleeHome#F6`** — **OPEN**. `world.rs:40301`
  `if !self.map_is_instanceable() && horizontal_distance(&current, &home) > 150.0`. Upstream skips
  the despawn only for `!IsDungeon()`, so it still applies on a battleground map. The exact analogue
  `map_is_dungeon()` already exists and is used at `:40948`, `:47202`, `:50541`, `:51156`, `:52733`.
  One-word fix. **Needs world.rs.**
- **`entities__WorldObject_spatial#F2`** — **OPEN**. `rg 'normalize_map_coord|MAP_HALFSIZE|17066'`
  over `crates/world-core/src/` = 0 hits. Unreachable for normal content (only within a
  wander radius of ±17066 yd). **Needs world.rs.**
- **`entities__WorldObject_summon#F6`** — **OPEN**. `TempSummon`
  (`world/summon_state.rs:136-173`) still models the nine `TempSpawnType` values as
  `(expires_at, ooc_only)` — no `kind` field — so the death path cannot tell
  `TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN` from `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN`. (The R1/R2
  residuals the report lists ARE closed: `corpsedecay` landed in `9d0a4e3d`, the looted-summon
  acceleration in `loot_state.rs`.) Owning file `crates/world-core/src/world/summon_state.rs`.
- **`entities__Item#F4`** — **OPEN (report already says PARTIAL)**. `visible_item_update`
  (`update/field_updates.rs:503-508`) still takes `(owner, slot, entry, temp_enchant)`. The faithful
  `visible_item_fields(Option<&OwnedItem>)` mapping exists and the *create* path uses it; the three
  partial-update call sites in `world.rs` (`:36030`, `:36114`, `:44960` at filing time) do not. The
  expiry arm still zeroes the perm-enchant and suffix words, which upstream only does for
  `pItem == nullptr`. **Needs world.rs + `update/field_updates.rs` + `update.rs`.**
- **`entities__Item#F5`** — **OPEN / BLOCKED**. `item_object`
  (`update/player_create.rs:992-1012`) still calls `item_mask` alone and never applies
  `item_raw_fields`, so the typed create path drops fields 25/26/27. Missing infrastructure, verified
  in the report and unchanged: `wow_world_messages-0.3.0`'s `UpdateItem` exposes one enchant setter
  and every generic accessor is `pub(crate)`; `Object` has no raw-bytes variant. The fix must move
  the three helpers onto the `crates/wire` raw assembly and needs a new `wire::values_block`.
- **`entities__Player_item_use#F3`** — **BLOCKED**. `vanilla.item_instance` has **no**
  `spell_charges` column (schema read live: item_guid, owner_guid, entry, stack_count, durability,
  temp_enchant_id, temp_enchant_expires_at, perm_enchant_id, randomprop_id, duration, dyn_flags,
  creator_guid, item_text_id); `entities/item.rs:362` still seeds `spell_charges` from the template.
  No porting doc records dropping it — `UPSTREAM_SYNC.md:1833` only defers *charge-scaled sell prices*
  on top of it. Missing thing: a `spell_charges` column + load/save.
- **`entities__Player_item_use#F4`** — **OPEN**. `rg 'used_in_spell|SetUsedInSpell'` = 0 hits.
  The Rust idiom is memory-safe (`consume_item` re-resolves by guid), so this is behaviour-only:
  an item moved mid-cast is silently not consumed and the spell still lands. **Needs world.rs.**
- **`entities__Unit_relations#F4`** — **OPEN**. No `CanAssist` / `CanCooperate` / `CanInteract`
  predicate exists (`conditions.rs`'s `CanAssist = 8` is the unrelated `UnitCondition` variable).
  The report's own "RESOLUTION (no code change) … a unified assist abstraction for those edges would
  be a speculative single-use abstraction" is **not** an ACK: `M4I_AUDIT.md:121-125` bars exactly
  that class of argument and lists no such entry. Stays OPEN for a human to record or port.
- **`ai__CreatureAI_base#F4`** — **OPEN**. `TICK_INTERVAL = 500 ms` (`world.rs:358`) unchanged.
  `UPSTREAM_SYNC.md:1898` *describes* the 500 ms actor tick as the architecture (ADR 0001) but it is
  not a "Missing — owners" row and not an `M4I_AUDIT` intentional divergence, so it does not meet the
  ACK bar. The finding's own suggested fix is "none required if the 500 ms tick is the intended
  cadence" — **this is a human's call to write down**, not a fixer's dispatch.
- **`DELTA_aoe_avoid_small_auras#S2`** (aura 121 EMPATHY) — **OPEN**. `handle_empathy`
  (`world.rs:59305-59311`) unchanged, including the player-holder early return. The only unmodelled
  piece is the caster-targeted `UF_FLAG_SPECIAL_INFO` field push. Sole carrier 1462 Beast Lore.
  The "client-tooltip nicety, accepted faithful-lite" argument lives in the report's own prose and in
  a code comment — neither is a recorded decision.
- **`DELTA_conditions_engine#F2`** — PARTIAL, see above.
- **`DELTA_effect_aura_tail#F2`** — **OPEN**. `effect_durability_damage` (`world.rs:24829`) and
  `_pct` (`:24848`) still take `u32` and short-circuit on `points == 0` / `pct == 0`, so a negative
  (repair) value cannot be represented. Three GM/unused spells (5978, 22068, 23438). **Needs world.rs.**
- **`DELTA_eventai_fill#F4`** — **OPEN**. `world.rs:43843` still
  `self.broadcast_raw_near(target, &[(index, value)])` — transient, never persisted, so late arrivals
  get the original and server-side gossip/questgiver logic sees pre-event `UNIT_NPC_FLAGS`. 5 rows.
  **Needs world.rs.**
- **`DELTA_split_damage#F2`** — **OPEN** (`FLAGGED-NEEDS-JUDGMENT`). `world.rs:38344-38350` still
  subtracts the split from the victim before the nested `apply_damage(caster, …)` and **continues**
  the loop; upstream `Unit.cpp:2551-2589` `return`s out of the entire
  `CalculateDamageAbsorbAndResist` on an immune split caster, aborting later splits, death-prevention
  and the `*absorb` writeback. Bug-for-bug fidelity says match it; the report flags it for judgment.
  Verdict on parity alone: divergent. **Needs world.rs.**
  Resolution: the early return is an upstream bug and is not mirrored; filed as U111 in
  `docs/porting/UPSTREAM_BUGS.md` and fixed (the walk carries on, the victim keeps its mitigation).
- **`auras__SpellAuras_handlers#F4`** — **OPEN**. `player_in_combat` (`world.rs:28206-28219`) still
  derives from `melee.state` membership plus `player_combat_until`; no hostile-reference emptiness
  test, no periodic "flagged but nobody is on me → exit", and combat exit does not route through
  `end_attack`'s `AttackStop`. Latent today (`force_combat_for_aura` is armed only from Bloodrage,
  whose upstream script does set forced combat) — **do not "fix" this by pinning units in combat**;
  the sibling `#F3` was already REFUTED for exactly that reason (`805c0307`). **Needs world.rs.**
- **`auras__SpellAuras_shapeshift_mount#F5`** (aura 105 sends no movement packet) — **OPEN**. The
  fall-damage exemption is ported; the movement side is not. The only sender is
  `creature_set_feather_fall` (`world.rs:35087`, spline opcodes), reachable solely from a content
  script; the client-controlled `SMSG_MOVE_FEATHER_FALL` / `SMSG_MOVE_NORMAL_FALL` pair does not
  exist. Slow Fall 130 is a level-12 mage ability, 225 live holders. **Needs world.rs.**

---

# Batches

Ordered cheapest-and-most-reachable first, grouped by **owning file** so `world.rs` — the
single-owner throughput bottleneck — is entered as few times as possible. Batches 1–3 touch
**no** `world.rs`.

## Batch 1 — `conditions.rs` + `entities/` : two one-liners, 16,430 and 566 subjects
*Owning files: `crates/world-core/src/conditions.rs`,
`crates/world-core/src/entities/{world_load,creature_stats}.rs`. **No world.rs.***
1. `conditions__Conditions#F3` — add `+ i32::from(rank.perm_bonus)` at `conditions.rs:248-251` and
   `:300-309` (`GetSkillValueBase` = value + perm bonus). 60 condition rows; 16,430 / 21,811
   characters hold an aura-98 spell. **The tier's best reach-per-line.** Note the resolution that
   retired it in June is stale, so re-read it before trusting the report's prose.
2. `combat__Unit_power#F4` — fold `!type_flags.contains(ALLOW_INTERACTION_WHILE_IN_COMBAT)` into the
   three `regenerates_health` sites. `type_flags` is already loaded. Newly urgent: it now gates the
   live periodic regen tick, not just the evade snap.

## Batch 2 — VERIFY AND COMMIT, do not re-write : four P0 opcodes
*Owning files: `bin/vanilla-world/src/server.rs` + `crates/world-core/src/world.rs`, both dirty.*
3. `DISPATCH_COVERAGE_OPCODES#F4` — `server.rs:2120` → `map.self_res(player_guid)`
4. `DISPATCH_COVERAGE_OPCODES#F5` — `server.rs:2102` → `map.quest_confirm_accept(...)`
5. `DISPATCH_COVERAGE_OPCODES#F6` — `server.rs:2109` → `map.quest_push_result(...)`
6. `DISPATCH_COVERAGE_OPCODES#F8` — `server.rs:2095` → `map.questlog_swap_quest(...)`
The whole chain exists in the working tree and **none of it is in HEAD**. This batch is a `just check`
run and a commit, not an implementation. If the working tree is reverted, all four revert to genuinely
undispatched and the batch becomes the `server.rs` diff it was an hour ago.
7. `handlers__SpellHandler#F8` — split `CMSG_CANCEL_CAST` / `CMSG_CANCEL_CHANNELLING`
   (`server.rs:3289-3292`); needs a matching `world.rs` split, so land it with Batch 4 if the GCD
   reset is touched. **Still genuinely undone.**

## Batch 3 — small owned files, no `world.rs`
*Owning files: `questgiver_ops.rs`, `motion_master.rs`, `update/movement.rs`, `duel_ops.rs`,
`summon_state.rs`, `spells.rs`, `update/combat_wire.rs`, `e2e.rs`.*
8. `quests__QuestHandler#F5` + `quests__Player_quest#F7` + `quests__Player_quest#F8` — one file
   (`world/questgiver_ops.rs`), three findings, 4,245 / 3,493 / 69 quests. `unknown: 0 → 3`;
   `money_reward` signed + the max-level substitute; `GetRewOrReqMoney()` as a named accessor.
9. `movement__ChasePointFollow#F3` — `motion_master.rs:510`, the full
   `GetDynamicTargetDistance(forRangeCheck=true)`.
10. `movement__MoveSpline#F2` (three `+ 1`) and `#F3` (per-segment truncation) —
    `update/movement.rs`. Sub-frame; do them while the file is open, not on their own.
11. `entities__WorldObject_summon#F6` — a `kind: TempSpawnType` on `TempSummon`
    (`world/summon_state.rs:136`), threaded from the summon sites.
12. `spells__SpellMgr_chains_groups#F4` — carry `first`/`rank` on `ChainNode` (`spells.rs:1228`).
13. `spells__SpellEffects_item_enchant#F1` — `duel_ops.rs:50-51` needs the AreaTable id, so it drags
    in area-id plumbing; schedule with whatever adds it.
14. `spells__Spell_go_visual#F6` — `update/combat_wire.rs:82` gains `triggered: bool`; the call sites
    are in `world.rs`, so fold into Batch 5.
15. `AUTOREPEAT_SHOT_LOOP#F3` — `bin/vanilla-world/src/e2e.rs`: seed a non-retaliating creature at a
    fixed distance. Do this **before** Batch 4's auto-repeat work so the fix is testable.

## Batch 4 — `world.rs`, high-reach behaviour (enter world.rs once)
16. `spells__SpellEffects_dispel_threat#F4` — widen the `dispel_mechanic` filter to
    `spell.mechanic == m || spell.effect_mechanic.iter().any(...)`. 2,149 Escape Artist holders; one line.
17. `spells__Unit_SpellHitResult#F2` — fold the per-effect `MOD_MECHANIC_RESISTANCE` **max** term.
18. `auras__SpellAuras_handlers#F5` (**NEW, regression**) — read-modify-write `player.unit_flags` in
    the school-immunity push. Two lines, and it is repairing damage the last batch did.
19. `combat__Unit_target_selection#F2` — `UNIT_FLAG_PET_IN_COMBAT` on owned/charmed units.
20. `SPELL_CAST_SWEEP#F2` — hoist the channel-`DAMAGE` break out of `spell_pushback` to the
    `landed > 0` block, keeping the pushback arms gated on `damage > 0`.
21. `combat__Unit_RollMeleeOutcome#F4` — carry `dmg_class` into `MeleeSide`, zero **dodge and parry**
    for `DAMAGE_CLASS_RANGED` (237 spells; the 57-spell predicate bug is the live half), then add
    `SpellAvoid::Deflect`. Preserve the asymmetry: a ranged **auto-shot** stays dodgeable.
22. `AUTOREPEAT_SHOT_LOOP#F1` + `#F2` — re-read the selection each tick, and split the interrupt into
    `CanAttack` (in `valid_auto_repeat_target`) and the min/max range pair (in the `fire_auto_shot`
    cast result), as the finding explicitly directs. Every hunter, every wand user.
23. `spells__SpellEffects_misc#F5` — the `SMSG_SET_PROFICIENCY` pair, 21,810 characters, plus the
    login replay.
24. `movement__RandomWaypointFleeHome#F6` — `map_is_instanceable()` → `map_is_dungeon()` at
    `world.rs:40301`. One word.
25. `AURA_STACKING_SWEEP#F1` — port `RemoveNoStackAurasDueToAuraHolder` and call it from
    `apply_spell_auras`; the rule table it needs is already written in `spells.rs`.
26. `combat__Unit_power#F3` + `spells__SpellEffects_apply_energize#F2` — the energize threat assist
    (one call) and the four level-scaled specials.
27. `auras__SpellAuras_charm_possess_fear#F2` residue — the per-attacker resist roll and
    `InterruptSpellsCastedOnMe`.
28. `auras__SpellAuras_handlers#F2` residue — the negative-aura school purge and the banish isolation.

## Batch 5 — `world.rs`, the aura dispatch table (20 findings)
By measured live holders / reachable carriers, descending: `#F7` (43, 58 holders / 19 reachable),
`#F21` (97 mana shield, 203 holders), `#F19` (58 swim, 6 reachable), `#F26` (60 pacify+silence,
4 reachable / 0 holders), `#F31` (144 safe fall, 3), `#F33` (73), `#F34` (129), `#F35` (93),
`#F36` (172), `#F40` (72), `#F41` (130), `#F43` (100), `#F44` (120), `#F46` (96 magnet),
`#F47` (151), `#F48` (182), `#F49` (83, 0 reachable), `#F50` (191, 0), `#F51` (183, 0), `#F55` (167,
0 carriers), `#F56` (171, 0 carriers). The zero-reachability tail is bookkeeping — do it last, but
do not let a reachability argument close it: `M4I_AUDIT.md:121-125` forbids exactly that.
`#F61` and `#F63` need `entities.rs` + `update/`, so they belong with a create-block slice.

## Batch 6 — `world.rs`, visibility & guards
29. `maps__visibility#F4`, `#F5`, `#F6` and `death__Player_Corpse#F4` — all four land in one
    `hidden_from` rewrite (`world.rs:58717`).
30. `MOVEMENT_SWEEP#F2` — the `IsValidMapCoord` / finite guard on the move path (DoS backstop).
31. `DELTA_conditions_engine#F2` residue, `conditions__Conditions#F4`, `DELTA_eventai_fill#F4`,
    `DELTA_split_damage#F2`, `DELTA_effect_aura_tail#F2`, `DELTA_aoe_avoid_small_auras#S2`,
    `entities__Player_item_use#F4`, `handlers__CombatHandler#F3`,
    `auras__SpellAuras_shapeshift_mount#F5`, `spells__SpellEffects_misc#F4`,
    `spells__SpellEffects_trigger_script#F3` residue, `spells__SpellEffects_learn_skill_pet#F3`,
    `DISPATCH_COVERAGE_EFFECTS#F6-#F11`, `DISPATCH_COVERAGE_OPCODES#F20`,
    `entities__WorldObject_spatial#F2`, `auras__SpellAuraHolder#F6`/`#F7`,
    `auras__SpellAuras_handlers#F4`, `entities__Unit_relations#F4`.

## Batch 7 — infrastructure first (do not dispatch as parity work)
- `entities__Item#F5` and `entities__Item#F4` — need the `crates/wire` values-block builder and the
  `visible_item_update` signature change before either can land.
- `entities__Player_item_use#F3` — needs an `item_instance.spell_charges` column.
- `DISPATCH_COVERAGE_OPCODES#F23` — needs a `0x0274` arm in `crates/wire`.
- `DISPATCH_COVERAGE_OPCODES#F21` — lands when `crates/wire` owns its own `MovementInfo`.
- `ai__CreatureAI_base#F4` — **a human decision**, not a dispatch: either record the 500 ms tick as an
  intentional divergence in `M4I_AUDIT.md` or accept sub-tick swing timers.
- `entities__Unit_relations#F4` — same shape: port `CanAssist`/`CanCooperate`/`CanInteract` or record
  the narrowing. The report's self-declining prose is not a decision.

## Regression warnings for whoever takes these
- **`auras__SpellAuras_handlers#F4`** — modelling "flagged in combat with nobody on me → exit" by
  *widening* the combat predicate would pin units in combat; the sibling `#F3` was refuted for that
  exact reason (`805c0307`, 125 druids). Model the **exit**, never the entry.
- **`spells__Spell_lifecycle#F5`** — already fixed; do not "simplify" `consume_ranged_ammo`'s two
  thrown arms into the ammo arm. That would break every thrown-weapon bot.
- **`combat__Unit_RollMeleeOutcome#F4`** — zeroing dodge on the *white-swing* path too would be a
  regression: `CanDodgeInCombat` has no damage-class exclusion. Only the **ability** die changes.
- **`auras__SpellAuras_handlers#F2`** — its `UNIT_FLAG_IMMUNE` half already shipped **and regressed**
  the player flag word (new `#F5`). Re-deriving it from the finding text will reproduce the bug.
- **`DELTA_split_damage#F2`** — "fixing" it means reproducing an upstream quirk that makes the victim
  eat the full hit. Bug-for-bug is the rule, but land it with a test that pins the quirk deliberately.
  Resolution: superseded; the quirk is an upstream bug (U111 in `docs/porting/UPSTREAM_BUGS.md`)
  and is fixed, not reproduced.


---

# Apply block

`id<TAB>verdict<TAB>evidence<TAB>note` for `parity apply`. 103 rows: 10 `fixed`, 89 `open` (11 of
them PARTIAL, with the remaining scope in the evidence; 4 of those 11 are complete in the
uncommitted working tree and need confirm-and-commit, not implementation), 3 `blocked`, 1 `dup`.

```
AURA_STACKING_SWEEP#F1	open	PARTIAL - the rule table is written but UNWIRED, and it is uncommitted. DONE (working tree only, absent from HEAD): SpellStacker::IsStackableAuraEffect / IsStackableSpell / IsSpellStackableWithSpell / ...ForDifferentCasters ported at crates/world-core/src/spells.rs:1840 / :2081 / :2103 / :2160, including the SPELL_ATTR_EX_AURA_UNIQUE same-id rejection and the passive-vs-active always-stack arm. REMAINING and this is the whole behaviour: NO CALLER - `rg` over the workspace finds only spells.rs's own internal calls. There is still no port of Unit::RemoveNoStackAurasDueToAuraHolder (Unit.cpp:4935-5061) and no call from apply_spell_auras before auras.apply, so the `if (unique || !stackable)` removal driver at Unit.cpp:5031 does not exist. Renew R1 + R2 still coexist at HEAD	needs crates/world-core/src/world.rs (+ world/aura_state.rs). MUCH smaller job than the finding implies - the table is already written; verify the spells.rs working-tree change is committed first
AUTOREPEAT_SHOT_LOOP#F1	open	crates/world-core/src/world.rs:61675-61709 `update_auto_repeat` still fires at `state.target`, written once at cast time (world/cast_state.rs), and nothing writes `.target` afterwards; upstream re-reads GetTargetGuid() every tick (Unit.cpp:4195-4213) and aims the shot at currTarget	needs crates/world-core/src/world.rs. Every hunter and every wand user on every ranged pull
AUTOREPEAT_SHOT_LOOP#F2	open	crates/world-core/src/world.rs:61714-61736 `valid_auto_repeat_target` still checks only (a) not awaiting respawn and (b) horizontal_distance <= spell_range_max + both combat reaches. No CanAttack arm (Unit.cpp:4209) and no minimum-range SPELL_FAILED_TOO_CLOSE check, though spell_range_min is available	needs crates/world-core/src/world.rs. Split as the finding directs: CanAttack into valid_auto_repeat_target, the range pair into the fire_auto_shot cast result
AUTOREPEAT_SHOT_LOOP#F3	open	bin/vanilla-world/src/e2e.rs:5027-5038 - the harness still picks whatever creature the login burst creates first (`recv_until(is_creature_create)`), stands at `creature_pos.x + 12.0` and demands three uninterrupted SMSG_SPELL_GOs. Commit 58c82bb4 only improved the failure message (the wait now names the opcodes it saw); the ambient-AI dependency is untouched	owning file bin/vanilla-world/src/e2e.rs. The repair is a seeded non-retaliating creature at a fixed distance, NOT a longer deadline. Do it before the #F1/#F2 work so that work is testable
DELTA_aoe_avoid_small_auras#S2	open	crates/world-core/src/world.rs:59305-59311 `handle_empathy` unchanged, including the player-holder early return; the caster-targeted UF_FLAG_SPECIAL_INFO field push of Aura::HandleAuraEmpathy (SpellAuras.cpp:4351-4372) is still unmodelled. Sole carrier 1462 Beast Lore	NOT ACK: the 'client-tooltip nicety, accepted faithful-lite' argument lives in the report's own prose and a code comment. docs/porting/M4I_AUDIT.md:121-125 states 'Anything not listed here is a bug, not a choice - the port is faithful by default, and reachability arguments do not retire work', and its only entry is the fire-absorb one
DELTA_conditions_engine#F2	open	PARTIAL, 2 of 6. DONE: MapUnitView::is_casting (world.rs:64285) and is_channeling (world.rs:64291), both reading sim.cast.pending - and the second correctly reproduces upstream's quirk that IS_CHANNELING also reads CURRENT_GENERIC_SPELL (UnitCondition.cpp:182-183). REMAINING 4: rage_percent, combo_points and is_aoe_immune have NO MapUnitView override and take the trait defaults (conditions.rs:645/:650/:676); is_interruptible (world.rs:64296-64302) still hard-returns false	needs crates/world-core/src/world.rs. DB: 6 rows use variable 53, 7 use 14, 1 uses 16, 1 uses 62
DELTA_effect_aura_tail#F2	open	crates/world-core/src/world.rs:24829 `effect_durability_damage(target, misc, points: u32)` and :24848 `effect_durability_damage_pct(..., pct: u32)` still take u32 and short-circuit on `points == 0` / `pct == 0`, so a negative (repair) value cannot be represented; upstream SpellEffects.cpp:5218/:5245 pass the signed damage straight to DurabilityPointsLoss(All) where `pNewDurability = pOldDurability - points` clamps UP to max	needs crates/world-core/src/world.rs. Three GM/unused spells (5978, 22068, 23438) - low priority
DELTA_eventai_fill#F4	open	crates/world-core/src/world.rs:43832-43843 the SET_UNIT_FIELD action still ends in `self.broadcast_raw_near(target, &[(index, value)])`, a transient values_update to currently-nearby players; the entity is never mutated, so the server keeps the old value and late arrivals get the original. Upstream CreatureEventAI.cpp:873-886 does `target->SetUInt32Value(field, value)`	needs crates/world-core/src/world.rs. 5 rows, most setting UNIT_NPC_FLAGS(147) on SELF - so server-side gossip/questgiver logic sees pre-event flags
DELTA_split_damage#F2	open	crates/world-core/src/world.rs:38344-38350 the split loop still does `damage = damage.saturating_sub(amount)` then the nested apply_damage(caster, ...) and CONTINUES; upstream Unit.cpp:2551-2555 / :2585-2589 send SPELL_MISS_IMMUNE and `return` out of the entire CalculateDamageAbsorbAndResist for an immune split caster, aborting later splits, the death-prevention step (2602) and the `*absorb` writeback (2607)	needs crates/world-core/src/world.rs. FLAGGED-NEEDS-JUDGMENT in the report; verdict on parity alone is divergent. If ported, pin the upstream quirk with a deliberate test - the faithful behaviour is that the victim eats the full hit
DISPATCH_COVERAGE_AURAS#F19	open	aura 58 MOD_INCREASE_SWIM_SPEED still unimplemented at HEAD: swim speed is the flat constant SWIM_SPEED (crates/world-core/src/update.rs:84), never aura-derived; run_speed_rate (world.rs:58670-58697) folds only 31/32/33	6 reachable of 15 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F21	open	aura 97 MANA_SHIELD still unimplemented at HEAD: AuraBook::absorb (crates/world-core/src/auras.rs:896-916) still consumes only `const SCHOOL_ABSORB: u32 = 69`; `rg -i mana.shield crates/world-core/src/` = 0 files	6 reachable of 10 carriers; 203 live characters know an aura-97 spell (measured 2026-08-02). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F23	fixed	crates/world-core/src/world/spell_math.rs:480 `forced_language(auras)` (`const MOD_LANGUAGE: u32 = 75`, takes the FRONT aura's misc like upstream's ModLangAuras.front()), called at crates/world-core/src/world.rs:44465 `let spoken = forced_language(self.sim.aura.book.of(player_guid)).unwrap_or(language)` in the chat handler's GM/emote branch = HandleMessagechatOpcode's override point	test spell_math.rs:2486 a_mod_language_aura_overrides_the_spoken_language
DISPATCH_COVERAGE_AURAS#F26	open	aura 60 MOD_PACIFY_SILENCE still unimplemented at HEAD: refresh_cc_state reads only AURA_MOD_SILENCE (27) at world.rs:57886 and AURA_MOD_PACIFY (25) at :57889, separately; `rg -i pacify_silence crates/world-core/src/` = 0 files	4 reachable of 13 carriers; 0 live characters hold one (851 Polymorph: Sheep is an NPC-cast variant - mage Polymorph 118 carries auras 5+56, not 60). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F31	open	aura 144 SAFE_FALL still unimplemented at HEAD: crates/world-core/src/world.rs:61400 still carries the literal comment 'Safe Fall (144) height reduction is not modeled (no <=12 aura applies it)'; `rg -i safe.fall crates/world-core/src/` = 0 other files	3 reachable of 5 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F33	open	aura 73 MOD_POWER_COST_SCHOOL still unimplemented at HEAD: spells::power_cost (crates/world-core/src/spells.rs:2143) applies no aura at all; `rg -i power_cost_school crates/world-core/src/` = 0 files	2 reachable of 20 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F34	open	aura 129 MOD_SPEED_ALWAYS still unimplemented at HEAD: run_speed_rate (crates/world-core/src/world.rs:58670-58697) folds only AURA_MOD_DECREASE_SPEED (33), AURA_MOD_INCREASE_SPEED (31) and AURA_MOD_INCREASE_MOUNTED_SPEED (32)	2 reachable of 5 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F35	open	aura 93 MOD_UNATTACKABLE still unimplemented at HEAD: `rg -i unattackable crates/world-core/src/` = 0 files; no UNIT_FLAG_NON_ATTACKABLE / target-drop path	2 reachable of 3 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F36	open	aura 172 MOD_MOUNTED_SPEED_NOT_STACK still unimplemented at HEAD: run_speed_rate (world.rs:58691) reads only kind 32 for the mounted boost	2 reachable of 3 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F40	open	aura 72 MOD_POWER_COST_SCHOOL_PCT still unimplemented at HEAD: spells::power_cost (spells.rs:2143) applies no aura	1 reachable of 5 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F41	open	aura 130 MOD_MOUNTED_SPEED_ALWAYS still unimplemented at HEAD: run_speed_rate (world.rs:58691) reads only kind 32	1 reachable of 4 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F43	open	aura 100 AURAS_VISIBLE still unimplemented at HEAD: `rg -i auras_visible crates/world-core/src/` = 0 files	1 reachable of 2 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F44	open	aura 120 UNTRACKABLE still unimplemented at HEAD: `rg -i untrackable crates/world-core/src/` = 0 files	1 reachable of 2 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F46	open	aura 96 SPELL_MAGNET still unimplemented at HEAD: `rg -i spell.magnet crates/world-core/src/` = 0 files; no SelectMagnetTarget equivalent	1 reachable of 1 carrier (8178 Grounding Totem Effect). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F47	open	aura 151 TRACK_STEALTHED still unimplemented at HEAD: `rg -i track.stealth crates/world-core/src/` = 0 files	1 reachable of 1 carrier (19885 Track Hidden). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F48	open	aura 182 MOD_RESISTANCE_OF_STAT_PERCENT still unimplemented at HEAD: the resistance chain (crates/world-core/src/world/spell_math.rs:295-400, school_resistance_value / armor_value) folds only 22 / 143 / 101 / 142; `rg -i resistance_of_stat` = 0 files	1 reachable of 1 carrier (28574 Arcane Resilience). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F49	open	aura 83 MOD_BASE_RESISTANCE still unimplemented at HEAD: same chain: crates/world-core/src/world/spell_math.rs:307 base_resistance_pct handles 142 (BASE_PCT) only; the flat BASE_VALUE slot 83 has no reader	0 reachable of 12 carriers - bookkeeping, do last, but reachability does not close it (M4I_AUDIT.md:121-125). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F50	open	aura 191 USE_NORMAL_MOVEMENT_SPEED still unimplemented at HEAD: `rg -i use_normal_movement crates/world-core/src/` = 0 files	0 reachable of 3 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F51	open	aura 183 MOD_CRITICAL_THREAT still unimplemented at HEAD: crates/world-core/src/auras.rs:67-82 still declares it deliberately inert (const AURA_MOD_CRITICAL_THREAT = 183) with a written argument and no reader in the threat path	NOT ACK: docs/porting/M4I_AUDIT.md:121-125 - 'Anything not listed here is a bug, not a choice ... reachability arguments do not retire work' - and the file's only entry is the fire-absorb one. 0 reachable of 2 carriers. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F55	open	aura 167 MOD_RANGED_ATTACK_POWER_PCT still unimplemented at HEAD: `rg -i ranged_attack_power_pct crates/world-core/src/` = 0 files; the ranged-AP total folds only the flat 124	0 reachable of 0 carriers - pure bookkeeping. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F56	open	aura 171 MOD_SPEED_NOT_STACK still unimplemented at HEAD: run_speed_rate (world.rs:58688) reads only kind 31 for the ground boost	0 reachable of 0 carriers - pure bookkeeping. Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_AURAS#F61	open	the creature half of HandleAuraGhost still has no field to write: `vis_flags` remains a Player-only field (crates/world-core/src/entities.rs:253, written at update/player_create.rs:572-577 and update/field_updates.rs:415), Creature has no UNIT_FIELD_BYTES_1, and nothing emits index 138 for a creature	needs crates/world-core/src/entities.rs + crates/world-core/src/update/ - belongs with a create-block slice, not the aura dispatch. Zero live reachability (all three aura-95 carriers are TARGET_SELF player spells)
DISPATCH_COVERAGE_AURAS#F63	open	the AURA_MOUNTED arm (crates/world-core/src/world.rs:56905-56925) still ports only the `!displayid` half of Unit::Mount (Unit.cpp:8030-8045); the `IsMounted() && aura && aura->GetAmount() != GetMountID()` refusal is absent because UNIT_FIELD_MOUNTDISPLAYID is not stored - active_mount_display (world.rs:58757) re-derives it from the live aura book, so a taxi/GM mount written directly to the field is invisible to it	needs a `mount_display` field on Player/Creature in crates/world-core/src/entities.rs so the taxi/GM writers and the aura writer share one source of truth
DISPATCH_COVERAGE_AURAS#F7	open	aura 43 SPELL_AURA_PROC_TRIGGER_DAMAGE still unimplemented at HEAD: no proc arm reads aura 43; `rg -i proc_trigger_damage crates/world-core/src/` = 0 files	19 reachable of 47 carriers; 58 live characters know an aura-43 spell (character_spell x spell_template, measured 2026-08-02). Needs crates/world-core/src/world.rs (+ world/spell_math.rs)
DISPATCH_COVERAGE_EFFECTS#F10	open	effect 120 SPELL_EFFECT_TELEPORT_GRAVEYARD still not dispatched: no arm; the id falls to log_unported_effect	2 spells / 0 reachable. Needs crates/world-core/src/world.rs
DISPATCH_COVERAGE_EFFECTS#F11	open	effect 125 SPELL_EFFECT_MODIFY_THREAT_PERCENT still not dispatched: no arm; modify_threat_pct exists only as a content-script ctx helper	0 spell_template rows - bookkeeping. Needs crates/world-core/src/world.rs
DISPATCH_COVERAGE_EFFECTS#F6	open	effect 123 SPELL_EFFECT_SEND_TAXI still not dispatched: the id appears only as positivity/default-target metadata (crates/world-core/src/spells.rs:2356 `const EFFECT_SEND_TAXI: i32 = 123`); taxi_state::activate_taxi exists but has no spell-effect caller	6 spells / 2 reachable. Needs crates/world-core/src/world.rs
DISPATCH_COVERAGE_EFFECTS#F7	open	effect 102 SPELL_EFFECT_DISMISS_PET still not dispatched: still reached only through the per-id DUMMY hack at crates/world-core/src/world.rs:24114 (spell 2641); no effect-102 arm, so any other effect-102 spell no-ops	1 spell / 1 reachable. Needs crates/world-core/src/world.rs
DISPATCH_COVERAGE_EFFECTS#F8	open	effect 11 SPELL_EFFECT_BIND still not dispatched: the behaviour lives only in binder_activate (crates/world-core/src/world.rs:51757), reached from the gossip opcode; a cast of Bind (3286) by any other route binds nothing	3 spells. Needs crates/world-core/src/world.rs
DISPATCH_COVERAGE_EFFECTS#F9	open	effect 57 SPELL_EFFECT_LEARN_PET_SPELL still not dispatched: no arm; the LEARN_SPELL arm is player-only (crates/world-core/src/world.rs:23483-23487)	73 spells / 0 reachable on this realm - but note PetState::training_points now exists (pets.rs:309), so it is no longer subsystem-blocked (see spells__SpellEffects_learn_skill_pet#F3). Needs crates/world-core/src/world.rs
DISPATCH_COVERAGE_OPCODES#F20	open	crates/world-core/src/world.rs:17855-17858 still hardcodes `emotes: Vec::new()` with a KNOWN GAP comment saying QuestTemplate does not carry the offerrewardemote* columns, where PlayerMenu::SendQuestGiverOfferReward (GossipDef.cpp:432-505) writes the leading run of non-zero OfferRewardEmote[4] / OfferRewardEmoteDelay[4] pairs. The layout refutation stands - the gtker model (smsg_questgiver_offer_reward.rs:11-27) agrees with GossipDef.cpp field-for-field	needs crates/world-core/src/world.rs plus the quest_template load. Reachability: every quest turn-in that reaches the reward panel
DISPATCH_COVERAGE_OPCODES#F21	open	crates/wire/src/lib.rs:134 `let fall_time = read_f32(r)?;` and :185 `info.fall_time.to_le_bytes()` unchanged; every outbound sets fall_time: 0.0 (:1689). Upstream Object.h:885 declares `uint32 fallTime` and MovementInfo::Read/Write move it as a plain integer	owning file crates/wire/src/lib.rs. Nothing is wrong on the wire at HEAD (bit-preserving carry, 0.0 == integer 0); the defect is that the VALUE is uninterpretable. Lands when crates/wire owns its own MovementInfo
DISPATCH_COVERAGE_OPCODES#F23	blocked	MISSING INFRASTRUCTURE: wow_world_messages-0.3.0's vanilla ClientOpcodeMessage has no 0x0274 arm, so the frame never becomes a message to match on; `rg '0x0274|STABLE_REVIVE' crates/ bin/` = 0 hits. Needs a 0x0274 read-and-drop entry in the wire-native branch of read_client_message, crates/wire/src/lib.rs	no behavioural gap - upstream NPCHandler.cpp:911 HandleStableRevivePet is itself a DEBUG_LOG stub; only the fallthrough warning
DISPATCH_COVERAGE_OPCODES#F4	open	COMPLETE IN THE WORKING TREE, ABSENT FROM HEAD - stays open only because this triage's bar is at-HEAD. The session arm landed DURING this triage (bin/vanilla-world/src/server.rs gained +66 lines mid-pass): server.rs:2120 `ClientOpcodeMessage::CMSG_SELF_RES => { map.self_res(player_guid); }`. The world-core half it calls: MapHandle::self_res (world.rs:8758), MapState::self_res (world.rs:51260-51268) reproducing read-cast-clear, PLAYER_SELF_RES_SPELL: u16 = 1224 (world.rs:445; verified 0x40C + UNIT_END(188) = 1224), sim.self_res_spells. A dispatch-coverage test guards all four at bin/vanilla-world/src/server.rs:4888-4916. Neither file is committed: `git show HEAD:crates/world-core/src/world.rs | grep -c PLAYER_SELF_RES_SPELL` = 0	CONFIRM-AND-COMMIT, DO NOT RE-IMPLEMENT. Run just check and commit bin/vanilla-world/src/server.rs + crates/world-core/src/world.rs together; if the working tree is reverted this reverts to genuinely undispatched and the fix is the server.rs arm plus the world-core half
DISPATCH_COVERAGE_OPCODES#F5	open	COMPLETE IN THE WORKING TREE, ABSENT FROM HEAD - stays open only because this triage's bar is at-HEAD. The session arm landed DURING this triage (bin/vanilla-world/src/server.rs gained +66 lines mid-pass): server.rs:2102 `CMSG_QUEST_CONFIRM_ACCEPT(confirm) => { map.quest_confirm_accept(player_guid, confirm.quest_id); }`. The world-core half it calls: sim.quest_dividers (world.rs:15310), MapHandle::quest_confirm_accept (world.rs:8739), handler at world.rs:16106. A dispatch-coverage test guards all four at bin/vanilla-world/src/server.rs:4888-4916. Neither file is committed: `git show HEAD:crates/world-core/src/world.rs | grep -c PLAYER_SELF_RES_SPELL` = 0	CONFIRM-AND-COMMIT, DO NOT RE-IMPLEMENT. Run just check and commit bin/vanilla-world/src/server.rs + crates/world-core/src/world.rs together; if the working tree is reverted this reverts to genuinely undispatched and the fix is the server.rs arm plus the world-core half
DISPATCH_COVERAGE_OPCODES#F6	open	COMPLETE IN THE WORKING TREE, ABSENT FROM HEAD - stays open only because this triage's bar is at-HEAD. The session arm landed DURING this triage (bin/vanilla-world/src/server.rs gained +66 lines mid-pass): server.rs:2109 `MSG_QUEST_PUSH_RESULT(result) => { map.quest_push_result(player_guid, ObjectGuid::from_raw(result.guid.guid()), result.message); }` - relaying the guid out of the BODY, which is what QuestHandler.cpp:613-628 does. The world-core half it calls: MapHandle::quest_push_result (world.rs:8744) returning a WorldCommand for the two-hop cross-session route, handled at world.rs:16114, divider cleared. A dispatch-coverage test guards all four at bin/vanilla-world/src/server.rs:4888-4916. Neither file is committed: `git show HEAD:crates/world-core/src/world.rs | grep -c PLAYER_SELF_RES_SPELL` = 0	CONFIRM-AND-COMMIT, DO NOT RE-IMPLEMENT. Run just check and commit bin/vanilla-world/src/server.rs + crates/world-core/src/world.rs together; if the working tree is reverted this reverts to genuinely undispatched and the fix is the server.rs arm plus the world-core half
DISPATCH_COVERAGE_OPCODES#F8	open	COMPLETE IN THE WORKING TREE, ABSENT FROM HEAD - stays open only because this triage's bar is at-HEAD. The session arm landed DURING this triage (bin/vanilla-world/src/server.rs gained +66 lines mid-pass): server.rs:2095 `CMSG_QUESTLOG_SWAP_QUEST(swap) => { map.questlog_swap_quest(player_guid, swap.slot1, swap.slot2); }`. The world-core half it calls: questlog_swap_admitted (world.rs:477-481), MapHandle::questlog_swap_quest (world.rs:8729), handler at world.rs:51235. A dispatch-coverage test guards all four at bin/vanilla-world/src/server.rs:4888-4916. Neither file is committed: `git show HEAD:crates/world-core/src/world.rs | grep -c PLAYER_SELF_RES_SPELL` = 0	CONFIRM-AND-COMMIT, DO NOT RE-IMPLEMENT. Run just check and commit bin/vanilla-world/src/server.rs + crates/world-core/src/world.rs together; if the working tree is reverted this reverts to genuinely undispatched and the fix is the server.rs arm plus the world-core half
MOVEMENT_SWEEP#F1	fixed	bin/vanilla-world/src/server.rs:2927 `ClientOpcodeMessage::CMSG_MOVE_TIME_SKIPPED(skipped) => map.move_time_skipped(...)`; relay body crates/world-core/src/world.rs:494 `time_skipped_relay_body` writes wire::write_packed_guid(mover) + skipped.to_le_bytes(), matching HandleMoveTimeSkippedOpcode's `data << mover->GetPackGUID(); data << timeSkipped;`	guarded by server.rs:4792 move_time_skipped_is_dispatched
MOVEMENT_SWEEP#F2	open	no IsValidMapCoord / finite guard on the inbound move path: `rg 'is_valid_map_coord|IsValidMapCoord|is_finite'` over crates/world-core/src/world.rs and bin/vanilla-world/src/server.rs = 0 hits on that path; only the transport-offset 50/50/100 gate (transport_offset_is_sane) exists. Upstream VerifyMovementInfo (MovementHandler.cpp:684-713) rejects the packet before any relocation	needs crates/world-core/src/world.rs (or the server.rs handler, at VerifyMovementInfo's position). Corruption/DoS backstop: a pos.x = f32::NAN is written into the entity and fanned out
SPELL_CAST_SWEEP#F2	open	PARTIAL. DONE: world.rs:38327-38335 computes `let landed = damage;` (takenOrAbsorbedDamage) and runs aura_state::interrupt_auras on `landed > 0` BEFORE the `if damage == 0 { return absorbed; }` bail at world.rs:38373, with the Direct => DAMAGE_INTERRUPT_MASK | NON_PERIODIC_DAMAGE split. REMAINING: the channel break. Upstream Unit.cpp:949-952 puts `if (Spell* spell = victim->GetCurrentSpell(CURRENT_CHANNELED_SPELL)) if (ChannelInterruptFlags & actionInterruptFlags) InterruptSpell(...)` inside the same takenOrAbsorbedDamage block; the port's copy is at world.rs:29231-29235 inside spell_pushback, reached only at world.rs:38389 - after the bail	needs crates/world-core/src/world.rs. Keep the cast-pushback Delayed/DelayedChannel arms gated on damage > 0
ai__CreatureAI_base#F4	open	crates/world-core/src/world.rs:358 `const TICK_INTERVAL: Duration = Duration::from_millis(500);` unchanged; resolve_combat / select_threat_targets / leash pursuit all evaluate once per 500 ms where UnitAI::UpdateAI(diff) runs per world update with the real frame diff	NOT ACK: docs/porting/UPSTREAM_SYNC.md:1898 DESCRIBES the 500 ms actor tick as the architecture (ADR 0001) but it is not a 'Missing - owners' row and not an M4I_AUDIT intentional divergence. The finding's own suggested fix is 'none required if the 500 ms tick is the intended cadence' - this is a HUMAN's call to write down, not a fixer's dispatch
auras__SpellAuraHolder#F6	open	crates/world-core/src/world/aura_state.rs still implements only the multirank and spell-group arms of RemoveNoStackAurasDueToAuraHolder (Unit.cpp:4935-5060). Absent: no `triggered_by` field on ActiveAura, no diminishing-returns group, no SPELL_ATTR_EX_AURA_UNIQUE same-id arm reachable from the removal path, no cast-item guard (`rg cast_item world/aura_state.rs` finds only the cast-state plumbing at :505/:656), no IsPassiveSpellStackableWithRanks early-out, no IsSpellWithCasterSourceTargetsOnly exemption	needs crates/world-core/src/world.rs (+ world/aura_state.rs) and the DR model. Not observable through any measured spell today
auras__SpellAuraHolder#F7	open	crates/world-core/src/world.rs:63298-63300 the aura snapshot is still `aura.expires_at.map_or(0, |at| at.saturating_duration_since(now)...)` - 0 for a PERMANENT holder and 0 for an ELAPSED one - and the restore feeds it back through AuraBook::apply (world.rs:41656 `duration_ms: saved.remaining_ms`) whose `permanent = duration_ms == 0` reading makes both permanent. The column can hold -1: crates/db/migrations/characters/0006_character_auras.sql:15 `remaining_ms integer NOT NULL DEFAULT 0`. Upstream Player::_SaveAuras (Player.cpp:16049) writes int32 and _LoadAuras (:14831) keys the offline-decay skip on `remaintime != -1`	needs crates/world-core/src/world.rs + crates/world-core/src/entities/player/auras.rs
auras__SpellAuras_charm_possess_fear#F2	open	PARTIAL, and the finding's headline is now false. DONE: auras::AURA_FEIGN_DEATH = 66 and handle_feign_death (world.rs:40206-40236) set UNIT_DYNFLAG_DEAD (0x20 on field 143), run end_attack + interrupt_cast, wipe the feigner from every threat_state.table entry (upstream addThreatPercent(-100)) and re-point engaged creatures via creature_victim_lost; on-sight aggro skips a feigner at world.rs:6084-6091. REMAINING: the per-attacker resist roll for player-controlled targets (SpellAuras.cpp:2396-2415 - max CalculateSpellMissChance over non-player-controlled attackers, roll_chance_f, and on failure SendFeignDeathResisted + AttackStop WITHOUT the state) and InterruptSpellsCastedOnMe	needs crates/world-core/src/world.rs. CORRECTION: the report names UNIT_FLAG2_FEIGN_DEATH; 1.12 has no such field - upstream uses addUnitState(UNIT_STAT_FEIGN_DEATH) + UNIT_DYNFLAG_DEAD, which is what the port does. The port's interrupt_cast(holder) is the different Unit.cpp:10461 prevent-interrupt-message arm, not InterruptSpellsCastedOnMe
auras__SpellAuras_charm_possess_fear#F3	fixed	crates/world-core/src/world.rs:57435-57440 `if matches!(kind, auras::AURA_MOD_CONFUSE | auras::AURA_MOD_FEAR) { if apply { self.sim.threat_state.suppressed.insert(holder) } else if !self.unit_suppresses_threat(holder) { ...remove(&holder) } }` - the insert/remove plus the IsSuppressedTarget-equivalent re-check; honoured by victim selection at world/threat_state.rs:444/:476	
auras__SpellAuras_handlers#F2	open	PARTIAL, 2 of 4. DONE: (a) UNIT_FLAG_IMMUNE set/cleared and pushed in handle_school_immunity_side_effects (world.rs:57737-57810) - but see the NEW auras__SpellAuras_handlers#F5, the player arm of that push is a regression; (d) hostile-ref suppression via threat_state.suppressed with the last-aura early-out (:57768) and the overlapping-suppressor guard (:57776). REMAINING: (b) the negative-aura school purge - SpellAuras.cpp:3002-3024 walks every holder removing any whose GetSpellSchoolMask & school_mask and which is not SPELL_ATTR_NO_IMMUNITIES, not positive and not itself; the port has only the adjacent INVULNERABILITY_BUFF_CANCELS arm at :57763. (c) MECHANIC_BANISH -> UNIT_STAT_ISOLATED (SpellAuras.cpp:3025-3031) absent	needs crates/world-core/src/world.rs
auras__SpellAuras_handlers#F4	open	crates/world-core/src/world.rs:28206-28219 `player_in_combat` still derives a player's combat purely from melee.state membership plus the player_combat_until deadline; there is no hostile-reference notion, no periodic 'flagged but nobody is on me -> exit' check, and combat exit does not route through end_attack's AttackStop. Upstream CombatManager::Update (CombatManager.cpp:74-105) -> Unit::HandleExitCombat -> CombatStop (Unit.cpp:6616-6637)	needs crates/world-core/src/world.rs. REGRESSION WARNING: model the EXIT, never the entry - widening the combat predicate is exactly what got the sibling #F3 refuted (805c0307, 125 druids would have been pinned in combat)
auras__SpellAuras_shapeshift_mount#F3	fixed	crates/world-core/src/world/aura_state.rs:923 `water_breathing_multiplier` returns 0.0 while any AURA_WATER_BREATHING (82) holds else the (100+amount)/100 product over aura 155; crates/world-core/src/world/aura_state.rs:948 `refresh_water_breathing` writes it via PlayerEnvironment::set_breathing_multiplier, called from the aura side-effect path at aura_state.rs:904; read by the drowning timer at environment.rs:334/:459	
auras__SpellAuras_shapeshift_mount#F5	open	the fall-damage exemption is ported (world.rs handle_fall returns early on aura 105/106) but the movement side is not: the only sender in the tree is MapState::creature_set_feather_fall (crates/world-core/src/world.rs:35087, the SMSG_SPLINE_MOVE_FEATHER_FALL pair) and it is reachable only from a content script (crates/content/src/world_scripts/item_scripts.rs); no aura apply/remove path calls it and the client-controlled SMSG_MOVE_FEATHER_FALL / SMSG_MOVE_NORMAL_FALL pair does not exist	needs crates/world-core/src/world.rs. Slow Fall (130) is a level-12 mage ability held by 225 live characters; Levitate (1706) by 190
combat__Unit_RollMeleeOutcome#F4	open	PARTIAL, 1 of 3. DONE: the parry band is zeroed for a ranged ability - melee_side(caster, target, spells::is_ranged(spell)) at world.rs:29738 feeds MeleeSide::ranged (world.rs:60642). REMAINING all three ordered items: (1) dodge is still ALWAYS rolled - combat::roll_ability_hit (combat.rs:692-695) adds bands.dodge unconditionally where CanDodgeAbility (Unit.cpp:3162-3170) refuses any DmgClass != MELEE; 237 spell_template rows are dmg_class = 3. (2) the predicate is wrong - spells::is_ranged is SPELL_ATTR_USES_RANGED_SLOT, not dmg_class == 3, so the 57 RANGED-class rows lacking that attribute (Blind 2094, Pulverize 2676, Throw Rock 4164/4165, Net 6533) still open a PARRY band too. (3) SpellAvoid (combat.rs:661-674) still has no Deflect variant	needs crates/world-core/src/world.rs + combat.rs. REGRESSION WARNING: preserve the asymmetry - CanDodgeInCombat on the WHITE-swing path has no damage-class exclusion, so a ranged auto-shot must stay dodgeable
combat__Unit_power#F1	fixed	crates/world-core/src/world.rs:21183 `regenerate_creatures` heals `(creature.max_health / 3).max(1)` per beat (NOT snap-to-full) for an out-of-combat regenerates_health creature, on CREATURE_REGEN_EVERY_TICKS = 10 (world.rs:367, 10x500ms = REGEN_TIME_FULL_UNIT), driven from update_tick at world.rs:20099; power half world.rs:21230 regenerate_creature_power	
combat__Unit_power#F3	open	crates/world-core/src/world.rs: threat_state::threat_assist is called ONLY from the heal path (world.rs:25988); the energize branch adds power and sends the log with no assist. Upstream EnergizeBySpell (Unit.cpp:7234-7241) always follows ModifyPower with `threatAssist(this, damage * 0.5f * GetSpellThreatMultiplier(spellInfo), spellInfo)`. The four level-scaled EffectEnergize specials (SpellEffects.cpp:2095-2118: 9512 / 24571 / 24532, and the 5530 rogue no-op) are also absent	needs crates/world-core/src/world.rs. Overlaps spells__SpellEffects_apply_energize#F2 (same threat-assist defect, two reports) - fix together
combat__Unit_power#F4	open	crates/world-core/src/entities/world_load.rs:427 and :836 and crates/world-core/src/entities/creature_stats.rs:884 all read `regenerates_health: row.regeneratestats & 0x2 != 0` with no ALLOW_INTERACTION_WHILE_IN_COMBAT exclusion. Verified upstream BY LINE: Creature.h:835 `(RegenerateStats & REGEN_FLAG_HEALTH) != 0 && !(GetCreatureInfo()->HasFlag(CreatureTypeFlags::ALLOW_INTERACTION_WHILE_IN_COMBAT))`, REGEN_FLAG_HEALTH = 0x002 (Creature.h:426) - the 0x2 is correct, the exclusion is what is missing. type_flags is already loaded	owning files crates/world-core/src/entities/{world_load,creature_stats}.rs - does NOT need world.rs. NEWLY more reachable: it no longer gates only the evade snap, it gates the new periodic regen tick (combat__Unit_power#F1)
combat__Unit_target_selection#F2	open	PARTIAL. DONE: crates/world-core/src/world.rs:28068 `refresh_combat_flag` sets/clears 0x0008_0000 on BOTH creature.unit_flags and player.unit_flags and broadcasts UNIT_FIELD_FLAGS (46) on the flip; called from begin_attack :27456, end_attack :27496, the regen beat :21171, the aura path :58550. REMAINING: UNIT_FLAG_PET_IN_COMBAT (0x0800). Upstream Unit.cpp:8199-8201 sets it on the owned/charmed unit itself when `HasCharmer() || !GetOwnerGuid().IsEmpty()` and Unit.cpp:8327 clears it; the port's constant at world.rs:543 is referenced ONLY by MORPH_PRESERVED_UNIT_FLAGS, never written on aggro	needs crates/world-core/src/world.rs
combat__Unit_target_selection#F5	open	PARTIAL. DONE for the Spell::finish path: world.rs:29873-29876 sends SMSG_CANCEL_COMBAT to a player caster in stop_auto_attack_on_finish. REMAINING: the AttackStop path the finding is about - end_attack (world.rs:27634-27669) broadcasts SMSG_ATTACKSTOP to observers and refreshes the combat flag but never sends the player-specific cancel, so a server-initiated stop (victim died, GM despawn) leaves the client swinging. upstream Unit.cpp:6603-6604 `if (!clientInitiated && IsPlayer()) SendAttackSwingCancelAttack()`	needs crates/world-core/src/world.rs
conditions__Conditions#F1	open	crates/world-core/src/conditions.rs:227 `1 => ctx.auras.contains(&value1.unsigned_abs())` - value2 (the effect index) is still discarded, where Conditions.cpp:182-185 does `target->HasAura(m_value1, SpellEffectIndex(m_value2))`. ConditionContext::auras carries spell ids only, so the operand cannot be honoured without enriching the context	needs crates/world-core/src/conditions.rs plus the context producers
conditions__Conditions#F2	fixed	crates/world-core/src/conditions.rs:305-307 carries the guard comment tying the omitted `!rewarded` check to the rewarded-leaves-the-log invariant - the finding's ONLY suggested action ('none required; add a comment'); the invariant is enforced at crates/world-core/src/world/questgiver_ops.rs:594-598 (quest_log.remove(index) then completed_quests.insert(quest))	STALE LEDGER (mode 1): `## Resolution (2026-06-14)` section, no bullet
conditions__Conditions#F3	open	ESCALATED - the resolution that retired it is stale. `SkillRank` now carries `perm_bonus: i16` (crates/world-core/src/entities/item.rs:59-60, doc: 'Transient permanent bonus from SPELL_AURA_MOD_SKILL_TALENT. upstream: SKILL_PERM_BONUS') alongside temp_bonus, so the 2026-06-14 claim 'no permanent skill bonus is modeled anywhere' is FALSE. Upstream Conditions.cpp:218 / :384 call GetSkillValueBase = GetSkill(id, true, false) = value + perm bonus (Player.h:1725-1727); the port still compares rank.value alone at crates/world-core/src/conditions.rs:248-251 (kind 7) and :300-309 (kind 29). MEASURED: 60 vanilla.conditions rows use type 7 or 29; 16,430 of 21,811 live characters know at least one aura-98 spell	owning file crates/world-core/src/conditions.rs - a two-site `+ i32::from(rank.perm_bonus)`. Does NOT need world.rs. Cheapest high-reach fix in the tier
conditions__Conditions#F4	open	crates/world-core/src/world.rs:46424 `condition_satisfied(&self, condition: u32, player: &Player)` and :46436 condition_satisfied_from still require a Player; the dbscript TERMINATE_COND path fails closed with no player. CanBeUsedWithoutPlayer (Conditions.cpp:1003-1021) and the per-kind CheckParamRequirements are unported	needs crates/world-core/src/world.rs. Of the implemented kinds only ACTIVE_GAME_EVENT (12) is reachable player-lessly
death__Player_Corpse#F4	open	crates/world-core/src/world.rs:58717-58800 `hidden_from` models only the spirit-service half (npcflag SPIRIT_SERVICE_FLAGS hidden from non-ghosts, :58725-58731); a released ghost still sees every ordinary live creature at any distance, where Creature::IsVisibleInGridForPlayer (Creature.cpp:2152) shows a ghost only live creatures within (20+25)*aggro-rate of its own corpse plus VISIBLE_TO_GHOSTS creatures	needs crates/world-core/src/world.rs. Lands in the same hidden_from rewrite as maps__visibility#F4/#F5/#F6
entities__Item#F4	open	PARTIAL (as the report itself records). crates/world-core/src/update/field_updates.rs:503-508 `visible_item_update(owner, slot, entry, temp_enchant)` still takes two scalars and hardcodes the perm-enchant and suffix words. The faithful `visible_item_fields(Option<&OwnedItem>)` mapping exists and the CREATE path uses it; the three partial-update call sites in world.rs do not, and the temp-enchant expiry arm still zeroes the perm-enchant and random-property words where upstream Player::SetVisibleItemSlot only zeroes for `pItem == nullptr`	needs crates/world-core/src/world.rs + update/field_updates.rs + update.rs (the pub use). Land with entities__Item#F5's wire work
entities__Item#F5	blocked	MISSING INFRASTRUCTURE, re-verified unchanged: crates/world-core/src/update/player_create.rs:992 `item_object` still calls item_mask alone and never applies item_raw_fields; the typed UpdateItem mask cannot express fields 25/26/27 (one enchant setter, every generic accessor pub(crate)) and Object has no raw-bytes variant. Needs item_block made pub(crate) plus a new wire::values_block builder in crates/wire/src/lib.rs	
entities__Player_item_use#F3	blocked	MISSING SCHEMA COLUMN, measured live: `\d vanilla.item_instance` = item_guid, owner_guid, entry, stack_count, durability, temp_enchant_id, temp_enchant_expires_at, perm_enchant_id, randomprop_id, duration, dyn_flags, creator_guid, item_text_id - no spell_charges. crates/world-core/src/entities/item.rs:362 `spell_charges: template.spell_charges` seeds every instance from the template	no porting doc records dropping it; UPSTREAM_SYNC.md:1833 only defers charge-scaled SELL PRICES on top of it, which is not the same decision
entities__Player_item_use#F4	open	`rg 'used_in_spell|SetUsedInSpell' crates/ bin/` = 0 hits; there is no in-use flag on an item during a timed cast, where Player.cpp:7585 sets item->SetUsedInSpell(true) for the cast's duration. The Rust idiom is memory-safe (consume_item re-resolves by guid), so this is behaviour-only: an item moved/destroyed/sold mid-cast is silently not consumed and the spell still lands	needs crates/world-core/src/world.rs
entities__Unit_relations#F4	open	no CanAssist / CanCooperate / CanInteract predicate exists anywhere (conditions.rs:401 `CanAssist = 8` is the unrelated UnitCondition variable); beneficial-spell target selection still uses ad-hoc friendliness rather than Relations.cpp:458-511's `GetReactionTo < REP_FRIENDLY` + duelArbiter/duelTeam + FFA-parity gate	NOT ACK: the report's own 'RESOLUTION (no code change) ... a unified assist abstraction for those edges would be a speculative single-use abstraction' is precisely the class of argument docs/porting/M4I_AUDIT.md:121-125 bars, and M4I_AUDIT lists no such entry. Either port it or have a human record the narrowing
entities__WorldObject_spatial#F2	open	`rg 'normalize_map_coord|MAP_HALFSIZE|17066' crates/world-core/src/` = 0 hits; pick_wander_point / heel_point / reachable_point / the summon scatters all return the raw projected x/y, where GridDefines.h:169 NormalizeMapCoord clamps to +/-(MAP_HALFSIZE-0.5) at the tail of GetRandomPoint (Object.cpp:1656), MovePositionToFirstCollision (:1757) and GetNearPoint2dAt (:2352)	needs crates/world-core/src/world.rs. Unreachable for normal content (only within a wander radius of the +/-17066 yd map edge) - lowest priority in the tier
entities__WorldObject_summon#F6	open	crates/world-core/src/world/summon_state.rs:136-173 `TempSummon` still models upstream's nine TempSpawnType values as `(expires_at, ooc_only)` with no `kind` field, so the death path cannot tell TEMPSPAWN_TIMED_OR_CORPSE_DESPAWN (lifetime keeps counting down while dead) from TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN (OOC lifetime stops mattering once dead); both take the corpse delay outright	owning file crates/world-core/src/world/summon_state.rs - a `kind: TempSpawnType` threaded from every summon site. The report's R1/R2 residuals ARE closed: corpsedecay landed in 9d0a4e3d, the looted-summon acceleration in loot_state.rs
handlers__CombatHandler#F3	open	crates/world-core/src/world.rs `set_sheathed` still writes only player.sheath_state and broadcasts UNIT_FIELD_BYTES_2 (index 164); `rg VIRTUAL_ITEM crates/world-core/src/world.rs` = 0 hits, where Player::SetSheath (Player.cpp:7916-7944) sets the three UNIT_VIRTUAL_ITEM_SLOT_* fields per state before the byte write 'so other players see the sheath change'	needs crates/world-core/src/world.rs. Cosmetic, observer-only
handlers__MiscHandler#F4	fixed	crates/world-core/src/world.rs:16018-16021 `let mover = task.client_mover(player); if mover != player { task.broadcast_target_field(mover, target); }` - the port of `if (Unit* mover = _player->GetMover()) if (mover != _player) mover->SetSelectionGuid(guid)`, the one sliver the finding was held open for; broadcast_target_field at :16010 and reveal_faction_of were already closed	
handlers__MiscHandler#F6	fixed	crates/world-core/src/world.rs:57179 `if (action != 0 || kind != 0) && !action_button_type_admitted(kind) { return; }` in front of the store, clearing branch exempt as upstream; action_button_type_admitted (world.rs:458) admits {0x00,0x40,0x41,0x80}, all verified BY NUMBER against Entities/Player.h:150-154	
handlers__SpellHandler#F5	dup	DISPATCH_COVERAGE_OPCODES#F4	same CMSG_SELF_RES defect and the same missing PLAYER_SELF_RES_SPELL plumbing; that finding carries the fuller analysis plus the half-applied-working-tree note
handlers__SpellHandler#F8	open	bin/vanilla-world/src/server.rs:3289-3292 still routes both `ClientOpcodeMessage::CMSG_CANCEL_CAST(_)` and `CMSG_CANCEL_CHANNELLING(_)` to a single `map.cancel_cast(player_guid)` with the spell id dropped; upstream HandleCancelCastOpcode (SpellHandler.cpp:404-420) scopes InterruptNonMeleeSpells to the named spellId while HandleCancelChanneling (:541-551) reads-and-discards it and touches only CURRENT_CHANNELED_SPELL	owning files bin/vanilla-world/src/server.rs + crates/world-core/src/world.rs. Note the port's extra GCD-free-on-cancel is not in the C++ cancel path - decide that deliberately, it is player-favourable
maps__visibility#F4	open	crates/world-core/src/world.rs:58717-58800 `hidden_from` has no alive/dead branch for PLAYER targets; a released ghost (`!IsAlive() && m_deathTimer == 0`) is visible to a living observer where Player::IsVisibleInGridForPlayer (Player.cpp:18014-18045) hides it unless grouped/GM/near-corpse, and vice versa	needs crates/world-core/src/world.rs. Lands in one hidden_from rewrite with #F5, #F6 and death__Player_Corpse#F4
maps__visibility#F5	open	crates/world-core/src/world.rs:58725-58737 implements only the SPIRIT_SERVICE_FLAGS and CREATURE_EXTRA_FLAG_INVISIBLE cases; there is no `IsAlive() || !IsCorpseExpired()` gate for a living observer and no general CreatureTypeFlags::VISIBLE_TO_GHOSTS handling, where Creature::IsVisibleInGridForPlayer (Creature.cpp:2152-2185) has both	needs crates/world-core/src/world.rs. Same hidden_from rewrite
maps__visibility#F6	open	crates/world-core/src/world.rs:58790-58794 the stealth-detection block still checks arc + distance only and says so in-line: '(LoS is not yet folded in.)'; upstream Unit.cpp:8607-8610 requires IsWithinLOS(ox, oy, oz) after the distance/arc pass	needs crates/world-core/src/world.rs. Same hidden_from rewrite
movement__ChasePointFollow#F3	open	crates/world-core/src/motion/motion_master.rs:510 `let recalc_band = Self::RECALCULATE_RANGE + self.dist;` (2.5 + dist), documented in-code as an approximation. Missing from GetDynamicTargetDistance(forRangeCheck=true) (TargetedMovementGenerator.cpp:1065-1080): the bounding-radius terms `(FOLLOW_RECALCULATE_RANGE - target_br) + FOLLOW_RECALCULATE_FACTOR * (owner_br + target_br)`, the `i_offset > FOLLOW_DIST_GAP_FOR_DIST_FACTOR (1.0)` gate, and the RANDOM_MOTION_TYPE doubling	owning file crates/world-core/src/motion/motion_master.rs - does NOT need world.rs
movement__MoveSpline#F2	open	crates/world-core/src/update/movement.rs:100, :127 and :213 apply `.max(1)` - a FLOOR, correctly documented as the `spline.length() < minimal_duration` arm of MoveSpline.cpp:132-135. The `+1` BASE is a different thing: CommonInitializer seeds `time(minimal_duration)` before the accumulate (MoveSpline.cpp:92-101), so Duration() = 1 + sum. Every leg is still 1 ms short	owning file crates/world-core/src/update/movement.rs - does NOT need world.rs. Sub-frame, lowest priority; do it while the file is open
movement__MoveSpline#F3	open	crates/world-core/src/update/movement.rs:188 `taxi_flight_move` still does one `spline.length_between(first, last) as f32 / 32.0 * 1000.0` divide and a single `as u32`, where CommonInitializer::operator() (MoveSpline.cpp:97-101) accumulates `int32 time += SegLength(i) * velocityInv` so the total is sum-of-truncations, not truncation-of-sum	owning file crates/world-core/src/update/movement.rs. Not player-observable (a few ms on a ~100 s flight)
movement__RandomWaypointFleeHome#F6	open	crates/world-core/src/world.rs:40301 `if !self.map_is_instanceable() && horizontal_distance(&current, &home) > 150.0` - map_is_instanceable() is true for battlegrounds as well as dungeons, where HomeMovementGenerator skips the despawn only for `!IsDungeon()`. The exact analogue map_is_dungeon() already exists and is used at world.rs:40948, :47202, :50541, :51156, :52733	needs crates/world-core/src/world.rs. One word. Reachability: every battleground creature
quests__Player_quest#F7	open	crates/world-core/src/world/questgiver_ops.rs:524 `money_reward: Gold::new(template.rew_or_req_money.max(0).unsigned_abs())` always; upstream Player::SendQuestReward (Player.cpp:13988-13996, re-read) branches on level - below the cap it writes XP then GetRewOrReqMoney(), at the cap it writes 0 then `GetRewOrReqMoney() + int32(GetRewMoneyMaxLevel() * RATE_DROP_MONEY)`. The money actually credited IS correct (questgiver_ops.rs:502-514 uses the max_level_money() accessor); only the displayed figure diverges	owning file crates/world-core/src/world/questgiver_ops.rs - does NOT need world.rs. 3,493 quests have rewmoneymaxlevel > 0. The `.max(0)` clamp is also still an undocumented divergence from upstream's uint32(negative) wrap - a human call for M4I_AUDIT.md
quests__Player_quest#F8	open	crates/world-core/src/world/questgiver_ops.rs:502 `let mut money_delta = i64::from(template.rew_or_req_money);` reads the raw field; upstream Quest::GetRewOrReqMoney() (QuestDef.cpp:211-217, re-read) returns a non-positive value unscaled and scales a POSITIVE one by `sWorld.getConfig(CONFIG_FLOAT_RATE_DROP_MONEY)`. Identity at the stock rate 1.0, live on any realm that tunes it - which is exactly what the option exists for	owning file crates/world-core/src/world/questgiver_ops.rs - does NOT need world.rs. Same accessor-read-as-field class as the already-fixed F6; a sweep of every GetX()-with-logic in QuestDef.cpp is warranted
quests__QuestHandler#F3	fixed	crates/world-core/src/world.rs:46178-46182 `if quest.is_repeatable() && quest.method != 2 { quests::dialog::REWARD_REP } else { REWARD2 }`, and the involved-branch auto-complete arm yields REWARD_REP at world.rs:46212; matches QuestHandler.cpp:677-681	STALE LEDGER (mode 1): the report carries a `## Resolution` section claiming this since 2026-06-14 with no `- Resolution:` bullet, so the ledger never saw it
quests__QuestHandler#F5	open	STATED CAUSE REFUTED, RE-AIMED. The decode panic was a TEST-CLIENT defect: reports/parity/E2E_BASELINE.md:57-72 traces the test going green to two test-side commits (a27ae5c2 dropped a redundant CMSG_QUESTGIVER_QUERY_QUEST; fc3ea7d2 drained the church create burst) and the panic to gtker's read_c_string_to_vec CSTRING_LARGEST_ALLOWED = 256 meeting the duplicate frame; DISPATCH_COVERAGE_OPCODES#F20 independently refutes the layout for OFFER_REWARD. REMAINING, in the other symbol the finding named and confirmed present at HEAD against Player::SendQuestReward (Player.cpp:13979-14006): (1) questgiver_ops.rs:522 `unknown: 0` where Player.cpp:13985 writes uint32(0x03) - all 4,245 quests; (2) :524's `.max(0)` clamp where :13990 reinterprets the signed value - 69 quests with reworreqmoney < 0; (3) the max-level money branch (= quests__Player_quest#F7) - 3,493 quests	owning file crates/world-core/src/world/questgiver_ops.rs - does NOT need world.rs
spells__SpellEffects_apply_energize#F2	open	crates/world-core/src/world.rs: the energize branch sends the power update and SMSG_SPELLENERGIZELOG but never calls threat_assist; the only caller of threat_state::threat_assist is the heal path at world.rs:25988. Upstream Unit.cpp:7240 EnergizeBySpell always does `victim->getThreatManager()...threatAssist(this, float(damage)*0.5f*GetSpellThreatMultiplier(spellInfo), spellInfo)`	needs crates/world-core/src/world.rs. Same defect as combat__Unit_power#F3 in a second report - fix together, and consider DUPing one
spells__SpellEffects_dispel_threat#F4	open	crates/world-core/src/world.rs:24622-24647 `dispel_mechanic` still filters `.is_some_and(|spell| spell.mechanic == mechanic)`; SpellAuraHolder::HasMechanic (SpellAuras.cpp:5788-5797) matches `m_spellProto->Mechanic == mechanic` OR `EffectMechanic[i] == mechanic` on any applied slot. SpellTemplate::effect_mechanic exists (spells.rs:311), is loaded (spells.rs:1483) and is already used by the immunity path (world/spell_math.rs:544-548)	needs crates/world-core/src/world.rs. One-line filter widening. Escape Artist (20589) is held by 2,149 of 21,811 characters and mechanic 11 (snare) is effect-only on 98 spells vs spell-wide on 64 - it fails against exactly the snares it exists to break
spells__SpellEffects_item_enchant#F1	open	crates/world-core/src/world/duel_ops.rs:50-51 still gates on `world.sim.dbc.area_allows_dueling(me.position.zone)` / `(other.position.zone)` - a ZONE id from CMSG_ZONEUPDATE, not the fine-grained AreaTable id EffectDuel reads (SpellEffects.cpp:4243-4255 `GetAreaEntryByAreaID(caster->GetAreaId())`). area_allows_dueling and the 0x40 flag value are correct	owning file crates/world-core/src/world/duel_ops.rs, but it drags in area-id plumbing - schedule with whatever adds it. Major cities are themselves flagged zone rows, so the common case is preserved; the gap is inner sub-areas
spells__SpellEffects_learn_skill_pet#F3	open	UNBLOCKED. Still absent: LEARN_SPELL is player-only at crates/world-core/src/world.rs:23483-23487 (`if trigger != 0 && target.is_player()`), and there is no effect-57 arm. But the finding's stated blocker ('depends on pet training points, which are pet-subsystem state') is gone: PetState::training_points exists and is loaded and saved (crates/world-core/src/pets.rs:309, :392, :495)	needs crates/world-core/src/world.rs. The work is now just the two arms
spells__SpellEffects_misc#F4	open	crates/world-core/src/world.rs:23493-23504 the CREATE_ITEM arm uses `spells::effect_count(...).max(1)` then `give_item(target, entry, count)` with no clamp; upstream DoCreateItem (SpellEffects.cpp:1975-1980) sets `num_to_add = max(damage,1)` then `if (num_to_add > pProto->Stackable) num_to_add = pProto->Stackable`	needs crates/world-core/src/world.rs. Dormant for the conjure set (counts within stack limits)
spells__SpellEffects_misc#F5	open	`rg -i 'SET_PROFICIENCY|SendProficiency|proficiency' crates/ bin/` finds only the equip gate (crates/world-core/src/inventory.rs:177-213) - no effect-60 arm in the dispatch and no packet ever sent, where Spell::EffectProficiency (SpellEffects.cpp:2317-2335) ORs EquippedItemSubClassMask into m_WeaponProficiency / m_ArmorProficiency and calls Player::SendProficiency (Player.cpp:17119, SMSG_SET_PROFICIENCY = u8 itemClass + u32 subclassMask)	needs crates/world-core/src/world.rs. MEASURED: 28 spells carry effect 60 and 21,810 of 21,811 live characters hold at least one, so every login is short at least three packets. Proficiency spells are SPELL_ATTR_PASSIVE, so the login replay is part of the fix
spells__SpellEffects_trigger_script#F3	open	PARTIAL. DONE: the IsSpellRequireTarget gate at world.rs:23519-23525 `let require_target = self.sim.spell_store.get(trigger).is_some_and(spells::is_spell_require_target); let trigger_target = if require_target { target } else { caster };` (predicate at spells.rs:659). REMAINING: dest-location forwarding - EffectTriggerSpell (SpellEffects.cpp:1612-1644) also forwards a dest when the trigger carries TARGET_FLAG_DEST_LOCATION (from the parent's dest, else unitTarget's position); execute_cast(..., None, None, true) still passes no dest	needs crates/world-core/src/world.rs
spells__SpellMgr_chains_groups#F4	open	crates/world-core/src/spells.rs:1228-1233 `ChainNode { prev, req }` still drops `first` and `rank`, and the loader SELECTs only spell_id/prev_spell/req_spell although vanilla.spell_chain carries first_spell and rank; upstream SpellMgr.h:1886 is `SpellChainNode { prev, first, req, rank }` and GetSpellRank returns node.rank	owning file crates/world-core/src/spells.rs - does NOT need world.rs. No live behavioural break (first is recomputed by walking prev, and GetSpellRank's only classic consumers are unported); a fidelity/structural gap, lowest priority in the tier
spells__Spell_go_visual#F6	open	crates/world-core/src/update/combat_wire.rs:82-96 `spell_start(caster, target, spell, cast_ms, cast_item, ammo)` has no `triggered` parameter and sets only `.set_unknown2()` plus the ammo rider, so CAST_FLAG_HIDDEN_COMBATLOG (0x01) is never set on a SMSG_SPELL_START; upstream Spell::SendSpellStart (Spell.cpp:3821-3826) does `if (m_triggeredByAuraSpell || m_hideInCombatLog) castFlags |= CAST_FLAG_HIDDEN_COMBATLOG`. spell_go_multi does carry the bit - only the START half is missing	owning file crates/world-core/src/update/combat_wire.rs plus the call sites in world.rs / world/cast_state.rs. Cosmetic; frame length unchanged
spells__Spell_lifecycle#F5	fixed	crates/world-core/src/world.rs:61842 `consume_ranged_ammo` reproduces Spell::TakeAmmo (Spell.cpp:4314-4342) arm for arm: RangedShotDraw::Nothing (wand) no-op, ThrownDurability => durability_point_loss_for_slot(shooter, EQUIPMENT_SLOT_RANGED), ThrownStack => destroy_item(...,1), Ammo => take_item(shooter, ammo_id, 1); called from fire_auto_shot world.rs:61751	STALE LEDGER: the finding's 'unreachable, ranged combat does not exist' premise is dead - the whole auto-repeat loop exists. REGRESSION WARNING: do not collapse the two thrown arms into the ammo arm; that breaks every thrown-weapon bot
spells__Unit_SpellHitResult#F2	open	crates/world-core/src/world.rs:29542-29548 adds only the spell-wide term `if spell.mechanic != 0 { resist_chance += modifier_total(target, MOD_MECHANIC_RESISTANCE (117), spell.mechanic) }`; upstream Unit::MagicSpellHitResult (Unit.cpp:4043-4058) adds a SECOND, independent term - a loop over the three effects taking the MAXIMUM (not the sum) of GetTotalAuraModifierByMiscValue(117, EffectMechanic[i]). spell.effect_mechanic is loaded (spells.rs:311) and used elsewhere (world/spell_math.rs:544-548)	needs crates/world-core/src/world.rs. Surefooted (19290/19294/24283, 27 holders), Concentration Aura (19746) and Focused Casting are effectively inert: mechanic 11 is 64 spell-wide vs 98 effect-only, mechanic 26 is 7 vs 42
```
