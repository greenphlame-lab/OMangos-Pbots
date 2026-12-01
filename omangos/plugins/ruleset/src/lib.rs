//! Permanent per-character rulesets — "Auras" to the player.
//!
//! One realm serves two paces at once, chosen once per character and never again.
//!
//! The choice closes on whichever comes first: **choosing**, or **earning anything at all**. Until then
//! the character plays at Normal rates, and the first non-zero reward locks them into Normal
//! permanently. So the window is exactly the period in which no ruleset could have made a difference —
//! which is what stops a player levelling to 20 risk-free and *then* taking Boosted, without
//! withholding anything from someone who simply has not answered a menu yet.
//!
//! | Ruleset | Effect |
//! |---|---|
//! | Normal | **nothing** — the realm's own configured rates |
//! | XP Boost | the operator's `xp_boost.rate` (default 2.0) applied to every reward this plugin sees: experience, quest and looted gold, profession, weapon and defense skill-ups, and reputation gains |
//!
//! Separate from both is the **Boost track**: a one-off jump to max level with the kit, after which the
//! character carries no Aura at all.
//!
//! # Shape
//!
//! This file is **wiring only**. Every decision lives in a pure module that unit-tests on the host
//! target — [`rules`] for policy, [`record`] for the persisted shape, [`wire`] for the addon protocol,
//! [`menu`] for the choice flow — because anything touching a host import can only be exercised by
//! loading a real component against a real map.
//!
//! # Why the crate is called `ruleset` and the verb is `.ruleset`
//!
//! "Aura" is the player-facing word only. `.aura` is already an `ADMINISTRATOR` GM command, and a
//! plugin verb is routed *before* the core command table with no tier check — so claiming `aura` would
//! silently shadow it for admins. (`world_core::auras` is also the spell-aura subsystem.)

use mangos_plugin_sdk::mangos::scripting::host::LogLevel;
use mangos_plugin_sdk::prelude::*;

mod boost;
mod menu;
mod record;
mod rules;
mod wire;

use record::{Aura, CharacterRuleset, Loaded};

/// The logical name the installer allocates the choice menu's gossip id under.
const MENU_NAME: &str = "ruleset_choice";
/// The logical name of the NPC that offers the menu in-world, carried over from the boost plugin so an
/// already-placed Shroomie keeps working after the merge.
const NPC_NAME: &str = "shroomie";
/// The plugin. Stateless: everything it knows lives in the durable KV, because a `&mut self` field is
/// per-map and dies on reload — and a character's ruleset must outlive both.
#[derive(Default)]
struct RulesetPlugin;

#[plugin(creature_gossip = owned("shroomie"), player_gossip = owned("ruleset_choice"))]
impl Script for RulesetPlugin {
    fn on_install(&mut self, ctx: &mut InstallCtx, _from: Option<String>) -> Result<(), String> {
        // Allocate the menu id rather than squatting a literal, so two plugins cannot collide on one.
        let menu = ctx
            .allocate_id(IdKind::GossipMenu, MENU_NAME)
            .map_err(|err| format!("allocate the ruleset choice menu id: {err:?}"))?;
        log::info(&format!("ruleset choice menu is gossip menu {menu}"));

        // The in-world NPC, carried over from the boost plugin under the same logical name so an
        // already-placed Shroomie keeps working. Reachable without spawning via `.ruleset`.
        let template = CreatureTemplate {
            name: "Shroomie".to_owned(),
            subname: Some("Keeper of Auras".to_owned()),
            min_level: 63,
            max_level: 63,
            display_id: 10008,
            faction: 35,
            npc_flags: 3, // gossip + questgiver
            unit_flags: 0,
            scale: 1.15,
            equipment_template_id: None,
            overrides: Vec::new(),
        };
        let entry = ctx
            .define_creature_template(NPC_NAME, &template)
            .map_err(|err| format!("define the Shroomie creature template: {err:?}"))?;
        // Placed automatically, one per starting area — the menu appears on login, and this is the way
        // back to it for anyone who closed it. Leaving an operator to `.npc add` it by hand meant a
        // realm could easily have the plugin installed with no way to reach its menu at all.
        for (name, at) in boost::START_ZONES {
            ctx.spawn_creature(name, entry, *at)
                .map_err(|err| format!("spawn the Aura NPC at {name}: {err:?}"))?;
        }
        log::info(&format!(
            "Aura NPC 'Shroomie' is creature entry {entry}, placed in {} starting areas",
            boost::START_ZONES.len(),
        ));

        // Which options this realm offers: one switch per track, every one on. Installing a plugin
        // whose whole purpose is to offer these tracks *is* the operator asking for them — shipping
        // one of them off meant a fresh install silently withheld it, which reads as a broken menu
        // rather than as a policy. An operator who does not want a track switches it off.
        //
        // `Track::Decline` has no switch — an operator cannot turn off "play the game normally" — and
        // the boost is declared separately below because its row needs more explaining than a summary.
        for track in menu::Track::ALL {
            let Some(key) = track.offer_key() else {
                continue;
            };
            if key == menu::OFFER_BOOST {
                continue;
            }
            ctx.declare_setting(key, Setting::flag(true), track.summary())
                .map_err(|err| format!("declare {key}: {err:?}"))?;
        }
        ctx.declare_setting(
            menu::OFFER_BOOST,
            Setting::flag(true),
            "Offer the boost: instant max level with gear, skills and a mount, plus pre-raid BiS \
             sets and teleports at max level",
        )
        .map_err(|err| format!("declare {}: {err:?}", menu::OFFER_BOOST))?;
        ctx.declare_setting(
            menu::XP_BOOST_RATE,
            Setting::decimal(rules::DEFAULT_BOOST_RATE),
            "What the XP Boost Aura multiplies every reward by - experience, quest and looted gold, \
             profession, weapon and defense skill-ups, and reputation gains (1.0 = no change, \
             2.0 = double, 0.3 = 30%)",
        )
        .map_err(|err| format!("declare {}: {err:?}", menu::XP_BOOST_RATE))?;
        Ok(())
    }

    fn on_login(&mut self, ctx: &mut EventCtx) -> bool {
        offer_on_entry(ctx.player());
        true
    }

    fn on_map_player_enter(&mut self, ctx: &mut EventCtx) {
        // `on_login` currently fires on every cross-map teleport too, but that is the host's business
        // and may change; this handler makes the offer correct either way. Both are idempotent.
        offer_on_entry(ctx.player());
    }

    fn on_gossip_hello(&mut self, ctx: &mut GossipCtx) {
        open_menu(ctx.player(), ctx.source(), menu::MenuKind::Choice);
    }

    fn on_gossip_select(
        &mut self,
        ctx: &mut GossipCtx,
        sender: u32,
        action: u32,
        _code: Option<String>,
    ) {
        let player = ctx.player();
        let source = ctx.source();
        match sender {
            menu::SENDER_BACK if action == menu::ACTION_BACK => {
                open_menu(player, source, menu::MenuKind::Choice);
            }
            menu::SENDER_PICK => {
                if let Some(track) = menu::Track::from_action(action) {
                    open_confirm_menu(player, source, track);
                }
            }
            menu::SENDER_CONFIRM => {
                if let Some(track) = menu::Track::from_action(action) {
                    take_track(player, source, track);
                }
            }
            // Post-choice services. Re-gated here rather than trusted from the menu: a stale menu, or a
            // modified client, must not be able to reach a service the operator disabled or that this
            // character's Aura forbids.
            menu::SENDER_SERVICE => service(player, source, action),
            menu::SENDER_BIS => {
                if boost_services_offered(player) && may_receive_handouts(player) {
                    boost::give_bis(player, (action as usize).saturating_sub(1));
                }
                // `Choice`: a click arrives from the character, never from the GM who opened the menu,
                // so it must never be the thing that grants access. The stored grant already did.
                if !open_boost_services(player, source, menu::MenuKind::Choice) {
                    player.close_gossip();
                }
            }
            _ => {}
        }
    }

    // ---- rates ------------------------------------------------------------------------------

    // Every source of every category scales by the one rate, so none of these hooks reads its `source`.
    // The categories were split once, and the result was an Aura sold as "faster" that left weapon
    // skill, looted coin and reputation at the realm's own pace — so a boosted character still ground
    // the same walls, just not the experience bar.

    fn on_give_xp(&mut self, ctx: &mut EventCtx, amount: u32, _source: XpSource) -> u32 {
        adjust(ctx.player(), amount)
    }

    fn on_modify_money(&mut self, ctx: &mut EventCtx, amount: u32, _source: MoneySource) -> u32 {
        // Both money sources here are rewards — the contract never fires this for a vendor sale — so
        // there is no risk of scaling what a character sold a grey for.
        adjust(ctx.player(), amount)
    }

    fn on_modify_skill_gain(
        &mut self,
        ctx: &mut EventCtx,
        _skill: u32,
        gain: u32,
        _source: SkillSource,
    ) -> u32 {
        adjust(ctx.player(), gain)
    }

    fn on_modify_reputation(
        &mut self,
        ctx: &mut EventCtx,
        _faction: u32,
        delta: i32,
        _source: ReputationSource,
    ) -> i32 {
        let player = ctx.player();
        // Only a gain can settle an unchosen character: losing standing is not earning, and a player
        // must not have their choice spent by walking past the wrong faction's guards.
        let aura = if delta > 0 {
            settle_on_first_earn(player, delta.unsigned_abs())
        } else {
            aura_of(player.guid())
        };
        rules::reputation_delta(aura, delta, boost_rate())
    }

    fn on_learn_spell(&mut self, ctx: &mut EventCtx, spell: u32) -> bool {
        // Carried over from the boost plugin: learning a profession maxes it instantly. Part of the
        // boost package rather than its own switch — a boost that hands you level 60 and full gear but
        // makes you grind a profession from 1 is not a configuration anyone wants.
        let player = ctx.player();
        if setting::flag(menu::OFFER_BOOST)
            && may_receive_handouts(player)
            && let Some((skill, max)) = boost::profession_skill(spell)
        {
            player.set_skill(skill, max, max);
            player.send_message(&format!(
                "Congratulations! Your profession has been leveled to {max}"
            ));
        }
        true
    }

    // ---- the addon handshake ----------------------------------------------------------------

    fn on_addon_message(
        &mut self,
        ctx: &mut EventCtx,
        prefix: &str,
        body: &str,
        _channel: AddonChannel,
    ) -> bool {
        if prefix != wire::PREFIX {
            return true; // not ours — keep routing it
        }
        let Some(wire::Inbound::Hello { version }) = wire::parse_inbound(body) else {
            return true;
        };
        let player = ctx.player();
        log::debug(&format!(
            "ruleset addon {version} handshaked for guid {}",
            player.guid(),
        ));
        // Answer with this character's state. Nothing is pushed to a client that has not handshaked,
        // so a player without the addon receives no addon traffic at all.
        if let Loaded::Claimed(record) = load(player.guid()) {
            push_state(player, &record);
        } else {
            push_state(player, &CharacterRuleset::default());
        }
        false // consumed
    }

    // ---- the operator verb ------------------------------------------------------------------

    #[command("ruleset")]
    fn ruleset_cmd(&mut self, ctx: &mut EventCtx, args: &str) -> bool {
        command(ctx.player(), args);
        false
    }

    /// `.boost` — opens the grant menu for the GM's target, or for themselves when nothing (or a
    /// creature) is selected.
    ///
    /// Keeps the name the boost plugin used, so muscle memory and existing notes still work. What it
    /// offers is narrower than the choice menu: a GM grants a faster pace or a boost, never a permadeath
    /// run somebody did not pick for themselves.
    #[command("boost")]
    fn boost_cmd(&mut self, ctx: &mut EventCtx, _args: &str) -> bool {
        let issuer = ctx.player();
        if !rules::may_administer(issuer.gm_level()) {
            // The core's deliberate non-disclosure: a player must not learn a privileged verb exists by
            // being refused it.
            issuer.send_message("There is no such command.");
            return false;
        }
        let target = gm_target(issuer);
        open_menu(target, GossipSource::SelfMenu, menu::MenuKind::GmGrant);
        if target.guid() != issuer.guid() {
            issuer.send_message(&format!("Opened the boost menu for {}.", target.name()));
        }
        false
    }

    #[command("location")]
    fn location_cmd(&mut self, ctx: &mut EventCtx, _args: &str) -> bool {
        let pos = ctx.player().location();
        host::log(
            LogLevel::Info,
            &format!(
                "{{ map: {}, x: {}, y: {}, z: {}, o: {} }}",
                pos.map, pos.x, pos.y, pos.z, pos.o
            ),
        );
        false
    }
}

// ---- state ----------------------------------------------------------------------------------

/// Reads a character's record, honouring the sentinel. See [`record`] for why the sentinel exists.
fn load(guid: u64) -> Loaded {
    let claimed = state::persisted::<u8>(&record::claimed_key(guid))
        .get()
        .is_some();
    let stored = state::persisted::<CharacterRuleset>(&record::record_key(guid)).get();
    if claimed && stored.is_none() {
        log::error(&format!(
            "guid {guid} has claimed an Aura but its record will not load; failing closed to a \
             settled character this build does not act on",
        ));
    }
    record::resolve(claimed, stored)
}

/// The Aura in force for a character — for **any** character, including one who is offline or on
/// another map, because reading another character's state is just reading another key.
fn aura_of(guid: u64) -> Option<Aura> {
    match load(guid) {
        Loaded::Claimed(record) => record.aura,
        // An unchosen character is an ordinary one until something settles it.
        Loaded::Unclaimed => None,
    }
}

/// Writes a record.
fn save(guid: u64, record: &CharacterRuleset) {
    state::persisted::<CharacterRuleset>(&record::record_key(guid)).set(record.clone());
}

/// What closed a character's choice.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClaimSource {
    /// They picked it from the menu and confirmed.
    Chosen,
    /// They earned something before choosing, which locks them to the default.
    FirstEarn,
    /// A GM set it.
    Gm,
}

/// Records a claim, if one has not already been made.
///
/// Writes the **sentinel first**: if the process dies between the two writes, the character is claimed
/// with an unreadable record, which fails closed to a settled character carrying an Aura this build does
/// not act on. Writing the record first would leave them unclaimed with a record — i.e. re-offered the
/// choice, which is the free re-roll this whole design exists to prevent.
fn claim(player: Player<'_>, aura: Option<Aura>, source: ClaimSource) {
    let guid = player.guid();
    let claimed = state::persisted::<u8>(&record::claimed_key(guid));
    if source != ClaimSource::Gm && claimed.get().is_some() {
        // A second client or a stale menu racing a duplicate select, or two rewards landing in the same
        // tick before the first `claim` was visible. Either way the earlier claim stands.
        if source == ClaimSource::Chosen {
            player.send_message("Your Aura is already chosen, and cannot be changed.");
        }
        return;
    }
    claimed.set(1);
    let record = CharacterRuleset {
        aura,
        chosen_at: 0, // see `DeathRecord::at`
        chosen_by_gm: source == ClaimSource::Gm,
        ..CharacterRuleset::default()
    };
    save(guid, &record);
    match source {
        ClaimSource::FirstEarn => {
            // Say plainly what just happened and why, because from the player's side an Aura appeared
            // out of nowhere. This is the only message they get about it.
            player.send_message(&format!(
                "You have begun earning, so this character is settled with {} - this realm's own \
                 rates. An Aura can only be chosen before a character has earned anything.",
                record::aura_label(aura),
            ));
        }
        ClaimSource::Chosen | ClaimSource::Gm => {
            player.send_message(&format!(
                "This character is now settled with {}.",
                record::aura_label(aura),
            ));
        }
    }
    log::info(&format!(
        "guid {guid} settled with {} ({})",
        record::aura_token(aura),
        match source {
            ClaimSource::Chosen => "chosen",
            ClaimSource::FirstEarn => "locked in by a first earn",
            ClaimSource::Gm => "set by a GM",
        },
    ));
    push_state(player, &record);
}

// ---- rates ----------------------------------------------------------------------------------

/// Applies this character's Aura to a reward, closing the choice if this is their first earn.
fn adjust(player: Player<'_>, amount: u32) -> u32 {
    let aura = settle_on_first_earn(player, amount);
    rules::reward_amount(aura, amount, boost_rate())
}

/// Closes an unchosen character's choice if `amount` is a real earn, and returns the Aura now in force.
///
/// The lock happens **here**, at the moment something is actually earned, because that is the moment
/// the choice starts to matter. Until then an unchosen character plays at Normal rates and nothing is
/// withheld, so the grace period costs them nothing and takes nothing away when it ends.
///
/// The reward that triggers the lock is granted at the locked-in rate, which is Normal — so the very
/// first point of experience is worth exactly what it would have been anyway. Nobody is retroactively
/// penalised for not having answered a menu.
fn settle_on_first_earn(player: Player<'_>, amount: u32) -> Option<Aura> {
    let loaded = load(player.guid());
    if let Some(settled) = rules::lock_on_earn(matches!(loaded, Loaded::Claimed(_)), amount) {
        claim(player, settled, ClaimSource::FirstEarn);
        return settled;
    }
    match loaded {
        Loaded::Claimed(record) => record.aura,
        // Unchosen, and this was not an earn: the window is still open, and until it closes the
        // character plays at the realm's own rates — which is what `None` means throughout this plugin.
        Loaded::Unclaimed => None,
    }
}

/// The XP Boost rate, from the operator's setting.
///
/// Falls back to the compiled-in default rather than to 1.0: a missing or non-positive setting should
/// not silently turn a realm's XP Boost into no boost at all, which nobody would notice until a player
/// asked why their rates felt wrong.
fn boost_rate() -> f64 {
    setting::decimal(menu::XP_BOOST_RATE)
        .filter(|rate| *rate > 0.0)
        .unwrap_or(rules::DEFAULT_BOOST_RATE)
}

// ---- entry ----------------------------------------------------------------------------------

/// Runs on every login and every map entry: re-offers the choice to a character whose window is still
/// open.
///
/// Re-offering matters because the window closes on the first *earn*, not on the first login: a player
/// who logged in, ignored the menu and logged out again has lost nothing, and should be asked again.
///
/// Idempotent by construction — re-sending a gossip menu replaces the open one.
fn offer_on_entry(player: Player<'_>) {
    // A brand-new character sees the menu on the way in. Level 1 is the condition, not "unclaimed
    // forever": a player who closed it and levelled on is not nagged at every login, and the NPC in the
    // start zones is the way back to it. The first thing they earn settles them regardless.
    if matches!(load(player.guid()), Loaded::Unclaimed) && player.level() == 1 {
        open_menu(player, GossipSource::SelfMenu, menu::MenuKind::Choice);
    }
}

// ---- menus ----------------------------------------------------------------------------------

/// Sends the menu the character's own state calls for, or — once there is nothing left to choose — the
/// boost's follow-up menu.
///
/// One entry point for every route in: login at level 1, the NPC, `.ruleset`, and a GM's `.boost`. The
/// rows come from [`menu::Stage`], so `.boost` on a fresh character is the login menu exactly, and on a
/// levelled one it is the subset that character can still honestly take. `kind` decides only whether an
/// Aura already taken turns the caller away.
fn open_menu(player: Player<'_>, source: GossipSource, kind: menu::MenuKind) {
    // A settled character's Aura is final, so the choice menu turns it away and offers whatever the
    // boost left behind. A GM grant is an override by definition and reads straight past this.
    if let Loaded::Claimed(record) = &load(player.guid())
        && kind == menu::MenuKind::Choice
    {
        player.send_message(&format!(
            "Your Aura is {} and cannot be changed.",
            record::aura_label(record.aura),
        ));
        if !open_boost_services(player, source, kind) {
            player.close_gossip();
        }
        return;
    }

    let stage = menu::Stage::of(player.level(), player.xp(), boost::max_level());
    let mut list = GossipMenu::new(menu_id());
    for track in menu::Track::ALL {
        // Two gates, both of which have to pass: the operator offers the track at all (playing normally
        // has no switch — it cannot be turned off), and the character is far enough along to take it.
        if track.offer_key().is_some_and(|key| !setting::flag(key)) || !track.offered_at(stage) {
            continue;
        }
        list = list.item(
            Icon::Trainer,
            track.summary(),
            menu::SENDER_PICK,
            track.action(),
        );
    }
    if list.is_empty() {
        // At the ceiling this is the ordinary case rather than a failure: every track is spent, and the
        // kit is what is left to offer. Below it, an empty list means the operator offers nothing.
        if open_boost_services(player, source, kind) {
            return;
        }
        player.send_message(match (stage, kind) {
            (menu::Stage::MaxLevel, _) => "This character is already at the level cap.",
            (_, menu::MenuKind::Choice) => "No Auras are being offered on this realm.",
            (_, menu::MenuKind::GmGrant) => "Nothing can be granted to this character.",
        });
        player.close_gossip();
        return;
    }
    if kind == menu::MenuKind::Choice {
        player.send_message(
            "Choose how this character will be played. It is permanent, and the first experience, \
             coin or skill you earn locks in the Normal Aura.",
        );
    }
    list.send(player, source);
}

/// The boost's follow-up menu: the pre-raid BiS sets and the teleports.
///
/// Offered to a character that took **the Boost track** — never to "anything at max level" that asked
/// for itself, because a character that levelled there on the Normal track did not ask to be handed
/// gear, and offering it to them would make every track the boost track in the end.
///
/// A **GM** opening `.boost` on a max-level character is the exception, and the only one: there is
/// nothing left to grant such a character except the kit, and choosing to grant it is what the verb is
/// for. That grant is recorded on the character, so the click that redeems it can be checked without
/// trusting the client that sent it.
///
/// Returns whether a menu was actually sent, so a caller that is ending a flow knows whether the window
/// was replaced or has to be closed.
fn open_boost_services(player: Player<'_>, source: GossipSource, kind: menu::MenuKind) -> bool {
    if kind == menu::MenuKind::GmGrant
        && setting::flag(menu::OFFER_BOOST)
        && may_receive_handouts(player)
        && menu::Stage::of(player.level(), player.xp(), boost::max_level()) == menu::Stage::MaxLevel
    {
        grant_services_by_gm(player);
    }
    if !boost_services_offered(player) {
        return false;
    }
    let mut menu = GossipMenu::new(menu_id());
    menu = menu.item(
        Icon::Vendor,
        "Give Pre-Raid BiS",
        menu::SENDER_SERVICE,
        SERVICE_BIS_LIST,
    );
    let team = player.team();
    menu = menu.item(
        Icon::Taxi,
        format!("Teleport to {}", boost::main_city(team).name),
        menu::SENDER_SERVICE,
        SERVICE_MAIN_CITY,
    );
    if let Some(city) = player.race().and_then(boost::secondary_city) {
        menu = menu.item(
            Icon::Taxi,
            format!("Teleport to {}", city.name),
            menu::SENDER_SERVICE,
            SERVICE_SECONDARY_CITY,
        );
    }
    menu = menu.item(
        Icon::Taxi,
        "Teleport to your class trainer",
        menu::SENDER_SERVICE,
        SERVICE_TRAINER,
    );
    menu.send(player, source);
    true
}

/// Whether this character may reach the boost's follow-up menu: the operator still offers the boost, and
/// the character either took the Boost track or was handed the follow-ups by a GM.
///
/// Both arms read persisted state, so this answers the same way for the menu that renders a row and for
/// the click that redeems it — a client cannot reach a service by sending a row it was never shown.
fn boost_services_offered(player: Player<'_>) -> bool {
    setting::flag(menu::OFFER_BOOST)
        && matches!(load(player.guid()), Loaded::Claimed(record) if record.boosted || record.services_by_gm)
}

/// Records that a GM handed this character the boost's follow-ups.
///
/// An unclaimed character is claimed with no Aura first, which is what a max-level character that never
/// answered the menu already is — and the record has to exist for the grant to have somewhere to live.
fn grant_services_by_gm(player: Player<'_>) {
    let guid = player.guid();
    if matches!(load(guid), Loaded::Unclaimed) {
        claim(player, None, ClaimSource::Gm);
    }
    if let Loaded::Claimed(mut record) = load(guid)
        && !record.services_by_gm
    {
        record.services_by_gm = true;
        record.overrides = record.overrides.saturating_add(1);
        save(guid, &record);
        log::warn(&format!(
            "GM granted the boost services to character {guid} at level {}",
            player.level(),
        ));
    }
}

/// Service actions on the post-choice menu.
const SERVICE_BIS_LIST: u32 = 1;
const SERVICE_MAIN_CITY: u32 = 2;
const SERVICE_SECONDARY_CITY: u32 = 3;
const SERVICE_TRAINER: u32 = 4;

/// Whether this character may be handed gear or levels.
///
/// See [`boost::may_boost`]: refused for an Aura this build cannot read, whatever the operator's settings
/// say. This is the check the standalone boost plugin could not make — it had no way to ask what Aura a
/// character was on.
fn may_receive_handouts(player: Player<'_>) -> bool {
    boost::may_boost(aura_of(player.guid()))
}

/// Runs a post-choice service, re-checking both its setting and the character's Aura.
fn service(player: Player<'_>, source: GossipSource, action: u32) {
    match action {
        SERVICE_BIS_LIST => {
            if !boost_services_offered(player) || !may_receive_handouts(player) {
                player.close_gossip();
                return;
            }
            let Some(class) = player.class() else {
                player.close_gossip();
                return;
            };
            let mut menu = GossipMenu::new(menu_id());
            for (index, spec) in boost::bis_sets(class).iter().enumerate() {
                menu = menu.item(
                    Icon::Vendor,
                    spec.name,
                    menu::SENDER_BIS,
                    u32::try_from(index).unwrap_or(0).saturating_add(1),
                );
            }
            menu = menu.item(Icon::Chat, "[Back]", menu::SENDER_BACK, menu::ACTION_BACK);
            menu.send(player, source);
        }
        SERVICE_MAIN_CITY | SERVICE_SECONDARY_CITY | SERVICE_TRAINER => {
            if !boost_services_offered(player) {
                player.close_gossip();
                return;
            }
            // A teleport ends the interaction: the window must not follow the player to the
            // destination still open over the new location.
            player.close_gossip();
            match action {
                SERVICE_MAIN_CITY => player.teleport(boost::main_city(player.team()).at),
                SERVICE_SECONDARY_CITY => {
                    if let Some(city) = player.race().and_then(boost::secondary_city) {
                        player.teleport(city.at);
                    }
                }
                _ => boost::teleport_to_trainer(player),
            }
        }
        _ => {}
    }
}

/// Commits a character to `track`.
///
/// Both kinds of row land here, because both are the same irreversible act: an Aura is recorded, and for
/// the Boost track the boost runs and is remembered so its follow-ups can be offered later.
///
/// A GM grant is the one thing that may overwrite a settled record — that is the whole point of it — so
/// the "already chosen" refusal lives in [`claim`] for a player's own choice and is bypassed here when a
/// GM is granting.
fn take_track(player: Player<'_>, source: GossipSource, track: menu::Track) {
    if track.offer_key().is_some_and(|key| !setting::flag(key)) {
        player.close_gossip();
        return;
    }
    match track {
        // Declining and taking an Aura are the same act — settle the character with whatever this track
        // carries, which for declining is nothing at all. `Track::aura` is the single place that mapping
        // lives, so it cannot drift from the menu.
        menu::Track::Aura(_) | menu::Track::Decline => {
            claim(player, track.aura(), ClaimSource::Chosen);
            // The end of the flow: the choice is made and there is nothing further to show. Without
            // this the confirm page stays on screen and the click reads as having done nothing.
            player.close_gossip();
        }
        menu::Track::Boost => {
            // Re-checked at the last moment, because the grant cannot be taken back. Only reachable if
            // a GM opens the menu on a character carrying an Aura this build cannot read.
            if !may_receive_handouts(player) {
                player.send_message("This character's Aura cannot be boosted.");
                player.close_gossip();
                return;
            }
            // The Aura after a boost is Normal — the boost changed the starting point, not the pace.
            // A boosted character carries no Aura: the boost changed where it started, not how it
            // is played, so the realm's own rates apply from here on.
            claim(player, None, ClaimSource::Chosen);
            boost::boost_character(player);
            mark_boosted(player);
            // Boosting is the one track that continues: hand straight over to the BiS and teleport
            // menu, which replaces the confirm page. Only close if the operator disabled it.
            // `Choice`, not `GmGrant`: `mark_boosted` above is what earned the services here, and a
            // grant recorded on top of it would claim a GM handed over something the character took.
            if !open_boost_services(player, source, menu::MenuKind::Choice) {
                player.close_gossip();
            }
        }
    }
}

/// Records that this character took the Boost track, so its follow-ups can be offered later.
///
/// Written after the boost has actually run, so the flag means "was boosted" rather than "asked to be".
fn mark_boosted(player: Player<'_>) {
    let guid = player.guid();
    if let Loaded::Claimed(mut record) = load(guid) {
        record.boosted = true;
        save(guid, &record);
        push_state(player, &record);
    }
}

/// Sends the confirm page for one track: the consequences, then the irreversible yes.
///
/// Two steps because the choice cannot be taken back, and a single misclick must not decide a
/// character's whole life.
fn open_confirm_menu(player: Player<'_>, source: GossipSource, track: menu::Track) {
    player.send_message(track.consequences());
    // Name the actual level on the boost's page. The menu texts are `const` (so they cannot
    // interpolate), and "max level" is vaguer than a player deciding something irreversible deserves.
    if track == menu::Track::Boost {
        player.send_message(&format!(
            "You will be raised to level {}.",
            boost::max_level(),
        ));
    }
    GossipMenu::new(menu_id())
        .item(
            Icon::Trainer,
            format!("Yes - {}", track.summary()),
            menu::SENDER_CONFIRM,
            track.action(),
        )
        .item(Icon::Chat, "[Back]", menu::SENDER_BACK, menu::ACTION_BACK)
        .send(player, source);
}

/// Who a GM's command should act on: their selection when it is a player, otherwise themselves.
///
/// The core's own convention for a GM target, and the reason nothing/creature both fall back the same
/// way — a GM with a wolf selected typing a command about a character means themselves, not the wolf.
/// upstream: `ChatHandler::getSelectedPlayer` / the `gm_player_target` selection-or-self rule.
fn gm_target(issuer: Player<'_>) -> Player<'_> {
    player_by_guid(issuer.selection()).unwrap_or(issuer)
}

/// The installer-allocated gossip menu id, or `0` (the client's own default menu) if the lookup fails —
/// which would mean the plugin was never installed, and is logged by the host at load.
fn menu_id() -> u32 {
    host::lookup_id(IdKind::GossipMenu, MENU_NAME).unwrap_or(0)
}

// ---- the addon push -------------------------------------------------------------------------

/// Pushes this character's state to their client addon. Cosmetic: a client with no addon ignores it.
fn push_state(player: Player<'_>, record: &CharacterRuleset) {
    player.send_addon_message(
        wire::PREFIX,
        &wire::state_frame(record::aura_token(record.aura)),
        AddonChannel::Party,
    );
}

// ---- the operator verb ----------------------------------------------------------------------

/// `.ruleset` — see the crate docs. Every state-changing sub-verb is tier-gated here, because a plugin
/// verb bypasses the core command table's own gate entirely.
///
/// Every sub-verb acts on the **issuing** character. A plugin has no name-to-guid lookup and no
/// selection accessor, so there is no honest way to target someone else yet; targeting another
/// character needs one of those added to the contract first, and pretending otherwise would silently
/// edit the wrong record.
fn command(player: Player<'_>, args: &str) {
    let mut words = args.split_whitespace();
    let Some(verb) = words.next() else {
        return report_own(player);
    };
    let gm = rules::may_administer(player.gm_level());
    match verb {
        // Below the tier, an operator verb answers exactly as the core command table does for a
        // command above your rank: "no such command", never "no permission". An ordinary player must
        // not learn that a privileged verb exists by being refused it.
        "set" | "unclaim" if !gm => {
            player.send_message("There is no such command.");
        }
        "set" => match words.next().and_then(Aura::parse) {
            Some(aura) => set_by_gm(player, aura),
            None => player.send_message(USAGE_SET),
        },
        "unclaim" => unclaim_by_gm(player),
        _ => player.send_message(USAGE),
    }
}

/// Usage for the whole verb.
const USAGE: &str = "Usage: .ruleset | .ruleset set boosted | .ruleset unclaim  (the last two act on \
     YOUR character and need administrator)";

/// Usage for `set` alone.
const USAGE_SET: &str = "Usage: .ruleset set boosted";

/// Reports the issuing character's own ruleset and death state. Available to anyone.
fn report_own(player: Player<'_>) {
    match load(player.guid()) {
        Loaded::Unclaimed => {
            player.send_message(
                "You have no Aura yet, and are playing at Normal rates. Choose one now - the first \
                 thing you earn will lock this character into Normal permanently.",
            );
            open_menu(player, GossipSource::SelfMenu, menu::MenuKind::Choice);
        }
        Loaded::Claimed(record) => {
            let mut line = format!("Aura: {}", record::aura_label(record.aura));
            if record.chosen_by_gm {
                line.push_str(" (set by a GM)");
            }
            if record.overrides > 0 {
                line.push_str(&format!(", overridden {}x", record.overrides));
            }
            player.send_message(&line);
        }
    }
}

/// Overrides the issuing character's Aura, bumping the audit counter.
fn set_by_gm(player: Player<'_>, aura: Aura) {
    let guid = player.guid();
    let overrides = match load(guid) {
        Loaded::Claimed(record) => record.overrides.saturating_add(1),
        Loaded::Unclaimed => 0,
    };
    state::persisted::<u8>(&record::claimed_key(guid)).set(1);
    let record = CharacterRuleset {
        aura: Some(aura),
        chosen_by_gm: true,
        overrides,
        ..CharacterRuleset::default()
    };
    save(guid, &record);
    player.send_message(&format!("Aura set to {}.", aura.label()));
    log::warn(&format!(
        "GM (guid {guid}, tier {}) set its own aura to {} — override #{overrides}",
        player.gm_level(),
        aura.token(),
    ));
    push_state(player, &record);
}

/// Wipes the record *and* the sentinel, so the character is offered the choice afresh. The only path
/// that removes a sentinel.
fn unclaim_by_gm(player: Player<'_>) {
    let guid = player.guid();
    state::persisted::<CharacterRuleset>(&record::record_key(guid)).clear();
    state::persisted::<u8>(&record::claimed_key(guid)).clear();
    player.send_message("Aura cleared. You will be asked to choose again.");
    log::warn(&format!(
        "GM (guid {guid}, tier {}) unclaimed its own aura",
        player.gm_level(),
    ));
    open_menu(player, GossipSource::SelfMenu, menu::MenuKind::Choice);
}
