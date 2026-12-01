//! `impl_world_view!` — generates the live state-read accessors shared by the
//! types that hold a [`World`](playerbot_world::World) handle plus the bot's own
//! unit handle (`TickContext`, `BotState`).
//!
//! Both types read the bot's own and its group/zone context live off the seam
//! (the bot ticks in-map, so every read is current — there is no cached
//! snapshot). The accessors are trivial forwarders to `World::unit_*` /
//! `World::bot_*`; the macro keeps the two parallel inherent impls in one place
//! rather than duplicating ~50 one-line methods per type.
//!
//! Invoke as `impl_world_view!(Type<'_>, interface_field, handle_field)`, where
//! `interface_field: impl Deref<Target = dyn World>` and `handle_field:
//! UnitHandle`.

/// Generate the `self_*` / `bot_*` live accessors for a `World`-holding type.
macro_rules! impl_world_view {
    ($ty:ty, $world:ident, $me:ident) => {
        impl<W: playerbot_world::World> $ty {
            // ── Bot's own unit state (live) ────────────────────────────
            pub fn self_health(&self) -> u32 {
                self.$world.unit_health(self.$me)
            }
            pub fn self_max_health(&self) -> u32 {
                self.$world.unit_max_health(self.$me)
            }
            pub fn self_mana(&self) -> u32 {
                self.$world.unit_mana(self.$me)
            }
            pub fn self_max_mana(&self) -> u32 {
                self.$world.unit_max_mana(self.$me)
            }
            pub fn self_power_type(&self) -> u8 {
                self.$world.unit_power_type(self.$me)
            }
            pub fn self_class_id(&self) -> u8 {
                self.$world.unit_class(self.$me)
            }
            pub fn self_race_id(&self) -> u8 {
                self.$world.unit_race(self.$me)
            }
            pub fn self_level(&self) -> u8 {
                self.$world.unit_level(self.$me)
            }
            pub fn self_team(&self) -> u8 {
                self.$world.unit_team(self.$me)
            }
            pub fn self_role(&self) -> u8 {
                self.$world.unit_role(self.$me)
            }
            pub fn self_combo_points(&self) -> u8 {
                self.$world.unit_combo_points(self.$me)
            }
            pub fn self_shapeshift_form(&self) -> u8 {
                self.$world.unit_shapeshift_form(self.$me)
            }
            pub fn self_pos(&self) -> playerbot_world::BotPosition {
                self.$world.unit_position(self.$me)
            }
            pub fn self_is_alive(&self) -> bool {
                self.$world.unit_is_alive(self.$me)
            }
            pub fn self_is_ghost(&self) -> bool {
                self.$world.unit_is_ghost(self.$me)
            }
            pub fn self_on_taxi(&self) -> bool {
                self.$world.unit_on_taxi(self.$me)
            }
            pub fn self_in_combat(&self) -> bool {
                self.$world.unit_in_combat(self.$me)
            }
            pub fn self_is_casting(&self) -> bool {
                self.$world.unit_is_casting(self.$me)
            }
            pub fn self_is_moving(&self) -> bool {
                self.$world.unit_is_moving(self.$me)
            }
            pub fn self_is_channeling(&self) -> bool {
                self.$world.unit_is_channeling(self.$me)
            }
            pub fn self_casting_spell_id(&self) -> u32 {
                self.$world.unit_casting_spell_id(self.$me)
            }
            pub fn self_casting_progress(&self) -> f32 {
                self.$world.unit_casting_progress(self.$me)
            }
            pub fn self_current_target(&self) -> playerbot_world::UnitHandle {
                self.$world.unit_current_target(self.$me)
            }
            pub fn self_aura_state_mask(&self) -> u32 {
                self.$world.unit_aura_state_mask(self.$me)
            }
            pub fn self_npc_entry(&self) -> u32 {
                self.$world.unit_npc_entry(self.$me)
            }
            pub fn self_is_mounted(&self) -> bool {
                self.$world.unit_is_mounted(self.$me)
            }
            pub fn self_creature_type(&self) -> u8 {
                self.$world.unit_creature_type(self.$me)
            }
            pub fn self_hp_pct(&self) -> f32 {
                self.$world.unit_hp_pct(self.$me)
            }
            pub fn self_mana_pct(&self) -> f32 {
                self.$world.unit_mana_pct(self.$me)
            }

            // ── Group / zone context (live) ────────────────────────────
            pub fn group_members(&self) -> playerbot_world::UnitList {
                self.$world.bot_group_members()
            }
            pub fn group_size(&self) -> u8 {
                self.$world.bot_group_size()
            }
            /// Whether a real (sessioned, non-bot) human player is within `range` yards (3D).
            /// Drives the AI LOD by actual proximity, so a bot-only party is not "human nearby".
            pub fn human_player_nearby(&self, range: f32) -> bool {
                self.$world.bot_human_player_nearby(range)
            }
            pub fn zone_id(&self) -> u32 {
                self.$world.bot_zone_id()
            }
            pub fn area_id(&self) -> u32 {
                self.$world.bot_area_id()
            }
            pub fn instance_id(&self) -> u32 {
                self.$world.bot_instance_id()
            }
            pub fn subgroup(&self) -> u8 {
                self.$world.bot_subgroup()
            }
            pub fn is_overworld(&self) -> bool {
                self.$world.bot_is_overworld()
            }
            pub fn just_leveled(&self) -> u8 {
                self.$world.bot_just_leveled()
            }
            pub fn in_instance(&self) -> bool {
                self.$world.bot_in_instance()
            }
            /// True when the bot itself is in combat.
            pub fn in_combat(&self) -> bool {
                self.$world.unit_in_combat(self.$me)
            }
            /// Unit wearing raid-target `icon` (0..8), 0 if unset.
            pub fn raid_target_icon(&self, icon: u8) -> playerbot_world::UnitHandle {
                self.$world.bot_raid_target_icon(icon)
            }
        }
    };
}

pub(crate) use impl_world_view;
