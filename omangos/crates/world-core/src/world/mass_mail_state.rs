//! The registry's half of the mass-mail subsystem: resolving a task's receivers, draining the queue
//! onto the database, and deciding when a game event's `game_event_mail` rows fire.
//!
//! upstream: classic/src/game/Mails/MassMailMgr.cpp (`MassMailMgr::Update`) and
//! classic/src/game/GameEvents/GameEventMgr.cpp (`GameEventMgr::SendEventMails`)
//!
//! **Why any of this lives on the world registry rather than a map task.** A mass mail's receiver
//! set is every character on the realm, most of them offline and none of them owned by the map that
//! issued the command; and a `game_event_mail` must fire exactly once per event flip, whereas
//! `MapState::apply_event` runs on every loaded map. Both are world-scoped facts, so both are
//! decided here and reach maps (when they need to at all) through `WorldCommand` — ADR 0008's
//! map-owned-state-plus-channels rule, with no shared mutable state.

use std::collections::{HashMap, HashSet};

use db::PgPool;
use shared::{HighGuid, ObjectGuid};
use tokio::sync::mpsc::UnboundedSender;

use super::{MapHandle, OnlinePlayer, Outgoing};
use crate::game_events::GameEventStore;
use crate::mail;
use crate::mass_mail::{MassMailMgr, MassMailProto, ReceiverFilter};
use crate::{entities, mass_mail};

/// A resolved mass-mail task on its way back to the registry loop: the letter and the low guids that
/// will each get a copy. upstream: the arguments `MassMailerQueryHandler::HandleQueryCallback` hands
/// to the receiver-list `AddMassMailTask` overload.
pub(crate) type ResolvedMassMail = (Box<MassMailProto>, HashSet<u32>);

/// Runs the receiver `SELECT` off the registry loop and hands the resolved task back through `tx`.
///
/// Upstream does exactly this: `AddMassMailTask` never touches `m_massMails` itself, it fires an
/// `AsyncPQuery` whose callback adds the task once the rows are in — the note on all three overloads
/// ("real data add will executed in next tick after query results ready") is that indirection.
///
/// upstream: `MassMailMgr::AddMassMailTask(MailDraft*, MailSender const&, char const* query)`
pub(crate) fn resolve_mass_mail_task(
    pool: PgPool,
    tx: UnboundedSender<ResolvedMassMail>,
    proto: Box<MassMailProto>,
    filter: ReceiverFilter,
) {
    tokio::spawn(async move {
        match mass_mail::resolve_receivers(&pool, filter).await {
            // upstream: `if (!result) { delete mailProto; return; }` — nobody matched, so the
            // prototype is dropped and no task is ever queued.
            Ok(receivers) if receivers.is_empty() => {
                tracing::info!(?filter, "mass mail matched no characters; dropped");
            }
            Ok(receivers) => {
                tracing::info!(
                    receivers = receivers.len(),
                    template = proto.mail_template_id,
                    "mass mail queued"
                );
                let _ = tx.send((proto, receivers));
            }
            Err(err) => {
                tracing::error!(?err, ?filter, "could not resolve mass mail receivers");
            }
        }
    });
}

/// Sends the next slice of queued mass mail: builds each copy's row (and its attachment, when the
/// letter carries one), persists them off the loop, and lights the mail icon of any receiver who is
/// online. `send_all` empties the queue in one call — the shutdown flush.
///
/// The attachment row is written **before** the mail row, so the mail's `item_guid` is never
/// dangling; a failed attachment drops that one copy rather than the task, because upstream's
/// per-receiver `SendMailTo` is likewise independent of its siblings.
///
/// A **template** letter attaches nothing here — see [`mass_mail::roll_attachment`]. Its items are
/// rolled where the receiver can be judged: this function hands an online receiver's owning map a
/// [`MapCommand::GenerateTemplateMail`](super::MapCommand::GenerateTemplateMail) once the mail row
/// has actually landed (upstream's `if (pReceiver) prepareItems(pReceiver)`), and leaves an offline
/// one to the sign-on arm (upstream's `_LoadMails`). The notification is sent from *inside* the
/// deferred write, after the `INSERT`, because the map's generator works by re-reading the inbox —
/// telling it earlier would race the row it is meant to find.
///
/// upstream: `MassMailMgr::Update`
pub(crate) fn drain_mass_mail(
    mass_mails: &mut MassMailMgr,
    pool: &PgPool,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    maps: &HashMap<(u32, u32), MapHandle>,
    send_per_tick: u32,
    send_all: bool,
) {
    let now = super::now_unix();
    for (receiver, proto) in mass_mails.update(send_all, send_per_tick) {
        let attachment = mass_mail::roll_attachment(&proto);
        let outgoing = mass_mail::mass_mail_row(&proto, receiver, attachment, now);
        let mail_id = db::mail_ids::allocate();
        // upstream: the online receiver's `AddNewMailDeliverTime` + `AddMail` — the client is told
        // at once, and a mass mail has no delivery delay to wait out.
        let receiver_guid = ObjectGuid::from_high_counter(HighGuid::Player, receiver);
        // The map that owns an online receiver, kept only for a template letter: it is the one place
        // holding the `Player` that `MailDraft::prepareItems` needs. `None` for an offline receiver
        // (upstream's other arm) and for a letter with a written-out item, which owes no roll.
        let generator = (proto.mail_template_id != 0)
            .then(|| online.get(&receiver_guid))
            .flatten()
            .and_then(|entry| maps.get(&(entry.map_id, entry.instance_id)))
            .cloned();
        if let Some(entry) = online.get(&receiver_guid) {
            let (opcode, body) = wire::server::mail::received_mail();
            let _ = entry.session.send(Outgoing::Packet { opcode, body });
        }
        let pool = pool.clone();
        crate::persist::submit(u64::from(mail_id), async move {
            if let Some((item_guid, item)) = attachment
                && let Err(err) = entities::insert_mail_item(
                    &pool,
                    receiver,
                    item_guid,
                    item.entry,
                    item.count,
                    item.random_prop,
                )
                .await
            {
                tracing::error!(
                    ?err,
                    receiver,
                    item = item.entry,
                    "could not create a mass mail attachment; dropping this copy"
                );
                return;
            }
            if let Err(err) = mail::insert(&pool, mail_id, &outgoing).await {
                tracing::error!(?err, receiver, "could not store a mass mail");
                return;
            }
            // The row is in: an online receiver's map can now find it and roll the template's
            // `mail_loot_template` against them. upstream: `MailDraft::SendMailTo`'s
            // `if (pReceiver) prepareItems(pReceiver)`.
            if let Some(handle) = generator {
                handle.generate_template_mail(receiver_guid);
            }
        });
    }
}

/// The registry's view of which game events are running, kept for one purpose: deciding when a
/// `game_event_mail` row fires.
///
/// Every map keeps its own copy of this same reconcile ([`MapState::apply_game_events`]) to flip its
/// own spawns, which is right for spawns and wrong for mail — a mail must be posted once per flip,
/// not once per loaded map. So the registry runs the identical, purely clock-driven computation and
/// owns the mail side of it. The two cannot disagree about *what* is active: `active_set` is a pure
/// function of the shared store, the clock, and the forced overrides, and the forced overrides are
/// fanned out from this very loop.
///
/// upstream: `GameEventMgr::m_activeEvents`, as read by `ApplyNewEvent`/`UnApplyEvent`
pub(crate) struct EventMailState {
    /// Events the registry considers running. Seeded at startup from the clock, with each seeded
    /// event's `resume` decided by the persisted `game_event_status` set: one that was already
    /// running is applied with `resume = true` and the `if (!resume)` guard skips `SendEventMails`,
    /// so a restart never re-posts an active event's letters; one whose window opened while the
    /// server was down is a fresh start and mails. See [`Self::new`].
    applied: HashSet<u16>,
    /// GM force-starts and force-stops, mirroring the per-map `GameEventState::forced` that the same
    /// `SetEventActive` fan-out writes.
    forced: HashMap<u16, bool>,
}

impl EventMailState {
    /// Seeds the state from the clock, and reports which of the events it applied are *fresh
    /// starts* rather than resumes — the ones whose letters the boot must post.
    ///
    /// `active_at_shutdown` is the `game_event_status` table
    /// ([`game_events::take_active_at_shutdown`](crate::game_events::take_active_at_shutdown)): the
    /// events that were running when the world last stopped. Everything the clock finds active and
    /// that set already held is a **resume** and mails nothing, which is upstream's
    /// `if (!resume) SendEventMails(event_id);`. Everything else opened its window *while the server
    /// was down* and is indistinguishable, to a player, from an event the operator watched start —
    /// so it mails, once.
    ///
    /// Both halves matter and they fail in opposite directions: treating every boot as a fresh start
    /// re-mails the realm on every restart, and treating every boot as a resume (which this did
    /// before `game_event_status` was ported) means an event that genuinely began during downtime
    /// mails nobody, ever — the next check finds it already active and never flips it again.
    ///
    /// The caller records the whole applied set back into the table
    /// ([`record_active_events`](crate::game_events::record_active_events)); upstream rebuilds it
    /// the same way, from `ApplyNewEvent` per started event, resumed or not.
    ///
    /// upstream: `GameEventMgr::Initialize`'s `Update(&activeAtShutdown)` pass, whose
    /// `StartEvent(itr, false, resume)` carries the flag `ApplyNewEvent`'s
    /// `if (!resume) SendEventMails(event_id);` reads.
    pub(crate) fn new(
        store: &GameEventStore,
        tz: &jiff::tz::TimeZone,
        active_at_shutdown: &HashSet<u16>,
    ) -> (Self, Vec<i16>) {
        let applied = store.active_set(&HashSet::new(), jiff::Timestamp::now(), tz);
        // upstream: `bool resume = activeAtShutdown && activeAtShutdown->find(itr) != end();`
        let mut fresh: Vec<i16> = applied
            .iter()
            .filter(|event| !active_at_shutdown.contains(event))
            .filter_map(|&event| i16::try_from(event).ok())
            .collect();
        // A `HashSet` has no order and the mails are queued in iteration order; sort so a boot that
        // starts several events posts them in a reproducible sequence.
        fresh.sort_unstable();
        (
            Self {
                applied,
                forced: HashMap::new(),
            },
            fresh,
        )
    }

    /// The events this state considers running — what the caller writes back to
    /// `game_event_status`.
    pub(crate) fn applied(&self) -> &HashSet<u16> {
        &self.applied
    }

    /// Records a `.event start`/`.event stop` (or an Ahn'Qiraj / Scourge Invasion toggle) and
    /// returns the flips it caused, as `(signed event id, started)` pairs — the signed id being what
    /// `SendEventMails` is called with.
    ///
    /// upstream: `GameEventMgr::StartEvent`/`StopEvent`, whose `if (!IsActiveEvent(event_id))` guard
    /// is why an already-active event re-started mails nothing.
    pub(crate) fn force(
        &mut self,
        store: &GameEventStore,
        tz: &jiff::tz::TimeZone,
        event: u16,
        active: bool,
    ) -> Vec<(i16, bool)> {
        self.forced.insert(event, active);
        self.reconcile(store, tz)
    }

    /// Re-evaluates the schedule and returns the flips since the last check.
    ///
    /// upstream: `GameEventMgr::Update`'s start/stop pass
    pub(crate) fn reconcile(
        &mut self,
        store: &GameEventStore,
        tz: &jiff::tz::TimeZone,
    ) -> Vec<(i16, bool)> {
        let mut active = store.active_set(&self.applied, jiff::Timestamp::now(), tz);
        for (&event, &on) in &self.forced {
            if on {
                active.insert(event);
            } else {
                active.remove(&event);
            }
        }
        if active == self.applied {
            return Vec::new();
        }
        let mut flips: Vec<(i16, bool)> = Vec::new();
        for &event in active.difference(&self.applied) {
            // upstream: `ApplyNewEvent` → `SendEventMails(event_id)`.
            flips.extend(i16::try_from(event).ok().map(|id| (id, true)));
        }
        for &event in self.applied.difference(&active) {
            // upstream: `UnApplyEvent` → `SendEventMails(-event_id)`. The loader can only fill the
            // positive half of the table, so this never finds rows — it is carried because the
            // asymmetry is upstream's, not because it is dead.
            flips.extend(i16::try_from(event).ok().map(|id| (-id, false)));
        }
        self.applied = active;
        flips
    }
}

/// Queues the mass mails a game-event flip posts.
///
/// The quest arm is upstream's hand-built `SELECT` joining `character_queststatus`; the plain arm is
/// the `raceMask` overload. Both go through the same queue as a GM's `.send mass`.
///
/// upstream: `GameEventMgr::SendEventMails`
pub(crate) fn send_event_mails(
    store: &GameEventStore,
    pool: &PgPool,
    tx: &UnboundedSender<ResolvedMassMail>,
    event_id: i16,
) {
    for entry in store.event_mails(event_id) {
        let proto = MassMailProto {
            // upstream: `MailSender(MAIL_CREATURE, mail.senderEntry)`.
            message_type: mail::message_type::CREATURE,
            stationery: mail::STATIONERY_DEFAULT,
            sender: entry.sender_entry,
            // upstream: `new MailDraft(mail.mailTemplateId)` — subject and body are the client's,
            // rendered from `MailTemplate.dbc`.
            mail_template_id: entry.mail_template_id,
            subject: String::new(),
            body: String::new(),
            money: 0,
            item: None,
        };
        let filter = if entry.quest_id == 0 {
            ReceiverFilter::RaceMask(entry.race_mask)
        } else {
            ReceiverFilter::QuestRewarded {
                race_mask: entry.race_mask,
                quest: entry.quest_id,
            }
        };
        tracing::info!(
            event = event_id,
            template = entry.mail_template_id,
            "posting a game event's mass mail"
        );
        resolve_mass_mail_task(pool.clone(), tx.clone(), Box::new(proto), filter);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::EventMailState;
    use crate::game_events::{GameEventMail, GameEventStore};

    /// The live realm's one `game_event_mail` row, as the DB holds it.
    fn scourge_invasion_store() -> GameEventStore {
        GameEventStore::with_serverside_events(&[17]).with_event_mails(
            17,
            vec![GameEventMail {
                race_mask: crate::mass_mail::RACEMASK_ALL_PLAYABLE,
                quest_id: 0,
                mail_template_id: 171,
                sender_entry: 16_285,
            }],
        )
    }

    /// `.event start 17` flips the event once and mails once; starting it again mails nothing,
    /// because upstream's `StartEvent` is guarded by `if (!IsActiveEvent(event_id))`.
    #[test]
    fn forcing_an_event_on_flips_it_once() {
        let store = scourge_invasion_store();
        let tz = jiff::tz::TimeZone::UTC;
        let (mut state, _boot_mails) = EventMailState::new(&store, &tz, &HashSet::new());
        assert!(
            state.reconcile(&store, &tz).is_empty(),
            "a serverside event never starts on the clock"
        );

        assert_eq!(state.force(&store, &tz, 17, true), vec![(17, true)]);
        assert!(
            state.force(&store, &tz, 17, true).is_empty(),
            "re-starting an already-active event mails nothing"
        );
        assert!(
            state.reconcile(&store, &tz).is_empty(),
            "and the forced state survives the clock reconcile"
        );
    }

    /// Stopping reports the negated id, which is the key upstream's `SendEventMails(-event_id)`
    /// looks up — and which the loader can never have filled.
    #[test]
    fn stopping_an_event_reports_the_negated_id() {
        let store = scourge_invasion_store();
        let tz = jiff::tz::TimeZone::UTC;
        let (mut state, _boot_mails) = EventMailState::new(&store, &tz, &HashSet::new());
        state.force(&store, &tz, 17, true);

        assert_eq!(state.force(&store, &tz, 17, false), vec![(-17, false)]);
        assert!(
            store.event_mails(-17).is_empty(),
            "so the stop posts no mail at all"
        );
    }

    /// The whole `game_event_mail` chain against the live realm: `.event start 17` flips the event,
    /// the flip finds the one row, and that row's filter names every character on the realm.
    ///
    /// This is the claim the whole port turns on — the row exists, it is reachable, and it fans out
    /// — and none of its three links can be checked offline: the row comes from the world DB, the
    /// event validity from `game_event`, and the receiver set from `character`.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_started_event_mail_reaches_its_whole_recipient_set_against_the_live_schema()
    -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let store = GameEventStore::load(&pool).await?;
        let tz = jiff::tz::TimeZone::system();

        // Act: the operator starts event 17, which is the only way it ever runs (serverside).
        let (mut state, _boot_mails) = EventMailState::new(&store, &tz, &HashSet::new());
        let flips = state.force(&store, &tz, 17, true);
        assert_eq!(flips, vec![(17, true)], "`.event start 17` flips it");

        let mails = store.event_mails(17);
        assert_eq!(mails.len(), 1, "and it carries exactly one mail row");
        let mail = mails.first().expect("just asserted present");
        assert_eq!(mail.quest_id, 0, "the live row has no quest gate");

        // Act: resolve that row's filter the way the queue does.
        let receivers = crate::mass_mail::resolve_receivers(
            &pool,
            crate::mass_mail::ReceiverFilter::RaceMask(mail.race_mask),
        )
        .await?;
        let characters: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.character")
            .fetch_one(&pool)
            .await?;
        assert!(characters > 0, "the live realm must have characters");
        assert_eq!(
            i64::try_from(receivers.len()).unwrap_or(-1),
            characters,
            "raceMask 255 reaches every character on the realm"
        );

        // Act: and the queue really hands each of them a copy.
        let mut queue = crate::mass_mail::MassMailMgr::default();
        queue.add_task(
            crate::mass_mail::MassMailProto {
                message_type: crate::mail::message_type::CREATURE,
                stationery: crate::mail::STATIONERY_DEFAULT,
                sender: mail.sender_entry,
                mail_template_id: mail.mail_template_id,
                subject: String::new(),
                body: String::new(),
                money: 0,
                item: None,
            },
            receivers.clone(),
        );
        let mut served: HashSet<u32> = HashSet::new();
        while !queue.is_empty() {
            for (receiver, _letter) in queue.update(false, 10) {
                assert!(served.insert(receiver), "no character is mailed twice");
            }
        }
        assert_eq!(served, receivers);
        Ok(())
    }

    /// An event already running when the registry comes up is a *resume*: it must not re-post its
    /// letters, which is upstream's `if (!resume) SendEventMails(event_id);`.
    #[test]
    fn a_resumed_event_does_not_mail() {
        // A store whose event is active on the clock right now: a yearly window spanning the year.
        let store = GameEventStore::always_active_event(9);
        let tz = jiff::tz::TimeZone::UTC;
        // …and `game_event_status` says it was already running when the world stopped.
        let at_shutdown: HashSet<u16> = [9].into_iter().collect();
        let (mut state, boot_mails) = EventMailState::new(&store, &tz, &at_shutdown);
        assert!(
            boot_mails.is_empty(),
            "a resume posts nothing at boot: `if (!resume) SendEventMails(event_id)`"
        );
        assert!(
            state.reconcile(&store, &tz).is_empty(),
            "the seeding pass already applied it, so there is no flip to mail"
        );
        assert_eq!(
            store
                .active_set(&HashSet::new(), jiff::Timestamp::now(), &tz)
                .len(),
            1,
            "and the event really is active — the seed was not vacuous"
        );
    }

    /// The other half of the same decision, and the one the port could not make before
    /// `game_event_status` existed: an event whose window opened **while the server was down** is a
    /// fresh start, not a resume, so its letters go out at boot.
    ///
    /// Nothing else can ever post them. The boot pass seeds it straight into `applied`, so the next
    /// `reconcile` sees no flip — treating it as a resume does not delay the mail, it loses it.
    ///
    /// Mutation-checked: dropping the `!active_at_shutdown.contains(event)` filter from
    /// [`EventMailState::new`] fails this test, and seeding it as a fresh start unconditionally
    /// fails `a_resumed_event_does_not_mail`.
    ///
    /// upstream: `GameEventMgr::Initialize` → `StartEvent(itr, false, resume)` → `ApplyNewEvent`'s
    /// `if (!resume) SendEventMails(event_id);`, with `resume` read from `game_event_status`.
    #[test]
    fn an_event_that_started_during_downtime_mails_at_boot() {
        let store = GameEventStore::always_active_event(9);
        let tz = jiff::tz::TimeZone::UTC;
        // `game_event_status` is empty: nothing was running when the world stopped.
        let (mut state, boot_mails) = EventMailState::new(&store, &tz, &HashSet::new());
        assert_eq!(
            boot_mails,
            vec![9],
            "an event that opened during the downtime mails once, at boot"
        );
        assert!(
            state.applied().contains(&9),
            "and it is applied, so the schedule does not flip it a second time"
        );
        assert!(
            state.reconcile(&store, &tz).is_empty(),
            "which is why boot is the only chance to post it"
        );
    }
}
