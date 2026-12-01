//! The smallest possible plugin: a hand-written `Guest` impl exported through the SDK.
//!
//! Its job is to prove the cross-crate export path end to end — the SDK owns
//! `wit_bindgen::generate!`, and this crate (depending only on the SDK, not wit-bindgen) exports
//! its `Guest` impl via the SDK's published `export_plugin!` macro and compiles to a wasm
//! component. Once the `#[plugin]` attribute macro lands, real plugins write a `Script` impl
//! instead of this boilerplate; this stays as the minimal export smoke test.

use mangos_plugin_sdk::guest::{
    AddonChannel, AuctionAction, ChatKind, DeathCause, DuelEndType, GossipSource, Guest,
    HonorSource, Installer, MoneySource, Player, PluginMetadata, QuestStatusChange,
    ReputationSource, ResurrectMethod, SkillSource, TradeStage, XpSource,
};

struct Smoke;

impl Guest for Smoke {
    fn init() {}

    fn metadata() -> PluginMetadata {
        PluginMetadata {
            name: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            description: option_env!("CARGO_PKG_DESCRIPTION")
                .unwrap_or("")
                .to_string(),
        }
    }

    fn on_install(_installer: &Installer, _from_version: Option<String>) -> Result<(), String> {
        Ok(())
    }

    fn on_uninstall(_installer: &Installer) -> Result<(), String> {
        Ok(())
    }

    fn on_player_login(_player: &Player) -> bool {
        true
    }

    fn on_logout(_player: &Player) {}

    fn on_level_change(_player: &Player, _old_level: u32) {}

    fn on_text_emote(_player: &Player, _text_emote: u32, _emote: u32, _target: u64) {}

    fn on_update_zone(_player: &Player, _new_zone: u32) {}

    fn on_kill_creature(_player: &Player, _creature_entry: u32, _creature_guid: u64) {}

    fn on_kill_player(_player: &Player, _killed_guid: u64) {}

    fn on_enter_combat(_player: &Player, _enemy_guid: u64) {}

    fn on_leave_combat(_player: &Player) {}

    fn on_resurrect(_player: &Player) {}

    fn on_repop(_player: &Player) {}

    fn on_map_player_enter(_player: &Player) {}

    fn on_map_player_leave(_player: &Player) {}

    fn on_save(_player: &Player) {}

    fn on_loot_item(_player: &Player, _item: u32, _count: u32) {}

    fn on_loot_money(_player: &Player, _amount: u32) {}

    fn on_equip(_player: &Player, _item: u32, _bag: u32, _slot: u32) {}

    fn on_quest_abandon(_player: &Player, _quest: u32) {}

    fn on_quest_status_changed(_player: &Player, _quest: u32, _change: QuestStatusChange) {}

    fn on_duel_request(_player: &Player, _challenger: u64) {}

    fn on_duel_start(_player: &Player, _opponent: u64) {}

    fn on_duel_end(_player: &Player, _opponent: u64, _kind: DuelEndType) {}

    fn on_discover_area(_player: &Player, _area: u32) {}

    fn on_whisper(_player: &Player, _receiver: String, _message: String) -> bool {
        true
    }

    fn on_group_chat(_player: &Player, _raid: bool, _message: String) -> bool {
        true
    }

    fn on_guild_chat(_player: &Player, _officer: bool, _message: String) -> bool {
        true
    }

    fn on_channel_chat(_player: &Player, _channel: String, _message: String) -> bool {
        true
    }

    fn on_first_login(_player: &Player) {}

    fn on_can_use_item(_player: &Player, _item: u32) -> bool {
        true
    }

    fn on_reputation_change(_player: &Player, _faction: u32, _standing: i32) {}

    fn on_skill_change(_player: &Player, _skill: u32, _value: u32) {}

    fn on_talents_change(_player: &Player, _spell: u32, _rank: u32) {}

    fn on_talents_reset(_player: &Player, _cost: u32) {}

    fn on_money_change(_player: &Player, _amount: u32) {}

    fn on_chat(_player: &Player, _kind: ChatKind, _message: String) -> bool {
        true
    }

    fn on_send_mail(_player: &Player, _receiver: String, _money: u32) {}

    fn on_trade_init(_player: &Player, _partner: u64) {}

    fn on_trade_accept(_player: &Player, _partner: u64) {}

    fn on_creature_death(_guid: u64, _killer: u64) {}

    fn on_creature_enter_combat(_guid: u64, _target: u64) {}

    fn on_creature_leave_combat(_guid: u64) {}

    fn on_creature_spawn(_guid: u64) {}

    fn on_creature_target_died(_guid: u64, _victim: u64) {}

    fn on_creature_reset(_guid: u64) {}

    fn on_creature_reach_home(_guid: u64) {}

    fn on_creature_just_summoned(_summon: u64, _summon_entry: u32) {}

    fn on_creature_summoned_despawn(_summon: u64, _summon_entry: u32) {}

    fn on_creature_summoned_died(_summon: u64, _summon_entry: u32) {}

    fn on_creature_reach_wp(_guid: u64, _point: u32) {}

    fn on_creature_receive_emote(_guid: u64, _player: u64, _text_emote: u32) {}

    fn on_creature_quest_accept(_guid: u64, _player: u64, _quest: u32) {}

    fn on_creature_quest_reward(_guid: u64, _player: u64, _quest: u32) {}

    fn on_creature_damage_taken(_guid: u64, _attacker: u64, _damage: u32) {}

    fn on_creature_corpse_removed(_guid: u64) {}

    fn on_creature_spell_hit_target(_guid: u64, _target: u64, _spell: u32) {}

    fn on_creature_hit_by_spell(_guid: u64, _caster: u64, _spell: u32) {}

    fn on_creature_dummy_effect(_guid: u64, _caster: u64, _spell: u32, _effect_index: u32) {}

    fn on_creature_summoned(_guid: u64, _summoner: u64) {}

    fn on_creature_dialog_status(_guid: u64, _player: u64, _status: u8) {}

    fn on_creature_remove(_guid: u64) {}

    fn on_creature_ai_update(_guid: u64, _diff: u32) {}

    fn on_gameobject_use(_guid: u64, _user: u64) {}

    fn on_gameobject_spawn(_guid: u64) {}

    fn on_gameobject_quest_accept(_guid: u64, _player: u64, _quest: u32) {}

    fn on_gameobject_dialog_status(_guid: u64, _player: u64, _status: u8) {}

    fn on_item_use(_item: u64, _user: u64) {}

    fn on_cast_spell(_caster: u64, _spell: u32) {}

    fn on_hit_spell(_caster: u64, _target: u64, _spell: u32) {}

    fn on_aura_application_spell(_caster: u64, _target: u64, _spell: u32) {}

    fn on_periodic_tick_spell(_holder: u64, _caster: u64, _spell: u32) {}

    fn on_proc_spell(_proccer: u64, _target: u64, _spell: u32) {}

    fn on_effect_hit_target_spell(_caster: u64, _target: u64, _spell: u32, _effect_index: u32) {}

    fn on_item_equip(_item: u64, _player: u64, _slot: u32) {}

    fn on_item_unequip(_item: u64, _player: u64, _slot: u32) {}

    fn on_item_expire(_item: u64, _owner: u64) {}

    fn on_item_remove(_item: u64, _owner: u64) {}

    fn on_spell_cast(_player: &Player, _spell: u32) {}

    // The amount-modifying hooks return the amount they were given: this plugin exists to prove the
    // export path, not to change gameplay, and the identity return is what "no effect" means.
    fn on_give_xp(_player: &Player, amount: u32, _source: XpSource) -> u32 {
        amount
    }

    fn on_modify_money(_player: &Player, amount: u32, _source: MoneySource) -> u32 {
        amount
    }

    fn on_modify_skill_gain(_player: &Player, _skill: u32, gain: u32, _source: SkillSource) -> u32 {
        gain
    }

    fn on_modify_reputation(
        _player: &Player,
        _faction: u32,
        delta: i32,
        _source: ReputationSource,
    ) -> i32 {
        delta
    }

    fn on_modify_honor(_player: &Player, honor: f32, _source: HonorSource) -> f32 {
        honor
    }

    fn on_death(_player: &Player, _killer: u64, _killer_name: String, _cause: DeathCause) {}

    // The gates default to allowing, so the smoke plugin changes no rule either.
    fn on_can_trade(_player: &Player, _partner: u64, _stage: TradeStage) -> bool {
        true
    }

    fn on_can_send_mail(
        _player: &Player,
        _receiver: String,
        _receiver_guid: u64,
        _money: u32,
        _item: u32,
    ) -> bool {
        true
    }

    fn on_can_take_mail_item(_player: &Player, _sender_guid: u64, _item: u32) -> bool {
        true
    }

    fn on_can_auction(_player: &Player, _action: AuctionAction) -> bool {
        true
    }

    fn on_can_resurrect(_player: &Player, _method: ResurrectMethod) -> bool {
        true
    }

    fn on_addon_message(
        _player: &Player,
        _prefix: String,
        _body: String,
        _channel: AddonChannel,
    ) -> bool {
        true
    }

    fn on_environmental_death(_player: &Player) {}

    fn on_world_update(_diff: u32) {}

    fn on_map_create(_map: u32, _instance: u32) {}

    fn on_map_destroy(_map: u32, _instance: u32) {}

    fn on_character_create(
        _guid: u64,
        _account: u32,
        _name: String,
        _race: u8,
        _class: u8,
        _gender: u8,
    ) {
    }

    fn on_character_delete(_guid: u64, _account: u32) {}

    fn on_config_load(_reload: bool) {}

    fn on_world_startup() {}

    fn on_world_shutdown() {}

    fn on_bg_start(_map: u32, _instance: u32) {}

    fn on_bg_end(_map: u32, _instance: u32, _winner: u8) {}

    fn on_weather_change(_zone: u32, _weather_type: u32, _grade: f32) {}

    fn on_game_event_start(_event: u32) {}

    fn on_game_event_stop(_event: u32) {}

    fn on_area_trigger(_player: u64, _trigger: u32) {}

    fn on_guild_create(_guild: u32, _leader: u64, _name: String) {}

    fn on_guild_add_member(_guild: u32, _player: u64) {}

    fn on_guild_remove_member(_guild: u32, _player: u64) {}

    fn on_guild_disband(_guild: u32) {}

    fn on_group_create(_group: u32, _leader: u64) {}

    fn on_group_member_add(_group: u32, _player: u64) {}

    fn on_group_member_remove(_group: u32, _player: u64) {}

    fn on_group_disband(_group: u32) {}

    fn on_auction_add(_auction: u32, _owner: u64, _item: u32, _start_bid: u32, _buyout: u32) {}

    fn on_auction_remove(_auction: u32, _owner: u64, _item: u32) {}

    fn on_auction_successful(_auction: u32, _owner: u64, _bidder: u64, _item: u32, _price: u32) {}

    fn on_auction_expire(_auction: u32, _owner: u64, _item: u32) {}

    fn on_killed_by_creature(_player: &Player, _creature_entry: u32, _creature_guid: u64) {}

    fn on_command(_player: &Player, _verb: String, _args: String) -> bool {
        false
    }

    fn on_learn_spell(_player: &Player, _spell: u32) -> bool {
        true
    }

    fn on_gossip_hello(_player: &Player, _source: GossipSource) {}

    fn on_gossip_select(
        _player: &Player,
        _source: GossipSource,
        _sender: u32,
        _action: u32,
        _code: Option<String>,
    ) {
    }
}

mangos_plugin_sdk::export_plugin!(Smoke);
