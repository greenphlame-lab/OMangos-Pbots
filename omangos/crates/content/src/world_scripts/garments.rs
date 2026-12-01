//! The "Garments of …" priest quests (5621/5624/5625/5648/5650): a wounded guard kneels
//! at 70% health until a priest of the right faction heals him with Lesser Heal (Rank 2)
//! and buffs him with Power Word: Fortitude (Rank 1) — he thanks the priest, grants the
//! talk-to credit, then runs off along his `script_waypoint` path.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npcs_special.cpp`
//! [`npc_garments_of_questsAI`].

use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{EscortStart, ScriptCtx};

/// The heal that gets the patient on his feet. upstream: `SPELL_LESSER_HEAL_R2`.
const SPELL_LESSER_HEAL_R2: u32 = 2052;
/// The buff that earns the thanks (and the credit). upstream: `SPELL_FORTITUDE_R1`.
const SPELL_FORTITUDE_R1: u32 = 1243;

/// upstream: `ENTRY_SHAYA` / `ENTRY_ROBERTS` / `ENTRY_DOLF` / `ENTRY_KORJA` / `ENTRY_DG_KEL`.
const ENTRY_SHAYA: u32 = 12_429;
const ENTRY_ROBERTS: u32 = 12_423;
const ENTRY_DOLF: u32 = 12_427;
const ENTRY_KORJA: u32 = 12_430;
const ENTRY_DG_KEL: u32 = 12_428;

/// upstream: `QUEST_MOON` / `QUEST_LIGHT_1` / `QUEST_LIGHT_2` / `QUEST_SPIRIT` / `QUEST_DARKNESS`.
const QUEST_MOON: u32 = 5621;
const QUEST_LIGHT_1: u32 = 5624;
const QUEST_LIGHT_2: u32 = 5625;
const QUEST_SPIRIT: u32 = 5648;
const QUEST_DARKNESS: u32 = 5650;

/// "Thank you! I feel better already." — shared by all five. upstream: `SAY_COMMON_HEALED`.
const SAY_COMMON_HEALED: i32 = -1_000_231;

/// `UNIT_STAND_STATE_KNEEL` / `UNIT_STAND_STATE_STAND`. upstream: Unit.h.
const STAND_STATE_KNEEL: u8 = 8;
const STAND_STATE_STAND: u8 = 0;
/// `UNIT_FLAG_PVP` — "special pvp flag applies to Classic only". upstream: Unit.h.
const UNIT_FLAG_PVP: u32 = 0x0000_1000;

/// First countdown to running off after the thanks. upstream: `m_uiRunAwayTimer = 5000`.
const RUN_AWAY_INITIAL_MS: u32 = 5000;
/// The timer's re-arm value after it fires. upstream: `m_uiRunAwayTimer = 30000`.
const RUN_AWAY_RETRY_MS: u32 = 30_000;

/// One NPC's quest and lines. upstream: the per-entry `switch` arms.
struct Garment {
    quest: u32,
    thanks: i32,
    goodbye: i32,
}

/// upstream: the `ENTRY_*` → `QUEST_*` / `SAY_*_THANKS` / `SAY_*_GOODBYE` switch arms.
fn garment_for(entry: u32) -> Option<Garment> {
    let (quest, thanks, goodbye) = match entry {
        ENTRY_SHAYA => (QUEST_MOON, -1_000_262, -1_000_263),
        ENTRY_ROBERTS => (QUEST_LIGHT_1, -1_000_256, -1_000_257),
        ENTRY_DOLF => (QUEST_LIGHT_2, -1_000_260, -1_000_261),
        ENTRY_KORJA => (QUEST_SPIRIT, -1_000_258, -1_000_259),
        ENTRY_DG_KEL => (QUEST_DARKNESS, -1_000_232, -1_000_233),
        _ => return None,
    };
    Some(Garment {
        quest,
        thanks,
        goodbye,
    })
}

/// upstream: `npc_garments_of_questsAI` — an `npc_escortAI` that kneels wounded until
/// healed + buffed, then walks its short run-off path unattended and despawns.
#[derive(Default)]
pub struct GarmentsOfQuestsAi {
    /// The healing priest, remembered for the goodbye. upstream: `m_playerGuid`.
    player: Option<ObjectGuid>,
    /// Lesser Heal landed. upstream: `m_bIsHealed`.
    healed: bool,
    /// Fortitude landed too — counting down to the run-off. upstream: `m_bCanRun`.
    can_run: bool,
    /// upstream: `m_uiRunAwayTimer`.
    run_away_ms: u32,
}

impl CreatureScript for GarmentsOfQuestsAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — kneel back down wounded (the template's regen is off).
        self.player = None;
        self.healed = false;
        self.can_run = false;
        self.run_away_ms = RUN_AWAY_INITIAL_MS;
        ctx.set_stand_state(STAND_STATE_KNEEL);
        ctx.set_unit_flag(UNIT_FLAG_PVP, true);
        ctx.set_health_pct(0.7);
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — only the two quest spells, not while fighting, once.
        if spell != SPELL_LESSER_HEAL_R2 && spell != SPELL_FORTITUDE_R1 {
            return;
        }
        if ctx.victim().is_some() || (self.healed && self.can_run) || !caster.is_player() {
            return;
        }
        let entry = ctx.entry();
        let Some(garment) = garment_for(entry) else {
            return;
        };
        if ctx.quest_incomplete(caster, garment.quest) {
            if self.healed && !self.can_run && spell == SPELL_FORTITUDE_R1 {
                ctx.script_text(garment.thanks, Some(caster));
                self.can_run = true;
            } else if !self.healed && spell == SPELL_LESSER_HEAL_R2 {
                self.player = Some(caster);
                ctx.set_stand_state(STAND_STATE_STAND);
                ctx.script_text(SAY_COMMON_HEALED, Some(caster));
                self.healed = true;
            }
        }
        // upstream: `((Player*)pCaster)->TalkedToCreature(m_creature->GetEntry(), …)` — "give quest
        // credit, not expect any special quest objectives". The talk-to objective shares the kill
        // counter but not its raid gate.
        if self.can_run {
            ctx.talked_to_creature(caster, entry);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateEscortAI — the run-away countdown holds during combat.
        if !self.can_run || ctx.victim().is_some() {
            return;
        }
        if self.run_away_ms > diff {
            self.run_away_ms -= diff;
            return;
        }
        self.run_away_ms = RUN_AWAY_RETRY_MS;
        match self.player {
            Some(player) if ctx.unit_exists(player) => {
                if let Some(garment) = garment_for(ctx.entry()) {
                    ctx.script_text(garment.goodbye, Some(player));
                }
                // Run off along the path unattended; the escort despawns at its end (the
                // respawn clock brings the patient back kneeling). upstream: `Start(true)`.
                ctx.start_escort_with(None, 0, 0, EscortStart::RUN);
            }
            // The healer is gone: kneel back down. upstream: EnterEvadeMode → Reset.
            _ => self.reset(ctx),
        }
    }
}
