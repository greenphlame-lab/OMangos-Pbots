//! The interpreter proper: `Bt::tick_node`, one arm per variant, and the condition evaluators it
//! uses (`ok`, `eval_cmp`, `check_setting`, …). Each leaf arm calls its `tick_*` function in the leaf's
//! topic module (re-exported by `bt.rs`).

use super::cast::form_forbids_cast;
use super::guards::tick_combat_leash;
use super::guards::tick_out_of_free_move_range;
use super::guards::tick_should_flee;
// Clippy exempts test modules from `wildcard_imports`, so it fires in the library build only.
#[cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "the interpreter dispatches to every leaf module's tick fn, re-exported by bt.rs"
    )
)]
use super::*;

impl<W: World + 'static> Bt<W> {
    /// Run this node's logic (the interpreter proper). [`BtNode::tick`] wraps it with the decision
    /// trace when the bot is traced (`bot-debug` builds).
    #[expect(clippy::too_many_lines)] // central BT interpreter, one arm per Bt node variant.
    pub(super) fn tick_node(&self, ctx: &mut TickContext<'_, W>) -> BtResult {
        let result = match self {
            // ── Compositors ──────────────────────────────────────────────
            // Without `bot-debug` there is no monitor trace to keep: the plain sequence.
            #[cfg(not(feature = "bot-debug"))]
            Bt::Seq(children) => {
                for child in children {
                    match child.tick(ctx) {
                        BtResult::Success => {}
                        other => return other,
                    }
                }
                return BtResult::Success;
            }
            #[cfg(feature = "bot-debug")]
            Bt::Seq(children) => {
                let mut last_i = 0;
                let mut res = BtResult::Success;
                // Snapshot each child's trace so earlier children's paths
                // aren't overwritten when a later child's Sel clears the
                // trace.  Only collected when monitor tracing is active.
                let mut child_traces: Vec<Vec<String>> = Vec::new();
                for (i, child) in children.iter().enumerate() {
                    last_i = i;
                    match child.tick(ctx) {
                        BtResult::Success => {
                            if let Some(ref trace) = ctx.monitor_trace {
                                let snapshot = trace.borrow().clone();
                                child_traces.push(snapshot);
                            }
                        }
                        other => {
                            if let Some(ref trace) = ctx.monitor_trace {
                                let snapshot = trace.borrow().clone();
                                child_traces.push(snapshot);
                            }
                            res = other;
                            break;
                        }
                    }
                }
                if let Some(ref trace) = ctx.monitor_trace
                    && res != BtResult::Failure
                {
                    // Reconstruct a combined trace showing all children.
                    // Format: "Seq[last] > child_trace" for the last
                    // child, with earlier children appended as
                    // " || Seq[i] > ..." segments.
                    let mut combined = Vec::new();
                    combined.push(format!("Seq[{last_i}]"));
                    if let Some(last) = child_traces.last() {
                        combined.extend(last.iter().cloned());
                    }
                    // Prepend earlier children's traces so the primary
                    // action (Seq[0]) is visible.
                    if child_traces.len() > 1 {
                        for (ci, ct) in child_traces.iter().enumerate() {
                            if ci == child_traces.len() - 1 {
                                break;
                            }
                            let child_path = if ct.is_empty() {
                                String::from("(empty)")
                            } else {
                                ct.join(" > ")
                            };
                            combined.push(format!("|| Seq[{ci}]={child_path}"));
                        }
                    }
                    *trace.borrow_mut() = combined;
                }
                return res;
            }
            // Without `bot-debug` there is no monitor trace to keep: the plain selector.
            #[cfg(not(feature = "bot-debug"))]
            Bt::Sel(children) => {
                for child in children {
                    match child.tick(ctx) {
                        BtResult::Failure => {}
                        other => return other,
                    }
                }
                return BtResult::Failure;
            }
            #[cfg(feature = "bot-debug")]
            Bt::Sel(children) => {
                for (i, child) in children.iter().enumerate() {
                    // Clear trace before each child so failed branches
                    // don't leave stale entries.
                    if let Some(ref trace) = ctx.monitor_trace {
                        trace.borrow_mut().clear();
                    }
                    match child.tick(ctx) {
                        BtResult::Failure => {}
                        other => {
                            if let Some(ref trace) = ctx.monitor_trace {
                                trace.borrow_mut().insert(0, format!("Sel[{i}]"));
                            }
                            return other;
                        }
                    }
                }
                return BtResult::Failure;
            }
            Bt::Not(child) => {
                let r = match child.tick(ctx) {
                    BtResult::Success => BtResult::Failure,
                    BtResult::Failure => BtResult::Success,
                    other @ BtResult::Running => other,
                };
                #[cfg(feature = "bot-debug")]
                if let Some(ref trace) = ctx.monitor_trace
                    && r != BtResult::Failure
                {
                    trace.borrow_mut().insert(0, "Not".to_string());
                }
                return r;
            }
            Bt::Optional(child) => {
                let _ = child.tick(ctx);
                // Always succeed so parent Seq continues.
                #[cfg(feature = "bot-debug")]
                if let Some(ref trace) = ctx.monitor_trace {
                    trace.borrow_mut().insert(0, "Optional".to_string());
                }
                return BtResult::Success;
            }
            Bt::Named(_, child) => return child.tick(ctx),
            Bt::MoveClass(class, child) => {
                let prev = ctx.interface.movement_set_class(*class);
                let result = child.tick(ctx);
                ctx.interface.movement_set_class(prev);
                return result;
            }
            Bt::Throttle {
                key,
                interval_ms,
                child,
            } => {
                let now = ctx.server_time_ms;
                // Running-transparency: if the child is already in a Running
                // phase (previous tick returned Running), bypass the cooldown
                // check and tick it again so the in-progress action can
                // continue. Otherwise a long-running move_to would be
                // interrupted by the throttle returning Failure, causing the
                // parent `Sel` to fall through to a sibling arm
                // (e.g. `StopMoving`) and halt the bot mid-movement.
                if !ctx.throttles.is_running(*key) {
                    let last = ctx.throttles.last_fire(*key);
                    if now.saturating_sub(last) < *interval_ms {
                        return BtResult::Failure;
                    }
                }
                let result = child.tick(ctx);
                match result {
                    BtResult::Running => {
                        ctx.throttles.mark_fired(*key, now);
                        ctx.throttles.set_running(*key, true);
                    }
                    BtResult::Success => {
                        ctx.throttles.mark_fired(*key, now);
                        ctx.throttles.set_running(*key, false);
                    }
                    BtResult::Failure => {
                        ctx.throttles.set_running(*key, false);
                    }
                }
                #[cfg(feature = "bot-debug")]
                if let Some(ref trace) = ctx.monitor_trace
                    && result != BtResult::Failure
                {
                    trace.borrow_mut().insert(0, "Throttle".to_string());
                }
                return result;
            }

            // ── Conditions — encounter ───────────────────────────────────
            Bt::Aura { unit, key, pred } => {
                let target = match unit {
                    AuraUnit::Self_ => Some(ctx.bot_handle),
                    AuraUnit::Target => ctx.current_target(),
                };
                let Some(t) = target else {
                    return BtResult::Failure;
                };
                let result = match (key, pred) {
                    (AuraKey::Spell(id), AuraPred::Present) => ctx.interface.has_aura(t, *id),
                    (AuraKey::Spell(id), AuraPred::Missing) => !ctx.interface.has_aura(t, *id),
                    (AuraKey::Spell(id), AuraPred::StacksBelow(max)) => ctx
                        .interface
                        .get_aura(t, *id)
                        .is_none_or(|a| a.stacks < *max),
                    (AuraKey::AnyRank(ranks), AuraPred::Present) => {
                        crate::engine::aura_helpers::has_any_rank(ctx.interface, t, ranks)
                    }
                    (AuraKey::AnyRank(ranks), AuraPred::Missing) => {
                        !crate::engine::aura_helpers::has_any_rank(ctx.interface, t, ranks)
                    }
                    (AuraKey::AnyRank(_), AuraPred::StacksBelow(_)) => false,
                };
                ok(result)
            }
            Bt::KnowsSpell(spell) | Bt::HasRecipe(spell) => ok(ctx.interface.knows_spell(*spell)),
            Bt::TargetIsCasting => ok(ctx
                .current_target()
                .is_some_and(|t| ctx.interface.unit_is_casting(t))),
            Bt::IsClass(class) => ok(ctx.class == *class),
            Bt::IsTank => ok(ctx.is_tank()),
            Bt::IsRanged => ok(ctx.is_ranged_or_healer()),
            Bt::IsMeleeDps => ok(!ctx.is_ranged_or_healer() && !ctx.is_tank()),
            Bt::GroupMembersBelow(count, threshold) => {
                ok(count_group_members_below(ctx, *threshold) >= *count)
            }

            // ── Conditions — general ─────────────────────────────────────
            Bt::Noop => BtResult::Success,
            Bt::InCombat => ok(ctx.in_combat()),
            Bt::IsCasting => ok(ctx.self_is_casting() || ctx.self_is_channeling()),
            Bt::TargetInLos => ok(ctx
                .current_target()
                .is_some_and(|t| ctx.interface.has_los(t))),
            Bt::InInstance => ok(ctx.in_instance()),
            Bt::InCombatFsm => ok(ctx.active_fsm == crate::engine::macro_fsm::ActiveFsm::Combat),
            Bt::ServesHumanGroup => {
                ok(ctx.settings.kit == crate::bot::settings::KitContext::HumanGroup)
            }
            Bt::Recovering => ok(ctx
                .blackboard
                .get_u64(crate::engine::blackboard::Key::RecoverActiveMs)
                .is_some_and(|stamp| {
                    ctx.server_time_ms.saturating_sub(stamp) < RECOVERING_FRESH_MS
                })),

            Bt::IsAlive => ok(ctx.self_is_alive()),
            Bt::IsGhost => ok(ctx.self_is_ghost()),
            Bt::OnTaxi => ok(ctx.self_on_taxi()),
            Bt::IsMounted => ok(ctx.interface.is_mounted()),
            Bt::IsIndoor => ok(ctx.interface.is_indoor()),
            Bt::IsMoving => ok(ctx.self_is_moving()),
            Bt::ModeIs(mode) => ok(ctx.settings.mode == *mode),
            // True if *any* of the four per-state strategy engines has
            // this flag set. Typed filters (`@nc=`, `@co=`, `@react=`,
            // `@dead=`) key on a specific slot via the chat-filter layer;
            // `StrategyEnabled` is the cross-state runtime gate used by
            // mode dispatch and subtrees that do not care which engine
            // owns the flag.
            Bt::StrategyEnabled(flags) => ok(ctx.settings.strategies.has_any(*flags)),
            Bt::ReactivityIs(r) => ok(ctx.settings.reactivity == *r),
            Bt::UsesMana => ok(ctx.self_power_type() == 0),
            Bt::Cmp(res, op) => ok(eval_cmp(ctx, *res, *op)),
            Bt::IsBehindTarget => ok(ctx
                .current_target()
                .is_some_and(|t| ctx.interface.bot_is_behind(t))),
            Bt::MainHandIs(wt) => {
                ok(ctx.interface.bot_equipped_weapon_subclass(0) == wt.subclass())
            }
            Bt::OffHandIs(wt) => ok(ctx.interface.bot_equipped_weapon_subclass(1) == wt.subclass()),
            Bt::RangedIs(wt) => ok(ctx.interface.bot_equipped_weapon_subclass(2) == wt.subclass()),
            Bt::InShapeshift(form) => ok(ctx.self_shapeshift_form() == *form),
            // ITEM_ID_SOUL_SHARD = 6265 (classic through wotlk).
            Bt::SoulShardsAtLeast(n) => {
                ok(ctx.interface.bot_item_count(ItemId(6265)) >= u32::from(*n))
            }
            Bt::HasTotem(slot) => {
                ok((ctx.interface.bot_active_totem_mask() & (1u8 << (*slot & 3))) != 0)
            }
            Bt::MainHandEnchanted => ok(ctx.interface.bot_weapon_enchanted(0)),
            Bt::OffHandEnchanted => ok(ctx.interface.bot_weapon_enchanted(1)),
            Bt::RunesReady(n) => {
                ok(ctx.interface.bot_runes_ready_mask().count_ones() >= u32::from(*n))
            }
            Bt::SettingEnabled(s) => ok(check_setting(ctx, *s)),
            Bt::HasFocusTarget => ok(ctx.settings.focus_target.is_some()),
            Bt::HasCommandedFocus => {
                ok(ctx.settings.focus_commanded && ctx.settings.focus_target.is_some())
            }
            Bt::HasTankFocusTarget => ok(tick_has_tank_focus_target(ctx)),
            Bt::HasProtectTarget => ok(ctx.settings.protect_target.is_some()),
            Bt::HasAttackers => ok(!ctx.attackers.is_empty()),
            Bt::HasNearby => ok(!ctx.nearby.is_empty()),
            Bt::HasTravelDest => {
                use crate::engine::blackboard::Key;
                ok(ctx.blackboard.get_vec3(Key::TravelDest).is_some())
            }
            Bt::HasSellableItems => ok(ctx.interface.has_sellable_items()),
            Bt::DurabilityBelow(pct) => ok(ctx.interface.get_durability_pct() < *pct),
            Bt::LowestItemDurabilityBelow(pct) => {
                ok(f32::from(ctx.interface.bot_lowest_item_durability_pct()) / 100.0 < *pct)
            }
            Bt::TargetCastingInterruptible => ok(ctx
                .current_target()
                .is_some_and(|t| ctx.interface.is_casting_interruptible(t))),
            Bt::PullingAggro => ok(tick_pulling_aggro(ctx)),
            Bt::LoseAggro => ok(tick_lose_aggro(ctx)),
            Bt::TargetOfAttacker => ok(tick_target_of_attacker(ctx)),
            Bt::HighThreat => ok(tick_high_threat(ctx)),
            Bt::IsPetClass => ok(matches!(
                ctx.class,
                PlayerClass::Hunter | PlayerClass::Warlock
            )),
            Bt::HasPet => ok(ctx.interface.has_pet()),
            Bt::PetAlive => ok(ctx.interface.pet_is_alive()),
            Bt::PetHealthBelow(pct) => ok(ctx.interface.pet_health_pct() < *pct),
            // PlayerBots' `PetIsHappyValue` feeds whenever the pet is below the Happy
            // band (`pet_happiness()` returns 3 only when Happy), not only when
            // it is Unhappy. upstream: StatsValues.cpp `PetIsHappyValue`.
            Bt::PetUnhappy => ok(ctx.interface.pet_happiness() < 3),
            Bt::ShouldEngage => {
                let result = match ctx.settings.reactivity {
                    // Passive: only attack on explicit command (focus_target).
                    Reactivity::Passive => false,
                    // Defensive: only fight back when the bot itself is attacked.
                    Reactivity::Defensive => !ctx.attackers.is_empty(),
                    // Aggressive: attack anything nearby — seek out hostiles
                    // even if nothing is hitting the bot yet.
                    Reactivity::Aggressive => !ctx.attackers.is_empty() || !ctx.nearby.is_empty(),
                };
                if !result {
                    ctx.monitor(format_args!(
                        "ENGAGE: ShouldEngage=false react={:?} attackers={} nearby={}",
                        ctx.settings.reactivity,
                        ctx.attackers.len(),
                        ctx.nearby.len(),
                    ));
                }
                ok(result)
            }
            Bt::EnemyPlayerNear => ok(has_nearby_enemy_player(ctx)),
            Bt::AttackEnemyPlayer => tick_attack_enemy_player(ctx),
            Bt::TargetCastingSpell(spell) => ok(ctx.current_target().is_some_and(|t| {
                ctx.interface.unit_is_casting(t)
                    && ctx.interface.unit_casting_spell_id(t) == spell.raw()
            })),
            Bt::RandomChance(pct) => ok(eval_random_chance(ctx, *pct)),
            Bt::InZone(zone) => ok(ctx.zone_id() == *zone),
            Bt::InMap(map) => ok(ctx.self_pos().map_id == *map),
            Bt::RtiAssistTargetValid => {
                let icon = ctx.settings.preferred_rti_icon.unwrap_or(7);
                ok((icon as usize) < 8 && ctx.raid_target_icon(icon) != 0)
            }
            Bt::RtiCcTargetValid => {
                let icon = ctx.settings.preferred_cc_rti_icon.unwrap_or(5);
                ok((icon as usize) < 8 && ctx.raid_target_icon(icon) != 0)
            }
            Bt::PartyNoTank => ok(ctx.group_size() > 0 && ctx.group_tank().is_none()),
            Bt::PartyNoHealer => {
                ok(ctx.group_size() > 0 && ctx.interface.group_get_healer().is_none())
            }
            Bt::MasterIsMounted => match ctx.master_guid {
                Some(m) if m != 0 => ok(ctx.interface.unit_is_mounted(m)),
                _ => BtResult::Failure,
            },
            Bt::InLosOfMaster => match ctx.master_guid {
                Some(m) if m != 0 => ok(ctx.interface.has_los(m)),
                _ => BtResult::Failure,
            },
            Bt::InReactRangeOfMaster => match ctx.master_guid {
                Some(m) if m != 0 => {
                    ok(ctx.interface.unit_distance(m) <= crate::config::get().react_distance)
                }
                _ => BtResult::Failure,
            },
            Bt::IsFollowingMaster => ok(ctx.settings.mode == BehaviorMode::Follow
                && ctx.master_guid.is_some_and(|m| m != 0)),
            Bt::HasMaster => ok(ctx.master_guid.is_some_and(|m| m != 0)),
            Bt::HasOtherMaster => ok(ctx
                .master_guid
                .is_some_and(|m| m != 0 && m != ctx.bot_handle)),
            Bt::PurposeIsTown => ok(crate::bot::purpose::Purpose::from_u32(
                ctx.blackboard
                    .get_u32(crate::engine::blackboard::Key::BotPurpose)
                    .unwrap_or(0),
            ) == crate::bot::purpose::Purpose::Town),
            Bt::IsFollowingTank => {
                if ctx.settings.mode != BehaviorMode::Follow {
                    return BtResult::Failure;
                }
                match ctx.group_tank() {
                    Some(t) if t != ctx.bot_handle => BtResult::Success,
                    _ => BtResult::Failure,
                }
            }
            Bt::HasProtectTargetDamaged => {
                let Some(t) = ctx.settings.protect_target else {
                    return BtResult::Failure;
                };
                ok(ctx.interface.unit_is_alive(t)
                    && ctx.interface.unit_max_health(t) > 0
                    && ctx.interface.unit_health(t) < ctx.interface.unit_max_health(t))
            }

            Bt::TargetIsPlayer => match ctx.current_target() {
                Some(t) => ok(ctx.interface.unit_kind(t) == 1),
                None => BtResult::Failure,
            },
            Bt::TargetIsPet => match ctx.current_target() {
                Some(t) => ok(ctx.interface.unit_kind(t) == 2),
                None => BtResult::Failure,
            },
            Bt::TargetIsCritter => match ctx.current_target() {
                Some(t) => ok(ctx.interface.unit_kind(t) == 3),
                None => BtResult::Failure,
            },

            // ── Conditions ─────────────────────────────────────
            Bt::PartyMemberNeedsDispel(school) => ok(ctx
                .interface
                .find_dispellable_target(school.mask())
                .is_some()),
            Bt::PartyMemberNeedsRes => ok(ctx.interface.find_dead_party_member().is_some()),
            Bt::PartyMemberNeedsHeal(threshold) => {
                ok(crate::combat::targeting::find_heal_target(ctx, *threshold).is_some())
            }
            Bt::HasBuffPotionAvailable => ok(ctx.interface.find_potion_in_bags(0).0 != 0),
            Bt::PotionCooldownReady => ok(ctx.interface.potion_cooldown_ready()),

            // ── Conditions — 11d ─────────────────────────────────────
            Bt::PvpFlagged => ok(ctx.interface.is_pvp_flagged()),
            Bt::InDuel => ok(ctx.interface.duel_state() == 2),
            Bt::DuelRequested => ok(ctx.interface.duel_state() == 1),
            Bt::RepWithFactionBelow(faction, rank) => {
                let current = ctx.interface.reputation_rank(*faction);
                // 255 is the "faction id not in DBC" sentinel — treat
                // as "no data", which means the threshold can't be
                // evaluated and we report Failure (avoid triggering
                // a grind for a non-existent faction).
                ok(current != 255 && current < rank.raw())
            }

            // ── Conditions — 11e ─────────────────────────────────────
            Bt::ItemInBagsCount(item, n) => ok(ctx.interface.bot_item_count(*item) >= *n),
            Bt::QuestInLogActive(quest_id) => ok(ctx
                .interface
                .get_quest_log()
                .iter()
                .any(|q| q.quest_id == *quest_id)),
            Bt::QuestInLogComplete(quest_id) => ok(ctx
                .interface
                .get_quest_log()
                .iter()
                .any(|q| q.quest_id == *quest_id && q.complete)),

            Bt::ShouldFlee => tick_should_flee(ctx),
            // `AiPlayerbot.FleeingEnabled` off: no bot runs from a fight. upstream:
            // `MovementAction::Flee` (`if (!sPlayerbotAIConfig.fleeingEnabled) return false;`).
            Bt::FleeFromCombat if !crate::config::get().fleeing_enabled => BtResult::Failure,
            Bt::FleeFromCombat => classified(ctx, MoveClass::Flee, |c| {
                let radius = crate::config::get().flee_distance;
                move_to_safe(c, radius)
            }),
            Bt::CombatLeash => tick_combat_leash(ctx),
            Bt::OutOfFreeMoveRange => tick_out_of_free_move_range(ctx),
            Bt::CoordinatorHold => tick_coordinator_hold(ctx),
            Bt::CoordinatorCc => tick_coordinator_cc(ctx),
            Bt::AttackReleasedCc => tick_attack_released_cc(ctx),
            Bt::HoldBehindTank => tick_hold_behind_tank(ctx),
            Bt::LeadTheWay => tick_lead_the_way(ctx),
            Bt::DungeonDeathOrder => tick_dungeon_death_order(ctx),
            Bt::RunBackToCorpse => super::death::tick_run_back_to_corpse(ctx),

            // ── Movement — encounter ─────────────────────────────────────
            Bt::UseEmergencyPotion => tick_use_emergency_potion(ctx),
            Bt::EquipBetterBags => {
                if ctx.interface.equip_better_bags() {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::RegisterGoHazards(entry, radius, duration_ms) => {
                tick_register_go_hazards(ctx, *entry, *radius, *duration_ms)
            }
            Bt::MoveAwayFromHazard => classified(ctx, MoveClass::Flee, tick_move_away_from_hazard),
            Bt::FleeToSafe(radius) => {
                classified(ctx, MoveClass::Flee, |c| move_to_safe(c, *radius))
            }
            Bt::MoveAwayFromRaid(dist) => {
                classified(ctx, MoveClass::Flee, |c| move_to_safe(c, *dist))
            }
            Bt::MoveOutOfContact => {
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                // Only inside the target's model counts as "in contact"; at the edge or beyond,
                // leave positioning to the normal melee stick. upstream: `InsideTargetValue`
                // (`dist < ObjectBoundingRadius`).
                let radius = ctx.interface.unit_bounding_radius(target);
                let dist = ctx.interface.unit_distance(target);
                if radius <= 0.0 || dist >= radius {
                    return BtResult::Failure;
                }
                // The node is `MoveOutOfContact` — the *action* is stepping out, so the line names
                // the state that triggered it (clipped inside the model) and the step it takes.
                // It used to read "out of contact", which asserted the opposite of the branch it
                // sits in: this arm is only reached when `dist < radius`, i.e. the bot is INSIDE
                // the target, and every reader of a movement log had to know the node's name to
                // tell that the numbers were not inverted.
                ctx.monitor(format_args!(
                    "MOVE: inside target model (dist={dist:.1}y < radius={radius:.1}y) -> step to edge",
                ));
                // Step to the model edge so the bot stands at the mob, not inside it.
                match retreat_dest(ctx, target, radius) {
                    Some((x, y, z)) if ctx.interface.move_to(x, y, z) => BtResult::Running,
                    _ => BtResult::Failure,
                }
            }
            Bt::MaintainRange(min_range) => {
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                let dist = ctx.interface.unit_distance(target);
                if dist >= *min_range {
                    return BtResult::Failure;
                }
                ctx.monitor(format_args!(
                    "MOVE: MaintainRange({min_range}) dist={dist:.1}y -> retreat",
                ));
                // Retreat to min_range + 8 so the bot gets well clear of the
                // threshold before the mob can close the gap again. Without
                // this buffer, the bot and mob jitter at the threshold.
                match retreat_dest(ctx, target, *min_range + 8.0) {
                    Some((x, y, z)) if ctx.interface.move_to(x, y, z) => BtResult::Running,
                    _ => move_to_safe(ctx, *min_range * 2.0),
                }
            }
            Bt::MaintainRangeBand(min_range, max_range) => {
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                let dist = ctx.interface.unit_distance(target);
                if dist >= *min_range && dist <= *max_range {
                    return BtResult::Failure;
                }
                if dist < *min_range {
                    ctx.monitor(format_args!(
                        "MOVE: RangeBand({min_range}-{max_range}) dist={dist:.1}y -> retreat",
                    ));
                    match retreat_dest(ctx, target, *min_range + 2.0) {
                        Some((x, y, z)) if ctx.interface.move_to(x, y, z) => BtResult::Running,
                        _ => move_to_safe(ctx, *min_range * 2.0),
                    }
                } else {
                    // Too far — approach to max_range.
                    ctx.monitor(format_args!(
                        "MOVE: RangeBand({min_range}-{max_range}) dist={dist:.1}y -> approach",
                    ));
                    let bot = ctx.self_pos();
                    let dx = bot.x - ctx.interface.unit_position(target).x;
                    let dy = bot.y - ctx.interface.unit_position(target).y;
                    let len_sq = dx * dx + dy * dy;
                    let desired = *max_range - 2.0;
                    if len_sq < 0.000_1 {
                        return BtResult::Failure;
                    }
                    let inv = desired / len_sq.sqrt();
                    let target_pos = ctx.interface.unit_position(target);
                    if ctx.interface.move_to(
                        target_pos.x + dx * inv,
                        target_pos.y + dy * inv,
                        bot.z,
                    ) {
                        BtResult::Running
                    } else {
                        BtResult::Failure
                    }
                }
            }
            Bt::MoveBehind(distance) => {
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                // A target fighting the bot (a mob whose victim it is, a player who has it
                // selected) turns to face it wherever it stands: there is no behind to reach. Fall
                // through to the front stick and the facing turn, or the bot chases a spot that
                // keeps moving with it and never swings — the live death: a solo level-7 rogue stood
                // three minutes on a Kobold Worker at 47%, "moving: combat chase … at 2y", and
                // died without landing a hit. upstream: classic/src/modules/PlayerBots/playerbot/
                // strategy/actions/MovementActions.cpp `SetBehindTargetAction::isPossible`.
                if ctx.interface.unit_current_target(target) == ctx.bot_handle {
                    return BtResult::Failure;
                }
                // Already behind and within melee range — nothing to do.
                if ctx.interface.bot_is_behind(target) && ctx.interface.unit_distance(target) <= 5.0
                {
                    return BtResult::Failure;
                }
                // Validate the behind position is reachable via navmesh before
                // issuing chase with PI angle. In tight dungeon geometry (e.g.
                // Molten Core corridors) the point behind the target can be
                // inside a wall, causing MoveChase to walk through geometry.
                let behind = ctx.interface.get_behind_position(target, *distance);
                if ctx.interface.can_pathfind_to(behind.x, behind.y, behind.z)
                    && ctx.interface.chase(target, *distance, std::f32::consts::PI)
                {
                    return BtResult::Running;
                }
                // Behind unreachable — fall back to front approach so the bot
                // still closes to melee range instead of walking through walls.
                if ctx.interface.chase(target, *distance, 0.0) {
                    BtResult::Running
                } else {
                    BtResult::Failure
                }
            }
            Bt::MoveToFlank(distance) => {
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                // Already on the flank and within melee range — out of both the
                // front cleave/breath cone and the rear tail-sweep arc; let the
                // rotation run.
                if ctx.interface.bot_is_at_flank(target)
                    && ctx.interface.unit_distance(target) <= 5.0
                {
                    return BtResult::Failure;
                }
                // Chase to the boss's side (PI/2 from its facing). All melee
                // stack on one consistent flank rather than splitting front/
                // back, keeping them clear of both danger arcs and the tank.
                if ctx
                    .interface
                    .chase(target, *distance, std::f32::consts::FRAC_PI_2)
                {
                    BtResult::Running
                } else {
                    BtResult::Failure
                }
            }
            Bt::HoldPosition | Bt::StopMoving => {
                ctx.interface.stop_moving();
                BtResult::Success
            }
            Bt::MoveToSafeZone => classified(ctx, MoveClass::Flee, |ctx| {
                // Encounter FSMs own the coordinate tables — Heigan's four
                // stripes, Thaddius's polarity sides, etc. The BT asks the
                // current encounter for the destination; failing that, fall
                // back to a generic pathfinder safe position.
                if let Some(enc) = ctx.encounter
                    && let Some((x, y, z)) = enc.safe_zone_position()
                {
                    return if ctx.interface.move_to(x, y, z) {
                        BtResult::Running
                    } else {
                        BtResult::Failure
                    };
                }
                move_to_safe(ctx, 10.0)
            }),

            // ── Movement — world ─────────────────────────────────────────
            Bt::Follow => classified(ctx, MoveClass::Follow, tick_follow),
            Bt::GuardReturn => tick_guard_return(ctx),

            // ── Combat — encounter ───────────────────────────────────────
            Bt::CancelSelfAura(spell) => {
                ctx.interface.remove_aura(*spell);
                let name = ctx.spell_name(*spell);
                ctx.monitor(format_args!("CANCEL {name}({})", spell.raw()));
                BtResult::Success
            }
            Bt::CastOnSelf(spell) => cast(ctx, *spell, ctx.bot_handle),
            Bt::CastOnTarget(spell) => match ctx.current_target() {
                Some(t) => cast(ctx, *spell, t),
                None => ctx.fail_why("no target"),
            },
            Bt::CastAoEOnTarget(spell) => match ctx.current_target() {
                Some(t) => {
                    // upstream ThreatMultiplier: an AoE-typed action's relevance is zeroed when the
                    // bot already holds ≥50% AoE threat in a group (under the `threat` strategy), so
                    // the Sel falls through to a single-target cast instead of ripping the pack.
                    if aoe_threat_suppressed(ctx) {
                        return BtResult::Failure;
                    }
                    if ctx.self_is_casting() || ctx.self_is_channeling() {
                        return BtResult::Failure;
                    }
                    if ctx.gcd_active() {
                        return BtResult::Failure;
                    }
                    if ctx.timers.spell_on_cooldown(*spell, ctx.server_time_ms) {
                        return BtResult::Failure;
                    }
                    // Same form/stance gate the single-target `cast` applies — a ground-targeted
                    // ability is refused out of its form exactly the same way.
                    if form_forbids_cast(ctx, *spell) {
                        return BtResult::Failure;
                    }
                    // Same authoritative readiness gate the single-target `cast` applies: under the
                    // read-only decide phase `cast_spell_pos` only records an intent and answers
                    // `true`, so nothing else here would stop a ground-targeted ability on cooldown
                    // (Blizzard, Rain of Fire, Consecration) from being re-picked every tick.
                    // upstream: classic/src/game/Entities/Object.cpp `WorldObject::IsSpellReady`.
                    if !ctx.interface.can_cast(*spell, ctx.bot_handle) {
                        return BtResult::Failure;
                    }
                    // The cast's own CheckRange measures the ground point (range, line of sight),
                    // and the decide phase answers `true` for any intent, so an out-of-range or
                    // unseen point would be re-picked and refused every tick while the bot never
                    // closes in. upstream: `PlayerbotAI::CanCastSpell(spellid, x, y, z, …)` runs
                    // CheckCast at the destination and treats `SPELL_FAILED_OUT_OF_RANGE` as no.
                    if ctx.interface.unit_distance(t) > ctx.interface.spell_max_range(*spell) {
                        return ctx.fail_why(format_args!("ground point 0x{t:X} out of range"));
                    }
                    if !ctx.interface.has_los(t) {
                        return ctx
                            .fail_why(format_args!("no line of sight to ground point 0x{t:X}"));
                    }
                    if ctx.interface.cast_spell_pos(
                        *spell,
                        ctx.interface.unit_position(t).x,
                        ctx.interface.unit_position(t).y,
                        ctx.interface.unit_position(t).z,
                    ) {
                        ctx.note_spell_cast(*spell);
                        let name = ctx.spell_name(*spell);
                        ctx.monitor(format_args!(
                            "CAST AoE {name}({}) at target pos",
                            spell.raw()
                        ));
                        BtResult::Success
                    } else {
                        BtResult::Failure
                    }
                }
                None => BtResult::Failure,
            },
            Bt::HealLowest(spell, threshold) => {
                match crate::combat::targeting::find_heal_target(ctx, *threshold) {
                    Some(t) if heal_already_on(ctx, *spell, t) => BtResult::Failure,
                    Some(t) if let Some(reaching) = reach_to_heal(ctx, *spell, t) => reaching,
                    Some(t) => {
                        // Claim the heal target for 3s (typical cast time + margin).
                        // If another healer beat us, skip — find_heal_target already
                        // filters claimed targets, but this handles the race window.
                        ctx.try_claim_heal(t, 3000);
                        cast(ctx, *spell, t)
                    }
                    None => BtResult::Failure,
                }
            }
            Bt::HealInjuredParty(spell, threshold) => {
                match crate::combat::targeting::find_injured_party_member(ctx, *threshold) {
                    Some(t) if heal_already_on(ctx, *spell, t) => BtResult::Failure,
                    Some(t) if let Some(reaching) = reach_to_heal(ctx, *spell, t) => reaching,
                    Some(t) => {
                        ctx.try_claim_heal(t, 3000);
                        cast(ctx, *spell, t)
                    }
                    None => BtResult::Failure,
                }
            }
            Bt::StickToTarget(range) => {
                // No `is_casting` guard — the server handles pausing
                // MoveChase during cast-time spells. Instant melee
                // abilities don't prevent movement, and we need the bot
                // to always be tracking its target.
                if ctx.settings.mode == BehaviorMode::Stay {
                    return BtResult::Failure;
                }
                let Some(target) = ctx.current_target() else {
                    ctx.monitor(format_args!(
                        "MOVE: StickToTarget({range}) FAIL (no target)"
                    ));
                    return BtResult::Failure;
                };
                let dist = ctx.interface.unit_distance(target);
                if dist <= *range {
                    return BtResult::Failure;
                }
                ctx.monitor(format_args!(
                    "MOVE: StickToTarget({range}) dist={dist:.1}y -> chase 0x{target:X}",
                ));
                if ctx.interface.chase(target, *range, 0.0) {
                    BtResult::Running
                } else {
                    BtResult::Failure
                }
            }
            Bt::AttackNearest => {
                let by_distance = |a: &UnitHandle, b: &UnitHandle| {
                    ctx.interface
                        .unit_distance(*a)
                        .partial_cmp(&ctx.interface.unit_distance(*b))
                        .unwrap_or(std::cmp::Ordering::Equal)
                };
                // Prefer whatever is already hitting the bot (fight back). An attacker still has to
                // pass `can_attack`: the attacker set remembers a recent hit for a few seconds, so a
                // mob that clawed the bot and was then sheeped / sapped is still in it, and picking
                // it would break the CC. If nothing is on the bot, seek out the nearest unit in
                // sight — `nearby` is the hostile scan, and `is_attackable` additionally drops
                // critters, CC'd units and any neutral not yet fighting the group.
                let pick = ctx
                    .attackers
                    .iter()
                    .copied()
                    .filter(|&u| u != 0 && ctx.interface.can_attack(u))
                    .min_by(by_distance)
                    .or_else(|| {
                        ctx.nearby
                            .iter()
                            .copied()
                            .filter(|&u| {
                                u != 0
                                    && ctx.interface.unit_is_alive(u)
                                    && ctx.interface.is_attackable(u)
                            })
                            .min_by(by_distance)
                    });
                match pick {
                    Some(unit) if ctx.current_target() == Some(unit) => {
                        ctx.pending_target.set(Some(unit));
                        BtResult::Success
                    }
                    Some(unit) if ctx.attack(unit) => BtResult::Success,
                    _ => BtResult::Failure,
                }
            }
            Bt::AttackLeastHp => tick_attack_least_hp(ctx),
            Bt::ConjureManaGem => tick_conjure_mana_gem(ctx),
            Bt::UseManaGem => tick_use_mana_gem(ctx),
            Bt::GiveConjured(food) => tick_give_conjured(ctx, *food),
            Bt::ConjureForParty(food) => tick_conjure_for_party(ctx, *food),
            Bt::CreateSoulstone => tick_create_soulstone(ctx),
            Bt::SoulstoneAlly => tick_soulstone_ally(ctx),
            Bt::FearWardParty => tick_fear_ward_party(ctx),
            Bt::FearWardIncoming => tick_fear_ward_incoming(ctx),
            Bt::FreeRootedAlly => tick_free_rooted_ally(ctx),
            Bt::ProtectLowAlly => tick_protect_low_ally(ctx),
            Bt::Cannibalize => tick_cannibalize(ctx),
            Bt::RebindHomeAtInn => tick_rebind_home_at_inn(ctx),
            Bt::ActivateAreaTrigger => ok(ctx.interface.activate_area_trigger_here()),
            Bt::RevealGatheringNode => {
                if is_self_bot(ctx) {
                    BtResult::Failure
                } else {
                    ok(ctx.interface.reveal_gathering_node())
                }
            }
            Bt::ClearNeedlessWar => ok(ctx.interface.clear_unneeded_at_war()),
            Bt::MoveOutOfCollision => {
                /// Look this far for an overlapping unit. upstream: the `contactDistance` sweep.
                const SEARCH: f32 = 3.0;
                /// Step this far to clear the pile. upstream: `GetRange("follow")`.
                const ESCAPE: f32 = 5.0;
                let me = ctx.bot_handle;
                // Only clear a collision the bot walks INTO while already moving. WoW 1.12 has no
                // player-player collision, so standing inside a friendly is cosmetic — but a STATIONARY
                // bot re-firing this every tick would step off unit A straight into unit B (its master,
                // a town pile), step again, and never settle: the "bots always oscillate / can't stand
                // still / drift" bug. A bot told to hold (Stay), an arrived follower, or an idle bot in a
                // crowd now holds its ground like a real player; a bot in transit still sidesteps piles.
                if !ctx.self_is_moving() || super::self_sustain::mid_meal(ctx) {
                    return BtResult::Failure;
                }
                // CollisionValue: standing inside a friendly unit's bounding radius. Hostile overlap
                // is handled by melee positioning (`MoveOutOfContact`), so only friendlies here.
                let crowded = ctx
                    .interface
                    .get_nearby_units(SEARCH, false)
                    .iter()
                    .any(|&u| {
                        let radius = ctx.interface.unit_bounding_radius(u);
                        u != me && radius > 0.0 && ctx.interface.unit_distance(u) < radius
                    });
                if !crowded {
                    return BtResult::Failure;
                }
                match ctx.interface.get_safe_position(ESCAPE) {
                    Some(pos) if ctx.interface.move_to(pos.x, pos.y, pos.z) => {
                        ctx.monitor(format_args!("MOVE: out of collision"));
                        BtResult::Running
                    }
                    _ => BtResult::Failure,
                }
            }
            Bt::Jump => {
                // Only hop while moving — a standing bot twitching in place reads as a bug, not a
                // bunny-hop. upstream: jump::random fires during rpg/follow movement.
                if ctx.interface.unit_is_moving(ctx.bot_handle) && ctx.interface.bot_jump() {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::MountAnim => {
                // upstream MountAnimAction::isUseful: mounted && !moving. Self-fails otherwise so the
                // chance/throttle wrapper stays transparent.
                let me = ctx.bot_handle;
                if ctx.interface.unit_is_mounted(me)
                    && !ctx.interface.unit_is_moving(me)
                    && ctx.interface.bot_mount_special_anim()
                {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::LeaveFarAwayAfk => tick_leave_far_away_afk(ctx),
            Bt::LeaveFarAwaySeldom => tick_leave_far_away_seldom(ctx),
            Bt::InterruptEnemyHealer => tick_interrupt_enemy_healer(ctx),
            Bt::DebuffOffTargetAttacker(spell, ranks) => {
                tick_debuff_off_target_attacker(ctx, *spell, ranks)
            }
            Bt::SnareFleeingTarget => tick_snare_fleeing_target(ctx),
            Bt::FocusNearestEntry(entry) => {
                let units = ctx.interface.get_nearby_units(40.0, true);
                let mut best: Option<UnitHandle> = None;
                let mut best_dist = f32::MAX;
                for &u in &units {
                    if ctx.interface.unit_npc_entry(u) != *entry {
                        continue;
                    }
                    let d = ctx.interface.unit_distance(u);
                    if d < best_dist {
                        best_dist = d;
                        best = Some(u);
                    }
                }
                match best {
                    Some(u) if ctx.current_target() == Some(u) => {
                        ctx.pending_target.set(Some(u));
                        BtResult::Success
                    }
                    Some(u) if ctx.attack(u) => BtResult::Success,
                    _ => BtResult::Failure,
                }
            }
            Bt::FreezeActions => {
                ctx.interface.stop_moving();
                ctx.interface.auto_attack(false);
                BtResult::Success
            }
            Bt::Taunt => match ctx.current_target() {
                Some(t) if ctx.interface.taunt(t) => BtResult::Success,
                _ => BtResult::Failure,
            },

            // ── Combat — reactive ────────────────────────────────────────
            Bt::Interrupt => tick_interrupt(ctx),
            Bt::DispelParty => tick_dispel(ctx),
            Bt::ResurrectParty => tick_resurrect(ctx),
            Bt::ThreatDump => tick_threat_dump(ctx),
            Bt::FocusAttack => tick_focus_attack(ctx),
            Bt::TankAssist => tick_tank_assist(ctx),
            Bt::AssistLeader => tick_assist_leader(ctx),
            Bt::ProtectAttacker => tick_protect(ctx),

            // ── World actions ────────────────────────────────────────────
            Bt::AcceptResurrect => {
                if ctx.interface.accept_resurrect() {
                    use crate::engine::blackboard::Key;
                    ctx.blackboard.clear(Key::DeathTimestampMs);
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::ReleaseSpirit => ok(ctx.interface.release_spirit()),
            Bt::ReclaimCorpse => ok(ctx.interface.reclaim_corpse()),
            Bt::CorpseRun => {
                if let Some(pos) = ctx.interface.get_corpse_position()
                    && ctx.interface.move_to(pos.x, pos.y, pos.z)
                {
                    return BtResult::Running;
                }
                BtResult::Failure
            }
            Bt::MoveToGraveyard => {
                if let Some(pos) = ctx.interface.bot_graveyard_position()
                    && ctx.interface.move_to(pos.x, pos.y, pos.z)
                {
                    return BtResult::Running;
                }
                BtResult::Failure
            }
            Bt::ShouldSpiritHealer => ok(super::death::should_spirit_healer(ctx)),
            Bt::UseSpiritHealer => {
                if ctx.interface.use_spirit_healer() {
                    use crate::engine::blackboard::{Key, Value};
                    // Repop at a spirit healer clears the death-count accumulator. upstream:
                    // `RepopAction` resets the `"death count"` AI value to 0.
                    ctx.blackboard.set(Key::DeathCount, Value::U32(0));
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::HasAliveGroupMember => {
                // If the bot is in a group, assume there may be alive members
                // who could resurrect. PlayerBots checks for alive party members;
                // here we use group_size as a proxy since the snapshot doesn't
                // expose individual member alive/dead states in the tick path.
                ok(ctx.group_size() > 0)
            }
            Bt::RecordDeathTime => {
                use crate::engine::blackboard::{Key, Value};
                // Only record once per death.
                if ctx.blackboard.get_u64(Key::DeathTimestampMs).is_none() {
                    ctx.blackboard
                        .set(Key::DeathTimestampMs, Value::U64(ctx.server_time_ms));
                    // A new death: whether the last body was camped says nothing about this one.
                    ctx.blackboard.clear(Key::CorpseCamped);
                }
                BtResult::Success
            }
            Bt::DeadForLessThan(max_ms) => {
                use crate::engine::blackboard::Key;
                match ctx.blackboard.get_u64(Key::DeathTimestampMs) {
                    Some(death_ms) => {
                        let elapsed = ctx.server_time_ms.saturating_sub(death_ms);
                        ok(elapsed < *max_ms)
                    }
                    // No recorded death time — treat as "just died"
                    None => BtResult::Success,
                }
            }
            Bt::MountUp => {
                if ctx.interface.mount_up() {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::Dismount => {
                if ctx.interface.dismount() {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::LootNearest => classified(ctx, MoveClass::Loot, tick_loot),
            Bt::LootQuestContainer => classified(ctx, MoveClass::Loot, tick_loot_quest_container),
            Bt::BuyQuestItems => {
                if ctx.interface.buy_quest_items() {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::LootRoll => tick_loot_roll(ctx),
            Bt::AutoLootRoll => tick_auto_loot_roll(ctx),
            Bt::CheckMail => tick_check_mail(ctx),
            Bt::VendorSellGrey => tick_vendor(ctx),
            Bt::SmartDestroyJunk => tick_smart_destroy(ctx),
            Bt::RepairEquipment => tick_repair(ctx),
            Bt::RestockAmmo => tick_restock_ammo(ctx),
            Bt::TurnInQuest => tick_turn_in_quest(ctx),
            Bt::AcceptQuests => tick_accept_quests(ctx),
            Bt::AbandonGreyQuests => tick_abandon_grey_quests(ctx),
            Bt::AttackQuestMob => tick_attack_quest_mob(ctx),
            Bt::UseQuestObject => {
                if ctx
                    .interface
                    .use_nearby_quest_object(crate::config::get().nearby_scan_range)
                {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::TalkToQuestNpc => {
                // A "speak to" objective NPC is a FRIENDLY creature (can't be
                // attacked) that's a quest objective. Approach to interaction
                // range, then talk to grant the credit. The travel system
                // already routes the bot to it (it's a ReqCreatureOrGOId).
                if let Some(npc) = ctx.nearby.iter().copied().find(|&u| {
                    !ctx.interface.can_attack(u)
                        && ctx
                            .interface
                            .is_quest_objective_creature(ctx.interface.unit_npc_entry(u))
                }) {
                    let dist = ctx.interface.unit_distance(npc);
                    if dist > 5.0 {
                        if ctx.interface.move_to(
                            ctx.interface.unit_position(npc).x,
                            ctx.interface.unit_position(npc).y,
                            ctx.interface.unit_position(npc).z,
                        ) {
                            return BtResult::Running;
                        }
                        return BtResult::Failure;
                    }
                    ok(ctx.interface.talk_to_nearby_quest_npc(0.0))
                } else {
                    BtResult::Failure
                }
            }
            Bt::EscortQuestNpc => {
                let npc = ctx.interface.active_escort_npc();
                if npc == 0 {
                    BtResult::Failure
                } else {
                    // Stay close to the moving escort NPC; the core's MoveFollow
                    // keeps pace, and the reactive combat subtree (higher
                    // priority) handles ambushes along the route.
                    ctx.interface.follow(npc, 5.0, 0.0);
                    ctx.monitor(format_args!("ESCORT: following NPC 0x{npc:X}"));
                    BtResult::Running
                }
            }
            Bt::TakeTaxi => tick_take_taxi(ctx),
            Bt::CrossContinentTravel => tick_cross_continent(ctx),
            Bt::TravelToBlackboard => tick_travel(ctx),
            Bt::ChooseTravelTarget => tick_choose_travel_target(ctx),
            Bt::RevivePet => {
                /// Hunter Revive Pet, rank 1. upstream: spell 982.
                const REVIVE_PET: SpellId = SpellId(982);
                // Don't restart if already casting (Revive Pet has a cast time).
                if ctx.self_is_casting() {
                    return BtResult::Failure;
                }
                // Route through the normal cast pipeline so the revive consumes
                // mana, takes its cast time, and can fail (unknown spell,
                // silenced, ...) — its SPELL_EFFECT_SUMMON_DEAD_PET handler does
                // the actual revive on completion. upstream: PlayerBots
                // `CastRevivePetAction` casts the spell rather than instantly
                // restoring the pet. The dead pet is the cast target.
                let pet = ctx.interface.pet_handle();
                ok(ctx.interface.cast_spell(REVIVE_PET, pet))
            }
            Bt::MendPet => {
                /// Hunter Mend Pet, rank 1 (a channeled heal-over-time on the
                /// pet). upstream: spell 136.
                const MEND_PET: SpellId = SpellId(136);
                // Mend Pet channels its HoT; don't clobber an in-progress
                // cast/channel by restarting it every tick.
                if ctx.self_is_casting() || ctx.self_is_channeling() {
                    return BtResult::Failure;
                }
                // `can_cast` is the "knows the spell / off cooldown / in range"
                // gate; HasPet + PetAlive upstream in the subtree guarantee a
                // pet, and Mend Pet implicitly targets it.
                let pet = ctx.interface.pet_handle();
                if !ctx.interface.can_cast(MEND_PET, pet) {
                    return BtResult::Failure;
                }
                ok(ctx.interface.cast_spell(MEND_PET, pet))
            }
            Bt::SummonPet => {
                // Don't restart if already casting (Summon Demon is a 10s cast).
                if ctx.self_is_casting() {
                    return BtResult::Failure;
                }
                ok(crate::world::pet::cast_pet_summon(
                    ctx.class,
                    &ctx.settings.class_prefs,
                    ctx.interface,
                    ctx.bot_handle,
                ))
            }
            Bt::FeedPet => {
                if ctx.interface.feed_pet() {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::PetAttack => match ctx.current_target() {
                Some(t) if ctx.interface.pet_attack(t) => BtResult::Success,
                _ => BtResult::Failure,
            },
            Bt::GrindTarget => tick_grind(ctx),
            Bt::GrindMobUnderfoot => grind_mob_underfoot(ctx),

            // ── Actions — 11f ────────────────────────────────────────
            Bt::KiteFromTarget(dist) => tick_kite_from_target(ctx, *dist),
            Bt::CloseToTarget(dist) => tick_close_to_target(ctx, *dist),
            Bt::EngageTarget => tick_engage_target(ctx),
            Bt::FaceTarget => {
                // Rotate to face the current target WITHOUT issuing a movement
                // order. The old impl called `chase(target, current_dist, 0)`
                // to "rotate in place", but chase is a movement command — re-
                // issued every tick it cancelled the bot's own cast-time spells
                // (a caster started Fireball, FaceTarget chased, the cast was
                // cancelled, repeat forever). A pure facing (set_facing) sets
                // orientation via a heartbeat and never interrupts a cast.
                //
                // Only a bot NOT already facing its target turns (upstream's `set facing` is useful
                // only while `!facing`: the target outside the `CAST_ANGLE_IN_FRONT` arc, 2π/3), so
                // it does not re-send a turn every tick as the target shifts a few degrees.
                // upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/MovementActions.cpp
                // `SetFacingTargetAction::isUseful` / `IsFacingValue`
                if let Some(target) = ctx.current_target() {
                    /// upstream: playerbotDefs.h `CAST_ANGLE_IN_FRONT`.
                    const CAST_ANGLE_IN_FRONT: f32 = 2.0 * std::f32::consts::PI / 3.0;
                    let bot = ctx.self_pos();
                    let at = ctx.interface.unit_position(target);
                    let angle = (at.y - bot.y).atan2(at.x - bot.x);
                    let off = (angle - bot.o + std::f32::consts::PI)
                        .rem_euclid(std::f32::consts::TAU)
                        - std::f32::consts::PI;
                    if off.abs() > CAST_ANGLE_IN_FRONT / 2.0 {
                        ctx.interface.set_facing(angle);
                    }
                }
                BtResult::Success
            }
            Bt::FaceAwayFromTarget => {
                // Turn 180° from the current target. Computes the angle
                // from target to bot and sets the bot's orientation to
                // face directly away. Used before Blink.
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                let bot = ctx.self_pos();
                let dx = bot.x - ctx.interface.unit_position(target).x;
                let dy = bot.y - ctx.interface.unit_position(target).y;
                // atan2 gives the angle from target to bot — that's "away".
                let away_angle = dy.atan2(dx);
                ctx.interface.set_facing(away_angle);
                ctx.monitor(format_args!(
                    "FACE_AWAY: turned {:.1}° from target",
                    away_angle.to_degrees()
                ));
                BtResult::Success
            }
            Bt::Disengage => {
                ctx.interface.auto_attack(false);
                ctx.interface.stop_moving();
                ctx.monitor(format_args!("PASSIVE: disengage"));
                BtResult::Success
            }
            Bt::Pull => tick_pull(ctx),

            // ── Actions — 11g ────────────────────────────────────────
            Bt::MarkRtiPreferred => {
                let Some(icon) = ctx.settings.preferred_rti_icon else {
                    return BtResult::Failure;
                };
                let Some(target) = ctx.current_target() else {
                    return BtResult::Failure;
                };
                ok(ctx.interface.group_set_target_icon(target, icon))
            }
            Bt::CcCastOnRti(spell) => tick_cc_cast_on_rti(ctx, *spell),
            Bt::CcCastOnNearest(spell) => tick_cc_cast_on_nearest(ctx, *spell),
            Bt::AttackRtiPriority => tick_attack_rti_priority(ctx),

            // ── Actions — cross-class reactive combat ────────
            Bt::WaitForAttack => tick_wait_for_attack(ctx),
            Bt::PreHeal => tick_preheal(ctx),
            Bt::HealInterrupt => tick_heal_interrupt(ctx),

            // ── Actions — 11h ────────────────────────────────────────
            Bt::UseBuffPotion => tick_use_potion(ctx, 0),
            Bt::UseUtilityPotion => tick_use_potion(ctx, 1),
            Bt::UseRacial(spell) => {
                if !ctx.interface.knows_spell(*spell) {
                    return BtResult::Failure;
                }
                cast(ctx, *spell, ctx.bot_handle)
            }

            Bt::LeaveGroup => ok(ctx.interface.leave_group()),
            Bt::AcceptReadyCheck => ok(ctx.interface.accept_ready_check()),
            Bt::AcceptTradeRequest => tick_accept_trade_request(ctx),
            Bt::AcceptDuelRequest => ok(ctx.interface.accept_duel()),
            Bt::DeclineDuelRequest => ok(ctx.interface.decline_duel()),
            Bt::AcceptSummon => ok(ctx.interface.accept_summon()),
            Bt::UseMeetingStone => ok(ctx.interface.use_meeting_stone()),

            // ── World buffs ──────────────────────────────────────────
            Bt::ApplyWorldBuffs => tick_apply_world_buffs(ctx),

            // ── Implemented actions ─────────────────────────────────
            Bt::ShareQuest => ok(ctx.interface.share_quest(0)),
            Bt::RandomEmote => tick_random_emote(ctx),
            Bt::BroadcastChatter => {
                if is_self_bot(ctx) {
                    BtResult::Failure
                } else if crate::suggest::broadcast(ctx) {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::GreetNearbyPlayer => super::social::tick_greet_nearby_player(ctx),
            Bt::AnnounceLevelUp => {
                if is_self_bot(ctx)
                    || ctx.just_leveled() == 0
                    || !ctx.interface.bot_human_player_nearby(60.0)
                {
                    return BtResult::Failure;
                }
                let msg = format!("Ding! Level {}!", ctx.self_level());
                if ctx.interface.say(&msg, 0) {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::UseHearthstone => ok(ctx.interface.bot_use_hearthstone()),
            Bt::CaptureFlag => ok(ctx.interface.capture_bg_objective()),
            Bt::MailItem => tick_mail_item(ctx),
            Bt::BankDeposit => tick_bank_deposit(ctx),
            Bt::BankWithdraw => tick_bank_withdraw(ctx),
            Bt::ContinueFishing => tick_fish_continue(ctx),
            Bt::GoFishing => tick_go_fishing(ctx),
            Bt::LfgAccept => tick_lfg_accept(ctx),
            Bt::AcceptBgInvite => tick_accept_bg_invite(ctx),

            // ── Battleground ─────────────────────────────────────────────
            Bt::InBattleground => ok(ctx.interface.is_in_battleground()),
            Bt::BgMoveToNode => tick_bg_move_to_node(ctx),
            Bt::BgMoveToAvObjective => tick_bg_move_to_av_objective(ctx),
            Bt::BgEscortFlagCarrier => tick_bg_escort_flag_carrier(ctx),
            Bt::BgCaptureObjective => tick_bg_capture(ctx),
            Bt::BgAttackEnemy => tick_bg_attack(ctx),
            Bt::CarryFlagToBase => tick_carry_flag_to_base(ctx),

            // ── RPG ──────────────────────────────────────────────────────
            Bt::RpgWander => tick_rpg_wander(ctx),
            Bt::RpgErrands => tick_rpg_errands(ctx),
            Bt::RpgTownChore => tick_rpg_town_chore(ctx),
            Bt::RpgEmote => tick_rpg_emote(ctx),
            Bt::RpgHeal => tick_rpg_heal(ctx),

            // ── Gathering ────────────────────────────────────────────────
            Bt::HasGatheringSkill => ok(ctx.interface.has_gathering_skill()),
            Bt::GatherNode => tick_gather(ctx),
            Bt::SkinCorpse => tick_skin(ctx),

            // ── Noncombat ────────────────────────────────────────────────
            Bt::Consumables => tick_consumables(ctx),
            Bt::Buff(buffs) => tick_buff(ctx, buffs),
            Bt::SayBark(bark) => tick_say_bark(ctx, *bark),
            Bt::TellTarget => tick_tell_target(ctx),
            // NOTE: `bt.tick(ctx)` above resolves to `Bt::tick` directly —
            // `ctx.encounter.phase_bt()` now returns `Option<&Bt>`, so there
            // is no vtable lookup at this call site.

            // ── Class preferences ─────────────────────────────────────────
            Bt::ApplyPoisons => crate::classes::rogue::poisons::tick_apply_poisons(ctx),
            Bt::DropConfiguredTotems => {
                crate::classes::shaman::totems::tick_drop_configured_totems(ctx)
            }
            Bt::ApplyShamanImbues => crate::classes::shaman::imbues::tick_apply_shaman_imbues(ctx),
            Bt::MaintainPaladinAura => {
                crate::classes::paladin::prefs::tick_maintain_paladin_aura(ctx)
            }
            Bt::ApplyConfiguredBlessings => {
                crate::classes::paladin::prefs::tick_apply_paladin_blessings(ctx)
            }
            Bt::MaintainHunterAspect => {
                crate::classes::hunter::prefs::tick_maintain_hunter_aspect(ctx)
            }
            Bt::MaintainConfiguredCurse => {
                crate::classes::warlock::prefs::tick_maintain_warlock_curse(ctx)
            }
            Bt::EnforceWarriorStance => {
                crate::classes::warrior::prefs::tick_enforce_warrior_stance(ctx)
            }

            // ── Instance / sub-area gating ───────────────────────────────
            Bt::InArea(id) => {
                if ctx.area_id() == *id {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::InAnyArea(ids) => {
                if ids.contains(&ctx.area_id()) {
                    BtResult::Success
                } else {
                    BtResult::Failure
                }
            }
            Bt::Custom(leaf) => (leaf.handler)(ctx),
        };
        // Record the winning leaf for the monitor trace.
        // Compositors (Seq/Sel/Not/Throttle) return above and push their own
        // path segments. Everything that reaches here is a leaf or condition.
        #[cfg(feature = "bot-debug")]
        if let Some(ref trace) = ctx.monitor_trace
            && matches!(result, BtResult::Success | BtResult::Running)
        {
            trace.borrow_mut().push(self.trace_label());
        }
        result
    }
}

// ── Internal helpers ────────────────────────────────────────────────────────

pub(crate) fn ok(b: bool) -> BtResult {
    if b {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Read `res` from the tick context and compare against `op`. Used by
/// [`Bt::Cmp`]. Power-type resources return 0 when the bot's primary power
/// is something else, which makes `Above(n)` safely fall through for classes
/// that don't use that resource (e.g. `Cmp(SelfEnergy, Above(60))` on a mage).
/// Run a movement leaf with its requests stamped as `class` for the per-tick movement arbiter
/// (the leaf-level form of [`Bt::MoveClass`]): a flee step is a flee whichever tree runs it.
pub(super) fn classified<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    class: MoveClass,
    leaf: impl FnOnce(&mut TickContext<'_, W>) -> BtResult,
) -> BtResult {
    let prev = ctx.interface.movement_set_class(class);
    let result = leaf(ctx);
    ctx.interface.movement_set_class(prev);
    result
}

pub(super) fn eval_cmp<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    res: Resource,
    op: Op,
) -> bool {
    let health = ctx.self_health();
    let max_health = ctx.self_max_health();
    let power_type = ctx.self_power_type();
    let mana = ctx.self_mana();
    let max_mana = ctx.self_max_mana();
    let combo_points = ctx.self_combo_points();
    // Integer percent 0..=100 from two u32s. Returns 0 when `max` is 0 so
    // comparisons behave predictably on dead / uninitialized units.
    let pct = |cur: u32, max: u32| -> u32 {
        if max == 0 {
            0
        } else {
            u32::try_from((u64::from(cur) * 100) / u64::from(max)).unwrap_or(u32::MAX)
        }
    };
    let val: u32 = match res {
        Resource::SelfHealth => health,
        Resource::SelfHealthPct => pct(health, max_health),
        Resource::SelfMana => {
            if power_type == 0 {
                mana
            } else {
                0
            }
        }
        Resource::SelfManaPct => {
            if power_type == 0 {
                pct(mana, max_mana)
            } else {
                0
            }
        }
        Resource::SelfRage => {
            if power_type == 1 {
                mana
            } else {
                0
            }
        }
        Resource::SelfEnergy => {
            if power_type == 3 {
                mana
            } else {
                0
            }
        }
        Resource::SelfRunicPower => {
            if power_type == 6 {
                mana
            } else {
                0
            }
        }
        Resource::SelfComboPoints => u32::from(combo_points),
        Resource::TargetHealth | Resource::TargetHealthPct => {
            let Some(t) = ctx.current_target() else {
                return false;
            };
            match res {
                Resource::TargetHealth => ctx.interface.unit_health(t),
                Resource::TargetHealthPct => pct(
                    ctx.interface.unit_health(t),
                    ctx.interface.unit_max_health(t),
                ),
                _ => unreachable!(),
            }
        }
        Resource::TargetDistance => ctx.current_target().map_or(u32::MAX, |t| {
            crate::num::trunc_f32_u32(ctx.interface.unit_distance(t))
        }),
        Resource::NearbyCount => u32::try_from(ctx.nearby.len()).unwrap_or(u32::MAX),
        Resource::AttackerCount => u32::try_from(ctx.attackers.len()).unwrap_or(u32::MAX),
        Resource::AoeClusterCount => aoe_cluster_count(ctx),
        Resource::GroupSize => u32::from(ctx.group_size()),
        Resource::PetHealthPct => u32::from(ctx.interface.pet_health_pct()),
    };
    match op {
        Op::Above(n) => val > n,
        Op::Below(n) => val < n,
        Op::Exactly(n) => val == n,
        Op::AtLeast(n) => val >= n,
        Op::AtMost(n) => val <= n,
    }
}

/// Whether `target` already carries the aura the bot's rank of `spell` leaves — a heal-over-time
/// (Renew, Rejuvenation, Regrowth's `HoT`) still ticking on it. Recasting it then only refreshes the
/// timer: a holy priest below 90% re-cast Renew on itself every global cooldown and never got to
/// its damage or its direct heals. A direct heal leaves no aura, so this never holds one back.
/// upstream: every heal action is a `CastHealingSpellAction`, a `CastAuraSpellAction`, whose
/// `isUseful` requires the target not already carry the spell's aura.
/// classic/src/modules/PlayerBots/playerbot/strategy/actions/GenericSpellActions.cpp
/// `CastAuraSpellAction::isUseful`
fn heal_already_on<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    spell: SpellId,
    target: UnitHandle,
) -> bool {
    let rank = ctx.interface.highest_known_rank(spell);
    ctx.interface.has_aura(target, rank)
}

/// A heal target beyond `spell`'s range (or out of sight) is walked toward first: `Some(Running)` while
/// the bot closes in, `None` once it is in range and sight — cast the heal — or when it may not
/// move (the `stay` mode, or a cast in hand). Live (R10 dl3) a priest stood 60 yards behind a tank
/// that had chased a caster, fighting on its own while the tank died at 22% health.
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/GenericSpellActions.h
/// `CastHealingSpellAction::GetReachActionName` ("reach party member to heal") →
/// ReachTargetActions.h `ReachPartyMemberToHealAction` (`GetRange("heal")`, which the reach's spell
/// qualifier overrides with the spell's own max range — `ReachTargetAction::Qualify`) and
/// `ReachTargetAction::isUseful` / `Execute`.
fn reach_to_heal<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    spell: SpellId,
    target: UnitHandle,
) -> Option<BtResult> {
    if target == ctx.bot_handle || ctx.settings.mode == BehaviorMode::Stay || ctx.self_is_casting()
    {
        return None;
    }
    let (heal_range, contact) = {
        let cfg = crate::config::get();
        (cfg.heal_distance, cfg.contact_distance)
    };
    let spell_range = ctx
        .interface
        .spell_max_range(ctx.interface.highest_known_rank(spell));
    let range = if spell_range.is_finite() && spell_range > 0.0 {
        spell_range
    } else {
        heal_range
    };
    let dist = ctx.interface.unit_distance(target);
    if dist <= range && ctx.interface.has_los(target) {
        return None;
    }
    if !ctx.interface.chase(target, (range - contact).max(0.0), 0.0) {
        return None;
    }
    ctx.why(format_args!(
        "reaching 0x{target:X} to heal it ({dist:.0}y, heal range {range:.0}y)"
    ));
    Some(BtResult::Running)
}

pub(super) fn count_group_members_below<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    threshold: f32,
) -> u8 {
    let mut count = 0u8;
    if ctx.self_hp_pct() < threshold {
        count += 1;
    }
    for h in ctx.group_members().iter().copied() {
        if h == 0 || h == ctx.bot_handle {
            continue;
        }
        if ctx.interface.unit_is_alive(h)
            && ctx.interface.unit_max_health(h) > 0
            && (crate::num::f32_from_u32(ctx.interface.unit_health(h))
                / crate::num::f32_from_u32(ctx.interface.unit_max_health(h)))
                < threshold
        {
            count += 1;
        }
    }
    count
}

pub(super) fn check_setting<W: World + 'static>(ctx: &TickContext<'_, W>, s: Setting) -> bool {
    match s {
        Setting::AutoMount => ctx.settings.auto_mount,
        Setting::AutoLoot => ctx.settings.auto_loot,
        Setting::AutoVendor => ctx.settings.auto_vendor,
        Setting::AutoRepair => ctx.settings.auto_repair,
        Setting::AutoAcceptQuest => ctx.settings.auto_accept_quest,
        Setting::AutoResurrect => ctx.settings.auto_resurrect,
        Setting::Verbose => ctx.settings.verbose,
    }
}

/// Deterministic per-tick pseudo-random probability check for
/// [`Bt::RandomChance`]. Mixes `server_time_ms` with `bot_handle` via a
/// cheap xorshift-style splatter so two bots hitting the same
/// `RandomChance(p)` in the same tick get independent rolls. Not
/// cryptographically strong — fine for random emotes / jumps / jitter
/// gating, not for anything security-sensitive.
pub(super) fn eval_random_chance<W: World + 'static>(ctx: &TickContext<'_, W>, pct: u8) -> bool {
    if pct == 0 {
        return false;
    }
    if pct >= 100 {
        return true;
    }
    let mut seed = ctx.server_time_ms.wrapping_mul(0x9E37_79B1_7F4A_7C15)
        ^ ctx.bot_handle.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    // One round of xorshift to decorrelate low bits from the inputs.
    seed ^= seed >> 30;
    seed = seed.wrapping_mul(0x94D0_49BB_1331_11EB);
    seed ^= seed >> 27;
    ((seed >> 33) as u32 % 100) < u32::from(pct)
}
