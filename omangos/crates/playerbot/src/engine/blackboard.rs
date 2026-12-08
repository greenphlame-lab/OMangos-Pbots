/// Per-bot typed key-value store.
///
/// All state that the BT writes and reads across ticks lives here.
/// O(1) access via enum discriminant index — no string lookups, no `HashMap`.
use playerbot_world::UnitHandle;

/// All keys a BT node can read or write.
/// Each variant is an index into a fixed-size array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Key {
    LastAttackTarget = 0,
    CombatStartMs,
    CurrentEncounterPhase, // u32 encoding of the phase enum for the active encounter
    AssignedRoleOverride,  // BotRole override from group coordinator
    InProgressActionId,    // id of a Running action (movement, casting)
    InProgressActionData,  // context data for the in-progress action
    FollowTargetHandle,
    LastSafePosition,  // vec3: last known safe position
    LastFleeMs,        // server_time_ms of last flee movement
    ThreatResetNeeded, // bool: bot lost aggro, should stop attacking
    PullTimeMs,        // server_time_ms when the current boss was pulled
    AddCount,          // number of active adds (for encounter scripts)
    EncounterSafeZone, // u32: Heigan safe zone (1-4), 0 if not applicable

    // ── World behavior keys ─────────────────────────────────────────
    TravelDest,         // vec3: travel destination
    TravelDestMap,      // u32: destination map (for cross-continent routing)
    GrindTargetHandle,  // handle: current grind target
    LastVendorVisitMs,  // u64: when we last vendored
    LastRepairMs,       // u64: when we last repaired
    LastConsumeMs,      // u64: when we last used a food/drink item (eat/drink throttle)
    TravelFailStreak,   // u32: consecutive TravelToBlackboard move_to failures
    PreferNearUntilMs,  // u64: until this time, skip far quest-routing (anti-freeze)
    EngageTargetHandle, // u64: quest-objective mob the bot wants to fight; the
    // tick loop promotes it to focus_target so the combat FSM engages it
    // (handles NEUTRAL quest mobs that never trigger combat on their own)
    FocusProgressMs, // u64: last time the bot made combat progress on its focus
    // (engaging it, or genuinely closing on it). Used to abandon an unreachable focus.
    FocusMinDistSq, // f32: closest dist^2 reached toward the current focus (real-approach tracker)
    FocusTargetHp,  // u32: last-observed health of the focus target (progress = it dropping)
    FocusTrackedHandle, // u64: which target the focus progress trackers describe (reset on change)
    BadTargetHandle, // u64: a focus target abandoned as unreachable...
    BadTargetUntilMs, // u64: ...skip re-picking it until this time
    // Anti-deadlock watchdog anchor: the last time/place/HP/mana the bot made
    // real PROGRESS (moved, fought, cast, or recovered). If none of that happens
    // for too long the bot is deadlocked — the watchdog force-breaks its stuck
    // state so it never just freezes with no purpose.
    WedgeAnchor,       // vec2: position at last progress
    WedgeAnchorMs,     // u64: time of last progress
    IdleAnchorHp,      // f32: hp% at last progress (rising hp = recovering = progress)
    IdleAnchorMana,    // f32: mana% at last progress (rising mana = drinking = progress)
    TownErrandUntilMs, // u64: while > now the bot is on a "town visit" — batch ALL
    // town errands (turn in quests, sell, repair) before returning to questing,
    // so a trip to town feels intentional instead of one-need-then-leave
    RecoverActiveMs, // u64: last tick the eat/drink behavior was actively recovering
    // (purposeful drink/eat) — distinguishes it from passive idle mana regen so
    // the anti-deadlock watchdog doesn't treat idle regen as "making progress"
    ServiceFutileUntilMs, // u64: while > now, DON'T travel to in-town services.
    // Set when the bot is already within errand range of a resolved repair /
    // vendor / trainer dest but the service still hasn't happened (no usable
    // NPC at that spawn). Stops the bot bouncing between unactionable service
    // spots in town.

    // ── Travel progress tracking + unreachable-dest blacklist ───────
    // Detect a travel dest the bot can't actually reach (e.g. a quest objective
    // just past the navmesh edge): move_to keeps returning true as it re-paths
    // to the mesh edge, so the bot never arrives and never bails — it circles
    // forever ~30y short. We track the closest distance reached toward the
    // CURRENT dest; if it doesn't improve for ~12s the dest is unreachable, so
    // we blacklist its location and pick a different one.
    TravelTrack,           // vec2: dest we're tracking progress toward
    TravelMinDistSq,       // f32: closest dist^2 reached toward the tracked dest
    TravelProgressMs,      // u64: last time that closest distance improved
    CrossContRecheckMs, // u64: last time the (expensive, find_path-backed) cross-continent dock query ran — throttles it
    GatherApproachSinceMs, // u64: when the bot began approaching its current gather node — times out an unreachable node so it doesn't wedge circling it
    // Small ring of recently-failed (unreachable/unactionable) dest locations.
    // ChooseTravelTarget skips candidates within ~12y of a non-expired entry so
    // the bot tries a DIFFERENT objective/service instead of re-picking the same
    // bad spot. 3 slots so a couple of bad dests can be held at once.
    BlDest0, // vec2: blacklisted dest location (ring slot 0)
    BlDestMs0,
    BlDest1, // vec2 (ring slot 1)
    BlDestMs1,
    BlDest2, // vec2 (ring slot 2)
    BlDestMs2,
    BlDestIdx, // u32: next ring slot to overwrite

    // Per-quest turn-in cooldown ring: a quest whose hand-in the core rejects at
    // the NPC (CanRewardQuest false — e.g. a deliver-item the bot no longer has,
    // or a script-completed quest) is parked here so the bot stops spamming that
    // turn-in (and bouncing between the inn's NPCs) and works other quests.
    TurnInCdQ0,
    TurnInCdMs0,
    TurnInCdQ1,
    TurnInCdMs1,
    TurnInCdQ2,
    TurnInCdMs2,
    TurnInCdIdx, // u32: next ring slot to overwrite
    // Which complete quest the bot is currently trying to hand in, and since
    // when — so a turn-in that's stuck APPROACHING an unreachable NPC (never
    // arrives to actually fail) still gets parked after a few seconds.
    TurnInTryQ,  // u32
    TurnInTryMs, // u64

    // Interaction "dwell": a real player takes a moment to talk to an NPC, open
    // a corpse, or use a quest object — bots did it instantly. We hold at the
    // target for a short beat before completing the action. Keyed on the target
    // GUID so switching targets restarts the timer.
    ActionDwellTarget,  // u64
    ApproachNpc,        // u64: the NPC an `approach_and_interact` walk is currently closing on
    ApproachMinDistSq,  // f32: closest squared distance reached to `ApproachNpc` so far
    ApproachProgressMs, // u64: server time the approach last got meaningfully closer
    ActionDwellSince,   // u64

    // ── RPG mode keys ───────────────────────────────────────────────
    RpgWanderDest, // vec3: current wander destination, held until arrival
    // vec2: where the bot STARTED the current wander leg, so the next leg avoids
    // backtracking straight to it (stops the "paces between two points" look).
    RpgWanderFrom,
    RpgVisitDest, // vec3: town NPC the bot is strolling over to visit, held until reached
    // ── Town-chore keys ─────────────────────────────────────────────
    // The value-weighted town errand loop (auction/mail kit → bank →
    // profession trainer → inn) the bot walks between when idle in town,
    // instead of the aimless RpgWander hop. Dest is held until reached;
    // then the bot dwells until `RpgChoreDwellUntil` so it lingers at the
    // node like a player. `RpgChoreKind`/`RpgChoreLastKind` drive the
    // arrival action and the round-robin that keeps it from repeating one
    // chore forever.
    RpgChoreDest,       // vec3: the chore node the bot is walking to
    RpgChoreDwellUntil, // u64: server_time_ms the current dwell ends
    RpgChoreKind,       // u32: ChoreKind of the node being walked to / dwelt at
    RpgChoreLastKind,   // u32: last ChoreKind completed, to rotate the next pick
    RpgChorePrevKind,   // u32: the one before that — two deep, so an A/B chore pair can't cycle
    RpgChoreDryUntil,   // u64: chores exhausted; don't run the rotation again until this time
    FishSpot,           // vec3: fishing spot the bot is walking to, held until reached

    // ── Formation (chaos) persistence ───────────────────────────────
    // Per-bot state for the `chaos` follow-formation jitter. Rerolled
    // every 3 seconds by `tick_follow`; other formations leave these
    // untouched. See `bot::formation::ChaosState`.
    ChaosOffset,         // vec2: chaos-formation jitter offset
    ChaosLastChangeSecs, // u64

    // ── Death behavior ───────────────────────────────────────────────
    DeathTimestampMs, // u64: server_time_ms when the bot died (0 = alive)
    // Transient per-bot death-count accumulator (PlayerBots `DeathCountValue`): +1 each time the bot dies
    // (no human master, not in a battleground), reset to 0 on progress (any XP change, repop at a
    // spirit healer, or a full repair), and -1 per honorable kill. Drives the guild manage-nearby
    // promote/demote decision. `LastSeenXp` / `LastHonorKills` hold the previous-tick values the
    // progress tracker diffs against (`None` until first seen).
    DeathCount,     // u32: deaths since last progress
    LastSeenXp,     // u32: PLAYER_XP at the previous progress check
    LastHonorKills, // u32: lifetime honorable kills at the previous progress check
    // Server time (ms) when `experience` (PLAYER_XP) / `honor` (lifetime honorable kills) last
    // changed. Seeded on the first observation and re-stamped on every change, so
    // `now - LastXpChangeMs` is the upstream `ExperienceValue::LastChangeDelay()` (likewise honor).
    // Drives the "no progress for 15 min" half of `LeaveFarAwayAction::isUseful`. `None` until first
    // observed. upstream: `MemoryCalculatedValue::LastChangeDelay` on the `experience` / `honor`
    // memory values.
    LastXpChangeMs,    // u64
    LastHonorChangeMs, // u64
    // Silvermoon supply budget: when the bot's current hour of supply buying began, and the copper
    // it has spent on food/water in it (at most a tenth of its money per hour).
    // upstream: greenbots playerbot/silvermoon/Recovery.cpp [SilvermoonSupplyBudget]
    SupplyHourStartMs, // u64
    SupplySpentCopper, // u32
    // Silvermoon recovery: how many levels below its own the travel chooser should aim while the bot
    // is "struggling" (a death loop, or dying while losing money). Unset when not struggling. Written
    // each tick from `bot::recovery::RecoveryState::level_drop`.
    // upstream: greenbots playerbot/silvermoon/Recovery.cpp [SilvermoonRecoveryTick]
    StruggleLevelDrop, // u32
    // Silvermoon training: the level the bot last trained at and when, so it walks to its class
    // trainer once per level and again only every half hour (to spend money it has since earned).
    // upstream: greenbots playerbot/silvermoon/SilvermoonMgr.cpp [SilvermoonTrainNearby]
    TrainedAtLevel,     // u32
    TrainedAtMs,        // u64
    TrainerWaitSinceMs, // u64 — when the bot arrived beside its class trainer waiting for `train_class` to fire
    // Where (and on which map) the current struggle began, and when the struggle hearth was last
    // tried. upstream: greenbots playerbot/silvermoon/Recovery.cpp [SilvermoonMarkStruggling]
    StruggleStartPos,    // vec3
    StruggleStartMap,    // u32
    StruggleHearthTryMs, // u64
    // Silvermoon world PvP avoidance: the zone a bot avoids after dying to players there twice in 30
    // minutes, the map, and its two latest death spots there (x, y). Unset when not avoiding.
    // upstream: greenbots playerbot/TravelNode.cpp [SilvermoonAvoidedZone]
    AvoidZone,  // u32
    AvoidMap,   // u32
    AvoidSpot1, // vec3 (x, y, 0)
    AvoidSpot2, // vec3 (x, y, 0)

    // ── Guild meeting (GuildMeetingTrigger / "guild meeting" travel) ──
    // Cached parse of the guild MOTD's `Meeting: <loc> <start> <end>`, refreshed every 60s (the
    // upstream trigger interval) so the block_on MOTD fetch isn't per-tick. `GuildMeetingEndSecs`
    // is the window end as a Unix timestamp (`0` = no active meeting); the others are the resolved
    // destination. `GuildMeetingNextRefreshMs` is the next monotonic refresh time.
    GuildMeetingEndSecs,       // u64: window end (Unix secs; 0 = none)
    GuildMeetingMap,           // u32: destination map id
    GuildMeetingPos,           // vec3: resolved meeting destination
    GuildMeetingNextRefreshMs, // u64: next monotonic time to re-read the MOTD

    // ── Battleground tactics (BGTactics::selectObjective) ────────────
    // The bot's `bg role` value (`urand(0,9)`) — splits defenders/attackers and supporters; lazily
    // rolled on first read and re-rolled when the bot commits to a new objective. The sticky
    // objective: `BgObjectiveNode` is the chosen AB/AV node index + 1 (`0`/unset = none),
    // `BgObjectiveTimeMs` when it was chosen, so the bot keeps it ~40-60s with a decaying
    // keep-probability instead of re-deciding every tick. upstream: `bg role` + `botSelectedObjectives`
    // / `botObjectiveSelectionTime`.
    BgRole,            // u32: 0..=9, lazily initialised
    BgObjectiveNode,   // u32: chosen node index + 1 (0 = none)
    BgObjectiveTimeMs, // u64: when the objective was chosen

    // ── Long-haul travel teleport-hop (PlayerBots MovementAction::MoveTo) ────
    FollowHopCooldownMs, // u64: monotonic time until the next travel teleport-hop may fire

    // ── FSM state ─────────────────────────────────────────────────────
    ActiveFsmState, // u32: ActiveFsm discriminant (0=World, 1=Combat, 2=Dead)
    WorldSubState,  // u32: WorldSub discriminant (Follow/Grind/Quest/Stay/...)

    // ── Pull ────────────────────────────────────────────────────────
    /// handle: a pull that ended before its pull action ever landed (timed out / abandoned). The
    /// tick drops the focus and the order on this mob, so the bot does not walk on and body-pull it.
    PullAbandoned,

    // ── BDI state ─────────────────────────────────────────────────
    BdiActiveDesire,             // u32: DesireKind discriminant
    BdiIntentionChangedThisTick, // bool: intention switched this tick
    AiLodTier,                   // u32: AiLod discriminant (0=Full..3=Dormant)
    BotPurpose,                  // u32: out-of-combat Purpose discriminant (see bot::purpose)

    /// u64: handle of the last target reported to the master by the `tell target` strategy.
    /// Mirrors upstream's `"old target"` value — fires the report only on an actual target *change*.
    TellTargetReported,

    /// u64: the leader who started the ready check this bot has yet to answer — set by the
    /// `ReadyCheckRequested` event, taken by the `answer_ready_check` behaviour.
    ReadyCheckRequestedBy,

    /// handle: the target a `CloseToTarget` *ranged* approach (a standoff walk, not a contact chase)
    /// is in flight toward. The walk runs to a fixed stop point, so a target that closes the gap
    /// itself would carry the bot past the range it asked for; the leaf stops the walk once it is in
    /// range and clears this.
    RangeApproachTarget,

    // ── Movement ownership (the per-tick movement arbiter's leaf-side companions) ──
    /// u64: last tick the loot leaf was walking to / dwelling at a corpse. While fresh the
    /// formation follow holds station instead of re-issuing, so a looting groupmate is not yanked
    /// back to its slot every second (the loot ↔ follow flip). The loot leaf only picks corpses
    /// inside the master-relative loot range, so the hold can never strand the bot.
    LootActiveMs,
    /// u64: until when `CloseToTarget` keeps WALKING (pathfinding `move_to`) toward a target it lost
    /// line of sight to, instead of switching back to a chase the moment one line-of-sight sample comes back.
    LosWalkUntilMs,
    /// handle: the target the `LosWalkUntilMs` window belongs to.
    LosWalkTarget,
    /// u64: when the current flight (`ShouldFlee` firing) began — the give-up clock.
    FleeSinceMs,
    /// u64: until when a flight abandoned as hopeless stays abandoned.
    FleeBlockedUntilMs,
    /// bool: the combat leash is pulling the bot back to its master (until within half the leash).
    LeashReturning,
    /// u64: when this hunter last laid the Freezing Trap for its coordinator CC duty.
    CcTrapLaidMs,

    // ── Wild life (design D23: purposes, quest hubs, quiet death) ──
    /// vec3: the quest spot a questing bot works (design D23) — an objective or giver area.
    QuestHubSpot,
    /// u32: the map of `QuestHubSpot`.
    QuestHubSpotMap,
    /// u32: the signed creature (+) / gameobject (-) entry the spot is for, as raw bits.
    QuestHubSpotEntry,
    /// u32: the quest ID the current `quest_hub` spot belongs to (`0` if unspecified).
    QuestHubSpotQuestId,
    /// u32: role of the current `quest_hub` spot (`QUEST_SPOT_ROLE_OBJECTIVE`, `_PICKUP`, or `_TURNIN`).
    QuestHubSpotRole,
    /// u64: when the bot arrived at its spot (unset while still walking there).
    QuestHubSpotSinceMs,
    /// u32: kills the bot made at its current spot.
    QuestHubSpotKills,
    /// u32: kills after which the bot moves on to its next spot.
    QuestHubSpotKillGoal,
    /// u64: last tick the bot fought (or found a mob to fight) at its spot.
    QuestHubSpotLastFightMs,
    /// bool: the bot already used the quest object at its current spot.
    QuestHubSpotObjectUsed,
    /// vec3: the spot before this one, so the next pick moves on.
    QuestHubLastSpot,
    /// u64: when the last quest-spot search found nothing in range.
    QuestHubSearchFailedMs,
    /// handle: the mob the bot is fighting; its death counts as a kill (design D23).
    WildFightTarget,
    /// u32: the creature entry of `WildFightTarget`.
    WildFightEntry,
    /// u64: when the travel purpose's long-range search last found nothing.
    TravelSearchFailedMs,
    /// bool: the travel purpose chose its leg; arriving ends the purpose.
    TravelLegChosen,
    /// u64: since when a dead wild bot has been unable to revive unseen.
    QuietDeathSinceMs,
    /// bool: a dead wild bot found its body camped (every spot in reclaim range inside a mob's
    /// reach); it takes the spirit healer instead of running back again.
    CorpseCamped,
    /// f32: the closest (squared yards) a ghost has come to its corpse on this run.
    CorpseRunBestDistSq,
    /// u64: when the ghost last came closer to its corpse ([`Key::CorpseRunBestDistSq`]).
    CorpseRunProgressMs,
    /// u64: upstream's "last said" for `suggest what to do` — the next suggestion waits until 30 s
    /// past it (it is set up to a minute into the future).
    SuggestLastSaidMs,
    /// vec2: the spot behind the tank a hold-behind order last asked for (its rank's geometric
    /// spot), so the walkable spot chosen for it is re-checked only when it moves.
    HoldSpotAsked,
    /// vec2: the walkable spot chosen for [`Key::HoldSpotAsked`].
    HoldSpotChosen,
    /// u64: since when (ms) the bot has stood in a dungeon or raid with no human in its group
    /// (`leave_orphaned_instance`); cleared once it has one again.
    OrphanedSinceMs,
    /// bool: the bot sat down to eat or drink (`tick_consumables` used food or drink) and has not
    /// stood up since; whatever ends the meal stands it up (`stand_up_after_loiter`).
    MealSeated,
    /// u64: while > now the bot is on an auction house trip: it waits by the auctioneer until it
    /// has posted, and posts all it can there instead of stopping at random.
    AhTripUntilMs,
    /// u64: no new auction house trip is planned before this.
    AhTripNextMs,
    /// u32: stacks the bot would list at its auction house, counted by `post_auctions` each minute,
    /// so the purpose can call a town trip for them without walking the bags itself.
    AhStacks,
    /// u64: when (ms) the bot last repaired at a repairer (`tick_repair`); with
    /// [`Key::RepairVisitMoney`] it holds off the next repair trip while the gear is still failing
    /// (`bot::policy::can_repair`).
    RepairVisitMs,
    /// u32: the money (copper) the bot was left with after that repair (0: a short repair spends it all).
    RepairVisitMoney,
    /// u32: how the `get` fetch under way ended — [`FETCH_GOT_IT`] or [`FETCH_FAILED`]. Set by the
    /// `fetch` behaviour, consumed (and the order retired) by the tick.
    FetchOutcome,
    /// u32: how many times the fetch has used its object without a loot window opening.
    FetchTries,
    /// u64: the issue time of the last `ah vendor` / `ah bid vendor` order whose pass has run.
    AhOrderDoneMs,
    /// u64: the issue time of the last `s …` / `sell …` / `vendor` order whose pass has run.
    SellOrderDoneMs,
    /// u64: when the "area far too high for me" rescue last looked (`bot::tick`).
    TooHighCheckMs,
    /// u64: when the outlevelled-area move last looked (`bot::tick`).
    OutlevelledCheckMs,
    /// u64: the mob a melee bot last opened on with a shot or a throw of its own
    /// (`TickContext::engage`): one ranged pull a mob, then it is fought in melee.
    SelfPullTarget,
    /// u64: while > now, no ammo trip: the bot stood in town and no vendor in reach sold its ammo
    /// for what it could spend (`engine::bt::town::tick_restock_ammo`).
    AmmoFutileUntilMs,
    /// u64: while > now, no cash-out town trip: `cash_out` checked the bot's bags and found no
    /// sellable items it was allowed to vendor (`behaviours::maintenance::cash_out`).
    CashOutFutileUntilMs,
    /// u64: when a ghost found every spot round its body in some mob's reach and began waiting
    /// out of reach for them to leave (`quiet_recovery`).
    CorpseCampSinceMs,

    // Add new keys above this line. Keep count accurate.
    _Count,
}

const BOARD_SIZE: usize = Key::_Count as usize;

/// `Key::FetchOutcome`: the fetched object was looted.
pub const FETCH_GOT_IT: u32 = 1;
/// `Key::FetchOutcome`: the object could not be reached, opened or looted.
pub const FETCH_FAILED: u32 = 2;

/// `Key::QuestHubSpotRole`: working a quest objective (kill/use/loot).
pub const QUEST_SPOT_ROLE_OBJECTIVE: u32 = 0;
/// `Key::QuestHubSpotRole`: visiting a quest giver to pick up a quest.
pub const QUEST_SPOT_ROLE_PICKUP: u32 = 1;
/// `Key::QuestHubSpotRole`: returning to a quest taker to turn in a completed quest.
pub const QUEST_SPOT_ROLE_TURNIN: u32 = 2;

#[cfg(feature = "bot-debug")]
impl Key {
    /// Every real key in discriminant order, so `ALL[i] as usize == i`. Used by the inspection
    /// snapshot builder to walk the blackboard and label each set slot (the `_Count` sentinel is
    /// excluded). A `#[test]` pins the ordering invariant.
    pub const ALL: [Key; BOARD_SIZE] = [
        Key::LastAttackTarget,
        Key::CombatStartMs,
        Key::CurrentEncounterPhase,
        Key::AssignedRoleOverride,
        Key::InProgressActionId,
        Key::InProgressActionData,
        Key::FollowTargetHandle,
        Key::LastSafePosition,
        Key::LastFleeMs,
        Key::ThreatResetNeeded,
        Key::PullTimeMs,
        Key::AddCount,
        Key::EncounterSafeZone,
        Key::TravelDest,
        Key::TravelDestMap,
        Key::GrindTargetHandle,
        Key::LastVendorVisitMs,
        Key::LastRepairMs,
        Key::LastConsumeMs,
        Key::TravelFailStreak,
        Key::PreferNearUntilMs,
        Key::EngageTargetHandle,
        Key::FocusProgressMs,
        Key::FocusMinDistSq,
        Key::FocusTargetHp,
        Key::FocusTrackedHandle,
        Key::BadTargetHandle,
        Key::BadTargetUntilMs,
        Key::WedgeAnchor,
        Key::WedgeAnchorMs,
        Key::IdleAnchorHp,
        Key::IdleAnchorMana,
        Key::TownErrandUntilMs,
        Key::RecoverActiveMs,
        Key::ServiceFutileUntilMs,
        Key::TravelTrack,
        Key::TravelMinDistSq,
        Key::TravelProgressMs,
        Key::CrossContRecheckMs,
        Key::GatherApproachSinceMs,
        Key::BlDest0,
        Key::BlDestMs0,
        Key::BlDest1,
        Key::BlDestMs1,
        Key::BlDest2,
        Key::BlDestMs2,
        Key::BlDestIdx,
        Key::TurnInCdQ0,
        Key::TurnInCdMs0,
        Key::TurnInCdQ1,
        Key::TurnInCdMs1,
        Key::TurnInCdQ2,
        Key::TurnInCdMs2,
        Key::TurnInCdIdx,
        Key::TurnInTryQ,
        Key::TurnInTryMs,
        Key::ActionDwellTarget,
        Key::ApproachNpc,
        Key::ApproachMinDistSq,
        Key::ApproachProgressMs,
        Key::ActionDwellSince,
        Key::RpgWanderDest,
        Key::RpgWanderFrom,
        Key::RpgVisitDest,
        Key::RpgChoreDest,
        Key::RpgChoreDwellUntil,
        Key::RpgChoreKind,
        Key::RpgChoreLastKind,
        Key::RpgChorePrevKind,
        Key::RpgChoreDryUntil,
        Key::FishSpot,
        Key::ChaosOffset,
        Key::ChaosLastChangeSecs,
        Key::DeathTimestampMs,
        Key::DeathCount,
        Key::LastSeenXp,
        Key::LastHonorKills,
        Key::LastXpChangeMs,
        Key::LastHonorChangeMs,
        Key::SupplyHourStartMs,
        Key::SupplySpentCopper,
        Key::StruggleLevelDrop,
        Key::TrainedAtLevel,
        Key::TrainedAtMs,
        Key::TrainerWaitSinceMs,
        Key::StruggleStartPos,
        Key::StruggleStartMap,
        Key::StruggleHearthTryMs,
        Key::AvoidZone,
        Key::AvoidMap,
        Key::AvoidSpot1,
        Key::AvoidSpot2,
        Key::GuildMeetingEndSecs,
        Key::GuildMeetingMap,
        Key::GuildMeetingPos,
        Key::GuildMeetingNextRefreshMs,
        Key::BgRole,
        Key::BgObjectiveNode,
        Key::BgObjectiveTimeMs,
        Key::FollowHopCooldownMs,
        Key::ActiveFsmState,
        Key::WorldSubState,
        Key::PullAbandoned,
        Key::BdiActiveDesire,
        Key::BdiIntentionChangedThisTick,
        Key::AiLodTier,
        Key::BotPurpose,
        Key::TellTargetReported,
        Key::ReadyCheckRequestedBy,
        Key::RangeApproachTarget,
        Key::LootActiveMs,
        Key::LosWalkUntilMs,
        Key::LosWalkTarget,
        Key::FleeSinceMs,
        Key::FleeBlockedUntilMs,
        Key::LeashReturning,
        Key::CcTrapLaidMs,
        Key::QuestHubSpot,
        Key::QuestHubSpotMap,
        Key::QuestHubSpotEntry,
        Key::QuestHubSpotQuestId,
        Key::QuestHubSpotRole,
        Key::QuestHubSpotSinceMs,
        Key::QuestHubSpotKills,
        Key::QuestHubSpotKillGoal,
        Key::QuestHubSpotLastFightMs,
        Key::QuestHubSpotObjectUsed,
        Key::QuestHubLastSpot,
        Key::QuestHubSearchFailedMs,
        Key::WildFightTarget,
        Key::WildFightEntry,
        Key::TravelSearchFailedMs,
        Key::TravelLegChosen,
        Key::QuietDeathSinceMs,
        Key::CorpseCamped,
        Key::CorpseRunBestDistSq,
        Key::CorpseRunProgressMs,
        Key::SuggestLastSaidMs,
        Key::HoldSpotAsked,
        Key::HoldSpotChosen,
        Key::OrphanedSinceMs,
        Key::MealSeated,
        Key::AhTripUntilMs,
        Key::AhTripNextMs,
        Key::AhStacks,
        Key::RepairVisitMs,
        Key::RepairVisitMoney,
        Key::FetchOutcome,
        Key::FetchTries,
        Key::AhOrderDoneMs,
        Key::SellOrderDoneMs,
        Key::TooHighCheckMs,
        Key::OutlevelledCheckMs,
        Key::SelfPullTarget,
        Key::AmmoFutileUntilMs,
        Key::CashOutFutileUntilMs,
        Key::CorpseCampSinceMs,
    ];
}

/// Value stored in a blackboard slot.
#[derive(Debug, Clone, Copy, Default)]
pub enum Value {
    #[default]
    None,
    Handle(UnitHandle),
    U32(u32),
    U64(u64),
    F32(f32),
    Bool(bool),
    /// A 2D point/offset (`x, y`) — a whole planar position in one slot, so an X/Y pair is set,
    /// read, and cleared atomically instead of as two separate keys.
    Vec2(f32, f32),
    /// A 3D world position (`x, y, z`) — a whole destination in one slot, so an X/Y/Z triple is
    /// set, read, and cleared atomically instead of as three separate keys.
    Vec3(f32, f32, f32),
}

/// One scored child a [`UtilitySelector`](crate::engine::bt_nodes::UtilitySelector)
/// recorded while ticking under an active monitor trace.
///
/// The decision rationale for a utility composite: a child's label, the utility
/// score it was ranked by, and whether it is the child the selector ran. Drained
/// after the BT tick into the inspection `BtTraceView`. `bot-debug` builds only.
#[cfg(feature = "bot-debug")]
#[derive(Debug, Clone)]
pub struct UtilityScore {
    /// The child node, as a label.
    pub node: String,
    /// The utility score the selector ranked it by.
    pub score: f32,
    /// Whether this is the child the selector ran (highest-scoring success).
    pub chosen: bool,
}

/// The blackboard itself — a fixed-size array of Values.
#[derive(Debug)]
pub struct Blackboard {
    slots: [Value; BOARD_SIZE],
    /// The pull the bot is making, if any — one typed record instead of loose slots, so a pull's
    /// target, return position, phase, timer and saved pet stance are set and cleared together.
    pub pull: Option<crate::combat::pull::PullState>,
    /// The town behaviours' memory — errands done this visit, a departure in progress, the current
    /// loiter (design D24, [`crate::town_life`]).
    pub town: crate::town_life::TownLifeState,
    /// Getting a group: the dungeon the bot queued for and the meet-up it is part of (design D26,
    /// [`crate::lfg`]). Kept across a map change.
    pub group_finder: crate::lfg::GroupFinderState,
    /// Temporary monitor log lines accumulated during a tick.
    /// Flushed after the BT tick when monitoring is active.
    #[cfg(feature = "bot-debug")]
    monitor_lines: Vec<String>,
    /// Per-child utility scores recorded by `UtilitySelector` nodes during a
    /// tick (only while monitoring is active). Drained after the BT tick.
    #[cfg(feature = "bot-debug")]
    utility_scores: Vec<UtilityScore>,
}

impl Default for Blackboard {
    fn default() -> Self {
        Self {
            slots: [Value::None; BOARD_SIZE],
            pull: None,
            town: crate::town_life::TownLifeState::default(),
            group_finder: crate::lfg::GroupFinderState::default(),
            #[cfg(feature = "bot-debug")]
            monitor_lines: Vec::new(),
            #[cfg(feature = "bot-debug")]
            utility_scores: Vec::new(),
        }
    }
}

impl Blackboard {
    #[must_use]
    pub fn get(&self, key: Key) -> Value {
        self.slots.get(key as usize).copied().unwrap_or(Value::None)
    }

    pub fn set(&mut self, key: Key, value: Value) {
        if let Some(slot) = self.slots.get_mut(key as usize) {
            *slot = value;
        }
    }

    pub fn clear(&mut self, key: Key) {
        if let Some(slot) = self.slots.get_mut(key as usize) {
            *slot = Value::None;
        }
    }

    /// Push a monitor log line (flushed after the BT tick).
    #[cfg(feature = "bot-debug")]
    pub fn push_monitor_line(&mut self, line: String) {
        self.monitor_lines.push(line);
    }

    /// Drain all accumulated monitor lines.
    #[cfg(feature = "bot-debug")]
    pub fn drain_monitor_lines(&mut self) -> std::vec::Drain<'_, String> {
        self.monitor_lines.drain(..)
    }

    /// Record a `UtilitySelector` child's score (flushed after the BT tick).
    #[cfg(feature = "bot-debug")]
    pub fn push_utility_score(&mut self, score: UtilityScore) {
        self.utility_scores.push(score);
    }

    /// Drain all accumulated utility scores.
    #[cfg(feature = "bot-debug")]
    pub fn drain_utility_scores(&mut self) -> std::vec::Drain<'_, UtilityScore> {
        self.utility_scores.drain(..)
    }

    #[must_use]
    pub fn get_u32(&self, key: Key) -> Option<u32> {
        match self.get(key) {
            Value::U32(v) => Some(v),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_u64(&self, key: Key) -> Option<u64> {
        match self.get(key) {
            Value::U64(v) => Some(v),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_f32(&self, key: Key) -> Option<f32> {
        match self.get(key) {
            Value::F32(v) => Some(v),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_bool(&self, key: Key) -> Option<bool> {
        match self.get(key) {
            Value::Bool(v) => Some(v),
            _ => None,
        }
    }

    /// The `(x, y)` planar point stored at `key`, or `None` if the slot is unset / a different type.
    #[must_use]
    pub fn get_vec2(&self, key: Key) -> Option<(f32, f32)> {
        match self.get(key) {
            Value::Vec2(x, y) => Some((x, y)),
            _ => None,
        }
    }

    /// The `(x, y, z)` world position stored at `key`, or `None` if the slot is unset / a different
    /// type.
    #[must_use]
    pub fn get_vec3(&self, key: Key) -> Option<(f32, f32, f32)> {
        match self.get(key) {
            Value::Vec3(x, y, z) => Some((x, y, z)),
            _ => None,
        }
    }

    #[must_use]
    pub fn get_handle(&self, key: Key) -> Option<UnitHandle> {
        match self.get(key) {
            Value::Handle(v) if v != 0 => Some(v),
            _ => None,
        }
    }

    /// Iterate every set (non-[`Value::None`]) slot as `(Key, Value)` for inspection, in
    /// discriminant order. The neutral-string projection of these pairs is what the bot-brain
    /// snapshot's blackboard section carries.
    #[cfg(feature = "bot-debug")]
    pub fn iter_set(&self) -> impl Iterator<Item = (Key, Value)> + '_ {
        Key::ALL
            .iter()
            .copied()
            .filter_map(move |key| match self.get(key) {
                Value::None => None,
                value => Some((key, value)),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_u32() {
        let mut bb = Blackboard::default();
        bb.set(Key::AddCount, Value::U32(3));
        assert_eq!(bb.get_u32(Key::AddCount), Some(3));
    }

    #[cfg(feature = "bot-debug")]
    #[test]
    fn key_all_is_complete_and_ordered() {
        // The inspection walk relies on `ALL[i] as usize == i` and `ALL` covering every key.
        assert_eq!(Key::ALL.len(), BOARD_SIZE);
        for (index, key) in Key::ALL.iter().enumerate() {
            assert_eq!(*key as usize, index);
        }
    }

    #[cfg(feature = "bot-debug")]
    #[test]
    fn iter_set_yields_only_set_slots() {
        let mut bb = Blackboard::default();
        bb.set(Key::AddCount, Value::U32(7));
        bb.set(Key::DeathCount, Value::U32(2));
        let set: Vec<Key> = bb.iter_set().map(|(k, _)| k).collect();
        assert_eq!(set, vec![Key::AddCount, Key::DeathCount]);
    }

    #[test]
    fn roundtrip_vec3() {
        let mut bb = Blackboard::default();
        bb.set(Key::RpgChoreDest, Value::Vec3(1.5, -2.5, 3.0));
        assert_eq!(bb.get_vec3(Key::RpgChoreDest), Some((1.5, -2.5, 3.0)));
        // Wrong-type / unset reads are None, and a clear removes the whole point atomically.
        assert_eq!(bb.get_vec2(Key::RpgChoreDest), None);
        assert_eq!(bb.get_f32(Key::RpgChoreDest), None);
        bb.clear(Key::RpgChoreDest);
        assert_eq!(bb.get_vec3(Key::RpgChoreDest), None);
    }

    #[test]
    fn roundtrip_vec2() {
        let mut bb = Blackboard::default();
        bb.set(Key::ChaosOffset, Value::Vec2(0.25, -0.75));
        assert_eq!(bb.get_vec2(Key::ChaosOffset), Some((0.25, -0.75)));
        assert_eq!(bb.get_vec3(Key::ChaosOffset), None);
    }

    #[test]
    fn roundtrip_handle() {
        let mut bb = Blackboard::default();
        let h: UnitHandle = 0xDEAD_BEEF_0000_0001;
        bb.set(Key::LastAttackTarget, Value::Handle(h));
        assert_eq!(bb.get_handle(Key::LastAttackTarget), Some(h));
    }

    #[test]
    fn zero_handle_returns_none() {
        let mut bb = Blackboard::default();
        bb.set(Key::LastAttackTarget, Value::Handle(0));
        assert_eq!(bb.get_handle(Key::LastAttackTarget), None);
    }

    #[test]
    fn clear_resets_to_none() {
        let mut bb = Blackboard::default();
        bb.set(Key::AddCount, Value::U32(5));
        bb.clear(Key::AddCount);
        assert!(matches!(bb.get(Key::AddCount), Value::None));
    }
}
