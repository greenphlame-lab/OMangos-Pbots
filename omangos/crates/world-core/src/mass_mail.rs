//! Mass mail: one letter cloned to every character a filter names, delivered a few per tick so the
//! send never stalls the world.
//!
//! upstream: classic/src/game/Mails/MassMailMgr.{h,cpp} (`MassMailMgr`)
//!
//! A mass mail is not a mail with many receivers — it is *n* independent mails built from one
//! prototype, each with its own row, its own id and (when the letter carries an attachment) its own
//! `item_instance`. Building all of them at once would mean hundreds of inserts inside a single
//! tick, so the reference keeps a queue of outstanding tasks and drains
//! `MassMailer.SendPerTick` of them per world tick. This module is that queue plus the row builder;
//! the world loop owns the manager, runs the drain and does the I/O, because the receiver set spans
//! every map and no map task can see it (ADR 0008).
//!
//! **Not persistent across a restart** — upstream says so in as many words ("implementation not
//! persistence for server shutdowns"), and compensates by flushing the whole queue
//! ([`MassMailMgr::update`] with `send_all`) during shutdown.

use std::collections::{HashSet, VecDeque};

use db::PgPool;

use crate::entities::LoadError;
use crate::mail::{self, TemplateItem};

/// The mask bit of a 1-based race id, as `game_event_mail.racemask` and `.send mass` spell it:
/// `1 << (race - 1)`. upstream: `convertEnumToFlag`.
const fn race_bit(race: u8) -> u32 {
    1 << (race - 1)
}

/// Every playable classic race (Human … Troll). A `raceMask` covering all of these is the "no race
/// filter at all" case. upstream: Globals/SharedDefines.h `RACEMASK_ALL_PLAYABLE`
pub const RACEMASK_ALL_PLAYABLE: u32 = race_bit(1)
    | race_bit(2)
    | race_bit(3)
    | race_bit(4)
    | race_bit(5)
    | race_bit(6)
    | race_bit(7)
    | race_bit(8);
/// Human, Dwarf, Night Elf, Gnome. upstream: `RACEMASK_ALLIANCE`
pub const RACEMASK_ALLIANCE: u32 = race_bit(1) | race_bit(3) | race_bit(4) | race_bit(7);
/// Orc, Undead, Tauren, Troll. upstream: `RACEMASK_HORDE`
pub const RACEMASK_HORDE: u32 = race_bit(2) | race_bit(5) | race_bit(6) | race_bit(8);

/// The world tick the drain is paced against, so `MassMailer.SendPerTick` means the same number of
/// mails per second here as it does upstream. upstream: WorldRunnable.cpp `WORLD_SLEEP_CONST`
pub const TICK: std::time::Duration = std::time::Duration::from_millis(50);

/// Who a mass mail goes to, before the guids are known.
///
/// upstream: the two query-building `MassMailMgr::AddMassMailTask` overloads — the `raceMask` one
/// and the free-text `query` one, whose only in-tree caller is `GameEventMgr::SendEventMails`'s
/// quest-rewarded `SELECT`. Modelling that caller's query as a variant rather than shipping raw SQL
/// through the queue keeps the statement in one place where the live-schema guard test can reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiverFilter {
    /// Every character whose race is in the mask. upstream: `AddMassMailTask(..., uint32 raceMask)`
    RaceMask(u32),
    /// Every character in the mask who has been *rewarded* the quest. upstream: the
    /// `character_queststatus.rewarded <> 0` query `SendEventMails` builds for a `questId` row.
    QuestRewarded {
        /// The race filter, applied exactly as in [`Self::RaceMask`].
        race_mask: u32,
        /// `quest_template.entry` the character must have turned in.
        quest: u32,
    },
}

/// The letter a mass-mail task clones for each receiver: the prototype `MailDraft` plus the
/// `MailSender` it is posted as.
///
/// upstream: the `MailDraft* m_protoMail` + `MailSender m_sender` pair of `MassMailMgr::MassMail`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MassMailProto {
    /// The sender's [`mail::message_type`] — `NORMAL` for a GM `.send mass`, `CREATURE` for a game
    /// event's mail. upstream: `MailSender::GetMailMessageType`
    pub message_type: u8,
    /// The stationery the client renders. upstream: `MailSender::GetStationery`
    pub stationery: u8,
    /// The GM's low guid (`MAIL_NORMAL`) or the sender creature's entry (`MAIL_CREATURE`).
    /// upstream: `MailSender::GetSenderId`
    pub sender: u32,
    /// `MailTemplate.dbc` id, or 0 for a letter whose subject and body are written out.
    /// upstream: `MailDraft::m_mailTemplateId`
    pub mail_template_id: u32,
    /// The subject line (empty for a template letter, which the client renders itself).
    /// upstream: `MailDraft::m_subject`
    pub subject: String,
    /// The body text (empty for a template letter). upstream: `MailDraft::m_bodyId`
    pub body: String,
    /// Copper attached to every copy. upstream: `MailDraft::m_money`
    pub money: u32,
    /// The attachment written out on the command line (`.send mass items`), shared verbatim by
    /// every copy — including its `random_prop`, which is rolled **once** for the prototype:
    /// upstream clones each recipient's item with `Item::CloneItem`, which passes the prototype's
    /// already-rolled `GetItemRandomPropertyId()` into `Item::CreateItem` rather than rolling a
    /// fresh one, so only the item guid differs per recipient.
    ///
    /// A *template* letter's attachment is not here: it is rolled per receiver from
    /// `mail_loot_template`, exactly as upstream's `prepareItems` re-rolls it for every clone.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::CloneItem`, driven by
    /// `MailDraft::CloneFrom`
    pub item: Option<TemplateItem>,
}

/// One outstanding mass-mail task: the prototype letter and the receivers who have not got their
/// copy yet.
///
/// upstream: `MassMailMgr::MassMail`
struct MassMail {
    proto: MassMailProto,
    /// upstream: `MassMailMgr::ReceiversList`, an `unordered_set<uint32>` of low guids. The drain
    /// pops an arbitrary element, so the delivery order within one task is unspecified here too.
    receivers: HashSet<u32>,
}

/// How much work the queue still holds. upstream: the three out-parameters of
/// `MassMailMgr::GetStatistic`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MassMailStatistic {
    /// Queued tasks. upstream: `tasks`
    pub tasks: u32,
    /// Mails still to be sent across all tasks. upstream: `mails`
    pub mails: u32,
    /// Seconds the remaining mails will take at the configured rate. upstream: `needTime`
    pub need_time_secs: u32,
}

/// The queue of outstanding mass-mail tasks, drained a few per world tick.
///
/// upstream: classic/src/game/Mails/MassMailMgr.h `MassMailMgr`
#[derive(Default)]
pub struct MassMailMgr {
    /// upstream: `MassMailMgr::m_massMails`, a `std::list` drained front-first.
    tasks: VecDeque<MassMail>,
}

impl MassMailMgr {
    /// Queues a task for an already-resolved receiver set. A task with no receivers is dropped
    /// rather than queued — upstream's async query handler never reaches `AddMassMailTask` when the
    /// `SELECT` returns nothing (it deletes the draft and returns), so an empty task never exists.
    ///
    /// upstream: `MassMailMgr::AddMassMailTask(MailDraft*, MailSender const&)` +
    /// `MassMailerQueryHandler::HandleQueryCallback`
    pub fn add_task(&mut self, proto: MassMailProto, receivers: HashSet<u32>) {
        if receivers.is_empty() {
            return;
        }
        self.tasks.push_back(MassMail { proto, receivers });
    }

    /// Whether anything is queued. upstream: the `m_massMails.empty()` early-out of
    /// `MassMailMgr::Update`
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Sends the next slice of queued mail: at most `send_per_tick` copies, or the entire queue when
    /// `send_all` is set (the shutdown flush). Returns one `(receiver low guid, letter)` pair per
    /// copy — the caller writes the rows, because the queue itself owns no database handle.
    ///
    /// The returned prototypes are clones, one per receiver, which is upstream's `MailDraft draft;
    /// draft.CloneFrom(*task.m_protoMail);` — with the same last-receiver shortcut: the final copy of
    /// a task consumes the prototype instead of cloning it.
    ///
    /// upstream: `MassMailMgr::Update`
    pub fn update(&mut self, send_all: bool, send_per_tick: u32) -> Vec<(u32, MassMailProto)> {
        // upstream: `setConfigMin(CONFIG_UINT32_MASS_MAILER_SEND_PER_TICK, "MassMailer.SendPerTick",
        // 10, 1)` — the knob can never be 0, or the queue would never drain.
        let mut budget = send_per_tick.max(1);
        let mut sent = Vec::new();
        if self.tasks.is_empty() {
            return sent;
        }
        // upstream's outer `do { … } while (!m_massMails.empty() && (sendall || maxcount > 0));`
        while let Some(task) = self.tasks.front_mut() {
            while !task.receivers.is_empty() && (send_all || budget > 0) {
                // upstream pops `*m_receivers.begin()` off an unordered set: an arbitrary element.
                let Some(&receiver) = task.receivers.iter().next() else {
                    break;
                };
                task.receivers.remove(&receiver);
                // Upstream hands the LAST receiver the prototype itself and clones for everyone
                // else, which is a C++ ownership detail (the draft is `delete`d with the task) and
                // not a behavioural one: `CloneFrom` reproduces the draft field for field, and the
                // one thing it does not copy — the item's guid — is minted per receiver here anyway.
                sent.push((receiver, task.proto.clone()));
                if !send_all {
                    budget -= 1;
                }
            }
            if task.receivers.is_empty() {
                self.tasks.pop_front();
            }
            if !(send_all || budget > 0) {
                break;
            }
        }
        sent
    }

    /// How many tasks and mails are outstanding, and how long the rest will take at `send_per_tick`
    /// mails every [`TICK`].
    ///
    /// Has no in-tree caller, exactly as upstream's does not — it is the accessor an admin console
    /// asks for the queue's progress. Ported because the queue is meaningless without a way to see
    /// it drain.
    ///
    /// upstream: `MassMailMgr::GetStatistic`
    #[must_use]
    pub fn statistic(&self, send_per_tick: u32) -> MassMailStatistic {
        let mails: u32 = self
            .tasks
            .iter()
            .map(|task| u32::try_from(task.receivers.len()).unwrap_or(u32::MAX))
            .fold(0, u32::saturating_add);
        // upstream: `needTime = 50 * mailsCount / sendPerTick / IN_MILLISECONDS` — the 50 is the
        // world tick in milliseconds, so this is (ticks needed × tick length) rounded to seconds.
        let tick_ms = u32::try_from(TICK.as_millis()).unwrap_or(50);
        let need_time_secs = tick_ms.saturating_mul(mails) / send_per_tick.max(1) / 1000;
        MassMailStatistic {
            tasks: u32::try_from(self.tasks.len()).unwrap_or(u32::MAX),
            mails,
            need_time_secs,
        }
    }
}

/// Builds the `mail` row for one copy of a mass mail.
///
/// Three things set it apart from every other letter this server writes, all of them upstream's:
///
/// * `checked` is exactly `MAIL_CHECK_MASK_RETURNED` — "prevent mail return", the comment on both
///   `SendMailTo` calls in `MassMailMgr::Update`. Without it the expiry reaper would bounce hundreds
///   of unread event letters back at a creature entry that cannot receive them.
/// * The delivery delay is **zero**. `MassMailMgr` calls `SendMailTo` with the default
///   `deliver_delay`, so a mass mail is readable the moment it lands — `MailDeliveryDelay` is the
///   player-to-player postage delay and does not apply.
/// * The expiry is the flat 30 days: no mass mail carries a COD (nothing sets one), the auction
///   one-hour rung needs a `MAIL_AUCTION` sender, and the battlemaster one-day rung needs a
///   `MAIL_CREATURE` sender that `battlemaster_entry` lists — the one live `game_event_mail` sender
///   (16285, Argent Emissary) is not one.
///
/// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendMailTo`, as called by
/// `MassMailMgr::Update`
#[must_use]
pub fn mass_mail_row(
    proto: &MassMailProto,
    receiver: u32,
    attachment: Option<(u32, TemplateItem)>,
    now: i64,
) -> mail::OutgoingMail {
    mail::OutgoingMail {
        message_type: proto.message_type,
        stationery: proto.stationery,
        sender: proto.sender,
        receiver,
        subject: proto.subject.clone(),
        body: proto.body.clone(),
        money: proto.money,
        cod: 0,
        item_guid: attachment.map(|(guid, _)| guid),
        item_entry: attachment.map(|(_, item)| item.entry),
        // upstream: `bool has_items = !m_items.empty();` — read BEFORE the `if (pReceiver)
        // prepareItems` bump, which is the only thing that can raise it. A mass mail's template
        // items are never rolled here (see [`roll_attachment`]), so a template letter is posted in
        // upstream's offline shape — `has_items = 0` with `mailTemplateId` set — and
        // `mail::owes_template_items` then routes it to the receiver-gated generation, whether that
        // happens at once (online, via `MapCommand::GenerateTemplateMail`) or at sign-on
        // (`_LoadMails`). A prototype carrying a written-out item is the `m_items` case and keeps
        // its flag.
        has_items: attachment.is_some(),
        // upstream: the literal `MAIL_CHECK_MASK_RETURNED` argument.
        checked: mail::check_mask::RETURNED,
        deliver_time: now,
        expire_time: now + mail::EXPIRE_NORMAL_SECS,
        mail_template_id: proto.mail_template_id,
    }
}

/// The attachment one copy of a mass mail carries: the prototype's **written-out** item, if it has
/// one, with a freshly minted item guid. `None` for a template letter, whose items this function
/// deliberately does not roll.
///
/// **Why a template letter rolls nothing here.** Upstream judges every conditional
/// `mail_loot_template` row against the *addressee* — `MailDraft::prepareItems` builds
/// `Loot mailLoot(receiver, m_mailTemplateId, LOOT_MAIL)` and asks it for
/// `GetLootItemsListFor(receiver)`. `MassMailMgr::Update` looks the receiver up with
/// `sObjectMgr.GetPlayer(receiver_guid)` and hands `SendMailTo` whatever it finds, so there are
/// exactly two arms and both need a real `Player`:
///
/// * **online** — `if (pReceiver) prepareItems(pReceiver)`, minting at send;
/// * **offline** — nothing is minted, the row is stored with `has_items = 0`, and `_LoadMails`
///   calls `Mail::prepareTemplateItems(receiver)` at the next sign-on.
///
/// This port drains the mass-mail queue on the world **registry** loop, which owns no `Player`, so
/// it can take neither arm *itself*. It therefore always writes the row in upstream's **offline**
/// shape and lets [`mail::owes_template_items`] route the roll to a place that holds the receiver:
/// [`generate_pending_template_mail`](crate::world::mail_ops::generate_pending_template_mail),
/// which is this port's `prepareTemplateItems` and gates each row on the addressee for real. An
/// online receiver reaches it at once — `drain_mass_mail` sends their owning map a
/// `MapCommand::GenerateTemplateMail` *after* the mail row has landed — and an offline one reaches
/// the identical routine at sign-on. Both arms therefore end in upstream's own gate.
///
/// This replaces a `&|_| true` that admitted every condition unconditionally. That was inert
/// against shipped data — all 75 `mail_loot_template` rows carry `condition_id = 0`, and the one
/// live `game_event_mail` sender uses template 171, likewise unconditional — but it was wrong, and
/// it also forced `has_items = 1` on template letters, which suppressed the deferred generation
/// that would have gated them correctly.
///
/// upstream: classic/src/game/Mails/MassMailMgr.cpp `MassMailMgr::Update` +
/// classic/src/game/Mails/Mail.cpp `MailDraft::CloneFrom` (the `Item::CloneItem` loop),
/// `MailDraft::prepareItems`, `Mail::prepareTemplateItems`
#[must_use]
pub fn roll_attachment(proto: &MassMailProto) -> Option<(u32, TemplateItem)> {
    let item = proto.item?;
    Some((db::item_ids::allocate(), item))
}

/// Resolves a [`ReceiverFilter`] to the low guids it names.
///
/// **Where this departs from the reference's SQL, and why.** Upstream writes two statements: a bare
/// `SELECT guid FROM characters WHERE deleteDate IS NULL` when the mask covers every playable race,
/// and a race-filtered one otherwise. The two collapse into one here because every character's race
/// is playable, so `(1 << (race - 1)) & RACEMASK_ALL_PLAYABLE` is true for all of them — the
/// filtered form already *is* the unfiltered form for any mask that covers all playable races.
/// `deleteDate IS NULL` IS carried, as `delete_date IS NULL`: since migration 0087 a character
/// deleted under `CharDelete.Method = 1` keeps its row, and mailing one would put a letter in a
/// mailbox no account can open.
///
/// This is a **runtime** `sqlx::query`, not the compile-time-checked macro: a new macro query would
/// have to be baked into the committed `.sqlx` cache, and regenerating it is forbidden in this
/// workspace. The statement is proven against the real schema by
/// `the_mass_mail_receiver_query_decodes_against_the_live_schema`.
///
/// upstream: `MassMailMgr::AddMassMailTask`'s two `SELECT`s and the `character_queststatus` join
/// `GameEventMgr::SendEventMails` builds
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn resolve_receivers(
    pool: &PgPool,
    filter: ReceiverFilter,
) -> Result<HashSet<u32>, LoadError> {
    let (race_mask, quest) = match filter {
        ReceiverFilter::RaceMask(race_mask) => (race_mask, 0),
        ReceiverFilter::QuestRewarded { race_mask, quest } => (race_mask, quest),
    };
    let guids: Vec<i32> = sqlx::query_scalar(
        "SELECT c.guid FROM vanilla.character c \
         WHERE c.delete_date IS NULL \
           AND (1 << (c.race - 1)) & $1 <> 0 \
           AND ($2 = 0 OR EXISTS ( \
                 SELECT 1 FROM vanilla.character_quest q \
                 WHERE q.character_guid = c.guid AND q.quest = $2 AND q.rewarded))",
    )
    // A mask wider than `i32` saturates to `i32::MAX`, whose low eight bits are all set — every
    // playable race still matches, which is what a mask that wide asked for.
    .bind(i32::try_from(race_mask).unwrap_or(i32::MAX))
    // A quest id wider than `i32` saturates to **-1**, not 0: `$2 = 0` is the "no quest filter at
    // all" branch, so falling back to 0 would turn an unrepresentable quest into a mailing to the
    // whole realm. `-1` matches no `character_quest.quest` row, so it reaches nobody — which is
    // what an id no quest carries should do.
    .bind(i32::try_from(quest).unwrap_or(-1))
    .fetch_all(pool)
    .await?;
    Ok(guids
        .into_iter()
        .filter_map(|guid| u32::try_from(guid).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        MassMailMgr, MassMailProto, RACEMASK_ALL_PLAYABLE, RACEMASK_ALLIANCE, RACEMASK_HORDE,
        ReceiverFilter, mass_mail_row, roll_attachment,
    };
    use crate::mail;

    /// A template mass mail is posted in upstream's **offline** shape — `mailTemplateId` set,
    /// nothing attached, `has_items = 0` — because the registry loop holds no `Player` and so
    /// cannot judge a conditional `mail_loot_template` row against the addressee. That shape is
    /// exactly what [`mail::owes_template_items`] looks for, so the roll lands in a place that DOES
    /// hold the receiver: their map (at once if they are online, at sign-on otherwise), where the
    /// gate is applied for real.
    ///
    /// The old code rolled here with a gate that admitted every condition, and then set
    /// `has_items = 1`, which additionally suppressed the deferred generation that would have gated
    /// it correctly. Both halves are pinned below.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendMailTo` — `bool has_items =
    /// !m_items.empty();` with the `prepareItems` bump reachable only via `if (pReceiver)`
    #[test]
    fn a_template_mass_mail_is_posted_owing_its_items() {
        // Arrange: a template letter, which is what a `game_event_mail` row produces.
        let mut letter = proto();
        letter.mail_template_id = 171;
        letter.subject = String::new();
        letter.body = String::new();

        // Act
        let attachment = roll_attachment(&letter);
        let row = mass_mail_row(&letter, 42, attachment, 0);

        // Assert: nothing rolled here, and the row still owes its items.
        assert!(
            attachment.is_none(),
            "a template letter must not be rolled without a receiver to gate it"
        );
        assert!(
            !row.has_items,
            "upstream reads `has_items` before the `if (pReceiver)` bump"
        );
        assert_eq!(row.mail_template_id, 171);
        assert!(
            mail::owes_template_items(row.mail_template_id, row.has_items, row.item_guid),
            "the posted row must route to the receiver-gated generation"
        );
    }

    /// The other arm: a letter carrying a *written-out* item (`.send mass items`) is upstream's
    /// `m_items` case. `CloneFrom` copies it per receiver with no receiver knowledge needed, so it
    /// is still attached here and the row is flagged as carrying it.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::CloneFrom` (the `Item::CloneItem`
    /// loop) + `bool has_items = !m_items.empty();`
    #[test]
    fn a_written_out_mass_mail_attachment_still_rides_along() {
        // Arrange
        let mut letter = proto();
        letter.item = Some(crate::mail::TemplateItem {
            entry: 1234,
            count: 2,
            random_prop: 0,
        });

        // Act
        let attachment = roll_attachment(&letter);
        let row = mass_mail_row(&letter, 42, attachment, 0);

        // Assert
        assert_eq!(
            attachment.map(|(_, item)| item.entry),
            Some(1234),
            "a written-out attachment needs no receiver and is kept"
        );
        assert!(row.has_items, "`!m_items.empty()`");
        assert_eq!(row.item_entry, Some(1234));
        assert!(
            !mail::owes_template_items(row.mail_template_id, row.has_items, row.item_guid),
            "a letter that already carries its item owes no generation"
        );
    }

    /// A plain GM letter with no money and no attachment.
    fn proto() -> MassMailProto {
        MassMailProto {
            message_type: mail::message_type::NORMAL,
            stationery: mail::STATIONERY_GM,
            sender: 7,
            mail_template_id: 0,
            subject: "Server news".to_owned(),
            body: "The realm restarts tonight.".to_owned(),
            money: 0,
            item: None,
        }
    }

    /// The three named masks are the ones `.send mass` accepts by name and `game_event_mail` stores
    /// numerically; the live row's `racemask` is 255, so all-playable must be 255 exactly.
    #[test]
    fn the_named_race_masks_are_the_reference_bit_patterns() {
        assert_eq!(RACEMASK_ALL_PLAYABLE, 0xFF);
        assert_eq!(RACEMASK_ALLIANCE, 0x4D);
        assert_eq!(RACEMASK_HORDE, 0xB2);
        assert_eq!(RACEMASK_ALLIANCE | RACEMASK_HORDE, RACEMASK_ALL_PLAYABLE);
        assert_eq!(RACEMASK_ALLIANCE & RACEMASK_HORDE, 0);
    }

    /// The whole point of the manager: a task does NOT fan out in one tick. Ten receivers at three
    /// per tick take four ticks, the last of which sends the remainder — and every receiver is
    /// served exactly once.
    #[test]
    fn a_task_drains_at_the_configured_rate_across_ticks() {
        let mut mgr = MassMailMgr::default();
        let receivers: HashSet<u32> = (1..=10).collect();
        mgr.add_task(proto(), receivers.clone());

        let mut served: Vec<u32> = Vec::new();
        let mut ticks = 0;
        while !mgr.is_empty() {
            let batch = mgr.update(false, 3);
            assert!(
                batch.len() <= 3,
                "a tick may never exceed the configured rate"
            );
            served.extend(batch.into_iter().map(|(receiver, _)| receiver));
            ticks += 1;
            assert!(ticks <= 10, "the queue must drain, not spin");
        }
        assert_eq!(ticks, 4, "10 mails at 3 per tick is four ticks");
        let served_set: HashSet<u32> = served.iter().copied().collect();
        assert_eq!(
            served_set, receivers,
            "every receiver gets exactly one copy"
        );
        assert_eq!(served.len(), receivers.len(), "and only one");
    }

    /// A zero rate would wedge the queue forever; upstream's `setConfigMin(..., 1)` forbids it and
    /// the drain re-applies the floor rather than trusting the config.
    #[test]
    fn a_zero_send_rate_still_drains_one_mail_a_tick() {
        let mut mgr = MassMailMgr::default();
        mgr.add_task(proto(), (1..=3).collect());
        assert_eq!(mgr.update(false, 0).len(), 1);
        assert_eq!(mgr.update(false, 0).len(), 1);
        assert_eq!(mgr.update(false, 0).len(), 1);
        assert!(mgr.is_empty());
    }

    /// The shutdown flush ignores the rate and empties the queue in one call, across tasks.
    #[test]
    fn the_shutdown_flush_empties_every_task_at_once() {
        let mut mgr = MassMailMgr::default();
        mgr.add_task(proto(), (1..=40).collect());
        mgr.add_task(proto(), (41..=90).collect());
        let sent = mgr.update(true, 3);
        assert_eq!(sent.len(), 90);
        assert!(mgr.is_empty());
    }

    /// Tasks are served front-first: the second task gets nothing until the first is exhausted.
    #[test]
    fn tasks_drain_in_submission_order() {
        let mut mgr = MassMailMgr::default();
        let mut first = proto();
        first.subject = "first".to_owned();
        let mut second = proto();
        second.subject = "second".to_owned();
        mgr.add_task(first, (1..=5).collect());
        mgr.add_task(second, (6..=10).collect());

        let batch = mgr.update(false, 4);
        assert!(
            batch.iter().all(|(_, letter)| letter.subject == "first"),
            "the head task is served before the next one starts"
        );
        // The budget is refilled per tick, so this tick finishes the first task (1 left) and starts
        // the second with the remaining 3.
        let batch = mgr.update(false, 4);
        assert_eq!(
            batch
                .iter()
                .filter(|(_, letter)| letter.subject == "first")
                .count(),
            1
        );
        assert_eq!(
            batch
                .iter()
                .filter(|(_, letter)| letter.subject == "second")
                .count(),
            3
        );
    }

    /// An empty receiver set is never queued — upstream's query callback deletes the draft and
    /// returns when the `SELECT` finds nobody.
    #[test]
    fn a_task_with_no_receivers_is_dropped() {
        let mut mgr = MassMailMgr::default();
        mgr.add_task(proto(), HashSet::new());
        assert!(mgr.is_empty());
        assert_eq!(mgr.update(false, 10).len(), 0);
    }

    /// `GetStatistic`'s arithmetic: 600 mails at 10 per 50 ms tick is 60 ticks worth of 50 ms = 3 s.
    #[test]
    fn the_statistic_reports_tasks_mails_and_the_drain_time() {
        let mut mgr = MassMailMgr::default();
        assert_eq!(mgr.statistic(10).mails, 0);
        assert_eq!(mgr.statistic(10).tasks, 0);
        mgr.add_task(proto(), (1..=600).collect());
        let stat = mgr.statistic(10);
        assert_eq!(stat.tasks, 1);
        assert_eq!(stat.mails, 600);
        assert_eq!(stat.need_time_secs, 3);
        mgr.add_task(proto(), (1_000..=1_200).collect());
        assert_eq!(mgr.statistic(10).tasks, 2);
        assert_eq!(mgr.statistic(10).mails, 801);
    }

    /// Every copy is flagged `RETURNED` so the expiry reaper deletes it instead of bouncing it back
    /// at a creature entry, is deliverable immediately (no `MailDeliveryDelay`), and lives 30 days.
    #[test]
    fn a_mass_mail_row_is_unreturnable_and_delivered_at_once() {
        let letter = mass_mail_row(&proto(), 42, None, 1_000);
        assert_eq!(letter.checked, mail::check_mask::RETURNED);
        assert_eq!(letter.deliver_time, 1_000);
        assert_eq!(letter.expire_time, 1_000 + mail::EXPIRE_NORMAL_SECS);
        assert_eq!(letter.cod, 0);
        assert_eq!(letter.receiver, 42);
        // `expiry_action` reaps rather than bounces anything carrying `RETURNED`, which is exactly
        // what the flag is for here: hundreds of unread event letters must not be posted back to a
        // creature entry that cannot receive them.
        assert_ne!(
            letter.checked & mail::check_mask::RETURNED,
            0,
            "the reaper's no-bounce gate keys off this bit"
        );
    }

    /// The quest filter carries its race mask too — `SendEventMails` applies both, not one or the
    /// other.
    #[test]
    fn the_quest_filter_keeps_its_race_mask() {
        let filter = ReceiverFilter::QuestRewarded {
            race_mask: RACEMASK_HORDE,
            quest: 8351,
        };
        assert_ne!(filter, ReceiverFilter::RaceMask(RACEMASK_HORDE));
    }

    /// [`super::resolve_receivers`] is a runtime `sqlx::query_scalar`, not the checked macro (a new
    /// macro query would have to be baked into the frozen `.sqlx` cache), so nothing offline proves
    /// that `vanilla.character` has `guid`/`race`, that `character_quest.rewarded` is a boolean the
    /// `EXISTS` can test bare, or that Postgres will accept `(1 << (race - 1)) & $1` with a
    /// `smallint` race and an `int4` bind. A wrong decode here does not fail loudly — it resolves an
    /// empty receiver set, and a mass mail nobody notices was never sent.
    ///
    /// Runs the real statement against the real schema and checks the three properties that matter:
    /// the all-playable mask reaches every character, a one-race mask reaches a strict subset, and
    /// a quest nobody has been rewarded reaches nobody.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_mass_mail_receiver_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // The count uses the receiver query's own `delete_date IS NULL` filter, and is taken on
        // both sides of the resolve: other `check-db` tests commit character rows while this one
        // runs, so the pair is only compared once nothing changed in between.
        let live_characters = || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM vanilla.character WHERE delete_date IS NULL",
            )
            .fetch_one(&pool)
            .await
        };
        let mut attempts = 0;
        let (everybody, total) = loop {
            let before = live_characters().await?;
            let everybody =
                super::resolve_receivers(&pool, ReceiverFilter::RaceMask(RACEMASK_ALL_PLAYABLE))
                    .await?;
            let after = live_characters().await?;
            attempts += 1;
            if before == after || attempts == 20 {
                break (everybody, after);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        };
        assert!(total > 0, "the live realm must have characters");
        assert_eq!(
            i64::try_from(everybody.len()).unwrap_or(-1),
            total,
            "the all-playable mask must reach every character"
        );

        let humans = super::resolve_receivers(&pool, ReceiverFilter::RaceMask(1)).await?;
        assert!(
            humans.len() < everybody.len(),
            "a single-race mask must be a strict subset"
        );
        assert!(
            humans.is_subset(&everybody),
            "and a subset of the unfiltered set"
        );

        // A quest no character has been rewarded reaches nobody. `u32::MAX` is deliberate: it does
        // not fit an `i32`, and the first version of this bind fell back to 0 — the "no quest
        // filter" sentinel — which silently turned the narrowest possible mailing into a
        // realm-wide one. This assertion is what caught that.
        let nobody = super::resolve_receivers(
            &pool,
            ReceiverFilter::QuestRewarded {
                race_mask: RACEMASK_ALL_PLAYABLE,
                quest: u32::MAX,
            },
        )
        .await?;
        assert!(
            nobody.is_empty(),
            "an unrewarded quest filter must reach nobody"
        );

        // And a quest that IS rewarded reaches exactly the characters who turned it in, so the
        // filter is not merely "always empty".
        let rewarded_quest: Option<i32> =
            sqlx::query_scalar("SELECT quest FROM vanilla.character_quest WHERE rewarded LIMIT 1")
                .fetch_optional(&pool)
                .await?;
        if let Some(quest) = rewarded_quest {
            let turned_in = super::resolve_receivers(
                &pool,
                ReceiverFilter::QuestRewarded {
                    race_mask: RACEMASK_ALL_PLAYABLE,
                    quest: quest.unsigned_abs(),
                },
            )
            .await?;
            let expected: i64 = sqlx::query_scalar(
                "SELECT COUNT(DISTINCT character_guid) FROM vanilla.character_quest \
                 WHERE quest = $1 AND rewarded",
            )
            .bind(quest)
            .fetch_one(&pool)
            .await?;
            assert_eq!(
                i64::try_from(turned_in.len()).unwrap_or(-1),
                expected,
                "the quest filter must name every rewarded character and no other"
            );
            assert!(turned_in.is_subset(&everybody));
        }
        Ok(())
    }
}
