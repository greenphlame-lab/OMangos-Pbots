//! Ports of the world-zone area triggers in `scripts/world/areatrigger_scripts.cpp` —
//! [`AreaTriggerScript`]s bound by area-trigger id. The engine dispatches these for any player
//! already inside the trigger volume, dead or a GM included; each handler applies its own upstream
//! alive / GM gate (`at_childrens_week_spot` and `at_ravenholdt` have none).
//!
//! Every world-zone area trigger whose behaviour belongs to the 1.12 classic data set is ported here.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/areatrigger_scripts.cpp`.

use world_core::quests::status;
use world_core::scripts::AreaTriggerScript;
use world_core::world::{EventCtx, TEMPFACTION_RESTORE_RESPAWN, TempSpawn};

/// quest 4291 — The Scent of Larkorwi. upstream: `areatrigger_scripts.cpp` `QUEST_SCENT_OF_LARKORWI`.
const QUEST_SCENT_OF_LARKORWI: u32 = 4_291;
/// Larkorwi Mate — summoned at the scent for the player to slay. upstream: `NPC_LARKORWI_MATE`.
const NPC_LARKORWI_MATE: u32 = 9_683;
/// How close the mate may already be before a fresh one is summoned. upstream:
/// `GetClosestCreatureWithEntry(pPlayer, NPC_LARKORWI_MATE, 25.0f, …)`.
const LARKORWI_NEARBY_RANGE: f32 = 25.0;
/// The mate's out-of-combat despawn window. upstream: `2 * MINUTE * IN_MILLISECONDS`.
const LARKORWI_DESPAWN_MS: u32 = 120_000;

/// `at_scent_larkorwi` (the 1726–1740 scent triggers): a player on The Scent of Larkorwi crossing a
/// scent summons a Larkorwi Mate to hunt — unless one is already prowling nearby.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_scent_larkorwi`.
pub struct ScentOfLarkorwi;

impl AreaTriggerScript for ScentOfLarkorwi {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: every path returns `false` — the handler always goes on. Only a living,
        // non-GM player on the quest summons: `IsAlive() && !IsGameMaster() && GetQuestStatus(…)
        // == QUEST_STATUS_INCOMPLETE`.
        if !ctx.is_alive(player)
            || ctx.is_gamemaster(player)
            || ctx.quest_status(player, QUEST_SCENT_OF_LARKORWI) != status::INCOMPLETE
        {
            return false;
        }
        // upstream: only summon when no mate (alive *or* dead) is already in range.
        if ctx
            .nearest_creature(NPC_LARKORWI_MATE, LARKORWI_NEARBY_RANGE)
            .is_some()
        {
            return false;
        }
        // The player is standing inside the scent volume, so summoning at them matches the trigger
        // centre the C++ uses (`pAt->x/y/z`). upstream: `SummonCreature(..., TEMPSPAWN_TIMED_OOC…)`.
        ctx.summon_near_source(
            NPC_LARKORWI_MATE,
            2.0,
            TempSpawn::timed_ooc(LARKORWI_DESPAWN_MS),
        );
        false
    }
}

/// quest 7632 — A Lost Master (the Ancient Leaf turn-in). upstream: `areatrigger_scripts.cpp`
/// `QUEST_ANCIENT_LEAF`.
const QUEST_ANCIENT_LEAF: u32 = 7_632;
/// The three ancients summoned for the Call Ancients event, with their fixed spawn points (x, y, z,
/// o). upstream: `areatrigger_scripts.cpp` `afSpawnLocations` (`NPC_VARTRUS`/`_STOMA`/`_HASTAT`).
const ANCIENT_SPAWNS: [(u32, (f32, f32, f32, f32)); 3] = [
    (14_524, (6_204.052, -1_172.575_7, 370.079_22, 0.860_52)), // Vartus the Ancient
    (14_525, (6_246.953_6, -1_155.985_7, 366.182_95, 2.902_69)), // Stoma the Ancient
    (14_526, (6_193.449, -1_137.834_1, 366.260_53, 5.773_32)), // Hastat the Ancient
];
/// How close an ancient may already be before the summon is skipped. upstream:
/// `GetClosestCreatureWithEntry(pPlayer, …, 50.0f)`.
const ANCIENT_NEARBY_RANGE: f32 = 50.0;
/// The ancients' timed despawn window. upstream: `5 * MINUTE * IN_MILLISECONDS`.
const ANCIENT_DESPAWN_MS: u32 = 300_000;

/// `at_ancient_leaf` (areatrigger 3587): once A Lost Master is complete, crossing the trigger calls
/// the three Felwood ancients to their grove — unless they are already standing there.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_ancient_leaf`.
pub struct AncientLeaf;

impl AreaTriggerScript for AncientLeaf {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: `if (pPlayer->IsGameMaster() || !pPlayer->IsAlive()) return false;`.
        if ctx.is_gamemaster(player) || !ctx.is_alive(player) {
            return false;
        }
        // upstream: the event only fires with the quest in its COMPLETE (ready-to-turn-in) state.
        if ctx.quest_status(player, QUEST_ANCIENT_LEAF) != status::COMPLETE {
            return false;
        }
        // upstream: skip if any of the three is already spawned nearby — and report the crossing
        // handled (`return true`).
        if ANCIENT_SPAWNS
            .iter()
            .any(|(entry, _)| ctx.nearest_creature(*entry, ANCIENT_NEARBY_RANGE).is_some())
        {
            return true;
        }
        for (entry, point) in ANCIENT_SPAWNS {
            ctx.summon_at(
                entry,
                point,
                TempSpawn::timed(ANCIENT_DESPAWN_MS),
                None,
                None,
            );
        }
        // upstream: the summoning path falls through to `return false`.
        false
    }
}

/// `at_childrens_week_spot` (3546–3552): a player on the matching orphan quest who reaches the spot
/// with the right orphan mini-pet out completes that quest. The visit is only credited when the
/// active orphan pet and the in-progress quest line up — one binding per trigger id, each carrying
/// the orphan/quest row it is keyed to (so the script knows its own trigger without an id read,
/// which the area-trigger `EventCtx` does not carry). The six (trigger, mini-pet, quest) rows are
/// bound in `lib.rs`. upstream: `areatrigger_scripts.cpp` `TriggerOrphanSpell[6][3]`
/// ({at, miniPet, quest}): (3546, 14305, 1479) / (3547, 14444, 1800) / (3548, 14305, 1558) /
/// (3549, 14444, 911) / (3550, 14444, 910) / (3552, 14305, 1687).
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_childrens_week_spot`.
pub struct ChildrensWeekSpot {
    /// The orphan mini-pet entry that must be out. upstream: `TriggerOrphanSpell[i][1]`.
    pub mini_pet: u32,
    /// The quest this spot completes. upstream: `TriggerOrphanSpell[i][2]`.
    pub quest: u32,
}

impl AreaTriggerScript for ChildrensWeekSpot {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: `IsCurrentQuest(quest)` — the quest must be in the log (any active state).
        if ctx.quest_status(player, self.quest) == status::NONE {
            return false;
        }
        // upstream: the active mini-pet entry must be this spot's orphan.
        if ctx.get_mini_pet(player) != self.mini_pet {
            return false;
        }
        ctx.complete_quest(player, self.quest);
        // upstream: the visit is the whole crossing — 3547 is also a tavern, which then does not
        // start resting.
        true
    }
}

/// quest 6681 — Lord Ravenholdt (the Manor Ravenholdt visit). upstream: `areatrigger_scripts.cpp`
/// `QUEST_MANOR_RAVENHOLDT`.
const QUEST_MANOR_RAVENHOLDT: u32 = 6_681;
/// Lord Ravenholdt — the kill-credit NPC the visit grants. upstream: `NPC_RAVENHOLDT`.
const NPC_RAVENHOLDT: u32 = 13_936;

/// `at_ravenholdt` (the Ravenholdt manor trigger): a player with Manor Ravenholdt in progress is
/// granted the Lord Ravenholdt credit on entering (the quest's "meet" objective).
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_ravenholdt`.
pub struct Ravenholdt;

impl AreaTriggerScript for Ravenholdt {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: `GetQuestStatus(...) == QUEST_STATUS_INCOMPLETE`.
        if ctx.quest_status(player, QUEST_MANOR_RAVENHOLDT) == status::INCOMPLETE {
            ctx.kill_credit(player, NPC_RAVENHOLDT);
        }
        false
    }
}

/// quest 273 — Resupplying the Excavation. upstream: `areatrigger_scripts.cpp`
/// `QUEST_RESUPPLYING_THE_EXCAVATION`.
const QUEST_RESUPPLYING_EXCAVATION: u32 = 273;
/// Miran (the escort NPC who must be present). upstream: `NPC_MIRAN`.
const NPC_MIRAN: u32 = 1_379;
/// Saean (the Dark Iron leader turned hostile / summoned). upstream: `NPC_SAEAN`.
const NPC_SAEAN: u32 = 1_380;
/// Huldar (the second escort NPC who must be present). upstream: `NPC_HULDAR`.
const NPC_HULDAR: u32 = 2_057;
/// Dark Iron Ambusher (the two adds Saean calls in). upstream: `NPC_DARK_IRON_AMBUSHER`.
const NPC_DARK_IRON_AMBUSHER: u32 = 1_981;
/// The hostile faction template the ambushers (and Saean) adopt. upstream: `FACTION_HOSTILE = 14`.
const FACTION_HOSTILE: u32 = 14;
/// Miran's ambush warning line. upstream: `SAY_MIRAN_AMBUSH = -1010029`.
const SAY_MIRAN_AMBUSH: i32 = -1_010_029;
/// How far the trigger searches for the quest NPCs. upstream: `GetClosestCreatureWithEntry(..., 60.0f)`.
const HULDAR_SEARCH_RANGE: f32 = 60.0;
/// The ambushers' corpse-timed despawn. upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 25000`.
const AMBUSHER_DESPAWN_MS: u32 = 25_000;
/// Saean's spawn point when he is not already present. upstream: `m_miranAmbushSpawns[0]`.
const SAEAN_SPAWN: (f32, f32, f32, f32) = (-5_760.73, -3_437.71, 305.54, 2.41);
/// The two Dark Iron Ambusher spawn points. upstream: `m_miranAmbushSpawns[1..2]`.
const AMBUSHER_SPAWNS: [(f32, f32, f32, f32); 2] = [
    (-5_759.85, -3_441.29, 305.57, 2.24),
    (-5_757.75, -3_437.61, 304.32, 2.56),
];

/// `at_huldar_miran` (areatrigger 171): with Resupplying the Excavation in progress and the escort
/// NPCs Miran and Huldar present, crossing the trigger completes the quest, has Miran warn of the
/// ambush, and (unless the NPCs are already fighting) turns Saean hostile — summoning him plus two
/// Dark Iron Ambushers if they are not already out.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_huldar_miran`.
pub struct HuldarMiran;

impl AreaTriggerScript for HuldarMiran {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: a dead player or a GM does nothing, and the quest must be actively in progress
        // (not none/complete) — `!IsAlive() || IsGameMaster() || status COMPLETE || NONE`.
        if !ctx.is_alive(player)
            || ctx.is_gamemaster(player)
            || ctx.quest_status(player, QUEST_RESUPPLYING_EXCAVATION) != status::INCOMPLETE
        {
            return false;
        }
        let (Some(miran), Some(huldar)) = (
            ctx.nearest_creature(NPC_MIRAN, HULDAR_SEARCH_RANGE),
            ctx.nearest_creature(NPC_HULDAR, HULDAR_SEARCH_RANGE),
        ) else {
            // upstream: quest NPCs not available — do nothing.
            return false;
        };

        // upstream: Miran warns, and the quest is completed.
        ctx.creature_text(miran, SAY_MIRAN_AMBUSH, None);
        ctx.complete_quest(player, QUEST_RESUPPLYING_EXCAVATION);

        // upstream: if the NPCs are already fighting, skip the spawn to prevent double ambushes.
        if ctx.in_combat(miran) || ctx.in_combat(huldar) {
            return true;
        }

        // upstream: reuse Saean if he is up (turn him hostile), else summon him hostile. `saean` is
        // EMPTY only if the summon failed — the C++ `if (m_saean && …)` ambusher guard below.
        let saean = if let Some(existing) = ctx.nearest_creature(NPC_SAEAN, HULDAR_SEARCH_RANGE) {
            ctx.set_creature_faction_temporary(
                existing,
                FACTION_HOSTILE,
                TEMPFACTION_RESTORE_RESPAWN,
            );
            existing
        } else {
            let summoned = ctx.summon_at(
                NPC_SAEAN,
                SAEAN_SPAWN,
                TempSpawn::corpse_timed(AMBUSHER_DESPAWN_MS),
                None,
                None,
            );
            ctx.set_creature_faction_temporary(
                summoned,
                FACTION_HOSTILE,
                TEMPFACTION_RESTORE_RESPAWN,
            );
            summoned
        };

        // upstream: spawn the two ambushers only when Saean exists and none are already out.
        if !saean.is_empty()
            && ctx
                .nearest_creature(NPC_DARK_IRON_AMBUSHER, HULDAR_SEARCH_RANGE)
                .is_none()
        {
            for spawn in AMBUSHER_SPAWNS {
                ctx.summon_at(
                    NPC_DARK_IRON_AMBUSHER,
                    spawn,
                    TempSpawn::corpse_timed(AMBUSHER_DESPAWN_MS),
                    Some(player),
                    None,
                );
            }
        }
        true
    }
}

/// quest 8735 — Nightmare's Corruption (the Twilight Grove summon). upstream:
/// `areatrigger_scripts.cpp` `QUEST_NIGHTMARE_CORRUPTION`.
const QUEST_NIGHTMARE_CORRUPTION: u32 = 8_735;
/// Twilight Corrupter — the world boss the trigger calls. upstream: `NPC_TWILIGHT_CORRUPTER`.
const NPC_TWILIGHT_CORRUPTER: u32 = 15_625;
/// Fragment of the Nightmare — the item that, once held, stops the trigger refiring. upstream:
/// `ITEM_FRAGMENT_NIGHTMARE`.
const ITEM_FRAGMENT_NIGHTMARE: u32 = 21_149;
/// The Twilight Corrupter's spawn whisper. upstream: `SAY_TWILIGHT_CORRUPTER_SPAWN = -1000411`.
const SAY_TWILIGHT_CORRUPTER_SPAWN: i32 = -1_000_411;
/// How far the trigger looks for an already-spawned Corrupter. upstream:
/// `GetClosestCreatureWithEntry(..., 500.0f)`.
const TWILIGHT_SEARCH_RANGE: f32 = 500.0;
/// The Corrupter's out-of-combat despawn window. upstream: `30 * MINUTE * IN_MILLISECONDS`.
const TWILIGHT_DESPAWN_MS: u32 = 1_800_000;
/// The Twilight Corrupter's fixed spawn point. upstream: `m_twilightCorrupterSpawn`.
const TWILIGHT_CORRUPTER_SPAWN: (f32, f32, f32, f32) = (-10_326.3, -487.423, 50.1127, 5.736_92);

/// `at_twilight_grove` (areatrigger 4017): a player on Nightmare's Corruption who does not yet hold
/// the Fragment of the Nightmare summons the Twilight Corrupter (which whispers as it spawns) —
/// unless one is already up.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_twilight_grove`.
pub struct TwilightGrove;

impl AreaTriggerScript for TwilightGrove {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: skip a dead player or a GM, no/complete quest, or once the player already holds
        // the fragment.
        if !ctx.is_alive(player)
            || ctx.is_gamemaster(player)
            || ctx.quest_status(player, QUEST_NIGHTMARE_CORRUPTION) != status::INCOMPLETE
            || ctx.has_item_count(player, ITEM_FRAGMENT_NIGHTMARE, 1)
        {
            return false;
        }
        // upstream: do nothing more if the Corrupter is already spawned (`return true`).
        if ctx
            .nearest_creature(NPC_TWILIGHT_CORRUPTER, TWILIGHT_SEARCH_RANGE)
            .is_some()
        {
            return true;
        }
        let corrupter = ctx.summon_at(
            NPC_TWILIGHT_CORRUPTER,
            TWILIGHT_CORRUPTER_SPAWN,
            TempSpawn::timed_ooc(TWILIGHT_DESPAWN_MS),
            None,
            None,
        );
        // upstream: the Corrupter whispers its spawn line to the summoning player; a summon that
        // failed falls through to `return false`.
        if corrupter.is_empty() {
            return false;
        }
        ctx.creature_text(corrupter, SAY_TWILIGHT_CORRUPTER_SPAWN, Some(player));
        true
    }
}

// ───────────────────────────── at_wondervolt ─────────────────────────────

/// The Winter Veil costume auras a player may already wear (skipping a re-transform). upstream:
/// `areatrigger_scripts.cpp` `uint32 transformSpells[4] = {26272, 26157, 26273, 26274}`.
const WONDERVOLT_COSTUME_AURAS: [u32; 4] = [26_272, 26_157, 26_273, 26_274];
/// The PX-238 Winter Wondervolt trap the trigger fires. upstream: `areatrigger_scripts.cpp`
/// `GO_WONDERVOLT_TRAP`.
const GO_WONDERVOLT_TRAP: u32 = 180_797;
/// How far the trigger looks for its trap. upstream: `GetClosestGameObjectWithEntry(player, …, 20.0f)`.
const WONDERVOLT_TRAP_RANGE: f32 = 20.0;

/// `at_wondervolt` (areatrigger 4026–4032): a player crossing one of the Winter Veil zap pads springs
/// the nearby PX-238 Winter Wondervolt trap (which rolls a random costume on them) — unless they are
/// already wearing one of the four costumes.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_wondervolt`.
pub struct Wondervolt;

impl AreaTriggerScript for Wondervolt {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: a GM crossing the pad is ignored.
        if ctx.is_gamemaster(player) {
            return false;
        }
        // upstream: skip a player who already wears one of the four costume transforms.
        if WONDERVOLT_COSTUME_AURAS
            .iter()
            .any(|&aura| ctx.unit_has_aura(player, aura))
        {
            return false;
        }
        // upstream: `wondervolt->Use(player)` — fire the trap on the entering player, which handles
        // the crossing.
        let Some(trap) = ctx.nearest_gameobject_guid(GO_WONDERVOLT_TRAP, WONDERVOLT_TRAP_RANGE)
        else {
            return false;
        };
        ctx.use_gameobject(trap);
        true
    }
}

// ───────────────────────────── at_stormwind_recruiter ─────────────────────────────

/// Justine Demalier — the recruiter the trigger pokes. upstream: `areatrigger_scripts.cpp`
/// `NPC_JUSTINE_DEMALIER`.
const NPC_JUSTINE_DEMALIER: u32 = 12_481;
/// quest 6182 — The First and the Last. upstream: `QUEST_THE_FIRST_AND_THE_LAST`.
const QUEST_THE_FIRST_AND_THE_LAST: u32 = 6182;
/// How close Justine must be for the trigger to greet through her. upstream:
/// `GetClosestCreatureWithEntry(player, NPC_JUSTINE_DEMALIER, 20.0f)`.
const JUSTINE_RANGE: f32 = 20.0;
/// `TEAM_ALLIANCE` as [`EventCtx::player_team`] reports it (0 = Alliance). upstream: the
/// `player->GetTeam() != ALLIANCE` gate.
const TEAM_ALLIANCE: u8 = 0;

/// `at_stormwind_recruiter` (areatrigger 2746): an Alliance player who has not yet finished The First
/// and the Last, entering the recruiting office, pokes Justine Demalier's DB-`EventAI`
/// `EVENT_T_RECEIVE_AI_EVENT` (with the player as the invoker) so she greets the would-be recruit —
/// unless she is already in combat.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_stormwind_recruiter`.
pub struct StormwindRecruiter;

impl AreaTriggerScript for StormwindRecruiter {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: skip a GM, the Horde, or anyone who already turned the quest in.
        if ctx.is_gamemaster(player)
            || ctx.player_team(player) != TEAM_ALLIANCE
            || ctx.quest_rewarded(player, QUEST_THE_FIRST_AND_THE_LAST)
        {
            return false;
        }
        // upstream: poke Justine's received-event, but only when she is not already fighting.
        if let Some(justine) = ctx.nearest_creature(NPC_JUSTINE_DEMALIER, JUSTINE_RANGE)
            && !ctx.in_combat(justine)
        {
            ctx.notify_ai_event(justine);
        }
        false
    }
}

/// Hive'Ashi Drone — the Silithus tower wave summon. upstream: `world_kalimdor.h`
/// `NPC_HIVE_ASHI_DRONES`.
const NPC_HIVE_ASHI_DRONES: u32 = 13_136;
/// The three Hive'Ashi Drone spawn points around the tower (x, y, z, o). upstream:
/// `world_map_scripts.h` `aSpawnLocations[POS_IDX_HIVE_DRONES_START..=STOP]`.
const HIVE_DRONE_SPAWNS: [(f32, f32, f32, f32); 3] = [
    (-7_185.94, 443.29, 26.59, 4.845_8),
    (-7_180.59, 441.33, 26.68, 4.179_8),
    (-7_176.63, 437.42, 26.84, 3.934_8),
];
/// The drones' timed despawn window. upstream: `5 * MINUTE * IN_MILLISECONDS`.
const HIVE_DRONE_DESPAWN_MS: u32 = 300_000;

/// `at_hive_tower` (areatrigger 3146): entering the Hive'Ashi tower in Silithus summons three
/// Hive'Ashi Drones — unless a wave is still on its 5-minute cooldown. The summon flips the Kalimdor
/// map's `TYPE_HIVE` slot to in-progress, which starts the map's 5-minute timer that resets the slot
/// (re-arming the trigger). The continent map's `VariableManager`/timer infra and the `map_get_data`
/// /`map_set_data` facade now exist, so this is ported.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_hive_tower`.
pub struct HiveTower;

impl AreaTriggerScript for HiveTower {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        // upstream: only summon when no wave is active (the 5-minute timer has elapsed and reset the
        // slot back to NOT_STARTED). `TYPE_HIVE` is slot 1 of the Kalimdor map.
        if ctx.map_get_data(crate::kalimdor::world_kalimdor::TYPE_HIVE)
            != world_core::scripts::ENCOUNTER_NOT_STARTED
        {
            return false;
        }
        // upstream: only a living, non-GM player summons — `if (player->IsAlive() &&
        // !player->IsGameMaster())`, else `return false`.
        let player = ctx.source();
        if !ctx.is_alive(player) || ctx.is_gamemaster(player) {
            return false;
        }
        // upstream: spawn three Hive'Ashi Drones for 5 minutes around the tower.
        for point in HIVE_DRONE_SPAWNS {
            ctx.summon_at(
                NPC_HIVE_ASHI_DRONES,
                point,
                TempSpawn::timed_or_dead(HIVE_DRONE_DESPAWN_MS),
                None,
                None,
            );
        }
        // upstream: `SetData(TYPE_HIVE, IN_PROGRESS)` — start the map's reset timer.
        ctx.map_set_data(
            crate::kalimdor::world_kalimdor::TYPE_HIVE,
            world_core::scripts::ENCOUNTER_IN_PROGRESS,
        );
        true
    }
}

/// "WANTED: Murkdeep!" (quest 4740). upstream: `world_kalimdor.h` `QUEST_WANTED_MURKDEEP`.
const QUEST_WANTED_MURKDEEP: u32 = 4_740;
/// Murkdeep — the quest target. The trigger checks no fresh wave starts while he is up. upstream:
/// `world_kalimdor.h` `NPC_MURKDEEP`.
const NPC_MURKDEEP: u32 = 10_323;
/// Greymist Coastrunner — the opening wave. The trigger refuses to re-arm while one is still around
/// (alive or as a corpse). upstream: `world_kalimdor.h` `NPC_GREYMIST_COASTRUNNNER`.
const NPC_GREYMIST_COASTRUNNER: u32 = 2_202;
/// How far around the trigger a lingering coastrunner blocks a fresh wave. upstream:
/// `GetClosestCreatureWithEntry(pPlayer, NPC_GREYMIST_COASTRUNNNER, 60.0f, …)`.
const MURKDEEP_COASTRUNNER_RANGE: f32 = 60.0;
/// How far around the trigger Murkdeep himself blocks a fresh wave — the C++ checks the map-wide
/// stored guid; the whole event is confined to one shore cove, so a generous range is equivalent.
/// upstream: `GetSingleCreatureFromStorage(NPC_MURKDEEP, true)`.
const MURKDEEP_BOSS_RANGE: f32 = 100.0;

/// `at_murkdeep` (areatrigger 1966): a player on "WANTED: Murkdeep!" crossing the Darkshore cove
/// trigger starts the escalation by raising the Kalimdor map's [`TYPE_MURKDEEP`] slot, which scatters
/// the opening three Greymist Coastrunners. The map's `on_creature_killed` hook then drives the rest
/// (3 coastrunners → 2 warriors → Murkdeep + a hunter). A fresh wave is suppressed while Murkdeep is
/// already up or any coastrunner is still around.
///
/// The C++ summons the three coastrunners straight from the trigger; here the scatter-summon
/// primitive lives map-side (`SummonCreatureScatter`), so the trigger hands off through a data slot
/// the way `at_hive_tower` does — same observable behaviour, the spawn just runs on the map task.
///
/// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_murkdeep`.
pub struct Murkdeep;

impl AreaTriggerScript for Murkdeep {
    fn on_trigger(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        // upstream: only a living, non-GM, in-progress quest taker starts the event —
        // `IsAlive() && !IsGameMaster() && GetQuestStatus(…) == QUEST_STATUS_INCOMPLETE`.
        if !ctx.is_alive(player)
            || ctx.is_gamemaster(player)
            || !ctx.quest_incomplete(player, QUEST_WANTED_MURKDEEP)
        {
            return false;
        }
        // upstream: skip if Murkdeep is already spawned, or a coastrunner (dead or alive) is still
        // around — the event has already been kicked off and not yet cleared.
        if ctx
            .nearest_creature(NPC_MURKDEEP, MURKDEEP_BOSS_RANGE)
            .is_some()
            || ctx
                .nearest_creature(NPC_GREYMIST_COASTRUNNER, MURKDEEP_COASTRUNNER_RANGE)
                .is_some()
        {
            // upstream: `return true` — the event already owns the crossing.
            return true;
        }
        // upstream: the trigger's `for (i = 0; i < 3) SummonCreature(coastrunner)` loop, run by the
        // map's `TYPE_MURKDEEP` SetData arm so it can use the map-side scatter primitive.
        ctx.map_set_data(
            crate::kalimdor::world_kalimdor::TYPE_MURKDEEP,
            world_core::scripts::ENCOUNTER_IN_PROGRESS,
        );
        // upstream: the summoning path falls through to `return false`.
        false
    }
}

// ---------------------------------------------------------------------------------------------
// Nothing remains held back from `areatrigger_scripts.cpp`: every world-zone area trigger whose
// behaviour belongs to the 1.12 classic data set is ported above.
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{
        ANCIENT_SPAWNS, HIVE_DRONE_DESPAWN_MS, HIVE_DRONE_SPAWNS, NPC_GREYMIST_COASTRUNNER,
        NPC_HIVE_ASHI_DRONES, NPC_HULDAR, NPC_LARKORWI_MATE, NPC_MIRAN, NPC_MURKDEEP,
        QUEST_ANCIENT_LEAF, QUEST_RESUPPLYING_EXCAVATION, QUEST_SCENT_OF_LARKORWI,
        QUEST_WANTED_MURKDEEP,
    };

    #[test]
    fn scent_larkorwi_ids_match_upstream() {
        assert_eq!(QUEST_SCENT_OF_LARKORWI, 4_291);
        assert_eq!(NPC_LARKORWI_MATE, 9_683);
    }

    #[test]
    fn ancient_leaf_summons_the_three_ancients() {
        // upstream: afSpawnLocations — Vartus, Stoma, Hastat.
        assert_eq!(QUEST_ANCIENT_LEAF, 7_632);
        let entries: Vec<u32> = ANCIENT_SPAWNS.iter().map(|(entry, _)| *entry).collect();
        assert_eq!(entries, vec![14_524, 14_525, 14_526]);
    }

    #[test]
    fn hive_tower_summons_three_drones_for_five_minutes() {
        // upstream: 3 Hive'Ashi Drones (13136) on a 5-minute timer.
        assert_eq!(NPC_HIVE_ASHI_DRONES, 13_136);
        assert_eq!(HIVE_DRONE_SPAWNS.len(), 3);
        assert_eq!(HIVE_DRONE_DESPAWN_MS, 300_000);
    }

    /// The scent summons a mate only for a living, non-GM player on the quest: the dispatcher
    /// hands every crossing on, so the script owns the gate.
    /// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_scent_larkorwi` (`IsAlive() &&
    /// !IsGameMaster() && GetQuestStatus(...) == QUEST_STATUS_INCOMPLETE`)
    #[tokio::test]
    async fn the_scent_answers_only_a_living_non_gm_player() {
        use shared::ObjectGuid;
        use world_core::scripts::AreaTriggerScript;
        use world_core::world::testkit::ScriptHarness;

        for (setup, summons) in [
            (None, true),
            (
                Some(ScriptHarness::kill_player as fn(&mut ScriptHarness, ObjectGuid)),
                false,
            ),
            (Some(ScriptHarness::set_gamemaster), false),
        ] {
            let mut map = ScriptHarness::new();
            let player = map.spawn_player();
            map.take_quest(player, QUEST_SCENT_OF_LARKORWI);
            if let Some(setup) = setup {
                setup(&mut map, player);
            }

            super::ScentOfLarkorwi.on_trigger(&mut map.event_ctx(player, ObjectGuid::EMPTY));

            assert_eq!(!map.summon_requests().is_empty(), summons);
        }
    }

    /// Crossing the trigger with Miran and Huldar present declares Resupplying the Excavation
    /// COMPLETE in the log — the player still walks it in to Prospector Ironband. Upstream's
    /// `CompleteQuest` only rewards a `QUEST_FLAGS_AUTO_REWARDED` quest, which 273 is not.
    /// upstream: `areatrigger_scripts.cpp` `AreaTrigger_at_huldar_miran` →
    /// `Player::CompleteQuest`
    #[tokio::test]
    async fn the_huldar_trigger_completes_the_quest_but_leaves_the_turn_in() {
        use shared::ObjectGuid;
        use world_core::quests::{QuestTemplate, status};
        use world_core::scripts::AreaTriggerScript;
        use world_core::world::testkit::ScriptHarness;

        let mut map = ScriptHarness::new().with_quests([QuestTemplate {
            entry: QUEST_RESUPPLYING_EXCAVATION,
            rew_or_req_money: 300,
            ..QuestTemplate::default()
        }]);
        let player = map.spawn_player();
        map.take_quest(player, QUEST_RESUPPLYING_EXCAVATION);
        map.spawn_creature(NPC_MIRAN, |_| {});
        map.spawn_creature(NPC_HULDAR, |_| {});

        assert!(super::HuldarMiran.on_trigger(&mut map.event_ctx(player, ObjectGuid::EMPTY)));

        assert_eq!(
            map.quest_status(player, QUEST_RESUPPLYING_EXCAVATION),
            status::COMPLETE,
            "the quest is complete in the log and waits for its turn-in"
        );
    }

    #[test]
    fn murkdeep_ids_match_upstream() {
        // upstream: world_kalimdor.h — quest 4740, Murkdeep 10323, coastrunner 2202.
        assert_eq!(QUEST_WANTED_MURKDEEP, 4_740);
        assert_eq!(NPC_MURKDEEP, 10_323);
        assert_eq!(NPC_GREYMIST_COASTRUNNER, 2_202);
    }
}
