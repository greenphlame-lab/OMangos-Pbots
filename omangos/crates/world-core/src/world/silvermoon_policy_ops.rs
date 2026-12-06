//! The map side of Silvermoon policies (see [`crate::silvermoon_policy`]): loading and saving a
//! character's policy row, sending the `"SMPOL"` state to the addon, and the item rules' in-game
//! effects for the player's own characters (destroy, sell at a vendor in reach, "once" rules ending).
//!
//! The policy is map-owned: a player's row is read the first time this map needs it and dropped when
//! they leave the map, so the next map reads the saved copy.

use shared::ObjectGuid;
use tokio::time::Instant;

use super::{Entity, MapState};
use crate::silvermoon_policy::{ItemAction, SilvermoonPolicy};

/// How often a character's item rules are applied. upstream: `SilvermoonApplyItemRules` ("every 10 s").
const ITEM_RULES_EVERY: std::time::Duration = std::time::Duration::from_secs(10);
/// Most stacks one rule pass destroys or sells (a guard against a stack that never leaves).
const MAX_STACKS_PER_PASS: usize = 40;

impl MapState {
    /// The player's policy, read from `vanilla.silvermoon_policy` the first time this map needs it.
    /// upstream: Policies.cpp `Get` (load on first use).
    pub(crate) fn silvermoon_policy(&mut self, player: ObjectGuid) -> &mut SilvermoonPolicy {
        if !self.sim.bot_mirror.policies.contains_key(&player) {
            let guid = i64::from(player.counter());
            let pool = self.sim.pool.clone();
            let row: Option<(String,)> = super::block_on_in_place(async move {
                sqlx::query_as("SELECT data FROM vanilla.silvermoon_policy WHERE guid = $1")
                    .bind(guid)
                    .fetch_optional(&pool)
                    .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, guid, "could not load Silvermoon policy");
                None
            });
            let policy = row.map_or_else(SilvermoonPolicy::default, |(data,)| {
                SilvermoonPolicy::decode(&data)
            });
            self.sim.bot_mirror.policies.insert(player, policy);
        }
        self.sim.bot_mirror.policies.entry(player).or_default()
    }

    /// Writes the player's policy row. upstream: Policies.cpp `Save` (`REPLACE INTO`).
    pub(crate) fn save_silvermoon_policy(&self, player: ObjectGuid) {
        let Some(policy) = self.sim.bot_mirror.policies.get(&player) else {
            return;
        };
        let data = policy.encode();
        let guid = i64::from(player.counter());
        let pool = self.sim.pool.clone();
        crate::persist::submit(u64::from(player.counter()), async move {
            if let Err(err) = sqlx::query(
                "INSERT INTO vanilla.silvermoon_policy (guid, data, updated_at) VALUES ($1, $2, now()) \
                 ON CONFLICT (guid) DO UPDATE SET data = EXCLUDED.data, updated_at = now()",
            )
            .bind(guid)
            .bind(data)
            .execute(&pool)
            .await
            {
                tracing::error!(?err, guid, "could not save Silvermoon policy");
            }
        });
    }

    /// Sends the whole policy to the player's addon as `"SMPOL"` pieces.
    /// upstream: `SilvermoonSendPolicyPanel`.
    pub(crate) fn send_silvermoon_policy_panel(&mut self, player: ObjectGuid) {
        let pieces = self.silvermoon_policy(player).panel_pieces();
        for piece in pieces {
            self.send_player_addon(player, "SMPOL", &piece);
        }
    }

    /// Applies item rules for every human on this map, each at most every 10 s, and forgets the
    /// policies of players who left. upstream: `SilvermoonApplyItemRules` (called for your own
    /// characters every 10 s).
    pub(crate) fn apply_silvermoon_item_rules(&mut self) {
        let now = Instant::now();
        let humans: Vec<ObjectGuid> = self.sim.sessions.keys().copied().collect();
        let mirror = &mut self.sim.bot_mirror;
        mirror.policies.retain(|guid, _| humans.contains(guid));
        mirror
            .policy_rules_at
            .retain(|guid, _| humans.contains(guid));
        for player in humans {
            let due = self
                .sim
                .bot_mirror
                .policy_rules_at
                .get(&player)
                .is_none_or(|at| now.duration_since(*at) >= ITEM_RULES_EVERY);
            if !due {
                continue;
            }
            self.sim.bot_mirror.policy_rules_at.insert(player, now);
            self.apply_item_rules_for(player);
        }
    }

    /// Bag stacks of `entry` (not worn, not in the bank), as `(bag, slot)`.
    fn rule_stacks(&self, player: ObjectGuid, entry: u32) -> Vec<(u8, u8, ObjectGuid)> {
        let Some(Entity::Player(p)) = self.sim.map.get(player) else {
            return Vec::new();
        };
        p.items
            .iter()
            .filter(|item| {
                item.entry == entry
                    && !(item.bag == crate::inventory::BUILTIN_BAG
                        && item.slot <= crate::inventory::LAST_EQUIPMENT_SLOT)
                    && !super::item_helpers::is_bank_slot(item.bag, item.slot)
            })
            .map(|item| (item.bag, item.slot, item.guid))
            .collect()
    }

    /// One character's rule pass: destroy rules empty their stacks, "once" rules whose item is gone
    /// (or just destroyed) end, and sell rules sell to a vendor in interaction range when not in
    /// combat.
    fn apply_item_rules_for(&mut self, player: ObjectGuid) {
        let Some(Entity::Player(p)) = self.sim.map.get(player) else {
            return;
        };
        if p.is_dead() {
            return;
        }
        let in_combat = p.unit_flags & super::UNIT_FLAG_IN_COMBAT != 0;
        let rules: Vec<(u32, crate::silvermoon_policy::ItemRule)> = self
            .silvermoon_policy(player)
            .items
            .iter()
            .map(|(id, rule)| (*id, *rule))
            .collect();
        if rules.is_empty() {
            return;
        }
        let mut ended = Vec::new();
        let mut to_sell = Vec::new();
        for (entry, rule) in rules {
            let stacks = self.rule_stacks(player, entry);
            if rule.action == ItemAction::Destroy && !stacks.is_empty() {
                for (bag, slot, _) in stacks.iter().take(MAX_STACKS_PER_PASS) {
                    // amount 0 destroys the whole stack.
                    self.destroy_item(player, *bag, *slot, 0);
                }
                tracing::info!(
                    ?player,
                    entry,
                    stacks = stacks.len(),
                    "Silvermoon: destroyed (item rule)"
                );
            }
            if !rule.always && (stacks.is_empty() || rule.action == ItemAction::Destroy) {
                ended.push(entry);
            }
            if rule.action == ItemAction::Sell && !stacks.is_empty() {
                to_sell.push(stacks);
            }
        }
        if !ended.is_empty() {
            let policy = self.silvermoon_policy(player);
            for entry in &ended {
                policy.items.remove(entry);
            }
            self.save_silvermoon_policy(player);
            self.send_silvermoon_policy_panel(player);
        }
        if to_sell.is_empty() || in_combat {
            return;
        }
        // upstream 1.7.8: "whenever a vendor is in reach and something with a sell rule is in the
        // bags, it's sold".
        let Some(vendor) = self.bot_nearest_npc_with_flag(player, super::npcflag::VENDOR) else {
            return;
        };
        for (_, _, item) in to_sell.into_iter().flatten().take(MAX_STACKS_PER_PASS) {
            // amount 0 = the whole stack.
            self.sell_item(player, vendor, item, 0);
        }
    }

    /// `.bot pol` for the player's own character: every policy command updates and saves the policy
    /// and sends the new state back; `show` and `log` (sent after login) send it unchanged.
    /// Returns the rotation now stored when the command changed it, for the bot host.
    pub(crate) fn silvermoon_policy_command(
        &mut self,
        player: ObjectGuid,
        param: &str,
    ) -> Option<Vec<(String, u16)>> {
        use crate::silvermoon_policy::{PolicyChange, apply_command};
        let change = apply_command(self.silvermoon_policy(player), param);
        let rotation = match change {
            PolicyChange::Unhandled => None,
            PolicyChange::Changed(_) => {
                self.save_silvermoon_policy(player);
                None
            }
            PolicyChange::Rotation(_) => {
                self.save_silvermoon_policy(player);
                Some(self.silvermoon_policy(player).rotation.clone())
            }
        };
        self.send_silvermoon_policy_panel(player);
        rotation
    }
}
