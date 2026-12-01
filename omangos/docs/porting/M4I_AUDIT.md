# M4.i audit — spell effects & aura kinds exercised by level-≤12 class abilities

Source query (2026-06-11): the 347 distinct spells a level-≤12 character can know — starting
spells (`playercreateinfo_spell`), class-trainer teachings (trainer type 0, effective level
≤ 12, learn-wrappers resolved), and ≤12 quest reward spells — against `spell_template`'s
effect and aura columns. Counts are occurrences across the three effect slots.

Legend: ✔ implemented before M4.i · ★ implemented in M4.i · ◌ no server action needed (reason
given) · → deferred to the named task with the subsystem that owns it.

**Status 2026-06-11: every ★ row is implemented** (commits `54e7a73..b93b4d1`). One correction
from the data: the seals proc through their *dummy* aura (kind 4) with `procflags`, not kind 42
— the engine ports `Unit::HandleDummyAuraProc`'s per-rank SoR arm alongside the generic
`PROC_TRIGGER_SPELL` walk, and Judgement (20271) consumes the seal's third-effect dummy value
(`spell_judgement` in `Paladin.cpp`).

## Effects (45 kinds)

| id | name | n | status |
|---|---|---|---|
| 6 | APPLY_AURA | 159 | ✔ (kind coverage below) |
| 24 | CREATE_ITEM | 78 | ★ conjured food/water, quest creates |
| 2 | SCHOOL_DAMAGE | 35 | ✔ |
| 60 | PROFICIENCY | 21 | ◌ proficiency lives in the known-spell set; equips are not gated server-side in vanilla |
| 36 | LEARN_SPELL | 21 | ✔ (M4.h) |
| 25 | WEAPON | 14 | ◌ marker effect on proficiency spells |
| 33 | OPEN_LOCK | 13 | → #46 locks/lockpicking |
| 3 | DUMMY | 12 | ★ per-spell as data demands (Life Tap 1454) ; others skip-log |
| 10 | HEAL | 9 | ✔ |
| 39 | LANGUAGE | 8 | ◌ languages ride the skill rows |
| 121 | NORMALIZED_WEAPON_DMG | 5 | ✔ |
| 77 | SCRIPT_EFFECT | 5 | ★ per-spell (Judgement 20271) ; others skip-log |
| 80 | ADD_COMBO_POINTS | 5 | ✔ |
| 58 | WEAPON_DAMAGE | 4 | ✔ |
| 68 | INTERRUPT_CAST | 4 | ★ cancels the target's pending cast |
| 47/118 | TRADE_SKILL/SKILL | 3+3 | ✔ #44 M4.j (118 teaches the tier step; 47 is a no-op in the reference too) |
| 88/87 | SUMMON_TOTEM_SLOT2/1 | 3+1 | → #47 temporary spawns (totems) |
| 17 | WEAPON_DAMAGE_NOSCHOOL | 3 | ✔ |
| 54 | ENCHANT_ITEM_TEMPORARY | 3 | ★ shaman weapon buffs (enchant slot + timer) |
| 38 | DISPEL | 3 | ★ removes auras by positivity |
| 108 | DISPEL_MECHANIC | 3 | ◌-log until mechanics are tagged on auras |
| 64 | TRIGGER_SPELL | 2 | ★ recursive cast |
| 30 | ENERGIZE | 2 | ✔ |
| 31 | WEAPON_PERCENT_DAMAGE | 2 | ✔ |
| 35 | APPLY_AREA_AURA_PARTY | 2 | ★ self-only until groups (#M7) |
| 113 | RESURRECT_NEW | 2 | → #M7 with player-to-player resurrection flow |
| 49 | DETECT | 1 | ◌ client-side minimap mode |
| 67 | HEAL_MAX_HEALTH | 1 | ★ (Lay on Hands 633) |
| 45 | ADD_HONOR | 1 | → #M7 honor |
| 71 | PICKPOCKET | 1 | → #46 |
| 76 | SUMMON_OBJECT_WILD | 1 | → #47 |
| 40 | DUAL_WIELD | 1 | ✔ a player's combat reads spell 674 from its book; a struck creature gains `dual_wields` |
| 78 | ATTACK | 1 | ◌ auto-attack toggle is opcode-driven |
| 37 | SPELL_DEFENSE | 1 | ◌ marker |
| 83 | DUEL | 1 | → #M7 duels |
| 84 | STUCK | 1 | ★ teleports home like a free hearthstone |
| 26/20/23/22 | DEFENSE/DODGE/BLOCK/PARRY | 4×1 | ◌ the combat table reads the known-spell set |
| 96 | CHARGE | 1 | ★ spline rush to the target |
| 116 | SKIN_PLAYER_CORPSE | 1 | → #M7 pvp |
| 63 | THREAT | 1 | ★ flat threat add |
| 5 | TELEPORT_UNITS | — | ✔ |

## Aura kinds (57 kinds on APPLY_AURA slots)

| id | name | n | status |
|---|---|---|---|
| 3 | PERIODIC_DAMAGE | 19 | ✔ |
| 22 | MOD_RESISTANCE | 12 | ✔ |
| 98 | MOD_SKILL_TALENT | 11 | → #50 combat-table fidelity (weapon-skill bonuses enter the hit/glance math) |
| 29 | MOD_STAT | 10 | ✔ |
| 42 | PROC_TRIGGER_SPELL | 9 | ★ on-hit proc engine (chance/charge-gated trigger casts; seals ride their dummy aura — see status note) |
| 99 | MOD_ATTACK_POWER | 7 | ✔ |
| 8 | PERIODIC_HEAL | 6 | ✔ |
| 33 | MOD_DECREASE_SPEED | 6 | ✔ (M4.g stealth) |
| 4 | DUMMY | 6 | ◌-log per spell |
| 12 | MOD_STUN | 5 | ★ stun state (flags, stop, root packet) |
| 13 | MOD_DAMAGE_DONE | 3 | ★ damage math |
| 77 | MECHANIC_IMMUNITY | 3 | ◌-log until mechanics tagged |
| 39 | SCHOOL_IMMUNITY | 3 | ★ damage gate |
| 49 | MOD_DODGE_PERCENT | 3 | ★ combat table |
| 31 | MOD_INCREASE_SPEED | 2 | ★ via the run-speed re-derive |
| 161/88/116 | HP regen variants | 2+2+1 | ★ regen math |
| 36 | MOD_SHAPESHIFT | 2 | ✔ (M4.g) |
| 25 | MOD_PACIFY | 2 | ★ blocks attacks/casts |
| 137 | MOD_TOTAL_STAT_PERCENTAGE | 2 | ★ stat math |
| 138 | MOD_MELEE_HASTE | 2 | ★ swing timer |
| 69 | SCHOOL_ABSORB | 2 | ★ PW:Shield pool |
| 44/45 | TRACK_CREATURES/RESOURCES | 2+1 | ★ tracking fields |
| 16 | MOD_STEALTH | 2 | ✔ (M4.g) |
| 107/108 | ADD_FLAT/PCT_MODIFIER | 2+1 | → #51 talents/spellmods |
| 26 | MOD_ROOT | 2 | ★ root state |
| 9 | MOD_ATTACKSPEED | 2 | ★ swing timer |
| 156 | MOD_REPUTATION_GAIN | 1 | ◌-log |
| 159 | NO_PVP_CREDIT | 1 | ◌ no pvp credit exists |
| 0 | NONE | 1 | ◌ |
| 168 | MOD_DAMAGE_DONE_VERSUS | 1 | ◌-log: creature-type damage bonus |
| 5 | MOD_CONFUSE | 1 | ★ creature targets wander; player targets are rooted (full client confuse → #M7) |
| 7 | MOD_FEAR | 1 | ★ creature targets flee; player targets rooted (as above) |
| 10/103 | MOD_THREAT/TOTAL_THREAT | 1+1 | ★ threat multipliers |
| 14 | MOD_DAMAGE_TAKEN | 1 | ★ damage math |
| 15 | DAMAGE_SHIELD | 1 | ★ thorns-style reflect |
| 17 | MOD_STEALTH_DETECT | 1 | ★ detection strength |
| 23 | PERIODIC_TRIGGER_SPELL | 1 | ★ periodic recursive cast |
| 24 | PERIODIC_ENERGIZE | 1 | ★ |
| 41 | DISPEL_IMMUNITY | 1 | ◌-log |
| 56 | TRANSFORM | 1 | ★ Polymorph display swap + wander |
| 68 | MOD_STALKED | 1 | ◌ minimap marker, client-side |
| 86 | CHANNEL_DEATH_ITEM | 1 | → #49 channeled casts |
| 94 | INTERRUPT_REGEN | 1 | ◌ five-second rule already models it |
| 101 | MOD_RESISTANCE_PCT | 1 | ★ stat math |
| 105 | FEATHER_FALL | 1 | ◌ no fall damage yet |
| 115 | MOD_HEALING | 1 | ★ heal math |
| 117 | MOD_MECHANIC_RESISTANCE | 1 | ◌-log |
| 124/127 | RANGED_AP variants | 1+1 | ★ with ranged attacks |
| 133 | MOD_INCREASE_HEALTH_PERCENT | 1 | ★ stat math |
| 154 | MOD_STEALTH_LEVEL | 1 | ★ stealth strength |
| 155 | MOD_WATER_BREATHING | 1 | ★ ported 2026-08-01 (was "◌ no drowning yet" — that was stale) |

---

## Intentional divergences

Divergences deliberately chosen, with the decision recorded so a later parity pass does not "fix"
them back toward upstream. Anything not listed here is a bug, not a choice — the port is faithful by
default, and reachability arguments do not retire work.

### Environmental damage is absorbed for fire (upstream is not)

**Decision:** 2026-08-01, by the maintainer, on review of the effect-7 port.

**Upstream behaviour, and why it is wrong.** `Spell::EffectEnvironmentalDMG`
(`classic/src/game/Spells/SpellEffects.cpp:226-241`) computes `absorb`/`resist` via
`CalculateDamageAbsorbAndResist`, puts them in `SendSpellNonMeleeDamageLog` — and then hands
`Player::EnvironmentalDamage` the **unreduced** `damage`. `Player::EnvironmentalDamage`
(`Entities/Player.cpp:1016-1027`) in turn runs absorb only for `DAMAGE_LAVA` and `DAMAGE_SLIME`,
never `DAMAGE_FIRE`. The computed absorb is therefore discarded: the client is told damage was
absorbed while the player takes it in full. A fire burn ignores an absorb shield that the combat log
claims soaked it.

**What this port does instead.** `apply_damage` runs the victim's absorb shields for every school,
so a fire burn is absorbed — against the FIRE school, the school of all 8 carriers and the one
upstream computes its discarded absorb against, so a Fire Ward holds — and both the environmental
log and the shield state agree with the health change. The defect itself is filed in
`UPSTREAM_BUGS.md` (A bonfire burn the combat log calls absorbed is taken in full). `environmental_damage` applies the damage first and reports the real absorbed amount
rather than the hard-coded zero it previously sent.

**Cost of the divergence.** Absorb shields are slightly stronger against bonfire and fire-trap
damage than on a reference server: 8 spells carry effect 7, all GO-linked. In exchange the combat
log stops contradicting the damage the player actually takes.

**If you want strict parity instead:** skip the shield pass in `environmental_damage` for
`DAMAGE_FIRE`, and restore a zero absorb on the log. Do not do it silently — remove this entry too.

### AI/combat beat granularity: swings at 50 ms, leash/victim/spell lists at 500 ms

**Decision:** 2026-08-02, on the `ai__CreatureAI_base#F4` dispatch. Recorded because the coarse beat
had been carried as an "accepted server-tick architecture translation" that appeared in no porting
doc — i.e. as an unrecorded divergence rather than a decision.

**Upstream behaviour.** `Unit::Update` runs on every world frame: the core heartbeat is
`WORLD_SLEEP_CONST` = 50 ms (`classic/src/game/World/World.cpp`), and `Map::Update` drives
`MotionMaster`, `UnitAI::UpdateAI(diff)` and `Unit::UpdateMeleeAttackingState` →
`UnitAI::DoMeleeAttackIfReady` from it. Every timer — swing, leash, victim re-selection, the creature
spell lists — is therefore evaluated with the real frame delta, ~50 ms.

**What this port does.** Three cadences, not one (`crates/world-core/src/world.rs`, `run_map`'s
`select!`):

| loop | period | drives |
| --- | --- | --- |
| locomotion | **50 ms** | `MotionMaster`/spline advance, cast completion, travelling-spell landings, **melee swings** (`resolve_melee_swings`) |
| bot beat | 200 ms | the per-map playerbot host |
| world tick | 500 ms | `resolve_combat` (leash/evade, victim validity, flee expiry + assistance rally), `select_threat_targets`, `ai_tick`, creature spell lists, everything else |

Movement was already at upstream frequency. Swings joined it on 2026-08-02: `resolve_melee_swings`
scans the engaged set for a due `next_swing_at`/`next_offhand_at` and runs `try_melee_swing`, the
range/facing/CC/cast/pacify gauntlet, with **none** of the world tick's fight-management side
effects (no `end_attack`, no `evade`, no victim re-selection). Those stay on the 500 ms beat.

**Cost, measured.** The added work is the scan itself — one `Instant` comparison per engaged unit,
ten extra times per 500 ms. Micro-benchmarked over the same container shape (`HashMap<ObjectGuid,
MeleeState>` with `foldhash`, release build, 2026-08-02):

| engaged units | scan | per unit | share of one core at 20 Hz |
| --- | --- | --- | --- |
| 100 | 0.22 µs | 2.2 ns | 0.0004 % |
| 1000 | 3.47 µs | 3.5 ns | 0.007 % |
| 2000 | 6.98 µs | 3.5 ns | 0.014 % |
| 5000 | 15.96 µs | 3.2 ns | 0.032 % |

At the documented scaling ceiling (~2000 units on a single-threaded per-map tick) the scan costs
0.014 % of a core. The swings themselves are not new work — they were already resolved, just late.
They do land slightly *more often* now, because the old beat effectively rounded every swing interval
up to a multiple of 500 ms (a 1.5 s weapon swung every 2.0 s); that correction is the point of the
change, and it moves melee DPS toward the reference rather than away from it.

**Residue — what is still quantised, and why.** Leash-home, victim re-selection and the creature
spell lists remain on the 500 ms beat, so they can still lag a real frame boundary by up to half a
second. Running the whole AI beat at 50 ms would be a 10× increase in per-creature AI work on the
loop that is this project's documented scaling ceiling, and it would invalidate the `tick_metrics`
latency baselines. That is an ADR with a measured budget and probably time-sliced AI, not a patch.
Observable consequence: a creature whose victim strays out of leash range keeps chasing for up to
500 ms longer than upstream, and a 110%/130% threat flip is applied up to 500 ms late. Neither is
visible in a swing timer, which is what a player can actually measure.

**If you want strict parity instead:** drive `resolve_combat`, `select_threat_targets` and `ai_tick`
from `move_interval` as well, and re-baseline `tick_metrics`. Do not do it silently — remove this
entry too.

### Solo money loot still sends `SMSG_LOOT_MONEY_NOTIFY` (upstream stopped)

**Decision:** 2026-10-19, by the maintainer, on review of the deep parity check
(`reports/parity/DEEP_W0_upstream_delta.md`, upstream `3a78d7181`).

**Upstream behaviour.** `3a78d7181` ("Add clarifying comment") removed the notify from the solo
branch of `Loot::SendGold` (`classic/src/game/Loot/LootMgr.cpp:2280-2283`) and left the comment
"Known deviation from WoW Classic Era: do not send SMSG_LOOT_MONEY_NOTIFY for solo money loot". The
group-split branch still sends it.

**What this port does instead.** It keeps sending the notify on both branches
(`crates/world-core/src/world/loot_state.rs` `take_loot_money` → `credit_loot_money(.., notify:
true)`), which matches Classic Era by upstream's own account. `solo_loot_money_sends_money_notify`
pins this behaviour.
