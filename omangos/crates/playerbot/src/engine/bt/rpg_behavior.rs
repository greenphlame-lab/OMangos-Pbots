//! RPG living-world behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs`
//! monolith split).
//!
//! The autonomous "living world" leaves a masterless bot falls through to: wander, interact with
//! nearby objects/npcs, emote, self-heal, run town errands, visit points of interest, and perform a
//! town chore. Byte-identical: the items move verbatim from `bt.rs`.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::bot::state::PlayerClass;
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{UnitHandle, World};

use super::{
    NPC_FLAG_REPAIR, NPC_FLAG_VENDOR, approach_and_interact, cast, chore_dest,
    maybe_flush_grind_stats, pick_follow_target, start_walk_to_chore,
};

/// Stateful wander: picks a random point within 20 yards, commits the
/// destination to the blackboard, and keeps returning Running until the bot
/// arrives. Only rerolls after arrival.
///
/// Without this statefulness `get_random_point_nearby` would be called every
/// tick, rerouting the bot to a different point continuously and never
/// actually letting it arrive anywhere. The arrival threshold (3 yards²≈sqrt
/// distance 1.7y) matches the stop distance of the movement system.
pub(crate) fn tick_rpg_wander<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    const ARRIVAL_SQ: f32 = 3.0 * 3.0;
    use crate::engine::blackboard::{Key, Value};

    if super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }
    maybe_flush_grind_stats(ctx.server_time_ms);

    // Resume an in-progress destination if one is saved.
    if let Some((dx, dy, dz)) = ctx.blackboard.get_vec3(Key::RpgWanderDest) {
        let pos = &ctx.self_pos();
        let dist_sq = (pos.x - dx).powi(2) + (pos.y - dy).powi(2);
        if dist_sq <= ARRIVAL_SQ {
            // Arrived — clear the destination so the next activation rerolls.
            ctx.blackboard.clear(Key::RpgWanderDest);
            return BtResult::Success;
        }
        if ctx.interface.move_to(dx, dy, dz) {
            return BtResult::Running;
        }
        // Movement request failed — drop the destination so we can reroll
        // next time and fall through to Failure.
        ctx.blackboard.clear(Key::RpgWanderDest);
        return BtResult::Failure;
    }

    // No saved destination — pick a new one. Longer legs (45y) read like a real
    // player travelling rather than a stop-start shuffle. Reject a candidate that
    // would send the bot BACK toward where the current leg started, so it strolls
    // onward instead of ping-ponging between two points. Try a few candidates
    // (the C++ picker already samples many reachable spots per call).
    let from = ctx.blackboard.get_vec2(Key::RpgWanderFrom);
    let here = (ctx.self_pos().x, ctx.self_pos().y);
    for _ in 0..5 {
        let Some(p) = ctx.interface.get_random_point_nearby(45.0) else {
            continue;
        };
        // Avoid backtracking toward the start of the leg we just finished.
        let backtracks = match from {
            Some((fx, fy)) => (p.x - fx).powi(2) + (p.y - fy).powi(2) < 25.0 * 25.0,
            None => false,
        };
        if backtracks {
            continue;
        }
        if ctx.interface.move_to(p.x, p.y, p.z) {
            ctx.blackboard
                .set(Key::RpgWanderDest, Value::Vec3(p.x, p.y, p.z));
            // Remember this leg's start so the NEXT leg won't double back here.
            ctx.blackboard
                .set(Key::RpgWanderFrom, Value::Vec2(here.0, here.1));
            return BtResult::Running;
        }
    }
    BtResult::Failure
}

/// Common emote IDs (TEXTEMOTE_*).
const EMOTES: &[u32] = &[
    1,   // WAVE
    2,   // BOW
    3,   // DANCE
    21,  // CHEER
    22,  // CHICKEN
    41,  // SALUTE
    78,  // HELLO
    101, // POINT
];

/// Temporary focused trace: is this a low-level bot in/near Deathknell (the
/// undead starting zone the user tests with `.bot self`)? Lets us isolate the
/// starting-zone questing loop from the noise of ~200 random bots of all levels
/// carrying stale completed quests they'll never logically return to turn in.
/// A `.bot self` bot is claimed as its own master, so `master_guid` equals the
/// bot handle. Trace these regardless of level — it's the exact bot the user
/// watches in-client.
pub(crate) fn is_self_bot<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    ctx.master_guid == Some(ctx.bot_handle)
}

/// Whether the bot keeps its idle emotes (social text emotes, the chat animation, the town
/// loiter's `/bored`) to itself: a player's own self-botted character, and any bot in a party with a
/// real player. A human playing with bots does not want them waving and dancing at them all day
/// (S, 2026-12-05). Nor in a battleground (S, 2026-12-06: "bots should also not emote in bgs").
/// Emotes a player orders by command are not idle emotes and still play.
pub(crate) fn emotes_squelched<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    is_self_bot(ctx)
        || ctx.interface.factory_group_has_real_player()
        || ctx.interface.is_in_battleground()
}

pub(crate) fn is_traced_bot<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    // Any low-level bot OR the player's self-bot (any level): the random-bot
    // population has almost no fresh starting-zone bots, so widen the net.
    ctx.self_level() <= 12 || is_self_bot(ctx)
}

static QTRACE_LAST_MS: AtomicU64 = AtomicU64::new(0);
static SELF_TRACE_LAST_MS: AtomicU64 = AtomicU64::new(0);

/// Emit a throttled trace line for a traced bot. Self-bots get their own
/// ~500ms throttle so the player's bot is captured reliably instead of losing
/// the shared 1/sec slot to other low-level bots.
pub(crate) fn qtrace<W: World + 'static>(ctx: &TickContext<'_, W>, what: &str) {
    if !is_traced_bot(ctx) {
        return;
    }
    let now = ctx.server_time_ms;
    let (slot, min_gap) = if is_self_bot(ctx) {
        (&SELF_TRACE_LAST_MS, 500)
    } else {
        (&QTRACE_LAST_MS, 1000)
    };
    let last = slot.load(Ordering::Relaxed);
    if now.saturating_sub(last) < min_gap {
        return;
    }
    slot.store(now, Ordering::Relaxed);
    let p = &ctx.self_pos();
    let dest = match ctx
        .blackboard
        .get_vec3(crate::engine::blackboard::Key::TravelDest)
    {
        Some((dx, dy, _dz)) => {
            let dm = ctx
                .blackboard
                .get_u32(crate::engine::blackboard::Key::TravelDestMap)
                .unwrap_or(0);
            format!("dest=({dx:.0},{dy:.0})map{dm}")
        }
        None => "dest=none".to_string(),
    };
    crate::log_trace!(
        "[QTrace]{} lvl{} map{} ({:.0},{:.0}) mov={} comb={} hp={:.0}% mana={:.0}% mode={:?} grp={} master={} follow={} near={} {} | {} | {}",
        if is_self_bot(ctx) { "[SELF]" } else { "" },
        ctx.self_level(),
        p.map_id,
        p.x,
        p.y,
        ctx.self_is_moving(),
        ctx.in_combat(),
        ctx.self_hp_pct() * 100.0,
        ctx.self_mana_pct() * 100.0,
        ctx.settings.mode,
        ctx.group_size(),
        // master: 0 = none, S = self (`.bot self`), H = an external handle.
        match ctx.master_guid {
            None => "0".to_string(),
            Some(m) if m == ctx.bot_handle => "S".to_string(),
            Some(m) => format!("{m:X}"),
        },
        // What the bot would follow right now (0x0 = nothing → autonomous).
        format_args!("0x{:X}", pick_follow_target(ctx).unwrap_or(0)),
        ctx.nearby.len(),
        dest,
        what,
        {
            let log = ctx.interface.get_quest_log();
            let qs: Vec<String> = log
                .iter()
                .map(|q| format!("{}{}", q.quest_id, if q.complete { "C" } else { "i" }))
                .collect();
            format!("quests=[{}]", qs.join(","))
        }
    );
}

pub(crate) fn tick_rpg_emote<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if emotes_squelched(ctx) || !ctx.interface.bot_human_player_nearby(60.0) {
        return BtResult::Failure;
    }
    // Pick a pseudo-random emote based on server time.
    let idx = (ctx.server_time_ms / 1000) as usize % EMOTES.len();
    if ctx
        .interface
        .emote(EMOTES.get(idx).copied().unwrap_or_default())
    {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Radius the rpg subsystem scans for an idle-heal trigger. Mirrors
/// `AiPlayerbot.RpgDistance` (the rpg-target scan range), the radius within
/// which `RpgHealTrigger` finds its candidate.
const RPG_DISTANCE: f32 = 80.0;

/// `Bt::RpgHeal` — a healer bot's idle, out-of-combat heal. upstream:
/// `RpgHealTrigger` (the trigger) + `RpgHealAction` (the action). The trigger
/// only fires for an `IsHeal` bot whose rpg target is a friendly, non-player,
/// alive, injured unit; the action then casts the class's mana-efficient heal
/// `on party` — i.e. on the most injured party member (self / group / pet),
/// *not* on the NPC that triggered it (`PartyMemberToHeal` only ever resolves
/// to party members upstream). So this tops up the bot's own party when it
/// happens to be wandering near a hurt friendly NPC. Returns Failure when the
/// gate is inactive so a wrapping throttle stays transparent.
pub(crate) fn tick_rpg_heal<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::data::spells::vanilla::{druid, paladin, priest, shaman};

    // upstream: `ai->IsHeal(bot)` — only healer-role bots run this.
    if !ctx.role.is_heal() {
        return BtResult::Failure;
    }

    // upstream: `RpgHealAction::Execute`'s per-class heal map. These are the
    // slow, mana-efficient heals (not the fast combat ones `PreHeal` uses) —
    // the bot is idle and out of combat, so efficiency wins.
    let heal_spell = match ctx.class {
        PlayerClass::Priest => priest::LESSER_HEAL,
        PlayerClass::Druid => druid::HEALING_TOUCH,
        PlayerClass::Paladin => paladin::HOLY_LIGHT,
        PlayerClass::Shaman => shaman::HEALING_WAVE,
        // upstream switch has no other arms — a non-healing class never reaches
        // here (the role gate above already excludes them).
        _ => return BtResult::Failure,
    };

    // upstream: `RpgHealTrigger::IsActive` — gate on a hurt friendly NPC nearby.
    if !ctx.interface.bot_injured_friendly_npc_nearby(RPG_DISTANCE) {
        return BtResult::Failure;
    }

    // upstream: `<heal> on party` → `PartyMemberToHeal` picks the most injured
    // party member below the heal threshold (self / group / pet).
    match crate::combat::targeting::find_heal_target(ctx, ctx.settings.heal_party_threshold) {
        Some(target) => {
            ctx.try_claim_heal(target, 3000);
            cast(ctx, heal_spell, target)
        }
        None => BtResult::Failure,
    }
}

/// Town-scale range for picking errand / visit NPCs — wide enough to walk
/// across a city district to the right NPC, unlike the tight 15-30y the
/// opportunistic maintenance-tree errands use.
pub(crate) const ERRAND_RANGE: f32 = 60.0;

/// `Bt::RpgErrands` — useful local town business. Mirrors the old `RpgVendor`
/// sub-action: walk to a nearby NPC and do something productive. Each step is a
/// self-clearing concrete need (durability recovers, junk leaves the bags), so
/// this never loops on a target with nothing to offer. Returns Running while walking, Success after the errand,
/// Failure when there's nothing to do nearby (caller falls through to wander).
pub(crate) fn tick_rpg_errands<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }
    // 1) Repair gear that's getting low when a repairer is in town.
    if ctx.settings.auto_repair && ctx.interface.get_durability_pct() < 0.5 {
        let npcs = ctx.interface.get_nearby_npcs(ERRAND_RANGE, NPC_FLAG_REPAIR);
        if let Some(&npc) = npcs.first() {
            return approach_and_interact(ctx, npc, |ctx| {
                ctx.interface.repair_all();
                BtResult::Success
            });
        }
    }
    // 2) Offload grey/junk at a vendor.
    if ctx.settings.auto_vendor && ctx.interface.has_sellable_items() {
        let npcs = ctx.interface.get_nearby_npcs(ERRAND_RANGE, NPC_FLAG_VENDOR);
        if let Some(&npc) = npcs.first() {
            return approach_and_interact(ctx, npc, |ctx| {
                ctx.interface.sell_grey_items();
                BtResult::Success
            });
        }
    }
    // 3) Hand in completed quests to nearby quest givers while visiting town.
    match super::tick_turn_in_quest(ctx) {
        BtResult::Failure => {}
        other => return other,
    }
    // 4) Drop grey incomplete quests and pick up available non-grey quests in town.
    let _ = super::tick_abandon_grey_quests(ctx);
    if ctx.settings.auto_accept_quest {
        match super::tick_accept_quests(ctx) {
            BtResult::Failure => {}
            other => return other,
        }
    }
    BtResult::Failure
}

// ── Town chores ─────────────────────────────────────────────────────────────

/// The town-errand nodes a bot works when idling in a town (design D24's visible errands), in
/// descending order of how busy/purposeful they read. The auction house is the top activity (a
/// player checking prices), then the bank, a vendor, a profession trainer, the mailbox, a repairer
/// and the flight master (a look at the map). Drives [`tick_rpg_town_chore`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ChoreKind {
    Auction,
    Bank,
    Vendor,
    Trainer,
    Mailbox,
    Repairer,
    FlightMaster,
}

impl ChoreKind {
    /// Highest-weight first. `tick_rpg_town_chore` walks this in order (from a per-bot offset). The
    /// inn (innkeeper) is deliberately NOT a chore node: the inn interaction is a hearth bind
    /// (fake-HS), not a walk-and-dwell, and walking to the Orgrimmar innkeeper drops bots onto the
    /// phantom crevice poly under the inn floor — so bots simply do not visit innkeepers.
    pub(crate) const ORDER: [ChoreKind; 7] = [
        ChoreKind::Auction,
        ChoreKind::Bank,
        ChoreKind::Vendor,
        ChoreKind::Trainer,
        ChoreKind::Mailbox,
        ChoreKind::Repairer,
        ChoreKind::FlightMaster,
    ];

    /// The NPC flag whose bearer anchors this chore. `Mailbox` has no bearer NPC
    /// (it hangs off a mailbox gameobject), so it is never asked for a flag —
    /// [`chore_dest`] routes it through the gameobject lookup instead.
    pub(crate) fn npc_flag(self) -> u32 {
        match self {
            ChoreKind::Auction => crate::npc_flags::AUCTIONEER,
            ChoreKind::Bank => crate::npc_flags::BANKER,
            ChoreKind::Vendor => crate::npc_flags::VENDOR,
            ChoreKind::Trainer => crate::npc_flags::TRAINER,
            ChoreKind::Mailbox => 0,
            ChoreKind::Repairer => crate::npc_flags::REPAIR,
            ChoreKind::FlightMaster => crate::npc_flags::FLIGHTMASTER,
        }
    }

    /// Whether this chore's station is a gameobject (the mailbox) rather than an NPC.
    pub(crate) fn is_gameobject(self) -> bool {
        matches!(self, ChoreKind::Mailbox)
    }

    /// How long the bot lingers at the node once it arrives, before
    /// `[playerbots.town_life].dwell_jitter_pct`. The auction / bank read as real business, so they
    /// dwell a while (~30s / ~15s); a vendor, a trainer, a repairer, a look at the flight map and a
    /// mailbox check are shorter stops.
    pub(crate) fn dwell_ms(self) -> u64 {
        match self {
            ChoreKind::Auction => 30_000,
            ChoreKind::Bank => 15_000,
            ChoreKind::Vendor => 13_000,
            ChoreKind::Trainer => 12_000,
            ChoreKind::Repairer => 10_000,
            ChoreKind::FlightMaster => 9_000,
            ChoreKind::Mailbox => 8_000,
        }
    }

    pub(crate) fn as_u32(self) -> u32 {
        match self {
            ChoreKind::Auction => 0,
            ChoreKind::Bank => 1,
            ChoreKind::Trainer => 2,
            ChoreKind::Mailbox => 3,
            ChoreKind::Vendor => 4,
            ChoreKind::Repairer => 5,
            ChoreKind::FlightMaster => 6,
        }
    }

    pub(crate) fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(ChoreKind::Auction),
            1 => Some(ChoreKind::Bank),
            2 => Some(ChoreKind::Trainer),
            3 => Some(ChoreKind::Mailbox),
            4 => Some(ChoreKind::Vendor),
            5 => Some(ChoreKind::Repairer),
            6 => Some(ChoreKind::FlightMaster),
            _ => None,
        }
    }
}

/// `kind`'s dwell, varied by up to `jitter_pct` percent either way (`draw` picks where), so bots at
/// one NPC leave at different times.
pub(crate) fn jittered_dwell_ms(kind: ChoreKind, jitter_pct: u32, draw: u64) -> u64 {
    let base = kind.dwell_ms();
    let spread = base * u64::from(jitter_pct.min(90)) / 100;
    if spread == 0 {
        return base;
    }
    base - spread + draw % (2 * spread + 1)
}

/// How often (percent) a finished errand is followed by a loiter before the next one.
const LOITER_BETWEEN_ERRANDS_PCT: u32 = 50;

/// `EMOTE_ONESHOT_TALK` — the chat animation a bot plays mid-dwell, so a knot of bots at the bank
/// reads as people talking. upstream: SharedDefines.h.
const EMOTE_ONESHOT_TALK: u32 = 1;

/// Do the arrival action for a chore node — the real town business the bot came
/// to do. Each stop is safe (it never re-rolls gear or spends the bot into
/// trouble): at the auctioneer it vendors its junk (it never lists), the bank
/// stashes spare stuff, the trainer cheat-learns the bot's remaining profession
/// recipes. The interact opens the window for presence.
fn do_chore_action<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    kind: ChoreKind,
    npc: Option<UnitHandle>,
) {
    match kind {
        ChoreKind::Auction => {
            // Face the auctioneer for presence (the visible AH visit, D24), then offload the bags'
            // grey junk + unwanted low green gear to a nearby vendor. A bot never lists on the AH
            // itself (D25 §2a); the seam finds its own NPC and no-ops when there's nothing to sell.
            if let Some(npc) = npc {
                ctx.interface.interact_npc(npc);
            }
            ctx.interface.vendor_sell_junk();
        }
        ChoreKind::Bank => {
            // Stash surplus so the bank visit isn't a no-op. `bank_deposit`
            // is a safe "put spare stuff away" call, never a withdraw.
            ctx.interface.bank_deposit();
        }
        ChoreKind::Trainer => {
            // Face the trainer, then buy what it teaches that the bot can afford (keeping its repair
            // money): class spells at its class trainer, new recipes and ranks of professions it
            // already has at a profession trainer. Nothing is learned for free.
            // upstream: greenbots `playerbot/strategy/actions/TrainerAction.cpp` `[TrainerAction::Learn]`
            if let Some(npc) = npc {
                ctx.interface.interact_npc(npc);
                let reserve = ctx.interface.bot_max_repair_cost();
                ctx.interface.train_at(npc, reserve);
            }
        }
        ChoreKind::Mailbox => {
            // Collect every mail attachment. The mailbox is a gameobject, so there's no NPC to
            // face; `bot_mail_take_all` no-ops when the inbox is empty or no mailbox is in reach.
            ctx.interface.bot_mail_take_all();
        }
        ChoreKind::Vendor => {
            // Browse the vendor's wares, and sell the bags' grey junk while there.
            if let Some(npc) = npc {
                ctx.interface.interact_npc(npc);
            }
            ctx.interface.sell_grey_items();
        }
        ChoreKind::Repairer => {
            // Talk to the smith; repair whatever is worn (a no-op on undamaged gear). A repair
            // clears the death-count accumulator like `RepairAllAction`.
            if let Some(npc) = npc {
                ctx.interface.interact_npc(npc);
            }
            if ctx.interface.get_durability_pct() < 1.0 {
                ctx.interface.repair_all();
                ctx.blackboard.set(
                    crate::engine::blackboard::Key::DeathCount,
                    crate::engine::blackboard::Value::U32(0),
                );
            }
        }
        ChoreKind::FlightMaster => {
            // Talk to the flight master and look over the map.
            if let Some(npc) = npc {
                ctx.interface.interact_npc(npc);
            }
        }
    }
}

/// The bot reached `kind`'s counter: get off the mount, do the business, and start a jittered dwell
/// (with the talk animation halfway through, half the time, at an NPC).
fn arrive_at_chore<W: World + 'static>(ctx: &mut TickContext<'_, W>, kind: ChoreKind) {
    use crate::engine::blackboard::{Key, Value};
    // NPC chores face their bearer for presence; the mailbox chore has no NPC. Either way
    // `do_chore_action` runs (its economy/mail seams find their own NPC/mailbox).
    let npc = if kind.is_gameobject() {
        None
    } else {
        ctx.interface
            .get_nearby_npcs(12.0, kind.npc_flag())
            .first()
            .copied()
    };
    // Business is done on foot: get off the mount at the counter (the `mount_up` behaviour holds
    // off while the bot dwells, see `rpg_town::dwelling`).
    if ctx.interface.is_mounted() {
        ctx.interface.dismount();
    }
    ctx.interface.stop_moving();
    do_chore_action(ctx, kind, npc);
    let cfg = &crate::config::get().town_life;
    let mut rng = crate::town_life::Draws::new(ctx.server_time_ms, ctx.bot_handle, 0xC40E);
    let dwell = jittered_dwell_ms(kind, cfg.dwell_jitter_pct, rng.next());
    ctx.blackboard.town.dwell_talk_at_ms = if !kind.is_gameobject() && rng.chance(50) {
        ctx.server_time_ms.saturating_add(dwell / 2).max(1)
    } else {
        0
    };
    ctx.blackboard.set(
        Key::RpgChoreDwellUntil,
        Value::U64(ctx.server_time_ms.saturating_add(dwell)),
    );
}

/// `Bt::RpgTownChore` — the value-weighted town-errand loop that replaces the
/// aimless [`tick_rpg_wander`] hop for a bot idling in a town. The bot walks to
/// the highest-value node in reach (auctioneer → bank → profession trainer →
/// inn), dwells there like a real player, then moves on to a *different* node.
/// Self-fails (transparent to the wrapping `Sel!`) when no town node is nearby,
/// so out in the wild the tree still falls through to visit/wander.
pub(crate) fn tick_rpg_town_chore<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    const ARRIVAL_SQ: f32 = 6.0 * 6.0;

    /// How long the chore rotation rests once the bot has done every node it can reach.
    ///
    /// Without a rest the rotation has nowhere to go but backwards: a bot with two reachable nodes
    /// re-walks the pair forever, which is the on-the-spot pacing a player actually sees. Resting
    /// lets the tree fall through to standing, emoting and local pottering — a bot that has finished
    /// its errands and is hanging around — and then picks the round back up, as a player would.
    const CHORE_REST_MS: u64 = 120_000;

    // `[playerbots.town_life].enabled` off or actively gathering: yield.
    if !crate::config::get().town_life.enabled || super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }

    // A loiter is due between this errand and the next: hold off (Failure) so the tree falls
    // through to it (the loiter clears the flag when it starts).
    if ctx.blackboard.town.loiter_due {
        return BtResult::Failure;
    }

    // Resting: the rotation ran dry recently. Fail so the world tree falls through to the ambient
    // leaves below instead of re-walking a node the bot has just been to.
    if let Some(until) = ctx.blackboard.get_u64(Key::RpgChoreDryUntil) {
        if ctx.server_time_ms < until {
            return BtResult::Failure;
        }
        // Rest over — forget what was done so the full rotation is available again.
        ctx.blackboard.clear(Key::RpgChoreDryUntil);
        ctx.blackboard.clear(Key::RpgChoreLastKind);
        ctx.blackboard.clear(Key::RpgChorePrevKind);
    }

    // ── 1. Dwelling at a node? Hold position until the dwell elapses. ──────
    if let Some(until) = ctx.blackboard.get_u64(Key::RpgChoreDwellUntil) {
        if ctx.server_time_ms < until {
            // Halfway through some dwells the bot talks (the chat animation), so the knot of bots
            // at the bank or the auction house reads as people passing the time of day.
            let talk_at = ctx.blackboard.town.dwell_talk_at_ms;
            if talk_at != 0 && ctx.server_time_ms >= talk_at {
                ctx.blackboard.town.dwell_talk_at_ms = 0;
                if !emotes_squelched(ctx) && ctx.interface.bot_human_player_nearby(60.0) {
                    ctx.interface.emote(EMOTE_ONESHOT_TALK);
                }
            }
            return BtResult::Running;
        }
        // One more errand done this visit (the count `rpg_depart` leaves town on).
        ctx.blackboard.town.errands_done = ctx.blackboard.town.errands_done.saturating_add(1);
        ctx.blackboard.town.dwell_talk_at_ms = 0;
        // Dwell finished — remember what we just did so the next pick rotates
        // to a different node, clear the dwell, and fall through to pick the
        // next chore this same tick (keeps the loop continuous).
        //
        // TWO deep. One remembered chore cannot break a two-node cycle: with only an auctioneer and
        // a banker in reach the bot alternates A, B, A, B — each pick is "not the last one" and so
        // is always allowed — and it shuttles between them for as long as it holds `Purpose::Town`.
        // That is a tight closed loop a player reads as pacing on the spot. Remembering the previous
        // one as well forces a third node before either can repeat, and when no third exists the
        // rotation runs dry and the bot falls through to standing/emoting instead of shuttling.
        if let Some(kind) = ctx.blackboard.get_u32(Key::RpgChoreKind) {
            if let Some(last) = ctx.blackboard.get_u32(Key::RpgChoreLastKind) {
                ctx.blackboard.set(Key::RpgChorePrevKind, Value::U32(last));
            }
            ctx.blackboard.set(Key::RpgChoreLastKind, Value::U32(kind));
        }
        ctx.blackboard.clear(Key::RpgChoreDwellUntil);
        ctx.blackboard.clear(Key::RpgChoreKind);
        // Now and then the bot hangs about between two errands — sits down, emotes, stands —
        // instead of only once the whole round has run dry (D24 idle social): a player in town
        // does not go counter to counter without a pause.
        let mut rng = crate::town_life::Draws::new(ctx.server_time_ms, ctx.bot_handle, 0x1E7A);
        if rng.chance(LOITER_BETWEEN_ERRANDS_PCT) {
            ctx.blackboard.town.loiter_due = true;
            return BtResult::Failure;
        }
    }

    // ── 2. Walking to a held destination? ─────────────────────────────────
    if let Some((dx, dy, dz)) = ctx.blackboard.get_vec3(Key::RpgChoreDest) {
        let pos = ctx.self_pos();
        let dist_sq = (pos.x - dx).powi(2) + (pos.y - dy).powi(2);
        if dist_sq <= ARRIVAL_SQ {
            // Arrived — do the node action, then start dwelling.
            let kind = ctx
                .blackboard
                .get_u32(Key::RpgChoreKind)
                .and_then(ChoreKind::from_u32);
            ctx.blackboard.clear(Key::RpgChoreDest);
            if let Some(kind) = kind {
                arrive_at_chore(ctx, kind);
            }
            return BtResult::Running;
        }
        if ctx.interface.move_to(dx, dy, dz) {
            return BtResult::Running;
        }
        // Movement request failed — drop the dest and let the tree fall
        // through so a wedged node doesn't trap the bot.
        ctx.blackboard.clear(Key::RpgChoreDest);
        ctx.blackboard.clear(Key::RpgChoreKind);
        return BtResult::Failure;
    }

    // ── 3. Pick the next node. ────────────────────────────────────────────
    // Prefer a node we did NOT just do (so the bot rotates AH → bank → …
    // instead of camping one), but take the last-done node again rather than
    // fail if it is the only one in reach.
    let last = ctx
        .blackboard
        .get_u32(Key::RpgChoreLastKind)
        .and_then(ChoreKind::from_u32);
    let prev = ctx
        .blackboard
        .get_u32(Key::RpgChorePrevKind)
        .and_then(ChoreKind::from_u32);

    // Start the scan at a PER-BOT offset (seeded by `bot_handle`) rather than always at ORDER[0]
    // (Auction). Without this every idling bot picks the same first chore and they all pile onto the
    // one auctioneer; the per-bot rotation spreads them across the auctioneer / bank / trainer so a
    // town reads as varied city business. (Same idea as `tick_rpg_visit`'s per-bot NPC pick.)
    let order_len = ChoreKind::ORDER.len();
    let start = usize::try_from(ctx.bot_handle % order_len as u64).unwrap_or(0);

    let mut fallback: Option<(ChoreKind, (f32, f32, f32))> = None;
    for off in 0..order_len {
        let Some(&kind) = ChoreKind::ORDER.get((start + off) % order_len) else {
            continue;
        };
        // Never send a spectated `.bot self` player to a trainer just for decorative RPG loitering
        // when there is nothing new to train (`train_class` handles real affordable class training).
        if kind == ChoreKind::Trainer && is_self_bot(ctx) {
            continue;
        }
        let Some(dest) = chore_dest(ctx, kind) else {
            continue;
        };
        if last == Some(kind) || prev == Some(kind) {
            // Recently done. Remember it in case nothing else is available, but keep looking for a
            // node the bot has not just been to — checking BOTH remembered kinds is what stops an
            // A/B pair shuttling forever.
            fallback.get_or_insert((kind, dest));
            continue;
        }
        return start_walk_to_chore(ctx, kind, dest);
    }
    // Everything in reach was done recently. Rest rather than re-walk it: `fallback` is kept only
    // to tell "the bot has nodes but has just visited them" (rest) apart from "there is no node
    // here at all" (plain failure, nothing to rest from).
    if fallback.is_some() {
        ctx.blackboard.set(
            Key::RpgChoreDryUntil,
            Value::U64(ctx.server_time_ms.saturating_add(CHORE_REST_MS)),
        );
    }

    BtResult::Failure
}

#[cfg(test)]
mod tests {
    use super::{ChoreKind, tick_rpg_town_chore};
    use crate::engine::blackboard::{Key, Value};
    use crate::engine::bt_nodes::BtResult;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::MockWorld;

    /// Two remembered chores, not one — otherwise an A/B pair shuttles forever.
    ///
    /// With only an auctioneer and a banker in reach, a depth-1 memory lets the bot alternate
    /// A, B, A, B indefinitely: every pick is "not the last one", so every pick is allowed. That is
    /// the tight closed loop a player reads as pacing on the spot.
    #[test]
    fn a_chore_just_done_two_stops_ago_is_not_picked_again() {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder().nearby_npcs(vec![7]).build();
        owned.blackboard.set(
            Key::RpgChoreLastKind,
            Value::U32(ChoreKind::Auction.as_u32()),
        );
        owned
            .blackboard
            .set(Key::RpgChorePrevKind, Value::U32(ChoreKind::Bank.as_u32()));

        let mut ctx = owned.ctx();
        let r = tick_rpg_town_chore(&mut ctx);
        assert_eq!(r, BtResult::Running, "a fresh node is still in reach");

        let picked = ctx
            .blackboard
            .get_u32(Key::RpgChoreKind)
            .and_then(ChoreKind::from_u32);
        assert!(
            picked != Some(ChoreKind::Auction) && picked != Some(ChoreKind::Bank),
            "picked {picked:?}, but both of those were just visited"
        );
    }

    /// The visible pacing of one errand (D24): walk to the counter, get off the mount, dwell a
    /// jittered while, count the errand, then walk on to a different counter.
    #[test]
    fn an_errand_is_walked_done_on_foot_dwelt_then_counted_and_the_bot_moves_on() {
        use playerbot_world::MockEvent;
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder().nearby_npcs(vec![7]).build();
        owned.interface.with_state(|s| s.mounted = true);

        // Pick a counter and walk.
        assert_eq!(tick_rpg_town_chore(&mut owned.ctx()), BtResult::Running);
        let (dx, dy, _) = owned
            .blackboard
            .get_vec3(Key::RpgChoreDest)
            .expect("walking to a counter");
        let first = owned
            .blackboard
            .get_u32(Key::RpgChoreKind)
            .and_then(ChoreKind::from_u32)
            .expect("a chore kind");

        // Arrive: dismount, do the business, start a jittered dwell.
        owned.snap.self_.pos.x = dx;
        owned.snap.self_.pos.y = dy;
        assert_eq!(tick_rpg_town_chore(&mut owned.ctx()), BtResult::Running);
        assert!(owned.interface.events().contains(&MockEvent::Dismount));
        let until = owned
            .blackboard
            .get_u64(Key::RpgChoreDwellUntil)
            .expect("dwelling");
        let dwell = until - owned.time_ms;
        let base = first.dwell_ms();
        let jitter = base * u64::from(crate::config::get().town_life.dwell_jitter_pct) / 100;
        assert!(
            (base - jitter..=base + jitter).contains(&dwell),
            "{dwell} ms outside {base} ± {jitter}"
        );
        assert_eq!(owned.blackboard.town.errands_done, 0);

        // Mid-dwell: holds the counter.
        owned.time_ms = until - 1;
        assert_eq!(tick_rpg_town_chore(&mut owned.ctx()), BtResult::Running);
        assert_eq!(owned.blackboard.town.errands_done, 0);

        // Dwell over: one errand done, and the bot heads for a different counter (after a loiter,
        // when one is due — the loiter leaf clears the flag as it starts).
        owned.time_ms = until;
        let r = tick_rpg_town_chore(&mut owned.ctx());
        assert_eq!(owned.blackboard.town.errands_done, 1);
        if owned.blackboard.town.loiter_due {
            assert_eq!(r, BtResult::Failure);
            owned.blackboard.town.loiter_due = false;
            assert_eq!(tick_rpg_town_chore(&mut owned.ctx()), BtResult::Running);
        } else {
            assert_eq!(r, BtResult::Running);
        }
        let next = owned
            .blackboard
            .get_u32(Key::RpgChoreKind)
            .and_then(ChoreKind::from_u32);
        assert!(
            next.is_some() && next != Some(first),
            "{next:?} after {first:?}"
        );
    }

    #[test]
    fn a_dwell_varies_by_at_most_the_jitter() {
        for draw in 0..200 {
            let d = super::jittered_dwell_ms(ChoreKind::Auction, 40, draw);
            assert!((18_000..=42_000).contains(&d), "{d}");
        }
        assert_eq!(super::jittered_dwell_ms(ChoreKind::Bank, 0, 7), 15_000);
    }

    /// When every reachable node has just been visited the rotation RESTS instead of re-walking one.
    #[test]
    fn an_exhausted_rotation_rests_instead_of_re_walking() {
        let mut owned = TestCtxOwned::new();
        let now = owned.time_ms;
        // Resting until well past now.
        owned
            .blackboard
            .set(Key::RpgChoreDryUntil, Value::U64(now + 60_000));
        owned.blackboard.set(
            Key::RpgChoreLastKind,
            Value::U32(ChoreKind::Auction.as_u32()),
        );

        let mut ctx = owned.ctx();
        assert_eq!(
            tick_rpg_town_chore(&mut ctx),
            BtResult::Failure,
            "while resting the leaf must yield so ambient behaviour runs instead"
        );
        assert_eq!(
            ctx.blackboard.get_u32(Key::RpgChoreLastKind),
            Some(ChoreKind::Auction.as_u32()),
            "history is kept while resting"
        );
    }

    /// The rest expires and the full rotation becomes available again — a bot does its rounds, idles,
    /// then does them again, rather than going permanently dry.
    #[test]
    fn the_rest_expires_and_clears_the_chore_history() {
        let mut owned = TestCtxOwned::new();
        let now = owned.time_ms;
        owned
            .blackboard
            .set(Key::RpgChoreDryUntil, Value::U64(now.saturating_sub(1)));
        owned.blackboard.set(
            Key::RpgChoreLastKind,
            Value::U32(ChoreKind::Auction.as_u32()),
        );
        owned
            .blackboard
            .set(Key::RpgChorePrevKind, Value::U32(ChoreKind::Bank.as_u32()));

        let mut ctx = owned.ctx();
        let _ = tick_rpg_town_chore(&mut ctx);
        assert_eq!(ctx.blackboard.get_u64(Key::RpgChoreDryUntil), None);
        assert_eq!(ctx.blackboard.get_u32(Key::RpgChoreLastKind), None);
        assert_eq!(ctx.blackboard.get_u32(Key::RpgChorePrevKind), None);
    }

    /// A town bot pauses between errands now and then — the chore rotation yields until the loiter
    /// (sit / emote / stand about) has started, then picks the next counter up again (D24 idle
    /// social, not only once the whole round has run dry).
    #[test]
    fn a_finished_errand_is_sometimes_followed_by_a_loiter() {
        use crate::engine::bt_nodes::BtNode as _;
        let finish_errand_at = |time_ms: u64| {
            let mut owned = TestCtxOwned::new();
            owned.interface = MockWorld::builder().nearby_npcs(vec![7]).build();
            owned.time_ms = time_ms;
            owned
                .blackboard
                .set(Key::RpgChoreKind, Value::U32(ChoreKind::Bank.as_u32()));
            owned
                .blackboard
                .set(Key::RpgChoreDwellUntil, Value::U64(time_ms));
            let r = tick_rpg_town_chore(&mut owned.ctx());
            (owned, r)
        };
        let base = TestCtxOwned::new().time_ms;
        let (loitering, walking): (Vec<_>, Vec<_>) = (0..64)
            .map(|step| finish_errand_at(base + step))
            .partition(|(owned, _)| owned.blackboard.town.loiter_due);
        assert!(
            !loitering.is_empty() && !walking.is_empty(),
            "some errands are followed by a loiter, some straight by the next errand"
        );
        assert!(walking.iter().all(|(_, r)| *r == BtResult::Running));

        let (mut owned, r) = loitering.into_iter().next().expect("a loitering bot");
        assert_eq!(r, BtResult::Failure, "the rotation yields to the loiter");
        assert_eq!(
            tick_rpg_town_chore(&mut owned.ctx()),
            BtResult::Failure,
            "and keeps yielding until the loiter starts"
        );
        assert_eq!(
            owned.blackboard.get_u32(Key::RpgChoreLastKind),
            Some(ChoreKind::Bank.as_u32()),
            "the finished errand is remembered"
        );
        let loiter = crate::behaviours::free_time::rpg_town::loiter();
        assert_eq!(loiter.tick(&mut owned.ctx()), BtResult::Running);
        assert!(
            !owned.blackboard.town.loiter_due,
            "the loiter took the turn"
        );
    }

    /// A flight master beyond the creature scan is still an errand: the bot walks to its taxi node
    /// (within the far search band), and not to one across the zone.
    #[test]
    fn a_flight_master_out_of_scan_range_is_found_by_its_taxi_node() {
        use playerbot_world::BotPosition;
        let node_at = |x: f32| {
            let mut owned = TestCtxOwned::new();
            let me = owned.snap.self_.pos;
            owned.interface = MockWorld::new().with_taxi(
                Some(BotPosition {
                    x: me.x + x,
                    y: me.y,
                    z: me.z,
                    o: 0.0,
                    map_id: 0,
                }),
                true,
            );
            let ctx = owned.ctx();
            super::super::chores::chore_dest(&ctx, ChoreKind::FlightMaster).map(|d| d.0 - me.x)
        };
        assert_eq!(node_at(135.0), Some(135.0));
        assert_eq!(node_at(400.0), None);
    }
}
