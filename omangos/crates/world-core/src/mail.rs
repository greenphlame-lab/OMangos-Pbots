//! Player mail: the DB-backed model, its persistence, and the inbox wire format.
//!
//! upstream: classic/src/game/Mails/Mail.{h,cpp} and MailHandler.cpp.
//!
//! Mail is the one player-to-player subsystem whose counterpart is usually *offline*, so — unlike
//! trade or groups — there is no in-memory model: the `vanilla.mail` table is the source of truth
//! and every mailbox interaction queries it. A vanilla mail carries at most one item, which lives in
//! `item_instance` (its `owner_guid` set to the receiver on send) with no `character_inventory` row
//! until the receiver takes it. The map task orchestrates the handlers (the player, the mailbox
//! game object, and the inventory are all map-local); these functions do the I/O and serialization.

use db::PgPool;
use shared::{HighGuid, ObjectGuid};
use wire::server::mail::{MailItem, MailRecord};

use crate::entities::LoadError;

/// The flat copper fee to send any mail. upstream: the `+ 30` in `HandleSendMail`.
pub const SEND_COST: u32 = 30;
/// Seconds a delivered mail survives before it expires: 3 days with a COD, 30 days otherwise.
/// upstream: the `expire_delay` ladder in `MailDraft::SendMailTo`.
pub const EXPIRE_COD_SECS: i64 = 3 * 24 * 3600;
/// Lifetime of an ordinary delivered mail. upstream: `30 * DAY`.
pub const EXPIRE_NORMAL_SECS: i64 = 30 * 24 * 3600;
/// The client's inbox display cap. upstream: `MAX_INBOX_CLIENT_UI_CAPACITY`.
pub const MAX_INBOX: usize = 50;
/// The most mails one mailbox may hold; sending to a fuller box is refused. upstream: the
/// `mails_count > 100` gate in `HandleSendMail`.
pub const MAX_MAILBOX: i64 = 100;
/// `MAIL_STATIONERY_DEFAULT`.
pub const STATIONERY_DEFAULT: u8 = 41;
/// The `item_template` entry of the permanent item a letter's body is copied into. upstream:
/// `MAIL_BODY_ITEM_TEMPLATE`.
pub const BODY_ITEM_TEMPLATE: u32 = 8383;
/// The most items one mail may carry. Vanilla mail holds a single attachment, which is why the
/// `mail` row denormalizes it into one `item_guid`/`item_entry` pair rather than a side table.
/// upstream: Mail.h `MAX_MAIL_ITEMS`.
pub const MAX_MAIL_ITEMS: usize = 1;

/// `MailMessageType` values. upstream: `MailMessageType`.
pub mod message_type {
    /// Player-to-player mail. upstream: `MAIL_NORMAL`.
    pub const NORMAL: u8 = 0;
    /// Auction-house mail (won/sold/outbid/expired/cancelled). upstream: `MAIL_AUCTION`.
    pub const AUCTION: u8 = 2;
    /// Mail from a creature (the sender id is a `creature_template` entry, not a player guid).
    /// upstream: `MAIL_CREATURE`.
    pub const CREATURE: u8 = 3;
    /// Mail from a game object — the sender id is a `gameobject_template` entry, which the client
    /// resolves with `CMSG_GAMEOBJECT_QUERY`. A quest turned in at an object (the Scarab Gong) whose
    /// template carries a reward mail sends one of these. upstream: `MAIL_GAMEOBJECT`.
    pub const GAMEOBJECT: u8 = 4;
}

/// `MAIL_STATIONERY_AUCTION` — the envelope an auction-house mail shows.
pub const STATIONERY_AUCTION: u8 = 62;
/// `MAIL_STATIONERY_GM` — the envelope every `.send mail|money|items` letter shows, so a player can
/// tell a GM's letter from another player's at a glance. upstream: Mail.h `MailStationery` (:83),
/// used by the `MailSender(MAIL_NORMAL, …, MAIL_STATIONERY_GM)` of the `.send` handlers.
pub const STATIONERY_GM: u8 = 61;

/// `MailCheckMask` flag bits recorded in the `checked` column. upstream: `MailCheckMask`.
pub mod check_mask {
    /// The mail has been read.
    pub const READ: u32 = 0x01;
    /// The mail was returned to its sender (cannot be returned again).
    pub const RETURNED: u32 = 0x02;
    /// The mail's text has been copied to an item (cannot be copied again).
    pub const COPIED: u32 = 0x04;
    /// The mail is a cash-on-delivery payment to its sender.
    pub const COD_PAYMENT: u32 = 0x08;
    /// The mail carries body text.
    pub const HAS_BODY: u32 = 0x10;
}

/// A mail to be inserted into a receiver's mailbox. upstream: the fields `MailDraft::SendMailTo`
/// writes to the `mail` table.
#[derive(Debug, Clone)]
pub struct OutgoingMail {
    /// `MailMessageType` (player mail is [`message_type::NORMAL`]).
    pub message_type: u8,
    /// `Stationery.dbc` id shown on the envelope.
    pub stationery: u8,
    /// The sender's player low guid (or object entry for non-player senders).
    pub sender: u32,
    /// The receiver's player low guid.
    pub receiver: u32,
    /// Subject line.
    pub subject: String,
    /// Body text.
    pub body: String,
    /// Attached copper.
    pub money: u32,
    /// Cash-on-delivery the receiver must pay to take the attachment.
    pub cod: u32,
    /// The attached item's `item_instance` guid, if any (vanilla allows one).
    pub item_guid: Option<u32>,
    /// The attached item's template entry (denormalized for the inbox of an offline receiver).
    pub item_entry: Option<u32>,
    /// Whether this mail's attachments **already exist** — not whether it currently carries one.
    /// upstream computes it as `bool has_items = !m_items.empty(); if (pReceiver) { if
    /// (prepareItems(pReceiver)) has_items = true; }`: an ordinary mail is flagged when it carries an
    /// item, and a *template* mail is flagged once its `mail_loot_template` roll has run — even when
    /// that roll produced nothing. A template mail stored with this false is one whose items are
    /// still owed, and [`persist_template_items`] records them at the receiver's next sign-on.
    /// upstream: the `has_items` column of `MailDraft::SendMailTo`'s `INSERT INTO mail`.
    pub has_items: bool,
    /// Initial `MailCheckMask` flags.
    pub checked: u32,
    /// Unix-second delivery time (now + the configured `MailDeliveryDelay`).
    pub deliver_time: i64,
    /// Unix-second expiry time.
    pub expire_time: i64,
    /// `MailTemplate.dbc` id when the body/subject are client-rendered (0 for an ordinary mail).
    pub mail_template_id: u32,
}

/// One stored mail, as the inbox query returns it (the attached item's display fields are joined in).
#[derive(Debug, Clone)]
pub struct MailRow {
    /// The mail's id (the client's `messageID`).
    pub id: u32,
    /// `MailMessageType`.
    pub message_type: u8,
    /// `Stationery.dbc` id.
    pub stationery: u32,
    /// Sender low guid (or object entry).
    pub sender: u32,
    /// Receiver player low guid (the mailbox owner).
    pub receiver: u32,
    /// Subject line.
    pub subject: String,
    /// Body text (served by the item-text query, not the list).
    pub body: String,
    /// Attached copper.
    pub money: u32,
    /// Cash-on-delivery owed.
    pub cod: u32,
    /// The attached item's guid, if any.
    pub item_guid: Option<u32>,
    /// The attached item's template entry (0 if none).
    pub item_entry: u32,
    /// The attached item's stack size.
    pub item_stack: u8,
    /// The attached item's current durability.
    pub item_durability: u32,
    /// The attached item's permanent enchant id.
    pub item_perm_enchant: u32,
    /// The attached item's random-property id.
    pub item_random_prop: u32,
    /// The attached item's persisted remaining charges (`item_instance.spell_charges`); `None`
    /// when the instance has never spent one, in which case the template's base is what the
    /// attachment carries. upstream: `Item::LoadFromDB` falls back to `proto->Spells[i].SpellCharges`
    /// when the stored `charges` string does not parse.
    pub item_spell_charges: Option<i32>,
    /// `MailCheckMask` flags.
    pub checked: u32,
    /// Unix-second delivery time.
    pub deliver_time: i64,
    /// Unix-second expiry time.
    pub expire_time: i64,
    /// `MailTemplate.dbc` id when the body/subject are client-rendered (0 for an ordinary mail).
    pub mail_template_id: u32,
}

/// One attachment a template mail generates from `mail_loot_template`: the item identity, still
/// without a guid — the caller mints that from [`db::item_ids`] when it persists the instance.
///
/// upstream: the `Item::CreateItem(lootitem->itemId, lootitem->count, receiver)` of
/// `MailDraft::prepareItems`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateItem {
    /// `item_template` entry to create.
    pub entry: u32,
    /// Stack size, clamped to the template's `stackable`.
    pub count: u32,
    /// The rolled `ItemRandomProperties` id (`0` when the template has no random-property group).
    pub random_prop: u32,
}

/// Generates the items a template mail carries, by rolling `mail_loot_template` for the mail's
/// `MailTemplate.dbc` id. Returns at most [`MAX_MAIL_ITEMS`] entries; a template with no loot rows
/// (most of them — the mail is text only) yields none.
///
/// This is the **send-time** half of template-item generation, the one upstream runs from
/// `SendMailTo` when the receiver is online. The deferred half — for a receiver who was offline when
/// the mail was posted — is [`load_pending_template_mails`] + [`persist_template_items`], driven
/// from the map the receiver enters at their next sign-on.
///
/// `conditions` judges a conditional `mail_loot_template` row against the **receiver**: upstream's
/// window is `Loot mailLoot(receiver, …)`, whose lone owner is the addressee, so the gate is
/// `PlayerOrGroupFulfilsCondition` over a one-player owner set.
///
/// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::prepareItems`
#[must_use]
pub fn prepare_items(
    mail_template_id: u32,
    store: &crate::loot::LootStore,
    conditions: &dyn Fn(u32) -> bool,
    rng: &mut impl rand::Rng,
) -> Vec<TemplateItem> {
    if mail_template_id == 0 {
        return Vec::new();
    }
    let rolled = store.roll_mail(mail_template_id, conditions, rng);
    // The cap counts items actually CREATED, so a loot row whose `item_template` is missing does
    // not burn the mail's one slot — upstream re-tests `m_items.size() < MAX_MAIL_ITEMS` on every
    // iteration and only grows it on a successful `Item::CreateItem`, hence filter-then-take.
    rolled
        .items
        .iter()
        .filter_map(|slot| {
            let template = store.item_template(slot.item)?;
            // `Item::CreateItem` refuses a zero stack and clamps to the prototype's max stack.
            let count = slot.count.clamp(1, template.max_stack.max(1));
            let random_prop = if template.random_property_group == 0 {
                0
            } else {
                store.roll_random_property(template.random_property_group)
            };
            Some(TemplateItem {
                entry: slot.item,
                count,
                random_prop,
            })
        })
        .take(MAX_MAIL_ITEMS)
        .collect()
}

/// Everything a caller decides about a **template** mail before its attachment is rolled: who gets
/// it, who it is from, which `MailTemplate.dbc` letter the client renders, and how long it is held.
///
/// upstream: the arguments of `MailDraft(mailTemplateId).SendMailTo(receiver, sender, checked,
/// deliver_delay)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateMailSpec {
    /// The receiving character's low guid.
    pub receiver: u32,
    /// The sender's [`message_type`] — `CREATURE` or `GAMEOBJECT` for every template mail vanilla
    /// posts.
    pub sender_type: u8,
    /// The sender's `creature_template`/`gameobject_template` **entry**, not a player guid.
    pub sender: u32,
    /// `MailTemplate.dbc` id: the letter the client renders, and the `mail_loot_template` key.
    pub mail_template_id: u32,
    /// Attached copper (a db-script `SEND_MAIL` may carry some; a quest reward mail never does).
    pub money: u32,
    /// Seconds the mail is held before delivery — a quest's `rewmaildelaysecs`, a script's
    /// `dataint[0]`.
    pub deliver_delay: i64,
}

/// Builds the `mail` row for a template mail — one whose subject and body the client renders from
/// `MailTemplate.dbc`, so both stored strings stay empty — carrying `attachment` if the template
/// generated one (its guid already minted by the caller).
///
/// `items_generated` is what [`prepare_items`] answered: `true` when the roll has already run (the
/// receiver was online), `false` when the mail is being posted to an offline receiver and its items
/// are still owed to [`persist_template_items`]. It is the `if (prepareItems(pReceiver)) has_items =
/// true;` of the reference, and it is the only thing that keeps the load-time generator from
/// re-minting a reward the player has already taken.
///
/// The mail is flagged [`check_mask::HAS_BODY`] because a rendered template always has text to copy
/// into a permanent letter, and its lifetime is the reference's default 30 days. The other two rungs
/// of the reference's `expire_delay` ladder cannot be reached from here: the 3-day COD rung needs a
/// COD, which no template mail carries, and the 1-day battlemaster rung needs a `MAIL_CREATURE`
/// sender that `BattleGroundMgr::GetBattleMasterBG` resolves — none of the 74 reward-mail quests is
/// turned in at a `battlemaster_entry` NPC, and no `SEND_MAIL` script row names one either.
///
/// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendMailTo` (the `INSERT INTO mail` and its
/// `expire_delay` ladder)
#[must_use]
pub fn template_mail(
    spec: &TemplateMailSpec,
    now: i64,
    attachment: Option<(u32, TemplateItem)>,
    items_generated: bool,
) -> OutgoingMail {
    let deliver_time = now + spec.deliver_delay;
    OutgoingMail {
        message_type: spec.sender_type,
        stationery: STATIONERY_DEFAULT,
        sender: spec.sender,
        receiver: spec.receiver,
        subject: String::new(),
        body: String::new(),
        money: spec.money,
        cod: 0,
        item_guid: attachment.map(|(guid, _)| guid),
        item_entry: attachment.map(|(_, item)| item.entry),
        has_items: attachment.is_some() || items_generated,
        checked: check_mask::HAS_BODY,
        deliver_time,
        expire_time: deliver_time + EXPIRE_NORMAL_SECS,
        mail_template_id: spec.mail_template_id,
    }
}

/// What the periodic mail reaper should do with an expired mail. upstream: the per-mail branch of
/// `ObjectMgr::ReturnOrDeleteOldMails`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpiryAction {
    /// Bounce the mail back: swap sender/receiver, refresh the 30-day lifetime, drop any COD, mark
    /// it `RETURNED`, and reassign the attachment (if any) to the original sender.
    ReturnToSender,
    /// Delete the mail (and its attachment, if any) outright.
    Delete,
}

/// One expired `mail` row as the reaper reads it — deliberately **not** a [`MailRow`]: upstream's
/// reaper `SELECT`s only the decision columns (`id, messageType, sender, receiver, itemTextId,
/// has_items, expire_time, cod, checked, mailTemplateId`) and never touches the attachment's item
/// fields, because it only ever reassigns or deletes the instance by guid.
///
/// upstream: the `Mail` the `SELECT … FROM mail WHERE expire_time < basetime` loop of
/// `ObjectMgr::ReturnOrDeleteOldMails` fills in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExpiredMail {
    /// The mail's id.
    pub id: u32,
    /// `MailMessageType`.
    pub message_type: u8,
    /// Sender low guid (or object entry).
    pub sender: u32,
    /// Receiver player low guid.
    pub receiver: u32,
    /// The stored `has_items` flag — "this mail's attachments were created", **not** "this mail
    /// still carries one". This is the column the reaper branches on.
    pub has_items: bool,
    /// The attachment's `item_instance` guid, if the mail still carries it.
    pub item_guid: Option<u32>,
    /// `MailCheckMask` flags.
    pub checked: u32,
}

/// Decides whether an expired `mail` should be returned to its sender or deleted, mirroring the
/// C++ reaper's branch: only an ordinary player-to-player mail whose attachments were created and
/// which has not already been returned (nor is a COD payment) is bounced back; everything else is
/// reaped.
/// upstream: the `m->messageType != MAIL_NORMAL || (m->checked & (COD_PAYMENT | RETURNED))` test in
/// `ObjectMgr::ReturnOrDeleteOldMails`.
#[must_use]
pub fn expiry_action(mail: &ExpiredMail) -> ExpiryAction {
    // The reaper's outer branch is `if (has_items)` — the stored COLUMN, not "an item is attached
    // right now". The two differ exactly once: a mail whose receiver already TOOK the attachment
    // keeps `has_items = 1` while its `item_guid` is nulled, and upstream still bounces it — an
    // empty letter goes back to the sender marked RETURNED. Branching on `item_guid.is_some()`
    // instead deleted that mail, so the sender never learned their parcel had been collected and
    // the postage vanished silently.
    //
    // `has_items` is items-only, never money: a money-only player mail has `has_items = 0`, so the
    // reference deletes it (the copper is destroyed) rather than returning it.
    // upstream: `ObjectMgr::ReturnOrDeleteOldMails`.
    let already_handled = mail.checked & (check_mask::COD_PAYMENT | check_mask::RETURNED) != 0;
    if mail.has_items && mail.message_type == message_type::NORMAL && !already_handled {
        ExpiryAction::ReturnToSender
    } else {
        ExpiryAction::Delete
    }
}

impl MailRow {
    /// Whether this mail has been delivered (its delay has elapsed) as of `now` (unix seconds).
    #[must_use]
    pub fn is_delivered(&self, now: i64) -> bool {
        now >= self.deliver_time
    }

    /// Whether this mail carries body text that can be copied into a permanent item: either it has a
    /// non-empty body (an `itemTextId`, served by the item-text query keyed on the mail id) or a
    /// rendered template. upstream: the `!m->itemTextId && !m->mailTemplateId` gate of
    /// `HandleMailCreateTextItem`.
    #[must_use]
    pub fn has_body_text(&self) -> bool {
        !self.body.is_empty() || self.mail_template_id != 0
    }

    /// Whether this mail has passed its expiry as of `now` (unix seconds).
    #[must_use]
    pub fn is_expired(&self, now: i64) -> bool {
        now >= self.expire_time
    }

    /// Builds the [`MailRecord`] for the inbox packet. `template` supplies the attached item's
    /// template-level facts (the world-data lookup the DB join cannot reach). upstream: the
    /// per-mail block of `HandleGetMailList`.
    ///
    /// The sender rides at the WIDTH [`wire::server::mail::mail_list_result`] picks by
    /// `message_type`: a full player guid for [`message_type::NORMAL`], the raw entry/id
    /// otherwise (auction/creature/gameobject/item) — see that function's module doc for the
    /// discriminated-union layout.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "days-remaining is a cosmetic countdown; f32 precision is ample"
    )]
    pub fn to_record(&self, now: i64, template: AttachmentTemplate) -> MailRecord {
        let AttachmentTemplate {
            max_durability,
            spell_charges,
        } = template;
        // The client shows the remaining lifetime in days as a float.
        let expires_in_days = (self.expire_time - now) as f32 / (24.0 * 3600.0);
        let sender = if self.message_type == message_type::NORMAL {
            ObjectGuid::from_high_counter(HighGuid::Player, self.sender).raw()
        } else {
            // Auction-house / creature / gameobject / item mail: the sender id is an
            // entry/auction id, not a player guid, so it rides as the raw value.
            u64::from(self.sender)
        };
        MailRecord {
            id: self.id,
            message_type: self.message_type,
            sender,
            subject: self.subject.clone(),
            // The body is fetched by item-text query keyed on the mail id; an empty body has no
            // item text at all. upstream: Mail.cpp `m_bodyId(!text.empty() ? ... : 0)`.
            item_text_id: if self.body.is_empty() { 0 } else { self.id },
            stationery: self.stationery,
            item: MailItem {
                entry: self.item_entry,
                enchant_id: self.item_perm_enchant,
                random_property_id: self.item_random_prop,
                suffix_factor: 0,
                stack_count: self.item_stack,
                // The attachment's REMAINING charges — the persisted per-instance count when it
                // has spent one, the template's base otherwise — reinterpreted, never clamped: an
                // expendable consumable holds a negative count and the client reads
                // `0xFFFFFFEC` for `-20`. Writing a flat `0` showed every mailed charged item as
                // spent in the inbox.
                // upstream: `data << uint32(item ? item->GetSpellCharges() : 0);`
                spell_charges: self
                    .item_spell_charges
                    .unwrap_or(spell_charges)
                    .cast_unsigned(),
                max_durability,
                durability: self.item_durability,
            },
            money: self.money,
            cash_on_delivery: self.cod,
            checked: self.checked,
            expires_in_days,
            template_id: self.mail_template_id,
        }
    }
}

/// The attachment facts the inbox packet reads off the item TEMPLATE rather than off the mail row:
/// the world data a `mail`/`item_instance` join cannot reach. An entry with no template (including
/// the `0` of a mail carrying no attachment) resolves to the default, which is the `: 0` arm of
/// upstream's `item ? … : 0` ternaries.
///
/// upstream: the `ItemPrototype` fields the per-mail block of `HandleGetMailList` reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AttachmentTemplate {
    /// `item_template.maxdurability`.
    pub max_durability: u32,
    /// `item_template.spellcharges_1` — the base charge count an untouched instance carries.
    pub spell_charges: i32,
}

/// Builds the delivered, unexpired inbox rows as [`MailRecord`]s, capped at [`MAX_INBOX`], ready
/// for [`wire::server::mail::mail_list_result`]. `template` resolves each attachment's template
/// facts by entry.
/// upstream: the assembly loop in `HandleGetMailList`.
#[must_use]
pub fn list_result(
    rows: &[MailRow],
    now: i64,
    template: impl Fn(u32) -> AttachmentTemplate,
) -> Vec<MailRecord> {
    rows.iter()
        .filter(|row| row.is_delivered(now))
        .take(MAX_INBOX)
        .map(|row| row.to_record(now, template(row.item_entry)))
        .collect()
}

/// How many mails sit in `receiver`'s mailbox (the send-side cap check).
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn count_inbox(pool: &PgPool, receiver: u32) -> Result<i64, LoadError> {
    let row = sqlx::query!(
        "SELECT COUNT(*) AS \"count!\" FROM vanilla.mail WHERE receiver_guid = $1",
        i64::from(receiver),
    )
    .fetch_one(pool)
    .await?;
    Ok(row.count)
}

/// Inserts a mail under the server-allocated `id` (from [`db::mail_ids`]).
///
/// The id is minted in memory before the call, so this no longer needs `RETURNING`; the caller
/// already knows the id it passed in.
///
/// [`OutgoingMail::has_items`] rides in a second statement rather than in the `INSERT` itself: the
/// insert is a compile-time-checked `sqlx::query!` whose metadata is frozen in the committed
/// `.sqlx` cache, and widening it would mean regenerating that cache, which this workspace forbids.
/// The column defaults to `false`, so only a flagged mail pays the extra round trip, and the value
/// written is upstream's. Losing the second statement to a crash is self-healing rather than
/// harmful: a template mail left at `has_items = false` whose attachment row already exists is
/// skipped by [`load_pending_template_mails`]'s `item_guid IS NULL` guard — upstream's `if
/// (!mailTemplateId || !items.empty()) return;` — and a text-only one simply re-rolls nothing at the
/// receiver's next login and flags itself then.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn insert(pool: &PgPool, id: u32, mail: &OutgoingMail) -> Result<(), LoadError> {
    sqlx::query!(
        "INSERT INTO vanilla.mail \
             (id, message_type, stationery, sender_guid, receiver_guid, subject, body, money, cod, \
              item_guid, item_entry, checked, deliver_time, expire_time, mail_template_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        i32::try_from(id).unwrap_or(0),
        i16::from(mail.message_type),
        i16::from(mail.stationery),
        i64::from(mail.sender),
        i64::from(mail.receiver),
        mail.subject,
        mail.body,
        i32::try_from(mail.money).unwrap_or(i32::MAX),
        i32::try_from(mail.cod).unwrap_or(i32::MAX),
        mail.item_guid.map(|guid| i32::try_from(guid).unwrap_or(0)),
        mail.item_entry
            .map(|entry| i32::try_from(entry).unwrap_or(0)),
        i32::try_from(mail.checked).unwrap_or(0),
        mail.deliver_time,
        mail.expire_time,
        i32::try_from(mail.mail_template_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    if mail.has_items {
        set_has_items(pool, id).await?;
    }
    Ok(())
}

/// Flags a mail's attachments as generated, so nothing ever generates them again.
///
/// A **runtime** `sqlx::query`, not the checked macro (a new macro query would have to be baked into
/// the frozen `.sqlx` cache); proven against the real schema by
/// `the_template_mail_generation_queries_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems`
/// (`UPDATE mail SET has_items = 1 WHERE id = %u`)
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn set_has_items(pool: &PgPool, mail_id: u32) -> Result<(), LoadError> {
    sqlx::query("UPDATE vanilla.mail SET has_items = TRUE WHERE id = $1")
        .bind(i32::try_from(mail_id).unwrap_or(0))
        .execute(pool)
        .await?;
    Ok(())
}

/// A stored mail whose template items have not been generated yet: it was posted while its receiver
/// was offline, so `MailDraft::prepareItems` never ran for it.
///
/// upstream: the `if (m->mailTemplateId && !m->has_items)` rows of `Player::_LoadMails`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingTemplateMail {
    /// The mail's id.
    pub id: u32,
    /// `MailTemplate.dbc` id, which is also the `mail_loot_template` key to roll.
    pub mail_template_id: u32,
}

/// Whether a stored mail still owes its receiver the items its template promises.
///
/// This is upstream's two guards folded together, and both matter:
///
/// * `_LoadMails`' `m->mailTemplateId && !m->has_items` — only a template mail generates anything,
///   and only until its generation has been recorded. `has_items` is set even when the roll produced
///   *nothing*, so a text-only mail template is asked exactly once.
/// * `prepareTemplateItems`' own `if (!mailTemplateId || !items.empty()) return;` — a mail that
///   already carries an attachment is never topped up.
///
/// The pair is what makes generation idempotent across a take: the receiver taking the attachment
/// clears `item_guid` but leaves `has_items` set, so the reward is never re-minted.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadMails` +
/// classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems`
#[must_use]
pub fn owes_template_items(mail_template_id: u32, has_items: bool, item_guid: Option<u32>) -> bool {
    mail_template_id != 0 && !has_items && item_guid.is_none()
}

/// Reads the receiver's mails whose template items are still owed, newest first.
///
/// The query is deliberately the *coarse* half — every template mail in the box — and
/// [`owes_template_items`] applies the actual guard, so there is exactly one place that decides
/// whether a mail still owes items and no way for a `WHERE` clause to drift away from it. A mailbox
/// holds at most [`MAX_MAILBOX`] mails and vanilla template mails are rare, so the rows this reads
/// and discards are a rounding error against the login it runs in.
///
/// A **runtime** `sqlx::query_as`, not the checked macro, for the frozen-`.sqlx` reason above;
/// proven against the real schema by
/// `the_template_mail_generation_queries_decodes_against_the_live_schema`.
///
/// upstream: the `mailTemplateId` / `has_items` columns of `PLAYER_LOGIN_QUERY_LOADMAILS`, and the
/// `if (m->mailTemplateId && !m->has_items)` test `_LoadMails` applies to each loaded row.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_pending_template_mails(
    pool: &PgPool,
    receiver: u32,
) -> Result<Vec<PendingTemplateMail>, LoadError> {
    let rows: Vec<(i32, i32, bool, Option<i32>)> = sqlx::query_as(
        "SELECT id, mail_template_id, has_items, item_guid FROM vanilla.mail \
         WHERE receiver_guid = $1 AND mail_template_id <> 0 \
         ORDER BY id DESC",
    )
    .bind(i64::from(receiver))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, template, has_items, item_guid)| {
            (
                PendingTemplateMail {
                    id: u32::try_from(id).unwrap_or(0),
                    mail_template_id: u32::try_from(template).unwrap_or(0),
                },
                has_items,
                item_guid.map(i32::unsigned_abs),
            )
        })
        .filter(|(mail, has_items, item_guid)| {
            owes_template_items(mail.mail_template_id, *has_items, *item_guid)
        })
        .map(|(mail, _, _)| mail)
        .collect())
}

/// Records a freshly generated attachment on its mail and flags the mail generated, in one
/// statement. The `item_instance` row must already exist — the caller writes it first so the mail's
/// `item_guid` never points at nothing.
///
/// This port denormalizes vanilla's single attachment into the `mail` row itself, so upstream's
/// `INSERT INTO mail_items` and its `UPDATE mail SET has_items = 1` are the same write here.
///
/// A **runtime** `sqlx::query` for the frozen-`.sqlx` reason above; proven against the real schema
/// by `the_template_mail_generation_queries_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems` (the `INSERT INTO
/// mail_items` + `UPDATE mail SET has_items = 1` pair)
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn attach_generated_item(
    pool: &PgPool,
    mail_id: u32,
    item_guid: u32,
    item_entry: u32,
) -> Result<(), LoadError> {
    sqlx::query(
        "UPDATE vanilla.mail SET item_guid = $2, item_entry = $3, has_items = TRUE WHERE id = $1",
    )
    .bind(i32::try_from(mail_id).unwrap_or(0))
    .bind(i32::try_from(item_guid).unwrap_or(0))
    .bind(i32::try_from(item_entry).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists what a pending template mail's roll produced — the write half of the deferred delivery
/// [`load_pending_template_mails`] opens. Returns how many mails were processed (**not** how many
/// items were minted: a text-only mail template is processed and mints nothing, which is exactly the
/// case `has_items` exists to remember).
///
/// The roll itself is deliberately **not** done here. It needs the receiver's condition gate, which
/// only the map holding the player can answer, and a borrow of that map may not be held across an
/// `.await` — so the caller rolls synchronously ([`prepare_items`]) and hands the results in. Each
/// entry is one pending mail and the single attachment its roll produced, if any.
///
/// A per-mail failure is logged and skipped rather than aborting the rest: a sign-on must not fail
/// because one reward mail could not be minted, and the un-flagged mail is simply retried at the
/// next one.
///
/// upstream: classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems` — its `INSERT INTO
/// mail_items` + `UPDATE mail SET has_items = 1` transaction, once per owed mail.
pub async fn persist_template_items(
    pool: &PgPool,
    receiver: u32,
    rolled: &[(PendingTemplateMail, Option<TemplateItem>)],
) -> usize {
    let mut generated = 0;
    for (mail, item) in rolled {
        // `prepareTemplateItems` sets `has_items` unconditionally, BEFORE it knows whether the loot
        // produced anything — "true, if mail have items or mail have template and items generated
        // (maybe none)". Flagging only on a non-empty roll would re-roll every text-only template
        // mail on every login, forever.
        let result = match item {
            Some(item) => {
                let item_guid = db::item_ids::allocate();
                match crate::entities::insert_mail_item(
                    pool,
                    receiver,
                    item_guid,
                    item.entry,
                    item.count,
                    item.random_prop,
                )
                .await
                {
                    // The `item_instance` row first, then the `mail` row that points at it, so the
                    // attachment guid is never dangling.
                    Ok(()) => attach_generated_item(pool, mail.id, item_guid, item.entry).await,
                    Err(err) => Err(err),
                }
            }
            None => set_has_items(pool, mail.id).await,
        };
        match result {
            Ok(()) => generated += 1,
            Err(err) => tracing::error!(
                ?err,
                receiver,
                mail = mail.id,
                mail_template_id = mail.mail_template_id,
                "could not generate a template mail's items at login; retrying next login"
            ),
        }
    }
    generated
}

/// Reads the persisted remaining charges of every attachment among `item_guids`, keyed by item
/// guid. Absent from the map means the instance has never spent a charge, so the template's base
/// stands.
///
/// This is a second round trip rather than another `LEFT JOIN` column because widening either
/// macro query would mean regenerating the committed `.sqlx` cache, which this workspace forbids;
/// [`entities::load_spell_charges`](crate::entities::load_spell_charges) is the runtime query the
/// login path already uses for exactly this, and its decode is proven by
/// `the_spell_charges_queries_decodes_against_the_live_schema`.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` — the mail's `Item*` is a fully
/// loaded instance, charges included, before `HandleGetMailList` reads `GetSpellCharges()` off it.
async fn attachment_charges(
    pool: &PgPool,
    item_guids: impl Iterator<Item = Option<i32>>,
) -> Result<std::collections::HashMap<u32, i32>, LoadError> {
    let guids: Vec<u32> = item_guids.flatten().map(i32::unsigned_abs).collect();
    crate::entities::load_spell_charges(pool, &guids).await
}

/// Loads every mail in `receiver`'s mailbox (newest first), joining each attachment's display
/// fields. The caller filters undelivered/expired rows for display.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_inbox(pool: &PgPool, receiver: u32) -> Result<Vec<MailRow>, LoadError> {
    let rows = sqlx::query!(
        r#"SELECT m.id, m.message_type, m.stationery, m.sender_guid, m.subject, m.body, m.money,
                  m.cod, m.item_guid, m.item_entry, m.checked, m.deliver_time, m.expire_time,
                  m.mail_template_id,
                  COALESCE(ii.stack_count, 0) AS "stack!",
                  COALESCE(ii.durability, 0) AS "durability!",
                  COALESCE(ii.perm_enchant_id, 0) AS "perm_enchant!",
                  COALESCE(ii.randomprop_id, 0) AS "random_prop!"
           FROM vanilla.mail m
           LEFT JOIN vanilla.item_instance ii ON ii.item_guid = m.item_guid
           WHERE m.receiver_guid = $1
           ORDER BY m.id DESC"#,
        i64::from(receiver),
    )
    .fetch_all(pool)
    .await?;
    let charges = attachment_charges(pool, rows.iter().map(|row| row.item_guid)).await?;
    Ok(rows
        .into_iter()
        .map(|row| MailRow {
            id: u32::try_from(row.id).unwrap_or(0),
            message_type: u8::try_from(row.message_type).unwrap_or(0),
            stationery: u32::try_from(row.stationery).unwrap_or(0),
            sender: u32::try_from(row.sender_guid).unwrap_or(0),
            receiver,
            subject: row.subject,
            body: row.body,
            money: u32::try_from(row.money).unwrap_or(0),
            cod: u32::try_from(row.cod).unwrap_or(0),
            item_guid: row.item_guid.map(|guid| u32::try_from(guid).unwrap_or(0)),
            item_entry: u32::try_from(row.item_entry.unwrap_or(0)).unwrap_or(0),
            item_stack: u8::try_from(row.stack).unwrap_or(0),
            item_durability: u32::try_from(row.durability).unwrap_or(0),
            item_perm_enchant: u32::try_from(row.perm_enchant).unwrap_or(0),
            item_random_prop: u32::try_from(row.random_prop).unwrap_or(0),
            item_spell_charges: row
                .item_guid
                .and_then(|guid| charges.get(&u32::try_from(guid).unwrap_or(0)).copied()),
            checked: u32::try_from(row.checked).unwrap_or(0),
            deliver_time: row.deliver_time,
            expire_time: row.expire_time,
            mail_template_id: u32::try_from(row.mail_template_id).unwrap_or(0),
        })
        .collect())
}

/// Loads one mail by id, but only if it belongs to `receiver` (the ownership guard every
/// take/delete/return handler applies). Returns `None` if it does not exist or is not theirs.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_one(
    pool: &PgPool,
    mail_id: u32,
    receiver: u32,
) -> Result<Option<MailRow>, LoadError> {
    let inbox = load_inbox(pool, receiver).await?;
    Ok(inbox.into_iter().find(|row| row.id == mail_id))
}

/// Sets the read flag on a mail. upstream: `HandleMailMarkAsRead`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn mark_read(pool: &PgPool, mail_id: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.mail SET checked = checked | $2 WHERE id = $1",
        i32::try_from(mail_id).unwrap_or(0),
        i32::try_from(check_mask::READ).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a mail's body as copied to a permanent item, so it cannot be copied again. upstream: the
/// `m->checked |= MAIL_CHECK_MASK_COPIED` of `HandleMailCreateTextItem`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn flag_copied(pool: &PgPool, mail_id: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.mail SET checked = checked | $2 WHERE id = $1",
        i32::try_from(mail_id).unwrap_or(0),
        i32::try_from(check_mask::COPIED).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Clears the money from a mail once the receiver has taken it. upstream: the `m->money = 0` in
/// `HandleMailTakeMoney`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn clear_money(pool: &PgPool, mail_id: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.mail SET money = 0 WHERE id = $1",
        i32::try_from(mail_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Clears a mail's attachment (and its COD) once the receiver has taken the item. upstream: the
/// `RemoveItem` + `m->COD = 0` in `HandleMailTakeItem`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn clear_item(pool: &PgPool, mail_id: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.mail SET item_guid = NULL, item_entry = NULL, cod = 0 WHERE id = $1",
        i32::try_from(mail_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes a mail outright (delete, return-to-sender, or expiry). upstream: the `DELETE FROM mail`
/// in `HandleMailReturnToSender` / mail deletion.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete(pool: &PgPool, mail_id: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.mail WHERE id = $1",
        i32::try_from(mail_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Loads every mail whose expiry has passed as of `now` (the periodic reaper's working set). The
/// reaper decides per-row whether to return or delete it, so only the decision columns are read —
/// the attachment is reassigned or deleted by guid alone, exactly as upstream does through
/// `mail_items`.
///
/// A **runtime** `sqlx::query_as`, not the compile-time-checked macro: `has_items` arrived with
/// migration `0085` and the committed `.sqlx` cache is frozen in this workspace, so widening the
/// macro query is not available. Proven against the real schema by
/// `the_expired_mail_reaper_queries_decodes_against_the_live_schema`.
///
/// upstream: the `SELECT id,messageType,sender,receiver,itemTextId,has_items,expire_time,cod,
/// checked,mailTemplateId FROM mail WHERE expire_time < basetime` of
/// `ObjectMgr::ReturnOrDeleteOldMails`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_expired(pool: &PgPool, now: i64) -> Result<Vec<ExpiredMail>, LoadError> {
    /// The seven decision columns as Postgres hands them over, spelled out so the widths are
    /// reviewable in one place: `id`/`item_guid` are `int4`, the two guids `int8`, `message_type`
    /// `int2`, `has_items` a real `boolean`. Getting any of them wrong fails the whole daily reap.
    type ExpiredRow = (i32, i16, i64, i64, bool, Option<i32>, i32);
    let rows: Vec<ExpiredRow> = sqlx::query_as(
        "SELECT id, message_type, sender_guid, receiver_guid, has_items, item_guid, checked \
         FROM vanilla.mail WHERE expire_time < $1 ORDER BY id",
    )
    .bind(now)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, message_type, sender, receiver, has_items, item_guid, checked)| ExpiredMail {
                id: u32::try_from(id).unwrap_or(0),
                message_type: u8::try_from(message_type).unwrap_or(0),
                sender: u32::try_from(sender).unwrap_or(0),
                receiver: u32::try_from(receiver).unwrap_or(0),
                has_items,
                item_guid: item_guid.map(|guid| u32::try_from(guid).unwrap_or(0)),
                checked: u32::try_from(checked).unwrap_or(0),
            },
        )
        .collect())
}

/// Bounces an expired mail back to its sender: swaps sender/receiver, refreshes its delivery and
/// 30-day expiry from `now`, drops any COD, and marks it `RETURNED` so it cannot be returned again.
/// The caller reassigns the attached item's `owner_guid` separately. The reference OVERWRITES the
/// check mask with `RETURNED` (not OR), clearing any `READ`/`COPIED`/`HAS_BODY` bits so the bounced mail
/// shows as fresh-unread to the sender. upstream: the `UPDATE mail SET receiver = sender,
/// sender = receiver, ... checked = MAIL_CHECK_MASK_RETURNED` of `ObjectMgr::ReturnOrDeleteOldMails`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn return_to_sender(
    pool: &PgPool,
    mail_id: u32,
    new_sender: u32,
    new_receiver: u32,
    now: i64,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.mail \
         SET sender_guid = $2, receiver_guid = $3, cod = 0, \
             deliver_time = $4, expire_time = $5, checked = $6, message_type = $7 \
         WHERE id = $1",
        i32::try_from(mail_id).unwrap_or(0),
        i64::from(new_sender),
        i64::from(new_receiver),
        now,
        now + EXPIRE_NORMAL_SECS,
        i32::try_from(check_mask::RETURNED).unwrap_or(0),
        i16::from(message_type::NORMAL),
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
#[expect(
    clippy::indexing_slicing,
    reason = "asserting on known-length test results"
)]
mod tests {
    use super::*;

    /// The receiver gate for the rolls below: every fixture template here is unconditional, so what
    /// the gate answers is irrelevant to them and a real one would only need a live map to build.
    /// The gate itself is pinned by `a_conditional_mail_entry_is_judged_against_the_receiver` in
    /// [`crate::loot`].
    const ADMITS: fn(u32) -> bool = |_| true;

    /// The deferred arm end to end, as `mail_ops::generate_pending_template_mail` drives it: read
    /// what is owed, roll each one, write the results back. Returns how many mails were processed.
    async fn generate(
        pool: &PgPool,
        store: &crate::loot::LootStore,
        receiver: u32,
    ) -> Result<usize, LoadError> {
        let pending = load_pending_template_mails(pool, receiver).await?;
        let rolled: Vec<(PendingTemplateMail, Option<TemplateItem>)> = pending
            .into_iter()
            .map(|owed| {
                let mut rng = rand::rng();
                let item = prepare_items(owed.mail_template_id, store, &ADMITS, &mut rng)
                    .first()
                    .copied();
                (owed, item)
            })
            .collect();
        Ok(persist_template_items(pool, receiver, &rolled).await)
    }

    fn row(id: u32, deliver_time: i64, item_entry: u32) -> MailRow {
        MailRow {
            id,
            message_type: message_type::NORMAL,
            stationery: u32::from(STATIONERY_DEFAULT),
            sender: 7,
            receiver: 8,
            subject: "hi".to_owned(),
            body: String::new(),
            money: 50,
            cod: 0,
            item_guid: (item_entry != 0).then_some(99),
            item_entry,
            item_stack: 3,
            item_durability: 0,
            item_perm_enchant: 0,
            item_random_prop: 0,
            item_spell_charges: None,
            checked: 0,
            deliver_time,
            expire_time: deliver_time + EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        }
    }

    /// A template with `max_durability` and no charges — the shape most of these tests want.
    fn durability_only(max_durability: u32) -> AttachmentTemplate {
        AttachmentTemplate {
            max_durability,
            spell_charges: 0,
        }
    }

    #[test]
    fn a_template_mail_carries_its_template_id_and_creature_sender() {
        // Arrange: a creature-sent template mail (db-script SEND_MAIL shape).
        let mut mail = row(1, 0, 0);
        mail.message_type = message_type::CREATURE;
        mail.sender = 11811; // creature_template entry, not a player guid
        mail.mail_template_id = 123;
        mail.money = 1_000_000;

        // Act
        let record = mail.to_record(0, AttachmentTemplate::default());

        // Assert: the template id reaches the client (which renders the text), the sender is a
        // creature entry (not widened into a guid), and the money rides along.
        assert_eq!(record.template_id, 123);
        assert_eq!(record.message_type, message_type::CREATURE);
        assert_eq!(record.sender, 11811);
        assert_eq!(record.money, 1_000_000);
    }

    /// A mail with no body advertises no item text.
    ///
    /// Derivation: classic/src/game/Mails/Mail.cpp:111-112 builds the draft with
    /// `m_bodyId(!text.empty() ? CreateItemText(text) : 0)`, Mail.cpp:341 stores it as
    /// `m->itemTextId`, and MailHandler.cpp:589 writes `uint32(itemTextId)` right after the
    /// subject's NUL. Mail 1234 ("hi", empty body, NORMAL from player 7): count `01`, id
    /// `D2 04 00 00`, type `00`, sender guid (8 bytes), `68 69 00`, then `00 00 00 00`.
    #[test]
    fn an_empty_body_mail_lists_no_item_text_id() {
        let mail = row(1234, 0, 0);
        let record = mail.to_record(0, AttachmentTemplate::default());
        let (_, body) = wire::server::mail::mail_list_result(&[record]);
        // 1 count + 4 id + 1 type + 8 sender + "hi\0" = 17.
        assert_eq!(body.get(14..17), Some(&b"hi\0"[..]));
        assert_eq!(body.get(17..21), Some(&[0x00, 0x00, 0x00, 0x00][..]));
    }

    #[test]
    fn a_letter_with_body_text_can_be_made_permanent() {
        // Arrange: an ordinary mail whose body carries text.
        let mut mail = row(1, 0, 0);
        mail.body = "Dear friend".to_owned();

        // Act / Assert
        assert!(mail.has_body_text());
    }

    #[test]
    fn a_template_mail_can_be_made_permanent() {
        // Arrange: a client-rendered template mail has no stored body but a template id.
        let mut mail = row(1, 0, 0);
        mail.body = String::new();
        mail.mail_template_id = 123;

        // Act / Assert
        assert!(mail.has_body_text());
    }

    #[test]
    fn a_bodyless_mail_cannot_be_made_permanent() {
        // Arrange: a mail with neither body text nor a template (e.g. a bare money mail).
        let mut mail = row(1, 0, 0);
        mail.body = String::new();
        mail.mail_template_id = 0;

        // Act / Assert
        assert!(!mail.has_body_text());
    }

    #[test]
    fn the_inbox_hides_undelivered_mail() {
        // Arrange: one delivered, one still in its delivery delay.
        let now = 10_000;
        let rows = [row(1, now - 10, 0), row(2, now + 10, 0)];

        // Act
        let result = list_result(&rows, now, |_| AttachmentTemplate::default());

        // Assert: only the delivered mail is listed.
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, 1);
    }

    #[test]
    fn an_attached_item_carries_its_template_durability() {
        // Arrange: a delivered mail with item entry 42; its max durability comes from world data.
        let now = 10_000;
        let rows = [row(5, now - 1, 42)];

        // Act
        let result = list_result(&rows, now, |entry| {
            durability_only(if entry == 42 { 120 } else { 0 })
        });

        // Assert
        let mail = &result[0];
        assert_eq!(mail.item.entry, 42);
        assert_eq!(mail.item.stack_count, 3);
        assert_eq!(mail.item.max_durability, 120);
    }

    /// A part-spent charged attachment must list at the count it was mailed with, not at zero and
    /// not at the template's base.
    ///
    /// The inbox packet hard-coded `item_spell_charges: 0`, so a mailed 20-charge wand with 3 uses
    /// left showed as spent in the recipient's mailbox. (The item instance itself was never
    /// damaged — `attach_mail_item` has always read the persisted count — so this was a display
    /// lie, not data loss, but it is the field the client renders on the attachment.)
    ///
    /// The 5-slot Zandalar trinkets and the whole Scroll/Bandage family are expendable, so the
    /// count is NEGATIVE and reaches the wire as a raw reinterpret: `-3` is `0xFFFFFFFD`.
    ///
    /// Mutation: `item_spell_charges: 0`, or `.max(0)` / `.unsigned_abs()` around the cast, fails
    /// this test (and `an_untouched_charged_attachment_lists_the_templates_base`).
    ///
    /// upstream: classic/src/game/Mails/MailHandler.cpp `HandleGetMailList` (:603
    /// `data << uint32(item ? item->GetSpellCharges() : 0)`)
    #[test]
    fn a_part_spent_charged_attachment_lists_the_charges_it_was_mailed_with() {
        // Arrange: entry 42 is a 20-use expendable; this instance has 3 uses left.
        let now = 10_000;
        let mut mail = row(5, now - 1, 42);
        mail.item_spell_charges = Some(-3);
        let rows = [mail];

        // Act
        let result = list_result(&rows, now, |_| AttachmentTemplate {
            max_durability: 0,
            spell_charges: -20,
        });

        // Assert: the instance's own count, sign-preserved.
        assert_eq!(result[0].item.spell_charges, 0xFFFF_FFFD);
    }

    /// An attachment that has never been used carries no `item_instance.spell_charges` row, and
    /// falls back to the template's base exactly as `Item::LoadFromDB` does.
    ///
    /// Mutation: `unwrap_or(0)` instead of `unwrap_or(spell_charges)` fails this test alone.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` (the
    /// `proto->Spells[i].SpellCharges` fallback)
    #[test]
    fn an_untouched_charged_attachment_lists_the_templates_base() {
        // Arrange: no persisted count for the attachment.
        let now = 10_000;
        let rows = [row(5, now - 1, 42)];
        assert_eq!(rows[0].item_spell_charges, None, "nothing persisted");

        // Act
        let result = list_result(&rows, now, |_| AttachmentTemplate {
            max_durability: 0,
            spell_charges: -20,
        });

        // Assert
        assert_eq!(result[0].item.spell_charges, 0xFFFF_FFEC);
    }

    /// A mail with no attachment reports no charges at all — upstream's `: 0` arm. `clear_item`
    /// nulls `item_entry` alongside `item_guid`, so the template lookup misses and the default
    /// `AttachmentTemplate` is what a charge-less mail resolves to.
    ///
    /// upstream: the `item ? … : 0` ternaries of `HandleGetMailList`
    #[test]
    fn a_mail_with_no_attachment_reports_no_charges() {
        // Arrange: a bare money mail (item entry 0).
        let now = 10_000;
        let rows = [row(5, now - 1, 0)];

        // Act: even a template resolver that would answer for entry 0 is never consulted with one.
        let result = list_result(&rows, now, |entry| {
            assert_eq!(entry, 0, "a mail with no attachment has no entry");
            AttachmentTemplate::default()
        });

        // Assert
        assert_eq!(result[0].item.spell_charges, 0);
        assert_eq!(result[0].item.entry, 0);
    }

    /// An expired mail as the reaper reads it: a plain player-to-player letter whose attachments
    /// were created and which still carries one.
    fn expired(item_guid: Option<u32>, has_items: bool) -> ExpiredMail {
        ExpiredMail {
            id: 1,
            message_type: message_type::NORMAL,
            sender: 7,
            receiver: 8,
            has_items,
            item_guid,
            checked: 0,
        }
    }

    #[test]
    fn an_expired_player_mail_with_an_item_is_returned() {
        // Arrange: an ordinary player-to-player mail carrying an item, never returned before.
        let mail = expired(Some(42), true);

        // Act
        let action = expiry_action(&mail);

        // Assert
        assert_eq!(action, ExpiryAction::ReturnToSender);
    }

    /// The reaper's branch is upstream's `if (has_items)` — the stored column — not "an item is
    /// attached right now". A receiver who takes the attachment nulls `item_guid` and leaves
    /// `has_items` set, and upstream STILL bounces that mail: the sender gets an empty letter back,
    /// marked RETURNED. Gating on `item_guid.is_some()` deleted it instead, so the sender was never
    /// told their parcel had been collected.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::ReturnOrDeleteOldMails` — the
    /// `bool has_items = fields[5].GetBool();` it reads and the `if (has_items)` it branches on.
    #[test]
    fn an_expired_player_mail_whose_item_was_already_taken_still_bounces() {
        // Arrange: the attachment is gone (taken), but the mail remembers it once had one.
        let mail = expired(None, true);

        // Act
        let action = expiry_action(&mail);

        // Assert: an empty bounce, not a deletion.
        assert_eq!(action, ExpiryAction::ReturnToSender);
    }

    #[test]
    fn an_expired_player_mail_with_only_money_is_deleted() {
        // Arrange: a player mail with attached money but NO item, so `has_items` is false. The
        // reference reaper gates the bounce on `has_items` (items only), so a money-only mail is
        // deleted — the copper is destroyed, not returned.
        // upstream: ObjectMgr::ReturnOrDeleteOldMails `if (has_items)`.
        let mail = expired(None, false);

        // Act
        let action = expiry_action(&mail);

        // Assert
        assert_eq!(action, ExpiryAction::Delete);
    }

    #[test]
    fn an_expired_player_mail_with_no_attachment_is_deleted() {
        // Arrange: an empty player mail (no item, no money) is just reaped.
        let mail = expired(None, false);

        // Act
        let action = expiry_action(&mail);

        // Assert
        assert_eq!(action, ExpiryAction::Delete);
    }

    #[test]
    fn an_expired_auction_mail_is_deleted_not_returned() {
        // Arrange: a non-player (auction) mail with an item is never bounced to a player sender.
        let mut mail = expired(Some(42), true);
        mail.message_type = message_type::AUCTION;

        // Act
        let action = expiry_action(&mail);

        // Assert
        assert_eq!(action, ExpiryAction::Delete);
    }

    #[test]
    fn an_already_returned_mail_is_deleted_on_second_expiry() {
        // Arrange: a player mail that was already returned once cannot be returned again.
        let mut mail = expired(Some(42), true);
        mail.checked = check_mask::RETURNED;

        // Act
        let action = expiry_action(&mail);

        // Assert
        assert_eq!(action, ExpiryAction::Delete);
    }

    #[test]
    fn a_cod_payment_mail_is_deleted_not_returned() {
        // Arrange: a COD payment mail to the seller is reaped, not bounced back to the buyer.
        let mut mail = expired(None, true);
        mail.checked = check_mask::COD_PAYMENT;

        // Act
        let action = expiry_action(&mail);

        // Assert
        assert_eq!(action, ExpiryAction::Delete);
    }

    /// A loot store holding one guaranteed `mail_loot_template` row for `template` plus the
    /// `item_template` half the attachment needs, with `max_stack` as the item's stack cap.
    fn mail_store(template: u32, item: u32, count: u32, max_stack: u32) -> crate::loot::LootStore {
        let mut store = known_item(item, max_stack);
        store.push_mail_drop(template, item, count);
        store
    }

    /// A loot store that knows `item` (stacking to `max_stack`) but has no mail-loot rows yet.
    fn known_item(item: u32, max_stack: u32) -> crate::loot::LootStore {
        let mut store = crate::loot::LootStore::with_named_items([(item, "Reward")]);
        store.push_item(
            item,
            crate::loot::ItemInfo {
                display_id: 0,
                stack_size: max_stack,
                buy_price: 0,
                sell_price: 0,
                buy_count: 1,
                max_durability: 0,
                allowable_class: u32::MAX,
                allowable_race: u32::MAX,
                bonding: 0,
                food_type: 0,
                item_level: 1,
                quality: 1,
                required_reputation_faction: 0,
                required_reputation_rank: 0,
                required_honor_rank: 0,
                required_level: 0,
                spell_id_1: 0,
                spell_charges_base: 0,
                min_money_loot: 0,
                max_money_loot: 0,
            },
            crate::entities::ItemTemplate {
                max_stack,
                ..crate::entities::ItemTemplate::test_zeroed()
            },
        );
        store
    }

    /// The whole point of the 74 `quest_template.rewmailtemplateid` rows: the mail generates the
    /// item its `mail_loot_template` promises, and the `item_instance` that will be written agrees
    /// with the `mail` row that points at it — same guid, same entry.
    ///
    /// The port generated nothing at all: `mail_loot_template` was never loaded, so every one of
    /// those 74 reward mails would have arrived as an empty letter.
    ///
    /// Mutation: dropping the `attachment` argument from [`template_mail`] (or having
    /// [`prepare_items`] return an empty vec) fails this test.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::prepareItems` +
    /// `MailDraft::SendMailTo`
    #[test]
    fn a_template_mail_carries_the_item_its_loot_template_promises() {
        // Arrange: mail template 103 hands out one of item 21746.
        const TEMPLATE: u32 = 103;
        const ITEM: u32 = 21_746;
        let store = mail_store(TEMPLATE, ITEM, 1, 20);

        // Act: roll the attachment, mint its guid, and build the mail row.
        let rolled = prepare_items(TEMPLATE, &store, &ADMITS, &mut rand::rng());
        let attachment = rolled.first().copied().map(|item| (4_242, item));
        let mail = template_mail(
            &TemplateMailSpec {
                receiver: 7,
                sender_type: message_type::CREATURE,
                sender: 11_811,
                mail_template_id: TEMPLATE,
                money: 0,
                deliver_delay: 86_400,
            },
            1_000,
            attachment,
            true,
        );

        // Assert: one item, and the mail row points at exactly the instance that will be inserted.
        assert_eq!(rolled.len(), 1, "the template promises one item");
        assert_eq!(rolled[0].entry, ITEM);
        assert_eq!(rolled[0].count, 1);
        assert_eq!(mail.item_guid, Some(4_242), "the minted instance guid");
        assert_eq!(mail.item_entry, Some(ITEM), "denormalized for the inbox");
        assert_eq!(mail.mail_template_id, TEMPLATE);
        assert_eq!(mail.message_type, message_type::CREATURE);
        assert_eq!(mail.sender, 11_811, "a creature_template entry, not a guid");
        assert_eq!(
            mail.deliver_time,
            1_000 + 86_400,
            "rewmaildelaysecs applies"
        );
        assert_eq!(mail.expire_time, 1_000 + 86_400 + EXPIRE_NORMAL_SECS);
        assert_eq!(mail.checked, check_mask::HAS_BODY);
        assert!(
            mail.has_items,
            "the roll ran at send, so nothing may roll it again"
        );
    }

    /// A template mail posted to an **online** receiver is flagged generated even when its template
    /// had no loot at all — upstream's `has_items` means "the roll has run", not "an item is
    /// attached" ("true, if mail have items or mail have template and items generated (maybe
    /// none)"). Without this, the three text-only `SEND_MAIL` script templates would be re-rolled
    /// at every single login of every receiver, forever.
    ///
    /// Mutation: `has_items: attachment.is_some()` in [`template_mail`] fails this test.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendMailTo`
    /// (`if (prepareItems(pReceiver)) has_items = true;`)
    #[test]
    fn a_text_only_template_mail_is_still_flagged_generated_at_send() {
        // Arrange / Act: template 107 has no loot rows, so the roll produced nothing.
        let mail = template_mail(
            &TemplateMailSpec {
                receiver: 7,
                sender_type: message_type::CREATURE,
                sender: 11_811,
                mail_template_id: 107,
                money: 0,
                deliver_delay: 0,
            },
            0,
            None,
            true,
        );

        // Assert
        assert_eq!(mail.item_guid, None, "nothing to attach");
        assert!(mail.has_items, "but the roll has run");
        assert!(!owes_template_items(
            mail.mail_template_id,
            mail.has_items,
            mail.item_guid
        ));
    }

    /// The **offline** arm: a template mail posted to a receiver who is not in the world is stored
    /// with its items still owed, and the character load is what mints them.
    ///
    /// Mutation: hard-coding `has_items: true` in [`template_mail`] fails this test.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendMailTo` — the `if (pReceiver)`
    /// guard around `prepareItems`, i.e. "for offline player items will generated at open"
    #[test]
    fn a_template_mail_posted_to_an_offline_receiver_still_owes_its_items() {
        // Arrange / Act: no roll ran, so no attachment and no flag.
        let mail = template_mail(
            &TemplateMailSpec {
                receiver: 7,
                sender_type: message_type::CREATURE,
                sender: 11_811,
                mail_template_id: 103,
                money: 0,
                deliver_delay: 0,
            },
            0,
            None,
            false,
        );

        // Assert: the load-time generator will pick this one up.
        assert!(!mail.has_items);
        assert!(owes_template_items(
            mail.mail_template_id,
            mail.has_items,
            mail.item_guid
        ));
    }

    /// The idempotency that `has_items` exists for: once the load-time generator has run, the mail
    /// never generates again — **including** after the receiver takes the attachment, which nulls
    /// `item_guid` but must not un-flag the mail. A generator keyed on "this mail has no item"
    /// alone would re-mint the reward on every login after it was taken, which is an infinite item
    /// duplication bug.
    ///
    /// Mutation: dropping the `!has_items` term from [`owes_template_items`] fails this test.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadMails`
    /// (`if (m->mailTemplateId && !m->has_items)`)
    #[test]
    fn a_template_mail_whose_attachment_was_taken_never_regenerates_it() {
        // Arrange: generated, then taken (`clear_item` nulls the guid but leaves the flag).
        let taken = owes_template_items(103, true, None);

        // Assert
        assert!(!taken, "an emptied inbox slot is not an ungenerated one");
    }

    /// `prepareTemplateItems` returns immediately when the mail already carries items, so an
    /// attachment is never topped up by a second roll — the guard that saves a half-written send
    /// (attachment row committed, flag update lost) from minting a *second* reward.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems`
    /// (`if (!mailTemplateId || !items.empty()) return;`)
    #[test]
    fn a_template_mail_that_already_carries_an_attachment_is_not_topped_up() {
        assert!(!owes_template_items(103, false, Some(4_242)));
    }

    /// An ordinary letter has no template to roll, so the load-time generator must never look at
    /// it — however its `has_items` reads.
    ///
    /// upstream: the `mailTemplateId &&` half of `_LoadMails`' guard.
    #[test]
    fn an_ordinary_mail_never_owes_template_items() {
        assert!(!owes_template_items(0, false, None));
        assert!(!owes_template_items(0, false, Some(4_242)));
    }

    /// Most mail templates are text only — the three live `SEND_MAIL` db-script rows (templates
    /// 101, 107, 123) have no `mail_loot_template` rows at all. Such a mail must still be posted,
    /// just with nothing attached; the reference passes `noEmptyError` for exactly this.
    ///
    /// upstream: `FillLoot(id, LootTemplates_Mail, player, true, /*noEmptyError*/ true)`
    #[test]
    fn a_text_only_mail_template_posts_with_no_attachment() {
        // Arrange: a store that knows template 103 but nothing about 107.
        let store = mail_store(103, 21_746, 1, 20);

        // Act
        let rolled = prepare_items(107, &store, &ADMITS, &mut rand::rng());
        let mail = template_mail(
            &TemplateMailSpec {
                receiver: 7,
                sender_type: message_type::CREATURE,
                sender: 11_811,
                mail_template_id: 107,
                money: 0,
                deliver_delay: 0,
            },
            0,
            None,
            true,
        );

        // Assert
        assert!(rolled.is_empty(), "no loot rows, no attachment");
        assert_eq!(mail.item_guid, None);
        assert_eq!(mail.item_entry, None);
        assert_eq!(mail.mail_template_id, 107, "the letter is still rendered");
    }

    /// A mail id of `0` is "this is not a template mail" and must never reach the loot store.
    #[test]
    fn a_mail_with_no_template_generates_nothing() {
        let store = mail_store(103, 21_746, 1, 20);
        assert!(prepare_items(0, &store, &ADMITS, &mut rand::rng()).is_empty());
    }

    /// `Item::CreateItem` clamps the requested stack to the prototype's `GetMaxStackSize()` before
    /// it creates anything, so a `mail_loot_template` row asking for more than one stack's worth
    /// yields a legal item rather than an over-full one.
    ///
    /// Mutation: dropping the `clamp` in [`prepare_items`] fails this test.
    ///
    /// upstream: classic/src/game/Entities/Item.cpp `Item::CreateItem`
    /// (`if (count > pProto->GetMaxStackSize()) count = pProto->GetMaxStackSize();`)
    #[test]
    fn a_mail_attachment_stack_is_clamped_to_the_item_template() {
        // Arrange: the loot row asks for 40 of an item that stacks to 20.
        let store = mail_store(103, 21_746, 40, 20);

        // Act
        let rolled = prepare_items(103, &store, &ADMITS, &mut rand::rng());

        // Assert
        assert_eq!(rolled.len(), 1);
        assert_eq!(rolled[0].count, 20, "clamped to the template's max stack");
    }

    /// A `mail_loot_template` row naming an item with no `item_template` (a content typo) must not
    /// consume the mail's single slot: upstream re-tests `m_items.size() < MAX_MAIL_ITEMS` on every
    /// loot item and only grows the map when `Item::CreateItem` actually returned one, so the next
    /// row still gets its chance.
    ///
    /// Mutation: moving the `.take(MAX_MAIL_ITEMS)` ahead of the `filter_map` fails this test.
    ///
    /// upstream: the `if (m_items.size() < MAX_MAIL_ITEMS) { if (Item* item = …) … }` of
    /// `MailDraft::prepareItems`
    #[test]
    fn an_unknown_item_in_a_mail_template_does_not_consume_the_attachment_slot() {
        // Arrange: a phantom entry rolled FIRST, then the real reward.
        let mut store = known_item(21_746, 20);
        store.push_mail_drop(103, 9_999_999, 1); // no item_template row
        store.push_mail_drop(103, 21_746, 1);

        // Act
        let rolled = prepare_items(103, &store, &ADMITS, &mut rand::rng());

        // Assert
        assert_eq!(rolled.len(), 1);
        assert_eq!(rolled[0].entry, 21_746, "the creatable row still lands");
    }

    /// Vanilla mail holds one attachment, and the `mail` row has one `item_guid` column to hold it:
    /// a template with several loot rows must not silently generate items no mail can carry.
    ///
    /// Mutation: removing the `.take(MAX_MAIL_ITEMS)` fails this test.
    ///
    /// upstream: the `if (m_items.size() < MAX_MAIL_ITEMS)` gate of `MailDraft::prepareItems`
    #[test]
    fn a_mail_never_generates_more_items_than_it_can_carry() {
        // Arrange: two guaranteed rows under one template.
        let mut store = mail_store(103, 21_746, 1, 20);
        store.push_item(
            20_469,
            store.item_info(21_746).expect("seeded"),
            crate::entities::ItemTemplate {
                max_stack: 20,
                ..crate::entities::ItemTemplate::test_zeroed()
            },
        );
        store.push_mail_drop(103, 20_469, 1);

        // Act
        let rolled = prepare_items(103, &store, &ADMITS, &mut rand::rng());

        // Assert
        assert_eq!(rolled.len(), MAX_MAIL_ITEMS, "one attachment, no more");
    }

    /// The session advisory lock every live-schema test that writes `vanilla.mail` holds for its
    /// whole run. Those tests pick a row id from `MAX(id)` (the server's allocator lives in the
    /// server process), and `just check-db` runs them in parallel processes against one database, so
    /// two of them could read the same `MAX` and collide on `mail_pkey`. The lock lives on its own
    /// connection and is released when that connection is dropped at the end of the test.
    async fn live_mail_lock(
        pool: &db::PgPool,
    ) -> anyhow::Result<sqlx::pool::PoolConnection<sqlx::Postgres>> {
        /// The lock's key: any constant no other code takes.
        const LIVE_MAIL_TESTS: i64 = 0x6F6D_616E_6D61_696C;
        let mut connection = pool.acquire().await?;
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(LIVE_MAIL_TESTS)
            .execute(&mut *connection)
            .await?;
        Ok(connection)
    }

    /// The deferred half of template-mail delivery, end to end against the real schema: post a
    /// template mail the way a sender addressing an **offline** receiver does (no roll, `has_items`
    /// false), then run the character-load generator and watch the attachment appear.
    ///
    /// [`load_pending_template_mails`], [`attach_generated_item`] and [`set_has_items`] are runtime
    /// `sqlx` statements, not the compile-time-checked macros (a new macro query would have to be
    /// baked into the frozen `.sqlx` cache), so nothing offline proves that `mail.has_items` exists,
    /// that it is a `boolean` rather than the `tinyint` upstream uses, or that `receiver_guid`
    /// really binds as `i64` while `id` binds as `i32`. A mistyped bind here returns *no rows and no
    /// error*: every offline-sent reward mail would silently stay empty forever.
    ///
    /// It then pins the property the whole `has_items` column exists for: after the receiver takes
    /// the attachment — which nulls `item_guid` — a second run of the generator mints **nothing**.
    /// Without the flag that is an unbounded item duplication, one free reward per login.
    ///
    /// Requires migration `0085_mail_has_items.sql`, which this test applies through the real
    /// migrator (`CHARACTER_MIGRATIONS`), so `_sqlx_migrations` stays in sync.
    ///
    /// Named to be collected by `just check-db`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadMails` +
    /// classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems`
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    #[expect(
        clippy::too_many_lines,
        reason = "one cohesive round trip: post, generate, take, re-run, clean up — splitting it \
                  would need the same fixture and the same cleanup twice"
    )]
    async fn the_template_mail_generation_queries_decodes_against_the_live_schema()
    -> anyhow::Result<()> {
        const TEMPLATE: u32 = 84;
        const ITEM: u32 = 21_746;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
            .execute(&pool)
            .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;
        // Held until the test returns: every live-schema test that posts mail picks its id from
        // `MAX(id)`, so two running at once would pick the same one.
        let _serialized = live_mail_lock(&pool).await?;

        // The column must be a real `boolean`: a widening or a rename makes every statement below
        // fail at runtime, inside a login path that only logs.
        let declared: Option<String> = sqlx::query_scalar(
            "SELECT data_type FROM information_schema.columns \
             WHERE table_schema = 'vanilla' AND table_name = 'mail' AND column_name = 'has_items'",
        )
        .fetch_optional(&pool)
        .await?;
        assert_eq!(
            declared.as_deref(),
            Some("boolean"),
            "vanilla.mail.has_items must exist as a boolean"
        );

        // A real character to receive the mail: `item_instance.owner_guid` has a foreign key, so an
        // invented guid would fail for the wrong reason.
        let receiver: i32 = sqlx::query_scalar("SELECT guid FROM vanilla.character LIMIT 1")
            .fetch_one(&pool)
            .await?;
        let receiver = receiver.unsigned_abs();
        // Ids far above anything allocated, so nothing can collide with a live row.
        let mail_id: i32 =
            sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) + 1000000 FROM vanilla.mail")
                .fetch_one(&pool)
                .await?;
        let mail_id = mail_id.unsigned_abs();
        let next_item: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(item_guid), 0) + 1000000 FROM vanilla.item_instance",
        )
        .fetch_one(&pool)
        .await?;
        db::item_ids::seed(next_item.unsigned_abs());

        // Arrange: the offline arm of `SendMailTo` — the mail is stored, its items are not.
        let outgoing = template_mail(
            &TemplateMailSpec {
                receiver,
                sender_type: message_type::CREATURE,
                sender: 11_811,
                mail_template_id: TEMPLATE,
                money: 0,
                deliver_delay: 0,
            },
            0,
            None,
            false,
        );
        insert(&pool, mail_id, &outgoing).await?;

        // Every check inside is an `ensure!`, not an `assert!`: a failure must return here rather
        // than unwind, so the cleanup below always runs and the live tables are left untouched.
        let result = async {
            let pending = load_pending_template_mails(&pool, receiver).await?;
            anyhow::ensure!(
                pending.contains(&PendingTemplateMail {
                    id: mail_id,
                    mail_template_id: TEMPLATE,
                }),
                "the stored mail still owes its items"
            );

            // Act: the character load mints them.
            let store = mail_store(TEMPLATE, ITEM, 1, 20);
            let generated = generate(&pool, &store, receiver).await?;
            anyhow::ensure!(generated >= 1, "the pending mail was processed");

            // Assert: the mail now carries the attachment and is flagged generated…
            let (item_guid, item_entry, has_items): (Option<i32>, Option<i32>, bool) =
                sqlx::query_as(
                    "SELECT item_guid, item_entry, has_items FROM vanilla.mail WHERE id = $1",
                )
                .bind(i32::try_from(mail_id)?)
                .fetch_one(&pool)
                .await?;
            let minted = item_guid.ok_or_else(|| {
                anyhow::anyhow!("the attachment guid never landed on the mail row")
            })?;
            anyhow::ensure!(
                item_entry == Some(i32::try_from(ITEM)?),
                "the promised entry"
            );
            anyhow::ensure!(has_items, "and the mail is flagged generated");
            // …and the instance it points at really exists, owned by the receiver.
            let (stored_owner, stored_entry): (i32, i32) = sqlx::query_as(
                "SELECT owner_guid, entry FROM vanilla.item_instance WHERE item_guid = $1",
            )
            .bind(minted)
            .fetch_one(&pool)
            .await?;
            anyhow::ensure!(
                stored_owner.unsigned_abs() == receiver,
                "owned by the receiver"
            );
            anyhow::ensure!(stored_entry.unsigned_abs() == ITEM, "the promised item");

            // Act: the receiver takes the attachment, then logs in again.
            clear_item(&pool, mail_id).await?;
            let after_take = load_pending_template_mails(&pool, receiver).await?;
            anyhow::ensure!(
                !after_take.iter().any(|row| row.id == mail_id),
                "a taken attachment is not an ungenerated one"
            );
            let regenerated = generate(&pool, &store, receiver).await?;

            // Assert: nothing was minted a second time.
            let instances: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM vanilla.item_instance WHERE owner_guid = $1 AND entry = $2 \
                 AND item_guid >= $3",
            )
            .bind(i32::try_from(receiver)?)
            .bind(i32::try_from(ITEM)?)
            .bind(minted)
            .fetch_one(&pool)
            .await?;
            anyhow::ensure!(
                instances == 1,
                "exactly one reward, however often they log in"
            );
            anyhow::ensure!(regenerated == 0, "and no mail was reprocessed");
            anyhow::Ok(())
        }
        .await;

        // Cleanup runs whichever way the checks went, so a failure leaves no rows behind.
        sqlx::query("DELETE FROM vanilla.mail WHERE id = $1")
            .bind(i32::try_from(mail_id)?)
            .execute(&pool)
            .await?;
        sqlx::query("DELETE FROM vanilla.item_instance WHERE item_guid >= $1")
            .bind(next_item)
            .execute(&pool)
            .await?;
        result?;
        Ok(())
    }

    /// The reaper's working-set query, against the real schema.
    ///
    /// [`load_expired`] is a runtime `sqlx::query_as` (the `.sqlx` cache is frozen, so the
    /// `has_items` column migration `0085` added cannot be folded into the checked macro), which
    /// means nothing offline proves that its seven columns decode into the seven Rust types the
    /// tuple names. Every one of them is a trap: `id` and `item_guid` are `int4` while
    /// `sender_guid`/`receiver_guid` are `int8`, `message_type` is `int2`, and `has_items` is a
    /// `boolean` rather than the `tinyint` upstream uses. A mistyped bind makes the whole reaper
    /// error out once a day, in a periodic task that only logs.
    ///
    /// It then pins the decision the column exists for end to end: a mail whose attachment was
    /// taken (`item_guid` NULL, `has_items` still true) comes back from the query as a
    /// `ReturnToSender`, not a `Delete`.
    ///
    /// Named to be collected by `just check-db`.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::ReturnOrDeleteOldMails`
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_expired_mail_reaper_queries_decodes_against_the_live_schema() -> anyhow::Result<()>
    {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
            .execute(&pool)
            .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;
        // Held until the test returns; see `live_mail_lock`.
        let _serialized = live_mail_lock(&pool).await?;

        let receiver: i32 = sqlx::query_scalar("SELECT guid FROM vanilla.character LIMIT 1")
            .fetch_one(&pool)
            .await?;
        let receiver = receiver.unsigned_abs();
        let mail_id: i32 =
            sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) + 1000000 FROM vanilla.mail")
                .fetch_one(&pool)
                .await?;
        let mail_id = mail_id.unsigned_abs();

        // Arrange: an expired player letter that HAD an attachment and no longer does — the exact
        // row the old `item_guid.is_some()` gate deleted and upstream bounces.
        let outgoing = OutgoingMail {
            message_type: message_type::NORMAL,
            stationery: STATIONERY_DEFAULT,
            sender: receiver,
            receiver,
            subject: "taken".to_owned(),
            body: String::new(),
            money: 0,
            cod: 0,
            item_guid: None,
            item_entry: None,
            has_items: true,
            checked: 0,
            deliver_time: 0,
            expire_time: 1,
            mail_template_id: 0,
        };
        insert(&pool, mail_id, &outgoing).await?;

        let result = async {
            // Act: the reaper's own statement, decoded into its own type.
            let expired = load_expired(&pool, 2).await?;
            let row = expired
                .iter()
                .find(|row| row.id == mail_id)
                .ok_or_else(|| anyhow::anyhow!("the expired mail was not read back"))?;

            // Assert: the column decoded, and the decision follows it rather than the attachment.
            anyhow::ensure!(row.has_items, "has_items decoded as the stored TRUE");
            anyhow::ensure!(row.item_guid.is_none(), "with no attachment left");
            anyhow::ensure!(row.receiver == receiver, "receiver_guid decoded from int8");
            anyhow::ensure!(
                expiry_action(row) == ExpiryAction::ReturnToSender,
                "an emptied mail bounces rather than being deleted"
            );
            anyhow::Ok(())
        }
        .await;

        sqlx::query("DELETE FROM vanilla.mail WHERE id = $1")
            .bind(i32::try_from(mail_id)?)
            .execute(&pool)
            .await?;
        result?;
        Ok(())
    }

    #[test]
    fn the_inbox_is_capped_at_the_client_limit() {
        // Arrange: more delivered mails than the client can hold.
        let now = 10_000;
        let count = u32::try_from(MAX_INBOX).unwrap_or(0) + 5;
        let rows: Vec<MailRow> = (0..count).map(|i| row(i + 1, now - 1, 0)).collect();

        // Act
        let result = list_result(&rows, now, |_| AttachmentTemplate::default());

        // Assert
        assert_eq!(result.len(), MAX_INBOX);
    }
}
