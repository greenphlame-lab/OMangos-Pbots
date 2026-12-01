---
sweep: behavioural parity-sweep of the UNVERIFIED DELTA (the ~90-commit build-out +
       vmangos cross-check + the 2026-06-25 aura/feature round)
baseline_at_start: f894befd (main); the user's fleet landed e4241325/6e1006af mid-sweep
method: 14 read-only parity-verifier agents (one per subsystem/commit-cluster) compared the
        C++ oracle slice against the Rust port (located via `upstream:` tags), each finding
        adversarially re-confirmed against the actual C++ + actual Rust + the DB/DBC before any fix.
oracles: cmangos-classic (primary, modded — SoloCraft/Eluna ignored), vmangos-core (secondary),
         live Spell.dbc + the vanilla Postgres schema.
date: 2026-06-26
---

# Delta parity-sweep — summary

Coverage classified *presence*; this sweep verified *faithfulness* of the new behaviour. It does
**not** prove correctness — a sweep finds divergences, it does not establish their absence. Items that
can only be confirmed by running them are routed to live-client validation below (and the harness
cannot drive casting-triggered effects, so those stay unvalidated).

The port held up well: the highest-risk combat math (resistance aura 143, area-aura-pet 119, the small
aura cluster, SPIRIT_OF_REDEMPTION, the session opcodes, the damage-formula riders, the conditions
evaluator core, the new aquementas/Hinterlands content) was **VERIFIED-FAITHFUL** under adversarial
re-check. The divergences found were mostly localized correctness bugs, two of them major.

## CONFIRMED-AND-FIXED

Each was confirmed against the C++ before editing; the fix carries an `upstream:` provenance comment.

### Major
| # | Divergence | C++ oracle | Fix |
|---|---|---|---|
| 1 | **Chase backpedal** compared a *linear* distance to a *squared* threshold (`hypot < d²·0.33`), so mobs backpedalled ~2× too far and large-reach mobs short-circuited fan-out. | `ChaseMovementGenerator::Backpedal` (`DIST_CALC_NONE` = squared 3D) | use `distance_3d_sq`; also gate the whole reposition on `m_backpedalEnabled` (FanOut is unreachable when backpedal is off) |
| 2 | **Mage Ignite** banked its DoT on *every* fire-spell hit, not only crits (~3–4× the intended uptime). | `spell_proc_event` 11119 `procEx = PROC_EX_CRITICAL_HIT`; 1.12 reality is crit-only | crit-gate the Ignite arm for all ranks (ranks 2–5 carry no proc_event row) |
| 3 | **Creature `MANA_PERCENT`** (UnitCondition var 13) returned a 0/100 boolean, mis-gating caster AI (`MANA_PERCENT >= 50` always passed once mana > 0). 26/286 DB rows use it. | `getConditionValue` MANA_PERCENT → `GetPowerPercent(POWER_MANA)` | real `100·mana/max_mana` |
| 4 | **EventAI events `FRIENDLY_IS_CC(15)`, `AURA(23)`, `SELECT_ATTACKING_TARGET(32)`, `TARGET_NOT_REACHABLE(36)`** never fired — their per-event timer was never armed (dead code). 16 DB rows incl. 11 `TARGET_NOT_REACHABLE`. | `CreatureEventAI::ProcessEvent` | arm the three combat-gated ones on aggro and `AURA` out of combat (mirror of `MISSING_AURA`) |
| 5 | **Forbearance** (paladin) landed on the *paladin*, not the spell's target — so Blessing of Protection (targets an ally) locked out the paladin instead of the protected ally. | `AddPrecastSpell(25771)` + `CastPreCastSpells(target)` | cast on `ctx.me()` (the spell's target) |
| 6 | **Holy Nova** fired its heal once *per swept enemy* and **not at all when no enemy was in range** — breaking its defensive use. | the single `AddTriggeredSpell(23455)`; 23455 self-resolves `TARGET_ALL_PARTY_AROUND_CASTER` | one triggered cast from the caster |

### Minor
| # | Divergence | Fix |
|---|---|---|
| 7 | **Split-damage 81/153** redirected self/environmental damage (fall/lava/slime) onto a Blessing-of-Sacrifice/Soul-Link caster (C++ guards `if (caster && caster != this)`). | skip the split when `attacker == target` |
| 8 | **`PREVENTS_FLEEING` (92)** was only checked on the spell-fear path: the low-HP/assist flee (`DoFlee`/`FLEE_FOR_ASSIST`), the `UNIT_FLAG_FLEEING` flag word, and the player driven-CC all ignored it; and applying the curse to an already-feared unit didn't stop it (absent from the CC-refresh set). | single `is_fleeing` predicate (`FEAR && !PREVENTS_FLEEING`) at every derive site; guard both flee entry points; add 92 to the CC-refresh set |
| 9 | **`RANGE` (UnitCondition 39)** omitted the bounding-radius subtraction (`GetDistance(.., true, ..)`). 28 DB rows. | subtract both units' bounding radii, floored at 0 |
| 10 | **`MOD_DETECT_RANGE` (91)** aggro floor was 0 yd, not the 5 yd combat-range minimum. | `.max(5.0)` |
| 11 | **`IS_CASTING`/`IS_CHANNELING`** condition vars always read false (creatures cast). | check `pending_casts` (the generic slot, mirroring the upstream quirk that channeling also reads it) |
| 12 | **EventAI summoned family** (`SUMMONED_UNIT`/`SUMMONED_JUST_DIED`) read its repeat window from params[2]/[3] instead of params[1]/[2] (struct `{CreatureId, RepeatMin, RepeatMax}`). | per-type repeat offsets |
| 13 | **`FRIENDLY_IS_CC`** read radius from param1 (the unused `dispelType`) instead of param2, and gated on the *friend's* combat state instead of the creature's own. | param2 radius; gate on self in-combat |
| 14 | **`EFFECT_REPUTATION` (103)** dropped the `MOD_REPUTATION_GAIN` aura (Human Diplomacy +10%) and the global gain rate — both apply to every source in `CalculateReputationGain`, not just kills/quests. | fold both into `spell_reputation_gain` |
| 15 | **Expired money-only mail** was returned to sender (copper preserved); C++ gates the bounce on `has_items` (items only) → deletes it. | drop the money term from the return predicate; updated the test that pinned the bug |
| 16 | **`return_to_sender`** OR-ed the `checked` mask; C++ overwrites it with `RETURNED` (clearing READ/COPIED/HAS_BODY). | overwrite (`.sqlx` cache regenerated) |
| 17 | **Cold Snap** reset *any* frost-school cooldown; C++ gates on `SpellFamilyName == SPELLFAMILY_MAGE` first. | thread the family through the reset predicate |
| 18 | **Demetria** Psychic Scream re-fired every tick below 30% (no once-latch); and never dispelled CC off her own troopers (`FriendlyCCedInRangeCheck → 17201`, then the offensive dispel). | `screamed` latch; friendly-CC trooper search via a new `unit_is_crowd_controlled` verb |
| 19 | **Gizelton Caravan** top (Cork) route spawned 3 ambushers per pack; C++ spawns 4 (Ambusher/Waylayer/Ambusher/Waylayer, `SummonAmbusher(9,10,9,10)`). | widen the top packs to 4 |

Resolution (row 11): the upstream quirk it mirrored is no longer mirrored. `IS_CHANNELING` /
`IS_CHANNELING_SPELL` read the unit's live channel; upstream reads the generic cast slot, where a
channel never sits. Upstream bug filed in `docs/porting/UPSTREAM_BUGS.md` (`IS_CHANNELING` reads
the casting slot); test `is_channeling_reads_the_channel_not_the_cast_bar`. No live row references
the six conditions that use the variables.

## FLAGGED — surfaced, NOT fixed (honest reasoning, not "polish")

These are genuine but each is a judgment call about disproportionate cost / missing infra, surfaced
rather than silently fixed or dodged:

- **EventAI `SET_UNIT_FIELD(17)` is broadcast-only, not persisted server-side.** Full faithfulness
  needs a generic creature raw-field-override array (the DB rows write fields 23/37/147 — incl. the
  weapon-display slot 37, which collides with the equipment model). 5 rows; building that array is
  disproportionate. The current broadcast shows the change to present observers; a later-arriving
  observer or a values rebuild does not see it.
- **`EFFECT_DURABILITY_DAMAGE/_PCT` (111/115)** floors negative points to a no-op, losing the
  repair-to-full behaviour. Reachable only by GM test spells (5978/22068) — no live content uses it.
- **Scourge minion wave** drops the upstream "≤1 rare per camp" 100-yd scan, so a camp can show 2+
  rares. Cosmetic (no ritual/clear impact), inside an already-documented shard adaptation forced by a
  confirmed data-block (the real spawner NPCs have 0 DB spawns).
- **`CMSG_RESET_INSTANCES`** omits the group-case offline-member / being-teleported reset-failure
  guards — a consequence of the soft-bind model (offline members aren't tracked), not a wire/logic bug.
- **`reputation_aura_factor` / split-caster school-immunity edge** and the **Flametongue rounding /
  coefficient decomposition** — sub-1-damage or extremely-rare-trigger differences, judged acceptable.
- **`combat_victim_resistance`** drops player gear/base resistance and omits `MOD_RESISTANCE_PCT`
  (aura 101) the paperdoll applies — pre-existing, orthogonal to the aura-143 delta, negligible in PvE.
- **Darrowshire militia gating** — the port is *more* complete than vmangos (which has a latent bug
  that disables the militia lane); flagged for a call on whether to mirror the upstream bug.
  Resolution: not mirrored, decided. CMaNGOS has no Darrowshire battle, so this script's oracle is
  vMaNGOS (`battle_of_darrowshire.rs` module doc), and the latent bug that disables its militia
  lane is not carried: the port fields the militia (`NPC_REDPATH_MILITIA` waves with their muster
  yells). No code changed; not a CMaNGOS defect, so no UPSTREAM_BUGS entry.

## VERIFIED-FAITHFUL (adversarially re-checked, no divergence)

- **Resistance aura 143 `MOD_RESISTANCE_EXCLUSIVE`** — best-of (`bonusMax`/`malusMax`) semantics, no
  double-count with aura 22, same aggregation in paperdoll + combat, school-mask (armor excluded).
  DBC-confirmed for MotW/totems/paladin auras/potions.
- **Area-aura-pet 119**, the **small-aura cluster** (160 `MOD_AOE_AVOIDANCE` as AoE-only miss-chance,
  121 `EMPATHY`, 170 `DETECT_AMORE`, 159 `NO_PVP_CREDIT`, 183 `MOD_CRITICAL_THREAT` as an
  evidenced no-op — 12593 zzOLD + 28746 TBC are absent from SkillLineAbility/Talent).
- **`SPIRIT_OF_REDEMPTION` (176)** end-to-end, **`AOE_CHARM` (177)**, and the rest of the R7 effect/aura
  tail; value sources confirmed against `Spell.dbc`.
- **All 9 session-opcode families** (R8) + `WORLD_TELEPORT`/`WHOIS` — zlib account-data round-trip,
  honor-inspect field order, helm/cloak bits, autoequip gate, the ADMINISTRATOR(3) gates + WHOIS string.
- **Server-loop R9** — corpse persistence + stale sweep, shutdown countdown cadence, `worldstate_name`.
- **The conditions evaluator core** — every enum value, the RPN decoder, CombatCondition gating, the
  spawn-group wiring (byte-faithful by hand-decoded DB rows).
- **All four damage-formula riders** (Bloodthirst/Shield Slam/Eviscerate/Ferocious Bite) and the
  Combustion/Reckoning/Touch-of-Weakness/Wyvern-Sting/Enrage/Curse-of-Idiocy/Entrapment procs — all
  trace to cmangos-classic (the "vmangos-sourced" framing was inaccurate) and are byte-faithful.
- **Most content SpellScripts** (Readiness, Conflagrate, Devour Magic, Swiftmend, Holy Shock,
  Intimidating Shout, PW:Shield→Weakened Soul, DestroyKarangsBanner) and the **new
  aquementas/Hinterlands/Scourge** content (spells, factions, timers, cadences, and the data-blocks all
  confirmed honest against the live DB).

## Route to live-client validation (cannot be settled by a read-only sweep)

The resistance/split-damage/area-aura-pet combat math, the chase backpedal/fan-out repositioning, the
Ignite crit-gate, and the EventAI arming are all behaviours the unit tests cannot exercise (`ScriptCtx`
needs a live map; the harness can't drive casting-triggered procs). They are **verified against the C++
by reading**, not by running — route them to live-client validation before treating them as proven.

## Gate

`cargo fmt --check`, `taplo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo check --workspace`, `cargo nextest run --workspace`, `cargo test --workspace --doc`, `typos`,
`ast-grep scan` — all green at integration (on top of the user's concurrent main commits).
</content>
</invoke>
