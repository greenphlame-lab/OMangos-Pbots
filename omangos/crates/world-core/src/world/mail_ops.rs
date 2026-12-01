//! Mail opcode handlers, relocated verbatim from [`MapState`](super::MapState).
//!
//! The `MSG_*_MAIL` / `CMSG_SEND_MAIL` handlers a player runs at a mailbox — sending mail, listing
//! the inbox, marking read, taking money/items, returning, making a text item permanent, deleting,
//! and the next-mail-time / body queries, plus the shared result-packet and completion helpers. All
//! fire on the opcode path (DB-backed `async`), never on the 20 Hz tick. Grouped here as module free
//! functions over `&mut MapState` (the proven free-fn relocation pattern); the shared item/inventory
//! helpers they call stay on `MapState`. Byte-identical bodies, doc comments, and `upstream:`
//! provenance tags carried unchanged.

use shared::{HighGuid, ObjectGuid};

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::{ITEM_DYNFLAG_BINDED, MapState, is_alliance_race, now_unix, trade_ops};
use super::{gm_state, loot_state};
use crate::entities::{self, Entity};
use crate::inventory;
use crate::mail;
use wire::server::mail::{action, result};

/// Whether `player` may use `mailbox` right now: a mailbox game object, with the player out of
/// taxi and crowd control and within the object's interaction reach.
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::CheckMailBox` →
/// `Player::GetGameObjectIfCanInteractWith(guid, GAMEOBJECT_TYPE_MAILBOX)`
pub(crate) fn valid_mailbox(world: &MapState, player: ObjectGuid, mailbox: ObjectGuid) -> bool {
    matches!(world.sim.map.get(mailbox),
        Some(Entity::GameObject(go)) if go.go_type == entities::go_type::MAILBOX)
        && world.go_if_can_interact(player, mailbox)
}

/// Sends a `SMSG_SEND_MAIL_RESULT` carrying a `Send` outcome (the send-side error/ok codes).
pub(crate) fn mail_send_status(world: &MapState, player: ObjectGuid, error: u32) {
    let (opcode, body) = wire::server::mail::send_mail_result(0, action::SEND, error, 0, 0, 0);
    world.send_raw(player, opcode, body);
}

/// Why the attachment cannot ride this mail, or `None` when it may. In upstream's order:
/// `CanBeTraded` (soulbound instance, bind-on-pickup / quest template), then the conjured flag and
/// a live item duration, then a wrapped item on a COD mail.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleSendMail`
fn attachment_refusal(item: &entities::OwnedItem, bonding: u8, cod: u32) -> Option<u32> {
    /// `ITEM_FLAG_CONJURED` — a mage-made consumable, never mailable.
    /// upstream: classic/src/game/Entities/ItemPrototype.h.
    const ITEM_FLAG_CONJURED: u32 = 0x0000_0002;
    /// `ITEM_DYNFLAG_WRAPPED` — the instance is gift-wrapped.
    /// upstream: classic/src/game/Entities/Item.h.
    const ITEM_DYNFLAG_WRAPPED: u32 = 0x0000_0008;
    if item.dyn_flags & ITEM_DYNFLAG_BINDED != 0 || bonding == 1 || bonding == 4 {
        return Some(result::ERR_MAIL_ATTACHMENT_INVALID);
    }
    if item.flags & ITEM_FLAG_CONJURED != 0 || item.duration != 0 {
        return Some(result::ERR_MAIL_ATTACHMENT_INVALID);
    }
    if cod > 0 && item.dyn_flags & ITEM_DYNFLAG_WRAPPED != 0 {
        return Some(result::ERR_CANT_SEND_WRAPPED_COD);
    }
    None
}

/// Tells `player` their mail was not sent, after a plugin refused it.
///
/// [`result::ERR_INTERNAL_ERROR`] is the generic failure: every other code in
/// [`wire::server::mail::result`] asserts something specific and untrue ("recipient not found",
/// "not enough money", "wrong team"), and a client told the wrong reason is worse than one told none.
/// The plugin that refused knows the real reason and can say it with a chat line.
#[cfg(feature = "plugins")]
pub(crate) fn mail_send_refused(world: &MapState, player: ObjectGuid) {
    mail_send_status(world, player, result::ERR_INTERNAL_ERROR);
}

/// Resolves `receiver_name` to a player guid **for the plugin gate only**, or `ObjectGuid::EMPTY` if
/// it names no character.
///
/// A separate, advisory lookup rather than a refactor of [`send_mail`]'s validation ladder: the
/// recipient is resolved deep inside that ladder (after the mailbox-proximity and self-send checks),
/// and the gate must fire from the command arm, where the map state is owned and a guest hook can be
/// called. Hoisting the resolution out would reorder the errors the client sees — a player standing
/// away from a mailbox would start getting "no such recipient" instead of silence.
///
/// So this never answers the client and never refuses anything: a name that does not resolve simply
/// yields `EMPTY`, and [`send_mail`] still produces the authoritative verdict from its own lookup. The
/// only cost of the two lookups disagreeing (a rename in between) is that the hook saw a stale guid.
///
/// Takes the pool rather than the map state because it `.await`s: a `&MapState` held across an await
/// would require `MapState: Sync`, which it is not (it owns per-map `RefCell` caches by design).
#[cfg(feature = "plugins")]
pub(crate) async fn gate_recipient_guid(pool: &db::PgPool, receiver_name: &str) -> ObjectGuid {
    if receiver_name.is_empty() {
        return ObjectGuid::EMPTY;
    }
    match entities::find_character_by_name(pool, receiver_name).await {
        Ok(Some((counter, _race, _account))) => {
            ObjectGuid::from_high_counter(HighGuid::Player, counter)
        }
        Ok(None) => ObjectGuid::EMPTY,
        Err(err) => {
            tracing::error!(
                ?err,
                "could not resolve a mail recipient for the plugin gate"
            );
            ObjectGuid::EMPTY
        }
    }
}

/// The sender guid and attachment entry of `mail_id`, **for the plugin gate only** — `(EMPTY, 0)` when
/// the mail is not this player's, is undelivered, or carries no item.
///
/// Advisory in the same way as [`gate_recipient_guid`]: it answers nothing and refuses nothing, so
/// [`mail_take_item`]'s own ladder still owns every error the client sees.
#[cfg(feature = "plugins")]
pub(crate) async fn gate_mail_attachment(
    pool: &db::PgPool,
    player_guid: ObjectGuid,
    mail_id: u32,
) -> (ObjectGuid, u32) {
    match mail::load_one(pool, mail_id, player_guid.counter()).await {
        Ok(Some(row)) if row.item_guid.is_some() => (
            ObjectGuid::from_high_counter(HighGuid::Player, row.sender),
            row.item_entry,
        ),
        Ok(_) => (ObjectGuid::EMPTY, 0),
        Err(err) => {
            tracing::error!(?err, "could not load a mail for the plugin gate");
            (ObjectGuid::EMPTY, 0)
        }
    }
}

/// `CMSG_SEND_MAIL`: validates and posts a mail (with optional item, money, COD) to a named
/// character. upstream: `WorldSession::HandleSendMail` + `MailDraft::SendMailTo`.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the CMSG_SEND_MAIL packet"
)]
#[expect(
    clippy::too_many_lines,
    reason = "a linear port of HandleSendMail's validation ladder"
)]
pub(crate) async fn send_mail(
    world: &mut MapState,
    player_guid: ObjectGuid,
    mailbox: ObjectGuid,
    receiver_name: &str,
    subject: String,
    body: String,
    item_guid: ObjectGuid,
    money: u32,
    cod: u32,
) {
    if !valid_mailbox(world, player_guid, mailbox) || receiver_name.is_empty() {
        return;
    }
    let Some(Entity::Player(sender)) = world.sim.map.get(player_guid) else {
        return;
    };
    let (sender_money, sender_race, sender_gm) = (sender.money, sender.race, sender.gm_level > 0);
    // Money and COD are mutually exclusive on one mail. upstream: the `money && COD` guard.
    if money != 0 && cod != 0 {
        return mail_send_status(world, player_guid, result::ERR_INTERNAL_ERROR);
    }
    let reqmoney = money.saturating_add(mail::SEND_COST);
    if sender_money < reqmoney {
        return mail_send_status(world, player_guid, result::ERR_NOT_ENOUGH_MONEY);
    }
    // Validate the attachment against the in-memory inventory before any async work.
    let attachment = if item_guid == ObjectGuid::default() {
        None
    } else {
        let item = sender
            .items
            .iter()
            .find(|owned| owned.guid == item_guid)
            .copied();
        let Some(item) = item else {
            return mail_send_status(world, player_guid, result::ERR_MAIL_ATTACHMENT_INVALID);
        };
        // A bag in a bag slot, or one still holding items, cannot be mailed — "prevent sending bag
        // with items (cheat: can be placed in bag after adding equipped empty bag to mail)".
        // upstream: `HandleSendMail` → `Item::CanBeTraded`.
        if !trade_ops::item_can_be_traded(&world.sim, player_guid, &item) {
            return mail_send_status(world, player_guid, result::ERR_MAIL_ATTACHMENT_INVALID);
        }
        // A soulbound instance (BoE worn / BoU used) or a bind-on-pickup/quest template can
        // never be mailed. upstream: `Item::CanBeTraded` → `IsSoulBound`.
        let bonding = world
            .sim
            .loot_state
            .store
            .item_info(item.entry)
            .map_or(0, |info| info.bonding);
        if let Some(refusal) = attachment_refusal(&item, bonding, cod) {
            return mail_send_status(world, player_guid, refusal);
        }
        Some(item)
    };
    // Resolve the recipient (DB; they are usually offline).
    let receiver = match entities::find_character_by_name(&world.sim.pool, receiver_name).await {
        Ok(Some(found)) => found,
        Ok(None) => return mail_send_status(world, player_guid, result::ERR_RECIPIENT_NOT_FOUND),
        Err(err) => {
            tracing::error!(?err, "could not resolve mail recipient");
            return;
        }
    };
    let (rc_guid, rc_race, _rc_account) = receiver;
    if rc_guid == player_guid.counter() {
        return mail_send_status(world, player_guid, result::ERR_CANNOT_SEND_TO_SELF);
    }
    // Cross-faction mail is blocked unless `AllowTwoSide.Interaction.Mail` is set or the sender is
    // a GM. upstream: `HandleSendMail` — `!ALLOW_TWO_SIDE_INTERACTION_MAIL && team mismatch &&
    // GetSecurity() == SEC_PLAYER`.
    if !world.sim.config.allow_two_side.interaction_mail
        && !sender_gm
        && is_alliance_race(sender_race) != is_alliance_race(rc_race)
    {
        return mail_send_status(world, player_guid, result::ERR_NOT_YOUR_TEAM);
    }
    match mail::count_inbox(&world.sim.pool, rc_guid).await {
        Ok(count) if count > mail::MAX_MAILBOX => {
            return mail_send_status(world, player_guid, result::ERR_RECIPIENT_CAP_REACHED);
        }
        Ok(_) => {}
        Err(err) => {
            tracing::error!(?err, "could not count recipient mailbox");
            return;
        }
    }
    // All checks passed: confirm, charge the sender, detach the item, and post the mail.
    mail_send_status(world, player_guid, result::OK);
    // upstream Eluna: PLAYER_EVENT_ON_SEND_MAIL — the send is validated and being posted.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::SendMail {
            player: player_guid,
            receiver: receiver_name.to_owned(),
            money,
        });
    world.charge_money(player_guid, reqmoney);
    // The attachment leaves the sender's bags synchronously; its DB detach is deferred alongside
    // the mail row below (both keyed by the mail id so they stay ordered).
    let detach_item = attachment.map(|item| {
        trade_ops::remove_traded_item(world, player_guid, &item);
        item.guid.counter()
    });
    let now = now_unix();
    // upstream: `MailDeliveryDelay`.
    let deliver_time = now + i64::from(world.sim.config.server.mail_delivery_delay);
    let expire_time = deliver_time
        + if cod > 0 {
            mail::EXPIRE_COD_SECS
        } else {
            mail::EXPIRE_NORMAL_SECS
        };
    let checked = if body.is_empty() {
        mail::check_mask::COPIED
    } else {
        mail::check_mask::HAS_BODY
    };
    let outgoing = mail::OutgoingMail {
        message_type: mail::message_type::NORMAL,
        stationery: mail::STATIONERY_DEFAULT,
        sender: player_guid.counter(),
        receiver: rc_guid,
        subject,
        body,
        money,
        cod,
        item_guid: attachment.map(|item| item.guid.counter()),
        item_entry: attachment.map(|item| item.entry),
        // A player-written letter has no template to generate from, so the flag is simply "does it
        // carry an item". upstream: `bool has_items = !m_items.empty();`
        has_items: attachment.is_some(),
        checked,
        deliver_time,
        expire_time,
        mail_template_id: 0,
    };
    // The mail exists the moment we mint its id; light the recipient's icon now and defer the DB
    // writes. upstream mints the id in memory too (`GenerateMailID`).
    let mail_id = db::mail_ids::allocate();
    world
        .sim
        .script_services
        .world
        .mail_delivered(ObjectGuid::from_high_counter(HighGuid::Player, rc_guid));
    // Fire-and-forget, keyed (and so ordered) by the mail id: detach the attachment into the
    // receiver's ownership first, then insert the mail row with its explicit id. Losing this
    // write to a crash means the mail won't survive a relog — tolerable, and near-impossible
    // given the allocated id + valid FKs.
    let pool = world.sim.pool.clone();
    crate::persist::submit(u64::from(mail_id), async move {
        if let Some(item_low) = detach_item
            && let Err(err) = entities::detach_item_to_mail(&pool, item_low, rc_guid).await
        {
            tracing::error!(?err, "could not detach mailed item");
            return;
        }
        if let Err(err) = mail::insert(&pool, mail_id, &outgoing).await {
            tracing::error!(?err, "could not store mail");
        }
    });
}

/// Posts a **template** mail — one whose subject and body the client renders from
/// `MailTemplate.dbc` rather than from stored text — generating the attachment its
/// `mail_loot_template` rows describe. This is the shared finisher behind both template-mail
/// senders: a quest's `rewmailtemplateid` reward mail and the `SEND_MAIL` db-script command.
///
/// This is upstream's **online-receiver** arm, and the only one either of this port's two template
/// senders can take: a quest reward mail addresses the player who just turned the quest in, and the
/// `SEND_MAIL` script command only fires when its target resolves to a `Player` on this map. So
/// `MailDraft::prepareItems` runs here, at send, exactly as `if (pReceiver)` does upstream, and the
/// mail is stored with `has_items` set. The offline arm — post the mail with `has_items = 0` and let
/// [`mail::prepare_template_items`] mint the items at the receiver's next character load — is ported
/// too, and is what any future sender that can address an offline player (upstream's `MassMailMgr`)
/// would take.
///
/// The attachment's `item_instance` row is written *before* the `mail` row so the mail's `item_guid`
/// never points at nothing; both are deferred behind the minted mail id, like every other mail
/// write.
///
/// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendMailTo` (the `prepareItems` +
/// `INSERT INTO mail` + `INSERT INTO mail_items` sequence)
pub(crate) fn send_template_mail(world: &MapState, spec: &mail::TemplateMailSpec) {
    // The loot window upstream builds is `Loot mailLoot(receiver, …)`: its owner set holds exactly
    // the addressee, so a conditional `mail_loot_template` row is judged against *them*, not against
    // whoever turned in the quest or ran the script. Both senders that reach this arm address a
    // player on this very map, which is what makes the gate answerable here.
    // upstream: classic/src/game/Mails/Mail.cpp `MailDraft::prepareItems` →
    // classic/src/game/Loot/LootMgr.cpp `LootTemplate::PlayerOrGroupFulfilsCondition`
    let receiver = ObjectGuid::from_high_counter(HighGuid::Player, spec.receiver);
    let attachment = mail::prepare_items(
        spec.mail_template_id,
        &world.sim.loot_state.store,
        &|condition| loot_state::looter_fulfils_condition(world, receiver, condition),
        &mut rand::rng(),
    )
    .first()
    .copied()
    .map(|item| (db::item_ids::allocate(), item));
    // `prepareItems` ran, so the mail is flagged generated whether or not the template had loot —
    // upstream's `if (prepareItems(pReceiver)) has_items = true;`, which is true for every non-zero
    // template id.
    let outgoing = mail::template_mail(spec, now_unix(), attachment, true);
    let mail_id = db::mail_ids::allocate();
    let receiver = spec.receiver;
    let mail_template_id = spec.mail_template_id;
    world
        .sim
        .script_services
        .world
        .mail_delivered(ObjectGuid::from_high_counter(HighGuid::Player, receiver));
    let pool = world.sim.pool.clone();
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
                mail_template_id,
                item = item.entry,
                "could not create the mail template's attachment; dropping the mail"
            );
            return;
        }
        if let Err(err) = mail::insert(&pool, mail_id, &outgoing).await {
            tracing::error!(?err, mail_template_id, "could not store template mail");
        }
    });
}

/// Mints the template items owed to a character who has just signed on — the **deferred** half of
/// template-mail delivery, for every mail posted to them while they were offline (the sender had no
/// player to roll `mail_loot_template` against, so it stored the mail with `has_items = 0`).
///
/// This runs from the map the character entered rather than from the character load, because that is
/// the only place the roll can be judged the way upstream judges it: `Mail::prepareTemplateItems`
/// takes the player, and its `Loot mailLoot(receiver, …)` gates each conditional row on them.
/// Upstream's ordering is the same — `Player::LoadFromDB` calls `SetMap` before `_LoadMails`.
///
/// Best-effort: a failure logs and leaves the mail un-flagged, so the next sign-on retries it. A
/// reward mail that cannot be minted must not cost the player their login.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadMails`
/// (`if (m->mailTemplateId && !m->has_items) m->prepareTemplateItems(this);`) +
/// classic/src/game/Mails/Mail.cpp `Mail::prepareTemplateItems`
/// The roll runs between the two `.await`s, not across either: a borrow of the map cannot be held
/// over an await point (the map task's future must stay `Send`), and the thread-local RNG cannot
/// either. So this reads the owed mails, rolls every one of them synchronously against the live map,
/// and only then writes the results back.
pub(crate) async fn generate_pending_template_mail(world: &mut MapState, player: ObjectGuid) {
    let pool = world.sim.pool.clone();
    let receiver = player.counter();
    let pending = match mail::load_pending_template_mails(&pool, receiver).await {
        Ok(pending) => pending,
        Err(err) => {
            return tracing::error!(
                guid = receiver,
                ?err,
                "could not read pending template mail"
            );
        }
    };
    if pending.is_empty() {
        return;
    }
    // Synchronous section: the receiver is on this map, so their conditional gate is answerable
    // exactly the way `Mail::prepareTemplateItems`' `Loot mailLoot(receiver, …)` asks it.
    let rolled: Vec<(mail::PendingTemplateMail, Option<mail::TemplateItem>)> = {
        let store = world.sim.loot_state.store.clone();
        let map = &*world;
        pending
            .into_iter()
            .map(|owed| {
                let mut rng = rand::rng();
                let item = mail::prepare_items(
                    owed.mail_template_id,
                    &store,
                    &|condition| loot_state::looter_fulfils_condition(map, player, condition),
                    &mut rng,
                )
                .first()
                .copied();
                (owed, item)
            })
            .collect()
    };
    let generated = mail::persist_template_items(&pool, receiver, &rolled).await;
    if generated > 0 {
        tracing::info!(
            guid = receiver,
            mails = generated,
            "generated template items for offline-sent mail"
        );
    }
}

/// `CMSG_GET_MAIL_LIST`: sends the player their inbox. upstream: `HandleGetMailList`.
pub(crate) async fn get_mail_list(
    world: &mut MapState,
    player_guid: ObjectGuid,
    mailbox: ObjectGuid,
) {
    if !valid_mailbox(world, player_guid, mailbox) {
        return;
    }
    let rows = match mail::load_inbox(&world.sim.pool, player_guid.counter()).await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::error!(?err, "could not load inbox");
            return;
        }
    };
    let now = now_unix();
    let records = mail::list_result(&rows, now, |entry| {
        world.sim.loot_state.store.item_info(entry).map_or_else(
            mail::AttachmentTemplate::default,
            |info| mail::AttachmentTemplate {
                max_durability: info.max_durability,
                spell_charges: info.spell_charges_base,
            },
        )
    });
    let (opcode, body) = wire::server::mail::mail_list_result(&records);
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_MAIL_MARK_AS_READ`: flags one of the player's mails read. upstream:
/// `HandleMailMarkAsRead`.
pub(crate) async fn mail_mark_read(world: &mut MapState, player_guid: ObjectGuid, mail_id: u32) {
    match mail::load_one(&world.sim.pool, mail_id, player_guid.counter()).await {
        Ok(Some(_)) => {
            if let Err(err) = mail::mark_read(&world.sim.pool, mail_id).await {
                tracing::error!(?err, "could not mark mail read");
            }
        }
        Ok(None) => {}
        Err(err) => tracing::error!(?err, "could not load mail"),
    }
}

pub(crate) async fn mail_query_next_time(world: &mut MapState, player_guid: ObjectGuid) {
    let now = now_unix();
    let unread = match mail::load_inbox(&world.sim.pool, player_guid.counter()).await {
        Ok(rows) => rows
            .iter()
            .any(|row| row.is_delivered(now) && row.checked & mail::check_mask::READ == 0),
        Err(err) => {
            tracing::error!(?err, "could not query mail time");
            return;
        }
    };
    let (opcode, body) = wire::server::mail::query_next_mail_time(unread);
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_ITEM_TEXT_QUERY`: serves a mail's body text (keyed on the mail id). upstream:
/// `HandleItemTextQuery`.
pub(crate) async fn mail_body_query(world: &mut MapState, player_guid: ObjectGuid, text_id: u32) {
    let body = match mail::load_one(&world.sim.pool, text_id, player_guid.counter()).await {
        Ok(Some(row)) => row.body,
        Ok(None) => String::new(),
        Err(err) => {
            tracing::error!(?err, "could not load mail body");
            return;
        }
    };
    let (opcode, body) = wire::server::mail::item_text_query_response(text_id, &body);
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_MAIL_TAKE_MONEY`: moves a mail's attached copper into the player's purse. upstream:
/// `HandleMailTakeMoney`.
pub(crate) async fn mail_take_money(world: &mut MapState, player_guid: ObjectGuid, mail_id: u32) {
    let now = now_unix();
    let row = match mail::load_one(&world.sim.pool, mail_id, player_guid.counter()).await {
        Ok(Some(row)) if row.is_delivered(now) && row.money > 0 => row,
        Ok(_) => return mail_money_taken(world, player_guid, mail_id, result::ERR_INTERNAL_ERROR),
        Err(err) => return tracing::error!(?err, "could not load mail"),
    };
    mail_money_taken(world, player_guid, mail_id, result::OK);
    // `is_loot = false`: this is the player's own money coming out of a mail, not a reward, so it
    // must not be routed through the money modifier a ruleset plugin uses to scale loot.
    loot_state::credit_loot_money(world, player_guid, row.money, false, false);
    if let Err(err) = mail::clear_money(&world.sim.pool, mail_id).await {
        tracing::error!(?err, "could not clear mail money");
    }
}

/// Sends a `MoneyTaken` mail result.
pub(crate) fn mail_money_taken(world: &MapState, player: ObjectGuid, mail_id: u32, error: u32) {
    let (opcode, body) =
        wire::server::mail::send_mail_result(mail_id, action::MONEY_TAKEN, error, 0, 0, 0);
    world.send_raw(player, opcode, body);
}

/// `CMSG_MAIL_TAKE_ITEM`: moves a mail's attached item into the player's bags, paying any COD
/// (which is mailed back to the sender). upstream: `HandleMailTakeItem`.
#[expect(
    clippy::too_many_lines,
    reason = "a linear port of HandleMailTakeItem (space check, COD, give, payback)"
)]
pub(crate) async fn mail_take_item(world: &mut MapState, player_guid: ObjectGuid, mail_id: u32) {
    let now = now_unix();
    let row = match mail::load_one(&world.sim.pool, mail_id, player_guid.counter()).await {
        Ok(Some(row)) if row.is_delivered(now) => row,
        Ok(_) => {
            return mail_item_taken(
                world,
                player_guid,
                mail_id,
                result::ERR_INTERNAL_ERROR,
                0,
                0,
                0,
            );
        }
        Err(err) => return tracing::error!(?err, "could not load mail"),
    };
    let Some(item_guid) = row.item_guid else {
        return mail_item_taken(
            world,
            player_guid,
            mail_id,
            result::ERR_INTERNAL_ERROR,
            0,
            0,
            0,
        );
    };
    // COD is paid up front from the taker's purse. upstream: the `GetMoney() < m->COD` guard.
    let player_money = match world.sim.map.get(player_guid) {
        Some(Entity::Player(player)) => player.money,
        _ => return,
    };
    if player_money < row.cod {
        return mail_item_taken(
            world,
            player_guid,
            mail_id,
            result::ERR_NOT_ENOUGH_MONEY,
            0,
            0,
            0,
        );
    }
    // The carry limit, BEFORE the free-slot search and before anything is committed.
    //
    // Upstream gates the whole take on `CanStoreItem`, which is `_CanTakeMoreSimilarItems` (the
    // `MaxCount` cap) *and* the space walk. This port only ever checked space, so a mailed item
    // could be taken past its cap — the mailbox was a way to hold two of a `maxcount = 1` item,
    // which is the state in-game report 89 was filed from. `attach_mail_item` INSERTs the
    // `character_inventory` row, so the check has to run ahead of it.
    // upstream: classic/src/game/Mails/MailHandler.cpp `HandleMailTakeItem` (:437-438) —
    // `InventoryResult msg = _player->CanStoreItem(...); if (msg == EQUIP_ERR_OK)`, else
    // `SendMailResult(..., MAIL_ERR_EQUIP_ERROR, msg)`; vmangos Handlers/MailHandler.cpp (:597).
    let refuse = |world: &MapState, code: u8| {
        mail_item_taken(
            world,
            player_guid,
            mail_id,
            result::ERR_EQUIP_ERROR,
            u32::from(code),
            0,
            0,
        );
    };
    let attachment = match entities::mail_attachment_entry(&world.sim.pool, item_guid).await {
        Ok(Some(attachment)) => attachment,
        Ok(None) => {
            return mail_item_taken(
                world,
                player_guid,
                mail_id,
                result::ERR_INTERNAL_ERROR,
                0,
                0,
                0,
            );
        }
        Err(err) => return tracing::error!(?err, "could not read mail attachment"),
    };
    let (attached_entry, attached_count) = attachment;
    let max_count = world
        .sim
        .loot_state
        .store
        .item_template(attached_entry)
        .map_or(0, |template| template.max_count);
    let over_cap = match world.sim.map.get(player_guid) {
        Some(Entity::Player(player)) => {
            inventory::similar_item_overflow(
                player,
                attached_entry,
                attached_count,
                max_count,
                None,
            ) > 0
        }
        _ => return,
    };
    if over_cap {
        return refuse(world, inventory::fail::TOO_MANY);
    }
    // The whole placement before committing: partial stacks topped up first, then at most one
    // free slot for the rest — so a stack that fits onto what the player already carries is taken
    // even with no empty slot.
    let placement = match mail_take_placement(world, player_guid, attached_entry, attached_count) {
        Ok(placement) => placement,
        Err(code) => return refuse(world, code),
    };
    for &(stack, bag, moved, new_count) in &placement.merges {
        world.stack_onto_item(player_guid, stack, bag, attached_entry, moved, new_count);
    }
    if let Some((bag, slot, rest)) = placement.free {
        let mut item = match entities::attach_mail_item(
            &world.sim.pool,
            item_guid,
            player_guid.counter(),
            bag,
            slot,
            &world.sim.loot_state.store,
        )
        .await
        {
            Ok(item) => item,
            Err(err) => {
                tracing::error!(?err, "could not attach mailed item");
                return;
            }
        };
        // `StoreItem` stores the ORIGINAL instance with what the merges left of it.
        if item.count != rest {
            item.count = rest;
            if let Err(err) =
                entities::save_stack_count(&world.sim.pool, item.guid.counter(), rest).await
            {
                tracing::error!(?err, "could not persist the taken stack's remainder");
            }
        }
        loot_state::finish_loot_store(world, player_guid, item);
    }
    let (entry, count) = (attached_entry, attached_count);
    // Pay the COD back to the sender as a fresh money mail.
    if row.cod > 0 {
        world.charge_money(player_guid, row.cod);
        let deliver_time = now;
        let cod_mail = mail::OutgoingMail {
            message_type: mail::message_type::NORMAL,
            stationery: mail::STATIONERY_DEFAULT,
            sender: player_guid.counter(),
            receiver: row.sender,
            subject: row.subject.clone(),
            body: String::new(),
            money: row.cod,
            cod: 0,
            item_guid: None,
            item_entry: None,
            has_items: false,
            checked: mail::check_mask::COD_PAYMENT,
            deliver_time,
            expire_time: deliver_time + mail::EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        };
        match mail::insert(&world.sim.pool, db::mail_ids::allocate(), &cod_mail).await {
            Ok(()) => world
                .sim
                .script_services
                .world
                .mail_delivered(ObjectGuid::from_high_counter(HighGuid::Player, row.sender)),
            Err(err) => tracing::error!(?err, "could not send COD payment"),
        }
    }
    if let Err(err) = mail::clear_item(&world.sim.pool, mail_id).await {
        tracing::error!(?err, "could not clear mail item");
    }
    // Merged whole onto existing stacks: the mailed instance itself is gone
    // (`_StoreItem`'s `pItem->SetState(ITEM_REMOVED)`).
    if placement.free.is_none()
        && let Err(err) = entities::delete_item(&world.sim.pool, item_guid).await
    {
        tracing::error!(?err, "could not delete a fully-merged mailed item");
    }
    mail_item_taken(world, player_guid, mail_id, result::OK, 0, entry, count);
}

/// Where a taken mail attachment of `entry`×`count` lands: the partial stacks it tops up
/// (`(stack guid, bag, moved, new count)`), then the free slot the rest goes into with that rest —
/// `None` when the merges absorb all of it. All-or-nothing, the refusal code otherwise.
///
/// upstream: classic/src/game/Mails/MailHandler.cpp `HandleMailTakeItem`'s
/// `CanStoreItem(NULL_BAG, NULL_SLOT, dest, it, ...)` then `MoveItemToInventory(dest, it, true)`
/// → classic/src/game/Entities/Player.cpp `Player::StoreItem` (earlier destinations merge clones,
/// the last one takes the instance itself)
fn mail_take_placement(
    world: &MapState,
    player_guid: ObjectGuid,
    entry: u32,
    count: u32,
) -> Result<MailPlacement, u8> {
    let plan = world.store_new_item_plan(player_guid, entry, count, None, &[])?;
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return Err(inventory::fail::NOT_FOUND);
    };
    let mut placement = MailPlacement::default();
    for &(bag, slot, moved) in &plan.destinations {
        match player
            .items
            .iter()
            .find(|item| item.bag == bag && item.slot == slot && item.entry == entry)
        {
            Some(stack) => placement
                .merges
                .push((stack.guid, bag, moved, stack.count + moved)),
            None => placement.free = Some((bag, slot, moved)),
        }
    }
    Ok(placement)
}

/// A [`mail_take_placement`] result.
#[derive(Debug, Default, PartialEq, Eq)]
struct MailPlacement {
    /// `(stack guid, bag, moved, new count)` for each partial stack the attachment tops up.
    merges: Vec<(ObjectGuid, u8, u32, u32)>,
    /// The free `(bag, slot)` the remainder goes into, and that remainder.
    free: Option<(u8, u8, u32)>,
}

/// Sends an `ItemTaken` mail result. `equip_error` rides only when `error` is
/// [`result::ERR_EQUIP_ERROR`]; `item`/`item_count` ride whenever the action is
/// [`action::ITEM_TAKEN`] regardless of `error` — see [`wire::server::mail::send_mail_result`].
pub(crate) fn mail_item_taken(
    world: &MapState,
    player: ObjectGuid,
    mail_id: u32,
    error: u32,
    equip_error: u32,
    item: u32,
    item_count: u32,
) {
    let (opcode, body) = wire::server::mail::send_mail_result(
        mail_id,
        action::ITEM_TAKEN,
        error,
        equip_error,
        item,
        item_count,
    );
    world.send_raw(player, opcode, body);
}

/// `CMSG_MAIL_CREATE_TEXT_ITEM`: copies a delivered letter's body into a permanent inventory
/// item ([`mail::BODY_ITEM_TEMPLATE`], item 8383). The new item carries the source mail's id in
/// `ITEM_FIELD_ITEM_TEXT_ID` (so the existing item-text query keeps serving its body) and the
/// original sender as `ITEM_FIELD_CREATOR`. The mail itself is kept, flagged `COPIED` so it
/// cannot be copied again. upstream: classic/src/game/Mails/MailHandler.cpp
/// [`HandleMailCreateTextItem`].
pub(crate) async fn mail_create_text_item(
    world: &mut MapState,
    player_guid: ObjectGuid,
    mail_id: u32,
) {
    let now = now_unix();
    // The mail must exist, be delivered, and carry body text (a non-empty body or a template id);
    // upstream gates on `!m->itemTextId && !m->mailTemplateId`.
    let row = match mail::load_one(&world.sim.pool, mail_id, player_guid.counter()).await {
        Ok(Some(row)) if row.is_delivered(now) && row.has_body_text() => row,
        Ok(_) => {
            return mail_made_permanent(world, player_guid, mail_id, result::ERR_INTERNAL_ERROR, 0);
        }
        Err(err) => return tracing::error!(?err, "could not load mail"),
    };
    // Find a backpack/bag slot before committing. upstream: `CanStoreItem(NULL_BAG, NULL_SLOT)`.
    let Some((bag, slot)) = world.first_free_slot(player_guid) else {
        return mail_made_permanent(
            world,
            player_guid,
            mail_id,
            result::ERR_EQUIP_ERROR,
            u32::from(inventory::fail::INVENTORY_FULL),
        );
    };
    let item_guid = db::item_ids::allocate();
    let Some(mut item) = entities::make_new_item(
        item_guid,
        mail::BODY_ITEM_TEMPLATE,
        1,
        bag,
        slot,
        &world.sim.loot_state.store,
    ) else {
        tracing::error!(?player_guid, "no item template for mail body item 8383");
        return mail_made_permanent(world, player_guid, mail_id, result::ERR_INTERNAL_ERROR, 0);
    };
    // The body item points at the source mail's id (the item-text query is keyed on it) and
    // records the original sender as its creator. upstream: SetUInt32Value(ITEM_FIELD_ITEM_TEXT_ID)
    // + SetGuidValue(ITEM_FIELD_CREATOR, ObjectGuid(HIGHGUID_PLAYER, m->sender)).
    item.item_text_id = mail_id;
    item.creator = ObjectGuid::from_high_counter(HighGuid::Player, row.sender);
    let owner = player_guid.counter();
    let pool = world.sim.pool.clone();
    loot_state::finish_loot_store(world, player_guid, item);
    crate::persist::submit(u64::from(owner), async move {
        if let Err(err) = entities::insert_new_item(&pool, owner, &item).await {
            tracing::error!(owner, ?err, "could not store mail body item");
        }
    });
    if let Err(err) = mail::flag_copied(&world.sim.pool, mail_id).await {
        tracing::error!(?err, "could not flag mail copied");
    }
    mail_made_permanent(world, player_guid, mail_id, result::OK, 0);
}

/// Sends a `MadePermanent` mail result (`CMSG_MAIL_CREATE_TEXT_ITEM`). `equip_error` rides only
/// when `error` is [`result::ERR_EQUIP_ERROR`] — see [`wire::server::mail::send_mail_result`].
pub(crate) fn mail_made_permanent(
    world: &MapState,
    player: ObjectGuid,
    mail_id: u32,
    error: u32,
    equip_error: u32,
) {
    let (opcode, body) = wire::server::mail::send_mail_result(
        mail_id,
        action::MADE_PERMANENT,
        error,
        equip_error,
        0,
        0,
    );
    world.send_raw(player, opcode, body);
}

/// `CMSG_MAIL_DELETE`: removes a mail (refused for COD mail, which must be returned). upstream:
/// `HandleMailDelete`.
pub(crate) async fn mail_delete(world: &mut MapState, player_guid: ObjectGuid, mail_id: u32) {
    let error = match mail::load_one(&world.sim.pool, mail_id, player_guid.counter()).await {
        Ok(Some(row)) if row.cod == 0 => {
            if let Err(err) = mail::delete(&world.sim.pool, mail_id).await {
                tracing::error!(?err, "could not delete mail");
                result::ERR_INTERNAL_ERROR
            } else {
                result::OK
            }
        }
        Ok(_) => result::ERR_INTERNAL_ERROR,
        Err(err) => {
            tracing::error!(?err, "could not load mail");
            return;
        }
    };
    let (opcode, body) =
        wire::server::mail::send_mail_result(mail_id, action::DELETED, error, 0, 0, 0);
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_MAIL_RETURN_TO_SENDER`: deletes the mail and posts its money/item back to its sender.
/// upstream: `HandleMailReturnToSender`.
pub(crate) async fn mail_return(world: &mut MapState, player_guid: ObjectGuid, mail_id: u32) {
    let now = now_unix();
    let row = match mail::load_one(&world.sim.pool, mail_id, player_guid.counter()).await {
        Ok(Some(row)) if row.is_delivered(now) => row,
        Ok(_) => return mail_returned(world, player_guid, mail_id, result::ERR_INTERNAL_ERROR),
        Err(err) => return tracing::error!(?err, "could not load mail"),
    };
    if let Err(err) = mail::delete(&world.sim.pool, mail_id).await {
        tracing::error!(?err, "could not delete mail on return");
        return mail_returned(world, player_guid, mail_id, result::ERR_INTERNAL_ERROR);
    }
    // Bounce back to a real player sender; otherwise the mail (and its attachments) just drops.
    if row.message_type == mail::message_type::NORMAL && row.sender != 0 {
        if let Some(item_guid) = row.item_guid
            && let Err(err) =
                entities::detach_item_to_mail(&world.sim.pool, item_guid, row.sender).await
        {
            tracing::error!(?err, "could not reassign returned item");
        }
        let returner_account = match world.sim.map.get(player_guid) {
            Some(Entity::Player(player)) => player.account_id,
            _ => 0,
        };
        let sender_account =
            match entities::deleted_characters::owning_account(&world.sim.pool, row.sender).await {
                Ok(account) => account,
                Err(err) => {
                    tracing::error!(?err, "could not resolve the returned mail's sender account");
                    None
                }
            };
        let deliver_time = now
            + returned_mail_delay(
                row.item_guid.is_some(),
                returner_account,
                sender_account,
                world.sim.config.server.mail_delivery_delay,
            );
        let bounce = mail::OutgoingMail {
            message_type: mail::message_type::NORMAL,
            stationery: mail::STATIONERY_DEFAULT,
            sender: player_guid.counter(),
            receiver: row.sender,
            subject: row.subject.clone(),
            body: row.body.clone(),
            money: row.money,
            cod: 0,
            item_guid: row.item_guid,
            item_entry: (row.item_entry != 0).then_some(row.item_entry),
            has_items: row.item_guid.is_some(),
            checked: mail::check_mask::RETURNED,
            deliver_time,
            expire_time: deliver_time + mail::EXPIRE_NORMAL_SECS,
            mail_template_id: 0,
        };
        match mail::insert(&world.sim.pool, db::mail_ids::allocate(), &bounce).await {
            Ok(()) => world
                .sim
                .script_services
                .world
                .mail_delivered(ObjectGuid::from_high_counter(HighGuid::Player, row.sender)),
            Err(err) => tracing::error!(?err, "could not return mail"),
        }
    }
    mail_returned(world, player_guid, mail_id, result::OK);
}

/// The delivery delay on a mail bounced back to its sender: `MailDeliveryDelay` only when it
/// carries an item AND crosses accounts, so returning an item between two characters of one account
/// is instant. An unresolvable sender account counts as a different one.
///
/// Upstream reads the receiver's account only when the receiver is OFFLINE and compares against
/// `0` otherwise, so a return to an online sender is always delayed; this compares the real
/// accounts in both cases — see `UPSTREAM_BUGS.md` (A returned item to an online sender is always
/// delayed).
///
/// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendReturnToSender` (:240-261,
/// `needItemDelay = sender_acc != rc_account`)
fn returned_mail_delay(
    has_item: bool,
    returner_account: u32,
    sender_account: Option<u32>,
    mail_delivery_delay: u32,
) -> i64 {
    let need_item_delay = has_item && sender_account != Some(returner_account);
    if need_item_delay {
        i64::from(mail_delivery_delay)
    } else {
        0
    }
}

/// Sends a `ReturnedToSender` mail result.
pub(crate) fn mail_returned(world: &MapState, player: ObjectGuid, mail_id: u32, error: u32) {
    let (opcode, body) =
        wire::server::mail::send_mail_result(mail_id, action::RETURNED_TO_SENDER, error, 0, 0, 0);
    world.send_raw(player, opcode, body);
}

/// What a `.send mail|money|items` leaf puts in the letter, once its arguments have been read.
/// upstream: the `MailDraft` the three `HandleSend*Helper` functions fill.
#[derive(Debug, Clone, Copy)]
struct GmMailPayload {
    /// Copper on the letter (`.send money`).
    money: u32,
    /// `(item_template entry, stack)` to mint and attach (`.send items`).
    item: Option<(u32, u32)>,
}

/// `LANG_MAIL_SENT` — the confirmation every mailing `.send` leaf ends with.
fn mail_sent_line(receiver: &str) -> String {
    format!("Mail sent to {receiver}")
}

/// Why `.send items` cannot mail this stack, or `None` when it may.
///
/// The template and its stack ceiling are read on the map thread because that is where the
/// in-memory template cache lives — before any mail is built, exactly as upstream does.
///
/// Upstream splits an over-stack count across several attachments and *then* refuses when they
/// exceed `MAX_MAIL_ITEMS`; on classic that limit is **1**, so the split can never help and the
/// refusal is the only reachable outcome. Refusing directly says the same thing without building
/// mail that cannot be sent.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleSendItemsHelper` (:6337) —
/// `ObjectMgr::GetItemPrototype` (`LANG_COMMAND_ITEMIDINVALID`), the `MaxCount` bound
/// (`LANG_COMMAND_INVALID_ITEM_COUNT`) and the `GetMaxStackSize()` split
/// (`LANG_COMMAND_MAIL_ITEMS_LIMIT`)
fn gm_send_item_refusal(world: &MapState, entry: u32, count: u32) -> Option<String> {
    let limits = world
        .sim
        .loot_state
        .store
        .item_template(entry)
        .map(|template| (template.max_count, template.max_stack));
    let Some((max_count, max_stack)) = limits else {
        return Some(format!("Item id {entry} is invalid."));
    };
    ((max_count > 0 && count > max_count) || count > max_stack)
        .then(|| format!("Item count {count} for item {entry} is invalid (max stack {max_stack})."))
}

/// Mints the identity of a `.send items` attachment: `(entry, stack, item guid, random property)`.
/// The guid comes from the shared allocator and the "of the …" suffix is rolled here because the
/// roll table is map-resident; the database row is written off the map thread.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::CreateItem` → `Item::Create`'s
/// `SetItemRandomProperties(Item::GenerateItemRandomPropertyId(itemid))`
fn mint_gm_attachment(world: &MapState, entry: u32, count: u32) -> (u32, u32, u32, u32) {
    let group = world
        .sim
        .loot_state
        .store
        .item_template(entry)
        .map_or(0, |template| template.random_property_group);
    let random_prop = if group == 0 {
        0
    } else {
        world.sim.loot_state.store.roll_random_property(group)
    };
    (entry, count, db::item_ids::allocate(), random_prop)
}

/// `.send <mail|money|items|message>` — the GM out-of-band delivery family.
///
/// The three mailing leaves share one path because upstream's do: each fills a `MailDraft` and
/// hands it to the same `draft.SendMailTo(MailReceiver(receiver, receiver_guid), sender)`, with
/// `MailSender(MAIL_NORMAL, <the GM's low guid>, MAIL_STATIONERY_GM)`. None of them charges the
/// sender, checks faction, or caps the recipient's mailbox — those are `HandleSendMail`'s
/// player-facing rules, and a GM letter is exempt from all of them.
///
/// `.send message` is not mail at all: it pops an area-trigger message on a live session.
///
/// upstream: classic/src/game/Chat/Level1.cpp `HandleSendMailCommand` (:1412) +
/// classic/src/game/Chat/Level3.cpp `HandleSendItemsCommand` (:6416) / `HandleSendMoneyCommand`
/// (:6496) / `HandleSendMessageCommand` (:6552)
pub(crate) fn gm_send(
    world: &mut MapState,
    player_guid: ObjectGuid,
    send: crate::commands::SendCommand,
) {
    use crate::commands::SendCommand;

    let (receiver_name, subject, body, payload) = match send {
        SendCommand::Message { player, text } => {
            return gm_send_message(world, player_guid, &player, &text);
        }
        mass @ (SendCommand::MassMail { .. }
        | SendCommand::MassMoney { .. }
        | SendCommand::MassItems { .. }) => {
            return gm_send_mass(world, player_guid, mass);
        }
        SendCommand::Mail {
            player,
            subject,
            body,
        } => (
            player,
            subject,
            body,
            GmMailPayload {
                money: 0,
                item: None,
            },
        ),
        SendCommand::Money {
            player,
            subject,
            body,
            money,
        } => (player, subject, body, GmMailPayload { money, item: None }),
        SendCommand::Items {
            player,
            subject,
            body,
            entry,
            count,
        } => {
            if let Some(refusal) = gm_send_item_refusal(world, entry, count) {
                return gm_state::gm_reply(world, player_guid, refusal);
            }
            (
                player,
                subject,
                body,
                GmMailPayload {
                    money: 0,
                    item: Some((entry, count)),
                },
            )
        }
    };
    let minted = payload
        .item
        .map(|(entry, count)| mint_gm_attachment(world, entry, count));
    let letter = GmLetter {
        sender: player_guid.counter(),
        receiver_name,
        subject,
        body,
        money: payload.money,
        minted,
        delivery_delay: i64::from(world.sim.config.server.mail_delivery_delay),
    };
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    let world_handle = world.sim.script_services.world.clone();
    tokio::spawn(async move {
        let Some(line) = post_gm_letter(&pool, &world_handle, letter).await else {
            return;
        };
        let _ = tx.send(super::MapCommand::GmReply {
            player: player_guid,
            lines: vec![line],
        });
    });
}

/// `.send mass <mail|money|items>` — the same three letters as their single-target siblings, posted
/// to every character a race mask (and, for a game event, a rewarded quest) names.
///
/// Everything that needs the map is done here and nothing else: the attachment's template is
/// validated and its "of the …" suffix rolled against the map-resident item cache, exactly as
/// upstream's `HandleSendItemsHelper` builds its `Item` before handing the draft over. The receiver
/// set and the paced send belong to the world registry, because they span every map — the prototype
/// goes there and this handler is done.
///
/// The confirmation is printed immediately, before a single copy exists. That is upstream's
/// ordering too: `AddMassMailTask` only *fires* the receiver query, and `PSendSysMessage
/// (LANG_MAIL_SENT, name)` runs on the next line regardless of what the query eventually finds.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleSendMassMailCommand` (:6305) /
/// `HandleSendMassItemsCommand` (:6440) / `HandleSendMassMoneyCommand` (:6521)
fn gm_send_mass(world: &mut MapState, player_guid: ObjectGuid, send: crate::commands::SendCommand) {
    use crate::commands::SendCommand;
    use crate::mass_mail::{MassMailProto, ReceiverFilter};

    let (race_mask, mask_name, subject, body, money, item) = match send {
        SendCommand::MassMail {
            race_mask,
            mask_name,
            subject,
            body,
        } => (race_mask, mask_name, subject, body, 0, None),
        SendCommand::MassMoney {
            race_mask,
            mask_name,
            subject,
            body,
            money,
        } => (race_mask, mask_name, subject, body, money, None),
        SendCommand::MassItems {
            race_mask,
            mask_name,
            subject,
            body,
            entry,
            count,
        } => {
            if let Some(refusal) = gm_send_item_refusal(world, entry, count) {
                return gm_state::gm_reply(world, player_guid, refusal);
            }
            // One roll for the prototype, inherited by every copy: upstream clones each recipient's
            // item with `Item::CloneItem`, which reuses the prototype's random property id. The guid
            // this mints is deliberately dropped — upstream keeps the prototype `Item` and hands it
            // to the LAST receiver, but here every copy (that one included) gets a fresh guid at
            // drain time, so the prototype has no instance of its own to name.
            let (entry, count, _proto_guid, random_prop) = mint_gm_attachment(world, entry, count);
            (
                race_mask,
                mask_name,
                subject,
                body,
                0,
                Some(mail::TemplateItem {
                    entry,
                    count,
                    random_prop,
                }),
            )
        }
        // The single-target leaves never reach here; `gm_send` routes them itself.
        SendCommand::Mail { .. }
        | SendCommand::Money { .. }
        | SendCommand::Items { .. }
        | SendCommand::Message { .. } => return,
    };
    let proto = MassMailProto {
        // upstream: `MailSender(MAIL_NORMAL, <the GM's low guid>, MAIL_STATIONERY_GM)` — from the
        // console the sender id is 0, a low guid no character carries, which is upstream's
        // "nonexistent sender" note.
        message_type: mail::message_type::NORMAL,
        stationery: mail::STATIONERY_GM,
        sender: player_guid.counter(),
        mail_template_id: 0,
        subject,
        body,
        money,
        item,
    };
    world
        .sim
        .script_services
        .world
        .add_mass_mail(proto, ReceiverFilter::RaceMask(race_mask));
    // upstream: LANG_MAIL_SENT, with the mask literal in place of a character name.
    gm_state::gm_reply(world, player_guid, mail_sent_line(&mask_name));
}

/// A GM letter with its arguments already validated on the map thread — everything the off-thread
/// half needs, and nothing borrowed from the map.
struct GmLetter {
    /// The issuing GM's low guid, which the letter is from.
    sender: u32,
    /// The recipient's character name, still to be resolved to a guid.
    receiver_name: String,
    /// The mail subject.
    subject: String,
    /// The mail body.
    body: String,
    /// Copper to attach (`.send money`).
    money: u32,
    /// `(entry, stack, item guid, random property)` for `.send items`, from [`mint_gm_attachment`].
    minted: Option<(u32, u32, u32, u32)>,
    /// `MailDeliveryDelay` in seconds.
    delivery_delay: i64,
}

/// Resolves the recipient, writes the attachment and the mail row, and returns the line to send
/// back to the GM — `None` when a database error already went to the log and there is nothing
/// truthful to report.
///
/// upstream: `MailDraft::SendMailTo(MailReceiver(receiver, receiver_guid), MailSender(MAIL_NORMAL,
/// <gm low guid>, MAIL_STATIONERY_GM))`, the tail every `.send` mailing leaf shares.
async fn post_gm_letter(
    pool: &db::PgPool,
    world: &crate::world::WorldHandle,
    letter: GmLetter,
) -> Option<String> {
    let receiver = match entities::find_character_by_name(pool, &letter.receiver_name).await {
        // upstream: `ExtractPlayerTarget` fails with LANG_PLAYER_NOT_FOUND for a name no character
        // carries, and the handler never builds the draft.
        Ok(None) => return Some(gm_state::PLAYER_NOT_FOUND.to_owned()),
        Err(err) => {
            tracing::error!(?err, "could not resolve a .send recipient");
            return None;
        }
        Ok(Some((receiver, ..))) => receiver,
    };
    if let Some((entry, count, item_guid, random_prop)) = letter.minted
        && let Err(err) =
            entities::insert_mail_item(pool, receiver, item_guid, entry, count, random_prop).await
    {
        tracing::error!(entry, ?err, "could not mint a .send items attachment");
        return None;
    }
    let deliver_time = now_unix() + letter.delivery_delay;
    let outgoing = mail::OutgoingMail {
        message_type: mail::message_type::NORMAL,
        stationery: mail::STATIONERY_GM,
        sender: letter.sender,
        receiver,
        subject: letter.subject,
        money: letter.money,
        // A GM letter is never cash-on-delivery.
        cod: 0,
        item_guid: letter.minted.map(|(_, _, guid, _)| guid),
        item_entry: letter.minted.map(|(entry, ..)| entry),
        // upstream: `Mail::prepareItems` sets `has_items = !m_items.empty()`. A GM letter's
        // attachment is minted inline just above, and `mail_template_id` is 0, so it can never owe
        // load-time template generation either way.
        has_items: letter.minted.is_some(),
        checked: if letter.body.is_empty() {
            mail::check_mask::COPIED
        } else {
            mail::check_mask::HAS_BODY
        },
        body: letter.body,
        deliver_time,
        expire_time: deliver_time + mail::EXPIRE_NORMAL_SECS,
        mail_template_id: 0,
    };
    if let Err(err) = mail::insert(pool, db::mail_ids::allocate(), &outgoing).await {
        tracing::error!(?err, "could not store a GM-sent mail");
        return None;
    }
    // Light the receiver's mail icon if they are online anywhere.
    world.mail_delivered(ObjectGuid::from_high_counter(HighGuid::Player, receiver));
    // upstream: LANG_MAIL_SENT.
    Some(mail_sent_line(&letter.receiver_name))
}

/// `.send message <player> <text>` — the area-trigger pop-up plus its red banner, then the GM's
/// own confirmation. The target must be on this map: upstream reaches any online session through
/// `ObjectAccessor`, and reaching another map's session would mean routing the two packets through
/// the world registry, which is what `.notify`/`.announce` already exist for.
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleSendMessageCommand` (:6552)
fn gm_send_message(world: &mut MapState, player_guid: ObjectGuid, name: &str, text: &str) {
    let Some(target) = gm_state::gm_named_player_target(world, player_guid, Some(name)) else {
        return gm_state::gm_reply(world, player_guid, gm_state::PLAYER_NOT_FOUND);
    };
    // The order is upstream's: the message first, the banner second, so the banner is the line
    // that stays on screen.
    let (opcode, body) = wire::server::notices::area_trigger_message(text);
    world.send_raw(target, opcode, body);
    let (opcode, body) =
        wire::server::notices::area_trigger_message("|cffff0000[Message from administrator]:|r");
    world.send_raw(target, opcode, body);
    let target_name = world.sim.unit_name(target.raw());
    // upstream: LANG_SENDMESSAGE.
    gm_state::gm_reply(
        world,
        player_guid,
        format!("Message sent to {target_name}: {text}"),
    );
}

#[cfg(test)]
mod tests {
    use super::{attachment_refusal, mail_sent_line, result};
    use crate::entities::OwnedItem;

    /// Returning an item mail is held for `MailDeliveryDelay` only across accounts: between two
    /// characters of one account it comes back at once, and a letter with no item never waits.
    ///
    /// upstream: classic/src/game/Mails/Mail.cpp `MailDraft::SendReturnToSender`
    /// (`needItemDelay = sender_acc != rc_account`)
    #[test]
    fn a_returned_item_waits_only_when_it_crosses_accounts() {
        const DELAY: u32 = 3_600;
        assert_eq!(
            super::returned_mail_delay(true, 7, Some(7), DELAY),
            0,
            "same account: delivered back at once"
        );
        assert_eq!(super::returned_mail_delay(true, 7, Some(8), DELAY), 3_600);
        assert_eq!(super::returned_mail_delay(false, 7, Some(8), DELAY), 0);
        assert_eq!(
            super::returned_mail_delay(true, 7, None, DELAY),
            3_600,
            "an unknown sender account is not the returner's"
        );
    }

    /// A mailed stack that fits onto a partial stack the taker already carries is taken with no
    /// free slot at all: `CanStoreItem` tops partial stacks up, and only the remainder needs room.
    ///
    /// upstream: classic/src/game/Mails/MailHandler.cpp `HandleMailTakeItem`
    /// (`CanStoreItem(NULL_BAG, NULL_SLOT, dest, it, ...)` → `MoveItemToInventory`)
    #[tokio::test]
    async fn a_mailed_stack_merges_onto_a_partial_stack_in_full_bags() {
        /// Copper Ore, stack 20.
        const COPPER_ORE: u32 = 2770;
        let mut store = crate::loot::LootStore::with_stackable_items([(COPPER_ORE, 20)]);
        let info = store.item_info(COPPER_ORE).expect("seeded");
        let mut template = crate::entities::ItemTemplate::test_zeroed();
        template.max_stack = 20;
        store.push_item(COPPER_ORE, info, template);
        let mut fixture = crate::world::harness::TestMap::new();
        fixture.map().sim.loot_state = crate::world::LootState::new(std::sync::Arc::new(store));
        let mut ore_stack = None;
        let player = fixture.spawn_player(|player| {
            for slot in crate::inventory::BACKPACK_START..crate::inventory::BACKPACK_END {
                let mut junk = OwnedItem::test_dummy(1000 + u32::from(slot));
                junk.bag = crate::inventory::BUILTIN_BAG;
                junk.slot = slot;
                junk.entry = 1000 + u32::from(slot);
                if slot == crate::inventory::BACKPACK_START {
                    junk.entry = COPPER_ORE;
                    junk.count = 10;
                    ore_stack = Some(junk.guid);
                }
                player.items.push(junk);
            }
        });
        let ore_stack = ore_stack.expect("the ore stack was placed");

        assert_eq!(
            super::mail_take_placement(fixture.map(), player, COPPER_ORE, 5),
            Ok(super::MailPlacement {
                merges: vec![(ore_stack, crate::inventory::BUILTIN_BAG, 5, 15)],
                free: None,
            }),
            "five ore top the ten up to fifteen; no free slot is needed"
        );
        assert_eq!(
            super::mail_take_placement(fixture.map(), player, COPPER_ORE, 11),
            Err(crate::inventory::fail::INVENTORY_FULL),
            "eleven do not fit whole, and nothing is placed"
        );
    }

    /// The `SMSG_SEND_MAIL_RESULT` error words `player` was sent.
    fn send_results(
        fixture: &mut crate::world::harness::TestMap,
        player: shared::ObjectGuid,
    ) -> Vec<u32> {
        fixture
            .drain_packets(player)
            .into_iter()
            .filter_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_SEND_MAIL_RESULT =>
                {
                    body.get(8..12)
                        .and_then(|word| word.try_into().ok())
                        .map(u32::from_le_bytes)
                }
                _ => None,
            })
            .collect()
    }

    /// A bag in a bag slot can never be mailed, empty or not: the reference names the exploit
    /// (attach the empty equipped bag, then fill it before sending).
    ///
    /// upstream: classic/src/game/Mails/MailHandler.cpp `HandleSendMail` — "prevent sending bag
    /// with items (cheat: can be placed in bag after adding equipped empty bag to mail)" —
    /// `if (!item->CanBeTraded())` → `MAIL_ERR_MAIL_ATTACHMENT_INVALID`; Item.cpp
    /// `Item::CanBeTraded` (`IsBag() && (IsBagPos(GetPos()) || !IsEmpty())`).
    #[tokio::test]
    async fn an_equipped_bag_cannot_be_mailed() {
        let mut fixture = crate::world::harness::TestMap::new();
        let mut bag = OwnedItem::test_dummy(4245);
        bag.bag = crate::inventory::BUILTIN_BAG;
        bag.slot = crate::inventory::FIRST_BAG_SLOT;
        bag.container_slots = 6;
        let bag_guid = bag.guid;
        let player = fixture.spawn_player(|player| {
            player.money = 10_000;
            player.items.push(bag);
        });
        let mailbox = fixture.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::MAILBOX;
            object.position.x = 1.0;
        });
        let _ = fixture.drain_packets(player);

        super::send_mail(
            fixture.map(),
            player,
            mailbox,
            "Bob",
            String::new(),
            String::new(),
            bag_guid,
            0,
            0,
        )
        .await;

        assert_eq!(
            send_results(&mut fixture, player),
            vec![result::ERR_MAIL_ATTACHMENT_INVALID]
        );
    }

    /// The confirmation line names the recipient the GM typed, not a guid.
    /// upstream: `PSendSysMessage(LANG_MAIL_SENT, nameLink.c_str())`
    #[test]
    fn a_gm_mail_confirmation_names_the_recipient() {
        assert_eq!(mail_sent_line("Thrall"), "Mail sent to Thrall");
    }

    /// A conjured item (`ITEM_FLAG_CONJURED`, 0x2 — a mage's food/water) can never be mailed;
    /// neither can a time-limited one (`ITEM_FIELD_DURATION`).
    /// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleSendMail`
    #[test]
    fn a_conjured_or_time_limited_attachment_is_refused() {
        let mut conjured = OwnedItem::test_dummy(1);
        conjured.flags = 0x2;
        assert_eq!(
            attachment_refusal(&conjured, 0, 0),
            Some(result::ERR_MAIL_ATTACHMENT_INVALID)
        );

        let mut expiring = OwnedItem::test_dummy(2);
        expiring.duration = 7200;
        assert_eq!(
            attachment_refusal(&expiring, 0, 0),
            Some(result::ERR_MAIL_ATTACHMENT_INVALID)
        );
    }

    /// A gift-wrapped item (`ITEM_DYNFLAG_WRAPPED`, 0x8) may be mailed — but not cash-on-delivery,
    /// which gets its own `MAIL_ERR_CANT_SEND_WRAPPED_COD` (16).
    /// upstream: classic/src/game/Mails/MailHandler.cpp `WorldSession::HandleSendMail`
    #[test]
    fn a_wrapped_attachment_only_blocks_a_cod_mail() {
        let mut wrapped = OwnedItem::test_dummy(3);
        wrapped.dyn_flags = 0x8;
        assert_eq!(
            attachment_refusal(&wrapped, 0, 0),
            None,
            "plain mail is fine"
        );
        assert_eq!(
            attachment_refusal(&wrapped, 0, 500),
            Some(result::ERR_CANT_SEND_WRAPPED_COD)
        );
    }

    /// The pre-existing soulbound / bind-on-pickup / quest-item refusals are unchanged.
    /// upstream: classic/src/game/Entities/Item.cpp `Item::CanBeTraded`
    #[test]
    fn the_soulbound_and_bind_on_pickup_refusals_still_stand() {
        let mut bound = OwnedItem::test_dummy(4);
        bound.dyn_flags = 0x1;
        assert_eq!(
            attachment_refusal(&bound, 0, 0),
            Some(result::ERR_MAIL_ATTACHMENT_INVALID)
        );
        let plain = OwnedItem::test_dummy(5);
        assert_eq!(
            attachment_refusal(&plain, 1, 0),
            Some(result::ERR_MAIL_ATTACHMENT_INVALID),
            "bind-on-pickup"
        );
        assert_eq!(
            attachment_refusal(&plain, 4, 0),
            Some(result::ERR_MAIL_ATTACHMENT_INVALID),
            "quest item"
        );
        assert_eq!(attachment_refusal(&plain, 2, 0), None, "bind on equip");
    }
}
