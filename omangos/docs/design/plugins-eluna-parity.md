# Eluna event parity — the full `Register*` catalog

## STATUS: COMPLETE — every reachable Eluna event is wired; the rest are genuine engine blockers

There are **zero reachable-but-unwired events left** (the hookable-now marker). Mechanically
verified: `grep -c` of that marker on this file returns 1 — the legend line below — with no event
rows carrying it. Every event in Eluna's `Register*` catalog is now one of:

- **✅ wired** through a real, faithful funnel (≈56 catalog rows carry a `✅`, of which 9 are
  `✅-alias` — events that share an existing funnel because vanilla has no distinct edge for them,
  e.g. on_map_change ≈ on_map_player_enter, before/after_cast ≈ on_cast), or
- **🧱 engine-blocked** — the server genuinely has no discrete event edge for it (or the feature is
  TBC/WotLK, not vanilla 1.12). Every 🧱 below carries a code-verified one-line reason, not a wave.
  (`grep -c 🧱` = 30 across bullets, table rows, and the calc/check/target-hook prose.)

Counts are the honest `grep` of the markers in this file, not a hand-curated tally — read the
per-family detail for the exact funnel or blocker behind each one.

The last events wired to reach this state: the **keyed-spell seam** (cast / hit / aura_application /
periodic_tick / proc / **effect_hit_target**), **on_creature_ai_update** (a load-time
registered-entry gate so the per-tick scan is free when no creature-event plugin is loaded), the
**world plugin host** (char create/delete + config-load/world-startup/shutdown + auction + guild +
group), per-map **server events** (weather, game-event start/stop, area-trigger, bg start/end), and
the keyed-item **on_equip / on_unequip**.

**Seams built** (the reusable dispatch infrastructure):
- **Player events** — broadcast, player-keyed, fired from the map task (the original surface).
- **Keyed creature / gameobject / item** — `#[plugin(creature|gameobject|item = <entry>)]`,
  `handles_X(entry)` per-entry scan, fired via the deferred `PendingPluginEvent` queue + drain.
- **Per-map keyless server events** — `ServerEventKind` + `Scope::Map`, fired from the map task
  (on_world_update, on_map_create/destroy, on_bg_start/end).
- **World plugin host** (`crates/wasm-host/src/world.rs`) — a second, world-scoped plugin host
  (its own Stores, a single mpsc-driven task, a cloneable `WorldPluginHandle`) for events with no
  map task. Reached from the binary directly and from `world-core` through the `WorldEvents` trait
  + `register_world_events`/`world_events()` bridge (`world-core/src/plugins.rs`).

**Wired** (~60 events): the player surface; 23 keyed creature events; 4 keyed gameobject; 3 keyed
item; the world host's char create/delete, config-load / world-startup / world-shutdown, the
auction quartet, the guild quartet, the group quartet; battleground start/end. Instance events and
on_bg_create/pre_destroy are ✅-aliases of map/spawn events already wired.

**Genuine 🧱 blockers** (engine has no discrete event edge / not vanilla):
- on_creature_move_in_los — per-tick re-scan with no discrete entered-sight edge (ai_update IS now
  wired, via a load-time registered-entry gate).
- on_creature_owner_attacked — no owner-damage→guardian fan-out.
- on_gameobject_damaged/destroyed/loot_state — vanilla 1.12 GOs have no health/state machine.
- on_item_quest_accept — item guids don't encode the template entry (no per-entry key).
- on_shutdown_init/cancel — no GM-shutdown countdown state in this server.
- guild/group motd/info/leader-change — metadata setters / internal handoff, no funnel.
- on_emote, on_update_area, network/socket/packet, vehicle/achievement — see the rows below.

The per-family detail (every event, funnel, and 🧱 reason) follows.

---

The plugin layer's goal is **100% parity with Eluna's hook surface** (ADR 0007;
`plugins.md` "support all eluna events"). This is the authoritative checklist,
transcribed from the classic (vanilla) Eluna source
`classic/source/src/game/LuaEngine/hooks/Hooks.h` — the source of truth, not the
rendered docs.

Each event runs the same pipeline already proven for login/gossip/command/
profession:

1. contract (`crates/plugin-idl`) → regenerated `wit/plugin.wit` + `docs/plugin-api.md`
2. SDK `Script`/`CreatureScript`/… trait method (`plugins/sdk`)
3. `#[plugin]` macro registration (`plugins/sdk-macro`)
4. `PluginDispatch` method + `MapPlugins` routing + `LoadedPlugin` fire (`crates/world-core`, `crates/wasm-host`)
5. a **faithful** hook point in `crates/world-core/src/world.rs`

Status legend: ✅ done · 🔌 hookable now (the server has the trigger point) ·
🧱 engine-blocked (needs a subsystem this server doesn't have yet — a genuine
infra block, recorded, not skipped).

The `Register*` families map to these registration kinds (the macro arg / trait):
broadcast player/server events, keyed creature/gameobject/item events (per
entry), keyed gossip (per entry/menu), and the world-scoped guild/group/BG/
instance events (the dedicated world instance — ADR 0007 decision 5).

## Player events (`RegisterPlayerEvent`) — broadcast, map-scoped

| id | event | status | hook point / note |
|----|-------|--------|-------------------|
| 1 | on_character_create | ✅ | world plugin host: `create_character` fires it (guid+account+name+race+class+gender) on a successful create, through the dedicated world host (`wasm_host::world`) that loads plugins a second time into their own Stores and serves world-scoped events with no map. Routed via `ServerEventKind::OnCharacterCreate` |
| 2 | on_character_delete | ✅ | world plugin host: `handle_char_delete` fires it (guid+account) after a successful delete, via the same world host. `ServerEventKind::OnCharacterDelete` |
| 3 | on_login | ✅ | `MapCommand::Enter` |
| 4 | on_logout | ✅ | `MapCommand::Leave` (before the player is dropped) |
| 5 | on_spell_cast | ✅ | `begin_cast` (player cast funnel, at SMSG_SPELL_START) via the deferred queue; spell id |
| 6 | on_kill_player | ✅ | `handle_lethal_blow` via the deferred queue (PvP) |
| 7 | on_kill_creature | ✅ | `kill_creature` via the deferred plugin-event queue (mid-tick) |
| 8 | on_killed_by_creature | ✅ | `handle_lethal_blow` via the deferred queue |
| 9 | on_duel_request | ✅ | `request_duel` via the deferred queue |
| 10 | on_duel_start | ✅ | `tick_duels` countdown elapse via the deferred queue |
| 11 | on_duel_end | ✅ | `duel_complete` via the deferred queue |
| 12 | on_give_xp | ✅ | `grant_xp` (the single XP funnel), **amount-returning** — the guest returns the XP to grant, and several plugins chain in load order. Fired from the deferred-reward drain (not the notification queue), on the base award before the rested draw, with an `xp-source` reason |
| 13 | on_level_change | ✅ | `MapCommand::ApplyLevelUp` (old level captured pre-apply) |
| 14 | on_money_change | ✅ | `set_player_money` money-funnel; ALL coinage sites routed through it (vendor buy/sell, buyback, repair, taxi, trainer, GM, quest, loot, trade, guild emblem) or fire inline (bank-slot, talent-reset combined saves) |
| 15 | on_reputation_change | ✅ | `modify_reputation` (the single funnel) via the deferred queue; new total standing. Its amount-returning sibling is `on_modify_reputation`, fired at the funnel entry before spillover |
| 16 | on_talents_change | ✅ | `learn_talent` via the deferred queue; learned spell + rank |
| 17 | on_talents_reset | ✅ | `reset_talents` via the deferred queue (only when talents wiped); cost |
| 18 | on_chat | ✅ | MapCommand::Chat arm — shuttle gate before player_chat (say/yell/emote, chat-kind enum); suppress the fan-out on false |
| 19 | on_whisper | ✅ | routed through the sender map task (MapCommand::Whisper) — fires on_whisper (suppressable), then forwards to the world registry |
| 20 | on_group_chat | ✅ | sender map task (MapCommand::GroupChat) — suppressable, then forwarded to the world group fan-out |
| 21 | on_guild_chat | ✅ | sender map task (MapCommand::GuildChat) — suppressable, then forwarded to the world guild fan-out |
| 22 | on_channel_chat | ✅ | sender map task (MapCommand::ChannelChat) — suppressable, then forwarded to the world channel say |
| 23 | on_emote | 🧱 | the server does not handle CMSG_EMOTE (the raw anim-only emote opcode); no trigger point. Distinct from on_text_emote (CMSG_TEXT_EMOTE) which is ✅ id 24 |
| 24 | on_text_emote | ✅ | `MapCommand::TextEmote` |
| 25 | on_save | ✅ | `persist_player_state` via the deferred queue |
| 26 | on_bind_to_instance | 🧱 | instance binds are recorded implicitly in the world-registry binding map (soft binds) / `character_instance` DB (saved raids) at entry; no discrete bind-event funnel surfaced |
| 27 | on_update_zone | ✅ | `MapCommand::ZoneUpdate` (area omitted — core tracks only zone) |
| 28 | on_map_change | ✅-alias | of `on_map_player_enter` (every map add — login OR teleport-in — funnels through `enter`); not double-wired |
| 29 | on_equip | ✅ | `move_item` into an equip/bag slot via the deferred queue |
| 30 | on_first_login | ✅ | Enter arm — fires when the persisted intro-cinematic flag is unset (first-ever login); no new DB column |
| 31 | on_can_use_item | ✅ | UseItem command arm — shuttle gate before use_item; a plugin veto blocks with CANT_DO_RIGHT_NOW |
| 32 | on_loot_item | ✅ | `finish_loot_store` via the deferred queue |
| 33 | on_enter_combat | ✅ | `refresh_combat_flag` (player flag flip) via the deferred queue |
| 34 | on_leave_combat | ✅ | `refresh_combat_flag` via the deferred queue |
| 35 | on_repop | ✅ | `MapCommand::Repop` |
| 36 | on_resurrect | ✅ | `end_ghost` (single revive point) via the deferred queue |
| 37 | on_loot_money | ✅ | `credit_loot_money` (per recipient) via the deferred queue |
| 38 | on_quest_abandon | ✅ | `questlog_remove_quest` via the deferred queue |
| 39 | on_learn_talents | ✅ | covered by on_talents_change (id 16): the learn path is per-rank learn_talent, which fires on_talents_change for each rank — no separate multi-learn funnel |
| 40 | on_environmental_death | ✅ | `handle_lethal_blow` self-inflicted branch (attacker==target = fall/lava/slime/drown) via the deferred queue |
| 41 | on_trade_accept | ✅ | `accept_trade` (on Accept click) via the deferred queue; partner guid |
| 42 | on_command | ✅ | `MapCommand::Chat` (`.`-verb) |
| 43 | on_skill_change | ✅ | `set_skill` + `try_skill_up` funnels via the deferred queue; skill id + new value |
| 44 | on_learn_spell | ✅ | `MapCommand::TrainerBuySpell` (renamed from on-profession-learned) |
| 45 | on_achievement_complete | 🧱 | achievements are WotLK |
| 46 | on_discover_area | ✅ | `check_exploration` via the deferred queue |
| 47 | on_update_area | 🧱 | the player tracks only zone (position.zone, set from CMSG_ZONE_UPDATE); sub-zone area is computed on demand from height.area_at and never tracked/diffed per-player, so there is no area-change funnel to hook |
| 48 | on_trade_init | ✅ | `initiate_trade` (trade opened) via the deferred queue; partner guid |
| 49 | on_send_mail | ✅ | `send_mail` after R::Ok via the deferred queue; receiver name + money |
| 54 | on_quest_status_changed | ✅ | accept/complete/reward funnels via the deferred queue |

## Server events (`RegisterServerEvent`) — world-scoped (the dedicated world instance)

A dedicated **world plugin host** now serves the world-scoped events that have no map
task (`crates/wasm-host/src/world.rs`): it loads the enabled plugins a second time into
their own Stores, owned by a single mpsc-driven task, fired fire-and-forget from the
binary via `wasm_host::world_plugin_handle()`. Character create/delete (rows 1,2 above)
and the lifecycle events below ride it.

`on_network_*`/`on_socket_*`/packet (1–7, packet table) 🧱 (no per-socket hook
exposed); `on_open_state_change` (8) 🧱 (the server has no runtime open/closed
world-state toggle — it accepts logins whenever it is running; there is no edge to
fire); `on_config_load` (9) ✅ (world host: fired
from main.rs right after the config loads + the host registers, `reload=false` — this
server has no runtime reload); `on_shutdown_init`/`cancel` (11,12) 🧱 (no GM-`.shutdown`
countdown state in this server — shutdown is an immediate Ctrl-C / server-exit / gRPC
signal, so there is no distinct initiate/cancel edge; `on_world_shutdown` covers the
actual shutdown); `on_world_shutdown` (15) ✅ (world host: fired from main.rs when the
shutdown signal trips, before the listeners drain — best-effort, the task drains during
the join-wait); `on_world_update`
(13) ✅ (fired once per map tick from run_map via the keyless server-event seam);
`on_world_startup` (14) ✅ (world host: fired from main.rs right after
`world_core::world::spawn` returns); `on_lua_state_open`/`close` (16,33) — the
plugin `on_install`/load analog ✅-ish; `on_map_create`/`destroy` (17,18) ✅
(fired from run_map via the keyless server-event seam: on-map-create after the
map's spawns load + before its first tick, on-map-destroy after the final tick
when all handles drop; both carry map id + instance id); `on_map_player_enter`/
`leave` (21,22) ✅ (on-map-player-enter fires live from the Enter arm for every
map add — login OR teleport-in both funnel through `enter`; on-map-player-leave is
queued from the single `leave` funnel — logout, teleport-out, BG port — and fires
from the deferred drain just after removal, so the guest gets a guid-only handle,
live accessors return `Stale`); `grid_*`/`map_update` (19,20,23) 🧱 (no
client-style streamed grid load/unload lifecycle — visibility cells are a
broad-phase, not a streamed grid with per-cell load events; the per-tick map
update is `on_world_update`); `on_event_trigger` (24) ✅ (per-map: `area_trigger`, fired for any trigger
crossing — player + trigger id); `on_weather_change` (25) ✅ (per-map: `set_weather`
when the zone weather actually changes — zone + type + grade); `on_auction_add/remove/successful/expire`
(26–29) ✅ (world host via a new `world-core` `WorldEvents` sink — the auction house is a
global subsystem: sell/cancel fire from the map task, the sale/expiry resolution from the
world-registry sweep, but all four route through the one sink the binary backs with the
world plugin handle; payloads carry the auction id + owner/bidder guids + item entry +
prices); `on_addon_message` (30) ✅ (per-map: an addon frame reaches a 1.12 server as a
whisper on `LANG_ADDON` — the client's own `SendAddonMessage` has no WHISPER channel —
so `MapCommand::Whisper` carries its language, splits `PREFIX\tBODY` on the first tab
and offers the halves to the plugins before the whisper path runs; returning `false`
consumes the frame, and nobody consuming leaves whisper delivery unchanged);
`on_world_delete_creature/gameobject` (31,32)
🧱 (no runtime permanent entity deletion — creatures/gameobjects are DB-defined and
only despawn/respawn at runtime; live despawn is covered by `on_creature_remove`,
there is no DeleteFromDB edge); `on_game_start/stop` (34,35) ✅ (per-map:
`apply_event` — fires `on_game_event_start`/`_stop` on every map as a game event
toggles, with the event id).

## Creature events (`RegisterCreatureEvent` / `_UNIQUE`) — keyed by entry, map-scoped

Keyed registration seam BUILT: `#[plugin(creature = <entry>)]` binds the plugin's
`on_creature_*` methods to a creature entry (literal or installer-`owned`), via a new
`Registration::CreatureEvent { entry, kind }` (host `creature_events` list +
`handles_creature_death(entry)` per-entry scan + a keyless `dispatch_keyless` shuttle).

- ✅ on_creature_death (Eluna `CREATURE_EVENT_ON_DIED`) — `kill_creature` via the deferred
  queue; routes to plugins registered for the dead creature's entry (guid + killer).
- ✅ on_creature_enter_combat (Eluna `CREATURE_EVENT_ON_ENTER_COMBAT`) — `refresh_combat_flag`
  (creature branch) via the deferred queue (guid + engaged target).
- ✅ on_creature_leave_combat (Eluna `CREATURE_EVENT_ON_LEAVE_COMBAT`) — `refresh_combat_flag`
  (creature branch, flag flips off) via the deferred queue (guid).
- ✅ on_creature_spawn (Eluna `CREATURE_EVENT_ON_SPAWN`) — `place_creature` (initial spawn +
  respawn funnel) via the deferred queue (guid).
- ✅ on_creature_target_died (Eluna `CREATURE_EVENT_ON_TARGET_DIED`) — `kill_creature`; every
  creature whose combat target was the dead unit is notified (guid + victim).
- ✅ on_creature_reset (Eluna `CREATURE_EVENT_ON_RESET`) — the AI `Reset()` funnel: fired from
  `place_creature` (spawn/respawn, alongside on_creature_spawn, since JustRespawned→Reset upstream)
  and from `evade` (leave-combat return home), both via the deferred queue (guid).
- ✅ on_creature_reach_home (Eluna `CREATURE_EVENT_ON_REACH_HOME`) — fired at the end of the normal
  `evade` path, once the home position is committed (the server treats arrival as instantaneous and
  does not track the home-run spline; the leash-too-far teleport-respawn branch returns before this
  point, so it does NOT fire reach-home). Deferred queue (guid).
- ✅ on_creature_just_summoned (Eluna `CREATURE_EVENT_ON_JUST_SUMMONED_CREATURE`) — the JustSummoned
  funnel (`temp_summon_creature`); fired on the summoner, keyed by the summoner's entry, payload is
  the summon (guid + entry). Gated to summoner-is-creature (a player's guardian/totem raises no
  keyed creature event). Deferred queue.
- ✅ on_creature_summoned_despawn (Eluna `CREATURE_EVENT_ON_SUMMONED_CREATURE_DESPAWN`) —
  `remove_temp_summon` (captured before the state is dropped); same summoner-entry keying + gate.
- ✅ on_creature_summoned_died (Eluna `CREATURE_EVENT_ON_SUMMONED_CREATURE_DIED`) — the
  SummonedCreatureJustDied funnel in `kill_creature`; same summoner-entry keying + gate.
- ✅ on_creature_reach_wp (Eluna `CREATURE_EVENT_ON_WAYPOINT_REACHED`) — `tick_patrols`
  (`WaypointMovementGenerator::OnArrived`); fires when a native-path patroller arrives at a
  waypoint, point id = the 0-based node index. Deferred queue (guid + point).
- ✅ on_creature_receive_emote (Eluna `CREATURE_EVENT_ON_RECEIVE_EMOTE`) — the `ReceiveEmote`
  funnel in `player_text_emote`; fires when a player aims a text-emote at the creature, keyed by
  the targeted creature's entry (guid + player + text-emote id). Deferred queue.
- ✅ on_creature_quest_accept (Eluna `CREATURE_EVENT_ON_QUEST_ACCEPT`) — `questgiver_accept_quest`,
  the same accept funnel as the native `on_quest_accept` hook, keyed by the questgiver's entry and
  gated to creature givers (a gameobject questgiver is the GO seam's concern). guid + player + quest.
- ✅ on_creature_quest_reward (Eluna `CREATURE_EVENT_ON_QUEST_REWARD`) — `questgiver_choose_reward`,
  fired once the turn-in is committed (capacity checks passed), keyed by the questgiver's entry,
  creature-gated. guid + player + quest.
- ✅ on_creature_damage_taken (Eluna `CREATURE_EVENT_ON_DAMAGE_TAKEN`) — the `apply_damage`
  chokepoint (same point as the native `damage_taken` script hook), keyed by the victim's entry,
  creature-gated, post-absorb damage. guid + attacker + damage.
- ✅ on_creature_corpse_removed (Eluna `CREATURE_EVENT_ON_CORPSE_REMOVED`) — `remove_decayed_corpse`,
  when the body leaves the map ahead of respawn. Keyed by entry (guid).
- ✅ on_creature_spell_hit_target (Eluna `CREATURE_EVENT_ON_SPELL_HIT_TARGET`) — `land_spell` (same
  point as the native `spell_hit_target` hook), keyed by the casting creature's entry; fires once
  per struck target (guid + target + spell).
- ✅ on_creature_hit_by_spell (Eluna `CREATURE_EVENT_ON_SPELL_HIT`) — `land_spell` (same point as the
  native `spell_hit` hook), keyed by the struck creature's entry (guid + caster + spell).
- ✅ on_creature_dummy_effect (Eluna `CREATURE_EVENT_ON_DUMMY_EFFECT`) — the `DUMMY` and
  `SCRIPT_EFFECT` arms of the effect loop, fired on the target creature, keyed by its entry
  (guid + caster + spell + effect slot index).
- ✅ on_creature_summoned (Eluna `CREATURE_EVENT_ON_SUMMONED`) — the summon's OWN event at the
  `temp_summon_creature` JustSummoned funnel (beside the summoner-keyed just_summoned), keyed by the
  summon's entry, carrying the summoner guid (any unit; not gated). guid + summoner.
- ✅ on_creature_dialog_status (Eluna `CREATURE_EVENT_ON_DIALOG_STATUS`) — `questgiver_status_query`,
  when a player queries a creature questgiver's floating-icon status, keyed by the creature's entry,
  creature-gated. guid + player + status byte.
- ✅ on_creature_remove (Eluna `CREATURE_EVENT_ON_REMOVE`) — a live creature leaving the world:
  `despawn_creature` (scripted despawn) and `remove_temp_summon` (temp-summon removal; fires beside
  the summoner-keyed summoned_despawn). Death uses on_creature_death / on_creature_corpse_removed
  instead. Keyed by entry (guid).
- ✅-alias on_creature_add (Eluna `CREATURE_EVENT_ON_ADD`) — the same map-add point as
  on_creature_spawn (`place_creature`); not double-wired — register on_creature_spawn for it.
- 🧱 on_creature_owner_attacked / on_creature_owner_attacked_at (Eluna `..._ON_OWNER_ATTACKED(_AT)`)
  — these fire on a pet/guardian when ITS OWNER is attacked. The guardian→owner link exists
  (`guardian_owner`), but `apply_damage` has no reverse fan-out from a damaged owner to its
  guardians, and pets are minimal here (no PetAI owner-assist edge). Wiring it would need a new
  owner-damage→guardian notify pass; deferred as a separate engine change, not a plugin wiring.
- 🧱 on_creature_move_in_los (Eluna `CREATURE_EVENT_ON_MOVE_IN_LINE_OF_SIGHT`) — the engine's
  `move_in_line_of_sight` is a tick-driven re-scan (`ai_tick`): it re-dispatches for EVERY unit a
  sighting creature can see EVERY 500ms tick, with no movement-relocation edge, no per-pair
  throttle, and no entered-sight set-diff. Exposing it to plugins would fire O(sighters×seen) times
  per tick with no discrete event semantics (a plugin would get ~2 fires/sec per visible unit even
  when nothing moves). A faithful per-move "entered sight" edge needs a per-creature seen-set diff
  subsystem that does not exist; building that is a separate engine change, not a plugin wiring.

- ✅ on_creature_ai_update (Eluna `CREATURE_EVENT_ON_AIUPDATE`) — `ai_tick`, a per-tick update for
  every live creature of a plugin-registered entry. Gated by a load-time `plugin_creature_entries`
  set (the union of every loaded plugin's keyed creature entries, on `MapState`, refreshed on
  reload): the common case (no creature-event plugin) skips the per-tick map scan entirely, and even
  with one loaded only creatures of a registered entry are pushed; the drain's per-entry `handles_`
  check then narrows to entries that specifically registered for ai-update. `diff` = the tick ms.

Remaining: on_pre_combat is a ✅-alias of on_enter_combat (same begin-combat edge — not double-wired).
The rest of the keyed creature surface is wired or marked 🧱 above.

## GameObject events (`RegisterGameObjectEvent`) — keyed by entry


Keyed registration seam BUILT (parallel to creature): `#[plugin(gameobject = <entry>)]` +
`Registration::GameObjectEvent { entry, kind }` (host `gameobject_events` list +
`handles_gameobject_X(entry)` per-entry scan + the keyless `dispatch_keyless` shuttle).

- ✅ on_gameobject_use (Eluna `GAMEOBJECT_EVENT_ON_USE`) — `gameobject_use` via the deferred
  queue (gameobject guid + using player).
- ✅ on_gameobject_spawn (Eluna `GAMEOBJECT_EVENT_ON_SPAWN`) — `place_gameobject` via the
  deferred queue (gameobject guid).
- ✅ on_gameobject_quest_accept (Eluna `GAMEOBJECT_EVENT_ON_QUEST_ACCEPT`) — `questgiver_accept_quest`,
  the GameObject branch of the giver-kind match (beside the creature one), keyed by the GO entry
  (guid + player + quest).
- ✅ on_gameobject_dialog_status (Eluna `GAMEOBJECT_EVENT_ON_DIALOG_STATUS`) — `questgiver_status_query`,
  the GameObject branch, keyed by the GO entry (guid + player + status byte).
- 🧱 on_gameobject_damaged / on_gameobject_destroyed (Eluna `..._ON_DAMAGED`/`_ON_DESTROYED`) —
  vanilla 1.12 GameObjects have NO health / destructible state (destructible GOs arrive in WotLK);
  there is no GO damage funnel to hook.
- 🧱 on_gameobject_loot_state_changed / on_go_state_changed (Eluna `..._ON_LOOT_STATE_CHANGE`/
  `_ON_GO_STATE_CHANGED`) — GO `GAMEOBJECT_STATE` is toggled inline at each use/respawn site (no
  central loot-state machine or state-change funnel to hook); exposing it would mean scattering a
  push across every inline `broadcast_raw_near(GAMEOBJECT_STATE)`, with no single edge.
(the keyed gameobject surface — use, spawn, quest_accept, dialog_status — is wired above;
damaged/destroyed/loot_state are 🧱 as noted.)

## Item events (`RegisterItemEvent`) — keyed by entry


Keyed registration seam BUILT (parallel to gameobject): `#[plugin(item = <entry>)]` (literal
item entry; there is no item-entry id kind for installer-owned items) + `Registration::ItemEvent
{ entry, kind }` (host `item_events` list + `handles_item_use(entry)` + the keyless shuttle).

- ✅ on_item_use (Eluna `ITEM_EVENT_ON_USE`) — `use_item` (after the CanUseItem gate) via the
  deferred queue (item guid + using player). on_item_query is 🧱 (CMSG_ITEM_QUERY_SINGLE is a
  session-level query handled in the binary with no map task / no item entity — it would need the
  world/session host; low value, it is a pure data lookup).
- ✅ on_item_expire (Eluna `ITEM_EVENT_ON_EXPIRE`) — `tick_item_durations`, when a time-limited
  item's duration runs out and it is destroyed (keyed by item entry; item guid + owner). The
  destroy also fires on_item_remove.
- ✅ on_item_remove (Eluna `ITEM_EVENT_ON_REMOVE`) — the `destroy_item` full-removal chokepoint
  (player `CMSG_DESTROYITEM`, duration expiry, any full destroy), keyed by item entry (guid + owner).
  A partial stack-shrink is not a removal and does not fire it.
- 🧱 on_item_quest_accept (Eluna `ITEM_EVENT_ON_QUEST_ACCEPT`) — item-started quests pass an item
  guid as the questgiver, but items are not map entities and item guids do not encode the template
  entry, so there is no clean per-item-entry funnel to key on (resolving it would need a fragile
  bag-scan for a giver guid that may already be consumed). The accept itself still works via
  `questgiver_accept_quest`; only the keyed item event lacks a funnel.
- ✅ on_item_equip / on_item_unequip (`ITEM_EVENT_ON_EQUIP` / `ITEM_EVENT_ON_UNEQUIP`) — keyed by
  item entry, fired from the single `move_item` funnel when an item crosses a worn equipment slot
  boundary (`bag == BUILTIN_BAG && slot <= LAST_EQUIPMENT_SLOT`). A swap tests both the moved item
  and the displaced item for their own transitions; an equip-slot-to-equip-slot move (both stay
  worn) fires nothing.
- ✅-alias on_item_add ≈ on_item_use's sibling: an item entering bags has no distinct Eluna-style
  edge here beyond loot (`on_loot_item` player event); on_item_dummy_effect is covered by the
  spell-side on_creature_dummy_effect / the keyed-spell effect hooks.

## Gossip events (`Register{Creature,GameObject,Item,Player}GossipEvent`)

on_hello, on_select → ✅ for creature + player gossip. 🧱 for gameobject + item gossip:
in vanilla a gameobject/item interaction is a `use` (handled by `on_gameobject_use` /
`on_item_use`), not a distinct gossip-menu dispatch the plugin gossip seam can key — there
is no GO/item gossip funnel separate from use.

## Guild / Group / BG / Instance — world-scoped

**BattleGround** (Eluna `RegisterBGEvent`) — fired per-map from the BG map task:
- ✅ on_bg_start (`BG_EVENT_ON_START`) — `tick_bg_warmup` at the doors-open edge (warmup ended),
  via the per-map keyless server-event seam (map id + instance).
- ✅ on_bg_end (`BG_EVENT_ON_END`) — `bg_reward_end_of_match`, the shared end-of-match funnel for
  all three BGs (WSG/AB/AV, normal + premature), with the winning team (0=Alliance, 1=Horde).
- ✅-alias on_bg_create / on_bg_pre_destroy — a BG map is a map instance: its creation is
  `on_map_create` and its teardown is `on_map_destroy` (already wired); not double-wired.

**Instance** (Eluna `RegisterInstanceEvent`) — these are the native `InstanceData`/`MapScript`
hooks, which in our engine coincide with map/spawn events already exposed:
- ✅-alias on_instance_create ≈ on_map_create (the map-script is built at map creation).
- ✅-alias on_instance_player_enter ≈ on_map_player_enter.
- ✅-alias on_instance_creature_create ≈ on_creature_spawn (fires for every creature placed,
  instance spawns included).
- ✅-alias on_instance_gameobject_create ≈ on_gameobject_spawn.
- ✅-alias on_instance_update ≈ on_world_update (the per-tick map update).
- 🧱 on_instance_check_encounter / on_instance_load — the encounter-progress + persisted-state
  load are internal `InstanceData` machinery with no discrete per-event edge to expose; a plugin
  registers the relevant creature/spawn/death events instead.

**Guild** (Eluna `RegisterGuildEvent`) — world-registry-owned, routed through the `WorldEvents` sink
(fired from inside the `GuildRegistry` methods, which the load path bypasses via direct
reconstruction):
- ✅ on_guild_create (`GUILD_EVENT_ON_CREATE`) — `GuildRegistry::create` (guild id + leader + name).
- ✅ on_guild_add_member (`..._ON_ADD_MEMBER`) — `GuildRegistry::add_member` (guild id + player).
- ✅ on_guild_remove_member (`..._ON_REMOVE_MEMBER`) — `GuildRegistry::remove_member`.
- ✅ on_guild_disband (`..._ON_DISBAND`) — `GuildRegistry::disband` (guild id).
- 🧱 on_guild_motd / on_guild_info_change / on_guild_leader_change — text/metadata setters with no
  single funnel exposed; a plugin reads the guild via the host accessors when it needs them.

**Group** (Eluna `RegisterGroupEvent`) — world-registry-owned, same `WorldEvents` sink (fired from
the `GroupRegistry` chokepoints; load uses `from_loaded`):
- ✅ on_group_create (`GROUP_EVENT_ON_CREATE`) — `invite` (first invite forms the group) +
  `create_lfg_party` (LFG matcher), group id + leader.
- ✅ on_group_member_add (`..._ON_MEMBER_ADD`) — `accept` + `add_to_group` + `create_lfg_party`.
- ✅ on_group_member_remove (`..._ON_MEMBER_REMOVE`) — the shared `remove` helper (leave/kick).
- ✅ on_group_disband (`..._ON_DISBAND`) — `remove` when the party drops below two members.
- 🧱 on_group_leader_change — leadership handoff happens inside `Group::remove_member`'s
  `_chooseLeader` with no discrete event edge surfaced; deferred.

## Spell events (`RegisterSpellEvent`) — keyed by spell id

The classic Eluna `SpellEvents` enum (transcribed from `Hooks.h`) is 23 hooks. A **keyed-spell
seam** is now built — `#[plugin(spell = <id>)]` + `SpellEventKind` + `handles_X(spell)` per-id scan +
the deferred queue — mirroring the keyed creature/item seams.

- ✅ on_cast (`SPELL_EVENT_ON_CAST`) — `begin_cast` (`Spell::prepare` chokepoint), keyed by spell id,
  fires for whatever caster reaches prepare. `on-cast-spell(caster, spell)`. Distinct from the
  player-event `on_spell_cast`.
- ✅ on_hit (`SPELL_EVENT_ON_HIT`) — `land_spell` (per struck target, any caster/target kind).
  `on-hit-spell(caster, target, spell)`.
- ✅ on_aura_application (`SPELL_EVENT_ON_AURA_APPLICATION`) — `apply_spell_auras` after the has-aura
  gate, keyed by spell id (caster + target).
- ✅ on_periodic_tick (`SPELL_EVENT_ON_PERIODIC_TICK`) — the `process_auras` `due_ticks` chokepoint;
  every periodic aura tick (damage/heal/energize/trigger) passes through it (holder + caster).

- ✅ on_proc (`SPELL_EVENT_ON_PROC`) — the `trigger_procs` `fired` loop (a proc aura actually fired),
  keyed by the proc aura's spell id (proccer + counterparty).
- ✅-alias on_before_cast/on_after_cast ≈ on_cast, on_before_hit/on_after_hit ≈ on_hit — our pipeline
  has a single cast-start edge (`begin_cast`) and a single per-target landing edge (`land_spell`);
  there are no distinct before/after sub-edges to expose. Register on_cast/on_hit for these.
- 🧱 on_dispel (`SPELL_EVENT_ON_DISPEL`) — `dispel` has the removed aura spell ids but no
  dispeller/caster in scope (it takes only the target + type + count), so it cannot supply the
  (dispeller, target, spell) an ON_DISPEL handler expects; surfacing the dispeller needs a wider
  funnel signature than the effect provides.
- ✅ on_effect_hit_target (`SPELL_EVENT_ON_EFFECT_HIT_TARGET`) — keyed by spell id, fired from
  `land_spell` (the once-per-struck-target funnel) for each non-empty effect slot (`effect != 0`,
  i.e. not `SPELL_EFFECT_NONE`), carrying the 0-based effect index — mirroring `Spell::HandleEffects`
  running once per applied effect on the target. The calc/check/target hooks remain 🧱 (bidirectional,
  below).

🧱 (the **calc / check / target-select** hooks — these return a value INTO the spell math or mutate
target selection; our fire-and-forget broadcast seam cannot thread a return value back, so they are
not representable without a bidirectional spell-hook seam the engine does not have):
on_aura_calc_amount, on_calc_periodic, on_effect_calc_absorb (return a number into the formula);
on_check_cast, on_check_proc (return a veto/decision); on_object_area_target, on_object_target,
on_dest_target (mutate the target list); on_effect_launch, on_effect_launch_target,
on_periodic_update, on_before_hit (pre-calc interception points with no fire-and-forget equivalent).

## First-party hooks (no Eluna counterpart)

Not parity items — hooks this port added because a rules-changing plugin needs them and Eluna has no
equivalent. Tagged in the source as first-party rather than `upstream:`; see `docs/porting/MAPPING.md`.

| Hook | Purpose |
|---|---|
| `on_modify_money` / `on_modify_skill_gain` / `on_modify_honor` | The amount-returning siblings of the notification hooks, each carrying a *reason* enum so a plugin can scale one reward category without touching another. (`on_give_xp` and `on_modify_reputation` are Eluna's own amount-returning forms, so they sit in the tables above.) |
| `on_death` | The victim-side "you died", for any cause. Eluna has `on_killed_by_creature` and `on_environmental_death` but no single edge; a permadeath ruleset needs one. |
| `on_can_trade` | Gates a trade at open and at accept, fired for **both** participants. |
| `on_can_send_mail` / `on_can_take_mail_item` | Gate mail in both directions. Gating only the send would let anyone hand an item to a character whose rules forbid receiving one. |
| `on_can_auction` | Gates each auction action separately — a modified client can sell or bid without asking for the window. |
| `on_can_resurrect` | Gates every route back to life through one core chokepoint (`resurrect_allowed`), including a GM's `.revive`. |
| `player.kick` / `player.send_addon_message` / `player.get_name` / `player.get_zone_name` / `player.get_gm_level` / `host.server_announce` | The host functions those hooks need to act on their verdicts. `get_gm_level` is load-bearing: plugin verbs are routed before the core command table and are therefore not tier-gated by it. |

### The bidirectional seam

An earlier revision of this document recorded that a value-returning hook was "not representable
without a bidirectional seam the engine does not have". That was true of the *notification queue*, and
is no longer true generally: the amount hooks fire from a **deferred-reward drain** in the map loop,
where the map state is owned and can be shuttled into a guest. The spell calc/check/target hooks above
remain 🧱 for the original reason — they interpose inside the spell math, not at a reward or command
boundary, so there is no point in the loop that owns the map state and still has the spell mid-flight.
See `docs/design/plugins.md` for the four dispatch mechanisms and what each costs.

## Vehicle / Packet / Achievement — 🧱 not on vanilla

Vehicles are WotLK; achievements are WotLK; raw packet hooks need a socket-level
seam. Recorded for TBC/WotLK cores.

---

**Execution:** iterate category by category (player → creature → gameobject →
item → world-scoped → spell), each event through the 5-step pipeline, committing
per batch and ticking this list. Engine-blocked (🧱) items get a one-line reason
and a follow-up, not a silent skip.
