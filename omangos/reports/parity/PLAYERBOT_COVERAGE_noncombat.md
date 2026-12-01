# Playerbot Coverage — Non-Combat Core Functionality

**Slice:** Non-combat core (loot, rest/sustain, buff/imbue, vendor/economy, gear/item-usage,
death-recovery, mount, maintenance).
**Oracle (C++):** `<upstream>/src/modules/PlayerBots/playerbot` (CMaNGOS PlayerBots "PlayerBots").
**Port (Rust):** `./crates/{playerbot,playerbot-host,playerbot-world,world-core}/src`.
**Method:** behaviour-level presence/gap analysis, not symbol audit. The Rust port re-architects PlayerBots'
action/value/strategy object graph into a behaviour-tree (`engine/bt.rs`) + BDI/GOAP + a shared item
classifier (`item_usage.rs`) + host-seam FFI methods (`world-core/src/world.rs`,
`playerbot-host/src/native_world.rs`). "Faithful = functional, not literal." Default verdict COVERED;
each row was read in code before bucketing. Target build is **vanilla 1.12.1** (PlayerBots `MANGOSBOT_ZERO`), so
TBC+ economy features gated `#ifndef MANGOSBOT_ZERO` are correctly absent.

## Headline counts

| Status | Count |
|---|---|
| COVERED | 30 |
| PARTIAL | 14 |
| GAP | 9 |
| DIFFERENT-BY-DESIGN | 5 |
| **Total behaviours** | **58** |

**Genuine gaps: 9.** Plus 14 partials (logic present but not wired, or simplified vs PlayerBots). The decision
*brains* — the `item_usage.rs` port of `ItemUsageValue`, the loot/roll classifier, the spirit-healer
decision, the buff maintenance — are high-fidelity. The shortfalls cluster in **unwired triggers**
(AH post/bid, force-item-usage, `ll` loot policy, save-mana) and a handful of **un-ported use-item
actions** (healthstone, bandage, sharpening stones/oils, skinning, self-resurrect).

## Loot

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Loot killed-mob corpse | `LootAction.cpp` `OpenLootAction`/`StoreLootAction` | `bt.rs::tick_loot`; seam `open_loot`/`bot_take_loot_slot`/`bot_finish_looting` (`world.rs`) | COVERED | Scan 40y, walk in, ~1.5s dwell, per-slot selective take, takes gold; bags-full bail to vendor. |
| Selective take filter on open corpse | `StoreLootAction::IsLootAllowed` | `item_usage.rs::query_is_loot_allowed`/`classify_loot_allowed`/`can_loot` | COVERED | MaxCount cap, StartQuest, quest-req, then strategy gate over `query_item_usage`. |
| Gathering nodes (herb/mining) | `AddLootAction.cpp` `AddGatheringLootAction` | `bt.rs::tick_gather`; seam `bot_gatherables_near` (lock types 2/3) + `gather_node` | COVERED | Distance-sorted GO chests. |
| Quest GO containers | `LootObject` quest path | `bt.rs::tick_loot_quest_container`; seam `nearest_quest_container`/`loot_gameobject` | COVERED | |
| Group loot rolls (need/greed/pass) | `LootRollAction.cpp` `CalculateRollVote`/`AutoLootRollAction` | `item_usage.rs::calculate_roll_vote`; `bt.rs::vote_on_pending_rolls`/`tick_loot_roll` | COVERED | Same usage→vote map; disenchant→greed; BadEquip need-vs-greed by master presence. |
| Loot filtering by item-usage | `ItemUsageValue.cpp`, `LootStrategyValue::CanLoot` | `item_usage.rs::query_item_usage` + `can_loot` | COVERED | Full ItemUsage enum, matching discriminants. |
| Skinning skinnable corpses | `OpenLootAction::DoLoot` (UNIT_FLAG_SKINNABLE → cast 8613) | server has `skin_creature` but **no bot path targets it** | **GAP** | A skinning-skilled bot never skins its kills. |
| Loot strategy presets / `ll` policy | `LootStrategyAction.cpp`, `LootStrategyValue` | `LootPolicy` + `ll` command (parsed/stored/queried) | PARTIAL | `tick_loot` hardcodes `LootStrategy::all()` and ignores the stored policy; `gray`/`normal`/`disenchant` preset names unmapped. |
| Always-loot / skip-loot / skip-GO lists | `LootStrategyAction`, `AlwaysLootListValue` | none | **GAP** | Per-item-id and per-GO-id override lists absent (documented in `classify_loot_allowed`). |
| Group-loot gating (master-looter skip, per-role distance, hostile-blocking node) | `AddAllLootAction`/`AddGatheringLootAction` | partial (bag-full bail; separate `tick_smart_destroy`) | PARTIAL | Pre-loot group guards not replicated in bot loot path. |
| Fishing-pool loot | `LootObject::IsLootPossible` excludes fishing | separate fishing subsystem | DIFFERENT-BY-DESIGN | PlayerBots also excludes fishing from loot. |
| Available-loot detection | `LootObjectStack` (10-cap, 30s shrink) | per-tick `bot_lootable_corpses_near` / `bot_gatherables_near` | DIFFERENT-BY-DESIGN | Stateless nearest-scan replaces persisted stack. |

## Rest / Sustain / Buff / Imbue

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Eat food → HP recover OOC | `UseFoodStrategy.cpp` | `bt.rs::tick_consumables` (eat branch) | COVERED | Adds hysteresis + mage food-conjure fallback; richer than upstream. |
| Drink water → mana recover OOC | `UseFoodStrategy.cpp` | `tick_consumables` (drink branch, <65% mana) | COVERED | Mage water-conjure fallback. |
| Use potions in combat under threshold | `UsePotionsStrategy.cpp`, `ImbueAction::TryEmergencyAction` | `tick_use_emergency_potion` → `bot_use_emergency_potion` | PARTIAL | Only true potions (HP<30%/mana<20%); missing the rest of PlayerBots' prioritized chain. |
| Use healthstones | `UsePotionsStrategy.cpp` (top priority) | none | **GAP** | No runtime healthstone-quaff; warlock makes soulstone, never healthstone. |
| Use bandages (first aid) | `UsePotionsStrategy.cpp` | none | **GAP** | First aid trained, bandages classified, but no low-health "use bandage" action. |
| Conserve-mana (suppress expensive self-buffs) | `ConserveManaStrategy::ConserveManaMultiplier` | `bt.rs::conserve_mana_suppresses_self_buff` | COVERED | Faithful gating. |
| Save-mana (delay re-cast by 10×level) | `ConserveManaStrategy::SaveManaMultiplier`, `SaveManaAction.cpp` | `save_mana` setting + commands | PARTIAL | Command/state ported; the time-since-last-cast multiplier is not wired into the cast pipeline — inert. |
| Self & group buffs (cast + maintain) | buff strategy/values | `noncombat/buffing.rs` + `tick_buff` (Me/Member/Tank/Healer, mana-only, group-claim) | COVERED | |
| Rogue weapon poisons | rogue apply path | `classes/rogue/poisons.rs::tick_apply_poisons` | COVERED | Per-hand prefs, best rank, skip enchanted hand. |
| Shaman weapon imbues | shaman apply path | `classes/shaman/imbues.rs::tick_apply_shaman_imbues` | COVERED | Rockbiter/Flametongue/Frostbrand/Windfury/Earthliving. |
| Sharpening stones / weightstones / weapon oils | `ImbueAction.cpp` `ImbueWithStone`/`ImbueWithOil` | none at runtime | **GAP** | `factory/consumables.rs` hands bots the items; nothing applies them to the temp-enchant slot. |
| World buffs (zone/event auras) | `WorldBuffAction.cpp` `NeedWorldBuffs` | `bt.rs::tick_apply_world_buffs` + `strategies/wbuff.rs` | PARTIAL | 5/6 filters faithful; the `eventId`/`IsActiveEvent` gate is a TODO — event-only world buffs apply unconditionally. |

## Vendor / Economy / Bank / Mail / AH

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Sell grey/junk to vendor | `SellAction.cpp` | `tick_vendor`→`bot_sell_grey_items`; wired in vendor/maintenance/RpgErrands subtrees + commands | COVERED | Real FFI. |
| Sell not-useful (ITEM_USAGE_VENDOR whites) | `SellAction.cpp` + `ItemUsageValue` | classification ported; autonomous sell only handles greys | PARTIAL | Whites destroyed when bags full, not auto-sold. |
| Repair all durability | `RepairAllAction.cpp` | `tick_repair`→`repair_all`; wired autonomous + `Repair` cmd | COVERED | Resets death-count; rep discount core-side. |
| Buy ammo (restock) | `BuyAction.cpp` (AMMO) | `RestockAmmo`/`ammo_restock_subtree`→`buy_from_vendor` | COVERED | Throttled, level-scaled. |
| Buy still-needed quest items | `BuyAction` (QUEST) | `BuyQuestItems` leaf (`world/quest.rs`) | COVERED | |
| Buy useful gear/reagents by usage | `BuyAction::Execute` "vendor" mode | `buy_from_vendor` FFI exists; consumables granted at spawn by factory | PARTIAL / DBD | Food/drink/potions by factory grant (by design); runtime vendor-buy of gear upgrades & reagents is missing. |
| Buyback sold items | `BuyBackAction::Execute` | `Buyback` cmd only opens the window | **GAP** | No re-buy. |
| Bank deposit/withdraw items | `BankAction.cpp` | `BankDepositItem`/`BankWithdrawItem`/`ListBankItems` cmds → `bank_*_item` | COVERED | Command parity; PlayerBots bank is also command-only. |
| Guild bank | `GuildBankAction.cpp` | none | DIFFERENT-BY-DESIGN | PlayerBots body is `#ifndef MANGOSBOT_ZERO`; TBC 2.3+, not in vanilla. |
| Auction house: post | `AhAction::Execute` "vendor" mode | `ah_post` leaf fully ported (value-priced) — **not wired** to strategy/command | PARTIAL | Real logic, no autonomous trigger. |
| Auction house: bid/buyout | `AhBidAction::ExecuteCommand` | `tick_ah_bid`/`ah_bid` fully ported — **not wired** | PARTIAL | (Guild-share `GuildAhBuy` *is* wired.) |
| Mail: send item/money | `SendMailAction.cpp` | `SendMail` cmd → `send_mail_item` | COVERED | `MailItem` autonomous leaf is a dead stub (redundant). |
| Mail: check/receive (return to sender) | `CheckMailAction.cpp` | `CheckMail` leaf → `bot_mail_return_to_sender`, wired autonomous | COVERED | |

## Gear / Item-Usage

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Equip item from bags | `EquipAction.cpp` | `equip_item` → `auto_equip_item`; `equip_better_bags` | COVERED | Container/quiver-as-bag handled. |
| Unequip item | `UnequipAction.cpp` | `unequip_item`; `commands/outfit.rs::unequip_all` | COVERED | |
| Auto-upgrade gear | `EquipAction.cpp` `EquipUpgradesAction` | `Bt::AutoEquipUpgrades`→`bot_auto_equip_upgrades` | PARTIAL | Live loop ranks by (quality, item-level); the stat-weight verdict (`query_item_usage_for_equip`) exists but isn't routed into the equip loop, so spec gates / broken-item logic don't drive auto-equip. |
| Item-usage scoring (EQUIP/UPGRADE/KEEP/VENDOR/AH/SKILL/QUEST/DISENCHANT/AMMO/USE) | `ItemUsageValue.cpp` | `item_usage.rs` (`query_item_usage` + `query_item_usage_for_equip` + classifiers + AH pricing) | COVERED | Thorough ~192 KB faithful port. |
| Outfit management (named sets) | `OutfitAction.cpp`, `OutfitListValue.cpp` | `commands/outfit.rs` | COVERED | Verbs + exact `name=id,id^…` persistence (PlayerBots cross-readable). |
| Keep item / force-usage (keep/equip/greed/need) | `KeepItemAction.cpp`, `ForceItemUsageValue` | binary `settings.keep_items` set; `classify_force` ported but unused | **GAP** | `query_item_usage_inner` hardcodes `force = None`; keep set read only in tests. Force-equip/greed/need and protect-from-sell have no runtime effect. Largest gear gap. |
| Destroy junk when bags full | `DestroyItemAction.cpp` `SmartDestroyItemAction` | `tick_smart_destroy` + `destroy_priority` | COVERED | 90%-full gate, gray-with-player vs full-priority autonomous. Doesn't skip force-kept items (consistent with the unwired keep). |
| Use generic / quest item | `UseItemAction.cpp` | `use_item`; `UseQuestObject`/`UseManaGem`/`UseHearthstone`/`UseBuffPotion`/`UseUtilityPotion` | COVERED (core) | |
| Use on-use trinkets | `UseTrinketAction.cpp` | `Bt::UseTrinket(slot)`→`use_trinket` | COVERED | |
| Situational use-items (bandage, healthstone, eat/drink food node, sapper/grenade, dark rune, defensive potions, oil of immolation, rocket boots, BG banner…) | `UseItemAction.h` subclasses | collapsed into generic buff/utility/emergency potion + mana gem | **GAP** | ~15 PlayerBots use-item behaviours not individually ported (overlaps healthstone/bandage gaps above). |
| GearProgression config table | `UpdateGearAction.cpp` | `upgrade` cmd = re-randomize via factory (`RunFactory{incremental}`) | DIFFERENT-BY-DESIGN | `gear_progression_*` config fields ported but **dead** (never read). |

## Death-Recovery / Mount / Maintenance

| C++ behaviour | C++ source | Rust equivalent | Status | Notes |
|---|---|---|---|---|
| Release spirit / become ghost | `ReleaseSpiritAction.h` | `world/death.rs` `ReleaseSpirit`→`bot_release_spirit` | PARTIAL | Core release correct; wait-for-rez gate coarse (any alive member + 30s). Missing raid/dungeon/active-master nuances and BG "Waiting for Resurrect" aura 2584. |
| Corpse run (travel to corpse) | `ReviveFromCorpseAction.cpp` `FindCorpseAction` | `death.rs` `CorpseRun`→`move_to(corpse_pos)` | PARTIAL | Walks straight to corpse; missing safe-spot FleeManager res, fell-through-terrain relocation, unobserved teleport shortcut. |
| Revive at corpse (reclaim) | `ReviveFromCorpseAction::Execute` | `death.rs` `ReclaimCorpse`→`bot_reclaim_corpse` | COVERED | Reclaims when near. |
| Accept resurrect | `AcceptResurrectAction.h` | `death.rs` `AcceptResurrect`→`bot_accept_resurrect` | COVERED | Clears death-timestamp on accept. |
| Spirit-healer res decision | `DeadValues.cpp` `ShouldSpiritHealerValue` | `bt.rs::ShouldSpiritHealer` | COVERED | Strong port (sickness/durability/deathcount/time/enemies-near-corpse/active-master). Graveyard selection simplified to a single stored position. |
| Dead-strategy orchestration | `DeadStrategy.cpp` | `world/death.rs::death_subtree` | PARTIAL | Order mirrors upstream but no self-resurrect (soulstone/ankh/reincarnation — `self_res` setting exists, no node consumes it); no death-count EVAC/repop; no falling-far/long-stuck repop. |
| Mount up / dismount | `CheckMountStateAction.cpp` | `world/mount.rs::mount_subtree`→`bot_mount_up`/`bot_dismount` | PARTIAL | Essentials covered (combat/indoor/master-driven). Missing dismount-near-guard/stay/rpg-target, mount-to-chase, BG flag/timer, water/arena guards. |
| Choosing the right mount | `MountValues.cpp` | `bot_mount_up` (fastest via `mount_ground_speed`) | COVERED (Classic) | Ground-only matches Classic; group-speed-limiting not modeled (minor). |
| Maintenance loop (repair/restock/rebuff cadence) | `MaintenanceStrategy.cpp`, `MaintenanceValues.h` | `bot/init.rs::maintenance_subtree` + `repair_subtree`/`vendor_subtree`/`ammo_restock_subtree` | DIFFERENT-BY-DESIGN | Split across dedicated subtrees. `strategies/maintenance.rs` + `strategies/mount.rs` `build()` are **dead code**. Genuinely absent errands: disenchant/enchant random item, use recipe, open random item, unstuck. |
| Remember taxi / use flight paths | `RememberTaxiAction.cpp`, `TaxiAction.cpp` | `strategies/travel.rs` `TakeTaxi`→`tick_take_taxi`→`take_taxi_toward` | DIFFERENT-BY-DESIGN + GAP | Bots fly to autonomous destinations, but **no `RememberTaxiAction`** — a follower doesn't mirror the master's chosen taxi route. |

## Verified-covered (read before believing)

The following were confirmed present and faithful in code, not assumed: combat-corpse loot with selective
per-slot take and gold (`bt.rs::tick_loot` + `item_usage.rs::query_is_loot_allowed`); herb/mining gathering
and quest containers; group loot rolls with the same usage→need/greed/pass map (`calculate_roll_vote`);
eat/drink sustain with hysteresis and mage conjure fallbacks (`tick_consumables`); conserve-mana self-buff
suppression; self/group buff maintenance (`noncombat/buffing.rs`); rogue poisons and shaman weapon imbues;
sell-grey + repair + ammo-restock + quest-item-buy + return-mail-to-sender (`tick_vendor`/`tick_repair`/
`ammo_restock_subtree`/`CheckMail`); the full `ItemUsageValue` classifier port (`item_usage.rs`, ~192 KB)
incl. AH-vs-vendor pricing; outfit save/load with PlayerBots cross-readable persistence (`commands/outfit.rs`);
smart-destroy-when-full; equip/unequip/use-item/use-trinket; accept-resurrect; the spirit-healer decision
matrix (`ShouldSpiritHealer`); mount selection by fastest learned speed; and bank deposit/withdraw +
mail send via command (matching PlayerBots' command-only bank/mail).

## The 9 genuine gaps (most actionable first)

1. **Force item usage / keep is inert** — `classify_force` ported but `query_item_usage_inner` hardcodes
   `force = None`; the `keep` command's set is read only in tests. Keep/greed/need and protect-from-sell
   do nothing at runtime. *(gear)*
2. **`ll` loot policy not wired** — `tick_loot` always uses `LootStrategy::all()`, ignoring the parsed/
   stored per-bot `LootPolicy`. *(loot)*
3. **AH post + bid unwired** — `ah_post` and `tick_ah_bid` are fully and faithfully implemented but reach
   no strategy or command (only guild-share buy is wired). *(vendor)*
4. **Healthstone use missing** — top-priority critical-health response in PlayerBots has no Rust quaff path.
   *(rest)*
5. **Bandage / first-aid use missing** — trained and classified, never used. *(rest)*
6. **Sharpening stones / weightstones / weapon oils never applied** — items granted by factory, no runtime
   `ImbueWithStone`/`ImbueWithOil` action. *(rest)*
7. **Skinning missing** — server supports it; no bot path casts skinning on a skinnable corpse. *(loot)*
8. **Always/skip loot lists + skip-GO list missing** — per-item-id and per-GO-id overrides absent. *(loot)*
9. **Buyback missing** — `Buyback` command only opens the vendor window; no re-buy. *(vendor)*
   Self-resurrect (soulstone/ankh/reincarnation) and master-taxi-mirroring are adjacent partial-gaps
   tracked under Death-Recovery.

## Notable partials beyond the gaps

- **Save-mana multiplier** inert (command/state only).
- **World-buff `eventId` gate** is a TODO — event-only buffs apply unconditionally.
- **Auto-equip** uses (quality, item-level) instead of the stat-weight `ITEM_USAGE_EQUIP` verdict.
- **Sell-by-usage** only offloads greys, not non-grey VENDOR whites (those are destroyed when full).
- **Release-spirit / corpse-run / mount gating** are functionally present but simpler than PlayerBots' rich
  raid/BG/target-aware rules.

## Cleanup flags (not behaviour gaps)

- Dead modules: `strategies/maintenance.rs`, `strategies/mount.rs` (`build()` never called),
  `noncombat/consumables.rs::build_consumables_subtree`, and dead stub leaves `mail_item_to_master` /
  parameterless `bank_deposit`/`withdraw`.
- Dead config: `gear_progression_*` fields ported into `config/typed.rs` but never read.
