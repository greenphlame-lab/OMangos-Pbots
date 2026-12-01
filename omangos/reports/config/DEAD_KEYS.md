# `world.toml` keys with no reader — wiring ledger

70 keys parse, load, and are read by nothing. 65 are gaps to wire; the other
5 are inert *by design* and say so in their own doc comment.

## How the list was produced

Not by grep — a `.field` search is wrong in both directions. Instead:

1. Strip `pub` from every field in `crates/world-core/src/config.rs` and recompile the workspace.
   Each `field ... is private` error names a field something really reads. Restore those and repeat
   until a round produces nothing new (9 rounds). This cannot be fooled by a common field name.
2. Subtract the fields a helper *inside* `config.rs` reads on the caller's behalf
   (`Corpse::decay_for_rank`, `DropRates::for_quality`, `CreatureRankRates::for_rank`,
   `CharDelete::keeps_row`, `Wp::export_path`) where that helper has a caller outside the file —
   step 1 cannot see through them. That rescued 19 fields.

An earlier grep pass claimed 82 keys, and was wrong about 24 of them in one direction or the other.

Two entries have since been struck as false positives of step 2, which only followed *one* level of
indirection: `[char_delete].method` is read by `CharDelete::keeps_row` through `clamped_method`, and
`[spawns].zone_area` is read by the world binary, which never got compiled while `world-core` itself
was failing. Both are live.

## Ledger

| Status | TOML section | key | type | what its doc comment promises |
| --- | --- | --- | --- | --- |
| BY DESIGN | `[battleground]` | `invitation_type` | `u32` | Invitation policy (`Battleground.InvitationType`): 0 = first-come. |
| BY DESIGN | `[battleground]` | `premade_group_wait_for_match` | `bool` | Make a premade group wait for an opposing premade (`BattleGround.PremadeGroupWaitForMatch`). |
| BY DESIGN | `[battleground]` | `queue_announcer_join` | `bool` | Announce when a player joins a BG queue (`Battleground.QueueAnnouncer.Join`). |
| DONE | `[battleground]` | `queue_announcer_start` | `bool` | Announce when a BG is about to start (`Battleground.QueueAnnouncer.Start`). |
| DONE | `[battleground]` | `score_statistics` | `bool` | Record detailed score statistics (`Battleground.ScoreStatistics`). |
| DONE | `[chat]` | `channel_restricted_language_mode` | `bool` | Force a single language in custom channels (`Channel.RestrictedLanguageMode`). |
| DONE | `[chat]` | `channel_static_auto_threshold` | `u32` | Member count above which a channel auto-assigns a moderator (`Channel.StaticAutoTreshold`). |
| DONE | `[chat]` | `fake_message_preventing` | `bool` | Block fake system/whisper messages from clients (`ChatFakeMessagePreventing`). |
| DONE | `[chat]` | `restricted_raid_warnings` | `bool` | Restrict raid warnings to raid leaders/assistants (`Chat.RestrictedRaidWarnings`). |
| DONE | `[chat]` | `strict_link_checking_kick` | `bool` | Kick on a bad chat link (`ChatStrictLinkChecking.Kick`). |
| DONE | `[chat]` | `strict_link_checking_severity` | `u32` | Strictness of item/quest link checking (`ChatStrictLinkChecking.Severity`): 0 = off. |
| DONE | `[corpse]` | `allow_all_items_show_in_master_loot` | `bool` | Show all items in master-loot mode (`Corpse.AllowAllItemsShowInMasterLoot`). |
| DONE | `[corpse]` | `empty_loot_show` | `bool` | Show the loot window even for an empty corpse (`Corpse.EmptyLootShow`). |
| DONE | `[creature]` | `family_flee_delay` | `u32` | Delay before a low-health creature flees, in ms (`CreatureFamilyFleeDelay`). |
| DONE | `[creature]` | `respawn_aggro_delay` | `u32` | Delay after spawn before a creature re-acquires aggro, in ms (`CreatureRespawnAggroDelay`). |
| DONE | `[death]` | `corpse_reclaim_delay_pve` | `bool` | Lengthen the corpse-reclaim delay after frequent PvE deaths (`Death.CorpseReclaimDelay.PvE`). |
| DONE | `[death]` | `corpse_reclaim_delay_pvp` | `bool` | Lengthen the corpse-reclaim delay after frequent PvP deaths (`Death.CorpseReclaimDelay.PvP`). |
| DONE | `[death]` | `ghost_run_speed_battleground` | `f32` | Ghost run-speed multiplier in a battleground (`Death.Ghost.RunSpeed.Battleground`). |
| DONE | `[death]` | `ghost_run_speed_world` | `f32` | Ghost run-speed multiplier in the world (`Death.Ghost.RunSpeed.World`). |
| BY DESIGN | `[durability_loss_chance]` | `absorb` | `f32` | On absorbing damage (`DurabilityLossChance.Absorb`). |
| BY DESIGN | `[durability_loss_chance]` | `block` | `f32` | On blocking (`DurabilityLossChance.Block`). |
| DONE | `[durability_loss_chance]` | `damage` | `f32` | On dealing or taking damage (`DurabilityLossChance.Damage`). |
| BY DESIGN | `[durability_loss_chance]` | `parry` | `f32` | On parrying (`DurabilityLossChance.Parry`). |
| DONE | `[gm]` | `accept_tickets` | `u32` | Whether GMs accept tickets at login (`GM.AcceptTickets`). |
| DONE | `[gm]` | `accept_tickets_level` | `u32` | Security tier that may accept tickets (`GM.AcceptTicketsLevel`). |
| DONE | `[gm]` | `in_gm_list_level` | `u32` | Security tier hidden from the in-game GM list (`GM.InGMList.Level`). |
| DONE | `[gm]` | `invisible_aura` | `u32` | Aura applied to make a GM invisible (`GM.InvisibleAura`). |
| DONE | `[gm]` | `log_trade` | `bool` | Log GM trades (`GM.LogTrade`). |
| DONE | `[gm]` | `lower_security` | `bool` | Allow a GM to target higher-security accounts (`GM.LowerSecurity`). |
| DONE | `[gm]` | `start_level` | `u32` | Security tier new GM characters start at (`GM.StartLevel`). |
| DONE | `[gm]` | `whispering_to` | `u32` | GM whisper-acceptance state (`GM.WhisperingTo`). |
| BY DESIGN | `[guild]` | `event_log_records_count` | `u32` | Number of guild event-log records kept (`Guild.EventLogRecordsCount`). |
| DONE | `[instance]` | `reset_time_hour` | `u32` | Hour of day (0–23, server local) at which saved raids reset (`Instance.ResetTimeHour`). |
| DONE | `[instance]` | `strict_combat_lockdown` | `bool` | Forbid changing instance difficulty while anyone is in combat (`Instance.StrictCombatLockdown`). |
| DONE | `[interval]` | `change_weather` | `u32` | Weather re-roll (`ChangeWeatherInterval`). |
| DONE | `[interval]` | `interaction_pause_timer` | `u32` | Pause before an idle NPC interaction window auto-closes (`InteractionPauseTimer`). |
| DONE | `[interval]` | `map_update` | `u32` | Map update tick (`MapUpdateInterval`). |
| DONE | `[lfg]` | `matchmaking` | `bool` | Automatically match players into groups (`LFG.Matchmaking`). |
| DONE | `[lfg]` | `matchmaking_timer` | `u32` | Seconds before matchmaking forms a partial group (`LFG.MatchmakingTimer`). |
| DONE | `[mirror_timer]` | `environmental_max` | `u32` | Environmental-damage tick interval (`MirrorTimer.Environmental.Max`). |
| DONE | `[outdoor_pvp]` | `ep_enabled` | `bool` | Eastern Plaguelands outdoor PvP enabled (`OutdoorPvp.EPEnabled`). |
| DONE | `[outdoor_pvp]` | `si_enabled` | `bool` | Silithus outdoor PvP enabled (`OutdoorPvp.SIEnabled`). |
| DONE | `[quests]` | `high_level_hide_diff` | `u32` | Level gap below which a too-high quest is hidden from the giver (`Quests.HighLevelHideDiff`). |
| BY DESIGN | `[rate]` | `corpse_decay_looted` | `f32` | Decay rate of a looted creature corpse (`Rate.Corpse.Decay.Looted`). Vestigial in CMaNGOS too (set in the conf but read by no code path — the looted-corpse acceleration uses the fixed `MINIMUM_LOOTING_TIME`), so it is inert here by design; the fixed 2-minute looting grace is applied via `accelerate_corpse_decay`. |
| DONE | `[rate]` | `instance_reset_time` | `f32` | Multiplier on the days between global raid resets (`Rate.InstanceResetTime`). |
| BY DESIGN | `[rate]` | `skill_discovery` | `f32` | Recipe-discovery chance (`Rate.Skill.Discovery`). Vestigial in CMaNGOS classic too: the key is registered but consumed by no code path (recipe discovery is a later-expansion system), so it is inert here by design — wiring it would add behaviour the classic reference does not have. |
| DONE | `[server]` | `activate_weather` | `bool` | Run the weather system (`ActivateWeather`). |
| DONE | `[server]` | `addon_channel` | `bool` | Enable the hidden addon channel (`AddonChannel`). |
| DONE | `[server]` | `always_max_skill_for_level` | `bool` | Always grant max skill for the character's level (`AlwaysMaxSkillForLevel`). |
| DONE | `[server]` | `always_show_quest_greeting` | `bool` | Always pop the quest-greeting frame before the quest (`AlwaysShowQuestGreeting`). |
| DONE | `[server]` | `characters_creating_disabled` | `u32` | Bitmask of races/classes barred from creation (`CharactersCreatingDisabled`): 0 = none. |
| DONE | `[server]` | `characters_per_realm` | `u32` | Maximum characters per account on this realm (`CharactersPerRealm`), ≤ 10. |
| BY DESIGN | `[server]` | `declined_names` | `bool` | Allow declined name sets for inflected locales (`DeclinedNames`). |
| BY DESIGN | `[server]` | `disable_water_breath` | `u32` | Security level at or above which water breathing never runs out (`DisableWaterBreath`). Vestigial in CMaNGOS too: the key is in the conf but no code path reads it, so it is inert here by design (faithful to upstream). |
| DONE | `[server]` | `max_group_xp_distance` | `f32` | Maximum distance (yards) for shared group XP/quest credit (`MaxGroupXPDistance`). |
| BY DESIGN | `[server]` | `max_honor_points` | `u32` | Honor-point cap (`MaxHonorPoints`). |
| DONE | `[server]` | `min_petition_signs` | `u32` | Signatures required to turn in a guild charter (`MinPetitionSigns`). |
| DONE | `[server]` | `player_commands` | `bool` | Allow non-GM players to use chat commands they are entitled to (`PlayerCommands`). |
| BY DESIGN | `[server]` | `start_honor_points` | `u32` | Honor points new characters start with (`StartHonorPoints`). |
| BY DESIGN | `[server]` | `strict_charter_names` | `u32` | Guild-charter-name strictness (`StrictCharterNames`): same scale. The charter validator checks length only (not the character set), so the strict mask is not applied here — names are bounded by `MinCharterName`/`MAX_CHARTER_NAME` but otherwise unrestricted. |
| BY DESIGN | `[server]` | `strict_player_names` | `u32` | Player-name strictness (`StrictPlayerNames`): 0 = off, 1 = basic, 2 = +numbers, 3 = strict. In CMaNGOS this is the `strictMask` fed to `isValidString` to reject mixed-script names. This port already validates names as ASCII letters only (no digits, no mixed scripts), which clears every mask, so the key is satisfied at its strictest regardless of the value. |
| BY DESIGN | `[server]` | `talents_inspecting` | `bool` | Allow inspecting other players' talents (`TalentsInspecting`). |
| BY DESIGN | `[skill_fail]` | `gain_fishing` | `bool` | Allow a fishing skill-up even on a failed cast (`SkillFail.Gain.Fishing`). |
| DONE | `[skill_fail]` | `loot_fishing` | `bool` | Give junk loot instead of failing a fishing cast (`SkillFail.Loot.Fishing`). |
| DONE | `[skill_fail]` | `possible_fishing_pool` | `bool` | Whether a fishing-pool cast can fail from low skill (`SkillFail.Possible.FishingPool`). |
| DONE | `[visibility]` | `ai_relocation_notify_delay` | `u32` | Delay between AI relocation visibility notifies, in ms (`Visibility.AIRelocationNotifyDelay`). |
| BY DESIGN | `[visibility]` | `fog_of_war_stats` | `FogOfWarStats` | Who sees another player's absolute stats (`Visibility.FogOfWar.Stats`). |
