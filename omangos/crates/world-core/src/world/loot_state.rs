//! Per-map loot state, extracted from [`MapState`](super::MapState).
//!
//! Groups the loot subsystem's flat fields — the static template store plus the live per-corpse loot,
//! open loot windows, group-loot config/context, round-robin cursor, in-progress rolls, and the
//! free-for-all taken sets — into one owned sub-struct. Pure data grouping; the map-coupled loot
//! *operations* (roll resolution, packet dispatch, the loot-window handlers) stay on `MapState`.
//! Byte-identical — the fields and their docs move verbatim.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use db::PgPool;
use shared::ObjectGuid;
use tokio::time::Instant;
use wire::server::loot as loot_wire;

use super::{
    BACKPACK_START, BUILTIN_BAG, LootView, MapData, MapState, SharedLootView, block_on_in_place,
    distance_3d, distance_3d_sq,
};
#[cfg(feature = "plugins")]
use super::{PendingPluginEvent, PendingReward};
use crate::auras;
use crate::entities::{self, Entity, OwnedItem, Position};
use crate::groups;
use crate::inventory;
use crate::loot::{self, LootStore};
use crate::quests;
use crate::raw;
use crate::update;

/// A map's loot state: the shared template store plus every live loot/roll structure.
pub(crate) struct LootState {
    /// Static loot templates, shared read-only across maps.
    pub(crate) store: Arc<LootStore>,
    /// Rolled loot still sitting in dead creatures.
    pub(crate) loot: HashMap<ObjectGuid, loot::Loot>,
    /// Which corpse each player has a loot window open on.
    pub(crate) looting: HashMap<ObjectGuid, ObjectGuid>,
    /// Each grouped player's group loot rules, mirrored from the registry, so the map knows how a
    /// killed creature's loot should be shared. upstream: `Group::m_lootMethod` et al.
    pub(crate) group: HashMap<ObjectGuid, GroupLootCfg>,
    /// Per-corpse shared-loot state captured when its loot was generated: the method in force, the
    /// eligible owners, and the round-robin current looter. Absent for solo (ungrouped) kills.
    /// upstream: the `Loot` member fields (`m_lootMethod`, `m_ownerSet`, `m_currentLooterGuid`).
    pub(crate) context: HashMap<ObjectGuid, LootContext>,
    /// The group's round-robin pointer per group id: the member whose turn the NEXT shared corpse
    /// starts from (if eligible). Per-map (an owner is on the corpse's map by definition).
    /// upstream: `Group::m_currentLooterGuid` (`GetCurrentLooterGuid` / `SetNextLooterGuid`).
    pub(crate) round_robin: HashMap<u32, ObjectGuid>,
    /// In-progress group loot rolls, keyed by `(corpse, loot window slot)`. upstream:
    /// `Loot::m_roll` (`GroupLootRoll`).
    pub(crate) rolls: HashMap<(ObjectGuid, u8), LootRoll>,
    /// Corpse slots whose roll already resolved (won or all-passed), so a re-click takes the item
    /// free-for-all instead of starting the roll again. upstream: `LootItem::isReleased`.
    pub(crate) rolls_done: HashSet<(ObjectGuid, u8)>,
    /// Which owners have already taken each free-for-all (`ITEM_FLAG_MULTI_DROP`) loot slot, keyed by
    /// `(corpse, window slot)`. A multi-drop item is paid to each eligible looter once and only
    /// flips its global `looted` flag after every owner has taken it. upstream: the per-item
    /// `LootItem::allowedGuid` erase (vs. clear) for free-for-all items.
    pub(crate) ffa_taken: HashMap<(ObjectGuid, u8), HashSet<ObjectGuid>>,
    /// Each creature's point on the [`CreatureLootStatus`] ladder. Absent means
    /// [`CreatureLootStatus::None`] — a creature nobody has looted, skinned or robbed yet — so a
    /// respawn only has to forget the guid. upstream: `Creature::m_lootStatus`.
    pub(crate) creature_status: HashMap<ObjectGuid, CreatureLootStatus>,
    /// When each robbed creature's pockets refill. upstream: `Creature::m_pickpocketRestockTime`.
    pub(crate) pickpocket_restock: HashMap<ObjectGuid, Instant>,
    /// Container items whose open loot window is *persistent* — a lockbox, clam or sack opened
    /// through `CMSG_OPEN_ITEM`. Its contents are written to `item_loot` on every change so they
    /// survive a relog. A disenchant window is keyed by an item guid too but is deliberately absent:
    /// upstream marks it `ITEM_LOOT_TEMPORARY` and never saves it.
    /// upstream: `ITEM_LOOT_CHANGED` vs `ITEM_LOOT_TEMPORARY` (`Item::SetLootState`).
    pub(crate) persistent_item_loot: HashSet<ObjectGuid>,
}

/// How far along the loot ladder a creature is. The ladder is **ordered**: a status may only be
/// raised, never lowered, unless the caller forces it — which is what keeps a corpse that has been
/// skinned from being re-marked merely "looted" by a late release.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `enum CreatureLootStatus`
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CreatureLootStatus {
    /// Untouched: full pockets, full corpse loot. upstream: `CREATURE_LOOT_STATUS_NONE`.
    #[default]
    None,
    /// A live creature's pockets have been emptied; they refill on the restock timer.
    /// upstream: `CREATURE_LOOT_STATUS_PICKPOCKETED`.
    Pickpocketed,
    /// The corpse's loot is gone. Its hide is now on offer if the template has skinning loot;
    /// otherwise the body starts decaying early. upstream: `CREATURE_LOOT_STATUS_LOOTED`.
    Looted,
    /// A skinner opened the hide but walked away before taking it all — the remainder goes back on
    /// offer through the ordinary loot window, for anyone.
    /// upstream: `CREATURE_LOOT_STATUS_SKIN_AVAILABLE`.
    SkinAvailable,
    /// The hide is gone too; the body is spent and leaves at the next update.
    /// upstream: `CREATURE_LOOT_STATUS_SKINNED`.
    Skinned,
}

impl LootState {
    /// Builds the loot state around the shared template store; every live structure starts empty.
    pub(crate) fn new(store: Arc<LootStore>) -> Self {
        Self {
            store,
            loot: HashMap::new(),
            looting: HashMap::new(),
            group: HashMap::new(),
            context: HashMap::new(),
            round_robin: HashMap::new(),
            rolls: HashMap::new(),
            rolls_done: HashSet::new(),
            ffa_taken: HashMap::new(),
            creature_status: HashMap::new(),
            pickpocket_restock: HashMap::new(),
            persistent_item_loot: HashSet::new(),
        }
    }

    /// Where `creature` stands on the loot ladder. upstream: `Creature::GetLootStatus`.
    pub(crate) fn loot_status(&self, creature: ObjectGuid) -> CreatureLootStatus {
        self.creature_status
            .get(&creature)
            .copied()
            .unwrap_or(CreatureLootStatus::None)
    }

    /// Forgets a creature's whole loot history — the ladder position and the restock deadline.
    /// A (re)spawned body is untouched again, and the guid is reused, so a stale entry would
    /// otherwise make a fresh mob look already-robbed.
    /// upstream: `Creature::Respawn`'s `m_lootStatus = CREATURE_LOOT_STATUS_NONE`.
    pub(crate) fn reset_loot_status(&mut self, creature: ObjectGuid) {
        self.creature_status.remove(&creature);
        self.pickpocket_restock.remove(&creature);
    }

    /// Whether a robbed creature's pockets have refilled by `now`. A creature with no recorded
    /// deadline (never robbed) restocks trivially. upstream: `Creature::CanRestockPickpocketLoot`.
    pub(crate) fn can_restock_pickpocket(&self, creature: ObjectGuid, now: Instant) -> bool {
        self.pickpocket_restock
            .get(&creature)
            .is_none_or(|&at| now >= at)
    }

    /// Picks a shared corpse's current looter and advances the group's round-robin pointer.
    ///
    /// `members` is the group's member slots in group order and `owners` the corpse's eligible
    /// owners. The walk starts one slot past the group's pointer (the first member when the pointer
    /// names nobody in the group) and wraps round to the pointer itself, so the eligible members
    /// come out in rotation order with the pointer's own member last. The corpse goes to the
    /// pointer's member when eligible, otherwise to the first eligible member after it, and the
    /// pointer moves to the eligible member after the one chosen — whoever tapped the mob.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SetGroupLootRight` (the
    /// `currentLooterItr` walk and its two `SetNextLooterGuid` arms)
    pub(crate) fn rotate_round_robin_looter(
        &mut self,
        group_id: u32,
        members: &[ObjectGuid],
        owners: &[ObjectGuid],
    ) -> ObjectGuid {
        let Some(&first) = members.first() else {
            return ObjectGuid::default();
        };
        // "current looter must be in the group" — "if not then assign first player in group".
        let (pointer, start) = self
            .round_robin
            .get(&group_id)
            .and_then(|guid| members.iter().position(|member| member == guid))
            .map_or((first, 0), |index| {
                (members.get(index).copied().unwrap_or(first), index)
            });
        let ordered: Vec<ObjectGuid> = members
            .iter()
            .cycle()
            .skip(start + 1)
            .take(members.len())
            .copied()
            .filter(|member| owners.contains(member))
            .collect();
        let (current, next) = if ordered.contains(&pointer) {
            (pointer, ordered.first().copied())
        } else {
            (
                ordered.first().copied().unwrap_or(pointer),
                ordered.get(1).copied(),
            )
        };
        self.round_robin.insert(group_id, next.unwrap_or(current));
        current
    }

    /// Records that `player_guid` has taken the free-for-all (multi-drop) slot, and only flips the
    /// slot's global `looted` flag once every eligible owner has taken it (so the corpse can finally
    /// be considered fully looted). A solo looter is the sole owner, so one take empties it. upstream:
    /// `Loot::SendItem`'s `freeForAll` arm erasing just the looter from `allowedGuid` (vs. clearing
    /// it), plus `IsLootedForAll` over the owner set.
    pub(crate) fn take_ffa_slot(
        &mut self,
        player_guid: ObjectGuid,
        corpse: ObjectGuid,
        window_slot: u8,
    ) {
        let takers = self.ffa_taken.entry((corpse, window_slot)).or_default();
        takers.insert(player_guid);
        // The owner set: the shared-loot owners, or just this looter when ungrouped.
        let all_taken = match self.context.get(&corpse) {
            Some(ctx) => ctx.owners.iter().all(|owner| takers.contains(owner)),
            None => true,
        };
        if all_taken {
            self.mark_looted(corpse, window_slot);
            self.ffa_taken.remove(&(corpse, window_slot));
        }
    }

    /// Whether every eligible roller on a roll has now voted. upstream: `AllPlayerVoted`.
    pub(crate) fn loot_roll_settled(&self, key: &(ObjectGuid, u8)) -> bool {
        self.rolls
            .get(key)
            .is_some_and(|roll| roll.votes.iter().all(|(_, v)| v.vote.is_some()))
    }

    /// Drops any loot-roll state for a corpse guid, so a respawned creature reusing the guid (with
    /// fresh loot) is not blocked by a stale resolved-roll marker.
    pub(crate) fn clear_loot_rolls(&mut self, corpse: ObjectGuid) {
        self.rolls.retain(|(c, _), _| *c != corpse);
        self.rolls_done.retain(|(c, _)| *c != corpse);
        self.ffa_taken.retain(|(c, _), _| *c != corpse);
        self.context.remove(&corpse);
    }

    /// Marks a loot-window slot as taken.
    pub(crate) fn mark_looted(&mut self, corpse: ObjectGuid, window_slot: u8) {
        if let Some(corpse_loot) = self.loot.get_mut(&corpse)
            && let Some(slot) = corpse_loot
                .items
                .iter_mut()
                .find(|slot| slot.slot == window_slot)
        {
            slot.looted = true;
        }
    }

    /// The master-loot candidate list for `viewer` on `corpse` — the eligible owner guids — but
    /// only when `viewer` is that corpse's master looter under master loot; `None` otherwise. The
    /// caller sends it as `SMSG_LOOT_MASTER_LIST`. upstream: `Loot::SendAllowedLooter`'s owner-set
    /// gather.
    pub(crate) fn master_list(
        &self,
        viewer: ObjectGuid,
        corpse: ObjectGuid,
    ) -> Option<Vec<ObjectGuid>> {
        let ctx = self.context.get(&corpse)?;
        if ctx.method != groups::LootMethod::Master || ctx.master != viewer {
            return None;
        }
        Some(ctx.owners.clone())
    }

    /// Empties `player`'s open corpse of its gold, returning the purse and — for a shared-loot
    /// corpse — the eligible owner set to split it among (a solo looter yields `None` owners and
    /// keeps the whole purse). `None` when the player has no open loot window or the corpse held no
    /// coin (nothing to send). The gold field is cleared either way, matching the original
    /// unconditional take. upstream: the state half of `Loot::SendGold`.
    pub(crate) fn take_looted_money(
        &mut self,
        player: ObjectGuid,
    ) -> Option<(u32, Option<Vec<ObjectGuid>>)> {
        let &corpse = self.looting.get(&player)?;
        let corpse_loot = self.loot.get_mut(&corpse)?;
        let gold = std::mem::take(&mut corpse_loot.gold);
        if gold == 0 {
            return None;
        }
        let owners = self.context.get(&corpse).map(|ctx| ctx.owners.clone());
        Some((gold, owners))
    }
}

/// The `item_template` fields a loot-roll vote weighs: value and equippability.
pub(crate) struct RollItemMeta {
    quality: u8,
    item_level: u32,
    item_class: u8,
    item_subclass: u8,
    inventory_type: u8,
    required_level: u8,
    allowable_class: i32,
    allowable_race: i32,
    /// `item_template.sellprice` — `0` for an item no vendor buys. Tells a greed vote apart from a
    /// pass: a sellable item is worth greeding for vendor money even when the bot can't use it.
    sell_price: u32,
}

/// Loads the [`RollItemMeta`] for each entry in one query.
pub(crate) fn loot_item_metas(pool: &PgPool, entries: &[i32]) -> HashMap<u32, RollItemMeta> {
    block_on_in_place(async {
        sqlx::query_as::<_, (i32, i16, i16, i16, i16, i16, i16, i32, i32, i64)>(
            "SELECT entry, quality, itemlevel, class, subclass, inventorytype, requiredlevel, \
             allowableclass, allowablerace, sellprice FROM vanilla.item_template WHERE entry = ANY($1)",
        )
        .bind(entries)
        .fetch_all(pool)
        .await
    })
    .unwrap_or_else(|err| {
        tracing::error!(?err, "loading loot-roll item metadata");
        Vec::new()
    })
    .into_iter()
    .filter_map(
        |(entry, quality, ilvl, class, sub, inv, req, aclass, arace, sell)| {
            u32::try_from(entry).ok().map(|entry| {
                (
                    entry,
                    RollItemMeta {
                        quality: u8::try_from(quality).unwrap_or(0),
                        item_level: u32::try_from(ilvl).unwrap_or(0),
                        item_class: u8::try_from(class).unwrap_or(0),
                        item_subclass: u8::try_from(sub).unwrap_or(0),
                        inventory_type: u8::try_from(inv).unwrap_or(0),
                        required_level: u8::try_from(req).unwrap_or(0),
                        allowable_class: aclass,
                        allowable_race: arace,
                        sell_price: u32::try_from(sell).unwrap_or(0),
                    },
                )
            })
        },
    )
    .collect()
}

/// Decides a masterless bot's loot-roll vote (`1` need / `2` greed / `0` pass), mirroring
/// `RollAction::CalculateRollVote`'s `ItemUsage` switch:
///
/// - **NEED** a usable equippable item — whether it is a strict upgrade (`ITEM_USAGE_EQUIP`) or just
///   a usable piece that isn't (`ITEM_USAGE_BAD_EQUIP`). Upstream needs both for a bot with no real
///   player master (the native host's bots are all masterless), so the worn-gear comparison no
///   longer changes the vote.
/// - **GREED** anything else worth keeping: a usable non-equip item (a consumable/`USE`/`SKILL`
///   reagent) or a sellable item (`sell_price > 0`, i.e. `ITEM_USAGE_VENDOR`/`AH`).
/// - **PASS** only what is neither usable nor sellable — the upstream `ItemUsage` default that maps
///   to "not worth looting".
///
/// upstream: `LootRollAction::CalculateRollVote`.
pub(crate) fn decide_loot_vote(
    bot_class: u8,
    bot_race: u8,
    bot_level: u8,
    bot_skills: &HashSet<u16>,
    meta: &RollItemMeta,
) -> u8 {
    const NEED: u8 = 1;
    const GREED: u8 = 2;
    const PASS: u8 = 0;
    let class_bit = 1i32 << (i32::from(bot_class) - 1);
    let race_bit = 1i32 << (i32::from(bot_race) - 1);
    let usable = meta.required_level <= bot_level
        && meta.allowable_class & class_bit != 0
        && meta.allowable_race & race_bit != 0
        && inventory::required_skill(meta.item_class, meta.item_subclass)
            .is_none_or(|skill| bot_skills.contains(&skill));
    let equippable = matches!(
        inventory::slot_kind(meta.inventory_type),
        inventory::SlotKind::Equip(_)
    );
    if usable && equippable {
        NEED
    } else if usable || meta.sell_price > 0 {
        GREED
    } else {
        PASS
    }
}

/// Ranks a quest reward-choice item for a bot: `3` a usable equip upgrade, `2` a usable equippable
/// that is no upgrade (a "bad equip"), `1` any other usable item, `0` unusable/vendor-only. The
/// usability and upgrade tests mirror [`decide_loot_vote`]. upstream: the `EQUIP` > `BAD_EQUIP` >
/// usable ordering in `PlayerBots` `TalkToQuestGiverAction::BestRewards`.
pub(crate) fn reward_choice_rank(
    bot_class: u8,
    bot_race: u8,
    bot_level: u8,
    bot_skills: &HashSet<u16>,
    meta: &RollItemMeta,
    worn: &HashMap<u8, u32>,
    worn_meta: &HashMap<u32, (u8, u32)>,
) -> u8 {
    let class_bit = 1i32 << (i32::from(bot_class) - 1);
    let race_bit = 1i32 << (i32::from(bot_race) - 1);
    let usable = meta.required_level <= bot_level
        && meta.allowable_class & class_bit != 0
        && meta.allowable_race & race_bit != 0
        && inventory::required_skill(meta.item_class, meta.item_subclass)
            .is_none_or(|skill| bot_skills.contains(&skill));
    if !usable {
        return 0;
    }
    match inventory::slot_kind(meta.inventory_type) {
        inventory::SlotKind::Equip(slots) => {
            // The weakest worn item across the target slots is what this reward would replace.
            let worn_score = slots
                .iter()
                .map(|slot| {
                    worn.get(slot)
                        .and_then(|entry| worn_meta.get(entry))
                        .copied()
                        .unwrap_or((0, 0))
                })
                .min()
                .unwrap_or((0, 0));
            if (meta.quality, meta.item_level) > worn_score {
                3
            } else {
                2
            }
        }
        _ => 1,
    }
}

/// `(quality, item_level)` for each `item_template` entry, fetched in one query. Used by the bot
/// gear-comparison reads that rank carried items against worn ones.
pub(crate) fn item_quality_levels(pool: &PgPool, entries: &[i32]) -> HashMap<u32, (u8, u32)> {
    block_on_in_place(async {
        sqlx::query_as::<_, (i32, i16, i16)>(
            "SELECT entry, quality, itemlevel FROM vanilla.item_template WHERE entry = ANY($1)",
        )
        .bind(entries)
        .fetch_all(pool)
        .await
    })
    .unwrap_or_else(|err| {
        tracing::error!(?err, "loading bot item quality/levels");
        Vec::new()
    })
    .into_iter()
    .filter_map(|(entry, quality, item_level)| {
        u32::try_from(entry).ok().map(|entry| {
            (
                entry,
                (
                    u8::try_from(quality).unwrap_or(0),
                    u32::try_from(item_level).unwrap_or(0),
                ),
            )
        })
    })
    .collect()
}

/// Template metadata used by bot auto-equip upgrade comparisons: item class/subclass (for
/// class-appropriate armor tier matching), inventory type, quality, item level, armor rating,
/// and base weapon damage/delay (for weapon DPS).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EquipItemMeta {
    pub(crate) class: u8,
    pub(crate) subclass: u8,
    pub(crate) inventory_type: u8,
    pub(crate) quality: u8,
    pub(crate) item_level: u32,
    pub(crate) armor: u32,
    pub(crate) dmg_min1: f32,
    pub(crate) dmg_max1: f32,
    pub(crate) delay: u32,
}

impl EquipItemMeta {
    /// Weapon base DPS in milli-DPS (e.g. 6.75 DPS → 6750), or `0` for non-weapons.
    #[must_use]
    pub(crate) fn weapon_dps_milli(self) -> u64 {
        /// `ITEM_CLASS_WEAPON`.
        const ITEM_CLASS_WEAPON: u8 = 2;
        if self.class != ITEM_CLASS_WEAPON || self.delay == 0 {
            return 0;
        }
        let avg_dmg = f64::from(self.dmg_min1.max(0.0)) + f64::from(self.dmg_max1.max(0.0));
        let milli = (avg_dmg * 500.0) / f64::from(self.delay);
        if !milli.is_finite() || milli <= 0.0 {
            return 0;
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            milli.round() as u64
        }
    }
}

/// Fetches [`EquipItemMeta`] for each `item_template` entry in one query.
pub(crate) fn item_equip_metas(pool: &PgPool, entries: &[i32]) -> HashMap<u32, EquipItemMeta> {
    type Row = (i32, i16, i16, i16, i16, i16, i32, f32, f32, i32);
    block_on_in_place(async {
        sqlx::query_as::<_, Row>(
            "SELECT entry, class, subclass, inventorytype, quality, itemlevel, armor, \
                    dmg_min1, dmg_max1, delay \
             FROM vanilla.item_template WHERE entry = ANY($1)",
        )
        .bind(entries)
        .fetch_all(pool)
        .await
    })
    .unwrap_or_else(|err| {
        tracing::error!(?err, "loading bot item equip metadata");
        Vec::new()
    })
    .into_iter()
    .filter_map(
        |(
            entry,
            class,
            subclass,
            inv_type,
            quality,
            item_level,
            armor,
            dmg_min1,
            dmg_max1,
            delay,
        )| {
            u32::try_from(entry).ok().map(|entry| {
                (
                    entry,
                    EquipItemMeta {
                        class: u8::try_from(class).unwrap_or(0),
                        subclass: u8::try_from(subclass).unwrap_or(0),
                        inventory_type: u8::try_from(inv_type).unwrap_or(0),
                        quality: u8::try_from(quality).unwrap_or(0),
                        item_level: u32::try_from(item_level).unwrap_or(0),
                        armor: u32::try_from(armor).unwrap_or(0),
                        dmg_min1,
                        dmg_max1,
                        delay: u32::try_from(delay).unwrap_or(0),
                    },
                )
            })
        },
    )
    .collect()
}

/// One participant's standing in a group loot roll. upstream: `PlayerRollVote`.
#[derive(Clone, Copy)]
pub(crate) struct RollVoteEntry {
    /// `0` pass, `1` need, `2` greed, or `None` until they vote. upstream: `RollVote`.
    pub(crate) vote: Option<u8>,
    /// The rolled `1..=100` value (only set for need/greed). upstream: `PlayerRollVote::number`.
    pub(crate) number: u8,
}

/// A grouped player's loot rules and raid status, mirrored from the world registry. upstream: the
/// `Group` loot members read by `Loot::Loot`, plus `Group::IsRaidGroup` for quest credit.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GroupLootCfg {
    /// `LootMethod` wire code.
    pub(crate) method: u8,
    /// Minimum item quality the roll/master rules apply to.
    pub(crate) threshold: u8,
    /// The master looter (only meaningful under `MASTER_LOOT`).
    pub(crate) master: ObjectGuid,
    /// The group's id (keys the round-robin rotation).
    pub(crate) group_id: u32,
    /// Whether this is a raid group — gates raid-only quest kill credit.
    pub(crate) is_raid: bool,
    /// The group leader's guid.
    pub(crate) leader: ObjectGuid,
    /// This member's raid subgroup (0 for a party member).
    pub(crate) subgroup: u8,
    /// This member's index in the group's member slots — where they sit in the group order their
    /// roster (which leaves them out) is listed in. upstream: the position in
    /// `Group::GetMemberSlots`, which the round-robin loot rotation walks.
    pub(crate) member_slot: u8,
}

/// The reward-relevant facts about a slain creature, gathered once before the XP split.
/// upstream: the `Creature`/`Map` fields read by `MaNGOS::XP::Gain`.
pub(crate) struct KillReward {
    /// The victim's level.
    pub(crate) mob_level: u8,
    /// Whether the victim is an elite (rank not 0/4).
    pub(crate) elite: bool,
    /// Whether the kill happened in a 5-man dungeon (elites pay 2.5× instead of 2.0×).
    pub(crate) in_5man_dungeon: bool,
    /// The creature's per-template XP scalar (`ExperienceMultiplier`).
    pub(crate) experience_multiplier: f32,
    /// Fraction of the victim's max health dealt by units outside the tapper's group (scales XP
    /// down; ≥1.0 zeroes it). upstream: `GetModifierXpBasedOnDamageReceived`.
    pub(crate) damage_done_fraction: f32,
    /// `Rate.XP.Kill`, applied after the gain is truncated. upstream: `CONFIG_FLOAT_RATE_XP_KILL`.
    pub(crate) kill_rate: f32,
    /// The corpse position (the group-reward distance check).
    pub(crate) position: Position,
}

/// The kill an experience award was earned from: the slain unit and the group-size rate the award
/// was split under (`1.0` solo). Both ride the `SMSG_LOG_XPGAIN` kill line.
/// upstream: `Player::GiveXP(xp, victim, groupRate)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct KillXp {
    /// The slain unit.
    pub(crate) victim: ObjectGuid,
    /// `MaNGOS::XP::xp_in_group_rate` for a group kill, `1.0` for a solo one.
    pub(crate) group_rate: f32,
}

impl KillXp {
    /// A solo kill: the default `groupRate = 1.0f`.
    pub(crate) fn solo(victim: ObjectGuid) -> Self {
        Self {
            victim,
            group_rate: 1.0,
        }
    }
}

/// The shared-loot state captured on one corpse when its loot is generated. upstream: the `Loot`
/// members `m_lootMethod`, `m_ownerSet`, `m_currentLooterGuid`, `m_masterOwnerGuid`.
pub(crate) struct LootContext {
    /// The group's loot method at the moment of the kill (the group may change it afterwards).
    pub(crate) method: groups::LootMethod,
    /// Items strictly below this quality go round-robin instead of to a roll/master.
    pub(crate) threshold: u8,
    /// The master looter for `MASTER_LOOT`.
    pub(crate) master: ObjectGuid,
    /// The round-robin current looter: the only owner who may take round-robin / below-threshold
    /// items until the corpse is released.
    pub(crate) current_looter: ObjectGuid,
    /// Every group member eligible to loot this corpse (near it and alive at the kill).
    pub(crate) owners: Vec<ObjectGuid>,
    /// Set once the current looter releases the corpse, opening its items to all owners.
    pub(crate) released: bool,
    /// Window slots the corpse-wide release does NOT cover: a roll winner who could not store the
    /// item keeps it reserved — upstream sets that item's `isReleased = false` — until the corpse's
    /// current looter (now that winner) releases the corpse again.
    /// upstream: the per-item `LootItem::isReleased` the port otherwise folds into [`Self::released`].
    pub(crate) unreleased: HashSet<u8>,
    /// Whether the first opening has run the group check that starts this corpse's rolls. Rolls
    /// start when an owner first opens the body, not at the kill. upstream: `Loot::m_isChecked`.
    pub(crate) rolls_checked: bool,
}

/// An in-progress group loot roll on one corpse slot. upstream: `GroupLootRoll`.
pub(crate) struct LootRoll {
    /// `item_template` entry being rolled for.
    pub(crate) item: u32,
    /// Stack count of the drop.
    pub(crate) count: u32,
    /// The drop's pre-rolled random property, shown on every roll packet and given to the winner.
    /// upstream: `m_lootItem->randomPropertyId`.
    pub(crate) random_property_id: u32,
    /// When the roll auto-resolves (everyone who hasn't voted is treated as a pass). upstream:
    /// `m_endTime`.
    pub(crate) ends_at: Instant,
    /// Each eligible roller's vote (insertion order preserved for deterministic ties).
    pub(crate) votes: Vec<(ObjectGuid, RollVoteEntry)>,
}

impl LootRoll {
    /// The item block every roll packet carries: the entry and its pre-rolled random property.
    /// upstream: `m_lootItem->itemId` / `randomSuffix` / `randomPropertyId` in
    /// `GroupLootRoll::SendStartRoll` / `SendRoll` / `SendLootRollWon` / `SendAllPassed`.
    pub(crate) fn rolled_item(&self) -> loot_wire::RolledItem {
        loot_wire::RolledItem {
            id: self.item,
            random_suffix: 0,
            random_property_id: self.random_property_id,
        }
    }
}

/// Decides a loot roll's winner: the highest need roll, or — if nobody needed — the highest greed
/// roll. Ties go to the earliest voter (the `votes` order). Returns `None` when everyone passed.
/// upstream: `GroupLootRoll::AllPlayerVoted`.
pub(crate) fn loot_roll_winner(votes: &[(ObjectGuid, RollVoteEntry)]) -> Option<ObjectGuid> {
    // First by need, then by greed; within a category keep the strictly-highest (first on ties).
    for wanted in [1u8, 2] {
        let mut best: Option<(ObjectGuid, u8)> = None;
        for (guid, entry) in votes {
            if entry.vote == Some(wanted) && best.is_none_or(|(_, n)| entry.number > n) {
                best = Some((*guid, entry.number));
            }
        }
        if let Some((guid, _)) = best {
            return Some(guid);
        }
    }
    None
}

/// Rolls a freshly killed creature's loot and money and lights the loot sparkle.
///
/// Only a player tap earns a loot object — but *every* tapped corpse gets one, whether or not the
/// roll produced anything, because that object is what a later `CMSG_LOOT` is answered from (see
/// the body).
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::PrepareBodyLootState` (:1067) +
/// classic/src/game/Loot/LootMgr.cpp `Loot::Loot(Player*, Creature*, LootType)`'s `LOOT_CORPSE` arm
///
/// `threat_holders` is the corpse's threat list as it stood at the kill (see
/// [`eligible_loot_owners`]).
pub(crate) fn roll_corpse_loot(
    world: &mut MapState,
    creature_guid: ObjectGuid,
    killer: ObjectGuid,
    threat_holders: &[ObjectGuid],
) {
    // A no-loot body yields nothing whoever killed it: it is looted the moment it falls (which
    // also starts its short decay). upstream: `PrepareBodyLootState`'s
    // `if (IsNoLoot()) SetLootStatus(CREATURE_LOOT_STATUS_LOOTED);`.
    if world.sim.summons.no_loot.contains(&creature_guid) {
        set_loot_status(world, creature_guid, CreatureLootStatus::Looted, false);
        return;
    }
    if !matches!(world.sim.map.get(killer), Some(Entity::Player(_))) {
        return;
    }
    let Some(Entity::Creature(creature)) = world.sim.map.get(creature_guid) else {
        return;
    };
    let (loot_id, min_gold, max_gold) = (creature.loot_id, creature.min_gold, creature.max_gold);
    let mut rng = rand::rng();
    // The owner set exists *before* the fill upstream — `SetGroupLootRight(player)` runs ahead of
    // `FillLoot` — because the conditional gate below reads it.
    // upstream: the `LOOT_CORPSE` arm of `Loot::Loot(Player*, Creature*, LootType)`.
    let owners = eligible_loot_owners(world, creature_guid, killer, threat_holders);
    let conditions = |condition: u32| owners_fulfil_condition(world, &owners, condition);
    // Quest drops are rolled in for everyone; their per-viewer visibility is decided at view time
    // (`loot_view`), not by the killer. A conditional drop no owner qualifies for is dropped from
    // the roll instead, so a group awards its slot to another candidate.
    // upstream: LootTemplate::Process.
    let rolled = world.sim.loot_state.store.roll(
        loot_id,
        min_gold,
        max_gold,
        &world.sim.config.rate.drop,
        &conditions,
        &mut rng,
    );
    // `Rate.Drop.Money` is already folded into `rolled.gold` by `roll_gold`.
    let empty = rolled.gold == 0 && rolled.items.is_empty();
    tracing::debug!(
        target: "run_measure",
        map_id = world.sim.map_id,
        corpse = creature_guid.raw(),
        empty,
        "a corpse rolled its loot"
    );
    world.sim.loot_state.clear_loot_rolls(creature_guid);
    // The loot object is created for EVERY tapped corpse, empty or not. Upstream decides that in
    // `Creature::PrepareBodyLootState`, whose only escape is the `NO_LOOT` static flag: with a loot
    // recipient it always runs `m_loot = new Loot(looter, this, LOOT_CORPSE)`, and that constructor
    // may well leave the object with no items and no coin (`FillLoot` returns *true* whenever the
    // template merely exists, and every roll inside it may miss). So `LootMgr::GetLoot` answers a
    // `CMSG_LOOT` naming such a corpse with a real object and `Loot::ShowContentTo` sends the
    // window with `GetLootContentFor` filling it "(may be empty)".
    //
    // Dropping the object here instead left [`loot_corpse`] with nothing to answer from, and its
    // `loot.contains_key` guard then returned **in silence** — no window, no error, no release. That
    // is the creature-corpse twin of the empty-chest hang (in-game report 98): the client has
    // already played its loot pose by the time the request goes out, so with no reply at all it sits
    // in that pose until something else resets it. vmangos reaches the same place from the other
    // side — every exit of `Player::SendLoot`'s `HIGHGUID_UNIT` arm answers, `SendLootRelease` when
    // there is no loot recipient and `SMSG_LOOT_RESPONSE` otherwise.
    //
    // Nothing starts sparkling because of this alone: `stored_dynamic_flags` derives
    // `UNIT_DYNFLAG_LOOTABLE` from the object's existence, but `observed_dynamic_flags` then masks
    // it per observer through `can_loot`, which refuses a window holding neither coin nor a visible
    // item — upstream's own `if (!lootStatus) return false;` — unless it is the fake window below.
    //
    // upstream: classic/src/game/Entities/Creature.cpp `Creature::PrepareBodyLootState` (:1067) +
    // classic/src/game/Loot/LootMgr.cpp `Loot::FillLoot` / `Loot::ShowContentTo` (:1459)
    world.sim.loot_state.loot.insert(creature_guid, rolled);
    // `Corpse.EmptyLootShow`: a corpse whose loot came up empty still sparkles, so a player opens
    // it and finds it bare — it exists so a mob with no drops is not instantly distinguishable from
    // one that has already been looted. Since e42ef12ef there is no roll: with the switch on EVERY
    // such corpse gets the fake window. It lives inside the `FillLoot`-succeeded-or-has-gold arm, so
    // a creature with no loot template and no coin takes the `FillLoot failed` exit instead and is
    // looted at once. The fake window leaves the corpse un-looted so the ordinary release path
    // closes it.
    // upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot`'s `LOOT_CORPSE` arm —
    // `if ((LootId && FillLoot(..)) || MaxLootGold > 0) { … if (isLootedForAll) { if
    // (sWorld.getConfig(CONFIG_BOOL_CORPSE_EMPTY_LOOT_SHOW)) { m_isFakeLoot = true; … } } }` (:1710-1722)
    let filled = world.sim.loot_state.store.has_creature_loot(loot_id) || max_gold > 0;
    let fake_loot = empty && filled && world.sim.config.corpse.empty_loot_show;
    if fake_loot && let Some(loot) = world.sim.loot_state.loot.get_mut(&creature_guid) {
        // upstream: `m_isFakeLoot = true;` — what lets `CanLoot` light the empty corpse.
        loot.fake = true;
    }
    if empty && !fake_loot {
        // A corpse that yields nothing is *already* looted the moment it hits the ground — which is
        // what puts the skinning flag on a beast whose template has no drops at all, and what
        // starts the short decay on a body nobody will ever open. Without this the corpse sits on
        // the ladder's bottom rung forever: never skinnable, never decaying early.
        // upstream: `Loot::CreateLoot`'s `LOOT_CORPSE` arm — both the `FillLoot` failure exit and
        // the `isLootedForAll` branch end in `SetLootStatus(CREATURE_LOOT_STATUS_LOOTED)`.
        set_loot_status(world, creature_guid, CreatureLootStatus::Looted, false);
        return;
    }
    setup_shared_loot(world, creature_guid, killer, threat_holders);
    world.broadcast_dynamic_flags(creature_guid);
}

/// The eligible loot owners of `target` when `looter` opens it: the looter's group members who are
/// `IsEligibleForLoot`, **looter first** (so the round-robin falls to them when no prior looter is
/// known). A looter with no group — or one whose group nobody else qualifies for — yields just
/// themselves, which is upstream's `m_ownerSet.size() <= 1` case.
///
/// A member is eligible when `Player::IsAtGroupRewardDistance` holds — anywhere on a dungeon or
/// raid map, else within the group reward radius, **alive or dead** (upstream has no alive test) —
/// or, for a creature, when it is on the creature's threat list. `threat_holders` is that list as
/// it stood at the kill: the corpse's own list is already cleared by the time the loot is rolled,
/// where upstream rolls it first ("must be done before threat list is cleared"). Callers looting a
/// game object pass an empty slice.
///
/// Empty only when the target has left the map. Callers that need a *shared-loot context* still
/// require two or more owners; this function does not apply that cut, because the conditional
/// roll-time gate needs the lone looter too.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SetGroupLootRight` — the group's member
/// slots filtered by `IsEligibleForLoot` (`IsAtGroupRewardDistance || HasThreat(looter)`);
/// classic/src/game/Entities/Player.cpp `Player::IsAtGroupRewardDistance`.
pub(crate) fn eligible_loot_owners(
    world: &MapState,
    target: ObjectGuid,
    looter: ObjectGuid,
    threat_holders: &[ObjectGuid],
) -> Vec<ObjectGuid> {
    let Some(target_pos) = world.sim.map.get(target).map(Entity::position) else {
        return Vec::new();
    };
    let in_dungeon = world.map_is_dungeon();
    let members = std::iter::once(looter).chain(
        world
            .sim
            .group_rosters
            .get(&looter)
            .into_iter()
            .flatten()
            .copied(),
    );
    let mut owners: Vec<ObjectGuid> = Vec::new();
    for member in members {
        let Some(Entity::Player(p)) = world.sim.map.get(member) else {
            continue;
        };
        let at_reward_distance = in_dungeon
            || distance_3d(&p.position, &target_pos)
                <= super::group_reward_distance(&world.sim.config);
        if at_reward_distance || threat_holders.contains(&member) {
            owners.push(member);
        }
    }
    owners
}

/// Whether a loot `condition_id` is satisfied by *any* of a loot window's `owners` — the gate a
/// conditional loot entry must pass to be rolled at all. An empty owner set admits everything,
/// matching the reference's `lootOwner == nullptr` arm (the entry is simply not gated then).
///
/// upstream: `LootTemplate::PlayerOrGroupFulfilsCondition` — the lone-owner shortcut and the
/// any-owner scan collapse into one `any`, since the lone owner *is* the loot owner here.
pub(crate) fn owners_fulfil_condition(
    world: &MapState,
    owners: &[ObjectGuid],
    condition: u32,
) -> bool {
    if owners.is_empty() {
        return true;
    }
    owners.iter().any(|guid| match world.sim.map.get(*guid) {
        Some(Entity::Player(player)) => world.condition_satisfied(condition, player),
        _ => false,
    })
}

/// The roll-time conditional gate for a window with a single owner — pickpocketing, skinning,
/// fishing, an opened container item, a battleground insignia. Each of those inserts exactly the
/// looting player into `m_ownerSet` and runs `NOT_GROUP_TYPE_LOOT`, so "the owner set" is one
/// player. upstream: the `LOOT_PICKPOCKETING` / `LOOT_SKINNING` / `LOOT_FISHING` arms of
/// `Loot::Loot` and `Loot::Loot(Player*, Item*, LootType)`.
pub(crate) fn looter_fulfils_condition(
    world: &MapState,
    looter: ObjectGuid,
    condition: u32,
) -> bool {
    match world.sim.map.get(looter) {
        Some(Entity::Player(player)) => world.condition_satisfied(condition, player),
        _ => true,
    }
}

/// Captures the shared-loot rules for a freshly looted corpse and starts rolls for any
/// above-threshold drops, when the killer's group has two or more eligible looters near it.
/// Solo kills (or a lone nearby member) get no context — the plain all-takeable window applies.
///
/// upstream: the group branch of `Loot::Loot` + `GroupLootRoll::TryToStart`.
pub(crate) fn setup_shared_loot(
    world: &mut MapState,
    corpse: ObjectGuid,
    killer: ObjectGuid,
    threat_holders: &[ObjectGuid],
) {
    let Some(cfg) = world.sim.loot_state.group.get(&killer).copied() else {
        return;
    };
    let owners = eligible_loot_owners(world, corpse, killer, threat_holders);
    if owners.len() < 2 {
        return;
    }
    // Master loot with no eligible master present falls back to group loot. upstream: the
    // `m_ownerSet.find(m_masterOwnerGuid)` check in `Loot::Loot`.
    let mut method = groups::LootMethod::from_code(cfg.method);
    let master = if method == groups::LootMethod::Master && owners.contains(&cfg.master) {
        cfg.master
    } else {
        if method == groups::LootMethod::Master {
            method = groups::LootMethod::Group;
        }
        ObjectGuid::default()
    };
    // Free-for-all leaves the group's rotation alone and the corpse with its tapper; every other
    // method takes the next turn. upstream: `SetGroupLootRight`'s `m_lootMethod != FREE_FOR_ALL`
    // gate, whose fall-through is `m_currentLooterGuid = player->GetObjectGuid()`.
    let current_looter = if method == groups::LootMethod::FreeForAll {
        killer
    } else {
        let members = group_member_slots(world, killer, &cfg);
        world
            .sim
            .loot_state
            .rotate_round_robin_looter(cfg.group_id, &members, &owners)
    };
    world.sim.loot_state.context.insert(
        corpse,
        LootContext {
            method,
            threshold: cfg.threshold,
            master,
            current_looter,
            owners,
            released: false,
            unreleased: HashSet::new(),
            rolls_checked: false,
        },
    );
    // A drop the current looter may not see is passed on to every other owner at once.
    // upstream: `Loot::FillLoot`'s owner loop — `if (playerGuid == m_currentLooterGuid)
    // lootItem->currentLooterPass = true;` for any item not `AllowedForPlayer` for them.
    let looter_view = loot_view(&world.sim, current_looter, corpse);
    if let Some(corpse_loot) = world.sim.loot_state.loot.get_mut(&corpse) {
        for slot in &mut corpse_loot.items {
            slot.current_looter_pass = looter_view
                .as_ref()
                .is_none_or(|view| !view.allowed_for_player(slot));
        }
    }
    // Above-threshold drops are rolled for when an owner first opens the corpse — see
    // [`group_check`].
}

/// The first opening of a shared corpse: starts a group / need-before-greed roll for every
/// above-threshold drop, among the owners the drop is allowed for. A drop allowed for one owner or
/// none is not rolled — it falls to the round-robin like an under-threshold one, so an owner who
/// fails its condition (or already holds the quest it starts) never gets a frame for it. Runs once
/// per corpse.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::GroupCheck` (:1502-1555) →
/// `GroupLootRoll::TryToStart` (:749-795) — `ROLL_NOT_VALID` for `!IsAllowed`, a roll only when
/// `playerCount > 1`, else `isUnderThreshold = true`
fn group_check(world: &mut MapState, corpse: ObjectGuid) {
    let Some(ctx) = world.sim.loot_state.context.get_mut(&corpse) else {
        return;
    };
    if ctx.rolls_checked {
        return;
    }
    ctx.rolls_checked = true;
    let (method, threshold, owners) = (ctx.method, ctx.threshold, ctx.owners.clone());
    if !matches!(
        method,
        groups::LootMethod::Group | groups::LootMethod::NeedBeforeGreed
    ) {
        return;
    }
    let need_before_greed = method == groups::LootMethod::NeedBeforeGreed;
    let rollable: Vec<loot::LootSlot> = world
        .sim
        .loot_state
        .loot
        .get(&corpse)
        .into_iter()
        .flat_map(|corpse_loot| corpse_loot.items.iter())
        // Quest items are forced takeable (never rolled) and free-for-all items go to each looter
        // directly; only plain over-threshold drops are rolled. upstream: the `freeForAll || QUEST
        // || quality < threshold → isUnderThreshold` gate in FillLoot.
        .filter(|slot| {
            !slot.looted && slot.quality >= threshold && !slot.needs_quest && !slot.free_for_all
        })
        .copied()
        .collect();
    // The owners still on the map, each with the view that answers `IsAllowed` for them.
    let views: Vec<(ObjectGuid, LootView)> = owners
        .iter()
        .filter_map(|&owner| loot_view(&world.sim, owner, corpse).map(|view| (owner, view)))
        .collect();
    for drop in rollable {
        let allowed: Vec<ObjectGuid> = views
            .iter()
            .filter(|(_, view)| view.allowed_for_player(&drop))
            .map(|&(owner, _)| owner)
            .collect();
        if allowed.len() > 1 {
            start_loot_roll(world, corpse, &drop, &allowed, need_before_greed);
        }
    }
}

/// Rolls (once) and shows a chest/node's loot window.
///
/// This is the **chest** arm, and chests are the one loot class upstream exempts from the
/// credential check: `Loot::ShowContentTo` runs `CanLoot` only under `if (!m_isChest)`, and
/// `m_isChest` is set for exactly `GAMEOBJECT_TYPE_CHEST` — which is the only `go_type` that
/// reaches this function. A chest grants loot right on the way in instead (`if (m_ownerSet.find(…)
/// == m_ownerSet.end()) SetGroupLootRight(plr)`), which is why a second player may take a herb node
/// or a treasure chest someone else opened first *once they release it*. So this path deliberately
/// calls [`send_loot_window`] rather than [`show_content_to`].
///
/// What the chest arm has in place of the credential check is the `IsInUse()` interlock, ported
/// below: the granted right does not let two players stand in the same chest at once.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot(Player*, GameObject*, LootType)`'s
/// `if (gameObject->GetGOInfo()->type == GAMEOBJECT_TYPE_CHEST) m_isChest = true;` + the
/// `Loot::ShowContentTo` else-arm.
pub(crate) fn open_chest_loot(
    world: &mut MapState,
    player_guid: ObjectGuid,
    object_guid: ObjectGuid,
    loot_id: u32,
) {
    if !matches!(world.sim.map.get(player_guid), Some(Entity::Player(_))) {
        return;
    }
    // A chest waiting out its restock is `GO_NOT_READY`, and upstream fills loot only from
    // `GO_READY` — it is standing there closed with nothing inside.
    // upstream: `Loot::Loot(Player*, GameObject*, LootType)`'s
    // `if (gameObject->GetLootState() == GO_READY && gameObject->IsSpawned())`.
    if world.sim.respawn.chest_restocks.contains_key(&object_guid) {
        return;
    }
    if !world.sim.loot_state.loot.contains_key(&object_guid) {
        let mut rng = rand::rng();
        // A chest grants loot right on the way in, and under `chest.groupLootRules` that right is
        // the opener's whole nearby group — so a conditional entry any of them satisfies stays in
        // the roll. upstream: `SetGroupLootRight(player)` ahead of `FillLoot` in the gameobject
        // `Loot::Loot` default arm.
        let owners = if chest_uses_group_loot_rules(world, object_guid) {
            eligible_loot_owners(world, object_guid, player_guid, &[])
        } else {
            vec![player_guid]
        };
        let conditions = |condition: u32| owners_fulfil_condition(world, &owners, condition);
        let rolled = world.sim.loot_state.store.roll_gameobject(
            loot_id,
            &world.sim.config.rate.drop,
            &conditions,
            &mut rng,
        );
        // An EMPTY roll still opens a window. Upstream is explicit about this — `Loot::ShowContentTo`
        // carries the comment "for item loot that might be empty we should not display error but
        // instead send empty loot window", and it always builds `SMSG_LOOT_RESPONSE` with
        // `GetLootContentFor` filling it "(may be empty)". Every one of its early exits still
        // answers the client: the credential failure sends a release, the in-use chest sends
        // LOOT_ERROR_LOCKED.
        //
        // Returning silently here left the client with no reply at all after the Opening cast had
        // already played, so it sat in the loot pose until something else reset it — in-game report
        // 98, "a rogue unlocking a chest gets stuck in the loot animation, almost 100% repro; .tele
        // and then moving clears it". A teleport clearing it is the tell: the lock was client-side
        // animation state waiting on a packet that never came.
        // upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1459-1499)
        world.sim.loot_state.clear_loot_rolls(object_guid);
        world.sim.loot_state.loot.insert(object_guid, rolled);
        // Under `chest.groupLootRules` the opener's group takes the loot right exactly as on a
        // corpse — the group's method and threshold, the round-robin turn, the master looter — so
        // the chest is shared by the same rules. upstream: `SetGroupLootRight(player)` in the
        // gameobject `Loot::Loot` default arm (`if (grp && (!m_isChest ||
        // chest.groupLootRules))`).
        if chest_uses_group_loot_rules(world, object_guid) {
            setup_shared_loot(world, object_guid, player_guid, &[]);
        }
    } else if let Some(ctx) = world.sim.loot_state.context.get_mut(&object_guid)
        && !ctx.owners.contains(&player_guid)
    {
        // A later opener of an already-opened shared chest joins its owners without changing the
        // group rules. upstream: `Loot::ShowContentTo`'s chest arm → `SetGroupLootRight(plr)` —
        // "chest was already opened so we dont have to change group type":
        // `m_ownerSet.emplace(player->GetObjectGuid())`.
        ctx.owners.push(player_guid);
    }
    if world.sim.loot_state.loot.contains_key(&object_guid) {
        // A chest is held by ONE looter at a time: while someone has its window open the object is
        // `IsInUse()` and every other opener is turned away with `LOOT_ERROR_LOCKED` ("Someone is
        // already looting that corpse"). The right the previous line grants is not what decides
        // this — a second player *is* granted loot right on a group-rules chest, and is still
        // refused the window until the first one releases.
        // upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo`'s chest arm (:1476) —
        // `if (static_cast<GameObject*>(m_lootTarget)->IsInUse()) { plr->SendLootError(m_guidTarget,
        // LOOT_ERROR_LOCKED); return; }`
        if world.gameobject_in_use(object_guid) {
            send_loot_error(world, player_guid, object_guid, LOOT_ERROR_LOCKED);
            return;
        }
        world
            .sim
            .loot_state
            .looting
            .insert(player_guid, object_guid);
        // The chest is now held, and swings its lid open for everyone watching.
        // upstream: `Loot::ShowContentTo`'s tail `SetPlayerIsLooting(plr)` →
        // `Loot::SetPlayerIsLooting` (:1207) → `SetInUse(true)` for a game-object target under
        // `m_lootType == LOOT_CORPSE || m_isChest`. A chest is the only game-object loot that
        // satisfies that condition — a fishing node is `LOOT_FISHING` — so this is the one site.
        world.set_gameobject_in_use(object_guid, true);
        // A shared chest's first opening starts its rolls, before the window is built so the
        // rolling drops already show as view-only. upstream: `if (m_lootMethod !=
        // NOT_GROUP_TYPE_LOOT && !m_isChecked) GroupCheck();`
        group_check(world, object_guid);
        send_loot_window(world, player_guid, object_guid, loot::client_loot::CORPSE);
        // The master looter of a master-loot chest gets the candidate list. upstream:
        // `GroupCheck`'s `SMSG_LOOT_MASTER_LIST` to `masterLooter`.
        maybe_send_master_list(world, player_guid, object_guid);
    }
}

/// How long an emptied chest waits before refilling in place, or `None` when it despawns instead.
///
/// A chest restocks when its template carries `chest.chestRestockTime` (`data2`) and is **not**
/// `chest.consumable` (`data3`) — 86 of the 130 shipped restocking chest templates. Anything else
/// (every vein and herb node among them, none of which carries a restock time) keeps the despawn.
///
/// upstream: `GameObject::Update`'s `GO_JUST_DEACTIVATED` chest arm —
/// `if (!m_goInfo->chest.consumable && m_goInfo->chest.chestRestockTime)`.
fn chest_restock_delay(world: &MapState, object_guid: ObjectGuid) -> Option<Duration> {
    /// `gameobject_template.data2` for `GAMEOBJECT_TYPE_CHEST`. upstream: GameObject.h `chest`.
    const RESTOCK_TIME: usize = 2;
    /// `gameobject_template.data3` for `GAMEOBJECT_TYPE_CHEST`. upstream: GameObject.h `chest`.
    const CONSUMABLE: usize = 3;
    let Some(Entity::GameObject(go)) = world.sim.map.get(object_guid) else {
        return None;
    };
    if go.go_type != entities::go_type::CHEST || go.data[CONSUMABLE] != 0 {
        return None;
    }
    match go.data[RESTOCK_TIME] {
        0 => None,
        secs => Some(Duration::from_secs(u64::from(secs))),
    }
}

/// Writes a container item's current loot window to `item_loot`, so an opened-but-unemptied lockbox
/// (clam, sack) still holds its contents after a relog. A no-op for any target that is not an item.
///
/// Called on every change to the window — opened, an item taken, the coin taken — because that is
/// what upstream's `ITEM_LOOT_CHANGED` state amounts to once its save cycle is unrolled: the row set
/// is always the *remaining* contents. An emptied window writes no rows, and a destroyed container
/// takes its rows with it through the `item_instance` cascade.
///
/// A disenchant window is keyed by an item guid too and is deliberately excluded — it is
/// `ITEM_LOOT_TEMPORARY` upstream and never saved. The two are told apart by
/// [`LootState::persistent_item_loot`], which only [`open_item_loot`] and the login restore fill.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::SaveToDB`'s `ITEM_LOOT_CHANGED` arm +
/// `Loot::GetLootItemsListFor`.
pub(crate) fn persist_item_loot_window(world: &MapState, item_guid: ObjectGuid) {
    // Only a container opened through `CMSG_OPEN_ITEM` persists; a disenchant window shares the
    // keying but is `ITEM_LOOT_TEMPORARY` upstream and never reaches the database.
    if !item_guid.is_item()
        || !world
            .sim
            .loot_state
            .persistent_item_loot
            .contains(&item_guid)
    {
        return;
    }
    let Some(item_loot) = world.sim.loot_state.loot.get(&item_guid) else {
        // The window is gone (emptied, or force-closed): clear the rows so a relog does not
        // resurrect it. upstream: the `ITEM_LOOT_REMOVED` delete.
        let pool = world.sim.pool.clone();
        let counter = item_guid.counter();
        crate::persist::submit(u64::from(counter), async move {
            if let Err(err) = entities::delete_item_loot(&pool, counter).await {
                tracing::error!(?item_guid, ?err, "could not clear persisted item loot");
            }
        });
        return;
    };
    // Only the owner's own window is persisted; upstream writes `GetLootItemsListFor(owner)`.
    let Some(owner) = item_loot.owner else {
        return;
    };
    let mut rows = Vec::with_capacity(item_loot.items.len() + 1);
    if item_loot.gold != 0 {
        // "save money as 0 itemid data". upstream: `Item::SaveToDB`'s gold insert.
        rows.push(entities::ItemLootRow {
            item_id: 0,
            amount: item_loot.gold,
            random_property: 0,
        });
    }
    rows.extend(
        item_loot
            .items
            .iter()
            .filter(|slot| !slot.looted)
            .map(|slot| entities::ItemLootRow {
                item_id: slot.item,
                amount: slot.count,
                random_property: i32::try_from(slot.random_property_id).unwrap_or(0),
            }),
    );
    let pool = world.sim.pool.clone();
    let counter = item_guid.counter();
    let owner_counter = owner.counter();
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::save_item_loot(&pool, counter, owner_counter, &rows).await {
            tracing::error!(?item_guid, ?err, "could not persist item loot window");
        }
    });
}

/// Takes `player`'s still-open container windows off this map and hands them back to the player, so
/// the map it arrives on rebuilds them.
///
/// A container's loot is rolled exactly once, when it is first opened, and then lives in the map's
/// [`LootState`] until it is emptied. Upstream has no equivalent step: the window hangs off the
/// `Item` in the player's inventory (`Item::m_loot`) and `Player::TeleportTo` moves that same live
/// object across maps, so a portal, boat or hearthstone never touches it. Keying the window on the
/// *map* instead means it has to be carried explicitly — otherwise a cross-map hop dropped it, and
/// although the `item_loot` rows survived, nothing read them again until the next login. The
/// abandoned entries also outlived the player in the map they left.
///
/// The carrier is the same [`loot::PersistedItemLoot`] the login path uses, so the arrival rebuilds
/// the window through the one restore path ([`LootStore::restore_item_loot`]); already-looted slots
/// drop out exactly as they do when the window is written to `item_loot`. **No database write
/// happens here**: the rows are already current (every take rewrites them) and must survive, so this
/// deliberately does not go through [`persist_item_loot_window`], whose gone-window arm would delete
/// them.
///
/// A logout runs this too — the carried `Player` is then dropped rather than re-entered, which
/// costs nothing and keeps the map's loot state from holding windows for players who have left.
///
/// upstream: classic/src/game/Entities/Item.h `Item::m_loot`, carried across maps by
/// `Player::TeleportTo` (which moves the live `Player` and its items, not a reload).
pub(crate) fn carry_item_loot_windows(world: &mut MapState, player: ObjectGuid) {
    // Only persistent container windows travel; a disenchant window shares the item keying but is
    // `ITEM_LOOT_TEMPORARY` upstream and dies with the session.
    let owned: Vec<ObjectGuid> = world
        .sim
        .loot_state
        .persistent_item_loot
        .iter()
        .copied()
        .filter(|item| {
            world
                .sim
                .loot_state
                .loot
                .get(item)
                .is_some_and(|window| window.owner == Some(player))
        })
        .collect();
    if owned.is_empty() {
        return;
    }
    let mut carried = Vec::with_capacity(owned.len());
    for item_guid in owned {
        world.sim.loot_state.persistent_item_loot.remove(&item_guid);
        let Some(window) = world.sim.loot_state.loot.remove(&item_guid) else {
            continue;
        };
        let drops: Vec<(u32, u32, u32)> = window
            .items
            .iter()
            .filter(|slot| !slot.looted)
            .map(|slot| (slot.item, slot.count, slot.random_property_id))
            .collect();
        // An emptied window has nothing to rebuild; its rows are already gone.
        if window.gold == 0 && drops.is_empty() {
            continue;
        }
        carried.push(loot::PersistedItemLoot {
            item_guid,
            gold: window.gold,
            drops,
        });
    }
    if let Some(Entity::Player(player)) = world.sim.map.get_mut(player) {
        // The login load fills this too, and it is consumed at the first `enter`, so it is empty
        // for a player who has been on a map — an append would be equivalent, but assigning says
        // plainly that these are the windows this departure is handing over.
        player.restored_item_loot = carried;
    }
}

/// Whether a chest hands loot right to the opener's whole group rather than to the opener alone —
/// `chest.groupLootRules` (`data15`). False for anything that is not a chest.
///
/// upstream: `Loot::SetGroupLootRight` — `if (grp && (!m_isChest || …chest.groupLootRules))`.
fn chest_uses_group_loot_rules(world: &MapState, object_guid: ObjectGuid) -> bool {
    /// `gameobject_template.data15` for `GAMEOBJECT_TYPE_CHEST`. upstream: GameObject.h `chest`.
    const GROUP_LOOT_RULES: usize = 15;
    matches!(
        world.sim.map.get(object_guid),
        Some(Entity::GameObject(go))
            if go.go_type == entities::go_type::CHEST && go.data[GROUP_LOOT_RULES] != 0
    )
}

/// Rolls (once) and shows an openable container item's loot window (clams, spice bags), keyed by
/// the item's guid and rolled from its `item_template` entry. The container is destroyed when
/// emptied (see [`release_loot`]). upstream: `HandleOpenItemOpcode`'s
/// `new Loot(pUser, pItem, LOOT_PICKPOCKETING)` + `ShowContentTo`.
pub(crate) fn open_item_loot(
    world: &mut MapState,
    player_guid: ObjectGuid,
    item_guid: ObjectGuid,
    item_entry: u32,
) {
    if !matches!(world.sim.map.get(player_guid), Some(Entity::Player(_))) {
        return;
    }
    if !world.sim.loot_state.loot.contains_key(&item_guid) {
        let mut rng = rand::rng();
        let conditions = |condition: u32| looter_fulfils_condition(world, player_guid, condition);
        let mut rolled = world.sim.loot_state.store.roll_item(
            item_entry,
            &world.sim.config.rate.drop,
            &conditions,
            &mut rng,
        );
        if rolled.items.is_empty() && rolled.gold == 0 {
            return; // no item_loot_template rows and no coin — nothing to open
        }
        // The opener is the loot's whole owner set. upstream: `Loot::Loot(Player*, Item*, …)` —
        // `m_ownerSet.insert(player->GetObjectGuid()); m_lootMethod = NOT_GROUP_TYPE_LOOT;`.
        rolled.owner = Some(player_guid);
        world.sim.loot_state.clear_loot_rolls(item_guid);
        world.sim.loot_state.loot.insert(item_guid, rolled);
        world.sim.loot_state.persistent_item_loot.insert(item_guid);
        // The contents are rolled exactly once, here: persist them so walking away (or logging out)
        // with the window still full does not seal the container on empty.
        // upstream: `HandleOpenItemOpcode`'s `item->SetLootState(ITEM_LOOT_CHANGED)`.
        persist_item_loot_window(world, item_guid);
    }
    if world.sim.loot_state.loot.contains_key(&item_guid) {
        show_content_to(
            world,
            player_guid,
            item_guid,
            loot::client_loot::PICKPOCKETING,
        );
    }
}

/// upstream: ObjectDefines.h `INTERACTION_DISTANCE` — the floor the loot range never drops below.
const INTERACTION_DISTANCE: f32 = 5.0;

/// Whether a loot request `distance_sq` away is refused against a reach of `max_dist` yards. The
/// separation is measured in 3D and compared *squared*, so no square root is taken and a body
/// straight below a ledge is out of reach even when it is directly under your feet on the map.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` —
/// `if (range * range < _player->GetDistance(target, true, DIST_CALC_NONE))`
fn out_of_loot_range(max_dist: f32, distance_sq: f32) -> bool {
    max_dist * max_dist < distance_sq
}

/// How far a *unit* may be looted from. The window is edge-to-edge — a large corpse (Onyxia) is
/// lootable from further out than a rat is, because both bodies' combat reach counts — but it never
/// shrinks below the flat interaction distance.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` —
/// `range = max(5, unit->GetCombatReach() + 4/3 + player->GetCombatReach())`
fn unit_loot_range(player_reach: f32, target_reach: f32) -> f32 {
    /// The handler writes `4.f / 3.f` inline rather than reusing `BASE_MELEERANGE_OFFSET` (1.33f),
    /// so the port keeps the same literal. upstream: LootHandler.cpp:122/134.
    const MELEE_OFFSET: f32 = 4.0 / 3.0;
    INTERACTION_DISTANCE.max(target_reach + MELEE_OFFSET + player_reach)
}

/// How far a *player corpse* may be looted from: a flat five yards, whoever is looting and whatever
/// they are. Neither reach widens it — the reference writes the bare literal `float range = 5.f` in
/// the corpse arm instead of the `max(5, reach + 4/3 + reach)` the unit and game-object arms share,
/// so a tauren gets no more room over a body than a gnome does.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` — the
/// `lguid.IsCorpse()` arm
const CORPSE_LOOT_RANGE: f32 = 5.0;

/// The coin a stripped insignia leaves on a dead player's bones, scaled from the victim's level.
///
/// This is the *only* thing bones hold in Warsong Gulch and Arathi Basin: their
/// `battleground_template.PlayerSkinReflootId` is `0`, so the reference loot roll yields nothing and
/// the purse is the whole window. Alterac Valley is the one battleground that also drops items.
///
/// `roll` is upstream's `urand(50, 150)`; the whole expression is evaluated in floating point and
/// truncated exactly once at the end, as the reference's single `(uint32)` cast does.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot(Player*, Corpse*, LootType)` —
/// `m_gold = (uint32)(urand(50, 150) * 0.016f * pow(((float)pLevel) / 5.76f, 2.5f) *
/// sWorld.getConfig(CONFIG_FLOAT_RATE_DROP_MONEY))`
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the reference truncates the same product into a uint32; the inputs are a small \
              positive roll, a level and a configured rate"
)]
pub(crate) fn insignia_gold(roll: u32, level: u8, money_rate: f32) -> u32 {
    /// upstream: the `0.016f` factor of the money formula.
    const SCALE: f32 = 0.016;
    /// upstream: the `5.76f` level divisor.
    const LEVEL_DIVISOR: f32 = 5.76;
    /// upstream: the `2.5f` exponent.
    const EXPONENT: f32 = 2.5;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a 50..=150 roll is exact in f32"
    )]
    let roll = roll as f32;
    (roll * SCALE * (f32::from(level) / LEVEL_DIVISOR).powf(EXPONENT) * money_rate) as u32
}

/// What a `CMSG_LOOT` guid resolves to on this map, and how far its looter may stand from it.
///
/// upstream: the object classes `WorldSession::HandleLootOpcode` range-checks, resolved through the
/// same lookups `LootMgr::GetLoot`'s switch then uses to reach the object's `m_loot`
enum LootTarget {
    /// A body standing at `position`, lootable from `range` yards.
    Present { position: Position, range: f32 },
    /// The guid names nothing this map can serve a loot window for. Upstream range-checks only what
    /// it finds and then lets `GetLoot` return `nullptr`, so the request dies without a window and
    /// without an error — but still interrupts the looter's cast.
    Missing,
}

/// Resolves a `CMSG_LOOT` target: the creature corpse whose drops are the everyday case, or — the
/// arm this port had no counterpart for at all — a *player's* body, which lives in the corpse store
/// rather than the entity map and so was never found by a lookup that only asked `sim.map`.
///
/// A game-object or item guid resolves to [`LootTarget::Missing`]: those two arms of upstream's
/// switch are reached through their own handlers here (`CMSG_GAMEOBJ_USE` → [`open_chest_loot`],
/// `CMSG_OPEN_ITEM` → [`open_item_loot`]), which is where their windows are opened, so a bare
/// `CMSG_LOOT` naming one is deliberately not served rather than half-served.
///
/// upstream: `LootMgr::GetLoot`'s `HIGHGUID_UNIT` / `HIGHGUID_CORPSE` arms (`GetCreature` /
/// `GetCorpse`) + the matching range checks in `WorldSession::HandleLootOpcode`
fn loot_target(world: &MapState, looter: ObjectGuid, target: ObjectGuid) -> LootTarget {
    if let Some(Entity::Creature(creature)) = world.sim.map.get(target) {
        return LootTarget::Present {
            position: creature.position,
            range: unit_loot_range(world.combat_reach(looter), world.combat_reach(target)),
        };
    }
    // upstream: `player->GetMap()->GetCorpse(lguid)` — one lookup covering a resurrectable body and
    // the battleground bones an enemy stripped the insignia from alike.
    if let Some(corpse) = world.sim.corpse.corpse_or_bones(target) {
        return LootTarget::Present {
            position: corpse.position,
            range: CORPSE_LOOT_RANGE,
        };
    }
    LootTarget::Missing
}

/// Opens a body's loot window (`CMSG_LOOT`): the cheat ladder, the range gate its object class
/// earns ([`loot_target`]), then the window itself.
///
/// The name is history — the target is any lootable body, and since the corpse arm landed that
/// includes a *player's*: the bones an enemy stripped the insignia off in a battleground are a
/// `HIGHGUID_CORPSE` guid living in the corpse store, not a creature in the entity map, and a
/// `CMSG_LOOT` naming one used to be dropped on the floor here — no window, no error, no log.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` +
/// `LootMgr::GetLoot` / `Loot::ShowContentTo`
pub(crate) fn loot_corpse(world: &mut MapState, player_guid: ObjectGuid, target: ObjectGuid) {
    // upstream: LootMgr.h `LootError`. Sent via SMSG_LOOT_RESPONSE so the client always
    // leaves the loot kneel animation it started on CMSG_LOOT — even when the request is
    // refused.
    const LOOT_ERROR_TOO_FAR: u8 = 4;
    const LOOT_ERROR_NOTSTANDING: u8 = 8;
    const LOOT_ERROR_STUNNED: u8 = 9;
    const LOOT_ERROR_PLAYER_NOT_FOUND: u8 = 10;

    let Some(Entity::Player(looter)) = world.sim.map.get(player_guid) else {
        return;
    };
    let looter_pos = looter.position;
    let dead = looter.is_dead();
    let sitting = looter.stand_state != 0;
    // Loot preconditions, in the reference's order — the cheat checks come first, the range check
    // last, so a stunned player out of range hears about the stun.
    // upstream: HandleLootOpcode's IsAlive / IsInWorld / !IsStandState / IsStunned ladder.
    // A dead player is refused with `LOOT_ERROR_PLAYER_NOT_FOUND`, as vMaNGOS does: upstream's bare
    // `if (!_player->IsAlive()) return;` leaves the client in the loot kneel it entered on
    // `CMSG_LOOT`. See `UPSTREAM_BUGS.md` (A dead looter is refused in silence).
    if dead {
        send_loot_error(world, player_guid, target, LOOT_ERROR_PLAYER_NOT_FOUND);
        return;
    }
    if sitting {
        send_loot_error(world, player_guid, target, LOOT_ERROR_NOTSTANDING);
        return;
    }
    if world
        .sim
        .aura
        .book
        .has_kind(player_guid, auras::AURA_MOD_STUN)
    {
        send_loot_error(world, player_guid, target, LOOT_ERROR_STUNNED);
        return;
    }
    // The target is resolved only now, after the cheat ladder — a stunned player hears about the
    // stun whether or not the guid they named is even on this map, exactly as upstream orders it.
    let found = loot_target(world, player_guid, target);
    if let LootTarget::Present { position, range } = found
        && out_of_loot_range(range, distance_3d_sq(&looter_pos, &position))
    {
        send_loot_error(world, player_guid, target, LOOT_ERROR_TOO_FAR);
        return;
    }
    // Opening the window breaks stealth (`Player::DoLoot`); the non-melee cast is interrupted
    // whether or not there was anything to open, because upstream does it after the
    // `if (Loot* loot = sLootMgr.GetLoot(...))` block, not inside it.
    // upstream: Player::DoLoot (RemoveAurasWithInterruptFlags LOOTING) + InterruptNonMeleeSpells.
    //
    // A window needs BOTH the object and its loot: upstream reaches the loot *through* the object
    // (`bones->m_loot`), so a body that has left the world takes its loot with it however long this
    // port's loot map outlives the guid.
    if matches!(found, LootTarget::Present { .. })
        && world.sim.loot_state.loot.contains_key(&target)
    {
        // `_player->DoLoot()` runs on the `if (Loot* loot = …)` — before `ShowContentTo`, and so
        // before the credential check: even a refused request drops stealth.
        world.break_stealth(player_guid);
        if show_content_to(world, player_guid, target, loot::client_loot::CORPSE) {
            maybe_send_master_list(world, player_guid, target);
        }
    } else {
        // The client already entered its loot-kneel animation on `CMSG_LOOT`: if a party member
        // just emptied the corpse or the body vanished before the packet landed, returning in
        // silence leaves the 1.12.1 client permanently stuck kneeling and unable to loot until
        // logout. Always send `SMSG_LOOT_RELEASE_RESPONSE` (and resync creature sparkles) so the
        // client exits the loot state cleanly.
        send_release_for(world, player_guid, target);
        if target.is_creature() && matches!(found, LootTarget::Present { .. }) {
            world.broadcast_dynamic_flags(target);
        }
    }
    world.interrupt_cast(player_guid);
}

/// `member`'s group's member slots in group order: their roster (the OTHER members, in group order)
/// with `member` put back at its own slot. upstream: `Group::GetMemberSlots`.
fn group_member_slots(world: &MapState, member: ObjectGuid, cfg: &GroupLootCfg) -> Vec<ObjectGuid> {
    let mut members = world
        .sim
        .group_rosters
        .get(&member)
        .cloned()
        .unwrap_or_default();
    members.insert(usize::from(cfg.member_slot).min(members.len()), member);
    members
}

/// The corpse's current looter walking away releases every item they were holding — including one
/// a roll winner kept reserved, since that winner IS the current looter by then — to every owner.
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` — `if (player->GetObjectGuid() ==
/// m_currentLooterGuid)` marking each unblocked item `isReleased`.
fn release_for_all_owners(world: &mut MapState, player_guid: ObjectGuid, target: ObjectGuid) {
    if let Some(ctx) = world.sim.loot_state.context.get_mut(&target)
        && ctx.current_looter == player_guid
    {
        ctx.released = true;
        ctx.unreleased.clear();
    }
}

/// Re-scopes a part-taken hide's entitlement when its skinner walks away: from the skinner alone
/// to **their whole group** (or back to just them when ungrouped), free-for-all.
///
/// This is upstream's one rewrite of a live owner set. It rebuilds it on the spot —
/// `m_ownerSet.clear()`, then every member of the skinner's group, then
/// `m_lootMethod = FREE_FOR_ALL` — so the remainder is not "on offer to everyone" (the port's
/// previous reading, which let `can_loot` fall through to the corpse's *tapper*, a different
/// player entirely) and not still the skinner's alone. The port expresses it as a [`LootContext`]
/// whose method is [`groups::LootMethod::FreeForAll`], which `can_loot` returns `true` on the
/// moment the viewer is found in `owners`.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release`'s `LOOT_SKINNING` else-arm
/// (:1408-1421).
fn offer_abandoned_hide_to_group(world: &mut MapState, skinner: ObjectGuid, target: ObjectGuid) {
    // `group_rosters` holds the OTHER members, so the skinner is added back in.
    let owners = match world.sim.group_rosters.get(&skinner) {
        Some(roster) if !roster.is_empty() => {
            let mut members = roster.clone();
            members.push(skinner);
            members
        }
        _ => vec![skinner],
    };
    world.sim.loot_state.context.insert(
        target,
        LootContext {
            method: groups::LootMethod::FreeForAll,
            threshold: 0,
            master: ObjectGuid::default(),
            current_looter: ObjectGuid::default(),
            owners,
            released: true,
            unreleased: HashSet::new(),
            rolls_checked: true,
        },
    );
}

/// Opens a loot window for `viewer` — **the** funnel every loot class goes through, and the one
/// place the credential check lives.
///
/// A viewer with no claim on the loot gets a *release* and no window, exactly as upstream refuses
/// them: `SendReleaseFor` closes the kneel the client started on its own and the loot stays shut.
/// Without this a third player who walks up to a battleground corpse, a robbed pocket or a
/// half-skinned hide and sends `CMSG_LOOT` at it is handed the window — the port had ported
/// [`can_loot`] but wired it only to the observer sparkle, so the credential was computed and then
/// not enforced anywhere.
///
/// Two details are upstream's and not arbitrary:
///
/// * the check is skipped when the loot holds **no items**, so a coin-only or picked-clean window
///   still opens (upstream's `!m_lootItems.empty() &&`);
/// * a refused viewer is **not** recorded in `m_playersLooting`, so the release/notify machinery
///   never treats them as an opener — which is why the `looting` insert happens here, after the
///   gate, rather than at each call site.
///
/// Returns whether the window was shown, so a caller with more to send (the master-looter list)
/// knows to stay quiet on a refusal.
///
/// Chests are upstream's one exemption — `Loot::ShowContentTo`'s `if (!m_isChest)` — and reach
/// their window through [`open_chest_loot`], which does not come through here.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp [`Loot::ShowContentTo`] (:1459) — the non-chest arm.
pub(crate) fn show_content_to(
    world: &mut MapState,
    viewer: ObjectGuid,
    target: ObjectGuid,
    client_type: u8,
) -> bool {
    let has_items = world
        .sim
        .loot_state
        .loot
        .get(&target)
        .is_some_and(|target_loot| !target_loot.items.is_empty());
    if has_items && !can_loot(&world.sim, viewer, target) {
        send_release_for(world, viewer, target);
        if target.is_creature() {
            world.broadcast_dynamic_flags(target);
        }
        // upstream logs this as an error: reaching it means the client asked for a window it was
        // never offered (a cheat, or loot rights out of step with what the client was shown).
        // The refusal itself is the faithful, correct answer.
        tracing::warn!(
            viewer = viewer.raw(),
            target = target.raw(),
            "loot window refused: no credential"
        );
        return false;
    }
    // upstream: `m_playersOpened.emplace(plr->GetObjectGuid())` / `SetPlayerIsLooting(plr)`.
    world.sim.loot_state.looting.insert(viewer, target);
    // The first opening of a shared corpse starts its rolls, before the window is built so the
    // rolling drops already show as view-only. upstream: `if (m_lootMethod != NOT_GROUP_TYPE_LOOT
    // && !m_isChecked) GroupCheck();`
    group_check(world, target);
    send_loot_window(world, viewer, target, client_type);
    // The looter is guaranteed time to go through the window. upstream:
    // classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1503-1504,
    // `if (m_lootTarget) m_lootTarget->InspectingLoot();`).
    world.sim.corpse.inspecting_loot(target);
    true
}

/// Serializes a corpse/object's loot window exactly as `viewer` sees it — the per-viewer quest /
/// condition / free-for-all visibility gate plus the group slot-type rules (round-robin,
/// threshold, master, roll-in-progress) — and sends it. A solo (ungrouped) window shows every
/// item the viewer is *allowed* to see as takeable. The credential gate that decides whether the
/// window may be sent at all lives in [`show_content_to`]. upstream: `Loot::ShowContentTo` →
/// `Loot::GetLootContentFor`.
pub(crate) fn send_loot_window(
    world: &MapState,
    viewer: ObjectGuid,
    corpse: ObjectGuid,
    client_type: u8,
) {
    let view = loot_view(&world.sim, viewer, corpse);
    let Some(corpse_loot) = world.sim.loot_state.loot.get(&corpse) else {
        return;
    };
    let (opcode, body) = match &view {
        Some(view) => corpse_loot.response_for(corpse, client_type, |slot| view.slot_type(slot)),
        // No view only when the viewer is not a player; fall back to an all-takeable window.
        None => corpse_loot.response(corpse, client_type),
    };
    world.send_raw(viewer, opcode, body);
}

/// Every player with `corpse`'s loot window open, in guid order (the port keeps the reverse index
/// — window owner → corpse — so this is the scan that recovers the forward set).
///
/// upstream: classic/src/game/Loot/LootMgr.h `Loot::m_playersLooting`
fn window_openers(
    looting: &HashMap<ObjectGuid, ObjectGuid>,
    corpse: ObjectGuid,
) -> Vec<ObjectGuid> {
    let mut openers: Vec<ObjectGuid> = looting
        .iter()
        .filter(|&(_, &open)| open == corpse)
        .map(|(&player, _)| player)
        .collect();
    openers.sort_unstable();
    openers
}

/// Who must be told that a loot window slot vanished. A plain drop is removed from *every* open
/// window on that corpse — a group member watching the same corpse sees the line disappear as the
/// looter takes it — while a free-for-all (multi-drop) item is only removed from the looter's own
/// window, because it is still there for everyone else.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SendItem` — `NotifyItemRemoved(lootSlot)`
/// (all of `m_playersLooting`) vs. `NotifyItemRemoved(target, lootSlot)` for `freeForAll`
fn removal_recipients(
    looting: &HashMap<ObjectGuid, ObjectGuid>,
    corpse: ObjectGuid,
    taker: ObjectGuid,
    free_for_all: bool,
) -> Vec<ObjectGuid> {
    if free_for_all {
        return vec![taker];
    }
    window_openers(looting, corpse)
}

/// Sends `SMSG_LOOT_REMOVED` for a slot that has just been taken, to each window
/// [`removal_recipients`] names.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::NotifyItemRemoved`
fn notify_item_removed(
    world: &MapState,
    corpse: ObjectGuid,
    window_slot: u8,
    taker: ObjectGuid,
    free_for_all: bool,
) {
    for viewer in removal_recipients(&world.sim.loot_state.looting, corpse, taker, free_for_all) {
        let (opcode, body) = wire::server::loot::loot_removed(window_slot);
        world.send_raw(viewer, opcode, body);
    }
}

/// How one `CMSG_AUTOSTORE_LOOT_ITEM` click resolves. Upstream answers a slot that is not in the
/// loot at all differently from one the clicker simply has no right to, and force-closes the
/// desynced window in *both* cases.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleAutostoreLootItemOpcode`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutostoreGate {
    /// The slot may be stored to the clicker.
    Store,
    /// No such window slot in this loot: `SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND)` *and*
    /// `Loot::Release`.
    NotFound,
    /// The slot exists but is already taken / blocked by a roll / not this viewer's to take:
    /// `Loot::Release` alone — upstream logs the attempt and sends no equip error.
    NoRight,
}

/// Classifies one autostore click. `looted` is `None` when the loot has no such window slot at all
/// (upstream's `Loot::GetLootItemInSlot`, which deliberately looks the slot up "without any right
/// check" and without regard for the looted flag), `Some(taken)` otherwise; `slot_type` is the
/// [`loot::slot_type`] this viewer sees for it (`None` = hidden = `MAX_LOOT_SLOT_TYPE`).
///
/// An already-taken slot lands in [`AutostoreGate::NoRight`], not `NotFound`: upstream clears the
/// item's `allowedGuid` when it is looted, so `IsAllowed` — and with it
/// `GetSlotTypeForSharedLoot` — reports `MAX_LOOT_SLOT_TYPE` and the click falls into the
/// no-right arm. `LOOT_SLOT_MASTER` stores: the reject list is only
/// `isBlocked || VIEW || REQS || MAX_LOOT_SLOT_TYPE`, so the master looter may take an
/// above-threshold drop straight out of their own window.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleAutostoreLootItemOpcode`
fn autostore_gate(looted: Option<bool>, slot_type: Option<u8>) -> AutostoreGate {
    match looted {
        None => AutostoreGate::NotFound,
        Some(true) => AutostoreGate::NoRight,
        Some(false) => match slot_type {
            Some(loot::slot_type::NORMAL | loot::slot_type::MASTER) => AutostoreGate::Store,
            _ => AutostoreGate::NoRight,
        },
    }
}

/// Stores one item from the open loot window into the player's backpack
/// (`CMSG_AUTOSTORE_LOOT_ITEM`).
///
/// upstream: `WorldSession::HandleAutostoreLootItemOpcode` + `Player::StoreNewItem`.
pub(crate) fn store_loot_item(world: &mut MapState, player_guid: ObjectGuid, window_slot: u8) {
    let Some(&corpse) = world.sim.loot_state.looting.get(&player_guid) else {
        return;
    };
    // The slot is looked up ignoring rights *and* the looted flag, exactly as `GetLootItemInSlot`
    // does, so a stale click can be told apart from a click on a slot that never existed.
    let found = world
        .sim
        .loot_state
        .loot
        .get(&corpse)
        .and_then(|corpse_loot| {
            corpse_loot
                .items
                .iter()
                .find(|slot| slot.slot == window_slot)
                .copied()
        });
    // The viewer may only take a slot their per-viewer view renders as `NORMAL` (or `MASTER`, when
    // they are the master looter) — a quest item they don't need, a conditional item they don't
    // satisfy, an already-taken free-for-all item, or (under a group) a rolling / not-your-turn
    // item is rejected. upstream: the `GetSlotTypeForSharedLoot` guard.
    let slot_type =
        found.and_then(|slot| loot_view(&world.sim, player_guid, corpse)?.slot_type(&slot));
    let gate = autostore_gate(found.map(|slot| slot.looted), slot_type);
    let (AutostoreGate::Store, Some(slot)) = (gate, found) else {
        // A client/server slot desync (the client thinks a looted/absent/not-yet-yours slot is
        // takeable) force-closes the stale window instead of being silently dropped; only the
        // never-existed slot also draws an equip error.
        // upstream: HandleAutostoreLootItemOpcode's SendEquipError(EQUIP_ERR_ITEM_NOT_FOUND) +
        // `loot->Release(_player)` and, on the no-right arm, `loot->Release(_player)` alone.
        if gate == AutostoreGate::NotFound {
            world.inventory_fail(player_guid, inventory::fail::NOT_FOUND);
        }
        release_loot(world, player_guid, corpse);
        return;
    };
    // A loot grant obeys the same unique / `MaxCount` carry limits as any store: a second copy
    // of a truly-unique (`MaxCount == 1`) item is refused here — the drop stays on the corpse and
    // the client shows "you can only carry…" — instead of being consumed and silently lost. The
    // generic `give_item` path only checks free slots, so without this gate the second unique
    // both leaves the corpse and lands in the bag. upstream:
    // `HandleAutostoreLootItemOpcode`'s `CanStoreNewItem` gate before `StoreNewItem`.
    let carry_err = if let Some(Entity::Player(player)) = world.sim.map.get(player_guid) {
        // guid 0 never collides with a real item, so `carry_limits` counts every existing copy.
        entities::make_new_item(
            0,
            slot.item,
            slot.count,
            BUILTIN_BAG,
            BACKPACK_START,
            &world.sim.loot_state.store,
        )
        .and_then(|candidate| inventory::carry_limits(player, &candidate, false).err())
    } else {
        None
    };
    if let Some(code) = carry_err {
        world.inventory_fail(player_guid, code);
        return;
    }
    match world.give_loot_item(player_guid, slot.item, slot.count, slot.random_property_id) {
        Ok(()) => {
            if slot.free_for_all {
                world
                    .sim
                    .loot_state
                    .take_ffa_slot(player_guid, corpse, window_slot);
            } else {
                world.sim.loot_state.mark_looted(corpse, window_slot);
            }
            notify_item_removed(world, corpse, window_slot, player_guid, slot.free_for_all);
            // A container item's window shrank: rewrite what is left, so the taken drop is not
            // handed out again after a relog. upstream: `Item::SetLootState(ITEM_LOOT_CHANGED)`
            // on the loot-item take path.
            persist_item_loot_window(world, corpse);
        }
        Err(code) => world.inventory_fail(player_guid, code),
    }
}

/// A snapshot of how `viewer` sees `corpse`'s loot, or `None` when the viewer is not a player
/// (the only case we cannot resolve quest/condition visibility for). Resolves the per-viewer
/// quest-needs, satisfied conditions, and already-taken free-for-all slots, plus the group's
/// shared-loot rules when the corpse has a [`LootContext`] — so the per-item slot-type closure
/// captures only owned values and never re-borrows the map. upstream: the inputs
/// `AllowedForPlayer` / `GetSlotTypeForSharedLoot` read off the player and loot.
pub(crate) fn loot_view(
    world: &MapData,
    viewer: ObjectGuid,
    corpse: ObjectGuid,
) -> Option<LootView> {
    let Some(Entity::Player(player)) = world.map.get(viewer) else {
        return None;
    };
    let quest_needs = world.player_quest_needs(viewer);
    // Resolve, once, the distinct loot conditions this viewer satisfies (per-item lookups then
    // hit a set, not the condition engine). upstream: AllowedForPlayer's CONDITION_FROM_LOOT.
    let mut satisfied_conditions = HashSet::new();
    // Likewise the drops whose templates start a quest this viewer is already on (or past):
    // those are hidden from them. Upstream resolves this at loot-fill time into `allowedGuid`;
    // the port resolves every per-viewer gate at view time. upstream: `LootItem::
    // AllowedForPlayer`'s `StartQuest` block (LootMgr.cpp).
    let mut start_quest_taken = HashSet::new();
    if let Some(corpse_loot) = world.loot_state.loot.get(&corpse) {
        for slot in &corpse_loot.items {
            if slot.condition != 0
                && !satisfied_conditions.contains(&slot.condition)
                && world.condition_satisfied(slot.condition, player)
            {
                satisfied_conditions.insert(slot.condition);
            }
            if let Some(template) = world.loot_state.store.item_template(slot.item)
                && template.start_quest != 0
            {
                // On the quest (any log status) or already rewarded a non-repeatable run of it.
                // upstream: `GetQuestStatus(StartQuest) != QUEST_STATUS_NONE` (a rewarded
                // non-repeatable quest stays COMPLETE; a rewarded repeatable resets to NONE).
                let on_or_past = player.quest_status(template.start_quest) != quests::status::NONE
                    || player.completed_quests.contains(&template.start_quest);
                if loot::start_quest_hides_drop(
                    template.start_quest,
                    template.extra_flags,
                    on_or_past,
                ) {
                    start_quest_taken.insert(slot.item);
                }
            }
        }
    }
    let ffa_taken: HashSet<u8> = world
        .loot_state
        .ffa_taken
        .iter()
        .filter(|((c, _), takers)| *c == corpse && takers.contains(&viewer))
        .map(|((_, slot), _)| *slot)
        .collect();
    let shared = world.loot_state.context.get(&corpse).map(|ctx| {
        let mut blocked: HashSet<u8> = world
            .loot_state
            .rolls
            .keys()
            .filter(|(c, _)| *c == corpse)
            .map(|(_, slot)| *slot)
            .collect();
        // Until the first opening runs the group check, every drop a group / need-before-greed
        // roll would be for is blocked (view-only) — it is set aside for the roll at fill time.
        // upstream: `Loot::FillLoot` — `case GROUP_LOOT: case NEED_BEFORE_GREED: lootItem->isBlocked
        // = true;` for an item not under the threshold.
        if !ctx.rolls_checked
            && matches!(
                ctx.method,
                groups::LootMethod::Group | groups::LootMethod::NeedBeforeGreed
            )
            && let Some(corpse_loot) = world.loot_state.loot.get(&corpse)
        {
            blocked.extend(
                corpse_loot
                    .items
                    .iter()
                    .filter(|slot| {
                        slot.quality >= ctx.threshold && !slot.needs_quest && !slot.free_for_all
                    })
                    .map(|slot| slot.slot),
            );
        }
        let resolved: HashSet<u8> = world
            .loot_state
            .rolls_done
            .iter()
            .filter(|(c, _)| *c == corpse)
            .map(|(_, slot)| *slot)
            .collect();
        SharedLootView {
            rules: loot::SharedLootRules {
                show_all_in_master_loot: world.config.corpse.allow_all_items_show_in_master_loot,
                method: ctx.method,
                viewer,
                current_looter: ctx.current_looter,
                master: ctx.master,
            },
            threshold: ctx.threshold,
            is_owner: ctx.owners.contains(&viewer),
            released: ctx.released,
            unreleased: ctx.unreleased.clone(),
            blocked,
            resolved,
        }
    });
    Some(LootView {
        shared,
        quest_needs,
        satisfied_conditions,
        ffa_taken,
        start_quest_taken,
    })
}

/// Whether a corpse is fully looted *for everyone*: no gold remains and no eligible owner can
/// still see or take any unlooted slot. This is the per-viewer-aware completion check — a quest
/// or conditional item that no present owner qualifies for no longer pins the corpse open (it is
/// invisible to all), and a free-for-all item only clears once every owner has taken it. Solo
/// loot considers just the lone looter. upstream: `Loot::IsLootedForAll` (every owner's
/// `GetLootStatusFor` is zero).
pub(crate) fn loot_is_done(world: &MapState, corpse: ObjectGuid, releaser: ObjectGuid) -> bool {
    let Some(corpse_loot) = world.sim.loot_state.loot.get(&corpse) else {
        return true;
    };
    if corpse_loot.gold != 0 {
        return false;
    }
    let owners: Vec<ObjectGuid> = match world.sim.loot_state.context.get(&corpse) {
        Some(ctx) => ctx.owners.clone(),
        None => vec![releaser],
    };
    // Not done while any owner can still see/take/roll-on any unlooted slot.
    !corpse_loot.items.iter().any(|slot| {
        !slot.looted
            && owners.iter().any(|&owner| {
                loot_view(&world.sim, owner, corpse)
                    .and_then(|view| view.slot_type(slot))
                    .is_some()
            })
    })
}

/// Whether `viewer` may still take anything out of `corpse`'s loot. This is what the client's loot
/// sparkle (`UNIT_DYNFLAG_LOOTABLE`) is painted from — the bit is written per observer, so a body
/// another group tapped is lit for them and dark for you.
///
/// The reference's ladder, in its order: outside the owner set is a cheat and refused outright; a
/// loot with nothing this viewer can see is refused; gold and free-for-all drops are takeable by
/// every owner; ungrouped and free-for-all loot is unconditionally takeable; an over-threshold drop
/// is takeable by the master looter (under master loot) or by anyone (under roll methods); and
/// otherwise only the current round-robin looter, or anyone once the corpse has been released.
///
/// A `Corpse.EmptyLootShow` window ([`loot::Loot::fake`]) is `LOOT_STATUS_FAKE_LOOT`: it holds
/// nothing, yet counts as not looted out, so it lights for whoever the method lets open it —
/// every owner under free-for-all or solo loot. The first release ends it (the release path finds
/// the window empty and marks the corpse looted), which is upstream's `m_playersOpened` check.
/// The `LOOT_FISHINGHOLE` short-circuit below needs none: a fishing hole's catch is rolled into the
/// bobber's window, whose [`loot::Loot::owner`] is the fisher and whose method is ungrouped, so the
/// `NOT_GROUP_TYPE_LOOT` arm two lines above already returns `true` for every viewer that reaches
/// it.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::CanLoot` + `Loot::GetLootStatusFor`
pub(crate) fn can_loot(world: &MapData, viewer: ObjectGuid, corpse: ObjectGuid) -> bool {
    let Some(corpse_loot) = world.loot_state.loot.get(&corpse) else {
        return false;
    };
    let context = world.loot_state.context.get(&corpse);
    // `m_ownerSet`, in the three shapes the port stores it: the group's eligible looters; the one
    // player a single-owner loot class was rolled for (pickpocket, skinning, an opened or
    // disenchanted item, a fishing catch, battleground bones); or — for a solo kill, which this
    // port models as "no shared context" rather than upstream's one-element owner set — the tapper
    // the corpse loot was rolled for. upstream: `Loot::SetGroupLootRight` always ends with
    // `m_ownerSet.insert(player->GetObjectGuid())`, and the single-owner `Loot::Loot` overloads
    // consist of that one insert.
    let is_owner = match (context, corpse_loot.owner) {
        (Some(ctx), _) => ctx.owners.contains(&viewer),
        (None, Some(owner)) => owner == viewer,
        (None, None) => matches!(
            world.map.get(corpse),
            Some(Entity::Creature(creature)) if creature.tapper == Some(viewer)
        ),
    };
    if !is_owner {
        return false;
    }
    let Some(view) = loot_view(world, viewer, corpse) else {
        return false;
    };
    // `GetLootStatusFor`, as its three port-expressible bits.
    let (mut not_fully_looted, mut contains_ffa, mut contains_released) = (false, false, false);
    for slot in &corpse_loot.items {
        if view.slot_type(slot).is_none() {
            continue;
        }
        not_fully_looted = true;
        contains_ffa |= slot.free_for_all;
        contains_released |= view.slot_released(slot);
    }
    let contains_gold = corpse_loot.gold != 0;
    // `if (!lootStatus) return false;` — already looted out for this viewer. A fake window is
    // `LOOT_STATUS_FAKE_LOOT`, which is a status.
    if !(not_fully_looted || contains_gold || corpse_loot.fake) {
        return false;
    }
    // "all player that have right too loot have right to loot dropped money"
    if contains_gold || contains_ffa {
        return true;
    }
    // `NOT_GROUP_TYPE_LOOT || FREE_FOR_ALL`.
    let Some(ctx) = context else {
        return true;
    };
    if ctx.method == groups::LootMethod::FreeForAll {
        return true;
    }
    // `m_haveItemOverThreshold` is latched at fill time over every drop, looted or not.
    // upstream: `Loot::AddItem`'s `if (!lootItem->isUnderThreshold)`.
    let have_item_over_threshold = corpse_loot
        .items
        .iter()
        .any(|slot| slot.quality >= ctx.threshold);
    if have_item_over_threshold {
        if ctx.method == groups::LootMethod::Master && viewer == ctx.master {
            return true;
        }
        if !matches!(
            ctx.method,
            groups::LootMethod::Master | groups::LootMethod::RoundRobin
        ) {
            return true;
        }
    }
    contains_released || viewer == ctx.current_looter
}

/// Sends the master looter the candidate list for assigning above-threshold items, when they
/// open a master-loot corpse. upstream: `Loot::SendAllowedLooter` → `SMSG_LOOT_MASTER_LIST`.
pub(crate) fn maybe_send_master_list(world: &MapState, viewer: ObjectGuid, corpse: ObjectGuid) {
    if let Some(guids) = world.sim.loot_state.master_list(viewer, corpse) {
        let raw: Vec<u64> = guids.iter().map(|guid| guid.raw()).collect();
        let (opcode, body) = wire::server::loot::loot_master_list(&raw);
        world.send_raw(viewer, opcode, body);
    }
}

/// `LOOT_ERROR_DIDNT_KILL` — the requester is not the master looter. upstream: LootMgr.h:111.
const LOOT_ERROR_DIDNT_KILL: u8 = 0;
/// `LOOT_ERROR_LOCKED` — "Someone is already looting that corpse". upstream: LootMgr.h:114.
const LOOT_ERROR_LOCKED: u8 = 6;
/// `LOOT_ERROR_PLAYER_NOT_FOUND` — the assignment target is not here. upstream: LootMgr.h:117.
const LOOT_ERROR_PLAYER_NOT_FOUND: u8 = 10;
/// `LOOT_ERROR_MASTER_INV_FULL` — the target's bags are full. upstream: LootMgr.h:119.
const LOOT_ERROR_MASTER_INV_FULL: u8 = 12;
/// `LOOT_ERROR_MASTER_UNIQUE_ITEM` — the target already holds the unique max. upstream: LootMgr.h:120.
const LOOT_ERROR_MASTER_UNIQUE_ITEM: u8 = 13;
/// `LOOT_ERROR_MASTER_OTHER` — the item cannot be assigned to that player. upstream: LootMgr.h:121.
const LOOT_ERROR_MASTER_OTHER: u8 = 14;

/// How one `CMSG_LOOT_MASTER_GIVE` resolves. Upstream answers its rejection ladder with three
/// different mechanisms — a loot-error toast, an equip error, or nothing but a server log — and
/// which one the master sees is part of the observable behavior.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootMasterGiveOpcode`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MasterGiveGate {
    /// Hand the item to the target.
    Give,
    /// `Player::SendLootError` with this `LOOT_ERROR_*`.
    LootError(u8),
    /// `Player::SendEquipError` with this `EQUIP_ERR_*`.
    EquipError(u8),
    /// Upstream only `sLog.outError`s — the master's client is told nothing.
    Silent,
}

/// The window slot a `CMSG_LOOT_MASTER_GIVE` names, as the master's own view resolves it.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::GetLootItemInSlot` +
/// `LootItem::GetSlotTypeForSharedLoot`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MasterGiveSlot {
    /// The loot has no such window slot at all (`GetLootItemInSlot` returned null).
    Missing,
    /// The slot exists; the payload is the [`loot::slot_type`] the master sees for it, `None` when
    /// it is hidden from them (`MAX_LOOT_SLOT_TYPE`) — which covers an already-taken slot.
    Present(Option<u8>),
}

/// Classifies one master-loot assignment. Only `LOOT_SLOT_MASTER` is assignable, which is what
/// excludes a below-threshold, quest, free-for-all or already-taken drop.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp:167-238
fn master_give_gate(
    target_present: bool,
    is_master: bool,
    target_eligible: bool,
    slot: MasterGiveSlot,
) -> MasterGiveGate {
    if !target_present {
        return MasterGiveGate::LootError(LOOT_ERROR_PLAYER_NOT_FOUND);
    }
    if !is_master {
        return MasterGiveGate::LootError(LOOT_ERROR_DIDNT_KILL);
    }
    if !target_eligible {
        return MasterGiveGate::LootError(LOOT_ERROR_MASTER_OTHER);
    }
    match slot {
        MasterGiveSlot::Missing => MasterGiveGate::EquipError(inventory::fail::NOT_FOUND),
        MasterGiveSlot::Present(Some(loot::slot_type::MASTER)) => MasterGiveGate::Give,
        MasterGiveSlot::Present(_) => MasterGiveGate::Silent,
    }
}

/// `CMSG_LOOT_MASTER_GIVE`: the master looter assigns an above-threshold drop to a member.
/// Refused unless the requester is the corpse's master looter and the target is an eligible
/// owner. upstream: `WorldSession::HandleLootMasterGiveOpcode`.
pub(crate) fn master_loot_give(
    world: &mut MapState,
    master: ObjectGuid,
    corpse: ObjectGuid,
    window_slot: u8,
    target: ObjectGuid,
) {
    // `!pLoot` — upstream logs and returns without telling the master anything.
    let Some(ctx) = world.sim.loot_state.context.get(&corpse) else {
        return;
    };
    let is_master = ctx.method == groups::LootMethod::Master && ctx.master == master;
    let target_eligible = ctx.owners.contains(&target);
    // `ObjectAccessor::FindPlayer(targetGuid)`: a per-map port only sees this map's players, so a
    // target that logged out and one that walked onto another map are indistinguishable here — both
    // read as not found. The in-group/in-map arm is `target_eligible` below.
    let target_present = matches!(world.sim.map.get(target), Some(Entity::Player(_)));
    let slot = world
        .sim
        .loot_state
        .loot
        .get(&corpse)
        .and_then(|corpse_loot| {
            corpse_loot
                .items
                .iter()
                .find(|slot| slot.slot == window_slot)
                .copied()
        });
    // Only a slot the master's own view renders `LOOT_SLOT_MASTER` is theirs to assign: a
    // below-threshold drop round-robins, a quest item is forced takeable, a free-for-all item goes
    // to each looter directly, and an already-taken one is gone.
    // upstream: `GetSlotTypeForSharedLoot(_player, pLoot) != LOOT_SLOT_MASTER`.
    let master_view = loot_view(&world.sim, master, corpse);
    let named = slot.map_or(MasterGiveSlot::Missing, |slot| {
        if slot.looted {
            return MasterGiveSlot::Present(None);
        }
        MasterGiveSlot::Present(master_view.as_ref().and_then(|view| view.slot_type(&slot)))
    });
    let gate = master_give_gate(target_present, is_master, target_eligible, named);
    let (MasterGiveGate::Give, Some(slot)) = (gate, slot) else {
        match gate {
            MasterGiveGate::LootError(error) => send_loot_error(world, master, corpse, error),
            MasterGiveGate::EquipError(code) => world.inventory_fail(master, code),
            MasterGiveGate::Give | MasterGiveGate::Silent => {}
        }
        return;
    };
    // The receiver must himself be allowed the item — the master may now see a conditional drop he
    // does not qualify for, so it is the recipient's condition (and quest/StartQuest gates) that
    // decide. upstream: `HandleLootMasterGiveOpcode` — `if (!lootItem->IsAllowed(target, pLoot))
    // SendLootError(LOOT_ERROR_MASTER_OTHER)`.
    if loot_view(&world.sim, target, corpse).is_none_or(|view| !view.allowed_for_player(&slot)) {
        return send_loot_error(world, master, corpse, LOOT_ERROR_MASTER_OTHER);
    }
    let (entry, count) = (slot.item, slot.count);
    match world.give_loot_item(target, entry, count, slot.random_property_id) {
        Ok(()) => {
            world.sim.loot_state.mark_looted(corpse, window_slot);
            // The assigned line clears from every window open on this corpse — not from every
            // *owner*, most of whom are not looking at it. upstream: `Loot::SendItem` →
            // `NotifyItemRemoved(lootSlot)` over `m_playersLooting`.
            notify_item_removed(world, corpse, window_slot, target, false);
        }
        // The item stays in the corpse; the master is told the loot-specific reason.
        Err(code) => {
            let error = match code {
                inventory::fail::INVENTORY_FULL => LOOT_ERROR_MASTER_INV_FULL,
                inventory::fail::TOO_MANY => LOOT_ERROR_MASTER_UNIQUE_ITEM,
                _ => LOOT_ERROR_MASTER_OTHER,
            };
            send_loot_error(world, master, corpse, error);
        }
    }
}

/// Sends a `SMSG_LOOT_RESPONSE` error toast to a looter — the ten-byte shape of that opcode, not
/// a loot window. The layout is [`wire::server::loot::loot_error`].
///
/// upstream: `Player::SendLootError`.
pub(crate) fn send_loot_error(
    world: &mut MapState,
    player: ObjectGuid,
    target: ObjectGuid,
    error: u8,
) {
    let (opcode, body) = wire::server::loot::loot_error(target.raw(), error);
    world.send_raw(player, opcode, body);
}

/// Starts a group loot roll for one above-threshold drop among the corpse's eligible owners.
/// upstream: `GroupLootRoll::TryToStart` + `SMSG_LOOT_START_ROLL`.
pub(crate) fn start_loot_roll(
    world: &mut MapState,
    corpse: ObjectGuid,
    drop: &loot::LootSlot,
    owners: &[ObjectGuid],
    need_before_greed: bool,
) {
    /// The client's roll countdown. upstream: `LOOT_ROLL_TIMEOUT` (60 s).
    const LOOT_ROLL_TIMEOUT_MS: u32 = 60_000;
    let (window_slot, entry) = (drop.slot, drop.item);
    if world
        .sim
        .loot_state
        .rolls
        .contains_key(&(corpse, window_slot))
    {
        return;
    }
    let votes = owners
        .iter()
        .map(|&guid| {
            (
                guid,
                RollVoteEntry {
                    vote: None,
                    number: 0,
                },
            )
        })
        .collect();
    world.sim.loot_state.rolls.insert(
        (corpse, window_slot),
        LootRoll {
            item: entry,
            count: drop.count,
            random_property_id: drop.random_property_id,
            ends_at: Instant::now() + Duration::from_millis(u64::from(LOOT_ROLL_TIMEOUT_MS)),
            votes,
        },
    );
    // The roll-start packet carries a per-player vote mask; under need-before-greed the Need
    // button is hidden for a player who cannot use the item. upstream: GroupLootRoll::SendStartRoll.
    for &member in owners {
        let mut mask = loot::roll_vote_mask::ALL;
        if need_before_greed && !can_need_roll(world, member, entry) {
            mask &= !loot::roll_vote_mask::NEED;
        }
        let (opcode, body) = wire::server::loot::loot_start_roll(
            corpse.raw(),
            u32::from(window_slot),
            loot_wire::RolledItem {
                id: entry,
                random_suffix: 0,
                random_property_id: drop.random_property_id,
            },
            wire::server::loot::LOOT_ROLL_TIMEOUT_MS,
            mask,
        );
        world.send_raw(member, opcode, body);
    }
}

/// Whether `player` may roll Need on `entry` under need-before-greed: `Player::CanUseItem(proto)`
/// returns `EQUIP_ERR_OK` — the class and race masks, the required skill (known at all, then at
/// its required rank), the required spell, the highest honor rank reached (`direct_action`
/// defaults to true at this call site) and the required level.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendStartRoll` (:636-640) →
/// classic/src/game/Entities/Player.cpp `Player::CanUseItem(ItemPrototype const*, bool)`
pub(crate) fn can_need_roll(world: &MapState, player: ObjectGuid, entry: u32) -> bool {
    let Some(Entity::Player(p)) = world.sim.map.get(player) else {
        return true;
    };
    let store = &world.sim.loot_state.store;
    let Some(info) = store.item_info(entry) else {
        return true;
    };
    let class_bit = 1u32 << (p.class.saturating_sub(1));
    let race_bit = 1u32 << (p.race.saturating_sub(1));
    if info.allowable_class & class_bit == 0 || info.allowable_race & race_bit == 0 {
        return false;
    }
    if let Some(template) = store.item_template(entry) {
        if template.req_skill != 0 {
            // `GetSkillValue`: the trained value plus both bonuses, floored at zero.
            let skill = p
                .skills
                .iter()
                .find(|rank| rank.skill == template.req_skill)
                .map_or(0, crate::entities::SkillRank::effective_value);
            if skill == 0 || skill < template.req_skill_rank {
                return false;
            }
        }
        if template.req_spell != 0 && !p.spells.contains(&template.req_spell) {
            return false;
        }
    }
    if u32::from(p.honor.highest_rank_info().rank) < info.required_honor_rank {
        return false;
    }
    u32::from(p.level) >= info.required_level
}

/// `CMSG_LOOT_ROLL`: records `player`'s need/greed/pass on a roll, broadcasts it, and resolves
/// the roll once everyone eligible has voted. upstream: `GroupLootRoll::PlayerVote`.
pub(crate) fn record_loot_roll(
    world: &mut MapState,
    player: ObjectGuid,
    corpse: ObjectGuid,
    window_slot: u8,
    vote: u8,
) {
    let key = (corpse, window_slot);
    let Some(roll) = world.sim.loot_state.rolls.get_mut(&key) else {
        return;
    };
    let Some(entry) = roll.votes.iter_mut().find(|(guid, _)| *guid == player) else {
        return;
    };
    if entry.1.vote.is_some() {
        return; // already voted
    }
    // Need/greed roll 1..=100; pass keeps 0. upstream: `urand(1, 100)`.
    let number = if vote == 0 {
        0
    } else {
        rand::Rng::random_range(&mut rand::rng(), 1..=100)
    };
    entry.1 = RollVoteEntry {
        vote: Some(vote),
        number,
    };
    // Echo the vote to every roller with the placeholder (rollNumber, rollType) pair that hides
    // the real roll until the roll is won. upstream: `GroupLootRoll::PlayerVote` —
    // pass → SendRoll(128, 128), need → SendRoll(0, 0), greed → SendRoll(128, 2).
    let (shown_number, shown_vote) = match vote {
        loot_wire::ROLL_NEED => (0, 0),
        loot_wire::ROLL_GREED => (128, loot_wire::ROLL_GREED),
        // ROLL_PASS. Both slots are 128 upstream; 128 is not a `RollVote` value at all, so while
        // this packet went through the typed crate the rollType had to fold to `Pass`/0 — which
        // the client renders as NEED. It is a plain `uint8` now.
        _ => (128, loot_wire::ROLL_HIDDEN),
    };
    broadcast_loot_roll(world, corpse, window_slot, player, shown_number, shown_vote);
    if world.sim.loot_state.loot_roll_settled(&key) {
        finish_loot_roll(world, corpse, window_slot);
    }
}

/// Sends one `SMSG_LOOT_ROLL` (a player's roll line) to every roller. upstream: `SendRoll`.
pub(crate) fn broadcast_loot_roll(
    world: &MapState,
    corpse: ObjectGuid,
    window_slot: u8,
    roller: ObjectGuid,
    roll_number: u8,
    vote: u8,
) {
    let Some(roll) = world.sim.loot_state.rolls.get(&(corpse, window_slot)) else {
        return;
    };
    let (opcode, body) = loot_wire::loot_roll(
        corpse.raw(),
        u32::from(window_slot),
        roller.raw(),
        roll.rolled_item(),
        roll_number,
        vote,
    );
    for (member, _) in &roll.votes {
        world.send_raw(*member, opcode, body.clone());
    }
}

/// Resolves a finished roll: reveals every roll, announces the winner (or all-passed), and
/// awards the item. upstream: `GroupLootRoll::Finish`.
pub(crate) fn finish_loot_roll(world: &mut MapState, corpse: ObjectGuid, window_slot: u8) {
    let key = (corpse, window_slot);
    let Some(roll) = world.sim.loot_state.rolls.remove(&key) else {
        return;
    };
    world.sim.loot_state.rolls_done.insert(key);
    // Winner: highest need roll, else highest greed roll; ties go to the earliest voter.
    let winner = loot_roll_winner(&roll.votes)
        .and_then(|guid| roll.votes.iter().find(|(g, _)| *g == guid).copied());
    let winner_voted_need = winner
        .as_ref()
        .is_some_and(|(_, entry)| entry.vote == Some(1));
    // Reveal sweep, mirroring `SendLootRollWon` (LootMgr.cpp:679-696): a passer emits nothing,
    // an un-voted roller shows (128, 128), and a greed roll stays hidden once the winner needed;
    // otherwise the real (number, vote) is revealed. upstream: `GroupLootRoll::SendLootRollWon`.
    let rollers: Vec<ObjectGuid> = roll.votes.iter().map(|(guid, _)| *guid).collect();
    for (member, entry) in &roll.votes {
        let revealed = match entry.vote {
            Some(0) => continue, // ROLL_PASS: no reveal
            // ROLL_NOT_EMITED_YET / ROLL_NOT_VALID → `SendRoll(itr->first, 128, 128)`
            // (`LootMgr.cpp:684`). Both slots, not just the number.
            None => Some((128, loot_wire::ROLL_HIDDEN)),
            Some(2) if winner_voted_need => None, // greed stays hidden once a need won
            Some(v) => Some((entry.number, v)),   // reveal the real roll
        };
        let Some((number, vote)) = revealed else {
            continue;
        };
        let (opcode, body) = loot_wire::loot_roll(
            corpse.raw(),
            u32::from(window_slot),
            member.raw(),
            roll.rolled_item(),
            number,
            vote,
        );
        for &target in &rollers {
            world.send_raw(target, opcode, body.clone());
        }
    }
    let Some((winner_guid, winner_entry)) = winner else {
        // Everyone passed: tell the rollers; the item stays in the corpse, now free-for-all.
        let (opcode, body) =
            loot_wire::loot_all_passed(corpse.raw(), u32::from(window_slot), roll.rolled_item());
        for (member, _) in &roll.votes {
            world.send_raw(*member, opcode, body.clone());
        }
        return;
    };
    let (opcode, body) = loot_wire::loot_roll_won(
        corpse.raw(),
        u32::from(window_slot),
        roll.rolled_item(),
        winner_guid.raw(),
        winner_entry.number,
        winner_entry.vote.unwrap_or(loot_wire::ROLL_GREED),
    );
    for (member, _) in &roll.votes {
        world.send_raw(*member, opcode, body.clone());
    }
    // A winner who is not here cannot be handed anything: the item is released to every owner.
    // upstream: `GroupLootRoll::Finish` — "hum the winner is not available",
    // `m_lootItem->isReleased = true` (the slot stays in `rolls_done`, which reads as released).
    if !matches!(world.sim.map.get(winner_guid), Some(Entity::Player(_))) {
        return;
    }
    // Award the item to the winner and clear the corpse slot for everyone looking.
    match world.give_loot_item(winner_guid, roll.item, roll.count, roll.random_property_id) {
        Ok(()) => {
            world.sim.loot_state.mark_looted(corpse, window_slot);
            let (opcode, body) = wire::server::loot::loot_removed(window_slot);
            for (member, _) in &roll.votes {
                world.send_raw(*member, opcode, body.clone());
            }
        }
        Err(code) => {
            world.inventory_fail(winner_guid, code);
            // The winner keeps the item: it stops being blocked, is NOT released, and the corpse's
            // current looter becomes the winner, so only they may take it once they make room.
            // upstream: `Loot::SendItem`'s `!playerGotItem` arm — `isBlocked = false;
            // m_currentLooterGuid = target->GetObjectGuid(); isReleased = false;`
            world.sim.loot_state.rolls_done.remove(&key);
            if let Some(ctx) = world.sim.loot_state.context.get_mut(&corpse) {
                ctx.current_looter = winner_guid;
                ctx.unreleased.insert(window_slot);
            }
        }
    }
}

/// Resolves any loot rolls whose countdown elapsed (un-voted rollers count as passing).
/// upstream: `GroupLootRoll::UpdateRoll` on the loot-roll timer.
pub(crate) fn tick_loot_rolls(world: &mut MapState, now: Instant) {
    let expired: Vec<(ObjectGuid, u8)> = world
        .sim
        .loot_state
        .rolls
        .iter()
        .filter(|(_, roll)| now >= roll.ends_at)
        .map(|(&key, _)| key)
        .collect();
    for (corpse, slot) in expired {
        finish_loot_roll(world, corpse, slot);
    }
}

/// Internal completion: place a freshly built item in its owner's inventory and show it.
pub(crate) fn finish_loot_store(
    world: &mut MapState,
    player_guid: ObjectGuid,
    mut item: OwnedItem,
) {
    // An item that landed in an equipped bag is created against that container and the bag's
    // slot link is refreshed; a built-in slot goes through the inventory-field create.
    let bag_guid = (item.bag != BUILTIN_BAG)
        .then(|| world.equipped_bag_guid(player_guid, item.bag))
        .flatten();
    // Resolve a rolled random property's bonuses now (the DB store has no DBC), so the item
    // carries them the moment it's later equipped.
    if item.random_prop != 0 || item.perm_enchant != 0 {
        let (stats, resist) = world.item_extra_bonus(item.perm_enchant, item.random_prop);
        item.enchant_stats = stats;
        item.enchant_resistances = resist;
    }
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    player.items.push(item);
    // The quest-objective update goes out *before* the item's own create/push, matching
    // `Player::StoreNewItem` (`ItemAddedQuestCheck` then `StoreItem` with the client update): the
    // client's on-screen objective flash counts the bag *before* this item lands, so sending it
    // after the item is already visible double-counts it ("looted 2/6" for the first drop).
    // The item is in `player.items` in memory, so `count_item` still sees the correct total.
    // upstream: Player.cpp `Player::StoreNewItem`.
    world.quest_item_gained(player_guid, item.entry, item.count);
    let update = match bag_guid {
        Some(bag) => update::new_bag_item_update(player_guid, bag, &item, &world.sim.dbc),
        None => update::new_item_update(player_guid, &item, &world.sim.dbc),
    };
    match update {
        Ok((opcode, body)) => world.send_raw(player_guid, opcode, body),
        Err(err) => tracing::error!(?player_guid, ?err, "could not build new-item update"),
    }
    if bag_guid.is_some() {
        world.send_bag_contents(player_guid);
    }
    // A time-limited item's countdown, which the client takes from this packet rather than from
    // the create. upstream: `Player::_StoreItem` → `Player::AddItemDurations` →
    // `Item::SendTimeUpdate`, ahead of `StoreNewItem`'s caller's `SendNewItem`.
    world.send_item_time_update(player_guid, item.guid, item.duration);
    let alert = world.grant_alert();
    let push = update::item_push(
        player_guid,
        item.bag,
        u32::from(item.slot),
        item.entry,
        item.count,
        alert,
    );
    world.send_item_push(player_guid, push);
    // upstream Eluna: PLAYER_EVENT_ON_LOOT_ITEM — fires as the looted item lands in a bag.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::LootItem {
            player: player_guid,
            entry: item.entry,
            count: item.count,
        });
    // A bind-on-pickup (1) or quest (4) item soulbinds the moment it enters a bag, before any
    // equip or use. upstream: Player::_StoreItem → Item::SetBinding(true).
    if matches!(item.bonding, 1 | 4) {
        world.bind_item(player_guid, item.guid);
    }
    // Event-driven brain: a server-side bot that just received an item gets a bumped inventory
    // version, which the host turns into a `BotEvent::ItemReceived` next tick (the equip trigger that
    // replaced the 5 s bag-scan poll). This is the new-item choke for loot / quest reward / vendor
    // buy / loot-roll / mail-take / item-conversion. `OwnedItem` is `Copy`, so `item.entry` survives
    // the push above. See docs/design/bot-event-driven-brain.md §8–9 Round 1.
    world.sim.note_bot_item_received(player_guid, item.entry);
}

/// Takes the money out of the open loot window (`CMSG_LOOT_MONEY`). Under a group the gold is
/// split evenly among the corpse's owners; solo, the looter takes it all. Both paths send
/// `SMSG_LOOT_MONEY_NOTIFY` for the credited amount. upstream:
/// `WorldSession::HandleLootMoneyOpcode` / `Loot::SendGold`.
pub(crate) fn take_loot_money(world: &mut MapState, player_guid: ObjectGuid) {
    let target = world.sim.loot_state.looting.get(&player_guid).copied();
    let Some((gold, owners)) = world.sim.loot_state.take_looted_money(player_guid) else {
        return;
    };
    // A container item's coin is gone from the window: rewrite what is left so a relog does not
    // pay it out twice. upstream: `Loot::SendGold`'s `item->SetLootState(ITEM_LOOT_CHANGED)`.
    if let Some(target) = target {
        persist_item_loot_window(world, target);
        // Taking the coin off a shared creature corpse can flip `can_loot` from true to false for
        // non-round-robin party members; resync dynamic flags so their client drops the sparkle.
        if target.is_creature() {
            world.broadcast_dynamic_flags(target);
        }
    }
    let (opcode, body) = wire::server::loot::loot_clear_money();
    world.send_raw(player_guid, opcode, body);
    match owners {
        Some(owners) if !owners.is_empty() => {
            let share = gold / u32::try_from(owners.len()).unwrap_or(1);
            for owner in owners {
                credit_loot_money(world, owner, share, true, true);
            }
        }
        // No shared-loot context — the lone looter keeps the whole purse.
        _ => credit_loot_money(world, player_guid, gold, true, true),
    }
}

/// Adds looted gold to a player, refreshes their coinage, persists it, and tells them the credited
/// amount via `SMSG_LOOT_MONEY_NOTIFY` when `notify` is set. upstream: `Player::ModifyMoney` +
/// the per-recipient notify in `Loot::SendGold`.
pub(crate) fn credit_loot_money(
    world: &mut MapState,
    player_guid: ObjectGuid,
    amount: u32,
    notify: bool,
    is_loot: bool,
) {
    if amount == 0 {
        return;
    }
    // The per-recipient point, which is where a money modifier belongs — NOT at the roll. The purse is
    // rolled once for a whole group (`roll_corpse_loot`) and then split, so modifying it there would
    // apply the tapper's rules to everyone's share.
    //
    // `is_loot` is false for coin taken out of a mail, which routes through here for the coinage
    // update but is the player's own money being handed back, not a reward.
    #[cfg(feature = "plugins")]
    if is_loot && world.sim.plugin_reward_hooks.money() {
        world.sim.pending_rewards.push(PendingReward::Money {
            player: player_guid,
            amount,
            notify,
            source: crate::hooks::MoneySource::LootCoin,
        });
        return;
    }
    #[cfg(not(feature = "plugins"))]
    let _ = is_loot;
    apply_loot_money(world, player_guid, amount, notify);
}

/// Credits money that is no longer subject to change: the loot-money notice, the `on-loot-money`
/// notification, and the coinage funnel.
///
/// Split out of [`credit_loot_money`] so the deferred path can run the same body after a plugin has
/// had its say, without re-entering the gate.
pub(crate) fn apply_loot_money(
    world: &mut MapState,
    player_guid: ObjectGuid,
    amount: u32,
    notify: bool,
) {
    if amount == 0 {
        return;
    }
    // upstream Eluna: PLAYER_EVENT_ON_LOOT_MONEY — fires per recipient with the share credited.
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::LootMoney {
            player: player_guid,
            amount,
        });
    if notify {
        let (opcode, body) = wire::server::loot::loot_money_notify(amount);
        world.send_raw(player_guid, opcode, body);
    }
    // The coinage update, persistence, and on-money-change event all run through the money
    // funnel. upstream: `Player::ModifyMoney`.
    world.change_money(player_guid, i64::from(amount));
}

/// The looting grace a corpse keeps even once it has been picked clean.
/// upstream: `MINIMUM_LOOTING_TIME` (Creature.h).
const MINIMUM_LOOTING_TIME: Duration = Duration::from_mins(2);

/// The despawn deadline a temporary summon is left with once its corpse has been emptied. Upstream
/// stores a single `m_corpseExpirationTime` per creature, so `Creature::ReduceCorpseDecayTimer`
/// shortens the summon's despawn along with the corpse's decay; this port keeps the summon deadline
/// in `summons.temp` and the corpse decay in `corpse.decay`, so the reduction has to reach both.
/// Only ever brings the deadline forward — a body already due inside the floor keeps its own,
/// shorter time.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::ReduceCorpseDecayTimer`
fn reduced_summon_despawn(expires_at: Instant, now: Instant) -> Instant {
    (now + MINIMUM_LOOTING_TIME).min(expires_at)
}

/// What one `CMSG_LOOT_RELEASE` has to do.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootReleaseOpcode`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReleaseAction {
    /// The target has no loot object left — a second release on an already-emptied corpse. Upstream
    /// never enters `Loot::Release` at all (`sLootMgr.GetLoot` yields nothing once the loot has been
    /// destroyed), so the despawn / corpse-decay / chest-refill machine must NOT run again.
    Nothing,
    /// Close this player's window; the loot survives for whoever else can still take from it.
    CloseWindow,
    /// The last thing was taken: close *every* window on it (`Loot::SendReleaseForAll`) and run the
    /// target's end-of-loot state machine.
    Finish,
}

/// Which of the three [`ReleaseAction`]s a release resolves to. `loot_exists` is the port's stand-in
/// for `sLootMgr.GetLoot(player, guid) != nullptr` — the loot object is dropped from the map the
/// moment the target is picked clean, so its absence marks a repeat release.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootReleaseOpcode` +
/// `Loot::Release`'s `IsLootedForAll` arms
fn release_action(loot_exists: bool, looted_out: bool) -> ReleaseAction {
    if !loot_exists {
        return ReleaseAction::Nothing;
    }
    if looted_out {
        ReleaseAction::Finish
    } else {
        ReleaseAction::CloseWindow
    }
}

/// upstream: Unit.h `UNIT_FLAG_SKINNABLE` / UpdateFields.h `UNIT_FIELD_FLAGS`.
const UNIT_FLAG_SKINNABLE: u32 = 0x0400_0000;
const UNIT_FIELD_FLAGS: u16 = 46;

/// Sets or clears `UNIT_FLAG_SKINNABLE` on a creature and pushes the word to everyone watching.
/// upstream: `Creature::SetFlag` / `RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_SKINNABLE)`.
fn set_skinnable(world: &mut MapState, creature: ObjectGuid, on: bool) {
    let Some(Entity::Creature(body)) = world.sim.map.get_mut(creature) else {
        return;
    };
    let before = body.unit_flags;
    if on {
        body.unit_flags |= UNIT_FLAG_SKINNABLE;
    } else {
        body.unit_flags &= !UNIT_FLAG_SKINNABLE;
    }
    let flags = body.unit_flags;
    if flags != before {
        world.broadcast_raw_near(creature, &[(UNIT_FIELD_FLAGS, flags)]);
    }
}

/// Brings a spent body's departure forward. Upstream keeps ONE deadline per creature
/// (`m_corpseExpirationTime`), which is both the corpse's decay *and* what the `TEMPSPAWN_*_CORPSE`
/// arms wait on, so a picked-clean summon goes with the corpse — this port keeps the two in
/// separate maps and so has to move both. `hard` is the skinned case, where upstream assigns a
/// default-constructed `TimePoint` (already elapsed) instead of the two-minute looting floor.
///
/// upstream: `Creature::ReduceCorpseDecayTimer` / `SetLootStatus`'s `m_corpseExpirationTime = TimePoint()`
fn reduce_corpse_decay(world: &mut MapState, creature: ObjectGuid, hard: bool) {
    let now = Instant::now();
    if hard {
        world.sim.corpse.expire_corpse_now(creature);
    } else {
        world.sim.corpse.accelerate_corpse_decay(creature);
    }
    if let Some(state) = world.sim.summons.temp.get_mut(&creature)
        && let Some(at) = state.expires_at
    {
        state.expires_at = Some(if hard {
            now.min(at)
        } else {
            reduced_summon_despawn(at, now)
        });
    }
}

/// Moves a creature along the [`CreatureLootStatus`] ladder and applies what that rung *means*: the
/// skinnable flag, the loot sparkle, the corpse's decay deadline, the pickpocket restock timer.
///
/// The ladder only climbs unless `forced`, so a late release cannot walk a skinned corpse back down
/// to merely "looted". The one forced caller is the pickpocket restock, which deliberately drops
/// back to [`CreatureLootStatus::None`] so the pockets can be picked again.
///
/// One deliberate difference in mechanism, not behaviour: this port *derives*
/// `UNIT_DYNFLAG_LOOTABLE` from "a loot object still exists" ([`MapState::stored_dynamic_flags`])
/// instead of storing the bit, so upstream's `SetFlag`/`RemoveFlag(UNIT_DYNAMIC_FLAGS,
/// UNIT_DYNFLAG_LOOTABLE)` in these arms is a re-broadcast here rather than a write — the callers
/// have already added or dropped the loot object that the bit reports on.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetLootStatus`
pub(crate) fn set_loot_status(
    world: &mut MapState,
    creature: ObjectGuid,
    status: CreatureLootStatus,
    forced: bool,
) {
    // upstream: `if (!forced && status <= m_lootStatus) return;`
    if !forced && status <= world.sim.loot_state.loot_status(creature) {
        return;
    }
    if !matches!(world.sim.map.get(creature), Some(Entity::Creature(_))) {
        return;
    }
    world
        .sim
        .loot_state
        .creature_status
        .insert(creature, status);
    match status {
        CreatureLootStatus::Looted => {
            let has_skin = matches!(
                world.sim.map.get(creature),
                Some(Entity::Creature(body)) if body.skinning_loot_id != 0
            );
            if has_skin {
                // An emptied skinnable corpse offers its hide and lingers for the skinner.
                set_skinnable(world, creature, true);
            } else {
                // There is nothing left to take, so the body need not wait out its full decay.
                // The sparkle needs no push here: the two callers that reach this rung either
                // already pushed it (`release_loot`) or never lit it (a corpse that rolled empty).
                reduce_corpse_decay(world, creature, false);
            }
        }
        CreatureLootStatus::SkinAvailable => {
            // A part-taken hide goes back on offer through the ordinary loot window — the sparkle
            // comes back on (the loot object survived) and the skinning flag goes off, because it
            // is no longer a skinning cast that reaches the remainder.
            set_skinnable(world, creature, false);
            world.broadcast_dynamic_flags(creature);
        }
        CreatureLootStatus::Skinned => {
            // Spent: the body leaves at the next update. Its sparkle was pushed by the release
            // that emptied the hide window.
            reduce_corpse_decay(world, creature, true);
            set_skinnable(world, creature, false);
        }
        CreatureLootStatus::Pickpocketed => {
            let delay = u64::from(world.sim.config.creature.pickpocket_restock_delay);
            let at = Instant::now() + Duration::from_secs(delay);
            world.sim.loot_state.pickpocket_restock.insert(creature, at);
        }
        CreatureLootStatus::None => {}
    }
}

/// Which loot object a creature's live window holds, derived rather than stored: a *live* creature
/// can only be showing picked pockets, and a corpse that has already climbed to
/// [`CreatureLootStatus::Looted`] has nothing left but its hide. Below that rung the window is the
/// corpse's own drops. This is the port's stand-in for `Loot::m_lootType` on the creature branch of
/// `Loot::Release`, whose three arms it selects between.
///
/// upstream: the `LOOT_PICKPOCKETING` / `LOOT_SKINNING` / `LOOT_CORPSE` switch in `Loot::Release`
fn creature_loot_kind(world: &MapState, creature: ObjectGuid) -> CreatureLootKind {
    if matches!(
        world.sim.map.get(creature),
        Some(Entity::Creature(body)) if body.health > 0
    ) {
        return CreatureLootKind::Pickpocketing;
    }
    if world.sim.loot_state.loot_status(creature) >= CreatureLootStatus::Looted {
        CreatureLootKind::Skinning
    } else {
        CreatureLootKind::Corpse
    }
}

/// The three loot windows a creature guid can be carrying. upstream: the `LootType` values
/// `Loot::Release`'s `HIGHGUID_UNIT` arm switches on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreatureLootKind {
    /// A live target's pockets. upstream: `LOOT_PICKPOCKETING`.
    Pickpocketing,
    /// A corpse's own drops. upstream: `LOOT_CORPSE`.
    Corpse,
    /// A looted corpse's hide. upstream: `LOOT_SKINNING`.
    Skinning,
}

/// Tells one client its loot window on `target` is closed.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SendReleaseFor`
fn send_release_for(world: &MapState, player_guid: ObjectGuid, target: ObjectGuid) {
    let (opcode, body) = wire::server::loot::loot_release_response(target.raw());
    world.send_raw(player_guid, opcode, body);
}

/// How far a looter may stand from a *player corpse* and still have their release counted. The
/// release gate is `IsWithinDistInMap(player, INTERACTION_DISTANCE)`, which *adds* both combat
/// reaches to the five yards rather than taking the flat literal the window opened at
/// ([`CORPSE_LOOT_RANGE`]) — and a corpse contributes nothing, because `WorldObject::GetCombatReach`
/// is `0` for everything that is not a unit. So the body can be released from a shade further out
/// than it could be opened from: 6.5 yards for an ordinary player against 5.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` (the `HIGHGUID_CORPSE` arm) →
/// `WorldObject::_IsWithinDist` — `maxdist = dist2compare + GetCombatReach() + obj->GetCombatReach()`
fn corpse_release_range(player_reach: f32) -> f32 {
    INTERACTION_DISTANCE + player_reach
}

/// Whether a looter `distance_sq` away is outside a release reach of `max_dist`. Upstream's
/// `_IsWithinDist` is a strict `distsq < maxdist * maxdist`, so a body at *exactly* the limit is
/// out — the opposite convention to [`out_of_loot_range`], whose `range * range < distsq` still
/// admits it. Two lines of the reference, two boundaries; the port keeps both.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::_IsWithinDist`
fn outside_release_reach(max_dist: f32, distance_sq: f32) -> bool {
    distance_sq >= max_dist * max_dist
}

/// Takes `CORPSE_DYNFLAG_LOOTABLE` back off an emptied body and pushes the word to everyone
/// watching, so the bones stop sparkling for the next enemy who runs past them. A no-op when the
/// bit is already clear (the corpse decayed out from under the window, a second release).
///
/// The `CORPSE_FIELD_ITEM` words a corpse create carries are the client's one-shot bake — but the
/// flag fields are not, so this rides the ordinary values-update lane rather than needing the body
/// re-created.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` —
/// `corpse->RemoveFlag(CORPSE_FIELD_DYNAMIC_FLAGS, CORPSE_DYNFLAG_LOOTABLE)`
fn clear_corpse_lootable(world: &mut MapState, corpse: ObjectGuid) {
    /// upstream: classic/src/game/Entities/UpdateFields.h `CORPSE_FIELD_DYNAMIC_FLAGS`
    /// (`OBJECT_END + 0x1E` = 36).
    const CORPSE_FIELD_DYNAMIC_FLAGS: u16 = 36;
    let Some(body) = world.sim.corpse.corpse_or_bones_mut(corpse) else {
        return;
    };
    let before = body.dynamic_flags;
    body.dynamic_flags &= !entities::corpse_dynflag::LOOTABLE;
    let (flags, position) = (body.dynamic_flags, body.position);
    if flags == before {
        return;
    }
    let Some(update) = raw::values_update(corpse, &[(CORPSE_FIELD_DYNAMIC_FLAGS, flags)]) else {
        return;
    };
    for observer in world.players_near_pos(&position) {
        world.send_raw_update(observer, update.clone());
    }
}

/// Closes a player-corpse loot window (`CMSG_LOOT_RELEASE` on a `HIGHGUID_CORPSE` guid).
///
/// The reference's corpse arm shares nothing with the creature one. It re-checks the distance *at
/// release time* and walks away without clearing anything when the looter has stepped off the body
/// — a release from out of reach leaves the bones lootable and still sparkling for whoever gets
/// there next — and when it does clear, it clears the loot outright and takes
/// `CORPSE_DYNFLAG_LOOTABLE` back off. There is no loot-status ladder and no decay to pull forward:
/// bones already carry their own sixty-minute life, and a resurrectable body belongs to its owner.
///
/// One deliberate difference in mechanism, shared with the rest of [`release_loot`] rather than
/// invented here: upstream's corpse arm never calls `SetPlayerIsNotLooting` and never sends a
/// release response, so the releasing client keeps a stale loot guid pointing at a body it has
/// already closed. This port drops the open-window record and acknowledges the close for every
/// target class alike — the `looting` map is what `CMSG_AUTOSTORE_LOOT_ITEM` resolves through, and
/// leaving it pointing at emptied bones would let a stale click address them.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` — the `HIGHGUID_CORPSE` arm
fn release_corpse_loot(world: &mut MapState, player_guid: ObjectGuid, target: ObjectGuid) {
    // upstream reaches `Loot::Release` only through `sLootMgr.GetLoot`, which yields nothing once
    // the loot is gone — so a repeat release is not merely harmless here, it never runs.
    let loot_exists = world.sim.loot_state.loot.contains_key(&target);
    world.sim.loot_state.looting.remove(&player_guid);
    if !loot_exists {
        return;
    }
    send_release_for(world, player_guid, target);
    // upstream: `if (!corpse || !corpse->IsWithinDistInMap(player, INTERACTION_DISTANCE)) return;`
    let Some(corpse_pos) = world
        .sim
        .corpse
        .corpse_or_bones(target)
        .map(|corpse| corpse.position)
    else {
        return;
    };
    let Some(Entity::Player(looter)) = world.sim.map.get(player_guid) else {
        return;
    };
    let looter_pos = looter.position;
    if outside_release_reach(
        corpse_release_range(world.combat_reach(player_guid)),
        distance_3d_sq(&looter_pos, &corpse_pos),
    ) {
        return;
    }
    // `IsLootedFor(player)`, not `IsLootedForAll`: a body is looted by one enemy, and this port
    // models a loot with no shared context as owned by the releaser alone.
    if !loot_is_done(world, target, player_guid) {
        return;
    }
    // upstream: `Clear()` + the dynamic-flag removal.
    world.sim.loot_state.loot.remove(&target);
    world
        .sim
        .loot_state
        .ffa_taken
        .retain(|(corpse, _), _| *corpse != target);
    clear_corpse_lootable(world, target);
}

/// The emptied object drops to `GO_JUST_DEACTIVATED` while it still stands, and its own gameobject
/// AI hears that (Marshal Haggard's Chest rousing the Forlorn Spirit). The looter is passed as the
/// user: upstream passes none here, which turns every `AttackStart(user)` in such a hook into a
/// no-op — see `UPSTREAM_BUGS.md` (Loot release drops the looter from `OnLootStateChange`). The
/// instance-script half fires from the despawn that follows.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` →
/// `go->SetLootState(GO_JUST_DEACTIVATED)` → `GameObjectAI::OnLootStateChange`
fn tell_emptied_chest_ai(world: &mut MapState, target: ObjectGuid, looter: ObjectGuid) {
    world.dispatch_go_script(target, |script, ctx| {
        script.on_loot_state_change(ctx, crate::scripts::go_loot_state::JUST_DEACTIVATED, looter);
    });
}

/// Closes a player's loot window (`CMSG_LOOT_RELEASE`); a fully emptied corpse stops sparkling.
///
/// upstream: `WorldSession::HandleLootReleaseOpcode` / `Loot::Release`.
pub(crate) fn release_loot(world: &mut MapState, player_guid: ObjectGuid, target: ObjectGuid) {
    // A player's body has its own arm upstream, sharing none of the creature machinery below.
    if target.is_corpse() {
        release_corpse_loot(world, player_guid, target);
        return;
    }
    let loot_exists = world.sim.loot_state.loot.contains_key(&target);
    // Read before anything below moves the ladder: which window this is depends on the rung the
    // target is still standing on. Meaningless for a game-object / item target, whose arms are
    // selected first.
    let kind = creature_loot_kind(world, target);
    world.sim.loot_state.looting.remove(&player_guid);
    // A held chest is released back to `GO_STATE_READY` (lid down) and becomes openable by the
    // next player. Guarded on the flag rather than on the type so nothing else's pose is touched:
    // only a chest is ever `IsInUse()` (see [`open_chest_loot`]).
    // upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SetPlayerIsNotLooting` (:1219) →
    // `SetInUse(false)`, reached from `Loot::Release`.
    if world.gameobject_in_use(target) {
        world.set_gameobject_in_use(target, false);
    }
    if release_action(loot_exists, false) == ReleaseAction::Nothing {
        // Still acknowledge the release so a client racing with a party member's finish never
        // stays stuck kneeling in the loot animation, while skipping the end-of-loot machine.
        send_release_for(world, player_guid, target);
        return;
    }
    send_release_for(world, player_guid, target);
    // The round-robin current looter releasing opens the corpse's remaining items to every
    // owner. This runs *before* the looted-out test, exactly as upstream's `Release` marks
    // `isReleased` ahead of its `IsLootedForAll` arms — an item only this player could take is
    // takeable by the rest of the group the moment they walk away, so the corpse is not "done".
    // upstream: the `isReleased` path in `GetSlotTypeForSharedLoot`.
    release_for_all_owners(world, player_guid, target);
    if release_action(loot_exists, loot_is_done(world, target, player_guid))
        == ReleaseAction::Finish
    {
        // Everyone else still parked on this loot has their window force-closed before the
        // target's end-of-loot machine runs. upstream: `Loot::SendReleaseForAll`.
        for other in window_openers(&world.sim.loot_state.looting, target) {
            world.sim.loot_state.looting.remove(&other);
            send_release_for(world, other, target);
        }
        // A gathering vein (a CHEST with a use budget) refills instead of despawning until its
        // budget is spent. upstream: Loot::Release's GAMEOBJECT_TYPE_CHEST vein arm.
        if target.is_game_object() && world.vein_refills(target, player_guid) {
            // Re-roll on the next open: drop the loot but keep the node spawned — and its skill-up
            // record, so mining the same vein again pays nothing more. upstream: Clear + FillLoot
            // + GO_READY, which touch the loot only, never `m_SkillupSet`.
            world.sim.loot_state.loot.remove(&target);
            world.sim.loot_state.context.remove(&target);
            world
                .sim
                .loot_state
                .ffa_taken
                .retain(|(c, _), _| *c != target);
            return;
        }
        world.sim.loot_state.loot.remove(&target);
        world.sim.loot_state.context.remove(&target);
        world
            .sim
            .loot_state
            .ffa_taken
            .retain(|(c, _), _| *c != target);
        if target.is_game_object() {
            tell_emptied_chest_ai(world, target, player_guid);
            // A chest with `chest.chestRestockTime` does not despawn when emptied: it stays in the
            // world, closed and unopenable, and refills in place once its restock timer runs out.
            // `chest.consumable` overrides that ("consumable confirmed to override chest restock").
            // upstream: the `GAMEOBJECT_TYPE_CHEST` arm of `GameObject::Update`'s
            // `GO_JUST_DEACTIVATED` block — `SetLootState(GO_NOT_READY)` + `return`.
            if let Some(delay) = chest_restock_delay(world, target) {
                // The skill-up record outlives the restock (upstream's `m_reStockTimer` arm leaves
                // `m_SkillupSet` alone); only a respawn clears it.
                world
                    .sim
                    .respawn
                    .chest_restocks
                    .insert(target, Instant::now() + delay);
                // The chest is standing there closed and unopenable now, so it must stop
                // glittering for everyone who could see it — `go_loot_ready` reads the map just
                // written, and it gates the QUESTGIVER/CHEST arm of the dyn-flags word.
                // upstream: the `ForceValuesUpdateAtIndex(GAMEOBJECT_DYN_FLAGS)` beside
                // `SetLootState(GO_NOT_READY)` in classic/src/game/Entities/GameObject.cpp
                // `GameObject::Update` (:363).
                world.broadcast_go_dyn_flags(target);
                return;
            }
            // An emptied chest despawns and respawns later. upstream: GameObject loot states.
            world.despawn_gameobject(target, Instant::now());
        } else if target.is_item() {
            // An emptied container item (clam, spice bag) is consumed.
            // upstream: Loot::Release's HIGHGUID_ITEM default arm (DestroyItem when looted).
            let placement = match world.sim.map.get(player_guid) {
                Some(Entity::Player(player)) => player
                    .items
                    .iter()
                    .find(|item| item.guid == target)
                    .map(|item| (item.bag, item.slot)),
                _ => None,
            };
            if let Some((bag, slot)) = placement {
                world.destroy_item(player_guid, bag, slot, 0);
            }
            // The `item_instance` delete cascades the rows away; a container that somehow survived
            // its emptied window (no placement found) still has to be cleared, and either way the
            // guid stops being persistent.
            persist_item_loot_window(world, target);
            world.sim.loot_state.persistent_item_loot.remove(&target);
        } else {
            // A creature's three windows end on three different rungs of the loot ladder; which
            // one was just emptied is derived from the target's own state, not carried on the loot.
            // upstream: the `LOOT_PICKPOCKETING` / `LOOT_SKINNING` / `LOOT_CORPSE` arms of
            // `Loot::Release`, each ending in a `SetLootStatus`.
            let status = match kind {
                CreatureLootKind::Pickpocketing => CreatureLootStatus::Pickpocketed,
                CreatureLootKind::Corpse => CreatureLootStatus::Looted,
                CreatureLootKind::Skinning => CreatureLootStatus::Skinned,
            };
            world.broadcast_dynamic_flags(target);
            set_loot_status(world, target, status, false);
        }
    } else if kind == CreatureLootKind::Skinning
        && !target.is_game_object()
        && !target.is_item()
        && world.sim.loot_state.loot.contains_key(&target)
    {
        // The skinner walked away with hide still in the window: it goes back on offer through the
        // ordinary loot window rather than another skinning cast.
        offer_abandoned_hide_to_group(world, player_guid, target);
        set_loot_status(world, target, CreatureLootStatus::SkinAvailable, false);
    } else if target.is_game_object()
        && world.sim.loot_state.loot.contains_key(&target)
        && matches!(
            world.sim.map.get(target),
            Some(Entity::GameObject(go)) if go.go_type == entities::go_type::CHEST
        )
    {
        // A partially-looted chest is scheduled to despawn (then respawn) so abandoned loot is
        // not stranded forever. upstream: GameObject::SetChestDespawn (5 min).
        world
            .sim
            .respawn
            .chest_despawns
            .entry(target)
            .or_insert_with(|| Instant::now() + Duration::from_mins(5));
    } else if target.is_creature() && world.sim.loot_state.loot.contains_key(&target) {
        // Round-robin release may have just opened remaining items to other party members (or
        // removed a stale sparkle): resync `UNIT_DYNAMIC_FLAGS` for nearby observers.
        world.broadcast_dynamic_flags(target);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roll_votes(entries: &[(u32, Option<u8>, u8)]) -> Vec<(ObjectGuid, RollVoteEntry)> {
        entries
            .iter()
            .map(|&(counter, vote, number)| {
                (
                    ObjectGuid::from_high_counter(shared::HighGuid::Player, counter),
                    RollVoteEntry { vote, number },
                )
            })
            .collect()
    }

    #[test]
    fn need_beats_greed_regardless_of_roll() {
        // Arrange: a greed of 99 against a need of 5.
        let votes = roll_votes(&[(1, Some(2), 99), (2, Some(1), 5)]);

        // Act / Assert: the needing player wins.
        assert_eq!(
            loot_roll_winner(&votes),
            Some(ObjectGuid::from_high_counter(shared::HighGuid::Player, 2))
        );
    }

    #[test]
    fn highest_roll_wins_within_a_category_and_ties_favor_the_earlier_voter() {
        // Arrange: two greeds, the second higher; then an equal-roll tie.
        let votes = roll_votes(&[(1, Some(2), 40), (2, Some(2), 70)]);
        assert_eq!(
            loot_roll_winner(&votes),
            Some(ObjectGuid::from_high_counter(shared::HighGuid::Player, 2)),
            "higher greed wins"
        );
        let tie = roll_votes(&[(1, Some(1), 50), (2, Some(1), 50)]);
        assert_eq!(
            loot_roll_winner(&tie),
            Some(ObjectGuid::from_high_counter(shared::HighGuid::Player, 1)),
            "a tie goes to the earlier voter"
        );
    }

    /// Upstream keeps exactly ONE corpse deadline per creature (`m_corpseExpirationTime`), so
    /// `Creature::ReduceCorpseDecayTimer` shortens a *temp summon's* despawn as well as a plain
    /// corpse's decay: a picked-clean summon body is gone two minutes later, not five. The clamp
    /// only ever pulls the deadline forward, which is why the divergence stayed invisible while
    /// summon corpses lingered a flat 60 s — 60 s is already inside the floor.
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::ReduceCorpseDecayTimer`
    #[test]
    fn looting_a_summon_corpse_clean_pulls_its_despawn_to_the_looting_floor() {
        let now = Instant::now();
        assert_eq!(
            reduced_summon_despawn(now + Duration::from_mins(5), now),
            now + Duration::from_mins(2),
            "Corpse.Decay.NORMAL's 300 s collapses to MINIMUM_LOOTING_TIME"
        );
        assert_eq!(
            reduced_summon_despawn(now + Duration::from_hours(1), now),
            now + Duration::from_mins(2),
            "a world-boss summon's hour collapses too"
        );
        assert_eq!(
            reduced_summon_despawn(now + Duration::from_mins(1), now),
            now + Duration::from_mins(1),
            "a deadline already inside the floor is untouched — the old flat minute never moved"
        );
        assert_eq!(
            reduced_summon_despawn(now + Duration::from_secs(5), now),
            now + Duration::from_secs(5),
            "an Explosive Sheep's 5 s body is never *extended* to the two-minute floor"
        );
    }

    /// A click on a slot the loot does not have at all is the only `EQUIP_ERR_ITEM_NOT_FOUND`
    /// case. A slot that *exists* but was already taken is a rights failure upstream (looting an
    /// item clears its `allowedGuid`, so `GetSlotTypeForSharedLoot` answers `MAX_LOOT_SLOT_TYPE`),
    /// and rights failures get a bare `Loot::Release` with no equip error.
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleAutostoreLootItemOpcode`
    #[test]
    fn autostore_separates_a_missing_slot_from_a_slot_with_no_right() {
        assert_eq!(
            autostore_gate(None, None),
            AutostoreGate::NotFound,
            "no such window slot: SendEquipError(ITEM_NOT_FOUND) + Release"
        );
        assert_eq!(
            autostore_gate(Some(true), Some(loot::slot_type::NORMAL)),
            AutostoreGate::NoRight,
            "an already-taken slot is a rights failure, not a missing item"
        );
        assert_eq!(
            autostore_gate(Some(false), None),
            AutostoreGate::NoRight,
            "hidden from this viewer == MAX_LOOT_SLOT_TYPE"
        );
        assert_eq!(
            autostore_gate(Some(false), Some(loot::slot_type::VIEW)),
            AutostoreGate::NoRight,
            "a roll is in progress (LOOT_SLOT_VIEW)"
        );
        assert_eq!(
            autostore_gate(Some(false), Some(loot::slot_type::NORMAL)),
            AutostoreGate::Store
        );
    }

    /// Upstream's reject list is `isBlocked || LOOT_SLOT_VIEW || LOOT_SLOT_REQS ||
    /// MAX_LOOT_SLOT_TYPE` — `LOOT_SLOT_MASTER` is *not* in it, so the master looter can autostore
    /// an above-threshold drop out of their own window instead of round-tripping it through
    /// `CMSG_LOOT_MASTER_GIVE` targeted at themselves.
    /// upstream: classic/src/game/Loot/LootHandler.cpp:59
    #[test]
    fn autostore_lets_the_master_looter_take_an_above_threshold_drop() {
        assert_eq!(
            autostore_gate(Some(false), Some(loot::slot_type::MASTER)),
            AutostoreGate::Store
        );
    }

    /// `SMSG_LOOT_REMOVED` goes to everyone looking at that corpse, not just the player who took
    /// the item — a group member with the same window open must see the line disappear. Only a
    /// free-for-all drop is removed from the taker's window alone, since it is still there for the
    /// others.
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SendItem` / `Loot::NotifyItemRemoved`
    #[test]
    fn a_taken_slot_is_removed_from_every_open_window_on_that_corpse() {
        let guid = |counter| ObjectGuid::from_high_counter(shared::HighGuid::Player, counter);
        let corpse = ObjectGuid::from_high_counter(shared::HighGuid::Unit, 9);
        let other_corpse = ObjectGuid::from_high_counter(shared::HighGuid::Unit, 10);
        let looting = HashMap::from([
            (guid(1), corpse),
            (guid(2), corpse),
            (guid(3), other_corpse),
        ]);

        assert_eq!(
            removal_recipients(&looting, corpse, guid(1), false),
            vec![guid(1), guid(2)],
            "a plain drop clears from both open windows, and never from another corpse's"
        );
        assert_eq!(
            removal_recipients(&looting, corpse, guid(1), true),
            vec![guid(1)],
            "a free-for-all drop is only spent for the taker"
        );
    }

    /// A player's `UNIT_FIELD_COMBATREACH`.
    const PLAYER_REACH: f32 = 1.5;

    /// The loot range is `max(5, targetReach + 4/3 + playerReach)`, not `5 + targetReach +
    /// playerReach`: for two ordinary bodies (1.5 combat reach each) the sum is 4.33, the floor
    /// wins, and the window is a flat 5 yards — three yards tighter than adding the reaches to the
    /// floor. Only a genuinely large corpse widens it.
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode`
    #[test]
    fn loot_range_is_the_combat_reach_floor_not_the_sum() {
        let ordinary = unit_loot_range(PLAYER_REACH, PLAYER_REACH);

        assert!(
            out_of_loot_range(ordinary, 6.0 * 6.0),
            "an ordinary corpse 6 yards off is out of reach — the range is the 5-yard floor"
        );
        assert!(
            !out_of_loot_range(ordinary, 4.9 * 4.9),
            "just inside the floor is lootable"
        );
        // A big body (combat reach 10) widens the window to 10 + 4/3 + 1.5 = 12.83.
        let large = unit_loot_range(PLAYER_REACH, 10.0);
        assert!(
            !out_of_loot_range(large, 12.0 * 12.0),
            "a large corpse is lootable from beyond the floor"
        );
        assert!(out_of_loot_range(large, 13.0 * 13.0));
    }

    /// A *player's* body is a flat five yards, and nothing widens it: the reference's corpse arm
    /// writes the bare literal where the unit arm sums both combat reaches onto the floor. So the
    /// same 6-yard gap that an Onyxia-sized creature would still be lootable across is refused over
    /// a set of bones, and a player with a big hitbox gets no more room than anyone else.
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` — the
    /// `lguid.IsCorpse()` arm
    #[test]
    fn a_corpse_is_lootable_from_a_flat_five_yards_that_no_reach_widens() {
        assert!(
            !out_of_loot_range(CORPSE_LOOT_RANGE, 4.9 * 4.9),
            "standing over the body"
        );
        assert!(
            out_of_loot_range(CORPSE_LOOT_RANGE, 5.1 * 5.1),
            "a step past five yards is out of reach"
        );
        assert!(
            out_of_loot_range(CORPSE_LOOT_RANGE, 6.0 * 6.0),
            "and the reaches that widen a unit's window do not widen a corpse's"
        );
        assert!(
            !out_of_loot_range(unit_loot_range(PLAYER_REACH, 10.0), 6.0 * 6.0),
            "…which is exactly what a large *unit* at the same 6 yards would still allow"
        );
    }

    /// The release gate is the other one: `IsWithinDistInMap(player, INTERACTION_DISTANCE)` adds
    /// both combat reaches, so a body can be *released* from 6.5 yards though it could only be
    /// opened from 5 — and its boundary is inclusive where the open gate's is exclusive.
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` (the `HIGHGUID_CORPSE` arm) →
    /// `WorldObject::_IsWithinDist`
    #[test]
    fn releasing_a_corpse_reaches_further_than_opening_it_did() {
        let release = corpse_release_range(PLAYER_REACH);

        assert!(
            !outside_release_reach(release, 6.0 * 6.0),
            "six yards is past the open range but still inside the release range"
        );
        assert!(
            out_of_loot_range(CORPSE_LOOT_RANGE, 6.0 * 6.0),
            "…and the open range really is the tighter of the two"
        );
        assert!(
            outside_release_reach(release, 6.6 * 6.6),
            "past 5 + the looter's own reach, the release does not count"
        );
        assert!(
            outside_release_reach(release, release * release),
            "the reference's `distsq < maxdist * maxdist` puts the exact limit OUTSIDE"
        );
    }

    /// The insignia purse is the whole of a Warsong / Arathi corpse's loot, so its shape is the
    /// difference between an empty window and a working one. The reference's curve: ~6 copper at
    /// level 10, ~5.6 silver at level 60 for a mid roll, and `Rate.Drop.Money` multiplies it.
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot(Player*, Corpse*, LootType)`
    #[test]
    fn insignia_coin_scales_with_the_victims_level_and_the_money_rate() {
        // 100 * 0.016 * (60 / 5.76)^2.5 = 560 copper.
        assert_eq!(insignia_gold(100, 60, 1.0), 560);
        // The same roll at level 10 is the reference's "~6 copper".
        assert_eq!(insignia_gold(100, 10, 1.0), 6);
        assert!(
            insignia_gold(150, 60, 1.0) > insignia_gold(50, 60, 1.0),
            "the 50..=150 roll spreads the purse"
        );
        assert_eq!(
            insignia_gold(100, 60, 2.0),
            1120,
            "Rate.Drop.Money multiplies the whole product"
        );
    }

    /// Upstream reaches `Loot::Release` only through `sLootMgr.GetLoot(player, guid)`, and that
    /// returns nothing once the target's loot object has been destroyed — so a release arriving
    /// after the corpse was already picked clean (a second `CMSG_LOOT_RELEASE`, or the forced
    /// release this port now sends on a desynced autostore click) is a no-op. Without the guard it
    /// re-runs the end-of-loot machine: a second `despawn_gameobject`, a second corpse-decay pull,
    /// a second temp-summon despawn cut.
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootReleaseOpcode`
    #[test]
    fn a_release_after_the_loot_is_gone_does_not_re_run_the_despawn_machine() {
        assert_eq!(release_action(false, true), ReleaseAction::Nothing);
        assert_eq!(release_action(true, true), ReleaseAction::Finish);
        assert_eq!(release_action(true, false), ReleaseAction::CloseWindow);
    }

    /// The master-give ladder answers with three different mechanisms, and each rejection has its
    /// own: a target who is not there gets `LOOT_ERROR_PLAYER_NOT_FOUND` (not the generic
    /// "can't assign to that player"), a window slot that does not exist gets an *equip* error, and
    /// a slot that exists but is not the master's to hand out is refused in silence — upstream only
    /// logs it.
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootMasterGiveOpcode`
    #[test]
    fn master_give_answers_each_rejection_the_way_the_reference_does() {
        assert_eq!(
            master_give_gate(
                false,
                true,
                true,
                MasterGiveSlot::Present(Some(loot::slot_type::MASTER))
            ),
            MasterGiveGate::LootError(LOOT_ERROR_PLAYER_NOT_FOUND),
            "FindPlayer failed — that is its own error, checked before anything else"
        );
        assert_eq!(
            master_give_gate(
                true,
                false,
                true,
                MasterGiveSlot::Present(Some(loot::slot_type::MASTER))
            ),
            MasterGiveGate::LootError(LOOT_ERROR_DIDNT_KILL),
            "not the master looter"
        );
        assert_eq!(
            master_give_gate(
                true,
                true,
                false,
                MasterGiveSlot::Present(Some(loot::slot_type::MASTER))
            ),
            MasterGiveGate::LootError(LOOT_ERROR_MASTER_OTHER),
            "not in the group / not on this map"
        );
        assert_eq!(
            master_give_gate(true, true, true, MasterGiveSlot::Missing),
            MasterGiveGate::EquipError(inventory::fail::NOT_FOUND),
            "no such window slot is an equip error, not a loot error"
        );
        assert_eq!(
            master_give_gate(
                true,
                true,
                true,
                MasterGiveSlot::Present(Some(loot::slot_type::NORMAL))
            ),
            MasterGiveGate::Silent,
            "a below-threshold / quest / free-for-all slot is not master-assignable: log only"
        );
        assert_eq!(
            master_give_gate(true, true, true, MasterGiveSlot::Present(None)),
            MasterGiveGate::Silent,
            "an already-taken slot is likewise refused in silence"
        );
        assert_eq!(
            master_give_gate(
                true,
                true,
                true,
                MasterGiveSlot::Present(Some(loot::slot_type::MASTER))
            ),
            MasterGiveGate::Give
        );
    }

    #[test]
    fn all_passing_has_no_winner() {
        // Arrange: everyone passed (vote 0) or never voted.
        let votes = roll_votes(&[(1, Some(0), 0), (2, None, 0)]);

        // Act / Assert
        assert_eq!(loot_roll_winner(&votes), None);
    }
}

/// The `CreatureLootStatus` ladder: which rung each loot window ends on, and what each rung does to
/// the corpse — the skinnable flag, the loot sparkle, the decay deadline, the restock timer.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetLootStatus`
#[cfg(test)]
mod loot_status_tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{
        CreatureLootStatus, ObjectGuid, UNIT_FLAG_SKINNABLE, release_loot, roll_corpse_loot,
        set_loot_status,
    };
    use crate::entities::{Creature, Entity};
    use crate::loot;
    use crate::world::harness::TestMap;

    /// Any non-zero `skinning_loot_template` id: the empty test store rolls it to an empty hide,
    /// which is all these tests need — what matters is that the template *has* one.
    const SOME_SKINNING_LOOT: u32 = 7;
    /// Likewise for `pickpocketing_loot_template`.
    const SOME_PICKPOCKET_LOOT: u32 = 11;
    /// The looting grace an emptied corpse still gets. upstream: `MINIMUM_LOOTING_TIME`.
    const MINIMUM_LOOTING_TIME: Duration = Duration::from_mins(2);

    /// A fresh corpse on the map, decaying an hour out so any acceleration is unmistakable.
    fn corpse(map: &mut TestMap, skinning_loot_id: u32) -> ObjectGuid {
        let guid = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.skinning_loot_id = skinning_loot_id;
        });
        map.map()
            .sim
            .corpse
            .decay
            .insert(guid, Instant::now() + Duration::from_hours(1));
        guid
    }

    /// One ordinary, unconditional drop still sitting in a window.
    fn a_drop() -> loot::LootSlot {
        loot::LootSlot {
            slot: 0,
            item: 4306,
            count: 1,
            display_id: 0,
            quality: 1,
            needs_quest: false,
            condition: 0,
            free_for_all: false,
            looted: false,
            random_property_id: 0,
            current_looter_pass: false,
        }
    }

    fn status(map: &mut TestMap, guid: ObjectGuid) -> CreatureLootStatus {
        map.map().sim.loot_state.loot_status(guid)
    }

    fn is_skinnable(map: &mut TestMap, guid: ObjectGuid) -> bool {
        matches!(
            map.map().sim.map.get(guid),
            Some(Entity::Creature(body)) if body.unit_flags & UNIT_FLAG_SKINNABLE != 0
        )
    }

    fn decay_within(map: &mut TestMap, guid: ObjectGuid, window: Duration) -> bool {
        map.map()
            .sim
            .corpse
            .decay
            .get(&guid)
            .is_some_and(|&at| at <= Instant::now() + window)
    }

    /// A beast whose template drops nothing at all is looted the instant it dies — there is nothing
    /// to open — so its hide goes on offer straight away. Waiting for a loot *release* that can
    /// never come leaves every drop-less skinnable beast permanently unskinnable.
    ///
    /// upstream: `Loot::CreateLoot`'s `LOOT_CORPSE` arm falls through to
    /// `SetLootStatus(CREATURE_LOOT_STATUS_LOOTED)` when `FillLoot` yields nothing.
    #[tokio::test]
    async fn a_beast_that_drops_nothing_is_skinnable_the_moment_it_dies() {
        // Arrange: a corpse with no loot id and no coin, but a skinning template.
        // (`Corpse.EmptyLootShow` is off in the harness baseline.)
        let mut map = TestMap::new();
        let killer = map.spawn_player(|_| {});
        let body = corpse(&mut map, SOME_SKINNING_LOOT);

        // Act: the death-time loot roll comes up empty.
        roll_corpse_loot(map.map(), body, killer, &[]);

        // Assert
        assert_eq!(status(&mut map, body), CreatureLootStatus::Looted);
        assert!(
            is_skinnable(&mut map, body),
            "a drop-less beast with skinning loot must still offer its hide"
        );
    }

    /// The same corpse without a skinning template has nothing left for anyone, so it starts its
    /// short decay immediately instead of lying around until its respawn.
    ///
    /// upstream: `Creature::SetLootStatus`'s `LOOTED` else-arm → `ReduceCorpseDecayTimer`.
    #[tokio::test]
    async fn a_drop_less_corpse_with_no_hide_starts_decaying_at_once() {
        // (`Corpse.EmptyLootShow` is off in the harness baseline, so no fake-window roll fires.)
        let mut map = TestMap::new();
        let killer = map.spawn_player(|_| {});
        let body = corpse(&mut map, 0);

        // Act
        roll_corpse_loot(map.map(), body, killer, &[]);

        // Assert
        assert_eq!(status(&mut map, body), CreatureLootStatus::Looted);
        assert!(!is_skinnable(&mut map, body));
        assert!(
            decay_within(&mut map, body, MINIMUM_LOOTING_TIME),
            "an empty, hide-less corpse decays at the looting floor, not an hour out"
        );
    }

    /// Opening a corpse's loot window guarantees the looter the minimum looting time: a normal mob
    /// opened 55 s into its 60 s corpse life keeps its body for two more minutes instead of
    /// vanishing under the open window. A corpse with longer left keeps its own expiry.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1503-1504,
    /// `m_lootTarget->InspectingLoot()`) → classic/src/game/Entities/Creature.cpp
    /// `Creature::InspectingLoot` (:2805-2815)
    #[tokio::test]
    async fn opening_the_loot_extends_a_corpse_to_the_minimum_looting_time() {
        let mut map = TestMap::new();
        let looter = map.spawn_player(|_| {});
        let body = corpse(&mut map, 0);
        let late = Instant::now() + Duration::from_secs(5);
        map.map().sim.corpse.decay.insert(body, late);
        map.map()
            .sim
            .loot_state
            .loot
            .insert(body, loot::Loot::default());

        // Act
        let shown = super::show_content_to(map.map(), looter, body, loot::client_loot::CORPSE);

        // Assert
        assert!(shown);
        let at = map.map().sim.corpse.decay.get(&body).copied();
        assert!(
            at.is_some_and(|at| at >= late + MINIMUM_LOOTING_TIME - Duration::from_secs(10)),
            "the body lasts at least the minimum looting time: {at:?}"
        );

        // A body with an hour left is not shortened.
        let far = Instant::now() + Duration::from_hours(1);
        map.map().sim.corpse.decay.insert(body, far);
        super::show_content_to(map.map(), looter, body, loot::client_loot::CORPSE);
        assert_eq!(map.map().sim.corpse.decay.get(&body).copied(), Some(far));
    }

    /// `Corpse.EmptyLootShow` makes EVERY corpse whose loot template rolled nothing show a (fake,
    /// empty) loot window, so a mob with no drops is not instantly distinguishable from one somebody
    /// already looted; with the switch off none does. e42ef12ef removed the one-in-three
    /// `urand(0, 2) == 1` roll. A creature with no loot template and no coin never gets one — that
    /// is the `FillLoot` failure exit, looted at once.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot`'s `LOOT_CORPSE` arm —
    /// `if (sWorld.getConfig(CONFIG_BOOL_CORPSE_EMPTY_LOOT_SHOW))` (:1717)
    #[tokio::test]
    async fn an_empty_corpse_always_shows_a_window_only_when_the_switch_is_on() {
        /// A `creature_loot_template` that exists but rolls nothing.
        const EMPTY_LOOT: u32 = 31;
        let empty_template = |map: TestMap| {
            let mut map = map;
            map.map().sim.loot_state = super::LootState::new(std::sync::Arc::new(
                loot::LootStore::with_empty_creature_loot(EMPTY_LOOT),
            ));
            map
        };
        let templated = |map: &mut TestMap| {
            let body = corpse(map, 0);
            if let Some(Entity::Creature(creature)) = map.map().sim.map.get_mut(body) {
                creature.loot_id = EMPTY_LOOT;
            }
            body
        };
        // Arrange: the switch off (the harness baseline) — every empty corpse goes to LOOTED.
        let mut off = empty_template(TestMap::new());
        let killer = off.spawn_player(|_| {});

        // Act + Assert: 40 corpses, none of them faked.
        for _ in 0..40 {
            let body = templated(&mut off);
            roll_corpse_loot(off.map(), body, killer, &[]);
            assert_eq!(
                status(&mut off, body),
                CreatureLootStatus::Looted,
                "with EmptyLootShow off an empty corpse is looted the moment it drops"
            );
        }

        // Arrange: the switch on, which is what a real server ships with.
        let mut on = empty_template(
            TestMap::new().with_config(|config| config.corpse.empty_loot_show = true),
        );
        let killer = on.spawn_player(|_| {});

        // Act
        let faked = (0..60)
            .filter(|_| {
                let body = templated(&mut on);
                roll_corpse_loot(on.map(), body, killer, &[]);
                status(&mut on, body) != CreatureLootStatus::Looted
            })
            .count();

        // Assert: no roll — every empty corpse keeps its fake window.
        assert_eq!(
            faked, 60,
            "EmptyLootShow must show the window on every empty corpse"
        );

        // Act + Assert: a creature with no loot template and no coin is the `FillLoot` failure
        // exit — looted at once, the switch notwithstanding.
        let bare = corpse(&mut on, 0);
        roll_corpse_loot(on.map(), bare, killer, &[]);
        assert_eq!(
            status(&mut on, bare),
            CreatureLootStatus::Looted,
            "no template and no gold: no fake window"
        );
    }

    /// The fake window is a real, visible window for whoever may open it: the empty corpse
    /// sparkles for its killer (it used to be masked dark, so a mob that dropped nothing looked
    /// unlootable), and closing the blank window marks the corpse looted for everyone.
    ///
    /// upstream: `Loot::GetLootStatusFor` (`LOOT_STATUS_FAKE_LOOT`) → `Loot::CanLoot`, and
    /// `Loot::Release`'s `if (m_isFakeLoot)` arm (`SetLootStatus(CREATURE_LOOT_STATUS_LOOTED)`).
    #[tokio::test]
    async fn an_empty_corpse_sparkles_for_its_killer_and_closing_it_loots_it_out() {
        const EMPTY_LOOT: u32 = 31;
        let mut map = TestMap::new().with_config(|config| config.corpse.empty_loot_show = true);
        map.map().sim.loot_state = super::LootState::new(std::sync::Arc::new(
            loot::LootStore::with_empty_creature_loot(EMPTY_LOOT),
        ));
        let killer = map.spawn_player(|_| {});
        let body = corpse(&mut map, 0);
        if let Some(Entity::Creature(creature)) = map.map().sim.map.get_mut(body) {
            creature.loot_id = EMPTY_LOOT;
            creature.tapper = Some(killer);
        }
        roll_corpse_loot(map.map(), body, killer, &[]);
        assert!(
            map.map()
                .sim
                .loot_state
                .loot
                .get(&body)
                .is_some_and(|loot| loot.fake && loot.items.is_empty() && loot.gold == 0),
            "the corpse holds a fake, empty window"
        );
        assert!(
            super::can_loot(&map.map().sim, killer, body),
            "the empty corpse sparkles for its killer"
        );

        // Act: the killer opens the blank window and closes it.
        map.map().sim.loot_state.looting.insert(killer, body);
        release_loot(map.map(), killer, body);

        // Assert
        assert_eq!(status(&mut map, body), CreatureLootStatus::Looted);
        assert!(
            !super::can_loot(&map.map().sim, killer, body),
            "a closed fake window does not sparkle again"
        );
    }

    /// Emptying a corpse's own loot puts it on the `LOOTED` rung, and only there does the skinning
    /// flag appear — and only for a template that actually has skinning loot.
    ///
    /// upstream: `Loot::Release`'s `LOOT_CORPSE` arm → `Creature::SetLootStatus(LOOTED)`.
    #[tokio::test]
    async fn a_looted_corpse_is_skinnable_only_when_its_template_has_a_hide() {
        // Arrange: two emptied corpses, one skinnable template and one not.
        let mut map = TestMap::new();
        let looter = map.spawn_player(|_| {});
        let hide = corpse(&mut map, SOME_SKINNING_LOOT);
        let bare = corpse(&mut map, 0);
        for body in [hide, bare] {
            map.map()
                .sim
                .loot_state
                .loot
                .insert(body, loot::Loot::default());
            map.map().sim.loot_state.looting.insert(looter, body);

            // Act
            release_loot(map.map(), looter, body);
        }

        // Assert
        assert_eq!(status(&mut map, hide), CreatureLootStatus::Looted);
        assert_eq!(status(&mut map, bare), CreatureLootStatus::Looted);
        assert!(is_skinnable(&mut map, hide));
        assert!(
            !is_skinnable(&mut map, bare),
            "a corpse whose template has no skinning loot never becomes skinnable"
        );
        assert!(decay_within(&mut map, bare, MINIMUM_LOOTING_TIME));
        assert!(
            !decay_within(&mut map, hide, MINIMUM_LOOTING_TIME),
            "a skinnable corpse must linger for the skinner, not decay early"
        );
    }

    /// A corpse that still holds its own drops is not skinnable however its flags look — upstream
    /// refuses the cast outright with `SPELL_FAILED_TARGET_NOT_LOOTED`.
    ///
    /// upstream: `Spell::CheckCast`'s `SPELL_EFFECT_SKINNING` arm.
    #[tokio::test]
    async fn an_unlooted_corpse_cannot_be_skinned() {
        // Arrange: a flagged corpse still on the bottom rung, with its own loot untouched.
        let mut map = TestMap::new();
        let skinner = map.spawn_player(|_| {});
        let body = corpse(&mut map, SOME_SKINNING_LOOT);
        if let Some(Entity::Creature(creature)) = map.map().sim.map.get_mut(body) {
            creature.unit_flags |= UNIT_FLAG_SKINNABLE;
        }
        let mut still_full = loot::Loot::default();
        still_full.items.push(a_drop());
        map.map().sim.loot_state.loot.insert(body, still_full);

        // Act
        map.map().skin_creature(skinner, body);

        // Assert: no skinning window opened and the corpse loot is untouched.
        assert!(!map.map().sim.loot_state.looting.contains_key(&skinner));
        assert_eq!(status(&mut map, body), CreatureLootStatus::None);
    }

    /// Taking the hide too leaves nothing at all, so the body goes at the next update rather than
    /// sitting out even the two-minute looting floor.
    ///
    /// upstream: `Creature::SetLootStatus`'s `SKINNED` arm — `m_corpseExpirationTime = TimePoint()`.
    #[tokio::test]
    async fn a_skinned_corpse_leaves_at_the_next_update() {
        // Arrange: a looted, skinnable corpse whose hide window has just been emptied.
        let mut map = TestMap::new();
        let skinner = map.spawn_player(|_| {});
        let body = corpse(&mut map, SOME_SKINNING_LOOT);
        set_loot_status(map.map(), body, CreatureLootStatus::Looted, false);
        map.map().skin_creature(skinner, body);

        // Act: the skinner releases an emptied hide window.
        release_loot(map.map(), skinner, body);

        // Assert
        assert_eq!(status(&mut map, body), CreatureLootStatus::Skinned);
        assert!(!is_skinnable(&mut map, body));
        assert!(
            decay_within(&mut map, body, Duration::ZERO),
            "a spent body is removed at the next update, not two minutes later"
        );
    }

    /// A skinner who walks away with hide still in the window puts the remainder back on offer:
    /// the sparkle returns and the skinning flag stays off, because what is left is reached through
    /// the ordinary loot window now, not another skinning cast.
    ///
    /// upstream: `Loot::Release`'s `LOOT_SKINNING` else-arm →
    /// `SetLootStatus(CREATURE_LOOT_STATUS_SKIN_AVAILABLE)`.
    #[tokio::test]
    async fn a_part_taken_hide_goes_back_on_offer() {
        // Arrange: a looted corpse with a hide window holding one untaken drop.
        let mut map = TestMap::new();
        let skinner = map.spawn_player(|_| {});
        let body = corpse(&mut map, SOME_SKINNING_LOOT);
        set_loot_status(map.map(), body, CreatureLootStatus::Looted, false);
        map.map().skin_creature(skinner, body);
        if let Some(hide) = map.map().sim.loot_state.loot.get_mut(&body) {
            hide.items.push(a_drop());
        }
        map.map().sim.loot_state.looting.insert(skinner, body);

        // Act
        release_loot(map.map(), skinner, body);

        // Assert
        assert_eq!(status(&mut map, body), CreatureLootStatus::SkinAvailable);
        assert!(
            map.map().sim.loot_state.loot.contains_key(&body),
            "the untaken hide must survive the release so anyone can still take it"
        );
        assert!(!is_skinnable(&mut map, body));
        assert!(
            !decay_within(&mut map, body, MINIMUM_LOOTING_TIME),
            "a corpse with hide still on it is not spent"
        );
    }

    /// Pockets are only spent once they are actually emptied. A rogue who opens a pocket and takes
    /// nothing may open it again immediately; only the emptied-and-released pocket climbs to
    /// `PICKPOCKETED` and starts its restock timer.
    ///
    /// upstream: `Loot::Release`'s `LOOT_PICKPOCKETING` arm is guarded by `IsLootedFor(player)`.
    #[tokio::test]
    async fn pockets_are_only_spent_once_they_are_emptied() {
        // Arrange: a live mark whose pockets hold one untaken item.
        let mut map = TestMap::new();
        let rogue = map.spawn_player(|_| {});
        let mark = map.spawn_creature(|creature: &mut Creature| {
            creature.pickpocket_loot_id = SOME_PICKPOCKET_LOOT;
        });
        let mut pockets = loot::Loot::default();
        pockets.items.push(a_drop());
        // The rogue owns the window they opened — what `MapState::pickpocket` itself records, and
        // what the re-show arm's credential check reads. upstream: `Loot::Loot(Player*, Creature*,
        // LOOT_PICKPOCKETING)`'s `m_ownerSet.insert(player->GetObjectGuid())`.
        pockets.owner = Some(rogue);
        map.map().sim.loot_state.loot.insert(mark, pockets);
        map.map().sim.loot_state.looting.insert(rogue, mark);

        // Act: released with the item still in it.
        release_loot(map.map(), rogue, mark);

        // Assert: still unrobbed, and a second attempt re-opens the same window.
        assert_eq!(status(&mut map, mark), CreatureLootStatus::None);
        map.map().pickpocket(rogue, mark);
        assert_eq!(map.map().sim.loot_state.looting.get(&rogue), Some(&mark));

        // Act: this time the pocket is emptied first.
        if let Some(pockets) = map.map().sim.loot_state.loot.get_mut(&mark) {
            for slot in &mut pockets.items {
                slot.looted = true;
            }
        }
        release_loot(map.map(), rogue, mark);

        // Assert
        assert_eq!(status(&mut map, mark), CreatureLootStatus::Pickpocketed);
    }

    /// Picked pockets refuse a second hand until `Creature.PickpocketRestockDelay` has run, and
    /// then refill — they are not spent for the creature's whole life.
    ///
    /// upstream: `Spell::EffectPickPocket`'s `CanRestockPickpocketLoot` branch
    /// (`LOOT_ERROR_ALREADY_PICKPOCKETED`) + `SetLootStatus(CREATURE_LOOT_STATUS_NONE, true)`.
    #[tokio::test]
    async fn picked_pockets_refuse_a_second_hand_until_they_restock() {
        // Arrange: a robbed mark under the stock ten-minute restock delay.
        let mut map = TestMap::new();
        let rogue = map.spawn_player(|_| {});
        let mark = map.spawn_creature(|creature: &mut Creature| {
            creature.pickpocket_loot_id = SOME_PICKPOCKET_LOOT;
        });
        set_loot_status(map.map(), mark, CreatureLootStatus::Pickpocketed, false);
        let _ = map.drain_packets(rogue);

        // Act
        map.map().pickpocket(rogue, mark);

        // Assert: refused, with no window opened.
        assert_eq!(status(&mut map, mark), CreatureLootStatus::Pickpocketed);
        assert!(!map.map().sim.loot_state.looting.contains_key(&rogue));
        assert_eq!(
            map.sent_opcodes(rogue),
            vec![wire::opcodes::SMSG_LOOT_RESPONSE],
            "the client is told the pockets are already picked"
        );
    }

    /// The other side of the same timer: once it has run out the pockets are back on the bottom
    /// rung and can be picked again.
    ///
    /// upstream: `Spell::EffectPickPocket` → `SetLootStatus(CREATURE_LOOT_STATUS_NONE, true)`.
    #[tokio::test]
    async fn picked_pockets_refill_once_the_restock_delay_has_run() {
        // Arrange: the same robbed mark, with restocking configured to be instant.
        let mut map = TestMap::new().with_config(|config| {
            config.creature.pickpocket_restock_delay = 0;
        });
        let rogue = map.spawn_player(|_| {});
        let mark = map.spawn_creature(|creature: &mut Creature| {
            creature.pickpocket_loot_id = SOME_PICKPOCKET_LOOT;
        });
        set_loot_status(map.map(), mark, CreatureLootStatus::Pickpocketed, false);

        // Act
        map.map().pickpocket(rogue, mark);

        // Assert: back to untouched, with a fresh window open.
        assert_eq!(status(&mut map, mark), CreatureLootStatus::None);
        assert_eq!(map.map().sim.loot_state.looting.get(&rogue), Some(&mark));
    }

    /// The ladder only climbs. A late release naming a lower rung must not undo a higher one — that
    /// is what stops a skinned corpse being re-marked merely "looted" and coming back skinnable.
    ///
    /// upstream: `Creature::SetLootStatus`'s `if (!forced && status <= m_lootStatus) return;`
    #[tokio::test]
    async fn the_loot_ladder_only_climbs_unless_it_is_forced() {
        // Arrange: a spent corpse.
        let mut map = TestMap::new();
        let body = corpse(&mut map, SOME_SKINNING_LOOT);
        set_loot_status(map.map(), body, CreatureLootStatus::Skinned, false);

        // Act: an unforced step back down.
        set_loot_status(map.map(), body, CreatureLootStatus::Looted, false);

        // Assert: unmoved, and still not skinnable.
        assert_eq!(status(&mut map, body), CreatureLootStatus::Skinned);
        assert!(!is_skinnable(&mut map, body));

        // Act: the forced reset (the pickpocket restock) does go back down.
        set_loot_status(map.map(), body, CreatureLootStatus::None, true);

        // Assert
        assert_eq!(status(&mut map, body), CreatureLootStatus::None);
    }

    /// A respawn reuses the guid, so the ladder must be forgotten with the body — otherwise a fresh
    /// mob looks already robbed, or already skinned.
    ///
    /// This drives the REAL respawn (`respawn_creature` → `place_creature`) rather than calling
    /// `reset_loot_status` directly. Calling the reset by hand pins the function but not the
    /// wiring: deleting the call site in `place_creature` left the earlier version of this test
    /// green, which is exactly the vacuous pin the ladder cannot afford — a stale rung on a reused
    /// guid means a freshly respawned mob reads as already robbed or already skinned for the rest
    /// of the map's life.
    ///
    /// upstream: `Creature::Respawn`'s `m_lootStatus = CREATURE_LOOT_STATUS_NONE`
    #[tokio::test]
    async fn a_respawn_forgets_the_whole_loot_history() {
        // Arrange: a corpse that has been robbed and looted, parked on its respawn clock.
        let mut map = TestMap::new();
        let mark = map.spawn_creature(|creature: &mut Creature| {
            creature.pickpocket_loot_id = SOME_PICKPOCKET_LOOT;
        });
        set_loot_status(map.map(), mark, CreatureLootStatus::Pickpocketed, false);
        assert_ne!(
            status(&mut map, mark),
            CreatureLootStatus::None,
            "arrange: the mark must actually be on a rung before the respawn"
        );
        assert!(
            !map.map()
                .sim
                .loot_state
                .can_restock_pickpocket(mark, Instant::now()),
            "arrange: robbed pockets must be on a restock deadline before the respawn"
        );

        // Act: the body leaves, its return clock is pulled forward, and the respawn tick puts it
        // back — the whole real path, ending in `place_creature`. Calling `respawn_creature` alone
        // is not enough: on a despawned body it only sets the clock and returns.
        let now = Instant::now();
        map.map().despawn_creature(mark, now);
        map.map().respawn_creature(mark, now);
        map.map().process_respawns(now);

        // Assert: both the rung and the restock deadline went with the old body.
        assert_eq!(
            status(&mut map, mark),
            CreatureLootStatus::None,
            "a respawned mob is untouched again"
        );
        assert!(
            map.map()
                .sim
                .loot_state
                .can_restock_pickpocket(mark, Instant::now()),
            "and its pockets are pickable without waiting out the dead body's restock"
        );
    }

    /// A skinnable creature whose respawn timer matches its corpse decay timer (e.g. 300s)
    /// respawns IN PLACE via `respawn_creature` without despawning through `place_creature`.
    /// That path must also reset `creature_status`, or the next kill's loot release mistakes the
    /// corpse for `CreatureLootKind::Skinning` and immediately expires it (`Skinned`).
    #[tokio::test]
    async fn an_in_place_respawn_forgets_loot_status_so_skinnable_corpses_do_not_vanish() {
        let mut map = TestMap::new();
        let beast = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.skinning_loot_id = 1557;
        });
        set_loot_status(map.map(), beast, CreatureLootStatus::Looted, false);
        assert_eq!(status(&mut map, beast), CreatureLootStatus::Looted);

        let now = Instant::now();
        map.map().respawn_creature(beast, now);

        assert_eq!(
            status(&mut map, beast),
            CreatureLootStatus::None,
            "an in-place respawn must clear the prior life's Looted status"
        );
    }

    /// Under master loot, an over-threshold CONDITIONAL drop the master does not qualify for is
    /// still his to assign (`LOOT_SLOT_MASTER`), and it is the RECEIVER's condition that decides:
    /// a member who fails it is refused with `LOOT_ERROR_MASTER_OTHER` and the item stays.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `LootItem::GetSlotTypeForSharedLoot`
    /// (`isMasterForConditionalOverThreshold`, 4fb9b180a) and
    /// classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootMasterGiveOpcode`
    /// (`if (!lootItem->IsAllowed(target, pLoot)) SendLootError(LOOT_ERROR_MASTER_OTHER)`)
    #[tokio::test]
    async fn the_master_assigns_a_conditional_drop_only_to_a_member_who_qualifies() {
        use std::collections::HashSet;
        use std::sync::Arc;

        use super::{LOOT_ERROR_MASTER_OTHER, LootContext, loot_view, master_loot_give};
        use crate::conditions::ConditionStore;
        use crate::groups::LootMethod;
        use crate::world::Outgoing;
        /// `CONDITION_RACE_CLASS` (14), any race, mages only (class 8 → bit 7).
        const MAGES_ONLY: u32 = 9001;
        let mut map = TestMap::new().with_modeled_items([(a_drop().item, 0, 0)]);
        map.map().sim.condition_store = Arc::new(ConditionStore::from_rows(&[(
            MAGES_ONLY,
            14,
            0,
            1 << 7,
            0,
            0,
        )]));
        let master = map.spawn_player(|player| player.class = 1);
        let warrior = map.spawn_player(|player| player.class = 1);
        let mage = map.spawn_player(|player| player.class = 8);
        let body = corpse(&mut map, 0);
        let mut drops = loot::Loot::default();
        drops.items.push(loot::LootSlot {
            quality: 4,
            condition: MAGES_ONLY,
            ..a_drop()
        });
        map.map().sim.loot_state.loot.insert(body, drops);
        map.map().sim.loot_state.context.insert(
            body,
            LootContext {
                method: LootMethod::Master,
                threshold: 2,
                master,
                current_looter: master,
                owners: vec![master, warrior, mage],
                released: false,
                unreleased: HashSet::new(),
                rolls_checked: true,
            },
        );
        let drop = loot::LootSlot {
            quality: 4,
            condition: MAGES_ONLY,
            ..a_drop()
        };

        // Assert: the master — no mage himself — sees it as his to assign.
        assert_eq!(
            loot_view(&map.map().sim, master, body).and_then(|view| view.slot_type(&drop)),
            Some(loot::slot_type::MASTER),
            "the master looter must see the conditional item to distribute it"
        );

        // Act: assign it to the warrior, who fails the condition.
        let _ = map.drain_packets(master);
        master_loot_give(map.map(), master, body, 0, warrior);

        // Assert
        let refused = map.drain_packets(master).into_iter().any(|packet| {
            matches!(packet, Outgoing::Packet { opcode, body: bytes }
                if opcode == wire::SMSG_LOOT_RESPONSE
                    && bytes.last() == Some(&LOOT_ERROR_MASTER_OTHER))
        });
        assert!(
            refused,
            "the receiver is still checked: LOOT_ERROR_MASTER_OTHER"
        );
        assert!(
            map.map()
                .sim
                .loot_state
                .loot
                .get(&body)
                .and_then(|drops| drops.items.first())
                .is_some_and(|slot| !slot.looted),
            "the refused item stays in the corpse"
        );

        // Act: assign it to the mage, who qualifies.
        master_loot_give(map.map(), master, body, 0, mage);

        // Assert
        assert!(
            map.map()
                .sim
                .loot_state
                .loot
                .get(&body)
                .and_then(|drops| drops.items.first())
                .is_some_and(|slot| slot.looted),
            "a qualifying member receives it"
        );
    }
}

/// Looting a *player's* body: the `HIGHGUID_CORPSE` arm the port had no counterpart for, end to end
/// through the real `CMSG_LOOT` / `CMSG_LOOT_RELEASE` entry points against bones in the corpse
/// store — which is where a player's body lives, outside the entity map any creature lookup asks.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootMgr::GetLoot` (`HIGHGUID_CORPSE`) +
/// `Loot::Release`'s corpse arm + classic/src/game/Loot/LootHandler.cpp `HandleLootOpcode`
#[cfg(test)]
mod corpse_loot_tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{ObjectGuid, loot_corpse, release_loot};
    use crate::entities::{
        Appearance, Entity, Player, PlayerCorpse, Position, corpse_dynflag, corpse_flag,
    };
    use crate::loot;
    use crate::world::Outgoing;
    use crate::world::corpse_state::Bones;
    use crate::world::harness::TestMap;

    /// upstream: LootMgr.h `LOOT_ERROR_TOO_FAR`.
    const LOOT_ERROR_TOO_FAR: u8 = 4;

    /// Where the body lies. Everything else in these tests is placed relative to it.
    const CORPSE_AT: Position = Position {
        map: 0,
        zone: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        orientation: 0.0,
    };

    /// A stripped enemy's bones on the map holding `gold`, lootable bit set — the state
    /// `MapState::removed_insignia` leaves behind. Returns the bones' own corpse guid (never the
    /// owner's: bones are re-keyed when the body converts).
    fn stripped_bones(map: &mut TestMap, owner: ObjectGuid, gold: u32) -> ObjectGuid {
        let guid = ObjectGuid::from_high_counter(shared::HighGuid::Corpse, 4_000_001);
        let corpse = PlayerCorpse {
            guid,
            owner,
            position: CORPSE_AT,
            display_id: 0,
            race: 1,
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            equipment: Vec::new(),
            guild_id: 0,
            flags: corpse_flag::UNK2 | corpse_flag::BONES,
            dynamic_flags: corpse_dynflag::LOOTABLE,
            rank_snapshot: 0,
        };
        map.map().sim.corpse.bones.insert(
            guid,
            Bones {
                corpse,
                decay_at: Instant::now() + Duration::from_hours(1),
            },
        );
        map.map().sim.loot_state.loot.insert(
            guid,
            loot::Loot {
                gold,
                items: Vec::new(),
                // Coin-only bones: upstream's `!m_lootItems.empty() && !CanLoot(plr)` never asks
                // about a credential when there is nothing but gold, so these fixtures need no
                // owner. The credential tests below build their own bones WITH items.
                owner: None,
                fake: false,
            },
        );
        guid
    }

    /// A looter standing `yards` from the body, on their feet and unstunned.
    fn looter_at(map: &mut TestMap, yards: f32) -> ObjectGuid {
        map.spawn_player(|player: &mut Player| {
            player.position = Position {
                x: yards,
                ..CORPSE_AT
            };
            player.stand_state = 0;
        })
    }

    /// Every `SMSG_LOOT_RESPONSE` body sent to `who` since the last drain. The opcode carries both
    /// the window and the error toasts, so the two are told apart by shape below.
    fn loot_responses(map: &mut TestMap, who: ObjectGuid) -> Vec<Vec<u8>> {
        map.drain_packets(who)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_LOOT_RESPONSE =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect()
    }

    /// The bones' `CORPSE_FIELD_DYNAMIC_FLAGS`, or `None` once the body is gone.
    fn bones_dynamic_flags(map: &mut TestMap, bones: ObjectGuid) -> Option<u32> {
        map.map()
            .sim
            .corpse
            .corpse_or_bones(bones)
            .map(|corpse| corpse.dynamic_flags)
    }

    /// Warsong Gulch, whose `battleground_template.PlayerSkinReflootId` is `0` — so the level-scaled
    /// purse is the *entire* content of a stripped body's loot there and in Arathi Basin, and only
    /// Alterac Valley adds items on top.
    const WSG_MAP: u32 = 489;

    /// The live reach, end to end: an enemy strips the insignia off a body in a battleground, and
    /// the bones that replaces it must (a) reach the clients standing around it at all, or nothing
    /// on screen can ever be right-clicked, (b) carry `CORPSE_DYNFLAG_LOOTABLE` so the client paints
    /// them lootable, (c) hold the coin, and (d) answer a fresh `CMSG_LOOT` when the looter reopens
    /// the window they just closed. Every one of those was missing or dead before this arm existed.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::RemovedInsignia` →
    /// `Loot::Loot(Player*, Corpse*, LOOT_INSIGNIA)` → `ShowContentTo`
    #[tokio::test]
    async fn stripping_an_insignia_leaves_bones_that_are_created_lootable_and_re_openable() {
        // Arrange: a battleground map, a level-60 victim whose body lies here, an enemy over it.
        let mut map = TestMap::new()
            .with_map_id(WSG_MAP, 1)
            .with_dbc(|dbc| dbc.push_map(WSG_MAP, 3, true));
        let victim = map.spawn_player(|player: &mut Player| {
            player.position = CORPSE_AT;
            player.level = 60;
        });
        let corpse_guid = ObjectGuid::from_high_counter(shared::HighGuid::Corpse, victim.counter());
        let body = PlayerCorpse {
            guid: corpse_guid,
            owner: victim,
            position: CORPSE_AT,
            display_id: 0,
            race: 1,
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            equipment: Vec::new(),
            guild_id: 0,
            flags: corpse_flag::UNK2 | corpse_flag::LOOTABLE,
            dynamic_flags: 0,
            rank_snapshot: 0,
        };
        map.map().sim.corpse.corpses.insert(victim, body);
        let looter = looter_at(&mut map, 2.0);
        map.drain_packets(looter);

        // Act
        map.map().removed_insignia(looter, victim);

        // Assert: bones exist, lootable, holding the purse.
        let bones = *map
            .map()
            .sim
            .corpse
            .bones
            .keys()
            .next()
            .expect("the strip leaves bones behind");
        assert_eq!(
            bones_dynamic_flags(&mut map, bones),
            Some(corpse_dynflag::LOOTABLE),
            "the bones carry the dynamic lootable bit the client paints from"
        );
        assert!(
            map.map()
                .sim
                .loot_state
                .loot
                .get(&bones)
                .is_some_and(|loot| loot.gold > 0),
            "and a level-scaled purse, which in Warsong Gulch is the whole of the loot"
        );
        // …the create reached the enemy standing over them, alongside the pushed window.
        assert!(
            map.map()
                .sim
                .visible
                .get(&looter)
                .is_some_and(|seen| seen.contains(&bones)),
            "the bones were created for the observer, so there is something to right-click"
        );

        // Act again: the looter closes the window and right-clicks the bones — a bare `CMSG_LOOT`.
        release_loot(map.map(), looter, bones);
        map.drain_packets(looter);
        loot_corpse(map.map(), looter, bones);

        // Assert: the window comes back.
        assert_eq!(
            map.map().sim.loot_state.looting.get(&looter).copied(),
            Some(bones),
            "the re-open is served rather than dropped on the floor"
        );
        assert_eq!(loot_responses(&mut map, looter).len(), 1);
    }

    /// The live report (S, 2026-12-06): right-clicking a released enemy's body in a battleground made
    /// the client cast "Remove Insignia" (22027) with `TARGET_FLAG_CORPSE_ENEMY` and the corpse's
    /// guid, and nothing happened. The map never saw the corpse — only the unit and gameobject
    /// guids reached it — so the effect ran against the caster and found no body to strip. The
    /// client cast must reach the corpse's owner, leave lootable bones, and refuse a body out of
    /// the spell's reach.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `HandleCastSpellOpcode` →
    /// `Spell::EffectSkinPlayerCorpse` (`corpseTarget->GetOwnerGuid()`) → `Player::RemovedInsignia`
    #[tokio::test]
    async fn a_client_remove_insignia_cast_on_a_released_body_strips_it() {
        const REMOVE_INSIGNIA: u32 = 22027;
        const RANGE_10: u32 = 7;
        let mut spell = crate::spells::SpellTemplate::test_zeroed();
        spell.id = REMOVE_INSIGNIA;
        spell.effect = [116, 0, 0];
        spell.targets = 0x0200;
        spell.range_index = RANGE_10;
        let fixture = |looter_yards: f32| {
            let mut map = TestMap::new()
                .with_map_id(WSG_MAP, 1)
                .with_dbc(|dbc| {
                    dbc.push_map(WSG_MAP, 3, true);
                    dbc.push_spell_range(RANGE_10, 0.0, 10.0);
                })
                .with_spells([spell.clone()]);
            // The victim has released: a ghost far off at the graveyard, the body left here.
            let victim = map.spawn_player(|player: &mut Player| {
                player.position = Position {
                    x: 300.0,
                    ..CORPSE_AT
                };
                player.level = 60;
            });
            let corpse_guid =
                ObjectGuid::from_high_counter(shared::HighGuid::Corpse, victim.counter());
            map.map().sim.corpse.corpses.insert(
                victim,
                PlayerCorpse {
                    guid: corpse_guid,
                    owner: victim,
                    position: CORPSE_AT,
                    display_id: 0,
                    race: 1,
                    gender: 0,
                    appearance: Appearance {
                        skin: 0,
                        face: 0,
                        hair_style: 0,
                        hair_color: 0,
                        facial_hair: 0,
                    },
                    equipment: Vec::new(),
                    guild_id: 0,
                    flags: corpse_flag::UNK2 | corpse_flag::LOOTABLE,
                    dynamic_flags: 0,
                    rank_snapshot: 0,
                },
            );
            let looter = looter_at(&mut map, looter_yards);
            if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(looter) {
                player.spells.push(REMOVE_INSIGNIA);
            }
            (map, looter, corpse_guid)
        };
        let cast = |map: &mut TestMap, looter: ObjectGuid, corpse: ObjectGuid| {
            crate::world::cast_state::client_cast(
                map.map(),
                looter,
                REMOVE_INSIGNIA,
                &crate::world::ClientCastTargets {
                    corpse: Some(corpse),
                    mask: 0x0200,
                    ..crate::world::ClientCastTargets::default()
                },
            );
        };

        // Act: the right-click from beside the body.
        let (mut map, looter, corpse) = fixture(2.0);
        cast(&mut map, looter, corpse);

        // Assert: the body became lootable bones.
        let bones = map.map().sim.corpse.bones.keys().next().copied();
        assert!(bones.is_some(), "the strip reached the corpse's owner");
        assert_eq!(
            bones_dynamic_flags(&mut map, bones.unwrap_or(corpse)),
            Some(corpse_dynflag::LOOTABLE)
        );

        // Act: the same right-click from 40 yards away.
        let (mut far, looter, corpse) = fixture(40.0);
        cast(&mut far, looter, corpse);

        // Assert: out of reach, the body is left alone.
        assert!(
            far.map().sim.corpse.bones.is_empty(),
            "a body out of the spell's range is not stripped"
        );
    }

    /// The strip itself attributes the bones' loot to the player who did it, so the credential the
    /// window is gated on is real and not something only a test fixture ever sets.
    ///
    /// This is the end-to-end version of the refusal: nothing here writes an owner by hand.
    /// `removed_insignia` — the production `SPELL_EFFECT_SKIN_PLAYER_CORPSE` path — rolls the loot
    /// and records the stripper as its sole entitled looter, and a second enemy standing over the
    /// same bones is then refused by that record alone. Warsong Gulch's insignia loot is coin-only
    /// (`PlayerSkinReflootId` is `0`), and upstream skips the credential check on an item-less
    /// loot, so an item is pushed into the rolled window afterwards to reach the gate at all —
    /// the OWNER is left exactly as production wrote it.
    ///
    /// Mutation-checked: dropping `rolled.owner = Some(looter)` from `removed_insignia` fails this
    /// test and only this test.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot(Player*, Corpse*, LOOT_INSIGNIA)` —
    /// `m_ownerSet.insert(player->GetObjectGuid())`.
    #[tokio::test]
    async fn the_strip_records_the_stripper_as_the_bones_only_looter() {
        // Arrange: the same battleground strip as above, driven through production.
        let mut map = TestMap::new()
            .with_map_id(WSG_MAP, 1)
            .with_dbc(|dbc| dbc.push_map(WSG_MAP, 3, true));
        let victim = map.spawn_player(|player: &mut Player| {
            player.position = CORPSE_AT;
            player.level = 60;
        });
        let corpse_guid = ObjectGuid::from_high_counter(shared::HighGuid::Corpse, victim.counter());
        map.map().sim.corpse.corpses.insert(
            victim,
            PlayerCorpse {
                guid: corpse_guid,
                owner: victim,
                position: CORPSE_AT,
                display_id: 0,
                race: 1,
                gender: 0,
                appearance: Appearance {
                    skin: 0,
                    face: 0,
                    hair_style: 0,
                    hair_color: 0,
                    facial_hair: 0,
                },
                equipment: Vec::new(),
                guild_id: 0,
                flags: corpse_flag::UNK2 | corpse_flag::LOOTABLE,
                dynamic_flags: 0,
                rank_snapshot: 0,
            },
        );
        let looter = looter_at(&mut map, 2.0);

        // Act: the strip. Everything about the loot, owner included, comes from production here.
        map.map().removed_insignia(looter, victim);
        let bones = *map
            .map()
            .sim
            .corpse
            .bones
            .keys()
            .next()
            .expect("the strip leaves bones behind");
        // Warsong's insignia loot is coin-only; give it an item so the gate is reached.
        if let Some(bones_loot) = map.map().sim.loot_state.loot.get_mut(&bones) {
            bones_loot.items.push(loot::LootSlot {
                slot: 0,
                item: 2589,
                count: 1,
                display_id: 1,
                quality: 1,
                needs_quest: false,
                condition: 0,
                free_for_all: false,
                looted: false,
                random_property_id: 0,
                current_looter_pass: false,
            });
        }

        // Assert: a second enemy over the same bones is refused…
        let stranger = looter_at(&mut map, 3.0);
        map.drain_packets(stranger);
        loot_corpse(map.map(), stranger, bones);
        assert!(
            loot_responses(&mut map, stranger).is_empty(),
            "a second enemy has no claim on bones someone else stripped"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&stranger));

        // …and the stripper is served, off the attribution the strip itself wrote.
        map.drain_packets(looter);
        loot_corpse(map.map(), looter, bones);
        assert_eq!(
            loot_responses(&mut map, looter).len(),
            1,
            "the player who stripped the insignia keeps their window"
        );
    }

    /// The whole point: a `CMSG_LOOT` naming a corpse guid used to ask `sim.map.get(target)` for a
    /// creature, find none (a player's body is not an entity) and return — no window, no error, no
    /// log, and so nothing for a range gate to gate. It must open the window.
    #[tokio::test]
    async fn cmsg_loot_on_a_players_bones_opens_the_loot_window() {
        // Arrange: stripped bones with a purse, an enemy standing over them.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 560);
        let looter = looter_at(&mut map, 2.0);
        map.drain_packets(looter);

        // Act
        loot_corpse(map.map(), looter, bones);

        // Assert: a window, not an error toast — and the map records it against the bones.
        let responses = loot_responses(&mut map, looter);
        assert_eq!(responses.len(), 1, "exactly one SMSG_LOOT_RESPONSE");
        let window = responses.first().expect("one response");
        assert_eq!(
            window.get(..8),
            Some(&bones.raw().to_le_bytes()[..]),
            "the window names the bones"
        );
        assert_eq!(
            window
                .get(9..13)
                .and_then(|gold| <[u8; 4]>::try_from(gold).ok())
                .map(u32::from_le_bytes),
            Some(560),
            "and carries the insignia purse"
        );
        assert_eq!(
            map.map().sim.loot_state.looting.get(&looter).copied(),
            Some(bones),
            "the looter's open window is recorded against the bones"
        );
    }

    /// The gate the task hangs on, on the path that now reaches it: past five yards the corpse is
    /// refused with `LOOT_ERROR_TOO_FAR` and no window opens.
    #[tokio::test]
    async fn a_corpse_six_yards_off_is_refused_as_too_far() {
        // Arrange
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 560);
        let looter = looter_at(&mut map, 6.0);
        map.drain_packets(looter);

        // Act
        loot_corpse(map.map(), looter, bones);

        // Assert: the ten-byte error shape, and no window was recorded.
        assert_eq!(
            loot_responses(&mut map, looter),
            vec![[&bones.raw().to_le_bytes()[..], &[0, LOOT_ERROR_TOO_FAR]].concat()],
            "one SMSG_LOOT_RESPONSE, carrying LOOT_ERROR_TOO_FAR"
        );
        assert!(
            !map.map().sim.loot_state.looting.contains_key(&looter),
            "no window opened"
        );
    }

    /// Inside the five yards the same request is served — so the refusal above is the distance and
    /// not some other gate quietly eating the request.
    #[tokio::test]
    async fn the_same_corpse_four_yards_off_is_served() {
        // Arrange
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 560);
        let looter = looter_at(&mut map, 4.0);
        map.drain_packets(looter);

        // Act
        loot_corpse(map.map(), looter, bones);

        // Assert
        let responses = loot_responses(&mut map, looter);
        assert_eq!(responses.len(), 1);
        assert_ne!(
            responses.first().map(Vec::len),
            Some(10),
            "a served window, not the ten-byte error toast"
        );
        assert_eq!(
            map.map().sim.loot_state.looting.get(&looter).copied(),
            Some(bones)
        );
    }

    /// Upstream reaches a loot only *through* its object (`bones->m_loot`), so a body that has
    /// decayed out of the world takes its window with it however long this port's loot map outlives
    /// the guid — a corpse guid with loot but no body opens nothing.
    #[tokio::test]
    async fn loot_left_behind_by_a_vanished_body_opens_nothing() {
        // Arrange: bones with loot, then the bones despawn while the loot entry lingers.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 560);
        let looter = looter_at(&mut map, 1.0);
        map.map().sim.corpse.bones.remove(&bones);
        map.drain_packets(looter);

        // Act
        loot_corpse(map.map(), looter, bones);

        // Assert
        assert!(
            loot_responses(&mut map, looter).is_empty(),
            "no window and no error — upstream's GetLoot simply finds no object"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&looter));
    }

    /// The cheat ladder runs *before* the target is resolved, so a sitting player is told to stand
    /// up whatever they clicked. This used to be unreachable for a corpse: the handler resolved the
    /// creature first and returned in silence when there was none, swallowing the whole ladder.
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` — the
    /// `IsAlive` / `IsStandState` / `IsStunned` checks precede every object lookup
    #[tokio::test]
    async fn a_sitting_player_is_told_to_stand_before_the_corpse_is_looked_up() {
        /// upstream: LootMgr.h `LOOT_ERROR_NOTSTANDING`.
        const LOOT_ERROR_NOTSTANDING: u8 = 8;

        // Arrange: an enemy sitting on top of the bones.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 560);
        let looter = looter_at(&mut map, 1.0);
        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(looter) {
            player.stand_state = 1;
        }
        map.drain_packets(looter);

        // Act
        loot_corpse(map.map(), looter, bones);

        // Assert
        assert_eq!(
            loot_responses(&mut map, looter),
            vec![[&bones.raw().to_le_bytes()[..], &[0, LOOT_ERROR_NOTSTANDING]].concat()],
            "the stand-up toast, not silence"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&looter));
    }

    /// A dead looter is refused with an error, not in silence: the client has already dropped
    /// into the loot kneel on its `CMSG_LOOT`, and only a `SMSG_LOOT_RESPONSE` lets it out.
    /// Upstream returns without a reply; see `UPSTREAM_BUGS.md` (A dead looter is refused in
    /// silence).
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` — the
    /// `!_player->IsAlive()` check
    #[tokio::test]
    async fn a_dead_looter_is_refused_with_player_not_found_not_silence() {
        /// upstream: LootMgr.h `LOOT_ERROR_PLAYER_NOT_FOUND`.
        const LOOT_ERROR_PLAYER_NOT_FOUND: u8 = 10;

        // Arrange: a looter who died on top of the bones.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 560);
        let looter = looter_at(&mut map, 1.0);
        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(looter) {
            player.health = 0;
        }
        map.drain_packets(looter);

        // Act
        loot_corpse(map.map(), looter, bones);

        // Assert
        assert_eq!(
            loot_responses(&mut map, looter),
            vec![
                [
                    &bones.raw().to_le_bytes()[..],
                    &[0, LOOT_ERROR_PLAYER_NOT_FOUND]
                ]
                .concat()
            ],
            "a refusal the client can leave its loot kneel on, not silence"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&looter));
    }

    /// Releasing an emptied body clears its loot and takes `CORPSE_DYNFLAG_LOOTABLE` back off, so
    /// the bones stop sparkling for the next enemy who runs past — the creature ladder
    /// (`SetLootStatus`, corpse decay, the skinnable flag) has no part in it.
    #[tokio::test]
    async fn releasing_emptied_bones_clears_the_loot_and_the_lootable_bit() {
        // Arrange: bones whose purse has already been taken, looter standing over them.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 0);
        let looter = looter_at(&mut map, 1.0);
        loot_corpse(map.map(), looter, bones);
        assert_eq!(
            bones_dynamic_flags(&mut map, bones),
            Some(corpse_dynflag::LOOTABLE),
            "arrange: the bones start lootable"
        );

        // Act
        release_loot(map.map(), looter, bones);

        // Assert
        assert!(
            !map.map().sim.loot_state.loot.contains_key(&bones),
            "the loot is cleared"
        );
        assert_eq!(
            bones_dynamic_flags(&mut map, bones),
            Some(0),
            "and the lootable bit is off"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&looter));
    }

    /// …but a release sent from off the body does none of that. The reference re-checks the
    /// distance inside its corpse arm and returns before `Clear()`, so bones abandoned from range
    /// stay lootable and sparkling for whoever gets to them next.
    #[tokio::test]
    async fn releasing_from_out_of_reach_leaves_the_bones_lootable() {
        // Arrange: an emptied window, and a looter who has walked well clear of the body.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 0);
        let looter = looter_at(&mut map, 1.0);
        loot_corpse(map.map(), looter, bones);
        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(looter) {
            player.position.x = 20.0;
        }

        // Act
        release_loot(map.map(), looter, bones);

        // Assert: the window closed for the leaver, but the body kept its loot and its sparkle.
        assert!(
            map.map().sim.loot_state.loot.contains_key(&bones),
            "the loot survives a release from out of reach"
        );
        assert_eq!(
            bones_dynamic_flags(&mut map, bones),
            Some(corpse_dynflag::LOOTABLE),
            "and so does the lootable bit"
        );
    }

    /// Puts one takeable item into `target`'s loot and names `owner` its sole entitled looter —
    /// the state every single-owner loot class (bones, pockets, a hide, an opened item, a fishing
    /// catch) is left in by the cast that created it.
    fn sole_owner_loot(map: &mut TestMap, target: ObjectGuid, owner: ObjectGuid) {
        if let Some(target_loot) = map.map().sim.loot_state.loot.get_mut(&target) {
            target_loot.items.push(loot::LootSlot {
                slot: 0,
                item: 2589, // Linen Cloth — a plain, unconditional, non-quest drop.
                count: 1,
                display_id: 1,
                quality: 1,
                needs_quest: false,
                condition: 0,
                free_for_all: false,
                looted: false,
                random_property_id: 0,
                current_looter_pass: false,
            });
            target_loot.owner = Some(owner);
        }
    }

    /// A THIRD player who right-clicks bones holding items they have no claim on gets a release,
    /// not a loot window.
    ///
    /// `Loot::ShowContentTo` opens with `if (!m_lootItems.empty() && !CanLoot(plr)) {
    /// SendReleaseFor(plr); … return; }`. The port had `can_loot` — faithfully ported, arm for arm
    /// — and wired it to exactly one thing: the observer's `UNIT_DYNFLAG_LOOTABLE` sparkle. So the
    /// credential was *computed* for every viewer and *enforced* for none: a stranger walking up
    /// to a stripped body in a battleground saw no sparkle and, if their client asked anyway, was
    /// handed the window and the contents.
    ///
    /// The looter here is deliberately NOT the entitled player — a test where the looter IS the
    /// owner pins nothing, because it passes just as well with no check at all. Both halves are
    /// asserted in one test so neither can rot into vacuousness: the owner still gets their window.
    ///
    /// Mutation-checked: dropping the `can_loot` call from `show_content_to`, dropping the
    /// `send_release_for`, inserting the refused viewer into `looting` anyway, or widening
    /// `can_loot`'s single-owner arm to `true` each fail this test.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1459-1470) +
    /// `Loot::CanLoot` (:1078-1085).
    #[tokio::test]
    async fn a_third_player_is_released_from_bones_they_have_no_claim_on() {
        // Arrange: bones stripped by `owner`, with an item in the window; a stranger stands over
        // them too.
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 0);
        let owner = looter_at(&mut map, 1.0);
        sole_owner_loot(&mut map, bones, owner);
        let stranger = looter_at(&mut map, 2.0);
        map.drain_packets(stranger);

        // Act: the stranger asks for the window.
        loot_corpse(map.map(), stranger, bones);

        // Assert: a release, no window, and no record of them looting.
        assert!(
            loot_responses(&mut map, stranger).is_empty(),
            "no SMSG_LOOT_RESPONSE — the window is refused outright"
        );
        assert!(
            !map.map().sim.loot_state.looting.contains_key(&stranger),
            "a refused viewer is never recorded as an opener"
        );
        assert!(
            map.map().sim.loot_state.loot.contains_key(&bones),
            "and the loot is untouched, still waiting for its owner"
        );

        // …and the entitled player is still served, so the gate is a credential check and not a
        // blanket refusal.
        map.drain_packets(owner);
        loot_corpse(map.map(), owner, bones);
        assert_eq!(
            loot_responses(&mut map, owner).len(),
            1,
            "the player who stripped the insignia gets their window"
        );
        assert_eq!(
            map.map().sim.loot_state.looting.get(&owner).copied(),
            Some(bones),
            "and is recorded against the bones"
        );
    }

    /// The refusal is a `SMSG_LOOT_RELEASE_RESPONSE` naming the body — upstream's `SendReleaseFor`
    /// — and not silence. It matters on the wire: the client has already dropped into the loot
    /// kneel by the time the server answers, and only the release packet brings it back up. A
    /// refusal that sent nothing would leave a stranger stuck kneeling at the corpse.
    ///
    /// Mutation-checked: replacing `send_release_for` with a bare `return` fails this test.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo`'s `SendReleaseFor(plr)`.
    #[tokio::test]
    async fn the_refusal_sends_the_release_packet_that_stands_the_client_back_up() {
        // Arrange
        let mut map = TestMap::new();
        let victim = map.spawn_player(|player: &mut Player| player.position = CORPSE_AT);
        let bones = stripped_bones(&mut map, victim, 0);
        let owner = looter_at(&mut map, 1.0);
        sole_owner_loot(&mut map, bones, owner);
        let stranger = looter_at(&mut map, 2.0);
        map.drain_packets(stranger);

        // Act
        loot_corpse(map.map(), stranger, bones);

        // Assert: exactly one release, naming the bones. The guid is the body's leading `u64`;
        // the trailing byte is the reference's literal `1`.
        let releases: Vec<u64> = map
            .drain_packets(stranger)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_LOOT_RELEASE_RESPONSE =>
                {
                    assert_eq!(body.get(8), Some(&1), "SendReleaseFor writes uint8(1)");
                    body.get(0..8)
                        .and_then(|guid| guid.try_into().ok())
                        .map(u64::from_le_bytes)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            releases,
            vec![bones.raw()],
            "one SMSG_LOOT_RELEASE_RESPONSE for the body that was refused"
        );
    }

    /// Clicking a corpse whose loot was just emptied (e.g. by a party member) must still send
    /// `SMSG_LOOT_RELEASE_RESPONSE` so the 1.12.1 client exits the loot-kneel animation instead of
    /// staying stuck unable to loot until logout.
    #[tokio::test]
    async fn looting_an_already_emptied_corpse_sends_release_so_client_exits_kneel() {
        let mut map = TestMap::new();
        let looter = looter_at(&mut map, 1.0);
        let corpse = map.spawn_creature(|creature| {
            creature.position = CORPSE_AT;
            creature.health = 0;
        });
        map.drain_packets(looter);

        // Act: loot object is already gone (`loot_state.loot` has no entry for `corpse`).
        loot_corpse(map.map(), looter, corpse);

        let releases: Vec<u64> = map
            .drain_packets(looter)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_LOOT_RELEASE_RESPONSE =>
                {
                    body.get(0..8)
                        .and_then(|guid| guid.try_into().ok())
                        .map(u64::from_le_bytes)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            releases,
            vec![corpse.raw()],
            "client must get SMSG_LOOT_RELEASE_RESPONSE even when the loot is already gone"
        );
    }

    /// A late `CMSG_LOOT_RELEASE` after a party member already emptied the corpse still replies
    /// with `SMSG_LOOT_RELEASE_RESPONSE` without re-running the end-of-loot machine.
    #[tokio::test]
    async fn release_after_corpse_emptied_still_sends_release_response() {
        let mut map = TestMap::new();
        let looter = looter_at(&mut map, 1.0);
        let corpse = map.spawn_creature(|creature| {
            creature.position = CORPSE_AT;
            creature.health = 0;
        });
        map.drain_packets(looter);

        release_loot(map.map(), looter, corpse);

        let releases: Vec<u64> = map
            .drain_packets(looter)
            .into_iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_LOOT_RELEASE_RESPONSE =>
                {
                    body.get(0..8)
                        .and_then(|guid| guid.try_into().ok())
                        .map(u64::from_le_bytes)
                }
                _ => None,
            })
            .collect();
        assert_eq!(releases, vec![corpse.raw()]);
    }
}

/// Every loot class whose entitlement upstream stores as a ONE-element `m_ownerSet` must actually
/// write that owner where the credential check can read it — otherwise `Loot::CanLoot` is ported
/// but unreachable, which is the state the whole subsystem was found in.
///
/// One test per class, each driving the production cast/handler that creates the window and then
/// letting a THIRD player ask for the same window. A test where the looter IS the entitled player
/// pins nothing: it passes just as well with no attribution and no check at all. So each asserts
/// both halves — the owner served, the stranger refused.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp — the `Loot::Loot(…)` overloads that consist of
/// `m_ownerSet.insert(player->GetObjectGuid()); m_lootMethod = NOT_GROUP_TYPE_LOOT;`, against
/// `Loot::ShowContentTo`'s `if (!m_lootItems.empty() && !CanLoot(plr))`.
#[cfg(test)]
mod loot_credential_tests {
    use std::sync::Arc;

    use super::{
        CreatureLootStatus, LOOT_ERROR_LOCKED, LootState, ObjectGuid, UNIT_FLAG_SKINNABLE,
        open_item_loot, set_loot_status, show_content_to,
    };
    use crate::entities::{Creature, Entity, ItemTemplate, OwnedItem, Player};
    use crate::loot::{self, ItemInfo, LootStore, LootTable};
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// The loot id every seeded template is filed under; its value is arbitrary.
    const LOOT_ID: u32 = 55;
    /// The certain drop every seeded template yields — Linen Cloth, a plain unconditional item.
    const DROP: u32 = 2589;

    /// A map whose loot store drops `DROP` with certainty out of each named `(table, loot_id)`.
    fn map_with(drops: impl IntoIterator<Item = (LootTable, u32)>) -> TestMap {
        let store = LootStore::with_certain_drops(drops.into_iter().map(|(t, id)| (t, id, DROP)));
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        map
    }

    /// A game object's `GAMEOBJECT_STATE`, for asserting the pose `GameObject::SetInUse` forces.
    fn go_state(map: &mut TestMap, object: ObjectGuid) -> u8 {
        match map.map().sim.map.get(object) {
            Some(Entity::GameObject(go)) => go.state,
            _ => panic!("no such game object"),
        }
    }

    /// Whether `who` was sent a loot window: an `SMSG_LOOT_RESPONSE` longer than the ten-byte
    /// error toast that shares the opcode.
    fn saw_window(map: &mut TestMap, who: ObjectGuid) -> bool {
        map.drain_packets(who).into_iter().any(|packet| {
            matches!(packet, Outgoing::Packet { opcode, ref body }
                if opcode == wire::opcodes::SMSG_LOOT_RESPONSE && body.len() > 10)
        })
    }

    /// The minimal known-item record: nothing here should be asserted against beyond "the entry
    /// exists".
    fn blank_item_info() -> ItemInfo {
        ItemInfo {
            display_id: 0,
            stack_size: 1,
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
        }
    }

    /// A solo looter gets the same money toast as a grouped looter.
    ///
    /// Upstream credits the coin first and then always sends `SMSG_LOOT_MONEY_NOTIFY`; the solo path
    /// used to skip that packet even though the money was awarded.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SendGold`.
    #[tokio::test]
    async fn solo_loot_money_sends_money_notify() {
        // Arrange
        const COPPER: u32 = 1_234;
        let mut map = TestMap::new();
        let looter = map.spawn_player(|_| {});
        let corpse = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
        });
        map.map().sim.loot_state.loot.insert(
            corpse,
            loot::Loot {
                gold: COPPER,
                items: Vec::new(),
                owner: None,
                fake: false,
            },
        );
        map.map().sim.loot_state.looting.insert(looter, corpse);
        map.drain_packets(looter);

        // Act
        super::take_loot_money(map.map(), looter);

        // Assert
        let packets = map.drain_packets(looter);
        assert!(
            packets.iter().any(|packet| matches!(
                packet,
                Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_LOOT_CLEAR_MONEY && body.is_empty()
            )),
            "the loot window's money field is cleared, with an empty body"
        );
        assert!(
            packets.iter().any(|packet| matches!(
                packet,
                Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_LOOT_MONEY_NOTIFY
                        && body.as_slice() == COPPER.to_le_bytes()
            )),
            "the solo looter is told how much coin they received"
        );
    }

    /// A second rogue cannot read pockets the first rogue opened.
    ///
    /// Mutation-checked: dropping `rolled.owner = Some(caster)` from `MapState::pickpocket` fails
    /// this test and only this test.
    ///
    /// upstream: the `LOOT_PICKPOCKETING` arm of `Loot::Loot(Player*, Creature*, LootType)`.
    #[tokio::test]
    async fn a_second_rogue_cannot_read_pockets_the_first_one_opened() {
        // Arrange
        let mut map = map_with([(LootTable::Pickpocketing, LOOT_ID)]);
        let rogue = map.spawn_player(|_| {});
        let thief = map.spawn_player(|_| {});
        let mark = map.spawn_creature(|creature: &mut Creature| {
            creature.pickpocket_loot_id = LOOT_ID;
        });

        // Act: the first rogue picks the pocket, then a second casts at the same mark.
        map.map().pickpocket(rogue, mark);
        assert!(
            saw_window(&mut map, rogue),
            "arrange: the first rogue got in"
        );
        map.map().pickpocket(thief, mark);

        // Assert
        assert!(
            !saw_window(&mut map, thief),
            "the pocket belongs to whoever picked it"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&thief));
    }

    /// A hide is still rolled for a beast whose *corpse* loot came up empty — the leftover empty
    /// corpse window must not be handed over in the hide's place.
    ///
    /// Upstream throws a non-skinning window away before rolling the hide:
    /// `if (loot && loot->GetLootType() != LOOT_SKINNING) { delete loot; loot = nullptr; }`. The
    /// port has no stored loot type and told the two apart by the window's mere existence, which
    /// was only safe while a drop-less corpse kept none. Now that every tapped corpse keeps its
    /// (possibly empty) object — so `CMSG_LOOT` can be answered at all — the owner set is what
    /// separates them: a skinning roll records its [`loot::Loot::owner`], corpse drops record none.
    ///
    /// Mutation-checked: reverting `skin_creature`'s gate to `!loot.contains_key(&target)` fails
    /// this test alone.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSkinning` (:4981-4990)
    #[tokio::test]
    async fn a_beast_whose_corpse_rolled_nothing_is_still_skinned_for_its_hide() {
        // Arrange: a beast with a hide but no corpse drops, freshly killed by a player — the roll
        // comes up empty, so the corpse keeps an EMPTY loot object and goes straight to `LOOTED`.
        let mut map = map_with([(LootTable::Skinning, LOOT_ID)]);
        let killer = map.spawn_player(|_| {});
        let body = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.skinning_loot_id = LOOT_ID;
        });
        super::roll_corpse_loot(map.map(), body, killer, &[]);
        assert_eq!(
            map.map().sim.loot_state.loot_status(body),
            CreatureLootStatus::Looted,
            "arrange: a drop-less corpse is looted the moment it dies"
        );
        let _ = map.drain_packets(killer);

        // Act
        map.map().skin_creature(killer, body);

        // Assert: the hide was rolled over the leftover empty corpse window, not shown in its place.
        assert!(
            saw_window(&mut map, killer),
            "the skinner must get the hide, not the empty corpse window it left behind"
        );
        let hide = map.map().sim.loot_state.loot.get(&body).map(|window| {
            window
                .items
                .iter()
                .map(|slot| slot.item)
                .collect::<Vec<_>>()
        });
        assert_eq!(hide, Some(vec![DROP]), "and the window holds the hide");
    }

    /// A second skinner cannot take a hide the first skinner opened. (Once the first RELEASES it
    /// part-taken, upstream re-scopes the owner set to their group — see `release_loot`'s
    /// `LOOT_SKINNING` arm; this is the window before that.)
    ///
    /// Mutation-checked: dropping `rolled.owner = Some(caster)` from `MapState::skin_creature`
    /// fails this test and only this test.
    ///
    /// upstream: the `LOOT_SKINNING` arm of `Loot::Loot(Player*, Creature*, LootType)`.
    #[tokio::test]
    async fn a_second_skinner_cannot_take_a_hide_the_first_one_opened() {
        // Arrange: a picked-clean corpse with a hide on offer.
        let mut map = map_with([(LootTable::Skinning, LOOT_ID)]);
        let skinner = map.spawn_player(|_| {});
        let poacher = map.spawn_player(|_| {});
        let body = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.skinning_loot_id = LOOT_ID;
        });
        if let Some(Entity::Creature(creature)) = map.map().sim.map.get_mut(body) {
            creature.unit_flags |= UNIT_FLAG_SKINNABLE;
        }
        set_loot_status(map.map(), body, CreatureLootStatus::Looted, false);

        // Act
        map.map().skin_creature(skinner, body);
        assert!(
            saw_window(&mut map, skinner),
            "arrange: the first skinner got the hide window"
        );
        map.map().skin_creature(poacher, body);

        // Assert
        assert!(
            !saw_window(&mut map, poacher),
            "the hide belongs to whoever cut it"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&poacher));
    }

    /// A container item's contents belong to the player who opened it.
    ///
    /// Mutation-checked: dropping `rolled.owner = Some(player_guid)` from [`open_item_loot`] fails
    /// this test and only this test.
    ///
    /// upstream: `Loot::Loot(Player*, Item*, LootType)`.
    #[tokio::test]
    async fn an_opened_containers_contents_belong_to_the_player_who_opened_it() {
        // Arrange
        let mut map = map_with([(LootTable::Item, LOOT_ID)]);
        let owner = map.spawn_player(|_| {});
        let stranger = map.spawn_player(|_| {});
        let bag = ObjectGuid::from_high_counter(shared::HighGuid::Item, 900_001);

        // Act
        open_item_loot(map.map(), owner, bag, LOOT_ID);
        assert!(saw_window(&mut map, owner), "arrange: the opener got in");
        open_item_loot(map.map(), stranger, bag, LOOT_ID);

        // Assert
        assert!(
            !saw_window(&mut map, stranger),
            "someone else's clam is not your clam"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&stranger));
    }

    /// An opened container's window survives a cross-map teleport.
    ///
    /// Upstream never loses it: the window hangs off the `Item` in the player's bags
    /// (`Item::m_loot`) and `Player::TeleportTo` moves that same live object, so a portal, boat or
    /// hearthstone leaves it untouched. This port keys windows on the *map*, so before
    /// [`carry_item_loot_windows`] the departure simply dropped it: the `item_loot` rows survived,
    /// but nothing read them again until the next login — a rogue who picked a lockbox and stepped
    /// through a portal found it sealed until they relogged.
    ///
    /// Drives the real pair (`leave` as a transfer, then the destination map's `enter`), not the
    /// carrier field directly, so it also pins that the departed map stops holding the window.
    ///
    /// upstream: classic/src/game/Entities/Item.h `Item::m_loot`, carried by `Player::TeleportTo`.
    #[tokio::test]
    async fn an_open_container_window_crosses_a_map_change_with_its_owner() {
        // Arrange: a clam opened on map 0 and walked away from, still holding its contents.
        let mut source = map_with([(LootTable::Item, LOOT_ID)]);
        let owner = source.spawn_player(|_| {});
        let clam = ObjectGuid::from_high_counter(shared::HighGuid::Item, 900_101);
        open_item_loot(source.map(), owner, clam, LOOT_ID);
        assert!(saw_window(&mut source, owner), "arrange: the window opened");
        let opened = source
            .map()
            .sim
            .loot_state
            .loot
            .get(&clam)
            .map(|window| window.items.len())
            .expect("arrange: the map holds the window");

        // Act: the far-teleport pair — leave map 0 as a transfer, arrive on map 1.
        let player = source
            .map()
            .leave(owner, false)
            .await
            .expect("the teleporting player must be handed back");
        assert!(
            !source.map().sim.loot_state.loot.contains_key(&clam),
            "the departed map must not keep holding the window"
        );
        assert!(
            !source
                .map()
                .sim
                .loot_state
                .persistent_item_loot
                .contains(&clam),
            "nor its persistence bookkeeping"
        );
        assert_eq!(
            player
                .restored_item_loot
                .iter()
                .map(|saved| saved.item_guid)
                .collect::<Vec<_>>(),
            vec![clam],
            "the window rides along on the player"
        );

        let mut destination = map_with([(LootTable::Item, LOOT_ID)]).with_map_id(1, 0);
        let (session, _rx) = crate::session_channel::session_channel(0, "client");
        destination
            .map()
            .enter(player, session, crate::world::EnterState::default());

        // Assert: the same window, with the same contents, on the far side.
        let arrived = destination
            .map()
            .sim
            .loot_state
            .loot
            .get(&clam)
            .expect("the window must be live on the destination map");
        assert_eq!(
            arrived.items.len(),
            opened,
            "with the contents it was rolled with — nothing is re-rolled"
        );
        assert_eq!(
            arrived.items.first().map(|slot| slot.item),
            Some(DROP),
            "and they are the drops that were in it"
        );
        assert_eq!(
            arrived.owner,
            Some(owner),
            "still owned by the player who opened it"
        );
        assert!(
            destination
                .map()
                .sim
                .loot_state
                .persistent_item_loot
                .contains(&clam),
            "and still a persistent container window, not a session-scoped one"
        );
    }

    /// A fishing catch belongs to the fisher whose bobber it landed in.
    ///
    /// Mutation-checked: dropping `rolled.owner = Some(player_guid)` from
    /// `MapState::use_fishing_node` fails this test and only this test.
    ///
    /// upstream: the `LOOT_FISHING` arm of `Loot::Loot(Player*, GameObject*, LootType)`.
    #[tokio::test]
    async fn a_catch_belongs_to_the_fisher_whose_bobber_it_landed_in() {
        /// A fishing skill that clears every zone requirement, so the catch roll is deterministic
        /// (`skill - required + 5 >= d100` always holds).
        const MASTER_ANGLER: u16 = 300;

        // Arrange: the fishing table is keyed by area id, and a harness player stands in area 0.
        let mut map = map_with([(LootTable::Fishing, 0)]);
        let fisher = map.spawn_player(|player: &mut Player| {
            player.skills.push(crate::entities::SkillRank {
                skill: 356,
                value: MASTER_ANGLER,
                max: MASTER_ANGLER,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        let stranger = map.spawn_player(|_| {});
        let bobber = map.spawn_gameobject(|_| {});
        // A bobber in the water whose splash has already played and whose window is still open —
        // the state `MapState::update_fishing` leaves behind the moment the fish bites.
        map.map().sim.fishing.bobbers.insert(
            fisher,
            crate::world::fishing_state::Bobber {
                guid: bobber,
                splash_at: tokio::time::Instant::now(),
                window_end: tokio::time::Instant::now() + std::time::Duration::from_secs(30),
                splashed: true,
            },
        );

        // Act
        map.map().use_fishing_node(fisher, bobber);
        assert!(saw_window(&mut map, fisher), "arrange: the fisher got in");
        // A stranger cannot send `CMSG_LOOT` at a game object — `loot_target` refuses that guid
        // class outright — so the window is asked for the only way the port can be asked for it.
        show_content_to(map.map(), stranger, bobber, loot::client_loot::FISHING);

        // Assert
        assert!(
            !saw_window(&mut map, stranger),
            "a catch belongs to the rod that hooked it"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&stranger));
    }

    /// Disenchanted shards belong to the enchanter who broke the item down.
    ///
    /// Mutation-checked: dropping `rolled.owner = Some(caster)` from `MapState::disenchant_item`
    /// fails this test and only this test.
    ///
    /// upstream: the `LOOT_DISENCHANTING` arm of `Loot::Loot(Player*, Item*, LootType)`.
    #[tokio::test]
    async fn disenchanted_shards_belong_to_the_enchanter() {
        /// Any spell id: only `update_craft_skill` reads it, and an unknown id is a no-op there.
        const DISENCHANT_SPELL: u32 = 13262;
        /// The `item_template` entry being broken down.
        const GREEN_ITEM: u32 = 4306;

        // Arrange: an enchanter holding an item whose `DisenchantID` names the seeded table.
        let mut store = LootStore::with_certain_drops([(LootTable::Disenchant, LOOT_ID, DROP)]);
        let mut template = ItemTemplate::test_zeroed();
        template.disenchant_id = LOOT_ID;
        store.push_item(GREEN_ITEM, blank_item_info(), template);
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let mut green = OwnedItem::test_dummy(900_004);
        green.entry = GREEN_ITEM;
        let item_guid = green.guid;
        let enchanter = map.spawn_player(move |player: &mut Player| player.items.push(green));
        let stranger = map.spawn_player(|_| {});

        // Act
        map.map()
            .disenchant_item(enchanter, DISENCHANT_SPELL, Some(item_guid));
        assert!(
            saw_window(&mut map, enchanter),
            "arrange: the enchanter got the shard window"
        );
        show_content_to(
            map.map(),
            stranger,
            item_guid,
            loot::client_loot::PICKPOCKETING,
        );

        // Assert
        assert!(
            !saw_window(&mut map, stranger),
            "the shards belong to whoever broke the item"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&stranger));
    }

    /// A hide the skinner abandons half-taken goes back on offer **to their group** — not to
    /// everyone, and not only to them.
    ///
    /// `Loot::Release`'s `LOOT_SKINNING` else-arm is the one place in classic that rewrites a live
    /// owner set: `m_ownerSet.clear()`, then every member of the skinner's group (or the skinner
    /// alone when ungrouped), then `m_lootMethod = FREE_FOR_ALL`. The port modelled "back on offer"
    /// as the *absence* of a loot context, which let `can_loot` fall through to the corpse's
    /// tapper — a completely different player from the one upstream hands it to.
    ///
    /// Mutation-checked: dropping the re-scope (leaving the skinner as sole owner, or leaving no
    /// context at all) fails this test and only this test.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Release` (:1408-1421).
    #[tokio::test]
    async fn an_abandoned_hide_goes_back_on_offer_to_the_skinners_group() {
        // Arrange: a picked-clean corpse, a skinner grouped with a mate, and an outsider.
        let mut map = map_with([(LootTable::Skinning, LOOT_ID)]);
        let skinner = map.spawn_player(|player: &mut Player| player.stand_state = 0);
        let mate = map.spawn_player(|player: &mut Player| player.stand_state = 0);
        let stranger = map.spawn_player(|player: &mut Player| player.stand_state = 0);
        let body = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.skinning_loot_id = LOOT_ID;
        });
        if let Some(Entity::Creature(creature)) = map.map().sim.map.get_mut(body) {
            creature.unit_flags |= UNIT_FLAG_SKINNABLE;
        }
        set_loot_status(map.map(), body, CreatureLootStatus::Looted, false);
        // `group_rosters` holds the OTHER members, which is what `release_loot` reads.
        map.map().sim.group_rosters.insert(skinner, vec![mate]);
        map.map().sim.group_rosters.insert(mate, vec![skinner]);
        map.map().skin_creature(skinner, body);
        assert!(
            saw_window(&mut map, skinner),
            "arrange: the skinner opened the hide"
        );

        // Act: they walk away with the hide still in the window.
        super::release_loot(map.map(), skinner, body);
        assert_eq!(
            map.map().sim.loot_state.loot_status(body),
            CreatureLootStatus::SkinAvailable,
            "arrange: the hide is back on offer"
        );

        // Assert: the groupmate may take it…
        map.drain_packets(mate);
        super::loot_corpse(map.map(), mate, body);
        assert!(
            saw_window(&mut map, mate),
            "a groupmate inherits the abandoned hide"
        );

        // …and an outsider may not.
        map.drain_packets(stranger);
        super::loot_corpse(map.map(), stranger, body);
        assert!(
            !saw_window(&mut map, stranger),
            "the re-scope is to the skinner's GROUP, not to everyone"
        );
        assert!(!map.map().sim.loot_state.looting.contains_key(&stranger));
    }

    /// A chest whose roll comes up EMPTY still opens a window, rather than leaving the client with
    /// no reply at all.
    ///
    /// Upstream is explicit: `Loot::ShowContentTo` carries the comment "for item loot that might be
    /// empty we should not display error but instead send empty loot window", and it always builds
    /// `SMSG_LOOT_RESPONSE` with `GetLootContentFor` filling it "(may be empty)". Every one of its
    /// early exits still answers — the credential failure sends a release, an in-use chest sends
    /// `LOOT_ERROR_LOCKED`.
    ///
    /// The port returned silently on an empty roll. By then the Opening cast had already played
    /// client-side, so the client sat in the loot pose waiting on a packet that never came: in-game
    /// report 98, "a rogue unlocking a chest gets stuck in the loot animation, almost 100% repro,
    /// and .tele then moving clears it". A teleport clearing it is the tell — the lock was
    /// client-side animation state, not a server unit state.
    ///
    /// Mutation-checked under nextest: restoring the `if rolled.items.is_empty() { return; }` bail
    /// fails this test alone.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1459-1499)
    #[tokio::test]
    async fn an_empty_chest_still_sends_a_loot_window_so_the_client_can_close_it() {
        // Arrange: a store with NO gameobject drops at all, so the roll yields nothing.
        let mut map = map_with([]);
        let opener = map.spawn_player(|_| {});
        let chest = map.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.state = crate::entities::GO_STATE_READY;
        });

        // Act
        super::open_chest_loot(map.map(), opener, chest, LOOT_ID);

        // Assert: the client is answered, so it can close the window and leave the pose.
        assert!(
            saw_window(&mut map, opener),
            "an empty chest must still answer with a loot window"
        );
    }

    /// A CHEST is the one loot class the credential check must NOT be wired to — but it is not
    /// therefore free-for-all: it is held by ONE looter at a time.
    ///
    /// `Loot::ShowContentTo` runs `CanLoot` only under `if (!m_isChest)`, and `m_isChest` is set
    /// for exactly `GAMEOBJECT_TYPE_CHEST` — the only game-object type that reaches
    /// [`open_chest_loot`]. A chest instead grants loot right on the way IN
    /// (`if (m_ownerSet.find(plr) == m_ownerSet.end()) SetGroupLootRight(plr)`), which is why a
    /// second player can walk up to a herb node or a treasure chest someone else opened and get
    /// their own window *once it is free*. Wiring the credential gate here would make every chest
    /// with items unopenable, since a chest records no single owner.
    ///
    /// What the chest arm carries instead is the `IsInUse()` interlock, which is the FIRST thing
    /// its else-branch does. This test pins both halves: refused while held, admitted after the
    /// holder releases. Asserting only the second half would leave the interlock free to be
    /// deleted, which is exactly how it went missing.
    ///
    /// Mutation-checked: routing [`open_chest_loot`] through [`show_content_to`] fails this test
    /// and only this test. The `IsInUse` halves are pinned by construction rather than by a
    /// mutation run — each has its own assertion with a counter-example beside it.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo`'s `if (!m_isChest)` else
    /// arm (:1476) + `Loot::Loot(Player*, GameObject*, LootType)`'s
    /// `if (type == GAMEOBJECT_TYPE_CHEST) m_isChest = true;` +
    /// `Loot::SetPlayerIsLooting` / `Loot::SetPlayerIsNotLooting` (:1207/:1219).
    #[tokio::test]
    async fn a_chest_is_held_by_one_looter_and_opens_for_the_next_only_once_released() {
        // Arrange
        let mut map = map_with([(LootTable::Gameobject, LOOT_ID)]);
        let first = map.spawn_player(|_| {});
        let second = map.spawn_player(|_| {});
        let chest = map.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.state = crate::entities::GO_STATE_READY;
        });

        // Act: the first player opens it, the second walks up while it is still held.
        super::open_chest_loot(map.map(), first, chest, LOOT_ID);
        super::open_chest_loot(map.map(), second, chest, LOOT_ID);

        // Assert: the holder is in, the newcomer is refused with "someone is already looting".
        assert!(saw_window(&mut map, first), "the first opener gets in");
        let refusal = map.drain_packets(second);
        let loot_bodies: Vec<&Vec<u8>> = refusal
            .iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_LOOT_RESPONSE =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect();
        assert!(
            loot_bodies.iter().all(|body| body.len() <= 10),
            "the second player gets no window while the chest is held"
        );
        // `Player::SendLootError`'s body: `u64 guid`, `u8 0`, `u8 error`.
        let mut locked = chest.raw().to_le_bytes().to_vec();
        locked.extend_from_slice(&[0, LOOT_ERROR_LOCKED]);
        assert!(
            loot_bodies.contains(&&locked),
            "…they get LOOT_ERROR_LOCKED instead: {loot_bodies:?}"
        );
        assert!(
            !map.map().sim.loot_state.looting.contains_key(&second),
            "and no window record is left behind for them"
        );
        // The held chest stands open for everyone watching. upstream: `SetInUse(true)` →
        // `SetGoState(GO_STATE_ACTIVE)`.
        assert_eq!(
            go_state(&mut map, chest),
            crate::entities::GO_STATE_ACTIVE,
            "a held chest has its lid up"
        );

        // Act: the holder walks away.
        super::release_loot(map.map(), first, chest);

        // Assert: the chest is free again, closed, and the next player gets their own window.
        assert!(
            !map.map().gameobject_in_use(chest),
            "releasing the window releases the chest"
        );
        assert_eq!(
            go_state(&mut map, chest),
            crate::entities::GO_STATE_READY,
            "…and drops its lid"
        );
        super::open_chest_loot(map.map(), second, chest, LOOT_ID);
        assert!(
            saw_window(&mut map, second),
            "the next player along gets in — a chest is not credentialed"
        );
        assert_eq!(
            map.map().sim.loot_state.looting.get(&second).copied(),
            Some(chest)
        );
    }

    /// A chest whose template carries `chest.chestRestockTime` refills in place: emptying it does
    /// **not** take it out of the world, it just closes for the restock window and reopens with
    /// fresh loot. `chest.consumable` overrides that, and a chest with no restock time despawns as
    /// before — both contrasts are asserted, so the branch cannot be satisfied by never despawning.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Update` — the
    /// `GO_JUST_DEACTIVATED` chest arm's `SetLootState(GO_NOT_READY)` + `return`, and the
    /// `GO_NOT_READY` arm's `m_reStockTimer` countdown back to `GO_READY`.
    #[tokio::test]
    async fn an_emptied_chest_with_a_restock_time_refills_in_place_instead_of_despawning() {
        /// `gameobject_template.data2` — `chest.chestRestockTime`, in seconds.
        const RESTOCK_TIME: usize = 2;
        /// `gameobject_template.data3` — `chest.consumable`.
        const CONSUMABLE: usize = 3;

        // Arrange: three chests off the same loot id — restocking, consumable-and-restocking, plain.
        let mut map = map_with([(LootTable::Gameobject, LOOT_ID)]);
        let player = map.spawn_player(|_| {});
        let restocking = map.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.data[RESTOCK_TIME] = 30;
        });
        let consumable = map.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.data[RESTOCK_TIME] = 30;
            object.data[CONSUMABLE] = 1;
        });
        let plain = map.spawn_gameobject(|object| object.go_type = crate::entities::go_type::CHEST);

        // Act: open and fully empty each one, then walk away.
        for chest in [restocking, consumable, plain] {
            super::open_chest_loot(map.map(), player, chest, LOOT_ID);
            let slots: Vec<u8> = map
                .map()
                .sim
                .loot_state
                .loot
                .get(&chest)
                .expect("the chest opened with loot")
                .items
                .iter()
                .map(|slot| slot.slot)
                .collect();
            assert!(!slots.is_empty(), "the seeded chest must hold a drop");
            for slot in slots {
                map.map().sim.loot_state.mark_looted(chest, slot);
            }
            super::release_loot(map.map(), player, chest);
        }

        // Assert: only the restocking chest is still standing, and it is on its restock clock.
        assert!(
            map.map().sim.map.get(restocking).is_some(),
            "a restocking chest stays in the world when emptied"
        );
        assert!(
            map.map()
                .sim
                .respawn
                .chest_restocks
                .contains_key(&restocking),
            "…on its restock timer"
        );
        assert!(
            map.map().sim.map.get(consumable).is_none(),
            "chest.consumable overrides the restock time"
        );
        assert!(
            map.map().sim.map.get(plain).is_none(),
            "a chest with no restock time still despawns when emptied"
        );

        // …and it refuses to open again until the timer runs out.
        map.drain_packets(player);
        super::open_chest_loot(map.map(), player, restocking, LOOT_ID);
        assert!(
            !saw_window(&mut map, player),
            "a restocking chest is GO_NOT_READY — it cannot be opened mid-window"
        );
        assert!(
            !map.map().sim.loot_state.loot.contains_key(&restocking),
            "and nothing is rolled into it while it waits"
        );
    }

    /// Emptying a chest drops it to `GO_JUST_DEACTIVATED` while it still stands, so the chest's own
    /// gameobject AI hears it — with the looter as the user (Marshal Haggard's Chest rousing the
    /// Forlorn Spirit at whoever emptied it) — before the chest despawns. upstream:
    /// classic/src/game/Loot/LootMgr.cpp `Loot::Release` → `go->SetLootState(GO_JUST_DEACTIVATED)`
    /// → `GameObjectAI::OnLootStateChange`; the user is passed per `UPSTREAM_BUGS.md` (Loot release
    /// drops the looter from `OnLootStateChange`).
    #[tokio::test]
    async fn an_emptied_chest_tells_its_own_ai_it_was_deactivated_by_the_looter() {
        use parking_lot::Mutex;

        use crate::scripts::{GameObjectScript, ScriptRegistry, go_loot_state};
        use crate::world::GoSpawnCtx;

        /// Records every loot-state change the chest's AI hears.
        struct Recorder(Arc<Mutex<Vec<(u8, ObjectGuid)>>>);
        impl GameObjectScript for Recorder {
            fn on_loot_state_change(&self, _ctx: &mut GoSpawnCtx<'_>, state: u8, user: ObjectGuid) {
                self.0.lock().push((state, user));
            }
        }
        /// The chest's template entry.
        const CHEST_ENTRY: u32 = 1562;

        // Arrange: a plain chest bound to the recorder.
        let heard = Arc::new(Mutex::new(Vec::new()));
        let mut map = map_with([(LootTable::Gameobject, LOOT_ID)]);
        let mut registry = ScriptRegistry::default();
        registry.bind_gameobject(CHEST_ENTRY, Box::new(Recorder(Arc::clone(&heard))));
        map.map().sim.script_services.registry = Arc::new(registry);
        let player = map.spawn_player(|_| {});
        let chest = map.spawn_gameobject(|object| {
            object.go_type = crate::entities::go_type::CHEST;
            object.entry = CHEST_ENTRY;
        });

        // Act: open it, empty it, walk away.
        super::open_chest_loot(map.map(), player, chest, LOOT_ID);
        let slots: Vec<u8> = map
            .map()
            .sim
            .loot_state
            .loot
            .get(&chest)
            .expect("the chest opened with loot")
            .items
            .iter()
            .map(|slot| slot.slot)
            .collect();
        for slot in slots {
            map.map().sim.loot_state.mark_looted(chest, slot);
        }
        super::release_loot(map.map(), player, chest);

        // Assert: the AI heard JUST_DEACTIVATED from the looter, and the chest then despawned.
        let heard = heard.lock().clone();
        assert!(
            heard.contains(&(go_loot_state::JUST_DEACTIVATED, player)),
            "the chest AI hears its deactivation by the looter, heard {heard:?}"
        );
        assert!(
            map.map().sim.map.get(chest).is_none(),
            "and the chest despawns"
        );
    }

    /// `ITEM_DYNFLAG_UNLOCKED`. upstream: classic/src/game/Entities/Item.h.
    const ITEM_DYNFLAG_UNLOCKED: u32 = 0x0000_0004;
    /// Ornate Bronze Lockbox.
    const LOCKBOX: u32 = 4632;
    /// The lockbox's `Lock.dbc` row: Lockpicking (`LOCKTYPE_PICKLOCK` = 1) 1.
    const LOCKBOX_LOCK: u32 = 5;
    /// `SKILL_LOCKPICKING`.
    const LOCKPICKING: u16 = 633;

    /// A rogue (Lockpicking `skill`) carrying a locked lockbox in the first backpack slot, on a
    /// map whose item loot yields `DROP` from it; returns `(map, rogue, lockbox)`.
    fn lockbox_fixture(skill: u16, required: i32) -> (TestMap, ObjectGuid, ObjectGuid) {
        let mut map = map_with([(LootTable::Item, LOCKBOX)]).with_dbc(|dbc| {
            dbc.push_lock(LOCKBOX_LOCK, 1, required);
            dbc.push_skill_line_ability(1804, LOCKPICKING);
        });
        let mut lockbox = OwnedItem::test_dummy(900_010);
        lockbox.entry = LOCKBOX;
        lockbox.lock_id = LOCKBOX_LOCK;
        lockbox.bag = crate::inventory::BUILTIN_BAG;
        lockbox.slot = crate::inventory::BACKPACK_START;
        let box_guid = lockbox.guid;
        let rogue = map.spawn_player(move |player: &mut Player| {
            player.items.push(lockbox);
            player.skills.push(crate::entities::SkillRank {
                skill: LOCKPICKING,
                value: skill,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        (map, rogue, box_guid)
    }

    /// Pick Lock: `SPELL_EFFECT_OPEN_LOCK` at `LOCKTYPE_PICKLOCK`, with `Spell.dbc`'s effect value
    /// (`4 + 1`, five per level from 1) — the number `CanOpenLock` measures a lock against.
    fn pick_lock() -> crate::spells::SpellTemplate {
        let mut spell = crate::spells::SpellTemplate::test_zeroed();
        spell.id = 1804;
        spell.effect = [33, 0, 0];
        spell.misc_value = [1, 0, 0];
        spell.base_points = [4, 0, 0];
        spell.base_dice = [1, 0, 0];
        spell.die_sides = [1, 0, 0];
        spell.real_points_per_level = [5.0, 0.0, 0.0];
        spell.base_level = 1;
        spell.spell_level = 1;
        spell
    }

    /// `who`'s item `item`'s dynamic flags (`0` when it is not in `who`'s bags).
    fn dyn_flags(map: &mut TestMap, who: ObjectGuid, item: ObjectGuid) -> u32 {
        match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .find(|owned| owned.guid == item)
                .map_or(0, |owned| owned.dyn_flags),
            _ => 0,
        }
    }

    /// `CMSG_OPEN_ITEM` refuses a locked item only while its lock still needs picking: once Pick
    /// Lock has set `ITEM_DYNFLAG_UNLOCKED`, the same lockbox opens.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `HandleOpenItemOpcode` (:196-215 —
    /// `if (lockId && !pItem->HasFlag(ITEM_FIELD_FLAGS, ITEM_DYNFLAG_UNLOCKED))`, refusing an
    /// unknown lock or one with `Skill[0]`/`Skill[1]`)
    #[tokio::test]
    async fn an_unlocked_lockbox_opens_through_open_item() {
        let (mut map, rogue, lockbox) = lockbox_fixture(50, 1);
        let _ = map.drain_packets(rogue);

        map.map().open_item(
            rogue,
            crate::inventory::BUILTIN_BAG,
            crate::inventory::BACKPACK_START,
        );
        assert!(
            !saw_window(&mut map, rogue),
            "precondition: a still-locked lockbox is refused"
        );

        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(rogue)
            && let Some(item) = player.items.iter_mut().find(|item| item.guid == lockbox)
        {
            item.dyn_flags |= ITEM_DYNFLAG_UNLOCKED;
        }
        map.map().open_item(
            rogue,
            crate::inventory::BUILTIN_BAG,
            crate::inventory::BACKPACK_START,
        );
        assert!(saw_window(&mut map, rogue), "the unlocked lockbox opens");
    }

    /// The rogue's Lockpicking value.
    fn lockpicking(map: &mut TestMap, who: ObjectGuid) -> u16 {
        match map.map().sim.map.get(who) {
            Some(Entity::Player(player)) => player
                .skills
                .iter()
                .find(|rank| rank.skill == LOCKPICKING)
                .map_or(0, |rank| rank.value),
            _ => 0,
        }
    }

    /// An open-lock cast pays its skill-up only when no item cast it: picking an orange lock by
    /// hand trains Lockpicking, the same lock opened by a spell cast from an item does not.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::CheckCast`'s open-lock arm (`if
    /// (m_CastItem) m_effectSkillInfo[effIdx].skillId = SKILL_NONE;`) →
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectOpenLock` ("not allow use skill grow
    /// at item base open").
    #[tokio::test]
    async fn an_item_cast_open_lock_pays_no_skill_up() {
        let (mut by_hand, rogue, lockbox) = lockbox_fixture(1, 1);
        by_hand
            .map()
            .apply_world_effects(rogue, &pick_lock(), rogue, 0, Some(lockbox), 0b001);
        assert_eq!(
            lockpicking(&mut by_hand, rogue),
            2,
            "an orange pick by hand skills up"
        );

        let (mut from_item, rogue, lockbox) = lockbox_fixture(1, 1);
        from_item.map().sim.cast.cast_item = Some(ObjectGuid::from_raw(0x4000_0000_0000_0777));
        from_item
            .map()
            .apply_world_effects(rogue, &pick_lock(), rogue, 0, Some(lockbox), 0b001);
        assert_ne!(
            dyn_flags(&mut from_item, rogue, lockbox) & ITEM_DYNFLAG_UNLOCKED,
            0,
            "the item cast still opens the lock"
        );
        assert_eq!(lockpicking(&mut from_item, rogue), 1, "but trains nothing");
    }

    /// Pick Lock cast at a lockbox unlocks the ITEM and opens its loot for the owner; an
    /// under-skilled rogue unlocks nothing.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectOpenLock` (:2218-2220,
    /// :2252-2261 `itemTarget->SetFlag(ITEM_FIELD_FLAGS, ITEM_DYNFLAG_UNLOCKED)` + `SendLoot`) and
    /// classic/src/game/Spells/Spell.cpp `Spell::CanOpenLock` (`skillValue < reqSkillValue` →
    /// `SPELL_FAILED_LOW_CASTLEVEL`)
    #[tokio::test]
    async fn pick_lock_on_a_lockbox_unlocks_and_opens_it() {
        let (mut map, rogue, lockbox) = lockbox_fixture(50, 1);
        let _ = map.drain_packets(rogue);

        map.map()
            .apply_world_effects(rogue, &pick_lock(), rogue, 0, Some(lockbox), 0b001);

        assert_ne!(
            dyn_flags(&mut map, rogue, lockbox) & ITEM_DYNFLAG_UNLOCKED,
            0,
            "Pick Lock marks the lockbox ITEM_DYNFLAG_UNLOCKED"
        );
        assert!(
            saw_window(&mut map, rogue),
            "the opened lockbox shows its loot"
        );

        // The skill gate is the cast's, which every Pick Lock passes before its effect.
        let (mut novice_map, novice, hard_box) = lockbox_fixture(1, 175);
        assert_eq!(
            crate::world::cast_state::open_lock_refusal(
                novice_map.map(),
                novice,
                &pick_lock(),
                novice,
                Some(hard_box),
                None,
                true,
            ),
            Some(crate::spells::CastFailure::LOW_CASTLEVEL),
            "a Lockpicking-1 rogue cannot pick a 175 lock"
        );
    }

    /// The whole client path: a `CMSG_CAST_SPELL` for Pick Lock naming the lockbox as its
    /// `TARGET_FLAG_ITEM` (the spell's implicit target is `TARGET_GAMEOBJECT_ITEM`) runs through
    /// `begin_cast`'s checks into the effect's item arm, which unlocks the box and opens its loot.
    ///
    /// upstream: classic/src/game/Spells/SpellHandler.cpp `HandleCastSpellOpcode` →
    /// classic/src/game/Spells/Spell.cpp `Spell::prepare` / `Spell::cast` →
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectOpenLock` (the item arm)
    #[tokio::test]
    async fn a_client_pick_lock_cast_on_a_lockbox_reaches_the_item_arm() {
        /// `TARGET_GAMEOBJECT_ITEM`. upstream: SharedDefines.h `Targets`.
        const TARGET_GAMEOBJECT_ITEM: u32 = 26;
        let mut spell = pick_lock();
        spell.implicit_target_a = [TARGET_GAMEOBJECT_ITEM, 0, 0];
        let (map, rogue, lockbox) = lockbox_fixture(50, 1);
        let mut map = map.with_spells([spell]);
        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(rogue) {
            player.spells.push(1804);
        }
        let _ = map.drain_packets(rogue);

        crate::world::cast_state::client_cast(
            map.map(),
            rogue,
            1804,
            &crate::world::ClientCastTargets {
                target: None,
                item_target: Some(lockbox),
                trade_item: false,
                ..crate::world::ClientCastTargets::default()
            },
        );

        assert_ne!(
            dyn_flags(&mut map, rogue, lockbox) & ITEM_DYNFLAG_UNLOCKED,
            0,
            "the client's Pick Lock unlocks the lockbox"
        );
        assert!(saw_window(&mut map, rogue), "and opens its loot");
    }

    /// Pick Lock aimed at the lockbox in the trade partner's will-not-be-traded slot unlocks the
    /// PARTNER's item, and — the item not being the caster's — opens no loot window for the rogue.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectOpenLock` (:2256 "only
    /// send loot if owner is player, else client sends release anyway") and
    /// classic/src/game/Spells/Spell.cpp `Spell::CheckCast` (`itemTrader != m_caster` →
    /// `SPELL_FAILED_ITEM_GONE`)
    #[tokio::test]
    async fn pick_lock_on_the_partners_will_not_be_traded_lockbox_unlocks_it() {
        let (mut map, customer, lockbox) = lockbox_fixture(0, 1);
        let rogue = map.spawn_player(|player: &mut Player| {
            player.skills.push(crate::entities::SkillRank {
                skill: LOCKPICKING,
                value: 50,
                max: 300,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        let mut offer = crate::trade::TradeData::new(rogue);
        if let Some(slot) = offer
            .items
            .get_mut(usize::from(crate::trade::TRADE_SLOT_NONTRADED))
        {
            *slot = Some(lockbox);
        }
        map.map().sim.interactions.trades.insert(customer, offer);
        map.map()
            .sim
            .interactions
            .trades
            .insert(rogue, crate::trade::TradeData::new(customer));
        let _ = map.drain_packets(rogue);

        map.map()
            .apply_world_effects(rogue, &pick_lock(), rogue, 0, Some(lockbox), 0b001);

        assert_ne!(
            dyn_flags(&mut map, customer, lockbox) & ITEM_DYNFLAG_UNLOCKED,
            0,
            "the customer's lockbox is unlocked"
        );
        assert!(
            !saw_window(&mut map, rogue),
            "the rogue does not loot the customer's box"
        );
    }
}

/// A creature summoned by another **creature** is tapped by, and lootable to, the player who kills
/// it — the loot path a quest whose objective drops off a summon depends on.
///
/// `Creature::JustDied`'s reward block is reached through a different arm for a temporary summon
/// than for a db spawn (the summon arms its own despawn deadline and returns early), so the
/// entitlement that ordinary corpses get from `Unit::DealDamage`'s `SetLootRecipient` had no
/// coverage at all on that arm: nothing distinguished "the summon branch awards loot" from "the
/// summon branch forgets to".
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealDamage`'s
/// `if (!creatureVictim->IsPet() && !creatureVictim->HasLootRecipient())
/// creatureVictim->SetLootRecipient(dealer);` (:987-991) reaching
/// classic/src/game/Loot/LootMgr.cpp `Loot::CanLoot`
#[cfg(test)]
mod summoned_corpse_loot_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::time::Instant;

    use super::{LootState, ObjectGuid, can_loot};
    use crate::entities::{Creature, Entity, Player, QuestSlot};
    use crate::loot::{LootStore, LootTable};
    use crate::quests::{self, QuestStore, QuestTemplate};
    use crate::world::DamageKind;
    use crate::world::harness::TestMap;
    use crate::world::summon_state::{TempSpawnType, TempSummon};

    /// Polly Jr. — the creature "Summon Polly Jr." (9998) conjures for quest 2381, and the report
    /// this covers. Its loot id is its own entry.
    const SUMMON_ENTRY: u32 = 7168;
    /// The level-50 Polly that summons it: a *creature*, not a player, which is the whole point.
    const SUMMONER_ENTRY: u32 = 7167;
    /// Any plain unconditional drop; the quest gate is pinned separately.
    const DROP: u32 = 2589;
    /// `Summon Polly Jr.`'s duration index resolves to five minutes.
    const SUMMON_LIFETIME: Duration = Duration::from_mins(5);

    /// Mutation-checked: dropping the `grant_kill_rewards` call from `kill_creature_inner`'s
    /// temp-summon arm, and gating `record_tap_damage` on the victim not being a temp summon, each
    /// fail this test alone.
    #[tokio::test]
    async fn a_creature_summoned_by_a_creature_is_lootable_by_the_player_who_kills_it() {
        // Arrange: a live wild summon of a creature-summoner, with drops of its own.
        let store = LootStore::with_certain_drops([(LootTable::Creature, SUMMON_ENTRY, DROP)]);
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let killer = map.spawn_player(|_| {});
        let summoner = map.spawn_creature(|creature: &mut Creature| {
            creature.entry = SUMMONER_ENTRY;
        });
        let summon = map.spawn_creature(|creature: &mut Creature| {
            creature.entry = SUMMON_ENTRY;
            creature.loot_id = SUMMON_ENTRY;
            creature.health = 10;
            creature.max_health = 10;
        });
        let now = Instant::now();
        map.map().sim.summons.temp.insert(
            summon,
            TempSummon {
                summoner,
                expires_at: Some(now + SUMMON_LIFETIME),
                kind: TempSpawnType::TimedOrDeadDespawn,
                lifetime: SUMMON_LIFETIME,
                arrival_notify: None,
                pulse_spell: None,
                linked_owner_aura: None,
            },
        );

        // Act: the player kills it.
        map.map()
            .apply_damage(summon, 50, killer, DamageKind::Direct, 1, now);

        // Assert
        let tapper = match map.map().sim.map.get(summon) {
            Some(Entity::Creature(body)) => body.tapper,
            _ => None,
        };
        assert_eq!(
            tapper,
            Some(killer),
            "the killer taps a creature-summoned corpse like any other"
        );
        assert!(
            map.map().sim.loot_state.loot.contains_key(&summon),
            "the summon's own loot template is rolled at death"
        );
        assert!(
            can_loot(&map.map().sim, killer, summon),
            "and the tapper holds the credential that opens the window"
        );
    }

    /// Quest 2381 "Plundering the Plunderers" and its one deliver objective.
    const QUEST: u32 = 2381;
    /// "Southsea Treasure" — the `needs_quest` drop, `creature_loot_template` chance `-100`.
    const QUEST_ITEM: u32 = 7968;
    /// `CLIENT_LOOT_CORPSE`. upstream: LootMgr.h `ClientLootType`.
    const CLIENT_LOOT_CORPSE: u8 = 1;

    /// Every `SMSG_LOOT_RESPONSE` body sent to `who` since the last drain.
    /// `len` bytes of a packet body at `at`, or an empty slice when the body is shorter.
    ///
    /// Reading fields through this rather than by index keeps a short packet failing the assertion
    /// it belongs to — naming the field that is missing — instead of panicking the test on a slice.
    fn field(body: &[u8], at: usize, len: usize) -> &[u8] {
        body.get(at..at + len).unwrap_or(&[])
    }

    fn loot_responses(map: &mut TestMap, who: ObjectGuid) -> Vec<Vec<u8>> {
        map.drain_packets(who)
            .into_iter()
            .filter_map(|packet| match packet {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_LOOT_RESPONSE =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect()
    }

    /// Report 81's path end to end: feed Polly the cracker, kill the parrot it turns into, open its
    /// corpse. The objective's only source is a `needs_quest` drop on a **temp summon** whose
    /// summoner is already gone by the time the kill lands, so the credential, the sparkle and the
    /// window all have to survive a corpse that has no spawn row, no live summoner and a drop that
    /// is invisible to everyone not on the quest.
    ///
    /// The `SMSG_LOOT_RESPONSE` body is pinned by BYTES, not by shape: guid, `CLIENT_LOOT_CORPSE`,
    /// zero coin, one shown slot, and that slot's item id.
    ///
    /// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootOpcode` →
    /// classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` / `Loot::GetLootContentFor`
    #[tokio::test]
    async fn the_summoned_parrots_quest_drop_opens_a_window_for_the_player_on_the_quest() {
        // Arrange: the live data — 7168's loot is the one quest row, and the killer holds 2381
        // unfinished with none of the treasure.
        let mut store = LootStore::default();
        store.push_creature_quest_drop(SUMMON_ENTRY, QUEST_ITEM);
        let quest = QuestTemplate {
            entry: QUEST,
            req_item: [QUEST_ITEM, 0, 0, 0],
            req_item_count: [1, 0, 0, 0],
            ..Default::default()
        };
        let mut map = TestMap::new().with_quest_store(QuestStore::from_templates([quest]));
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let killer = map.spawn_player(|player: &mut Player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let summoner = map.spawn_creature(|creature: &mut Creature| {
            creature.entry = SUMMONER_ENTRY;
        });
        let summon = map.spawn_creature(|creature: &mut Creature| {
            creature.entry = SUMMON_ENTRY;
            creature.loot_id = SUMMON_ENTRY;
            creature.health = 10;
            creature.max_health = 10;
        });
        let now = Instant::now();
        map.map().sim.summons.temp.insert(
            summon,
            TempSummon {
                summoner,
                expires_at: Some(now + SUMMON_LIFETIME),
                kind: TempSpawnType::TimedOrDeadDespawn,
                lifetime: SUMMON_LIFETIME,
                arrival_notify: None,
                pulse_spell: None,
                linked_owner_aura: None,
            },
        );
        // `Spell::EffectDummy`'s `case 9976` despawns the level-50 Polly a beat after the summon.
        map.map().despawn_creature(summoner, now);

        // Act: kill it, then right-click the body.
        map.map()
            .apply_damage(summon, 50, killer, DamageKind::Direct, 1, now);
        let sparkle = map.map().observed_dynamic_flags_for(summon, killer);
        let _ = map.drain_packets(killer);
        super::loot_corpse(map.map(), killer, summon);

        // Assert: the corpse is sparkled for the killer and the window lists the treasure.
        assert_eq!(
            sparkle & 0x1,
            0x1,
            "the corpse carries UNIT_DYNFLAG_LOOTABLE for its killer: {sparkle:#x}"
        );
        let responses = loot_responses(&mut map, killer);
        let [body] = responses.as_slice() else {
            panic!("exactly one SMSG_LOOT_RESPONSE, got {}", responses.len());
        };
        assert_eq!(
            field(body, 0, 8),
            summon.raw().to_le_bytes(),
            "the window names the corpse"
        );
        assert_eq!(
            field(body, 8, 1),
            [CLIENT_LOOT_CORPSE],
            "client loot type 1"
        );
        assert_eq!(field(body, 9, 4), 0u32.to_le_bytes(), "no coin on a parrot");
        assert_eq!(field(body, 13, 1), [1], "one visible slot: {body:?}");
        assert_eq!(field(body, 14, 1), [0], "window slot 0");
        assert_eq!(
            field(body, 15, 4),
            QUEST_ITEM.to_le_bytes(),
            "and it is the Southsea Treasure"
        );
    }

    /// The same corpse, killed by an INSTAKILL rather than by damage.
    ///
    /// `Spell::EffectInstaKill` reaches the kill through `Unit::DealDamage`, whose creature-victim
    /// arm sets the loot recipient on an untapped, non-pet victim before anything else — so upstream
    /// cannot produce a corpse that rolled loot nobody may take. This port took the shortcut past
    /// that assignment: the roll still ran, `tapper` stayed unset, and the body then sparkled for
    /// nobody and refused the window in silence. Indistinguishable, from the player's side, from a
    /// corpse that simply had nothing on it.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectInstaKill` →
    /// classic/src/game/Entities/Unit.cpp `Unit::DealDamage`'s `SetLootRecipient(dealer)`
    #[tokio::test]
    async fn an_instakilled_corpse_is_tapped_by_whoever_killed_it() {
        // Arrange: the same parrot and the same quest holder as the sibling test above.
        let mut store = LootStore::default();
        store.push_creature_quest_drop(SUMMON_ENTRY, QUEST_ITEM);
        let quest = QuestTemplate {
            entry: QUEST,
            req_item: [QUEST_ITEM, 0, 0, 0],
            req_item_count: [1, 0, 0, 0],
            ..Default::default()
        };
        let mut map = TestMap::new().with_quest_store(QuestStore::from_templates([quest]));
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let killer = map.spawn_player(|player: &mut Player| {
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        let summon = map.spawn_creature(|creature: &mut Creature| {
            creature.entry = SUMMON_ENTRY;
            creature.loot_id = SUMMON_ENTRY;
            creature.health = 10;
            creature.max_health = 10;
        });

        // Act: executed outright, never damaged.
        map.map().instakill(summon, killer);
        let sparkle = map.map().observed_dynamic_flags_for(summon, killer);
        let _ = map.drain_packets(killer);
        super::loot_corpse(map.map(), killer, summon);

        // Assert: tapped, sparkling, and the window opens on the treasure.
        assert!(
            matches!(map.map().sim.map.get(summon), Some(Entity::Creature(creature))
                if creature.tapper == Some(killer)),
            "an instakill taps the corpse for its killer, as DealDamage does"
        );
        assert_eq!(
            sparkle & 0x1,
            0x1,
            "so the body sparkles for them: {sparkle:#x}"
        );
        let responses = loot_responses(&mut map, killer);
        let [body] = responses.as_slice() else {
            panic!(
                "the instakilled corpse must answer CMSG_LOOT, got {} responses",
                responses.len()
            );
        };
        assert_eq!(
            field(body, 15, 4),
            QUEST_ITEM.to_le_bytes(),
            "and it holds the Southsea Treasure"
        );
    }

    /// A tapped corpse whose roll came up EMPTY still answers `CMSG_LOOT` — with an empty window,
    /// not with silence.
    ///
    /// Upstream never drops the loot object on an empty fill: `Creature::PrepareBodyLootState`'s
    /// only escape is the `NO_LOOT` static flag, so any corpse with a loot recipient gets
    /// `m_loot = new Loot(looter, this, LOOT_CORPSE)` — and that constructor happily leaves it with
    /// no items and no coin, because `FillLoot` returns true whenever the *template* exists and
    /// every roll inside it may miss. `LootMgr::GetLoot` therefore answers, and `ShowContentTo`
    /// sends the window with `GetLootContentFor` filling it "(may be empty)". vmangos arrives at the
    /// same invariant explicitly: every exit of `Player::SendLoot`'s `HIGHGUID_UNIT` arm sends a
    /// release or a response.
    ///
    /// The port dropped the object and then returned from [`loot_corpse`] in silence — the
    /// creature-corpse twin of the empty-chest hang fixed in report 98, where the client sits in the
    /// loot pose waiting for a packet that never comes.
    ///
    /// The two things that must NOT change with it are asserted alongside: the empty corpse gains no
    /// sparkle (`can_loot` masks `UNIT_DYNFLAG_LOOTABLE` off for a window holding nothing), and the
    /// bots' lootable-corpse scan does not start walking to it.
    ///
    /// Mutation-checked under nextest: restoring the `if rolled.gold == 0 && rolled.items.is_empty()
    /// { …; return; }` bail fails this test alone; reverting the bot scan to
    /// `loot.contains_key(&creature.guid)` fails only its assertion here.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::PrepareBodyLootState` (:1067) +
    /// classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1459)
    #[tokio::test]
    async fn a_corpse_that_rolled_nothing_still_answers_the_loot_request() {
        // Arrange: a store with no creature drops at all, so the corpse's roll yields nothing.
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(LootStore::default()));
        let killer = map.spawn_player(|_| {});
        let victim = map.spawn_creature(|creature: &mut Creature| {
            creature.entry = SUMMON_ENTRY;
            creature.loot_id = SUMMON_ENTRY;
            creature.health = 10;
            creature.max_health = 10;
        });

        // Act
        map.map()
            .apply_damage(victim, 50, killer, DamageKind::Direct, 1, Instant::now());
        let sparkle = map.map().observed_dynamic_flags_for(victim, killer);
        let corpses = map.map().sim.bot_lootable_corpses_near(killer.raw(), 30.0);
        let _ = map.drain_packets(killer);
        super::loot_corpse(map.map(), killer, victim);

        // Assert: the client is answered, with a window holding neither coin nor items.
        let responses = loot_responses(&mut map, killer);
        let [body] = responses.as_slice() else {
            panic!(
                "an empty corpse must still answer CMSG_LOOT, got {} responses",
                responses.len()
            );
        };
        assert_eq!(
            field(body, 0, 8),
            victim.raw().to_le_bytes(),
            "names the corpse"
        );
        assert_eq!(
            field(body, 8, 1),
            [CLIENT_LOOT_CORPSE],
            "client loot type 1"
        );
        assert_eq!(field(body, 9, 4), 0u32.to_le_bytes(), "no coin");
        assert_eq!(field(body, 13, 1), [0], "no items");
        assert_eq!(body.len(), 14, "and nothing after the count: {body:?}");
        assert_eq!(
            sparkle & 0x1,
            0,
            "an empty corpse must NOT sparkle: {sparkle:#x}"
        );
        assert!(
            corpses.is_empty(),
            "and the bots' lootable-corpse scan must not offer it: {corpses:?}"
        );
    }
}

/// Who owns a group corpse's loot: `IsEligibleForLoot` and the round-robin rotation over the
/// group's member slots.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `IsEligibleForLoot` + `Loot::SetGroupLootRight`
#[cfg(test)]
mod loot_owner_tests {
    use std::sync::Arc;

    use shared::ObjectGuid;
    use tokio::time::Instant;

    use super::{GroupLootCfg, LootState, can_need_roll, eligible_loot_owners};
    use crate::entities::{Creature, Entity, Player, Position, QuestSlot, SkillRank};
    use crate::groups;
    use crate::loot::{LootStore, LootTable};
    use crate::quests::{self, QuestStore, QuestTemplate};
    use crate::world::harness::TestMap;

    /// The loot id the seeded template is filed under; its value is arbitrary.
    const LOOT_ID: u32 = 55;
    /// A certain plain drop — Linen Cloth.
    const DROP: u32 = 2589;

    /// Ragefire Chasm, a `MAP_INSTANCE` (5-man dungeon) map.
    const RAGEFIRE_CHASM: u32 = 389;
    /// `Map.dbc`'s `InstanceType` for a non-raid dungeon.
    const MAP_INSTANCE: u8 = 1;

    fn at(map: u32, x: f32) -> Position {
        Position {
            map,
            x,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
            zone: 0,
        }
    }

    /// A corpse at the origin, its tapper beside it, a DEAD groupmate beside it and a live one
    /// 500 yd away (far past the group reward radius).
    fn party_around_a_corpse(
        map: &mut TestMap,
        map_id: u32,
    ) -> (ObjectGuid, ObjectGuid, ObjectGuid, ObjectGuid) {
        let corpse = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.position = at(map_id, 0.0);
        });
        let tapper = map.spawn_player(|player: &mut Player| player.position = at(map_id, 2.0));
        let dead = map.spawn_player(|player: &mut Player| {
            player.position = at(map_id, 3.0);
            player.health = 0;
        });
        let far = map.spawn_player(|player: &mut Player| player.position = at(map_id, 500.0));
        map.map().sim.group_rosters.insert(tapper, vec![dead, far]);
        (corpse, tapper, dead, far)
    }

    /// `IsEligibleForLoot` admits a member at group reward distance — which has NO alive test,
    /// and is waived outright on a dungeon map — or one on the creature's threat list.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `IsEligibleForLoot` (:1559) →
    /// classic/src/game/Entities/Player.cpp `Player::IsAtGroupRewardDistance` (:18875)
    #[tokio::test]
    async fn dead_far_and_threat_holding_members_own_the_corpse_as_upstream() {
        // Arrange — the open world.
        let mut open = TestMap::new();
        let (corpse, tapper, dead, far) = party_around_a_corpse(&mut open, 0);

        // Act + Assert — the dead member is an owner; the far one is not, unless it holds threat.
        assert_eq!(
            eligible_loot_owners(open.map(), corpse, tapper, &[]),
            vec![tapper, dead],
            "a dead member beside the corpse is still an owner"
        );
        assert_eq!(
            eligible_loot_owners(open.map(), corpse, tapper, &[far]),
            vec![tapper, dead, far],
            "a member on the creature's threat list is an owner at any distance"
        );

        // Arrange — the same party inside a dungeon.
        let mut dungeon = TestMap::new()
            .with_dbc(|dbc| dbc.push_map(RAGEFIRE_CHASM, MAP_INSTANCE, false))
            .with_map_id(RAGEFIRE_CHASM, 1);
        let (corpse, tapper, dead, far) = party_around_a_corpse(&mut dungeon, RAGEFIRE_CHASM);

        // Act + Assert — a dungeon waives the distance test.
        assert_eq!(
            eligible_loot_owners(dungeon.map(), corpse, tapper, &[]),
            vec![tapper, dead, far],
            "every member on a dungeon map is at group reward distance"
        );
    }

    /// The threat list `IsEligibleForLoot` reads is the corpse's list AT THE KILL — upstream builds
    /// the loot "before threat list is cleared" — so a far member who fought the mob still owns it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::Kill` (`PrepareBodyLootState` ahead of
    /// the threat clear)
    #[tokio::test]
    async fn a_far_member_on_the_threat_list_at_the_kill_owns_the_corpse() {
        // Arrange — a live mob with a certain drop, tapped by one member while the other, 500 yd
        // away, sits on its threat list.
        let store = LootStore::with_certain_drops([(LootTable::Creature, LOOT_ID, DROP)]);
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let (corpse, tapper, _dead, far) = party_around_a_corpse(&mut map, 0);
        if let Some(Entity::Creature(creature)) = map.map().sim.map.get_mut(corpse) {
            creature.health = 1;
            creature.loot_id = LOOT_ID;
            creature.tapper = Some(tapper);
        }
        map.map().sim.loot_state.group.insert(
            tapper,
            GroupLootCfg {
                method: groups::LootMethod::Group.code(),
                group_id: 1,
                ..GroupLootCfg::default()
            },
        );
        map.map()
            .sim
            .threat_state
            .table
            .entry(corpse)
            .or_default()
            .insert(far, 10.0);

        // Act
        map.map().kill_creature(corpse, tapper, Instant::now());

        // Assert
        let owners = map
            .map()
            .sim
            .loot_state
            .context
            .get(&corpse)
            .map(|context| context.owners.clone());
        assert!(
            owners.is_some_and(|owners| owners.contains(&far)),
            "the far threat holder owns the corpse"
        );
    }

    /// A map with a certain-drop loot template and a three-member party `[a, b, c]` (group order)
    /// standing at the origin, every member's roster and loot rules fanned as the world does.
    fn party_of_three(method: groups::LootMethod) -> (TestMap, [ObjectGuid; 3]) {
        let store = LootStore::with_certain_drops([
            (LootTable::Creature, LOOT_ID, DROP),
            (LootTable::Gameobject, LOOT_ID, DROP),
        ]);
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let members = [
            map.spawn_player(|player: &mut Player| player.position = at(0, 1.0)),
            map.spawn_player(|player: &mut Player| player.position = at(0, 2.0)),
            map.spawn_player(|player: &mut Player| player.position = at(0, 3.0)),
        ];
        for (slot, &member) in members.iter().enumerate() {
            let roster = members.iter().copied().filter(|&m| m != member).collect();
            map.map().sim.group_rosters.insert(member, roster);
            map.map().sim.loot_state.group.insert(
                member,
                GroupLootCfg {
                    method: method.code(),
                    threshold: 2,
                    group_id: 7,
                    member_slot: u8::try_from(slot).expect("three members"),
                    ..GroupLootCfg::default()
                },
            );
        }
        (map, members)
    }

    /// A freshly killed corpse at the origin with the certain drop, rolled for `killer`.
    fn loot_a_corpse(map: &mut TestMap, killer: ObjectGuid) -> ObjectGuid {
        let corpse = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.loot_id = LOOT_ID;
            creature.position = at(0, 0.0);
        });
        super::roll_corpse_loot(map.map(), corpse, killer, &[]);
        corpse
    }

    /// A Group Loot party of three with every drop over the threshold, a corpse killed by `a`.
    fn group_loot_corpse() -> (TestMap, [ObjectGuid; 3], ObjectGuid) {
        let (mut map, members) = party_of_three(groups::LootMethod::Group);
        for member in members {
            if let Some(cfg) = map.map().sim.loot_state.group.get_mut(&member) {
                cfg.threshold = 0;
            }
        }
        let corpse = loot_a_corpse(&mut map, members[0]);
        (map, members, corpse)
    }

    /// Group rolls start when the first owner OPENS the corpse, not when it dies: nobody gets a
    /// Need/Greed frame for a body nobody has looked at. The opening then starts the roll for every
    /// owner the drop is allowed for.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1465-1500) →
    /// `Loot::GroupCheck` (:1502-1555) → `GroupLootRoll::TryToStart` (:749-795)
    #[tokio::test]
    async fn group_rolls_start_when_the_corpse_is_first_opened() {
        // Arrange — the kill.
        let (mut map, [a, b, c], corpse) = group_loot_corpse();
        let rolls = |map: &mut TestMap| {
            map.map()
                .sim
                .loot_state
                .rolls
                .keys()
                .filter(|(at, _)| *at == corpse)
                .count()
        };
        assert_eq!(rolls(&mut map), 0, "no roll at the kill");
        for member in [a, b, c] {
            assert!(
                !map.sent_opcodes(member)
                    .contains(&wire::opcodes::SMSG_LOOT_START_ROLL),
                "no roll frame before anyone opens the body"
            );
        }

        // Act — B opens it.
        super::show_content_to(map.map(), b, corpse, crate::loot::client_loot::CORPSE);

        // Assert
        assert_eq!(rolls(&mut map), 1);
        for member in [a, b, c] {
            assert!(
                map.sent_opcodes(member)
                    .contains(&wire::opcodes::SMSG_LOOT_START_ROLL),
                "every owner the drop is allowed for rolls"
            );
        }
    }

    /// A chest under `chest.groupLootRules` (`data15`) shares its loot like a corpse: the first
    /// opening sets the group's loot right — method, threshold, the nearby members as owners — and
    /// runs the group check, so an over-threshold drop is rolled for by every member. A chest
    /// without the flag stays the opener's alone and rolls nothing.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::Loot(Player*, GameObject*, LootType)` →
    /// `SetGroupLootRight` (`!m_isChest || chest.groupLootRules`), then `Loot::ShowContentTo` →
    /// `GroupCheck` (`m_lootMethod != NOT_GROUP_TYPE_LOOT && !m_isChecked`)
    #[tokio::test]
    async fn a_group_rules_chest_rolls_its_drops_among_the_group() {
        for group_rules in [1, 0] {
            // Arrange — a Group Loot party with every drop over the threshold, beside a chest.
            let (mut map, [a, b, c]) = party_of_three(groups::LootMethod::Group);
            for member in [a, b, c] {
                if let Some(cfg) = map.map().sim.loot_state.group.get_mut(&member) {
                    cfg.threshold = 0;
                }
            }
            let chest = map.spawn_gameobject(|object| {
                object.go_type = crate::entities::go_type::CHEST;
                object.state = crate::entities::GO_STATE_READY;
                object.position = at(0, 0.0);
                object.data[15] = group_rules;
            });

            // Act — B opens it.
            super::open_chest_loot(map.map(), b, chest, LOOT_ID);

            // Assert
            let rolls = map
                .map()
                .sim
                .loot_state
                .rolls
                .keys()
                .filter(|(at, _)| *at == chest)
                .count();
            assert_eq!(rolls, usize::from(group_rules == 1), "rules {group_rules}");
            for member in [a, b, c] {
                assert_eq!(
                    map.sent_opcodes(member)
                        .contains(&wire::opcodes::SMSG_LOOT_START_ROLL),
                    group_rules == 1,
                    "rules {group_rules}: a group-rules chest rolls for every member"
                );
            }
        }
    }

    /// A drop only one owner is allowed (a condition only A meets) is not rolled at all: with one
    /// or fewer allowed players `TryToStart` places it under the threshold, so it round-robins to
    /// the one who may have it, and no other owner gets a frame for it.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::TryToStart` — `ROLL_NOT_VALID`
    /// for `!m_lootItem->IsAllowed(plr, m_loot)`, then `if (playerCount > 1) … else
    /// m_lootItem->isUnderThreshold = true`
    #[tokio::test]
    async fn a_drop_only_one_owner_is_allowed_is_not_rolled() {
        // Arrange — condition 900 is "level 10 or more", and only A is level 10.
        let (mut map, [a, b, c], corpse) = group_loot_corpse();
        map.map().sim.condition_store =
            Arc::new(crate::conditions::ConditionStore::from_rows(&[(
                900, 15, 10, 1, 0, 0,
            )]));
        for (member, level) in [(a, 10), (b, 1), (c, 1)] {
            if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(member) {
                player.level = level;
            }
        }
        if let Some(window) = map.map().sim.loot_state.loot.get_mut(&corpse) {
            for slot in &mut window.items {
                slot.condition = 900;
            }
        }

        // Act — A opens it.
        super::show_content_to(map.map(), a, corpse, crate::loot::client_loot::CORPSE);

        // Assert
        assert!(
            !map.map()
                .sim
                .loot_state
                .rolls
                .keys()
                .any(|(at, _)| *at == corpse),
            "one allowed owner: no roll"
        );
        for member in [b, c] {
            assert!(
                !map.sent_opcodes(member)
                    .contains(&wire::opcodes::SMSG_LOOT_START_ROLL),
                "a member who fails the condition gets no frame"
            );
        }
    }

    /// Round robin walks the group's member slots in GROUP order, whoever tapped the mob. With
    /// kills alternately tapped by A and B the turns still go A, B, C, A, B, C — the port's
    /// killer-relative list gave A, C, A, C and skipped B for ever.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SetGroupLootRight` (:1584-1653)
    #[tokio::test]
    async fn round_robin_rotates_in_group_order_whoever_taps() {
        // Arrange
        let (mut map, [a, b, c]) = party_of_three(groups::LootMethod::RoundRobin);

        // Act — six corpses, tapped A, B, A, B, A, B.
        let turns: Vec<ObjectGuid> = [a, b, a, b, a, b]
            .into_iter()
            .map(|tapper| {
                let corpse = loot_a_corpse(&mut map, tapper);
                map.map()
                    .sim
                    .loot_state
                    .context
                    .get(&corpse)
                    .map(|context| context.current_looter)
                    .unwrap_or_default()
            })
            .collect();

        // Assert
        assert_eq!(turns, vec![a, b, c, a, b, c]);
    }

    /// A member who is not eligible for a corpse loses that turn to the next eligible member, and
    /// the rotation carries on after the one who took it.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SetGroupLootRight` — the
    /// `m_ownerSet.find(currentLooterGuid) == m_ownerSet.end()` arm
    #[tokio::test]
    async fn an_ineligible_member_loses_the_turn_to_the_next_one() {
        // Arrange — B is 500 yd away.
        let (mut map, [a, b, c]) = party_of_three(groups::LootMethod::RoundRobin);
        let first = loot_a_corpse(&mut map, a);
        if let Some(Entity::Player(player)) = map.map().sim.map.get_mut(b) {
            player.position = at(0, 500.0);
        }

        // Act — B's turn comes up while B is away.
        let second = loot_a_corpse(&mut map, a);
        let third = loot_a_corpse(&mut map, a);

        // Assert
        let looter = |map: &mut TestMap, corpse| {
            map.map()
                .sim
                .loot_state
                .context
                .get(&corpse)
                .map(|context| context.current_looter)
        };
        assert_eq!(looter(&mut map, first), Some(a));
        assert_eq!(looter(&mut map, second), Some(c), "B is away, so C");
        assert_eq!(looter(&mut map, third), Some(a), "and then back to A");
    }

    /// A quest drop the round-robin current looter does not need is passed to the other owners at
    /// once (`currentLooterPass`): the looter cannot even see it, so it would otherwise wait for a
    /// release that never comes.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::FillLoot` (the `currentLooterPass` arm)
    /// + `LootItem::GetSlotTypeForSharedLoot` (`isReleased || currentLooterPass || …`)
    #[tokio::test]
    async fn a_quest_drop_the_current_looter_cannot_see_is_open_to_the_other_owners() {
        const QUEST: u32 = 4_000;
        const QUEST_ITEM: u32 = 5_000;

        // Arrange — A (first in group order, so A's turn) is not on the quest; B is.
        let mut store = LootStore::default();
        store.push_creature_quest_drop(LOOT_ID, QUEST_ITEM);
        let quest = QuestTemplate {
            entry: QUEST,
            req_item: [QUEST_ITEM, 0, 0, 0],
            req_item_count: [1, 0, 0, 0],
            ..Default::default()
        };
        let mut map = TestMap::new().with_quest_store(QuestStore::from_templates([quest]));
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let a = map.spawn_player(|player: &mut Player| player.position = at(0, 1.0));
        let b = map.spawn_player(|player: &mut Player| {
            player.position = at(0, 2.0);
            player.quest_log.push(QuestSlot {
                quest: QUEST,
                status: quests::status::INCOMPLETE,
                counts: [0; 4],
                explored: false,
                fail_at: 0,
            });
        });
        for (slot, (member, mate)) in [(a, b), (b, a)].into_iter().enumerate() {
            map.map().sim.group_rosters.insert(member, vec![mate]);
            map.map().sim.loot_state.group.insert(
                member,
                GroupLootCfg {
                    method: groups::LootMethod::Group.code(),
                    threshold: 2,
                    group_id: 9,
                    member_slot: u8::try_from(slot).expect("two members"),
                    ..GroupLootCfg::default()
                },
            );
        }

        // Act — A's corpse.
        let corpse = loot_a_corpse(&mut map, a);

        // Assert
        let sim = &map.map().sim;
        assert_eq!(
            sim.loot_state
                .context
                .get(&corpse)
                .map(|context| context.current_looter),
            Some(a),
            "arrange: it is A's turn"
        );
        let drop = sim
            .loot_state
            .loot
            .get(&corpse)
            .and_then(|window| window.items.first().copied())
            .expect("arrange: the quest drop is in the window");
        assert_eq!(
            super::loot_view(sim, b, corpse).and_then(|view| view.slot_type(&drop)),
            Some(crate::loot::slot_type::NORMAL),
            "B may take the quest drop A cannot see"
        );
    }

    /// A roll winner who cannot store the item keeps it: the item stays reserved to them (they
    /// become the corpse's current looter, the item is not released), so nobody else can take it
    /// while they make room — even after the previous looter released the corpse.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::Finish` → `Loot::SendItem`'s
    /// `!playerGotItem` arm (`isBlocked = false; m_currentLooterGuid = target; isReleased = false`)
    #[tokio::test]
    async fn a_roll_winner_with_full_bags_keeps_the_item_reserved() {
        // Arrange — a two-member Group Loot party with a threshold every drop meets. The certain
        // drop has no item template, so the winner's store fails exactly as full bags do.
        let (mut map, [a, b, _]) = party_of_three(groups::LootMethod::Group);
        for member in [a, b] {
            if let Some(cfg) = map.map().sim.loot_state.group.get_mut(&member) {
                cfg.threshold = 0;
            }
        }
        let corpse = loot_a_corpse(&mut map, a);
        let drop = map
            .map()
            .sim
            .loot_state
            .loot
            .get(&corpse)
            .and_then(|window| window.items.first().copied())
            .expect("arrange: the certain drop is in the window");
        // The current looter opens the body (which starts the roll), then walks away, releasing
        // the corpse — the rolling item is blocked and so is not part of that release upstream.
        super::show_content_to(map.map(), a, corpse, crate::loot::client_loot::CORPSE);
        super::release_loot(map.map(), a, corpse);
        // B needs, everyone else passes.
        if let Some(roll) = map.map().sim.loot_state.rolls.get_mut(&(corpse, drop.slot)) {
            for (voter, entry) in &mut roll.votes {
                entry.vote = Some(u8::from(*voter == b));
                entry.number = 90;
            }
        }

        // Act
        super::finish_loot_roll(map.map(), corpse, drop.slot);

        // Assert
        let sim = &map.map().sim;
        let seen_by =
            |viewer| super::loot_view(sim, viewer, corpse).and_then(|v| v.slot_type(&drop));
        assert_eq!(
            seen_by(b),
            Some(crate::loot::slot_type::NORMAL),
            "the winner may take it once they make room"
        );
        assert_eq!(seen_by(a), None, "nobody else may take the winner's item");
    }

    /// Need-before-greed greys Need out for a player `CanUseItem` refuses — not just on the class
    /// and race masks but on the required level, skill (known, then ranked) and spell too.
    ///
    /// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendStartRoll` (:636-640) →
    /// classic/src/game/Entities/Player.cpp `Player::CanUseItem(ItemPrototype const*, bool)`
    #[tokio::test]
    async fn need_follows_every_can_use_item_requirement() {
        /// Shadowfang (`RequiredLevel` 27).
        const LEVELLED: u32 = 2_042;
        /// An item needing Leatherworking (165) at 200.
        const SKILLED: u32 = 70_001;
        /// An item needing a known spell.
        const SPELLED: u32 = 70_002;
        const SPELL: u32 = 9_999;
        const LEATHERWORKING: u16 = 165;

        // Arrange
        let store = LootStore::with_required_items([
            (LEVELLED, 27, 0, 0, 0),
            (SKILLED, 0, LEATHERWORKING, 200, 0),
            (SPELLED, 0, 0, 0, SPELL),
        ]);
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        let novice = map.spawn_player(|player: &mut Player| {
            player.level = 22;
            player.skills.push(SkillRank {
                skill: LEATHERWORKING,
                value: 150,
                max: 225,
                temp_bonus: 0,
                perm_bonus: 0,
            });
        });
        let veteran = map.spawn_player(|player: &mut Player| {
            player.level = 30;
            player.skills.push(SkillRank {
                skill: LEATHERWORKING,
                value: 200,
                max: 225,
                temp_bonus: 0,
                perm_bonus: 0,
            });
            player.spells.push(SPELL);
        });

        // Act + Assert
        for item in [LEVELLED, SKILLED, SPELLED] {
            assert!(
                !can_need_roll(map.map(), novice, item),
                "the novice cannot use {item}, so cannot Need it"
            );
            assert!(
                can_need_roll(map.map(), veteran, item),
                "the veteran meets {item}'s requirements"
            );
        }
    }
}

/// A random-suffix drop's property is rolled when the drop enters the window, shown on every loot
/// and roll packet, and given to whoever takes it.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `LootItem::LootItem` (`randomPropertyId =
/// Item::GenerateItemRandomPropertyId(itemId)`), `GroupLootRoll::SendStartRoll`, `Loot::SendItem`
#[cfg(test)]
mod loot_random_property_tests {
    use std::sync::Arc;

    use super::{LootState, loot_corpse, roll_corpse_loot, start_loot_roll, store_loot_item};
    use crate::entities::{Creature, Entity, Player};
    use crate::loot::{LootStore, LootTable};
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// The loot id the seeded template is filed under.
    const LOOT_ID: u32 = 55;
    /// Bandit Cinch, a green with a random-suffix group.
    const CINCH: u32 = 9_789;
    /// Its random-property group.
    const GROUP: i32 = 600;
    /// The group's only `ItemRandomProperties` id — distinctive enough to find in a packet body.
    const PROPERTY: u32 = 0x0012_3457;

    fn map_with_a_suffixed_drop() -> TestMap {
        let store = LootStore::with_modeled_items([(CINCH, 0, 6)])
            .with_random_property(CINCH, GROUP, PROPERTY)
            .with_certain_drop(LootTable::Creature, LOOT_ID, CINCH);
        let mut map = TestMap::new();
        map.map().sim.loot_state = LootState::new(Arc::new(store));
        map
    }

    fn carries_property(packets: &[Outgoing], opcode: wire::ServerOpcode, property: u32) -> bool {
        packets.iter().any(|packet| {
            matches!(packet, Outgoing::Packet { opcode: sent, body }
                if *sent == opcode
                    && body.windows(4).any(|word| word == property.to_le_bytes()))
        })
    }

    #[tokio::test]
    async fn a_suffixed_drop_shows_and_keeps_the_property_rolled_with_the_loot() {
        // Arrange — a solo kill rolls the window.
        let mut map = map_with_a_suffixed_drop();
        let looter = map.spawn_player(|_: &mut Player| {});
        let corpse = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.loot_id = LOOT_ID;
            creature.tapper = Some(looter);
        });
        roll_corpse_loot(map.map(), corpse, looter, &[]);

        // Act + Assert — the window shows the rolled property.
        map.drain_packets(looter);
        loot_corpse(map.map(), looter, corpse);
        assert!(
            carries_property(
                &map.drain_packets(looter),
                wire::opcodes::SMSG_LOOT_RESPONSE,
                PROPERTY
            ),
            "the loot window shows the suffix rolled with the loot"
        );

        // Arrange — the window's property is what the stored item gets, not a fresh roll: give the
        // slot an id the table could never roll.
        let kept = PROPERTY + 1;
        if let Some(window) = map.map().sim.loot_state.loot.get_mut(&corpse) {
            for slot in &mut window.items {
                slot.random_property_id = kept;
            }
        }

        // Act
        store_loot_item(map.map(), looter, 0);

        // Assert
        let stored = match map.map().sim.map.get(looter) {
            Some(Entity::Player(player)) => player
                .items
                .iter()
                .find(|item| item.entry == CINCH)
                .map(|item| item.random_prop),
            _ => None,
        };
        assert_eq!(stored, Some(kept), "the looter receives exactly that item");
    }

    #[tokio::test]
    async fn a_roll_window_shows_the_drops_property() {
        // Arrange
        let mut map = map_with_a_suffixed_drop();
        let looter = map.spawn_player(|_: &mut Player| {});
        let corpse = map.spawn_creature(|creature: &mut Creature| {
            creature.health = 0;
            creature.loot_id = LOOT_ID;
        });
        roll_corpse_loot(map.map(), corpse, looter, &[]);
        let drop = map
            .map()
            .sim
            .loot_state
            .loot
            .get(&corpse)
            .and_then(|window| window.items.first().copied())
            .expect("arrange: the certain drop is in the window");
        map.drain_packets(looter);

        // Act
        start_loot_roll(map.map(), corpse, &drop, &[looter], false);

        // Assert
        assert!(carries_property(
            &map.drain_packets(looter),
            wire::opcodes::SMSG_LOOT_START_ROLL,
            PROPERTY
        ));
    }
}
