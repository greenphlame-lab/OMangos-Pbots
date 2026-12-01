# Parity sweep worklist

> **Historical.** This file stopped tracking the campaign partway through and disagrees
> with the reports it describes. Live status is `BURNDOWN.tsv` (`just parity-burndown`);
> `just parity-check` fails when the two disagree. Kept for the batch provenance.

Baseline oracle: `2137d9922e543a2d45e4215be7b2108aab83bd0e` (verified == CPP_ROOT HEAD).
Format: `unit | area | baseline | status | report`

## Batch 1 (dispatched 2026-06-14) — combat/spell math, wire layout, recent economy

unit | area | baseline | status | report
---|---|---|---|---
combat__Unit_RollMeleeOutcome | combat | 2137d99 | done | combat__Unit_RollMeleeOutcome.md
combat__Unit_CalculateMeleeDamage | combat | 2137d99 | done | combat__Unit_CalculateMeleeDamage.md
spells__SpellEffects_damage_heal | spells | 2137d99 | done | spells__SpellEffects_damage_heal.md
auras__SpellAuras_periodic | auras | 2137d99 | done | auras__SpellAuras_periodic.md
wire__MovementInfo | protocol | 2137d99 | done | wire__MovementInfo.md
spells__Spell_CheckCast | spells | 2137d99 | done | spells__Spell_CheckCast.md
spells__SpellMgr_proc | spells | 2137d99 | done | spells__SpellMgr_proc.md
combat__ThreatManager | threat | 2137d99 | done | combat__ThreatManager.md
loot__LootMgr_shared | loot | 2137d99 | done | loot__LootMgr_shared.md
combat__Formulas_xp | combat | 2137d99 | done | combat__Formulas_xp.md
mail__MailHandler | mail | 2137d99 | done | mail__MailHandler.md
auction__AuctionHouseMgr | auction | 2137d99 | done | auction__AuctionHouseMgr.md
conditions__Conditions | conditions | 2137d99 | done | conditions__Conditions.md
spells__Unit_SpellHitResult | spells | 2137d99 | done | spells__Unit_SpellHitResult.md
quests__QuestHandler | quests | 2137d99 | done | quests__QuestHandler.md

## Batch 2 (dispatched 2026-06-14) — un-swept core gameplay (effects, aura handlers, damage/swing, movement, stats)

unit | area | baseline | status | report
---|---|---|---|---
spells__SpellEffects_misc | spells | 2137d99 | DIVERGENT (4 min) | spells__SpellEffects_misc.md
auras__SpellAuras_handlers | auras | 2137d99 | DIVERGENT (1 maj/1 min) | auras__SpellAuras_handlers.md
combat__Unit_DealDamage | combat | 2137d99 | DIVERGENT (4 maj/3 min) | combat__Unit_DealDamage.md
combat__Unit_AttackerStateUpdate | combat | 2137d99 | DIVERGENT (4 maj/4 min) | combat__Unit_AttackerStateUpdate.md
movement__MovementHandler | movement | 2137d99 | DIVERGENT (2 maj/2 min) | movement__MovementHandler.md
entities__Player_UpdateStats | entities | 2137d99 | DIVERGENT (1 maj) | entities__Player_UpdateStats.md

## Batch 3 (dispatched 2026-06-14) — spell targeting/lifecycle, environmental, inventory, quest logic

unit | area | baseline | status | report
---|---|---|---|---
spells__Spell_targeting | spells | 2137d99 | PARITY (2 min) | spells__Spell_targeting.md
spells__Spell_lifecycle | spells | 2137d99 | FIXED (F1–F4; F5 TakeAmmo infra-blocked) | spells__Spell_lifecycle.md
combat__Player_environmental | combat | 2137d99 | FIXED (F1/F2 ported) | combat__Player_environmental.md
inventory__Player_storage | inventory | 2137d99 | FIXED (F1–F7; CMSG_SPLIT_ITEM deferred) | inventory__Player_storage.md
quests__Player_quest | quests | 2137d99 | FIXED (F1–F6; rep rate/spillover noted) | quests__Player_quest.md

## Batch 4 (dispatched 2026-06-14) — un-swept core subsystems (GO/AI/dbscripts/linking/pools/events/worldstate/chat/npc/groups/guilds/trade/petition/auth/character)

unit | area | baseline | status | report
---|---|---|---|---
gameobject__GameObject_Use | gameobject | 2137d99 | FIXED (6/6) | gameobject__GameObject_Use.md
ai__CreatureEventAI | ai | 2137d99 | FIXED (6/6) | ai__CreatureEventAI.md
ai__ScriptMgr_dbscripts | ai | 2137d99 | FIXED (11/11) | ai__ScriptMgr_dbscripts.md
linking__CreatureLinkingMgr | linking | 2137d99 | FIXED (6/6) | linking__CreatureLinkingMgr.md
pools__PoolManager | pools | 2137d99 | PARITY | pools__PoolManager.md
game_events__GameEventMgr | game_events | 2137d99 | FIXED (3/3) | game_events__GameEventMgr.md
world_state__WorldState | world_state | 2137d99 | FIXED (6/6; caravan-GO placement data-blocked, teleport INIT follow-up) | world_state__WorldState.md
chat__ChatHandler | chat | 2137d99 | FIXED (6/6) | chat__ChatHandler.md
npc__NPCHandler | npc | 2137d99 | FIXED (6/6) | npc__NPCHandler.md
groups__Group | groups | 2137d99 | FIXED (6/6) | groups__Group.md
guilds__Guild | guilds | 2137d99 | FIXED (6/6) | guilds__Guild.md
trade__TradeHandler | trade | 2137d99 | FIXED (4/4; runtime is-bound bit needs schema) | trade__TradeHandler.md
petition__PetitionsHandler | petition | 2137d99 | FIXED (5/5; offline-owner sign gate follow-up) | petition__PetitionsHandler.md
auth__AuthSocket | auth | 2137d99 | FIXED (7/7) | auth__AuthSocket.md
character__CharacterHandler | character | 2137d99 | FIXED (8/8; F1 CHAR_ENUM client re-verify flagged) | character__CharacterHandler.md

## Batch 5 (dispatched 2026-06-15) — remaining spell-effect / aura-handler / proc / damage-bonus math (M4I-risky, un-swept)

unit | area | baseline | status | report
---|---|---|---|---
spells__SpellEffects_summon_teleport | spells | 2137d99 | FIXED (4/4; ammo z-nudge cosmetic note) | spells__SpellEffects_summon_teleport.md
spells__SpellEffects_item_enchant | spells | 2137d99 | PARITY (2 min) | spells__SpellEffects_item_enchant.md
spells__SpellEffects_dispel_threat | spells | 2137d99 | FIXED (3/3) | spells__SpellEffects_dispel_threat.md
auras__SpellAuras_stat_mods | auras | 2137d99 | FIXED (2/2; F2 wand-gate via aura-book flag) | auras__SpellAuras_stat_mods.md
auras__SpellAuras_control | auras | 2137d99 | FIXED (5/5; Furor proc unmodeled) | auras__SpellAuras_control.md
auras__SpellAuras_immunity_misc | auras | 2137d99 | FIXED (5/5) | auras__SpellAuras_immunity_misc.md
spells__UnitAuraProcHandler | spells | 2137d99 | PARITY | spells__UnitAuraProcHandler.md
combat__Unit_SpellDamageBonus | combat | 2137d99 | FIXED (6/6; creature rank scaler config-latent) | combat__Unit_SpellDamageBonus.md
combat__Unit_MeleeDamageBonus | combat | 2137d99 | FIXED (4/4) | combat__Unit_MeleeDamageBonus.md
combat__Unit_SpellCrit | combat | 2137d99 | FIXED (2/2 + CANT_CRIT/ignore-mods/wand gates) | combat__Unit_SpellCrit.md
spells__Spell_cast_cost | spells | 2137d99 | FIXED (5/5; GCD RTT-subtract unplumbed) | spells__Spell_cast_cost.md
spells__Spell_prepare_finish | spells | 2137d99 | FIXED (3/3; bow/gun PLAYER_AMMO_ID needs ammo state) | spells__Spell_prepare_finish.md
spells__SpellMgr_bonus_coeff | spells | 2137d99 | FIXED (4/4; coeff imported via migration 0002) | spells__SpellMgr_bonus_coeff.md
entities__Creature_stats | entities | 2137d99 | FIXED (4/5; F5 rank-rate config-latent) | entities__Creature_stats.md
combat__Unit_stat_modifiers | combat | 2137d99 | FIXED (4/4) | combat__Unit_stat_modifiers.md

## Batch 6 (dispatched 2026-06-15) — un-swept core: damage absorb/resist, aura stacking, cast pipeline, movement generators, pets/totems, reputation, item durability, GO construction, spell chains, creature AI, transports, DBC, visibility

unit | area | baseline | status | report
---|---|---|---|---
combat__Unit_CalcAbsorbResist | combat | 2137d99 | FIXED (F1 DoT resist + F4 binary 0.1×, F2 combat-log absorb; F3 int-trunc + F5/F6 high-level edges remain) | combat__Unit_CalcAbsorbResist.md
auras__SpellAuraHolder | auras | 2137d99 | FIXED (F2 caster adoption; F1 StackAmount needs SpellTemplate field+data, F3/F4 need spell-group/chain tables — remain) | auras__SpellAuraHolder.md
spells__Spell_cast_pipeline | spells | 2137d99 | FIXED (F1 school-immune → SPELL_GO IMMUNE2 miss-list; F2 all-avoided-AoE + F3 discount-power-on-miss + F4 cancels-auto-attack data-dependent minors remain; F5 is a no-op non-issue) | spells__Spell_cast_pipeline.md
spells__SpellMgr_chains_groups | spells | 2137d99 | FIXED (F3 prev-rank back-fill; F1 positivity needs SpellTargetInfoTable port, F2 spell_learn_spell loader, F4 chain cols — remain) | spells__SpellMgr_chains_groups.md
maps__visibility | maps | 2137d99 | FIXED (F1 Menethil root cause + F2 distance gate; F3/F6 KNOWN-deferred, F4/F5 over-show minors remain) | maps__visibility.md
movement__ChasePointFollow | movement | 2137d99 | FIXED (F1 run-speed chase spline + F2 combined-combat-reach stop/melee window; F3 follow-repath minor + F4 backpedal/fan polish remain) | movement__ChasePointFollow.md
movement__RandomWaypointFleeHome | movement | 2137d99 | FIXED (F1–F5: wander bursts, confused radius/cadence, run-speed flee+evade, >150yd home despawn) | movement__RandomWaypointFleeHome.md
ai__CreatureAI_base | ai | 2137d99 | FIXED (F1 combined-reach melee window incl. victim-switch + F2 player-priority override + F3 deterministic ties; F1 moving-leeway/3D-player reach + F4 tick-granularity remain) | ai__CreatureAI_base.md
ai__TotemAI_PetAI | ai | 2137d99 | FIXED (F1 totem nearest-attackable scan + F4 pet assist incl. players + F5 aggressive proximity + F6 fight-back-when-attacked; F2/F3/F7/F8 minors remain) | ai__TotemAI_PetAI.md
entities__Pet | entities | 2137d99 | FIXED (F1 pet_levelstats scaling — health/mana/armor/str via Pet::InitStatsForLevel for summon+hunter pets; F2 pet XP/level + F3 happiness band remain as own subsystems) | entities__Pet.md
reputation__ReputationMgr | reputation | 2137d99 | FIXED (F1 on-kill rep + F2 cap/floor clamp + F3 At-War core: migration 0030 flags column, auto-toggle on rank change, INITIALIZE_FACTIONS overlay, persistence; F3 manual toggle = wire-crate opcode migration [gtker model structurally wrong], F4 inactive/F5 forced-reaction ride it, F6 rate config) | reputation__ReputationMgr.md
entities__Item_durability_dynamic | entities | 2137d99 | DIVERGENT (1 maj/4 min) | entities__Item_durability_dynamic.md
entities__GameObject_construct | entities | 2137d99 | FIXED (F1 dyn-flags + F3 hunter-trap radius + F2 gameobject_addon state/animprogress override — all closed) | entities__GameObject_construct.md
transports__Transports | transports | 2137d99 | PARITY (2 min) | transports__Transports.md
dbc__DBCStores | dbc | 2137d99 | PARITY (2 min) | dbc__DBCStores.md

## Batch 7 (dispatched 2026-06-15) — un-swept partial rows: death/corpse, social (friends/ignore, who/inspect), duels, Item.cpp core

unit | area | baseline | status | report
---|---|---|---|---
death__Player_Corpse | death | 2137d99 | FIXED (F1 reclaim-delay gate + F2 6-min auto-release + F3 spirit-healer carried-item durability; F4 ghost-vs-living mob visibility remains) | death__Player_Corpse.md

## Batch 8 (dispatched 2026-06-15) — un-swept implemented subsystems: chat channels, taxi/flight, player regen, Spell::FillTargetMap, bank

unit | area | baseline | status | report
---|---|---|---|---
channels__Channel | channels | 2137d99 | FIXED (F4 ignore filtering; F1 substring-match / F2 name-truncate / F3 guild-recruitment-gate marginal, F5 is an upstream-bug improvement kept) | channels__Channel.md
taxi__Taxi | taxi | 2137d99 | PARITY (2 min — anti-cheat hardening / single-team mount fallback, low value) | taxi__Taxi.md
entities__Player_regen | entities | 2137d99 | FIXED (F1 sitting ×1.5 + F2 FSR partial spirit + F3 interrupt-regen rage hold + F4 power-regen-percent — all closed) | entities__Player_regen.md
spells__Spell_FillTargetMap | spells | 2137d99 | FIXED (F1 chain targets + F2 3D membership + F3 max-range fallback + F4 pad gate — all closed) | spells__Spell_FillTargetMap.md
inventory__Bank | inventory | 2137d99 | DIVERGENT (0 maj/2 min) — BagFamily placement order + single-destination deposit are the project-wide move-pipeline simplification, not bank-specific | inventory__Bank.md
social__SocialMgr_friends_ignore | social | 2137d99 | FIXED (F1 ignore-list send + F2 offline name resolve + F3 caps + F4 AFK/DND; F5 FRIEND_STATUS online block needs a client capture) | social__SocialMgr_friends_ignore.md
social__Misc_who_inspect | social | 2137d99 | FIXED (F1 SMSG_WHO hand-serialized to the 6-field oracle row + F2 /who filters+GM gate + F3 stand-state validation+ANIM_CANCELS + F4 sheath validation + F8 taxi area-trigger skip; F5 sel-rep-vis / F6 played-time / F7 toggle-pvp queued) | social__Misc_who_inspect.md
duel__DuelHandler | duel | 2137d99 | FIXED (F1 strip opponent debuffs + clear combo + stop pets; F2 countdown-logout winner packet minor remains) | duel__DuelHandler.md
entities__Item | entities | 2137d99 | FIXED (F1 perm enchant in create-block + visible-item glow; F2 temp-enchant/PROP slots + F3 golden test remain) | entities__Item.md
entities__Item_durability_dynamic | entities | 2137d99 | FIXED (F1 Item::UpdateDuration — time-limited items now expire; migration 0029 item_instance.duration + lazy tick + logout persist; F2/F3 per-instance soulbound/charges = same item_instance schema, follow-up) | entities__Item_durability_dynamic.md

## Batch 9 (dispatched 2026-06-15) — un-swept implemented units: MoveSpline, Creature entity, Unit movement/speed, gather/skin/pickpocket loot, GO types

unit | area | baseline | status | report
---|---|---|---|---
movement__MoveSpline | movement | 2137d99 | FIXED (F1 Runmode flag on every ground monster move + test; F2/F3 sub-frame duration deltas remain) | movement__MoveSpline.md
entities__Creature | entities | 2137d99 | FIXED (F1 regeneratestats gates evade full-heal; F2 CREATURE_EXTRA_FLAG_INVISIBLE hides triggers from non-GM; F3 morph unit_flags unobservable — acknowledged) | entities__Creature.md
entities__Unit_movement_speed | entities | 2137d99 | FIXED (F1 live run speed in create block; F2 turn_rate 3.141594 ULP; F3 speed-rate 0.01 floor) | entities__Unit_movement_speed.md
loot__gather_skin_pickpocket | loot | 2137d99 | FIXED (F1 orange-band gather/lockpick failure roll; F2 skinning credits herbalism/mining via creaturetypeflags) | loot__gather_skin_pickpocket.md
gameobject__types | gameobject | 2137d99 | FIXED (F1 SPELLCASTER; F2 SUMMONING_RITUAL subsystem; F3 MEETINGSTONE; F4 CAMERA; F5 GENERIC despawn) | gameobject__types.md

## Batch 10 (dispatched 2026-06-15) — un-swept slices: shapeshift/mount auras, charm/possess/fear, SpellMgr positivity, energize effects, Unit combat-state/power, mount, item-use, PvP flagging, MiscHandler

unit | area | baseline | status | report
---|---|---|---|---
auras__SpellAuras_shapeshift_mount | auras | 2137d99 | DIVERGENT (0 maj/4: shapeshift PARITY; MOUNTED/WATER_BREATHING/STALKED absent, all >L12 no-consumer) | auras__SpellAuras_shapeshift_mount.md
auras__SpellAuras_charm_possess_fear | auras | 2137d99 | FIXED — ALL findings (F1 Charm/Possess/PossessPet; F2 Feign Death; F3 fear/confuse threat-suppression; F4 server-driven fear/confuse player movement [player_cc flee/stagger leg loop]) | auras__SpellAuras_charm_possess_fear.md
spells__SpellMgr_positivity | spells | 2137d99 | FIXED (F1 IsPositiveSpell port — aura-only debuffs now negative + unit test; closes batch-6 chains_groups F1) | spells__SpellMgr_positivity.md
spells__SpellEffects_apply_energize | spells | 2137d99 | FIXED (F1 EffectEnergize EffectMiscValue power-type gate; leech/drain/persistent-AA deferred no-consumer) | spells__SpellEffects_apply_energize.md
combat__Unit_target_selection | combat | 2137d99 | FIXED (F1 player OOC combat timer pve15s/pvp5s; F2 UNIT_FLAG_IN_COMBAT on creatures AND players [player unit-flags word now stored]; F3 pet/guardian pulls owner into combat; F4 empty-threat evade via Feign Death. F5 attack-swing-cancel cosmetic remains) | combat__Unit_target_selection.md
combat__Unit_power | combat | 2137d99 | FIXED (F1 periodic creature OOC regen tick; F2 energize misc-value folded into apply_energize fix) | combat__Unit_power.md
entities__Unit_mount | entities | 2137d99 | MISSING/ACK (4 min — player mounts >L12 no-consumer; creature addon mount PARITY) | entities__Unit_mount.md
entities__Player_item_use | entities | 2137d99 | FIXED (F1 ON_EQUIP spell auras applied/removed via per-player reconcile on gear change + login; on-use path faithful; equipped-only-use gate minor remains) | entities__Player_item_use.md
entities__Player_pvp_flagging | entities | 2137d99 | FIXED (F1 — full PvP-flag subsystem built: PvpInfo + UpdatePvP/UpdatePvPContested + SetPvP/SetPvPContested + 5min/30s drop timers; combat-engage edge, .pvp toggle, enemy-capital zone edge, teleport/GM clear edges) | entities__Player_pvp_flagging.md
handlers__MiscHandler | handlers | 2137d99 | FIXED — ALL (F1 20s deferred logout timer; F2 resurrect-spell offer + CMSG_RESURRECT_RESPONSE revive; F3 CMSG_TOGGLE_PVP; F4 UNIT_FIELD_TARGET; F5 CMSG_LOGOUT_CANCEL + ACK; F6 action-button type-gate) | handlers__MiscHandler.md

## Batch 11 (dispatched 2026-06-15) — un-swept opcode-handler dispatch layers (query/item/spell/pet/combat handlers)

unit | area | baseline | status | report
---|---|---|---|---
handlers__QueryHandler | handlers | 2137d99 | FIXED (F2 PetSpellDataId + F3 Civilian + F1 CMSG_PAGE_TEXT_QUERY page chains; F5 name-Unknown = corrupt-DB edge [absent-row returns None, matches C++ early-return], F4 instance-latent, F6 Spell.dbc-store) | handlers__QueryHandler.md
handlers__ItemHandler | handlers | 2137d99 | FIXED (F3 CanUseItem gate; F2 WRAP_ITEM + F1 OPEN_ITEM gift wrap/unwrap [migration 0031] + F1 container-loot + F4 item_required_target gate + F6 ITEM_NAME_QUERY/READ_ITEM; F6 SET_AMMO/AUTOEQUIP_ITEM_SLOT [need ammo/equip state] + F5 in-trade/bind-on-use minors remain) | handlers__ItemHandler.md
handlers__SpellHandler | handlers | 2137d99 | FIXED (F1 passive-cast reject + F4 cancel-aura channel-interrupt; F5 SELF_RES/F8 cancel-split queued, F4-area-aura/F2/F3 need spell-chain/target tables) | handlers__SpellHandler.md
handlers__PetHandler | handlers | 2137d99 | FIXED (F1/F2/F3/F4/F5/F7/F8; F6 RENAME + F9 PET_CAST_SPELL M7-adjacent) | handlers__PetHandler.md
handlers__CombatHandler | handlers | 2137d99 | FIXED (F1 friendly-fire gate + F2 target-switch + F5 UNLEARN_SKILL [via SkillHandler]; F3 sheath-virtual-items queued) | handlers__CombatHandler.md

## Batch 12 (dispatched 2026-06-16) — un-swept opcode-handler dispatch layers (skill/loot/group/guild handlers)

unit | area | baseline | status | report
---|---|---|---|---
handlers__SkillHandler | handlers | 2137d99 | FIXED (F1 CMSG_UNLEARN_SKILL + F2 MSG_TALENT_WIPE_CONFIRM/resetTalents [migration 0032]; F3 pet talent-aura refresh = no-consumer) | handlers__SkillHandler.md
handlers__LootHandler | handlers | 2137d99 | FIXED — ALL (F1 loot preconditions: stand/stun/stealth-break/cast-interrupt; F3 autostore not-found error; F4 gathering-vein refill + partial-chest 5-min despawn; F2 master-give LOOT_ERROR feedback. Only fishing-hole GO type 25 — unmodeled type — out of scope) | handlers__LootHandler.md
handlers__GroupHandler | handlers | 2137d99 | FIXED (F1–F8: random-roll/assistant/minimap-ping/swap-subgroup wired; raid-target+ready-check leader/assistant gates; raid-convert floor; invite ignore/pending/perm gates) | handlers__GroupHandler.md
handlers__GuildHandler | handlers | 2137d99 | FIXED (F1 rank-admin command-result toasts; F2 cross-faction-accept-by-leader-race = redundant edge, documented) | handlers__GuildHandler.md

## Batch 13 (dispatched 2026-06-16) — recently-built-but-unaudited ported subsystems (weather/addons/cinematics/GM tickets)

unit | area | baseline | status | report
---|---|---|---|---
weather__Weather | weather | 2137d99 | FIXED (F1 SetWeather/permanent-weather + .wchange GM cmd [WeatherZone::set + permanent freeze + WeatherType::from_u32 + MapTask::set_weather]; F2 broadcast/short-circuit semantics folded in; generation math/wire/season all PARITY) | weather__Weather.md
addons__AddonHandler | addons | 2137d99 | FIXED (F1 wrong stock-addon CRC 0x1c776d01→0x4C1C776D — every login flagged stock addons modified; F3 golden byte test; F2 unk1=1 kept legacy-faithful, Anticheat live path is do-not-port) | addons__AddonHandler.md
cinematic__Cinematic | cinematic | 2137d99 | PARITY (per-race ChrRaces.CinematicSequence id, SMSG_TRIGGER_CINEMATIC u32, first-login-only flag, no-op CMSG ack all faithful; camera-path follow genuinely M2-data-blocked; fixed only a doc-comment paste artifact) | cinematic__Cinematic.md
gmticket__GMTicketHandler | gmticket | 2137d99 | FIXED (F1 5s per-session squelch timer; F2 oldest-ticket queue-stat floats = -1 unpopulated [stats only refresh on GM close, out of scope]; F3 >255-byte message rejected before DB; F4 golden tests + pure build_get_ticket_body) | gmticket__GMTicketHandler.md

## Batch 14 (dispatched 2026-06-16) — un-swept ported PvP/social core managers (honor formulas, LFG meeting-stone, Outdoor PvP, Group core, Guild core)

unit | area | baseline | status | report
---|---|---|---|---
honor__Formulas | honor | 2137d99 | FIXED (282c724) — F1 MinHonorKills standings gate; F2 integer group-split truncation; F3 negative-rank bar byte + int8 wrap; F4 pvp_credit_body golden test. Noted: live lifetime_hk + maintenance this_week_kills double-count (out of scope, unaudited) | honor__Formulas.md
lfg__LFGMgr | lfg | 2137d99 | PARITY — classic meeting-stone queue/matcher/wire all faithful; offlinePlayers omission proven equivalent | lfg__LFGMgr.md
outdoor_pvp__OutdoorPvP | outdoor_pvp | 2137d99 | FIXED (17bc7d7) — F1 CanUseCapturePoint eligibility (pvp-flag/stealth/taxi/GM); F2 EP eventHandled gate (report's Eastwall direction was inverted; matches ProcessCaptureEvent); F3 EP defense message; F4 SI GM exclusion | outdoor_pvp__OutdoorPvP.md
groups__Group | groups | 2137d99 | FIXED (8831280) — F1 raid subgroup 5-cap gate + first-free-subgroup placement; F2 subgroup-change leader-or-assistant. L&T main-tank/assistant + icon persistence still untracked (not in numbered findings) | groups__Group.md
guilds__Guild | guilds | 2137d99 | FIXED (d735cde) — F1 SMSG_GUILD_EVENT trailing guid (raw lane, CMaNGOS oracle); F2 CheckGuildStructure leader repair; F3 guild-event golden tests | guilds__Guild.md

## Batch 15 (dispatched 2026-06-16) — Player progression & gear (skills, talents+spellmods, item/gear+enchant stat application, spellbook, money)

unit | area | baseline | status | report
---|---|---|---|---
entities__Player_skills | entities | 2137d99 | FIXED (f39600f) — F1 fist/spear weapon-skill lines (162/253); F2 update_skills_for_level on ding (weapon/defense/poisons/lockpicking → level×5); F3 fishing step counter (special-skillup) | entities__Player_skills.md
entities__Player_talents | entities | 2137d99 | FIXED (1cdf5c2) — F1 IGNORE_CASTER_MODIFIERS early-out; F2 spell_duration_is_infinite gate on SPELLMOD_DURATION; F3 free overspend reset (reset_talents `free` flag) | entities__Player_talents.md
entities__Player_item_bonuses | entities | 2137d99 | FIXED (a07698a) — F1/F2 flat item/enchant +Health/+Mana via GearBonus → recompute_max_vitals; F4 arg-0 resistance enchant → armor in victim_armor; F3 totem-type documented no-consumer (Rockbiter rides TYPE_DAMAGE in 1.12) | entities__Player_item_bonuses.md
spells__Player_spellbook | spells | 2137d99 | FIXED (42373ed + cb3b400) — F1/F4 disabled_spells set (superseded ranks inactive + persisted + filtered from INITIAL_SPELLS); F2 removeSpell higher-rank cascade + prev-rank reactivation; F3 SpellLearnSpell map NOW PORTED (cb3b400 — the table has 9 classic-db rows; earlier "data-absent" claim was wrong, the server just never loaded it) | spells__Player_spellbook.md
entities__Player_money | entities | 2137d99 | FIXED (3fcee12) — F1 entities::modify_money clamps all 5 add sites at MAX_MONEY_AMOUNT (0x7FFFFFFE) | entities__Player_money.md

## Batch 16 (dispatched 2026-06-16) — un-swept spell-effect families + NPC-interaction logic + teleport

unit | area | baseline | status | report
---|---|---|---|---
spells__SpellEffects_weapon_damage | spells | 2137d99 | FIXED (a43fb45 + f0704c8) — F1 armor reduction; F2 MeleeDamageBonusDone/Taken; F4 Ambush 250%; F5 TOTAL_PCT on flat bonus; F6 DmgClass gate. F3 off-hand/ranged selection BLOCKED — ranged half needs ranged-weapon damage modeling (no hunters yet); off-hand-required rare/absent in 1.12 | spells__SpellEffects_weapon_damage.md
spells__SpellEffects_trigger_script | spells | 2137d99 | FIXED (3dcd72f + 93da2ca) — F1 TRIGGER_MISSILE(32) executor; F2 EffectDummy DB-script tail; F3 IsSpellRequireTarget gate (ported IsUnitTargetTarget) | spells__SpellEffects_trigger_script.md
npc__gossip_trainer | npc | 2137d99 | FIXED (52b6e56 + 34931cf) — F1 rep-discount PvP-rank tier (honor visualRank>=3 + dbc::is_friendly); F2 first-discovery flight-master window; F3 GM "(GM ON)" condition-bypass | npc__gossip_trainer.md
npc__vendor | npc | 2137d99 | FIXED (91d7389) — F1 item spell-charges sell multiplier (spellid_1/spellcharges_1 in ItemInfo, prorated sale). F2 in-slot equip-bag BLOCKED — container-storage scoped, tracked | npc__vendor.md
entities__Player_teleport | entities | 2137d99 | FIXED (197b4e3) — F1 far teleport carries auras (load_stored_auras); F2 near teleport combat-stop (extracted combat_stop); F3 near teleport observer blink; F4 HasCharmer gate | entities__Player_teleport.md

## Batch 17 (dispatched 2026-06-16) — persistence completeness + the per-tick update driver

unit | area | baseline | status | report
---|---|---|---|---
combat__Unit_update_tick | combat | 2137d99 | PARITY — the 500ms map-task tick drives aura expiry/periodic ticks, swing timers, power regen (2s/5s), creature OOC regen (5s), combat OOC reset (15s/5s), reactives — all on absolute Instant deadlines; faithful within one tick | combat__Unit_update_tick.md
entities__Player_save_load | entities | 2137d99 | FIXED (247cd93 + 8dbc495 + 8fc90d1 + c6b081d) — F1 spell+category cooldowns persisted (migration 0037; closes the relog-resets-cooldowns exploit); F2 played time + /played (migration 0038); F3 watched-faction pin; F7 escalating corpse-reclaim delay 30/60/120s persisted (migration 0039); F5 full inebriation mechanic — INEBRIATE effect, PLAYER_BYTES_3 packing, 10s sobering tick, death-clear, persist + offline sobering (migration 0040). BLOCKED on unmodeled subsystems: F4 ammo (ranged-weapon model), F6 stable (M7) | entities__Player_save_load.md

## Batch 18 (dispatched 2026-06-16) — quest reward math

unit | area | baseline | status | report
---|---|---|---|---
quests__Quest_reward_math | quests | 2137d99 | PARITY/FIXED (37bc224) — XPValue taper + max-level XP→money + reputation reward + RewSpellCast all faithful; F1 required-money re-checked at turn-in. REMAINING MIN: F2 bag-space gate counts free slots not CanStoreNewItem stacking (rare); config XP/money rate multipliers unmodeled (default 1.0) | quests__Quest_reward_math.md

## Batch 19 (dispatched 2026-06-16) — genuine coverage gaps (faction relations, spawn groups)

A file-vs-report gap audit (the prior "effective completion" note below was premature) surfaced two
gameplay-critical upstream files with NO report: `Relations.cpp` and `SpawnGroup.cpp`.

unit | area | baseline | status | report
---|---|---|---|---
entities__Unit_relations | entities | 2137d99 | FIXED (3d32b0b + 3e41cd2 + 41c91e2) — F1 reputation-aware creature aggro toward players (KOS factions aggro; `creature_hostile_to_player` ports GetReactionTo's rank branch) + player-POV At-War attack; F2 player attack honours the no-attack flag mask + immune cross-checks; F3 FFA-PvP in arena areas (Gurubashi). F4 CanAssist/CanInteract unified predicate = bounded-minor by design (concrete enemy-assist gate lives in the targeting slice; residue is marginal duel/At-War-parity edges, no speculative abstraction). Provenance tags on dbc is_hostile/is_friendly repointed to DBCStructure.h | entities__Unit_relations.md
spawn_groups__SpawnGroup | spawn_groups | 2137d99 | PARITY (1 min) — spawn/cap/respawn/chosen-pairs/formations faithful; see report | spawn_groups__SpawnGroup.md

## Batch 20 (dispatched 2026-06-16) — gap-audit of large partial-row files (Object.cpp / Map.cpp / ObjectMgr.cpp un-sliced symbol families)

unit | area | baseline | status | report
---|---|---|---|---
entities__WorldObject_spatial | entities | 2137d99 | PARITY (3 min) | entities__WorldObject_spatial.md
entities__WorldObject_summon | entities | 2137d99 | FIXED (028d4f1) — F1 OOC-timer-reset-in-combat + F2 lifetime-0 OOC despawn-when-OOC. F3 instant-corpse TempSpawnTypes = no classic consumer (acknowledged, latent) | entities__WorldObject_summon.md
world__ObjectMgr_levelinfo_areatrigger | world | 2137d99 | FIXED (7e71d98) — F1 areatrigger_teleport portals to open-world maps (gate + far-teleport); level-info PARITY. F2 GetGoBack/MapEntrance instance-subsystem-blocked | world__ObjectMgr_levelinfo_areatrigger.md
maps__Map_relocation | maps | 2137d99 | FIXED (597e7f6) — F1 plain creature relocates to DB spawn point on respawn (spawn_origins + wander re-seed); relocation/visibility otherwise architecture-faithful PARITY | maps__Map_relocation.md

## Batch 21 (dispatched 2026-06-16) — gap-audit: Object value-update field visibility, Unit state setters, World.cpp in-game broadcast + session lifecycle

unit | area | baseline | status | report
---|---|---|---|---
object__values_update_visibility | entities | 2137d99 | FIXED (2b4168d) — F1 foreign-player create-block omits PRIVATE/OWNER_ONLY fields (gold/XP/honor/stats/resist/armor/AP), gated behind `controlled` per UpdateFields.cpp UF_FLAG table; incremental values lane already faithful | object__values_update_visibility.md
entities__Unit_state_setters | entities | 2137d99 | PARITY (0 findings) — health/power clamps, stand/death state, emote all faithful | entities__Unit_state_setters.md
world__World_lifecycle | world | 2137d99 | FIXED (a3354ac) — F1 one-session-per-account kick on login (Outgoing::Disconnect); F2 world-wide defense messages via WorldCommand::DefenseMessage. F3 !Instanceable ZoneUnderAttack filter = instance-subsystem-blocked (no instanced maps exist) | world__World_lifecycle.md

## Batch 22 (dispatched 2026-06-16) — gap-audit: spell combat-log packets, repop/graveyard death path, SMSG_SPELL_GO + channel visuals

unit | area | baseline | status | report
---|---|---|---|---
combat__spell_combat_log | combat | 2137d99 | FIXED (813afcd) — F1 SMSG_PERIODICAURALOG for DoT/HoT/energize ticks (was wrong/absent log); F2 weapon-spell log nets absorb | combat__spell_combat_log.md
entities__Player_repop_graveyard | entities | 2137d99 | FIXED (1da758d + b40e33b + f3-commit) — F1 zone-linked graveyard selection (tracked zone, not blocked); F2 ghost corpse-run aura 8326/20584; F3 corpse root/ghost unroot | entities__Player_repop_graveyard.md
spells__Spell_go_visual | spells | 2137d99 | FIXED (b1048f8) — F1 SMSG_SPELL_FAILURE broadcast on interrupt (observers' stuck cast bars); F2 CAST_FLAG_PERSISTENT_AA. F3 reflect-miss byte latent (no consumer) | spells__Spell_go_visual.md

## Batch 23 (dispatched 2026-06-16) — gap-audit: login packet train, item soulbinding enforcement, GM command set

unit | area | baseline | status | report
---|---|---|---|---
session__login_packets | session | 2137d99 | FIXED (fc1fff3) — F1 persisted cooldowns sent in SMSG_INITIAL_SPELLS. F2 redundant empty INIT_WORLD_STATES = entangled with teleport world-state path (acknowledged); F3 packet order client-insensitive (cosmetic) | session__login_packets.md
entities__Item_bonding | entities | 2137d99 | FIXED (7511b56) — F1 BoE/BoP/quest bound on equip; F2 BoP/quest bound at loot/store; F3 trade/mail/AH gates read the instance bound bit; + gift-wrap gate wired | entities__Item_bonding.md
gm__commands | handlers | 2137d99 | FIXED (82f1815) — F1 .modify hp/mana/money/speed honour selected player. F2 .modify speed run-only is faithful (non-issue); F3 ~107 absent in-world GM convenience commands = large untracked surface, memory note corrected (not a per-command defect) | gm__commands.md

## Batch 24 (dispatched 2026-06-16) — un-swept: remaining spell-effect handlers, pet loyalty/happiness, combat durability attrition

unit | area | baseline | status | report
---|---|---|---|---
spells__SpellEffects_learn_skill_pet | spells | 2137d99 | FIXED (b8d5d0f) — F1 cast-time skill grant moved to effect 44 (SKILL_STEP), 118 a no-op. F2 FeedPet + F3 LearnPetSpell pet-subsystem-blocked | spells__SpellEffects_learn_skill_pet.md
entities__Pet_loyalty_happiness | entities | 2137d99 | FIXED (480b0cc) — F1 hunter-pet happiness + ±25% melee damage modifier (decay + state + POWER5). Loyalty levels/XP/feeding/persistence subsystem-blocked (pet XP + character_pet) | entities__Pet_loyalty_happiness.md
combat__durability_attrition | combat | 2137d99 | FIXED (d79b0d6) — F1 per-hit durability rolls relocated to the apply_damage chokepoint (melee/spell/ranged/DoT all wear gear; misses no longer do) | combat__durability_attrition.md

## Sweep status (as of Batch 19, 2026-06-16) — near-complete; gap-audit ongoing

The sweep has audited every ported subsystem at baseline `2137d99`: 130 reports spanning all opcode
handlers, all major Player/Unit/Spell/Aura/Item slices, and every `ported`/`partial` ledger row.
**Correction to the Batch-18 "effective completion" claim:** a rigorous file-vs-report gap audit
(Batch 19) found two never-reported gameplay-critical files (`Relations.cpp` → a *major* aggro gap,
`SpawnGroup.cpp` → PARITY), so "completion" was premature — future batches should keep gap-auditing
large `partial`-row source files (e.g. `World.cpp`, `Map.cpp`, `ObjectMgr.cpp`, `Object.cpp`, the
GM-command `Level1/2/3.cpp`) for un-sliced symbol families before declaring done. Remaining known
open items are FIXED, intentionally-marginal minors, or **subsystem-blocked**: F4 ammo (ranged-weapon
model), F6 stable (M7), per-instance soulbound/charges (item_instance follow-up). The only large
un-swept upstream subsystem is **`game/BattleGround/*` (9.2k loc)**, `not started` and gated on the
**instancing subsystem** (separate instance maps + lifecycle) — a large architecture prerequisite
that warrants a design pass before implementation, not an autonomous port. Stale DIVERGENT rows above
(lines ~32–35, ~102) are original dispatch lines superseded by later FIXED lines, not pending work.

## Batch 25 (dispatched 2026-06-18) — newly-`ported` subsystems, never audited: BattleGrounds + instancing

Since the Batch-19 note, **BattleGrounds and instancing both moved `not started`/`partial` → `ported`
/`partial`-complete** (instance map-task per `(map,instance)`, all 3 BGs, InstanceData persistence +
encounter mask). Neither has ever had a parity report — their completeness claims are now under audit.

unit | area | baseline | status | report
---|---|---|---|---
bg__BattleGroundQueue | bg | 2137d99 | DIVERGENT (2 maj/4 min) — ready for /parity-fix | bg__BattleGroundQueue.md
bg__BattleGroundMgr | bg | 2137d99 | DIVERGENT (2 maj/4 min) — ready for /parity-fix | bg__BattleGroundMgr.md
bg__BattleGroundHandler | bg | 2137d99 | DIVERGENT (6 maj/3 min) — ready for /parity-fix | bg__BattleGroundHandler.md
bg__BattleGround_base | bg | 2137d99 | DIVERGENT (4 maj/2 min) — ready for /parity-fix | bg__BattleGround_base.md
bg__BattleGroundWS | bg | 2137d99 | DIVERGENT (2 maj/3 min) — ready for /parity-fix | bg__BattleGroundWS.md
bg__BattleGroundAB | bg | 2137d99 | PARITY (2 min) | bg__BattleGroundAB.md
bg__BattleGroundAV | bg | 2137d99 | DIVERGENT (1 maj/6 min) — ready for /parity-fix | bg__BattleGroundAV.md
instancing__MapPersistentStateMgr | instancing | 2137d99 | PARITY (1 min) | instancing__MapPersistentStateMgr.md
instancing__Map_instance | instancing | 2137d99 | DIVERGENT (2 maj/2 min) — ready for /parity-fix | instancing__Map_instance.md
instancing__MapManager | instancing | 2137d99 | DIVERGENT (1 maj/1 min) — ready for /parity-fix | instancing__MapManager.md
instancing__InstanceData_encounters | instancing | 2137d99 | PARITY (3 min) | instancing__InstanceData_encounters.md

### Batch 25 verdict roll-up
8 DIVERGENT, 3 PARITY. **~20 major / ~31 minor findings.** The headline: the BattleGrounds ledger row
claims "Missing — owners: nothing material", but the **opcode handlers (6 maj), base state machine
(4 maj), queue + mgr (2 maj each), WSG (2 maj)** all diverge — BG is the least-faithful ported
subsystem found so far. By contrast **AB is PARITY**, and the **instancing core is solid**
(MapPersistentStateMgr PARITY, InstanceData+encounters PARITY; only Map.cpp instance-enter gates +
MapManager instance-id allocation diverge). The 7 DIVERGENT reports are ready for /parity-fix; the
BG-handler + BG-base reports are the priority. Ledger note needs correcting from "nothing material".

### Batch 25 — /parity-fix progress (2026-06-18, in session; world-core clippy-clean, BG tests green)

Worked as ordered "waves". **FIXED so far:**
- **Wave 1 bounded (13):** Queue F1 (BG-relative bracket) + F3 (invite-wait 80s); MapManager F2
  (id sentinel skip); WSG F1 (flag-icon values) + F3 (23s respawn timer) + F4 (exit portals
  3669/3671) + F5 (capture rep 890/889 +35); AV F1 (tower honor/rep) + F2 (quest credits
  13756/13778/13796) + F3 (mine HUD WS 1355–1360) + F4 (defended string); AV/AB/WSG F6
  (wrong-faction exit notice); instancing Map_instance F2 (raid-group lock).
- **Wave 2 — PvP-log scoreboard (DONE, tested):** `bg::{BgPlayerScore,BgScoreExtra}` model +
  `MSG_PVP_LOG_DATA` (0x02E0) hand-serialized packet + inbound handler + end-of-match broadcast +
  all scoring hooks (KB/HK/deaths/bonus_honor + every per-BG objective counter) + winner. Closes
  **Handler F1 + base F3** (and the cross-BG "no PvP-log infra" gap).
- **Wave 3 — deserter (DONE):** debuff 26013 on early leave + Join/Port enforcement via async
  map-task aura query → `SMSG_GROUP_JOINED_BATTLEGROUND(-2)`. Closes **Handler F6 + Mgr F6**.
- **Wave 4 — group-join (DONE):** `join_as_group` → `join_battleground_as_group` (party validation
  in upstream order + enqueue-all + SUCCESS/error packets). Closes **Handler F7**.

**STILL OPEN (in order of plan):**
- **Wave 5 — start-countdown lifecycle (next, architectural):** base F1 (warmup + 2m/1m/30s/15s
  announcements), Handler F8 (STATUS_IN_PROGRESS + resurrect-on-port + taxi-interrupt), AV F7
  (warmup gate), base F4 (RewardMark + RewardQuestComplete), base F5 (premature-finish), base F6
  (end win sound/broadcast), base F2 second half (AFK/offline auto-removal).
- **Wave 6 — handlers + wire:** Handler F2/F3/F4/F5/F9 (battlemaster-hello, battlefield-list,
  status-poll, player-positions, area-spirit-healer) + Mgr F1/F2 (SMSG_BATTLEFIELD_STATUS
  status_id u8→u32, cleared map=0 form) + Mgr F3 (list/hello).
- **Queue tail:** F2/Mgr F4 (invite-expiry/timeout sweep), F4 (fill/balance + running-BG refill),
  F5 (logout doesn't clear pending_bg), F6 (golden byte test for SMSG_BATTLEFIELD_STATUS),
  Mgr F5 (client-instance-id vs server-instance-id).
- **WSG F2:** a carrier who logs out/leaves does not drop the flag (stuck flag) — still open.
- **Instancing:** Map_instance F1 (player cap — destination-side design), F3 (relog-relocation),
  F4 (unload-grace decision); MapManager F1 (normal-dungeon id persistence — design).
- **Blocked-on-data:** AV F5 (start-of-match mine yells — mangos_string 10024/10025 not loaded).

### Batch 25 — /parity-fix COMPLETE (2026-06-19)

Every substantive DIVERGENT finding across the 8 Batch-25 reports is fixed. Validated green:
`cargo fmt --check`, `taplo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`ast-grep scan`, BG unit tests (9, incl. golden SMSG_BATTLEFIELD_STATUS byte tests + bracket + score
wire-order). The 8 DIVERGENT reports now resolve as FIXED; AB + the 2 instancing-PARITY reports were
already clean.

Residual (dispositioned in LEDGER_DRIFT, not correctness gaps): MapManager F1 (soft-dungeon ids
intentionally non-persisted — accepted divergence), Mgr F5 (client-id fixed on the invite path;
entry/poll keep the server id — cosmetic), Queue F4 (matcher fill-balance/running-BG refill — an
optimization against the registry/map-task split, not built), AV F5 (mine yells — mangos_string
10024/10025 not loaded, data-blocked).

Commit `81c794b` carried the first batch (Waves 1-2 + reports); the remaining fixes (Waves 3-6 +
the instancing/queue tail) are in the working tree, uncommitted.

## Batch 26 (2026-06-19) — gap-audit of the large partial-row files (un-sliced gameplay symbols)

The 4 biggest `partial`-row files (ObjectMgr 10k / Map 3.3k / Object 3.2k / World 2.9k loc) had only
1-2 gameplay slices swept; this batch gap-audits the un-sliced GAMEPLAY symbols (loaders + the
singleton/grid-thread machinery are idiom-replaced per MAPPING and skipped). Finding: the large files
are **largely faithful** — Map is PARITY, Object minor-only; the one real gap is creature display-id.

unit | area | baseline | status | report
---|---|---|---|---
world__ObjectMgr_gameplay_helpers | world | 2137d99 | DIVERGENT (1 maj/3 min) — ready for /parity-fix | world__ObjectMgr_gameplay_helpers.md
maps__Map_object_management | maps | 2137d99 | PARITY (3 min) | maps__Map_object_management.md
object__update_movement | object | 2137d99 | DIVERGENT (3 min) — ready for /parity-fix | object__update_movement.md

### Batch 26 findings
- **ObjectMgr F1 (MAJOR):** creature display-id never rolled — `ChooseDisplayId` (probability roll
  over `displayid1-4`) + the 50% random-gender swap collapsed to always `displayid1`. Visual only
  (no stat/mechanic impact) but every creature shows its first model, no gender variety.
- ObjectMgr F2 (min): Alliance totems don't swap to `modelid_alternative` (GetCreatureModelOtherTeamModel).
- ObjectMgr F3 (min): taxi mount display — no roll, no cross-team fallback.
- ObjectMgr F4 (min): npc_text query ignores the broadcast_text override branch.
- Object.cpp: 3 minor (wire/sound notes; movement+create layouts otherwise pass the golden tests).
- Map.cpp: PARITY (the map-task model faithfully replaces the grid-thread machinery).
