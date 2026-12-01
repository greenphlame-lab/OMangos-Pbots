//! Game-event scheduling: which world events (seasonal holidays, spawn rotations) are active at a
//! given moment, and which spawns each event adds or removes.
//!
//! Activity is a pure function of wall-clock time — a fixed or computed yearly window plus an
//! `occurence`/`length` repetition inside it — so every map task evaluates it locally against the
//! shared immutable [`GameEventStore`]; there is no event-manager task and no shared mutable
//! state. Operator-started events (`schedule_type` 0) are never admitted by the clock — they are
//! [`Schedule::Never`] — and reach the world only through the force-toggle the map task layers on
//! top of [`GameEventStore::active_set`] (`.event start`/`.event stop`, and the Ahn'Qiraj / Scourge
//! Invasion orchestration).
//!
//! Every schedule-driven event reconstructs its *activity* from the clock alone, and a forced one is
//! dropped by a restart. What the clock cannot reconstruct is whether an event found active at boot
//! was already running or opened its window during the downtime, and that decides whether its
//! `game_event_mail` letters go out — so exactly that much is persisted, in `game_event_status`
//! ([`take_active_at_shutdown`] / [`record_active_events`] / [`spawn_event_status_write`]).
//!
//! One consequence of an event flipping is **not** per-map: the `game_event_mail` rows it posts. A
//! mass mail is a realm-wide fact and would be sent once per loaded map if it were decided here, so
//! this module only *holds* the rows ([`GameEventStore::event_mails`]) and the world registry owns
//! the flip that fires them — see `world::mass_mail_state`.
//!
//! upstream: classic/src/game/GameEvents/GameEventMgr.cpp (`GameEventMgr`)

use std::collections::{HashMap, HashSet};

use jiff::civil;
use jiff::tz::TimeZone;
use sqlx::PgPool;

/// `game_event.occurence`/`length` are stored in minutes.
const MINUTE: i64 = 60;

/// upstream: GameEventMgr.h (`GameEventScheduleType`)
mod schedule_type {
    /// Started and stopped by an operator only.
    pub const SERVERSIDE: i32 = 0;
    /// Fixed start/end dates from `game_event_time`.
    pub const DATE: i32 = 1;
    /// `game_event_time` dates transposed into the current year.
    pub const YEARLY: i32 = 11;
    /// Second new moon after the winter solstice, China time.
    pub const LUNAR_NEW_YEAR: i32 = 12;
    /// Easter Sunday by the Gauss algorithm.
    pub const EASTER: i32 = 13;
}

/// The schedule and linkage of every `game_event`, plus event-gated quests and event mails.
pub struct GameEventStore {
    events: HashMap<u16, GameEvent>,
    /// Quests offered only while their event runs (`game_event_quest`).
    event_quests: HashMap<u32, u16>,
    /// Mass mails posted when an event starts, by event id (`game_event_mail`).
    ///
    /// Upstream indexes these by `m_gameEvents.size() + event_id - 1`, an array laid out so a
    /// *negative* event id (the "event stopped" pass) addresses its own slot — `UnApplyEvent` calls
    /// `SendEventMails(-event_id)`. The loader reads the `event` column as a `uint16`, so it can only
    /// ever fill the positive half; the stop pass therefore always finds an empty list. Keying by the
    /// signed id reproduces that exactly, without the offset arithmetic.
    ///
    /// upstream: `GameEventMgr::m_gameEventMails`
    event_mails: HashMap<i16, Vec<GameEventMail>>,
}

/// One `game_event_mail` row: a mass mail an event posts to everyone its filter names.
///
/// upstream: classic/src/game/GameEvents/GameEventMgr.h `GameEventMail`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameEventMail {
    /// Which races receive it (`1 << (race - 1)` bits).
    pub race_mask: u32,
    /// When non-zero, only characters who have been *rewarded* this quest receive it.
    pub quest_id: u32,
    /// `MailTemplate.dbc` id the client renders, and the `mail_loot_template` key.
    pub mail_template_id: u32,
    /// The `creature_template` entry the letter is from.
    pub sender_entry: u32,
}

struct GameEvent {
    schedule: Schedule,
    occurence_secs: i64,
    length_secs: i64,
    /// Event that must itself be active for this one to run (0 = none).
    linked_to: u16,
    /// `Holidays.dbc` id this event represents (0 = not a holiday). upstream: `game_event.holiday`,
    /// read by `GameEventMgr::IsActiveHoliday`.
    holiday: u16,
    /// Whether the row is one an operator may name at all — upstream's `GameEventData::isValid()`,
    /// which is `scheduleType == SERVERSIDE || length > 0` and nothing else.
    ///
    /// Deliberately NOT the same question as "can this ever auto-start": a row whose `occurence` is
    /// 0, or whose `occurence < length`, is permanently inactive ([`Schedule::Never`]) yet still
    /// `isValid()`, and `.event start` accepts it. Conflating the two would make `.event start`
    /// refuse rows upstream starts.
    ///
    /// upstream: classic/src/game/GameEvents/GameEventMgr.h `GameEventData::isValid`
    valid: bool,
}

/// When an event's outer window opens and closes. Within the window the event repeats every
/// `occurence` minutes for `length` minutes (for most holidays the first repetition spans the
/// whole window).
enum Schedule {
    /// Never auto-active: operator-started (`SERVERSIDE`), disabled (`occurence` 0), or invalid
    /// rows. upstream: `GameEventMgr::LoadFromDB` validity rules.
    Never,
    /// Fixed window from `game_event_time`, in server-local civil time.
    Window {
        start: civil::DateTime,
        end: civil::DateTime,
    },
    /// The `game_event_time` window transposed into the queried year.
    Yearly {
        start: civil::DateTime,
        end: civil::DateTime,
    },
    /// 21 days from the second new moon after the winter solstice (China is UTC+8).
    LunarNewYear,
    /// One week from Easter Sunday.
    Easter,
}

impl GameEventStore {
    /// A store with no events: nothing is ever active, no quests are gated.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            events: HashMap::new(),
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        }
    }

    /// Loads `game_event`, `game_event_time`, and `game_event_quest`. Rows the reference would
    /// reject (zero `length`, `occurence < length`, unknown schedule) are voided with a log line,
    /// matching its load-time validation.
    ///
    /// upstream: `GameEventMgr::LoadFromDB`
    ///
    /// # Errors
    /// Returns the database error if any query fails.
    #[expect(
        clippy::too_many_lines,
        reason = "three table loads with the reference's row validation; one load step"
    )]
    pub async fn load(pool: &PgPool) -> Result<Self, sqlx::Error> {
        let mut windows: HashMap<u16, (civil::DateTime, civil::DateTime)> = HashMap::new();
        for row in sqlx::query!(
            r#"SELECT entry, start_time::text AS "start_time!", end_time::text AS "end_time!"
               FROM vanilla.game_event_time"#
        )
        .fetch_all(pool)
        .await?
        {
            let (Ok(entry), Ok(start), Ok(end)) = (
                u16::try_from(row.entry),
                parse_db_datetime(&row.start_time),
                parse_db_datetime(&row.end_time),
            ) else {
                tracing::warn!(entry = row.entry, "game_event_time row unusable, skipped");
                continue;
            };
            windows.insert(entry, (start, end));
        }

        let mut events = HashMap::new();
        for row in sqlx::query!(
            "SELECT entry, schedule_type, occurence, length, linkedto, holiday FROM vanilla.game_event"
        )
        .fetch_all(pool)
        .await?
        {
            // Entry 0 is reserved upstream; negative ids cannot occur in valid data.
            let Ok(entry) = u16::try_from(row.entry) else {
                continue;
            };
            if entry == 0 {
                continue;
            }
            let occurence = row.occurence;
            let length = row.length;
            let schedule_type = row.schedule_type;
            // upstream: `GameEventMgr::LoadFromDB` validity checks — three independent rejects, each
            // pushing the row's start to FAR_FUTURE (permanently inactive). They are mirrored here
            // with distinct log lines onto a single `Schedule::Never`, which reproduces the
            // permanently-inactive state exactly.
            let schedule = match schedule_type {
                // `occurence == 0` → "disabled" (any schedule type); upstream also rewrites
                // `occurence = length`, a no-op once the row is permanently inactive.
                _ if occurence == 0 => {
                    tracing::info!(entry, "game event disabled (occurence 0)");
                    Schedule::Never
                }
                // `length == 0` (non-serverside) → length>0 is the validity check.
                _ if schedule_type != schedule_type::SERVERSIDE && length == 0 => {
                    tracing::warn!(
                        entry,
                        "`game_event` game event has length 0 and can't be used"
                    );
                    Schedule::Never
                }
                // `occurence < length` is useless; this also asserts `occurence > 0`.
                _ if occurence < length => {
                    tracing::warn!(
                        entry,
                        occurence,
                        length,
                        "`game_event` game event has occurence < length and can't be used"
                    );
                    Schedule::Never
                }
                schedule_type::SERVERSIDE => Schedule::Never,
                schedule_type::DATE | schedule_type::YEARLY => match windows.get(&entry).copied() {
                    Some((start, end)) if schedule_type == schedule_type::DATE => {
                        Schedule::Window { start, end }
                    }
                    Some((start, end)) => Schedule::Yearly { start, end },
                    // Upstream's DATE/YEARLY arm is a bare `break; // loaded from table`, so a row
                    // with no `game_event_time` keeps its default `start`/`end` of 0 and can never
                    // satisfy `start < now < end` — permanently inactive, but still a row
                    // `IsValidEvent` accepts and `.event start` can name. Dropping the row outright
                    // (which this used to do) hid it from the operator surface as well as the clock.
                    None => {
                        tracing::warn!(entry, "date-scheduled game event has no game_event_time");
                        Schedule::Never
                    }
                },
                schedule_type::LUNAR_NEW_YEAR => Schedule::LunarNewYear,
                schedule_type::EASTER => Schedule::Easter,
                // The Darkmoon Faire schedule kinds (2..=9) have no rows in this classic-db.
                other => {
                    tracing::warn!(
                        entry,
                        schedule_type = other,
                        "unsupported game event schedule"
                    );
                    Schedule::Never
                }
            };
            events.insert(
                entry,
                GameEvent {
                    schedule,
                    occurence_secs: occurence * MINUTE,
                    length_secs: length * MINUTE,
                    linked_to: u16::try_from(row.linkedto).unwrap_or(0),
                    holiday: u16::try_from(row.holiday).unwrap_or(0),
                    // upstream: `GameEventData::isValid()` — read off the raw columns, NOT off
                    // `schedule`, because the three "permanently inactive" rewrites above leave a
                    // row valid.
                    valid: schedule_type == schedule_type::SERVERSIDE || length > 0,
                },
            );
        }

        let mut event_quests = HashMap::new();
        for row in sqlx::query!("SELECT quest, event FROM vanilla.game_event_quest")
            .fetch_all(pool)
            .await?
        {
            let (Ok(quest), Ok(event)) = (u32::try_from(row.quest), u16::try_from(row.event))
            else {
                tracing::warn!(
                    quest = row.quest,
                    event = row.event,
                    "bad game_event_quest row"
                );
                continue;
            };
            event_quests.insert(quest, event);
        }

        let event_mails = load_event_mails(pool, &events).await?;

        tracing::info!(
            events = events.len(),
            event_quests = event_quests.len(),
            event_mails = event_mails.values().map(Vec::len).sum::<usize>(),
            "loaded game events"
        );
        Ok(Self {
            events,
            event_quests,
            event_mails,
        })
    }

    /// The events active at `now`, given the events that were active on the previous check.
    ///
    /// `linkedTo` is a *start gate*, not a continuous dependency: an event is admitted only if its
    /// own window is open and either it has no link or its linked parent was active last check; once
    /// admitted it keeps running until its own window closes, regardless of the parent. A parent
    /// going inactive does **not** stop a child whose own window is still open.
    ///
    /// upstream: `GameEventMgr::Update` — the `linkedTo` test (`linkedTo == 0 ||
    /// IsActiveEvent(linkedTo)`) gates only the `!IsActiveEvent(itr)` admit branch; `StopEvent`
    /// fires solely on `CheckOneGameEvent` returning false (the event's own window). The gate is
    /// evaluated against the prior active set rather than the in-pass set, which differs from
    /// upstream only in the negligible one-tick cross-the-minute facet noted in the parity report.
    #[must_use]
    pub fn active_set(
        &self,
        prior: &HashSet<u16>,
        now: jiff::Timestamp,
        tz: &TimeZone,
    ) -> HashSet<u16> {
        self.events
            .iter()
            .filter(|(id, event)| {
                // CheckOneGameEvent: the event's own window must be open.
                if !event.in_window(now, tz) {
                    return false;
                }
                // Already active and still in window — keep running (no re-gate on the parent).
                if prior.contains(id) {
                    return true;
                }
                // Admitting a fresh event: the link gate is checked against the prior active set.
                event.linked_to == 0 || prior.contains(&event.linked_to)
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// A store of serverside-only rows: each is a valid event an operator may name, and none can
    /// ever be admitted by the clock ([`Schedule::Never`]) — the exact shape `.event start` and
    /// `.event stop` exist for, and the shape the whole Ahn'Qiraj / Scourge Invasion family takes in
    /// the live data. Crate test harness only.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_serverside_events(ids: &[u16]) -> Self {
        Self {
            events: ids
                .iter()
                .map(|&id| {
                    (
                        id,
                        GameEvent {
                            schedule: Schedule::Never,
                            // `game_event.occurence` 525600 (a year), `length` 0 — the live rows.
                            occurence_secs: 525_600 * MINUTE,
                            length_secs: 0,
                            linked_to: 0,
                            holiday: 0,
                            valid: true,
                        },
                    )
                })
                .collect(),
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        }
    }

    /// Attaches `game_event_mail` rows to an already-built test store, keyed by the signed event id
    /// the mail flip looks them up with. Crate test harness only.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_event_mails(mut self, event_id: i16, mails: Vec<GameEventMail>) -> Self {
        self.event_mails.insert(event_id, mails);
        self
    }

    /// A store holding one clock-scheduled event that is active at any instant of any year — the
    /// "already running when the server came up" shape, which the registry must treat as a resume.
    /// Crate test harness only.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn always_active_event(id: u16) -> Self {
        let year = 365 * 24 * 60;
        let mut store = Self::empty();
        store.events.insert(
            id,
            GameEvent {
                schedule: Schedule::Yearly {
                    start: civil::date(2000, 1, 1).at(0, 0, 1, 0),
                    end: civil::date(2000, 12, 31).at(23, 59, 59, 0),
                },
                occurence_secs: year * MINUTE,
                length_secs: year * MINUTE,
                linked_to: 0,
                holiday: 0,
                valid: true,
            },
        );
        store
    }

    /// Whether `event` is a row an operator may name in `.event <id>` / `.event start|stop <id>`.
    ///
    /// This is upstream's `isValid()` (`scheduleType == SERVERSIDE || length > 0`), not
    /// "can auto-start": a disabled row (`occurence` 0) is permanently inactive yet still valid, and
    /// `.event start` on it is exactly how an operator runs a serverside-only event.
    ///
    /// upstream: classic/src/game/GameEvents/GameEventMgr.h `GameEventMgr::IsValidEvent`
    #[must_use]
    pub fn is_valid_event(&self, event: u16) -> bool {
        self.events.get(&event).is_some_and(|event| event.valid)
    }

    /// Every valid event id, ascending — the rows `.event list all` walks.
    ///
    /// upstream: `HandleEventListCommand`'s `for (event_id = 0; event_id < events.size(); ++event_id)`
    /// with its `if (!sGameEventMgr.IsValidEvent(event_id)) continue;` skip.
    #[must_use]
    pub fn valid_event_ids(&self) -> Vec<u16> {
        let mut ids: Vec<u16> = self
            .events
            .iter()
            .filter(|(_, event)| event.valid)
            .map(|(&id, _)| id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The event a quest is gated behind, if any (`game_event_quest`).
    #[must_use]
    pub fn quest_event(&self, quest: u32) -> Option<u16> {
        self.event_quests.get(&quest).copied()
    }

    /// The mass mails an event posts when it flips. `event_id` is the **signed** id upstream passes:
    /// positive from `ApplyNewEvent` (a start), negative from `UnApplyEvent` (a stop). Only the
    /// positive half can ever hold rows, so a stop always yields nothing.
    ///
    /// upstream: `GameEventMgr::SendEventMails`'s `m_gameEventMails[internal_event_id]` lookup
    #[must_use]
    pub fn event_mails(&self, event_id: i16) -> &[GameEventMail] {
        self.event_mails
            .get(&event_id)
            .map_or(&[][..], Vec::as_slice)
    }

    /// Whether any currently-applied event represents the given `Holidays.dbc` id (0 never matches).
    /// upstream: `GameEventMgr::IsActiveHoliday`.
    #[must_use]
    pub fn is_active_holiday(&self, applied: &HashSet<u16>, holiday: u16) -> bool {
        holiday != 0
            && applied.iter().any(|event| {
                self.events
                    .get(event)
                    .is_some_and(|game_event| game_event.holiday == holiday)
            })
    }
}

impl GameEvent {
    /// upstream: `GameEventMgr::CheckOneGameEvent` — strictly inside the window, and within the
    /// `length` head of the current `occurence` period.
    fn in_window(&self, now: jiff::Timestamp, tz: &TimeZone) -> bool {
        let Some((start, end)) = self.schedule.window(now, tz) else {
            return false;
        };
        let now = now.as_second();
        start < now && now < end && (now - start) % self.occurence_secs < self.length_secs
    }
}

impl Schedule {
    /// Resolves the outer window to unix seconds, computing the year-dependent holidays from
    /// `now`'s year. upstream: `GameEventMgr::ComputeEventStartAndEndTime`.
    fn window(&self, now: jiff::Timestamp, tz: &TimeZone) -> Option<(i64, i64)> {
        match *self {
            Self::Never => None,
            Self::Window { start, end } => Some((local_secs(start, tz)?, local_secs(end, tz)?)),
            Self::Yearly { start, end } => {
                let year = now.to_zoned(tz.clone()).year();
                let start = start.with().year(year).build().ok()?;
                let end = end.with().year(year).build().ok()?;
                Some((local_secs(start, tz)?, local_secs(end, tz)?))
            }
            Self::LunarNewYear => {
                let year = now.to_zoned(tz.clone()).year();
                let start = lunar_new_year(year)?;
                let end = start.checked_add(jiff::Span::new().days(21)).ok()?;
                Some((
                    local_secs(start.to_datetime(civil::Time::midnight()), tz)?,
                    local_secs(end.to_datetime(civil::Time::midnight()), tz)?,
                ))
            }
            Self::Easter => {
                // upstream takes the year from `gmtime` (UTC), unlike Lunar New Year's `localtime`.
                let year = now.to_zoned(TimeZone::UTC).year();
                let start = gauss_easter(year)?;
                let end = start.checked_add(jiff::Span::new().days(7)).ok()?;
                Some((
                    local_secs(start.to_datetime(civil::Time::midnight()), tz)?,
                    local_secs(end.to_datetime(civil::Time::midnight()), tz)?,
                ))
            }
        }
    }
}

/// Loads `game_event_mail` — the mass mails an event posts when it starts — applying the
/// reference's row validation.
///
/// Four of upstream's five rejects are reproduced: event id 0, an id no `game_event` row backs, a
/// `raceMask` naming no playable race, and a `senderEntry` no `creature_template` row backs. The
/// fifth, `sMailTemplateStore.LookupEntry(mailTemplateId)`, cannot be: `MailTemplate.dbc` is not one
/// of the DBCs this port reads, so there is nothing to look the id up in. A bad `mailTemplateId`
/// therefore survives the load here and produces a letter the client renders blank, which is what
/// upstream's *unvalidated* fields (the loot rows keyed off it) already do.
///
/// This is a **runtime** `sqlx::query`, not the compile-time-checked macro the sibling
/// `game_event`/`game_event_quest` loads use: a new macro query would have to be baked into the
/// committed `.sqlx` cache, and regenerating it is forbidden in this workspace. The statement is
/// proven against the real schema by `the_game_event_mail_query_decodes_against_the_live_schema`.
///
/// upstream: `GameEventMgr::LoadFromDB` (the `game_event_mail` block)
async fn load_event_mails(
    pool: &PgPool,
    events: &HashMap<u16, GameEvent>,
) -> Result<HashMap<i16, Vec<GameEventMail>>, sqlx::Error> {
    use sqlx::Row as _;

    let rows = sqlx::query(
        // Vanilla-only on purpose: `game_event_mail` is vanilla content and its `senderentry` can
        // only name a vanilla creature — there is no plugin mirror for the game-event tables.
        // ast-grep-ignore: creature-template-reads-the-union-view
        "SELECT m.event, m.racemask, m.quest, m.mailtemplateid, m.senderentry, \
                (m.quest = 0 OR EXISTS ( \
                    SELECT 1 FROM vanilla.quest_template q WHERE q.entry = m.quest)) AS quest_ok, \
                EXISTS ( \
                    SELECT 1 FROM vanilla.creature_template c WHERE c.entry = m.senderentry) \
                    AS sender_ok \
         FROM vanilla.game_event_mail m",
    )
    .fetch_all(pool)
    .await?;
    let mut mails: HashMap<i16, Vec<GameEventMail>> = HashMap::new();
    for row in rows {
        let event: i16 = row.try_get("event")?;
        let race_mask: i32 = row.try_get("racemask")?;
        let quest: i32 = row.try_get("quest")?;
        let mail_template_id: i32 = row.try_get("mailtemplateid")?;
        let sender_entry: i32 = row.try_get("senderentry")?;
        let quest_ok: bool = row.try_get("quest_ok")?;
        let sender_ok: bool = row.try_get("sender_ok")?;

        // upstream: `if (event_id == 0)` — id 0 is the reserved "no event" slot.
        if event == 0 {
            tracing::error!(event, "`game_event_mail` game event id not allowed");
            continue;
        }
        // upstream: `if (!IsValidEvent(event_id))`. The column is read as a `uint16` upstream, so a
        // negative id there becomes a huge number no `game_event` backs; here it fails the same
        // lookup for the same reason.
        let valid = u16::try_from(event)
            .is_ok_and(|id| events.get(&id).is_some_and(|game_event| game_event.valid));
        if !valid {
            tracing::error!(
                event,
                "`game_event_mail` game event id does not exist in `game_event`"
            );
            continue;
        }
        let race_mask = u32::try_from(race_mask).unwrap_or(0);
        // upstream: `if (!(mail.raceMask & RACEMASK_ALL_PLAYABLE))`.
        if race_mask & crate::mass_mail::RACEMASK_ALL_PLAYABLE == 0 {
            tracing::error!(
                event,
                race_mask,
                "`game_event_mail` raceMask includes no player races, ignoring"
            );
            continue;
        }
        // upstream: `if (mail.questId && !sObjectMgr.GetQuestTemplate(mail.questId))`.
        if !quest_ok {
            tracing::error!(
                event,
                quest,
                "`game_event_mail` has a nonexistent quest, ignoring"
            );
            continue;
        }
        // upstream: `if (!ObjectMgr::GetCreatureTemplate(mail.senderEntry))`.
        if !sender_ok {
            tracing::error!(
                event,
                sender_entry,
                "`game_event_mail` has a nonexistent sender creature entry, ignoring"
            );
            continue;
        }
        mails.entry(event).or_default().push(GameEventMail {
            race_mask,
            quest_id: u32::try_from(quest).unwrap_or(0),
            mail_template_id: u32::try_from(mail_template_id).unwrap_or(0),
            sender_entry: u32::try_from(sender_entry).unwrap_or(0),
        });
    }
    Ok(mails)
}

/// Unix seconds of a server-local civil datetime.
fn local_secs(datetime: civil::DateTime, tz: &TimeZone) -> Option<i64> {
    Some(datetime.to_zoned(tz.clone()).ok()?.timestamp().as_second())
}

/// `timestamp without time zone` rendered by Postgres as text.
fn parse_db_datetime(text: &str) -> Result<civil::DateTime, jiff::Error> {
    civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", text)
}

/// Easter Sunday of `year` by the Gauss algorithm, including its two corner cases.
///
/// upstream: GameEventMgr.cpp (`gaussEaster`)
#[expect(
    clippy::many_single_char_names,
    reason = "the Gauss algorithm's published variable names, kept for the side-by-side port"
)]
fn gauss_easter(year: i16) -> Option<civil::Date> {
    let y = i32::from(year);
    let a = y % 19;
    let b = y % 4;
    let c = y % 7;
    let p = y / 100;
    let q = (13 + 8 * p) / 25;
    // The reference computes the month-offset terms in float and truncates; p/4 must divide as a
    // fraction, not as integers.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ported C float truncation; values are single-digit calendar offsets"
    )]
    let (m, n) = {
        let p_f = f64::from(p);
        let m = (15.0 - f64::from(q) + p_f - p_f / 4.0) as i32 % 30;
        let n = (4.0 + p_f - p_f / 4.0) as i32 % 7;
        (m, n)
    };
    let d = (19 * a + m) % 30;
    let offset = (2 * b + 4 * c + 6 * d + n) % 7;
    let days = 22 + d + offset;
    let (month, day) = match (d, offset) {
        (29, 6) => (4, 19),
        (28, 6) => (4, 18),
        _ if days > 31 => (4, days - 31),
        _ => (3, days),
    };
    civil::Date::new(year, i8::try_from(month).ok()?, i8::try_from(day).ok()?).ok()
}

/// Chinese New Year of `year`: the second new moon after the winter solstice (21 Dec of the
/// previous year), taken as the day it falls in China (UTC+8).
///
/// upstream: `GameEventMgr::ComputeEventStartAndEndTime` (`GAME_EVENT_SCHEDULE_LUNAR_NEW_YEAR`).
/// The reference advances to the second search through a `tm` month-base mix-up that cancels
/// itself (its own comment: "I know"); the net effect — search again from the day after the
/// first new moon — is what is ported.
fn lunar_new_year(year: i16) -> Option<civil::Date> {
    let solstice = civil::Date::new(year.checked_sub(1)?, 12, 21).ok()?;
    let (first, _) = moon::next_new_moon(solstice)?;
    let day_after = first.tomorrow().ok()?;
    let (second, hour) = moon::next_new_moon(day_after)?;
    // +8h for China; past midnight rolls to the next civil day.
    if hour + 8 >= 24 {
        second.tomorrow().ok()
    } else {
        Some(second)
    }
}

/// Lunar-phase math for the Lunar New Year schedule.
///
/// upstream: classic/src/game/GameEvents/moon.cpp (`Moon`). The reference's server-local DST nudges
/// are not ported: they shift the computed instant by ±1h depending on the host timezone, which
/// only matters when a new moon falls within an hour of midnight China time.
mod moon {
    use jiff::civil;

    /// Gregorian adoption boundary, as `Calendar2Julian` encodes it.
    const IGREG: i64 = 15 + 31 * (10 + 12 * 1582);

    /// First new moon on or after `date`, as (civil date, hour-of-day).
    ///
    /// upstream: `Moon::nextphase` with `nph = 0`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ported C float truncation; lunation counts and hours fit i32/i8 by construction"
    )]
    pub fn next_new_moon(date: civil::Date) -> Option<(civil::Date, i8)> {
        let year = i32::from(date.year());
        let month = i32::from(date.month());
        let day = i32::from(date.day());
        // Estimated lunation count since 1900 (12.37 lunar cycles per year).
        let mut n = (12.37 * (f64::from(year - 1900) + ((f64::from(month) - 0.5) / 12.0))) as i32;
        let jd = calendar_to_julian(year, month, day)?;
        let (mut phase_day, mut phase_exact) = flmoon(n, 0);
        while jd < phase_day {
            n -= 1;
            (phase_day, phase_exact) = flmoon(n, 0);
        }
        while jd > phase_day {
            n += 1;
            (phase_day, phase_exact) = flmoon(n, 0);
        }
        // Julian days start at noon; +0.5 re-bases to civil midnight.
        let djd = phase_exact + 0.5;
        let frac = djd - djd.floor();
        let (year, month, day) = julian_to_calendar(djd.floor() as i64);
        let date = civil::Date::new(
            i16::try_from(year).ok()?,
            i8::try_from(month).ok()?,
            i8::try_from(day).ok()?,
        )
        .ok()?;
        Some((date, (frac * 24.0).floor() as i8))
    }

    /// Julian day (integer part, and with the fractional part) of lunation `n`'s phase `nph`
    /// (0 = new moon).
    ///
    /// upstream: `Moon::flmoon`
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ported C float truncation onto a bounded day-offset correction"
    )]
    fn flmoon(n: i32, nph: i32) -> (i64, f64) {
        let lunar_cycles = f64::from(n) + f64::from(nph) / 4.0;
        let t = lunar_cycles / 1236.85; // lunar cycles per Julian century
        let t2 = t * t;
        let sun_anomaly = (359.2242 + 29.105_356_08 * lunar_cycles).to_radians();
        let moon_anomaly = (306.0253 + 385.816_918_06 * lunar_cycles + 0.010_730 * t2).to_radians();
        let mut xtra = 0.75933 + 1.530_588_68 * lunar_cycles + (1.78e-4 - 1.55e-7 * t) * t2;
        let mut jd = 2_415_020 + 28 * i64::from(n) + 7 * i64::from(nph);
        if nph == 0 || nph == 2 {
            xtra += (0.1734 - 3.93e-4 * t) * sun_anomaly.sin() - 0.4068 * moon_anomaly.sin();
        } else {
            xtra += (0.1721 - 4.0e-4 * t) * sun_anomaly.sin() - 0.6280 * moon_anomaly.sin();
        }
        let int_part = xtra.floor();
        jd += int_part as i64;
        #[expect(
            clippy::cast_precision_loss,
            reason = "Julian day numbers are ~2.4 million, far inside f64's exact-integer range"
        )]
        (jd, jd as f64 + (xtra - int_part))
    }

    /// upstream: `Moon::Calendar2Julian` (months 1-based)
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ported C float truncation over year-scale magnitudes well inside i64"
    )]
    fn calendar_to_julian(year: i32, month: i32, day: i32) -> Option<i64> {
        if year == 0 {
            return None;
        }
        let mut jy = if year < 0 { year + 1 } else { year };
        let jm = if month > 2 {
            month + 1
        } else {
            jy -= 1;
            month + 13
        };
        let mut jul = (365.25 * f64::from(jy)).floor() as i64
            + (30.6001 * f64::from(jm)).floor() as i64
            + i64::from(day)
            + 1_720_995;
        if i64::from(day) + 31 * (i64::from(month) + 12 * i64::from(year)) >= IGREG {
            let ja = (0.01 * f64::from(jy)) as i64;
            #[expect(
                clippy::cast_precision_loss,
                reason = "ja is a century count; exact in f64"
            )]
            let correction = (0.25 * ja as f64) as i64;
            jul += 2 - ja + correction;
        }
        Some(jul)
    }

    /// upstream: `Moon::Julian2Calendar` (months 1-based)
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "ported C float truncation over year-scale magnitudes well inside i64"
    )]
    fn julian_to_calendar(jd: i64) -> (i32, i32, i32) {
        const GREG: i64 = 2_299_161;
        let a = if jd >= GREG {
            let a = (((jd - 1_867_216) as f64 - 0.25) / 36524.25) as i64;
            jd + 1 + a - (0.25 * a as f64) as i64
        } else {
            jd
        };
        let b = a + 1524;
        let c = (6680.0 + ((b - 2_439_870) as f64 - 122.1) / 365.25) as i64;
        let d = 365 * c + (0.25 * c as f64) as i64;
        let month_index = ((b - d) as f64 / 30.6001) as i64;
        let day = b - d - (30.6001 * month_index as f64) as i64;
        let mut month = month_index - 1;
        if month > 12 {
            month -= 12;
        }
        let mut year = c - 4715;
        if month > 2 {
            year -= 1;
        }
        if year <= 0 {
            year -= 1;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "calendar components fit i32 for any plausible Julian day"
        )]
        (year as i32, month as i32, day as i32)
    }
}

/// One creature's event-time override: while the event runs the spawn changes entry, model,
/// and/or equipment, and carries an event spell.
///
/// upstream: `GameEventCreatureData` (`game_event_creature_data`).
#[derive(Debug, Clone, Copy, Default)]
pub struct EventCreatureData {
    /// Replacement template entry (0 = keep).
    pub entry: u32,
    /// Replacement display id (0 = keep).
    pub model: u32,
    /// Replacement `creature_equip_template` id (0 = keep).
    pub equipment: u32,
    /// Self-cast while the event runs.
    pub spell_start: u32,
    /// Self-cast when the event ends.
    pub spell_end: u32,
}

/// Loads the event-time creature overrides for one map, keyed by event.
///
/// upstream: `GameEventMgr::LoadFromDB` (`game_event_creature_data`).
///
/// # Errors
/// Returns the database error if the query fails.
pub async fn load_event_creature_data(
    pool: &PgPool,
    map: u32,
) -> Result<HashMap<u16, Vec<(u32, EventCreatureData)>>, sqlx::Error> {
    let map_id = i32::try_from(map).unwrap_or(i32::MAX);
    let mut data: HashMap<u16, Vec<(u32, EventCreatureData)>> = HashMap::new();
    for row in sqlx::query!(
        r#"SELECT d.guid, d.event, d.entry_id, d.modelid, d.equipment_id,
                  d.spell_start, d.spell_end
           FROM vanilla.game_event_creature_data d
           JOIN vanilla.creature c ON c.guid = d.guid
           WHERE c.map = $1"#,
        map_id,
    )
    .fetch_all(pool)
    .await?
    {
        let (Ok(counter), Ok(event)) = (u32::try_from(row.guid), u16::try_from(row.event)) else {
            continue;
        };
        data.entry(event).or_default().push((
            counter,
            EventCreatureData {
                entry: u32::try_from(row.entry_id).unwrap_or(0),
                model: u32::try_from(row.modelid).unwrap_or(0),
                equipment: u32::try_from(row.equipment_id).unwrap_or(0),
                spell_start: u32::try_from(row.spell_start).unwrap_or(0),
                spell_end: u32::try_from(row.spell_end).unwrap_or(0),
            },
        ));
    }
    Ok(data)
}

/// Reads the events that were running when the world last stopped, and clears the table.
///
/// The set answers one question and no other: for each event the clock finds active at boot, is
/// this a **resume** (it was already running) or a **fresh start** (its window opened while the
/// server was down)? Upstream's `ApplyNewEvent(id, resume)` posts the event's `game_event_mail`
/// letters only `if (!resume)`, so the distinction is exactly the difference between re-mailing the
/// realm on every restart and never mailing it at all.
///
/// Clearing it here — not at shutdown — is upstream's own design, and it is what makes the state
/// crash-proof: the rows are rebuilt from the events the boot then applies, so a process that dies
/// without a clean shutdown still leaves a correct table behind. `_TRUNCATE_` is a per-backend
/// macro upstream, and `DELETE FROM` is one of its own two expansions; it is used here because it
/// takes no `ACCESS EXCLUSIVE` lock.
///
/// A **runtime** `sqlx::query`, not the checked macro: the committed `.sqlx` cache is frozen. The
/// `smallint` decode is proven by `the_game_event_status_round_trip_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/GameEvents/GameEventMgr.cpp `GameEventMgr::Initialize`
///
/// # Errors
/// Returns the database error if either statement fails.
pub async fn take_active_at_shutdown(pool: &PgPool) -> Result<HashSet<u16>, sqlx::Error> {
    let rows: Vec<i16> = sqlx::query_scalar("SELECT event FROM vanilla.game_event_status")
        .fetch_all(pool)
        .await?;
    sqlx::query("DELETE FROM vanilla.game_event_status")
        .execute(pool)
        .await?;
    Ok(rows
        .into_iter()
        .filter_map(|id| u16::try_from(id).ok())
        .collect())
}

/// Writes the events the boot pass applied, rebuilding the table upstream's `Initialize` just
/// cleared. Every applied event is recorded, resumed or freshly started alike — the table is "what
/// is running now", not "what mailed".
///
/// upstream: the `INSERT INTO game_event_status` that `GameEventMgr::ApplyNewEvent` runs for each
/// event `Initialize`'s `Update(&activeAtShutdown)` pass starts.
///
/// # Errors
/// Returns the database error if the write fails.
pub async fn record_active_events<S: std::hash::BuildHasher + Sync>(
    pool: &PgPool,
    events: &HashSet<u16, S>,
) -> Result<(), sqlx::Error> {
    for &event in events {
        set_event_status_now(pool, event, true).await?;
    }
    Ok(())
}

/// Records one event flip in `game_event_status`: a start inserts, a stop deletes.
///
/// `ON CONFLICT DO NOTHING` is what upstream's plain `INSERT` amounts to here — it only ever runs on
/// an event that was *not* already active (`StartEvent`'s `if (!IsActiveEvent(event_id))` guard), so
/// the row cannot already exist; the clause keeps a redundant call from turning into an error.
///
/// # Errors
/// Returns the database error if the write fails.
pub async fn set_event_status_now(
    pool: &PgPool,
    event: u16,
    active: bool,
) -> Result<(), sqlx::Error> {
    let id = i16::try_from(event).unwrap_or(i16::MAX);
    if active {
        sqlx::query(
            "INSERT INTO vanilla.game_event_status (event) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM vanilla.game_event_status WHERE event = $1")
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// [`set_event_status_now`] off the world loop, ordered per event so a start and the stop that
/// follows it can never land out of order.
///
/// upstream: `GameEventMgr::ApplyNewEvent`/`UnApplyEvent` write theirs inline; the port's registry
/// loop must not block on a database round trip, and the [`crate::persist`] shard keyed on the event
/// id gives the same ordering guarantee an inline write has.
pub fn spawn_event_status_write(pool: &PgPool, event: u16, active: bool) {
    let pool = pool.clone();
    crate::persist::submit(u64::from(event), async move {
        if let Err(err) = set_event_status_now(&pool, event, active).await {
            tracing::error!(?err, event, active, "could not persist game event status");
        }
    });
}

/// The spawn guids one map adds or removes as events flip.
///
/// upstream: `GameEventMgr::GameEventSpawn`/`GameEventUnspawn` — positive `event` rows spawn only
/// while the event runs, negative rows are removed while it runs.
#[derive(Default)]
pub struct EventSpawns {
    /// Per event: creature spawn counters present only while it runs.
    pub creatures_on: HashMap<u16, Vec<u32>>,
    /// Per event: creature spawn counters removed while it runs.
    pub creatures_off: HashMap<u16, Vec<u32>>,
    /// Per event: gameobject spawn counters present only while it runs.
    pub gameobjects_on: HashMap<u16, Vec<u32>>,
    /// Per event: gameobject spawn counters removed while it runs.
    pub gameobjects_off: HashMap<u16, Vec<u32>>,
}

impl EventSpawns {
    /// Loads the event↔spawn links for one map.
    ///
    /// # Errors
    /// Returns the database error if a query fails.
    pub async fn load(pool: &PgPool, map: u32) -> Result<Self, sqlx::Error> {
        let map_id = i32::try_from(map).unwrap_or(i32::MAX);
        let mut spawns = Self::default();
        for row in sqlx::query!(
            r#"SELECT ec.guid, ec.event
               FROM vanilla.game_event_creature ec
               JOIN vanilla.creature c ON c.guid = ec.guid
               WHERE c.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?
        {
            let Ok(guid) = u32::try_from(row.guid) else {
                continue;
            };
            sort_link(
                &mut spawns.creatures_on,
                &mut spawns.creatures_off,
                guid,
                row.event,
            );
        }
        for row in sqlx::query!(
            r#"SELECT eg.guid, eg.event
               FROM vanilla.game_event_gameobject eg
               JOIN vanilla.gameobject g ON g.guid = eg.guid
               WHERE g.map = $1"#,
            map_id,
        )
        .fetch_all(pool)
        .await?
        {
            let Ok(guid) = u32::try_from(row.guid) else {
                continue;
            };
            sort_link(
                &mut spawns.gameobjects_on,
                &mut spawns.gameobjects_off,
                guid,
                row.event,
            );
        }
        Ok(spawns)
    }

    /// `(event, spawned-while-active)` for an event-gated creature spawn.
    #[must_use]
    pub fn creature_gate(&self, counter: u32) -> Option<(u16, bool)> {
        gate(&self.creatures_on, &self.creatures_off, counter)
    }

    /// `(event, spawned-while-active)` for an event-gated gameobject spawn.
    #[must_use]
    pub fn gameobject_gate(&self, counter: u32) -> Option<(u16, bool)> {
        gate(&self.gameobjects_on, &self.gameobjects_off, counter)
    }
}

fn sort_link(
    on: &mut HashMap<u16, Vec<u32>>,
    off: &mut HashMap<u16, Vec<u32>>,
    guid: u32,
    event: i16,
) {
    match u16::try_from(event) {
        Ok(event) => on.entry(event).or_default().push(guid),
        Err(_) => {
            if let Ok(event) = u16::try_from(-event) {
                off.entry(event).or_default().push(guid);
            }
        }
    }
}

fn gate(
    on: &HashMap<u16, Vec<u32>>,
    off: &HashMap<u16, Vec<u32>>,
    counter: u32,
) -> Option<(u16, bool)> {
    for (event, guids) in on {
        if guids.contains(&counter) {
            return Some((*event, true));
        }
    }
    for (event, guids) in off {
        if guids.contains(&counter) {
            return Some((*event, false));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc() -> TimeZone {
        TimeZone::UTC
    }

    fn at(text: &str) -> jiff::Timestamp {
        text.parse().expect("test timestamp parses")
    }

    #[test]
    fn easter_matches_known_dates() {
        // Arrange / Act / Assert: published Easter Sundays.
        assert_eq!(gauss_easter(2024), Some(civil::date(2024, 3, 31)));
        assert_eq!(gauss_easter(2025), Some(civil::date(2025, 4, 20)));
        assert_eq!(gauss_easter(2026), Some(civil::date(2026, 4, 5)));
    }

    #[test]
    fn lunar_new_year_matches_known_dates() {
        // Arrange / Act / Assert: published Chinese New Year days.
        assert_eq!(lunar_new_year(2025), Some(civil::date(2025, 1, 29)));
        assert_eq!(lunar_new_year(2026), Some(civil::date(2026, 2, 17)));
    }

    fn fixed_event(start: &str, end: &str, occurence_min: i64, length_min: i64) -> GameEvent {
        GameEvent {
            schedule: Schedule::Window {
                start: parse_db_datetime(start).expect("test start parses"),
                end: parse_db_datetime(end).expect("test end parses"),
            },
            occurence_secs: occurence_min * MINUTE,
            length_secs: length_min * MINUTE,
            linked_to: 0,
            holiday: 0,
            valid: true,
        }
    }

    #[test]
    fn active_holiday_matches_an_applied_events_holiday_id() {
        // Arrange: event 7 represents holiday 181 (Hallow's End); event 8 is not a holiday.
        let mut hallows = fixed_event("2020-01-01 00:00:00", "2030-01-01 00:00:00", 1440, 1440);
        hallows.holiday = 181;
        let store = GameEventStore {
            events: HashMap::from([
                (7, hallows),
                (
                    8,
                    fixed_event("2020-01-01 00:00:00", "2030-01-01 00:00:00", 1440, 1440),
                ),
            ]),
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        };

        // Act / Assert: the holiday matches only while its event is applied; 0 never matches.
        assert!(store.is_active_holiday(&HashSet::from([7]), 181));
        assert!(!store.is_active_holiday(&HashSet::from([8]), 181));
        assert!(!store.is_active_holiday(&HashSet::new(), 181));
        assert!(!store.is_active_holiday(&HashSet::from([7]), 0));
    }

    /// `IsValidEvent` is `scheduleType == SERVERSIDE || length > 0` and NOTHING else — it is not
    /// "could this ever auto-start". The three rows a permanently-inactive
    /// [`Schedule::Never`] can stand for pull apart here: a serverside row (the whole Ahn'Qiraj /
    /// Scourge Invasion family, and the only rows `.event start` exists for) is valid with a length
    /// of zero, while a non-serverside row with length 0 is not. Folding the two into "is the
    /// schedule Never" would make `.event start` refuse every event it is meant to run.
    ///
    /// A DATE row whose `game_event_time` is missing is also valid: upstream leaves its start/end
    /// at 0 and carries on, so an operator can still name it.
    ///
    /// upstream: classic/src/game/GameEvents/GameEventMgr.h `GameEventData::isValid` (:64) +
    /// `GameEventMgr::IsValidEvent` (:104), and `HandleEventListCommand`'s `IsValidEvent` skip
    #[test]
    fn a_serverside_row_is_a_valid_event_to_name_even_though_the_clock_never_starts_it() {
        // Arrange: 1 is a live window; 2 is serverside (length 0, never auto-active); 3 is a
        // non-serverside row with length 0, which is the one invalid shape.
        let live = fixed_event("2020-01-01 00:00:00", "2030-01-01 00:00:00", 1440, 1440);
        let serverside = GameEvent {
            schedule: Schedule::Never,
            occurence_secs: 525_600 * MINUTE,
            length_secs: 0,
            linked_to: 0,
            holiday: 0,
            valid: true,
        };
        let length_zero = GameEvent {
            schedule: Schedule::Never,
            occurence_secs: 1440 * MINUTE,
            length_secs: 0,
            linked_to: 0,
            holiday: 0,
            valid: false,
        };
        let store = GameEventStore {
            events: HashMap::from([(1, live), (2, serverside), (3, length_zero)]),
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        };

        // Act / Assert
        assert!(store.is_valid_event(1), "a scheduled row is nameable");
        assert!(
            store.is_valid_event(2),
            "a serverside row is valid despite length 0 — this is the `.event start` case"
        );
        assert!(
            !store.is_valid_event(3),
            "a non-serverside row with length 0 is the one shape `isValid()` rejects"
        );
        assert!(!store.is_valid_event(99), "an id with no row is not valid");
        assert_eq!(
            store.valid_event_ids(),
            vec![1, 2],
            "`.event list all` walks the valid rows in ascending id order"
        );
        // The clock still refuses to start the serverside row — validity and activity are separate.
        assert_eq!(
            store.active_set(&HashSet::new(), at("2026-06-10T00:30:00Z"), &utc()),
            HashSet::from([1]),
            "only the scheduled row is admitted by wall time"
        );
    }

    #[test]
    fn repeats_inside_the_window_per_occurence() {
        // Arrange: a window repeating 60 active minutes out of every 120.
        let event = fixed_event("2020-01-01 00:00:00", "2030-01-01 00:00:00", 120, 60);

        // Act / Assert: inside the active head, then inside the quiet tail.
        assert!(event.in_window(at("2026-06-10T00:30:00Z"), &utc()));
        assert!(!event.in_window(at("2026-06-10T01:30:00Z"), &utc()));
    }

    #[test]
    fn outside_the_window_is_inactive() {
        // Arrange
        let event = fixed_event(
            "2020-01-01 00:00:00",
            "2021-01-01 00:00:00",
            525_600,
            525_600,
        );

        // Act / Assert
        assert!(!event.in_window(at("2026-06-10T00:00:00Z"), &utc()));
    }

    #[test]
    fn yearly_window_transposes_to_the_current_year() {
        // Arrange: a 2010 midsummer window queried in 2026.
        let event = GameEvent {
            schedule: Schedule::Yearly {
                start: parse_db_datetime("2010-06-21 00:00:00").expect("start parses"),
                end: parse_db_datetime("2010-07-05 00:00:00").expect("end parses"),
            },
            occurence_secs: 525_600 * MINUTE,
            length_secs: 20_160 * MINUTE,
            linked_to: 0,
            holiday: 0,
            valid: true,
        };

        // Act / Assert
        assert!(event.in_window(at("2026-06-25T12:00:00Z"), &utc()));
        assert!(!event.in_window(at("2026-06-10T12:00:00Z"), &utc()));
    }

    #[test]
    fn linked_event_needs_its_parent_active_to_start() {
        // Arrange: event 2 is linked to event 1, whose window is closed; nothing was active before.
        let mut events = HashMap::new();
        let mut closed = fixed_event("2020-01-01 00:00:00", "2021-01-01 00:00:00", 9999, 9998);
        closed.schedule = Schedule::Never;
        events.insert(1, closed);
        let mut linked = fixed_event("2020-01-01 00:00:00", "2030-01-01 00:00:00", 9999, 9998);
        linked.linked_to = 1;
        events.insert(2, linked);
        let store = GameEventStore {
            events,
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        };

        // Act
        let active = store.active_set(&HashSet::new(), at("2026-06-10T00:00:00Z"), &utc());

        // Assert
        assert!(
            active.is_empty(),
            "linked event must not start without its parent active"
        );
    }

    #[test]
    fn linked_child_keeps_running_after_parent_window_closes() {
        // Arrange: parent P (id 1) window [00:00, 02:00); child C (id 2, linkedTo 1) window
        // [00:00, 06:00). Both started at 00:00 while P was active. At 03:00 P's window is closed.
        let mut events = HashMap::new();
        events.insert(
            1,
            fixed_event("2026-06-10 00:00:00", "2026-06-10 02:00:00", 9999, 9998),
        );
        let mut child = fixed_event("2026-06-10 00:00:00", "2026-06-10 06:00:00", 9999, 9998);
        child.linked_to = 1;
        events.insert(2, child);
        let store = GameEventStore {
            events,
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        };

        // Tick 1 (cold start, empty prior): only P is admitted; C's link gate sees no active parent
        // yet (the gate is the prior set), matching upstream's one-tick admit delay for a linked
        // child that comes up in the same window as its parent.
        let tick1 = store.active_set(&HashSet::new(), at("2026-06-10T00:30:00Z"), &utc());
        assert!(
            tick1.contains(&1) && !tick1.contains(&2),
            "parent first, child waits a tick"
        );

        // Tick 2 (P now in prior): C's link gate passes and it is admitted alongside P.
        let tick2 = store.active_set(&tick1, at("2026-06-10T01:00:00Z"), &utc());
        assert!(
            tick2.contains(&1) && tick2.contains(&2),
            "child admitted once parent is active"
        );

        // Act: re-evaluate at 03:00, after P's window has closed, with the prior set.
        let at_three = store.active_set(&tick2, at("2026-06-10T03:00:00Z"), &utc());

        // Assert: P has stopped (own window), C is still in its own window so it keeps running.
        assert!(
            !at_three.contains(&1),
            "parent stops when its own window closes"
        );
        assert!(
            at_three.contains(&2),
            "child keeps running after the parent goes inactive — linkedTo is a start gate, not a continuous dependency"
        );
    }

    #[test]
    fn linked_child_stops_when_its_own_window_closes() {
        // Arrange: child C still active in `prior`, but C's own window is now closed.
        let mut events = HashMap::new();
        let mut child = fixed_event("2026-06-10 00:00:00", "2026-06-10 06:00:00", 9999, 9998);
        child.linked_to = 1;
        events.insert(2, child);
        let store = GameEventStore {
            events,
            event_quests: HashMap::new(),
            event_mails: HashMap::new(),
        };
        let mut prior = HashSet::new();
        prior.insert(2);

        // Act: past C's window end (06:00).
        let active = store.active_set(&prior, at("2026-06-10T07:00:00Z"), &utc());

        // Assert
        assert!(active.is_empty(), "child stops once its own window closes");
    }
}

#[cfg(test)]
mod event_mail_tests {
    use super::{GameEventMail, GameEventStore};

    /// The stop pass asks for the negated id, and the loader can only ever fill the positive half —
    /// so an event that mails on start posts nothing at all when it stops.
    #[test]
    fn event_mails_are_keyed_by_the_signed_event_id() {
        let store = GameEventStore::with_serverside_events(&[17]).with_event_mails(
            17,
            vec![GameEventMail {
                race_mask: 255,
                quest_id: 0,
                mail_template_id: 171,
                sender_entry: 16_285,
            }],
        );

        assert_eq!(store.event_mails(17).len(), 1);
        assert!(
            store.event_mails(-17).is_empty(),
            "stopping the event posts nothing"
        );
        assert!(store.event_mails(18).is_empty());
    }

    /// [`super::load_event_mails`] is a runtime `sqlx::query`, not the checked macro the sibling
    /// `game_event` loads use (a new macro query would have to be baked into the frozen `.sqlx`
    /// cache), so nothing offline proves that `game_event_mail` has these five columns, that `event`
    /// is a `smallint` and the other four `integer`, or that the two `EXISTS` sub-selects name real
    /// tables and columns. A wrong decode fails the *whole* `GameEventStore::load`, taking the game
    /// event schedule with it — every seasonal event would go dark at boot.
    ///
    /// Runs the real statement against the real schema and asserts the one live row survives
    /// validation: event 17 (Scourge Invasion), all playable races, no quest gate, mail template 171
    /// from creature 16285.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_game_event_mail_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Act: the production loader, on the real tables, through the real store load.
        let store = GameEventStore::load(&pool).await?;

        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.game_event_mail")
            .fetch_one(&pool)
            .await?;
        assert!(rows > 0, "the live table must not be empty");
        let mails = store.event_mails(17);
        assert_eq!(
            mails.len(),
            1,
            "event 17 carries the realm's one event mail"
        );
        let mail = mails.first().expect("the row just asserted present");
        assert_eq!(mail.race_mask, crate::mass_mail::RACEMASK_ALL_PLAYABLE);
        assert_eq!(mail.quest_id, 0);
        assert_eq!(mail.mail_template_id, 171);
        assert_eq!(mail.sender_entry, 16_285);
        Ok(())
    }

    /// The `game_event_status` round trip against the real table.
    ///
    /// All four statements ([`take_active_at_shutdown`]'s `SELECT` and `DELETE`,
    /// [`set_event_status_now`]'s `INSERT`/`DELETE`) are runtime `sqlx::query` — the `.sqlx` cache is
    /// frozen — so nothing offline proves that migration 0086 ran, that `event` is a `smallint` the
    /// `i16` bind and decode both match, or that the `ON CONFLICT DO NOTHING` clause is accepted
    /// against the primary key. A wrong decode here does not fail loudly: the read falls back to
    /// "everything resumed" and a game event that opened during downtime quietly mails nobody.
    ///
    /// Asserts the property the port actually depends on — a written status is read back, and
    /// reading it *clears* the table, so the same set can never be reported by two boots.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_game_event_status_round_trip_decodes_against_the_live_schema() -> anyhow::Result<()>
    {
        /// An event id no `game_event` row uses, so the probe cannot disturb a real schedule.
        const PROBE_EVENT: u16 = 30_000;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        // Start from a known-empty table; a leftover row from a real boot would make this vacuous.
        let carried = super::take_active_at_shutdown(&pool).await?;

        // A started event is recorded, and reading it back reports it as active-at-shutdown.
        super::set_event_status_now(&pool, PROBE_EVENT, true).await?;
        // The redundant insert is what upstream's unguarded `INSERT` would hit; it must not error.
        super::set_event_status_now(&pool, PROBE_EVENT, true).await?;
        let read_back = super::take_active_at_shutdown(&pool).await?;
        assert!(
            read_back.contains(&PROBE_EVENT),
            "a started event must be readable as active-at-shutdown"
        );

        // …and the read cleared it, so a second boot does not see the same event twice.
        let second_boot = super::take_active_at_shutdown(&pool).await?;
        assert!(
            !second_boot.contains(&PROBE_EVENT),
            "reading the status clears it — upstream truncates right after the SELECT"
        );

        // A stop deletes the row rather than leaving it behind.
        super::set_event_status_now(&pool, PROBE_EVENT, true).await?;
        super::set_event_status_now(&pool, PROBE_EVENT, false).await?;
        assert!(
            !super::take_active_at_shutdown(&pool)
                .await?
                .contains(&PROBE_EVENT),
            "a stopped event leaves no row"
        );

        // The bulk boot write goes through the same column and reads back whole.
        super::record_active_events(&pool, &carried).await?;
        assert_eq!(
            super::take_active_at_shutdown(&pool).await?,
            carried,
            "the boot rebuild round trips the applied set"
        );
        // Leave the table as this test found it.
        super::record_active_events(&pool, &carried).await?;
        Ok(())
    }
}
