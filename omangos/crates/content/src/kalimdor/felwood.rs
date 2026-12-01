//! Felwood scripts: Arei (the corrupted ancient spirit escorted to the edge of Ashenvale,
//! where it is purified — "The Ancient Spirit"), Captured Arko'narin (the caged night elf walked out
//! of Jaedenar for "Rescue From Jaedenar") and the Corrupted Saber kitten ("A Husband's
//! Last Battle" / "Corrupted Sabertooth" 4506 — Winna's quest companion). Plus the two
//! Cenarion-beacon ooze tappers (Cursed/Tainted Ooze, despawned by their capture-jar spell).
//! Curse of the Bleakheart is not here: upstream ticks it in the core `Aura::PeriodicDummyTick`.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/felwood.cpp`
//! [`npc_areiAI`], [`npc_kittenAI`], [`npc_captured_arkonarinAI`], [`CorruptedSaberVisual`].
//! upstream: `vmangos-core/src/scripts/kalimdor/felwood/felwood.cpp`
//! [`npc_cursed_oozeAI`], [`npc_tainted_oozeAI`]
//! (cmangos inert/missing).

use rand::Rng;
use rand::seq::IndexedRandom;
use shared::ObjectGuid;
use world_core::scripts::{
    CreatureScript, GameObjectScript, GossipRow, SpellScript, gossip_action, gossip_icon,
    gossip_sender,
};
use world_core::world::{
    EscortStart, GoSpawnCtx, ScriptCtx, TEMPFACTION_RESTORE_RESPAWN,
    TEMPFACTION_TOGGLE_IMMUNE_TO_NPC, TempSpawn,
};

/// The Ancient Spirit. upstream: `QUEST_ID_ANCIENT_SPIRIT`.
const QUEST_ANCIENT_SPIRIT: u32 = 4261;
/// upstream: the `SAY_*` `script_texts`.
const SAY_AREI_ESCORT_START: i32 = -1_001_159;
const SAY_ATTACK_IRONTREE: i32 = -1_001_160;
const SAY_ATTACK_TOXIC_HORROR: i32 = -1_001_161;
const SAY_EXIT_WOODS: i32 = -1_001_162;
const SAY_CLEAR_PATH: i32 = -1_001_163;
const SAY_ASHENVALE: i32 = -1_001_164;
const SAY_TRANSFORM: i32 = -1_001_165;
const SAY_LIFT_CURSE: i32 = -1_001_166;
const SAY_AREI_ESCORT_COMPLETE: i32 = -1_001_167;
/// upstream: `SPELL_WITHER_STRIKE` / `SPELL_AREI_TRANSFORM`.
const SPELL_WITHER_STRIKE: u32 = 5337;
const SPELL_AREI_TRANSFORM: u32 = 14_888;
/// The Irontree adds that ambush the clearing / the Toxic Horror. upstream: `NPC_*`.
const NPC_TOXIC_HORROR: u32 = 7132;
const NPC_IRONTREE_WANDERER: u32 = 7138;
const NPC_IRONTREE_STOMPER: u32 = 7139;
/// `FACTION_ESCORT_N_NEUTRAL_PASSIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_N_NEUTRAL_PASSIVE: u32 = 113;
/// upstream: `TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 60000`.
const IRONTREE_DESPAWN_MS: u32 = 60_000;
/// The three Irontree summon points at waypoint 37. upstream: the `WaypointReached(37)` summons.
const IRONTREE_SPAWNS: [(u32, f32, f32, f32); 3] = [
    (NPC_IRONTREE_STOMPER, 6573.321, -1195.213, 442.489),
    (NPC_IRONTREE_WANDERER, 6573.24, -1213.475, 443.643),
    (NPC_IRONTREE_WANDERER, 6583.354, -1209.811, 444.769),
];
/// The despawn delay after the purification. upstream: `ForcedDespawn(10000)`.
const AREI_DESPAWN_MS: u32 = 10_000;

/// One of the Wither Strike timer bounds. upstream: `urand(1000, 4000)` then `urand(3000, 6000)`.
fn wither_initial() -> u32 {
    rand::rng().random_range(1_000..=4_000)
}
fn wither_subsequent() -> u32 {
    rand::rng().random_range(3_000..=6_000)
}

/// upstream: `npc_areiAI` — a fighting `DialogueHelper` escort: Arei (a corrupted treant
/// spirit) is led to the Ashenvale border, fights an Irontree ambush at the clearing, then
/// plays the purification epilogue (transform + reward). The epilogue's five steps are the
/// upstream `aEpilogDialogue` entries.
#[derive(Default)]
pub struct AreiAi {
    /// Wither Strike countdown while fighting. upstream: `m_uiWitherStrikeTimer`.
    wither_ms: u32,
    /// The Irontree aggro line played once. upstream: `m_bAggroIrontree`.
    aggro_irontree: bool,
    /// The Toxic Horror aggro line played once. upstream: `m_bAggroHorror`.
    aggro_horror: bool,
    /// Live Irontree adds. upstream: `m_lSummonsGuids`.
    adds_alive: u8,
    /// The epilogue dialogue position (0 = not running). upstream: the `DialogueHelper` state.
    epilogue: u32,
    /// Counts down to the next epilogue step.
    epilogue_ms: u32,
}

impl CreatureScript for AreiAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset / the constructor flags.
        self.wither_ms = wither_initial();
        self.aggro_irontree = false;
        self.aggro_horror = false;
        self.adds_alive = 0;
        self.epilogue = 0;
        self.epilogue_ms = 0;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: Aggro — one-time lines for the Irontree and the Toxic Horror.
        let entry = ctx.unit_entry(who);
        if (entry == NPC_IRONTREE_WANDERER || entry == NPC_IRONTREE_STOMPER) && !self.aggro_irontree
        {
            ctx.script_text(SAY_ATTACK_IRONTREE, None);
            self.aggro_irontree = true;
        } else if entry == NPC_TOXIC_HORROR && !self.aggro_horror {
            if let Some(player) = ctx.escort_player() {
                ctx.script_text(SAY_ATTACK_TOXIC_HORROR, Some(player));
            }
            self.aggro_horror = true;
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept → SendAIEvent(START_ESCORT).
        if quest != QUEST_ANCIENT_SPIRIT {
            return;
        }
        ctx.script_text(SAY_AREI_ESCORT_START, Some(player));
        // upstream: `Start(true, invoker, quest)` — Arei runs.
        ctx.start_escort_with(Some(player), quest, 0, EscortStart::RUN);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_NEUTRAL_PASSIVE,
            TEMPFACTION_RESTORE_RESPAWN,
        );
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: WaypointReached(37) — pause and summon the Irontree ambush.
        if point_id == 37 {
            ctx.set_escort_paused(true);
            let me = ctx.me();
            for &(entry, x, y, z) in &IRONTREE_SPAWNS {
                ctx.summon_at(
                    entry,
                    (x, y, z, 0.0),
                    TempSpawn::timed_ooc_or_dead(IRONTREE_DESPAWN_MS),
                    Some(me),
                    None,
                );
            }
        }
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, entry: u32) {
        // upstream: JustSummoned — the Stomper announces the ambush; all adds attack.
        if entry == NPC_IRONTREE_STOMPER {
            ctx.creature_text(summon, SAY_EXIT_WOODS, Some(ctx.me()));
        }
        self.adds_alive += 1;
    }

    fn on_summon_died(&mut self, _ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: SummonedCreatureJustDied — the cleared clearing starts the epilogue.
        self.adds_alive = self.adds_alive.saturating_sub(1);
        if self.adds_alive == 0 && self.epilogue == 0 {
            self.epilogue = 1;
            self.epilogue_ms = 1;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // The purification epilogue (upstream's aEpilogDialogue), runs out of combat.
        if self.epilogue != 0 && ctx.victim().is_none() {
            if self.epilogue_ms > diff {
                self.epilogue_ms -= diff;
            } else {
                let player = ctx.escort_player();
                match self.epilogue {
                    1 => {
                        ctx.script_text(SAY_CLEAR_PATH, None);
                        self.epilogue_ms = 4000;
                    }
                    2 => {
                        if let Some(p) = player {
                            ctx.script_text(SAY_ASHENVALE, Some(p));
                        }
                        self.epilogue_ms = 5000;
                    }
                    3 => {
                        ctx.script_text(SAY_TRANSFORM, None);
                        self.epilogue_ms = 3000;
                    }
                    4 => {
                        let me = ctx.me();
                        ctx.cast(me, SPELL_AREI_TRANSFORM);
                        if let Some(p) = player {
                            ctx.script_text(SAY_LIFT_CURSE, Some(p));
                        }
                        self.epilogue_ms = 7000;
                    }
                    _ => {
                        if let Some(p) = player {
                            ctx.script_text(SAY_AREI_ESCORT_COMPLETE, Some(p));
                            ctx.complete_quest_event(p, QUEST_ANCIENT_SPIRIT);
                        }
                        ctx.despawn_after(AREI_DESPAWN_MS);
                        self.epilogue = 0;
                        return;
                    }
                }
                self.epilogue += 1;
            }
        }
        // Wither Strike while fighting. upstream: UpdateEscortAI's combat block.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if self.wither_ms < diff {
            if ctx.cast(victim, SPELL_WITHER_STRIKE) {
                self.wither_ms = wither_subsequent();
            }
        } else {
            self.wither_ms -= diff;
        }
    }
}

// ───────────────────────────── npc_kitten ─────────────────────────────

/// upstream: the `npc_kitten` enum.
const QUEST_CORRUPT_SABER: u32 = 4506;
const NPC_WINNA: u32 = 9996;
const NPC_CORRUPT_SABER: u32 = 10_042;
const SPELL_CORRUPT_SABER_VISUAL: u32 = 16_510;
/// `EMOTE_SAB_*` `script_texts`. upstream: the `npc_kitten` enum.
const EMOTE_SAB_JUMP: i32 = -1_000_541;
const EMOTE_SAB_FOLLOW: i32 = -1_000_542;
/// `UNIT_NPC_FLAG_GOSSIP`. upstream: SharedDefines.h.
const NPC_FLAG_GOSSIP: u32 = 0x0000_0001;
/// `INTERACTION_DISTANCE`. upstream: ObjectDefines.h.
const INTERACTION_DISTANCE: f32 = 5.0;
/// The moonwell pause before the kitten reveals itself. upstream: `m_uiMoonwellCooldown`.
const MOONWELL_COOLDOWN_MS: u32 = 7500;
/// The single release row. upstream: `GOSSIP_ITEM_RELEASE`.
const GOSSIP_ITEM_RELEASE: &str = "I want to release the corrupted saber to Winna.";

/// upstream: `npc_kittenAI` — Winna's kitten: summoned as the player's guardian, it pauses at
/// the moonwell, reveals its corrupted form, then follows the player to Winna for release.
#[derive(Default)]
pub struct KittenAi {
    /// One-shot guard so the owner-follow intro only runs on the first spawn.
    started: bool,
    /// The moonwell reveal countdown while paused (0 once revealed). upstream: the timer.
    moonwell_ms: u32,
    /// Whether the release gossip flag has been raised near Winna.
    gossip_ready: bool,
}

impl CreatureScript for KittenAi {
    /// upstream: `npc_kittenAI::MoveInLineOfSight`, which never chains to `FollowerAI`'s.
    fn sees_for_itself(&self) -> bool {
        true
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // Only a player-owned summon runs the companion intro. upstream: the ctor's
        // `GetOwner()->GetTypeId() == TYPEID_PLAYER` gate.
        if self.started {
            return;
        }
        let Some(owner) = ctx.owner().filter(|o| o.is_player()) else {
            return;
        };
        self.started = true;
        self.moonwell_ms = MOONWELL_COOLDOWN_MS;
        ctx.start_follow_quest(owner, 0, 0);
        ctx.set_follow_paused(true);
        ctx.script_text(EMOTE_SAB_JUMP, None);
    }

    /// Watch for Winna so the release option can appear. upstream: the `MoveInLineOfSight` gate.
    fn reacts_to_sight(&self) -> bool {
        self.started && !self.gossip_ready
    }

    fn move_in_line_of_sight(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        if self.gossip_ready
            || ctx.victim().is_some()
            || !ctx.is_following()
            || who.entry() != NPC_WINNA
        {
            return;
        }
        if ctx.within_dist(who, INTERACTION_DISTANCE) {
            ctx.set_npc_flag(NPC_FLAG_GOSSIP, true);
            self.gossip_ready = true;
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // In combat the engine drives the melee; the reveal only ticks while idle and paused.
        if ctx.victim().is_some() || self.moonwell_ms == 0 {
            return;
        }
        if self.moonwell_ms <= diff {
            // Reveal the corruption (the spell script morphs 9937 → 10042) and start following.
            let me = ctx.me();
            ctx.cast(me, SPELL_CORRUPT_SABER_VISUAL);
            ctx.set_follow_paused(false);
            self.moonwell_ms = 0;
        } else {
            self.moonwell_ms -= diff;
        }
    }

    fn on_gossip_hello(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid) -> bool {
        // The release row shows only with the quest underway and Winna at hand. upstream:
        // `GossipHello_npc_corrupt_saber` (folded in — the morph keeps this AI, so it owns the
        // gossip the C++ binds to entry 10042).
        if ctx.quest_incomplete(player, QUEST_CORRUPT_SABER)
            && ctx
                .nearest_creature(NPC_WINNA, INTERACTION_DISTANCE)
                .is_some()
        {
            ctx.send_gossip_menu(
                player,
                0,
                &[GossipRow::new(
                    gossip_icon::CHAT,
                    GOSSIP_ITEM_RELEASE,
                    gossip_sender::MAIN,
                    gossip_action::INFO_DEF + 1,
                )],
            );
            return true;
        }
        false
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut ScriptCtx<'_>,
        player: ObjectGuid,
        _sender: u32,
        action: u32,
    ) {
        // upstream: `GossipSelect_npc_corrupt_saber` — release to Winna, finish the quest. The
        // close is upstream's own `CLOSE_GOSSIP_MENU()`, inside the matched arm; the engine no
        // longer closes for anyone.
        if action != gossip_action::INFO_DEF + 1 {
            return;
        }
        ctx.close_gossip(player);
        ctx.set_follow_complete(false);
        // The releasing player alone: `AreaExploredOrEventHappens`.
        ctx.quest_explored(player, QUEST_CORRUPT_SABER);
    }
}

/// upstream: `CorruptedSaberVisual` (spell 16510) — the kitten's reveal: a partial morph to the
/// Corrupted Saber (entry/model/name) keeping the live AI, and a follow emote to the owner.
pub struct CorruptedSaberVisual;

impl SpellScript for CorruptedSaberVisual {
    fn on_effect(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid) {
        // `ctx.me()` is the target kitten. `morph` keeps the guid (and so the bound AI), which
        // is exactly why the C++ avoids `UpdateEntry` here.
        let me = ctx.me();
        let owner = ctx.owner();
        ctx.morph(NPC_CORRUPT_SABER);
        ctx.creature_text(me, EMOTE_SAB_FOLLOW, owner);
    }
}

// ───────────────────────────── npc_cursed_ooze / npc_tainted_ooze ─────────────────────────────

/// The corruption an ooze pulses while fought. upstream: `SPELL_CURSED` / `SPELL_TAINTED`.
const SPELL_CURSED: u32 = 13_483;
const SPELL_TAINTED: u32 = 3335;
/// The capture-jar spells that bottle each ooze for the Cenarion beacon quests. upstream:
/// `SPELL_QUEST_CURSED_JAR` / `SPELL_QUEST_TAINTED_JAR`.
const SPELL_QUEST_CURSED_JAR: u32 = 15_698;
const SPELL_QUEST_TAINTED_JAR: u32 = 15_699;
/// upstream: `SpellTimer = 3000` initial, `60000` after a cast.
const OOZE_PULSE_INITIAL_MS: u32 = 3000;
const OOZE_PULSE_SUBSEQUENT_MS: u32 = 60_000;

/// upstream: `npc_cursed_oozeAI` / `npc_tainted_oozeAI` — an aggressive ooze that pulses its
/// corruption on the tank, then despawns the instant its matching capture jar lands. The two
/// share one AI parameterised by their corruption spell and capture-jar spell. upstream: the two
/// near-identical structs (the only difference is the spell pair).
pub struct CursedOozeAi {
    /// The corruption this ooze self-casts in combat.
    pulse_spell: u32,
    /// The capture jar that bottles (despawns) it.
    jar_spell: u32,
    /// Counts down to the next pulse. upstream: `SpellTimer`.
    pulse_ms: u32,
}

impl CursedOozeAi {
    /// The Cursed Ooze (7086) variant. upstream: `npc_cursed_ooze`.
    #[must_use]
    pub fn cursed() -> Self {
        Self {
            pulse_spell: SPELL_CURSED,
            jar_spell: SPELL_QUEST_CURSED_JAR,
            pulse_ms: OOZE_PULSE_INITIAL_MS,
        }
    }

    /// The Tainted Ooze (7092) variant. upstream: `npc_tainted_ooze`.
    #[must_use]
    pub fn tainted() -> Self {
        Self {
            pulse_spell: SPELL_TAINTED,
            jar_spell: SPELL_QUEST_TAINTED_JAR,
            pulse_ms: OOZE_PULSE_INITIAL_MS,
        }
    }
}

impl CreatureScript for CursedOozeAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — re-arm the pulse.
        self.pulse_ms = OOZE_PULSE_INITIAL_MS;
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — the capture jar bottles the ooze, so it leaves the world.
        if spell == self.jar_spell {
            ctx.despawn();
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — pulse the corruption on the current victim, then melee.
        if ctx.victim().is_none() {
            return;
        }
        if self.pulse_ms < diff {
            let me = ctx.me();
            if ctx.cast(me, self.pulse_spell) {
                self.pulse_ms = OOZE_PULSE_SUBSEQUENT_MS;
            }
        } else {
            self.pulse_ms -= diff;
        }
    }
}

// ───────────────────────────── go_corrupted_plant ─────────────────────────────

/// The cleansed-variant gameobject lifetime — it stands for 25 minutes, then self-despawns, by
/// which point the corrupted prop has returned on its own `gameobject.spawntimesecs` respawn.
/// upstream: `go_corrupted_plantAI::CLEANSED_PLANT_RESPAWN_TIMER` (`25 * 60`).
const CLEANSED_PLANT_RESPAWN_SECS: u32 = 25 * 60;

/// `go_corrupted_plant`: a corrupted Felwood plant (Night Dragon / Songflower / Whipper Root /
/// Windblossom) that, when its cleansing quest is turned in at it, summons its cleansed twin in
/// place and despawns itself — the cleansed prop stands for 25 minutes while the corrupted plant
/// returns on its own spawn timer.
///
/// The corrupted→cleansed pairing is per-entry data (the upstream `aPlantSpawns` table), so each
/// corrupted entry binds its own instance carrying its `cleansed` twin — mirroring how
/// `go_dragon_head` binds one instance per trophy. The upstream `QuestRewarded` callback does not
/// filter on the quest id (the corrupted plants host many per-plant cleansing quests, e.g. 4115 /
/// 4117 / 4119 / 4446–4467; not the 4101/4102 Cenarion-beacon turn-ins, which happen elsewhere), so
/// the swap fires on any quest rewarded at the plant.
///
/// upstream: vmangos-core/src/scripts/kalimdor/felwood/felwood.cpp [`go_corrupted_plant`]
/// (cmangos inert/missing).
pub struct GoCorruptedPlant {
    /// The cleansed-variant gameobject entry to raise in this plant's place. upstream:
    /// `go_corrupted_plantAI::cleansedEntry` (the second column of `aPlantSpawns`).
    pub cleansed: u32,
}

impl GameObjectScript for GoCorruptedPlant {
    fn on_quest_rewarded(&self, ctx: &mut GoSpawnCtx<'_>, _quest: u32) {
        // upstream: PlantQuestRewarded — summon the cleansed twin at this plant's own position with
        // the 25-minute lifetime, then despawn the corrupted plant (it returns on its spawn timer).
        let (x, y, z, o) = ctx.position();
        ctx.summon_gameobject(self.cleansed, x, y, z, o, CLEANSED_PLANT_RESPAWN_SECS);
        ctx.despawn_self();
    }
}

// ───────────────────────── npc_captured_arkonarin ─────────────────────────
// upstream: felwood.cpp `npc_captured_arkonarinAI`.
//
// The night elf caged in Jaedenar. Accepting "Rescue From Jaedenar" (5203) stands her up, swaps her
// to the active escort faction, opens her cage and walks her out along path 11016. She is unarmed
// (and silent about it) for the first stretch: only past waypoint 37 — after the path's own DB
// script has swapped her to her freed entry and buffed her — does she start using Mortal Strike and
// Cleave. At waypoint 83 she stops for the Spirit of Trey Lightforge (summoned by that waypoint's DB
// script) and only walks on when he fades. At 85 she turns to the player, credits the quest for
// them and their group, and goes immune to NPCs for the last few steps home.

/// Rescue From Jaedenar. upstream: `QUEST_ID_RESCUE_JAEDENAR`. (Creature 11016 also offers "A
/// Strange Red Key" (5202), which upstream's `QuestAccept` deliberately does not escort for.)
const QUEST_RESCUE_JAEDENAR: u32 = 5203;
/// Her `waypoint_path` id — also her creature entry. upstream: `PATH_ID`.
const ARKONARIN_PATH_ID: u32 = 11_016;
/// Her opening line as the escort sets off (`broadcast_text`). upstream: `SAY_ESCORT_START`.
const SAY_ARKONARIN_ESCORT_START: u32 = 6433;
/// Her three aggro barks. upstream: `aRandomAggro`.
const SAY_ARKONARIN_AGGRO: [u32; 3] = [6801, 6802, 6803];
/// The chance she barks at all on aggro. upstream: `roll_chance_i(80)`.
const ARKONARIN_AGGRO_CHANCE: u32 = 80;
/// Her two abilities, unlocked once she is armed. upstream: `SPELL_MORTAL_STRIKE` / `SPELL_CLEAVE`.
const SPELL_ARKONARIN_MORTAL_STRIKE: u32 = 16_856;
const SPELL_ARKONARIN_CLEAVE: u32 = 15_496;
/// The ghost she stops for. upstream: `NPC_SPIRT_TREY`.
const NPC_SPIRIT_TREY: u32 = 11_141;
/// Her cage, opened as the escort starts. upstream: `GO_ARKONARIN_CAGE`.
const GO_ARKONARIN_CAGE: u32 = 176_306;
/// How far she looks for it. upstream: `GetClosestGameObjectWithEntry(..., 5.0f)`.
const ARKONARIN_CAGE_RANGE: f32 = 5.0;
/// `FACTION_ESCORT_N_NEUTRAL_ACTIVE`. upstream: ScriptDevAIMgr.h.
const FACTION_ESCORT_N_NEUTRAL_ACTIVE: u32 = 250;
/// `UNIT_STAND_STATE_STAND` / `UNIT_STAND_STATE_KNEEL`. upstream: Unit.h.
const STAND_STATE_STAND: u8 = 0;
const STAND_STATE_KNEEL: u8 = 8;
/// `UNIT_FLAG_IMMUNE_TO_NPC`. upstream: Unit.h.
const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
/// `EMOTE_ONESHOT_TALK`. upstream: SharedDefines.h.
const EMOTE_ONESHOT_TALK: u32 = 1;
/// The waypoints that gate her behaviour. upstream: the `WaypointReached` switch.
const ARKONARIN_GREET_WAYPOINT: u32 = 1;
const ARKONARIN_ARMED_WAYPOINT: u32 = 37;
const ARKONARIN_TREY_WAYPOINT: u32 = 83;
const ARKONARIN_FAREWELL_WAYPOINT: u32 = 85;

/// upstream: `npc_captured_arkonarinAI`.
pub struct CapturedArkonarinAi {
    /// Whether she has been freed and armed (past waypoint 37). upstream: `m_bCanAttack`.
    can_attack: bool,
    /// Mortal Strike countdown. upstream: `m_uiMortalStrikeTimer`.
    mortal_strike_ms: u32,
    /// Cleave countdown. upstream: `m_uiCleaveTimer`.
    cleave_ms: u32,
}

impl Default for CapturedArkonarinAi {
    fn default() -> Self {
        CapturedArkonarinAi {
            can_attack: false,
            mortal_strike_ms: rand::rng().random_range(5_000..=7_000),
            cleave_ms: rand::rng().random_range(1_000..=4_000),
        }
    }
}

impl CreatureScript for CapturedArkonarinAi {
    fn on_ai_init(&mut self, ctx: &mut ScriptCtx<'_>) {
        // She starts kneeling in the cage. upstream: the ctor's `SetStandState(UNIT_STAND_STATE_KNEEL)`.
        ctx.set_stand_state(STAND_STATE_KNEEL);
    }

    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `Reset` — only an escort in progress keeps her armed.
        let was_armed = self.can_attack && ctx.is_escorting();
        *self = CapturedArkonarinAi::default();
        self.can_attack = was_armed;
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        // upstream: `Aggro` — an 80% chance of one of three barks (`roll_chance_i(80)` is
        // `urand(0, 99) < 80`, so the roll is over 100 values, not 101).
        if rand::rng().random_range(0..100) >= ARKONARIN_AGGRO_CHANCE {
            return;
        }
        if let Some(&line) = SAY_ARKONARIN_AGGRO.choose(&mut rand::rng()) {
            ctx.broadcast_text(line, Some(who));
        }
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: `QuestAccept` → `SendAIEvent(AI_EVENT_START_ESCORT)` → `ReceiveAIEvent`.
        if quest != QUEST_RESCUE_JAEDENAR {
            return;
        }
        ctx.set_stand_state(STAND_STATE_STAND);
        ctx.set_faction_temporary(
            FACTION_ESCORT_N_NEUTRAL_ACTIVE,
            TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_TOGGLE_IMMUNE_TO_NPC,
        );
        ctx.start_escort_path(Some(player), quest, ARKONARIN_PATH_ID);
        // The cage swings open behind her. upstream: `pCage->Use(m_creature)`.
        if let Some(cage) = ctx.nearest_gameobject_guid(GO_ARKONARIN_CAGE, ARKONARIN_CAGE_RANGE) {
            ctx.use_door(cage);
        }
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, entry: u32) {
        // Trey's spirit fades and she walks on. upstream: `SummonedCreatureJustDied` →
        // `SetEscortPaused(false)`.
        if entry == NPC_SPIRIT_TREY {
            ctx.set_escort_paused(false);
        }
    }

    fn waypoint_reached(&mut self, ctx: &mut ScriptCtx<'_>, point_id: u32) {
        // upstream: `WaypointReached`.
        match point_id {
            ARKONARIN_GREET_WAYPOINT => {
                if let Some(player) = ctx.escort_player() {
                    ctx.broadcast_text(SAY_ARKONARIN_ESCORT_START, Some(player));
                    ctx.emote(EMOTE_ONESHOT_TALK);
                }
            }
            // Past here the DB script has armed her; she starts using her abilities.
            ARKONARIN_ARMED_WAYPOINT => self.can_attack = true,
            // Hold for Trey's spirit; his death resumes the walk.
            ARKONARIN_TREY_WAYPOINT => ctx.set_escort_paused(true),
            ARKONARIN_FAREWELL_WAYPOINT => {
                if let Some(player) = ctx.escort_player() {
                    ctx.face_object(player);
                    ctx.complete_quest_event(player, QUEST_RESCUE_JAEDENAR);
                }
                ctx.set_unit_flag(UNIT_FLAG_IMMUNE_TO_NPC, true);
                // The quest is paid; her walk home must not fail it. upstream: `QuestEnd()`
                // (clearing `m_questForEscort`).
                ctx.clear_escort_quest();
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: `UpdateEscortAI` — the ability block is gated on `m_bCanAttack`.
        let Some(victim) = ctx.victim() else {
            return;
        };
        if !self.can_attack {
            return;
        }
        if self.mortal_strike_ms < diff {
            if ctx.cast(victim, SPELL_ARKONARIN_MORTAL_STRIKE) {
                self.mortal_strike_ms = rand::rng().random_range(7_000..=10_000);
            }
        } else {
            self.mortal_strike_ms -= diff;
        }
        if self.cleave_ms < diff {
            if ctx.cast(victim, SPELL_ARKONARIN_CLEAVE) {
                self.cleave_ms = rand::rng().random_range(3_000..=6_000);
            }
        } else {
            self.cleave_ms -= diff;
        }
    }
}

#[cfg(test)]
mod corrupt_saber_credit_tests {
    use world_core::quests::{QuestTemplate, status};
    use world_core::scripts::gossip_action;
    use world_core::world::testkit::ScriptHarness;

    use super::{KittenAi, QUEST_CORRUPT_SABER};

    /// Releasing the saber to Winna credits ONLY the releasing player: `AreaExploredOrEventHappens`,
    /// not the group-wide `RewardPlayerAndGroupAtEventExplored`.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/felwood.cpp`
    /// `GossipSelect_npc_corrupt_saber` (:158)
    #[tokio::test]
    async fn the_release_credits_only_the_releasing_player() {
        // Arrange — two grouped players on Corrupted Sabers.
        let mut map = ScriptHarness::new().with_quests([QuestTemplate {
            entry: QUEST_CORRUPT_SABER,
            ..QuestTemplate::default()
        }]);
        let (releaser, mate) = (map.spawn_player(), map.spawn_player());
        map.take_quest(releaser, QUEST_CORRUPT_SABER);
        map.take_quest(mate, QUEST_CORRUPT_SABER);
        map.group(&[releaser, mate]);
        let saber = map.spawn_creature(10042, |_| {});
        map.attach_script(saber, Box::<KittenAi>::default());

        // Act
        map.dispatch(saber, |script, ctx| {
            script.on_gossip_select(ctx, releaser, 0, gossip_action::INFO_DEF + 1);
        });

        // Assert
        assert!(map.quest_explored(releaser, QUEST_CORRUPT_SABER));
        assert_eq!(
            map.quest_status(mate, QUEST_CORRUPT_SABER),
            status::INCOMPLETE
        );
    }
}
