//! Special NPCs ported from `VMaNGOS`' `scripts/world/npcs_special.cpp` whose `CMaNGOS` counterparts
//! are missing or inert on a vanilla realm: the Un'Goro sickly critters, the Love-is-in-the-Air gift
//! goblin, the Dark Iron Ale oozeling, the Talisman-of-Binding guardian, and the basic / master
//! Engineering target dummies.
//!
//! upstream: vmangos `src/scripts/world/npcs_special.cpp` (cmangos inert/missing).

use rand::Rng as _;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::ScriptCtx;

/// `UNIT_FLAG_DISABLE_MOVE` — the root bit (matching the Stoned aura port). upstream:
/// `addUnitState(UNIT_STAT_ROOT)` expressed as the move-disable flag.
const UNIT_FLAG_DISABLE_MOVE: u32 = 0x0000_0004;
/// `REACT_PASSIVE`. upstream: `SharedDefines.h`.
const REACT_PASSIVE: u8 = 0;
/// `Suicide` — the self-kill the dummy casts to leave a corpse on expiry, matching the existing
/// Advanced dummy port. upstream: the vmangos `DoKillUnit(self)`, expressed here as the Suicide
/// spell so the corpse + loot path is identical to the Advanced variant already ported.
const SPELL_SUICIDE: u32 = 7;

// ───────────────────────────── npc_sickly_critter ─────────────────────────────

/// The cure cast (whose group quest-credit the engine awards on the cast itself) and the sick aura
/// it removes. upstream: `SPELL_APPLY_SALVE = 19512` / `SPELL_SICKY_CRITTER_AURA = 19502`.
const SPELL_APPLY_SALVE: u32 = 19_512;
const SPELL_SICKLY_CRITTER_AURA: u32 = 19_502;
/// The Alliance cured deer (entry + forced model). upstream: `NPC_CURED_DEER = 12299` /
/// `MODEL_CURED_DEER = 347`.
const NPC_CURED_DEER: u32 = 12_299;
const MODEL_CURED_DEER: u32 = 347;
/// The Horde cured gazelle (entry + forced model). upstream: `NPC_CURED_GAZELLE = 12297` /
/// `MODEL_CURED_GAZELLE = 1547`.
const NPC_CURED_GAZELLE: u32 = 12_297;
const MODEL_CURED_GAZELLE: u32 = 1547;
/// `ALLIANCE` team id (the `player_team` 0/1 convention). upstream: `Team::ALLIANCE`.
const TEAM_ALLIANCE: u8 = 0;
/// How long after the salve lands the critter morphs to its cured form. upstream: `m_uiTimer = 1500`.
const SICKLY_MORPH_MS: u32 = 1500;
/// How long the cured critter lingers before despawning. upstream: `ForcedDespawn(10 * IN_MILLISECONDS)`.
const SICKLY_DESPAWN_MS: u32 = 10_000;

/// Sickly Deer / Gazelle (12298 / 12296): the Un'Goro "Curing the Sick" critters. When struck with
/// Apply Salve they flee, and 1.5 s later morph into the cured deer (Alliance curer) or gazelle
/// (Horde curer), shed the sickness aura, and despawn after 10 s. The quest credit itself is awarded
/// by the engine on the Apply-Salve cast (`RewardPlayerAndGroupAtCast`), so this AI only drives the
/// flee-then-cure transformation.
///
/// upstream: vmangos `npc_sickly_critterAI` (cmangos inert/missing).
#[derive(Default)]
pub struct SicklyCritterAi {
    /// Counts down to the morph once struck (0 = not yet salved). upstream: `m_uiTimer` gated by
    /// `m_bModify`.
    morph_timer: u32,
    /// Whether the salve has already landed (the cure is single-shot). upstream: `m_bIsHit`.
    cured: bool,
    /// The curer's team, choosing deer vs gazelle. upstream: `team`.
    curer_team: u8,
}

impl CreatureScript for SicklyCritterAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: only the first Apply Salve from a player begins the cure.
        if spell != SPELL_APPLY_SALVE || self.cured || !caster.is_player() {
            return;
        }
        self.cured = true;
        self.curer_team = ctx.player_team(caster);
        self.morph_timer = SICKLY_MORPH_MS;
        // upstream: MoveFleeing(player) then ForcedDespawn(10s).
        ctx.flee();
        ctx.despawn_after(SICKLY_DESPAWN_MS);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.morph_timer == 0 {
            return;
        }
        if self.morph_timer <= diff {
            self.morph_timer = 0;
            // upstream: Alliance → cured deer, Horde → cured gazelle, each with its forced model.
            let (entry, model) = if self.curer_team == TEAM_ALLIANCE {
                (NPC_CURED_DEER, MODEL_CURED_DEER)
            } else {
                (NPC_CURED_GAZELLE, MODEL_CURED_GAZELLE)
            };
            ctx.morph(entry);
            ctx.set_display_id(ctx.me(), model);
            // upstream: RemoveAurasDueToSpell(SPELL_SICKY_CRITTER_AURA).
            let me = ctx.me();
            ctx.remove_unit_aura(me, SPELL_SICKLY_CRITTER_AURA);
        } else {
            self.morph_timer -= diff;
        }
    }
}

// ───────────────────────────── npc_kwee_peddlefeet ─────────────────────────────

/// `/kiss` text-emote id. upstream: `TEXTEMOTE_KISS = 58`.
const TEXTEMOTE_KISS: u32 = 58;
/// The buff Kwee plants on a player who kisses him. upstream: `SPELL_SMITTEN = 27572`.
const SPELL_SMITTEN: u32 = 27_572;
/// Love is in the Air, the holiday gate. While it runs Kwee is the questgiver and the tally
/// accrues; outside it he is a winner-event summon showing the victory gossip. upstream:
/// `EVENT_LOVE_IS_IN_THE_AIR` (game event 8).
const EVENT_LOVE_IS_IN_THE_AIR: u16 = 8;

/// The two Gift-Giving turn-ins (Horde / Alliance). upstream: `QUEST_GIFT_H` / `QUEST_GIFT_A`.
const QUEST_GIFT_H: u32 = 8981;
const QUEST_GIFT_A: u32 = 8993;

/// The six per-city saved-variable keys, contiguous so a winner scan can walk them. The first
/// three are the Horde cities, the last three the Alliance cities — the faction split is the
/// midpoint. upstream: `VAR_KWEE_THRALL=2200 .. VAR_KWEE_TYRANDE=2205`.
const VAR_KWEE_CITY_FIRST: i64 = 2200;
/// The first Alliance city key (Bolvar/Stormwind); city keys below it are Horde. upstream:
/// `VAR_KWEE_BOLVAR = 2203`.
const VAR_KWEE_BOLVAR: i64 = 2203;
/// The two per-faction running totals. upstream: `VAR_KWEE_ALLIANCE=2206`, `VAR_KWEE_HORDE=2207`.
const VAR_KWEE_ALLIANCE: i64 = 2206;
const VAR_KWEE_HORDE: i64 = 2207;

/// The six capital-city zone ids, indexed to line up with the city saved-variable keys
/// (`CityZones[i - VAR_KWEE_THRALL]`). upstream: `CityZones[6]`.
const KWEE_CITY_ZONES: [u32; 6] = [
    1637, // Orgrimmar  (VAR_KWEE_THRALL)
    1638, // Thunder Bluff (VAR_KWEE_CAIRNE)
    1497, // Undercity  (VAR_KWEE_SYLVANAS)
    1519, // Stormwind  (VAR_KWEE_BOLVAR)
    1537, // Ironforge  (VAR_KWEE_MAGNI)
    1657, // Darnassus  (VAR_KWEE_TYRANDE)
];

/// `npc_text` page Kwee shows when the contest is over. upstream: `TEXT_ID_VICTORY_A=8315`,
/// `TEXT_ID_VICTORY_H=8316`, `TEXT_ID_TIE=8320`.
const TEXT_ID_VICTORY_A: u32 = 8315;
const TEXT_ID_VICTORY_H: u32 = 8316;
const TEXT_ID_TIE: u32 = 8320;

/// Which faction (if either) leads the Gift-Giving contest, derived from the two faction totals.
/// `None` is a tie (including the all-zero pre-contest state). upstream: the `winningFaction`
/// computed in `npc_kwee_peddlefeetAI::SetVariables`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KweeWinner {
    Horde,
    Alliance,
}

/// The faction leading the contest given the Horde / Alliance running totals. upstream:
/// `SetVariables`' `horde > alliance` / `alliance > horde` split.
fn kwee_winning_faction(horde: i64, alliance: i64) -> Option<KweeWinner> {
    match horde.cmp(&alliance) {
        std::cmp::Ordering::Greater => Some(KweeWinner::Horde),
        std::cmp::Ordering::Less => Some(KweeWinner::Alliance),
        std::cmp::Ordering::Equal => None,
    }
}

/// The `npc_text` victory page for a contest outcome. upstream: the `textId` ternary in
/// `GossipHello_npc_kwee_peddlefeet`.
fn kwee_victory_text(winner: Option<KweeWinner>) -> u32 {
    match winner {
        Some(KweeWinner::Horde) => TEXT_ID_VICTORY_H,
        Some(KweeWinner::Alliance) => TEXT_ID_VICTORY_A,
        None => TEXT_ID_TIE,
    }
}

/// Maps Kwee's current zone to the `(city_var, faction_var)` saved-variable keys his Gift-Giving
/// turn-in should credit, or `None` if he is not standing in one of the six capitals. upstream:
/// the `CityZones` scan in `QuestRewarded_npc_kwee_peddlefeet`.
fn kwee_vars_for_zone(zone: u32) -> Option<(i64, i64)> {
    let index = KWEE_CITY_ZONES.iter().position(|&z| z == zone)?;
    // `index` is 0..6 (a fixed six-element array), so the conversion is always exact.
    let city_var = VAR_KWEE_CITY_FIRST + i64::try_from(index).unwrap_or(0);
    let faction_var = if city_var < VAR_KWEE_BOLVAR {
        VAR_KWEE_HORDE
    } else {
        VAR_KWEE_ALLIANCE
    };
    Some((city_var, faction_var))
}

/// Kwee Q. Peddlefeet (16075): the Love-is-in-the-Air gift goblin. When a player `/kiss`es him he
/// casts Smitten (27572) on them. Each Gift-Giving turn-in (8981/8993) tallies the player's city
/// and faction into the server-global saved-variable store, and once the holiday ends Kwee shows the
/// victory gossip naming the winning faction.
///
/// upstream: vmangos `npc_kwee_peddlefeetAI` + `QuestRewarded_/GossipHello_npc_kwee_peddlefeet`
/// (cmangos inert/missing).
///
/// Not ported — a genuine data block: the per-city *winner contest game events*
/// (`EVENT_LOVE_IS_IN_THE_AIR_CONTEST_WINNER_*`, ids 110–115) the upstream `OnRemoveFromWorld`
/// enables for the winning capital do not exist in this realm's `game_event` table (only event 8,
/// Love is in the Air, is present), so there is nothing to enable. The tally and the winner
/// determination that *drives* those events are ported in full.
pub struct KweePeddlefeetAi;

impl CreatureScript for KweePeddlefeetAi {
    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        // upstream: `if (uiEmote == TEXTEMOTE_KISS) CastSpell(player, SPELL_SMITTEN)`.
        if emote == TEXTEMOTE_KISS {
            ctx.creature_cast(ctx.me(), player, SPELL_SMITTEN);
        }
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // upstream: QuestRewarded_npc_kwee_peddlefeet — only the two Gift-Giving turn-ins tally.
        if quest != QUEST_GIFT_H && quest != QUEST_GIFT_A {
            return;
        }
        let Some((city_var, faction_var)) = kwee_vars_for_zone(ctx.zone()) else {
            return;
        };
        // upstream: `count += pQuest->ReqItemCount[0]` for both the city and the faction tally.
        let gifts = i64::from(ctx.quest_req_item_count(quest));
        let city_key = city_var.to_string();
        let faction_key = faction_var.to_string();
        let city_total = ctx.saved_var(&city_key).unwrap_or(0) + gifts;
        ctx.set_saved_var(&city_key, city_total);
        let faction_total = ctx.saved_var(&faction_key).unwrap_or(0) + gifts;
        ctx.set_saved_var(&faction_key, faction_total);
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // While the holiday runs Kwee is the ordinary questgiver — run the default menu.
        // upstream: `GossipHello` returns false (no scripted menu) when the event is active.
        if ctx.is_game_event_active(EVENT_LOVE_IS_IN_THE_AIR) {
            return false;
        }
        // The contest is over: announce the winning faction. upstream: the `winningFaction`
        // → `textId` victory gossip.
        let horde = ctx.saved_var(&VAR_KWEE_HORDE.to_string()).unwrap_or(0);
        let alliance = ctx.saved_var(&VAR_KWEE_ALLIANCE.to_string()).unwrap_or(0);
        let text_id = kwee_victory_text(kwee_winning_faction(horde, alliance));
        ctx.send_gossip_menu(player, text_id, &[]);
        true
    }
}

// ───────────────────────────── npc_oozeling_jubjub ─────────────────────────────

/// The Dark Iron Ale cast that sends the oozeling to its mug and the trap GO it drains. upstream:
/// `SPELL_DARK_IRON_MUG = 14813` / `OBJECT_DARK_IRON_MUG = 165578`.
const SPELL_DARK_IRON_MUG: u32 = 14_813;
const GO_DARK_IRON_MUG: u32 = 165_578;
/// How long after reaching the mug the oozeling stays rooted, guzzling, before draining it. upstream:
/// `m_uiReturnTimer = 3000` (the point-1 arrival) — the 10 s catch window is the cast-to-walk delay.
const OOZELING_GUZZLE_MS: u32 = 3000;
/// The arrival point id the walk-to-mug movement reports. upstream: `MovementInform(POINT_MOTION_TYPE, 1)`.
const OOZELING_MUG_POINT: u32 = 1;
/// How close the mug GO must be to walk to it / drain it. upstream: `FindNearestGameObject(.., 1.0f)`
/// for the drain; the walk seeks the same mug within interaction distance.
const OOZELING_MUG_RANGE: f32 = 5.0;
/// The cosmetic "%s guzzles down the ale!" text-emote the oozeling plays on reaching the mug. The
/// `broadcast_text` row is stored as chat type *say*, so it is forced to the emote chat type to
/// render as `%s guzzles down the ale!` rather than the literal `%s`. upstream: `EMOTE_GUZZLE_ALE`.
const EMOTE_GUZZLE_ALE: u32 = 10_167;

/// Oozeling / Disgusting Oozeling (8257 / 15429): the Dark Iron Ale pet trick. On Dark Iron Ale
/// (14813) the oozeling walks to the nearby ale-mug trap GO; on arrival it plays the guzzle emote
/// and roots, and 3 s later un-roots and drains (despawns) the mug.
///
/// upstream: vmangos `npc_oozeling_jubjubAI` (cmangos inert/missing).
#[derive(Default)]
pub struct OozelingJubjubAi {
    /// Counts down from arrival to draining the mug (0 = idle). upstream: `m_uiReturnTimer`.
    drain_timer: u32,
}

impl CreatureScript for OozelingJubjubAi {
    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: Dark Iron Ale → walk to the mug GO (the 10 s window before arrival).
        if spell != SPELL_DARK_IRON_MUG {
            return;
        }
        let Some(mug) = ctx.nearest_gameobject_guid(GO_DARK_IRON_MUG, OOZELING_MUG_RANGE) else {
            return;
        };
        let Some((x, y, z, _)) = ctx.unit_position(mug) else {
            return;
        };
        ctx.move_to_point(x, y, z, OOZELING_MUG_POINT);
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, _move_type: u32, point_id: u32) {
        // upstream: on reaching point 1, guzzle: play the emote, root, arm the 3 s drain.
        if point_id != OOZELING_MUG_POINT {
            return;
        }
        ctx.text_emote(EMOTE_GUZZLE_ALE);
        ctx.set_unit_flag(UNIT_FLAG_DISABLE_MOVE, true);
        self.drain_timer = OOZELING_GUZZLE_MS;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.drain_timer == 0 {
            return;
        }
        if self.drain_timer <= diff {
            self.drain_timer = 0;
            // upstream: un-root, then deactivate + remove the mug GO.
            ctx.set_unit_flag(UNIT_FLAG_DISABLE_MOVE, false);
            ctx.despawn_nearest_gameobject(GO_DARK_IRON_MUG, OOZELING_MUG_RANGE);
        } else {
            self.drain_timer -= diff;
        }
    }
}

// ───────────────────────────── npc_shahram ─────────────────────────────

/// Shahram's six spells: three debuffs (cast first) and three buffs (cast second). upstream: the
/// `npc_shahramAI` enum.
const SPELL_CURSE_OF_SHAHRAM: u32 = 16_597;
const SPELL_FLAMES_OF_SHAHRAM: u32 = 16_596;
const SPELL_MIGHT_OF_SHAHRAM: u32 = 16_600;
const SPELL_BLESSING_OF_SHAHRAM: u32 = 16_599;
const SPELL_FIST_OF_SHAHRAM: u32 = 16_601;
const SPELL_WILL_OF_SHAHRAM: u32 = 16_598;
/// The three debuffs, rolled `urand(0,2)` (curse/flames/might). upstream: the first switch.
const SHAHRAM_DEBUFFS: [u32; 3] = [
    SPELL_CURSE_OF_SHAHRAM,
    SPELL_FLAMES_OF_SHAHRAM,
    SPELL_MIGHT_OF_SHAHRAM,
];
/// The three buffs, rolled `urand(0,3)` collapsing to blessing/fist/will (will twice). upstream:
/// the second switch (`case 0` blessing, `case 1` fist, default will).
const SHAHRAM_BUFFS: [u32; 4] = [
    SPELL_BLESSING_OF_SHAHRAM,
    SPELL_FIST_OF_SHAHRAM,
    SPELL_WILL_OF_SHAHRAM,
    SPELL_WILL_OF_SHAHRAM,
];
/// The hard 10 s lifetime. upstream: `despawnTimer = 10000`.
const SHAHRAM_LIFETIME_MS: u32 = 10_000;
/// The in-combat 5 s casting window. upstream: `combatDespawnTimer = 5000`.
const SHAHRAM_COMBAT_MS: u32 = 5000;
/// How close a victim must be for the debuff to land. upstream: `IsInRange(victim, 0, 10.0f)`.
const SHAHRAM_DEBUFF_RANGE: f32 = 10.0;

/// Shahram (10718): the Talisman of Binding Shard guardian. A short-lived guardian that, while in its
/// 5 s combat window, casts one random debuff on its victim (in range) then one random buff on
/// itself, and despawns at 5 s in combat or 10 s overall.
///
/// upstream: vmangos `npc_shahramAI` (cmangos inert/missing). The pet stat-init (`InitStatsForLevel(63)`)
/// is creature-template data here, not script behaviour; the despawn (`Unsummon`) is a plain despawn.
#[derive(Default)]
pub struct ShahramAi {
    /// Counts down the overall lifetime. upstream: `despawnTimer`.
    lifetime: ShahramLifetime,
    /// Counts down the in-combat casting window. upstream: `combatDespawnTimer`.
    combat_window: ShahramLifetime,
    /// Whether the one debuff has been cast. upstream: `hasCastDebuff`.
    cast_debuff: bool,
    /// Whether the one buff has been cast. upstream: `hasCastBuff`.
    cast_buff: bool,
}

/// A countdown that starts unset and is seeded on the first `reset`, mirroring the C++ constructor's
/// timer init (the engine calls `reset` on spawn).
#[derive(Default)]
struct ShahramLifetime(Option<u32>);

impl CreatureScript for ShahramAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.lifetime = ShahramLifetime(Some(SHAHRAM_LIFETIME_MS));
        self.combat_window = ShahramLifetime(Some(SHAHRAM_COMBAT_MS));
        self.cast_debuff = false;
        self.cast_buff = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: the 10 s hard despawn (UpdateAI) runs regardless of combat.
        if let Some(remaining) = self.lifetime.0 {
            if remaining <= diff {
                ctx.despawn();
                return;
            }
            self.lifetime.0 = Some(remaining - diff);
        }
        // upstream: UpdatePetAI — within the 5 s combat window, cast the debuff then the buff.
        let Some(window) = self.combat_window.0 else {
            return;
        };
        if window <= diff {
            // upstream: window elapsed → DespawnShahram.
            ctx.despawn();
            return;
        }
        self.cast_shahram_spell(ctx);
        self.combat_window.0 = Some(window - diff);
    }
}

impl ShahramAi {
    /// upstream: the debuff-then-buff selection in `UpdatePetAI` (debuff requires a victim in 10 yd).
    fn cast_shahram_spell(&mut self, ctx: &mut ScriptCtx<'_>) {
        if !self.cast_debuff {
            // upstream: a random debuff, but only if there is a victim within 10 yd.
            let Some(victim) = ctx.victim() else {
                return;
            };
            // upstream: `IsInRange(victim, 0, 10.0f)` — the victim must be within 10 yd of Shahram
            // (`me`); `within_dist` measures from `me`.
            if !ctx.within_dist(victim, SHAHRAM_DEBUFF_RANGE) {
                return;
            }
            let pick = rand::rng().random_range(0..SHAHRAM_DEBUFFS.len());
            if let Some(&spell) = SHAHRAM_DEBUFFS.get(pick) {
                // upstream: `DoCastSpellIfCan(m_creature, shahramSpell, CF_TRIGGERED)` — the debuff
                // too is aimed at Shahram himself (its effects strike the area around him).
                ctx.cast_triggered_at_self(spell);
                self.cast_debuff = true;
            }
        } else if !self.cast_buff {
            // upstream: a random self-buff (will twice as likely).
            let pick = rand::rng().random_range(0..SHAHRAM_BUFFS.len());
            if let Some(&spell) = SHAHRAM_BUFFS.get(pick) {
                // upstream: `DoCastSpellIfCan(m_creature, shahramSpell, CF_TRIGGERED)`.
                ctx.cast_triggered_at_self(spell);
                self.cast_buff = true;
            }
        }
    }
}

// ───────────────────────────── npc_target_dummy (basic / master) ─────────────────────────────

/// Basic / Master Engineering target dummies (entries 2673 / 12426) — the non-Advanced variants
/// (Advanced 2674 is [`super::npcs_special::AdvancedTargetDummyAi`]). Each puffs into existence under
/// its spawn effect, adds its permanent passive, sits passive for 15 s, then self-Suicides to leave a
/// corpse.
///
/// upstream: vmangos `npc_target_dummyAI` (cmangos inert/missing).
pub struct TargetDummyAi {
    /// The passive aura that makes the dummy a valid practice target. upstream: `m_passiveSpell`.
    passive_spell: u32,
    /// The cosmetic spawn puff. upstream: `m_spawnEffect`.
    spawn_effect: u32,
    /// Counts down to the self-Suicide. upstream: `m_uiStayTime`.
    die_timer: u32,
    /// Whether the one-shot spawn puff + passive have been applied (fired on the first `reset`).
    spawned: bool,
}

/// The 15 s lifetime. upstream: `TARGET_DUMMY_DURATION = 15000`.
const TARGET_DUMMY_DURATION_MS: u32 = 15_000;

impl TargetDummyAi {
    /// Basic Target Dummy (2673): passive 4044, spawn puff 4507. upstream: `case TARGET_DUMMY`.
    #[must_use]
    pub const fn basic() -> Self {
        Self {
            passive_spell: 4044,
            spawn_effect: 4507,
            die_timer: TARGET_DUMMY_DURATION_MS,
            spawned: false,
        }
    }

    /// Masterwork Target Dummy (12426): passive 19809, spawn puff 4092. upstream: `case MASTER_TARGET_DUMMY`.
    #[must_use]
    pub const fn master() -> Self {
        Self {
            passive_spell: 19_809,
            spawn_effect: 4092,
            die_timer: TARGET_DUMMY_DURATION_MS,
            spawned: false,
        }
    }
}

impl CreatureScript for TargetDummyAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: REACT_PASSIVE + idle movement; the passive aura and spawn puff are applied once.
        ctx.set_react_state(REACT_PASSIVE);
        ctx.set_combat_movement(false);
        ctx.move_idle();
        if !self.spawned {
            self.spawned = true;
            // upstream: `AddAura(m_passiveSpell, ADD_AURA_PERMANENT)` — the passive is added
            // straight onto the dummy, not cast, so no `SMSG_SPELL_GO` goes out for it.
            let me = ctx.me();
            ctx.add_unit_aura(me, self.passive_spell);
            // The spawn puff is an untriggered cast (`CastSpell(m_creature, m_spawnEffect, false)`).
            ctx.creature_cast_at_self(me, self.spawn_effect);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: when the lifetime elapses, kill itself (leaving a corpse).
        if self.die_timer != 0 {
            if self.die_timer <= diff {
                self.die_timer = 0;
                // The dummy kills itself: its Suicide names the dummy, as the cmangos Advanced
                // Target Dummy's `DoCastSpellIfCan(m_creature, SUICIDE)` does.
                ctx.cast_triggered_at_self(SPELL_SUICIDE);
            } else {
                self.die_timer -= diff;
            }
        }
    }
}

// ───────────────────────────── npc_riggle_bassbait ─────────────────────────────

/// Master Angler — the reward turn-in that crowns the single weekly Stranglethorn winner. upstream:
/// `QUEST_MASTER_ANGLER = 8193`.
const QUEST_MASTER_ANGLER: u32 = 8193;
/// The Stranglethorn Vale Fishing Extravaganza game event. Riggle is only a questgiver while it
/// runs. upstream: `EVENT_TOURNAMENT = 15`.
const EVENT_TOURNAMENT: u16 = 15;
/// "Let the Fishing Tournament BEGIN!" — yelled zone-wide when the event opens. upstream:
/// `YELL_BEGIN = 10608`.
const YELL_BEGIN: u32 = 10_608;
/// "And the Tastyfish have gone for the week!" — yelled zone-wide when the pools despawn (event
/// over). upstream: `YELL_OVER = 10609`.
const YELL_OVER: u32 = 10_609;
/// "We have a winner! $N is the Master Angler!" — yelled zone-wide when the prize is claimed.
/// upstream: `YELL_WINNER = 10610`.
const YELL_WINNER: u32 = 10_610;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: `SharedDefines.h`.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// How often Riggle re-checks the tournament state. upstream: `m_uiTimer = 1000`.
const RIGGLE_CHECK_MS: u32 = 1000;
/// Seconds in a day — the window after the last win in which the event state is held latched before
/// it resets for the next week. upstream: `DAY` (`time(nullptr) - prevWinTime > DAY`).
const DAY_SECS: i64 = 86_400;

// The four server-global saved variables Riggle shares across every instance and across restarts, so
// the begin/over yells fire exactly once per event and a single player wins per week. upstream: the
// `VAR_STV_FISHING_*` `ObjectMgr` saved-variable indices (30021/30022/30023/30056), named here.
/// Unix time of the last Master Angler turn-in. upstream: `VAR_STV_FISHING_PREV_WIN_TIME` (30021).
const VAR_PREV_WIN_TIME: &str = "stv_fishing_prev_win_time";
/// `1` while the begin yell is still owed for this event. upstream:
/// `VAR_STV_FISHING_ANNOUNCE_EVENT_BEGIN` (30022).
const VAR_ANNOUNCE_BEGIN: &str = "stv_fishing_announce_begin";
/// `1` while the "pools despawned / over" yell is armed. upstream:
/// `VAR_STV_FISHING_ANNOUNCE_POOLS_DESPAN` (30023).
const VAR_ANNOUNCE_OVER: &str = "stv_fishing_announce_over";
/// `1` once this week's winner has claimed the prize (also the gossip-menu gate). upstream:
/// `VAR_STV_FISHING_HAS_WINNER` (30056).
const VAR_HAS_WINNER: &str = "stv_fishing_has_winner";

/// Riggle Bassbait (15077): host of the Stranglethorn Vale Fishing Extravaganza. While game event 15
/// is active and the week has no winner yet, he becomes a questgiver and (once) yells the start
/// announcement zone-wide. When the event ends he drops the questgiver flag and (once) yells the
/// "over for the week" line. Turning in Master Angler (8193) crowns the winner: he yells the winner
/// line naming the player (via the line's `$N`) and stops being a questgiver for the rest of the week.
///
/// The begin/over yell edges, the has-winner latch, and the last-win time live in the server-global
/// persistent saved-variable store, so — across server restarts and across *every* Riggle instance —
/// each yell fires exactly once per event and the Master Angler credit goes to a single player per
/// week, the state resetting one day after the last win. Only the 1-second re-check countdown is
/// per-creature in-memory (it carries no cross-session meaning). upstream: `npc_riggle_bassbaitAI` +
/// `QuestRewarded_npc_riggle_bassbait` (cmangos inert/missing).
#[derive(Default)]
pub struct RiggleBassbaitAi {
    /// Counts down to the next tournament-state re-check. upstream: `m_uiTimer`.
    check_timer: u32,
}

/// Whether the event state should be re-armed for a new week: true once more than a day has elapsed
/// since the last Master Angler win (so a crash/restart inside that day keeps the latched state).
/// upstream: `time(nullptr) - prevWinTime > DAY`.
fn should_rearm_event(now: i64, prev_win_time: i64) -> bool {
    now - prev_win_time > DAY_SECS
}

impl RiggleBassbaitAi {
    /// One tournament-state pass: flips the questgiver flag and fires the once-per-edge zone yells,
    /// reading and latching the shared saved variables. All cross-session state lives in the
    /// saved-variable store, so this carries no per-creature state. upstream:
    /// `npc_riggle_bassbaitAI::CheckTournamentState`.
    fn check_tournament_state(ctx: &mut ScriptCtx<'_>) {
        let has_winner = ctx.saved_var(VAR_HAS_WINNER).unwrap_or(0) != 0;
        if ctx.is_game_event_active(EVENT_TOURNAMENT) && !has_winner {
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
            if ctx.saved_var(VAR_ANNOUNCE_BEGIN).unwrap_or(0) != 0 {
                ctx.yell_to_zone(YELL_BEGIN);
                // begin yell done; arm the over yell. upstream: the two `SetSavedVariable` calls.
                ctx.set_saved_var(VAR_ANNOUNCE_BEGIN, 0);
                ctx.set_saved_var(VAR_ANNOUNCE_OVER, 1);
            }
        } else {
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
            // Only progress to the "over" yell once the event has actually ended after having run.
            if !ctx.is_game_event_active(EVENT_TOURNAMENT)
                && ctx.saved_var(VAR_ANNOUNCE_OVER).unwrap_or(0) != 0
            {
                ctx.yell_to_zone(YELL_OVER);
                ctx.set_saved_var(VAR_ANNOUNCE_OVER, 0);
            }
        }
    }
}

impl CreatureScript for RiggleBassbaitAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.check_timer = 0;
        // upstream: the constructor re-arms the whole event one day after the last win — primes the
        // begin yell, disarms the over yell, and clears the winner latch. A crash/restart mid-event
        // (within the day) keeps the latched state, so the yells stay once-per-event.
        let now = jiff::Timestamp::now().as_second();
        let prev_win = ctx.saved_var(VAR_PREV_WIN_TIME).unwrap_or(0);
        if should_rearm_event(now, prev_win) {
            ctx.set_saved_var(VAR_ANNOUNCE_BEGIN, 1);
            ctx.set_saved_var(VAR_ANNOUNCE_OVER, 0);
            ctx.set_saved_var(VAR_HAS_WINNER, 0);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.check_timer < diff {
            Self::check_tournament_state(ctx);
            self.check_timer = RIGGLE_CHECK_MS;
        } else {
            self.check_timer -= diff;
        }
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: handing in Master Angler crowns the single weekly winner — stamp the win time,
        // latch the winner, drop the questgiver flag, and yell the winner line zone-wide naming the
        // rewarded player (the line's `$N`). upstream: `MonsterYellToZone(YELL_WINNER, 0, pPlayer)`.
        if quest == QUEST_MASTER_ANGLER {
            ctx.set_saved_var(VAR_PREV_WIN_TIME, jiff::Timestamp::now().as_second());
            ctx.set_saved_var(VAR_HAS_WINNER, 1);
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
            ctx.yell_to_zone_at(YELL_WINNER, player);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Reported engine gaps (the parts of these scripts NOT ported here, and why):
//
//   * npc_kwee_peddlefeet's per-city winner *contest game events* (ids 110–115,
//     EVENT_LOVE_IS_IN_THE_AIR_CONTEST_WINNER_*) are a genuine data block: those rows are absent
//     from this realm's `game_event` table (only event 8, Love is in the Air, exists), so the
//     upstream `OnRemoveFromWorld` EnableEvent has nothing to enable. The /kiss Smitten reaction,
//     the per-city/faction Gift-Giving vote tally, and the winner-faction victory gossip that
//     drives the contest are all ported above on the saved-variable store.
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::{
        DAY_SECS, KweeWinner, SHAHRAM_BUFFS, SHAHRAM_DEBUFFS, SPELL_BLESSING_OF_SHAHRAM,
        SPELL_WILL_OF_SHAHRAM, TARGET_DUMMY_DURATION_MS, TEXT_ID_TIE, TEXT_ID_VICTORY_A,
        TEXT_ID_VICTORY_H, TargetDummyAi, VAR_KWEE_ALLIANCE, VAR_KWEE_HORDE, kwee_vars_for_zone,
        kwee_victory_text, kwee_winning_faction, should_rearm_event,
    };

    #[test]
    fn kwee_horde_city_credits_horde_faction() {
        // Arrange: Orgrimmar (zone 1637) is the first city key, a Horde capital.
        // Act
        let vars = kwee_vars_for_zone(1637);
        // Assert: city key 2200 feeds the Horde faction total.
        assert_eq!(vars, Some((2200, VAR_KWEE_HORDE)));
    }

    #[test]
    fn kwee_alliance_city_credits_alliance_faction() {
        // Arrange: Stormwind (zone 1519) is the Bolvar city key, the first Alliance capital.
        // Act
        let vars = kwee_vars_for_zone(1519);
        // Assert: city key 2203 feeds the Alliance faction total.
        assert_eq!(vars, Some((2203, VAR_KWEE_ALLIANCE)));
    }

    #[test]
    fn kwee_non_capital_zone_credits_nothing() {
        // Act: Elwynn Forest (12) is not one of the six capitals.
        // Assert
        assert_eq!(kwee_vars_for_zone(12), None);
    }

    #[test]
    fn kwee_higher_horde_total_wins_for_horde() {
        // Act / Assert
        assert_eq!(kwee_winning_faction(7, 3), Some(KweeWinner::Horde));
    }

    #[test]
    fn kwee_higher_alliance_total_wins_for_alliance() {
        // Act / Assert
        assert_eq!(kwee_winning_faction(2, 9), Some(KweeWinner::Alliance));
    }

    #[test]
    fn kwee_equal_totals_are_a_tie() {
        // Act / Assert: equal (including the zero pre-contest state) is a tie.
        assert_eq!(kwee_winning_faction(4, 4), None);
        assert_eq!(kwee_winning_faction(0, 0), None);
    }

    #[test]
    fn kwee_victory_text_matches_outcome() {
        // Act / Assert
        assert_eq!(
            kwee_victory_text(Some(KweeWinner::Horde)),
            TEXT_ID_VICTORY_H
        );
        assert_eq!(
            kwee_victory_text(Some(KweeWinner::Alliance)),
            TEXT_ID_VICTORY_A
        );
        assert_eq!(kwee_victory_text(None), TEXT_ID_TIE);
    }

    #[test]
    fn shahram_debuff_and_buff_pools_match_upstream() {
        // upstream: the two `urand` switches — three debuffs, and three buffs with Will doubled.
        assert_eq!(SHAHRAM_DEBUFFS.len(), 3);
        assert_eq!(SHAHRAM_BUFFS.len(), 4);
        assert_eq!(SHAHRAM_BUFFS[0], SPELL_BLESSING_OF_SHAHRAM);
        // Will of Shahram fills the `default` branch, so it appears twice (cases 2 and 3).
        assert_eq!(SHAHRAM_BUFFS[2], SPELL_WILL_OF_SHAHRAM);
        assert_eq!(SHAHRAM_BUFFS[3], SPELL_WILL_OF_SHAHRAM);
    }

    #[test]
    fn target_dummy_variants_key_their_passive_and_spawn_spells() {
        // upstream: the entry switch (2673 → 4044/4507, 12426 → 19809/4092).
        let basic = TargetDummyAi::basic();
        assert_eq!((basic.passive_spell, basic.spawn_effect), (4044, 4507));
        assert_eq!(basic.die_timer, TARGET_DUMMY_DURATION_MS);

        let master = TargetDummyAi::master();
        assert_eq!((master.passive_spell, master.spawn_effect), (19_809, 4092));
    }

    #[test]
    fn riggle_rearms_the_event_only_after_a_full_day_since_the_last_win() {
        // upstream: `time(nullptr) - prevWinTime > DAY` — strictly greater than a day re-arms.
        let win = 1_000_000;
        assert!(
            !should_rearm_event(win, win),
            "same instant holds the latch"
        );
        assert!(
            !should_rearm_event(win + DAY_SECS, win),
            "exactly a day later still holds the latch"
        );
        assert!(
            should_rearm_event(win + DAY_SECS + 1, win),
            "one second past a day re-arms the week"
        );
    }

    #[test]
    fn riggle_rearms_when_there_is_no_recorded_winner() {
        // upstream: an unset PREV_WIN_TIME reads as 0, so the very first check re-arms.
        assert!(should_rearm_event(jiff::Timestamp::now().as_second(), 0));
    }
}

#[cfg(test)]
mod self_cast_target_tests {
    use super::{SHAHRAM_DEBUFFS, ShahramAi};
    use world_core::spells::{SPELL_ATTR_EX_EXCLUDE_CASTER, SpellTemplate, TARGET_UNIT_CASTER};
    use world_core::world::testkit::ScriptHarness;

    /// A dummy aura on its own caster with a visual, so its `SMSG_SPELL_GO` reaches clients;
    /// `exclude` adds `SPELL_ATTR_EX_EXCLUDE_CASTER` so a cast that NAMES the caster is refused.
    fn self_aura(id: u32, exclude: bool) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0]; // SPELL_EFFECT_APPLY_AURA
        spell.apply_aura = [4, 0, 0]; // SPELL_AURA_DUMMY
        spell.implicit_target_a = [TARGET_UNIT_CASTER, 0, 0];
        spell.spell_visual = 1;
        if exclude {
            spell.attributes_ex |= SPELL_ATTR_EX_EXCLUDE_CASTER;
        }
        spell
    }

    /// Shahram's debuff is `DoCastSpellIfCan(m_creature, shahramSpell, CF_TRIGGERED)` — cast at
    /// HIMSELF (the debuffs are area spells around him), not at his victim: the cast NAMES Shahram,
    /// so an exclude-caster template is refused at him instead of landing its caster-targeted
    /// effect through a cast named at the victim.
    ///
    /// upstream: vmangos `src/scripts/world/npcs_special.cpp` `npc_shahramAI::UpdatePetAI` (:1559)
    #[tokio::test]
    async fn shahrams_debuff_names_himself_not_his_victim() {
        // Arrange
        let mut map =
            ScriptHarness::new().with_spells(SHAHRAM_DEBUFFS.map(|spell| self_aura(spell, true)));
        let player = map.spawn_player();
        let shahram = map.spawn_creature(10_391, |creature| creature.faction = 21);
        map.engage(shahram, player);
        let mut ai = ShahramAi::default();

        // Act
        ai.cast_shahram_spell(&mut map.ctx(shahram));

        // Assert
        assert!(ai.cast_debuff, "the debuff was cast");
        for spell in SHAHRAM_DEBUFFS {
            assert!(
                map.aura_casters(shahram, spell).is_empty(),
                "{spell} named Shahram"
            );
        }
    }
}

#[cfg(test)]
mod trigger_flag_tests {
    use super::*;
    use world_core::spells::SpellTemplate;
    use world_core::world::testkit::ScriptHarness;

    /// `SMSG_SPELL_START`: an untriggered cast announces itself; a triggered one goes off
    /// unannounced.
    const SMSG_SPELL_START: u16 = 0x0131;

    /// A self aura, so a cast of it has something to land.
    fn self_aura(id: u32) -> SpellTemplate {
        let mut spell = SpellTemplate::test_zeroed();
        spell.id = id;
        spell.effect = [6, 0, 0];
        spell.apply_aura = [4, 0, 0];
        spell.implicit_target_a = [1, 0, 0];
        spell
    }

    /// Whether `observer` saw a cast start since the last read (draining its queue).
    fn announced(map: &mut ScriptHarness, observer: ObjectGuid) -> bool {
        map.sent_opcodes(observer).contains(&SMSG_SPELL_START)
    }

    /// A Target Dummy's spawn puff is an untriggered cast.
    /// upstream (vmangos): `npc_target_dummyAI` (`m_creature->CastSpell(m_creature, m_spawnEffect,
    /// false)`)
    #[tokio::test]
    async fn a_target_dummys_spawn_puff_is_untriggered() {
        let mut map = ScriptHarness::new().with_spells([self_aura(4507), self_aura(4044)]);
        let player = map.spawn_player();
        let dummy = map.spawn_creature(2_673, |_| {});
        let _ = map.sent_opcodes(player);

        TargetDummyAi::basic().reset(&mut map.ctx(dummy));

        assert!(announced(&mut map, player));
    }

    /// `SMSG_SPELL_GO`: what a cast — triggered or not — sends when it goes off.
    const SMSG_SPELL_GO: u16 = 0x0132;

    /// A Target Dummy's passive is added straight onto it, not cast: the dummy holds the aura as
    /// its own caster and nobody sees a `SMSG_SPELL_GO` for it.
    /// upstream (vmangos): `npc_target_dummyAI` (`m_creature->AddAura(m_passiveSpell,
    /// ADD_AURA_PERMANENT)`)
    #[tokio::test]
    async fn a_target_dummys_passive_is_added_not_cast() {
        // Arrange: only the passive is known, so the spawn puff sends nothing of its own; the
        // passive carries a visual, so a cast of it would reach the client.
        let mut passive = self_aura(4044);
        passive.spell_visual = 1;
        let mut map = ScriptHarness::new().with_spells([passive]);
        let player = map.spawn_player();
        let dummy = map.spawn_creature(2_673, |_| {});
        let _ = map.sent_opcodes(player);

        // Act
        TargetDummyAi::basic().reset(&mut map.ctx(dummy));

        // Assert
        assert_eq!(map.aura_casters(dummy, 4044), vec![dummy]);
        let sent = map.sent_opcodes(player);
        assert!(!sent.contains(&SMSG_SPELL_GO), "{sent:x?}");
    }
}
