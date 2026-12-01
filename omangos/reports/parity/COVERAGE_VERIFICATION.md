---
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
generated: 2026-06-24
method: adversarial refutation — one skeptic agent per finding, prompted to DISPROVE
        the "unported" claim by locating the Rust impl. Survivors = confirmed gaps.
fleet: Workflow coverage-verify (wf_0b65c4b3-844), 27 agents, ~1.46M tokens.
source_claims: COVERAGE_GRANULAR.md
---

# Verification pass — verdicts

**26 of 27 confirmed gaps (all high-confidence). 1 REFUTED.** The granular sweep holds up:
every load-bearing gap claim survived an agent actively trying to find its Rust implementation.

## ✗ REFUTED (1) — correct the finding
| Finding | Verdict | Why |
|---|---|---|
| `classscripts-infra-oncheckcast` ("no OnCheckCast mechanism exists at all") | **REFUTED (high)** | `SpellScript::check_cast` exists at `scripts.rs:164-181` (tagged `upstream: SpellScript::OnCheckCast`, returns `CastDenied` → wire failure) and **is dispatched** in the cast pipeline at `world.rs:30214-30230`. The B4 agent over-generalized. **Correction:** `check_cast`/`check_target`/`on_effect` DO exist. The class-scripts blocker is narrower — the missing hook types are **`OnCast`/`OnHit`, `OnCheckProc`, and the calculate family (`OnCritChanceCalculate`/`OnAuraValueCalculate`/`OnPeriodicCalculateAmount`/`OnDamageCalculate`)**. The ~40 spell ports remain genuinely absent (Execute + Shatter both separately confirmed below). |

## ✓ CONFIRMED gaps (26, all high-confidence)
Each verifier searched symbol name + snake_case + numeric id + behaviour verb and read the Rust
dispatch before confirming. Evidence is the Rust site that *should* hold the impl but doesn't.

| Finding | Rust evidence of absence |
|---|---|
| `classscripts-execute` (Warrior Execute) | ids 5308/20647 only in playerbot data; no rage-scaled dmg / rage-zero; Warrior.cpp unported |
| `classscripts-shatter` (Mage Shatter crit-vs-frozen) | AURA_STATE_FROZEN written (`world.rs:59709`) but **never consumed** in crit path (`world.rs:63808-63916`); no Shatter ids/misc-values/hook |
| `eventai-event-types` (22/24/28/33) | `ai.rs:22-55` event module lacks the constants; dispatch `_ => (false,None)` at `world.rs:45509` |
| `eventai-action-types` (21/24/36/37) | `run_ai_actions` `other =>` fallthrough `world.rs:46328`; no `ai::action` constant for them |
| `effect-selfres` (94 SELF_RESURRECT) | effect match has no arm; `try_resurrect_offer` handles only 18/113 |
| `effect-manaburn` (8/62 POWER_DRAIN/BURN) | absent from `world.rs:30537` match + `spells.rs:1716`; catch-all only |
| `effect-extraattacks` (19 ADD_EXTRA_ATTACKS) | effect 19 → unhandled; melee swing has no `m_extraAttacks` re-swing loop |
| `effect-summondemon` (112) | no arm; `EffectSummonDemon` unported (infernal/doomguard hits are content scripts) |
| `effect-totemicrecall` (110) | no arm; `EffectDestroyAllTotems` unported |
| `effect-disenchant` (99) | no arm (PICKPOCKET/OPEN_LOCK/SKINNING present, 99 absent) |
| `aura-periodic-cluster` (20/21/89/162) | `parse_aura_effects` periodic match builds 3/8/24/64/53/62/23/84/85 only; 20/21/89/162 → inert modifier `_ =>` arm; tick has no arm either |
| `aura-disarm` (67) | no `MOD_DISARM`/`UNIT_FLAG_DISARMED` anywhere |
| `aura-scale` (61) | unhandled kind 61 stored generically; no `OBJECT_FIELD_SCALE_X` consumer |
| `dynobject-aoe` (persistent area-aura tick) | `tick_spell_channels` only expires; `has_persistent_area_aura` sets a client cast-flag only; no per-tick radius re-collection; DynObject GUID variant exists with no entity/updater |
| `farsight` | no farsight/PLAYER_FARSIGHT/CMSG_FAR_SIGHT/viewpoint; only a disambiguation comment |
| `invis-detect` | only stealth modeled; `stealth_visibility_distance` doc says "detection auras pending" |
| `guardai` | `content/base/guard.rs` ports yells/zone-attack only, no MoveInLineOfSight defense; `acquire_targets` is hostile-vs-player only |
| `checkforhelp` | `check_for_help_radius`/`_aggro_delay` **dead config** (`config.rs:818-837`); no friend-in-combat assist |
| `objectmgr-immunities` | `creature_immunities` schema-only, never loaded |
| `objectmgr-condspawn` | `creature_conditional_spawn` schema-only; the one `entry_alliance` hit is the friend-list block |
| `objectmgr-spawntemplate` | `creature_spawn_data_template` zero hits outside the report |
| `server-pingflood` | both CMSG_PING handlers just echo PONG; no `m_overSpeedPings` counter/kick |
| `server-offlineleader` | `offline_leader_delay` **dead config** (`config.rs:1116`); `choose_leader` fires only on `remove_member` |
| `map-wide-yell` | all of monster_text/script_text/EventAI-sound/DBScript-PLAY_SOUND use `players_near_pos`; BG-only all-sends aren't a general primitive |
| `unitcondition` | 3 C++ evaluators have no Rust port; spell_list stores ids, gates **fail closed** (`world.rs:45672`) |
| `worldscripts` | every areatrigger/item/spell `world/` script id → zero hits in content |

## Net
The granular sweep's accuracy held: **96% of sampled claims confirmed.** The single false alarm
was an over-broad infra claim, not a wrong gap — the spell ports it concerns are still confirmed
absent. Confidence in `COVERAGE_GRANULAR.md` is high; proceed with the doc edits (with the
`check_cast`-exists correction folded in).
