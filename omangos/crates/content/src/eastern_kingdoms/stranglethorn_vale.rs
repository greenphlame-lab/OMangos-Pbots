//! Stranglethorn Vale: Yenniku (the mind-controlled troll freed for "Saving Yenniku"),
//! Colonel Kurzen (a vanishing, garrotting jungle commander), and Witch Doctor Unbagwa (the
//! "Stranglethorn Fever" wave defence).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/eastern_kingdoms/stranglethorn_vale.cpp`
//! [`mob_yennikuAI`], [`mob_colonel_kurzenAI`]. Witch Doctor Unbagwa is ported from
//! vmangos (`src/scripts/eastern_kingdoms/stranglethorn_vale/stranglethorn_vale.cpp`
//! [`npc_witch_doctor_unbagwa`]) — CMaNGOS ships no script for this vanilla event, vmangos does,
//! and every entry (1449/1511/1514/1516, quest 349) exists in the classic DB.

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TEMPFACTION_RESTORE_REACH_HOME, TempSpawn};

// ───────────────────────────── mob_yenniku ─────────────────────────────

/// Saving Yenniku. upstream: `QUEST_ID_SAVING_YENNIKU`.
const QUEST_SAVING_YENNIKU: u32 = 592;
/// Yenniku's Release, cast on him to break the control. upstream: `SPELL_YENNIKUS_RELEASE`.
const SPELL_YENNIKUS_RELEASE: u32 = 3607;
/// His freed (passive, horde) faction. upstream: `FACTION_ID_HORDE_GENERIC`.
const FACTION_HORDE_GENERIC: u32 = 83;
/// `EMOTE_STATE_STUN` (he stands dazed while freed) / clear. upstream: SharedDefines.h.
const EMOTE_STATE_STUN: u32 = 64;
const EMOTE_STATE_NONE: u32 = 30;
/// He stays freed a minute, then the control reasserts. upstream: the `60000` reset timer.
const FREED_MS: u32 = 60_000;

/// upstream: `mob_yennikuAI` — the Bloodscalp-controlled troll. Casting Yenniku's Release on
/// him (with the quest underway) frees him: he stops fighting, turns passive-horde, and stands
/// stunned for a minute before the control takes hold again.
#[derive(Default)]
pub struct YennikuAi {
    /// Time left in the freed window (0 = controlled). upstream: `m_uiResetTimer`.
    freed_ms: u32,
}

impl CreatureScript for YennikuAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.freed_ms = 0;
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — the release spell from a questing player frees him once.
        if spell == SPELL_YENNIKUS_RELEASE
            && caster.is_player()
            && self.freed_ms == 0
            && ctx.quest_incomplete(caster, QUEST_SAVING_YENNIKU)
        {
            self.freed_ms = FREED_MS;
            ctx.stop_combat();
            ctx.set_faction_temporary(FACTION_HORDE_GENERIC, TEMPFACTION_RESTORE_REACH_HOME);
            ctx.set_emote_state(EMOTE_STATE_STUN);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.freed_ms == 0 {
            return;
        }
        if self.freed_ms <= diff {
            // The control reasserts: the evade home ends the freed faction
            // (`TEMPFACTION_RESTORE_REACH_HOME`). upstream: the timer expiry → `EnterEvadeMode`.
            self.freed_ms = 0;
            ctx.set_emote_state(EMOTE_STATE_NONE);
            ctx.enter_evade();
        } else {
            self.freed_ms -= diff;
        }
    }
}

// ───────────────────────────── mob_colonel_kurzen ─────────────────────────────

/// upstream: `SPELL_SMOKE_BOMB` / `_GARROTE` / the `_STEALTH` it grants.
const SPELL_SMOKE_BOMB: u32 = 8817;
const SPELL_GARROTE: u32 = 8818;
const SPELL_STEALTH: u32 = 8822;

/// upstream: `mob_colonel_kurzenAI` — vanishes into a smoke bomb every several seconds, then
/// garrottes from stealth before dropping it again.
pub struct ColonelKurzenAi {
    vanish_ms: u32,
    /// The pending garrote after a vanish (0 = none). upstream: `KURZEN_ACTION_GAROTTE`.
    garrote_ms: u32,
}

impl Default for ColonelKurzenAi {
    fn default() -> Self {
        Self {
            vanish_ms: rand::rng().random_range(6_000..=12_000),
            garrote_ms: 0,
        }
    }
}

impl CreatureScript for ColonelKurzenAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = Self::default();
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Vanish: drop a smoke bomb (which cloaks him), then queue the garrote.
        if self.garrote_ms == 0 {
            if self.vanish_ms <= diff {
                if ctx.cast(me, SPELL_SMOKE_BOMB) {
                    self.garrote_ms = rand::rng().random_range(2_000..=6_000);
                }
            } else {
                self.vanish_ms -= diff;
            }
        } else if self.garrote_ms <= diff {
            // Garrote from the smoke, then re-arm the vanish.
            if let Some(victim) = ctx.victim()
                && ctx.has_aura(SPELL_STEALTH)
            {
                ctx.cast(victim, SPELL_GARROTE);
            }
            self.garrote_ms = 0;
            self.vanish_ms = rand::rng().random_range(6_000..=12_000);
        } else {
            self.garrote_ms -= diff;
        }
    }
}

/// The Zandalar emissary at Yojamba Isle who receives the Heart of Hakkar (quest 8183). Turning it
/// in blesses everyone across Stranglethorn Vale (Booty Bay and Yojamba included), regardless of
/// faction, with Spirit of Zandalar.
///
/// Custom OMaNGOS feature: the Spirit of Zandalar world buff is scripted in neither CMaNGOS nor
/// vmangos, so there is no upstream to mirror — this implements the documented vanilla behaviour.
pub struct MolthorAi;

/// upstream (data): quest `8183` "The Heart of Hakkar", turned in to Molthor (14875).
const QUEST_HEART_OF_HAKKAR: u32 = 8183;
/// The zone-wide buff granted on the turn-in.
const SPELL_SPIRIT_OF_ZANDALAR: u32 = 24_425;
/// `AreaTable` zone id for Stranglethorn Vale (Booty Bay and Yojamba Isle are sub-areas of it).
const ZONE_STRANGLETHORN_VALE: u32 = 33;

impl CreatureScript for MolthorAi {
    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        if quest != QUEST_HEART_OF_HAKKAR {
            return;
        }
        // The turn-in player always gets the buff directly, even if their zone hasn't been
        // reported yet. Spirit of Zandalar then blankets everyone in Stranglethorn regardless
        // of faction, so sweep both teams (Booty Bay and Yojamba are sub-areas of the zone).
        ctx.add_player_aura(player, SPELL_SPIRIT_OF_ZANDALAR);
        ctx.buff_zone_faction(ZONE_STRANGLETHORN_VALE, true, SPELL_SPIRIT_OF_ZANDALAR);
        ctx.buff_zone_faction(ZONE_STRANGLETHORN_VALE, false, SPELL_SPIRIT_OF_ZANDALAR);
    }
}

// ─────────────────────────── npc_witch_doctor_unbagwa ───────────────────────────

/// Stranglethorn Fever (handed in to Unbagwa to start the gorilla onslaught).
/// upstream: `QUEST_STRANHLETHORN_FEVER`.
const QUEST_STRANGLETHORN_FEVER: u32 = 349;
/// The wave mobs. upstream: `NPC_ENRAGED_SILVERBACK_GORILLA` / `NPC_KONDA` / `NPC_MOKK_THE_SAVAGE`.
const NPC_ENRAGED_SILVERBACK_GORILLA: u32 = 1511;
const NPC_KONDA: u32 = 1516;
const NPC_MOKK_THE_SAVAGE: u32 = 1514;
/// The three waves, after which the event resets. upstream: `MAX_WAVE_COUNT`.
const MAX_WAVE_COUNT: u8 = 3;
/// Fixed spawn anchor for the apes (jittered per summon). upstream: `ApesSummon[4]`.
const APES_SUMMON: (f32, f32, f32, f32) = (-13_773.623, -3.885_6, 41.564_1, 5.7);
/// Each summon despawns when killed or after three minutes. upstream:
/// `TEMPSUMMON_TIMED_OR_DEAD_DESPAWN, 3 * MINUTE * IN_MILLISECONDS`.
const SUMMON_DESPAWN_MS: u32 = 3 * 60 * 1000;
/// Opening threat seeded on each summon toward Unbagwa. upstream: `AddThreat(pSummoned, 5.0f)`.
const SUMMON_THREAT: f32 = 5.0;
/// 10 s between cleared waves. upstream: the `10000` `m_uiMobWaveTimer`.
const WAVE_INTERVAL_MS: u32 = 10_000;
/// `UNIT_NPC_FLAG_QUESTGIVER`. upstream: Unit.h.
const UNIT_NPC_FLAG_QUESTGIVER: u32 = 0x0000_0002;
/// The passive neutral escort faction Unbagwa wears while the event runs (so the apes, not the
/// players, are the threat). upstream: `FACTION_ESCORT_N_NEUTRAL_PASSIVE`.
const FACTION_ESCORT_N_NEUTRAL_PASSIVE: u32 = 113;

/// How many attackers each wave fields. upstream: the `switch (m_uiWaveCount)` count table.
/// Waves are 1-based; anything outside `1..=MAX_WAVE_COUNT` fields none.
const fn wave_attacker_count(wave: u8) -> u8 {
    match wave {
        1 => 3,
        2 => 5,
        3 => 6,
        _ => 0,
    }
}

/// The entry to summon for attacker `index` (0-based) of `wave`: the last attacker of waves 2 and 3
/// is the named mini-boss, every other attacker is a Silverback gorilla. upstream: the
/// `i == m_uiAttackersCount - 1` swap inside the summon loop.
const fn wave_attacker_entry(wave: u8, index: u8, count: u8) -> u32 {
    if wave > 1 && count > 0 && index == count - 1 {
        match wave {
            2 => NPC_KONDA,
            3 => NPC_MOKK_THE_SAVAGE,
            _ => NPC_ENRAGED_SILVERBACK_GORILLA,
        }
    } else {
        NPC_ENRAGED_SILVERBACK_GORILLA
    }
}

/// upstream: `npc_witch_doctor_unbagwaAI` — handing in Stranglethorn Fever turns Unbagwa passive and
/// summons three escalating gorilla waves onto him (10 s apart once a wave is cleared). Each summon
/// despawns when killed or after three minutes; the event resets — restoring his questgiver flag and
/// faction — once the third wave is cleared or a summon despawns while still alive (players abandoned
/// the fight).
#[derive(Default)]
pub struct WitchDoctorUnbagwaAi {
    /// Whether the onslaught is running. upstream: `m_bStartEvent`.
    event_running: bool,
    /// A summon despawned alive, so the event resets the moment the field clears. upstream:
    /// `m_bResetEvent`.
    reset_pending: bool,
    /// The next wave to field (1-based). upstream: `m_uiWaveCount`.
    wave: u8,
    /// Live attackers from the current wave. upstream: `m_uiAttackersCount`.
    attackers: u8,
    /// Time until the next wave fields (only counts while no attackers stand). upstream:
    /// `m_uiMobWaveTimer`.
    wave_timer_ms: u32,
    /// His questgiver faction, captured before the passive swap so the reset restores it — the
    /// stand-in for `SetFactionTemporary` / `ClearTemporaryFaction`. upstream: the implicit template
    /// faction `ClearTemporaryFaction` falls back to.
    original_faction: Option<u32>,
}

impl WitchDoctorUnbagwaAi {
    /// Decides what `ResetCreature` must restore. Combat-pure so the wave bookkeeping can be tested
    /// without a live map. upstream: the shared `ResetCreature` body.
    fn reset_state(&mut self) {
        self.event_running = false;
        self.reset_pending = false;
        self.wave = 1;
        self.attackers = 0;
        self.wave_timer_ms = WAVE_INTERVAL_MS;
    }

    /// One attacker left the field (death or alive-despawn). Returns whether the event should now
    /// reset. upstream: the shared `--m_uiAttackersCount` + reset-condition tail of
    /// `SummonedCreatureJustDied` / `SummonedCreatureDespawn`. `despawned_alive` records the
    /// alive-despawn that arms `m_bResetEvent`.
    fn attacker_left(&mut self, despawned_alive: bool) -> bool {
        if !self.event_running {
            return false;
        }
        if despawned_alive {
            self.reset_pending = true;
        }
        self.attackers = self.attackers.saturating_sub(1);
        // A despawn resets as soon as the field clears; a death resets only after the last wave
        // (or once a despawn has already armed the reset). upstream: the two distinct guards.
        self.attackers == 0 && (self.reset_pending || self.wave > MAX_WAVE_COUNT)
    }
}

impl CreatureScript for WitchDoctorUnbagwaAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: `Reset()` is empty and `ResetCreature()` is *not* called on evade — the event
        // survives Unbagwa leashing/evading mid-fight (only a cleared field via the summon-died /
        // -despawn paths ends it). So while the event runs, leave his combat state alone; only a
        // fresh-spawned, idle Unbagwa (re)asserts the questgiver state. upstream: the constructor's
        // `Reset()` + `ResetCreature()` initialisation.
        if !self.event_running {
            self.reset_state();
            ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
        }
    }

    fn on_quest_rewarded(&mut self, ctx: &mut ScriptCtx<'_>, _player: ObjectGuid, quest: u32) {
        // upstream: QuestRewarded_npc_witch_doctor_unbagwa → StartEvent.
        if quest != QUEST_STRANGLETHORN_FEVER || self.event_running {
            return;
        }
        self.event_running = true;
        self.reset_pending = false;
        self.wave = 1;
        self.attackers = 0;
        self.wave_timer_ms = WAVE_INTERVAL_MS;
        ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, false);
        // Capture his questgiver faction once, then turn passive-neutral for the fight.
        self.original_faction.get_or_insert_with(|| ctx.faction());
        ctx.set_faction(FACTION_ESCORT_N_NEUTRAL_PASSIVE);
    }

    fn on_summon_died(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: SummonedCreatureJustDied.
        if self.attacker_left(false) {
            restore_unbagwa(self, ctx);
        }
    }

    fn on_summon_despawn(&mut self, ctx: &mut ScriptCtx<'_>, _summon: ObjectGuid, _entry: u32) {
        // upstream: SummonedCreatureDespawn (a summon leaving the world while still alive).
        if self.attacker_left(true) {
            restore_unbagwa(self, ctx);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // upstream: UpdateAI — a wave fields only once the previous one is cleared.
        if self.event_running && self.attackers == 0 {
            if self.wave_timer_ms <= diff {
                self.field_wave(ctx);
            } else {
                self.wave_timer_ms -= diff;
            }
        }
    }
}

impl WitchDoctorUnbagwaAi {
    /// Summons the current wave onto Unbagwa, then arms the next wave's timer. upstream: the
    /// `switch (m_uiWaveCount)` summon loop.
    fn field_wave(&mut self, ctx: &mut ScriptCtx<'_>) {
        let count = wave_attacker_count(self.wave);
        self.attackers = count;
        for index in 0..count {
            let entry = wave_attacker_entry(self.wave, index, count);
            // Jitter the anchor by frand(-3, 3) on x/y, like upstream. upstream: `ApesSummon[i] +
            // frand(-3, 3)`.
            let mut rng = rand::rng();
            let point = (
                APES_SUMMON.0 + rng.random_range(-3.0..=3.0),
                APES_SUMMON.1 + rng.random_range(-3.0..=3.0),
                APES_SUMMON.2,
                APES_SUMMON.3,
            );
            ctx.summon_attacker_at(
                entry,
                point,
                TempSpawn::timed_or_dead(SUMMON_DESPAWN_MS),
                SUMMON_THREAT,
            );
        }
        self.wave_timer_ms = WAVE_INTERVAL_MS;
        self.wave += 1;
    }
}

/// Restores Unbagwa to his questgiver self once the event ends. upstream: `ResetCreature`'s flag +
/// faction restore (the timer/count fields are reset by [`WitchDoctorUnbagwaAi::reset_state`]).
fn restore_unbagwa(ai: &mut WitchDoctorUnbagwaAi, ctx: &mut ScriptCtx<'_>) {
    ai.reset_state();
    ctx.set_npc_flag(UNIT_NPC_FLAG_QUESTGIVER, true);
    if let Some(faction) = ai.original_faction.take() {
        ctx.set_faction(faction);
    }
}

// ─────────────────────────── npc_pats_hellfire_guy ───────────────────────────

/// Hellfire Cast Visual — the looping fel-flame channel he plays for flavour. upstream: spell
/// `24207`.
const SPELL_HELLFIRE_CAST_VISUAL: u32 = 24_207;
/// He starts the visual two seconds after spawning. upstream: `m_uiCastDelay = 2000`.
const HELLFIRE_CAST_DELAY_MS: u32 = 2_000;

/// upstream: vmangos `npc_pats_hellfire_guyAI`
/// (`src/scripts/eastern_kingdoms/stranglethorn_vale/stranglethorn_vale.cpp`; cmangos inert/missing)
/// — a purely cosmetic prop that self-casts the Hellfire visual once, 2 s after it spawns, then
/// goes idle. Entry 15073 ships with no `ScriptName`, so it is bound by entry.
pub struct PatsHellfireGuyAi {
    /// Time left before the one-shot visual fires; `0` once it has. upstream: `m_uiCastDelay`.
    cast_delay: u32,
}

impl Default for PatsHellfireGuyAi {
    fn default() -> Self {
        Self {
            cast_delay: HELLFIRE_CAST_DELAY_MS,
        }
    }
}

impl CreatureScript for PatsHellfireGuyAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        self.cast_delay = HELLFIRE_CAST_DELAY_MS;
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if self.cast_delay == 0 {
            return;
        }
        if self.cast_delay <= diff {
            // upstream: `m_creature->CastSpell(m_creature, SPELL_HELLFIRE_CAST_VISUAL, false)`.
            ctx.cast(ctx.me(), SPELL_HELLFIRE_CAST_VISUAL);
            self.cast_delay = 0;
        } else {
            self.cast_delay -= diff;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running event mid-fight: `wave` already fielded with `attackers` still standing.
    fn running(wave: u8, attackers: u8) -> WitchDoctorUnbagwaAi {
        WitchDoctorUnbagwaAi {
            event_running: true,
            wave,
            attackers,
            ..WitchDoctorUnbagwaAi::default()
        }
    }

    #[test]
    fn wave_one_is_three_silverbacks() {
        // Arrange
        let wave = 1;

        // Act
        let count = wave_attacker_count(wave);
        let entries: Vec<u32> = (0..count)
            .map(|i| wave_attacker_entry(wave, i, count))
            .collect();

        // Assert
        assert_eq!(count, 3);
        assert_eq!(entries, vec![NPC_ENRAGED_SILVERBACK_GORILLA; 3]);
    }

    #[test]
    fn wave_two_ends_with_konda() {
        // Arrange
        let wave = 2;

        // Act
        let count = wave_attacker_count(wave);
        let entries: Vec<u32> = (0..count)
            .map(|i| wave_attacker_entry(wave, i, count))
            .collect();

        // Assert
        assert_eq!(count, 5);
        assert_eq!(
            entries,
            vec![
                NPC_ENRAGED_SILVERBACK_GORILLA,
                NPC_ENRAGED_SILVERBACK_GORILLA,
                NPC_ENRAGED_SILVERBACK_GORILLA,
                NPC_ENRAGED_SILVERBACK_GORILLA,
                NPC_KONDA,
            ]
        );
    }

    #[test]
    fn wave_three_ends_with_mokk() {
        // Arrange
        let wave = 3;

        // Act
        let count = wave_attacker_count(wave);
        let last = wave_attacker_entry(wave, count - 1, count);

        // Assert
        assert_eq!(count, 6);
        assert_eq!(last, NPC_MOKK_THE_SAVAGE);
    }

    #[test]
    fn deaths_within_a_wave_do_not_reset() {
        // Arrange — wave 1 fielded (counter already at 2), three attackers up.
        let mut ai = running(2, 3);

        // Act — kill the first two of three.
        let reset_after_first = ai.attacker_left(false);
        let reset_after_second = ai.attacker_left(false);

        // Assert — not cleared yet, no reset.
        assert!(!reset_after_first);
        assert!(!reset_after_second);
        assert_eq!(ai.attackers, 1);
    }

    #[test]
    fn clearing_the_final_wave_resets() {
        // Arrange — the third wave has been fielded (wave counter now past MAX), one mob left.
        let mut ai = running(MAX_WAVE_COUNT + 1, 1);

        // Act — kill the last attacker.
        let reset = ai.attacker_left(false);

        // Assert
        assert!(reset);
    }

    #[test]
    fn an_alive_despawn_resets_once_the_field_clears() {
        // Arrange — mid-event on wave 1 (not the final wave), two attackers up.
        let mut ai = running(2, 2);

        // Act — one despawns alive (arming the reset), then the other dies.
        let reset_after_despawn = ai.attacker_left(true);
        let reset_after_death = ai.attacker_left(false);

        // Assert — the alive-despawn does not clear the field, the following death does.
        assert!(!reset_after_despawn);
        assert!(ai.reset_pending);
        assert!(reset_after_death);
    }

    #[test]
    fn attacker_events_before_the_event_starts_are_ignored() {
        // Arrange — a stray summon callback before StartEvent.
        let mut ai = WitchDoctorUnbagwaAi::default();

        // Act
        let reset = ai.attacker_left(true);

        // Assert — no underflow, no reset.
        assert!(!reset);
        assert_eq!(ai.attackers, 0);
        assert!(!ai.reset_pending);
    }
}
