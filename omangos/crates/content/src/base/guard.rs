//! The city/zone guard AI shared by every `guard_*` script: Cenarion infantry aggro
//! yells, the zone-under-attack warning on death, and the faction-gated emote replies of
//! the capital variants.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/base/guard_ai.cpp` +
//! `scripts/world/guards.cpp`.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{RangeModeType, ScriptCtx};

/// upstream: `guard_ai.h` `NPC_CENARION_INFANTRY`.
const NPC_CENARION_INFANTRY: u32 = 15_184;
/// upstream: `guard_ai.h` `SAY_GUARD_SIL_AGGRO1..3`.
const SAY_GUARD_SIL_AGGRO: [i32; 3] = [-1_000_198, -1_000_199, -1_000_200];

/// upstream: `SharedDefines.h` `TextEmotes` (the ones guards answer).
mod text_emote {
    pub const CHICKEN: u32 = 22;
    pub const KISS: u32 = 58;
    pub const RUDE: u32 = 77;
    pub const SALUTE: u32 = 78;
    pub const SHY: u32 = 84;
    pub const WAVE: u32 = 101;
}

/// upstream: `SharedDefines.h` `Emote` (one-shot animations).
mod oneshot {
    pub const BOW: u32 = 2;
    pub const WAVE: u32 = 3;
    pub const FLEX: u32 = 23;
    pub const POINT: u32 = 25;
    pub const SALUTE: u32 = 66;
}

/// The plain guard: every city/zone guard without a capital variant.
/// upstream: `guardAI`.
#[derive(Default)]
pub struct GuardAi;

/// The pure emote-reply table: maps an incoming text-emote to the one-shot animation a
/// guard answers with, or `None` for emotes guards ignore.
/// upstream: `guardAI::DoReplyToTextEmote`.
fn reply_emote_for(emote: u32) -> Option<u32> {
    match emote {
        text_emote::KISS => Some(oneshot::BOW),
        text_emote::WAVE => Some(oneshot::WAVE),
        text_emote::SALUTE => Some(oneshot::SALUTE),
        text_emote::SHY => Some(oneshot::FLEX),
        text_emote::RUDE | text_emote::CHICKEN => Some(oneshot::POINT),
        _ => None,
    }
}

/// The shared emote-reply the capital variants call: play the matching one-shot animation.
/// upstream: `guardAI::DoReplyToTextEmote`.
fn reply_to_text_emote(ctx: &mut ScriptCtx<'_>, emote: u32) {
    if let Some(reply) = reply_emote_for(emote) {
        ctx.emote(reply);
    }
}

/// The share of a ranged action's maximum range a guard actually holds at — it closes a little
/// inside the spell's edge so a stepping target does not walk out of range.
/// upstream: `guardAI::JustRespawned`'s `CalculateSpellRange(spellInfo) * 0.8f`.
const GUARD_RANGED_HOLD_FACTOR: f32 = 0.8;

/// How far a guard holds from its victim, given its ranged actions' maximum ranges in spell-list
/// order: four fifths of the FIRST usable one (upstream breaks out of the scan on it). A range of
/// zero is a spell the store does not know — `sSpellTemplate.LookupEntry` returning null makes
/// upstream `continue` to the next row rather than end the scan, so it is skipped, not taken.
/// `None` when the guard has no usable ranged action at all, and it stays a plain melee guard.
///
/// upstream: `guardAI::JustRespawned`'s loop.
fn guard_hold_distance(ranges: impl IntoIterator<Item = f32>) -> Option<f32> {
    ranges
        .into_iter()
        .find(|&range| range > 0.0)
        .map(|range| range * GUARD_RANGED_HOLD_FACTOR)
}

/// A guard with a ranged action in its spell list fights as a proximity caster: it holds at four
/// fifths of that spell's range, drops into melee when its victim reaches it, and climbs back out
/// once the victim strays.
///
/// upstream: `guardAI::JustRespawned`.
fn guard_just_respawned(ctx: &mut ScriptCtx<'_>) {
    let ranges: Vec<f32> = ctx
        .spell_list_ranged_actions()
        .into_iter()
        .map(|spell_id| ctx.spell_max_range(spell_id))
        .collect();
    if let Some(distance) = guard_hold_distance(ranges) {
        ctx.set_ranged_mode(true, distance, RangeModeType::Proximity);
    }
}

/// The Cenarion Hold infantry yell on aggro; everyone else opens silently.
/// upstream: `guardAI::Aggro`.
fn guard_aggro(ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
    if ctx.entry() == NPC_CENARION_INFANTRY {
        let pick = rand::rng().random_range(0..SAY_GUARD_SIL_AGGRO.len());
        if let Some(&line) = SAY_GUARD_SIL_AGGRO.get(pick) {
            ctx.script_text(line, Some(who));
        }
    }
}

impl CreatureScript for GuardAi {
    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        guard_just_respawned(ctx);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        guard_aggro(ctx, who);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, killer: ObjectGuid) {
        // upstream: guardAI::JustDied → Creature::SendZoneUnderAttackMessage.
        ctx.zone_under_attack(killer);
    }
}

/// Orgrimmar's grunts reply to emotes from horde players only.
/// upstream: `guardAI_orgrimmar::ReceiveEmote`.
#[derive(Default)]
pub struct OrgrimmarGuardAi;

impl CreatureScript for OrgrimmarGuardAi {
    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        guard_just_respawned(ctx);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        guard_aggro(ctx, who);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, killer: ObjectGuid) {
        ctx.zone_under_attack(killer);
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        if !ctx.is_alliance_player(player) {
            reply_to_text_emote(ctx, emote);
        }
    }
}

/// upstream: `scripts/world/guards.cpp` `SPELL_WINDSOR_INSPIRATION_EFFECT`.
const SPELL_WINDSOR_INSPIRATION: u32 = 20_275;
/// upstream: `guards.cpp` `aGuardSalute`.
const GUARD_SALUTES: [i32; 7] = [
    -1_000_842, -1_000_843, -1_000_844, -1_000_845, -1_000_846, -1_000_847, -1_000_848,
];
/// upstream: `guards.cpp` — two minutes between Windsor salutes.
const SALUTE_WAIT_MS: u32 = 2 * 60 * 1000;

/// Stormwind's guards reply to alliance emotes and salute Marshal Windsor's procession
/// (his Inspiration aura hits nearby guards, who answer with a saluted line at most once
/// per two minutes).
/// upstream: `guardAI_stormwind`.
#[derive(Default)]
pub struct StormwindGuardAi {
    salute_wait_ms: u32,
}

impl CreatureScript for StormwindGuardAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.salute_wait_ms = 0;
    }

    fn just_respawned(&mut self, ctx: &mut ScriptCtx<'_>) {
        guard_just_respawned(ctx);
    }

    fn aggro(&mut self, ctx: &mut ScriptCtx<'_>, who: ObjectGuid) {
        guard_aggro(ctx, who);
    }

    fn just_died(&mut self, ctx: &mut ScriptCtx<'_>, killer: ObjectGuid) {
        ctx.zone_under_attack(killer);
    }

    fn receive_emote(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, emote: u32) {
        if ctx.is_alliance_player(player) {
            reply_to_text_emote(ctx, emote);
        }
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, spell: u32) {
        if spell == SPELL_WINDSOR_INSPIRATION && self.salute_wait_ms == 0 {
            let pick = rand::rng().random_range(0..GUARD_SALUTES.len());
            if let Some(&line) = GUARD_SALUTES.get(pick) {
                ctx.script_text(line, None);
            }
            self.salute_wait_ms = SALUTE_WAIT_MS;
        }
    }

    fn update(&mut self, _ctx: &mut ScriptCtx<'_>, diff: u32) {
        self.salute_wait_ms = self.salute_wait_ms.saturating_sub(diff);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GUARD_SALUTES, SALUTE_WAIT_MS, SAY_GUARD_SIL_AGGRO, SPELL_WINDSOR_INSPIRATION,
        guard_hold_distance, oneshot, reply_emote_for, text_emote,
    };

    #[test]
    fn a_guard_holds_four_fifths_of_its_first_usable_ranged_actions_range() {
        // upstream: `SetRangedMode(true, CalculateSpellRange(spellInfo) * 0.8f, TYPE_PROXIMITY)`
        // on the first `SPELL_LIST_FLAG_RANGED_ACTION` row.
        assert_eq!(guard_hold_distance([30.0, 20.0]), Some(24.0));
        // A row whose spell the store does not know reads as zero range: upstream `continue`s past
        // it to the next row rather than ending the scan there.
        assert_eq!(guard_hold_distance([0.0, 30.0]), Some(24.0));
        // No ranged action, or none usable: the guard stays a plain melee guard.
        assert_eq!(guard_hold_distance([]), None);
        assert_eq!(guard_hold_distance([0.0]), None);
    }

    #[test]
    fn answers_each_known_text_emote_with_its_oneshot() {
        // upstream: guardAI::DoReplyToTextEmote switch.
        assert_eq!(reply_emote_for(text_emote::KISS), Some(oneshot::BOW));
        assert_eq!(reply_emote_for(text_emote::WAVE), Some(oneshot::WAVE));
        assert_eq!(reply_emote_for(text_emote::SALUTE), Some(oneshot::SALUTE));
        assert_eq!(reply_emote_for(text_emote::SHY), Some(oneshot::FLEX));
        assert_eq!(reply_emote_for(text_emote::RUDE), Some(oneshot::POINT));
        assert_eq!(reply_emote_for(text_emote::CHICKEN), Some(oneshot::POINT));
    }

    #[test]
    fn ignores_emotes_outside_the_table() {
        // upstream: the switch falls through (no reply) for any other emote.
        assert_eq!(reply_emote_for(0), None);
        assert_eq!(reply_emote_for(u32::MAX), None);
    }

    #[test]
    fn windsor_salute_constants_match_upstream() {
        // upstream: guards.cpp SPELL_WINDSOR_INSPIRATION_EFFECT, aGuardSalute, 2-min wait.
        assert_eq!(SPELL_WINDSOR_INSPIRATION, 20_275);
        assert_eq!(GUARD_SALUTES.len(), 7);
        assert_eq!(GUARD_SALUTES[0], -1_000_842);
        assert_eq!(GUARD_SALUTES[6], -1_000_848);
        assert_eq!(SALUTE_WAIT_MS, 120_000);
    }

    #[test]
    fn cenarion_aggro_lines_match_upstream() {
        // upstream: guard_ai.h SAY_GUARD_SIL_AGGRO1..3.
        assert_eq!(SAY_GUARD_SIL_AGGRO, [-1_000_198, -1_000_199, -1_000_200]);
    }
}
