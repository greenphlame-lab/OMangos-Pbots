//! Player persistence — DB load/save for a [`Player`](crate::entities::Player), split by subsystem.
//!
//! `load` (the character-load orchestrator) plus per-subsystem load/save modules. Re-exported flat
//! from [`entities`](crate::entities) so every `entities::save_*` / `entities::load_*` path is
//! preserved regardless of the internal module layout.

mod auras;
mod cooldowns;
mod fields;
mod instances;
mod items;
mod load;
mod quests;
mod reputation;
mod skill_training;
mod skills;
mod spells;

pub use auras::{delete_aura, load_stored_auras, save_aura, save_aura_remaining};
pub use cooldowns::{load_cooldowns, save_cooldowns};
pub use fields::{
    CharacterStats, add_at_login_flag, add_at_login_flag_for_all, clear_at_login_flag,
    level_up_data, load_bg_entry_point, save_action_bar, save_ammo_id, save_bank_bag_slots,
    save_bg_entry_point, save_cinematic_shown, save_death_expire, save_death_state, save_drunk,
    save_explored_zones, save_home, save_money, save_offline_position, save_played, save_position,
    save_progress, save_rest, save_stats, save_talent_reset, save_taxi_path, save_taximask,
    stats_snapshot_wanted,
};
pub use instances::{load_entered_instances, save_entered_instances};
pub use items::{
    load_active_gameobject_entries, load_custom_anim_gameobject_entries, load_gameobjects,
    load_trap_trigger_on,
};
pub use load::load;
pub use quests::{
    delete_all_quests, delete_quest, reward_quest, reward_repeatable_quest, save_quest,
};
pub use reputation::{save_reputation, save_reputation_flags, save_watched_faction};
pub use skill_training::{
    LoginSkillTraining, persist_login_skill_training, train_login_spells,
    train_spells_by_loaded_skills,
};
pub(crate) use skill_training::{
    book_rank_replaced_by, book_rank_superseding, prev_rank_owned_by_an_unknown_talent,
};
pub use skills::{delete_skill, normalize_loaded_skills, save_skill};
pub use spells::{delete_spell, save_spell, set_spell_active};
