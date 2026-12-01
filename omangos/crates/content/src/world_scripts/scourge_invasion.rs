//! The Scourge Invasion necropolis cluster: the invisible relay/proxy chain that carries a
//! Necrotic Shard's death to its necropolis, and the Necropolis Health NPC that collapses the
//! structure once three shards have fallen — crediting the zone toward being repelled.
//!
//! This is the *receiving* half of the necropolis camp: a dying (Damaged) Necrotic Shard casts
//! the death communique [`SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH`] at the nearest relay, which
//! forwards it to a proxy, which forwards it to the necropolis's health — which zaps itself at
//! each arrival, and the third zap destroys the necropolis. The shard layer that *triggers* this (the summon-circle, the shard AI, the
//! minion-wave spawning, and the Mouth of Kel'Thuzad herald) lives here too.
//!
//! The necropolis itself — the `NPC_NECROPOLIS` creature ([`NecropolisAi`]) and the necropolis
//! gameobjects ([`GoNecropolis`]) — is an active object, so the camp keeps running with no player
//! near.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
//! (`NecropolisAI`, `GoNecropolis`, `NecropolisRelayAI`, `NecropolisProxyAI`, `NecropolisHealthAI`,
//! `MouthAI`, `MinionspawnerAI`, `UncommonMinionspawner`, `SummonCultists`, `NecroticShard`,
//! `GoCircle`).

use std::collections::BTreeSet;

use rand::Rng as _;
use rand::seq::IndexedRandom as _;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, GameObjectScript, GossipRow, SpellScript, gossip_action, gossip_icon,
    gossip_sender,
};
use world_core::weather::WeatherType;
use world_core::world::{GoSpawnCtx, ScriptCtx, TempSpawn};

/// The Necrotic Shard a summon-circle conjures — the crystal players must bring down (via the
/// Cultist Engineer / Shadow of Doom ritual) to send the death communique. upstream:
/// `NPC_NECROTIC_SHARD`.
const NPC_NECROTIC_SHARD: u32 = 16_136;
/// The cracked shard a slain Necrotic Shard leaves behind; *its* death sends the death communique.
/// upstream: `NPC_DAMAGED_NECROTIC_SHARD`.
const NPC_DAMAGED_NECROTIC_SHARD: u32 = 16_172;
/// The first communique link, found near the shard. upstream: `NPC_NECROPOLIS_RELAY`.
const NPC_NECROPOLIS_RELAY: u32 = 16_386;
/// The cultist who channels at the damaged shard and offers the rune-disruption ritual. upstream:
/// `NPC_CULTIST_ENGINEER`.
const NPC_CULTIST_ENGINEER: u32 = 16_230;

/// The damaged shard's parting gift to nearby players (a damage buff). upstream:
/// `SPELL_SOUL_REVIVAL`.
const SPELL_SOUL_REVIVAL: u32 = 28_681;

/// The boss the Cultist Engineer ritual summons; killing it collapses the crystal. upstream:
/// `NPC_SHADOW_OF_DOOM`.
const NPC_SHADOW_OF_DOOM: u32 = 16_143;
/// The reagent the Cultist Engineer ritual consumes. upstream: `ITEM_NECROTIC_RUNE`.
const ITEM_NECROTIC_RUNE: u32 = 22_484;
/// How many Necrotic Runes the ritual demands. upstream: the 8-rune `SPELL_KILL_SUMMONER_SUMMON_BOSS`
/// reagent cost.
const NECROTIC_RUNE_COST: u32 = 8;
/// The instakill the Cultist Engineer casts on itself as the ritual consumes it. upstream:
/// `SPELL_QUIET_SUICIDE`.
const SPELL_QUIET_SUICIDE: u32 = 3_617;
/// The 100-damage bolt a Damaged Necrotic Shard casts on itself when one of its cultists falls.
/// upstream: `SPELL_DAMAGE_CRYSTAL`.
const SPELL_DAMAGE_CRYSTAL: u32 = 28_041;
/// How close a Damaged Necrotic Shard must stand to a falling cultist to take that bolt. upstream:
/// `npc_cultist_engineer::JustDied`'s `15.0f`.
const CULTIST_SHARD_RANGE: f32 = 15.0;
/// The zap a slain Shadow of Doom casts at the Damaged Necrotic Shard (its script target), whose
/// hit makes the shard deal itself a quarter of its health. upstream: `SPELL_ZAP_CRYSTAL_CORPSE`.
const SPELL_ZAP_CRYSTAL_CORPSE: u32 = 28_056;

/// Shadow of Doom abilities. upstream: `SPELL_MINDFLAY` / `SPELL_FEAR`.
const SPELL_MINDFLAY: u32 = 16_568;
const SPELL_FEAR: u32 = 12_542;
/// The first Mind Flay / Fear after a pull or after the Shadow turns on its summoner. upstream:
/// `AddCombatAction(EVENT_DOOM_MINDFLAY, 2000u)` / `AddCombatAction(EVENT_DOOM_FEAR, 2000u)`.
const DOOM_ABILITY_FIRST_MS: u32 = 2_000;
/// The Mind Flay re-cast window. upstream: `ResetCombatAction(EVENT_DOOM_MINDFLAY,
/// urand(6500, 13000))`.
const DOOM_MINDFLAY_MIN_MS: u32 = 6_500;
const DOOM_MINDFLAY_MAX_MS: u32 = 13_000;
/// The Fear re-cast beat. upstream: `ResetCombatAction(EVENT_DOOM_FEAR, 14500)`.
const DOOM_FEAR_MS: u32 = 14_500;
/// How long a fresh Shadow of Doom stands immune before it turns on its summoner. upstream:
/// `AddCustomAction(EVENT_DOOM_START_ATTACK, 5000u, ...)`.
const DOOM_START_ATTACK_MS: u32 = 5_000;
/// The aggro radius the Shadow narrows to once it has turned on its summoner. upstream:
/// `SetDetectionRange(2.f)`.
const DOOM_DETECTION_RANGE: f32 = 2.0;
/// The four lines a Shadow of Doom greets its summoner with, one at random. upstream:
/// `BCT_SHADOW_OF_DOOM_TEXT_0..3`.
const BCT_SHADOW_OF_DOOM_TEXTS: [u32; 4] = [12_420, 12_421, 12_422, 12_243];
/// The smoke a Shadow of Doom arrives in. upstream: `SPELL_SPAWN_SMOKE`.
const SPELL_SPAWN_SMOKE: u32 = 10_389;
/// The pink-lightning instakill a Scourge minion throws at any NPC it ends up fighting. upstream:
/// `SPELL_SCOURGE_STRIKE`.
const SPELL_SCOURGE_STRIKE: u32 = 28_265;
/// How near that NPC victim must stand. upstream: the `IsWithinDistInMap(GetVictim(), 30.0f)`.
const SCOURGE_STRIKE_RANGE: f32 = 30.0;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;

/// The Flameshocker the Pallid Horror's raid escort is made of. upstream: `NPC_FLAMESHOCKER`.
const NPC_FLAMESHOCKER: u32 = 16_383;
/// Undercity's zone id — the Pallid leaves a Faint crystal there, a Cracked one elsewhere
/// (Stormwind). upstream: `ZONEID_UNDERCITY_A`.
const ZONE_UNDERCITY: u32 = 1497;

/// Pallid Horror abilities + its parting crystal. upstream: `SPELL_AURA_OF_FEAR` /
/// `SPELL_DAMAGE_VS_GUARDS` / `SPELL_SUMMON_{CRACKED,FAINT}_NECROTIC_CRYSTAL`.
const SPELL_AURA_OF_FEAR: u32 = 28_313;
const SPELL_DAMAGE_VS_GUARDS: u32 = 28_364;
const SPELL_SUMMON_CRACKED_NECROTIC_CRYSTAL: u32 = 28_424;
const SPELL_SUMMON_FAINT_NECROTIC_CRYSTAL: u32 = 28_699;
/// The Pallid Horror's eight raid yells. upstream: `BCT_PALLID_HORROR_YELL1..8`.
const BCT_PALLID_HORROR_YELLS: [u32; 8] = [
    12_329, 12_327, 12_326, 12_342, 12_343, 12_330, 12_328, 12_325,
];
/// The city leaders' lines when the raid falls. upstream: `BCT_STORMWIND_BOLVAR_2` /
/// `BCT_UNDERCITY_SYLVANAS_1`.
const BCT_STORMWIND_BOLVAR_2: u32 = 12_318;
const BCT_UNDERCITY_SYLVANAS_1: u32 = 12_331;
/// The city leaders. upstream: `NPC_HIGHLORD_BOLVAR_FORDRAGON` / `NPC_LADY_SYLVANAS_WINDRUNNER`.
const NPC_HIGHLORD_BOLVAR: u32 = 1_748;
const NPC_LADY_SYLVANAS: u32 = 10_181;
/// The city guards and leaders a Pallid Horror rouses on sight. upstream: `IsGuardOrBoss` —
/// `NPC_ROYAL_DREADGUARD` / `NPC_STORMWIND_ROYAL_GUARD` / `NPC_UNDERCITY_ELITE_GUARDIAN` /
/// `NPC_UNDERCITY_GUARDIAN` / `NPC_DEATHGUARD_ELITE` / `NPC_STORMWIND_CITY_GUARD` /
/// `NPC_HIGHLORD_BOLVAR_FORDRAGON` / `NPC_LADY_SYLVANAS_WINDRUNNER` / `NPC_VARIMATHRAS`.
const PALLID_GUARDS_AND_BOSSES: [u32; 9] = [
    13_839,
    1_756,
    16_432,
    5_624,
    7_980,
    68,
    NPC_HIGHLORD_BOLVAR,
    NPC_LADY_SYLVANAS,
    2_425,
];
/// The escort's size range. upstream: `urand(5, 9)` ("sniffed are group sizes of 5-9 shockers").
const PALLID_ESCORT_MIN: u32 = 5;
const PALLID_ESCORT_MAX: u32 = 9;
/// How far behind the Horror its ring of Flameshockers holds. upstream: `MoveFollow(…, 2.5f, …)`.
const PALLID_FORMATION_DIST: f32 = 2.5;
/// The formation upkeep beat. upstream: custom action 25, `2500u`.
const PALLID_FORMATION_MS: u32 = 2_500;
/// The first beat of each combat action. upstream: `AddCombatAction(…, 5000u)`.
const PALLID_COMBAT_ACTION_FIRST_MS: u32 = 5_000;
/// The Flameshocker stream's beat and cap. upstream: `ResetCombatAction(…, 2000)` /
/// `m_flameshockers.size() < 30`.
const PALLID_SUMMON_FLAMESHOCKER_MS: u32 = 2_000;
const PALLID_MAX_FLAMESHOCKERS: usize = 30;
/// How long a slain Horror's body lies. upstream: `SetCorpseDelay(10)`.
const PALLID_CORPSE_DELAY_SECS: u32 = 10;
/// The storm the raid brings in. upstream: `SetWeather(zone, WEATHER_TYPE_STORM, 0.25f, true)`.
const PALLID_STORM_GRADE: f32 = 0.25;
/// How far the stream looks for a defender to appear beside. upstream: `DEFAULT_VISIBILITY_BG`.
const FLAMESHOCKER_TARGET_RANGE: f32 = 533.0;
/// The `GetNearPoint` searcher size and distance a streamed Flameshocker appears at. upstream:
/// `GetNearPoint(target, x, y, z, 5.0f, 5.0f, 0.0f)`.
const FLAMESHOCKER_NEAR_SIZE: f32 = 5.0;
const FLAMESHOCKER_NEAR_DIST: f32 = 5.0;
/// upstream: `VISIBILITY_DISTANCE_TINY` / `VISIBILITY_DISTANCE_NORMAL` (ObjectDefines.h).
const VISIBILITY_DISTANCE_TINY: f32 = 25.0;
const VISIBILITY_DISTANCE_NORMAL: f32 = 100.0;

/// Flameshocker abilities. upstream: `SPELL_FLAMESHOCKERS_TOUCH` / `SPELL_FLAMESHOCKERS_REVENGE`.
const SPELL_FLAMESHOCKERS_TOUCH: u32 = 28_314;
const SPELL_FLAMESHOCKERS_REVENGE: u32 = 28_323;

/// How long an abandoned Flameshocker lingers. upstream: the 1-hour escort despawn.
const FLAMESHOCKER_DESPAWN_MS: u32 = 60 * 60 * 1000;

/// The invisible communique proxy, the second link from a dying shard. upstream: `NPC_NECROPOLIS_PROXY`.
const NPC_NECROPOLIS_PROXY: u32 = 16_398;
/// The invisible communique hub adjacent to the necropolis's health — and what each continent's map
/// script keeps a collection of, for a shard to look for a living necropolis near it. upstream:
/// `NPC_NECROPOLIS_HEALTH`.
pub(crate) const NPC_NECROPOLIS_HEALTH: u32 = 16_421;

/// The death communique a dying Damaged Necrotic Shard sends, relayed shard → relay → proxy →
/// health, which zaps itself at each arrival. upstream: `SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH`.
const SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH: u32 = 28_351;

/// How far the death communique reaches for the next link. upstream: the `200.0f` in the relay/
/// proxy `GetClosestCreatureWithEntry` calls.
const COMMUNIQUE_RANGE: f32 = 200.0;

/// The visible necropolis structures (one size variant per necropolis) torn down when its health
/// falls. upstream: the `DespawnNecropolis` entry list (`GO_NECROPOLIS_*`).
const NECROPOLIS_GO_ENTRIES: [u32; 5] = [181_154, 181_373, 181_374, 181_215, 181_223];

/// The 40-damage physical bolt the Necropolis Health casts on itself each time a shard's death
/// communique reaches it: three of them (14 each after its armor) take its 42 health. upstream:
/// `SPELL_ZAP_NECROPOLIS`.
const SPELL_ZAP_NECROPOLIS: u32 = 28_386;
/// Three zaps are its death, whatever its health says. upstream: `NecropolisHealthAI::m_zapped >= 3`
/// → `Suicide()`, "just to make sure it finally dies".
const ZAPS_TO_DESTROY: u8 = 3;
/// The Necropolis Health's sustain loop: its first beat, and the beat it keeps while whole.
/// upstream: `AddCustomAction(0, 5000u, …)` / `ResetTimer(0, 60 * IN_MILLISECONDS)`.
const HEALTH_SUSTAIN_FIRST_MS: u32 = 5_000;
const HEALTH_SUSTAIN_REPEAT_MS: u32 = 60_000;
/// The health fraction above which the Necropolis Health counts as whole and sustains its camp.
/// upstream: `GetHealthPercent() > 99.f`.
const HEALTH_WHOLE_FRACTION: f32 = 0.99;
/// How many circles a necropolis owns: below this it adopts circles, above it prunes them.
/// upstream: the `ownedCircles.size() < 3` / `> 3` tests.
const CIRCLES_PER_NECROPOLIS: usize = 3;
/// How close to its circle a living Necrotic Shard must stand for the circle to be raised again.
/// upstream: `GetClosestCreatureWithEntry(t_circle, NPC_NECROTIC_SHARD, 1.f)`.
const SHARD_ON_CIRCLE_RANGE: f32 = 1.0;
/// How far from the health the necropolis model it raises may stand. upstream:
/// `GetClosestGameObjectWithEntry(m_creature, t_necId, 20.f)`.
const NECROPOLIS_MODEL_RANGE: f32 = 20.0;
/// How far below its spawn point the health may sink before it is put back. upstream: the
/// `GetRespawnPosition().GetPositionZ() - 10` test in `NecropolisHealthAI::UpdateAI`.
const HUB_FALL_LIMIT: f32 = 10.0;
/// The dummy bolt the fallen Necropolis Health casts at its necropolis (castable while dead), whose
/// landing takes the necropolis down. upstream: `SPELL_DESPAWNER_OTHER`.
const SPELL_DESPAWNER_OTHER: u32 = 28_349;
/// The Necropolis itself (`NPC_NECROPOLIS`), floating over its health. upstream: `NPC_NECROPOLIS`.
const NPC_NECROPOLIS: u32 = 16_401;
/// How close the necropolis stands to its health, and its model to it. upstream:
/// `ObjectDefines.h` `ATTACK_DISTANCE`, the radius of `JustDied`'s `GetClosestCreatureWithEntry`
/// and of `DespawnNecropolis`.
const NECROPOLIS_RANGE: f32 = 5.0;

/// The Mouth of Kel'Thuzad — the herald summoned into a zone when its Scourge Invasion opens. It
/// raises a sandstorm over the whole zone, yells the attack's opening line, and keeps taunting the
/// defenders at long random intervals until the zone is repelled.
///
/// upstream: `MouthAI`. Faithful divergences: the **zone game-event toggle** (`ChangeZoneEventStatus`)
/// and the **stop sequence** (the closing yell, clearing the weather, despawning the Mouth) are
/// driven by the world-layer orchestrator — the game event when the invasion is launched, and the
/// stop when the last necropolis falls (`si_necropolis_destroyed`) — because in our port the
/// invasion lifecycle lives there, not in the Mouth's own `ReceiveAIEvent`. What stays here is the
/// player-facing AI the upstream Mouth runs the moment it spawns into a live attack: the storm, the
/// opening yell, and the recurring random taunts.
const MOUTH_WEATHER_GRADE: f32 = 0.25;
/// The two "attack begins" zone-yells, picked at random on spawn. upstream:
/// `BCT_MOUTH_OF_KELTHUZAD_ZONE_ATTACK_START_{1,2}`.
const MOUTH_START_TEXTS: [u32; 2] = [13_121, 13_125];
/// The four idle taunts the Mouth zone-yells while the attack runs. upstream:
/// `BCT_MOUTH_OF_KELTHUZAD_RANDOM_{1,2,3,4}`.
const MOUTH_RANDOM_TEXTS: [u32; 4] = [13_126, 13_124, 13_122, 13_123];
/// The random-taunt window: a fresh taunt every `urand(150s, 1h)`. upstream: the
/// `urand(IN_MILLISECONDS * 150, IN_MILLISECONDS * HOUR)` reset in `MouthAI`.
const MOUTH_YELL_MIN_MS: u32 = 150_000;
const MOUTH_YELL_MAX_MS: u32 = 60 * 60 * 1000;

fn mouth_yell_delay() -> u32 {
    rand::rng().random_range(MOUTH_YELL_MIN_MS..=MOUTH_YELL_MAX_MS)
}

/// upstream: `scourge_invasion_mouth` (`MouthAI`).
#[derive(Default)]
pub struct MouthAi {
    /// `None` until the spawn-time start sequence (storm + opening yell) has run once.
    started: bool,
    /// Countdown to the next random taunt.
    yell_ms: u32,
}

impl CreatureScript for MouthAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The Mouth is summoned straight into a live attack, so its spawn opens the zone: raise the
        // storm and yell the attack's first line, once.
        if !self.started {
            self.started = true;
            let zone = ctx.zone();
            ctx.set_zone_weather(zone, WeatherType::Storm, MOUTH_WEATHER_GRADE, true);
            let text = MOUTH_START_TEXTS
                .get(rand::rng().random_range(0..MOUTH_START_TEXTS.len()))
                .copied()
                .unwrap_or(MOUTH_START_TEXTS[0]);
            ctx.yell_to_zone(text);
        }
        self.yell_ms = mouth_yell_delay();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.yell_ms > diff {
            self.yell_ms -= diff;
            return;
        }
        let text = MOUTH_RANDOM_TEXTS
            .get(rand::rng().random_range(0..MOUTH_RANDOM_TEXTS.len()))
            .copied()
            .unwrap_or(MOUTH_RANDOM_TEXTS[0]);
        ctx.yell_to_zone(text);
        self.yell_ms = mouth_yell_delay();
    }
}

/// The necropolis's communique timer: while on, it periodically signals the proxies. upstream:
/// `SPELL_COMMUNIQUE_TIMER_NECROPOLIS`.
const SPELL_COMMUNIQUE_TIMER_NECROPOLIS: u32 = 28_395;
/// The proxy's bolt that starts the necropolis's timer. upstream:
/// `SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS`.
const SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS: u32 = 28_367;
/// How far below its spawn point the necropolis may sink before it is put back. upstream: the
/// `GetRespawnPosition().GetPositionZ() - 10` test.
const NECROPOLIS_FALL_LIMIT: f32 = 10.0;

/// The Necropolis (`NPC_NECROPOLIS`, 16401) floating over an invaded zone: an active object, so the
/// camp under it keeps running with no player near; the first communique bolt from a proxy starts
/// its communique timer; and should it ever sink more than ten yards below its spawn point it is
/// put straight back there.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp` [`NecropolisAI`]
#[derive(Default)]
pub struct NecropolisAi;

impl CreatureScript for NecropolisAi {
    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's `SetActiveObjectState(true)`.
        let me = ctx.me();
        ctx.make_active_object(me);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: `SpellHit` — once, the proxy's bolt starts the necropolis's timer.
        if ctx.has_aura(SPELL_COMMUNIQUE_TIMER_NECROPOLIS) {
            return;
        }
        if spell == SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS {
            ctx.cast_triggered_at_self(SPELL_COMMUNIQUE_TIMER_NECROPOLIS);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        // upstream: `UpdateAI` — `if (IsAlive() && GetPositionZ() < GetRespawnPosition().z - 10)
        // NearTeleportTo(respawn)`.
        let me = ctx.me();
        if !ctx.unit_alive(me) {
            return;
        }
        let Some((x, y, z, orientation)) = ctx.respawn_coord() else {
            return;
        };
        let (_, _, here, _) = ctx.position();
        if here < z - NECROPOLIS_FALL_LIMIT {
            ctx.near_teleport(x, y, z, orientation);
        }
    }
}

/// A Necropolis gameobject (`scourge_invasion_go_necropolis`: 181154 / 181373 / 181374 / 181215 /
/// 181223): an active object, so the grids around it stay loaded with no player near.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp` [`GoNecropolis`]
pub struct GoNecropolis;

impl GameObjectScript for GoNecropolis {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // upstream: the constructor's `m_go->SetActiveObjectState(true)`.
        let me = ctx.me();
        ctx.make_active_object(me);
    }
}

/// The necropolis's periodic bolt to its proxies, sent by its communique timer. upstream:
/// `SPELL_COMMUNIQUE_NECROPOLIS_TO_PROXIES`.
const SPELL_COMMUNIQUE_NECROPOLIS_TO_PROXIES: u32 = 28_373;
/// The proxy's bolt down to its relays. upstream: `SPELL_COMMUNIQUE_PROXY_TO_RELAY`.
const SPELL_COMMUNIQUE_PROXY_TO_RELAY: u32 = 28_366;
/// The relay's bolt up to its proxy. upstream: `SPELL_COMMUNIQUE_RELAY_TO_PROXY`.
const SPELL_COMMUNIQUE_RELAY_TO_PROXY: u32 = 28_365;
/// The relay's bolt down to its shard camps. upstream: `SPELL_COMMUNIQUE_RELAY_TO_CAMP`.
const SPELL_COMMUNIQUE_RELAY_TO_CAMP: u32 = 28_326;
/// The shard camp's bolt up to its relay, sent by the communique trigger. upstream:
/// `SPELL_COMMUNIQUE_CAMP_TO_RELAY`.
const SPELL_COMMUNIQUE_CAMP_TO_RELAY: u32 = 28_281;
/// The shard's periodic aura that fires [`CommuniqueTrigger`] every 35 seconds. upstream:
/// `SPELL_COMMUNIQUE_TIMER_CAMP`.
const SPELL_COMMUNIQUE_TIMER_CAMP: u32 = 28_346;
/// The impact visual a shard plays as the relay's bolt lands — and the hit that, on an intact
/// shard with no camp type yet, rolls the camp and starts its minion waves. upstream:
/// `SPELL_CAMP_RECEIVES_COMMUNIQUE`.
const SPELL_CAMP_RECEIVES_COMMUNIQUE: u32 = 28_449;
/// The three camp-type marker auras (`SPELL_AURA_DUMMY`, infinite) a shard wears once its camp
/// type is chosen. upstream: `SPELL_CAMP_TYPE_GHOST_SKELETON` / `SPELL_CAMP_TYPE_GHOST_GHOUL` /
/// `SPELL_CAMP_TYPE_GHOUL_SKELETON`.
const SPELL_CAMP_TYPE_GHOST_SKELETON: u32 = 28_197;
const SPELL_CAMP_TYPE_GHOST_GHOUL: u32 = 28_198;
const SPELL_CAMP_TYPE_GHOUL_SKELETON: u32 = 28_199;
/// The script effect a shard casts on itself to choose its camp type at random — the intact shard
/// on its first communique, and a Damaged Necrotic Shard cracked from a crystal that had none yet.
/// upstream: `SPELL_CHOOSE_CAMP_TYPE`.
const SPELL_CHOOSE_CAMP_TYPE: u32 = 28_201;
/// How far below its spawn point a relay may sink before it is put back. upstream: the
/// `GetRespawnPosition().GetPositionZ() - 5` test in `NecropolisRelayAI::UpdateAI`.
const RELAY_FALL_LIMIT: f32 = 5.0;
/// How far below its spawn point a proxy may sink before it is put back. upstream: the
/// `GetRespawnPosition().GetPositionZ() - 10` test in `NecropolisProxyAI::UpdateAI`.
const PROXY_FALL_LIMIT: f32 = 10.0;

/// Puts a living communique link that has sunk more than `limit` yards below its spawn point
/// straight back there. upstream: the shared `UpdateAI` body of `NecropolisProxyAI` /
/// `NecropolisRelayAI` — `if (IsAlive() && GetPositionZ() < GetRespawnPosition().z - limit)
/// NearTeleportTo(respawn)`.
fn put_back_if_sunk(ctx: &mut ScriptCtx<'_>, limit: f32) {
    let me = ctx.me();
    if !ctx.unit_alive(me) {
        return;
    }
    let Some((x, y, z, orientation)) = ctx.respawn_coord() else {
        return;
    };
    let (_, _, here, _) = ctx.position();
    if here < z - limit {
        ctx.near_teleport(x, y, z, orientation);
    }
}

/// The relay link between a necropolis's proxy and its shard camps: an active object that passes
/// each communique on — the proxy's bolt down to the camps, a camp's bolt up to the proxy — and on
/// the death communique forwards it to the nearest proxy and winks out (each death consumes one
/// relay). Sunk more than five yards below its spawn point, it is put back.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
/// [`NecropolisRelayAI`]
pub struct NecropolisRelayAi;

impl CreatureScript for NecropolisRelayAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's `SetActiveObjectState(true)`.
        let me = ctx.me();
        ctx.make_active_object(me);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        match spell {
            // upstream: `CastSpell(m_creature, SPELL_COMMUNIQUE_RELAY_TO_CAMP, ...)` — the bolt's
            // script targets pick the camp.
            SPELL_COMMUNIQUE_PROXY_TO_RELAY => {
                ctx.cast_triggered_at_self(SPELL_COMMUNIQUE_RELAY_TO_CAMP);
            }
            SPELL_COMMUNIQUE_CAMP_TO_RELAY => {
                ctx.cast_triggered_at_self(SPELL_COMMUNIQUE_RELAY_TO_PROXY);
            }
            SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH => {
                if let Some(proxy) = ctx.nearest_creature(NPC_NECROPOLIS_PROXY, COMMUNIQUE_RANGE) {
                    ctx.cast_triggered(proxy, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH);
                }
                // upstream: `SpellHitTarget` → `ForcedDespawn()` once the death bolt has landed.
                ctx.despawn();
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        put_back_if_sunk(ctx, RELAY_FALL_LIMIT);
    }
}

/// The proxy link between a necropolis and its relays: an active object that passes each
/// communique on — the necropolis's bolt down to the relays, a relay's bolt up to the necropolis
/// (the first of which starts the necropolis's communique timer) — and on the death communique
/// forwards it to the nearest necropolis health and winks out. Sunk more than ten yards below its
/// spawn point, it is put back.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
/// [`NecropolisProxyAI`]
pub struct NecropolisProxyAi;

impl CreatureScript for NecropolisProxyAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor's `SetActiveObjectState(true)`.
        let me = ctx.me();
        ctx.make_active_object(me);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        match spell {
            SPELL_COMMUNIQUE_NECROPOLIS_TO_PROXIES => {
                ctx.cast_triggered_at_self(SPELL_COMMUNIQUE_PROXY_TO_RELAY);
            }
            SPELL_COMMUNIQUE_RELAY_TO_PROXY => {
                ctx.cast_triggered_at_self(SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS);
            }
            SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH => {
                if let Some(health) = ctx.nearest_creature(NPC_NECROPOLIS_HEALTH, COMMUNIQUE_RANGE)
                {
                    ctx.cast_triggered(health, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH);
                }
                // upstream: `SpellHitTarget` → `ForcedDespawn()` once the death bolt has landed.
                ctx.despawn();
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, _diff: u32) {
        put_back_if_sunk(ctx, PROXY_FALL_LIMIT);
    }
}

/// `spell_communique_trigger` (28345, the dummy the shard's 35-second communique timer fires): the
/// shard it lands on sends its bolt up to the nearest relay — the start of the chain that reaches
/// the necropolis and starts its own timer.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
/// [`CommuniqueTrigger`]
pub struct CommuniqueTrigger;

impl SpellScript for CommuniqueTrigger {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // upstream: `if (Unit* target = spell->GetUnitTarget()) target->CastSpell(nullptr,
        // SPELL_COMMUNIQUE_CAMP_TO_RELAY, TRIGGERED_OLD_TRIGGERED)` — the bolt's script targets
        // pick the relay.
        let target = ctx.me();
        if !target.is_empty() {
            ctx.creature_cast_triggered_untargeted(target, SPELL_COMMUNIQUE_CAMP_TO_RELAY);
        }
    }
}

/// The necropolis's health: each death communique arriving from one of its three shards makes it
/// zap itself, and the third zap is its death. Dying, it casts the despawner at the necropolis
/// over it, crediting the zone toward being repelled; the despawner's landing takes down the
/// necropolis, its model, and the health itself.
///
/// While it is whole it sustains its camp: five seconds after it appears, and every minute after
/// that, it stands its fallen proxies back up, raises the summoning circles it owns (the first
/// time unconditionally, later only where a living Necrotic Shard stands on one) and the necropolis
/// model over it. The first beat that finds it hurt ends that loop for good. Sunk more than ten
/// yards below its spawn point, it is put back.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
/// [`NecropolisHealthAI`] (custom action 0, `SpellHit`, `JustDied`, `SpellHitTarget`, `UpdateAI`).
pub struct NecropolisHealthAi {
    /// The zaps taken so far. upstream: `m_zapped` ("3 = death").
    zapped: u8,
    /// Time left until the sustain loop's next beat; `None` once the loop has ended (a beat found
    /// the health hurt and did not re-arm). upstream: custom action 0's timer.
    sustain_in: Option<u32>,
    /// The summoning circles this necropolis keeps raised. upstream: `ownedCircles`.
    owned_circles: BTreeSet<ObjectGuid>,
    /// Whether no circle has been raised yet — the first raise needs no shard on the circle.
    /// upstream: `m_firstSpawn`.
    first_spawn: bool,
}

impl Default for NecropolisHealthAi {
    fn default() -> Self {
        Self {
            zapped: 0,
            sustain_in: Some(HEALTH_SUSTAIN_FIRST_MS),
            owned_circles: BTreeSet::new(),
            first_spawn: true,
        }
    }
}

impl NecropolisHealthAi {
    /// One beat of the sustain loop. Returns whether the loop goes on (it re-arms only while the
    /// health is whole). upstream: the body of `AddCustomAction(0, …)`.
    fn sustain(&mut self, ctx: &mut ScriptCtx<'_>) -> bool {
        if ctx.health_pct() <= HEALTH_WHOLE_FRACTION {
            return false;
        }
        // Its proxies: every one within reach that is down stands again.
        for proxy in ctx.dead_or_despawned_creatures_near(NPC_NECROPOLIS_PROXY, COMMUNIQUE_RANGE) {
            ctx.respawn_creature(proxy);
        }
        // Its circles: while it owns fewer than three, it adopts every circle in its zone within
        // reach; owning more, it forgets those the map no longer holds.
        if self.owned_circles.len() < CIRCLES_PER_NECROPOLIS {
            let zone = ctx.zone();
            let (x, y, z, _) = ctx.position();
            for (circle, at) in ctx.gameobject_spawns(GO_SUMMON_CIRCLE) {
                if ctx.zone_at(&at) == zone
                    && (at.x - x).hypot(at.y - y).hypot(at.z - z) <= NECROPOLIS_REACH
                {
                    self.owned_circles.insert(circle);
                }
            }
        } else if self.owned_circles.len() > CIRCLES_PER_NECROPOLIS {
            // upstream erases inside its own loop and then steps the erased iterator; the intent
            // is this prune. See UPSTREAM_BUGS.md (The Necropolis Health's circle prune steps an
            // erased iterator).
            self.owned_circles
                .retain(|&circle| ctx.gameobject_spawn(circle).is_some());
        }
        let owned: Vec<ObjectGuid> = self.owned_circles.iter().copied().collect();
        for circle in owned {
            let Some((at, false)) = ctx.gameobject_spawn(circle) else {
                continue;
            };
            let shard_lives = ctx
                .nearest_creature_at(&at, NPC_NECROTIC_SHARD, SHARD_ON_CIRCLE_RANGE)
                .is_some();
            if self.first_spawn || shard_lives {
                ctx.raise_gameobject(circle);
                self.first_spawn = false;
            }
        }
        // The necropolis model over it, whichever size it is.
        for entry in NECROPOLIS_GO_ENTRIES {
            ctx.respawn_nearest_gameobject(entry, NECROPOLIS_MODEL_RANGE, 0);
        }
        true
    }
}

impl CreatureScript for NecropolisHealthAi {
    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: custom action 0 — fires once its timer runs out, and stays disabled unless the
        // beat re-arms it (`ResetTimer(0, 60 * IN_MILLISECONDS)`).
        if let Some(left) = self.sustain_in {
            if left <= diff {
                self.sustain_in = self.sustain(ctx).then_some(HEALTH_SUSTAIN_REPEAT_MS);
            } else {
                self.sustain_in = Some(left - diff);
            }
        }
        // upstream: `UpdateAI` — `if (IsAlive() && GetPositionZ() < GetRespawnPosition().z - 10)
        // NearTeleportTo(respawn)`.
        put_back_if_sunk(ctx, HUB_FALL_LIMIT);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        match spell {
            // A shard has fallen: the health zaps itself, its own hand dealing the 40 physical.
            // The zap's hit comes back through this hook once this call returns. upstream:
            // `m_creature->CastSpell(m_creature, SPELL_ZAP_NECROPOLIS, TRIGGERED_OLD_TRIGGERED)`.
            SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH => {
                ctx.cast_triggered_at_self(SPELL_ZAP_NECROPOLIS);
            }
            // "Just to make sure it finally dies!": the third zap kills it, whatever health it has
            // left; its death reaches `just_died` as soon as this hook returns. upstream: `if
            // (++m_zapped >= 3) m_creature->Suicide()` — `DealDamage(this, this, GetHealth(),
            // INSTAKILL)`.
            SPELL_ZAP_NECROPOLIS => {
                self.zapped = self.zapped.saturating_add(1);
                if self.zapped >= ZAPS_TO_DESTROY {
                    let me = ctx.me();
                    ctx.instakill(me);
                }
            }
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // The despawner, castable from beyond the grave, at the necropolis standing over it.
        // upstream: `GetClosestCreatureWithEntry(m_creature, NPC_NECROPOLIS, ATTACK_DISTANCE)` →
        // `m_creature->CastSpell(necropolis, SPELL_DESPAWNER_OTHER, TRIGGERED_OLD_TRIGGERED)`.
        if let Some(necropolis) = ctx.nearest_creature(NPC_NECROPOLIS, NECROPOLIS_RANGE) {
            let me = ctx.me();
            ctx.creature_cast_triggered(me, necropolis, SPELL_DESPAWNER_OTHER);
        }
        // One necropolis fewer standing in this zone. upstream: the zone switch +
        // `sWorldState.SetSIRemaining(remainingID, remaining - 1)`.
        let zone = ctx.zone();
        ctx.si_necropolis_destroyed(zone);
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, target: ObjectGuid, spell: u32) {
        // The despawner has struck the necropolis: its model, the necropolis and the health go.
        // upstream: `SpellHitTarget` — `SPELL_DESPAWNER_OTHER` on `NPC_NECROPOLIS` →
        // `DespawnNecropolis(target)`, `target->ForcedDespawn()`, `m_creature->ForcedDespawn()`.
        if spell != SPELL_DESPAWNER_OTHER || target.entry() != NPC_NECROPOLIS {
            return;
        }
        for entry in NECROPOLIS_GO_ENTRIES {
            ctx.despawn_gameobjects_near_unit(target, entry, NECROPOLIS_RANGE);
        }
        ctx.despawn_creature_after(target, 0);
        ctx.despawn();
    }
}

/// The Scourge minions a shard's camp throws at the players — Ghoul Berserker, Spectral Soldier,
/// Skeletal Shocktrooper. Each carries its own `creature_ai_scripts` (`EventAI`) ability set and
/// drops Necrotic Runes, so once spawned they fight and feed the ritual with no extra code.
/// upstream: `NPC_GHOUL_BERSERKER` / `NPC_SPECTRAL_SOLDIER` / `NPC_SKELETAL_SHOCKTROOPER`.
///
/// All entries the three camp types draw from. upstream: the `MinionspawnerAI` `PickRandomValue`
/// lists per `NPC_SCOURGE_INVASION_MINION_SPAWNER_*`, used here to count the camp's live minions.
const SHARD_MINIONS: [u32; 6] = [
    NPC_GHOUL_BERSERKER,
    NPC_SPECTRAL_SOLDIER,
    NPC_SKELETAL_SHOCKTROOPER,
    NPC_LUMBERING_HORROR,
    NPC_BONE_WITCH,
    NPC_SPIRIT_OF_THE_DAMNED,
];
const NPC_GHOUL_BERSERKER: u32 = 16_141;
const NPC_SPECTRAL_SOLDIER: u32 = 16_298;
const NPC_SKELETAL_SHOCKTROOPER: u32 = 16_299;
/// The rare minions a camp throws roughly 1-in-217 spawns. upstream: `NPC_LUMBERING_HORROR` /
/// `NPC_BONE_WITCH` / `NPC_SPIRIT_OF_THE_DAMNED`, gated by `UncommonMinionspawner`.
const NPC_LUMBERING_HORROR: u32 = 14_697;
const NPC_BONE_WITCH: u32 = 16_380;
const NPC_SPIRIT_OF_THE_DAMNED: u32 = 16_379;

/// The camp type a Necrotic Shard rolls, which fixes the pair of common minions and the pair of
/// rares its spawner draws from. upstream: `SPELL_CAMP_TYPE_*` (`SPELL_CHOOSE_CAMP_TYPE` picks one
/// at random) feeding the `MinionspawnerAI` per-spawner-entry switch.
#[derive(Clone, Copy)]
enum CampType {
    /// upstream: `NPC_SCOURGE_INVASION_MINION_SPAWNER_GHOST_GHOUL`.
    GhostGhoul,
    /// upstream: `NPC_SCOURGE_INVASION_MINION_SPAWNER_GHOST_SKELETON`.
    GhostSkeleton,
    /// upstream: `NPC_SCOURGE_INVASION_MINION_SPAWNER_GHOUL_SKELETON`.
    GhoulSkeleton,
}

impl CampType {
    /// One of the three at random. upstream: `PickRandomValue(SPELL_CAMP_TYPE_GHOUL_SKELETON,
    /// SPELL_CAMP_TYPE_GHOST_GHOUL, SPELL_CAMP_TYPE_GHOST_SKELETON)`.
    fn roll() -> Self {
        match rand::rng().random_range(0..3) {
            0 => Self::GhostGhoul,
            1 => Self::GhostSkeleton,
            _ => Self::GhoulSkeleton,
        }
    }

    /// The marker aura this camp type is worn as. upstream: `m_camptype`, the `SPELL_CAMP_TYPE_*`
    /// the shard casts on itself.
    const fn spell(self) -> u32 {
        match self {
            Self::GhostGhoul => SPELL_CAMP_TYPE_GHOST_GHOUL,
            Self::GhostSkeleton => SPELL_CAMP_TYPE_GHOST_SKELETON,
            Self::GhoulSkeleton => SPELL_CAMP_TYPE_GHOUL_SKELETON,
        }
    }

    /// The camp type the unit running `ctx` wears, if any. upstream: `GetCampType`.
    fn worn(ctx: &ScriptCtx<'_>) -> Option<Self> {
        [Self::GhostSkeleton, Self::GhostGhoul, Self::GhoulSkeleton]
            .into_iter()
            .find(|camp| ctx.has_aura(camp.spell()))
    }

    /// Chooses a camp type at random and puts its marker aura on the unit running `ctx`. upstream:
    /// `SPELL_CHOOSE_CAMP_TYPE`'s `SpellHit` arm — `m_camptype = PickRandomValue(...)` +
    /// `CastSpell(m_creature, m_camptype, TRIGGERED_OLD_TRIGGERED)`.
    fn choose(ctx: &mut ScriptCtx<'_>) -> Self {
        let camp = Self::roll();
        ctx.cast_triggered_at_self(camp.spell());
        camp
    }

    /// This camp's two common minions. upstream: the non-`UncommonMinionspawner` `PickRandomValue`.
    fn common(self) -> [u32; 2] {
        match self {
            Self::GhostGhoul => [NPC_SPECTRAL_SOLDIER, NPC_GHOUL_BERSERKER],
            Self::GhostSkeleton => [NPC_SPECTRAL_SOLDIER, NPC_SKELETAL_SHOCKTROOPER],
            Self::GhoulSkeleton => [NPC_GHOUL_BERSERKER, NPC_SKELETAL_SHOCKTROOPER],
        }
    }

    /// This camp's two rare minions. upstream: the `UncommonMinionspawner` `PickRandomValue`.
    fn rare(self) -> [u32; 2] {
        match self {
            Self::GhostGhoul => [NPC_SPIRIT_OF_THE_DAMNED, NPC_LUMBERING_HORROR],
            Self::GhostSkeleton => [NPC_SPIRIT_OF_THE_DAMNED, NPC_BONE_WITCH],
            Self::GhoulSkeleton => [NPC_LUMBERING_HORROR, NPC_BONE_WITCH],
        }
    }

    /// Rolls this camp's next minion: a rare on the 1-in-217 chance — but only while the camp holds
    /// no rare at all (`rare_present`, the caller's 100-yard scan for one dead *or* alive) —
    /// otherwise a common, each pair picked from at random. upstream: `MinionspawnerAI`'s
    /// `UncommonMinionspawner(...) ? PickRandomValue(rares) : PickRandomValue(commons)`, where
    /// `UncommonMinionspawner` returns `false` outright once the scan finds a rare.
    fn next_minion(self, rare_present: bool) -> u32 {
        // upstream: `urand(1, 217); chance > 1 → common`. Sniffed ratio 217 : 1 (rare : minion).
        let rare = !rare_present && rand::rng().random_range(1..=217) == 1;
        let pool = if rare { self.rare() } else { self.common() };
        pool.get(rand::rng().random_range(0..pool.len()))
            .copied()
            .unwrap_or(NPC_GHOUL_BERSERKER)
    }
}

/// The camp's minion budget is the number of *minion finders* standing around it: the wave stops
/// for this pass the moment the live minions in the camp outnumber them. The finders (16356) are
/// real DB spawns — 18–28 within 60 yd of each of the 42 summon circles — so the budget is data,
/// never a constant. upstream: `NecroticShard::SpellHit`'s `if (m_finders < HasMinion(m_creature,
/// 60.0f)) return;`.
fn wave_is_throttled(finders: u32, minions_in_the_camp: u32) -> bool {
    finders < minions_in_the_camp
}

/// The rare minions `UncommonMinionspawner` scans for before it will roll another one. upstream:
/// the `{ NPC_LUMBERING_HORROR, NPC_BONE_WITCH, NPC_SPIRIT_OF_THE_DAMNED }` grid list.
const RARE_MINIONS: [u32; 3] = [
    NPC_LUMBERING_HORROR,
    NPC_BONE_WITCH,
    NPC_SPIRIT_OF_THE_DAMNED,
];
/// How far that rare scan reaches. upstream: `UncommonMinionspawner`'s `100.0f`.
const RARE_SCAN_RANGE: f32 = 100.0;
/// The invisible minion finder a camp is built around — counted once on spawn as the camp's minion
/// budget. upstream: `NPC_SCOURGE_INVASION_MINION_FINDER`.
const NPC_MINION_FINDER: u32 = 16_356;
/// How far the finder count reaches. upstream: `GetFindersAmount`'s `60.0f`.
const FINDER_SCAN_RANGE: f32 = 60.0;
/// How far the wave's minion budget counts live minions: the whole camp. upstream: the `60.0f`
/// `NecroticShard::SpellHit` passes to `HasMinion`, which ignores it and scans `ATTACK_DISTANCE`
/// instead; this port honours the range — `UPSTREAM_BUGS.md` (The camp's minion budget only counts
/// minions touching the crystal).
const MINION_CAMP_RANGE: f32 = 60.0;
/// The spawn cadence window — a minion every 2–5 seconds while the camp stands. upstream:
/// `MinionspawnerAI`'s `AddCustomAction(EVENT_SPAWNER_SUMMON_MINION, 2000, 5000, ...)`.
const MINION_SPAWN_MIN_MS: u32 = 2_000;
const MINION_SPAWN_MAX_MS: u32 = 5_000;
/// A camp minion lingers an hour if it never finds a fight. upstream:
/// `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN, HOUR`.
const MINION_DESPAWN_MS: u32 = 60 * 60 * 1000;
/// The pink-lightning flash a minion arrives in. upstream: `SPELL_MINION_SPAWN_IN` (28234), cast on
/// each `MinionspawnerAI` summon.
const SPELL_MINION_SPAWN_IN: u32 = 28_234;

/// A Damaged Necrotic Shard's first wave, five seconds after it lands. upstream: the constructor's
/// `ResetTimer(EVENT_SHARD_MINION_SPAWNER_SMALL, 5000)`.
const DAMAGED_SHARD_FIRST_WAVE_MS: u32 = 5_000;

fn minion_spawn_delay() -> u32 {
    rand::rng().random_range(MINION_SPAWN_MIN_MS..=MINION_SPAWN_MAX_MS)
}

/// The crystal's damage gate: a blow lands only when its dealer carries the shard's own
/// faction template. Everything else — players, city guards, a Cultist Engineer's hand (faction
/// 190) — is zeroed; the crystal's own 28041 bolt, cast on itself when a cultist falls, lands.
///
/// upstream: `NecroticShard::DamageTaken`
/// (`if (dealer->GetFactionTemplateEntry() != m_creature->GetFactionTemplateEntry()) damage = 0;`).
fn shard_admits_damage(dealer_faction: u32, shard_faction: u32) -> bool {
    dealer_faction == shard_faction
}

/// The Damaged Necrotic Shard's buttress pulse: 5 seconds after it cracks into place, then once an
/// hour. upstream: `AddCustomAction(EVENT_SHARD_MINION_SPAWNER_BUTTRESS, 5000u, …)` +
/// `ResetTimer(EVENT_SHARD_MINION_SPAWNER_BUTTRESS, IN_MILLISECONDS * HOUR)`.
const BUTTRESS_FIRST_MS: u32 = 5_000;
const BUTTRESS_REPEAT_MS: u32 = 60 * 60 * 1000;
/// The summon circle the Cultist Engineers are ringed around. upstream: `GO_SUMMON_CIRCLE`.
const GO_SUMMON_CIRCLE: u32 = 181_136;
/// `CONTACT_DISTANCE` — how close that circle must be for the ring to be placed at all (no circle,
/// no cultists). upstream: `GetClosestGameObjectWithEntry(shard, GO_SUMMON_CIRCLE, CONTACT_DISTANCE)`.
const CONTACT_DISTANCE: f32 = 1.0;
/// The four Cultist Engineers' offsets from the circle's centre. upstream: `SummonCultists`'s
/// `6.95f * cos(angle)` / `6.75f * sin(angle)`.
const CULTIST_RING_X: f32 = 6.95;
const CULTIST_RING_Y: f32 = 6.75;
/// How long a summoned Cultist Engineer lingers — the hour that makes the buttress pulse a refresh.
/// upstream: `TEMPSPAWN_TIMED_OR_DEAD_DESPAWN, IN_MILLISECONDS * HOUR`.
const CULTIST_DESPAWN_MS: u32 = 60 * 60 * 1000;
/// How far the buttress sweeps for idle Shadows of Doom to clear before re-seating the cultists.
/// upstream: `DespawnShadowsOfDoom`'s `200.0f`.
const SHADOW_SWEEP_RANGE: f32 = 200.0;
/// `INSPECT_DISTANCE` — how far a dying Damaged Necrotic Shard sweeps for its own cultists, and how
/// far the buttress pulse sweeps for the summoner shield it lifts. upstream: `DespawnCultists`'s and
/// `SummonCultists`' `INSPECT_DISTANCE`.
const CULTIST_SWEEP_RANGE: f32 = 28.0;
/// The shield over the summoning circle, lifted as the cultists are seated. upstream:
/// `GO_SUMMONER_SHIELD`.
const GO_SUMMONER_SHIELD: u32 = 181_142;
/// The camp's fires and skull piles. upstream: `GO_UNDEAD_FIRE`, `GO_UNDEAD_FIRE_AURA`,
/// `GO_SKULLPILE_01` … `GO_SKULLPILE_04`.
const CAMP_DOODADS: [u32; 6] = [181_173, 181_174, 181_191, 181_192, 181_193, 181_194];
/// How far `DespawnEventDoodads` clears the camp's objects and its minion finders. upstream: its
/// `60.0f`.
const DOODAD_SWEEP_RANGE: f32 = 60.0;
/// How far the intact shard's doodad check looks for a fire or skull pile that did not come up.
/// upstream: custom action 10's `50.f`.
const DOODAD_CHECK_RANGE: f32 = 50.0;
/// When an intact shard checks its doodads came up with it. upstream: `AddCustomAction(10, 5000u,
/// …)`.
const DOODAD_CHECK_MS: u32 = 5_000;
/// The camp check: first 25 seconds after the shard rises, then every minute. upstream:
/// `AddCustomAction(11, 25000u, …)` + `ResetTimer(11, 60000u)`.
const CAMP_CHECK_FIRST_MS: u32 = 25_000;
const CAMP_CHECK_REPEAT_MS: u32 = 60_000;
/// How close a summoning circle must be for the camp to stand. upstream: custom action 11's
/// `GetClosestGameObjectWithEntry(m_creature, GO_SUMMON_CIRCLE, 2.f)`.
const CAMP_CIRCLE_RANGE: f32 = 2.0;
/// How far a living necropolis may be for the camp to stand. upstream: custom action 11's
/// `sqrtf(GetPosition().GetDistance(...)) <= 350.f` (`Position::GetDistance` is the SQUARED 3D
/// distance, so this is a plain 350-yard reach).
const NECROPOLIS_REACH: f32 = 350.0;
/// `SetRespawnDelay(-1)` read as the `uint32` it is stored in: an object cleared with the camp
/// stays down until something raises it again. upstream: `DespawnEventDoodads`.
const DOODAD_GONE_SECS: u32 = u32::MAX;
/// `REACT_PASSIVE`. upstream: `SharedDefines.h` `ReactStates`.
const REACT_PASSIVE: u8 = 0;

/// Clears a camp: its summoning circle, fires, skull piles and summoner shield (down for good —
/// until a shard's doodad check raises the fires and skulls again) and its minion finders.
/// upstream: `DespawnEventDoodads`.
fn despawn_event_doodads(ctx: &mut ScriptCtx<'_>) {
    for entry in [GO_SUMMON_CIRCLE, GO_SUMMONER_SHIELD]
        .into_iter()
        .chain(CAMP_DOODADS)
    {
        ctx.despawn_gameobjects_near_for(entry, DOODAD_SWEEP_RANGE, DOODAD_GONE_SECS);
    }
    for finder in ctx.creatures_near(NPC_MINION_FINDER, DOODAD_SWEEP_RANGE) {
        ctx.despawn_creature_after(finder, 0);
    }
}

/// Whether a camp still stands where it should: on a summoning circle, and — when the continent
/// knows of any necropolis at all — within reach of a living one in the shard's own zone. upstream:
/// custom action 11's two tests (`!necropoli.empty()` guards the second).
fn camp_is_anchored(ctx: &mut ScriptCtx<'_>) -> bool {
    if ctx
        .nearest_gameobject(GO_SUMMON_CIRCLE, CAMP_CIRCLE_RANGE)
        .is_none()
    {
        return false;
    }
    let necropoli = ctx.map_select_guids(NPC_NECROPOLIS_HEALTH);
    if necropoli.is_empty() {
        return true;
    }
    let zone = ctx.zone();
    let (x, y, z, _) = ctx.position();
    necropoli.into_iter().any(|necropolis| {
        let Some((nx, ny, nz, _)) = ctx.unit_position(necropolis) else {
            return false;
        };
        ctx.unit_zone(necropolis) == zone
            && ctx.unit_alive(necropolis)
            && (nx - x).hypot(ny - y).hypot(nz - z) <= NECROPOLIS_REACH
    })
}

/// Where the buttress pulse seats its four Cultist Engineers: on a ring around the summon circle at
/// `i · π/2` from the circle's own facing, each turned back towards it. upstream: `SummonCultists`'s
/// placement loop. The upstream `z + 5.0f` lift and its `UpdateGroundPositionZ` snap-back collapse
/// to the circle's own z here — the ring sits on the same flat circle pad, and we have no
/// ground-snap in the script context to undo the lift with.
fn cultist_ring(circle: (f32, f32, f32), orientation: f32) -> [(f32, f32, f32, f32); 4] {
    let (cx, cy, cz) = circle;
    std::array::from_fn(|i| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "i is 0..4 — exact in f32, mirroring the C++ float(i) cast"
        )]
        let angle = (i as f32).mul_add(std::f32::consts::FRAC_PI_2, orientation);
        (
            CULTIST_RING_X.mul_add(angle.cos(), cx),
            CULTIST_RING_Y.mul_add(angle.sin(), cy),
            cz,
            angle - std::f32::consts::PI,
        )
    })
}

/// The Necrotic Shard crystal. A slain Necrotic Shard cracks into a Damaged Necrotic Shard; the
/// damaged shard's death buffs nearby players and fires the death communique at the nearest relay
/// — the trigger for the relay → proxy → health chain above. While it stands, the shard's camp
/// throws Scourge minions at the players (the source of the Necrotic Runes the ritual demands).
///
/// upstream: `NecroticShard` (the `JustDied` and `SpellHitTarget` arms +
/// `HandleShardMinionSpawnerSmall`) **fused with `MinionspawnerAI` and `SPELL_CHOOSE_CAMP_TYPE`**:
/// upstream runs an invisible finder → trap → spawner-NPC chain (the shard casts
/// `SPELL_FIND_CAMP_TYPE` at finder NPCs, each fires a `SPELL_PH_SUMMON_MINION_TRAP_*` that summons a spawner NPC, and *that* runs the wave loop). The
/// trap `GameObject`s that chain hinges on (`GO_SUMMON_MINION_TRAP_*`, 181111/181155/181156) **do not
/// exist** in 1.12 data — the upstream header flags them as never-sniffed placeholders — so the
/// spawner NPCs (16306/16336/16338) are never instantiated (none are DB-spawned). We therefore run
/// `MinionspawnerAI`'s wave loop directly on the shard: every 2–5s it summons one minion from its
/// camp's pair (with the 1-in-217 rare upgrade), flashing each in with `SPELL_MINION_SPAWN_IN` —
/// the exact player-facing behaviour, minus the dead finder simulation.
///
/// The waves are **gated on the necropolis** exactly as upstream gates
/// `EVENT_SHARD_MINION_SPAWNER_SMALL`: an intact shard stands idle until the first
/// `SPELL_COMMUNIQUE_RELAY_TO_CAMP` reaches it, which (through `SPELL_CAMP_RECEIVES_COMMUNIQUE`)
/// counts its finders, chooses its camp type and starts the waves; a Damaged Necrotic Shard starts
/// its own five seconds after it lands.
///
/// The **buttress pulse** is ported straight: five seconds after the crystal cracks (and once an
/// hour after that) the Damaged Necrotic Shard heals itself to full, clears the idle Shadows of
/// Doom around it, and seats four fresh Cultist Engineers on the ring of its summon circle — which
/// is where the eight-rune ritual lives.
///
/// The **`DamageTaken` faction-gate** is ported as written ([`shard_admits_damage`]): a blow lands
/// only if its dealer carries the shard's own faction template (1630), so what cracks the crystal is
/// its own hand — the quarter a slain Shadow of Doom's zap makes it deal itself, and the 100-damage
/// bolt it casts on itself when a Cultist Engineer falls — or the camp's own Scourge. Its
/// `HealedBy` twin is NOT
/// ported, and deliberately: upstream's `uiHealedAmount = 0` writes through a reference that
/// `Unit::DealHeal` has already spent (`ModifyHealth` runs first, and `addhealth` is never read
/// again), so the "no healing possible" comment describes an intent the oracle does not carry out —
/// see `reports/parity/DELTA_new_content_aqu_hint_scourge.md` F5.
#[derive(Default)]
pub struct NecroticShardAi {
    /// Countdown to the next minion; `None` while the waves have not started. upstream:
    /// `EVENT_SHARD_MINION_SPAWNER_SMALL`, added disabled and started by the communique (intact
    /// shard) or the constructor (damaged shard).
    minion_ms: Option<u32>,
    /// The camp type, once chosen (also worn as its marker aura). upstream: `m_camptype`.
    camp: Option<CampType>,
    /// The camp's minion budget: the finders standing around it, counted once on spawn. upstream:
    /// `m_finders = GetFindersAmount(m_creature)`.
    finders: u32,
    /// Countdown to the next buttress pulse; `None` on the intact crystal, which has no buttress.
    /// upstream: `EVENT_SHARD_MINION_SPAWNER_BUTTRESS`, armed only for `NPC_DAMAGED_NECROTIC_SHARD`.
    buttress_ms: Option<u32>,
    /// Countdown to the next camp check (circle + living necropolis, else the camp is cleared and
    /// the shard despawns); `None` until the AI is built. upstream: custom action 11.
    camp_check_ms: Option<u32>,
    /// Countdown to the intact shard's one doodad check; `None` on the damaged shard and once it
    /// has run. upstream: custom action 10, added only for `NPC_NECROTIC_SHARD`.
    doodad_check_ms: Option<u32>,
}

impl NecroticShardAi {
    /// The camp's minion budget: the minion finders standing within 60 yd. upstream:
    /// `GetFindersAmount`.
    fn count_finders(ctx: &ScriptCtx<'_>) -> u32 {
        u32::try_from(
            ctx.creatures_near(NPC_MINION_FINDER, FINDER_SCAN_RANGE)
                .len(),
        )
        .unwrap_or(u32::MAX)
    }

    /// The necropolis's communique reaches the camp: an intact shard with no camp type yet counts
    /// its finders, chooses its camp type and starts its minion waves at once. Every later
    /// communique (and any reaching a damaged shard) changes nothing. upstream:
    /// `NecroticShard::SpellHit`'s `SPELL_CAMP_RECEIVES_COMMUNIQUE` arm — `if (!GetCampType(...) &&
    /// GetEntry() == NPC_NECROTIC_SHARD)` → `GetFindersAmount` + `SPELL_CHOOSE_CAMP_TYPE` +
    /// `ResetTimer(EVENT_SHARD_MINION_SPAWNER_SMALL, 0)`.
    fn receive_communique(&mut self, ctx: &mut ScriptCtx<'_>) {
        if ctx.entry() != NPC_NECROTIC_SHARD || self.camp.is_some() || CampType::worn(ctx).is_some()
        {
            return;
        }
        self.finders = Self::count_finders(ctx);
        self.camp = Some(CampType::choose(ctx));
        self.minion_ms = Some(0);
    }

    /// The buttress pulse: refill the crystal, clear the Shadows of Doom that are standing idle
    /// around it, and re-seat the four Cultist Engineers on the summon circle. upstream: the
    /// `EVENT_SHARD_MINION_SPAWNER_BUTTRESS` action (`SetHealthPercent(100)` +
    /// `DespawnShadowsOfDoom` + `SummonCultists`).
    fn buttress(ctx: &mut ScriptCtx<'_>) {
        // `set_health_pct` takes a 0.0–1.0 fraction, not upstream's 0–100 percent.
        ctx.set_health_pct(1.0);
        for shadow in ctx.creatures_near(NPC_SHADOW_OF_DOOM, SHADOW_SWEEP_RANGE) {
            // Only the ones nobody is fighting. upstream: `IsAlive() && !IsInCombat()`.
            if ctx.creature_victim(shadow).is_none() {
                ctx.despawn_creature_after(shadow, 0);
            }
        }
        // The shield over the circle lifts as the cultists take their places. upstream:
        // `SummonCultists` — `GO_SUMMONER_SHIELD` within `INSPECT_DISTANCE` → `ForcedDespawn()`.
        ctx.deactivate_gameobjects_near(GO_SUMMONER_SHIELD, CULTIST_SWEEP_RANGE);
        // No circle, no ring. upstream: `if (GameObject* gameObject = GetClosestGameObjectWithEntry
        // (shard, GO_SUMMON_CIRCLE, CONTACT_DISTANCE))`. The circle's own facing is read off the
        // shard, which its `SPELL_CREATE_CRYSTAL` seated on the circle.
        let Some(circle) = ctx.nearest_gameobject(GO_SUMMON_CIRCLE, CONTACT_DISTANCE) else {
            return;
        };
        let (_, _, _, orientation) = ctx.position();
        for point in cultist_ring(circle, orientation) {
            // upstream: `SummonCreature(NPC_CULTIST_ENGINEER, …, TEMPSPAWN_TIMED_OR_DEAD_DESPAWN,
            // IN_MILLISECONDS * HOUR, true)` — an active object.
            let cultist = ctx.summon_at(
                NPC_CULTIST_ENGINEER,
                point,
                TempSpawn::timed_or_dead(CULTIST_DESPAWN_MS),
                None,
                None,
            );
            ctx.make_active_object(cultist);
        }
    }
}

impl CreatureScript for NecroticShardAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the `NecroticShard` constructor — `SetActiveObjectState(true)`, the camp check
        // (custom action 11, both crystals) and `SetReactState(REACT_PASSIVE)`.
        let me = ctx.me();
        ctx.make_active_object(me);
        self.camp_check_ms = Some(CAMP_CHECK_FIRST_MS);
        if ctx.entry() == NPC_NECROTIC_SHARD {
            // "Just in case": a second crystal standing on this spot goes. upstream: the
            // constructor's `else` arm — `GetCreatureListWithEntryInGrid({NPC_NECROTIC_SHARD,
            // NPC_DAMAGED_NECROTIC_SHARD}, CONTACT_DISTANCE)` → `ForcedDespawn` all but itself.
            for entry in [NPC_NECROTIC_SHARD, NPC_DAMAGED_NECROTIC_SHARD] {
                for shard in ctx.creatures_near(entry, CONTACT_DISTANCE) {
                    if shard != me {
                        ctx.despawn_creature_after(shard, 0);
                    }
                }
            }
            // upstream: the same arm's `AddCustomAction(10, 5000u, …)`.
            self.doodad_check_ms = Some(DOODAD_CHECK_MS);
        }
        ctx.set_react_state(REACT_PASSIVE);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // The camp's 35-second communique timer, whose trigger bolts up the relay → proxy →
        // necropolis chain. upstream: `NecroticShard::Reset` — `DoCastSpellIfCan(nullptr,
        // SPELL_COMMUNIQUE_TIMER_CAMP, CAST_TRIGGERED | CAST_AURA_NOT_PRESENT)`.
        if !ctx.has_aura(SPELL_COMMUNIQUE_TIMER_CAMP) {
            ctx.cast_triggered_untargeted(SPELL_COMMUNIQUE_TIMER_CAMP);
        }
        let damaged = ctx.entry() == NPC_DAMAGED_NECROTIC_SHARD;
        if damaged {
            // The cracked crystal counts its finders and starts its waves five seconds after it
            // lands. upstream: the constructor's `NPC_DAMAGED_NECROTIC_SHARD` arm —
            // `m_finders = GetFindersAmount(m_creature)` + `ResetTimer(..._SMALL, 5000)`.
            self.finders = Self::count_finders(ctx);
            self.minion_ms = Some(DAMAGED_SHARD_FIRST_WAVE_MS);
        }
        // Only the cracked crystal buttresses itself, and its first pulse is 5 s after it lands.
        self.buttress_ms = damaged.then_some(BUTTRESS_FIRST_MS);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        match spell {
            // A slain Shadow of Doom's zap: the crystal deals itself a quarter of its health — its
            // own hand, so its faction gate admits the blow. A killing quarter is heard by
            // `just_died` as soon as this hook returns. upstream: `Creature::DealDamage(m_creature,
            // m_creature, GetMaxHealth() / 4, nullptr, DIRECT_DAMAGE, SPELL_SCHOOL_MASK_NORMAL,
            // nullptr, false)`.
            SPELL_ZAP_CRYSTAL_CORPSE => {
                let me = ctx.me();
                let quarter = ctx.creature_max_health(me) / 4;
                ctx.deal_damage(me, quarter);
            }
            // The relay's bolt lands: play the impact visual, whose hit starts the camp. The
            // visual is a self-cast, so its hit comes back through this hook (the engine holds it
            // until this call returns) and lands on the arm below. upstream:
            // `CastSpell(nullptr, SPELL_CAMP_RECEIVES_COMMUNIQUE, TRIGGERED_OLD_TRIGGERED)`.
            SPELL_COMMUNIQUE_RELAY_TO_CAMP => {
                ctx.cast_triggered_untargeted(SPELL_CAMP_RECEIVES_COMMUNIQUE);
            }
            SPELL_CAMP_RECEIVES_COMMUNIQUE => self.receive_communique(ctx),
            // A Damaged Necrotic Shard cracked from a crystal that had no camp yet is handed this
            // on landing. upstream: the `SPELL_CHOOSE_CAMP_TYPE` arm.
            SPELL_CHOOSE_CAMP_TYPE => self.camp = Some(CampType::choose(ctx)),
            _ => {}
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // A cultist the buttress pulse summoned is seated once it lands. upstream:
        // `SummonCultists` — `cultist->AI()->SendAIEvent(AI_EVENT_CUSTOM_A, shard, cultist,
        // NPC_CULTIST_ENGINEER)`.
        if entry == NPC_CULTIST_ENGINEER {
            ctx.notify(summon, EVENT_SEAT_CULTIST);
        }
    }

    fn spell_hit_target(&mut self, ctx: &mut ScriptCtx<'_>, _target: ObjectGuid, spell: u32) {
        // The broken crystal's corpse goes once its death bolt reaches the relay. upstream:
        // `NecroticShard::SpellHitTarget` — `NPC_DAMAGED_NECROTIC_SHARD` +
        // `SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH` → `ForcedDespawn()`.
        if ctx.entry() == NPC_DAMAGED_NECROTIC_SHARD
            && spell == SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH
        {
            ctx.despawn();
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if let Some(remaining) = self.doodad_check_ms {
            if remaining <= diff {
                // A fire or skull pile that did not come up with the camp is raised now. upstream:
                // custom action 10 — `if (!object->IsSpawned()) { SetRespawnTime(0); Respawn(); }`.
                self.doodad_check_ms = None;
                for entry in CAMP_DOODADS {
                    ctx.respawn_gameobjects_near(entry, DOODAD_CHECK_RANGE);
                }
            } else {
                self.doodad_check_ms = Some(remaining - diff);
            }
        }
        if let Some(remaining) = self.camp_check_ms {
            if remaining <= diff {
                // A camp off its circle, or with no living necropolis left near it, is cleared and
                // the crystal goes with it. upstream: custom action 11 — `DespawnEventDoodads` +
                // `ForcedDespawn()`, else `ResetTimer(11, 60000u)`.
                if !camp_is_anchored(ctx) {
                    self.camp_check_ms = None;
                    despawn_event_doodads(ctx);
                    ctx.despawn();
                    return;
                }
                self.camp_check_ms = Some(CAMP_CHECK_REPEAT_MS);
            } else {
                self.camp_check_ms = Some(remaining - diff);
            }
        }
        if let Some(remaining) = self.buttress_ms {
            if remaining <= diff {
                self.buttress_ms = Some(BUTTRESS_REPEAT_MS);
                Self::buttress(ctx);
            } else {
                self.buttress_ms = Some(remaining - diff);
            }
        }
        let Some(remaining) = self.minion_ms else {
            // No communique yet: the camp stands idle.
            return;
        };
        if remaining > diff {
            self.minion_ms = Some(remaining - diff);
            return;
        }
        self.minion_ms = Some(minion_spawn_delay());
        // The camp only takes another minion while the finders still outnumber the ones standing
        // in the camp. upstream: `if (m_finders < HasMinion(m_creature, 60.0f)) return;`.
        let in_the_camp: usize = SHARD_MINIONS
            .iter()
            .map(|&entry| ctx.creatures_near(entry, MINION_CAMP_RANGE).len())
            .sum();
        if wave_is_throttled(self.finders, u32::try_from(in_the_camp).unwrap_or(u32::MAX)) {
            return;
        }
        // A camp shows one rare at a time: the roll is skipped outright while one stands (or lies
        // dead) within 100 yd. upstream: `UncommonMinionspawner`'s pre-roll scan.
        let rare_present = RARE_MINIONS.iter().any(|&entry| {
            !ctx.creatures_near(entry, RARE_SCAN_RANGE).is_empty()
                || ctx.nearest_dead_creature(entry, RARE_SCAN_RANGE).is_some()
        });
        // The wave draws from the camp type the shard wears — a Damaged Necrotic Shard's was handed
        // to it on landing by the crystal it cracked from. A shard wearing none throws nothing:
        // upstream's finders ask it for its camp type, and with no camp aura it answers none.
        // upstream: `SpellHit(SPELL_FIND_CAMP_TYPE)`'s `HasAura(SPELL_CAMP_TYPE_*)` ladder.
        let Some(camp) = self.camp.or_else(|| CampType::worn(ctx)) else {
            return;
        };
        self.camp = Some(camp);
        let entry = camp.next_minion(rare_present);
        let at = ctx.position();
        // upstream: `SummonCreature(Entry, …, TEMPSPAWN_TIMED_OR_DEAD_DESPAWN, IN_MILLISECONDS *
        // HOUR, true)` — an active object.
        let minion = ctx.summon_at(
            entry,
            at,
            TempSpawn::timed_or_dead(MINION_DESPAWN_MS),
            None,
            None,
        );
        ctx.make_active_object(minion);
        // The pink-lightning arrival flash, an untriggered cast. upstream:
        // `m_creature->CastSpell(nullptr, SPELL_MINION_SPAWN_IN, TRIGGERED_NONE)`.
        let me = ctx.me();
        ctx.creature_cast_untargeted(me, SPELL_MINION_SPAWN_IN);
    }

    fn damage_taken(&mut self, ctx: &mut ScriptCtx<'_>, dealer: ObjectGuid, amount: &mut u32) {
        // Only the camp's own Scourge (and the crystal itself) can hurt the crystal — every other
        // hand's blow is zeroed outright. The blows meant to land are the crystal's own: the
        // quarter a slain Shadow of Doom's zap makes it deal itself, and its 100-damage bolt when a
        // cultist falls. upstream: `NecroticShard::DamageTaken`.
        if !shard_admits_damage(ctx.unit_faction(dealer), ctx.faction()) {
            *amount = 0;
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        match ctx.entry() {
            NPC_NECROTIC_SHARD => {
                // The crystal cracks: it leaves a Damaged Necrotic Shard in its place, whose own
                // buttress pulse brings the Cultist Engineers five seconds later. The damaged shard
                // keeps this camp's type — cast on itself as it lands, since this crystal is gone
                // by then — or, if no communique had chosen one yet, chooses its own.
                // upstream: `NecroticShard::JustDied` — `if (m_camptype) pShard->CastSpell(pShard,
                // m_camptype, …) else pShard->CastSpell(pShard, SPELL_CHOOSE_CAMP_TYPE, …)`.
                let at = ctx.position();
                let damaged = ctx.summon_at(
                    NPC_DAMAGED_NECROTIC_SHARD,
                    at,
                    TempSpawn::manual(),
                    None,
                    None,
                );
                let camp = self.camp.map_or(SPELL_CHOOSE_CAMP_TYPE, CampType::spell);
                ctx.summon_self_cast_on_landing(damaged, camp);
                ctx.despawn();
            }
            NPC_DAMAGED_NECROTIC_SHARD => {
                // Reward the players who broke it, then send the death bolt to the relay.
                ctx.cast_triggered_at_self(SPELL_SOUL_REVIVAL);
                if let Some(relay) = ctx.nearest_creature(NPC_NECROPOLIS_RELAY, COMMUNIQUE_RANGE) {
                    ctx.cast_triggered(relay, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH);
                }
                // The cultists go with it. upstream: `DespawnCultists(m_creature)`.
                for cultist in ctx.creatures_near(NPC_CULTIST_ENGINEER, CULTIST_SWEEP_RANGE) {
                    ctx.despawn_creature_after(cultist, 0);
                }
                // And the camp's objects around it. upstream: `DespawnEventDoodads(m_creature)`.
                despawn_event_doodads(ctx);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CampType, NPC_BONE_WITCH, NPC_LUMBERING_HORROR, NPC_SPIRIT_OF_THE_DAMNED};

    /// How many draws each statistical assertion takes. At the 1-in-217 rare chance the odds of
    /// seeing no rare at all across this many unguarded draws are `(216/217)^20000` ≈ 1e-40, so a
    /// green "no rare" run is evidence of the guard, not of luck.
    const DRAWS: usize = 20_000;

    fn is_rare(entry: u32) -> bool {
        matches!(
            entry,
            NPC_LUMBERING_HORROR | NPC_BONE_WITCH | NPC_SPIRIT_OF_THE_DAMNED
        )
    }

    #[test]
    fn a_camps_minion_budget_is_its_finder_count() {
        // upstream: `if (m_finders < HasMinion(m_creature, 60.0f)) return;` — the budget is the
        // number of minion finders (16356) counted within 60 yd, which the live DB puts at 18-28
        // per summon circle (42 circles, avg 26.7), not a flat five.
        assert!(
            !super::wave_is_throttled(27, 20),
            "a 27-finder camp still admits a 20th minion"
        );
        assert!(!super::wave_is_throttled(27, 27), "and a 27th");
        assert!(
            super::wave_is_throttled(27, 28),
            "but stops once the minions outnumber the finders"
        );
        // A camp whose finders are all gone spawns nothing at all.
        assert!(super::wave_is_throttled(0, 1));
        assert!(!super::wave_is_throttled(0, 0));
    }

    #[test]
    fn the_buttress_pulse_rings_four_cultists_around_the_circle() {
        // upstream: `SummonCultists` — four Cultist Engineers at `angle = i * PI/2 + circle
        // orientation`, offset 6.95 x / 6.75 y, each facing inward (`angle - PI`).
        let ring = super::cultist_ring((10.0, 20.0, 30.0), 0.0);
        assert_eq!(ring.len(), 4);
        let (x, y, z, o) = ring[0];
        assert!((x - 16.95).abs() < 0.01, "the first cultist stands +6.95 x");
        assert!((y - 20.0).abs() < 0.01);
        assert!((z - 30.0).abs() < 0.01);
        assert!(
            (o - (-std::f32::consts::PI)).abs() < 0.01,
            "and faces back at the circle"
        );
        // The other three sit at the remaining quarter-turns, still 6.95/6.75 out.
        let (x1, y1, ..) = ring[1];
        assert!((x1 - 10.0).abs() < 0.01 && (y1 - 26.75).abs() < 0.01);
        let (x2, y2, ..) = ring[2];
        assert!((x2 - 3.05).abs() < 0.01 && (y2 - 20.0).abs() < 0.01);
        let (x3, y3, ..) = ring[3];
        assert!((x3 - 10.0).abs() < 0.01 && (y3 - 13.25).abs() < 0.01);
    }

    /// The crystal's faction gate has to zero a player's hit while still admitting the blows the
    /// event depends on — the crystal's own, and those of the Scourge sharing its faction template.
    /// `set_damage_immune` could not express that, which is why the gate waited on the engine veto.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp`
    /// `NecroticShard::DamageTaken`
    #[test]
    fn the_shard_admits_only_its_own_faction() {
        /// Both shards (16136/16172) and the Shadow of Doom (16143) carry this faction template —
        /// verified by number in `vanilla.creature_template`.
        const FACTION_SCOURGE_INVASION: u32 = 1630;
        /// The Cultist Engineer's (16230) faction template — verified in the same query.
        const FACTION_CULTIST: u32 = 190;

        // The crystal's own hand (its self-dealt quarter, its 28041 bolt) and its Scourge MUST land.
        assert!(super::shard_admits_damage(
            FACTION_SCOURGE_INVASION,
            FACTION_SCOURGE_INVASION
        ));
        // A player (any player faction template) and a cultist's hand are zeroed.
        assert!(!super::shard_admits_damage(1, FACTION_SCOURGE_INVASION));
        assert!(!super::shard_admits_damage(
            FACTION_CULTIST,
            FACTION_SCOURGE_INVASION
        ));
    }

    #[test]
    fn a_camp_that_already_holds_a_rare_never_rolls_a_second_one() {
        for camp in [
            CampType::GhostGhoul,
            CampType::GhostSkeleton,
            CampType::GhoulSkeleton,
        ] {
            for _ in 0..DRAWS {
                assert!(
                    !is_rare(camp.next_minion(true)),
                    "UncommonMinionspawner returns false once a rare is in the camp"
                );
            }
        }
    }

    #[test]
    fn an_empty_camp_still_rolls_its_rares() {
        // The guard must not have killed the 1-in-217 upgrade outright: across three camps ×
        // 20 000 unguarded draws a rare is a near-certainty (~276 expected).
        let rares = [
            CampType::GhostGhoul,
            CampType::GhostSkeleton,
            CampType::GhoulSkeleton,
        ]
        .into_iter()
        .flat_map(|camp| (0..DRAWS).map(move |_| camp.next_minion(false)))
        .filter(|&entry| is_rare(entry))
        .count();
        assert!(rares > 0, "an empty camp can still roll a rare");
    }
}

/// A summon-circle (one of the three per necropolis): on spawn it conjures its Necrotic Shard,
/// which persists until destroyed. The Necropolis Health's sustain loop
/// ([`NecropolisHealthAi`]) raises its circles the first time, and later raises a consumed one
/// again where a living shard stands on it. upstream: the `GO_SUMMON_CIRCLE` trap casting
/// `SPELL_CREATE_CRYSTAL` (28344, summon `NPC_NECROTIC_SHARD`).
pub struct GoSummonCircle;

impl GameObjectScript for GoSummonCircle {
    fn on_spawn(&self, ctx: &mut GoSpawnCtx<'_>) {
        // 0 = persist until killed (the shard is cleared by players, not on a timer).
        ctx.summon_creature(NPC_NECROTIC_SHARD, TempSpawn::dead());
    }
}

/// How long a summoned Shadow of Doom lingers before despawning. upstream: the 1-hour
/// `SPELL_SUMMON_BOSS` duration.
const SHADOW_DESPAWN_MS: u32 = 60 * 60 * 1000;

/// The shard seating a Cultist Engineer it summoned on its ring. upstream: `SummonCultists` —
/// `SendAIEvent(AI_EVENT_CUSTOM_A, shard, cultist, NPC_CULTIST_ENGINEER)`.
const EVENT_SEAT_CULTIST: u32 = NPC_CULTIST_ENGINEER;
/// The summoner shield a seated cultist raises over itself. upstream:
/// `SPELL_CREATE_SUMMONER_SHIELD`.
const SPELL_CREATE_SUMMONER_SHIELD: u32 = 28_132;
/// The channel a seated cultist holds on the Damaged Necrotic Shard. upstream:
/// `SPELL_BUTTRESS_CHANNEL`.
const SPELL_BUTTRESS_CHANNEL: u32 = 28_078;
/// How long a seated cultist's body lies after it falls, in seconds. upstream: `SetCorpseDelay(10)`.
const CULTIST_CORPSE_DELAY_SECS: u32 = 10;
/// How long after it is seated a cultist starts its channel. upstream:
/// `ResetTimer(EVENT_CULTIST_CHANNELING, 1000)`.
const CULTIST_CHANNEL_DELAY_MS: u32 = 1_000;

/// The Cultist Engineer who channels at a Damaged Necrotic Shard. A player who carries eight
/// Necrotic Runes can disrupt the ritual: the runes are consumed, a Shadow of Doom is conjured to
/// turn on the player, and the cultist is undone.
///
/// Seated on the ring by the shard's buttress pulse, the cultist takes its place: its body will
/// linger only ten seconds once it falls, it raises the summoner shield, flashes in, and a second
/// later starts channelling the buttress at the crystal.
///
/// When it falls — undone by the ritual's Quiet Suicide or cut down — the nearest Damaged Necrotic
/// Shard within fifteen yards bolts itself for 100 (its own hand, which the crystal's faction gate
/// admits; the cultist's own faction-190 hand would be zeroed), and the summoner shield over the
/// cultist is taken down for good.
///
/// upstream: `npc_cultist_engineer` (the `ReceiveAIEvent(7166)` ritual — `SPELL_SUMMON_BOSS` +
/// `SPELL_QUIET_SUICIDE`, `ReceiveAIEvent(AI_EVENT_CUSTOM_A, …, NPC_CULTIST_ENGINEER)` +
/// `EVENT_CULTIST_CHANNELING`, and `JustDied`).
#[derive(Default)]
pub struct CultistEngineerAi {
    /// Countdown to the buttress channel; `None` until the shard seats the cultist. upstream:
    /// `EVENT_CULTIST_CHANNELING`, added disabled and armed by `AI_EVENT_CUSTOM_A`.
    channel_ms: Option<u32>,
}

impl CreatureScript for CultistEngineerAi {
    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // upstream: `ReceiveAIEvent(AI_EVENT_CUSTOM_A, …, NPC_CULTIST_ENGINEER)`.
        if event != EVENT_SEAT_CULTIST {
            return;
        }
        let me = ctx.me();
        // "Corpse despawns 10 seconds after a Shadow of Doom spawns." upstream:
        // `SetCorpseDelay(10)`.
        ctx.set_creature_corpse_delay(me, CULTIST_CORPSE_DELAY_SECS);
        // upstream: `CastSpell(m_creature, SPELL_CREATE_SUMMONER_SHIELD, TRIGGERED_OLD_TRIGGERED)`
        // + `CastSpell(m_creature, SPELL_MINION_SPAWN_IN, TRIGGERED_OLD_TRIGGERED)`.
        ctx.cast_triggered_at_self(SPELL_CREATE_SUMMONER_SHIELD);
        ctx.cast_triggered_at_self(SPELL_MINION_SPAWN_IN);
        // upstream: `ResetTimer(EVENT_CULTIST_CHANNELING, 1000)`.
        self.channel_ms = Some(CULTIST_CHANNEL_DELAY_MS);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        let Some(remaining) = self.channel_ms else {
            return;
        };
        if remaining > diff {
            self.channel_ms = Some(remaining - diff);
            return;
        }
        self.channel_ms = None;
        // The buttress channel, aimed by its script target at the Damaged Necrotic Shard.
        // upstream: `EVENT_CULTIST_CHANNELING` — `CastSpell(nullptr, SPELL_BUTTRESS_CHANNEL,
        // TRIGGERED_OLD_TRIGGERED)`.
        ctx.cast_triggered_untargeted(SPELL_BUTTRESS_CHANNEL);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: `GetClosestCreatureWithEntry(m_creature, NPC_DAMAGED_NECROTIC_SHARD, 15.0f)` →
        // `shard->CastSpell(shard, SPELL_DAMAGE_CRYSTAL, TRIGGERED_OLD_TRIGGERED)`.
        if let Some(shard) = ctx.nearest_creature(NPC_DAMAGED_NECROTIC_SHARD, CULTIST_SHARD_RANGE) {
            ctx.creature_cast_triggered_at_self(shard, SPELL_DAMAGE_CRYSTAL);
        }
        // upstream: `GetClosestGameObjectWithEntry(m_creature, GO_SUMMONER_SHIELD,
        // CONTACT_DISTANCE)` → `gameObject->Delete()`.
        ctx.delete_nearest_gameobject(GO_SUMMONER_SHIELD, CONTACT_DISTANCE);
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // The trance text + the single "disrupt his ritual" option.
        ctx.send_gossip_menu(
            player,
            0,
            &[GossipRow::new(
                gossip_icon::CHAT,
                "Use 8 necrotic runes and disrupt his ritual.",
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            )],
        );
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // Only a player carrying the full eight runes can disrupt the ritual.
        //
        // The close has no upstream line to transcribe: upstream drives this ritual with a *spell*
        // (`SPELL_SUMMON_BOSS` 31315, whose reagents are the eight runes, destroyed in `OnSummon`),
        // not with a gossip option, so `npc_cultist_engineer` has no `GossipSelect` and no
        // `CLOSE_GOSSIP_MENU` at all. The option is this port's own shape. It is closed here for
        // the same reason every sibling closes — the cultist is consumed by the ritual, so leaving
        // the window open would leave a dialog attached to a dead giver — and because the
        // engine used to close for it, so not closing would be a silent regression rather than a
        // fix. Flagged as a divergence from upstream's spell-driven form, not as a transcription.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        if ctx.item_count(player, ITEM_NECROTIC_RUNE) < NECROTIC_RUNE_COST {
            return;
        }
        ctx.close_gossip(player);
        ctx.take_item(player, ITEM_NECROTIC_RUNE, NECROTIC_RUNE_COST);
        // The disrupted ritual conjures a Shadow of Doom at the cultist's spot, which turns on the
        // summoner.
        let at = ctx.position();
        ctx.summon_at(
            NPC_SHADOW_OF_DOOM,
            at,
            TempSpawn::timed_ooc(SHADOW_DESPAWN_MS),
            Some(player),
            None,
        );
        // The cultist is consumed: it kills itself, so its `JustDied` bolts the crystal and drops
        // its shield, and its body lies the ten seconds its seating set. The death lands inside
        // this hook; the engine hands it to `just_died` as soon as the hook returns. upstream:
        // `m_creature->CastSpell(nullptr, SPELL_QUIET_SUICIDE, TRIGGERED_OLD_TRIGGERED)`.
        ctx.cast_triggered_untargeted(SPELL_QUIET_SUICIDE);
    }
}

/// Flameshocker's Touch, the second of the pair the Flameshocker picks between. upstream:
/// `SPELL_FLAMESHOCKERS_TOUCH2`.
const SPELL_FLAMESHOCKERS_TOUCH2: u32 = 28_329;
/// The Flameshocker's burning look, put on as it is created. upstream:
/// `SPELL_FLAMESHOCKER_IMMOLATE_VISUAL`.
const SPELL_FLAMESHOCKER_IMMOLATE_VISUAL: u32 = 28_330;
/// "Despawner, self" — its dummy effect fades an out-of-combat minion away. upstream:
/// `SPELL_DESPAWNER_SELF`.
const SPELL_DESPAWNER_SELF: u32 = 28_091;
/// The fade-out a despawning minion casts on itself; a minion it lands on leaves 3 s later.
/// upstream: `SPELL_SPIRIT_SPAWN_OUT`.
const SPELL_SPIRIT_SPAWN_OUT: u32 = 17_680;
/// How long after the fade-out lands the minion leaves. upstream: `ForcedDespawn(3000)`.
const SPIRIT_SPAWN_OUT_DESPAWN_MS: u32 = 3_000;
/// The first Flameshocker's Touch after a pull. upstream: `AddCombatAction(
/// EVENT_MINION_FLAMESHOCKERS_TOUCH, 2000u)`.
const FLAMESHOCKERS_TOUCH_FIRST_MS: u32 = 2_000;
/// The Flameshocker's Touch re-cast window. upstream: `urand(30000, 45000)`.
const FLAMESHOCKERS_TOUCH_MIN_MS: u32 = 30_000;
const FLAMESHOCKERS_TOUCH_MAX_MS: u32 = 45_000;
/// How long an armed Flameshocker waits before fading out of combat. upstream: the
/// `ResetCombatAction(EVENT_MINION_FLAMESHOCKERS_DESPAWN, 60000)`.
const FLAMESHOCKER_IDLE_DESPAWN_MS: u32 = 60_000;
/// A Pallid Horror arming the fade-out timer of a Flameshocker it streamed in. upstream:
/// `SendAIEvent(AI_EVENT_CUSTOM_A, pFlameshocker, pFlameshocker, NPC_FLAMESHOCKER)`.
const EVENT_ARM_FLAMESHOCKER_DESPAWN: u32 = NPC_FLAMESHOCKER;

/// The Scourge Invasion minions that carry their own AI (`scourge_invasion_minion`): the **Shadow
/// of Doom** the Cultist ritual summons, and the **Flameshocker** the city Pallid Horror summons.
/// The Shadow of Doom arrives in smoke, facing its summoner, immune to players and spitting one of
/// four doom-saying lines at them; five seconds later it turns on that summoner (narrowing its own
/// aggro radius to two yards so it does not peel off after passers-by) and hounds them with Mind
/// Flay and Fear. Any NPC it ends up fighting it instakills with Scourge Strike. When it falls its
/// death-throes collapse the nearest Damaged Necrotic Shard by a quarter of the crystal's health
/// (four slain Shadows bring a shard down, sending the death communique). The Flameshocker burns
/// from the moment it is created, scorches its victim with one of its two Flameshocker's Touches,
/// draws the city guards that catch sight of it, fades away a minute after its Pallid arms it if it
/// is not fighting, and on death lashes out with Flameshocker's Revenge. Any of them hit by the
/// minion fade-out leaves three seconds later.
///
/// upstream: `ScourgeMinion` (the `NPC_SHADOW_OF_DOOM` and `NPC_FLAMESHOCKER` arms,
/// `ReceiveAIEvent`, `SpellHit`, `MoveInLineOfSight`, `UpdateAI`) + its `JustDied`
/// `ZAP_CRYSTAL_CORPSE` (whose hit on the shard makes the *shard* deal itself `maxHealth / 4`, see
/// [`NecroticShardAi`]), and `SummonBoss::OnSummon`. The ritual here is a gossip option rather than
/// upstream's
/// `SPELL_SUMMON_BOSS` cast (see [`CultistEngineerAi`]), so `OnSummon`'s work and the
/// `AI_EVENT_CUSTOM_A` it sends run from the Shadow's own first spawn, where its summoner is known.
#[derive(Default)]
pub struct ScourgeMinionAi {
    /// Shadow of Doom: Mind Flay cadence. Flameshocker: Flameshocker's Touch cadence.
    ability_ms: u32,
    /// Shadow of Doom: Fear cadence (unused for the Flameshocker).
    fear_ms: u32,
    /// This minion is a Flameshocker (fixed when its AI is built). upstream: the constructor's
    /// `m_creature->GetEntry()` switch.
    flameshocker: bool,
    /// Flameshocker: the armed fade-out countdown, `None` until its Pallid arms it. upstream: the
    /// custom action `EVENT_MINION_FLAMESHOCKERS_DESPAWN`, added disabled.
    despawn_ms: Option<u32>,
    /// Shadow of Doom: the player who summoned it. upstream: `m_summonerGuid`, set by
    /// `AI_EVENT_CUSTOM_A`.
    summoner: Option<ObjectGuid>,
    /// Shadow of Doom: the countdown to turning on the summoner, `None` once it has fired. upstream:
    /// the one-shot custom action `EVENT_DOOM_START_ATTACK`.
    start_attack_ms: Option<u32>,
}

impl ScourgeMinionAi {
    /// The Shadow of Doom's five-second turn: it drops its immunity to players and, if its summoner
    /// is still on the map and in sight, goes for them with a two-yard aggro radius and fresh Mind
    /// Flay / Fear timers. upstream: the `EVENT_DOOM_START_ATTACK` custom action.
    fn doom_start_attack(&mut self, ctx: &mut ScriptCtx<'_>) {
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, false);
        let Some(player) = self.summoner else {
            return;
        };
        if !player.is_player() || !ctx.unit_exists(player) || !ctx.within_los(player) {
            return;
        }
        // upstream: `SetInCombatWith(player)` + `AttackStart(player)`.
        let me = ctx.me();
        ctx.start_attack(me, player);
        ctx.set_detection_range(DOOM_DETECTION_RANGE);
        self.ability_ms = DOOM_ABILITY_FIRST_MS;
        self.fear_ms = DOOM_ABILITY_FIRST_MS;
    }
}

impl CreatureScript for ScourgeMinionAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        match ctx.entry() {
            // upstream: the constructor's `NPC_SHADOW_OF_DOOM` arm — both combat actions at 2 s and
            // the one-shot start-attack action at 5 s.
            NPC_SHADOW_OF_DOOM => {
                self.ability_ms = DOOM_ABILITY_FIRST_MS;
                self.fear_ms = DOOM_ABILITY_FIRST_MS;
                self.start_attack_ms = Some(DOOM_START_ATTACK_MS);
            }
            // upstream: the constructor's `NPC_FLAMESHOCKER` arm — the touch timer, the disabled
            // fade-out action, and the immolate visual cast on itself.
            NPC_FLAMESHOCKER => {
                self.flameshocker = true;
                self.ability_ms = FLAMESHOCKERS_TOUCH_FIRST_MS;
                self.despawn_ms = None;
                ctx.cast_triggered_at_self(SPELL_FLAMESHOCKER_IMMOLATE_VISUAL);
            }
            _ => {}
        }
    }

    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // The combat actions start over; the custom actions (the fade-out, the start-attack) are
        // left running. upstream: `ResetTimersOnEvade`.
        if self.flameshocker {
            self.ability_ms = FLAMESHOCKERS_TOUCH_FIRST_MS;
        } else {
            self.ability_ms = DOOM_ABILITY_FIRST_MS;
            self.fear_ms = DOOM_ABILITY_FIRST_MS;
        }
    }

    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        if ctx.entry() != NPC_SHADOW_OF_DOOM {
            return;
        }
        let Some(summoner) = ctx.summoner() else {
            return;
        };
        // upstream: `SummonBoss::OnSummon` — immune to players, facing the summoner.
        ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_PLAYER, true);
        ctx.face_object(summoner);
        // upstream: `ReceiveAIEvent(AI_EVENT_CUSTOM_A, ..., NPC_SHADOW_OF_DOOM)` — remember the
        // summoner, greet them with one of the four lines, and arrive in smoke.
        self.summoner = Some(summoner);
        if let Some(&text) = BCT_SHADOW_OF_DOOM_TEXTS.choose(&mut rand::rng()) {
            ctx.broadcast_text(text, Some(summoner));
        }
        ctx.cast_triggered_at_self(SPELL_SPAWN_SMOKE);
    }

    fn on_notify(&mut self, _ctx: &mut ScriptCtx<'_>, _sender: ObjectGuid, event: u32) {
        // upstream: `ReceiveAIEvent(AI_EVENT_CUSTOM_A, …, NPC_FLAMESHOCKER)` →
        // `ResetCombatAction(EVENT_MINION_FLAMESHOCKERS_DESPAWN, 60000)`.
        if self.flameshocker && event == EVENT_ARM_FLAMESHOCKER_DESPAWN {
            self.despawn_ms = Some(FLAMESHOCKER_IDLE_DESPAWN_MS);
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: `SpellHit` — `SPELL_SPIRIT_SPAWN_OUT` → `ForcedDespawn(3000)`.
        if spell == SPELL_SPIRIT_SPAWN_OUT {
            ctx.despawn_after(SPIRIT_SPAWN_OUT_DESPAWN_MS);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        self.flameshocker
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // A city guard or leader that catches sight of a Flameshocker — near, in the clear, and not
        // already fighting — goes for it. upstream: `ScourgeMinion::MoveInLineOfSight` —
        // `IsGuardOrBoss(pWho)` → `pWho->AI()->AttackStart(m_creature)`.
        if !self.flameshocker
            || who.is_player()
            || !PALLID_GUARDS_AND_BOSSES.contains(&ctx.unit_entry(who))
            || !ctx.within_dist(who, VISIBILITY_DISTANCE_TINY)
            || ctx.creature_victim(who).is_some()
            || !ctx.within_los(who)
        {
            return;
        }
        let me = ctx.me();
        ctx.start_attack(who, me);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The fade-out runs in and out of combat: idle, the minion casts Despawner (self); still
        // fighting, it waits another minute. upstream: the `EVENT_MINION_FLAMESHOCKERS_DESPAWN`
        // custom action.
        if let Some(remaining) = self.despawn_ms {
            if remaining <= diff {
                self.despawn_ms = None;
                let me = ctx.me();
                if ctx.creature_in_combat(me) {
                    self.despawn_ms = Some(FLAMESHOCKER_IDLE_DESPAWN_MS);
                } else {
                    ctx.cast_triggered_at_self(SPELL_DESPAWNER_SELF);
                }
            } else {
                self.despawn_ms = Some(remaining - diff);
            }
        }
        // The Shadow of Doom's turn on its summoner runs in or out of combat, once. upstream: the
        // `EVENT_DOOM_START_ATTACK` custom action.
        if let Some(remaining) = self.start_attack_ms {
            if remaining <= diff {
                self.start_attack_ms = None;
                self.doom_start_attack(ctx);
            } else {
                self.start_attack_ms = Some(remaining - diff);
            }
        }
        let Some(victim) = ctx.victim() else {
            return;
        };
        // The combat timers run down in combat and, once due, wait for the minion to be free to
        // act; then each due action casts and re-arms whatever its cast returned. upstream:
        // `CombatActions::UpdateTimers` (a due timer only marks its action ready) +
        // `UnitAI::ExecuteActions` (`if (!CanExecuteCombatAction()) return;`, then every ready
        // `ExecuteAction` in id order) + `ScourgeMinion::ExecuteAction`.
        self.ability_ms = self.ability_ms.saturating_sub(diff);
        self.fear_ms = self.fear_ms.saturating_sub(diff);
        if ctx.can_execute_combat_action() {
            match ctx.entry() {
                NPC_SHADOW_OF_DOOM => {
                    // upstream: `EVENT_DOOM_MINDFLAY` (20) before `EVENT_DOOM_FEAR` (21) —
                    // `DoCastSpellIfCan(victim, ...)` then `ResetCombatAction(...)`.
                    if self.ability_ms == 0 {
                        ctx.cast(victim, SPELL_MINDFLAY);
                        self.ability_ms =
                            rand::rng().random_range(DOOM_MINDFLAY_MIN_MS..=DOOM_MINDFLAY_MAX_MS);
                    }
                    if self.fear_ms == 0 {
                        ctx.cast(victim, SPELL_FEAR);
                        self.fear_ms = DOOM_FEAR_MS;
                    }
                }
                // upstream: `EVENT_MINION_FLAMESHOCKERS_TOUCH` — one of the two touches, triggered,
                // then again in 30–45 s.
                NPC_FLAMESHOCKER if self.ability_ms == 0 => {
                    let touch = if rand::rng().random_bool(0.5) {
                        SPELL_FLAMESHOCKERS_TOUCH
                    } else {
                        SPELL_FLAMESHOCKERS_TOUCH2
                    };
                    ctx.cast_triggered(victim, touch);
                    self.ability_ms = rand::rng()
                        .random_range(FLAMESHOCKERS_TOUCH_MIN_MS..=FLAMESHOCKERS_TOUCH_MAX_MS);
                }
                _ => {}
            }
        }
        // Every non-Flameshocker minion instakills an NPC it is fighting — never a player or a
        // player's pet, never a friend. upstream: `ScourgeMinion::UpdateAI` — `if (GetEntry() !=
        // NPC_FLAMESHOCKER && IsWithinDistInMap(GetVictim(), 30.0f) &&
        // !GetVictim()->IsControlledByPlayer() && CanAttack(GetVictim())) DoCastSpellIfCan(
        // GetVictim(), SPELL_SCOURGE_STRIKE, CAST_TRIGGERED)`.
        if !self.flameshocker
            && ctx.within_dist(victim, SCOURGE_STRIKE_RANGE)
            && !ctx.is_player_controlled(victim)
            && ctx.can_attack(victim)
        {
            ctx.cast_triggered(victim, SPELL_SCOURGE_STRIKE);
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        match ctx.entry() {
            NPC_SHADOW_OF_DOOM => {
                // The death-throes zap, aimed by its script target at the Damaged Necrotic Shard,
                // whose hit makes the crystal crack itself by a quarter. upstream:
                // `m_creature->CastSpell(m_creature, SPELL_ZAP_CRYSTAL_CORPSE,
                // TRIGGERED_OLD_TRIGGERED)`.
                ctx.cast_triggered_at_self(SPELL_ZAP_CRYSTAL_CORPSE);
            }
            NPC_FLAMESHOCKER => {
                ctx.cast_triggered_at_self(SPELL_FLAMESHOCKERS_REVENGE);
            }
            _ => {}
        }
    }
}

/// `spell_despawner_self` (28091, a dummy on the caster): a minion that is not fighting casts the
/// fade-out on itself, which its own AI answers by leaving.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/scourge_invasion.cpp` [`DespawnerSelf`]
pub struct DespawnerSelf;

impl SpellScript for DespawnerSelf {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid) {
        // upstream: `if (!caster->IsInCombat()) caster->CastSpell(nullptr,
        // SPELL_SPIRIT_SPAWN_OUT, TRIGGERED_OLD_TRIGGERED)`.
        if !ctx.creature_in_combat(caster) {
            ctx.creature_cast_triggered_untargeted(caster, SPELL_SPIRIT_SPAWN_OUT);
        }
    }
}

/// The Pallid Horror (or Patchwork Terror) that raids a capital city. It arrives at the head of a
/// ring of 5–9 Flameshockers that trail it in formation, radiates an Aura of Fear, rouses the city
/// guards that catch sight of it, and while it fights yells across the zone, strikes the guard it
/// faces with Damage vs. Guards, and keeps a stream of fresh Flameshockers (up to 30) appearing by
/// the city's defenders. A storm rolls in as it arrives and clears when it falls; at its death
/// the city's leader proclaims the raid beaten, its Flameshockers die with it, and it leaves a
/// necrotic crystal for the city's daily quest.
///
/// upstream: `PallidHorrorAI` (`scourge_invasion.cpp`).
#[derive(Default)]
pub struct PallidHorrorAi {
    /// Whether the escort has been raised (once per life, at full health). upstream: the
    /// constructor's escort loop.
    escorted: bool,
    /// How many Flameshockers the escort was raised with — the ring's spacing. upstream: `amount`.
    escort_size: u32,
    /// The escort summons in the order they were raised, so each lands in its ring slot.
    escort_order: Vec<ObjectGuid>,
    /// Every Flameshocker this Horror has raised and that still stands. upstream: `m_flameshockers`.
    flameshockers: Vec<ObjectGuid>,
    /// The escort members still holding a ring slot, with their slot index. upstream:
    /// `m_flameshockFollowers`.
    followers: Vec<(ObjectGuid, u32)>,
    /// The formation upkeep beat. upstream: custom action 25 (2.5 s).
    formation_ms: u32,
    /// The combat yell beat. upstream: `EVENT_PALLID_RANDOM_YELL`.
    yell_ms: u32,
    /// The Damage-vs-Guards beat. upstream: `EVENT_PALLID_SPELL_DAMAGE_VS_GUARDS`.
    damage_vs_guards_ms: u32,
    /// The Flameshocker-summon beat. upstream: `EVENT_PALLID_SUMMON_FLAMESHOCKER`.
    summon_flameshocker_ms: u32,
}

impl PallidHorrorAi {
    /// The angle of ring slot `index` around the Horror: an even spread over the ring's size,
    /// turned to its facing. upstream: `float(i) * (M_PI_F / (float(size) / 2.f)) + orientation`.
    #[expect(
        clippy::cast_precision_loss,
        reason = "ring slots and sizes are single digits"
    )]
    fn ring_angle(index: u32, size: u32, orientation: f32) -> f32 {
        let size = size.max(1) as f32;
        index as f32 * (std::f32::consts::PI / (size / 2.0)) + orientation
    }

    /// Raises the Flameshocker escort. upstream: the constructor's `if (GetHealthPercent() ==
    /// 100.0f)` loop — `SummonCreature(NPC_FLAMESHOCKER, …, TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN,
    /// HOUR, true)` each; the follow, spawn-in flash and run happen as each lands.
    fn raise_escort(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.escorted = true;
        if ctx.health_pct() < 1.0 {
            return;
        }
        let at = ctx.position();
        self.escort_size = rand::rng().random_range(PALLID_ESCORT_MIN..=PALLID_ESCORT_MAX);
        for _ in 0..self.escort_size {
            let flameshocker = ctx.summon_at(
                NPC_FLAMESHOCKER,
                at,
                TempSpawn::timed_ooc_or_corpse(FLAMESHOCKER_DESPAWN_MS),
                None,
                None,
            );
            ctx.make_active_object(flameshocker);
            self.escort_order.push(flameshocker);
            self.flameshockers.push(flameshocker);
        }
    }

    /// Re-forms any escort member out of combat that has dropped out of its follow. upstream:
    /// custom action 25 — `if (!f->IsInCombat() && GetCurrentMovementGeneratorType() !=
    /// FOLLOW_MOTION_TYPE) { Clear(true, true); MoveFollow(m_creature, 2.5f, angle); }`.
    fn keep_formation(&self, ctx: &mut ScriptCtx<'_>) {
        let me = ctx.me();
        let (_, _, _, orientation) = ctx.position();
        let size = u32::try_from(self.followers.len()).unwrap_or(u32::MAX);
        for &(follower, index) in &self.followers {
            if !ctx.unit_alive(follower)
                || ctx.creature_victim(follower).is_some()
                || ctx.creature_is_following(follower)
            {
                continue;
            }
            let angle = Self::ring_angle(index, size, orientation);
            ctx.creature_follow_at(follower, me, PALLID_FORMATION_DIST, angle);
        }
    }

    /// A random creature of the city to bring a new Flameshocker in beside: one this Horror may
    /// attack, in its zone, not a civilian, with no Flameshocker already within 25 yards of it.
    /// upstream: `SelectRandomFlameshockerSpawnTarget(m_creature, nullptr, DEFAULT_VISIBILITY_BG)`.
    fn flameshocker_spawn_target(ctx: &mut ScriptCtx<'_>) -> Option<ObjectGuid> {
        let me = ctx.me();
        let zone = ctx.zone();
        let shockers: Vec<(f32, f32, f32)> = ctx
            .creatures_near(
                NPC_FLAMESHOCKER,
                FLAMESHOCKER_TARGET_RANGE + VISIBILITY_DISTANCE_TINY,
            )
            .into_iter()
            .filter_map(|shocker| ctx.unit_position(shocker))
            .map(|(x, y, z, _)| (x, y, z))
            .collect();
        let candidates: Vec<ObjectGuid> = ctx
            .unfriendly_units_in_range(me, FLAMESHOCKER_TARGET_RANGE)
            .into_iter()
            .filter(|&unit| {
                if unit.is_player() || ctx.unit_is_civilian(unit) || !ctx.can_attack(unit) {
                    return false;
                }
                let Some((x, y, z, _)) = ctx.unit_position(unit) else {
                    return false;
                };
                !shockers.iter().any(|&(sx, sy, sz)| {
                    (sx - x).powi(2) + (sy - y).powi(2) + (sz - z).powi(2)
                        <= VISIBILITY_DISTANCE_TINY.powi(2)
                })
            })
            .collect();
        let targets: Vec<ObjectGuid> = candidates
            .into_iter()
            .filter(|&unit| ctx.unit_zone(unit) == zone)
            .collect();
        targets.choose(&mut rand::rng()).copied()
    }

    /// Brings a fresh Flameshocker in beside a random defender, up to 30 standing. upstream:
    /// `EVENT_PALLID_SUMMON_FLAMESHOCKER` — `GetNearPoint(target, …, 5.0f, 5.0f, 0.0f)` +
    /// `SummonCreature(NPC_FLAMESHOCKER, …, TEMPSPAWN_TIMED_OR_DEAD_DESPAWN, HOUR, true)` and its
    /// spawn-in flash (cast as it lands, [`on_summoned`](CreatureScript::on_summoned)).
    fn summon_flameshocker(&mut self, ctx: &mut ScriptCtx<'_>) {
        if self.flameshockers.len() >= PALLID_MAX_FLAMESHOCKERS {
            return;
        }
        let Some(target) = Self::flameshocker_spawn_target(ctx) else {
            return;
        };
        let Some((x, y, z, o)) = ctx.unit_position(target) else {
            return;
        };
        // `GetNearPoint(searcher, …, searcher_size 5, distance2d 5, absAngle 0)`: the point lies
        // `5 + 5 + target bounding radius` due east of the target.
        let reach =
            FLAMESHOCKER_NEAR_SIZE + FLAMESHOCKER_NEAR_DIST + ctx.unit_bounding_radius(target);
        let flameshocker = ctx.summon_at(
            NPC_FLAMESHOCKER,
            (x + reach, y, z, o),
            TempSpawn::timed_or_dead(FLAMESHOCKER_DESPAWN_MS),
            None,
            None,
        );
        ctx.make_active_object(flameshocker);
        self.flameshockers.push(flameshocker);
    }

    /// Drops a Flameshocker that died or despawned from the lists, so the stream can replace it.
    /// upstream: `SummonedCreatureJustDied` / `SummonedCreatureDespawn`.
    fn forget_flameshocker(&mut self, summon: ObjectGuid) {
        self.flameshockers.retain(|&guid| guid != summon);
        self.followers.retain(|&(guid, _)| guid != summon);
    }
}

impl CreatureScript for PallidHorrorAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor — the escort, `SetCorpseDelay(10)`, and the storm over the
        // zone.
        if !self.escorted {
            self.raise_escort(ctx);
        }
        let me = ctx.me();
        ctx.set_creature_corpse_delay(me, PALLID_CORPSE_DELAY_SECS);
        let zone = ctx.zone();
        ctx.set_zone_weather(zone, WeatherType::Storm, PALLID_STORM_GRADE, true);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — the Aura of Fear (if it is not up), the formation re-check at once,
        // the combat beats' first timers, and a run.
        if !ctx.has_aura(SPELL_AURA_OF_FEAR) {
            ctx.cast_triggered_untargeted(SPELL_AURA_OF_FEAR);
        }
        self.formation_ms = 0;
        self.yell_ms = PALLID_COMBAT_ACTION_FIRST_MS;
        self.damage_vs_guards_ms = PALLID_COMBAT_ACTION_FIRST_MS;
        self.summon_flameshocker_ms = PALLID_COMBAT_ACTION_FIRST_MS;
        ctx.set_walk(false);
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        if entry != NPC_FLAMESHOCKER {
            return;
        }
        // The spawn-in flash. upstream: `pFlameshocker->CastSpell(pFlameshocker,
        // SPELL_MINION_SPAWN_IN, TRIGGERED_OLD_TRIGGERED)`.
        ctx.creature_cast_triggered_at_self(summon, SPELL_MINION_SPAWN_IN);
        // An escort member takes its ring slot and runs. upstream: the constructor loop's
        // `MoveFollow(m_creature, 2.5f, angle)` + `SetWalk(false)` + the followers map. One
        // streamed in beside a defender has its fade-out armed instead. upstream:
        // `EVENT_PALLID_SUMMON_FLAMESHOCKER` — `pFlameshocker->AI()->SendAIEvent(
        // AI_EVENT_CUSTOM_A, pFlameshocker, pFlameshocker, NPC_FLAMESHOCKER)`.
        let Some(index) = self.escort_order.iter().position(|&guid| guid == summon) else {
            ctx.notify(summon, EVENT_ARM_FLAMESHOCKER_DESPAWN);
            return;
        };
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        let me = ctx.me();
        let (_, _, _, orientation) = ctx.position();
        let angle = Self::ring_angle(index, self.escort_size, orientation);
        ctx.creature_follow_at(summon, me, PALLID_FORMATION_DIST, angle);
        ctx.set_creature_walk(summon, false);
        self.followers.push((summon, index));
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        self.forget_flameshocker(summon);
    }

    fn on_summon_despawn(&mut self, _ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        self.forget_flameshocker(summon);
    }

    fn reacts_to_sight(&self) -> bool {
        true
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // A city guard or leader that catches sight of it — near, in the clear, and not already
        // fighting — goes for it. upstream: `MoveInLineOfSight` — `IsGuardOrBoss(pWho)` +
        // `pWho->AI()->AttackStart(m_creature)`.
        if who.is_player()
            || !PALLID_GUARDS_AND_BOSSES.contains(&ctx.unit_entry(who))
            || !ctx.within_dist(who, VISIBILITY_DISTANCE_TINY)
            || ctx.creature_victim(who).is_some()
            || !ctx.within_los(who)
        {
            return;
        }
        let me = ctx.me();
        ctx.start_attack(who, me);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The formation upkeep runs in and out of combat. upstream: custom action 25.
        if self.formation_ms <= diff {
            self.keep_formation(ctx);
            self.formation_ms = PALLID_FORMATION_MS;
        } else {
            self.formation_ms -= diff;
        }
        let Some(victim) = ctx.victim() else {
            return;
        };
        // upstream: `EVENT_PALLID_RANDOM_YELL` — one of eight lines, zone-wide, every 65–300 s.
        if self.yell_ms <= diff {
            if let Some(&line) = BCT_PALLID_HORROR_YELLS.choose(&mut rand::rng()) {
                ctx.yell_to_zone(line);
            }
            self.yell_ms = rand::rng().random_range(65_000..=300_000);
        } else {
            self.yell_ms -= diff;
        }
        // upstream: `EVENT_PALLID_SPELL_DAMAGE_VS_GUARDS` — on its victim, every 11–81 s.
        if self.damage_vs_guards_ms <= diff {
            ctx.cast_triggered(victim, SPELL_DAMAGE_VS_GUARDS);
            self.damage_vs_guards_ms = rand::rng().random_range(11_000..=81_000);
        } else {
            self.damage_vs_guards_ms -= diff;
        }
        // upstream: `EVENT_PALLID_SUMMON_FLAMESHOCKER` — every 2 s.
        if self.summon_flameshocker_ms <= diff {
            self.summon_flameshocker(ctx);
            self.summon_flameshocker_ms = PALLID_SUMMON_FLAMESHOCKER_MS;
        } else {
            self.summon_flameshocker_ms -= diff;
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        let me = ctx.me();
        // The city's leader proclaims the raid beaten. upstream: `JustDied` — Bolvar's
        // `BCT_STORMWIND_BOLVAR_2` / Sylvanas' `BCT_UNDERCITY_SYLVANAS_1`, zone-wide.
        if let Some(bolvar) = ctx.nearest_creature(NPC_HIGHLORD_BOLVAR, VISIBILITY_DISTANCE_NORMAL)
        {
            ctx.yell_to_zone_by(bolvar, BCT_STORMWIND_BOLVAR_2, me);
        }
        if let Some(sylvanas) = ctx.nearest_creature(NPC_LADY_SYLVANAS, VISIBILITY_DISTANCE_NORMAL)
        {
            ctx.yell_to_zone_by(sylvanas, BCT_UNDERCITY_SYLVANAS_1, me);
        }
        // Its Flameshockers die with it. upstream: the `Suicide()` loop over `m_flameshockers`.
        for flameshocker in std::mem::take(&mut self.flameshockers) {
            if ctx.unit_alive(flameshocker) {
                ctx.instakill(flameshocker);
            }
        }
        self.followers.clear();
        let zone = ctx.zone();
        let crystal = if zone == ZONE_UNDERCITY {
            SPELL_SUMMON_FAINT_NECROTIC_CRYSTAL
        } else {
            SPELL_SUMMON_CRACKED_NECROTIC_CRYSTAL
        };
        ctx.cast_triggered_at_self(crystal);
        ctx.remove_aura(SPELL_AURA_OF_FEAR);
        // The city's next raid is scheduled from the moment this one falls. upstream:
        // `sWorldState.SetSITimer(index, now + urand(CITY_ATTACK_TIMER_MIN, …MAX))`.
        ctx.si_city_attack_defeated(zone);
        // The storm breaks. upstream: `SetWeather(zone, WEATHER_TYPE_RAIN, 0.0f, false)`.
        ctx.set_zone_weather(zone, WeatherType::Rain, 0.0, false);
    }
}

#[cfg(test)]
mod pallid_tests {
    use world_core::motion::motion_master::GeneratorKind;
    use world_core::world::testkit::ScriptHarness;

    use super::{NPC_FLAMESHOCKER, PallidHorrorAi};

    /// The Pallid Horror.
    const NPC_PALLID_HORROR: u32 = 16_394;
    /// A Stormwind City Guard.
    const NPC_STORMWIND_CITY_GUARD: u32 = 68;

    fn escort(map: &mut ScriptHarness) -> Vec<shared::ObjectGuid> {
        map.summon_requests()
            .into_iter()
            .filter(|r| r.entry == NPC_FLAMESHOCKER)
            .map(|r| r.guid)
            .collect()
    }

    /// The Horror rises with a ring of 5–9 Flameshockers, each falling in behind it at a run.
    /// upstream: `scourge_invasion.cpp` `PallidHorrorAI` constructor — `urand(5, 9)` summons, each
    /// `MoveFollow(m_creature, 2.5f, angle)` + `SetWalk(false)` + `SPELL_MINION_SPAWN_IN`.
    #[tokio::test]
    async fn the_horror_rises_with_a_following_ring_of_flameshockers() {
        // Arrange / Act
        let mut map = ScriptHarness::new();
        let horror =
            map.spawn_scripted(NPC_PALLID_HORROR, Box::<PallidHorrorAi>::default(), |_| {});
        let escort = escort(&mut map);
        let first = *escort.first().expect("an escort is raised");
        map.land_summon(first, horror);

        // Assert
        assert!((5..=9).contains(&escort.len()), "{} escorts", escort.len());
        assert_eq!(map.motion_kind(first), Some(GeneratorKind::Follow));
        assert!(map.runs_by_default(first));
    }

    /// A city guard that catches sight of it goes for it. upstream: `PallidHorrorAI::
    /// MoveInLineOfSight` — `IsGuardOrBoss(pWho)` → `pWho->AI()->AttackStart(m_creature)`.
    #[tokio::test]
    async fn a_guard_that_sees_it_attacks() {
        // Arrange
        let mut map = ScriptHarness::new();
        let horror =
            map.spawn_scripted(NPC_PALLID_HORROR, Box::<PallidHorrorAi>::default(), |_| {});
        let guard = map.spawn_creature(NPC_STORMWIND_CITY_GUARD, |c| c.position.x = 10.0);

        // Act
        map.dispatch(horror, |script, ctx| {
            script.move_in_line_of_sight(ctx, guard);
        });

        // Assert
        assert_eq!(map.victim(guard), Some(horror));
    }

    /// A slain Pallid Horror schedules its city's next raid `urand(45, 60)` minutes out. upstream:
    /// `PallidHorrorAI::JustDied` — `sWorldState.SetSITimer(SI_TIMER_STORMWIND / _UNDERCITY, now +
    /// urand(CITY_ATTACK_TIMER_MIN, CITY_ATTACK_TIMER_MAX))`.
    #[tokio::test]
    async fn a_slain_horror_schedules_its_citys_next_raid() {
        /// Stormwind City's zone and its `SI_TIMER_STORMWIND` slot.
        const ZONE_STORMWIND: u32 = 1519;
        const SI_TIMER_STORMWIND: usize = 6;
        // Arrange — the raid's timer has run down.
        let mut map = ScriptHarness::new();
        let horror =
            map.spawn_scripted(NPC_PALLID_HORROR, Box::<PallidHorrorAi>::default(), |_| {});
        assert_eq!(map.si_timer(SI_TIMER_STORMWIND), 0);

        // Act
        map.ctx(horror).si_city_attack_defeated(ZONE_STORMWIND);

        // Assert
        let timer = map.si_timer(SI_TIMER_STORMWIND);
        assert!(
            (45 * 60 * 1000..=60 * 60 * 1000).contains(&timer),
            "next raid in {timer} ms"
        );
        assert_eq!(map.si_timer(7), 0, "Undercity's clock is untouched");
    }

    /// Its Flameshockers die with it. upstream: `PallidHorrorAI::JustDied` — the `Suicide()` loop
    /// over `m_flameshockers`.
    #[tokio::test]
    async fn its_flameshockers_die_with_it() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let horror =
            map.spawn_scripted(NPC_PALLID_HORROR, Box::<PallidHorrorAi>::default(), |_| {});
        let escort = escort(&mut map);
        for &guid in &escort {
            map.land_summon(guid, horror);
        }

        // Act
        map.kill(horror, player);

        // Assert
        for guid in escort {
            assert!(
                map.creature(guid).is_none_or(|c| c.health == 0),
                "{guid:?} still stands"
            );
        }
    }
}

#[cfg(test)]
mod minion_tests {
    use shared::ObjectGuid;
    use world_core::scripts::SpellScript;
    use world_core::spells::{
        SPELL_ATTR_EX_EXCLUDE_CASTER, SPELL_ATTR_EX3_NO_AVOIDANCE, SpellTemplate, TARGET_UNIT,
    };
    use world_core::world::testkit::ScriptHarness;

    use world_core::scripts::CreatureScript;

    use super::{
        DOOM_DETECTION_RANGE, DOOM_FEAR_MS, DOOM_MINDFLAY_MAX_MS, DOOM_MINDFLAY_MIN_MS,
        DOOM_START_ATTACK_MS, DespawnerSelf, EVENT_ARM_FLAMESHOCKER_DESPAWN,
        FLAMESHOCKER_IDLE_DESPAWN_MS, NPC_FLAMESHOCKER, NPC_SHADOW_OF_DOOM, PallidHorrorAi,
        SPELL_DESPAWNER_SELF, SPELL_FEAR, SPELL_FLAMESHOCKER_IMMOLATE_VISUAL,
        SPELL_FLAMESHOCKERS_TOUCH, SPELL_FLAMESHOCKERS_TOUCH2, SPELL_MINDFLAY,
        SPELL_SCOURGE_STRIKE, SPELL_SPAWN_SMOKE, SPELL_SPIRIT_SPAWN_OUT, ScourgeMinionAi,
        UNIT_FLAG_IMMUNE_TO_PLAYER,
    };

    /// `SPELL_EFFECT_DUMMY` / `SPELL_EFFECT_APPLY_AURA` / `SPELL_AURA_MOD_RESISTANCE`.
    const EFFECT_DUMMY: i32 = 3;
    const EFFECT_APPLY_AURA: i32 = 6;
    const AURA_MOD_RESISTANCE: u32 = 22;
    /// `TARGET_UNIT_CASTER` / `TARGET_UNIT_ENEMY`.
    const TARGET_CASTER: u32 = 1;
    const TARGET_ENEMY: u32 = 6;
    /// A Stormwind City Guard. upstream: `NPC_STORMWIND_CITY_GUARD`.
    const NPC_STORMWIND_CITY_GUARD: u32 = 68;
    /// The Pallid Horror.
    const NPC_PALLID_HORROR: u32 = 16_394;

    /// A marker aura standing in for `id` on `target`, so a landed cast shows.
    fn marker(id: u32, target: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [EFFECT_APPLY_AURA, 0, 0];
        spell.implicit_target_a = [target, 0, 0];
        spell.apply_aura = [AURA_MOD_RESISTANCE, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// `spell_despawner_self` (28091): a dummy on the caster.
    fn despawner_self() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_DESPAWNER_SELF;
        spell.effect = [EFFECT_DUMMY, 0, 0];
        spell.implicit_target_a = [TARGET_CASTER, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// A map with the Flameshocker's spells and the despawner script bound.
    fn shocker_map() -> ScriptHarness {
        ScriptHarness::new()
            .with_spells([
                marker(SPELL_FLAMESHOCKER_IMMOLATE_VISUAL, TARGET_CASTER),
                marker(SPELL_FLAMESHOCKERS_TOUCH, TARGET_ENEMY),
                marker(SPELL_FLAMESHOCKERS_TOUCH2, TARGET_ENEMY),
                marker(SPELL_SPIRIT_SPAWN_OUT, TARGET_CASTER),
                despawner_self(),
            ])
            .with_spell_scripts([(
                SPELL_DESPAWNER_SELF,
                Box::new(DespawnerSelf) as Box<dyn SpellScript>,
            )])
    }

    fn flameshocker(map: &mut ScriptHarness) -> ObjectGuid {
        map.spawn_scripted(NPC_FLAMESHOCKER, Box::<ScourgeMinionAi>::default(), |_| {})
    }

    /// A Flameshocker burns from the moment it is created. upstream: `ScourgeMinion` constructor —
    /// `m_creature->CastSpell(m_creature, SPELL_FLAMESHOCKER_IMMOLATE_VISUAL, …)`.
    #[tokio::test]
    async fn a_flameshocker_is_created_burning() {
        // Arrange / Act
        let mut map = shocker_map();
        let shocker = flameshocker(&mut map);

        // Assert
        assert_eq!(
            map.aura_casters(shocker, SPELL_FLAMESHOCKER_IMMOLATE_VISUAL),
            vec![shocker]
        );
    }

    /// Armed by its Pallid, an idle Flameshocker casts Despawner (self) a minute later, fades out
    /// and leaves three seconds after that. upstream: `ReceiveAIEvent(AI_EVENT_CUSTOM_A)` →
    /// `EVENT_MINION_FLAMESHOCKERS_DESPAWN` → `DespawnerSelf` → `SPELL_SPIRIT_SPAWN_OUT` →
    /// `SpellHit` `ForcedDespawn(3000)`.
    #[tokio::test]
    async fn an_armed_idle_flameshocker_fades_out_after_a_minute() {
        // Arrange
        let mut map = shocker_map();
        let shocker = flameshocker(&mut map);
        map.dispatch(shocker, |script, ctx| {
            script.on_notify(ctx, shocker, EVENT_ARM_FLAMESHOCKER_DESPAWN);
        });

        // Act
        map.update(shocker, FLAMESHOCKER_IDLE_DESPAWN_MS - 1);
        let early = map.despawn_queued(shocker);
        map.update(shocker, 1);

        // Assert
        assert!(!early, "not before the minute is up");
        assert_eq!(
            map.aura_casters(shocker, SPELL_SPIRIT_SPAWN_OUT),
            vec![shocker],
            "the despawner fades it out"
        );
        assert!(map.despawn_queued(shocker), "and it leaves");
    }

    /// Unarmed, or still fighting when the minute is up, it stays. upstream: the custom action is
    /// added disabled, and re-arms itself for another minute while `IsInCombat()`.
    #[tokio::test]
    async fn an_unarmed_or_fighting_flameshocker_stays() {
        // Arrange
        let mut map = shocker_map();
        let unarmed = flameshocker(&mut map);
        let fighting = flameshocker(&mut map);
        let player = map.spawn_player();
        map.dispatch(fighting, |script, ctx| {
            script.on_notify(ctx, fighting, EVENT_ARM_FLAMESHOCKER_DESPAWN);
        });
        map.engage(fighting, player);

        // Act
        map.update(unarmed, 2 * FLAMESHOCKER_IDLE_DESPAWN_MS);
        map.update(fighting, FLAMESHOCKER_IDLE_DESPAWN_MS);

        // Assert
        assert!(!map.despawn_queued(unarmed));
        assert!(!map.despawn_queued(fighting));
        assert!(
            map.aura_casters(fighting, SPELL_SPIRIT_SPAWN_OUT)
                .is_empty()
        );
    }

    /// Flameshocker's Touch is one of two spells, cast triggered. upstream:
    /// `EVENT_MINION_FLAMESHOCKERS_TOUCH` — `PickRandomValue(SPELL_FLAMESHOCKERS_TOUCH,
    /// SPELL_FLAMESHOCKERS_TOUCH2)`, `CAST_TRIGGERED`.
    #[tokio::test]
    async fn the_flameshockers_touch_picks_between_two_spells() {
        let (mut seen_first, mut seen_second) = (false, false);
        for _ in 0..64 {
            // Arrange
            let mut map = shocker_map();
            let shocker = flameshocker(&mut map);
            let player = map.spawn_player();
            map.engage(shocker, player);

            // Act
            map.update(shocker, 2_000);

            // Assert
            let first = !map
                .aura_casters(player, SPELL_FLAMESHOCKERS_TOUCH)
                .is_empty();
            let second = !map
                .aura_casters(player, SPELL_FLAMESHOCKERS_TOUCH2)
                .is_empty();
            assert!(first ^ second, "exactly one touch lands");
            seen_first |= first;
            seen_second |= second;
        }
        assert!(seen_first && seen_second, "both touches are used");
    }

    /// A city guard that catches sight of a Flameshocker goes for it. upstream:
    /// `ScourgeMinion::MoveInLineOfSight` — `IsGuardOrBoss(pWho)` → `AttackStart(m_creature)`.
    #[tokio::test]
    async fn a_guard_that_sees_a_flameshocker_attacks() {
        // Arrange
        let mut map = shocker_map();
        let shocker = flameshocker(&mut map);
        let guard = map.spawn_creature(NPC_STORMWIND_CITY_GUARD, |c| c.position.x = 10.0);

        // Act
        let mut reacts = false;
        map.dispatch(shocker, |script, ctx| {
            reacts = script.reacts_to_sight();
            script.move_in_line_of_sight(ctx, guard);
        });

        // Assert
        assert!(reacts, "a Flameshocker watches for guards");
        assert_eq!(map.victim(guard), Some(shocker));
    }

    /// A summoned Shadow of Doom arrives in smoke and immune to players, and five seconds later
    /// turns on its summoner with its aggro radius narrowed to two yards. upstream:
    /// `SummonBoss::OnSummon` (`UNIT_FLAG_IMMUNE_TO_PLAYER`), `ReceiveAIEvent(AI_EVENT_CUSTOM_A)`
    /// (`SPELL_SPAWN_SMOKE`) and the `EVENT_DOOM_START_ATTACK` custom action.
    #[tokio::test]
    async fn a_shadow_of_doom_turns_on_its_summoner_after_five_seconds() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([
            marker(SPELL_SPAWN_SMOKE, TARGET_CASTER),
            marker(SPELL_MINDFLAY, TARGET_ENEMY),
            marker(SPELL_FEAR, TARGET_ENEMY),
        ]);
        let player = map.spawn_player();

        // Act
        let shadow = map.spawn_summoned(
            NPC_SHADOW_OF_DOOM,
            player,
            Box::<ScourgeMinionAi>::default(),
        );
        let immune = |map: &mut ScriptHarness| {
            map.creature(shadow)
                .is_some_and(|c| c.unit_flags & UNIT_FLAG_IMMUNE_TO_PLAYER != 0)
        };

        // Assert — it arrives in smoke, immune, and waits.
        assert_eq!(map.aura_casters(shadow, SPELL_SPAWN_SMOKE), vec![shadow]);
        assert!(immune(&mut map), "a fresh Shadow is immune to players");
        map.update(shadow, DOOM_START_ATTACK_MS - 1);
        assert!(
            immune(&mut map),
            "still immune before the five seconds are up"
        );
        assert_eq!(map.victim(shadow), None);

        // Act — the five seconds are up.
        map.update(shadow, 1);

        // Assert
        assert!(!immune(&mut map), "the immunity drops");
        assert_eq!(map.victim(shadow), Some(player), "it goes for its summoner");
        assert_eq!(
            map.detection_range_override(shadow),
            Some(DOOM_DETECTION_RANGE)
        );
    }

    /// Mind Flay comes back every 6.5 to 13 seconds, not on a fixed beat. upstream:
    /// `ResetCombatAction(EVENT_DOOM_MINDFLAY, urand(6500, 13000))`.
    #[tokio::test]
    async fn the_shadows_mind_flay_returns_in_six_and_a_half_to_thirteen_seconds() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..32 {
            // Arrange
            let mut map = ScriptHarness::new().with_spells([
                marker(SPELL_MINDFLAY, TARGET_ENEMY),
                marker(SPELL_FEAR, TARGET_ENEMY),
            ]);
            let player = map.spawn_player();
            let shadow = map.spawn_creature(NPC_SHADOW_OF_DOOM, |_| {});
            map.engage(shadow, player);
            let mut ai = ScourgeMinionAi {
                ability_ms: 2_000,
                fear_ms: 60_000,
                ..ScourgeMinionAi::default()
            };

            // Act
            ai.update(&mut map.ctx(shadow), 2_000);

            // Assert
            assert_eq!(map.aura_casters(player, SPELL_MINDFLAY), vec![shadow]);
            assert!(
                (DOOM_MINDFLAY_MIN_MS..=DOOM_MINDFLAY_MAX_MS).contains(&ai.ability_ms),
                "{}",
                ai.ability_ms
            );
            seen.insert(ai.ability_ms);
        }
        assert!(seen.len() > 1, "the re-cast window is rolled, not fixed");
    }

    /// A due Mind Flay or Fear is spent even when the cast itself fails — the timers are re-armed
    /// unconditionally once the Shadow may act. upstream: `ScourgeMinion::ExecuteAction` —
    /// `DoCastSpellIfCan(...)` then `ResetCombatAction(...)` whatever it returned.
    #[tokio::test]
    async fn the_shadows_spells_rearm_even_when_the_cast_fails() {
        // Arrange — no spell data, so neither cast can land.
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let shadow = map.spawn_creature(NPC_SHADOW_OF_DOOM, |_| {});
        map.engage(shadow, player);
        let mut ai = ScourgeMinionAi {
            ability_ms: 2_000,
            fear_ms: 2_000,
            ..ScourgeMinionAi::default()
        };

        // Act
        ai.update(&mut map.ctx(shadow), 2_000);

        // Assert
        assert!(
            (DOOM_MINDFLAY_MIN_MS..=DOOM_MINDFLAY_MAX_MS).contains(&ai.ability_ms),
            "Mind Flay re-armed: {}",
            ai.ability_ms
        );
        assert_eq!(ai.fear_ms, DOOM_FEAR_MS, "Fear re-armed");
    }

    /// A Shadow that cannot act yet — mid-cast — keeps its due spells waiting rather than spending
    /// them, and fires them once it is free. upstream: `UnitAI::ExecuteActions` — `if
    /// (!CanExecuteCombatAction()) return;` before any `ExecuteAction`.
    #[tokio::test]
    async fn a_casting_shadow_holds_its_due_spells() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([
            marker(SPELL_MINDFLAY, TARGET_ENEMY),
            marker(SPELL_FEAR, TARGET_ENEMY),
        ]);
        let player = map.spawn_player();
        let shadow = map.spawn_creature(NPC_SHADOW_OF_DOOM, |_| {});
        map.engage(shadow, player);
        map.begin_casting(shadow, SPELL_SPAWN_SMOKE, shadow, 10_000);
        let mut ai = ScourgeMinionAi {
            ability_ms: 2_000,
            fear_ms: 60_000,
            ..ScourgeMinionAi::default()
        };

        // Act
        ai.update(&mut map.ctx(shadow), 2_000);

        // Assert
        assert_eq!(
            ai.ability_ms, 0,
            "Mind Flay stays due while the Shadow casts"
        );
        assert!(map.aura_casters(player, SPELL_MINDFLAY).is_empty());

        // Act — the cast is over.
        map.ctx(shadow).interrupt_non_melee_spells();
        ai.update(&mut map.ctx(shadow), 1);

        // Assert
        assert_eq!(map.aura_casters(player, SPELL_MINDFLAY), vec![shadow]);
        assert!((DOOM_MINDFLAY_MIN_MS..=DOOM_MINDFLAY_MAX_MS).contains(&ai.ability_ms));
    }

    /// A Shadow of Doom instakills an NPC it is fighting with Scourge Strike, but never a player.
    /// upstream: `ScourgeMinion::UpdateAI` — the `SPELL_SCOURGE_STRIKE` arm.
    #[tokio::test]
    async fn a_shadow_scourge_strikes_an_npc_victim_but_not_a_player() {
        /// Two creature faction templates at war with each other.
        const SCOURGE: u32 = 1;
        const DEFENDER: u32 = 2;
        // Arrange
        let mut map = ScriptHarness::new()
            .with_faction_templates([(SCOURGE, 1, 1, 1, 2), (DEFENDER, 2, 2, 2, 1)])
            .with_spells([marker(SPELL_SCOURGE_STRIKE, TARGET_ENEMY)]);
        let player = map.spawn_player();
        let guard = map.spawn_creature(NPC_STORMWIND_CITY_GUARD, |c| c.faction = DEFENDER);
        let striker = map.spawn_creature(NPC_SHADOW_OF_DOOM, |c| c.faction = SCOURGE);
        let flayer = map.spawn_creature(NPC_SHADOW_OF_DOOM, |c| c.faction = SCOURGE);
        map.engage(striker, guard);
        map.engage(flayer, player);
        let quiet = || ScourgeMinionAi {
            ability_ms: 60_000,
            fear_ms: 60_000,
            ..ScourgeMinionAi::default()
        };

        // Act
        quiet().update(&mut map.ctx(striker), 100);
        quiet().update(&mut map.ctx(flayer), 100);

        // Assert
        assert_eq!(map.aura_casters(guard, SPELL_SCOURGE_STRIKE), vec![striker]);
        assert!(map.aura_casters(player, SPELL_SCOURGE_STRIKE).is_empty());
    }

    /// A Flameshocker the Pallid streams in beside a defender is armed to fade out. upstream:
    /// `EVENT_PALLID_SUMMON_FLAMESHOCKER` → `SendAIEvent(AI_EVENT_CUSTOM_A, …, NPC_FLAMESHOCKER)`.
    #[tokio::test]
    async fn the_pallid_arms_the_flameshockers_it_streams_in() {
        // Arrange
        let mut map = shocker_map();
        let horror =
            map.spawn_scripted(NPC_PALLID_HORROR, Box::<PallidHorrorAi>::default(), |_| {});
        let streamed = flameshocker(&mut map);

        // Act
        map.dispatch(horror, |script, ctx| {
            script.on_summoned(ctx, streamed, NPC_FLAMESHOCKER);
        });
        map.update(streamed, FLAMESHOCKER_IDLE_DESPAWN_MS);

        // Assert
        assert!(map.despawn_queued(streamed));
    }

    /// The Flameshocker's burning visual is cast NAMING the Flameshocker: an exclude-caster spell
    /// aimed at its own caster that way is refused, where a cast naming no unit would have been the
    /// selfTargeting cast and gone off. upstream: `ScourgeMinion` constructor —
    /// `m_creature->CastSpell(m_creature, SPELL_FLAMESHOCKER_IMMOLATE_VISUAL,
    /// TRIGGERED_OLD_TRIGGERED)` → classic/src/game/Spells/Spell.cpp `Spell::CheckCast`
    /// (:4902-4908).
    #[tokio::test]
    async fn the_flameshocker_names_itself_for_its_burning_visual() {
        // Arrange
        let mut visual = marker(SPELL_FLAMESHOCKER_IMMOLATE_VISUAL, TARGET_CASTER);
        visual.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        let mut map = ScriptHarness::new().with_spells([visual]);

        // Act
        let shocker = flameshocker(&mut map);

        // Assert
        assert!(
            map.aura_casters(shocker, SPELL_FLAMESHOCKER_IMMOLATE_VISUAL)
                .is_empty(),
            "CastSpell(m_creature) of an exclude-caster spell is refused"
        );
    }

    /// Despawner (self) fades its caster out with Spirit Spawn-out cast at NO unit: a unit-target
    /// stand-in has nothing to land on, where naming the caster would have put it there.
    /// upstream: `DespawnerSelf::OnEffectExecute` — `caster->CastSpell(nullptr,
    /// SPELL_SPIRIT_SPAWN_OUT, TRIGGERED_OLD_TRIGGERED)` → classic/src/game/Spells/Spell.cpp
    /// `Spell::CheckCast` (check targets, :5076-5079).
    #[tokio::test]
    async fn the_despawner_fades_its_caster_out_at_no_unit() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_spells([
                marker(SPELL_FLAMESHOCKER_IMMOLATE_VISUAL, TARGET_CASTER),
                marker(SPELL_SPIRIT_SPAWN_OUT, TARGET_UNIT),
                despawner_self(),
            ])
            .with_spell_scripts([(
                SPELL_DESPAWNER_SELF,
                Box::new(DespawnerSelf) as Box<dyn SpellScript>,
            )]);
        let shocker = flameshocker(&mut map);
        map.dispatch(shocker, |script, ctx| {
            script.on_notify(ctx, shocker, EVENT_ARM_FLAMESHOCKER_DESPAWN);
        });

        // Act
        map.update(shocker, FLAMESHOCKER_IDLE_DESPAWN_MS);

        // Assert
        assert!(
            map.aura_casters(shocker, SPELL_SPIRIT_SPAWN_OUT).is_empty(),
            "CastSpell(nullptr) names no unit for a unit-target spell"
        );
    }
}

#[cfg(test)]
mod necropolis_tests {
    use shared::ObjectGuid;
    use world_core::entities::Position;
    use world_core::scripts::{CreatureScript, SpellScript};
    use world_core::spells::{SPELL_ATTR_EX3_NO_AVOIDANCE, SpellTemplate};
    use world_core::world::testkit::ScriptHarness;

    use super::{
        BUTTRESS_FIRST_MS, CAMP_CHECK_FIRST_MS, CAMP_CHECK_REPEAT_MS, CULTIST_CHANNEL_DELAY_MS,
        CULTIST_CORPSE_DELAY_SECS, CultistEngineerAi, DOODAD_CHECK_MS, GO_SUMMON_CIRCLE,
        GO_SUMMONER_SHIELD, NPC_CULTIST_ENGINEER, NPC_MINION_FINDER, NPC_NECROPOLIS_HEALTH,
        SPELL_BUTTRESS_CHANNEL, SPELL_CREATE_SUMMONER_SHIELD, SPELL_MINION_SPAWN_IN,
    };
    use super::{
        CULTIST_SHARD_RANGE, EVENT_SEAT_CULTIST, ITEM_NECROTIC_RUNE, NECROTIC_RUNE_COST,
        NPC_SHADOW_OF_DOOM, SPELL_DAMAGE_CRYSTAL, SPELL_QUIET_SUICIDE, SPELL_ZAP_CRYSTAL_CORPSE,
        ScourgeMinionAi, gossip_action, gossip_sender,
    };
    use super::{
        CommuniqueTrigger, GoNecropolis, NPC_DAMAGED_NECROTIC_SHARD, NPC_NECROPOLIS_PROXY,
        NPC_NECROPOLIS_RELAY, NPC_NECROTIC_SHARD, NecropolisAi, NecropolisProxyAi,
        NecropolisRelayAi, NecroticShardAi, SHARD_MINIONS, SPELL_CAMP_RECEIVES_COMMUNIQUE,
        SPELL_CAMP_TYPE_GHOST_GHOUL, SPELL_CAMP_TYPE_GHOST_SKELETON,
        SPELL_CAMP_TYPE_GHOUL_SKELETON, SPELL_CHOOSE_CAMP_TYPE, SPELL_COMMUNIQUE_CAMP_TO_RELAY,
        SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH, SPELL_COMMUNIQUE_NECROPOLIS_TO_PROXIES,
        SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS, SPELL_COMMUNIQUE_PROXY_TO_RELAY,
        SPELL_COMMUNIQUE_RELAY_TO_CAMP, SPELL_COMMUNIQUE_RELAY_TO_PROXY,
        SPELL_COMMUNIQUE_TIMER_CAMP, SPELL_COMMUNIQUE_TIMER_NECROPOLIS,
    };
    use super::{
        HEALTH_SUSTAIN_FIRST_MS, HEALTH_SUSTAIN_REPEAT_MS, NECROPOLIS_RANGE, NPC_GHOUL_BERSERKER,
        NPC_NECROPOLIS, NecropolisHealthAi, SPELL_DESPAWNER_OTHER, SPELL_ZAP_NECROPOLIS,
    };
    use crate::eastern_kingdoms::world_eastern_kingdoms::WorldMapEasternKingdoms;

    /// upstream: `GO_UNDEAD_FIRE`.
    const GO_UNDEAD_FIRE: u32 = 181_173;
    /// upstream: `GO_SKULLPILE_01`.
    const GO_SKULLPILE_01: u32 = 181_191;

    /// upstream: `GO_NECROPOLIS_TINY`.
    const GO_NECROPOLIS_TINY: u32 = 181_154;

    /// A self-targeted marker aura standing in for the communique timer.
    fn timer_marker() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_COMMUNIQUE_TIMER_NECROPOLIS;
        // `SPELL_EFFECT_APPLY_AURA` / `TARGET_UNIT_CASTER` / `SPELL_AURA_MOD_RESISTANCE`.
        spell.effect = [6, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.apply_aura = [22, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// The necropolis creature is an active object. upstream: `NecropolisAI` constructor —
    /// `m_creature->SetActiveObjectState(true)`.
    #[tokio::test]
    async fn the_necropolis_is_an_active_object() {
        // Arrange / Act
        let mut map = ScriptHarness::new();
        let necropolis = map.spawn_scripted(NPC_NECROPOLIS, Box::new(NecropolisAi), |_| {});

        // Assert
        assert!(map.is_active_object(necropolis));
    }

    /// The proxy's bolt starts the necropolis's communique timer, once. upstream:
    /// `NecropolisAI::SpellHit`.
    #[tokio::test]
    async fn a_proxy_bolt_starts_the_communique_timer_once() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([timer_marker()]);
        let necropolis = map.spawn_scripted(NPC_NECROPOLIS, Box::new(NecropolisAi), |_| {});

        // Act
        for _ in 0..2 {
            map.dispatch(necropolis, |script, ctx| {
                script.spell_hit(ctx, necropolis, SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS);
            });
        }

        // Assert
        assert_eq!(
            map.aura_casters(necropolis, SPELL_COMMUNIQUE_TIMER_NECROPOLIS),
            vec![necropolis]
        );
    }

    /// A necropolis sunk more than ten yards below its spawn point is put straight back. upstream:
    /// `NecropolisAI::UpdateAI` → `NearTeleportTo(GetRespawnPosition())`.
    #[tokio::test]
    async fn a_sunken_necropolis_is_put_back_at_its_spawn_point() {
        // Arrange
        let mut map = ScriptHarness::new();
        let necropolis = map.spawn_scripted(NPC_NECROPOLIS, Box::new(NecropolisAi), |c| {
            c.position.z = 80.0;
        });
        let spawn = Position {
            z: 100.0,
            ..map.creature(necropolis).expect("spawned").position
        };
        map.set_spawn_origin(necropolis, spawn);

        // Act
        map.update(necropolis, 100);

        // Assert
        let z = map.creature(necropolis).map(|c| c.position.z);
        assert_eq!(z, Some(100.0));
    }

    /// A communique bolt standing in for `id`: a marker aura on the `TARGET_SCRIPT` (38) creature
    /// its script-target row names, so the bolt's arrival shows on the next link.
    fn bolt(id: u32) -> SpellTemplate {
        let mut spell = timer_marker();
        spell.id = id;
        spell.implicit_target_a = [38, 0, 0];
        spell
    }

    /// The four outbound communique bolts and the camp's own bolt, with the 1.12
    /// `spell_script_target` rows that aim each at the next link.
    fn communique_map() -> ScriptHarness {
        ScriptHarness::new().with_spells_and_script_targets(
            [
                bolt(SPELL_COMMUNIQUE_PROXY_TO_RELAY),
                bolt(SPELL_COMMUNIQUE_RELAY_TO_CAMP),
                bolt(SPELL_COMMUNIQUE_RELAY_TO_PROXY),
                bolt(SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS),
                bolt(SPELL_COMMUNIQUE_CAMP_TO_RELAY),
            ],
            [
                (SPELL_COMMUNIQUE_PROXY_TO_RELAY, 1, NPC_NECROPOLIS_RELAY),
                (SPELL_COMMUNIQUE_RELAY_TO_CAMP, 1, NPC_NECROTIC_SHARD),
                (SPELL_COMMUNIQUE_RELAY_TO_PROXY, 1, NPC_NECROPOLIS_PROXY),
                (SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS, 1, NPC_NECROPOLIS),
                (SPELL_COMMUNIQUE_CAMP_TO_RELAY, 1, NPC_NECROPOLIS_RELAY),
            ],
        )
    }

    /// The relay and the proxy are active objects, so the chain runs with no player near.
    /// upstream: the `NecropolisRelayAI` / `NecropolisProxyAI` constructors —
    /// `m_creature->SetActiveObjectState(true)`.
    #[tokio::test]
    async fn the_relay_and_the_proxy_are_active_objects() {
        // Arrange / Act
        let mut map = ScriptHarness::new();
        let relay = map.spawn_scripted(NPC_NECROPOLIS_RELAY, Box::new(NecropolisRelayAi), |_| {});
        let proxy = map.spawn_scripted(NPC_NECROPOLIS_PROXY, Box::new(NecropolisProxyAi), |_| {});

        // Assert
        assert!(map.is_active_object(relay));
        assert!(map.is_active_object(proxy));
    }

    /// The proxy passes the necropolis's bolt down to its relay and a relay's bolt up to the
    /// necropolis. upstream: `NecropolisProxyAI::SpellHit`.
    #[tokio::test]
    async fn the_proxy_passes_the_communique_both_ways() {
        // Arrange
        let mut map = communique_map();
        let proxy = map.spawn_scripted(NPC_NECROPOLIS_PROXY, Box::new(NecropolisProxyAi), |_| {});
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});
        let necropolis = map.spawn_creature(NPC_NECROPOLIS, |_| {});

        // Act
        map.dispatch(proxy, |script, ctx| {
            script.spell_hit(ctx, necropolis, SPELL_COMMUNIQUE_NECROPOLIS_TO_PROXIES);
            script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_PROXY);
        });

        // Assert
        assert_eq!(
            map.aura_casters(relay, SPELL_COMMUNIQUE_PROXY_TO_RELAY),
            vec![proxy]
        );
        assert_eq!(
            map.aura_casters(necropolis, SPELL_COMMUNIQUE_PROXY_TO_NECROPOLIS),
            vec![proxy]
        );
    }

    /// The relay passes the proxy's bolt down to its camp and a camp's bolt up to the proxy.
    /// upstream: `NecropolisRelayAI::SpellHit`.
    #[tokio::test]
    async fn the_relay_passes_the_communique_both_ways() {
        // Arrange
        let mut map = communique_map();
        let relay = map.spawn_scripted(NPC_NECROPOLIS_RELAY, Box::new(NecropolisRelayAi), |_| {});
        let proxy = map.spawn_creature(NPC_NECROPOLIS_PROXY, |_| {});
        let shard = map.spawn_creature(NPC_NECROTIC_SHARD, |_| {});

        // Act
        map.dispatch(relay, |script, ctx| {
            script.spell_hit(ctx, proxy, SPELL_COMMUNIQUE_PROXY_TO_RELAY);
            script.spell_hit(ctx, shard, SPELL_COMMUNIQUE_CAMP_TO_RELAY);
        });

        // Assert
        assert_eq!(
            map.aura_casters(shard, SPELL_COMMUNIQUE_RELAY_TO_CAMP),
            vec![relay]
        );
        assert_eq!(
            map.aura_casters(proxy, SPELL_COMMUNIQUE_RELAY_TO_PROXY),
            vec![relay]
        );
    }

    /// The camp's communique trigger sends the shard's bolt to the nearest relay. upstream:
    /// `CommuniqueTrigger::OnEffectExecute` — `target->CastSpell(nullptr,
    /// SPELL_COMMUNIQUE_CAMP_TO_RELAY, ...)`.
    #[tokio::test]
    async fn the_communique_trigger_bolts_the_relay() {
        // Arrange
        let mut map = communique_map();
        let shard = map.spawn_creature(NPC_NECROTIC_SHARD, |_| {});
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});

        // Act
        CommuniqueTrigger.on_effect(&mut map.ctx(shard), shard);

        // Assert
        assert_eq!(
            map.aura_casters(relay, SPELL_COMMUNIQUE_CAMP_TO_RELAY),
            vec![shard]
        );
    }

    /// A shard camp starts its communique timer as it comes up. upstream: `NecroticShard::Reset`.
    #[tokio::test]
    async fn a_shard_starts_its_communique_timer() {
        // Arrange
        let mut timer = timer_marker();
        timer.id = SPELL_COMMUNIQUE_TIMER_CAMP;
        let mut map = ScriptHarness::new().with_spells([timer]);

        // Act
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );

        // Assert
        assert_eq!(
            map.aura_casters(shard, SPELL_COMMUNIQUE_TIMER_CAMP),
            vec![shard]
        );
    }

    /// The shard's camp-type marker auras, so a chosen camp shows on the shard, and the camp's
    /// communique impact visual, whose hit on the shard is what starts the camp.
    fn camp_map() -> ScriptHarness {
        camp_map_with([camp_receives_communique()])
    }

    /// `SPELL_CAMP_RECEIVES_COMMUNIQUE` as the 1.12 data has it: `SPELL_EFFECT_DUMMY` on
    /// `TARGET_SELF`.
    fn camp_receives_communique() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_CAMP_RECEIVES_COMMUNIQUE;
        spell.effect = [3, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// [`camp_map`] with `extra` spells in the store beside the camp-type markers.
    fn camp_map_with(extra: impl IntoIterator<Item = SpellTemplate>) -> ScriptHarness {
        ScriptHarness::new().with_spells(
            [
                SPELL_CAMP_TYPE_GHOST_SKELETON,
                SPELL_CAMP_TYPE_GHOST_GHOUL,
                SPELL_CAMP_TYPE_GHOUL_SKELETON,
            ]
            .map(|id| {
                let mut spell = timer_marker();
                spell.id = id;
                spell
            })
            .into_iter()
            .chain(extra),
        )
    }

    /// The camp-type auras the shard wears.
    fn camp_auras(map: &mut ScriptHarness, shard: ObjectGuid) -> usize {
        [
            SPELL_CAMP_TYPE_GHOST_SKELETON,
            SPELL_CAMP_TYPE_GHOST_GHOUL,
            SPELL_CAMP_TYPE_GHOUL_SKELETON,
        ]
        .into_iter()
        .map(|id| map.aura_casters(shard, id).len())
        .sum()
    }

    /// The minions summoned so far.
    fn minions_summoned(map: &mut ScriptHarness) -> usize {
        map.summon_requests()
            .iter()
            .filter(|request| SHARD_MINIONS.contains(&request.entry))
            .count()
    }

    /// An intact shard throws no minion until the necropolis's communique reaches it; the first
    /// communique chooses its camp type and starts the waves at once, and a second one re-rolls
    /// nothing. upstream: `NecroticShard` — `EVENT_SHARD_MINION_SPAWNER_SMALL` is added disabled
    /// and only `SpellHit(SPELL_COMMUNIQUE_RELAY_TO_CAMP)` → `SPELL_CAMP_RECEIVES_COMMUNIQUE` →
    /// `if (!GetCampType(m_creature))` → `SPELL_CHOOSE_CAMP_TYPE` + `ResetTimer(..., 0)` starts it.
    #[tokio::test]
    async fn an_intact_shard_waits_for_the_communique_before_its_waves() {
        // Arrange — on its circle, so the camp check keeps it standing through the minute.
        let mut map = camp_map();
        map.spawn_gameobject(GO_SUMMON_CIRCLE, |_| {});
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});

        // Act — a minute with no communique.
        for _ in 0..60 {
            map.update(shard, 1_000);
        }

        // Assert
        assert_eq!(
            minions_summoned(&mut map),
            0,
            "no waves before the communique"
        );
        assert_eq!(camp_auras(&mut map, shard), 0, "and no camp type yet");

        // Act — the relay's bolt lands, twice.
        for _ in 0..2 {
            map.dispatch(shard, |script, ctx| {
                script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_CAMP);
            });
        }
        map.update(shard, 1);

        // Assert
        assert_eq!(minions_summoned(&mut map), 1, "the first wave is immediate");
        assert_eq!(camp_auras(&mut map, shard), 1, "one camp type, chosen once");
    }

    /// The spawn-in flash of each wave is the spawner's own, cast at NO unit — not aimed at the
    /// minion it just summoned. upstream: `MinionspawnerAI`'s `EVENT_SPAWNER_SUMMON_MINION` —
    /// `m_creature->CastSpell(nullptr, SPELL_MINION_SPAWN_IN, TRIGGERED_NONE)` (the shard plays the
    /// spawner here).
    #[tokio::test]
    async fn a_waves_spawn_in_flash_is_the_spawners_own() {
        // Arrange
        let mut flash = timer_marker();
        flash.id = SPELL_MINION_SPAWN_IN;
        let mut map = camp_map_with([camp_receives_communique(), flash]);
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});

        // Act
        map.dispatch(shard, |script, ctx| {
            script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_CAMP);
        });
        map.update(shard, 1);

        // Assert
        assert_eq!(minions_summoned(&mut map), 1);
        assert_eq!(
            map.aura_casters(shard, SPELL_MINION_SPAWN_IN),
            vec![shard],
            "the flash goes off at the spawner"
        );
    }

    /// The spawn-in flash is an untriggered cast, announced with `SMSG_SPELL_START`.
    /// upstream: `MinionspawnerAI`'s `EVENT_SPAWNER_SUMMON_MINION` —
    /// `m_creature->CastSpell(nullptr, SPELL_MINION_SPAWN_IN, TRIGGERED_NONE)`.
    #[tokio::test]
    async fn a_waves_spawn_in_flash_is_untriggered() {
        /// `SMSG_SPELL_START`.
        const SMSG_SPELL_START: u16 = 0x0131;
        // Arrange
        let mut flash = timer_marker();
        flash.id = SPELL_MINION_SPAWN_IN;
        let mut map = camp_map_with([camp_receives_communique(), flash]);
        let player = map.spawn_player();
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});
        map.dispatch(shard, |script, ctx| {
            script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_CAMP);
        });
        let _ = map.sent_opcodes(player);

        // Act
        map.update(shard, 1);

        // Assert
        assert_eq!(minions_summoned(&mut map), 1);
        assert!(map.sent_opcodes(player).contains(&SMSG_SPELL_START));
    }

    /// The relay's bolt starts the camp through the impact visual it plays on the shard, not on its
    /// own: the visual's hit is what counts the finders, chooses the camp and starts the waves, so a
    /// bolt whose visual never lands starts nothing. upstream: `NecroticShard::SpellHit` —
    /// `SPELL_COMMUNIQUE_RELAY_TO_CAMP` only casts `SPELL_CAMP_RECEIVES_COMMUNIQUE`, and the camp
    /// starts in that spell's own `SpellHit` arm.
    #[tokio::test]
    async fn the_communique_starts_the_camp_through_its_impact_visuals_hit() {
        for visual_lands in [true, false] {
            // Arrange
            let mut map = if visual_lands {
                camp_map()
            } else {
                camp_map_with([])
            };
            let shard = map.spawn_scripted(
                NPC_NECROTIC_SHARD,
                Box::<NecroticShardAi>::default(),
                |_| {},
            );
            let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});

            // Act
            map.dispatch(shard, |script, ctx| {
                script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_CAMP);
            });
            map.update(shard, 1);

            // Assert
            let started = usize::from(visual_lands);
            assert_eq!(
                minions_summoned(&mut map),
                started,
                "visual lands: {visual_lands}"
            );
            assert_eq!(
                camp_auras(&mut map, shard),
                started,
                "visual lands: {visual_lands}"
            );
        }
    }

    /// A Damaged Necrotic Shard needs no communique: its waves start five seconds after it lands,
    /// and the relay's bolt does not choose it a camp. upstream: the `NecroticShard` constructor's
    /// `NPC_DAMAGED_NECROTIC_SHARD` arm (`ResetTimer(EVENT_SHARD_MINION_SPAWNER_SMALL, 5000)`) and
    /// the `GetEntry() == NPC_NECROTIC_SHARD` guard on the communique arm.
    #[tokio::test]
    async fn a_damaged_shard_starts_its_own_waves() {
        // Arrange
        let mut map = camp_map();
        let shard = map.spawn_scripted(
            NPC_DAMAGED_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        // The camp type the crystal it cracked from handed it on landing.
        map.apply_aura(shard, shard, SPELL_CAMP_TYPE_GHOST_GHOUL);
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});
        map.dispatch(shard, |script, ctx| {
            script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_CAMP);
        });

        // Act / Assert
        map.update(shard, 4_999);
        assert_eq!(minions_summoned(&mut map), 0, "not before five seconds");
        assert_eq!(
            worn_camp(&mut map, shard),
            Some(SPELL_CAMP_TYPE_GHOST_GHOUL),
            "the communique chose nothing"
        );
        assert_eq!(camp_auras(&mut map, shard), 1);
        map.update(shard, 1);
        assert_eq!(minions_summoned(&mut map), 1);
    }

    /// The wave's minion budget counts the live minions the whole camp holds — the 60 yards the
    /// call site asks for — not only those within melee reach of the crystal. Upstream's
    /// `HasMinion` ignores its `range` and always scans `ATTACK_DISTANCE`, so a camp whose minions
    /// have spread out never stops throwing more: `UPSTREAM_BUGS.md` (The camp's minion budget only
    /// counts minions touching the crystal).
    ///
    /// upstream: `NecroticShard::SpellHit`'s `if (m_finders < HasMinion(m_creature, 60.0f)) return;`
    #[tokio::test]
    async fn a_camp_counts_its_minions_across_the_whole_camp() {
        // Arrange — a damaged shard with no finders around it, so a single live minion anywhere in
        // the camp spends its whole budget; that minion stands 30 yards out.
        let mut map = camp_map();
        let shard = map.spawn_scripted(
            NPC_DAMAGED_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        map.apply_aura(shard, shard, SPELL_CAMP_TYPE_GHOST_GHOUL);
        map.spawn_creature(NPC_GHOUL_BERSERKER, |c| c.position.x = 30.0);

        // Act — the first wave's beat.
        map.update(shard, 5_000);

        // Assert
        assert_eq!(
            minions_summoned(&mut map),
            0,
            "the camp's one minion already outnumbers its zero finders"
        );
    }

    /// The camp-type marker aura `shard` wears, if any.
    fn worn_camp(map: &mut ScriptHarness, shard: ObjectGuid) -> Option<u32> {
        [
            SPELL_CAMP_TYPE_GHOST_SKELETON,
            SPELL_CAMP_TYPE_GHOST_GHOUL,
            SPELL_CAMP_TYPE_GHOUL_SKELETON,
        ]
        .into_iter()
        .find(|&id| !map.aura_casters(shard, id).is_empty())
    }

    /// Kills the intact `shard` and lands the Damaged Necrotic Shard it cracks into, bound to its
    /// script, the way the off-task summon load does.
    fn crack(map: &mut ScriptHarness, shard: ObjectGuid) -> ObjectGuid {
        let killer = map.spawn_player();
        map.kill(shard, killer);
        let damaged = map
            .summon_requests()
            .iter()
            .find(|request| request.entry == NPC_DAMAGED_NECROTIC_SHARD)
            .map(|request| request.guid)
            .expect("the slain crystal cracks into a damaged shard");
        map.land_scripted_summon(damaged, shard, Box::<NecroticShardAi>::default());
        damaged
    }

    /// A cracked crystal keeps its camp: the Damaged Necrotic Shard lands wearing the camp type the
    /// intact shard had chosen, cast on itself — not a fresh roll. upstream: `NecroticShard::JustDied`
    /// — `if (m_camptype) pShard->CastSpell(pShard, m_camptype, TRIGGERED_OLD_TRIGGERED)`.
    #[tokio::test]
    async fn a_cracked_shard_keeps_its_camp_type() {
        // Arrange
        let mut map = camp_map();
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |_| {});
        map.dispatch(shard, |script, ctx| {
            script.spell_hit(ctx, relay, SPELL_COMMUNIQUE_RELAY_TO_CAMP);
        });
        let camp = worn_camp(&mut map, shard).expect("the communique chose a camp");

        // Act
        let damaged = crack(&mut map, shard);

        // Assert
        assert_eq!(worn_camp(&mut map, damaged), Some(camp));
        assert_eq!(map.aura_casters(damaged, camp), vec![damaged]);
    }

    /// A crystal slain before any communique chose its camp hands the Damaged Necrotic Shard
    /// `SPELL_CHOOSE_CAMP_TYPE`, which picks it one as it lands. upstream: `NecroticShard::JustDied`
    /// — `else pShard->CastSpell(pShard, SPELL_CHOOSE_CAMP_TYPE, TRIGGERED_OLD_TRIGGERED)` → the
    /// damaged shard's `SpellHit(SPELL_CHOOSE_CAMP_TYPE)`.
    #[tokio::test]
    async fn a_shard_cracked_before_its_communique_chooses_a_camp_as_it_lands() {
        // Arrange
        let mut choose = timer_marker();
        choose.id = SPELL_CHOOSE_CAMP_TYPE;
        // `SPELL_EFFECT_SCRIPT_EFFECT` / `TARGET_UNIT_CASTER`, as in the 1.12 data.
        choose.effect = [77, 0, 0];
        choose.apply_aura = [0, 0, 0];
        let mut map = camp_map_with([choose]);
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );

        // Act
        let damaged = crack(&mut map, shard);

        // Assert
        assert_eq!(
            camp_auras(&mut map, damaged),
            1,
            "one camp type, on landing"
        );
    }

    /// A shard wearing no camp type throws no minion: it never rolls one of its own on a wave.
    /// upstream: `SpellHit(SPELL_FIND_CAMP_TYPE)` — with no `SPELL_CAMP_TYPE_*` aura none of the
    /// trap-summon arms fires.
    #[tokio::test]
    async fn a_shard_with_no_camp_type_throws_nothing() {
        // Arrange
        let mut map = camp_map();
        let shard = map.spawn_scripted(
            NPC_DAMAGED_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );

        // Act
        map.update(shard, 5_000);

        // Assert
        assert_eq!(minions_summoned(&mut map), 0);
        assert_eq!(camp_auras(&mut map, shard), 0, "and chose none itself");
    }

    /// A Necrotic Shard on the continent map, standing on its summoning circle at the origin.
    fn anchored_camp(entry: u32) -> (ScriptHarness, ObjectGuid) {
        let mut map =
            ScriptHarness::new().with_map_script(Box::<WorldMapEasternKingdoms>::default());
        map.spawn_gameobject(GO_SUMMON_CIRCLE, |_| {});
        let shard = map.spawn_scripted(entry, Box::<NecroticShardAi>::default(), |_| {});
        (map, shard)
    }

    /// A necropolis (its health hub) at `x` yards from the origin, made known to the continent.
    fn necropolis_at(map: &mut ScriptHarness, x: f32) -> ObjectGuid {
        let necropolis = map.spawn_creature(NPC_NECROPOLIS_HEALTH, |c| c.position.x = x);
        map.announce_creature(necropolis);
        necropolis
    }

    /// A shard with no summoning circle under it clears its camp and goes, 25 seconds after it
    /// rises: the circle, the fires and skull piles and the summoner shield within 60 yards, and the
    /// minion finders. What stands further out is left alone. upstream: `NecroticShard` custom
    /// action 11 → `DespawnEventDoodads` + `ForcedDespawn()`.
    #[tokio::test]
    async fn a_shard_off_its_circle_clears_its_camp_and_goes() {
        // Arrange
        let mut map = ScriptHarness::new();
        let shard = map.spawn_scripted(
            NPC_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        let skulls = map.spawn_gameobject(GO_SKULLPILE_01, |go| go.position.x = 10.0);
        let shield = map.spawn_gameobject(GO_SUMMONER_SHIELD, |go| go.position.x = 5.0);
        let far_skulls = map.spawn_gameobject(GO_SKULLPILE_01, |go| go.position.x = 70.0);
        let finder = map.spawn_creature(NPC_MINION_FINDER, |c| c.position.x = 20.0);

        // Act / Assert
        map.update(shard, CAMP_CHECK_FIRST_MS - 1);
        assert!(map.creature(shard).is_some(), "not before 25 seconds");
        assert!(map.gameobject_spawned(skulls));
        map.update(shard, 1);
        assert!(map.creature(shard).is_none(), "the crystal goes");
        assert!(!map.gameobject_spawned(skulls), "its skull pile goes");
        assert!(!map.gameobject_spawned(shield), "its shield goes");
        assert!(map.gameobject_spawned(far_skulls), "one 70 yards out stays");
        assert!(
            map.despawn_queued(finder) || map.creature(finder).is_none(),
            "its minion finder goes"
        );
    }

    /// A camp on its circle stands while a living necropolis in its zone is within 350 yards, and
    /// is cleared at the next minute's check once that necropolis has fallen. upstream: custom
    /// action 11's `IsAlive() && distance <= 350.f` count, re-armed with `ResetTimer(11, 60000u)`.
    #[tokio::test]
    async fn a_camp_goes_once_its_necropolis_falls() {
        // Arrange
        let (mut map, shard) = anchored_camp(NPC_DAMAGED_NECROTIC_SHARD);
        let necropolis = necropolis_at(&mut map, 300.0);

        // Act / Assert
        map.update(shard, CAMP_CHECK_FIRST_MS);
        assert!(
            map.creature(shard).is_some(),
            "a living necropolis holds the camp"
        );
        map.kill(necropolis, shard);
        assert!(
            !map.ctx(shard).unit_alive(necropolis),
            "the necropolis fell"
        );
        map.update(shard, CAMP_CHECK_REPEAT_MS - 1);
        assert!(map.creature(shard).is_some(), "checked once a minute");
        map.update(shard, 1);
        assert!(
            map.creature(shard).is_none(),
            "no living necropolis: the camp goes"
        );
    }

    /// A necropolis more than 350 yards off does not hold a camp; a continent that knows of no
    /// necropolis at all does not clear one. upstream: custom action 11 — the reach test, under its
    /// `!necropoli.empty()` guard.
    #[tokio::test]
    async fn a_camp_needs_a_necropolis_in_reach_when_the_continent_has_any() {
        // Arrange
        let (mut far, far_shard) = anchored_camp(NPC_NECROTIC_SHARD);
        necropolis_at(&mut far, 351.0);
        let (mut none, lone_shard) = anchored_camp(NPC_NECROTIC_SHARD);

        // Act
        far.update(far_shard, CAMP_CHECK_FIRST_MS);
        none.update(lone_shard, CAMP_CHECK_FIRST_MS);

        // Assert
        assert!(
            far.creature(far_shard).is_none(),
            "351 yards is out of reach"
        );
        assert!(
            none.creature(lone_shard).is_some(),
            "no necropolis known: it stays"
        );
    }

    /// Five seconds after an intact shard rises, a fire or skull pile of its camp that did not come
    /// up is raised; a damaged shard does not check. upstream: the constructor's `else` arm —
    /// `AddCustomAction(10, 5000u, …)` → `SetRespawnTime(0)` + `Respawn()` on each unspawned doodad
    /// within 50 yards.
    #[tokio::test]
    async fn an_intact_shard_raises_the_doodads_that_did_not_come_up() {
        for (entry, raised) in [
            (NPC_NECROTIC_SHARD, true),
            (NPC_DAMAGED_NECROTIC_SHARD, false),
        ] {
            // Arrange
            let (mut map, shard) = anchored_camp(entry);
            let fire = map.spawn_dormant_gameobject(GO_UNDEAD_FIRE, 0, |go| go.position.x = 10.0);
            map.load_grid_at(10.0, 0.0);

            // Act / Assert
            map.update(shard, DOODAD_CHECK_MS - 1);
            assert!(
                !map.gameobject_spawned(fire),
                "entry {entry}: not before five seconds"
            );
            map.update(shard, 1);
            assert_eq!(map.gameobject_spawned(fire), raised, "entry {entry}");
        }
    }

    /// A Damaged Necrotic Shard's death clears its camp's objects. upstream: `NecroticShard::JustDied`
    /// (`NPC_DAMAGED_NECROTIC_SHARD`) → `DespawnEventDoodads(m_creature)`.
    #[tokio::test]
    async fn a_dying_damaged_shard_clears_its_camp() {
        // Arrange
        let (mut map, shard) = anchored_camp(NPC_DAMAGED_NECROTIC_SHARD);
        let fire = map.spawn_gameobject(GO_UNDEAD_FIRE, |go| go.position.x = 10.0);
        let killer = map.spawn_player();

        // Act
        map.kill(shard, killer);

        // Assert
        assert!(!map.gameobject_spawned(fire));
    }

    /// The broken crystal goes once its death bolt reaches the relay: the bolt's hit on the relay
    /// is what clears the corpse. upstream: `NecroticShard::SpellHitTarget` —
    /// `NPC_DAMAGED_NECROTIC_SHARD` + `SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH` → `ForcedDespawn()`.
    #[tokio::test]
    async fn a_broken_shard_goes_once_its_death_bolt_lands() {
        // Arrange — the death bolt as a marker on the unit it is aimed at, so its landing shows.
        let mut death_bolt = timer_marker();
        death_bolt.id = SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH;
        // `TARGET_UNIT`, the unit the bolt is cast at, as in the 1.12 data.
        death_bolt.implicit_target_a = [25, 0, 0];
        let mut map = camp_map_with([death_bolt]);
        let shard = map.spawn_scripted(
            NPC_DAMAGED_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |c| c.position.x = 50.0);
        let killer = map.spawn_player();

        // Act
        map.kill(shard, killer);

        // Assert
        assert_eq!(
            map.aura_casters(relay, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH),
            vec![shard],
            "the death bolt reached the relay"
        );
        assert!(
            map.despawn_queued(shard) || map.creature(shard).is_none(),
            "the broken crystal goes"
        );
    }

    /// A cultist the buttress pulse seats takes its place: a ten-second corpse, the summoner shield
    /// and the spawn-in flash at once, and the buttress channel at the crystal a second later.
    /// upstream: `SummonCultists` — `SendAIEvent(AI_EVENT_CUSTOM_A, shard, cultist,
    /// NPC_CULTIST_ENGINEER)` → `npc_cultist_engineer::ReceiveAIEvent` → `EVENT_CULTIST_CHANNELING`.
    #[tokio::test]
    async fn a_seated_cultist_raises_its_shield_and_channels_at_the_crystal() {
        // Arrange — the cultist's spells as markers on whom they land.
        let marker = |id: u32| {
            let mut spell = timer_marker();
            spell.id = id;
            spell
        };
        let mut map = ScriptHarness::new().with_spells_and_script_targets(
            [
                marker(SPELL_CREATE_SUMMONER_SHIELD),
                marker(SPELL_MINION_SPAWN_IN),
                bolt(SPELL_BUTTRESS_CHANNEL),
            ],
            [(SPELL_BUTTRESS_CHANNEL, 1, NPC_DAMAGED_NECROTIC_SHARD)],
        );
        map.spawn_gameobject(GO_SUMMON_CIRCLE, |_| {});
        let shard = map.spawn_scripted(
            NPC_DAMAGED_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |_| {},
        );
        map.update(shard, BUTTRESS_FIRST_MS);
        let cultist = map
            .summon_requests()
            .iter()
            .find(|request| request.entry == NPC_CULTIST_ENGINEER)
            .map(|request| request.guid)
            .expect("the buttress pulse seats the cultists");

        // Act
        map.land_scripted_summon(cultist, shard, Box::<CultistEngineerAi>::default());

        // Assert
        assert_eq!(
            map.corpse_delay_override(cultist),
            Some(CULTIST_CORPSE_DELAY_SECS)
        );
        assert_eq!(
            map.aura_casters(cultist, SPELL_CREATE_SUMMONER_SHIELD),
            vec![cultist]
        );
        assert_eq!(
            map.aura_casters(cultist, SPELL_MINION_SPAWN_IN),
            vec![cultist]
        );
        map.update(cultist, CULTIST_CHANNEL_DELAY_MS - 1);
        assert!(
            map.aura_casters(shard, SPELL_BUTTRESS_CHANNEL).is_empty(),
            "not before a second"
        );
        map.update(cultist, 1);
        assert_eq!(
            map.aura_casters(shard, SPELL_BUTTRESS_CHANNEL),
            vec![cultist]
        );
    }

    /// A self-targeted marker aura standing in for `id`, so the unit it lands on shows it.
    fn self_marker(id: u32) -> SpellTemplate {
        let mut spell = timer_marker();
        spell.id = id;
        spell
    }

    /// `SPELL_QUIET_SUICIDE` (3617) as in the 1.12 data: `SPELL_EFFECT_INSTAKILL` on the caster.
    fn quiet_suicide() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_QUIET_SUICIDE;
        spell.effect = [1, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// A Damaged Necrotic Shard `x` yards from the origin, at `health` of 40.
    fn damaged_shard_at(map: &mut ScriptHarness, x: f32, health: u32) -> ObjectGuid {
        map.spawn_scripted(
            NPC_DAMAGED_NECROTIC_SHARD,
            Box::<NecroticShardAi>::default(),
            |c| {
                c.position.x = x;
                c.max_health = 40;
                c.health = health;
            },
        )
    }

    /// A slain Cultist Engineer has the nearest Damaged Necrotic Shard within 15 yards bolt itself
    /// for 100 (its own hand, so the crystal's faction gate lets it through), and the summoner
    /// shield over the cultist goes. A shard further out is left alone. upstream:
    /// `npc_cultist_engineer::JustDied` — `GetClosestCreatureWithEntry(m_creature,
    /// NPC_DAMAGED_NECROTIC_SHARD, 15.0f)` → `shard->CastSpell(shard, SPELL_DAMAGE_CRYSTAL, …)`, then
    /// `GetClosestGameObjectWithEntry(m_creature, GO_SUMMONER_SHIELD, CONTACT_DISTANCE)->Delete()`.
    #[tokio::test]
    async fn a_slain_cultist_bolts_the_crystal_and_drops_its_shield() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([self_marker(SPELL_DAMAGE_CRYSTAL)]);
        let shard = damaged_shard_at(&mut map, CULTIST_SHARD_RANGE - 5.0, 40);
        let far_shard = damaged_shard_at(&mut map, -(CULTIST_SHARD_RANGE + 5.0), 40);
        let shield = map.spawn_gameobject(GO_SUMMONER_SHIELD, |_| {});
        let cultist = map.spawn_summoned(
            NPC_CULTIST_ENGINEER,
            shard,
            Box::<CultistEngineerAi>::default(),
        );
        let killer = map.spawn_player();

        // Act
        map.kill(cultist, killer);

        // Assert
        assert_eq!(
            map.aura_casters(shard, SPELL_DAMAGE_CRYSTAL),
            vec![shard],
            "the near crystal bolts itself"
        );
        assert!(map.aura_casters(far_shard, SPELL_DAMAGE_CRYSTAL).is_empty());
        assert!(!map.gameobject_spawned(shield), "the shield is gone");
    }

    /// The disrupted ritual does not spirit the cultist away: it casts Quiet Suicide on itself, so
    /// it dies — its `JustDied` bolting the crystal and dropping its shield — and its body lies the
    /// ten seconds its seating set. upstream: `npc_cultist_engineer::ReceiveAIEvent(7166)` →
    /// `m_creature->CastSpell(nullptr, SPELL_QUIET_SUICIDE, TRIGGERED_OLD_TRIGGERED)`.
    #[tokio::test]
    async fn the_ritual_kills_the_cultist_and_its_death_runs() {
        // Arrange
        let mut map = ScriptHarness::new()
            .with_known_items([ITEM_NECROTIC_RUNE])
            .with_spells([quiet_suicide(), self_marker(SPELL_DAMAGE_CRYSTAL)]);
        let shard = damaged_shard_at(&mut map, 10.0, 40);
        let shield = map.spawn_gameobject(GO_SUMMONER_SHIELD, |_| {});
        let cultist = map.spawn_summoned(
            NPC_CULTIST_ENGINEER,
            shard,
            Box::<CultistEngineerAi>::default(),
        );
        map.dispatch(cultist, |script, ctx| {
            script.on_notify(ctx, shard, EVENT_SEAT_CULTIST);
        });
        let player = map.spawn_player();
        map.give_item(player, ITEM_NECROTIC_RUNE, NECROTIC_RUNE_COST);
        let before = tokio::time::Instant::now();

        // Act
        map.dispatch(cultist, |script, ctx| {
            script.on_gossip_select(
                ctx,
                player,
                gossip_sender::MAIN,
                gossip_action::INFO_DEF + 1,
            );
        });

        // Assert
        assert!(
            map.summon_requests()
                .iter()
                .any(|request| request.entry == NPC_SHADOW_OF_DOOM),
            "the Shadow of Doom is conjured"
        );
        assert_eq!(
            map.creature(cultist).map(|c| c.health),
            Some(0),
            "the cultist lies dead where it stood"
        );
        assert_eq!(
            map.aura_casters(shard, SPELL_DAMAGE_CRYSTAL),
            vec![shard],
            "its JustDied bolted the crystal"
        );
        assert!(!map.gameobject_spawned(shield), "its shield is gone");
        let corpse_gone = map
            .temp_summon_expires_at(cultist)
            .expect("the corpse is on a clock");
        let linger = std::time::Duration::from_secs(u64::from(CULTIST_CORPSE_DELAY_SECS));
        assert!(
            corpse_gone >= before + linger && corpse_gone <= tokio::time::Instant::now() + linger,
            "the body lies ten seconds"
        );
    }

    /// A slain Shadow of Doom zaps the nearest Damaged Necrotic Shard, and the zap's hit makes the
    /// shard deal itself a quarter of its health. upstream: `ScourgeMinion::JustDied` —
    /// `CastSpell(m_creature, SPELL_ZAP_CRYSTAL_CORPSE, …)` (aimed at the shard by its script
    /// target) — and `NecroticShard::SpellHit`'s `SPELL_ZAP_CRYSTAL_CORPSE` arm —
    /// `DealDamage(m_creature, m_creature, GetMaxHealth() / 4, …)`.
    #[tokio::test]
    async fn a_slain_shadow_zaps_the_crystal_which_cracks_itself_a_quarter() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells_and_script_targets(
            [bolt(SPELL_ZAP_CRYSTAL_CORPSE)],
            [(SPELL_ZAP_CRYSTAL_CORPSE, 1, NPC_DAMAGED_NECROTIC_SHARD)],
        );
        let shard = damaged_shard_at(&mut map, 10.0, 40);
        let player = map.spawn_player();
        let shadow = map.spawn_summoned(
            NPC_SHADOW_OF_DOOM,
            player,
            Box::<ScourgeMinionAi>::default(),
        );

        // Act
        map.kill(shadow, player);

        // Assert
        assert_eq!(
            map.aura_casters(shard, SPELL_ZAP_CRYSTAL_CORPSE),
            vec![shadow],
            "the zap reaches the crystal"
        );
        assert_eq!(map.creature(shard).map(|c| c.health), Some(30));
    }

    /// The quarter the zap makes the shard deal itself is its killing blow when it is the last
    /// quarter, and the shard dying by its own hand still runs its death: the death bolt reaches
    /// the relay. upstream: the `SPELL_ZAP_CRYSTAL_CORPSE` arm's `DealDamage` → `Unit::Kill` →
    /// `NecroticShard::JustDied`, synchronous.
    #[tokio::test]
    async fn the_last_quarter_the_crystal_deals_itself_sends_its_death_bolt() {
        // Arrange
        let mut death_bolt = timer_marker();
        death_bolt.id = SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH;
        // `TARGET_UNIT`, the unit the bolt is cast at, as in the 1.12 data.
        death_bolt.implicit_target_a = [25, 0, 0];
        let mut map = ScriptHarness::new().with_spells_and_script_targets(
            [bolt(SPELL_ZAP_CRYSTAL_CORPSE), death_bolt],
            [(SPELL_ZAP_CRYSTAL_CORPSE, 1, NPC_DAMAGED_NECROTIC_SHARD)],
        );
        let shard = damaged_shard_at(&mut map, 10.0, 10);
        let relay = map.spawn_creature(NPC_NECROPOLIS_RELAY, |c| c.position.x = 50.0);
        let player = map.spawn_player();
        let shadow = map.spawn_summoned(
            NPC_SHADOW_OF_DOOM,
            player,
            Box::<ScourgeMinionAi>::default(),
        );

        // Act
        map.kill(shadow, player);

        // Assert
        assert_eq!(
            map.aura_casters(relay, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH),
            vec![shard],
            "the crystal's JustDied sent its death bolt"
        );
        assert!(
            map.despawn_queued(shard) || map.creature(shard).is_none(),
            "and the broken crystal goes once it lands"
        );
    }

    /// `SPELL_ZAP_NECROPOLIS` (28386) as in the 1.12 data: `SPELL_EFFECT_SCHOOL_DAMAGE` for 40
    /// physical (39 + 1d1) on the caster.
    fn zap_necropolis() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_ZAP_NECROPOLIS;
        spell.effect = [2, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell.base_points = [39, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.die_sides = [1, 0, 0];
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// `SPELL_DESPAWNER_OTHER` (28349) as in the 1.12 data: `SPELL_EFFECT_DUMMY` at the unit it is
    /// cast at (`TARGET_UNIT`), castable while dead (`SPELL_ATTR_ALLOW_CAST_WHILE_DEAD`).
    fn despawner_other() -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = SPELL_DESPAWNER_OTHER;
        spell.effect = [3, 0, 0];
        spell.implicit_target_a = [25, 0, 0];
        spell.attributes = 0x0080_0000;
        spell.attributes_ex3 |= SPELL_ATTR_EX3_NO_AVOIDANCE;
        spell
    }

    /// A Necropolis Health at the origin with `health` to spare, so only what the test is about
    /// can fell it.
    fn necropolis_health(map: &mut ScriptHarness, health: u32) -> ObjectGuid {
        map.spawn_scripted(
            NPC_NECROPOLIS_HEALTH,
            Box::<NecropolisHealthAi>::default(),
            |c| {
                c.max_health = health;
                c.health = health;
            },
        )
    }

    /// Each death communique reaching the Necropolis Health makes it zap itself: the zap's 40
    /// damage is dealt by its own hand. upstream: `NecropolisHealthAI::SpellHit` —
    /// `SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH` → `CastSpell(m_creature, SPELL_ZAP_NECROPOLIS,
    /// TRIGGERED_OLD_TRIGGERED)`.
    #[tokio::test]
    async fn a_death_communique_makes_the_health_zap_itself() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([zap_necropolis()]);
        let health = necropolis_health(&mut map, 1_000);
        let shard = map.spawn_creature(NPC_DAMAGED_NECROTIC_SHARD, |c| c.position.x = 50.0);

        // Act
        for _ in 0..2 {
            map.dispatch(health, |script, ctx| {
                script.spell_hit(ctx, shard, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH);
            });
        }

        // Assert
        assert_eq!(
            map.creature(health).map(|c| c.health),
            Some(920),
            "two zaps of 40, and it still stands"
        );
    }

    /// However much health it has left, the third zap is the health's death: it kills itself.
    /// With no necropolis over it to take down, its body stays where it fell. upstream:
    /// `NecropolisHealthAI::SpellHit` — `SPELL_ZAP_NECROPOLIS` → `if (++m_zapped >= 3)
    /// m_creature->Suicide()`.
    #[tokio::test]
    async fn the_third_zap_is_the_healths_death_whatever_its_health() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([zap_necropolis(), despawner_other()]);
        let health = necropolis_health(&mut map, 1_000);
        let shard = map.spawn_creature(NPC_DAMAGED_NECROTIC_SHARD, |c| c.position.x = 50.0);

        // Act
        for _ in 0..3 {
            map.dispatch(health, |script, ctx| {
                script.spell_hit(ctx, shard, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH);
            });
        }

        // Assert
        assert_eq!(map.creature(health).map(|c| c.health), Some(0));
    }

    /// The third zap is the health's death whatever its health says, and its death takes the
    /// necropolis down: from beyond the grave it casts the despawner at the necropolis standing
    /// over it, whose landing despawns that necropolis, the necropolis model within five yards of
    /// it, and the health itself. A model further out is not its necropolis's and stays.
    /// upstream: `NecropolisHealthAI::SpellHit` (`++m_zapped >= 3` → `Suicide()`), `JustDied`
    /// (`CastSpell(necropolis, SPELL_DESPAWNER_OTHER, …)`) and `SpellHitTarget` (`DespawnNecropolis`
    /// + both `ForcedDespawn()`s).
    #[tokio::test]
    async fn the_third_zap_fells_the_health_and_its_death_takes_the_necropolis_down() {
        // Arrange
        let mut map = ScriptHarness::new().with_spells([zap_necropolis(), despawner_other()]);
        let health = necropolis_health(&mut map, 1_000);
        let necropolis = map.spawn_creature(NPC_NECROPOLIS, |c| c.position.x = 3.0);
        let model = map.spawn_gameobject(GO_NECROPOLIS_TINY, |go| go.position.x = 3.0 + 4.0);
        let other_model =
            map.spawn_gameobject(GO_NECROPOLIS_TINY, |go| go.position.x = -NECROPOLIS_RANGE);
        let shard = map.spawn_creature(NPC_DAMAGED_NECROTIC_SHARD, |c| c.position.x = 50.0);
        let communique = |map: &mut ScriptHarness| {
            map.dispatch(health, |script, ctx| {
                script.spell_hit(ctx, shard, SPELL_COMMUNIQUE_CAMP_TO_RELAY_DEATH);
            });
        };

        // Act / Assert
        communique(&mut map);
        communique(&mut map);
        assert!(map.gameobject_spawned(model), "two shards down, it stands");
        communique(&mut map);
        assert!(
            map.creature(health).is_none_or(|c| c.health == 0),
            "the third zap is its death"
        );
        assert!(
            map.despawn_queued(necropolis) || map.creature(necropolis).is_none(),
            "the necropolis goes"
        );
        assert!(!map.gameobject_spawned(model), "its model goes");
        assert!(
            map.gameobject_spawned(other_model),
            "a model eight yards from the necropolis stays"
        );
        assert!(
            map.despawn_queued(health) || map.creature(health).is_none(),
            "and the health goes"
        );
    }

    /// A whole Necropolis Health raises its fallen and despawned proxies within 200 yards five
    /// seconds after it appears; one further out is not its own and stays down. upstream:
    /// `NecropolisHealthAI`'s custom action 0 (`AddCustomAction(0, 5000u, …)`) —
    /// `GetCreatureListWithEntryInGrid(proxies, m_creature, NPC_NECROPOLIS_PROXY, 200.f)` → `if
    /// (proxy->IsDespawned() || !proxy->IsAlive()) { SetRespawnTime(0); Respawn(); }`.
    #[tokio::test]
    async fn a_whole_health_raises_its_fallen_proxies_after_five_seconds() {
        // Arrange
        let mut map = ScriptHarness::new();
        let health = necropolis_health(&mut map, 1_000);
        // Each on an hour's respawn clock, so only the health can bring one back within the test.
        let proxy_at = |map: &mut ScriptHarness, x: f32| {
            map.spawn_creature(NPC_NECROPOLIS_PROXY, |c| {
                c.position.x = x;
                c.max_health = 100;
                c.health = 100;
                c.respawn_secs = 3_600;
            })
        };
        let fallen = proxy_at(&mut map, 150.0);
        let gone = proxy_at(&mut map, -150.0);
        let far = proxy_at(&mut map, 250.0);
        map.kill(fallen, health);
        map.kill(far, health);
        map.ctx(health).despawn_creature_after(gone, 0);
        map.run_respawns();
        let alive =
            |map: &mut ScriptHarness, proxy| map.creature(proxy).is_some_and(|c| c.health > 0);
        assert!(!alive(&mut map, gone), "the proxy has winked out");

        // Act / Assert
        map.update(health, HEALTH_SUSTAIN_FIRST_MS - 1);
        map.run_respawns();
        assert!(!alive(&mut map, fallen), "not before five seconds");
        map.update(health, 1);
        map.run_respawns();
        assert!(alive(&mut map, fallen), "a fallen proxy stands again");
        assert!(alive(&mut map, gone), "a despawned proxy comes back");
        assert!(
            !alive(&mut map, far),
            "a proxy 250 yards out is not its own"
        );
    }

    /// A whole Necropolis Health raises, on its first beat, every summoning circle within 350
    /// yards of it in its zone that is down, and the necropolis model within 20 yards; circles and
    /// models further out stay down. upstream: custom action 0 — the `GO_SUMMON_CIRCLE` storage
    /// read (`sqrtf(GetDistance(…)) <= 350.f`, same zone) into `ownedCircles`, the `m_firstSpawn`
    /// raise, and `GetClosestGameObjectWithEntry(m_creature, GO_NECROPOLIS_*, 20.f)` → `if
    /// (!IsSpawned()) { SetRespawnTime(0); Respawn(); }`.
    #[tokio::test]
    async fn a_whole_health_raises_its_circles_and_its_necropolis_model() {
        // Arrange
        let mut map = ScriptHarness::new();
        let health = necropolis_health(&mut map, 1_000);
        let circle = map.spawn_dormant_gameobject(GO_SUMMON_CIRCLE, 0, |go| go.position.x = 300.0);
        let far_circle =
            map.spawn_dormant_gameobject(GO_SUMMON_CIRCLE, 0, |go| go.position.x = -400.0);
        let model = map.spawn_dormant_gameobject(GO_NECROPOLIS_TINY, 0, |go| go.position.x = 15.0);
        let far_model =
            map.spawn_dormant_gameobject(GO_NECROPOLIS_TINY, 0, |go| go.position.x = -25.0);
        for x in [300.0, -400.0, 0.0] {
            map.load_grid_at(x, 0.0);
        }

        // Act
        map.update(health, HEALTH_SUSTAIN_FIRST_MS);

        // Assert
        assert!(map.gameobject_spawned(circle), "its circle 300 yards out");
        assert!(!map.gameobject_spawned(far_circle), "not one 400 yards out");
        assert!(map.gameobject_spawned(model), "its model 15 yards out");
        assert!(!map.gameobject_spawned(far_model), "not one 25 yards out");
    }

    /// Once its circles have first come up, a whole health raises a consumed circle again, on its
    /// minute beat, only while a living Necrotic Shard stands on it. upstream: custom action 0 —
    /// `if (m_firstSpawn || shard && shard->IsAlive())` over `GetClosestCreatureWithEntry(t_circle,
    /// NPC_NECROTIC_SHARD, 1.f)`, then `m_firstSpawn = false`, and `ResetTimer(0, 60 *
    /// IN_MILLISECONDS)`.
    #[tokio::test]
    async fn after_its_first_raise_a_circle_comes_back_only_over_a_living_shard() {
        // Arrange
        let mut map = ScriptHarness::new();
        let health = necropolis_health(&mut map, 1_000);
        // Standing an hour once raised, so the respawn passes below cannot take it down again.
        let circle =
            map.spawn_dormant_gameobject(GO_SUMMON_CIRCLE, 3_600, |go| go.position.x = 100.0);
        map.load_grid_at(100.0, 0.0);
        map.update(health, HEALTH_SUSTAIN_FIRST_MS);
        assert!(
            map.gameobject_spawned(circle),
            "the first raise needs no shard"
        );
        // The camp is cleared, as a fallen shard's `DespawnEventDoodads` does.
        map.ctx(health)
            .despawn_gameobjects_near_for(GO_SUMMON_CIRCLE, 200.0, u32::MAX);
        assert!(!map.gameobject_spawned(circle));

        // Act / Assert
        map.update(health, HEALTH_SUSTAIN_REPEAT_MS);
        map.run_respawns();
        assert!(
            !map.gameobject_spawned(circle),
            "no shard on it: it stays down"
        );
        map.spawn_creature(NPC_NECROTIC_SHARD, |c| c.position.x = 100.5);
        map.update(health, HEALTH_SUSTAIN_REPEAT_MS - 1);
        map.run_respawns();
        assert!(
            !map.gameobject_spawned(circle),
            "not before the minute is out"
        );
        map.update(health, 1);
        map.run_respawns();
        assert!(
            map.gameobject_spawned(circle),
            "a living shard on it brings it back"
        );
    }

    /// A hurt health sustains nothing, and its sustain loop ends there: healed later, it still
    /// raises nothing. upstream: custom action 0 runs its body (and its `ResetTimer(0, 60s)`) only
    /// `if (m_creature->GetHealthPercent() > 99.f)`; a fired timer not reset stays disabled
    /// (`Timer::UpdateTimer` → `disabled = true`).
    #[tokio::test]
    async fn a_hurt_health_sustains_nothing_and_its_loop_ends() {
        // Arrange
        let mut map = ScriptHarness::new();
        let health = necropolis_health(&mut map, 1_000);
        if let Some(c) = map.creature_mut(health) {
            c.health = 980;
        }
        let model = map.spawn_dormant_gameobject(GO_NECROPOLIS_TINY, 0, |go| go.position.x = 5.0);
        map.load_grid_at(0.0, 0.0);

        // Act / Assert
        map.update(health, HEALTH_SUSTAIN_FIRST_MS);
        assert!(!map.gameobject_spawned(model), "98% is not whole");
        if let Some(c) = map.creature_mut(health) {
            c.health = 1_000;
        }
        map.update(health, HEALTH_SUSTAIN_REPEAT_MS);
        assert!(!map.gameobject_spawned(model), "the loop has ended");
    }

    /// A Necropolis Health sunk more than ten yards below its spawn point is put back there; one
    /// sunk less stays. upstream: `NecropolisHealthAI::UpdateAI` — `if (IsAlive() &&
    /// GetPositionZ() < GetRespawnPosition().z - 10) NearTeleportTo(respawn)`.
    #[tokio::test]
    async fn a_sunken_health_is_put_back() {
        for (sunk_to, expected) in [(89.0, 100.0), (91.0, 91.0)] {
            // Arrange
            let mut map = ScriptHarness::new();
            let health = necropolis_health(&mut map, 1_000);
            if let Some(c) = map.creature_mut(health) {
                c.position.z = sunk_to;
            }
            let spawn = Position {
                z: 100.0,
                ..map.creature(health).expect("spawned").position
            };
            map.set_spawn_origin(health, spawn);

            // Act
            map.update(health, 100);

            // Assert
            let z = map.creature(health).map(|c| c.position.z);
            assert_eq!(z, Some(expected), "sunk to {sunk_to}");
        }
    }

    /// A relay sunk more than five yards, or a proxy more than ten, is put back at its spawn
    /// point; a proxy sunk less than ten stays. upstream: `NecropolisRelayAI::UpdateAI` (`- 5`)
    /// and `NecropolisProxyAI::UpdateAI` (`- 10`).
    #[tokio::test]
    async fn a_sunken_relay_or_proxy_is_put_back() {
        for (entry, sunk_to, expected) in [
            (NPC_NECROPOLIS_RELAY, 94.0, 100.0),
            (NPC_NECROPOLIS_PROXY, 94.0, 94.0),
            (NPC_NECROPOLIS_PROXY, 89.0, 100.0),
        ] {
            // Arrange
            let mut map = ScriptHarness::new();
            let script: Box<dyn CreatureScript> = if entry == NPC_NECROPOLIS_RELAY {
                Box::new(NecropolisRelayAi)
            } else {
                Box::new(NecropolisProxyAi)
            };
            let link = map.spawn_scripted(entry, script, |c| c.position.z = sunk_to);
            let spawn = Position {
                z: 100.0,
                ..map.creature(link).expect("spawned").position
            };
            map.set_spawn_origin(link, spawn);

            // Act
            map.update(link, 100);

            // Assert
            let z = map.creature(link).map(|c| c.position.z);
            assert_eq!(z, Some(expected), "entry {entry} sunk to {sunk_to}");
        }
    }

    /// A necropolis gameobject is an active object. upstream: `GoNecropolis` constructor —
    /// `m_go->SetActiveObjectState(true)`.
    #[tokio::test]
    async fn a_necropolis_gameobject_is_an_active_object() {
        // Arrange
        let mut map =
            ScriptHarness::new().with_gameobject_script(GO_NECROPOLIS_TINY, Box::new(GoNecropolis));
        let object = map.spawn_gameobject(GO_NECROPOLIS_TINY, |_| {});

        // Act
        map.spawn_gameobject_ai(object);

        // Assert
        assert!(map.is_active_object(object));
    }
}
