//! Maraudon instance script (map 349): the Larva Spewer drips a Spewed Larva near Noxxion on a
//! one-minute timer. Disarming the spewer (a lock-99 TRAP; the engine routes the disarm through
//! `on_loot_state_change(GO_ACTIVATED)`) stops the drip early via the `SPECIAL` bridge — the
//! upstream `go_ai_larva_spewer` — and slaying Noxxion (`DONE`) both stops it and destroys the
//! two spewer props (the larva spewer and the corruption spewer near Noxxion).
//!
//! Also ports the boss **Noxxion** ([`NoxxionAi`]).
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/kalimdor/maraudon/`
//! [`instance_maraudon`], [`go_ai_larva_spewer`], [`boss_noxxion`].

use shared::ObjectGuid;
use world_core::entities::Position;
use world_core::scripts::{
    AuraRemoveMode, AuraScript, CreatureScript, ENCOUNTER_DONE, ENCOUNTER_FAIL,
    ENCOUNTER_NOT_STARTED, ENCOUNTER_SPECIAL, MapEffect, MapScript, go_loot_state,
};
use world_core::world::ScriptCtx;

/// The Noxxion encounter slot. upstream: `maraudon.h` `TYPE_NOXXION`.
pub const TYPE_NOXXION: u32 = 0;

/// Noxxion, whose death stops the larva spew. upstream: `NPC_NOXXION`.
const NPC_NOXXION: u32 = 13_282;
/// The larva dripped by the spewer. upstream: `NPC_SPEWED_LARVA`.
const NPC_SPEWED_LARVA: u32 = 13_533;

/// The larva-dripping spewer prop — a type-6 TRAP with the disarmable lock 99, so a player's
/// disarm reaches the instance as `on_loot_state_change(GO_ACTIVATED)`. upstream:
/// `GO_LARVA_SPEWER` (178559).
const GO_LARVA_SPEWER: u32 = 178_559;
/// The corruption spewer standing by Noxxion, destroyed when he falls. upstream:
/// `GO_CORRUPTION_SPEWER` (178570).
const GO_CORRUPTION_SPEWER: u32 = 178_570;

/// Milliseconds between larva spews. upstream: the `1 * MINUTE * IN_MILLISECONDS` timer.
const SPEW_INTERVAL_MS: u32 = 60_000;
/// How long a spewed larva lives before it despawns. upstream: the `10 * MINUTE` `TEMPSPAWN_TIMED_DESPAWN`.
const LARVA_DESPAWN_MS: u32 = 10 * 60_000;

/// Where the larvae are spewed (they path to Noxxion via DB movement). upstream: `spawnLocation`.
const SPAWN: Position = Position {
    map: 349,
    zone: 0,
    x: 937.213,
    y: -377.967,
    z: -50.346,
    orientation: 2.578,
};

/// upstream: `instance_maraudon` (`InstanceData` for map 349).
pub struct InstanceMaraudon {
    /// The Noxxion slot state. upstream: `m_encounter[0]`.
    noxxion: u32,
    /// Countdown to the next larva spew (ms); `0` once the spew is stopped. upstream:
    /// `m_spewLarvaTimer`.
    spew_timer_ms: u32,
    /// Summon effects queued for the map to apply. upstream: the inline `SummonCreature` call.
    pending: Vec<MapEffect>,
}

impl Default for InstanceMaraudon {
    fn default() -> Self {
        InstanceMaraudon {
            noxxion: ENCOUNTER_NOT_STARTED,
            spew_timer_ms: SPEW_INTERVAL_MS,
            pending: Vec::new(),
        }
    }
}

impl MapScript for InstanceMaraudon {
    fn set_data(&mut self, kind: u32, value: u32) {
        // upstream: SetData — "Do nothing if we are receiving the same data".
        if kind != TYPE_NOXXION || self.noxxion == value {
            return;
        }
        self.noxxion = value;
        // upstream: the DONE (Noxxion slain) arm destroys the corruption spewer, then falls
        // through ("no break, the special part is also executed") into SPECIAL (spewer
        // disarmed): stop the spew and destroy the larva spewer. The destroyed look is the
        // trap's `GO_ACTIVATED` `GO_STATE_ACTIVE_ALTERNATIVE` visual, held with no reset.
        if value == ENCOUNTER_DONE {
            self.pending
                .push(MapEffect::BlowDoorOpen(GO_CORRUPTION_SPEWER));
        }
        if value == ENCOUNTER_DONE || value == ENCOUNTER_SPECIAL {
            self.spew_timer_ms = 0;
            self.pending.push(MapEffect::BlowDoorOpen(GO_LARVA_SPEWER));
        }
    }

    fn get_data(&self, kind: u32) -> u32 {
        if kind == TYPE_NOXXION {
            self.noxxion
        } else {
            ENCOUNTER_NOT_STARTED
        }
    }

    fn on_object_create(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnObjectCreate — a larva spewer arriving after Noxxion's fall is destroyed
        // on the spot (`SetLootState(GO_ACTIVATED)`), so it never looks re-armed.
        if entry == GO_LARVA_SPEWER && self.noxxion == ENCOUNTER_DONE {
            self.pending.push(MapEffect::BlowDoorOpen(GO_LARVA_SPEWER));
        }
    }

    fn on_creature_death(&mut self, entry: u32, _guid: shared::ObjectGuid) {
        // upstream: OnCreatureDeath — Noxxion's death completes the encounter (and stops the spew).
        if entry == NPC_NOXXION {
            self.set_data(TYPE_NOXXION, ENCOUNTER_DONE);
        }
    }

    fn on_creature_evade(&mut self, entry: u32, _guid: ObjectGuid) {
        // upstream: OnCreatureEvade — Noxxion's evade stores FAIL. No side effects ride it (a
        // stopped spew never restarts); the slot value alone is kept faithful.
        if entry == NPC_NOXXION {
            self.set_data(TYPE_NOXXION, ENCOUNTER_FAIL);
        }
    }

    fn on_loot_state_change(
        &mut self,
        entry: u32,
        _guid: ObjectGuid,
        state: u8,
        _user: ObjectGuid,
    ) {
        // upstream: go_ai_larva_spewer::OnLootStateChange — the disarmed spewer (GO_ACTIVATED)
        // stops the drip early through the SPECIAL bridge.
        if entry == GO_LARVA_SPEWER && state == go_loot_state::ACTIVATED {
            self.set_data(TYPE_NOXXION, ENCOUNTER_SPECIAL);
        }
    }

    fn update(&mut self, diff: u32) {
        // upstream: Update — spew a larva each interval while the spew is running.
        if self.spew_timer_ms == 0 {
            return;
        }
        if self.spew_timer_ms <= diff {
            self.pending.push(MapEffect::SummonCreatureAt {
                entry: NPC_SPEWED_LARVA,
                position: SPAWN,
                despawn_ms: LARVA_DESPAWN_MS,
            });
            self.spew_timer_ms = SPEW_INTERVAL_MS;
        } else {
            self.spew_timer_ms -= diff;
        }
    }

    fn take_effects(&mut self) -> Vec<MapEffect> {
        std::mem::take(&mut self.pending)
    }
}

/// upstream: the `SPELL_*` of `boss_noxxion`.
const SPELL_TOXIC_VOLLEY: u32 = 21_687;
const SPELL_UPPERCUT: u32 = 22_916;
/// The dummy aura Noxxion casts to split; its [`NoxxionSpawnsAura`] script does the work.
/// upstream: `SPELL_NOXXION_SPAWNS_AURA`.
const SPELL_NOXXION_SPAWNS_AURA: u32 = 21_708;
/// Summons the Noxxion Spawnlings (NPC 13456), cast by the aura script. upstream:
/// `SPELL_NOXXION_SPAWNS_SUMMON`.
const SPELL_NOXXION_SPAWNS_SUMMON: u32 = 21_707;
/// Noxxion is unselectable while spawning. upstream: `UNIT_FLAG_UNINTERACTIBLE`.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;

/// upstream: `boss_noxxionAI` — Toxic Volley, Uppercut, and a periodic split into Noxxion
/// Spawnlings. Standalone (no instance coupling). The split rides the dummy aura
/// [`SPELL_NOXXION_SPAWNS_AURA`] whose [`NoxxionSpawnsAura`] script summons the spawnlings and
/// turns Noxxion unselectable for the aura's duration.
#[expect(clippy::struct_field_names)]
pub struct NoxxionAi {
    toxic_volley_ms: u32,
    uppercut_ms: u32,
    summon_ms: u32,
}

impl Default for NoxxionAi {
    fn default() -> Self {
        NoxxionAi {
            toxic_volley_ms: 7_000,
            uppercut_ms: 16_000,
            summon_ms: 19_000,
        }
    }
}

impl CreatureScript for NoxxionAi {
    fn reset(&mut self, _ctx: &mut ScriptCtx<'_>) {
        *self = NoxxionAi::default();
    }

    fn on_summoned(&mut self, ctx: &mut ScriptCtx<'_>, summon: ObjectGuid, _entry: u32) {
        // Each spawnling charges a random foe. upstream: `JustSummoned` → `AttackStart`.
        if let Some(target) = ctx.random_attacker() {
            ctx.start_attack(summon, target);
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if ctx.victim().is_none() {
            return;
        }
        let me = ctx.me();
        // Toxic Volley (a frontal poison volley).
        if self.toxic_volley_ms <= diff {
            if ctx.cast(me, SPELL_TOXIC_VOLLEY) {
                self.toxic_volley_ms = 9_000;
            }
        } else {
            self.toxic_volley_ms -= diff;
        }
        // Uppercut on the tank.
        if self.uppercut_ms <= diff {
            if let Some(victim) = ctx.victim()
                && ctx.cast(victim, SPELL_UPPERCUT)
            {
                self.uppercut_ms = 12_000;
            }
        } else {
            self.uppercut_ms -= diff;
        }
        // Split off a wave of Noxxion Spawnlings (via the dummy aura's script).
        if self.summon_ms <= diff {
            if ctx.cast(me, SPELL_NOXXION_SPAWNS_AURA) {
                self.summon_ms = 40_000;
            }
        } else {
            self.summon_ms -= diff;
        }
    }
}

/// upstream: `SummonNoxxionsSpawns` — the dummy aura (`SPELL_NOXXION_SPAWNS_AURA`) script: on apply
/// it summons the spawnlings and makes Noxxion unselectable; on fade he becomes selectable again.
pub struct NoxxionSpawnsAura;

impl AuraScript for NoxxionSpawnsAura {
    fn on_apply(&self, ctx: &mut ScriptCtx<'_>, _caster: ObjectGuid, _eff_index: usize) {
        // upstream: `target->CastSpell(nullptr, SPELL_NOXXION_SPAWNS_SUMMON, …)`.
        ctx.cast_triggered_untargeted(SPELL_NOXXION_SPAWNS_SUMMON);
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
    }

    fn on_remove(
        &self,
        ctx: &mut ScriptCtx<'_>,
        _caster: ObjectGuid,
        _mode: AuraRemoveMode,
        _eff_index: usize,
    ) {
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::{
        ENCOUNTER_DONE, ENCOUNTER_SPECIAL, MapEffect, MapScript, go_loot_state,
    };

    use super::{
        GO_CORRUPTION_SPEWER, GO_LARVA_SPEWER, InstanceMaraudon, NPC_NOXXION, NPC_SPEWED_LARVA,
        SPEW_INTERVAL_MS, TYPE_NOXXION,
    };

    #[test]
    fn spews_a_larva_once_the_interval_elapses() {
        // Arrange
        let mut instance = InstanceMaraudon::default();

        // Act: not yet due, then the interval passes.
        instance.update(SPEW_INTERVAL_MS - 1);
        let before = instance.take_effects();
        instance.update(1);
        let after = instance.take_effects();

        // Assert
        assert!(before.is_empty(), "no spew before the interval elapses");
        assert!(matches!(
            after.as_slice(),
            [MapEffect::SummonCreatureAt {
                entry: NPC_SPEWED_LARVA,
                ..
            }]
        ));
    }

    #[test]
    fn slaying_noxxion_stops_the_spew_and_destroys_both_spewers() {
        // Arrange: Noxxion dies.
        let mut instance = InstanceMaraudon::default();
        instance.on_creature_death(NPC_NOXXION, shared::ObjectGuid::EMPTY);
        assert_eq!(instance.get_data(TYPE_NOXXION), ENCOUNTER_DONE);

        // Act: collect the death's effects, then let plenty of time pass.
        let on_death = instance.take_effects();
        instance.update(SPEW_INTERVAL_MS * 5);

        // Assert: both spewer props are wrecked (upstream's DONE arm falling through into
        // SPECIAL), and no further larvae drip.
        assert_eq!(
            on_death.as_slice(),
            [
                MapEffect::BlowDoorOpen(GO_CORRUPTION_SPEWER),
                MapEffect::BlowDoorOpen(GO_LARVA_SPEWER),
            ]
        );
        assert!(instance.take_effects().is_empty());
    }

    #[test]
    fn disarming_the_larva_spewer_stops_the_drip_early() {
        // Arrange
        let mut instance = InstanceMaraudon::default();

        // Act: the engine reports the trap's disarm (GO_ACTIVATED, no user).
        instance.on_loot_state_change(
            GO_LARVA_SPEWER,
            shared::ObjectGuid::EMPTY,
            go_loot_state::ACTIVATED,
            shared::ObjectGuid::EMPTY,
        );
        let on_disarm = instance.take_effects();
        instance.update(SPEW_INTERVAL_MS * 5);

        // Assert: the SPECIAL bridge fired — the spewer is wrecked and the drip is stopped
        // (the corruption spewer stands untouched until Noxxion himself falls).
        assert_eq!(instance.get_data(TYPE_NOXXION), ENCOUNTER_SPECIAL);
        assert_eq!(
            on_disarm.as_slice(),
            [MapEffect::BlowDoorOpen(GO_LARVA_SPEWER)]
        );
        assert!(instance.take_effects().is_empty());
    }

    #[test]
    fn a_larva_spewer_created_after_noxxions_fall_is_destroyed_on_arrival() {
        // Arrange: Noxxion is already done.
        let mut instance = InstanceMaraudon::default();
        instance.on_creature_death(NPC_NOXXION, shared::ObjectGuid::EMPTY);
        let _ = instance.take_effects();

        // Act: the spewer (re)spawns.
        instance.on_object_create(GO_LARVA_SPEWER, shared::ObjectGuid::EMPTY);

        // Assert
        assert_eq!(
            instance.take_effects().as_slice(),
            [MapEffect::BlowDoorOpen(GO_LARVA_SPEWER)]
        );
    }
}
