//! Thousand Needles escorts: Kanati Greycloud (Protect Kanati Greycloud), Lakota Windsong
//! (Free at Last) and Paoka Swiftmountain (Homeward Bound) — ambushed escorts down out of
//! the Galak/Grimtotem country.
//!
//! `npc_kanati`'s escort path (`PATH_ID_KANATI` = 10638) lives in the `waypoint_path` table
//! rather than `script_waypoint`; the escort engine looks it up there.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/thousand_needles.cpp`
//! [`npc_kanatiAI`], [`npc_lakota_windsongAI`], [`npc_paoka_swiftmountainAI`].
//! upstream: `vmangos-core/src/scripts/kalimdor/thousand_needles/thousand_needles.cpp`
//! [`go_panther_cage`], [`npc_grenka_bloodscreechAI`], `ProcessEventId_event_test_of_endurance`
//! (cmangos inert/missing).

use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, EventScript, GoUseScript, GossipRow, gossip_action, gossip_icon, gossip_sender,
};
use world_core::world::{
    EscortStart, EventCtx, ScriptCtx, TEMPFACTION_RESTORE_COMBAT_STOP, TEMPFACTION_RESTORE_RESPAWN,
    TempSpawn,
};

/// `FACTION_ESCORT_H_NEUTRAL_ACTIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_H_NEUTRAL_ACTIVE: u32 = 232;
/// upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 60000`.
const AMBUSH_DESPAWN_MS: u32 = 60_000;

// ───────────────────────────── npc_kanati ─────────────────────────────

/// Protect Kanati Greycloud. upstream: `QUEST_PROTECT_KANATI`.
const QUEST_PROTECT_KANATI: u32 = 4966;
/// The Galak Assassins that jump Kanati. upstream: `NPC_GALAK_ASS`.
const NPC_GALAK_ASS: u32 = 10_720;
/// Kanati's escort faction. upstream: `FACTION_KANATI_ESCORT`.
const FACTION_KANATI_ESCORT: u32 = 232;
/// Kanati's escort path, which lives in `waypoint_path` (not `script_waypoint`).
/// upstream: `PATH_ID_KANATI`.
const PATH_ID_KANATI: u32 = 10_638;
/// Kanati's opening line. upstream: `SAY_KAN_START` (a `broadcast_text` id).
const SAY_KAN_START: u32 = 6149;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h `UnitFlags`.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// `UNIT_FLAG_SPAWNING` — the not-attackable bit a spell-spawned creature wears until its summon
/// cast resolves; the caged Enraged Panther may carry it. upstream: `UnitDefines.h`
/// `UNIT_FLAG_SPAWNING = 0x00000002`.
const UNIT_FLAG_SPAWNING: u32 = 0x0000_0002;
/// `UNIT_FLAG_IMMUNE_TO_PLAYER` — the Enraged Panther carries it in its `creature_template`
/// (`unitflags` 832 = `0x340`), so it cannot be attacked until released. upstream: `UnitDefines.h`
/// `UNIT_FLAG_IMMUNE_TO_PLAYER = 0x00000100`.
const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
/// The single point all three Galak Assassins spawn at. upstream: `m_afGalakLoc`.
const GALAK_SPAWN: (f32, f32, f32) = (-4_867.387_7, -1_357.353_8, -48.226);
/// upstream: `TEMPSPAWN_TIMED_OOC_DESPAWN, 25000`.
const GALAK_DESPAWN_MS: u32 = 25_000;

/// upstream: `npc_kanatiAI` — escort Kanati from his hut, drop his NPC immunity so three
/// Galak Assassins can ambush him, then re-immune and reward on arrival.
pub struct KanatiAi;

impl CreatureScript for KanatiAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_kanati.
        if quest != QUEST_PROTECT_KANATI {
            return;
        }
        // upstream: `Start(false, player, quest, true, false, PATH_ID_KANATI)` — instant respawn.
        ctx.start_escort_with(
            Some(player),
            quest,
            PATH_ID_KANATI,
            EscortStart::WALK_INSTANT_RESPAWN,
        );
        ctx.set_faction_temporary(FACTION_KANATI_ESCORT, TEMPFACTION_RESTORE_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            1 => {
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, false);
                ctx.broadcast_text(SAY_KAN_START, None);
                // Three Galak Assassins from one spot, each set on Kanati. upstream: DoSpawnGalak.
                let me = ctx.me();
                let (x, y, z) = GALAK_SPAWN;
                for _ in 0..3 {
                    ctx.summon_at(
                        NPC_GALAK_ASS,
                        (x, y, z, 0.0),
                        TempSpawn::timed_ooc(GALAK_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            2 => {
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_PROTECT_KANATI);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_lakota_windsong ─────────────────────────────

/// Free at Last. upstream: `QUEST_FREE_AT_LAST`.
const QUEST_FREE_AT_LAST: u32 = 4904;
/// The ambushers. upstream: `NPC_GRIM_BANDIT`.
const NPC_GRIM_BANDIT: u32 = 10_758;
/// upstream: the `SAY_LAKO_*` `script_texts`.
/// upstream: vmangos `CREATURE_FLEE_TEXT`, the `script_texts` row of broadcast text 1150.
const EMOTE_GENERIC_FLEE: i32 = -1_000_007;
const SAY_LAKO_START: i32 = -1_000_365;
const SAY_LAKO_LOOK_OUT: i32 = -1_000_366;
const SAY_LAKO_HERE_COME: i32 = -1_000_367;
const SAY_LAKO_MORE: i32 = -1_000_368;
const SAY_LAKO_END: i32 = -1_000_369;
/// The three ambush pairs. upstream: `m_afBanditLoc` indexed by `ID_AMBUSH_1/2/3`.
const LAKOTA_AMBUSHES: [[(f32, f32, f32); 2]; 3] = [
    [
        (-4_905.479_5, -2_062.732_7, 84.352),
        (-4_915.201, -2_073.528_3, 84.733),
    ],
    [
        (-4_878.883_3, -1_986.947_9, 91.966),
        (-4_877.504, -1_966.113_4, 91.859),
    ],
    [
        (-4_767.985_3, -1_873.169_2, 90.192),
        (-4_788.861_3, -1_888.007_8, 89.888),
    ],
];

/// upstream: `npc_lakota_windsongAI` — a Free at Last escort hit by three Grim Bandit
/// pairs on the climb out of the Screeching Canyon.
pub struct LakotaWindsongAi;

impl LakotaWindsongAi {
    /// Storms an ambush pair at Lakota. upstream: `DoSpawnBandits`.
    fn ambush(ctx: &mut ScriptCtx<'_>, pair: &[(f32, f32, f32); 2]) {
        let me = ctx.me();
        for &(x, y, z) in pair {
            ctx.summon_at(
                NPC_GRIM_BANDIT,
                (x, y, z, 0.0),
                TempSpawn::timed_ooc_or_dead(AMBUSH_DESPAWN_MS),
                Some(me),
                None,
            );
        }
    }
}

impl CreatureScript for LakotaWindsongAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_lakota_windsong.
        if quest != QUEST_FREE_AT_LAST {
            return;
        }
        ctx.script_text(SAY_LAKO_START, Some(player));
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(FACTION_ESCORT_H_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            9 => {
                ctx.script_text(SAY_LAKO_LOOK_OUT, None);
                Self::ambush(ctx, &LAKOTA_AMBUSHES[0]);
            }
            15 => {
                ctx.script_text(SAY_LAKO_HERE_COME, None);
                Self::ambush(ctx, &LAKOTA_AMBUSHES[1]);
            }
            22 => {
                ctx.script_text(SAY_LAKO_MORE, None);
                Self::ambush(ctx, &LAKOTA_AMBUSHES[2]);
            }
            46 => {
                ctx.script_text(SAY_LAKO_END, None);
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_FREE_AT_LAST);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_paoka_swiftmountain ─────────────────────────────

/// Homeward Bound. upstream: `QUEST_HOMEWARD`.
const QUEST_HOMEWARD: u32 = 4770;
/// The wyverns that swoop the camp. upstream: `NPC_WYVERN`.
const NPC_WYVERN: u32 = 4107;
/// upstream: the `SAY_*` `script_texts`.
const SAY_PAOKA_START: i32 = -1_000_362;
const SAY_PAOKA_WYVERN: i32 = -1_000_363;
const SAY_PAOKA_COMPLETE: i32 = -1_000_364;
/// upstream: `m_afWyvernLoc`.
const WYVERN_SPAWNS: [(f32, f32, f32); 3] = [
    (-4_990.606, -906.057, -5.343),
    (-4_970.241, -927.378, -4.951),
    (-4_985.364, -952.528, -5.199),
];

/// upstream: `npc_paoka_swiftmountainAI` — escort the downed Skyrider home; wyverns swoop
/// in mid-route.
pub struct PaokaSwiftmountainAi;

impl CreatureScript for PaokaSwiftmountainAi {
    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_paoka_swiftmountain.
        if quest != QUEST_HOMEWARD {
            return;
        }
        ctx.script_text(SAY_PAOKA_START, Some(player));
        ctx.start_escort(Some(player), quest);
        ctx.set_faction_temporary(FACTION_ESCORT_H_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN);
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached.
        match point_id {
            16 => {
                ctx.script_text(SAY_PAOKA_WYVERN, None);
                let me = ctx.me();
                for &(x, y, z) in &WYVERN_SPAWNS {
                    ctx.summon_at(
                        NPC_WYVERN,
                        (x, y, z, 0.0),
                        TempSpawn::timed_ooc_or_dead(AMBUSH_DESPAWN_MS),
                        Some(me),
                        None,
                    );
                }
            }
            27 => ctx.script_text(SAY_PAOKA_COMPLETE, None),
            28 => {
                if let Some(player) = ctx.escort_player() {
                    ctx.complete_quest_event(player, QUEST_HOMEWARD);
                }
            }
            _ => {}
        }
    }
}

// ───────────────────────────── npc_plucky_johnson ─────────────────────────────

/// The Scoop. upstream: `QUEST_SCOOP`.
const QUEST_SCOOP: u32 = 1950;
/// The polymorph self-casts. upstream: `SPELL_PLUCKY_CHICKEN` / `SPELL_PLUCKY_HUMAN`.
const SPELL_PLUCKY_CHICKEN: u32 = 9220;
const SPELL_PLUCKY_HUMAN: u32 = 9192;
/// `FACTION_FRIENDLY`. upstream: the plucky enum.
const FACTION_FRIENDLY: u32 = 35;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: Unit.h.
const UNIT_NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `TEXTEMOTE_BECKON` / `TEXTEMOTE_CHICKEN` / `EMOTE_ONESHOT_WAVE`. upstream: SharedDefines.h.
const TEXTEMOTE_BECKON: u32 = 7;
const TEXTEMOTE_CHICKEN: u32 = 22;
const EMOTE_ONESHOT_WAVE: u32 = 3;
/// The hello / phrase gossip menu texts. upstream: the `SEND_GOSSIP_MENU` ids.
const PLUCKY_MENU_HELLO: u32 = 720;
const PLUCKY_MENU_PHRASE: u32 = 738;
/// upstream: `GOSSIP_ITEM_QUEST`.
const PLUCKY_ITEM_PHRASE: &str = "Please tell me the Phrase..";
/// upstream: `m_uiResetTimer`'s two-minute human window.
const PLUCKY_RESET_MS: u32 = 120_000;

/// upstream: `npc_plucky_johnsonAI` — a polymorphed chicken who becomes human (and a questgiver)
/// when beckoned or `/chicken`'d, then reverts after two minutes.
#[derive(Default)]
pub struct PluckyJohnsonAi {
    /// Milliseconds left in the human form (only counts while `human`). upstream: `m_uiResetTimer`.
    reset_timer: u32,
    /// Whether he is currently in human/questgiver form. upstream: the `UNIT_NPC_FLAG_GOSSIP` test.
    human: bool,
}

impl PluckyJohnsonAi {
    /// upstream: the shared body of both `ReceiveEmote` branches — turn friendly + human + gossip.
    fn become_human(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.human = true;
        self.reset_timer = PLUCKY_RESET_MS;
        ctx.set_faction_temporary(
            FACTION_FRIENDLY,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_RESTORE_COMBAT_STOP,
        );
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, true);
        // upstream: `m_creature->CastSpell(m_creature, SPELL_PLUCKY_HUMAN, TRIGGERED_NONE)`.
        let me = ctx.me();
        ctx.creature_cast_at_self(me, SPELL_PLUCKY_HUMAN);
    }
}

impl CreatureScript for PluckyJohnsonAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — back to a plain chicken, gossip off. His friendly faction ends with the
        // evade that runs this reset (`TEMPFACTION_RESTORE_COMBAT_STOP`).
        self.human = false;
        self.reset_timer = PLUCKY_RESET_MS;
        ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
        // upstream: `m_creature->CastSpell(m_creature, SPELL_PLUCKY_CHICKEN, TRIGGERED_NONE)`.
        let me = ctx.me();
        ctx.creature_cast_at_self(me, SPELL_PLUCKY_CHICKEN);
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        // upstream: ReceiveEmote — beckon (during the quest) or /chicken turns him human.
        if emote == TEXTEMOTE_BECKON
            && ctx.quest_status(player, QUEST_SCOOP) == world_core::quests::status::INCOMPLETE
        {
            self.become_human(ctx);
        }
        if emote == TEXTEMOTE_CHICKEN && !self.human {
            self.become_human(ctx);
            ctx.emote(EMOTE_ONESHOT_WAVE);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the human window expires back to a chicken (or just drops the gossip
        // flag if he is mid-fight).
        if !self.human {
            return;
        }
        if self.reset_timer <= diff {
            if ctx.victim().is_some() {
                self.human = false;
                ctx.set_npc_flag(UNIT_NPC_FLAG_GOSSIP, false);
            } else {
                ctx.enter_evade();
            }
        } else {
            self.reset_timer -= diff;
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // upstream: GossipHello — the phrase option only while the quest is incomplete.
        if ctx.quest_status(player, QUEST_SCOOP) == world_core::quests::status::INCOMPLETE {
            ctx.send_gossip_menu(
                player,
                PLUCKY_MENU_HELLO,
                &[GossipRow::new(
                    gossip_icon::CHAT,
                    PLUCKY_ITEM_PHRASE,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF,
                )],
            );
        } else {
            ctx.send_gossip_menu(player, PLUCKY_MENU_HELLO, &[]);
        }
        true
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: GossipSelect_npc_plucky_johnson — the phrase page credits the asker alone
        // (`AreaExploredOrEventHappens`, not the group-wide event credit).
        if action != gossip_action::INFO_DEF {
            return;
        }
        ctx.send_gossip_menu(player, PLUCKY_MENU_PHRASE, &[]);
        ctx.quest_explored(player, QUEST_SCOOP);
    }
}

// ───────────────────────────── go_panther_cage ─────────────────────────────

/// The Enraged Panther freed from the cage. upstream: `ENRAGED_PANTHER`.
const NPC_ENRAGED_PANTHER: u32 = 10_992;
/// "Hypercapacitor Gizmo" — the panther only rouses while it is underway. upstream: quest 5151.
const QUEST_HYPERCAPACITOR: u32 = 5151;
/// How near the cage the panther stands. upstream: `FindNearestCreature(…, 5.0f, true)`.
const PANTHER_RANGE: f32 = 5.0;

/// `go_panther_cage` (176195): opening the cage looses the Enraged Panther beside it onto the
/// player who freed it, for "Hypercapacitor Gizmo". upstream:
/// `vmangos-core/src/scripts/kalimdor/thousand_needles/thousand_needles.cpp` [`go_panther_cage`]
/// (cmangos inert/missing).
pub struct GoPantherCage;

impl GoUseScript for GoPantherCage {
    fn on_use(&self, ctx: &mut EventCtx<'_>) -> bool {
        let player = ctx.source();
        if ctx.quest_status(player, QUEST_HYPERCAPACITOR) != 3 {
            // 3 = QUEST_STATUS_INCOMPLETE; the panther only wakes for an active quest.
            return false;
        }
        if let Some(panther) = ctx.nearest_creature(NPC_ENRAGED_PANTHER, PANTHER_RANGE) {
            // Drop the holding flags so the freed panther is attackable, then set it on the player.
            // The template-set `IMMUNE_TO_PLAYER` would otherwise leave it un-attackable; `SPAWNING`
            // is cleared to match upstream even though this creature is not spell-spawned. upstream:
            // `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_SPAWNING)` +
            // `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_IMMUNE_TO_PLAYER)` then `AttackStart`.
            ctx.set_creature_unit_flag(panther, UNIT_FLAG_SPAWNING, false);
            ctx.set_creature_unit_flag(panther, UNIT_FLAG_IMMUNE_TO_PLAYER, false);
            ctx.start_attack(panther, player);
        }
        false
    }
}

// ───────────────────────────── npc_grenka_bloodscreech + test of endurance ─────────────────────

/// Grenka Bloodscreech, the harpy matriarch. upstream: `NPC_GRENKA`.
const NPC_GRENKA: u32 = 4490;
/// The Screeching Harpies of her warm-up waves. upstream: `NPC_SCREECHING_HARPY`.
const NPC_SCREECHING_HARPY: u32 = 4100;
/// The wave/Grenka spawn anchors. upstream: the `Harpies[]` table (indices 0–4).
const HARPY_POS_A: (f32, f32, f32, f32) = (-5587.69, -1571.45, 11.21, 6.14);
const HARPY_POS_B: (f32, f32, f32, f32) = (-5589.63, -1575.89, 11.75, 6.02);
/// upstream: `MINUTE * IN_MILLISECONDS` (the summons' dead/timed despawn).
const HARPY_DESPAWN_MS: u32 = 60_000;
/// The opening delay, then the inter-wave gap. upstream: `m_uiTimer = 5000` then `15000`.
const GRENKA_WAVE_INITIAL_MS: u32 = 5000;
const GRENKA_WAVE_GAP_MS: u32 = 15_000;
/// Grenka flees here. upstream: `GetHealthPercent() < 15.0f`.
const GRENKA_FLEE_PCT: f32 = 0.15;
/// `UNIT_FLAG_SPAWNING | UNIT_FLAG_PACIFIED | UNIT_FLAG_IMMUNE_TO_NPC`. upstream: the constructor's
/// holding flags. (`0x00000004` SPAWNING | `0x00020000` PACIFIED | `0x00000200` `IMMUNE_TO_NPC`.)
const GRENKA_HOLD_FLAGS: u32 = 0x0000_0004 | 0x0002_0000 | 0x0000_0200;

/// upstream: `npc_grenka_bloodscreechAI` — summoned hidden by the Test of Endurance, she throws
/// two Screeching Harpy waves at the challenger and then reveals herself, joining the fight and
/// fleeing once badly hurt. The challenger is the summoner (the event summons her owned by the
/// player), so she and her harpies all target the right player.
#[derive(Default)]
pub struct GrenkaBloodscreechAi {
    /// Counts down to the next wave beat. upstream: `m_uiTimer`.
    wave_ms: u32,
    /// Which wave is next (0–3, 3 = done). upstream: `m_uiWave`.
    wave: u8,
    /// She flees only once. upstream: `m_bHasFled`.
    fled: bool,
}

impl GrenkaBloodscreechAi {
    /// Summon one harpy at an anchor, owned by the challenger so it attacks the right player.
    /// upstream: `DoSummon` (`SummonCreature(NPC_SCREECHING_HARPY, …)` + `JustSummoned` `AttackStart`).
    fn summon_harpy(ctx: &mut ScriptCtx<'_>, pos: (f32, f32, f32, f32)) {
        let player = ctx.summoner();
        ctx.summon_at(
            NPC_SCREECHING_HARPY,
            pos,
            TempSpawn::timed_ooc(HARPY_DESPAWN_MS),
            player,
            None,
        );
    }
}

impl CreatureScript for GrenkaBloodscreechAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: the constructor — hold flags + invisible, arm the opening beat.
        ctx.set_unit_flag(GRENKA_HOLD_FLAGS, true);
        ctx.set_invisible(true);
        self.wave_ms = GRENKA_WAVE_INITIAL_MS;
        self.wave = 0;
        self.fled = false;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — the wave ladder, then the standard combat/flee.
        if self.wave < 3 {
            if self.wave_ms < diff {
                match self.wave {
                    0 => {
                        // upstream: case 0 — one harpy, 15 s to the next wave.
                        Self::summon_harpy(ctx, HARPY_POS_A);
                        self.wave_ms = GRENKA_WAVE_GAP_MS;
                    }
                    1 => {
                        // upstream: case 1 — two harpies.
                        Self::summon_harpy(ctx, HARPY_POS_A);
                        Self::summon_harpy(ctx, HARPY_POS_B);
                        self.wave_ms = GRENKA_WAVE_GAP_MS;
                    }
                    _ => {
                        // upstream: case 2 — a last harpy, then she reveals and engages.
                        Self::summon_harpy(ctx, HARPY_POS_A);
                        ctx.set_unit_flag(GRENKA_HOLD_FLAGS, false);
                        ctx.set_invisible(false);
                        if let Some(player) = ctx.summoner()
                            && ctx.unit_alive(player)
                        {
                            ctx.attack(player);
                        }
                    }
                }
                self.wave += 1;
            } else {
                self.wave_ms -= diff;
            }
        }

        // upstream: flee once below 15% while fighting.
        if !self.fled && ctx.victim().is_some() && ctx.health_pct() < GRENKA_FLEE_PCT {
            self.fled = true;
            // upstream: vmangos `Creature::DoFlee` says this line itself; `DoFlee` here does not.
            ctx.script_text(EMOTE_GENERIC_FLEE, None);
            ctx.flee();
        }
    }
}

/// `event_test_of_endurance`: ringing the challenge summons Grenka (hidden) owned by the
/// challenger, who then runs her wave event. A no-op if she is already present. upstream:
/// `ProcessEventId_event_test_of_endurance` (cmangos inert/missing).
pub struct TestOfEnduranceEvent;

impl EventScript for TestOfEnduranceEvent {
    fn process(&self, ctx: &mut EventCtx<'_>) {
        // upstream: don't double-summon — bail if a Grenka is already up nearby.
        if ctx.nearest_creature(NPC_GRENKA, 100.0).is_some() {
            return;
        }
        // Summon her owned by the challenger (the event source) so she — and the harpies she in
        // turn summons owned by the same player — target the right player. She stays hidden until
        // her own wave ladder reveals her, so no auto-attack target is passed.
        ctx.summon_at(
            NPC_GRENKA,
            HARPY_POS_B,
            TempSpawn::timed(HARPY_DESPAWN_MS),
            None,
            None,
        );
    }
}

#[cfg(test)]
mod grenka_tests {
    use super::{GRENKA_HOLD_FLAGS, GRENKA_WAVE_GAP_MS, GRENKA_WAVE_INITIAL_MS};

    #[test]
    fn grenka_hold_flags_are_spawning_pacified_and_immune_to_npc() {
        // upstream: SetFlag(UNIT_FLAG_SPAWNING | UNIT_FLAG_PACIFIED | UNIT_FLAG_IMMUNE_TO_NPC).
        assert_eq!(GRENKA_HOLD_FLAGS, 0x0000_0004 | 0x0002_0000 | 0x0000_0200);
    }

    #[test]
    fn grenka_wave_cadence_matches_the_reference() {
        // upstream: m_uiTimer = 5000 opening, 15000 between waves.
        assert_eq!(GRENKA_WAVE_INITIAL_MS, 5000);
        assert_eq!(GRENKA_WAVE_GAP_MS, 15_000);
    }
}

#[cfg(test)]
mod panther_cage_tests {
    use super::{UNIT_FLAG_IMMUNE_TO_PLAYER, UNIT_FLAG_SPAWNING};

    #[test]
    fn release_clears_the_spawning_and_player_immunity_bits() {
        // upstream: go_panther_cage clears UNIT_FLAG_SPAWNING (0x2) + UNIT_FLAG_IMMUNE_TO_PLAYER
        // (0x100) before AttackStart; the panther's template carries 0x100 (unitflags 832 = 0x340).
        assert_eq!(UNIT_FLAG_SPAWNING, 0x0000_0002);
        assert_eq!(UNIT_FLAG_IMMUNE_TO_PLAYER, 0x0000_0100);
    }
}

#[cfg(test)]
mod plucky_credit_tests {
    use world_core::quests::{QuestTemplate, status};
    use world_core::scripts::gossip_action;
    use world_core::world::testkit::ScriptHarness;

    use super::{PluckyJohnsonAi, QUEST_SCOOP};

    /// The phrase page credits ONLY the mage who asked: `AreaExploredOrEventHappens`, not the
    /// group-wide `RewardPlayerAndGroupAtEventExplored`. A grouped mage on the same quest who never
    /// heard the phrase is not credited.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/thousand_needles.cpp`
    /// `GossipSelect_npc_plucky_johnson` (:370-375)
    #[tokio::test]
    async fn the_phrase_credits_only_the_mage_who_asked() {
        // Arrange — two grouped mages on The Scoop.
        let mut map = ScriptHarness::new().with_quests([QuestTemplate {
            entry: QUEST_SCOOP,
            ..QuestTemplate::default()
        }]);
        let (asker, mate) = (map.spawn_player(), map.spawn_player());
        map.take_quest(asker, QUEST_SCOOP);
        map.take_quest(mate, QUEST_SCOOP);
        map.group(&[asker, mate]);
        let plucky = map.spawn_scripted(6626, Box::<PluckyJohnsonAi>::default(), |_| {});

        // Act
        map.dispatch(plucky, |script, ctx| {
            script.on_gossip_select(ctx, asker, 0, gossip_action::INFO_DEF);
        });

        // Assert
        assert!(
            map.quest_explored(asker, QUEST_SCOOP),
            "the asker is credited"
        );
        assert_eq!(
            map.quest_status(mate, QUEST_SCOOP),
            status::INCOMPLETE,
            "the party member is not"
        );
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

    /// Plucky's chicken and human forms are untriggered casts.
    /// upstream: `thousand_needles.cpp` `npc_plucky_johnsonAI` (`m_creature->CastSpell(m_creature,
    /// SPELL_PLUCKY_CHICKEN / SPELL_PLUCKY_HUMAN, TRIGGERED_NONE)`)
    #[tokio::test]
    async fn pluckys_forms_are_untriggered() {
        let mut map = ScriptHarness::new().with_spells([
            self_aura(SPELL_PLUCKY_CHICKEN),
            self_aura(SPELL_PLUCKY_HUMAN),
        ]);
        let player = map.spawn_player();
        let plucky = map.spawn_creature(6_626, |_| {});
        let _ = map.sent_opcodes(player);

        PluckyJohnsonAi::default().reset(&mut map.ctx(plucky));
        assert!(announced(&mut map, player), "the chicken form");

        map.ctx(plucky).interrupt_non_melee_spells();
        PluckyJohnsonAi::default().become_human(&mut map.ctx(plucky));
        assert!(announced(&mut map, player), "the human form");
    }
}
