//! Tanaris scripts: Aquementas (the "The Eastern Pillar" elemental), OOX-17/TN (another downed
//! rescue robot), and Tooga (the thirsty tortoise reunited with Torta).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/tanaris.cpp`
//! [`mob_aquementasAI`], [`npc_oox17tnAI`], [`npc_toogaAI`].
//! upstream: `vmangos-core/src/scripts/kalimdor/tanaris/tanaris.cpp`
//! [`go_inconspicuous_landmark`] (cmangos inert/missing).

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::{CreatureScript, GoUseScript, POINT_MOTION_TYPE};
use world_core::world::{
    EventCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN, TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// `FACTION_ESCORT_N_FRIEND_ACTIVE` / `_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_N_FRIEND_ACTIVE: u32 = 495;
const FACTION_ESCORT_N_FRIEND_PASSIVE: u32 = 290;
/// `UNIT_STAND_STATE_DEAD` / `_STAND`. upstream: Unit.h.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_STAND: u8 = 0;

// ───────────────────────────── mob_aquementas ─────────────────────────────

/// "Who dares awaken Aquementas?" upstream: `AGGRO_YELL_AQUE`.
const SAY_AQUE_AGGRO: i32 = -1_000_168;

/// Aquementas' spell rotation. upstream: `SPELL_AQUA_JET`, `SPELL_FROST_SHOCK`.
const SPELL_AQUA_JET: u32 = 13586;
const SPELL_FROST_SHOCK: u32 = 15089;

/// The Eastern Pillar reward + its three turn-in items. upstream: `ITEM_SILVER_TOTEM`,
/// `ITEM_BOOK_AQUOR`, `ITEM_SILVERY_CLAWS`, `ITEM_IRONTREE_HEART`.
const ITEM_SILVER_TOTEM: u32 = 11522;
const ITEM_BOOK_AQUOR: u32 = 11169;
const ITEM_SILVERY_CLAWS: u32 = 11172;
const ITEM_IRONTREE_HEART: u32 = 11173;
/// The Silvery Claws count the reward requires. upstream: `HasItemCount(ITEM_SILVERY_CLAWS, 11)`.
const SILVERY_CLAWS_REQUIRED: u32 = 11;

/// Aquementas starts friendly, then turns elemental-hostile on a timer. upstream:
/// `FACTION_FRIENDLY` / `FACTION_ELEMENTAL` (the `creature_template` faction is 91, the elemental
/// one; `Reset` overrides it to 35 until the switch timer fires).
const FACTION_FRIENDLY: u32 = 35;
const FACTION_ELEMENTAL: u32 = 91;

/// upstream: `mob_aquementasAI` — the Aquementas elemental summoned during "The Eastern Pillar".
/// It spawns friendly, flips hostile after ten seconds, then cycles Frost Shock + Aqua Jet. When
/// it aggroes, the player who provoked it (resolved through any pet/charm) is handed the Silver
/// Totem reward if they already carry the Book of Aquor, eleven Silvery Claws, and the Irontree
/// Heart and don't yet hold the totem.
#[derive(Default)]
#[expect(
    clippy::struct_field_names,
    reason = "all three are event countdowns (`_ms`)"
)]
pub struct AquementasAi {
    /// One-shot countdown from friendly to elemental. upstream: `m_uiSwitchFactionTimer` (0 = done).
    switch_faction_ms: u32,
    /// Frost Shock on the victim. upstream: `m_uiFrostShockTimer`.
    frost_shock_ms: u32,
    /// Aqua Jet self-buff. upstream: `m_uiAquaJetTimer`.
    aqua_jet_ms: u32,
}

impl AquementasAi {
    /// Grants the Silver Totem when the player holds the full turn-in and doesn't already have it.
    /// upstream: `mob_aquementasAI::SendItem`.
    fn send_reward(ctx: &mut ScriptCtx<'_>, player: ObjectGuid) {
        if ctx.has_item_count(player, ITEM_BOOK_AQUOR, 1)
            && ctx.has_item_count(player, ITEM_SILVERY_CLAWS, SILVERY_CLAWS_REQUIRED)
            && ctx.has_item_count(player, ITEM_IRONTREE_HEART, 1)
            && !ctx.has_item_count(player, ITEM_SILVER_TOTEM, 1)
        {
            // Inventory-full is the only failure; upstream simply skips the grant in that case.
            let _ = ctx.give_player_item(player, ITEM_SILVER_TOTEM, 1);
        }
    }
}

impl CreatureScript for AquementasAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — friendly until the switch timer elapses.
        self.switch_faction_ms = 10_000;
        self.aqua_jet_ms = 5_000;
        self.frost_shock_ms = 1_000;
        ctx.set_faction(FACTION_FRIENDLY);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — the yell, then the conditional reward to the provoking player.
        ctx.script_text(SAY_AQUE_AGGRO, Some(who));
        let beneficiary = ctx.controlling_player(who);
        if beneficiary.is_player() {
            Self::send_reward(ctx, beneficiary);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the faction flip runs out of combat, before the victim guard.
        if self.switch_faction_ms != 0 {
            if self.switch_faction_ms <= diff {
                ctx.set_faction(FACTION_ELEMENTAL);
                self.switch_faction_ms = 0;
            } else {
                self.switch_faction_ms -= diff;
            }
        }

        let Some(victim) = ctx.victim() else {
            return;
        };

        // Frost Shock on the victim. upstream: the `m_uiFrostShockTimer` branch.
        if self.frost_shock_ms < diff {
            ctx.cast(victim, SPELL_FROST_SHOCK);
            self.frost_shock_ms = 15_000;
        } else {
            self.frost_shock_ms -= diff;
        }

        // Aqua Jet on itself. upstream: the `m_uiAquaJetTimer` branch.
        if self.aqua_jet_ms < diff {
            let me = ctx.me();
            ctx.cast(me, SPELL_AQUA_JET);
            self.aqua_jet_ms = 15_000;
        } else {
            self.aqua_jet_ms -= diff;
        }
    }
}

// ───────────────────────────── npc_oox17tn ─────────────────────────────

/// Rescue OOX-17/TN! upstream: `QUEST_RESCUE_OOX_17TN`.
const QUEST_RESCUE_OOX_17TN: u32 = 648;
/// The shared Homing Robot lines (same ids as OOX-22/FE). upstream: `SAY_OOX_*`.
const SAY_OOX_START: i32 = -1_000_287;
const SAY_OOX_AGGRO1: i32 = -1_000_288;
const SAY_OOX_AGGRO2: i32 = -1_000_289;
const SAY_OOX_AMBUSH: i32 = -1_000_290;
const SAY_OOX17_AMBUSH_REPLY: i32 = -1_000_291;
const SAY_OOX_END: i32 = -1_000_292;
/// upstream: the ambusher entries.
const NPC_SCORPION: u32 = 7803;
const NPC_SCOFFLAW: u32 = 7805;
const NPC_SHADOW_MAGE: u32 = 5617;
/// upstream: `TEMPSPAWN_CORPSE_TIMED_DESPAWN, 30000` (the second-wave rogue uses 10000).
const OOX_DESPAWN_MS: u32 = 30_000;
const SCOFFLAW_DESPAWN_MS: u32 = 10_000;

/// upstream: `npc_oox17tnAI` — the Lost Rigger Cove rescue robot escorted across Tanaris
/// through two ambushes; like OOX-22/FE it plays dead until rescued and despawns its
/// summons if it dies.
pub struct Oox17tnAi;

impl CreatureScript for Oox17tnAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — powered down between escorts.
        if !ctx.is_escorting() {
            ctx.set_stand_state(STAND_STATE_DEAD);
        }
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, _who: ObjectGuid) {
        // upstream: Aggro — a 2-in-10 quip.
        match rand::rng().random_range(0..10_u32) {
            0 => ctx.script_text(SAY_OOX_AGGRO1, None),
            1 => ctx.script_text(SAY_OOX_AGGRO2, None),
            _ => {}
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_oox17tn.
        if quest != QUEST_RESCUE_OOX_17TN {
            return;
        }
        ctx.script_text(SAY_OOX_START, None);
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_FRIEND_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached — two ambushes, then the hand-off.
        let me = ctx.me();
        match point_id {
            23 => {
                ctx.script_text(SAY_OOX_AMBUSH, None);
                for &(x, y, z, o) in &[
                    (-8_340.70, -4_448.17, 9.17, 3.10),
                    (-8_343.18, -4_444.35, 9.44, 2.35),
                    (-8_348.70, -4_457.80, 9.58, 2.02),
                ] {
                    ctx.summon_at(
                        NPC_SCORPION,
                        (x, y, z, o),
                        TempSpawn::corpse_timed(OOX_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            29 => {
                ctx.script_text(SAY_OOX_AMBUSH, None);
                ctx.summon_at(
                    NPC_SCOFFLAW,
                    (-7_488.02, -4_786.56, 10.67, 3.74),
                    TempSpawn::corpse_timed(SCOFFLAW_DESPAWN_MS),
                    Some(me),
                    None,
                );
                ctx.summon_at(
                    NPC_SHADOW_MAGE,
                    (-7_486.41, -4_791.55, 10.54, 3.26),
                    TempSpawn::corpse_timed(OOX_DESPAWN_MS),
                    Some(me),
                    None,
                );
                let replier = ctx.summon_at(
                    NPC_SCOFFLAW,
                    (-7_488.47, -4_800.77, 9.77, 2.50),
                    TempSpawn::corpse_timed(OOX_DESPAWN_MS),
                    Some(me),
                    None,
                );
                ctx.creature_text(replier, SAY_OOX17_AMBUSH_REPLY, None);
            }
            35 => {
                ctx.script_text(SAY_OOX_END, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_RESCUE_OOX_17TN);
                }
            }
            _ => {}
        }
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, _killer: ObjectGuid) {
        // upstream: JustDied — the ambushers vanish with it.
        ctx.despawn_summons();
    }
}

// ───────────────────────────── npc_tooga ─────────────────────────────

/// The Thirsty Goblin (Tooga's reunion with Torta). upstream: `QUEST_TOOGA`.
const QUEST_TOOGA: u32 = 1560;
/// Torta, the tortoise Tooga is led to. upstream: `NPC_TORTA`.
const NPC_TORTA: u32 = 6015;
/// upstream: the `SAY_TOOG_*` / `SAY_TORT_*` `script_texts` (Tooga speaks the odd phases,
/// Torta the even ones).
const SAY_TOOG_THIRST: i32 = -1_000_391;
const SAY_TOOG_WORRIED: i32 = -1_000_392;
const SAY_TOOG_POST_1: i32 = -1_000_393;
const SAY_TORT_POST_2: i32 = -1_000_394;
const SAY_TOOG_POST_3: i32 = -1_000_395;
const SAY_TORT_POST_4: i32 = -1_000_396;
const SAY_TOOG_POST_5: i32 = -1_000_397;
const SAY_TORT_POST_6: i32 = -1_000_398;
/// The water's edge Tooga waddles to at the end. upstream: `m_afToWaterLoc`.
const TOOGA_WATER: (f32, f32, f32, f32) = (-7_032.664_5, -4_906.199, -1.606_446, 0.0);
/// The arrival point id for the water waddle. upstream: `POINT_ID_TO_WATER`.
const POINT_ID_TO_WATER: u32 = 1;
/// How near Torta ends the reunion. upstream: `INTERACTION_DISTANCE`.
const TORTA_REACH: f32 = 5.0;

/// upstream: `npc_toogaAI` — a `FollowerAI` tortoise led across Tanaris to Torta; a
/// six-line reunion plays, then Tooga waddles into the water and despawns.
#[derive(Default)]
pub struct ToogaAi {
    /// Periodic worried mutter while following. upstream: `m_uiCheckSpeechTimer`.
    speech_ms: u32,
    /// Torta, found at the reunion (drives the post-event lines). upstream: `pTorta`.
    torta: Option<ObjectGuid>,
    /// The post-event dialogue position (0 = not running). upstream: `m_uiPhasePostEvent`.
    post_phase: u32,
    /// Counts down to the next post-event line. upstream: `m_uiPostEventTimer`.
    post_ms: u32,
}

impl CreatureScript for ToogaAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset.
        self.speech_ms = 2500;
        self.torta = None;
        self.post_phase = 0;
        self.post_ms = 1000;
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_tooga → StartFollow.
        if quest == QUEST_TOOGA {
            ctx.start_follow_quest(player, FACTION_ESCORT_N_FRIEND_PASSIVE, quest);
        }
    }

    fn reacts_to_sight(&self) -> bool {
        // She watches for Torta until the reunion starts.
        self.post_phase == 0 && self.torta.is_none()
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: MoveInLineOfSight — reaching Torta rewards and begins the reunion.
        if self.torta.is_some()
            || ctx.victim().is_some()
            || ctx.unit_entry(who) != NPC_TORTA
            || !ctx.within_dist(who, TORTA_REACH)
        {
            return;
        }
        if let Some(player) = ctx.follow_leader()
            && ctx.quest_incomplete(player, QUEST_TOOGA)
        {
            ctx.complete_quest_event(player, QUEST_TOOGA);
        }
        self.torta = Some(who);
        self.post_phase = 1;
        self.post_ms = 1000;
        ctx.set_follow_complete(true); // hold for the post-event (don't despawn yet)
    }

    fn on_movement_inform(&mut self, ctx: &mut ScriptCtx<'_>, move_type: u32, point_id: u32) {
        // Reached the water: the reunion is over, Tooga despawns.
        // upstream: MovementInform(POINT_ID_TO_WATER) → SetFollowComplete().
        if move_type == POINT_MOTION_TYPE && point_id == POINT_ID_TO_WATER {
            ctx.set_follow_complete(false);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_some() {
            return;
        }
        // The post-event reunion dialogue.
        if self.post_phase != 0 {
            if self.post_ms > diff {
                self.post_ms -= diff;
                return;
            }
            self.post_ms = 5000;
            let Some(torta) = self.torta.filter(|&t| ctx.unit_exists(t)) else {
                ctx.set_follow_complete(false); // Torta gone: just finish
                self.post_phase = 0;
                return;
            };
            match self.post_phase {
                1 => ctx.script_text(SAY_TOOG_POST_1, None),
                2 => ctx.creature_text(torta, SAY_TORT_POST_2, None),
                3 => ctx.script_text(SAY_TOOG_POST_3, None),
                4 => ctx.creature_text(torta, SAY_TORT_POST_4, None),
                5 => ctx.script_text(SAY_TOOG_POST_5, None),
                6 => {
                    ctx.creature_text(torta, SAY_TORT_POST_6, None);
                    ctx.move_to_point(
                        TOOGA_WATER.0,
                        TOOGA_WATER.1,
                        TOOGA_WATER.2,
                        POINT_ID_TO_WATER,
                    );
                }
                _ => self.post_phase = 0,
            }
            if self.post_phase != 0 {
                self.post_phase += 1;
            }
            return;
        }
        // Following: the occasional thirsty mutter. upstream: the urand(0,50) speech check.
        if ctx.is_following() {
            if self.speech_ms > diff {
                self.speech_ms -= diff;
                return;
            }
            self.speech_ms = 5000;
            match rand::rng().random_range(0..51_u32) {
                10 => ctx.script_text(SAY_TOOG_THIRST, None),
                25 => ctx.script_text(SAY_TOOG_WORRIED, None),
                _ => {}
            }
        }
    }
}

// ───────────────────────────── go_inconspicuous_landmark ─────────────────────────────

/// "Cuergo's Gold" — using the landmark while this quest is underway springs the pirate ambush.
/// upstream: quest 2882.
const QUEST_CUERGOS_GOLD: u32 = 2882;
/// The three Treasure-Hunting pirate types. upstream: `NPC_PIRATES_1/2/3`.
const NPC_PIRATE_HUNTER: u32 = 7899;
const NPC_PIRATE_SWASHBUCKLER: u32 = 7901;
const NPC_PIRATE_BUCCANEER: u32 = 7902;
/// One of the three pirate types, rolled for the two random ambushers. upstream: the
/// `switch (urand(0, 2))` over `NPC_PIRATES_1/2/3`.
fn roll_pirate() -> u32 {
    match rand::rng().random_range(0..3) {
        0 => NPC_PIRATE_HUNTER,
        1 => NPC_PIRATE_SWASHBUCKLER,
        _ => NPC_PIRATE_BUCCANEER,
    }
}
/// upstream: `TEMPSUMMON_TIMED_OR_DEAD_DESPAWN, 310000`.
const PIRATE_DESPAWN_MS: u32 = 310_000;
/// How near a live ambush is detected, to avoid re-springing it. upstream's explicit GO `state`
/// lockout is approximated by "an ambush is still up" — the summoned pirates are the lockout token.
const PIRATE_NEARBY_RANGE: f32 = 60.0;
/// The three fixed ambush spots (entry, x, y, z, o). upstream: the first three `SummonCreature`s.
const PIRATE_FIXED: [(u32, f32, f32, f32, f32); 3] = [
    (NPC_PIRATE_HUNTER, -10_119.85, -4068.36, 4.55, 1.35),
    (NPC_PIRATE_SWASHBUCKLER, -10_109.8, -4054.45, 5.64, 3.17),
    (NPC_PIRATE_BUCCANEER, -10_127.8, -4047.04, 4.50, 5.07),
];
/// The two random ambushers' spots (x, y, z, o); their entries are rolled. upstream: the last two
/// `SummonCreature`s with `extraPirateType`.
const PIRATE_RANDOM_SPOTS: [(f32, f32, f32, f32); 2] = [
    (-10_113.952, -4040.484, 5.174_251, 4.300_828),
    (-10_136.779, -4063.175, 4.787_039, 0.526_417),
];

/// `go_inconspicuous_landmark` (142194): the GOOBER that, for "Cuergo's Gold", springs five
/// Treasure-Hunting Pirates (three fixed types + two random) onto the player who digs it up.
/// upstream: `go_inconspicuous_landmark` (cmangos inert/missing).
///
/// Adaptation: upstream holds the landmark in a 10-minute `GO_FLAG_IN_USE` lockout via a
/// `GameObjectAI` timer; the port instead refuses to re-spring while an ambush is still up (the
/// summoned pirates are the lockout token, despawning after ~5 minutes), which keeps the anti-spam
/// intent without the separate GO-AI timer object.
pub struct GoInconspicuousLandmark;

impl GoUseScript for GoInconspicuousLandmark {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        if ctx.quest_status(player, QUEST_CUERGOS_GOLD) != 3 {
            // 3 = QUEST_STATUS_INCOMPLETE.
            return false;
        }
        // Don't re-spring while the last ambush is still alive nearby. upstream: the in-use lockout.
        if ctx
            .nearest_creature(NPC_PIRATE_HUNTER, PIRATE_NEARBY_RANGE)
            .is_some()
            || ctx
                .nearest_creature(NPC_PIRATE_SWASHBUCKLER, PIRATE_NEARBY_RANGE)
                .is_some()
            || ctx
                .nearest_creature(NPC_PIRATE_BUCCANEER, PIRATE_NEARBY_RANGE)
                .is_some()
        {
            return false;
        }
        // The three fixed pirates, each set on the player. upstream: the three `SummonCreature`s.
        for &(entry, x, y, z, o) in &PIRATE_FIXED {
            ctx.summon_at(
                entry,
                (x, y, z, o),
                TempSpawn::corpse_timed(PIRATE_DESPAWN_MS),
                Some(player),
                None,
            );
        }
        // Two more of random type. upstream: `extraPirateType[urand(0, 2)]`.
        for &(x, y, z, o) in &PIRATE_RANDOM_SPOTS {
            ctx.summon_at(
                roll_pirate(),
                (x, y, z, o),
                TempSpawn::corpse_timed(PIRATE_DESPAWN_MS),
                Some(player),
                None,
            );
        }
        false
    }
}

#[cfg(test)]
mod landmark_tests {
    use super::{
        NPC_PIRATE_BUCCANEER, NPC_PIRATE_HUNTER, NPC_PIRATE_SWASHBUCKLER, PIRATE_FIXED, roll_pirate,
    };

    #[test]
    fn rolled_pirates_are_always_one_of_the_three_types() {
        // upstream: switch (urand(0, 2)) over NPC_PIRATES_1/2/3.
        for _ in 0..10_000 {
            let entry = roll_pirate();
            assert!(
                entry == NPC_PIRATE_HUNTER
                    || entry == NPC_PIRATE_SWASHBUCKLER
                    || entry == NPC_PIRATE_BUCCANEER,
                "rolled an unexpected pirate entry {entry}"
            );
        }
    }

    #[test]
    fn the_three_fixed_ambushers_use_the_three_distinct_types() {
        // upstream: the first three SummonCreature calls use NPC_PIRATES_1/2/3 in order.
        assert_eq!(PIRATE_FIXED[0].0, NPC_PIRATE_HUNTER);
        assert_eq!(PIRATE_FIXED[1].0, NPC_PIRATE_SWASHBUCKLER);
        assert_eq!(PIRATE_FIXED[2].0, NPC_PIRATE_BUCCANEER);
    }
}
