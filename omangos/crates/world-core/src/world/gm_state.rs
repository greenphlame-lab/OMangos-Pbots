//! Per-map GM-command state and handlers, extracted from [`MapState`](super::MapState).
//!
//! The four session-scoped sets/maps the GM commands maintain — who is in GM mode, who is
//! unkillable, who is invisible, and each GM's saved recall position — grouped into one owned
//! [`GmState`] sub-struct, alongside the ~26 off-tick GM-command handlers (`.gm` chat commands:
//! teleport, revive, lookup, modify, cheats, …) as module free fns over `&mut MapState`. The
//! handlers fire on GM chat input, never on the 20 Hz tick. Byte-identical relocations (`self`
//! -> `world` rename + rustfmt reflow only).

use std::collections::{HashMap, HashSet};

use db::PgPool;
use shared::ObjectGuid;

use crate::entities::Position;
use crate::lang;
use crate::printf::FmtArg;

use super::MapState;
use super::path_templates::{NodeEdit, PathKey, WaypointOrigin};
use super::{
    Entity, MapCommand, PowerKind, chat_wire, commands, entities, npc, power_kind, quests, raw,
    update,
};

/// A map's session-scoped GM-command state (nothing here is persisted).
///
/// **Every entry here outlives the map it was set on.** Upstream keeps all of it on the
/// `WorldSession` (GM mode) or in the `Player`'s `m_ExtraFlags` word and recall members, and
/// `Player::TeleportTo` moves that object between maps rather than rebuilding it. These tables are
/// therefore a map-local *copy*: the world registry's `OnlinePlayer` holds the authoritative value
/// between maps, each toggle mirrors up to it with a `WorldCommand::Set*`, and
/// [`EnterState`](super::EnterState) re-seeds the copy on the next entry. `drop_session_state`
/// clears every one of them when the player leaves, and the registry entry dies at logout — which is
/// where the flags really end, since `SaveToDB` writes `extra_flags` but `LoadFromDB` restores only
/// `GM_ON` / `GM_INVISIBLE` / `GM_ACCEPT_TICKETS` / `GM_CHAT` / `ACCEPT_WHISPERS` from it, and even those only
/// through the `GM.*` config switches.
#[derive(Default)]
pub(crate) struct GmState {
    /// Players in GM mode: invulnerable, ignored by aggro, barred from combat.
    /// upstream: `Player::SetGameMaster` (session-scoped, not persisted).
    pub(crate) mode: HashSet<ObjectGuid>,
    /// Players under `.gm unkillable`: damage cannot drop them below 1 HP, but they still
    /// fight and take hits (unlike `gm_mode`). The damage clamp shares the creature
    /// `death_prevented` path — this is the player half of `IsPreventingDeath`. Session-scoped,
    /// not persisted. upstream: `PLAYER_EXTRA_GM_UNKILLABLE` (`Player::SetDeathPrevention`).
    pub(crate) unkillable: HashSet<ObjectGuid>,
    /// Players hidden via `.gm visible off`: ordinary players cannot see them (they get an
    /// object-destroy), but GM observers still do. Session-scoped, not persisted. upstream:
    /// `PLAYER_EXTRA_GM_INVISIBLE` (`Player::SetGMVisible`).
    pub(crate) invisible: HashSet<ObjectGuid>,
    /// The pre-teleport position a GM can jump back to with `.recall`, saved before each GM
    /// teleport. Session-scoped (not persisted across logout, unlike upstream's `m_recall*`).
    /// upstream: `Player::SaveRecallPosition`.
    pub(crate) recall_points: HashMap<ObjectGuid, Position>,
    /// Players under `.taxicheat on`: every flight node is offered and boardable without the
    /// character learning any of them. Purely a runtime overlay — the persisted taximask is never
    /// touched, so turning the cheat off leaves the legitimately discovered nodes intact.
    ///
    /// Like every field beside it this is **session**-scoped rather than map-scoped: upstream keeps
    /// it in the `Player`'s `m_ExtraFlags` word, which a teleport carries rather than rebuilds. The
    /// world registry's `OnlinePlayer::taxi_cheat` holds it between maps and re-seeds this set on
    /// entry; it is still dropped on logout, since `extra_flags` is written to the database but the
    /// taxi bit is never read back out of it.
    ///
    /// upstream: `PLAYER_EXTRA_TAXICHEAT` (`Player::SetTaxiCheater` / `Player::isTaxiCheater`).
    pub(crate) taxi_cheat: HashSet<ObjectGuid>,
    /// Which auction house the `.auction` family has pointed a GM at: `0` own (the default, and what
    /// an absent entry means), `-1` the enemy faction's, `1` the neutral/goblin one.
    ///
    /// It lives here rather than on `Player` because upstream stores it in the very same
    /// `m_ExtraFlags` word as the GM flags beside it — `PLAYER_EXTRA_AUCTION_ENEMY` /
    /// `PLAYER_EXTRA_AUCTION_NEUTRAL` sit next to `PLAYER_EXTRA_GM_INVISIBLE` — and is likewise
    /// session-scoped rather than persisted.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::GetAuctionAccessMode` /
    /// `SetAuctionAccessMode` (:965-974)
    pub(crate) auction_access_mode: HashMap<ObjectGuid, i8>,
}

/// The `mangos_string` text of `entry` at `player`'s session locale, with `args` substituted.
///
/// The resolver every converted GM reply goes through, and the reason a handler no longer spells
/// its own English: the row comes from the database, so a realm operator can reword it and a
/// non-`enUS` session reads its own `content_locN`. `args` transcribes the upstream
/// `PSendSysMessage` argument list left to right — see [`crate::printf`] for what happens when the
/// row and the arguments disagree.
///
/// A player who has left the map resolves at the default locale rather than not resolving at all:
/// the caller is about to drop the message anyway, and a missing session must not be the thing
/// that decides which language a message is in.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::GetMangosString` (:959) →
/// classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GetMangosString` (:8559)
pub(crate) fn gm_string(
    world: &MapState,
    player: ObjectGuid,
    entry: i32,
    args: &[FmtArg<'_>],
) -> String {
    let locale = match world.sim.map.get(player) {
        Some(Entity::Player(session)) => session.locale,
        _ => crate::locales::DEFAULT_LOCALE,
    };
    world
        .sim
        .script_services
        .mangos_strings
        .format(entry, locale, args)
}

/// [`gm_string`] sent as a system-channel line — the `PSendSysMessage(entry, ...)` counterpart.
/// With an empty `args` it is `SendSysMessage(entry)`.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::PSendSysMessage(int32 entry, ...)`
/// (:1194) / `ChatHandler::SendSysMessage(int32 entry)` (:1189)
pub(crate) fn gm_reply_lang(
    world: &mut MapState,
    player: ObjectGuid,
    entry: i32,
    args: &[FmtArg<'_>],
) {
    let text = gm_string(world, player, entry, args);
    gm_reply(world, player, text);
}

/// A system-channel chat line to one player (GM command replies).
/// upstream: `ChatHandler::SendSysMessage`.
pub(crate) fn gm_reply(world: &mut MapState, player: ObjectGuid, text: impl Into<String>) {
    let (opcode, body) = chat_wire::system_line(&text.into());
    world.send_raw(player, opcode, body);
}

/// The unit a GM command acts on: the player's selection when it is still on the map,
/// else themselves. upstream: `ChatHandler::getSelectedUnit` falling back to the player.
pub(crate) fn gm_target(world: &MapState, player_guid: ObjectGuid) -> ObjectGuid {
    world
        .sim
        .selections
        .get(&player_guid)
        .copied()
        .filter(|&target| world.sim.map.get(target).is_some())
        .unwrap_or(player_guid)
}

/// `LANG_NO_CHAR_SELECTED` (`mangos_string` 116), the refusal most `.modify` leaves send.
pub(crate) const NO_CHAR_SELECTED: &str = "No character selected.";
/// `LANG_PLAYER_NOT_FOUND` (`mangos_string` 499), the refusal the `ExtractPlayerTarget` leaves send.
pub(crate) const PLAYER_NOT_FOUND: &str = "Player not found!";
/// `LANG_SELECT_CHAR_OR_CREATURE` (`mangos_string` 1), the refusal the `.cast` sub-table and
/// `.cooldown list` send when nothing usable is selected.
pub(crate) const SELECT_CHAR_OR_CREATURE: &str = "You should select a character or a creature.";
/// `LANG_SELECTED_TARGET_NOT_HAVE_VICTIM` (`mangos_string` 579), `.cast target`'s refusal when the
/// selected creature is not fighting anybody.
pub(crate) const SELECTED_TARGET_NOT_HAVE_VICTIM: &str =
    "Selected player or creature not have victim.";

/// The selected UNIT for a command that refuses when there is none: the issuer when NOTHING is
/// selected, the selection when it is still on the map, and `None` when the selected guid has left
/// the world.
///
/// The distinction from [`gm_target`] is the last arm, and it is upstream's: `getSelectedUnit(true)`
/// returns the player only for an EMPTY selection guid, and `ObjectAccessor::GetUnit` — hence
/// `nullptr` — for a guid that no longer resolves. The leaves that call it (`.cast self`,
/// `.cooldown list`) then refuse rather than silently acting on the GM.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::getSelectedUnit` (:2171)
pub(crate) fn gm_unit_target(world: &MapState, player_guid: ObjectGuid) -> Option<ObjectGuid> {
    let Some(&selected) = world.sim.selections.get(&player_guid) else {
        return Some(player_guid);
    };
    world.sim.map.get(selected).is_some().then_some(selected)
}

/// The selected CREATURE, with no self-fallback and no reply — `getSelectedCreature()` looks the
/// selection guid up in the creature store, so an empty selection, a selected player and a stale
/// guid all answer `None` and the caller sends its own refusal. Unlike
/// [`gm_creature_target`], which spells one shared message for the `.npc` family.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::getSelectedCreature` (:2185)
pub(crate) fn gm_selected_creature(
    world: &MapState,
    player_guid: ObjectGuid,
) -> Option<ObjectGuid> {
    let &selected = world.sim.selections.get(&player_guid)?;
    matches!(world.sim.map.get(selected), Some(Entity::Creature(_))).then_some(selected)
}

/// The selected PLAYER for a `.modify`-style command: the issuer when NOTHING is selected, the
/// selection when it is a player still on the map, and `None` when the selection is a
/// creature/gameobject or has left the world.
///
/// The self-fallback is the empty-selection arm only. With a guid selected upstream returns
/// `sObjectMgr.GetPlayer(guid)`, which is null for anything that is not an online player, and the
/// leaves then refuse — a GM working on an NPC who types `.modify money 100000` must not have it
/// land on himself. The handlers that DO fall back to self on a non-player selection say so in
/// their own body (`if (!plTarget) plTarget = pl;`), so they call this and `.unwrap_or` it.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::getSelectedPlayer` (:2158)
pub(crate) fn gm_player_target(world: &MapState, player_guid: ObjectGuid) -> Option<ObjectGuid> {
    let Some(&selected) = world.sim.selections.get(&player_guid) else {
        return Some(player_guid);
    };
    matches!(world.sim.map.get(selected), Some(Entity::Player(_))).then_some(selected)
}

/// The target of a `[$name]` command: the named ONLINE player when a name is given, otherwise
/// [`gm_player_target`]'s selection-or-self. No refusal is sent — the caller spells its own.
///
/// The name is matched against this map's players only. Upstream's `ExtractPlayerTarget` searches
/// the realm-wide `ObjectAccessor`, so a name on another map resolves there and does not here; the
/// leaves that need the realm-wide reach (`.character rename`, `.reset <leaf> <name>`) hand the
/// name to the world registry instead. This helper is for the ones whose data lives on the map's
/// own in-memory character and therefore cannot be answered from anywhere else.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::ExtractPlayerTarget` (:2593), the
/// `Player**`-only form
pub(crate) fn gm_named_player_target(
    world: &MapState,
    player_guid: ObjectGuid,
    name: Option<&str>,
) -> Option<ObjectGuid> {
    let Some(name) = name else {
        return gm_player_target(world, player_guid);
    };
    world.sim.sessions.keys().copied().find(|&guid| {
        matches!(
            world.sim.map.get(guid),
            Some(Entity::Player(player)) if player.name.eq_ignore_ascii_case(name)
        )
    })
}

/// [`gm_player_target`] with the refusal its caller's upstream handler sends — the
/// `if (!chr) { SendSysMessage(...); SetSentErrorMessage(true); return false; }` prologue the
/// `.modify`/`.quest`/`.learn` family opens with, spelled once.
pub(crate) fn gm_player_target_or_reply(
    world: &mut MapState,
    player_guid: ObjectGuid,
    message: &str,
) -> Option<ObjectGuid> {
    let target = gm_player_target(world, player_guid);
    if target.is_none() {
        gm_reply(world, player_guid, message);
    }
    target
}

/// `ChatHandler::playerLink`: a player's name as the clickable chat link a GM reply names them by.
/// upstream: classic/src/game/Chat/Chat.h `ChatHandler::playerLink` (:807) via
/// `ChatHandler::GetNameLink`
pub(crate) fn player_link(name: &str) -> String {
    format!("|cffffffff|Hplayer:{name}|h[{name}]|h|r")
}

/// The random unusual land mount pool of `ModifyMountCommandHelper`, in upstream's order: rarer
/// mounts the higher the invoker's `security` (each tier falls through to the ones below it),
/// split by speed and, for the faction mounts, by the target's team.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::ModifyMountCommandHelper`
/// (:2038-2141)
fn random_mount_pool(security: u8, fast: bool, slow: bool, alliance: bool) -> Vec<u32> {
    let mut pool = Vec::new();
    // Mounts that were never obtainable and have unique properties.
    if security >= commands::security::ADMINISTRATOR && fast {
        pool.push(24_576); // Chromatic Mount
    }
    // Mounts that were never obtainable by players, cut during development.
    if security >= commands::security::GAMEMASTER {
        if fast {
            if alliance {
                pool.push(23_220); // Swift Dawnsaber
            }
        } else if slow {
            if alliance {
                pool.extend([
                    468,    // White Stallion
                    471,    // Palomino Stallion
                    6_896,  // Black Ram
                    6_897,  // Blue Ram
                    10_787, // Panther
                    10_788, // Leopard
                    10_790, // Tiger
                    10_792, // Spotted Panther
                    15_781, // Steel Mechanostrider
                    16_058, // Primal Leopard
                    16_059, // Tawny Sabercat
                    16_060, // Golden Sabercat
                    17_455, // Purple Mechanostrider
                    17_456, // Red & Blue Mechanostrider
                    17_458, // Fluorescent Green Mechanostrider
                ]);
            } else {
                pool.extend([
                    459,    // Gray Wolf
                    578,    // Black Wolf
                    581,    // Winter Wolf
                    8_980,  // Skeletal Horse
                    10_795, // Ivory Raptor
                    10_798, // Obsidian Raptor
                    18_363, // Riding Kodo
                ]);
            }
            pool.push(25_675); // Reindeer
        } else {
            pool.extend([
                10_800, // Summon Brown Tallstrider
                10_801, // Summon Gray Tallstrider
                10_802, // Summon Pink Tallstrider
                10_803, // Summon Purple Tallstrider
                10_804, // Summon Turquoise Tallstrider
            ]);
        }
    }
    // Mounts that were obtainable by players at some point in the past and are now extremely rare.
    if security >= commands::security::MODERATOR && fast {
        if alliance {
            pool.extend([
                15_779, // White Mechanostrider
                16_055, // Nightsaber
                16_056, // Frostsaber
                16_082, // Palomino Stallion
                16_083, // White Stallion
                17_459, // Icy Blue Mechanostrider
                17_460, // Frost Ram
                17_461, // Black Ram
            ]);
        } else {
            pool.extend([
                16_080, // Red Wolf
                16_081, // Arctic Wolf
                16_084, // Mottled Red Raptor
                17_450, // Ivory Raptor
                18_991, // Green Kodo
                18_992, // Teal Kodo
            ]);
        }
        pool.push(26_656); // Summon Black Qiraji Battle Tank
    }
    // Mounts that are obtainable by players but rare or somewhat restricted.
    if fast {
        pool.extend([
            17_229, // Winterspring Frostsaber
            17_481, // Deathcharger
            24_242, // Swift Razzashi Raptor
            24_252, // Swift Zulian Tiger
            25_859, // Reindeer
        ]);
    } else if slow {
        pool.push(25_858); // Reindeer
    } else {
        pool.push(30_174); // Riding Turtle
    }
    pool
}

/// `ModifyMountCommandHelper`: `gm` casts a random unusual land mount on `target` (`.modify
/// mount` on a selected player, `.gm mountup` on the GM). A target that outranks the GM under
/// `GM.LowerSecurity`, or one in flight, is refused. `speed` picks the pool's speed, else the
/// target's level does (`fast` from 60, `slow` from 40); the pool draws on the GM's security
/// level and the target's team. Mounts are tried in random order — one the target already holds,
/// or whose cast does not go off, is struck from the pool — and the first that the target casts
/// on itself (triggered, instant, raising no procs) is the one it gets: the GM is told
/// `LANG_YOU_GIVE_MOUNT`, the target `LANG_MOUNT_GIVED` when the GM is visible to them. An
/// exhausted pool is `LANG_NO_MOUNT`.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::ModifyMountCommandHelper`
/// (:2000-2163)
pub(crate) fn give_random_mount(
    world: &mut MapState,
    gm: ObjectGuid,
    target: ObjectGuid,
    speed: commands::MountSpeed,
) {
    use rand::Rng as _;
    let tier = |world: &MapState, who: ObjectGuid| match world.sim.map.get(who) {
        Some(Entity::Player(player)) => player.gm_level,
        _ => 0,
    };
    let (gm_tier, target_tier) = (tier(world, gm), tier(world, target));
    // `HasLowerSecurity(target)`. upstream: `ChatHandler::HasLowerSecurityAccount` (Chat.cpp:1103)
    if super::gm_target_outranks(&world.sim.config, gm_tier, target_tier, false) {
        gm_reply_lang(world, gm, lang::YOURS_SECURITY_IS_LOW, &[]);
        return;
    }
    // `target->IsTaxiFlying() || target->IsFlying()`.
    if world.sim.transport.taxi_flights.contains_key(&target)
        || super::continent::has_flying_movement_flag(world, target)
    {
        gm_reply_lang(world, gm, lang::YOU_IN_FLIGHT, &[]);
        return;
    }
    let (fast, slow) = match speed {
        commands::MountSpeed::Fast => (true, false),
        commands::MountSpeed::Slow => (false, true),
        commands::MountSpeed::ByLevel => {
            let level = world.sim.unit_level(target);
            (level >= 60, (40..60).contains(&level))
        }
    };
    let alliance = world.player_is_alliance(target);
    let mut pool = random_mount_pool(gm_tier, fast, slow, alliance);
    // `TRIGGERED_OLD_TRIGGERED | TRIGGERED_INSTANT_CAST | TRIGGERED_DO_NOT_PROC`, at the target.
    while !pool.is_empty() {
        let index = rand::rng().random_range(0..pool.len());
        let spell = pool.get(index).copied().unwrap_or_default();
        if !world.holds_aura(target, spell) {
            world.sim.cast.next_instant_cast = true;
            world.sim.cast.next_do_not_proc = true;
            let cast = super::cast_state::cast_triggered_at_unit(world, target, spell, target);
            // Both flags belong to this cast alone, even one refused before it read them.
            world.sim.cast.next_instant_cast = false;
            world.sim.cast.next_do_not_proc = false;
            if cast {
                let (target_name, gm_name) =
                    match (world.sim.map.get(target), world.sim.map.get(gm)) {
                        (Some(Entity::Player(target)), Some(Entity::Player(gm))) => {
                            (target.name.clone(), gm.name.clone())
                        }
                        _ => return,
                    };
                let target_link = player_link(&target_name);
                gm_reply_lang(
                    world,
                    gm,
                    lang::YOU_GIVE_MOUNT,
                    &[FmtArg::from(target_link.as_str())],
                );
                // `needReportToTarget`: never for self, and a hidden GM only to a target at or
                // above their tier. upstream: classic/src/game/Chat/Chat.cpp
                // `ChatHandler::needReportToTarget` (:3455) → `Player::IsVisibleGloballyFor`
                let visible = !world.sim.gm.invisible.contains(&gm) || gm_tier <= target_tier;
                if target != gm && visible {
                    let gm_link = player_link(&gm_name);
                    gm_reply_lang(
                        world,
                        target,
                        lang::MOUNT_GIVED,
                        &[FmtArg::from(gm_link.as_str())],
                    );
                }
                return;
            }
        }
        pool.swap_remove(index);
    }
    gm_reply_lang(world, gm, lang::NO_MOUNT, &[]);
}

/// The selected CREATURE for a `.npc` command, or `None` (with an error reply) when nothing or a
/// non-creature is selected. upstream: `getSelectedCreature` (the `.npc` handlers refuse without
/// one).
pub(crate) fn gm_creature_target(
    world: &mut MapState,
    player_guid: ObjectGuid,
) -> Option<ObjectGuid> {
    let target = gm_target(world, player_guid);
    if matches!(world.sim.map.get(target), Some(Entity::Creature(_))) {
        Some(target)
    } else {
        gm_reply(world, player_guid, "Select a creature first.");
        None
    }
}

/// `.npc additem <item> [maxcount] [incrtime]`: validates the row the `IsVendorItemValid` way,
/// appends it to the selected creature's live `npc_vendor` list, and persists it.
///
/// **This writes content, permanently.** The row goes into `vanilla.npc_vendor` keyed by the
/// creature's *entry*, so it appears on every spawn of that creature on the realm and survives
/// restarts. A mistyped item id is undone with `.npc delitem <that id>`; a mistyped
/// maxcount/incrtime needs a `delitem` followed by a fresh `additem`.
///
/// Note the command does NOT require the selection to be a vendor — upstream's only creature gate
/// here is that a `creature_template` row exists for the selected entry, which is why an
/// unselected `.npc additem` (vendor entry `0`) answers `LANG_COMMAND_VENDORSELECTION`. `.npc
/// delitem` is the one with the `isVendor()` test.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleNpcAddVendorItemCommand` (:1709)
/// → `ObjectMgr::IsVendorItemValid` / `ObjectMgr::AddVendorItem`
pub(crate) fn gm_npc_add_vendor_item(
    world: &mut MapState,
    player_guid: ObjectGuid,
    item: u32,
    max_count: u32,
    incr_time: u32,
) {
    // upstream: `getSelectedCreature()`; `vendor_entry` is 0 with nothing selected, and
    // `IsVendorItemValid`'s first gate — `GetCreatureTemplate(vendor_entry)` — then fails. A live
    // creature always has a template, so the two collapse into this one lookup.
    let Some(target) = gm_selected_creature(world, player_guid) else {
        return gm_reply_lang(world, player_guid, lang::COMMAND_VENDORSELECTION, &[]);
    };
    let Some(Entity::Creature(creature)) = world.sim.map.get(target) else {
        return gm_reply_lang(world, player_guid, lang::COMMAND_VENDORSELECTION, &[]);
    };
    let (entry, template) = (creature.entry, creature.vendor_template);
    // upstream: `if (!GetItemPrototype(item_id))` → LANG_ITEM_NOT_FOUND (`mangos_string` 207).
    // The loader fills names and infos from one row set, so a known item always has a name.
    let Some(name) = world
        .sim
        .loot_state
        .store
        .item_name(item)
        .map(str::to_owned)
    else {
        return gm_reply_lang(
            world,
            player_guid,
            lang::ITEM_NOT_FOUND,
            &[FmtArg::from(item)],
        );
    };
    // upstream: the two stock-consistency gates, whose messages are literals rather than
    // `mangos_string` rows — including the `<>=` typo in the second, kept verbatim.
    if max_count > 0 && incr_time == 0 {
        return gm_reply(
            world,
            player_guid,
            format!("MaxCount!=0 ({max_count}) but IncrTime==0"),
        );
    }
    if max_count == 0 && incr_time > 0 {
        return gm_reply(world, player_guid, "MaxCount==0 but IncrTime<>=0");
    }
    // upstream: `vItems->FindItem` then `tItems->GetItem` — two lookups, one message for a player
    // (LANG_ITEM_ALREADY_IN_LIST, `mangos_string` 210), so the combined list answers both.
    if world
        .sim
        .npc_store
        .vendor_items(entry, template)
        .iter()
        .any(|row| row.item == item)
    {
        return gm_reply_lang(
            world,
            player_guid,
            lang::ITEM_ALREADY_IN_LIST,
            &[FmtArg::from(item)],
        );
    }
    // upstream: `countItems > std::numeric_limits<uint8>::max()` → LANG_COMMAND_ADDVENDORITEMITEMS
    // (`mangos_string` 280 — whose text says "max 128" while the code compares against 255; the
    // discrepancy lives in the row now, so a realm that dislikes it can simply fix the row).
    let (own, shared) = world.sim.npc_store.vendor_item_counts(entry, template);
    if own.saturating_add(shared) > 255 {
        return gm_reply_lang(world, player_guid, lang::COMMAND_ADDVENDORITEMITEMS, &[]);
    }
    world
        .sim
        .npc_store
        .add_vendor_item(entry, item, max_count, incr_time);
    // Keyed by vendor entry so an `additem`/`delitem` pair on one vendor can never race.
    let pool = world.sim.pool.clone();
    crate::persist::submit(u64::from(entry), async move {
        if let Err(err) = npc::insert_vendor_item(&pool, entry, item, max_count, incr_time).await {
            tracing::error!(entry, item, ?err, "could not persist an added vendor item");
        }
    });
    // LANG_ITEM_ADDED_TO_LIST (`mangos_string` 206). Four arguments in upstream's order — item,
    // name, maxcount, incrtime — where the three integers are interchangeable-looking and only
    // this ordering is right.
    gm_reply_lang(
        world,
        player_guid,
        lang::ITEM_ADDED_TO_LIST,
        &[
            FmtArg::from(item),
            FmtArg::from(name.as_str()),
            FmtArg::from(max_count),
            FmtArg::from(incr_time),
        ],
    );
}

/// `.npc delitem <item>`: drops the row from the selected vendor's live `npc_vendor` list and
/// deletes it from the table.
///
/// **This writes content, permanently** — the `DELETE` is not undoable except by re-typing the row
/// with `.npc additem`, which needs the original maxcount/incrtime. Only the creature's OWN list is
/// reachable: a row it inherits from its `npc_vendor_template` is refused with
/// `LANG_ITEM_NOT_IN_LIST`, exactly as upstream's `RemoveVendorItem` refuses it.
///
/// upstream: classic/src/game/Chat/Level2.cpp `ChatHandler::HandleNpcDelVendorItemCommand` (:1746)
/// → `ObjectMgr::RemoveVendorItem`
pub(crate) fn gm_npc_del_vendor_item(world: &mut MapState, player_guid: ObjectGuid, item: u32) {
    // upstream: `if (!vendor || !vendor->isVendor())` → LANG_COMMAND_VENDORSELECTION.
    let Some(target) = gm_selected_creature(world, player_guid) else {
        return gm_reply_lang(world, player_guid, lang::COMMAND_VENDORSELECTION, &[]);
    };
    let Some(Entity::Creature(creature)) = world.sim.map.get(target) else {
        return gm_reply_lang(world, player_guid, lang::COMMAND_VENDORSELECTION, &[]);
    };
    if creature.npc_flags & super::npcflag::VENDOR == 0 {
        return gm_reply_lang(world, player_guid, lang::COMMAND_VENDORSELECTION, &[]);
    }
    let entry = creature.entry;
    if !world.sim.npc_store.remove_vendor_item(entry, item) {
        // LANG_ITEM_NOT_IN_LIST (`mangos_string` 209).
        return gm_reply_lang(
            world,
            player_guid,
            lang::ITEM_NOT_IN_LIST,
            &[FmtArg::from(item)],
        );
    }
    let pool = world.sim.pool.clone();
    crate::persist::submit(u64::from(entry), async move {
        if let Err(err) = npc::delete_vendor_item(&pool, entry, item).await {
            tracing::error!(entry, item, ?err, "could not persist a deleted vendor item");
        }
    });
    // LANG_ITEM_DELETED_FROM_LIST (`mangos_string` 208). Upstream reads `pProto->Name1` without a
    // null check here — a vendor row for an item with no `item_template` crashes it; this prints
    // an empty name instead, which is the only place the two can differ.
    let name = world
        .sim
        .loot_state
        .store
        .item_name(item)
        .unwrap_or_default()
        .to_owned();
    gm_reply_lang(
        world,
        player_guid,
        lang::ITEM_DELETED_FROM_LIST,
        &[FmtArg::from(item), FmtArg::from(name.as_str())],
    );
}

/// Makes a creature speak arbitrary GM text (`.npc say|yell|textemote`, `kind` 0/1/2 — the
/// `CHAT_TYPE_*` numbering) to the players in that line's listen range (say scaled by the
/// speaker's AOI). upstream: `HandleNpcSay/Yell/TextEmoteCommand` → `MonsterSay` (de631b6ec) /
/// `MonsterYell` / `MonsterTextEmote`.
pub(crate) fn gm_npc_say(world: &mut MapState, creature: ObjectGuid, text: &str, kind: u8) {
    let Some(Entity::Creature(entity)) = world.sim.map.get(creature) else {
        return;
    };
    let (name, position) = (entity.name.clone(), entity.position);
    // `MONSTER_EMOTE` carries no sender guid at all — the speaker is named, not identified.
    // upstream: `ChatHandler::BuildChatPacket`'s first switch arm.
    let chat_type = match kind {
        1 => wire::server::chat::CHAT_MSG_MONSTER_YELL,
        2 => wire::server::chat::CHAT_MSG_MONSTER_EMOTE,
        _ => wire::server::chat::CHAT_MSG_MONSTER_SAY,
    };
    let (opcode, body) =
        chat_wire::ChatSpeaker::monster(chat_type, creature, name, None).plain(text);
    for observer in world.monster_chat_listeners(creature, &position, kind) {
        world.send_raw(observer, opcode, body.clone());
    }
}

/// A creature whispers `text` to a single player (`.npc whisper`): unlike say/yell/emote, only
/// the recipient sees it. upstream: `Creature::MonsterWhisper` (`CHAT_MSG_MONSTER_WHISPER`).
pub(crate) fn gm_npc_whisper(
    world: &mut MapState,
    creature: ObjectGuid,
    target: ObjectGuid,
    text: &str,
) {
    let Some(Entity::Creature(entity)) = world.sim.map.get(creature) else {
        return;
    };
    let (opcode, body) = chat_wire::ChatSpeaker::monster(
        wire::server::chat::CHAT_MSG_MONSTER_WHISPER,
        ObjectGuid::EMPTY,
        entity.name.clone(),
        Some(target),
    )
    .plain(text);
    world.send_raw(target, opcode, body);
}

pub(crate) fn gm_command(world: &mut MapState, player_guid: ObjectGuid, line: &str) {
    let command = match commands::parse(line) {
        Ok(command) => command,
        Err(commands::ParseError::Unknown) => {
            // upstream: LANG_NO_CMD.
            return gm_reply(world, player_guid, "There is no such command.");
        }
        Err(commands::ParseError::Usage(usage)) => {
            return gm_reply(world, player_guid, usage);
        }
    };
    let gm_level = match world.sim.map.get(player_guid) {
        Some(Entity::Player(player)) => player.gm_level,
        _ => return,
    };
    if gm_level < command.required_level() {
        // A leaf above the caller's tier is SKIPPED by `FindCommand` (`!isAvailable(table[i])
        // continue`), so the search falls off the end of the table and `ExecuteCommand` answers
        // `LANG_NO_CMD` — the same thing a typo gets. It never says "no permission", which would
        // tell an ordinary player that the command exists.
        //
        // Upstream distinguishes one case this flat parser cannot: a leaf under a parent table
        // (`.modify hp`) leaves the search inside the child list, so it answers `LANG_NO_SUBCMD`
        // plus the parent's available-sub-command list instead. Both are "no such command"
        // refusals; the port gives the top-level one for every leaf.
        // upstream: `ChatHandler::FindCommand` + `ChatHandler::ExecuteCommand` (LANG_NO_CMD).
        return gm_reply(world, player_guid, "There is no such command.");
    }
    world.run_gm_command(player_guid, command);
}

/// Clears `target`'s honor: resets the in-memory `HonorState`, pushes the honor UI update, and
/// wipes both the persisted honor row and the dated contribution log. The issuing GM's confirmation
/// belongs to the caller — `.reset honor <name>` may act on another map's resident. upstream:
/// `Player::ResetHonor` (`ClearHonorInfo` + the `character_honor_cp` delete).
pub(crate) fn gm_reset_honor(world: &mut MapState, target: ObjectGuid) {
    let Some(Entity::Player(player)) = world.sim.map.get_mut(target) else {
        return;
    };
    player.honor = crate::honor::HonorState::default();
    let (gender, drunk, snapshot) = (player.gender, player.drunk, player.honor);
    let (opcode, body) = update::honor_update(target, &snapshot, gender, drunk);
    world.send_raw(target, opcode, body);
    let (pool, counter) = (world.sim.pool.clone(), target.counter());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::save_honor(&pool, counter, &snapshot).await {
            tracing::error!(counter, ?err, "could not persist honor reset");
        }
        if let Err(err) = entities::delete_honor_cp(&pool, counter).await {
            tracing::error!(counter, ?err, "could not clear honor log");
        }
    });
}

/// The line a `.reset` leaf sends the CHARACTER it acted on, or `None` for the three leaves that
/// tell their target nothing.
///
/// `talents` and `spells` are `mangos_string` 216 / 215 verbatim; `taxinodes` is a string literal
/// upstream (it has no `mangos_string` row). `stats`, `level` and `honor` send their target nothing
/// at all — their handlers end on a bare `return true`.
///
/// upstream: classic/src/game/Chat/Level3.cpp the `ChatHandler(target).SendSysMessage(...)` calls
/// in `HandleResetTalentsCommand` (:4522), `HandleResetSpellsCommand` (:4497) and
/// `HandleResetTaxiNodesCommand` (:4553)
pub(crate) const fn reset_target_notice(leaf: commands::ResetLeaf) -> Option<&'static str> {
    match leaf {
        // LANG_RESET_TALENTS (mangos_string 216).
        commands::ResetLeaf::Talents => Some("Your talents have been reset."),
        // LANG_RESET_SPELLS (mangos_string 215).
        commands::ResetLeaf::Spells => Some("Your spells have been reset."),
        commands::ResetLeaf::TaxiNodes => Some("Your taxi nodes have been reset."),
        commands::ResetLeaf::Stats | commands::ResetLeaf::Level | commands::ResetLeaf::Honor => {
            None
        }
    }
}

/// The line the ISSUING GM gets once a `.reset` leaf landed on an ONLINE character.
///
/// `talents` and `spells` are `mangos_string` 213 / 211 verbatim and `taxinodes` is upstream's
/// literal; upstream sends all three only to a GM who is not the target. The other three have no
/// reference line at all — silence would make a successful `.reset stats` look like a dropped
/// command, so they keep this port's own confirmation (the same affordance `.honor addkill` has,
/// where upstream is likewise silent).
///
/// upstream: classic/src/game/Chat/Level3.cpp the `PSendSysMessage(LANG_RESET_*_ONLINE, ...)`
/// calls in `HandleResetTalentsCommand` (:4524), `HandleResetSpellsCommand` (:4499) and
/// `HandleResetTaxiNodesCommand` (:4555)
pub(crate) fn reset_online_confirmation(leaf: commands::ResetLeaf, name: &str) -> String {
    match leaf {
        // LANG_RESET_TALENTS_ONLINE (mangos_string 213).
        commands::ResetLeaf::Talents => format!("Talents of {name} reset."),
        // LANG_RESET_SPELLS_ONLINE (mangos_string 211).
        commands::ResetLeaf::Spells => format!("Spells of {name} reset."),
        commands::ResetLeaf::TaxiNodes => format!("Taxi nodes of {name} have been reset."),
        commands::ResetLeaf::Stats => format!("Stats of {name} reset for the current level."),
        commands::ResetLeaf::Level => format!("Level of {name} reset to the start level."),
        commands::ResetLeaf::Honor => format!("Honor of {name} reset."),
    }
}

/// The line the ISSUING GM gets when the named character was OFFLINE and the reset was deferred to
/// their next login by an `at_login` bit. Only the three leaves [`commands::ResetLeaf::
/// at_login_flag`] answers ever reach it; the other three refuse `LANG_PLAYER_NOT_FOUND` instead.
///
/// `talents` and `spells` are `mangos_string` 214 / 212 verbatim; `taxinodes` is upstream's literal.
///
/// upstream: classic/src/game/Chat/Level3.cpp the `PSendSysMessage(LANG_RESET_*_OFFLINE, ...)`
/// calls in `HandleResetTalentsCommand` (:4532), `HandleResetSpellsCommand` (:4504) and
/// `HandleResetTaxiNodesCommand` (:4563)
pub(crate) fn reset_offline_confirmation(leaf: commands::ResetLeaf, name: &str) -> String {
    match leaf {
        // LANG_RESET_TALENTS_OFFLINE (mangos_string 214).
        commands::ResetLeaf::Talents => format!("Talents of {name} will reset at next login."),
        // LANG_RESET_SPELLS_OFFLINE (mangos_string 212).
        commands::ResetLeaf::Spells => format!("Spells of {name} will reset at next login."),
        commands::ResetLeaf::TaxiNodes => {
            format!("Taxi nodes of {name} will be reset at next login.")
        }
        // Unreachable by construction: the caller only gets here after `at_login_flag()` answered
        // `Some`, which these three never do. The value is the refusal they WOULD get, so the
        // function stays total without an `unreachable!()`.
        commands::ResetLeaf::Stats | commands::ResetLeaf::Level | commands::ResetLeaf::Honor => {
            PLAYER_NOT_FOUND.to_owned()
        }
    }
}

/// Lights (`explored`) or clears an area's exploration bit for the caller, sending the
/// `PLAYER_EXPLORED_ZONES` field update and persisting via the existing save path. upstream:
/// `HandleShowAreaCommand` / `HandleHideAreaCommand`.
#[expect(clippy::similar_names)]
pub(crate) fn gm_set_area_explored(
    world: &mut MapState,
    player_guid: ObjectGuid,
    area: u32,
    explored: bool,
) {
    /// `PLAYER_EXPLORED_ZONES_1` (`UNIT_END` 188 + 0x39B), 64 words.
    const PLAYER_EXPLORED_ZONES_1: u16 = 188 + 0x39B;
    let Some((bit, _)) = world.sim.dbc.area_explore_info(area) else {
        return gm_reply(world, player_guid, format!("Unknown area {area}."));
    };
    let (word, mask) = ((bit / 32) as usize, 1_u32 << (bit % 32));
    let updated = match world.sim.map.get_mut(player_guid) {
        Some(Entity::Player(player)) => match player.explored_zones.get_mut(word) {
            Some(slot) => {
                if explored {
                    *slot |= mask;
                } else {
                    *slot &= !mask;
                }
                let new_word = *slot;
                Some((new_word, *player.explored_zones))
            }
            None => None,
        },
        _ => None,
    };
    let Some((new_word, words)) = updated else {
        return;
    };
    let field = PLAYER_EXPLORED_ZONES_1 + u16::try_from(word).unwrap_or(0);
    if let Some(body) = raw::values_update(player_guid, &[(field, new_word)]) {
        world.send_raw_update(player_guid, body);
    }
    let (pool, counter) = (world.sim.pool.clone(), player_guid.counter());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::save_explored_zones(&pool, counter, words).await {
            tracing::error!(counter, ?err, "could not persist explored zones");
        }
    });
    let verb = if explored { "explored" } else { "hidden" };
    gm_reply(world, player_guid, format!("Area {area} {verb}."));
}

/// Repositions a game object (`.gobject move`/`turn`): updates its position, orientation and
/// rotation quaternion in memory, re-sends it to nearby players, and persists the spawn row.
/// upstream: `GameObject::Relocate` + `UpdateRotationFields` + `SaveToDB`.
pub(crate) fn gm_move_gameobject(
    world: &mut MapState,
    object_guid: ObjectGuid,
    x: f32,
    y: f32,
    z: f32,
    orientation: f32,
) {
    let Some(Entity::GameObject(object)) = world.sim.map.get_mut(object_guid) else {
        return;
    };
    object.position.x = x;
    object.position.y = y;
    object.position.z = z;
    object.position.orientation = orientation;
    // upstream: UpdateRotationFields — the packed rotation is derived from the facing.
    object.rotation = [
        0.0,
        0.0,
        (orientation / 2.0).sin(),
        (orientation / 2.0).cos(),
    ];
    let at = object.position;
    for observer in world.players_near_pos(&at) {
        world.refresh(observer);
    }
    let (pool, counter) = (world.sim.pool.clone(), object_guid.counter());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) =
            entities::update_gameobject_spawn(&pool, counter, (x, y, z, orientation)).await
        {
            tracing::error!(counter, ?err, "could not persist game object move");
        }
    });
}

/// Swaps the selected player's gender: rewrites the `UNIT_FIELD_BYTES_0` gender byte, the
/// `PLAYER_BYTES_3` low word, and the display/native-display models (from the race+gender
/// display), and stores the new gender (persisted by the normal player save). upstream:
/// `HandleModifyGenderCommand` → `SetByteValue` + `InitDisplayIds`.
pub(crate) fn gm_set_gender(world: &mut MapState, player_guid: ObjectGuid, female: bool) {
    const UNIT_FIELD_BYTES_0: u16 = 36;
    const UNIT_FIELD_DISPLAYID: u16 = 131;
    const UNIT_FIELD_NATIVEDISPLAYID: u16 = 132;
    const PLAYER_BYTES_3: u16 = 195;
    // upstream: `HandleModifyGenderCommand` refuses with `LANG_PLAYER_NOT_FOUND` when nothing
    // resolves to a player.
    let Some(target) = gm_player_target_or_reply(world, player_guid, PLAYER_NOT_FOUND) else {
        return;
    };
    let new_gender = u8::from(female);
    let Some((race, class, current_gender, drunk)) = (match world.sim.map.get(target) {
        Some(Entity::Player(player)) => {
            Some((player.race, player.class, player.gender, player.drunk))
        }
        _ => None,
    }) else {
        return;
    };
    if current_gender == new_gender {
        return gm_reply(world, player_guid, "Gender is already set to that.");
    }
    let Some((display, _faction)) = world.sim.dbc.race_display_and_faction(race, new_gender) else {
        return gm_reply(
            world,
            player_guid,
            "No display model for that race and gender.",
        );
    };
    if let Some(Entity::Player(player)) = world.sim.map.get_mut(target) {
        player.gender = new_gender;
    }
    let power_byte: u32 = match power_kind(class) {
        PowerKind::Mana => 0,
        PowerKind::Rage => 1,
        PowerKind::Energy => 3,
    };
    // UNIT_FIELD_BYTES_0: race | class<<8 | gender<<16 | powertype<<24.
    let bytes_0 = u32::from(race)
        | (u32::from(class) << 8)
        | (u32::from(new_gender) << 16)
        | (power_byte << 24);
    world.broadcast_raw_near(
        target,
        &[
            (UNIT_FIELD_BYTES_0, bytes_0),
            (UNIT_FIELD_DISPLAYID, display),
            (UNIT_FIELD_NATIVEDISPLAYID, display),
        ],
    );
    // The two genders of a race are not the same size — a Tauren male renders at 1.35 and a
    // female at 1.25, with hitboxes to match — so the new model's scale and geometry follow it.
    // upstream: `InitDisplayIds`' `SetObjectScale(displayInfo->scale * modelData->Scale)` and the
    // `UpdateModelData()` inside `SetDisplayId`.
    world.refresh_object_scale(target);
    // PLAYER_BYTES_3 low word: gender | (drunk & 0xFFFE). upstream: the SetUInt16Value packing.
    let bytes_3 = u32::from(new_gender) | (u32::from(drunk) & 0xFFFE);
    if let Some(body) = raw::values_update(target, &[(PLAYER_BYTES_3, bytes_3)]) {
        world.send_raw_update(target, body);
    }
    gm_reply(
        world,
        player_guid,
        format!("Gender set to {}.", if female { "female" } else { "male" }),
    );
}

/// Sets a unit's active power pool to `value` (current and max) for a `.modify mana/rage/energy`,
/// in the field slot the class uses. upstream: the modify power handlers.
pub(crate) fn gm_set_power(
    world: &mut MapState,
    player_guid: ObjectGuid,
    _kind: PowerKind,
    value: u32,
) {
    const UNIT_POWER1: u16 = 23;
    const UNIT_MAXPOWER1: u16 = 29;
    // upstream: `HandleModifyMana/Rage/EnergyCommand` all open with the
    // `LANG_NO_CHAR_SELECTED` refusal.
    let Some(target) = gm_player_target_or_reply(world, player_guid, NO_CHAR_SELECTED) else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get_mut(target) else {
        return;
    };
    // The slot is the player's own power kind (mana 0, rage 1, energy 3), not the requested
    // one — a GM modifying a warrior's "mana" still writes its rage slot, like the client view.
    let offset: u16 = match power_kind(player.class) {
        PowerKind::Mana => 0,
        PowerKind::Rage => 1,
        PowerKind::Energy => 3,
    };
    player.max_power = value;
    player.power = value;
    world.broadcast_raw_near(
        target,
        &[
            (UNIT_POWER1 + offset, value),
            (UNIT_MAXPOWER1 + offset, value),
        ],
    );
}

/// Grants honor points to the selected player (`.modify honor`), refreshing the honor UI fields
/// and persisting. upstream: `HandleModifyHonorCommand` → award + the field write.
pub(crate) fn gm_add_honor(world: &mut MapState, player_guid: ObjectGuid, amount: i32) {
    // upstream: `HandleModifyHonorCommand` refuses with `LANG_PLAYER_NOT_FOUND`.
    let Some(target) = gm_player_target_or_reply(world, player_guid, PLAYER_NOT_FOUND) else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get_mut(target) else {
        return;
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "GM honor grants are small whole numbers"
    )]
    let honor = amount as f32;
    // The award ends in `UpdateHonor`, which re-buckets today/yesterday by date first.
    player.honor.roll_to(crate::world::honor_day_today());
    player.honor.award(honor.abs(), amount < 0, false);
    let (gender, drunk, snapshot) = (player.gender, player.drunk, player.honor);
    let (opcode, body) = update::honor_update(target, &snapshot, gender, drunk);
    world.send_raw(target, opcode, body);
    let (pool, counter) = (world.sim.pool.clone(), target.counter());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::save_honor(&pool, counter, &snapshot).await {
            tracing::error!(counter, ?err, "could not persist GM honor");
        }
    });
}

/// Sets the selected player's standing toward a faction to an absolute value (`.modify rep`),
/// by applying the delta from the current earned standing. upstream: `HandleModifyRepCommand`.
pub(crate) fn gm_set_reputation(
    world: &mut MapState,
    target: ObjectGuid,
    faction: u32,
    standing: i32,
) {
    let current = match world.sim.map.get(target) {
        Some(Entity::Player(player)) => player.reputations.get(&faction).copied().unwrap_or(0),
        _ => return,
    };
    world.modify_reputation(
        target,
        faction,
        standing - current,
        crate::hooks::ReputationSource::Absolute,
    );
}

/// Routes a `.bot` command to the playerbot population manager via the `BotControl` seam, then
/// acks the commander synchronously. The real outcome (login result / roster / not-found) is
/// delivered later by the manager as a system message — the control plane is asynchronous.
/// Replies that bots are disabled when no manager is wired (the `playerbots` feature is off).
/// upstream: `PlayerbotMgr::HandlePlayerbotMgrCommand`.
pub(crate) fn gm_bot(world: &mut MapState, player_guid: ObjectGuid, action: commands::BotAction) {
    use crate::bot_host::BotControlRequest;
    // `.bot self` and `.bot pol` target the commander's own live character, which lives on this
    // very map task alongside its bot host — handle synchronously in-map.
    if let commands::BotAction::SelfToggle { persist } = action {
        return gm_bot_self(world, player_guid, persist);
    }
    if let commands::BotAction::Policy(sub) = action {
        return gm_bot_policy(world, player_guid, &sub);
    }
    let Some(control) = world.sim.script_services.bot_control.as_ref() else {
        return gm_reply(
            world,
            player_guid,
            "Playerbots are disabled on this server.",
        );
    };
    let commander = player_guid.raw();
    let (request, ack) = match action {
        commands::BotAction::SelfToggle { .. } | commands::BotAction::Policy(_) => {
            unreachable!("handled above")
        }
        commands::BotAction::List => (
            BotControlRequest::List { commander },
            "Bot request queued: list.".to_owned(),
        ),
        commands::BotAction::Add(name) => (
            BotControlRequest::Add {
                commander,
                name: name.clone(),
            },
            format!("Bot request queued: add {name}."),
        ),
        commands::BotAction::Remove(name) => (
            BotControlRequest::Remove {
                commander,
                name: name.clone(),
            },
            format!("Bot request queued: remove {name}."),
        ),
        commands::BotAction::Init(name) => (
            BotControlRequest::Init {
                commander,
                name: name.clone(),
            },
            format!("Bot request queued: init {name}."),
        ),
        commands::BotAction::Factory { op, name } => (
            BotControlRequest::Factory {
                commander,
                name: name.clone(),
                op,
            },
            format!("Bot request queued: {op:?} {name}."),
        ),
        commands::BotAction::Always { name } => (
            BotControlRequest::Always {
                commander,
                name: name.clone(),
            },
            format!("Bot request queued: always {name}."),
        ),
        commands::BotAction::Ahbot(sub) => (
            BotControlRequest::Ahbot {
                commander,
                sub: sub.clone(),
            },
            if sub.is_empty() {
                "Bot request queued: ahbot.".to_owned()
            } else {
                format!("Bot request queued: ahbot {sub}.")
            },
        ),
    };
    control.submit(request);
    gm_reply(world, player_guid, ack);
}

/// `.bot self` / `.bot self login`: toggle bot AI on the commander's own character via this map's
/// bot host. Handled in-map (the player and its host share this task), so the reply is synchronous.
/// When `persist` (`login`), the choice is forwarded to the manager so the `selfbot` flag is
/// stored and re-attached on the next login; disabling always clears the flag. upstream: the
/// `self` arm of `PlayerbotMgr::HandlePlayerbotCommand`.
pub(crate) fn gm_bot_self(world: &mut MapState, player_guid: ObjectGuid, persist: bool) {
    use crate::bot_host::{BotControlRequest, SelfBotOutcome};
    let Some(host) = world.bot_host.as_mut() else {
        return gm_reply(
            world,
            player_guid,
            "Playerbots are disabled on this server.",
        );
    };
    let outcome = host.toggle_self_bot(player_guid.raw());
    // Persist the `selfbot` flag through the manager: set it on a `login`-enable, clear it on any
    // disable (so turning world off also stops the on-login re-attach). A plain enable without
    // `login` leaves the stored flag untouched.
    let persist_change = match outcome {
        SelfBotOutcome::Enabled if persist => Some(true),
        SelfBotOutcome::Disabled => Some(false),
        _ => None,
    };
    if let Some(on) = persist_change
        && let Some(control) = world.sim.script_services.bot_control.as_ref()
    {
        control.submit(BotControlRequest::PersistSelfBot {
            guid: player_guid.raw(),
            on,
        });
    }
    if matches!(outcome, SelfBotOutcome::Disabled) {
        // Hand the character back at a standstill: detaching the AI leaves the map-side follow
        // (the movement arbiter), any in-flight leg and the core travel job running, so a grouped
        // character kept trailing its master after "Disable player ai".
        let raw = player_guid.raw();
        world.bot_clear_travel_target(raw);
        crate::bot_host::MapAccess::stop_moving(world, raw);
    }
    let reply = match (outcome, persist) {
        (SelfBotOutcome::Enabled, false) => "Enable player ai",
        (SelfBotOutcome::Enabled, true) => "Enable player ai (on login)",
        (SelfBotOutcome::Disabled, _) => "Disable player ai",
        (SelfBotOutcome::FeatureDisabled, _) => "MapState-bot is disabled",
    };
    gm_reply(world, player_guid, reply);
    // Push fresh `"SMBRAIN"` state immediately so `SilvermoonBrain`'s Auto pill and status bar
    // reflect the new state without waiting for the next heartbeat.
    #[cfg(feature = "playerbots")]
    if let Some(host) = world.bot_host.take() {
        world.push_silvermoon_brain_for(host.as_ref(), player_guid, true);
        world.bot_host = Some(host);
    }
}

/// Handles `.bot pol <subcommand>` from `SilvermoonBrain` (Rotation pane + Policy sync).
///
/// Supported subcommands:
/// - `rotdefault`: replies with `"SMROT"` listing the character's actual class rotation (filtered
///   to spells the character currently knows), chunked as `R;...` / `+;...`.
/// - `rot clear`: clears the custom rotation priority list and replies with `"SMPOL"` `rb=`.
/// - `rot <Name:bits,...>` / `rot+ <Name:bits,...>`: sets or appends custom rotation rules on the
///   map's bot host and replies with `"SMPOL"` `rb=...`.
/// - `show`: pushes `"SMPOL"` (with any saved custom rotation) and `"SMBRAIN"`.
fn gm_bot_policy(world: &mut MapState, player_guid: ObjectGuid, raw: &str) {
    let sub = raw.trim();
    if sub.eq_ignore_ascii_case("rotdefault") {
        send_class_rotation_defaults(world, player_guid);
        send_policy_rotation_state(world, player_guid);
        return;
    }
    if sub.eq_ignore_ascii_case("rot clear") {
        if let Some(host) = world.bot_host.as_mut() {
            host.set_custom_rotation(player_guid.raw(), Vec::new(), false);
        }
        send_policy_rotation_state(world, player_guid);
        return;
    }
    if let Some(rest) = sub
        .strip_prefix("rot+ ")
        .or_else(|| sub.strip_prefix("rot "))
    {
        let append = sub.starts_with("rot+ ");
        let known_by_lower = known_player_spells_by_lower_name(world, player_guid);
        let mut entries = Vec::new();
        for part in rest.split(',') {
            let Some((name_raw, bits_raw)) = part.rsplit_once(':') else {
                continue;
            };
            let name = name_raw.trim();
            if name.is_empty() {
                continue;
            }
            let cond = bits_raw.trim().parse::<u32>().unwrap_or(0);
            let spell_id = known_by_lower
                .get(&name.to_ascii_lowercase())
                .copied()
                .unwrap_or(0);
            entries.push(crate::bot_host::CustomRotationEntry {
                spell_id,
                name: name.to_owned(),
                cond,
            });
        }
        if let Some(host) = world.bot_host.as_mut() {
            host.set_custom_rotation(player_guid.raw(), entries, append);
        }
        send_policy_rotation_state(world, player_guid);
        return;
    }
    if sub.eq_ignore_ascii_case("show") {
        send_policy_rotation_state(world, player_guid);
        #[cfg(feature = "playerbots")]
        if let Some(host) = world.bot_host.take() {
            world.push_silvermoon_brain_for(host.as_ref(), player_guid, true);
            world.bot_host = Some(host);
        }
    }
}

/// Maps lowercase spell name → highest known `spell_id` for `player_guid`.
fn known_player_spells_by_lower_name(
    world: &MapState,
    player_guid: ObjectGuid,
) -> std::collections::HashMap<String, u32> {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return std::collections::HashMap::new();
    };
    let ids: Vec<i32> = player
        .spells
        .iter()
        .filter_map(|&id| i32::try_from(id).ok())
        .collect();
    if ids.is_empty() {
        return std::collections::HashMap::new();
    }
    let rows: Vec<(i32, String)> = super::block_on_in_place(async {
        sqlx::query_as("SELECT id, spellname FROM vanilla.spell_template WHERE id = ANY($1)")
            .bind(&ids)
            .fetch_all(&world.sim.pool)
            .await
    })
    .unwrap_or_default();
    let mut by_name: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for (id, name) in rows {
        let Ok(id) = u32::try_from(id) else {
            continue;
        };
        let key = name.to_ascii_lowercase();
        let entry = by_name.entry(key).or_insert(0);
        if id > *entry {
            *entry = id;
        }
    }
    by_name
}

/// Pushes `"SMPOL"` with the player's current custom rotation (`rb=Name:bits,...`).
fn send_policy_rotation_state(world: &MapState, player_guid: ObjectGuid) {
    let entries = world
        .bot_host
        .as_ref()
        .map(|h| h.custom_rotation(player_guid.raw()))
        .unwrap_or_default();
    let rb = entries
        .iter()
        .map(|rule| format!("{}:{}", rule.name, rule.cond))
        .collect::<Vec<_>>()
        .join(",");
    world.send_player_addon(player_guid, "SMPOL", &format!("rb={rb}"));
}

/// Default combat rotation priority entry `(spell_name, silvermoon_cond_bits, trigger_label)`,
/// matching OMaNGOS's `crates/playerbot/src/classes/*.rs` rotations.
#[expect(
    clippy::too_many_lines,
    reason = "static Vanilla class rotation table across all 9 classes"
)]
fn default_class_rotation(class: u8) -> &'static [(&'static str, u32, &'static str)] {
    match class {
        // Warrior
        1 => &[
            ("Charge", 8, "opener"),
            ("Shield Wall", 4, "emergency"),
            ("Last Stand", 4, "emergency"),
            ("Pummel", 32, "interrupt"),
            ("Shield Bash", 32, "interrupt"),
            ("Execute", 2, "finisher"),
            ("Overpower", 16, "after dodge"),
            ("Revenge", 16, "after block/dodge/parry"),
            ("Shield Slam", 0, "primary"),
            ("Mortal Strike", 0, "primary"),
            ("Bloodthirst", 0, "primary"),
            ("Whirlwind", 64, "AoE"),
            ("Cleave", 64, "AoE"),
            ("Battle Shout", 1, "buff"),
            ("Rend", 1, "DoT"),
            ("Sunder Armor", 16, "armor debuff"),
            ("Heroic Strike", 0, "rage dump"),
        ],
        // Paladin
        2 => &[
            ("Divine Shield", 4, "emergency"),
            ("Lay on Hands", 4, "emergency"),
            ("Flash of Light", 4, "heal"),
            ("Holy Light", 4, "heal"),
            ("Hammer of Justice", 32, "stun/interrupt"),
            ("Hammer of Wrath", 2, "finisher"),
            ("Consecration", 64, "AoE"),
            ("Judgement", 0, "on cooldown"),
            ("Seal of Command", 1, "seal upkeep"),
            ("Seal of Righteousness", 1, "seal upkeep"),
            ("Seal of the Crusader", 1, "seal upkeep"),
            ("Exorcism", 16, "undead/demon"),
        ],
        // Hunter
        3 => &[
            ("Hunter's Mark", 1 | 8, "opener"),
            ("Mend Pet", 16, "pet injured"),
            ("Concussive Shot", 16, "slow"),
            ("Rapid Fire", 1 | 16, "burst"),
            ("Bestial Wrath", 1 | 16, "burst"),
            ("Serpent Sting", 1, "DoT"),
            ("Aimed Shot", 0, "primary"),
            ("Multi-Shot", 64, "AoE"),
            ("Arcane Shot", 0, "instant"),
            ("Auto Shot", 0, "ranged"),
            ("Raptor Strike", 16, "melee"),
            ("Mongoose Bite", 16, "melee proc"),
        ],
        // Rogue
        4 => &[
            ("Stealth", 8 | 16, "approach"),
            ("Garrote", 8 | 16, "stealth opener"),
            ("Ambush", 8 | 16, "stealth opener"),
            ("Cheap Shot", 8 | 16, "stealth opener"),
            ("Vanish", 4, "emergency"),
            ("Evasion", 4, "low health"),
            ("Adrenaline Rush", 1 | 16, "burst"),
            ("Blade Flurry", 64, "AoE"),
            ("Cold Blood", 1 | 16, "burst"),
            ("Kick", 32, "interrupt"),
            ("Riposte", 16, "after parry"),
            ("Slice and Dice", 1 | 256, "buff upkeep"),
            ("Eviscerate", 4 * 256, "finisher"),
            ("Rupture", 1 | (3 * 256), "DoT"),
            ("Backstab", 16, "from behind"),
            ("Hemorrhage", 0, "builder"),
            ("Sinister Strike", 0, "builder"),
        ],
        // Priest
        5 => &[
            ("Power Word: Shield", 1 | 4, "absorb"),
            ("Flash Heal", 4, "heal"),
            ("Renew", 1 | 4, "HoT"),
            ("Psychic Scream", 64, "AoE fear"),
            ("Shadow Word: Pain", 1, "DoT"),
            ("Vampiric Embrace", 1, "debuff"),
            ("Mind Blast", 0, "on cooldown"),
            ("Mind Flay", 0, "channel"),
            ("Smite", 0, "filler"),
            ("Shoot", 16, "wand"),
        ],
        // Shaman
        7 => &[
            ("Lesser Healing Wave", 4, "heal"),
            ("Healing Wave", 4, "heal"),
            ("Earth Shock", 32, "interrupt"),
            ("Flame Shock", 1, "DoT"),
            ("Stormstrike", 0, "melee"),
            ("Chain Lightning", 64, "AoE"),
            ("Lightning Bolt", 0, "primary"),
            ("Searing Totem", 16, "fire totem"),
            ("Lightning Shield", 1, "buff"),
        ],
        // Mage
        8 => &[
            ("Ice Barrier", 1 | 4, "absorb"),
            ("Frost Nova", 64, "root"),
            ("Counterspell", 32, "interrupt"),
            ("Cone of Cold", 64, "AoE"),
            ("Arcane Explosion", 64, "AoE"),
            ("Fire Blast", 0, "instant"),
            ("Pyroblast", 8, "opener"),
            ("Scorch", 0, "fast cast"),
            ("Frostbolt", 0, "primary"),
            ("Fireball", 0, "primary"),
            ("Arcane Missiles", 0, "channel"),
            ("Shoot", 16, "wand"),
        ],
        // Warlock
        9 => &[
            ("Death Coil", 4, "emergency"),
            ("Drain Life", 4, "heal drain"),
            ("Drain Soul", 2, "soul shard"),
            ("Curse of Agony", 1, "curse"),
            ("Corruption", 1, "DoT"),
            ("Siphon Life", 1, "DoT"),
            ("Immolate", 1, "DoT"),
            ("Shadowburn", 2, "finisher"),
            ("Searing Pain", 0, "fast cast"),
            ("Shadow Bolt", 0, "primary"),
            ("Shoot", 16, "wand"),
        ],
        // Druid
        11 => &[
            ("Barkskin", 4, "defensive"),
            ("Rejuvenation", 1 | 4, "HoT"),
            ("Regrowth", 4, "heal"),
            ("Healing Touch", 4, "heal"),
            ("Faerie Fire", 1, "debuff"),
            ("Moonfire", 1, "DoT"),
            ("Insect Swarm", 1, "DoT"),
            ("Starfire", 0, "primary"),
            ("Wrath", 0, "primary"),
            ("Ferocious Bite", 4 * 256, "finisher"),
            ("Rip", 1 | (3 * 256), "DoT"),
            ("Rake", 1, "bleed"),
            ("Claw", 0, "builder"),
            ("Maul", 0, "bear"),
        ],
        _ => &[],
    }
}

/// Sends `"SMROT"` chunked (`R;name:bits:trigger^...`, `+;...`) for `player_guid`'s actual class
/// rotation filtered to spells they currently know.
fn send_class_rotation_defaults(world: &MapState, player_guid: ObjectGuid) {
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let class = player.class;
    let known = known_player_spells_by_lower_name(world, player_guid);
    let table = default_class_rotation(class);
    let mut items: Vec<String> = table
        .iter()
        .filter(|(name, _, _)| known.contains_key(&name.to_ascii_lowercase()))
        .map(|(name, cond, trig)| format!("{name}:{cond}:{trig}"))
        .collect();
    if items.is_empty() {
        items = table
            .iter()
            .map(|(name, cond, trig)| format!("{name}:{cond}:{trig}"))
            .collect();
    }
    let mut prefix = "R;";
    let mut chunk = String::new();
    for item in items {
        let sep = if chunk.is_empty() { "" } else { "^" };
        if !chunk.is_empty() && chunk.len() + sep.len() + item.len() > 210 {
            world.send_player_addon(player_guid, "SMROT", &format!("{prefix}{chunk}"));
            chunk.clear();
            prefix = "+;";
        }
        if !chunk.is_empty() {
            chunk.push('^');
        }
        chunk.push_str(&item);
    }
    if !chunk.is_empty() || prefix == "R;" {
        world.send_player_addon(player_guid, "SMROT", &format!("{prefix}{chunk}"));
    }
}

/// Turns the `.taxicheat` flight-path override on or off for `player_guid`.
///
/// The cheat is a **runtime overlay**, exactly as upstream models it: a bit in the session's
/// `m_ExtraFlags` word that makes the flight map render every node and lets the activation gate
/// through, while `PlayerTaxi::m_taximask` — the character's genuinely discovered nodes — is never
/// read, written, or saved. The port previously wrote `u32::MAX` into the mask on `on` and `0` on
/// `off` **and persisted it**, so a single `.taxicheat off` permanently erased every flight path
/// the character had ever learned. Nothing here touches the mask or the database.
///
/// The bit is **session**-scoped, not map-scoped: upstream's `m_ExtraFlags` lives on the `Player`,
/// which a teleport carries rather than rebuilds, so the toggle is mirrored into the world-registry
/// online directory and handed back to whichever map the session enters next.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleTaxiCheatCommand` →
/// classic/src/game/Entities/Player.h `Player::SetTaxiCheater` (:950)
pub(crate) fn gm_taxi_cheat(world: &mut MapState, player_guid: ObjectGuid, on: bool) {
    if !matches!(world.sim.map.get(player_guid), Some(Entity::Player(_))) {
        return;
    }
    let was_on = if on {
        !world.sim.gm.taxi_cheat.insert(player_guid)
    } else {
        world.sim.gm.taxi_cheat.remove(&player_guid)
    };
    if on != was_on {
        world
            .sim
            .script_services
            .world
            .set_taxi_cheat(player_guid, on);
    }
    gm_reply(
        world,
        player_guid,
        if on {
            "All flight paths granted."
        } else {
            "Flight paths cleared."
        },
    );
}

/// Reveals (`on`) or hides the whole map for `.explorecheat`, sending the field words and
/// persisting. upstream: `HandleExploreCheatCommand`.
#[expect(clippy::similar_names)]
pub(crate) fn gm_explore_cheat(world: &mut MapState, player_guid: ObjectGuid, on: bool) {
    /// `PLAYER_EXPLORED_ZONES_1` (`UNIT_END` 188 + 0x39B), 64 words.
    const PLAYER_EXPLORED_ZONES_1: u16 = 188 + 0x39B;
    let word = if on { u32::MAX } else { 0 };
    let zones = {
        let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
            return;
        };
        *player.explored_zones = [word; 64];
        *player.explored_zones
    };
    for (index, value) in zones.iter().enumerate() {
        let field = PLAYER_EXPLORED_ZONES_1 + u16::try_from(index).unwrap_or(0);
        if let Some(body) = raw::values_update(player_guid, &[(field, *value)]) {
            world.send_raw_update(player_guid, body);
        }
    }
    let (pool, counter) = (world.sim.pool.clone(), player_guid.counter());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::save_explored_zones(&pool, counter, zones).await {
            tracing::error!(counter, ?err, "could not persist explore cheat");
        }
    });
    gm_reply(
        world,
        player_guid,
        if on {
            "Whole map revealed."
        } else {
            "Map exploration cleared."
        },
    );
}

/// Raises every known skill to its maximum for `.maxskill`. upstream: `HandleMaxSkillCommand`.
pub(crate) fn gm_max_skills(world: &mut MapState, player_guid: ObjectGuid) {
    // upstream: `HandleMaxSkillCommand` refuses with `LANG_NO_CHAR_SELECTED`.
    let Some(target) = gm_player_target_or_reply(world, player_guid, NO_CHAR_SELECTED) else {
        return;
    };
    // Refresh level-capped weapon/defense skills' max to level×5 first (the bug: a skill learned
    // below the current level kept a stale low max, so maxing `value` to that max left it low).
    // Professions/languages keep their own max. upstream: `HandleMaxSkillCommand` →
    // `UpdateSkillsToMaxSkillsForLevel` (`GetMaxSkillValueForLevel`).
    world.update_skills_for_level(target);
    // Gather (skill, refreshed-max) while only borrowing the player, then release the borrow
    // and drive `set_skill` per skill. `set_skill` raises the value to its max, sends the
    // client `skill_value_update`, and persists the change (the bug: the old loop mutated
    // `rank.value` in place and sent the wire update but never enqueued a DB write, so maxed
    // skills — professions/languages worst, since `update_skills_for_level` skips them —
    // reverted to their stored value on relog). Mirrors `advance_skills_to_max`.
    let Some(Entity::Player(player)) = world.sim.map.get(target) else {
        return;
    };
    // A zeroed rank is a REMOVED line holding its wire slot (upstream's `SKILL_DELETED`), not a
    // skill at 0 waiting to be maxed. upstream: the `SetSkill` walks skipping deleted entries.
    let targets: Vec<(u16, u16)> = player
        .skills
        .iter()
        .filter(|rank| rank.max != 0)
        .map(|rank| (rank.skill, rank.max))
        .collect();
    for (skill, max) in targets {
        world.set_skill(target, skill, max, max);
    }
}

/// Applies a resolved `.tele` destination: same-map teleports move the player; other maps
/// wait on map-transfer machinery and say so. upstream: `HandleTeleCommand`.
/// The shared destination check + teleport behind every `.go` flavour: validate the coordinates,
/// resolve the ground (or water) level when no z was given, save the recall position and port.
/// A `None` `map` means the caster's current one; a battleground destination is refused (upstream
/// rejects it in `HandleGoXYZCommand`, and the port extends that to every raw-coordinate flavour
/// because a battleground copy is only reachable through the queue).
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleGoHelper`
pub(crate) fn go_helper(
    world: &mut MapState,
    player_guid: ObjectGuid,
    map: Option<u32>,
    x: f32,
    y: f32,
    z: Option<f32>,
) {
    // upstream: MapManager::IsValidMapCoord — the world square is
    // MAX_NUMBER_OF_GRIDS/2 * SIZE_OF_GRIDS on each axis.
    const MAP_HALF_SIZE: f32 = 32.0 * 533.333_3;
    let Some(current) = world.sim.map.get(player_guid).map(Entity::position) else {
        return;
    };
    let map = map.unwrap_or(world.sim.map_id);
    // `MapEntry::IsBattleGround()` — `Map.dbc InstanceType == 3`. upstream: the explicit refusal in
    // `HandleGoXYZCommand`.
    if world.sim.dbc.map_instance_type(map) == Some(3) {
        return gm_reply(
            world,
            player_guid,
            format!("Map {map} is battleground or arena. Not allowed through XYZ command."),
        );
    }
    // The map must exist and the coordinates be finite and inside the world square.
    let coords_valid = world.sim.dbc.map_instance_type(map).is_some()
        && x.is_finite()
        && y.is_finite()
        && x.abs() <= MAP_HALF_SIZE
        && y.abs() <= MAP_HALF_SIZE
        && z.is_none_or(f32::is_finite);
    if !coords_valid {
        return gm_reply(
            world,
            player_guid,
            format!("Target map or coordinates is invalid (X: {x} Y: {y} MapId: {map})"),
        );
    }
    // No z given: take the destination's ground level. Only the caster's own map has its terrain
    // resident here, so a cross-map `.go xy` grounds against the destination's height tiles loaded
    // on demand, exactly as upstream's `sTerrainMgr.LoadTerrain(mapid)` does.
    // upstream: `map->GetWaterOrGroundLevel(x, y, MAX_HEIGHT, groundZ)`.
    let z = match z {
        Some(z) => z,
        None if map == world.sim.map_id => world.sim.height.height_at(x, y).unwrap_or(current.z),
        None => {
            let mut terrain = terrain::HeightMap::new(&world.sim.maps_root, map);
            terrain.height_at(x, y).unwrap_or(current.z)
        }
    };
    gm_teleport(world, player_guid, map, x, y, z, current.orientation);
}

/// `.go zonexy <x> <y> [areaid]` — the client-map percentage coordinates of a zone, converted to
/// world coordinates by that zone's `WorldMapArea.dbc` bounding box.
///
/// upstream: classic/src/game/Chat/Level1.cpp `ChatHandler::HandleGoZoneXYCommand`
pub(crate) fn go_zone_xy(
    world: &mut MapState,
    player_guid: ObjectGuid,
    x: f32,
    y: f32,
    area: Option<u32>,
) {
    let Some(current) = world.sim.map.get(player_guid).map(Entity::position) else {
        return;
    };
    let area = area.unwrap_or(current.zone);
    let known_area = world.sim.dbc.area_name(area).is_some();
    if !(0.0..=100.0).contains(&x) || !(0.0..=100.0).contains(&y) || !known_area {
        return gm_reply(
            world,
            player_guid,
            format!("Zone coordinates is invalid (X: {x} Y: {y} AreaId: {area})"),
        );
    }
    // The client's world map only draws parent zones, so a sub-area resolves to its zone first.
    // upstream: `areaEntry->zone ? GetAreaEntryByAreaID(areaEntry->zone) : areaEntry`.
    let zone = world.sim.dbc.area_zone(area);
    let map = world.sim.dbc.area_map(zone).unwrap_or(world.sim.map_id);
    let instanceable = world.sim.dbc.map_instance_type(map).unwrap_or(0) != 0;
    let converted = (!instanceable)
        .then(|| world.sim.dbc.zone_to_map_coordinates(zone, x, y))
        .flatten();
    let Some((world_x, world_y)) = converted else {
        let name = world.sim.dbc.area_name(area).unwrap_or("?").to_owned();
        return gm_reply(
            world,
            player_guid,
            format!("Zone {area} ({name}) is part of instanceable map {map}"),
        );
    };
    go_helper(world, player_guid, Some(map), world_x, world_y, None);
}

pub(crate) fn gm_teleport(
    world: &mut MapState,
    player_guid: ObjectGuid,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
    orientation: f32,
) {
    let Some(current) = world.sim.map.get(player_guid).map(Entity::position) else {
        return;
    };
    // Remember where we were so `.recall` can jump back. upstream: SaveRecallPosition.
    world.save_recall_position(player_guid, current);
    if map != world.sim.map_id {
        world.begin_far_teleport(
            player_guid,
            Position {
                map,
                x,
                y,
                z,
                orientation,
                ..current
            },
            None,
        );
        return;
    }
    world.teleport_player(
        player_guid,
        Position {
            x,
            y,
            z,
            orientation,
            ..current
        },
    );
}

/// Runs a `.lookup` search off-task and posts the matches back as system lines.
/// upstream: the `lookup` command table handlers (item/quest links match the client's
/// chat-link grammar, so they are clickable/shift-clickable).
// One query arm per lookup kind; the length is the search surface, not complexity.
#[expect(clippy::too_many_lines)]
pub(crate) fn gm_lookup(
    world: &mut MapState,
    player_guid: ObjectGuid,
    kind: commands::LookupKind,
    query: &str,
) {
    use commands::LookupKind;
    const LIMIT: i64 = 20;
    // The DBC-backed lookups answer synchronously.
    match kind {
        LookupKind::Skill => {
            use dbc::DbcTable;
            let needle = query.to_lowercase();
            let lines: Vec<String> = world
                .sim
                .dbc
                .skill_lines
                .rows()
                .iter()
                .filter(|row| row.display_name.en_gb.to_lowercase().contains(&needle))
                .take(20)
                .map(|row| format!("{} - {}", row.id.id, row.display_name.en_gb))
                .collect();
            return gm_lookup_reply(world, player_guid, lines);
        }
        LookupKind::Area => {
            use dbc::DbcTable;
            let needle = query.to_lowercase();
            let lines: Vec<String> = world
                .sim
                .dbc
                .area_tables
                .rows()
                .iter()
                .filter(|row| row.area_name.en_gb.to_lowercase().contains(&needle))
                .take(20)
                .map(|row| format!("{} - {}", row.id.id, row.area_name.en_gb))
                .collect();
            return gm_lookup_reply(world, player_guid, lines);
        }
        LookupKind::Faction => {
            use dbc::DbcTable;
            let needle = query.to_lowercase();
            let lines: Vec<String> = world
                .sim
                .dbc
                .factions
                .rows()
                .iter()
                .filter(|row| row.name.en_gb.to_lowercase().contains(&needle))
                .take(20)
                .map(|row| format!("{} - {}", row.id.id, row.name.en_gb))
                .collect();
            return gm_lookup_reply(world, player_guid, lines);
        }
        LookupKind::TaxiNode => {
            use dbc::DbcTable;
            let needle = query.to_lowercase();
            let lines: Vec<String> = world
                .sim
                .dbc
                .taxi_nodes
                .rows()
                .iter()
                .filter(|row| row.name.en_gb.to_lowercase().contains(&needle))
                .take(20)
                .map(|row| format!("{} - {}", row.id.id, row.name.en_gb))
                .collect();
            return gm_lookup_reply(world, player_guid, lines);
        }
        LookupKind::ItemSet => {
            use dbc::DbcTable;
            let needle = query.to_lowercase();
            let lines: Vec<String> = world
                .sim
                .dbc
                .item_sets
                .rows()
                .iter()
                .filter(|row| row.name.en_gb.to_lowercase().contains(&needle))
                .take(20)
                .map(|row| {
                    format!(
                        "{} - |cffffffff|Hitemset:{}|h[{}]|h|r",
                        row.id.id, row.id.id, row.name.en_gb
                    )
                })
                .collect();
            return gm_lookup_reply(world, player_guid, lines);
        }
        _ => {}
    }
    let pattern = format!("%{query}%");
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let result = match kind {
            LookupKind::Item => sqlx::query!(
                r#"SELECT entry AS "id!", name AS "name!" FROM vanilla.item_template
                           WHERE name ILIKE $1 ORDER BY entry LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| {
                        format!(
                            "{} - |cffffffff|Hitem:{}:0:0:0|h[{}]|h|r",
                            row.id, row.id, row.name
                        )
                    })
                    .collect::<Vec<_>>()
            }),
            // The plugin-aware union view: a host-allocated entry is otherwise undiscoverable, and
            // `.lookup creature` is how an operator finds the id to hand `.npc add`.
            LookupKind::Creature => sqlx::query!(
                r#"SELECT entry AS "id!", name AS "name!" FROM plugins.creature_template_all
                           WHERE name ILIKE $1 ORDER BY entry LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| format!("{} - {}", row.id, row.name))
                    .collect::<Vec<_>>()
            }),
            LookupKind::Object => sqlx::query!(
                r#"SELECT entry AS "id!", name AS "name!" FROM vanilla.gameobject_template
                           WHERE name ILIKE $1 ORDER BY entry LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| format!("{} - {}", row.id, row.name))
                    .collect::<Vec<_>>()
            }),
            LookupKind::Quest => sqlx::query!(
                r#"SELECT entry AS "id!", title AS "title!", questlevel
                           FROM vanilla.quest_template
                           WHERE title ILIKE $1 ORDER BY entry LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| {
                        format!(
                            "{} - |cffffffff|Hquest:{}:{}|h[{}]|h|r",
                            row.id, row.id, row.questlevel, row.title
                        )
                    })
                    .collect::<Vec<_>>()
            }),
            LookupKind::Spell => sqlx::query!(
                r#"SELECT id AS "id!", spellname AS "name!" FROM vanilla.spell_template
                           WHERE spellname ILIKE $1 ORDER BY id LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| {
                        format!(
                            "{} - |cffffffff|Hspell:{}|h[{}]|h|r",
                            row.id, row.id, row.name
                        )
                    })
                    .collect::<Vec<_>>()
            }),
            LookupKind::Tele => sqlx::query!(
                r#"SELECT name AS "name!" FROM vanilla.game_tele
                           WHERE name ILIKE $1 ORDER BY name LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| rows.into_iter().map(|row| row.name).collect::<Vec<_>>()),
            LookupKind::Event => sqlx::query!(
                r#"SELECT entry AS "id!", description AS "description!"
                           FROM vanilla.game_event
                           WHERE description ILIKE $1 ORDER BY entry LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| format!("{} - {}", row.id, row.description))
                    .collect::<Vec<_>>()
            }),
            LookupKind::Pool => sqlx::query!(
                r#"SELECT entry AS "id!", description AS "description!"
                           FROM vanilla.pool_template
                           WHERE description ILIKE $1 ORDER BY entry LIMIT $2"#,
                pattern,
                LIMIT,
            )
            .fetch_all(&pool)
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| format!("{} - {}", row.id, row.description))
                    .collect::<Vec<_>>()
            }),
            // answered synchronously above
            LookupKind::Skill
            | LookupKind::Area
            | LookupKind::Faction
            | LookupKind::TaxiNode
            | LookupKind::ItemSet => {
                return;
            }
        };
        match result {
            Ok(lines) => {
                let lines = if lines.is_empty() {
                    // upstream: LANG_COMMAND_NO*FOUND.
                    vec!["No matches found.".to_owned()]
                } else {
                    lines
                };
                let _ = tx.send(MapCommand::GmReply {
                    player: player_guid,
                    lines,
                });
            }
            Err(err) => tracing::error!(?err, "GM lookup query failed"),
        }
    });
}

/// Sends a synchronous lookup's lines (or the no-matches notice).
pub(crate) fn gm_lookup_reply(world: &mut MapState, player_guid: ObjectGuid, lines: Vec<String>) {
    if lines.is_empty() {
        return gm_reply(world, player_guid, "No matches found.");
    }
    for line in lines {
        gm_reply(world, player_guid, line);
    }
}

/// Forces every objective of a logged quest to its finished state.
/// upstream: `ChatHandler::HandleQuestCompleteCommand`.
pub(crate) fn gm_complete_quest(world: &mut MapState, player_guid: ObjectGuid, quest: u32) {
    let Some(template) = world.sim.quest_store.get(quest).cloned() else {
        return gm_reply(world, player_guid, format!("Unknown quest {quest}."));
    };
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return;
    };
    let Some(index) = player.quest_log.iter().position(|slot| slot.quest == quest) else {
        return gm_reply(world, player_guid, "That quest is not in the log.");
    };
    let Some(slot) = player.quest_log.get_mut(index) else {
        return;
    };
    for (count, &required) in slot.counts.iter_mut().zip(&template.req_creature_count) {
        *count = u8::try_from(required).unwrap_or(u8::MAX);
    }
    slot.explored = true;
    slot.fail_at = 0;
    slot.status = quests::status::COMPLETE;
    let (counts, status, fail_at) = (slot.counts, slot.status, slot.fail_at);
    let counter = player_guid.counter();
    world.send_quest_log_update(
        player_guid,
        &quests::log_slot_fields(
            index,
            quest,
            counts,
            quests::state_of(status),
            quests::timer_field(fail_at),
        ),
    );
    // Required items arrive too, so the turn-in actually accepts.
    // upstream: HandleQuestCompleteCommand's AddItem loop.
    for (&item, &required) in template.req_item.iter().zip(&template.req_item_count) {
        if item != 0
            && let Err(code) = world.give_item(player_guid, item, required.max(1))
        {
            world.inventory_fail(player_guid, code);
        }
    }
    let (opcode, body) = wire::server::quest_log::update_complete(quest);
    world.send_raw(player_guid, opcode, body);
    // The status was written straight into the slot rather than through the completion pass, so
    // the world-object refresh that pass would have done has to happen here.
    // upstream: `HandleQuestCompleteCommand` → `Player::CompleteQuest` → `SetQuestStatus`, which
    // ends in `UpdateForQuestWorldObjects()`.
    world.update_for_quest_world_objects(player_guid);
    let pool = world.sim.pool.clone();
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) =
            entities::save_quest(&pool, counter, quest, status, counts, true, fail_at).await
        {
            tracing::error!(counter, quest, ?err, "could not persist GM quest complete");
        }
    });
}

pub(crate) fn gm_revive(world: &mut MapState, player_guid: ObjectGuid) {
    // A plugin may forbid this character returning to life at all (a permadeath ruleset). The gate
    // needs the map state by value, which this `&mut` borrow is not, so re-enter through the command
    // loop; the arm asks the plugins and then calls `revive_player` if they allow it.
    //
    // `.revive` is gated on purpose rather than being an operator escape hatch: a ruleset plugin that
    // can be undone by any GM's reflex `.revive` is not a ruleset. A plugin that wants an override
    // owns one deliberately (its own verb), which is auditable in a way this would not be.
    #[cfg(feature = "plugins")]
    {
        world.request_revive_ghost(player_guid, crate::hooks::ResurrectMethod::GmRevive);
    }
    // GM `.revive` brings the player back at full health and power.
    // upstream: `HandleReviveCommand`'s `ResurrectPlayer(1.0f)` (Level3.cpp:3290).
    #[cfg(not(feature = "plugins"))]
    world.revive_player(player_guid, true);
}

/// One `game_tele` row, as the `.tele` family reads it. upstream: `GameTele`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GameTeleRow {
    /// The row's stored name — the `.tele name` confirmations echo THIS, not what was typed.
    pub(crate) name: String,
    /// `game_tele.map`.
    pub(crate) map: u32,
    /// `game_tele.position_x`.
    pub(crate) x: f32,
    /// `game_tele.position_y`.
    pub(crate) y: f32,
    /// `game_tele.position_z`.
    pub(crate) z: f32,
    /// `game_tele.orientation`.
    pub(crate) orientation: f32,
}

/// `LANG_COMMAND_TELE_NOTFOUND` (`mangos_string` 164).
pub(crate) const TELE_NOT_FOUND: &str = "Teleport location not found!";

/// Resolves a `game_tele` by name: an exact (case-insensitive) hit first, otherwise the first
/// location whose name starts with it — the same matcher the bare `.tele` and `.tele group` use,
/// read fresh because nothing caches this table.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GetGameTele`] (:8718)
///
/// # Errors
/// Returns the database error if the read fails.
pub(crate) async fn find_game_tele(
    pool: &PgPool,
    name: &str,
) -> Result<Option<GameTeleRow>, sqlx::Error> {
    let row = sqlx::query_as::<_, (String, i32, f32, f32, f32, f32)>(
        "SELECT name, map, position_x, position_y, position_z, orientation \
         FROM vanilla.game_tele \
         WHERE lower(name) = lower($1) OR lower(name) LIKE lower($1) || '%' \
         ORDER BY lower(name) = lower($1) DESC, name LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(name, map, x, y, z, orientation)| GameTeleRow {
        name,
        map: map.unsigned_abs(),
        x,
        y,
        z,
        orientation,
    }))
}

/// `.tele add`: records `position` as a new `game_tele` row named `name`, and returns the line the
/// GM sees. Refuses when the name already resolves to a location — upstream tests with the same
/// lookup the teleport uses, so a name that would be shadowed by an existing one is refused rather
/// than added unreachable.
///
/// The row's id is `max(id) + 1`, taken inside the INSERT so two GMs racing cannot collide.
///
/// upstream: classic/src/game/Chat/Level3.cpp [`ChatHandler::HandleTeleAddCommand`] (:4148) and
/// Globals/ObjectMgr.cpp [`ObjectMgr::AddGameTele`] (:8741)
pub(crate) async fn add_game_tele(pool: &PgPool, name: &str, position: Position) -> String {
    match find_game_tele(pool, name).await {
        // LANG_COMMAND_TP_ALREADYEXIST (`mangos_string` 462).
        Ok(Some(_)) => return "Teleport location already exists!".to_owned(),
        Ok(None) => {}
        Err(err) => {
            tracing::error!(?err, "could not check game_tele before .tele add");
            // LANG_COMMAND_TP_ADDEDERR (`mangos_string` 464).
            return "Teleport location NOT added: database error.".to_owned();
        }
    }
    let inserted = sqlx::query(
        "INSERT INTO vanilla.game_tele \
             (id, position_x, position_y, position_z, orientation, map, name) \
         SELECT COALESCE(MAX(id), 0) + 1, $1, $2, $3, $4, $5, $6 FROM vanilla.game_tele",
    )
    .bind(position.x)
    .bind(position.y)
    .bind(position.z)
    .bind(position.orientation)
    .bind(i32::try_from(position.map).unwrap_or(0))
    .bind(name)
    .execute(pool)
    .await;
    match inserted {
        // LANG_COMMAND_TP_ADDED (`mangos_string` 463).
        Ok(_) => "Teleport location added.".to_owned(),
        Err(err) => {
            tracing::error!(?err, "could not add a game_tele row");
            "Teleport location NOT added: database error.".to_owned()
        }
    }
}

/// `.tele del`: removes the `game_tele` row whose name matches EXACTLY (case-insensitively), and
/// returns the line the GM sees. Upstream's delete walks for `wnameLow == wname` only — no prefix
/// fallback — so a partial name deletes nothing rather than the wrong location.
///
/// upstream: classic/src/game/Chat/Level3.cpp [`ChatHandler::HandleTeleDelCommand`] (:4188) and
/// Globals/ObjectMgr.cpp [`ObjectMgr::DeleteGameTele`] (:8768)
pub(crate) async fn delete_game_tele(pool: &PgPool, name: &str) -> String {
    match sqlx::query("DELETE FROM vanilla.game_tele WHERE lower(name) = lower($1)")
        .bind(name)
        .execute(pool)
        .await
    {
        // LANG_COMMAND_TP_DELETED (`mangos_string` 465).
        Ok(done) if done.rows_affected() > 0 => "Teleport location deleted.".to_owned(),
        Ok(_) => TELE_NOT_FOUND.to_owned(),
        Err(err) => {
            tracing::error!(?err, "could not delete a game_tele row");
            TELE_NOT_FOUND.to_owned()
        }
    }
}

/// `VISUAL_WAYPOINT` — the creature entry a waypoint marker is summoned from.
/// upstream: classic/src/game/MotionGenerators/MotionMaster.h `#define VISUAL_WAYPOINT 1` (:43).
/// Live: `creature_template` entry 1 is `Waypoint (Only GM can see it)`.
pub(crate) const VISUAL_WAYPOINT: u32 = 1;

/// One live visual waypoint marker: which creature's path it belongs to, which table that path came
/// from, and which node of it this marker stands on.
///
/// The last three fields are what a mutating `.wp` leaf needs in order to write back through the
/// right table, and what `.wp show info` reads off a selected marker.
///
/// upstream: classic/src/game/Entities/TemporarySpawn.h `TemporarySpawnWaypoint` —
/// `GetSpawnerGuid()` / `GetPathOrigin()` / `GetPathId()` / `GetWaypointId()`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VisualWaypoint {
    /// The creature whose path this marker belongs to.
    pub(crate) owner: ObjectGuid,
    /// Which table the path was loaded from.
    pub(crate) origin: WaypointOrigin,
    /// The path id. Always `0` on the [`WaypointOrigin::Guid`] arm — `creature_movement` has no
    /// `pathid` column.
    pub(crate) path_id: u32,
    /// The node's `point` id, as the DB numbers it (1-based per path).
    pub(crate) point_id: u32,
}

/// Despawns every visual waypoint marker currently standing for `owner`'s path.
///
/// Upstream unsummons the caller's markers before re-summoning them, so a path mutation never
/// leaves a stale marker behind; this port keeps one marker set per map rather than per GM, which
/// is the only simplification — two GMs editing the same path share the set instead of each seeing
/// their own. Recorded rather than hidden: upstream's per-player set exists because its markers are
/// ordinary creatures visible to everyone, and the port has no GM-only visibility to lean on yet.
///
/// upstream: the `UnsummonVisualWaypoints` half of `HandleWpAddCommand` / `HandleWpShowCommand`
pub(crate) fn unsummon_waypoint_markers(world: &mut MapState, owner: ObjectGuid) -> usize {
    let stale: Vec<ObjectGuid> = world
        .sim
        .visual_waypoints
        .iter()
        .filter(|&(_, marker)| marker.owner == owner)
        .map(|(&guid, _)| guid)
        .collect();
    for marker in &stale {
        world.sim.visual_waypoints.remove(marker);
        world.despawn_visual_waypoint(*marker);
    }
    stale.len()
}

/// Summons one visual waypoint marker per node of `owner`'s default path, replacing any already
/// standing. Returns how many were placed.
///
/// The path is resolved through [`PathTemplates::default_path`], NOT through `paths.waypoint` alone.
/// That is upstream's `GetDefaultPath` and it is the difference between this leaf working and not:
/// most patrollers — city guards, Undercity roamers, dungeon captives — carry only a
/// `creature_movement_template` path, and the guid-only lookup answered "has no path" for every one
/// of them.
///
/// A node the map refuses to summon at is skipped and the run continues. **This diverges**, and the
/// doc that used to sit here claimed the opposite: upstream `return false`s on the first failure
/// (`Level2.cpp:2988-2994`, `:3410-3416`), leaving the earlier markers standing and the GM with a
/// half-drawn path. Carrying on draws the rest, which is strictly more useful and cannot mislead —
/// the returned count is what the caller reports.
///
/// upstream: the marker loop in `ChatHandler::HandleWpShowCommand` / `HandleWpAddCommand`
pub(crate) fn summon_waypoint_markers(world: &mut MapState, owner: ObjectGuid) -> usize {
    unsummon_waypoint_markers(world, owner);
    let Some((origin, path_id, path)) = world
        .sim
        .paths
        .default_path(owner.counter(), owner.entry())
        .map(|(origin, path_id, path)| (origin, path_id, path.clone()))
    else {
        return 0;
    };
    let mut placed = 0;
    for node in &path {
        let marker = world.summon_visual_waypoint(node);
        if marker == ObjectGuid::default() {
            continue;
        }
        world.sim.visual_waypoints.insert(
            marker,
            VisualWaypoint {
                owner,
                origin,
                path_id,
                point_id: node.point_id,
            },
        );
        placed += 1;
    }
    placed
}

/// `LANG_WAYPOINT_NOTFOUNDPATH` (`mangos_string` 222) for `owner`, naming which table was consulted.
///
/// The origin is only meaningful once [`PathTemplates::default_path`] is what resolves the path, so
/// the "(loaded from guid)" this used to hardcode is now the real answer rather than a description
/// of the only lookup that existed.
///
/// upstream: `%s has no path or path empty, path-id %i (loaded from %s)`
pub(crate) fn no_waypoint_path_line(world: &MapState, owner: ObjectGuid) -> String {
    let (origin, path_id) = world
        .sim
        .paths
        .default_path(owner.counter(), owner.entry())
        .map_or((WaypointOrigin::Guid, 0), |(origin, path_id, _)| {
            (origin, path_id)
        });
    format!(
        "{} has no path or path empty, path-id {path_id} (loaded from {})",
        owner.counter(),
        match origin {
            WaypointOrigin::Guid => "guid",
            WaypointOrigin::Entry => "entry",
        }
    )
}

/// Summons ONE marker, at the first or last node of `owner`'s default path. Returns whether it was
/// placed.
///
/// Deliberately does not clear the existing set: upstream's `first`/`last` are for adding a single
/// marker to markers already standing, which is why only `on` calls `UnsummonVisualWaypoints`.
///
/// upstream: the `first` / `last` arms of `ChatHandler::HandleWpShowCommand`
/// (`Level2.cpp:3322-3400`)
pub(crate) fn summon_one_waypoint_marker(
    world: &mut MapState,
    owner: ObjectGuid,
    last: bool,
) -> bool {
    let Some((origin, path_id, node)) = world
        .sim
        .paths
        .default_path(owner.counter(), owner.entry())
        .and_then(|(origin, path_id, path)| {
            let node = if last { path.last() } else { path.first() };
            node.map(|&node| (origin, path_id, node))
        })
    else {
        return false;
    };
    let marker = world.summon_visual_waypoint(&node);
    if marker == ObjectGuid::default() {
        return false;
    }
    world.sim.visual_waypoints.insert(
        marker,
        VisualWaypoint {
            owner,
            origin,
            path_id,
            point_id: node.point_id,
        },
    );
    true
}

/// The `.wp show info` transcript for whichever marker `player` has selected.
///
/// This is the reader that makes [`VisualWaypoint`]'s node id load-bearing: it is the only path to
/// a node's stored wait time, script id and facing that does not go through a mutating leaf.
///
/// Upstream also prints `LANG_WAYPOINT_INFO_AISCRIPT` (252) for a `PATH_FROM_EXTERNAL` path. That
/// origin has no store in this port at all, so the line is omitted rather than faked.
///
/// upstream: the `info` arm of `ChatHandler::HandleWpShowCommand` (`Level2.cpp:3268-3320`) —
/// `LANG_WAYPOINT_INFO_TITLE` 245 / `_WAITTIME` 247 / `_SCRIPTID` 249 / `_ORI` 246
pub(crate) fn waypoint_marker_info(world: &MapState, player: ObjectGuid) -> String {
    // `LANG_WAYPOINT_VP_SELECT` (226) — the refusal every marker-selecting leaf shares.
    const SELECT_A_MARKER: &str = "You must select a waypoint.";
    let Some(marker) = selected_waypoint_marker(world, player) else {
        return SELECT_A_MARKER.to_owned();
    };
    let Some(node) = world
        .sim
        .paths
        .default_path(marker.owner.counter(), marker.owner.entry())
        .and_then(|(_, _, path)| path.iter().find(|node| node.point_id == marker.point_id))
    else {
        return no_waypoint_path_line(world, marker.owner);
    };
    let origin = match marker.origin {
        WaypointOrigin::Guid => "guid",
        WaypointOrigin::Entry => "entry",
    };
    let facing = node
        .orientation
        .map_or_else(|| "<none>".to_owned(), |ori| format!("{ori:.3}"));
    format!(
        "Waypoint {} of path {} (loaded from {origin}): waittime {} ms, scriptid {}, orientation \
         {facing}",
        marker.point_id, marker.path_id, node.wait_ms, node.script_id,
    )
}

/// The marker `player` currently has selected, if their selection is one at all.
///
/// upstream: the `getSelectedCreature()` + `GetEntry() != VISUAL_WAYPOINT` prologue every editing
/// `.wp` leaf opens with (`Level2.cpp:2874-2886`)
pub(crate) fn selected_waypoint_marker(
    world: &MapState,
    player: ObjectGuid,
) -> Option<VisualWaypoint> {
    world
        .sim
        .visual_waypoints
        .get(&gm_target(world, player))
        .copied()
}

/// The `.wp` editing family — `creature_movement` / `creature_movement_template` administration.
///
/// Every leaf resolves its target the same way upstream does: the selected `VISUAL_WAYPOINT` marker
/// names the path and the node, and only when nothing is selected are the `[dbGuid [pathId
/// [origin]]]` arguments consulted. The in-memory path is mutated on the map loop (it is
/// `MapState`-owned) and the SQL is fired off-loop, replying through [`MapCommand::GmReply`] —
/// `gm_link`'s shape.
///
/// **Two upstream defects are corrected rather than transcribed**, both recorded with reproductions
/// and measurements in `docs/porting/UPSTREAM_BUGS.md`:
///
/// * **U1.** Five of upstream's six `WaypointManager` mutators bind `((entry << 8) + pathId)` — the
///   in-memory `WaypointPathMap` key — to the `Entry` COLUMN, so every one of them matches zero
///   rows on an entry-origin path. `AddNode` alone unpacks it to the bare `entry`. That is the form
///   used here, for all of them. Blast radius upstream: 620 entry-origin paths, 546 entries, 17,131
///   rows, silently reverting on the next reload.
/// * **U2.** `waypointOriginTables[PATH_FROM_WAYPOINT_PATH]` names `movement_template`, a table that
///   exists in neither upstream's DDL nor this schema. Origins 0, 3 and 4 are refused uniformly
///   here, which is `AddNode`'s own rule applied to all six.
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleWpAddCommand` (:2861) /
/// `HandleWpModifyCommand` (:3036) / `HandleWpExportCommand` (:3458) over
/// classic/src/game/MotionGenerators/WaypointManager.cpp's six mutators
pub(crate) fn gm_wp(world: &mut MapState, player_guid: ObjectGuid, command: commands::WpCommand) {
    match command {
        commands::WpCommand::Add {
            db_guid,
            path_id,
            origin,
        } => wp_add(world, player_guid, db_guid, path_id, origin),
        commands::WpCommand::Modify(sub) => wp_modify(world, player_guid, sub),
        commands::WpCommand::Export {
            file,
            db_guid,
            path_id,
            origin,
        } => wp_export(world, player_guid, &file, db_guid, path_id, origin),
    }
}

/// `LANG_WAYPOINT_NOTFOUND` (`mangos_string` 221) — the node named is not on the path.
const WAYPOINT_NOT_FOUND: &str = "Waypoint not found.";
/// `LANG_WAYPOINT_VP_SELECT` (`mangos_string` 226) — an editing leaf with nothing usable selected.
const WAYPOINT_SELECT: &str = "You must select a waypoint.";
/// `LANG_WAYPOINT_NOTFOUNDPATH` (`mangos_string` 222) reduced to the origin refusal: origins 0, 3
/// and 4 are not writable. upstream: `AddNode`'s
/// `if (wpDest != PATH_FROM_GUID && wpDest != PATH_FROM_ENTRY) return nullptr;`
const WAYPOINT_BAD_ORIGIN: &str = "That path origin cannot be edited.";

/// Resolves which path and node an editing leaf addresses: the selected marker first, then the
/// explicit arguments. Returns the key plus the node id the marker named (`None` when the target
/// came from arguments, which is upstream's "append/whole path" case).
///
/// upstream: the shared prologue of `HandleWpAddCommand` / `HandleWpModifyCommand` /
/// `HandleWpExportCommand` — marker first (`GetEntry() == VISUAL_WAYPOINT`), arguments second
fn wp_target(
    world: &MapState,
    player: ObjectGuid,
    db_guid: Option<u32>,
    path_id: u32,
    origin: Option<u32>,
) -> Result<(PathKey, Option<u32>, ObjectGuid), &'static str> {
    if let Some(marker) = selected_waypoint_marker(world, player) {
        let key = PathKey {
            origin: marker.origin,
            guid_counter: marker.owner.counter(),
            entry: marker.owner.entry(),
            path_id: marker.path_id,
        };
        return Ok((key, Some(marker.point_id), marker.owner));
    }
    // No marker: the leaf takes its target from the arguments, against the selected creature.
    let owner = if let Some(counter) = db_guid {
        world
            .sim
            .map
            .iter()
            .filter(|entity| matches!(entity, Entity::Creature(_)))
            .map(Entity::guid)
            .find(|guid| guid.counter() == counter)
            .ok_or(WAYPOINT_SELECT)?
    } else {
        let target = gm_target(world, player);
        if !matches!(world.sim.map.get(target), Some(Entity::Creature(_))) {
            return Err(WAYPOINT_SELECT);
        }
        target
    };
    // `1` PATH_FROM_GUID, `2` PATH_FROM_ENTRY; everything else is refused, as `AddNode` refuses it.
    let origin = match origin {
        Some(1) => WaypointOrigin::Guid,
        Some(2) => WaypointOrigin::Entry,
        Some(_) => return Err(WAYPOINT_BAD_ORIGIN),
        // Unstated: whichever table actually holds this creature's path.
        None => {
            world
                .sim
                .paths
                .default_path(owner.counter(), owner.entry())
                .ok_or(WAYPOINT_BAD_ORIGIN)?
                .0
        }
    };
    Ok((
        PathKey {
            origin,
            guid_counter: owner.counter(),
            entry: owner.entry(),
            // `creature_movement` has no `pathid` column, so the guid arm pins it to 0.
            path_id: if origin == WaypointOrigin::Guid {
                0
            } else {
                path_id
            },
        },
        None,
        owner,
    ))
}

/// `.wp add` — inserts a node. With a marker selected the node lands AFTER it; otherwise it is
/// appended to the named path. The GM's own position is the node's position, as upstream's is.
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleWpAddCommand` (:2861) →
/// classic/src/game/MotionGenerators/WaypointManager.cpp `WaypointManager::AddNode` (:532)
fn wp_add(
    world: &mut MapState,
    player: ObjectGuid,
    db_guid: Option<u32>,
    path_id: u32,
    origin: Option<u32>,
) {
    let (key, at, owner) = match wp_target(world, player, db_guid, path_id, origin) {
        Ok(target) => target,
        Err(refusal) => return gm_reply(world, player, refusal),
    };
    let Some(at_position) = world.sim.map.get(player).map(Entity::position) else {
        return gm_reply(world, player, NO_CHAR_SELECTED);
    };
    // `pointId` of 0 is upstream's "append"; a selected marker inserts one PAST it.
    let insert_at = at.map_or(0, |point_id| point_id + 1);
    let node = entities::Waypoint {
        x: at_position.x,
        y: at_position.y,
        z: at_position.z,
        orientation: Some(at_position.orientation),
        point_id: insert_at,
        script_id: 0,
        wait_ms: 0,
    };
    let Some((point_id, bumped)) = world.sim.paths.insert_node(key, insert_at, node) else {
        return gm_reply(world, player, WAYPOINT_BAD_ORIGIN);
    };
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let line = wp_insert_sql(&pool, key, point_id, &bumped, node).await;
        let _ = tx.send(MapCommand::GmReply {
            player,
            lines: vec![line],
        });
    });
    // Redraw: every marker past the insertion point now stands on a renumbered node.
    summon_waypoint_markers(world, owner);
}

/// `.wp modify <sub>` — edits or removes the node under the selected marker.
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleWpModifyCommand` (:3036) → the five
/// `WaypointManager` setters
fn wp_modify(world: &mut MapState, player: ObjectGuid, sub: commands::WpModify) {
    let (key, at, owner) = match wp_target(world, player, None, 0, None) {
        Ok(target) => target,
        Err(refusal) => return gm_reply(world, player, refusal),
    };
    // Every `.wp modify` sub-verb edits ONE node, so it needs a marker; the argument path that
    // `.wp add` and `.wp export` accept has nothing to point at here.
    let Some(point_id) = at else {
        return gm_reply(world, player, WAYPOINT_SELECT);
    };
    let edit = match sub {
        commands::WpModify::WaitTime(ms) => Some(NodeEdit::WaitTime(ms)),
        commands::WpModify::ScriptId(id) => Some(NodeEdit::ScriptId(id)),
        // Upstream's `100.0` is the no-facing sentinel, and this port models it as `None` rather
        // than storing the magic number twice.
        // Decoded through the loader's own sentinel reader, so `.wp modify orientation 100` and a
        // stored `100` mean the same thing in exactly one place.
        commands::WpModify::Orientation(ori) => {
            Some(NodeEdit::Orientation(entities::waypoint_orientation(ori)))
        }
        commands::WpModify::Move => {
            world
                .sim
                .map
                .get(player)
                .map(Entity::position)
                .map(|at| NodeEdit::Position {
                    x: at.x,
                    y: at.y,
                    z: at.z,
                })
        }
        commands::WpModify::Del => None,
    };
    let applied = match (sub, edit) {
        (commands::WpModify::Del, _) => world.sim.paths.delete_node(key, point_id),
        (_, Some(edit)) => world.sim.paths.set_node(key, point_id, edit),
        // `move` with no position for the GM — unreachable in world, refused rather than guessed.
        (_, None) => return gm_reply(world, player, NO_CHAR_SELECTED),
    };
    if !applied {
        return gm_reply(world, player, WAYPOINT_NOT_FOUND);
    }
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let line = wp_modify_sql(&pool, key, point_id, sub, edit).await;
        let _ = tx.send(MapCommand::GmReply {
            player,
            lines: vec![line],
        });
    });
    summon_waypoint_markers(world, owner);
}

/// `.wp export` — writes the path out as the `DELETE` + `INSERT` pair upstream writes.
///
/// **The destination is a file NAME resolved inside the configured export directory, not a path.**
/// Upstream takes a raw chat token and hands it straight to `std::ofstream::open`, which is an
/// arbitrary-file-overwrite primitive running as the server user, with partly GM-chosen bytes (the
/// node floats are set by `.wp modify` first). This port already answered that question twice —
/// `playerbot-host`'s `bot_data_path` and `world-core`'s own `Plugins::component_path`, both
/// confining a caller-supplied name to a fixed directory — and answers it the same way here. A
/// knowing divergence, argued rather than smuggled.
///
/// The generated SQL fixes `docs/porting/UPSTREAM_BUGS.md` U3: upstream's entry-origin `DELETE`
/// carries no `PathId` and its `INSERT` column list omits it, so re-applying an exported file
/// deletes every path of that entry and re-inserts the exported one as path 0. Measured: 38 entries
/// carry more than one path, 112 paths and 1,222 rows.
///
/// Write failures are reported. Upstream prints `LANG_WAYPOINT_EXPORTED` unconditionally, even when
/// `open` failed and every `<<` was a no-op (U5).
///
/// upstream: classic/src/game/Chat/Level2.cpp `HandleWpExportCommand` (:3458)
fn wp_export(
    world: &mut MapState,
    player: ObjectGuid,
    file: &str,
    db_guid: Option<u32>,
    path_id: u32,
    origin: Option<u32>,
) {
    let (key, _, owner) = match wp_target(world, player, db_guid, path_id, origin) {
        Ok(target) => target,
        Err(refusal) => return gm_reply(world, player, refusal),
    };
    let Some(destination) = world.sim.config.wp.export_path(file) else {
        // `LANG_WAYPOINT_ARGUMENTREQ` (233) — upstream's own refusal for a bad `export` argument.
        return gm_reply(world, player, "Argument required for 'export'.");
    };
    let path: Vec<entities::Waypoint> = match key.origin {
        WaypointOrigin::Guid => world.sim.paths.waypoint.get(&key.guid_counter).cloned(),
        WaypointOrigin::Entry => world
            .sim
            .paths
            .movement
            .get(&(key.entry, key.path_id))
            .cloned(),
    }
    .unwrap_or_default();
    if path.is_empty() {
        // `LANG_WAYPOINT_NOTHINGTOEXPORT` (mangos_string 229).
        return gm_reply(world, player, "Nothing to export.");
    }
    let _ = owner;
    let tx = world.sim.self_tx.clone();
    tokio::spawn(async move {
        let sql = wp_export_sql(&key, &path);
        let line = match write_export_file(&destination, &sql).await {
            Ok(()) => format!("WP export successful: {}", destination.display()),
            Err(err) => {
                tracing::error!(?err, path = %destination.display(), "a .wp export write failed");
                "The waypoint path could not be written; see the server log.".to_owned()
            }
        };
        let _ = tx.send(MapCommand::GmReply {
            player,
            lines: vec![line],
        });
    });
}

/// Creates the export directory if needed and writes `sql` into it. Off the map loop — `world-core`
/// has no other filesystem write, and the map task must never block on one.
async fn write_export_file(destination: &std::path::Path, sql: &str) -> std::io::Result<()> {
    if let Some(dir) = destination.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(destination, sql).await
}

/// The `DELETE` + `INSERT` pair `.wp export` writes, as text.
///
/// Pure, so the U3 fix — `PathId` present in BOTH statements on the entry arm — is pinnable without
/// a filesystem.
///
/// upstream: the `outfile <<` block of `ChatHandler::HandleWpExportCommand` (`Level2.cpp:3585-3607`)
pub(crate) fn wp_export_sql(key: &PathKey, path: &[entities::Waypoint]) -> String {
    use std::fmt::Write as _;

    let (table, key_column, key_value) = match key.origin {
        WaypointOrigin::Guid => ("creature_movement", "Id", key.guid_counter),
        WaypointOrigin::Entry => ("creature_movement_template", "Entry", key.entry),
    };
    let mut out = String::new();
    // U3: the `PathId` predicate upstream omits. Without it this DELETE takes every path the entry
    // has, not the one being exported.
    match key.origin {
        WaypointOrigin::Guid => {
            let _ = writeln!(out, "DELETE FROM {table} WHERE {key_column}={key_value};");
        }
        WaypointOrigin::Entry => {
            let _ = writeln!(
                out,
                "DELETE FROM {table} WHERE {key_column}={key_value} AND PathId={};",
                key.path_id
            );
        }
    }
    let columns = match key.origin {
        WaypointOrigin::Guid => {
            "Point, PositionX, PositionY, PositionZ, Orientation, WaitTime, ScriptId"
        }
        // U3 again: without `PathId` in the column list the rows come back on the default path.
        WaypointOrigin::Entry => {
            "PathId, Point, PositionX, PositionY, PositionZ, Orientation, WaitTime, ScriptId"
        }
    };
    let _ = writeln!(out, "INSERT INTO {table} ({key_column}, {columns}) VALUES");
    for (index, node) in path.iter().enumerate() {
        let _ = write!(out, "({key_value},");
        if key.origin == WaypointOrigin::Entry {
            let _ = write!(out, "{},", key.path_id);
        }
        let _ = write!(
            out,
            "{},{},{},{},{},{},{})",
            node.point_id,
            node.x,
            node.y,
            node.z,
            // The sentinel goes back out as the sentinel, so a re-import round-trips.
            node.orientation.unwrap_or(WAYPOINT_NO_ORIENTATION),
            node.wait_ms,
            node.script_id,
        );
        out.push_str(if index + 1 < path.len() { ",\n" } else { ";\n" });
    }
    out
}

/// The `100.0` upstream stores in `Orientation` to mean "no facing" — the creature keeps its travel
/// heading. upstream: `WaypointNode`'s `std::optional<float> orientation`, decoded from this literal.
const WAYPOINT_NO_ORIENTATION: f32 = 100.0;

/// `.wp add`'s write: bump the shifted rows, then insert the new node.
///
/// The bumped ids arrive in DESCENDING order from `insert_node`, which is what keeps each
/// `point = point + 1` from landing on an id a higher row still holds.
///
/// Every statement is a runtime `sqlx::query` — they are all `execute` (no result columns to name),
/// and the table is chosen at runtime from the origin, so a macro would buy an arity check in
/// exchange for twelve hand-authored `.sqlx` files. `cargo sqlx prepare` is banned in this project.
///
/// **The entry-origin key is the bare `entry`** — see `docs/porting/UPSTREAM_BUGS.md` U1.
///
/// upstream: the two `PExecuteLog` blocks of `WaypointManager::AddNode` (:571-586)
async fn wp_insert_sql(
    pool: &PgPool,
    key: PathKey,
    point_id: u32,
    bumped: &[u32],
    node: entities::Waypoint,
) -> String {
    let point = i32::try_from(point_id).unwrap_or(0);
    for &old in bumped {
        let old = i32::try_from(old).unwrap_or(0);
        let bump = match key.origin {
            WaypointOrigin::Guid => sqlx::query(
                "UPDATE vanilla.creature_movement SET point = point + 1 WHERE id = $1 AND point = $2",
            )
            .bind(i64::from(key.guid_counter))
            .bind(old),
            WaypointOrigin::Entry => sqlx::query(
                "UPDATE vanilla.creature_movement_template SET point = point + 1 \
                 WHERE entry = $1 AND point = $2 AND pathid = $3",
            )
            .bind(i32::try_from(key.entry).unwrap_or(0))
            .bind(old)
            .bind(i64::from(key.path_id)),
        };
        if let Err(err) = bump.execute(pool).await {
            tracing::error!(?err, "a .wp add renumber failed");
            return "The waypoint could not be written; see the server log.".to_owned();
        }
    }
    let orientation = node.orientation.unwrap_or(WAYPOINT_NO_ORIENTATION);
    let insert = match key.origin {
        WaypointOrigin::Guid => sqlx::query(
            "INSERT INTO vanilla.creature_movement \
             (id, point, positionx, positiony, positionz, orientation) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(i64::from(key.guid_counter))
        .bind(point)
        .bind(node.x)
        .bind(node.y)
        .bind(node.z)
        .bind(orientation),
        WaypointOrigin::Entry => sqlx::query(
            "INSERT INTO vanilla.creature_movement_template \
             (entry, pathid, point, positionx, positiony, positionz, orientation) \
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(i32::try_from(key.entry).unwrap_or(0))
        .bind(i64::from(key.path_id))
        .bind(point)
        .bind(node.x)
        .bind(node.y)
        .bind(node.z)
        .bind(orientation),
    };
    match insert.execute(pool).await {
        Ok(_) => format!("Waypoint {point_id} added."),
        Err(err) => {
            tracing::error!(?err, "a .wp add insert failed");
            "The waypoint could not be written; see the server log.".to_owned()
        }
    }
}

/// `.wp modify`'s write: one statement per sub-verb, against whichever table the origin names.
///
/// **The entry-origin key is the bare `entry`.** Upstream's five setters bind
/// `((entry << 8) + pathId)` here and match nothing — `docs/porting/UPSTREAM_BUGS.md` U1.
///
/// upstream: `WaypointManager::DeleteNode` (:591) / `SetNodePosition` (:630) / `SetNodeWaittime`
/// (:663) / `SetNodeOrientation` (:692) / `SetNodeScriptId` (:722)
// One `if entry_origin` pair per sub-verb; the length is the two-table surface, not complexity.
#[expect(clippy::too_many_lines)]
async fn wp_modify_sql(
    pool: &PgPool,
    key: PathKey,
    point_id: u32,
    sub: commands::WpModify,
    edit: Option<NodeEdit>,
) -> String {
    let point = i32::try_from(point_id).unwrap_or(0);
    let entry = i32::try_from(key.entry).unwrap_or(0);
    let (guid, path) = (i64::from(key.guid_counter), i64::from(key.path_id));
    let entry_origin = key.origin == WaypointOrigin::Entry;
    let statement = match (sub, edit) {
        (commands::WpModify::Del, _) => {
            if entry_origin {
                sqlx::query(
                    "DELETE FROM vanilla.creature_movement_template \
                     WHERE entry = $1 AND point = $2 AND pathid = $3",
                )
                .bind(entry)
                .bind(point)
                .bind(path)
            } else {
                sqlx::query("DELETE FROM vanilla.creature_movement WHERE id = $1 AND point = $2")
                    .bind(guid)
                    .bind(point)
            }
        }
        (_, Some(NodeEdit::Position { x, y, z })) => {
            if entry_origin {
                sqlx::query(
                    "UPDATE vanilla.creature_movement_template \
                     SET positionx = $1, positiony = $2, positionz = $3 \
                     WHERE entry = $4 AND point = $5 AND pathid = $6",
                )
                .bind(x)
                .bind(y)
                .bind(z)
                .bind(entry)
                .bind(point)
                .bind(path)
            } else {
                sqlx::query(
                    "UPDATE vanilla.creature_movement \
                     SET positionx = $1, positiony = $2, positionz = $3 \
                     WHERE id = $4 AND point = $5",
                )
                .bind(x)
                .bind(y)
                .bind(z)
                .bind(guid)
                .bind(point)
            }
        }
        (_, Some(NodeEdit::WaitTime(ms))) => {
            // `waittime` is `bigint` in BOTH tables — an `i32` bind fails at runtime.
            let ms = i64::from(ms);
            if entry_origin {
                sqlx::query(
                    "UPDATE vanilla.creature_movement_template SET waittime = $1 \
                     WHERE entry = $2 AND point = $3 AND pathid = $4",
                )
                .bind(ms)
                .bind(entry)
                .bind(point)
                .bind(path)
            } else {
                sqlx::query(
                    "UPDATE vanilla.creature_movement SET waittime = $1 WHERE id = $2 AND point = $3",
                )
                .bind(ms)
                .bind(guid)
                .bind(point)
            }
        }
        (_, Some(NodeEdit::ScriptId(id))) => {
            let id = i32::try_from(id).unwrap_or(0);
            if entry_origin {
                sqlx::query(
                    "UPDATE vanilla.creature_movement_template SET scriptid = $1 \
                     WHERE entry = $2 AND point = $3 AND pathid = $4",
                )
                .bind(id)
                .bind(entry)
                .bind(point)
                .bind(path)
            } else {
                sqlx::query(
                    "UPDATE vanilla.creature_movement SET scriptid = $1 WHERE id = $2 AND point = $3",
                )
                .bind(id)
                .bind(guid)
                .bind(point)
            }
        }
        (_, Some(NodeEdit::Orientation(orientation))) => {
            let orientation = orientation.unwrap_or(WAYPOINT_NO_ORIENTATION);
            if entry_origin {
                sqlx::query(
                    "UPDATE vanilla.creature_movement_template SET orientation = $1 \
                     WHERE entry = $2 AND point = $3 AND pathid = $4",
                )
                .bind(orientation)
                .bind(entry)
                .bind(point)
                .bind(path)
            } else {
                sqlx::query(
                    "UPDATE vanilla.creature_movement SET orientation = $1 \
                     WHERE id = $2 AND point = $3",
                )
                .bind(orientation)
                .bind(guid)
                .bind(point)
            }
        }
        // `plan` already refused this combination on the map loop.
        (_, None) => return NO_CHAR_SELECTED.to_owned(),
    };
    match statement.execute(pool).await {
        Ok(_) => format!("Waypoint {point_id} changed."),
        Err(err) => {
            tracing::error!(?err, "a .wp modify write failed");
            "The waypoint could not be written; see the server log.".to_owned()
        }
    }
}

#[cfg(test)]
mod wp_tests {
    use super::*;

    fn node(point_id: u32, orientation: Option<f32>) -> entities::Waypoint {
        entities::Waypoint {
            x: 1.5,
            y: 2.5,
            z: 3.5,
            orientation,
            point_id,
            script_id: 9,
            wait_ms: 250,
        }
    }

    /// `.wp export`'s generated SQL, on the arm upstream gets wrong.
    ///
    /// Upstream's entry-origin `DELETE` carries no `PathId` and its `INSERT` column list omits it,
    /// so applying an exported file deletes EVERY path of that entry and brings the exported one
    /// back as path 0 — measured at 38 entries, 112 paths, 1,222 rows. Both statements carry
    /// `PathId` here (`docs/porting/UPSTREAM_BUGS.md` U3).
    ///
    /// Mutation-checked: drop `PathId` from the DELETE and the first assert fails; drop it from the
    /// column list and the second fails; each alone.
    ///
    /// upstream: classic/src/game/Chat/Level2.cpp `HandleWpExportCommand` (:3585-3607)
    #[test]
    fn the_exported_sql_scopes_the_entry_arm_to_its_own_path() {
        let key = PathKey {
            origin: WaypointOrigin::Entry,
            guid_counter: 0,
            entry: 4242,
            path_id: 1,
        };
        let sql = wp_export_sql(&key, &[node(1, Some(2.0)), node(2, None)]);

        assert!(
            sql.contains("DELETE FROM creature_movement_template WHERE Entry=4242 AND PathId=1;"),
            "the DELETE must not take the entry's other paths: {sql}"
        );
        assert!(
            sql.contains("INSERT INTO creature_movement_template (Entry, PathId, Point,"),
            "PathId must be in the column list or the rows return as path 0: {sql}"
        );
        assert!(
            sql.contains("(4242,1,1,1.5,2.5,3.5,2,250,9),"),
            "each row carries its path id: {sql}"
        );
        // The no-facing sentinel round-trips as the sentinel, not as 0.
        assert!(
            sql.contains("(4242,1,2,1.5,2.5,3.5,100,250,9);"),
            "an absent facing exports as upstream's 100 sentinel: {sql}"
        );
    }

    /// The guid arm has no `pathid` column at all, so it must NOT gain one.
    ///
    /// Mutation-checked: emit the entry arm's statements for the guid origin and both asserts fail.
    #[test]
    fn the_exported_sql_leaves_the_guid_arm_without_a_path_id() {
        let key = PathKey {
            origin: WaypointOrigin::Guid,
            guid_counter: 77,
            entry: 0,
            path_id: 0,
        };
        let sql = wp_export_sql(&key, &[node(1, Some(2.0))]);

        assert!(
            sql.contains("DELETE FROM creature_movement WHERE Id=77;"),
            "{sql}"
        );
        assert!(
            !sql.contains("PathId"),
            "creature_movement has no pathid: {sql}"
        );
    }
}

/// The `.link` family — `creature_linking` administration.
///
/// Every leaf shares upstream's prologue: refuse when nothing is selected, then read the master
/// spawn guid. The selection is the raw `GetSelectionGuid()`, NOT `getSelectedCreature()`, so a
/// player selection is accepted and writes a character guid into `creature_linking.guid` — the
/// permissiveness is upstream's and is reproduced rather than tightened.
///
/// All five run entirely off the map loop: they are SELECT-then-write against a 1,183-row table and
/// nothing they touch is map-owned state, so the whole leaf is one spawned task that replies through
/// [`MapCommand::GmReply`]. (`.link` edits the DB rows the linking store is *loaded* from; it does
/// not re-load the live store, exactly as upstream's handlers do not — `sLog.outString` aside, they
/// only write SQL. A reload is `.reload creature_linking`, which this port does not have either.)
///
/// **Three of upstream's five leaves cannot ever have worked, and this ports the intent, not the
/// typo.** `edit` and `toggle` write a `flags` column against a table whose column is `flag`
/// (singular — confirmed against the upstream DDL, the loader's own SELECT, and the live schema),
/// and `edit`'s DELETE carries a stray trailing paren. Transcribing them literally would ship two
/// commands whose only behaviour is to print success after a statement the database rejected. Each
/// fix is noted at its arm.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleLinkAddCommand` (:6772),
/// `HandleLinkRemoveCommand` (:6806), `HandleLinkEditCommand` (:6832),
/// `HandleLinkToggleCommand` (:6878), `HandleLinkCheckCommand` (:6928)
pub(crate) fn gm_link(
    world: &mut MapState,
    player_guid: ObjectGuid,
    command: commands::LinkCommand,
) {
    // upstream's `if (!player->GetSelectionGuid())` — the ONLY refusal the prologue has. A
    // selection that no longer resolves on the map is still a guid upstream would have used, but
    // this port cannot distinguish "stale" from "absent", so it uses the same predicate
    // `gm_target` does and refuses only when there is no selection at all.
    let Some(&selected) = world.sim.selections.get(&player_guid) else {
        gm_reply(world, player_guid, SELECT_CHAR_OR_CREATURE);
        return;
    };
    // A static spawn's `ObjectGuid::counter()` IS its `creature.guid` — the precedent is
    // `GmCommand::WpInfo`, which indexes the waypoint store (keyed by `creature_movement.id`) with
    // `counter()` directly. A temp summon carries a synthesized counter; upstream has the same
    // hazard on `GetSelectionGuid().GetCounter()` and does not guard it either.
    let guid = i64::from(selected.counter());
    let (pool, tx) = (world.sim.pool.clone(), world.sim.self_tx.clone());
    tokio::spawn(async move {
        let lines = link_command_sql(&pool, guid, command).await;
        let _ = tx.send(super::MapCommand::GmReply {
            player: player_guid,
            lines,
        });
    });
}

/// The SQL half of [`gm_link`], off the map loop. Returns the lines to send back.
///
/// Every message string is a hardcoded C literal upstream — the `.link` family uses exactly one
/// `mangos_string` (id 1, the selection refusal, sent by the caller above) — so the literals below
/// ARE the specification, spacing included. Note `"Created link for guid = %u , master_guid = ..."`
/// really does carry a space before its comma, and `"Link did not exist. Inserted link"` really does
/// end without a period.
async fn link_command_sql(pool: &PgPool, guid: i64, command: commands::LinkCommand) -> Vec<String> {
    use commands::LinkCommand as L;
    match command {
        L::Add { master, flags } => link_add(pool, guid, i64::from(master), link_flag(flags)).await,
        L::Remove { master } => link_remove(pool, guid, i64::from(master)).await,
        L::Edit { master, flags } => {
            link_edit(pool, guid, i64::from(master), link_flag(flags)).await
        }
        L::Toggle {
            master,
            flags,
            remove,
        } => link_toggle(pool, guid, i64::from(master), link_flag(flags), remove != 0).await,
        L::Check { master } => link_check(pool, guid, i64::from(master)).await,
    }
}

/// `creature_linking.flag` is a signed `integer`, and the command takes an unsigned mask, so the
/// high bit round-trips through the bit pattern rather than saturating.
fn link_flag(flags: u32) -> i32 {
    i32::from_ne_bytes(flags.to_ne_bytes())
}

/// The flag on one `(guid, master)` link, `None` when there is none — the `SELECT` every leaf opens
/// with. upstream: the `SELECT flag FROM creature_linking WHERE guid = ? AND master_guid = ?` at the
/// head of each `.link` handler.
async fn link_flag_of(pool: &PgPool, guid: i64, master: i64) -> Option<i32> {
    sqlx::query_as::<_, (i32,)>(
        "SELECT flag FROM vanilla.creature_linking WHERE guid = $1 AND master_guid = $2",
    )
    .bind(guid)
    .bind(master)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(|(flag,)| flag)
}

/// `.link remove <master_guid>` — sound upstream, a straight transcription.
/// upstream: classic/src/game/Chat/Level3.cpp `HandleLinkRemoveCommand` (:6806-6828)
async fn link_remove(pool: &PgPool, guid: i64, master: i64) -> Vec<String> {
    if link_flag_of(pool, guid, master).await.is_none() {
        return vec!["Link does not exist.".to_owned()];
    }
    let query =
        sqlx::query("DELETE FROM vanilla.creature_linking WHERE guid = $1 AND master_guid = $2")
            .bind(guid)
            .bind(master);
    vec![
        link_write(
            pool,
            query,
            &format!("Deleted link for guid = {guid} and master_guid = {master}"),
        )
        .await,
    ]
}

/// `.link edit <master_guid> <flag>` — ORs the flag in, deletes the link when the flag is 0, or
/// inserts one when none existed.
///
/// **Three of its four arms could never have run.** The UPDATE and INSERT name a `flags` column
/// against a table whose column is `flag`, and the DELETE carries a stray trailing paren; only the
/// fourth arm, which writes nothing, worked. Column name and paren corrected — the arms, their
/// order and their messages are upstream's, including `"Link did not exist. Inserted link"` ending
/// without a period.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleLinkEditCommand` (:6832-6874)
async fn link_edit(pool: &PgPool, guid: i64, master: i64, flags: i32) -> Vec<String> {
    match (link_flag_of(pool, guid, master).await.is_some(), flags != 0) {
        (true, true) => {
            let query = sqlx::query(
                "UPDATE vanilla.creature_linking SET flag = flag | $1 \
                 WHERE guid = $2 AND master_guid = $3",
            )
            .bind(flags)
            .bind(guid)
            .bind(master);
            vec![link_write(pool, query, "Flag added to link.").await]
        }
        (true, false) => {
            let query = sqlx::query(
                "DELETE FROM vanilla.creature_linking WHERE guid = $1 AND master_guid = $2",
            )
            .bind(guid)
            .bind(master);
            vec![link_write(pool, query, "Link removed.").await]
        }
        (false, true) => {
            let query = sqlx::query(
                "INSERT INTO vanilla.creature_linking (guid, master_guid, flag) VALUES ($1, $2, $3)",
            )
            .bind(guid)
            .bind(master)
            .bind(flags);
            vec![link_write(pool, query, "Link did not exist. Inserted link").await]
        }
        (false, false) => vec!["Link does not exist.".to_owned()],
    }
}

/// `.link toggle <master_guid> <flag> <toggle>` — `remove` adds the flag when FALSE and clears it
/// when true, which is upstream's own `uint32 toggle; // 0 add flags, 1 remove flags`.
///
/// Same `flags`-column defect as `edit` on all three of its write paths, corrected the same way.
/// The mask is applied in SQL rather than read-modify-written in Rust, so it cannot race a
/// concurrent write. `MySQL`'s `&~` is Postgres's `& ~`.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleLinkToggleCommand` (:6878-6924)
async fn link_toggle(
    pool: &PgPool,
    guid: i64,
    master: i64,
    flags: i32,
    remove: bool,
) -> Vec<String> {
    match (link_flag_of(pool, guid, master).await.is_some(), remove) {
        (true, true) => {
            let query = sqlx::query(
                "UPDATE vanilla.creature_linking SET flag = flag & ~$1 \
                 WHERE guid = $2 AND master_guid = $3",
            )
            .bind(flags)
            .bind(guid)
            .bind(master);
            vec![link_write(pool, query, "Flag removed from link.").await]
        }
        (true, false) => {
            let query = sqlx::query(
                "UPDATE vanilla.creature_linking SET flag = flag | $1 \
                 WHERE guid = $2 AND master_guid = $3",
            )
            .bind(flags)
            .bind(guid)
            .bind(master);
            vec![link_write(pool, query, "Flag added to link.").await]
        }
        (false, true) => vec!["Link does not exist. No changes done.".to_owned()],
        (false, false) => {
            let query = sqlx::query(
                "INSERT INTO vanilla.creature_linking (guid, master_guid, flag) VALUES ($1, $2, $3)",
            )
            .bind(guid)
            .bind(master)
            .bind(flags);
            vec![link_write(pool, query, "Link did not exist, added.").await]
        }
    }
}

/// `.link check <master_guid>` — read-only, and it looks BOTH ways: a link is directional, so this
/// reports the selection-as-slave row and the selection-as-master row separately, printing both when
/// both exist.
///
/// The not-found line puts `master` FIRST, unlike every other message in this family. That argument
/// order is upstream's and is reproduced rather than tidied.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleLinkCheckCommand` (:6928-6968)
async fn link_check(pool: &PgPool, guid: i64, master: i64) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(flag) = link_flag_of(pool, guid, master).await {
        lines.push(format!(
            "Link for guid = {guid} , master_guid = {master} has flags = {flag}"
        ));
    }
    if let Some(flag) = link_flag_of(pool, master, guid).await {
        lines.push(format!(
            "Link for guid = {master} , master_guid = {guid} has flags = {flag}"
        ));
    }
    if lines.is_empty() {
        lines.push(format!("Link for guids = {master} , {guid} not found"));
    }
    lines
}

/// Runs one `.link` write, reporting a failure as a line rather than swallowing it. Upstream's
/// handlers cannot fail this way — they fire and forget — but a silent no-op here would be the very
/// defect this batch exists to remove.
async fn link_write(
    pool: &PgPool,
    query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ok: &str,
) -> String {
    match query.execute(pool).await {
        Ok(_) => ok.to_owned(),
        Err(err) => {
            tracing::error!(?err, "a .link write failed");
            "The link could not be written; see the server log.".to_owned()
        }
    }
}

/// `.link add`'s arm, split out to keep [`link_command_sql`] readable.
///
/// **Upstream's existence guard is keyed on `(guid, master_guid)`, but `creature_linking`'s PRIMARY
/// KEY is `guid` ALONE** — confirmed against the upstream DDL and the live schema (1,183 rows,
/// 1,183 distinct guids). So re-mastering an already-linked spawn passes upstream's guard, violates
/// the key, and upstream then prints "Created link" over a write the database rejected. The guard
/// is widened to the key's own shape so the existing link is reported instead of a lie; anything
/// more (an implicit re-master) would invent behaviour upstream does not have.
///
/// upstream: classic/src/game/Chat/Level3.cpp `HandleLinkAddCommand` (:6772-6802)
async fn link_add(pool: &PgPool, guid: i64, master: i64, flags: i32) -> Vec<String> {
    let existing = sqlx::query_as::<_, (i64, i32)>(
        "SELECT master_guid, flag FROM vanilla.creature_linking WHERE guid = $1",
    )
    .bind(guid)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    if let Some((_, flag)) = existing {
        return vec![format!("Link already exists with flag = {flag}")];
    }
    let query = sqlx::query(
        "INSERT INTO vanilla.creature_linking (guid, master_guid, flag) VALUES ($1, $2, $3)",
    )
    .bind(guid)
    .bind(master)
    .bind(flags);
    vec![
        link_write(
            pool,
            query,
            &format!("Created link for guid = {guid} , master_guid = {master} and flags = {flags}"),
        )
        .await,
    ]
}

#[cfg(test)]
mod tests {
    /// `.waterwalk` must have exactly ONE spelling of `Unit::SetWaterWalk`. The reference's
    /// client-controlled arm sends the `MOVE` water/land-walk pair (0x0DE / 0x0DF) to the
    /// controlling session and `return`s; only a unit nobody is driving falls through to the
    /// `SPLINE_MOVE` broadcast (0x309 / 0x30A). Never both. This module must therefore carry no
    /// water-walk opcode of its own — the command delegates to `MapState::set_water_walk`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetWaterWalk`
    #[test]
    fn the_waterwalk_command_keeps_no_second_spelling_of_set_water_walk() {
        const SRC: &str = include_str!("gm_state.rs");
        // The scan must not read back its own assertions, so the needles are assembled at runtime.
        let move_opcode = format!("SMSG_MOVE_{}WALK", "WATER_");
        let spline = format!("creature_set_{}walk", "water_");
        assert!(
            !SRC.contains(move_opcode.as_str()),
            "the GM water-walk command re-spells the move opcode instead of calling \
             MapState::set_water_walk, which already ports the whole client-controlled split",
        );
        assert!(
            !SRC.contains(spline.as_str()),
            "the GM water-walk command broadcasts the spline variant on top of the move opcode; \
             upstream returns after the client-controlled arm",
        );
    }
}
