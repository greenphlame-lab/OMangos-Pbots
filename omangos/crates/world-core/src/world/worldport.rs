//! `worldport` teleport policy, relocated verbatim from [`super`](super).
//!
//! The `CMSG_WORLD_TELEPORT` decision (taxi-flying guard, then the admin-tier gate) split out so the
//! map task's executor stays thin and the gate is unit-testable. Byte-identical moves — bodies, doc
//! comments, and `upstream:` provenance tags are carried unchanged.

/// The outcome of a `CMSG_WORLD_TELEPORT` (`worldport`) request, before any side effects. Splitting
/// the policy out keeps [`MapTask::world_teleport`] a thin executor and makes the gate unit-testable.
/// upstream: `WorldSession::HandleWorldTeleportOpcode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorldportDecision {
    /// The requester is mid-taxi-flight; the command is silently ignored. upstream: the `IsTaxiFlying`
    /// early `return`.
    IgnoredInFlight,
    /// The requester is below `SEC_ADMINISTRATOR`; they are told they lack permission. upstream: the
    /// `else SendNotification(LANG_YOU_NOT_HAVE_PERMISSION)` arm.
    NoPermission,
    /// The requester is an admin and not in flight; perform the teleport. upstream: the
    /// `GetSecurity() >= SEC_ADMINISTRATOR` `TeleportTo` arm.
    Teleport,
}

/// Decides what a `worldport` request does, from the requester's GM tier and whether they are flying.
/// The taxi-flying guard takes precedence (it returns before the security check upstream).
/// upstream: `WorldSession::HandleWorldTeleportOpcode`.
pub(crate) fn worldport_decision(security_level: u8, in_flight: bool) -> WorldportDecision {
    if in_flight {
        WorldportDecision::IgnoredInFlight
    } else if security_level >= crate::commands::security::ADMINISTRATOR {
        WorldportDecision::Teleport
    } else {
        WorldportDecision::NoPermission
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands;

    #[test]
    fn worldport_ignores_a_request_while_in_flight() {
        // Arrange / Act: the taxi-flying guard takes precedence over the tier check.
        let decision = worldport_decision(commands::security::ADMINISTRATOR, true);

        // Assert
        assert_eq!(decision, WorldportDecision::IgnoredInFlight);
    }

    #[test]
    fn worldport_teleports_an_admin_on_the_ground() {
        // Arrange / Act
        let decision = worldport_decision(commands::security::ADMINISTRATOR, false);

        // Assert
        assert_eq!(decision, WorldportDecision::Teleport);
    }

    #[test]
    fn worldport_refuses_a_non_admin_on_the_ground() {
        // Arrange / Act: a gamemaster (below administrator) cannot worldport.
        let decision = worldport_decision(commands::security::GAMEMASTER, false);

        // Assert
        assert_eq!(decision, WorldportDecision::NoPermission);
    }
}
