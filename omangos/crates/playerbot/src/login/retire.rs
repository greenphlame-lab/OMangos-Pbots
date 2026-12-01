//! Bots that asked to leave the world: the brain's side of the one logout owner.
//!
//! The login manager is the only thing that logs a random bot out (design D19-D22). A bot's brain
//! can still have a reason to go: a dead wild bot that has found no way to revive where no human
//! can see it (design D23 — quiet death recovery) asks to log out rather than lie dead in view.
//! It files a request here; the population planner ([`super::population`]) takes the requests on
//! its next tick and logs each requester out through its usual gate — never in a human's sight,
//! never a human's groupmate, never a pinned or battleground bot. A bot that recovered after all
//! withdraws its request.
//!
//! Process-wide, like [`crate::human_presence`]: the bot brains tick on the map threads and the
//! planner on the login manager's thread. Low guids only; nothing else is stored.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use parking_lot::Mutex;

static REQUESTS: OnceLock<Mutex<BTreeSet<u32>>> = OnceLock::new();

fn requests() -> &'static Mutex<BTreeSet<u32>> {
    REQUESTS.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Bot `guid` (low guid) asks to log out. Idempotent.
pub fn request(guid: u32) {
    if guid != 0 {
        requests().lock().insert(guid);
    }
}

/// Bot `guid` no longer needs to log out (it recovered).
pub fn withdraw(guid: u32) {
    requests().lock().remove(&guid);
}

/// Whether bot `guid` has an open request.
#[must_use]
pub fn is_requested(guid: u32) -> bool {
    requests().lock().contains(&guid)
}

/// Every open request, leaving them open: a request stays until its bot logs out
/// ([`done`]) or withdraws it.
#[must_use]
pub fn open() -> BTreeSet<u32> {
    requests().lock().clone()
}

/// Bot `guid` has logged out: its request is settled.
pub fn done(guid: u32) {
    withdraw(guid);
}

#[cfg(test)]
mod tests {
    use super::*;

    // The registry is process-wide; each test uses its own guids.
    #[test]
    fn a_request_stays_open_until_done_or_withdrawn() {
        request(9_000_001);
        request(9_000_002);
        assert!(open().contains(&9_000_001));
        done(9_000_001);
        assert!(!is_requested(9_000_001));
        withdraw(9_000_002);
        assert!(!is_requested(9_000_002));
    }

    #[test]
    fn guid_zero_is_never_filed() {
        request(0);
        assert!(!is_requested(0));
    }
}
