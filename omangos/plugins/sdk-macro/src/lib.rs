//! The `#[plugin]` attribute macro for `mangos-plugin-sdk`.
//!
//! Applied to an `impl Script for MyPlugin` block, it generates everything the wasm component
//! needs: a `thread_local` plugin singleton, the `Guest` export shim that builds the right
//! context and forwards each event into the `Script` method, an `init()` that registers the
//! implemented events, and the `export_plugin!` call. Authors write only the `Script` impl —
//! implementing a method *is* registering for its event.
//!
//! Commands are name-keyed: a method tagged `#[command("verb")]` inside the block (it is *not* a
//! `Script` trait method) is split out into an inherent impl, registered as an exclusive route,
//! and dispatched by `on_command`. Keyed gossip routes are declared via attribute args —
//! `#[plugin(creature_gossip = 1234, player_gossip = 5)]` — with either a literal id (attaching to
//! an existing NPC/menu) or `owned("name")` to bind to the id the installer allocated under that
//! logical name (e.g. via `define_creature_template`), resolved at load time via `lookup-id`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::parse::Parser as _;
use syn::punctuated::Punctuated;
use syn::{Expr, ImplItem, ItemImpl, Lit, LitStr, MetaNameValue, Token, parse_macro_input};

/// A keyed-gossip id: either a literal entry/menu id (an existing NPC/menu) or an installer-allocated
/// owned id, resolved at runtime by the logical name it was defined under.
enum GossipKey {
    Literal(u32),
    Owned(String),
}

/// The keyed gossip ids a plugin owns, from the `#[plugin(...)]` attribute args.
#[derive(Default)]
struct PluginArgs {
    creature_gossip: Option<GossipKey>,
    player_gossip: Option<GossipKey>,
    /// The creature entry the plugin's `on_creature_*` event methods bind to.
    creature: Option<GossipKey>,
    /// The gameobject entry the plugin's `on_gameobject_*` event methods bind to.
    gameobject: Option<GossipKey>,
    /// The item entry the plugin's `on_item_*` event methods bind to.
    item: Option<GossipKey>,
    /// The spell id the plugin's `on_*_spell` event methods bind to.
    spell: Option<GossipKey>,
}

/// Parses `#[plugin(creature_gossip = 123, player_gossip = owned("name"))]`. A literal binds to an
/// existing entry/menu; `owned("name")` binds to the id the installer allocated under `"name"`
/// (e.g. via `define_creature_template`), resolved at load time.
fn parse_plugin_args(attr: TokenStream) -> syn::Result<PluginArgs> {
    let mut args = PluginArgs::default();
    if attr.is_empty() {
        return Ok(args);
    }
    let pairs = Punctuated::<MetaNameValue, Token![,]>::parse_terminated.parse(attr)?;
    for nv in pairs {
        let key = nv.path.require_ident()?.to_string();
        let id = gossip_key(&nv.value)?;
        match key.as_str() {
            "creature_gossip" => args.creature_gossip = Some(id),
            "player_gossip" => args.player_gossip = Some(id),
            "creature" => args.creature = Some(id),
            "gameobject" => args.gameobject = Some(id),
            "item" => args.item = Some(id),
            "spell" => args.spell = Some(id),
            _ => {
                return Err(syn::Error::new_spanned(
                    &nv.path,
                    "unknown #[plugin] argument (expected `creature_gossip`, `player_gossip`, \
                     `creature`, `gameobject`, `item`, or `spell`)",
                ));
            }
        }
    }
    Ok(args)
}

/// Parses a gossip-key attribute value: an integer literal, or `owned("name")`.
fn gossip_key(value: &Expr) -> syn::Result<GossipKey> {
    match value {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Int(int) => Ok(GossipKey::Literal(int.base10_parse()?)),
            other => Err(syn::Error::new_spanned(
                other,
                "expected an integer entry/menu id or `owned(\"name\")`",
            )),
        },
        // `owned("name")` — a call expression with one string-literal argument.
        Expr::Call(call) if is_owned_call(&call.func) => match call.args.first() {
            Some(Expr::Lit(lit)) if call.args.len() == 1 => match &lit.lit {
                Lit::Str(name) => Ok(GossipKey::Owned(name.value())),
                other => Err(syn::Error::new_spanned(
                    other,
                    "expected a string logical name",
                )),
            },
            _ => Err(syn::Error::new_spanned(
                call,
                "owned(...) takes one string logical name, e.g. owned(\"my_npc\")",
            )),
        },
        other => Err(syn::Error::new_spanned(
            other,
            "expected an integer entry/menu id or `owned(\"name\")`",
        )),
    }
}

/// Whether `func` is the bare identifier `owned`.
fn is_owned_call(func: &Expr) -> bool {
    matches!(func, Expr::Path(path) if path.path.is_ident("owned"))
}

/// Turns an `impl Script for T` block into an exportable wasm plugin. See the crate docs.
#[proc_macro_attribute]
pub fn plugin(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = match parse_plugin_args(attr) {
        Ok(args) => args,
        Err(err) => return err.to_compile_error().into(),
    };

    let mut input = parse_macro_input!(item as ItemImpl);
    let self_ty = input.self_ty.clone();

    // Split the block: `Script` trait methods stay; `#[command("verb")]` methods move to an
    // inherent impl and become keyed command routes.
    let mut implemented = std::collections::HashSet::new();
    let mut command_methods = Vec::new();
    let mut commands: Vec<(LitStr, syn::Ident)> = Vec::new();
    let mut trait_items = Vec::new();
    for it in std::mem::take(&mut input.items) {
        match it {
            ImplItem::Fn(mut f) => {
                if let Some(pos) = f.attrs.iter().position(|a| a.path().is_ident("command")) {
                    let attr = f.attrs.remove(pos);
                    let verb = match attr.parse_args::<LitStr>() {
                        Ok(v) => v,
                        Err(err) => return err.to_compile_error().into(),
                    };
                    commands.push((verb, f.sig.ident.clone()));
                    command_methods.push(f);
                } else {
                    implemented.insert(f.sig.ident.to_string());
                    trait_items.push(ImplItem::Fn(f));
                }
            }
            other => trait_items.push(other),
        }
    }
    input.items = trait_items;

    // Fully-qualified binding paths, kept short for the generated code below.
    let game = quote! { mangos_plugin_sdk::mangos::scripting::game_types };
    let host = quote! { mangos_plugin_sdk::mangos::scripting::host };
    let lifecycle = quote! { mangos_plugin_sdk::mangos::scripting::lifecycle };

    // init(): register the implemented broadcast player-events and every command verb.
    let mut regs: Vec<TokenStream2> = Vec::new();
    if implemented.contains("on_login") {
        regs.push(quote! {
            #host::register(&#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLogin));
        });
    }
    if implemented.contains("on_logout") {
        regs.push(quote! {
            #host::register(&#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLogout));
        });
    }
    if implemented.contains("on_level_change") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLevelChange),
            );
        });
    }
    if implemented.contains("on_text_emote") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnTextEmote),
            );
        });
    }
    if implemented.contains("on_update_zone") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnUpdateZone),
            );
        });
    }
    if implemented.contains("on_kill_creature") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnKillCreature),
            );
        });
    }
    if implemented.contains("on_kill_player") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnKillPlayer),
            );
        });
    }
    if implemented.contains("on_killed_by_creature") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnKilledByCreature),
            );
        });
    }
    if implemented.contains("on_enter_combat") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnEnterCombat),
            );
        });
    }
    if implemented.contains("on_leave_combat") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLeaveCombat),
            );
        });
    }
    if implemented.contains("on_resurrect") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnResurrect),
            );
        });
    }
    if implemented.contains("on_repop") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnRepop),
            );
        });
    }
    if implemented.contains("on_map_player_enter") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnMapPlayerEnter),
            );
        });
    }
    if implemented.contains("on_map_player_leave") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnMapPlayerLeave),
            );
        });
    }
    if implemented.contains("on_save") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnSave),
            );
        });
    }
    if implemented.contains("on_loot_item") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLootItem),
            );
        });
    }
    if implemented.contains("on_loot_money") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLootMoney),
            );
        });
    }
    if implemented.contains("on_equip") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnEquip),
            );
        });
    }
    if implemented.contains("on_quest_abandon") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnQuestAbandon),
            );
        });
    }
    if implemented.contains("on_quest_status_changed") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnQuestStatusChanged),
            );
        });
    }
    if implemented.contains("on_duel_request") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnDuelRequest),
            );
        });
    }
    if implemented.contains("on_duel_start") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnDuelStart),
            );
        });
    }
    if implemented.contains("on_duel_end") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnDuelEnd),
            );
        });
    }
    if implemented.contains("on_discover_area") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnDiscoverArea),
            );
        });
    }
    if implemented.contains("on_whisper") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnWhisper),
            );
        });
    }
    if implemented.contains("on_group_chat") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnGroupChat),
            );
        });
    }
    if implemented.contains("on_guild_chat") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnGuildChat),
            );
        });
    }
    if implemented.contains("on_channel_chat") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnChannelChat),
            );
        });
    }
    if implemented.contains("on_first_login") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnFirstLogin),
            );
        });
    }
    if implemented.contains("on_can_use_item") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnCanUseItem),
            );
        });
    }
    if implemented.contains("on_reputation_change") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnReputationChange),
            );
        });
    }
    if implemented.contains("on_skill_change") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnSkillChange),
            );
        });
    }
    if implemented.contains("on_talents_change") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnTalentsChange),
            );
        });
    }
    if implemented.contains("on_talents_reset") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnTalentsReset),
            );
        });
    }
    if implemented.contains("on_money_change") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnMoneyChange),
            );
        });
    }
    if implemented.contains("on_chat") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnChat),
            );
        });
    }
    if implemented.contains("on_send_mail") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnSendMail),
            );
        });
    }
    if implemented.contains("on_trade_init") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnTradeInit),
            );
        });
    }
    if implemented.contains("on_trade_accept") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnTradeAccept),
            );
        });
    }
    if implemented.contains("on_spell_cast") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnSpellCast),
            );
        });
    }
    if implemented.contains("on_give_xp") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnGiveXp),
            );
        });
    }
    if implemented.contains("on_modify_money") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnModifyMoney),
            );
        });
    }
    if implemented.contains("on_modify_skill_gain") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnModifySkillGain),
            );
        });
    }
    if implemented.contains("on_modify_reputation") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnModifyReputation),
            );
        });
    }
    if implemented.contains("on_modify_honor") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnModifyHonor),
            );
        });
    }
    if implemented.contains("on_death") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnDeath),
            );
        });
    }
    if implemented.contains("on_can_trade") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnCanTrade),
            );
        });
    }
    if implemented.contains("on_can_send_mail") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnCanSendMail),
            );
        });
    }
    if implemented.contains("on_can_take_mail_item") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnCanTakeMailItem),
            );
        });
    }
    if implemented.contains("on_can_auction") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnCanAuction),
            );
        });
    }
    if implemented.contains("on_can_resurrect") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnCanResurrect),
            );
        });
    }
    if implemented.contains("on_addon_message") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnAddonMessage),
            );
        });
    }
    if implemented.contains("on_environmental_death") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnEnvironmentalDeath),
            );
        });
    }
    if implemented.contains("on_world_update") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnWorldUpdate),
            );
        });
    }
    if implemented.contains("on_map_create") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnMapCreate),
            );
        });
    }
    if implemented.contains("on_map_destroy") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnMapDestroy),
            );
        });
    }
    if implemented.contains("on_character_create") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnCharacterCreate),
            );
        });
    }
    if implemented.contains("on_character_delete") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnCharacterDelete),
            );
        });
    }
    if implemented.contains("on_config_load") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnConfigLoad),
            );
        });
    }
    if implemented.contains("on_world_startup") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnWorldStartup),
            );
        });
    }
    if implemented.contains("on_world_shutdown") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnWorldShutdown),
            );
        });
    }
    if implemented.contains("on_auction_add") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnAuctionAdd),
            );
        });
    }
    if implemented.contains("on_auction_remove") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnAuctionRemove),
            );
        });
    }
    if implemented.contains("on_auction_successful") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnAuctionSuccessful),
            );
        });
    }
    if implemented.contains("on_auction_expire") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnAuctionExpire),
            );
        });
    }
    if implemented.contains("on_bg_start") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnBgStart),
            );
        });
    }
    if implemented.contains("on_bg_end") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::ServerEvent(#game::ServerEventKind::OnBgEnd),
            );
        });
    }
    for (method, variant) in [
        ("on_weather_change", quote! { OnWeatherChange }),
        ("on_game_event_start", quote! { OnGameEventStart }),
        ("on_game_event_stop", quote! { OnGameEventStop }),
        ("on_area_trigger", quote! { OnAreaTrigger }),
        ("on_guild_create", quote! { OnGuildCreate }),
        ("on_guild_add_member", quote! { OnGuildAddMember }),
        ("on_guild_remove_member", quote! { OnGuildRemoveMember }),
        ("on_guild_disband", quote! { OnGuildDisband }),
        ("on_group_create", quote! { OnGroupCreate }),
        ("on_group_member_add", quote! { OnGroupMemberAdd }),
        ("on_group_member_remove", quote! { OnGroupMemberRemove }),
        ("on_group_disband", quote! { OnGroupDisband }),
    ] {
        if implemented.contains(method) {
            regs.push(quote! {
                #host::register(&#game::Registration::ServerEvent(#game::ServerEventKind::#variant));
            });
        }
    }
    if implemented.contains("on_learn_spell") {
        regs.push(quote! {
            #host::register(
                &#game::Registration::PlayerEvent(#game::PlayerEventKind::OnLearnSpell),
            );
        });
    }
    for (verb, _) in &commands {
        regs.push(quote! {
            #host::register(&#game::Registration::Command(::std::string::String::from(#verb)));
        });
    }
    if let Some(key) = &args.creature_gossip {
        regs.push(match key {
            GossipKey::Literal(entry) => quote! {
                #host::register(&#game::Registration::CreatureGossip(#entry));
            },
            // The installer-allocated entry is resolved at load time by its logical name.
            GossipKey::Owned(name) => quote! {
                if let ::core::option::Option::Some(entry) =
                    #host::lookup_id(#lifecycle::IdKind::CreatureEntry, #name)
                {
                    #host::register(&#game::Registration::CreatureGossip(entry));
                }
            },
        });
    }
    if let Some(key) = &args.player_gossip {
        regs.push(match key {
            GossipKey::Literal(menu) => quote! {
                #host::register(&#game::Registration::PlayerGossip(#menu));
            },
            GossipKey::Owned(name) => quote! {
                if let ::core::option::Option::Some(menu) =
                    #host::lookup_id(#lifecycle::IdKind::GossipMenu, #name)
                {
                    #host::register(&#game::Registration::PlayerGossip(menu));
                }
            },
        });
    }
    // Keyed creature events: each implemented `on_creature_*` method registers its kind against the
    // bound `creature = <entry>` (literal or installer-owned).
    if let Some(key) = &args.creature {
        let mut creature_kinds: Vec<proc_macro2::TokenStream> = Vec::new();
        if implemented.contains("on_creature_death") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnDeath });
        }
        if implemented.contains("on_creature_enter_combat") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnEnterCombat });
        }
        if implemented.contains("on_creature_leave_combat") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnLeaveCombat });
        }
        if implemented.contains("on_creature_spawn") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnSpawn });
        }
        if implemented.contains("on_creature_target_died") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnTargetDied });
        }
        if implemented.contains("on_creature_reset") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnReset });
        }
        if implemented.contains("on_creature_reach_home") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnReachHome });
        }
        if implemented.contains("on_creature_just_summoned") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnJustSummoned });
        }
        if implemented.contains("on_creature_summoned_despawn") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnSummonedDespawn });
        }
        if implemented.contains("on_creature_summoned_died") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnSummonedDied });
        }
        if implemented.contains("on_creature_reach_wp") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnReachWp });
        }
        if implemented.contains("on_creature_receive_emote") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnReceiveEmote });
        }
        if implemented.contains("on_creature_quest_accept") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnQuestAccept });
        }
        if implemented.contains("on_creature_quest_reward") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnQuestReward });
        }
        if implemented.contains("on_creature_damage_taken") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnDamageTaken });
        }
        if implemented.contains("on_creature_corpse_removed") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnCorpseRemoved });
        }
        if implemented.contains("on_creature_spell_hit_target") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnSpellHitTarget });
        }
        if implemented.contains("on_creature_hit_by_spell") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnHitBySpell });
        }
        if implemented.contains("on_creature_dummy_effect") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnDummyEffect });
        }
        if implemented.contains("on_creature_summoned") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnSummoned });
        }
        if implemented.contains("on_creature_dialog_status") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnDialogStatus });
        }
        if implemented.contains("on_creature_remove") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnRemove });
        }
        if implemented.contains("on_creature_ai_update") {
            creature_kinds.push(quote! { #game::CreatureEventKind::OnAiUpdate });
        }
        for kind in creature_kinds {
            regs.push(match key {
                GossipKey::Literal(entry) => quote! {
                    #host::register(&#game::Registration::CreatureEvent(#game::CreatureEventKey {
                        entry: #entry,
                        kind: #kind,
                    }));
                },
                GossipKey::Owned(name) => quote! {
                    if let ::core::option::Option::Some(entry) =
                        #host::lookup_id(#lifecycle::IdKind::CreatureEntry, #name)
                    {
                        #host::register(&#game::Registration::CreatureEvent(
                            #game::CreatureEventKey { entry, kind: #kind },
                        ));
                    }
                },
            });
        }
    }
    // Keyed gameobject events: each implemented `on_gameobject_*` method registers its kind against
    // the bound `gameobject = <entry>` (literal or installer-owned).
    if let Some(key) = &args.gameobject {
        let mut go_kinds: Vec<proc_macro2::TokenStream> = Vec::new();
        if implemented.contains("on_gameobject_use") {
            go_kinds.push(quote! { #game::GameObjectEventKind::OnUse });
        }
        if implemented.contains("on_gameobject_spawn") {
            go_kinds.push(quote! { #game::GameObjectEventKind::OnSpawn });
        }
        if implemented.contains("on_gameobject_quest_accept") {
            go_kinds.push(quote! { #game::GameObjectEventKind::OnQuestAccept });
        }
        if implemented.contains("on_gameobject_dialog_status") {
            go_kinds.push(quote! { #game::GameObjectEventKind::OnDialogStatus });
        }
        for kind in go_kinds {
            regs.push(match key {
                GossipKey::Literal(entry) => quote! {
                    #host::register(&#game::Registration::GameObjectEvent(
                        #game::GameObjectEventKey { entry: #entry, kind: #kind },
                    ));
                },
                GossipKey::Owned(name) => quote! {
                    if let ::core::option::Option::Some(entry) =
                        #host::lookup_id(#lifecycle::IdKind::GameObjectEntry, #name)
                    {
                        #host::register(&#game::Registration::GameObjectEvent(
                            #game::GameObjectEventKey { entry, kind: #kind },
                        ));
                    }
                },
            });
        }
    }
    // Keyed item events: each implemented `on_item_*` method registers its kind against the bound
    // `item = <entry>`. Only literal item entries are supported (there is no item-entry id kind for
    // installer-owned items).
    if let Some(key) = &args.item {
        let mut item_kinds: Vec<proc_macro2::TokenStream> = Vec::new();
        if implemented.contains("on_item_use") {
            item_kinds.push(quote! { #game::ItemEventKind::OnUse });
        }
        if implemented.contains("on_item_expire") {
            item_kinds.push(quote! { #game::ItemEventKind::OnExpire });
        }
        if implemented.contains("on_item_remove") {
            item_kinds.push(quote! { #game::ItemEventKind::OnRemove });
        }
        if implemented.contains("on_item_equip") {
            item_kinds.push(quote! { #game::ItemEventKind::OnEquip });
        }
        if implemented.contains("on_item_unequip") {
            item_kinds.push(quote! { #game::ItemEventKind::OnUnequip });
        }
        for kind in item_kinds {
            regs.push(match key {
                GossipKey::Literal(entry) => quote! {
                    #host::register(&#game::Registration::ItemEvent(#game::ItemEventKey {
                        entry: #entry,
                        kind: #kind,
                    }));
                },
                GossipKey::Owned(_) => quote! {
                    ::core::compile_error!(
                        "#[plugin(item = ...)] only supports a literal item entry, not owned(\"name\")"
                    );
                },
            });
        }
    }
    // Keyed spell events: each implemented `on_*_spell` method registers its kind against the bound
    // `spell = <id>`. Only literal spell ids are supported (spells are never installer-owned).
    if let Some(key) = &args.spell {
        let mut spell_kinds: Vec<proc_macro2::TokenStream> = Vec::new();
        if implemented.contains("on_cast_spell") {
            spell_kinds.push(quote! { #game::SpellEventKind::OnCast });
        }
        if implemented.contains("on_hit_spell") {
            spell_kinds.push(quote! { #game::SpellEventKind::OnHit });
        }
        if implemented.contains("on_aura_application_spell") {
            spell_kinds.push(quote! { #game::SpellEventKind::OnAuraApplication });
        }
        if implemented.contains("on_periodic_tick_spell") {
            spell_kinds.push(quote! { #game::SpellEventKind::OnPeriodicTick });
        }
        if implemented.contains("on_proc_spell") {
            spell_kinds.push(quote! { #game::SpellEventKind::OnProc });
        }
        if implemented.contains("on_effect_hit_target_spell") {
            spell_kinds.push(quote! { #game::SpellEventKind::OnEffectHitTarget });
        }
        for kind in spell_kinds {
            regs.push(match key {
                GossipKey::Literal(spell) => quote! {
                    #host::register(&#game::Registration::SpellEvent(#game::SpellEventKey {
                        spell: #spell,
                        kind: #kind,
                    }));
                },
                GossipKey::Owned(_) => quote! {
                    ::core::compile_error!(
                        "#[plugin(spell = ...)] only supports a literal spell id, not owned(\"name\")"
                    );
                },
            });
        }
    }

    let command_impl = if command_methods.is_empty() {
        quote! {}
    } else {
        quote! { impl #self_ty { #(#command_methods)* } }
    };

    // on_command: route the verb to its inherent method (the host only sends verbs we registered).
    let on_command_body = if commands.is_empty() {
        quote! {
            let _ = (player, verb, args);
            true
        }
    } else {
        let arms = commands.iter().map(|(verb, ident)| {
            quote! { #verb => __inst.#ident(&mut ctx, &args), }
        });
        quote! {
            let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
            __MANGOS_PLUGIN_INSTANCE.with(|s| {
                let mut __inst = s.borrow_mut();
                match verb.as_str() {
                    #(#arms)*
                    _ => true,
                }
            })
        }
    };

    let expanded = quote! {
        // The author's Script impl (trait methods only).
        #input

        // The #[command] methods, lifted to an inherent impl.
        #command_impl

        #[doc(hidden)]
        struct __MangosPluginShim;

        thread_local! {
            #[doc(hidden)]
            static __MANGOS_PLUGIN_INSTANCE: ::core::cell::RefCell<#self_ty> =
                ::core::cell::RefCell::new(<#self_ty as ::core::default::Default>::default());
        }

        impl mangos_plugin_sdk::guest::Guest for __MangosPluginShim {
            fn init() {
                #(#regs)*
            }

            fn metadata() -> mangos_plugin_sdk::guest::PluginMetadata {
                // Stamped from the plugin crate's Cargo metadata at compile time, so the host can
                // read identity from a component on disk without installing it.
                mangos_plugin_sdk::guest::PluginMetadata {
                    name: ::std::string::String::from(env!("CARGO_PKG_NAME")),
                    version: ::std::string::String::from(env!("CARGO_PKG_VERSION")),
                    description: ::std::string::String::from(
                        option_env!("CARGO_PKG_DESCRIPTION").unwrap_or(""),
                    ),
                }
            }

            fn on_player_login(player: &mangos_plugin_sdk::guest::Player) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_login(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                })
            }

            fn on_logout(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_logout(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_level_change(player: &mangos_plugin_sdk::guest::Player, old_level: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_level_change(
                        &mut *s.borrow_mut(), &mut ctx, old_level,
                    )
                });
            }

            fn on_text_emote(
                player: &mangos_plugin_sdk::guest::Player,
                text_emote: u32,
                emote: u32,
                target: u64,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_text_emote(
                        &mut *s.borrow_mut(), &mut ctx, text_emote, emote, target,
                    )
                });
            }

            fn on_update_zone(player: &mangos_plugin_sdk::guest::Player, new_zone: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_update_zone(
                        &mut *s.borrow_mut(), &mut ctx, new_zone,
                    )
                });
            }

            fn on_kill_creature(
                player: &mangos_plugin_sdk::guest::Player,
                creature_entry: u32,
                creature_guid: u64,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_kill_creature(
                        &mut *s.borrow_mut(), &mut ctx, creature_entry, creature_guid,
                    )
                });
            }

            fn on_kill_player(player: &mangos_plugin_sdk::guest::Player, killed_guid: u64) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_kill_player(
                        &mut *s.borrow_mut(), &mut ctx, killed_guid,
                    )
                });
            }

            fn on_enter_combat(player: &mangos_plugin_sdk::guest::Player, enemy_guid: u64) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_enter_combat(
                        &mut *s.borrow_mut(), &mut ctx, enemy_guid,
                    )
                });
            }

            fn on_leave_combat(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_leave_combat(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_resurrect(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_resurrect(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_repop(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_repop(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_map_player_enter(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_map_player_enter(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_map_player_leave(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_map_player_leave(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_save(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_save(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_loot_item(player: &mangos_plugin_sdk::guest::Player, item: u32, count: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_loot_item(
                        &mut *s.borrow_mut(), &mut ctx, item, count,
                    )
                });
            }

            fn on_loot_money(player: &mangos_plugin_sdk::guest::Player, amount: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_loot_money(
                        &mut *s.borrow_mut(), &mut ctx, amount,
                    )
                });
            }

            fn on_equip(player: &mangos_plugin_sdk::guest::Player, item: u32, bag: u32, slot: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_equip(
                        &mut *s.borrow_mut(), &mut ctx, item, bag, slot,
                    )
                });
            }

            fn on_quest_abandon(player: &mangos_plugin_sdk::guest::Player, quest: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_quest_abandon(
                        &mut *s.borrow_mut(), &mut ctx, quest,
                    )
                });
            }

            fn on_quest_status_changed(
                player: &mangos_plugin_sdk::guest::Player,
                quest: u32,
                change: mangos_plugin_sdk::guest::QuestStatusChange,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_quest_status_changed(
                        &mut *s.borrow_mut(), &mut ctx, quest, change,
                    )
                });
            }

            fn on_duel_request(player: &mangos_plugin_sdk::guest::Player, challenger: u64) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_duel_request(
                        &mut *s.borrow_mut(), &mut ctx, challenger,
                    )
                });
            }

            fn on_duel_start(player: &mangos_plugin_sdk::guest::Player, opponent: u64) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_duel_start(
                        &mut *s.borrow_mut(), &mut ctx, opponent,
                    )
                });
            }

            fn on_duel_end(
                player: &mangos_plugin_sdk::guest::Player,
                opponent: u64,
                kind: mangos_plugin_sdk::guest::DuelEndType,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_duel_end(
                        &mut *s.borrow_mut(), &mut ctx, opponent, kind,
                    )
                });
            }

            fn on_discover_area(player: &mangos_plugin_sdk::guest::Player, area: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_discover_area(
                        &mut *s.borrow_mut(), &mut ctx, area,
                    )
                });
            }

            fn on_whisper(
                player: &mangos_plugin_sdk::guest::Player,
                receiver: ::std::string::String,
                message: ::std::string::String,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_whisper(
                        &mut *s.borrow_mut(), &mut ctx, &receiver, &message,
                    )
                })
            }

            fn on_group_chat(
                player: &mangos_plugin_sdk::guest::Player,
                raid: bool,
                message: ::std::string::String,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_group_chat(
                        &mut *s.borrow_mut(), &mut ctx, raid, &message,
                    )
                })
            }

            fn on_guild_chat(
                player: &mangos_plugin_sdk::guest::Player,
                officer: bool,
                message: ::std::string::String,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_guild_chat(
                        &mut *s.borrow_mut(), &mut ctx, officer, &message,
                    )
                })
            }

            fn on_channel_chat(
                player: &mangos_plugin_sdk::guest::Player,
                channel: ::std::string::String,
                message: ::std::string::String,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_channel_chat(
                        &mut *s.borrow_mut(), &mut ctx, &channel, &message,
                    )
                })
            }

            fn on_first_login(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_first_login(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_can_use_item(player: &mangos_plugin_sdk::guest::Player, item: u32) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_can_use_item(
                        &mut *s.borrow_mut(), &mut ctx, item,
                    )
                })
            }

            fn on_reputation_change(
                player: &mangos_plugin_sdk::guest::Player,
                faction: u32,
                standing: i32,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_reputation_change(
                        &mut *s.borrow_mut(), &mut ctx, faction, standing,
                    )
                });
            }

            fn on_skill_change(player: &mangos_plugin_sdk::guest::Player, skill: u32, value: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_skill_change(
                        &mut *s.borrow_mut(), &mut ctx, skill, value,
                    )
                });
            }

            fn on_talents_change(player: &mangos_plugin_sdk::guest::Player, spell: u32, rank: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_talents_change(
                        &mut *s.borrow_mut(), &mut ctx, spell, rank,
                    )
                });
            }

            fn on_talents_reset(player: &mangos_plugin_sdk::guest::Player, cost: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_talents_reset(
                        &mut *s.borrow_mut(), &mut ctx, cost,
                    )
                });
            }

            fn on_money_change(player: &mangos_plugin_sdk::guest::Player, amount: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_money_change(
                        &mut *s.borrow_mut(), &mut ctx, amount,
                    )
                });
            }

            fn on_chat(
                player: &mangos_plugin_sdk::guest::Player,
                kind: mangos_plugin_sdk::guest::ChatKind,
                message: ::std::string::String,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_chat(
                        &mut *s.borrow_mut(), &mut ctx, kind, &message,
                    )
                })
            }

            fn on_send_mail(
                player: &mangos_plugin_sdk::guest::Player,
                receiver: ::std::string::String,
                money: u32,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_send_mail(
                        &mut *s.borrow_mut(), &mut ctx, &receiver, money,
                    )
                });
            }

            fn on_trade_init(player: &mangos_plugin_sdk::guest::Player, partner: u64) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_trade_init(
                        &mut *s.borrow_mut(), &mut ctx, partner,
                    )
                });
            }

            fn on_trade_accept(player: &mangos_plugin_sdk::guest::Player, partner: u64) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_trade_accept(
                        &mut *s.borrow_mut(), &mut ctx, partner,
                    )
                });
            }

            fn on_creature_death(guid: u64, killer: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_death(
                        &mut *s.borrow_mut(), guid, killer,
                    )
                });
            }

            fn on_creature_enter_combat(guid: u64, target: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_enter_combat(
                        &mut *s.borrow_mut(), guid, target,
                    )
                });
            }

            fn on_creature_leave_combat(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_leave_combat(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_creature_spawn(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_spawn(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_creature_reset(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_reset(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_creature_reach_home(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_reach_home(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_creature_just_summoned(summon: u64, summon_entry: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_just_summoned(
                        &mut *s.borrow_mut(), summon, summon_entry,
                    )
                });
            }

            fn on_creature_summoned_despawn(summon: u64, summon_entry: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_summoned_despawn(
                        &mut *s.borrow_mut(), summon, summon_entry,
                    )
                });
            }

            fn on_creature_summoned_died(summon: u64, summon_entry: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_summoned_died(
                        &mut *s.borrow_mut(), summon, summon_entry,
                    )
                });
            }

            fn on_creature_reach_wp(guid: u64, point: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_reach_wp(
                        &mut *s.borrow_mut(), guid, point,
                    )
                });
            }

            fn on_creature_receive_emote(guid: u64, player: u64, text_emote: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_receive_emote(
                        &mut *s.borrow_mut(), guid, player, text_emote,
                    )
                });
            }

            fn on_creature_quest_accept(guid: u64, player: u64, quest: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_quest_accept(
                        &mut *s.borrow_mut(), guid, player, quest,
                    )
                });
            }

            fn on_creature_quest_reward(guid: u64, player: u64, quest: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_quest_reward(
                        &mut *s.borrow_mut(), guid, player, quest,
                    )
                });
            }

            fn on_creature_damage_taken(guid: u64, attacker: u64, damage: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_damage_taken(
                        &mut *s.borrow_mut(), guid, attacker, damage,
                    )
                });
            }

            fn on_creature_corpse_removed(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_corpse_removed(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_creature_spell_hit_target(guid: u64, target: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_spell_hit_target(
                        &mut *s.borrow_mut(), guid, target, spell,
                    )
                });
            }

            fn on_creature_hit_by_spell(guid: u64, caster: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_hit_by_spell(
                        &mut *s.borrow_mut(), guid, caster, spell,
                    )
                });
            }

            fn on_creature_dummy_effect(guid: u64, caster: u64, spell: u32, effect_index: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_dummy_effect(
                        &mut *s.borrow_mut(), guid, caster, spell, effect_index,
                    )
                });
            }

            fn on_creature_summoned(guid: u64, summoner: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_summoned(
                        &mut *s.borrow_mut(), guid, summoner,
                    )
                });
            }

            fn on_creature_dialog_status(guid: u64, player: u64, status: u8) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_dialog_status(
                        &mut *s.borrow_mut(), guid, player, status,
                    )
                });
            }

            fn on_creature_remove(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_remove(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_creature_ai_update(guid: u64, diff: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_ai_update(
                        &mut *s.borrow_mut(), guid, diff,
                    )
                });
            }

            fn on_creature_target_died(guid: u64, victim: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_creature_target_died(
                        &mut *s.borrow_mut(), guid, victim,
                    )
                });
            }

            fn on_gameobject_use(guid: u64, user: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_gameobject_use(
                        &mut *s.borrow_mut(), guid, user,
                    )
                });
            }

            fn on_gameobject_spawn(guid: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_gameobject_spawn(
                        &mut *s.borrow_mut(), guid,
                    )
                });
            }

            fn on_gameobject_quest_accept(guid: u64, player: u64, quest: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_gameobject_quest_accept(
                        &mut *s.borrow_mut(), guid, player, quest,
                    )
                });
            }

            fn on_gameobject_dialog_status(guid: u64, player: u64, status: u8) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_gameobject_dialog_status(
                        &mut *s.borrow_mut(), guid, player, status,
                    )
                });
            }

            fn on_item_use(item: u64, user: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_item_use(
                        &mut *s.borrow_mut(), item, user,
                    )
                });
            }

            fn on_cast_spell(caster: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_cast_spell(
                        &mut *s.borrow_mut(), caster, spell,
                    )
                });
            }

            fn on_hit_spell(caster: u64, target: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_hit_spell(
                        &mut *s.borrow_mut(), caster, target, spell,
                    )
                });
            }

            fn on_aura_application_spell(caster: u64, target: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_aura_application_spell(
                        &mut *s.borrow_mut(), caster, target, spell,
                    )
                });
            }

            fn on_periodic_tick_spell(holder: u64, caster: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_periodic_tick_spell(
                        &mut *s.borrow_mut(), holder, caster, spell,
                    )
                });
            }

            fn on_proc_spell(proccer: u64, target: u64, spell: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_proc_spell(
                        &mut *s.borrow_mut(), proccer, target, spell,
                    )
                });
            }

            fn on_effect_hit_target_spell(caster: u64, target: u64, spell: u32, effect_index: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_effect_hit_target_spell(
                        &mut *s.borrow_mut(), caster, target, spell, effect_index,
                    )
                });
            }

            fn on_item_equip(item: u64, player: u64, slot: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_item_equip(
                        &mut *s.borrow_mut(), item, player, slot,
                    )
                });
            }

            fn on_item_unequip(item: u64, player: u64, slot: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_item_unequip(
                        &mut *s.borrow_mut(), item, player, slot,
                    )
                });
            }

            fn on_item_expire(item: u64, owner: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_item_expire(
                        &mut *s.borrow_mut(), item, owner,
                    )
                });
            }

            fn on_item_remove(item: u64, owner: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_item_remove(
                        &mut *s.borrow_mut(), item, owner,
                    )
                });
            }

            fn on_spell_cast(player: &mangos_plugin_sdk::guest::Player, spell: u32) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_spell_cast(
                        &mut *s.borrow_mut(), &mut ctx, spell,
                    )
                });
            }

            fn on_give_xp(
                player: &mangos_plugin_sdk::guest::Player,
                amount: u32,
                source: mangos_plugin_sdk::mangos::scripting::game_types::XpSource,
            ) -> u32 {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_give_xp(
                        &mut *s.borrow_mut(), &mut ctx, amount, source,
                    )
                })
            }

            fn on_modify_money(
                player: &mangos_plugin_sdk::guest::Player,
                amount: u32,
                source: mangos_plugin_sdk::mangos::scripting::game_types::MoneySource,
            ) -> u32 {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_modify_money(
                        &mut *s.borrow_mut(), &mut ctx, amount, source,
                    )
                })
            }

            fn on_modify_skill_gain(
                player: &mangos_plugin_sdk::guest::Player,
                skill: u32,
                gain: u32,
                source: mangos_plugin_sdk::mangos::scripting::game_types::SkillSource,
            ) -> u32 {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_modify_skill_gain(
                        &mut *s.borrow_mut(), &mut ctx, skill, gain, source,
                    )
                })
            }

            fn on_modify_reputation(
                player: &mangos_plugin_sdk::guest::Player,
                faction: u32,
                delta: i32,
                source: mangos_plugin_sdk::mangos::scripting::game_types::ReputationSource,
            ) -> i32 {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_modify_reputation(
                        &mut *s.borrow_mut(), &mut ctx, faction, delta, source,
                    )
                })
            }

            fn on_modify_honor(
                player: &mangos_plugin_sdk::guest::Player,
                honor: f32,
                source: mangos_plugin_sdk::mangos::scripting::game_types::HonorSource,
            ) -> f32 {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_modify_honor(
                        &mut *s.borrow_mut(), &mut ctx, honor, source,
                    )
                })
            }

            fn on_death(
                player: &mangos_plugin_sdk::guest::Player,
                killer: u64,
                killer_name: String,
                cause: mangos_plugin_sdk::mangos::scripting::game_types::DeathCause,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_death(
                        &mut *s.borrow_mut(), &mut ctx, killer, &killer_name, cause,
                    )
                });
            }

            fn on_can_trade(
                player: &mangos_plugin_sdk::guest::Player,
                partner: u64,
                stage: mangos_plugin_sdk::mangos::scripting::game_types::TradeStage,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_can_trade(
                        &mut *s.borrow_mut(), &mut ctx, partner, stage,
                    )
                })
            }

            fn on_can_send_mail(
                player: &mangos_plugin_sdk::guest::Player,
                receiver: String,
                receiver_guid: u64,
                money: u32,
                item: u32,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_can_send_mail(
                        &mut *s.borrow_mut(), &mut ctx, &receiver, receiver_guid, money, item,
                    )
                })
            }

            fn on_can_take_mail_item(
                player: &mangos_plugin_sdk::guest::Player,
                sender_guid: u64,
                item: u32,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_can_take_mail_item(
                        &mut *s.borrow_mut(), &mut ctx, sender_guid, item,
                    )
                })
            }

            fn on_can_auction(
                player: &mangos_plugin_sdk::guest::Player,
                action: mangos_plugin_sdk::mangos::scripting::game_types::AuctionAction,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_can_auction(
                        &mut *s.borrow_mut(), &mut ctx, action,
                    )
                })
            }

            fn on_can_resurrect(
                player: &mangos_plugin_sdk::guest::Player,
                method: mangos_plugin_sdk::mangos::scripting::game_types::ResurrectMethod,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_can_resurrect(
                        &mut *s.borrow_mut(), &mut ctx, method,
                    )
                })
            }

            fn on_addon_message(
                player: &mangos_plugin_sdk::guest::Player,
                prefix: String,
                body: String,
                channel: mangos_plugin_sdk::mangos::scripting::game_types::AddonChannel,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_addon_message(
                        &mut *s.borrow_mut(), &mut ctx, &prefix, &body, channel,
                    )
                })
            }

            fn on_environmental_death(player: &mangos_plugin_sdk::guest::Player) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_environmental_death(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_world_update(diff: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_world_update(
                        &mut *s.borrow_mut(), diff,
                    )
                });
            }

            fn on_map_create(map: u32, instance: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_map_create(
                        &mut *s.borrow_mut(), map, instance,
                    )
                });
            }

            fn on_map_destroy(map: u32, instance: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_map_destroy(
                        &mut *s.borrow_mut(), map, instance,
                    )
                });
            }

            fn on_character_create(
                guid: u64,
                account: u32,
                name: String,
                race: u8,
                class: u8,
                gender: u8,
            ) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_character_create(
                        &mut *s.borrow_mut(), guid, account, name, race, class, gender,
                    )
                });
            }

            fn on_character_delete(guid: u64, account: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_character_delete(
                        &mut *s.borrow_mut(), guid, account,
                    )
                });
            }

            fn on_config_load(reload: bool) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_config_load(
                        &mut *s.borrow_mut(), reload,
                    )
                });
            }

            fn on_world_startup() {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_world_startup(
                        &mut *s.borrow_mut(),
                    )
                });
            }

            fn on_world_shutdown() {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_world_shutdown(
                        &mut *s.borrow_mut(),
                    )
                });
            }

            fn on_bg_start(map: u32, instance: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_bg_start(
                        &mut *s.borrow_mut(), map, instance,
                    )
                });
            }

            fn on_bg_end(map: u32, instance: u32, winner: u8) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_bg_end(
                        &mut *s.borrow_mut(), map, instance, winner,
                    )
                });
            }

            fn on_weather_change(zone: u32, weather_type: u32, grade: f32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_weather_change(
                        &mut *s.borrow_mut(), zone, weather_type, grade,
                    )
                });
            }

            fn on_game_event_start(event: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_game_event_start(
                        &mut *s.borrow_mut(), event,
                    )
                });
            }

            fn on_game_event_stop(event: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_game_event_stop(
                        &mut *s.borrow_mut(), event,
                    )
                });
            }

            fn on_area_trigger(player: u64, trigger: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_area_trigger(
                        &mut *s.borrow_mut(), player, trigger,
                    )
                });
            }

            fn on_guild_create(guild: u32, leader: u64, name: String) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_guild_create(
                        &mut *s.borrow_mut(), guild, leader, name,
                    )
                });
            }

            fn on_guild_add_member(guild: u32, player: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_guild_add_member(
                        &mut *s.borrow_mut(), guild, player,
                    )
                });
            }

            fn on_guild_remove_member(guild: u32, player: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_guild_remove_member(
                        &mut *s.borrow_mut(), guild, player,
                    )
                });
            }

            fn on_guild_disband(guild: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_guild_disband(
                        &mut *s.borrow_mut(), guild,
                    )
                });
            }

            fn on_group_create(group: u32, leader: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_group_create(
                        &mut *s.borrow_mut(), group, leader,
                    )
                });
            }

            fn on_group_member_add(group: u32, player: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_group_member_add(
                        &mut *s.borrow_mut(), group, player,
                    )
                });
            }

            fn on_group_member_remove(group: u32, player: u64) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_group_member_remove(
                        &mut *s.borrow_mut(), group, player,
                    )
                });
            }

            fn on_group_disband(group: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_group_disband(
                        &mut *s.borrow_mut(), group,
                    )
                });
            }

            fn on_auction_add(auction: u32, owner: u64, item: u32, start_bid: u32, buyout: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_auction_add(
                        &mut *s.borrow_mut(), auction, owner, item, start_bid, buyout,
                    )
                });
            }

            fn on_auction_remove(auction: u32, owner: u64, item: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_auction_remove(
                        &mut *s.borrow_mut(), auction, owner, item,
                    )
                });
            }

            fn on_auction_successful(
                auction: u32,
                owner: u64,
                bidder: u64,
                item: u32,
                price: u32,
            ) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_auction_successful(
                        &mut *s.borrow_mut(), auction, owner, bidder, item, price,
                    )
                });
            }

            fn on_auction_expire(auction: u32, owner: u64, item: u32) {
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_auction_expire(
                        &mut *s.borrow_mut(), auction, owner, item,
                    )
                });
            }

            fn on_killed_by_creature(
                player: &mangos_plugin_sdk::guest::Player,
                creature_entry: u32,
                creature_guid: u64,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_killed_by_creature(
                        &mut *s.borrow_mut(), &mut ctx, creature_entry, creature_guid,
                    )
                });
            }

            fn on_command(
                player: &mangos_plugin_sdk::guest::Player,
                verb: ::std::string::String,
                args: ::std::string::String,
            ) -> bool {
                #on_command_body
            }

            fn on_learn_spell(
                player: &mangos_plugin_sdk::guest::Player,
                spell: u32,
            ) -> bool {
                let mut ctx = mangos_plugin_sdk::ctx::EventCtx::new(player);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_learn_spell(
                        &mut *s.borrow_mut(), &mut ctx, spell,
                    )
                })
            }

            fn on_gossip_hello(
                player: &mangos_plugin_sdk::guest::Player,
                source: mangos_plugin_sdk::guest::GossipSource,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::GossipCtx::new(player, source);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_gossip_hello(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                });
            }

            fn on_gossip_select(
                player: &mangos_plugin_sdk::guest::Player,
                source: mangos_plugin_sdk::guest::GossipSource,
                sender: u32,
                action: u32,
                code: ::core::option::Option<::std::string::String>,
            ) {
                let mut ctx = mangos_plugin_sdk::ctx::GossipCtx::new(player, source);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_gossip_select(
                        &mut *s.borrow_mut(), &mut ctx, sender, action, code,
                    )
                });
            }

            fn on_install(
                ctx: &mangos_plugin_sdk::guest::Installer,
                from_version: ::core::option::Option<::std::string::String>,
            ) -> ::core::result::Result<(), ::std::string::String> {
                let mut ctx = mangos_plugin_sdk::install::InstallCtx::new(ctx);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_install(
                        &mut *s.borrow_mut(), &mut ctx, from_version,
                    )
                })
            }

            fn on_uninstall(
                ctx: &mangos_plugin_sdk::guest::Installer,
            ) -> ::core::result::Result<(), ::std::string::String> {
                let mut ctx = mangos_plugin_sdk::install::InstallCtx::new(ctx);
                __MANGOS_PLUGIN_INSTANCE.with(|s| {
                    <#self_ty as mangos_plugin_sdk::script::Script>::on_uninstall(
                        &mut *s.borrow_mut(), &mut ctx,
                    )
                })
            }
        }

        mangos_plugin_sdk::export_plugin!(__MangosPluginShim);
    };

    expanded.into()
}
