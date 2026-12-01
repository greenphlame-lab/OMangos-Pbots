//! Desire taxonomy — what a bot can want.
//!
//! Each `DesireKind` names a high-level goal. It survives as the label
//! carried by [`Intention`](super::intentions::Intention) /
//! [`ForcedIntention`](super::intentions::ForcedIntention) and published
//! for inspection via `active_desire()`.

/// All possible bot desires, ordered roughly by typical priority band.
///
/// Compact enum — fits in a u8; the discriminant is published for
/// inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum DesireKind {
    // ── Survival (highest priority band) ──────────────────
    /// Self HP critical — need immediate self-preservation.
    Survive = 0,
    /// `AoE` danger, boss mechanic, overwhelmed — run away.
    FleeFromDanger = 1,

    // ── Group support ─────────────────────────────────────
    /// Party members injured — heal them.
    HealGroup = 2,
    /// Party members dead — resurrect them.
    ResurrectDead = 3,
    /// Party members debuffed — dispel them.
    DispelDebuffs = 4,
    /// Protect a specific ally taking damage.
    ProtectAlly = 5,

    // ── Combat ────────────────────────────────────────────
    /// Main tank duty — hold boss aggro.
    TankBoss = 6,
    /// DPS the current/assigned target.
    KillTarget = 7,
    /// Apply crowd control to an add or marked target.
    CrowdControl = 8,
    /// Interrupt a dangerous enemy cast.
    InterruptCast = 9,
    /// Threat dump or hold aggro as appropriate.
    ManageThreat = 10,
    /// Initiate combat by pulling the next pack.
    PullMobs = 11,

    // ── Tactical ──────────────────────────────────────────
    /// Move to a boss-mechanic-specific position.
    PositionForMechanic = 12,
    /// Execute a zone-specific duty (rune douse, suppression, etc.).
    ExecuteEncounterDuty = 13,

    // ── Maintenance ───────────────────────────────────────
    /// Eat/drink/bandage to recover HP/mana.
    RecoverResources = 14,
    /// Apply missing buffs to group.
    BuffGroup = 15,
    /// Repair gear at a vendor.
    RepairGear = 16,

    // ── World ─────────────────────────────────────────────
    /// Follow the master or group leader.
    FollowLeader = 17,
    /// Autonomously grind nearby mobs.
    GrindMobs = 18,
    /// Travel to a destination.
    Travel = 19,
    /// Nothing to do — idle at current location.
    #[default]
    Idle = 20,
}

impl DesireKind {
    /// Short human-readable name for status/monitor output.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Survive => "survive",
            Self::FleeFromDanger => "flee",
            Self::HealGroup => "heal_group",
            Self::ResurrectDead => "resurrect",
            Self::DispelDebuffs => "dispel",
            Self::ProtectAlly => "protect",
            Self::TankBoss => "tank",
            Self::KillTarget => "kill",
            Self::CrowdControl => "cc",
            Self::InterruptCast => "interrupt",
            Self::ManageThreat => "threat",
            Self::PullMobs => "pull",
            Self::PositionForMechanic => "position",
            Self::ExecuteEncounterDuty => "encounter_duty",
            Self::RecoverResources => "recover",
            Self::BuffGroup => "buff",
            Self::RepairGear => "repair",
            Self::FollowLeader => "follow",
            Self::GrindMobs => "grind",
            Self::Travel => "travel",
            Self::Idle => "idle",
        }
    }
}

impl std::fmt::Display for DesireKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_impl_works() {
        assert_eq!(DesireKind::KillTarget.to_string(), "kill");
        assert_eq!(DesireKind::HealGroup.to_string(), "heal_group");
        assert_eq!(DesireKind::Idle.to_string(), "idle");
    }
}
