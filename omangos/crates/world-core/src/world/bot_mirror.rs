//! Per-map bot-mirror bookkeeping, extracted from [`MapState`](super::MapState).
//!
//! The per-entity bookkeeping the map keeps *for* server-side bots (who have no client to track it
//! themselves) plus the cross-map group-leader mirror the bot host pushes down — greet dedup,
//! released-graveyard cache, joined chat-channel zone, current area-trigger volume, and the online
//! followable-players-anywhere table — grouped into one owned sub-struct. Pure data grouping; the
//! bot-liaison handlers stay on `MapState`.

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;

#[cfg(feature = "playerbots")]
use super::BotMasterInfoRow;
use super::ITEM_DYNFLAG_BINDED;
use crate::entities::OwnedItem;
#[cfg(feature = "bot-debug")]
use tokio::sync::mpsc;

/// A map's per-entity bot bookkeeping + the cross-map human mirror.
#[derive(Default)]
pub(crate) struct BotMirror {
    /// Which humans each bot has already greeted while they stayed nearby — so a bot says
    /// "Hello there!" ONCE per human arrival instead of re-greeting the same lingering player
    /// every 20s (the "standing bot spams Hello there" bug). Pruned to currently-near humans, so
    /// a human who leaves and returns is greeted again.
    pub(crate) greeted: HashMap<ObjectGuid, HashSet<ObjectGuid>>,
    /// Which players have already been pushed an unsolicited guild invite or charter-signature
    /// offer, by which guild or charter, when, and how many times they have said no. Without it
    /// every guilded officer bot within 100 yd re-invites the same unguilded player on its own 10s
    /// timer and a Decline changes nothing — the guild registry's pending-invite gate only holds
    /// while the dialog is open, so the tick after the player clicks Decline the invite comes
    /// straight back (the "bots spam guild invites and ignore a decline" bug). Two tiers: the guild
    /// or charter that was refused goes quiet for a long window, and EVERY bot goes quiet for a
    /// shorter, escalating one, so a crowd of recruiters from different guilds cannot take turns.
    /// Keyed by the player being asked, so all bots consult one record. Per-map and volatile like
    /// the greet dedup above — solicitor and target are always within sight range, hence always on
    /// this map instance — and swept rather than timed, so it stays bounded. Tuned by
    /// [`BotSocial`](crate::config::BotSocial).
    pub(crate) solicits: super::bot_solicit::BotSolicitMemory,
    /// The graveyard each ghost was released to (resolved once in `repop`; re-set on every
    /// death). Lets a playerbot weigh corpse-run vs. graveyard res without re-querying the DB each
    /// tick. upstream: `BestGraveyardValue`. Read only while a bot is a ghost.
    pub(crate) graveyards: HashMap<ObjectGuid, (f32, f32, f32)>,
    /// The zone whose `General`/`Trade` chat channels each server-side bot is currently joined to, so
    /// a roaming bot leaves the old zone's channels before joining the new one's (real clients manage
    /// this themselves; bots have no client to do it). Keyed by the bot's guid.
    pub(crate) channel_zone: HashMap<ObjectGuid, u32>,
    /// The DBC area-trigger volume each server-side bot is currently standing in, so a wandering bot
    /// fires a trigger only on the entering edge (not every tick it lingers inside). Real clients send
    /// `CMSG_AREATRIGGER` themselves; bots have no client, so the map detects the crossing. Keyed by
    /// the bot's guid. upstream: `LastMovement::lastAreaTrigger` / `WithinAreaTrigger`.
    pub(crate) area_trigger: HashMap<ObjectGuid, u32>,
    /// Last `"SMBRAIN"` addon status line pushed to each human session and when it was sent, so
    /// the `SilvermoonBrain` status panel updates immediately on change and heartbeats every 15 s.
    pub(crate) brain_push: HashMap<ObjectGuid, (String, tokio::time::Instant)>,
    /// Each human's Silvermoon policy (bag-window item rules and the Policies window), read from
    /// `vanilla.silvermoon_policy` the first time this map needs it and dropped when they leave.
    pub(crate) policies: HashMap<ObjectGuid, crate::silvermoon_policy::SilvermoonPolicy>,
    /// When each human's item rules were last applied (every 10 s).
    pub(crate) policy_rules_at: HashMap<ObjectGuid, tokio::time::Instant>,
    /// Live positions (and copies) of every player a bot may follow that is online ANYWHERE — each
    /// real (human) player and each bot that leads a group — keyed by low guid, refreshed once per
    /// ~second by the bot host (`refresh_cross_map_masters`). This is the only cross-map window a
    /// per-map task has into a group leader on another map: it lets a follower resolve a master who
    /// teleported off this map and travel to them (taxi / boat / instance portal). Tiny — bounded by
    /// humans online plus bot-led groups, not bot count — and consulted only when a bot's group leader
    /// is absent from this map's mirror. A row's `is_bot` tells a bot leader from a human.
    #[cfg(feature = "playerbots")]
    pub(crate) masters: HashMap<u32, BotMasterInfoRow>,
    /// The world actor's answer to the last [`Self::masters`] request, still on its way. Polled, never
    /// awaited: a map tick that blocks on the world actor deadlocks the moment the actor waits on
    /// that map (`area_lock::live_dungeon_copy`).
    #[cfg(feature = "playerbots")]
    pub(crate) masters_pending: Option<tokio::sync::oneshot::Receiver<Vec<BotMasterInfoRow>>>,
    /// Per-bot inventory change-counter: `(version, last-received-entry)`, keyed by the bot's guid.
    /// The map bumps `version` (and records the entry) whenever a server-side bot *receives* an item
    /// (see [`super::MapData::note_bot_item_received`]); the bot host reads it each tick and turns a
    /// change since the last read into a `BotEvent::ItemReceived`, driving the event-driven equip
    /// pass instead of the old 5 s bag-scan poll. Entries exist only for bots that have received
    /// something — bounded by bot count, never real players. See
    /// `docs/design/bot-event-driven-brain.md` §8 Round 1.
    pub(crate) inventory_versions: HashMap<ObjectGuid, (u64, u32)>,
    /// What the map has to tell each bot's brain — a door that refused it, a master it saw step
    /// through a portal — newest last, at most [`BOT_NOTICE_KEEP`] per bot. The brain reads the
    /// entries past the last sequence number it saw (a read-only, decide-safe poll, like
    /// `inventory_versions`) and decides whether to speak, so the verbosity policy stays in the AI.
    #[cfg(feature = "playerbots")]
    pub(crate) notices: HashMap<ObjectGuid, Vec<BotNotice>>,
}

/// How many [`BotNotice`]s the map keeps per bot; older ones fall off.
#[cfg(feature = "playerbots")]
pub(crate) const BOT_NOTICE_KEEP: usize = 8;

/// One thing the map tells a bot's brain. See [`BotMirror::notices`].
#[cfg(feature = "playerbots")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BotNotice {
    /// Strictly increasing per bot, and comparable across map tasks (wall-clock microseconds), so a
    /// brain carried to another map never mistakes that map's notices for ones it already read.
    pub(crate) seq: u64,
    /// A `BOT_NOTICE_*` code from [`crate::bot_host`].
    pub(crate) kind: u8,
    /// Who the bot would tell (its master).
    pub(crate) to: ObjectGuid,
    /// What it would say.
    pub(crate) text: String,
}

#[cfg(feature = "playerbots")]
impl BotMirror {
    /// Queue `text` for `bot`'s brain under `kind`, addressed to `to`.
    pub(crate) fn push_notice(&mut self, bot: ObjectGuid, kind: u8, to: ObjectGuid, text: String) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX)
            });
        let queue = self.notices.entry(bot).or_default();
        let seq = queue.last().map_or(now, |last| now.max(last.seq + 1));
        queue.push(BotNotice {
            seq,
            kind,
            to,
            text,
        });
        if queue.len() > BOT_NOTICE_KEEP {
            let excess = queue.len() - BOT_NOTICE_KEEP;
            queue.drain(..excess);
        }
    }
}

/// Assemble the town-economy policy facts for one bag stack from the owned instance (runtime class +
/// soulbound flag) and its cached `ItemInfo` (quality/bonding/sell-price). Shared by the auction and
/// vendor passes so both feed the classifier identical inputs.
pub(crate) fn bot_item_facts(
    item: &OwnedItem,
    info: Option<crate::loot::ItemInfo>,
) -> crate::bot_economy::ItemFacts {
    crate::bot_economy::ItemFacts {
        item_id: item.entry,
        item_class: item.item_class,
        quality: info.map_or(0, |i| i.quality),
        bonding: info.map_or(0, |i| i.bonding),
        sell_price: info.map_or(0, |i| i.sell_price),
        soulbound: item.dyn_flags & ITEM_DYNFLAG_BINDED != 0,
    }
}

/// One inspection-stream subscriber for a bot: the sections it wants and the bounded sender frames
/// are pushed to. Dropped (unsubscribed) when its receiver closes. See [`MapState::bot_subscribers`].
/// `bot-debug` builds only.
#[cfg(feature = "bot-debug")]
pub(crate) struct BotSubscriber {
    /// The brain sections this subscriber asked for (built fresh each frame).
    pub(crate) sections: crate::inspect::BotSections,
    /// The bounded sender; a closed sender means the receiver was dropped (unsubscribe).
    pub(crate) tx: mpsc::Sender<crate::inspect::BotBrainSnapshot>,
}
