---
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
cpp_root: ../mangos-classic/src (verified @ 2137d99)
started: 2026-06-24
scope: SYMBOL-level coverage of the partial ledger rows — find C++ symbols that
       are NEITHER provenance-tagged in Rust, NOR covered by a /parity-sweep
       report, NOR named as a deferral. Classification, not behaviour.
method: per C++ file, enumerate public/behavioural symbols; for each, search the
        Rust tree (`upstream:` tags + ported fn names) and the sweep reports
        (reports/parity/*.md). Bucket: ACCOUNTED | GAP. Report only GAPs, sized,
        with a disposition (port / defer / idiom-replaced / trivial).
relationship: COVERAGE.md = file/dir-level classification (done, near-empty gap
              set). THIS file = the symbol-level drill the prior run skipped.
              /parity-sweep = behavioural faithfulness of what IS ported.
---

# Granular coverage — symbol-level gap log

This file accumulates across sessions. Each batch appends a section. A "GAP" is a
behaviourally-meaningful C++ symbol with no Rust counterpart and no sweep/deferral
record — i.e. genuinely untracked. Trivial accessors, operator overloads, and
idiom-replaced infra are noted as such, not counted as gaps.

Progress + batch plan: `COVERAGE_PROGRESS.md`.

# ★ HEADLINE — full sweep complete (B1–B9, 2026-06-24)

All 9 batches run. ~700 behavioural C++ symbols examined across the whole `src/` tree. The port is
**far more complete than the gap count suggests** — instances/raids ~100%, the spell cast pipeline,
combat math, threat, movement, channels, trade, quests, loot, groups, guilds, and all peripheral
subsystems are clean or only-already-tracked. The genuinely-untracked surface, ranked by impact:

1. **★ Spell class-scripts layer (B4)** — ~40 per-class scripted spells unported (Warrior Execute,
   Mage Shatter, Curse of Agony ramp, Rockbiter, Vanish, Judgement intermediates, Blessing of Light…)
   blocked by missing `OnCheckCast`/`OnCheckProc`/`On*Calculate` script hooks. **Zero of 179 sweep
   reports touch it.** Needs a ledger row + a hook-infrastructure design slice. *Verify Execute/Shatter
   have no alternate path first.*
2. **★ EventAI data-driven runtime (B5)** — 27/43 event + 34/65 action types unimplemented;
   **DB-confirmed ~485 event-rows + ~150 action-slots in live content reference them** (RECEIVE_EMOTE,
   TARGET_AURA/MISSING_AURA, FACING_TARGET, TIMER_GENERIC casters; COMBAT_MOVEMENT, UPDATE_TEMPLATE,
   DIE, EVADE, QUEST_EVENT credit). Contradicts the "EventAI code-complete" ledger claim. Many actions
   already have a World method dbscript-side → wiring, not new engine work.
3. **~15 unimplemented spell effects (B3)** — player-facing: Self-Resurrect (Soulstone/Reincarnation),
   Mana Burn/Drain, Add-Extra-Attacks (Windfury/HoJ), Summon Demon, Totemic Recall, Disenchant.
4. **~17 unimplemented aura types (B4)** — periodic cluster 20/21/89/162 (recognized for stacking but
   never tick), MOD_DISARM(67), MOD_SCALE(61), Spirit of Redemption(176), AoE Charm(177).
5. **Visibility/farsight/invisibility cluster (B2+B3+B4)** — Camera farsight subsystem (aura 76 /
   effect 72 / CMSG_FAR_SIGHT), general invisibility detection, per-object AOI distance, CreatureSettings
   static-flag translation, stealth-detection-strength terms.
6. **Creature-assist / guard AI (B5+B6)** — ~~GuardAI (guards don't defend players)~~ (**resolved**,
   R3 `7caebb37` → `World::guard_assist`), CheckForHelp (creatures don't assist attacked neighbors),
   ~~AssistanceMovementGenerator family-rally~~ (**resolved**, R3).
7. **ObjectMgr content tables (B7)** — `creature_immunities`, `creature_conditional_spawn`,
   `creature_spawn_data_template`, `creature_cooldowns` loaded in C++, never read in Rust.
8. **Server-loop gaps (B7)** — ping flood guard, timed shutdown countdown, offline-leader handoff,
   uptime write, expired-mail return, player-corpse sweep.
9. **`world/` utility scripts (B5)** — spell_scripts/item_scripts/areatrigger_scripts/EK-continent
   (Kalimdor twin IS ported), partial go_scripts/npcs_special.
10. **Map-wide yell/sound (B6)** — raid-boss yells don't reach distant raiders.

**Cross-cutting:** dead config knobs (see end of file) = a cheap enumerator of un-wired features.
**Methodology note:** the reference checkout is a *modded* CMaNGOS (Eluna + **SoloCraft**) — diff against
a clean checkout for upstream-sync; add SoloCraft to MAPPING Do-NOT-port.

**Ledger drift found (things to FIX in the docs):** "EventAI code-complete" (item 2 above), OutdoorPvP
honor-CP "only remaining gap" is now closed (B9), `ai__ScriptMgr_dbscripts` "24+ commands" is now 52/56
(B5), `handlers__ItemHandler` F6 mostly stale (B2). Full per-batch detail below.

<!-- BATCH SECTIONS APPENDED BELOW -->

# B1 — Entities core (2026-06-24)

Files: Player, Unit, Creature, Pet, Totem, TemporarySpawn, GameObject, DynamicObject,
Corpse, Object, StatSystem, Relations. ~310 behavioural symbols examined; the vast
majority ACCOUNTED (dense `upstream:` tags + ~60 sweep reports cover the cores). **19
real gaps** surfaced — none catastrophic, but several are untracked 1.12 mechanics that
no sweep names. Ranked by impact.

### High impact
| # | C++ symbol | Area | What's missing | Disposition |
|---|---|---|---|---|
| 1 | `DynamicObject::Update` / `Create` / `OnPersistentAreaAuraCheckTarget` (+ `SPELL_EFFECT_PERSISTENT_AREA_AURA`) | DynamicObject | The server-side dynobject that **re-applies a periodic effect each tick to every unit in radius** is absent. `SpellChannel` has no periodic-tick field; `tick_spell_channels` only expires. Channeled ground AoEs (Blizzard, Rain of Fire, Hurricane, Volley, Flare, persistent trap dmg) deal **no periodic damage**. | **PORT (large).** Verify live first (Blizzard on a stationary target), then add a per-tick radius re-collection to the channel/dynobject path. Related: gap #18 (DO reaction filter). |
| 6 | `Unit::DoExtraAttacks` + `m_extraAttacks` + effect 70 `ADD_EXTRA_ATTACKS` | Unit | No extra-attack counter, no effect-70 handler, no replay. **Windfury Totem, Hand of Justice, Sword Specialization** produce no bonus swing. Ledger over-claim: `combat__Unit_AttackerStateUpdate` lists `DoExtraAttacks` "mapped" but only fixed swing *timing*. | **PORT (small-med).** Effect-70 → counter drained by `resolve_combat` via the white-swing path. |

### Medium impact
| # | C++ symbol | Area | What's missing | Disposition |
|---|---|---|---|---|
| 12 | `GAMEOBJECT_TYPE_FISHINGHOLE` (25) + `LookupFishingHoleAround` | GameObject | Rust rolls **area/zone** fishing loot only; no fishing-hole pool GO, no `fishinghole.lootId`, no limited-opens depletion. | **PORT (med).** |
| 16 | `CanAttackSpell` / `CanAssistSpell` (+ GO/DO overloads) | Relations | Beneficial/AOE spell targeting routes through a bare `is_friendly` faction test, not the AOE friendly-fire + `SPELL_ATTR_EX` restriction logic. (`relations` sweep F4 bounds this by design but the AOE branch is unported.) | **PORT (med)** — friendly-fire correctness. |
| 1b | `ConvertItem` (effect 34 `SUMMON_CHANGE_ITEM`) | Player | Effect 34 has no real handler (the lone `34 =>` arm is a dbscript cmd). "Transform item" spells (e.g. Wand of Eternal Light) no-op. | **PORT (small).** |

### Low impact / small
| # | C++ symbol | Area | What's missing | Disposition |
|---|---|---|---|---|
| 2 | `ModifySkillBonus` (aura 30 `MOD_SKILL`) | Player | No aura-30 arm; skill-buff items/auras inert. | PORT (small) |
| 3 | `DestroyZoneLimitedItem` | Player | Zone-limited items not destroyed on zone change. | PORT (small) |
| 4 | `RemovedInsignia` + 14 `Corpse::GetRankSnapshot` | Player/Corpse | BG/PvP "Strip the Insignia" corpse→lootable-insignia path absent (honor subsystem exists, corpse link doesn't). | PORT (small) |
| 5 | `TeleportToBGEntryPoint` / `BGData m_bgEntryPoint` | Player | BG leave teleports to **home-bind**, not the saved queue position. | DEFER/PORT (simplification) |
| 7 | `SetNoWoundedSlowdown` / `IsSlowedInCombat` | Creature | No in-combat creature movement-speed reduction (+ opt-out flag). | PORT (small) |
| 8 | `SetCombatOnlyStealth` | Creature | Stealth-only-while-in-combat flag unmodeled (distinct from the modeled combat-only *root*). | PORT (small) |
| 9 | `SetNoWeaponSkillGain` | Creature | Per-creature weapon-skill-gain suppression (training dummies grant skill-ups they shouldn't). | PORT (small) |
| 10 | `SetLinkedToOwnerAura` / `CheckAuraOnOwner` / `RemoveAuraFromOwner` | TemporarySpawn | Owner-aura-linked summon lifetime (summon despawns with owner aura, and vice-versa) absent. | PORT (small) |
| 13 | `Corpse::DeleteBonesFromWorld` + `CORPSE_BONES` | Corpse | On res, corpse should convert to decaying **bones**; Rust removes it outright. `bones_world`/`bones_battleground` config exists but is never consumed. | PORT (small) |
| 15 | `IsFogOfWarVisibleStealth/Health/Stats` | Relations | FoW health-bar/stat-panel/stealth gating; `fog_of_war_stealth` config is **dead code**. | PORT (small) or mark config inert |
| 17 | `GameObject::GetReactionTo`/`IsEnemy`/`IsFriend` | Relations | GO-as-attacker reaction predicate (trap targeting) absent. | PORT (small) |
| 18 | `DynamicObject::GetReactionTo`/`CanAttackSpell` | Relations | DO reaction friend/enemy precedence for per-tick AoE target filter (ties to #1). | PORT with #1 |
| 19 | `CanInteractNow` | Relations | Unified "interact right now" gate; handlers use ad-hoc per-site checks. | LOW (idiom-ish) |

**Idiom-replaced / correct deferrals confirmed (NOT gaps):** `_Load*/_Save*` family → sqlx + persist queue; UpdateField/ByteBuffer packing → raw lane + wow_world_messages; Diminishing Returns → TBC-only, inert in classic (`AURA_STACKING_SWEEP` documents); SwapSpec/dual-spec + `_LoadForgottenSkills` → CMaNGOS extensions, not base parity; cooldown/GCD/lockout, `CalculateSpellEffectValue`, MonsterSay/Yell, capture-point tick, summoning-ritual unique-users — all ported. Pet spell-learn/autocast/persist holes are **already** sweep findings (`entities__Pet` F4/F5/F6), built in the unmerged `m7-pets` worktree — not new.

# B2 — Entities handlers + Item (2026-06-24)

Files: Item/Bag/ItemHandler/ItemEnchantmentMgr; CharacterHandler/MiscHandler/QueryHandler;
NPCHandler/PetHandler/SkillHandler/GossipDef; Transports/Taxi/Camera/ObjectVisibility/
PetitionsHandler/CreatureSettings/UpdateFields. Item & NPC/Pet/Skill/Gossip are essentially
clean. The real surface is **unhandled opcodes** (which warn, not silently pass — policy-OK)
and a coherent **visibility/farsight/invisibility** cluster.

### Coherent untracked cluster: visibility / farsight / invisibility detection
| # | C++ symbol | What's missing | Disposition |
|---|---|---|---|
| 20 | `Camera::SetView/ResetView/ViewPoint` + `PLAYER_FARSIGHT` + aura 76 `FAR_SIGHT` / aura 6 `BIND_SIGHT` + `CMSG_FAR_SIGHT` | Whole **farsight subsystem** absent — redirect a player's view/visibility origin to another unit/GO (Eye of Kilrogg, Far Sight, Eyes of the Beast). No `PLAYER_FARSIGHT` write, auras only commented, `CMSG_FAR_SIGHT` unhandled. Visibility always computed from the player's own position. | PORT (subsystem; low classic count but genuinely absent) |
| 21 | `VisibilityData::CanDetectInvisibilityOf` + invisibility mask/value (drunk type 6, trap type 3, spell invis) | General (non-stealth) **invisibility detection** unmodeled — only `MOD_STEALTH` is. Drunk/trap/spell invis not gated. | PORT (med) |
| 22 | `VisibilityData::SetVisibilityDistanceOverride` (`LARGE/GIGANTIC/INFINITE_AOI`) | No **per-object visibility-distance override**; distance is map-wide only. Large bosses/objects not visible at extended range. | PORT (small) |
| 23 | `CreatureSettings::ResetStaticFlags` (staticflags1-4 → runtime) | Only `staticflags1 & 0x2` (no-XP) is read. The full translation is absent: `UNINTERACTIBLE`, `IMMUNE_TO_PC/NPC`, `UNKILLABLE`, `NO_MELEE_FLEE`, `SESSILE`, AOI overrides; staticflags2-4 not parsed at all. (Those unit-flags ARE honoured when set directly by DB/scripts — just not derived from static flags at load.) | PORT (med) |
| 24 | Stealth formula: detector `GetStealthDetectionStrength` term + player-observer cap + `alert` widening | `stealth_visibility_distance` omits the detector's detection-strength aura bonus, the `MAX_PLAYER_STEALTH_DETECT_RANGE` cap, and alert-peek widening. (Func comment already flags "detection auras pending".) | PORT (small) — pairs with #21 |

### Unhandled opcodes (warn at `server.rs` fall-through — not silently dropped)
| # | Opcode / handler | What's missing | Disposition |
|---|---|---|---|
| 25 | `CMSG_UPDATE_ACCOUNT_DATA` / `CMSG_REQUEST_ACCOUNT_DATA` (`HandleUpdateAccountData`/`HandleRequestAccountData`) | **Account-data persistence** (UI layouts, macros, server-side addon blobs) — zlib compress/decompress + storage. Whole pair missing. | PORT (med; meaty, needs storage) |
| 26 | `MSG_INSPECT_HONOR_STATS` (`HandleInspectHonorStatsOpcode`) | Honor inspect reply — all source data exists in `honor.rs`; only the wire reply is missing. | PORT (small — cheapest high-value) |
| 27 | `CMSG_SET_ACTIONBAR_TOGGLES` | `PLAYER_FIELD_BYTES` byte-2 multi-actionbar state; lost on relog. | PORT (trivial) |
| 28 | `CMSG_TOGGLE_HELM` / `CMSG_TOGGLE_CLOAK` | Cosmetic `PLAYER_FLAGS_HIDE_HELM/CLOAK` toggles (flag consts already exist). | PORT (trivial) — noted in `handlers__SkillHandler` |
| 29 | `CMSG_BUG` (`HandleBugOpcode`) | In-game `/bug` reports dropped; needs `bugreport` table. | PORT (minor) |
| 30 | `CMSG_RESET_INSTANCES` | Manual "reset all instances" not wired to the (existing) instancing subsystem. | PORT (small) |
| 31 | `CMSG_WORLD_TELEPORT` / `CMSG_WHOIS` | Admin/GM console opcodes (`.tele` commands exist via a different path; account-lookup whois absent). | DEFER/PORT (admin) |
| 32 | `CMSG_AUTOEQUIP_ITEM_SLOT` | Drag-to-specific-equip-slot no-ops (generic auto-equip works). Already `handlers__ItemHandler` F6. | PORT (minor) |
| — | `CMSG_SET_TARGET_OBSOLETE` | Obsolete in 1.12 (client uses SET_SELECTION); only rep-visibility side-effect is live. | LOW |

**Confirmed clean / idiom-replaced (NOT gaps):** Item/Bag/ItemEnchantmentMgr fully ported; `handlers__ItemHandler` F6 is **stale** — SET_AMMO/READ_ITEM/ITEM_NAME_QUERY/WRAP_ITEM/OPEN_ITEM are all dispatched now (only AUTOEQUIP_ITEM_SLOT remains). NPC/Pet/Skill/Gossip: 0 gaps (stable cluster, gossip menu = data-driven `npc.rs` idiom; `SendPetNameInvalid` = tracked `CheckPetName` deferral; `HandleStableRevivePet` = TBC opcode, empty in classic). `HandlePlayerLogoutOpcode` empty in C++ (non-gap). Transports/Taxi/Petition/Linking confirmed via existing sweeps.

# B3 — Spells I: pipeline + effect handlers (2026-06-24)

**Spell.cpp cast pipeline: 0 new gaps.** Every behavioural pipeline method (prepare/cast/
finish, CheckCast/CheckCasterAuras/CheckRange/CheckPower/CheckItems, TakePower/Reagents/
CastItem, HandleThreatSpells, Delayed/DelayedChannel, all Send* packets, CheckPetCast/
CanAutoCast) maps to a Rust counterpart. The only un-implemented Spell.cpp symbols are in the
**targeting** subsystem (magnet/Grounding-Totem `SelectMagnetTarget`, `EffectChainTarget`
multi-bounce, cone fill, `FillFromTargetFlags`) — **already tracked as Deferred** in
`spells__Spell_targeting.md:98-144`. Not new.

**SpellEffects.cpp: the big one.** ~83 distinct C++ effect handlers; ~70 implemented in Rust;
**~15 genuinely unimplemented.** Rust dispatch is split: `world.rs::apply_world_effects`
(match @~30537) + `spells.rs::execute` (damage/heal/energize/combo) + `apply_spell_auras`.
All high-reachability effects (damage/heal/energize/auras/weapon/summons/teleport/dispel/
threat/charge/interrupt/item-create+enchant/openlock/skin/pickpocket/learn/taunt/resurrect-
offer/instakill) are covered. The gaps:

### Unimplemented spell effects — player-facing
| # | id | SPELL_EFFECT_* | Impact (spells) | Disposition |
|---|---|---|---|---|
| 33 | 94 | `SELF_RESURRECT` | **Soulstone, Shaman Reincarnation, Ankh** — players notice. Resurrect-*offer* (18/113) is ported; self-rez is not. | PORT (med, player-facing) |
| 34 | 8 / 62 | `POWER_DRAIN` / `POWER_BURN` | **Mana Burn, Drain Mana** (Priest/Warlock). The `162` const found is the aura POWER_BURN_MANA, not the effect. | PORT (med) |
| 6/35 | 19 (or 70) | `ADD_EXTRA_ATTACKS` | **Windfury, Hand of Justice, Sword Specialization** — confirms B1 gap #6 from the effect side. (NOTE: B1 agent cited effect 70, B3 agent cited 19 — confirm the real enum id during fix; the mechanic is the gap.) | PORT (med) |
| 36 | 112 | `SUMMON_DEMON` | **Inferno (Infernal), Ritual of Doom (Doomguard)** — Warlock. Generic guardian summon exists; dedicated demon-summon not wired. | PORT (med) |
| 37 | 110 | `DESTROY_ALL_TOTEMS` | **Totemic Recall** (Shaman mana refund). Totem summon/slots ported; recall not. | PORT (small) |
| 38 | 99 | `DISENCHANT` | **Disenchant** (Enchanting profession). Skin/OpenLock/Pickpocket gather-effects ARE ported; disenchant isn't. | PORT (small-med) |
| 39 | 103 | `REPUTATION` | quest-reward / script rep-grant spells. (`FORCE_REACTION 139` aura is unrelated.) | PORT (small) |
| 40 | 45 | `ADD_HONOR` | honor-grant spells (honor subsystem exists; effect-45 not wired). | PORT (small) |

### Unimplemented spell effects — niche / near-zero reachability
| id | SPELL_EFFECT_* | note | Disposition |
|---|---|---|---|
| 92 | `ENCHANT_HELD_ITEM` | a few held-item imbues (NOTE: shaman Rockbiter/Flametongue/Frostbrand/**Windfury Weapon** use effect **54** ENCHANT_ITEM_TEMPORARY, which IS ported — so 92 is lower-impact than it sounds). | PORT (low) |
| 73 | `SUMMON_POSSESSED` | Eye of Kilrogg-style. Possess auras exist; summon-then-possess effect not. | PORT (low) |
| 72 | `ADD_FARSIGHT` | Far Sight / Eye of Kilrogg vision — **ties to B2 gap #20 (Camera farsight)**. | PORT with #20 |
| 108 | `DISPEL_MECHANIC` | mechanic-mask cleanse (DISPEL by type IS ported). | PORT (low) |
| 104-107 | `SUMMON_OBJECT_SLOT1..4` | warlock soul-well / fire-pit slot objects. | PORT (low) |
| 111/115 | `DURABILITY_DAMAGE`/`_PCT` | NPC durability-debuff spells (death-path durability exists). | PORT (low) |
| 116 | `SKIN_PLAYER_CORPSE` | BG insignia — **ties to B1 gaps #4/#14**. | PORT with #4/#14 |
| 75 | `HEAL_MECHANICAL` | 1 spell (Mechanical Patch Kit). | PORT (trivial) |
| 70 | `PULL` | 1 spell (PULL_TOWARDS 124 IS ported). | LOW |
| 97 | `SUMMON_CRITTER` | vanity companions (is_critter XP-guard exists, summon doesn't). | PORT (low) |
| 120 | `TELEPORT_GRAVEYARD` | 1 test spell. | LOW |
| 43 | `TELEPORT_UNITS_FACE_CASTER` | face-caster teleport variant. | PORT (low) |
| 7 | `ENVIRONMENTAL_DAMAGE` (effect form) | timer env-damage exists in `environment.rs`; the spell-effect form effectively absent, near-zero reach. | LOW |
| 16/34 | `QUEST_COMPLETE` / `SUMMON_CHANGE_ITEM` | classifier-only, no effect handler (questgiver path / B1 #1b cover the real cases). | LOW |
| 79 | `SANCTUARY` | combat-drop effect. | PORT (low) |

**Partial/idiom (not gaps):** PARRY/BLOCK/DUAL_WIELD/PROFICIENCY = capability derived from
class/skill (no per-effect flag needed); BIND/SPIRIT_HEAL/SEND_TAXI = reached via gossip/NPC
paths not the dispatcher; MODIFY_THREAT_PERCENT = content-script verb not effect arm; HEALTH_LEECH
direct form (9) partial (aura form ported). Prior `EFFECT_HANDLER_SWEEP.md` fixed FEED_PET/ATTACK_ME
id mismatches + the leech aura. Full per-effect yes/no table lives in that sweep + this agent's run.

# B4 — Spells II: auras + proc/stacking + class scripts (2026-06-24)

## ★ HEADLINE: the SpellScript class-scripting layer is largely unported (untracked)
**~40 per-class scripted spells have no Rust behaviour, and NONE of the 179 sweep reports
cover them.** Root cause = missing *infrastructure* hooks. **[CORRECTED post-verification 2026-06-24]**
the original claim "no OnCheckCast at all" was **REFUTED** — `SpellScript::check_cast` IS implemented
(`scripts.rs:164`, `upstream: OnCheckCast`) + dispatched (`world.rs:30214`); the trait also has
`check_target`/`on_effect`. The genuinely-missing hook types are:
- `OnCast` / `OnHit` — per-cast/per-hit mutation (Execute's rage-scaled dmg + rage-zero-on-hit).
- `OnCheckProc` — `scripted_proc_auras` only checks proc_flags+chance, no custom filter.
- `OnAuraValueCalculate` / `OnCritChanceCalculate` / `OnPeriodicCalculateAmount` / `OnDamageCalculate` — none exist.

Only Judgement, Life Tap (base only), and Tame Beast are accounted. Unported class spells incl.:
| Class | Unported scripted spells (behaviour) |
|---|---|
| Mage | **Shatter** (+crit% vs frozen — `OnCritChanceCalculate`), Fire Ward / Frost Ward value mods, Arcane Concentration (`OnCheckProc`), Improved Blizzard slow |
| Warrior | **Execute** (rage-consume dmg), Bloodrage (force-combat), Retaliation (counterattack proc) |
| Warlock | **Curse of Agony** tick-ramp, Curse of Doom (Doomguard on death), Inferno, Create Healthstone (rank table + check), Demonic Sacrifice (per-pet buff), Devour Magic (check-cast), Soul Link, Life Tap fizzle+Improved scaling |
| Paladin | Judgement of Command (½ dmg if not stunned), Judgement of Light/Wisdom intermediates (rank maps), Blessing of Light (+healing), Seal of the Crusader (dmg offset), Divine Intervention (check-cast) |
| Priest | Power Infusion (check-cast), Spirit of Redemption heal, Blackout (`OnCheckProc`), Shadowguard, Dispel Magic threat |
| Rogue | **Preparation** (family cooldown reset), **Vanish** (re-stealth + Master of Subtlety), Sap stealth-break, Improved Sap, Setup/Stealth proc filters |
| Druid | Swiftmend (check-cast: needs Rejuv/Regrowth), Regrowth T3 bonus, Predatory Strikes (form AP scaling) |
| Shaman | **Rockbiter/weapon-imbue rank selector**, Windfury Totem value (weapon-enchant mod), Sentry Totem (camera), Healing Way |
**Disposition:** This is a real, sizeable, untracked subsystem. Recommend a dedicated ledger
row ("Spell class-scripts / SpellScript hooks") + a design slice to add the 6 missing hook
types, then port the ~40 spells. Several are core abilities (Execute, Shatter, Vanish, CoA).
**Verify first** the highest-impact ones (Execute, Shatter) actually have no alternate path.

## SpellAuras.cpp — ~17 unimplemented aura types
~140 real-effect aura handlers; ~123 implemented (Rust splits auras into periodic/modifier vecs
read by scattered consumers — matches C++ `HandleNoImmediateEffect` design). Gaps:

### Periodic-aura cluster (recognized for stacking in `spells.rs` but never added to the `periodic` vec → silently no-op each tick) — highest value, localized fix
| id | SPELL_AURA_* | impact |
|---|---|---|
| 20 | `OBS_MOD_HEALTH` | % max-health regen-over-time (food/totems) doesn't tick |
| 21 | `OBS_MOD_MANA` | % max-mana regen-over-time doesn't tick |
| 89 | `PERIODIC_DAMAGE_PERCENT` | %-max-health DoTs (boss bleeds) don't tick |
| 162 | `POWER_BURN_MANA` | mana-burn-over-time auras don't tick (direct effect exists) |

### CC / utility aura gaps
| id | SPELL_AURA_* | impact | Disposition |
|---|---|---|---|
| 67 | `MOD_DISARM` | no UNIT_FLAG_DISARMED / weapon-dmg zeroing — disarms inert | PORT (med) |
| 61 | `MOD_SCALE` | no OBJECT_FIELD_SCALE_X write — enlarge/shrink don't resize | PORT (small) |
| 76 | `FAR_SIGHT` / 1 `BIND_SIGHT` | camera relocation — **ties to B2 #20 / B3 effect-72 farsight cluster** | PORT with farsight |
| 176 | `SPIRIT_OF_REDEMPTION` | priest spirit form on lethal dmg unmodeled — **ties to ClassScripts Priest** | PORT (med) |
| 177 | `AOE_CHARM` | single-charm only; AoE mind-control inert | PORT (low) |

### Minor / rare aura gaps
72/73 `MOD_POWER_COST_SCHOOL[_PCT]` (power_cost honors spellmods not these auras), 122
`MOD_OFFHAND_DAMAGE_PCT`, 132 `MOD_INCREASE_ENERGY_PERCENT`, 147 `MECHANIC_IMMUNITY_MASK`
(single-mechanic 77 done), 148 `RETAIN_COMBO_POINTS`, 191 `USE_NORMAL_MOVEMENT_SPEED`, 37
`EFFECT_IMMUNITY` / 40 `DAMAGE_IMMUNITY` (school/mechanic/dispel/state variants done; flag
plumbing exists for 40). All LOW. `144 SAFE_FALL` = deliberate no-op (provenance comment, no
≤12 vanilla aura applies it) — not a defect.

## SpellMgr / Stacking / Targets / Defines / Handler / ProcHandler — 0 NEW gaps
All predicates resolve to a Rust counterpart (often inlined/idiom): IsReflectableSpell→`try_reflect`,
GetDispellMask→`dispel_mask`, IsSealSpell→exclusive-group+seal proc, IsSpellMagePolymorph→
MECHANIC_POLYMORPH, SpellTargetMgr→`TARGET_FILTER[64]`. Diminishing Returns is the only
system-sized non-port and is **already tracked** as an intentional classic-era deferral
(`AURA_STACKING_SWEEP:171`). SpellHandler opcodes + UnitAuraProcHandler dispatch = already-swept.

# B5 — AI (2026-06-24)

## ★ EventAI runtime: large unimplemented event/action-type surface (possible ledger drift)
The data-driven EventAI runtime (`ai.rs` `event::`/`action::` + dispatch in `world.rs`) declares
only a subset of the C++ type tables. **27 of 43 `EVENT_T_*` and 34 of 65 `ACTION_T_*` are NOT
implemented** (hit a "logged-once, skipped" arm). This contradicts the `[[m4b-threat-eventai]]`
"EventAI runtime code-complete" claim. **CAVEAT: impact is sized by classic-db usage** — EventAI
is data-driven, so an unimplemented type only matters if a `creature_ai_events`/`_scripts` row
references it. **Recommended follow-up: grep classic-db `creature_ai_events`/`creature_ai_scripts`
for the unimplemented event/action ids to size real impact** (this run did engine-side only).

Likely-used unimplemented EVENT types: `MANA(3)`, `AURA(23)`, `TARGET_AURA(24)`,
`SUMMONED_UNIT(17)`/`SUMMONED_JUST_DIED(25)`/`_DESPAWN(26)`, `QUEST_ACCEPT(19)`/`QUEST_COMPLETE(20)`,
`REACHED_HOME(21)`, `RECEIVE_EMOTE(22)`, `TIMER_GENERIC(29)`, `ENERGY(31)`,
`SELECT_ATTACKING_TARGET(32)`, `FACING_TARGET(33)`, `SPELL_CAST(37)`, `TARGET_MANA(18)`,
`FRIENDLY_IS_CC(15)`/`FRIENDLY_MISSING_BUFF(16)`. (Vehicle events 38-42 = inert in vanilla, OK.)

Likely-used unimplemented ACTION types: `SET_FACTION(2)`, `MORPH_TO_ENTRY_OR_MODEL(3)`,
`THREAT_SINGLE(13)`/`THREAT_ALL_PCT(14)`, `QUEST_EVENT(15)`/`QUEST_EVENT_ALL(26)`,
`CAST_EVENT(16)`/`_ALL(27)`, `SET_UNIT_FIELD(17)`, `COMBAT_MOVEMENT(21)`, `INC_PHASE(23)`,
`EVADE(24)`, `RANGED_MOVEMENT(29)`, `RANDOM_PHASE(30/31)`, `KILLED_MONSTER(33)`, `DIE(37)`,
`ZONE_COMBAT_PULSE(38)`, `SET_SHEATH(40)`, `CHANGE_MOVEMENT(48)`, `SET_SPELL_SET(60)`,
`SET_IMMUNITY_SET(63)`. **Many have the underlying World method already (the dbscript side does
them) → these are wiring gaps, not missing engine capability** (SET_FACING, INTERRUPT_SPELL,
PAUSE_WAYPOINTS, SET_SHEATH, MORPH, UPDATE_TEMPLATE all exist dbscript-side).

# B6 — Maps / Motion / Movement / Combat (2026-06-24)

Heavily-swept area → mostly low-severity tail. Actionable items:

| # | C++ symbol | What's missing | Disposition |
|---|---|---|---|
| 51 | `Map::MonsterYellToMap` + `Map::PlayDirectSoundToMap` | **Map-wide broadcast absent** — `monster_text`/sound only reach `players_near_pos` (visibility range). Raid-boss yells/sounds (AQ40 Skeram, Naxx, C'Thun) don't reach distant raiders. A map-wide-send primitive (the per-map player set is already iterable, cf. SI/BG loops) would close this + the next. | PORT (small, raid-visible) |
| 52 | DBScript `SCRIPT_COMMAND_PLAY_SOUND` `datalong2` flag | bitmask (1 target / 4 map-wide / 8 zone / 16 area) ignored — always nearby-only. | PORT (small, with #51) |
| 53 | `UnitConditionEntry` / `WorldStateExpressionEntry` / `CombatConditionEntry` evaluators | spell_list AI stores `unit_condition`/`combat_condition` ids but the tables are never loaded — gates **fail closed** (explicit ADR-0009-slice-3 deferral in-code). **Untracked in any conditions/Maps ledger row.** | DEFER (ledger row) — belongs to conditions engine |
| 54 | `AssistanceMovementGenerator` `CallAssistance` family-rally + distract-hold | fleeing creature arrives at ally → rallies only ONE helper (not the family within radius), no distract-hold. Dead config: `family_assistance_radius/delay/flee_assistance_radius`. **Ties to B5 #42 CheckForHelp.** | PORT (low) or remove dead config |

**Dormant / no-classic-caller (flag, don't build):** `RetreatMovementGenerator` (RETREAT type — no
ported script drives it), parabolic `MoveJump`/`SetParabolic` (no vanilla creature uses it; knockback
`SMSG_MOVE_KNOCK_BACK` IS ported). **Combat/Threat minors:** `FixateTarget`+TauntState ordering
(idiom-bridged for its one caller, boss_ayamiss, via `start_attack`), `DeleteOutOfRangeReferences`
(60yd threat purge), `SetTargetSuppressed`-on-unreachable demotion. Threat model is a documented flat
reduction (`combat__ThreatManager`), not per-symbol gaps.

**★ Disclosure (NOT a gap):** this reference checkout has the **SoloCraft** community mod baked into
`Map.cpp`/`World.cpp` (`CalculateDifficulty`/`ApplyBuffs`/`_unitDifficulty` dungeon solo-scaling) +
extra `mangosd.conf` keys. The Rust port targets **stock vanilla** and correctly omits it. Worth a
MAPPING "Do-NOT-port" note so future upstream diffs don't flag it as missing. (Confirms the value of
diffing against a *clean* CMaNGOS checkout, not this modded one, for upstream-sync.)

# B7 — Globals / Server / World (2026-06-24)

## ObjectMgr — 5 content tables loaded in C++ but never read in Rust
| # | Table / symbol | What's missing | Disposition |
|---|---|---|---|
| 55 | `creature_immunities` (`LoadCreatureImmunities`/`GetCreatureImmunitySet`) + EventAI `SET_IMMUNITY_SET(63)` | per-entry spell/school/mechanic/dispel immunity sets never loaded; **ties to B5 unimplemented EventAI action 63**. Table exists in schema, never queried. | PORT (med) |
| 56 | `creature_conditional_spawn` (`EntryAlliance`/`EntryHorde`) | faction-appropriate creature entry swap by zone-controlling team — **zero references** in Rust. | PORT (med) |
| 57 | `creature_spawn_data_template` | per-spawn override (NpcFlags/UnitFlags/Faction/Model/Equipment/CurHealth/RelayId/StringId/Name) not loaded; creature load carries no override columns. | PORT (med) |
| 58 | `creature_cooldowns` (`LoadCreatureCooldowns`) | per-(entry,spell) initial cooldown min/max overrides — spell-list casting ignores them. | PORT (low) |
| 59 | `world_state_name` (`LoadWorldStateNames`) | worldstate-id → name (GM/debug diagnostic only). | LOW |
— Also minor: `taxi_shortcuts` (flight takeoff/landing waypoint trim, cosmetic). Reserved-name/profanity
validation is a documented in-code deferral (`server.rs`). `GetMapEntranceTrigger`/`GetGoBackTrigger`
= idiom-replaced by `instance_template.ghost_entrance`.

## Server / World loop — 7 gaps (the global `World::Update` re-homed into the tokio loop + map ticks)
| # | C++ symbol | What's missing | Disposition |
|---|---|---|---|
| 60 | `WorldSocket::HandlePing` over-speed guard | `CMSG_PING` just echoes PONG — no flood counter/kick. **The only anti-abuse mechanic classic ships.** | PORT (small) |
| 61 | `WorldSession::SetLatency` | client latency read off `CMSG_PING` then discarded; not stored for `.pinfo`. | PORT (trivial) |
| 62 | `WUPDATE_UPTIME` uptime write | `config.update_uptime` **defined, never read**; no `uptime` table write. | PORT (small) |
| 63 | `World::UpdateOfflineLeader` (`WUPDATE_GROUPS`) | `config.offline_leader_delay` **defined, never read**; offline group leader keeps leadership forever (no periodic handoff tick). **Same gap as B8 Group::UpdateOfflineLeader.** | PORT (small) |
| 64 | `ObjectMgr::ReturnOrDeleteOldMails` | expired mail with attachments never returned to sender / reaped (only filtered at read time). | PORT (small) |
| 65 | `ObjectAccessor::RemoveOldCorpses` (player) | player corpses are in-memory only (removed on reclaim/res), never persisted to a `corpse` table nor swept for staleness. (Creature corpse decay IS ported.) | PORT (med) |
| 66 | `World::ShutdownServ` timed countdown | only immediate gRPC shutdown exists; no `time`-arg countdown, no `SMSG_SERVER_MESSAGE` cadence, no cancel. | PORT (small) |

Accounted (idiom-rehomed): GameEvents/Weather/corpse-decay/respawns → map tick; auctions/instance-reset/
honor-maintenance → global tokio loop. No AntiDOS packet limiter in classic (TBC+). DeleteOldCharacters
idiom-replaced (immediate hard delete).

# B8 — Social / economy (2026-06-24)
**Channels: 0 gaps** (full `channels.rs`; the un-invoked `Make*` cosmetic notices are dead in classic too).
**Trade: 0 gaps** (CanBeTraded gate, non-traded enchant slot, all 11 opcodes). **Chat routing: clean.**
**Groups: 1 gap** = #63 offline-leader handoff (dup). **Guilds: 0 client-observable gaps** — the guild
event log is **vanilla-dead-code** (no `MSG_GUILD_EVENT_LOG_QUERY` opcode in 1.12; `DisplayGuildEventLog`
has no caller), Rust correctly keeps only the `SMSG_GUILD_EVENT` broadcasts. **Quests: 0 gaps** (POI is
TBC+). **Loot: 0 gaps** (the old group-roll condition gap is now resolved).
Mail/Auction gaps are **all already tracked** in their sweep reports: auction search filters
(quality/class/subclass/invtype/usable — read but not applied), `HandleMailCreateTextItem` (letter→item),
MailTemplate/MassMail (deferred), mail attachment gate (conjured/duration/wrapped-COD, minor).

# B9 — Peripherals (2026-06-24)
**0 new tail gaps across all 12 subsystems** (BG, OutdoorPvP, LFG, GameEvents, GMTickets, Pools, Weather,
Reputation, Accounts, Addons, Cinematics, Tools). Every symbol maps to a Rust counterpart, a divergence
already in a sweep report, or a named deferral. **Ledger-drift to fix (things now MORE done than the
ledger says):** OutdoorPvP honor-CP reward is **CLOSED** (SI 199 / EP 189 via `add_honor_cp`) — the
"only remaining gap" ledger note is stale; Addons CRC bug fixed. **Confirmed deferrals:** Cinematics
camera-path (data-blocked, no M2 camera extraction); Tools PlayerDump/CharacterDatabaseCleaner (named);
GMTicket GM-side (admin interface); BG weekend bonus + `IsActiveHoliday` + GameEvents `SendEventMails`/
4 side-effects (blocked on un-loaded `holiday` column / mail wiring — needs a ledger Missing-note);
LFG talent-role refinement (WotLK).

# ★ Cross-cutting theme: DEAD CONFIG KNOBS (defined, never read → feature never wired)
A recurring smell — a config field exists but no code consumes it, marking an un-wired feature:
`check_for_help_aggro_delay` (B5 #42), `family_assistance_radius/delay/flee_assistance_radius` (B6 #54),
`offline_leader_delay` (B7 #63 / B8), `update_uptime` (B7 #62), `fog_of_war_stealth` (B2 #20-cluster),
`bones_world`/`bones_battleground` (B1 #13). **Auditing the config structs for zero-reader fields is a
cheap, high-signal way to enumerate un-wired features** — recommend a one-off `rg` sweep of every
`config.rs` field name against the codebase.

**DBScripts: 52/56 commands ported** (the `ai__ScriptMgr_dbscripts` "24+" figure is stale). Only
missing live: `SEND_TAXI_PATH(30)`, `SET_DATA_64(49)`, `ZONE_PULSE(50)`, `SET_STRING_ID(55)`
(+ `PLAY_MOVIE(19)` = WotLK, no vanilla row). Low impact.

### ★ DB-CONFIRMED sizing (queried `vanilla.creature_ai_scripts`, 2026-06-24)
The unimplemented types ARE referenced by classic content (NOT data-empty). Row counts in the
live content DB for **unimplemented** types (verified vs Rust `ai.rs event::`/`action::` modules):

**Unimplemented EVENT types that content uses** (event_type → rows): `28 TARGET_MISSING_AURA`=93,
`22 RECEIVE_EMOTE`=90, `33 FACING_TARGET`=89, `24 TARGET_AURA`=69, `29 TIMER_GENERIC`=51,
`16 FRIENDLY_MISSING_BUFF`=34, `21 REACHED_HOME`=24, `18 TARGET_MANA`=11, `36 TARGET_NOT_REACHABLE`=11,
`3 MANA`=3, `15 FRIENDLY_IS_CC`=3, `25 SUMMONED_JUST_DIED`=4, `17 SUMMONED_UNIT`=1, `23 AURA`=1,
`32 SELECT_ATTACKING_TARGET`=1, `34 SPELLHIT_TARGET`=1. **≈485 EventAI event-rows reference an
unimplemented event type.**

**Unimplemented ACTION types that content uses** (action_type → rows): `21 COMBAT_MOVEMENT`=28,
`36 UPDATE_TEMPLATE`=21, `2 SET_FACTION`=17, `38 ZONE_COMBAT_PULSE`=17, `37 DIE`=11,
`31 RANDOM_PHASE_RANGE`=11, `15 QUEST_EVENT`=10, `24 EVADE`=10, `13 THREAT_SINGLE`=6, `17 SET_UNIT_FIELD`=5,
`30 RANDOM_PHASE`=4, `48 CHANGE_MOVEMENT`=3, `40 SET_SHEATH`=2, `59 SET_FACING`=2, `33 KILLED_MONSTER`=2,
`3 MORPH`=1, `14 THREAT_ALL_PCT`=1, `29 RANGED_MOVEMENT`=1, `51 PAUSE_WAYPOINTS`=1. **≈150 action-slots
reference an unimplemented action type.**

**Caveat:** a creature with one of these rows may ALSO carry a native Rust content script covering the
same behaviour, so not every row = a broken creature. But the data-driven EventAI runtime genuinely
omits these, and the high-count ones (TARGET_MISSING_AURA/RECEIVE_EMOTE/FACING_TARGET/TARGET_AURA
casters, COMBAT_MOVEMENT, UPDATE_TEMPLATE, DIE, EVADE, QUEST_EVENT credit) are real, common behaviours.
**This is the single most actionable un-tracked finding of the granular sweep — recommend a dedicated
ledger row + a slice to fill the EventAI event/action dispatch (many actions already have a World method
on the dbscript side → wiring, not new engine work).**

## BaseAI engine — 4 gaps (2 gameplay-visible)
| # | C++ symbol | What's missing | Disposition |
|---|---|---|---|
| 41 | `GuardAI::MoveInLineOfSight` | ~~City guards don't defend attacked players~~ — **RESOLVED in R3 (`7caebb37`, 2026-06-24)**, see the resolution log below. `World::guard_assist` (`crates/world-core/src/world.rs`) ports all three tiers: player-vs-NPC 5y-to-`who` + 10y-to-attacker + LOS, PvP 30y + LOS, guard/civilian-NPC 20y + LOS, with the `CanAssist(who)`/`CanAttackOnSight(victim)` faction pair. `IsGuard` is `creature_template.extraflags & 0x0400` (`entities/creature_stats.rs`, `entities/world_load.rs`) → 180 templates / 1,285 spawns in `vanilla`. Row kept for the sweep's audit trail. | DONE |
| 42 | `UnitAI::CheckForHelp` / `DetectOrAttack` passive assist | Idle creature doesn't aggro when a **same-faction neighbor** is attacked. `check_for_help_aggro_delay` config is **dead code** (never read). Distinct from `DoCallForHelp` (hurt creature rallies — that IS ported). | PORT (med) |
| 43 | `GameObjectAI::OnLootStateChange` | Engine hook for GO loot/use-state transitions absent (`on_object_use` exists for use, not state flips). Narrow impact. | PORT (low) |
| 44 | `GameObjectAI::OnEventHappened` / `UnitAI::OnEventHappened` | Game-event start/stop AI notification not dispatched from `game_events.rs` to creature/GO AI. | PORT (low) |

## ScriptDevAI scripts — instances 100%, `world/` utility layer unported
**Instance/raid coverage is effectively complete** — every C++ `boss_*`/`instance_*` file (MC, BWL,
Naxx, AQ40, AQ20, ZG, Onyxia, BRD, BRS, SM, Scholo, Strat, DM, ST, WC, RFD/RFK, BFD, Uldaman,
Maraudon, ZF, Gnomer, Deadmines, SFK + outdoor Azuregos/Kazzak/4 Emerald Dragons) has a Rust AI
counterpart. The remaining gaps are the `world/` aggregate utility-script layer:
| # | C++ script | What it is | Disposition |
|---|---|---|---|
| 45 | `world/spell_scripts.cpp` (~22) | generic spell scripts (orb of deception, jumper cables, net-o-matic) | PORT (med) |
| 46 | `world/item_scripts.cpp` (~15) | item-use scripts (draconic orb, ashbringer, qiraji tank) | PORT (med) |
| 47 | `world/areatrigger_scripts.cpp` (~10) | world-zone area triggers (Murkdeep, Twilight Grove, Scent of Larkorwi, Ravenholdt) — engine has AT dispatch + dungeon ATs, not these | PORT (med) |
| 48 | `world/world_eastern_kingdoms.cpp` | EK continent event (STV/Booty Bay fever group event + scourge city bindings) — **asymmetric: Kalimdor twin `world_kalimdor.rs` IS ported** | PORT (med) |
| 49 | `world/go_scripts.cpp` (partial) | Rust ports 2 of ~15 (dragon-head buff, Warchief's blessing); gong/lever/figurine GOs absent | PORT (low) |
| 50 | `world/npcs_special.cpp` (partial) | missing: advanced_target_dummy, aoe_damage_trigger, innkeeper, generic guardian/escort base | PORT (low) |
| — | `world/lunar_festival.cpp`, searing_gorge dorius | data-blocks (already tracked) | DEFER |

**ScriptDevAI framework: essentially fully ported.** `CreatureScript`/`MapScript`/`MapEffect` +
~209-verb `ScriptCtx` cover ScriptedAI/escortAI/FollowerAI/ScriptedInstance. Only trivial absences:
`BanPlayersIfNoGm` (anti-cheat admin verb) + `GetPlayerAtMinimumRange` (convenience). TimerAI
scheduler + `SelectSpell` intentionally restructured into per-script state + data-driven spell lists.




# ★ NO-DEFERRAL BUILD-OUT PROGRESS (fleet session 2026-06-24, continued)

Git is truth; this log tracks the fresh fleet's closures on top of wave-1/wave-2 + the
class-scripts/EventAI/farsight/DynObject work.

**CLOSED this session (integrated to main, full gate green):**
- R1 (f1f7c2ee): #21 invisibility-detection, #22 AOI distance override, #23 staticflags1-4
  derivation, #24 stealth detector-strength+player-cap finish, #15 fog-of-war stealth/health
  (stats inert = no 1.12 caller). (ef168524): #45 spell_scripts, #46 item_scripts, #47
  areatrigger_scripts (the vanilla-valid subset; held-back scripts need EventCtx/ScriptCtx verbs).
- R2 (64def083): #16 CanAttackSpell/CanAssistSpell AOE friendly-fire, #17 GO GetReactionTo,
  #18 DO reaction for ground-AoE filter.
- R3 (7caebb37): #7 wounded-slowdown, #8 combat-only-stealth, #9 no-weapon-skill-gain, #10
  owner-aura-linked summons, #41 GuardAI assist, #43 OnLootStateChange, #44 OnEventHappened
  (+ MapEffect::CreatureMoveWaypoint), #54 AssistanceMovementGenerator family-rally.
- R4 (931c49b8): #1b ConvertItem(eff34), #2 ModifySkillBonus(aura30+98), #3 DestroyZoneLimitedItem,
  #13 Corpse→bones, #4/#14/#116 BG insignia, #12 fishing holes. (b34ec6c2): #48 EK map-script
  Gurubashi/Short John (behaviour #3+#4). (4b63121a): #49/#50 Void Zone, Target Dummy, Transpolyporter.

**STILL OPEN (next rounds):**
- #53 UnitCondition/WorldStateExpression/CombatCondition evaluators + generic per-map worldstate
  VariableManager + live spawn_group worldstate gating (also unblocks #48 behaviour #2 STV Bloodscalp).
- #39 REPUTATION(eff103), #40 ADD_HONOR(eff45), niche effects (92/73/108/104-107/111/115/75/97/43/79),
  auras 176 SPIRIT_OF_REDEMPTION / 177 AOE_CHARM.
- #64 ReturnOrDeleteOldMails, #65 player-corpse persistence/sweep, #66 ShutdownServ countdown, #59 world_state_name.
- #25 account-data, #26 honor-inspect, #27 actionbar-toggles, #28 helm/cloak, #29 CMSG_BUG,
  #30 reset-instances, #32 autoequip-slot (#31 admin = low).
- EventAI tail: remaining event/action types beyond the 17-arm fill (enumerate vs ai.rs).
- GameObjectAI engine round: GameObjectScript::update(diff) tick + play_distance_sound/play_music/GO
  cast_spell verbs + EventCtx::kill_credit + ScriptCtx::is_attack_ready/reset_attack_timer +
  SpellScript effect-chance hook → unblocks F's 6 go_scripts + npc_guardian + harvest_silithid_egg
  AND the held-back R1 spell/item/AT content scripts.
- Content fan-out (after verbs): held-back R1 scripts, F's blocked go/npc scripts, guards.cpp (#41 content).

**DATA-BLOCKS (genuine, 1.12 absent):** #48 behaviour #1 STV Fever (spawn_group 18011-18013 absent +
no creature.stringid column); fog-of-war STATS (no 1.12 caller); SPELL_ATTR_EX2_ALLOW_DEAD_TARGET /
EX3_IGNORE_RESTRICTIONS (TBC+ attrs absent from vanilla spell store).

# ★ BUILD-OUT COMPLETE (fleet session 2026-06-25)

Every behavioural gap #1–#66 (B1–B9) is now BUILT or is a verified data-block. Full gate green at each
integration (fmt/taplo/clippy -D warnings/check/nextest 2435/doc-tests/typos/ast-grep). Rounds R5–R16
(on top of R1–R4 above):

- R5 (99e87904): #53 UnitCondition(286)/WorldStateExpression(9642)/CombatCondition(411) evaluators +
  per-map VariableManager + LIVE spawn_group worldstate gating.
- R6 (fbbac9fa): ScriptDevAI engine API surface — GameObjectScript::update tick + on_event_happened +
  GO cast/use verbs + EventCtx forwarding + ScriptCtx combat/timing/aura hooks + SpellScript::effect_chance
  + ItemUseScript registry.
- R7 (4f5440bc): #39 REPUTATION(103), #40 ADD_HONOR(45), niche effects 43/79/108/111/115/92/97/73/104/105/75,
  auras 176 SPIRIT_OF_REDEMPTION + 177 AOE_CHARM. (d1e49fa5/52d6c355): the held-back world spell/item/AT +
  go/npc scripts ported on the new API.
- R8 (dd735410): session opcodes #25 account-data (zlib+migrations) / #26 honor-inspect / #27 actionbar-
  toggles / #28 helm-cloak / #29 CMSG_BUG / #30 reset-instances / #32 autoequip-slot. #31 = architectural
  skip (GM routed via gRPC admin plane).
- R9 (651080e0): #64 ReturnOrDeleteOldMails, #65 player-corpse DB persistence + stale sweep, #66 ShutdownServ
  timed countdown (gRPC + SMSG_SERVER_MESSAGE + cancel), #59 world_state_name loader.
- R10 (cc4f4325): remaining EventAI events (FRIENDLY_IS_CC/SUMMONED_UNIT/AURA/SUMMONED_JUST_DIED/
  SELECT_ATTACKING_TARGET/SPELLHIT_TARGET/TARGET_NOT_REACHABLE) + actions (THREAT_SINGLE/THREAT_ALL_PCT/
  SET_UNIT_FIELD/MORPH/KILLED_MONSTER/SET_SHEATH/CHANGE_MOVEMENT/SET_FACING/RANGED_MOVEMENT/PAUSE_WAYPOINTS).
- R11–R16: residual script-API verbs + the final content tail (food/drink anim, greater-invisibility-mob,
  dream-vision, goblin jumper cables, STV Bloodscalp #48·#2, hive-tower, Murkdeep escalation #4740). The
  `world/` content layer is now CLOSED.

**VERIFIED DATA-BLOCKS (1.12 classic-db genuinely lacks the data — not deferrals):**
- EventAI/DBScript: SEND_TAXI_PATH(30), SET_DATA_64(49), ZONE_PULSE(50), SET_STRING_ID(55) — 0 rows in
  every vanilla.dbscripts_on_* table. PLAY_MOVIE(19) = WotLK.
- Spell effects 106/107 SUMMON_OBJECT_SLOT3/4 — 0 vanilla casters. fog_of_war STATS — no 1.12 caller.
  SPELL_ATTR_EX2_ALLOW_DEAD_TARGET / EX3_IGNORE_RESTRICTIONS — TBC+ attrs absent from vanilla spell store.
- Content: STV "Stranglethorn Fever" waves (spawn_group 18011-18013 absent + no creature.stringid column);
  Toshley's/Area52 transporters (36941/36890) + their transform spells — TBC-only.
- go_bubbly_fissure / go_ectoplasmic_distiller_trap — ScriptName unbound to any GO row in 1.12 classic-db.

**IDIOM-ACCEPTED (not a behavioural gap):** #19 CanInteractNow — ad-hoc per-site interaction gates are the
Rust idiom (the doc already classified this LOW/idiom-ish).

**#31 WORLD_TELEPORT/WHOIS — NOW IMPLEMENTED (2026-06-25, post-build-out).** They ARE real 1.12 client
opcodes (0x008/0x064, handlers in MiscHandler.cpp), so the earlier "architectural skip" was wrong. Both
ported faithfully, gated on security_level ADMINISTRATOR(3): CMSG_WORLD_TELEPORT (taxi guard + cross-map
far-teleport), CMSG_WHOIS → SMSG_WHOIS (online lookup → realm.account username/email/last_ip), typed
wow_world_messages structs. Same commit moved bug_report to a shared cross-expansion `support` schema in
the realmd DB with realm_id + client_build columns.

# ★ VMANGOS CROSS-CHECK (2026-06-25) — option (a) complete

A full vanilla cross-reference of vmangos-core's ~222 zone/world scripts against the port (cmangos
was the prior sole oracle). Triggered after STV "Stranglethorn Fever" was found in vmangos but not
cmangos. 5 read-only audit agents classified; ~40 clearly-vanilla DB-verified gaps PORTED across
3 content waves + 1 engine-verb round (16 commits, gate green throughout, nextest 2509).

**PORTED (cmangos inert/missing; vmangos-sourced; all ids DB-verified in vanilla.*):**
STV Stranglethorn Fever (Unbagwa waves), Battle of Darrowshire (+ Joseph/Pamela reunion), Demetria,
Lady Sylvanas (Undercity AI), Lady Jaina (AI + autograph), High Protector Lorik, Anachronos "A Pawn
on the Eternal Board" cinematic + Crystalline Tear trigger, go_wind_stone Twilight altars, Geologist
Larksbane ritual, Krug/Merok/Shai + Hive'Regal Hunter-Killer, Emissary Roman'khan, Shakes O'Breen
(Death From Below) + cannon, Stone of Binding (Blasted Lands), "Rise Obsidion!" (Searing Gorge),
Commander Felstrom, Helcular's Grave, Dusty Rug, Lard's Picnic Basket, Hand of Iruxos, Terenthis
(Selarin), go_beached_quest, Piznik, Polly, Venture Co. drone/patroller counters, Sarilus, principle
source event, Plains Vision*, Treshala, Feralas Ruins mini-bosses (Mushgog/Razza/Skarr) + Black Lotus
+ Screecher Spirit, cursed/tainted ooze, captured felwood ooze, panther cage, Grenka (Test of
Endurance), Inconspicuous Landmark (Cuergo's Gold), sickly_critter (Curing the Sick), Kwee Peddlefeet
(/kiss), Oozeling Jubjub, Shahram, Riggle Bassbait (STV Fishing — event-gated questgiver + yells +
award), basic/master target dummies, Deviate/Cooked-Deviate/Noggenfogger/Linken/Scorpid consumables,
Elune's Candle, Cannibalize, Meteor split-damage, pats_hellfire_guy, Umi's Yeti companion (10980).
Plus 11 enabling engine verbs (GO on_spawn for wild GOs, GoUseScript::on_quest_accept, summon_gameobject,
EventCtx::give_item/set_creature_unit_flag/player_gender, unit_is_casting, yell_to_zone/text_emote,
is_game_event_active, SpellScript::split_damage, summon_delayed_attacker_at).

**RESIDUAL — small finishers needing a few more narrow verbs/infra (candidates for a final round):**
- Felwood corrupted_plant — needs EventCtx/GoSpawnCtx::summon_gameobject + GO self-despawn (GO summons GO; no creature).
- Riggle weekly single-winner — needs a server-global persistent KV (cross-session/instance saved vars; only world_state exists). Yell $N needs yell_to_zone(text, target).
- Larksbane prism "use" pulse — cosmetic GO-use animation verb.
- Umi's Yeti ITEM 17166 (summon-then-follow-quest-NPC) — needs follow_at + say_by(creature) + waypoint-drive.
- terenthis / event-5246 — need a suppressing bool return on on_quest_rewarded / EventScript::process (today the DB script also runs → an extra spawn).
- Demetria formation lockstep + resurrect-fallen — needs creature-group formation API + nearest-dead query (combat AI + ring already work).
- Romankhan mana economy — needs creature current/max-mana split (data model).
- plains_vision — needs escort drive from creature_movement_template.

**DATA-BLOCKS (absent from OUR 1.12 DB):** arkonarin (entry 11018: 0 spawns + 0 waypoints + dialogue
text absent), yehkinya flight (no flight waypoint path), Gizelton Caravan (no waypoints).

**HELD FOR REVIEW — option (b) (possible vmangos/Nostalrius customs, confirm blizzlike before porting):**
npc_twilight_corrupter combat AI, Stitches march, King of the Foulweald, guard_didier/caravan_mule,
go_mark_of_detonation, the vmangos class-spell scripts (Ignite/Combustion/Cold Snap/Holy Nova/etc — risk
of duplicating our cmangos-derived engine spell layer). npc_cassa_crimsonwing = TBC (skip).

# ★ VMANGOS CROSS-CHECK — option (a) FULLY FINISHED (2026-06-25)

The residual "small finishers" were NOT skipped (correcting an earlier over-call). All now ported via
3 more rounds (engine-infra + content-finish + a final tail), gate green throughout (nextest 2539):
- **Re-ported (were wrongly called data-blocks):** Gizelton Caravan (full in-code state machine, spawned
  NPCs), plains_vision (creature_movement_template escort). yehkinya was re-examined and IS a genuine
  data-block (see below).
- **Finished with new engine infra:** Felwood corrupted_plant (GameObjectScript::on_quest_rewarded +
  GO-summons-GO), Larksbane prism pulse (send_custom_anim), Romankhan mana economy (current/max power
  split), terenthis dedup (suppress_quest_end), principle_source (EventScript::suppresses_default),
  Demetria formation + resurrect (join_creature_group/nearest_dead_creature/revive_summon/spell-visual),
  Riggle weekly-winner (persistent saved-variables KV + yell_to_zone_at), Umi's Yeti (follow_at/say_by/
  resume_waypoints), Kwee gift-vote tally + winner determination, Gizelton Rigger credit (notify_with_player).
- **New engine infra added across these rounds:** persistent saved-variables KV (+migration 0066),
  creature current/max mana split, creature-group formation API + nearest-dead, walk_movement_template,
  GO summon/despawn/custom-anim, GameObjectScript::on_quest_rewarded, follow_at/say_by/text_emote_by/
  resume_waypoints/revive_summon/play_spell_visual_by/notify_with_player, yell_to_zone_at, suppress flags.

**GENUINE DATA-BLOCKS (verified absent from our DB AND cmangos classic-db AND vmangos repo SQL):**
- yehkinya (8579) flight-escort path — npc_escortAI path has no script_waypoint/creature_movement_template
  rows anywhere available; faithful port would require inventing coords.
- arkonarin (11018/11016) ~106-waypoint escort path — same (cmangos memory already flagged this).
- Kwee Peddlefeet winner-contest game-events 110-115 — absent from vanilla.game_event (only event 8
  exists); the gift-vote TALLY + winner DETERMINATION are ported, but there are no winner events to enable.

Option (a) is exhausted: every clearly-vanilla, data-present script is ported. Option (b) (the
custom-suspect set — twilight_corrupter combat AI, Stitches march, King of the Foulweald, guard_didier,
go_mark_of_detonation, the vmangos class-spell scripts) remains for the next conversation.

# ★ OPTION (b) COMPLETE — vmangos custom-suspect set vetted + ported (2026-06-25)

Ran (b) as a two-phase fleet: 3 read-only vetting agents (blizzlike-vs-custom + already-covered + data),
then porting waves. Gate green throughout (nextest 2583).

**VERDICTS — SKIPPED (correctly, with evidence):**
- Twilight Corrupter combat AI — already runs via DB-EventAI (4 creature_ai_scripts rows); vmangos
  Swell-of-Souls/CoN-threat mechanic is a vmangos embellishment.
- Mark of Detonation (Smokey's) — already handled by dbscripts_on_spell 19250; vmangos hardcoded guid-map is custom.
- EPL caravan (guard_didier/caravan_mule) — Nostalrius "Alita" custom; uses TBC spell 28114; mule unspawned.
- vmangos King-of-Foulweald MOUND wave-spawner (GO 178206) — custom; ported the cmangos Karang's Banner instead.
- Ritual of Summoning cast-check — already enforced by the GO SUMMONING_RITUAL path.
- Paladin JoL T3 28775 — not in vanilla cmangos (TBC). Hammer-of-Wrath melee-crit override, Sweeping-Strikes
  shapeshift-survival, Blood Fury (1.12-excluded), Mana Tide (generic periodic + vmangos dither) — vmangos-only.
- Already-covered class spells (Execute, Bloodrage, Demonic Sacrifice, Life Tap, Inferno, Create Healthstone,
  Judgement of Command, JoL/JoW intermediates, Vanish stealth-recast).

**PORTED (blizzlike, genuinely missing):**
- Content: Stitches march (Sirra turn-in trigger + full mid-march Town Crier narration + watchman ambushes
  via a new per-waypoint on_movement_inform for creature_movement_template walks); King of the Foulweald
  (cmangos Karang's Banner DestroyKarangsBanner SpellScript).
- Engine damage formulas (EffectSchoolDMG family riders): Bloodthirst (AP), Shield Slam (+block value),
  Eviscerate (AP×combo), Ferocious Bite (energy dump).
- Engine proc/aura mechanics: Ignite (fire-crit accumulate→12654 DoT), Combustion (crit charge), Touch of
  Weakness (28598 proc), Reckoning (extra-attack proc), Wyvern Sting (end-of-sleep DoT), Flametongue
  (weapon-proc damage→10444), Curse of Idiocy (1010 stat-drain cap), Enrage (5229→25503 armor). + new
  dummy-aura-proc dispatch + weapon-enchant-combat-proc primitives.
- Engine primitives: Vanish MOD_ROOT removal in effect_sanctuary, effect-indexed check_target, school/
  spell-set cooldown clears, cast-on-cast-targets, on_successful_dispel hook, reactive dodge/parry accessors,
  per-waypoint on_movement_inform, Frost Trap Entrapment talent proc (13810→19185).
- Content SpellScripts: Cold Snap, Readiness, Refocus, Mongoose Bite, Counterattack, Holy Nova, Conflagrate,
  Devour Magic self-heal, Swiftmend effect, Holy Shock, Forbearance precast, Intimidating Shout exclusion,
  Warrior's Wrath, PW:Shield→Weakened Soul (6788, verified no data-trigger).

Option (b) is exhausted. No remaining vmangos-custom-suspect items. Both (a) and (b) of the vmangos
cross-check are complete.

# ★ FRESH GRANULAR RE-BASELINE (2026-06-25) — current HEAD, fleet

Re-ran the whole symbol-level coverage drill against the **current** `git HEAD` (the old `2137d99`
baseline was stale after ~80+ build-out commits). 7 read-only audit agents partitioned by C++ subsystem
(entities / spells+auras / AI+EventAI / maps+motion+combat / globals+server+handlers / social+economy /
ScriptDevAI content). Method unchanged: enumerate behavioural C++ symbols → search the Rust tree
(`upstream:` tags + ported names) + sweep reports + this doc → bucket ACCOUNTED/GAP. **The port held up
extremely well** — 3 of 7 subsystems returned ZERO new gaps under re-verification:

- **Entities**: 0 new gaps. Every Unit/Creature/Player/GO/Corpse/DynObject symbol the sub-agents flagged
  collapsed under direct verification (combo points, interrupts, charm, energize, loot lifecycle,
  formations, speed, cooldowns, feign-death, mount, detection — all ACCOUNTED; `SetIgnoreFeignDeath`/
  `SetForceAttackingCapability` are callerless inert micro-flags with no vanilla content caller).
- **AI engine (EventAI/BaseAI/dbscripts)**: 0 new gaps. Re-enumerated the FULL `EVENT_T_*`(0–42) /
  `ACTION_T_*`(0–64) / `SCRIPT_COMMAND_*`(0–55,200) tables vs `ai.rs`/`world.rs`; every type that content
  references is implemented, and every unimplemented type has **0 rows** in the live vanilla DB (the R10
  fill + 52/56 dbscript port are confirmed complete; the known data-blocks 19/30/33/46/49/50/55 re-verified
  0-row).
- **Globals/Server/Handlers**: 1 small gap (`reputation_reward_rate`, below). All 78 ObjectMgr `Load*`
  tables, 10 `WUPDATE_*` tasks, the 250-arm opcode dispatch, and every `config.rs` field re-verified
  ACCOUNTED (zero **behaviourally-meaningful** dead config knobs; opcode fall-throughs `warn`, none
  silently no-op). [**Corrected 2026-06-26** — see the re-coverage section below: after the
  `13b283e2` TOML-config restructure ~80 `config.rs` fields are parsed-but-unread, but all are
  idiom-rehomed intervals / hardcoded-default constants / admin-policy knobs that are faithful at
  their default, so the count stands at zero *behavioural* dead knobs, not zero unread fields.]

**GENUINE GAPS FOUND + BUILT this pass (all PORT, gate green throughout — clippy -D warnings, nextest 2584):**

Engine spell/aura aggregation gaps (commit `9688a328`; caster counts verified directly against the 1.12
`Spell.dbc`, not trusted from the sub-agent):
- **aura 143 `MOD_RESISTANCE_EXCLUSIVE` (40 casters)** — the single highest-impact find. Mark of the Wild
  (9885), Resistance Totems (8182/8185…), Paladin Resistance Auras (19888…), resistance potions/elixirs
  (3487…) all carry their resistance on aura **143**, which had **no handler** → every such buff granted
  **zero resistance**. Now folded into the resistance total as best-of (highest positive + lowest negative
  per school, the `bonusMax`/`malusMax` semantics) alongside the additive aura-22 pool, in both the
  paperdoll (`refresh_aura_modifiers`) and combat (`victim_resistance`) paths. (misc is a school *mask* —
  verified: MotW=126 all-magic, Frost Totem=16, Fire Totem=4 — armor/physical correctly excluded.)
- **effect 119 `APPLY_AREA_AURA_PET` (25 casters)** — Spirit Bond (19579), Hunter aspect group-shares
  (23759–23844), Soul Link (25228). The caster's controlled pet now shares the aura (mirrors the existing
  `APPLY_AREA_AURA_PARTY` arm, scoped to the pet).
- **auras 81/153 `SPLIT_DAMAGE_PCT/FLAT` (6 casters)** — Soul Link (30% pct), Blessing of Sacrifice
  (flat). Post-absorb damage redirect to the alive aura caster, flat-before-pct, under a re-entrancy guard
  (`damage_split_guard`) so the redirected hit bypasses the caster's absorb + re-split — the reference's
  `SPLIT_DAMAGE` damage-type bypass, idiomatically.
- **aura 92 `PREVENTS_FLEEING` (7 casters)** — Curse of Recklessness (704), Judgement of Justice (20184): a
  feared holder stands and fights instead of running.
- **aura 91 `MOD_DETECT_RANGE` (6 casters)** — Mind Soothe / Soothe Animal (all −10 yd): shrinks the
  creature's aggro reach so a player can slip past.

Content scripts (3 parallel worktree agents, integrated via cherry-pick):
- **`mob_aquementas`** (Tanaris 9453, quest "The Eastern Pillar" 2954) — commit `6c82e5ea`. Friendly→hostile
  faction flip, Frost Shock/Aqua Jet rotation, aggro yell, conditional Silver Totem reward grant. No new
  engine verb needed.
- **`event_wildhammer_message`** (Hinterlands scripted_event_id 8608) + **`spell_gammerita_turtle_camera`**
  (spell 11610 check-cast target guard) — commit `d523262d`. Added `EventCtx::flag_pvp` +
  `remove_pvp_active_cancel_auras`. **Correction:** Falstad is NPC **5635**, not 11992. **Text data-block:**
  the invaders-yell string −27 is absent from `vanilla.mangos_string`/`script_texts`/`dbscript_string` —
  the gameplay (PvP flag + aura strip) runs; the yell degrades to a logged warning (matches CMaNGOS when
  the string is absent).
- **Scourge Invasion camp-internals** (`scourge_invasion_mouth` 16995 + the `MinionspawnerAI` wave loop) —
  commit `c4297a9b`. Added `ScriptCtx::set_zone_weather` + `MapState::creature_by_entry_in_zone`. MouthAI:
  storm weather + opening/taunt/closing zone-yells on the urand(150s,1h) cadence wired into the zone-clear
  path; the minion-wave loop (camp-type spawn lists + 1-in-217 rare roll + 2-5s cadence) folded onto the
  Necrotic Shard. **Data-blocks (evidence-backed, not deferrals):** the dedicated spawner NPCs
  16306/16336/16338 have **0 DB spawns** and the finder→trap→spawner chain hinges on trap GOs
  181111/181155/181156 that **don't exist** in the DB (the upstream header itself flags them as
  never-sniffed placeholders) — so the wave runs on the shard rather than binding to a never-instantiated
  NPC. `scourge_invasion_necropolis`/`go_necropolis` need `SetActiveObjectState`/visibility-modifier model
  we don't have (the communique-timer belongs to the already-deferred outbound chain).

**Five smaller auras — RESOLVED (no "niche" dodge: reachable → ported; no-vanilla-caller → evidenced no-op).**
An earlier draft mislabelled these "niche/LOW/disproportionate" — that is a polish-label dodge. Each was
re-checked for reachability (DBC SkillLineAbility/Talent + EffectTriggerSpell + our DB + cmangos + vmangos)
and dispositioned as either a PORT or a *documented* deliberate no-op (the `SAFE_FALL` precedent):
- **aura 121 `EMPATHY`** (Beast Lore — 1462, triggered by the player cast 6792; SkillLineAbility 7273)
  → **PORTED** (commit on main): the holder carries `UNIT_DYNFLAG_SPECIALINFO` while inspected, so the
  hunter's tooltip reveals its stats. (Faithful-lite: the bit is broadcast to all viewers, not only the
  caster — the targeted special-info block is not modelled; noted in code.)
- **aura 160 `MOD_AOE_AVOIDANCE`** (Avoidance — 23198, triggered by pet passive 23647) → **PORTED**: folded
  into the holder's **miss chance against AoE spells** (the C++ `Unit::GetMissChance` term, gated on
  `is_area_of_effect_spell`) — not a flat damage cut. Reachable via every hunter/warlock pet.
- **aura 170 `DETECT_AMORE`** (26802) → **PORTED**: reachable in 1.12 via the "Love is in the Air" holiday
  Perfume/cologne items (e.g. item 21829 → spell 26802); sets `PLAYER_FIELD_BYTE2_DETECT_AMORE`.
- **aura 159 `NO_PVP_CREDIT`** → **generalized**: `award_honorable_kill` now checks the aura *type* (159)
  rather than only spell-id 2479 (behaviour identical for 1.12 data, faithful to `RewardHonor`).
- **aura 183 `MOD_CRITICAL_THREAT`** → **documented deliberate no-op WITH evidence** (the only faithful
  disposition — it has *no reachable vanilla caster*): the two `Spell.dbc` carriers are 12593
  "zzOLDArcane Subtlety" (`zzOLD`-deprecated; absent from SkillLineAbility/Talent + every world-DB caster
  table; nothing triggers it) and 28746 "Plagueheart" (TBC set bonus). cmangos itself comments the apply
  + proc handlers `// 183 ... only used in 28746`. Wiring a threat multiplier would be dead code; the
  provenance comment in `auras.rs` records this (matching the existing `SAFE_FALL` no-op). NOT a dodge.

**Other small gaps surfaced — also BUILT this pass (no deferrals; second engine/feature wave):**
- **Maps/Motion** — `ChaseMovementGenerator::Backpedal` + `FanOut` + the closeness/fanning timer (a meleeing
  mob steps back when you run through it; multiple attackers fan around a target instead of stacking).
  Player-visible, default-on for all non-world-boss creatures; the prior B6 sweep under-counted this one
  chase-repositioning cluster (chase() previously only ever aimed *toward* the target).
- **Globals** — `reputation_reward_rate` (`quest_rate`/`creature_rate`/`spell_rate`) loaded + applied by
  source (kill/quest/spell), mirroring `ReputationSpilloverStore`. 3 rows in our DB, all 1.0 → inert today
  but the unwired content hook is now wired (the self-admitted doc-comment hole is closed).
- **Social/economy** — auction search filters (quality/class/subclass/invtype + robe==chest equivalence +
  `usable` via CanUseItem/recipe-known, threaded through the MapCommand + SearchRow) and
  `HandleMailCreateTextItem` (letter→permanent-item, item 8383 carrying the mail's itemTextId). Both were
  sweep-report deferrals outside the #1–#66 numbering; both built with current infra. The auction work also
  fixed a **latent bug**: the default unfiltered AH search sends `0xFFFFFFFF` for quality, which the typed
  `wow_world_messages` parser rejected as an invalid `ItemQuality` → the whole packet failed to parse and
  the common case never reached the handler. Migrated to a wire-native parse (the `SET_FACTION_*` seam).

**Commits (all on `main`, gate green at each — clippy -D warnings, nextest 2607):** engine auras `9688a328`,
aquementas `6c82e5ea`, hinterlands `d523262d`, scourge `c4297a9b`, chase backpedal/fan-out `7cd690e1`,
reputation_reward_rate `5b37bcc1`, auction filters `bf117b15`, mail letter→item `e8485434`, integration fix
(migration renumber 0067→0068 vs a concurrent `0067_ai_playerbot_equip_cache` main merge + a scoped allow for
a pre-existing disabled debug probe). **DB note:** the dev DB has a stale `_sqlx_migrations` version-67 row
from the mail migration's pre-rename apply (the agent ran before the concurrent merge collided the number) —
harmless to a fresh DB (the renamed 0068 is idempotent) but the dev characters DB needs that row reconciled
before the next live run.

**HONESTY (coverage ≠ correctness):** this pass classifies *presence*, not behavioural faithfulness, and
none of the new code is live-client validated (the content unit tests assert constructors/constants because
`ScriptCtx` needs a live map). The ~80 prior build-out commits + this batch are the open behavioural-sweep
surface → route faithfulness to a `/parity-sweep` and the resistance/split-damage/area-aura-pet combat math
+ chase backpedal/fan-out repositioning to live validation. After this pass the symbol-level coverage
surface is **closed**: the five smaller auras above are now ported (121/160/170), generalized (159), or a
documented evidenced no-op (183 — no reachable vanilla caster). No item is left classified "niche".

# ★ FRESH GRANULAR RE-COVERAGE PASS (2026-06-26) — "find what was missed"

A 4th symbol-level coverage drill at current HEAD (`239039d2` at start), explicitly hunting for
behaviourally-meaningful C++ symbols the prior three passes (B1–B9 + the build-out + the two vmangos
cross-checks + the 2026-06-25 re-baseline) MISSED — neither provenance-tagged, nor sweep-reported, nor
a named deferral. A 7-agent read-only `parity-verifier` fleet (entities / spells+auras / AI+EventAI /
maps+motion+combat / globals+server+handlers / social+economy+peripherals / ScriptDevAI content), each
running the hardened four-gate confirmation (read the C++ → read the Rust → confirm reachability via
the live `vanilla` DB + `Spell.dbc` → check exemptions). The dispatcher re-verified every surviving gap
against the actual C++/Rust/DB before building it. **The port held up: 4 of 7 slices returned ZERO new
gaps; 2 slices surfaced genuine gaps (all BUILT); 1 was a doc-drift note.** Full gate green after every
integration (fmt / taplo / clippy --workspace -D warnings / check / nextest **2714** / doc-tests / typos
/ ast-grep).

## CLEAN under re-verification (0 new gaps)
- **Spells + auras** — re-enumerated the 130-entry `SpellEffects` dispatch + the 0–179 `SpellAuras`
  table into the Rust; every behavioural effect/aura resolves (the suspected RESURRECT 18/113 is
  intercepted in `land_spell::try_resurrect_offer`, not the unported-log arm; haste 9/138/140, spell
  crit 57/71, 163/178/179 all consumed). Only `122 MOD_OFFHAND_DAMAGE_PCT` has no consumer and it is
  already logged LOW. Surface genuinely closed.
- **AI engine (EventAI / BaseAI / dbscripts)** — the live `vanilla` histograms confirm the
  2026-06-25 re-baseline at HEAD: every DB-referenced `EVENT_T_`(32 distinct)/`ACTION_T_`(48
  distinct)/`SCRIPT_COMMAND_`(49 distinct) type has a wired Rust arm; every unimplemented type is
  0-row. No drift from new code/rows.
- **Maps / motion / combat** — combat math, all movement generators, threat, and map-broadcast all
  ACCOUNTED. Two candidates chased to ground and cleared: per-waypoint `waittime`/`orientation` on
  `creature_movement` patrols (genuinely absent + reachable, but an already-ledgered M4.k1 deferral),
  and attacker-side armor penetration (the TBC armor-pen-rating path, no vanilla caster — the real
  vanilla armor debuffs ride victim aura-22, already folded in).
- **Social / economy / peripherals** — independent re-enumeration of the full `Handle*` opcode surface
  across 17 subsystems; every handler dispatched (two name-grep misses — `HandleRequestPartyMemberStats`,
  `HandleGroupUninviteGuid` — are present under idiom names). Manager-level auction/mail/loot/social/rep
  logic verified; GameEvent side-effects + pools reachable & wired. Only already-named deferrals remain.

## DOC-DRIFT (not a code gap)
- **Globals** — the "0 dead config knobs remaining" claim is stale after the `13b283e2` TOML-config
  restructure: ~80 `config.rs` fields are now parsed-but-unread. All are idiom-rehomed update intervals,
  hardcoded-default constants/rates, or admin/security/realm-policy knobs that are faithful at their
  default value — **0 behavioural dead knobs.** The headline claim above is corrected in place.

## GENUINE NEW GAPS FOUND + BUILT (the prior passes missed these)

### Entities — physical `+hit%` (`SPELL_AURA_MOD_HIT_CHANCE`, aura 54) — MAJOR (commit `299f5932`)
`Unit::CalculateEffectiveMissChance` closes with `chance -= GetHitChance(attType)`, sourced solely
from `Player::UpdateWeaponHitChances`' sum of aura-54 holders (weapon-neutral `EquippedItemClass==-1`,
or weapon-fit). The Rust hit table (`combat::MeleeSide`/`avoidance`) had every avoidance term but **no
attacker-hit term**, so the vanilla raiding "hit cap" stat — **73 `Spell.dbc` carriers / ~199
equippable items** (Lionheart Helm, Truestrike Shoulders, Felstriker, talent Precision…) — was
**inert for every physical attack** (white swings AND Sinister Strike / Mortal Strike / Aimed Shot,
which route through `roll_ability_hit`). Only the magic path (aura 55) applied +hit. **Built:**
`MeleeSide::attacker_hit`, filled by `attacker_weapon_hit` (weapon-fit-filtered, reusing
`item_fits_spell_requirements`), subtracted in `avoidance`; players only (creatures never populate
`m_modWeaponHitChance`). Auras 184/185 (`MOD_ATTACKER_MELEE/RANGED_HIT_CHANCE`) = 0 / TBC-only casters,
evidenced no-ops. **The structural twin of the aura-143 resistance find** — reachable only via endgame
items the ≤12-spell audit deliberately excluded, so never wired and never logged in #1–#66.

### ScriptDevAI content — 5 reachable scripts + 1 mis-wired trigger (all DB-confirmed)
- **`npc_mikhail` (4963) — MAJOR (commit `e7ea7a58`).** Quest 1249 ("The Missing Diplomat" pt11) is
  accepted from Mikhail, who pokes the separate escortee Slim (4962) into starting. The port put
  `on_quest_accept` on Slim, but the dispatch only reaches the **giver** — so the whole ported
  `TapokeSlimJahnAi` chase was **dead code** (DB: 1249 giver=4963, no `dbscripts_on_quest_start` row,
  4963's ScriptName `npc_mikhail` unregistered). Built `MikhailAi` + the cross-creature
  `ScriptCtx::send_start_escort` verb; moved Slim's death-prevention to the ambush waypoint.
- **`go_omen_cluster` + `TYPE_OMEN` (commit `e9623eb9`).** The Lunar Festival "Omen" world-boss
  encounter was explicitly deferred in `world_kalimdor.rs`. Reachable: game_event 7 (Lunar Festival),
  GO 180859×2 gated to it, Omen 15467 / Minion 15466 templates present. Built the GO-use handler + the
  full `TYPE_OMEN` map-script lifecycle (rocket tally → minion coin-flip → summon → post-death Moonlight
  credit → reset). New world-core surface: `MapEffect::CreatureDeathCast` (a triggered self-cast that
  fires from a corpse — Omen's 5 s-post-death Moonlight) + `EventCtx::object_was_summoned` (so an
  Engineering-crafted launcher of the same entry doesn't start the boss). (Fixed one flaky agent test
  that asserted a deterministic outcome of the faithful 50% minion coin-flip.)
- **`go_covert_ops` (GO 19590) (commit `66925766`).** The Stonetalon Venture Co. Wagon Trap — on loot-
  state-change it calls nearby Venture Co. NPCs (3988/3989/3991/3999/4004) to the wagon, then sends them
  home after 45 s. Built `CovertOpsTrap` + the trigger chain: new `GameObjectScript::on_loot_state_change`
  hook, `MapState::spring_trap_object` (dbscript ACTIVATE_OBJECT-on-TRAP), `evade_creature_home`, and
  GoSpawnCtx crew-collect/move verbs.
- **`npc_felhound_tracker` (8668) (commit `9add00ac`).** Azsharite crystal-finder pet — on the owner's
  `/roar` while on quest 3602 it runs to the nearest uncollected crystal GO. Reachable (Fel Orb 10831 →
  spell 12851 → pet 8668; crystals 152620/152621×9). Built reusing the existing snufflenose-gopher
  pattern; **no new world-core verbs**.
- **`at_sentry_point` (areatrigger 302) (commit `4f357eab`).** Teleports Archmage Tervosh into Sentry
  Point for a player on The Missing Diplomat pt14 (1265), with a guard salute. The verifier wrongly
  called it infra-blocked ("no `areatrigger_scripts` table") — the binding lives in `scripted_areatrigger`
  (AT 302) and the AT-script dispatch infra already exists. Built `SentryPoint` + two thin `EventCtx`
  verbs (`set_creature_facing_to`, `creature_emote`).
- **`go_lightning` (GO 183356) (commit `d595e6c4`).** The Theatric Lightning gameobject flashes a custom
  animation on a random 2–5 s loop while spawned (the port only despawned it on Maws's death). Built
  `GoLightning` reusing the `GoSpawnCtx` timer + `send_custom_anim`.

## HONESTY
Coverage classifies presence, not behavioural faithfulness — the new content is not live-client
validated (content unit tests assert constructors/constants; `ScriptCtx` needs a live map). The
aura-54 combat-math change and the new scripts route to a `/parity-sweep` + live validation. After this
pass the symbol-level surface is **closed again**: the entities `+hit%` thread and the six content
scripts above were the only genuine misses; the rest of the tree re-verified clean or already-tracked.
