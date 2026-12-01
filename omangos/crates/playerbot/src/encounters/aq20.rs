/// Ruins of Ahn'Qiraj (AQ20) — 6 boss encounters.
///
/// Zone ID: 3429.  20-player raid.
///
/// Bosses:
///   1. Kurinnaxx         (entry 15348) — sand traps, no aggro reset
///   2. General Rajaxx    (entry 15341) — 7 add waves before Rajaxx himself
///   3. Moam              (entry 15340) — drain mana + stone elemental adds
///   4. Buru the Gorger   (entry 15370) — egg mechanic (explode eggs)
///   5. Ayamiss the Hunter (entry 15369) — air phase + adds
///   6. Ossirian the Unscarred (entry 15339) — weakness crystals required
use playerbot_world::World;
pub mod ayamiss;
pub mod buru;
pub mod moam;
pub mod ossirian;
pub mod rajaxx;

use super::macros::encounter_dispatch;
use super::{EncounterEvent, EncounterFsm, SimpleFsm};
use crate::engine::bt::Bt;
pub use ayamiss::AyamissFsm;
pub use buru::BuruFsm;
pub use moam::MoamFsm;
pub use ossirian::OssirianFsm;
pub use rajaxx::RajaxxFsm;

// ── Boss entry IDs ────────────────────────────────────────────────────────
pub const ENTRY_KURINNAXX: u32 = 15348;
pub const ENTRY_RAJAXX: u32 = 15341;
pub const ENTRY_MOAM: u32 = 15340;
pub const ENTRY_BURU: u32 = 15370;
pub const ENTRY_AYAMISS: u32 = 15369;
pub const ENTRY_OSSIRIAN: u32 = 15339;

// ── Add / object IDs (verified against the world DB) ──────────────────────
/// Rajaxx wave adds: caster Needlers (priority), then the melee swarm.
pub const ENTRY_SWARMGUARD_NEEDLER: u32 = 15344;
pub const ENTRY_QIRAJI_WARRIOR: u32 = 15387;
pub const ENTRY_QIRAJI_LASHER: u32 = 15249;
/// Moam's mana-draining elemental adds.
pub const ENTRY_MANA_FIEND: u32 = 15527;
/// Buru's eggs — pop them to damage Buru.
pub const ENTRY_BURU_EGG: u32 = 15514;
/// Ayamiss adds: Larva (sacrifices a captured player) and the Swarmers.
pub const ENTRY_HIVE_ZARA_LARVA: u32 = 15555;
pub const ENTRY_HIVE_ZARA_SWARMER: u32 = 15546;
/// Ossirian's weakness crystal (`GameObject`) — click to drop his immunity.
pub const GO_OSSIRIAN_CRYSTAL: u32 = 180_619;

encounter_dispatch! {
    #[derive(Clone, PartialEq)]
    pub enum Aq20Boss {
        Kurinnaxx(SimpleFsm),
        Rajaxx(RajaxxFsm),
        Moam(MoamFsm),
        Buru(BuruFsm),
        Ayamiss(AyamissFsm),
        Ossirian(OssirianFsm),
    }
}

impl TryFrom<u32> for Aq20Boss {
    type Error = ();
    fn try_from(entry: u32) -> Result<Self, Self::Error> {
        match entry {
            ENTRY_KURINNAXX => Ok(Self::Kurinnaxx(SimpleFsm::new(entry))),
            ENTRY_RAJAXX => Ok(Self::Rajaxx(RajaxxFsm::default())),
            ENTRY_MOAM => Ok(Self::Moam(MoamFsm::default())),
            ENTRY_BURU => Ok(Self::Buru(BuruFsm::default())),
            ENTRY_AYAMISS => Ok(Self::Ayamiss(AyamissFsm::default())),
            ENTRY_OSSIRIAN => Ok(Self::Ossirian(OssirianFsm::default())),
            _ => Err(()),
        }
    }
}

/// Instance-wide wrapper. Zone-wide hook location — add composed
/// `Sel!(boss_bt, zone_wide_bt())` in `phase_bt()` when an instance-wide
/// mechanic (e.g. Ossirian weakness-crystal activation) is identified.
pub struct Aq20Fsm {
    active_boss: Option<Aq20Boss>,
}

impl Aq20Fsm {
    #[must_use]
    pub fn new() -> Self {
        Self { active_boss: None }
    }

    pub fn set_active_boss_by_entry(&mut self, entry: u32) {
        self.active_boss = Aq20Boss::try_from(entry).ok();
    }
}

impl Default for Aq20Fsm {
    fn default() -> Self {
        Self::new()
    }
}

impl<W: World + 'static> EncounterFsm<W> for Aq20Fsm {
    fn set_boss_entry(&mut self, entry: u32) {
        if self
            .active_boss
            .as_ref()
            .is_none_or(|b| EncounterFsm::<W>::boss_entry(b) != entry)
        {
            self.set_active_boss_by_entry(entry);
        }
    }

    fn update(&mut self, event: &EncounterEvent, boss_hp_pct: f32, time_ms: u64) {
        if let Some(boss) = &mut self.active_boss {
            EncounterFsm::<W>::update(boss, event, boss_hp_pct, time_ms);
        }
    }

    fn phase_id(&self) -> u32 {
        self.active_boss
            .as_ref()
            .map_or(0, super::EncounterFsm::<W>::phase_id)
    }

    fn is_active(&self) -> bool {
        self.active_boss.is_some()
    }

    fn is_done(&self) -> bool {
        self.active_boss
            .as_ref()
            .is_some_and(super::EncounterFsm::<W>::is_done)
    }

    fn boss_entry(&self) -> u32 {
        self.active_boss
            .as_ref()
            .map_or(0, super::EncounterFsm::<W>::boss_entry)
    }

    fn phase_bt(&self, fsm: crate::engine::macro_fsm::ActiveFsm) -> Option<Bt<W>> {
        self.active_boss
            .as_ref()
            .and_then(|b| EncounterFsm::<W>::phase_bt(b, fsm))
    }
}
