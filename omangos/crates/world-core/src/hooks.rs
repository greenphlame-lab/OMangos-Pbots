//! The reason and gate enums the plugin hooks carry.
//!
//! These live **outside** the `plugins` feature even though the plugin layer is their only consumer
//! today, because the core call sites name them unconditionally: `grant_xp` takes an [`XpSource`] and
//! `can_return_to_life` takes a [`ResurrectMethod`] whether or not a plugin is compiled in. Gating
//! them would mean gating every signature that mentions one, and `cargo clippy -p world-core
//! --no-default-features` is a canonical check precisely because that kind of drift goes unnoticed.
//!
//! [`crate::plugins`] re-exports each of these under the name the WIT contract uses, so the host maps
//! one type per WIT enum rather than translating between two parallel definitions.
//!
//! Adding a variant is a **breaking change for a guest** that matches exhaustively, so each variant
//! here corresponds to a real, distinct call site in the core — never to a case that merely seems
//! plausible.

/// Where an experience award came from, for `on-give-xp`.
///
/// There is deliberately no `pet` case: a hunter pet's share derives from the (already modified) kill
/// award inside the same grant, so it raises no separate event.
///
/// upstream Eluna: `PLAYER_EVENT_ON_GIVE_XP` (its amount-returning form).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XpSource {
    /// A creature or player kill — the killer's award, or one group member's split.
    Kill,
    /// A quest turn-in.
    Quest,
    /// Discovering a new area.
    Exploration,
}

/// Which reward paid the copper, for `on-modify-money`.
///
/// Only *rewards* have a variant. The money funnel also carries charges (a vendor purchase, a
/// repair, a quest's required money) and transfers of money the player already had (a completed
/// trade, taking coin out of a mail); those are deliberately unrepresentable here, so a site cannot
/// route one into a hook that would then scale it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneySource {
    /// A corpse's, container's, or pickpocketed purse — this player's share of it.
    LootCoin,
    /// A quest's money reward, including the max-level experience-to-money conversion.
    QuestReward,
}

/// Which skill-up rolled, for `on-modify-skill-gain`. The hook carries the *points* a successful roll
/// is worth, so a plugin can scale or swallow the gain but cannot change the chance of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSource {
    /// A crafted recipe or an applied enchant. upstream: `Player::UpdateCraftSkill`.
    Crafting,
    /// A gathered node — mining, herbalism, skinning, lockpicking.
    /// upstream: `Player::UpdateGatherSkill`.
    Gathering,
    /// A weapon swing landed. upstream: `Player::UpdateCombatSkills` (attacking).
    Weapon,
    /// A blow taken. upstream: `Player::UpdateCombatSkills` (defence).
    Defense,
}

/// Which path earned the standing, for `on-modify-reputation`.
///
/// [`Self::Absolute`] has **no** WIT counterpart and never reaches a guest: driving a standing to an
/// exact total (a GM's `.modify rep`, a plugin's own `set-reputations`, the bot factory) is not a
/// gain, and a plugin's multiplier applied to one would overshoot a value the operator asked for
/// exactly. The host skips the hook for it rather than trusting every plugin to recognise it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReputationSource {
    /// An on-kill reward. upstream: `Player::RewardReputation(Unit*)`.
    Kill,
    /// A quest turn-in reward. upstream: `Player::RewardReputation(Quest const*)`.
    Quest,
    /// `SPELL_EFFECT_REPUTATION`.
    Spell,
    /// A battleground objective or victory tick.
    Battleground,
    /// A world or outdoor-PvP script reward (the Silithyst turn-in).
    Script,
    /// Driving the standing to an exact total. Never reaches a plugin — see the type docs.
    Absolute,
}

/// Which path earned the contribution points, for `on-modify-honor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HonorSource {
    /// An honourable kill, including the racial-leader bonus.
    PvpKill,
    /// A dishonourable kill — a negative award.
    DishonorableKill,
    /// A battleground or outdoor-PvP objective. Upstream does not apply `Rate.Honor` to these, so the
    /// amount arrives unscaled by config.
    Objective,
}

/// What killed a player, for `on-death`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeathCause {
    /// A creature landed the killing blow.
    Creature,
    /// Another player landed the killing blow.
    Player,
    /// Environmental damage — a fall, lava, slime, drowning.
    Environment,
    /// No attributable killer: a script, a GM `.die`, an instakill with no source.
    Unknown,
}

/// Which point of a trade is being gated, for `on-can-trade`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TradeStage {
    /// Opening the trade window.
    Initiate,
    /// The Accept click that would complete the trade.
    Accept,
}

/// Which auction-house interaction is being gated, for `on-can-auction`.
///
/// Every action is gated separately rather than only the window-open, because a modified client can
/// send a sell or a bid without ever asking for the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuctionAction {
    /// Opening the auction window (`MSG_AUCTION_HELLO`).
    Open,
    /// Listing an item for sale.
    Sell,
    /// Placing a bid or buying out.
    Bid,
    /// Cancelling one's own auction.
    Cancel,
    /// Searching the listings.
    Browse,
    /// Listing one's own auctions.
    ListOwner,
    /// Listing the auctions one has bid on.
    ListBidder,
}

/// How a player would return to life, for `on-can-resurrect`.
///
/// Releasing the spirit to a graveyard is deliberately absent: it is not a resurrect, and a player
/// whose resurrection is refused still becomes a ghost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResurrectMethod {
    /// Running back to one's corpse and reclaiming it.
    ReclaimCorpse,
    /// A graveyard spirit healer.
    SpiritHealer,
    /// Accepting another player's resurrection offer.
    AcceptedOffer,
    /// A soulstone or a shaman's reincarnation.
    SelfRes,
    /// A battleground spirit guide's periodic mass resurrect.
    Battleground,
    /// Walking into a dungeon while dead, which revives at the entrance.
    DungeonEntrance,
    /// A GM's `.revive`.
    GmRevive,
}

/// Which chat channel an addon frame rides on.
///
/// 1.12's client-side `SendAddonMessage` has no WHISPER channel, so a client addressing the server
/// whispers a sentinel character name instead; in the other direction a **party**-typed `LANG_ADDON`
/// line is what the client reliably surfaces as `CHAT_MSG_ADDON`, which is why every addon protocol
/// in this tree uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddonChatChannel {
    /// `CHAT_MSG_WHISPER`.
    Whisper,
    /// `CHAT_MSG_PARTY` — the reliable inbound route for `CHAT_MSG_ADDON`.
    Party,
    /// `CHAT_MSG_RAID`.
    Raid,
    /// `CHAT_MSG_GUILD`.
    Guild,
}
