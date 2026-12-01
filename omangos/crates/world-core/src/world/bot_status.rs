//! Deferred status for the three status-enum bot commands (gather / skin / fishing).
//!
//! `bot_gather_node` / `bot_skin_corpse` / `bot_update_fishing` return a `0`/`1`/`2` the behaviour
//! tree branches on (`0` → fail/blacklist the node, `1` → in progress, `2` → done). Their status is a
//! function of RNG-driven side effects (the gathering cast, the open-lock roll), so it cannot be
//! predicted read-only during the off-thread decide phase — a decide that returned the `u32` default
//! `0` made the tree read *fail* and blacklist a node the bot was actually working. Instead the true
//! status is captured here when the recorded intent is replayed on the live map, and fed to the *next*
//! decide through the bot's `NativeWorld` (a +1-tick deferral; a gather takes seconds, so one tick of
//! lag is invisible). Only these three commands need it — the other `u32` commands return item counts
//! the tree ignores.

use crate::bot_host::MapAccess;
use crate::world::bot_decide::{BotIntent, apply_bot_intent};

/// Which status-enum command a [`DeferredBotStatus`] carries. The discriminant is the index into the
/// bot's fixed 3-slot deferred-status store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotStatusKind {
    /// `bot_gather_node` — mining / herbalism.
    Gather = 0,
    /// `bot_skin_corpse` — skinning.
    Skin = 1,
    /// `bot_update_fishing` — fishing.
    Fishing = 2,
}

impl BotStatusKind {
    /// Number of status-enum commands — the size of a bot's deferred-status store.
    pub const COUNT: usize = 3;

    /// This kind's slot index in the bot's deferred-status store.
    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }
}

/// The captured `0`/`1`/`2` result of one status-enum command, for the bot's deferred store. `handle`
/// is the command's target (gathered node / skinned corpse guid; `0` for fishing) so a stale status
/// for a different node is not misread as the current one.
#[derive(Debug, Clone, Copy)]
pub struct DeferredBotStatus {
    /// Which status-enum command this is the result of.
    pub kind: BotStatusKind,
    /// The command's target (gathered node / skinned corpse guid; `0` for fishing).
    pub handle: u64,
    /// The captured `0` (fail) / `1` (in progress) / `2` (done) result.
    pub status: u32,
}

/// The apply-time answer to one recorded unit-targeted bot cast: whether `begin_cast` started it.
///
/// The decide phase records a cast and moves on as if it had started — it cannot run the cast's
/// `CheckCast` read-only. When the live cast is refused (out of power after all, a target that
/// died first, a talent-priced cost the snapshot could not see) the bot learns it here, one tick
/// later, so it can skip that spell briefly and let its lower-priority abilities run instead of
/// re-picking the refused one every tick. upstream: `PlayerbotAI::CastSpell` reading
/// `SpellCastResult spellSuccess = spell->SpellStart(&targets)` and returning `false` on failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CastOutcome {
    /// The spell the bot tried to cast.
    pub spell_id: u32,
    /// Its unit target (`0` for none).
    pub target: u64,
    /// Whether the cast started; `false` = refused by `CheckCast`.
    pub started: bool,
}

/// What an applied intent reports back to the bot that recorded it.
#[derive(Debug, Clone, Copy)]
pub enum BotIntentFeedback {
    /// The `0`/`1`/`2` status of a status-enum command.
    Status(DeferredBotStatus),
    /// Whether a recorded cast started.
    Cast(CastOutcome),
}

/// Apply one recorded [`BotIntent`] on the live map, capturing the true `0`/`1`/`2` status of the
/// three status-enum commands (for the bot's deferred store) and the started/refused answer of a
/// unit-targeted cast; every other intent applies through [`apply_bot_intent`] and yields `None`.
/// Called on the map thread in the apply phase.
pub fn apply_bot_intent_capturing(
    map: &mut dyn MapAccess,
    intent: BotIntent,
) -> Option<BotIntentFeedback> {
    match intent {
        BotIntent::BotGatherNode { guid, go } => {
            Some(BotIntentFeedback::Status(DeferredBotStatus {
                kind: BotStatusKind::Gather,
                handle: go,
                status: map.bot_gather_node(guid, go),
            }))
        }
        BotIntent::BotSkinCorpse { guid, corpse } => {
            Some(BotIntentFeedback::Status(DeferredBotStatus {
                kind: BotStatusKind::Skin,
                handle: corpse,
                status: map.bot_skin_corpse(guid, corpse),
            }))
        }
        BotIntent::BotUpdateFishing { guid } => {
            Some(BotIntentFeedback::Status(DeferredBotStatus {
                kind: BotStatusKind::Fishing,
                handle: 0,
                status: map.bot_update_fishing(guid),
            }))
        }
        BotIntent::BotCastSpell {
            caster,
            spell_id,
            target,
        } => Some(BotIntentFeedback::Cast(CastOutcome {
            spell_id,
            target,
            started: map.bot_cast_spell(caster, spell_id, target),
        })),
        other => {
            apply_bot_intent(map, other);
            None
        }
    }
}
