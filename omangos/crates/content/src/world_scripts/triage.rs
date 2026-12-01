//! The Triage quest (6622 Horde / 6624 Alliance): a field doctor (Gustaf Vanhowzen /
//! Gregory Victor) summons wounded soldiers into the infirmary bunks; the player bandages
//! them before they bleed out. Save 15 and the quest completes; let 6 die and it fails.
//!
//! Two cooperating scripts: `npc_doctor` runs the event and tallies the outcome, and each
//! `npc_injured_patient` drains its own health, lies "dead," and on being bandaged (or
//! dying) signals its summoning doctor.
//!
//! upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npcs_special.cpp`
//! [`npc_doctorAI`] + [`npc_injured_patientAI`].

use rand::Rng;
use shared::ObjectGuid;
use world_core::scripts::CreatureScript;
use world_core::world::{ScriptCtx, TempSpawn};

/// upstream: `QUEST_TRIAGE_H` / `QUEST_TRIAGE_A`.
const QUEST_TRIAGE_HORDE: u32 = 6622;
const QUEST_TRIAGE_ALLIANCE: u32 = 6624;
/// upstream: `DOCTOR_ALLIANCE` / `DOCTOR_HORDE`.
const DOCTOR_ALLIANCE: u32 = 12_939;
const DOCTOR_HORDE: u32 = 12_920;
/// The bandage spell players cast on a patient. upstream: `SpellHit` id 20804.
const SPELL_TRIAGE_BANDAGE: u32 = 20_804;
/// `DoScriptText` lines a saved patient thanks the player with. upstream: `SAY_DOC1..3`.
const SAY_DOC: [i32; 3] = [-1_000_201, -1_000_202, -1_000_203];
/// upstream: `UNIT_FLAG_IN_COMBAT` (used here to suppress health regen while wounded).
const UNIT_FLAG_IN_COMBAT: u32 = 0x0008_0000;
/// upstream: `UNIT_FLAG_UNINTERACTIBLE` (un-selectable once saved or dead). Unit.h: 0x02000000.
const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;
/// `UNIT_STAND_STATE_DEAD` (lying face-down) / `UNIT_STAND_STATE_STAND`.
const STAND_STATE_DEAD: u8 = 7;
const STAND_STATE_STAND: u8 = 0;

/// Soldiers spawn at one of these bunk spots. upstream: `AllianceCoords`/`HordeCoords`.
type Spot = (f32, f32, f32, f32);

/// upstream: `AllianceCoords`.
const ALLIANCE_COORDS: [Spot; 7] = [
    (-3757.38, -4533.05, 14.16, 3.62),
    (-3754.36, -4539.13, 14.16, 5.13),
    (-3749.54, -4540.25, 14.28, 3.34),
    (-3742.10, -4536.85, 14.28, 3.64),
    (-3755.89, -4529.07, 14.05, 0.57),
    (-3749.51, -4527.08, 14.07, 5.26),
    (-3746.37, -4525.35, 14.16, 5.22),
];
/// Where a saved alliance soldier runs off to. upstream: `A_RUNTO`.
const ALLIANCE_RUNTO: (f32, f32, f32) = (-3742.96, -4531.52, 11.91);
/// upstream: `AllianceSoldierId` (injured / badly / critically).
const ALLIANCE_SOLDIERS: [u32; 3] = [12_938, 12_936, 12_937];

/// upstream: `HordeCoords`.
const HORDE_COORDS: [Spot; 6] = [
    (-1013.75, -3492.59, 62.62, 4.34),
    (-1017.72, -3490.92, 62.62, 4.34),
    (-1015.77, -3497.15, 62.82, 4.34),
    (-1019.51, -3495.49, 62.82, 4.34),
    (-1017.25, -3500.85, 62.98, 4.34),
    (-1020.95, -3499.21, 62.98, 4.34),
];
/// Where a saved horde soldier runs off to. upstream: `H_RUNTO`.
const HORDE_RUNTO: (f32, f32, f32) = (-1016.44, -3508.48, 62.96);
/// upstream: `HordeSoldierId`.
const HORDE_SOLDIERS: [u32; 3] = [12_923, 12_924, 12_925];

/// The doctor's first summon check, and its re-arm after summoning two or more. upstream:
/// `m_uiSummonPatientTimer = 10000`.
const SUMMON_INTERVAL_MS: u32 = 10_000;
/// `UNIT_FLAG_PVP`, set on every summoned patient. upstream: Unit.h `UnitFlags`.
const UNIT_FLAG_PVP: u32 = 0x0000_1000;
/// Stop summoning after this many. upstream: `m_uiSummonPatientCount >= 21` (5 dead + 15 saved + ...).
const MAX_SUMMONS: u32 = 21;
/// Win/lose thresholds. upstream: `== 15` saved, `> 5` died.
const SAVES_TO_WIN: u32 = 15;
const DEATHS_TO_LOSE: u32 = 5;
/// The patient's despawn fuse once it stops being tended. upstream: the
/// `TEMPSPAWN_TIMED_OOC_OR_CORPSE_DESPAWN` 5 s window.
const PATIENT_DESPAWN_MS: u32 = 5_000;

/// Signals the patient raises on its doctor. upstream: `PatientSaved` / `PatientDied`.
const EVENT_PATIENT_SAVED: u32 = 1;
const EVENT_PATIENT_DIED: u32 = 2;

/// upstream: `npc_doctorAI`.
#[derive(Default)]
pub struct NpcDoctorAi {
    player: Option<ObjectGuid>,
    in_progress: bool,
    summon_timer_ms: u32,
    summon_count: u32,
    saved: u32,
    died: u32,
    /// Bunks not currently occupied; a summon takes one, a save/death frees it.
    available: Vec<Spot>,
    /// Which bunk each live patient occupies (so its outcome frees the right one).
    assigned: Vec<(ObjectGuid, Spot)>,
    /// Every patient summoned this run, to clear the leftovers on a win.
    patients: Vec<ObjectGuid>,
    /// The patients that have landed on the map. A summon loads off-task, so one not yet landed is
    /// still on its way in — alive, as upstream's synchronous `SummonCreature` makes it at once —
    /// while one that landed and has gone again is dead or despawned.
    arrived: Vec<ObjectGuid>,
}

impl NpcDoctorAi {
    /// The faction quest and soldier/coord tables this doctor runs.
    fn faction(entry: u32) -> Option<(u32, &'static [Spot], &'static [u32])> {
        match entry {
            DOCTOR_ALLIANCE => Some((QUEST_TRIAGE_ALLIANCE, &ALLIANCE_COORDS, &ALLIANCE_SOLDIERS)),
            DOCTOR_HORDE => Some((QUEST_TRIAGE_HORDE, &HORDE_COORDS, &HORDE_SOLDIERS)),
            _ => None,
        }
    }

    fn end_event(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — drop event state, become interactible again.
        *self = Self::default();
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
    }
}

impl CreatureScript for NpcDoctorAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        self.end_event(ctx);
    }

    fn on_quest_accept(&mut self, ctx: &mut ScriptCtx<'_>, player: ObjectGuid, quest: u32) {
        // upstream: QuestAccept_npc_doctor → BeginEvent.
        let Some((faction_quest, coords, _)) = Self::faction(ctx.entry()) else {
            return;
        };
        if quest != faction_quest {
            return;
        }
        *self = Self {
            player: Some(player),
            in_progress: true,
            summon_timer_ms: SUMMON_INTERVAL_MS,
            available: coords.to_vec(),
            ..Self::default()
        };
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
    }

    fn on_notify(&mut self, ctx: &mut ScriptCtx<'_>, sender: ObjectGuid, event: u32) {
        let (Some(player), Some((faction_quest, _, _))) = (self.player, Self::faction(ctx.entry()))
        else {
            return;
        };
        if !self.in_progress || !ctx.quest_incomplete(player, faction_quest) {
            // upstream: PatientDied/Saved bail when the player dropped the quest.
            return self.end_event(ctx);
        }
        // Free the bunk this patient occupied, so a fresh one can spawn there.
        if let Some(pos) = self.assigned.iter().position(|(guid, _)| *guid == sender) {
            let (_, spot) = self.assigned.remove(pos);
            self.available.push(spot);
        }
        match event {
            EVENT_PATIENT_SAVED => {
                self.saved += 1;
                if self.saved >= SAVES_TO_WIN {
                    // upstream: clear remaining patients, reward the event objective.
                    for patient in self.patients.clone() {
                        ctx.remove_summon(patient);
                    }
                    ctx.complete_quest_event(player, faction_quest);
                    self.end_event(ctx);
                }
            }
            EVENT_PATIENT_DIED => {
                self.died += 1;
                if self.died > DEATHS_TO_LOSE {
                    ctx.fail_quest(player, faction_quest);
                    self.end_event(ctx);
                }
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        if !self.in_progress {
            return;
        }
        if self.summon_count >= MAX_SUMMONS {
            return self.end_event(ctx);
        }
        if self.available.is_empty() {
            return;
        }
        if self.summon_timer_ms > diff {
            self.summon_timer_ms -= diff;
            return;
        }
        let Some((_, _, soldiers)) = Self::faction(ctx.entry()) else {
            return;
        };
        let mut rng = rand::rng();
        // Count the living patients, then top the infirmary up: 2-3 into an empty one, 1-2 beside a
        // lone survivor, none while two or more still need care. A patient that has not landed yet
        // counts as alive (see `arrived`).
        for &patient in &self.patients {
            if !self.arrived.contains(&patient) && ctx.unit_exists(patient) {
                self.arrived.push(patient);
            }
        }
        let alive = self
            .patients
            .iter()
            .filter(|&&patient| {
                if self.arrived.contains(&patient) {
                    ctx.unit_alive(patient)
                } else {
                    true
                }
            })
            .count();
        let to_spawn = match alive {
            0 => rng.random_range(2..=3),
            1 => rng.random_range(1..=2),
            _ => 0,
        };
        let mut spawned = 0_u32;
        for _ in 0..to_spawn {
            if self.available.is_empty() {
                break;
            }
            // A random free bunk and a random soldier tier. upstream: the `urand` picks.
            let spot = self
                .available
                .remove(rng.random_range(0..self.available.len()));
            let Some(&entry) = soldiers.get(rng.random_range(0..soldiers.len())) else {
                return;
            };
            // The patient carries `UNIT_FLAG_IN_COMBAT` while it lies wounded (below), and
            // `Unit::IsInCombat()` is that bit alone — so the 5 s out-of-combat clock only starts
            // once the patient is bandaged and the flag comes off, which is how the summon survives
            // to be saved. A patient that bleeds out goes with the kill (no corpse).
            let patient = ctx.summon_at(
                entry,
                spot,
                TempSpawn::timed_ooc_or_corpse(PATIENT_DESPAWN_MS),
                None,
                None,
            );
            self.assigned.push((patient, spot));
            self.patients.push(patient);
            spawned += 1;
        }
        // Re-check in 2-3 s when nobody was summoned, 8-9 s after one (the player still has someone
        // to heal), 10 s after more.
        self.summon_timer_ms = match spawned {
            0 => rng.random_range(2_000..=3_000),
            1 => rng.random_range(8_000..=9_000),
            _ => SUMMON_INTERVAL_MS,
        };
        self.summon_count += spawned;
    }
}

/// The starting health fraction by soldier tier. upstream: the `Reset` switch
/// (injured 75 % / badly 50 % / critically 25 %).
fn patient_health_fraction(entry: u32) -> f32 {
    match entry {
        12_923 | 12_938 => 0.75,
        12_924 | 12_936 => 0.50,
        12_925 | 12_937 => 0.25,
        _ => 1.0,
    }
}

/// Where a saved soldier of this entry runs off to. upstream: the `SpellHit` run switch.
fn patient_runto(entry: u32) -> (f32, f32, f32) {
    match entry {
        12_923..=12_925 => HORDE_RUNTO,
        _ => ALLIANCE_RUNTO,
    }
}

/// upstream: `npc_injured_patientAI`.
#[derive(Default)]
pub struct NpcInjuredPatientAi {
    saved: bool,
    /// Once saved, the fuse that removes the soldier after it has run off.
    despawn_ms: Option<u32>,
}

impl CreatureScript for NpcInjuredPatientAi {
    fn reset(&mut self, ctx: &mut ScriptCtx<'_>) {
        // upstream: Reset — selectable, no regen (IN_COMBAT), laid face-down, wounded to
        // the entry's tier.
        self.saved = false;
        self.despawn_ms = None;
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, false);
        ctx.set_unit_flag(UNIT_FLAG_IN_COMBAT, true);
        // The doctor PvP-flags every patient it summons ("required for client side item->spell to
        // work (TARGET_UNIT_FRIEND)"); patients exist only as its summons, so it is set as one
        // lands. upstream: `npc_doctorAI::UpdateAI` — `Patient->SetFlag(UNIT_FIELD_FLAGS,
        // UNIT_FLAG_PVP)`.
        ctx.set_unit_flag(UNIT_FLAG_PVP, true);
        ctx.set_stand_state(STAND_STATE_DEAD);
        ctx.set_health_pct(patient_health_fraction(ctx.entry()));
    }

    fn spell_hit(&mut self, ctx: &mut ScriptCtx<'_>, caster: ObjectGuid, spell: u32) {
        // upstream: SpellHit — the bandage from a player on the triage quest saves it.
        if self.saved || spell != SPELL_TRIAGE_BANDAGE || !caster.is_player() {
            return;
        }
        let on_quest = ctx.quest_incomplete(caster, QUEST_TRIAGE_ALLIANCE)
            || ctx.quest_incomplete(caster, QUEST_TRIAGE_HORDE);
        if !on_quest {
            return;
        }
        self.saved = true;
        if let Some(doctor) = ctx.summoner() {
            ctx.notify(doctor, EVENT_PATIENT_SAVED);
        }
        // Stand up, become un-selectable, thank the player, then run off and despawn.
        ctx.set_unit_flag(UNIT_FLAG_UNINTERACTIBLE, true);
        ctx.set_unit_flag(UNIT_FLAG_IN_COMBAT, false);
        ctx.set_stand_state(STAND_STATE_STAND);
        let pick = rand::rng().random_range(0..SAY_DOC.len());
        if let Some(&line) = SAY_DOC.get(pick) {
            ctx.script_text(line, None);
        }
        // upstream: `SetWalk(false)` + `MovePoint(0, *_RUNTO)`.
        let (rx, ry, rz) = patient_runto(ctx.entry());
        ctx.set_walk(false);
        ctx.move_to(rx, ry, rz);
        self.despawn_ms = Some(PATIENT_DESPAWN_MS);
    }

    fn update(&mut self, ctx: &mut ScriptCtx<'_>, diff: u32) {
        // A saved soldier runs off, then vanishes when its fuse burns down.
        if let Some(remaining) = self.despawn_ms {
            if remaining <= diff {
                ctx.remove_summon(ctx.me());
            } else {
                self.despawn_ms = Some(remaining - diff);
            }
            return;
        }
        if self.saved {
            return;
        }
        // upstream: UpdateAI — bleed out until healed; on reaching zero, die and tell the
        // doctor. (0.05 HP per ms in the C++; same rate against our coarser tick.)
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small per-tick HP loss"
        )]
        let loss = (0.05 * f32::from(u16::try_from(diff).unwrap_or(u16::MAX))) as u32;
        let health = ctx.health();
        if health > loss + 1 {
            ctx.drain_health(loss);
            return;
        }
        // Bled out: tell the doctor, then leave (a summon, so no respawn).
        self.saved = true;
        if let Some(doctor) = ctx.summoner() {
            ctx.notify(doctor, EVENT_PATIENT_DIED);
        }
        ctx.remove_summon(ctx.me());
    }
}

#[cfg(test)]
mod tests {
    use world_core::scripts::CreatureScript as _;
    use world_core::world::testkit::ScriptHarness;

    use super::{ALLIANCE_COORDS, DOCTOR_ALLIANCE, NpcDoctorAi};

    /// A doctor whose event is running and whose summon timer is due.
    fn running(player: shared::ObjectGuid) -> NpcDoctorAi {
        NpcDoctorAi {
            player: Some(player),
            in_progress: true,
            summon_timer_ms: 0,
            available: ALLIANCE_COORDS.to_vec(),
            ..NpcDoctorAi::default()
        }
    }

    /// When the summon timer fires over an empty infirmary the doctor fills it with `urand(2, 3)`
    /// patients at once and waits the full 10 s; the next check, with those patients still on their
    /// way in, finds two or more alive and summons nobody, re-checking in 2-3 s.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npcs_special.cpp`
    /// `npc_doctorAI::UpdateAI` (13aa63bb4)
    #[tokio::test]
    async fn the_triage_doctor_fills_an_empty_infirmary_with_two_or_three_patients() {
        // Arrange
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let doctor = map.spawn_creature(DOCTOR_ALLIANCE, |_| {});
        let mut ai = running(player);

        // Act
        ai.update(&mut map.ctx(doctor), 100);

        // Assert
        let first = map.summon_requests().len();
        assert!(
            (2..=3).contains(&first),
            "an empty infirmary must receive 2-3 patients in one tick, got {first}"
        );
        assert_eq!(ai.summon_count, u32::try_from(first).unwrap_or(u32::MAX));
        assert_eq!(
            ai.summon_timer_ms, 10_000,
            "two or more spawned: a full 10 s"
        );

        // Act: the next check, the patients still arriving.
        ai.update(&mut map.ctx(doctor), 10_000);

        // Assert
        assert_eq!(
            map.summon_requests().len(),
            first,
            "two or more alive: nobody new"
        );
        assert!(
            (2_000..=3_000).contains(&ai.summon_timer_ms),
            "nothing spawned: re-check in 2-3 s, got {}",
            ai.summon_timer_ms
        );
    }

    /// Beside a lone surviving patient the doctor adds `urand(1, 2)` more, and re-arms 8-9 s after
    /// one, 10 s after two.
    ///
    /// upstream: `classic/src/game/AI/ScriptDevAI/scripts/world/npcs_special.cpp`
    /// `npc_doctorAI::UpdateAI` (13aa63bb4)
    #[tokio::test]
    async fn beside_a_lone_survivor_the_triage_doctor_adds_one_or_two() {
        // Arrange: the first wave lands, then all but one of it dies.
        let mut map = ScriptHarness::new();
        let player = map.spawn_player();
        let doctor = map.spawn_creature(DOCTOR_ALLIANCE, |_| {});
        let mut ai = running(player);
        ai.update(&mut map.ctx(doctor), 100);
        let wave: Vec<_> = map
            .summon_requests()
            .iter()
            .map(|request| request.guid)
            .collect();
        for &patient in &wave {
            map.land_summon(patient, doctor);
        }
        for &patient in wave.iter().skip(1) {
            if let Some(creature) = map.creature_mut(patient) {
                creature.health = 0;
            }
        }

        // Act
        ai.update(&mut map.ctx(doctor), 10_000);

        // Assert
        let added = map.summon_requests().len() - wave.len();
        assert!(
            (1..=2).contains(&added),
            "one alive: 1-2 more patients, got {added}"
        );
        if added == 1 {
            assert!((8_000..=9_000).contains(&ai.summon_timer_ms));
        } else {
            assert_eq!(ai.summon_timer_ms, 10_000);
        }
    }
}
