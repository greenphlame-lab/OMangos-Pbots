//! Per-map player-interaction state, extracted from [`MapState`](super::MapState).
//!
//! The pending consensual 1v1 player interactions a map tracks — trade windows and duels — grouped
//! into one owned sub-struct. Pure data grouping; the trade/duel handlers stay on `MapState`.
//! Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use super::DuelEnd;
use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::Position;
use crate::trade;

/// A map's pending player-to-player interaction sessions.
#[derive(Default)]
pub(crate) struct InteractionState {
    /// In-progress player-to-player trades. Two entries exist per trade (one per participant,
    /// mirroring `Player::m_trade`); the value's `trader` field points at the partner.
    pub(crate) trades: HashMap<ObjectGuid, trade::TradeData>,
    /// Active and pending duels, keyed by the initiator; both participants resolve through
    /// `duel_of`. upstream: the per-player `Player::duel`.
    pub(crate) duels: HashMap<ObjectGuid, Duel>,
}

/// An in-progress (or pending) duel between two players. Stored once per duel, keyed by the
/// initiator; the opponent is found via [`MapState::duel_of`]. upstream: the shared `DuelInfo`
/// both `Player::duel` pointers reference.
pub(crate) struct Duel {
    /// The player who cast Challenge to a Duel.
    pub(crate) initiator: ObjectGuid,
    /// The challenged player.
    pub(crate) opponent: ObjectGuid,
    /// The duel-flag game object planted between them (`PLAYER_DUEL_ARBITER`).
    pub(crate) arbiter: ObjectGuid,
    /// The flag's position — the out-of-bounds radius is measured from here.
    pub(crate) arbiter_pos: Position,
    /// Set when the opponent accepts; the duel goes live 3 s later. upstream: `duel->startTimer`.
    pub(crate) start_timer: Option<Instant>,
    /// Whether the countdown has elapsed and the duel is live. upstream: `duel->startTime != 0`.
    pub(crate) started: bool,
    /// When each side first strayed past the bounds (10 s out of range forfeits). Keyed by the
    /// straying player. upstream: `duel->outOfBound`.
    pub(crate) out_of_bound: HashMap<ObjectGuid, Instant>,
    /// Whether the duel flag has been seen on the field. The flag is loaded off-task, so a fresh
    /// request has no flag object for its first ticks; only a flag that was there and is gone
    /// forfeits the duel. upstream: `EffectDuel` places the flag synchronously, so its
    /// `CheckDuelDistance` missing-arbiter arm never sees that gap.
    pub(crate) arbiter_placed: bool,
}

/// How a duel ended, for [`MapState::duel_complete`]. upstream: `DuelCompleteType`.
#[derive(Clone, Copy)]
pub(crate) enum DuelOutcome {
    /// Declined before the countdown (no winner, no winner packet). upstream: `DUEL_INTERRUPTED`.
    Interrupted,
    /// A winner was decided; the field is the loser. The reason is `Won` (knockout/forfeit) or
    /// `Fled` (left the bounds). upstream: `DUEL_WON` / `DUEL_FLED`.
    Decided(ObjectGuid, DuelEnd),
}
