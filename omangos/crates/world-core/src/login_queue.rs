//! The concurrent-player cap and the login wait queue behind it.
//!
//! When `PlayerLimit` active sessions are already in the world, the next non-GM connection is not
//! refused — it is parked in a FIFO and told its place in line (`AUTH_WAIT_QUEUE`). Every time a
//! session leaves, the head of the queue is admitted (`AUTH_OK`) and everyone behind it is renumbered.
//! A GM (`security > SEC_PLAYER`) is never queued, which is what makes the cap operable: an admin can
//! always get in to raise it.
//!
//! The whole thing is a plain data structure. It owns no sockets and does no I/O: a queued session is
//! represented only by the [`PositionSender`] it handed over, down which this type pushes new
//! positions (`0` meaning "you are in"). That keeps the upstream accounting — which is subtle, see
//! [`LoginQueue::add_session`] — testable without a runtime, a socket or a database.
//!
//! upstream: classic/src/game/World/World.cpp `World::AddSession_`, `World::AddQueuedSession`,
//! `World::RemoveQueuedSession`, `World::GetQueuedSessionPos`, `World::SetPlayerLimit`

use std::collections::HashMap;
use std::collections::VecDeque;

use tokio::sync::mpsc;

/// The channel a queued session listens on for its place in line. Each message is the session's new
/// position, with `0` meaning "admitted — send `AUTH_OK` and proceed to character select".
///
/// upstream: `WorldSession::SendAuthWaitQue(position)`, whose `position == 0` arm sends a bare
/// `AUTH_OK`.
pub type PositionSender = mpsc::UnboundedSender<u32>;

/// The receiving half of a queued session's [`PositionSender`].
pub type PositionReceiver = mpsc::UnboundedReceiver<u32>;

/// `SEC_ADMINISTRATOR`, the highest security level a negative `PlayerLimit` may encode.
/// upstream: classic/src/shared/Common.h:127 `AccountTypes::SEC_ADMINISTRATOR`.
const SEC_ADMINISTRATOR: i32 = 3;

/// `SEC_PLAYER` — the only security level that is ever queued.
/// upstream: classic/src/shared/Common.h:124 `AccountTypes::SEC_PLAYER`.
const SEC_PLAYER: u8 = 0;

/// What [`LoginQueue::add_session`] decided about a freshly authenticated connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// The session is in: send `SMSG_AUTH_RESPONSE`/`AUTH_OK` and go to character select.
    /// upstream: the `WorldSession::SendAuthOk` arm of `WorldSession::Update`.
    Admitted,
    /// The world is full: send `AUTH_WAIT_QUEUE` carrying `position` and wait for the session's
    /// [`PositionReceiver`] to yield `0`. Positions are 1-based, matching
    /// `World::GetQueuedSessionPos`.
    /// upstream: the `WorldSession::SendAuthQueued` arm of `WorldSession::Update`.
    Queued {
        /// 1-based place in line at the moment of queueing.
        position: u32,
    },
}

/// One connection the world knows about, queued or not.
struct SessionSlot {
    /// The account's security level; `SEC_PLAYER` (0) is the only one that gets queued.
    security: u8,
    /// upstream: `WorldSession::m_inQueue`.
    in_queue: bool,
    /// Where to push this session's queue position while it waits.
    positions: PositionSender,
}

/// The active-session registry and the FIFO of sessions waiting for a slot.
///
/// upstream: `World::m_sessions` + `World::m_QueuedSessions` + `World::m_playerLimit`.
pub struct LoginQueue {
    /// `PlayerLimit`: a positive value caps concurrent sessions; a value `<= 0` uncaps the count and
    /// instead encodes the *minimum security level* allowed on the realm as its negation.
    /// upstream: `World::m_playerLimit`.
    player_limit: i32,
    /// Every session by account id, queued or not. upstream: `World::m_sessions`.
    sessions: HashMap<u32, SessionSlot>,
    /// The waiting sessions, front first. upstream: `World::m_QueuedSessions`.
    queued: VecDeque<u32>,
    /// The high-water marks `.server info` reports. upstream: `World::m_maxActiveSessionCount` /
    /// `World::m_maxQueuedSessionCount`.
    max_active: usize,
    /// See [`Self::max_active`]. upstream: `World::m_maxQueuedSessionCount`.
    max_queued: usize,
}

impl LoginQueue {
    /// Builds a queue for the configured `PlayerLimit`, clamping it the way
    /// [`LoginQueue::set_player_limit`] does.
    ///
    /// upstream: `World::LoadConfigSettings`'s
    /// `SetPlayerLimit(sConfig.GetIntDefault("PlayerLimit", DEFAULT_PLAYER_LIMIT), true)`.
    #[must_use]
    pub fn new(player_limit: i32) -> Self {
        let mut queue = Self {
            player_limit: 0,
            sessions: HashMap::new(),
            queued: VecDeque::new(),
            max_active: 0,
            max_queued: 0,
        };
        queue.set_player_limit(player_limit);
        queue
    }

    /// Sets the concurrent-player cap, clamping a negative value at `-SEC_ADMINISTRATOR`, and reports
    /// whether the realm-list row needs its `allowed_security_level` rewritten — which is the case
    /// whenever the limit crosses into or out of "security level" territory, or moves between two
    /// security levels.
    ///
    /// upstream: `World::SetPlayerLimit` (the `db_update_need` expression is ported verbatim; the
    /// caller performs the `UPDATE realmlist SET allowedSecurityLevel` it gates).
    pub fn set_player_limit(&mut self, limit: i32) -> bool {
        let limit = limit.max(-SEC_ADMINISTRATOR);
        // upstream: `needUpdate || (limit < 0) != (m_playerLimit < 0) ||
        //            (limit < 0 && m_playerLimit < 0 && limit != m_playerLimit)`.
        // The `needUpdate` term is the caller's business (startup passes `true`).
        let db_update_need = (limit < 0) != (self.player_limit < 0)
            || (limit < 0 && self.player_limit < 0 && limit != self.player_limit);
        self.player_limit = limit;
        db_update_need
    }

    /// The concurrent-session cap: `0` when the limit is negative (i.e. it encodes a security level
    /// instead), meaning "uncapped". upstream: `World::GetPlayerAmountLimit`.
    #[must_use]
    pub fn player_amount_limit(&self) -> u32 {
        u32::try_from(self.player_limit).unwrap_or(0)
    }

    /// The minimum account security level allowed on the realm — `SEC_PLAYER` unless the limit is
    /// `<= 0`, in which case it is the limit's negation. upstream: `World::GetPlayerSecurityLimit`.
    #[must_use]
    pub fn player_security_limit(&self) -> u8 {
        if self.player_limit <= 0 {
            u8::try_from(-self.player_limit).unwrap_or(0)
        } else {
            SEC_PLAYER
        }
    }

    /// Whether an account of `security` is turned away by this realm's security limit: only when
    /// the realm is locked above `SEC_PLAYER` and the account sits below the lock.
    ///
    /// upstream: classic/src/game/Server/WorldSocket.cpp `WorldSocket::HandleAuthSession`
    /// (:435-438, `allowedAccountType > SEC_PLAYER && AccountTypes(security) < allowedAccountType`)
    #[must_use]
    pub fn refuses_security(&self, security: u8) -> bool {
        let limit = self.player_security_limit();
        limit > SEC_PLAYER && security < limit
    }

    /// Sessions in the world (not waiting). upstream: `World::GetActiveSessionCount`.
    #[must_use]
    pub fn active_session_count(&self) -> usize {
        self.sessions.len() - self.queued.len()
    }

    /// Sessions waiting for a slot. upstream: `World::GetQueuedSessionCount`.
    #[must_use]
    pub fn queued_session_count(&self) -> usize {
        self.queued.len()
    }

    /// The high-water mark of concurrent active sessions. upstream:
    /// `World::GetMaxActiveSessionCount`.
    #[must_use]
    pub fn max_active_session_count(&self) -> usize {
        self.max_active
    }

    /// The high-water mark of concurrent queued sessions. upstream:
    /// `World::GetMaxQueuedSessionCount`.
    #[must_use]
    pub fn max_queued_session_count(&self) -> usize {
        self.max_queued
    }

    /// `account_id`'s 1-based place in the queue, or `0` when it is not queued.
    /// upstream: `World::GetQueuedSessionPos`.
    #[must_use]
    pub fn queued_position(&self, account_id: u32) -> u32 {
        self.queued
            .iter()
            .position(|queued| *queued == account_id)
            .and_then(|index| u32::try_from(index + 1).ok())
            .unwrap_or(0)
    }

    /// Registers a freshly authenticated session and decides whether it enters the world now or
    /// waits.
    ///
    /// A session replacing one on the same account evicts the old one first (upstream kicks it);
    /// the returned `PositionSender` of the evicted slot is dropped, which is how the old
    /// connection's task learns it was displaced.
    ///
    /// The count compared against the limit is upstream's, quirks included: it is the size of the
    /// whole session map (active **and** queued) *minus one* — "so we don't count the user trying to
    /// login as a session" — except when the session being replaced was itself queued, in which case
    /// no decrement happens because [`Self::remove_queued_session`] already admitted someone in its
    /// place.
    ///
    /// upstream: `World::AddSession_` (classic/src/game/World/World.cpp:216-293)
    pub fn add_session(
        &mut self,
        account_id: u32,
        security: u8,
        positions: PositionSender,
    ) -> Admission {
        // upstream: `bool decrease_session = true;` then the replaced-session block.
        let mut decrease_session = true;
        if self.sessions.contains_key(&account_id) {
            if self.remove_queued_session(account_id) {
                decrease_session = false;
            }
            self.sessions.remove(&account_id);
        }
        self.sessions.insert(
            account_id,
            SessionSlot {
                security,
                in_queue: false,
                positions,
            },
        );

        // upstream: `uint32 Sessions = GetActiveAndQueuedSessionCount();` — the whole map.
        let mut sessions = self.sessions.len();
        let limit = self.player_amount_limit();
        if decrease_session {
            sessions = sessions.saturating_sub(1);
        }

        if limit > 0 && sessions >= limit as usize && security == SEC_PLAYER {
            self.add_queued_session(account_id);
            self.update_max_session_counters();
            let position = self.queued_position(account_id);
            tracing::debug!(account_id, position, "login queue: account parked in queue");
            return Admission::Queued { position };
        }
        self.update_max_session_counters();
        Admission::Admitted
    }

    /// Drops a session that has disconnected, admitting the head of the queue if that frees a slot.
    ///
    /// upstream: the `RemoveQueuedSession(pSession); m_sessions.erase(itr);` pair of
    /// `World::UpdateSessions`. The order matters: the queue accounting counts the departing session
    /// as still present, exactly as upstream does.
    pub fn remove_session(&mut self, account_id: u32) {
        self.remove_queued_session(account_id);
        self.sessions.remove(&account_id);
    }

    /// Parks `account_id` at the back of the queue. upstream: `World::AddQueuedSession`.
    fn add_queued_session(&mut self, account_id: u32) {
        if let Some(slot) = self.sessions.get_mut(&account_id) {
            slot.in_queue = true;
        }
        self.queued.push_back(account_id);
    }

    /// Removes `account_id` from the queue if it is waiting, then admits the head of the queue when
    /// there is room and renumbers everyone behind it. Returns whether `account_id` was actually
    /// found waiting.
    ///
    /// `account_id` is expected to still be present in [`Self::sessions`] — upstream calls this
    /// before erasing the session, and the "sessions" count below relies on that.
    ///
    /// upstream: `World::RemoveQueuedSession` (classic/src/game/World/World.cpp:313-367)
    fn remove_queued_session(&mut self, account_id: u32) -> bool {
        // upstream: `uint32 sessions = GetActiveSessionCount();`
        let mut sessions = self.active_session_count();

        let mut position = 1usize;
        let found = match self.queued.iter().position(|queued| *queued == account_id) {
            Some(index) => {
                if let Some(slot) = self.sessions.get_mut(&account_id) {
                    slot.in_queue = false;
                }
                self.queued.remove(index);
                position = index + 1;
                true
            }
            None => false,
        };

        // upstream: `if (!found && sessions) --sessions;` — the departing session was active, so its
        // slot is about to open.
        if !found && sessions > 0 {
            sessions -= 1;
        }

        // upstream: `if ((!m_playerLimit || (int32)sessions < m_playerLimit) && !m_QueuedSessions.empty())`
        let has_room = self.player_limit == 0
            || i64::try_from(sessions).unwrap_or(i64::MAX) < i64::from(self.player_limit);
        if has_room && !self.queued.is_empty() {
            if let Some(admitted) = self.queued.pop_front() {
                if let Some(slot) = self.sessions.get_mut(&admitted) {
                    slot.in_queue = false;
                    // upstream: `pop_sess->SendAuthWaitQue(0)` — the bare `AUTH_OK`.
                    let _ = slot.positions.send(0);
                }
                tracing::debug!(
                    account_id = admitted,
                    "login queue: account admitted from queue"
                );
            }
            position = 1;
        }

        // upstream: the trailing `for (; iter != end; ++iter, ++position) SendAuthWaitQue(position)`
        // — everyone from the removal point (or the front, if someone was just admitted) onward.
        let renumber_from = position.saturating_sub(1);
        let tail: Vec<(usize, u32)> = self
            .queued
            .iter()
            .enumerate()
            .skip(renumber_from)
            .map(|(index, account)| (index, *account))
            .collect();
        for (index, account) in tail {
            if let Some(slot) = self.sessions.get(&account) {
                let _ = slot
                    .positions
                    .send(u32::try_from(index + 1).unwrap_or(u32::MAX));
            }
        }

        found
    }

    /// upstream: `World::UpdateMaxSessionCounters`.
    fn update_max_session_counters(&mut self) {
        self.max_active = self.max_active.max(self.active_session_count());
        self.max_queued = self.max_queued.max(self.queued.len());
    }

    /// The account ids of every session at or below `security`, for the kick sweep that follows a
    /// `.server plimit <security>` and the one `ShutdownServ` runs. upstream: the
    /// `itr->second->GetSecurity() < sec` filter of `World::KickAllLess`.
    #[must_use]
    pub fn accounts_below_security(&self, security: u8) -> Vec<u32> {
        self.sessions
            .iter()
            .filter(|(_, slot)| slot.security < security)
            .map(|(account_id, _)| *account_id)
            .collect()
    }

    /// Every session's account id. upstream: the full sweep of `World::KickAll`.
    #[must_use]
    pub fn accounts(&self) -> Vec<u32> {
        self.sessions.keys().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session whose position channel we can drain.
    fn session() -> (PositionSender, PositionReceiver) {
        mpsc::unbounded_channel()
    }

    /// Every position message pushed to a queued session so far.
    fn drain(rx: &mut PositionReceiver) -> Vec<u32> {
        let mut seen = Vec::new();
        while let Ok(position) = rx.try_recv() {
            seen.push(position);
        }
        seen
    }

    /// The cap admits exactly `PlayerLimit` sessions and queues the rest, in arrival order.
    ///
    /// upstream: `World::AddSession_`'s
    /// `if (pLimit > 0 && Sessions >= pLimit && s->GetSecurity() == SEC_PLAYER) AddQueuedSession(s)`.
    #[test]
    fn the_queue_admits_up_to_the_limit_and_queues_past_it() {
        // Arrange: a two-player realm.
        let mut queue = LoginQueue::new(2);
        let (first, _first_rx) = session();
        let (second, _second_rx) = session();
        let (third, _third_rx) = session();
        let (fourth, _fourth_rx) = session();

        // Act / Assert: the first two get in.
        assert_eq!(queue.add_session(1, SEC_PLAYER, first), Admission::Admitted);
        assert_eq!(
            queue.add_session(2, SEC_PLAYER, second),
            Admission::Admitted
        );
        assert_eq!(queue.active_session_count(), 2);

        // The third and fourth wait, numbered from one in arrival order.
        assert_eq!(
            queue.add_session(3, SEC_PLAYER, third),
            Admission::Queued { position: 1 }
        );
        assert_eq!(
            queue.add_session(4, SEC_PLAYER, fourth),
            Admission::Queued { position: 2 }
        );
        assert_eq!(queue.active_session_count(), 2);
        assert_eq!(queue.queued_session_count(), 2);
        assert_eq!(queue.queued_position(4), 2);
        // A session that is not waiting has no position at all.
        assert_eq!(queue.queued_position(1), 0);
    }

    /// A departure admits the head of the queue (position `0`) and renumbers the tail.
    ///
    /// upstream: `World::RemoveQueuedSession`'s `pop_sess->SendAuthWaitQue(0)` followed by the
    /// renumbering loop.
    #[test]
    fn a_departure_admits_the_head_of_the_queue_and_renumbers_the_tail() {
        // Arrange: a full one-player realm with two waiting.
        let mut queue = LoginQueue::new(1);
        let (first, _first_rx) = session();
        let (second, mut second_rx) = session();
        let (third, mut third_rx) = session();
        queue.add_session(1, SEC_PLAYER, first);
        queue.add_session(2, SEC_PLAYER, second);
        queue.add_session(3, SEC_PLAYER, third);
        assert_eq!(queue.queued_session_count(), 2);
        // Nothing has been pushed yet — the initial position rode back on `Admission::Queued`.
        assert!(drain(&mut second_rx).is_empty());
        assert!(drain(&mut third_rx).is_empty());

        // Act: the in-world session disconnects.
        queue.remove_session(1);

        // Assert: the head is admitted and the one behind it moves up to first place.
        assert_eq!(drain(&mut second_rx), vec![0]);
        assert_eq!(drain(&mut third_rx), vec![1]);
        assert_eq!(queue.queued_session_count(), 1);
        assert_eq!(queue.queued_position(3), 1);
    }

    /// A GM is never parked, so an administrator can always get in to raise the cap.
    ///
    /// upstream: the `&& s->GetSecurity() == SEC_PLAYER` conjunct of the queue test.
    #[test]
    fn a_gm_is_never_queued() {
        // Arrange: a realm that is already full.
        let mut queue = LoginQueue::new(1);
        let (player, _player_rx) = session();
        queue.add_session(1, SEC_PLAYER, player);

        // Act
        let (gm, _gm_rx) = session();
        let admission = queue.add_session(2, 2, gm);

        // Assert
        assert_eq!(admission, Admission::Admitted);
        assert_eq!(queue.queued_session_count(), 0);
    }

    /// A limit of zero (or a negative one, which encodes a security level instead) uncaps the count.
    /// upstream: `World::GetPlayerAmountLimit` returning `0` for a negative `m_playerLimit`, and the
    /// `pLimit > 0` guard.
    #[test]
    fn a_non_positive_limit_never_queues_anyone() {
        // Arrange
        let mut queue = LoginQueue::new(0);

        // Act / Assert
        for account_id in 1..=5 {
            let (tx, _rx) = session();
            assert_eq!(
                queue.add_session(account_id, SEC_PLAYER, tx),
                Admission::Admitted
            );
        }
        assert_eq!(queue.queued_session_count(), 0);

        // A negative limit is a security floor, not a count.
        let mut gated = LoginQueue::new(-2);
        assert_eq!(gated.player_amount_limit(), 0);
        assert_eq!(gated.player_security_limit(), 2);
        let (tx, _rx) = session();
        assert_eq!(gated.add_session(1, SEC_PLAYER, tx), Admission::Admitted);
    }

    /// The negative-limit clamp and the realm-list rewrite signal.
    /// upstream: `World::SetPlayerLimit`.
    #[test]
    fn the_player_limit_clamps_at_administrator_and_signals_realmlist_rewrites() {
        // Arrange: a normal positive cap.
        let mut queue = LoginQueue::new(100);
        assert_eq!(queue.player_amount_limit(), 100);
        assert_eq!(queue.player_security_limit(), SEC_PLAYER);

        // Act / Assert: crossing into security-level territory needs the realm-list row rewritten.
        assert!(queue.set_player_limit(-2));
        assert_eq!(queue.player_security_limit(), 2);
        // Moving between two security levels needs it too.
        assert!(queue.set_player_limit(-1));
        // Staying positive does not.
        assert!(queue.set_player_limit(50));
        assert!(!queue.set_player_limit(80));
        // Below `-SEC_ADMINISTRATOR` clamps rather than encoding a level that does not exist.
        queue.set_player_limit(-99);
        assert_eq!(queue.player_security_limit(), 3);
    }

    /// A reconnect on an account that is already waiting keeps the realm's accounting straight: the
    /// old slot leaves the queue (admitting whoever is behind it), and the new one is judged without
    /// the extra decrement.
    ///
    /// upstream: `World::AddSession_`'s `decrease_session` flag.
    #[test]
    fn a_reconnect_replaces_the_queued_slot_it_displaces() {
        // Arrange: a full one-player realm with account 2 waiting.
        let mut queue = LoginQueue::new(1);
        let (first, _first_rx) = session();
        let (second, mut second_rx) = session();
        queue.add_session(1, SEC_PLAYER, first);
        assert_eq!(
            queue.add_session(2, SEC_PLAYER, second),
            Admission::Queued { position: 1 }
        );

        // Act: account 2 reconnects while still waiting.
        let (again, _again_rx) = session();
        let admission = queue.add_session(2, SEC_PLAYER, again);

        // Assert: it is back at the head of the queue, and there is still exactly one waiter.
        assert_eq!(admission, Admission::Queued { position: 1 });
        assert_eq!(queue.queued_session_count(), 1);
        assert_eq!(queue.active_session_count(), 1);
        // The displaced channel was never told it was admitted.
        assert!(drain(&mut second_rx).is_empty());
    }

    /// The high-water marks `.server info` reports track both counts.
    /// upstream: `World::UpdateMaxSessionCounters`.
    #[test]
    fn the_session_high_water_marks_track_both_counts() {
        // Arrange
        let mut queue = LoginQueue::new(1);
        let (first, _first_rx) = session();
        let (second, _second_rx) = session();
        queue.add_session(1, SEC_PLAYER, first);
        queue.add_session(2, SEC_PLAYER, second);

        // Act: both leave.
        queue.remove_session(2);
        queue.remove_session(1);

        // Assert: the peaks survive the departures.
        assert_eq!(queue.max_active_session_count(), 1);
        assert_eq!(queue.max_queued_session_count(), 1);
    }
}
